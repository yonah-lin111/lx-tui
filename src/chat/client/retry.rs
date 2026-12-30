//! 模型流式请求的重试策略、退避抖动与响应头解析（对齐 Codex）。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;

use crate::chat::events::{ChatDelta, RequestPurpose, StopReason};
use crate::chat::transport::StreamFailure;

/// 常规临时故障（429/5xx/断连）的最大重试次数（对齐 Codex `DEFAULT_STREAM_MAX_RETRIES = 5`）。
pub(super) const MAX_RETRIES: u32 = 5;
/// 超时类故障的最大重试次数（防 5×300s 假死）。
pub(super) const MAX_TIMEOUT_RETRIES: u32 = 3;
/// 常规指数退避基线与上限（200ms → 400ms → 800ms → 1.6s → 3.2s，对齐 Codex）。
pub(super) const RETRY_BASE_DELAY: Duration = Duration::from_millis(200);
pub(super) const RETRY_MAX_DELAY: Duration = Duration::from_secs(10);
/// 连接/传输失败慢退避基线与上限（2s → 4s → 8s → 16s → 30s）。
pub(super) const CONNECTION_RETRY_BASE_DELAY: Duration = Duration::from_secs(2);
pub(super) const CONNECTION_RETRY_MAX_DELAY: Duration = Duration::from_secs(30);
/// 服务端 `Retry-After` 上限（15 分钟，防异常 header 永久阻塞）。
pub(super) const RETRY_AFTER_MAX: Duration = Duration::from_secs(15 * 60);

/// 单次尝试携带的重试元信息（从 HTTP 响应头与错误分类提取）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct AttemptMeta {
    /// 服务端显式给出的 `x-should-retry` 决策。
    pub should_retry_header: Option<bool>,
    /// 服务端给出的 `Retry-After` / `retry-after-ms` 等待时长（已夹到上限）。
    pub retry_after: Option<Duration>,
    /// 响应体是否命中不可重试的终结错误（配额耗尽、上下文超限、鉴权/模型错误等）。
    pub terminal_error: bool,
    /// 流内上游协议错误帧的尝试级分类（`None` 表示非流内错误帧）。
    pub stream_failure: Option<StreamFailure>,
    /// 结束本次尝试时解码器是否仍持有未闭合的工具参数。
    pub open_tool_input: bool,
    /// 本次尝试是否已发出过协议确认的可执行工具调用（一旦置 true，永久锁定禁止透明重试）。
    pub confirmed_tool_call: bool,
}

/// 仅主对话与子代理采样请求获得流内临时故障重试资格。
pub(super) fn supports_in_stream_retry(purpose: RequestPurpose) -> bool {
    matches!(
        purpose,
        RequestPurpose::Chat
            | RequestPurpose::HybridChat
            | RequestPurpose::Subagent(_)
            | RequestPurpose::SubagentFinalSummary
    )
}

/// 错误码是否属于请求超时（含细分传输原因后缀 `timeout · <detail>`）。
pub(super) fn is_timeout_code(code: &str) -> bool {
    code == "timeout" || code.starts_with("timeout · ")
}

/// 判定本次尝试失败后是否应继续重试（带请求用途门控）。
///
/// `deltas` 是本次调用累计的增量（跨尝试累积），一旦出现任一输出或工具输入增量，
/// 立即永久关闭重试（避免重复输出或重复触发文件副作用）。
pub(super) fn should_retry_attempt_for_purpose(
    deltas: &[ChatDelta],
    reason: &StopReason,
    meta: &AttemptMeta,
    attempt: u32,
    timeout_retries: u32,
    purpose: RequestPurpose,
) -> bool {
    if attempt >= MAX_RETRIES || meta.confirmed_tool_call || has_produced_output(deltas) {
        return false;
    }
    let StopReason::Failed { code } = reason else {
        return false;
    };
    if is_timeout_code(code) && timeout_retries >= MAX_TIMEOUT_RETRIES {
        return false;
    }
    if let Some(failure) = meta.stream_failure {
        if !supports_in_stream_retry(purpose) {
            return false;
        }
        return matches!(failure, StreamFailure::Transient { .. })
            && !meta.terminal_error
            && meta.should_retry_header != Some(false)
            && !meta.open_tool_input
            && !has_exposed_stream_state(deltas);
    }
    if let Some(explicit) = meta.should_retry_header {
        return explicit;
    }
    if meta.terminal_error {
        return false;
    }
    is_transient_code(code)
}

#[cfg(test)]
pub(super) fn should_retry_attempt(
    deltas: &[ChatDelta],
    reason: &StopReason,
    meta: &AttemptMeta,
    attempt: u32,
    timeout_retries: u32,
) -> bool {
    should_retry_attempt_for_purpose(
        deltas,
        reason,
        meta,
        attempt,
        timeout_retries,
        RequestPurpose::Chat,
    )
}

/// 返回本次重试展示用的有效最大次数（对齐总预算，混合故障下保持单调）。
pub(super) fn effective_max_attempts(code: &str, attempt: u32, timeout_retries: u32) -> u32 {
    if is_timeout_code(code) {
        let non_timeout = attempt.saturating_sub(timeout_retries);
        non_timeout
            .saturating_add(MAX_TIMEOUT_RETRIES)
            .min(MAX_RETRIES)
    } else {
        MAX_RETRIES
    }
}

/// 错误码是否属于连接或传输层读流失败。
fn is_connection_failure(code: &str) -> bool {
    code == "connection failed"
        || code.starts_with("connection failed · ")
        || code.starts_with("request failed:")
}

/// 断连或传输层读流失败后，下次重试应跳过连接池建立干净 socket。
pub(super) fn needs_fresh_client(code: &str) -> bool {
    is_connection_failure(code)
}

/// 是否已产出任意真实内容或工具输入事件（`Usage` / `Finished` / `Retrying` 除外）。
pub(super) fn has_produced_output(deltas: &[ChatDelta]) -> bool {
    deltas.iter().any(|delta| match delta {
        ChatDelta::Part(part) => !part.text.is_empty(),
        ChatDelta::ReasoningEnded { .. }
        | ChatDelta::ToolInputStarted { .. }
        | ChatDelta::ToolInputDelta { .. }
        | ChatDelta::ToolInputEnded { .. }
        | ChatDelta::ResponseFinished { .. } => true,
        ChatDelta::Usage(_)
        | ChatDelta::StepCost(_)
        | ChatDelta::Retrying { .. }
        | ChatDelta::Finished { .. } => false,
    })
}

/// 流内错误重试分支专用：除真实内容/工具外，非零用量、费用或非失败终态也保守停下，
/// 防止前一次尝试已暴露的状态污染下一次尝试。
fn has_exposed_stream_state(deltas: &[ChatDelta]) -> bool {
    if has_produced_output(deltas) {
        return true;
    }
    deltas.iter().any(|delta| match delta {
        ChatDelta::Usage(u) => {
            u.input.is_some_and(|v| v > 0)
                || u.output.is_some_and(|v| v > 0)
                || u.cache_read.is_some_and(|v| v > 0)
                || u.cache_write.is_some_and(|v| v > 0)
                || u.reasoning.is_some_and(|v| v > 0)
                || u.reported_cost_nano_usd.is_some_and(|v| v > 0)
        }
        ChatDelta::StepCost(cost) => cost.is_finite() && *cost > 0.0,
        ChatDelta::Finished { reason } => !matches!(reason, StopReason::Failed { .. }),
        ChatDelta::Part(part) => part.metadata.is_some(),
        ChatDelta::Retrying { .. }
        | ChatDelta::ReasoningEnded { .. }
        | ChatDelta::ToolInputStarted { .. }
        | ChatDelta::ToolInputDelta { .. }
        | ChatDelta::ToolInputEnded { .. }
        | ChatDelta::ResponseFinished { .. } => false,
    })
}

/// 错误码是否属于可安全重试的临时故障（仅在零输出时由上层调用）。
pub(super) fn is_transient_code(code: &str) -> bool {
    if matches!(
        code,
        "timeout" | "connection failed" | "stream ended without completion"
    ) || code.starts_with("timeout · ")
        || code.starts_with("connection failed · ")
        || code.starts_with("request failed:")
    {
        return true;
    }
    // 错误码形如 `http 503` 或 `http 503 · <detail>`：取状态码前缀。
    if let Some(rest) = code.strip_prefix("http ")
        && let Some(status) = rest
            .split_whitespace()
            .next()
            .and_then(|token| token.parse::<u16>().ok())
    {
        return matches!(status, 408 | 409 | 429 | 500 | 502..=599);
    }
    false
}

/// 识别不可重试的终结错误（计费/配额耗尽，及网关可能包装成 429/5xx 的语义错误）。
#[cfg(test)]
pub(super) fn is_terminal_error(status: u16, detail: &str) -> bool {
    is_terminal_http_error(status, detail, false)
}

/// 识别不可重试的终结错误，并结合 HTTP 429 是否携带 `Retry-After` 区分临时限流与硬配额耗尽。
pub(crate) fn is_terminal_http_error(status: u16, detail: &str, has_retry_after: bool) -> bool {
    let lower = detail.to_ascii_lowercase();
    if matches!(status, 402 | 403 | 429 | 500..=599) {
        const HARD_BILLING_KEYWORDS: [&str; 4] = [
            "insufficient_quota",
            "billing_hard_limit",
            "credit balance is too low",
            "out of credits",
        ];
        if HARD_BILLING_KEYWORDS
            .iter()
            .any(|keyword| lower.contains(keyword))
        {
            return true;
        }
        const SOFT_QUOTA_KEYWORDS: [&str; 4] = [
            "quota_exceeded",
            "quota exceeded",
            "usage_limit",
            "exceeded your current quota",
        ];
        if SOFT_QUOTA_KEYWORDS
            .iter()
            .any(|keyword| lower.contains(keyword))
        {
            // HTTP 429 伴随每分钟 RPM/TPM 限流线索或 Retry-After 头时属可退避恢复的速率限制（如 Gemini 429）。
            if status == 429 && (has_retry_after || is_rate_limit_hint(&lower)) {
                return false;
            }
            return true;
        }
    }
    if is_reliable_context_overflow_code(&lower) {
        return true;
    }
    const SEMANTIC_KEYWORDS: [&str; 8] = [
        "content_policy_violation",
        "violates our content policy",
        "rejected by content policy",
        "blocked by content policy",
        "invalid_api_key",
        "authentication_error",
        "model_not_found",
        "model does not exist",
    ];
    if SEMANTIC_KEYWORDS
        .iter()
        .any(|keyword| lower.contains(keyword))
    {
        return true;
    }
    (lower.contains("the model ") || lower.contains("model `")) && lower.contains(" does not exist")
}

/// 判断错误说明是否为明确、无歧义的上下文输入超限信号（用于摘要缩块回退门控）。
///
/// 严禁把通用 `http 400`、429、5xx、超时、输出 `max_tokens` 超限或模糊错误归为输入超限。
pub(crate) fn is_reliable_context_overflow_code(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("max_tokens")
        || lower.contains("max_output_tokens")
        || lower.contains("max_completion_tokens")
    {
        return false;
    }
    const OVERFLOW_MARKERS: [&str; 7] = [
        "context_length_exceeded",
        "maximum context length",
        "context window exceeded",
        "prompt is too long",
        "exceeds the maximum number of tokens",
        "input token count exceeds the maximum",
        "input is too long",
    ];
    OVERFLOW_MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 响应体是否带有临时速率限流线索（RPM/TPM/retryDelay 等），用于避免 429 误判终态。
pub(crate) fn is_rate_limit_hint(lower: &str) -> bool {
    const RATE_LIMIT_HINTS: [&str; 14] = [
        "per minute",
        "per_minute",
        "perminute",
        "per second",
        "per_second",
        "persecond",
        "rate limit",
        "rate-limit",
        "rate_limit",
        "ratelimit",
        "retry in",
        "retrydelay",
        "retry_after",
        "generativelanguage.googleapis.com",
    ];
    RATE_LIMIT_HINTS.iter().any(|hint| lower.contains(hint))
}

/// 解析响应头中的 `x-should-retry`（`true` / `false`，忽略大小写与空白）。
pub(super) fn parse_should_retry(headers: &HeaderMap) -> Option<bool> {
    let raw = headers.get("x-should-retry")?.to_str().ok()?.trim();
    if raw.eq_ignore_ascii_case("true") {
        Some(true)
    } else if raw.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// 解析响应头中的 `retry-after-ms`（优先）与 `retry-after`（秒数或 IMF-fixdate）。
pub(super) fn parse_retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    if let Some(raw) = headers.get("retry-after-ms").and_then(|v| v.to_str().ok())
        && let Ok(ms) = raw.trim().parse::<f64>()
        && ms.is_finite()
        && ms >= 0.0
    {
        let capped_ms = ms.ceil().min(RETRY_AFTER_MAX.as_millis() as f64) as u64;
        return Some(Duration::from_millis(capped_ms).min(RETRY_AFTER_MAX));
    }
    let raw = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())?
        .trim();
    if let Ok(secs) = raw.parse::<f64>()
        && secs.is_finite()
        && secs >= 0.0
    {
        let capped = secs.min(RETRY_AFTER_MAX.as_secs_f64());
        return Some(Duration::from_secs_f64(capped).min(RETRY_AFTER_MAX));
    }
    let target = parse_http_date(raw)?;
    let delta = target.duration_since(now).unwrap_or(Duration::ZERO);
    Some(delta.min(RETRY_AFTER_MAX))
}

/// 解析响应体中的重试等待提示（例如 Google Gemini 429 JSON 中的 `"retryDelay": "38s"`
/// 或错误文案中的 `"Please retry in 38.2s"`），供无 `Retry-After` HTTP 头时回退。
pub(super) fn parse_retry_after_from_body(body: &str) -> Option<Duration> {
    let lower = body.to_ascii_lowercase();
    for needle in ["\"retrydelay\"", "retry in "] {
        if let Some(pos) = lower.find(needle) {
            let after = &lower[pos + needle.len()..];
            // 跳过冒号、空白与引号，抓取紧跟的十进制秒数（可选小数点与 `s` 后缀）。
            let trimmed = after.trim_start_matches(|c: char| {
                c.is_ascii_whitespace() || matches!(c, ':' | '"' | '\'')
            });
            let num_len = trimmed
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            if num_len == 0 {
                continue;
            }
            let unit = &trimmed[num_len..];
            let is_ms = unit.starts_with("ms");
            let is_secs = unit.starts_with('s') || unit.starts_with('"') || unit.is_empty();
            if !is_ms && !is_secs {
                continue;
            }
            if let Ok(val) = trimmed[..num_len].parse::<f64>()
                && val.is_finite()
                && val > 0.0
            {
                let duration = if is_ms {
                    let capped_ms = val.ceil().min(RETRY_AFTER_MAX.as_millis() as f64) as u64;
                    Duration::from_millis(capped_ms)
                } else {
                    let capped = val.min(RETRY_AFTER_MAX.as_secs_f64());
                    Duration::from_secs_f64(capped)
                };
                return Some(duration.min(RETRY_AFTER_MAX));
            }
        }
    }
    None
}

/// 遵循服务端 `Retry-After` 建议；缺省时按故障类型选指数退避基线 + ±10% 抖动。
pub(super) fn compute_retry_delay(
    attempt: u32,
    code: &str,
    retry_after: Option<Duration>,
    seed: u64,
) -> Duration {
    if let Some(server) = retry_after
        && !server.is_zero()
    {
        return server.min(RETRY_AFTER_MAX);
    }
    let (base, max) = if is_connection_failure(code) {
        (CONNECTION_RETRY_BASE_DELAY, CONNECTION_RETRY_MAX_DELAY)
    } else {
        (RETRY_BASE_DELAY, RETRY_MAX_DELAY)
    };
    let shift = attempt.saturating_sub(1).min(4);
    let base_ms = base.saturating_mul(1u32 << shift).min(max).as_millis() as u64;
    // SplitMix64 混合种子得到 0..201，映射到 [900, 1100] 千分比（±10% 抖动）。
    let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let factor_permille = 900 + (z % 201);
    Duration::from_millis(base_ms.saturating_mul(factor_permille) / 1000)
}

/// 解析 RFC 7231 IMF-fixdate（例如 `Sun, 06 Nov 1994 08:49:37 GMT`）。
fn parse_http_date(raw: &str) -> Option<SystemTime> {
    let (dow, rest) = raw.split_once(',')?;
    if !matches!(
        dow.trim(),
        "Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun"
    ) {
        return None;
    }
    let mut parts = rest.split_ascii_whitespace();
    let day_str = parts.next()?;
    let month_str = parts.next()?;
    let year_str = parts.next()?;
    let hms_str = parts.next()?;
    let tz_str = parts.next()?;
    if parts.next().is_some() || tz_str != "GMT" {
        return None;
    }
    if !(1..=2).contains(&day_str.len()) || !day_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day: u32 = day_str.parse().ok()?;
    let month = match month_str {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    if year_str.len() != 4 || !year_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i64 = year_str.parse().ok()?;
    if !(1900..=9999).contains(&year) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }
    let mut hms = hms_str.split(':');
    let h_str = hms.next()?;
    let m_str = hms.next()?;
    let s_str = hms.next()?;
    if hms.next().is_some()
        || h_str.len() != 2
        || m_str.len() != 2
        || s_str.len() != 2
        || !h_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
        || !s_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hour: i64 = h_str.parse().ok()?;
    let minute: i64 = m_str.parse().ok()?;
    let second: i64 = s_str.parse().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let total_secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    if total_secs >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(total_secs as u64))
    } else {
        Some(
            UNIX_EPOCH
                .checked_sub(Duration::from_secs(total_secs.unsigned_abs()))
                .unwrap_or(UNIX_EPOCH),
        )
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant 公历转纪元天数（相对 1970-01-01）。
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

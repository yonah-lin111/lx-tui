//! 模型流式请求的重试策略、退避抖动与响应头解析（对齐 Codex / OpenCode / OpenClaude）。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;

use crate::chat::events::{ChatDelta, StopReason};

/// 常规临时故障（429/5xx/断连）的最大重试次数（对齐 OpenCode `recurs(10)`）。
pub(super) const MAX_RETRIES: u32 = 10;
/// 超时类故障的最大重试次数（对齐 OpenCode `MAX_TIMEOUT_RETRIES = 3`，防 10×300s 假死）。
pub(super) const MAX_TIMEOUT_RETRIES: u32 = 3;
/// 指数退避基线与上限（2s → 4s → 8s → 10s）。
pub(super) const RETRY_BASE_DELAY: Duration = Duration::from_secs(2);
pub(super) const RETRY_MAX_DELAY: Duration = Duration::from_secs(10);
/// 服务端 `Retry-After` 上限（15 分钟，对齐 OpenCode，防异常 header 永久阻塞）。
pub(super) const RETRY_AFTER_MAX: Duration = Duration::from_secs(15 * 60);

/// 单次尝试携带的重试元信息（从 HTTP 响应头与错误分类提取）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct AttemptMeta {
    /// 服务端显式给出的 `x-should-retry` 决策。
    pub should_retry_header: Option<bool>,
    /// 服务端给出的 `Retry-After` / `retry-after-ms` 等待时长（已夹到上限）。
    pub retry_after: Option<Duration>,
    /// 响应体是否命中计费/配额耗尽（不可重试）。
    pub quota_exhausted: bool,
}

/// 判定本次尝试失败后是否应继续重试。
///
/// `deltas` 是本次调用累计的增量（跨尝试累积），一旦出现任一输出或工具输入增量，
/// 立即永久关闭重试（避免重复输出或重复触发文件副作用）。
pub(super) fn should_retry_attempt(
    deltas: &[ChatDelta],
    reason: &StopReason,
    meta: &AttemptMeta,
    attempt: u32,
    timeout_retries: u32,
) -> bool {
    if attempt >= MAX_RETRIES || has_produced_output(deltas) {
        return false;
    }
    let StopReason::Failed { code } = reason else {
        return false;
    };
    if code == "timeout" && timeout_retries >= MAX_TIMEOUT_RETRIES {
        return false;
    }
    if let Some(explicit) = meta.should_retry_header {
        return explicit;
    }
    if meta.quota_exhausted {
        return false;
    }
    is_transient_code(code)
}

/// 是否已产出任意内容或工具输入事件（`Finished` 终态占位除外）。
pub(super) fn has_produced_output(deltas: &[ChatDelta]) -> bool {
    deltas
        .iter()
        .any(|delta| has_tool_input(delta) || !matches!(delta, ChatDelta::Finished { .. }))
}

/// 是否为工具输入类增量（Started/Delta/Ended）。
fn has_tool_input(delta: &ChatDelta) -> bool {
    matches!(
        delta,
        ChatDelta::ToolInputStarted { .. }
            | ChatDelta::ToolInputDelta { .. }
            | ChatDelta::ToolInputEnded { .. }
    )
}

/// 错误码是否属于可安全重试的临时故障（仅在零输出时由上层调用）。
pub(super) fn is_transient_code(code: &str) -> bool {
    if matches!(
        code,
        "timeout" | "connection failed" | "stream ended without completion"
    ) || code.starts_with("request failed:")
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
        return matches!(status, 408 | 409 | 429 | 500..=599);
    }
    false
}

/// 识别 429 / 402 / 403 响应中的配额/计费耗尽关键词，避免无意义重试。
pub(super) fn is_quota_exhausted(status: u16, detail: &str) -> bool {
    if !matches!(status, 402 | 403 | 429) {
        return false;
    }
    let lower = detail.to_ascii_lowercase();
    const KEYWORDS: [&str; 8] = [
        "insufficient_quota",
        "quota_exceeded",
        "quota exceeded",
        "billing_hard_limit",
        "credit balance is too low",
        "usage_limit",
        "exceeded your current quota",
        "out of credits",
    ];
    KEYWORDS.iter().any(|keyword| lower.contains(keyword))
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

/// 指数退避 + ±20% 抖动，并与服务端 `Retry-After` 取最大值。
pub(super) fn compute_retry_delay(
    attempt: u32,
    retry_after: Option<Duration>,
    seed: u64,
) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    let base_ms = RETRY_BASE_DELAY
        .saturating_mul(1u32 << shift)
        .min(RETRY_MAX_DELAY)
        .as_millis() as u64;
    // SplitMix64 混合种子得到 0..401，映射到 [800, 1200] 千分比（±20% 抖动）。
    let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let factor_permille = 800 + (z % 401);
    let jittered = Duration::from_millis(base_ms.saturating_mul(factor_permille) / 1000);
    match retry_after {
        Some(server) => jittered.max(server).min(RETRY_AFTER_MAX),
        None => jittered,
    }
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

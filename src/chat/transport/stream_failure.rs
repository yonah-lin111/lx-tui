//! 流内上游错误帧的尝试级分类（将错误身份与展示字符串分离）。
//!
//! 仅用于 `StreamDecoder` 在已解析的协议错误对象/错误事件上记录分类，
//! 不扫描正常正文/思考输出，不把本地符号映射冒充握手 HTTP 状态。

use serde_json::Value;

use crate::chat::client::retry::{
    is_rate_limit_hint, is_reliable_context_overflow_code, is_terminal_http_error,
};

/// 协议错误帧的可重试分类（`None` 表示并非上游错误帧）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamFailure {
    /// 明确的临时上游故障（429 速率限制 / 500 / 502 / 503 / 504 或等价过载）。
    Transient { status: u16 },
    /// 明确的终结/不可重试错误（鉴权、硬配额、计费、策略、无效参数、上下文超限、冲突状态等）。
    Terminal,
    /// 已识别为上游错误帧，但缺少足够证据判定为临时故障。
    Unknown,
}

/// 从 JSON 对象中提取有效的 3 位 HTTP 状态码字段。
pub(crate) fn json_http_status(value: &Value, key: &str) -> Option<u16> {
    let raw = value.get(key)?;
    let num = if let Some(n) = raw.as_u64() {
        u16::try_from(n).ok()?
    } else if let Some(s) = raw.as_str() {
        s.trim().parse::<u16>().ok()?
    } else {
        return None;
    };
    (100..=599).contains(&num).then_some(num)
}

/// 综合结构化错误字段与完整错误说明，判定单次流内错误帧的分类。
///
/// 判定优先级：
/// 1. 明确终结/冲突信号否决（不可被文案中的 500 覆盖）；
/// 2. 结构化状态码或已识别的语义类型/错误码；
/// 3. 严格末尾锚定的双标记网关形态回退（如 `… [500]: … (HTTP 500)`）。
pub(crate) fn classify_stream_error(
    status: Option<u16>,
    error_type: Option<&str>,
    error_code: Option<&str>,
    message: &str,
) -> StreamFailure {
    let type_lower = error_type
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let code_lower = error_code
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let msg_lower = message.to_ascii_lowercase();

    // 1. 否决优先：结构化终结类型/码、上下文超限、硬配额/鉴权/策略关键词。
    if type_lower.as_deref().is_some_and(is_terminal_token)
        || code_lower.as_deref().is_some_and(is_terminal_token)
    {
        return StreamFailure::Terminal;
    }
    if is_reliable_context_overflow_code(&msg_lower) {
        return StreamFailure::Terminal;
    }

    // 结构化状态码明确落在非临时集合（如 400/401/403/404/422/501 等）直接否决。
    if let Some(code) = status {
        if !is_allowed_transient_status(code) {
            return StreamFailure::Terminal;
        }
        if is_terminal_http_error(code, message, false) {
            return StreamFailure::Terminal;
        }
        if code == 429 {
            let has_rate_signal = is_rate_limit_hint(&msg_lower)
                || type_lower.as_deref().is_some_and(is_rate_limit_token)
                || code_lower.as_deref().is_some_and(is_rate_limit_token);
            return if has_rate_signal {
                StreamFailure::Transient { status: 429 }
            } else {
                StreamFailure::Unknown
            };
        }
        return StreamFailure::Transient { status: code };
    }

    // 无结构化状态码时，也先检查文案是否命中终结错误（用 500 与 429 口径均核一遍硬计费/鉴权/策略）。
    if is_terminal_http_error(500, message, false) {
        // 例外：若文案同时命中 429 速率限制（如 soft quota + per minute），交由下方 429 规则决定。
        let is_429_rate_limit = !is_terminal_http_error(429, message, false)
            && (type_lower.as_deref().is_some_and(is_rate_limit_token)
                || code_lower.as_deref().is_some_and(is_rate_limit_token));
        if !is_429_rate_limit {
            return StreamFailure::Terminal;
        }
    }

    // 2. 结构化符号错误类型/码（不含 Anthropic 泛化 `api_error`）。
    if let Some(mapped) = type_lower
        .as_deref()
        .and_then(|t| map_symbolic_transient(t, &msg_lower))
        .or_else(|| {
            code_lower
                .as_deref()
                .and_then(|c| map_symbolic_transient(c, &msg_lower))
        })
    {
        return StreamFailure::Transient { status: mapped };
    }

    // 若已提供未知的非空结构化类型/码（如普通 `api_error`），不因文案回退放大重试。
    if type_lower.is_some() || code_lower.is_some() {
        return StreamFailure::Unknown;
    }

    // 3. 严格网关双标记回退：`… [500]: … (HTTP 500)`（末尾锚定且两处一致）。
    if let Some(gw_status) = extract_strict_gateway_status(message) {
        if is_terminal_http_error(gw_status, message, false) {
            return StreamFailure::Terminal;
        }
        if gw_status == 429 && !is_rate_limit_hint(&msg_lower) {
            return StreamFailure::Unknown;
        }
        return StreamFailure::Transient { status: gw_status };
    }

    StreamFailure::Unknown
}

fn is_allowed_transient_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

fn is_rate_limit_token(token: &str) -> bool {
    matches!(
        token,
        "rate_limit_error" | "rate_limit_exceeded" | "too_many_requests" | "rate_limited"
    )
}

fn is_terminal_token(token: &str) -> bool {
    matches!(
        token,
        "authentication_error"
            | "permission_error"
            | "invalid_request_error"
            | "not_found_error"
            | "request_too_large"
            | "invalid_api_key"
            | "insufficient_quota"
            | "billing_hard_limit"
            | "content_policy_violation"
            | "model_not_found"
            | "context_length_exceeded"
            | "permission_denied"
            | "unauthenticated"
            | "invalid_argument"
            | "failed_precondition"
            | "out_of_range"
            | "unimplemented"
            | "not_found"
            | "already_exists"
            | "aborted"
            | "data_loss"
            | "unsupported_model"
            | "400"
            | "401"
            | "402"
            | "403"
            | "404"
            | "422"
            | "501"
    )
}

fn map_symbolic_transient(token: &str, msg_lower: &str) -> Option<u16> {
    match token {
        "overloaded_error"
        | "overloaded"
        | "server_overloaded"
        | "unavailable"
        | "service_unavailable" => Some(503),
        "internal" | "internal_error" | "server_error" => Some(500),
        "bad_gateway" => Some(502),
        "gateway_timeout" => Some(504),
        "rate_limit_error" | "rate_limit_exceeded" | "too_many_requests" | "rate_limited" => {
            Some(429)
        }
        "resource_exhausted" => is_rate_limit_hint(msg_lower).then_some(429),
        _ => None,
    }
}

/// 严格识别网关错误文本中的双一致状态码标记，例如：
/// `provider — [500]: Internal Server Error (request_id: …) (HTTP 500)`。
///
/// 约束：
/// - 必须以 `(HTTP ddd)` 结尾（允许尾部空白）；
/// - 此前文本中必须存在至少一个 `[ddd]` 三位数标记；
/// - 所有 `[ddd]` 三位数标记都必须与末尾 `ddd` 一致（拒绝 `[403] … (HTTP 500)` 等冲突）；
/// - 状态码必须在 `{429, 500, 502, 503, 504}` 允许集合内。
fn extract_strict_gateway_status(message: &str) -> Option<u16> {
    let trimmed = message.trim_end();
    let without_paren = trimmed.strip_suffix(')')?;
    let (prefix, tail_digits) = without_paren.rsplit_once("(HTTP ")?;
    if tail_digits.len() != 3 || !tail_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let tail_status = tail_digits.parse::<u16>().ok()?;
    if !is_allowed_transient_status(tail_status) {
        return None;
    }

    let bytes = prefix.as_bytes();
    let mut matched = false;
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == b'['
            && bytes[i + 4] == b']'
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            let bracket_status = std::str::from_utf8(&bytes[i + 1..i + 4])
                .ok()
                .and_then(|s| s.parse::<u16>().ok())?;
            if bracket_status != tail_status {
                return None;
            }
            matched = true;
            i += 5;
        } else {
            i += 1;
        }
    }
    matched.then_some(tail_status)
}

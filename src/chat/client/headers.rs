//! 供应商级请求头与客户端标识（User-Agent、OpenCode 会话亲和头）。

use super::StreamLog;
use crate::chat::transport::TransportRequest;

/// 统一客户端 User-Agent（与 oauth / web_search / remote 客户端一致）。
pub(super) const CLIENT_USER_AGENT: &str = concat!("lx-tui/", env!("CARGO_PKG_VERSION"));

/// OpenCode 网关识别的客户端名称。
const OPENCODE_CLIENT_NAME: &str = "lx-tui";

/// 判断目标请求是否发往 OpenCode（内置 `opencode-go` / `opencode` 或 `opencode.ai` 域名）。
pub(super) fn is_opencode_target(provider: &str, base_url: &str) -> bool {
    let provider = provider.trim();
    if provider.eq_ignore_ascii_case("opencode-go") || provider.eq_ignore_ascii_case("opencode") {
        return true;
    }
    let Ok(url) = reqwest::Url::parse(base_url.trim()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    host.eq_ignore_ascii_case("opencode.ai") || host.to_ascii_lowercase().ends_with(".opencode.ai")
}

/// 为命中的 OpenCode 请求注入会话亲和与客户端头。
///
/// 对齐 `opencode-v2` 的 `SessionModelRequest.prepare` 语义：
/// - `x-opencode-session`：优先 `parent_session`（子代理复用父会话缓存与路由亲和），
///   其次 `session_id`，无会话调用回退为当次 `request_id`；
/// - `x-opencode-session-id`：当前会话 `session_id`，无会话调用回退为 `request_id`；
/// - `x-opencode-parent-session-id`：仅子代理（存在非空 `parent_session`）时发送；
/// - `x-opencode-client`：固定 `"lx-tui"`。
pub(super) fn apply_provider_headers(
    built: &mut TransportRequest,
    provider: &str,
    base_url: &str,
    log: &StreamLog,
    request_id: &str,
) {
    if !is_opencode_target(provider, base_url) {
        return;
    }
    let parent_session = log
        .parent_session
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let session_id = log
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let affinity = parent_session.or(session_id).unwrap_or(request_id);
    let effective_session_id = session_id.unwrap_or(request_id);

    upsert_header(&mut built.headers, "x-opencode-session", affinity);
    upsert_header(
        &mut built.headers,
        "x-opencode-session-id",
        effective_session_id,
    );
    if let Some(parent) = parent_session {
        upsert_header(&mut built.headers, "x-opencode-parent-session-id", parent);
    }
    upsert_header(
        &mut built.headers,
        "x-opencode-client",
        OPENCODE_CLIENT_NAME,
    );
}

/// 按 ASCII 忽略大小写覆盖或追加请求头，避免重复键。
fn upsert_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Some((_, existing)) = headers
        .iter_mut()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        *existing = value.to_string();
    } else {
        headers.push((name.to_string(), value.to_string()));
    }
}

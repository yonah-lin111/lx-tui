//! Prompt Cache 前缀诊断：只读哈希观察器，定位 tools/system 意外变更。
//!
//! 不参与请求构造；每个会话记住上一次成功请求前的静态前缀指纹，变化时打一条
//! `target: "lx::cache"` 告警（工具名单、工具 schema、系统提示任一处变化）。
//! 只保留内存态，无 IO、无额外依赖。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

use crate::chat::events::ChatRequest;

/// 单会话最近一次静态前缀指纹。
static PREFIXES: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

/// 计算 `tools + system_prompt` 的稳定指纹（跨进程不要求一致，仅用于同会话对比）。
fn prefix_fingerprint(request: &ChatRequest) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    request.tools.len().hash(&mut hasher);
    for decl in request.tools.iter() {
        decl.name.hash(&mut hasher);
        decl.description.hash(&mut hasher);
        decl.parameters.to_string().hash(&mut hasher);
    }
    request
        .system_prompt
        .as_deref()
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

/// 记录本会话静态前缀；变化时返回 `true` 供调用方决定是否打告警。
fn note_prefix(session: &str, fingerprint: u64) -> bool {
    let map = PREFIXES.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = map.lock() else {
        return false;
    };
    match map.insert(session.to_string(), fingerprint) {
        Some(previous) => previous != fingerprint,
        None => false,
    }
}

/// 请求发送前的只读诊断：静态前缀变化时记录告警（日志不含提示正文）。
pub fn observe_request(log: &crate::chat::client::StreamLog, request: &ChatRequest) {
    let Some(session) = log.session_id.as_deref() else {
        return;
    };
    let fingerprint = prefix_fingerprint(request);
    if note_prefix(session, fingerprint) {
        tracing::warn!(
            target: "lx::cache",
            session = %session,
            kind = log.kind,
            tools = request.tools.len(),
            system_bytes = request.system_prompt.as_ref().map_or(0, String::len),
            "prompt cache prefix changed"
        );
    }
}

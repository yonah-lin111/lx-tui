//! Prompt Cache 前缀诊断：只读哈希观察器，定位 tools/system/历史项意外变更。
//!
//! 不参与请求构造；每个会话记住上一次请求前的 4 段指纹（tools、system head、
//! 静态 tail、逐项历史），变化时打一条 `target: "lx::cache"` 告警并指明变更段。
//! 只保留有界内存态（最多 256 个会话），无 IO、无额外依赖。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

use crate::chat::events::{ChatRequest, ModelItem, RequestPurpose};

/// 最多缓存的会话指纹数（防止长生命周期进程无限增长）。
const MAX_TRACKED_SESSIONS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheFingerprint {
    tools_hash: u64,
    system_head_hash: u64,
    static_tail_hash: u64,
    item_hashes: Vec<u64>,
    tools_len: usize,
    system_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrefixDiff {
    tools_changed: bool,
    head_changed: bool,
    tail_changed: bool,
    diff_item_index: Option<usize>,
}

impl PrefixDiff {
    fn any_changed(&self) -> bool {
        self.tools_changed
            || self.head_changed
            || self.tail_changed
            || self.diff_item_index.is_some()
    }
}

#[derive(Default)]
struct Tracker {
    seq: u64,
    sessions: HashMap<String, (u64, CacheFingerprint)>,
}

/// 单会话最近一次前缀指纹（有界 LRU）。
static PREFIXES: OnceLock<Mutex<Tracker>> = OnceLock::new();

fn hash_value<T: Hash>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn hash_item(item: &ModelItem) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match item {
        ModelItem::UserText(text) => {
            0u8.hash(&mut hasher);
            text.hash(&mut hasher);
        }
        ModelItem::UserContent { text, images } => {
            1u8.hash(&mut hasher);
            text.hash(&mut hasher);
            images.len().hash(&mut hasher);
            for image in images {
                image.mime.hash(&mut hasher);
                image.bytes.as_slice().hash(&mut hasher);
            }
        }
        ModelItem::AssistantText(text) => {
            2u8.hash(&mut hasher);
            text.hash(&mut hasher);
        }
        ModelItem::AssistantToolCall {
            call_id,
            name,
            input,
        } => {
            3u8.hash(&mut hasher);
            call_id.hash(&mut hasher);
            name.hash(&mut hasher);
            input.to_string().hash(&mut hasher);
        }
        ModelItem::ToolResult {
            call_id,
            content,
            is_error,
            images,
        } => {
            4u8.hash(&mut hasher);
            call_id.hash(&mut hasher);
            content.hash(&mut hasher);
            is_error.hash(&mut hasher);
            images.len().hash(&mut hasher);
            for image in images {
                image.mime.hash(&mut hasher);
                image.bytes.as_slice().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

fn compute_fingerprint(request: &ChatRequest) -> CacheFingerprint {
    let decls = request.declared_tools();
    let mut tools_hasher = std::collections::hash_map::DefaultHasher::new();
    decls.len().hash(&mut tools_hasher);
    for decl in decls.iter() {
        decl.name.hash(&mut tools_hasher);
        decl.description.hash(&mut tools_hasher);
        decl.parameters.to_string().hash(&mut tools_hasher);
    }
    let tools_hash = tools_hasher.finish();

    let resolved;
    let system_text = match request.system_prompt.as_deref() {
        Some(prompt) => prompt,
        None => {
            resolved = crate::chat::prompt::system_prompt();
            &resolved
        }
    };
    let parts = crate::chat::transport::SystemPromptParts::split(system_text);
    let system_head_hash = hash_value(&parts.head);
    let static_tail_hash = hash_value(&parts.tail);

    let item_hashes = if !request.items.is_empty() {
        request.items.iter().map(hash_item).collect()
    } else {
        request
            .turns
            .iter()
            .map(|turn| {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                5u8.hash(&mut hasher);
                turn.role.hash(&mut hasher);
                turn.text.hash(&mut hasher);
                turn.reasoning_metadata.hash(&mut hasher);
                hasher.finish()
            })
            .collect()
    };

    CacheFingerprint {
        tools_hash,
        system_head_hash,
        static_tail_hash,
        item_hashes,
        tools_len: decls.len(),
        system_bytes: system_text.len(),
    }
}

fn diff_fingerprints(prev: &CacheFingerprint, cur: &CacheFingerprint) -> PrefixDiff {
    let shared = prev
        .item_hashes
        .len()
        .min(cur.item_hashes.len().saturating_sub(1));
    let diff_item_index = (0..shared).find(|&idx| prev.item_hashes[idx] != cur.item_hashes[idx]);
    PrefixDiff {
        tools_changed: prev.tools_hash != cur.tools_hash,
        head_changed: prev.system_head_hash != cur.system_head_hash,
        tail_changed: prev.static_tail_hash != cur.static_tail_hash,
        diff_item_index,
    }
}

fn note_fingerprint(
    tracker: &mut Tracker,
    session: &str,
    fingerprint: CacheFingerprint,
) -> Option<PrefixDiff> {
    tracker.seq = tracker.seq.saturating_add(1);
    let seq = tracker.seq;
    if !tracker.sessions.contains_key(session)
        && tracker.sessions.len() >= MAX_TRACKED_SESSIONS
        && let Some(oldest_key) = tracker
            .sessions
            .iter()
            .min_by_key(|(_, (last_seq, _))| *last_seq)
            .map(|(key, _)| key.clone())
    {
        tracker.sessions.remove(&oldest_key);
    }
    tracker
        .sessions
        .insert(session.to_string(), (seq, fingerprint.clone()))
        .map(|(_, prev)| diff_fingerprints(&prev, &fingerprint))
        .filter(PrefixDiff::any_changed)
}

/// 请求发送前的只读诊断：静态前缀或历史项变化时记录告警（日志不含提示正文）。
pub fn observe_request(log: &crate::chat::client::StreamLog, request: &ChatRequest) {
    if matches!(
        request.purpose,
        RequestPurpose::CompactSummary | RequestPurpose::Report
    ) {
        return;
    }
    let Some(session) = log.session_id.as_deref() else {
        return;
    };
    let fingerprint = compute_fingerprint(request);
    let tracker = PREFIXES.get_or_init(|| Mutex::new(Tracker::default()));
    let Ok(mut guard) = tracker.lock() else {
        return;
    };
    let tools_len = fingerprint.tools_len;
    let system_bytes = fingerprint.system_bytes;
    if let Some(diff) = note_fingerprint(&mut guard, session, fingerprint) {
        tracing::warn!(
            target: "lx::cache",
            session = %session,
            kind = log.kind,
            tools_changed = diff.tools_changed,
            head_changed = diff.head_changed,
            tail_changed = diff.tail_changed,
            diff_item_index = ?diff.diff_item_index,
            tools = tools_len,
            system_bytes,
            "prompt cache prefix changed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::events::ChatTurn;

    fn base_request() -> ChatRequest {
        ChatRequest {
            turns: Vec::new(),
            items: vec![
                ModelItem::UserText("u1".into()),
                ModelItem::AssistantText("a1".into()),
                ModelItem::UserText("u2".into()),
            ],
            model: crate::db::chat::ModelSnapshot {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
            variant_params: None,
            purpose: RequestPurpose::Chat,
            system_prompt: Some("short system".into()),
            tools: std::sync::Arc::new(crate::chat::tools::builtin_tools(
                crate::chat::agent::ToolSurface::Main,
            )),
            cache: Default::default(),
        }
    }

    #[test]
    fn detects_which_segment_changed_and_skips_matching_prefix() {
        let mut tracker = Tracker::default();
        let r1 = base_request();
        assert!(note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r1)).is_none());

        // 正常续轮：历史前缀完全一致，仅末尾新增项 -> 无告警。
        let mut r2 = r1.clone();
        r2.items.push(ModelItem::AssistantText("a2".into()));
        r2.items.push(ModelItem::UserText("u3".into()));
        assert!(note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r2)).is_none());

        // 修改历史第 1 项：精确指出 diff_item_index = Some(1)。
        let mut r3 = r2.clone();
        r3.items[1] = ModelItem::AssistantText("mutated".into());
        let diff = note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r3)).expect("diff");
        assert!(!diff.tools_changed);
        assert!(!diff.head_changed);
        assert!(!diff.tail_changed);
        assert_eq!(diff.diff_item_index, Some(1));

        // 修改 system head：指出 head_changed。
        let mut r4 = r3.clone();
        r4.system_prompt = Some("changed head".into());
        let diff = note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r4)).expect("diff");
        assert!(diff.head_changed);
        assert!(!diff.tools_changed);
    }

    #[test]
    fn tracker_caps_sessions_at_limit() {
        let mut tracker = Tracker::default();
        let req = ChatRequest {
            turns: vec![ChatTurn {
                role: "user".into(),
                text: "hi".into(),
                reasoning_metadata: None,
            }],
            items: Vec::new(),
            ..base_request()
        };
        let fp = compute_fingerprint(&req);
        for i in 0..(MAX_TRACKED_SESSIONS + 20) {
            note_fingerprint(&mut tracker, &format!("s-{i}"), fp.clone());
        }
        assert_eq!(tracker.sessions.len(), MAX_TRACKED_SESSIONS);
        assert!(!tracker.sessions.contains_key("s-0"));
        assert!(
            tracker
                .sessions
                .contains_key(&format!("s-{}", MAX_TRACKED_SESSIONS + 19))
        );
    }
}

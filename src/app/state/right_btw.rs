//! 右侧全局 `Btw` 面板纯状态（支持 `Lx` + `Claude`/`Codex`/`OpenCode`/`Antigravity` + 工作区降级）。

use crate::app::overlay::TextInput;
use crate::chat::btw::external_reader::ContextOrigin;
use crate::detect::AgentKind;
use crate::tiling::PaneId;

/// 全局 BTW 当前绑定的目标上下文描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalBtwTarget {
    pub pane_id: Option<PaneId>,
    pub kind: Option<AgentKind>,
    pub session_id: Option<String>,
    pub workspace_key: String,
    pub display_label: String,
    pub origin: ContextOrigin,
}

impl GlobalBtwTarget {
    pub fn target_kind_key(&self) -> &'static str {
        match self.kind {
            Some(AgentKind::Lx) => "lx",
            Some(AgentKind::Claude) => "claude",
            Some(AgentKind::Codex) => "codex",
            Some(AgentKind::OpenCode) => "opencode",
            Some(AgentKind::Antigravity) => "antigravity",
            None => "workspace",
        }
    }
}

/// 右侧全局 BTW 视图模式（`Btw-1` 默认 Chat-First）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightBtwMode {
    #[default]
    Chat,
    List,
}

/// 全局 BTW 单条展示消息（独立于 `lx` 主窗格渲染，保留简洁流式记录）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalBtwMessage {
    pub role: String, // "user" | "assistant"
    pub text: String,
    pub model_label: Option<String>,
    pub streaming: bool,
}

/// 历史线程摘要条目（用于 `[List]` 视图）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalBtwThreadSummary {
    pub thread_id: String,
    pub child_session_id: String,
    pub target_kind: String,
    pub target_session_id: String,
    pub title: String,
    pub origin: ContextOrigin,
    pub updated_at_ms: i64,
}

/// 右侧全局 `Btw` Tab 状态。
#[derive(Debug, Default)]
pub struct RightBtwState {
    pub mode: RightBtwMode,
    /// `[Pin]` 锁定目标；`None` 时自动跟随 `active_pane()`。
    pub pinned_target: Option<GlobalBtwTarget>,
    /// 最近解析到的生效目标。
    pub active_target: Option<GlobalBtwTarget>,
    /// 当前对话线程 ID 与子会话 ID。
    pub active_thread_id: Option<String>,
    pub active_child_session_id: Option<String>,
    /// 当前对话消息列表（非 `Lx` 目标或共享快照）。
    pub messages: Vec<GlobalBtwMessage>,
    /// 历史线程列表缓存（`[List]` 视图）。
    pub history_list: Vec<GlobalBtwThreadSummary>,
    pub selected_history: usize,
    pub composer: TextInput,
    pub search: TextInput,
    pub scroll: usize,
    pub streaming: bool,
    pub context_summary: Option<String>,
}

impl RightBtwState {
    pub fn is_pinned(&self) -> bool {
        self.pinned_target.is_some()
    }

    pub fn effective_target(&self) -> Option<&GlobalBtwTarget> {
        self.pinned_target.as_ref().or(self.active_target.as_ref())
    }

    pub fn filtered_history(&self) -> Vec<&GlobalBtwThreadSummary> {
        let q = self.search.text().trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.history_list.iter().collect();
        }
        self.history_list
            .iter()
            .filter(|item| {
                item.title.to_ascii_lowercase().contains(&q)
                    || item.target_kind.to_ascii_lowercase().contains(&q)
                    || item.target_session_id.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }
}

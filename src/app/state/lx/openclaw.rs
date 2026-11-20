//! `LxEntry::Automation` 窗格级 OpenClaw 状态、发送策略、排队与面板模型。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use crate::openclaw::OpenClawAgentInfo;
use crate::ui::text;

use super::slash::PanelWindow;

/// OpenClaw 内存投影会话在 `LxChat.session_id` 中的统一前缀。
pub const OPENCLAW_SESSION_PREFIX: &str = "openclaw:";

/// 会话 ID 是否属于 OpenClaw 会话。
pub fn is_openclaw_session(id: &str) -> bool {
    id.starts_with(OPENCLAW_SESSION_PREFIX)
}

/// 从 `openclaw:<sessionKey>` 提取原始 Gateway `sessionKey`。
pub fn openclaw_session_key(id: &str) -> Option<&str> {
    id.strip_prefix(OPENCLAW_SESSION_PREFIX)
        .filter(|key| !key.is_empty())
}

/// 将 Gateway `sessionKey` 格式化为本地投影 ID。
pub fn format_openclaw_session_id(key: &str) -> String {
    format!("{OPENCLAW_SESSION_PREFIX}{key}")
}

/// 是否受保护的 Agent 主会话（`main` 或 `*:main` 不可删除，需使用 `/reset`）。
pub fn is_protected_main_session(key: &str) -> bool {
    let raw = openclaw_session_key(key).unwrap_or(key);
    raw == "main" || raw.ends_with(":main")
}

/// 运行中发送策略（`Tab` 或点击右下角标签循环切换）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OpenClawSendMode {
    #[default]
    Steer,
    Queue,
    Interrupt,
}

impl OpenClawSendMode {
    pub fn next(self) -> Self {
        match self {
            Self::Steer => Self::Queue,
            Self::Queue => Self::Interrupt,
            Self::Interrupt => Self::Steer,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Steer => text::OPENCLAW_SEND_MODE_STEER,
            Self::Queue => text::OPENCLAW_SEND_MODE_QUEUE,
            Self::Interrupt => text::OPENCLAW_SEND_MODE_INTERRUPT,
        }
    }

    pub fn rpc_queue_mode(self) -> &'static str {
        match self {
            Self::Steer => "steer",
            Self::Queue => "queue",
            Self::Interrupt => "interrupt",
        }
    }
}

/// 客户端 `Queue` 模式下待发送消息（支持 `↑` / `Alt+↑` 撤回编辑）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedOpenClawMessage {
    pub id: u64,
    pub text: String,
    pub attachments: Vec<PathBuf>,
    pub created_at_ms: i64,
}

/// OpenClaw 历史消息与 Gateway `__openclaw.id` / `seq` 定位信息（供 `/rewind` / `/fork` 使用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawMsgRef {
    pub entry_id: String,
    pub seq: Option<u64>,
}

/// `/tasks` 三标签任务管控面板当前标签页。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OpenClawTaskTab {
    #[default]
    Tasks,
    Schedule,
    Agents,
}

impl OpenClawTaskTab {
    pub const ALL: [Self; 3] = [Self::Tasks, Self::Schedule, Self::Agents];

    pub fn next(self) -> Self {
        match self {
            Self::Tasks => Self::Schedule,
            Self::Schedule => Self::Agents,
            Self::Agents => Self::Tasks,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Tasks => Self::Agents,
            Self::Schedule => Self::Tasks,
            Self::Agents => Self::Schedule,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Tasks => text::OPENCLAW_TAB_TASKS,
            Self::Schedule => text::OPENCLAW_TAB_SCHEDULE,
            Self::Agents => text::OPENCLAW_TAB_AGENTS,
        }
    }
}

/// `/tasks` 面板过滤作用域。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OpenClawTaskScope {
    #[default]
    CurrentAgent,
    All,
}

impl OpenClawTaskScope {
    pub fn toggle(self) -> Self {
        match self {
            Self::CurrentAgent => Self::All,
            Self::All => Self::CurrentAgent,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CurrentAgent => text::OPENCLAW_SCOPE_CURRENT_AGENT,
            Self::All => text::OPENCLAW_SCOPE_ALL,
        }
    }
}

/// 3 标签 OpenClaw 任务/定时/Agent 管控面板状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenClawTaskPanel {
    pub active_tab: OpenClawTaskTab,
    pub scope: OpenClawTaskScope,
    pub selected: usize,
    pub expanded_cron_job_id: Option<String>,
    pub confirm_delete_cron_id: Option<String>,
    pub window: PanelWindow,
}

impl OpenClawTaskPanel {
    pub fn clamp(&mut self, len: usize) {
        let last = len.saturating_sub(1);
        self.selected = self.selected.min(last);
        self.window.clamp(len);
        self.window.active = self.selected;
    }

    pub fn move_selected(&mut self, delta: isize, len: usize) -> bool {
        if len == 0 {
            self.selected = 0;
            self.window = PanelWindow::default();
            return false;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        let changed = next != self.selected;
        self.selected = next;
        self.window = PanelWindow::new(next);
        changed
    }
}

/// `/agent` Agent 选择面板状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenClawAgentPanel {
    pub selected: usize,
    pub entries: Vec<OpenClawAgentInfo>,
    pub current: Option<usize>,
    pub window: PanelWindow,
}

impl OpenClawAgentPanel {
    pub fn new(entries: Vec<OpenClawAgentInfo>, current_agent: &str) -> Self {
        let current = entries
            .iter()
            .position(|agent| agent.id == current_agent || agent.name == current_agent);
        let selected = current.unwrap_or(0);
        Self {
            selected,
            entries,
            current,
            window: PanelWindow::new(selected),
        }
    }

    pub fn active_agent(&self) -> Option<&OpenClawAgentInfo> {
        self.entries.get(self.selected)
    }

    pub fn sync_window(&mut self, window: PanelWindow) {
        self.window = window;
        self.selected = window.active;
    }
}

/// 运行中排队消息列表浮层（点击排队条展开）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenClawQueuePanel {
    pub selected: usize,
    pub items: Vec<QueuedOpenClawMessage>,
    pub window: PanelWindow,
}

impl OpenClawQueuePanel {
    pub fn new(items: Vec<QueuedOpenClawMessage>) -> Self {
        Self {
            selected: 0,
            items,
            window: PanelWindow::new(0),
        }
    }

    pub fn sync_window(&mut self, window: PanelWindow) {
        self.window = window;
        self.selected = window.active;
    }
}

/// 单个 `Lx` 窗格持有的 OpenClaw 会话、队列与交互挂起映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LxOpenClawState {
    pub selected_agent: String,
    pub send_mode: OpenClawSendMode,
    pub queued: VecDeque<QueuedOpenClawMessage>,
    pub next_queue_id: u64,
    pub message_meta: HashMap<String, OpenClawMsgRef>,
    pub history_has_more: bool,
    pub pending_load_session_key: Option<String>,
    pub pending_load_agent_id: Option<String>,
    pub active_run_id: Option<String>,
    pub pending_create_prompt: Option<(String, Vec<PathBuf>)>,
    pub pending_create_session: bool,
    pub pending_rewind_refill: Option<(String, String)>,
    pub pending_delete_refill: Option<(String, String)>,
    pub pending_fork_refill: Option<(String, Option<String>)>,
    pub pending_approval_map: HashMap<String, String>,
    pub pending_question_id: Option<String>,
    pub model_override: Option<String>,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub last_seq: u64,
    pub phase_status: Option<String>,
}

impl Default for LxOpenClawState {
    fn default() -> Self {
        Self {
            selected_agent: String::new(),
            send_mode: OpenClawSendMode::default(),
            queued: VecDeque::new(),
            next_queue_id: 1,
            message_meta: HashMap::new(),
            history_has_more: false,
            pending_load_session_key: None,
            pending_load_agent_id: None,
            active_run_id: None,
            pending_create_prompt: None,
            pending_create_session: false,
            pending_rewind_refill: None,
            pending_delete_refill: None,
            pending_fork_refill: None,
            pending_approval_map: HashMap::new(),
            pending_question_id: None,
            model_override: None,
            context_tokens: None,
            context_window: None,
            last_seq: 0,
            phase_status: None,
        }
    }
}

impl LxOpenClawState {
    /// 切换会话/新建/跨模式时清空会话级瞬态，保留 `selected_agent` 与 `send_mode`。
    pub fn reset_session(&mut self) {
        self.queued.clear();
        self.message_meta.clear();
        self.history_has_more = false;
        self.pending_load_session_key = None;
        self.pending_load_agent_id = None;
        self.active_run_id = None;
        self.pending_create_prompt = None;
        self.pending_create_session = false;
        self.pending_rewind_refill = None;
        self.pending_delete_refill = None;
        self.pending_fork_refill = None;
        self.pending_approval_map.clear();
        self.pending_question_id = None;
        self.model_override = None;
        self.context_tokens = None;
        self.context_window = None;
        self.last_seq = 0;
        self.phase_status = None;
    }

    pub fn alloc_queue_id(&mut self) -> u64 {
        let id = self.next_queue_id;
        self.next_queue_id = self.next_queue_id.saturating_add(1).max(1);
        id
    }
}

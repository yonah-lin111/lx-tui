//! `LxEntry::Automation` 窗格级 OpenClaw 状态、发送策略、排队与面板模型。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::openclaw::OpenClawAgentInfo;
use crate::ui::text;

use super::slash::{PanelWindow, best_score};

/// OpenClaw 内存投影会话在 `LxChat.session_id` 中的统一前缀。
pub const OPENCLAW_SESSION_PREFIX: &str = "openclaw:";

/// 会话 ID 是否属于 OpenClaw 会话。
pub fn is_openclaw_session(id: &str) -> bool {
    id.starts_with(OPENCLAW_SESSION_PREFIX)
}

/// 将 `(gateway_id, sessionKey)` 格式化为防碰撞的本地投影会话 ID（`openclaw:<gateway_id>:<sessionKey>`）。
pub fn format_openclaw_session_id(gateway_id: &str, session_key: &str) -> String {
    let gw = gateway_id.trim();
    let gw = if gw.is_empty() { LOCAL_GATEWAY_ID } else { gw };
    format!("{OPENCLAW_SESSION_PREFIX}{gw}:{session_key}")
}

/// 解析 `openclaw:<gateway_id>:<sessionKey>`；兼容旧两段格式 `openclaw:<sessionKey>`（回退至 `local`）。
pub fn parse_openclaw_session_id<'a>(
    session_id: &'a str,
    known_gateways: &[&str],
) -> Option<(&'a str, &'a str)> {
    let rest = session_id.strip_prefix(OPENCLAW_SESSION_PREFIX)?;
    if rest.is_empty() {
        return None;
    }
    if let Some((first, tail)) = rest.split_once(':')
        && !tail.is_empty()
        && (first == LOCAL_GATEWAY_ID || known_gateways.contains(&first))
    {
        return Some((first, tail));
    }
    Some((LOCAL_GATEWAY_ID, rest))
}

/// 从 `openclaw:<gateway_id>:<sessionKey>` 或旧格式 `openclaw:<sessionKey>` 提取原始 Gateway `sessionKey`。
pub fn openclaw_session_key(id: &str) -> Option<&str> {
    parse_openclaw_session_id(id, &[]).map(|(_, key)| key)
}

/// 是否受保护的 Agent 主会话（`main` 或 `*:main` 不可删除，需使用 `/reset`）。
pub fn is_protected_main_session(key: &str) -> bool {
    let raw = openclaw_session_key(key).unwrap_or(key);
    raw == "main" || raw.ends_with(":main")
}

/// 运行中发送策略（`Shift+Tab` 或点击底边框右下角标签循环切换）。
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
}

/// `/agent` 分组面板中的单个主机 + Agent 候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawAgentPickerEntry {
    pub gateway_id: String,
    pub gateway_name: String,
    pub is_local: bool,
    pub agent: OpenClawAgentInfo,
}

/// `/agent` 多主机分组 Agent 选择面板状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenClawAgentPanel {
    pub query: String,
    pub all_entries: Vec<OpenClawAgentPickerEntry>,
    pub filtered: Vec<usize>,
    pub current: Option<(String, String)>,
    pub selected: usize,
    pub window: PanelWindow,
}

impl OpenClawAgentPanel {
    pub fn new(entries: Vec<OpenClawAgentPickerEntry>, current: Option<(String, String)>) -> Self {
        let filtered: Vec<usize> = (0..entries.len()).collect();
        let current_idx = current.as_ref().and_then(|(gw_id, agent_id)| {
            entries.iter().position(|entry| {
                entry.gateway_id == *gw_id
                    && (entry.agent.id == *agent_id || entry.agent.name == *agent_id)
            })
        });
        let selected = current_idx.unwrap_or(0);
        Self {
            query: String::new(),
            all_entries: entries,
            filtered,
            current,
            selected,
            window: PanelWindow::new(selected),
        }
    }

    /// 按 `query` 重新模糊过滤（同时匹配主机名/ID 与 Agent 名/ID）。
    pub fn refilter(&mut self, query: &str) {
        if self.query != query {
            self.query = query.to_string();
            self.window = PanelWindow::default();
        }
        if query.trim().is_empty() {
            self.filtered = (0..self.all_entries.len()).collect();
            self.window.clamp(self.filtered.len());
            self.selected = self.window.active;
            return;
        }
        let mut scored: Vec<(u32, usize)> = self
            .all_entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                entry_match_score(entry, query).map(|score| (score, index))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        self.filtered = scored.into_iter().map(|(_, index)| index).collect();
        self.window.clamp(self.filtered.len());
        self.selected = self.window.active;
    }

    /// 当前高亮的过滤后条目。
    pub fn active_entry(&self) -> Option<&OpenClawAgentPickerEntry> {
        self.filtered
            .get(self.selected)
            .and_then(|index| self.all_entries.get(*index))
    }

    /// 当前生效 `(gateway_id, agent_id)` 在 `filtered` 视图中的索引。
    pub fn current_filtered_index(&self) -> Option<usize> {
        let (gw_id, agent_id) = self.current.as_ref()?;
        self.filtered.iter().position(|&idx| {
            self.all_entries.get(idx).is_some_and(|entry| {
                entry.gateway_id == *gw_id
                    && (entry.agent.id == *agent_id || entry.agent.name == *agent_id)
            })
        })
    }

    /// 按过滤视图顺序返回可见条目。
    pub fn visible(&self) -> Vec<&OpenClawAgentPickerEntry> {
        self.filtered
            .iter()
            .filter_map(|index| self.all_entries.get(*index))
            .collect()
    }

    /// 过滤词非空但无匹配结果。
    pub fn is_filter_empty(&self) -> bool {
        !self.query.trim().is_empty() && self.filtered.is_empty()
    }

    pub fn sync_window(&mut self, window: PanelWindow) {
        self.window = window;
        self.selected = window.active;
    }
}

fn entry_match_score(entry: &OpenClawAgentPickerEntry, query: &str) -> Option<u32> {
    let trimmed = query.trim().to_lowercase();
    if trimmed.is_empty() {
        return Some(100);
    }
    let targets = [
        entry.gateway_name.as_str(),
        entry.gateway_id.as_str(),
        entry.agent.name.as_str(),
        entry.agent.id.as_str(),
    ];
    if let Some(whole) = best_score(&targets, &trimmed) {
        return Some(whole);
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() <= 1 {
        return None;
    }
    let mut total = 0u32;
    for token in tokens {
        let score = best_score(&targets, token)?;
        total = total.saturating_add(score);
    }
    Some(total)
}

/// Automation `/resume` 第一级主机选择面板中的单台 OpenClaw 候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawResumeHostEntry {
    pub gateway_id: String,
    pub name: String,
    pub address: String,
    pub status_tag: &'static str,
    pub connected: bool,
}

/// Automation `/resume` 第一级 OpenClaw 主机选择面板状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenClawResumeHostPanel {
    pub query: String,
    pub entries: Vec<OpenClawResumeHostEntry>,
    pub filtered: Vec<usize>,
    /// 当前窗格已绑定的主机 ID（行首 `❯` 标记）。
    pub current: Option<String>,
    pub window: PanelWindow,
}

impl OpenClawResumeHostPanel {
    pub fn new(
        entries: Vec<OpenClawResumeHostEntry>,
        current: Option<String>,
        initial_selected: Option<&str>,
    ) -> Self {
        let filtered: Vec<usize> = (0..entries.len()).collect();
        let active_target = initial_selected.or(current.as_deref());
        let active = active_target
            .and_then(|target| entries.iter().position(|entry| entry.gateway_id == target))
            .unwrap_or(0);
        Self {
            query: String::new(),
            entries,
            filtered,
            current,
            window: PanelWindow::new(active),
        }
    }

    /// 按 `query` 重新模糊过滤（同时匹配主机名、主机 ID 与 IP/端口地址）。
    pub fn refilter(&mut self, query: &str) {
        if self.query != query {
            self.query = query.to_string();
            self.window = PanelWindow::default();
        }
        if query.trim().is_empty() {
            self.filtered = (0..self.entries.len()).collect();
            self.window.clamp(self.filtered.len());
            return;
        }
        let mut scored: Vec<(u32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                resume_host_match_score(entry, query).map(|score| (score, index))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        self.filtered = scored.into_iter().map(|(_, index)| index).collect();
        self.window.clamp(self.filtered.len());
    }

    /// 当前高亮的过滤后主机项。
    pub fn active_entry(&self) -> Option<&OpenClawResumeHostEntry> {
        self.filtered
            .get(self.window.active)
            .and_then(|index| self.entries.get(*index))
    }

    /// 当前窗格已绑定主机在 `filtered` 视图中的索引。
    pub fn current_filtered_index(&self) -> Option<usize> {
        let current = self.current.as_deref()?;
        self.filtered.iter().position(|&idx| {
            self.entries
                .get(idx)
                .is_some_and(|entry| entry.gateway_id == current)
        })
    }

    /// 按过滤视图顺序返回可见主机列表。
    pub fn visible(&self) -> Vec<&OpenClawResumeHostEntry> {
        self.filtered
            .iter()
            .filter_map(|index| self.entries.get(*index))
            .collect()
    }

    /// 过滤词非空但无匹配结果。
    pub fn is_filter_empty(&self) -> bool {
        !self.query.trim().is_empty() && self.filtered.is_empty()
    }
}

fn resume_host_match_score(entry: &OpenClawResumeHostEntry, query: &str) -> Option<u32> {
    let trimmed = query.trim().to_lowercase();
    if trimmed.is_empty() {
        return Some(100);
    }
    let targets = [
        entry.name.as_str(),
        entry.gateway_id.as_str(),
        entry.address.as_str(),
        entry.status_tag,
    ];
    if let Some(whole) = best_score(&targets, &trimmed) {
        return Some(whole);
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() <= 1 {
        return None;
    }
    let mut total = 0u32;
    for token in tokens {
        let score = best_score(&targets, token)?;
        total = total.saturating_add(score);
    }
    Some(total)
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

/// 单个 `Lx` 窗格持有的 OpenClaw 会话、主机绑定、队列与交互挂起映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LxOpenClawState {
    pub selected_gateway: String,
    pub selected_agent: String,
    pub send_mode: OpenClawSendMode,
    pub queued: VecDeque<QueuedOpenClawMessage>,
    pub next_queue_id: u64,
    pub message_meta: HashMap<String, OpenClawMsgRef>,
    pub history_has_more: bool,
    pub pending_load_gateway_id: Option<String>,
    pub pending_load_session_key: Option<String>,
    pub pending_load_agent_id: Option<String>,
    pub pending_load_fallback_create: bool,
    /// Automation `/resume` 二级历史面板当前正在查看的目标主机 ID。
    pub resume_gateway_id: Option<String>,
    pub pending_resume_gateways: HashSet<String>,
    pub active_run_id: Option<String>,
    pub pending_create_prompt: Option<(String, Vec<PathBuf>)>,
    pub pending_create_session: bool,
    /// 最近一次懒创建会话的尝试序号；仅匹配该序号的回执才可消费创建流程。
    pub pending_create_attempt_id: Option<u64>,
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
            selected_gateway: LOCAL_GATEWAY_ID.to_string(),
            selected_agent: String::new(),
            send_mode: OpenClawSendMode::default(),
            queued: VecDeque::new(),
            next_queue_id: 1,
            message_meta: HashMap::new(),
            history_has_more: false,
            pending_load_gateway_id: None,
            pending_load_session_key: None,
            pending_load_agent_id: None,
            pending_load_fallback_create: false,
            resume_gateway_id: None,
            pending_resume_gateways: HashSet::new(),
            active_run_id: None,
            pending_create_prompt: None,
            pending_create_session: false,
            pending_create_attempt_id: None,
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
    /// 切换会话/新建/跨模式时清空会话级瞬态，保留 `selected_gateway`、`selected_agent` 与 `send_mode`。
    pub fn reset_session(&mut self) {
        self.queued.clear();
        self.message_meta.clear();
        self.history_has_more = false;
        self.pending_load_gateway_id = None;
        self.pending_load_session_key = None;
        self.pending_load_agent_id = None;
        self.pending_load_fallback_create = false;
        self.resume_gateway_id = None;
        self.pending_resume_gateways.clear();
        self.active_run_id = None;
        self.pending_create_prompt = None;
        self.pending_create_session = false;
        self.pending_create_attempt_id = None;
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

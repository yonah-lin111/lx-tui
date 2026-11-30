//! lx 页状态与多行文本输入编辑模型。

use crate::app::markdown::BlockPanel;
use crate::app::paste::{
    ExpandedPastes, PastePanel, TextPastePanel, clamp_cursor, snap_pasted_range,
};
#[cfg(test)]
use crate::app::paste::{PasteAction, PasteCandidate};
use crate::app::selection::SelectionUnit;

pub mod agent;
pub mod approval;
pub mod ask;
pub mod btw;
pub mod chat;
pub mod compact;
pub mod composer;
pub mod connect;
pub mod cwd_switch;
pub mod detail;
mod edit;
mod folded;
mod history;
pub mod hooks;
pub mod hybrid;
pub mod mcp;
pub mod mention;
pub mod model_switch;
pub mod openclaw;
mod panels;
pub mod permission_switch;
pub mod recap;
pub mod refer;
pub mod report;
pub mod rewind;
mod selection;
pub mod shell;
pub mod slash;
pub mod stop;
pub mod task;
pub mod web;

use history::HistoryBrowse;
pub(crate) use history::HistoryMove;
pub use hooks::{
    HOOK_REVEAL_DELAY_MS, HookEventView, HooksCatalogSnapshot, HooksEventRow, HooksPanel,
    HooksPanelStage, LiveHookPhase, LiveHookRun, LxHooksState,
};
pub use shell::LxInputMode;

pub use agent::{AgentsState, MAX_RESIDENT_SUBAGENT_CHATS, SubagentReportView, SubagentRun};
pub use approval::{
    ApprovalAction, ApprovalOption, ApprovalState, ExternalApprovalKind, ExternalApprovalOption,
    ExternalUrlDecision,
};
pub use ask::{AskEditor, AskHit, AskState, AskWheelZone};
pub use btw::{BtwTargetView, BtwThreadState, LxBtw};
pub use chat::SHELL_SLOT;
pub use chat::{
    AskAnsweredView, AskDetailView, AssistantStepView, CardSection, CardTarget, ChatMessageView,
    ChatPartView, CommandView, CwdToolDetailView, DiffHunkView, DiffLineView,
    ExternalToolDetailView, FileChangeView, FileDiffDetailView, FileDiffView, FrozenModel,
    GeneratedImageOriginal, HybridToolDetailView, InputHintLevel, InteractionAction, LxChat,
    McpDetailView, McpImageView, ModelsSnapshot, OriginalImageDownloadState, PendingShell,
    PlanSnapshotView, PlanStepView, ProcessInteractionView, ProcessStateView, QueuedSubmission,
    RequestKey, RequestState, RetryStatus, SearchDetailView, SearchMatchView, SubagentDetailView,
    ToolCallView, ToolDetailView, ToolStatus, ToolSummary, UserShellView, WebSearchDetailView,
};
pub use compact::{CompactNoticeView, LxCompact};
pub use composer::DetailComposer;
pub use connect::{
    ConnectManageAction, ConnectPanel, ConnectPromptStep, ConnectProviderEntry, ConnectStage,
};
pub use cwd_switch::{CwdSwitchNoticeView, LxCwdSwitch};
pub use detail::{
    DetailRewindExecution, DetailRewindKind, DetailRewindPlan, DetailRewindState, DetailTarget,
};
pub use hybrid::{
    ExternalAgentMentionEntry, ExternalAgentRunView, ExternalAgentsState, ExternalWaitingKind,
    external_chat,
};
pub use mcp::{McpCatalogEntry, McpPanel, McpPanelEntry, McpRuntimeState, McpServerState};
pub use mention::{
    ExternalMentionCandidate, ExternalModelAction, LxMention, LxMentionView, SubagentMentionItem,
    SubagentRunMentionEntry,
};
pub use model_switch::{LxModelSwitch, ModelSwitchNoticeView};
pub use openclaw::{
    LxOpenClawState, OPENCLAW_SESSION_PREFIX, OpenClawAgentPanel, OpenClawAgentPickerEntry,
    OpenClawMsgRef, OpenClawQueuePanel, OpenClawResumeHostEntry, OpenClawResumeHostPanel,
    OpenClawSendMode, OpenClawTaskScope, OpenClawTaskTab, QueuedOpenClawMessage,
    format_openclaw_session_id, is_openclaw_session, is_protected_main_session,
    openclaw_session_key, parse_openclaw_session_id,
};
pub use permission_switch::{LxPermissionSwitch, PermissionSwitchNoticeView};
pub use recap::{LxRecap, MessageRecapView, RecapPending};
pub use report::{ReportAction, ReportPanel, WebReportPanel, WebReportTarget};
pub use rewind::{
    LxRewind, RewindAction, RewindExecution, RewindNoticeView, RewindPanel, RewindScope,
    RewindTarget, RewindTargetKind, SnapshotState,
};
pub use slash::{
    ForkEntry, ForkPanel, HistoryEntry, HistoryPanel, ModelCandidate, ModelPicker,
    ModelPickerStage, PanelWindow, PermissionPicker, SlashCommand, SlashEntry, SlashPanel,
    permission_candidates,
};
pub use stop::{StopAction, StopAvailability, StopPanel};
pub use task::{AgentFilter, ProcessEntry, TaskPage, TaskTab};
pub use web::{
    AI_WEB_DEEPSEEK_SESSION_PREFIX, AI_WEB_GEMINI_SESSION_PREFIX, AI_WEB_GROK_SESSION_PREFIX,
    AI_WEB_SESSION_PREFIX, AiWebConfig, AiWebPromptIndicator, AiWebSite, DeepseekThinkingMode,
    GeminiThinkingLevel, GeminiWebModel, GrokWebModel, WebReportRunning, ai_web_remote_session,
    is_ai_web_session, resolve_ai_web_prompt_indicator,
};

/// lx 页四个入口：原生 agent、混合 agent、自动化 agent、AI Web。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LxEntry {
    Native,
    Hybrid,
    Automation,
    AiWeb,
}

impl LxEntry {
    /// 四个入口的显示顺序。
    pub const ALL: [LxEntry; 4] = [
        LxEntry::Native,
        LxEntry::Hybrid,
        LxEntry::Automation,
        LxEntry::AiWeb,
    ];

    /// 首页 `→` 循环切换到下一个模式（`Native → Hybrid → Automation → AiWeb → Native`）。
    pub const fn next(self) -> Self {
        match self {
            Self::Native => Self::Hybrid,
            Self::Hybrid => Self::Automation,
            Self::Automation => Self::AiWeb,
            Self::AiWeb => Self::Native,
        }
    }

    /// 首页 `←` 循环切换到上一个模式（`Native → AiWeb → Automation → Hybrid → Native`）。
    pub const fn prev(self) -> Self {
        match self {
            Self::Native => Self::AiWeb,
            Self::Hybrid => Self::Native,
            Self::Automation => Self::Hybrid,
            Self::AiWeb => Self::Automation,
        }
    }

    /// 是否使用本地 `lx` 对话与工具管线（`Native` 与 `Hybrid`）。
    pub const fn uses_local_chat(self) -> bool {
        matches!(self, Self::Native | Self::Hybrid)
    }

    /// 是否启用 Hybrid 外部 Agent 编排能力（`hybrid_agent` 工具、`@` External Tab、`TaskPage` External Tab）。
    pub const fn is_hybrid(self) -> bool {
        matches!(self, Self::Hybrid)
    }
}

/// 首页资源计数的一类（MCP server / skill）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupCount {
    /// 配置中的总数；0 表示未配置。
    pub total: usize,
    /// 已就绪数量。
    pub ready: usize,
    /// 失败或需要登录的数量。
    pub errors: usize,
    /// 首次启动/重载是否仍在进行。
    pub loading: bool,
}

/// 首页展示的 AGENTS.md、MCP 与 skill 启动计数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupCounts {
    /// 当前工作区生效（非空）的全局 + 项目级 AGENTS.md 文件数量。
    pub agents_md: usize,
    pub mcp: StartupCount,
    pub skills: StartupCount,
}

/// lx 页交互状态：选中入口、多行输入缓冲与 markdown 块命令面板；每个 lx 窗格各持一份。
#[derive(Debug)]
pub struct Lx {
    /// 当前选中入口；首页可由鼠标或空输入 `←`/`→` 切换，`/resume` 按会话模式自动切换，重启复位为 Native。
    pub entry: LxEntry,
    /// 是否锁定为纯 Web 模式（右侧统一容器 `Web` Tab 使用）：隐藏 4 个一级入口行与 `/exit`。
    pub web_only: bool,
    /// AI Web 入口当前选中的目标站点。
    pub ai_web_site: AiWebSite,
    /// 欢迎页选中 `Web` 时，焦点是否位于二级站点行（`DeepSeek / Gemini / Grok`）。
    ///
    /// `false`（默认）：下划线在 `Web` 下方，`←`/`→` 切换一级入口；
    /// `true`：`Web` 下划线消失、下划线落在当前站点下方，`←`/`→` 切换站点。
    pub ai_web_site_focus: bool,
    /// AI Web 各站点的模型与思考等级配置（纯内存态，不写库）。
    pub ai_web_config: AiWebConfig,
    /// AI Web 撤回（`/rewind`）后待下一轮在网页端原地编辑的用户消息下标（0 基）。
    pub ai_web_edit_user_index: Option<usize>,
    /// AI Web 撤回（`/rewind`）时该轮原有的云端历史附件名（供重发时比对保留或移除网页卡片）。
    pub ai_web_edit_cloud_files: Vec<String>,
    /// 当前 AI Web 会话首轮是否已注入提示词；首页未开始对话时为 `None`（随全局开关实时联动），
    /// 首轮发送或 `/resume` 加载云端历史后锁定为 `Some(bool)`。
    pub ai_web_session_prompt_injected: Option<bool>,
    /// 多行输入内容；Shell 模式下只存命令正文（不含 `!` 前缀）。
    pub input: String,
    /// 当前编辑模式；仅首个非空白字符决定，正文中的 `！` 不触发。
    input_mode: LxInputMode,
    /// 输入内容修订号：任何正文/模式改动单调递增，undo/redo 也不回退。
    revision: u64,
    /// 光标字节偏移；恒位于字符边界。
    pub cursor: usize,
    /// 输入框内容宽度（列）；按几何同步，用于软换行与视觉行移动。未同步前视为不换行。
    width: u16,
    /// 输入框可视高度（内容行）；按几何同步，用于滚动钳制。
    height: usize,
    /// 视口首视觉行索引；滚轮与光标跟随共同维护。
    scroll: usize,
    /// 输入框文本选择原点区间与粒度 `(origin_start, origin_end, unit)`。
    text_selection: Option<(usize, usize, SelectionUnit)>,
    /// markdown 块命令面板；光标处触发时打开。
    pub panel: Option<BlockPanel>,
    /// 路径粘贴参照面板；与 `panel` 互斥，同一时刻至多一个打开。
    paste: Option<LxPaste>,
    /// 长文本粘贴面板；与 `paste` / `panel` 互斥。
    text_paste: Option<LxTextPaste>,
    /// 已展开的折叠粘贴芯片集合（纯视图状态，不落库、不入撤销栈）。
    expanded_pastes: ExpandedPastes,
    /// 展开芯片预览区内的选区（投影文本字节起止）。
    preview_selection: Option<(usize, usize)>,
    /// 正在按住/拖拽的展开芯片 `(id, occurrence, display_range)`。
    preview_drag: Option<(u64, usize, std::ops::Range<usize>)>,
    /// `@` 文件提及面板：扫描根、缓存与候选；与块面板/粘贴面板互斥。
    mention: LxMention,
    /// 字母快捷输入面板（由正文已出现的引用与会话历史生成候选）。
    pub refer: Option<crate::app::markdown::ReferPanel>,
    /// 快捷面板压制标记：Esc 关闭或确认插入后，等待下一次编辑/移动再重算。
    pub refer_suppressed: bool,
    /// `/` 命令面板（model/resume/new）；与块面板/粘贴/提及面板互斥。
    pub slash: Option<super::lx::SlashPanel>,
    /// 聊天会话状态：会话引用、历史视图与请求状态机。
    pub chat: LxChat,
    /// 本窗格派发的子 agent 展示态（面板关闭时依然保留）。
    pub agents: AgentsState,
    /// 本窗格会话管理的外部 ACP Agent 运行视图（仅 Hybrid 会话使用）。
    pub external_agents: ExternalAgentsState,
    /// `@` External 二级模型选择后待派发的动作（实时切换实例模型或保存目录默认模型）。
    pub pending_external_model: Option<ExternalModelAction>,
    /// 最新轮次撤销：待命、目标选择、动作面板与执行中。
    pub rewind: LxRewind,
    /// 详情（Agents / BTW）撤销的待确认计划与执行中状态。
    pub detail_rewind: DetailRewindState,
    /// 上下文压缩：检查点、展开状态与执行中标记（只读视图，IO 在事件层）。
    pub compact: LxCompact,
    /// 会话中途模型切换记录与展开状态。
    pub model_switch: LxModelSwitch,
    /// 会话中途沙箱权限切换记录与展开状态。
    pub permission_switch: LxPermissionSwitch,
    /// 会话工作目录切换状态（生效目录、已批准外部目录、切换记录与展开状态）。
    pub cwd_switch: LxCwdSwitch,
    /// 本会话回顾：已生成条目、在途请求与自动触发进度。
    pub recap: LxRecap,
    /// 运行时 Hook 状态机（300ms/600ms 防闪烁、持久化卡片与待审查计数）。
    pub hooks: LxHooksState,
    /// 本页自己的 toast 槽；`Some` 时覆盖绘制在**窗格内容区内部**。
    pub toast: Option<crate::app::toast::Toast>,
    /// 后台任务页面；`Some` 表示当前窗格正停在该页。
    pub task: Option<TaskPage>,
    /// 当前挂起的 ask 面板；`None` 表示输入框正常显示。
    pub ask: Option<AskState>,
    /// 并发提问的 FIFO 待答队列（主 Agent 与多个外部实例同时提问时排队）。
    pub ask_queue: std::collections::VecDeque<AskState>,
    /// 待处理的沙箱审批（FIFO，队首展示）。
    pub approvals: std::collections::VecDeque<ApprovalState>,
    /// 本会话的沙箱模式覆盖（None = 跟随全局默认）。
    pub sandbox_mode: Option<crate::config::sandbox::SandboxMode>,
    /// 本会话已批准裸跑的精确命令（token 序列；`/permission` 切档时清空）。
    pub sandbox_exact_rules: Vec<Vec<String>>,
    /// 本会话已批准的前缀规则（模型 `prefix_rule`）。
    pub sandbox_prefix_rules: Vec<Vec<String>>,
    /// 本会话内存态自动放行全部权限审批（不落库、不写 `default.rules`，切会话/切档/重启失效）。
    pub sandbox_allow_all: bool,
    /// 旁路问答（`/btw`）视图缓存：按主 QA 隔离的线程与独立草稿。
    pub btw: LxBtw,
    /// `Automation`（OpenClaw）窗格级状态、发送策略与待发队列。
    pub openclaw: LxOpenClawState,
    /// AI Web `/report` 报告生成在途状态。
    pub web_report: Option<WebReportRunning>,
    /// 纯文本缓冲：不识别 shell 前缀、不弹 markdown/提及/斜杠面板。
    plain: bool,
    /// 旁路输入缓冲：不识别 shell 前缀（其余编辑/提及/markdown 面板保持）。
    no_shell: bool,
    /// 旁路 composer 的 `@` 实例列表由主编辑器注入（本身没有 `agents`）。
    mention_runs_external: bool,
    /// 是否允许打开 `@` / `/` / 粘贴 / 引用等编辑面板。
    allow_panels: bool,
    /// 是否允许 `/` 命令面板（Agents composer 在 `allow_panels=false` 下单独放行）。
    slash_enabled: bool,
    /// Agents 追问 composer：只开 `@`（4 Tab、朴素插入），其余编辑浮层保持关闭。
    mention_minimal: bool,
    /// 本会话正在运行的后台任务数（底部状态行指标）。
    pub background_tasks: usize,
    /// 首页资源计数：MCP server 与 skill 的加载/失败状态。
    pub startup: StartupCounts,
    /// 本窗格手动禁用的 MCP server 名称集合（仅内存，跨会话保持，新分屏默认为空）。
    disabled_mcp_servers: std::collections::BTreeSet<String>,
    /// 撤销历史（上限 `LX_HISTORY_LIMIT`）。
    undo: Vec<LxSnapshot>,
    /// 重做历史。
    redo: Vec<LxSnapshot>,
    /// 已发送 prompt 的历史浏览态（游标 + 进入浏览前的草稿）。
    history: HistoryBrowse,
}

/// 软换行后的一个视觉行：投影显示文本中的字节区间 `[start, end)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LxRow {
    pub start: usize,
    pub end: usize,
    /// 续行相对内容起点的悬挂缩进列数（首行与非列表行恒为 0）。
    pub hang: u16,
}

/// 在途路径粘贴：参照面板与占位插入现场。
#[derive(Debug)]
struct LxPaste {
    panel: PastePanel,
    /// 占位插入前的重做栈；`snapshot` 会清空它，取消必须原样还回。
    redo: Vec<LxSnapshot>,
}

/// 在途长文本粘贴：选择面板（确认前不改动输入缓冲区）。
#[derive(Debug)]
struct LxTextPaste {
    panel: TextPastePanel,
}

/// lx 输入缓冲的一份快照（文本 + 光标 + 模式），供撤销/重做。
#[derive(Debug, Clone)]
struct LxSnapshot {
    text: String,
    cursor: usize,
    mode: LxInputMode,
}

/// 撤销历史上限。
const LX_HISTORY_LIMIT: usize = 200;

impl Default for Lx {
    fn default() -> Self {
        Self::new()
    }
}

impl Lx {
    pub fn new() -> Self {
        Self::build(false)
    }

    /// 当前会话是否存在可滚动的历史内容（对齐渲染层的 `HistorySource::has_history`）。
    pub fn has_history_content(&self) -> bool {
        !self.chat.messages.is_empty()
            || !self.chat.notices.is_empty()
            || !self.compact.is_empty()
            || self.compact.is_running()
            || !self.model_switch.is_empty()
            || !self.permission_switch.is_empty()
            || self
                .cwd_switch
                .switches
                .iter()
                .any(|sw| sw.source == crate::db::chat::CwdSwitchSource::User)
            || !self.recap.is_empty()
            || !self.hooks.is_empty()
    }

    /// 纯文本缓冲：`!` 只是普通字符，也不触发任何面板（`ask` 手写答案用）。
    pub fn plain() -> Self {
        Self::build(true)
    }

    /// 旁路问答输入缓冲：保留 markdown/提及/粘贴面板，只禁用 shell 前缀。
    ///
    /// 该编辑器由 [`LxBtw`] 的线程惰性持有，不参与主输入框草稿。
    pub fn composer() -> Self {
        let mut lx = Self::build(false);
        lx.no_shell = true;
        lx.mention_runs_external = true;
        lx
    }

    /// Agents 追问输入缓冲：文本编辑 + `@` 提及（4 Tab、朴素插入）+ `/` 命令面板；
    /// markdown 块面板、路径粘贴参照面板保持关闭。
    pub fn agent_composer() -> Self {
        let mut lx = Self::build(false);
        lx.no_shell = true;
        lx.allow_panels = false;
        lx.slash_enabled = true;
        lx.mention_minimal = true;
        lx
    }

    fn build(plain: bool) -> Self {
        Self {
            entry: LxEntry::Native,
            web_only: false,
            ai_web_site: AiWebSite::Deepseek,
            ai_web_site_focus: false,
            ai_web_config: AiWebConfig::default(),
            ai_web_edit_user_index: None,
            ai_web_edit_cloud_files: Vec::new(),
            ai_web_session_prompt_injected: None,
            input: String::new(),
            input_mode: LxInputMode::Chat,
            revision: 0,
            cursor: 0,
            width: u16::MAX,
            height: usize::MAX,
            scroll: 0,
            text_selection: None,
            panel: None,
            paste: None,
            text_paste: None,
            expanded_pastes: ExpandedPastes::default(),
            preview_selection: None,
            preview_drag: None,
            mention: LxMention::default(),
            refer: None,
            refer_suppressed: false,
            slash: None,
            chat: LxChat::new(),
            agents: AgentsState::default(),
            external_agents: ExternalAgentsState::default(),
            pending_external_model: None,
            rewind: LxRewind::default(),
            detail_rewind: DetailRewindState::default(),
            compact: LxCompact::default(),
            model_switch: LxModelSwitch::default(),
            permission_switch: LxPermissionSwitch::default(),
            cwd_switch: LxCwdSwitch::default(),
            recap: LxRecap::default(),
            hooks: LxHooksState::default(),
            toast: None,
            task: None,
            ask: None,
            ask_queue: std::collections::VecDeque::new(),
            approvals: std::collections::VecDeque::new(),
            sandbox_mode: None,
            sandbox_exact_rules: Vec::new(),
            sandbox_prefix_rules: Vec::new(),
            sandbox_allow_all: false,
            btw: LxBtw::default(),
            openclaw: LxOpenClawState::default(),
            web_report: None,
            plain,
            no_shell: false,
            mention_runs_external: false,
            allow_panels: true,
            slash_enabled: true,
            mention_minimal: false,
            background_tasks: 0,
            startup: StartupCounts::default(),
            disabled_mcp_servers: std::collections::BTreeSet::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            history: HistoryBrowse::default(),
        }
    }

    /// 当前窗格已禁用的 MCP server 集合。
    pub fn disabled_mcp_servers(&self) -> &std::collections::BTreeSet<String> {
        &self.disabled_mcp_servers
    }

    /// 判断指定 MCP server 在当前窗格是否被禁用。
    pub fn is_mcp_server_disabled(&self, name: &str) -> bool {
        self.disabled_mcp_servers.contains(name)
    }

    /// 设置指定 MCP server 在当前窗格的禁用状态；返回状态是否发生变化。
    pub fn set_mcp_server_disabled(&mut self, name: &str, disabled: bool) -> bool {
        let changed = if disabled {
            self.disabled_mcp_servers.insert(name.to_string())
        } else {
            self.disabled_mcp_servers.remove(name)
        };
        if changed {
            let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
            self.mention.set_disabled_mcp_servers(
                self.disabled_mcp_servers.clone(),
                &masked,
                self.cursor,
            );
        }
        changed
    }

    /// 清空子 agent 展示态（会话切换/新建时随会话一起复位）。
    pub fn clear_agents(&mut self) {
        self.agents = AgentsState::default();
        self.detail_rewind.clear();
        self.sync_mention_subagent_runs();
    }

    /// 清空外部 ACP Agent 展示态（会话切换/新建/切入口时随会话一起复位）。
    pub fn clear_external_agents(&mut self) {
        self.external_agents.clear();
        self.sync_mention_external_runs();
    }

    /// 清除撤销状态，并关闭 `/rewind` 动作面板。
    pub fn clear_rewind(&mut self) {
        self.rewind.clear();
        if matches!(self.slash, Some(slash::SlashPanel::Rewind(_))) {
            self.slash = None;
        }
    }

    /// 重置会话级沙箱状态（模式覆盖、精确/前缀规则、内存全放行开关、待决审批、已批准外部目录与权限切换记录）。
    pub fn reset_session_sandbox_state(&mut self) {
        self.sandbox_mode = None;
        self.sandbox_exact_rules.clear();
        self.sandbox_prefix_rules.clear();
        self.sandbox_allow_all = false;
        self.approvals.clear();
        self.permission_switch.reset();
        self.cwd_switch.clear_approved_external_dirs();
    }

    /// 同步输入框内容宽度（列）与可视高度（内容行）；用于软换行、视觉行移动与滚动。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width.max(1);
        self.height = usize::from(height.max(1));
        self.scroll_cursor_into_view();
    }

    /// 输入框内容宽度（列）；ask 面板同步手写编辑缓冲的软换行宽度用。
    pub fn input_width(&self) -> u16 {
        self.width
    }

    /// 是否有挂起的 `ask` 面板（输入分支、标签页标记与 sweep 共用）。
    pub fn has_pending_ask(&self) -> bool {
        self.ask.is_some()
    }

    /// 映射当前 lx 会话的运行状态（阻塞优先于运行，其余为空闲）。
    pub fn agent_state(&self) -> crate::detect::AgentState {
        use crate::detect::AgentState;
        let request_busy = self
            .chat
            .request
            .is_busy_for_session(self.chat.session_id.as_deref());
        let streaming = match &self.chat.request {
            crate::app::state::lx::chat::RequestState::Streaming { key, .. }
            | crate::app::state::lx::chat::RequestState::Finishing { key, .. } => {
                self.chat.session_id.as_deref() == Some(key.session.as_str())
            }
            _ => self.chat.status.streaming,
        };
        if self.has_pending_ask() || !self.approvals.is_empty() || self.agents.blocked_count() > 0 {
            AgentState::Blocked
        } else if streaming
            || request_busy
            || self.chat.loading_session
            || self.chat.has_running_shell()
            || self.compact.is_running()
            || self.recap.pending.is_some()
            || self.rewind.is_executing()
            || (!self.chat.main_stopped && self.agents.running_count() > 0)
            || self.external_agents.running_count() > 0
        {
            AgentState::Working
        } else {
            AgentState::Idle
        }
    }

    /// 输入框视口首视觉行索引。
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// 当前编辑模式。
    pub fn input_mode(&self) -> LxInputMode {
        self.input_mode
    }

    /// 输入内容修订号（单调递增；供 shell 草稿 ACK 比对）。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 标记主输入框的 `@` 文件缓存过期（工具写盘/重新聚焦）。
    pub fn mark_mention_cache_dirty(&mut self) {
        self.mention.mark_cache_dirty();
    }

    /// 当前生效的编辑器：BTW 标签页显示时是其独立 composer，否则是主输入框。
    ///
    /// 渲染/命中/提及面板都通过它读取文本与面板状态；几何仍由外层 `layout` 决定，
    /// 因此 composer 不会重新计算整页布局。
    pub fn active_editor(&self) -> &Lx {
        if self.btw_editing()
            && let Some(composer) = self.btw.active_composer()
        {
            return composer;
        }
        if self.agents_editing()
            && let Some(agent_id) = self.agent_edit_id()
            && let Some(composer) = self.agents.composer(agent_id)
        {
            return composer.editor();
        }
        self
    }

    /// 后台面板当前是否停在 BTW 标签页。
    pub fn is_btw_tab(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|page| page.tab == task::TaskTab::Btw)
    }

    /// 是否停留在 lx 首页（未绑定会话、无历史记录、非加载中且无任务/审批/ask 接管）。
    pub fn is_home(&self) -> bool {
        self.chat.session_id.is_none()
            && self.chat.messages.is_empty()
            && self.chat.notices.is_empty()
            && self.compact.checkpoints.is_empty()
            && !self.compact.is_running()
            && !self.chat.loading_session
            && self.task.is_none()
            && self.approvals.is_empty()
            && self.ask.is_none()
    }

    /// 当前是否允许在 Web 首页用 `Shift+Tab` 切换提示词注入开关。
    ///
    /// 相比 `is_home()`：
    /// 1. 允许输入框非空（用户已打草稿仍可一键切换）；
    /// 2. 允许 `/rewind` 撤回第 1 轮后 `messages.is_empty()` 且保留 `session_id` 的首页态。
    pub fn is_web_home_toggleable(&self) -> bool {
        self.entry == LxEntry::AiWeb
            && self.chat.messages.is_empty()
            && self.chat.notices.is_empty()
            && !self.chat.loading_session
            && !self.chat.request.is_busy()
            && self.web_report.is_none()
            && self.task.is_none()
            && self.approvals.is_empty()
            && self.ask.is_none()
    }

    /// 后台面板当前是否停在 Agents 标签页。
    pub fn is_agents_tab(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|page| page.tab == task::TaskTab::Agents)
    }

    /// 后台面板当前是否停在 External 标签页。
    pub fn is_external_tab(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|page| page.tab == task::TaskTab::External)
    }

    /// BTW 页签是否处于编辑态。
    pub fn btw_editing(&self) -> bool {
        self.is_btw_tab() && self.btw.editing
    }

    /// Agents 页签是否处于编辑态。
    pub fn agents_editing(&self) -> bool {
        self.is_agents_tab()
            && self
                .task
                .as_ref()
                .is_some_and(|page| page.agent_edit.is_some())
    }

    /// 当前正在编辑的 agent_id。
    pub fn agent_edit_id(&self) -> Option<&str> {
        self.task
            .as_ref()
            .filter(|page| page.tab == task::TaskTab::Agents)
            .and_then(|page| page.agent_edit.as_deref())
    }

    /// 在「当前生效的编辑器」上执行一次闭包：编辑态落到独立 composer，否则落到主输入框。
    pub fn with_active_editor<R>(&mut self, f: impl FnOnce(&mut Lx) -> R) -> R {
        if self.btw_editing()
            && let Some(composer) = self.btw.active_composer_mut()
        {
            return f(composer);
        }
        if self.agents_editing()
            && let Some(agent_id) = self.agent_edit_id().map(str::to_string)
            && let Some(composer) = self.agents.composer_mut(&agent_id)
        {
            return f(composer.editor_mut());
        }
        f(self)
    }

    /// 完整输入文本：普通模式为正文，shell 模式为 `!` + 正文。
    pub fn serialized_input(&self) -> String {
        shell::serialize(self.input_mode, &self.input)
    }

    /// 是否处于 shell 模式。
    pub fn shell_mode(&self) -> bool {
        self.input_mode == LxInputMode::Shell
    }

    /// 是否为纯文本缓冲（`ask` 手写答案用：不识别 shell 前缀、不弹面板、不做列表缩进）。
    pub fn is_plain(&self) -> bool {
        self.plain
    }

    /// 退出 shell 模式（保留正文），返回是否确实退出。
    pub fn exit_shell(&mut self) -> bool {
        if self.input_mode != LxInputMode::Shell {
            return false;
        }
        self.snapshot();
        self.input_mode = LxInputMode::Chat;
        self.refresh_panel();
        true
    }

    /// 用完整文本替换草稿（历史召回、排队恢复共用同一模式识别）。
    pub fn import_full_text(&mut self, text: &str) {
        self.text_paste = None;
        self.clear_expanded_pastes();
        let (mode, body) = self.resolve_input_mode(text);
        if self.input == body && self.input_mode == mode {
            self.cursor = self.input.len();
            self.text_selection = None;
            self.scroll_cursor_into_view();
            return;
        }
        self.snapshot();
        self.input = body;
        self.input_mode = mode;
        self.cursor = self.input.len();
        self.text_selection = None;
        self.scroll_cursor_into_view();
        self.refresh_panel();
    }

    /// 记录一次内容或模式改动（修订号只增不减）。
    pub(super) fn touch(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    /// 新插入的文本若以首个非空白 `!`/`！` 开头，吸收该标记并进入 shell 模式。
    ///
    /// `AI Web` 与 `Automation` 模式下不支持本地 shell，保持普通对话输入。
    pub(super) fn adopt_shell_prefix(&mut self) {
        if self.plain
            || self.no_shell
            || matches!(self.entry, LxEntry::AiWeb | LxEntry::Automation)
            || self.input_mode == LxInputMode::Shell
        {
            return;
        }
        let Some(offset) = shell::marker_offset(&self.input) else {
            return;
        };
        let Some(marker) = self.input[offset..].chars().next() else {
            return;
        };
        self.input.remove(offset);
        if self.cursor > offset {
            self.cursor = self.cursor.saturating_sub(marker.len_utf8());
        }
        self.input_mode = LxInputMode::Shell;
        self.panel = None;
        self.paste = None;
        self.text_paste = None;
        self.slash = None;
        self.mention.suppress();
        self.text_selection = None;
        self.touch();
    }

    /// 退出 Shell 输入模式回到普通对话模式（切换至不支持本地 Shell 的入口时使用）。
    /// 同步将撤销/重做栈中的 Shell 快照归一化为 Chat，避免切入无 Shell 入口后按撤销恢复 Shell 模式。
    pub fn exit_shell_mode(&mut self) {
        for snap in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if snap.mode == LxInputMode::Shell {
                snap.mode = LxInputMode::Chat;
            }
        }
        if self.input_mode == LxInputMode::Shell {
            self.input_mode = LxInputMode::Chat;
            self.touch();
        }
    }

    /// 当前编辑器上下文允许的灰色参数提示（`/report ` 仅在 AI Web 主输入框或详情 composer 生效；
    /// `/cd ` 仅在 Native / Hybrid 主输入框生效）。
    pub fn active_argument_hint(&self) -> Option<&'static str> {
        let allow_report = self.entry == LxEntry::AiWeb || self.no_shell;
        let hint = slash::active_argument_hint_for(&self.input, allow_report)?;
        if hint == crate::ui::text::LX_CD_ARG_HINT
            && (self.plain || self.no_shell || !self.entry.uses_local_chat())
        {
            return None;
        }
        Some(hint)
    }

    /// 滚轮滚动输入框视口（正数向下）；返回视口是否移动。
    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let max = self.max_scroll();
        let next = (self.scroll.min(max) as isize)
            .saturating_add(delta)
            .clamp(0, max as isize) as usize;
        let moved = next != self.scroll;
        self.scroll = next;
        moved
    }

    /// 真实内容的最大滚动偏移。
    pub(super) fn max_scroll(&self) -> usize {
        self.visual_rows().len().saturating_sub(self.height.max(1))
    }

    /// 调整滚动量，保证光标所在视觉行可见。
    pub(super) fn scroll_cursor_into_view(&mut self) {
        let (row, _) = self.cursor_visual();
        let height = self.height.max(1);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll.saturating_add(height) {
            self.scroll = row + 1 - height;
        }
        self.scroll = self.scroll.min(self.max_scroll());
    }

    /// 直接设置视口滚动偏移（滚动条点击/拖拽）；越界钳到可滚动范围。
    pub fn scroll_to(&mut self, offset: usize) {
        self.scroll = offset.min(self.max_scroll());
    }

    /// 在指定视觉行/内容列开始输入框文本选择：光标落到该单元格并登记锚点。
    pub fn begin_text_selection(&mut self, row: usize, col: u16) {
        self.begin_text_selection_with_clicks(row, col, 1);
    }

    /// 按连续点击次数（1=单字、2=选词、3=选逻辑行）在指定视觉行/内容列开始输入框文本选择。
    pub fn begin_text_selection_with_clicks(&mut self, row: usize, col: u16, clicks: u8) {
        self.preview_selection = None;
        self.preview_drag = None;
        let offset = self.offset_at_cell(row, col);
        let unit = SelectionUnit::from_clicks(clicks);
        let (start, end) = unit.byte_range(&self.input, offset);
        let snapped = snap_pasted_range(&self.input, start..end);
        self.cursor = snapped.end;
        self.text_selection = Some((snapped.start, snapped.end, unit));
        self.panel = None;
        self.mention.suppress();
        self.scroll_cursor_into_view();
    }

    /// 拖拽扩展输入框选区：按当前选区粒度（单字/词/逻辑行）延伸光标、保留初始原点区间。
    pub fn drag_text_selection(&mut self, row: usize, col: u16) {
        let Some((origin_start, _origin_end, unit)) = self.text_selection else {
            return;
        };
        let proj = self.projection();
        let disp = self.display_offset_at_cell(row, col, false);
        let offset = if let Some(hit) = proj.chip_at(disp) {
            if hit.raw_range.start >= origin_start {
                hit.raw_range.end
            } else {
                hit.raw_range.start
            }
        } else {
            proj.display_to_raw(disp)
        };
        let (start, end) = unit.byte_range(&self.input, offset);
        let snapped = snap_pasted_range(&self.input, start..end);
        self.cursor = if snapped.start < origin_start {
            snapped.start
        } else {
            snapped.end
        };
        self.scroll_cursor_into_view();
    }

    /// 清除输入框文本选区。
    pub fn clear_text_selection(&mut self) {
        self.text_selection = None;
    }

    /// 是否存在输入框文本选区锚点。
    pub fn has_text_selection(&self) -> bool {
        self.text_selection.is_some()
    }

    /// 输入框选区字节范围 `[start, end)`；空选区返回 None。
    pub fn text_selection_range(&self) -> Option<(usize, usize)> {
        let (origin_start, origin_end, _) = self.text_selection?;
        let start = origin_start.min(self.cursor);
        let end = origin_end.max(self.cursor);
        let snapped = snap_pasted_range(&self.input, start..end);
        (snapped.start < snapped.end).then_some((snapped.start, snapped.end))
    }

    /// 取输入框选中文本；空选区返回 None。
    pub fn selected_text(&self) -> Option<String> {
        self.text_selection_range()
            .map(|(start, end)| self.input[start..end].to_string())
    }

    /// 视口单元格（视觉行、内容列）→ 输入缓冲原始字节偏移；越界钳到最近位置。
    pub fn offset_at_cell(&self, row: usize, col: u16) -> usize {
        let disp = self.display_offset_at_cell(row, col, false);
        let raw = self.projection().display_to_raw(disp);
        clamp_cursor(&self.input, raw)
    }

    /// 是否正在浏览已发送 prompt 的历史。
    pub(crate) fn history_browsing(&self) -> bool {
        self.history.browsing()
    }

    /// 结束历史浏览（不改输入框文本）。
    pub(crate) fn end_history_browse(&mut self) {
        self.history.end();
    }

    /// 只读判定：这次方向键是否由历史接管，以及要显示哪一条。
    pub(crate) fn pending_history_move(
        &self,
        entries: &[String],
        direction: i8,
    ) -> Option<HistoryMove> {
        history::decide(&self.history, entries, direction, &self.input, self.cursor)
    }

    /// 应用一次历史切换：更新游标并按 [`Self::apply_history_text`] 写回文本。
    pub(crate) fn apply_history(&mut self, next: HistoryMove) {
        match next {
            HistoryMove::Entry {
                index,
                text,
                cursor_at_start,
            } => {
                if !self.history.browsing() {
                    self.history.begin(self.serialized_input());
                }
                self.history.set_index(index);
                self.apply_history_text(&text);
                if cursor_at_start {
                    self.cursor = 0;
                    self.refresh_panel_moved();
                }
                self.scroll_cursor_into_view();
            }
            HistoryMove::Draft => {
                let draft = self.history.take_draft();
                self.apply_history_text(&draft);
            }
        }
    }

    /// 一次性替换输入正文（撤销回填复用）：只压一次本地编辑撤销、光标置末尾，
    /// 并关闭块面板、提及与粘贴面板。
    pub fn replace_input(&mut self, text: &str) {
        self.snapshot();
        let (mode, body) = self.resolve_input_mode(text);
        self.input = body;
        self.input_mode = mode;
        self.cursor = self.input.len();
        self.text_selection = None;
        self.panel = None;
        self.paste = None;
        self.text_paste = None;
        self.clear_expanded_pastes();
        self.mention.suppress();
        self.end_history_browse();
        self.scroll_cursor_into_view();
        self.refresh_panel();
    }

    /// 仅支持本地命令的主聊天输入框按首部 `!`/`！` 解析模式；`plain`/`no_shell`/`AiWeb`/`Automation` 保留原文。
    fn resolve_input_mode(&self, text: &str) -> (LxInputMode, String) {
        if !self.plain
            && !self.no_shell
            && !matches!(self.entry, LxEntry::AiWeb | LxEntry::Automation)
        {
            shell::split_mode(text)
        } else {
            (LxInputMode::Chat, text.to_string())
        }
    }

    /// 把历史文本写回输入框：仅支持本地命令时吸收首部 `!`/`！` 恢复模式，压一次撤销快照、光标置末尾。
    fn apply_history_text(&mut self, text: &str) {
        self.text_paste = None;
        self.clear_expanded_pastes();
        let (mode, body) = self.resolve_input_mode(text);
        if self.input == body && self.input_mode == mode {
            self.cursor = self.input.len();
            self.text_selection = None;
            self.scroll_cursor_into_view();
            return;
        }
        self.snapshot();
        self.input = body;
        self.input_mode = mode;
        self.cursor = self.input.len();
        self.text_selection = None;
        self.scroll_cursor_into_view();
        self.refresh_panel();
    }
}

#[cfg(test)]
mod tests;

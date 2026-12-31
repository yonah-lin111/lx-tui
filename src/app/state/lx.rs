//! lx 页状态与多行文本输入编辑模型。

use crate::app::markdown::{BlockPanel, TrackedSpans};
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
pub mod pending_action;
pub mod permission_switch;
pub mod recap;
pub mod refer;
pub mod report;
pub mod rewind;
mod selection;
pub mod shell;
pub mod slash;
pub mod slash_review;
mod status;
pub mod stop;
pub mod task;
pub mod usage;
pub mod web;
pub mod work_mode;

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
pub use ask::{AskAsyncPushError, AskEditor, AskHit, AskState, AskWheelZone, ConfirmFocus};
pub use btw::{BtwTargetView, BtwThreadState, LxBtw};
pub use chat::SHELL_SLOT;
pub use chat::{
    AskAnsweredView, AskDetailView, AssistantStepView, CardSection, CardTarget, ChatMessageView,
    ChatPartView, CommandView, CwdToolDetailView, DiffHunkView, DiffLineView,
    ExternalToolDetailView, FileChangeView, FileDiffDetailView, FileDiffView, FrozenModel,
    GeneratedImageOriginal, HybridToolDetailView, InputHintLevel, InteractionAction, LxChat,
    McpDetailView, McpImageView, ModelsSnapshot, OriginalImageDownloadState, PendingShell,
    PlanSnapshotView, PlanStepView, ProcessInteractionView, ProcessStateView, QueuedSubmission,
    RequestKey, RequestState, RetryStatus, SearchDetailView, SearchMatchView, SkillDetailView,
    StickyTargetSurface, SubagentDetailView, ToolCallView, ToolDetailView, ToolStatus, ToolSummary,
    UserShellView, WebSearchDetailView, WorkModeToolDetailView,
};
pub use compact::{
    CompactNoticeKind, CompactNoticeView, LxCompact, build_anchored_context_trimmed_view,
    build_live_context_trimmed_view, derive_context_trimmed_views, format_compact_tokens,
};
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
pub use model_switch::{LxModelSwitch, ModelSwitchNoticeView, PendingModelSwitch};
pub use openclaw::{
    LxOpenClawState, OPENCLAW_SESSION_PREFIX, OpenClawAgentPanel, OpenClawAgentPickerEntry,
    OpenClawMsgRef, OpenClawQueuePanel, OpenClawResumeHostEntry, OpenClawResumeHostPanel,
    OpenClawSendMode, OpenClawTaskScope, OpenClawTaskTab, QueuedOpenClawMessage,
    format_openclaw_session_id, is_openclaw_session, is_protected_main_session,
    openclaw_session_key, parse_openclaw_session_id,
};
pub use pending_action::PendingTurnAction;
pub use permission_switch::{LxPermissionSwitch, PermissionSwitchNoticeView};
pub use recap::{LxRecap, MessageRecapView, RecapPending};
pub use report::{ReportAction, ReportPanel, WebReportPanel, WebReportTarget};
pub use rewind::{
    LxRewind, RewindAction, RewindExecution, RewindNoticeView, RewindPanel, RewindScope,
    RewindTarget, RewindTargetKind, SnapshotState,
};
pub use slash::{
    CdCandidate, CdPanel, ForkEntry, ForkPanel, HistoryEntry, HistoryPanel, ModelCandidate,
    ModelPicker, ModelPickerStage, MoveCandidate, MovePanel, MoveSection, MoveTab, PanelWindow,
    PendingSessionMove, PermissionPicker, SlashCommand, SlashEntry, SlashPanel,
    permission_candidates,
};
pub use stop::{StopAction, StopAvailability, StopPanel};
pub use task::{AgentFilter, ProcessEntry, ProcessListSource, TaskPage, TaskTab};
pub use usage::{LxUsageCards, MessageUsageCardView};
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
    /// 已登记的高亮追踪区间（纯内存编辑辅助，随快照撤销/重做）。
    spans: TrackedSpans,
    /// 字母快捷输入面板（由正文已出现的引用与会话历史生成候选）。
    pub refer: Option<crate::app::markdown::ReferPanel>,
    /// 快捷面板压制标记：Esc 关闭或确认插入后，等待下一次编辑/移动再重算。
    pub refer_suppressed: bool,
    /// `/` 命令面板（model/resume/new）；与块面板/粘贴/提及面板互斥。
    pub slash: Option<super::lx::SlashPanel>,
    /// 聊天会话状态：会话引用、历史视图与请求状态机。
    pub chat: LxChat,
    /// 已展开常驻 Todo 清单的会话 key（会话 external id；空白草稿为空串）；
    /// 按会话记忆展开状态，不写库，清空清单时移除。
    todo_expanded_sessions: std::collections::HashSet<String>,
    /// 流式期间入队的统一有序待生效会话动作（Model / Permission / Usage / `!cmd`），与 `pending_steers` 独立。
    pub pending_actions: Vec<PendingTurnAction>,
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
    /// 非独立模式下 `/move` 迁移会话后的 DB 工作区归属键覆盖（仅内存，`/new` / 切会话时清空）。
    pub session_workspace_override: Option<std::path::PathBuf>,
    /// 本会话回顾：已生成条目、在途请求与自动触发进度。
    pub recap: LxRecap,
    /// 本会话 `/usage` 内联快照卡片集合（按消息 ID 挂接）。
    pub usage_cards: LxUsageCards,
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
    /// 异步提问待答队列（不占主 `ask` 槽位、不阻塞输入）；上限见 [`AskState::MAX_PENDING_ASYNC_ASKS`]。
    pub async_asks: std::collections::VecDeque<AskState>,
    /// 多条异步提问展开时的 0 基当前序号（随左右轮转更新，用于在顶栏展示 `cur/total`）。
    pub async_ask_cursor: usize,
    /// 本次进行中的 `/compact` 提前移除的未答异步提问（压缩失败/空增量时自动还原，成功后挂到检查点 ID）。
    pub compact_pending_cleared_asks: Vec<AskState>,
    /// 各 `/compact` 检查点清空的未答异步提问（`/rewind` 撤销对应压缩检查点时恢复回待答队列）。
    pub compact_cleared_asks_by_checkpoint: std::collections::HashMap<String, Vec<AskState>>,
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
    /// 当前会话工作模式（Build / Plan；独立于 `entry`、`sandbox_mode` 与 `chat.plan` 进度清单）。
    pub work_mode: crate::chat::work_mode::WorkMode,
    /// 工作模式单调版本号（模式或绑定文档变更时递增，用于使旧工具/旧审批失效）。
    pub work_mode_epoch: u64,
    /// Plan 模式下允许写入的规范化相对文档路径列表。
    pub plan_bound_docs: Vec<String>,
    /// 当前会话尚未消费的待审实施提案（关闭面板时保留，`/build` 可重开）。
    pub pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
    /// 用户通过 `Esc` / `Stay in plan` 主动关闭过的提案 ID，防止 SSE 重连重复弹出同一面板。
    pub dismissed_build_review_id: Option<String>,
    /// 待审提案因用户在 Plan 模式继续发消息而自动作废时暂存的标题（单次消费，注入 `<turn_context>`）。
    pub superseded_build_review_title: Option<String>,
    /// `CompactAndBuild` 压缩在途期间暂存的待续审批上下文（`/compact` 完成后推进切 Build）。
    pub pending_build_after_compact:
        Option<crate::app::state::lx::work_mode::PendingBuildAfterCompact>,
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

/// lx 输入缓冲的一份快照（文本 + 光标 + 模式 + 追踪区间），供撤销/重做。
#[derive(Debug, Clone)]
struct LxSnapshot {
    text: String,
    cursor: usize,
    mode: LxInputMode,
    spans: TrackedSpans,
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

    /// 查询待生效队列中已排队的模型切换（供 `/model` 面板、`Ctrl+T` 思考等级循环等读取基准）。
    pub fn pending_model_switch(&self) -> Option<&PendingModelSwitch> {
        self.pending_actions
            .iter()
            .find_map(PendingTurnAction::as_model)
    }

    /// 查询待生效队列中已排队的权限目标模式（供 `/permission` 面板高亮读取基准）。
    pub fn pending_permission_mode(&self) -> Option<crate::config::sandbox::SandboxMode> {
        self.pending_actions
            .iter()
            .find_map(PendingTurnAction::pending_permission_mode)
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
            spans: TrackedSpans::default(),
            refer: None,
            refer_suppressed: false,
            slash: None,
            chat: LxChat::new(),
            todo_expanded_sessions: std::collections::HashSet::new(),
            pending_actions: Vec::new(),
            agents: AgentsState::default(),
            external_agents: ExternalAgentsState::default(),
            pending_external_model: None,
            rewind: LxRewind::default(),
            detail_rewind: DetailRewindState::default(),
            compact: LxCompact::default(),
            model_switch: LxModelSwitch::default(),
            permission_switch: LxPermissionSwitch::default(),
            cwd_switch: LxCwdSwitch::default(),
            session_workspace_override: None,
            recap: LxRecap::default(),
            usage_cards: LxUsageCards::default(),
            hooks: LxHooksState::default(),
            toast: None,
            task: None,
            ask: None,
            ask_queue: std::collections::VecDeque::new(),
            async_asks: std::collections::VecDeque::new(),
            async_ask_cursor: 0,
            compact_pending_cleared_asks: Vec::new(),
            compact_cleared_asks_by_checkpoint: std::collections::HashMap::new(),
            approvals: std::collections::VecDeque::new(),
            sandbox_mode: None,
            sandbox_exact_rules: Vec::new(),
            sandbox_prefix_rules: Vec::new(),
            sandbox_allow_all: false,
            work_mode: crate::chat::work_mode::WorkMode::Build,
            work_mode_epoch: 0,
            plan_bound_docs: Vec::new(),
            pending_build_review: None,
            dismissed_build_review_id: None,
            superseded_build_review_title: None,
            pending_build_after_compact: None,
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

    /// 常驻 Todo 清单展开状态 key：当前会话 external id（空白草稿用空串）。
    fn todo_session_key(&self) -> String {
        self.chat.session_id.clone().unwrap_or_default()
    }

    /// 当前会话的常驻 Todo 清单是否展开。
    pub fn todo_expanded(&self) -> bool {
        self.todo_expanded_sessions
            .contains(&self.todo_session_key())
    }

    /// 切换当前会话常驻 Todo 清单的展开状态，返回切换后的状态。
    pub fn toggle_todo_expanded(&mut self) -> bool {
        let key = self.todo_session_key();
        if self.todo_expanded_sessions.remove(&key) {
            false
        } else {
            self.todo_expanded_sessions.insert(key);
            true
        }
    }

    /// 清空当前会话的常驻 Todo 展开记忆（清单清空后下一次重新开始默认收起）。
    pub fn reset_todo_expanded(&mut self) {
        let key = self.todo_session_key();
        self.todo_expanded_sessions.remove(&key);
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

    /// 只读导出当前输入缓冲区追踪的高亮区间集合。
    pub fn tracked_spans(&self) -> &TrackedSpans {
        &self.spans
    }

    #[cfg(test)]
    pub(crate) fn tracked_spans_mut(&mut self) -> &mut TrackedSpans {
        &mut self.spans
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
        self.spans.clear();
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
        self.splice_input(offset..offset + marker.len_utf8(), "");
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
        if matches!(
            hint,
            crate::ui::text::LX_CD_ARG_HINT
                | crate::ui::text::work_mode::LX_PLAN_ARG_HINT
                | crate::ui::text::work_mode::LX_BUILD_ARG_HINT
        ) && (self.plain || self.no_shell || !self.entry.uses_local_chat())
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

    /// 导出包含 `!` shell 前缀（若有）及同步平移后的 `TrackedSpans` 的结构化历史条目。
    pub(crate) fn serialized_history_entry(&self) -> crate::app::state::PromptHistoryEntry {
        let text = self.serialized_input();
        let prefix_len = text.len().saturating_sub(self.input.len());
        let mut spans = TrackedSpans::default();
        for span in self.spans.as_slice() {
            let start = span.range.start.saturating_add(prefix_len);
            let end = span.range.end.saturating_add(prefix_len);
            if end <= text.len() {
                spans.insert(start..end, span.kind, &text);
            }
        }
        crate::app::state::PromptHistoryEntry { text, spans }
    }

    /// 只读判定：这次方向键是否由历史接管，以及要显示哪一条。
    pub(crate) fn pending_history_move(
        &self,
        entries: &[crate::app::state::PromptHistoryEntry],
        direction: i8,
    ) -> Option<HistoryMove> {
        let serialized = self.serialized_input();
        history::decide(
            &self.history,
            entries,
            direction,
            &self.input,
            &serialized,
            self.cursor,
        )
    }

    /// 应用一次历史切换：更新游标并按 [`Self::apply_history_entry`] 写回文本与追踪区间。
    pub(crate) fn apply_history(&mut self, next: HistoryMove) {
        match next {
            HistoryMove::Entry {
                index,
                entry,
                cursor_at_start,
            } => {
                if !self.history.browsing() {
                    self.history.begin(self.serialized_history_entry());
                }
                self.history.set_index(index);
                self.apply_history_entry(&entry);
                if cursor_at_start {
                    self.cursor = 0;
                    self.refresh_panel_moved();
                }
                self.scroll_cursor_into_view();
            }
            HistoryMove::Draft => {
                let draft = self.history.take_draft();
                self.apply_history_entry(&draft);
            }
        }
    }

    /// 主会话切换工具摘要组展开状态：严格限定在当前锚定 `Context trimmed` 分段 `[lo, hi)` 内，
    /// 避免点左组清掉右组的展开或思考状态。
    pub fn toggle_summary_group_bounded(&mut self, message_id: &str, anchor_key: &str) -> bool {
        let Some((msg_idx, anchor_step)) =
            self.chat.find_summary_anchor_index(message_id, anchor_key)
        else {
            return false;
        };
        let (lo, hi) = self
            .compact
            .trim_segment_bounds(&self.chat.messages[msg_idx], anchor_step);
        self.chat
            .toggle_summary_group_in_range(message_id, anchor_key, lo, hi)
    }
}

#[cfg(test)]
mod tests;

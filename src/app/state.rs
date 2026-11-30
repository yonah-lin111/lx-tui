//! 应用状态：唯一状态来源，纯数据，可在无终端环境下构造与测试。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::tiling::{BoundaryHit, PaneId};

use super::effects::Effect;
use super::overlay::Overlay;
use super::prompt::{Prompt, PromptPanel};
use super::referenced::ReferencedFolders;
use super::selection::Selection;
use super::toast::Toast;
use super::tooltip::Tooltip;
use super::trust::TrustResolution;

pub mod compact;
mod interaction;
pub mod lx;
pub mod openclaw;
pub mod openclaw_notice;
pub mod pane;
pub mod prompt_history;
mod sidebar_agents;
pub mod todo;
pub mod workspace;
pub mod workspace_history;
pub mod workspace_layout;

pub use compact::{CompactPanel, CompactRestore};
pub use interaction::*;

pub use lx::LxInputMode;
pub use lx::{
    AI_WEB_DEEPSEEK_SESSION_PREFIX, AI_WEB_GEMINI_SESSION_PREFIX, AI_WEB_GROK_SESSION_PREFIX,
    AI_WEB_SESSION_PREFIX, AgentFilter, AgentsState, AiWebConfig, AiWebSite, ApprovalAction,
    ApprovalOption, ApprovalState, AskAnsweredView, AskDetailView, AskEditor, AskHit, AskState,
    AskWheelZone, AssistantStepView, CardSection, CardTarget, ChatMessageView, ChatPartView,
    CommandView, CompactNoticeView, ConnectManageAction, ConnectPanel, ConnectPromptStep,
    ConnectProviderEntry, ConnectStage, CwdSwitchNoticeView, CwdToolDetailView,
    DeepseekThinkingMode, DetailRewindExecution, DetailRewindKind, DetailRewindPlan, DetailTarget,
    DiffHunkView, DiffLineView, ExternalAgentMentionEntry, ExternalAgentRunView,
    ExternalAgentsState, ExternalApprovalKind, ExternalApprovalOption, ExternalMentionCandidate,
    ExternalModelAction, ExternalToolDetailView, ExternalUrlDecision, ExternalWaitingKind,
    FileChangeView, FileDiffDetailView, FileDiffView, ForkEntry, ForkPanel, FrozenModel,
    GeminiThinkingLevel, GeminiWebModel, GeneratedImageOriginal, GrokWebModel,
    HOOK_REVEAL_DELAY_MS, HistoryEntry, HistoryPanel, HookEventView, HooksCatalogSnapshot,
    HooksEventRow, HooksPanel, HooksPanelStage, HybridToolDetailView, InputHintLevel,
    InteractionAction, LiveHookPhase, LiveHookRun, Lx, LxChat, LxCompact, LxCwdSwitch, LxEntry,
    LxHooksState, LxModelSwitch, LxOpenClawState, LxPermissionSwitch, LxUsageCards,
    MAX_RESIDENT_SUBAGENT_CHATS, McpCatalogEntry, McpDetailView, McpImageView, McpPanel,
    McpPanelEntry, McpRuntimeState, McpServerState, MessageUsageCardView, ModelCandidate,
    ModelPicker, ModelPickerStage, ModelSwitchNoticeView, ModelsSnapshot, OPENCLAW_SESSION_PREFIX,
    OpenClawAgentPanel, OpenClawMsgRef, OpenClawQueuePanel, OpenClawResumeHostEntry,
    OpenClawResumeHostPanel, OpenClawSendMode, OpenClawTaskScope, OpenClawTaskTab,
    OriginalImageDownloadState, PanelWindow, PendingShell, PermissionPicker,
    PermissionSwitchNoticeView, PlanSnapshotView, PlanStepView, ProcessEntry,
    ProcessInteractionView, ProcessStateView, QueuedOpenClawMessage, QueuedSubmission,
    ReportAction, ReportPanel, RequestKey, RequestState, RetryStatus, RewindAction,
    RewindExecution, RewindNoticeView, RewindPanel, RewindScope, RewindTarget, RewindTargetKind,
    SHELL_SLOT, SearchDetailView, SearchMatchView, SlashCommand, SlashEntry, SlashPanel,
    SnapshotState, StartupCount, StartupCounts, StopAction, StopAvailability, StopPanel,
    SubagentDetailView, SubagentMentionItem, SubagentReportView, SubagentRun,
    SubagentRunMentionEntry, TaskPage, TaskTab, ToolCallView, ToolDetailView, ToolStatus,
    ToolSummary, UserShellView, WebReportPanel, WebReportRunning, WebReportTarget,
    WebSearchDetailView, ai_web_remote_session, external_chat, format_openclaw_session_id,
    is_ai_web_session, is_openclaw_session, is_protected_main_session, openclaw_session_key,
    permission_candidates,
};
pub use openclaw::OpenClawRuntimeState;
pub use openclaw_notice::{MAX_OPENCLAW_NOTICES, OpenClawNotice, OpenClawNoticeKind};
pub use pane::{
    AgentPromptRef, AgentSessionBinding, AgentTitleOverride, AgentWorktreeBinding, Direction, Pane,
    PaneKind, PaneView, PendingAgentLaunch, SidebarAgentEntry, Tab,
};
pub use prompt_history::{PROMPT_HISTORY_LIMIT, PROMPT_HISTORY_MAX_BYTES, PromptHistory};
pub use sidebar_agents::AgentPromptPairState;
pub use todo::{TodoEdit, TodoEditTarget, TodoGroupRole, TodoPanel, WeekDayView};
pub use workspace::{
    GitRetry, PromptDraft, UnopenedWorktreeTarget, Workspace, WorkspaceGit, WorkspaceIdentity,
    WorkspaceRow, WorkspaceRowKind, current_workspace_identity, home_dir, path_tail_two, tab_label,
    unique_workspace_name, workspace_label, workspace_name,
};
pub use workspace_history::{
    WorkspaceHistoryEntry, WorkspaceHistoryPanel, WorkspaceHistoryRow, WorkspaceMode,
};

/// 跨工作区打开 Todo 绑定 Prompt 页的待执行目标：工作区切换后树尚未载入时先登记，
/// 由持久化 pump 在树载入后打开（避免菜单动作与惰性载入竞态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTodoPromptOpen {
    pub workspace: usize,
    pub prompt_id: i64,
    pub page_id: i64,
}

/// 全局 prompt 右栏的兜底初始宽度（列，含边框）；
/// 生产启动时按主区可用宽度的一半覆盖，之后可拖拽。
const DEFAULT_PROMPT_WIDTH: u16 = 30;

/// 退出二次确认窗口内，两次 `Ctrl+Q`/`[EXIT]` 请求之间必须保持的静默时长。
///
/// 传统终端不开 kitty 事件类型时，长按 `Ctrl+Q` 表现为连续 `Press`；
/// 每次自动重复都会刷新请求时刻，因此按住时永远不会达到该窗口，
/// 只有真正松开后再按一次（间隔 >= 300ms）才会确认。
pub const QUIT_CONFIRM_REPEAT_GUARD: Duration = Duration::from_millis(300);

/// 首次退出请求后的二次确认窗口；与全局 toast 展示时长一致。
///
/// 超过窗口的再次请求视为重新开始，重新展示 toast，绝不直接退出。
pub const QUIT_CONFIRM_WINDOW: Duration = super::toast::TOAST_DURATION;

/// 侧栏展开宽度的兜底初值（列）；生产启动时由配置覆盖。
const DEFAULT_SIDEBAR_WIDTH: u16 = 24;

/// prompt 面板为全局右栏，显示激活（或钉住）工作区的草稿。
#[derive(Debug)]
pub struct AppState {
    pub should_quit: bool,
    pub sidebar_collapsed: bool,
    pub agents_collapsed: bool,
    /// 侧栏展开宽度（列）；启动时取配置值，可拖拽。
    pub sidebar_width: u16,
    /// 侧栏分割线是否正在拖拽。
    pub resizing_sidebar: bool,
    /// 侧栏分割线是否悬停。
    pub sidebar_hover: bool,
    /// 正在拖拽的主区窗格分割线（两侧窗格与方向）。
    pub resizing_pane: Option<BoundaryHit>,
    /// 悬停的主区窗格分割线。
    pub pane_hover: Option<BoundaryHit>,
    pub toast: Option<Toast>,
    /// 鼠标悬停的按钮提示；到显示时刻前只计时。
    pub tooltip: Option<Tooltip>,
    /// prompt 等编辑器的视口选区。
    pub selection: Option<Selection>,
    /// 正在拖拽选择的终端窗格；选中内容存于仿真器内部（内容坐标）。
    pub terminal_selection: Option<PaneId>,
    /// lx 主内容区（主消息列表与后台管理主内容区）文本选区（内容行、正文列坐标）；松开保留供 Ctrl/Cmd+C 复制。
    pub lx_selection: Option<Selection>,
    /// 正在拖拽选择的 lx 输入框所在窗格；选区锚点存于该窗格的 `Lx` 内。
    pub lx_input_drag: Option<PaneId>,
    /// 正在拖拽选择的浮层单行输入框。
    pub overlay_input_drag: bool,
    /// 正在拖拽选择的 Todo 编辑输入框。
    pub todo_input_drag: bool,
    /// 正在拖拽选择的 Prompt 树/页搜索框。
    pub prompt_search_drag: bool,
    /// 正在拖拽选择的 Ask 手写答案输入框所在窗格。
    pub ask_input_drag: Option<PaneId>,
    /// 按下时落在**已展开卡片正文**上的目标：松开若未拖动（无选区范围）即折叠该块。
    ///
    /// 与 `lx_selection` 并行存在——按下正文既开始选区（允许长按拖拽复制），
    /// 又记录"这可能是一次点击"。是否折叠由松开时的选区范围决定（拖动过就不折叠）。
    pub lx_card_press: Option<(PaneId, crate::app::state::CardTarget)>,
    /// 文本选区多击计数现场 `(最近按下时刻, 屏幕列, 屏幕行, 点击次数 1..=3)`。
    pub selection_click: Option<(Instant, u16, u16, u8)>,
    /// 后台任务列表最近一次单击 `(窗格, 真实条目下标, 时刻)`；用于双击进入详情编辑。
    pub task_list_click: Option<(crate::tiling::PaneId, usize, Instant)>,
    /// 选区拖拽边缘自动滚动计划；None 表示未激活。
    pub selection_autoscroll: Option<SelectionAutoscroll>,
    /// lx 主内容区选区拖拽的边缘自动滚动计划。
    pub lx_selection_autoscroll: Option<LxSelectionAutoscroll>,
    /// 拖拽排序列表的边缘自动滚动计划。
    pub drag_autoscroll: Option<DragAutoscroll>,
    /// 终端失焦后自动 recap 的到期时刻；None 表示未计时/已取消。
    pub recap_due_at: Option<Instant>,
    pub agent_title_sync: Option<AgentTitleSyncPending>,
    pub resizing_prompt: bool,
    pub prompt_hover: bool,
    pub prompt_collapsed: bool,
    /// 主区是否折叠为右缘窄条；仅 prompt 在左（右列为主区）时有效，交换即复位。
    pub panes_collapsed: bool,
    /// 进入紧凑布局前的桌面折叠状态；Some 表示当前处于紧凑布局。
    pub compact_restore: Option<CompactRestore>,
    /// 当前持有键盘焦点的容器（**唯一真源**）。
    ///
    /// 高亮、硬件光标归属与按键去向全部由它决定：同一时刻只有一个容器算聚焦，
    /// 因此不会出现「主区与右侧容器同时描边强调色」或「光标画在别的容器输入框里」。
    pub focused: FocusedContainer,
    /// 面板当前显示的 prompt 编辑器；其余工作区的草稿挂起在 `Workspace.prompt`。
    pub prompt: Prompt,
    /// 显示中 prompt 的显式绑定上下文根路径；None 时回退显示中工作区 cwd。
    pub prompt_root: Option<PathBuf>,
    /// 钉住的显示来源工作区索引；None 时跟随激活工作区。
    pub prompt_pinned: Option<usize>,
    pub prompt_width: u16,
    /// prompt 是否与主区窗格互换、显示在主区左侧；仅存内存，启动复位。
    pub prompt_left: bool,
    /// 右侧容器当前面板；仅鼠标点击顶边框 tab 切换。
    pub right_tab: RightTab,
    /// 鼠标悬停的 tab（仅未激活那个会显示悬停反馈）。
    pub right_tab_hover: Option<RightTab>,
    /// 右侧容器全局 `Web` 面板的稳定标识（不加入工作区布局树，不启动 PTY）。
    pub right_web_id: PaneId,
    /// 右侧容器全局 `Web` 面板载荷（纯 Web 模式 `Lx` 对话，跨工作区与 Tab 保活）。
    pub right_web: Pane,
    pub workspaces: Vec<Workspace>,
    pub active_workspace: usize,
    /// 左侧栏工作区历史列表状态（视图模式、过滤、选中与滚动）。
    pub workspace_history: WorkspaceHistoryPanel,
    /// 标签栏滚动偏移（首个可见标签索引）；仅作用于当前工作区。
    pub tab_scroll: usize,
    /// 鼠标悬停的可见标签索引；None 表示未悬停任何标签。
    pub tab_hover: Option<usize>,
    /// 鼠标悬停的提示词列表行索引（树视图可见行）；None 表示未悬停。
    pub prompt_tree_hover: Option<usize>,
    /// 鼠标悬停的最近修改页面抽屉条目索引；None 表示未悬停。
    pub prompt_recent_hover: Option<usize>,
    /// 拖拽最近修改页面抽屉滚动条 thumb 时相对顶部的抓取偏移。
    pub prompt_recent_scroll_drag: Option<u16>,
    /// Prompt 底部固定 Todo 栏正文拖选；绑定变化或离开编辑视图后自动失效。
    pub prompt_todo_selection: Option<crate::app::prompt::todo_selection::TodoBarSelection>,
    /// 拖拽 Prompt 底部固定 Todo 栏滚动条 thumb 时相对顶部的抓取偏移。
    pub prompt_todo_scroll_drag: Option<u16>,
    /// prompt 视图几何需要按抽屉高度重算（切换抽屉/页数量变化时置位）。
    pub prompt_resize_pending: bool,
    /// 正在拖动的提示词列表行；None 表示未拖拽。仅一次 Down→Up 内有效。
    pub prompt_drag: Option<PromptDrag>,
    /// 鼠标是否停留在当前右键菜单/页码菜单容器内；离开容器清除选中高亮反馈。
    pub menu_hover: bool,
    /// 工作区列表滚动偏移（顶部项索引）。
    pub workspace_scroll: usize,
    /// 鼠标悬停的工作区索引（仅可见行）；None 表示未悬停任何行。
    pub workspace_hover: Option<usize>,
    /// 拖拽滚动条 thumb 时相对顶部的抓取偏移。
    pub workspace_scroll_drag: Option<u16>,
    /// 拖拽 prompt 滚动条 thumb 时相对顶部的抓取偏移。
    pub prompt_scroll_drag: Option<u16>,
    /// 拖拽后台任务输出容器滚动条 thumb 时相对顶部的抓取偏移。
    pub task_scroll_drag: Option<u16>,
    /// 拖拽后台任务 item 列表滚动条 thumb：窗格与相对顶部的抓取偏移。
    pub task_list_scroll_drag: Option<(PaneId, u16)>,
    /// 拖拽 Agents 详情滚动条 thumb：窗格与相对顶部的抓取偏移。
    pub task_agents_scroll_drag: Option<(PaneId, u16)>,
    /// 拖拽 BTW 对话区滚动条 thumb：窗格与相对顶部的抓取偏移。
    pub task_btw_scroll_drag: Option<(PaneId, u16)>,
    /// prompt 树行最近一次左键点击（可见行索引、时刻）；双击判定用。
    pub prompt_row_click: Option<(usize, Instant)>,
    /// prompt 页列表行最近一次左键点击（可见行索引、时刻）；双击判定用。
    pub page_row_click: Option<(usize, Instant)>,
    /// 引用文件夹目录弹窗最近一次左键点击（行下标、时刻）；双击判定用。
    pub referenced_menu_click: Option<(usize, Instant)>,
    /// 拖拽引用文件夹搜索弹窗滚动条 thumb 时相对顶部的抓取偏移。
    pub referenced_search_scroll_drag: Option<u16>,
    /// 拖拽引用文件夹目录弹窗滚动条 thumb 时相对顶部的抓取偏移。
    pub referenced_menu_scroll_drag: Option<u16>,
    /// 拖拽 `/connect` 模态滚动条 thumb 时相对顶部的抓取偏移。
    pub connect_scroll_drag: Option<u16>,
    /// 拖拽终端窗格滚动条 thumb：窗格与相对顶部的抓取偏移。
    pub terminal_scroll_drag: Option<(PaneId, u16)>,
    /// 拖拽 lx 输入框滚动条 thumb：窗格与相对顶部的抓取偏移。
    pub lx_scroll_drag: Option<(PaneId, u16)>,
    /// 拖拽 lx 聊天历史滚动条 thumb：窗格与相对顶部的抓取偏移。
    pub lx_history_scroll_drag: Option<(PaneId, u16)>,
    /// 鼠标悬停的侧栏 Agents 条目槽位索引（含滚动偏移）；None 表示未悬停。
    pub agent_hover: Option<usize>,
    /// 侧栏 Agents 列表滚动偏移（顶部条目索引）。
    pub agent_scroll: usize,
    /// 拖拽 Agents 滚动条 thumb 时相对顶部的抓取偏移。
    pub agent_scroll_drag: Option<u16>,
    /// 最近一次右键 Agents 分区时扫描到的已安装 CLI Agent 快照。
    pub installed_agents: Vec<crate::detect::InstalledAgent>,
    /// New agent 弹窗行双击判定：`(行下标, 时刻)`。
    pub new_agent_click: Option<(usize, Instant)>,
    /// 拖拽 New agent 弹窗滚动条 thumb 时相对顶部的抓取偏移。
    pub new_agent_scroll_drag: Option<u16>,
    /// Bind session 弹窗行双击判定：`(行下标, 时刻)`。
    pub bind_session_click: Option<(usize, Instant)>,
    /// 拖拽 Bind session 弹窗滚动条 thumb 时相对顶部的抓取偏移。
    pub bind_session_scroll_drag: Option<u16>,
    /// Bind worktree 弹窗行双击判定：`(行下标, 时刻)`。
    pub bind_worktree_click: Option<(usize, Instant)>,
    /// 拖拽 Bind worktree 弹窗滚动条 thumb 时相对顶部的抓取偏移。
    pub bind_worktree_scroll_drag: Option<u16>,
    /// Bind session 弹窗异步发现请求序号生成器。
    pub bind_session_request_seq: u64,
    /// 正在拖动排序的工作区当前索引；None 表示未拖拽。
    pub workspace_drag: Option<usize>,
    /// 拖拽是否已产生指针移动；按下未移动时不整块反显。
    pub workspace_dragging: bool,
    /// 拖拽是否真正改变了顺序；仅用于松开时决定是否持久化，避免轻微抖动触发整表写回。
    pub workspace_drag_moved: bool,
    /// 同一时刻最多一个浮层：右键菜单、重命名、关闭确认或 worktree 对话框。
    pub overlay: Option<Overlay>,
    /// 最近一次退出请求的时刻；窗口内再次请求才确认退出，不挂起底层交互。
    pub quit_requested_at: Option<Instant>,
    /// 退出确认已提交过编辑中的提示词：收尾时不再重复提交。
    pub prompt_committed_for_quit: bool,
    /// 待执行的效应出箱（DB 读写与剪贴板）；由持久化服务取走执行。
    pub effects: Vec<Effect>,
    /// 待查询 git 元数据的工作区 cwd 队列；事件层取走并在后台执行。
    pub git_requests: Vec<PathBuf>,
    /// 查询失败后的重试计划（cwd → 下次重试）；成功或确认非仓库时清除。
    pub git_retry: HashMap<PathBuf, GitRetry>,
    /// 待解析仓库根的信任检查请求；事件层取走并在后台解析后回投。
    pub trust_resolutions: Vec<TrustResolution>,
    /// 显示中项目的引用文件夹快照（按 prompt 键归属；钉住时取被钉住工作区）。
    pub referenced: ReferencedFolders,
    /// 待执行的后台文件系统请求（扫描与新增路径校验）；事件层取走执行。
    pub referenced_requests: Vec<super::referenced::ReferencedRequest>,
    /// 引用文件夹请求代号生成器；每次打开/换目录/校验递增。
    pub referenced_generation: u64,
    /// 已折叠的工作区分组（仓库根路径）；仅存内存，重启恢复展开。
    pub collapsed_groups: Vec<PathBuf>,
    /// 按仓库主根 `repo_root` 缓存的磁盘 worktree 列表（后台 git 查询更新）。
    pub repo_worktrees: HashMap<PathBuf, Vec<crate::git::WorktreeEntry>>,
    /// 通过右键菜单「Show git worktrees」开启了全量 worktree 展示的仓库根集合；默认空（关闭）。
    pub shown_git_worktrees: Vec<PathBuf>,
    /// 鼠标悬停的未打开（灰色）worktree 路径；仅用于高亮展示，不触发拖拽排序。
    pub workspace_unopened_hover: Option<PathBuf>,
    /// 本地 Web 控制台服务是否可用；决定底边框 `[WEB]` 按钮的可用态。
    pub settings_available: bool,
    /// `[WEB]` 点击请求：事件层取走后打开统一 Web 控制台。
    pub web_open_requested: bool,
    /// 模型配置快照：设置页保存后由事件层更新；发送时冻结成 `FrozenModel`。
    pub models: ModelsSnapshot,
    /// 快捷连接配置快照（`connect.json`）：由事件层加载，`/connect` 面板据此展示连接状态。
    pub connect: crate::config::ai::connect::ConnectSettings,
    /// 预设供应商环境变量快照（`$ENV` 连接）：由事件层采集，`app/` 不直接读进程环境。
    pub connect_env: BTreeMap<String, String>,
    /// 最近在 `/connect` 面板中选中的预设供应商 ID：重开 `/connect` 或返回列表时恢复高亮。
    pub last_connect_provider: Option<String>,
    /// 子 agent 角色与并发配置快照（`config/subagents.json`）：设置页保存后由事件层热更新。
    pub subagents_config: crate::config::subagents::SubagentsSection,
    /// 粘贴行数阈值与自定义粘贴/选区右键折叠菜单项配置快照（随 settings.json 热更新）。
    pub paste_config: crate::config::paste::PasteConfig,
    /// 全局沙箱配置快照（`config/sandbox.json`）：启动加载、设置页保存后热更新；`ui/` 只读它。
    pub sandbox: crate::config::sandbox::SandboxSettings,
    /// OpenClaw 连接与通知配置快照（`config/openclaw.json`）。
    pub openclaw_config: crate::config::openclaw::OpenClawSettings,
    /// OpenClaw 全局运行态快照（连接状态、Agents/Models/Commands/Tasks/Cron）。
    pub openclaw: OpenClawRuntimeState,
    /// OpenClaw 后台通知队列（本机与局域网所有主机，最新在前，上限 `MAX_OPENCLAW_NOTICES`）。
    pub openclaw_notices: Vec<OpenClawNotice>,
    /// OpenClaw 通知唯一 ID 分配器。
    pub(crate) next_openclaw_notice_id: u64,
    /// 终端窗口当前是否持有系统焦点（用于焦点感知通知路由，启动默认 true）。
    pub app_focused: bool,
    /// 在途的新会话自动标题生成（session_id 集合；手动 `/rename`、`/resume` 改名或删除立即移除）。
    pub pending_session_titles: std::collections::HashSet<String>,
    /// 在途的 Prompt 模板块 `/title` 生成请求映射（按 `request_id` 索引）。
    pub pending_prompt_titles: std::collections::HashMap<u64, PendingPromptTitle>,
    /// Prompt 模板块 `/title` 生成请求代号计数器。
    pub prompt_title_request_counter: u64,
    /// 按工作区实际目录（`workspace.cwd`）汇总的生效 AGENTS.md 文件计数；None 表示无可用工作区目录。
    pub agents_md_inventory: BTreeMap<Option<PathBuf>, usize>,
    /// 按项目根汇总的 MCP 装载计数；首页按窗格所属工作区取用。
    pub mcp_inventory: BTreeMap<PathBuf, StartupCount>,
    /// 按项目根汇总的生效 MCP server 目录与实时运行状态（供 `/mcp` 面板与窗格独立计数使用）。
    pub mcp_catalog: BTreeMap<PathBuf, Vec<McpCatalogEntry>>,
    /// 按仓库根汇总的 Hook 目录快照（供 `/hooks` 面板与审查弹窗使用）。
    pub hooks_catalog: BTreeMap<PathBuf, HooksCatalogSnapshot>,
    /// 本进程会话内已弹出过信任审查的 `(repo_root, aggregate_fingerprint)` 集合。
    pub reviewed_hook_fingerprints: std::collections::HashSet<(PathBuf, String)>,
    /// 按工作区根汇总的 skill 计数；None 表示无可用工作区根。
    pub skill_inventory: BTreeMap<Option<PathBuf>, StartupCount>,
    /// 全局已发送 prompt 历史（跨窗格/工作区/会话共享；末尾为最近使用）。
    pub prompt_history: PromptHistory,
    /// Subagent 详情追问框（`DetailComposer`）进程内输入历史（纯内存，不落库）。
    pub agent_detail_history: PromptHistory,
    /// BTW 详情追问框（`DetailComposer`）进程内输入历史（纯内存，不落库）。
    pub btw_detail_history: PromptHistory,
    /// 全局 todo 列表状态（不随工作区变化；跟随所在数据库）。
    pub todo: TodoPanel,
    /// 跨工作区 `Open prompt` 的待打开目标（目标工作区树载入后执行）。
    pub pending_todo_prompt_open: Option<PendingTodoPromptOpen>,
    /// 拖拽 todo 滚动条 thumb 时相对顶部的抓取偏移。
    pub todo_scroll_drag: Option<u16>,
    /// 鼠标悬停的 todo **列表**下标（已扣掉幽灵行槽位）；None 表示未悬停。
    ///
    /// 用列表下标而非显示下标：渲染层按 `record_index` 比较，点击路径按条目 id 锚定，
    /// 三者口径必须一致；显示下标的换算只在命中入口（`todo::list_index`）做一次。
    pub todo_hover: Option<usize>,
    /// todo 列表最近一次左键点击（显示行下标、时刻）；双击判定用。
    pub todo_row_click: Option<(usize, Instant)>,
    /// todo 列表行拖拽合并现场。
    pub todo_drag: Option<TodoDrag>,
    /// 侧栏 Agents 条目最近一次处于 `Working` 态的时间戳（用于新建 worktree 后 10s 宽限归属）。
    pub agent_last_working_at: HashMap<PaneId, Instant>,
    /// 是否为独立单窗口 `lx` Agent 模式：全屏承载 `Lx` 对话，不渲染工作区外框。
    pub standalone_lx: bool,
    /// 独立 `lx` 模式下空输入框连续按两次 `Ctrl+C` 退出的待命截止时刻。
    pub lx_quit_armed_at: Option<Instant>,
}

impl AppState {
    /// 唯一焦点源的读侧：`prompt_focused` / `todo_focused` 由它派生。
    pub fn focus(&self) -> FocusedContainer {
        self.focused
    }

    /// 设置焦点容器；返回是否发生变化。互斥由类型本身保证，不存在"两个都为真"。
    pub fn set_focus(&mut self, target: FocusedContainer) -> bool {
        if self.focused == target {
            return false;
        }
        self.focused = target;
        true
    }

    /// prompt 是否持有键盘焦点。
    pub fn prompt_focused(&self) -> bool {
        self.focused == FocusedContainer::Prompt
    }

    /// todo 面板是否持有键盘焦点。
    pub fn todo_focused(&self) -> bool {
        self.focused == FocusedContainer::Todo
    }

    /// 侧栏是否持有键盘焦点。
    pub fn sidebar_focused(&self) -> bool {
        self.focused == FocusedContainer::Sidebar
    }

    /// 主区是否持有键盘焦点。
    pub fn panes_focused(&self) -> bool {
        self.focused == FocusedContainer::Panes
    }

    /// 右侧 Web 面板是否持有键盘焦点。
    pub fn web_focused(&self) -> bool {
        self.focused == FocusedContainer::Web
    }

    /// 指定标识是否为全局右侧 `Web` 面板（独立 `lx` 窗口模式下恒为 false）。
    pub fn is_right_web_pane(&self, id: PaneId) -> bool {
        !self.standalone_lx && id == self.right_web_id
    }

    /// 右侧 `Web` 面板当前是否处于可见状态（桌面未折叠或紧凑正展示右栏）。
    pub fn is_right_web_visible(&self) -> bool {
        !self.standalone_lx
            && self.right_tab == RightTab::Web
            && if self.compact_restore.is_some() {
                self.compact_panel() == Some(CompactPanel::Right)
            } else {
                !self.prompt_collapsed
            }
    }

    /// 当前接收 `Lx` 输入/粘贴/选区复制的目标窗格标识。
    pub fn active_lx_pane_id(&self) -> Option<PaneId> {
        if !self.standalone_lx && self.web_focused() && self.right_tab == RightTab::Web {
            return Some(self.right_web_id);
        }
        let id = self.active_tab().layout.focus();
        self.pane_anywhere(id)
            .filter(|pane| pane.view == PaneView::Lx)
            .map(|_| id)
    }

    /// 全部可能承载 `Lx` 视图的窗格标识：工作区窗格 + 全局右侧 `Web` 面板。
    pub fn all_lx_pane_ids(&self) -> Vec<PaneId> {
        let mut ids = self.all_pane_ids();
        if !self.standalone_lx {
            ids.push(self.right_web_id);
        }
        ids
    }

    /// AI Web 路径引用（`@` 扫描与发送文件解析）的工作目录基准。
    /// 右侧 `Web` 全局共享，动态跟随当前激活工作区（优先焦点终端实时 cwd，回退工作区 cwd）。
    pub fn web_reference_root_for_pane(&self, id: PaneId) -> Option<PathBuf> {
        if self.is_right_web_pane(id) {
            return self
                .active_terminal_cwd()
                .or_else(|| self.active_workspace().cwd.clone());
        }
        self.pane_anywhere(id)
            .and_then(|pane| pane.cwd.clone())
            .or_else(|| self.workspace_cwd_for_pane(id))
    }

    /// 紧凑模式下当前应全屏显示的侧栏；None 表示显示 Chat。
    ///
    /// 焦点是唯一真源：焦点在侧栏就是全屏左栏，焦点在 Prompt/Todo/Web 就是全屏右栏，
    /// 回到主区即回到 Chat。
    pub fn compact_panel(&self) -> Option<CompactPanel> {
        match self.focused {
            FocusedContainer::Sidebar => Some(CompactPanel::Left),
            FocusedContainer::Prompt | FocusedContainer::Todo | FocusedContainer::Web => {
                Some(CompactPanel::Right)
            }
            FocusedContainer::Panes => None,
        }
    }

    /// 构造初始状态：单个工作区（以当前路径末段命名），单个自动命名终端标签，
    /// 加全局 prompt 右栏。
    pub fn demo() -> Self {
        let (cwd, name) = current_workspace_identity();
        Self {
            should_quit: false,
            sidebar_collapsed: false,
            agents_collapsed: false,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            resizing_sidebar: false,
            sidebar_hover: false,
            resizing_pane: None,
            pane_hover: None,
            toast: None,
            tooltip: None,
            selection: None,
            terminal_selection: None,
            lx_selection: None,
            lx_input_drag: None,
            overlay_input_drag: false,
            todo_input_drag: false,
            prompt_search_drag: false,
            ask_input_drag: None,
            lx_card_press: None,
            selection_click: None,
            task_list_click: None,
            selection_autoscroll: None,
            lx_selection_autoscroll: None,
            drag_autoscroll: None,
            recap_due_at: None,
            agent_title_sync: None,
            resizing_prompt: false,
            prompt_hover: false,
            prompt_collapsed: false,
            panes_collapsed: false,
            compact_restore: None,
            focused: FocusedContainer::Panes,
            prompt: Prompt::new(PaneId::alloc()),
            prompt_root: None,
            prompt_pinned: None,
            prompt_width: DEFAULT_PROMPT_WIDTH,
            prompt_left: false,
            right_tab: RightTab::Prompt,
            right_tab_hover: None,
            right_web_id: PaneId::alloc(),
            right_web: Pane::right_web(),
            workspaces: vec![Workspace {
                name,
                tabs: vec![Tab::single_terminal()],
                active_tab: 0,
                name_is_manual: false,
                cwd,
                is_initial: true,
                git: None,
                prompt: None,
                prompt_panel: PromptPanel::new(),
                lx_model: None,
                layout_dirty: false,
                git_pending: false,
                pty_active: true,
            }],
            active_workspace: 0,
            workspace_history: WorkspaceHistoryPanel::new(),
            tab_scroll: 0,
            tab_hover: None,
            prompt_tree_hover: None,
            prompt_recent_hover: None,
            prompt_recent_scroll_drag: None,
            prompt_todo_selection: None,
            prompt_todo_scroll_drag: None,
            prompt_resize_pending: false,
            prompt_drag: None,
            menu_hover: false,
            workspace_scroll: 0,
            workspace_hover: None,
            workspace_scroll_drag: None,
            prompt_scroll_drag: None,
            task_scroll_drag: None,
            task_list_scroll_drag: None,
            task_agents_scroll_drag: None,
            task_btw_scroll_drag: None,
            prompt_row_click: None,
            page_row_click: None,
            referenced_menu_click: None,
            referenced_search_scroll_drag: None,
            referenced_menu_scroll_drag: None,
            connect_scroll_drag: None,
            terminal_scroll_drag: None,
            lx_scroll_drag: None,
            lx_history_scroll_drag: None,
            agent_hover: None,
            agent_scroll: 0,
            agent_scroll_drag: None,
            installed_agents: Vec::new(),
            new_agent_click: None,
            new_agent_scroll_drag: None,
            bind_session_click: None,
            bind_session_scroll_drag: None,
            bind_worktree_click: None,
            bind_worktree_scroll_drag: None,
            bind_session_request_seq: 0,
            workspace_drag: None,
            workspace_dragging: false,
            workspace_drag_moved: false,
            overlay: None,
            quit_requested_at: None,
            prompt_committed_for_quit: false,
            effects: Vec::new(),
            git_requests: Vec::new(),
            git_retry: HashMap::new(),
            trust_resolutions: Vec::new(),
            referenced: ReferencedFolders::default(),
            referenced_requests: Vec::new(),
            referenced_generation: 0,
            collapsed_groups: Vec::new(),
            repo_worktrees: HashMap::new(),
            shown_git_worktrees: Vec::new(),
            workspace_unopened_hover: None,
            settings_available: false,
            web_open_requested: false,
            models: ModelsSnapshot::default(),
            connect: crate::config::ai::connect::ConnectSettings::default(),
            connect_env: BTreeMap::new(),
            last_connect_provider: None,
            subagents_config: crate::config::subagents::SubagentsSection::default(),
            paste_config: crate::config::paste::PasteConfig::default(),
            sandbox: crate::config::sandbox::SandboxSettings::default(),
            openclaw_config: crate::config::openclaw::OpenClawSettings::default(),
            openclaw: OpenClawRuntimeState::default(),
            openclaw_notices: Vec::new(),
            next_openclaw_notice_id: 1,
            app_focused: true,
            pending_session_titles: std::collections::HashSet::new(),
            pending_prompt_titles: std::collections::HashMap::new(),
            prompt_title_request_counter: 0,
            agents_md_inventory: BTreeMap::new(),
            mcp_inventory: BTreeMap::new(),
            mcp_catalog: BTreeMap::new(),
            hooks_catalog: BTreeMap::new(),
            reviewed_hook_fingerprints: std::collections::HashSet::new(),
            skill_inventory: BTreeMap::new(),
            prompt_history: PromptHistory::new(),
            agent_detail_history: PromptHistory::new(),
            btw_detail_history: PromptHistory::new(),
            todo: TodoPanel::new(),
            pending_todo_prompt_open: None,
            todo_scroll_drag: None,
            todo_hover: None,
            todo_row_click: None,
            todo_drag: None,
            agent_last_working_at: HashMap::new(),
            standalone_lx: false,
            lx_quit_armed_at: None,
        }
    }

    /// 构造独立单窗口 `lx` 状态：单工作区、单标签、单空占位窗格（不启动 PTY）。
    ///
    /// 工作区外框（侧栏 / 标签栏 / Prompt 右栏）全部收起，仅由 `ui::standalone`
    /// 全屏渲染该窗格的 `Lx` 对话；事件循环也不为其创建 `PtySession`。
    pub fn standalone_lx() -> Self {
        let mut state = Self::demo();
        state.standalone_lx = true;
        state.sidebar_collapsed = true;
        state.prompt_collapsed = true;
        state.focused = FocusedContainer::Panes;
        let pane_id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(pane_id) {
            pane.kind = PaneKind::Placeholder;
            pane.view = PaneView::Lx;
            pane.cwd = std::env::current_dir()
                .ok()
                .map(|dir| std::fs::canonicalize(&dir).unwrap_or(dir));
        }
        state
    }

    /// 独立 `lx` 模式下唯一的 `Lx` 根窗格标识。
    pub fn standalone_pane_id(&self) -> Option<PaneId> {
        self.standalone_lx.then(|| self.active_tab().layout.focus())
    }

    /// 测试用：单窗格处于 `Lx` 视图、工作区外框保持展开的状态。
    #[cfg(test)]
    pub fn demo_lx() -> Self {
        let mut state = Self::demo();
        let pane = state.active_tab().layout.focus();
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.view = PaneView::Lx;
        }
        state
    }

    /// 指定窗格当前是否处于激活的 `Lx` 对话交互界面。
    ///
    /// 工作区模式恒为 false：终端窗格即使内部运行着 `lx`，按键/粘贴/滚轮
    /// 也一律转发给 PTY，由窗格内的独立 `lx` 进程自己处理。
    pub fn is_lx_pane(&self, id: PaneId) -> bool {
        self.pane_anywhere(id)
            .is_some_and(|pane| pane.view == PaneView::Lx)
    }

    /// 是否存在任一处于 `Automation` 入口的 `Lx` 窗格。
    pub fn has_any_automation_pane(&self) -> bool {
        self.all_pane_ids().into_iter().any(|pane| {
            self.pane_anywhere(pane)
                .is_some_and(|p| p.view == PaneView::Lx && p.lx.entry == LxEntry::Automation)
        })
    }

    /// 窗格内容区：工作区扣掉四边边框；独立 `lx` 窗口全屏无边框，原样返回。
    ///
    /// 渲染与鼠标命中共用同一口径，避免独立窗口最外圈 1 列/行点击漂移。
    pub fn pane_inner(&self, rect: ratatui::layout::Rect) -> ratatui::layout::Rect {
        if self.standalone_lx {
            rect
        } else {
            crate::tiling::pane_inner_rect(rect)
        }
    }

    /// 当前工作区。
    pub fn active_workspace(&self) -> &Workspace {
        &self.workspaces[self.active_workspace]
    }

    /// 当前工作区（可变）。
    pub fn active_workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspaces[self.active_workspace]
    }

    /// 把按项目/工作区汇总的 AGENTS.md、MCP、skill 计数同步到所有窗格；新窗格、切换工作区与
    /// 状态事件都走这一条路径，避免窗格自己维护第二份真相。
    pub fn sync_lx_inventory(&mut self) -> bool {
        let workspace_meta: Vec<(Option<PathBuf>, usize, StartupCount)> = self
            .workspaces
            .iter()
            .map(|workspace| {
                let root = workspace.repo_key().map(Path::to_path_buf);
                let agents_md = self
                    .agents_md_inventory
                    .get(&workspace.cwd)
                    .or_else(|| self.agents_md_inventory.get(&root))
                    .copied()
                    .unwrap_or(0);
                let skills = self.skill_inventory.get(&root).copied().unwrap_or_default();
                (root, agents_md, skills)
            })
            .collect();
        let mut changed = false;
        for (workspace, (root, agents_md, skills)) in self.workspaces.iter_mut().zip(workspace_meta)
        {
            for tab in &mut workspace.tabs {
                for id in tab.layout.pane_ids() {
                    if let Some(pane) = tab.pane_mut(id) {
                        let mcp = Self::compute_pane_mcp_count(
                            &self.mcp_catalog,
                            &self.mcp_inventory,
                            root.as_deref(),
                            pane.lx.disabled_mcp_servers(),
                        );
                        let counts = StartupCounts {
                            agents_md,
                            mcp,
                            skills,
                        };
                        if pane.lx.startup != counts {
                            pane.lx.startup = counts;
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    fn compute_pane_mcp_count(
        mcp_catalog: &BTreeMap<PathBuf, Vec<McpCatalogEntry>>,
        mcp_inventory: &BTreeMap<PathBuf, StartupCount>,
        root: Option<&Path>,
        disabled: &std::collections::BTreeSet<String>,
    ) -> StartupCount {
        let Some(root) = root else {
            return StartupCount::default();
        };
        if let Some(entries) = mcp_catalog.get(root) {
            let mut total = 0usize;
            let mut ready = 0usize;
            let mut errors = 0usize;
            let mut starting = 0usize;
            for entry in entries {
                if !entry.config_enabled || disabled.contains(&entry.name) {
                    continue;
                }
                total += 1;
                match entry.runtime {
                    McpRuntimeState::Ready { .. } => ready += 1,
                    McpRuntimeState::Failed { .. } | McpRuntimeState::NeedsLogin => errors += 1,
                    McpRuntimeState::Connecting => starting += 1,
                }
            }
            let settled = ready.saturating_add(errors);
            return StartupCount {
                total,
                ready,
                errors,
                loading: starting > 0 || (total > 0 && settled < total),
            };
        }
        mcp_inventory.get(root).copied().unwrap_or_default()
    }

    /// 显示中 prompt 的工作区索引：钉住时为其目标，否则为激活工作区。
    pub fn prompt_workspace(&self) -> usize {
        self.prompt_pinned.unwrap_or(self.active_workspace)
    }

    /// 显示中 prompt 所属工作区；索引由构造与切换路径维持有效。
    pub fn prompt_owner(&self) -> &Workspace {
        &self.workspaces[self.prompt_workspace()]
    }

    /// 引用文件夹的归属键：显示中 prompt 所属工作区的 prompt 键；
    /// 钉住时取被钉住工作区，切换侧栏活动工作区不改变归属。
    pub fn referenced_key(&self) -> Option<PathBuf> {
        self.workspaces
            .get(self.prompt_workspace())
            .and_then(|workspace| workspace.repo_key())
            .map(PathBuf::from)
    }

    /// 当前标签。
    pub fn active_tab(&self) -> &Tab {
        let workspace = self.active_workspace();
        &workspace.tabs[workspace.active_tab]
    }

    /// 当前标签（可变）。
    pub fn active_tab_mut(&mut self) -> &mut Tab {
        let index = self.active_workspace().active_tab;
        &mut self.active_workspace_mut().tabs[index]
    }

    /// 当前焦点窗格。
    pub fn active_pane(&self) -> Option<&Pane> {
        let tab = self.active_tab();
        tab.pane(tab.layout.focus())
    }

    /// 当前焦点窗格（可变）；lx 输入按此写入。
    pub fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        let focus = self.active_tab().layout.focus();
        self.active_tab_mut().pane_mut(focus)
    }

    /// 任意工作区/标签中的窗格（含右侧全局 `Web` 面板）；PTY 装配与只读查询使用。
    pub fn pane_anywhere(&self, id: PaneId) -> Option<&Pane> {
        if self.is_right_web_pane(id) {
            return Some(&self.right_web);
        }
        self.workspaces
            .iter()
            .flat_map(|workspace| workspace.tabs.iter())
            .find_map(|tab| tab.pane(id))
    }

    /// 窗格所属工作区（任意标签内）；渲染身份标签与工作区级查询使用。
    pub fn workspace_for_pane(&self, id: PaneId) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|workspace| workspace.tabs.iter().any(|tab| tab.pane(id).is_some()))
    }

    /// 窗格所属工作区的工作目录；PTY 启动目录、git 查询与 agent 工具根依据。
    pub fn workspace_cwd_for_pane(&self, id: PaneId) -> Option<PathBuf> {
        self.workspace_for_pane(id)
            .and_then(|workspace| workspace.cwd.clone())
    }

    /// 窗格当前会话生效的工作目录：优先取会话级 `active_cwd` 覆盖，否则回退工作区启动目录。
    pub fn session_cwd_for_pane(&self, id: PaneId) -> Option<PathBuf> {
        self.pane_anywhere(id)
            .and_then(|pane| pane.lx.cwd_switch.active_cwd.clone())
            .or_else(|| self.workspace_cwd_for_pane(id))
    }

    /// 窗格的 chat 会话存储键：git 工作区取仓库主 checkout，使同一仓库的主
    /// checkout 与 linked worktree 共用一份 `/resume` 列表；其余取工作区 cwd。
    ///
    /// **只用于 DB 键**：agent 执行 cwd 仍是 [`Self::workspace_cwd_for_pane`]，
    /// 否则在 worktree 里发的消息会把文件改到主 checkout。
    pub fn chat_session_key_for_pane(&self, id: PaneId) -> Option<PathBuf> {
        self.workspace_for_pane(id)
            .and_then(|workspace| workspace.repo_key())
            .map(Path::to_path_buf)
    }

    /// 窗格所属项目的根目录：优先取 git 主仓库根（`repo_key`），若 git 尚未刷新且路径位于
    /// `<repo>/.worktrees/...` 下则剥离 `.worktrees/...` 回退到项目主根。
    pub fn project_root_for_pane(&self, id: PaneId) -> Option<PathBuf> {
        let root = self.chat_session_key_for_pane(id)?;
        for ancestor in root.ancestors() {
            if ancestor.file_name().and_then(|name| name.to_str()) == Some(".worktrees")
                && let Some(repo_root) = ancestor.parent()
                && !repo_root.as_os_str().is_empty()
            {
                return Some(repo_root.to_path_buf());
            }
        }
        Some(root)
    }

    /// lx 聊天视图用于工具卡片相对路径收短的基准目录：
    /// 处于 `PaneView::Lx` 且会话已切换 `active_cwd` 时采用 `session_cwd_for_pane`，
    /// 否则沿用启动项目根 `project_root_for_pane`。
    pub fn chat_project_root_for_pane(&self, id: PaneId) -> Option<PathBuf> {
        if let Some(pane) = self.pane_anywhere(id)
            && pane.view == PaneView::Lx
            && pane.lx.cwd_switch.active_cwd.is_some()
        {
            return self.session_cwd_for_pane(id);
        }
        self.project_root_for_pane(id)
    }

    /// 指定窗格上的选区。
    pub fn selection_for(&self, pane: PaneId) -> Option<&Selection> {
        self.selection
            .as_ref()
            .filter(|selection| selection.pane() == pane)
    }

    /// 全选 prompt 文本：按视觉行数与文本区宽度构造覆盖全文的选区；
    /// 文本为空时构造空选区（无高亮、无脏状态）。
    pub fn select_all_prompt(&mut self) {
        self.prompt.clear_preview_selection();
        let rows = self.prompt.visual_rows().len();
        let (width, _) = self.prompt.size();
        let max_row = rows.saturating_sub(1) as i32;
        let max_col = if self.prompt.text().is_empty() {
            0
        } else {
            width.saturating_sub(1).max(u16::from(max_row == 0))
        };
        self.selection = Some(Selection::full(self.prompt.id(), max_row, max_col));
    }

    /// 任意工作区/标签中的窗格（可变，含右侧全局 `Web` 面板）；PTY 输出按窗格标识投递。
    pub fn pane_mut_anywhere(&mut self, id: PaneId) -> Option<&mut Pane> {
        if self.is_right_web_pane(id) {
            return Some(&mut self.right_web);
        }
        for workspace in &mut self.workspaces {
            for tab in &mut workspace.tabs {
                if let Some(pane) = tab.pane_mut(id) {
                    return Some(pane);
                }
            }
        }
        None
    }

    /// 窗格当前生效的沙箱配置（用会话级 `/permission` 覆盖全局默认模式）。
    pub fn effective_sandbox_for_pane(
        &self,
        id: PaneId,
    ) -> crate::config::sandbox::SandboxSettings {
        let mut settings = self.sandbox.clone();
        if let Some(mode) = self.pane_anywhere(id).and_then(|pane| pane.lx.sandbox_mode) {
            settings.mode = mode;
        }
        settings
    }

    /// 全部可运行 PTY 的窗格标识；prompt 编辑器不启动进程，不在其中。
    pub fn all_pane_ids(&self) -> Vec<PaneId> {
        self.workspaces
            .iter()
            .flat_map(|workspace| workspace.tabs.iter())
            .flat_map(|tab| tab.layout.pane_ids())
            .collect()
    }

    /// 全部已激活 PTY 懒启动的工作区内的窗格标识（`pty_active == true`）。
    pub fn all_active_pty_pane_ids(&self) -> Vec<PaneId> {
        self.workspaces
            .iter()
            .filter(|workspace| workspace.pty_active)
            .flat_map(|workspace| workspace.tabs.iter())
            .flat_map(|tab| tab.layout.pane_ids())
            .collect()
    }

    /// 是否存在需要 loading 心跳的 lx 窗格：生成中、本地命令在跑，或 `/compact`
    /// 正在执行（摘要请求没有流式输出，但输入框上方那一行要显示压缩进度）。
    ///
    /// 工作区窗格是纯终端（`Terminal` 视图），只有独立窗口的 `Lx` 窗格参与心跳。
    pub fn has_streaming_lx(&self) -> bool {
        self.all_lx_pane_ids().into_iter().any(|pane| {
            self.pane_anywhere(pane).is_some_and(|target| {
                target.view == PaneView::Lx
                    && (target.lx.chat.status.streaming
                        || target.lx.chat.has_running_shell()
                        || target.lx.compact.is_running()
                        || target.lx.web_report.is_some()
                        || target.lx.recap.pending.is_some()
                        // 详情会话（子 agent / BTW 线程）的手动压缩同样是静默等待，
                        // 必须驱动计时与呼吸帧，否则界面整段冻结。
                        || target.lx.any_detail_compacting()
                        // 子 agent 或外部 ACP agent 在后台跑时主 loading 也要扫描，即使面板没开。
                        || target.lx.agents.runs.iter().any(|run| run.is_running())
                        || target.lx.external_agents.running_count() > 0
                        // 超过 300ms 露出的同步 Hook 需要驱动菱形呼吸帧。
                        || target.lx.hooks.has_visible_live_runs()
                        // BTW 只有当前显示线程的帧会被推进；后台线程的完成由事件
                        // 回投，不需要 10Hz 空唤醒。
                        || (target.lx.is_btw_tab()
                            && target
                                .lx
                                .btw
                                .active_thread()
                                .is_some_and(|thread| thread.is_loading() || !thread.loaded)))
            })
        })
    }

    /// 当前激活工作区内全部窗格标识（按标签与树序）；Agent 探测扫描用。
    pub fn active_pane_ids(&self) -> Vec<PaneId> {
        self.active_workspace()
            .tabs
            .iter()
            .flat_map(|tab| tab.layout.pane_ids())
            .collect()
    }

    /// 当前工作区焦点终端窗格的实时 cwd；非终端或尚未轮询到时 None。
    pub fn active_terminal_cwd(&self) -> Option<PathBuf> {
        self.active_pane()
            .filter(|pane| pane.kind == PaneKind::Terminal)
            .and_then(|pane| pane.cwd.clone())
    }

    /// 分配下一个 OpenClaw Notice 唯一 ID。
    pub(crate) fn alloc_openclaw_notice_id(&mut self) -> u64 {
        let id = self.next_openclaw_notice_id;
        self.next_openclaw_notice_id = self.next_openclaw_notice_id.saturating_add(1).max(1);
        id
    }
}

#[cfg(test)]
mod tests;

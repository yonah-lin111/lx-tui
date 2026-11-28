//! 浮层模型：右键菜单、重命名输入与关闭确认；同一时刻最多存在一个浮层。

pub mod hook_review;
pub mod openclaw_notice;
pub mod openclaw_tasks;
mod text_input;

use std::path::PathBuf;

use crate::tiling::PaneId;

pub use hook_review::{HookReviewButton, HookReviewDialog, HookReviewItem};
pub use openclaw_notice::OpenClawNoticeDialog;
pub use openclaw_tasks::OpenClawTasksDialog;
pub use text_input::TextInput;

use super::prompt::{PromptEditing, PromptPageId, RecentPageRow};
use super::state::AgentPromptRef;
use super::trust::TrustWorkspace;
use crate::detect::AgentKind;

/// 删除确认浮层要求输入的固定英文确认口令（忽略首尾空白与 ASCII 大小写）。
pub const CONFIRM_DELETE_PHRASE: &str = "confirm delete";

/// 删除确认浮层中待删除工作区列表的最大可视行数（超出时显示滚动条并支持滚动）。
pub const CONFIRM_DELETE_LIST_MAX_ROWS: usize = 5;

/// 浮层种类：按键路由与渲染按种类分派。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    Menu,
    Rename,
    ConfirmClose,
    NewWorkspace,
    TrustWorkspace,
    NewNode,
    SaveDraft,
    /// 引用文件夹目录弹窗（编辑视图工具栏文件夹按钮）。
    ReferencedFolderMenu,
    /// 引用文件夹路径输入弹窗。
    ReferencedFolderInput,
    /// 引用文件夹内容搜索弹窗。
    ReferencedFolderSearch,
    /// 引用文件夹删除确认浮层。
    ReferencedFolderDelete,
    /// `/resume` 会话编辑模态：改名与删除（`Shift+Enter` 打开）。
    ResumeSessionEdit,
    /// `/connect` 预设供应商居中模态。
    Connect,
    /// 侧栏 Agents 标题编辑：自定义输入 + Recent 页选择。
    AgentTitle,
    /// 侧栏 Agents：选择已安装的 CLI Agent 新建标签。
    NewAgent,
    /// Todo 移动模态：将单条或整个聚合组移至其他作用域。
    MoveTodo,
    /// OpenClaw 后台通知中心模态（手风琴式列表）。
    OpenClawNotice,
    /// OpenClaw 3 标签管控模态（Tasks / Schedule / Agents）。
    OpenClawTasks,
    /// 仓库 `.lx/hooks.json` 信任审查弹窗。
    HookReview,
}

/// 浮层：同一时刻最多一个，由 `Option` 保证。
#[derive(Debug)]
pub enum Overlay {
    Menu(Menu),
    Rename(Rename),
    ConfirmClose(ConfirmClose),
    NewWorkspace(NewWorkspace),
    TrustWorkspace(TrustWorkspace),
    NewNode(NewNode),
    SaveDraft(SaveDraft),
    ReferencedFolderMenu(ReferencedFolderMenu),
    ReferencedFolderInput(ReferencedFolderInput),
    ReferencedFolderSearch(ReferencedFolderSearch),
    ReferencedFolderDelete(ReferencedFolderDelete),
    /// `/resume` 会话编辑模态：改名与删除（`Shift+Enter` 打开）。
    ResumeSessionEdit(ResumeSessionEdit),
    /// `/connect` 预设供应商居中模态。
    Connect(Box<crate::app::state::ConnectPanel>),
    /// 侧栏 Agents 标题编辑：自定义输入 + Recent 页选择。
    AgentTitle(AgentTitleDialog),
    /// 侧栏 Agents：选择已安装的 CLI Agent 新建标签。
    NewAgent(NewAgentDialog),
    /// Todo 移动模态：选择目标作用域（支持单条/整组切换与搜索）。
    MoveTodo(MoveTodoDialog),
    /// OpenClaw 后台通知中心模态（手风琴式列表）。
    OpenClawNotice(OpenClawNoticeDialog),
    /// OpenClaw 3 标签管控模态（Tasks / Schedule / Agents）。
    OpenClawTasks(OpenClawTasksDialog),
    /// 仓库 `.lx/hooks.json` 信任审查弹窗。
    HookReview(HookReviewDialog),
}

impl Overlay {
    /// 浮层种类。
    pub fn kind(&self) -> OverlayKind {
        match self {
            Self::Menu(_) => OverlayKind::Menu,
            Self::Rename(_) => OverlayKind::Rename,
            Self::ConfirmClose(_) => OverlayKind::ConfirmClose,
            Self::NewWorkspace(_) => OverlayKind::NewWorkspace,
            Self::TrustWorkspace(_) => OverlayKind::TrustWorkspace,
            Self::NewNode(_) => OverlayKind::NewNode,
            Self::SaveDraft(_) => OverlayKind::SaveDraft,
            Self::ReferencedFolderMenu(_) => OverlayKind::ReferencedFolderMenu,
            Self::ReferencedFolderInput(_) => OverlayKind::ReferencedFolderInput,
            Self::ReferencedFolderSearch(_) => OverlayKind::ReferencedFolderSearch,
            Self::ReferencedFolderDelete(_) => OverlayKind::ReferencedFolderDelete,
            Self::ResumeSessionEdit(_) => OverlayKind::ResumeSessionEdit,
            Self::Connect(_) => OverlayKind::Connect,
            Self::AgentTitle(_) => OverlayKind::AgentTitle,
            Self::NewAgent(_) => OverlayKind::NewAgent,
            Self::MoveTodo(_) => OverlayKind::MoveTodo,
            Self::OpenClawNotice(_) => OverlayKind::OpenClawNotice,
            Self::OpenClawTasks(_) => OverlayKind::OpenClawTasks,
            Self::HookReview(_) => OverlayKind::HookReview,
        }
    }

    /// 浮层内的单行输入框；无输入框的浮层返回 None。
    pub fn input(&self) -> Option<&TextInput> {
        match self {
            Self::Rename(r) => Some(&r.input),
            Self::ConfirmClose(c) => Some(&c.input),
            Self::NewWorkspace(ws) => Some(&ws.input),
            Self::NewNode(n) => Some(&n.name),
            Self::SaveDraft(d) => Some(&d.name),
            Self::ReferencedFolderInput(i) => Some(&i.input),
            Self::ReferencedFolderSearch(s) => Some(&s.query),
            Self::ResumeSessionEdit(r) => Some(&r.input),
            Self::Connect(panel) if panel.has_text_input() => Some(&panel.input),
            Self::AgentTitle(dialog) => Some(&dialog.input),
            Self::NewAgent(dialog) => Some(&dialog.query),
            Self::MoveTodo(dialog) => Some(&dialog.query),
            _ => None,
        }
    }

    /// 浮层内的单行输入框可变引用；无输入框的浮层返回 None。
    pub fn input_mut(&mut self) -> Option<&mut TextInput> {
        match self {
            Self::Rename(r) => Some(&mut r.input),
            Self::ConfirmClose(c) => Some(&mut c.input),
            Self::NewWorkspace(ws) => Some(&mut ws.input),
            Self::NewNode(n) => Some(&mut n.name),
            Self::SaveDraft(d) => Some(&mut d.name),
            Self::ReferencedFolderInput(i) => Some(&mut i.input),
            Self::ReferencedFolderSearch(s) => Some(&mut s.query),
            Self::ResumeSessionEdit(r) => Some(&mut r.input),
            Self::Connect(panel) if panel.has_text_input() && !panel.validating => {
                Some(&mut panel.input)
            }
            Self::AgentTitle(dialog) => Some(&mut dialog.input),
            Self::NewAgent(dialog) => Some(&mut dialog.query),
            Self::MoveTodo(dialog) => Some(&mut dialog.query),
            _ => None,
        }
    }

    /// 当前浮层是否存在可见且非空的文本选区。
    pub fn has_selection(&self) -> bool {
        self.input().is_some_and(TextInput::has_selection)
    }

    /// 清除当前浮层内单行输入框的文本选区（不受校验锁定状态限制）。
    pub fn clear_selection(&mut self) {
        match self {
            Self::Rename(r) => r.input.clear_selection(),
            Self::ConfirmClose(c) => c.input.clear_selection(),
            Self::NewWorkspace(ws) => ws.input.clear_selection(),
            Self::NewNode(n) => n.name.clear_selection(),
            Self::SaveDraft(d) => d.name.clear_selection(),
            Self::ReferencedFolderInput(i) => i.input.clear_selection(),
            Self::ReferencedFolderSearch(s) => s.query.clear_selection(),
            Self::ResumeSessionEdit(r) => r.input.clear_selection(),
            Self::Connect(panel) => panel.input.clear_selection(),
            Self::AgentTitle(dialog) => dialog.input.clear_selection(),
            Self::NewAgent(dialog) => dialog.query.clear_selection(),
            Self::MoveTodo(dialog) => dialog.query.clear_selection(),
            _ => {}
        }
    }
}

/// `/resume` 会话编辑模态：目标会话、标题输入与删除确认态。
///
/// 归属键（工作区 cwd + 发起窗格）随打开时固定：键变化即作废，避免把 A 工作区的
/// 会话改到 B 工作区的库里。改名与删除都是异步落库，成功回执后才更新列表。
#[derive(Debug)]
pub struct ResumeSessionEdit {
    /// 发起窗格（回执按它路由回 `/resume` 面板）。
    pub pane: PaneId,
    /// 该会话所属工作区 cwd（打开时快照）。
    pub workspace: PathBuf,
    pub session_id: String,
    /// 标题输入（预填当前标题）。
    pub input: TextInput,
    /// 已进入删除确认态（再按 `^D`/`Enter` 才真删）。
    pub confirming_delete: bool,
    /// 模态内提示（如 `Session busy`）；显示在按钮行上方。
    pub hint: Option<String>,
}

/// 引用文件夹目录弹窗：锚点、行快照与高亮项。
///
/// 行快照在打开时按项目快照生成；弹窗为模态，行集合在打开期间不再变化。
/// 归属的 prompt 键与项目身份随菜单固定，避免切换工作区后误用旧结果。
#[derive(Debug)]
pub struct ReferencedFolderMenu {
    pub anchor: (u16, u16),
    /// 弹窗归属的 prompt 键（显示中工作区）。
    pub key: Option<PathBuf>,
    /// 空状态、`[add]` 或某条记录。
    pub rows: Vec<ReferencedFolderMenuRow>,
    pub selected: usize,
    /// 指针悬停行：仅铺悬停底色，不移动 `❯` 选中标记；`None` 表示指针不在行上。
    pub hover: Option<usize>,
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动后清空，窗口重新跟随高亮。
    pub viewport: Option<usize>,
}

/// 引用文件夹目录弹窗行：空状态、数据库不可用、新建动作或一条记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferencedFolderMenuRow {
    /// 无记录（可选新增）。
    Empty,
    /// 数据库不可用：无法加载/保存（不伪装成空表）。
    Unavailable,
    Add,
    Folder {
        id: i64,
        path: PathBuf,
    },
}

/// 引用文件夹路径输入弹窗：单行输入与校验状态。
#[derive(Debug)]
pub struct ReferencedFolderInput {
    /// 来源菜单的锚点；成功后重开菜单沿用同一锚点。
    pub anchor: (u16, u16),
    pub input: TextInput,
    /// 归属的 prompt 键（打开时的显示中工作区）；键变化时弹窗作废。
    pub key: Option<PathBuf>,
    /// 校验中（阻止重复提交）。
    pub validating: bool,
    /// 校验产生的错误提示；None 表示无错误。
    pub error: Option<&'static str>,
    /// 在途校验的请求代号。
    pub request: Option<u64>,
}

/// 引用文件夹内容搜索弹窗：搜索根、过滤输入、候选与请求代号。
#[derive(Debug)]
pub struct ReferencedFolderSearch {
    /// 来源菜单锚点；`Esc` 关闭时据此重开菜单。
    pub anchor: (u16, u16),
    /// 所属项目记录的 id（删除后弹窗须失效）。
    pub folder: i64,
    /// 归属的 prompt 键。
    pub key: Option<PathBuf>,
    /// 当前搜索范围根（进入子目录后收窄）。
    pub root: PathBuf,
    /// 初始根（`Ctrl+Z` 回退到此即停）。
    pub initial_root: PathBuf,
    /// 搜索范围栈（`Ctrl+Z` 逐级回退）。
    pub stack: Vec<PathBuf>,
    pub query: TextInput,
    /// 扫描到的全部候选（未筛选）。
    pub entries: Vec<crate::app::referenced::ReferencedEntry>,
    /// 待展示的候选（已按输入筛选）。
    pub items: Vec<crate::app::referenced::ReferencedEntry>,
    /// 扫描本身命中条目上限（结果被截断）。
    pub scan_truncated: bool,
    /// 展示候选命中展示上限（结果被截断）。
    pub truncated: bool,
    pub selected: usize,
    /// 滚轮滚动后的显式窗口起点；键盘移动/筛选后清空，窗口重新跟随高亮。
    pub viewport: Option<usize>,
    /// 后台扫描尚未返回。
    pub loading: bool,
    /// 扫描根不可访问。
    pub failed: bool,
    /// 在途扫描请求代号；结果代号不匹配即丢弃。
    pub request: Option<u64>,
}

/// 引用文件夹删除确认浮层：归属键与待删记录。
#[derive(Debug)]
pub struct ReferencedFolderDelete {
    pub key: Option<PathBuf>,
    pub id: i64,
    pub path: PathBuf,
}

/// 新建节点命名浮层：文件夹或提示词条目；名称输入与来源选择器。
#[derive(Debug)]
pub struct NewNode {
    pub kind: NewNodeKind,
    /// 名称（预填对应默认名，可编辑）。
    pub name: TextInput,
    /// 来自草稿保存选择器（仅文件夹）：取消或确认后恢复该选择器
    /// （确认后由服务刷新条目并选中新文件夹）。
    pub resume: Option<Box<SaveDraft>>,
}

/// 新建节点种类：新建文件夹或新建提示词条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewNodeKind {
    /// 新建文件夹：`parent_id` 为父文件夹（`None` 为根层）。
    Folder { parent_id: Option<i64> },
    /// 新建提示词：`folder_id` 为所属文件夹（`None` 为根层）。
    Prompt { folder_id: Option<i64> },
}

/// 草稿保存选择器：工作区、提示词名称输入、候选目标与高亮项。
#[derive(Debug)]
pub struct SaveDraft {
    pub workspace: usize,
    /// 保存的提示词名称（预填默认名，可编辑）。
    pub name: TextInput,
    pub entries: Vec<SaveDraftEntry>,
    pub selected: usize,
}

/// 草稿保存目标项：根层、现有文件夹（含层级缩进）或追加动作行。
#[derive(Debug)]
pub enum SaveDraftEntry {
    Root,
    Folder {
        id: i64,
        depth: usize,
        name: String,
    },
    /// 动作行：点击/回车打开新建文件夹命名浮层。
    AddFolder,
}

/// 右键菜单：锚点、目标、命令列表、高亮项索引、滚动偏移与当前项行内二次确认态。
#[derive(Debug)]
pub struct Menu {
    pub anchor: (u16, u16),
    pub target: OverlayTarget,
    pub commands: Vec<MenuCommand>,
    pub selected: usize,
    pub confirming: bool,
    /// 滚轮/悬停固定的视口起点；`None` 表示自动跟随 `selected`。
    pub scroll: Option<usize>,
}

/// 菜单与关闭确认作用目标：工作区、工作区内的标签或标签内的窗格，以及提示词树节点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayTarget {
    Workspace(usize),
    /// 侧栏未打开（灰色）git worktree 行。
    UnopenedWorktree(crate::app::state::UnopenedWorktreeTarget),
    /// 工作区历史列表条目（`entries` 中的原始下标）。
    WorkspaceHistory(usize),
    /// 工作区历史列表中全部路径不存在的失效条目。
    MissingWorkspaces,
    /// 工作区列表空白区域。
    WorkspaceList,
    Tab {
        workspace: usize,
        tab: usize,
    },
    Pane {
        workspace: usize,
        tab: usize,
        pane: PaneId,
    },
    /// 提示词树根层文件夹。
    PromptFolder {
        workspace: usize,
        folder_id: i64,
    },
    /// 提示词条目。
    PromptItem {
        workspace: usize,
        item_id: i64,
    },
    /// 临时提示词（仅内存，不入库）。
    TempPrompt {
        workspace: usize,
        temp_id: u64,
    },
    /// 提示词树空白区域。
    PromptTree {
        workspace: usize,
    },
    /// 提示词页（页列表行菜单目标）：owner 为条目或临时提示词。
    PromptPage {
        workspace: usize,
        owner: PromptEditing,
        page: PromptPageId,
    },
    /// 页列表空白区域。
    PromptPages {
        workspace: usize,
        owner: PromptEditing,
    },
    /// Todo 条目。
    TodoItem {
        id: String,
    },
    /// Todo 列表空白区域。
    TodoBlank,
    /// Todo 列表管理页中的作用域条目。
    TodoScope {
        scope: crate::app::state::todo::TodoScope,
        label: String,
    },
    /// 侧栏 Agents 条目；同一窗格至多一个终端 Agent，`kind` 用于确认目标未漂移。
    Agent {
        workspace: usize,
        tab: usize,
        pane: PaneId,
        kind: AgentKind,
        /// 打开菜单时是否带 Recent 绑定；固化移除项文案，避免菜单存续期间翻转。
        bound: bool,
    },
    /// 侧栏 Agents 列表空白区域。
    AgentsBlank {
        workspace: usize,
    },
    /// Prompt 编辑器选区右键包裹目标。
    PromptSelectionWrap {
        range: std::ops::Range<usize>,
        custom_names: Vec<String>,
    },
    /// Prompt 编辑器 `[Pasted ...]` 芯片右键解包目标。
    PromptPasteChip {
        raw_range: std::ops::Range<usize>,
    },
    /// `lx` 输入框选区右键包裹目标（作用于当前激活编辑器）。
    LxSelectionWrap {
        pane: PaneId,
        range: std::ops::Range<usize>,
        custom_names: Vec<String>,
    },
    /// `lx` 输入框 `[Pasted ...]` 芯片右键解包目标（作用于当前激活编辑器）。
    LxPasteChip {
        pane: PaneId,
        raw_range: std::ops::Range<usize>,
    },
}

/// 菜单命令；文案由 `ui/text.rs` 按命令映射，app 层不持有用户可见字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    NewTab,
    NewTerminal,
    NewWorkspace,
    RenameWorkspace,
    ShowGitWorktrees,
    HideGitWorktrees,
    OpenPrompt,
    CloseWorkspace,
    RenameTab,
    CloseTab,
    SplitRight,
    SplitDown,
    SwitchToWorkspaceCwd,
    SyncWorkspaceToTerminalCwd,
    ClosePane,
    NewPrompt,
    NewFolder,
    NewSubFolder,
    RenameFolder,
    DeleteFolder,
    RenamePrompt,
    DeletePrompt,
    /// 删除临时提示词（仅内存、立即生效、无确认浮层）。
    DeleteTemp,
    EditPrompt,
    CopyPromptContent,
    CopyPath,
    NewTodo,
    EditTodo,
    GroupTodoWithNext,
    SplitTodoFromGroup,
    UngroupTodoAll,
    CycleTodoPriority,
    MoveTodo,
    /// 已绑定 Prompt 的 Todo：解绑全部 Prompt 页（行内二次确认）。
    UnbindTodoPrompt,
    DeleteTodo,
    SortTodos,
    /// Todo 列表管理页：打开目标作用域。
    OpenTodoScope,
    /// Todo 列表管理页：清空目标作用域已完成条目（行内二次确认）。
    ClearScopeCompleted,
    /// Todo 列表管理页：将该工作区全部条目移入 Global（行内二次确认）。
    MoveScopeToGlobal,
    /// Todo 列表管理页：清空目标作用域全部条目（行内二次确认）。
    ClearScopeAll,
    /// 页列表：打开该页（切页并回编辑视图）。
    OpenPage,
    /// 编辑视图：全选当前页正文。
    SelectAll,
    /// 编辑视图/页列表：重命名页标题（滚回顶部并选中 `{title: ...}`）。
    RenamePage,
    /// 编辑视图/页列表：复制该页全文。
    CopyPageContent,
    /// 编辑视图/页列表：末尾新建页并打开。
    NewPage,
    /// 编辑视图/页列表：基于目标页克隆新页并切入。
    ForkPage,
    /// Prompt 编辑区：快速同步并聚焦当前页绑定的 Agent 窗格。
    SyncBoundAgent,
    /// Prompt 编辑区：解除当前页与 Agent 的绑定并清空该 Agent 侧栏标题。
    UnbindBoundAgent,
    /// 页列表：删除该页（行内二次确认）。
    DeletePage,
    /// 工作区历史列表：打开该工作区。
    OpenWorkspaceHistory,
    /// 侧栏未打开 git worktree：打开并切换到该工作区。
    OpenWorktree,
    /// 工作区历史列表：删除工作区（菜单内 2 击确认 + 模态弹窗输入确认后级联删除）。
    DeleteWorkspaceHistory,
    /// 工作区历史列表：一键删除全部路径不存在的工作区（菜单内 2 击确认 + 模态弹窗输入确认）。
    DeleteMissingWorkspaces,
    /// 侧栏 Agents：编辑标题（纯内存覆盖）。
    EditAgentTitle,
    /// 侧栏 Agents：快速同步激活该 Agent 窗格并打开绑定 Prompt 页。
    SyncBoundPrompt,
    /// 侧栏 Agents：移除标题覆盖（含 Recent 页绑定）。
    RemoveAgentTitle,
    /// 侧栏 Agents：选择已安装的 CLI Agent 并新建标签启动。
    NewAgent,
    /// 侧栏 Agents：原地杀掉并重启终端外部 CLI Agent 的 PTY 进程（行内二次确认）。
    RestartAgent,
    /// 侧栏 Agents：关闭条目（关闭所属窗格/标签）。
    CloseAgent,
    /// 选区右键：包裹为折叠文本芯片。
    WrapAsText,
    /// 选区右键：包裹为折叠代码芯片。
    WrapAsCode,
    /// 选区右键：包裹为折叠日志芯片。
    WrapAsLog,
    /// 选区右键：包裹为自定义折叠芯片（索引指向 `OverlayTarget::*SelectionWrap.custom_names`）。
    WrapAsCustom(usize),
    /// `[Pasted ...]` 芯片右键：移除包裹标签，还原原始正文。
    UnwrapPasteTag,
}

impl MenuCommand {
    /// 该命令是否需要在右键菜单行内进行二次确认。
    pub fn requires_confirm(self) -> bool {
        matches!(
            self,
            Self::CloseWorkspace
                | Self::CloseTab
                | Self::ClosePane
                | Self::DeleteFolder
                | Self::DeletePrompt
                | Self::DeleteTodo
                | Self::UnbindTodoPrompt
                | Self::UnbindBoundAgent
                | Self::DeletePage
                | Self::DeleteWorkspaceHistory
                | Self::DeleteMissingWorkspaces
                | Self::SwitchToWorkspaceCwd
                | Self::SyncWorkspaceToTerminalCwd
                | Self::RestartAgent
                | Self::CloseAgent
                | Self::RemoveAgentTitle
                | Self::ClearScopeCompleted
                | Self::MoveScopeToGlobal
                | Self::ClearScopeAll
        )
    }
}

/// 重命名作用目标：工作区、标签或提示词树节点；窗格与页不可重命名，因此不在此枚举内。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameTarget {
    Workspace(usize),
    WorkspaceHistory(usize),
    Tab { workspace: usize, tab: usize },
    PromptFolder { workspace: usize, folder_id: i64 },
    PromptItem { workspace: usize, item_id: i64 },
}

/// 重命名浮层：目标与单行输入。
#[derive(Debug)]
pub struct Rename {
    pub target: RenameTarget,
    pub input: TextInput,
}

/// 侧栏 Agents 标题编辑弹窗：自定义输入 + Recent 页快照。
///
/// 输入框始终显示将要保存的标题；`binding` 只在标题来自 Recent 页时存在。
/// 直接编辑输入框会清除绑定并转为自定义标题。
#[derive(Debug)]
pub struct AgentTitleDialog {
    pub workspace: usize,
    pub tab: usize,
    pub pane: PaneId,
    pub kind: AgentKind,
    pub input: TextInput,
    /// 当前绑定的 Recent 页；自定义标题为 None。
    pub binding: Option<AgentPromptRef>,
    /// 当前高亮的 Recent 行下标。
    pub selected: Option<usize>,
    /// 打开时的 Recent 页快照（页标题 + 提示词名）。
    pub rows: Vec<RecentPageRow>,
}

impl AgentTitleDialog {
    /// 打开弹窗：预填当前标题，并尽量高亮已绑定的 Recent 行。
    pub fn new(
        workspace: usize,
        tab: usize,
        pane: PaneId,
        kind: AgentKind,
        input: TextInput,
        binding: Option<AgentPromptRef>,
        rows: Vec<RecentPageRow>,
    ) -> Self {
        let selected = binding.and_then(|bound| {
            rows.iter()
                .position(|row| row.item_id == bound.item_id && row.page_id == bound.page_id)
        });
        Self {
            workspace,
            tab,
            pane,
            kind,
            input,
            binding,
            selected,
            rows,
        }
    }

    /// 选中一条 Recent 行：高亮、绑定该页，并用页标题回填输入框。
    pub fn select_row(&mut self, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        self.selected = Some(index);
        self.binding = Some(AgentPromptRef {
            item_id: row.item_id,
            page_id: row.page_id,
        });
        self.input.select_all();
        self.input.insert_str(&row.page_title);
        // 空输入时 `select_all` 不产生有效选区，插入后必须显式清除锚点，
        // 否则下一次输入会替换整个页标题。
        self.input.clear_selection();
    }

    /// 文本被直接编辑：转为自定义标题，解除 Recent 绑定与高亮。
    pub fn mark_custom(&mut self) {
        self.binding = None;
        self.selected = None;
    }

    /// 清空输入：无标题、无绑定。
    pub fn clear_input(&mut self) {
        self.input.clear();
        self.mark_custom();
    }
}

/// 侧栏 Agents：选择已安装的 CLI Agent 新建标签。
///
/// 候选在打开时按 PATH 扫描结果快照，弹窗存续期间不重新扫描；目标工作区随菜单固定。
#[derive(Debug)]
pub struct NewAgentDialog {
    pub workspace: usize,
    pub agents: Vec<crate::detect::InstalledAgent>,
    /// 搜索输入；空串显示全部候选。
    pub query: TextInput,
    /// 当前高亮行（`filtered_indices` 中的下标）；空列表时为 0 且不指向任何条目。
    pub selected: usize,
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动、点选或改搜索词后清空。
    pub viewport: Option<usize>,
}

impl NewAgentDialog {
    /// 构造弹窗：默认高亮第一项。
    pub fn new(workspace: usize, agents: Vec<crate::detect::InstalledAgent>) -> Self {
        Self {
            workspace,
            agents,
            query: TextInput::new(String::new()),
            selected: 0,
            viewport: None,
        }
    }

    /// 搜索命中的候选下标：实际命令与全部启动别名（含稳定名称）参与大小写不敏感子串匹配。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        self.agents
            .iter()
            .enumerate()
            .filter(|(_, agent)| {
                query.is_empty()
                    || agent.command.to_lowercase().contains(&query)
                    || crate::detect::launch_names(agent.kind)
                        .iter()
                        .any(|name| name.to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 搜索词变更后重置高亮到过滤结果首行，并恢复窗口自动跟随。
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
    }

    /// 当前高亮的候选；空列表或无匹配返回 None。
    pub fn selected_agent(&self) -> Option<&crate::detect::InstalledAgent> {
        let index = *self.filtered_indices().get(self.selected)?;
        self.agents.get(index)
    }

    /// 按步长移动高亮（钳制，不循环）；返回是否变化。
    pub fn move_selection(&mut self, delta: isize) -> bool {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.viewport = None;
            return false;
        }
        let last = len - 1;
        let next = if delta.is_negative() {
            self.selected.min(last).saturating_sub(delta.unsigned_abs())
        } else {
            self.selected
                .min(last)
                .saturating_add(delta.unsigned_abs())
                .min(last)
        };
        let moved = next != self.selected || self.viewport.is_some();
        self.selected = next;
        self.viewport = None;
        moved
    }

    /// 选中一行（越界忽略）；返回是否变化。
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.filtered_indices().len() {
            return false;
        }
        let changed = index != self.selected || self.viewport.is_some();
        self.selected = index;
        self.viewport = None;
        changed
    }

    /// 滚轮滚动过滤列表视口（高亮不变，越界钳制）；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, start: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let current = self.viewport.unwrap_or(start).min(max_start);
        let next = (current as isize + delta).clamp(0, max_start as isize) as usize;
        if next == current && self.viewport.is_some() {
            return false;
        }
        self.viewport = Some(next);
        next != current
    }

    /// 直接设置列表视口起点（滚动条点击/拖拽）；返回是否变化。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let next = offset.min(max_start);
        if self.viewport == Some(next) {
            return false;
        }
        self.viewport = Some(next);
        true
    }
}

/// 移动 Todo 的范围模式（仅聚合组成员可见）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoveTodoMode {
    /// 只移动当前单条（自动拆出原组，原组仅剩 1 条自动解散）。
    #[default]
    SingleItem,
    /// 移动整个聚合组（保留原 `group_id` 与内部顺序）。
    EntireGroup,
}

impl MoveTodoMode {
    /// 在单条与整组模式之间切换。
    pub fn toggle(self) -> Self {
        match self {
            Self::SingleItem => Self::EntireGroup,
            Self::EntireGroup => Self::SingleItem,
        }
    }
}

/// 移动目标候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveTodoTarget {
    pub scope: crate::app::state::todo::TodoScope,
    pub label: String,
    pub closed: bool,
}

/// Todo 移动模态弹窗状态（视觉与交互对齐 `NewAgentDialog`）。
#[derive(Debug)]
pub struct MoveTodoDialog {
    /// 被右键的 Todo ID。
    pub todo_id: String,
    /// 该 Todo 当前所在作用域（候选列表自动排除）。
    pub source_scope: crate::app::state::todo::TodoScope,
    /// 当前所在作用域的短显示名（如 `Global` 或工作区名，展示在弹窗标题行）。
    pub source_label: String,
    /// 若该 Todo 属于聚合组，记录其 `group_id` 与组内条目数（`>= 2`）。
    pub group: Option<(String, usize)>,
    /// 当前移动模式（独立条目恒为 `SingleItem`）。
    pub mode: MoveTodoMode,
    /// 全部目标候选（Global + 已打开 + 历史，已排除 `source_scope`）。
    pub targets: Vec<MoveTodoTarget>,
    /// 顶部搜索输入。
    pub query: TextInput,
    /// 过滤结果中的高亮索引。
    pub selected: usize,
    /// 滚轮显式视口起点；键盘导航清空。
    pub viewport: Option<usize>,
    /// 滚动条拖拽抓取偏移。
    pub scroll_drag: Option<u16>,
    /// 双击判定记录。
    pub last_click: Option<(usize, std::time::Instant)>,
}

impl MoveTodoDialog {
    /// 构造弹窗：默认单条模式、高亮第一项。
    pub fn new(
        todo_id: String,
        source_scope: crate::app::state::todo::TodoScope,
        source_label: String,
        group: Option<(String, usize)>,
        targets: Vec<MoveTodoTarget>,
    ) -> Self {
        Self {
            todo_id,
            source_scope,
            source_label,
            group,
            mode: MoveTodoMode::SingleItem,
            targets,
            query: TextInput::new(String::new()),
            selected: 0,
            viewport: None,
            scroll_drag: None,
            last_click: None,
        }
    }

    /// 搜索命中的候选下标：按显示名与工作区路径做大小写不敏感子串匹配。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        self.targets
            .iter()
            .enumerate()
            .filter(|(_, target)| {
                query.is_empty()
                    || target.label.to_lowercase().contains(&query)
                    || target
                        .scope
                        .workspace_path()
                        .is_some_and(|path| path.to_string_lossy().to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 搜索词变更后重置高亮到过滤结果首行，并复位滚动与点击现场。
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
        self.scroll_drag = None;
        self.last_click = None;
    }

    /// 当前高亮的目标候选；空列表或无匹配返回 None。
    pub fn selected_target(&self) -> Option<&MoveTodoTarget> {
        let index = *self.filtered_indices().get(self.selected)?;
        self.targets.get(index)
    }

    /// 按步长移动高亮（钳制，不循环）；返回是否变化。
    pub fn move_selection(&mut self, delta: isize) -> bool {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.viewport = None;
            return false;
        }
        let last = len - 1;
        let next = if delta.is_negative() {
            self.selected.min(last).saturating_sub(delta.unsigned_abs())
        } else {
            self.selected
                .min(last)
                .saturating_add(delta.unsigned_abs())
                .min(last)
        };
        let moved = next != self.selected || self.viewport.is_some();
        self.selected = next;
        self.viewport = None;
        moved
    }

    /// 选中一行（越界忽略）；保留鼠标滚动视口以免双击跳行，返回是否变化。
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.filtered_indices().len() {
            return false;
        }
        let changed = index != self.selected;
        self.selected = index;
        changed
    }

    /// 滚轮滚动过滤列表视口（高亮不变，越界钳制）；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, start: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let current = self.viewport.unwrap_or(start).min(max_start);
        let next = (current as isize + delta).clamp(0, max_start as isize) as usize;
        if next == current && self.viewport.is_some() {
            return false;
        }
        self.viewport = Some(next);
        next != current
    }

    /// 直接设置列表视口起点（滚动条点击/拖拽）；返回是否变化。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let next = offset.min(max_start);
        if self.viewport == Some(next) {
            return false;
        }
        self.viewport = Some(next);
        true
    }
}

/// 关闭/删除确认浮层：目标、确认短语单行输入与待删工作区列表滚动状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmClose {
    pub target: OverlayTarget,
    pub input: TextInput,
    /// 待删除工作区列表的顶部滚动偏移（行）。
    pub scroll: usize,
    /// 待删除工作区列表滚动条拖拽锚点（按下时的 thumb 抓取偏移）。
    pub scroll_drag: Option<u16>,
}

impl ConfirmClose {
    /// 构造带空输入框与初始滚动位置的确认浮层。
    pub fn new(target: OverlayTarget) -> Self {
        Self {
            target,
            input: TextInput::new(String::new()),
            scroll: 0,
            scroll_drag: None,
        }
    }

    /// 输入文本是否匹配 `confirm delete`（忽略首尾空格与 ASCII 大小写）。
    pub fn is_confirmed(&self) -> bool {
        self.input
            .text()
            .trim()
            .eq_ignore_ascii_case(CONFIRM_DELETE_PHRASE)
    }
}

/// 新建工作区浮层：单行路径输入。
#[derive(Debug)]
pub struct NewWorkspace {
    pub input: TextInput,
}

#[cfg(test)]
mod tests;

//! 窗格与标签页模型：BSP 布局树与窗格载荷映射。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub use ratatui::layout::Direction;

use crate::app::prompt::PromptPageId;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::terminal::Terminal;
use crate::tiling::{PaneId, TileLayout};

use super::lx::Lx;

/// 新建窗格的初始网格尺寸；首帧后由真实几何覆盖。
pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_ROWS: u16 = 24;

/// 标签页：布局树与窗格载荷一一对应；未重命名时按位置显示自动标题。
#[derive(Debug)]
pub struct Tab {
    pub name: Option<String>,
    pub layout: TileLayout,
    panes: BTreeMap<PaneId, Pane>,
}

/// 窗格种类：终端运行 PTY，placeholder 为空占位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneKind {
    Terminal,
    Placeholder,
}

/// 新建 Agent 标签的待写入命令：PTY 就绪前挂在窗格上，由事件循环到点写入 shell。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAgentLaunch {
    /// 写入 shell 的命令行（不含回车）。
    pub command: String,
    /// 计划写入时刻；给 shell 留出启动与首屏提示时间。
    pub at: Instant,
}

/// 窗格主内容视图：工作区窗格恒为终端；`Lx` 仅用于独立单窗口模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneView {
    /// lx 对话页（独立窗口）。
    Lx,
    /// 终端网格。
    Terminal,
}

/// 侧栏 Agents 标题绑定的提示词页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentPromptRef {
    pub item_id: i64,
    pub page_id: PromptPageId,
}

/// 侧栏 Agents 第二行标题：只来自 Recent 页绑定或自定义输入。
///
/// 绑定到已保存 Prompt 页时，右侧编辑区更新标题后经 300ms 防抖自动同步，
/// 切页、保存、`/title` 回填或树重载时立即刷新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTitleOverride {
    pub text: String,
    /// `Some` 表示来自 Recent 页，可被 `Open prompt` 精确打开；自定义输入为 None。
    pub prompt: Option<AgentPromptRef>,
}

impl AgentTitleOverride {
    /// 自定义标题（无 Recent 绑定）。
    pub fn custom(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            prompt: None,
        }
    }
}

/// 绑定到侧栏 Agent 条目的会话信息（随工作区布局落库）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionBinding {
    /// 对应 Agent 的原生会话标识（如 `ses_...` / UUID / `sess-...`）。
    pub session_id: String,
    /// 会话标题快照：无自定义标题/Prompt 绑定时作为侧栏第二行展示文本。
    pub title: Option<String>,
    /// 是否由用户通过 `Bind session` 手动指定（避免低置信度启发式立刻覆盖；
    /// 检测到明确切会话事件时仍会自动更新）。
    pub manual: bool,
}

/// 绑定到侧栏终端 Agent 的 Git Worktree 记录（随工作区布局落库）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorktreeBinding {
    /// 规范化后的 worktree 目录绝对路径。
    pub path: PathBuf,
    /// 展示用分支短名（不含 `refs/heads/`；游离 HEAD 为 None）。
    pub branch: Option<String>,
    /// true 表示用户手动绑定（自动探测不会覆盖手动绑定，除非目录/worktree 已失效）。
    pub manual: bool,
}

impl AgentWorktreeBinding {
    /// 侧栏第 3 行显示名称：优先去 `worktree/` 前缀的短分支名，游离 HEAD 回退目录末段名。
    pub fn display_name(&self) -> String {
        if let Some(branch) = self.branch.as_deref().filter(|b| !b.trim().is_empty()) {
            let trimmed = branch.trim();
            return trimmed
                .strip_prefix("worktree/")
                .unwrap_or(trimmed)
                .to_string();
        }
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// 侧栏 `Agents` 分区的条目数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarAgentEntry {
    pub tab_index: usize,
    /// 窗格在该标签页 `layout.pane_ids()` 树序中的位置（0 基；显示时 +1，`[T1 P1]` 的 P）。
    pub pane_index: usize,
    pub pane_id: PaneId,
    pub kind: AgentKind,
    pub state: AgentState,
    /// 终端 CLI Agent 是否处于"已退出但带标题/Prompt/会话绑定保留"的状态。
    pub exited: bool,
    /// 是否已绑定可供点击重开或手动解绑的 `session_id`。
    pub has_session: bool,
    /// 是否已绑定可供侧栏第 3 行展示的 git worktree。
    pub has_worktree: bool,
}

/// 窗格远程 SSH 连接阶段（纯运行时内存，不写入工作区布局持久化）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneRemoteStatus {
    /// 后台正在握手/认证，此时原本地终端保持完整可用。
    Connecting { connect_id: u64 },
    /// 已切换至远端 SSH 控制台。
    Connected,
    /// 远程工作区窗格的断开/失败终态：停留在远程壳中等待重连，绝不回落本机 shell。
    Disconnected { reason: Option<String> },
}

/// 窗格当前关联的远程连接元信息（纯运行时内存，重启恢复本地终端）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRemoteState {
    pub host_id: String,
    /// 展示目标：`user@ip`（默认 22 端口）或 `user@ip:port`。
    pub display_target: String,
    pub status: PaneRemoteStatus,
    /// 远端交互 shell 经 `OSC 7` / `OSC 9;9` 实时上报的当前工作目录（统一 `/` 分隔）。
    pub remote_cwd: Option<String>,
}

/// 窗格载荷：种类、终端仿真状态与退出标记。
#[derive(Debug)]
pub struct Pane {
    pub kind: PaneKind,
    pub view: PaneView,
    pub terminal: Terminal,
    /// lx 视图的交互状态（选中入口与输入缓冲）。
    pub lx: Lx,
    pub exited: bool,
    /// 窗格 shell 进程 cwd 的显示标签；标题无 OSC 时回退展示。
    pub cwd_label: Option<String>,
    /// 窗格 shell 进程最近一次轮询到的 cwd；新建工作区取焦点窗格路径用。
    pub cwd: Option<PathBuf>,
    /// 窗格前台进程探测到的 Agent 快照；None 表示纯 Shell 或未识别程序。
    pub agent: Option<PaneAgentSnapshot>,
    /// 侧栏 Agents 中终端 Agent 的临时显示标题（仅内存；Agent 种类变化、
    /// 退出或窗格关闭时清除）。
    pub terminal_agent_title: Option<(AgentKind, AgentTitleOverride)>,
    /// 新建 Agent 标签待写入的启动命令；PTY 就绪后由事件循环清空。
    pub pending_launch: Option<PendingAgentLaunch>,
    /// 终端 CLI Agent 的实际启动命令（`New agent` 写入或从 `launch_names(kind)[0]` 推导），
    /// 供持久化并在重启后于对应 Tab/Pane 重新执行拉起。
    pub terminal_agent_command: Option<String>,
    /// 启动恢复期间的终端 Agent 保护期截止时刻与预期种类：
    /// shell 刚启动尚未切换前台进程前，轮询不清除已恢复的 `agent` 快照与标题。
    pub restoring_agent: Option<(AgentKind, Instant)>,
    /// 终端 CLI Agent 已退出，但因设置了自定义标题、绑定了 Prompt 页或绑定了会话而在侧栏保留条目；
    /// 仅当用户手动关闭条目/窗格/标签，或清除标题与绑定时才移除。
    pub terminal_agent_exited: bool,
    /// 终端 CLI Agent（含独立 `lx`）当前绑定的会话；与 Agent 种类成对存放，跨种类切换时自动失效。
    pub terminal_agent_session: Option<(AgentKind, AgentSessionBinding)>,
    /// 终端 CLI Agent 关联的 git worktree 记录；与 Agent 种类成对存放，持久化到 `workspace_agent`。
    pub terminal_agent_worktree: Option<(AgentKind, AgentWorktreeBinding)>,
    /// 最近一次探测到的前台 Agent 进程工作目录（纯内存、不落库）。
    pub terminal_agent_cwd: Option<PathBuf>,
    /// 最近一次从 CLI 会话元数据探测到的会话目录（纯内存、不落库；优先级低于前台 `terminal_agent_cwd`）。
    pub terminal_session_cwd: Option<PathBuf>,
    /// 最近一次探测到的前台 Agent 进程 PID（纯内存、不落库；供 `claude` PID 映射与换进程检测）。
    pub terminal_agent_pid: Option<u32>,
    /// 窗格当前前台是否回到空闲交互 shell（纯内存、不落库；非 shell 如 vim/ssh 时点击重开需新建 PTY）。
    pub terminal_in_shell: bool,
    /// 窗格当前关联的远程 SSH 连接态（纯运行时内存，重启后不自动重连）。
    pub remote: Option<PaneRemoteState>,
}

impl Tab {
    /// 是否有窗格的 lx 页挂着 `ask` 面板（标签页 `?` 标记用）。
    pub fn has_pending_ask(&self) -> bool {
        self.panes.values().any(|pane| pane.lx.has_pending_ask())
    }

    fn with_layout(name: Option<String>, layout: TileLayout) -> Self {
        let panes = layout
            .pane_ids()
            .into_iter()
            .map(|id| (id, Pane::new()))
            .collect();
        Self {
            name,
            layout,
            panes,
        }
    }

    /// 从持久化恢复的布局树与窗格映射构造标签页。
    pub(crate) fn from_restored_parts(
        name: Option<String>,
        layout: TileLayout,
        panes: BTreeMap<PaneId, Pane>,
    ) -> Self {
        Self {
            name,
            layout,
            panes,
        }
    }

    /// 单窗格终端标签；初始未重命名，按位置显示自动标题。
    pub(crate) fn single_terminal() -> Self {
        Self::with_layout(None, TileLayout::new())
    }

    /// 根窗格：树序第一个窗格，工作区身份跟随它。
    pub fn root_pane(&self) -> Option<PaneId> {
        self.layout.pane_ids().into_iter().next()
    }

    /// 在指定窗格处按方向分割：新窗格继承源窗格的 `@` 候选快照并获得焦点；
    /// 源窗格不存在返回 None。
    pub fn split_pane(&mut self, source: PaneId, direction: Direction) -> Option<PaneId> {
        let startup = self.pane(source)?.lx.startup;
        if !self.layout.focus_pane(source) {
            return None;
        }
        let id = self.layout.split_focused(direction, 0.5);
        let mut pane = Pane::new();
        pane.lx.startup = startup;
        if let Some(source_pane) = self.pane(source) {
            pane.copy_mention_inventory_from(source_pane);
        }
        self.panes.insert(id, pane);
        Some(id)
    }

    /// 移除窗格：布局删叶提兄弟并同步移除载荷；仅剩一个窗格或窗格不存在返回 false。
    pub fn remove_pane(&mut self, id: PaneId) -> bool {
        if self.panes.len() <= 1 || !self.layout.remove_pane(id) {
            return false;
        }
        self.panes.remove(&id);
        true
    }

    /// 按标识取窗格。
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.get(&id)
    }

    pub(crate) fn panes_iter(&self) -> impl Iterator<Item = &Pane> {
        self.panes.values()
    }

    /// 按标识取窗格（可变）。
    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.get_mut(&id)
    }
}

impl Pane {
    pub(crate) fn new() -> Self {
        Self {
            kind: PaneKind::Terminal,
            view: PaneView::Terminal,
            terminal: Terminal::new(DEFAULT_COLS, DEFAULT_ROWS),
            lx: Lx::new(),
            exited: false,
            cwd_label: None,
            cwd: None,
            agent: None,
            terminal_agent_title: None,
            pending_launch: None,
            terminal_agent_command: None,
            restoring_agent: None,
            terminal_agent_exited: false,
            terminal_agent_session: None,
            terminal_agent_worktree: None,
            terminal_agent_cwd: None,
            terminal_session_cwd: None,
            terminal_agent_pid: None,
            terminal_in_shell: true,
            remote: None,
        }
    }

    /// 窗格是否已切换进入远端 SSH 控制台。
    pub fn is_remote_connected(&self) -> bool {
        matches!(
            self.remote.as_ref().map(|r| &r.status),
            Some(PaneRemoteStatus::Connected)
        )
    }

    /// 窗格是否正在后台发起远端 SSH 连接。
    pub fn is_remote_connecting(&self) -> bool {
        matches!(
            self.remote.as_ref().map(|r| &r.status),
            Some(PaneRemoteStatus::Connecting { .. })
        )
    }

    /// 窗格是否处于远程断开/失败终态。
    pub fn is_remote_disconnected(&self) -> bool {
        matches!(
            self.remote.as_ref().map(|r| &r.status),
            Some(PaneRemoteStatus::Disconnected { .. })
        )
    }

    /// 窗格是否持有任意远程连接态（Connecting / Connected / Disconnected）。
    pub fn has_remote_state(&self) -> bool {
        self.remote.is_some()
    }

    /// 窗格处于远程连接态时的展示目标（`user@ip` 或 `user@ip:port`）。
    pub fn remote_display_target(&self) -> Option<&str> {
        self.remote
            .as_ref()
            .filter(|r| r.status == PaneRemoteStatus::Connected)
            .map(|r| r.display_target.as_str())
    }

    /// 窗格处于远程连接态且已收到 shell 上报时的远端当前工作目录（统一 `/` 分隔）。
    pub fn remote_cwd(&self) -> Option<&str> {
        self.remote
            .as_ref()
            .filter(|r| r.status == PaneRemoteStatus::Connected)
            .and_then(|r| r.remote_cwd.as_deref())
    }

    /// 窗格在任意远程阶段下用于顶边框渲染的目标文本。
    pub fn remote_header_target(&self) -> Option<&str> {
        self.remote.as_ref().map(|r| r.display_target.as_str())
    }

    /// 构造右侧容器全局 `Web` 面板专用的纯内存 `Lx` 占位窗格（不启动 PTY）。
    pub fn right_web() -> Self {
        let mut pane = Self::new();
        pane.kind = PaneKind::Placeholder;
        pane.view = PaneView::Lx;
        pane.terminal = Terminal::new(1, 1);
        pane.lx = Lx::web_only();
        pane
    }

    /// 窗格是否仍持有任何用于保留侧栏条目的终端 Agent 元数据（标题、绑定会话或绑定 worktree）。
    ///
    /// `kind` 为 `Some` 时仅匹配对应种类；为 `None` 时匹配任意种类。
    pub fn has_retained_agent_metadata(&self, kind: Option<AgentKind>) -> bool {
        let matches = |current: AgentKind| kind.is_none_or(|expected| current == expected);
        self.terminal_agent_title
            .as_ref()
            .is_some_and(|(current, _)| matches(*current))
            || self
                .terminal_agent_session
                .as_ref()
                .is_some_and(|(current, _)| matches(*current))
            || self
                .terminal_agent_worktree
                .as_ref()
                .is_some_and(|(current, _)| matches(*current))
    }

    /// 侧栏 Agents 应展示的终端 CLI Agent（运行态取实时快照，退出保留态返回 `Idle` 以显示空心灰点 `○`）。
    pub fn retained_terminal_agent(&self) -> Option<(AgentKind, crate::detect::AgentState)> {
        if let Some(snapshot) = self.agent.as_ref() {
            return Some((snapshot.kind, snapshot.state));
        }
        if self.terminal_agent_exited {
            if let Some((kind, _)) = self.terminal_agent_title.as_ref() {
                return Some((*kind, crate::detect::AgentState::Idle));
            }
            if let Some((kind, _)) = self.terminal_agent_session.as_ref() {
                return Some((*kind, crate::detect::AgentState::Idle));
            }
            if let Some((kind, _)) = self.terminal_agent_worktree.as_ref() {
                return Some((*kind, crate::detect::AgentState::Idle));
            }
        }
        None
    }

    /// 指定 Agent 的绑定会话；种类不匹配或未绑定返回 None。
    pub fn bound_session(&self, kind: AgentKind) -> Option<&AgentSessionBinding> {
        self.terminal_agent_session
            .as_ref()
            .filter(|(current, _)| *current == kind)
            .map(|(_, binding)| binding)
    }

    /// 指定 Agent 当前绑定的 `session_id`。
    pub fn bound_session_id(&self, kind: AgentKind) -> Option<&str> {
        self.bound_session(kind)
            .map(|binding| binding.session_id.as_str())
    }

    /// 是否为承载 `lx` 会话的窗格（内置 `PaneView::Lx` 或在终端 PTY 中运行的 `lx-native` / `lx`）。
    pub fn is_lx_host(&self) -> bool {
        self.view == PaneView::Lx
            || self.bound_session_id(AgentKind::Lx).is_some()
            || self.agent.as_ref().is_some_and(|a| a.kind == AgentKind::Lx)
    }

    /// 该窗格当前关联的 `lx` `session_id`（内置窗格取 `lx.chat.session_id`，
    /// 终端托管的 `lx` 取 OSC 777 绑定的 `bound_session_id(AgentKind::Lx)`）。
    pub fn effective_lx_session_id(&self) -> Option<&str> {
        if self.view == PaneView::Lx {
            self.lx.chat.session_id.as_deref()
        } else {
            self.bound_session_id(AgentKind::Lx)
        }
    }

    /// 指定 Agent 当前绑定会话的标题快照（用于侧栏第二行回退展示）。
    pub fn bound_session_title(&self, kind: AgentKind) -> Option<&str> {
        self.bound_session(kind)
            .and_then(|binding| binding.title.as_deref())
            .map(str::trim)
            .filter(|title| !title.is_empty())
    }

    /// 写入或清除指定 Agent 的会话绑定；当清除或切换绑定时清理空值。
    pub fn set_agent_session(&mut self, kind: AgentKind, binding: Option<AgentSessionBinding>) {
        let binding = binding.and_then(|item| {
            let session_id = item.session_id.trim();
            (!session_id.is_empty()).then(|| AgentSessionBinding {
                session_id: session_id.to_string(),
                title: item
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                manual: item.manual,
            })
        });
        if binding.is_some() && !self.accepts_agent_title(kind) {
            return;
        }
        self.terminal_agent_session = binding.map(|item| (kind, item));
    }

    /// 指定 Agent 的绑定 worktree；种类不匹配或未绑定返回 None。
    pub fn bound_worktree(&self, kind: AgentKind) -> Option<&AgentWorktreeBinding> {
        self.terminal_agent_worktree
            .as_ref()
            .filter(|(current, _)| *current == kind)
            .map(|(_, binding)| binding)
    }

    /// 侧栏 Agents 条目的第 3 行 worktree 显示名。
    pub fn agent_display_worktree(&self, kind: AgentKind) -> Option<String> {
        self.bound_worktree(kind)
            .map(AgentWorktreeBinding::display_name)
    }

    /// 写入或清除指定 Agent 的 git worktree 绑定。
    pub fn set_agent_worktree(&mut self, kind: AgentKind, binding: Option<AgentWorktreeBinding>) {
        if binding.is_some() && !self.accepts_agent_title(kind) {
            return;
        }
        self.terminal_agent_worktree = binding.map(|item| (kind, item));
    }

    /// 指定 Agent 的侧栏标题覆盖；种类不匹配或未设置返回 None。
    pub fn agent_title_override(&self, kind: AgentKind) -> Option<&AgentTitleOverride> {
        self.terminal_agent_title
            .as_ref()
            .filter(|(current, _)| *current == kind)
            .map(|(_, title)| title)
    }

    /// 侧栏 Agents 条目的第二行标题；不再回退会话标题或终端 OSC 标题。
    pub fn agent_display_title(&self, kind: AgentKind) -> Option<&str> {
        self.agent_title_override(kind)
            .map(|title| title.text.as_str())
            .filter(|title| !title.is_empty())
    }

    /// 该窗格当前是否仍接受指定 Agent 的标题/会话写入：必须与当前快照种类一致（含已退出保留态）。
    pub fn accepts_agent_title(&self, kind: AgentKind) -> bool {
        self.agent
            .as_ref()
            .is_some_and(|snapshot| snapshot.kind == kind)
            || (self.terminal_agent_exited && self.has_retained_agent_metadata(Some(kind)))
    }

    /// 写入/清除侧栏标题覆盖。
    ///
    /// 写入要求目标 Agent 仍可接受标题；清除无条件生效，避免条目消失后
    /// 旧覆盖残留在 `Pane` 上并漂移到下一个会话。
    pub fn set_agent_title_override(&mut self, kind: AgentKind, title: Option<AgentTitleOverride>) {
        let title = title.and_then(|override_title| {
            let text = override_title.text.trim();
            (!text.is_empty()).then(|| AgentTitleOverride {
                text: text.to_string(),
                prompt: override_title.prompt,
            })
        });
        if title.is_some() && !self.accepts_agent_title(kind) {
            return;
        }
        self.terminal_agent_title = title.map(|title| (kind, title));
    }

    /// 复制源窗格已加载的 `@` 候选快照（引用文件夹 / skills / MCP server / subagent 角色），
    /// 用于新窗格与新标签页免等待事件层回填即可展示完整候选。
    pub fn copy_mention_inventory_from(&mut self, source: &Pane) {
        self.lx
            .set_referenced_folders(source.lx.referenced_folders().to_vec());
        self.lx
            .set_mention_skills(source.lx.mention_skills().to_vec());
        self.lx
            .set_mention_mcp_servers(source.lx.mention_mcp_servers().to_vec());
        self.lx
            .set_mention_subagent_roles(source.lx.mention_subagent_roles().to_vec());
        self.lx
            .set_mention_external_catalog(source.lx.mention_external_catalog());
        self.lx
            .set_mention_remote_hosts(source.lx.mention_remote_hosts());
    }
}

#[cfg(test)]
mod tests;

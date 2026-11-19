//! 窗格与标签页模型：BSP 布局树与窗格载荷映射。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub use ratatui::layout::Direction;

use crate::app::prompt::PromptPageId;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::terminal::Terminal;
use crate::tiling::{PaneId, TileLayout};

use super::lx::{AiWebSite, Lx, LxEntry};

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

/// 窗格主内容视图：lx 欢迎页与终端网格互斥。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneView {
    /// lx 欢迎页（默认视图）。
    Lx,
    /// 终端网格。
    Terminal,
}

/// 侧栏 `Agents` 分区条目的身份类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarAgentKind {
    /// 窗格内置 lx 会话（携带当前入口模式与 AI Web 站点）。
    Lx {
        entry: LxEntry,
        ai_web_site: AiWebSite,
    },
    /// 窗格终端前台进程探测到的外部 CLI Agent。
    Terminal(AgentKind),
}

impl SidebarAgentKind {
    /// 该条目对应的窗格主内容视图（供行首 `❯` 标记比对与左键点击跳转使用）。
    pub const fn target_view(self) -> PaneView {
        match self {
            Self::Lx { .. } => PaneView::Lx,
            Self::Terminal(_) => PaneView::Terminal,
        }
    }
}

/// 侧栏 Agents 标题绑定的提示词页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentPromptRef {
    pub item_id: i64,
    pub page_id: PromptPageId,
}

/// 侧栏 Agents 第二行标题：只来自 Recent 页选择或自定义输入。
///
/// `text` 是选中时的显示快照；绑定页后续改名不自动跟随。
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

/// 侧栏 `Agents` 分区的条目数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarAgentEntry {
    pub tab_index: usize,
    /// 窗格在该标签页 `layout.pane_ids()` 树序中的位置（0 基；显示时 +1，`[T1 P1]` 的 P）。
    pub pane_index: usize,
    pub pane_id: PaneId,
    pub kind: SidebarAgentKind,
    pub state: AgentState,
    /// 终端 CLI Agent 是否处于“已退出但带标题/Prompt 绑定保留”的状态。
    pub exited: bool,
}

/// 窗格载荷：种类、主内容视图、终端仿真状态与退出标记。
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
    /// 终端 CLI Agent 已退出，但因设置了自定义标题或绑定了 Prompt 页而在侧栏保留条目；
    /// 仅当用户手动关闭条目/窗格/标签，或清除标题与绑定时才移除。
    pub terminal_agent_exited: bool,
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

    /// 在指定窗格处按方向分割：新窗格继承源窗格视图与 `@` 候选快照并获得焦点；
    /// 源窗格不存在返回 None。
    pub fn split_pane(&mut self, source: PaneId, direction: Direction) -> Option<PaneId> {
        let (view, startup) = {
            let pane = self.pane(source)?;
            (pane.view, pane.lx.startup)
        };
        if !self.layout.focus_pane(source) {
            return None;
        }
        let id = self.layout.split_focused(direction, 0.5);
        let mut pane = Pane::new();
        pane.view = view;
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

    /// 按标识取窗格（可变）。
    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.get_mut(&id)
    }
}

impl Pane {
    pub(crate) fn new() -> Self {
        Self {
            kind: PaneKind::Terminal,
            view: PaneView::Lx,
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
        }
    }

    /// 侧栏 Agents 应展示的终端 CLI Agent（运行态取实时快照，退出保留态返回 `Idle` 以显示空心灰点 `○`）。
    pub fn retained_terminal_agent(&self) -> Option<(AgentKind, crate::detect::AgentState)> {
        if let Some(snapshot) = self.agent.as_ref() {
            return Some((snapshot.kind, snapshot.state));
        }
        if self.terminal_agent_exited
            && let Some((kind, _)) = self.terminal_agent_title.as_ref()
        {
            return Some((*kind, crate::detect::AgentState::Idle));
        }
        None
    }

    /// 指定 Agent 的侧栏标题覆盖；种类不匹配或未设置返回 None。
    pub fn agent_title_override(&self, kind: SidebarAgentKind) -> Option<&AgentTitleOverride> {
        match kind {
            SidebarAgentKind::Lx { .. } => self.lx.chat.agent_title_override.as_ref(),
            SidebarAgentKind::Terminal(agent) => self
                .terminal_agent_title
                .as_ref()
                .filter(|(kind, _)| *kind == agent)
                .map(|(_, title)| title),
        }
    }

    /// 侧栏 Agents 条目的第二行标题；不再回退会话标题或终端 OSC 标题。
    pub fn agent_display_title(&self, kind: SidebarAgentKind) -> Option<&str> {
        self.agent_title_override(kind)
            .map(|title| title.text.as_str())
            .filter(|title| !title.is_empty())
    }

    /// 该窗格当前是否仍接受指定 Agent 的标题写入。
    ///
    /// lx 以会话视图存活为准；终端 Agent 必须与当前快照种类一致。
    pub fn accepts_agent_title(&self, kind: SidebarAgentKind) -> bool {
        match kind {
            SidebarAgentKind::Lx { .. } => self.lx.has_active_session(),
            SidebarAgentKind::Terminal(agent) => {
                self.agent
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.kind == agent)
                    || (self.terminal_agent_exited
                        && self
                            .terminal_agent_title
                            .as_ref()
                            .is_some_and(|(kind, _)| *kind == agent))
            }
        }
    }

    /// 写入/清除侧栏标题覆盖。
    ///
    /// 写入要求目标 Agent 仍可接受标题；清除无条件生效，避免条目消失后
    /// 旧覆盖残留在 `LxChat` / `Pane` 上并漂移到下一个会话。
    pub fn set_agent_title_override(
        &mut self,
        kind: SidebarAgentKind,
        title: Option<AgentTitleOverride>,
    ) {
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
        match kind {
            SidebarAgentKind::Lx { .. } => {
                self.lx.chat.agent_title_override = title;
            }
            SidebarAgentKind::Terminal(agent) => {
                self.terminal_agent_title = title.map(|title| (agent, title));
            }
        }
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
    }
}

#[cfg(test)]
mod tests;

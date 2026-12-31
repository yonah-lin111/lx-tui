//! 紧凑布局的派生数据：进入前的折叠快照与全屏面板。

use super::{AppState, PaneId, SidebarAgentEntry};

/// 进入紧凑布局前的桌面折叠状态；`Some` 表示当前处于紧凑布局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactRestore {
    pub sidebar_collapsed: bool,
    pub prompt_collapsed: bool,
    pub panes_collapsed: bool,
}

/// 紧凑布局下由焦点推导出的全屏面板。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactPanel {
    /// 左侧栏：工作区与 Agents。
    Left,
    /// 右侧栏：Prompt 或 Todo（具体页由 `right_tab` 决定）。
    Right,
}

/// 侧栏工作区条目的右侧聚合状态（优先级：`Blocked > Working`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceAgentBadge {
    /// 至少有一个存活 Agent 处于 `Blocked`（等待用户确认/回答）。
    Blocked,
    /// 无 `Blocked`，但至少有一个存活 Agent 处于 `Working`（运行/流式处理中）。
    Working,
}

impl AppState {
    /// 紧凑模式下当前应全屏显示的侧栏；None 表示显示 Chat。
    ///
    /// 焦点是唯一真源：焦点在侧栏就是全屏左栏，焦点在 Prompt/Docs/Todo/Web 就是全屏右栏，
    /// 回到主区即回到 Chat。
    pub fn compact_panel(&self) -> Option<CompactPanel> {
        match self.focused {
            super::FocusedContainer::Sidebar => Some(CompactPanel::Left),
            super::FocusedContainer::Prompt
            | super::FocusedContainer::Docs
            | super::FocusedContainer::Todo
            | super::FocusedContainer::Web
            | super::FocusedContainer::Files => Some(CompactPanel::Right),
            super::FocusedContainer::Panes => None,
        }
    }

    /// 指定标识是否为全局右侧 `Web` 面板（独立 `lx` 窗口模式下恒为 false）。
    pub fn is_right_web_pane(&self, id: PaneId) -> bool {
        !self.standalone_lx && id == self.right_web_id
    }

    /// 右侧 `Web` 面板当前是否处于可见状态（桌面未折叠或紧凑正展示右栏）。
    pub fn is_right_web_visible(&self) -> bool {
        !self.standalone_lx
            && self.right_tab == super::RightTab::Web
            && if self.compact_restore.is_some() {
                self.compact_panel() == Some(CompactPanel::Right)
            } else {
                !self.prompt_collapsed
            }
    }

    /// 当前接收 `Lx` 输入/粘贴/选区复制的目标窗格标识。
    pub fn active_lx_pane_id(&self) -> Option<PaneId> {
        if !self.standalone_lx && self.web_focused() && self.right_tab == super::RightTab::Web {
            return Some(self.right_web_id);
        }
        let id = self.active_tab().layout.focus();
        self.pane_anywhere(id)
            .filter(|pane| pane.view == super::PaneView::Lx)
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
    pub fn web_reference_root_for_pane(&self, id: PaneId) -> Option<std::path::PathBuf> {
        if self.is_right_web_pane(id) {
            return self
                .active_terminal_cwd()
                .or_else(|| self.active_workspace().cwd.clone());
        }
        self.pane_anywhere(id)
            .and_then(|pane| pane.cwd.clone())
            .or_else(|| self.workspace_cwd_for_pane(id))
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
    pub fn has_streaming_lx(&self) -> bool {
        self.all_lx_pane_ids().into_iter().any(|pane| {
            self.pane_anywhere(pane).is_some_and(|target| {
                target.view == super::PaneView::Lx
                    && (target.lx.chat.status.streaming
                        || target.lx.chat.has_running_shell()
                        || target.lx.compact.is_running()
                        || target.lx.web_report.is_some()
                        || target.lx.recap.pending.is_some()
                        || target.lx.any_detail_compacting()
                        || target.lx.agents.runs.iter().any(|run| run.is_running())
                        || target.lx.external_agents.running_count() > 0
                        || target.lx.hooks.has_visible_live_runs()
                        || (target.lx.is_btw_tab()
                            && target
                                .lx
                                .btw
                                .active_thread()
                                .is_some_and(|thread| thread.is_loading() || !thread.loaded))
                        || matches!(
                            target.lx.slash.as_ref(),
                            Some(super::SlashPanel::History(panel))
                                if panel.entries.iter().any(|entry| {
                                    entry.live_status
                                        == Some(crate::daemon::SessionRunStatus::Running)
                                })
                        ))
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
    pub fn active_terminal_cwd(&self) -> Option<std::path::PathBuf> {
        self.active_pane()
            .filter(|pane| pane.kind == super::PaneKind::Terminal)
            .and_then(|pane| pane.cwd.clone())
    }

    /// 计算单个工作区的最高优先级 Agent 状态（纯内存只读扫描）。
    ///
    /// 远程工作区不计入；同时覆盖内置 `PaneView::Lx`（`lx.agent_state()`）与
    /// 终端存活 Agent（`pane.agent.is_some()` + `pane.retained_terminal_agent()`）。
    /// 遇到 `Blocked` 立即短路返回。
    pub fn workspace_agent_badge(&self, workspace_index: usize) -> Option<WorkspaceAgentBadge> {
        let workspace = self.workspaces.get(workspace_index)?;
        if workspace.is_remote() {
            return None;
        }
        let mut working = false;
        for tab in &workspace.tabs {
            for pane in tab.panes_iter() {
                let state = match pane.view {
                    super::PaneView::Lx => Some(pane.lx.agent_state()),
                    _ => pane.agent.as_ref().map(|snapshot| snapshot.state),
                };
                match state {
                    Some(crate::detect::AgentState::Blocked) => {
                        return Some(WorkspaceAgentBadge::Blocked);
                    }
                    Some(crate::detect::AgentState::Working) => {
                        working = true;
                    }
                    _ => {}
                }
            }
        }
        working.then_some(WorkspaceAgentBadge::Working)
    }

    /// 指定工作区是否存在待处理的求助/阻塞状态（纯内存只读扫描，用于侧栏 `?` 标记）。
    ///
    /// 远程工作区不计入；内置 `lx` 窗格走 `lx.agent_state()`，终端窗格仅认活着的 `Blocked` Agent。
    pub fn workspace_waiting_attention(&self, workspace_index: usize) -> bool {
        self.workspace_agent_badge(workspace_index) == Some(WorkspaceAgentBadge::Blocked)
    }

    /// 侧栏 Active 工作区列表当前是否实际可见（排除折叠、History 视图与紧凑布局非左栏）。
    pub fn is_workspace_list_visible(&self) -> bool {
        if self.sidebar_collapsed
            || self.workspace_history.mode != super::WorkspaceMode::Active
        {
            return false;
        }
        self.compact_restore.is_none() || self.compact_panel() == Some(CompactPanel::Left)
    }

    /// 任意非远程工作区是否存在处于 `Working` 状态的徽标（零分配短路扫描）。
    pub fn has_working_workspace_badge(&self) -> bool {
        (0..self.workspaces.len())
            .any(|idx| self.workspace_agent_badge(idx) == Some(WorkspaceAgentBadge::Working))
    }

    /// 任意工作区中是否存在运行中或阻塞等待的 Agent（用于紧凑顶栏 `[ws*]` 指示；零分配短路扫描）。
    pub fn has_active_workspace_agent(&self) -> bool {
        self.workspaces
            .iter()
            .filter(|workspace| !workspace.is_remote())
            .any(|workspace| {
                workspace.tabs.iter().any(|tab| {
                    tab.panes_iter().any(|pane| {
                        pane.retained_terminal_agent().is_some_and(|(_, state)| {
                            matches!(
                                state,
                                crate::detect::AgentState::Working
                                    | crate::detect::AgentState::Blocked
                            )
                        })
                    })
                })
            })
    }

    /// 指定工作区的 Agent 条目（按标签与窗格树序；每个窗格至多一个终端 Agent）。
    pub fn agent_entries_for_workspace(&self, workspace_index: usize) -> Vec<SidebarAgentEntry> {
        let Some(workspace) = self.workspaces.get(workspace_index) else {
            return Vec::new();
        };
        if workspace.is_remote() {
            return Vec::new();
        }
        let mut entries = Vec::new();
        for (tab_index, tab) in workspace.tabs.iter().enumerate() {
            for (pane_index, pane_id) in tab.layout.pane_ids().into_iter().enumerate() {
                let Some(pane) = tab.pane(pane_id) else {
                    continue;
                };
                if let Some((kind, agent_state)) = pane.retained_terminal_agent() {
                    entries.push(SidebarAgentEntry {
                        tab_index,
                        pane_index,
                        pane_id,
                        kind,
                        state: agent_state,
                        exited: pane.agent.is_none() && pane.terminal_agent_exited,
                        has_session: pane.bound_session(kind).is_some(),
                        has_worktree: pane.bound_worktree(kind).is_some(),
                    });
                }
            }
        }
        entries
    }
}

#[cfg(test)]
mod tests;

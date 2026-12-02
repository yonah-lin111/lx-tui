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

impl AppState {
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
    pub fn active_terminal_cwd(&self) -> Option<std::path::PathBuf> {
        self.active_pane()
            .filter(|pane| pane.kind == super::PaneKind::Terminal)
            .and_then(|pane| pane.cwd.clone())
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

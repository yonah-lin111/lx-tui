//! 紧凑布局的派生数据与工作区侧栏 Agent 状态聚合。

use std::path::Path;

use crate::detect::AgentState;

use super::{AppState, SidebarAgentEntry, WorkspaceRowKind};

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

/// 工作区条目右侧展示的聚合 Agent 状态（枚举序即展示优先级，越靠后优先级越高）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorkspaceAgentStatus {
    /// 至少有一个存活 Agent，且全部处于空闲/未知态。
    Idle,
    /// 非激活期间有 Agent 从 Working 完成进入 Idle，当前无阻塞/工作中 Agent，尚未切入查看。
    DoneUnread,
    /// 至少有一个存活 Agent 正在工作中。
    Working,
    /// 至少有一个存活 Agent 处于阻塞态（等待审批 / ask 回答）。
    Blocked,
}

impl AppState {
    /// 指定工作区的 Agent 条目（按标签与窗格树序；每个窗格至多一个终端 Agent）。
    pub fn agent_entries_for_workspace(&self, workspace_index: usize) -> Vec<SidebarAgentEntry> {
        let Some(workspace) = self.workspaces.get(workspace_index) else {
            return Vec::new();
        };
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
                    });
                }
            }
        }
        entries
    }

    /// 计算单个工作区自身的 Agent 聚合状态；无存活 Agent（纯 Shell 或仅残留已退出条目）返回 None。
    pub fn workspace_own_agent_status(
        &self,
        workspace_index: usize,
    ) -> Option<WorkspaceAgentStatus> {
        let workspace = self.workspaces.get(workspace_index)?;
        let mut has_live = false;
        let mut has_working = false;
        let mut has_blocked = false;
        for entry in self.agent_entries_for_workspace(workspace_index) {
            if entry.exited {
                continue;
            }
            has_live = true;
            match entry.state {
                AgentState::Blocked => has_blocked = true,
                AgentState::Working => has_working = true,
                AgentState::Idle | AgentState::Unknown => {}
            }
        }
        if !has_live {
            return None;
        }
        if has_blocked {
            Some(WorkspaceAgentStatus::Blocked)
        } else if has_working {
            Some(WorkspaceAgentStatus::Working)
        } else if workspace.agent_done_unread {
            Some(WorkspaceAgentStatus::DoneUnread)
        } else {
            Some(WorkspaceAgentStatus::Idle)
        }
    }

    /// 计算侧栏工作区行实际展示的状态：
    /// - 普通项 / 子项 / 展开态父项：仅取自身状态；
    /// - 折叠态 git 父项（`collapsed_parent_repo == Some(repo_root)`）：
    ///   按优先级聚合「父项自身 + 所有被折叠隐藏的已打开子 worktree」。
    pub fn workspace_row_agent_status(
        &self,
        workspace_index: usize,
        collapsed_parent_repo: Option<&Path>,
    ) -> Option<WorkspaceAgentStatus> {
        let mut status = self.workspace_own_agent_status(workspace_index);
        let Some(repo_root) = collapsed_parent_repo else {
            return status;
        };
        for (idx, ws) in self.workspaces.iter().enumerate() {
            // 跳过父项自身；跳过当前激活子项（workspace_rows 折叠时仍会单独展示当前激活子项，不重复聚合）。
            if idx == workspace_index || idx == self.active_workspace {
                continue;
            }
            let same_repo = ws
                .git
                .as_ref()
                .is_some_and(|git| git.is_linked && git.repo_root.as_path() == repo_root);
            if same_repo {
                status = status.max(self.workspace_own_agent_status(idx));
            }
        }
        status
    }

    /// 按工作区索引查询当前侧栏展示态（供 Tooltip 文案查询复用，与渲染口径一致）。
    pub fn workspace_display_agent_status(
        &self,
        workspace_index: usize,
    ) -> Option<WorkspaceAgentStatus> {
        let rows = self.workspace_rows();
        let row = rows
            .iter()
            .find(|row| row.open_index() == Some(workspace_index))?;
        let collapsed_repo = match &row.kind {
            WorkspaceRowKind::Open {
                parent: true,
                collapsed: true,
                ..
            } => row.repo_root(self),
            _ => None,
        };
        self.workspace_row_agent_status(workspace_index, collapsed_repo)
    }
}

#[cfg(test)]
mod tests;

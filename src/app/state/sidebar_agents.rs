//! 侧栏 Agents 分区只读查询辅助方法（从 `AppState` 主文件按职责拆出，保持只读无副作用）。

use crate::tiling::PaneId;

use super::{AgentTitleOverride, AppState, RightTab, SidebarAgentEntry};

/// Agent ↔ Prompt 绑定同步标识状态（左侧 Agents 条目与右侧 Prompt 标题行共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPromptPairState {
    /// 存在有效绑定，但当前未同时打开配对（点击可立刻同步）。
    Bound,
    /// 存在有效绑定，且两侧正同时打开并配对上（品红加粗高亮）。
    Synced,
}

impl AppState {
    /// 当前工作区内所有启用的 Agent 条目（按标签与窗格树序排列；同一窗格先排 lx 会话、再排终端外部 Agent）。
    ///
    /// Agents 分区渲染、命中与滚动计数共用唯一数据源。
    pub fn agent_entries(&self) -> Vec<SidebarAgentEntry> {
        self.agent_entries_for_workspace(self.active_workspace)
    }

    /// 指定 Agent 的侧栏标题覆盖；无覆盖返回 None。
    pub fn agent_title_override(
        &self,
        pane: PaneId,
        kind: crate::detect::AgentKind,
    ) -> Option<&AgentTitleOverride> {
        self.pane_anywhere(pane)?.agent_title_override(kind)
    }

    /// 指定 Agent 的侧栏标题是否带 Recent 绑定（不要求绑定页仍存在）。
    pub fn agent_title_has_binding(&self, pane: PaneId, kind: crate::detect::AgentKind) -> bool {
        self.agent_title_override(pane, kind)
            .is_some_and(|title| title.prompt.is_some())
    }

    /// Agents 标题绑定页的模板状态：与 Prompt 面板 Recent 同源。
    ///
    /// 绑定页正是 Prompt 面板当前编辑的页时使用实时正文，否则读取内存页正文；
    /// 无绑定、绑定页已删除或无 `&&&` 模板块时返回 None。
    pub fn agent_title_status(
        &self,
        workspace: usize,
        pane: PaneId,
        kind: crate::detect::AgentKind,
    ) -> Option<crate::app::markdown::TemplateStatus> {
        let prompt = self
            .pane_anywhere(pane)?
            .agent_title_override(kind)?
            .prompt?;
        let prompt_ws = self.prompt_workspace();
        let shares_live_scope =
            crate::app::update::workspaces_share_prompt_scope(self, workspace, prompt_ws);
        let read_ws = if shares_live_scope
            && self
                .workspaces
                .get(prompt_ws)
                .is_some_and(|ws| ws.prompt_panel.tree.item(prompt.item_id).is_some())
        {
            prompt_ws
        } else if self
            .workspaces
            .get(workspace)
            .is_some_and(|ws| ws.prompt_panel.tree.item(prompt.item_id).is_some())
        {
            workspace
        } else {
            crate::app::update::sync_target_workspaces(self, workspace)
                .into_iter()
                .find(|&idx| {
                    self.workspaces.get(idx).is_some_and(|ws| {
                        ws.prompt_panel.loaded
                            && ws.prompt_panel.tree.item(prompt.item_id).is_some()
                    })
                })
                .unwrap_or(workspace)
        };
        let panel = &self.workspaces.get(read_ws)?.prompt_panel;
        let item = panel.tree.item(prompt.item_id)?;
        let page = item.page(prompt.page_id)?;
        let live = shares_live_scope
            && read_ws == prompt_ws
            && panel.mode != crate::app::prompt::PromptMode::Tree
            && panel.editing == Some(crate::app::prompt::PromptEditing::Item(prompt.item_id))
            && item.active_page == prompt.page_id;
        let content = if live {
            self.prompt.text()
        } else {
            page.content.as_str()
        };
        crate::app::prompt::page_title_status(content).1
    }

    /// 当前工作区内启用的 Agent 条目总数（不计算 `agent_state`、不分配 `Vec`，供滚动钳制与命中边界高频查询）。
    pub fn agent_entry_count(&self) -> usize {
        let workspace = self.active_workspace();
        if workspace.is_remote() {
            return 0;
        }
        let mut count = 0;
        for tab in &workspace.tabs {
            for pane_id in tab.layout.pane_ids() {
                let Some(pane) = tab.pane(pane_id) else {
                    continue;
                };
                if pane.retained_terminal_agent().is_some() {
                    count += 1;
                }
            }
        }
        count
    }

    /// 当前工作区内 Agents 分区各行对应的（标签索引，窗格标识），与 [`Self::agent_entries`] 一一对应。
    pub fn agent_panes(&self) -> Vec<(usize, PaneId)> {
        self.agent_entries()
            .into_iter()
            .map(|entry| (entry.tab_index, entry.pane_id))
            .collect()
    }

    /// 查询指定 Agent 条目的 Prompt 配对同步状态；无有效绑定返回 None。
    pub fn agent_prompt_pair_state(
        &self,
        workspace: usize,
        tab: usize,
        pane: PaneId,
        kind: crate::detect::AgentKind,
    ) -> Option<AgentPromptPairState> {
        let prompt = crate::app::update::agent_title_prompt(self, workspace, tab, pane, kind)?;
        let left_open = workspace == self.active_workspace
            && !self.panes_collapsed
            && self.workspaces.get(workspace).is_some_and(|ws| {
                ws.active_tab == tab
                    && ws
                        .tabs
                        .get(tab)
                        .is_some_and(|target| target.layout.focus() == pane)
            });
        let right_open = !self.prompt_collapsed
            && self.compact_restore.is_none()
            && self.right_tab == RightTab::Prompt
            && self.prompt_matches_ref(workspace, prompt);
        if left_open && right_open {
            Some(AgentPromptPairState::Synced)
        } else {
            Some(AgentPromptPairState::Bound)
        }
    }

    /// 右侧 Prompt 面板当前是否处于 `Editor` 视图并打开着 `workspace` 作用域下的 `prompt`。
    fn prompt_matches_ref(&self, workspace: usize, prompt: super::AgentPromptRef) -> bool {
        let prompt_ws = self.prompt_workspace();
        if !crate::app::update::workspaces_share_prompt_scope(self, workspace, prompt_ws) {
            return false;
        }
        let Some(ws) = self.workspaces.get(prompt_ws) else {
            return false;
        };
        let panel = &ws.prompt_panel;
        panel.mode == crate::app::prompt::PromptMode::Editor
            && panel.editing == Some(crate::app::prompt::PromptEditing::Item(prompt.item_id))
            && panel
                .tree
                .item(prompt.item_id)
                .is_some_and(|item| item.active_page == prompt.page_id)
    }

    /// 查询右侧 Prompt 面板当前打开页的 Agent 配对同步状态；
    /// 非 `Editor` 视图、临时草稿、未入库页或无绑定 Agent 时返回 None。
    pub fn prompt_agent_pair_state(&self) -> Option<AgentPromptPairState> {
        let prompt_ws = self.prompt_workspace();
        let panel = &self.workspaces.get(prompt_ws)?.prompt_panel;
        if panel.mode != crate::app::prompt::PromptMode::Editor {
            return None;
        }
        let Some(crate::app::prompt::PromptEditing::Item(item_id)) = panel.editing else {
            return None;
        };
        let (_, active_page) = panel.editing_pages()?;
        active_page.saved()?;
        let prompt_ref = super::AgentPromptRef {
            item_id,
            page_id: active_page,
        };
        let (bound_ws, bound_tab, bound_pane, _) =
            crate::app::update::find_agent_bound_to_prompt_in_scope(self, prompt_ws, prompt_ref)?;
        let synced = !self.prompt_collapsed
            && self.compact_restore.is_none()
            && self.right_tab == RightTab::Prompt
            && !self.panes_collapsed
            && bound_ws == self.active_workspace
            && self.workspaces.get(bound_ws).is_some_and(|ws| {
                ws.active_tab == bound_tab
                    && ws
                        .tabs
                        .get(bound_tab)
                        .is_some_and(|target| target.layout.focus() == bound_pane)
            });
        if synced {
            Some(AgentPromptPairState::Synced)
        } else {
            Some(AgentPromptPairState::Bound)
        }
    }
}

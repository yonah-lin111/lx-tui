//! 侧栏 Agents 分区只读查询辅助方法（从 `AppState` 主文件按职责拆出，保持只读无副作用）。

use crate::tiling::PaneId;

use super::{AgentTitleOverride, AppState, SidebarAgentEntry};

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
        let panel = &self.workspaces.get(workspace)?.prompt_panel;
        let item = panel.tree.item(prompt.item_id)?;
        let page = item.page(prompt.page_id)?;
        let live = self.prompt_workspace() == workspace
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
}

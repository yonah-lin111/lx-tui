//! Docs 全局面板在 `AppState` 上的派生查询与活跃工作区上下文解析。

use std::path::PathBuf;

use super::{AppState, FocusedContainer, RightTab};

impl AppState {
    /// 键盘焦点是否在右侧 `Docs` 面板。
    pub fn docs_focused(&self) -> bool {
        self.focused == FocusedContainer::Docs
    }

    /// 右侧 `Docs` 面板当前是否处于可见状态（桌面未折叠或紧凑正展示右栏）。
    pub fn docs_panel_visible(&self) -> bool {
        !self.standalone_lx
            && self.right_tab == RightTab::Docs
            && if self.compact_restore.is_some() {
                self.compact_panel() == Some(super::CompactPanel::Right)
            } else {
                !self.prompt_collapsed
            }
    }

    /// Docs `@` 文件扫描根目录：全局共享，动态跟随当前激活工作区
    /// （远程工作区返回 `None`；优先本地焦点终端实时 cwd，远端连接中/已连接终端不作为本地根，回退激活工作区路径）。
    pub fn docs_mention_root(&self) -> Option<PathBuf> {
        let active = self.workspaces.get(self.active_workspace)?;
        if active.is_remote() {
            return None;
        }
        let terminal_cwd = self
            .active_pane()
            .filter(|pane| {
                pane.kind == super::PaneKind::Terminal
                    && !pane.is_remote_connected()
                    && !pane.is_remote_connecting()
            })
            .and_then(|pane| pane.cwd.clone());
        terminal_cwd.or_else(|| active.cwd.clone())
    }

    /// Docs `[refDir]` 与 `@` `refDir` 列表所属工作区仓库键：始终跟随当前激活工作区（远程工作区不支持本地引用目录）。
    pub fn docs_referenced_key(&self) -> Option<PathBuf> {
        self.workspaces
            .get(self.active_workspace)
            .filter(|workspace| !workspace.is_remote())
            .and_then(|workspace| workspace.repo_key())
            .map(PathBuf::from)
    }

    /// 全选 Docs 编辑器正文：按视觉行数与文本区宽度构造覆盖全文的选区。
    pub fn select_all_docs(&mut self) {
        self.docs.clear_preview_selection();
        let rows = self.docs.visual_rows().len();
        let (width, _) = self.docs.size();
        let max_row = rows.saturating_sub(1) as i32;
        let max_col = if self.docs.text().is_empty() {
            0
        } else {
            width.saturating_sub(1).max(u16::from(max_row == 0))
        };
        self.selection = Some(super::Selection::full(self.docs.id(), max_row, max_col));
    }
}

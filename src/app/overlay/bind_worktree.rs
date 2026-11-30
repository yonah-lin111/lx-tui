//! 侧栏 Agents `Bind worktree` 居中模态弹窗状态：候选列表、搜索过滤与选择滚动。

use std::path::PathBuf;

use crate::detect::AgentKind;
use crate::tiling::PaneId;

use super::TextInput;

/// `Bind worktree` 弹窗中的一条候选 linked worktree。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindWorktreeEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub display_name: String,
    pub relative_path: String,
}

/// 侧栏 Agents `Bind worktree` 弹窗状态。
#[derive(Debug)]
pub struct BindWorktreeDialog {
    pub workspace: usize,
    pub tab: usize,
    pub pane: PaneId,
    pub kind: AgentKind,
    /// 打开时窗格当前绑定的 worktree 路径（用于 `(bound)` 标记与初选高亮）。
    pub current_path: Option<PathBuf>,
    /// 搜索过滤输入（分支名或路径子串）。
    pub query: TextInput,
    /// 当前仓库的全部 linked worktree 候选。
    pub worktrees: Vec<BindWorktreeEntry>,
    /// 当前高亮行（`filtered_indices` 中的下标）。
    pub selected: usize,
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动或改搜索词后清空。
    pub viewport: Option<usize>,
}

impl BindWorktreeDialog {
    /// 构造弹窗并高亮当前已绑定的 worktree（若存在）。
    pub fn new(
        workspace: usize,
        tab: usize,
        pane: PaneId,
        kind: AgentKind,
        current_path: Option<PathBuf>,
        worktrees: Vec<BindWorktreeEntry>,
    ) -> Self {
        let selected = current_path
            .as_deref()
            .and_then(|bound| worktrees.iter().position(|entry| entry.path == bound))
            .unwrap_or(0);
        Self {
            workspace,
            tab,
            pane,
            kind,
            current_path,
            query: TextInput::new(String::new()),
            worktrees,
            selected,
            viewport: None,
        }
    }

    /// 搜索命中的候选下标：按展示名、分支名与路径大小写不敏感子串过滤。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        self.worktrees
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                query.is_empty()
                    || item.display_name.to_lowercase().contains(&query)
                    || item.relative_path.to_lowercase().contains(&query)
                    || item
                        .branch
                        .as_deref()
                        .is_some_and(|b| b.to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 搜索词变更后重置高亮到过滤结果首行，并恢复窗口自动跟随。
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
    }

    /// 当前高亮的 worktree 条目；空列表或无匹配返回 None。
    pub fn selected_worktree(&self) -> Option<&BindWorktreeEntry> {
        let index = *self.filtered_indices().get(self.selected)?;
        self.worktrees.get(index)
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

    /// 点选某一行；返回是否变化。
    pub fn select(&mut self, index: usize) -> bool {
        let len = self.filtered_indices().len();
        if index >= len {
            return false;
        }
        let changed = self.selected != index || self.viewport.is_some();
        self.selected = index;
        self.viewport = None;
        changed
    }

    /// 滚轮滚动视口；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize, visible: usize) -> bool {
        let len = self.filtered_indices().len();
        if len <= visible || visible == 0 {
            return false;
        }
        let max_start = len - visible;
        let current = self.viewport.unwrap_or(base).min(max_start);
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta.unsigned_abs()).min(max_start)
        };
        if self.viewport == Some(next) || (self.viewport.is_none() && next == current) {
            return false;
        }
        self.viewport = Some(next);
        true
    }

    /// 直接设置视口起点（滚动条拖拽/点击）；返回是否变化。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        let len = self.filtered_indices().len();
        if len <= visible || visible == 0 {
            return false;
        }
        let next = offset.min(len - visible);
        if self.viewport == Some(next) {
            return false;
        }
        self.viewport = Some(next);
        true
    }
}

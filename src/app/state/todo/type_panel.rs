//! `@` Todo 类型命令面板：编辑态首 token 查询与候选窗口状态。
//!
//! 触发条件是**编辑文本以 `@` 开头且光标仍在首个 token 内**；状态随 `TodoEdit`
//! 存在，编辑结束即丢弃。候选过滤复用 `TodoTypesConfig::filter_types`。

use crate::config::todo::{TodoTypeEntry, TodoTypesConfig};

use super::TodoPanel;

/// Todo `@` 命令面板顶栏分类 Tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TodoTypeTab {
    #[default]
    All,
    BuiltIn,
    Custom,
}

impl TodoTypeTab {
    pub const ALL: [Self; 3] = [Self::All, Self::BuiltIn, Self::Custom];

    /// 由顶栏 Tab 下标解析。
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// 按偏移循环切换 Tab。
    pub fn switch(self, delta: isize) -> Self {
        let idx = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let len = Self::ALL.len() as isize;
        Self::ALL[(idx + delta).rem_euclid(len) as usize]
    }
}

/// `@` 面板交互态（对齐 Prompt `MentionPanel`：高亮、窗口锚点、显式滚轮视口分离）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TodoTypePanelState {
    pub tab: TodoTypeTab,
    pub active: usize,
    /// 窗口底部锚点（键盘导航更新，鼠标悬停不动）。
    pub anchor: usize,
    /// 滚轮滚动后的显式视口起点（键盘导航清空，悬停不动）。
    pub viewport: Option<usize>,
    pub dismissed: bool,
    pub query: String,
}

impl TodoTypePanelState {
    /// 是否处于完全空闲（默认 Tab、无查询、无高亮/锚点/视口、未关闭）。
    pub(super) fn is_idle(&self) -> bool {
        self.tab == TodoTypeTab::default()
            && self.active == 0
            && self.anchor == 0
            && self.viewport.is_none()
            && !self.dismissed
            && self.query.is_empty()
    }

    /// 清空为关闭态：前缀消失或采纳后调用，保证再次输入 `@` 能重新弹出并回到 `All` Tab。
    pub(super) fn reset(&mut self) {
        self.tab = TodoTypeTab::default();
        self.active = 0;
        self.anchor = 0;
        self.viewport = None;
        self.dismissed = false;
        self.query.clear();
    }

    /// 同步查询与候选数量；查询变化时重置高亮/锚点/视口并钳制。
    pub(super) fn sync_query(&mut self, query: String, len: usize) -> bool {
        let mut changed = false;
        if self.query != query {
            self.query = query;
            self.active = 0;
            self.anchor = 0;
            self.viewport = None;
            changed = true;
        }
        changed |= self.clamp(len);
        changed
    }

    /// 把高亮、窗口锚点与显式视口夹到当前候选集合内。
    pub(super) fn clamp(&mut self, len: usize) -> bool {
        let mut changed = false;
        let max = len.saturating_sub(1);
        let active = if len == 0 { 0 } else { self.active.min(max) };
        if active != self.active {
            self.active = active;
            changed = true;
        }
        let anchor = if len == 0 { 0 } else { self.anchor.min(max) };
        if anchor != self.anchor {
            self.anchor = anchor;
            changed = true;
        }
        if let Some(viewport) = self.viewport {
            let clamped = if len == 0 { 0 } else { viewport.min(max) };
            if clamped != viewport {
                self.viewport = Some(clamped);
                changed = true;
            }
        }
        changed
    }
}

impl TodoPanel {
    /// Todo 类型配置（内置 + 自定义）。
    pub fn types(&self) -> &TodoTypesConfig {
        &self.todo_types
    }

    /// 按查询词与顶栏 Tab 过滤候选类型列表。
    fn filter_types_for_tab(&self, query: &str, tab: TodoTypeTab) -> Vec<TodoTypeEntry> {
        self.todo_types
            .filter_types(query)
            .into_iter()
            .filter(|entry| match tab {
                TodoTypeTab::All => true,
                TodoTypeTab::BuiltIn => entry.builtin,
                TodoTypeTab::Custom => !entry.builtin,
            })
            .collect()
    }

    /// 整体替换类型配置；返回是否变化，并钳制已打开的 `@` 面板高亮/锚点/视口。
    pub fn set_types(&mut self, config: TodoTypesConfig) -> bool {
        if self.todo_types == config {
            return false;
        }
        self.todo_types = config;
        if let Some((query, tab)) = self
            .editing
            .as_ref()
            .and_then(|edit| edit.type_query().map(|q| (q, edit.type_panel.tab)))
        {
            let len = self.filter_types_for_tab(&query, tab).len();
            if let Some(edit) = self.editing.as_mut() {
                edit.type_panel.clamp(len);
            }
        } else if let Some(edit) = self.editing.as_mut() {
            edit.type_panel.clamp(0);
        }
        true
    }

    /// `@` 类型面板是否应展示（编辑中、首 token 命中且未被 `Esc` 关闭）。
    pub fn type_panel_open(&self) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|edit| !edit.type_panel.dismissed && edit.type_query().is_some())
    }

    /// 当前 Tab + 查询过滤后的类型候选（面板关闭时为空）。
    pub fn type_panel_candidates(&self) -> Vec<TodoTypeEntry> {
        let Some(edit) = self.editing.as_ref() else {
            return Vec::new();
        };
        if edit.type_panel.dismissed {
            return Vec::new();
        }
        let Some(query) = edit.type_query() else {
            return Vec::new();
        };
        self.filter_types_for_tab(&query, edit.type_panel.tab)
    }

    /// `@` 面板当前顶栏分类 Tab。
    pub fn type_panel_tab(&self) -> TodoTypeTab {
        self.editing
            .as_ref()
            .map_or_else(TodoTypeTab::default, |edit| edit.type_panel.tab)
    }

    /// `@` 面板高亮下标。
    pub fn type_panel_active(&self) -> usize {
        self.editing
            .as_ref()
            .map_or(0, |edit| edit.type_panel.active)
    }

    /// `@` 面板窗口底部锚点（键盘导航更新，鼠标悬停不动）。
    pub fn type_panel_anchor(&self) -> usize {
        self.editing
            .as_ref()
            .map_or(0, |edit| edit.type_panel.anchor)
    }

    /// `@` 面板滚轮显式视口起点（跟随高亮时为 None）。
    pub fn type_panel_viewport(&self) -> Option<usize> {
        self.editing
            .as_ref()
            .and_then(|edit| edit.type_panel.viewport)
    }

    /// 切换 `@` 面板顶栏 Tab（`←`/`→` 循环）；重置高亮、锚点与显式视口。
    pub fn switch_type_panel_tab(&mut self, delta: isize) -> bool {
        if !self.type_panel_open() {
            return false;
        }
        let next = self
            .editing
            .as_ref()
            .map(|edit| edit.type_panel.tab.switch(delta))
            .unwrap_or_default();
        self.set_type_panel_tab(next)
    }

    /// 直接设置 `@` 面板顶栏 Tab（鼠标点击 Tab）；重置高亮、锚点与显式视口。
    pub fn set_type_panel_tab(&mut self, tab: TodoTypeTab) -> bool {
        if !self.type_panel_open() {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        if edit.type_panel.tab == tab {
            return false;
        }
        edit.type_panel.tab = tab;
        edit.type_panel.active = 0;
        edit.type_panel.anchor = 0;
        edit.type_panel.viewport = None;
        true
    }

    /// 文本变化后同步 `@` 面板：查询变化重置高亮/锚点/视口，前缀离开首 token 则清空状态。
    pub fn sync_type_panel(&mut self) -> bool {
        let Some((query, tab, dismissed)) = self.editing.as_ref().map(|edit| {
            (
                edit.type_query(),
                edit.type_panel.tab,
                edit.type_panel.dismissed,
            )
        }) else {
            return false;
        };
        let Some(query) = query else {
            let Some(edit) = self.editing.as_mut() else {
                return false;
            };
            if edit.type_panel.is_idle() {
                return false;
            }
            edit.type_panel.reset();
            return true;
        };
        if dismissed {
            return false;
        }
        let len = self.filter_types_for_tab(&query, tab).len();
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        edit.type_panel.sync_query(query, len)
    }

    /// `Esc`：仅关闭 `@` 面板并抑制其重新弹出（编辑现场保持不变），同时重置 Tab 与窗口位置。
    pub fn dismiss_type_panel(&mut self) -> bool {
        if !self.type_panel_open() {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        edit.type_panel.dismissed = true;
        edit.type_panel.tab = TodoTypeTab::default();
        edit.type_panel.active = 0;
        edit.type_panel.anchor = 0;
        edit.type_panel.viewport = None;
        true
    }

    /// 循环移动 `@` 面板高亮；清空显式视口并同步窗口锚点。候选为空时不产生变化。
    pub fn move_type_panel(&mut self, delta: isize) -> bool {
        let len = self.type_panel_candidates().len();
        if len == 0 {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        let next = (edit.type_panel.active as isize + delta).rem_euclid(len as isize) as usize;
        let changed = next != edit.type_panel.active
            || edit.type_panel.viewport.is_some()
            || edit.type_panel.anchor != next;
        edit.type_panel.active = next;
        edit.type_panel.anchor = next;
        edit.type_panel.viewport = None;
        changed
    }

    /// 悬停命中：仅更新高亮下标，不动窗口锚点与显式视口；越界或未变化返回 false。
    pub fn set_type_panel_active(&mut self, index: usize) -> bool {
        let len = self.type_panel_candidates().len();
        if index >= len {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        if edit.type_panel.active == index {
            return false;
        }
        edit.type_panel.active = index;
        true
    }

    /// 滚轮滚动 `@` 面板视口（从 `current_start` 起按实际可见行数钳制，不移动高亮与锚点）。
    pub fn scroll_type_panel(
        &mut self,
        delta: isize,
        current_start: usize,
        visible: usize,
    ) -> bool {
        let len = self.type_panel_candidates().len();
        let max = len.saturating_sub(visible.max(1));
        let base = current_start.min(max);
        let next = if delta < 0 {
            base.saturating_sub(delta.unsigned_abs())
        } else {
            base.saturating_add(delta as usize)
        }
        .min(max);
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        if next == current_start {
            return false;
        }
        edit.type_panel.viewport = Some(next);
        true
    }

    /// 采纳当前高亮的类型候选；空候选返回 false。
    pub fn adopt_type_panel_active(&mut self) -> bool {
        let index = self.type_panel_active();
        self.adopt_type(index)
    }

    /// 采纳指定候选（鼠标点击与 `Tab` / `Enter` 共用）。
    pub fn adopt_type(&mut self, index: usize) -> bool {
        let candidates = self.type_panel_candidates();
        let Some(entry) = candidates.get(index) else {
            return false;
        };
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        edit.adopt_type(entry)
    }
}

//! `@` Todo 类型命令面板：编辑态首 token 查询与候选窗口状态。
//!
//! 触发条件是**编辑文本以 `@` 开头且光标仍在首个 token 内**；状态随 `TodoEdit`
//! 存在，编辑结束即丢弃。候选过滤复用 `TodoTypesConfig::filter_types`。

/// 面板最大可见候选行数；实际可见行数由渲染前的视口同步回写。
pub const TYPE_PANEL_MAX_ROWS: usize = 7;

/// `@` 面板交互态。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TodoTypePanelState {
    /// 高亮候选下标（过滤结果中的位置）。
    pub active: usize,
    /// 显式视口起点（滚轮滚动；键盘移动时跟随高亮）。
    pub scroll: usize,
    /// `Esc` 关闭标记：前缀未离开首 token 前不再自动弹出。
    pub dismissed: bool,
    /// 最近一帧同步的实际可见行数；0 表示尚未同步（按 [`TYPE_PANEL_MAX_ROWS`] 估算）。
    pub visible: usize,
    /// 最近一次同步的查询串；变化时重置高亮与视口。
    pub query: String,
}

impl TodoTypePanelState {
    /// 当前窗口预算：优先使用最近一帧同步的可见行数。
    fn window_rows(&self) -> usize {
        if self.visible == 0 {
            TYPE_PANEL_MAX_ROWS
        } else {
            self.visible
        }
    }

    /// 是否处于完全空闲（无查询、无高亮、未关闭）。
    pub(super) fn is_idle(&self) -> bool {
        self.active == 0 && self.scroll == 0 && !self.dismissed && self.query.is_empty()
    }

    /// 清空为关闭态：前缀消失后调用，保证再次输入 `@` 能重新弹出。
    pub(super) fn reset(&mut self) {
        self.active = 0;
        self.scroll = 0;
        self.dismissed = false;
        self.query.clear();
    }

    /// 同步查询与候选数量；返回是否发生变化（查询变化或窗口被钳制）。
    pub(super) fn sync_query(&mut self, query: String, len: usize) -> bool {
        let mut changed = false;
        if self.query != query {
            self.query = query;
            self.active = 0;
            self.scroll = 0;
            changed = true;
        }
        changed |= self.clamp(len);
        changed
    }

    /// 同步实际可见行数并钳制视口；返回是否变化。
    pub(super) fn sync_visible(&mut self, visible: usize, len: usize) -> bool {
        let visible = visible.max(1);
        let mut changed = false;
        if self.visible != visible {
            self.visible = visible;
            changed = true;
        }
        changed |= self.clamp(len);
        changed
    }

    /// 把高亮与视口夹到当前候选集合内。
    pub(super) fn clamp(&mut self, len: usize) -> bool {
        let mut changed = false;
        let active = if len == 0 {
            0
        } else {
            self.active.min(len - 1)
        };
        if active != self.active {
            self.active = active;
            changed = true;
        }
        let max_scroll = len.saturating_sub(self.window_rows());
        let scroll = self.scroll.min(max_scroll);
        if scroll != self.scroll {
            self.scroll = scroll;
            changed = true;
        }
        changed
    }

    /// 高亮移动后让窗口跟随：高亮越出 `scroll..scroll + visible` 时挪动视口。
    pub(super) fn follow_active(&mut self, len: usize) {
        let rows = self.window_rows();
        if self.active < self.scroll {
            self.scroll = self.active;
        } else if self.active >= self.scroll.saturating_add(rows) {
            self.scroll = self.active.saturating_add(1).saturating_sub(rows);
        }
        self.scroll = self.scroll.min(len.saturating_sub(rows));
    }
}

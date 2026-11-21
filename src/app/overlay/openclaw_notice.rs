//! OpenClaw 后台通知中心（Notice）模态弹窗状态。

use crate::tiling::PaneId;

/// Notice 模态内可悬停/点击的动作按钮（纯状态标识，不耦合 UI 坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawNoticeHit {
    /// 选中条目行内的 `[ Open ]` 按钮（携带通知索引）。
    InlineOpen(usize),
    /// 选中条目行内的 `[ × ]` 删除按钮（携带通知索引）。
    InlineDismiss(usize),
    /// 底栏 ` ↵ open ` 主按钮。
    FooterOpen,
    /// 底栏 ` d dismiss ` 次按钮。
    FooterDismiss,
    /// 底栏 ` c clear all ` 危险按钮。
    FooterClearAll,
    /// 底栏 ` esc close ` 关闭按钮。
    FooterClose,
}

/// OpenClaw 通知中心手风琴模态的状态模型。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpenClawNoticeDialog {
    /// 打开模态的源窗格（执行 `Open` 时优先复用该窗格并恢复焦点/Toast）。
    pub source_pane: Option<PaneId>,
    /// 当前选中并自动展开正文的通知条目索引。
    pub selected: usize,
    /// 列表视口的垂直行滚动偏移。
    pub scroll: usize,
    /// 滚轮/滚动条手动滚动视口锁：为 `true` 时视口不再强制跟随选中项，键盘/点选后复位。
    pub manual_scroll: bool,
    /// 当前鼠标悬停的通知条目索引。
    pub hovered_row: Option<usize>,
    /// 当前鼠标悬停的交互按钮。
    pub hovered_action: Option<OpenClawNoticeHit>,
    /// 滚动条 thumb 拖拽抓取偏移（按下 thumb 时登记，松开清空）。
    pub scroll_drag: Option<u16>,
}

impl OpenClawNoticeDialog {
    /// 构造初始 Notice 模态状态（默认选中首条、滚动归零）。
    pub fn new(source_pane: Option<PaneId>) -> Self {
        Self {
            source_pane,
            selected: 0,
            scroll: 0,
            manual_scroll: false,
            hovered_row: None,
            hovered_action: None,
            scroll_drag: None,
        }
    }

    /// 列表长度变化后将选中索引、滚动偏移与悬停目标钳制到合法范围。
    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            self.manual_scroll = false;
            self.hovered_row = None;
            if matches!(
                self.hovered_action,
                Some(OpenClawNoticeHit::InlineOpen(_) | OpenClawNoticeHit::InlineDismiss(_))
            ) {
                self.hovered_action = None;
            }
            return;
        }
        self.selected = self.selected.min(len - 1);
        if self.hovered_row.is_some_and(|index| index >= len) {
            self.hovered_row = None;
        }
        if matches!(
            self.hovered_action,
            Some(OpenClawNoticeHit::InlineOpen(index) | OpenClawNoticeHit::InlineDismiss(index))
                if index >= len
        ) {
            self.hovered_action = None;
        }
    }

    /// 选中上一条通知（钳制在首条，不循环）；返回索引是否变化。
    pub fn select_prev(&mut self, len: usize) -> bool {
        if len == 0 {
            self.clamp(0);
            return false;
        }
        let current = self.selected.min(len - 1);
        let next = current.saturating_sub(1);
        let changed = next != self.selected || self.manual_scroll;
        self.selected = next;
        self.manual_scroll = false;
        changed
    }

    /// 选中下一条通知（钳制在末条，不循环）；返回索引是否变化。
    pub fn select_next(&mut self, len: usize) -> bool {
        if len == 0 {
            self.clamp(0);
            return false;
        }
        let last = len - 1;
        let current = self.selected.min(last);
        let next = current.saturating_add(1).min(last);
        let changed = next != self.selected || self.manual_scroll;
        self.selected = next;
        self.manual_scroll = false;
        changed
    }

    /// 按垂直行数增量滚动列表视口（钳制到 `0..=max_scroll`）；返回偏移是否变化。
    pub fn scroll_by(&mut self, delta: isize, max_scroll: usize) -> bool {
        self.scroll_by_from(self.scroll, delta, max_scroll)
    }

    /// 从当前渲染视口基线 `base_scroll` 出发按增量滚动并锁定为手动视口；返回视口是否变化。
    pub fn scroll_by_from(&mut self, base_scroll: usize, delta: isize, max_scroll: usize) -> bool {
        let current = if self.manual_scroll {
            self.scroll
        } else {
            base_scroll
        }
        .min(max_scroll);
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta.unsigned_abs()).min(max_scroll)
        };
        let changed = next != current;
        self.scroll = next;
        self.manual_scroll = true;
        changed
    }
}

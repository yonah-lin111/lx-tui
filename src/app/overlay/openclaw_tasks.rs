//! OpenClaw 3 标签管控弹窗（Tasks / Schedule / Agents）的状态模型。
//!
//! 列表视口滚动对齐 `@` 命令面板的 `PanelWindow` 语义：
//! - 滚轮/滚动条仅移动显式视口 `viewport`（不循环、不拖动 `selected`）；
//! - 鼠标悬停仅更新 `hovered_*` 做轻高亮（不移动 `selected` 也不滚动视口）；
//! - 单击未选中行选中该行并锁定当前视口不跳动；再次单击或按 `Enter` 执行动作；
//! - 键盘 `↑`/`↓`/`PageUp`/`PageDown`/`Home`/`End` 移动 `selected` 并清空 `viewport` 让视口跟随。

use crate::app::state::{OpenClawTaskScope, OpenClawTaskTab};
use crate::tiling::PaneId;

/// OpenClaw 3 标签管控居中模态的状态模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawTasksDialog {
    /// 打开弹窗的源 Automation 窗格（用于解析当前目标主机/Agent、打开会话、切 Agent）。
    pub source_pane: PaneId,
    /// 当前激活标签页（Tasks / Schedule / Agents）。
    pub active_tab: OpenClawTaskTab,
    /// 列表过滤作用域（当前主机+Agent / 全部主机）。
    pub scope: OpenClawTaskScope,
    /// 当前选中条目索引（0 基，对应当前标签页过滤后的条目列表）。
    pub selected: usize,
    /// 显式视觉行视口起点（滚轮/滚动条/点击定位时为 `Some`，键盘移动后清为 `None` 跟随 `selected`）。
    pub viewport: Option<usize>,
    /// 当前鼠标悬停的条目索引（仅轻高亮，不改 `selected` 也不滚视口）。
    pub hovered_row: Option<usize>,
    /// 当前鼠标悬停的标签页。
    pub hovered_tab: Option<OpenClawTaskTab>,
    /// 当前鼠标是否悬停在右上角作用域切换胶囊上。
    pub hovered_scope: bool,
    /// Schedule 标签下展开最近 3 次执行历史的 Cron Job ID。
    pub expanded_cron_job_id: Option<String>,
    /// Schedule 标签下等待再次按 `d` 确认删除的 Cron Job ID。
    pub confirm_delete_cron_id: Option<String>,
    /// 滚动条 thumb 拖拽抓取偏移（按下 thumb 时登记，松开清空）。
    pub scroll_drag: Option<u16>,
}

impl OpenClawTasksDialog {
    /// 构造初始 OpenClaw 管控模态状态。
    pub fn new(source_pane: PaneId, active_tab: OpenClawTaskTab) -> Self {
        Self {
            source_pane,
            active_tab,
            scope: OpenClawTaskScope::default(),
            selected: 0,
            viewport: None,
            hovered_row: None,
            hovered_tab: None,
            hovered_scope: false,
            expanded_cron_job_id: None,
            confirm_delete_cron_id: None,
            scroll_drag: None,
        }
    }

    /// 列表长度变化后钳制选中索引与悬停索引。
    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
            self.viewport = None;
            self.hovered_row = None;
            return;
        }
        let last = len - 1;
        self.selected = self.selected.min(last);
        if self.viewport.is_some_and(|start| start >= len) {
            // 列表收缩后旧的显式视口已越界：直接丢弃，恢复视口跟随选中项。
            self.viewport = None;
        }
        if self.hovered_row.is_some_and(|idx| idx > last) {
            self.hovered_row = None;
        }
    }

    /// 键盘循环移动选中项（对齐 `@` 面板 `PanelWindow::move_active`），清空显式视口以跟随选中项。
    pub fn move_selected(&mut self, delta: isize, len: usize) -> bool {
        if len == 0 {
            self.clamp(0);
            return false;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        let changed = next != self.selected
            || self.viewport.is_some()
            || self.confirm_delete_cron_id.is_some();
        self.selected = next;
        self.viewport = None;
        self.confirm_delete_cron_id = None;
        changed
    }

    /// 键盘翻页移动选中项（钳制在首末项，不循环），清空显式视口以跟随选中项。
    pub fn move_selected_clamped(&mut self, delta: isize, len: usize) -> bool {
        if len == 0 {
            self.clamp(0);
            return false;
        }
        let last = (len - 1) as isize;
        let next = (self.selected.min(len - 1) as isize + delta).clamp(0, last) as usize;
        let changed = next != self.selected
            || self.viewport.is_some()
            || self.confirm_delete_cron_id.is_some();
        self.selected = next;
        self.viewport = None;
        self.confirm_delete_cron_id = None;
        changed
    }

    /// 跳到首项（`Home`）或末项（`End`），清空显式视口以跟随选中项。
    pub fn select_edge(&mut self, end: bool, len: usize) -> bool {
        if len == 0 {
            self.clamp(0);
            return false;
        }
        let next = if end { len - 1 } else { 0 };
        let changed = next != self.selected
            || self.viewport.is_some()
            || self.confirm_delete_cron_id.is_some();
        self.selected = next;
        self.viewport = None;
        self.confirm_delete_cron_id = None;
        changed
    }

    /// 鼠标单击未选中条目：选中该项并保持当前视口不动，避免点击引起列表跳动。
    pub fn select_row_keep_viewport(
        &mut self,
        index: usize,
        len: usize,
        current_start: usize,
    ) -> bool {
        if len == 0 || index >= len {
            return false;
        }
        let changed = self.selected != index || self.confirm_delete_cron_id.is_some();
        self.selected = index;
        self.viewport = Some(current_start);
        self.confirm_delete_cron_id = None;
        changed
    }

    /// 滚轮滚动可见视口：从当前渲染起点 `base_start` 偏移并钳制在 `0..=max_scroll`（不循环、不动 `selected`）。
    pub fn scroll_viewport(&mut self, base_start: usize, delta: isize, max_scroll: usize) -> bool {
        // 无溢出时不写 `viewport`：后续条目到达时视口仍按 `selected` 跟随。
        if max_scroll == 0 {
            return false;
        }
        let current = self.viewport.unwrap_or(base_start).min(max_scroll);
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta.unsigned_abs()).min(max_scroll)
        };
        let hover_changed = self.hovered_row.take().is_some();
        let changed = next != current || self.viewport != Some(next) || hover_changed;
        self.viewport = Some(next);
        changed
    }

    /// 滚动条点击直接定位视口起点（不改 `selected`）。
    pub fn set_viewport(&mut self, target: usize, max_scroll: usize) -> bool {
        let next = target.min(max_scroll);
        let hover_changed = self.hovered_row.take().is_some();
        let changed = self.viewport != Some(next) || hover_changed;
        self.viewport = Some(next);
        changed
    }

    /// 切换标签页并重置选中项与视口状态。
    pub fn switch_tab(&mut self, tab: OpenClawTaskTab) -> bool {
        let changed = self.active_tab != tab || self.confirm_delete_cron_id.is_some();
        if self.active_tab != tab {
            self.active_tab = tab;
            self.selected = 0;
            self.viewport = None;
            self.hovered_row = None;
            self.expanded_cron_job_id = None;
        }
        self.confirm_delete_cron_id = None;
        changed
    }

    /// 切换过滤作用域并重置选中项与视口状态。
    pub fn toggle_scope(&mut self) {
        self.scope = self.scope.toggle();
        self.selected = 0;
        self.viewport = None;
        self.hovered_row = None;
        self.expanded_cron_job_id = None;
        self.confirm_delete_cron_id = None;
    }
}

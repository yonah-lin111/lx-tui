//! 右侧容器的 Todo 日程面板体：工具栏按钮、一周快速切日感知带、历史顺延横幅、
//! 带优先级徽标与聚合树连接符的三态列表行、行内多行编辑与滚动条。
//!
//! 绘制与命中共用同一组几何函数（项目既有不变量）；本模块只读状态，不改状态、不做 IO。

mod item;
pub mod schedule;
pub mod scope_list;
mod type_panel;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

pub use schedule::{
    RolloverHit, WeekStripHit, divider_week_button_rects, next_day_rect, prev_day_rect,
    rollover_banner_rect, rollover_hit_at, week_strip_hit_at, week_strip_rect,
};
pub use type_panel::{type_panel_layout, type_panel_rect, type_panel_row_at, type_panel_tab_at};

/// `/` Todo 类型命令面板布局（规范命名，供事件层与测试直接调用）。
pub fn todo_type_panel_layout(
    panel: Rect,
    state: &AppState,
) -> Option<widgets::command_panel::PanelLayout> {
    type_panel_layout(panel, state)
}

/// `/` Todo 类型命令面板矩形（规范命名，供事件层与测试直接调用）。
pub fn todo_type_panel_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    type_panel_rect(panel, state)
}

/// `/` Todo 类型命令面板顶栏 Tab 命中（返回 Tab 下标）。
pub fn todo_type_panel_tab_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    type_panel_tab_at(panel, state, column, row)
}

/// `/` Todo 类型命令面板候选行命中（返回过滤结果中的全局下标）。
pub fn todo_type_panel_row_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    type_panel_row_at(panel, state, column, row)
}

use crate::app::state::AppState;
use crate::app::state::todo::TodoViewMode;
use crate::app::tooltip::TodoButton;
use crate::db::todo::TodoRecord;
use crate::ui::text;

use super::prompt;
use crate::ui::{style, widgets};

/// 工具栏按钮宽度（列）；与 `text::TODO_*_LABEL` 的显示宽度一一对应。
const LIST_WIDTH: u16 = 3;
const GLOBAL_WIDTH: u16 = 8;
const CURRENT_WIDTH: u16 = 5;
const NEW_WIDTH: u16 = 3;
const SORT_WIDTH: u16 = 6;
/// 按钮之间的空档（列）。
const BUTTON_GAP: u16 = 1;
/// 快捷作用域双按钮成对总宽：`[global]`(8) + 1 + `[cur]`(5) = 14。
const SCOPE_PAIR_WIDTH: u16 = GLOBAL_WIDTH + BUTTON_GAP + CURRENT_WIDTH;
/// 左侧完整组宽：`[≡]`(3) + 1 + 14 = 18。
const LEFT_WITH_SCOPES_WIDTH: u16 = LIST_WIDTH + BUTTON_GAP + SCOPE_PAIR_WIDTH;
/// 右侧完整组宽：`[+]`(3) + 1 + `[sort]`(6) = 10。
const RIGHT_FULL_WIDTH: u16 = NEW_WIDTH + BUTTON_GAP + SORT_WIDTH;
/// 档位 1（全显）：`[≡] [global] [cur] [+] [sort]` = 18 + 1 + 10 = 29。
const TOOLBAR_FULL_MIN_WIDTH: u16 = LEFT_WITH_SCOPES_WIDTH + BUTTON_GAP + RIGHT_FULL_WIDTH;
/// 档位 2（隐藏 `[sort]`）：`[≡] [global] [cur] [+]` = 18 + 1 + 3 = 22。
const TOOLBAR_WITH_SCOPES_MIN_WIDTH: u16 = LEFT_WITH_SCOPES_WIDTH + BUTTON_GAP + NEW_WIDTH;
/// 档位 3（成对隐藏 `[global] [cur]`）：`[≡] [+]` = 3 + 1 + 3 = 7。
const TOOLBAR_WITH_NEW_MIN_WIDTH: u16 = LIST_WIDTH + BUTTON_GAP + NEW_WIDTH;
/// 行首选中标记槽宽（列）：`❯` 与未选中的空格共用同一列，保证文本左对齐。
pub(super) const MARKER_WIDTH: u16 = 1;
/// 状态框宽度（列）：`[ ]` / `[~]` / `[x]` 均为 3。
pub(super) const STATUS_WIDTH: u16 = 3;
/// 聚合组树形连接符槽宽（列）：`"├─ "` / `"└─ "` / `"│  "` / `"   "` 均为 3。
pub(super) const GROUP_BRANCH_WIDTH: u16 = 3;
/// 优先级徽标宽度（列）：`P0` / `P1` / `P2` / `P3` 均为 2。
pub(super) const PRIORITY_WIDTH: u16 = 2;
/// 单个待办条目最多占用的视觉行数；超出时在末行用 `…` 截断。
pub const MAX_TODO_ITEM_ROWS: usize = 3;
/// 主体区低于此行数时降级：周感知带整块隐藏，列表独占。
const MIN_SPLIT_BODY: u16 = 7;

/// 全部工具栏按钮（命中与渲染遍历用，按从左到右视觉顺序排列）。
const BUTTONS: [(TodoButton, u16); 5] = [
    (TodoButton::List, LIST_WIDTH),
    (TodoButton::Global, GLOBAL_WIDTH),
    (TodoButton::Current, CURRENT_WIDTH),
    (TodoButton::New, NEW_WIDTH),
    (TodoButton::Sort, SORT_WIDTH),
];

/// 主体区：表头两行之下的整块（含最右 1 列滚动条槽）。
fn body_rect(panel: Rect) -> Rect {
    super::geometry::body_rect(crate::tiling::pane_inner_rect(panel))
}

/// 列表区矩形：主体区扣掉顶部周感知带后整块，且让出最右 1 列滚动条槽。
pub fn list_rect(panel: Rect) -> Rect {
    let body = body_rect(panel);
    let strip = u16::from(week_strip_rect(panel).is_some());
    Rect {
        y: body.y.saturating_add(strip),
        width: body.width.saturating_sub(1),
        height: body.height.saturating_sub(strip),
        ..body
    }
}

/// 实际承载待办行的列表矩形：若顺延横幅可见则扣掉首行。
pub fn effective_list_rect(panel: Rect, state: &AppState) -> Rect {
    let base = list_rect(panel);
    if rollover_banner_rect(panel, state).is_some() {
        Rect {
            y: base.y.saturating_add(1),
            height: base.height.saturating_sub(1),
            ..base
        }
    } else {
        base
    }
}

/// 可见行数（基础几何）。
pub fn visible_rows(panel: Rect) -> usize {
    usize::from(list_rect(panel).height)
}

/// 当前状态下的实际可见列表行数（扣掉顺延横幅占用的 1 行）。
pub fn visible_rows_for(panel: Rect, state: &AppState) -> usize {
    if rollover_banner_rect(panel, state).is_some() {
        visible_rows(panel).saturating_sub(1)
    } else {
        visible_rows(panel)
    }
}

/// 工具栏可见按钮组合：单调降级 `[sort] → ([global]+[cur]) → [+] → 保留 [≡]`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ToolbarVisibility {
    list: bool,
    scopes: bool,
    new: bool,
    sort: bool,
}

fn toolbar_visibility(width: u16, mode: TodoViewMode) -> ToolbarVisibility {
    let list = width >= LIST_WIDTH;
    if mode == TodoViewMode::ScopeList || !list {
        return ToolbarVisibility {
            list,
            scopes: false,
            new: false,
            sort: false,
        };
    }
    if width >= TOOLBAR_FULL_MIN_WIDTH {
        ToolbarVisibility {
            list: true,
            scopes: true,
            new: true,
            sort: true,
        }
    } else if width >= TOOLBAR_WITH_SCOPES_MIN_WIDTH {
        ToolbarVisibility {
            list: true,
            scopes: true,
            new: true,
            sort: false,
        }
    } else if width >= TOOLBAR_WITH_NEW_MIN_WIDTH {
        ToolbarVisibility {
            list: true,
            scopes: false,
            new: true,
            sort: false,
        }
    } else {
        ToolbarVisibility {
            list: true,
            scopes: false,
            new: false,
            sort: false,
        }
    }
}

/// 按指定视图模式计算工具栏按钮矩形；放不下或当前视图隐藏时返回 None。
pub fn button_rect_for_mode(panel: Rect, mode: TodoViewMode, button: TodoButton) -> Option<Rect> {
    let bar = super::geometry::toolbar_rect(panel)?;
    let vis = toolbar_visibility(bar.width, mode);
    match button {
        TodoButton::List => vis.list.then_some(Rect::new(bar.x, bar.y, LIST_WIDTH, 1)),
        TodoButton::Global => {
            if !vis.scopes {
                return None;
            }
            let x = bar.x.saturating_add(LIST_WIDTH).saturating_add(BUTTON_GAP);
            Some(Rect::new(x, bar.y, GLOBAL_WIDTH, 1))
        }
        TodoButton::Current => {
            if !vis.scopes {
                return None;
            }
            let x = bar
                .x
                .saturating_add(LIST_WIDTH)
                .saturating_add(BUTTON_GAP)
                .saturating_add(GLOBAL_WIDTH)
                .saturating_add(BUTTON_GAP);
            Some(Rect::new(x, bar.y, CURRENT_WIDTH, 1))
        }
        TodoButton::New => {
            if !vis.new {
                return None;
            }
            let right_total = if vis.sort {
                RIGHT_FULL_WIDTH
            } else {
                NEW_WIDTH
            };
            let x = bar.right().saturating_sub(right_total);
            Some(Rect::new(x, bar.y, NEW_WIDTH, 1))
        }
        TodoButton::Sort => {
            if !vis.sort {
                return None;
            }
            let x = bar.right().saturating_sub(SORT_WIDTH);
            Some(Rect::new(x, bar.y, SORT_WIDTH, 1))
        }
    }
}

/// 工具栏按钮矩形；放不下或列表管理态隐藏时返回 None。
pub fn button_rect(panel: Rect, state: &AppState, button: TodoButton) -> Option<Rect> {
    button_rect_for_mode(panel, state.todo.view_mode(), button)
}

/// 按钮命中。
pub fn button_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<TodoButton> {
    BUTTONS.iter().find_map(|(button, _)| {
        button_rect(panel, state, *button)
            .filter(|rect| rect.contains((column, row).into()))
            .map(|_| *button)
    })
}

/// 状态框起始 X 坐标（`list.x + 2`，宽 3 列）。
pub(super) fn row_status_x(list: Rect) -> u16 {
    list.x.saturating_add(MARKER_WIDTH).saturating_add(1)
}

/// 条目是否绘制独立优先级徽标：独立或组内新建幽灵行（无持久化条目）不画死徽标，其余真实成员一律绘制。
fn item_has_priority_badge(state: &AppState, display: usize) -> bool {
    let ghost = state
        .todo
        .editing()
        .filter(|edit| edit.target.is_none())
        .map(|edit| edit.at);
    ghost != Some(display)
}

/// 优先级徽标基准起始 X 坐标（`list.x + 6`，单条与组首使用）。
pub(super) fn row_priority_x(list: Rect) -> u16 {
    row_status_x(list)
        .saturating_add(STATUS_WIDTH)
        .saturating_add(1)
}

/// 某行 `P(n)` 徽标的起始列：单条与组首位于 `list.x + 6`，组非首条子项位于 `list.x + 9`（紧跟 `├─ ` / `└─ `）。
fn row_priority_x_for(list: Rect, role: item::DisplayGroupRole) -> u16 {
    if role.is_group_child() {
        row_branch_x(list).saturating_add(GROUP_BRANCH_WIDTH)
    } else {
        row_priority_x(list)
    }
}

/// 聚合组树形连接符起始 X 坐标（`list.x + 6`，宽 3 列，与单条/组首 `P(n)` 同列）。
pub(super) fn row_branch_x(list: Rect) -> u16 {
    row_priority_x(list)
}

/// 某行正文首行起始 X 坐标：
/// - 单条与组首：`list.x + 9`；
/// - 组非首条真实子项（带 `P(n)`）：`list.x + 12`；
/// - 组内新建幽灵子项（无 `P(n)`）：`list.x + 9`（紧跟 `├─ ` / `└─ `）。
fn row_text_x_for(list: Rect, role: item::DisplayGroupRole, has_badge: bool) -> u16 {
    if role.is_group_child() {
        let after_branch = row_branch_x(list).saturating_add(GROUP_BRANCH_WIDTH);
        if has_badge {
            after_branch
                .saturating_add(PRIORITY_WIDTH)
                .saturating_add(1)
        } else {
            after_branch
        }
    } else {
        row_priority_x(list)
            .saturating_add(PRIORITY_WIDTH)
            .saturating_add(1)
    }
}

/// 某行折行续行（`offset > 0`）起始 X 坐标：
/// - 单条：`list.x + 6`（与 `P(n)` 左对齐）；
/// - 聚合组（首条与子项统一）：`list.x + 9`（紧跟列 6..9 的 `│  ` / `"   "`）。
fn row_cont_x_for(list: Rect, role: item::DisplayGroupRole) -> u16 {
    if role.is_grouped() {
        row_branch_x(list).saturating_add(GROUP_BRANCH_WIDTH)
    } else {
        row_priority_x(list)
    }
}

/// 条目第 `offset` 个可见行的正文起始 X 坐标。
fn row_line_x_for(list: Rect, role: item::DisplayGroupRole, has_badge: bool, offset: usize) -> u16 {
    if offset == 0 {
        row_text_x_for(list, role, has_badge)
    } else {
        row_cont_x_for(list, role)
    }
}

/// 条目首行正文可用显示列数（至少 1）。
fn text_width_for(list: Rect, role: item::DisplayGroupRole, has_badge: bool) -> usize {
    usize::from(
        list.right()
            .saturating_sub(row_text_x_for(list, role, has_badge)),
    )
    .max(1)
}

/// 条目折行续行正文可用显示列数（至少 1）。
fn cont_width_for(list: Rect, role: item::DisplayGroupRole) -> usize {
    usize::from(list.right().saturating_sub(row_cont_x_for(list, role))).max(1)
}

/// 普通单条首行正文起始 X 坐标（`list.x + 9`）。
#[cfg(test)]
fn row_text_x(list: Rect) -> u16 {
    row_text_x_for(list, item::DisplayGroupRole::Single, true)
}

/// 可见列表项的纯几何：渲染、`row_at`、`status_at`、`priority_at` 与 `edit_input_char_at` 共用。
#[derive(Debug, Clone)]
struct VisibleList {
    list: Rect,
    items: Vec<VisibleItem>,
}

/// 单个可见条目：显示下标、首行 Y、按列表底边裁剪后的绘制行数与显示层聚合角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VisibleItem {
    display: usize,
    y: u16,
    rendered_rows: u16,
    role: item::DisplayGroupRole,
}

impl VisibleList {
    /// 屏幕行命中的条目（点击条目的任意视觉行都返回同一个条目）。
    fn item_at(&self, row: u16) -> Option<VisibleItem> {
        self.items
            .iter()
            .copied()
            .find(|item| row >= item.y && row < item.y.saturating_add(item.rendered_rows))
    }
}

/// 计算当前面板宽度下的 Todo 列表视口度量：
/// `(列表可见物理行数, 各显示条目视觉行高, 编辑视口起始行, 编辑框首行可用列宽, 编辑框续行可用列宽)`。
///
/// 供 `resolve_todo_viewport` 与 `scrollbar` 复用同一份多行折行高度与最大滚动偏移。
pub fn viewport_metrics(
    panel: Rect,
    state: &AppState,
) -> (usize, Vec<u16>, Option<usize>, usize, usize) {
    let list = effective_list_rect(panel, state);
    let rows = visible_rows_for(panel, state);
    let ghost = state
        .todo
        .editing()
        .filter(|edit| edit.target.is_none())
        .map(|edit| edit.at);
    let total = state.todo.display_len();
    let heights = (0..total)
        .map(|display| {
            let role = item::display_group_role(state, display, ghost, total);
            let has_badge = ghost != Some(display);
            item::item_rows(
                state,
                display,
                ghost,
                text_width_for(list, role, has_badge),
                cont_width_for(list, role),
            )
        })
        .collect();
    let edit_target = state.todo.editing().and_then(|edit| match &edit.target {
        None => Some((edit.at, false)),
        Some(id) => state
            .todo
            .items()
            .iter()
            .position(|item| item.id == *id)
            .map(|display| (display, true)),
    });
    let (edit_role, edit_has_badge) = match edit_target {
        Some((display, has_badge)) => (
            item::display_group_role(state, display, ghost, total),
            has_badge,
        ),
        None => (item::DisplayGroupRole::Single, true),
    };
    let edit_text_width = text_width_for(list, edit_role, edit_has_badge);
    let edit_cont_width = cont_width_for(list, edit_role);
    let edit_scroll_row = state
        .todo
        .editing()
        .map(|edit| item::edit_view(edit, edit_text_width, edit_cont_width).start_row);
    (
        rows,
        heights,
        edit_scroll_row,
        edit_text_width,
        edit_cont_width,
    )
}

/// 根据可见物理行数与各显示条目的视觉行高，计算能完整露出末尾条目的最大起始条目下标。
fn max_scroll_for(rows: usize, item_rows: &[u16]) -> usize {
    let total = item_rows.len();
    if total == 0 {
        return 0;
    }
    if rows == 0 {
        return total.saturating_sub(1);
    }
    let mut used = 0usize;
    for index in (0..total).rev() {
        let height = usize::from(item_rows[index]).max(1);
        if used + height > rows {
            return if index == total - 1 {
                total - 1
            } else {
                index + 1
            };
        }
        used += height;
    }
    0
}

/// 从 `state.todo.scroll()` 起按每条目的实际视觉行高向下排布，直到列表底边。
///
/// 只读状态：无 IO、无副作用；渲染与命中共用同一份几何，避免「看到」与「点到」错位。
fn layout_visible_items(panel: Rect, state: &AppState) -> VisibleList {
    let list = effective_list_rect(panel, state);
    let ghost = state
        .todo
        .editing()
        .filter(|edit| edit.target.is_none())
        .map(|edit| edit.at);
    let total = state.todo.len() + usize::from(ghost.is_some());
    let mut items = Vec::new();
    let mut y = list.y;
    while y < list.bottom() {
        let display = state.todo.scroll().saturating_add(items.len());
        if display >= total {
            break;
        }
        let role = item::display_group_role(state, display, ghost, total);
        let has_badge = ghost != Some(display);
        let height = item::item_rows(
            state,
            display,
            ghost,
            text_width_for(list, role, has_badge),
            cont_width_for(list, role),
        );
        let rendered_rows = height.min(list.bottom().saturating_sub(y));
        items.push(VisibleItem {
            display,
            y,
            rendered_rows,
            role,
        });
        y = y.saturating_add(height);
    }
    VisibleList { list, items }
}

/// 显示下标 → 既有条目（幽灵行返回 None）。
pub(super) fn display_record(state: &AppState, display: usize) -> Option<&TodoRecord> {
    let index = list_index(state, display)?;
    state.todo.items().get(index)
}

/// 行命中的**显示**下标（含幽灵行槽位）；落在列表区之外或越界时为 None。
pub fn row_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let layout = layout_visible_items(panel, state);
    if !layout.list.contains((column, row).into()) {
        return None;
    }
    layout.item_at(row).map(|item| item.display)
}

/// 命中某行的状态框 `[ ]` 区域（返回显示下标；非状态锚点子项或续行不命中）。
///
/// 只有状态锚点子项（独立单条或聚合组首条 `offset == 0`）的首行承载状态框。
pub fn status_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let visible = layout_visible_items(panel, state);
    // 窄面板下状态框列可能落到列表右缘之外；必须先钳在列表内，避免滚条/边框列误命中。
    if !visible.list.contains((column, row).into()) {
        return None;
    }
    let sx = row_status_x(visible.list);
    if column < sx || column >= sx.saturating_add(STATUS_WIDTH) {
        return None;
    }
    let item = visible.item_at(row)?;
    if row != item.y || !item.role.is_status_anchor() {
        return None;
    }
    Some(item.display)
}

/// 命中某行的优先级徽标区域（返回被点击条目的显示下标；幽灵行与续行不命中）。
///
/// 单条与组首徽标位于 `list.x + 6..8`，组非首条子项徽标紧跟连接符位于 `list.x + 9..11`。
pub fn priority_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let layout = layout_visible_items(panel, state);
    if !layout.list.contains((column, row).into()) {
        return None;
    }
    let item = layout.item_at(row)?;
    if row != item.y || !item_has_priority_badge(state, item.display) {
        return None;
    }
    let px = row_priority_x_for(layout.list, item.role);
    if column < px || column >= px.saturating_add(PRIORITY_WIDTH) {
        return None;
    }
    Some(item.display)
}

/// 显示下标 → 列表下标；落在幽灵行上返回 None（它不是任何条目）。
pub fn list_index(state: &AppState, display: usize) -> Option<usize> {
    let at = state
        .todo
        .editing()
        .filter(|edit| edit.target.is_none())
        .map(|edit| edit.at);
    match at {
        Some(at) if display == at => None,
        Some(at) if display > at => (display - 1 < state.todo.len()).then_some(display - 1),
        _ => (display < state.todo.len()).then_some(display),
    }
}

/// 若鼠标落在正在编辑的 Todo 文本输入框内，返回其字符索引。
///
/// 命中编辑条目的任意可见行，按行偏移与列偏移换算回全文字符索引（支持多行点击/拖拽）。
pub fn edit_input_char_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let edit = state.todo.editing()?;
    let display = match &edit.target {
        None => edit.at,
        Some(id) => state.todo.items().iter().position(|item| item.id == *id)?,
    };
    let layout = layout_visible_items(panel, state);
    let item = layout.items.iter().find(|item| item.display == display)?;
    if row < item.y || row >= item.y.saturating_add(item.rendered_rows) {
        return None;
    }
    let has_badge = item_has_priority_badge(state, item.display);
    let visual_row_offset = usize::from(row - item.y);
    let line_x = row_line_x_for(layout.list, item.role, has_badge, visual_row_offset);
    if column < line_x || column >= layout.list.right() {
        return None;
    }
    Some(widgets::input::multiline_char_index_at_scrolled_indented(
        edit.input.text(),
        edit.input.cursor(),
        text_width_for(layout.list, item.role, has_badge),
        cont_width_for(layout.list, item.role),
        MAX_TODO_ITEM_ROWS,
        edit.scroll_row,
        visual_row_offset,
        column - line_x,
    ))
}

/// 拖拽选区时将鼠标坐标钳制到正在编辑的 Todo 文本区边界并换算为全文字符索引。
///
/// 行号钳制到该编辑项的可见行范围 `[item.y, item.y + item.rendered_rows - 1]`，
/// 列号落入该行左侧缩进区（单条 9/6 列、组首 9/9 列、组真实子项 12/9 列、组幽灵子项 9/9 列）时钳为 `0`（行首），越过列表右缘时钳为 `u16::MAX`（行尾）。
pub fn edit_input_drag_char_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let edit = state.todo.editing()?;
    let display = match &edit.target {
        None => edit.at,
        Some(id) => state.todo.items().iter().position(|item| item.id == *id)?,
    };
    let layout = layout_visible_items(panel, state);
    let item = layout.items.iter().find(|item| item.display == display)?;
    let has_badge = item_has_priority_badge(state, item.display);
    let text_x = row_text_x_for(layout.list, item.role, has_badge);
    if item.rendered_rows == 0 || layout.list.right() <= text_x {
        return None;
    }
    let clamped_row = row.clamp(
        item.y,
        item.y.saturating_add(item.rendered_rows.saturating_sub(1)),
    );
    let visual_row_offset = usize::from(clamped_row - item.y);
    let line_x = row_line_x_for(layout.list, item.role, has_badge, visual_row_offset);
    let rel_col = if column < line_x {
        0
    } else if column >= layout.list.right() {
        u16::MAX
    } else {
        column - line_x
    };
    Some(widgets::input::multiline_char_index_at_scrolled_indented(
        edit.input.text(),
        edit.input.cursor(),
        text_width_for(layout.list, item.role, has_badge),
        cont_width_for(layout.list, item.role),
        MAX_TODO_ITEM_ROWS,
        edit.scroll_row,
        visual_row_offset,
        rel_col,
    ))
}

/// 滚动条几何（无溢出时为 None）；轨道覆盖列表区整高。
pub fn scrollbar(panel: Rect, state: &AppState) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if panel.width <= crate::tiling::COLLAPSED_STRIP || panel.height == 0 {
        return None;
    }
    let collapsed = state.prompt_collapsed
        && state.compact_restore.is_none()
        && state.compact_panel() != Some(crate::app::state::CompactPanel::Right);
    if state.right_tab != crate::app::state::RightTab::Todo || collapsed {
        return None;
    }
    if state.todo.view_mode() == TodoViewMode::ScopeList {
        return scope_list::scrollbar(panel, state);
    }
    let body = body_rect(panel);
    if body.width < 2 {
        return None;
    }
    let list = effective_list_rect(panel, state);
    let slot = Rect::new(list.right(), list.y, 1, list.height);
    let (visible, item_rows, _, _, _) = viewport_metrics(panel, state);
    let max_scroll = max_scroll_for(visible, &item_rows);
    let total = if max_scroll > 0 {
        visible.saturating_add(max_scroll)
    } else {
        0
    };
    widgets::scrollbar::layout(slot, total, visible, state.todo.scroll())
}

/// 绘制 Todo 面板体；有编辑现场或列表搜索框聚焦时返回输入光标坐标（走与 prompt 相同的硬件光标链路）。
pub(crate) fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState) -> Option<(u16, u16)> {
    let header = super::geometry::header_rect(area)?;
    let focused = state.todo_focused();
    prompt::render_divider(area, header, frame.buffer_mut(), focused);
    render_toolbar(area, frame.buffer_mut(), state);
    if state.todo.view_mode() == TodoViewMode::ScopeList {
        return scope_list::render(frame, area, state).filter(|_| focused);
    }
    let buf = frame.buffer_mut();
    schedule::render_divider_labels(area, buf, state);
    schedule::render_week_strip(area, buf, state);
    schedule::render_rollover_banner(area, buf, state);
    let cursor = item::render_rows(area, buf, state).filter(|_| focused);
    if let Some(bar) = scrollbar(area, state) {
        widgets::scrollbar::render_buffer(buf, &bar);
    }
    // `/` 类型面板最后绘制：清底并贴住编辑行，避免被列表行/滚动条覆盖。
    type_panel::render(area, buf, state);
    cursor
}

/// 绘制工具栏按钮（无效按钮置灰）。
fn render_toolbar(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let scope_list = state.todo.view_mode() == TodoViewMode::ScopeList;
    for (button, _) in BUTTONS {
        let Some(rect) = button_rect(panel, state, button) else {
            continue;
        };
        let enabled = crate::app::update::todo_button_enabled(state, button);
        let label = match button {
            TodoButton::List => {
                if scope_list {
                    text::TODO_BACK_LABEL
                } else {
                    text::TODO_LIST_LABEL
                }
            }
            TodoButton::Global => text::TODO_GLOBAL_LABEL,
            TodoButton::Current => text::TODO_CURRENT_LABEL,
            TodoButton::New => text::TODO_NEW_LABEL,
            TodoButton::Sort => text::TODO_SORT_LABEL,
        };
        let button_style = match button {
            TodoButton::Global | TodoButton::Current => {
                if !enabled {
                    style::muted()
                } else if crate::app::update::todo_button_active(state, button) {
                    style::accent()
                } else {
                    style::text()
                }
            }
            TodoButton::List | TodoButton::New | TodoButton::Sort => {
                if enabled {
                    style::accent()
                } else {
                    style::muted()
                }
            }
        };
        for x in rect.x..rect.right() {
            if let Some(cell) = buf.cell_mut((x, rect.y)) {
                cell.reset();
                cell.set_char(' ');
                cell.set_style(button_style);
            }
        }
        for (offset, symbol) in label.chars().enumerate() {
            let x = rect
                .x
                .saturating_add(u16::try_from(offset).unwrap_or(u16::MAX));
            if x >= rect.right() {
                break;
            }
            if let Some(cell) = buf.cell_mut((x, rect.y)) {
                cell.set_char(symbol);
            }
        }
    }
}

/// 在 `row` 矩形内从 `x` 起顺序写入一段文本，返回写完后的下一列坐标。
fn write_inline(buf: &mut Buffer, row: Rect, x: u16, value: &str, cell_style: Style) -> u16 {
    if x >= row.right() {
        return x;
    }
    let available = usize::from(row.right().saturating_sub(x));
    let (end_x, _) = buf.set_stringn(x, row.y, value, available, cell_style);
    end_x
}

/// 写入单个单元格（越界忽略）。
fn write_cell(buf: &mut Buffer, x: u16, y: u16, symbol: &str, cell_style: Style) {
    if let Some(cell) = buf.cell_mut((x, y)) {
        cell.reset();
        cell.set_symbol(symbol);
        cell.set_style(cell_style);
    }
}

/// 写入一段文本，按显示宽度截断到 `list` 右缘。
fn write_string_in(buf: &mut Buffer, list: Rect, x: u16, y: u16, value: &str, cell_style: Style) {
    if x >= list.right() {
        return;
    }
    let available = usize::from(list.right().saturating_sub(x));
    buf.set_stringn(x, y, value, available, cell_style);
}

/// 编辑行首行剩余宽度（测试与诊断用）。
#[cfg(test)]
pub(crate) fn edit_row_width(panel: Rect) -> usize {
    let list = list_rect(panel);
    let text_x = row_text_x(list);
    usize::from(list.right().saturating_sub(text_x))
}

/// 编辑行续行剩余宽度（从 `P(n)` 左边缘起，测试与诊断用）。
#[cfg(test)]
pub(crate) fn edit_cont_row_width(panel: Rect) -> usize {
    let list = list_rect(panel);
    let cont_x = row_priority_x(list);
    usize::from(list.right().saturating_sub(cont_x))
}

#[cfg(test)]
mod tests;

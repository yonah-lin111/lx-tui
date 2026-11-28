//! 右侧统一容器 `Todo` 面板的鼠标左键按下分派。

use std::time::Instant;

use crossterm::event::MouseEvent;

use crate::app::state::AppState;
use crate::app::update;
use crate::ui;

/// Todo 面板：按视图模式分别命中工具栏、搜索框/行或常规日程控件，最后空白吞掉。
pub(super) fn handle_todo_mouse_down_left(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) {
    let (mut changed, mut focus_on_click) = (false, true);
    if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
        if let Some(button) =
            ui::right_panel::todo::button_at(view.right_panel, state, mouse.column, mouse.row)
        {
            focus_on_click = update::todo_button_enabled(state, button);
            changed = update::apply_todo_button(state, button);
        } else if let Some(char_idx) = ui::right_panel::todo::scope_list::search_char_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) {
            let clicks = crate::app::selection::next_click_count(
                &mut state.selection_click,
                mouse.column,
                mouse.row,
                Instant::now(),
            );
            update::clear_selection(state);
            state
                .todo
                .scope_list
                .search
                .begin_selection_with_clicks(char_idx, clicks);
            state.todo_input_drag = true;
            changed = true;
        } else if let Some(index) = ui::right_panel::todo::scope_list::row_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) && let Some(item) = update::build_todo_scope_rows(state).into_iter().nth(index)
        {
            changed = update::enter_todo_scope(state, item.scope);
        }
    } else if let Some(tab) = ui::right_panel::todo::todo_type_panel_tab_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // `/` 类型面板顶栏 Tab：点击切换分类 Tab。
        changed = update::select_todo_type_tab(state, tab);
    } else if let Some(index) = ui::right_panel::todo::todo_type_panel_row_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // `/` 类型面板：点击候选即采纳，不提交、不关闭编辑。
        changed = update::click_todo_type(state, index);
    } else if ui::right_panel::todo::todo_type_panel_rect(view.right_panel, state)
        .is_some_and(|rect| rect.contains((mouse.column, mouse.row).into()))
    {
        // 面板空白/空态行/滚动条：吞掉点击，避免穿透到底层列表行触发提交。
        changed = true;
    } else if let Some(char_idx) =
        ui::right_panel::todo::edit_input_char_at(view.right_panel, state, mouse.column, mouse.row)
    {
        let clicks = crate::app::selection::next_click_count(
            &mut state.selection_click,
            mouse.column,
            mouse.row,
            Instant::now(),
        );
        update::clear_selection(state);
        if let Some(input) = state.todo.edit_input_mut() {
            input.begin_selection_with_clicks(char_idx, clicks);
            state.todo.sync_type_panel();
            state.todo_input_drag = true;
            changed = true;
        }
    } else if let Some(button) =
        ui::right_panel::todo::button_at(view.right_panel, state, mouse.column, mouse.row)
    {
        focus_on_click = update::todo_button_enabled(state, button);
        changed = update::apply_todo_button(state, button);
    } else if let Some(hit) =
        ui::right_panel::todo::week_strip_hit_at(view.right_panel, state, mouse.column, mouse.row)
    {
        changed = match hit {
            ui::right_panel::todo::WeekStripHit::PrevWeek => update::shift_todo_week(state, -1),
            ui::right_panel::todo::WeekStripHit::NextWeek => update::shift_todo_week(state, 1),
            ui::right_panel::todo::WeekStripHit::PrevDay => update::shift_todo_day(state, -1),
            ui::right_panel::todo::WeekStripHit::NextDay => update::shift_todo_day(state, 1),
            ui::right_panel::todo::WeekStripHit::Day(date) => update::select_todo_date(state, date),
        };
    } else if let Some(hit) =
        ui::right_panel::todo::rollover_hit_at(view.right_panel, state, mouse.column, mouse.row)
    {
        changed = match hit {
            ui::right_panel::todo::RolloverHit::MoveToToday => update::execute_todo_rollover(state),
            ui::right_panel::todo::RolloverHit::Dismiss => update::dismiss_todo_rollover(state),
        };
    } else if let Some(row) =
        ui::right_panel::todo::status_at(view.right_panel, state, mouse.column, mouse.row)
    {
        changed = update::click_todo_status(state, row);
    } else if let Some(display) =
        ui::right_panel::todo::priority_at(view.right_panel, state, mouse.column, mouse.row)
    {
        changed = update::click_todo_priority(state, display);
    } else if let Some(row) =
        ui::right_panel::todo::row_at(view.right_panel, state, mouse.column, mouse.row)
    {
        changed = update::begin_todo_row_press(state, row, Instant::now());
    }
    // 工具栏空白与列表外空白仅聚焦容器；禁用按钮不聚焦。
    if focus_on_click {
        changed |= update::focus_todo_from_click(state);
    }
    if changed {
        *dirty = true;
    }
}

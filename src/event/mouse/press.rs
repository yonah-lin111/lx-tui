//! 鼠标左键按下与右键按下分派：浮层/toast 拦截、控件优先级、工作区与窗格焦点切换。

use std::collections::HashMap;
use std::time::Instant;

use crossterm::event::MouseEvent;

use crate::app::actions::Action;
use crate::app::overlay::Overlay;
use crate::app::state::{AppState, PaneKind};
use crate::app::update;
use crate::config::Config;
use crate::pty::PtySession;
use crate::tiling::{self, PaneId};
use crate::ui;
use crate::ui::right_panel::prompt::geometry::{PromptToolbarButton, prompt_toolbar_button_at};

use super::super::overlay::{
    confirm_close_scrollbar_press, handle_overlay_click, open_right_click_menu,
};
use super::super::paste;
use super::super::session::{Geometry, ensure_workspace_visible, reveal_active_tab, write_to_pane};
use super::hit::{
    apply_block_button, apply_template_button, block_button_at, dismiss_lx_toast_outside,
    handle_agent_scrollbar_press, handle_prompt_recent_scrollbar_press,
    handle_prompt_scrollbar_press, handle_prompt_todo_scrollbar_press, handle_sidebar_press,
    handle_terminal_scrollbar_press, handle_todo_scrollbar_press, handle_workspace_scrollbar_press,
    lx_toast_at, mention_item_at, mention_tab_at, pane_at, pane_boundary_draggable,
    pane_content_inner, panel_item_at, prompt_boundary_hit, prompt_header_at, slash_item_at,
    slash_tab_at, template_button_at,
};
use super::hover::reset_pointer_shape;
use super::wheel::forward_pane_mouse_event;

mod lx;

/// 鼠标左键按下事件处理。
pub(crate) fn handle_mouse_down_left(
    mouse: &MouseEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PtySession>,
    geometry: &Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    let (screen, rects, view) = (&geometry.screen, &geometry.rects, &geometry.view);
    if update::clear_tooltip(state) {
        *dirty = true;
    }
    // 新的一次按下意味着上一轮 Down→Up 已结束：拖出窗口丢失 Up 后残留的手势与滚动条状态在此清空。
    state.prompt_drag = None;
    state.todo_drag = None;
    state.todo_input_drag = false;
    state.todo.scope_list.scroll_drag = None;
    state.drag_autoscroll = None;
    state.connect_scroll_drag = None;
    state.referenced_search_scroll_drag = None;
    state.referenced_menu_scroll_drag = None;
    state.new_agent_scroll_drag = None;
    state.bind_session_scroll_drag = None;
    state.task_scroll_drag = None;
    state.task_list_scroll_drag = None;
    state.task_agents_scroll_drag = None;
    state.task_btw_scroll_drag = None;
    state.prompt_todo_scroll_drag = None;
    state.overlay_input_drag = false;
    match state.overlay.as_mut() {
        Some(Overlay::ConfirmClose(confirm)) => confirm.scroll_drag = None,
        Some(Overlay::MoveTodo(dialog)) => dialog.scroll_drag = None,
        Some(Overlay::OpenClawNotice(dialog)) => dialog.scroll_drag = None,
        Some(Overlay::OpenClawTasks(dialog)) => dialog.scroll_drag = None,
        _ => {}
    }
    state.workspace_history.search_drag = false;
    state.workspace_history.scroll_drag = None;
    state.workspace_history.drag = None;
    state.workspace_history.dragging = false;
    state.workspace_history.drag_moved = false;
    // 全局 toast 绘制在模态浮层之上：盒内点击关闭并消费，盒外点击先关闭再继续处理。
    // 例外：退出请求待确认时点击 [EXIT] 是第二次确认，不能被“点击外部关闭 toast”抢先解除。
    let quit_exit_click = state.overlay.is_none()
        && state.quit_requested_at.is_some()
        && ui::exit_button_at(view, mouse.column, mouse.row);
    if let Some(toast) = ui::toast::rect(state, view, rects, *screen, config)
        && !quit_exit_click
    {
        update::dismiss_toast(state);
        *dirty = true;
        if toast.contains((mouse.column, mouse.row).into()) {
            return;
        }
    }
    if state.overlay.is_some() {
        // `/connect` 模态的滚动条独立于模态点击：命中轨道/thumb 时滚动视口后再走浮层点击。
        if let Some(Overlay::Connect(panel)) = state.overlay.as_ref()
            && let Some(layout) = ui::overlay::connect_layout(*screen, panel)
            && let Some(bar) = layout.scrollbar
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => state.connect_scroll_drag = Some(grab),
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_connect_viewport(state, offset, layout.visible) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        // 引用文件夹搜索弹窗的滚动条独立于模态点击：命中轨道/thumb 时滚动视口后再走浮层点击。
        if let Some(Overlay::ReferencedFolderSearch(search)) = state.overlay.as_ref()
            && let Some(layout) = ui::overlay::referenced_search_layout(*screen, search)
            && let Some(bar) = layout.scrollbar
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => state.referenced_search_scroll_drag = Some(grab),
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_referenced_search_viewport(state, offset, layout.visible()) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        // 引用文件夹目录弹窗滚动条同上：命中轨道/thumb 时滚动视口后再走浮层点击。
        if let Some(Overlay::ReferencedFolderMenu(menu)) = state.overlay.as_ref() {
            let layout = ui::overlay::referenced_menu_layout(*screen, menu);
            if let Some(bar) = layout.scrollbar
                && bar.track.contains((mouse.column, mouse.row).into())
            {
                match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                    Some(grab) => state.referenced_menu_scroll_drag = Some(grab),
                    None => {
                        let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                        if update::set_referenced_menu_viewport(state, offset, layout.visible()) {
                            *dirty = true;
                        }
                    }
                }
                return;
            }
        }
        // 失效工作区确认弹窗的滚动条同上：命中轨道/thumb 时滚动列表视口后再走浮层点击。
        if confirm_close_scrollbar_press(state, *screen, mouse.column, mouse.row) {
            *dirty = true;
            return;
        }
        // New agent 弹窗滚动条：命中轨道/thumb 时滚动视口后再走浮层点击。
        if let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref()
            && let Some(shell) = ui::overlay::new_agent_shell(*screen, dialog.agents.len())
            && let Some(bar) = ui::overlay::new_agent_scrollbar(&shell, dialog)
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => state.new_agent_scroll_drag = Some(grab),
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_new_agent_viewport(state, offset, bar.visible) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        // Bind session 弹窗滚动条：命中轨道/thumb 时滚动视口后再走浮层点击。
        if let Some(Overlay::BindSession(dialog)) = state.overlay.as_ref()
            && let Some(shell) = ui::overlay::bind_session_shell(*screen, dialog.sessions.len())
            && let Some(bar) = ui::overlay::bind_session_scrollbar(&shell, dialog)
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => state.bind_session_scroll_drag = Some(grab),
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_bind_session_viewport(state, offset, bar.visible) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        // Move todo 弹窗滚动条：命中轨道/thumb 时滚动视口后再走浮层点击。
        if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref()
            && let Some(shell) = ui::overlay::move_todo_shell(*screen, dialog)
            && let Some(bar) = ui::overlay::move_todo_scrollbar(&shell, dialog)
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => {
                    if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() {
                        dialog.scroll_drag = Some(grab);
                    }
                }
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_move_todo_viewport(state, offset, bar.visible) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        // OpenClaw Notice 模态滚动条：点 thumb 只登记抓取偏移（不跳变），轨道点击定位视口。
        if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref()
            && let Some(layout) = ui::overlay::compute_notice_layout(
                *screen,
                &state.openclaw_notices,
                dialog,
                ui::main_content::lx::current_epoch_ms(),
            )
            && let Some(bar) = layout.scrollbar
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => {
                    if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() {
                        dialog.scroll_drag = Some(grab);
                    }
                    *dirty = true;
                }
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_openclaw_notice_scroll(state, offset, layout.max_scroll) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        // OpenClaw Tasks 模态滚动条：与 Notice 同一套 thumb 抓取/轨道定位语义。
        if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref()
            && let Some(layout) = ui::overlay::compute_tasks_layout(
                *screen,
                state,
                dialog,
                ui::main_content::lx::current_epoch_ms(),
            )
            && let Some(bar) = layout.scrollbar
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => {
                    if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_mut() {
                        dialog.scroll_drag = Some(grab);
                    }
                    *dirty = true;
                }
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_openclaw_tasks_scroll(state, offset, layout.max_scroll) {
                        *dirty = true;
                    }
                }
            }
            return;
        }
        let was_menu = matches!(state.overlay, Some(Overlay::Menu(_)));
        let menu_item_clicked = if let Some(Overlay::Menu(menu)) = state.overlay.as_ref() {
            let layout = ui::overlay::menu_layout(state, *screen, menu);
            ui::widgets::menu::item_at(&layout, mouse.column, mouse.row).is_some()
        } else {
            false
        };
        let was_new_ws = matches!(
            state.overlay,
            Some(Overlay::NewWorkspace(_) | Overlay::TrustWorkspace(_))
        );
        if let Some((pane, bytes)) = handle_overlay_click(state, *screen, mouse.column, mouse.row) {
            write_to_pane(sessions, pane, &bytes);
            update::reset_pane_scroll(state, pane);
        }
        let menu_stays_open = matches!(state.overlay, Some(Overlay::Menu(_)));
        if (menu_item_clicked && !menu_stays_open) || was_new_ws {
            ensure_workspace_visible(state, view);
            reveal_active_tab(state, view);
        } else if !was_menu {
            reveal_active_tab(state, view);
        }
        *dirty = true;
        return;
    }
    // 点击落在底部 Todo 栏之外：立即清除其正文选区（编辑区、终端、侧栏、标签栏等一律适用）。
    if state.prompt_todo_selection.is_some()
        && !ui::right_panel::prompt::frame::prompt_todo_contains(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        )
    {
        state.prompt_todo_selection = None;
        *dirty = true;
    }
    // 紧凑顶部栏：左右按钮切换全屏侧栏；中间 tab 条交给下方原 tab 命中逻辑。
    if view.compact
        && view
            .compact_header
            .contains((mouse.column, mouse.row).into())
    {
        if ui::widgets::compact_header::left_at(view, mouse.column, mouse.row) {
            update::toggle_compact_left(state);
            *dirty = true;
            return;
        }
        if ui::widgets::compact_header::right_at(view, mouse.column, mouse.row) {
            update::toggle_compact_right(state);
            *dirty = true;
            return;
        }
        if !view.tab_bar.contains((mouse.column, mouse.row).into()) {
            return;
        }
    }
    // lx 页自己的 toast 盒：点击盒内关闭并消费点击，点击盒外关闭后继续处理本次点击。
    if let Some((pane, _toast)) = lx_toast_at(rects, state, mouse.column, mouse.row) {
        update::dismiss_lx_toast(state, pane);
        *dirty = true;
        return;
    }
    if dismiss_lx_toast_outside(rects, state, mouse.column, mouse.row) {
        *dirty = true;
    }
    if ui::exit_button_at(view, mouse.column, mouse.row) {
        update::apply(Action::RequestQuit, state);
        *dirty = true;
        return;
    }
    let tab_bar = ui::tab_bar::layout(view, state.active_workspace(), state.tab_scroll);
    if tab_bar
        .scroll_left
        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
    {
        if update::scroll_tab_bar(state, -1, tab_bar.max_scroll) {
            *dirty = true;
        }
        return;
    }
    if tab_bar
        .scroll_right
        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
    {
        if update::scroll_tab_bar(state, 1, tab_bar.max_scroll) {
            *dirty = true;
        }
        return;
    }
    if let Some(index) = ui::tab_bar::tab_at(&tab_bar, mouse.column, mouse.row) {
        update::switch_tab(state, index);
        reveal_active_tab(state, view);
        *dirty = true;
        return;
    }
    if tab_bar
        .add
        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
    {
        update::create_tab(state);
        reveal_active_tab(state, view);
        *dirty = true;
        return;
    }
    // 紧凑顶部栏的 tab strip 到此已处理完 tab/加号/滚动按钮：其余空白吞掉，
    // 不能继续穿透到底下的窗格。
    if view.compact && view.tab_bar.contains((mouse.column, mouse.row).into()) {
        return;
    }
    if ui::web_button_at(view, state, mouse.column, mouse.row) {
        state.web_open_requested = true;
        *dirty = true;
        return;
    }
    if ui::prompt_pin_at(view, state, mouse.column, mouse.row) {
        update::toggle_prompt_pin(state);
        *dirty = true;
        return;
    }
    if let Some(target) =
        ui::collapse_button_at(view, state.agents_collapsed, mouse.column, mouse.row)
    {
        let action = match target {
            ui::CollapseTarget::Sidebar => Action::ToggleSidebar,
            ui::CollapseTarget::Prompt => Action::TogglePrompt,
            ui::CollapseTarget::Panes => Action::TogglePanes,
            ui::CollapseTarget::Agents => Action::ToggleAgents,
        };
        update::apply(action, state);
        let mut pointer_reset = update::set_prompt_hover(state, false);
        pointer_reset |= update::set_sidebar_hover(state, false);
        if pointer_reset {
            reset_pointer_shape();
        }
        *dirty = true;
    } else if !view.compact && ui::left_panel_boundary_at(view, mouse.column, mouse.row) {
        update::begin_sidebar_resize(state);
        *dirty = true;
    } else if handle_workspace_scrollbar_press(state, view, mouse.column, mouse.row)
        || handle_prompt_scrollbar_press(state, view, mouse.column, mouse.row)
        || handle_prompt_recent_scrollbar_press(state, view, mouse.column, mouse.row)
        || handle_prompt_todo_scrollbar_press(state, view, mouse.column, mouse.row)
        || handle_todo_scrollbar_press(state, view, mouse.column, mouse.row)
        || handle_agent_scrollbar_press(state, view, mouse.column, mouse.row)
    {
        *dirty = true;
    } else if handle_sidebar_press(state, view, mouse.column, mouse.row, dirty) {
    } else if !view.compact && ui::swap_button_at(view, mouse.column, mouse.row) {
        // 交换按钮是控件：命中优先于分割线拖拽与面板点击；
        // 宽度按位置模型重置：右列取侧栏默认宽、左列占其余。
        let available = view
            .main_content
            .width
            .saturating_add(view.right_panel.width);
        let side = ui::layout::side_width(available, config.min_pane_width);
        update::swap_prompt_side(state, available, side);
        *dirty = true;
    } else if !view.compact
        && tiling::resize_boundary_at(rects, mouse.column, mouse.row)
            .is_some_and(|hit| prompt_boundary_hit(state, hit))
    {
        update::begin_prompt_resize(state);
        *dirty = true;
    } else if (!state.prompt_collapsed || (view.compact && view.right_panel.width > 0))
        && let Some(tab) = ui::right_panel::tab_at(view.right_panel, mouse.column, mouse.row)
    {
        if update::select_right_tab(state, tab) {
            *dirty = true;
        }
    } else if (!state.prompt_collapsed || (view.compact && view.right_panel.width > 0))
        && ui::right_panel::tab_row_at(view.right_panel, mouse.column, mouse.row)
    {
        // 顶边框 tab 之外的空白属于容器控件区：吞掉，不聚焦编辑器。
        // Todo 面板例外：点容器任意位置都应让容器进入选中态（用户口径）。
        if state.right_tab == crate::app::state::RightTab::Todo
            && update::focus_todo_from_click(state)
        {
            *dirty = true;
        }
    } else if state.right_tab == crate::app::state::RightTab::Todo
        && (!state.prompt_collapsed || view.compact)
        && view.right_panel.contains((mouse.column, mouse.row).into())
    {
        // Todo 面板：按视图模式分别命中工具栏、搜索框/行或常规日程控件，最后空白吞掉。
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
            ) && let Some(item) =
                update::build_todo_scope_rows(state).into_iter().nth(index)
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
        } else if let Some(char_idx) = ui::right_panel::todo::edit_input_char_at(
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
        } else if let Some(hit) = ui::right_panel::todo::week_strip_hit_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) {
            changed = match hit {
                ui::right_panel::todo::WeekStripHit::PrevWeek => update::shift_todo_week(state, -1),
                ui::right_panel::todo::WeekStripHit::NextWeek => update::shift_todo_week(state, 1),
                ui::right_panel::todo::WeekStripHit::PrevDay => update::shift_todo_day(state, -1),
                ui::right_panel::todo::WeekStripHit::NextDay => update::shift_todo_day(state, 1),
                ui::right_panel::todo::WeekStripHit::Day(date) => {
                    update::select_todo_date(state, date)
                }
            };
        } else if let Some(hit) =
            ui::right_panel::todo::rollover_hit_at(view.right_panel, state, mouse.column, mouse.row)
        {
            changed = match hit {
                ui::right_panel::todo::RolloverHit::MoveToToday => {
                    update::execute_todo_rollover(state)
                }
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
    } else if !update::prompt_panel_active(state)
        && view.right_panel.contains((mouse.column, mouse.row).into())
    {
        // 折叠态容器：一律吞掉，不聚焦、不穿透到窗格。
    } else if ui::right_panel::prompt::frame::prompt_todo_collapse_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 底部固定 Todo 栏 `[▼]`/`[▲]` 折叠按钮：折叠或展开底部 Todo 栏。
        update::toggle_prompt_todo_collapsed(state);
        *dirty = true;
    } else if ui::right_panel::prompt::frame::prompt_todo_jump_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 底部固定 Todo 栏 `[↗]`：跳至 Todo 标签页并选中绑定条目。
        update::jump_to_current_page_bound_todo(state);
        *dirty = true;
    } else if ui::right_panel::prompt::frame::prompt_todo_unbind_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 底部固定 Todo 栏 `[✕]`：立即解除当前页的 Todo 绑定（复用 `/removeTodo` 路径）。
        if update::set_current_page_todo_binding(state, None) {
            *dirty = true;
        }
    } else if ui::right_panel::prompt::frame::prompt_todo_body_rect(view.right_panel, state)
        .is_some_and(|rect| rect.contains((mouse.column, mouse.row).into()))
    {
        // 底部固定 Todo 栏正文：支持单击逐字拖选、双击选词与三击选逻辑行（松开保留高亮，绝不跳转）；
        // 同时聚焦 Prompt 容器，确保后续 Ctrl/Cmd+C 路由到 Routed::Copy 而非穿透到终端。
        update::focus_prompt(state);
        let clicks = crate::app::selection::next_click_count(
            &mut state.selection_click,
            mouse.column,
            mouse.row,
            Instant::now(),
        );
        let unit = crate::app::selection::SelectionUnit::from_clicks(clicks);
        if let Some((start, end)) = ui::right_panel::prompt::frame::prompt_todo_unit_range(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
            unit,
        ) {
            update::clear_selection(state);
            update::begin_prompt_todo_selection_range(state, start, end, unit);
        } else {
            // 连接符/空白边距等不可选位置：清除残留选区，绝不留下空壳选区。
            update::clear_selection(state);
        }
        *dirty = true;
    } else if ui::right_panel::prompt::frame::prompt_todo_contains(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 底部固定 Todo 栏分割线/失效占位/滚动条槽：吞掉点击，不穿透上方区域，并清除残留选区。
        if update::has_visible_selection(state) || state.prompt_todo_selection.is_some() {
            update::clear_selection(state);
            *dirty = true;
        }
    } else if ui::right_panel::prompt::frame::prompt_recent_close_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 抽屉右上角关闭按钮：优先于上方编辑器控件，收起抽屉并交还键盘焦点。
        update::close_prompt_recent(state);
        *dirty = true;
    } else if let Some(index) = ui::right_panel::prompt::frame::prompt_recent_row_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 最近页面抽屉条目：单击打开对应条目 + 页，随后收起抽屉。
        update::open_recent_page(state, index);
        *dirty = true;
    } else if ui::right_panel::prompt::frame::prompt_recent_contains(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        // 抽屉分割线/空态/滚动条槽：吞掉点击，绝不穿透到被遮住的正文或块按钮。
    } else if let Some(index) = paste::paste_item_at(state, view, mouse.column, mouse.row) {
        update::select_paste(state, index);
        *dirty = true;
    } else if let Some(index) = paste::refer_item_at(state, view, mouse.column, mouse.row) {
        update::select_refer(state, index);
        *dirty = true;
    } else if let Some(tab) = mention_tab_at(state, view, mouse.column, mouse.row) {
        update::switch_mention_tab(state, tab);
        *dirty = true;
    } else if let Some(index) = mention_item_at(state, view, mouse.column, mouse.row) {
        update::select_mention(state, index);
        *dirty = true;
    } else if let Some(tab) = slash_tab_at(state, view, mouse.column, mouse.row) {
        update::switch_todo_chooser_tab(state, tab);
        *dirty = true;
    } else if let Some(index) = slash_item_at(state, view, mouse.column, mouse.row) {
        update::select_slash(state, index);
        *dirty = true;
    } else if let Some(index) = panel_item_at(state, view, mouse.column, mouse.row) {
        update::select_panel(state, index);
        *dirty = true;
    } else if super::hit::prompt_command_panel_contains(state, view, mouse.column, mouse.row) {
        // 浮层边界拦截：点击落在 Prompt 已打开命令面板的非条目区域（顶底边框、标题行、
        // 呼吸空白行、底栏快捷键提示、空状态占位行或滚动条列）时直接吞掉，
        // 绝不穿透触发底层模板/补充块按钮或移动编辑器正文光标。
        update::focus_prompt(state);
        *dirty = true;
    } else if let Some(hit) = template_button_at(state, view, mouse.column, mouse.row) {
        apply_template_button(state, hit);
        *dirty = true;
    } else if let Some(hit) = block_button_at(state, view, mouse.column, mouse.row) {
        apply_block_button(state, hit);
        *dirty = true;
    } else if !state.prompt_collapsed
        && let Some(button) = prompt_toolbar_button_at(
            view.right_panel,
            mouse.column,
            mouse.row,
            state.prompt_owner().prompt_panel.mode,
            prompt_counter(state).as_deref(),
        )
    {
        // 工具栏按钮是控件：执行动作，不抢焦点、不移动文本光标。
        let editor_view =
            state.prompt_owner().prompt_panel.mode == crate::app::prompt::PromptMode::Editor;
        match button {
            PromptToolbarButton::Mode => {
                update::toggle_prompt_panel_mode(state);
            }
            PromptToolbarButton::Recent => {
                update::toggle_prompt_recent(state);
                if update::prompt_recent_open(state)
                    && !ui::right_panel::prompt::frame::prompt_recent_visible(
                        view.right_panel,
                        state,
                    )
                {
                    update::close_prompt_recent(state);
                }
            }
            PromptToolbarButton::TempPrompt => {
                update::open_temp_prompt(state);
            }
            PromptToolbarButton::Folders => {
                update::open_referenced_folder_menu(state, (mouse.column, mouse.row));
            }
            PromptToolbarButton::Undo if editor_view => _ = update::undo_prompt_editor(state),
            PromptToolbarButton::Redo if editor_view => _ = update::redo_prompt_editor(state),
            PromptToolbarButton::Save if editor_view => {
                update::save_prompt_now(state);
            }
            _ => {}
        }
        *dirty = true;
    } else if !state.prompt_collapsed
        && ui::right_panel::prompt::frame::prompt_status_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        )
        .is_some()
    {
        // 标题行的状态标签是控件：循环本页模板块状态，不移动正文光标。
        update::focus_prompt(state);
        update::clear_selection(state);
        update::cycle_page_template_status(state);
        *dirty = true;
    } else if let Some(control) = (!state.prompt_collapsed)
        .then(|| {
            ui::right_panel::prompt::frame::prompt_page_control_at(
                view.right_panel,
                state,
                mouse.column,
                mouse.row,
            )
        })
        .flatten()
    {
        // 工具栏页控件是控件：不移动正文光标；命中后仍把焦点交给编辑器。
        update::focus_prompt(state);
        match control {
            ui::right_panel::prompt::PageControl::Prev => {
                update::switch_prompt_page(state, -1);
            }
            ui::right_panel::prompt::PageControl::Next => {
                update::switch_prompt_page(state, 1);
            }
            ui::right_panel::prompt::PageControl::Counter => {
                update::toggle_prompt_pages(state);
            }
        }
        *dirty = true;
    } else if !state.prompt_collapsed
        && ui::right_panel::prompt::frame::prompt_title_at(
            view.right_panel,
            mouse.column,
            mouse.row,
        )
    {
        // 标题行是控件区：点条目名/空白只把焦点交给编辑器，不移动正文光标。
        update::focus_prompt(state);
        *dirty = true;
    } else if !state.prompt_collapsed && prompt_header_at(view.right_panel, mouse.column, mouse.row)
    {
        // 工具栏与分割线的空白区域吞掉点击：不聚焦文本视口、不移动文本光标。
    } else if let Some(hit) = tiling::resize_boundary_at(rects, mouse.column, mouse.row)
        .filter(|hit| pane_boundary_draggable(state, *hit))
    {
        update::begin_pane_resize(state, hit);
        *dirty = true;
    } else if let Some((pane, inner)) = pane_at(state, rects, mouse.column, mouse.row) {
        let inner = pane_content_inner(state, view, pane, inner);
        // 内容区可能为零（prompt 面板不可交互时 `pane_content_inner` 返回零矩形）：
        // 先判空再换算坐标，避免拿屏幕坐标当内容坐标去定位光标/建选区。
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let row = mouse.row - inner.y;
        let col = mouse.column - inner.x;
        if pane == state.prompt.id() {
            update::focus_prompt(state);
            if state.prompt.paste_panel().is_some() || state.prompt.text_paste_panel().is_some() {
                // 粘贴面板打开时点击编辑区：关闭面板且不穿透、不移动光标。
                state.prompt.paste_cancel();
                state.prompt.text_paste_cancel();
            } else if update::prompt_tree_mode(state) {
                // 顶部搜索框：单击/双击/三击与拖拽选中文本。
                let search_hit = ui::right_panel::prompt::tree::search_char_at(
                    inner,
                    &state.prompt_owner().prompt_panel,
                    mouse.column,
                    mouse.row,
                );
                if let Some(char_idx) = search_hit {
                    let clicks = crate::app::selection::next_click_count(
                        &mut state.selection_click,
                        mouse.column,
                        mouse.row,
                        Instant::now(),
                    );
                    update::clear_selection(state);
                    let workspace = state.prompt_workspace();
                    if let Some(ws) = state.workspaces.get_mut(workspace) {
                        ws.prompt_panel
                            .search
                            .begin_selection_with_clicks(char_idx, clicks);
                    }
                    state.prompt_search_drag = true;
                } else {
                    // 树视图：按下只选中并登记拖拽起点；折叠/展开与双击判定推迟到松开。
                    let hit = ui::right_panel::prompt::tree::row_at(
                        inner,
                        &state.prompt_owner().prompt_panel,
                        mouse.column,
                        mouse.row,
                    );
                    if let Some(index) = hit {
                        update::begin_prompt_drag(state, index);
                    }
                }
            } else if update::prompt_pages_mode(state) {
                // 顶部搜索框：单击/双击/三击与拖拽选中文本。
                let search_hit = ui::right_panel::prompt::pages::search_char_at(
                    inner,
                    &state.prompt_owner().prompt_panel,
                    mouse.column,
                    mouse.row,
                );
                if let Some(char_idx) = search_hit {
                    let clicks = crate::app::selection::next_click_count(
                        &mut state.selection_click,
                        mouse.column,
                        mouse.row,
                        Instant::now(),
                    );
                    update::clear_selection(state);
                    let workspace = state.prompt_workspace();
                    if let Some(ws) = state.workspaces.get_mut(workspace) {
                        ws.prompt_panel
                            .pages_view
                            .search
                            .begin_selection_with_clicks(char_idx, clicks);
                    }
                    state.prompt_search_drag = true;
                } else {
                    // 页列表视图：单击选中，400ms 内双击同一行打开该页（不支持拖拽）。
                    let hit = ui::right_panel::prompt::pages::page_row_at(
                        inner,
                        &state.prompt_owner().prompt_panel,
                        mouse.column,
                        mouse.row,
                    );
                    if let Some(index) = hit {
                        let now = Instant::now();
                        update::select_page_row(state, index);
                        if update::page_row_double_click(state, index, now) {
                            update::open_selected_page(state);
                        }
                    }
                }
            } else {
                // 底部虚拟空占位只聚焦编辑器，不把光标移到不存在的文本行。
                if !state.prompt.row_in_padding(row) {
                    if let Some(hit) = state.prompt.paste_hit_at(row, col) {
                        if !hit.expanded {
                            state.selection_click = None;
                            update::clear_selection(state);
                            state.prompt.toggle_paste(hit.id, hit.occurrence);
                        } else {
                            let clicks = crate::app::selection::next_click_count(
                                &mut state.selection_click,
                                mouse.column,
                                mouse.row,
                                Instant::now(),
                            );
                            update::clear_selection(state);
                            state.prompt.begin_preview_selection(row, col, clicks);
                        }
                    } else {
                        let clicks = crate::app::selection::next_click_count(
                            &mut state.selection_click,
                            mouse.column,
                            mouse.row,
                            Instant::now(),
                        );
                        if clicks == 1 {
                            update::place_prompt_cursor(state, row, col);
                        }
                        update::begin_selection_with_clicks(state, pane, row, col, clicks);
                    }
                }
            }
            *dirty = true;
        } else if state.is_lx_pane(pane) {
            lx::handle_lx_pane_mouse_down_left(mouse, state, pane, inner, cache, dirty);
        } else if matches!(
            state.pane_anywhere(pane).map(|pane| pane.kind),
            Some(PaneKind::Terminal)
        ) {
            if handle_terminal_scrollbar_press(state, pane, inner, mouse.column, mouse.row) {
                // 滚动条按下先于焦点与选区：thumb 拖拽，轨道点击跳转。
                *dirty = true;
            } else {
                update::focus_pane(state, pane);
                // 应用在鼠标上报模式时按键归它自己（对齐 herdr）：转发并按它的
                // 选区逻辑处理，不启动本地选区。
                if forward_pane_mouse_event(state, sessions, pane, inner, mouse) {
                    update::clear_selection(state);
                } else {
                    let clicks = crate::app::selection::next_click_count(
                        &mut state.selection_click,
                        mouse.column,
                        mouse.row,
                        Instant::now(),
                    );
                    update::begin_terminal_selection_with_clicks(state, pane, row, col, clicks);
                }
                *dirty = true;
            }
        } else {
            update::clear_selection(state);
        }
    } else {
        update::clear_selection(state);
    }
}

/// 当前页计数字符串（`n/m`）；无页信息时为 None。
fn prompt_counter(state: &AppState) -> Option<String> {
    ui::right_panel::prompt::frame::prompt_page_header(state)
        .map(|page| ui::text::page_counter(page.current, page.total))
}

/// 鼠标右键按下事件处理。
pub(crate) fn handle_mouse_down_right(
    mouse: &MouseEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PtySession>,
    geometry: &Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    let Geometry { rects, view, .. } = geometry;
    let mut canceled_drag = state.todo_drag.take().is_some()
        | state.prompt_drag.take().is_some()
        | state.prompt_todo_scroll_drag.take().is_some()
        | state.workspace_drag.take().is_some()
        | state.workspace_history.drag.take().is_some()
        | state.drag_autoscroll.take().is_some()
        | state.selection_autoscroll.take().is_some()
        | state.lx_selection_autoscroll.take().is_some();
    if let Some(sel) = state
        .prompt_todo_selection
        .as_mut()
        .filter(|sel| sel.is_dragging())
    {
        if sel.range().is_some() {
            sel.finish();
        } else {
            state.prompt_todo_selection = None;
        }
        canceled_drag = true;
    }
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    state.workspace_history.dragging = false;
    state.workspace_history.drag_moved = false;
    if canceled_drag {
        *dirty = true;
    }
    // macOS 部分终端/触控板会将 `Ctrl + 左键点击` 映射为带 CONTROL 修饰键的右键事件：
    // 若落在 lx 聊天区的超链接或 AI Web 生图目标上，直接按 `Ctrl + 点击` 打开，不弹右键菜单。
    if lx::handle_lx_ctrl_right_click(mouse, state, geometry, config, cache, dirty) {
        return;
    }
    if lx::forward_nested_lx_right_click(mouse, state, sessions, rects, dirty) {
        return;
    }
    // 菜单打开时右键不穿透：标签、工作区项或窗格上改挂菜单，其余位置关闭。
    if matches!(state.overlay, Some(Overlay::Menu(_))) {
        if open_right_click_menu(state, rects, view, mouse.column, mouse.row) {
            // 右键落点位于菜单容器内：初始显示悬停反馈。
            state.menu_hover = true;
        } else {
            update::close_overlay(state);
        }
        *dirty = true;
        return;
    }
    // 重命名与关闭确认期间右键吞掉，不替换模态。
    if state.overlay.is_some() {
        return;
    }
    if open_right_click_menu(state, rects, view, mouse.column, mouse.row) {
        // 右键落点位于菜单容器内：初始显示悬停反馈。
        state.menu_hover = true;
        *dirty = true;
    }
}

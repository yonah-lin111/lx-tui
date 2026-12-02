//! 右侧统一容器 `Docs` 面板的鼠标左键按下分派。

use std::time::Instant;

use crossterm::event::MouseEvent;

use crate::app::docs::DocsMode;
use crate::app::state::AppState;
use crate::app::update;
use crate::ui;
use crate::ui::right_panel::docs::geometry::DocsToolbarButton;

/// Docs 面板左键按下处理：滚动条 → 命令浮层 → 工具栏 → 标题/表头 → 树搜索/树行 → 编辑区选区与光标。
pub(super) fn handle_docs_mouse_down_left(
    mouse: &MouseEvent,
    state: &mut AppState,
    view: &ui::layout::ViewLayout,
    dirty: &mut bool,
) {
    if super::super::docs::handle_docs_scrollbar_press(state, view, mouse.column, mouse.row) {
        *dirty = true;
        return;
    }
    if state.docs_panel.mode == DocsMode::Editor {
        let main = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
        if let Some(index) =
            ui::right_panel::prompt::paste_item_at(&state.docs, main, mouse.column, mouse.row)
        {
            update::select_docs_paste(state, index);
            update::focus_docs(state);
            *dirty = true;
            return;
        }
        if let Some(tab) =
            ui::right_panel::prompt::mention_tab_at(&state.docs, main, mouse.column, mouse.row)
        {
            update::switch_docs_mention_tab(state, tab);
            update::focus_docs(state);
            *dirty = true;
            return;
        }
        if let Some(index) =
            ui::right_panel::prompt::mention_item_at(&state.docs, main, mouse.column, mouse.row)
        {
            update::select_docs_mention(state, index);
            update::focus_docs(state);
            *dirty = true;
            return;
        }
        if let Some(index) =
            ui::right_panel::prompt::refer_item_at(&state.docs, main, mouse.column, mouse.row)
        {
            update::select_docs_refer(state, index);
            update::focus_docs(state);
            *dirty = true;
            return;
        }
        if let Some(index) =
            ui::right_panel::prompt::slash_item_at(&state.docs, main, mouse.column, mouse.row)
        {
            update::select_docs_slash(state, index);
            update::focus_docs(state);
            *dirty = true;
            return;
        }
        if let Some(index) =
            ui::right_panel::prompt::panel_item_at(&state.docs, main, mouse.column, mouse.row)
        {
            update::select_docs_panel(state, index);
            update::focus_docs(state);
            *dirty = true;
            return;
        }
        if ui::right_panel::docs::frame::docs_command_panel_contains(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        ) {
            update::focus_docs(state);
            *dirty = true;
            return;
        }
    }
    if let Some(button) = ui::right_panel::docs::frame::docs_toolbar_button_at(
        view.right_panel,
        state,
        mouse.column,
        mouse.row,
    ) {
        update::focus_docs(state);
        match button {
            DocsToolbarButton::Mode => {
                update::toggle_docs_panel_mode(state);
            }
            DocsToolbarButton::New => {
                update::open_new_doc(state, None, true);
            }
            DocsToolbarButton::Undo => {
                update::undo_docs_editor(state);
            }
            DocsToolbarButton::Redo => {
                update::redo_docs_editor(state);
            }
            DocsToolbarButton::Folders => {
                update::open_referenced_folder_menu(state, (mouse.column, mouse.row));
            }
            DocsToolbarButton::Save => {
                update::save_docs_now(state);
            }
        }
        *dirty = true;
        return;
    }
    if ui::right_panel::docs::frame::docs_title_at(view.right_panel, mouse.column, mouse.row)
        || super::super::hit::prompt_header_at(view.right_panel, mouse.column, mouse.row)
    {
        update::focus_docs(state);
        *dirty = true;
        return;
    }

    update::focus_docs(state);
    let main = ui::right_panel::docs::frame::docs_main_rect(view.right_panel, state);
    if !main.contains((mouse.column, mouse.row).into()) {
        *dirty = true;
        return;
    }
    match state.docs_panel.mode {
        DocsMode::Tree => {
            if let Some(char_idx) = ui::right_panel::docs::tree::search_char_at(
                main,
                &state.docs_panel,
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
                    .docs_panel
                    .search
                    .begin_selection_with_clicks(char_idx, clicks);
                state.docs_search_drag = true;
            } else if let Some(index) = ui::right_panel::docs::tree::row_at(
                main,
                &state.docs_panel,
                mouse.column,
                mouse.row,
            ) {
                update::begin_docs_drag(state, index);
            }
        }
        DocsMode::Editor => {
            if state.docs_panel.editing.is_some() {
                if state.docs.paste_panel().is_some() || state.docs.text_paste_panel().is_some() {
                    state.docs.paste_cancel();
                    state.docs.text_paste_cancel();
                } else {
                    let row = mouse.row - main.y;
                    let col = mouse.column - main.x;
                    if !state.docs.row_in_padding(row) {
                        if let Some(hit) = state.docs.paste_hit_at(row, col) {
                            if !hit.expanded {
                                state.selection_click = None;
                                update::clear_selection(state);
                                state.docs.toggle_paste(hit.id, hit.occurrence);
                            } else {
                                let clicks = crate::app::selection::next_click_count(
                                    &mut state.selection_click,
                                    mouse.column,
                                    mouse.row,
                                    Instant::now(),
                                );
                                update::clear_selection(state);
                                state.docs.begin_preview_selection(row, col, clicks);
                            }
                        } else {
                            let clicks = crate::app::selection::next_click_count(
                                &mut state.selection_click,
                                mouse.column,
                                mouse.row,
                                Instant::now(),
                            );
                            if clicks == 1 {
                                update::place_docs_cursor(state, row, col);
                            }
                            update::begin_selection_with_clicks(
                                state,
                                state.docs.id(),
                                row,
                                col,
                                clicks,
                            );
                        }
                    }
                }
            }
        }
    }
    *dirty = true;
}

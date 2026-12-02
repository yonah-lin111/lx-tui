//! 右侧容器 `Docs` 面板渲染入口：工具栏、标题行、树视图 / 实时 Markdown 编辑视图、滚动条与硬件光标。

pub mod frame;
pub mod geometry;
pub mod tree;

#[cfg(test)]
mod tests;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::docs::DocsMode;
use crate::app::state::AppState;
use crate::app::update::can_return_to_docs_editor;
use crate::ui::right_panel::prompt::{render_rule, render_with_paste_items};
use crate::ui::{style, text, widgets};

use self::geometry::{
    DocsToolbarButton, docs_text_rect, docs_title_row_rect, docs_toolbar_button_rect_with_options,
    docs_toolbar_rect,
};

/// Docs 面板体渲染入口；返回聚焦态下的硬件光标坐标。
pub(crate) fn render_body(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let focused = state.docs_focused();
    let mode = state.docs_panel.mode;
    render_header(area, frame.buffer_mut(), state, focused, mode);
    if let Some(title_row) = docs_title_row_rect(area) {
        render_title_row(frame.buffer_mut(), title_row, state, mode);
    }
    let text_area = docs_text_rect(area);
    let tree_cursor = match mode {
        DocsMode::Tree => tree::render(
            text_area,
            frame.buffer_mut(),
            &state.docs_panel,
            focused,
            state.docs_hover,
            state.docs_drag.filter(|drag| drag.dragging),
        ),
        DocsMode::Editor => {
            render_with_paste_items(
                text_area,
                frame.buffer_mut(),
                &state.docs,
                state.selection_for(state.docs.id()),
                &state.paste_config.custom_items,
            );
            None
        }
    };
    if let Some(scrollbar) = frame::docs_scrollbar_for(area, state) {
        widgets::scrollbar::render(frame, &scrollbar);
    }
    match mode {
        DocsMode::Tree => focused.then_some(tree_cursor).flatten(),
        DocsMode::Editor => {
            if text_area.width == 0 || text_area.height == 0 {
                return None;
            }
            let (row, col) = focused.then(|| state.docs.cursor_cell()).flatten()?;
            Some((
                text_area.x + col.min(text_area.width.saturating_sub(1)),
                text_area.y + row.min(text_area.height.saturating_sub(1)),
            ))
        }
    }
}

fn render_header(panel: Rect, buf: &mut Buffer, state: &AppState, focused: bool, mode: DocsMode) {
    let Some(header) = docs_toolbar_rect(panel) else {
        return;
    };
    render_rule(panel, header.y + 1, buf, focused);
    let buttons: &[(DocsToolbarButton, &str, ratatui::style::Style)] = match mode {
        DocsMode::Tree => &[
            (
                DocsToolbarButton::Mode,
                text::PROMPT_MODE_EDIT_LABEL,
                if can_return_to_docs_editor(state) {
                    style::accent()
                } else {
                    style::muted()
                },
            ),
            (
                DocsToolbarButton::New,
                text::DOCS_NEW_BUTTON_LABEL,
                style::accent(),
            ),
        ],
        DocsMode::Editor => &[
            (
                DocsToolbarButton::Mode,
                text::PROMPT_MODE_LIST_LABEL,
                style::accent(),
            ),
            (
                DocsToolbarButton::Undo,
                text::PROMPT_UNDO_LABEL,
                if state.docs.can_undo() {
                    style::accent()
                } else {
                    style::muted()
                },
            ),
            (
                DocsToolbarButton::Redo,
                text::PROMPT_REDO_LABEL,
                if state.docs.can_redo() {
                    style::accent()
                } else {
                    style::muted()
                },
            ),
            (
                DocsToolbarButton::Folders,
                text::PROMPT_FOLDERS_LABEL,
                style::accent(),
            ),
            (
                DocsToolbarButton::Save,
                text::PROMPT_SAVE_DOT,
                style::status_dot(state.docs.is_saved()),
            ),
        ],
    };
    let show_ref_dir = !state.active_workspace().is_remote();
    for &(button, label, btn_style) in buttons {
        let Some(rect) = docs_toolbar_button_rect_with_options(panel, button, mode, show_ref_dir)
        else {
            continue;
        };
        for x in rect.x..rect.right() {
            let Some(cell) = buf.cell_mut((x, rect.y)) else {
                break;
            };
            cell.reset();
            cell.set_char(' ');
            cell.set_style(btn_style);
        }
        buf.set_stringn(rect.x, rect.y, label, usize::from(rect.width), btn_style);
    }
}

fn render_title_row(buf: &mut Buffer, area: Rect, state: &AppState, mode: DocsMode) {
    if mode != DocsMode::Editor || area.width <= 2 {
        return;
    }
    let Some(doc_id) = state.docs_panel.editing else {
        return;
    };
    let Some(path) = state.docs_panel.tree.doc_path(doc_id) else {
        return;
    };
    let start_x = area.x.saturating_add(1);
    let max_width = usize::from(area.width.saturating_sub(2));
    if max_width == 0 || path.is_empty() {
        return;
    }
    let clipped = text::truncate_left_to_width(&path, max_width);
    buf.set_stringn(
        start_x,
        area.y,
        &clipped,
        clipped.width(),
        style::border_title(),
    );
}

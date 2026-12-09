//! Docs 编辑器按键命令分派、命令面板路由与选区坐标辅助。

use crate::app::actions::EditorCommand;
use crate::app::selection::SelectionUnit;
use crate::app::state::AppState;
use crate::app::update::selection::clear_selection;

use super::sync_docs_mention_root;
use super::toggle_docs_panel_mode;
use super::tree_view::{
    activate_docs_row, apply_docs_search, docs_tree_visible_rows, move_docs_selection,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelRoute {
    Unhandled,
    Handled,
}

/// Docs 粘贴文本入口（无选区或选中状态替换，不自动弹出候选面板）。
pub fn apply_docs_pasted_text(state: &mut AppState, text: String) {
    apply_docs_editor(state, EditorCommand::InsertText(text));
    if !super::docs_tree_mode(state) {
        state.docs.suppress_completion_panels();
    }
}

/// Docs 面板按键分派：树视图路由至搜索框与列表导航；编辑视图优先路由至面板（Paste > Mention > Refer > Slash > Block），
/// 再执行常规文本编辑与选区操作。
pub fn apply_docs_editor(state: &mut AppState, command: EditorCommand) {
    if command == EditorCommand::Escape && crate::app::update::escape_clear_selection(state) {
        return;
    }
    if command == EditorCommand::TogglePromptList {
        state.docs.clear_panel();
        toggle_docs_panel_mode(state);
        return;
    }
    if super::docs_tree_mode(state) {
        route_docs_tree(state, &command);
        return;
    }
    if state.docs_panel.editing.is_none() {
        return;
    }
    sync_docs_mention_root(state);
    if route_docs_panel(state, &command) != PanelRoute::Unhandled {
        return;
    }
    if let Some((start, end)) = docs_selection_bounds(state) {
        let write = match &command {
            EditorCommand::InsertChar(ch) => Some(ch.to_string()),
            EditorCommand::InsertText(text) => Some(text.clone()),
            EditorCommand::Newline | EditorCommand::NewlineBelow | EditorCommand::EnterFolder => {
                Some("\n".to_string())
            }
            EditorCommand::Backspace | EditorCommand::Delete => Some(String::new()),
            _ => None,
        };
        if let Some(insert) = write {
            if state.docs.replace_range(start, end, &insert) {
                clear_selection(state);
            }
            return;
        }
        clear_selection(state);
    } else if docs_selection_range(state).is_some() {
        clear_selection(state);
    }
    match command {
        EditorCommand::InsertChar(ch) => state.docs.insert_char(ch),
        EditorCommand::InsertText(text) => state.docs.insert_str(&text),
        EditorCommand::Newline => state.docs.newline(),
        EditorCommand::NewlineBelow | EditorCommand::EnterFolder => state.docs.newline_below(),
        EditorCommand::Backspace => state.docs.backspace(),
        EditorCommand::Delete => state.docs.delete(),
        EditorCommand::Left => state.docs.move_left(),
        EditorCommand::Right => state.docs.move_right(),
        EditorCommand::Up => state.docs.move_up(),
        EditorCommand::Down => state.docs.move_down(),
        EditorCommand::Home => state.docs.move_home(),
        EditorCommand::End => state.docs.move_end(),
        EditorCommand::LineStart => state.docs.move_line_start(),
        EditorCommand::LineEnd => state.docs.move_line_end(),
        EditorCommand::SelectAll => {
            clear_selection(state);
            state.select_all_docs();
        }
        EditorCommand::WordLeft => state.docs.move_word_backward(),
        EditorCommand::WordRight => state.docs.move_word_forward(),
        EditorCommand::DeleteToLineStart => state.docs.delete_to_line_start(),
        EditorCommand::DeleteToLineEnd => state.docs.delete_to_line_end(),
        EditorCommand::DeleteWordBackward => state.docs.delete_word_backward(),
        EditorCommand::DeleteWordForward => state.docs.delete_word_forward(),
        EditorCommand::Indent => state.docs.indent(),
        EditorCommand::Outdent => state.docs.outdent(),
        EditorCommand::Undo => state.docs.undo(),
        EditorCommand::Redo => state.docs.redo(),
        EditorCommand::Escape => {
            if !state.docs.clear_preview_selection() {
                state.docs.clear_expanded_pastes();
            }
        }
        EditorCommand::PagePrev
        | EditorCommand::PageNext
        | EditorCommand::NewPage
        | EditorCommand::TogglePromptList
        | EditorCommand::TogglePageList
        | EditorCommand::ToggleRecentPages => {}
    }
}

fn route_docs_tree(state: &mut AppState, command: &EditorCommand) {
    let visible = docs_tree_visible_rows(state);
    match command {
        EditorCommand::Up => {
            move_docs_selection(state, -1, visible);
        }
        EditorCommand::Down => {
            move_docs_selection(state, 1, visible);
        }
        EditorCommand::Newline => {
            activate_docs_row(state);
        }
        EditorCommand::Escape => {
            if !state.docs_panel.search.text().is_empty() {
                apply_docs_search(state, command);
            } else {
                toggle_docs_panel_mode(state);
            }
        }
        _ => {
            apply_docs_search(state, command);
        }
    }
}

fn route_docs_panel(state: &mut AppState, command: &EditorCommand) -> PanelRoute {
    let paste = route_docs_paste_panel(state, command);
    if paste != PanelRoute::Unhandled {
        return paste;
    }
    let handled = route_docs_mention_panel(state, command)
        || route_docs_refer_panel(state, command)
        || route_docs_slash_panel(state, command)
        || match command {
            EditorCommand::Up => state.docs.panel_move(-1),
            EditorCommand::Down => state.docs.panel_move(1),
            EditorCommand::Newline | EditorCommand::Indent => state.docs.panel_confirm(),
            EditorCommand::Outdent => state.docs.panel().is_some(),
            EditorCommand::Escape => state.docs.panel_escape(),
            _ => false,
        };
    if handled {
        PanelRoute::Handled
    } else {
        PanelRoute::Unhandled
    }
}

fn route_docs_paste_panel(state: &mut AppState, command: &EditorCommand) -> PanelRoute {
    if state.docs.text_paste_panel().is_some() {
        return match command {
            EditorCommand::Up => {
                state.docs.text_paste_move(-1);
                PanelRoute::Handled
            }
            EditorCommand::Down => {
                state.docs.text_paste_move(1);
                PanelRoute::Handled
            }
            EditorCommand::Newline => {
                if let Some(action) = state
                    .docs
                    .text_paste_panel()
                    .and_then(|panel| panel.active_action())
                {
                    if state.docs.text_paste_confirm(action) {
                        clear_selection(state);
                    }
                } else {
                    state.docs.text_paste_cancel();
                }
                PanelRoute::Handled
            }
            EditorCommand::Escape => {
                state.docs.text_paste_cancel();
                PanelRoute::Handled
            }
            _ => PanelRoute::Handled,
        };
    }
    if state.docs.paste_panel().is_none() {
        return PanelRoute::Unhandled;
    }
    match command {
        EditorCommand::Up => {
            state.docs.paste_move(-1);
            PanelRoute::Handled
        }
        EditorCommand::Down => {
            state.docs.paste_move(1);
            PanelRoute::Handled
        }
        EditorCommand::Newline => {
            if let Some(action) = state
                .docs
                .paste_panel()
                .and_then(|panel| panel.active_action())
            {
                if state.docs.paste_confirm(action) {
                    clear_selection(state);
                }
            } else {
                state.docs.paste_cancel();
            }
            PanelRoute::Handled
        }
        EditorCommand::Escape => {
            state.docs.paste_cancel();
            PanelRoute::Handled
        }
        _ => PanelRoute::Handled,
    }
}

fn route_docs_mention_panel(state: &mut AppState, command: &EditorCommand) -> bool {
    state
        .docs
        .sync_referenced_folders(&state.referenced.folders);
    if !state.docs.mention_active() {
        return false;
    }
    match command {
        EditorCommand::Up => state.docs.mention_move(-1),
        EditorCommand::Down => state.docs.mention_move(1),
        EditorCommand::Left => state.docs.mention_switch_tab(-1),
        EditorCommand::Right => state.docs.mention_switch_tab(1),
        EditorCommand::Newline | EditorCommand::Indent => state.docs.mention_confirm(),
        EditorCommand::Outdent => true,
        EditorCommand::Escape => state.docs.mention_escape(),
        EditorCommand::EnterFolder => {
            state.docs.mention_enter_folder();
            true
        }
        _ => false,
    }
}

fn route_docs_refer_panel(state: &mut AppState, command: &EditorCommand) -> bool {
    match command {
        EditorCommand::Up => state.docs.refer_move(-1),
        EditorCommand::Down => state.docs.refer_move(1),
        EditorCommand::Newline | EditorCommand::Indent => state.docs.refer_confirm(),
        EditorCommand::Outdent => state.docs.refer_panel().is_some(),
        EditorCommand::Escape => state.docs.refer_escape(),
        _ => false,
    }
}

fn route_docs_slash_panel(state: &mut AppState, command: &EditorCommand) -> bool {
    match command {
        EditorCommand::Up => state.docs.slash_move(-1),
        EditorCommand::Down => state.docs.slash_move(1),
        EditorCommand::Newline | EditorCommand::Indent => state.docs.slash_confirm(),
        EditorCommand::Outdent => state.docs.slash_panel().is_some(),
        EditorCommand::Escape => state.docs.slash_escape(),
        _ => false,
    }
}

/// Docs 编辑器撤销（鼠标工具栏 `[←]`）；返回是否产生变更。
pub fn undo_docs_editor(state: &mut AppState) -> bool {
    if !super::save::docs_item_editing(state) || !state.docs.can_undo() {
        return false;
    }
    state.docs.undo();
    true
}

/// Docs 编辑器重做（鼠标工具栏 `[→]`）；返回是否产生变更。
pub fn redo_docs_editor(state: &mut AppState) -> bool {
    if !super::save::docs_item_editing(state) || !state.docs.can_redo() {
        return false;
    }
    state.docs.redo();
    true
}

/// 滚轮滚动 Docs 编辑区视口。
pub fn scroll_docs(state: &mut AppState, direction: isize) -> bool {
    state
        .docs
        .scroll_by(direction.saturating_mul(crate::app::update::WHEEL_LINES))
}

/// 直接设置 Docs 编辑区视口滚动偏移（滚动条轨道/拖拽）。
pub fn set_docs_scroll(state: &mut AppState, offset: usize) -> bool {
    let before = state.docs.scroll();
    state.docs.scroll_to(offset);
    state.docs.scroll() != before
}

/// 鼠标拖选期间滚轮滚动 Docs 编辑区并延伸选区。
pub fn wheel_docs_selection(state: &mut AppState, direction: isize, row: u16, col: u16) -> bool {
    let moved = match direction.cmp(&0) {
        std::cmp::Ordering::Less => state.docs.scroll_by(-crate::app::update::WHEEL_LINES),
        std::cmp::Ordering::Greater => {
            let cap = state.docs.text_max_scroll();
            let before = state.docs.scroll();
            if before >= cap {
                false
            } else {
                state.docs.scroll_by(crate::app::update::WHEEL_LINES);
                if state.docs.scroll() > cap {
                    state.docs.scroll_to(cap);
                }
                state.docs.scroll() != before
            }
        }
        std::cmp::Ordering::Equal => false,
    };
    if !moved {
        return false;
    }
    let pane = state.docs.id();
    if state
        .selection
        .is_none_or(|sel| sel.unit() == SelectionUnit::Character)
    {
        place_docs_cursor(state, row, col);
    }
    crate::app::update::drag_selection(state, pane, row, col);
    true
}

/// 鼠标点选 Docs 字母快捷候选：确认插入。
pub fn select_docs_refer(state: &mut AppState, index: usize) {
    state.docs.refer_set_active(index);
    let _ = state.docs.refer_confirm();
}

/// 鼠标点选 Docs `/` 命令候选：确认插入。
pub fn select_docs_slash(state: &mut AppState, index: usize) {
    let _ = state.docs.slash_confirm_at(index);
}

/// 鼠标点选 Docs 粘贴面板操作项。
pub fn select_docs_paste(state: &mut AppState, index: usize) {
    if let Some(action) = state
        .docs
        .text_paste_panel()
        .and_then(|panel| panel.action_at(index).cloned())
    {
        if state.docs.text_paste_confirm(action) {
            clear_selection(state);
        }
        return;
    }
    if state.docs.text_paste_panel().is_some() {
        return;
    }
    if let Some(action) = crate::app::prompt::PasteAction::ALL.get(index).copied()
        && state.docs.paste_confirm(action)
    {
        clear_selection(state);
    }
}

/// 鼠标点击 Docs `@` 面板顶部 Tab。
pub fn switch_docs_mention_tab(state: &mut AppState, tab: usize) {
    if let Some(tab) = crate::app::prompt::MentionTab::from_prompt_index(tab) {
        state.docs.mention_set_tab(tab);
    }
}

/// 鼠标点选 Docs `@` 面板条目。
pub fn select_docs_mention(state: &mut AppState, index: usize) {
    let _ = state.docs.mention_confirm_at(index);
}

/// 鼠标点选 Docs `md` 块命令条目。
pub fn select_docs_panel(state: &mut AppState, index: usize) {
    let _ = state.docs.panel_confirm_at(index);
}

/// 在 Docs 编辑区指定视口坐标落光标（鼠标点击/拖选辅助）。
pub fn place_docs_cursor(state: &mut AppState, row: u16, col: u16) {
    sync_docs_mention_root(state);
    state.docs.set_cursor_from_cell(row, col);
}

/// Docs 选区对应的内容行列范围；选区不在 Docs 或为空时返回 None。
pub(crate) fn docs_selection_range(state: &AppState) -> Option<((u16, u16), (u16, u16))> {
    let selection = state.selection?;
    if selection.pane() != state.docs.id() {
        return None;
    }
    let (start, end) = selection.range()?;
    let content_row = |row: i32| u16::try_from(row).ok();
    Some((
        (content_row(start.0)?, start.1),
        (content_row(end.0)?, end.1),
    ))
}

/// Docs 选区对应的字节范围；选区不在 Docs 或为空时返回 None。
pub(crate) fn docs_selection_bounds(state: &AppState) -> Option<(usize, usize)> {
    let (start, end) = docs_selection_range(state)?;
    let allow_single_cell = state
        .selection
        .is_some_and(|sel| sel.unit() != SelectionUnit::Character);
    state
        .docs
        .selection_bounds_with(start, end, allow_single_cell)
}

/// Docs 选区文本；空选区返回 None。
pub fn docs_selection_text(state: &AppState) -> Option<String> {
    let (start, end) = docs_selection_range(state)?;
    let allow_single_cell = state
        .selection
        .is_some_and(|sel| sel.unit() != SelectionUnit::Character);
    state
        .docs
        .selection_text_with(start, end, allow_single_cell)
}

/// Docs 复制文本：优先展开区选区、普通选区；无选区时复制全文；无内容返回 None。
pub fn docs_copy_text(state: &AppState) -> Option<String> {
    if let Some((start, end)) = state.docs.preview_selection() {
        let text = state.docs.projection().copy_display_range(start..end);
        if !text.is_empty() {
            return Some(text);
        }
    }
    if let Some(text) = docs_selection_text(state) {
        return Some(text);
    }
    (!state.docs.text().is_empty()).then(|| state.docs.text().to_string())
}

/// 剪切 Docs 选区正文：删除选区并清除高亮。
pub fn cut_docs_selection(state: &mut AppState) -> Option<String> {
    let (start, end) = docs_selection_bounds(state)?;
    let text = state.docs.text().get(start..end)?.to_string();
    if !state.docs.replace_range(start, end, "") {
        return None;
    }
    clear_selection(state);
    Some(text)
}

//! Docs 树视图导航、搜索过滤、点击/双击打开与滚动控制。

use std::time::Instant;

use crate::app::actions::EditorCommand;
use crate::app::docs::{DocsRow, DocsRowKind};
use crate::app::state::{AppState, DocsDragSource};
use crate::app::update::PROMPT_DOUBLE_CLICK_WINDOW;

use super::items::edit_docs_item;

/// Docs 树内容区可见行数（扣除搜索框与分割线行）。
pub fn docs_tree_visible_rows(state: &AppState) -> usize {
    usize::from(
        state
            .docs
            .size()
            .1
            .saturating_sub(crate::app::prompt::geometry::PROMPT_TREE_HEADER_HEIGHT)
            .max(1),
    )
}

/// 将 Docs 树视图滚动偏移钳制到当前可见行数范围内。
pub fn clamp_docs_tree_scroll(state: &mut AppState) {
    let visible = docs_tree_visible_rows(state);
    let max = state.docs_panel.rows().len().saturating_sub(visible);
    if state.docs_panel.scroll > max {
        state.docs_panel.scroll = max;
    }
}

/// 树上下移动选中行并保持在视口内。
pub fn move_docs_selection(state: &mut AppState, delta: isize, visible: usize) -> bool {
    let rows = state.docs_panel.rows();
    if rows.is_empty() {
        return false;
    }
    let selected = state.docs_panel.selected.min(rows.len() - 1);
    let next = (selected as isize + delta).clamp(0, rows.len() as isize - 1) as usize;
    if next == selected {
        return false;
    }
    state.docs_panel.selected = next;
    state.docs_panel.mark_tree_selection();
    scroll_selection_into_view(state, visible);
    true
}

/// 选中指定可见行；索引越界或未变化返回 false。
pub fn select_docs_row(state: &mut AppState, row: usize) -> bool {
    if row >= state.docs_panel.rows().len() || state.docs_panel.selected == row {
        return false;
    }
    state.docs_panel.selected = row;
    state.docs_panel.mark_tree_selection();
    true
}

/// 键盘激活选中行：文件夹切换折叠，文档进入编辑视图。
pub fn activate_docs_row(state: &mut AppState) -> bool {
    let rows = state.docs_panel.rows();
    let Some(row) = rows.get(state.docs_panel.selected).copied() else {
        return false;
    };
    match row.kind {
        DocsRowKind::Folder => toggle_docs_folder(state, row),
        DocsRowKind::Item => edit_docs_row(state, row),
    }
}

/// 左键单击行：选中；文件夹同时切换折叠。
pub fn click_docs_row(state: &mut AppState, row: usize) -> bool {
    let Some(row_data) = state.docs_panel.rows().get(row).copied() else {
        return false;
    };
    let changed = select_docs_row(state, row);
    match row_data.kind {
        DocsRowKind::Folder => toggle_docs_folder(state, row_data) || changed,
        DocsRowKind::Item => changed,
    }
}

/// 登记左键点击并判定是否构成 400ms 双击（按节点持久身份防错位）。
pub fn docs_row_double_click(state: &mut AppState, source: DocsDragSource, now: Instant) -> bool {
    let double = state.docs_row_click.is_some_and(|(last, at)| {
        last == source && now.saturating_duration_since(at) <= PROMPT_DOUBLE_CLICK_WINDOW
    });
    state.docs_row_click = (!double).then_some((source, now));
    double
}

/// 双击行：文档进入编辑视图；文件夹单击已切换折叠，双击不再叠加。
pub fn open_docs_row(state: &mut AppState, row: usize) -> bool {
    let Some(row_data) = state.docs_panel.rows().get(row).copied() else {
        return false;
    };
    match row_data.kind {
        DocsRowKind::Item => edit_docs_row(state, row_data),
        DocsRowKind::Folder => false,
    }
}

/// 设置 Docs 树视图悬停行；未变化返回 false。
pub fn set_docs_hover(state: &mut AppState, hover: Option<usize>) -> bool {
    if state.docs_hover == hover {
        return false;
    }
    state.docs_hover = hover;
    true
}

/// 滚动 Docs 树视口；返回是否变化。
pub fn scroll_docs_tree(state: &mut AppState, direction: isize, visible: usize) -> bool {
    let max = state.docs_panel.rows().len().saturating_sub(visible.max(1));
    let target = (state.docs_panel.scroll.min(max) as isize).saturating_add(direction);
    let offset = target.clamp(0, max as isize) as usize;
    if offset == state.docs_panel.scroll {
        return false;
    }
    state.docs_panel.scroll = offset;
    true
}

/// 直接设置 Docs 树视口偏移（滚动条轨道/拖拽）。
pub fn set_docs_tree_scroll(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let max = state.docs_panel.rows().len().saturating_sub(visible.max(1));
    let offset = offset.min(max);
    if offset == state.docs_panel.scroll {
        return false;
    }
    state.docs_panel.scroll = offset;
    true
}

/// 在 Docs 树中按 id 选中文件夹（新建后由持久化服务调用）。
pub fn select_docs_folder(state: &mut AppState, folder_id: i64) -> bool {
    let Some(position) = state.docs_panel.row_of_folder(folder_id) else {
        return false;
    };
    state.docs_panel.selected = position;
    true
}

/// 在 Docs 树中按 id 选中文档条目（新建或打开前调用）。
pub fn select_docs_item(state: &mut AppState, item_id: i64) -> bool {
    let Some(position) = state.docs_panel.row_of_item(item_id) else {
        return false;
    };
    state.docs_panel.selected = position;
    true
}

/// 树视图搜索框编辑；过滤词变化后选中落到首条命中并滚入视口。
pub fn apply_docs_search(state: &mut AppState, command: &EditorCommand) -> bool {
    if matches!(command, EditorCommand::SelectAll) {
        crate::app::update::clear_selection(state);
    }
    let visible = docs_tree_visible_rows(state);
    let before = state.docs_panel.search.text().to_string();
    let panel = &mut state.docs_panel;
    match command {
        EditorCommand::InsertChar(ch) => panel.search.insert_char(*ch),
        EditorCommand::InsertText(text) => {
            panel.search.insert_str(text);
        }
        EditorCommand::Backspace => panel.search.backspace(),
        EditorCommand::Delete => panel.search.delete(),
        EditorCommand::Left => panel.search.move_left(),
        EditorCommand::Right => panel.search.move_right(),
        EditorCommand::Home | EditorCommand::LineStart => panel.search.move_home(),
        EditorCommand::End | EditorCommand::LineEnd => panel.search.move_end(),
        EditorCommand::SelectAll => panel.search.select_all(),
        EditorCommand::DeleteToLineStart => panel.search.delete_to_line_start(),
        EditorCommand::DeleteToLineEnd => panel.search.delete_to_line_end(),
        EditorCommand::WordLeft => panel.search.move_word_left(),
        EditorCommand::WordRight => panel.search.move_word_right(),
        EditorCommand::DeleteWordBackward => panel.search.delete_word_backward(),
        EditorCommand::DeleteWordForward => panel.search.delete_word_forward(),
        EditorCommand::Undo => {
            panel.search.undo();
        }
        EditorCommand::Redo => {
            panel.search.redo();
        }
        EditorCommand::Escape => panel.search.clear(),
        _ => return false,
    }
    if state.docs_panel.search.text() != before {
        if !state.docs_panel.search.text().trim().is_empty() {
            state.docs_panel.selected = 0;
            state.docs_panel.clamp_selection();
            scroll_selection_into_view(state, visible);
        } else {
            state.docs_panel.clamp_selection();
            clamp_docs_tree_scroll(state);
        }
    }
    true
}

/// 清空 Docs 树搜索框（Ctrl+C 清空语义）。
pub fn clear_docs_search(state: &mut AppState) -> bool {
    apply_docs_search(state, &EditorCommand::Escape)
}

/// Docs 树搜索框当前选中文本。
pub fn docs_search_selection(state: &AppState) -> Option<String> {
    state.docs_panel.search.selected_text()
}

/// 剪切 Docs 树搜索框选区并重算过滤。
pub fn cut_docs_search(state: &mut AppState) -> Option<String> {
    let visible = docs_tree_visible_rows(state);
    let text = state.docs_panel.search.cut_selected()?;
    if !state.docs_panel.search.text().trim().is_empty() {
        state.docs_panel.selected = 0;
        state.docs_panel.clamp_selection();
        scroll_selection_into_view(state, visible);
    } else {
        state.docs_panel.clamp_selection();
        clamp_docs_tree_scroll(state);
    }
    Some(text)
}

fn toggle_docs_folder(state: &mut AppState, row: DocsRow) -> bool {
    let Some(id) = state.docs_panel.tree.folder_of_row(row).map(|f| f.id) else {
        return false;
    };
    state.docs_panel.tree.toggle_folder(id);
    state.docs_panel.clamp_selection();
    clamp_docs_tree_scroll(state);
    true
}

fn edit_docs_row(state: &mut AppState, row: DocsRow) -> bool {
    let Some(id) = state.docs_panel.tree.item_of_row(row).map(|item| item.id) else {
        return false;
    };
    edit_docs_item(state, id)
}

fn scroll_selection_into_view(state: &mut AppState, visible: usize) {
    let visible = visible.max(1);
    let selected = state.docs_panel.selected;
    if selected < state.docs_panel.scroll {
        state.docs_panel.scroll = selected;
    } else if selected >= state.docs_panel.scroll.saturating_add(visible) {
        state.docs_panel.scroll = selected + 1 - visible;
    }
    clamp_docs_tree_scroll(state);
}

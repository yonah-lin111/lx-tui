//! Todo 文案守卫：状态框等宽、按钮标签纯 ASCII、tooltip 非空。

use super::*;

#[test]
fn todo_labels_align_to_three_columns() {
    for label in [TODO_STATUS_TODO, TODO_STATUS_IN_PROGRESS, TODO_STATUS_DONE] {
        assert_eq!(label.chars().count(), 3, "{label:?} 必须是 3 列");
    }
}

#[test]
fn todo_buttons_are_ascii_words() {
    // `[+]` 是加号图标（新建），`[global]` / `[cur]` / `[sort]` 为小写单词。
    assert_eq!(TODO_GLOBAL_LABEL, "[global]");
    assert_eq!(TODO_CURRENT_LABEL, "[cur]");
    assert_eq!(TODO_NEW_LABEL, "[+]");
    assert_eq!(TODO_SORT_LABEL, "[sort]");
    for label in [
        TODO_GLOBAL_LABEL,
        TODO_CURRENT_LABEL,
        TODO_NEW_LABEL,
        TODO_SORT_LABEL,
    ] {
        assert!(label.is_ascii(), "{label} 必须纯 ASCII");
    }
}

#[test]
fn todo_tooltips_are_non_empty_ascii() {
    for hint in [
        TODO_TOOLTIP_GLOBAL,
        TODO_TOOLTIP_CURRENT,
        TODO_TOOLTIP_NEW,
        TODO_TOOLTIP_SORT,
    ] {
        assert!(!hint.is_empty() && hint.is_ascii(), "{hint:?}");
    }
}

#[test]
fn todo_placeholder_is_non_empty_ascii() {
    assert!(TODO_EDIT_PLACEHOLDER.is_ascii() && !TODO_EDIT_PLACEHOLDER.is_empty());
}

#[test]
fn move_todo_labels_and_toasts_follow_conventions() {
    assert_eq!(MENU_TODO_MOVE, "Move to...");
    assert_eq!(MOVE_TODO_TITLE, "Move todo");
    assert_eq!(MOVE_TODO_MODE_SINGLE, "This item");
    assert_eq!(MOVE_TODO_SEARCH_PLACEHOLDER, "search workspace…");
    assert_eq!(MOVE_TODO_EMPTY_TARGETS, "No other workspaces");
    assert_eq!(MOVE_TODO_NO_MATCHES, "No matching workspaces");
    assert!(MOVE_TODO_CONFIRM.contains(super::super::key::ENTER));
    assert!(MOVE_TODO_CONFIRM.contains("move"));
    assert!(MOVE_TODO_CANCEL.contains("esc"));
    assert!(MOVE_TODO_CANCEL.contains("cancel"));
    assert_eq!(move_todo_mode_group_label(3), "Entire group (3)");
    assert_eq!(todo_moved_single_toast("Global"), "Moved to Global");
    assert_eq!(todo_moved_group_toast(4, "ws-b"), "Moved 4 todos to ws-b");
}

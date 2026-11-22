//! Prompt 底部 Todo 栏正文选区取词测试：连接符排除、软折行拼接、硬换行与 CJK 宽字符安全。

use super::{TodoBarSelection, TodoTextPos, cell_slice, selection_text, snap_col};
use crate::app::prompt::geometry::{BoundTodoLayout, BoundTodoRow};
use crate::db::PromptTodoBinding;
use crate::db::todo::TodoStatus;

fn rows_layout(rows: Vec<(&str, bool)>) -> BoundTodoLayout {
    BoundTodoLayout {
        rows: rows
            .into_iter()
            .map(|(text, hard_break)| BoundTodoRow::Item {
                text: text.into(),
                status: TodoStatus::Todo,
                grouped: false,
                branch: "",
                hard_break,
            })
            .collect(),
    }
}

fn selection(anchor: (usize, u16), cursor: (usize, u16)) -> TodoBarSelection {
    let mut selection = TodoBarSelection::begin(
        PromptTodoBinding::Item("todo-1".into()),
        TodoTextPos::new(anchor.0, anchor.1),
    );
    selection.drag(TodoTextPos::new(cursor.0, cursor.1));
    selection
}

#[test]
fn begin_sets_dragging_and_finish_keeps_range_and_text() {
    let layout = rows_layout(vec![("Ship feature", true)]);
    let mut picked = TodoBarSelection::begin(
        PromptTodoBinding::Item("todo-1".into()),
        TodoTextPos::new(0, 0),
    );
    assert!(picked.is_dragging());
    picked.drag(TodoTextPos::new(0, 3));
    assert!(picked.is_dragging());

    picked.finish();
    assert!(!picked.is_dragging());
    assert_eq!(
        picked.range(),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 3)))
    );
    assert_eq!(selection_text(&layout, &picked).as_deref(), Some("Ship"));
}

#[test]
fn single_row_selection_copies_only_text_columns() {
    let layout = rows_layout(vec![("Ship feature", true)]);
    let picked = selection((0, 0), (0, 3));
    assert_eq!(selection_text(&layout, &picked).as_deref(), Some("Ship"));
}

#[test]
fn single_click_yields_no_range_and_no_text() {
    let layout = rows_layout(vec![("Ship feature", true)]);
    let picked = selection((0, 2), (0, 2));
    assert_eq!(picked.range(), None);
    assert_eq!(selection_text(&layout, &picked), None);
}

#[test]
fn soft_wrapped_rows_join_without_newline() {
    let layout = rows_layout(vec![("alpha beta", false), ("gamma", false)]);
    let picked = selection((0, 0), (1, 4));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("alpha betagamma")
    );
}

#[test]
fn hard_break_and_group_members_join_with_newline() {
    let layout = rows_layout(vec![("first line", true), ("second line", true)]);
    let picked = selection((0, 0), (1, 10));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("first line\nsecond line")
    );

    let mut group = rows_layout(vec![("step one", true), ("step two", true)]);
    if let Some(BoundTodoRow::Item {
        grouped, branch, ..
    }) = group.rows.first_mut()
    {
        *grouped = true;
        *branch = "┌─ ";
    }
    if let Some(BoundTodoRow::Item {
        grouped, branch, ..
    }) = group.rows.get_mut(1)
    {
        *grouped = true;
        *branch = "└─ ";
    }
    let picked = selection((0, 0), (1, 7));
    assert_eq!(
        selection_text(&group, &picked).as_deref(),
        Some("step one\nstep two"),
        "连接符不在 rows 文本内，天然不会被复制"
    );
}

#[test]
fn multi_row_range_uses_full_middle_rows() {
    let layout = rows_layout(vec![
        ("head", true),
        ("middle line", false),
        ("tail", false),
    ]);
    let picked = selection((0, 2), (2, 2));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("admiddle linetai")
    );
}

#[test]
fn cjk_columns_snap_to_char_start_and_never_split_wide_glyphs() {
    assert_eq!(snap_col("修复中文", 0), 0);
    assert_eq!(snap_col("修复中文", 1), 0, "宽字符右侧续格吸附到首列");
    assert_eq!(snap_col("修复中文", 2), 2);
    assert_eq!(snap_col("修复中文", 99), 8, "越过行尾时取行尾列");

    let text = "a修复b";
    assert_eq!(cell_slice(text, 0, 0), "a");
    assert_eq!(cell_slice(text, 1, 2), "修", "整字参与，不返回半个字符");
    assert_eq!(cell_slice(text, 2, 3), "复");
    assert_eq!(cell_slice(text, 1, 99), "修复b");
}

#[test]
fn cjk_selection_keeps_display_width_bounds() {
    let layout = rows_layout(vec![("中文任务", true)]);
    let picked = selection((0, 0), (0, 4));
    assert_eq!(selection_text(&layout, &picked).as_deref(), Some("中文任"));
}

#[test]
fn empty_rows_do_not_emit_spurious_newlines() {
    let layout = rows_layout(vec![("alpha", true), ("", true), ("beta", true)]);
    let picked = selection((0, 0), (2, 4));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("alpha\n\nbeta")
    );

    let only_blank = rows_layout(vec![("", true)]);
    assert_eq!(
        selection_text(&only_blank, &selection((0, 0), (0, 1))),
        None
    );
}

//! `edit::locate` 单元测试：`line_hint` 安全消歧、越界拒绝、多命中预览与最接近源码诊断。

use std::path::Path;

use super::super::super::patch::{Block, BodyLine, BodyLineKind};
use super::*;

fn make_block(
    context: Option<&str>,
    line_hint: Option<usize>,
    old: &[&str],
    new: &[&str],
) -> Block {
    let mut lines = Vec::new();
    for line in old {
        lines.push(BodyLine {
            kind: BodyLineKind::Remove,
            text: (*line).to_string(),
        });
    }
    for line in new {
        lines.push(BodyLine {
            kind: BodyLineKind::Add,
            text: (*line).to_string(),
        });
    }
    Block {
        context: context.map(str::to_string),
        line_hint,
        lines,
        at_eof: false,
    }
}

#[test]
fn line_hint_disambiguates_unique_candidate_in_window() {
    let mut lines: Vec<String> = (1..=100).map(|i| format!("row_{i}")).collect();
    lines[9] = "target_line();".into();
    lines[79] = "target_line();".into();

    // `line_hint = 75`（对应 unified diff @@ -76）：仅 index 79 落在 30 行窗口内（|79-75|=4）。
    let block = make_block(None, Some(75), &["target_line();"], &["replaced();"]);
    let updated = apply_blocks(&lines, &[block], Path::new("src/a.rs")).expect("disambiguate");
    assert_eq!(updated[9], "target_line();");
    assert_eq!(updated[79], "replaced();");
}

#[test]
fn line_hint_rejects_multiple_candidates_inside_window_or_all_outside_window() {
    let mut lines: Vec<String> = (1..=120).map(|i| format!("row_{i}")).collect();
    lines[73] = "dup_call();".into();
    lines[90] = "dup_call();".into();

    // 73（距 75 为 2）与 90（距 75 为 15）都在 30 行窗口内：绝不盲选！
    let ambiguous = make_block(None, Some(75), &["dup_call();"], &["fixed();"]);
    let err = apply_blocks(&lines, &[ambiguous], Path::new("src/a.rs")).expect_err("must fail");
    assert_eq!(err.code, ToolErrorCode::PatchContextMismatch);
    assert!(
        err.message.contains("line 74: dup_call();"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("line 91: dup_call();"),
        "{}",
        err.message
    );

    // 两个候选都在 30 行窗口外（hint = 10，候选 73 与 90）
    let out_of_window = make_block(None, Some(10), &["dup_call();"], &["fixed();"]);
    let err = apply_blocks(&lines, &[out_of_window], Path::new("src/a.rs")).expect_err("must fail");
    assert_eq!(err.code, ToolErrorCode::PatchContextMismatch);
}

#[test]
fn context_mismatch_includes_closest_actual_file_content() {
    let lines = vec![
        "fn first() {}".into(),
        "fn target() {".into(),
        "    let actual_timeout = 30;".into(),
        "    let retries = 3;".into(),
        "    start(actual_timeout, retries);".into(),
        "}".into(),
    ];
    let block = make_block(
        None,
        None,
        &[
            "fn target() {",
            "    let wrong_timeout = 99;",
            "    let retries = 3;",
            "    start(actual_timeout, retries);",
            "}",
        ],
        &["fn target() {}"],
    );
    let err = apply_blocks(&lines, &[block], Path::new("src/foo.rs")).expect_err("mismatch");
    assert_eq!(err.code, ToolErrorCode::PatchContextMismatch);
    assert!(
        err.message.contains("closest match in src/foo.rs"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("actual_timeout = 30"),
        "{}",
        err.message
    );
}

#[test]
fn sequential_hunks_adjust_line_hint_by_prior_delta() {
    let mut lines: Vec<String> = (1..=120).map(|i| format!("row_{i}")).collect();
    lines[4] = "first_anchor();".into();
    lines[19] = "dup_target();".into();
    lines[99] = "dup_target();".into();

    // 第一块在第 5 行（index 4）插入 50 行，把原本第 100 行推到 index 149（距离原 hint 99 达 50 行）。
    let inserted: Vec<&str> = std::iter::repeat_n("added();", 51).collect();
    let b1 = make_block(None, Some(4), &["first_anchor();"], &inserted);
    let b2 = make_block(None, Some(99), &["dup_target();"], &["UPDATED();"]);
    let updated = apply_blocks(&lines, &[b1, b2], Path::new("src/delta.rs")).expect("delta hint");
    assert_eq!(updated[69], "dup_target();");
    assert_eq!(updated[149], "UPDATED();");
}

#[test]
fn pure_insert_with_line_hint_rejects_silent_eof_append() {
    let lines: Vec<String> = (1..=20).map(|i| format!("row_{i}")).collect();
    let block = make_block(None, Some(9), &[], &["inserted_line();"]);
    let err = apply_blocks(&lines, &[block], Path::new("src/insert.rs"))
        .expect_err("must not silently append to EOF");
    assert_eq!(err.code, ToolErrorCode::PatchContextMismatch);
    assert!(
        err.message.contains("pure-insertion hunk #1 near line 10"),
        "{}",
        err.message
    );
}

#[test]
fn unified_diff_xfuncname_trailing_context_falls_back_to_line_hint() {
    let mut lines: Vec<String> = (1..=40).map(|i| format!("row_{i}")).collect();
    lines[4] = "fn my_handler(arg: usize) {".into();
    lines[15] = "    let old_val = 1;".into();
    lines[28] = "    let second_old = 2;".into();
    // 截断的函数签名后缀 + 同函数第二个 hunk 均不应因整行锚点失配而报错。
    let b1 = make_block(
        Some("fn my_handler(arg:"),
        Some(15),
        &["    let old_val = 1;"],
        &["    let old_val = 10;"],
    );
    let b2 = make_block(
        Some("fn my_handler(arg: usize) {"),
        Some(28),
        &["    let second_old = 2;"],
        &["    let second_old = 20;"],
    );
    let updated =
        apply_blocks(&lines, &[b1, b2], Path::new("src/xfunc.rs")).expect("xfunc fallback");
    assert_eq!(updated[15], "    let old_val = 10;");
    assert_eq!(updated[28], "    let second_old = 20;");
}

#[test]
fn tail_append_does_not_shift_line_delta_for_following_hunks() {
    let mut lines: Vec<String> = (1..=100).map(|i| format!("row_{i}")).collect();
    lines[9] = "dup_line();".into();
    lines[89] = "dup_line();".into();
    let tail_added: Vec<&str> = std::iter::repeat_n("tail();", 45).collect();
    let b_tail = make_block(None, None, &[], &tail_added);
    let b_front = make_block(None, Some(9), &["dup_line();"], &["FRONT_UPDATED();"]);
    let updated = apply_blocks(&lines, &[b_tail, b_front], Path::new("src/tail.rs"))
        .expect("tail append should not pollute line_delta");
    assert_eq!(updated[9], "FRONT_UPDATED();");
    assert_eq!(updated[89], "dup_line();");
    assert_eq!(updated.len(), 145);
}

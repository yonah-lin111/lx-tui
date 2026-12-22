//! `edit` 精确/宽容替换引擎测试：三级匹配、UTF-8 偏移映射、`replace_all`、
//! CRLF/BOM/EOF 换行保留、`ReadRegistry` 与最接近片段诊断。

use std::sync::Arc;

use super::super::super::read_version::ReadRegistry;
use super::super::super::test_support::*;
use super::super::super::types::FileChangeKind;
use super::super::super::{ToolErrorCode, ToolExecutionResult, execute};

fn replace_args(path: &str, old_string: &str, new_string: &str) -> String {
    serde_json::json!({
        "path": path,
        "old_string": old_string,
        "new_string": new_string,
    })
    .to_string()
}

#[test]
fn tier1_exact_replace_succeeds_and_produces_diff() {
    let fixture = Fixture::new("replace-exact");
    fixture.write("src/lib.rs", "fn a() {\n    let x = 1;\n}\n");
    let result = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("src/lib.rs", "    let x = 1;", "    let x = 42;"),
    );
    let changes = expect_changes(&result);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, FileChangeKind::Updated);
    assert_eq!((changes[0].added, changes[0].removed), (1, 1));
    assert!(changes[0].diff.is_some());
    assert_eq!(fixture.read("src/lib.rs"), "fn a() {\n    let x = 42;\n}\n");
}

#[test]
fn tier2_unicode_normalization_preserves_surrounding_multibyte_offsets() {
    let fixture = Fixture::new("replace-unicode");
    // 前面含中文注释（多字节 UTF-8），目标含弯引号与 em-dash，验证字节偏移映射不偏移不 panic。
    fixture.write(
        "note.txt",
        "// 中文前置注释\nlet msg = \u{201C}hello\u{2014}world\u{201D};\nlet tail = \u{00A0}1;\n",
    );
    let result = execute(
        &fixture.ctx(),
        "edit",
        &replace_args(
            "note.txt",
            "let msg = \"hello-world\";",
            "let msg = \"ok\";",
        ),
    );
    expect_changes(&result);
    assert_eq!(
        fixture.read("note.txt"),
        "// 中文前置注释\nlet msg = \"ok\";\nlet tail = \u{00A0}1;\n"
    );
}

#[test]
fn tier3_trailing_whitespace_and_trailing_newline_semantics() {
    let fixture = Fixture::new("replace-tier3");
    fixture.write("a.txt", "alpha   \nbeta\t \ngamma\n");
    // 不带尾随 `\n` 的 old_string：替换后保留原有 `\n`。
    let result = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("a.txt", "alpha\nbeta", "ALPHA\nBETA"),
    );
    expect_changes(&result);
    assert_eq!(fixture.read("a.txt"), "ALPHA\nBETA\ngamma\n");

    // 带尾随 `\n` 的 old_string：匹配并消费尾随 `\n`，若文件无尾随 `\n` 则不匹配。
    fixture.write("no_eof.txt", "one  \ntwo  ");
    let fail = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("no_eof.txt", "one\ntwo\n", "ONE\nTWO\n"),
    );
    assert_eq!(expect_failure(&fail), ToolErrorCode::PatchContextMismatch);

    let ok = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("no_eof.txt", "one\ntwo", "ONE\nTWO"),
    );
    expect_changes(&ok);
    assert_eq!(fixture.read("no_eof.txt"), "ONE\nTWO");

    // 单行尾随空白不同（如 tab vs space）：Tier 3 命中并去掉尾部空白。
    fixture.write("single_eof.txt", "one\ntwo  ");
    let single_ok = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("single_eof.txt", "two\t", "TWO"),
    );
    expect_changes(&single_ok);
    assert_eq!(fixture.read("single_eof.txt"), "one\nTWO");
}

#[test]
fn replace_all_replaces_every_non_overlapping_occurrence() {
    let fixture = Fixture::new("replace-all");
    fixture.write("a.txt", "foo\nbar\nfoo\nbaz\nfoo\n");
    let args = serde_json::json!({
        "path": "a.txt",
        "old_string": "foo",
        "new_string": "QUX",
        "replace_all": true,
    })
    .to_string();
    let result = execute(&fixture.ctx(), "edit", &args);
    let changes = expect_changes(&result);
    assert_eq!((changes[0].added, changes[0].removed), (3, 3));
    assert_eq!(fixture.read("a.txt"), "QUX\nbar\nQUX\nbaz\nQUX\n");
}

#[test]
fn multi_match_without_replace_all_fails_with_preview() {
    let fixture = Fixture::new("replace-multi-fail");
    fixture.write("a.txt", "same()\nother()\nsame()\nend()\n");
    let before = fixture.read_bytes("a.txt");
    let result = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("a.txt", "same()", "x()"),
    );
    let ToolExecutionResult::Failed { code, message, .. } = &result else {
        panic!("expected failure, got {result:?}");
    };
    assert_eq!(*code, ToolErrorCode::PatchContextMismatch);
    assert!(message.contains("lines 1, 3"), "{message}");
    assert!(message.contains("line 1: same()"), "{message}");
    assert!(message.contains("line 3: same()"), "{message}");
    assert!(message.contains("replace_all"), "{message}");
    assert_eq!(fixture.read_bytes("a.txt"), before);
}

#[test]
fn zero_match_appends_closest_actual_file_snippet() {
    let fixture = Fixture::new("replace-zero-closest");
    fixture.write(
        "src/app.rs",
        "fn step_one() {}\n\nfn target_fn() {\n    let timeout = 30;\n    let retries = 3;\n    run(timeout, retries);\n}\n",
    );
    let result = execute(
        &fixture.ctx(),
        "edit",
        &replace_args(
            "src/app.rs",
            "fn target_fn() {\n    let timeout = 999;\n    let retries = 3;\n    run(timeout, retries);\n}",
            "fn target_fn() {}",
        ),
    );
    let ToolExecutionResult::Failed { code, message, .. } = &result else {
        panic!("expected failure, got {result:?}");
    };
    assert_eq!(*code, ToolErrorCode::PatchContextMismatch);
    assert!(
        message.contains("actual file content") && message.contains("let timeout = 30;"),
        "{message}"
    );
}

#[test]
fn preserves_bom_crlf_and_no_trailing_newline() {
    let fixture = Fixture::new("replace-crlf-bom");
    fixture.write_bytes("win.txt", b"\xEF\xBB\xBFfirst\r\nsecond\r\nthird");
    let result = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("win.txt", "second", "SECOND"),
    );
    expect_changes(&result);
    assert_eq!(
        fixture.read_bytes("win.txt"),
        b"\xEF\xBB\xBFfirst\r\nSECOND\r\nthird".to_vec()
    );
}

#[test]
fn validates_empty_old_identical_new_and_read_registry() {
    let fixture = Fixture::new("replace-validation");
    fixture.write("a.txt", "hello\n");

    let empty_old = execute(&fixture.ctx(), "edit", &replace_args("a.txt", "", "x"));
    assert_eq!(expect_failure(&empty_old), ToolErrorCode::InvalidArguments);

    let same = execute(
        &fixture.ctx(),
        "edit",
        &replace_args("a.txt", "hello", "hello"),
    );
    assert_eq!(expect_failure(&same), ToolErrorCode::NoChanges);

    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    // 未读文件只要 old_string 精确匹配即可直接编辑。
    let unread = execute(&ctx, "edit", &replace_args("a.txt", "hello", "mid"));
    expect_changes(&unread);
    assert_eq!(fixture.read("a.txt"), "mid\n");

    let read = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let version = match read {
        ToolExecutionResult::Read {
            version: Some(v), ..
        } => v,
        other => panic!("expected read with version, got {other:?}"),
    };
    // 读后外部改盘：若旧文本已失配，必须以 StaleRead 拦截；若新文本仍唯一匹配，放行并附带外部变更告警。
    fixture.write("a.txt", "external\n");
    let stale_mismatch = execute(&ctx, "edit", &replace_args("a.txt", "mid", "world"));
    assert_eq!(expect_failure(&stale_mismatch), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("a.txt"), "external\n");

    let allowed_with_warn = execute(&ctx, "edit", &replace_args("a.txt", "external", "world"));
    let changes = expect_changes(&allowed_with_warn);
    assert!(
        changes[0].external_change_warning,
        "外部修改后仍唯一匹配放行时必须标记 external_change_warning"
    );
    assert!(
        crate::chat::tools::format_for_model(&allowed_with_warn).contains("modified externally"),
        "模型输出必须附带外部变更警告"
    );
    assert_eq!(fixture.read("a.txt"), "world\n");

    // 传入旧的显式 read_version 仍必须被 require_declared 拦截。
    let reread = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let fresh_version = match reread {
        ToolExecutionResult::Read {
            version: Some(v), ..
        } => v,
        other => panic!("expected read with version, got {other:?}"),
    };
    assert_ne!(fresh_version, version);
    let ok_args = serde_json::json!({
        "path": "a.txt",
        "old_string": "world",
        "new_string": "final",
        "read_version": fresh_version,
    })
    .to_string();
    let ok = execute(&ctx, "edit", &ok_args);
    let ok_changes = expect_changes(&ok);
    assert!(!ok_changes[0].external_change_warning);
    assert_eq!(fixture.read("a.txt"), "final\n");
}

#[test]
fn batch_edits_apply_sequentially_and_atomically() {
    let fixture = Fixture::new("replace-batch-atomic");
    fixture.write(
        "src/lib.rs",
        "fn foo() {\n    let a = 1;\n    let b = 2;\n}\n",
    );

    // 1. 顺序应用多处修改（第 3 项依赖第 1 项改名后的结果）。
    let batch = serde_json::json!({
        "path": "src/lib.rs",
        "edits": [
            { "old_string": "fn foo()", "new_string": "fn bar()" },
            { "old_string": "let a = 1;", "new_string": "let a = 10;" },
            { "old_string": "fn bar() {\n    let a = 10;", "new_string": "pub fn bar() {\n    let a = 10;" }
        ]
    })
    .to_string();
    let res = execute(&fixture.ctx(), "edit", &batch);
    expect_changes(&res);
    assert_eq!(
        fixture.read("src/lib.rs"),
        "pub fn bar() {\n    let a = 10;\n    let b = 2;\n}\n"
    );

    // 2. 第 2 项失配时必须原子回滚（磁盘零写入），报错带 edits[#2] 定位。
    let fail_batch = serde_json::json!({
        "path": "src/lib.rs",
        "edits": [
            { "old_string": "let b = 2;", "new_string": "let b = 99;" },
            { "old_string": "does_not_exist", "new_string": "x" }
        ]
    })
    .to_string();
    let failed = execute(&fixture.ctx(), "edit", &fail_batch);
    let ToolExecutionResult::Failed { code, message, .. } = &failed else {
        panic!("expected failure, got {failed:?}");
    };
    assert_eq!(*code, ToolErrorCode::PatchContextMismatch);
    assert!(message.contains("edits[#2]"), "{message}");
    assert_eq!(
        fixture.read("src/lib.rs"),
        "pub fn bar() {\n    let a = 10;\n    let b = 2;\n}\n",
        "批量中途失败必须零写入"
    );
}

#[test]
fn batch_edits_skip_partial_noops_and_reject_all_noops_or_mixed_args() {
    let fixture = Fixture::new("replace-batch-noop");
    fixture.write("a.txt", "one\ntwo\nthree\n");

    // 1. 互斥校验：不能同时传顶层 old_string 与 edits。
    let mixed = serde_json::json!({
        "path": "a.txt",
        "old_string": "one",
        "new_string": "ONE",
        "edits": [{ "old_string": "two", "new_string": "TWO" }]
    })
    .to_string();
    assert_eq!(
        expect_failure(&execute(&fixture.ctx(), "edit", &mixed)),
        ToolErrorCode::InvalidArguments
    );

    // 2. 全部无变更必须报 NoChanges。
    let all_noop = serde_json::json!({
        "path": "a.txt",
        "edits": [
            { "old_string": "one", "new_string": "one" },
            { "old_string": "two", "new_string": "two" }
        ]
    })
    .to_string();
    assert_eq!(
        expect_failure(&execute(&fixture.ctx(), "edit", &all_noop)),
        ToolErrorCode::NoChanges
    );

    // 3. 部分项无变更且其余项有实质改动：跳过空项并在模型输出标注 skipped 序号。
    let partial_noop = serde_json::json!({
        "path": "a.txt",
        "edits": [
            { "old_string": "one", "new_string": "ONE" },
            { "old_string": "two", "new_string": "two" },
            { "old_string": "three", "new_string": "THREE" }
        ]
    })
    .to_string();
    let res = execute(&fixture.ctx(), "edit", &partial_noop);
    let ToolExecutionResult::Edit {
        partial,
        skipped_noops,
        ..
    } = &res
    else {
        panic!("expected edit success, got {res:?}");
    };
    assert!(*partial);
    assert_eq!(skipped_noops, &[2]);
    let text = crate::chat::tools::format_for_model(&res);
    assert!(
        text.contains("skipped no-op edit item(s): #2"),
        "输出必须标明跳过的空项：{text}"
    );
    assert_eq!(fixture.read("a.txt"), "ONE\ntwo\nTHREE\n");
}

#[test]
fn tier4_indented_block_matching_preserves_target_indent_and_rejects_ambiguity() {
    let fixture = Fixture::new("replace-tier4-indent");
    // 1. 空格缩进偏移 + 保留内部相对缩进。
    fixture.write(
        "nested.rs",
        "fn outer() {\n    if ready {\n        run_step(1);\n    }\n}\n",
    );
    let shifted = replace_args(
        "nested.rs",
        "if ready {\n    run_step(1);\n}",
        "if ready {\n    run_step(2);\n    finish();\n}",
    );
    expect_changes(&execute(&fixture.ctx(), "edit", &shifted));
    assert_eq!(
        fixture.read("nested.rs"),
        "fn outer() {\n    if ready {\n        run_step(2);\n        finish();\n    }\n}\n"
    );

    // 2. Tab 缩进文件，模型以 4 空格传入时自动按目标 Tab 风格重排。
    fixture.write(
        "tabbed.go",
        "func main() {\n\tif ok {\n\t\twork()\n\t}\n}\n",
    );
    let spaces_to_tabs = replace_args(
        "tabbed.go",
        "if ok {\n    work()\n}",
        "if ok {\n    work()\n    done()\n}",
    );
    expect_changes(&execute(&fixture.ctx(), "edit", &spaces_to_tabs));
    assert_eq!(
        fixture.read("tabbed.go"),
        "func main() {\n\tif ok {\n\t\twork()\n\t\tdone()\n\t}\n}\n"
    );

    // 3. 多处命中时即使 replace_all=true，第 4 级也不允许跨缩进盲改。
    fixture.write(
        "dup.py",
        "    if a:\n        x = 1\n        if a:\n            x = 1\n",
    );
    let multi_tier4 = serde_json::json!({
        "path": "dup.py",
        "old_string": "  if a:\n      x = 1",
        "new_string": "  if a:\n      x = 2",
        "replace_all": true
    })
    .to_string();
    let res = execute(&fixture.ctx(), "edit", &multi_tier4);
    let ToolExecutionResult::Failed { code, message, .. } = &res else {
        panic!("expected failure, got {res:?}");
    };
    assert_eq!(*code, ToolErrorCode::PatchContextMismatch);
    assert!(
        message.contains("indentation-tolerant matching requires a unique match"),
        "{message}"
    );
}

#[test]
fn mismatch_diagnostics_detect_line_number_prefix_and_already_applied() {
    let fixture = Fixture::new("replace-diag-hints");
    fixture.write("a.rs", "fn main() {\n    let value = 42;\n}\n");

    // 1. 误带 read 行号前缀。
    let prefixed = replace_args("a.rs", "2:     let value = 42;", "    let value = 99;");
    let res1 = execute(&fixture.ctx(), "edit", &prefixed);
    let ToolExecutionResult::Failed { code, message, .. } = &res1 else {
        panic!("expected failure, got {res1:?}");
    };
    assert_eq!(*code, ToolErrorCode::PatchContextMismatch);
    assert!(
        message.contains("line-number prefixes"),
        "应提示剥离行号前缀：{message}"
    );

    // 2. new_string 已存在于文件中（疑似已被前序 edit 应用）。
    let already = replace_args("a.rs", "    let value = 10;", "    let value = 42;");
    let res2 = execute(&fixture.ctx(), "edit", &already);
    let ToolExecutionResult::Failed { code, message, .. } = &res2 else {
        panic!("expected failure, got {res2:?}");
    };
    assert_eq!(*code, ToolErrorCode::PatchContextMismatch);
    assert!(
        message.contains("already present") && message.contains("line 2"),
        "应提示 new_string 已存在于第 2 行：{message}"
    );
}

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

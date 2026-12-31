//! 结果呈现测试：模型文本、UI 摘要与落库 JSON 的截断/部分成功语义。

use std::path::PathBuf;

use super::super::test_support::Fixture;
use super::super::types::{FileChange, FileChangeKind, ReadKind, SearchMatch};
use super::super::{ToolErrorCode, ToolExecutionResult, execute};
use super::*;
use crate::app::state::ToolSummary as AppToolSummary;

/// 读取结果的文本：范围、总行数与 `next_offset` 都在文本里。
#[test]
fn read_text_states_range_and_next_offset() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/a.txt"),
        kind: ReadKind::File,
        content: "1: a\n2: b\n".into(),
        start_line: 1,
        end_line: 2,
        next_offset: Some(3),
        truncated: true,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 9,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(text.contains("lines 1-2 of 9 total lines"), "text: {text}");
    assert!(text.contains("truncated: true"));
    assert!(text.contains("next_offset: 3"));
    assert!(text.contains("1: a"));
}

/// 空文件与目录列表的文本形状。
#[test]
fn read_text_distinguishes_empty_file_and_directory() {
    let empty = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/e.txt"),
        kind: ReadKind::File,
        content: String::new(),
        start_line: 0,
        end_line: 0,
        next_offset: None,
        truncated: false,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 0,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    assert!(format_for_model(&empty).contains("empty file"));

    let dir = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/dir"),
        kind: ReadKind::Directory,
        content: "[file] a.txt\n".into(),
        start_line: 1,
        end_line: 1,
        next_offset: None,
        truncated: false,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 1,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&dir);
    assert!(text.contains("Listed 1 entries"));
    assert!(text.contains("[file] a.txt"));
}

/// 文件分页：给出剩余行数与可继续的 offset。
#[test]
fn read_file_paged_reports_remaining_lines_and_offset() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/big.rs"),
        kind: ReadKind::File,
        content: "1: a\n".into(),
        start_line: 1,
        end_line: 824,
        next_offset: Some(825),
        truncated: true,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 5000,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(
        text.contains("4176 more lines available with offset=825"),
        "text: {text}"
    );
    assert!(text.contains("next_offset: 825"), "text: {text}");
    assert!(!text.contains("clipped"), "text: {text}");
}

/// 单行截断：明确告诉模型 offset 救不回被切掉的尾部。
#[test]
fn read_file_line_clamp_reports_unrecoverable_tail() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/min.js"),
        kind: ReadKind::File,
        content: "1: x…[truncated]\n".into(),
        start_line: 1,
        end_line: 1,
        next_offset: None,
        truncated: true,
        line_truncated: true,
        entries_truncated: false,
        total_lines: 1,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(
        text.contains(
            "line(s) longer than 2000 characters were clipped; \
             the clipped tail cannot be recovered with offset"
        ),
        "text: {text}"
    );
    assert!(!text.contains("more lines"), "text: {text}");
    assert!(!text.contains("next_offset:"), "text: {text}");
}

/// 分页与单行截断同时出现：两个原因都要报告。
#[test]
fn read_file_reports_paging_and_clamp_together() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/mixed.txt"),
        kind: ReadKind::File,
        content: "1: x…[truncated]\n".into(),
        start_line: 1,
        end_line: 100,
        next_offset: Some(101),
        truncated: true,
        line_truncated: true,
        entries_truncated: false,
        total_lines: 1000,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(
        text.contains("900 more lines available with offset=101"),
        "text: {text}"
    );
    assert!(
        text.contains("clipped; the clipped tail cannot be recovered with offset"),
        "text: {text}"
    );
}

/// 目录分页：给出剩余条目数与继续 offset。
#[test]
fn read_directory_paged_reports_remaining_entries() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/dir"),
        kind: ReadKind::Directory,
        content: "[file] a\n".into(),
        start_line: 1,
        end_line: 50,
        next_offset: Some(51),
        truncated: true,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 100,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(
        text.contains("50 more entries available with offset=51"),
        "text: {text}"
    );
    assert!(!text.contains("collection cap"), "text: {text}");
}

/// 目录收集触顶：即使没有下一页，也要说明 listing 可能不完整。
#[test]
fn read_directory_collection_cap_reports_incomplete_listing() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/huge"),
        kind: ReadKind::Directory,
        content: "[file] a\n".into(),
        start_line: 1,
        end_line: 50_000,
        next_offset: None,
        truncated: true,
        line_truncated: false,
        entries_truncated: true,
        total_lines: 50_000,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(
        text.contains("listing stopped at the 50000-entry collection cap; more entries may exist"),
        "text: {text}"
    );
    assert!(!text.contains("next_offset:"), "text: {text}");
}

/// 目录分页与收集触顶同时出现：先报剩余条目，再报 listing 可能不完整。
#[test]
fn read_directory_reports_paging_and_collection_cap_together() {
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/huge"),
        kind: ReadKind::Directory,
        content: "[file] a\n".into(),
        start_line: 1,
        end_line: 48_800,
        next_offset: Some(48_801),
        truncated: true,
        line_truncated: false,
        entries_truncated: true,
        total_lines: 50_000,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let text = format_for_model(&result);
    assert!(
        text.contains(
            "1200 more entries available with offset=48801; \
             listing stopped at the 50000-entry collection cap; more entries may exist"
        ),
        "text: {text}"
    );
    assert!(text.contains("next_offset: 48801"), "text: {text}");
}

/// 落库 JSON 携带两个精确截断字段（文件与目录各自独立）。
#[test]
fn read_json_carries_truncation_flags() {
    let file = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/min.js"),
        kind: ReadKind::File,
        content: "1: x…[truncated]\n".into(),
        start_line: 1,
        end_line: 1,
        next_offset: None,
        truncated: true,
        line_truncated: true,
        entries_truncated: false,
        total_lines: 1,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&file).expect("json")).expect("parse");
    assert_eq!(value["truncated"], true);
    assert_eq!(value["line_truncated"], true);
    assert_eq!(value["entries_truncated"], false);

    let directory = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/huge"),
        kind: ReadKind::Directory,
        content: "[file] a\n".into(),
        start_line: 1,
        end_line: 50_000,
        next_offset: None,
        truncated: true,
        line_truncated: false,
        entries_truncated: true,
        total_lines: 50_000,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&directory).expect("json")).expect("parse");
    assert_eq!(value["truncated"], true);
    assert_eq!(value["line_truncated"], false);
    assert_eq!(value["entries_truncated"], true);
}

/// 搜索文本含命中、计数与截断标志；无命中时明确说明。
#[test]
fn search_text_reports_matches_and_truncation() {
    let result = ToolExecutionResult::Search {
        matches: vec![SearchMatch {
            path: PathBuf::from("/tmp/a.txt"),
            line: 3,
            text: "needle".into(),
            line_truncated: false,
        }],
        truncated: true,
        files_scanned: 12,
    };
    let text = format_for_model(&result);
    assert!(text.contains("Found 1 match"));
    assert!(text.contains("/tmp/a.txt:3: needle"));
    assert!(text.contains("truncated: true"));

    let empty = ToolExecutionResult::Search {
        matches: Vec::new(),
        truncated: false,
        files_scanned: 3,
    };
    assert!(format_for_model(&empty).contains("no matches"));
}

/// `edit` 文本逐文件给出动作与增删；`partial` 显式呈现。
#[test]
fn edit_text_lists_each_change() {
    let result = ToolExecutionResult::Edit {
        changes: vec![
            FileChange {
                path: PathBuf::from("/tmp/a.txt"),
                added: 2,
                removed: 1,
                kind: FileChangeKind::Updated,
                diff: None,
                external_change_warning: false,
            },
            FileChange {
                path: PathBuf::from("/tmp/b.txt"),
                added: 0,
                removed: 0,
                kind: FileChangeKind::Moved {
                    to: PathBuf::from("/tmp/c.txt"),
                },
                diff: None,
                external_change_warning: false,
            },
        ],
        partial: true,
        skipped_noops: Vec::new(),
    };
    let text = format_for_model(&result);
    assert!(text.contains("updated /tmp/a.txt (+2 -1)"));
    assert!(text.contains("moved /tmp/b.txt -> /tmp/c.txt"));
    assert!(text.contains("partial: true"));
}

/// 失败文本含错误码与已提交变更，并明确不是回滚。
#[test]
fn failure_text_reports_partial_application() {
    let result = ToolExecutionResult::Failed {
        code: ToolErrorCode::PatchContextMismatch,
        message: "context mismatch".into(),
        changes: vec![FileChange {
            path: PathBuf::from("/tmp/a.txt"),
            added: 1,
            removed: 1,
            kind: FileChangeKind::Updated,
            diff: None,
            external_change_warning: false,
        }],
    };
    let text = format_for_model(&result);
    assert!(text.contains("patch_context_mismatch"));
    assert!(text.contains("partially applied"));
    assert!(text.contains("not a rollback"));
    assert!(text.contains("updated /tmp/a.txt"));

    let plain = ToolExecutionResult::Failed {
        code: ToolErrorCode::NotFound,
        message: "missing".into(),
        changes: Vec::new(),
    };
    assert!(format_for_model(&plain).contains("no files were changed"));
}

/// 摘要：read 只有范围、search 只有命中数、write 只有计数，均不含内容。
#[test]
fn summaries_hold_only_metadata() {
    let fixture = Fixture::new("output-summary");
    fixture.write("a.txt", "secret\nline\n");
    let ctx = fixture.ctx();

    let read = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let summary = to_summary(&read);
    assert_eq!(summary.range, Some((1, 2)));
    assert_eq!(
        summary.read_lines,
        Some(2),
        "实际读到的行数 = end - start + 1"
    );
    assert_eq!(summary.added, None);
    assert!(!format!("{summary:?}").contains("secret"));

    // 目录读取：种类进 read_kind，条目数**不得**伪装成 matches。
    let directory = to_summary(&execute(&ctx, "read", r#"{"path":"."}"#));
    assert_eq!(directory.range, None, "目录读取没有行区间");
    assert_eq!(directory.read_lines, None, "目录读取没有「读到的行数」");
    assert_eq!(
        directory.read_kind,
        Some(crate::chat::tools::ReadKind::Directory)
    );
    assert_eq!(directory.matches, None, "目录条目数不是搜索命中数");
    assert!(directory.total_lines.is_some_and(|entries| entries > 0));

    let write = execute(&ctx, "write", r#"{"path":"b.txt","content":"x\ny\n"}"#);
    let summary = to_summary(&write);
    assert_eq!(summary.added, Some(2));
    assert_eq!(summary.removed, Some(0));
    assert!(summary.path.is_some());

    let search = execute(&ctx, "search", r#"{"pattern":"secret"}"#);
    let summary = to_summary(&search);
    assert_eq!(summary.matches, Some(1));
    assert!(!format!("{summary:?}").contains("secret"));
}

/// 多文件 edit 的摘要不挑单一路径，只给累计计数。
#[test]
fn multi_file_summary_has_no_single_path() {
    let result = ToolExecutionResult::Edit {
        changes: vec![
            FileChange {
                path: PathBuf::from("/tmp/a.txt"),
                added: 1,
                removed: 0,
                kind: FileChangeKind::Updated,
                diff: None,
                external_change_warning: false,
            },
            FileChange {
                path: PathBuf::from("/tmp/b.txt"),
                added: 2,
                removed: 2,
                kind: FileChangeKind::Updated,
                diff: None,
                external_change_warning: false,
            },
        ],
        partial: false,
        skipped_noops: Vec::new(),
    };
    let summary = to_summary(&result);
    assert_eq!(summary.path, None);
    assert_eq!(summary.added, Some(3));
    assert_eq!(summary.removed, Some(2));
}

/// `Edit.partial` 必须进 UI 摘要（否则模型看到的 `partial: true` 在界面上完全消失）。
#[test]
fn edit_summary_reports_partial() {
    let result = ToolExecutionResult::Edit {
        changes: vec![FileChange {
            path: PathBuf::from("/tmp/a.txt"),
            added: 1,
            removed: 0,
            kind: FileChangeKind::Updated,
            diff: None,
            external_change_warning: false,
        }],
        partial: true,
        skipped_noops: Vec::new(),
    };
    let summary = to_summary(&result);
    assert!(summary.partial, "partial 必须透传进摘要");
    assert!(
        !to_app_summary(&summary).is_empty(),
        "partial 也是可展示信息，摘要不得判空"
    );
}

/// 落库 JSON：read / search / edit 三个变体结构完整。
#[test]
fn result_json_covers_every_variant() {
    let read = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/a.txt"),
        kind: ReadKind::File,
        content: "1: a\n".into(),
        start_line: 1,
        end_line: 1,
        next_offset: None,
        truncated: false,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 1,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&read).expect("json")).expect("parse");
    assert_eq!(value["tool"], "read");
    assert_eq!(value["kind"], "file");
    assert_eq!(value["total_lines"], 1);

    let search = ToolExecutionResult::Search {
        matches: vec![SearchMatch {
            path: PathBuf::from("/tmp/a.txt"),
            line: 1,
            text: "a".into(),
            line_truncated: false,
        }],
        truncated: false,
        files_scanned: 1,
    };
    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&search).expect("json")).expect("parse");
    assert_eq!(value["tool"], "search");
    assert_eq!(value["matches"][0]["line"], 1);

    let edit = ToolExecutionResult::Edit {
        changes: vec![FileChange {
            path: PathBuf::from("/tmp/a.txt"),
            added: 1,
            removed: 1,
            kind: FileChangeKind::Moved {
                to: PathBuf::from("/tmp/b.txt"),
            },
            diff: None,
            external_change_warning: false,
        }],
        partial: false,
        skipped_noops: Vec::new(),
    };
    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&edit).expect("json")).expect("parse");
    assert_eq!(value["tool"], "edit");
    assert_eq!(value["changes"][0]["kind"], "moved");
    assert_eq!(value["changes"][0]["to"], "/tmp/b.txt");

    let failed = ToolExecutionResult::Failed {
        code: ToolErrorCode::NoChanges,
        message: "no changes".into(),
        changes: Vec::new(),
    };
    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&failed).expect("json")).expect("parse");
    assert_eq!(value["tool"], "error");
    assert_eq!(value["code"], "no_changes");
    assert_eq!(value["changes"], serde_json::json!([]));
}

/// 联网搜索结果：正文原样进模型文本，摘要只带查询条数，落库键名稳定。
#[test]
fn web_search_text_summary_and_json() {
    use crate::chat::tools::web_search::{
        QuerySearchOutcome, SearchDepth, WebSearchProvider, WebSearchToolResult,
    };

    let result = ToolExecutionResult::WebSearch(Box::new(WebSearchToolResult {
        queries: vec!["first".into(), "second".into()],
        num_results: 4,
        search_type: SearchDepth::Deep,
        provider: WebSearchProvider::Tavily,
        outcomes: vec![
            QuerySearchOutcome {
                query: "first".into(),
                provider: Some(WebSearchProvider::Tavily),
                output: "first body".into(),
                error: None,
                timed_out: false,
            },
            QuerySearchOutcome {
                query: "second".into(),
                provider: None,
                output: String::new(),
                error: Some("boom".into()),
                timed_out: false,
            },
        ],
        text: "### 1. \"first\"\nfirst body\n\n### 2. \"second\"\n[Search failed: boom]".into(),
        truncated: false,
        duration_ms: 840,
    }));

    assert_eq!(
        format_for_model(&result),
        "### 1. \"first\"\nfirst body\n\n### 2. \"second\"\n[Search failed: boom]"
    );

    let summary = to_summary(&result);
    assert_eq!(
        summary.path, None,
        "查询词不得进 path（path 会被当成文件路径相对化）"
    );
    assert_eq!(summary.matches, Some(2));
    assert!(!summary.truncated);

    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&result).expect("json")).expect("parse");
    assert_eq!(value["tool"], "web_search");
    assert_eq!(value["queries"], serde_json::json!(["first", "second"]));
    assert_eq!(value["num_results"], 4);
    assert_eq!(value["search_type"], "deep");
    assert_eq!(value["provider"], "tavily");
    assert_eq!(value["truncated"], false);
    assert_eq!(value["duration_ms"], 840);
    assert!(
        value["text"]
            .as_str()
            .unwrap_or_default()
            .contains("first body")
    );
}

#[test]
fn shell_verification_summary_distinguishes_zero_tests_compile_errors_failures_and_timeout() {
    // P9/P17：exit 0 但全部 suite 为 0 passed; 0 failed; 0 ignored -> 明确标注 No tests matched。
    let zero_out = "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 8800 filtered out\n";
    let zero_summary = summarize_shell_verification("exited", Some(0), zero_out, false)
        .expect("zero matched tests must warn");
    assert!(zero_summary.contains("No tests matched"));

    // 截断输出末尾仅剩 0 passed; 0 failed 时不得误报 No tests matched。
    assert!(summarize_shell_verification("exited", Some(0), zero_out, true).is_none());

    // 全部用例被 ignored 时也不误报 No tests matched。
    let ignored_out = "running 5 tests\ntest result: ok. 0 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out\n";
    assert!(summarize_shell_verification("exited", Some(0), ignored_out, false).is_none());

    // 多 suite 中只要有一个 suite 跑过测试且全部 ok/0 failed，给出总通过汇总。
    let mixed_out = "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored\n\
                     running 3 tests\ntest result: ok. 3 passed; 0 failed; 0 ignored\n";
    let mixed_summary = summarize_shell_verification("exited", Some(0), mixed_out, false)
        .expect("multi-suite rollup");
    assert!(!mixed_summary.contains("No tests matched"));
    assert!(mixed_summary.contains("all 2 test suites passed (3 passed, 0 failed)"));

    // P1-1 回归：exit 0（如 `cargo test || true`）但含 FAILED 套件时绝不谎报 0 failed。
    let masked_fail_out = "test result: FAILED. 2 passed; 1 failed; 0 ignored\n\
                           test result: ok. 3 passed; 0 failed; 0 ignored\n";
    let masked_summary = summarize_shell_verification("exited", Some(0), masked_fail_out, false)
        .expect("masked failure must warn");
    assert!(masked_summary.contains("1 failed"));
    assert!(!masked_summary.contains("0 failed"));

    // sh_12 场景：编译/配置结构体缺字段（exit 101）。
    let compile_out = "error[E0063]: missing field `base_url` in initializer of `ProviderConfig`\n  --> src/config/tests.rs:42:5\n";
    let compile_summary = summarize_shell_verification("exited", Some(101), compile_out, false)
        .expect("compile error summary");
    assert!(compile_summary.contains("exit 101"));
    assert!(compile_summary.contains("error[E0063]"));

    // sh_32 场景（含真实 Cargo 尾行 `error: test failed`）：绝不能被 `error:` 抢先吞掉失败测试列表！
    let fail_out = "running 4 tests\n\
                    test work_mode::tests::build_review_keeps_plan ... FAILED\n\
                    test work_mode::tests::plan_blocks_write ... FAILED\n\
                    test result: FAILED. 2 passed; 2 failed; 0 ignored\n\
                    error: test failed, to rerun pass `--lib`\n";
    let fail_summary = summarize_shell_verification("exited", Some(101), fail_out, false)
        .expect("test failure summary");
    assert!(fail_summary.contains("exit 101"));
    assert!(fail_summary.contains("work_mode::tests::build_review_keeps_plan"));
    assert!(fail_summary.contains("work_mode::tests::plan_blocks_write"));
    assert!(fail_summary.contains("2 passed; 2 failed"));

    // 普通非零退出、取消/停止、超时与中断各自给出明确英文摘要。
    let plain_nonzero = summarize_shell_verification("exited", Some(1), "no match\n", false)
        .expect("plain non-zero summary");
    assert!(plain_nonzero.contains("exit code 1"));
    let cancelled_summary =
        summarize_shell_verification("cancelled", None, "", false).expect("cancelled summary");
    assert!(cancelled_summary.contains("stopped/cancelled"));
    let timeout_summary =
        summarize_shell_verification("timed_out", None, "", false).expect("timeout summary");
    assert!(timeout_summary.contains("timed out"));
    let interrupted_summary =
        summarize_shell_verification("interrupted", None, "", false).expect("interrupted summary");
    assert!(interrupted_summary.contains("interrupted"));

    // B1/B2: rtk 压缩输出省略 `test <name> ... FAILED`，保留 `---- <name> stdout ----` 与 `test result: FAILED.`。
    let rtk_fail = "cargo test: 12 passed, 8833 filtered out (1 suite, 0.00s)\n\
                    ---- ui::right_panel::todo::tests::edit_row stdout ----\n\
                    assertion failed\n\
                    test result: FAILED. 71 passed; 6 failed; 0 ignored; 0 measured\n";
    let rtk_summary = summarize_shell_verification("failed", Some(101), rtk_fail, false)
        .expect("rtk failure summary");
    assert!(rtk_summary.contains("exit 101"), "{rtk_summary}");
    assert!(
        rtk_summary.contains("ui::right_panel::todo::tests::edit_row"),
        "{rtk_summary}"
    );
    assert!(rtk_summary.contains("6 failed"), "{rtk_summary}");

    // B3: 链接器错误（macOS ld / clang）必须明确归类为 linker error。
    let linker_fail = "  ld: symbol(s) not found for architecture arm64\n\
                       clang: error: linker command failed with exit code 1 (use -v to see invocation)\n";
    let linker_summary = summarize_shell_verification("failed", Some(101), linker_fail, true)
        .expect("linker failure summary");
    assert!(
        linker_summary.contains("linker error (exit 101)"),
        "{linker_summary}"
    );
    assert!(
        linker_summary.contains("ld: symbol(s) not found"),
        "{linker_summary}"
    );
    assert!(
        linker_summary.contains("exit code 1"),
        "linker summary must preserve inner linker exit code: {linker_summary}"
    );

    // P2-6: 测试断言输出中若包含 `ld: symbol(s) not found`，必须优先归类为 test failure。
    let test_printing_ld = "test output::tests::linker_case ... FAILED\n\
                            ---- output::tests::linker_case stdout ----\n\
                            ld: symbol(s) not found for architecture arm64\n\
                            test result: FAILED. 1 passed; 1 failed; 0 ignored\n";
    let test_over_ld = summarize_shell_verification("failed", Some(101), test_printing_ld, false)
        .expect("test failure summary");
    assert!(
        test_over_ld.starts_with("test failure (exit 101)"),
        "test failure must take precedence over linker text in stdout: {test_over_ld}"
    );

    // P2-6: 紧凑格式 `test result: FAILED. 2 passed; 1 failed`（无尾随分号）在 exit 0 下必须告警。
    let compact_masked = "test result: FAILED. 2 passed; 1 failed\n";
    let masked = summarize_shell_verification("completed", Some(0), compact_masked, false)
        .expect("masked failure warning");
    assert!(
        masked.contains("warning: exit code 0"),
        "compact FAILED line without trailing semicolon must warn: {masked}"
    );

    // B5: 退出码缺失时明确提示 Exit status unavailable。
    let missing_code = summarize_shell_verification("failed", None, "partial output", false)
        .expect("missing code");
    assert!(
        missing_code.contains("Exit status unavailable"),
        "{missing_code}"
    );
}

/// 同批次混合命中 Exa 与 Tavily：落库 `provider` 必须是 `exa+tavily`。
#[test]
fn mixed_provider_batch_reports_both_engines_in_json() {
    use crate::chat::tools::web_search::{
        QuerySearchOutcome, SearchDepth, WebSearchProvider, WebSearchToolResult,
    };

    let result = ToolExecutionResult::WebSearch(Box::new(WebSearchToolResult {
        queries: vec!["exa one".into(), "tavily two".into()],
        num_results: 4,
        search_type: SearchDepth::Auto,
        provider: WebSearchProvider::Exa,
        outcomes: vec![
            QuerySearchOutcome {
                query: "exa one".into(),
                provider: Some(WebSearchProvider::Exa),
                output: "exa body".into(),
                error: None,
                timed_out: false,
            },
            QuerySearchOutcome {
                query: "tavily two".into(),
                provider: Some(WebSearchProvider::Tavily),
                output: "tavily body".into(),
                error: None,
                timed_out: false,
            },
        ],
        text: "### 1. \"exa one\"\nexa body\n\n### 2. \"tavily two\"\ntavily body".into(),
        truncated: false,
        duration_ms: 12,
    }));

    let value: serde_json::Value =
        serde_json::from_str(&to_result_json(&result).expect("json")).expect("parse");
    assert_eq!(value["provider"], "exa+tavily");
}

/// 超大搜索结果：只裁 `text` 正文，查询与提供商元数据保留，并标记截断。
#[test]
fn oversized_web_search_json_shrinks_text_only() {
    use crate::chat::tools::web_search::{SearchDepth, WebSearchProvider, WebSearchToolResult};

    let result = ToolExecutionResult::WebSearch(Box::new(WebSearchToolResult {
        queries: vec!["huge".into()],
        num_results: 8,
        search_type: SearchDepth::Auto,
        provider: WebSearchProvider::Exa,
        outcomes: Vec::new(),
        text: "x".repeat(super::MAX_TOOL_RESULT_BYTES + 1024),
        truncated: true,
        duration_ms: 1200,
    }));

    let json = to_result_json(&result).expect("json");
    assert!(
        json.len() <= super::MAX_TOOL_RESULT_BYTES,
        "json: {}",
        json.len()
    );
    let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
    assert_eq!(value["truncated"], true);
    assert_eq!(value["provider"], "exa");
    assert_eq!(value["queries"], serde_json::json!(["huge"]));
}

/// 超大 read 结果的 JSON 被截断，且两个精确截断字段在存储截断后仍保留。
#[test]
fn oversized_read_json_preserves_truncation_flags() {
    let content = "x".repeat(super::MAX_TOOL_RESULT_BYTES + 1024);
    let result = ToolExecutionResult::Read {
        path: PathBuf::from("/tmp/big.txt"),
        kind: ReadKind::File,
        content,
        start_line: 1,
        end_line: 1,
        next_offset: Some(2),
        truncated: false,
        line_truncated: true,
        entries_truncated: false,
        total_lines: 10,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let json = to_result_json(&result).expect("json");
    assert!(json.len() <= super::MAX_TOOL_RESULT_BYTES);
    let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
    assert_eq!(value["truncated"], true);
    assert_eq!(value["line_truncated"], true);
    assert_eq!(value["entries_truncated"], false);
    assert_eq!(value["next_offset"], 2);
}

/// 搜索命中过多时 JSON 只保留部分条目但仍带截断标志。
#[test]
fn many_matches_shrink_but_keep_flag() {
    // 命中条目的文本足够大，使整份 JSON 超过落库上限。
    let matches: Vec<SearchMatch> = (0..6000)
        .map(|index| SearchMatch {
            path: PathBuf::from(format!("/tmp/file{index}.txt")),
            line: index + 1,
            text: "y".repeat(300),
            line_truncated: false,
        })
        .collect();
    let result = ToolExecutionResult::Search {
        matches,
        truncated: false,
        files_scanned: 6000,
    };
    let json = to_result_json(&result).expect("json");
    assert!(
        json.len() <= super::MAX_TOOL_RESULT_BYTES,
        "json length {} exceeds limit",
        json.len()
    );
    let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
    assert_eq!(value["truncated"], true);
}

// ===== 写端 / 读端 JSON 形状往返（review §4 P3-2 的总闸门）=====

/// chat 层摘要 → app 层摘要（与事件层 `view_summary` 同口径的测试侧映射）。
///
/// `to_summary` 返回 `chat::Tools::ToolSummary`，而往返的另一端
/// （`from_arguments` / `absorb_result_json`）是 app 层类型；这里逐字段列出，
/// **不写** `..Default::default()`：任何一层新增字段都会让本测试编译失败。
fn to_app_summary(summary: &super::super::types::ToolSummary) -> AppToolSummary {
    AppToolSummary {
        path: summary.path.clone(),
        range: summary.range,
        added: summary.added,
        removed: summary.removed,
        matches: summary.matches,
        pattern: summary.pattern.clone(),
        read_kind: summary.read_kind,
        read_lines: summary.read_lines,
        total_lines: summary.total_lines,
        truncated: summary.truncated,
        partial: summary.partial,
        counts_known: summary.counts_known,
        simplified: summary.simplified,
        omitted_files: summary.omitted_files,
    }
}

/// 一条往返用例：真实工具参数 + 真实执行结果。
struct RoundTripCase {
    /// 用例名（失败时直接指出是哪个工具/哪种形状）。
    name: &'static str,
    /// 模型给出的真实调用参数（`edit` 是 patch 文本）。
    arguments: &'static str,
    /// 真实 `ToolExecutionResult`。
    result: ToolExecutionResult,
}

/// 表驱动的写端↔读端形状往返：`to_summary` 与
/// `from_arguments(参数).absorb_result_json(&to_result_json(结果))` 必须逐字段相等。
///
/// 这是 P1-1 / P1-4 / G14 那类 bug 的**总闸门**：`to_result_json`（写端）与
/// `absorb_result_json`（读端）互为镜像，字段名/嵌套形状一变就静默漂移，编译器不管。
/// 任何一侧改名、加减嵌套层、改 `kind` 取值，这条测试都会立刻失败。
///
/// 两个例外，都写在断言里：
/// - **`pattern`**：只来自调用参数（结果体不带它）。两侧的 `pattern` 要么同为 `None`，
///   要么由同一份参数派生（`search`），因此仍要求严格相等——它证明「读端不会把
///   `pattern` 从结果体里编出来」。
/// - **`path`**：写端 `to_summary` 给的是**执行后解析出的绝对路径**，读端
///   `from_arguments` 优先保留**模型原文里的相对路径**（展示口径：重进会话要显示模型
///   当初写的那个路径）。实时路径同样先跑 `from_arguments().absorb_summary()`，
///   所以真实的两条路径在这里也是等价的——第二层断言（`live_merged == reload_merged`）
///   连 `path` 一起严格比较，正是 P2-1 / P2-8 的口径。
#[test]
fn to_result_json_round_trips_into_summary() {
    let cases = vec![
        RoundTripCase {
            name: "read:file-with-offset-and-limit",
            arguments: r#"{"path":"src/a.rs","offset":12,"limit":29}"#,
            result: ToolExecutionResult::Read {
                path: PathBuf::from("/w/src/a.rs"),
                kind: ReadKind::File,
                content: "12: x\n".into(),
                start_line: 12,
                end_line: 40,
                next_offset: Some(41),
                truncated: true,
                line_truncated: false,
                entries_truncated: false,
                total_lines: 1000,
                version: None,
                image: None,
                offset_past_eof: None,
                large_file_slice: false,
                skill: None,
            },
        },
        RoundTripCase {
            name: "read:file-without-range-args",
            arguments: r#"{"path":"src/b.rs"}"#,
            result: ToolExecutionResult::Read {
                path: PathBuf::from("/w/src/b.rs"),
                kind: ReadKind::File,
                content: "1: x\n".into(),
                start_line: 1,
                end_line: 40,
                next_offset: None,
                truncated: false,
                line_truncated: false,
                entries_truncated: false,
                total_lines: 40,
                version: None,
                image: None,
                offset_past_eof: None,
                large_file_slice: false,
                skill: None,
            },
        },
        RoundTripCase {
            name: "read:directory",
            arguments: r#"{"path":"src"}"#,
            result: ToolExecutionResult::Read {
                path: PathBuf::from("/w/src"),
                kind: ReadKind::Directory,
                content: "[file] a.rs\n[file] b.rs\n".into(),
                start_line: 1,
                end_line: 2,
                next_offset: None,
                truncated: false,
                line_truncated: false,
                entries_truncated: false,
                total_lines: 2,
                version: None,
                image: None,
                offset_past_eof: None,
                large_file_slice: false,
                skill: None,
            },
        },
        RoundTripCase {
            name: "read:empty-file",
            arguments: r#"{"path":"empty.txt"}"#,
            result: ToolExecutionResult::Read {
                path: PathBuf::from("/w/empty.txt"),
                kind: ReadKind::File,
                content: String::new(),
                start_line: 0,
                end_line: 0,
                next_offset: None,
                truncated: false,
                line_truncated: false,
                entries_truncated: false,
                total_lines: 0,
                version: None,
                image: None,
                offset_past_eof: None,
                large_file_slice: false,
                skill: None,
            },
        },
        RoundTripCase {
            name: "search:with-matches",
            arguments: r#"{"pattern":"fn render","path":"src/ui"}"#,
            result: ToolExecutionResult::Search {
                matches: vec![
                    SearchMatch {
                        path: PathBuf::from("/w/src/ui/a.rs"),
                        line: 3,
                        text: "fn render()".into(),
                        line_truncated: false,
                    },
                    SearchMatch {
                        path: PathBuf::from("/w/src/ui/b.rs"),
                        line: 9,
                        text: "fn render_helper()".into(),
                        line_truncated: true,
                    },
                ],
                truncated: false,
                files_scanned: 42,
            },
        },
        RoundTripCase {
            name: "search:no-match",
            arguments: r#"{"pattern":"没有这个"}"#,
            result: ToolExecutionResult::Search {
                matches: Vec::new(),
                truncated: false,
                files_scanned: 7,
            },
        },
        RoundTripCase {
            name: "search:truncated",
            arguments: r#"{"pattern":"needle"}"#,
            result: ToolExecutionResult::Search {
                matches: vec![SearchMatch {
                    path: PathBuf::from("/w/a.txt"),
                    line: 1,
                    text: "needle".into(),
                    line_truncated: false,
                }],
                truncated: true,
                files_scanned: 20_000,
            },
        },
        RoundTripCase {
            name: "edit:single-file",
            arguments: r#"{"patch":"*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** End Patch"}"#,
            result: ToolExecutionResult::Edit {
                changes: vec![FileChange {
                    path: PathBuf::from("/w/a.rs"),
                    added: 1,
                    removed: 1,
                    kind: FileChangeKind::Updated,
                    diff: None,
                    external_change_warning: false,
                }],
                partial: false,
                skipped_noops: Vec::new(),
            },
        },
        RoundTripCase {
            name: "edit:multi-file",
            arguments: r#"{"patch":"*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** Update File: b.rs\n@@\n-p\n+q\n*** End Patch"}"#,
            result: ToolExecutionResult::Edit {
                changes: vec![
                    FileChange {
                        path: PathBuf::from("/w/a.rs"),
                        added: 3,
                        removed: 1,
                        kind: FileChangeKind::Updated,
                        diff: None,
                        external_change_warning: false,
                    },
                    FileChange {
                        path: PathBuf::from("/w/b.rs"),
                        added: 0,
                        removed: 0,
                        kind: FileChangeKind::Moved {
                            to: PathBuf::from("/w/c.rs"),
                        },
                        diff: None,
                        external_change_warning: false,
                    },
                ],
                partial: true,
                skipped_noops: Vec::new(),
            },
        },
        RoundTripCase {
            name: "edit:partial-single",
            arguments: r#"{"patch":"*** Begin Patch\n*** Add File: new.rs\n+x\n*** End Patch"}"#,
            result: ToolExecutionResult::Edit {
                changes: vec![FileChange {
                    path: PathBuf::from("/w/new.rs"),
                    added: 1,
                    removed: 0,
                    kind: FileChangeKind::Added,
                    diff: None,
                    external_change_warning: false,
                }],
                partial: true,
                skipped_noops: Vec::new(),
            },
        },
        RoundTripCase {
            name: "write:created",
            arguments: r#"{"path":"docs/new.md","content":"a\nb\n"}"#,
            result: ToolExecutionResult::Write {
                path: PathBuf::from("/w/docs/new.md"),
                created: true,
                added: 2,
                removed: 0,
                diff: None,
            },
        },
        RoundTripCase {
            name: "write:overwritten",
            arguments: r#"{"path":"docs/old.md","content":"x\n"}"#,
            result: ToolExecutionResult::Write {
                path: PathBuf::from("/w/docs/old.md"),
                created: false,
                added: 18,
                removed: 4,
                diff: None,
            },
        },
        RoundTripCase {
            name: "failed:with-changes",
            arguments: r#"{"patch":"*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** End Patch"}"#,
            result: ToolExecutionResult::Failed {
                code: ToolErrorCode::PatchContextMismatch,
                message: "hunk lines do not match".into(),
                changes: vec![FileChange {
                    path: PathBuf::from("/w/a.rs"),
                    added: 2,
                    removed: 1,
                    kind: FileChangeKind::Updated,
                    diff: None,
                    external_change_warning: false,
                }],
            },
        },
        RoundTripCase {
            name: "failed:single-change-deleted",
            arguments: r#"{"patch":"*** Begin Patch\n*** Delete File: gone.rs\n*** End Patch"}"#,
            result: ToolExecutionResult::Failed {
                code: ToolErrorCode::NoChanges,
                message: "no changes".into(),
                changes: vec![FileChange {
                    path: PathBuf::from("/w/gone.rs"),
                    added: 0,
                    removed: 7,
                    kind: FileChangeKind::Deleted,
                    diff: None,
                    external_change_warning: false,
                }],
            },
        },
        RoundTripCase {
            name: "failed:without-changes",
            arguments: r#"{"patch":"*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** End Patch"}"#,
            result: ToolExecutionResult::Failed {
                code: ToolErrorCode::PatchInvalid,
                message: "patch must end with '*** End Patch'".into(),
                changes: Vec::new(),
            },
        },
    ];

    for case in cases {
        let live = to_app_summary(&to_summary(&case.result));
        let json = to_result_json(&case.result);
        assert!(
            json.is_some(),
            "{}: 结果必须能落库（None 会让重载路径完全看不到结果）",
            case.name
        );
        let from_args = AppToolSummary::from_arguments(case.arguments);
        let reloaded = from_args.clone().absorb_result_json(json.as_deref());
        // 第一层：写端摘要与读端摘要除 `path` / `pattern` 外必须**逐字段相等**——这就是
        // 「JSON 形状互逆」的断言；任何字段被写端/读端单方面改名都会在这里失败。
        let mut live_result_only = live.clone();
        live_result_only.path = reloaded.path.clone();
        live_result_only.pattern = reloaded.pattern.clone();
        assert_eq!(
            live_result_only, reloaded,
            "{}: 写端 to_result_json 与读端 absorb_result_json 的形状必须互逆",
            case.name
        );
        // `pattern` 只来自参数：`to_summary`（纯结果侧）必须为 None，读端只能由参数
        // 提供同一个值——读端不得从结果体里编造 pattern。
        assert_eq!(
            live.pattern, None,
            "{}: 结果侧摘要不得携带 pattern（它只来自参数）",
            case.name
        );
        assert_eq!(
            reloaded.pattern, from_args.pattern,
            "{}: pattern 只能来自参数（两侧口径必须一致）",
            case.name
        );
        // 第二层：真实的两条路径（实时 `absorb_summary` / 重载 `absorb_result_json`）
        // 连 `path` 一起严格相等——P2-1 / P2-8 的口径。
        let live_merged = from_args.clone().absorb_summary(&live);
        assert_eq!(
            live_merged, reloaded,
            "{}: 实时结算摘要与重进会话摘要必须逐字段一致（含 path）",
            case.name
        );
    }
}

/// 进程结果的模型文本带 `chunk_id` 与 `wall_time_seconds`（对齐 codex 响应头）。
///
/// 这两个字段让模型能区分「这次读到的输出」与「后续轮次」，并判断命令是不是
/// 刚好卡在等待窗口边界——没有它们，`process_state: running` 看起来完全一样。
#[test]
fn process_text_reports_chunk_id_and_wall_time() {
    let result = ToolExecutionResult::Process(Box::new(crate::chat::process::ProcessResult {
        kind: crate::chat::process::ProcessResultKind::ExecCommand,
        session_id: 7,
        command: "cargo test".into(),
        cwd: "/workspace".into(),
        tty: false,
        state: crate::chat::process::ProcessState::Running,
        exit_code: None,
        output: "running\n".into(),
        output_start: 0,
        output_end: 8,
        dropped_bytes: 0,
        truncated: false,
        input: None,
        wrote_input: false,
        terminate: false,
        chunk_id: "a1b2c3".into(),
        sandbox_retry: None,
        wall_time_ms: 1_250,
        backgrounded: false,
        background_reason: None,
    }));
    let text = format_for_model(&result);
    assert!(text.contains("chunk_id: a1b2c3"), "text: {text}");
    assert!(
        text.contains("wall_time_seconds: 1.2500"),
        "秒数按 codex 口径保留 4 位小数：{text}"
    );
    // 落库 JSON 用同一口径（读写两端形状必须互逆）。
    let json = super::to_result_json(&result).expect("进程结果必须可落库");
    let value: serde_json::Value = serde_json::from_str(&json).expect("落库 JSON");
    assert_eq!(value["chunk_id"], "a1b2c3");
    assert!(
        (value["wall_time_seconds"].as_f64().unwrap_or_default() - 1.25).abs() < 1e-9,
        "JSON 里是秒（浮点）：{json}"
    );
}

/// 分块标识每次调用都不同，且是 6 位十六进制（codex 同款形状）。
#[test]
fn chunk_ids_are_six_hex_digits_and_unique() {
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..32 {
        let id = crate::chat::process::generate_chunk_id();
        assert_eq!(id.len(), 6, "6 位：{id}");
        assert!(
            id.chars().all(|ch| ch.is_ascii_hexdigit()),
            "只含十六进制字符：{id}"
        );
        seen.insert(id);
    }
    assert!(seen.len() > 1, "不同调用不得恒定同一 ID");
}

/// `ask` 的模型文本与 codex 同构：`{"answers":{"<id>":{"answers":[...]}}}`。
#[test]
fn ask_text_is_the_answers_object() {
    let result = ToolExecutionResult::Ask(crate::chat::tools::AskResult {
        questions: vec![
            lx_ask_answered(
                "layout",
                "布局",
                "侧栏用哪种布局？",
                &["双栏", "自己画一版"],
            ),
            lx_ask_answered("color", "配色", "用哪套配色？", &["暖色"]),
        ],
        overall_note: None,
    });
    let text = format_for_model(&result);
    let value: serde_json::Value = serde_json::from_str(&text).expect("ask 文本必须是 JSON");
    assert_eq!(
        value,
        serde_json::json!({
            "answers": {
                "layout": {"answers": ["双栏", "自己画一版"]},
                "color": {"answers": ["暖色"]},
            }
        })
    );
    // 摘要不新增字段：ask 的展示数据走类型化详情。
    assert_eq!(to_summary(&result), Default::default());
}

/// `ask` 落库 JSON 自包含（含题面与答案），且绝不携带 preview。
#[test]
fn ask_result_json_is_self_contained_without_preview() {
    let result = ToolExecutionResult::Ask(crate::chat::tools::AskResult {
        questions: vec![lx_ask_answered("q", "问", "选哪个？", &["A"])],
        overall_note: None,
    });
    let json = to_result_json(&result).expect("json");
    assert!(
        !json.contains("preview"),
        "落库 JSON 不得带 preview：{json}"
    );
    let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
    assert_eq!(value["tool"], "ask");
    assert_eq!(value["questions"][0]["id"], "q");
    assert_eq!(value["questions"][0]["header"], "问");
    assert_eq!(value["questions"][0]["question"], "选哪个？");
    assert_eq!(value["questions"][0]["answers"], serde_json::json!(["A"]));
    assert!(value["questions"][0].get("note").is_none());
    assert!(value.get("overall_note").is_none());
}

#[test]
fn ask_notes_are_serialized_only_when_present() {
    let mut with_note = lx_ask_answered("q", "问", "选哪个？", &["A"]);
    with_note.note = Some("keep sidebar".into());
    let result = ToolExecutionResult::Ask(crate::chat::tools::AskResult {
        questions: vec![with_note],
        overall_note: Some("prioritize minimal diff".into()),
    });
    let text = format_for_model(&result);
    let value: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["answers"]["q"]["answers"], serde_json::json!(["A"]));
    assert_eq!(value["answers"]["q"]["note"], "keep sidebar");
    assert_eq!(value["overall_note"], "prioritize minimal diff");
    let stored: serde_json::Value =
        serde_json::from_str(&to_result_json(&result).expect("stored")).expect("json");
    assert_eq!(stored["questions"][0]["note"], "keep sidebar");
    assert_eq!(stored["overall_note"], "prioritize minimal diff");
}

/// 构造一条作答记录（测试辅助）。
fn lx_ask_answered(
    id: &str,
    header: &str,
    question: &str,
    answers: &[&str],
) -> crate::chat::tools::AnsweredQuestion {
    crate::chat::tools::AnsweredQuestion {
        id: id.to_string(),
        header: header.to_string(),
        question: question.to_string(),
        answers: answers.iter().map(|answer| answer.to_string()).collect(),
        note: None,
    }
}

/// 用户停止的等待目标：结果必须明确告知模型不要再等，而不是让它反复重试。
#[test]
fn subagent_wait_marks_user_stopped_targets_and_skips_retry() {
    use crate::chat::agent::{AgentRole, AgentStatusView, SubagentOutcome, WaitMode};

    let waited = ToolExecutionResult::Subagent(Box::new(SubagentOutcome::Waited {
        timed_out: false,
        agents: vec![AgentStatusView {
            agent_id: "sub-a".into(),
            nickname: Some("Turing".into()),
            agent_path: Some("/root/turing".into()),
            title: "inspect".into(),
            role: AgentRole::Explorer,
            status: "stopped".into(),
            stopped_by_user: true,
            report: None,
            progress: None,
        }],
        all: true,
        mode: WaitMode::All,
    }));
    let text = format_for_model(&waited);
    assert!(
        text.contains("note: 1 agent(s) were stopped by the user"),
        "{text}"
    );
    assert!(text.contains("do not wait for them again"), "{text}");
    assert!(text.contains("status=stopped"), "{text}");
    assert!(text.contains("stopped_by_user=true"), "{text}");
}

/// `list_agents(include_private=true)` 的私聊转录必须进入模型可见文本。
#[test]
fn subagent_list_renders_private_tail_only_when_present() {
    use crate::chat::agent::{AgentListItemView, AgentRole, SubagentOutcome};

    let item = |id: &str, tail: Option<&str>| AgentListItemView {
        agent_id: id.into(),
        nickname: None,
        agent_path: None,
        role: AgentRole::Explorer,
        title: "inspect".into(),
        status: "completed".into(),
        stopped_by_user: false,
        queued_count: 0,
        private_tail: tail.map(str::to_string),
    };
    let listed = ToolExecutionResult::Subagent(Box::new(SubagentOutcome::Listed {
        agents: vec![
            item(
                "sub-private",
                Some("user: secret\nassistant: private reply"),
            ),
            item("sub-plain", None),
        ],
    }));
    let text = format_for_model(&listed);
    assert!(
        text.contains("private_tail:\nuser: secret\nassistant: private reply\n"),
        "text: {text}"
    );
    assert_eq!(
        text.matches("private_tail:").count(),
        1,
        "默认列表项不得有转录：{text}"
    );
}

/// 系统提示承诺 `list_agents` 标记用户停止；模型可见文本必须真的带上该字段。
#[test]
fn subagent_list_marks_user_stopped_targets() {
    use crate::chat::agent::{AgentListItemView, AgentRole, SubagentOutcome};

    let mut item = AgentListItemView {
        agent_id: "sub-a".into(),
        nickname: Some("Turing".into()),
        agent_path: Some("/root/turing".into()),
        role: AgentRole::Explorer,
        title: "inspect".into(),
        status: "stopped".into(),
        stopped_by_user: true,
        queued_count: 0,
        private_tail: None,
    };
    let listed = ToolExecutionResult::Subagent(Box::new(SubagentOutcome::Listed {
        agents: vec![item.clone()],
    }));
    let text = format_for_model(&listed);
    assert!(text.contains("status=stopped"), "{text}");
    assert!(text.contains("stopped_by_user=true"), "{text}");

    item.stopped_by_user = false;
    let listed =
        ToolExecutionResult::Subagent(Box::new(SubagentOutcome::Listed { agents: vec![item] }));
    let text = format_for_model(&listed);
    assert!(!text.contains("stopped_by_user=true"), "{text}");
}

#[test]
fn process_text_includes_sandbox_approval_summaries() {
    use crate::chat::process::{ProcessResult, ProcessResultKind, ProcessState};
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxRetry};

    let make = |cmd: &str, retry: SandboxRetry| {
        ToolExecutionResult::Process(Box::new(ProcessResult {
            kind: ProcessResultKind::ExecCommand,
            session_id: 1,
            command: cmd.into(),
            cwd: "/ws".into(),
            tty: false,
            state: ProcessState::Exited { code: Some(0) },
            exit_code: Some(0),
            output: "ok\n".into(),
            output_start: 0,
            output_end: 3,
            dropped_bytes: 0,
            truncated: false,
            input: None,
            wrote_input: false,
            terminate: false,
            chunk_id: "a1b2c3".into(),
            sandbox_retry: Some(retry),
            wall_time_ms: 5,
            backgrounded: false,
            background_reason: None,
        }))
    };

    let once_escalation = format_for_model(&make(
        "cargo publish --dry-run",
        SandboxRetry {
            approved: true,
            for_session: false,
            kind: SandboxApprovalKind::Escalation,
            additional: false,
            prefix_range: None,
        },
    ));
    assert!(
        once_escalation.contains("approved once"),
        "{once_escalation}"
    );

    let session_escalation = format_for_model(&make(
        "cargo publish --dry-run",
        SandboxRetry {
            approved: true,
            for_session: true,
            kind: SandboxApprovalKind::Escalation,
            additional: false,
            prefix_range: Some((0, 13)),
        },
    ));
    assert!(
        session_escalation.contains("approved for session: cargo publish"),
        "{session_escalation}"
    );

    let additional_once = format_for_model(&make(
        "curl https://example.com",
        SandboxRetry {
            approved: true,
            for_session: false,
            kind: SandboxApprovalKind::Escalation,
            additional: true,
            prefix_range: None,
        },
    ));
    assert!(
        additional_once.contains("additional sandbox permissions approved once"),
        "{additional_once}"
    );

    let retry_session = format_for_model(&make(
        "touch ~/x",
        SandboxRetry {
            approved: true,
            for_session: true,
            kind: SandboxApprovalKind::Retry,
            additional: false,
            prefix_range: None,
        },
    ));
    assert!(
        retry_session.contains("sandbox denied the first attempt; retried with escalation")
            && retry_session.contains("approved for session: touch ~/x"),
        "{retry_session}"
    );
}

#[test]
fn hybrid_outcome_delegates_model_text_summary_and_json() {
    use crate::chat::hybrid::HybridOutcome;

    let outcome = HybridOutcome::Spawned {
        agent_id: "ext_01".into(),
        provider: "opencode".into(),
        title: "Audit auth".into(),
        acp_session_id: "ses_1".into(),
        cwd: "/ws".into(),
        model: None,
    };
    let result = ToolExecutionResult::Hybrid(Box::new(outcome.clone()));
    assert!(!result.is_failure());
    assert_eq!(format_for_model(&result), outcome.format_for_model());
    assert_eq!(
        to_summary(&result).path.as_deref(),
        Some(outcome.summary().as_str())
    );
    let json_text = to_result_json(&result).expect("json");
    let parsed: serde_json::Value = serde_json::from_str(&json_text).expect("parse");
    assert_eq!(parsed, outcome.to_json());
}

#[test]
fn change_directory_text_summary_and_json() {
    let changed = ToolExecutionResult::ChangeDirectory {
        from: PathBuf::from("/ws/a"),
        to: PathBuf::from("/ws/b"),
        changed: true,
        reason: Some("work on backend".into()),
    };
    assert!(!changed.is_failure());
    assert_eq!(
        format_for_model(&changed),
        "Changed working directory from /ws/a to /ws/b. Relative paths and workspace-write permissions now apply to /ws/b; the previous directory is no longer writable unless you switch back."
    );
    assert_eq!(to_summary(&changed).path.as_deref(), Some("/ws/b"));
    let parsed: serde_json::Value =
        serde_json::from_str(&to_result_json(&changed).expect("json")).expect("parse");
    assert_eq!(
        parsed,
        serde_json::json!({
            "tool": "change_directory",
            "from": "/ws/a",
            "to": "/ws/b",
            "changed": true,
            "reason": "work on backend",
        })
    );

    let unchanged = ToolExecutionResult::ChangeDirectory {
        from: PathBuf::from("/ws/b"),
        to: PathBuf::from("/ws/b"),
        changed: false,
        reason: None,
    };
    assert!(!unchanged.is_failure());
    assert_eq!(
        format_for_model(&unchanged),
        "Working directory is already /ws/b."
    );
    assert_eq!(to_summary(&unchanged).path.as_deref(), Some("/ws/b"));
    let parsed_unchanged: serde_json::Value =
        serde_json::from_str(&to_result_json(&unchanged).expect("json")).expect("parse");
    assert_eq!(
        parsed_unchanged,
        serde_json::json!({
            "tool": "change_directory",
            "from": "/ws/b",
            "to": "/ws/b",
            "changed": false,
        })
    );
    assert!(parsed_unchanged.get("reason").is_none());
}

#[test]
fn subagent_wait_formats_early_fail_and_timeout_action_hints() {
    use crate::chat::agent::{AgentRole, AgentStatusView, SubagentOutcome, WaitMode};

    let early_fail = ToolExecutionResult::Subagent(Box::new(SubagentOutcome::Waited {
        timed_out: false,
        agents: vec![
            AgentStatusView {
                agent_id: "sub-fail".into(),
                nickname: Some("Archimedes".into()),
                agent_path: Some("/root/archimedes".into()),
                title: "scan A".into(),
                role: AgentRole::Explorer,
                status: "failed".into(),
                stopped_by_user: false,
                report: Some("[Partial report (failed)] http 429".into()),
                progress: None,
            },
            AgentStatusView {
                agent_id: "sub-run".into(),
                nickname: Some("Ramanujan".into()),
                agent_path: Some("/root/ramanujan".into()),
                title: "scan B".into(),
                role: AgentRole::Explorer,
                status: "running".into(),
                stopped_by_user: false,
                report: None,
                progress: Some(crate::chat::agent::RunningAgentProgress {
                    tool_steps: 3,
                    last_tool: Some("read".into()),
                    elapsed_ms: 14_000,
                }),
            },
        ],
        all: false,
        mode: WaitMode::All,
    }));
    let early_text = format_for_model(&early_fail);
    assert!(early_text.contains("timed_out: false"), "{early_text}");
    assert!(
        early_text.contains(
            "Wait returned early because 1 target(s) failed while 1 target(s) are still running"
        ),
        "{early_text}"
    );
    assert!(
        early_text.contains("progress=(3 tool steps, last: read, 14s elapsed)"),
        "{early_text}"
    );
    assert!(early_text.contains("resume_agent"), "{early_text}");

    let timed_out = ToolExecutionResult::Subagent(Box::new(SubagentOutcome::Waited {
        timed_out: true,
        agents: vec![AgentStatusView {
            agent_id: "sub-run".into(),
            nickname: Some("Ramanujan".into()),
            agent_path: Some("/root/ramanujan".into()),
            title: "scan B".into(),
            role: AgentRole::Explorer,
            status: "running".into(),
            stopped_by_user: false,
            report: None,
            progress: Some(crate::chat::agent::RunningAgentProgress {
                tool_steps: 5,
                last_tool: None,
                elapsed_ms: 30_000,
            }),
        }],
        all: true,
        mode: WaitMode::All,
    }));
    let timeout_text = format_for_model(&timed_out);
    assert!(timeout_text.contains("timed_out: true"), "{timeout_text}");
    assert!(
        timeout_text.contains("progress=(5 tool steps, 30s elapsed)"),
        "{timeout_text}"
    );
    assert!(
        timeout_text.contains("Wait timed out with 1 target(s) still running"),
        "{timeout_text}"
    );
}

/// `read` 命中已注册 Skill 时仅在 `result_json` 中写入可选 `skill` 字段，普通文件零变化，且 `format_for_model` 完全不变。
#[test]
fn read_skill_meta_only_serializes_when_present_and_preserves_model_text() {
    let base = ToolExecutionResult::Read {
        path: PathBuf::from("/users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md"),
        kind: ReadKind::File,
        content: "1: ---\n2: name: lx-grill\n3: ---\n4: body\n".into(),
        start_line: 1,
        end_line: 4,
        next_offset: None,
        truncated: false,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 4,
        version: Some("v1".into()),
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    };
    let with_skill = ToolExecutionResult::Read {
        path: PathBuf::from("/users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md"),
        kind: ReadKind::File,
        content: "1: ---\n2: name: lx-grill\n3: ---\n4: body\n".into(),
        start_line: 1,
        end_line: 4,
        next_offset: None,
        truncated: false,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 4,
        version: Some("v1".into()),
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: Some(Box::new(crate::skills::SkillReadMeta {
            name: "lx-grill".into(),
            scope: "user".into(),
            source: "system".into(),
        })),
    };

    assert_eq!(format_for_model(&base), format_for_model(&with_skill));

    let base_json: serde_json::Value =
        serde_json::from_str(&to_result_json(&base).expect("base json")).expect("parse base");
    assert!(base_json.get("skill").is_none());

    let skill_json: serde_json::Value =
        serde_json::from_str(&to_result_json(&with_skill).expect("skill json"))
            .expect("parse skill");
    assert_eq!(
        skill_json["skill"],
        serde_json::json!({
            "name": "lx-grill",
            "scope": "user",
            "source": "system",
        })
    );
}

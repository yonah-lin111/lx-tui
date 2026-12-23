//! `read` 工具测试：行号、1-based offset/limit、截断、编码边界与错误分支。

use super::super::test_support::*;
use super::super::{ToolContext, ToolErrorCode, ToolExecutionResult, execute};

/// 常量值锁定产品决策：50 KiB / 单行 2000 字符 / 2000 行。
#[test]
fn read_limits_match_opencode() {
    assert_eq!(super::MAX_READ_BYTES, 50 * 1024);
    assert_eq!(super::MAX_READ_LINE_CHARS, 2000);
    assert_eq!(super::MAX_READ_LINES, 2000);
}

/// 读取普通文本文件：行号为 1-based，正文原样。
#[test]
fn reads_file_with_numbered_lines() {
    let fixture = Fixture::new("read-basic");
    fixture.write("a.txt", "alpha\nbeta\ngamma\n");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, start, end, next, truncated, total) = expect_read(&result);
    assert_eq!(content, "1: alpha\n2: beta\n3: gamma\n");
    assert_eq!((start, end), (1, 3));
    assert_eq!(next, None);
    assert!(!truncated);
    assert_eq!(total, 3);
}

/// 绝对路径可直接读取。
#[test]
fn reads_absolute_path() {
    let fixture = Fixture::new("read-absolute");
    let path = fixture.write("a.txt", "only\n");
    let arguments = format!(r#"{{"path":"{}"}}"#, path.display());
    let result = execute(&fixture.ctx(), "read", &arguments);
    assert_eq!(expect_read(&result).0, "1: only\n");
}

/// `offset` / `limit` 都是 1-based，切窗正确。
#[test]
fn offset_and_limit_select_a_window() {
    let fixture = Fixture::new("read-window");
    fixture.write("a.txt", "1\n2\n3\n4\n5\n");
    let result = execute(
        &fixture.ctx(),
        "read",
        r#"{"path":"a.txt","offset":2,"limit":2}"#,
    );
    let (content, start, end, next, truncated, total) = expect_read(&result);
    assert_eq!(content, "2: 2\n3: 3\n");
    assert_eq!((start, end), (2, 3));
    assert_eq!(next, Some(4));
    assert!(truncated, "还有后续行时必须置 truncated");
    assert_eq!(total, 5);

    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt","offset":5}"#);
    let (content, start, end, next, truncated, _) = expect_read(&result);
    assert_eq!(content, "5: 5\n");
    assert_eq!((start, end), (5, 5));
    assert_eq!(next, None);
    assert!(!truncated);
}

/// `offset` 越界降级为成功态软提示（带 `total_lines` 与 `offset_past_eof`），不再作为工具红错。
#[test]
fn offset_out_of_range_is_reported() {
    let fixture = Fixture::new("read-range");
    fixture.write("a.txt", "one\n");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt","offset":2}"#);
    assert!(!result.is_failure(), "越界应返回软提示：{result:?}");
    let text = crate::chat::tools::format_for_model(&result);
    assert!(
        text.contains("exceeds end of file (1 total lines)"),
        "{text}"
    );

    fixture.write("empty.txt", "");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"empty.txt","offset":2}"#);
    assert!(!result.is_failure(), "空文件越界应返回软提示：{result:?}");
    let empty_text = crate::chat::tools::format_for_model(&result);
    assert!(
        empty_text.contains("empty file; requested offset 2 exceeds 0 lines"),
        "{empty_text}"
    );
}

/// 空文件：结果是空正文且不报错。
#[test]
fn empty_file_returns_empty_content() {
    let fixture = Fixture::new("read-empty");
    fixture.write("empty.txt", "");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"empty.txt"}"#);
    let (content, start, end, next, truncated, total) = expect_read(&result);
    assert!(content.is_empty());
    assert_eq!((start, end), (0, 0));
    assert_eq!(next, None);
    assert!(!truncated);
    assert_eq!(total, 0);
}

/// 末行无换行时仍算一行。
#[test]
fn last_line_without_newline_is_counted() {
    let fixture = Fixture::new("read-noeol");
    fixture.write("a.txt", "one\ntwo");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, _, end, _, _, total) = expect_read(&result);
    assert_eq!(content, "1: one\n2: two\n");
    assert_eq!(end, 2);
    assert_eq!(total, 2);
}

/// CRLF 文件的正文不带行尾 `\r`（行号前缀不影响换行风格）。
#[test]
fn crlf_content_has_no_carriage_returns() {
    let fixture = Fixture::new("read-crlf");
    fixture.write_bytes("a.txt", b"one\r\ntwo\r\n");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, _, _, _, _, total) = expect_read(&result);
    assert_eq!(content, "1: one\n2: two\n");
    assert!(!content.contains('\r'));
    assert_eq!(total, 2);
}

/// Unicode 宽字符不被截断（按字符计数而非字节）。
#[test]
fn unicode_wide_characters_are_preserved() {
    let fixture = Fixture::new("read-unicode");
    fixture.write("a.txt", "第一行\n第二行 with 👨‍👩‍👧\n");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, _, _, _, truncated, total) = expect_read(&result);
    assert!(content.contains("1: 第一行"));
    assert!(content.contains("👨‍👩‍👧"));
    assert!(!truncated);
    assert_eq!(total, 2);
}

/// 超长单行按字符截断并显式标记。
#[test]
fn overlong_line_is_truncated_and_flagged() {
    let fixture = Fixture::new("read-longline");
    let long = "a".repeat(super::MAX_READ_LINE_CHARS + 50);
    fixture.write("a.txt", &format!("{long}\n"));
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, _, _, next, truncated, _) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(truncated, "超长行必须置 truncated");
    assert!(line_truncated, "单行截断必须单独标记");
    assert!(!entries_truncated);
    assert_eq!(next, None, "单行文件没有后续行可翻页");
    assert!(content.contains("…[truncated]"));
    assert!(content.chars().count() < long.len());
}

/// 2000 字符是允许的，2001 字符才截断（锁死 `<=` 边界）。
#[test]
fn line_clamp_boundary_is_inclusive() {
    let fixture = Fixture::new("read-clamp-boundary");
    let at_limit = "a".repeat(super::MAX_READ_LINE_CHARS);
    fixture.write("at.txt", &format!("{at_limit}\n"));
    let result = execute(&fixture.ctx(), "read", r#"{"path":"at.txt"}"#);
    let (content, _, _, _, truncated, _) = expect_read(&result);
    let (line_truncated, _) = expect_read_flags(&result);
    assert!(!truncated);
    assert!(!line_truncated);
    assert!(!content.contains("…[truncated]"));

    let over = "a".repeat(super::MAX_READ_LINE_CHARS + 1);
    fixture.write("over.txt", &format!("{over}\n"));
    let result = execute(&fixture.ctx(), "read", r#"{"path":"over.txt"}"#);
    let (content, _, _, _, truncated, _) = expect_read(&result);
    let (line_truncated, _) = expect_read_flags(&result);
    assert!(truncated);
    assert!(line_truncated);
    assert!(content.contains("…[truncated]"));
}

/// 行数超上限：按 `limit` 截断并给出 `next_offset`。
#[test]
fn line_limit_truncates_with_next_offset() {
    let fixture = Fixture::new("read-linelimit");
    let mut text = String::new();
    for index in 1..=10 {
        text.push_str(&format!("line{index}\n"));
    }
    fixture.write("a.txt", &text);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt","limit":3}"#);
    let (content, start, end, next, truncated, total) = expect_read(&result);
    assert_eq!(content.lines().count(), 3);
    assert_eq!((start, end), (1, 3));
    assert_eq!(next, Some(4));
    assert!(truncated);
    assert_eq!(total, 10);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(!line_truncated, "分页不等于单行截断");
    assert!(!entries_truncated);
}

/// 字节上限：超小时按字节截断且仍给 `next_offset`。
#[test]
fn byte_limit_truncates_with_next_offset() {
    let fixture = Fixture::new("read-bytelimit");
    let line = "x".repeat(3000);
    let mut text = String::new();
    for _ in 0..200 {
        text.push_str(&line);
        text.push('\n');
    }
    fixture.write("a.txt", &text);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, _, end, next, truncated, total) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(content.len() <= super::MAX_READ_BYTES);
    assert!(truncated);
    assert!(line_truncated, "3000 字符行会被 2000 字符上限截断");
    assert!(!entries_truncated);
    assert_eq!(next, Some(end + 1));
    assert!(end < total);
}

/// 单行截断与字节截断可以同时发生，两个精确标记都要为真。
#[test]
fn line_and_byte_truncation_can_coexist() {
    let fixture = Fixture::new("read-line-and-bytes");
    let line = "x".repeat(3000);
    let text = format!("{line}\n").repeat(100);
    fixture.write("a.txt", &text);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a.txt"}"#);
    let (content, _, end, next, truncated, total) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(content.len() <= super::MAX_READ_BYTES);
    assert!(truncated);
    assert!(line_truncated);
    assert!(!entries_truncated);
    assert_eq!(next, Some(end + 1));
    assert!(end < total);
}

/// 50 KiB 预算按落库 JSON 转义后的字节计（普通文本近似 UTF-8 字节）：中文行未达到 2000 字符行上限，但仍会被字节上限提前截断。
#[test]
fn byte_limit_counts_utf8_bytes() {
    let fixture = Fixture::new("read-utf8-bytes");
    let line = "中".repeat(1000);
    let text = format!("{line}\n").repeat(40);
    fixture.write("cjk.txt", &text);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"cjk.txt"}"#);
    let (content, _, end, next, truncated, total) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(content.len() <= super::MAX_READ_BYTES);
    assert!(truncated);
    assert!(!line_truncated, "1000 字符未达到 2000 字符行上限");
    assert!(!entries_truncated);
    assert_eq!(next, Some(end + 1));
    assert!(end < total);
    assert!(content.ends_with('\n'));
}

/// read 自身截断后的模型文本必须低于回放层的 64 KiB 上限，避免二次截断。
#[test]
fn read_output_stays_below_replay_budget() {
    let fixture = Fixture::new("read-replay-budget");
    let line = "x".repeat(59);
    let big = format!("{line}\n").repeat(4_000);
    fixture.write("big.txt", &big);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"big.txt"}"#);
    let (content, _, _, _, _, _) = expect_read(&result);
    assert!(content.len() <= super::MAX_READ_BYTES);
    let model_text = crate::chat::tools::format_for_model(&result);
    assert!(
        model_text.len() < crate::chat::context::MAX_TOOL_RESULT_REPLAY_BYTES,
        "read text {} must stay below replay budget",
        model_text.len()
    );
}

/// 落库 JSON 会转义引号/反斜杠；50 KiB 预算必须按转义后大小计，避免回放层二次截断。
#[test]
fn escaped_content_stays_below_replay_budget() {
    let fixture = Fixture::new("read-escaped-budget");
    let line = "\"".repeat(1500);
    let text = format!("{line}\n").repeat(40);
    fixture.write("quotes.txt", &text);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"quotes.txt"}"#);
    let (content, _, _, next, truncated, _) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(truncated);
    assert!(!line_truncated);
    assert!(!entries_truncated);
    assert!(next.is_some());
    assert!(content.len() <= super::MAX_READ_BYTES);
    let json = crate::chat::tools::to_result_json(&result).expect("json");
    assert!(
        json.len() < crate::chat::context::MAX_TOOL_RESULT_REPLAY_BYTES,
        "persisted read JSON {} must stay below replay budget",
        json.len()
    );
}

/// 目录：列出条目并带 `[dir]` / `[file]` 前缀。
#[test]
fn directory_listing_marks_entries() {
    let fixture = Fixture::new("read-dir");
    fixture.write("dir/a.txt", "a\n");
    fixture.write("dir/b.txt", "b\n");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"dir"}"#);
    match &result {
        ToolExecutionResult::Read { kind, content, .. } => {
            assert_eq!(*kind, super::super::ReadKind::Directory);
            assert!(content.contains("[dir] ") || content.contains("[file] "));
            assert!(content.contains("[file] a.txt"), "content: {content}");
            assert!(content.contains("[file] b.txt"));
        }
        other => panic!("expected directory read, got {other:?}"),
    }
}

/// 目录列表按名称排序且稳定。
#[test]
fn directory_listing_is_sorted() {
    let fixture = Fixture::new("read-dir-sort");
    for name in ["c.txt", "a.txt", "b.txt"] {
        fixture.write(&format!("dir/{name}"), "");
    }
    let result = execute(&fixture.ctx(), "read", r#"{"path":"dir"}"#);
    let (content, _, _, _, _, total) = expect_read(&result);
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines, vec!["[file] a.txt", "[file] b.txt", "[file] c.txt"]);
    assert_eq!(total, 3);
}

/// 目录列表同样支持 1-based `offset` / `limit` 与 `next_offset`。
#[test]
fn directory_listing_supports_window() {
    let fixture = Fixture::new("read-dir-window");
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        fixture.write(&format!("dir/{name}"), "");
    }
    let result = execute(
        &fixture.ctx(),
        "read",
        r#"{"path":"dir","offset":2,"limit":2}"#,
    );
    let (content, start, end, next, truncated, total) = expect_read(&result);
    assert_eq!(content, "[file] b.txt\n[file] c.txt\n");
    assert_eq!((start, end), (2, 3));
    assert_eq!(next, Some(4));
    assert!(truncated);
    assert_eq!(total, 4);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(!line_truncated);
    assert!(!entries_truncated, "分页不等于收集触顶");

    let result = execute(&fixture.ctx(), "read", r#"{"path":"dir","offset":9}"#);
    assert!(!result.is_failure(), "目录越界应返回软提示：{result:?}");
    let text = crate::chat::tools::format_for_model(&result);
    assert!(
        text.contains("exceeds directory size (4 total entries)"),
        "目录越界必须用 entries 措辞：{text}"
    );
}

/// 目录输出同样受 50 KiB 字节上限约束，并给 `next_offset`（不是收集触顶）。
#[test]
fn directory_byte_limit_paginates() {
    let fixture = Fixture::new("read-dir-bytelimit");
    for index in 0..300 {
        let name = format!("{index:03}_{}", "x".repeat(230));
        fixture.write(&format!("dir/{name}"), "");
    }
    let result = execute(&fixture.ctx(), "read", r#"{"path":"dir"}"#);
    let (content, _, end, next, truncated, total) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(content.len() <= super::MAX_READ_BYTES);
    assert!(truncated);
    assert!(!line_truncated);
    assert!(
        !entries_truncated,
        "未触达收集上限，不应标记 entries_truncated"
    );
    assert_eq!(next, Some(end + 1));
    assert!(end < total);
}

/// 不存在的路径报 `NotFound`。
#[test]
fn missing_file_is_not_found() {
    let fixture = Fixture::new("read-missing");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"nope.txt"}"#);
    assert_eq!(expect_failure(&result), ToolErrorCode::NotFound);
}

/// 含 NUL 的内容判为二进制。
#[test]
fn nul_bytes_are_binary() {
    let fixture = Fixture::new("read-binary");
    fixture.write_bytes("bin.dat", b"abc\0def");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"bin.dat"}"#);
    assert_eq!(expect_failure(&result), ToolErrorCode::Binary);
}

/// 非法 UTF-8 报 `NotUtf8`。
#[test]
fn invalid_utf8_is_reported() {
    let fixture = Fixture::new("read-notutf8");
    fixture.write_bytes("bad.txt", &[0x66, 0x6f, 0xff, 0x6f]);
    let result = execute(&fixture.ctx(), "read", r#"{"path":"bad.txt"}"#);
    assert_eq!(expect_failure(&result), ToolErrorCode::NotUtf8);
}

/// 读取目录内的路径时上下文正确解析（相对路径基准是 cwd）。
#[test]
fn nested_relative_path_resolves_from_cwd() {
    let fixture = Fixture::new("read-nested");
    fixture.write("a/b/c.txt", "deep\n");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"a/b/c.txt"}"#);
    assert_eq!(expect_read(&result).0, "1: deep\n");
    // 反向验证：别的工作区上下文看不到该文件。
    let other = Fixture::new("read-nested-other");
    let result = execute(&other.ctx(), "read", r#"{"path":"a/b/c.txt"}"#);
    assert_eq!(expect_failure(&result), ToolErrorCode::NotFound);
}

/// `ctx.cwd` 是只读快照：即使进程 cwd 被改动，解析结果不变。
#[test]
fn context_cwd_is_a_frozen_snapshot() {
    let fixture = Fixture::new("read-frozen");
    fixture.write("a.txt", "frozen\n");
    let ctx = ToolContext::new(fixture.path());
    let result = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    assert_eq!(expect_read(&result).0, "1: frozen\n");
    assert_eq!(ctx.cwd, fixture.path());
}

/// 输入上限：超过 [`MAX_READ_FILE_INPUT_BYTES`] 的文件直接 `TooLarge`，不读入内存。
///
/// 用 `set_len` 造稀疏文件（不占磁盘、也不产生内容），因此这条测试本身很快；
/// 若实现先 `fs::read` 再判大小，消息里就不会出现 `larger than`。
#[test]
fn read_rejects_file_larger_than_input_cap() {
    let fixture = Fixture::new("read-inputcap");
    let path = fixture.join("huge.txt");
    let file = std::fs::File::create(&path).expect("create sparse file");
    // 36_574_330 B ≈ 34.9 MB，与 review 探针 9 的量级一致。
    file.set_len(36_574_330).expect("set_len");
    drop(file);

    // 不带 offset/limit 整文件读超 16 MiB 必须直接报 TooLarge。
    let result = execute(&fixture.ctx(), "read", r#"{"path":"huge.txt"}"#);
    let message = match &result {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(*code, ToolErrorCode::TooLarge);
            message.clone()
        }
        other => panic!("expected failure, got {other:?}"),
    };
    assert!(
        message.contains("larger than"),
        "message must state the cap: {message}"
    );
    assert!(message.contains("34.9 MB"), "message: {message}");
    assert!(message.contains("16.0 MB"), "message: {message}");
    // 错误消息只描述大小，绝不携带正文（稀疏文件也没有正文可泄漏）。
    assert!(message.len() < 512, "message too long: {message}");
    assert!(result.error_code() == Some(ToolErrorCode::TooLarge));

    // 显式传 offset/limit 读超上限的纯文本大文件应走流式切片成功返回，不再自相矛盾。
    fixture.write("big_text.txt", "line1\nline2\nline3\nline4\nline5\n");
    let small_cap = super::InputCaps {
        file_bytes: 10,
        ..super::InputCaps::default()
    };
    let big_meta = std::fs::metadata(fixture.join("big_text.txt")).expect("stat");
    let streamed = super::read_file(
        &fixture.ctx(),
        &fixture.join("big_text.txt"),
        &big_meta,
        false,
        2,
        2,
        true,
        &small_cap,
    )
    .expect("streaming slice should succeed");
    let (stream_content, s_start, s_end, s_next, s_trunc, _) = expect_read(&streamed);
    assert_eq!(stream_content, "2: line2\n3: line3\n");
    assert_eq!((s_start, s_end), (2, 3));
    assert_eq!(s_next, Some(4));
    assert!(s_trunc);
    let stream_text = crate::chat::tools::format_for_model(&streamed);
    assert!(
        stream_text.contains("streaming slice of large file"),
        "{stream_text}"
    );

    // 边界：恰好等于上限的文件仍会被读取（这里注入更小的上限验证 `>` 而非 `>=`）。
    fixture.write("small.txt", "ok\n");
    let caps = super::InputCaps {
        file_bytes: 3,
        ..super::InputCaps::default()
    };
    let meta = std::fs::metadata(fixture.join("small.txt")).expect("stat");
    let accepted = super::read_file(
        &fixture.ctx(),
        &fixture.join("small.txt"),
        &meta,
        false,
        1,
        10,
        false,
        &caps,
    )
    .expect("3-byte file is at the cap, not over it");
    assert_eq!(expect_read(&accepted).0, "1: ok\n");
}

/// 目录条目上限：达到上限即停止收集并置 `truncated`，`total_lines` 是已列出条目数。
///
/// 真实上限 50 000 条不便于在测试里造，故通过 [`super::InputCaps`] 注入更小的值，
/// 走的是与生产完全相同的分支。
#[test]
fn directory_read_caps_entries() {
    let fixture = Fixture::new("read-dircap");
    for index in 0..6 {
        fixture.write(&format!("dir/f{index}.txt"), "");
    }
    let caps = super::InputCaps {
        dir_entries: 3,
        ..super::InputCaps::default()
    };
    let result = super::read_directory(&fixture.join("dir"), 1, 2000, &caps).expect("list");
    let (content, _, end, next, truncated, total) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(truncated, "条目达上限必须置 truncated");
    assert!(!line_truncated);
    assert!(entries_truncated, "收集触顶必须单独标记");
    assert_eq!(next, None, "所有已收集条目都已列出，没有下一页");
    assert_eq!(total, 3, "total_lines 是已列出条目数，不是目录真实条目数");
    assert_eq!(end, 3);
    assert_eq!(content.lines().count(), 3);
    let text = crate::chat::tools::format_for_model(&result);
    assert!(
        text.contains("3-entry collection cap; more entries may exist"),
        "text: {text}"
    );
    // 默认上限下同一目录不被截断。
    let full = super::read_directory(&fixture.join("dir"), 1, 2000, &super::InputCaps::default())
        .expect("list");
    let (_, _, _, _, truncated, total) = expect_read(&full);
    let (line_truncated, entries_truncated) = expect_read_flags(&full);
    assert!(!truncated);
    assert!(!line_truncated);
    assert!(!entries_truncated);
    assert_eq!(total, 6);
}

/// `offset: 0` 宽容归一化为 1 且行号严格保持 1-based（规避 0 基编号 bug）。
#[test]
fn offset_zero_normalizes_to_one_with_1_based_numbers() {
    let fixture = Fixture::new("read-offset-zero");
    fixture.write("a.txt", "first\nsecond\nthird\n");
    let result = execute(
        &fixture.ctx(),
        "read",
        r#"{"path":"a.txt","offset":0,"limit":2}"#,
    );
    let (content, start, end, next, truncated, total) = expect_read(&result);
    assert_eq!(content, "1: first\n2: second\n");
    assert_eq!((start, end), (1, 2));
    assert_eq!(next, Some(3));
    assert!(truncated);
    assert_eq!(total, 3);
}

/// `not_found` 附带相近路径建议：`mod.rs`↔`.rs` 映射、父目录近邻、以及 `path:10-20` 行选择器误用。
#[test]
fn not_found_suggests_similar_paths_and_line_selectors() {
    let fixture = Fixture::new("read-notfound-suggest");
    fixture.write("src/daemon/server.rs", "fn main() {}\n");
    fixture.write("src/ui/ask/render.rs", "fn render() {}\n");

    // 1. mod.rs -> .rs
    let res1 = execute(
        &fixture.ctx(),
        "read",
        r#"{"path":"src/daemon/server/mod.rs"}"#,
    );
    let ToolExecutionResult::Failed { code, message, .. } = &res1 else {
        panic!("expected not found");
    };
    assert_eq!(*code, ToolErrorCode::NotFound);
    assert!(
        message.contains("Did you mean") && message.contains("server.rs"),
        "{message}"
    );

    // 2. 同级近邻文件
    let res2 = execute(&fixture.ctx(), "read", r#"{"path":"src/ui/ask/draw.rs"}"#);
    let ToolExecutionResult::Failed { message: msg2, .. } = &res2 else {
        panic!("expected not found");
    };
    assert!(
        msg2.contains("Did you mean") && msg2.contains("render.rs"),
        "{msg2}"
    );

    // 3. 误传 path:10-20 行选择器
    let res3 = execute(
        &fixture.ctx(),
        "read",
        r#"{"path":"src/daemon/server.rs:1-5"}"#,
    );
    let ToolExecutionResult::Failed { message: msg3, .. } = &res3 else {
        panic!("expected not found");
    };
    assert!(
        msg3.contains("offset/limit") && msg3.contains("src/daemon/server.rs"),
        "{msg3}"
    );
}

/// 目录列表中指向目录的符号链接必须准确标注 `[dir]` 而非 `[file]`。
#[cfg(unix)]
#[test]
fn directory_listing_labels_symlink_to_dir_as_dir() {
    let fixture = Fixture::new("read-dir-symlink");
    fixture.write("real_dir/item.txt", "hi\n");
    let link = fixture.join("top/linked_dir");
    std::fs::create_dir_all(fixture.join("top")).expect("mkdir");
    std::os::unix::fs::symlink(fixture.join("real_dir"), &link).expect("symlink");
    let result = execute(&fixture.ctx(), "read", r#"{"path":"top"}"#);
    let (content, ..) = expect_read(&result);
    assert!(
        content.contains("[dir] linked_dir"),
        "目录软链应标为 [dir]：{content}"
    );
}

/// 条目数恰好等于收集上限时 listing 完整，不能置 `entries_truncated`。
#[test]
fn directory_exactly_at_cap_is_not_truncated() {
    let fixture = Fixture::new("read-dir-exact-cap");
    for index in 0..3 {
        fixture.write(&format!("dir/f{index}.txt"), "");
    }
    let caps = super::InputCaps {
        dir_entries: 3,
        ..super::InputCaps::default()
    };
    let result = super::read_directory(&fixture.join("dir"), 1, 2000, &caps).expect("list");
    let (content, _, end, next, truncated, total) = expect_read(&result);
    let (line_truncated, entries_truncated) = expect_read_flags(&result);
    assert!(!truncated);
    assert!(!line_truncated);
    assert!(!entries_truncated);
    assert_eq!(next, None);
    assert_eq!(end, 3);
    assert_eq!(total, 3);
    assert_eq!(content.lines().count(), 3);
}

/// 字节数的人类可读格式：MB / KB 一位小数，小值保留字节。
#[test]
fn human_size_formats_readably() {
    assert_eq!(super::human_size(36_574_330), "34.9 MB");
    assert_eq!(super::human_size(16 * 1024 * 1024), "16.0 MB");
    assert_eq!(super::human_size(1536), "1.5 KB");
    assert_eq!(super::human_size(900), "900 bytes");
}

/// `read` 工具直接读取本地图片文件时，返回 `ReadKind::Image` 与图片元信息（不报 binary 错误）。
#[test]
fn read_tool_supports_local_image_files() {
    let fixture = Fixture::new("read-image");
    let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_pixel(12, 8, image::Rgba([10, 20, 30, 255]));
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("write png");
    fixture.write_bytes("shot.png", &png);

    let result = execute(&fixture.ctx(), "read", r#"{"path":"shot.png"}"#);
    match &result {
        ToolExecutionResult::Read {
            kind,
            content,
            start_line,
            end_line,
            ..
        } => {
            assert_eq!(*kind, super::super::ReadKind::Image);
            assert!(content.contains("image/png"));
            assert!(content.contains("12x8 px"));
            assert_eq!((*start_line, *end_line), (0, 0));
        }
        other => panic!("expected Read(Image), got {other:?}"),
    }

    let formatted = crate::chat::tools::format_for_model(&result);
    assert!(formatted.contains("Read image"));
    assert!(formatted.contains("12x8 px"));
}

/// `read` 工具读到图片但当前模型不支持图像输入时的拒绝提示（对齐 OpenCode `unsupportedMedia`）。
#[test]
fn read_tool_rejects_image_when_model_does_not_support_image_input() {
    let fixture = Fixture::new("read-image-unsupported");
    let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("write png");
    fixture.write_bytes("diagram.png", &png);

    let ctx = fixture.ctx().with_image_support(false);
    let result = execute(&ctx, "read", r#"{"path":"diagram.png"}"#);
    match &result {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(*code, ToolErrorCode::Binary);
            assert!(
                message.contains("this model does not support image input"),
                "message: {message}"
            );
            assert!(message.contains("Inform the user"), "message: {message}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn read_not_found_includes_cwd_and_suggests_shallow_subdirectory_match() {
    let fixture = Fixture::new("read-shallow-subdir");
    fixture.write("lx-verify/sample_parser.rs", "pub const X: usize = 1;\n");

    let result = execute(&fixture.ctx(), "read", r#"{"path":"sample_parser.rs"}"#);
    match &result {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(*code, ToolErrorCode::NotFound);
            assert!(
                message.contains("current working directory:"),
                "should include cwd hint: {message}"
            );
            assert!(
                message.contains("lx-verify/sample_parser.rs"),
                "should suggest shallow subdirectory match: {message}"
            );
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[test]
fn read_not_found_diagnoses_missing_intermediate_folder_within_workspace() {
    let fixture = Fixture::new("read-missing-folder");
    fixture.write("sub_real/sample.rs", "fn main() {}\n");

    let result = execute(&fixture.ctx(), "read", r#"{"path":"sub_rea/sample.rs"}"#);
    match &result {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(*code, ToolErrorCode::NotFound);
            assert!(
                message.contains("does not exist. The nearest existing folder is"),
                "should report missing folder and nearest parent: {message}"
            );
            assert!(
                message.contains("sub_real"),
                "should suggest similar sibling folder: {message}"
            );
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[test]
fn read_not_found_blocks_parent_traversal_and_prioritizes_shallow_match_over_same_ext() {
    let fixture = Fixture::new("read-boundary-and-priority");
    // 根目录放 6 个无关 .rs 文件（>= MAX_SUGGEST_RESULTS），验证不会饿死一级子目录精确同名文件。
    for i in 0..6 {
        fixture.write(&format!("unrelated_{i}.rs"), "fn f() {}\n");
    }
    fixture.write("lx-verify/sample_parser.rs", "pub const X: usize = 1;\n");

    let res = execute(&fixture.ctx(), "read", r#"{"path":"sample_parser.rs"}"#);
    match &res {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(*code, ToolErrorCode::NotFound);
            assert!(
                message.contains("lx-verify/sample_parser.rs"),
                "shallow exact filename match must not be starved by same_ext: {message}"
            );
        }
        other => panic!("expected NotFound, got {other:?}"),
    }

    // `../` 逃逸路径不得触发工作区外目录诊断。
    let escape = execute(
        &fixture.ctx(),
        "read",
        r#"{"path":"../nonexistent_outside_dir_xyz/file.rs"}"#,
    );
    match &escape {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(*code, ToolErrorCode::NotFound);
            assert!(
                !message.contains("The nearest existing folder is"),
                "must not diagnose folders outside cwd via ../: {message}"
            );
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

//! 文件工具摘要树：`read` 的种类/范围、`search` 的命中数、`edit` 计数与截断事实。

use super::*;
use crate::chat::tools::ReadKind;

/// 展开态详情（节点全部可见），用于断言字段顺序。
fn expanded_detail(call: &ToolCallView, width: u16) -> String {
    file_summary::detail(call, width, true)
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|segment| segment.text)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn read_call(kind: Option<ReadKind>, summary: ToolSummary) -> ToolCallView {
    let mut summary = summary;
    summary.read_kind = kind;
    tool_call("read", ToolStatus::Completed, Some(summary), None)
}

/// 文件 `read`：纯净标题 `■ Read`，树体展示 `path:start-end (N lines)`。
#[test]
fn read_file_shows_clean_title_and_range_with_lines_in_body() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("src/ui/style.rs".into()),
            range: Some((12, 40)),
            read_lines: Some(29),
            total_lines: Some(1000),
            ..ToolSummary::default()
        },
    );
    let header = header_text(&call, 80);
    assert_eq!(header, "■ Read");
    let detail = detail_text(&call, 80);
    assert!(
        detail.contains("src/ui/style.rs:12-40 (29 lines)"),
        "路径后显示区间与行数：{detail}"
    );
    assert!(!detail.contains("1000"), "不显示文件总行数：{detail}");
    let suffix = detail_segments(&call, 80)
        .into_iter()
        .find(|(text, _)| text.starts_with(":12-40"))
        .expect("区间后缀段");
    assert_eq!(suffix.1, style::agent_step_detail(), "后缀压暗");
}

/// 单行区间只写一个行号，单行用 `line`。
#[test]
fn single_line_read_uses_one_line_number_and_singular_label() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("src/a.rs".into()),
            range: Some((12, 12)),
            read_lines: Some(1),
            total_lines: Some(40),
            ..ToolSummary::default()
        },
    );
    let detail = detail_text(&call, 80);
    assert!(detail.contains("src/a.rs:12 (1 line)"), "{detail}");
}

/// 运行中没有结果体行数：只显示路径，不拿参数区间预估。
#[test]
fn running_read_shows_path_only() {
    let call = tool_call(
        "read",
        ToolStatus::Running,
        Some(ToolSummary {
            path: Some("src/a.rs".into()),
            range: Some((12, 40)),
            ..ToolSummary::default()
        }),
        None,
    );
    let detail = detail_text(&call, 80);
    assert!(detail.contains("src/a.rs"), "{detail}");
    assert!(!detail.contains(":12-40"), "无结果体不得显示区间：{detail}");
    assert!(!detail.contains("line"), "无结果体不得显示行数：{detail}");
}

/// 旧记录只有参数派生摘要（有 range、无 read_lines）：同样只显示路径。
#[test]
fn read_without_result_line_count_shows_path_only() {
    let call = tool_call(
        "read",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("src/a.rs".into()),
            range: Some((12, 40)),
            ..ToolSummary::default()
        }),
        None,
    );
    let detail = detail_text(&call, 80);
    assert!(detail.contains("src/a.rs"), "{detail}");
    assert!(!detail.contains(":12-40"), "{detail}");
    assert!(!detail.contains("line"), "{detail}");
}

/// 长路径优先保留区间/行数后缀，路径自身**中间省略**（保留开头目录与末尾文件名）。
#[test]
fn long_read_path_keeps_suffix_and_truncates_path() {
    let path = format!(
        "/Users/yonah/projects/agent/lx-tui/.worktrees/lx-stop-panel-and-report-fill/{}",
        "x".repeat(40)
    );
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some(path),
            range: Some((12, 40)),
            read_lines: Some(29),
            total_lines: Some(1000),
            ..ToolSummary::default()
        },
    );
    let detail = detail_text(&call, 40);
    assert!(detail.contains("/Users/"), "必须保留开头目录：{detail}");
    assert!(detail.contains('…'), "长路径必须省略：{detail}");
    assert!(
        detail.contains(":12-40 (29 lines)"),
        "后缀必须完整保留：{detail}"
    );
}

/// 中间省略必须保留末尾文件名，而不是把文件名一起截掉。
#[test]
fn long_read_path_keeps_tail_filename() {
    let path =
        "/Users/yonah/projects/agent/lx-tui/.worktrees/lx-stop-panel-and-report-fill/REPORT.md";
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some(path.into()),
            ..ToolSummary::default()
        },
    );
    let detail = detail_text(&call, 40);
    assert!(detail.contains("/Users/yonah"), "{detail}");
    assert!(detail.contains('…'), "{detail}");
    assert!(detail.ends_with("REPORT.md"), "文件名必须可见：{detail}");
}

/// 后缀放不下时整段丢弃，只显示路径。
#[test]
fn narrow_read_drops_suffix_before_path() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("src/a.rs".into()),
            range: Some((12, 40)),
            read_lines: Some(29),
            total_lines: Some(1000),
            ..ToolSummary::default()
        },
    );
    let detail = detail_text(&call, 12);
    assert!(detail.contains("sr"), "路径仍需可见：{detail}");
    assert!(!detail.contains("lines"), "放不下时丢弃后缀：{detail}");
}

/// 路径与后缀恰好占满内容宽时仍保留后缀，不因预留省略符而丢弃。
#[test]
fn read_suffix_is_kept_when_it_exactly_fits() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("a".into()),
            range: Some((12, 40)),
            read_lines: Some(29),
            total_lines: Some(1000),
            ..ToolSummary::default()
        },
    );
    // 内容宽 18 = 路径 1 + 后缀 `:12-40 (29 lines)` 17。
    let detail = detail_text(&call, 23);
    assert!(detail.contains("a:12-40 (29 lines)"), "{detail}");
}

/// 组合字符按 0 列计宽，`read` 路径仍必须保持单行。
#[test]
fn combining_marks_do_not_wrap_read_path() {
    let path = "e\u{301}".repeat(20);
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some(path),
            range: Some((1, 1)),
            read_lines: Some(1),
            total_lines: Some(1),
            ..ToolSummary::default()
        },
    );
    let detail = detail_text(&call, 18);
    assert_eq!(detail.lines().count(), 1, "路径恒单行：{detail}");
    assert!(detail.contains('…'), "超长路径应中间省略：{detail}");
}

/// 目录 `read`：纯净标题 `■ Read`，树体展示 `path (folder, N items)` / `(folder)`。
#[test]
fn read_directory_shows_clean_title_and_items_in_body() {
    let call = read_call(
        Some(ReadKind::Directory),
        ToolSummary {
            path: Some("/project/src".into()),
            total_lines: Some(18),
            ..ToolSummary::default()
        },
    );
    assert_eq!(header_text(&call, 80), "■ Read");
    assert_eq!(
        detail_text(&call, 80),
        "  └─ /project/src (folder, 18 items)"
    );

    let no_count = read_call(
        Some(ReadKind::Directory),
        ToolSummary {
            path: Some("/project/src".into()),
            total_lines: None,
            ..ToolSummary::default()
        },
    );
    assert_eq!(detail_text(&no_count, 80), "  └─ /project/src (folder)");
}

/// 图片 `read`：纯净标题 `■ Read`，树体显示 `path (image)`。
#[test]
fn read_image_shows_clean_title_and_image_suffix_in_body() {
    let call = read_call(
        Some(ReadKind::Image),
        ToolSummary {
            path: Some("assets/diagram.png".into()),
            ..ToolSummary::default()
        },
    );
    assert_eq!(header_text(&call, 80), "■ Read");
    assert_eq!(detail_text(&call, 80), "  └─ assets/diagram.png (image)");
}

/// 旧历史没有 `kind`：标题保持 `Read`，路径仍在树体。
#[test]
fn unknown_read_kind_has_no_kind_status() {
    let call = read_call(
        None,
        ToolSummary {
            path: Some("src".into()),
            range: Some((1, 9)),
            ..ToolSummary::default()
        },
    );
    let header = header_text(&call, 80);
    assert!(!header.contains(text::agent::READ_KIND_FILE), "{header}");
    assert!(!header.contains(text::agent::READ_KIND_DIR), "{header}");
    assert!(!header.contains("lines 1-9"), "{header}");
    assert!(detail_text(&call, 80).contains("src"));
}

/// 空文件：标题仍只写 `file`，不编造 `0-0`。
#[test]
fn empty_file_has_no_range_noise() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("empty.txt".into()),
            total_lines: Some(0),
            ..ToolSummary::default()
        },
    );
    let header = header_text(&call, 80);
    assert!(!header.contains("0-0"), "{header}");
    assert!(detail_text(&call, 80).contains("empty.txt"));
}

/// 执行阶段被截断：`read` 标题下方仍只显示一条路径，不显示 `output limited`。
#[test]
fn truncated_read_keeps_only_the_path() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("big.rs".into()),
            range: Some((1, 40)),
            total_lines: Some(900),
            truncated: true,
            ..ToolSummary::default()
        },
    );
    let detail = detail_text(&call, 80);
    assert!(detail.contains("big.rs"), "{detail}");
    assert!(!detail.contains(text::agent::OUTPUT_LIMITED), "{detail}");
    assert!(!detail.contains("lines"), "{detail}");
    assert_eq!(detail.lines().count(), 1, "只有一条路径：{detail:?}");
    assert_eq!(rows(&call, 80, Folds::default()), 2);
}

#[test]
fn search_shows_matches_in_body_not_title_and_omits_truncation_outside_more_lines() {
    let call = tool_call(
        "search",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("tool_test.txt".into()),
            pattern: Some("测试".into()),
            matches: Some(3),
            truncated: true,
            ..ToolSummary::default()
        }),
        None,
    );
    let header = header_text(&call, 90);
    assert_eq!(header, "■ Search");
    assert!(
        !header.contains(text::agent::SEARCH_TRUNCATED),
        "标题不再显示 results truncated：{header}"
    );
    let detail = expanded_detail(&call, 90);
    assert!(
        detail.contains("\"测试\" in tool_test.txt (3 matches)"),
        "{detail}"
    );
    assert!(
        !detail.contains(text::agent::INLINE_TRUNCATED),
        "无 more lines 时树体不单独显示 [truncated]：{detail}"
    );
    assert!(!detail.contains('·'), "独立字段不拼 `·`：{detail}");
}

#[test]
fn search_singular_match_uses_one_match() {
    let call = tool_call(
        "search",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("src".into()),
            pattern: Some("fn".into()),
            matches: Some(1),
            ..ToolSummary::default()
        }),
        None,
    );
    assert_eq!(header_text(&call, 80), "■ Search");
    assert!(detail_text(&call, 80).contains("\"fn\" in src (1 match)"));
}

/// 增删计数合成一个节点（`+12 -4`），partial 另起节点。
#[test]
fn edit_counts_and_partial_are_separate_nodes() {
    let call = tool_call(
        "edit",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("src/app/state.rs".into()),
            added: Some(12),
            removed: Some(4),
            partial: true,
            ..ToolSummary::default()
        }),
        None,
    );
    let detail = detail_text(&call, 80);
    assert!(detail.contains("src/app/state.rs"), "{detail}");
    assert!(detail.contains("(+12 -4)"), "计数紧跟路径：{detail}");
    assert!(detail.contains(text::agent::TOOL_PARTIAL), "{detail}");
    assert!(!detail.contains('·'), "{detail}");
    let segments = detail_segments(&call, 80);
    let added = segments
        .iter()
        .find(|(text, _)| text.contains("+12"))
        .cloned()
        .expect("+12");
    assert_eq!(added.1, style::agent_added());
    let removed = segments
        .iter()
        .find(|(text, _)| text.contains("-4"))
        .cloned()
        .expect("-4");
    assert_eq!(removed.1, style::agent_removed());
}

#[test]
fn write_counts_keep_zero_removed() {
    let call = tool_call(
        "write",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("docs/notes.md".into()),
            added: Some(18),
            removed: Some(0),
            ..ToolSummary::default()
        }),
        None,
    );
    assert!(detail_text(&call, 80).contains("+18 -0"));
}

/// 多文件 edit（无路径）不产生孤立分隔符。
#[test]
fn multi_file_edit_has_only_counts() {
    let call = tool_call(
        "edit",
        ToolStatus::Completed,
        Some(ToolSummary {
            added: Some(12),
            removed: Some(4),
            ..ToolSummary::default()
        }),
        None,
    );
    let detail = detail_text(&call, 80);
    assert_eq!(
        detail,
        format!("  {} (+12 -4)", text::agent::MARKER_TREE_LEAF),
        "{detail}"
    );
}

/// 未知工具：名字在标题、路径在树体。
#[test]
fn unknown_tool_shows_name_and_summary_only() {
    let call = tool_call(
        "web_fetch",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("https://example.com".into()),
            ..ToolSummary::default()
        }),
        None,
    );
    let (painted, _) = render_row(&call, 80);
    let (header_line, detail_line) = painted.split_once('\n').expect("两行");
    assert!(header_line.contains("web_fetch"), "{header_line:?}");
    assert!(
        detail_line.contains("https://example.com"),
        "{detail_line:?}"
    );
}

/// `read` 超长路径：单行中间省略（保留首尾），不软换行成第二行，也不登记可展开点击面（§5.1）。
#[test]
fn long_path_lives_in_the_title_and_never_overflows() {
    let long = "a/very/long/nested/directory/structure/with/many/segments/file.rs".repeat(3);
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some(long.clone()),
            range: Some((1, 9)),
            ..ToolSummary::default()
        },
    );
    let wide = detail_text(&call, 400);
    assert!(wide.contains(&long), "宽卡片显示完整路径");
    for width in 8u16..120 {
        let painted = full_text(&call, width);
        let lines: Vec<&str> = painted.split('\n').collect();
        assert_eq!(
            lines.len(),
            2,
            "宽 {width} read 恒为标题 + 单行路径：{painted:?}"
        );
        for line in lines {
            assert!(
                line.width() <= usize::from(width),
                "宽 {width} 越界：{line:?}"
            );
        }
    }
    let narrow = detail_text(&call, 80);
    assert!(narrow.contains('…'), "超宽路径单行中间省略：{narrow}");
    assert!(
        narrow.contains("file.rs"),
        "中间省略必须保留尾部文件名：{narrow}"
    );
    assert!(
        !has_expandable_content(&call, 80),
        "read 没有可展开内容，不登记点击面"
    );
    assert_eq!(
        file_summary::detail(&call, 80, true).len(),
        1,
        "展开态也只有一条路径"
    );
}

/// 短摘要恒为一个节点、不可展开。
#[test]
fn completed_read_is_a_single_title_row() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("src/ui/style.rs".into()),
            range: Some((12, 40)),
            ..ToolSummary::default()
        },
    );
    assert_eq!(file_summary::detail(&call, 80, false).len(), 1);
    assert_eq!(file_summary::detail(&call, 80, true).len(), 1);
    assert_eq!(rows(&call, 80, Folds::default()), 2);
    assert!(!has_expandable_content(&call, 80));
}

/// `read` 完成态无摘要：保留一行空收口，不产生 0 行块。
#[test]
fn read_without_summary_keeps_one_empty_leaf() {
    let call = tool_call("read", ToolStatus::Completed, None, None);
    let detail = detail_text(&call, 60);
    assert_eq!(detail, text::agent::TREE_LEAF);
    assert_eq!(rows(&call, 60, Folds::default()), 2);
}

/// 失败：有路径时显示 `path — error`，无路径时仅显示 `error`。
#[test]
fn failed_card_shows_path_and_error() {
    let call = tool_call(
        "read",
        ToolStatus::Failed,
        Some(ToolSummary {
            path: Some("src/ui/style.rs".into()),
            range: Some((12, 40)),
            ..ToolSummary::default()
        }),
        Some("permission denied\nsecond line"),
    );
    let detail = detail_text(&call, 100);
    assert_eq!(
        detail,
        "  └─ src/ui/style.rs — permission denied second line"
    );
    assert!(!detail.contains("12-40"), "{detail}");

    let no_path = tool_call(
        "read",
        ToolStatus::Failed,
        None,
        Some("permission denied\nsecond line"),
    );
    assert_eq!(
        detail_text(&no_path, 100),
        "  └─ permission denied second line"
    );
}

/// 重载路径的 `kind` 决定体格式：目录显示 `path (folder, 1 item)`，标题保持 `■ Read`。
#[test]
fn reloaded_directory_kind_shows_folder_items_in_body() {
    let summary = ToolSummary::from_arguments(r#"{"path":"src"}"#).absorb_result_json(Some(
        r#"{"tool":"read","path":"/w/src","kind":"directory","content":"[file] a\n","start_line":1,"end_line":1,"next_offset":null,"truncated":false,"total_lines":1}"#,
    ));
    let call = tool_call("read", ToolStatus::Completed, Some(summary), None);
    assert_eq!(header_text(&call, 80), "■ Read");
    assert_eq!(detail_text(&call, 80), "  └─ src (folder, 1 item)");
}

/// 点击面几何必须落在卡片行数内，且卡片整体可点（长路径折行后不漂移）。
#[test]
fn card_regions_stay_inside_the_card() {
    let call = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("src/deeply/nested/path/that/wraps/again/and/again/mod.rs".into()),
            range: Some((1, 40)),
            ..ToolSummary::default()
        },
    );
    for width in [10u16, 20, 30, 40, 80] {
        let total = rows(&call, width, Folds::default());
        let regions = card_regions(&call, width, Folds::default(), total);
        for region in &regions {
            assert!(
                region.card.offset + region.card.rows <= total,
                "宽 {width}：点击面越界 {region:?} / {total}"
            );
        }
        assert_eq!(
            regions.iter().any(|region| region.clickable),
            has_expandable_content(&call, width),
            "宽 {width}：只有确有隐藏内容时才登记点击面"
        );
    }
}

#[test]
fn curr_time_extracts_timestamp_from_summary_result_json_or_model_output() {
    // 1. summary.path
    let from_summary = tool_call(
        "curr_time",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("2026-12-07 15:17:40 UTC".into()),
            ..ToolSummary::default()
        }),
        None,
    );
    assert_eq!(header_text(&from_summary, 80), "■ Current time");
    assert_eq!(
        detail_text(&from_summary, 80),
        "  └─ 2026-12-07 15:17:40 UTC"
    );

    // 2. result_json fallback
    let mut from_result = tool_call("curr_time", ToolStatus::Completed, None, None);
    from_result.result_json =
        Some(r#"{"tool":"curr_time","current_time":"2026-12-07 16:00:00 UTC"}"#.into());
    assert_eq!(
        detail_text(&from_result, 80),
        "  └─ 2026-12-07 16:00:00 UTC"
    );

    // 3. model_output fallback stripping `current_time:`
    let mut from_output = tool_call("curr_time", ToolStatus::Completed, None, None);
    from_output.model_output = Some("current_time: 2026-12-07 17:30:00 UTC\n".into());
    assert_eq!(
        detail_text(&from_output, 80),
        "  └─ 2026-12-07 17:30:00 UTC"
    );

    // 4. Never blank `└─ ` when all sources are empty
    let empty_done = tool_call("curr_time", ToolStatus::Completed, None, None);
    let empty_detail = detail_text(&empty_done, 80);
    assert!(
        empty_detail.starts_with(text::agent::TREE_LEAF)
            && !empty_detail.trim_end().ends_with("└─"),
        "curr_time 完成态不得留空 └─：{empty_detail:?}"
    );
}

#[test]
fn fallback_tools_render_path_compact_args_and_errors_cleanly() {
    // Path from summary
    let with_path = tool_call(
        "web_fetch",
        ToolStatus::Completed,
        Some(ToolSummary {
            path: Some("https://example.com/docs".into()),
            ..ToolSummary::default()
        }),
        None,
    );
    assert_eq!(detail_text(&with_path, 80), "  └─ https://example.com/docs");

    // Compact single-line args when no path
    let mut with_args = tool_call("custom_tool", ToolStatus::Completed, None, None);
    with_args.arguments_json = "{\n  \"target\": \"foo\",\n  \"limit\": 5\n}".into();
    let detail = detail_text(&with_args, 80);
    assert!(
        detail.contains(r#"{"limit":5,"target":"foo"}"#),
        "无 path 时回退显示紧凑参数：{detail:?}"
    );

    // Empty `{}` should not render literal `{}`
    let mut empty_args = tool_call("custom_tool", ToolStatus::Completed, None, None);
    empty_args.arguments_json = "{}".into();
    assert_eq!(detail_text(&empty_args, 80), text::agent::TREE_LEAF);

    // Failed with path vs without path
    let failed_with_path = tool_call(
        "web_fetch",
        ToolStatus::Failed,
        Some(ToolSummary {
            path: Some("https://example.com".into()),
            ..ToolSummary::default()
        }),
        Some("connection timed out"),
    );
    assert_eq!(
        detail_text(&failed_with_path, 80),
        "  └─ https://example.com — connection timed out"
    );

    let failed_no_path = tool_call("custom_tool", ToolStatus::Failed, None, Some("boom"));
    assert_eq!(detail_text(&failed_no_path, 80), "  └─ boom");
}

#[test]
fn failed_edit_apply_patch_and_write_show_path_and_error() {
    // `apply_patch` extracts path from arguments_json patch header on failure.
    let mut patch_fail = tool_call(
        "apply_patch",
        ToolStatus::Failed,
        None,
        Some("hunk mismatch"),
    );
    patch_fail.arguments_json =
        r#"{"patch":"*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-a\n+b\n*** End Patch"}"#
            .into();
    let (rendered, grid) = render_row(&patch_fail, 80);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Edit · failed");
    assert_eq!(lines[1].trim_end(), "  └─ src/lib.rs — hunk mismatch");
    assert_eq!(grid.cell(0, 0).style.fg, style::agent_fail().fg);
    assert_eq!(grid.cell(2, 1).style.fg, style::chat_notice_connector().fg);

    // `write` uses summary.path if present.
    let write_fail = tool_call(
        "write",
        ToolStatus::Interrupted,
        Some(ToolSummary {
            path: Some("docs/out.md".into()),
            ..ToolSummary::default()
        }),
        Some("interrupted by user"),
    );
    let (w_text, w_grid) = render_row(&write_fail, 80);
    let w_lines: Vec<&str> = w_text.lines().collect();
    assert_eq!(w_lines[0].trim_end(), "■ Write · interrupted");
    assert_eq!(
        w_lines[1].trim_end(),
        "  └─ docs/out.md — interrupted by user"
    );
    assert_eq!(w_grid.cell(0, 0).style.fg, style::agent_warn().fg);
}

#[test]
fn merged_read_group_formats_all_variants_in_single_line_tight_rows() {
    use super::super::group::{self, GroupMode};
    use crate::ui::main_content::lx::history::paint::GroupSlot;

    let r_file = read_call(
        Some(ReadKind::File),
        ToolSummary {
            path: Some("src/main.rs".into()),
            range: Some((1, 10)),
            read_lines: Some(10),
            ..ToolSummary::default()
        },
    );
    let r_dir = read_call(
        Some(ReadKind::Directory),
        ToolSummary {
            path: Some("src/ui".into()),
            total_lines: Some(4),
            ..ToolSummary::default()
        },
    );
    let r_img = read_call(
        Some(ReadKind::Image),
        ToolSummary {
            path: Some("assets/logo.png".into()),
            ..ToolSummary::default()
        },
    );
    let r_fail = tool_call(
        "read",
        ToolStatus::Failed,
        Some(ToolSummary {
            path: Some("secret.txt".into()),
            ..ToolSummary::default()
        }),
        Some("permission denied"),
    );

    let refs = [&r_file, &r_dir, &r_img, &r_fail];
    let width = 80u16;
    let total_rows = 1usize
        + refs
            .iter()
            .enumerate()
            .map(|(index, call)| {
                group::body_rows(
                    call,
                    width,
                    Folds::default(),
                    GroupSlot {
                        index,
                        count: refs.len(),
                    },
                )
            })
            .sum::<usize>();
    // 1 header + 4 single-line items (zero spacers).
    assert_eq!(total_rows, 5);
    let rect = Rect::new(0, 0, width, u16::try_from(total_rows).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    group::draw_group_header(
        &mut grid,
        rect,
        0,
        &mut row_index,
        &refs,
        refs.len(),
        GroupMode::List,
        0,
        false,
    );
    for (index, call) in refs.iter().enumerate() {
        group::draw_body_animated(
            &mut grid,
            rect,
            0,
            &mut row_index,
            call,
            GroupSlot {
                index,
                count: refs.len(),
            },
            0,
            Folds::default(),
            false,
        );
    }
    assert_eq!(row_index, total_rows);
    let rendered = grid_text(&grid, rect);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(lines[1].trim_end(), "  ├─ src/main.rs:1-10 (10 lines)");
    assert_eq!(lines[2].trim_end(), "  ├─ src/ui (folder, 4 items)");
    assert_eq!(lines[3].trim_end(), "  ├─ assets/logo.png (image)");
    assert_eq!(lines[4].trim_end(), "  └─ secret.txt — permission denied");
    assert_eq!(grid.cell(0, 0).style.fg, style::chat_step_mark_done().fg);
    assert_eq!(grid.cell(5, 1).style.fg, style::chat_tool_param().fg);
    assert_eq!(grid.cell(5, 4).style.fg, style::agent_fail().fg);
    assert_eq!(grid.cell(2, 4).style.fg, style::chat_notice_connector().fg);
}

//! 两行结构与状态编码：方块/动词/错误文案/兜底状态词在任何宽度下都可辨。

use super::*;

// ===== 1. 两行结构与状态编码 =====

/// 第 1 行：正常/运行态只有「方块 + 动词」（无 `done`/`running` 后缀），异常/取消态由 `header_with_mark` 附带 `· failed`/`· interrupted`/`· cancelled`。
#[test]
fn header_is_square_and_verb_with_status_only_for_error_or_cancelled() {
    let cases: [(&str, ToolSummary, &str); 3] = [
        ("read", read_summary(), text::agent::VERB_TOOL_READ),
        ("edit", edit_summary(), text::agent::VERB_TOOL_EDIT),
        ("write", write_summary(), text::agent::VERB_TOOL_WRITE),
    ];
    for (name, summary, verb) in cases {
        for status in [
            ToolStatus::InputStreaming,
            ToolStatus::Pending,
            ToolStatus::Running,
            ToolStatus::Completed,
        ] {
            let call = tool_call(name, status, Some(summary.clone()), Some("boom"));
            let painted = header_text(&call, 80);
            assert!(
                painted.starts_with(text::agent::STEP_MARK_FILLED)
                    || painted.starts_with(text::agent::STEP_MARK_HOLLOW),
                "{name}/{status:?} 行首应为步骤方块：{painted:?}"
            );
            assert!(
                painted.contains(verb),
                "{name}/{status:?} 第 1 行应含动词 {verb}：{painted:?}"
            );
            for status_text in [
                text::LX_CHAT_TOOL_INPUT_STREAMING,
                text::LX_CHAT_TOOL_PENDING,
                text::LX_CHAT_TOOL_RUNNING,
                text::LX_CHAT_TOOL_COMPLETED,
                text::LX_CHAT_TOOL_FAILED,
                text::LX_CHAT_TOOL_CANCELLED,
                text::LX_CHAT_TOOL_INTERRUPTED,
            ] {
                assert!(
                    !painted.contains(status_text),
                    "{name}/{status:?} 第 1 行不该有状态文字 {status_text:?}：{painted:?}"
                );
            }
            if let Some(path) = call.summary.as_ref().and_then(|s| s.path.as_deref()) {
                assert!(
                    !painted.contains(path),
                    "{name}/{status:?} 第 1 行不该有路径：{painted:?}"
                );
            }
            assert!(
                !painted.contains(text::LX_CHAT_TOOL_STATUS_SEP.trim()),
                "{name}/{status:?} 第 1 行不该有分隔符：{painted:?}"
            );
        }

        for (status, suffix) in [
            (ToolStatus::Failed, text::LX_CHAT_TOOL_FAILED),
            (ToolStatus::Interrupted, text::LX_CHAT_TOOL_INTERRUPTED),
            (ToolStatus::Cancelled, text::LX_CHAT_TOOL_CANCELLED),
        ] {
            let call = tool_call(name, status, Some(summary.clone()), Some("boom"));
            let painted = header_text(&call, 80);
            assert_eq!(
                painted,
                format!("{} {verb} · {suffix}", text::agent::STEP_MARK_FILLED),
                "{name}/{status:?} 标题应统一带状态后缀：{painted:?}"
            );
        }
    }
}

/// 完成态不显示 `done`；失败态标题带 `· failed`，详情行展示 `target — error`。
#[test]
fn completed_has_no_done_label_and_failed_includes_target_before_error() {
    let completed = tool_call("read", ToolStatus::Completed, Some(read_summary()), None);
    let painted = full_text(&completed, 80);
    assert!(
        !painted.contains(text::LX_CHAT_TOOL_COMPLETED),
        "完成态不再显示 done：{painted:?}"
    );
    assert!(painted.contains("src/ui/style.rs"), "{painted:?}");

    let failed = tool_call(
        "read",
        ToolStatus::Failed,
        Some(read_summary()),
        Some("permission denied"),
    );
    let header_line = header_text(&failed, 100);
    assert_eq!(header_line, "■ Read · failed");
    let detail_line = detail_text(&failed, 100);
    assert_eq!(detail_line, "  └─ src/ui/style.rs — permission denied");
}

/// `read` 详情只有一条路径，使用收口连接符；连接符同通知组件同色。
#[test]
fn read_detail_uses_the_leaf_connector() {
    let mut summary = read_summary();
    summary.truncated = true;
    let call = tool_call("read", ToolStatus::Completed, Some(summary), None);
    let painted = detail_text(&call, 80);
    let rows: Vec<&str> = painted.split('\n').collect();
    assert_eq!(rows.len(), 1, "只保留路径：{painted:?}");
    assert!(rows[0].starts_with(text::agent::TREE_LEAF), "{painted:?}");
    let segments = detail_segments(&call, 80);
    assert_eq!(
        segments[0].0,
        text::agent::TREE_LEAF,
        "首段必须是收口连接符"
    );
    assert_eq!(
        segments[0].1,
        style::chat_notice_connector(),
        "连接符用通知同款灰色+粗"
    );
}

#[test]
fn detail_nodes_use_branch_and_leaf_prefixes() {
    let mut summary = edit_summary();
    summary.partial = true;
    let call = tool_call("edit", ToolStatus::Completed, Some(summary), None);
    let painted = detail_text(&call, 80);
    let rows: Vec<&str> = painted.split('\n').collect();
    assert_eq!(rows.len(), 2, "路径计数 + partial：{painted:?}");
    assert!(rows[0].starts_with(text::agent::TREE_BRANCH), "{painted:?}");
    assert!(rows[1].starts_with(text::agent::TREE_LEAF), "{painted:?}");
}

/// 第 2 行的参数：路径浅黄、增删绿/红。
#[test]
fn detail_line_carries_params_with_their_own_colors() {
    let write = tool_call("write", ToolStatus::Completed, Some(write_summary()), None);
    let segments = detail_segments(&write, 80);
    let path = segments
        .iter()
        .find(|(text, _)| text.contains("docs/notes.md"))
        .cloned()
        .expect("路径段");
    assert_eq!(path.1, style::chat_tool_param(), "路径用参数浅黄色");

    // edit 的增删计数。
    let edit = tool_call("edit", ToolStatus::Completed, Some(edit_summary()), None);
    let segments = detail_segments(&edit, 80);
    let added = segments
        .iter()
        .find(|(text, _)| text.ends_with(text::agent::added_label(12).as_str()))
        .cloned()
        .expect("+12 段");
    assert_eq!(added.1, style::agent_added(), "新增绿");
    let removed = segments
        .iter()
        .find(|(text, _)| text.ends_with(text::agent::removed_label(4).as_str()))
        .cloned()
        .expect("-4 段");
    assert_eq!(removed.1, style::agent_removed(), "删除红");
}

/// 失败：**整行第 1 行红**（`■ Verb · failed`），第 2 行显示 `target — <single-line error>`（无计数）。
#[test]
fn failed_header_is_red_and_detail_shows_target_and_error() {
    for (name, summary) in [
        ("read", read_summary()),
        ("search", search_summary()),
        ("edit", edit_summary()),
        ("write", write_summary()),
    ] {
        let summary_path = summary.path.clone().expect("有路径");
        let call = tool_call(
            name,
            ToolStatus::Failed,
            Some(summary),
            Some("read /etc/shadow failed: permission denied\nsecond line"),
        );
        let (painted, grid) = render_row(&call, 120);
        let (header_line, detail_line) = painted.split_once('\n').expect("两行");
        // 第 1 行整行红 + 粗。
        let fail = style::agent_fail();
        for x in 0..u16::try_from(header_line.width()).unwrap_or(0) {
            let glyph = grid.cell(x, 0);
            if glyph.ch == ' ' {
                continue;
            }
            assert_eq!(
                glyph.style.fg, fail.fg,
                "{name} 第 1 行应整行红：{header_line:?}"
            );
        }
        assert!(
            detail_line.contains(&summary_path)
                && detail_line.contains(" — ")
                && detail_line.contains("permission denied second line"),
            "{name} 第 2 行显示 `target — error`：{detail_line:?}"
        );
        for extra in ["12-40", "+12", "-4", "3 matches", "+18"] {
            assert!(
                !detail_line.contains(extra),
                "{name} 失败时第 2 行不该显示计数 {extra:?}：{detail_line:?}"
            );
        }
        // 错误文案用 Crisp Slate 正文色（不是红），红只在第 1 行；└─ 连接符保持默认灰。
        assert_eq!(
            grid.cell(2, 1).style.fg,
            style::chat_notice_connector().fg,
            "{name} 失败时 └─ 连接符必须保持默认灰"
        );
        let error_segment = detail_segments(&call, 120)
            .into_iter()
            .find(|(text, _)| text.contains("permission denied"))
            .expect("错误段");
        assert_eq!(
            error_segment.1,
            style::md_read_body(),
            "{name} 错误文案用 Crisp Slate 阅读正文色"
        );
    }
}

/// 中断：第 1 行黄（`■ Edit · interrupted`），第 2 行显示 `path — reason`（无 error 时显示 path；无 path 且无 error 时空收口）。
#[test]
fn interrupted_header_is_yellow_and_detail_shows_target_and_reason() {
    let call = tool_call(
        "edit",
        ToolStatus::Interrupted,
        Some(edit_summary()),
        Some("interrupted before completion"),
    );
    let (painted, grid) = render_row(&call, 100);
    let (header_line, detail_line) = painted.split_once('\n').expect("两行");
    assert_eq!(
        grid.cell(0, 0).style.fg,
        style::agent_warn().fg,
        "中断方块黄色"
    );
    assert_eq!(
        grid.cell(2, 1).style.fg,
        style::chat_notice_connector().fg,
        "中断单卡 └─ 连接符必须保持默认灰"
    );
    assert_eq!(
        grid.cell(5, 1).style.fg,
        style::chat_tool_param().fg,
        "中断单卡路径保持参数浅黄"
    );
    assert!(
        header_line.contains("Edit · interrupted"),
        "第 1 行动词与状态：{header_line:?}"
    );
    assert!(
        detail_line.contains("src/app/state.rs — interrupted before completion"),
        "第 2 行路径 + 原因：{detail_line:?}"
    );

    // 无 error 且有 path：只保留路径。
    let bare_with_path = tool_call("edit", ToolStatus::Interrupted, Some(edit_summary()), None);
    assert_eq!(detail_text(&bare_with_path, 80), "  └─ src/app/state.rs");

    // 无 error 且无 path：回退展示状态标签，不再留下空收口前缀。
    let bare = tool_call("edit", ToolStatus::Interrupted, None, None);
    assert_eq!(
        detail_text(&bare, 80),
        format!("  {} interrupted", text::agent::MARKER_TREE_LEAF)
    );
}

/// 取消：实心 muted 方块 + `■ Read · cancelled` + 第 2 行 `path (cancelled)`。
#[test]
fn cancelled_uses_filled_muted_square_and_inline_cancelled_suffix() {
    let call = tool_call("read", ToolStatus::Cancelled, Some(read_summary()), None);
    let (painted, grid) = render_row(&call, 80);
    let (header_line, detail_line) = painted.split_once('\n').expect("两行");
    assert_eq!(header_line.trim_end(), "■ Read · cancelled");
    assert_eq!(grid.cell(0, 0).style, style::muted());
    assert_eq!(grid.cell(2, 0).style, style::muted());
    assert_eq!(detail_line.trim_end(), "  └─ src/ui/style.rs (cancelled)");

    let no_path = tool_call("read", ToolStatus::Cancelled, None, None);
    let (np_rendered, _) = render_row(&no_path, 80);
    let (_, np_detail) = np_rendered.split_once('\n').expect("两行");
    assert_eq!(np_detail.trim_end(), "  └─ cancelled");
}

/// 没有参数可展示的进行中状态：第 2 行用 dim 状态词兜底，永不为空。
#[test]
fn open_states_without_params_fall_back_to_a_status_word() {
    for (status, expected) in [
        (
            ToolStatus::InputStreaming,
            text::LX_CHAT_TOOL_INPUT_STREAMING,
        ),
        (ToolStatus::Pending, text::LX_CHAT_TOOL_PENDING),
        (ToolStatus::Running, text::LX_CHAT_TOOL_RUNNING),
    ] {
        let call = tool_call("read", status, None, None);
        let detail = detail_text(&call, 80);
        assert!(
            detail.contains(expected),
            "{status:?} 第 2 行应兜底 {expected:?}：{detail:?}"
        );
        assert!(
            detail.starts_with(text::agent::MARKER_TREE_LEAF.trim_end().trim_start())
                || detail.contains(text::agent::MARKER_TREE_LEAF),
            "{status:?} 兜底同样带连接符：{detail:?}"
        );
    }
    // 完成态没有兜底：`read` 无路径时保留一行空收口，不再产生 0 行块。
    let done = tool_call("read", ToolStatus::Completed, None, None);
    assert_eq!(
        detail_text(&done, 80),
        text::agent::TREE_LEAF,
        "完成态无摘要时仍占一行"
    );
}

/// 方块呼吸：运行中两帧交替，终态静态。
#[test]
fn step_square_breathes_while_open_and_stays_static_when_settled() {
    let open = tool_call("read", ToolStatus::Running, Some(read_summary()), None);
    for frame in 0..text::agent::STEP_BREATH_TICKS {
        let (painted, _) = render_row_at(&open, 40, frame);
        assert!(
            painted.starts_with(text::agent::STEP_MARK_FILLED),
            "帧 {frame} 应为实心：{painted}"
        );
    }
    for frame in text::agent::STEP_BREATH_TICKS..text::agent::STEP_BREATH_TICKS * 2 {
        let (painted, _) = render_row_at(&open, 40, frame);
        assert!(
            painted.starts_with(text::agent::STEP_MARK_HOLLOW),
            "帧 {frame} 应为空心：{painted}"
        );
    }
    // 终态与帧无关：完成 / 失败 / 中断恒实心（取消恒空心，见下个测试）。
    for status in [
        ToolStatus::Completed,
        ToolStatus::Failed,
        ToolStatus::Interrupted,
    ] {
        let call = tool_call("read", status, Some(read_summary()), Some("boom"));
        for frame in [0usize, text::agent::STEP_BREATH_TICKS, 13] {
            let (painted, _) = render_row_at(&call, 40, frame);
            assert!(
                painted.starts_with(text::agent::STEP_MARK_FILLED),
                "{status:?} 帧 {frame} 应停为静态实心：{painted}"
            );
        }
    }
}

/// 完成态：静态翡翠绿方块 + 动词，不出现 braille 转轮。
#[test]
fn completed_tool_has_square_and_verb() {
    let cases: [(&str, ToolSummary, &str); 3] = [
        ("search", search_summary(), text::agent::VERB_TOOL_SEARCH),
        ("edit", edit_summary(), text::agent::VERB_TOOL_EDIT),
        ("write", write_summary(), text::agent::VERB_TOOL_WRITE),
    ];
    for (name, summary, verb) in cases {
        let call = tool_call(name, ToolStatus::Completed, Some(summary), None);
        let (painted, grid) = render_row(&call, 80);
        assert!(
            !painted
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch)),
            "{name} 完成态不得出现 braille 转轮：{painted}"
        );
        assert!(
            painted.starts_with(text::agent::STEP_MARK_FILLED),
            "{name} 行首为静态方块：{painted}"
        );
        let (header_line, _) = painted.split_once('\n').expect("两行");
        // 标题行 = `■ <动词>`：只有方块与固定动词。
        let expected = format!("{} {verb}", text::agent::STEP_MARK_FILLED);
        assert!(
            header_line.trim_end().starts_with(&expected),
            "{name} 标题行以 `{expected}` 起头：{header_line:?}"
        );
        if name == "search" {
            assert_eq!(header_line.trim_end(), "■ Search");
            assert!(
                detail_text(&call, 80).contains(text::agent::matches_label(3).as_str()),
                "search 把命中数放树体首行"
            );
        }
        // 不再有步骤图标：方块后直接是动词（类型图标只在 `[UI]` 查看器样例里）。
        for icon in [
            text::agent::ICON_READ,
            text::agent::ICON_SEARCH,
            text::agent::ICON_EDIT,
            text::agent::ICON_WRITE,
        ] {
            assert!(
                !header_line.contains(icon),
                "{name} 不再画步骤图标 {icon:?}：{header_line:?}"
            );
        }
        // 完成方块：翡翠绿、不加粗、**不压暗**。
        let lead = grid.cell(0, 0).style;
        assert_eq!(
            lead.fg,
            style::chat_step_mark_done().fg,
            "{name} 完成方块翡翠绿"
        );
        assert!(
            !lead.add_modifier.contains(ratatui::style::Modifier::BOLD),
            "{name} 完成方块不加粗（与运行中区分）"
        );
        assert!(
            !lead.add_modifier.contains(ratatui::style::Modifier::DIM),
            "{name} 完成方块不压暗"
        );
        assert_ne!(lead.fg, style::accent().fg, "{name} 不与边框青同色");
    }
}

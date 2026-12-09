//! 形态 3 工具 Hook 测试：正常态 0 额外行高 + 标题徽标、异常态 1 行紧凑外露、
//! 点击徽标/异常行独立展开（不联动工具正文/输出）、`├─` 续行留 `│` 与 `└─` 留白对齐、窄宽几何一致。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::state::{
    AppState, AssistantStepView, CardSection, CardTarget, ChatMessageView, CommandView,
    HookEventView, Lx, ProcessStateView, SearchDetailView, SearchMatchView, ToolCallView,
    ToolDetailView, ToolStatus, ToolSummary,
};
use crate::app::update::toggle_lx_card;
use crate::chat::hooks::{HookHandlerType, HookRunStatus};
use crate::config::hooks::{HookEventName, HookSource};
use crate::ui::main_content::lx::grid::CONTINUATION;
use crate::ui::main_content::lx::history::{self, CardKind, PaneCache};
use crate::ui::main_content::lx::history_hit;
use crate::ui::style;

fn sample_hook(
    id: &str,
    pos: i64,
    event_name: HookEventName,
    status: HookRunStatus,
    call_id: &str,
    summary: &str,
) -> AssistantStepView {
    AssistantStepView::Hook {
        position: pos,
        event: HookEventView {
            id: id.into(),
            sequence: pos,
            event_name,
            event_label: event_name.pascal_name().into(),
            handler_type: HookHandlerType::Command,
            source: HookSource::Repo,
            source_label: "project".into(),
            status,
            status_message: None,
            summary_text: summary.into(),
            executed_content: summary.into(),
            entries: Vec::new(),
            has_injected_context: false,
            visible: true,
            duration_ms: 12,
            created_at_ms: 1_000,
            message_id: Some("m1".into()),
            step_position: Some(pos),
            target_summary: None,
            trigger_detail: None,
            tool_call_id: Some(call_id.into()),
        },
    }
}

fn msg_with(steps: Vec<AssistantStepView>) -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: "m1".into(),
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 1,
        shell: None,
        steps,
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

fn read_tool(call_id: &str) -> ToolCallView {
    let mut call = ToolCallView::new(call_id, "read", 0);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary {
        path: Some("src/main.rs".into()),
        range: Some((1, 120)),
        read_lines: Some(120),
        ..ToolSummary::default()
    }));
    call
}

fn search_tool_with_matches(call_id: &str, count: usize) -> ToolCallView {
    let mut call = ToolCallView::new(call_id, "search", 0);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary {
        path: Some("src".into()),
        pattern: Some("render".into()),
        matches: Some(count),
        ..ToolSummary::default()
    }));
    let matches = (1..=count)
        .map(|i| SearchMatchView {
            path: format!("src/f{i}.rs"),
            line: i * 10,
            text: format!("fn render_{i}() {{}}"),
            line_truncated: false,
        })
        .collect();
    call.detail = Some(Box::new(ToolDetailView::Search(SearchDetailView {
        matches,
        truncated: false,
        files_scanned: count,
    })));
    call
}

fn command_tool_with_output(call_id: &str, lines: usize) -> ToolCallView {
    let mut call = ToolCallView::new(call_id, "exec_command", 0);
    call.status = ToolStatus::Completed;
    let output_tail = (0..lines)
        .map(|i| format!("output line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    call.detail = Some(Box::new(ToolDetailView::Command(CommandView {
        process_session_id: Some(7),
        command: "cargo test".into(),
        cwd: "/repo".into(),
        tty: false,
        state: ProcessStateView::Exited { code: Some(0) },
        duration_ms: Some(241),
        output_preview: Vec::new(),
        truncated: false,
        dropped_bytes: 0,
        output_tail,
        started_at_ms: Some(1_000),
        ended_at_ms: Some(1_241),
    })));
    call
}

fn render_lines_and_buf(lx: &Lx, area: Rect) -> (Vec<String>, Buffer) {
    let mut cache = PaneCache::default();
    render_lines_and_buf_with_cache(lx, area, &mut cache)
}

fn render_lines_and_buf_with_cache(
    lx: &Lx,
    area: Rect,
    cache: &mut PaneCache,
) -> (Vec<String>, Buffer) {
    let mut buf = Buffer::empty(area);
    let mut grid = history::Grid::new(area);
    let _total = history::render(&mut grid, area, lx, 0, cache);
    crate::ui::main_content::lx::tests::blit_grid(area, &mut buf, &grid);
    let lines = (0..area.height)
        .map(|y| {
            let mut s = String::new();
            for x in area.x..area.right() {
                let sym = buf[(x, y)].symbol();
                if sym != "\0" {
                    s.push_str(sym);
                }
            }
            s.trim_end().to_string()
        })
        .collect();
    (lines, buf)
}

#[test]
fn form3_normal_hooks_add_zero_extra_rows_and_show_muted_header_badge() {
    let area = Rect::new(0, 0, 80, 14);
    let mut lx_plain = Lx::new();
    lx_plain
        .chat
        .messages
        .push(msg_with(vec![AssistantStepView::Tool {
            position: 0,
            call: read_tool("c1"),
        }]));
    assert!(lx_plain.chat.toggle_summary_group("m1", "c1"));

    let mut lx_hooks = Lx::new();
    lx_hooks.chat.messages.push(msg_with(vec![
        AssistantStepView::Tool {
            position: 0,
            call: read_tool("c1"),
        },
        sample_hook(
            "h-pre",
            1,
            HookEventName::PreToolUse,
            HookRunStatus::Completed,
            "c1",
            "checked path ok",
        ),
        sample_hook(
            "h-post",
            2,
            HookEventName::PostToolUse,
            HookRunStatus::Completed,
            "c1",
            "lint passed",
        ),
    ]));
    assert!(lx_hooks.chat.toggle_summary_group("m1", "c1"));

    let mut cache_plain = PaneCache::default();
    let mut cache_hooks = PaneCache::default();
    let plain_rows = history::layout(area, &lx_plain, &mut cache_plain).total_rows;
    let hooks_rows = history::layout(area, &lx_hooks, &mut cache_hooks).total_rows;
    assert_eq!(
        hooks_rows, plain_rows,
        "正常态工具 Hook 折叠态必须 0 额外行高"
    );

    let (lines, buf) = render_lines_and_buf(&lx_hooks, area);
    let header_row = lines
        .iter()
        .position(|l| l.starts_with("■ Read · 2 hooks"))
        .expect("Form 3 header badge");
    assert_eq!(lines[header_row], "■ Read · 2 hooks");
    assert_eq!(lines[header_row + 1], "  └─ src/main.rs:1-120 (120 lines)");
    // 不得出现独立 ◆ Hook 卡片
    assert!(!lines.iter().any(|l| l.contains('◆')));

    let badge_col = lines[header_row].find("· 2 hooks").expect("badge col") as u16;
    let cell = &buf[(badge_col + 2, header_row as u16)];
    assert!(cell.modifier.contains(Modifier::DIM), "正常徽标使用 muted");
}

#[test]
fn form3_anomalous_hook_exposes_one_compact_alert_line_with_warn_or_fail_badge() {
    let area = Rect::new(0, 0, 90, 14);
    let mut lx = Lx::new();
    lx.chat.messages.push(msg_with(vec![
        AssistantStepView::Tool {
            position: 0,
            call: read_tool("c1"),
        },
        sample_hook(
            "h-blk",
            1,
            HookEventName::PreToolUse,
            HookRunStatus::Blocked,
            "c1",
            "protected path",
        ),
    ]));

    // 含异常 Hook 的可折叠工具不得进大折叠，直接外露
    let mut cache = PaneCache::default();
    let snap = cache.snapshot(history::content_rect(area).width, &lx);
    assert!(
        !snap
            .cards
            .iter()
            .any(|c| matches!(c.kind, CardKind::ToolSummary { .. })),
        "含异常 Hook 的工具不得进入大折叠"
    );

    let (lines, buf) = render_lines_and_buf(&lx, area);
    assert_eq!(lines[0], "■ Read · 1 hook blocked");
    assert_eq!(lines[1], "  ├─ src/main.rs:1-120 (120 lines)");
    assert_eq!(lines[2], "  └─ hook blocked · PreToolUse · protected path");

    // 标题徽标为 warn 黄，树体连接符保持中性灰
    let badge_x = lines[0].find("1 hook blocked").expect("badge") as u16;
    assert_eq!(
        Some(buf[(badge_x, 0)].fg),
        style::agent_warn().fg,
        "Blocked 徽标必须使用 agent_warn"
    );
    assert_eq!(
        buf[(2, 1)].fg,
        ratatui::style::Color::Reset,
        "├─ 连接符保持中性"
    );
    assert_eq!(
        buf[(2, 2)].fg,
        ratatui::style::Color::Reset,
        "└─ 连接符保持中性"
    );
    assert_eq!(
        Some(buf[(5, 2)].fg),
        style::agent_warn().fg,
        "紧凑异常文案使用 agent_warn"
    );

    // 混合 1 normal + 1 failed -> 标题徽标 `· 2 hooks (1 failed)` 使用 agent_fail 红
    let mut lx_fail = Lx::new();
    lx_fail.chat.messages.push(msg_with(vec![
        AssistantStepView::Tool {
            position: 0,
            call: read_tool("c2"),
        },
        sample_hook(
            "h-pre",
            1,
            HookEventName::PreToolUse,
            HookRunStatus::Completed,
            "c2",
            "ok",
        ),
        sample_hook(
            "h-post",
            2,
            HookEventName::PostToolUse,
            HookRunStatus::Failed,
            "c2",
            "exit 1",
        ),
    ]));
    let (fail_lines, fail_buf) = render_lines_and_buf(&lx_fail, area);
    assert_eq!(fail_lines[0], "■ Read · 2 hooks (1 failed)");
    assert_eq!(fail_lines[2], "  └─ hook failed · PostToolUse · exit 1");
    let fail_x = fail_lines[0]
        .find("2 hooks (1 failed)")
        .expect("fail badge") as u16;
    assert_eq!(Some(fail_buf[(fail_x, 0)].fg), style::agent_fail().fg);
}

#[test]
fn form3_badge_click_and_anomalous_line_toggle_independently_of_tool_output_and_keep_tree_bars() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    {
        let chat = &mut state.pane_mut_anywhere(pane).expect("pane").lx.chat;
        chat.messages.push(msg_with(vec![
            AssistantStepView::Tool {
                position: 0,
                call: command_tool_with_output("cmd-1", 10),
            },
            sample_hook(
                "h1",
                1,
                HookEventName::PreToolUse,
                HookRunStatus::Completed,
                "cmd-1",
                "checked command",
            ),
            sample_hook(
                "h2",
                2,
                HookEventName::PostToolUse,
                HookRunStatus::Completed,
                "cmd-1",
                "audited command",
            ),
            AssistantStepView::Tool {
                position: 3,
                call: search_tool_with_matches("srch-1", 5),
            },
            sample_hook(
                "h3",
                4,
                HookEventName::PreToolUse,
                HookRunStatus::Blocked,
                "srch-1",
                "blocked pattern",
            ),
        ]));
        assert!(chat.toggle_summary_group("m1", "cmd-1"));
    }

    let area = Rect::new(0, 0, 96, 30);
    let mut cache = PaneCache::default();

    // 1. cmd-1（正常 hook，带可折叠多行输出）：点击 `· 2 hooks` 只展开 hook 子树，不展开命令输出！
    let (lines, _) = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        render_lines_and_buf_with_cache(lx, area, &mut cache)
    };
    let cmd_header_y = lines
        .iter()
        .position(|l| l.starts_with("■ Run command · 2 hooks"))
        .expect("cmd header") as u16;
    let badge_col = lines[usize::from(cmd_header_y)]
        .find("· 2 hooks")
        .expect("badge col") as u16;

    let hit_badge = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        history_hit::card_target_at_source(
            area,
            0,
            history::HistorySource::from(lx),
            area.x + badge_col + 2,
            area.y + cmd_header_y,
            &mut cache,
        )
    };
    assert_eq!(
        hit_badge,
        Some(CardTarget::ToolHooks {
            call_id: "cmd-1".into(),
        })
    );
    // 标题前半部分（`■ Run command`）不得命中 ToolHooks
    let hit_cmd_title = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        history_hit::card_target_at_source(
            area,
            0,
            history::HistorySource::from(lx),
            area.x + 2,
            area.y + cmd_header_y,
            &mut cache,
        )
    };
    assert!(
        !matches!(hit_cmd_title, Some(CardTarget::ToolHooks { .. })),
        "点击标题动词不得命中 ToolHooks：{hit_cmd_title:?}"
    );

    assert!(toggle_lx_card(&mut state, pane, hit_badge.expect("badge")));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.hooks.tool_hooks_expanded("cmd-1"));
        assert!(
            !lx.chat
                .section_is_expanded("m1", "cmd-1", CardSection::Output)
        );
    }

    // 展开后验证 `├─` 续行留 `│`（`output line 9` 和 `more lines` 必须变为 `  │  `），`└─ hooks` 续行留白
    let (exp_lines, _) = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        render_lines_and_buf_with_cache(lx, area, &mut cache)
    };
    let cmd_out_start = exp_lines
        .iter()
        .position(|l| l.contains("output line 0"))
        .expect("output line 0");
    assert!(
        exp_lines[cmd_out_start].starts_with("  ├─ "),
        "原 └─ 输出块首行必须转为 ├─：{exp_lines:?}"
    );
    assert!(
        exp_lines[cmd_out_start + 1].starts_with("  │  "),
        "├─ 续行必须保留 │：{exp_lines:?}"
    );
    let hooks_hdr = exp_lines
        .iter()
        .position(|l| l.starts_with("  └─ hooks · 2 calls (24ms)"))
        .expect("expanded hooks subtree header");
    assert_eq!(
        exp_lines[hooks_hdr + 1],
        "     • PreToolUse · 12ms (project, command): checked command"
    );
    assert_eq!(
        exp_lines[hooks_hdr + 2],
        "     • PostToolUse · 12ms (project, command): audited command"
    );

    // 2. srch-1（异常 hook + 可折叠搜索命中）：点击标题动词展开搜索命中，点击异常外露行独立展开 hook 子树
    let srch_hdr_y = exp_lines
        .iter()
        .position(|l| l.starts_with("■ Search · 1 hook blocked"))
        .expect("search header") as u16;
    let alert_y = exp_lines
        .iter()
        .position(|l| l == "  └─ hook blocked · PreToolUse · blocked pattern")
        .expect("anomalous exposed line") as u16;

    // 点异常外露行只展开 hooks，不展开搜索命中
    let hit_alert = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        history_hit::card_target_at_source(
            area,
            0,
            history::HistorySource::from(lx),
            area.x + 8,
            area.y + alert_y,
            &mut cache,
        )
    };
    assert_eq!(
        hit_alert,
        Some(CardTarget::ToolHooks {
            call_id: "srch-1".into(),
        })
    );
    assert!(toggle_lx_card(&mut state, pane, hit_alert.expect("alert")));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.hooks.tool_hooks_expanded("srch-1"));
        assert!(
            !lx.chat
                .section_is_expanded("m1", "srch-1", CardSection::Body)
        );
    }
    let _ = render_lines_and_buf_with_cache(
        &state.pane_anywhere(pane).expect("pane").lx,
        area,
        &mut cache,
    );

    // 点 Search 标题文字只展开搜索命中，不收起 hooks
    let hit_search_title = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        history_hit::card_target_at_source(
            area,
            0,
            history::HistorySource::from(lx),
            area.x + 3,
            area.y + srch_hdr_y,
            &mut cache,
        )
    };
    assert_eq!(
        hit_search_title,
        Some(CardTarget::Tool {
            message_id: "m1".into(),
            call_id: "srch-1".into(),
            section: CardSection::Body,
        })
    );
    assert!(toggle_lx_card(
        &mut state,
        pane,
        hit_search_title.expect("search")
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.hooks.tool_hooks_expanded("srch-1"));
        assert!(
            lx.chat
                .section_is_expanded("m1", "srch-1", CardSection::Body)
        );
    }

    // 再次点击 Search 标题行上的 `· 1 hook blocked` 收起为 1 行异常外露，而 Search 命中保持展开
    let (both_exp, _) = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        render_lines_and_buf_with_cache(lx, area, &mut cache)
    };
    let srch_hdr_y2 = both_exp
        .iter()
        .position(|l| l.starts_with("■ Search · 1 hook blocked"))
        .expect("search header 2") as u16;
    let srch_badge_col = both_exp[usize::from(srch_hdr_y2)]
        .find("· 1 hook blocked")
        .expect("search badge") as u16;
    let hit_srch_badge = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        history_hit::card_target_at_source(
            area,
            0,
            history::HistorySource::from(lx),
            area.x + srch_badge_col + 2,
            area.y + srch_hdr_y2,
            &mut cache,
        )
    };
    assert_eq!(
        hit_srch_badge,
        Some(CardTarget::ToolHooks {
            call_id: "srch-1".into(),
        })
    );
    assert!(toggle_lx_card(
        &mut state,
        pane,
        hit_srch_badge.expect("srch badge")
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(!lx.hooks.tool_hooks_expanded("srch-1"));
        assert!(
            lx.chat
                .section_is_expanded("m1", "srch-1", CardSection::Body)
        );
    }
}

#[test]
fn form3_narrow_widths_and_markdown_summary_preserve_rows_equals_render() {
    let mut lx = Lx::new();
    let mut call = read_tool("c-md");
    call.status = ToolStatus::Completed;
    lx.chat.messages.push(msg_with(vec![
        AssistantStepView::Tool { position: 0, call },
        sample_hook(
            "h-md",
            1,
            HookEventName::PreToolUse,
            HookRunStatus::Blocked,
            "c-md",
            "**policy**:\n- deny `rm -rf`\n- check path",
        ),
    ]));

    for expanded in [false, true] {
        if expanded {
            lx.hooks.toggle_tool_hooks("c-md");
        }
        for width in [0u16, 1, 4, 6, 12, 24, 48, 80] {
            let area = Rect::new(0, 0, width, 40);
            let mut cache = PaneCache::default();
            let computed = history::layout(area, &lx, &mut cache);
            let mut grid = history::Grid::new(area);
            let rendered = history::render(&mut grid, area, &lx, 0, &mut cache);
            assert_eq!(
                rendered, computed.total_rows,
                "width={width} expanded={expanded}"
            );
            for y in 0..u16::try_from(rendered.min(usize::from(area.height))).unwrap_or(0) {
                for x in 0..width {
                    let ch = grid.cell(x, y).ch;
                    if ch != CONTINUATION {
                        assert_ne!(ch, '\u{fffd}', "width={width} expanded={expanded}");
                    }
                }
            }
            if width == 80 && expanded {
                let text = (0..rendered)
                    .map(|r| {
                        (0..width)
                            .filter_map(|x| {
                                let ch = grid.cell(x, r as u16).ch;
                                (ch != CONTINUATION).then_some(ch)
                            })
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains("hooks · 1 call (12ms)"), "{text}");
                assert!(text.contains("deny rm -rf"), "{text}");
            }
        }
    }
}

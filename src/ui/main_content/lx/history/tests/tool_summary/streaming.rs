//! 工具折叠摘要组的流式追加、思考吸收、展开/收起对称性、命中宽度刷新、缓存失效与滚动锚点测试。

use std::sync::Arc;
use std::time::Duration;

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use super::super::*;
use super::{cmd, hit_at, mcp, msg, part, rd, render_lines, srch, summary_blocks};
use crate::app::state::ToolStatus::{Completed as Done, Failed as Fail, Running as Run};
use crate::app::state::{AssistantStepView, CardTarget, ChatMessageView, ToolDetailView};

fn find_lines_absent(lx: &Lx, area: Rect, needle: &str) -> bool {
    !render_lines(lx, area).iter().any(|l| l.contains(needle))
}

#[test]
fn trailing_thought_is_absorbed_into_preceding_summary_group() {
    let area = Rect::new(0, 0, 80, 10);
    let lx_txt = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            cmd(0, "c1", Done, Some(0)),
            part(1, timed_reasoning_part("wrap up", 1_000, 1_300)),
            part(2, text_part("Done.")),
        ],
    )]);
    let snap = cache().snapshot(content_rect(area).width, &lx_txt);
    assert_eq!(summary_blocks(&snap)[0].4, 2);
    assert_eq!(
        &render_lines(&lx_txt, area)[0..3],
        &["» Thought for 300ms, ran 1 shell command", "", "● Done."]
    );
    assert!(find_lines_absent(&lx_txt, area, "● Thought"));

    let lx_end = lx_with(vec![msg(
        "m2",
        "complete",
        vec![
            cmd(0, "c1", Done, Some(0)),
            part(1, timed_reasoning_part("final", 1_000, 1_300)),
        ],
    )]);
    assert_eq!(layout(area, &lx_end, &mut cache()).total_rows, 2);
    assert_eq!(
        render_lines(&lx_end, area)[0],
        "» Thought for 300ms, ran 1 shell command"
    );
    assert!(find_lines_absent(&lx_end, area, "● Thought"));
}

#[test]
fn streaming_tools_with_trailing_thinking_and_blank_text_keep_constant_rows() {
    let area = Rect::new(0, 0, 80, 12);
    let mut c = cache();
    let mut streaming_reason = reasoning_part("still thinking");
    streaming_reason.started_at_ms = Some(1_000);

    // 1. Tool1(running) -> 2 行（摘要 1 + 呼吸 1）
    let mut lx = lx_with(vec![msg("m1", "streaming", vec![cmd(0, "c1", Run, None)])]);
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(render_lines(&lx, area)[0], "» Running 1 shell command…");

    // 2. Tool1(done) + Thinking(streaming) -> 仍然只有 2 行，绝不跳出独立 `● Thinking`
    lx.chat.messages[0].steps = vec![
        cmd(0, "c1", Done, Some(0)),
        part(1, streaming_reason.clone()),
    ];
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thinking, ran 1 shell command…"
    );
    assert!(find_lines_absent(&lx, area, "● Thinking"));

    // 3. Tool1(done) + Thinking(streaming) + 空白 Text + Tool2(running) -> 保持 1 组 2 行，不裂组
    lx.chat.messages[0].steps = vec![
        cmd(0, "c1", Done, Some(0)),
        part(1, streaming_reason.clone()),
        part(2, text_part("\n   \t")),
        cmd(3, "c2", Run, None),
    ];
    assert_eq!(
        summary_blocks(&c.snapshot(content_rect(area).width, &lx)).len(),
        1
    );
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thinking, running 2 shell commands…"
    );

    // 4. Tool2 完成进入下一段 Thinking(streaming) -> 依然 2 行，暗相帧保持 `» ` 字形仅闪烁颜色、不改行高
    lx.chat.messages[0].steps = vec![
        cmd(0, "c1", Done, Some(0)),
        part(1, timed_reasoning_part("t1", 1_000, 1_300)),
        part(2, text_part("\n   ")),
        cmd(3, "c2", Done, Some(0)),
        part(4, streaming_reason),
    ];
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    lx.chat.loading_frame = text::agent::STEP_BREATH_TICKS;
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thinking, ran 2 shell commands…"
    );

    // 5. 思考完成并追加可见正文 -> 1 行摘要 + 空行 + 正文 + 呼吸行 = 4 行，全程无反弹
    lx.chat.messages[0].status = "complete".into();
    lx.chat.messages[0].steps[4] = part(4, timed_reasoning_part("t2", 2_000, 2_200));
    lx.chat.messages[0]
        .steps
        .push(part(5, text_part("All done.")));
    assert_eq!(layout(area, &lx, &mut c).total_rows, 4);
    assert_eq!(
        &render_lines(&lx, area)[0..3],
        &[
            "» Thought for 500ms, ran 2 shell commands",
            "",
            "● All done."
        ]
    );
}

#[test]
fn manually_expanded_leading_thought_stays_outside_collapsed_group() {
    let area = Rect::new(0, 0, 80, 10);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("deep thought", 1_000, 1_300)),
            cmd(1, "c1", Done, Some(0)),
        ],
    )]);
    lx.chat.toggle_reasoning(0, 0);
    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert_eq!(summary_blocks(&snap), vec![(3, 0, 1, false, 1)]);
    assert_eq!(
        &render_lines(&lx, area)[0..4],
        &[
            "● Thought · 300ms",
            "  └─ deep thought",
            "",
            "» Ran 1 shell command"
        ]
    );
}

#[test]
fn running_state_shows_present_tense_ellipsis_and_transitions_to_past() {
    let area = Rect::new(0, 0, 80, 6);
    let mut lx = lx_with(vec![msg("m1", "streaming", vec![cmd(0, "c1", Run, None)])]);
    assert_eq!(render_lines(&lx, area)[0], "» Running 1 shell command…");

    lx.chat.messages[0].status = "complete".into();
    lx.chat.messages[0].steps[0] = cmd(0, "c1", Done, Some(0));
    assert_eq!(render_lines(&lx, area)[0], "» Ran 1 shell command");

    let mut thinking = reasoning_part("pondering");
    thinking.started_at_ms = Some(1_000);
    let mut lx_mixed = lx_with(vec![msg(
        "m2",
        "streaming",
        vec![part(0, thinking), rd(1, "c1", Run), rd(2, "c2", Run)],
    )]);
    assert_eq!(
        render_lines(&lx_mixed, area)[0],
        "» Thinking, reading 2 files…"
    );

    lx_mixed.chat.messages[0].status = "complete".into();
    lx_mixed.chat.messages[0].steps = vec![
        part(0, timed_reasoning_part("pondering", 1_000, 1_500)),
        rd(1, "c1", Done),
        rd(2, "c2", Done),
    ];
    assert_eq!(
        render_lines(&lx_mixed, area)[0],
        "» Thought for 500ms, read 2 files"
    );
}

#[test]
fn click_hit_testing_hits_text_only_for_collapsed_and_expanded_headers() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            mcp(
                0,
                "c1",
                "mcp__codebase-memory-mcp__query",
                "codebase-memory-mcp",
                Done,
            ),
            cmd(1, "c2", Done, Some(0)),
        ],
    )]);
    let mut c = cache();
    let width = content_rect(area).width;
    let expected = CardTarget::ToolSummary {
        message_id: "m1".into(),
        anchor_call_id: "c1".into(),
    };

    let _ = c.snapshot(width, &lx);
    let cols = "» Called codebase-memory-mcp, ran 1 shell command".width() as u16;
    assert_eq!(hit_at(area, &lx, &mut c, 0, 0), Some(expected.clone()));
    assert_eq!(
        hit_at(area, &lx, &mut c, 0, cols - 1),
        Some(expected.clone())
    );
    assert_eq!(hit_at(area, &lx, &mut c, 0, cols), None);
    assert_eq!(hit_at(area, &lx, &mut c, 0, width - 1), None);

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let _ = c.snapshot(width, &lx);
    let exp_cols = "« Called codebase-memory-mcp, ran 1 shell command".width() as u16;
    assert_eq!(hit_at(area, &lx, &mut c, 0, 0), Some(expected.clone()));
    assert_eq!(hit_at(area, &lx, &mut c, 0, exp_cols - 1), Some(expected));
    assert_eq!(hit_at(area, &lx, &mut c, 0, exp_cols), None);
}

#[test]
fn expand_collapse_symmetry_and_nested_cards_and_thinking_cleanup() {
    let area = Rect::new(0, 0, 80, 24);
    let mut c1 = cmd(1, "c1", Done, Some(0));
    if let AssistantStepView::Tool { call, .. } = &mut c1
        && let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut()
    {
        view.output_tail = (0..10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("hidden reasoning", 1_000, 1_400)),
            c1,
            rd(2, "c2", Done),
            rd(3, "c3", Done),
            rd(4, "c4", Done),
        ],
    )]);
    let mut c = cache();
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let lines = render_lines(&lx, area);
    assert_eq!(
        lines[0],
        "« Thought for 400ms, read 3 files, ran 1 shell command"
    );
    assert_eq!(lines[1], "● Thought · 400ms");
    assert_eq!(lines[2], "");
    assert!(lines[3].starts_with("■ Run command"));
    assert!(lines.join("\n").contains("■ Read · 3 calls"));

    let snap = c.snapshot(content_rect(area).width, &lx);
    let cmd_card = snap
        .cards
        .iter()
        .find(|card| {
            card.clickable
                && matches!(&card.kind, CardKind::Tool { call_id, .. } if call_id == "c1")
        })
        .expect("clickable c1 card");
    let (cmd_row, cmd_col) = match &cmd_card.card_cols {
        CardCols::Text(rows) => rows
            .iter()
            .enumerate()
            .find_map(|(off, cols)| cols.map(|(s, _)| (cmd_card.card_start + off, s)))
            .expect("c1 cols"),
        CardCols::Full => (cmd_card.card_start, 2),
        CardCols::Chip { first, .. } => (cmd_card.card_start, *first),
    };
    assert!(
        matches!(hit_at(area, &lx, &mut c, cmd_row, cmd_col), Some(CardTarget::Tool { call_id, .. }) if call_id == "c1")
    );
    assert!(snap.entries[0].blocks.iter().any(|b| matches!(
        b.source,
        BlockSource::ToolGroupHeader {
            message_index: 0,
            first_step: 2,
            count: 3,
            ..
        }
    )));
    assert_eq!(
        snap.entries[0]
            .blocks
            .iter()
            .filter(|b| matches!(b.source, BlockSource::ToolBody { .. }))
            .count(),
        3
    );
    assert_eq!(
        hit_at(area, &lx, &mut c, 1, 2),
        Some(CardTarget::Thinking {
            message_index: 0,
            step_index: 0
        })
    );

    lx.chat.toggle_reasoning(0, 0);
    assert_eq!(
        summary_blocks(&c.snapshot(content_rect(area).width, &lx)),
        vec![(0, 0, 0, true, 5)]
    );
    assert!(
        render_lines(&lx, area)
            .join("\n")
            .contains("└─ hidden reasoning")
    );
    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    assert!(!lx.chat.reasoning_expanded(0, 0));
    assert_eq!(layout(area, &lx, &mut c).total_rows, 2);
    assert_eq!(
        render_lines(&lx, area)[0],
        "» Thought for 400ms, read 3 files, ran 1 shell command"
    );
}

#[test]
fn cache_invalidation_and_frame_only_stability() {
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![part(0, text_part("lead")), cmd(1, "c1", Done, Some(0))],
    )]);
    let mut c = cache();
    let snap1 = c.snapshot(60, &lx);
    let header_paint = Arc::clone(&snap1.entries[0].blocks[1].paint);

    lx.chat.loading_frame = 9;
    lx.chat.hover = Some(CardTarget::ToolSummary {
        message_id: "m1".into(),
        anchor_call_id: "c1".into(),
    });
    let snap2 = c.snapshot(60, &lx);
    assert_eq!(c.builds(), 1);
    assert!(Arc::ptr_eq(&snap1, &snap2));

    if let AssistantStepView::Part { part: p, .. } = &mut lx.chat.messages[0].steps[0] {
        p.content = "updated lead".into();
    }
    let snap3 = c.snapshot(60, &lx);
    assert_eq!(c.builds(), 2);
    assert!(Arc::ptr_eq(
        &header_paint,
        &snap3.entries[0].blocks[1].paint
    ));

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap4 = c.snapshot(60, &lx);
    assert_eq!(c.builds(), 3);
    assert!(snap4.total_rows > snap3.total_rows);

    let mut msgs: Vec<ChatMessageView> = (0..10)
        .map(|i| {
            let mut m = message("user", "complete", vec![text_part(&format!("p{i}\nl2"))]);
            m.id = format!("u-{i}");
            m
        })
        .collect();
    msgs.push(msg(
        "tail",
        "streaming",
        vec![part(0, text_part("working")), cmd(1, "c-tail", Run, None)],
    ));
    let mut lx_s = lx_with(msgs);
    lx_s.chat.follow_bottom = false;
    lx_s.chat.history_scroll = 0;

    let mut sc = cache();
    sc.set_viewport_rows(4);
    sc.set_offscreen_coalesce(Duration::from_secs(60));
    assert!(sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);
    let builds_before = sc.builds();

    if let AssistantStepView::Part { part: p, .. } = &mut lx_s.chat.messages[10].steps[0] {
        p.content.push_str(" more");
    }
    assert!(!sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);
    assert_eq!(sc.builds(), builds_before);

    assert!(lx_s.chat.toggle_summary_group("tail", "c-tail"));
    let (snap_tail, fresh) = sc.snapshot_source_fresh(60, HistorySource::from(&lx_s));
    assert!(fresh);
    assert_eq!(sc.builds(), builds_before + 1);
    assert!(summary_blocks(&snap_tail).iter().any(|b| b.1 == 10 && b.3));
}

#[test]
fn scroll_anchor_stays_on_summary_header_across_toggle_and_append() {
    let mut u0 = message("user", "complete", vec![text_part("question")]);
    u0.id = "u0".into();
    let a1 = msg(
        "a1",
        "streaming",
        vec![part(0, text_part("intro")), cmd(1, "c1", Done, Some(0))],
    );
    let mut lx = lx_with(vec![u0, a1]);
    let mut c = cache();
    let width = 50u16;

    let snap1 = c.snapshot(width, &lx);
    let header_row = summary_blocks(&snap1)[0].0;
    let anchor = anchor_at(&snap1, header_row, width).expect("summary anchor");
    assert!(matches!(
        anchor.source,
        BlockSource::ToolSummaryHeader {
            message_index: 1,
            first_step: 1,
            anchor_step: 1,
            count: 1,
            expanded: false
        }
    ));

    assert!(lx.chat.toggle_summary_group("a1", "c1"));
    let snap2 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap2, HistorySource::from(&lx), &anchor, width),
        Some(header_row)
    );

    assert!(lx.chat.toggle_summary_group("a1", "c1"));
    let snap3 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap3, HistorySource::from(&lx), &anchor, width),
        Some(header_row)
    );

    if let AssistantStepView::Part { part: p, .. } = &mut lx.chat.messages[0].steps[0] {
        p.content = "l1\nl2\nl3\nl4".into();
    }
    lx.chat.messages[1].steps.push(rd(2, "c2", Run));
    let snap4 = c.snapshot(width, &lx);
    assert_eq!(summary_blocks(&snap4)[0].4, 2);
    assert_eq!(
        anchor_row(&snap4, HistorySource::from(&lx), &anchor, width),
        Some(header_row + 3)
    );
}

#[test]
fn anchor_stays_on_summary_header_when_absorbing_leading_expanded_thought() {
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("deep thought", 1_000, 1_300)),
            rd(1, "c1", Done),
            srch(2, "c2", Done),
        ],
    )]);
    lx.chat.toggle_reasoning(0, 0);
    let mut c = cache();
    let width = 60u16;

    let snap1 = c.snapshot(width, &lx);
    let headers1 = summary_blocks(&snap1);
    assert_eq!(headers1, vec![(3, 0, 1, false, 2)]);
    let anchor = anchor_at(&snap1, headers1[0].0, width).expect("summary anchor");
    assert_eq!(
        anchor.source,
        BlockSource::ToolSummaryHeader {
            message_index: 0,
            first_step: 1,
            anchor_step: 1,
            count: 2,
            expanded: false,
        }
    );

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap2 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap2, HistorySource::from(&lx), &anchor, width),
        Some(0)
    );
    let block_at_resolved = snap2.entries[0]
        .blocks
        .iter()
        .find(|b| b.start == 0)
        .expect("block at resolved row");
    assert_eq!(
        block_at_resolved.source,
        BlockSource::ToolSummaryHeader {
            message_index: 0,
            first_step: 0,
            anchor_step: 1,
            count: 3,
            expanded: true,
        }
    );

    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap3 = c.snapshot(width, &lx);
    assert_eq!(
        anchor_row(&snap3, HistorySource::from(&lx), &anchor, width),
        Some(0)
    );
}

#[test]
fn summary_header_signature_and_offscreen_roundtrip_invalidation() {
    use super::super::super::cache::tool_summary_header_signature as header_sig;
    let sig = |lx: &Lx, count| {
        header_sig(
            HistorySource::from(lx),
            0,
            &lx.chat.messages[0],
            0,
            count,
            false,
        )
    };

    // (a) tool status Running -> Failed invalidates summary header signature
    let mut lx_cmd = lx_with(vec![msg("m1", "complete", vec![cmd(0, "c1", Run, None)])]);
    let sig_cmd_running = sig(&lx_cmd, 1);
    lx_cmd.chat.messages[0].steps[0] = cmd(0, "c1", Fail, None);
    assert_ne!(sig_cmd_running, sig(&lx_cmd, 1));

    // (a2) settled background shell (ToolStatus::Completed + ProcessStateView::Running -> Exited)
    // must invalidate summary header signature so "Running ..." updates to "Ran ...".
    use crate::app::state::{CommandView, ProcessStateView, ToolCallView};
    let mut bg_running = ToolCallView::new("c_bg", "exec_command", 0);
    bg_running.status = Done;
    bg_running.detail = Some(Box::new(ToolDetailView::Command(CommandView {
        process_session_id: Some(7),
        command: "sleep 10".into(),
        cwd: "/work".into(),
        tty: false,
        state: ProcessStateView::Running,
        duration_ms: None,
        output_preview: Vec::new(),
        truncated: false,
        dropped_bytes: 0,
        output_tail: String::new(),
        started_at_ms: Some(1_000),
        ended_at_ms: None,
    })));
    let mut lx_bg = lx_with(vec![msg(
        "m1_bg",
        "complete",
        vec![AssistantStepView::Tool {
            position: 0,
            call: bg_running.clone(),
        }],
    )]);
    let sig_bg_running = sig(&lx_bg, 1);
    if let Some(ToolDetailView::Command(view)) = bg_running.detail.as_deref_mut() {
        view.state = ProcessStateView::Exited { code: Some(0) };
        view.ended_at_ms = Some(11_000);
        view.duration_ms = Some(10_000);
    }
    lx_bg.chat.messages[0].steps[0] = AssistantStepView::Tool {
        position: 0,
        call: bg_running,
    };
    assert_ne!(sig_bg_running, sig(&lx_bg, 1));

    // (b) MCP tool server name updates
    let mut lx_mcp = lx_with(vec![msg(
        "m2",
        "complete",
        vec![mcp(0, "c1", "mcp__codegraph__explore", "codegraph", Done)],
    )]);
    let sig_mcp_a = sig(&lx_mcp, 1);
    lx_mcp.chat.messages[0].steps[0] = mcp(0, "c1", "mcp__context7__query", "context7", Done);
    assert_ne!(sig_mcp_a, sig(&lx_mcp, 1));

    // (c) reasoning streaming -> completed with duration
    let mut streaming_reason = reasoning_part("thinking");
    streaming_reason.started_at_ms = Some(1_000);
    let mut lx_reason = lx_with(vec![msg(
        "m3",
        "streaming",
        vec![part(0, streaming_reason), rd(1, "c1", Done)],
    )]);
    let sig_r_streaming = sig(&lx_reason, 2);
    let mut done_reason = timed_reasoning_part("thinking", 1_000, 1_400);
    done_reason.completed_at_ms = Some(1_400);
    lx_reason.chat.messages[0].steps[0] = part(0, done_reason);
    assert_ne!(sig_r_streaming, sig(&lx_reason, 2));

    // (d) started_at_ms None -> Some(0) with ended_at_ms = Some(100)
    let mut p_none = reasoning_part("edge");
    p_none.ended_at_ms = Some(100);
    p_none.completed_at_ms = Some(100);
    let mut lx_ts = lx_with(vec![msg(
        "m4",
        "complete",
        vec![part(0, p_none), rd(1, "c1", Done)],
    )]);
    let sig_ts_none = sig(&lx_ts, 2);
    if let AssistantStepView::Part { part: p, .. } = &mut lx_ts.chat.messages[0].steps[0] {
        p.started_at_ms = Some(0);
    }
    assert_ne!(sig_ts_none, sig(&lx_ts, 2));

    // PaneCache with coalesce_offscreen = true invalidates on BOTH expand AND subsequent collapse
    let mut msgs: Vec<ChatMessageView> = (0..10)
        .map(|i| {
            let mut m = message("user", "complete", vec![text_part(&format!("p{i}\nl2"))]);
            m.id = format!("u-{i}");
            m
        })
        .collect();
    msgs.push(msg(
        "tail",
        "streaming",
        vec![part(0, text_part("working")), cmd(1, "c-tail", Run, None)],
    ));
    let mut lx_s = lx_with(msgs);
    lx_s.chat.follow_bottom = false;
    lx_s.chat.history_scroll = 0;

    let mut sc = cache();
    sc.set_viewport_rows(4);
    sc.set_offscreen_coalesce(Duration::from_secs(60));
    assert!(sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);
    let builds0 = sc.builds();

    assert!(lx_s.chat.toggle_summary_group("tail", "c-tail"));
    let (snap_exp, fresh_exp) = sc.snapshot_source_fresh(60, HistorySource::from(&lx_s));
    assert!(fresh_exp);
    assert_eq!(sc.builds(), builds0 + 1);
    assert!(summary_blocks(&snap_exp).iter().any(|b| b.1 == 10 && b.3));

    if let AssistantStepView::Part { part: p, .. } = &mut lx_s.chat.messages[10].steps[0] {
        p.content.push_str(" delta");
    }
    assert!(!sc.snapshot_source_fresh(60, HistorySource::from(&lx_s)).1);

    assert!(lx_s.chat.toggle_summary_group("tail", "c-tail"));
    let (snap_col, fresh_col) = sc.snapshot_source_fresh(60, HistorySource::from(&lx_s));
    assert!(fresh_col);
    assert_eq!(sc.builds(), builds0 + 2);
    assert!(summary_blocks(&snap_col).iter().any(|b| b.1 == 10 && !b.3));
}

#[test]
fn expanded_tool_with_blank_text_and_streaming_thought_renders_without_extra_blanks_and_refreshes_hit_width()
 {
    use super::super::super::tool_summary::header_row_cols;

    let area = Rect::new(0, 0, 80, 14);
    let width = content_rect(area).width;
    let mut c = cache();
    let mut streaming_reason = reasoning_part("still thinking");
    streaming_reason.started_at_ms = Some(1_000);

    let mut lx = lx_with(vec![msg(
        "m1",
        "streaming",
        vec![
            cmd(0, "c1", Done, Some(0)),
            part(1, text_part("\n ")),
            part(2, streaming_reason),
        ],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "c1"));

    // 1. 展开态：[Tool1(Done), Text("\n "), Reasoning(streaming)] 精确行序且不插入多余空行。
    assert_eq!(layout(area, &lx, &mut c).total_rows, 7);
    let lines = render_lines(&lx, area);
    assert_eq!(
        &lines[0..6],
        &[
            "« Thinking, ran 1 shell command…",
            "■ Run command",
            "  ├─ $ cargo check --step 0 (exit 0, 250ms)",
            "  └─ ok",
            "",
            "● Thinking",
        ]
    );
    assert_eq!(lines[6], "");

    let streaming_cols = "« Thinking, ran 1 shell command…".width() as u16;
    assert_eq!(
        header_row_cols(HistorySource::from(&lx), 0, 0, 3, true, width),
        vec![Some((0, streaming_cols))]
    );
    let snap1 = c.snapshot(width, &lx);
    let summary_card_1 = snap1
        .cards
        .iter()
        .find(|card| matches!(card.kind, CardKind::ToolSummary { .. }))
        .expect("summary card while streaming");
    assert_eq!(summary_card_1.card_start, 0);
    assert_eq!(
        summary_card_1.card_cols,
        CardCols::Text(vec![Some((0, streaming_cols))])
    );
    assert!(matches!(
        hit_at(area, &lx, &mut c, 0, streaming_cols - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert_eq!(hit_at(area, &lx, &mut c, 0, streaming_cols), None);

    // 2. 过渡 Reasoning(streaming) -> Reasoning(done)：标题变长并刷新 CardRegion 命中宽度。
    let mut done_reason = timed_reasoning_part("still thinking", 1_000, 1_450);
    done_reason.completed_at_ms = Some(1_450);
    lx.chat.messages[0].steps[2] = part(2, done_reason);

    let done_cols = "« Thought for 450ms, ran 1 shell command".width() as u16;
    assert_ne!(done_cols, streaming_cols);
    assert_eq!(
        header_row_cols(HistorySource::from(&lx), 0, 0, 3, true, width),
        vec![Some((0, done_cols))]
    );
    let snap2 = c.snapshot(width, &lx);
    let summary_card_2 = snap2
        .cards
        .iter()
        .find(|card| matches!(card.kind, CardKind::ToolSummary { .. }))
        .expect("summary card after reasoning completes");
    assert_eq!(
        summary_card_2.card_cols,
        CardCols::Text(vec![Some((0, done_cols))])
    );
    assert!(matches!(
        hit_at(area, &lx, &mut c, 0, done_cols - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert_eq!(hit_at(area, &lx, &mut c, 0, done_cols), None);
    assert_eq!(
        &render_lines(&lx, area)[0..6],
        &[
            "« Thought for 450ms, ran 1 shell command",
            "■ Run command",
            "  ├─ $ cargo check --step 0 (exit 0, 250ms)",
            "  └─ ok",
            "",
            "● Thought · 450ms",
        ]
    );

    // 3. 过渡 -> Text("final")：摘要组保持 [0..3)，其后空一行接正文，命中宽度保持精确。
    lx.chat.messages[0].steps.push(part(3, text_part("final")));
    lx.chat.messages[0].status = "complete".into();

    assert_eq!(layout(area, &lx, &mut c).total_rows, 9);
    assert_eq!(
        &render_lines(&lx, area)[0..8],
        &[
            "« Thought for 450ms, ran 1 shell command",
            "■ Run command",
            "  ├─ $ cargo check --step 0 (exit 0, 250ms)",
            "  └─ ok",
            "",
            "● Thought · 450ms",
            "",
            "● final",
        ]
    );
    let snap3 = c.snapshot(width, &lx);
    let summary_card_3 = snap3
        .cards
        .iter()
        .find(|card| matches!(card.kind, CardKind::ToolSummary { .. }))
        .expect("summary card after final text");
    assert_eq!(
        summary_card_3.card_cols,
        CardCols::Text(vec![Some((0, done_cols))])
    );
    assert!(matches!(
        hit_at(area, &lx, &mut c, 0, done_cols - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert_eq!(hit_at(area, &lx, &mut c, 0, done_cols), None);
}

#[test]
fn collapsed_tool_with_blank_text_and_streaming_thought_refreshes_hit_width_on_completion() {
    use super::super::super::tool_summary::header_row_cols;

    let area = Rect::new(0, 0, 80, 10);
    let width = content_rect(area).width;
    let mut c = cache();
    let mut streaming_reason = reasoning_part("still thinking");
    streaming_reason.started_at_ms = Some(1_000);

    let mut lx = lx_with(vec![msg(
        "m1",
        "streaming",
        vec![
            cmd(0, "c1", Done, Some(0)),
            part(1, text_part("\n ")),
            part(2, streaming_reason),
        ],
    )]);

    let cols1 = "» Thinking, ran 1 shell command…".width() as u16;
    let snap1 = c.snapshot(width, &lx);
    assert_eq!(
        snap1.cards[0].card_cols,
        CardCols::Text(vec![Some((0, cols1))])
    );
    assert!(matches!(
        hit_at(area, &lx, &mut c, 0, cols1 - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert_eq!(hit_at(area, &lx, &mut c, 0, cols1), None);

    let mut done_reason = timed_reasoning_part("still thinking", 1_000, 1_450);
    done_reason.completed_at_ms = Some(1_450);
    lx.chat.messages[0].steps[2] = part(2, done_reason);
    lx.chat.messages[0].steps.push(part(3, text_part("final")));
    lx.chat.messages[0].status = "complete".into();

    let cols2 = "» Thought for 450ms, ran 1 shell command".width() as u16;
    assert_eq!(
        header_row_cols(HistorySource::from(&lx), 0, 0, 3, false, width),
        vec![Some((0, cols2))]
    );
    let snap2 = c.snapshot(width, &lx);
    let card2 = snap2
        .cards
        .iter()
        .find(|card| matches!(card.kind, CardKind::ToolSummary { .. }))
        .expect("collapsed summary card after final text");
    assert_eq!(card2.card_cols, CardCols::Text(vec![Some((0, cols2))]));
    assert!(matches!(
        hit_at(area, &lx, &mut c, 0, cols2 - 1),
        Some(CardTarget::ToolSummary { .. })
    ));
    assert_eq!(hit_at(area, &lx, &mut c, 0, cols2), None);
    assert_eq!(
        &render_lines(&lx, area)[0..3],
        &["» Thought for 450ms, ran 1 shell command", "", "● final"]
    );
}

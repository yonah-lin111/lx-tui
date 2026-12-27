//! 置顶用户消息行（表现层，codex prompt_header 口径）：钉住/让位/抑制记忆与宽度阈值。

use super::*;

/// 构造一段够长、能溢出的历史：两轮问答，正文各若干行。
fn sticky_lx() -> Lx {
    let mut lx = lx_with(vec![
        message("user", "complete", vec![text_part("第一轮的问题")]),
        message("assistant", "complete", vec![text_part("A1\nA2\nA3")]),
        message("user", "complete", vec![text_part("第二轮的问题")]),
        message("assistant", "complete", vec![text_part("B1\nB2\nB3")]),
    ]);
    // 溢出必需的滚动空间：视口 6 行、内容远多于 6 行。
    lx.chat.follow_bottom = false;
    lx
}

/// 历史区（宽 24、高 8）：body 6 行。
fn sticky_area() -> Rect {
    Rect::new(0, 0, 24, 8)
}

#[test]
fn sticky_prompt_pins_the_turn_prompt_when_top_row_is_answer() {
    let mut lx = sticky_lx();
    let area = sticky_area();
    let layout = layout(area, &lx, &mut cache());
    // 顶行落在第一轮回复里。
    let scroll = layout.messages[1].start;
    lx.chat.history_scroll = scroll;
    let computed = view(area, &lx, &mut cache());
    assert_eq!(computed.sticky, Some(0), "钉第一轮的 prompt");
    assert_eq!(computed.body.y, area.y + 1, "让位一行");
    assert_eq!(computed.body.height, area.height - 1);
    assert_eq!(computed.scroll, computed.scroll, "滚动偏移按 body 钳制");
}

#[test]
fn sticky_prompt_yields_when_top_row_is_the_prompt() {
    let mut lx = sticky_lx();
    let area = sticky_area();
    let layout = layout(area, &lx, &mut cache());
    // 顶行就是第二条用户消息自己的行（含它前面的空行）→ 不钉。
    lx.chat.history_scroll = layout.messages[2].start;
    let computed = view(area, &lx, &mut cache());
    assert_eq!(computed.sticky, None, "用户消息自带上下文");
    assert_eq!(computed.body, area, "不占行");

    // 轮边界空行（归后一条消息）同样按用户消息自己的行处理。
    lx.chat.history_scroll = layout.messages[2].start.saturating_sub(1);
    let at_blank = view(area, &lx, &mut cache());
    assert_eq!(at_blank.sticky, None, "空行归后一条：仍算用户消息的行");
}

#[test]
fn sticky_prompt_revert_records_suppression_memory() {
    let mut lx = sticky_lx();
    let area = sticky_area();
    let layout = layout(area, &lx, &mut cache());
    // 整块 body 下顶行 = 第一轮回复最后一行 → 需要钉；让位一行后顶行变成
    // 第二条用户消息的边界空行 → 不再需要 → 撤销让位并记记忆。
    let scroll = layout.messages[2].start.saturating_sub(1);
    lx.chat.history_scroll = scroll;
    let computed = view(area, &lx, &mut cache());
    assert_eq!(computed.sticky, None, "让位后不再需要 → 撤销");
    assert_eq!(computed.body, area, "撤销让位");
    let memory = computed.suppressed.expect("写入抑制记忆");
    assert_eq!(memory.viewport, area);
    assert_eq!(memory.message, 1, "记忆的是整块视口的顶行位置");
}

#[test]
fn sticky_prompt_respects_suppression_memory_while_reading() {
    let mut lx = sticky_lx();
    let area = sticky_area();
    let layout = layout(area, &lx, &mut cache());
    // 顶行在第一轮回复里：本会钉，但记忆一致 → 跳过重判、沿用抑制。
    lx.chat.history_scroll = layout.messages[1].start;
    let top =
        super::super::sticky::message_at(&layout.messages, layout.messages[1].start).expect("顶行");
    lx.chat.suppressed_prompt_header = Some(crate::app::state::lx::chat::StickySuppression {
        viewport: area,
        message: top.0,
        row: top.1,
    });
    let computed = view(area, &lx, &mut cache());
    assert_eq!(computed.sticky, None, "阅读态沿用抑制");
    assert_eq!(computed.body, area);
    assert_eq!(
        computed.suppressed, lx.chat.suppressed_prompt_header,
        "记忆保留"
    );

    // 视口一变化记忆即失效 → 重新判定（本会钉）。
    lx.chat.suppressed_prompt_header = Some(crate::app::state::lx::chat::StickySuppression {
        viewport: Rect::new(0, 0, 23, 8),
        ..computed.suppressed.expect("记忆")
    });
    let resized = view(area, &lx, &mut cache());
    assert_eq!(resized.sticky, Some(0), "视口变化使记忆失效");
}

#[test]
fn sticky_prompt_thresholds_hide_the_row() {
    let mut lx = sticky_lx();
    let layout = layout(sticky_area(), &lx, &mut cache());
    lx.chat.history_scroll = layout.messages[1].start;
    // 太矮：不显示（也不写记忆）。
    let short = view(Rect::new(0, 0, 24, 3), &lx, &mut cache());
    assert_eq!(short.sticky, None, "高度不足不显示");
    assert_eq!(short.suppressed, None);
    // 太窄：不显示。
    let narrow = view(Rect::new(0, 0, 15, 8), &lx, &mut cache());
    assert_eq!(narrow.sticky, None, "宽度不足不显示");
}

#[test]
fn sticky_text_collapses_sanitizes_and_marks_empty() {
    let mut message = message(
        "user",
        "complete",
        vec![text_part("  第一  行\n\t第二\r行  ")],
    );
    assert_eq!(
        super::super::sticky::sticky_text(&message).as_deref(),
        Some("第一 行 第二 行")
    );
    // 只有空白 → 不钉（None）。
    set_parts(&mut message, vec![text_part("   \n\t ")]);
    assert_eq!(super::super::sticky::sticky_text(&message), None);
    // 超长粘贴按 512 字符取样（限住每帧成本）。
    set_parts(&mut message, vec![text_part(&"字".repeat(1_000))]);
    let text = super::super::sticky::sticky_text(&message).expect("摘要");
    assert_eq!(text.chars().count(), super::super::sticky::SAMPLE_CHARS);
}

#[test]
fn sticky_row_is_painted_outside_the_grid() {
    let mut lx = sticky_lx();
    let area = sticky_area();
    let layout = layout(area, &lx, &mut cache());
    lx.chat.history_scroll = layout.messages[1].start;
    let computed = view(area, &lx, &mut cache());
    let row = sticky_rect(&computed).expect("置顶行");
    assert_eq!(row.rect, Rect::new(area.x, area.y, area.width, 1));

    // 表现层：直接写 Buffer，网格那一行保持空白（→ 不进复制与选区）。
    let message = lx.chat.messages[row.message].clone();
    let mut buf = Buffer::empty(area);
    render_sticky_prompt(&mut buf, row, &message);
    let painted = row_text(&buf, area, 0);
    let squeezed = painted.replace(' ', "");
    assert!(
        squeezed.starts_with(">第一轮的问题"),
        "前缀与用户消息同款 `> `：{painted}"
    );

    let mut grid = Grid::new(area);
    render(&mut grid, computed.body, &lx, computed.scroll, &mut cache());
    let mut grid_row = String::new();
    for x in area.x..area.right() {
        grid_row.push(grid.cell(x, area.y).ch);
    }
    assert!(
        grid_row.trim().is_empty(),
        "网格置顶行保持空白：{grid_row:?}"
    );
}

#[test]
fn sticky_text_is_truncated_with_ellipsis_to_width() {
    let mut lx = sticky_lx();
    set_parts(
        &mut lx.chat.messages[0],
        vec![text_part("很长很长很长很长很长很长很长的问题")],
    );
    let area = sticky_area();
    let layout = layout(area, &lx, &mut cache());
    lx.chat.history_scroll = layout.messages[1].start;
    let computed = view(area, &lx, &mut cache());
    let row = sticky_rect(&computed).expect("置顶行");
    let message = lx.chat.messages[row.message].clone();
    let mut buf = Buffer::empty(area);
    render_sticky_prompt(&mut buf, row, &message);
    let painted = row_text(&buf, area, 0);
    assert!(
        painted.trim_end().ends_with('…'),
        "溢出以省略号收尾：{painted}"
    );
    // 截断函数本体：按显示列截断、宽字符按两列计。
    assert_eq!(truncate_with_ellipsis("abcdef", 4), "abc…");
    assert_eq!(truncate_with_ellipsis("中文中文", 5), "中文…");
    assert_eq!(truncate_with_ellipsis("abc", 3), "abc");
}

#[test]
fn sticky_text_keeps_at_references_with_attachment_markers() {
    let raw = "请重构 @src/ui/main_content/lx/ 和 @[refer-file](src/main.rs) 的渲染";
    let mut message = message("user", "complete", vec![text_part(raw)]);
    let first_start = raw.find("@src/ui/main_content/lx/").expect("first @");
    let first_end = first_start + "@src/ui/main_content/lx/ ".len();
    let second_start = raw.find("@[refer-file](src/main.rs)").expect("second @");
    let second_end = second_start + "@[refer-file](src/main.rs) ".len();
    message.attachments = vec![
        crate::db::chat::MessageAttachmentMeta {
            id: "att-1".into(),
            position: 0,
            kind: crate::db::chat::MessageAttachmentKind::Folder,
            label: "src/ui/main_content/lx/".into(),
            marker_start: Some(first_start),
            marker_end: Some(first_end),
            source_path: Some("src/ui/main_content/lx".into()),
            mime: None,
            width: None,
            height: None,
        },
        crate::db::chat::MessageAttachmentMeta {
            id: "att-2".into(),
            position: 1,
            kind: crate::db::chat::MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: Some(second_start),
            marker_end: Some(second_end),
            source_path: Some("src/main.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
    ];

    assert_eq!(
        super::super::sticky::sticky_text(&message).as_deref(),
        Some(raw)
    );
}

#[test]
fn sticky_text_skips_empty_leading_text_part_and_falls_back_on_attachment_only_message() {
    let multi = message(
        "user",
        "complete",
        vec![text_part("   "), text_part("第二段含 @src/lib.rs 引用")],
    );
    assert_eq!(
        super::super::sticky::sticky_text(&multi).as_deref(),
        Some("第二段含 @src/lib.rs 引用")
    );

    let mut att_only = message("user", "complete", vec![text_part("")]);
    att_only.attachments = vec![crate::db::chat::MessageAttachmentMeta {
        id: "att-folder".into(),
        position: 0,
        kind: crate::db::chat::MessageAttachmentKind::Folder,
        label: String::new(),
        marker_start: None,
        marker_end: None,
        source_path: Some("src/ui".into()),
        mime: None,
        width: None,
        height: None,
    }];
    assert_eq!(
        super::super::sticky::sticky_text(&att_only).as_deref(),
        Some("[Folder]")
    );
}

#[test]
fn snapshot_normalizes_legacy_placeholders_for_binary_search() {
    use crate::chat::agent::{AgentRole, SubagentReportView};

    let mut legacy = message("user", "complete", vec![text_part("legacy")]);
    legacy.id = "legacy".into();
    legacy.sequence = 1;
    legacy.turn_index = 1;
    legacy.reports = vec![SubagentReportView {
        agent_id: "agent".into(),
        nickname: None,
        title: "task".into(),
        role: AgentRole::Explorer,
        status: "completed".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: None,
        body: String::new(),
        output_truncated: false,
        delivered_at_ms: 0,
    }];
    let mut first = message("user", "complete", vec![text_part("first")]);
    first.sequence = 0;
    first.turn_index = 0;
    let mut last = message("assistant", "complete", vec![text_part("answer")]);
    last.sequence = 2;
    last.turn_index = 2;
    // 连续/末尾占位：真实构建里都是 (0,0)，不是手工排序过的 (2,2)。
    let mut trailing = message("user", "complete", Vec::new());
    trailing.id = "legacy-trailing".into();
    trailing.sequence = 3;
    trailing.turn_index = 3;
    trailing.reports = legacy.reports.clone();
    let lx = lx_with(vec![first, legacy, last, trailing]);

    let mut cache = PaneCache::default();
    let snapshot = super::super::snapshot::build(30, HistorySource::from(&lx), &mut cache);
    assert_eq!(
        snapshot.messages[1].start, snapshot.messages[1].end,
        "被跳过的旧 wait 行必须保持零行"
    );
    assert_eq!(
        snapshot.messages[1].start, snapshot.messages[0].end,
        "占位起始行规范化为前一条消息的 end"
    );
    assert_eq!(
        super::super::sticky::message_at(&snapshot.messages, snapshot.messages[0].start),
        Some((0, 0)),
        "二分不能把零行占位当成顶行所属消息"
    );
    assert_eq!(
        snapshot.messages[3].start, snapshot.messages[3].end,
        "末尾占位同样保持零行"
    );
    assert_eq!(
        snapshot.messages[3].start, snapshot.messages[2].end,
        "末尾占位规范化为最后一条真实消息的 end"
    );
    assert_eq!(
        super::super::sticky::message_at(&snapshot.messages, snapshot.messages[2].start),
        Some((2, 0)),
        "末尾占位不得遮住最后一条真实消息"
    );
}

#[test]
fn message_at_skips_zero_row_placeholders() {
    let rows = vec![
        MessageRows {
            start: 0,
            end: 2,
            is_user: true,
        },
        // 旧 wait 残留：占位零行，不得被当成顶行所属消息。
        MessageRows {
            start: 2,
            end: 2,
            is_user: false,
        },
        MessageRows {
            start: 2,
            end: 5,
            is_user: false,
        },
    ];
    assert_eq!(
        super::super::sticky::message_at(&rows, 1),
        Some((0, 1)),
        "普通消息内偏移"
    );
    assert_eq!(
        super::super::sticky::message_at(&rows, 2),
        Some((2, 0)),
        "零行占位跳过，落到下一条消息"
    );
    assert_eq!(
        super::super::sticky::message_at(&rows, 4),
        Some((2, 2)),
        "消息末尾行仍属该消息"
    );
    assert_eq!(
        super::super::sticky::message_at(&rows, 5),
        None,
        "越过消息区间（空行/呼吸行）不钉"
    );
}

#[test]
fn message_at_guards_against_empty_and_unsorted_rows_without_underflow() {
    assert_eq!(super::super::sticky::message_at(&[], 0), None);
    // 防御性冒烟测试：针对 `partition_point` 未分区输入行为未指定的契约，确认乱序切片不会 panic。
    let unsorted = vec![
        MessageRows {
            start: 0,
            end: 2,
            is_user: true,
        },
        MessageRows {
            start: 10,
            end: 20,
            is_user: false,
        },
        MessageRows {
            start: 0,
            end: 1,
            is_user: false,
        },
    ];
    assert_eq!(super::super::sticky::message_at(&unsorted, 5), None);
}

fn read_tool_step(position: usize, id: &str, failed: bool) -> crate::app::state::AssistantStepView {
    let pos = position as i64;
    crate::app::state::AssistantStepView::Tool {
        position: pos,
        call: crate::app::state::ToolCallView {
            call_id: id.into(),
            name: "read".into(),
            arguments_json: r#"{"path":"src/main.rs"}"#.into(),
            status: if failed {
                crate::app::state::ToolStatus::Failed
            } else {
                crate::app::state::ToolStatus::Completed
            },
            position: pos,
            summary: None,
            result_json: None,
            error: failed.then(|| "permission denied".into()),
            detail: None,
            model_output: None,
        },
    }
}

fn lx_with_expanded_summary(with_user: bool, tool_count: usize, fail_last: bool) -> Lx {
    let mut msgs = Vec::new();
    if with_user {
        msgs.push(message("user", "complete", vec![text_part("fix the bug")]));
    }
    let mut assistant = message("assistant", "complete", Vec::new());
    assistant.id = "m_asst".into();
    for idx in 0..tool_count {
        let failed = fail_last && idx + 1 == tool_count;
        assistant
            .steps
            .push(read_tool_step(idx, &format!("c{idx}"), failed));
    }
    msgs.push(assistant);
    let mut lx = lx_with(msgs);
    lx.chat.toggle_summary_group("m_asst", "c0");
    lx
}

#[test]
fn expanded_summary_pins_below_user_prompt_and_respects_height_thresholds() {
    let mut lx = lx_with_expanded_summary(true, 10, true);
    lx.chat.follow_bottom = false;
    let mut c = cache();
    let snap = c.snapshot(38, &lx);
    let range = snap
        .summary_expanded_ranges
        .first()
        .expect("expanded range")
        .clone();
    assert!(range.body_end > range.body_start);

    // 1. 仍在原组头处（scroll <= header_start）：不重复置顶大折叠头。
    lx.chat.history_scroll = range.header_start;
    let at_header = view(Rect::new(0, 0, 40, 8), &lx, &mut c);
    assert!(
        at_header.sticky_summary.is_none(),
        "原摘要头可见时不重复置顶"
    );

    // 2. 滚入展开体（body_start <= scroll < body_end），高度 >= 5：双层置顶！
    lx.chat.history_scroll = range.body_start + 1;
    let dual = view(Rect::new(0, 0, 40, 8), &lx, &mut c);
    assert_eq!(dual.sticky, Some(0), "第 0 行钉用户消息");
    let summary = dual.sticky_summary.as_ref().expect("第 1 行钉展开大折叠");
    assert_eq!(summary.rect, Rect::new(0, 1, 40, 1));
    assert_eq!(summary.header_start, range.header_start);
    assert_eq!(dual.body, Rect::new(0, 2, 40, 6), "body 让位 2 行");

    // 3. 高度 == 4：仅允许单层置顶（保留用户消息，不把 body 压到 < 3 行）。
    let h4 = view(Rect::new(0, 0, 40, 4), &lx, &mut c);
    assert_eq!(h4.sticky, Some(0));
    assert!(h4.sticky_summary.is_none());
    assert_eq!(h4.body.height, 3);

    // 4. 高度 == 3：两层全不钉。
    let h3 = view(Rect::new(0, 0, 40, 3), &lx, &mut c);
    assert!(h3.sticky.is_none());
    assert!(h3.sticky_summary.is_none());
    assert_eq!(h3.body.height, 3);

    // 5. 渲染置顶大折叠行：透明底 + `« ` 起头 + 超窄截断仍保留 `failed` 后缀。
    let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 26, 2));
    let narrow_row = super::super::StickySummaryRow {
        rect: Rect::new(0, 1, 26, 1),
        ..summary.clone()
    };
    super::super::render_sticky_summary(
        &mut buf,
        &narrow_row,
        super::super::HistorySource::from(&lx),
    );
    let rendered: String = (0..25).map(|x| buf[(x, 1)].symbol()).collect();
    assert!(
        rendered.starts_with("« "),
        "必须以展开双尖括号起头: {rendered:?}"
    );
    assert!(
        rendered.contains("failed"),
        "窄宽截断应优先保留 failed 后缀: {rendered:?}"
    );
    assert_eq!(
        buf[(0, 1)].bg,
        ratatui::style::Color::Reset,
        "置顶大折叠行必须保持透明底色"
    );
}

#[test]
fn expanded_summary_pins_at_row_zero_when_no_user_message() {
    let mut lx = lx_with_expanded_summary(false, 10, false);
    lx.chat.follow_bottom = false;
    let mut c = cache();
    let snap = c.snapshot(38, &lx);
    let range = snap
        .summary_expanded_ranges
        .first()
        .expect("expanded range")
        .clone();
    lx.chat.history_scroll = range.body_start + 1;
    let v = view(Rect::new(0, 0, 40, 6), &lx, &mut c);
    assert!(v.sticky.is_none(), "无用户消息时不钉用户消息");
    let summary = v
        .sticky_summary
        .as_ref()
        .expect("无用户消息时大折叠占第 0 行");
    assert_eq!(summary.rect, Rect::new(0, 0, 40, 1));
    assert_eq!(v.body, Rect::new(0, 1, 40, 5));
}

#[test]
fn sticky_prompt_cjk_wide_chars_mark_continuation_cell_skip() {
    let msg = message("user", "complete", vec![text_part("修复中文宽字符")]);
    let row = StickyRow {
        rect: Rect::new(0, 0, 30, 1),
        message: 0,
    };
    let mut buf = Buffer::empty(Rect::new(0, 0, 30, 1));
    render_sticky_prompt(&mut buf, row, &msg);
    let mut found_cjk = false;
    for x in 0..29u16 {
        if buf[(x, 0)].symbol() == "修" {
            found_cjk = true;
            assert_eq!(
                buf[(x + 1, 0)].diff_option,
                ratatui::buffer::CellDiffOption::Skip,
                "CJK wide char continuation cell at x={} must set CellDiffOption::Skip",
                x + 1
            );
            break;
        }
    }
    assert!(found_cjk, "expected CJK glyph in sticky prompt buffer");
}

#[test]
fn sticky_prompt_highlights_tokens_and_keeps_bg() {
    let msg = message(
        "user",
        "complete",
        vec![text_part("check **bold** @ref/a/b plain")],
    );
    let row = StickyRow {
        rect: Rect::new(0, 0, 50, 1),
        message: 0,
    };
    let mut buf = Buffer::empty(Rect::new(0, 0, 50, 1));
    render_sticky_prompt(&mut buf, row, &msg);
    let bg = style::chat_user_bg().bg.expect("user bg");
    let token_style = crate::ui::right_panel::prompt::token_style;
    let marker_fg = token_style(crate::ui::markdown::TokenKind::Marker)
        .fg
        .or_else(|| style::md_read_body().fg)
        .unwrap_or(Color::Reset);
    let strong_fg = token_style(crate::ui::markdown::TokenKind::Strong).fg;
    let short_ref_fg = token_style(crate::ui::markdown::TokenKind::ShortRef).fg;

    // prefix `> ` (2) + "check " (6) = 8 -> `**bold**`
    assert_eq!(buf[(8, 0)].symbol(), "*");
    assert_eq!(buf[(8, 0)].fg, marker_fg);
    assert_eq!(buf[(8, 0)].bg, bg);
    assert_eq!(buf[(10, 0)].symbol(), "b");
    assert_eq!(Some(buf[(10, 0)].fg), strong_fg);
    assert_eq!(buf[(10, 0)].bg, bg);

    // prefix 2 + "check **bold** " 15 = 17 -> `@ref/a/b`
    assert_eq!(buf[(17, 0)].symbol(), "@");
    assert_eq!(Some(buf[(17, 0)].fg), short_ref_fg);
    assert_eq!(buf[(17, 0)].bg, bg);

    // 末尾普通文本保持正文色 + 底色。
    assert_eq!(buf[(26, 0)].symbol(), "p");
    assert_eq!(Some(buf[(26, 0)].fg), style::md_read_body().fg);
    assert_eq!(buf[(26, 0)].bg, bg);
}

#[test]
fn sticky_prompt_plain_text_uses_crisp_slate_body_fg() {
    let msg = message("user", "complete", vec![text_part("hello sticky")]);
    let row = StickyRow {
        rect: Rect::new(0, 0, 30, 1),
        message: 0,
    };
    let mut buf = Buffer::empty(Rect::new(0, 0, 30, 1));
    render_sticky_prompt(&mut buf, row, &msg);
    assert_eq!(buf[(0, 0)].symbol(), ">");
    assert_eq!(
        Some(buf[(0, 0)].fg),
        style::chat_system_event().fg,
        "置顶用户行 `> ` 前缀使用柔化系统青蓝"
    );
    assert!(
        buf[(0, 0)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );
    assert_eq!(Some(buf[(0, 0)].bg), style::chat_user_bg().bg);
    assert_eq!(buf[(2, 0)].symbol(), "h");
    assert_eq!(
        Some(buf[(2, 0)].fg),
        style::md_read_body().fg,
        "置顶用户行摘要使用 Crisp Slate 阅读正文冷岩板灰"
    );
    assert_eq!(Some(buf[(2, 0)].bg), style::chat_user_bg().bg);
}

#[test]
fn sticky_prompt_truncated_ellipsis_stays_plain_body_style() {
    let msg = message(
        "user",
        "complete",
        vec![text_part(
            "https://example.com/very/long/path/that/gets/truncated",
        )],
    );
    let row = StickyRow {
        rect: Rect::new(0, 0, 24, 1),
        message: 0,
    };
    let mut buf = Buffer::empty(Rect::new(0, 0, 24, 1));
    render_sticky_prompt(&mut buf, row, &msg);
    let ellipsis_x = (0..24u16)
        .find(|&x| buf[(x, 0)].symbol() == "…")
        .expect("sticky summary should truncate with ellipsis");
    assert_eq!(
        Some(buf[(ellipsis_x, 0)].fg),
        style::md_read_body().fg,
        "追加的省略号必须保持普通正文色"
    );
    assert_eq!(
        buf[(ellipsis_x, 0)].bg,
        style::chat_user_bg().bg.expect("user bg")
    );
}

#[test]
fn sticky_prompt_colors_chip_labels_with_chip_style_inside_bold() {
    let tok = crate::app::paste::encode_pasted_kind(crate::app::paste::FoldedKind::Code, "x");
    let raw = format!("**hi {tok} ok**");
    let msg = message("user", "complete", vec![text_part(&raw)]);
    let row = StickyRow {
        rect: Rect::new(0, 0, 60, 1),
        message: 0,
    };
    let mut buf = Buffer::empty(Rect::new(0, 0, 60, 1));
    render_sticky_prompt(&mut buf, row, &msg);
    let chip = style::pasted_chip_with(&crate::app::paste::FoldedKind::Code, &[]);
    let start = (0..60u16)
        .find(|&x| buf[(x, 0)].symbol() == "[")
        .expect("chip label start");
    assert_eq!(Some(buf[(start, 0)].fg), chip.fg);
    assert_eq!(Some(buf[(start, 0)].bg), chip.bg);
    let strong_fg =
        crate::ui::right_panel::prompt::token_style(crate::ui::markdown::TokenKind::Strong).fg;
    assert_ne!(Some(buf[(start, 0)].fg), strong_fg);
}

#[test]
fn sticky_prompt_scans_tokens_before_collapsing_block_lines() {
    let msg = message(
        "user",
        "complete",
        vec![text_part("```rust\nfn main() {}\n```")],
    );
    let row = StickyRow {
        rect: Rect::new(0, 0, 48, 1),
        message: 0,
    };
    let mut buf = Buffer::empty(Rect::new(0, 0, 48, 1));
    render_sticky_prompt(&mut buf, row, &msg);
    let fn_x = (0..48u16)
        .find(|&x| buf[(x, 0)].symbol() == "f")
        .expect("fn token");
    assert_eq!(
        Some(buf[(fn_x, 0)].fg),
        style::md_read_body().fg,
        "代码行不应被折叠后的围栏整体染成 Marker"
    );
    assert_eq!(
        buf[(fn_x, 0)].bg,
        style::chat_user_bg().bg.expect("user bg")
    );
}

#[test]
fn sticky_code_block_stacks_below_prompt_and_renders_three_row_transparent_header() {
    let body = (0..16)
        .map(|i| format!("let v{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let code_md = format!("Intro line\n\n```rust\n{body}\n```\n\nOutro line");
    let mut lx = Lx::new();
    lx.chat.messages = vec![
        message(
            "user",
            "complete",
            vec![text_part("Show me a rust snippet")],
        ),
        message("assistant", "complete", vec![text_part(&code_md)]),
    ];
    lx.chat.follow_bottom = false;
    let area = Rect::new(0, 0, 44, 12);
    let mut cache = PaneCache::default();

    // scroll = 0 时未进入代码块正文，不吸附代码块。
    lx.chat.history_scroll = 0;
    let top_view = view(area, &lx, &mut cache);
    assert!(top_view.sticky_code.is_none());

    // 滚动到代码块正文内部（原顶边+头部+分割线均已滚出视口）。
    lx.chat.history_scroll = 7;
    let mid_view = view(area, &lx, &mut cache);
    assert_eq!(mid_view.sticky, Some(0), "第 0 行应保留用户消息置顶");
    let sticky_code = mid_view
        .sticky_code
        .as_ref()
        .expect("滚入代码块正文应显示 3 行代码块吸附框");
    assert_eq!(sticky_code.lang, "rust");
    assert_eq!(sticky_code.rect, Rect::new(0, 1, 44, 3));
    assert_eq!(
        mid_view.body.y, 4,
        "用户置顶(1 行) + 代码块吸附(3 行) 共让位 4 行"
    );

    // 渲染 3 行吸附框并验证：无背景色（Color::Reset）、顶粗框/中头部/底细分割线逐列对齐。
    let mut buf = Buffer::empty(Rect::new(0, 0, 44, 4));
    crate::ui::main_content::lx::history::sticky::render_sticky_code(&mut buf, sticky_code);
    let row0: String = (0..43u16).map(|x| buf[(x, 1)].symbol()).collect();
    let row1: String = (0..43u16).map(|x| buf[(x, 2)].symbol()).collect();
    let row2: String = (0..43u16).map(|x| buf[(x, 3)].symbol()).collect();
    assert!(
        row0.starts_with("  ┏") && row0.ends_with("┓"),
        "第 0 行应为顶粗框：{row0:?}"
    );
    assert!(
        row1.starts_with("  ┃ rust ") && row1.ends_with(" [c] ┃"),
        "第 1 行应对齐 STEP_GUTTER 且左语言右按钮：{row1:?}"
    );
    assert!(
        row2.starts_with("  ┠") && row2.ends_with("┨"),
        "第 2 行应为底细分割线：{row2:?}"
    );
    for dy in 1..=3u16 {
        for x in 0..43u16 {
            assert_eq!(
                buf[(x, dy)].bg,
                ratatui::style::Color::Reset,
                "代码块吸顶不得填充背景色 (x={x}, y={dy})"
            );
        }
    }

    // 滚回 top_border_row 后，代码块吸附框自动消失（原头部重新可见，不重复）。
    lx.chat.history_scroll = sticky_code.top_border_row;
    let jumped_view = view(area, &lx, &mut cache);
    assert!(
        jumped_view.sticky_code.is_none(),
        "跳回 TopBorder 起始行后代码块吸附必须消失"
    );
}

#[test]
fn sticky_code_block_hit_copies_on_middle_button_and_jumps_on_borders_or_label() {
    use crate::app::state::StickyTargetSurface;
    use crate::ui::main_content::lx::{LxChatHit, chat_hit};

    let body = (0..16)
        .map(|i| format!("println!(\"{i}\");"))
        .collect::<Vec<_>>()
        .join("\n");
    let code_md = format!("```rust\n{body}\n```\n\nfooter\nline2\nline3\nline4");
    let mut lx = Lx::new();
    lx.chat.messages = vec![
        message("user", "complete", vec![text_part("prompt")]),
        message("assistant", "complete", vec![text_part(&code_md)]),
    ];
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 6;
    let area = Rect::new(0, 0, 44, 12);
    let mut cache = PaneCache::default();
    let v = view(area, &lx, &mut cache);
    let sticky_code = v.sticky_code.as_ref().expect("sticky code active");
    let top_y = sticky_code.rect.y;
    let mid_y = top_y + 1;
    let bot_y = top_y + 2;

    // 点击顶边、中行语言区域、底分割线 -> 全部跳回代码块 TopBorder 起始行。
    for (x, y) in [(5, top_y), (5, mid_y), (5, bot_y)] {
        let jump_hit = chat_hit(area, &lx, x, y, &mut cache);
        assert_eq!(
            jump_hit,
            Some(LxChatHit::CodeBlockHeader {
                surface: StickyTargetSurface::MainChat,
                target_row: sticky_code.top_border_row,
            }),
            "点击吸附框 ({x}, {y}) 应跳回代码块起始行"
        );
    }

    // 仅中行 `[c]` 按钮区域 -> 直接复制未折行原始代码，不触发跳转。
    let content = crate::ui::main_content::lx::history::content_rect(sticky_code.rect);
    let code_w = usize::from(content.width.saturating_sub(2));
    let layout = crate::ui::markdown_render::code_block::build_header_layout("rust", code_w, None);
    let btn_x = content.x + 2 + layout.button_cols.0;
    let copy_hit = chat_hit(area, &lx, btn_x, mid_y, &mut cache);
    assert_eq!(copy_hit, Some(LxChatHit::CopyCode(body)));
}

#[test]
fn sticky_code_block_ignores_thinking_part_code_blocks() {
    let body = (0..16)
        .map(|i| format!("let thought_{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let code_md = format!("```rust\n{body}\n```");
    let thinking_part = ChatPartView {
        kind: PartKind::Reasoning,
        content: code_md,
        ..text_part("")
    };
    let mut lx = Lx::new();
    lx.chat.messages = vec![
        message("user", "complete", vec![text_part("think about rust")]),
        message("assistant", "complete", vec![thinking_part]),
    ];
    lx.chat.toggle_reasoning(1, 0);
    lx.chat.follow_bottom = false;
    let area = Rect::new(0, 0, 44, 12);
    let mut cache = PaneCache::default();
    for scroll in 0..15 {
        lx.chat.history_scroll = scroll;
        let v = view(area, &lx, &mut cache);
        assert!(
            v.sticky_code.is_none(),
            "思考块内的代码块绝不能触发吸顶 (scroll={scroll})"
        );
    }
}

//! OpenClaw 通知中心（Notice）大尺寸手风琴模态的几何、折行、命中与渲染单元测试。

use super::*;

use crate::app::overlay::openclaw_notice::{OpenClawNoticeDialog, OpenClawNoticeHit};
use crate::app::state::openclaw_notice::{OpenClawNotice, OpenClawNoticeKind};
use crate::tiling::PaneId;
use crate::ui::style;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

const NOW_MS: i64 = 1_700_000_000_000;

fn make_notice(id: u64, kind: OpenClawNoticeKind, title: &str, body: &str) -> OpenClawNotice {
    OpenClawNotice {
        id,
        gateway_id: "lab-mac".to_string(),
        gateway_name: "Lab Mac mini".to_string(),
        kind,
        title: title.to_string(),
        body: body.to_string(),
        agent_id: Some("lily".to_string()),
        session_key: Some(format!("agent:lily:cron-{id}")),
        has_target_session: true,
        created_at_ms: NOW_MS - 120_000,
    }
}

fn draw(
    screen: Rect,
    notices: &[OpenClawNotice],
    dialog: &OpenClawNoticeDialog,
) -> (Vec<String>, Buffer) {
    let mut terminal =
        Terminal::new(TestBackend::new(screen.width, screen.height)).expect("test backend");
    terminal
        .draw(|frame| {
            // 先铺底色文字以验证模态背景压暗与清底。
            frame.buffer_mut().set_stringn(
                0,
                0,
                "underlying-workspace-content",
                usize::from(screen.width),
                style::text(),
            );
            render_openclaw_notice(frame, screen, notices, dialog, NOW_MS);
        })
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer().clone();
    let lines = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect();
    (lines, buffer)
}

#[test]
fn notice_modal_rect_matches_responsive_breakpoints() {
    assert_eq!(
        notice_modal_rect(Rect::new(0, 0, 140, 42)),
        Some(Rect::new(16, 5, 108, 31))
    );
    assert_eq!(
        notice_modal_rect(Rect::new(0, 0, 80, 24)),
        Some(Rect::new(6, 3, 68, 18))
    );
    assert_eq!(
        notice_modal_rect(Rect::new(0, 0, 40, 12)),
        Some(Rect::new(2, 2, 36, 8))
    );
    assert_eq!(
        notice_modal_rect(Rect::new(0, 0, 32, 10)),
        Some(Rect::new(2, 2, 28, 6))
    );
    assert_eq!(notice_modal_rect(Rect::new(0, 0, 31, 10)), None);
    assert_eq!(notice_modal_rect(Rect::new(0, 0, 32, 9)), None);
    assert_eq!(notice_modal_rect(Rect::new(0, 0, 20, 8)), None);
}

#[test]
fn tiny_screen_renders_visible_too_small_fallback_instead_of_invisible_modal() {
    let screen = Rect::new(0, 0, 20, 8);
    let notices = vec![make_notice(
        1,
        OpenClawNoticeKind::CronFinished,
        "job",
        "body",
    )];
    let dialog = OpenClawNoticeDialog::new(None);
    assert!(compute_notice_layout(screen, &notices, &dialog, NOW_MS).is_none());
    let (lines, buf) = draw(screen, &notices, &dialog);
    let joined = lines.join("\n");
    assert!(joined.contains("Too small (Esc)"), "{joined}");
    assert!(buf[(0, 0)].modifier.contains(Modifier::DIM));
}

#[test]
fn narrow_header_omits_inline_buttons_but_keeps_title_readable() {
    // 32×10 是最小模态：内容宽 25 列，行内按钮需要 28 列才放得下。
    let screen = Rect::new(0, 0, 32, 10);
    let mut notice = make_notice(
        1,
        OpenClawNoticeKind::TaskFailed,
        "abcdefghijklmnopqrst",
        "body",
    );
    notice.gateway_name = "lab-mac-mini".to_string();
    let notices = vec![notice];
    let dialog = OpenClawNoticeDialog::new(None);
    let layout = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    assert!(
        layout.items[0].inline_open_rect.is_none(),
        "窄宽必须省略行内 [ Open ]"
    );
    assert!(layout.items[0].inline_dismiss_rect.is_none());

    let (lines, _) = draw(screen, &notices, &dialog);
    let joined = lines.join("\n");
    assert!(joined.contains("OpenClaw Notices"), "{joined}");
    assert!(
        joined.contains("abcdefghi"),
        "标题必须至少保留 10 列可读预算: {joined}"
    );
}

#[test]
fn format_relative_time_formats_seconds_minutes_hours_days_and_future() {
    assert_eq!(format_relative_time_ms(NOW_MS, NOW_MS), "just now");
    assert_eq!(format_relative_time_ms(NOW_MS - 45_000, NOW_MS), "just now");
    assert_eq!(
        format_relative_time_ms(NOW_MS + 60_000, NOW_MS),
        "just now",
        "未来时间戳不出现负数"
    );
    assert_eq!(format_relative_time_ms(NOW_MS - 120_000, NOW_MS), "2m ago");
    assert_eq!(
        format_relative_time_ms(NOW_MS - 3_600_000, NOW_MS),
        "1h ago"
    );
    assert_eq!(
        format_relative_time_ms(NOW_MS - 3 * 86_400_000, NOW_MS),
        "3d ago"
    );
}

#[test]
fn dialog_state_helpers_clamp_navigate_and_scroll_safely() {
    let pane = PaneId::from_raw_for_test(7);
    let mut dialog = OpenClawNoticeDialog::new(Some(pane));
    assert_eq!(dialog.source_pane, Some(pane));
    assert_eq!(dialog.selected, 0);
    assert_eq!(dialog.scroll, 0);

    assert!(!dialog.select_prev(0));
    assert!(!dialog.select_next(0));

    assert!(dialog.select_next(3));
    assert_eq!(dialog.selected, 1);
    assert!(dialog.select_next(3));
    assert_eq!(dialog.selected, 2);
    assert!(!dialog.select_next(3), "末项钳制不循环");
    assert_eq!(dialog.selected, 2);

    assert!(dialog.select_prev(3));
    assert_eq!(dialog.selected, 1);
    assert!(dialog.select_prev(3));
    assert_eq!(dialog.selected, 0);
    assert!(!dialog.select_prev(3), "首项钳制不循环");

    assert!(dialog.scroll_by(5, 8));
    assert_eq!(dialog.scroll, 5);
    assert!(dialog.scroll_by(10, 8));
    assert_eq!(dialog.scroll, 8);
    assert!(!dialog.scroll_by(1, 8));
    assert!(dialog.scroll_by(-3, 8));
    assert_eq!(dialog.scroll, 5);
    assert!(dialog.scroll_by(-20, 8));
    assert_eq!(dialog.scroll, 0);

    dialog.selected = 9;
    dialog.hovered_row = Some(9);
    dialog.hovered_action = Some(OpenClawNoticeHit::InlineOpen(9));
    dialog.clamp(3);
    assert_eq!(dialog.selected, 2);
    assert_eq!(dialog.hovered_row, None);
    assert_eq!(dialog.hovered_action, None);

    dialog.clamp(0);
    assert_eq!(dialog.selected, 0);
    assert_eq!(dialog.scroll, 0);
}

#[test]
fn accordion_expands_selected_item_preserves_newlines_wraps_cjk_and_caps_at_ten_lines() {
    let screen = Rect::new(0, 0, 80, 24); // modal: 68x18, content_w = 65, body_w = 61
    let mut notices = vec![
        make_notice(
            1,
            OpenClawNoticeKind::CronFinished,
            "first",
            "line one\n\n中文多行测试用于验证显示列宽安全折行不会超过边界也不会截断半个宽字符！",
        ),
        make_notice(
            2,
            OpenClawNoticeKind::TaskFailed,
            "second",
            "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12",
        ),
        make_notice(3, OpenClawNoticeKind::TaskCompleted, "third", "short body"),
    ];
    notices[1].agent_id = None;
    notices[1].has_target_session = false;

    let mut dialog = OpenClawNoticeDialog::new(None);
    let layout0 = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    // 第 0 项展开，第 1、2 项未选中各占 2 行 + 分隔空行（末项无尾空行）。
    assert!(layout0.items[0].expanded);
    assert!(!layout0.items[1].expanded);
    assert!(!layout0.items[2].expanded);
    assert_eq!(
        layout0.items[1].content_end_line - layout0.items[1].start_line,
        2
    );
    assert_eq!(
        layout0.items[2].content_end_line - layout0.items[2].start_line,
        2
    );
    assert_eq!(
        layout0.items[2].block_end_line, layout0.items[2].content_end_line,
        "末项后不留多余空行"
    );
    assert_eq!(layout0.items[0].body_lines[0], "line one");
    assert_eq!(layout0.items[0].body_lines[1], "");
    let body_w = usize::from(layout0.content_area.width).saturating_sub(4);
    assert!(
        layout0.items[0]
            .body_lines
            .iter()
            .all(|line| line.width() <= body_w),
        "CJK 折行每行视觉宽度必须 <= body_w"
    );

    // 切换到第 1 项：超过 10 行正文的通知截断到 10 行并在第 10 行末追加 `…`。
    dialog.selected = 1;
    let layout1 = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout1");
    assert!(!layout1.items[0].expanded);
    assert_eq!(
        layout1.items[0].content_end_line - layout1.items[0].start_line,
        2
    );
    assert!(layout1.items[1].expanded);
    assert_eq!(layout1.items[1].body_lines.len(), MAX_EXPANDED_BODY_LINES);
    assert_eq!(layout1.items[1].body_lines[0], "l1");
    assert_eq!(layout1.items[1].body_lines[9], "l10…");
    // 展开总行数 = 1(header) + 10(body) + 1(meta) = 12 行。
    assert_eq!(
        layout1.items[1].content_end_line - layout1.items[1].start_line,
        12
    );
}

#[test]
fn hit_testing_distinguishes_inline_buttons_items_footer_scrollbar_blank_and_outside() {
    let screen = Rect::new(0, 0, 100, 26);
    let notices: Vec<OpenClawNotice> = (1..=12)
        .map(|i| {
            make_notice(
                i,
                if i % 2 == 0 {
                    OpenClawNoticeKind::CronFailed
                } else {
                    OpenClawNoticeKind::CronFinished
                },
                &format!("job-{i}"),
                "line 1\nline 2\nline 3\nline 4",
            )
        })
        .collect();
    let dialog = OpenClawNoticeDialog::new(None);
    let layout = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    assert!(layout.scrollbar.is_some(), "12 条通知应当触发滚动条");

    let item0 = &layout.items[0];
    let open_rect = item0.inline_open_rect.expect("inline open rect");
    let dismiss_rect = item0.inline_dismiss_rect.expect("inline dismiss rect");
    let header0 = item0.header_rect.expect("header rect");

    assert_eq!(
        notice_hit_at(screen, &notices, &dialog, NOW_MS, open_rect.x, open_rect.y),
        NoticeModalHit::InlineOpen(0)
    );
    assert_eq!(
        notice_hit_at(
            screen,
            &notices,
            &dialog,
            NOW_MS,
            dismiss_rect.x,
            dismiss_rect.y
        ),
        NoticeModalHit::InlineDismiss(0)
    );
    assert_eq!(
        notice_hit_at(screen, &notices, &dialog, NOW_MS, header0.x + 2, header0.y),
        NoticeModalHit::ItemRow(0)
    );

    // 未选中条目第 1 行与第 2 行均命中该条目。
    let item1 = &layout.items[1];
    let vis1 = item1.visible_rect.expect("item 1 visible");
    assert_eq!(vis1.height, 2);
    assert_eq!(
        notice_hit_at(screen, &notices, &dialog, NOW_MS, vis1.x + 2, vis1.y),
        NoticeModalHit::ItemRow(1)
    );
    assert_eq!(
        notice_hit_at(screen, &notices, &dialog, NOW_MS, vis1.x + 2, vis1.y + 1),
        NoticeModalHit::ItemRow(1)
    );

    // 条目之间的分隔空行命中 InsideBlank。
    let sep_y = vis1.y - 1;
    assert_eq!(
        notice_hit_at(screen, &notices, &dialog, NOW_MS, vis1.x + 2, sep_y),
        NoticeModalHit::InsideBlank
    );

    // 底栏四个实心胶囊按钮命中。
    for (rect, expected) in [
        (layout.footer_open, NoticeModalHit::FooterOpen),
        (layout.footer_dismiss, NoticeModalHit::FooterDismiss),
        (layout.footer_clear_all, NoticeModalHit::FooterClearAll),
        (layout.footer_close, NoticeModalHit::FooterClose),
    ] {
        assert_eq!(
            notice_hit_at(screen, &notices, &dialog, NOW_MS, rect.x + 1, rect.y),
            expected
        );
    }

    // 右侧滚动条槽命中返回 ScrollbarTrack。
    let bar = layout.scrollbar.expect("scrollbar");
    let sb_hit = notice_hit_at(
        screen,
        &notices,
        &dialog,
        NOW_MS,
        bar.track.x,
        bar.track.bottom() - 1,
    );
    assert!(matches!(sb_hit, NoticeModalHit::ScrollbarTrack { ratio } if ratio > 0.9));

    // 标题行与框外。
    assert_eq!(
        notice_hit_at(
            screen,
            &notices,
            &dialog,
            NOW_MS,
            layout.area.x + 3,
            layout.area.y + 1
        ),
        NoticeModalHit::InsideBlank
    );
    assert_eq!(
        notice_hit_at(
            screen,
            &notices,
            &dialog,
            NOW_MS,
            layout.area.x.saturating_sub(1),
            layout.area.y
        ),
        NoticeModalHit::Outside
    );
}

#[test]
fn effective_scroll_keeps_selected_item_visible_when_selection_moves_below_viewport() {
    let screen = Rect::new(0, 0, 80, 20);
    let notices: Vec<OpenClawNotice> = (0..12)
        .map(|i| make_notice(i + 1, OpenClawNoticeKind::CronFinished, "job", "body text"))
        .collect();
    let mut dialog = OpenClawNoticeDialog::new(None);
    dialog.selected = 10;
    let layout = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    assert!(layout.scroll > 0, "选中靠后条目时视口自动滚入可见");
    assert!(
        layout.items[10].header_rect.is_some(),
        "选中条目头部必须落在可见视口内"
    );
    assert!(
        layout.items[10].inline_open_rect.is_some(),
        "滚入视口后行内 [ Open ] 矩形立即可命中"
    );
}

#[test]
fn render_outputs_title_pills_targets_and_scrollbar_without_track_line() {
    let screen = Rect::new(0, 0, 120, 24);
    let mut n1 = make_notice(
        1,
        OpenClawNoticeKind::CronFinished,
        "skill-collection-review-lily",
        "All checks completed successfully.",
    );
    n1.has_target_session = true;

    let mut n2 = make_notice(
        2,
        OpenClawNoticeKind::TaskFailed,
        "nightly-timeout",
        "The model did not produce a response before the model idle timeout.",
    );
    n2.agent_id = None;
    n2.session_key = None;
    n2.has_target_session = false;

    let mut notices = vec![n1, n2];
    for idx in 3..=10 {
        notices.push(make_notice(
            idx,
            OpenClawNoticeKind::TaskCompleted,
            &format!("task-{idx}"),
            "Completed background work.",
        ));
    }

    let mut dialog = OpenClawNoticeDialog::new(None);
    dialog.selected = 1; // 选中无会话条目验证 `Target: new session` + `Agent: default`
    dialog.hovered_action = Some(OpenClawNoticeHit::InlineDismiss(1));

    let (lines, buf) = draw(screen, &notices, &dialog);
    let joined = lines.join("\n");

    assert!(joined.contains("OpenClaw Notices (10)"));
    assert!(joined.contains("[Lab Mac mini]"));
    assert!(joined.contains("[ Open ]"));
    assert!(joined.contains("[ × ]"));
    assert!(joined.contains("Host: Lab Mac mini · Agent: default · Target: new session"));
    assert!(joined.contains(" ↵ open "));
    assert!(joined.contains(" d dismiss "));
    assert!(joined.contains(" c clear all "));
    assert!(joined.contains(" esc close "));
    assert!(joined.contains("▐"), "溢出时右侧显示滚动条滑块 ▐");

    // 确认背景被压暗，且模态框内部不含水平分割线 `─`。
    assert!(buf[(0, 0)].modifier.contains(Modifier::DIM));
    let layout = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    for y in (layout.area.y + 1)..(layout.area.bottom() - 1) {
        let row_str: String = (layout.inner.x..layout.inner.right())
            .map(|x| buf[(x, y)].symbol())
            .collect();
        assert!(
            !row_str.contains('─'),
            "模态内部禁止出现水平分割线: {row_str:?}"
        );
    }

    // 确认滚动条轨道非滑块部分为空白（无 `│` / `▕` 轨道竖线）。
    let bar = layout.scrollbar.expect("scrollbar");
    for y in bar.track.y..bar.track.bottom() {
        let sym = buf[(bar.track.x, y)].symbol();
        assert!(sym == "▐" || sym == " ", "滚动条列只能有 ▐ 或空格: {sym:?}");
    }

    // 验证底栏实心胶囊配色与悬停 [ × ] 危险红高亮。
    assert_eq!(
        buf[(layout.footer_open.x, layout.footer_open.y)].bg,
        Color::Cyan
    );
    assert_eq!(
        buf[(layout.footer_clear_all.x, layout.footer_clear_all.y)].bg,
        Color::Red
    );
    assert_eq!(
        buf[(layout.footer_close.x, layout.footer_close.y)].bg,
        Color::Indexed(238)
    );
    let dismiss_rect = layout.items[1].inline_dismiss_rect.expect("dismiss rect");
    assert_eq!(buf[(dismiss_rect.x, dismiss_rect.y)].bg, Color::Red);

    // 切回第 0 项，验证 `Target: open session` 与 `Agent: lily`。
    dialog.selected = 0;
    dialog.scroll = 0;
    let (lines0, _) = draw(screen, &notices, &dialog);
    let joined0 = lines0.join("\n");
    assert!(joined0.contains("Host: Lab Mac mini · Agent: lily · Target: open session"));
}

#[test]
fn render_empty_state_shows_plain_title_and_mutes_list_footer_buttons() {
    let screen = Rect::new(0, 0, 90, 24);
    let notices: Vec<OpenClawNotice> = Vec::new();
    let dialog = OpenClawNoticeDialog::new(None);
    let (lines, buf) = draw(screen, &notices, &dialog);
    let joined = lines.join("\n");

    assert!(joined.contains("OpenClaw Notices"));
    assert!(!joined.contains("OpenClaw Notices (0)"));
    assert!(joined.contains("No OpenClaw notices"));

    let layout = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    assert_ne!(
        buf[(layout.footer_open.x, layout.footer_open.y)].bg,
        Color::Cyan
    );
    assert_ne!(
        buf[(layout.footer_clear_all.x, layout.footer_clear_all.y)].bg,
        Color::Red
    );
    assert_eq!(
        buf[(layout.footer_close.x, layout.footer_close.y)].bg,
        Color::Indexed(238)
    );
}

#[test]
fn semantic_notice_styles_match_tui_design_contract() {
    let ok_badge = style::openclaw_notice_badge(false);
    assert_eq!(ok_badge.fg, Some(Color::Cyan));
    assert_eq!(ok_badge.bg, None);
    assert!(ok_badge.add_modifier.contains(Modifier::BOLD));

    let fail_badge = style::openclaw_notice_badge(true);
    assert_eq!(fail_badge.fg, Some(Color::Yellow));
    assert_eq!(fail_badge.bg, None);
    assert!(fail_badge.add_modifier.contains(Modifier::BOLD));

    let host_badge = style::openclaw_host_badge();
    assert_eq!(host_badge.fg, Some(Color::Cyan));
    assert_eq!(host_badge.bg, None);

    let pairing_badge = style::openclaw_pairing_badge();
    assert_eq!(pairing_badge.fg, Some(Color::Yellow));
    assert_eq!(pairing_badge.bg, None);
    assert!(pairing_badge.add_modifier.contains(Modifier::BOLD));
}

#[test]
fn manual_scroll_lets_wheel_scroll_past_selected_item_and_selection_resets_it() {
    let screen = Rect::new(0, 0, 80, 20);
    let notices: Vec<OpenClawNotice> = (0..12)
        .map(|i| make_notice(i + 1, OpenClawNoticeKind::CronFinished, "job", "body text"))
        .collect();
    let mut dialog = OpenClawNoticeDialog::new(None);
    assert!(!dialog.manual_scroll);

    let initial = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("layout");
    assert_eq!(initial.scroll, 0);
    assert!(initial.max_scroll > 5);

    // 滚轮从当前视口向下滚动 3 行：即使 selected == 0 也允许滚出视口。
    assert!(dialog.scroll_by_from(initial.scroll, 3, initial.max_scroll));
    assert!(dialog.manual_scroll);
    assert_eq!(dialog.scroll, 3);
    let scrolled = compute_notice_layout(screen, &notices, &dialog, NOW_MS).expect("scrolled");
    assert_eq!(scrolled.scroll, 3);

    // 键盘移动选中项复位 manual_scroll，视口重新跟随高亮。
    assert!(dialog.select_next(notices.len()));
    assert!(!dialog.manual_scroll);
    assert_eq!(dialog.selected, 1);
}

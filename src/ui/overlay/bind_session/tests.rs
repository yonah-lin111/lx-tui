//! Bind session 弹窗的几何、命中与渲染测试。

use super::*;
use crate::agent_session::AgentSessionSummary;
use crate::app::overlay::TextInput;
use crate::detect::AgentKind;
use crate::tiling::PaneId;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

const SCREEN: Rect = Rect::new(0, 0, 80, 24);

fn sample_sessions(count: usize) -> Vec<AgentSessionSummary> {
    (0..count)
        .map(|i| AgentSessionSummary {
            id: format!("ses_demo_{i:02}"),
            title: Some(format!("Session task {i}")),
            updated_at_ms: 1_700_000_000_000 + (i as i64) * 60_000,
            viewed_at_ms: None,
        })
        .collect()
}

fn draw(
    dialog: &BindSessionDialog,
    width: u16,
    height: u16,
) -> (Vec<String>, Buffer, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test backend");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = render_bind_session(frame, frame.area(), dialog);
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
    (lines, buffer, cursor)
}

#[test]
fn render_shows_loading_empty_and_session_entries_with_bound_tag() {
    let mut dialog = BindSessionDialog::new(
        1,
        0,
        0,
        PaneId::alloc(),
        AgentKind::OpenCode,
        Some("ses_demo_01".into()),
    );
    let (loading_lines, _, _) = draw(&dialog, 80, 24);
    assert!(
        loading_lines
            .iter()
            .any(|l| l.contains("Bind session · opencode"))
    );
    assert!(loading_lines.iter().any(|l| l.contains("Loading sessions")));

    dialog.set_sessions(Vec::new());
    let (empty_lines, _, _) = draw(&dialog, 80, 24);
    assert!(empty_lines.iter().any(|l| l.contains("No sessions found")));

    dialog.set_sessions(sample_sessions(3));
    let (lines, buffer, cursor) = draw(&dialog, 80, 24);
    assert!(cursor.is_some());
    assert!(lines.iter().any(|l| l.contains("Session task 1")));
    assert!(lines.iter().any(|l| l.contains("ses_demo_01")));
    assert!(lines.iter().any(|l| l.contains("(bound)")));

    // 高亮行铺选中背景色。
    let shell = bind_session_shell(SCREEN, 3).expect("shell");
    let rows_rect = bind_session_rows_rect(&shell).expect("rows");
    assert_eq!(
        buffer[(rows_rect.x, rows_rect.y + 2)].bg,
        Color::Indexed(240),
        "第二条 (ses_demo_01) 初始高亮"
    );
}

#[test]
fn hit_testing_maps_two_line_rows_and_buttons() {
    let mut dialog = BindSessionDialog::new(1, 0, 0, PaneId::alloc(), AgentKind::Claude, None);
    dialog.set_sessions(sample_sessions(10));
    let shell = bind_session_shell(SCREEN, 10).expect("shell");
    let rows_rect = bind_session_rows_rect(&shell).expect("rows");
    assert_eq!(
        bind_session_row_at(&shell, &dialog, rows_rect.x, rows_rect.y),
        Some(0)
    );
    assert_eq!(
        bind_session_row_at(&shell, &dialog, rows_rect.x, rows_rect.y + 1),
        Some(0),
        "同一条目的两行命中相同索引"
    );
    assert_eq!(
        bind_session_row_at(&shell, &dialog, rows_rect.x, rows_rect.y + 2),
        Some(1)
    );
    assert!(bind_session_scrollbar(&shell, &dialog).is_some());

    let btns = widgets::modal::button_row(
        shell.inner,
        &BIND_SESSION_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    assert_eq!(
        bind_session_button_at(&shell, btns[0].x, btns[0].y),
        Some(BindSessionButton::Bind)
    );
    assert_eq!(
        bind_session_button_at(&shell, btns[1].x, btns[1].y),
        Some(BindSessionButton::Cancel)
    );

    // 过滤空结果时显示独立无匹配提示。
    dialog.query = TextInput::new("nomatch");
    dialog.normalize_selection();
    let (no_match_lines, _, _) = draw(&dialog, 80, 24);
    assert!(
        no_match_lines
            .iter()
            .any(|l| l.contains("No matching sessions"))
    );
}

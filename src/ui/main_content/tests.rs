//! 单元测试；仅测试构建编译。

use super::*;
use crate::app::state::{Lx, PaneKind, PaneView};

#[test]
fn renders_text_and_skips_wide_spacers() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed("hi 你好".as_bytes());
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    let cursor = render_terminal(Rect::new(0, 0, 10, 2), &mut buf, &terminal, false);
    assert_eq!(cursor, None);
    assert_eq!(buf[(0, 0)].symbol(), "h");
    assert_eq!(buf[(1, 0)].symbol(), "i");
    assert_eq!(buf[(3, 0)].symbol(), "你");
    assert_eq!(buf[(4, 0)].diff_option, CellDiffOption::Skip);
    assert_eq!(buf[(5, 0)].symbol(), "好");
    assert_eq!(buf[(6, 0)].diff_option, CellDiffOption::Skip);
}

#[test]
fn terminal_maps_strikeout_and_dim_modifiers() {
    let mut terminal = Terminal::new(24, 2);
    terminal.feed("\x1b[2m[x] \x1b[9m完成done\x1b[0m \x1b[8;9mhid\x1b[0m plain".as_bytes());
    terminal.start_selection(0, 4);
    terminal.update_selection(0, 9);
    let mut buf = Buffer::empty(Rect::new(0, 0, 24, 2));
    render_terminal(Rect::new(0, 0, 24, 2), &mut buf, &terminal, false);

    // `[x] ` 仅 DIM，不带删除线。
    assert!(buf[(0, 0)].modifier.contains(Modifier::DIM));
    assert!(!buf[(0, 0)].modifier.contains(Modifier::CROSSED_OUT));

    // 宽字符 `完` 占列 4..6：主格保留 DIM + CROSSED_OUT + REVERSED，续格保持 Skip。
    assert_eq!(buf[(4, 0)].symbol(), "完");
    assert!(buf[(4, 0)].modifier.contains(Modifier::DIM));
    assert!(buf[(4, 0)].modifier.contains(Modifier::CROSSED_OUT));
    assert!(buf[(4, 0)].modifier.contains(Modifier::REVERSED));
    assert_eq!(buf[(5, 0)].diff_option, CellDiffOption::Skip);

    // `done` 同时保留 DIM 与 CROSSED_OUT。
    assert_eq!(buf[(8, 0)].symbol(), "d");
    assert!(buf[(8, 0)].modifier.contains(Modifier::DIM));
    assert!(buf[(8, 0)].modifier.contains(Modifier::CROSSED_OUT));

    // HIDDEN + STRIKEOUT 替换为空白且不画可见删除线。
    assert_eq!(buf[(13, 0)].symbol(), " ");
    assert!(!buf[(13, 0)].modifier.contains(Modifier::CROSSED_OUT));

    // `plain` 恢复无修饰。
    assert_eq!(buf[(17, 0)].symbol(), "p");
    assert!(!buf[(17, 0)].modifier.contains(Modifier::CROSSED_OUT));
}

#[test]
fn focused_terminal_returns_cursor_position() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"ab");
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    let cursor = render_terminal(Rect::new(0, 0, 10, 2), &mut buf, &terminal, true);
    assert_eq!(cursor, Some((0, 2)));
}

#[test]
fn hidden_cursor_is_not_returned() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"\x1b[?25l");
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    let cursor = render_terminal(Rect::new(0, 0, 10, 2), &mut buf, &terminal, true);
    assert_eq!(cursor, None);
}

#[test]
fn cursor_outside_area_is_not_returned() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"ab");
    let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
    let cursor = render_terminal(Rect::new(0, 0, 1, 1), &mut buf, &terminal, true);
    assert_eq!(cursor, None);
}

#[test]
fn selection_marks_cells_reversed() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"hello");
    terminal.start_selection(0, 1);
    terminal.update_selection(0, 3);
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    let cursor = render_terminal(Rect::new(0, 0, 10, 2), &mut buf, &terminal, false);
    assert_eq!(cursor, None);
    assert!(buf[(1, 0)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(3, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!buf[(0, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!buf[(4, 0)].modifier.contains(Modifier::REVERSED));
}

#[test]
fn selection_follows_content_when_scrolled() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"one\r\ntwo\r\nthree");
    // 屏幕显示 two/three；选中 two 后滚回一行，选区仍钉在 two 上（换到屏幕第 2 行）。
    terminal.start_selection(0, 0);
    terminal.update_selection(0, 2);
    assert!(terminal.scroll_display(1));
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    render_terminal(Rect::new(0, 0, 10, 2), &mut buf, &terminal, false);
    assert!(!buf[(0, 0)].modifier.contains(Modifier::REVERSED), "one");
    assert!(buf[(0, 1)].modifier.contains(Modifier::REVERSED), "two");
}

#[test]
fn scrollbar_appears_only_for_local_scrollback() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"only");
    assert_eq!(terminal_scrollbar(Rect::new(0, 0, 10, 2), &terminal), None);

    for i in 0..8 {
        terminal.feed(format!("line {i}\r\n").as_bytes());
    }
    let bar = terminal_scrollbar(Rect::new(0, 0, 10, 2), &terminal).expect("scrollbar");
    assert_eq!(bar.track, Rect::new(9, 0, 1, 2));
    assert_eq!(bar.thumb.bottom(), bar.track.bottom());

    // 鼠标上报模式（opencode/claude 等）：应用自己滚动，隐藏滚动条。
    terminal.feed(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(terminal_scrollbar(Rect::new(0, 0, 10, 2), &terminal), None);

    // 备用屏且应用不接管滚轮时也没有本地内容可滚。
    terminal.feed(b"\x1b[?1000l\x1b[?1006l\x1b[?1049h");
    assert_eq!(terminal_scrollbar(Rect::new(0, 0, 10, 2), &terminal), None);
}

/// 构造指定视图的终端窗格。
fn pane_with(view: PaneView, terminal: Terminal) -> Pane {
    Pane {
        kind: PaneKind::Terminal,
        view,
        terminal,
        lx: Lx::new(),
        exited: false,
        cwd_label: None,
        cwd: None,
        agent: None,
        terminal_agent_title: None,
        pending_launch: None,
        terminal_agent_command: None,
        restoring_agent: None,
        terminal_agent_exited: false,
        terminal_agent_session: None,
        terminal_agent_worktree: None,
        terminal_agent_cwd: None,
        terminal_session_cwd: None,
        terminal_agent_pid: None,
        terminal_in_shell: true,
        remote: None,
    }
}

/// 把缓冲区按行拼成文本，便于断言内容。
fn buffer_text(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn pane_view_is_terminal_only_for_main_content() {
    // 工作区窗格恒渲染终端网格；`PaneView::Lx` 只用于独立单窗口模式。
    let mut terminal = Terminal::new(100, 20);
    terminal.feed(b"terminal only");
    let pane = pane_with(PaneView::Lx, terminal);
    let area = Rect::new(0, 0, 100, 20);
    let mut buf = Buffer::empty(area);
    let cursor = render(area, &mut buf, &pane, true);
    assert!(cursor.is_some(), "聚焦时返回终端光标");
    let text = buffer_text(&buf);
    assert!(text.contains("terminal only"), "终端内容可见");
    assert!(!text.contains("Ask anything"), "不渲染 lx 对话页");
}

#[test]
fn terminal_view_dispatches_to_grid() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"ab");
    let pane = pane_with(PaneView::Terminal, terminal);
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    let cursor = render(Rect::new(0, 0, 10, 2), &mut buf, &pane, true);
    assert_eq!(cursor, Some((0, 2)));
    assert_eq!(buf[(0, 0)].symbol(), "a");
    assert_eq!(buf[(1, 0)].symbol(), "b");
}

#[test]
fn scrollbar_ignores_pane_view() {
    let mut terminal = Terminal::new(10, 2);
    for i in 0..8 {
        terminal.feed(format!("line {i}\r\n").as_bytes());
    }
    assert!(terminal_scrollbar(Rect::new(0, 0, 10, 2), &terminal).is_some());
    let pane = pane_with(PaneView::Lx, terminal);
    assert!(
        scrollbar(Rect::new(0, 0, 10, 2), &pane).is_some(),
        "窗格内容恒为终端，滚动条不随 view 隐藏"
    );
}

#[test]
fn control_chars_render_as_blank() {
    let mut terminal = Terminal::new(10, 2);
    terminal.feed(b"a\tb");
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    render_terminal(Rect::new(0, 0, 10, 2), &mut buf, &terminal, false);
    assert_eq!(buf[(0, 0)].symbol(), "a");
    assert_eq!(buf[(1, 0)].symbol(), " ", "制表符落格渲染为空白");
    assert_eq!(buf[(8, 0)].symbol(), "b");
    let previous = Buffer::empty(Rect::new(0, 0, 10, 2));
    previous.diff(&buf);
}

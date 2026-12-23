//! 单元测试；仅测试构建编译。

use super::*;
use alacritty_terminal::index::{Column, Line};

#[test]
fn feeds_text_into_grid() {
    let mut term = Terminal::new(10, 3);
    term.feed(b"hi");
    let grid = term.grid();
    assert_eq!(grid[Line(0)][Column(0)].c, 'h');
    assert_eq!(grid[Line(0)][Column(1)].c, 'i');
}

#[test]
fn captures_osc_title() {
    let mut term = Terminal::new(10, 3);
    term.feed(b"\x1b]0;agent\x07");
    assert_eq!(term.title(), Some("agent"));
    term.feed(b"\x1b]0;\x07");
    assert_eq!(term.title(), Some(""));
}

#[test]
fn tracks_deckm_and_cursor_visibility() {
    let mut term = Terminal::new(10, 3);
    assert!(!term.mode().contains(TermMode::APP_CURSOR));
    term.feed(b"\x1b[?1h");
    assert!(term.mode().contains(TermMode::APP_CURSOR));
    assert!(term.cursor_viewport().is_some());
    term.feed(b"\x1b[?25l");
    assert!(term.cursor_viewport().is_none());
}

#[test]
fn responds_to_device_status_query() {
    let mut term = Terminal::new(10, 3);
    let responses = term.feed(b"\x1b[6n");
    assert_eq!(String::from_utf8_lossy(&responses), "\x1b[1;1R");
}

#[test]
fn resize_updates_size() {
    let mut term = Terminal::new(10, 3);
    term.resize(40, 12);
    assert_eq!(term.size(), GridSize { cols: 40, rows: 12 });
    term.feed(b"x");
    assert_eq!(term.grid()[Line(0)][Column(0)].c, 'x');
}

/// 从视口起点拖到终点并提取文本。
fn extract(term: &mut Terminal, start: (u16, u16), end: (u16, u16)) -> Option<String> {
    term.start_selection(start.0, start.1);
    term.update_selection(end.0, end.1);
    term.take_selection_text()
}

#[test]
fn extracts_text_from_range() {
    let mut term = Terminal::new(20, 3);
    term.feed(b"hello world");
    assert_eq!(extract(&mut term, (0, 0), (0, 4)).as_deref(), Some("hello"));
    assert_eq!(extract(&mut term, (0, 4), (0, 0)).as_deref(), Some("hello"));
}

#[test]
fn extracts_multi_line_range() {
    let mut term = Terminal::new(20, 3);
    term.feed(b"abc\r\ndef");
    assert_eq!(
        extract(&mut term, (0, 0), (1, 2)).as_deref(),
        Some("abc\ndef")
    );
    assert_eq!(
        extract(&mut term, (1, 2), (0, 0)).as_deref(),
        Some("abc\ndef")
    );
}

#[test]
fn extracts_wide_chars_fully() {
    let mut term = Terminal::new(10, 2);
    term.feed("你好".as_bytes());
    assert_eq!(extract(&mut term, (0, 0), (0, 3)).as_deref(), Some("你好"));
    assert_eq!(extract(&mut term, (0, 0), (0, 1)).as_deref(), Some("你"));
}

#[test]
fn selection_rotates_with_output_scroll() {
    let mut term = Terminal::new(20, 3);
    for i in 0..10 {
        term.feed(format!("l{i:02}\r\n").as_bytes());
    }
    // 选中屏幕首行 l08；输出新行后网格行号整体下移，选区应仍指向 l08。
    term.start_selection(0, 0);
    term.update_selection(0, 3);
    term.feed(b"tail\r\n");
    assert_eq!(
        term.take_selection_text().as_deref(),
        Some("l08"),
        "selection must stay pinned to its content"
    );
}

#[test]
fn wheel_routing_follows_terminal_mode() {
    let mut term = Terminal::new(10, 3);
    assert_eq!(term.wheel_routing(), WheelRouting::HostScroll);

    term.feed(b"\x1b[?1049h\x1b[?1007h");
    assert_eq!(term.wheel_routing(), WheelRouting::AlternateScroll);

    term.feed(b"\x1b[?1000h");
    assert_eq!(term.wheel_routing(), WheelRouting::MouseReport);

    term.feed(b"\x1b[?1000l\x1b[?1049l");
    assert_eq!(term.wheel_routing(), WheelRouting::HostScroll);
}

#[test]
fn host_scroll_moves_viewport_and_pins_to_content() {
    let mut term = Terminal::new(20, 3);
    for i in 0..10 {
        term.feed(format!("l{i:02}\r\n").as_bytes());
    }
    assert_eq!(term.display_offset(), 0);

    assert!(term.scroll_display(1));
    assert_eq!(term.display_offset(), 1);

    // 新输出到达时视口钉在原内容上（offset 与网格行同步移动），不把用户踢回底部。
    term.feed(b"tail\r\n");
    assert_eq!(term.display_offset(), 2);

    assert!(!term.scroll_display(0));
    assert!(term.scroll_display(100));
    let top = term.display_offset();
    assert!(!term.scroll_display(1));
    assert_eq!(term.display_offset(), top);
}

#[test]
fn scroll_to_bottom_resets_viewport() {
    let mut term = Terminal::new(20, 3);
    for i in 0..10 {
        term.feed(format!("l{i:02}\r\n").as_bytes());
    }
    assert!(term.scroll_display(3));
    assert!(term.scroll_to_bottom());
    assert_eq!(term.display_offset(), 0);
    assert!(!term.scroll_to_bottom());
}

#[test]
fn selection_extracts_scrolled_back_content() {
    let mut term = Terminal::new(20, 3);
    for i in 0..10 {
        term.feed(format!("l{i:02}\r\n").as_bytes());
    }
    // 滚回两行后视口首行是 l06，按视口坐标选择提取的仍是屏幕上看到的内容。
    assert!(term.scroll_display(2));
    assert_eq!(extract(&mut term, (0, 0), (0, 3)).as_deref(), Some("l06"));
}

#[test]
fn clear_screen_drops_scrollback_and_blanks_viewport() {
    let mut term = Terminal::new(20, 5);
    term.feed(b"$ one\r\n$ two\r\n$ three\r\n$ ");
    assert_eq!(term.history_size(), 0);
    term.feed(b"\x1b[H\x1b[2J");
    term.feed(b"$ ");
    assert_eq!(term.history_size(), 0);
    assert_eq!(term.display_offset(), 0);
    let grid = term.grid();
    assert_eq!(grid[Line(0)][Column(0)].c, '$');
    assert_eq!(grid[Line(1)][Column(0)].c, ' ');
}

#[test]
fn clear_on_alternate_screen_keeps_primary_scrollback() {
    let mut term = Terminal::new(20, 5);
    for i in 0..8 {
        term.feed(format!("line {i}\r\n").as_bytes());
    }
    let history = term.history_size();
    assert!(history > 0);
    term.feed(b"\x1b[?1049h");
    term.feed(b"\x1b[H\x1b[2J");
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.history_size(), history);
}

#[test]
fn scroll_to_content_offset_moves_viewport_from_top() {
    let mut term = Terminal::new(20, 5);
    for i in 0..10 {
        term.feed(format!("line {i}\r\n").as_bytes());
    }
    let history = term.history_size();
    assert!(history > 0);
    assert!(term.scroll_to_content_offset(0));
    assert_eq!(term.display_offset(), history);
    assert!(term.scroll_to_content_offset(history));
    assert_eq!(term.display_offset(), 0);
    assert!(!term.scroll_to_content_offset(history));
}

#[test]
fn tail_lines_returns_bottom_viewport_rows() {
    let mut term = Terminal::new(12, 3);
    term.feed(b"alpha\r\nbeta\r\ngamma");
    assert_eq!(
        term.tail_lines(2),
        vec!["beta".to_string(), "gamma".to_string()]
    );
    assert_eq!(
        term.tail_lines(3),
        vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
    );

    term.feed(b"\r\nX");
    assert_eq!(
        term.tail_lines(2),
        vec!["gamma".to_string(), "X".to_string()],
        "tail must follow viewport scroll"
    );
}

#[test]
fn tail_lines_handles_wide_chars_and_control_cells() {
    let mut term = Terminal::new(8, 2);
    term.feed("好a".as_bytes());
    let lines = term.tail_lines(2);
    assert_eq!(lines[0], "好a");
    assert_eq!(term.tail_lines(0), Vec::<String>::new());
}

#[test]
fn responds_to_kitty_keyboard_query_and_maintains_mode_stack() {
    let mut term = Terminal::new(20, 4);
    assert!(!term.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));

    // 子 Agent（opencode / codex）启动时发送 `CSI ? u` 探测：必须返回 `\x1b[?0u`。
    let response = term.feed(b"\x1b[?u");
    assert_eq!(response, b"\x1b[?0u");

    // 子 Agent 压入 flags = 5（DISAMBIGUATE_ESC_CODES | REPORT_ALTERNATE_KEYS）。
    term.feed(b"\x1b[>5u");
    assert!(
        term.mode()
            .contains(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALTERNATE_KEYS)
    );
    assert_eq!(term.feed(b"\x1b[?u"), b"\x1b[?5u");

    // 子 Agent 退出时弹出模式栈 `CSI < u`，恢复为 Legacy 模式。
    term.feed(b"\x1b[<u");
    assert!(!term.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));
}

#[test]
fn tracks_osc_777_lx_right_click_zone_and_clears_on_alt_screen_exit() {
    let mut term = Terminal::new(80, 24);
    assert_eq!(term.lx_right_click_zone(), None);

    // 进入备用屏后解析矩形载荷。
    term.feed(b"\x1b[?1049h\x1b]777;lx-rc;2,18,74,3\x07");
    assert_eq!(term.lx_right_click_zone(), Some(Rect::new(2, 18, 74, 3)));

    // 非法载荷（零宽高、缺段、非数字）必须忽略，保留当前有效区域。
    term.feed(b"\x1b]777;lx-rc;2,18,0,3\x07");
    term.feed(b"\x1b]777;lx-rc;2,18,74,0\x07");
    term.feed(b"\x1b]777;lx-rc;2,18,bad,3\x07");
    term.feed(b"\x1b]777;lx-rc;2,18,74\x07");
    term.feed(b"\x1b]777;lx-rc;2,18,74,3,9\x07");
    assert_eq!(term.lx_right_click_zone(), Some(Rect::new(2, 18, 74, 3)));

    // `none` 清除。
    term.feed(b"\x1b]777;lx-rc;none\x07");
    assert_eq!(term.lx_right_click_zone(), None);

    // 再次设置并在退出备用屏时自动清除。
    term.feed(b"\x1b]777;lx-rc;0,0,80,24\x07");
    assert_eq!(term.lx_right_click_zone(), Some(Rect::new(0, 0, 80, 24)));
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.lx_right_click_zone(), None);
}

#[test]
fn tracks_osc_777_lx_multi_rect_right_click_zones() {
    let mut term = Terminal::new(80, 24);
    term.feed(b"\x1b[?1049h\x1b]777;lx-rc;2,1,70,2;2,8,70,1;2,18,74,3\x07");
    assert_eq!(
        term.lx_right_click_zones(),
        &[
            Rect::new(2, 1, 70, 2),
            Rect::new(2, 8, 70, 1),
            Rect::new(2, 18, 74, 3),
        ]
    );
    assert!(term.contains_lx_right_click(10, 1));
    assert!(term.contains_lx_right_click(10, 8));
    assert!(term.contains_lx_right_click(10, 19));
    assert!(!term.contains_lx_right_click(10, 5));

    term.feed(b"\x1b]777;lx-rc;none\x07");
    assert!(term.lx_right_click_zones().is_empty());
    assert!(!term.contains_lx_right_click(10, 1));
}

#[test]
fn tracks_osc_777_lx_session_and_survives_alt_screen_exit() {
    let mut term = Terminal::new(80, 24);
    assert_eq!(term.lx_session_id(), None);
    assert_eq!(term.take_lx_session_update(), None);

    // 1. 备用屏下收到会话绑定 OSC。
    term.feed(b"\x1b[?1049h\x1b]777;lx-session;ses_abc123\x07");
    assert_eq!(term.lx_session_id(), Some("ses_abc123"));
    assert_eq!(
        term.take_lx_session_update(),
        Some(Some("ses_abc123".to_string()))
    );
    assert_eq!(term.take_lx_session_update(), None);

    // 2. 非法载荷（空、含空白/控制字符、超长）被忽略。
    term.feed(b"\x1b]777;lx-session;\x07");
    term.feed(b"\x1b]777;lx-session;bad id\x07");
    term.feed(b"\x1b]777;lx-session;bad\x7fid\x07");
    let too_long = format!("\x1b]777;lx-session;{}\x07", "x".repeat(129));
    term.feed(too_long.as_bytes());
    assert_eq!(term.lx_session_id(), Some("ses_abc123"));
    assert_eq!(term.take_lx_session_update(), None);

    // 3. 退出备用屏不清除 lx_session_id（保留供侧栏点击重开）。
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.lx_session_id(), Some("ses_abc123"));

    // 4. `none` 清空会话绑定。
    term.feed(b"\x1b]777;lx-session;none\x07");
    assert_eq!(term.lx_session_id(), None);
    assert_eq!(term.take_lx_session_update(), Some(None));
}

#[test]
fn tracks_osc_777_lx_cwd_validates_payload_and_clears_on_none_or_alt_screen_exit() {
    let mut term = Terminal::new(80, 24);
    assert_eq!(term.lx_cwd(), None);

    // 1. 备用屏下捕获有效路径并支持切换更新。
    term.feed(b"\x1b[?1049h\x1b]777;lx-cwd;/Users/alice/projects/lx-tui\x07");
    assert_eq!(
        term.lx_cwd(),
        Some(Path::new("/Users/alice/projects/lx-tui"))
    );
    term.feed(b"\x1b]777;lx-cwd;/Users/alice/projects/other\x07");
    assert_eq!(
        term.lx_cwd(),
        Some(Path::new("/Users/alice/projects/other"))
    );

    // 2. 非法载荷（空、仅空白、含控制字符、超长 > 4096 字节）被丢弃，保留当前有效路径。
    term.feed(b"\x1b]777;lx-cwd;\x07");
    term.feed(b"\x1b]777;lx-cwd;   \x07");
    term.feed(b"\x1b]777;lx-cwd;/bad\x7fpath\x07");
    assert_eq!(parse_lx_cwd(b"/bad\npath"), None);
    assert_eq!(parse_lx_cwd(b"/bad\rpath"), None);
    let too_long = format!("\x1b]777;lx-cwd;/{}\x07", "a".repeat(4096));
    term.feed(too_long.as_bytes());
    assert_eq!(
        term.lx_cwd(),
        Some(Path::new("/Users/alice/projects/other"))
    );

    // 3. `none` 显式清空。
    term.feed(b"\x1b]777;lx-cwd;none\x07");
    assert_eq!(term.lx_cwd(), None);

    // 4. 退出备用屏时自动清空，防止陈旧路径残留。
    term.feed(b"\x1b]777;lx-cwd;/Users/alice/projects/worktree\x07");
    assert_eq!(
        term.lx_cwd(),
        Some(Path::new("/Users/alice/projects/worktree"))
    );
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.lx_cwd(), None);

    // 5. clear_lx_cwd 手动清空。
    term.feed(b"\x1b[?1049h\x1b]777;lx-cwd;/repo/demo\x07");
    assert_eq!(term.lx_cwd(), Some(Path::new("/repo/demo")));
    term.clear_lx_cwd();
    assert_eq!(term.lx_cwd(), None);
}

#[test]
fn osc_777_lx_cwd_preserves_semicolons_and_rejects_relative_paths() {
    let mut term = Terminal::new(80, 24);
    term.feed(b"\x1b[?1049h");

    // 1. 路径中包含 `;` 时会被 VTE 拆成多个 params，拼接后应完整捕获。
    term.feed(b"\x1b]777;lx-cwd;/Users/me/proj;v2\x07");
    assert_eq!(term.lx_cwd(), Some(Path::new("/Users/me/proj;v2")));

    // 2. 相对路径（如 `../../etc`、`none;extra`）必须被拒绝，不影响已生效路径。
    term.feed(b"\x1b]777;lx-cwd;../../etc\x07");
    term.feed(b"\x1b]777;lx-cwd;relative/dir\x07");
    term.feed(b"\x1b]777;lx-cwd;none;extra\x07");
    assert_eq!(parse_lx_cwd(b"../../etc"), None);
    assert_eq!(term.lx_cwd(), Some(Path::new("/Users/me/proj;v2")));
}

#[test]
fn tracks_osc_9_9_and_osc_7_cwd_with_normalization_and_dedup() {
    let mut term = Terminal::new(80, 24);
    assert_eq!(term.osc_cwd(), None);
    assert_eq!(term.take_osc_cwd_update(), None);

    // 1. Windows PowerShell OSC 9;9 上报带反斜杠路径，应统一为 `/` 且大小写盘符归一化。
    term.feed(b"\x1b]9;9;C:\\Users\\Lenovo\\\x07");
    assert_eq!(term.osc_cwd(), Some("C:/Users/Lenovo"));
    assert_eq!(
        term.take_osc_cwd_update(),
        Some("C:/Users/Lenovo".to_string())
    );
    assert_eq!(term.take_osc_cwd_update(), None);

    // 重复上报相同路径（即使尾斜杠或斜杠方向不同）不重复产生变更。
    term.feed(b"\x1b]9;9;c:/Users/Lenovo\x07");
    assert_eq!(term.take_osc_cwd_update(), None);

    // 2. Windows 盘符根 `d:\` -> `D:/`。
    term.feed(b"\x1b]9;9;d:\\\x07");
    assert_eq!(term.osc_cwd(), Some("D:/"));
    assert_eq!(term.take_osc_cwd_update(), Some("D:/".to_string()));

    // 3. OSC 7 file:// URI（含空格 %20 与 UTF-8 中文百分号编码），Windows 前导 `/` 剥离。
    term.feed(b"\x1b]7;file:///d:/my%20project/%E4%B8%AD%E6%96%87/\x07");
    assert_eq!(term.osc_cwd(), Some("D:/my project/中文"));
    assert_eq!(
        term.take_osc_cwd_update(),
        Some("D:/my project/中文".to_string())
    );

    // 4. POSIX OSC 7（含主机名 authority）与根目录保留 `/`。
    term.feed(b"\x1b]7;file://mac-deploy/Users/alice/app%20one\x07");
    assert_eq!(term.osc_cwd(), Some("/Users/alice/app one"));
    assert_eq!(
        term.take_osc_cwd_update(),
        Some("/Users/alice/app one".to_string())
    );
    term.feed(b"\x1b]7;file://mac-deploy/\x07");
    assert_eq!(term.osc_cwd(), Some("/"));
    assert_eq!(term.take_osc_cwd_update(), Some("/".to_string()));

    // 5. 进入并退出备用屏（如 vim）不清空 osc_cwd。
    term.feed(b"\x1b[?1049h");
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.osc_cwd(), Some("/"));

    // 6. UNC 路径在 OSC 9;9 与 OSC 7 下折叠多余前导斜杠为双斜杠 `//server/share`。
    term.feed(b"\x1b]9;9;\\\\server\\share\\proj\x07");
    assert_eq!(term.osc_cwd(), Some("//server/share/proj"));
    assert_eq!(
        term.take_osc_cwd_update(),
        Some("//server/share/proj".to_string())
    );
    term.feed(b"\x1b]7;file://///server/share/proj\x07");
    assert_eq!(term.osc_cwd(), Some("//server/share/proj"));
    assert_eq!(term.take_osc_cwd_update(), None);
}

#[test]
fn osc_cwd_rejects_invalid_and_control_payloads() {
    let mut term = Terminal::new(80, 24);
    term.feed(b"\x1b]9;9;D:\\project\x07");
    assert_eq!(term.take_osc_cwd_update(), Some("D:/project".to_string()));

    // 非法载荷：空、相对路径、非 file:// URI、坏百分号编码、含控制字符、超长。
    term.feed(b"\x1b]9;9;\x07");
    term.feed(b"\x1b]9;9;relative/path\x07");
    term.feed(b"\x1b]9;9;C:relative\x07");
    term.feed(b"\x1b]7;http://example.com/foo\x07");
    term.feed(b"\x1b]7;file://host/bad%ZZpath\x07");
    term.feed(b"\x1b]7;file://host\x07");
    term.feed(b"\x1b]9;9;/bad\x7fpath\x07");
    let too_long = format!("\x1b]9;9;/{}\x07", "a".repeat(4097));
    term.feed(too_long.as_bytes());

    assert_eq!(term.osc_cwd(), Some("D:/project"));
    assert_eq!(term.take_osc_cwd_update(), None);
}

#[test]
fn tracks_osc_777_lx_state_validates_payload_and_clears_on_alt_screen_exit() {
    let mut term = Terminal::new(80, 24);
    assert_eq!(term.lx_agent_state(), None);
    assert_eq!(term.take_lx_agent_state_update(), None);

    // 1. 备用屏下分别解析 working / blocked / idle（支持 BEL 与 ST 终止符）。
    term.feed(b"\x1b[?1049h\x1b]777;lx-state;working\x07");
    assert_eq!(term.lx_agent_state(), Some(AgentState::Working));
    assert_eq!(
        term.take_lx_agent_state_update(),
        Some(Some(AgentState::Working))
    );
    assert_eq!(term.take_lx_agent_state_update(), None);

    term.feed(b"\x1b]777;lx-state;blocked\x07");
    assert_eq!(term.lx_agent_state(), Some(AgentState::Blocked));
    assert_eq!(
        term.take_lx_agent_state_update(),
        Some(Some(AgentState::Blocked))
    );

    term.feed(b"\x1b]777;lx-state;idle\x1b\\");
    assert_eq!(term.lx_agent_state(), Some(AgentState::Idle));
    assert_eq!(
        term.take_lx_agent_state_update(),
        Some(Some(AgentState::Idle))
    );

    // 2. 非法或未知载荷静默忽略，保留既有有效状态。
    term.feed(b"\x1b]777;lx-state;\x07");
    term.feed(b"\x1b]777;lx-state;bogus\x07");
    term.feed(b"\x1b]777;lx-state;Working\x07");
    term.feed(b"\x1b]777;lx-state;working;extra\x07");
    assert_eq!(term.lx_agent_state(), Some(AgentState::Idle));
    assert_eq!(term.take_lx_agent_state_update(), None);

    // 3. `none` 清空状态。
    term.feed(b"\x1b]777;lx-state;none\x07");
    assert_eq!(term.lx_agent_state(), None);
    assert_eq!(term.take_lx_agent_state_update(), Some(None));

    // 4. 退出备用屏（`CSI ?1049l`）自动清空状态，并向消费方保留 `Some(None)` 清除通知；
    // 消费后主屏普通输出不再重复发出 `Some(None)`。
    term.feed(b"\x1b]777;lx-state;working\x07");
    assert_eq!(term.lx_agent_state(), Some(AgentState::Working));
    assert_eq!(
        term.take_lx_agent_state_update(),
        Some(Some(AgentState::Working))
    );
    term.feed(b"\x1b[?1049l");
    assert_eq!(term.lx_agent_state(), None);
    assert_eq!(term.take_lx_agent_state_update(), Some(None));
    term.feed(b"shell$ ");
    assert_eq!(term.take_lx_agent_state_update(), None);

    // 5. 同 chunk 收到 `lx-state;none` 与 `CSI ?1049l` 不得抹掉 `Some(None)` 清除通知。
    term.feed(b"\x1b[?1049h\x1b]777;lx-state;blocked\x07");
    assert_eq!(
        term.take_lx_agent_state_update(),
        Some(Some(AgentState::Blocked))
    );
    term.feed(b"\x1b]777;lx-state;none\x07\x1b[?1049l");
    assert_eq!(term.lx_agent_state(), None);
    assert_eq!(term.take_lx_agent_state_update(), Some(None));

    // 6. clear_lx_agent_state 手动清空。
    term.feed(b"\x1b[?1049h\x1b]777;lx-state;working\x07");
    assert_eq!(term.lx_agent_state(), Some(AgentState::Working));
    term.clear_lx_agent_state();
    assert_eq!(term.lx_agent_state(), None);
    assert_eq!(term.take_lx_agent_state_update(), None);
}

#[test]
fn tracks_osc_777_lx_open_workspace_validates_payload_and_takes_once() {
    let mut term = Terminal::new(80, 24);
    assert_eq!(term.take_lx_open_workspace_update(), None);

    // 1. 合法绝对路径捕获一次后消费清空，含分号路径完整保留。
    term.feed(b"\x1b[?1049h\x1b]777;lx-open-workspace;/Users/alice/projects/ws-b\x07");
    assert_eq!(
        term.take_lx_open_workspace_update(),
        Some(PathBuf::from("/Users/alice/projects/ws-b"))
    );
    assert_eq!(term.take_lx_open_workspace_update(), None);

    term.feed(b"\x1b]777;lx-open-workspace;/Users/alice/proj;v2\x1b\\");
    assert_eq!(
        term.take_lx_open_workspace_update(),
        Some(PathBuf::from("/Users/alice/proj;v2"))
    );

    // 2. 非法载荷（空、空白、控制字符、超长、相对路径、none）均被拒绝。
    term.feed(b"\x1b]777;lx-open-workspace;\x07");
    term.feed(b"\x1b]777;lx-open-workspace;   \x07");
    term.feed(b"\x1b]777;lx-open-workspace;none\x07");
    term.feed(b"\x1b]777;lx-open-workspace;relative/dir\x07");
    term.feed(b"\x1b]777;lx-open-workspace;../../etc\x07");
    term.feed(b"\x1b]777;lx-open-workspace;/bad\x7fpath\x07");
    let too_long = format!("\x1b]777;lx-open-workspace;/{}\x07", "a".repeat(4096));
    term.feed(too_long.as_bytes());
    assert_eq!(term.take_lx_open_workspace_update(), None);

    // 3. clear_lx_open_workspace 清空尚未取走的挂起路径。
    term.feed(b"\x1b]777;lx-open-workspace;/Users/alice/projects/ws-c\x07");
    term.clear_lx_open_workspace();
    assert_eq!(term.take_lx_open_workspace_update(), None);
}

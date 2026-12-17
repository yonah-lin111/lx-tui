//! 单元测试；仅测试构建编译。
use super::*;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use std::path::PathBuf;

fn render_pane_buffer(state: &AppState, width: u16) -> Buffer {
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(width, 10)).expect("test backend is infallible");
    let id = state.active_tab().layout.focus();
    let rect = Rect::new(0, 0, width, 10);
    terminal
        .draw(|frame| {
            render_panes(frame, &[(id, rect)], state);
        })
        .expect("draw succeeds");
    terminal.backend().buffer().clone()
}

fn render_top_row(state: &AppState, width: u16) -> String {
    let buf = render_pane_buffer(state, width);
    (0..width).map(|x| buf[(x, 0)].symbol()).collect()
}

fn render_top_row_logical(state: &AppState, width: u16) -> String {
    let buf = render_pane_buffer(state, width);
    let mut out = String::new();
    let mut x = 0u16;
    while x < width {
        let cell = &buf[(x, 0)];
        if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
            x += 1;
            continue;
        }
        let sym = cell.symbol();
        out.push_str(sym);
        let step = u16::try_from(sym.width().max(1)).unwrap_or(1);
        x = x.saturating_add(step);
    }
    out
}

fn extract_left_title(top: &str) -> &str {
    let after_corner = top.strip_prefix('┌').unwrap_or(top);
    let inner = after_corner.strip_suffix('┐').unwrap_or(after_corner);
    inner.split('─').next().unwrap_or(inner)
}

#[test]
fn narrow_titles_stay_inside_borders() {
    for width in [8u16, 12, 24, 28] {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            let _ = pane
                .terminal
                .feed(b"\x1b]0;Very Long Terminal Window Title\x07");
        }
        let top = render_top_row(&state, width);
        let chars: Vec<char> = top.chars().collect();
        assert_eq!(chars[0], '┌', "width={width}: {top:?}");
        assert_eq!(chars[usize::from(width - 1)], '┐', "width={width}: {top:?}");
        assert!(
            !top.contains("[lx]") && !top.contains("[>_]"),
            "主区不得再绘制视图切换按钮 (width={width}): {top:?}"
        );
    }
}

#[test]
fn exited_suffix_is_kept_in_title() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.exited = true;
        let _ = pane.terminal.feed(b"\x1b]0;Build\x07");
    }
    let top = render_top_row(&state, 40);
    assert!(top.contains("Build (exited)"), "{top:?}");
}

#[test]
fn non_lx_agents_show_pane_cwd_at_right_border_instead_of_agent_prefix() {
    for kind in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::Antigravity,
    ] {
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(PathBuf::from("/repo/work"));
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(PathBuf::from("/repo/work"));
            pane.agent = Some(PaneAgentSnapshot {
                kind,
                state: AgentState::Working,
                title: None,
            });
        }
        let width = 48;
        let top = render_top_row(&state, width);
        assert!(!top.contains("agent:"), "kind={kind:?}: {top:?}");
        assert!(
            top.ends_with("─/repo/work┐"),
            "路径紧贴右角且无外侧空格 (kind={kind:?}): {top:?}"
        );
    }
}

#[test]
fn lx_pane_displays_lx_cwd_and_highlights_when_switched() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/main"));
    let id = state.active_tab().layout.focus();

    // 1. 与工作区一致时使用压暗灰 `border_label_value()`。
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(PathBuf::from("/repo/main"));
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: Some("lx-native".to_string()),
        });
        let _ = pane
            .terminal
            .feed(b"\x1b[?1049h\x1b]777;lx-cwd;/repo/main\x07");
    }
    let buf_same = render_pane_buffer(&state, 60);
    let row_same: String = (0..60).map(|x| buf_same[(x, 0)].symbol()).collect();
    assert!(!row_same.contains("agent:"), "{row_same:?}");
    assert!(row_same.ends_with("─/repo/main┐"), "{row_same:?}");
    let same_start = 60 - 1 - "/repo/main".len() as u16;
    let same_cell = &buf_same[(same_start, 0)];
    assert_eq!(same_cell.fg, Color::Reset);
    assert!(same_cell.modifier.contains(Modifier::DIM));
    assert!(!same_cell.modifier.contains(Modifier::BOLD));

    // 2. 切离工作区后使用 `lx_cwd_switched()` 青色高亮，覆盖旧 `pane.cwd`。
    if let Some(pane) = state.pane_mut_anywhere(id) {
        let _ = pane
            .terminal
            .feed(b"\x1b]777;lx-cwd;/repo/.worktrees/feat\x07");
    }
    let buf_switched = render_pane_buffer(&state, 60);
    let row_switched: String = (0..60).map(|x| buf_switched[(x, 0)].symbol()).collect();
    assert!(
        row_switched.ends_with("─/repo/.worktrees/feat┐"),
        "{row_switched:?}"
    );
    let switched_start = 60 - 1 - "/repo/.worktrees/feat".len() as u16;
    let expected_style = style::lx_cwd_switched();
    for x in switched_start..59 {
        let cell = &buf_switched[(x, 0)];
        assert_eq!(cell.fg, expected_style.fg.unwrap_or(Color::Reset));
        assert!(cell.modifier.contains(Modifier::BOLD));
        assert!(!cell.modifier.contains(Modifier::DIM));
    }

    // 3. `OSC 777;lx-cwd;none` 清空后平滑回退到 `pane.cwd`。
    if let Some(pane) = state.pane_mut_anywhere(id) {
        let _ = pane.terminal.feed(b"\x1b]777;lx-cwd;none\x07");
    }
    let row_fallback = render_top_row(&state, 60);
    assert!(row_fallback.ends_with("─/repo/main┐"), "{row_fallback:?}");
}

#[test]
fn plain_shell_pane_keeps_top_right_blank() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/work"));
    let id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(PathBuf::from("/repo/work"));
        pane.cwd_label = Some("work".to_string());
        pane.agent = None;
    }
    let top = render_top_row(&state, 50);
    assert!(top.starts_with("┌work─"), "{top:?}");
    assert!(!top.contains("/repo/work"), "{top:?}");
    assert!(!top.contains("agent:"), "{top:?}");
    assert!(top.ends_with("────────┐"), "{top:?}");
}

#[test]
fn narrow_pane_hides_path_when_min_budget_cannot_fit_title_and_path() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/work"));
    let id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(PathBuf::from("/repo/work"));
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        let _ = pane.terminal.feed(b"\x1b]0;A very long pane title\x07");
    }
    // width = 16 -> available = 14 < 12 + 1 + 6 = 19：隐藏右侧路径，标题占满 14 列。
    let top = render_top_row(&state, 16);
    assert!(!top.contains("/repo"), "极窄窗格应隐藏路径: {top:?}");
    assert!(!top.contains("…/"), "{top:?}");
    assert_eq!(extract_left_title(&top).width(), 14, "{top:?}");
    assert!(top.starts_with('┌') && top.ends_with('┐'), "{top:?}");
}

#[test]
fn wide_pane_caps_title_to_36_columns_and_renders_full_path_when_roomy() {
    let lx_title = "lx-automation:lucy · 我是 Gemini，由 Google 训练的大型语言模型，专门用于提供各种信息和帮助。";
    let mut lx_state = AppState::demo();
    lx_state.workspaces[0].cwd = Some(PathBuf::from("/repo/workspace/project-alpha"));
    let lx_id = lx_state.active_tab().layout.focus();
    if let Some(pane) = lx_state.pane_mut_anywhere(lx_id) {
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Working,
            title: Some(lx_title.to_string()),
        });
        let _ = pane
            .terminal
            .feed(b"\x1b[?1049h\x1b]777;lx-cwd;/repo/workspace/project-alpha\x07");
        let _ = pane
            .terminal
            .feed(format!("\x1b]0;{lx_title}\x07").as_bytes());
    }
    let lx_top = render_top_row_logical(&lx_state, 100);
    let lx_rendered = extract_left_title(&lx_top);
    assert!(
        lx_rendered.width() <= MAX_PANE_TITLE_WIDTH,
        "lx title width {} exceeded {MAX_PANE_TITLE_WIDTH}: {lx_top:?}",
        lx_rendered.width()
    );
    assert!(lx_rendered.contains('…'), "expected ellipsis: {lx_top:?}");
    assert!(
        lx_top.ends_with("─/repo/workspace/project-alpha┐"),
        "expected full right path on wide pane: {lx_top:?}"
    );
    assert!(
        lx_top.contains("──────────"),
        "title must not span across the whole top border: {lx_top:?}"
    );

    let claude_title = "claude · Investigating a very long multi-word session title that exceeds thirty six display columns";
    let mut claude_state = AppState::demo();
    claude_state.workspaces[0].cwd = Some(PathBuf::from("/repo/workspace/project-beta"));
    let claude_id = claude_state.active_tab().layout.focus();
    if let Some(pane) = claude_state.pane_mut_anywhere(claude_id) {
        pane.cwd = Some(PathBuf::from("/repo/workspace/project-beta"));
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        let _ = pane
            .terminal
            .feed(format!("\x1b]0;{claude_title}\x07").as_bytes());
    }
    let claude_top = render_top_row_logical(&claude_state, 100);
    let claude_rendered = extract_left_title(&claude_top);
    assert!(
        claude_rendered.width() <= MAX_PANE_TITLE_WIDTH,
        "claude title width {} exceeded {MAX_PANE_TITLE_WIDTH}: {claude_top:?}",
        claude_rendered.width()
    );
    assert!(
        claude_rendered.contains('…'),
        "expected ellipsis: {claude_top:?}"
    );
    assert!(
        claude_top.ends_with("─/repo/workspace/project-beta┐"),
        "expected right path: {claude_top:?}"
    );
    assert!(
        claude_top.contains("──────────"),
        "title must not span across the whole top border: {claude_top:?}"
    );
}

#[test]
fn medium_pane_balances_title_and_ellipsizes_long_path_in_middle() {
    let long_path = "/Users/alice/projects/very-long-workspace-directory-name/subproject";

    let lx_title = "lx-automation:lucy · 我是 Gemini，由 Google 训练的大型语言模型，专门用于提供各种信息和帮助。";
    let mut lx_state = AppState::demo();
    lx_state.workspaces[0].cwd = Some(PathBuf::from(long_path));
    let lx_id = lx_state.active_tab().layout.focus();
    if let Some(pane) = lx_state.pane_mut_anywhere(lx_id) {
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Working,
            title: Some(lx_title.to_string()),
        });
        let _ = pane
            .terminal
            .feed(format!("\x1b[?1049h\x1b]777;lx-cwd;{long_path}\x07").as_bytes());
        let _ = pane
            .terminal
            .feed(format!("\x1b]0;{lx_title}\x07").as_bytes());
    }
    let lx_top = render_top_row_logical(&lx_state, 48);
    let lx_rendered = extract_left_title(&lx_top);
    assert!(
        lx_rendered.width() >= MIN_TITLE_WIDTH_WITH_PATH,
        "lx title width {} below {MIN_TITLE_WIDTH_WITH_PATH}: {lx_top:?}",
        lx_rendered.width()
    );
    assert!(
        lx_rendered.contains('…'),
        "expected title ellipsis: {lx_top:?}"
    );
    let lx_right = lx_top
        .trim_end_matches('┐')
        .rsplit('─')
        .next()
        .expect("right path segment");
    assert!(
        lx_right.contains('…'),
        "expected middle ellipsis: {lx_top:?}"
    );
    assert!(
        lx_right.starts_with("/…/") && lx_right.ends_with("subproject"),
        "compact_path_middle must collapse middle segments first: {lx_right:?}"
    );
    assert!(
        lx_right.width() <= PREFERRED_PATH_WIDTH,
        "right path width {} exceeded {PREFERRED_PATH_WIDTH}: {lx_right:?}",
        lx_right.width()
    );

    let claude_title = "claude · Implementing feature across multiple modules in workspace";
    let mut claude_state = AppState::demo();
    claude_state.workspaces[0].cwd = Some(PathBuf::from(long_path));
    let claude_id = claude_state.active_tab().layout.focus();
    if let Some(pane) = claude_state.pane_mut_anywhere(claude_id) {
        pane.cwd = Some(PathBuf::from(long_path));
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        let _ = pane
            .terminal
            .feed(format!("\x1b]0;{claude_title}\x07").as_bytes());
    }
    let claude_top = render_top_row_logical(&claude_state, 48);
    let claude_rendered = extract_left_title(&claude_top);
    assert!(
        claude_rendered.width() >= MIN_TITLE_WIDTH_WITH_PATH,
        "claude title width {} below {MIN_TITLE_WIDTH_WITH_PATH}: {claude_top:?}",
        claude_rendered.width()
    );
    assert!(
        claude_rendered.contains('…'),
        "expected ellipsis: {claude_top:?}"
    );
    let claude_right = claude_top
        .trim_end_matches('┐')
        .rsplit('─')
        .next()
        .expect("right path segment");
    assert!(
        claude_right.starts_with("/…/")
            && claude_right.contains('…')
            && claude_right.ends_with("subproject"),
        "claude path must collapse middle segments: {claude_right:?}"
    );
}

#[test]
fn top_border_budgets_cover_wide_medium_and_narrow_boundaries() {
    // 宽窗格：右侧路径封顶 MAX_PATH_WIDTH (36)，确保留出足够顶边框呼吸线。
    assert_eq!(top_border_budgets(98, 20, 60), (20, 36));
    // 左右超宽：标题封顶 36，路径封顶 36。
    assert_eq!(top_border_budgets(98, 60, 70), (36, 36));
    // 中等窗格（48 列 → available 46）：路径争取 28，标题占余量 17 >= 12。
    assert_eq!(top_border_budgets(46, 50, 45), (17, 28));
    // 紧边界：标题保底 12，路径拿 6（12 + 1 + 6 = 19）。
    assert_eq!(top_border_budgets(19, 30, 20), (12, 6));
    // 极端窄宽（available = 18 < 12 + 1 + 6）：隐藏路径，标题拿满。
    assert_eq!(top_border_budgets(18, 30, 20), (18, 0));
}

#[test]
fn wide_pane_caps_long_worktree_path_and_keeps_breathing_dashes() {
    let Some(home) = crate::platform::home_dir() else {
        return;
    };
    let worktree =
        home.join("projects/agent/lx-tui/.worktrees/lx-hook-tools-write-cwd-and-panel-path");
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(worktree.clone());
    let id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(worktree.clone());
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Working,
            title: Some("lx-native · 询问物品身份".into()),
        });
        let _ = pane
            .terminal
            .feed("\x1b]0;lx-native · 询问物品身份\x07".as_bytes());
        let _ = pane
            .terminal
            .feed(format!("\x1b[?1049h\x1b]777;lx-cwd;{}\x07", worktree.display()).as_bytes());
    }
    let top = render_top_row_logical(&state, 96);
    let right = top
        .trim_end_matches('┐')
        .rsplit('─')
        .next()
        .expect("right path");
    assert!(
        right.width() <= MAX_PATH_WIDTH,
        "path must cap at {MAX_PATH_WIDTH}: {top:?}"
    );
    assert!(
        right.starts_with("~/…/lx-hook-tools") && right.ends_with("panel-path"),
        "must collapse prefix and keep leaf directory: {right:?}"
    );
    assert!(
        top.contains("────────────────────"),
        "wide pane must keep generous border line between title and path: {top:?}"
    );
}

#[test]
fn home_prefix_in_pane_path_is_abbreviated_to_tilde() {
    let Some(home) = crate::platform::home_dir() else {
        return;
    };
    let target = home.join("projects/lx-tui");
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(target.clone());
    let id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(target);
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
    }
    let top = render_top_row(&state, 60);
    assert!(top.ends_with("─~/projects/lx-tui┐"), "{top:?}");
}

#[test]
fn remote_connected_pane_renders_ssh_title_and_hides_local_agent_path() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/local-ws"));
    let id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(PathBuf::from("/tmp/local-ws"));
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
        pane.remote = Some(crate::app::state::PaneRemoteState {
            host_id: "remote-1".into(),
            display_target: "ubuntu@192.168.1.20".into(),
            status: crate::app::state::PaneRemoteStatus::Connected,
            remote_cwd: None,
        });
    }
    let top = render_top_row(&state, 60);
    assert!(top.contains("SSH ubuntu@192.168.1.20"), "{top:?}");
    assert!(
        !top.contains("/tmp/local-ws"),
        "remote pane must hide local workspace path: {top:?}"
    );
}

#[test]
fn remote_pane_top_border_colors_connected_connecting_and_disconnected() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();

    // Connecting: 黄色 SSH + (connecting…)
    state.pane_mut_anywhere(id).expect("pane").remote = Some(crate::app::state::PaneRemoteState {
        host_id: "h1".into(),
        display_target: "root@10.0.0.1".into(),
        status: PaneRemoteStatus::Connecting { connect_id: 1 },
        remote_cwd: None,
    });
    let top = render_top_row(&state, 60);
    assert!(top.contains("SSH root@10.0.0.1 (connecting…)"), "{top:?}");
    let buf = render_pane_buffer(&state, 60);
    assert_eq!(buf[(2, 0)].fg, Color::Rgb(0xde, 0xb0, 0x52));

    // Disconnected: 红色 SSH + (disconnected)
    state.pane_mut_anywhere(id).expect("pane").remote = Some(crate::app::state::PaneRemoteState {
        host_id: "h1".into(),
        display_target: "root@10.0.0.1".into(),
        status: PaneRemoteStatus::Disconnected { reason: None },
        remote_cwd: None,
    });
    let top = render_top_row(&state, 60);
    assert!(top.contains("SSH root@10.0.0.1 (disconnected)"), "{top:?}");
    let buf = render_pane_buffer(&state, 60);
    assert_eq!(buf[(2, 0)].fg, Color::Rgb(0xd9, 0x6b, 0x6b));
}

#[test]
fn remote_connected_pane_renders_live_remote_cwd_replacing_conhost_title() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(id).expect("pane");
        pane.terminal
            .feed("\x1b]0;管理员: C:\\WINDOWS\\system32\\conhost.exe\x07".as_bytes());
        pane.remote = Some(crate::app::state::PaneRemoteState {
            host_id: "win-1".into(),
            display_target: "win-box".into(),
            status: PaneRemoteStatus::Connected,
            remote_cwd: Some("D:/project/my-app".into()),
        });
    }
    let top = render_top_row(&state, 64);
    assert!(top.contains("SSH win-box"), "{top:?}");
    assert!(top.contains("D:/project/my-app"), "{top:?}");
    assert!(
        !top.contains("conhost.exe"),
        "live remote_cwd must replace Windows conhost.exe title: {top:?}"
    );

    // 窄屏时中间省略路径并保持左侧 SSH win-box 完整。
    state.pane_mut_anywhere(id).expect("pane").remote = Some(crate::app::state::PaneRemoteState {
        host_id: "win-1".into(),
        display_target: "win-box".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: Some("D:/very/deep/nested/workspace/my-app".into()),
    });
    let narrow_top = render_top_row(&state, 36);
    assert!(narrow_top.contains("SSH win-box"), "{narrow_top:?}");
    assert!(narrow_top.contains('…'), "{narrow_top:?}");
    assert!(narrow_top.contains("my-app"), "{narrow_top:?}");

    // remote_cwd 为 None 时回退原 OSC 0 标题。
    state.pane_mut_anywhere(id).expect("pane").remote = Some(crate::app::state::PaneRemoteState {
        host_id: "lin-1".into(),
        display_target: "ubuntu@10.0.0.1".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: None,
    });
    state
        .pane_mut_anywhere(id)
        .expect("pane")
        .terminal
        .feed(b"\x1b]0;bash\x07");
    let fallback_top = render_top_row(&state, 60);
    assert!(
        fallback_top.contains("SSH ubuntu@10.0.0.1 · bash"),
        "{fallback_top:?}"
    );
}

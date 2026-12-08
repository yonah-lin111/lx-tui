use super::*;
use crate::app::state::SlashCommand;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

#[test]
fn slash_exit_and_quit_are_available_and_quit_the_window() {
    assert!(SlashCommand::ALL.contains(&SlashCommand::Exit));
    assert_eq!(SlashCommand::Exit.name(), "exit");
    assert!(SlashCommand::Exit.aliases().contains(&"quit"));
    assert!(
        crate::app::state::SlashPanel::commands_matching("/quit").contains(&SlashCommand::Exit),
        "/quit 别名必须能命中 /exit"
    );

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("standalone pane");
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/exit".into();
    assert!(crate::app::update::apply_slash_command(
        &mut state,
        pane,
        SlashCommand::Exit
    ));
    assert!(state.should_quit, "/exit 退出独立窗口");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "",
        "退出前清空输入"
    );
}

#[test]
fn ctrl_d_quits_only_when_idle_and_empty() {
    let mut state = AppState::standalone_lx();
    assert!(handle_quit_key(key(KeyCode::Char('d')), &mut state));
    assert!(state.should_quit);

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "draft".into();
    assert!(
        !handle_quit_key(key(KeyCode::Char('d')), &mut state),
        "非空输入时 Ctrl+D 保持原语义"
    );
    assert!(!state.should_quit);
}

#[test]
fn ctrl_c_arms_then_quits_within_the_window() {
    let mut state = AppState::standalone_lx();
    assert!(handle_quit_key(key(KeyCode::Char('c')), &mut state));
    assert!(!state.should_quit, "第一次 Ctrl+C 只待命");
    assert!(state.lx_quit_armed_at.is_some());
    assert!(
        state
            .standalone_pane_id()
            .and_then(|pane| state.pane_anywhere(pane))
            .is_some_and(|pane| pane.lx.toast.is_some()),
        "待命提示写在 lx 窗格内"
    );

    assert!(handle_quit_key(key(KeyCode::Char('c')), &mut state));
    assert!(state.should_quit, "窗口内第二次 Ctrl+C 退出");
}

#[test]
fn ctrl_c_with_selection_or_draft_is_not_swallowed() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "draft".into();
    assert!(!handle_quit_key(key(KeyCode::Char('c')), &mut state));
    assert!(!state.should_quit);
}

#[test]
fn ctrl_q_quits_directly() {
    let mut state = AppState::standalone_lx();
    assert!(handle_quit_key(key(KeyCode::Char('q')), &mut state));
    assert!(state.should_quit);
}

#[test]
fn title_uses_selected_lx_mode_and_strips_control_characters() {
    use crate::app::state::{AiWebSite, LxEntry};

    assert_eq!(
        sanitize_title("Fix \u{1b}]0;evil\u{7} auth"),
        "Fix ]0;evil auth"
    );

    let mut state = AppState::standalone_lx();
    assert_eq!(desired_title(&state), "lx-native");

    let pane = state.standalone_pane_id().expect("pane");
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Hybrid;
    assert_eq!(desired_title(&state), "lx-hybrid");

    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Automation;
    assert_eq!(desired_title(&state), "lx-automation:main");

    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.openclaw.selected_agent = "lily".into();
        target.lx.chat.set_session_title(Some("Daily brief".into()));
    }
    assert_eq!(desired_title(&state), "lx-automation:lily · Daily brief");

    state
        .openclaw_config
        .gateways
        .push(crate::config::openclaw::OpenClawGatewayProfile {
            id: "lab-mac".into(),
            name: "Lab Mac mini".into(),
            enabled: true,
            gateway_url: "ws://192.168.1.50:18789".into(),
            auth_token: "tok".into(),
            device_token: String::new(),
            default_agent: "coder".into(),
            allow_empty_token: false,
        });
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.openclaw.selected_gateway = "lab-mac".into();
        target.lx.openclaw.selected_agent = "coder".into();
    }
    assert_eq!(
        desired_title(&state),
        "lx-automation:Lab Mac mini/coder · Daily brief"
    );

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .set_session_title(None);

    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.entry = LxEntry::AiWeb;
        target.lx.ai_web_site = AiWebSite::Deepseek;
        target.lx.chat.set_session_title(Some("Auth flow".into()));
    }
    assert_eq!(desired_title(&state), "lx-web-deepseek · Auth flow");

    state.pane_mut_anywhere(pane).expect("pane").lx.ai_web_site = AiWebSite::Gemini;
    assert_eq!(desired_title(&state), "lx-web-gemini · Auth flow");

    state.pane_mut_anywhere(pane).expect("pane").lx.ai_web_site = AiWebSite::Grok;
    assert_eq!(desired_title(&state), "lx-web-grok · Auth flow");
}

#[test]
fn streaming_or_overlay_blocks_idle_quit() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .status
        .streaming = true;
    assert!(!can_idle_quit(&state), "流式生成中不得被 Ctrl+D/C 误退");

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .status
        .streaming = false;
    state.overlay = Some(crate::app::overlay::Overlay::Menu(
        crate::app::overlay::Menu {
            anchor: (1, 1),
            target: crate::app::overlay::OverlayTarget::AgentsBlank { workspace: 0 },
            commands: vec![crate::app::overlay::MenuCommand::NewAgent],
            selected: 0,
            confirming: false,
            scroll: None,
        },
    ));
    assert!(!can_idle_quit(&state), "浮层打开时不得退出");
}

#[test]
fn ctrl_c_in_session_panel_copies_session_id_instead_of_arming_quit() {
    use crate::app::state::SlashPanel;
    use crate::app::state::lx::slash::{HistoryEntry, HistoryPanel, PanelWindow};
    use ratatui::layout::Rect;

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state.pane_mut_anywhere(pane).expect("pane").lx.slash =
        Some(SlashPanel::History(Box::new(HistoryPanel {
            entries: vec![HistoryEntry {
                session_id: "sess-copy-123".into(),
                title: "Latest session".into(),
                status: "active".into(),
                entry_mode: Some("native".into()),
                updated_at_ms: 1_000,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            }],
            loading: false,
            current: Some(0),
            now_ms: 2_000,
            filter: String::new(),
            filtered: vec![0],
            window: PanelWindow::new(0),
        })));
    assert!(
        !can_idle_quit(&state),
        "/session 面板打开时不得触发空闲 Ctrl+C 退出"
    );

    let screen = Rect::new(0, 0, 80, 24);
    let geometry = session::Geometry {
        screen,
        rects: vec![(pane, screen)],
        view: ui::standalone::view(screen),
    };
    let config = Config::default();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(key(KeyCode::Char('c'))),
        &mut state,
        &geometry,
        &config,
        &mut cache,
        &mut dirty,
    );

    assert!(dirty);
    assert!(!state.should_quit);
    assert!(
        state.lx_quit_armed_at.is_none(),
        "/session 中按 Ctrl+C 不得进入退出待命"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.toast.is_none()),
        "/session 中按 Ctrl+C 不得弹出退出提示"
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::CopyToClipboard { text, anchor }
                if text == "sess-copy-123" && *anchor == Some(pane)
        )),
        "应发出复制 session id 的 Effect: {:?}",
        state.effects
    );
}

#[test]
fn non_quit_key_disarms_pending_ctrl_c_quit_and_panels_block_idle_quit() {
    use crate::app::markdown::{BlockPanel, BlockTrigger, BlockTriggerKind, block_commands};

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");

    // 1. 第一次 Ctrl+C 待命后，输入其他按键会撤回待命状态。
    let screen = Rect::new(0, 0, 80, 24);
    let geometry = session::Geometry {
        screen,
        rects: vec![(pane, screen)],
        view: ui::standalone::view(screen),
    };
    let config = Config::default();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(key(KeyCode::Char('c'))),
        &mut state,
        &geometry,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.lx_quit_armed_at.is_some());
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
        &mut state,
        &geometry,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.lx_quit_armed_at.is_none(),
        "非退出键应撤回 Ctrl+C 待命"
    );

    // 2. `@` / 块面板打开时同样阻止空闲 Ctrl+C 退出。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .input
        .clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.panel = Some(BlockPanel::new(
        BlockTrigger {
            from: 0,
            to: 1,
            kind: BlockTriggerKind::Heading,
        },
        block_commands(BlockTriggerKind::Heading),
        0,
    ));
    assert!(!can_idle_quit(&state));
}

#[test]
fn right_click_in_standalone_lx_does_not_open_pane_menu() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    let screen = Rect::new(0, 0, 80, 24);
    let geometry = session::Geometry {
        screen,
        rects: vec![(pane, screen)],
        view: ui::standalone::view(screen),
    };
    let config = Config::default();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: 20,
            row: 10,
            modifiers: KeyModifiers::NONE,
        }),
        &mut state,
        &geometry,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.overlay.is_none(),
        "独立 lx 窗口右键不得弹出工作区窗格菜单"
    );
    assert!(state.prompt_collapsed);
}

#[test]
fn ctrl_c_repeat_does_not_confirm_quit_and_whitespace_or_rewind_blocks_idle_quit() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");

    // 1. 按住 Ctrl+C 产生的 Repeat 事件不得误触发第二次确认退出。
    assert!(handle_quit_key(key(KeyCode::Char('c')), &mut state));
    assert!(!state.should_quit);
    assert!(state.lx_quit_armed_at.is_some());

    let repeat = KeyEvent {
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        kind: KeyEventKind::Repeat,
        state: crossterm::event::KeyEventState::NONE,
    };
    assert!(!handle_quit_key(repeat, &mut state));
    assert!(!state.should_quit, "Repeat 不得直接确认退出");

    // 2. 纯空白草稿不得视为“空输入”，应交给编辑快捷键清空而非退出。
    state.lx_quit_armed_at = None;
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "   \n".into();
    assert!(!can_idle_quit(&state));

    // 3. rewind 选中态同样阻止空闲退出。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .input
        .clear();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected = Some(crate::app::state::lx::rewind::RewindTarget {
        session_id: "sess-1".into(),
        user_message_id: "msg-1".into(),
        expected_revision: 1,
        pane,
        input_at_open: String::new(),
        user_text: "hello".into(),
        kind: crate::app::state::lx::rewind::RewindTargetKind::Turn,
    });
    assert!(!can_idle_quit(&state));
}

#[test]
fn desired_right_click_zone_tracks_selection_chips_and_overlay() {
    use crate::app::paste::encode_pasted_text;

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("standalone pane");
    let screen = Rect::new(0, 0, 80, 24);
    update::resize_standalone_lx(&mut state, screen);

    // 1. 空闲输入：无需拦截右键。
    assert_eq!(desired_right_click_zone(&state, screen), None);

    // 2. 输入普通文本并建可折叠选区：返回输入框文本区矩形。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .insert_str("hello world");
    let geom = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::input_geom(screen, lx).expect("input geom")
    };
    let (ox, oy) = geom.text_origin();
    let (r0, c0) = geom.cell(ox + 6, oy);
    let (r1, c1) = geom.cell(ox + 11, oy);
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.begin_text_selection(r0, c0);
        lx.drag_text_selection(r1, c1);
    }
    assert_eq!(desired_right_click_zone(&state, screen), Some(geom.rect()));

    // 3. 清除选区但在 Shell 模式下即使有选区也不可折叠：返回 None。
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.clear();
        lx.insert_str("!ls -la");
        let (sr0, sc0) = geom.cell(ox, oy);
        let (sr1, sc1) = geom.cell(ox + 3, oy);
        lx.begin_text_selection(sr0, sc0);
        lx.drag_text_selection(sr1, sc1);
    }
    assert_eq!(desired_right_click_zone(&state, screen), None);

    // 4. 存在 `[Pasted ...]` 芯片（无选区）：返回输入框文本区矩形。
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.clear();
        let tok = encode_pasted_text("line1\nline2");
        lx.insert_str(&format!("pre {tok}"));
    }
    let chip_geom = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::input_geom(screen, lx).expect("input geom")
    };
    assert_eq!(
        desired_right_click_zone(&state, screen),
        Some(chip_geom.rect())
    );

    // 5. 浮层打开时覆盖整屏，让右键切换/关闭子 lx 菜单。
    state.overlay = Some(crate::app::overlay::Overlay::Menu(
        crate::app::overlay::Menu {
            anchor: (1, 1),
            target: crate::app::overlay::OverlayTarget::AgentsBlank { workspace: 0 },
            commands: vec![crate::app::overlay::MenuCommand::NewAgent],
            selected: 0,
            confirming: false,
            scroll: None,
        },
    ));
    assert_eq!(desired_right_click_zone(&state, screen), Some(screen));
}

#[test]
fn desired_right_click_zone_uses_resolved_btw_composer_width() {
    use crate::app::paste::encode_pasted_text;

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("standalone pane");
    let screen = Rect::new(0, 0, 100, 30);
    update::resize_standalone_lx(&mut state, screen);
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.task = Some(crate::app::state::TaskPage {
            tab: crate::app::state::TaskTab::Btw,
            ..Default::default()
        });
        lx.btw.ensure_thread("qa-1");
        lx.btw.editing = true;
        lx.btw.qa_loaded = true;
        let tok = encode_pasted_text("line1\nline2");
        lx.with_active_editor(|ed| {
            ed.insert_str(&format!("pre {tok}"));
        });
    }
    let mut cache = ui::RenderCache::default();
    update::resolve_task_btw_visible(&mut state, &[(pane, screen)], &mut cache);
    let expected_geom = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::input_geom(screen, lx).expect("composer geom")
    };
    assert_eq!(
        desired_right_click_zone(&state, screen),
        Some(expected_geom.rect())
    );
}

#[test]
fn next_session_osc_sequence_tracks_transitions_without_redundant_none() {
    let mut last = None;
    // 初始无会话不发 `none`。
    assert_eq!(next_session_osc_sequence(&mut last, None), None);
    assert_eq!(next_session_osc_sequence(&mut last, Some("")), None);

    // 首次绑定发出 OSC 777;lx-session;<id>，同 ID 不重复发射。
    assert_eq!(
        next_session_osc_sequence(&mut last, Some("ses_1")).as_deref(),
        Some("\x1b]777;lx-session;ses_1\x07")
    );
    assert_eq!(next_session_osc_sequence(&mut last, Some("ses_1")), None);

    // 切换到另一个会话。
    assert_eq!(
        next_session_osc_sequence(&mut last, Some("ses_2")).as_deref(),
        Some("\x1b]777;lx-session;ses_2\x07")
    );

    // `/new` 回到无会话时发出 `none`；继续保持无会话不再重复发射。
    assert_eq!(
        next_session_osc_sequence(&mut last, None).as_deref(),
        Some("\x1b]777;lx-session;none\x07")
    );
    assert_eq!(next_session_osc_sequence(&mut last, None), None);
}

#[test]
fn restore_standalone_session_warns_inside_lx_pane_when_missing() {
    let mut state = AppState::standalone_lx();
    let persistence = Persistence::without_database();
    restore_standalone_session(&persistence, &mut state, "ses_missing");
    let pane = state.standalone_pane_id().expect("pane");
    let toast = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.toast.as_ref())
        .expect("lx pane toast");
    assert_eq!(toast.message, crate::ui::text::TOAST_LX_SESSION_NOT_FOUND);
    assert!(state.toast.is_none(), "feedback must stay inside lx pane");
}

#[test]
fn standalone_local_session_id_ignores_ai_web_and_automation_modes() {
    use crate::app::state::LxEntry;

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.entry = LxEntry::Native;
        p.lx.chat.session_id = Some("ses_native_1".into());
    }
    assert_eq!(standalone_local_session_id(&state), Some("ses_native_1"));

    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.entry = LxEntry::Hybrid;
        p.lx.chat.session_id = Some("ses_hybrid_1".into());
    }
    assert_eq!(standalone_local_session_id(&state), Some("ses_hybrid_1"));

    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.entry = LxEntry::AiWeb;
        p.lx.chat.session_id = Some("ai-web-ds-1".into());
    }
    assert_eq!(standalone_local_session_id(&state), None);

    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.entry = LxEntry::Automation;
        p.lx.chat.session_id = Some("openclaw:gw:main".into());
    }
    assert_eq!(standalone_local_session_id(&state), None);
}

#[test]
fn next_cwd_osc_sequence_deduplicates_switches_and_resets_with_none() {
    use std::path::Path;

    let mut last = None;
    // 初始无路径不发冗余 `none`。
    assert_eq!(next_cwd_osc_sequence(&mut last, None), None);
    assert_eq!(next_cwd_osc_sequence(&mut last, Some(Path::new(""))), None);
    assert_eq!(
        next_cwd_osc_sequence(&mut last, Some(Path::new("/bad\npath"))),
        None
    );
    let oversized = format!("/{}", "x".repeat(4096));
    assert_eq!(
        next_cwd_osc_sequence(&mut last, Some(Path::new(&oversized))),
        None
    );

    // 首次绑定路径发出 OSC 777;lx-cwd;<path>，重复同路径去重。
    assert_eq!(
        next_cwd_osc_sequence(&mut last, Some(Path::new("/repo/main"))).as_deref(),
        Some("\x1b]777;lx-cwd;/repo/main\x07")
    );
    assert_eq!(
        next_cwd_osc_sequence(&mut last, Some(Path::new("/repo/main"))),
        None
    );

    // 切换目录发射新序列。
    assert_eq!(
        next_cwd_osc_sequence(&mut last, Some(Path::new("/repo/.worktrees/feat"))).as_deref(),
        Some("\x1b]777;lx-cwd;/repo/.worktrees/feat\x07")
    );

    // 切入 AiWeb/Automation（传入 None）发出 `none`；继续传 None 不重复发射。
    assert_eq!(
        next_cwd_osc_sequence(&mut last, None).as_deref(),
        Some("\x1b]777;lx-cwd;none\x07")
    );
    assert_eq!(next_cwd_osc_sequence(&mut last, None), None);
}

#[test]
fn standalone_local_cwd_tracks_active_or_workspace_and_clears_for_remote_entries() {
    use crate::app::state::LxEntry;

    let mut state = AppState::standalone_lx();
    assert!(!state.nested_in_tui, "默认构造未标记嵌套状态");
    let pane = state.standalone_pane_id().expect("pane");
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/startup"));
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.cwd = Some(PathBuf::from("/repo/pane-fallback"));
        p.lx.entry = LxEntry::Native;
        p.lx.cwd_switch.active_cwd = None;
    }
    assert_eq!(
        standalone_local_cwd(&state),
        Some(PathBuf::from("/repo/startup"))
    );

    // 切目录后优先取 active_cwd。
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.cwd_switch.active_cwd = Some(PathBuf::from("/repo/switched"));
    }
    assert_eq!(
        standalone_local_cwd(&state),
        Some(PathBuf::from("/repo/switched"))
    );

    // Hybrid 同样同步本地 cwd。
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Hybrid;
    assert_eq!(
        standalone_local_cwd(&state),
        Some(PathBuf::from("/repo/switched"))
    );

    // 切入 AiWeb / Automation 必须返回 None，以便发射 `none` 清空外层显示。
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::AiWeb;
    assert_eq!(standalone_local_cwd(&state), None);

    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Automation;
    assert_eq!(standalone_local_cwd(&state), None);
}

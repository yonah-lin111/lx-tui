use std::path::PathBuf;

use ratatui::layout::Rect;

use super::*;
use crate::app::state::AppState;
use crate::app::update;
use crate::detect::AgentState;
use crate::ui;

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

#[test]
fn next_state_osc_sequence_deduplicates_and_encodes_all_states() {
    let mut last = None;
    assert_eq!(next_state_osc_sequence(&mut last, None), None);

    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Idle)).as_deref(),
        Some("\x1b]777;lx-state;idle\x07")
    );
    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Idle)),
        None
    );

    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Working)).as_deref(),
        Some("\x1b]777;lx-state;working\x07")
    );
    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Working)),
        None
    );

    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Blocked)).as_deref(),
        Some("\x1b]777;lx-state;blocked\x07")
    );
    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Blocked)),
        None
    );

    assert_eq!(
        next_state_osc_sequence(&mut last, Some(AgentState::Unknown)).as_deref(),
        Some("\x1b]777;lx-state;idle\x07")
    );
}

#[test]
fn standalone_agent_state_keeps_working_when_task_panel_is_open() {
    use crate::app::state::TaskPage;

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    let mut last = None;
    assert_eq!(standalone_agent_state(&state), Some(AgentState::Idle));

    // 核心场景：主 Agent 正在流式输出且打开了后台任务管理面板（主聊天 loading 被隐藏）。
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.chat.status.streaming = true;
        p.lx.task = Some(TaskPage::default());
    }
    let current = standalone_agent_state(&state);
    assert_eq!(current, Some(AgentState::Working));
    assert_eq!(
        next_state_osc_sequence(&mut last, current).as_deref(),
        Some("\x1b]777;lx-state;working\x07")
    );

    // 后台任务数与阻塞子 agent 也直接映射到对应 OSC 状态。
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.chat.status.streaming = false;
        p.lx.background_tasks = 1;
    }
    assert_eq!(
        next_state_osc_sequence(&mut last, standalone_agent_state(&state)).as_deref(),
        None,
        "仍为 Working 时不重复发射"
    );

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .status
        .blocked_subagents = 1;
    assert_eq!(
        next_state_osc_sequence(&mut last, standalone_agent_state(&state)).as_deref(),
        Some("\x1b]777;lx-state;blocked\x07")
    );
}

#[test]
fn osc_sync_functions_all_respect_state_nested_in_tui_flag() {
    let mut state = AppState::standalone_lx();
    state.nested_in_tui = false;
    let pane = state.standalone_pane_id().expect("pane");
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.chat.session_id = Some("ses_1".into());
        p.lx.cwd_switch.active_cwd = Some(PathBuf::from("/repo/wt"));
        p.lx.chat.status.streaming = true;
    }
    let mut last_rc = None;
    let mut last_session = None;
    let mut last_cwd = None;
    let mut last_state = None;
    let screen = Rect::new(0, 0, 80, 24);

    let mut cache = crate::ui::RenderCache::default();
    sync_right_click_zone(&mut last_rc, &state, screen, &mut cache);
    sync_session_osc(&mut last_session, &state);
    sync_cwd_osc(&mut last_cwd, &state);
    sync_state_osc(&mut last_state, &state);
    reset_right_click_zone(false);
    reset_cwd_osc(false);
    reset_state_osc(false);

    assert_eq!(last_rc, None);
    assert_eq!(last_session, None);
    assert_eq!(last_cwd, None);
    assert_eq!(last_state, None);
}

#[test]
fn next_open_workspace_osc_sequence_validates_paths_and_sync_consumes_pending() {
    use std::path::Path;

    assert_eq!(next_open_workspace_osc_sequence(None), None);
    assert_eq!(
        next_open_workspace_osc_sequence(Some(Path::new("relative/ws"))),
        None
    );
    assert_eq!(
        next_open_workspace_osc_sequence(Some(Path::new("/bad\npath"))),
        None
    );
    let oversized = format!("/{}", "a".repeat(4096));
    assert_eq!(
        next_open_workspace_osc_sequence(Some(Path::new(&oversized))),
        None
    );
    assert_eq!(
        next_open_workspace_osc_sequence(Some(Path::new("/Users/alice/ws-b"))).as_deref(),
        Some("\x1b]777;lx-open-workspace;/Users/alice/ws-b\x07")
    );

    let mut state = AppState::standalone_lx();
    state.nested_in_tui = false;
    state.pending_open_workspace_osc = Some(PathBuf::from("/Users/alice/ws-b"));
    sync_open_workspace_osc(&mut state);
    assert_eq!(state.pending_open_workspace_osc, None);
}

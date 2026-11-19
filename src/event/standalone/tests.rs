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
    assert_eq!(desired_title(&state), "lx-automation");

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
        },
    ));
    assert!(!can_idle_quit(&state), "浮层打开时不得退出");
}

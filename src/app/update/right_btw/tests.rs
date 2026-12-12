use crate::app::effects::Effect;
use crate::app::state::pane::AgentSessionBinding;
use crate::app::state::right_btw::RightBtwMode;
use crate::app::state::{AppState, PaneView};
use crate::chat::btw::external_reader::ContextOrigin;
use crate::detect::AgentKind;

use super::*;

#[test]
fn resolves_lx_and_external_agent_targets_and_honors_pin() {
    let mut state = AppState::demo();
    {
        let pane = state.active_pane_mut().expect("pane");
        pane.view = PaneView::Terminal;
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: crate::detect::AgentState::Idle,
            title: None,
        });
        pane.set_agent_session(
            AgentKind::Claude,
            Some(AgentSessionBinding {
                session_id: "ses_claude_8f2a9911".to_string(),
                title: Some("Auth refactor".to_string()),
                manual: false,
            }),
        );
    }

    assert!(sync_target(&mut state));
    let target = state.right_btw.effective_target().expect("target");
    assert_eq!(target.kind, Some(AgentKind::Claude));
    assert_eq!(target.origin, ContextOrigin::Native);
    assert!(target.display_label.starts_with("claude · "));

    // Pin 锁定后即使切回 Lx 窗格，生效目标仍保持 Claude。
    assert!(toggle_pin(&mut state));
    assert!(state.right_btw.is_pinned());
    {
        let pane = state.active_pane_mut().expect("pane");
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_lx_1".to_string());
    }
    sync_target(&mut state);
    assert_eq!(
        state.right_btw.effective_target().unwrap().kind,
        Some(AgentKind::Claude)
    );

    // 取消 Pin 后立刻切回跟随 Lx。
    assert!(toggle_pin(&mut state));
    assert_eq!(
        state.right_btw.effective_target().unwrap().kind,
        Some(AgentKind::Lx)
    );
}

#[test]
fn submit_question_emits_effect_and_toggles_list_mode() {
    let mut state = AppState::demo();
    state.right_btw.composer = crate::app::overlay::TextInput::new("Why modify router.rs?");
    let eff = submit_question(&mut state).expect("SendGlobalBtw effect");
    assert!(matches!(eff, Effect::SendGlobalBtw { .. }));
    assert!(state.right_btw.streaming);
    assert_eq!(state.right_btw.messages.len(), 2);

    // 流式期间重复提交被拦截。
    state.right_btw.composer = crate::app::overlay::TextInput::new("duplicate");
    assert!(submit_question(&mut state).is_none());

    // 切到 List 模式产出加载历史 Effect。
    let list_eff = toggle_mode(&mut state);
    assert_eq!(state.right_btw.mode, RightBtwMode::List);
    assert!(matches!(
        list_eff,
        Some(Effect::LoadGlobalBtwHistory { .. })
    ));
}

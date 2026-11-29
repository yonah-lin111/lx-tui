use super::*;
use crate::app::state::{AgentSessionBinding, AgentTitleOverride};
use crate::app::update;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn exited_retained_agent_renders_muted_original_agent_name_and_title_priority() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        }),
    );
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride::custom("Auth Flow")),
        );
        p.set_agent_session(
            AgentKind::Claude,
            Some(AgentSessionBinding {
                session_id: "ses_c1".into(),
                title: Some("Session fallback".into()),
                manual: false,
            }),
        );
    }

    let line1_running = agent_item_line(&state, 0, 0);
    assert!(line1_running.contains("● claude"), "{line1_running:?}");
    assert!(line1_running.contains("[T1 P1]"), "{line1_running:?}");

    // Agent exits -> first line keeps muted original agent name (`○ claude`), line 2 keeps custom title over session title.
    assert!(update::update_pane_agent(&mut state, pane, None));
    let items = agent_items(&state);
    assert_eq!(items.len(), 1);
    assert!(items[0].exited);
    assert_eq!(state.agent_entry_count(), 1);

    let view = view_for(&state);
    let sections =
        layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("agents section");
    assert_eq!(
        agent_item_index_at(&view, &state, sections.agents.x + 2, sections.agents.y),
        Some(0),
        "retained exited agent must remain hit-testable via agent_entry_count()"
    );
    assert_eq!(
        crate::ui::agent_target_at(&view, &state, sections.agents.x + 2, sections.agents.y),
        Some(pane)
    );

    let line1_exited = agent_item_line(&state, 0, 0);
    let line2_exited = agent_item_line(&state, 0, 1);
    assert!(
        line1_exited.contains(&format!("{} claude", text::AGENT_STATUS_RING)),
        "exited agent item shows muted original agent name on line 1: {line1_exited:?}"
    );
    assert!(line1_exited.contains("[T1 P1]"), "{line1_exited:?}");
    assert!(line2_exited.contains("└─ Auth Flow"), "{line2_exited:?}");

    let buf = render_buffer(&state);
    let label_x = line1_exited[..line1_exited.find("claude").expect("label col")]
        .chars()
        .count() as u16;
    assert!(
        buf[(label_x, sections.agents.y)]
            .modifier
            .contains(Modifier::DIM),
        "exited agent label uses muted style"
    );

    // Removing custom title falls back to muted bound session title on line 2.
    update::remove_agent_title(&mut state, 0, 0, pane, AgentKind::Claude);
    let line2_session = agent_item_line(&state, 0, 1);
    assert!(
        line2_session.contains("└─ Session fallback"),
        "expected session title fallback: {line2_session:?}"
    );

    // Launching a new agent in the same pane restores live agent label on line 1.
    assert!(update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        }),
    ));
    let line1_relaunched = agent_item_line(&state, 0, 0);
    assert!(line1_relaunched.contains("● codex"), "{line1_relaunched:?}");
}

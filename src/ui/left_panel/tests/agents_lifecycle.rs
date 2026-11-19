use super::*;
use crate::app::state::AgentTitleOverride;
use crate::app::update;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn exited_retained_agent_renders_fallback_label_instead_of_agent_name_on_first_line() {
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
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            SidebarAgentKind::Terminal(AgentKind::Claude),
            Some(AgentTitleOverride::custom("Auth Flow")),
        );

    let line1_running = agent_item_line(&state, 0, 0);
    assert!(line1_running.contains("● claude"), "{line1_running:?}");
    assert!(line1_running.contains("[T1 P1]"), "{line1_running:?}");

    // Agent exits -> first line shows fallback label ("exited"), NOT "claude", while line 2 keeps title.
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
        Some((pane, crate::app::state::PaneView::Terminal))
    );

    let line1_exited = agent_item_line(&state, 0, 0);
    let line2_exited = agent_item_line(&state, 0, 1);
    assert!(
        line1_exited.contains(&format!(
            "{} {}",
            text::AGENT_STATUS_RING,
            text::AGENT_EXITED_LABEL
        )),
        "{line1_exited:?}"
    );
    assert!(
        !line1_exited.contains("claude"),
        "exited agent item must not show old agent name on line 1: {line1_exited:?}"
    );
    assert!(line1_exited.contains("[T1 P1]"), "{line1_exited:?}");
    assert!(line2_exited.contains("└─ Auth Flow"), "{line2_exited:?}");

    let buf = render_buffer(&state);
    let label_x = line1_exited[..line1_exited
        .find(text::AGENT_EXITED_LABEL)
        .expect("label col")]
        .chars()
        .count() as u16;
    assert!(
        buf[(label_x, sections.agents.y)]
            .modifier
            .contains(Modifier::DIM),
        "fallback label uses muted style"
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
    assert!(!line1_relaunched.contains(text::AGENT_EXITED_LABEL));
}

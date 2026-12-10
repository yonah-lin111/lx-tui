use std::collections::{HashMap, HashSet};

use super::{PaneProbeInput, match_workspace_sessions};
use crate::agent_session::AgentSessionSummary;
use crate::detect::AgentKind;
use crate::tiling::PaneId;

fn probe(kind: AgentKind, pane_id: PaneId) -> PaneProbeInput {
    PaneProbeInput {
        pane_id,
        kind,
        pid: Some(1001),
        argv: vec![],
        osc_title: None,
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }
}

#[test]
fn claude_pid_switch_to_untitled_session_does_not_inherit_previous_title() {
    let pane_id = PaneId::alloc();
    let mut input = probe(AgentKind::Claude, pane_id);
    input.current_session_id = Some("ses_old".into());
    input.current_title = Some("Old Claude Title".into());

    let sessions = vec![
        AgentSessionSummary {
            id: "ses_old".into(),
            title: Some("Old Claude Title".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_new".into(),
            title: None,
            updated_at_ms: 2000,
            viewed_at_ms: None,
        },
    ];
    let mut claude_pids = HashMap::new();
    claude_pids.insert(1001, "ses_new".to_string());
    let mut ts = Some(2000);

    let updates =
        match_workspace_sessions(&[input], &sessions, &claude_pids, &HashSet::new(), &mut ts);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_new"));
    assert_eq!(
        updates[0].title, None,
        "switching to a new untitled Claude session must not inherit old title"
    );
}

#[test]
fn argv_switch_to_untitled_session_does_not_inherit_previous_title() {
    let pane_id = PaneId::alloc();
    let mut input = probe(AgentKind::OpenCode, pane_id);
    input.argv = vec!["opencode".into(), "-s".into(), "ses_new".into()];
    input.current_session_id = Some("ses_old".into());
    input.current_title = Some("Previous Title".into());

    let sessions = vec![AgentSessionSummary {
        id: "ses_new".into(),
        title: None,
        updated_at_ms: 2000,
        viewed_at_ms: None,
    }];
    let mut ts = Some(2000);

    let updates = match_workspace_sessions(
        &[input],
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts,
    );
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_new"));
    assert_eq!(updates[0].title, None);
}

#[test]
fn external_agent_osc_reset_to_default_emits_unbind_for_all_external_kinds() {
    for (kind, default_osc) in [
        (AgentKind::OpenCode, "OpenCode"),
        (AgentKind::Codex, "Codex"),
        (AgentKind::Claude, "✳ Claude Code"),
        (AgentKind::Antigravity, "Antigravity"),
    ] {
        let pane_id = PaneId::alloc();
        let mut input = probe(kind, pane_id);
        input.osc_title = Some(default_osc.into());
        input.osc_reset_to_default = true;
        input.current_session_id = Some("ses_prev".into());
        input.current_title = Some("Previous Session".into());
        input.manual = true;

        let mut ts = Some(2000);
        let updates =
            match_workspace_sessions(&[input], &[], &HashMap::new(), &HashSet::new(), &mut ts);
        assert_eq!(updates.len(), 1, "kind {kind:?} should emit unbind update");
        assert_eq!(updates[0].session_id, None);
        assert_eq!(updates[0].title, None);
    }
}

#[test]
fn default_osc_without_reset_edge_does_not_unbind_existing_session() {
    let pane_id = PaneId::alloc();
    let mut input = probe(AgentKind::Codex, pane_id);
    input.osc_title = Some("Codex".into());
    input.osc_reset_to_default = false;
    input.current_session_id = Some("ses_prev".into());
    input.current_title = Some("Keep Me".into());

    let mut ts = Some(2000);
    let updates =
        match_workspace_sessions(&[input], &[], &HashMap::new(), &HashSet::new(), &mut ts);
    assert!(
        updates.is_empty(),
        "pane that never transitioned from concrete OSC title must not unbind"
    );
}

#[test]
fn claude_pid_switch_takes_precedence_over_osc_reset_edge() {
    let pane_id = PaneId::alloc();
    let mut input = probe(AgentKind::Claude, pane_id);
    input.osc_title = Some("Claude Code".into());
    input.osc_reset_to_default = true;
    input.current_session_id = Some("ses_old".into());
    input.current_title = Some("Old Title".into());

    let mut claude_pids = HashMap::new();
    claude_pids.insert(1001, "ses_fresh".to_string());
    let mut ts = Some(2000);

    let updates = match_workspace_sessions(&[input], &[], &claude_pids, &HashSet::new(), &mut ts);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_fresh"));
    assert_eq!(updates[0].title, None);
}

#[test]
fn normalize_osc_title_strips_full_braille_spinner_range_for_claude() {
    use super::normalize_osc_title;

    assert_eq!(
        normalize_osc_title(AgentKind::Claude, "⠁ Claude Code"),
        None
    );
    assert_eq!(normalize_osc_title(AgentKind::Claude, "⠈ Claude"), None);
    assert_eq!(
        normalize_osc_title(AgentKind::Claude, "⠊ Fix auth bug"),
        Some("Fix auth bug".to_string())
    );
}

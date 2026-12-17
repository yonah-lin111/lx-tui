//! 单元测试；仅测试构建编译。
use super::*;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn bind_worktree_title_desensitizes_exited_pane_and_shows_running_agent_name() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
    }
    let dialog = BindWorktreeDialog::new(0, 0, pane_id, AgentKind::Codex, None, Vec::new());
    assert_eq!(
        bind_worktree_title(&state, &dialog),
        format!(
            "{} · {}",
            text::BIND_WORKTREE_TITLE_PREFIX,
            text::agent_label(AgentKind::Codex)
        )
    );

    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = None;
        pane.terminal_agent_exited = true;
    }
    assert_eq!(
        bind_worktree_title(&state, &dialog),
        format!(
            "{} · {}",
            text::BIND_WORKTREE_TITLE_PREFIX,
            text::AGENT_EXITED_LABEL
        )
    );
}

use super::*;
use crate::app::overlay::{MenuCommand, Overlay};
use crate::app::prompt::PromptPageId;
use crate::app::state::{AgentPromptRef, AgentTitleOverride, AppState, Tab};
use crate::app::update::{
    activate_menu, commit_agent_title, create_agent_tab, open_agent_menu, open_agent_title_dialog,
    remove_agent_title,
};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

fn snap(kind: AgentKind, state: AgentState) -> PaneAgentSnapshot {
    PaneAgentSnapshot {
        kind,
        state,
        title: None,
    }
}

fn bound_title(text: &str, item_id: i64, page_id: i64) -> AgentTitleOverride {
    AgentTitleOverride {
        text: text.to_string(),
        prompt: Some(AgentPromptRef {
            item_id,
            page_id: PromptPageId::Saved(page_id),
        }),
    }
}

#[test]
fn restart_agent_menu_requires_confirm_and_resets_terminal_preserving_title_and_command() {
    let mut state = AppState::demo();
    let pane = create_agent_tab(&mut state, 0, "claude --continue").expect("agent tab");
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.terminal.feed(b"old-screen-output");
        target.set_agent_title_override(AgentKind::Claude, Some(bound_title("Fix auth", 10, 20)));
    }

    let entry_idx = state
        .agent_entries()
        .iter()
        .position(|e| e.pane_id == pane)
        .expect("entry");
    open_agent_menu(&mut state, entry_idx, (4, 5));

    let Some(Overlay::Menu(menu)) = state.overlay.as_mut() else {
        panic!("agent menu expected");
    };
    let restart_pos = menu
        .commands
        .iter()
        .position(|c| *c == MenuCommand::RestartAgent)
        .expect("RestartAgent in terminal agent menu");
    assert_eq!(restart_pos, 1, "Restart comes right after NewAgent");
    menu.selected = restart_pos;

    // First activation arms inline confirmation and keeps menu open.
    assert_eq!(activate_menu(&mut state), None);
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if m.confirming && m.selected == restart_pos
    ));
    assert!(state.effects.is_empty());

    // Second activation executes restart.
    assert_eq!(activate_menu(&mut state), None);
    assert!(state.overlay.is_none());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::RestartPanePty { pane: target } if *target == pane
    )));

    let restarted = state.pane_anywhere(pane).expect("pane");
    assert!(!restarted.exited);
    assert!(!restarted.terminal_agent_exited);
    assert_eq!(
        restarted.terminal_agent_command.as_deref(),
        Some("claude --continue")
    );
    assert_eq!(
        restarted.terminal_agent_title,
        Some((AgentKind::Claude, bound_title("Fix auth", 10, 20)))
    );
    assert_eq!(
        restarted
            .pending_launch
            .as_ref()
            .map(|l| l.command.as_str()),
        Some("claude --continue")
    );
    assert!(restarted.restoring_agent.is_some());
    assert!(
        !restarted
            .terminal
            .tail_lines(10)
            .join("\n")
            .contains("old-screen-output"),
        "terminal screen cleared on restart"
    );
}

#[test]
fn retained_exited_agent_supports_relaunch_takeover_edit_remove_and_close() {
    let mut state = AppState::demo();
    // Add a second tab with Claude so closing it won't need fallback creation assertions.
    let pane = create_agent_tab(&mut state, 0, "claude").expect("agent tab");
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride::custom("Auth Agent")),
        );

    // Whole shell PTY exits -> retained as Idle with title & command preserved.
    mark_pane_exited(&mut state, pane);
    let entries = state.agent_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, AgentKind::Claude);
    assert_eq!(entries[0].state, AgentState::Idle);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .terminal_agent_command
            .as_deref(),
        Some("claude")
    );

    // Editing title while in exited retained state succeeds.
    open_agent_title_dialog(&mut state, 0, 1, pane, AgentKind::Claude);
    assert!(matches!(state.overlay, Some(Overlay::AgentTitle(_))));
    if let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_mut() {
        dialog.input = crate::app::overlay::TextInput::new("Renamed Auth");
    }
    commit_agent_title(&mut state);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Renamed Auth")
    );

    // Launching a different CLI agent (Codex) in the same pane adopts the title and updates command!
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Codex, AgentState::Working))
    ));
    let pane_ref = state.pane_anywhere(pane).unwrap();
    assert!(!pane_ref.terminal_agent_exited);
    assert_eq!(
        pane_ref.terminal_agent_title,
        Some((AgentKind::Codex, AgentTitleOverride::custom("Renamed Auth")))
    );
    assert_eq!(pane_ref.terminal_agent_command.as_deref(), Some("codex"));

    // Exit again, then manually remove title -> entry disappears from sidebar completely.
    assert!(update_pane_agent(&mut state, pane, None));
    assert_eq!(state.agent_entries().len(), 1);
    remove_agent_title(&mut state, 0, 1, pane, AgentKind::Codex);
    assert!(state.agent_entries().is_empty());
    let pane_ref = state.pane_anywhere(pane).unwrap();
    assert!(!pane_ref.terminal_agent_exited);
    assert!(pane_ref.terminal_agent_command.is_none());

    // Retained exited item can also be manually closed via CloseAgent menu.
    let p2 = create_agent_tab(&mut state, 0, "codex").expect("p2");
    update_pane_agent(
        &mut state,
        p2,
        Some(snap(AgentKind::Codex, AgentState::Idle)),
    );
    state
        .pane_mut_anywhere(p2)
        .unwrap()
        .set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride::custom("Keep Until Close")),
        );
    update_pane_agent(&mut state, p2, None);
    assert_eq!(state.agent_entries().len(), 1);
    let tab_count_before = state.workspaces[0].tabs.len();
    open_agent_menu(&mut state, 0, (0, 0));
    {
        let Some(Overlay::Menu(menu)) = state.overlay.as_mut() else {
            panic!("menu expected");
        };
        let close_pos = menu
            .commands
            .iter()
            .position(|c| *c == MenuCommand::CloseAgent)
            .expect("CloseAgent");
        menu.selected = close_pos;
    }
    activate_menu(&mut state);
    activate_menu(&mut state);
    assert_eq!(state.workspaces[0].tabs.len(), tab_count_before - 1);
    assert!(state.agent_entries().is_empty());
    let _ = Tab::single_terminal();
}

#[test]
fn restart_terminal_agent_clears_pane_terminal_selection_and_drag_state() {
    use crate::app::state::{AutoscrollDirection, SelectionAutoscroll};
    use ratatui::layout::Rect;

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Idle)),
    );
    state.terminal_selection = Some(pane);
    state.terminal_scroll_drag = Some((pane, 2));
    state.selection_autoscroll = Some(SelectionAutoscroll {
        pane,
        direction: AutoscrollDirection::Down,
        mouse: (1, 1),
        inner: Rect::new(0, 0, 20, 10),
        next_at: std::time::Instant::now(),
    });

    assert!(restart_terminal_agent(
        &mut state,
        0,
        0,
        pane,
        AgentKind::Claude
    ));
    assert!(state.terminal_selection.is_none());
    assert!(state.terminal_scroll_drag.is_none());
    assert!(state.selection_autoscroll.is_none());
}

#[test]
fn quoted_builtin_lx_command_survives_agent_snapshot_and_restart() {
    let mut state = AppState::demo();
    let cmd = "'/Applications/LX Terminal/lx-tui' chat";
    let pane = create_agent_tab(&mut state, 0, cmd).expect("lx agent tab");
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_command
            .as_deref(),
        Some(cmd),
        "带引号的内置 lx 回退命令不得被覆写为裸 lx"
    );

    assert!(restart_terminal_agent(
        &mut state,
        0,
        1,
        pane,
        AgentKind::Lx
    ));
    let restarted = state.pane_anywhere(pane).expect("pane");
    assert_eq!(restarted.terminal_agent_command.as_deref(), Some(cmd));
    assert_eq!(
        restarted
            .pending_launch
            .as_ref()
            .map(|l| l.command.as_str()),
        Some(cmd)
    );
}

#[test]
fn background_working_to_idle_sets_done_unread_and_clears_on_exit_or_switch() {
    use crate::app::state::{Workspace, WorkspaceAgentStatus};
    use crate::app::update::{close_workspace, create_tab, switch_workspace};

    let mut state = AppState::demo();
    let p_active = state.workspaces[0].tabs[0].root_pane().expect("p0");
    state
        .workspaces
        .push(Workspace::single_terminal("bg".to_string(), None));
    let p_bg1 = state.workspaces[1].tabs[0].root_pane().expect("p_bg1");
    assert_eq!(state.active_workspace, 0);

    // 激活工作区 Working -> Idle 不置未读完成态。
    assert!(update_pane_agent(
        &mut state,
        p_active,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    assert!(update_pane_agent(
        &mut state,
        p_active,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    assert!(!state.workspaces[0].agent_done_unread);

    // 非激活工作区 Idle -> Idle（含标题变化）不置未读完成态。
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Idle))
    ));
    assert!(!state.workspaces[1].agent_done_unread);
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: Some("titled".to_string()),
        })
    ));
    assert!(!state.workspaces[1].agent_done_unread);

    // 非激活工作区双 Agent：A 先 Working -> Idle 置位，B 仍在 Working 时优先级保持 Working；
    // B 也完成后自然呈现 DoneUnread。
    switch_workspace(&mut state, 1);
    create_tab(&mut state);
    let p_bg2 = state.workspaces[1].tabs[1].root_pane().expect("p_bg2");
    switch_workspace(&mut state, 0);
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Working))
    ));
    assert!(update_pane_agent(
        &mut state,
        p_bg2,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Idle))
    ));
    assert!(state.workspaces[1].agent_done_unread);
    assert_eq!(
        state.workspace_own_agent_status(1),
        Some(WorkspaceAgentStatus::Working)
    );
    assert!(update_pane_agent(
        &mut state,
        p_bg2,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    assert_eq!(
        state.workspace_own_agent_status(1),
        Some(WorkspaceAgentStatus::DoneUnread)
    );

    // 后台所有存活 Agent 退出 -> 清零 agent_done_unread。
    assert!(update_pane_agent(&mut state, p_bg1, None));
    assert!(state.workspaces[1].agent_done_unread);
    assert!(update_pane_agent(&mut state, p_bg2, None));
    assert!(!state.workspaces[1].agent_done_unread);

    // 重新触发后台 Working -> Idle，切入 switch_workspace 后清零。
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Working))
    ));
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Idle))
    ));
    assert!(state.workspaces[1].agent_done_unread);
    switch_workspace(&mut state, 1);
    assert!(!state.workspaces[1].agent_done_unread);

    // 关闭当前激活工作区 0 而被动切入工作区 1 时，同样清除未读标记。
    switch_workspace(&mut state, 0);
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Working))
    ));
    assert!(update_pane_agent(
        &mut state,
        p_bg1,
        Some(snap(AgentKind::Codex, AgentState::Idle))
    ));
    assert!(state.workspaces[1].agent_done_unread);
    close_workspace(&mut state, 0);
    assert_eq!(state.active_workspace, 0);
    assert!(!state.workspaces[0].agent_done_unread);
}

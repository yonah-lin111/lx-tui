use super::*;
use crate::app::overlay::{MenuCommand, Overlay};
use crate::app::prompt::PromptPageId;
use crate::app::state::{AgentPromptRef, AgentTitleOverride, AppState, Tab};
use crate::app::update::{
    activate_menu, commit_agent_title, create_agent_tab, open_agent_menu, open_agent_title_dialog,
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
    assert_eq!(
        restart_pos, 3,
        "Restart follows EditAgentTitle, RemoveAgentTitle and BindAgentSession"
    );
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
    use crate::app::state::AgentWorktreeBinding;
    use std::path::PathBuf;

    let mut state = AppState::demo();
    // Add a second tab with Claude so closing it won't need fallback creation assertions.
    let pane = create_agent_tab(&mut state, 0, "claude").expect("agent tab");
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride::custom("Auth Agent")),
        );
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/tmp/wt-retained"),
                branch: Some("feat/retained".into()),
                manual: true,
            }),
        );
    }

    // Whole shell PTY exits -> title & old command cleared; worktree keeps retained exited entry.
    mark_pane_exited(&mut state, pane);
    let entries = state.agent_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, AgentKind::Claude);
    assert_eq!(entries[0].state, AgentState::Idle);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        None
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .terminal_agent_command
            .as_deref(),
        None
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

    // Launching a different CLI agent (Codex) in the same pane clears old exited title and updates command.
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Codex, AgentState::Working))
    ));
    let pane_ref = state.pane_anywhere(pane).unwrap();
    assert!(!pane_ref.terminal_agent_exited);
    assert_eq!(pane_ref.terminal_agent_title, None);
    assert_eq!(pane_ref.terminal_agent_command.as_deref(), Some("codex"));

    // Exit again and unbind worktree -> entry disappears from sidebar completely.
    assert!(update_pane_agent(&mut state, pane, None));
    assert_eq!(state.agent_entries().len(), 1);
    crate::app::update::unbind_agent_worktree(&mut state, 0, 1, pane, AgentKind::Codex);
    assert!(state.agent_entries().is_empty());
    let pane_ref = state.pane_anywhere(pane).unwrap();
    assert!(!pane_ref.terminal_agent_exited);
    assert!(pane_ref.terminal_agent_command.is_none());

    // Retained exited item (with worktree) can also be manually closed via CloseAgent menu.
    let p2 = create_agent_tab(&mut state, 0, "codex").expect("p2");
    update_pane_agent(
        &mut state,
        p2,
        Some(snap(AgentKind::Codex, AgentState::Idle)),
    );
    state.pane_mut_anywhere(p2).unwrap().set_agent_worktree(
        AgentKind::Codex,
        Some(AgentWorktreeBinding {
            path: PathBuf::from("/tmp/wt-close"),
            branch: Some("feat/close".into()),
            manual: true,
        }),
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
fn lx_cwd_clears_on_pane_exit_or_agent_switch_and_survives_lx_activation() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();

    // 1. 先在终端备用屏收到 OSC 777;lx-cwd，再由轮询识别为 AgentKind::Lx，路径应保留。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .terminal
            .feed(b"\x1b[?1049h\x1b]777;lx-cwd;/repo/wt-a\x07");
        assert_eq!(target.terminal.lx_cwd(), Some(Path::new("/repo/wt-a")));
    }
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").terminal.lx_cwd(),
        Some(Path::new("/repo/wt-a"))
    );

    // 2. 切换为非 Lx Agent 时清空 lx_cwd。
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").terminal.lx_cwd(),
        None
    );

    // 3. 切回 None（退回 shell）与 mark_pane_exited 均清空 lx_cwd。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.terminal.feed(b"\x1b]777;lx-cwd;/repo/wt-b\x07");
    }
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    assert!(update_pane_agent(&mut state, pane, None));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").terminal.lx_cwd(),
        None
    );

    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.terminal.feed(b"\x1b]777;lx-cwd;/repo/wt-c\x07");
    }
    mark_pane_exited(&mut state, pane);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").terminal.lx_cwd(),
        None
    );
}

#[test]
fn exited_retained_pane_preserves_early_lx_session_osc_until_agent_detected() {
    use crate::app::state::AgentWorktreeBinding;
    use std::path::PathBuf;

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle)),
    );
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_worktree(
            AgentKind::Lx,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/tmp/wt-lx-early"),
                branch: Some("feat/lx".into()),
                manual: true,
            }),
        );
    // 退出后进入保留态：旧会话与 lx_session_id 均被清空。
    update_pane_agent(&mut state, pane, None);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_exited
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal
            .lx_session_id(),
        None
    );

    // 300ms 轮询尚未探测到新 lx 进程前，先收到 OSC 777;lx-session;<new_id>：
    // 不得提前写入 terminal_agent_session（防左键误判唤醒），由 terminal.lx_session_id 缓冲。
    feed_pane(
        &mut state,
        pane,
        b"\x1b]0;lx-native \xc2\xb7 New Task\x07\x1b]777;lx-session;ses_lx_new\x07",
    );
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert!(target.terminal_agent_exited);
        assert_eq!(target.terminal_agent_session, None);
        assert_eq!(target.terminal.lx_session_id(), Some("ses_lx_new"));
    }

    // 300ms 后轮询探测到新 Lx：不得因 was_exited 误删 lx_session_id，应立即完成绑定。
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.terminal_agent_exited);
    assert_eq!(target.bound_session_id(AgentKind::Lx), Some("ses_lx_new"));
    assert_eq!(target.bound_session_title(AgentKind::Lx), Some("New Task"));
}

#[test]
fn manual_worktree_survives_exited_relaunch_and_kind_switch_while_auto_clears_and_empty_exit_not_retained()
 {
    use crate::app::state::AgentWorktreeBinding;
    use std::path::PathBuf;

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();

    // 1. 手动绑定的 worktree 在退出保留后重开同类/跨类 Agent 时均必须保留并迁移种类。
    update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Codex, AgentState::Idle)),
    );
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .terminal_agent_worktree = Some((
        AgentKind::Codex,
        AgentWorktreeBinding {
            path: PathBuf::from("/repo/.worktrees/feat-a"),
            branch: Some("feat-a".into()),
            manual: true,
        },
    ));
    update_pane_agent(&mut state, pane, None);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_exited
    );

    update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle)),
    );
    let migrated = state
        .pane_anywhere(pane)
        .expect("pane")
        .bound_worktree(AgentKind::Lx)
        .expect("manual worktree migrated to Lx");
    assert!(migrated.manual);
    assert_eq!(migrated.path, PathBuf::from("/repo/.worktrees/feat-a"));

    // 2. 自动探测的 worktree（manual == false）在退出重开时应清空。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .terminal_agent_worktree = Some((
        AgentKind::Lx,
        AgentWorktreeBinding {
            path: PathBuf::from("/repo/.worktrees/auto-wt"),
            branch: Some("auto-wt".into()),
            manual: false,
        },
    ));
    update_pane_agent(&mut state, pane, None);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_exited
    );
    update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle)),
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_worktree,
        None
    );

    // 3. 退出时若唯一元数据因种类不匹配被丢弃且无标题，不得残留空 terminal_agent_exited = true。
    update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Codex, AgentState::Idle)),
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.terminal_agent_title = None;
        target.terminal_agent_worktree = Some((
            AgentKind::Lx,
            AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/stale"),
                branch: Some("stale".into()),
                manual: false,
            },
        ));
    }
    update_pane_agent(&mut state, pane, None);
    let after_exit = state.pane_anywhere(pane).expect("pane");
    assert_eq!(after_exit.terminal_agent_worktree, None);
    assert!(
        !after_exit.terminal_agent_exited,
        "无任何保留元数据时不得残留 terminal_agent_exited = true"
    );
}

#[test]
fn feed_pane_updates_lx_agent_state_immediately_and_records_working_timestamp() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    state.agent_last_working_at.remove(&pane);

    // 屏幕只含后台任务面板底栏（无 Working...），但收到 OSC 777;lx-state;working：
    // feed_pane 必须零延迟将 pane.agent.state 切到 Working 并刷新 agent_last_working_at。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h[\xe2\x86\x91\xe2\x86\x93 select]  [^d stop]  [\xe2\x86\x90\xe2\x86\x92 tabs]  [esc back]\x1b]777;lx-state;working\x07",
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Working)
    );
    assert!(state.agent_last_working_at.contains_key(&pane));

    feed_pane(&mut state, pane, b"\x1b]777;lx-state;blocked\x07");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Blocked)
    );

    feed_pane(&mut state, pane, b"\x1b]777;lx-state;idle\x07");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Idle)
    );

    // 非 Lx Agent 不得被 lx-state OSC 覆盖状态。
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    feed_pane(&mut state, pane, b"\x1b]777;lx-state;working\x07");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Idle)
    );
}

#[test]
fn lx_agent_state_survives_early_osc_before_detection_and_clears_on_switch_or_exit() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();

    // 1. 轮询识别 Lx 前先到 OSC 777;lx-state;working：保留在 terminal.lx_agent_state 中，
    // 随后 update_pane_agent 切入 AgentKind::Lx 时自动采信 Working。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h\x1b]777;lx-state;working\x07",
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal
            .lx_agent_state(),
        Some(AgentState::Working)
    );
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Working)
    );

    // 2. 切换为非 Lx Agent 清空 lx_agent_state。
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal
            .lx_agent_state(),
        None
    );

    // 3. update_pane_agent(..., None) 退回 shell 清空 lx_agent_state。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h\x1b]777;lx-state;working\x07",
    );
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));
    assert!(update_pane_agent(&mut state, pane, None));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal
            .lx_agent_state(),
        None
    );

    // 4. mark_pane_exited 清空 lx_agent_state。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h\x1b]777;lx-state;working\x07",
    );
    mark_pane_exited(&mut state, pane);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal
            .lx_agent_state(),
        None
    );
}

#[test]
fn feed_pane_handles_same_chunk_lx_state_none_and_alt_screen_exit_and_refreshes_working_timestamp()
{
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Lx, AgentState::Idle))
    ));

    // 1. Working -> Idle via OSC 777;lx-state;idle 必须刷新 agent_last_working_at（P3-2）。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h\x1b]777;lx-state;working\x07",
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Working)
    );
    state.agent_last_working_at.remove(&pane);
    feed_pane(&mut state, pane, b"\x1b]777;lx-state;idle\x07");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Idle)
    );
    assert!(
        state.agent_last_working_at.contains_key(&pane),
        "Working -> Idle via feed_pane must refresh agent_last_working_at"
    );

    // 2. 同 chunk 收到 OSC 777;lx-state;none 与 \x1b[?1049l：
    // Terminal::feed 保留 Some(None)，feed_pane 立即回退仲裁把 Working / Blocked 降回 Idle。
    feed_pane(&mut state, pane, b"\x1b]777;lx-state;working\x07");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Working)
    );
    state.agent_last_working_at.remove(&pane);
    feed_pane(&mut state, pane, b"\x1b]777;lx-state;none\x07\x1b[?1049l");
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.terminal.lx_agent_state(), None);
    assert_eq!(
        target.agent.as_ref().map(|a| a.state),
        Some(AgentState::Idle)
    );
    assert!(
        state.agent_last_working_at.contains_key(&pane),
        "Working -> None fallback to Idle must also refresh agent_last_working_at"
    );

    // Blocked 状态同样在同一 chunk 收到 none + CSI ?1049l 时立即回到 Idle。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h\x1b]777;lx-state;blocked\x07",
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Blocked)
    );
    feed_pane(&mut state, pane, b"\x1b]777;lx-state;none\x07\x1b[?1049l");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .agent
            .as_ref()
            .map(|a| a.state),
        Some(AgentState::Idle)
    );

    // 3. update_pane_agent 从 Working 切换到 Idle 时同样刷新 agent_last_working_at，退出至 None 时移除。
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Working))
    ));
    state.agent_last_working_at.remove(&pane);
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    assert!(
        state.agent_last_working_at.contains_key(&pane),
        "Working -> Idle via update_pane_agent must refresh agent_last_working_at"
    );
    assert!(update_pane_agent(&mut state, pane, None));
    assert!(!state.agent_last_working_at.contains_key(&pane));
}

#[test]
fn feed_pane_queues_open_workspace_in_background_and_skips_already_open_or_exited() {
    use std::path::PathBuf;
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/already-open"));
    state.effects.clear();

    // 1. 已打开的工作区不重复触发。
    feed_pane(
        &mut state,
        pane,
        b"\x1b[?1049h\x1b]777;lx-open-workspace;/repo/already-open\x07",
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::OpenWorkspaceInBackground { .. })),
        "already open workspace must not emit OpenWorkspaceInBackground"
    );

    // 2. 新工作区入队 Effect::OpenWorkspaceInBackground。
    feed_pane(
        &mut state,
        pane,
        b"\x1b]777;lx-open-workspace;/repo/brand-new\x07",
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::OpenWorkspaceInBackground { path } if path == Path::new("/repo/brand-new")
    )));

    // 3. mark_pane_exited 清理挂起的 lx_open_workspace_update。
    state.effects.clear();
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target
        .terminal
        .feed(b"\x1b]777;lx-open-workspace;/repo/aborted\x07");
    mark_pane_exited(&mut state, pane);
    assert_eq!(
        state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .terminal
            .take_lx_open_workspace_update(),
        None
    );
}

#[test]
fn update_pane_agent_clears_recent_binding_and_title_when_reopening_after_exit() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    let prompt_ref = AgentPromptRef {
        item_id: 42,
        page_id: PromptPageId::Saved(7),
    };
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Claude,
            Some(bound_title("Old Task", prompt_ref.item_id, 7)),
        );
    state.agent_title_sync = Some(crate::app::state::AgentTitleSyncPending {
        workspace: 0,
        prompt: prompt_ref,
        due_at: Instant::now(),
    });

    // 1. 退出到 shell：立即清空绑定的 recent 标题与会话标题，挂起的防抖同步一并清除。
    assert!(update_pane_agent(&mut state, pane, None));
    let exited_pane = state.pane_anywhere(pane).expect("pane");
    assert!(!exited_pane.terminal_agent_exited);
    assert_eq!(exited_pane.terminal_agent_title, None);
    assert_eq!(exited_pane.terminal_agent_session, None);
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        None,
        "exiting agent must immediately clear paired recent state"
    );
    assert_eq!(
        state.agent_title_sync, None,
        "pending prompt title sync for cleared binding must be dropped on exit"
    );

    // 2. 在同一窗格打开另一个有对话的 Agent（同种类或不同种类）：保持干净无旧绑定。
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    let reopened = state.pane_anywhere(pane).expect("pane");
    assert!(!reopened.terminal_agent_exited);
    assert_eq!(
        reopened.terminal_agent_title, None,
        "reopening an agent after exit must stay clean without previous recent binding"
    );
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        None,
        "cleared recent binding must no longer report paired state"
    );
    assert_eq!(
        state.agent_title_sync, None,
        "pending prompt title sync for cleared binding must be dropped"
    );

    // 3. 再次绑定自定义标题并退出，然后启动另一种 Agent，同样必须清空。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride::custom("Manual Note")),
        );
    assert!(update_pane_agent(&mut state, pane, None));
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::OpenCode, AgentState::Idle))
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_title,
        None,
        "reopening a different agent kind after exit must clear previous title"
    );
}

#[test]
fn update_pane_agent_keeps_recent_binding_during_running_session_switch() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert!(update_pane_agent(
        &mut state,
        pane,
        Some(snap(AgentKind::Claude, AgentState::Idle))
    ));
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(AgentKind::Claude, Some(bound_title("Active Task", 11, 22)));

    // 运行中同种类切换会话（sync_pane_agent_session）必须保留 recent 绑定。
    assert!(crate::app::update::sync_pane_agent_session(
        &mut state,
        pane,
        AgentKind::Claude,
        "ses-a".to_string(),
        Some("Session A".to_string()),
    ));
    assert!(crate::app::update::sync_pane_agent_session(
        &mut state,
        pane,
        AgentKind::Claude,
        "ses-b".to_string(),
        Some("Session B".to_string()),
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_title,
        Some((AgentKind::Claude, bound_title("Active Task", 11, 22))),
        "switching session within the same running agent must keep recent binding"
    );
}

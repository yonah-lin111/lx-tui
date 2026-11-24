use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::app::state::{AgentTitleOverride, AppState, Direction, PaneKind, PaneView, Workspace};
use crate::app::update;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::event::session::poll_active_agents_at;

#[test]
fn poll_active_agents_preserves_restored_terminal_agent_during_grace_window() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    let now = Instant::now();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.kind = PaneKind::Terminal;
        pane.view = PaneView::Terminal;
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_title = Some((
            AgentKind::Claude,
            AgentTitleOverride::custom("Restored Claude"),
        ));
        pane.restoring_agent = Some((AgentKind::Claude, now + Duration::from_secs(5)));
    }
    let sessions = HashMap::new();

    // 宽限期内即使尚未检测到前台进程（None），也保留快照与标题。
    assert!(!poll_active_agents_at(
        &mut state,
        &sessions,
        now + Duration::from_secs(2)
    ));
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.agent.as_ref().map(|a| a.kind), Some(AgentKind::Claude));
    assert_eq!(
        pane.terminal_agent_title
            .as_ref()
            .map(|(_, o)| o.text.as_str()),
        Some("Restored Claude")
    );

    // 超过 5s 保护窗仍未检测到前景进程：带标题的终端 Agent 转入已退出保留态而非删除。
    assert!(poll_active_agents_at(
        &mut state,
        &sessions,
        now + Duration::from_secs(6)
    ));
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert!(pane.agent.is_none());
    assert!(pane.terminal_agent_exited);
    assert!(pane.terminal_agent_title.is_some());
    assert!(pane.restoring_agent.is_none());
}

#[test]
fn close_workspace_and_shutdown_persist_tabs_and_reopen_restores_layout() {
    let db = Database::open_in_memory().expect("db");
    let dir = std::env::temp_dir().join(format!("lx-tui-layout-e2e-{}", crate::db::now_ms()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let ws_path = std::fs::canonicalize(&dir).expect("canon dir");
    db.trust_workspace(&ws_path, "e2e").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] =
        Workspace::single_terminal("main".to_string(), Some(PathBuf::from("/tmp/other-main")));
    update::create_workspace_with_cwd(&mut state, Some(ws_path.clone()));
    assert_eq!(state.active_workspace, 1);

    // 在新开的工作区创建第 2 个 Tab、切分窗格并重命名 Tab。
    update::create_tab(&mut state);
    if let Some(tab) = state.workspaces[1].tabs.get_mut(1) {
        tab.name = Some("SplitTab".to_string());
    }
    let focus_id = state.workspaces[1].tabs[1].layout.focus();
    let _split_id = state.workspaces[1].tabs[1]
        .split_pane(focus_id, Direction::Vertical)
        .expect("split");

    // 不额外手动标脏，验证 shutdown 兜底同步能落库。
    state.workspaces[1].layout_dirty = false;
    persistence.shutdown(&mut state);

    // 关闭该工作区后再从历史重新打开：自动恢复 2 个 Tab、垂直分屏与自定义 Tab 名。
    update::close_workspace(&mut state, 1);
    persistence.pump(&mut state);
    assert_eq!(state.workspaces.len(), 1);

    update::create_workspace_with_cwd(&mut state, Some(ws_path.clone()));
    persistence.pump(&mut state);
    assert_eq!(state.workspaces.len(), 2);
    let reopened = state.active_workspace();
    assert_eq!(reopened.cwd.as_deref(), Some(ws_path.as_path()));
    assert_eq!(reopened.tabs.len(), 2);
    assert_eq!(reopened.active_tab, 1);
    assert_eq!(reopened.tabs[1].name.as_deref(), Some("SplitTab"));
    assert_eq!(reopened.tabs[1].layout.pane_ids().len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pending_lazy_load_blocks_send_compact_and_fork_until_loaded() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("sess-pending".to_string());
        pane.lx.chat.pending_lazy_load = true;
        pane.lx.input = "follow-up question".into();
    }

    assert!(update::try_send(&mut state, pane_id));
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert!(!pane.lx.chat.pending_lazy_load);
    assert!(pane.lx.chat.loading_session);
    assert!(
        !pane.lx.chat.request.is_busy(),
        "未加载完历史前绝不可进入发送中"
    );
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        crate::app::effects::Effect::LoadChatSession { pane, session_id }
            if *pane == pane_id && session_id == "sess-pending"
    )));

    // 仍在 loading_session 时，/compact 与 /fork 也必须被拦截。
    assert!(update::compact_command(&mut state, pane_id));
    assert!(
        !state
            .pane_anywhere(pane_id)
            .expect("p")
            .lx
            .compact
            .is_running()
    );
    assert!(update::open_fork_panel(&mut state, pane_id));
    assert!(state.pane_anywhere(pane_id).expect("p").lx.slash.is_none());
}

#[test]
fn pump_restore_layouts_restores_before_pty_spawn_and_duplicate_close_saves_primary() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/p1-dup-save-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    update::create_tab(&mut state);
    assert_eq!(state.workspaces[0].tabs.len(), 2);
    // 同目录打开空白副本（index 1）。
    state.workspaces.push(Workspace::single_terminal(
        "ws 2".to_string(),
        Some(ws_path.clone()),
    ));

    // 关闭主工作区（index 0）：虽然存在同目录副本，仍必须抢救保存 index 0 的 2-Tab 快照。
    update::close_workspace(&mut state, 0);
    persistence.pump(&mut state);
    let saved = persistence
        .database()
        .expect("db")
        .load_workspace_layout(&ws_path)
        .expect("load")
        .expect("saved");
    assert_eq!(saved.tabs.len(), 2);

    // 验证 pump_restore_layouts 能在 reconcile_sessions 之前先恢复布局。
    let mut fresh = AppState::demo();
    fresh.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    fresh
        .effects
        .push(crate::app::effects::Effect::RestoreWorkspaceLayout { path: ws_path });
    assert!(persistence.pump_restore_layouts(&mut fresh));
    assert_eq!(fresh.workspaces[0].tabs.len(), 2);
}

#[test]
fn restoring_agent_deadline_wakes_next_deadline_and_polls_background_workspace() {
    let mut state = AppState::demo();
    state
        .workspaces
        .push(Workspace::single_terminal("bg".to_string(), None));
    let bg_pane = state.workspaces[1].tabs[0].layout.focus();
    let now = Instant::now();
    let deadline = now + Duration::from_secs(5);
    {
        let pane = state.pane_mut_anywhere(bg_pane).expect("bg");
        pane.kind = PaneKind::Terminal;
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_title =
            Some((AgentKind::Codex, AgentTitleOverride::custom("BG Codex")));
        pane.restoring_agent = Some((AgentKind::Codex, deadline));
    }
    assert_eq!(state.active_workspace, 0);
    assert!(
        update::next_deadline(&state).is_some_and(|d| d <= deadline),
        "next_deadline 必须包含 restoring_agent 截止时刻"
    );

    let sessions = HashMap::new();
    assert!(poll_active_agents_at(
        &mut state,
        &sessions,
        now + Duration::from_secs(6)
    ));
    let pane = state.pane_anywhere(bg_pane).expect("bg");
    assert!(pane.agent.is_none());
    assert!(pane.terminal_agent_exited);
    assert!(pane.terminal_agent_title.is_some());
    assert!(pane.restoring_agent.is_none());
}

#[test]
fn lazy_background_workspace_skips_restoring_agent_due_and_poll_until_pty_active() {
    let mut state = AppState::demo();
    let mut bg = Workspace::single_terminal("bg-lazy".to_string(), None);
    bg.pty_active = false;
    state.workspaces.push(bg);
    let bg_pane = state.workspaces[1].tabs[0].layout.focus();
    let now = Instant::now();
    let deadline = now + Duration::from_secs(5);
    {
        let pane = state.pane_mut_anywhere(bg_pane).expect("bg");
        pane.kind = PaneKind::Terminal;
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_title =
            Some((AgentKind::Codex, AgentTitleOverride::custom("Lazy Codex")));
        pane.restoring_agent = Some((AgentKind::Codex, deadline));
    }

    assert!(!crate::event::layout::restoring_agent_due(
        &state,
        now + Duration::from_secs(60),
    ));
    let sessions = HashMap::new();
    assert!(!poll_active_agents_at(
        &mut state,
        &sessions,
        now + Duration::from_secs(60),
    ));
    let pane = state.pane_anywhere(bg_pane).expect("bg");
    assert!(pane.agent.is_some());
    assert!(pane.restoring_agent.is_some());

    // Activating the background workspace enables polling and deadline tracking.
    update::switch_workspace(&mut state, 1);
    assert!(state.workspaces[1].pty_active);
    assert!(crate::event::layout::restoring_agent_due(
        &state,
        now + Duration::from_secs(60),
    ));
}

#[test]
fn restart_pane_pty_replaces_session_token_and_drops_stale_exit_event() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.kind = PaneKind::Terminal;
        p.view = PaneView::Terminal;
    }
    let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut sessions = HashMap::new();
    crate::event::session::reconcile_sessions(&mut state, &mut sessions, &sender);
    let old_token = sessions.get(&pane).expect("initial pty").token();
    assert_ne!(old_token, 0);

    state
        .effects
        .push(crate::app::effects::Effect::RestartPanePty { pane });
    assert!(crate::event::session::apply_pty_effects(
        &mut state,
        &mut sessions,
        &sender,
    ));
    let new_token = sessions.get(&pane).expect("restarted pty").token();
    assert_ne!(new_token, old_token);

    // Simulate a late PaneExit event arriving from the killed old PTY: must be ignored!
    assert!(sessions.get(&pane).is_none_or(|s| s.token() != old_token));
    assert!(!state.pane_anywhere(pane).expect("pane").exited);
    sessions.clear();
}

#[test]
fn poll_active_agents_polls_inactive_active_pty_workspace_and_skips_lazy_workspace() {
    let mut state = AppState::demo();
    // 工作区 1：后台已激活 PTY（pty_active = true），无 restoring_agent。
    state
        .workspaces
        .push(Workspace::single_terminal("bg-active".to_string(), None));
    let bg_active_pane = state.workspaces[1].tabs[0].layout.focus();
    // 工作区 2：懒启动未访问后台工作区（pty_active = false）。
    let mut bg_lazy = Workspace::single_terminal("bg-lazy".to_string(), None);
    bg_lazy.pty_active = false;
    state.workspaces.push(bg_lazy);
    let bg_lazy_pane = state.workspaces[2].tabs[0].layout.focus();

    for id in [bg_active_pane, bg_lazy_pane] {
        let pane = state.pane_mut_anywhere(id).expect("pane");
        pane.kind = PaneKind::Terminal;
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
    }
    assert_eq!(state.active_workspace, 0);

    let sessions = HashMap::new();
    assert!(poll_active_agents_at(&mut state, &sessions, Instant::now()));
    // 后台 pty_active == true 工作区已被轮询（无前台会话时清理陈旧快照）。
    assert!(
        state
            .pane_anywhere(bg_active_pane)
            .expect("bg1")
            .agent
            .is_none()
    );
    // 懒启动工作区（pty_active == false）完全未被触碰，快照保持原状。
    assert_eq!(
        state
            .pane_anywhere(bg_lazy_pane)
            .expect("bg2")
            .agent
            .as_ref()
            .map(|snap| snap.state),
        Some(AgentState::Working)
    );
}

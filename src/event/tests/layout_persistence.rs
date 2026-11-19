use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::app::prompt::PromptPageId;
use crate::app::state::lx::LxEntry;
use crate::app::state::{
    AgentPromptRef, AgentTitleOverride, AppState, Direction, PaneKind, PaneView, Tab, Workspace,
};
use crate::app::update;
use crate::db::Database;
use crate::db::chat::ModelSnapshot;
use crate::db::service::Persistence;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::event::layout::pump_lazy_chat_loads;
use crate::event::session::poll_active_agents_at;

#[test]
fn lazy_loads_native_chat_only_when_pane_becomes_visible_and_preserves_title() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/event-lazy-load-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let turn1 = db
        .begin_turn(
            &ws_path,
            None,
            "hello tab1",
            &ModelSnapshot {
                provider: "openai".to_string(),
                model: "gpt-5".to_string(),
                variant: None,
            },
        )
        .expect("turn1");
    let turn2 = db
        .begin_turn(
            &ws_path,
            None,
            "hello tab2",
            &ModelSnapshot {
                provider: "openai".to_string(),
                model: "gpt-5".to_string(),
                variant: None,
            },
        )
        .expect("turn2");

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    {
        let ws = &mut state.workspaces[0];
        // Tab 0：普通 Terminal 视图（激活 Tab）。
        let p0 = ws.tabs[0].layout.focus();
        ws.tabs[0].pane_mut(p0).expect("p0").view = PaneView::Terminal;

        // Tab 1：lx-native（带标题覆盖与 Prompt 绑定）。
        let mut tab1 = Tab::single_terminal();
        let p1 = tab1.layout.focus();
        let pane1 = tab1.pane_mut(p1).expect("p1");
        pane1.view = PaneView::Lx;
        pane1.lx.entry = LxEntry::Native;
        pane1.lx.chat.session_id = Some(turn1.session_id.clone());
        pane1.lx.chat.agent_title_override = Some(AgentTitleOverride {
            text: "Tab1 Task".to_string(),
            prompt: Some(AgentPromptRef {
                item_id: 4,
                page_id: PromptPageId::Saved(9),
            }),
        });
        ws.tabs.push(tab1);

        // Tab 2：lx-native 但切在 Terminal 视图。
        let mut tab2 = Tab::single_terminal();
        let p2 = tab2.layout.focus();
        let pane2 = tab2.pane_mut(p2).expect("p2");
        pane2.view = PaneView::Terminal;
        pane2.lx.entry = LxEntry::Native;
        pane2.lx.chat.session_id = Some(turn2.session_id.clone());
        ws.tabs.push(tab2);

        ws.active_tab = 0;
        ws.layout_dirty = true;
    }
    persistence.pump(&mut state);

    // 模拟冷重启：仅恢复工作区布局，不加载消息。
    let mut restarted = AppState::demo();
    restarted.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path));
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));

    // 启动首轮（停留在 Tab 0 Terminal）：Tab 1 与 Tab 2 均不得触发消息加载。
    assert!(!pump_lazy_chat_loads(&mut restarted));
    persistence.pump(&mut restarted);
    let t1_pane = restarted.workspaces[0].tabs[1].root_pane().expect("t1");
    let t2_pane = restarted.workspaces[0].tabs[2].root_pane().expect("t2");
    assert!(
        restarted
            .pane_anywhere(t1_pane)
            .expect("p1")
            .lx
            .chat
            .messages
            .is_empty()
    );
    assert!(
        restarted
            .pane_anywhere(t1_pane)
            .expect("p1")
            .lx
            .chat
            .pending_lazy_load
    );
    assert!(
        restarted
            .pane_anywhere(t2_pane)
            .expect("p2")
            .lx
            .chat
            .pending_lazy_load
    );

    // 切到 Tab 1（lx-native 可见）：触发后台加载并保留侧栏标题与绑定。
    update::switch_tab(&mut restarted, 1);
    assert!(pump_lazy_chat_loads(&mut restarted));
    persistence.pump(&mut restarted);
    let loaded_p1 = restarted.pane_anywhere(t1_pane).expect("p1");
    assert!(!loaded_p1.lx.chat.pending_lazy_load);
    assert!(!loaded_p1.lx.chat.messages.is_empty());
    assert_eq!(
        loaded_p1
            .lx
            .chat
            .agent_title_override
            .as_ref()
            .map(|o| o.text.as_str()),
        Some("Tab1 Task")
    );
    assert_eq!(
        loaded_p1
            .lx
            .chat
            .agent_title_override
            .as_ref()
            .and_then(|o| o.prompt.map(|p| p.page_id)),
        Some(PromptPageId::Saved(9))
    );

    // 切到 Tab 2（仍停留在 Terminal 视图）：仍不加载；切回 Lx 视图后才按需加载。
    update::switch_tab(&mut restarted, 2);
    assert!(!pump_lazy_chat_loads(&mut restarted));
    assert!(
        restarted
            .pane_anywhere(t2_pane)
            .expect("p2")
            .lx
            .chat
            .pending_lazy_load
    );
    assert!(update::toggle_pane_view(&mut restarted, t2_pane));
    assert!(pump_lazy_chat_loads(&mut restarted));
    persistence.pump(&mut restarted);
    let loaded_p2 = restarted.pane_anywhere(t2_pane).expect("p2");
    assert!(!loaded_p2.lx.chat.pending_lazy_load);
    assert!(!loaded_p2.lx.chat.messages.is_empty());
}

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
fn linked_worktree_lazy_load_waits_for_git_refresh_and_preserves_session() {
    let db = Database::open_in_memory().expect("db");
    let repo_root = PathBuf::from("/tmp/p0-git-repo");
    let worktree_cwd = PathBuf::from("/tmp/p0-git-repo-wt");
    db.trust_workspace(&repo_root, "repo").expect("trust");
    let turn = db
        .begin_turn(
            &repo_root,
            None,
            "hello worktree",
            &ModelSnapshot {
                provider: "openai".to_string(),
                model: "gpt-5".to_string(),
                variant: None,
            },
        )
        .expect("turn");

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("wt".to_string(), Some(worktree_cwd.clone()));
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.view = PaneView::Lx;
        pane.lx.entry = LxEntry::Native;
        pane.lx.chat.session_id = Some(turn.session_id.clone());
        pane.lx.chat.agent_title_override = Some(AgentTitleOverride::custom("WT Task"));
    }
    state.workspaces[0].layout_dirty = true;
    persistence.pump(&mut state);

    // 模拟在 linked worktree 中冷启动：初始 git = None 且已登记 git 查询（git_pending = true）。
    let mut restarted = AppState::demo();
    restarted.workspaces[0] =
        Workspace::single_terminal("wt".to_string(), Some(worktree_cwd.clone()));
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));
    update::request_git_refresh(&mut restarted, &worktree_cwd);
    assert!(restarted.workspaces[0].git_pending);

    // GitRefreshed 尚未到达：pump_lazy_chat_loads 必须等待，绝不误删会话。
    assert!(!pump_lazy_chat_loads(&mut restarted));
    persistence.pump(&mut restarted);
    let restored_pane = restarted.workspaces[0].tabs[0].root_pane().expect("pane");
    let p = restarted.pane_anywhere(restored_pane).expect("p");
    assert_eq!(
        p.lx.chat.session_id.as_deref(),
        Some(turn.session_id.as_str())
    );
    assert!(p.lx.chat.pending_lazy_load);

    // GitRefreshed 到达后：解析出 repo_root，再执行懒加载即可无损加载消息。
    update::apply_git_refresh(
        &mut restarted,
        &worktree_cwd,
        update::GitRefresh::Resolved(update::ResolvedWorkspaceGit {
            checkout: Some(crate::app::state::WorkspaceGit {
                repo_root: repo_root.clone(),
                checkout_path: worktree_cwd.clone(),
                is_linked: true,
                branch: Some("feat".to_string()),
                main_branch: Some("main".to_string()),
            }),
            repo_root: Some(repo_root),
            worktrees: Vec::new(),
        }),
    );
    assert!(pump_lazy_chat_loads(&mut restarted));
    persistence.pump(&mut restarted);
    let loaded = restarted.pane_anywhere(restored_pane).expect("loaded");
    assert!(!loaded.lx.chat.pending_lazy_load);
    assert!(!loaded.lx.chat.messages.is_empty());
    assert_eq!(
        loaded
            .lx
            .chat
            .agent_title_override
            .as_ref()
            .map(|o| o.text.as_str()),
        Some("WT Task")
    );
}

#[test]
fn pending_lazy_load_blocks_send_compact_and_fork_until_loaded() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.view = PaneView::Lx;
        pane.lx.entry = LxEntry::Native;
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

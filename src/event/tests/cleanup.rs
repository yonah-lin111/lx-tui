use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::watch;

use super::test_support::*;
use super::*;
use crate::app::effects::Effect;
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::{LxChat, PendingPromptTitle, RequestKey, Tab, Workspace, WorkspaceGit};
use crate::app::update;
use crate::chat::agent::AgentRole;
use crate::db::service::Persistence;
use crate::event::agent_session::AgentSessionTracker;
use crate::event::chat::ChatStreams;
use crate::event::chat::subagent::{STATUS_RUNNING, SubagentHandle};
use crate::event::cleanup;
use crate::tiling::PaneId;

fn test_subagent_handle(
    pane: PaneId,
    root_session: &str,
    child_session: &str,
    agent_id: &str,
    workspace: PathBuf,
) -> (SubagentHandle, watch::Receiver<bool>) {
    let (cancel, cancel_rx) = watch::channel(false);
    let (done, _) = watch::channel(false);
    let handle = SubagentHandle {
        parent: RequestKey {
            pane,
            session: root_session.to_string(),
            generation: 1,
        },
        agent_id: agent_id.to_string(),
        nickname: None,
        agent_path: format!("/root/{agent_id}"),
        root_session: root_session.to_string(),
        depth: 1,
        child_session_id: child_session.to_string(),
        child_assistant_id: "ast-child".to_string(),
        child_user_message_id: "usr-child".to_string(),
        turn_user_message_ids: vec!["usr-child".to_string()],
        role: AgentRole::Explorer,
        title: "Explore".to_string(),
        task: "inspect".to_string(),
        cancel,
        done,
        status: STATUS_RUNNING,
        started_at_ms: 0,
        max_tokens: Some(4096),
        closed_without_report: false,
        stopped_by_user: false,
        notify_parent: true,
        mutation_user_id: Arc::new(std::sync::RwLock::new("usr-child".to_string())),
        chat: LxChat::new(),
        workspace: workspace.clone(),
        cwd: workspace,
    };
    (handle, cancel_rx)
}

#[test]
fn close_pane_cancels_subagent_tree_and_prunes_caches() {
    let mut state = demo_terminal();
    let root_pane = state.active_tab().layout.focus();
    let split_pane = state
        .active_tab_mut()
        .split_pane(root_pane, ratatui::layout::Direction::Horizontal)
        .expect("split");
    if let Some(pane) = state.pane_mut_anywhere(split_pane) {
        pane.lx.chat.session_id = Some("sess-parent".to_string());
    }

    let mut streams = ChatStreams::default();
    let (handle, cancel_rx) = test_subagent_handle(
        split_pane,
        "sess-parent",
        "sess-child",
        "sub-1",
        PathBuf::from("/tmp/ws"),
    );
    streams.subagents.insert("sess-child".to_string(), handle);
    streams
        .subagent_budgets
        .insert("sub-1".to_string(), Some(4096));

    let mut tracker = AgentSessionTracker::default();
    tracker.record_foreground_process(split_pane, 4242, vec!["claude".to_string()]);
    let mut cache = ui::RenderCache::default();
    let _ = cache.pane(split_pane);
    assert!(tracker.has_pane(split_pane));
    assert!(cache.has_pane(split_pane));

    update::close_pane(&mut state, 0, 0, split_pane);
    let persistence = Persistence::without_database();
    cleanup::apply_cleanup_effects(
        &mut state,
        &mut streams,
        &persistence,
        &mut tracker,
        &mut cache,
    );

    assert!(
        *cancel_rx.borrow(),
        "subagent cancel token must fire on pane close"
    );
    assert!(
        streams
            .subagents
            .get("sess-child")
            .is_some_and(|h| h.closed_without_report)
    );
    assert!(!streams.subagent_budgets.contains_key("sub-1"));
    assert!(!tracker.has_pane(split_pane));
    assert!(!cache.has_pane(split_pane));
}

#[test]
fn close_background_tab_prunes_render_cache_and_tracker() {
    let mut state = demo_terminal();
    state.workspaces[0].tabs.push(Tab::single_terminal());
    let bg_tab = 0;
    let bg_pane = state.workspaces[0].tabs[bg_tab].layout.pane_ids()[0];
    state.workspaces[0].active_tab = 1;

    let mut tracker = AgentSessionTracker::default();
    tracker.record_foreground_process(bg_pane, 1001, vec!["codex".to_string()]);
    let mut cache = ui::RenderCache::default();
    let _ = cache.pane(bg_pane);

    let mut streams = ChatStreams::default();
    let persistence = Persistence::without_database();
    update::close_tab(&mut state, 0, bg_tab);
    cleanup::apply_cleanup_effects(
        &mut state,
        &mut streams,
        &persistence,
        &mut tracker,
        &mut cache,
    );

    assert!(!tracker.has_pane(bg_pane));
    assert!(!cache.has_pane(bg_pane));
}

#[test]
fn guard_begin_turns_drops_request_for_closed_pane() {
    let mut state = demo_terminal();
    let closed_pane = PaneId::alloc();
    state.effects.push(Effect::BeginChatTurn {
        pane: closed_pane,
        generation: 7,
        workspace: PathBuf::from("/tmp/ws"),
        session_id: Some("sess-orphan".to_string()),
        draft: "hello".to_string(),
        attachments: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".to_string(),
            model: "m".to_string(),
            variant: None,
        },
    });

    let mut streams = ChatStreams::default();
    let persistence = Persistence::without_database();
    chat::guard_begin_turns(&mut state, &mut streams, &persistence);

    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { pane, .. } if *pane == closed_pane)),
        "BeginChatTurn for a closed pane must be dropped"
    );
}

#[test]
fn close_workspace_reindexes_pending_prompt_titles_and_emits_mcp_reconcile() {
    let mut state = demo_terminal();
    let ws1 = Workspace::single_terminal("repo-a".to_string(), Some(PathBuf::from("/tmp/repo-a")));
    let mut ws2 =
        Workspace::single_terminal("repo-b".to_string(), Some(PathBuf::from("/tmp/repo-b")));
    ws2.git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/tmp/repo-b"),
        checkout_path: PathBuf::from("/tmp/repo-b"),
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
        is_linked: false,
    });
    state.workspaces.push(ws1);
    state.workspaces.push(ws2);

    state.pending_prompt_titles.insert(
        1,
        PendingPromptTitle {
            request_id: 1,
            workspace_cwd: Some(PathBuf::from("/tmp/repo-a")),
            workspace_index: 1,
            editing: PromptEditing::Item(10),
            page_id: PromptPageId::Saved(1),
            block_start_line: 0,
            original_title: None,
        },
    );
    state.pending_prompt_titles.insert(
        2,
        PendingPromptTitle {
            request_id: 2,
            workspace_cwd: Some(PathBuf::from("/tmp/repo-b")),
            workspace_index: 2,
            editing: PromptEditing::Item(20),
            page_id: PromptPageId::Saved(2),
            block_start_line: 0,
            original_title: None,
        },
    );

    update::close_workspace(&mut state, 1);

    assert!(!state.pending_prompt_titles.contains_key(&1));
    assert_eq!(
        state
            .pending_prompt_titles
            .get(&2)
            .map(|p| p.workspace_index),
        Some(1)
    );
    let mcp_roots = state.effects.iter().find_map(|effect| match effect {
        Effect::ReconcileMcpRoots { active_roots } => Some(active_roots.clone()),
        _ => None,
    });
    let active_roots = mcp_roots.expect("ReconcileMcpRoots emitted");
    assert!(active_roots.contains(&PathBuf::from("/tmp/repo-b")));
    assert!(!active_roots.contains(&PathBuf::from("/tmp/repo-a")));
}

#[tokio::test]
async fn shutdown_for_exit_cancels_all_active_streams_and_clears_runtimes() {
    let mut state = demo_terminal();
    let pane = state.active_tab().layout.focus();
    let mut streams = ChatStreams::default();
    let (tx_main, rx_main) = watch::channel(false);
    let (tx_sub, rx_sub) = watch::channel(false);
    let (tx_btw, rx_btw) = watch::channel(false);

    let main_key = RequestKey {
        pane,
        session: "sess-main".to_string(),
        generation: 1,
    };
    let sub_key = RequestKey {
        pane,
        session: "sess-sub".to_string(),
        generation: 1,
    };
    let btw_key = RequestKey {
        pane,
        session: "sess-btw".to_string(),
        generation: 1,
    };
    streams.insert_test_cancel(main_key, tx_main);
    streams.insert_test_cancel(sub_key, tx_sub);
    streams.insert_test_cancel(btw_key, tx_btw);

    let mut sessions = HashMap::new();
    let mut persistence = Persistence::without_database();

    cleanup::shutdown_for_exit(
        &mut state,
        Some(&mut sessions),
        &mut streams,
        &mut persistence,
        None,
        None,
    )
    .await;

    assert!(*rx_main.borrow());
    assert!(*rx_sub.borrow());
    assert!(*rx_btw.borrow());
}

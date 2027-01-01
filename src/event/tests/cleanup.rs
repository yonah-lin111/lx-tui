use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot, watch};

use super::test_support::*;
use super::*;
use crate::app::effects::{Effect, ReleasedPane};
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::lx::StartupCount;
use crate::app::state::{
    FrozenModel, HooksCatalogSnapshot, LxChat, PendingPromptTitle, RequestKey, Tab, Workspace,
    WorkspaceGit,
};
use crate::app::update;
use crate::chat::agent::{AgentRole, WaitMode};
use crate::chat::agent_loop::HostError;
use crate::chat::events::StopReason;
use crate::chat::hooks::HookContextCommon;
use crate::chat::hybrid::{AcpClient, ExternalAgentStatus};
use crate::chat::process::{ExecArgs, ProcessSnapshot, ProcessState};
use crate::config::hooks::{
    HookDiscoveryPaths, HookHandlerConfig, HooksFile, MatcherGroup, save_hooks_file,
};
use crate::db::Database;
use crate::db::chat::{ModelSnapshot, Usage};
use crate::db::service::Persistence;
use crate::event::agent_session::AgentSessionTracker;
use crate::event::chat::hybrid::ExternalRunHandle;
use crate::event::chat::hybrid::wait::PendingExternalWait;
use crate::event::chat::subagent::{
    STATUS_RUNNING, SubagentHandle, finish_subagent_with_billing, stop_all_subagents_for_session,
};
use crate::event::chat::{ChatStreams, PendingAsk, hooks, user_shell};
use crate::event::{cleanup, inventory};
use crate::pty::PtySession;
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
        pending_parent_steers: 0,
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
        is_prompt_turn: true,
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
            workspace_key: Some(PathBuf::from("/tmp/repo-a")),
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
            workspace_key: Some(PathBuf::from("/tmp/repo-b")),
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

fn cleanup_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-cleanup-test-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn test_frozen_model() -> FrozenModel {
    FrozenModel {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
        transport: "openai_compatible".into(),
        base_url: "http://127.0.0.1:1/v1".into(),
        api_key: "test-key".into(),
        context_limit: Some(100_000),
        output_limit: Some(4_096),
        variant_params: None,
        idle_timeout_ms: 30_000,
        supports_image_input: false,
    }
}

async fn spawn_mock_acp_client(dir: &std::path::Path) -> Arc<AcpClient> {
    let script = dir.join("mock_acp_cleanup.py");
    std::fs::write(
        &script,
        r#"import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":msg.get("id"),"result":{"protocolVersion":1}}) + "\n")
        sys.stdout.flush()
"#,
    )
    .expect("write mock acp script");
    let (acp_tx, mut acp_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move { while acp_rx.recv().await.is_some() {} });
    Arc::new(
        AcpClient::spawn("python3", &[script.to_str().expect("utf8")], dir, acp_tx)
            .await
            .expect("spawn mock acp client"),
    )
}

#[tokio::test]
async fn close_shared_session_pane_preserves_subagents_and_reanchors_hybrid_runs() {
    let dir = cleanup_temp_dir("shared-session");
    let mut state = demo_terminal();
    let pane_a = state.active_tab().layout.focus();
    let pane_b = state
        .active_tab_mut()
        .split_pane(pane_a, ratatui::layout::Direction::Horizontal)
        .expect("split");
    for pane_id in [pane_a, pane_b] {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.lx.chat.session_id = Some("sess-shared".to_string());
    }

    let mut streams = ChatStreams::default();
    let (handle, cancel_rx) = test_subagent_handle(
        pane_a,
        "sess-shared",
        "sess-child",
        "sub-shared",
        dir.clone(),
    );
    streams.subagents.insert("sess-child".to_string(), handle);
    streams
        .subagent_budgets
        .insert("sub-shared".to_string(), Some(4096));
    streams
        .frozen
        .insert("sess-shared".to_string(), test_frozen_model());

    let client = spawn_mock_acp_client(&dir).await;
    let acp_pid = client.pid();
    let (done_tx, _) = watch::channel(false);
    let (paused_tx, _) = watch::channel(false);
    let (turn_flush_tx, _) = mpsc::unbounded_channel();
    streams.hybrid.runs.insert(
        "ext-shared".to_string(),
        ExternalRunHandle {
            parent_pane: pane_a,
            parent_session: "sess-shared".to_string(),
            workspace: dir.clone(),
            agent_id: "ext-shared".to_string(),
            provider: "opencode".to_string(),
            acp_session_id: "acp-1".to_string(),
            title: "Ext".to_string(),
            cwd: dir.display().to_string(),
            model: None,
            status: ExternalAgentStatus::Running,
            started_at_ms: 100,
            completed_at_ms: None,
            turn_id: 1,
            client,
            turn_flush_tx,
            done: done_tx,
            transcript: Vec::new(),
            current_turn_text: String::new(),
            live_activity: None,
            last_report: None,
            error_message: None,
            available_models: Vec::new(),
            retry_count: 0,
            session_allowed_kinds: Default::default(),
            interrupted_by_user: false,
            waiting_interaction: None,
            interaction_paused: paused_tx,
            idle_since: None,
            idle_seq: 0,
            pool_cwd: dir.clone(),
            last_active_at_ms: 100,
            wait_result_delivered: false,
            queued_messages: std::collections::VecDeque::new(),
            pending_steers: std::collections::VecDeque::new(),
            active_tool_calls: std::collections::HashSet::new(),
            pending_cancel_replacement: None,
        },
    );
    streams.hybrid.pending_spawns.insert(
        "ext-pending".to_string(),
        (pane_a, "sess-shared".to_string()),
    );
    streams.hybrid.pending_resumes.insert(
        "ext-resuming".to_string(),
        (pane_a, "sess-shared".to_string()),
    );

    // 关闭共享会话的 pane_a（pane_b 仍绑定 sess-shared）：
    // subagent 与 hybrid run 不得被终止，且 hybrid 句柄必须重锚定到 pane_b。
    assert!(state.active_tab_mut().remove_pane(pane_a));
    let persistence = Persistence::without_database();
    let released_a = [ReleasedPane {
        pane: pane_a,
        session_id: Some("sess-shared".to_string()),
        workspace_cwd: Some(dir.clone()),
    }];
    assert!(cleanup::release_panes(
        &mut state,
        &mut streams,
        &persistence,
        &released_a
    ));
    assert!(!*cancel_rx.borrow(), "shared session subagent must survive");
    assert!(streams.subagents.contains_key("sess-child"));
    assert!(streams.subagent_budgets.contains_key("sub-shared"));
    assert_eq!(
        streams.hybrid.runs.get("ext-shared").map(|h| h.parent_pane),
        Some(pane_b)
    );
    assert_eq!(
        streams
            .hybrid
            .pending_spawns
            .get("ext-pending")
            .map(|(p, _)| *p),
        Some(pane_b)
    );
    assert_eq!(
        streams
            .hybrid
            .pending_resumes
            .get("ext-resuming")
            .map(|(p, _)| *p),
        Some(pane_b)
    );

    // 移除最后存活的 pane_b 后再 release：整组子代理、缓存与外部 ACP 实例必须全部释放。
    state
        .pane_mut_anywhere(pane_b)
        .expect("pane_b")
        .lx
        .chat
        .session_id = None;
    let released_b = [ReleasedPane {
        pane: pane_b,
        session_id: Some("sess-shared".to_string()),
        workspace_cwd: Some(dir.clone()),
    }];
    assert!(cleanup::release_panes(
        &mut state,
        &mut streams,
        &persistence,
        &released_b
    ));
    assert!(*cancel_rx.borrow(), "last pane close must cancel subagent");
    assert!(!streams.subagent_budgets.contains_key("sub-shared"));
    assert!(!streams.frozen.contains_key("sess-shared"));
    assert!(streams.hybrid.runs.is_empty());
    assert!(streams.hybrid.pending_spawns.is_empty());
    assert!(streams.hybrid.pending_resumes.is_empty());

    if let Some(pid) = acp_pid {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while crate::platform::process_group_has_members(pid)
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!crate::platform::process_group_has_members(pid));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stop_all_subagents_for_session_settles_dead_handles_transitively_and_wakes_waiters() {
    let dir = cleanup_temp_dir("dead-subagent");
    let db = Database::open(&dir.join("lx.db")).expect("open db");
    db.trust_workspace(&dir, "ws").expect("trust");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let parent_turn = db
        .begin_turn(&dir, None, "root prompt", &model)
        .expect("begin parent");
    let child_turn = db
        .begin_subagent_turn_with_full_options(
            &dir,
            &parent_turn.session_id,
            Some("sess-child-1"),
            Some("turing"),
            AgentRole::Executor,
            "Child",
            "child task",
            &[],
            &model,
            Some(&parent_turn.assistant_message_id),
            None,
            None,
            false,
            Some("/root/turing"),
            None,
            &None,
        )
        .expect("child turn");
    let grandchild_turn = db
        .begin_subagent_turn_with_full_options(
            &dir,
            &child_turn.child_session_id,
            Some("sess-grandchild-1"),
            Some("curie"),
            AgentRole::Explorer,
            "Grandchild",
            "grandchild task",
            &[],
            &model,
            Some(&child_turn.child_assistant_id),
            None,
            None,
            false,
            Some("/root/turing/curie"),
            None,
            &None,
        )
        .expect("grandchild turn");
    let persistence = Persistence::with_database(db);

    let mut state = demo_terminal();
    let pane = state.active_tab().layout.focus();
    let mut streams = ChatStreams::default();

    // 构造无接收端（cancel_rx 已丢弃）的两层嵌套句柄，且 deliberately 传 workspace=None 校验内存传递遍历。
    let (mut child_handle, child_rx) = test_subagent_handle(
        pane,
        &parent_turn.session_id,
        &child_turn.child_session_id,
        &child_turn.agent_id,
        dir.clone(),
    );
    child_handle.child_assistant_id = child_turn.child_assistant_id.clone();
    child_handle.child_user_message_id = child_turn.child_user_message_id.clone();
    child_handle.turn_user_message_ids = vec![child_turn.child_user_message_id.clone()];
    drop(child_rx);

    let (mut grand_handle, grand_rx) = test_subagent_handle(
        pane,
        &parent_turn.session_id,
        &grandchild_turn.child_session_id,
        &grandchild_turn.agent_id,
        dir.clone(),
    );
    grand_handle.parent.session = child_turn.child_session_id.clone();
    grand_handle.root_session = "unrelated-root-to-test-transitive".to_string();
    grand_handle.depth = 2;
    grand_handle.agent_path = "/root/turing/curie".to_string();
    grand_handle.child_assistant_id = grandchild_turn.child_assistant_id.clone();
    grand_handle.child_user_message_id = grandchild_turn.child_user_message_id.clone();
    grand_handle.turn_user_message_ids = vec![grandchild_turn.child_user_message_id.clone()];
    drop(grand_rx);

    let child_key = RequestKey {
        pane,
        session: child_turn.child_session_id.clone(),
        generation: 1,
    };
    let (ask_tx, ask_rx) = oneshot::channel();
    streams.asks.insert(
        child_key.clone(),
        PendingAsk {
            call_id: "ask-1".to_string(),
            reply: ask_tx,
        },
    );
    let (wait_tx, wait_rx) = oneshot::channel();
    streams.hybrid.pending_waits.insert(
        77,
        PendingExternalWait {
            key: child_key,
            workspace: Some(dir.clone()),
            targets: vec!["ext-1".to_string()],
            all: false,
            mode: WaitMode::All,
            timed_out_flag: Arc::new(AtomicBool::new(false)),
            parent_cancelled_flag: Arc::new(AtomicBool::new(false)),
            reply: wait_tx,
        },
    );

    streams
        .subagents
        .insert(child_turn.child_session_id.clone(), child_handle);
    streams
        .subagents
        .insert(grandchild_turn.child_session_id.clone(), grand_handle);
    streams
        .subagent_budgets
        .insert(child_turn.agent_id.clone(), Some(4096));
    streams
        .pinned_subagent_models
        .insert(child_turn.child_session_id.clone(), test_frozen_model());
    streams
        .frozen
        .insert(child_turn.child_session_id.clone(), test_frozen_model());

    let stopped = stop_all_subagents_for_session(
        &mut state,
        &mut streams,
        &persistence,
        None,
        &parent_turn.session_id,
    );
    assert_eq!(stopped, 2);
    assert!(streams.subagents.is_empty());
    assert!(!streams.subagent_budgets.contains_key(&child_turn.agent_id));
    assert!(
        !streams
            .pinned_subagent_models
            .contains_key(&child_turn.child_session_id)
    );
    assert!(!streams.frozen.contains_key(&child_turn.child_session_id));

    assert!(matches!(ask_rx.await, Ok(Err(HostError::Cancelled))));
    assert!(matches!(wait_rx.await, Ok(Err(HostError::Cancelled))));

    let db = persistence.database().expect("db");
    let children = db
        .list_subagents(&dir, &parent_turn.session_id)
        .expect("list children");
    assert_eq!(children[0].status, "cancelled");
    let grand = db
        .list_subagents(&dir, &child_turn.child_session_id)
        .expect("list grand");
    assert_eq!(grand[0].status, "cancelled");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finish_subagent_when_closed_skips_revival_and_normal_terminal_clears_budget() {
    let dir = cleanup_temp_dir("settle-guards");
    let mut state = demo_terminal();
    let pane = state.active_tab().layout.focus();
    let persistence = Persistence::without_database();
    let mut streams = ChatStreams::default();

    // 1. `closed_without_report = true` 即使带 `budget_exceeded = true`，也不得重插 frozen 或复活为 idle。
    let (mut closed_handle, _rx1) =
        test_subagent_handle(pane, "sess-root", "sess-closed", "sub-closed", dir.clone());
    closed_handle.closed_without_report = true;
    closed_handle.max_tokens = Some(100);
    streams
        .subagents
        .insert("sess-closed".to_string(), closed_handle);
    streams
        .frozen
        .insert("sess-closed".to_string(), test_frozen_model());
    streams
        .subagent_budgets
        .insert("sub-closed".to_string(), Some(100));
    streams
        .pinned_subagent_models
        .insert("sess-closed".to_string(), test_frozen_model());
    streams.user_stopped.insert("sub-closed".to_string());

    let settled = finish_subagent_with_billing(
        &mut state,
        &mut streams,
        &persistence,
        RequestKey {
            pane,
            session: "sess-closed".to_string(),
            generation: 1,
        },
        StopReason::Cancelled,
        true,
        None,
        Usage {
            input: Some(200),
            ..Usage::default()
        },
        Usage::default(),
        Default::default(),
    );
    assert!(settled);
    assert!(!streams.frozen.contains_key("sess-closed"));
    assert!(!streams.paused_by_interrupt.contains("sub-closed"));
    assert!(!streams.resumed_subagents.contains("sub-closed"));
    assert!(!streams.subagent_budgets.contains_key("sub-closed"));
    assert!(!streams.pinned_subagent_models.contains_key("sess-closed"));
    assert!(!streams.user_stopped.contains("sub-closed"));

    // 2. 正常完成且无排队继续轮次时，必须释放 `subagent_budgets`。
    let (normal_handle, _rx2) =
        test_subagent_handle(pane, "sess-root", "sess-normal", "sub-normal", dir.clone());
    streams
        .subagents
        .insert("sess-normal".to_string(), normal_handle);
    streams.resumed_subagents.insert("sub-normal".to_string());
    streams
        .subagent_budgets
        .insert("sub-normal".to_string(), Some(4096));

    let normal_settled = finish_subagent_with_billing(
        &mut state,
        &mut streams,
        &persistence,
        RequestKey {
            pane,
            session: "sess-normal".to_string(),
            generation: 1,
        },
        StopReason::Complete,
        false,
        None,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    assert!(normal_settled);
    assert!(!streams.resumed_subagents.contains("sub-normal"));
    assert!(!streams.subagent_budgets.contains_key("sub-normal"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn user_shell_terminal_clears_process_snapshot_and_retain_workspaces_prunes_closed() {
    let dir = cleanup_temp_dir("p1-12-leaks");
    let db = Database::open(&dir.join("lx.db")).expect("open db");
    db.trust_workspace(&dir, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = demo_terminal();
    let open_ws = dir.join("open-ws");
    let closed_ws = dir.join("closed-ws");
    std::fs::create_dir_all(&open_ws).expect("open_ws");
    state.workspaces[0].cwd = Some(open_ws.clone());
    state.workspaces[0].git = None;

    // 1. `inventory::retain_workspaces` 裁剪已关闭工作区的 AGENTS.md / skill / hooks 缓存。
    state.agents_md_inventory.insert(Some(open_ws.clone()), 1);
    state.agents_md_inventory.insert(Some(closed_ws.clone()), 3);
    state.agents_md_sources.insert(
        Some(open_ws.clone()),
        vec![crate::app::state::AgentsMdSourceEntry {
            path: open_ws.join("AGENTS.md"),
            is_global: false,
            is_empty: false,
        }],
    );
    state.agents_md_sources.insert(
        Some(closed_ws.clone()),
        vec![crate::app::state::AgentsMdSourceEntry {
            path: closed_ws.join("AGENTS.md"),
            is_global: false,
            is_empty: false,
        }],
    );
    state
        .skill_inventory
        .insert(Some(open_ws.clone()), StartupCount::default());
    state
        .skill_inventory
        .insert(Some(closed_ws.clone()), StartupCount::default());
    state
        .hooks_catalog
        .insert(open_ws.clone(), HooksCatalogSnapshot::default());
    state
        .hooks_catalog
        .insert(closed_ws.clone(), HooksCatalogSnapshot::default());
    inventory::retain_workspaces(&mut state, std::slice::from_ref(&open_ws));
    assert!(
        state
            .agents_md_inventory
            .contains_key(&Some(open_ws.clone()))
    );
    assert!(
        !state
            .agents_md_inventory
            .contains_key(&Some(closed_ws.clone()))
    );
    assert!(state.agents_md_sources.contains_key(&Some(open_ws.clone())));
    assert!(
        !state
            .agents_md_sources
            .contains_key(&Some(closed_ws.clone()))
    );
    assert!(state.skill_inventory.contains_key(&Some(open_ws.clone())));
    assert!(!state.skill_inventory.contains_key(&Some(closed_ws.clone())));
    assert!(state.hooks_catalog.contains_key(&open_ws));
    assert!(!state.hooks_catalog.contains_key(&closed_ws));

    // 2. `user_shell::handle_process_event` 终态时必须清除 `process_snapshot_at`。
    let mut streams = ChatStreams::default();
    let (proc_tx, _proc_rx) = mpsc::unbounded_channel();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    streams.set_process_sender(proc_tx);
    streams.set_event_sender(ev_tx);

    let pane = state.active_tab().layout.focus();
    let pane_state = state.pane_mut_anywhere(pane).expect("pane");
    pane_state.view = crate::app::state::PaneView::Lx;
    let generation = 1;
    pane_state
        .lx
        .chat
        .pending_shells
        .push(crate::app::state::PendingShell {
            generation,
            revision: 1,
            command: "echo hi".into(),
            session: None,
        });
    state.effects.push(Effect::BeginUserShell {
        pane,
        generation,
        workspace: open_ws.clone(),
        cwd: open_ws.clone(),
        session_id: None,
        command: "echo hi".into(),
        shell: "sh".into(),
        draft_revision: 1,
    });
    let (sender, _rx) = mpsc::unbounded_channel();
    assert!(user_shell::pump_user_shells(
        &mut state,
        &mut streams,
        &sender,
        &persistence,
    ));
    let msg_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .last()
        .expect("user shell message")
        .id
        .clone();

    let mut snap = ProcessSnapshot {
        session_id: 9001,
        command: "echo hi".into(),
        cwd: open_ws.display().to_string(),
        tty: false,
        state: ProcessState::Running,
        exit_code: None,
        started_at_ms: 1,
        ended_at_ms: None,
        tail: "hi\n".into(),
        output_start: 0,
        output_end: 3,
        dropped_bytes: 0,
        origin_call_id: msg_id.clone(),
        background_alive: false,
    };
    user_shell::handle_process_event(
        &mut state,
        &mut streams,
        &persistence,
        &msg_id,
        &snap,
        false,
    );
    assert!(
        !streams.process_snapshot_due(9001, Duration::from_secs(60)),
        "running event should record process_snapshot_at"
    );
    snap.state = ProcessState::Exited { code: Some(0) };
    snap.exit_code = Some(0);
    snap.ended_at_ms = Some(10);
    user_shell::handle_process_event(&mut state, &mut streams, &persistence, &msg_id, &snap, true);
    assert!(
        streams.process_snapshot_due(9001, Duration::from_secs(60)),
        "terminal user_shell event must clear process_snapshot_at"
    );

    cleanup::shutdown_for_exit(&mut state, None, &mut streams, &mut persistence, None, None).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn shutdown_for_exit_stops_runtimes_ptys_and_all_cached_hook_engines_within_budget() {
    let dir = cleanup_temp_dir("full-exit");
    let active_repo = dir.join("active-repo");
    let closed_repo = dir.join("closed-repo");
    std::fs::create_dir_all(&active_repo).expect("active_repo");
    std::fs::create_dir_all(&closed_repo).expect("closed_repo");

    let hooks_file_path = dir.join("hooks.json");
    let mut hooks_file = HooksFile::default();
    hooks_file.hooks.session_end.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: "sleep 2".into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&hooks_file_path, &hooks_file).expect("save hooks");

    let db = Database::open(&dir.join("lx.db")).expect("open db");
    db.trust_workspace(&active_repo, "active").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = demo_terminal();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(active_repo.clone());

    let mut streams = ChatStreams::default();
    let (proc_tx, _proc_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    streams.set_process_sender(proc_tx.clone());
    streams.set_event_sender(ev_tx.clone());
    streams.hooks.set_test_paths_override(HookDiscoveryPaths {
        user_path: Some(hooks_file_path),
        repo_root: Some(active_repo.clone()),
        ..HookDiscoveryPaths::default()
    });

    // 1. 真实运行中的 SessionRuntime 后台进程（sleep 30）与在途 UserShell
    let runtime = streams
        .runtimes
        .get_or_create(active_repo.clone(), "sess-exit-rt", proc_tx);
    let rt_manager = runtime.manager().clone();
    let started = rt_manager
        .exec(
            ExecArgs {
                cmd: "sleep 30".into(),
                workdir: None,
                shell: None,
                login: false,
                tty: false,
                background: true,
                yield_time_ms: 20,
                timeout_ms: Some(30_000),
                max_output_tokens: 4_096,
            },
            &active_repo,
            "call-exit-rt",
        )
        .await
        .expect("spawn runtime process");
    assert_eq!(rt_manager.running_count(), 1);

    // 注册一条 UserShell（sleep 30），验证 shutdown_all_runtimes 会把它收割并落库为 interrupted。
    let pane_state = state.pane_mut_anywhere(pane).expect("pane");
    pane_state.view = crate::app::state::PaneView::Lx;
    let generation = 1;
    pane_state
        .lx
        .chat
        .pending_shells
        .push(crate::app::state::PendingShell {
            generation,
            revision: 1,
            command: "sleep 30".into(),
            session: None,
        });
    state.effects.push(Effect::BeginUserShell {
        pane,
        generation,
        workspace: active_repo.clone(),
        cwd: active_repo.clone(),
        session_id: None,
        command: "sleep 30".into(),
        shell: "sh".into(),
        draft_revision: 1,
    });
    assert!(user_shell::pump_user_shells(
        &mut state,
        &mut streams,
        &ev_tx,
        &persistence,
    ));
    let user_shell_msg_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .last()
        .expect("user shell message")
        .id
        .clone();
    let user_shell_session_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id
        .clone()
        .expect("user shell session id");
    let mut user_shell_spawned = false;
    let spawn_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < spawn_deadline {
        if let Ok(event) = tokio::time::timeout(Duration::from_millis(50), ev_rx.recv()).await
            && let Some(crate::event::AppEvent::UserShellSpawned {
                pane: ev_pane,
                generation: ev_gen,
                message_id,
                process_id,
            }) = event
        {
            user_shell::handle_spawned(
                &mut state,
                &mut streams,
                &persistence,
                ev_pane,
                ev_gen,
                &message_id,
                process_id,
            );
            user_shell_spawned = true;
            break;
        }
    }
    assert!(user_shell_spawned, "user shell must spawn before exit");

    // 2. 一个已提前退出的 PTY（已 try_reap）和一个仍在运行的 PTY。
    let mut sessions = HashMap::new();
    let reaped_pane = PaneId::alloc();
    let mut reaped_pty = PtySession::spawn(reaped_pane, 80, 24, Some(active_repo.clone()), |_| {})
        .expect("spawn reaped pty");
    reaped_pty.write(b"exit 0\n").expect("write exit");
    let reap_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < reap_deadline && !reaped_pty.try_reap() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        reaped_pty.try_reap(),
        "reaped_pty must exit before shutdown"
    );
    sessions.insert(reaped_pane, reaped_pty.into());

    let live_pane = PaneId::alloc();
    let mut live_pty = PtySession::spawn(live_pane, 80, 24, Some(active_repo.clone()), |_| {})
        .expect("spawn live pty");
    let live_pty_pid = live_pty.process_id().expect("live pty pid");
    live_pty.write(b"sleep 30\n").expect("write sleep");
    sessions.insert(live_pane, live_pty.into());

    // 3. Hook 缓存：一个已关会话留下来的引擎（带在途异步任务）+ 一个慢 SessionEnd 引擎。
    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    let closed_engine = streams.hooks.engine_for_repo(Some(&closed_repo));
    let async_aborted = Arc::new(AtomicBool::new(false));
    let drop_flag = DropFlag(Arc::clone(&async_aborted));
    closed_engine.async_pool().spawn_task(async move {
        let _guard = drop_flag;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    streams.hooks.register_turn(
        RequestKey {
            pane,
            session: "sess-active-hook".to_string(),
            generation: 1,
        },
        hooks::TurnHookBinding {
            pane,
            workspace: active_repo.clone(),
            repo_root: Some(active_repo.clone()),
            common: HookContextCommon {
                session_id: "sess-active-hook".to_string(),
                turn_id: Some("1".into()),
                cwd: active_repo.clone(),
                workspace_root: active_repo.clone(),
                model: "m".into(),
                provider: "p".into(),
                permission_mode: "default".into(),
                agent_id: None,
                agent_type: None,
            },
            default_model: None,
            mcp_executor: None,
            cancel: cancel_rx,
        },
    );
    assert_eq!(streams.hooks.cached_engine_count(), 1);

    let started_at = Instant::now();
    let report = cleanup::shutdown_for_exit(
        &mut state,
        Some(&mut sessions),
        &mut streams,
        &mut persistence,
        None,
        None,
    )
    .await;
    assert_eq!(report.pty_sessions, 2);
    assert_eq!(report.runtime_sessions, 2);
    assert!(report.background_processes >= 1);
    assert_eq!(report.hook_sessions, 1);
    assert_eq!(report.hook_engines, 2);
    assert!(report.database_flushed);
    assert_eq!(
        report.format_compact_footer_items(),
        vec![
            "2 PTY".to_string(),
            format!("{} bg proc", report.background_processes),
            "2 hooks".to_string(),
            "db flushed".to_string(),
        ]
    );
    let summary = state
        .exit_cleanup_summary
        .as_deref()
        .expect("exit cleanup summary populated");
    let plain = strip_ansi(summary);
    assert!(plain.contains("lx-tui"));
    assert!(plain.contains(env!("CARGO_PKG_VERSION")));
    assert!(plain.contains("Activity"));
    assert!(plain.contains("lx usage"));
    assert!(plain.contains("Released"));
    assert!(plain.contains("2 PTY · "));
    assert!(plain.contains("bg proc · 2 hooks"));
    let elapsed = started_at.elapsed();
    assert!(
        elapsed < Duration::from_secs(4),
        "shutdown_for_exit took too long: {elapsed:?}"
    );

    assert!(sessions.is_empty());
    let pty_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while crate::platform::process_group_has_members(live_pty_pid)
        && std::time::Instant::now() < pty_deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!crate::platform::process_group_has_members(live_pty_pid));

    assert!(streams.runtimes.sessions().is_empty());
    assert_eq!(rt_manager.running_count(), 0);
    assert!(
        streams.process_snapshot_due(started.session_id, Duration::from_secs(60)),
        "shutdown_all_runtimes must clear process_snapshot_at"
    );

    assert_eq!(streams.hooks.cached_engine_count(), 0);
    assert!(
        async_aborted.load(std::sync::atomic::Ordering::Acquire),
        "cached engine from previously closed session must have its AsyncHookPool shut down even when SessionEnd times out"
    );

    // 验证 UserShell 终态已被 persist_reaped 写入数据库（不再停在 starting/running）。
    let reopened = Database::open(&dir.join("lx.db")).expect("reopen db");
    let msgs = reopened
        .load_chat_session(&active_repo, &user_shell_session_id)
        .expect("load session")
        .expect("session exists");
    let shell_msg = msgs
        .iter()
        .find(|m| m.external_id == user_shell_msg_id)
        .expect("user shell message persisted");
    let shell_record = shell_msg.user_shell.as_ref().expect("user_shell record");
    assert_ne!(shell_record.state, "running");
    assert_ne!(shell_record.state, "starting");

    let _ = std::fs::remove_dir_all(&dir);
}

mod exit_summary;

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for code in chars.by_ref() {
                if ('@'..='~').contains(&code) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

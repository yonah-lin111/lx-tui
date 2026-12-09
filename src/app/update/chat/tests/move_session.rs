//! `/move`（别名 `/mv`）会话迁移交互状态机与端到端联动测试：
//! - 前置守卫（草稿无会话、流式/压缩/Daemon 忙碌、加载中拦截）
//! - 面板打开、`/move ` 自动触发、Tab 切换、过滤、当前项拦截与 `Esc` 关闭
//! - 未信任工作区挂起（`pending_session_move` + `Overlay::TrustWorkspace`）、拒绝回退与信任后自动续迁
//! - 迁移提交后 DB 归属、`◆ Session moved` 历史卡片与外层 `open_workspace_in_background` 不抢焦点

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::state::{
    MoveCandidate, MoveSection, MoveTab, RequestState, SlashPanel, WorkspaceGit,
};
use crate::app::toast::ToastKind;
use crate::daemon::{SessionActivitySummary, SessionRunStatus};
use crate::db::Database;
use crate::db::chat::{CwdSwitchSource, ModelSnapshot, TurnOutcome, Usage};
use crate::db::service::Persistence;
use crate::tiling::PaneId;
use crate::ui::text;

fn type_str(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        crate::app::update::apply_lx_input(state, LxInput::Char(ch));
    }
}

fn bind_active_session(state: &mut AppState, pane: PaneId, session_id: &str) {
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some(session_id.into());
    }
}

struct TempMoveEnv {
    root: PathBuf,
    ws_a: PathBuf,
    ws_b: PathBuf,
    db: Database,
}

impl TempMoveEnv {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "lx-move-state-test-{label}-{}-{nanos:x}-{seq:x}",
            std::process::id()
        ));
        let ws_a = root.join("ws-a");
        let ws_b = root.join("ws-b");
        std::fs::create_dir_all(&ws_a).expect("ws_a");
        std::fs::create_dir_all(&ws_b).expect("ws_b");
        let db = Database::open(&root.join("lx.db")).expect("open db");
        db.trust_workspace(&ws_a, "ws-a").expect("trust ws_a");
        Self {
            root,
            ws_a,
            ws_b,
            db,
        }
    }

    fn seed_session(&self, text: &str) -> String {
        let model = ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        };
        let turn = self
            .db
            .begin_turn(&self.ws_a, None, text, &model)
            .expect("begin");
        self.db
            .finish(
                &self.ws_a,
                &turn.assistant_message_id,
                &[],
                &TurnOutcome::Complete {
                    stop_reason: Some("stop".into()),
                },
                Usage::default(),
            )
            .expect("finish");
        turn.session_id
    }
}

impl Drop for TempMoveEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn move_command_blocks_draft_busy_and_loading_sessions() {
    // 1. 无会话草稿页拦截。
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(crate::app::update::open_move_panel(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    let toast = target.lx.toast.as_ref().expect("warning toast");
    assert_eq!(toast.kind, ToastKind::Warning);
    assert_eq!(toast.message, text::move_ws::LX_MOVE_NO_SESSION);

    // 2. 流式生成中拦截。
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    bind_active_session(&mut state, pane, "ses-busy");
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: "ses-busy".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    };
    assert!(crate::app::update::open_move_panel(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    assert_eq!(
        target.lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::move_ws::LX_MOVE_BUSY)
    );

    // 3. Daemon 后台正在跑该会话同样拦截。
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    bind_active_session(&mut state, pane, "ses-daemon");
    state.daemon.active_sessions.insert(
        "ses-daemon".into(),
        SessionActivitySummary {
            session_id: "ses-daemon".into(),
            workspace: "/ws-a".into(),
            title: "Running".into(),
            status: SessionRunStatus::Running,
            generation: 1,
            started_at_ms: 1_000,
            phase_label: "Thinking".into(),
        },
    );
    assert!(crate::app::update::open_move_panel(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(text::move_ws::LX_MOVE_BUSY)
    );

    // 4. 会话加载中拦截。
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    bind_active_session(&mut state, pane, "ses-load");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;
    assert!(crate::app::update::open_move_panel(&mut state, pane));
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(text::LX_CHAT_SESSION_BUSY)
    );
}

#[test]
fn move_panel_opens_via_command_and_prefix_switches_tabs_filters_and_guards_current() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    bind_active_session(&mut state, pane, "ses-1");

    // 1. 输入 `/move` + Enter 打开 MovePanel 并入队 LoadMoveCandidates。
    type_str(&mut state, "/move");
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref(),
        Some(SlashPanel::Commands { .. })
    ));
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref(),
        Some(SlashPanel::Move(_))
    ));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::LoadMoveCandidates { pane: p } if *p == pane))
    );

    // 回填双 Tab 候选：Tab 1 包含当前目录，Tab 2 包含两个工作区。
    let switched = vec![MoveCandidate {
        name: "current-ws".into(),
        target_path: PathBuf::from("/ws/a"),
        repo_key: PathBuf::from("/ws/a"),
        git_branch: Some("main".into()),
        section: MoveSection::Switched,
        is_current: true,
    }];
    let workspaces = vec![
        MoveCandidate {
            name: "alpha".into(),
            target_path: PathBuf::from("/ws/alpha"),
            repo_key: PathBuf::from("/ws/alpha"),
            git_branch: Some("dev".into()),
            section: MoveSection::ActiveWorkspaces,
            is_current: false,
        },
        MoveCandidate {
            name: "beta".into(),
            target_path: PathBuf::from("/ws/beta"),
            repo_key: PathBuf::from("/ws/beta"),
            git_branch: None,
            section: MoveSection::HistoryWorkspaces,
            is_current: false,
        },
    ];
    assert!(crate::app::update::apply_move_candidates(
        &mut state, pane, switched, workspaces,
    ));

    // 2. 选中当前目录确认 -> 提示已在此工作区且不派发迁移。
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::PrepareMoveSessionWorkspace { .. }))
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(text::move_ws::LX_MOVE_ALREADY_THERE)
    );

    // 3. 输入 `/mv ` 自动打开带前缀过滤的面板，退格退回 Commands，再重新打开并切 Tab 过滤选 `beta`。
    type_str(&mut state, "/mv be");
    match state.pane_anywhere(pane).expect("pane").lx.slash.as_ref() {
        Some(SlashPanel::Move(panel)) => {
            assert!(panel.opened_with_prefix);
            assert_eq!(panel.query, "be");
        }
        other => panic!("expected Move panel, got {other:?}"),
    }
    crate::app::update::apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        match state.pane_anywhere(pane).expect("pane").lx.slash.as_ref() {
            Some(SlashPanel::Move(p)) => Some(p.tab),
            _ => None,
        },
        Some(MoveTab::Workspaces)
    );
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
    assert!(state.pane_anywhere(pane).expect("pane").lx.input.is_empty());

    // 4. `/move ` 退格删掉空格退回 Commands 面板。
    type_str(&mut state, "/move ");
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref(),
        Some(SlashPanel::Move(_))
    ));
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash.as_ref(),
        Some(SlashPanel::Commands { .. })
    ));

    // 5. 直接 `try_send` `/move` 绝不发送给 LLM。
    state.effects.clear();
    assert!(try_send(&mut state, pane));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. }))
    );
}

#[test]
fn untrusted_move_suspends_and_either_cancels_to_pane_toast_or_commits_on_trust() {
    let env = TempMoveEnv::new("trust-flow");
    let sid = env.seed_session("hi move");
    let canon_a = std::fs::canonicalize(&env.ws_a).expect("canon a");
    let canon_b = std::fs::canonicalize(&env.ws_b).expect("canon b");

    let mut state = AppState::standalone_lx();
    state.models = models_with(Some("high"));
    state.workspaces[0].cwd = Some(canon_a.clone());
    let pane = state.standalone_pane_id().expect("pane");
    state.pane_mut_anywhere(pane).expect("pane").cwd = Some(canon_a.clone());
    bind_active_session(&mut state, pane, &sid);

    let mut persistence = Persistence::with_database(
        Database::open(&env.root.join("lx.db")).expect("reopen for persistence"),
    );

    // 1. 未信任目标触发 Overlay::TrustWorkspace + pending_session_move。
    crate::event::chat::session_move::on_prepared(
        &mut state,
        &persistence,
        pane,
        sid.clone(),
        canon_b.clone(),
        canon_b.clone(),
        Ok(()),
    );
    assert!(matches!(state.overlay, Some(Overlay::TrustWorkspace(_))));
    assert_eq!(
        state
            .pending_session_move
            .as_ref()
            .map(|p| (&p.session_id, &p.repo_key)),
        Some((&sid, &canon_b))
    );

    // 2. 用户拒绝信任：清空 pending_session_move，Toast 回到 lx 窗格内且全局 toast 为 None。
    crate::app::update::apply_trust_decision(&mut state, false);
    assert!(state.overlay.is_none());
    assert!(state.pending_session_move.is_none());
    assert!(state.toast.is_none());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| (t.kind, t.message.as_str())),
        Some((ToastKind::Warning, text::move_ws::LX_MOVE_CANCELLED))
    );

    // 3. 再次触发并同意信任：落库信任并续发 CommitMoveSessionWorkspace。
    crate::event::chat::session_move::on_prepared(
        &mut state,
        &persistence,
        pane,
        sid.clone(),
        canon_b.clone(),
        canon_b.clone(),
        Ok(()),
    );
    state.effects.clear();
    crate::app::update::apply_trust_decision(&mut state, true);
    assert!(state.overlay.is_none());
    assert!(state.pending_session_move.is_none());
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::GrantTrust { path, .. } if path == &canon_b))
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::CommitMoveSessionWorkspace {
            pane: p,
            session_id,
            target_path,
            repo_key,
        } if *p == pane && session_id == &sid && target_path == &canon_b && repo_key == &canon_b
    )));

    // 泵送 GrantTrust 后提交迁移。
    persistence.pump(&mut state);
    assert!(persistence.is_trusted(&canon_b));

    let mut streams = crate::event::chat::ChatStreams::default();
    crate::event::chat::session_move::on_commit_ready(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        sid.clone(),
        canon_b.clone(),
        canon_b.clone(),
        None,
        Some(canon_b.clone()),
        Ok(()),
    );

    // 验证：standalone 工作区路径、chat_session_key、cwd_switch(Move)、pending_open_workspace_osc 与 Toast。
    assert_eq!(state.workspaces[0].cwd.as_ref(), Some(&canon_b));
    assert_eq!(
        state.chat_session_key_for_pane(pane).as_ref(),
        Some(&canon_b)
    );
    assert_eq!(state.pending_open_workspace_osc.as_ref(), Some(&canon_b));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.cwd_switch.switches.iter().any(
        |sw| sw.source == CwdSwitchSource::Move && std::path::Path::new(&sw.to_cwd) == canon_b
    ));
    let toast = target.lx.toast.as_ref().expect("move succeeded toast");
    assert_eq!(toast.kind, ToastKind::Default);
    assert!(toast.message.contains("Session moved to"));
}

#[test]
fn open_workspace_in_background_appends_without_stealing_active_workspace_or_focus() {
    let env = TempMoveEnv::new("bg-open");
    let wt = env.root.join("ws-b-wt");
    std::fs::create_dir_all(&wt).expect("wt");

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(env.ws_a.clone());
    state.active_workspace = 0;
    let original_focus = state.focused;
    let original_pane = state.active_tab().layout.focus();

    // 1. 已打开的工作区静默 no-op。
    assert!(!crate::app::update::open_workspace_in_background(
        &mut state,
        env.ws_a.clone(),
        None,
    ));
    assert_eq!(state.workspaces.len(), 1);

    // 2. 后台打开 linked worktree 时自动补开主仓库且保持 active_workspace 与焦点不变。
    let git = WorkspaceGit {
        repo_root: env.ws_b.clone(),
        checkout_path: wt.clone(),
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("main".into()),
    };
    assert!(crate::app::update::open_workspace_in_background(
        &mut state,
        wt.clone(),
        Some(git),
    ));
    assert_eq!(state.workspaces.len(), 3);
    assert_eq!(state.active_workspace, 0);
    assert_eq!(state.focused, original_focus);
    assert_eq!(state.active_tab().layout.focus(), original_pane);
    // 新开后台工作区保持懒启动（pty_active = false）。
    assert!(!state.workspaces[1].pty_active);
    assert!(!state.workspaces[2].pty_active);
}

#[tokio::test]
async fn load_move_candidates_filters_remote_normalizes_worktrees_and_probes_switched_git() {
    use std::process::Command;

    let env = TempMoveEnv::new("load-candidates");
    let main_repo = env.root.join("repo-main");
    let wt_feat = env.root.join("repo-wt-feat");
    let wt_unvisited = env.root.join("repo-wt-other");
    let plain_ws = env.root.join("plain-notes");
    std::fs::create_dir_all(&main_repo).expect("mkdir main");
    std::fs::create_dir_all(&plain_ws).expect("mkdir plain");

    let run_git = |cwd: &std::path::Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&main_repo, &["init"]);
    run_git(&main_repo, &["config", "user.email", "test@example.com"]);
    run_git(&main_repo, &["config", "user.name", "Tester"]);
    std::fs::write(main_repo.join("README.md"), "hi\n").expect("write readme");
    run_git(&main_repo, &["add", "README.md"]);
    run_git(&main_repo, &["commit", "-m", "init"]);
    run_git(
        &main_repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/move",
            wt_feat.to_str().unwrap(),
        ],
    );
    // 盘上另有一个未登记在 workspace_open/history 的 worktree，绝不能被 Workspaces Tab 展开。
    run_git(
        &main_repo,
        &[
            "worktree",
            "add",
            "-b",
            "other-wt",
            wt_unvisited.to_str().unwrap(),
        ],
    );

    let canon_main = std::fs::canonicalize(&main_repo).expect("canon main");
    let canon_wt_feat = std::fs::canonicalize(&wt_feat).expect("canon wt_feat");
    let canon_plain = std::fs::canonicalize(&plain_ws).expect("canon plain");

    env.db
        .trust_workspace(&canon_main, "MainRepoCustom")
        .expect("trust main");
    env.db
        .hide_workspace(&env.ws_a)
        .expect("hide ws_a to test workspace_hidden filtering");
    env.db
        .record_workspace_open(&canon_wt_feat, "feat-wt")
        .expect("record wt_feat");
    env.db
        .record_workspace_open(&canon_plain, "plain-notes")
        .expect("record plain");
    env.db
        .record_workspace_open(std::path::Path::new("remote://prod"), "prod")
        .expect("record remote");

    // 仅 Active 含 linked worktree (`wt_feat`) 与 remote；History 含 `canon_main` 与 `canon_plain`。
    use crate::db::workspace_active::{PersistedActiveWorkspaces, PersistedOpenWorkspace};
    env.db
        .save_active_workspaces(&PersistedActiveWorkspaces {
            open: vec![
                PersistedOpenWorkspace {
                    path: std::path::PathBuf::from("remote://prod"),
                    name: "prod".into(),
                    is_active: false,
                    is_remote: true,
                },
                PersistedOpenWorkspace {
                    path: canon_wt_feat.clone(),
                    name: "feat-wt".into(),
                    is_active: true,
                    is_remote: false,
                },
            ],
            groups: Vec::new(),
        })
        .expect("save active");

    let db_path = env.root.join("lx.db");
    let persistence =
        Persistence::with_database_at(Database::open(&db_path).expect("open db"), db_path);

    let mut state = AppState::standalone_lx();
    state.workspaces[0].cwd = Some(canon_main.clone());
    let pane = state.standalone_pane_id().expect("pane");
    state.pane_mut_anywhere(pane).expect("pane").cwd = Some(canon_main.clone());
    bind_active_session(&mut state, pane, "ses-git");
    // 会话历史曾 /cd 到 wt_feat，如今在 Switched Tab 应探测出 repo_key=canon_main 与分支名。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .cwd_switch
        .record_visited_cwd(canon_wt_feat.clone());

    assert!(crate::app::update::open_move_panel(&mut state, pane));

    let mut streams = crate::event::chat::ChatStreams::default();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    streams.set_event_sender(tx.clone());
    crate::event::chat::pump_chat_streams(&mut state, &mut streams, &tx, &persistence);

    let ev = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("load move candidates timeout")
        .expect("event");
    let mut sessions = std::collections::HashMap::new();
    crate::event::handle_app_event(ev, &mut state, &mut sessions, &mut streams, &persistence);

    let Some(SlashPanel::Move(panel)) = state.pane_anywhere(pane).and_then(|p| p.lx.slash.as_ref())
    else {
        panic!("MovePanel should still be open");
    };
    assert!(!panel.loading);
    // Switched Tab：保留 linked worktree 的 target_path，repo_key 归一到主仓，且带分支。
    assert_eq!(panel.switched.len(), 1);
    assert_eq!(panel.switched[0].target_path, canon_wt_feat);
    assert_eq!(panel.switched[0].repo_key, canon_main);
    assert_eq!(panel.switched[0].git_branch.as_deref(), Some("feat/move"));

    // Workspaces Tab：Active 的 `wt_feat` 归一到主仓 `MainRepoCustom` 并去重 History 的主仓，
    // 严格排除 remote，绝不展开磁盘上未打开的 `wt_unvisited`，仅剩主仓（Active）+ `plain-notes`（History）。
    assert_eq!(panel.workspaces.len(), 2, "{:?}", panel.workspaces);
    assert_eq!(panel.workspaces[0].target_path, canon_main);
    assert_eq!(panel.workspaces[0].repo_key, canon_main);
    assert_eq!(panel.workspaces[0].name, "MainRepoCustom");
    assert_eq!(panel.workspaces[0].section, MoveSection::ActiveWorkspaces);
    assert!(panel.workspaces[0].is_current);

    assert_eq!(panel.workspaces[1].target_path, canon_plain);
    assert_eq!(panel.workspaces[1].section, MoveSection::HistoryWorkspaces);
}

#[test]
fn pending_session_move_clears_on_close_overlay_new_session_and_close_pane() {
    let mut state = AppState::demo_lx();
    let pane = state.workspaces[0].tabs[0].layout.focus();
    let target = PathBuf::from("/tmp/target-ws");

    // 1. close_overlay 清理 pending_session_move。
    begin_move_session_trust_prompt(
        &mut state,
        pane,
        "s1".into(),
        target.clone(),
        target.clone(),
    );
    assert!(state.pending_session_move.is_some());
    crate::app::update::close_overlay(&mut state);
    assert!(state.pending_session_move.is_none());

    // 2. new_session 清理对应窗格的 pending_session_move。
    begin_move_session_trust_prompt(
        &mut state,
        pane,
        "s1".into(),
        target.clone(),
        target.clone(),
    );
    assert!(state.pending_session_move.is_some());
    assert!(crate::app::update::new_session(&mut state, pane));
    assert!(state.pending_session_move.is_none());

    // 3. close_pane 清理对应窗格的 pending_session_move。
    assert!(crate::app::update::split_pane(
        &mut state,
        0,
        0,
        pane,
        ratatui::layout::Direction::Horizontal,
    ));
    let pane2 = state.workspaces[0].tabs[0].layout.focus();
    assert_ne!(pane2, pane);
    begin_move_session_trust_prompt(&mut state, pane2, "s2".into(), target.clone(), target);
    assert!(state.pending_session_move.is_some());
    crate::app::update::close_pane(&mut state, 0, 0, pane2);
    assert!(state.pending_session_move.is_none());
}

#[test]
fn sync_lx_inventory_prefers_session_workspace_override_in_multi_workspace_mode() {
    let mut state = AppState::demo_lx();
    let old_ws = PathBuf::from("/tmp/old-ws");
    let new_ws = PathBuf::from("/tmp/new-ws");
    state.workspaces[0].cwd = Some(old_ws.clone());
    let pane = state.workspaces[0].tabs[0].layout.focus();

    state.agents_md_inventory.insert(Some(old_ws.clone()), 1);
    state.agents_md_inventory.insert(Some(new_ws.clone()), 3);
    state.skill_inventory.insert(
        Some(old_ws),
        crate::app::state::StartupCount {
            total: 2,
            ..Default::default()
        },
    );
    state.skill_inventory.insert(
        Some(new_ws.clone()),
        crate::app::state::StartupCount {
            total: 5,
            ..Default::default()
        },
    );
    state.mcp_inventory.insert(
        new_ws.clone(),
        crate::app::state::StartupCount {
            total: 4,
            ready: 4,
            ..Default::default()
        },
    );

    state.sync_lx_inventory();
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .startup
            .agents_md,
        1
    );

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .session_workspace_override = Some(new_ws);
    state.sync_lx_inventory();
    let startup = state.pane_anywhere(pane).expect("pane").lx.startup;
    assert_eq!(startup.agents_md, 3);
    assert_eq!(startup.skills.total, 5);
    assert_eq!(startup.mcp.total, 4);
}

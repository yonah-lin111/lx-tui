use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::app::state::{AppState, GitRetry, Workspace, WorkspaceGit};
use crate::app::update::{self, GitRefresh, ResolvedWorkspaceGit};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::tiling::PaneId;

use super::{
    GIT_AUTO_REFRESH_INTERVAL, GIT_EVENT_DEBOUNCE, GitRefreshGuard, GitRefreshMonitor,
    query_key_for_cwd,
};
use crate::event::AppEvent;

fn git_info(repo_root: &Path, checkout: &Path, linked: bool, branch: &str) -> WorkspaceGit {
    WorkspaceGit {
        repo_root: repo_root.to_path_buf(),
        checkout_path: checkout.to_path_buf(),
        is_linked: linked,
        branch: Some(branch.to_string()),
        main_branch: Some("main".to_string()),
    }
}

fn stub_resolved(cwd: &Path) -> GitRefresh {
    GitRefresh::Resolved(ResolvedWorkspaceGit {
        checkout: None,
        repo_root: Some(cwd.to_path_buf()),
        worktrees: Vec::new(),
    })
}

fn recv_git_event(rx: &mut mpsc::UnboundedReceiver<AppEvent>) -> (PathBuf, PathBuf, GitRefresh) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match rx.try_recv() {
            Ok(AppEvent::GitRefreshed {
                query_key,
                cwd,
                result,
            }) => return (query_key, cwd, result),
            Ok(_) => continue,
            Err(mpsc::error::TryRecvError::Empty) => {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for AppEvent::GitRefreshed"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {
                panic!("event channel disconnected unexpectedly");
            }
        }
    }
}

fn setup_repo_state(root: &Path) -> (AppState, PaneId) {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(root.to_path_buf());
    state.workspaces[0].git = Some(git_info(root, root, false, "main"));
    (state, pane)
}

#[test]
fn idle_periodic_refresh_runs_every_5s_and_dedups_multi_worktree_repo() {
    let root = PathBuf::from("/repo-a");
    let wt_feat = PathBuf::from("/repo-a/.worktrees/feat");
    let non_git = PathBuf::from("/plain-dir");

    // 刻意把 linked worktree 放在索引 0、主 checkout 放在索引 1，验证去重时优先选择主 checkout。
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(wt_feat.clone());
    state.workspaces[0].git = Some(git_info(&root, &wt_feat, true, "feat"));

    let mut main_ws = Workspace::single_terminal("main".into(), Some(root.clone()));
    main_ws.git = Some(git_info(&root, &root, false, "main"));
    state.workspaces.push(main_ws);

    let plain_ws = Workspace::single_terminal("plain".into(), Some(non_git));
    state.workspaces.push(plain_ws);

    let mut monitor = GitRefreshMonitor::default();
    let t0 = Instant::now();

    // 首次空闲调度：同仓库 2 个 worktree 合并为 1 次主 checkout 查询；非 git 工作区不参与 5s 轮询。
    monitor.schedule_due_refreshes(&mut state, t0);
    assert_eq!(state.git_requests, vec![root.clone()]);
    state.git_requests.clear();

    let next = monitor.next_deadline(&state).expect("5s deadline");
    assert_eq!(next, t0 + GIT_AUTO_REFRESH_INTERVAL);

    // 4.9s 未到期：不重复派发。
    monitor.schedule_due_refreshes(&mut state, t0 + Duration::from_millis(4900));
    assert!(state.git_requests.is_empty());

    // 满 5s 到期：再次为同一仓库派发 1 次主 checkout 查询。
    let t1 = t0 + GIT_AUTO_REFRESH_INTERVAL;
    monitor.schedule_due_refreshes(&mut state, t1);
    assert_eq!(state.git_requests, vec![root]);
}

#[test]
fn single_flight_blocks_duplicates_until_finish_or_guard_drop() {
    let root = PathBuf::from("/repo-single-flight");
    let (mut state, _pane) = setup_repo_state(&root);
    let mut monitor = GitRefreshMonitor::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let t0 = Instant::now();

    // 第一次派发进入 inflight。
    monitor.schedule_due_refreshes(&mut state, t0);
    monitor.pump_requests_with(&mut state, &tx, t0, stub_resolved);
    let (qkey, cwd, res) = recv_git_event(&mut rx);
    assert_eq!(qkey, root);
    assert_eq!(cwd, root);
    assert!(monitor.inflight.contains(&root));

    // 在途期间：next_deadline 跳过该键避免空转；10s 后周期与手动 request 均不重入。
    assert!(monitor.next_deadline(&state).is_none());
    monitor.schedule_due_refreshes(&mut state, t0 + Duration::from_secs(10));
    update::request_git_refresh(&mut state, &root);
    monitor.pump_requests_with(&mut state, &tx, t0 + Duration::from_secs(10), stub_resolved);
    assert!(rx.try_recv().is_err(), "在途期间不得重复 spawn");

    // 回投 finish_refresh 后立即释放单飞行，恢复可调度。
    monitor.finish_refresh(&qkey, &res);
    assert!(!monitor.inflight.contains(&root));
    monitor.schedule_due_refreshes(&mut state, t0 + Duration::from_secs(10));
    assert_eq!(state.git_requests, vec![root.clone()]);
    state.git_requests.clear();

    // 验证 GitRefreshGuard 在未调用 finish（模拟 panic unwind）时自动回投 Failed 并可释放 inflight。
    let panic_key = PathBuf::from("/repo-panic-guard");
    monitor.inflight.insert(panic_key.clone());
    {
        let _guard = GitRefreshGuard::new(tx.clone(), panic_key.clone(), panic_key.clone());
    }
    let (guard_key, guard_cwd, guard_res) = recv_git_event(&mut rx);
    assert_eq!(guard_key, panic_key);
    assert_eq!(guard_cwd, panic_key);
    assert_eq!(guard_res, GitRefresh::Failed);
    monitor.finish_refresh(&guard_key, &guard_res);
    assert!(!monitor.inflight.contains(&panic_key));
}

#[test]
fn working_to_idle_debounce_schedules_pending_retry_without_dropping_refresh() {
    let root = PathBuf::from("/repo-debounce");
    let (mut state, pane) = setup_repo_state(&root);
    state.pane_mut_anywhere(pane).expect("pane").agent = Some(PaneAgentSnapshot {
        kind: AgentKind::Claude,
        state: AgentState::Working,
        title: None,
    });
    let mut monitor = GitRefreshMonitor::default();
    let t0 = Instant::now();
    monitor.schedule_due_refreshes(&mut state, t0);
    assert_eq!(state.git_requests, vec![root.clone()]);
    state.git_requests.clear();

    // 0.3s 后变为 Idle：落在 1s 去抖窗口内，必须登记 pending_urgent 并在到期后补发。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .agent
        .as_mut()
        .expect("agent")
        .state = AgentState::Idle;
    let t1 = t0 + Duration::from_millis(300);
    monitor.schedule_due_refreshes(&mut state, t1);
    assert!(state.git_requests.is_empty());
    let deadline = monitor.next_deadline(&state).expect("pending deadline");
    assert_eq!(deadline, t0 + GIT_EVENT_DEBOUNCE);

    let t2 = t0 + GIT_EVENT_DEBOUNCE;
    monitor.schedule_due_refreshes(&mut state, t2);
    assert_eq!(state.git_requests, vec![root]);
    assert_eq!(
        monitor.next_deadline(&state),
        Some(t2 + GIT_AUTO_REFRESH_INTERVAL)
    );
}

#[test]
fn focus_gained_and_workspace_switch_refresh_git_and_probe_non_git() {
    let root = PathBuf::from("/repo-focus");
    let wt_feat = PathBuf::from("/repo-focus/.worktrees/feat");
    let non_git = PathBuf::from("/fresh-dir");

    let (mut state, _pane) = setup_repo_state(&root);
    let mut linked = Workspace::single_terminal("feat".into(), Some(wt_feat.clone()));
    linked.git = Some(git_info(&root, &wt_feat, true, "feat"));
    state.workspaces.push(linked);
    state.workspaces.push(Workspace::single_terminal(
        "plain".into(),
        Some(non_git.clone()),
    ));

    let mut monitor = GitRefreshMonitor::default();
    let t0 = Instant::now();
    // 建立基线：仅刷新 git 仓库，不探测非 git 目录。
    monitor.schedule_due_refreshes(&mut state, t0);
    assert_eq!(state.git_requests, vec![root.clone()]);
    state.git_requests.clear();

    // FocusGained 在 1s 去抖后触发：git 仓库去重刷新 1 次，且非 git 工作区补发 1 次探测（发现 git init）。
    let t1 = t0 + Duration::from_secs(2);
    monitor.on_focus_gained(&mut state, t1);
    assert_eq!(state.git_requests, vec![root.clone(), non_git.clone()]);
    state.git_requests.clear();

    // 0.3s 后再次 FocusGained：被 1s 去抖拦截进 pending_urgent，并在到期后补发。
    let t2 = t1 + Duration::from_millis(300);
    monitor.on_focus_gained(&mut state, t2);
    assert!(state.git_requests.is_empty());
    assert_eq!(monitor.next_deadline(&state), Some(t1 + GIT_EVENT_DEBOUNCE));
    monitor.schedule_due_refreshes(&mut state, t1 + GIT_EVENT_DEBOUNCE);
    assert_eq!(state.git_requests.len(), 2);
    assert!(state.git_requests.contains(&root));
    assert!(state.git_requests.contains(&non_git));
    state.git_requests.clear();

    // 切换激活工作区到非 git 工作区（索引 2）：触发一次非 git 探测。
    let t3 = t1 + Duration::from_secs(3);
    state.active_workspace = 2;
    monitor.schedule_due_refreshes(&mut state, t3);
    assert_eq!(state.git_requests, vec![non_git.clone()]);
    state.git_requests.clear();

    // 切换激活工作区到 linked worktree（索引 1）：按 repo_root 优先刷新主 checkout。
    let t4 = t3 + Duration::from_secs(2);
    state.active_workspace = 1;
    monitor.schedule_due_refreshes(&mut state, t4);
    assert_eq!(state.git_requests, vec![root]);
}

#[test]
fn finish_refresh_releases_only_query_key_preserving_concurrent_repo_root_and_prunes_closed() {
    let link = PathBuf::from("/symlink/repo");
    let canonical = PathBuf::from("/real/repo");
    let mut monitor = GitRefreshMonitor::default();
    let t0 = Instant::now();
    monitor.inflight.insert(link.clone());
    monitor.inflight.insert(canonical.clone());
    monitor.last_refresh_at.insert(link.clone(), t0);

    let resolved = GitRefresh::Resolved(ResolvedWorkspaceGit {
        checkout: Some(git_info(&canonical, &canonical, false, "main")),
        repo_root: Some(canonical.clone()),
        worktrees: Vec::new(),
    });
    monitor.finish_refresh(&link, &resolved);
    assert!(!monitor.inflight.contains(&link));
    assert!(
        monitor.inflight.contains(&canonical),
        "query_key != repo_root 完成时不得误删并发在途的 repo_root 单飞行锁"
    );
    assert_eq!(monitor.last_refresh_at.get(&canonical), Some(&t0));

    monitor.finish_refresh(&canonical, &resolved);
    assert!(monitor.inflight.is_empty());

    // 关闭工作区后陈旧记录被清理。
    let mut empty = AppState::demo();
    empty.workspaces[0].cwd = None;
    empty.workspaces[0].git = None;
    monitor
        .pending_urgent
        .insert(canonical.clone(), (t0, canonical));
    monitor.schedule_due_refreshes(&mut empty, t0 + Duration::from_secs(1));
    assert!(monitor.last_refresh_at.is_empty());
    assert!(monitor.pending_urgent.is_empty());
}

#[test]
fn next_deadline_skips_git_workspace_without_cwd_and_query_key_matches_checkout_path() {
    let root = PathBuf::from("/repo-no-cwd");
    let checkout = PathBuf::from("/repo-no-cwd/.worktrees/feat");

    let mut state = AppState::demo();
    state.workspaces[0].cwd = None;
    state.workspaces[0].git = Some(git_info(&root, &checkout, true, "feat"));

    let monitor = GitRefreshMonitor::default();
    assert!(
        monitor.next_deadline(&state).is_none(),
        "git.is_some() 但 cwd.is_none() 时不得返回立即到期 deadline 引发忙轮询"
    );
    assert_eq!(
        query_key_for_cwd(&state, &checkout),
        root,
        "query_key_for_cwd 应匹配 git.checkout_path 并归一到 repo_root"
    );
}

#[test]
fn periodic_refresh_skips_unexpired_git_retry_backoff_and_resumes_after_expiry() {
    let root = PathBuf::from("/repo-backoff");
    let wt_feat = PathBuf::from("/repo-backoff/.worktrees/feat");
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(wt_feat.clone());
    state.workspaces[0].git = Some(git_info(&root, &wt_feat, true, "feat"));

    let mut monitor = GitRefreshMonitor::default();
    let t0 = Instant::now();
    monitor.schedule_due_refreshes(&mut state, t0);
    assert_eq!(state.git_requests, vec![wt_feat.clone()]);
    state.git_requests.clear();

    // 在 5s 周期到期前设置退避至 t0 + 12s（登记在 refresh_cwd 上）。
    let backoff_until = t0 + Duration::from_secs(12);
    state.git_retry.insert(
        wt_feat.clone(),
        GitRetry {
            attempts: 3,
            next_at: backoff_until,
        },
    );

    // t0 + 6s：虽已超过 5s，但仍处于 git_retry 退避期内，周期刷新必须跳过且 next_deadline 对齐退避时刻。
    let t_during = t0 + Duration::from_secs(6);
    monitor.schedule_due_refreshes(&mut state, t_during);
    assert!(
        state.git_requests.is_empty(),
        "退避期内 5s 周期刷新应避让 git_retry"
    );
    assert_eq!(monitor.next_deadline(&state), Some(backoff_until));

    // t0 + 12s：退避到期后允许周期刷新继续派发。
    monitor.schedule_due_refreshes(&mut state, backoff_until);
    assert_eq!(state.git_requests, vec![wt_feat]);
    state.git_requests.clear();

    // 同样校验登记在 repo_root 上的未到期退避。
    let root_backoff = backoff_until + Duration::from_secs(10);
    state.git_retry.clear();
    state.git_retry.insert(
        root,
        GitRetry {
            attempts: 2,
            next_at: root_backoff,
        },
    );
    monitor.schedule_due_refreshes(&mut state, backoff_until + Duration::from_secs(6));
    assert!(state.git_requests.is_empty());
    assert_eq!(monitor.next_deadline(&state), Some(root_backoff));
}

#[test]
fn workspace_switch_tracks_stable_identity_across_close_and_reorder() {
    let dir_a = PathBuf::from("/plain-a");
    let dir_b = PathBuf::from("/plain-b");
    let dir_c = PathBuf::from("/plain-c");

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(dir_a);
    state.workspaces[0].git = None;
    state
        .workspaces
        .push(Workspace::single_terminal("b".into(), Some(dir_b.clone())));
    state
        .workspaces
        .push(Workspace::single_terminal("c".into(), Some(dir_c.clone())));
    state.active_workspace = 1;

    let mut monitor = GitRefreshMonitor::default();
    let t0 = Instant::now();
    monitor.schedule_due_refreshes(&mut state, t0);
    assert!(state.git_requests.is_empty());

    // 关闭前面的工作区 0：原工作区 b 从索引 1 平移到索引 0，但仍是同一工作区，不得误触发切换刷新。
    state.workspaces.remove(0);
    state.active_workspace = 0;
    let t1 = t0 + Duration::from_secs(2);
    monitor.schedule_due_refreshes(&mut state, t1);
    assert!(
        state.git_requests.is_empty(),
        "仅因前序工作区关闭导致下标平移时，不得误触发工作区切换刷新"
    );

    // 关闭当前激活的工作区 0（b）：原工作区 c 顶到索引 0（下标仍是 0 但身份已变），必须触发探测刷新。
    state.workspaces.remove(0);
    state.active_workspace = 0;
    let t2 = t1 + Duration::from_secs(2);
    monitor.schedule_due_refreshes(&mut state, t2);
    assert_eq!(
        state.git_requests,
        vec![dir_c],
        "关闭激活工作区后下标未变但身份改变，必须触发新激活工作区刷新"
    );
}

#[test]
fn pump_requests_queues_external_refresh_into_pending_urgent_when_already_inflight() {
    let root = PathBuf::from("/repo-inflight-queue");
    let (mut state, _pane) = setup_repo_state(&root);
    let mut monitor = GitRefreshMonitor::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let t0 = Instant::now();

    // 1. 先派发一次在途刷新。
    update::request_git_refresh(&mut state, &root);
    monitor.pump_requests_with(&mut state, &tx, t0, stub_resolved);
    let (qkey, _, res) = recv_git_event(&mut rx);
    assert!(monitor.inflight.contains(&root));
    assert!(monitor.pending_urgent.is_empty());

    // 2. 在途期间（仅 0.2s 后，尚在 5s 周期内）外部再次调用 request_git_refresh：
    //    不得静默丢弃，应转入 pending_urgent 待在途完成后补刷。
    let t1 = t0 + Duration::from_millis(200);
    update::request_git_refresh(&mut state, &root);
    monitor.pump_requests_with(&mut state, &tx, t1, stub_resolved);
    assert!(rx.try_recv().is_err(), "在途期间不得并发重入");
    assert!(
        monitor.pending_urgent.contains_key(&root),
        "在途期间到来的外部刷新请求必须登记进 pending_urgent"
    );

    // 3. 在途刷新结束后，即使仍在 5s 周期内，schedule_due_refreshes 也应立刻补发。
    monitor.finish_refresh(&qkey, &res);
    monitor.schedule_due_refreshes(&mut state, t1);
    assert_eq!(state.git_requests, vec![root]);
}

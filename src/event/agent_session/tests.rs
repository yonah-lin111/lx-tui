//! 后台会话同步兜底守卫与单飞行状态复位测试。

use super::*;

#[test]
fn sync_completion_guard_resets_inflight_sync_and_preserves_baseline_on_unwind() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut initial = HashMap::new();
    initial.insert(("/repo".to_string(), AgentKind::OpenCode), 1_000);

    let mut tracker = AgentSessionTracker {
        inflight_sync: true,
        sync_generation: 7,
        last_seen_ts: initial.clone(),
        ..Default::default()
    };

    let guard = SyncCompletionGuard::new(tx, 7, initial.clone());
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _active_guard = guard;
        panic!("simulated background discovery panic");
    }));
    assert!(outcome.is_err(), "模拟后台任务异常 unwind");

    let event = rx.try_recv().expect("unwind 后必须回投兜底同步事件");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("应回投 AgentSessionSynced 事件");
    };
    assert_eq!(generation, 7);
    assert!(updates.is_empty());
    assert_eq!(last_seen_ts, initial);

    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);
    assert!(
        !tracker.inflight_sync,
        "inflight_sync 必须复位，不得永久卡死"
    );
    assert_eq!(tracker.last_seen_ts, initial, "原始时间戳基线不得被污染");
    assert!(rx.try_recv().is_err(), "不得重复发送事件");
}

#[test]
fn sync_completion_guard_finish_sends_single_normal_event_without_duplicate_fallback() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut initial = HashMap::new();
    initial.insert(("/repo".to_string(), AgentKind::OpenCode), 1_000);
    let mut next = initial.clone();
    next.insert(("/repo".to_string(), AgentKind::OpenCode), 2_000);

    let guard = SyncCompletionGuard::new(tx, 3, initial);
    guard.finish(Vec::new(), next.clone());

    let event = rx.try_recv().expect("正常完成应发送一次事件");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("应为 AgentSessionSynced");
    };
    assert_eq!(generation, 3);
    assert!(updates.is_empty());
    assert_eq!(last_seen_ts, next);
    assert!(
        rx.try_recv().is_err(),
        "finish 消费后 Drop 不得再补发兜底事件"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_v6_real_spawn_blocking_panic_resets_tracker_and_restores_next_deadline() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut initial = HashMap::new();
    initial.insert(("/repo/live".to_string(), AgentKind::OpenCode), 5_000);

    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
    }

    let mut tracker = AgentSessionTracker {
        inflight_sync: true,
        sync_generation: 11,
        last_seen_ts: initial.clone(),
        ..Default::default()
    };
    assert!(
        tracker.next_deadline(&state).is_none(),
        "inflight_sync=true 时调度器暂停下一次轮询"
    );

    // 真实在 Tokio 阻塞线程池上触发 panic，验证跨线程 unwind 仍经 Drop 回投事件并恢复调度。
    let guard = SyncCompletionGuard::new(tx, 11, initial.clone());
    let handle = tokio::task::spawn_blocking(move || {
        let _active = guard;
        panic!("real blocking worker panic");
    });
    assert!(handle.await.is_err(), "spawn_blocking 任务应以 panic 结束");

    let event = rx.recv().await.expect("跨线程 unwind 必须回投同步事件");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("应收到 AgentSessionSynced");
    };
    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);
    assert!(
        !tracker.inflight_sync,
        "跨线程 panic 后 inflight_sync 必须复位"
    );
    assert_eq!(tracker.last_seen_ts, initial);
    assert!(
        tracker.next_deadline(&state).is_some(),
        "复位后调度器必须恢复下一次自动同步"
    );
}

#[test]
fn collect_pre_claimed_covers_running_restoring_pending_exited_and_lx_worktrees() {
    use crate::app::state::{AgentSessionBinding, PendingAgentLaunch, Workspace, WorkspaceGit};
    use ratatui::layout::Direction;

    let mut state = AppState::demo();
    let repo_root = PathBuf::from("/tmp/lx-preclaimed-repo");
    let wt_path = PathBuf::from("/tmp/lx-preclaimed-repo-wt");

    {
        let ws0 = state.active_workspace_mut();
        ws0.cwd = Some(repo_root.clone());
        ws0.git = Some(WorkspaceGit {
            repo_root: repo_root.clone(),
            checkout_path: repo_root.clone(),
            is_linked: false,
            branch: Some("main".into()),
            main_branch: Some("main".into()),
        });
    }

    let p_running = state.active_tab().layout.focus();
    let p_restoring = state
        .active_tab_mut()
        .split_pane(p_running, Direction::Horizontal)
        .expect("split restoring");
    let p_pending = state
        .active_tab_mut()
        .split_pane(p_restoring, Direction::Vertical)
        .expect("split pending");
    let p_exited = state
        .active_tab_mut()
        .split_pane(p_pending, Direction::Horizontal)
        .expect("split exited");

    // 1. 运行中的 Codex
    {
        let pane = state.pane_mut_anywhere(p_running).expect("running");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
        pane.terminal_agent_session = Some((
            AgentKind::Codex,
            AgentSessionBinding {
                session_id: "codex-running".into(),
                title: Some("Running".into()),
                manual: false,
            },
        ));
    }
    // 2. restoring_agent 宽限期中的 Codex
    {
        let pane = state.pane_mut_anywhere(p_restoring).expect("restoring");
        pane.restoring_agent = Some((AgentKind::Codex, Instant::now() + Duration::from_secs(10)));
        pane.terminal_agent_session = Some((
            AgentKind::Codex,
            AgentSessionBinding {
                session_id: "codex-restoring".into(),
                title: None,
                manual: false,
            },
        ));
    }
    // 3. pending_launch 待启动中的 Codex
    {
        let pane = state.pane_mut_anywhere(p_pending).expect("pending");
        pane.pending_launch = Some(PendingAgentLaunch {
            command: "codex".into(),
            at: Instant::now() + Duration::from_secs(5),
        });
        pane.terminal_agent_session = Some((
            AgentKind::Codex,
            AgentSessionBinding {
                session_id: "codex-pending".into(),
                title: None,
                manual: false,
            },
        ));
    }
    // 4. 已退出保留态（agent == None && terminal_agent_exited == true）的 Codex
    {
        let pane = state.pane_mut_anywhere(p_exited).expect("exited");
        pane.agent = None;
        pane.terminal_agent_exited = true;
        pane.terminal_agent_session = Some((
            AgentKind::Codex,
            AgentSessionBinding {
                session_id: "codex-exited".into(),
                title: Some("Exited retained".into()),
                manual: false,
            },
        ));
    }

    // 5. 同仓库 linked worktree 中的 Lx 会话与 cwd 漂移/无 git 信息的窗格会话均按 AgentKind 全局归集，防串号。
    let mut wt_ws = Workspace::single_terminal("wt".into(), Some(wt_path.clone()));
    let wt_pane_id = wt_ws.tabs[0].layout.focus();
    {
        let wt_pane = wt_ws.tabs[0].pane_mut(wt_pane_id).expect("wt pane");
        wt_pane.cwd = Some(PathBuf::from("/tmp/drifted-subdir"));
        wt_pane.terminal_agent_session = Some((
            AgentKind::Lx,
            AgentSessionBinding {
                session_id: "lx-wt-session".into(),
                title: Some("Linked WT Lx".into()),
                manual: false,
            },
        ));
    }
    state.workspaces.push(wt_ws);

    let claimed = collect_pre_claimed_sessions(&state);
    let codex_set = claimed.get(&AgentKind::Codex).expect("codex pre_claimed");
    assert!(codex_set.contains("codex-running"));
    assert!(codex_set.contains("codex-restoring"));
    assert!(codex_set.contains("codex-pending"));
    assert!(codex_set.contains("codex-exited"));

    let lx_set = claimed.get(&AgentKind::Lx).expect("lx pre_claimed");
    assert!(lx_set.contains("lx-wt-session"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn maybe_schedule_sync_skips_blank_lx_and_schedules_only_unconsumed_argv_lx() {
    use crate::app::state::AgentSessionBinding;
    use ratatui::layout::Direction;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let persistence = Persistence::without_database();
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-schedule-repro"));

    let t1 = state.active_tab().layout.focus();
    let t2 = state
        .active_tab_mut()
        .split_pane(t1, Direction::Horizontal)
        .expect("split t2");
    state.active_tab_mut().layout.focus_pane(t2);

    // 复现截图：T1 为已绑定 S1 且 Working 的 Lx；T2 为刚新建未绑定、空闲、聚焦的空白 Lx。
    {
        let pane1 = state.pane_mut_anywhere(t1).expect("t1");
        pane1.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Working,
            title: None,
        });
        pane1.terminal_agent_pid = Some(1001);
        pane1.terminal_agent_session = Some((
            AgentKind::Lx,
            AgentSessionBinding {
                session_id: "ses_lx_1".into(),
                title: Some("Analyze agents".into()),
                manual: false,
            },
        ));
    }
    {
        let pane2 = state.pane_mut_anywhere(t2).expect("t2");
        pane2.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane2.terminal_agent_pid = Some(1002);
    }

    let mut tracker = AgentSessionTracker::default();
    tracker.record_foreground_process(t2, 1002, vec!["lx".into(), "chat".into()]);

    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, Instant::now());
    assert!(
        !tracker.inflight_sync,
        "空白新建 lx（无 --session argv）不得触发后台 DB 同步或启发式绑定"
    );
    assert!(rx.try_recv().is_err());

    // 若 T2 显式带未消费 `--session ses_explicit`，则应正常入组并触发同步。
    tracker.record_foreground_process(
        t2,
        1002,
        vec![
            "lx".into(),
            "chat".into(),
            "--session".into(),
            "ses_explicit".into(),
        ],
    );
    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, Instant::now());
    assert!(
        tracker.inflight_sync,
        "带未消费 --session argv 的 Lx 必须正常派发 Level 1 同步"
    );
    let event = rx.recv().await.expect("sync event");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = event
    else {
        panic!("expected AgentSessionSynced");
    };
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].pane_id, t2);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_explicit"));
    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);

    // argv 已被消费后，即使仍未绑定也不再重复派发后台同步。
    maybe_schedule_sync(
        &mut tracker,
        &state,
        &persistence,
        &tx,
        Instant::now() + Duration::from_secs(5),
    );
    assert!(
        !tracker.inflight_sync,
        "已消费 --session argv 后不得再次触发 Lx 后台同步"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tracker_recently_working_lifecycle_preserves_until_scheduled_and_clears_on_cleanup() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let persistence = Persistence::without_database();
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-recently-working"));
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(2001);
    }

    let mut tracker = AgentSessionTracker::default();
    let t0 = Instant::now();
    // 预置标题缓存和未到期的 last_sync_at，使本拍不触发后台同步。
    tracker.last_osc_titles.insert(pane_id, None);
    tracker.last_sync_at = Some(t0);
    tracker.mark_working(pane_id);
    assert!(tracker.has_pane(pane_id));
    assert!(tracker.recently_working.contains(&pane_id));

    // 未到 1.5s 周期且标题无变化：不调度同步，recently_working 必须完整保留以捕获短轮次！
    maybe_schedule_sync(
        &mut tracker,
        &state,
        &persistence,
        &tx,
        t0 + Duration::from_millis(500),
    );
    assert!(!tracker.inflight_sync);
    assert!(
        tracker.recently_working.contains(&pane_id),
        "未发起同步前不得提前清空 recently_working"
    );

    // 到达 1.5s 周期发起同步：消费并清空已调度窗格的 recently_working。
    maybe_schedule_sync(
        &mut tracker,
        &state,
        &persistence,
        &tx,
        t0 + AGENT_SESSION_SYNC_INTERVAL,
    );
    assert!(tracker.inflight_sync);
    assert!(
        !tracker.recently_working.contains(&pane_id),
        "发起同步后应清空已调度窗格的 recently_working"
    );
    let _ = rx.recv().await;

    // 验证 clear_pane 与 retain_panes 正确清理 recently_working。
    let other_pane = PaneId::alloc();
    tracker.mark_working(pane_id);
    tracker.mark_working(other_pane);
    tracker.clear_pane(pane_id);
    assert!(!tracker.recently_working.contains(&pane_id));
    assert!(tracker.recently_working.contains(&other_pane));
    tracker.retain_panes(&HashSet::new(), &HashSet::new());
    assert!(!tracker.has_pane(other_pane));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lx_already_bound_with_session_argv_records_consumed_and_does_not_rebind_after_unbind() {
    use crate::app::state::AgentSessionBinding;

    let (tx, _rx) = mpsc::unbounded_channel();
    let persistence = Persistence::without_database();
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-consumed-argv-repro"));
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(3001);
        pane.terminal_agent_session = Some((
            AgentKind::Lx,
            AgentSessionBinding {
                session_id: "ses_initial".into(),
                title: Some("Initial".into()),
                manual: false,
            },
        ));
    }

    let mut tracker = AgentSessionTracker::default();
    tracker.record_foreground_process(
        pane_id,
        3001,
        vec![
            "lx".into(),
            "chat".into(),
            "--session".into(),
            "ses_initial".into(),
        ],
    );

    // 启动瞬间已绑定 ses_initial：本拍跳过同步，但必须立刻登记 consumed_argv。
    let t0 = Instant::now();
    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, t0);
    assert!(!tracker.inflight_sync);
    assert_eq!(
        tracker.consumed_argv.get(&pane_id),
        Some(&(3001, "ses_initial".to_string())),
        "已绑定 Lx 必须立即登记启动 argv 中的 --session 为已消费"
    );

    // 模拟用户在进程内执行 `/new` 或点击 `Unbind session` 清空绑定：后续同步不得强拉回旧会话。
    state
        .pane_mut_anywhere(pane_id)
        .expect("pane")
        .terminal_agent_session = None;
    maybe_schedule_sync(
        &mut tracker,
        &state,
        &persistence,
        &tx,
        t0 + Duration::from_secs(5),
    );
    assert!(
        !tracker.inflight_sync,
        "清空会话后不得再被同一 PID 的启动 --session argv 强拉回旧会话"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tracker_keeps_recently_working_while_working_and_marks_on_working_to_idle() {
    use crate::event::session::apply_polled_pane_agent;
    use crate::platform::ForegroundProcess;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let persistence = Persistence::without_database();
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-working-to-idle"));
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
        pane.terminal_agent_pid = Some(4001);
    }

    let mut tracker = AgentSessionTracker::default();
    let t0 = Instant::now();
    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, t0);
    assert!(tracker.inflight_sync);
    assert!(
        tracker.recently_working.contains(&pane_id),
        "派发同步时仍处于 Working 的窗格必须保留 recently_working"
    );
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = rx.recv().await.expect("sync event")
    else {
        panic!("expected AgentSessionSynced");
    };
    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);

    // 即使在途期间被清理，观测到 Working -> Idle 跃迁时也必须补记一次 recently_working。
    tracker.recently_working.remove(&pane_id);
    let proc_info = ForegroundProcess {
        pid: 4001,
        name: "codex".into(),
        argv: vec!["codex".into()],
    };
    apply_polled_pane_agent(
        &mut state,
        pane_id,
        Some(&proc_info),
        Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        }),
        None,
        Some(&mut tracker),
    );
    assert!(
        tracker.recently_working.contains(&pane_id),
        "Working -> Idle 跃迁必须补记 recently_working，确保下一轮同步可见"
    );

    // 下一轮同步观测到 Idle 后才清除 recently_working。
    maybe_schedule_sync(
        &mut tracker,
        &state,
        &persistence,
        &tx,
        t0 + AGENT_SESSION_SYNC_INTERVAL,
    );
    assert!(tracker.inflight_sync);
    assert!(
        !tracker.recently_working.contains(&pane_id),
        "同步已观测到窗格 Idle 后应清除 recently_working"
    );
    let _ = rx.recv().await;
}

#[test]
fn apply_polled_pane_agent_fast_restart_clears_stale_session_and_preserves_matching_lx_osc() {
    use crate::app::state::AgentSessionBinding;
    use crate::event::session::apply_polled_pane_agent;
    use crate::platform::ForegroundProcess;

    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    let mut tracker = AgentSessionTracker::default();

    // 1. 外部 CLI Agent（Codex）在 300ms 内同类快重启（pid 100 -> 200）：清掉旧会话绑定与追踪器缓存。
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(100);
        pane.terminal_agent_session = Some((
            AgentKind::Codex,
            AgentSessionBinding {
                session_id: "codex_old".into(),
                title: Some("Old".into()),
                manual: false,
            },
        ));
    }
    tracker.mark_working(pane_id);
    tracker
        .consumed_argv
        .insert(pane_id, (100, "codex_old".into()));
    state.active_workspace_mut().layout_dirty = false;

    let codex_new = ForegroundProcess {
        pid: 200,
        name: "codex".into(),
        argv: vec!["codex".into()],
    };
    let changed = apply_polled_pane_agent(
        &mut state,
        pane_id,
        Some(&codex_new),
        Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        }),
        None,
        Some(&mut tracker),
    );
    assert!(changed);
    assert!(state.active_workspace().layout_dirty);
    assert_eq!(
        state
            .pane_anywhere(pane_id)
            .expect("pane")
            .bound_session(AgentKind::Codex),
        None
    );
    assert!(!tracker.recently_working.contains(&pane_id));
    assert!(!tracker.consumed_argv.contains_key(&pane_id));

    // 2. Lx 同类快重启：启动参数带 `--session lx_new` 且新 OSC 已先到时保留新绑定；无参快重启时清空旧绑定。
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(300);
        pane.terminal.feed(b"\x1b]777;lx-session;lx_new\x07");
        pane.terminal_agent_session = Some((
            AgentKind::Lx,
            AgentSessionBinding {
                session_id: "lx_new".into(),
                title: None,
                manual: false,
            },
        ));
    }
    let lx_with_session = ForegroundProcess {
        pid: 301,
        name: "lx".into(),
        argv: vec!["lx".into(), "--session".into(), "lx_new".into()],
    };
    apply_polled_pane_agent(
        &mut state,
        pane_id,
        Some(&lx_with_session),
        Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        }),
        None,
        Some(&mut tracker),
    );
    assert_eq!(
        state
            .pane_anywhere(pane_id)
            .expect("pane")
            .bound_session_id(AgentKind::Lx),
        Some("lx_new")
    );

    let lx_blank = ForegroundProcess {
        pid: 302,
        name: "lx".into(),
        argv: vec!["lx".into()],
    };
    apply_polled_pane_agent(
        &mut state,
        pane_id,
        Some(&lx_blank),
        Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        }),
        None,
        Some(&mut tracker),
    );
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.bound_session(AgentKind::Lx), None);
    assert_eq!(pane.terminal.lx_session_id(), None);
}

#[test]
fn order_sync_groups_runs_linked_worktree_before_main_checkout_even_when_path_shorter() {
    let mut grouped = HashMap::new();
    grouped.insert(
        (
            "/very/long/path/to/main-repo".to_string(),
            AgentKind::OpenCode,
        ),
        (
            PathBuf::from("/very/long/path/to/main-repo"),
            false,
            Vec::new(),
        ),
    );
    grouped.insert(
        ("/wt/a".to_string(), AgentKind::OpenCode),
        (PathBuf::from("/wt/a"), true, Vec::new()),
    );
    let ordered = order_sync_groups(grouped);
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].0.0, "/wt/a");
    assert_eq!(ordered[1].0.0, "/very/long/path/to/main-repo");
}

#[test]
fn filter_unowned_linked_worktrees_excludes_active_child_workspace_roots() {
    let wt_owned = PathBuf::from("/repo/.worktrees/wt-owned");
    let wt_free = PathBuf::from("/repo/.worktrees/wt-free");
    let owned = HashSet::from([crate::db::external_agents::normalize_fs_path(&wt_owned)]);
    let filtered = filter_unowned_linked_worktrees(&[wt_owned, wt_free.clone()], Some(&owned));
    assert_eq!(filtered, vec![wt_free]);
}

#[tokio::test]
async fn maybe_schedule_sync_preserves_last_seen_baseline_during_restoring_grace() {
    let mut state = AppState::demo();
    let dir = PathBuf::from("/repo-restore-baseline");
    state.workspaces[0].cwd = Some(dir.clone());
    let pane_id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(pane_id) {
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
        pane.restoring_agent = Some((AgentKind::OpenCode, Instant::now() + Duration::from_secs(5)));
    }
    let key = (
        crate::db::external_agents::normalize_fs_path(&dir),
        AgentKind::OpenCode,
    );
    let mut tracker = AgentSessionTracker::default();
    tracker.last_seen_ts.insert(key.clone(), 12_345);
    let persistence = Persistence::without_database();
    let (tx, _rx) = mpsc::unbounded_channel();

    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, Instant::now());
    assert_eq!(
        tracker.last_seen_ts.get(&key),
        Some(&12_345),
        "restoring_agent 宽限期不得清空已有 last_seen_ts 基线"
    );
}

#[tokio::test]
async fn maybe_schedule_sync_unbinds_external_session_when_osc_resets_to_default() {
    let mut state = AppState::demo();
    let dir = PathBuf::from("/tmp/lx-osc-reset-test-nonexistent");
    state.workspaces[0].cwd = Some(dir);
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(4321);
        pane.terminal.feed(b"\x1b]0;OC | Old Session Task\x07");
        pane.set_agent_session(
            AgentKind::OpenCode,
            Some(crate::app::state::AgentSessionBinding {
                session_id: "ses_old".into(),
                title: Some("Old Session Task".into()),
                manual: false,
            }),
        );
    }

    let mut tracker = AgentSessionTracker::default();
    let persistence = Persistence::without_database();
    let (tx, mut rx) = mpsc::unbounded_channel();

    // 第 1 轮：记录具体 OSC 标题 `"OC | Old Session Task"`，不触发解绑。
    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, Instant::now());
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("first sync")
        .expect("event");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = first
    else {
        panic!("expected AgentSessionSynced");
    };
    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);
    apply_sync_updates(&mut state, updates);
    assert_eq!(
        state
            .pane_anywhere(pane_id)
            .expect("pane")
            .bound_session_title(AgentKind::OpenCode),
        Some("Old Session Task")
    );

    // 第 2 轮：模拟 `/new`，OSC 回落为默认品牌标题 `"OpenCode"` → 立即触发解绑，标题回退 None (`(no title)`)。
    state
        .pane_mut_anywhere(pane_id)
        .expect("pane")
        .terminal
        .feed(b"\x1b]0;OpenCode\x07");
    maybe_schedule_sync(&mut tracker, &state, &persistence, &tx, Instant::now());
    let second = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("second sync")
        .expect("event");
    let AppEvent::AgentSessionSynced {
        generation,
        updates,
        last_seen_ts,
    } = second
    else {
        panic!("expected AgentSessionSynced");
    };
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id, None);
    record_sync_tracker(&mut tracker, generation, &updates, last_seen_ts);
    apply_sync_updates(&mut state, updates);
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.bound_session(AgentKind::OpenCode), None);
    assert_eq!(pane.bound_session_title(AgentKind::OpenCode), None);
}

#[test]
fn apply_polled_pane_agent_fast_restart_clears_stale_recent_binding_and_title() {
    use crate::app::prompt::PromptPageId;
    use crate::app::state::{AgentPromptRef, AgentTitleOverride, AgentTitleSyncPending};
    use crate::event::session::apply_polled_pane_agent;
    use crate::platform::ForegroundProcess;

    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    let prompt_ref = AgentPromptRef {
        item_id: 7,
        page_id: PromptPageId::Saved(9),
    };
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(100);
        pane.set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride {
                text: "Old Bound Task".into(),
                prompt: Some(prompt_ref),
            }),
        );
    }
    state.agent_title_sync = Some(AgentTitleSyncPending {
        workspace: 0,
        prompt: prompt_ref,
        due_at: Instant::now(),
    });

    let mut tracker = AgentSessionTracker::default();
    let codex_new = ForegroundProcess {
        pid: 200,
        name: "codex".into(),
        argv: vec!["codex".into()],
    };
    assert!(apply_polled_pane_agent(
        &mut state,
        pane_id,
        Some(&codex_new),
        Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        }),
        None,
        Some(&mut tracker),
    ));
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(
        pane.terminal_agent_title, None,
        "fast same-kind PID restart without None intermediate must clear stale recent binding"
    );
    assert_eq!(state.agent_title_sync, None);
}

#[test]
fn apply_sync_updates_allows_unbind_when_pid_was_discovered_inflight() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_pid = Some(888);
        pane.set_agent_session(
            AgentKind::OpenCode,
            Some(crate::app::state::AgentSessionBinding {
                session_id: "ses_old".into(),
                title: Some("Old Task".into()),
                manual: false,
            }),
        );
    }

    // 模拟发起同步时 pid 尚为 None，但在途期间前台探测已写入 Some(888)：解绑边沿不得被丢弃。
    apply_sync_updates(
        &mut state,
        vec![SessionBindingUpdate {
            pane_id,
            kind: AgentKind::OpenCode,
            session_id: None,
            title: None,
            expected_pid: None,
            mark_argv_consumed: None,
        }],
    );
    assert_eq!(
        state
            .pane_anywhere(pane_id)
            .expect("pane")
            .bound_session(AgentKind::OpenCode),
        None
    );
}

//! 单元测试；仅测试构建编译。
use super::*;
use crate::daemon::bus::decode_sse_data;
use crate::db::chat::ModelSnapshot;

fn temp_db_path(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lx-daemon-coord-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir.join("lx.db")
}

#[tokio::test]
async fn concurrent_attention_reply_is_atomic_first_wins() {
    let db_path = temp_db_path("attention");
    let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
    let (_resp, _cancel, _steer) = coord
        .begin_run_with_reports(
            "s1".into(),
            "/ws".into(),
            "Work".into(),
            "u1".into(),
            "hi".into(),
            Vec::new(),
            None,
            None,
            None,
            "a1".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
            LiveWorkModeSnapshot::default(),
            false,
        )
        .expect("begin");

    let rx = coord
        .raise_attention(
            "s1",
            "req-1".into(),
            AttentionPrompt::SandboxApproval {
                command_preview: "cargo test".into(),
                reason: "write".into(),
                cwd: "/ws".into(),
            },
        )
        .expect("rx");

    let first = coord.resolve_attention(
        "s1",
        "req-1",
        AttentionReply::SandboxApproval {
            decision: "allow_once".into(),
        },
    );
    let second = coord.resolve_attention(
        "s1",
        "req-1",
        AttentionReply::SandboxApproval {
            decision: "deny".into(),
        },
    );
    assert_eq!(first, ResolveAttentionResult::Applied);
    assert_eq!(second, ResolveAttentionResult::AlreadyResolved);
    assert_eq!(
        rx.await.expect("reply"),
        AttentionReply::SandboxApproval {
            decision: "allow_once".into(),
        }
    );
    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[tokio::test]
async fn begin_run_rejects_duplicate_and_delete_rejects_busy() {
    let db_path = temp_db_path("busy");
    let ws = Path::new("/tmp/ws-coord");
    {
        let db = Database::open(&db_path).expect("db");
        db.ensure_workspace(ws).expect("ws");
        db.begin_turn(
            ws,
            None,
            "hello",
            &ModelSnapshot {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
        )
        .expect("seed");
    }
    let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
    let (_r1, mut cancel_rx, _steer) = coord
        .begin_run_with_reports(
            "s-busy".into(),
            ws.to_string_lossy().into_owned(),
            "Title".into(),
            "u1".into(),
            "hi".into(),
            Vec::new(),
            None,
            None,
            None,
            "a1".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
            LiveWorkModeSnapshot::default(),
            false,
        )
        .expect("begin 1");

    let dup = coord.begin_run_with_reports(
        "s-busy".into(),
        ws.to_string_lossy().into_owned(),
        "Title".into(),
        "u2".into(),
        "hi2".into(),
        Vec::new(),
        None,
        None,
        None,
        "a2".into(),
        2,
        None,
        1001,
        ClientTurnEnv::default(),
        LiveWorkModeSnapshot::default(),
        false,
    );
    assert!(matches!(dup, Err(CoordinatorError::Busy(_))));

    assert!(matches!(
        coord.delete_session(ws, "s-busy"),
        Err(CoordinatorError::Busy(_))
    ));

    let rx = coord
        .raise_attention(
            "s-busy",
            "ask-1".into(),
            AttentionPrompt::AskUser {
                questions: vec![],
                required: vec![],
                source: None,
                question: "ok?".into(),
                options: vec![],
                allow_custom: true,
            },
        )
        .expect("rx");
    assert!(coord.cancel_session("s-busy"));
    assert!(*cancel_rx.borrow_and_update());
    assert_eq!(
        rx.await.expect("woken"),
        AttentionReply::AskUser {
            answers: Default::default(),
            answer: None,
            notes: Default::default(),
            overall_note: None,
            cancelled: true,
        }
    );

    coord.settle_run_with_stats(
        "s-busy",
        "interrupted".into(),
        Some("cancelled".into()),
        None,
        None,
        None,
        None,
        None,
        None,
        1,
    );
    assert!(coord.is_work_idle());
    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[tokio::test]
async fn favorite_and_rename_persist_and_publish_metadata_events() {
    let db_path = temp_db_path("meta");
    let ws = Path::new("/tmp/ws-meta");
    let sid = {
        let db = Database::open(&db_path).expect("db");
        db.ensure_workspace(ws).expect("ws");
        db.begin_turn(
            ws,
            None,
            "initial",
            &ModelSnapshot {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
        )
        .expect("seed")
        .session_id
    };

    let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
    let (mut sub, _) = coord.bus().subscribe(1, "fp");

    let fav = coord.set_favorite(ws, &sid, Some(true)).expect("fav");
    assert!(fav.is_favorite);
    let frame1 = sub.recv().await.expect("frame1");
    let env1 = decode_sse_data(frame1.trim()).expect("env1");
    assert!(matches!(
        env1.event,
        DaemonEvent::SessionMetadataChanged {
            is_favorite: Some(true),
            ..
        }
    ));

    coord.rename_session(ws, &sid, "Renamed").expect("rename");
    let frame2 = sub.recv().await.expect("frame2");
    let env2 = decode_sse_data(frame2.trim()).expect("env2");
    assert!(matches!(
        env2.event,
        DaemonEvent::SessionMetadataChanged {
            title: Some(ref t),
            ..
        } if t == "Renamed"
    ));

    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[tokio::test]
async fn async_ask_broadcasts_and_hydrates_snapshot() {
    use crate::chat::tools::ask::{AskOption, AskQuestion};

    let db_path = temp_db_path("async_ask");
    let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
    let (mut sub, _) = coord.bus().subscribe(1, "fp");

    let questions = vec![AskQuestion {
        id: "q1".into(),
        header: "Mode".into(),
        question: "Pick a mode".into(),
        multi_select: false,
        options: vec![AskOption {
            label: "Fast".into(),
            description: String::new(),
            preview: None,
        }],
    }];
    coord.record_async_ask("sess-a", 3, "call-1".into(), questions.clone());
    // 幂等去重：同 call_id 不会重复入队。
    coord.record_async_ask("sess-a", 3, "call-1".into(), questions);

    let frame = sub.recv().await.expect("added frame");
    let env = decode_sse_data(frame.trim()).expect("added env");
    assert!(matches!(
        env.event,
        DaemonEvent::AsyncAskAdded {
            ref session_id,
            generation: 3,
            ref call_id,
            ..
        } if session_id == "sess-a" && call_id == "call-1"
    ));

    let snap = coord.session_snapshot("sess-a");
    assert_eq!(snap.pending_async_asks.len(), 1);
    assert_eq!(snap.pending_async_asks[0].call_id, "call-1");

    coord.resolve_async_ask_state("sess-a", "call-1", None);
    let resolved_frame = sub.recv().await.expect("resolved frame");
    let resolved_env = decode_sse_data(resolved_frame.trim()).expect("resolved env");
    assert!(matches!(
        resolved_env.event,
        DaemonEvent::AsyncAskResolved {
            ref session_id,
            ref call_id,
            answers: None,
            ..
        } if session_id == "sess-a" && call_id == "call-1"
    ));
    assert!(
        coord
            .session_snapshot("sess-a")
            .pending_async_asks
            .is_empty()
    );

    // 批量清空（压缩）与重入队（/rewind 撤销回答注入）广播与快照一致。
    coord.requeue_async_ask("sess-a", "call-2".into(), Vec::new());
    let requeued_frame = sub.recv().await.expect("requeued frame");
    let requeued_env = decode_sse_data(requeued_frame.trim()).expect("requeued env");
    assert!(matches!(
        requeued_env.event,
        DaemonEvent::AsyncAskAdded {
            ref session_id,
            ref call_id,
            ..
        } if session_id == "sess-a" && call_id == "call-2"
    ));
    assert!(coord.has_pending_async_asks("sess-a"));

    coord.clear_async_asks("sess-a");
    let cleared_frame = sub.recv().await.expect("cleared frame");
    let cleared_env = decode_sse_data(cleared_frame.trim()).expect("cleared env");
    assert!(matches!(
        cleared_env.event,
        DaemonEvent::AsyncAskResolved {
            ref session_id,
            ref call_id,
            answers: None,
            ..
        } if session_id == "sess-a" && call_id == "call-2"
    ));
    assert!(!coord.has_pending_async_asks("sess-a"));

    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[tokio::test]
async fn notify_session_title_updated_updates_live_title_and_publishes_metadata_event() {
    let db_path = temp_db_path("notify_title");
    let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
    let (mut sub, _) = coord.bus().subscribe(1, "fp");
    let ws = Path::new("/tmp/ws-notify-title");

    // 启动活跃 run，验证 live.title 同步刷新
    let _ = coord
        .begin_run_with_reports(
            "sess-title".into(),
            ws.to_string_lossy().into_owned(),
            "Initial fallback".into(),
            "u1".into(),
            "hello".into(),
            Vec::new(),
            None,
            None,
            None,
            "a1".into(),
            1,
            None,
            1000,
            crate::daemon::protocol::ClientTurnEnv {
                workspace: ws.to_path_buf(),
                cwd: ws.to_path_buf(),
                entry_mode: "native".into(),
                sandbox_allow_all: false,
                work_mode: crate::chat::work_mode::WorkMode::Build,
                ..Default::default()
            },
            LiveWorkModeSnapshot::default(),
            false,
        )
        .expect("begin run");
    // 消耗 SessionExecutionStarted 帧
    let _ = sub.recv().await.expect("started frame");

    coord.notify_session_title_updated(ws, "sess-title", "Generated Title");

    let snap = coord.session_snapshot("sess-title");
    assert_eq!(
        snap.live.as_ref().map(|l| l.title.as_str()),
        Some("Generated Title"),
        "活跃 run 的 live.title 应同步更新"
    );

    let frame = sub.recv().await.expect("metadata frame");
    let env = decode_sse_data(frame.trim()).expect("metadata env");
    assert!(matches!(
        env.event,
        DaemonEvent::SessionMetadataChanged {
            ref session_id,
            title: Some(ref t),
            updated_at_ms: None,
            ..
        } if session_id == "sess-title" && t == "Generated Title"
    ));

    // 并发 /rename 后 DB 标题已变更：notify_session_title_updated 必须放弃过期覆写与广播
    let db = Database::open(&db_path).expect("open db");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(ws, None, "Initial prompt", &model)
        .expect("begin turn");
    db.rename_chat_session(ws, &committed.session_id, "Manual Winner")
        .expect("manual rename");
    let seq_before = coord.bus().current_seq();
    coord.notify_session_title_updated(ws, &committed.session_id, "Stale Auto Title");
    assert_eq!(
        coord.bus().current_seq(),
        seq_before,
        "DB 已被并发 /rename 覆写时，notify_session_title_updated 不得再广播过期自动标题"
    );

    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

/// S3: `begin_run_with_reports` 在发布 `SessionExecutionStarted` 之前即完成 `live` 工作模式、epoch、
/// 绑定文档与待审提案初始化；订阅者收到启动事件后立即可查到真实快照，不再出现占位 `Build/0` 窗口。
#[tokio::test]
async fn s3_begin_run_initializes_live_work_mode_before_publish_and_rejects_stale_updates() {
    use crate::chat::work_mode::{BuildReviewRequest, ReviewBody, WorkMode};

    let db_path = temp_db_path("s3-live-wm");
    let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
    let (mut sub, _) = coord.bus().subscribe(1, "fp");
    let ws = Path::new("/tmp/ws-s3-live-wm");

    let req = BuildReviewRequest::new(
        "sess-s3".into(),
        "rev-1".into(),
        2,
        "Plan S3".into(),
        ReviewBody::Proposal {
            text: "Plan body".into(),
        },
    );
    let initial_wm = LiveWorkModeSnapshot {
        work_mode: WorkMode::Plan,
        work_mode_epoch: 2,
        plan_bound_docs: vec!["docs/plan.md".into()],
        pending_build_review: Some(req.clone()),
    };

    let _ = coord
        .begin_run_with_reports(
            "sess-s3".into(),
            ws.to_string_lossy().into_owned(),
            "S3".into(),
            "u1".into(),
            "analyze".into(),
            Vec::new(),
            None,
            None,
            None,
            "a1".into(),
            1,
            None,
            1000,
            ClientTurnEnv {
                workspace: ws.to_path_buf(),
                cwd: ws.to_path_buf(),
                work_mode: WorkMode::Plan,
                ..Default::default()
            },
            initial_wm,
            false,
        )
        .expect("begin run");

    let frame = sub.recv().await.expect("started frame");
    let env = decode_sse_data(frame.trim()).expect("started env");
    assert!(matches!(
        env.event,
        DaemonEvent::SessionExecutionStarted { .. }
    ));

    let snap = coord.session_snapshot("sess-s3");
    let live = snap.live.expect("live");
    assert_eq!(live.work_mode, WorkMode::Plan);
    assert_eq!(live.work_mode_epoch, 2);
    assert_eq!(live.plan_bound_docs, vec!["docs/plan.md".to_string()]);
    assert_eq!(
        live.pending_build_review
            .as_ref()
            .map(|r| r.request_id.as_str()),
        Some("rev-1")
    );

    // 更小 epoch 的过期 WorkModeUpdated 必须被 coordinator 丢弃且不发 SSE。
    let seq_before = coord.bus().current_seq();
    coord.emit_work_mode_updated("sess-s3", WorkMode::Build, 1, Vec::new(), None, false);
    assert_eq!(coord.bus().current_seq(), seq_before);
    let live_after_stale = coord.session_snapshot("sess-s3").live.expect("live");
    assert_eq!(live_after_stale.work_mode, WorkMode::Plan);
    assert_eq!(live_after_stale.work_mode_epoch, 2);

    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

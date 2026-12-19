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
        .begin_run(
            "s1".into(),
            "/ws".into(),
            "Work".into(),
            "u1".into(),
            "hi".into(),
            "a1".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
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
        .begin_run(
            "s-busy".into(),
            ws.to_string_lossy().into_owned(),
            "Title".into(),
            "u1".into(),
            "hi".into(),
            "a1".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
            false,
        )
        .expect("begin 1");

    let dup = coord.begin_run(
        "s-busy".into(),
        ws.to_string_lossy().into_owned(),
        "Title".into(),
        "u2".into(),
        "hi2".into(),
        "a2".into(),
        2,
        None,
        1001,
        ClientTurnEnv::default(),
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
            cancelled: true,
        }
    );

    coord.settle_run(
        "s-busy",
        "interrupted".into(),
        Some("cancelled".into()),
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

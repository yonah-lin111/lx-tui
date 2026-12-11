use std::path::Path;

use crate::db::{Database, DbError, chat::ModelSnapshot, preview::PreviewStatus};

fn seed_session(db: &mut Database) -> String {
    let ws = Path::new("/tmp/lx-preview-db-test");
    db.trust_workspace(ws, "preview-ws")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        variant: None,
    };
    let turn = db
        .begin_turn(ws, None, "preview test", &model)
        .expect("begin turn");
    turn.session_id
}

#[test]
fn insert_submit_lock_prevents_second_edit_and_lists_in_order() {
    let mut db = Database::open_in_memory().expect("open in memory");
    let sid = seed_session(&mut db);

    let r1 = db
        .insert_preview_pending(&sid, "call-1", "grill_me", "Round 1", r#"{"questions":[]}"#)
        .expect("insert r1");
    assert_eq!(r1.round_index, 1);
    assert_eq!(r1.status, PreviewStatus::Pending);

    // 同一 call_id 幂等返回原记录，不递增轮次。
    let r1_dup = db
        .insert_preview_pending(&sid, "call-1", "grill_me", "Round 1", r#"{"questions":[]}"#)
        .expect("dup r1");
    assert_eq!(r1_dup.id, r1.id);
    assert_eq!(r1_dup.round_index, 1);

    // 首次提交成功锁定。
    let ts = db
        .lock_preview_submitted("call-1", r#"{"answers":[{"id":"Q1","answer":"yes"}]}"#)
        .expect("lock submitted");
    assert!(ts > 0);

    // 二次提交必须被拒（不可二次编辑）。
    let err = db
        .lock_preview_submitted("call-1", r#"{"answers":[{"id":"Q1","answer":"no"}]}"#)
        .expect_err("second submit must fail");
    assert!(matches!(err, DbError::PreviewAlreadyLocked));

    // 第二轮自动递增为 round 2。
    let r2 = db
        .insert_preview_pending(&sid, "call-2", "grill_me", "Round 2", r#"{"questions":[]}"#)
        .expect("insert r2");
    assert_eq!(r2.round_index, 2);

    let items = db.list_preview_items(&sid).expect("list items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].status, PreviewStatus::Submitted);
    assert!(items[0].answers_json.is_some());
    assert_eq!(items[1].status, PreviewStatus::Pending);
}

#[test]
fn recover_stale_pending_marks_only_pending_rows_cancelled() {
    let mut db = Database::open_in_memory().expect("open in memory");
    let sid = seed_session(&mut db);

    db.insert_preview_pending(&sid, "call-done", "grill_me", "R1", "{}")
        .expect("insert done");
    db.lock_preview_submitted("call-done", "{}")
        .expect("lock done");
    db.insert_preview_pending(&sid, "call-stale", "grill_me", "R2", "{}")
        .expect("insert stale");

    let recovered = db
        .recover_stale_preview_items()
        .expect("recover stale pending");
    assert_eq!(recovered, 1);

    let items = db.list_preview_items(&sid).expect("list");
    assert_eq!(items[0].status, PreviewStatus::Submitted);
    assert_eq!(items[1].status, PreviewStatus::Cancelled);
}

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

#[test]
fn new_pending_round_cancels_previous_unanswered_pending_round() {
    let mut db = Database::open_in_memory().expect("open in memory");
    let sid = seed_session(&mut db);

    db.insert_preview_pending(&sid, "call-r1", "grill_me", "R1", "{}")
        .expect("insert r1");
    db.insert_preview_pending(&sid, "call-r2", "grill_me", "R2", "{}")
        .expect("insert r2");

    let items = db.list_preview_items(&sid).expect("list");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].status, PreviewStatus::Cancelled);
    assert_eq!(items[1].status, PreviewStatus::Pending);
}

#[test]
fn rewind_deletes_rewound_publish_round_and_unlocks_submitted_round_preserving_answers() {
    let db = Database::open_in_memory().expect("open in memory");
    let ws = Path::new("/tmp/lx-preview-rewind-test");
    db.trust_workspace(ws, "preview-rewind-ws")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        variant: None,
    };
    // Turn 1: 发布 Round 1（call-r1）
    let t1 = db
        .begin_turn(ws, None, "start grill", &model)
        .expect("turn 1");
    let sid = t1.session_id.clone();
    db.conn
        .execute(
            "INSERT INTO agent_tool_call
                (external_id, session_id, message_id, call_id, name, arguments_json, status, started_at_ms, position)
             VALUES ('tc-1', ?1, ?2, 'call-r1', 'preview', '{}', 'completed', 1000, 0)",
            rusqlite::params![sid, t1.assistant_message_id],
        )
        .expect("insert tc-1");
    db.insert_preview_pending(&sid, "call-r1", "grill_me", "Round 1", "{}")
        .expect("insert r1");
    let ans_json = r#"[{"id":"Q1","accepted_recommended":false,"answer":"SQLite"}]"#;
    db.lock_preview_submitted("call-r1", ans_json)
        .expect("submit r1");

    // Turn 2: 用户提交 Round 1 的唤醒轮次，并发布 Round 2（call-r2）
    let t2 = db
        .begin_turn(ws, Some(&sid), "<preview-result>", &model)
        .expect("turn 2");
    db.bind_preview_submit_message(&sid, &t2.user_message_id)
        .expect("bind submit msg");
    db.conn
        .execute(
            "INSERT INTO agent_tool_call
                (external_id, session_id, message_id, call_id, name, arguments_json, status, started_at_ms, position)
             VALUES ('tc-2', ?1, ?2, 'call-r2', 'preview', '{}', 'completed', 2000, 0)",
            rusqlite::params![sid, t2.assistant_message_id],
        )
        .expect("insert tc-2");
    db.insert_preview_pending(&sid, "call-r2", "grill_me", "Round 2", "{}")
        .expect("insert r2");

    // 模拟 `/rewind` 删除 Turn 2（按 t2.user_message_id 所在 turn_index 截断）
    let tx = db.conn.unchecked_transaction().expect("tx");
    tx.execute(
        "DELETE FROM agent_message
         WHERE session_id = ?1
           AND turn_index >= (SELECT turn_index FROM agent_message WHERE external_id = ?2)",
        rusqlite::params![sid, t2.user_message_id],
    )
    .expect("delete turn 2");
    super::reconcile_preview_on_rewind(&tx, &sid).expect("reconcile");
    tx.commit().expect("commit");

    // 断言：Round 2 被删除；Round 1 从 submitted 解锁回 pending，并保留 answers_json 供草稿预填。
    let items = db.list_preview_items(&sid).expect("list");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].call_id, "call-r1");
    assert_eq!(items[0].status, PreviewStatus::Pending);
    assert_eq!(items[0].submitted_at_ms, None);
    assert_eq!(items[0].answers_json.as_deref(), Some(ans_json));
}

#[test]
fn bypass_message_cancels_pending_preview_and_rewind_restores_it_to_pending() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws = Path::new("/tmp/ws-preview-bypass");
    db.trust_workspace(ws, "ws-preview-bypass")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        variant: None,
    };

    // Turn 1: assistant 发布 Preview Round 1
    let t1 = db.begin_turn(ws, None, "grill me", &model).expect("turn 1");
    let sid = t1.session_id.clone();
    db.conn
        .execute(
            "INSERT INTO agent_tool_call
                (external_id, session_id, message_id, call_id, name, arguments_json, status, started_at_ms, position)
             VALUES ('tc-b1', ?1, ?2, 'call-b1', 'preview', '{}', 'completed', 1000, 0)",
            rusqlite::params![sid, t1.assistant_message_id],
        )
        .expect("insert tc-b1");
    db.insert_preview_pending(&sid, "call-b1", "grill_me", "Round 1", "{}")
        .expect("insert b1");

    // Turn 2: 用户跳过 Preview 直接发普通消息 -> 自动作废为 cancelled 并绑定绕过消息 ID
    let t2 = db
        .begin_turn(ws, Some(&sid), "skip this round", &model)
        .expect("turn 2");
    let cancelled = db
        .cancel_pending_previews_by_message(&sid, &t2.user_message_id)
        .expect("cancel by bypass message");
    assert_eq!(cancelled, 1);
    let after_cancel = db.list_preview_items(&sid).expect("list after cancel");
    assert_eq!(after_cancel[0].status, PreviewStatus::Cancelled);

    // 模拟 `/rewind` 撤回 Turn 2（绕过消息被删除，但 Turn 1 的 preview tool call 仍在）
    let tx = db.conn.unchecked_transaction().expect("tx");
    tx.execute(
        "DELETE FROM agent_message
         WHERE session_id = ?1
           AND turn_index >= (SELECT turn_index FROM agent_message WHERE external_id = ?2)",
        rusqlite::params![sid, t2.user_message_id],
    )
    .expect("delete turn 2");
    super::reconcile_preview_on_rewind(&tx, &sid).expect("reconcile");
    tx.commit().expect("commit");

    // 断言：Round 1 从 cancelled 自动恢复回 pending，允许用户重新作答。
    let restored = db.list_preview_items(&sid).expect("list after rewind");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].status, PreviewStatus::Pending);
    assert_eq!(restored[0].submitted_at_ms, None);
}

#[test]
fn commit_rewind_for_preview_report_satisfies_notice_check_and_unlocks_round() {
    use crate::app::state::RewindAction;
    use crate::db::chat::RewindCommit;

    let db = Database::open_in_memory().expect("in-memory db");
    let ws = Path::new("/tmp/ws-preview-commit-rewind");
    db.trust_workspace(ws, "ws-preview-commit-rewind")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        variant: None,
    };

    // Turn 1: 发布 Round 1
    let t1 = db
        .begin_turn(ws, None, "start grill", &model)
        .expect("turn 1");
    let sid = t1.session_id.clone();
    db.conn
        .execute(
            "INSERT INTO agent_tool_call
                (external_id, session_id, message_id, call_id, name, arguments_json, status, started_at_ms, position)
             VALUES ('tc-c1', ?1, ?2, 'call-c1', 'preview', '{}', 'completed', 1000, 0)",
            rusqlite::params![sid, t1.assistant_message_id],
        )
        .expect("insert tc-c1");
    db.insert_preview_pending(&sid, "call-c1", "grill_me", "Round 1", "{}")
        .expect("insert c1");
    let ans_json = r#"{"format":"grill_me","round_index":1,"answers":[{"id":"Q1","accepted_recommended":true,"answer":"Yes"}]}"#;
    db.lock_preview_submitted("call-c1", ans_json)
        .expect("submit c1");

    // Turn 2: Preview report 提交并发布 Round 2
    let t2 = db
        .begin_turn(ws, Some(&sid), "<preview-result>", &model)
        .expect("turn 2");
    db.bind_preview_submit_message(&sid, &t2.user_message_id)
        .expect("bind submit");
    db.conn
        .execute(
            "INSERT INTO agent_tool_call
                (external_id, session_id, message_id, call_id, name, arguments_json, status, started_at_ms, position)
             VALUES ('tc-c2', ?1, ?2, 'call-c2', 'preview', '{}', 'completed', 2000, 0)",
            rusqlite::params![sid, t2.assistant_message_id],
        )
        .expect("insert tc-c2");
    db.insert_preview_pending(&sid, "call-c2", "grill_me", "Round 2", "{}")
        .expect("insert c2");

    let rev: i64 = db
        .conn
        .query_row(
            "SELECT revision FROM agent_session WHERE external_id = ?1",
            rusqlite::params![sid],
            |row| row.get(0),
        )
        .expect("revision");

    // 使用 RestorePreviewReport.notice_kind() 走真实 `begin_operation` + `commit_rewind`（验证不触发 SQLite CHECK 约束错误）
    let action = RewindAction::RestorePreviewReport;
    assert!(!action.reverts_files());
    assert!(action.deletes_conversation());
    assert!(!action.fills_draft());
    db.begin_operation(
        ws,
        "op-preview-report-1",
        &sid,
        &t2.user_message_id,
        rev,
        action.as_str(),
        "",
    )
    .expect("begin_operation");
    let commit = RewindCommit {
        operation_id: "op-preview-report-1".to_string(),
        session_id: sid.clone(),
        target_user_message_id: t2.user_message_id.clone(),
        expected_revision: rev,
        kind: action.notice_kind().to_string(),
        delete_conversation: action.deletes_conversation(),
        revert_files: action.reverts_files(),
        restored_file_count: 0,
        files_already_restored: false,
    };
    db.commit_rewind(ws, &commit)
        .expect("commit_rewind must succeed without sqlite CHECK violation");

    let items = db.list_preview_items(&sid).expect("list");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].call_id, "call-c1");
    assert_eq!(items[0].status, PreviewStatus::Pending);
    assert_eq!(items[0].answers_json.as_deref(), Some(ans_json));

    let notices = db.load_notices(ws, &sid).expect("load notices");
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, "restore_preview_report");
    assert_eq!(
        crate::ui::text::rewind_notice(&notices[0].kind, 0, false),
        crate::ui::text::LX_REWIND_NOTICE_PREVIEW_REPORT
    );
}

#[test]
fn rewind_does_not_unlock_manually_cancelled_preview_round() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws = Path::new("/tmp/ws-preview-manual-cancel");
    db.trust_workspace(ws, "ws-preview-manual-cancel")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        variant: None,
    };
    let t1 = db.begin_turn(ws, None, "start", &model).expect("turn 1");
    let sid = t1.session_id.clone();
    db.conn
        .execute(
            "INSERT INTO agent_tool_call
                (external_id, session_id, message_id, call_id, name, arguments_json, status, started_at_ms, position)
             VALUES ('tc-m1', ?1, ?2, 'call-m1', 'preview', '{}', 'completed', 1000, 0)",
            rusqlite::params![sid, t1.assistant_message_id],
        )
        .expect("insert tc-m1");
    db.insert_preview_pending(&sid, "call-m1", "grill_me", "Round 1", "{}")
        .expect("insert m1");
    assert!(db.mark_preview_cancelled("call-m1").expect("manual cancel"));

    // 之后发 Turn 2 并撤回 Turn 2：手动取消的 Round 1 仍应保持 Cancelled，不被误解锁。
    let t2 = db
        .begin_turn(ws, Some(&sid), "later turn", &model)
        .expect("turn 2");
    let tx = db.conn.unchecked_transaction().expect("tx");
    tx.execute(
        "DELETE FROM agent_message WHERE session_id = ?1 AND external_id IN (?2, ?3)",
        rusqlite::params![sid, t2.user_message_id, t2.assistant_message_id],
    )
    .expect("delete t2");
    super::reconcile_preview_on_rewind(&tx, &sid).expect("reconcile");
    tx.commit().expect("commit");

    let items = db.list_preview_items(&sid).expect("list");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, PreviewStatus::Cancelled);
}

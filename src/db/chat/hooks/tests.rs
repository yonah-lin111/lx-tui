//! `db::chat::hooks` 单元测试：联合 sequence 编号、可见/上下文过滤、rewind 清理与级联删除。

use std::path::PathBuf;

use crate::db::Database;
use crate::db::chat::{HookEventInsert, ModelSnapshot, RewindCommit, TurnOutcome, Usage};

fn temp_db() -> (Database, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "lx-db-hooks-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let db = Database::open(&dir.join("lx.db")).expect("open db");
    (db, dir)
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-4.1-mini".into(),
        variant: None,
    }
}

#[test]
fn hook_events_share_sequence_filter_contexts_and_clean_on_rewind() {
    let (db, dir) = temp_db();
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).expect("ws");

    let t1 = db.begin_turn(&ws, None, "turn 1", &model()).expect("t1");
    db.finish(
        &ws,
        &t1.assistant_message_id,
        &[],
        &TurnOutcome::Interrupted,
        Usage::default(),
    )
    .expect("finish t1");

    // 插入一条不可见但带 injected_context 的 SessionStart 记录
    let h1 = db
        .insert_hook_event(
            &ws,
            &HookEventInsert {
                session_id: t1.session_id.clone(),
                event_name: "SessionStart".into(),
                handler_type: "command".into(),
                source: "user".into(),
                source_label: "user".into(),
                status: "completed".into(),
                status_message: None,
                summary_text: String::new(),
                entries_json: "[]".into(),
                injected_context: Some("repo rule A".into()),
                visible: false,
                duration_ms: 12,
                message_id: None,
                step_position: None,
                detail_json: None,
            },
        )
        .expect("insert h1");
    assert!(h1.sequence > t1.assistant_sequence);

    let t2 = db
        .begin_turn(&ws, Some(&t1.session_id), "turn 2", &model())
        .expect("t2");
    assert!(
        t2.user_sequence > h1.sequence,
        "消息 sequence 必须跳过 hook"
    );
    db.finish(
        &ws,
        &t2.assistant_message_id,
        &[],
        &TurnOutcome::Interrupted,
        Usage::default(),
    )
    .expect("finish t2");

    // 插入第二条可见的 Blocked 卡片
    let h2 = db
        .insert_hook_event(
            &ws,
            &HookEventInsert {
                session_id: t1.session_id.clone(),
                event_name: "PreToolUse".into(),
                handler_type: "command".into(),
                source: "repo".into(),
                source_label: "repo".into(),
                status: "blocked".into(),
                status_message: Some("Checking...".into()),
                summary_text: "blocked rm".into(),
                entries_json: "[]".into(),
                injected_context: Some("security note".into()),
                visible: true,
                duration_ms: 42,
                message_id: None,
                step_position: None,
                detail_json: None,
            },
        )
        .expect("insert h2");
    assert!(h2.sequence > t2.assistant_sequence);

    assert_eq!(
        db.load_hook_events(&ws, &t1.session_id).expect("all").len(),
        2
    );
    assert_eq!(
        db.load_visible_hook_events(&ws, &t1.session_id)
            .expect("visible")
            .len(),
        1
    );
    let contexts = db
        .load_hook_contexts(&ws, &t1.session_id)
        .expect("contexts");
    assert_eq!(contexts.len(), 2);
    assert_eq!(contexts[0].injected_context, "repo rule A");
    assert_eq!(contexts[1].injected_context, "security note");

    // rewind 到 turn 2：h2 (sequence >= t2.user_sequence) 必须被清理，h1 必须保留
    db.begin_operation(
        &ws,
        "op-1",
        &t1.session_id,
        &t2.user_message_id,
        t2.revision,
        "delete_only",
        "turn 2",
    )
    .expect("begin op");
    db.commit_rewind(
        &ws,
        &RewindCommit {
            operation_id: "op-1".into(),
            session_id: t1.session_id.clone(),
            target_user_message_id: t2.user_message_id,
            expected_revision: t2.revision,
            kind: "delete_only".into(),
            delete_conversation: true,
            revert_files: false,
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .expect("commit rewind");

    let remaining = db
        .load_hook_events(&ws, &t1.session_id)
        .expect("after rewind");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, h1.id);

    // 锚定到消息内部步骤的 Hook 与 tool_call 共享 step_position 编号空间
    let h_inline = db
        .insert_hook_event(
            &ws,
            &HookEventInsert {
                session_id: t1.session_id.clone(),
                event_name: "PreToolUse".into(),
                handler_type: "command".into(),
                source: "user".into(),
                source_label: "user".into(),
                status: "completed".into(),
                status_message: None,
                summary_text: String::new(),
                entries_json: "[]".into(),
                injected_context: None,
                visible: true,
                duration_ms: 5,
                message_id: Some(t1.assistant_message_id.clone()),
                step_position: Some(0),
                detail_json: None,
            },
        )
        .expect("insert inline hook");
    assert_eq!(
        h_inline.message_id.as_deref(),
        Some(t1.assistant_message_id.as_str())
    );
    assert_eq!(h_inline.step_position, Some(0));

    let ticket = db
        .begin_tool_call(
            &ws,
            &t1.session_id,
            &t1.assistant_message_id,
            "call-after-hook",
            "read",
            "{}",
        )
        .expect("begin tool after hook");
    assert_eq!(ticket.position, 1);

    let _ = std::fs::remove_dir_all(&dir);
}

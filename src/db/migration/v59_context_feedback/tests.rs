//! v59 迁移单元测试：空库、v58 有行升级、已有一列、重复启动、完整性检查与新类型往返/降级。

use std::path::Path;

use crate::db::chat::{
    CONTEXT_INPUT_ESTIMATE_VERSION, ContextInputEstimate, ModelSnapshot, ToolCallResult, TrimAnchor,
};
use crate::db::{Database, SCHEMA_VERSION};

fn temp_db_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-v59-{tag}-{}-{}",
        std::process::id(),
        crate::db::new_external_id("t")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn check_integrity(db: &Database) {
    let integrity: String = db
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
    let mut fk_stmt = db
        .connection()
        .prepare("PRAGMA foreign_key_check")
        .expect("fk prepare");
    let fk_rows: Vec<String> = fk_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("fk query")
        .collect::<std::result::Result<Vec<_>, _>>()
        .expect("fk collect");
    assert!(fk_rows.is_empty(), "foreign key violations: {fk_rows:?}");
}

#[test]
fn v59_fresh_upgrade_from_v58_partial_column_and_idempotent() {
    let dir = temp_db_dir("upgrade");
    let db_path = dir.join("v59.db");

    // 1. 新库初始化到最新 SCHEMA_VERSION（>= 59）。
    let db = Database::open(&db_path).expect("open fresh");
    let version: i64 = db
        .connection()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 59) };
    check_integrity(&db);

    // 2. 写入一条消息与一条工具调用，随后模拟回退到 v58（删掉其中一列模拟“已有一列”场景）。
    let workspace = Path::new("/tmp/lx-v59-ws");
    db.trust_workspace(workspace, "ws").expect("trust");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn = db
        .begin_turn(workspace, None, "hello v59", &model)
        .expect("begin turn");
    let ticket = db
        .begin_tool_call(
            workspace,
            &turn.session_id,
            &turn.assistant_message_id,
            "call-v59-1",
            "read",
            r#"{"path":"a.rs"}"#,
        )
        .expect("begin tool");
    db.mark_tool_running(workspace, &ticket).expect("running");
    db.finish_tool_call(
        workspace,
        &ticket,
        &ToolCallResult::completed(Some(r#"{"content":"orig"}"#.into()))
            .with_model_output("orig model output"),
    )
    .expect("finish");

    // 模拟仅有一列且 user_version = 58。
    db.connection()
        .execute_batch(
            "ALTER TABLE agent_message DROP COLUMN context_input_estimate_json;
             PRAGMA user_version = 58;",
        )
        .expect("downgrade to partial v58");
    drop(db);

    // 3. 重新打开：应幂等补齐缺失列并推进到 SCHEMA_VERSION，不破坏既有行。
    let upgraded = Database::open(&db_path).expect("upgrade from partial v58");
    let version_after: i64 = upgraded
        .connection()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("version after");
    assert_eq!(version_after, SCHEMA_VERSION);
    check_integrity(&upgraded);

    let messages = upgraded
        .load_chat_session(workspace, &turn.session_id)
        .expect("load session")
        .expect("session exists");
    assert_eq!(messages.len(), 2);
    assert!(messages[1].context_input_estimate.is_none());
    assert_eq!(messages[1].tools.len(), 1);
    assert!(messages[1].tools[0].context_trim_anchor.is_none());
    assert_eq!(
        messages[1].tools[0].result_json.as_deref(),
        Some(r#"{"content":"orig"}"#)
    );
    assert_eq!(
        messages[1].tools[0].model_output.as_deref(),
        Some("orig model output")
    );

    // 4. 重复启动幂等。
    drop(upgraded);
    let reopened = Database::open(&db_path).expect("reopen idempotent");
    check_integrity(&reopened);

    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn context_estimate_roundtrip_and_corrupt_json_degrades_safely() {
    let anchor = TrimAnchor {
        batch_id: "trim-1".into(),
        assistant_id: "msg-1".into(),
        before_position: 3,
        ordinal: 0,
        left_call_id: Some("call-a".into()),
    };
    let anchor_json = anchor.to_json().expect("anchor json");
    assert_eq!(TrimAnchor::from_json(&anchor_json), Some(anchor));
    assert!(TrimAnchor::from_json("not-json").is_none());
    assert!(
        TrimAnchor::from_json(
            r#"{"batch_id":"","assistant_id":"msg-1","before_position":0,"ordinal":0}"#
        )
        .is_none()
    );
    assert!(
        TrimAnchor::from_json(
            r#"{"batch_id":"b","assistant_id":"m","before_position":-1,"ordinal":0}"#
        )
        .is_none()
    );

    let est = ContextInputEstimate {
        version: CONTEXT_INPUT_ESTIMATE_VERSION,
        system: 4000,
        tool_definitions: 6000,
        summary: 3000,
        user_context: 5000,
        assistant: 7000,
        tool_calls: 1000,
        tool_results: 16000,
        media_incomplete: true,
    };
    let est_json = est.to_json().expect("est json");
    assert_eq!(ContextInputEstimate::from_json(&est_json), Some(est));
    assert!(ContextInputEstimate::from_json("not-json").is_none());
    // 未知高版本保守降级为 None，不阻断加载。
    assert!(
        ContextInputEstimate::from_json(
            r#"{"version":999,"system":1,"tool_definitions":0,"summary":0,"user_context":0,"assistant":0,"tool_calls":0,"tool_results":0}"#
        )
        .is_none()
    );

    // 验证损坏 JSON 存在库中时，load_chat_session 仍能正常加载且字段降级为 None。
    let dir = temp_db_dir("corrupt");
    let db_path = dir.join("corrupt.db");
    let db = Database::open(&db_path).expect("open");
    let workspace = Path::new("/tmp/lx-v59-corrupt-ws");
    db.trust_workspace(workspace, "ws").expect("trust");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn = db
        .begin_turn(workspace, None, "hi", &model)
        .expect("begin turn");
    let ticket = db
        .begin_tool_call(
            workspace,
            &turn.session_id,
            &turn.assistant_message_id,
            "call-bad",
            "read",
            "{}",
        )
        .expect("begin tool");
    db.connection()
        .execute(
            "UPDATE agent_message SET context_input_estimate_json = '{bad' WHERE external_id = ?1",
            [&turn.assistant_message_id],
        )
        .expect("inject bad est");
    db.connection()
        .execute(
            "UPDATE agent_tool_call SET context_trim_anchor_json = '{bad' WHERE call_id = ?1",
            [&ticket.call_id],
        )
        .expect("inject bad anchor");
    let loaded = db
        .load_chat_session(workspace, &turn.session_id)
        .expect("load session")
        .expect("session exists");
    assert!(loaded[1].context_input_estimate.is_none());
    assert!(loaded[1].tools[0].context_trim_anchor.is_none());

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

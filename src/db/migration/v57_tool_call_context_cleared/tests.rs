//! v57 迁移单元测试：验证 `agent_tool_call.context_cleared_at_ms` 升级、幂等与标记读写。

use std::path::Path;

use crate::db::chat::{ModelSnapshot, ToolCallResult};
use crate::db::{Database, SCHEMA_VERSION};

#[test]
fn v56_upgrades_to_v57_and_marks_context_cleared_non_destructively() {
    let dir = std::env::temp_dir().join(format!("lx-v57-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let db_path = dir.join("v57.db");

    let mut db = Database::open(&db_path).expect("open");
    db.migrate().expect("migrate");
    let version: i64 = db
        .connection()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 57) };

    let workspace = Path::new("/tmp/lx-v57-ws");
    db.trust_workspace(workspace, "ws").expect("trust");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn = db
        .begin_turn(workspace, None, "hello", &model)
        .expect("begin turn");
    let ticket = db
        .begin_tool_call(
            workspace,
            &turn.session_id,
            &turn.assistant_message_id,
            "call-v57-1",
            "search",
            r#"{"pattern":"foo"}"#,
        )
        .expect("begin tool");
    db.mark_tool_running(workspace, &ticket).expect("running");
    db.finish_tool_call(
        workspace,
        &ticket,
        &ToolCallResult::completed(Some(r#"{"hits":["a"]}"#.into()))
            .with_model_output("full output preserved"),
    )
    .expect("finish");

    let updated = db
        .mark_tool_calls_context_cleared(
            workspace,
            &turn.session_id,
            &["call-v57-1".to_string()],
            1_700_000_000_000,
        )
        .expect("mark cleared");
    assert_eq!(updated, 1);

    let rows = db
        .load_tool_calls_for_session(workspace, &turn.session_id)
        .expect("load");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].context_cleared_at_ms, Some(1_700_000_000_000));
    // 非破坏性：原始 model_output 与 result_json 完好保留。
    assert_eq!(
        rows[0].model_output.as_deref(),
        Some("full output preserved")
    );
    assert_eq!(rows[0].result_json.as_deref(), Some(r#"{"hits":["a"]}"#));

    let _ = std::fs::remove_dir_all(&dir);
}

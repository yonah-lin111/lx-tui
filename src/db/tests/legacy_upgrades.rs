//! v7->v8、v11->v12 与 v22->v23 等早期版本迁移回归测试。

use super::*;

/// 构造 v7 现场：完整库建好后把 `agent_message_part` 换回无起止时刻的 v7 定义并回退版本号。
fn seed_v7_database(label: &str, workspace: &Path) -> PathBuf {
    let path = temp_db_path(label);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    {
        let database = Database::open(&path).expect("open to v8");
        database.trust_workspace(workspace, "ws").expect("trust");
        database
            .conn
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 DROP TABLE agent_message_part;
                 CREATE TABLE agent_message_part (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     external_id TEXT NOT NULL UNIQUE,
                     message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
                     position INTEGER NOT NULL CHECK (position >= 0),
                     kind TEXT NOT NULL CHECK (kind IN ('text', 'reasoning')),
                     content TEXT NOT NULL DEFAULT '',
                     provider_metadata_json TEXT,
                     created_at_ms INTEGER NOT NULL,
                     UNIQUE(message_id, position)
                 );
                 PRAGMA foreign_keys = ON;
                 PRAGMA user_version = 7;",
            )
            .expect("back to v7");
    }
    path
}

#[test]
fn v7_database_upgrades_to_v8_with_part_timing_columns() {
    let workspace = workspace_path("v7-part-timing");
    let path = seed_v7_database("v7-part-timing", &workspace);
    let database = Database::open(&path).expect("v7 upgrades to v8");
    assert_eq!(schema_version(&database), SCHEMA_VERSION);
    let columns: Vec<String> = {
        let mut statement = database
            .conn
            .prepare("SELECT name FROM pragma_table_info('agent_message_part')")
            .expect("prepare");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query");
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .expect("collect")
    };
    assert!(
        columns.contains(&"started_at_ms".to_string()),
        "{columns:?}"
    );
    assert!(columns.contains(&"ended_at_ms".to_string()), "{columns:?}");
    let committed = database
        .begin_turn(
            &workspace,
            None,
            "问",
            &chat::ModelSnapshot {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
        )
        .expect("begin");
    database
        .checkpoint(
            &workspace,
            &committed.assistant_message_id,
            &[chat::ChatPart {
                position: 0,
                kind: "reasoning".into(),
                content: "思考".into(),
                provider_metadata_json: None,
                started_at_ms: Some(10),
                ended_at_ms: Some(6_310),
                completed_at_ms: None,
            }],
        )
        .expect("checkpoint");
    let loaded = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("exists");
    let assistant = loaded.last().expect("assistant");
    assert_eq!(assistant.parts[0].started_at_ms, Some(10));
    assert_eq!(assistant.parts[0].ended_at_ms, Some(6_310));
}

/// v11 -> v12：保留历史会话与工具记录，只新增撤销表；重复打开不重复迁移。
#[test]
fn v11_upgrade_adds_rewind_schema_and_keeps_history() {
    let path = temp_db_path("v12-upgrade");
    let workspace = workspace_path("v12-upgrade");
    std::fs::create_dir_all(&workspace).expect("workspace");
    {
        let database = Database::open(&path).expect("open");
        database
            .begin_turn(
                &workspace,
                None,
                "history survives",
                &crate::db::chat::ModelSnapshot {
                    provider: "p".into(),
                    model: "m".into(),
                    variant: None,
                },
            )
            .expect("turn");
        database
            .conn
            .execute_batch(
                "DROP TABLE agent_rewind_operation;
                 DROP TABLE agent_file_mutation;
                 DROP TABLE agent_file_image;
                 DROP TABLE agent_turn_file_scope;
                 DROP TABLE agent_session_notice;
                 PRAGMA user_version = 11;",
            )
            .expect("downgrade");
    }
    let database = Database::open(&path).expect("reopen migrates");
    let version: i64 = database
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    let sessions: i64 = database
        .conn
        .query_row("SELECT COUNT(*) FROM agent_session", [], |row| row.get(0))
        .expect("sessions");
    assert_eq!(sessions, 1, "升级不得清空历史会话");
    let tables: i64 = database
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN
             ('agent_session_notice', 'agent_turn_file_scope', 'agent_file_image',
              'agent_file_mutation', 'agent_rewind_operation')",
            [],
            |row| row.get(0),
        )
        .expect("tables");
    assert_eq!(tables, 5);
    drop(database);
    Database::open(&path).expect("idempotent reopen");
    let _ = std::fs::remove_dir_all(workspace);
}

#[test]
fn migrating_v22_backfills_workspace_position_from_updated_at() {
    let (database, path) = open_test_database("v23-position");
    let older = workspace_path("v23-older");
    let newer = workspace_path("v23-newer");
    database
        .record_workspace_open(&older, "older")
        .expect("record older");
    database
        .record_workspace_open(&newer, "newer")
        .expect("record newer");

    database
        .conn
        .execute(
            "UPDATE workspace SET updated_at = '2024-01-01 00:00:00' WHERE path = ?1",
            [path_string(&older)],
        )
        .expect("timestamp older");
    database
        .conn
        .execute(
            "UPDATE workspace SET updated_at = '2024-02-01 00:00:00' WHERE path = ?1",
            [path_string(&newer)],
        )
        .expect("timestamp newer");
    database
        .conn
        .execute_batch(
            "ALTER TABLE workspace DROP COLUMN position;
             PRAGMA user_version = 22;",
        )
        .expect("downgrade to v22");
    drop(database);

    let database = Database::open(&path).expect("reopen migrates");
    let list = database.list_workspaces().expect("list workspaces");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].path, newer, "旧版最近打开项排在首位");
    assert_eq!(list[0].position, 0);
    assert_eq!(list[1].path, older);
    assert_eq!(list[1].position, 1);
    let version: i64 = database
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    drop(database);
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

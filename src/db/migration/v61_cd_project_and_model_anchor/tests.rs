//! v61 迁移单元测试：三列增量迁移、非空锚点唯一索引、CHECK 约束、旧库升级与幂等重开（M16）。

use std::path::Path;

use crate::db::chat::{ModelSnapshot, ModelSwitchCommit};
use crate::db::{Database, SCHEMA_VERSION};

fn temp_db_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-v61-{tag}-{}-{}",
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

fn has_column(db: &Database, table: &str, column: &str) -> bool {
    let mut stmt = db
        .connection()
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("table_info");
    let names: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("query")
        .collect::<std::result::Result<Vec<_>, _>>()
        .expect("collect");
    names.iter().any(|n| n == column)
}

fn has_index(db: &Database, index_name: &str) -> bool {
    let found: Option<String> = db
        .connection()
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [index_name],
            |row| row.get(0),
        )
        .ok();
    found.is_some()
}

fn model(provider: &str, id: &str, variant: Option<&str>) -> ModelSnapshot {
    ModelSnapshot {
        provider: provider.into(),
        model: id.into(),
        variant: variant.map(str::to_string),
    }
}

fn downgrade_to_v60(db: &Database) {
    db.connection()
        .execute_batch(
            "DROP INDEX IF EXISTS idx_model_switch_user_anchor;
             ALTER TABLE agent_model_switch DROP COLUMN after_user_sequence;
             ALTER TABLE agent_message DROP COLUMN is_prompt_turn;
             ALTER TABLE agent_session DROP COLUMN cd_project_cwd;
             PRAGMA user_version = 60;",
        )
        .expect("downgrade to v60");
}

#[test]
fn v61_fresh_db_creates_columns_and_unique_anchor_index() {
    let dir = temp_db_dir("fresh");
    let db_path = dir.join("lx.db");
    let db = Database::open(&db_path).expect("open fresh db");

    let ver: i64 = db
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(ver, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 61) };

    assert!(has_column(&db, "agent_session", "cd_project_cwd"));
    assert!(has_column(&db, "agent_message", "is_prompt_turn"));
    assert!(has_column(&db, "agent_model_switch", "after_user_sequence"));
    assert!(has_index(&db, "idx_model_switch_user_anchor"));
    check_integrity(&db);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v61_upgrades_from_v60_preserving_legacy_rows_and_idempotent_reopen() {
    let dir = temp_db_dir("upgrade");
    let db_path = dir.join("lx.db");
    let workspace = Path::new("/tmp/lx-v61-ws");

    let db = Database::open(&db_path).expect("open");
    db.ensure_workspace(workspace).expect("ws");
    let turn = db
        .begin_turn(workspace, None, "hello", &model("p1", "m1", Some("low")))
        .expect("turn 1");

    // 写入两条旧式无锚点模型切换记录（验证多个 NULL 锚点不冲突）。
    let commit1 = ModelSwitchCommit {
        session_id: turn.session_id.clone(),
        model: model("p1", "m2", Some("high")),
        from_label: Some("M1 (low)".into()),
        to_label: "M2".into(),
        updated_sources: vec!["core/model".into()],
        injected_prompt: "legacy prompt 1".into(),
        cwd: None,
        to_identity: crate::chat::agent::ModelIdentity {
            display_name: "M2".into(),
            provider_id: "p1".into(),
            model_id: "m2".into(),
            variant: Some("high".into()),
            supports_image_input: false,
        },
    };
    let sw1 = db
        .record_model_switch(workspace, &commit1)
        .expect("sw1")
        .expect("recorded");
    let commit2 = ModelSwitchCommit {
        session_id: turn.session_id.clone(),
        model: model("p2", "m3", None),
        from_label: Some("M2 (high)".into()),
        to_label: "M3".into(),
        updated_sources: vec!["core/model".into()],
        injected_prompt: "legacy prompt 2".into(),
        cwd: None,
        to_identity: crate::chat::agent::ModelIdentity {
            display_name: "M3".into(),
            provider_id: "p2".into(),
            model_id: "m3".into(),
            variant: None,
            supports_image_input: false,
        },
    };
    let sw2 = db
        .record_model_switch(workspace, &commit2)
        .expect("sw2")
        .expect("recorded");

    downgrade_to_v60(&db);
    drop(db);

    // 从 v60 升级到 v61。
    let upgraded = Database::open(&db_path).expect("upgrade to v61");
    let ver: i64 = upgraded
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(ver, SCHEMA_VERSION);
    assert!(has_column(&upgraded, "agent_session", "cd_project_cwd"));
    assert!(has_column(&upgraded, "agent_message", "is_prompt_turn"));
    assert!(has_column(
        &upgraded,
        "agent_model_switch",
        "after_user_sequence"
    ));
    assert!(has_index(&upgraded, "idx_model_switch_user_anchor"));

    let switches = upgraded
        .model_switches(workspace, &turn.session_id)
        .expect("read switches");
    assert_eq!(switches.len(), 2);
    assert_eq!(switches[0].id, sw1.id);
    assert_eq!(switches[0].injected_prompt, "legacy prompt 1");
    assert_eq!(switches[0].after_user_sequence, None);
    assert_eq!(switches[1].id, sw2.id);
    assert_eq!(switches[1].injected_prompt, "legacy prompt 2");
    assert_eq!(switches[1].after_user_sequence, None);

    let cd_project: Option<String> = upgraded
        .connection()
        .query_row(
            "SELECT cd_project_cwd FROM agent_session WHERE external_id = ?1",
            [&turn.session_id],
            |row| row.get(0),
        )
        .expect("select cd_project_cwd");
    assert_eq!(cd_project, None);

    let is_prompt: Option<i64> = upgraded
        .connection()
        .query_row(
            "SELECT is_prompt_turn FROM agent_message WHERE external_id = ?1",
            [&turn.user_message_id],
            |row| row.get(0),
        )
        .expect("select is_prompt_turn");
    assert_eq!(is_prompt, None);
    check_integrity(&upgraded);
    drop(upgraded);

    // 幂等重开。
    let reopened = Database::open(&db_path).expect("reopen");
    let ver2: i64 = reopened
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(ver2, SCHEMA_VERSION);
    check_integrity(&reopened);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v61_enforces_check_constraints_and_unique_user_anchor_index() {
    let dir = temp_db_dir("constraints");
    let db_path = dir.join("lx.db");
    let workspace = Path::new("/tmp/lx-v61-constraints");

    let db = Database::open(&db_path).expect("open");
    db.ensure_workspace(workspace).expect("ws");
    let turn_a = db
        .begin_turn(workspace, None, "a", &model("p1", "m1", None))
        .expect("turn a");
    let turn_b = db
        .begin_turn(workspace, None, "b", &model("p1", "m1", None))
        .expect("turn b");

    // is_prompt_turn 仅允许 NULL / 0 / 1。
    db.connection()
        .execute(
            "UPDATE agent_message SET is_prompt_turn = 1 WHERE external_id = ?1",
            [&turn_a.user_message_id],
        )
        .expect("allow 1");
    db.connection()
        .execute(
            "UPDATE agent_message SET is_prompt_turn = 0 WHERE external_id = ?1",
            [&turn_a.user_message_id],
        )
        .expect("allow 0");
    assert!(
        db.connection()
            .execute(
                "UPDATE agent_message SET is_prompt_turn = 2 WHERE external_id = ?1",
                [&turn_a.user_message_id],
            )
            .is_err(),
        "is_prompt_turn = 2 must violate CHECK"
    );

    // after_user_sequence 允许 0，拒绝负数。
    let insert_switch = |ext_id: &str, sess: &str, seq: i64, anchor: Option<i64>| {
        db.connection().execute(
            r#"INSERT INTO agent_model_switch
                   (external_id, session_id, sequence, after_user_sequence,
                    to_provider, to_model, to_label, updated_sources_json,
                    injected_prompt, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, 'p1', 'm2', 'M2', '[]', 'p', 1)"#,
            rusqlite::params![ext_id, sess, seq, anchor],
        )
    };

    assert!(
        insert_switch("msw-neg", &turn_a.session_id, 10, Some(-1)).is_err(),
        "negative anchor must violate CHECK"
    );
    insert_switch("msw-zero", &turn_a.session_id, 11, Some(0)).expect("anchor 0 allowed");
    assert!(
        insert_switch("msw-zero-dup", &turn_a.session_id, 12, Some(0)).is_err(),
        "duplicate (session_id, 0) must violate unique index"
    );
    // 不同会话允许相同锚点 0。
    insert_switch("msw-zero-other", &turn_b.session_id, 11, Some(0))
        .expect("same anchor in another session allowed");
    // 同会话允许多个 NULL 锚点（旧独立记录）。
    insert_switch("msw-null-1", &turn_a.session_id, 13, None).expect("null 1");
    insert_switch("msw-null-2", &turn_a.session_id, 14, None).expect("null 2");

    check_integrity(&db);
    let _ = std::fs::remove_dir_all(&dir);
}

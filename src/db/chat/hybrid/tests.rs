use std::path::PathBuf;

use rusqlite::{Connection, params};

use super::*;
use crate::db::SCHEMA_VERSION;
use crate::db::chat::ModelSnapshot;

fn temp_db_path(label: &str) -> (PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lx-hybrid-db-{label}-{}-{nanos}",
        std::process::id()
    ));
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).expect("create workspace dir");
    (root, workspace)
}

fn open_test_db(label: &str) -> (Database, PathBuf, PathBuf) {
    let (root, workspace) = temp_db_path(label);
    let db_path = root.join("lx.db");
    let db = Database::open(&db_path).expect("open db");
    db.trust_workspace(&workspace, "ws").expect("trust");
    (db, workspace, root)
}

fn model_snapshot() -> ModelSnapshot {
    ModelSnapshot {
        provider: "example".into(),
        model: "example-chat".into(),
        variant: None,
    }
}

fn sample_run(
    agent_id: &str,
    parent_session_id: &str,
    status: &str,
    created_at_ms: i64,
) -> ExternalRunRecord {
    ExternalRunRecord {
        agent_id: agent_id.into(),
        workspace_id: String::new(),
        parent_session_id: parent_session_id.into(),
        provider: "opencode".into(),
        acp_session_id: format!("ses-{agent_id}"),
        title: format!("Task {agent_id}"),
        cwd: "/tmp/work".into(),
        model: Some("anthropic/claude-sonnet-4".into()),
        status: status.into(),
        last_report: None,
        error_message: None,
        transcript_json: "[]".into(),
        created_at_ms,
        updated_at_ms: created_at_ms,
        completed_at_ms: None,
    }
}

fn schema_version(db: &Database) -> i64 {
    db.conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read user_version")
}

#[test]
fn v39_schema_created_upgraded_from_v38_and_idempotent() {
    let (root, workspace) = temp_db_path("v39-upgrade");
    let db_path = root.join("lx.db");

    {
        let db = Database::open(&db_path).expect("open fresh");
        let version = schema_version(&db);
        assert!(version >= 42);
        assert_eq!(version, SCHEMA_VERSION);
        const { assert!(SCHEMA_VERSION >= 39) };
        assert_eq!(schema_version(&db), SCHEMA_VERSION);

        let table_exists: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_external_run'",
                [],
                |row| row.get(0),
            )
            .expect("table check");
        assert_eq!(table_exists, 1);

        let index_exists: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_external_run_parent'",
                [],
                |row| row.get(0),
            )
            .expect("index check");
        assert_eq!(index_exists, 1);
    }

    // 模拟从 v38 升级到 v40。
    {
        let conn = Connection::open(&db_path).expect("open raw");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE IF EXISTS agent_external_run;
             PRAGMA user_version = 38;
             PRAGMA foreign_keys = ON;",
        )
        .expect("downgrade to v38");
    }

    let upgraded = Database::open(&db_path).expect("upgrade v38 -> latest");
    assert_eq!(schema_version(&upgraded), SCHEMA_VERSION);
    let integrity: String = upgraded
        .conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");

    // 已有外部运行记录的旧会话在 v39 → v40 升级时自动回填为 hybrid。
    let hybrid_turn = upgraded
        .begin_turn(&workspace, None, "old hybrid", &model_snapshot())
        .expect("seed old hybrid");
    let native_turn = upgraded
        .begin_turn(&workspace, None, "old native", &model_snapshot())
        .expect("seed old native");
    upgraded
        .upsert_external_run(
            &workspace,
            &sample_run("ext_backfill", &hybrid_turn.session_id, "idle", 100),
        )
        .expect("seed external run");
    drop(upgraded);
    {
        let conn = Connection::open(&db_path).expect("open raw for v39");
        conn.execute_batch(
            "UPDATE agent_session SET entry_mode = 'native';
             PRAGMA user_version = 39;",
        )
        .expect("reset to v39");
    }
    let backfilled = Database::open(&db_path).expect("upgrade v39 -> latest");
    assert_eq!(schema_version(&backfilled), SCHEMA_VERSION);
    assert_eq!(
        backfilled
            .chat_session_entry_mode(&workspace, &hybrid_turn.session_id)
            .expect("hybrid entry_mode")
            .as_deref(),
        Some("hybrid")
    );
    assert_eq!(
        backfilled
            .chat_session_entry_mode(&workspace, &native_turn.session_id)
            .expect("native entry_mode")
            .as_deref(),
        Some("native")
    );

    // 再次重开验证幂等性。
    drop(backfilled);
    let reopened = Database::open(&db_path).expect("reopen idempotent");
    assert_eq!(schema_version(&reopened), SCHEMA_VERSION);

    drop(reopened);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn upsert_update_list_and_get_exact_and_prefix_match() {
    let (db, workspace, root) = open_test_db("crud");
    let parent = db
        .begin_turn(&workspace, None, "hello", &model_snapshot())
        .expect("begin parent");

    // 故意乱序插入，验证 list_external_runs 按 created_at_ms ASC, agent_id ASC 排序。
    let mut r_late = sample_run("ext_02", &parent.session_id, "running", 2000);
    r_late.model = None;
    let r_early = sample_run("ext_01", &parent.session_id, "idle", 1000);
    let r_same_ts = sample_run("ext_010", &parent.session_id, "completed", 1000);

    db.upsert_external_run(&workspace, &r_late)
        .expect("upsert r_late");
    db.upsert_external_run(&workspace, &r_early)
        .expect("upsert r_early");
    db.upsert_external_run(&workspace, &r_same_ts)
        .expect("upsert r_same_ts");

    // upsert 覆盖同一 agent_id。
    let mut r_early_updated = r_early.clone();
    r_early_updated.title = "Updated title".into();
    r_early_updated.updated_at_ms = 1500;
    db.upsert_external_run(&workspace, &r_early_updated)
        .expect("upsert update");

    let listed = db
        .list_external_runs(&workspace, &parent.session_id)
        .expect("list");
    let ids: Vec<&str> = listed.iter().map(|r| r.agent_id.as_str()).collect();
    assert_eq!(ids, vec!["ext_01", "ext_010", "ext_02"]);
    assert_eq!(listed[0].title, "Updated title");

    // update_external_run_state 更新报告/transcript，并在后续传 None 时保留 last_report 与 transcript_json。
    db.update_external_run_state(
        &workspace,
        "ext_02",
        "idle",
        Some("turn 1 done"),
        None,
        Some(r#"[{"kind":"text","text":"turn 1 done"}]"#),
        None,
    )
    .expect("update to idle");

    db.update_external_run_state(
        &workspace,
        "ext_02",
        "failed",
        None,
        Some("timeout"),
        None,
        Some(2500),
    )
    .expect("update to failed");

    let fetched = db
        .get_external_run(&workspace, &parent.session_id, "ext_02")
        .expect("get exact")
        .expect("exists");
    assert_eq!(fetched.status, "failed");
    assert_eq!(fetched.last_report.as_deref(), Some("turn 1 done"));
    assert_eq!(fetched.error_message.as_deref(), Some("timeout"));
    assert_eq!(
        fetched.transcript_json,
        r#"[{"kind":"text","text":"turn 1 done"}]"#
    );
    assert_eq!(fetched.completed_at_ms, Some(2500));

    // 恢复为 running 时清空 error_message 与 completed_at_ms。
    db.update_external_run_state(&workspace, "ext_02", "running", None, None, None, None)
        .expect("resume to running");
    let resumed = db
        .get_external_run(&workspace, &parent.session_id, "ext_02")
        .expect("get exact")
        .expect("exists");
    assert_eq!(resumed.status, "running");
    assert_eq!(resumed.error_message, None);
    assert_eq!(resumed.completed_at_ms, None);
    assert_eq!(resumed.last_report.as_deref(), Some("turn 1 done"));

    // get_external_run：精确匹配优先于前缀匹配（"ext_01" 同时是 "ext_010" 的前缀）。
    let exact_shadow = db
        .get_external_run(&workspace, &parent.session_id, "ext_01")
        .expect("get exact shadow")
        .expect("exact match wins");
    assert_eq!(exact_shadow.agent_id, "ext_01");

    // 唯一前缀匹配（加入 "ext_beta" 以测试非完整 ID 前缀）。
    let r_beta = sample_run("ext_beta", &parent.session_id, "idle", 3000);
    db.upsert_external_run(&workspace, &r_beta)
        .expect("upsert r_beta");
    let prefix_only = db
        .get_external_run(&workspace, &parent.session_id, "ext_b")
        .expect("get unique prefix");
    assert_eq!(
        prefix_only.as_ref().map(|r| r.agent_id.as_str()),
        Some("ext_beta")
    );

    // 歧义前缀（同时匹配 ext_01, ext_010, ext_02）返回 None。
    assert_eq!(
        db.get_external_run(&workspace, &parent.session_id, "ext_0")
            .expect("ambiguous prefix"),
        None
    );

    // 不存在的 ID 更新返回 SessionMissing。
    let missing_err = db
        .update_external_run_state(&workspace, "ext_missing", "idle", None, None, None, None)
        .expect_err("missing agent_id");
    assert!(matches!(missing_err, DbError::SessionMissing));

    drop(db);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn update_external_run_model_updates_row_and_missing_agent_errors() {
    let (db, workspace, root) = open_test_db("model");
    let parent = db
        .begin_turn(&workspace, None, "model switch", &model_snapshot())
        .expect("begin parent");
    let run = sample_run("ext_model", &parent.session_id, "idle", 100);
    db.upsert_external_run(&workspace, &run)
        .expect("seed external run");

    db.update_external_run_model(&workspace, "ext_model", "openai/gpt-5")
        .expect("update model");
    let fetched = db
        .get_external_run(&workspace, &parent.session_id, "ext_model")
        .expect("get run")
        .expect("row exists");
    assert_eq!(fetched.model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(fetched.status, "idle");
    assert_eq!(fetched.created_at_ms, run.created_at_ms);
    assert!(fetched.updated_at_ms > run.updated_at_ms);

    let missing_err = db
        .update_external_run_model(&workspace, "ext_missing", "openai/gpt-5")
        .expect_err("missing agent_id");
    assert!(matches!(missing_err, DbError::SessionMissing));

    drop(db);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn recover_stale_external_runs_marks_running_interrupted_and_idle_completed() {
    let (db, workspace, root) = open_test_db("recover");
    let parent_a = db
        .begin_turn(&workspace, None, "session a", &model_snapshot())
        .expect("parent a");
    let parent_b = db
        .begin_turn(&workspace, None, "session b", &model_snapshot())
        .expect("parent b");

    let mut completed = sample_run("ext_done", &parent_a.session_id, "completed", 100);
    completed.completed_at_ms = Some(150);
    let mut idle = sample_run("ext_idle", &parent_a.session_id, "idle", 200);
    idle.updated_at_ms = 260;
    let mut running_1 = sample_run("ext_run_1", &parent_a.session_id, "running", 300);
    running_1.updated_at_ms = 340;
    let running_2 = sample_run("ext_run_2", &parent_a.session_id, "running", 400);
    let other_session_running = sample_run("ext_other", &parent_b.session_id, "running", 500);

    for run in [
        &completed,
        &idle,
        &running_1,
        &running_2,
        &other_session_running,
    ] {
        db.upsert_external_run(&workspace, run).expect("seed run");
    }

    let recovered = db
        .recover_stale_external_runs(&workspace, &parent_a.session_id)
        .expect("recover stale");
    assert_eq!(recovered, 3);

    let runs_a = db
        .list_external_runs(&workspace, &parent_a.session_id)
        .expect("list a");
    assert_eq!(runs_a[0].status, "completed");
    assert_eq!(runs_a[0].completed_at_ms, Some(150));
    assert_eq!(runs_a[1].status, "completed");
    assert_eq!(runs_a[1].completed_at_ms, Some(260));

    assert_eq!(runs_a[2].status, "interrupted");
    assert_eq!(runs_a[2].completed_at_ms, Some(340));
    assert_eq!(runs_a[3].status, "interrupted");
    assert_eq!(runs_a[3].completed_at_ms, Some(400));

    // 不影响其他父会话的 running 记录。
    let runs_b = db
        .list_external_runs(&workspace, &parent_b.session_id)
        .expect("list b");
    assert_eq!(runs_b.len(), 1);
    assert_eq!(runs_b[0].status, "running");

    drop(db);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deleting_parent_session_cascades_external_runs() {
    let (db, workspace, root) = open_test_db("cascade");
    let parent_a = db
        .begin_turn(&workspace, None, "session a", &model_snapshot())
        .expect("parent a");
    let parent_b = db
        .begin_turn(&workspace, None, "session b", &model_snapshot())
        .expect("parent b");

    db.upsert_external_run(
        &workspace,
        &sample_run("ext_a1", &parent_a.session_id, "idle", 100),
    )
    .expect("seed a1");
    db.upsert_external_run(
        &workspace,
        &sample_run("ext_a2", &parent_a.session_id, "completed", 200),
    )
    .expect("seed a2");
    db.upsert_external_run(
        &workspace,
        &sample_run("ext_b1", &parent_b.session_id, "running", 300),
    )
    .expect("seed b1");

    db.delete_chat_session(&workspace, &parent_a.session_id)
        .expect("delete parent_a");

    let remaining_a: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_external_run WHERE parent_session_id = ?1",
            params![parent_a.session_id],
            |row| row.get(0),
        )
        .expect("count a");
    assert_eq!(remaining_a, 0);

    let remaining_b = db
        .list_external_runs(&workspace, &parent_b.session_id)
        .expect("list b");
    assert_eq!(remaining_b.len(), 1);
    assert_eq!(remaining_b[0].agent_id, "ext_b1");

    drop(db);
    let _ = std::fs::remove_dir_all(&root);
}

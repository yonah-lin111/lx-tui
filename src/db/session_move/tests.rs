//! `/move` 会话工作区迁移持久化单测：
//! - 跨工作区原子迁移（`agent_session.workspace_id` + `cwd` + `agent_cwd_switch` `source='move'`）
//! - 同 git 仓库主工作区 ↔ linked worktree 迁移
//! - 子 agent / BTW 子会话归属跟随迁移，删除旧工作区不级联误删
//! - 旧表 `CHECK (source IN ('user', 'tool'))` 幂等自愈 rebuild（不递增 `SCHEMA_VERSION`）
//! - 迁移提示自动经 `assemble_turn_input` 包装为 `<system-update>`

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use super::*;
use crate::chat::context::{AssemblyInput, assemble};
use crate::chat::events::ModelItem;
use crate::db::SCHEMA_VERSION;
use crate::db::chat::{ModelSnapshot, TurnOutcome, Usage};

struct MoveDbFixture {
    root: PathBuf,
    ws_a: PathBuf,
    ws_b: PathBuf,
    db_path: PathBuf,
    db: Option<Database>,
}

impl MoveDbFixture {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "lx-db-session-move-{label}-{}-{nanos:x}-{seq:x}",
            std::process::id()
        ));
        let ws_a = root.join("ws-a");
        let ws_b = root.join("ws-b");
        std::fs::create_dir_all(&ws_a).expect("create ws_a");
        std::fs::create_dir_all(&ws_b).expect("create ws_b");
        let db_path = root.join("lx.db");
        let db = Database::open(&db_path).expect("open db");
        db.trust_workspace(&ws_a, "ws-a").expect("trust a");
        db.trust_workspace(&ws_b, "ws-b").expect("trust b");
        Self {
            root,
            ws_a,
            ws_b,
            db_path,
            db: Some(db),
        }
    }

    fn db(&self) -> &Database {
        self.db.as_ref().expect("db alive")
    }

    fn model() -> ModelSnapshot {
        ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        }
    }

    fn complete_turn(&self, ws: &Path, session_id: Option<&str>, text: &str) -> String {
        let turn = self
            .db()
            .begin_turn(ws, session_id, text, &Self::model())
            .expect("begin turn");
        self.db()
            .finish(
                ws,
                &turn.assistant_message_id,
                &[],
                &TurnOutcome::Complete {
                    stop_reason: Some("stop".into()),
                },
                Usage::default(),
            )
            .expect("finish turn");
        turn.session_id
    }
}

impl Drop for MoveDbFixture {
    fn drop(&mut self) {
        self.db.take();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn move_session_across_workspaces_updates_session_children_and_records_move_switch() {
    let f = MoveDbFixture::new("cross-ws");
    let sid = f.complete_turn(&f.ws_a, None, "hello from ws_a");

    // 构造一个子 agent 会话记录以验证家族级联迁移不被旧工作区删除误伤。
    let ws_a_id = f
        .db()
        .workspace_external_id(&f.ws_a)
        .expect("ws_a id")
        .expect("ws_a");
    let now = now_ms();
    f.db()
        .conn
        .execute(
            r#"INSERT INTO agent_session
                   (external_id, workspace_id, source, entry_mode, title, first_user_message,
                    status, archived, created_at_ms, updated_at_ms, last_message_at_ms)
               VALUES ('child-1', ?1, 'subagent', 'native', 'Child', 'task', 'active', 0, ?2, ?2, ?2)"#,
            params![ws_a_id, now],
        )
        .expect("insert child session");
    f.db()
        .conn
        .execute(
            r#"INSERT INTO agent_subagent
                   (external_id, parent_session_id, child_session_id, status, role,
                    created_at_ms, updated_at_ms)
               VALUES ('ag-1', ?1, 'child-1', 'completed', 'worker', ?2, ?2)"#,
            params![sid, now],
        )
        .expect("insert agent_subagent");

    let uninitialized_ws_c = f.root.join("ws-c-new");
    std::fs::create_dir_all(&uninitialized_ws_c).expect("create ws_c");

    let res = f
        .db()
        .move_session_workspace(&sid, &uninitialized_ws_c, &uninitialized_ws_c)
        .expect("move session");
    assert_eq!(res.session_id, sid);
    assert_eq!(res.old_workspace, f.ws_a);
    assert_eq!(res.new_workspace, uninitialized_ws_c);
    assert_eq!(res.from_cwd, f.ws_a);
    assert_eq!(res.to_cwd, uninitialized_ws_c);

    let sw = res.switch_record.expect("switch record written");
    assert_eq!(sw.source, CwdSwitchSource::Move);
    assert!(
        sw.injected_prompt
            .contains("The user moved this session to another workspace.")
    );
    assert!(sw.injected_prompt.contains(&f.ws_a.display().to_string()));
    assert!(
        sw.injected_prompt
            .contains(&uninitialized_ws_c.display().to_string())
    );
    assert!(!sw.injected_prompt.contains("<system-update>"));

    // 会话已迁移出 ws_a，移入 ws_c，且删除 ws_a 后主会话与子会话仍完好存在。
    assert!(
        f.db()
            .list_chat_sessions(&f.ws_a, 0, 20)
            .expect("list a")
            .is_empty()
    );
    let list_c = f
        .db()
        .list_chat_sessions(&uninitialized_ws_c, 0, 20)
        .expect("list c");
    assert_eq!(list_c.len(), 1);
    assert_eq!(list_c[0].external_id, sid);
    assert_eq!(
        f.db()
            .session_cwd(&uninitialized_ws_c, &sid)
            .expect("session cwd"),
        Some(uninitialized_ws_c.clone())
    );

    f.db().delete_workspace(&f.ws_a).expect("delete old ws_a");
    assert_eq!(
        f.db()
            .load_chat_session(&uninitialized_ws_c, &sid)
            .expect("load moved")
            .expect("present")
            .len(),
        2
    );
    let child_ws: String = f
        .db()
        .conn
        .query_row(
            "SELECT w.path FROM agent_session s JOIN workspace w ON w.external_id = s.workspace_id WHERE s.external_id = 'child-1'",
            [],
            |row| row.get(0),
        )
        .expect("child ws");
    assert_eq!(PathBuf::from(child_ws), uninitialized_ws_c);

    // 验证下一轮上下文装配自动把 `source='move'` 包装为 `<system-update>` 注入历史。
    let msgs = f
        .db()
        .load_chat_session(&uninitialized_ws_c, &sid)
        .expect("msgs")
        .expect("some");
    let switches = f
        .db()
        .cwd_switches(&uninitialized_ws_c, &sid)
        .expect("switches");
    let model = MoveDbFixture::model();
    let assembled = assemble(&AssemblyInput {
        messages: &msgs,
        draft: "continue here",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(100_000),
        output_limit: Some(4_000),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &switches,
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: false,
        current_user_sequence: None,
    });
    assert!(
        assembled.request.items.iter().any(|item| match item {
            ModelItem::UserText(text) => {
                text.contains("<system-update>")
                    && text.contains("The user moved this session to another workspace.")
                    && text.contains(&uninitialized_ws_c.display().to_string())
            }
            _ => false,
        }),
        "next turn must inject <system-update> describing the workspace move"
    );
}

#[test]
fn move_session_between_main_repo_and_worktree_keeps_repo_key_and_updates_cwd() {
    let f = MoveDbFixture::new("worktree");
    let wt = f.root.join("ws-a-wt-feat");
    std::fs::create_dir_all(&wt).expect("create wt");
    let sid = f.complete_turn(&f.ws_a, None, "start on main");

    let res = f
        .db()
        .move_session_workspace(&sid, &f.ws_a, &wt)
        .expect("move to worktree");
    assert_eq!(res.old_workspace, f.ws_a);
    assert_eq!(res.new_workspace, f.ws_a);
    assert_eq!(res.from_cwd, f.ws_a);
    assert_eq!(res.to_cwd, wt);
    let sw = res.switch_record.expect("switch record for cwd change");
    assert_eq!(sw.source, CwdSwitchSource::Move);
    assert_eq!(
        f.db().session_cwd(&f.ws_a, &sid).expect("cwd"),
        Some(wt.clone())
    );
}

#[test]
fn move_session_missing_returns_session_missing_error() {
    let f = MoveDbFixture::new("missing");
    let err = f
        .db()
        .move_session_workspace("nonexistent", &f.ws_b, &f.ws_b)
        .expect_err("must fail");
    assert!(matches!(err, DbError::SessionMissing));
}

#[test]
fn reopen_upgrades_legacy_cwd_switch_check_constraint_without_bumping_schema_version() {
    let mut f = MoveDbFixture::new("legacy-check");
    let sid = f.complete_turn(&f.ws_a, None, "before rebuild");
    f.db()
        .conn
        .execute_batch(
            r#"
            PRAGMA foreign_keys = OFF;
            DROP TABLE agent_cwd_switch;
            CREATE TABLE agent_cwd_switch (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                external_id TEXT NOT NULL UNIQUE,
                session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
                sequence INTEGER NOT NULL,
                from_cwd TEXT NOT NULL,
                to_cwd TEXT NOT NULL,
                source TEXT NOT NULL CHECK (source IN ('user', 'tool')),
                injected_prompt TEXT NOT NULL DEFAULT '',
                created_at_ms INTEGER NOT NULL,
                UNIQUE(session_id, sequence)
            );
            PRAGMA foreign_keys = ON;
            "#,
        )
        .expect("install old constraint");
    f.db()
        .record_cwd_switch(
            &f.ws_a,
            &crate::db::cwd_switch::CwdSwitchCommit {
                session_id: sid.clone(),
                from_cwd: f.ws_a.to_string_lossy().into_owned(),
                to_cwd: f.ws_b.to_string_lossy().into_owned(),
                source: CwdSwitchSource::User,
                injected_prompt: "old".into(),
            },
        )
        .expect("seed old user switch");
    f.db.take();

    let reopened = Database::open(&f.db_path).expect("reopen should heal CHECK constraint");
    let version: i64 = reopened
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);

    let res = reopened
        .move_session_workspace(&sid, &f.ws_b, &f.ws_b)
        .expect("move after rebuild");
    assert!(res.switch_record.is_some());
    let rows = reopened.cwd_switches(&f.ws_b, &sid).expect("switches");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].source, CwdSwitchSource::User);
    assert_eq!(rows[1].source, CwdSwitchSource::Move);
}

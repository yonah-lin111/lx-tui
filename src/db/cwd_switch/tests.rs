//! 会话工作目录切换持久化与 rewind/fork 事务辅助单测。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use super::*;
use crate::db::chat::{ModelSnapshot, TurnCommitted, TurnOutcome, Usage};
use crate::db::sandbox::PermissionSwitchCommit;

struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
    db: Database,
}

impl Fixture {
    fn new(label: &str) -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "lx-db-cwd-switch-{label}-{}-{nanos:x}-{seq:x}",
            std::process::id()
        ));
        let workspace = root.join("ws");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        let db = Database::open(&root.join("lx.db")).expect("open db");
        db.trust_workspace(&workspace, "ws").expect("trust ws");
        Self {
            root,
            workspace,
            db,
        }
    }

    fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn model() -> ModelSnapshot {
        ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        }
    }

    fn start_turn(&self, session_id: Option<&str>, text: &str) -> TurnCommitted {
        let turn = self
            .db
            .begin_turn(self.workspace(), session_id, text, &Self::model())
            .expect("begin turn");
        self.db
            .finish(
                self.workspace(),
                &turn.assistant_message_id,
                &[],
                &TurnOutcome::Complete {
                    stop_reason: Some("stop".into()),
                },
                Usage::default(),
            )
            .expect("finish turn");
        turn
    }

    /// 插入一个没有消息行的空会话（用于验证 0 消息时的用户 `/cd` 语义）。
    fn create_empty_session(&self, session_id: &str) {
        let ws_id = self
            .db
            .workspace_external_id(self.workspace())
            .expect("ws id")
            .expect("ws present");
        let now = now_ms();
        self.db
            .conn
            .execute(
                r#"INSERT INTO agent_session
                       (external_id, workspace_id, source, entry_mode, title, first_user_message,
                        status, archived, created_at_ms, updated_at_ms, last_message_at_ms)
                   VALUES (?1, ?2, 'native', 'native', 'Empty', '', 'active', 0, ?3, ?3, ?3)"#,
                params![session_id, ws_id, now],
            )
            .expect("insert empty session");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn cwd_switch_source_round_trips() {
    for source in [CwdSwitchSource::User, CwdSwitchSource::Tool] {
        assert_eq!(CwdSwitchSource::parse(source.as_str()), Some(source));
    }
    assert_eq!(CwdSwitchSource::User.as_str(), "user");
    assert_eq!(CwdSwitchSource::Tool.as_str(), "tool");
    assert_eq!(CwdSwitchSource::parse("other"), None);
    assert_eq!(CwdSwitchSource::parse(""), None);
}

#[test]
fn session_cwd_and_set_session_cwd_roundtrip_and_ownership_checks() {
    let fixture = Fixture::new("roundtrip");
    let other_ws = fixture.root.join("other-ws");
    std::fs::create_dir_all(&other_ws).expect("other ws");
    fixture
        .db
        .trust_workspace(&other_ws, "other")
        .expect("trust other");
    let unregistered_ws = fixture.root.join("unregistered-ws");

    let turn = fixture.start_turn(None, "turn 1");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &turn.session_id)
            .expect("initial"),
        None
    );

    // 写入与回读 cwd。
    let target_dir = fixture.root.join("target-dir");
    fixture
        .db
        .set_session_cwd(fixture.workspace(), &turn.session_id, Some(&target_dir))
        .expect("set cwd");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &turn.session_id)
            .expect("read set cwd"),
        Some(target_dir.clone())
    );

    // 置回 None 后返回 None。
    fixture
        .db
        .set_session_cwd(fixture.workspace(), &turn.session_id, None)
        .expect("clear cwd");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &turn.session_id)
            .expect("read cleared cwd"),
        None
    );

    // 数据库中存在空字符串时也映射为 None。
    fixture
        .db
        .set_session_cwd(fixture.workspace(), &turn.session_id, Some(Path::new("")))
        .expect("set empty cwd");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &turn.session_id)
            .expect("read empty cwd"),
        None
    );

    // 缺失会话与跨工作区调用必须返回 SessionMissing。
    assert!(matches!(
        fixture
            .db
            .set_session_cwd(fixture.workspace(), "sess-missing", Some(&target_dir)),
        Err(DbError::SessionMissing)
    ));
    assert!(matches!(
        fixture
            .db
            .set_session_cwd(&other_ws, &turn.session_id, Some(&target_dir)),
        Err(DbError::SessionMissing)
    ));
    assert!(matches!(
        fixture
            .db
            .set_session_cwd(&unregistered_ws, &turn.session_id, Some(&target_dir)),
        Err(DbError::WorkspaceMissing)
    ));

    // 查询缺失/跨工作区/未登记工作区的 session_cwd 返回 Ok(None)。
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), "sess-missing")
            .expect("missing session cwd"),
        None
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(&other_ws, &turn.session_id)
            .expect("cross ws cwd"),
        None
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(&unregistered_ws, &turn.session_id)
            .expect("unregistered ws cwd"),
        None
    );
}

#[test]
fn record_cwd_switch_handles_zero_messages_noop_tool_and_shared_sequence() {
    let fixture = Fixture::new("record");

    // 1) 0 消息时 User 切换：更新 agent_session.cwd，但不插时间线行。
    let empty_id = "sess-empty-user";
    fixture.create_empty_session(empty_id);
    let user_empty_res = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: empty_id.into(),
                from_cwd: "/ws".into(),
                to_cwd: "/other".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "<system-update>ignored</system-update>".into(),
            },
        )
        .expect("record user at 0 msgs");
    assert_eq!(user_empty_res, None);
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), empty_id)
            .expect("empty session cwd"),
        Some(PathBuf::from("/other"))
    );
    assert!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), empty_id)
            .expect("empty switches")
            .is_empty()
    );

    // 2) 有消息会话：from == to 不插时间线行，但仍同步 agent_session.cwd。
    let turn1 = fixture.start_turn(None, "turn 1");
    assert_eq!(turn1.user_sequence, 0);
    assert_eq!(turn1.assistant_sequence, 1);
    let noop_user = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/ws".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "noop".into(),
            },
        )
        .expect("noop user");
    assert_eq!(noop_user, None);
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &turn1.session_id)
            .expect("cwd after noop"),
        Some(PathBuf::from("/ws"))
    );
    assert!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &turn1.session_id)
            .expect("switches after noop")
            .is_empty()
    );

    let noop_tool = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/ws".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("noop tool");
    assert_eq!(noop_tool, None);

    // 3) Tool 切换（from != to）插入时间线，sequence 紧跟 assistant_sequence(1) 分配为 2。
    let sw_tool = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/repo-b".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record tool switch")
        .expect("tool switch created");
    assert!(
        sw_tool.id.starts_with("csw-"),
        "unexpected id {}",
        sw_tool.id
    );
    assert_eq!(sw_tool.sequence, 2);
    assert_eq!(sw_tool.from_cwd, "/ws");
    assert_eq!(sw_tool.to_cwd, "/repo-b");
    assert_eq!(sw_tool.source, CwdSwitchSource::Tool);
    assert_eq!(sw_tool.injected_prompt, "");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &turn1.session_id)
            .expect("cwd after tool"),
        Some(PathBuf::from("/repo-b"))
    );

    // 4) 与权限切换、后续消息共用递增 sequence。
    let psw = fixture
        .db
        .record_permission_switch(
            fixture.workspace(),
            &PermissionSwitchCommit {
                session_id: turn1.session_id.clone(),
                from_mode: "workspace-write".into(),
                to_mode: "read-only".into(),
                injected_prompt: "perm".into(),
            },
        )
        .expect("perm switch")
        .expect("perm created");
    assert_eq!(psw.sequence, 3);

    // 5) User 在已有消息时插入时间线，sequence 越过权限切换取 4。
    let sw_user = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn1.session_id.clone(),
                from_cwd: "/repo-b".into(),
                to_cwd: "/repo-c".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "switched to /repo-c".into(),
            },
        )
        .expect("record user switch")
        .expect("user switch created");
    assert!(sw_user.id.starts_with("csw-"));
    assert_eq!(sw_user.sequence, 4);
    assert_eq!(sw_user.source, CwdSwitchSource::User);
    assert_eq!(sw_user.injected_prompt, "switched to /repo-c");

    // 6) 下一轮消息的 sequence 必须越过目录切换取 5 / 6。
    let turn2 = fixture.start_turn(Some(&turn1.session_id), "turn 2");
    assert_eq!(turn2.user_sequence, 5);
    assert_eq!(turn2.assistant_sequence, 6);

    // 7) 错误路径校验。
    assert!(matches!(
        fixture.db.record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: "sess-missing".into(),
                from_cwd: "/a".into(),
                to_cwd: "/b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: String::new(),
            },
        ),
        Err(DbError::SessionMissing)
    ));
    let unregistered_ws = fixture.root.join("unregistered");
    assert!(matches!(
        fixture.db.record_cwd_switch(
            &unregistered_ws,
            &CwdSwitchCommit {
                session_id: turn1.session_id,
                from_cwd: "/a".into(),
                to_cwd: "/b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: String::new(),
            },
        ),
        Err(DbError::WorkspaceMissing)
    ));
}

#[test]
fn cwd_switches_orders_records_and_enforces_ownership() {
    let fixture = Fixture::new("list-order");
    let other_ws = fixture.root.join("other-ws");
    std::fs::create_dir_all(&other_ws).expect("other ws");
    fixture
        .db
        .trust_workspace(&other_ws, "other")
        .expect("trust other");

    let turn = fixture.start_turn(None, "turn 1");
    let s1 = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn.session_id.clone(),
                from_cwd: "/a".into(),
                to_cwd: "/b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "first".into(),
            },
        )
        .expect("s1")
        .expect("s1 rec");
    let s2 = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn.session_id.clone(),
                from_cwd: "/b".into(),
                to_cwd: "/c".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("s2")
        .expect("s2 rec");

    let loaded = fixture
        .db
        .cwd_switches(fixture.workspace(), &turn.session_id)
        .expect("load switches");
    assert_eq!(loaded, vec![s1, s2]);

    assert!(matches!(
        fixture.db.cwd_switches(fixture.workspace(), "sess-unknown"),
        Err(DbError::SessionMissing)
    ));
    assert!(matches!(
        fixture.db.cwd_switches(&other_ws, &turn.session_id),
        Err(DbError::SessionMissing)
    ));
    assert!(matches!(
        fixture
            .db
            .cwd_switches(&fixture.root.join("missing-ws"), &turn.session_id),
        Err(DbError::WorkspaceMissing)
    ));
}

#[test]
fn rollback_cwd_switch_in_tx_covers_no_delete_partial_full_and_missing_session() {
    let fixture = Fixture::new("rollback");
    let t1 = fixture.start_turn(None, "turn 1");
    let sw1 = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/dir-b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "to b".into(),
            },
        )
        .expect("sw1")
        .expect("sw1 rec");
    let t2 = fixture.start_turn(Some(&t1.session_id), "turn 2");
    let sw2 = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t1.session_id.clone(),
                from_cwd: "/dir-b".into(),
                to_cwd: "/dir-c".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("sw2")
        .expect("sw2 rec");
    let t3 = fixture.start_turn(Some(&t1.session_id), "turn 3");

    // 1) delete_conversation = false：保留所有切换与当前 cwd。
    {
        let tx = fixture.db.write_transaction().expect("tx");
        rollback_cwd_switch_in_tx(&tx, &t1.session_id, t2.user_sequence, false)
            .expect("noop rollback");
        tx.commit().expect("commit");
    }
    assert_eq!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &t1.session_id)
            .expect("switches after false"),
        vec![sw1.clone(), sw2.clone()]
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &t1.session_id)
            .expect("cwd after false"),
        Some(PathBuf::from("/dir-c"))
    );

    // 2) 回滚 t3（target_sequence 在 sw2 之后）：不删切换，cwd 仍保持 sw2 的 /dir-c。
    {
        let tx = fixture.db.write_transaction().expect("tx");
        rollback_cwd_switch_in_tx(&tx, &t1.session_id, t3.user_sequence, true)
            .expect("rollback t3");
        tx.commit().expect("commit");
    }
    assert_eq!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &t1.session_id)
            .expect("switches after t3"),
        vec![sw1.clone(), sw2]
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &t1.session_id)
            .expect("cwd after t3"),
        Some(PathBuf::from("/dir-c"))
    );

    // 3) 回滚 t2（删掉 sw2，保留 sw1）：cwd 回滚到存活 sw1 的 to_cwd (/dir-b)。
    {
        let tx = fixture.db.write_transaction().expect("tx");
        rollback_cwd_switch_in_tx(&tx, &t1.session_id, t2.user_sequence, true)
            .expect("rollback t2");
        tx.commit().expect("commit");
    }
    assert_eq!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &t1.session_id)
            .expect("switches after t2"),
        vec![sw1.clone()]
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &t1.session_id)
            .expect("cwd after t2"),
        Some(PathBuf::from("/dir-b"))
    );

    // 4) 回滚到 sw1 起点（全部切换均被删）：cwd 回滚到被删首条 sw1 的 from_cwd (/ws)。
    {
        let tx = fixture.db.write_transaction().expect("tx");
        rollback_cwd_switch_in_tx(&tx, &t1.session_id, sw1.sequence, true)
            .expect("rollback all switches");
        tx.commit().expect("commit");
    }
    assert!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &t1.session_id)
            .expect("switches empty")
            .is_empty()
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &t1.session_id)
            .expect("cwd restored to from_cwd"),
        Some(PathBuf::from("/ws"))
    );

    // 5) 会话已被整删时再次调用不会报错。
    {
        let tx = fixture.db.write_transaction().expect("tx");
        rollback_cwd_switch_in_tx(&tx, "sess-deleted", 0, true).expect("missing session safe");
        tx.commit().expect("commit");
    }
}

#[test]
fn resolve_effective_cwd_and_copy_cwd_switches_for_fork_cover_all_boundaries() {
    let fixture = Fixture::new("fork-helpers");
    let t1 = fixture.start_turn(None, "turn 1");
    let sw1 = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/dir-b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "step 1".into(),
            },
        )
        .expect("sw1")
        .expect("sw1 rec");
    let t2 = fixture.start_turn(Some(&t1.session_id), "turn 2");
    let sw2 = fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t1.session_id.clone(),
                from_cwd: "/dir-b".into(),
                to_cwd: "/dir-c".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("sw2")
        .expect("sw2 rec");
    let t3 = fixture.start_turn(Some(&t1.session_id), "turn 3");

    // 边界推算：
    // - Full session (i64::MAX) -> 沿用 source_cwd。
    assert_eq!(
        resolve_effective_cwd_for_fork(
            fixture.db.connection(),
            &t1.session_id,
            Some("/dir-c".into()),
            i64::MAX,
        )
        .expect("full fork"),
        Some("/dir-c".into())
    );
    // - 在 t3 之前分叉 -> 取 sw2.to_cwd ("/dir-c")。
    assert_eq!(
        resolve_effective_cwd_for_fork(
            fixture.db.connection(),
            &t1.session_id,
            Some("/fallback".into()),
            t3.user_sequence,
        )
        .expect("before t3"),
        Some("/dir-c".into())
    );
    // - 在 t2 之前分叉 -> 取 sw1.to_cwd ("/dir-b")。
    assert_eq!(
        resolve_effective_cwd_for_fork(
            fixture.db.connection(),
            &t1.session_id,
            Some("/fallback".into()),
            t2.user_sequence,
        )
        .expect("before t2"),
        Some("/dir-b".into())
    );
    // - 在 sw1 之前分叉（如 t1 边界）-> 取 sw1.from_cwd ("/ws")。
    assert_eq!(
        resolve_effective_cwd_for_fork(
            fixture.db.connection(),
            &t1.session_id,
            Some("/fallback".into()),
            sw1.sequence,
        )
        .expect("before sw1"),
        Some("/ws".into())
    );

    // - 无切换记录的会话：回退 source_cwd（Some 或 None）。
    let plain_turn = fixture.start_turn(None, "plain");
    assert_eq!(
        resolve_effective_cwd_for_fork(
            fixture.db.connection(),
            &plain_turn.session_id,
            Some("/draft-cwd".into()),
            plain_turn.user_sequence,
        )
        .expect("no switches with source_cwd"),
        Some("/draft-cwd".into())
    );
    assert_eq!(
        resolve_effective_cwd_for_fork(
            fixture.db.connection(),
            &plain_turn.session_id,
            None,
            plain_turn.user_sequence,
        )
        .expect("no switches none"),
        None
    );

    // 复制边界前切换记录：在 t3 之前应复制 sw1 和 sw2；在 t2 之前只复制 sw1。
    let fork_before_t3 = "sess-fork-t3";
    let fork_before_t2 = "sess-fork-t2";
    fixture.create_empty_session(fork_before_t3);
    fixture.create_empty_session(fork_before_t2);
    {
        let tx = fixture.db.write_transaction().expect("tx");
        copy_cwd_switches_for_fork(&tx, &t1.session_id, fork_before_t3, 0, t3.user_sequence)
            .expect("copy t3");
        copy_cwd_switches_for_fork(&tx, &t1.session_id, fork_before_t2, 0, t2.user_sequence)
            .expect("copy t2");
        tx.commit().expect("commit");
    }

    let copied_t3 = fixture
        .db
        .cwd_switches(fixture.workspace(), fork_before_t3)
        .expect("load copied t3");
    assert_eq!(copied_t3.len(), 2);
    assert_ne!(copied_t3[0].id, sw1.id);
    assert_ne!(copied_t3[1].id, sw2.id);
    assert!(copied_t3[0].id.starts_with("csw-"));
    assert!(copied_t3[1].id.starts_with("csw-"));
    assert_eq!(copied_t3[0].sequence, sw1.sequence);
    assert_eq!(copied_t3[0].from_cwd, sw1.from_cwd);
    assert_eq!(copied_t3[0].to_cwd, sw1.to_cwd);
    assert_eq!(copied_t3[0].source, CwdSwitchSource::User);
    assert_eq!(copied_t3[0].injected_prompt, "step 1");
    assert_eq!(copied_t3[0].created_at_ms, sw1.created_at_ms);
    assert_eq!(copied_t3[1].sequence, sw2.sequence);
    assert_eq!(copied_t3[1].source, CwdSwitchSource::Tool);

    let copied_t2 = fixture
        .db
        .cwd_switches(fixture.workspace(), fork_before_t2)
        .expect("load copied t2");
    assert_eq!(copied_t2.len(), 1);
    assert_eq!(copied_t2[0].sequence, sw1.sequence);
    assert_eq!(copied_t2[0].to_cwd, "/dir-b");
}

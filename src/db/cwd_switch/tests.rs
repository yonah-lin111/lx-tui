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
    for source in [
        CwdSwitchSource::User,
        CwdSwitchSource::Tool,
        CwdSwitchSource::Move,
    ] {
        assert_eq!(CwdSwitchSource::parse(source.as_str()), Some(source));
    }
    assert_eq!(CwdSwitchSource::User.as_str(), "user");
    assert_eq!(CwdSwitchSource::Tool.as_str(), "tool");
    assert_eq!(CwdSwitchSource::Move.as_str(), "move");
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

fn run_rewind(
    db: &Database,
    workspace: &Path,
    session_id: &str,
    target_user_message_id: &str,
    operation_id: &str,
    delete_conversation: bool,
) -> crate::db::chat::RewindCommitted {
    use crate::db::chat::RewindCommit;
    let rev = db.session_revision(session_id).expect("rev");
    let kind = if delete_conversation {
        "delete_only"
    } else {
        "revert_only"
    };
    db.begin_operation(
        workspace,
        operation_id,
        session_id,
        target_user_message_id,
        rev,
        kind,
        "rewind",
    )
    .expect("begin op");
    db.commit_rewind(
        workspace,
        &RewindCommit {
            operation_id: operation_id.into(),
            session_id: session_id.into(),
            target_user_message_id: target_user_message_id.into(),
            expected_revision: rev,
            kind: kind.into(),
            delete_conversation,
            revert_files: !delete_conversation,
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .expect("commit rewind")
}

#[test]
fn commit_rewind_rolls_back_cwd_and_switches_across_turns_and_full_delete() {
    let fixture = Fixture::new("e2e-rewind");

    // 会话 1：t1 -> sw1(User, /ws -> /dir-b) -> t2 -> sw2(Tool, /dir-b -> /dir-c) -> t3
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

    // 1) delete_conversation = false：仅恢复文件不动切换记录与 cwd。
    let noop = run_rewind(
        &fixture.db,
        fixture.workspace(),
        &t1.session_id,
        &t3.user_message_id,
        "op-cwd-revert-only",
        false,
    );
    assert!(!noop.session_deleted);
    assert_eq!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &t1.session_id)
            .expect("switches after revert_only"),
        vec![sw1.clone(), sw2.clone()]
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &t1.session_id)
            .expect("cwd after revert_only"),
        Some(PathBuf::from("/dir-c"))
    );

    // 2) 部分撤销 t3（sw2 在 t3 之前）：两条切换仍保留，cwd 维持 /dir-c。
    let rw_t3 = run_rewind(
        &fixture.db,
        fixture.workspace(),
        &t1.session_id,
        &t3.user_message_id,
        "op-cwd-t3",
        true,
    );
    assert!(!rw_t3.session_deleted);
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

    // 3) 部分撤销 t2（连同在 t2 之后的 sw2）：删除 sw2，cwd 回滚到存活 sw1 的 /dir-b。
    let rw_t2 = run_rewind(
        &fixture.db,
        fixture.workspace(),
        &t1.session_id,
        &t2.user_message_id,
        "op-cwd-t2",
        true,
    );
    assert!(!rw_t2.session_deleted);
    assert_eq!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &t1.session_id)
            .expect("switches after t2"),
        vec![sw1]
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &t1.session_id)
            .expect("cwd after t2"),
        Some(PathBuf::from("/dir-b"))
    );

    // 会话 2：b1 -> b2（第 2 轮内调用工具切目录 /ws -> /dir-only），撤销 b2 后全部切换被删，
    // 会话仍存活且 cwd 必须恢复为被删首条切换的 from_cwd (/ws)。
    let b1 = fixture.start_turn(None, "base 1");
    let b2 = fixture
        .db
        .begin_turn(
            fixture.workspace(),
            Some(&b1.session_id),
            "base 2",
            &Fixture::model(),
        )
        .expect("begin b2");
    fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: b1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/dir-only".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("sw_b");
    fixture
        .db
        .finish(
            fixture.workspace(),
            &b2.assistant_message_id,
            &[],
            &TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage::default(),
        )
        .expect("finish b2");
    let rw_b2 = run_rewind(
        &fixture.db,
        fixture.workspace(),
        &b1.session_id,
        &b2.user_message_id,
        "op-cwd-b2",
        true,
    );
    assert!(!rw_b2.session_deleted);
    assert!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &b1.session_id)
            .expect("b switches empty")
            .is_empty()
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &b1.session_id)
            .expect("b cwd restored to from_cwd"),
        Some(PathBuf::from("/ws"))
    );

    // 会话 3：唯一一轮内发生目录切换，整轮撤销删空会话时 ON DELETE CASCADE 清理切换行。
    let c1 = fixture
        .db
        .begin_turn(fixture.workspace(), None, "only turn", &Fixture::model())
        .expect("begin c1");
    fixture
        .db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: c1.session_id.clone(),
                from_cwd: "/ws".into(),
                to_cwd: "/dir-gone".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("sw_c");
    fixture
        .db
        .finish(
            fixture.workspace(),
            &c1.assistant_message_id,
            &[],
            &TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage::default(),
        )
        .expect("finish c1");
    let rw_c1 = run_rewind(
        &fixture.db,
        fixture.workspace(),
        &c1.session_id,
        &c1.user_message_id,
        "op-cwd-c1",
        true,
    );
    assert!(rw_c1.session_deleted);
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &c1.session_id)
            .expect("deleted session cwd"),
        None
    );
    assert!(matches!(
        fixture.db.cwd_switches(fixture.workspace(), &c1.session_id),
        Err(DbError::SessionMissing)
    ));
    let remaining_rows: i64 = fixture
        .db
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_cwd_switch WHERE session_id = ?1",
            params![c1.session_id],
            |row| row.get(0),
        )
        .expect("count cascaded rows");
    assert_eq!(remaining_rows, 0);
}

#[test]
fn fork_chat_session_resolves_cwd_and_copies_switches_by_boundary_and_subagent_skips() {
    use crate::chat::agent::AgentRole;
    let fixture = Fixture::new("e2e-fork");

    // t1 -> sw1(User, /ws -> /dir-b) -> t2 -> sw2(Tool, /dir-b -> /dir-c) -> t3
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

    // 1) 在 t1（首个切换之前）分叉：取 sw1.from_cwd = /ws，切换记录为空。
    let before_t1 = fixture
        .db
        .fork_chat_session(
            fixture.workspace(),
            &t1.session_id,
            Some(&t1.user_message_id),
        )
        .expect("fork before t1");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &before_t1.session_id)
            .expect("before t1 cwd"),
        Some(PathBuf::from("/ws"))
    );
    assert!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &before_t1.session_id)
            .expect("before t1 switches")
            .is_empty()
    );

    // 2) 在 t2（sw1 之后、sw2 之前）分叉：取 sw1.to_cwd = /dir-b，仅复制 sw1。
    let before_t2 = fixture
        .db
        .fork_chat_session(
            fixture.workspace(),
            &t1.session_id,
            Some(&t2.user_message_id),
        )
        .expect("fork before t2");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &before_t2.session_id)
            .expect("before t2 cwd"),
        Some(PathBuf::from("/dir-b"))
    );
    let sw_t2 = fixture
        .db
        .cwd_switches(fixture.workspace(), &before_t2.session_id)
        .expect("before t2 switches");
    assert_eq!(sw_t2.len(), 1);
    assert_ne!(sw_t2[0].id, sw1.id);
    assert!(sw_t2[0].id.starts_with("csw-"));
    assert_eq!(sw_t2[0].sequence, sw1.sequence);
    assert_eq!(sw_t2[0].from_cwd, sw1.from_cwd);
    assert_eq!(sw_t2[0].to_cwd, sw1.to_cwd);
    assert_eq!(sw_t2[0].source, sw1.source);
    assert_eq!(sw_t2[0].injected_prompt, sw1.injected_prompt);

    // 3) 在 t3（sw2 之后）分叉：取 sw2.to_cwd = /dir-c，复制 sw1 与 sw2。
    let before_t3 = fixture
        .db
        .fork_chat_session(
            fixture.workspace(),
            &t1.session_id,
            Some(&t3.user_message_id),
        )
        .expect("fork before t3");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &before_t3.session_id)
            .expect("before t3 cwd"),
        Some(PathBuf::from("/dir-c"))
    );
    let sw_t3 = fixture
        .db
        .cwd_switches(fixture.workspace(), &before_t3.session_id)
        .expect("before t3 switches");
    assert_eq!(sw_t3.len(), 2);
    assert_eq!(sw_t3[0].sequence, sw1.sequence);
    assert_ne!(sw_t3[1].id, sw2.id);
    assert_eq!(sw_t3[1].sequence, sw2.sequence);
    assert_eq!(sw_t3[1].to_cwd, "/dir-c");
    assert_eq!(sw_t3[1].source, CwdSwitchSource::Tool);

    // 4) 整会话分叉（None）：沿用源会话 cwd (/dir-c) 并复制全部切换。
    let full = fixture
        .db
        .fork_chat_session(fixture.workspace(), &t1.session_id, None)
        .expect("fork full");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &full.session_id)
            .expect("full cwd"),
        Some(PathBuf::from("/dir-c"))
    );
    assert_eq!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &full.session_id)
            .expect("full switches")
            .len(),
        2
    );

    // 5) 无切换记录但已有 cwd 覆盖（如 0 消息 `/cd` 后开轮）与无 cwd 覆盖的分支。
    let preset_t1 = fixture.start_turn(None, "preset 1");
    fixture
        .db
        .set_session_cwd(
            fixture.workspace(),
            &preset_t1.session_id,
            Some(Path::new("/preset")),
        )
        .expect("set preset");
    let preset_t2 = fixture.start_turn(Some(&preset_t1.session_id), "preset 2");
    let preset_fork_partial = fixture
        .db
        .fork_chat_session(
            fixture.workspace(),
            &preset_t1.session_id,
            Some(&preset_t2.user_message_id),
        )
        .expect("preset partial");
    let preset_fork_full = fixture
        .db
        .fork_chat_session(fixture.workspace(), &preset_t1.session_id, None)
        .expect("preset full");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &preset_fork_partial.session_id)
            .expect("preset partial cwd"),
        Some(PathBuf::from("/preset"))
    );
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &preset_fork_full.session_id)
            .expect("preset full cwd"),
        Some(PathBuf::from("/preset"))
    );

    let plain = fixture.start_turn(None, "plain");
    let plain_fork = fixture
        .db
        .fork_chat_session(fixture.workspace(), &plain.session_id, None)
        .expect("plain fork");
    assert_eq!(
        fixture
            .db
            .session_cwd(fixture.workspace(), &plain_fork.session_id)
            .expect("plain cwd"),
        None
    );

    // 6) 子 agent fork_context=true 不得复制父会话的 agent_cwd_switch 行。
    let child = fixture
        .db
        .begin_subagent_turn_with_full_options(
            fixture.workspace(),
            &t1.session_id,
            None,
            Some("Child"),
            AgentRole::Explorer,
            "Forked child",
            "inspect",
            &[],
            &Fixture::model(),
            None,
            None,
            None,
            true,
            None,
            None,
            &None,
        )
        .expect("spawn child");
    assert!(
        fixture
            .db
            .cwd_switches(fixture.workspace(), &child.child_session_id)
            .expect("child cwd switches")
            .is_empty()
    );
}

#[test]
fn persistence_cwd_helpers_and_load_rewind_view_reflect_switches_and_rewind() {
    use crate::db::service::Persistence;
    let fixture = Fixture::new("persistence-cwd");
    let svc_db = Database::open(&fixture.root.join("svc.db")).expect("open svc db");
    svc_db
        .trust_workspace(fixture.workspace(), "ws")
        .expect("trust ws");
    let t1 = svc_db
        .begin_turn(fixture.workspace(), None, "turn 1", &Fixture::model())
        .expect("t1");
    svc_db
        .finish(
            fixture.workspace(),
            &t1.assistant_message_id,
            &[],
            &TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage::default(),
        )
        .expect("f1");
    let t2_turn_id = t1.session_id.clone();

    let persistence = Persistence::with_database(svc_db);
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &t2_turn_id),
        None
    );

    persistence
        .set_session_cwd(fixture.workspace(), &t2_turn_id, Some(Path::new("/dir-a")))
        .expect("set via persistence");
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &t2_turn_id),
        Some(PathBuf::from("/dir-a"))
    );

    let sw1 = persistence
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t2_turn_id.clone(),
                from_cwd: "/dir-a".into(),
                to_cwd: "/dir-b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: "to b".into(),
            },
        )
        .expect("record via persistence")
        .expect("sw1");
    let db = persistence.database().expect("db");
    let t2 = db
        .begin_turn(
            fixture.workspace(),
            Some(&t2_turn_id),
            "turn 2",
            &Fixture::model(),
        )
        .expect("t2");
    db.finish(
        fixture.workspace(),
        &t2.assistant_message_id,
        &[],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("f2");
    let sw2 = persistence
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t2_turn_id.clone(),
                from_cwd: "/dir-b".into(),
                to_cwd: "/dir-c".into(),
                source: CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record sw2")
        .expect("sw2");

    assert_eq!(
        persistence.cwd_switches(fixture.workspace(), &t2_turn_id),
        vec![sw1.clone(), sw2.clone()]
    );
    let view_before = persistence
        .load_rewind_view(fixture.workspace(), &t2_turn_id)
        .expect("load view before");
    assert_eq!(view_before.cwd, Some(PathBuf::from("/dir-c")));
    assert_eq!(view_before.cwd_switches, vec![sw1.clone(), sw2]);

    run_rewind(
        db,
        fixture.workspace(),
        &t2_turn_id,
        &t2.user_message_id,
        "op-svc-rw",
        true,
    );
    let view_after = persistence
        .load_rewind_view(fixture.workspace(), &t2_turn_id)
        .expect("load view after");
    assert_eq!(view_after.cwd, Some(PathBuf::from("/dir-b")));
    assert_eq!(view_after.cwd_switches, vec![sw1]);

    // 无持久化模式降级行为校验。
    let disabled = Persistence::without_database();
    assert_eq!(disabled.session_cwd(fixture.workspace(), &t2_turn_id), None);
    assert!(
        disabled
            .cwd_switches(fixture.workspace(), &t2_turn_id)
            .is_empty()
    );
    assert!(matches!(
        disabled.set_session_cwd(fixture.workspace(), &t2_turn_id, None),
        Err(DbError::Unavailable)
    ));
    assert!(matches!(
        disabled.record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: t2_turn_id.clone(),
                from_cwd: "/a".into(),
                to_cwd: "/b".into(),
                source: CwdSwitchSource::User,
                injected_prompt: String::new(),
            },
        ),
        Err(DbError::Unavailable)
    ));
    assert!(matches!(
        disabled.load_rewind_view(fixture.workspace(), &t2_turn_id),
        Err(DbError::Unavailable)
    ));
}

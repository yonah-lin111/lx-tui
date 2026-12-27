//! 上下文压缩持久化测试：取号、幂等、revision 核对、撤销与级联。

use std::path::PathBuf;

use super::*;
use crate::db::chat::{ModelSnapshot, TurnOutcome, Usage};

fn temp(label: &str) -> (Database, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lx-compact-db-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("workspace");
    let database = Database::open(&root.join("lx.db")).expect("db");
    (database, root)
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    }
}

fn part(position: i64, content: &str) -> crate::db::chat::ChatPart {
    crate::db::chat::ChatPart {
        position,
        kind: "text".into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

/// 造一轮完整对话，返回该轮提交结果。
fn turn(
    database: &Database,
    workspace: &std::path::Path,
    session: Option<&str>,
    text: &str,
    answer: &str,
) -> crate::db::chat::TurnCommitted {
    let committed = database
        .begin_turn(workspace, session, text, &model())
        .expect("begin");
    database
        .finish(
            workspace,
            &committed.assistant_message_id,
            &[part(0, answer)],
            &TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage::default(),
        )
        .expect("finish");
    committed
}

/// 提交参数（范围取该会话当前全部消息）。
fn commit_of(session: &str, revision: i64, start: i64, end: i64, operation: &str) -> CompactCommit {
    CompactCommit {
        session_id: session.into(),
        expected_revision: revision,
        base_checkpoint_id: None,
        start_sequence: start,
        end_sequence: end,
        summary_text: "summary".into(),
        model_label: "gpt-5".into(),
        operation_id: operation.into(),
    }
}

#[test]
fn commit_writes_checkpoint_and_bumps_revision() {
    let (database, workspace) = temp("commit");
    let first = turn(&database, &workspace, None, "question", "answer");
    let before = database
        .session_revision(&first.session_id)
        .expect("revision");
    let committed = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, before, 0, 1, "op-1"),
        )
        .expect("compact");
    assert!(committed.created);
    assert_eq!(committed.checkpoint.state, COMPACT_ACTIVE);
    // 时间线序号在消息之后。
    assert!(committed.checkpoint.sequence >= 2);
    assert_eq!(
        database
            .session_revision(&first.session_id)
            .expect("revision"),
        before + 1
    );
    let active = database
        .active_checkpoint(&workspace, &first.session_id)
        .expect("active")
        .expect("some");
    assert_eq!(active.id, committed.checkpoint.id);
    assert_eq!(active.model_label, "gpt-5");
}

#[test]
fn same_operation_is_idempotent() {
    let (database, workspace) = temp("idempotent");
    let first = turn(&database, &workspace, None, "q", "a");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let commit = commit_of(&first.session_id, revision, 0, 1, "op-same");
    let one = database.commit_compact(&workspace, &commit).expect("first");
    let two = database
        .commit_compact(&workspace, &commit)
        .expect("second");
    assert!(one.created);
    assert!(!two.created, "重复回执不得再写一次");
    assert_eq!(one.checkpoint.id, two.checkpoint.id);
    assert_eq!(
        database
            .compact_checkpoints(&workspace, &first.session_id)
            .expect("list")
            .len(),
        1
    );
    assert_eq!(
        database
            .session_revision(&first.session_id)
            .expect("revision"),
        revision + 1,
        "幂等重放不得重复推进 revision"
    );
}

#[test]
fn stale_revision_fails_with_zero_writes() {
    let (database, workspace) = temp("stale");
    let first = turn(&database, &workspace, None, "q", "a");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let result = database.commit_compact(
        &workspace,
        &commit_of(&first.session_id, revision - 1, 0, 1, "op-stale"),
    );
    assert!(matches!(result, Err(DbError::RewindTargetChanged)));
    assert!(
        database
            .compact_checkpoints(&workspace, &first.session_id)
            .expect("list")
            .is_empty(),
        "失败必须零写入"
    );
    assert_eq!(
        database
            .session_revision(&first.session_id)
            .expect("revision"),
        revision
    );
}

#[test]
fn empty_summary_and_invalid_range_are_rejected() {
    let (database, workspace) = temp("invalid");
    let first = turn(&database, &workspace, None, "q", "a");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let mut commit = commit_of(&first.session_id, revision, 0, 1, "op-empty");
    commit.summary_text = "   ".into();
    assert!(matches!(
        database.commit_compact(&workspace, &commit),
        Err(DbError::InvalidDraft)
    ));
    let mut commit = commit_of(&first.session_id, revision, 5, 1, "op-range");
    commit.operation_id = "op-range".into();
    assert!(matches!(
        database.commit_compact(&workspace, &commit),
        Err(DbError::PositionConflict)
    ));
    assert!(
        database
            .compact_checkpoints(&workspace, &first.session_id)
            .expect("list")
            .is_empty()
    );
}

#[test]
fn consecutive_compacts_track_the_base_checkpoint() {
    let (database, workspace) = temp("consecutive");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let one = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("first");
    turn(&database, &workspace, Some(&first.session_id), "q2", "a2");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let mut second = commit_of(&first.session_id, revision, 2, 3, "op-2");
    second.base_checkpoint_id = Some(one.checkpoint.id.clone());
    let two = database
        .commit_compact(&workspace, &second)
        .expect("second");
    assert_eq!(
        two.checkpoint.base_checkpoint_id.as_deref(),
        Some(one.checkpoint.id.as_str())
    );
    assert_eq!(
        database
            .active_checkpoint(&workspace, &first.session_id)
            .expect("active")
            .expect("some")
            .id,
        two.checkpoint.id,
        "最新 active 成为上下文起点"
    );
    assert_eq!(
        database
            .compact_checkpoints(&workspace, &first.session_id)
            .expect("list")
            .len(),
        2
    );
}

#[test]
fn revert_only_flips_state_and_restores_previous_active() {
    let (database, workspace) = temp("revert");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let one = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("first");
    turn(&database, &workspace, Some(&first.session_id), "q2", "a2");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let mut second = commit_of(&first.session_id, revision, 2, 3, "op-2");
    second.base_checkpoint_id = Some(one.checkpoint.id.clone());
    let two = database
        .commit_compact(&workspace, &second)
        .expect("second");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let reverted = database
        .revert_compact(
            &workspace,
            &CompactRevert {
                operation_id: "rewind-op-1".into(),
                session_id: first.session_id.clone(),
                checkpoint_id: two.checkpoint.id.clone(),
                expected_revision: revision,
            },
        )
        .expect("revert");
    assert_eq!(reverted.state, COMPACT_REVERTED);
    // 原始消息保留（只删除检查点行）。
    let messages = database
        .load_chat_session(&workspace, &first.session_id)
        .expect("load")
        .expect("session");
    assert_eq!(messages.len(), 4, "撤销 compact 不得删除任何消息");
    // active 指针回退到上一个检查点。
    let active = database
        .active_checkpoint(&workspace, &first.session_id)
        .expect("active")
        .expect("some");
    assert_eq!(active.id, one.checkpoint.id);
    // 撤销是物理删除：时间线列表不再包含已撤销的检查点。
    let remaining = database
        .compact_checkpoints(&workspace, &first.session_id)
        .expect("list");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, one.checkpoint.id);
}

#[test]
fn revert_rejects_stale_revision_and_out_of_order_targets() {
    let (database, workspace) = temp("revert-guard");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let one = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("first");
    turn(&database, &workspace, Some(&first.session_id), "q2", "a2");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let mut second = commit_of(&first.session_id, revision, 2, 3, "op-2");
    second.base_checkpoint_id = Some(one.checkpoint.id.clone());
    let two = database
        .commit_compact(&workspace, &second)
        .expect("second");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");

    // 期望 revision 过期：零写入。
    assert!(matches!(
        database.revert_compact(
            &workspace,
            &CompactRevert {
                operation_id: "rewind-stale".into(),
                session_id: first.session_id.clone(),
                checkpoint_id: two.checkpoint.id.clone(),
                expected_revision: revision - 1,
            }
        ),
        Err(DbError::RewindTargetChanged)
    ));
    // 更早的检查点：仍被更晚的 active 覆盖，拒绝。
    assert!(matches!(
        database.revert_compact(
            &workspace,
            &CompactRevert {
                operation_id: "rewind-early".into(),
                session_id: first.session_id.clone(),
                checkpoint_id: one.checkpoint.id.clone(),
                expected_revision: revision,
            }
        ),
        Err(DbError::RewindTargetChanged)
    ));
    // 两次失败都没有改变状态。
    assert_eq!(
        database
            .compact_checkpoints(&workspace, &first.session_id)
            .expect("list")
            .iter()
            .filter(|checkpoint| checkpoint.state == COMPACT_ACTIVE)
            .count(),
        2
    );
}

/// compact 撤销复用既有 operation 表（不建平行撤销记录）。
#[test]
fn revert_records_a_shared_operation_row() {
    let (database, workspace) = temp("revert-operation");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let one = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("first");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    database
        .revert_compact(
            &workspace,
            &CompactRevert {
                operation_id: "rewind-compact".into(),
                session_id: first.session_id.clone(),
                checkpoint_id: one.checkpoint.id.clone(),
                expected_revision: revision,
            },
        )
        .expect("revert");
    let operation = database
        .operation("rewind-compact")
        .expect("operation lookup")
        .expect("recorded");
    assert_eq!(operation.phase, crate::db::chat::rewind::OP_COMMITTED);
    assert_eq!(operation.target_user_message_id, one.checkpoint.id);
    // 已完成的 compact 撤销不算“未完成操作”，不阻塞后续轮次。
    assert!(
        database
            .unfinished_operation(&first.session_id)
            .expect("unfinished")
            .is_none()
    );
}

#[test]
fn revert_is_idempotent_for_the_same_checkpoint() {
    let (database, workspace) = temp("revert-idem");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let one = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("first");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let revert = CompactRevert {
        operation_id: "rewind-op".into(),
        session_id: first.session_id.clone(),
        checkpoint_id: one.checkpoint.id.clone(),
        expected_revision: revision,
    };
    let once = database.revert_compact(&workspace, &revert).expect("first");
    let twice = database
        .revert_compact(&workspace, &revert)
        .expect("second");
    assert_eq!(once.id, twice.id);
    assert_eq!(twice.state, COMPACT_REVERTED);
}

/// 已撤销的检查点只对“同一次操作”幂等；另一个 operation 重放必须报目标已变。
#[test]
fn revert_idempotency_requires_the_same_operation() {
    let (database, workspace) = temp("revert-idem-op");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let one = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("first");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let mut revert = CompactRevert {
        operation_id: "rewind-op-a".into(),
        session_id: first.session_id.clone(),
        checkpoint_id: one.checkpoint.id.clone(),
        expected_revision: revision,
    };
    database.revert_compact(&workspace, &revert).expect("first");
    revert.operation_id = "rewind-op-b".into();
    assert!(matches!(
        database.revert_compact(&workspace, &revert),
        Err(crate::db::DbError::RewindTargetChanged)
    ));
}

#[test]
fn deleting_the_session_removes_checkpoints() {
    let (database, workspace) = temp("cascade");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("compact");
    database
        .delete_chat_session(&workspace, &first.session_id)
        .expect("delete");
    assert!(
        database
            .compact_checkpoints(&workspace, &first.session_id)
            .expect("list")
            .is_empty(),
        "会话删除必须级联清理检查点"
    );
}

#[test]
fn cross_workspace_access_is_rejected() {
    let (database, workspace) = temp("cross");
    let other = workspace.join("other");
    std::fs::create_dir_all(&other).expect("other");
    database.trust_workspace(&other, "other").expect("trust");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    assert!(matches!(
        database.commit_compact(
            &other,
            &commit_of(&first.session_id, revision, 0, 1, "op-cross")
        ),
        Err(DbError::SessionMissing)
    ));
    assert!(
        database
            .active_checkpoint(&other, &first.session_id)
            .expect("active")
            .is_none()
    );
}

/// 检查点之后又出现了用户轮：即使 revision 是最新的，也不能把上下文指针
/// 回退到该轮之前（与轮次撤销的「必须是最新事件」同语义）。
#[test]
fn revert_rejects_when_a_later_user_turn_exists() {
    let (database, workspace) = temp("revert-later-turn");
    let first = turn(&database, &workspace, None, "q1", "a1");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let checkpoint = database
        .commit_compact(
            &workspace,
            &commit_of(&first.session_id, revision, 0, 1, "op-1"),
        )
        .expect("compact");
    turn(&database, &workspace, Some(&first.session_id), "q2", "a2");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    assert!(matches!(
        database.revert_compact(
            &workspace,
            &CompactRevert {
                operation_id: "rewind-op".into(),
                session_id: first.session_id.clone(),
                checkpoint_id: checkpoint.checkpoint.id.clone(),
                expected_revision: revision,
            },
        ),
        Err(DbError::RewindTargetChanged)
    ));
}

/// 报告提交必须拒绝“总结开始后又落了新消息”的旧正文：BTW/其它写入不推进
/// revision 时，靠 `end_sequence` 之后的序号检查兜底。
#[test]
fn report_commit_rejects_messages_after_the_summarized_range() {
    let (database, workspace) = temp("report-stale");
    let first = turn(&database, &workspace, None, "q", "a");
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let mut commit = commit_of(&first.session_id, revision, 0, 1, "report-stale");
    commit.summary_text = "[Subagent report] Curie\nold body".into();
    // 模拟报告进行期间的新消息：序号前进，但 revision 不变（BTW 写入路径）。
    database
        .conn
        .execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, status, kind, created_at_ms)
               VALUES ('msg-newer', ?1, 2, 1, 'user', 'complete', 'chat', 0)"#,
            rusqlite::params![first.session_id],
        )
        .expect("insert newer message");
    assert!(matches!(
        database.commit_report(&workspace, &commit),
        Err(DbError::RewindTargetChanged)
    ));
}

#[test]
fn persist_auto_compact_boundary_never_marks_active_streaming_assistant_as_compacted() {
    let (database, workspace) = temp("streaming-boundary");
    // 轮次 1（sequence 0, 1）已完结。
    let t1 = turn(&database, &workspace, None, "q1", "a1");
    // 轮次 2（sequence 2, 3）仍在 streaming，且已结算一条工具调用。
    let t2 = database
        .begin_turn(&workspace, Some(&t1.session_id), "q2 long turn", &model())
        .expect("begin t2");
    let ticket = database
        .begin_tool_call(
            &workspace,
            &t1.session_id,
            &t2.assistant_message_id,
            "c-1",
            "read",
            r#"{"path":"src/lib.rs"}"#,
        )
        .expect("begin tool");
    database
        .mark_tool_running(&workspace, &ticket)
        .expect("running");
    database
        .finish_tool_call(
            &workspace,
            &ticket,
            &crate::db::chat::ToolCallResult {
                status: crate::db::chat::ToolTerminalStatus::Completed,
                result_json: Some("{}".into()),
                error_text: None,
                model_output: Some("ok".into()),
            },
        )
        .expect("finish tool");

    let persisted = database
        .persist_auto_compact_boundary(&workspace, &t1.session_id, "summary up to t2", "M")
        .expect("persist auto compact");

    // 活跃流式轮内自动压缩：绝不把含活跃轮内容的摘要写入旧轮的正式检查点！
    assert!(
        persisted.formal_checkpoint.is_none(),
        "活跃流式段自动压缩不得污染旧完成轮的 formal checkpoint"
    );

    // 活跃流式段必须落在独立临时游标 `agent_turn_compact_cursor`。
    let cur = persisted
        .cursor
        .expect("transient cursor for active turn 2");
    assert_eq!(cur.assistant_message_id, t2.assistant_message_id);
    assert_eq!(cur.covered_position, ticket.position);
    let loaded_cur = database
        .load_turn_compact_cursor(&t1.session_id, &t2.assistant_message_id)
        .expect("load cursor")
        .expect("cursor exists");
    assert_eq!(loaded_cur.summary_text, "summary up to t2");

    // 清理临时游标后，仍不存在被污染的正式检查点。
    assert_eq!(
        database
            .delete_turn_compact_cursors(&t1.session_id)
            .expect("delete cursors"),
        1
    );
    assert!(
        database
            .active_checkpoint(&workspace, &t1.session_id)
            .expect("active")
            .is_none()
    );

    // 轮次 2 完结后，再做完成轮边界压缩才允许推进正式检查点（无临时游标）。
    database
        .finish(
            &workspace,
            &t2.assistant_message_id,
            &[part(1, "done t2")],
            &TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage::default(),
        )
        .expect("finish t2");
    let completed = database
        .persist_auto_compact_boundary(&workspace, &t1.session_id, "summary completed t1+t2", "M")
        .expect("persist completed boundary");
    let cp = completed
        .formal_checkpoint
        .expect("formal checkpoint for completed turns");
    assert_eq!(cp.end_sequence, 3);
    assert!(completed.cursor.is_none());
}

#[test]
fn single_long_streaming_turn_auto_compact_writes_only_transient_cursor() {
    let (database, workspace) = temp("single-streaming");
    let t1 = database
        .begin_turn(&workspace, None, "single huge turn", &model())
        .expect("begin t1");
    let persisted = database
        .persist_auto_compact_boundary(&workspace, &t1.session_id, "in-turn summary", "M")
        .expect("persist");
    assert!(
        persisted.formal_checkpoint.is_none(),
        "单段未完结流式轮次不得推进 agent_compact_checkpoint"
    );
    assert!(
        database
            .active_checkpoint(&workspace, &t1.session_id)
            .expect("active")
            .is_none()
    );
    let cur = persisted.cursor.expect("transient cursor");
    assert_eq!(cur.assistant_message_id, t1.assistant_message_id);
}

#[test]
fn completed_prefix_auto_compact_atomic_commit_idempotency_concurrency_and_cursor_chaining() {
    let (database, workspace) = temp("completed-prefix-a2");
    let t1 = turn(&database, &workspace, None, "q1", "a1");
    let session = t1.session_id.clone();
    let t2 = database
        .begin_turn(&workspace, Some(&session), "q2 active", &model())
        .expect("begin t2");
    let rev_after_begin = database.session_revision(&session).expect("rev");

    // 1. 工具切目录不递增 revision：随后正式前缀提交必须成功，不得被误拒。
    let _ = database
        .record_cwd_switch(
            &workspace,
            &crate::db::cwd_switch::CwdSwitchCommit {
                session_id: session.clone(),
                from_cwd: workspace.to_string_lossy().into_owned(),
                to_cwd: workspace.join("sub").to_string_lossy().into_owned(),
                source: crate::db::cwd_switch::CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record cwd switch");
    assert_eq!(
        database.session_revision(&session).expect("rev after cwd"),
        rev_after_begin
    );

    // 预先挂一条旧临时游标，验证正式提交在同一事务内清掉它。
    let _ = database
        .persist_auto_compact_boundary(&workspace, &session, "stale cursor", "M")
        .expect("seed cursor");
    assert!(
        database
            .load_turn_compact_cursor(&session, &t2.assistant_message_id)
            .expect("load")
            .is_some()
    );

    let commit = CompletedPrefixCompactCommit {
        session_id: session.clone(),
        active_assistant_id: t2.assistant_message_id.clone(),
        end_assistant_id: t1.assistant_message_id.clone(),
        base_checkpoint_id: None,
        expected_revision: rev_after_begin,
        start_sequence: 0,
        end_sequence: 1,
        summary_text: "formal prefix summary".into(),
        model_label: "gemini-4-neon".into(),
        operation_id: "autocompact-op-1".into(),
    };
    let committed = database
        .commit_completed_prefix_auto_compact(&workspace, &commit)
        .expect("commit completed prefix");
    assert!(committed.created);
    assert!(committed.checkpoint.is_auto());
    assert_eq!(committed.checkpoint.end_sequence, 1);
    let rev_after_commit = database.session_revision(&session).expect("rev bumped");
    assert_eq!(rev_after_commit, rev_after_begin + 1);
    assert!(
        database
            .load_turn_compact_cursor(&session, &t2.assistant_message_id)
            .expect("cursor cleared")
            .is_none(),
        "正式前缀提交必须清掉旧临时游标"
    );

    // 2. 同 operation_id 完全一致重放：幂等返回 created=false，不二次增版。
    let replayed = database
        .commit_completed_prefix_auto_compact(&workspace, &commit)
        .expect("idempotent replay");
    assert!(!replayed.created);
    assert_eq!(replayed.checkpoint.id, committed.checkpoint.id);
    assert_eq!(
        database.session_revision(&session).expect("rev unchanged"),
        rev_after_commit
    );

    // 3. 同 operation_id 但摘要/范围/会话不同：必须拒绝（PositionConflict）。
    let mut tampered = commit.clone();
    tampered.summary_text = "tampered summary".into();
    assert!(matches!(
        database.commit_completed_prefix_auto_compact(&workspace, &tampered),
        Err(DbError::PositionConflict)
    ));
    let other_session = turn(&database, &workspace, None, "other q", "other a");
    let other_active = database
        .begin_turn(
            &workspace,
            Some(&other_session.session_id),
            "other active",
            &model(),
        )
        .expect("begin other");
    let mut cross_session = commit.clone();
    cross_session.session_id = other_session.session_id.clone();
    cross_session.active_assistant_id = other_active.assistant_message_id.clone();
    cross_session.end_assistant_id = other_session.assistant_message_id.clone();
    cross_session.expected_revision = database
        .session_revision(&other_session.session_id)
        .expect("other rev");
    assert!(matches!(
        database.commit_completed_prefix_auto_compact(&workspace, &cross_session),
        Err(DbError::PositionConflict)
    ));

    // 4. ACK 中断后可按 operation_id 查证已提交的正式检查点。
    let verified = database
        .find_active_compact_by_operation(&workspace, &session, "autocompact-op-1")
        .expect("find op")
        .expect("found");
    assert_eq!(verified.id, committed.checkpoint.id);

    // 5. 正式提交后同轮继续增长进入 InTurn：新临时游标 base_checkpoint_id 绑定刚提交的正式 ID，
    //    finish 只删临时游标，绝不删正式检查点（A-11）。
    let in_turn = database
        .persist_auto_compact_boundary(&workspace, &session, "later in-turn", "M")
        .expect("later in-turn");
    assert!(in_turn.formal_checkpoint.is_none());
    let cur = in_turn.cursor.expect("cursor");
    assert_eq!(
        cur.base_checkpoint_id.as_deref(),
        Some(committed.checkpoint.id.as_str())
    );
    database
        .finish(
            &workspace,
            &t2.assistant_message_id,
            &[part(0, "done t2")],
            &TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage::default(),
        )
        .expect("finish t2");
    assert!(
        database
            .load_turn_compact_cursor(&session, &t2.assistant_message_id)
            .expect("cursor cleaned on finish")
            .is_none()
    );
    let active_after_finish = database
        .active_checkpoint(&workspace, &session)
        .expect("active after finish")
        .expect("formal checkpoint survives finish");
    assert_eq!(active_after_finish.id, committed.checkpoint.id);

    // 6. 并发 revision 变更（如 steer / rewind / 新轮）导致旧计划失效（RewindTargetChanged）。
    let t3 = database
        .begin_turn(&workspace, Some(&session), "q3 active", &model())
        .expect("begin t3");
    let stale_rev = database.session_revision(&session).expect("rev t3") - 1;
    let stale_commit = CompletedPrefixCompactCommit {
        session_id: session.clone(),
        active_assistant_id: t3.assistant_message_id.clone(),
        end_assistant_id: t2.assistant_message_id.clone(),
        base_checkpoint_id: Some(committed.checkpoint.id.clone()),
        expected_revision: stale_rev,
        start_sequence: 2,
        end_sequence: 3,
        summary_text: "stale summary".into(),
        model_label: "gemini-4-neon".into(),
        operation_id: "autocompact-op-stale".into(),
    };
    assert!(matches!(
        database.commit_completed_prefix_auto_compact(&workspace, &stale_commit),
        Err(DbError::RewindTargetChanged)
    ));
}

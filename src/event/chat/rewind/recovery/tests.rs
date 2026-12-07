//! 启动恢复：prepared mutation 结算与未完成操作回滚。

use std::path::{Path, PathBuf};

use super::*;
use crate::db::chat::rewind::{
    ImageWrite, OP_FAILED, OP_RECOVERY_REQUIRED, OP_RESTORING, ObservedWrite, PathMutationWrite,
};
use crate::db::chat::{TurnOutcome, Usage};

fn fixture(label: &str) -> (Database, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lx-rewind-recovery-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("workspace");
    let database = Database::open(&root.join("lx.db")).expect("db");
    (database, root)
}

fn model() -> crate::db::chat::ModelSnapshot {
    crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    }
}

fn image(bytes: &[u8]) -> ImageWrite {
    ImageWrite {
        kind: "regular".into(),
        bytes: Some(bytes.to_vec()),
        mode: Some(0o644),
        link_target: None,
        git_oid: None,
        worktree_root: None,
        git_dir: None,
        head_ref: None,
        head_oid: None,
    }
}

/// 读后版本 token：与执行层同一口径（`before` 镜像重算）。
fn token(before: &[u8]) -> String {
    crate::platform::version_token_from_parts("regular", Some(before), Some(0o644), None)
        .expect("token")
}

fn change(path: &Path, before: &[u8], after: &[u8]) -> PathMutationWrite {
    PathMutationWrite {
        operation: "update".into(),
        path: path.to_string_lossy().into_owned(),
        target_path: path.to_string_lossy().into_owned(),
        anchor_path: None,
        anchor_canonical: None,
        before: image(before),
        planned_after: image(after),
        expected_version: Some(token(before)),
    }
}

fn scope_state(database: &Database, user_message_id: &str) -> String {
    database
        .turn_scope(user_message_id)
        .expect("scope")
        .expect("present")
        .state
}

/// prepared 且当前等于 before：结算为“未生效”，随后 scope 可以封口。
#[test]
fn settles_prepared_mutation_that_never_applied() {
    let (database, workspace) = fixture("before");
    let file = workspace.join("a.txt");
    std::fs::write(&file, b"old").expect("seed");
    let turn = database
        .begin_turn(&workspace, None, "edit", &model())
        .expect("turn");
    database
        .prepare_mutations(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "call",
            &[change(&file, b"old", b"new")],
        )
        .expect("prepare");
    // 进程在这里被杀：没有 finish、没有 Commit ACK。
    recover_session_for_tests(&database, &turn.session_id).expect("recover");
    assert!(
        database
            .pending_mutations(&turn.session_id)
            .expect("pending")
            .is_empty(),
        "prepared 必须被结算"
    );
    assert_eq!(scope_state(&database, &turn.user_message_id), "complete");
}

/// prepared 且当前等于 planned：说明已写但缺 ACK，按 planned 重建实际结果。
#[test]
fn settles_prepared_mutation_that_already_applied() {
    let (database, workspace) = fixture("planned");
    let file = workspace.join("a.txt");
    std::fs::write(&file, b"new").expect("written");
    let turn = database
        .begin_turn(&workspace, None, "edit", &model())
        .expect("turn");
    database
        .prepare_mutations(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "call",
            &[change(&file, b"old", b"new")],
        )
        .expect("prepare");
    recover_session_for_tests(&database, &turn.session_id).expect("recover");
    assert!(
        database
            .pending_mutations(&turn.session_id)
            .expect("pending")
            .is_empty()
    );
    assert_eq!(scope_state(&database, &turn.user_message_id), "complete");
}

/// 第三种状态：证据不足，保持 prepared，scope 仍是 capturing（该轮不可恢复）。
#[test]
fn leaves_unknown_mutation_unsettled() {
    let (database, workspace) = fixture("unknown");
    let file = workspace.join("a.txt");
    std::fs::write(&file, b"someone else").expect("written");
    let turn = database
        .begin_turn(&workspace, None, "edit", &model())
        .expect("turn");
    database
        .prepare_mutations(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "call",
            &[change(&file, b"old", b"new")],
        )
        .expect("prepare");
    recover_session_for_tests(&database, &turn.session_id).expect("recover");
    assert_eq!(
        database
            .pending_mutations(&turn.session_id)
            .expect("pending")
            .len(),
        1,
        "不能猜实际结果"
    );
    assert_eq!(scope_state(&database, &turn.user_message_id), "capturing");
}

/// 已完成的一轮 + 崩溃在 restoring：文件恢复回操作前状态，operation 结算为 failed。
#[test]
fn rolls_back_interrupted_restore() {
    let (database, workspace) = fixture("rollback");
    let file = workspace.join("a.txt");
    std::fs::write(&file, b"new").expect("agent write");
    let turn = database
        .begin_turn(&workspace, None, "edit", &model())
        .expect("turn");
    let ticket = database
        .prepare_mutations(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "call",
            &[change(&file, b"old", b"new")],
        )
        .expect("prepare");
    database
        .commit_mutations(
            &workspace,
            &turn.session_id,
            &ticket,
            &[ObservedWrite {
                actual_after: image(b"new"),
                success: true,
            }],
        )
        .expect("commit");
    database
        .finish(
            &workspace,
            &turn.assistant_message_id,
            &[],
            &TurnOutcome::Interrupted,
            Usage::default(),
        )
        .expect("finish");

    // 模拟恢复到一半被杀：磁盘已是 before，operation 停在 restoring。
    std::fs::write(&file, b"old").expect("restored");
    database
        .begin_operation(
            &workspace,
            "op-crash",
            &turn.session_id,
            &turn.user_message_id,
            turn.revision,
            "revert_only",
            "",
        )
        .expect("operation");
    database
        .set_operation_phase("op-crash", OP_RESTORING, None)
        .expect("phase");

    recover_session_for_tests(&database, &turn.session_id).expect("recover");
    assert_eq!(
        std::fs::read(&file).expect("read"),
        b"new",
        "回到操作前状态"
    );
    assert_eq!(
        database
            .operation("op-crash")
            .expect("operation")
            .expect("present")
            .phase,
        OP_FAILED
    );
}

/// 恢复途中文件被第三方改成第三种状态：转 recovery_required，不动磁盘。
#[test]
fn third_state_blocks_interrupted_restore() {
    let (database, workspace) = fixture("third-state");
    let file = workspace.join("a.txt");
    std::fs::write(&file, b"new").expect("agent write");
    let turn = database
        .begin_turn(&workspace, None, "edit", &model())
        .expect("turn");
    let ticket = database
        .prepare_mutations(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "call",
            &[change(&file, b"old", b"new")],
        )
        .expect("prepare");
    database
        .commit_mutations(
            &workspace,
            &turn.session_id,
            &ticket,
            &[ObservedWrite {
                actual_after: image(b"new"),
                success: true,
            }],
        )
        .expect("commit");
    database
        .finish(
            &workspace,
            &turn.assistant_message_id,
            &[],
            &TurnOutcome::Interrupted,
            Usage::default(),
        )
        .expect("finish");
    std::fs::write(&file, b"third").expect("external write");
    database
        .begin_operation(
            &workspace,
            "op-third",
            &turn.session_id,
            &turn.user_message_id,
            turn.revision,
            "revert_only",
            "",
        )
        .expect("operation");
    database
        .set_operation_phase("op-third", OP_RESTORING, None)
        .expect("phase");

    recover_session_for_tests(&database, &turn.session_id).expect("recover");
    assert_eq!(std::fs::read(&file).expect("read"), b"third");
    assert_eq!(
        database
            .operation("op-third")
            .expect("operation")
            .expect("present")
            .phase,
        OP_RECOVERY_REQUIRED
    );
}

struct TestEnvGuard(PathBuf);

impl TestEnvGuard {
    fn new(root: PathBuf) -> Self {
        crate::platform::set_test_env(Some(root.clone()), None);
        Self(root)
    }
}

impl Drop for TestEnvGuard {
    fn drop(&mut self) {
        crate::platform::set_test_env(None, None);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn finish_subagent_with_report(
    database: &Database,
    workspace: &Path,
    committed: &crate::db::chat::SubagentCommitted,
    body: &str,
) {
    let payload = crate::db::chat::ReportPayload {
        title: "subagent title".into(),
        body: body.into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(120),
    };
    database
        .finish_subagent_turn(
            workspace,
            &committed.agent_id,
            &committed.child_assistant_id,
            &[crate::db::chat::ChatPart {
                position: 0,
                kind: "text".into(),
                content: "done".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
            Some(&payload),
        )
        .expect("finish subagent");
}

#[test]
fn recover_startup_skips_locked_running_subagent_and_recovers_orphan() {
    let (database, root) = fixture("subagent-lock-guard");
    let _env = TestEnvGuard::new(root.clone());
    let workspace = root.join("ws");
    std::fs::create_dir_all(&workspace).expect("ws");
    database.trust_workspace(&workspace, "ws").expect("trust");

    let live_parent = database
        .begin_turn(&workspace, None, "live parent", &model())
        .expect("live parent")
        .session_id;
    let orphan_parent = database
        .begin_turn(&workspace, None, "orphan parent", &model())
        .expect("orphan parent")
        .session_id;

    let live_child = database
        .begin_subagent_turn(
            &workspace,
            &live_parent,
            crate::chat::agent::AgentRole::Explorer,
            "live child",
            "live task",
            &model(),
            None,
        )
        .expect("live child");
    let orphan_child = database
        .begin_subagent_turn(
            &workspace,
            &orphan_parent,
            crate::chat::agent::AgentRole::Explorer,
            "orphan child",
            "orphan task",
            &model(),
            None,
        )
        .expect("orphan child");

    let orphan_queued = database
        .enqueue_input(
            &workspace,
            &orphan_parent,
            &orphan_child.agent_id,
            "orphan-queued",
            None,
            None,
            &[crate::db::chat::PersistedInputItem::Text {
                text: "queued follow-up".into(),
            }],
            false,
            true,
        )
        .expect("enqueue orphan");

    // 模拟另一个存活 lx 进程正持有 live_child 的跨进程会话锁。
    let _live_guard = crate::platform::try_lock_session(&live_child.child_session_id)
        .expect("lock")
        .expect("free");

    recover_startup(&database);

    // 存活进程持锁的子代理、子消息、running 输入必须纹丝不动。
    let live_rec = database
        .list_subagents(&workspace, &live_parent)
        .expect("list live")
        .into_iter()
        .find(|r| r.agent_id == live_child.agent_id)
        .expect("live record");
    assert_eq!(live_rec.status, "running");
    let live_msgs = database
        .load_chat_session(&workspace, &live_child.child_session_id)
        .expect("load live")
        .expect("live msgs");
    assert_eq!(live_msgs[1].status, "streaming");
    let live_input_status: String = database
        .connection()
        .query_row(
            "SELECT status FROM agent_subagent_input WHERE agent_id = ?1 AND position = 0",
            rusqlite::params![live_child.agent_id],
            |row| row.get(0),
        )
        .expect("live input");
    assert_eq!(live_input_status, "running");

    // 无锁孤儿被正常收敛为 cancelled / interrupted，且 queued 输入保留。
    let orphan_rec = database
        .list_subagents(&workspace, &orphan_parent)
        .expect("list orphan")
        .into_iter()
        .find(|r| r.agent_id == orphan_child.agent_id)
        .expect("orphan record");
    assert_eq!(orphan_rec.status, "cancelled");
    let orphan_msgs = database
        .load_chat_session(&workspace, &orphan_child.child_session_id)
        .expect("load orphan")
        .expect("orphan msgs");
    assert_eq!(orphan_msgs[1].status, "interrupted");
    let orphan_running_status: String = database
        .connection()
        .query_row(
            "SELECT status FROM agent_subagent_input WHERE agent_id = ?1 AND position = 0",
            rusqlite::params![orphan_child.agent_id],
            |row| row.get(0),
        )
        .expect("orphan running input");
    assert_eq!(orphan_running_status, "interrupted");
    let orphan_queued_status: String = database
        .connection()
        .query_row(
            "SELECT status FROM agent_subagent_input WHERE external_id = ?1",
            rusqlite::params![orphan_queued.submission_id],
            |row| row.get(0),
        )
        .expect("orphan queued input");
    assert_eq!(orphan_queued_status, "queued");
}

#[test]
fn recover_startup_dismisses_stale_reports_only_for_unlocked_parents_without_live_children() {
    let (database, root) = fixture("subagent-report-lock-guard");
    let _env = TestEnvGuard::new(root.clone());
    let workspace = root.join("ws");
    std::fs::create_dir_all(&workspace).expect("ws");
    database.trust_workspace(&workspace, "ws").expect("trust");

    let orphan_parent = database
        .begin_turn(&workspace, None, "orphan parent", &model())
        .expect("orphan parent")
        .session_id;
    let locked_parent = database
        .begin_turn(&workspace, None, "locked parent", &model())
        .expect("locked parent")
        .session_id;
    let parent_with_live_child = database
        .begin_turn(&workspace, None, "parent with live child", &model())
        .expect("parent with live child")
        .session_id;

    let orphan_done = database
        .begin_subagent_turn(
            &workspace,
            &orphan_parent,
            crate::chat::agent::AgentRole::Explorer,
            "orphan done",
            "task",
            &model(),
            None,
        )
        .expect("orphan done");
    finish_subagent_with_report(&database, &workspace, &orphan_done, "orphan stale body");

    let locked_parent_done = database
        .begin_subagent_turn(
            &workspace,
            &locked_parent,
            crate::chat::agent::AgentRole::Explorer,
            "locked parent done",
            "task",
            &model(),
            None,
        )
        .expect("locked parent done");
    finish_subagent_with_report(
        &database,
        &workspace,
        &locked_parent_done,
        "locked parent body",
    );

    let sibling_done = database
        .begin_subagent_turn(
            &workspace,
            &parent_with_live_child,
            crate::chat::agent::AgentRole::Explorer,
            "sibling done",
            "task",
            &model(),
            None,
        )
        .expect("sibling done");
    finish_subagent_with_report(&database, &workspace, &sibling_done, "sibling pending body");
    let live_sibling = database
        .begin_subagent_turn(
            &workspace,
            &parent_with_live_child,
            crate::chat::agent::AgentRole::Explorer,
            "live sibling",
            "task",
            &model(),
            None,
        )
        .expect("live sibling");

    let _parent_guard = crate::platform::try_lock_session(&locked_parent)
        .expect("lock parent")
        .expect("free");
    let _child_guard = crate::platform::try_lock_session(&live_sibling.child_session_id)
        .expect("lock child")
        .expect("free");

    recover_startup(&database);

    // 1. 孤儿父会话：未投递报告被静默完结，但 report_json 原文保留供 UI 查阅。
    assert!(
        database
            .pending_reports(&workspace, &orphan_parent)
            .expect("orphan pending")
            .is_empty()
    );
    let orphan_rec = &database
        .list_subagents(&workspace, &orphan_parent)
        .expect("list orphan")[0];
    assert!(orphan_rec.report_delivered);
    assert!(
        orphan_rec
            .report_json
            .as_deref()
            .is_some_and(|json| json.contains("orphan stale body"))
    );

    // 2. 持锁父会话：待投递报告保持不动。
    assert_eq!(
        database
            .pending_reports(&workspace, &locked_parent)
            .expect("locked parent pending")
            .len(),
        1
    );

    // 3. 虽父会话未持锁、但仍有持锁子代理的父会话：待投递报告不得被误清理。
    assert_eq!(
        database
            .pending_reports(&workspace, &parent_with_live_child)
            .expect("parent with live child pending")
            .len(),
        1
    );
}

#[test]
fn recover_startup_preserves_pending_report_of_idle_completed_parent() {
    let (database, root) = fixture("idle-completed-parent-report");
    let _env = TestEnvGuard::new(root.clone());
    let workspace = root.join("ws");
    std::fs::create_dir_all(&workspace).expect("ws");
    database.trust_workspace(&workspace, "ws").expect("trust");

    let idle_turn = database
        .begin_turn(&workspace, None, "idle completed parent", &model())
        .expect("idle parent");
    // 父会话已自然完成（模拟存活空闲 TUI 窗口，不持有流式 session 锁）。
    database
        .finish(
            &workspace,
            &idle_turn.assistant_message_id,
            &[],
            &TurnOutcome::Complete { stop_reason: None },
            Usage::default(),
        )
        .expect("finish parent");

    let child = database
        .begin_subagent_turn(
            &workspace,
            &idle_turn.session_id,
            crate::chat::agent::AgentRole::Explorer,
            "fresh child",
            "task",
            &model(),
            None,
        )
        .expect("child");
    finish_subagent_with_report(&database, &workspace, &child, "live idle report");

    recover_startup(&database);

    // 无孤儿流也无孤儿子代理的空闲父会话：另一新启动实例绝不能核销其待投递报告。
    assert_eq!(
        database
            .pending_reports(&workspace, &idle_turn.session_id)
            .expect("idle pending")
            .len(),
        1
    );
}

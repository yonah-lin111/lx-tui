//! 单元测试；仅测试构建编译。
use super::*;
use crate::db::{Database, SCHEMA_VERSION};

fn temp_path(label: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("lx-tui-shell-{label}-{nanos:x}"))
}

fn setup(label: &str) -> (Database, std::path::PathBuf) {
    let database = Database::open(&temp_path(label)).expect("open");
    let workspace = std::env::temp_dir().join(format!("lx-tui-shell-ws-{label}"));
    database.trust_workspace(&workspace, "ws").expect("trust");
    (database, workspace)
}

fn record(state: &str, revision: u64) -> UserShellRecord {
    UserShellRecord {
        state: state.into(),
        revision,
        ..UserShellRecord::starting("pwd", "/tmp", "/bin/zsh")
    }
}

#[test]
fn shell_only_session_has_no_model_and_loads_typed_record() {
    let (database, workspace) = setup("only");
    let committed = database
        .begin_user_shell(
            &workspace,
            None,
            &UserShellRecord::starting("pwd", "/tmp", "/bin/zsh"),
        )
        .expect("begin");
    let messages = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("session");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].kind, "user_shell");
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].status, "streaming");
    assert_eq!(messages[0].parts.len(), 1);
    assert_eq!(messages[0].parts[0].content, "pwd");
    assert_eq!(
        messages[0]
            .user_shell
            .as_ref()
            .map(|record| record.state.as_str()),
        Some("starting")
    );
    assert_eq!(
        database
            .chat_session_model(&workspace, &committed.session_id)
            .expect("model"),
        None,
        "纯命令会话没有模型"
    );
}

#[test]
fn later_chat_turn_binds_model_to_shell_only_session() {
    let (database, workspace) = setup("later-chat");
    let shell = database
        .begin_user_shell(
            &workspace,
            None,
            &UserShellRecord::starting("ls", "/tmp", "/bin/zsh"),
        )
        .expect("shell");
    let model = ModelSnapshot {
        provider: "example".into(),
        model: "m".into(),
        variant: None,
    };
    let turn = database
        .begin_turn(&workspace, Some(&shell.session_id), "解释一下", &model)
        .expect("chat turn");
    assert_eq!(turn.turn_index, 1, "命令独占一个 turn_index");
    assert_eq!(
        database
            .chat_session_model(&workspace, &shell.session_id)
            .expect("model"),
        Some(model)
    );
}

#[test]
fn snapshots_are_monotonic_and_terminal_is_sticky() {
    let (database, workspace) = setup("monotonic");
    let committed = database
        .begin_user_shell(
            &workspace,
            None,
            &UserShellRecord::starting("pwd", "/tmp", "/bin/zsh"),
        )
        .expect("begin");
    assert!(
        database
            .update_user_shell(&workspace, &committed.message_id, &record("running", 1))
            .expect("running")
    );
    assert!(
        !database
            .update_user_shell(&workspace, &committed.message_id, &record("running", 0))
            .expect("older"),
        "较旧 revision 被拒绝"
    );
    let terminal = UserShellRecord {
        exit_code: Some(0),
        duration_ms: Some(42),
        output: "hello\n".into(),
        ..record("exited", 2)
    };
    assert!(
        database
            .update_user_shell(&workspace, &committed.message_id, &terminal)
            .expect("terminal")
    );
    assert!(
        !database
            .update_user_shell(&workspace, &committed.message_id, &record("running", 3))
            .expect("late running"),
        "终态不能被迟到的 Running 覆盖"
    );
    let messages = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("session");
    assert_eq!(messages[0].status, "complete", "非零退出也算命令完成");
    let loaded = messages[0].user_shell.as_ref().expect("record");
    assert_eq!(loaded.state, "exited");
    assert_eq!(loaded.exit_code, Some(0));
    assert_eq!(loaded.duration_ms, Some(42));
    assert_eq!(loaded.output, "hello\n");
}

#[test]
fn delete_user_shell_message_removes_completed_row_and_rejects_streaming() {
    let (database, workspace) = setup("delete-shell");
    let committed = database
        .begin_user_shell(
            &workspace,
            None,
            &UserShellRecord::starting("echo hi", "/tmp", "/bin/zsh"),
        )
        .expect("begin");
    let read_rev = |db: &Database, sid: &str| -> i64 {
        db.conn
            .query_row(
                "SELECT revision FROM agent_session WHERE external_id = ?1",
                params![sid],
                |row| row.get(0),
            )
            .expect("revision")
    };
    let rev = read_rev(&database, &committed.session_id);
    // 运行中（status = 'streaming'）不允许删除。
    assert!(
        database
            .delete_user_shell_message(
                &workspace,
                &committed.session_id,
                &committed.message_id,
                rev,
                "op-1",
            )
            .is_err()
    );

    // 结束后可删除，且推进 session revision。
    database
        .update_user_shell(&workspace, &committed.message_id, &record("exited", 2))
        .expect("finish");
    let rev_after = read_rev(&database, &committed.session_id);
    database
        .delete_user_shell_message(
            &workspace,
            &committed.session_id,
            &committed.message_id,
            rev_after,
            "op-2",
        )
        .expect("delete completed user_shell");
    let messages = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("session");
    assert!(messages.is_empty(), "删除后该命令消息应不再存在");
    let rev_final = read_rev(&database, &committed.session_id);
    assert_eq!(rev_final, rev_after + 1, "删除后必须递增 session revision");

    // 同 operation_id 幂等返回 Ok(())，不再递增 revision。
    database
        .delete_user_shell_message(
            &workspace,
            &committed.session_id,
            &committed.message_id,
            rev_after,
            "op-2",
        )
        .expect("idempotent delete");
    assert_eq!(read_rev(&database, &committed.session_id), rev_final);

    // 若目标之后存在更晚消息，必须拒绝删除历史中间命令。
    let first = database
        .begin_user_shell(
            &workspace,
            Some(&committed.session_id),
            &UserShellRecord::starting("echo first", "/tmp", "/bin/zsh"),
        )
        .expect("first");
    database
        .update_user_shell(&workspace, &first.message_id, &record("exited", 2))
        .expect("finish first");
    let _second = database
        .begin_user_shell(
            &workspace,
            Some(&committed.session_id),
            &UserShellRecord::starting("echo second", "/tmp", "/bin/zsh"),
        )
        .expect("second");
    let latest_rev = read_rev(&database, &committed.session_id);
    assert!(
        database
            .delete_user_shell_message(
                &workspace,
                &committed.session_id,
                &first.message_id,
                latest_rev,
                "op-3",
            )
            .is_err(),
        "存在更晚消息时不得删除较早的 user_shell"
    );
}

#[test]
fn failed_and_stopped_map_to_failed_and_interrupted() {
    let (database, workspace) = setup("status");
    let committed = database
        .begin_user_shell(
            &workspace,
            None,
            &UserShellRecord::starting("x", "/tmp", "/bin/zsh"),
        )
        .expect("begin");
    database
        .update_user_shell(&workspace, &committed.message_id, &record("stopped", 1))
        .expect("stopped");
    let messages = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("session");
    assert_eq!(messages[0].status, "interrupted");
    let other = database
        .begin_user_shell(
            &workspace,
            Some(&committed.session_id),
            &UserShellRecord::starting("y", "/tmp", "/bin/zsh"),
        )
        .expect("second");
    database
        .update_user_shell(&workspace, &other.message_id, &record("failed", 1))
        .expect("failed");
    let messages = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("session");
    assert_eq!(messages[1].status, "failed");
}

#[test]
fn load_since_and_recovery_mark_inflight_interrupted() {
    let (database, workspace) = setup("recover");
    let committed = database
        .begin_user_shell(
            &workspace,
            None,
            &UserShellRecord::starting("sleep 10", "/tmp", "/bin/zsh"),
        )
        .expect("begin");
    let since = database
        .load_user_shells_since(&workspace, &committed.session_id, -1)
        .expect("since");
    assert_eq!(since.len(), 1);
    assert_eq!(
        database
            .recover_interrupted_user_shells(std::slice::from_ref(&committed.session_id))
            .expect("recover"),
        1
    );
    let messages = database
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load")
        .expect("session");
    assert_eq!(messages[0].status, "interrupted");
    let record = messages[0].user_shell.as_ref().expect("record");
    assert_eq!(record.state, "interrupted");
    assert!(record.revision > 0, "恢复也推进 revision");
    assert_eq!(
        database
            .recover_interrupted_user_shells(std::slice::from_ref(&committed.session_id))
            .expect("idempotent"),
        0
    );
}

#[test]
fn schema_version_is_current() {
    let (database, _) = setup("version");
    let version: i64 = database
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
}

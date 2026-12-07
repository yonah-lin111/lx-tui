//! 子 agent 持久化测试：spawn 事务、列表过滤、报告行回放、恰好一次、级联与恢复。

use std::path::{Path, PathBuf};

use super::*;
use crate::chat::agent::{AgentRole, BaseRole};
use crate::db::Database;
use crate::db::chat::SESSION_PAGE_SIZE;
use crate::db::chat::{ChatPart, ModelSnapshot, TurnOutcome};
use rusqlite::params;

/// 独立临时数据库 + 工作区。
struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
    database: Database,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "lx-subagent-db-{}-{label}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        let workspace = root.join("ws");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let database = Database::open(&root.join("lx.db")).expect("open db");
        database
            .trust_workspace(&workspace, "ws")
            .expect("trust workspace");
        Self {
            root,
            workspace,
            database,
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

    /// 建一个父会话并返回其 id（首轮已完整结束，便于测试回放）。
    fn parent(&self) -> String {
        let committed = self
            .database
            .begin_turn(self.workspace(), None, "parent question", &Self::model())
            .expect("begin parent");
        self.database
            .finish(
                self.workspace(),
                &committed.assistant_message_id,
                &[part(0, "parent answer")],
                &TurnOutcome::Complete {
                    stop_reason: Some("complete".into()),
                },
                Usage::default(),
            )
            .expect("finish parent");
        committed.session_id
    }

    fn spawn(&self, parent: &str, role: AgentRole, task: &str) -> SubagentCommitted {
        self.database
            .begin_subagent_turn(
                self.workspace(),
                parent,
                role,
                task.lines().next().unwrap_or(task),
                task,
                &Self::model(),
                None,
            )
            .expect("begin subagent")
    }

    fn finish_child(
        &self,
        committed: &SubagentCommitted,
        outcome: TurnOutcome,
        report: Option<&ReportPayload>,
    ) {
        self.database
            .finish_subagent_turn(
                self.workspace(),
                &committed.agent_id,
                &committed.child_assistant_id,
                &[part(0, "child done")],
                &outcome,
                Usage {
                    input: Some(10),
                    output: Some(5),
                    ..Usage::default()
                },
                Usage {
                    input: Some(10),
                    output: Some(5),
                    ..Usage::default()
                },
                Default::default(),
                report,
            )
            .expect("finish subagent");
    }
}

fn cleanup(root: PathBuf) {
    let _ = std::fs::remove_dir_all(root);
}

fn part(position: i64, text: &str) -> ChatPart {
    ChatPart {
        position,
        kind: "text".into(),
        content: text.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn report() -> ReportPayload {
    ReportPayload {
        title: "compact entry".into(),
        body: "found the entry point".into(),
        files_changed: 2,
        changed_paths: Vec::new(),
        duration_ms: Some(1_200),
    }
}

fn spawn_with_options(
    fixture: &Fixture,
    parent: &str,
    nickname: Option<&str>,
    role: AgentRole,
    agent_path: Option<&str>,
    fork_turns: Option<u32>,
) -> SubagentCommitted {
    let items = [PersistedInputItem::Text {
        text: "child task".into(),
    }];
    fixture
        .database
        .begin_subagent_turn_with_full_options(
            fixture.workspace(),
            parent,
            None,
            nickname,
            role,
            "child task",
            "child task",
            &items,
            &Fixture::model(),
            None,
            None,
            None,
            false,
            agent_path,
            fork_turns,
            &None,
        )
        .expect("spawn with options")
}

fn reasoning_part(position: i64, text: &str) -> ChatPart {
    ChatPart {
        position,
        kind: "reasoning".into(),
        content: text.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn image_write(kind: &str, bytes: Option<&[u8]>) -> crate::db::chat::rewind::ImageWrite {
    crate::db::chat::rewind::ImageWrite {
        kind: kind.into(),
        bytes: bytes.map(<[u8]>::to_vec),
        mode: bytes.map(|_| 0o644),
        link_target: None,
        git_oid: None,
        worktree_root: None,
        git_dir: None,
        head_ref: None,
        head_oid: None,
    }
}

fn created_path(path: &str) -> crate::db::chat::rewind::PathMutationWrite {
    crate::db::chat::rewind::PathMutationWrite {
        operation: "create".into(),
        path: path.into(),
        target_path: path.into(),
        anchor_path: None,
        anchor_canonical: None,
        before: image_write("missing", None),
        planned_after: image_write("regular", Some(b"after")),
        expected_version: None,
    }
}

#[test]
fn begin_subagent_turn_writes_child_session_and_relation() {
    let fixture = Fixture::new("begin");
    let spawn_message = fixture
        .database
        .begin_turn(fixture.workspace(), None, "spawn it", &Fixture::model())
        .expect("parent turn")
        .assistant_message_id;
    let parent = fixture.parent();
    let committed = fixture
        .database
        .begin_subagent_turn(
            fixture.workspace(),
            &parent,
            AgentRole::Explorer,
            "find the compact entry",
            "find the compact entry\nwith details",
            &Fixture::model(),
            Some(&spawn_message),
        )
        .expect("spawn");
    assert!(committed.agent_id.starts_with("sub"));
    assert_ne!(committed.child_session_id, parent);

    let records = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].agent_id, committed.agent_id);
    assert_eq!(records[0].role, AgentRole::Explorer);
    assert_eq!(records[0].status, "running");
    assert_eq!(
        records[0].spawn_message_id.as_deref(),
        Some(spawn_message.as_str())
    );
    assert_eq!(records[0].title, "find the compact entry");

    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &committed.child_session_id)
        .expect("load")
        .expect("child exists");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, "user");
    assert_eq!(
        messages[0].parts[0].content,
        "find the compact entry\nwith details"
    );
    assert_eq!(messages[1].status, "streaming");
}

#[test]
fn list_chat_sessions_excludes_subagent_sessions() {
    let fixture = Fixture::new("list");
    let parent = fixture.parent();
    fixture.spawn(&parent, AgentRole::Explorer, "look around");
    let sessions = fixture
        .database
        .list_chat_sessions(fixture.workspace(), 0, SESSION_PAGE_SIZE)
        .expect("list sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_id, parent);
}

#[test]
fn report_message_and_turn_replay_in_one_turn() {
    let fixture = Fixture::new("report");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "investigate");
    fixture.finish_child(
        &committed,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Some(&report()),
    );
    let view = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .report_json
        .as_deref()
        .and_then(crate::chat::agent::SubagentReportView::from_json)
        .expect("report view");
    let reports = vec![view];
    let envelope = format!(
        "[local runtime] subagent reports:\n{}",
        reports
            .iter()
            .map(crate::chat::agent::format_report_envelope)
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let turn = fixture
        .database
        .begin_report_batch(
            fixture.workspace(),
            &parent,
            &envelope,
            &crate::chat::agent::reports_to_json(&reports),
            std::slice::from_ref(&committed.agent_id),
            &Fixture::model(),
        )
        .expect("begin report batch");

    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &parent)
        .expect("load")
        .expect("parent");
    let report_row = messages
        .iter()
        .find(|message| message.external_id == turn.user_message_id)
        .expect("report row");
    let stored = report_row
        .subagent_reports
        .as_deref()
        .expect("reports json");
    let parsed = crate::chat::agent::reports_from_json(stored);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].agent_id, committed.agent_id);
    assert_eq!(report_row.turn_index, turn.turn_index);
    assert!(
        fixture
            .database
            .list_subagents(fixture.workspace(), &parent)
            .expect("list")[0]
            .report_delivered,
        "批次提交即视为已投递，失败重试不会重复生成卡片"
    );
    let assistant = messages
        .iter()
        .find(|message| message.external_id == turn.assistant_message_id)
        .expect("assistant");
    assert_eq!(assistant.turn_index, turn.turn_index);

    // 只补 assistant 还没结束时不可回放；结束后同 turn_index 的 user+assistant 一起回放。
    fixture
        .database
        .finish(
            fixture.workspace(),
            &turn.assistant_message_id,
            &[part(0, "report received")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish report turn");
    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &parent)
        .expect("load")
        .expect("parent");
    let assembly = crate::chat::context::assemble(&crate::chat::context::AssemblyInput {
        messages: &messages,
        draft: "next question",
        draft_attachments: &[],
        model: &Fixture::model(),
        context_limit: None,
        output_limit: None,
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        runtime_summary: None,
    });
    let text = format!("{:?}", assembly.request.items);
    assert!(text.contains("subagent_report"), "{text}");
    assert!(text.contains("report received"), "{text}");
}

/// 子轮必须有自己的文件 scope：executor 的 mutation 依赖它，缺了会被整批拒绝。
#[test]
fn child_turn_has_a_file_scope() {
    let fixture = Fixture::new("scope");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Executor, "fix it");
    let state: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT state FROM agent_turn_file_scope WHERE user_message_id = ?1",
            params![committed.child_user_message_id],
            |row| row.get(0),
        )
        .expect("scope row");
    assert_eq!(state, "capturing");
}

#[test]
fn tokens_do_not_leak_from_child_to_parent() {
    let fixture = Fixture::new("tokens");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "look");
    fixture.finish_child(
        &committed,
        TurnOutcome::Complete { stop_reason: None },
        None,
    );
    let parent_tokens = fixture
        .database
        .list_chat_sessions(fixture.workspace(), 0, SESSION_PAGE_SIZE)
        .expect("list")[0]
        .total_input_tokens;
    assert_eq!(parent_tokens, 0);
    let child_tokens: i64 = fixture
        .database
        .connection()
        .query_row(
            "SELECT total_input_tokens FROM agent_session WHERE external_id = ?1",
            params![committed.child_session_id],
            |row| row.get(0),
        )
        .expect("child tokens");
    assert_eq!(child_tokens, 10);
}

#[test]
fn mark_report_delivered_is_idempotent_and_keeps_report() {
    let fixture = Fixture::new("delivered");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "look");
    fixture.finish_child(
        &committed,
        TurnOutcome::Complete { stop_reason: None },
        Some(&report()),
    );
    let before = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .report_json
        .clone();
    assert!(
        fixture
            .database
            .mark_report_delivered(fixture.workspace(), &committed.agent_id)
            .expect("first")
    );
    assert!(
        !fixture
            .database
            .mark_report_delivered(fixture.workspace(), &committed.agent_id)
            .expect("second")
    );
    let record = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .clone();
    assert!(record.report_delivered);
    assert_eq!(record.report_json, before);
    assert!(
        fixture
            .database
            .pending_subagent_reports(fixture.workspace(), &parent)
            .expect("pending")
            .is_empty()
    );
}

#[test]
fn deleting_parent_cascades_to_child_and_relation() {
    let fixture = Fixture::new("cascade");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Executor, "fix");
    fixture
        .database
        .delete_chat_session(fixture.workspace(), &parent)
        .expect("delete");
    let child_sessions: i64 = fixture
        .database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_session WHERE external_id = ?1",
            params![committed.child_session_id],
            |row| row.get(0),
        )
        .expect("count sessions");
    assert_eq!(child_sessions, 0);
    let relations: i64 = fixture
        .database
        .connection()
        .query_row("SELECT COUNT(*) FROM agent_subagent", [], |row| row.get(0))
        .expect("count relations");
    assert_eq!(relations, 0);
    let messages: i64 = fixture
        .database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_message WHERE session_id = ?1",
            params![committed.child_session_id],
            |row| row.get(0),
        )
        .expect("count messages");
    assert_eq!(messages, 0);
}

#[test]
fn recover_running_subagents_cancels_and_interrupts() {
    let fixture = Fixture::new("recover");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "look");
    assert_eq!(
        fixture
            .database
            .recover_running_subagents()
            .expect("recover"),
        1
    );
    assert_eq!(
        fixture
            .database
            .recover_running_subagents()
            .expect("idempotent"),
        0
    );
    let record = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .clone();
    assert_eq!(record.status, "cancelled");
    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &committed.child_session_id)
        .expect("load")
        .expect("child");
    assert_eq!(messages[1].status, "interrupted");
}

#[test]
fn v15_upgrade_adds_columns_and_keeps_data() {
    let fixture = Fixture::new("upgrade");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "look");
    // 模拟 v15 库：去掉 v16 三列并回退版本号。
    fixture
        .database
        .connection()
        .execute_batch(
            "ALTER TABLE agent_subagent DROP COLUMN report_json;
             ALTER TABLE agent_subagent DROP COLUMN report_delivered;
             ALTER TABLE agent_subagent DROP COLUMN title;
             ALTER TABLE agent_message DROP COLUMN subagent_report_json;
             PRAGMA user_version = 15;",
        )
        .expect("downgrade");
    let Fixture {
        root,
        workspace,
        database,
    } = fixture;
    drop(database);
    let database = Database::open(&root.join("lx.db")).expect("reopen");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, crate::db::SCHEMA_VERSION_FOR_TESTS);
    let records = database.list_subagents(&workspace, &parent).expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].agent_id, committed.agent_id);
    assert_eq!(records[0].title, "", "旧记录不回填 task 首行");
    let integrity: String = database
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity");
    assert_eq!(integrity, "ok");
    cleanup(root);
}

#[test]
fn v18_upgrade_migrates_legacy_reports_and_creates_queue_tables() {
    let fixture = Fixture::new("v18-upgrade");
    let parent = fixture.parent();
    let first = fixture.spawn(&parent, AgentRole::Explorer, "first task");
    let second = fixture.spawn(&parent, AgentRole::Executor, "second task");
    fixture.finish_child(
        &first,
        TurnOutcome::Complete { stop_reason: None },
        Some(&report()),
    );
    fixture.finish_child(
        &second,
        TurnOutcome::Complete { stop_reason: None },
        Some(&report()),
    );
    fixture
        .database
        .mark_report_delivered(fixture.workspace(), &first.agent_id)
        .expect("mark first delivered");
    // 模拟 v18 库：删掉 v19 新增三表并回退 user_version = 18。
    fixture
        .database
        .connection()
        .execute_batch(
            "DROP TABLE agent_subagent_input_item;
             DROP TABLE agent_subagent_input;
             DROP TABLE agent_subagent_report;
             PRAGMA user_version = 18;",
        )
        .expect("downgrade to v18");
    let Fixture {
        root,
        workspace,
        database,
    } = fixture;
    drop(database);

    let database = Database::open(&root.join("lx.db")).expect("reopen v18");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, crate::db::SCHEMA_VERSION_FOR_TESTS);

    let pending = database
        .pending_reports(&workspace, &parent)
        .expect("pending reports");
    assert_eq!(
        pending.len(),
        1,
        "已投递的 legacy 报告不得重复进入 pending，未投递的保留"
    );
    assert_eq!(pending[0].agent_id, second.agent_id);
    cleanup(root);
}

#[test]
fn enqueue_claim_cancel_and_interrupt_priority_ordering() {
    let fixture = Fixture::new("queue-order");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Executor, "initial task");
    fixture.finish_child(
        &committed,
        TurnOutcome::Complete { stop_reason: None },
        Some(&report()),
    );

    // 同一 dedupe_key 重复提交幂等，只生成一条输入记录
    let items_a = vec![PersistedInputItem::Text {
        text: "normal 1".into(),
    }];
    let first = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "dedupe-1",
            Some("call-1"),
            None,
            &items_a,
            false,
            true,
        )
        .expect("enqueue 1");
    assert!(first.created);
    assert_eq!(first.queued_count, 1);

    let duplicate = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "dedupe-1",
            Some("call-1"),
            None,
            &items_a,
            false,
            true,
        )
        .expect("enqueue dup");
    assert!(!duplicate.created);
    assert_eq!(duplicate.submission_id, first.submission_id);
    assert_eq!(duplicate.queued_count, 1);

    // 普通排队 #2
    let second = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "dedupe-2",
            Some("call-2"),
            None,
            &[PersistedInputItem::Text {
                text: "normal 2".into(),
            }],
            false,
            true,
        )
        .expect("enqueue 2");
    assert_eq!(second.queued_count, 2);

    // 连续两条 interrupt=true 输入：按提交序排在普通队列之前
    let int_1 = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "dedupe-int-1",
            Some("call-3"),
            None,
            &[PersistedInputItem::Text {
                text: "interrupt 1".into(),
            }],
            true,
            true,
        )
        .expect("enqueue int 1");
    let int_2 = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "dedupe-int-2",
            Some("call-4"),
            None,
            &[PersistedInputItem::Text {
                text: "interrupt 2".into(),
            }],
            true,
            true,
        )
        .expect("enqueue int 2");
    assert_eq!(int_2.queued_count, 4);

    // 取消 second（queued -> cancelled），重复取消幂等
    let (_, status, remaining) = fixture
        .database
        .cancel_input(fixture.workspace(), &parent, &second.submission_id)
        .expect("cancel")
        .expect("found");
    assert_eq!(status, "cancelled");
    assert_eq!(remaining, 3);
    let (_, status_again, _) = fixture
        .database
        .cancel_input(fixture.workspace(), &parent, &second.submission_id)
        .expect("cancel again")
        .expect("found");
    assert_eq!(status_again, "cancelled");

    // 依次取队首并认领：顺序必须是 int_1 -> int_2 -> first
    for expected_id in [
        &int_1.submission_id,
        &int_2.submission_id,
        &first.submission_id,
    ] {
        let head = fixture
            .database
            .next_queued_input(fixture.workspace(), &parent, &committed.agent_id)
            .expect("next")
            .expect("some");
        assert_eq!(&head.submission_id, expected_id);
        let claimed = fixture
            .database
            .claim_input(
                fixture.workspace(),
                &parent,
                &committed.agent_id,
                &head.submission_id,
                &Fixture::model(),
            )
            .expect("claim");
        // running 状态下调用 cancel_input 不回滚，返回当前状态 running
        let (_, running_status, _) = fixture
            .database
            .cancel_input(fixture.workspace(), &parent, &claimed.submission_id)
            .expect("cancel running")
            .expect("found");
        assert_eq!(running_status, "running");

        fixture
            .database
            .finish_subagent_turn(
                fixture.workspace(),
                &committed.agent_id,
                &claimed.child_assistant_id,
                &[part(0, "turn done")],
                &TurnOutcome::Complete { stop_reason: None },
                Usage::default(),
                Usage::default(),
                Default::default(),
                Some(&report()),
            )
            .expect("finish turn");
    }
    assert!(
        fixture
            .database
            .next_queued_input(fixture.workspace(), &parent, &committed.agent_id)
            .expect("empty")
            .is_none()
    );
    // 4 轮完成共生成 4 条独立报告
    let reports = fixture
        .database
        .pending_reports(fixture.workspace(), &parent)
        .expect("pending reports");
    assert_eq!(reports.len(), 4);
    cleanup(fixture.root);
}

#[test]
fn queued_input_images_are_included_in_referenced_attachment_paths() {
    let fixture = Fixture::new("ref-paths");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "look");
    let archive_path = "/tmp/lx-test-archived-subagent-img.png".to_string();
    fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "dedupe-img",
            Some("call-img"),
            None,
            &[
                PersistedInputItem::Text {
                    text: "check this".into(),
                },
                PersistedInputItem::Image {
                    label: "bug.png".into(),
                    archive_path: archive_path.clone(),
                    mime: "image/png".into(),
                    content_hash: "0123456789abcdef".into(),
                    width: 16,
                    height: 16,
                },
            ],
            false,
            true,
        )
        .expect("enqueue image");
    let referenced = fixture
        .database
        .referenced_attachment_paths()
        .expect("referenced");
    assert!(
        referenced.contains(&archive_path),
        "未处理队列中的归档图片必须纳入 GC 引用集"
    );
    cleanup(fixture.root);
}

#[test]
fn begin_with_options_persists_nickname_and_custom_role_and_resolves_by_nickname() {
    let fixture = Fixture::new("nickname-role");
    let parent = fixture.parent();
    let role =
        AgentRole::from_name_and_base("reviewer", Some(BaseRole::Explorer)).expect("reviewer");
    let items = [PersistedInputItem::Text {
        text: "review the diff".into(),
    }];
    let committed = fixture
        .database
        .begin_subagent_turn_with_options(
            fixture.workspace(),
            &parent,
            None,
            Some("Turing"),
            role,
            "review diff",
            "review the diff",
            &items,
            &Fixture::model(),
            None,
            None,
            None,
            false,
            &None,
        )
        .expect("spawn");

    let record = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .clone();
    assert_eq!(record.nickname.as_deref(), Some("Turing"));
    assert_eq!(record.agent_path, "/root/turing");
    assert_eq!(record.role, role);
    assert_eq!(record.role.base(), BaseRole::Explorer);
    assert!(!record.role.is_builtin());

    let (nickname, role_name, agent_path): (Option<String>, Option<String>, Option<String>) =
        fixture
            .database
            .connection()
            .query_row(
                "SELECT agent_nickname, agent_role, agent_path FROM agent_session \
                 WHERE external_id = ?1",
                params![committed.child_session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("child session identity");
    assert_eq!(nickname.as_deref(), Some("Turing"));
    assert_eq!(role_name.as_deref(), Some("reviewer"));
    assert_eq!(agent_path.as_deref(), Some("explorer:/root/turing"));

    let by_id = fixture
        .database
        .resolve_owned_subagent(fixture.workspace(), &parent, &committed.agent_id)
        .expect("resolve by id")
        .expect("found by id");
    assert_eq!(by_id.agent_id, committed.agent_id);

    let by_nickname = fixture
        .database
        .resolve_owned_subagent(fixture.workspace(), &parent, "turing")
        .expect("resolve by nickname")
        .expect("found by nickname");
    assert_eq!(by_nickname.agent_id, committed.agent_id);
    assert_eq!(by_nickname.nickname.as_deref(), Some("Turing"));

    assert!(
        fixture
            .database
            .resolve_owned_subagent(fixture.workspace(), &parent, "missing")
            .expect("resolve missing")
            .is_none()
    );
    cleanup(fixture.root);
}

#[test]
fn fork_context_clones_only_completed_turns_before_the_streaming_turn() {
    let fixture = Fixture::new("fork-context");
    let parent = fixture.parent();
    // 父会话第二轮仍在 streaming：fork 只能看到上一轮已完成历史。
    fixture
        .database
        .begin_turn(
            fixture.workspace(),
            Some(&parent),
            "streaming question",
            &Fixture::model(),
        )
        .expect("streaming parent turn");
    let items = [PersistedInputItem::Text {
        text: "child task".into(),
    }];
    let committed = fixture
        .database
        .begin_subagent_turn_with_options(
            fixture.workspace(),
            &parent,
            None,
            Some("Curie"),
            AgentRole::Executor,
            "child task",
            "child task",
            &items,
            &Fixture::model(),
            None,
            None,
            None,
            true,
            &None,
        )
        .expect("fork spawn");

    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &committed.child_session_id)
        .expect("load")
        .expect("child exists");
    let summary: Vec<(i64, i64, &str, &str)> = messages
        .iter()
        .map(|message| {
            (
                message.sequence,
                message.turn_index,
                message.role.as_str(),
                message
                    .parts
                    .first()
                    .map(|part| part.content.as_str())
                    .unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (0, 0, "user", "parent question"),
            (1, 0, "assistant", "parent answer"),
            (2, 1, "user", "child task"),
            (3, 1, "assistant", ""),
        ]
    );
    assert!(messages.iter().all(|message| {
        message
            .parts
            .iter()
            .all(|part| part.content != "streaming question")
    }));
    cleanup(fixture.root);
}

#[test]
fn fork_turns_copies_only_recent_completed_turns_and_sanitizes_history() {
    let fixture = Fixture::new("fork-turns-window");
    let first = fixture
        .database
        .begin_turn(fixture.workspace(), None, "q1", &Fixture::model())
        .expect("turn 1");
    fixture
        .database
        .finish(
            fixture.workspace(),
            &first.assistant_message_id,
            &[part(0, "a1"), reasoning_part(1, "thinking about q1")],
            &TurnOutcome::Complete { stop_reason: None },
            Usage {
                input: Some(11),
                output: Some(7),
                cache_read: Some(3),
                cache_write: Some(2),
                reasoning: None,
                reported_cost_nano_usd: None,
            },
        )
        .expect("finish turn 1");
    let second = fixture
        .database
        .begin_turn(
            fixture.workspace(),
            Some(&first.session_id),
            "q2",
            &Fixture::model(),
        )
        .expect("turn 2");
    fixture
        .database
        .finish(
            fixture.workspace(),
            &second.assistant_message_id,
            &[part(0, "a2"), reasoning_part(1, "thinking about q2")],
            &TurnOutcome::Complete { stop_reason: None },
            Usage {
                input: Some(22),
                output: Some(8),
                ..Usage::default()
            },
        )
        .expect("finish turn 2");

    let connection = fixture.database.connection();
    assert_eq!(
        super::super::fork::completed_fork_window(connection, &first.session_id, Some(1))
            .expect("recent window"),
        (2, i64::MAX)
    );
    let (empty_start, empty_boundary) =
        super::super::fork::completed_fork_window(connection, &first.session_id, Some(0))
            .expect("empty window");
    assert_eq!(empty_start, empty_boundary, "fork_turns=0 返回空窗口");
    assert_eq!(
        super::super::fork::completed_fork_window(connection, &first.session_id, None)
            .expect("all window")
            .0,
        0,
        "fork_turns=None 从开头复制"
    );

    let committed = spawn_with_options(
        &fixture,
        &first.session_id,
        Some("Curie"),
        AgentRole::Executor,
        Some("/root/turing/curie"),
        Some(1),
    );

    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &committed.child_session_id)
        .expect("load")
        .expect("child exists");
    let summary: Vec<&str> = messages
        .iter()
        .map(|message| {
            message
                .parts
                .first()
                .map(|part| part.content.as_str())
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(
        summary,
        vec!["q2", "a2", "child task", ""],
        "fork_turns=1 只克隆最近一轮已完成历史"
    );
    assert!(messages.iter().all(|message| {
        message
            .parts
            .iter()
            .all(|part| part.kind != "reasoning" && part.kind != "thinking")
    }));
    let stale_tokens: i64 = fixture
        .database
        .connection()
        .query_row(
            r#"SELECT COUNT(*) FROM agent_message
               WHERE session_id = ?1
                 AND (input_tokens IS NOT NULL OR output_tokens IS NOT NULL
                      OR cache_read_tokens IS NOT NULL OR cache_write_tokens IS NOT NULL)"#,
            params![committed.child_session_id],
            |row| row.get(0),
        )
        .expect("token count");
    assert_eq!(stale_tokens, 0, "克隆消息不得继承父会话 token 计费");

    let record = fixture
        .database
        .list_subagents(fixture.workspace(), &first.session_id)
        .expect("list")[0]
        .clone();
    assert_eq!(record.agent_path, "/root/turing/curie");
    let stored_path: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT agent_path FROM agent_subagent WHERE external_id = ?1",
            params![committed.agent_id],
            |row| row.get(0),
        )
        .expect("stored path");
    assert_eq!(stored_path, "executor:/root/turing/curie");

    let empty = spawn_with_options(
        &fixture,
        &first.session_id,
        Some("Euler"),
        AgentRole::Explorer,
        Some("/root/euler"),
        Some(0),
    );
    let messages = fixture
        .database
        .load_chat_session(fixture.workspace(), &empty.child_session_id)
        .expect("load")
        .expect("child exists");
    assert_eq!(messages.len(), 2, "fork_turns=0 不克隆任何历史");
    assert_eq!(messages[0].sequence, 0);
    cleanup(fixture.root);
}

#[test]
fn session_tree_root_and_tree_listing_span_three_levels() {
    let fixture = Fixture::new("tree");
    let root = fixture.parent();
    let child = spawn_with_options(
        &fixture,
        &root,
        Some("Turing"),
        AgentRole::Executor,
        Some("/root/turing"),
        None,
    );
    std::thread::sleep(std::time::Duration::from_millis(2));
    let grandchild = spawn_with_options(
        &fixture,
        &child.child_session_id,
        Some("Curie"),
        AgentRole::Explorer,
        Some("/root/turing/curie"),
        None,
    );

    assert_eq!(
        fixture
            .database
            .resolve_session_tree_root(fixture.workspace(), &root)
            .expect("root"),
        (root.clone(), 0, "/root".to_string())
    );
    assert_eq!(
        fixture
            .database
            .resolve_session_tree_root(fixture.workspace(), &child.child_session_id)
            .expect("child"),
        (root.clone(), 1, "/root/turing".to_string())
    );
    assert_eq!(
        fixture
            .database
            .resolve_session_tree_root(fixture.workspace(), &grandchild.child_session_id)
            .expect("grandchild"),
        (root.clone(), 2, "/root/turing/curie".to_string())
    );

    let tree = fixture
        .database
        .list_subagent_tree(fixture.workspace(), &root)
        .expect("tree");
    assert_eq!(
        tree.iter()
            .map(|record| record.agent_id.as_str())
            .collect::<Vec<_>>(),
        vec![child.agent_id.as_str(), grandchild.agent_id.as_str()],
        "整树按创建顺序列出直接子节点与孙节点"
    );
    let subtree = fixture
        .database
        .list_subagent_tree(fixture.workspace(), &child.child_session_id)
        .expect("subtree");
    assert_eq!(subtree.len(), 1);
    assert_eq!(subtree[0].agent_id, grandchild.agent_id);

    let by_path = fixture
        .database
        .resolve_owned_subagent(fixture.workspace(), &root, "/root/turing/curie")
        .expect("resolve by path")
        .expect("found by path");
    assert_eq!(by_path.agent_id, grandchild.agent_id);
    let from_parent = fixture
        .database
        .resolve_owned_subagent(
            fixture.workspace(),
            &child.child_session_id,
            "/root/turing/curie",
        )
        .expect("resolve from child")
        .expect("found from child");
    assert_eq!(from_parent.agent_id, grandchild.agent_id);
    let by_nickname = fixture
        .database
        .resolve_owned_subagent(fixture.workspace(), &root, "curie")
        .expect("resolve by nickname")
        .expect("found by nickname");
    assert_eq!(by_nickname.agent_id, grandchild.agent_id);
    let by_relative = fixture
        .database
        .resolve_owned_subagent(fixture.workspace(), &root, "turing/curie")
        .expect("resolve by relative path")
        .expect("found by relative path");
    assert_eq!(by_relative.agent_id, grandchild.agent_id);
    cleanup(fixture.root);
}

#[test]
fn legacy_agent_path_values_decode_with_fallback_paths() {
    let fixture = Fixture::new("legacy-path");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Executor, "legacy task");
    fixture
        .database
        .connection()
        .execute(
            "UPDATE agent_subagent SET agent_path = 'executor', nickname = 'Turing' \
             WHERE external_id = ?1",
            params![committed.agent_id],
        )
        .expect("downgrade stored path");
    let record = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .clone();
    assert_eq!(
        record.agent_path, "/root/turing",
        "旧格式只有角色时按昵称回退规范路径"
    );
    assert_eq!(record.role.base(), BaseRole::Executor);

    assert_eq!(
        crate::chat::agent::encode_stored_role_and_path(BaseRole::Executor, "/root/turing"),
        "executor:/root/turing"
    );
    assert_eq!(
        crate::chat::agent::decode_stored_role_and_path(Some("explorer")),
        (Some(BaseRole::Explorer), None)
    );
    assert_eq!(
        crate::chat::agent::decode_stored_role_and_path(Some("executor:/root/turing")),
        (Some(BaseRole::Executor), Some("/root/turing".to_string()))
    );
    assert_eq!(
        crate::chat::agent::decode_stored_role_and_path(Some("/root/only-path")),
        (None, Some("/root/only-path".to_string()))
    );
    assert_eq!(
        crate::chat::agent::decode_stored_role_and_path(None),
        (None, None)
    );
    cleanup(fixture.root);
}

#[test]
fn list_changed_paths_relativizes_and_deduplicates_committed_paths() {
    let fixture = Fixture::new("changed-paths");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Executor, "edit files");
    let first = fixture
        .workspace()
        .join("src/a.rs")
        .to_string_lossy()
        .into_owned();
    let second = fixture
        .workspace()
        .join("src/b.rs")
        .to_string_lossy()
        .into_owned();
    let outside = fixture
        .root
        .join("outside.rs")
        .to_string_lossy()
        .into_owned();
    let ticket = fixture
        .database
        .prepare_mutations(
            fixture.workspace(),
            &committed.child_session_id,
            &committed.child_user_message_id,
            "call-1",
            &[
                created_path(&first),
                created_path(&second),
                created_path(&first),
                created_path(&outside),
            ],
        )
        .expect("prepare");
    fixture
        .database
        .commit_mutations(
            fixture.workspace(),
            &committed.child_session_id,
            &ticket,
            &(0..4)
                .map(|_| crate::db::chat::rewind::ObservedWrite {
                    actual_after: image_write("regular", Some(b"after")),
                    success: true,
                })
                .collect::<Vec<_>>(),
        )
        .expect("commit");

    let (total, paths) = fixture
        .database
        .list_changed_paths(
            fixture.workspace(),
            &committed.child_session_id,
            &committed.child_user_message_id,
        )
        .expect("changed paths");
    assert_eq!(total, 3, "重复路径按 distinct 计数");
    assert_eq!(
        paths,
        vec!["src/a.rs".to_string(), "src/b.rs".to_string(), outside]
    );

    fixture.finish_child(
        &committed,
        TurnOutcome::Complete { stop_reason: None },
        Some(&ReportPayload {
            title: "edit files".into(),
            body: "done".into(),
            files_changed: total,
            changed_paths: paths.clone(),
            duration_ms: None,
        }),
    );
    let view = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list")[0]
        .report_json
        .as_deref()
        .and_then(crate::chat::agent::SubagentReportView::from_json)
        .expect("report view");
    assert_eq!(view.changed_paths, paths);
    cleanup(fixture.root);
}

#[test]
fn dev_database_copy_migrates_to_current_version_and_passes_integrity_check() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let dev_db = home.join(".lx-t-dev/db/lx.db");
    if !dev_db.is_file() {
        return;
    }
    let temp_dir = std::env::temp_dir().join(format!(
        "lx-dev-db-copy-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&temp_dir).expect("temp dir");
    let copy_path = temp_dir.join("lx.db");
    std::fs::copy(&dev_db, &copy_path).expect("copy dev db");

    let before_counts: (i64, i64, i64) = {
        let raw = rusqlite::Connection::open(&copy_path).expect("open raw copy");
        let sessions: i64 = raw
            .query_row("SELECT COUNT(*) FROM agent_session", [], |r| r.get(0))
            .unwrap_or(0);
        let messages: i64 = raw
            .query_row("SELECT COUNT(*) FROM agent_message", [], |r| r.get(0))
            .unwrap_or(0);
        let subagents: i64 = raw
            .query_row("SELECT COUNT(*) FROM agent_subagent", [], |r| r.get(0))
            .unwrap_or(0);
        (sessions, messages, subagents)
    };

    let migrated = Database::open(&copy_path).expect("migrate dev db copy");
    let version: i64 = migrated
        .connection()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("user_version");
    assert_eq!(version, crate::db::SCHEMA_VERSION_FOR_TESTS);

    let after_sessions: i64 = migrated
        .connection()
        .query_row("SELECT COUNT(*) FROM agent_session", [], |r| r.get(0))
        .expect("sessions");
    let after_messages: i64 = migrated
        .connection()
        .query_row("SELECT COUNT(*) FROM agent_message", [], |r| r.get(0))
        .expect("messages");
    let after_subagents: i64 = migrated
        .connection()
        .query_row("SELECT COUNT(*) FROM agent_subagent", [], |r| r.get(0))
        .expect("subagents");
    assert_eq!(
        (after_sessions, after_messages, after_subagents),
        before_counts
    );

    let integrity: String = migrated
        .connection()
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
    let fk_violations: i64 = migrated
        .connection()
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .expect("fk check");
    assert_eq!(fk_violations, 0);

    drop(migrated);
    cleanup(temp_dir);
}

/// 私聊转录按消息序列取轮次边界：后续汇报轮不得混入，中文超长转录不得 panic。
#[test]
fn private_turn_tail_uses_sequence_boundaries_and_survives_multibyte_truncation() {
    let fixture = Fixture::new("private-tail");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "first task");
    fixture.finish_child(
        &committed,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        None,
    );

    let private = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "private-1",
            None,
            None,
            &[PersistedInputItem::Text {
                text: "secret question".into(),
            }],
            false,
            false,
        )
        .expect("enqueue private");
    let claimed = fixture
        .database
        .claim_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            &private.submission_id,
            &Fixture::model(),
        )
        .expect("claim private");
    let steered = fixture
        .database
        .begin_steer_turn(
            fixture.workspace(),
            &committed.child_session_id,
            &claimed.child_assistant_id,
            &[],
            "private steer",
            &[],
            &Fixture::model(),
        )
        .expect("private steer");
    fixture
        .database
        .finish_subagent_turn(
            fixture.workspace(),
            &committed.agent_id,
            &steered.assistant_message_id,
            &[part(0, "private reply")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
            None,
        )
        .expect("finish private");

    // 紧随其后的汇报轮是硬边界，不能混进私聊转录。
    let report_input = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "report-1",
            None,
            None,
            &[PersistedInputItem::Text {
                text: "later report".into(),
            }],
            false,
            true,
        )
        .expect("enqueue report");
    let report_claimed = fixture
        .database
        .claim_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            &report_input.submission_id,
            &Fixture::model(),
        )
        .expect("claim report");
    fixture
        .database
        .finish_subagent_turn(
            fixture.workspace(),
            &committed.agent_id,
            &report_claimed.child_assistant_id,
            &[part(0, "report reply")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
            None,
        )
        .expect("finish report");

    let tail = fixture
        .database
        .private_turn_tail(fixture.workspace(), &parent, &committed.agent_id)
        .expect("query private tail")
        .expect("private tail");
    assert!(tail.contains("secret question"), "tail: {tail}");
    assert!(
        tail.contains("private steer"),
        "轮内 steer 必须包含：{tail}"
    );
    assert!(tail.contains("private reply"), "tail: {tail}");
    assert!(!tail.contains("later report"), "汇报轮不得混入：{tail}");
    assert!(!tail.contains("report reply"), "汇报轮不得混入：{tail}");
}

/// 4 KiB 上限按 UTF-8 字符边界截断，保留最新内容而不是开头。
#[test]
fn private_turn_tail_truncates_multibyte_text_at_a_char_boundary() {
    let fixture = Fixture::new("private-tail-utf8");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Explorer, "first task");
    fixture.finish_child(
        &committed,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        None,
    );
    let long_text = "中".repeat(2_000);
    let private = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            "private-long",
            None,
            None,
            &[PersistedInputItem::Text {
                text: long_text.clone(),
            }],
            false,
            false,
        )
        .expect("enqueue private");
    let claimed = fixture
        .database
        .claim_input(
            fixture.workspace(),
            &parent,
            &committed.agent_id,
            &private.submission_id,
            &Fixture::model(),
        )
        .expect("claim private");
    fixture
        .database
        .finish_subagent_turn(
            fixture.workspace(),
            &committed.agent_id,
            &claimed.child_assistant_id,
            &[part(0, "assistant tail")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
            None,
        )
        .expect("finish private");

    let tail = fixture
        .database
        .private_turn_tail(fixture.workspace(), &parent, &committed.agent_id)
        .expect("query private tail")
        .expect("private tail");
    assert!(tail.len() <= 4096, "tail bytes: {}", tail.len());
    assert!(tail.starts_with("… [truncated]"), "tail: {tail}");
    assert!(tail.contains('中'), "尾部内容应保留：{tail}");
    assert!(tail.contains("assistant tail"), "最新片段应保留：{tail}");
}

/// 轮内 steer 的 mutation 归属切到新 user 消息；整轮报告必须取两段并集。
#[test]
fn list_changed_paths_for_turn_unions_steer_segments() {
    let fixture = Fixture::new("changed-paths-turn");
    let parent = fixture.parent();
    let committed = fixture.spawn(&parent, AgentRole::Executor, "edit files");
    let first = fixture
        .workspace()
        .join("src/a.rs")
        .to_string_lossy()
        .into_owned();
    let second = fixture
        .workspace()
        .join("src/b.rs")
        .to_string_lossy()
        .into_owned();
    let commit = |user_message_id: &str, call_id: &str, path: &str| {
        let ticket = fixture
            .database
            .prepare_mutations(
                fixture.workspace(),
                &committed.child_session_id,
                user_message_id,
                call_id,
                &[created_path(path)],
            )
            .expect("prepare");
        fixture
            .database
            .commit_mutations(
                fixture.workspace(),
                &committed.child_session_id,
                &ticket,
                &[crate::db::chat::rewind::ObservedWrite {
                    actual_after: image_write("regular", Some(b"after")),
                    success: true,
                }],
            )
            .expect("commit");
    };
    // 第一段在 steer 前提交；steer 会封口旧 scope 并开新 scope。
    commit(&committed.child_user_message_id, "call-1", &first);
    let steered = fixture
        .database
        .begin_steer_turn(
            fixture.workspace(),
            &committed.child_session_id,
            &committed.child_assistant_id,
            &[],
            "steer",
            &[],
            &Fixture::model(),
        )
        .expect("steer");
    commit(&steered.user_message_id, "call-2", &second);

    let (total, paths) = fixture
        .database
        .list_changed_paths_for_turn(
            fixture.workspace(),
            &committed.child_session_id,
            &[
                committed.child_user_message_id.clone(),
                steered.user_message_id.clone(),
            ],
        )
        .expect("changed paths");
    assert_eq!(total, 2);
    assert_eq!(paths, vec!["src/a.rs".to_string(), "src/b.rs".to_string()]);
    cleanup(fixture.root);
}

mod close;
mod concurrency;
mod recovery;
mod rewind;

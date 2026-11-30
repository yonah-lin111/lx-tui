use std::path::PathBuf;

use rusqlite::params;

use super::*;
use crate::chat::agent::AgentRole;
use crate::db::Database;
use crate::db::chat::{BtwTargetSpec, ModelSnapshot, TurnCommitted};
use crate::db::usage::{UsageLogInsert, UsagePurpose, UsageRates, UsageStatus, UsageTokens};

fn setup() -> (Database, PathBuf, TurnCommitted) {
    let db = Database::open_in_memory().expect("db");
    let workspace = PathBuf::from("/tmp/lx-usage-card-db-test");
    db.ensure_workspace(&workspace).expect("workspace");
    let model = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: None,
    };
    let turn = db
        .begin_turn(&workspace, None, "hello usage", &model)
        .expect("turn");
    (db, workspace, turn)
}

#[allow(clippy::too_many_arguments)]
fn insert_usage(
    db: &Database,
    workspace: &Path,
    session_id: &str,
    purpose: UsagePurpose,
    model: &str,
    input: i64,
    cache_read: i64,
    cache_write: i64,
    output: i64,
    cost: Option<f64>,
    duration_ms: i64,
) {
    let ws_id = db
        .workspace_external_id(workspace)
        .expect("ws lookup")
        .expect("ws id");
    db.record_usage_log(&UsageLogInsert {
        external_id: crate::db::new_external_id("ul"),
        session_id: Some(session_id.to_string()),
        workspace_id: Some(ws_id),
        purpose,
        provider: "anthropic".to_string(),
        model: model.to_string(),
        tokens: UsageTokens {
            input,
            output,
            cache_read,
            cache_write,
        },
        rates: UsageRates {
            total_cost_usd: cost,
            ..UsageRates::default()
        },
        duration_ms: Some(duration_ms),
        status: UsageStatus::Success,
        error_message: None,
        created_at_ms: crate::db::now_ms(),
    })
    .expect("record usage");
}

fn insert_tool_call(
    db: &Database,
    session_id: &str,
    message_id: &str,
    call_id: &str,
    name: &str,
    status: &str,
    duration_ms: i64,
) {
    let now = crate::db::now_ms();
    db.connection()
        .execute(
            r#"INSERT INTO agent_tool_call
                   (external_id, session_id, message_id, call_id, name,
                    arguments_json, status, started_at_ms, duration_ms, position)
               VALUES (?1, ?2, ?3, ?4, ?5, '{}', ?6, ?7, ?8, 0)"#,
            params![
                crate::db::new_external_id("tc"),
                session_id,
                message_id,
                call_id,
                name,
                status,
                now,
                duration_ms,
            ],
        )
        .expect("insert tool call");
}

#[test]
fn aggregates_main_nested_subagents_btw_and_external_runs() {
    let (db, workspace, turn) = setup();
    let model = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: None,
    };

    // 主会话用量与工具
    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Chat,
        "claude-sonnet-4",
        1000,
        600,
        100,
        200,
        Some(0.10),
        1200,
    );
    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Title,
        "claude-haiku",
        100,
        0,
        0,
        20,
        None,
        300,
    );
    insert_tool_call(
        &db,
        &turn.session_id,
        &turn.assistant_message_id,
        "c1",
        "read",
        "completed",
        50,
    );

    // 一级与二级嵌套 subagent
    let sub1 = db
        .begin_subagent_turn(
            &workspace,
            &turn.session_id,
            AgentRole::Explorer,
            "sub1",
            "explore",
            &model,
            Some(&turn.assistant_message_id),
        )
        .expect("sub1");
    let sub2 = db
        .begin_subagent_turn(
            &workspace,
            &sub1.child_session_id,
            AgentRole::Executor,
            "sub2",
            "edit",
            &model,
            Some(&sub1.child_assistant_id),
        )
        .expect("sub2");
    insert_usage(
        &db,
        &workspace,
        &sub1.child_session_id,
        UsagePurpose::Subagent,
        "claude-sonnet-4",
        500,
        250,
        0,
        100,
        Some(0.05),
        800,
    );
    insert_usage(
        &db,
        &workspace,
        &sub2.child_session_id,
        UsagePurpose::Subagent,
        "claude-sonnet-4",
        400,
        100,
        0,
        50,
        Some(0.03),
        500,
    );
    insert_tool_call(
        &db,
        &sub2.child_session_id,
        &sub2.child_assistant_id,
        "c2",
        "edit",
        "failed",
        120,
    );

    // BTW 支线问答
    let btw = db
        .accept_btw_batch(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "btw title",
            "sub-1",
            "why?",
            &[BtwTargetSpec {
                target_kind: "default".to_string(),
                target_key: "default".to_string(),
                agent_id: None,
                source_child_session_id: None,
                display_nickname: "lx".to_string(),
                role_name: None,
                model: model.clone(),
            }],
        )
        .expect("btw");
    insert_usage(
        &db,
        &workspace,
        &btw.thread.child_session_id,
        UsagePurpose::Chat,
        "claude-sonnet-4",
        300,
        150,
        0,
        80,
        Some(0.02),
        400,
    );

    // Hybrid External ACP 运行记录
    let ws_ext = db
        .workspace_external_id(&workspace)
        .expect("ws")
        .expect("ws id");
    db.connection()
        .execute(
            r#"INSERT INTO agent_external_run
                   (agent_id, workspace_id, parent_session_id, provider, acp_session_id,
                    title, cwd, model, status, created_at_ms, updated_at_ms, completed_at_ms)
               VALUES ('ext-1', ?1, ?2, 'claude', 'acp-1', 't1', '/tmp', 'sonnet', 'completed', 1000, 3000, 3000),
                      ('ext-2', ?1, ?2, 'codex', 'acp-2', 't2', '/tmp', 'gpt-5', 'running', 2000, 4500, NULL)"#,
            params![ws_ext, turn.session_id],
        )
        .expect("insert external runs");

    let snap = db
        .aggregate_session_usage(&workspace, &turn.session_id, Some(42_000), Some(200_000))
        .expect("aggregate");

    assert_eq!(snap.turns, 1);
    assert_eq!(snap.messages, 2);
    assert_eq!(snap.total_tool_calls, 2);
    assert_eq!(snap.failed_tool_calls, 1);
    assert_eq!(snap.total.requests, 5);
    assert_eq!(snap.total.input_tokens, 2300);
    assert_eq!(snap.total.cache_read_tokens, 1100);
    assert_eq!(snap.total.cache_write_tokens, 100);
    assert_eq!(snap.total.fresh_input_tokens, 1100);
    assert_eq!(snap.total.output_tokens, 450);
    assert_eq!(snap.total.priced_requests, 4);
    assert!((snap.total.total_cost_usd.expect("cost") - 0.20).abs() < 1e-9);
    assert_eq!(snap.context_tokens, Some(42_000));
    assert_eq!(snap.context_limit, Some(200_000));

    assert_eq!(snap.main.requests, 2);
    assert_eq!(snap.subagents.total_agents, 2);
    assert_eq!(snap.subagents.running, 2);
    assert_eq!(snap.subagents.tool_calls, 1);
    assert_eq!(snap.subagents.failed_tool_calls, 1);
    assert_eq!(snap.subagents.usage.requests, 2);
    assert_eq!(snap.btw.threads, 1);
    assert_eq!(snap.btw.batches, 1);
    assert_eq!(snap.btw.recipients, 1);
    assert_eq!(snap.btw.usage.requests, 1);
    assert_eq!(snap.external.total_runs, 2);
    assert_eq!(snap.external.completed, 1);
    assert_eq!(snap.external.running, 1);
    assert_eq!(snap.external.duration_ms, 4500);
    assert_eq!(snap.external.by_provider.len(), 2);
    assert_eq!(snap.by_model.len(), 2);
    assert_eq!(snap.top_tools.len(), 2);
}

#[test]
fn commit_upserts_deletes_with_revision_and_cascades_on_message_delete() {
    let (db, workspace, turn) = setup();
    let commit = UsageCardCommit {
        session_id: turn.session_id.clone(),
        message_id: turn.assistant_message_id.clone(),
        end_turn: 0,
        end_sequence: turn.assistant_sequence,
        context_tokens: Some(1200),
        context_limit: Some(100_000),
    };
    let first = db.commit_usage_card(&workspace, &commit).expect("commit 1");
    assert_eq!(first.snapshot.turns, 1);

    // 同消息 UPSERT：更新而不产生第二条卡片。
    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Chat,
        "claude-sonnet-4",
        500,
        250,
        0,
        100,
        None,
        500,
    );
    let second = db.commit_usage_card(&workspace, &commit).expect("commit 2");
    assert_eq!(second.snapshot.total.requests, 1);
    assert_eq!(second.snapshot.total.total_cost_usd, None);
    assert_eq!(
        db.load_usage_cards(&workspace, &turn.session_id)
            .expect("load")
            .len(),
        1
    );

    // 错 revision 被拒绝。
    let rev = db.session_revision(&turn.session_id).expect("rev");
    let err = db
        .delete_usage_card(
            &workspace,
            &turn.session_id,
            &turn.assistant_message_id,
            rev + 99,
            "op-bad",
        )
        .expect_err("stale revision");
    assert_eq!(err.code(), "rewind target changed");

    // 正确 revision 删除并递增 revision、写操作日志。
    db.delete_usage_card(
        &workspace,
        &turn.session_id,
        &turn.assistant_message_id,
        rev,
        "op-ok",
    )
    .expect("delete");
    assert!(
        db.load_usage_cards(&workspace, &turn.session_id)
            .expect("load after delete")
            .is_empty()
    );
    assert_eq!(
        db.session_revision(&turn.session_id).expect("rev2"),
        rev + 1
    );
    let action: String = db
        .connection()
        .query_row(
            "SELECT action FROM agent_rewind_operation WHERE operation_id = 'op-ok'",
            [],
            |row| row.get(0),
        )
        .expect("op row");
    assert_eq!(action, "delete_usage");

    // 重新写入后删除消息应外键级联删除。
    db.commit_usage_card(&workspace, &commit)
        .expect("re-commit");
    db.connection()
        .execute(
            "DELETE FROM agent_message WHERE external_id = ?1",
            params![turn.assistant_message_id],
        )
        .expect("delete msg");
    assert!(
        db.load_usage_cards(&workspace, &turn.session_id)
            .expect("load after cascade")
            .is_empty()
    );
}

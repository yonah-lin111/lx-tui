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
               VALUES (?1, ?2, ?3, ?4, ?5, '{}', ?6, ?7, ?8,
                       COALESCE((SELECT MAX(position) + 1 FROM agent_tool_call WHERE message_id = ?3), 0))"#,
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

#[test]
fn subagent_tree_stops_on_multi_hop_cycle_and_excludes_root() {
    let (db, workspace, turn) = setup();
    let model = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: None,
    };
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
    // 人工注入 2 跳环路 sub2 -> root，测试递归 CTE 的 depth < 32 与根会话去重保护。
    let now = crate::db::now_ms();
    db.connection()
        .execute(
            r#"INSERT INTO agent_subagent
                   (external_id, parent_session_id, child_session_id, status,
                    role, agent_path, model_provider, model_id, created_at_ms, updated_at_ms)
               VALUES ('cycle-edge', ?1, ?2, 'running', 'explorer', '/root/cycle', 'anthropic', 'claude-sonnet-4', ?3, ?3)"#,
            params![sub2.child_session_id, turn.session_id, now],
        )
        .expect("insert cycle edge");

    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Chat,
        "claude-sonnet-4",
        100,
        0,
        0,
        20,
        None,
        100,
    );
    insert_usage(
        &db,
        &workspace,
        &sub1.child_session_id,
        UsagePurpose::Subagent,
        "claude-sonnet-4",
        200,
        0,
        0,
        30,
        None,
        200,
    );

    let snap = db
        .aggregate_session_usage(&workspace, &turn.session_id, None, None)
        .expect("aggregate with cycle");
    assert_eq!(snap.subagents.total_agents, 2, "环路不得把根会话计入子代理");
    assert_eq!(snap.main.requests, 1);
    assert_eq!(snap.subagents.usage.requests, 1);
    assert_eq!(snap.total.requests, 2);
}

#[test]
fn external_summary_counts_idle_and_interrupted_and_legacy_json_deserializes() {
    let (db, workspace, turn) = setup();
    let ws_ext = db
        .workspace_external_id(&workspace)
        .expect("ws")
        .expect("ws id");
    db.connection()
        .execute(
            r#"INSERT INTO agent_external_run
                   (agent_id, workspace_id, parent_session_id, provider, acp_session_id,
                    title, cwd, model, status, created_at_ms, updated_at_ms, completed_at_ms)
               VALUES ('ext-idle', ?1, ?2, 'claude', 'acp-1', 't1', '/tmp', 'sonnet', 'idle', 1000, 2000, NULL),
                      ('ext-int', ?1, ?2, 'claude', 'acp-2', 't2', '/tmp', 'sonnet', 'interrupted', 1000, 3500, 3500)"#,
            params![ws_ext, turn.session_id],
        )
        .expect("insert external");

    let snap = db
        .aggregate_session_usage(&workspace, &turn.session_id, None, None)
        .expect("aggregate external");
    assert_eq!(snap.external.total_runs, 2);
    assert_eq!(snap.external.idle, 1);
    assert_eq!(snap.external.interrupted, 1);
    assert_eq!(snap.external.by_provider.len(), 1);
    assert_eq!(snap.external.by_provider[0].idle, 1);
    assert_eq!(snap.external.by_provider[0].interrupted, 1);

    // 旧版无 idle/interrupted 字段的 JSON 仍可反序列化成功。
    let legacy_json = serde_json::json!({
        "turns": 1,
        "messages": 2,
        "total_tool_calls": 0,
        "failed_tool_calls": 0,
        "total": UsageBreakdownRow::with_label("total"),
        "context_tokens": null,
        "context_limit": null,
        "main": UsageBreakdownRow::with_label("main"),
        "subagents": SubagentUsageSummary::default(),
        "btw": BtwUsageSummary::default(),
        "external": {
            "total_runs": 1,
            "running": 0,
            "completed": 1,
            "failed": 0,
            "cancelled": 0,
            "duration_ms": 500,
            "by_provider": [{
                "provider": "claude",
                "total": 1,
                "running": 0,
                "completed": 1,
                "failed": 0,
                "cancelled": 0,
                "duration_ms": 500
            }]
        },
        "by_model": [],
        "by_scope": [],
        "top_tools": []
    })
    .to_string();
    let parsed: SessionUsageSnapshot =
        serde_json::from_str(&legacy_json).expect("legacy json deserializes");
    assert_eq!(parsed.external.total_runs, 1);
    assert_eq!(parsed.external.idle, 0);
    assert_eq!(parsed.external.interrupted, 0);
    assert_eq!(parsed.external.by_provider[0].idle, 0);
    assert_eq!(parsed.external.by_provider[0].interrupted, 0);
}

#[test]
fn fresh_input_clamped_per_row_and_btw_tool_calls_included() {
    let (db, workspace, turn) = setup();
    let model = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: None,
    };
    // 异常行 cache_read > input（本行 fresh 应钳位为 0，不能倒扣下一行的 80）。
    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Chat,
        "claude-sonnet-4",
        100,
        150,
        0,
        10,
        None,
        100,
    );
    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Chat,
        "claude-sonnet-4",
        100,
        20,
        0,
        10,
        None,
        100,
    );

    // BTW 会话发起只读工具调用。
    let btw = db
        .accept_btw_batch(
            &workspace,
            &turn.session_id,
            &turn.user_message_id,
            "btw tools",
            "sub-tools-1",
            "check file",
            &[BtwTargetSpec {
                target_kind: "default".to_string(),
                target_key: "default".to_string(),
                agent_id: None,
                source_child_session_id: None,
                display_nickname: "lx".to_string(),
                role_name: None,
                model,
            }],
        )
        .expect("btw");
    insert_tool_call(
        &db,
        &btw.thread.child_session_id,
        &btw.user_message_id,
        "btw-c1",
        "read",
        "completed",
        40,
    );
    insert_tool_call(
        &db,
        &btw.thread.child_session_id,
        &btw.user_message_id,
        "btw-c2",
        "search",
        "failed",
        60,
    );

    let snap = db
        .aggregate_session_usage(&workspace, &turn.session_id, None, None)
        .expect("aggregate");
    assert_eq!(snap.total.input_tokens, 200);
    assert_eq!(snap.total.cache_read_tokens, 170);
    assert_eq!(snap.total.fresh_input_tokens, 80, "按行钳位，不得跨行抵消");
    assert_eq!(snap.total_tool_calls, 2, "BTW 工具调用必须纳入总计");
    assert_eq!(snap.failed_tool_calls, 1);
    assert_eq!(snap.subagents.tool_calls, 0, "BTW 不计入 Subagents 工具");
    assert_eq!(snap.top_tools.len(), 2);
}

#[test]
fn chunks_more_than_500_sessions_across_batches() {
    let (db, workspace, turn) = setup();
    let model = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: None,
    };
    let count = 505usize;
    let mut last_sub = None;
    for idx in 0..count {
        let sub = db
            .begin_subagent_turn(
                &workspace,
                &turn.session_id,
                AgentRole::Explorer,
                &format!("s-{idx}"),
                "explore",
                &model,
                Some(&turn.assistant_message_id),
            )
            .expect("sub");
        if idx == 0 || idx == count - 1 {
            insert_usage(
                &db,
                &workspace,
                &sub.child_session_id,
                UsagePurpose::Subagent,
                "claude-sonnet-4",
                100,
                50,
                0,
                25,
                Some(0.01),
                100,
            );
            insert_tool_call(
                &db,
                &sub.child_session_id,
                &sub.child_assistant_id,
                &format!("tc-{idx}"),
                "read",
                "completed",
                10,
            );
        }
        last_sub = Some(sub);
    }
    assert!(last_sub.is_some());

    let snap = db
        .aggregate_session_usage(&workspace, &turn.session_id, None, None)
        .expect("aggregate >500 sessions");
    assert_eq!(snap.subagents.total_agents, count as i64);
    assert_eq!(snap.subagents.usage.requests, 2);
    assert_eq!(snap.total_tool_calls, 2);
    let family_cost = db
        .session_family_cost_usd(&turn.session_id)
        .expect("family cost >500 sessions");
    assert!(
        (family_cost - 0.02).abs() < 1e-9,
        "expected 0.02, got {family_cost}"
    );
}

#[test]
fn session_family_cost_coverage_and_labels_distinguish_empty_unpriced_zero_and_partial() {
    let (db, workspace, turn) = setup();
    let model = ModelSnapshot {
        provider: "google".into(),
        model: "gemini-4-neon".into(),
        variant: None,
    };

    // 1. 无账目：total_requests = 0 -> None
    let empty = db
        .session_family_cost_coverage(&turn.session_id)
        .expect("empty cov");
    assert_eq!(empty.total_requests, 0);
    assert_eq!(empty.priced_requests, 0);
    assert_eq!(
        crate::ui::text::chat::session_cost_coverage_label(0, 0, 0),
        None
    );

    // 2. 子会话 1 条缺价：total=1, priced=0 -> Unpriced
    let sub = db
        .begin_subagent_turn(
            &workspace,
            &turn.session_id,
            AgentRole::Explorer,
            "exp-1",
            "explore",
            &model,
            Some(&turn.assistant_message_id),
        )
        .expect("sub");
    insert_usage(
        &db,
        &workspace,
        &sub.child_session_id,
        UsagePurpose::Subagent,
        "gemini-4-neon",
        1000,
        0,
        0,
        100,
        None,
        50,
    );
    let unpriced = db
        .session_family_cost_coverage(&turn.session_id)
        .expect("unpriced cov");
    assert_eq!(unpriced.total_requests, 1);
    assert_eq!(unpriced.priced_requests, 0);
    assert_eq!(
        crate::ui::text::chat::session_cost_coverage_label(
            0,
            unpriced.total_requests,
            unpriced.priced_requests
        )
        .as_deref(),
        Some("Unpriced")
    );

    // 3. 主会话补充 1 条有价 $23.29：total=2, priced=1 -> "$23.29 (partial · 1/2 priced)"
    insert_usage(
        &db,
        &workspace,
        &turn.session_id,
        UsagePurpose::Chat,
        "gemini-4-neon",
        5000,
        4000,
        0,
        200,
        Some(23.29),
        120,
    );
    let partial = db
        .session_family_cost_coverage(&turn.session_id)
        .expect("partial cov");
    assert_eq!(partial.total_requests, 2);
    assert_eq!(partial.priced_requests, 1);
    assert!((partial.total_cost_usd - 23.29).abs() < 1e-9);
    let micro = (partial.total_cost_usd * 1_000_000.0).round() as u64;
    assert_eq!(
        crate::ui::text::chat::session_cost_coverage_label(
            micro,
            partial.total_requests,
            partial.priced_requests
        )
        .as_deref(),
        Some("$23.29 (partial · 1/2 priced)")
    );

    // 4. 全量确认零价：底栏隐藏（None）；全量正价：常规 "$23.29"。
    assert_eq!(
        crate::ui::text::chat::session_cost_coverage_label(0, 5, 5),
        None
    );
    assert_eq!(
        crate::ui::text::chat::session_cost_coverage_label(23_290_000, 5, 5).as_deref(),
        Some("$23.29")
    );
}

#[test]
fn session_family_cost_breakdown_splits_main_subagents_and_btw_and_traces_ancestors() {
    let (db, ws, root) = setup();
    let model = ModelSnapshot {
        provider: "google".into(),
        model: "gemini-4-neon".into(),
        variant: None,
    };
    let other = db
        .begin_turn(&ws, None, "unrelated", &model)
        .expect("other turn");

    // 挂两层子代理（root -> child -> grandchild）与一个直接 BTW 线程。
    let child = db
        .begin_subagent_turn(
            &ws,
            &root.session_id,
            AgentRole::Explorer,
            "turing",
            "explore",
            &model,
            Some(&root.assistant_message_id),
        )
        .expect("child subagent");
    let grandchild = db
        .begin_subagent_turn(
            &ws,
            &child.child_session_id,
            AgentRole::Explorer,
            "curie",
            "deep explore",
            &model,
            Some(&child.child_assistant_id),
        )
        .expect("grandchild subagent");
    let btw = db
        .accept_btw_batch(
            &ws,
            &root.session_id,
            &root.user_message_id,
            "side question",
            "sub-btw",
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
        .expect("btw thread");

    // Main: 2 笔已定价（含 1 笔取消），合计 $29.113998；累计 input 11_000 / cache_read 8_000。
    insert_usage(
        &db,
        &ws,
        &root.session_id,
        UsagePurpose::Chat,
        "gemini-4-neon",
        10_000,
        7_500,
        0,
        500,
        Some(29.0211336),
        100,
    );
    insert_usage(
        &db,
        &ws,
        &root.session_id,
        UsagePurpose::Chat,
        "gemini-4-neon",
        1_000,
        500,
        0,
        100,
        Some(0.0928644),
        101,
    );
    // Subagents: child 1 笔未定价 + grandchild 1 笔已定价 $0.00（合法零价）；累计 input 8_000 / cache_read 4_000。
    insert_usage(
        &db,
        &ws,
        &child.child_session_id,
        UsagePurpose::Subagent,
        "gemini-4-helium",
        5_000,
        4_000,
        0,
        200,
        None,
        110,
    );
    insert_usage(
        &db,
        &ws,
        &grandchild.child_session_id,
        UsagePurpose::Subagent,
        "gemini-4-helium",
        3_000,
        0,
        0,
        100,
        Some(0.0),
        111,
    );
    // BTW: 1 笔 $0.05（input 800 / cache_read 200）；无关根会话: 1 笔 $99.00（绝不可混入）。
    insert_usage(
        &db,
        &ws,
        &btw.thread.child_session_id,
        UsagePurpose::Chat,
        "gemini-4-neon",
        800,
        200,
        0,
        50,
        Some(0.05),
        120,
    );
    insert_usage(
        &db,
        &ws,
        &other.session_id,
        UsagePurpose::Chat,
        "gemini-4-neon",
        9_000,
        0,
        0,
        900,
        Some(99.0),
        130,
    );

    let breakdown = db
        .session_family_cost_breakdown(&root.session_id)
        .expect("breakdown");
    assert_eq!(breakdown.main.total_requests, 2);
    assert_eq!(breakdown.main.priced_requests, 2);
    assert!((breakdown.main.total_cost_usd - 29.113998).abs() < 1e-6);
    assert_eq!(breakdown.main.input_tokens, 11_000);
    assert_eq!(breakdown.main.cache_read_tokens, 8_000);

    assert_eq!(breakdown.subagents.total_requests, 2);
    assert_eq!(breakdown.subagents.priced_requests, 1);
    assert_eq!(breakdown.subagents.total_cost_usd, 0.0);
    assert_eq!(breakdown.subagents.input_tokens, 8_000);
    assert_eq!(breakdown.subagents.cache_read_tokens, 4_000);

    assert_eq!(breakdown.btw.total_requests, 1);
    assert_eq!(breakdown.btw.priced_requests, 1);
    assert!((breakdown.btw.total_cost_usd - 0.05).abs() < 1e-9);
    assert_eq!(breakdown.btw.input_tokens, 800);
    assert_eq!(breakdown.btw.cache_read_tokens, 200);

    let total = breakdown.total();
    assert_eq!(total.total_requests, 5);
    assert_eq!(total.priced_requests, 4);
    assert!((total.total_cost_usd - 29.163998).abs() < 1e-6);
    assert_eq!(total.input_tokens, 19_800);
    assert_eq!(total.cache_read_tokens, 12_200);

    // 向上追溯：孙子代理入账影响 grandchild、child 与 root；BTW 入账影响 btw 与 root。
    let affected_gc = db
        .affected_root_sessions_for_usage(&grandchild.child_session_id)
        .expect("affected gc");
    assert!(affected_gc.contains(&grandchild.child_session_id));
    assert!(affected_gc.contains(&child.child_session_id));
    assert!(affected_gc.contains(&root.session_id));
    assert!(!affected_gc.contains(&other.session_id));

    let affected_btw = db
        .affected_root_sessions_for_usage(&btw.thread.child_session_id)
        .expect("affected btw");
    assert!(affected_btw.contains(&btw.thread.child_session_id));
    assert!(affected_btw.contains(&root.session_id));
}

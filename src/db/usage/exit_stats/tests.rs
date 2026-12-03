//! `Database::run_exit_usage_snapshot` 退出聚合查询单元测试。

use std::path::PathBuf;

use rusqlite::params;

use crate::app::state::{RunModelUsage, RunUsageSnapshot};
use crate::db::usage::{UsageLogInsert, UsagePurpose, UsageRates, UsageStatus, UsageTokens};
use crate::db::{Database, new_external_id};

fn setup_db() -> (Database, String) {
    let db = Database::open_in_memory().expect("open in-memory db");
    let ws_path = PathBuf::from("/tmp/lx-exit-stats-test-ws");
    db.trust_workspace(&ws_path, "Exit Stats WS")
        .expect("trust workspace");
    let ws_id: String = db
        .connection()
        .query_row(
            "SELECT external_id FROM workspace WHERE name = 'Exit Stats WS'",
            [],
            |row| row.get(0),
        )
        .expect("workspace id");
    (db, ws_id)
}

fn insert_session(db: &Database, ws_id: &str, session_id: &str, source: &str, ts: i64) {
    db.connection()
        .execute(
            r#"INSERT INTO agent_session
                   (external_id, workspace_id, source, title, first_user_message,
                    model_provider, model_id, created_at_ms, updated_at_ms, last_message_at_ms)
               VALUES (?1, ?2, ?3, ?1, 'hi', 'anthropic', 'claude-sonnet-4', ?4, ?4, ?4)"#,
            params![session_id, ws_id, source, ts],
        )
        .expect("insert session");
}

fn insert_subagent_link(db: &Database, parent_id: &str, child_id: &str, ts: i64) {
    db.connection()
        .execute(
            r#"INSERT INTO agent_subagent
                   (external_id, parent_session_id, child_session_id, status,
                    role, agent_path, model_provider, model_id, created_at_ms, updated_at_ms)
               VALUES (?1, ?2, ?3, 'completed', 'explorer', '/root/sub', 'anthropic', 'claude-sonnet-4', ?4, ?4)"#,
            params![new_external_id("sub"), parent_id, child_id, ts],
        )
        .expect("insert subagent link");
}

fn insert_btw_link(
    db: &Database,
    parent_id: &str,
    parent_user_msg_id: &str,
    child_id: &str,
    ts: i64,
) {
    db.connection()
        .execute(
            r#"INSERT INTO agent_btw_thread
                   (external_id, parent_session_id, parent_user_message_id, child_session_id,
                    title, answerer_set_json, created_at_ms, updated_at_ms)
               VALUES (?1, ?2, ?3, ?4, 'btw', '[]', ?5, ?5)"#,
            params![
                new_external_id("btw"),
                parent_id,
                parent_user_msg_id,
                child_id,
                ts
            ],
        )
        .expect("insert btw link");
}

fn insert_message(
    db: &Database,
    session_id: &str,
    sequence: i64,
    role: &str,
    kind: &str,
    created_at_ms: i64,
) -> String {
    let ext = new_external_id("msg");
    db.connection()
        .execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, kind, status, created_at_ms)
               VALUES (?1, ?2, ?3, ?3, ?4, ?5, 'complete', ?6)"#,
            params![ext, session_id, sequence, role, kind, created_at_ms],
        )
        .expect("insert message");
    ext
}

fn insert_subagent_report_message(
    db: &Database,
    session_id: &str,
    sequence: i64,
    created_at_ms: i64,
) -> String {
    let ext = new_external_id("msg");
    db.connection()
        .execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, kind, status,
                    subagent_report_json, created_at_ms)
               VALUES (?1, ?2, ?3, ?3, 'user', 'chat', 'complete', '{"reports":[]}', ?4)"#,
            params![ext, session_id, sequence, created_at_ms],
        )
        .expect("insert subagent report message");
    ext
}

fn insert_tool_call(db: &Database, session_id: &str, message_id: &str, started_at_ms: i64) {
    db.connection()
        .execute(
            r#"INSERT INTO agent_tool_call
                   (external_id, session_id, message_id, call_id, name,
                    arguments_json, status, started_at_ms, position)
               VALUES (?1, ?2, ?3, ?4, 'read', '{}', 'completed', ?5,
                       COALESCE((SELECT MAX(position) + 1 FROM agent_tool_call WHERE message_id = ?3), 0))"#,
            params![
                new_external_id("tc"),
                session_id,
                message_id,
                new_external_id("call"),
                started_at_ms,
            ],
        )
        .expect("insert tool call");
}

#[allow(clippy::too_many_arguments)]
fn insert_usage(
    db: &Database,
    session_id: Option<&str>,
    purpose: UsagePurpose,
    model: &str,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    total_cost_usd: Option<f64>,
    created_at_ms: i64,
) {
    db.record_usage_log(&UsageLogInsert {
        external_id: new_external_id("ulog"),
        session_id: session_id.map(str::to_string),
        workspace_id: None,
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
            total_cost_usd,
            ..UsageRates::default()
        },
        duration_ms: Some(150),
        status: UsageStatus::Success,
        error_message: None,
        created_at_ms,
    })
    .expect("record usage");
}

fn assert_cost_eq(actual: Option<f64>, expected: f64) {
    let val = actual.expect("expected Some cost");
    assert!(
        (val - expected).abs() < 1e-9,
        "cost mismatch: expected {expected}, got {val}"
    );
}

#[test]
fn time_window_cutoff_excludes_earlier_and_includes_boundary_rows() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 10_000;
    insert_session(&db, &ws_id, "sess-1", "native", cutoff - 5_000);

    // 窗口前（cutoff - 1）的记录必须全部排除。
    let msg_before = insert_message(&db, "sess-1", 0, "user", "chat", cutoff - 1);
    let asst_before = insert_message(&db, "sess-1", 1, "assistant", "chat", cutoff - 1);
    insert_tool_call(&db, "sess-1", &asst_before, cutoff - 1);
    insert_usage(
        &db,
        Some("sess-1"),
        UsagePurpose::Chat,
        "gpt-5",
        9_000,
        900,
        500,
        100,
        Some(9.99),
        cutoff - 1,
    );
    let _ = msg_before;

    // 恰好落在边界（cutoff）与窗口内（cutoff + 500）的记录必须纳入。
    insert_message(&db, "sess-1", 2, "user", "chat", cutoff);
    let asst_at = insert_message(&db, "sess-1", 3, "assistant", "chat", cutoff);
    insert_tool_call(&db, "sess-1", &asst_at, cutoff);
    insert_tool_call(&db, "sess-1", &asst_at, cutoff + 500);
    insert_usage(
        &db,
        Some("sess-1"),
        UsagePurpose::Chat,
        "claude-sonnet-4",
        1_200,
        300,
        400,
        50,
        Some(0.12),
        cutoff,
    );
    insert_usage(
        &db,
        Some("sess-1"),
        UsagePurpose::Chat,
        "claude-sonnet-4",
        800,
        200,
        100,
        25,
        Some(0.08),
        cutoff + 500,
    );

    let snap = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("exit snapshot");
    assert_eq!(snap.sessions, 1);
    assert_eq!(snap.turns, 1);
    assert_eq!(snap.tool_calls, 2);
    assert_eq!(snap.requests, 2);
    assert_eq!(snap.input_tokens, 2_000);
    assert_eq!(snap.output_tokens, 500);
    assert_eq!(snap.cache_read_tokens, 500);
    assert_eq!(snap.cache_write_tokens, 75);
    assert_cost_eq(snap.total_cost_usd, 0.20);
    assert_eq!(snap.top_models.len(), 1);
    assert_eq!(snap.top_models[0].model, "claude-sonnet-4");
    assert_eq!(snap.top_models[0].requests, 2);
    assert_cost_eq(snap.top_models[0].total_cost_usd, 0.20);
}

#[test]
fn standalone_empty_and_whitespace_session_filter_short_circuits_with_zero_sql() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 5_000;
    insert_session(&db, &ws_id, "other-proc-session", "native", cutoff);
    insert_message(&db, "other-proc-session", 0, "user", "chat", cutoff + 10);
    let asst = insert_message(
        &db,
        "other-proc-session",
        1,
        "assistant",
        "chat",
        cutoff + 20,
    );
    insert_tool_call(&db, "other-proc-session", &asst, cutoff + 30);
    insert_usage(
        &db,
        Some("other-proc-session"),
        UsagePurpose::Chat,
        "claude-sonnet-4",
        5_000,
        1_000,
        0,
        0,
        Some(0.5),
        cutoff + 40,
    );

    // 有并发数据存在时，空切片与全空白过滤必须直接返回空快照。
    assert_eq!(
        db.run_exit_usage_snapshot(cutoff, Some(&[]))
            .expect("empty slice"),
        RunUsageSnapshot::default()
    );
    let blanks = vec!["".to_string(), "   \t\n ".to_string()];
    assert_eq!(
        db.run_exit_usage_snapshot(cutoff, Some(&blanks))
            .expect("whitespace slice"),
        RunUsageSnapshot::default()
    );

    // 删除核心表后再次调用，验证空过滤器完全未触发任何 SQL 执行。
    db.connection()
        .execute_batch(
            "DROP TABLE usage_log; DROP TABLE agent_tool_call; DROP TABLE agent_message;",
        )
        .expect("drop tables");
    assert_eq!(
        db.run_exit_usage_snapshot(cutoff, Some(&[]))
            .expect("zero sql empty"),
        RunUsageSnapshot::default()
    );
    assert_eq!(
        db.run_exit_usage_snapshot(cutoff, Some(&blanks))
            .expect("zero sql blank"),
        RunUsageSnapshot::default()
    );
}

#[test]
fn standalone_session_filter_isolates_and_aggregates_nested_subagents() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 20_000;

    // 组 A：sess-a -> sub-a1 (depth 1) -> sub-a2 (depth 2)
    insert_session(&db, &ws_id, "sess-a", "native", cutoff);
    insert_session(&db, &ws_id, "sub-a1", "subagent", cutoff + 10);
    insert_session(&db, &ws_id, "sub-a2", "subagent", cutoff + 20);
    insert_subagent_link(&db, "sess-a", "sub-a1", cutoff + 10);
    insert_subagent_link(&db, "sub-a1", "sub-a2", cutoff + 20);

    // 组 B（并发无关会话）：sess-b -> sub-b1
    insert_session(&db, &ws_id, "sess-b", "native", cutoff);
    insert_session(&db, &ws_id, "sub-b1", "subagent", cutoff + 10);
    insert_subagent_link(&db, "sess-b", "sub-b1", cutoff + 10);

    // sess-a 自身对话、工具与用量（同时含一条截止前旧记录）
    insert_message(&db, "sess-a", 0, "user", "chat", cutoff - 100);
    insert_message(&db, "sess-a", 1, "user", "chat", cutoff + 1);
    let a_asst = insert_message(&db, "sess-a", 2, "assistant", "chat", cutoff + 2);
    insert_tool_call(&db, "sess-a", &a_asst, cutoff + 3);
    insert_usage(
        &db,
        Some("sess-a"),
        UsagePurpose::Chat,
        "claude-sonnet-4",
        1_000,
        200,
        300,
        50,
        Some(0.10),
        cutoff + 4,
    );

    // depth-1 子会话用量与工具（刻意不写 agent_message，验证子会话直接归集）
    let sub1_asst = insert_message(&db, "sub-a1", 0, "assistant", "chat", cutoff + 11);
    insert_tool_call(&db, "sub-a1", &sub1_asst, cutoff + 12);
    insert_tool_call(&db, "sub-a1", &sub1_asst, cutoff + 13);
    insert_usage(
        &db,
        Some("sub-a1"),
        UsagePurpose::Subagent,
        "claude-sonnet-4",
        500,
        100,
        100,
        0,
        Some(0.05),
        cutoff + 14,
    );

    // depth-2 孙会话用量与工具
    let sub2_asst = insert_message(&db, "sub-a2", 0, "assistant", "chat", cutoff + 21);
    insert_tool_call(&db, "sub-a2", &sub2_asst, cutoff + 22);
    insert_usage(
        &db,
        Some("sub-a2"),
        UsagePurpose::Subagent,
        "gpt-5",
        300,
        80,
        0,
        20,
        Some(0.03),
        cutoff + 23,
    );

    // 并发会话 B 与全局无归属请求均不得被纳入 sess-a 过滤快照
    insert_message(&db, "sess-b", 0, "user", "chat", cutoff + 30);
    let b_asst = insert_message(&db, "sess-b", 1, "assistant", "chat", cutoff + 31);
    insert_tool_call(&db, "sess-b", &b_asst, cutoff + 32);
    insert_usage(
        &db,
        Some("sess-b"),
        UsagePurpose::Chat,
        "gpt-5",
        99_999,
        9_999,
        0,
        0,
        Some(99.0),
        cutoff + 33,
    );
    let sb_asst = insert_message(&db, "sub-b1", 0, "assistant", "chat", cutoff + 34);
    insert_tool_call(&db, "sub-b1", &sb_asst, cutoff + 35);
    insert_usage(
        &db,
        Some("sub-b1"),
        UsagePurpose::Subagent,
        "gpt-5",
        50_000,
        5_000,
        0,
        0,
        Some(50.0),
        cutoff + 36,
    );
    insert_usage(
        &db,
        None,
        UsagePurpose::Title,
        "claude-haiku-4",
        10_000,
        1_000,
        0,
        0,
        Some(10.0),
        cutoff + 37,
    );

    // 含空白填充与重复项的过滤器也应去重且不影响计数。
    let filter = vec![
        "  ".to_string(),
        "  sess-a  ".to_string(),
        "sess-a".to_string(),
    ];
    let snap = db
        .run_exit_usage_snapshot(cutoff, Some(&filter))
        .expect("filtered snapshot");
    assert_eq!(snap.sessions, 1);
    assert_eq!(snap.turns, 1);
    assert_eq!(snap.tool_calls, 4);
    assert_eq!(snap.requests, 3);
    assert_eq!(snap.input_tokens, 1_800);
    assert_eq!(snap.output_tokens, 380);
    assert_eq!(snap.cache_read_tokens, 400);
    assert_eq!(snap.cache_write_tokens, 70);
    assert_cost_eq(snap.total_cost_usd, 0.18);
    assert_eq!(snap.top_models.len(), 2);
    assert_eq!(snap.top_models[0].model, "claude-sonnet-4");
    assert_eq!(snap.top_models[0].requests, 2);
    assert_cost_eq(snap.top_models[0].total_cost_usd, 0.15);
    assert_eq!(snap.top_models[1].model, "gpt-5");
    assert_eq!(snap.top_models[1].requests, 1);
    assert_cost_eq(snap.top_models[1].total_cost_usd, 0.03);

    // 额外注入环形边 sub-a2 -> sess-a，验证 RECURSIVE CTE 自动收敛且不重复计数。
    insert_subagent_link(&db, "sub-a2", "sess-a", cutoff + 40);
    let cyclic = db
        .run_exit_usage_snapshot(cutoff, Some(&filter))
        .expect("cyclic snapshot");
    assert_eq!(cyclic.requests, 3);
    assert_eq!(cyclic.tool_calls, 4);
    assert_eq!(cyclic.input_tokens, 1_800);
}

#[test]
fn top_models_sorts_priced_by_cost_desc_before_unpriced_by_requests_desc_and_name_asc() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 30_000;
    insert_session(&db, &ws_id, "sess-mix", "native", cutoff);

    // 混合定价与无定价：即便无定价模型请求数更多，也必须排在有定价模型之后。
    for i in 0..6 {
        insert_usage(
            &db,
            Some("sess-mix"),
            UsagePurpose::Chat,
            "aaa-free-high-count",
            100,
            20,
            0,
            0,
            None,
            cutoff + i,
        );
    }
    insert_usage(
        &db,
        Some("sess-mix"),
        UsagePurpose::Chat,
        "mid-cost",
        200,
        40,
        0,
        0,
        Some(0.05),
        cutoff + 10,
    );
    insert_usage(
        &db,
        Some("sess-mix"),
        UsagePurpose::Chat,
        "mid-cost",
        200,
        40,
        0,
        0,
        None,
        cutoff + 11,
    );
    insert_usage(
        &db,
        Some("sess-mix"),
        UsagePurpose::Chat,
        "top-cost",
        300,
        60,
        0,
        0,
        Some(0.25),
        cutoff + 12,
    );

    let snap = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("mixed pricing snapshot");
    assert_cost_eq(snap.total_cost_usd, 0.30);
    assert_eq!(snap.top_models.len(), 2);
    assert_eq!(snap.top_models[0].model, "top-cost");
    assert_eq!(snap.top_models[0].requests, 1);
    assert_cost_eq(snap.top_models[0].total_cost_usd, 0.25);
    assert_eq!(snap.top_models[1].model, "mid-cost");
    assert_eq!(snap.top_models[1].requests, 2);
    assert_cost_eq(snap.top_models[1].total_cost_usd, 0.05);

    // 纯无定价窗口：按请求数降序，同请求数按模型名升序；总成本保持 None。
    let unpriced_cutoff = cutoff + 1_000;
    for i in 0..3 {
        insert_usage(
            &db,
            Some("sess-mix"),
            UsagePurpose::Chat,
            "zeta-unpriced",
            50,
            10,
            0,
            0,
            None,
            unpriced_cutoff + i,
        );
    }
    for i in 0..2 {
        insert_usage(
            &db,
            Some("sess-mix"),
            UsagePurpose::Chat,
            "beta-unpriced",
            50,
            10,
            0,
            0,
            None,
            unpriced_cutoff + 10 + i,
        );
        insert_usage(
            &db,
            Some("sess-mix"),
            UsagePurpose::Chat,
            "alpha-unpriced",
            50,
            10,
            0,
            0,
            None,
            unpriced_cutoff + 20 + i,
        );
    }

    let unpriced = db
        .run_exit_usage_snapshot(unpriced_cutoff, None)
        .expect("unpriced snapshot");
    assert_eq!(unpriced.total_cost_usd, None);
    assert_eq!(
        unpriced.top_models,
        vec![
            RunModelUsage {
                model: "zeta-unpriced".to_string(),
                requests: 3,
                total_cost_usd: None,
            },
            RunModelUsage {
                model: "alpha-unpriced".to_string(),
                requests: 2,
                total_cost_usd: None,
            },
        ]
    );
}

#[test]
fn user_shell_not_counted_as_turn_and_usage_sessions_fallback_covers_compact_only_runs() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 40_000;
    insert_session(&db, &ws_id, "sess-shell", "native", cutoff);
    insert_session(&db, &ws_id, "sess-compact", "native", cutoff - 1_000);

    // 仅存在 user_shell 与 assistant 消息，没有 user chat 轮次，也无 usage_log。
    insert_message(&db, "sess-shell", 0, "user", "user_shell", cutoff + 1);
    insert_message(&db, "sess-shell", 1, "assistant", "chat", cutoff + 2);

    let shell_only = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("shell only");
    assert_eq!(shell_only.turns, 0);
    assert_eq!(shell_only.sessions, 0);

    // 插入仅含 usage_log（无新 user 消息，模拟独立/Web/仅 /compact 场景），应回退统计 usage_log 非空会话数。
    insert_usage(
        &db,
        Some("sess-compact"),
        UsagePurpose::Compaction,
        "claude-haiku-4",
        400,
        100,
        0,
        0,
        Some(0.01),
        cutoff + 3,
    );
    insert_usage(
        &db,
        Some("   "),
        UsagePurpose::Title,
        "claude-haiku-4",
        50,
        10,
        0,
        0,
        None,
        cutoff + 4,
    );
    insert_usage(
        &db,
        None,
        UsagePurpose::Title,
        "claude-haiku-4",
        50,
        10,
        0,
        0,
        None,
        cutoff + 5,
    );

    let compact_only = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("compact only fallback");
    assert_eq!(compact_only.turns, 0);
    assert_eq!(compact_only.sessions, 1);
    assert_eq!(compact_only.requests, 3);

    // 新增真正 chat user 消息后，turns 递增且 user_shell 仍被排除。
    insert_message(&db, "sess-shell", 2, "user", "chat", cutoff + 10);
    insert_message(&db, "sess-shell", 3, "user", "user_shell", cutoff + 11);

    let with_chat = db
        .run_exit_usage_snapshot(cutoff, Some(&["sess-shell".to_string()]))
        .expect("with chat turn");
    assert_eq!(with_chat.turns, 1);
    assert_eq!(with_chat.sessions, 1);
}

#[test]
fn zero_cost_priced_model_distinguished_from_unpriced_models() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 50_000;
    insert_session(&db, &ws_id, "sess-zero", "native", cutoff);

    // 无定价模型请求更多，但 0 美元已定价模型应标记 Some(0.0) 且排在无定价之前。
    for i in 0..4 {
        insert_usage(
            &db,
            Some("sess-zero"),
            UsagePurpose::Chat,
            "unpriced-many",
            100,
            20,
            0,
            0,
            None,
            cutoff + i,
        );
    }
    insert_usage(
        &db,
        Some("sess-zero"),
        UsagePurpose::Chat,
        "free-priced-zero",
        100,
        20,
        0,
        0,
        Some(0.0),
        cutoff + 10,
    );

    let snap = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("zero priced snapshot");
    assert_cost_eq(snap.total_cost_usd, 0.0);
    assert_eq!(snap.top_models.len(), 2);
    assert_eq!(snap.top_models[0].model, "free-priced-zero");
    assert_eq!(snap.top_models[0].requests, 1);
    assert_cost_eq(snap.top_models[0].total_cost_usd, 0.0);
    assert_eq!(snap.top_models[1].model, "unpriced-many");
    assert_eq!(snap.top_models[1].requests, 4);
    assert_eq!(snap.top_models[1].total_cost_usd, None);
}

#[test]
fn subagent_btw_and_synthetic_report_excluded_from_turns_and_sessions_but_counted_in_usage_and_tools()
 {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 60_000;

    insert_session(&db, &ws_id, "sess-native", "native", cutoff);
    insert_session(&db, &ws_id, "sess-sub", "subagent", cutoff + 5);
    insert_session(&db, &ws_id, "sess-btw", "btw", cutoff + 6);
    insert_session(&db, &ws_id, "sess-sub-btw", "btw", cutoff + 7);
    insert_subagent_link(&db, "sess-native", "sess-sub", cutoff + 5);

    // 主会话真实用户提问（唯一应计入 turns 的 user 消息）。
    let native_user = insert_message(&db, "sess-native", 0, "user", "chat", cutoff + 10);
    // 主会话挂接 BTW 支线会话；子会话下也挂接一个 BTW 支线会话，验证 CTE `scope` 联动 `sub_scope`。
    insert_btw_link(&db, "sess-native", &native_user, "sess-btw", cutoff + 11);
    let sub_user = insert_message(&db, "sess-sub", 0, "user", "chat", cutoff + 12);
    insert_btw_link(&db, "sess-sub", &sub_user, "sess-sub-btw", cutoff + 13);

    // 这些 user/chat 行不得计入 turns 或 sessions：
    // 1) 合成子代理汇报消息（subagent_report_json IS NOT NULL）
    // 2) 子代理的 user prompt（s.source = 'subagent'）
    // 3) BTW 的 user 提问（s.source = 'btw'）
    insert_subagent_report_message(&db, "sess-native", 1, cutoff + 14);
    insert_message(&db, "sess-btw", 0, "user", "chat", cutoff + 15);
    insert_message(&db, "sess-sub-btw", 0, "user", "chat", cutoff + 16);

    // 各会话的工具调用与模型用量都必须纳入汇总。
    let native_asst = insert_message(&db, "sess-native", 2, "assistant", "chat", cutoff + 20);
    insert_tool_call(&db, "sess-native", &native_asst, cutoff + 21);
    insert_usage(
        &db,
        Some("sess-native"),
        UsagePurpose::Chat,
        "claude-sonnet-4",
        1_000,
        200,
        100,
        10,
        Some(0.10),
        cutoff + 22,
    );

    let sub_asst = insert_message(&db, "sess-sub", 1, "assistant", "chat", cutoff + 23);
    insert_tool_call(&db, "sess-sub", &sub_asst, cutoff + 24);
    insert_tool_call(&db, "sess-sub", &sub_asst, cutoff + 25);
    insert_usage(
        &db,
        Some("sess-sub"),
        UsagePurpose::Subagent,
        "claude-sonnet-4",
        500,
        100,
        0,
        0,
        Some(0.05),
        cutoff + 26,
    );

    let btw_asst = insert_message(&db, "sess-btw", 1, "assistant", "chat", cutoff + 27);
    insert_tool_call(&db, "sess-btw", &btw_asst, cutoff + 28);
    insert_usage(
        &db,
        Some("sess-btw"),
        UsagePurpose::Chat,
        "gpt-5",
        300,
        60,
        0,
        0,
        Some(0.02),
        cutoff + 29,
    );

    let sub_btw_asst = insert_message(&db, "sess-sub-btw", 1, "assistant", "chat", cutoff + 30);
    insert_tool_call(&db, "sess-sub-btw", &sub_btw_asst, cutoff + 31);
    insert_usage(
        &db,
        Some("sess-sub-btw"),
        UsagePurpose::Chat,
        "gpt-5",
        200,
        40,
        0,
        0,
        Some(0.01),
        cutoff + 32,
    );

    // 在并发会话写入前，先验证 lx-tui 模式（session_filter = None）。
    let tui_before = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("tui snapshot");
    assert_eq!(tui_before.sessions, 1);
    assert_eq!(tui_before.turns, 1);
    assert_eq!(tui_before.tool_calls, 5);
    assert_eq!(tui_before.requests, 4);
    assert_eq!(tui_before.input_tokens, 2_000);
    assert_eq!(tui_before.output_tokens, 400);
    assert_cost_eq(tui_before.total_cost_usd, 0.18);

    // 注入无关并发会话及其 BTW 子会话：独立模式不得串入，lx-tui 模式按原生会话累计。
    insert_session(&db, &ws_id, "sess-other", "native", cutoff + 40);
    insert_session(&db, &ws_id, "sess-other-btw", "btw", cutoff + 41);
    let other_user = insert_message(&db, "sess-other", 0, "user", "chat", cutoff + 42);
    insert_btw_link(
        &db,
        "sess-other",
        &other_user,
        "sess-other-btw",
        cutoff + 43,
    );
    insert_message(&db, "sess-other-btw", 0, "user", "chat", cutoff + 44);
    let other_btw_asst = insert_message(&db, "sess-other-btw", 1, "assistant", "chat", cutoff + 45);
    insert_tool_call(&db, "sess-other-btw", &other_btw_asst, cutoff + 46);
    insert_usage(
        &db,
        Some("sess-other-btw"),
        UsagePurpose::Chat,
        "gpt-5-other",
        9_999,
        9_999,
        0,
        0,
        Some(99.0),
        cutoff + 47,
    );

    let standalone = db
        .run_exit_usage_snapshot(cutoff, Some(&["sess-native".to_string()]))
        .expect("standalone snapshot");
    assert_eq!(standalone.sessions, 1);
    assert_eq!(standalone.turns, 1);
    assert_eq!(standalone.tool_calls, 5);
    assert_eq!(standalone.requests, 4);
    assert_eq!(standalone.input_tokens, 2_000);
    assert_eq!(standalone.output_tokens, 400);
    assert_eq!(standalone.cache_read_tokens, 100);
    assert_eq!(standalone.cache_write_tokens, 10);
    assert_cost_eq(standalone.total_cost_usd, 0.18);

    let tui_after = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("tui snapshot with concurrent btw");
    assert_eq!(tui_after.sessions, 2);
    assert_eq!(tui_after.turns, 2);
    assert_eq!(tui_after.tool_calls, 6);
    assert_eq!(tui_after.requests, 5);
}

#[test]
fn compact_only_native_session_alongside_turn_session_is_counted_and_blank_models_ignored() {
    let (db, ws_id) = setup_db();
    let cutoff: i64 = 70_000;

    insert_session(&db, &ws_id, "sess-turn", "native", cutoff);
    insert_session(&db, &ws_id, "sess-compact", "native", cutoff - 1_000);
    insert_session(&db, &ws_id, "sess-sub", "subagent", cutoff + 1);
    insert_subagent_link(&db, "sess-turn", "sess-sub", cutoff + 1);

    // sess-turn 有真实对话轮次与用量；sess-compact 仅执行 /compact（无新 user 消息）。
    insert_message(&db, "sess-turn", 0, "user", "chat", cutoff + 10);
    insert_usage(
        &db,
        Some("sess-turn"),
        UsagePurpose::Chat,
        "claude-sonnet-4",
        500,
        100,
        0,
        0,
        Some(0.20),
        cutoff + 11,
    );
    insert_usage(
        &db,
        Some("sess-compact"),
        UsagePurpose::Compaction,
        "gpt-5",
        300,
        80,
        0,
        0,
        Some(0.05),
        cutoff + 12,
    );
    // subagent 的 usage_log 不得把 sessions 抬升到 3。
    insert_usage(
        &db,
        Some("sess-sub"),
        UsagePurpose::Subagent,
        "claude-haiku-4",
        200,
        40,
        0,
        0,
        Some(0.01),
        cutoff + 13,
    );
    // 空白模型名称（直接写库模拟异常/历史脏数据）即使费用最高也不得挤占 top_models 的 LIMIT 2 槽位。
    for (blank_model, cost, offset) in [("   ", 99.0, 14), ("", 50.0, 15)] {
        db.connection()
            .execute(
                r#"INSERT INTO usage_log
                       (external_id, session_id, purpose, provider, model,
                        input_tokens, output_tokens, total_cost_usd, created_at_ms)
                   VALUES (?1, 'sess-turn', 'chat', 'anthropic', ?2, 100, 20, ?3, ?4)"#,
                params![new_external_id("ulog"), blank_model, cost, cutoff + offset],
            )
            .expect("insert blank model usage row");
    }

    let snap = db
        .run_exit_usage_snapshot(cutoff, None)
        .expect("combined sessions and non-blank top models");
    assert_eq!(snap.sessions, 2);
    assert_eq!(snap.turns, 1);
    assert_eq!(snap.requests, 5);
    assert_eq!(snap.top_models.len(), 2);
    assert_eq!(snap.top_models[0].model, "claude-sonnet-4");
    assert_eq!(snap.top_models[1].model, "gpt-5");
    assert!(snap.top_models.iter().all(|m| !m.model.trim().is_empty()));
}

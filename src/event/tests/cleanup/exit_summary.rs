use std::time::Duration;

use super::*;
use crate::db::usage::{UsageLogInsert, UsagePurpose, UsageRates, UsageStatus, UsageTokens};
use crate::db::{Database, new_external_id};

fn has_logo_glyphs(s: &str) -> bool {
    let plain = strip_ansi(s);
    plain.contains('▀') || plain.contains('▄') || plain.contains('█')
}

fn seed_session(db: &Database, ws_id: &str, session_id: &str, ts: i64) {
    db.connection()
        .execute(
            r#"INSERT INTO agent_session
                   (external_id, workspace_id, source, title, first_user_message,
                    model_provider, model_id, created_at_ms, updated_at_ms, last_message_at_ms)
               VALUES (?1, ?2, 'native', ?1, 'hi', 'anthropic', 'claude-sonnet-4', ?3, ?3, ?3)"#,
            rusqlite::params![session_id, ws_id, ts],
        )
        .expect("insert session");
}

fn seed_message(db: &Database, session_id: &str, seq: i64, role: &str, ts: i64) -> String {
    let ext = new_external_id("msg");
    db.connection()
        .execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, kind, status, created_at_ms)
               VALUES (?1, ?2, ?3, ?3, ?4, 'chat', 'complete', ?5)"#,
            rusqlite::params![ext, session_id, seq, role, ts],
        )
        .expect("insert message");
    ext
}

fn seed_tool_call(db: &Database, session_id: &str, msg_id: &str, ts: i64) {
    db.connection()
        .execute(
            r#"INSERT INTO agent_tool_call
                   (external_id, session_id, message_id, call_id, name,
                    arguments_json, status, started_at_ms, position)
               VALUES (?1, ?2, ?3, ?4, 'read', '{}', 'completed', ?5,
                       COALESCE((SELECT MAX(position) + 1 FROM agent_tool_call WHERE message_id = ?3), 0))"#,
            rusqlite::params![
                new_external_id("tc"),
                session_id,
                msg_id,
                new_external_id("call"),
                ts,
            ],
        )
        .expect("insert tool call");
}

#[allow(clippy::too_many_arguments)]
fn seed_usage(
    db: &Database,
    session_id: Option<&str>,
    model: &str,
    input: i64,
    output: i64,
    cache_read: i64,
    total_cost_usd: Option<f64>,
    created_at_ms: i64,
) {
    db.record_usage_log(&UsageLogInsert {
        external_id: new_external_id("ulog"),
        session_id: session_id.map(str::to_string),
        workspace_id: None,
        purpose: UsagePurpose::Chat,
        provider: "anthropic".to_string(),
        model: model.to_string(),
        tokens: UsageTokens {
            input,
            output,
            cache_read,
            cache_write: 0,
        },
        rates: UsageRates {
            total_cost_usd,
            ..UsageRates::default()
        },
        duration_ms: Some(120),
        status: UsageStatus::Success,
        error_message: None,
        created_at_ms,
    })
    .expect("record usage");
}

#[test]
fn exit_cleanup_report_formats_empty_and_standalone_summaries() {
    let empty = cleanup::ExitCleanupReport::default();
    assert!(empty.format_compact_footer_items().is_empty());

    let singular = cleanup::ExitCleanupReport {
        cancelled_streams: 1,
        runtime_sessions: 2,
        hook_sessions: 1,
        openclaw_clients: 1,
        ..cleanup::ExitCleanupReport::default()
    };
    assert_eq!(
        singular.format_compact_footer_items(),
        vec![
            "1 stream".to_string(),
            "2 runtime".to_string(),
            "1 hook".to_string(),
            "1 openclaw".to_string(),
        ]
    );

    let full = cleanup::ExitCleanupReport {
        cancelled_streams: 2,
        external_acp_runs: 2,
        pty_sessions: 3,
        runtime_sessions: 3,
        background_processes: 4,
        hook_sessions: 1,
        hook_engines: 3,
        mcp_servers: 2,
        settings_web: true,
        openclaw_clients: 2,
        database_flushed: true,
    };
    assert_eq!(
        full.format_compact_footer_items(),
        vec![
            "2 streams".to_string(),
            "2 ACP".to_string(),
            "3 PTY".to_string(),
            "4 bg proc".to_string(),
            "3 hooks".to_string(),
            "2 MCP".to_string(),
            "web".to_string(),
            "2 openclaw".to_string(),
            "db flushed".to_string(),
        ]
    );

    let standalone_footer = cleanup::ExitCleanupReport {
        cancelled_streams: 2,
        mcp_servers: 1,
        database_flushed: true,
        ..cleanup::ExitCleanupReport::default()
    }
    .format_compact_footer_items();
    assert_eq!(
        standalone_footer,
        vec![
            "2 streams".to_string(),
            "1 MCP".to_string(),
            "db flushed".to_string(),
        ]
    );
    let rendered = crate::ui::exit_summary::format_exit_summary(
        &crate::app::state::ExitSummaryData {
            standalone: true,
            version: "0.1.0",
            duration: Duration::from_secs(12),
            activity: Default::default(),
            usage: Default::default(),
            resume_session_id: Some("sess-1".to_string()),
            released_items: standalone_footer,
            daemon_status: Some("running · pid 1234 · port 54321 · 1 active turn".to_string()),
        },
        80,
        false,
    );
    assert!(rendered.contains("lx v0.1.0"));
    assert!(rendered.contains("Resume    lx chat --session sess-1"));
    assert!(rendered.contains("Released  2 streams · 1 MCP · db flushed"));
    assert!(rendered.contains("Daemon    running · pid 1234 · port 54321 · 1 active turn"));

    // 超宽 Daemon 状态应按 `·` 项对齐换行，不得出现省略号截断。
    let wrapped = crate::ui::exit_summary::format_exit_summary(
        &crate::app::state::ExitSummaryData {
            standalone: true,
            version: "0.1.0",
            duration: Duration::from_secs(3),
            activity: Default::default(),
            usage: Default::default(),
            resume_session_id: None,
            released_items: vec!["db flushed".to_string()],
            daemon_status: Some(
                "running · pid 47018 · port 62592 · idle (auto-exits in 120s) · 3 clients"
                    .to_string(),
            ),
        },
        80,
        false,
    );
    assert!(wrapped.contains("idle (auto-exits in 120s)"), "{wrapped}");
    assert!(wrapped.contains("            3 clients"), "{wrapped}");
    assert!(!wrapped.contains("..."), "Daemon 行不得截断省略: {wrapped}");
    assert!(!wrapped.contains('…'), "Daemon 行不得截断省略: {wrapped}");
}

#[tokio::test]
async fn shutdown_for_exit_end_to_end_tui_mode_builds_card_from_db_and_run_stats() {
    let dir = cleanup_temp_dir("e2e-tui-summary");
    let ws_path = std::fs::canonicalize(&dir).expect("canonicalize");
    let db = Database::open_in_memory().expect("open in-memory db");
    db.trust_workspace(&ws_path, "E2E TUI").expect("trust");
    let ws_id: String = db
        .connection()
        .query_row(
            "SELECT external_id FROM workspace WHERE name = 'E2E TUI'",
            [],
            |row| row.get(0),
        )
        .expect("workspace id");

    let mut state = demo_terminal();
    state.workspaces[0].cwd = Some(ws_path.clone());
    state.workspaces[0].git = None;
    let base_ms = state.run_stats.started_at_ms;
    state.run_stats.prompts_created = 1;
    state.run_stats.todos_created = 3;
    state.run_stats.todos_completed = 1;
    state.run_stats.tabs_created = 1;
    // 排队一条 CreatePrompt 效应，验证 shutdown_for_exit 先经 persistence.shutdown 落库后再汇总卡片。
    state.effects.push(Effect::CreatePrompt {
        workspace: ws_path.clone(),
        folder_id: None,
        name: "Exit summary prompt".to_string(),
    });

    seed_session(&db, &ws_id, "sess-tui-1", base_ms - 10_000);
    // 窗口前旧轮次与旧用量不得计入本次运行卡片。
    let old_asst = seed_message(&db, "sess-tui-1", 0, "assistant", base_ms - 5_000);
    seed_tool_call(&db, "sess-tui-1", &old_asst, base_ms - 5_000);
    seed_usage(
        &db,
        Some("sess-tui-1"),
        "old-ignored-model",
        9_999,
        9_999,
        0,
        Some(9.99),
        base_ms - 5_000,
    );

    // 本次运行窗口内数据：2 turns, 3 tool calls, 15k tok (12k in · 3k out · 2k cache), $0.184。
    seed_message(&db, "sess-tui-1", 1, "user", base_ms + 10);
    seed_message(&db, "sess-tui-1", 2, "user", base_ms + 20);
    let asst = seed_message(&db, "sess-tui-1", 3, "assistant", base_ms + 30);
    seed_tool_call(&db, "sess-tui-1", &asst, base_ms + 31);
    seed_tool_call(&db, "sess-tui-1", &asst, base_ms + 32);
    seed_tool_call(&db, "sess-tui-1", &asst, base_ms + 33);
    seed_usage(
        &db,
        Some("sess-tui-1"),
        "claude-sonnet-4",
        8_000,
        2_000,
        2_000,
        Some(0.140),
        base_ms + 40,
    );
    seed_usage(
        &db,
        Some("sess-tui-1"),
        "gpt-5.2",
        4_000,
        1_000,
        0,
        Some(0.044),
        base_ms + 50,
    );

    let mut streams = ChatStreams::default();
    let mut persistence = Persistence::with_database(db);
    let report =
        cleanup::shutdown_for_exit(&mut state, None, &mut streams, &mut persistence, None, None)
            .await;
    assert!(report.database_flushed);
    assert_eq!(state.run_stats.prompts_created, 2);

    let summary = state
        .exit_cleanup_summary
        .as_deref()
        .expect("exit summary populated");
    let cols = crossterm::terminal::size()
        .ok()
        .map(|(w, _)| w)
        .filter(|&w| w > 0)
        .unwrap_or(80);
    if cols >= 44 {
        assert!(has_logo_glyphs(summary), "must render LX pixel logo");
    }
    let plain = strip_ansi(summary);
    assert!(plain.contains("lx-tui"));
    assert!(plain.contains(env!("CARGO_PKG_VERSION")));
    assert!(plain.contains("Activity"));
    assert!(plain.contains("+2 prompts"));
    assert!(plain.contains("+3 todos"));
    assert!(plain.contains("1 done"));
    assert!(plain.contains("+1 tab"));
    assert!(plain.contains("lx usage"));
    assert!(plain.contains("1 session · 2 turns · 3 tool calls"));
    assert!(plain.contains("15k tok"));
    assert!(plain.contains("12k in"));
    assert!(plain.contains("3k out"));
    assert!(plain.contains("2k cache"));
    assert!(plain.contains("$0.184"));
    assert!(plain.contains("Models: claude-sonnet-4, gpt-5.2"));
    assert!(!plain.contains("old-ignored-model"));
    assert!(!plain.contains("Resume"));
    assert!(plain.contains("Released"));
    assert!(plain.contains("db flushed"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn shutdown_for_exit_end_to_end_standalone_isolates_sessions_and_shows_resume() {
    let dir = cleanup_temp_dir("e2e-standalone-summary");
    let db = Database::open_in_memory().expect("open in-memory db");
    db.trust_workspace(&dir, "E2E Standalone").expect("trust");
    let ws_id: String = db
        .connection()
        .query_row(
            "SELECT external_id FROM workspace WHERE name = 'E2E Standalone'",
            [],
            |row| row.get(0),
        )
        .expect("workspace id");

    let mut state = AppState::standalone_lx();
    let base_ms = state.run_stats.started_at_ms;
    state.run_stats.prompts_created = 4;
    state.run_stats.record_touched_session("sess-mine");

    // 独立进程自身触达的会话。
    seed_session(&db, &ws_id, "sess-mine", base_ms);
    seed_message(&db, "sess-mine", 0, "user", base_ms + 10);
    let mine_asst = seed_message(&db, "sess-mine", 1, "assistant", base_ms + 20);
    seed_tool_call(&db, "sess-mine", &mine_asst, base_ms + 21);
    seed_usage(
        &db,
        Some("sess-mine"),
        "claude-sonnet-4",
        1_000,
        200,
        0,
        Some(0.10),
        base_ms + 30,
    );

    // 并发其他进程会话：不得串入当前独立窗口卡片。
    seed_session(&db, &ws_id, "sess-other", base_ms);
    seed_message(&db, "sess-other", 0, "user", base_ms + 15);
    let other_asst = seed_message(&db, "sess-other", 1, "assistant", base_ms + 25);
    seed_tool_call(&db, "sess-other", &other_asst, base_ms + 26);
    seed_usage(
        &db,
        Some("sess-other"),
        "gpt-5-other",
        50_000,
        10_000,
        0,
        Some(99.0),
        base_ms + 35,
    );

    let mut streams = ChatStreams::default();
    let mut persistence = Persistence::with_database(db);
    cleanup::shutdown_for_exit(&mut state, None, &mut streams, &mut persistence, None, None).await;

    let summary = state
        .exit_cleanup_summary
        .as_deref()
        .expect("standalone summary populated");
    let cols = crossterm::terminal::size()
        .ok()
        .map(|(w, _)| w)
        .filter(|&w| w > 0)
        .unwrap_or(80);
    if cols >= 44 {
        assert!(has_logo_glyphs(summary), "must render LX pixel logo");
    }
    let plain = strip_ansi(summary);
    assert!(plain.contains("lx v"));
    assert!(!plain.contains("lx-tui"));
    assert!(!plain.contains("Activity"));
    assert!(!plain.contains("+4 prompts"));
    assert!(plain.contains("1 session · 1 turn · 1 tool call"));
    assert!(plain.contains("1.2k tok"));
    assert!(plain.contains("$0.10"));
    assert!(plain.contains("Models: claude-sonnet-4"));
    assert!(!plain.contains("gpt-5-other"));
    assert!(!plain.contains("$99"));
    assert!(plain.contains("Resume"));
    assert!(plain.contains("lx chat --session sess-mine"));
    assert!(plain.contains("Released"));
    assert!(plain.contains("db flushed"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn should_use_color_follows_no_color_spec_for_none_empty_and_non_empty() {
    use std::ffi::OsStr;

    assert!(cleanup::should_use_color(true, None));
    assert!(cleanup::should_use_color(true, Some(OsStr::new(""))));
    assert!(!cleanup::should_use_color(true, Some(OsStr::new("1"))));
    assert!(!cleanup::should_use_color(true, Some(OsStr::new("0"))));

    assert!(!cleanup::should_use_color(false, None));
    assert!(!cleanup::should_use_color(false, Some(OsStr::new(""))));
    assert!(!cleanup::should_use_color(false, Some(OsStr::new("1"))));
}

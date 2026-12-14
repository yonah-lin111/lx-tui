//! `agent_session` 模块单元测试：命令剥离/拼装、5 Agent 发现与切会话防串号匹配。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::tiling::PaneId;

use super::discovery::*;
use super::matcher::*;
use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "lx-agent-session-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn strip_and_build_resume_command_handles_all_five_agents_without_stacking() {
    // 1. OpenCode
    let cmd = build_resume_command(AgentKind::OpenCode, "opencode2 -s ses_old", Some("ses_new"));
    assert_eq!(cmd, "opencode2 -s ses_new");
    assert_eq!(strip_resume_args(AgentKind::OpenCode, &cmd), "opencode2");

    // 2. Codex
    let cmd = build_resume_command(AgentKind::Codex, "codex resume old-uuid", Some("new-uuid"));
    assert_eq!(cmd, "codex resume new-uuid");
    assert_eq!(strip_resume_args(AgentKind::Codex, &cmd), "codex");

    // 3. Claude
    let cmd = build_resume_command(AgentKind::Claude, "claude --resume old-id", Some("new-id"));
    assert_eq!(cmd, "claude --resume new-id");
    assert_eq!(strip_resume_args(AgentKind::Claude, &cmd), "claude");
    // 不带参数的交互选择器标记 `--resume` 在无 session 时保留原样；带新 session 时必须剥离。
    assert_eq!(
        strip_resume_args(AgentKind::Claude, "claude --resume"),
        "claude --resume"
    );
    assert_eq!(
        build_resume_command(AgentKind::Claude, "claude --resume", Some("new-id")),
        "claude --resume new-id"
    );
    assert_eq!(
        build_resume_command(AgentKind::Claude, "claude --continue", Some("new-id")),
        "claude --resume new-id"
    );
    assert_eq!(
        build_resume_command(AgentKind::Codex, "codex resume", Some("uuid-2")),
        "codex resume uuid-2"
    );
    assert_eq!(
        build_resume_command(AgentKind::Codex, "codex resume --all", Some("uuid-2")),
        "codex resume uuid-2"
    );
    assert_eq!(
        build_resume_command(AgentKind::OpenCode, "opencode -c", Some("ses_2")),
        "opencode -s ses_2"
    );

    // 4. Antigravity
    let cmd = build_resume_command(
        AgentKind::Antigravity,
        "agy --conversation old-conv",
        Some("new-conv"),
    );
    assert_eq!(cmd, "agy --conversation new-conv");
    assert_eq!(strip_resume_args(AgentKind::Antigravity, &cmd), "agy");

    // 5. Lx (不重复追加 `chat`，同时能剥离旧 `--session`)
    let cmd = build_resume_command(AgentKind::Lx, "lx", Some("ses_1"));
    assert_eq!(cmd, "lx chat --session ses_1");
    // 带前置 flag 的旧 `lx` 命令必须把 `chat` 插在可执行名之后，保证子命令位于 argv[1]。
    assert_eq!(
        build_resume_command(AgentKind::Lx, "lx --entry web", Some("ses_1")),
        "lx chat --entry web --session ses_1"
    );
    let cmd2 = build_resume_command(
        AgentKind::Lx,
        "/opt/bin/lx-tui chat --session ses_old",
        Some("ses_2"),
    );
    assert_eq!(cmd2, "/opt/bin/lx-tui chat --session ses_2");
    assert_eq!(
        strip_resume_args(AgentKind::Lx, &cmd2),
        "/opt/bin/lx-tui chat"
    );
    // 6. 专职独立对话命令 `lxc` 直接追加 `--session`，不再多余插入 `chat`。
    let cmd_lxc = build_resume_command(AgentKind::Lx, "lxc", Some("ses_1"));
    assert_eq!(cmd_lxc, "lxc --session ses_1");
    assert_eq!(
        build_resume_command(AgentKind::Lx, "lxc --entry web", Some("ses_1")),
        "lxc --entry web --session ses_1"
    );
    assert_eq!(strip_resume_args(AgentKind::Lx, &cmd_lxc), "lxc");
    let cmd_lxc_path = build_resume_command(
        AgentKind::Lx,
        "/opt/bin/lxc --session ses_old",
        Some("ses_3"),
    );
    assert_eq!(cmd_lxc_path, "/opt/bin/lxc --session ses_3");
    assert_eq!(
        strip_resume_args(AgentKind::Lx, &cmd_lxc_path),
        "/opt/bin/lxc"
    );
    let cmd_lxc_win = build_resume_command(AgentKind::Lx, "'C:\\bin\\lxc.exe'", Some("ses_4"));
    assert!(
        cmd_lxc_win.ends_with(" --session ses_4") && !cmd_lxc_win.contains(" chat "),
        "{cmd_lxc_win}"
    );
    let cmd_lxc_quoted_spaces = build_resume_command(
        AgentKind::Lx,
        "'/Applications/LX Terminal/lxc'",
        Some("ses_6"),
    );
    assert_eq!(
        cmd_lxc_quoted_spaces,
        "'/Applications/LX Terminal/lxc' --session ses_6"
    );
    let cmd_host_chat_spaces = build_resume_command(
        AgentKind::Lx,
        "'/Applications/LX Terminal/lx-tui' chat --session ses_old",
        Some("ses_7"),
    );
    assert_eq!(
        cmd_host_chat_spaces,
        "'/Applications/LX Terminal/lx-tui' chat --session ses_7"
    );
    assert_eq!(
        strip_resume_args(AgentKind::Lx, &cmd_host_chat_spaces),
        "'/Applications/LX Terminal/lx-tui' chat"
    );
    // Windows 路径分词必须保留双引号内的反斜杠字面量，防止 `C:\...\lx.exe` 被 shlex 吃掉分隔符。
    assert_eq!(
        split_windows_command_tokens(
            "\"C:\\Program Files\\LX Terminal\\lx.exe\" chat --session ses_win"
        ),
        vec![
            "C:\\Program Files\\LX Terminal\\lx.exe",
            "chat",
            "--session",
            "ses_win",
        ]
    );
    // 空命令回退 `launch_names(AgentKind::Lx)[0]` -> `"lxc"`。
    assert_eq!(
        build_resume_command(AgentKind::Lx, "", Some("ses_5")),
        "lxc --session ses_5"
    );
}

#[test]
fn build_resume_command_quotes_unsafe_session_ids_and_rejects_control_chars() {
    let quoted = build_resume_command(AgentKind::OpenCode, "opencode", Some("ses;rm-rf"));
    #[cfg(not(windows))]
    assert_eq!(quoted, "opencode -s 'ses;rm-rf'");

    // 含空白/控制字符的非法 ID 被 sanitized 拒绝，回退干净基础命令。
    let rejected = build_resume_command(AgentKind::OpenCode, "opencode", Some("bad id"));
    assert_eq!(rejected, "opencode");
}

#[test]
fn parse_session_from_argv_extracts_explicit_resume_args_including_node_wrappers() {
    assert_eq!(
        parse_session_from_argv(
            AgentKind::OpenCode,
            &["opencode".into(), "-s".into(), "ses_123".into()]
        )
        .as_deref(),
        Some("ses_123")
    );
    assert_eq!(
        parse_session_from_argv(
            AgentKind::Codex,
            &[
                "node".into(),
                "/usr/local/bin/codex.js".into(),
                "resume".into(),
                "019b-uuid".into()
            ]
        )
        .as_deref(),
        Some("019b-uuid")
    );
    assert_eq!(
        parse_session_from_argv(
            AgentKind::Claude,
            &["claude".into(), "--resume=uuid-1".into()]
        )
        .as_deref(),
        Some("uuid-1")
    );
    assert_eq!(
        parse_session_from_argv(
            AgentKind::Antigravity,
            &["agy".into(), "--conversation".into(), "conv-9".into()]
        )
        .as_deref(),
        Some("conv-9")
    );
    assert_eq!(
        parse_session_from_argv(
            AgentKind::Lx,
            &[
                "lx".into(),
                "chat".into(),
                "--session".into(),
                "ses_lx".into()
            ]
        )
        .as_deref(),
        Some("ses_lx")
    );
    // 无参标志后紧跟其他 option 时不得误将 option 当成 session_id。
    assert_eq!(
        parse_session_from_argv(
            AgentKind::Claude,
            &[
                "claude".into(),
                "--resume".into(),
                "--model".into(),
                "opus".into()
            ]
        ),
        None
    );
    assert_eq!(
        parse_session_from_argv(
            AgentKind::OpenCode,
            &["opencode".into(), "-s".into(), "--print-logs".into()]
        ),
        None
    );
    assert_eq!(
        parse_session_from_argv(
            AgentKind::Antigravity,
            &["agy".into(), "--conversation".into(), "--help".into()]
        ),
        None
    );
}

#[test]
fn discovery_reads_opencode_v2_and_v1_fallback() {
    let dir = temp_dir("opencode");
    let ws = dir.join("repo");
    std::fs::create_dir_all(&ws).expect("ws");
    let ws_canon = std::fs::canonicalize(&ws).expect("canon");

    // 1. session_v2 表：校验按 MAX(time_updated, time_viewed) 排序及单行标题折叠
    let db_v2 = dir.join("opencode_v2.db");
    {
        let conn = Connection::open(&db_v2).expect("open");
        conn.execute_batch(
            "CREATE TABLE session_v2 (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT,
                parent_id TEXT,
                time_updated INTEGER NOT NULL,
                time_archived INTEGER,
                time_viewed INTEGER
            );",
        )
        .expect("ddl");
        conn.execute(
            "INSERT INTO session_v2 VALUES ('ses_a', ?1, 'Alpha\nline2', NULL, 1000, NULL, 9000)",
            params![ws_canon.to_string_lossy().as_ref()],
        )
        .expect("row a");
        conn.execute(
            "INSERT INTO session_v2 VALUES ('ses_b', ?1, 'Beta', NULL, 3000, NULL, NULL)",
            params![ws_canon.to_string_lossy().as_ref()],
        )
        .expect("row b");
        // 子会话 / 归档 / 其他目录均应过滤掉
        conn.execute(
            "INSERT INTO session_v2 VALUES ('ses_child', ?1, 'Sub', 'ses_a', 5000, NULL, NULL)",
            params![ws_canon.to_string_lossy().as_ref()],
        )
        .expect("child");
        conn.execute(
            "INSERT INTO session_v2 VALUES ('ses_other', '/other/dir', 'Other', NULL, 5000, NULL, NULL)",
            [],
        )
        .expect("other");
    }
    let found = discover_opencode_sessions_at(&db_v2, &ws, 1);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].id, "ses_a",
        "time_viewed 更大的历史会话优先于 limit=1 截断"
    );
    assert_eq!(found[0].title.as_deref(), Some("Alpha line2"));
    assert_eq!(found[0].viewed_at_ms, Some(9000));

    // 2. 回退 session 表
    let db_v1 = dir.join("opencode_v1.db");
    {
        let conn = Connection::open(&db_v1).expect("open");
        conn.execute_batch(
            "CREATE TABLE session (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT NOT NULL,
                parent_id TEXT,
                time_updated INTEGER NOT NULL,
                time_archived INTEGER
            );",
        )
        .expect("ddl");
        conn.execute(
            "INSERT INTO session VALUES ('ses_v1', ?1, 'Legacy', NULL, 3000, NULL)",
            params![ws_canon.to_string_lossy().as_ref()],
        )
        .expect("row v1");
    }
    let found_v1 = discover_opencode_sessions_at(&db_v1, &ws, 10);
    assert_eq!(found_v1.len(), 1);
    assert_eq!(found_v1[0].id, "ses_v1");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discovery_reads_codex_claude_and_agy_fixtures() {
    let dir = temp_dir("multi-discovery");
    let ws = dir.join("project");
    std::fs::create_dir_all(&ws).expect("ws");
    let ws_canon = std::fs::canonicalize(&ws).expect("canon");
    let ws_str = ws_canon.to_string_lossy().into_owned();

    // 1. Codex (覆盖旧 user_message 以及真实 item_completed UserMessage / response_item，过滤系统上下文块)
    let codex_day = dir.join("codex/sessions/2026/11/28");
    std::fs::create_dir_all(&codex_day).expect("codex dir");
    std::fs::write(
        codex_day.join("rollout-1.jsonl"),
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"codex-1\",\"cwd\":\"{ws_str}\"}}}}\n"
        ),
    )
    .expect("codex rollout");
    std::fs::write(
        codex_day.join("rollout-2.jsonl"),
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"codex-2\",\"cwd\":\"{ws_str}\"}}}}\n\
             {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"# AGENTS.md instructions\"}}]}}}}\n\
             {{\"type\":\"event_msg\",\"payload\":{{\"type\":\"item_completed\",\"item\":{{\"type\":\"UserMessage\",\"content\":[{{\"type\":\"text\",\"text\":\"Implement session binding\"}}]}}}}}}\n"
        ),
    )
    .expect("codex rollout 2");
    let codex_hist = dir.join("codex/history.jsonl");
    std::fs::write(
        &codex_hist,
        "{\"session_id\":\"codex-1\",\"ts\":1795000000,\"text\":\"Fix auth bug\"}\n",
    )
    .expect("codex hist");
    let codex = discover_codex_sessions_at(&dir.join("codex/sessions"), Some(&codex_hist), &ws, 10);
    assert_eq!(codex.len(), 2);
    assert!(
        codex
            .iter()
            .any(|s| s.id == "codex-1" && s.title.as_deref() == Some("Fix auth bug"))
    );
    assert!(
        codex
            .iter()
            .any(|s| s.id == "codex-2" && s.title.as_deref() == Some("Implement session binding"))
    );

    // 2. Claude (PID file + projects jsonl + history)
    let claude_sessions = dir.join("claude/sessions");
    std::fs::create_dir_all(&claude_sessions).expect("claude pid dir");
    std::fs::write(
        claude_sessions.join("4242.json"),
        "{\"pid\":4242,\"sessionId\":\"claude-pid-1\"}",
    )
    .expect("pid json");
    assert_eq!(
        discover_claude_pid_session_at(&claude_sessions, 4242).as_deref(),
        Some("claude-pid-1")
    );
    let encoded = encode_claude_project_dir(&ws_canon);
    let claude_proj = dir.join("claude/projects").join(encoded);
    std::fs::create_dir_all(&claude_proj).expect("claude proj");
    std::fs::write(
        claude_proj.join("claude-s1.jsonl"),
        "{\"type\":\"summary\",\"summary\":\"Refactor sidebar\"}\n",
    )
    .expect("claude jsonl");
    let claude = discover_claude_sessions_at(&dir.join("claude/projects"), None, &ws, 10);
    assert_eq!(claude.len(), 1);
    assert_eq!(claude[0].id, "claude-s1");
    assert_eq!(claude[0].title.as_deref(), Some("Refactor sidebar"));

    // 3. Antigravity (agy)
    let agy_db = dir.join("agy/conversation_summaries.db");
    std::fs::create_dir_all(agy_db.parent().expect("parent")).expect("agy dir");
    {
        let conn = Connection::open(&agy_db).expect("open agy");
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (
                conversation_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                preview TEXT NOT NULL,
                last_modified_time TEXT NOT NULL,
                workspace_uris TEXT NOT NULL,
                parent_conversation_id TEXT NOT NULL
            );",
        )
        .expect("ddl");
        let uri_json =
            serde_json::to_string(&vec![format!("file://localhost{ws_str}")]).expect("json");
        conn.execute(
            "INSERT INTO conversation_summaries VALUES ('agy-1', 'Plan\nmigration', '', '2026-11-28 18:00:00+08:00', ?1, '')",
            params![uri_json],
        )
        .expect("agy row");
    }
    let agy = discover_agy_sessions_at(&agy_db, None, &ws, 10);
    assert_eq!(agy.len(), 1);
    assert_eq!(agy[0].id, "agy-1");
    assert_eq!(agy[0].title.as_deref(), Some("Plan migration"));
    assert_eq!(
        agy[0].updated_at_ms,
        crate::db::external_agents::parse_utc_datetime_ms("2026-11-28 10:00:00+00:00")
            .expect("utc")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn matcher_follows_session_switches_without_reverting_to_consumed_argv_or_crossing_panes() {
    let pane_a = PaneId::alloc();
    let pane_b = PaneId::alloc();
    let sessions = vec![
        AgentSessionSummary {
            id: "ses_alpha".into(),
            title: Some("Alpha task".into()),
            updated_at_ms: 1000,
            viewed_at_ms: Some(1500),
        },
        AgentSessionSummary {
            id: "ses_beta".into(),
            title: Some("Beta review".into()),
            updated_at_ms: 2000,
            viewed_at_ms: Some(2500),
        },
    ];
    let mut last_ts: Option<i64> = None;

    // 1. 首次启动带 argv `opencode -s ses_alpha` 锚定到 pane_a，并标记 argv 已消费。
    let panes = vec![PaneProbeInput {
        pane_id: pane_a,
        kind: AgentKind::OpenCode,
        pid: Some(101),
        argv: vec!["opencode".into(), "-s".into(), "ses_alpha".into()],
        osc_title: None,
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let updates = match_workspace_sessions(
        &panes,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut last_ts,
    );
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_alpha"));
    assert_eq!(
        updates[0].mark_argv_consumed,
        Some((101, "ses_alpha".to_string()))
    );

    // 2. 用户在同一个 opencode 进程内切到 Beta review（OSC 标题变化），
    //    尽管进程 argv 仍是 `-s ses_alpha`，必须跟随改绑为 `ses_beta` 而非被旧 argv 拉回！
    let panes_switched = vec![
        PaneProbeInput {
            pane_id: pane_a,
            kind: AgentKind::OpenCode,
            pid: Some(101),
            argv: vec!["opencode".into(), "-s".into(), "ses_alpha".into()],
            osc_title: Some("OC | Beta review".into()),
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: Some("ses_alpha".into()),
            current_title: Some("Alpha task".into()),
            manual: false,
            consumed_argv_session: Some((101, "ses_alpha".into())),
        },
        // 同工作区第二个窗格运行 Alpha task，双方互不串号。
        PaneProbeInput {
            pane_id: pane_b,
            kind: AgentKind::OpenCode,
            pid: Some(202),
            argv: vec!["opencode".into()],
            osc_title: Some("OC | Alpha task".into()),
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let updates2 = match_workspace_sessions(
        &panes_switched,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut last_ts,
    );
    assert_eq!(updates2.len(), 2);
    assert!(
        updates2
            .iter()
            .any(|u| u.pane_id == pane_a && u.session_id.as_deref() == Some("ses_beta"))
    );
    assert!(
        updates2
            .iter()
            .any(|u| u.pane_id == pane_b && u.session_id.as_deref() == Some("ses_alpha"))
    );
}

#[test]
fn matcher_does_not_blindly_bind_old_history_on_cold_start_and_tracks_new_activity() {
    let pane = PaneId::alloc();
    let old_sessions = vec![AgentSessionSummary {
        id: "old-1".into(),
        title: Some("Yesterday".into()),
        updated_at_ms: 1000,
        viewed_at_ms: None,
    }];
    let mut last_ts: Option<i64> = None;

    // 1. 冷启动空白 Codex（无 argv / 无 OSC 标题）：只记录基线 Some(1000)，不盲绑昨天旧会话。
    let idle_panes = vec![PaneProbeInput {
        pane_id: pane,
        kind: AgentKind::Codex,
        pid: Some(300),
        argv: vec!["codex".into()],
        osc_title: None,
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    assert!(
        match_workspace_sessions(
            &idle_panes,
            &old_sessions,
            &HashMap::new(),
            &HashSet::new(),
            &mut last_ts
        )
        .is_empty()
    );
    assert_eq!(last_ts, Some(1000));

    // 2. 用户发消息使该窗格进入 Working 并产生新会话（ts=2000 > 1000）：立即绑定到新会话。
    let working_panes = vec![PaneProbeInput {
        is_working: true,
        ..idle_panes[0].clone()
    }];
    let next_sessions = vec![
        AgentSessionSummary {
            id: "new-2".into(),
            title: Some("Today task".into()),
            updated_at_ms: 2000,
            viewed_at_ms: None,
        },
        old_sessions[0].clone(),
    ];
    let updates = match_workspace_sessions(
        &working_panes,
        &next_sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut last_ts,
    );
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id.as_deref(), Some("new-2"));
    assert_eq!(last_ts, Some(2000));

    // 3. 空目录初始化为 Some(0) 后，用户在该窗格发消息（Working）产生第一条会话（ts=500）立即绑定。
    let mut empty_ts: Option<i64> = None;
    assert!(
        match_workspace_sessions(
            &idle_panes,
            &[],
            &HashMap::new(),
            &HashSet::new(),
            &mut empty_ts
        )
        .is_empty()
    );
    assert_eq!(empty_ts, Some(0));
    let first_updates = match_workspace_sessions(
        &working_panes,
        &old_sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut empty_ts,
    );
    assert_eq!(first_updates.len(), 1);
    assert_eq!(first_updates[0].session_id.as_deref(), Some("old-1"));
}

#[test]
fn matcher_protects_manual_binding_freezes_multi_working_and_prefers_exact_title() {
    let pane_a = PaneId::alloc();
    let pane_b = PaneId::alloc();

    // 1. manual=true 的窗格不被 Level 3 覆盖；多路同时 working 时保持不动且不吞掉时间戳。
    let mut ts = Some(1000);
    let sessions = vec![AgentSessionSummary {
        id: "new-1".into(),
        title: Some("New activity".into()),
        updated_at_ms: 2000,
        viewed_at_ms: None,
    }];
    let manual_panes = vec![PaneProbeInput {
        pane_id: pane_a,
        kind: AgentKind::Codex,
        pid: Some(10),
        argv: vec!["codex".into()],
        osc_title: None,
        osc_reset_to_default: false,
        is_focused: true,
        is_working: true,
        was_working_since_sync: true,
        current_session_id: Some("manual-ses".into()),
        current_title: Some("Manual".into()),
        manual: true,
        consumed_argv_session: None,
    }];
    assert!(
        match_workspace_sessions(
            &manual_panes,
            &sessions,
            &HashMap::new(),
            &HashSet::new(),
            &mut ts
        )
        .is_empty()
    );

    let mut ts2 = Some(1000);
    let dual_working = vec![
        PaneProbeInput {
            pane_id: pane_a,
            kind: AgentKind::Codex,
            pid: Some(10),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: true,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_b,
            kind: AgentKind::Codex,
            pid: Some(20),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: true,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    assert!(
        match_workspace_sessions(
            &dual_working,
            &sessions,
            &HashMap::new(),
            &HashSet::new(),
            &mut ts2
        )
        .is_empty()
    );
    assert_eq!(ts2, Some(1000), "多路并发歧义不得吞掉时间戳");

    // 2. 精确标题优先于更新的前缀匹配。
    let mut ts3 = Some(2000);
    let title_sessions = vec![
        AgentSessionSummary {
            id: "ses_prefix_newer".into(),
            title: Some("Refactor sidebar tests".into()),
            updated_at_ms: 3000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_exact_older".into(),
            title: Some("Refactor sidebar".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
    ];
    let title_panes = vec![PaneProbeInput {
        pane_id: pane_a,
        kind: AgentKind::OpenCode,
        pid: Some(30),
        argv: vec!["opencode".into()],
        osc_title: Some("OC | Refactor sidebar".into()),
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let matched = match_workspace_sessions(
        &title_panes,
        &title_sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts3,
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].session_id.as_deref(), Some("ses_exact_older"));
}

#[test]
fn matcher_level3_handles_zero_or_multiple_focused_idle_panes_without_panicking() {
    let pane_a = PaneId::alloc();
    let pane_b = PaneId::alloc();
    let pane_c = PaneId::alloc();
    let sessions = vec![
        AgentSessionSummary {
            id: "ses_bound".into(),
            title: Some("Bound task".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_new".into(),
            title: Some("New long task".into()),
            updated_at_ms: 2000,
            viewed_at_ms: None,
        },
    ];

    // 1. 复现线上崩溃：同工作区 3 个 OpenCode 窗格，其中 1 个已由 Level 2 解析，
    //    其余 2 个未绑定且均未 working、均未 focused（例如焦点在其他窗格/标签页）。
    let mut ts_zero_focused = Some(1000);
    let panes_zero_focused = vec![
        PaneProbeInput {
            pane_id: pane_a,
            kind: AgentKind::OpenCode,
            pid: Some(101),
            argv: vec!["opencode".into()],
            osc_title: Some("OC | Bound task".into()),
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: Some("ses_bound".into()),
            current_title: Some("Bound task".into()),
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_b,
            kind: AgentKind::OpenCode,
            pid: Some(102),
            argv: vec!["opencode".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_c,
            kind: AgentKind::OpenCode,
            pid: Some(103),
            argv: vec!["opencode".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let updates = match_workspace_sessions(
        &panes_zero_focused,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts_zero_focused,
    );
    assert!(updates.is_empty(), "全部空闲窗格时不得盲绑");
    assert_eq!(ts_zero_focused, Some(2000), "无法唯一归属时照常推进时间戳");

    // 2. 即使 2 个未绑定空闲窗格中恰有 1 个聚焦，只要从未 Working 也绝不经 Level 3 偷绑。
    let mut ts_one_focused = Some(1000);
    let panes_one_focused = vec![
        PaneProbeInput {
            pane_id: pane_b,
            kind: AgentKind::OpenCode,
            pid: Some(102),
            argv: vec!["opencode".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_c,
            kind: AgentKind::OpenCode,
            pid: Some(103),
            argv: vec!["opencode".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let updates_one = match_workspace_sessions(
        &panes_one_focused,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts_one_focused,
    );
    assert!(updates_one.is_empty(), "空闲聚焦新窗格绝不经 Level 3 盲绑");
    assert_eq!(ts_one_focused, Some(2000));

    // 3. 防御性多焦点：2 个未绑定空闲窗格均标记 focused，不 panic、不歧义绑定且推进时间戳。
    let mut ts_multi_focused = Some(1000);
    let panes_multi_focused = vec![
        PaneProbeInput {
            pane_id: pane_b,
            kind: AgentKind::OpenCode,
            pid: Some(102),
            argv: vec!["opencode".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_c,
            kind: AgentKind::OpenCode,
            pid: Some(103),
            argv: vec!["opencode".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let updates_multi = match_workspace_sessions(
        &panes_multi_focused,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts_multi_focused,
    );
    assert!(updates_multi.is_empty());
    assert_eq!(ts_multi_focused, Some(2000));
}

#[test]
fn matcher_lx_disables_osc_title_and_level3_heuristics_allowing_only_explicit_argv() {
    let pane_t2 = PaneId::alloc();
    let pane_argv = PaneId::alloc();
    let sessions = vec![AgentSessionSummary {
        id: "ses_lx_active".into(),
        title: Some("Analyze project agents".into()),
        updated_at_ms: 5000,
        viewed_at_ms: None,
    }];

    // 场景 1 & 2：同工作区 T1 已绑定 ses_lx_active（经 pre_claimed 传入或即使未传入），
    // 新建空白 Lx 窗格 T2（聚焦、空闲、哪怕 OSC 标题偶然一致且时间戳递增）绝不走 Level 2/3。
    let mut last_ts = Some(1000);
    let pre_claimed = HashSet::from(["ses_lx_active".to_string()]);
    let blank_lx = vec![PaneProbeInput {
        pane_id: pane_t2,
        kind: AgentKind::Lx,
        pid: Some(501),
        argv: vec!["lx".into(), "chat".into()],
        osc_title: Some("lx · Analyze project agents".into()),
        osc_reset_to_default: false,
        is_focused: true,
        is_working: true,
        was_working_since_sync: true,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let updates_with_claimed = match_workspace_sessions(
        &blank_lx,
        &sessions,
        &HashMap::new(),
        &pre_claimed,
        &mut last_ts,
    );
    assert!(
        updates_with_claimed.is_empty(),
        "空白 Lx 绝不复用已占用会话"
    );
    assert_eq!(last_ts, Some(1000), "Lx 不得污染时间戳基线");

    // 即使 pre_claimed 为空，空白 Lx 仍禁用 Level 2 OSC 标题与 Level 3 时间增量。
    let updates_unclaimed = match_workspace_sessions(
        &blank_lx,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut last_ts,
    );
    assert!(
        updates_unclaimed.is_empty(),
        "空白 Lx 禁用 Level 2/3，不得按标题或时间戳绑定"
    );
    assert_eq!(last_ts, Some(1000));

    // 仅当 Lx 显式携带未消费 `--session` argv 时，允许经 Level 1 锚定。
    let argv_lx = vec![PaneProbeInput {
        pane_id: pane_argv,
        kind: AgentKind::Lx,
        pid: Some(502),
        argv: vec![
            "lx".into(),
            "chat".into(),
            "--session".into(),
            "ses_lx_active".into(),
        ],
        osc_title: None,
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let argv_updates = match_workspace_sessions(
        &argv_lx,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut last_ts,
    );
    assert_eq!(argv_updates.len(), 1);
    assert_eq!(argv_updates[0].pane_id, pane_argv);
    assert_eq!(argv_updates[0].session_id.as_deref(), Some("ses_lx_active"));
    assert_eq!(
        argv_updates[0].mark_argv_consumed,
        Some((502, "ses_lx_active".to_string()))
    );
}

#[test]
fn matcher_external_idle_new_pane_never_steals_from_working_or_external_activity() {
    let pane_working = PaneId::alloc();
    let pane_new_idle = PaneId::alloc();

    // 场景 3：T1（Codex 已绑定旧会话、正在 Working 切到新会话）+ T2（新建、未绑定、空闲、聚焦）。
    // 活跃新会话必须归属 T1，绝不被空闲的 T2 抢走。
    let mut ts = Some(1000);
    let sessions = vec![
        AgentSessionSummary {
            id: "codex_old".into(),
            title: Some("Old session".into()),
            updated_at_ms: 900,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "codex_new".into(),
            title: Some("Switched session".into()),
            updated_at_ms: 2500,
            viewed_at_ms: None,
        },
    ];
    let panes = vec![
        PaneProbeInput {
            pane_id: pane_working,
            kind: AgentKind::Codex,
            pid: Some(601),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: true,
            was_working_since_sync: true,
            current_session_id: Some("codex_old".into()),
            current_title: Some("Old session".into()),
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_new_idle,
            kind: AgentKind::Codex,
            pid: Some(602),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let pre_claimed = HashSet::from(["codex_old".to_string()]);
    let updates =
        match_workspace_sessions(&panes, &sessions, &HashMap::new(), &pre_claimed, &mut ts);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].pane_id, pane_working);
    assert_eq!(updates[0].session_id.as_deref(), Some("codex_new"));
    assert_eq!(ts, Some(2500));

    // 场景 4：工作区仅有 1 个刚新建的空闲 OpenCode 窗格，外部终端更新了同目录会话：
    // 因该窗格从未 Working，必须保持未绑定并推进时间戳。
    let mut ts_single = Some(1000);
    let single_idle = vec![PaneProbeInput {
        pane_id: pane_new_idle,
        kind: AgentKind::OpenCode,
        pid: Some(603),
        argv: vec!["opencode".into()],
        osc_title: None,
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let external_sessions = vec![AgentSessionSummary {
        id: "ext_ses".into(),
        title: Some("External terminal task".into()),
        updated_at_ms: 3000,
        viewed_at_ms: None,
    }];
    let single_updates = match_workspace_sessions(
        &single_idle,
        &external_sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts_single,
    );
    assert!(
        single_updates.is_empty(),
        "单一空闲新窗格绝不吸走外部终端活跃会话"
    );
    assert_eq!(ts_single, Some(3000));
}

#[test]
fn matcher_external_short_turn_via_was_working_since_sync_and_pre_claimed_protection() {
    let pane_short = PaneId::alloc();
    let pane_idle = PaneId::alloc();
    let pane_other = PaneId::alloc();

    // 场景 5a：短轮次（<1.5s Working -> Idle）窗格 `was_working_since_sync = true` 且唯一时可归属新会话，
    // 即便同工作区另有聚焦的空闲新窗格也不干扰。
    let mut ts = Some(1000);
    let sessions = vec![AgentSessionSummary {
        id: "ses_short_turn".into(),
        title: Some("Quick answer".into()),
        updated_at_ms: 2000,
        viewed_at_ms: None,
    }];
    let panes = vec![
        PaneProbeInput {
            pane_id: pane_short,
            kind: AgentKind::Codex,
            pid: Some(701),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_idle,
            kind: AgentKind::Codex,
            pid: Some(702),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let updates =
        match_workspace_sessions(&panes, &sessions, &HashMap::new(), &HashSet::new(), &mut ts);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].pane_id, pane_short);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_short_turn"));
    assert_eq!(ts, Some(2000));

    // 场景 5b：两个窗格同时在刚过去周期内工作过（短轮次并发歧义），不得盲绑且推进时间戳。
    let mut ts_ambiguous = Some(1000);
    let both_recent = vec![
        PaneProbeInput {
            pane_id: pane_short,
            kind: AgentKind::Codex,
            pid: Some(701),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_other,
            kind: AgentKind::Codex,
            pid: Some(703),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let ambiguous_updates = match_workspace_sessions(
        &both_recent,
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts_ambiguous,
    );
    assert!(ambiguous_updates.is_empty());
    assert_eq!(ts_ambiguous, Some(2000));

    // 场景 6：已退出保留窗格绑定着 S1（通过 pre_claimed 传入），新建同类型活跃窗格绝不复用 S1，
    // 无论是经 Level 2 OSC 标题还是 Level 3 时间增量均被严格拦截。
    let mut ts_claimed = Some(1000);
    let pre_claimed = HashSet::from(["ses_retained".to_string()]);
    let retained_sessions = vec![AgentSessionSummary {
        id: "ses_retained".into(),
        title: Some("Retained exited session".into()),
        updated_at_ms: 4000,
        viewed_at_ms: None,
    }];
    let new_pane = vec![PaneProbeInput {
        pane_id: pane_idle,
        kind: AgentKind::OpenCode,
        pid: Some(704),
        argv: vec!["opencode".into()],
        osc_title: Some("OC | Retained exited session".into()),
        osc_reset_to_default: false,
        is_focused: true,
        is_working: true,
        was_working_since_sync: true,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let claimed_updates = match_workspace_sessions(
        &new_pane,
        &retained_sessions,
        &HashMap::new(),
        &pre_claimed,
        &mut ts_claimed,
    );
    assert!(
        claimed_updates.is_empty(),
        "pre_claimed 保护已退出保留窗格的会话不被新建窗格抢占"
    );
    assert_eq!(ts_claimed, Some(4000));
}

#[test]
fn matcher_level3_blocks_when_recent_working_competes_with_current_working() {
    let pane_a = PaneId::alloc();
    let pane_b = PaneId::alloc();
    let sessions = vec![AgentSessionSummary {
        id: "ses_from_a".into(),
        title: None,
        updated_at_ms: 2000,
        viewed_at_ms: None,
    }];
    let panes = vec![
        PaneProbeInput {
            pane_id: pane_a,
            kind: AgentKind::Codex,
            pid: Some(801),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_b,
            kind: AgentKind::Codex,
            pid: Some(802),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: true,
            is_working: true,
            was_working_since_sync: true,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let mut ts = Some(1000);
    let updates =
        match_workspace_sessions(&panes, &sessions, &HashMap::new(), &HashSet::new(), &mut ts);
    assert!(
        updates.is_empty(),
        "同期存在刚结束工作的窗格与正在工作的窗格时必须拒绝 Level 3 归属"
    );
    assert_eq!(
        ts,
        Some(1000),
        "存在正在工作的并发歧义时不得提前消费 last_seen_activity_ts"
    );
}

#[test]
fn matcher_refreshes_async_title_for_bound_idle_and_manual_external_panes() {
    let pane_idle = PaneId::alloc();
    let pane_manual = PaneId::alloc();
    let pane_lx = PaneId::alloc();
    let sessions = vec![
        AgentSessionSummary {
            id: "ses_idle_1".into(),
            title: Some("Async Generated Title".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_manual_2".into(),
            title: Some("Manual Updated Title".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_lx_3".into(),
            title: Some("Should Not Touch Lx".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
    ];
    let panes = vec![
        PaneProbeInput {
            pane_id: pane_idle,
            kind: AgentKind::Codex,
            pid: Some(901),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: Some("ses_idle_1".into()),
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_manual,
            kind: AgentKind::Codex,
            pid: Some(902),
            argv: vec!["codex".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: Some("ses_manual_2".into()),
            current_title: Some("Old Title".into()),
            manual: true,
            consumed_argv_session: None,
        },
        PaneProbeInput {
            pane_id: pane_lx,
            kind: AgentKind::Lx,
            pid: Some(903),
            argv: vec!["lx".into()],
            osc_title: None,
            osc_reset_to_default: false,
            is_focused: false,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: Some("ses_lx_3".into()),
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        },
    ];
    let mut ts = Some(1000);
    let updates =
        match_workspace_sessions(&panes, &sessions, &HashMap::new(), &HashSet::new(), &mut ts);
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0].pane_id, pane_idle);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_idle_1"));
    assert_eq!(updates[0].title.as_deref(), Some("Async Generated Title"));
    assert_eq!(updates[1].pane_id, pane_manual);
    assert_eq!(updates[1].session_id.as_deref(), Some("ses_manual_2"));
    assert_eq!(updates[1].title.as_deref(), Some("Manual Updated Title"));
}

#[test]
fn matcher_level2_prefers_available_candidate_over_claimed_exact_match() {
    let pane = PaneId::alloc();
    let sessions = vec![
        AgentSessionSummary {
            id: "ses_claimed_exact".into(),
            title: Some("Refactor auth".into()),
            updated_at_ms: 3000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_available_prefix".into(),
            title: Some("Refactor auth middleware cleanup".into()),
            updated_at_ms: 2000,
            viewed_at_ms: None,
        },
    ];
    let panes = vec![PaneProbeInput {
        pane_id: pane,
        kind: AgentKind::OpenCode,
        pid: Some(950),
        argv: vec!["opencode".into()],
        osc_title: Some("OC | Refactor auth".into()),
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let pre_claimed = HashSet::from(["ses_claimed_exact".to_string()]);
    let mut ts = Some(3000);
    let updates =
        match_workspace_sessions(&panes, &sessions, &HashMap::new(), &pre_claimed, &mut ts);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].pane_id, pane);
    assert_eq!(
        updates[0].session_id.as_deref(),
        Some("ses_available_prefix")
    );
}

#[test]
fn matcher_level2_matches_opencode_ellipsis_truncated_osc_title() {
    let pane = PaneId::alloc();
    let sessions = vec![AgentSessionSummary {
        id: "ses_long".into(),
        title: Some("UI input highlight, todo time, and agent fuzzy search".into()),
        updated_at_ms: 4000,
        viewed_at_ms: Some(4001),
    }];
    // OpenCode 标题超过 40 字符会截断为前 37 字符 + `…`（或 ASCII `...`）。
    for osc in [
        "OC | UI input highlight, todo time, and ag…",
        "OC | UI input highlight, todo time, and ag...",
    ] {
        let panes = vec![PaneProbeInput {
            pane_id: pane,
            kind: AgentKind::OpenCode,
            pid: Some(960),
            argv: vec!["opencode".into()],
            osc_title: Some(osc.into()),
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        }];
        let mut ts = Some(4001);
        let updates =
            match_workspace_sessions(&panes, &sessions, &HashMap::new(), &HashSet::new(), &mut ts);
        assert_eq!(updates.len(), 1, "expected match for osc title: {osc}");
        assert_eq!(updates[0].session_id.as_deref(), Some("ses_long"));
    }
}

#[test]
fn matcher_level2_respects_literal_db_ellipsis_and_handles_cjk_truncated_osc() {
    let pane = PaneId::alloc();
    // 1. 数据库标题自身以 `...` 结尾时，不得因剥离数据库 `...` 而误匹配另一条标题。
    let sessions = vec![AgentSessionSummary {
        id: "ses_literal_dots".into(),
        title: Some("Project setup...".into()),
        updated_at_ms: 1000,
        viewed_at_ms: None,
    }];
    let panes = vec![PaneProbeInput {
        pane_id: pane,
        kind: AgentKind::OpenCode,
        pid: Some(961),
        argv: vec!["opencode".into()],
        osc_title: Some("OC | Project setup v2".into()),
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let mut ts = Some(1000);
    let updates =
        match_workspace_sessions(&panes, &sessions, &HashMap::new(), &HashSet::new(), &mut ts);
    assert!(
        updates.is_empty(),
        "literal trailing `...` in DB title must not false-match another title"
    );

    // 2. 带截断省略号的 CJK 标题（7 个汉字 = 14 显示列）可匹配完整标题，且去省略号精确相等优先于更长前缀。
    let cjk_sessions = vec![
        AgentSessionSummary {
            id: "ses_cjk_longer".into(),
            title: Some("修复输入框高亮显示与待办滚动".into()),
            updated_at_ms: 3000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_cjk_exact_prefix".into(),
            title: Some("修复输入框高亮显示".into()),
            updated_at_ms: 2000,
            viewed_at_ms: None,
        },
    ];
    let cjk_panes = vec![PaneProbeInput {
        pane_id: pane,
        kind: AgentKind::OpenCode,
        pid: Some(962),
        argv: vec!["opencode".into()],
        osc_title: Some("OC | 修复输入框高亮显示…".into()),
        osc_reset_to_default: false,
        is_focused: true,
        is_working: false,
        was_working_since_sync: false,
        current_session_id: None,
        current_title: None,
        manual: false,
        consumed_argv_session: None,
    }];
    let mut ts2 = Some(3000);
    let updates2 = match_workspace_sessions(
        &cjk_panes,
        &cjk_sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts2,
    );
    assert_eq!(updates2.len(), 1);
    assert_eq!(
        updates2[0].session_id.as_deref(),
        Some("ses_cjk_exact_prefix")
    );
}

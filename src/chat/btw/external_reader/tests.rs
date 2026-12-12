use std::fs;
use std::path::PathBuf;

use rusqlite::Connection;

use super::*;
use crate::chat::btw::build_external_btw_reference;

fn temp_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-ext-btw-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    fs::create_dir_all(&dir).expect("create temp home");
    dir
}

#[test]
fn reads_claude_and_codex_native_jsonl_and_builds_budgeted_xml() {
    let home = temp_home("claude-codex");

    // Claude fixture
    let claude_dir = home.join(".claude/projects/demo-proj");
    fs::create_dir_all(&claude_dir).expect("claude dir");
    fs::write(
        claude_dir.join("ses_claude_1.jsonl"),
        concat!(
            r#"{"type":"user","message":{"content":"Why edit router.rs?"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Because handler delegates auth."}]}}"#,
            "\n"
        ),
    )
    .expect("write claude jsonl");

    let claude_ctx = load_external_context_with_home(
        AgentKind::Claude,
        Some("ses_claude_1"),
        Some("fallback term"),
        Some(&home),
    );
    assert_eq!(claude_ctx.origin, ContextOrigin::Native);
    assert_eq!(claude_ctx.messages.len(), 2);
    assert_eq!(claude_ctx.messages[0].role, "user");
    assert_eq!(claude_ctx.messages[1].text, "Because handler delegates auth.");

    // Codex fixture
    let codex_dir = home.join(".codex/sessions/2026/12/12");
    fs::create_dir_all(&codex_dir).expect("codex dir");
    fs::write(
        codex_dir.join("rollout-2026-12-12-codex_99.jsonl"),
        concat!(
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Check v51 migration"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"text":"Migration adds two tables."}]}}"#,
            "\n"
        ),
    )
    .expect("write codex jsonl");

    let codex_ctx = load_external_context_with_home(
        AgentKind::Codex,
        Some("codex_99"),
        None,
        Some(&home),
    );
    assert_eq!(codex_ctx.origin, ContextOrigin::Native);
    assert_eq!(codex_ctx.messages.len(), 2);

    let xml = build_external_btw_reference(&claude_ctx, &[], Some(128_000), 1024);
    assert!(xml.contains("<external-agent-context agent=\"claude\""));
    assert!(xml.contains("Why edit router.rs?"));
    assert!(xml.contains("</external-agent-context>"));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn reads_opencode_sqlite_and_falls_back_to_terminal_and_workspace() {
    let home = temp_home("opencode-fallback");
    let oc_dir = home.join(".local/share/opencode");
    fs::create_dir_all(&oc_dir).expect("oc dir");
    let db_path = oc_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open oc db");
    conn.execute_batch(
        "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT, time_created INTEGER);
         CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, data TEXT);
         INSERT INTO message VALUES ('m1', 'ses_oc', '{\"role\":\"user\"}', 100);
         INSERT INTO part VALUES ('p1', 'm1', '{\"text\":\"Explain layout.rs\"}');",
    )
    .expect("seed oc db");
    drop(conn);

    let oc_ctx =
        load_external_context_with_home(AgentKind::OpenCode, Some("ses_oc"), None, Some(&home));
    assert_eq!(oc_ctx.origin, ContextOrigin::Native);
    assert_eq!(oc_ctx.messages.len(), 1);
    assert_eq!(oc_ctx.messages[0].text, "Explain layout.rs");

    // 缺失原生会话时降级到终端快照。
    let term_ctx = load_external_context_with_home(
        AgentKind::Claude,
        Some("missing"),
        Some("line1\nline2"),
        Some(&home),
    );
    assert_eq!(term_ctx.origin, ContextOrigin::Terminal);
    assert_eq!(term_ctx.terminal_tail.as_deref(), Some("line1\nline2"));

    // 终端也为空时降级到工作区。
    let ws_ctx = load_external_context_with_home(AgentKind::Claude, None, None, Some(&home));
    assert_eq!(ws_ctx.origin, ContextOrigin::Workspace);

    let _ = fs::remove_dir_all(&home);
}

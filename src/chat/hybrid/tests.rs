//! `chat::hybrid` 领域模型、适配器探测、严格 JSON Schema 与参数校验单测。

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::chat::agent::WaitMode;
use crate::chat::tools::ToolDecl;

use super::*;

fn has_cjk(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x3000..=0x303F
                | 0x3040..=0x30FF
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0xFF00..=0xFFEF
        )
    })
}

fn assert_english_only(text: &str, context: &str) {
    assert!(!text.trim().is_empty(), "{context} must not be empty");
    assert!(!has_cjk(text), "{context} must not contain CJK: {text}");
}

#[test]
fn constants_and_error_codes_are_stable() {
    assert_eq!(HYBRID_TOOL_NAME, "hybrid_agent");
    assert_eq!(MAX_CONCURRENT_EXTERNAL_AGENTS, 4);
    assert_eq!(DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS, 30_000);
    assert_eq!(MAX_EXTERNAL_WAIT_TIMEOUT_MS, 300_000);
    assert_eq!(MAX_EXTERNAL_WAIT_TARGETS, 16);
    assert_eq!(MAX_EXTERNAL_TITLE_CHARS, 120);
    assert_eq!(MAX_EXTERNAL_TASK_CHARS, 64_000);
    assert_eq!(MAX_EXTERNAL_REPORT_CHARS, 24_000);

    for code in [
        ERR_UNAVAILABLE,
        ERR_UNKNOWN_PROVIDER,
        ERR_NOT_INSTALLED,
        ERR_LIMIT_REACHED,
        ERR_NOT_FOUND,
        ERR_NOT_ACTIVE,
        ERR_BUSY,
        ERR_ACP_PROTOCOL,
        ERR_UNKNOWN_MODEL,
    ] {
        assert!(!code.is_empty());
        assert!(code.is_ascii(), "{code} must be ASCII");
        assert!(!has_cjk(code));
    }
}

#[test]
fn external_agent_status_roundtrips_and_flags() {
    let cases = [
        (ExternalAgentStatus::Running, "running", true, true),
        (ExternalAgentStatus::Idle, "idle", true, false),
        (ExternalAgentStatus::Completed, "completed", false, false),
        (ExternalAgentStatus::Failed, "failed", false, false),
        (
            ExternalAgentStatus::Interrupted,
            "interrupted",
            false,
            false,
        ),
        (ExternalAgentStatus::Cancelled, "cancelled", false, false),
    ];
    for (status, raw, active, running) in cases {
        assert_eq!(status.as_str(), raw);
        assert_eq!(ExternalAgentStatus::parse(raw), Some(status));
        assert_eq!(
            ExternalAgentStatus::parse(&format!("  {raw}  ")),
            Some(status)
        );
        assert_eq!(status.is_active(), active);
        assert_eq!(status.is_running(), running);

        let serialized = serde_json::to_value(status).expect("serialize status");
        assert_eq!(serialized, Value::String(raw.to_string()));
        let deserialized: ExternalAgentStatus =
            serde_json::from_value(serialized).expect("deserialize status");
        assert_eq!(deserialized, status);
    }
    assert_eq!(ExternalAgentStatus::parse(""), None);
    assert_eq!(ExternalAgentStatus::parse("Running"), None);
    assert_eq!(ExternalAgentStatus::parse("unknown"), None);
}

#[test]
fn transcript_items_serde_roundtrip() {
    let items = vec![
        ExternalTranscriptItem::User {
            text: "inspect src/lib.rs".into(),
        },
        ExternalTranscriptItem::Thought {
            text: "checking exports".into(),
            started_at_ms: Some(1_000),
            ended_at_ms: Some(2_100),
        },
        ExternalTranscriptItem::Text {
            text: "Found all modules.".into(),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "call_1".into(),
            title: "read src/lib.rs".into(),
            kind: Some("read".into()),
            status: "completed".into(),
            output: Some("ok".into()),
        },
        ExternalTranscriptItem::Notice {
            text: "Permission approved once".into(),
        },
    ];
    let json = serde_json::to_value(&items).expect("serialize transcript");
    assert_eq!(json[0]["kind"], "user");
    assert_eq!(json[1]["kind"], "thought");
    assert_eq!(json[2]["kind"], "text");
    assert_eq!(json[3]["kind"], "tool_call");
    assert_eq!(json[4]["kind"], "notice");
    let decoded: Vec<ExternalTranscriptItem> =
        serde_json::from_value(json).expect("deserialize transcript");
    assert_eq!(decoded, items);

    // 旧库 JSON 缺少 started_at_ms / ended_at_ms 时仍可反序列化。
    let legacy = serde_json::json!({ "kind": "thought", "text": "legacy thought" });
    let legacy_decoded: ExternalTranscriptItem =
        serde_json::from_value(legacy).expect("deserialize legacy thought");
    assert_eq!(
        legacy_decoded,
        ExternalTranscriptItem::Thought {
            text: "legacy thought".into(),
            started_at_ms: None,
            ended_at_ms: None,
        }
    );
}

#[test]
fn truncate_report_respects_char_boundaries_and_limit() {
    let short = "hello 世界 🚀";
    assert_eq!(truncate_report(short), short);

    let exact = "a".repeat(MAX_EXTERNAL_REPORT_CHARS);
    assert_eq!(truncate_report(&exact), exact);

    let multi_byte = "🎉".repeat(MAX_EXTERNAL_REPORT_CHARS + 50);
    let truncated = truncate_report(&multi_byte);
    assert!(truncated.chars().count() <= MAX_EXTERNAL_REPORT_CHARS);
    assert!(truncated.ends_with("\n[truncated]"));
    assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());
}

#[test]
fn hybrid_schema_is_strict_and_all_english() {
    let spec = hybrid_agent_spec();
    assert_eq!(spec.name, HYBRID_TOOL_NAME);
    assert_english_only(spec.description, "hybrid_agent description");

    let params = spec.parameters();
    assert_eq!(params["type"], "object");
    assert_eq!(params["additionalProperties"], false);
    assert_eq!(params["required"], json!(["action"]));

    let props = params["properties"].as_object().expect("properties object");
    assert_eq!(
        props["action"]["enum"],
        json!([
            "spawn",
            "send",
            "wait",
            "interrupt",
            "resume",
            "close",
            "set_model",
            "list"
        ])
    );
    assert_eq!(props["targets"]["maxItems"], MAX_EXTERNAL_WAIT_TARGETS);
    assert_eq!(props["title"]["maxLength"], MAX_EXTERNAL_TITLE_CHARS);
    assert_eq!(props["task"]["maxLength"], MAX_EXTERNAL_TASK_CHARS);
    assert_eq!(props["message"]["maxLength"], MAX_EXTERNAL_TASK_CHARS);
    assert_eq!(props["wait_for"]["enum"], json!(["all", "any"]));
    assert_eq!(props["wait_for"]["default"], "all");
    assert_eq!(props["timeout_ms"]["minimum"], 1000);
    assert_eq!(props["timeout_ms"]["maximum"], MAX_EXTERNAL_WAIT_TIMEOUT_MS);
    assert_eq!(
        props["timeout_ms"]["default"],
        DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS
    );

    for (key, prop) in props {
        let desc = prop["description"]
            .as_str()
            .unwrap_or_else(|| panic!("missing description for {key}"));
        assert_english_only(desc, &format!("property `{key}` description"));
    }
}

#[test]
fn adapters_discover_catalog_and_enrich_tool_decl() {
    assert_eq!(EXTERNAL_AGENT_SPECS.len(), 4);
    let ids: Vec<&str> = EXTERNAL_AGENT_SPECS.iter().map(|s| s.id).collect();
    assert_eq!(ids, vec!["opencode", "codex", "claude", "agy"]);

    for spec in EXTERNAL_AGENT_SPECS {
        assert!(!spec.acp_launch_names.is_empty());
        assert!(spec.supports_load_session);
        assert_english_only(spec.display_name, "display_name");
        assert_english_only(spec.description, "spec description");
    }

    assert_eq!(find_spec("opencode").map(|s| s.id), Some("opencode"));
    assert_eq!(find_spec("  OpenCode ").map(|s| s.id), Some("opencode"));
    assert_eq!(find_spec("codex").map(|s| s.id), Some("codex"));
    assert_eq!(find_spec("claude").map(|s| s.id), Some("claude"));
    assert_eq!(find_spec("AGY").map(|s| s.id), Some("agy"));
    assert!(find_spec("").is_none());
    assert!(find_spec("nonexistent").is_none());

    // 模拟场景：opencode 与 codex CLI 在 PATH，但仅安装了 opencode 与 claude-agent-acp。
    let mixed_catalog = discover_catalog_with(|names| {
        if names.contains(&"opencode") {
            Some((
                "opencode2".to_string(),
                PathBuf::from("/mock/bin/opencode2"),
            ))
        } else if names.contains(&"codex") {
            Some(("codex".to_string(), PathBuf::from("/mock/bin/codex")))
        } else if names.contains(&"claude-agent-acp") {
            Some((
                "claude-agent-acp".to_string(),
                PathBuf::from("/mock/bin/claude-agent-acp"),
            ))
        } else {
            None
        }
    });
    assert_eq!(mixed_catalog.len(), 4);
    let by_id = |id: &str| {
        mixed_catalog
            .iter()
            .find(|e| e.id == id)
            .expect("catalog entry")
    };
    let oc = by_id("opencode");
    assert!(oc.installed && oc.cli_installed && !oc.requires_adapter);
    assert_eq!(oc.command.as_deref(), Some("opencode2"));
    assert_eq!(
        oc.binary_path.as_deref(),
        Some(std::path::Path::new("/mock/bin/opencode2"))
    );

    let codex = by_id("codex");
    assert!(codex.cli_installed, "codex CLI 已安装");
    assert!(
        !codex.installed,
        "缺少 codex-acp 时 ACP 未就绪，不隐式走 npx"
    );
    assert!(codex.requires_adapter);

    let claude = by_id("claude");
    assert!(!claude.cli_installed);
    assert!(claude.installed && claude.requires_adapter);

    let agy = by_id("agy");
    assert!(!agy.cli_installed && !agy.installed && !agy.requires_adapter);

    let missing_catalog = discover_catalog_with(|_| None);
    assert_eq!(missing_catalog.len(), 4);
    assert!(
        missing_catalog
            .iter()
            .all(|e| !e.installed && e.command.is_none() && e.binary_path.is_none())
    );

    // `enrich_hybrid_tool_decl` 仅增强 `hybrid_agent`，不动其他工具声明。
    let mut unrelated = ToolDecl {
        name: "read".into(),
        description: "Read a file.".into(),
        parameters: json!({}),
    };
    enrich_hybrid_tool_decl(&mut unrelated, &mixed_catalog);
    assert_eq!(unrelated.description, "Read a file.");

    let mut hybrid_mixed = ToolDecl::from(&hybrid_agent_spec());
    enrich_hybrid_tool_decl(&mut hybrid_mixed, &mixed_catalog);
    assert!(
        hybrid_mixed
            .description
            .contains("`opencode` (OpenCode, ready)")
    );
    assert!(
        hybrid_mixed
            .description
            .contains("`claude` (Claude Code, ready)")
    );
    assert!(
        hybrid_mixed
            .description
            .contains("ACP adapter not installed; install via Settings -> Agents")
    );
    assert!(
        hybrid_mixed
            .description
            .contains("`agy` (Antigravity, not found in PATH")
    );
    assert_english_only(&hybrid_mixed.description, "enriched mixed decl");

    let mut hybrid_missing = ToolDecl::from(&hybrid_agent_spec());
    enrich_hybrid_tool_decl(&mut hybrid_missing, &missing_catalog);
    assert!(hybrid_missing.description.contains("none"));
    assert!(
        hybrid_missing
            .description
            .contains("Unavailable external agents")
    );
    assert!(hybrid_missing.description.contains("not found in PATH"));
    assert_english_only(&hybrid_missing.description, "enriched missing decl");

    let mut hybrid_empty = ToolDecl::from(&hybrid_agent_spec());
    enrich_hybrid_tool_decl(&mut hybrid_empty, &[]);
    assert!(hybrid_empty.description.contains("none registered"));
    assert_english_only(&hybrid_empty.description, "enriched empty decl");
}

#[test]
fn parse_hybrid_op_accepts_all_actions() {
    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "spawn",
            "agent": " opencode ",
            "title": "Fix login\nextra ignored line",
            "task": "Fix the auth bug",
            "model": " openai/gpt-5 ",
            "cwd": "packages/api",
            "target": null
        })),
        Ok(HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Fix login".into(),
            task: "Fix the auth bug".into(),
            model: Some("openai/gpt-5".into()),
            cwd: Some("packages/api".into()),
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "spawn",
            "agent": "opencode",
            "title": "Minimal",
            "task": "Do work"
        })),
        Ok(HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Minimal".into(),
            task: "Do work".into(),
            model: None,
            cwd: None,
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "send",
            "target": " ext_1 ",
            "message": "Continue with tests"
        })),
        Ok(HybridOp::Send {
            target: "ext_1".into(),
            message: "Continue with tests".into(),
            interrupt: false,
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({ "action": "wait" })),
        Ok(HybridOp::Wait {
            targets: vec![],
            mode: WaitMode::All,
            timeout_ms: DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS,
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "wait",
            "targets": ["ext_1", " ext_2 ", "ext_1"],
            "wait_for": "any",
            "timeout_ms": 500
        })),
        Ok(HybridOp::Wait {
            targets: vec!["ext_1".into(), "ext_2".into()],
            mode: WaitMode::Any,
            timeout_ms: 1_000,
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "wait",
            "targets": [],
            "timeout_ms": MAX_EXTERNAL_WAIT_TIMEOUT_MS + 9_999
        })),
        Ok(HybridOp::Wait {
            targets: vec![],
            mode: WaitMode::All,
            timeout_ms: MAX_EXTERNAL_WAIT_TIMEOUT_MS,
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "wait",
            "timeout_ms": -100
        })),
        Ok(HybridOp::Wait {
            targets: vec![],
            mode: WaitMode::All,
            timeout_ms: 1_000,
        })
    );

    assert_eq!(
        parse_hybrid_op(&json!({ "action": "interrupt", "target": "ext_1" })),
        Ok(HybridOp::Interrupt {
            target: "ext_1".into()
        })
    );
    assert_eq!(
        parse_hybrid_op(&json!({ "action": "resume", "target": "ext_1" })),
        Ok(HybridOp::Resume {
            target: "ext_1".into()
        })
    );
    assert_eq!(
        parse_hybrid_op(&json!({ "action": "close", "target": "ext_1" })),
        Ok(HybridOp::Close {
            target: "ext_1".into()
        })
    );
    assert_eq!(
        parse_hybrid_op(&json!({
            "action": "set_model",
            "target": " ext_1 ",
            "model": " openai/gpt-5 "
        })),
        Ok(HybridOp::SetModel {
            target: "ext_1".into(),
            model: "openai/gpt-5".into(),
        })
    );
    assert_eq!(
        parse_hybrid_op(&json!({ "action": "list", "target": null })),
        Ok(HybridOp::List)
    );
}

#[test]
fn parse_hybrid_op_rejects_invalid_cases_with_english_errors() {
    let oversized_title = "t".repeat(MAX_EXTERNAL_TITLE_CHARS + 1);
    let oversized_task = "x".repeat(MAX_EXTERNAL_TASK_CHARS + 1);
    let too_many_targets: Vec<String> = (0..=MAX_EXTERNAL_WAIT_TARGETS)
        .map(|i| format!("ext_{i}"))
        .collect();

    let invalid_cases = vec![
        json!([]),
        json!("spawn"),
        json!(null),
        json!({}),
        json!({ "action": "" }),
        json!({ "action": 123 }),
        json!({ "action": "unknown" }),
        json!({ "action": "list", "unknown_extra": 1 }),
        // spawn errors
        json!({ "action": "spawn", "title": "t", "task": "x" }),
        json!({ "action": "spawn", "agent": "  ", "title": "t", "task": "x" }),
        json!({ "action": "spawn", "agent": "opencode", "task": "x" }),
        json!({ "action": "spawn", "agent": "opencode", "title": "  \n ", "task": "x" }),
        json!({ "action": "spawn", "agent": "opencode", "title": oversized_title, "task": "x" }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t" }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "task": "   " }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "task": oversized_task }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "message": "x" }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "task": "x", "target": "ext_1" }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "task": "x", "targets": ["a"] }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "task": "x", "model": "  " }),
        json!({ "action": "spawn", "agent": "opencode", "title": "t", "task": "x", "cwd": "" }),
        // send errors
        json!({ "action": "send", "message": "hi" }),
        json!({ "action": "send", "target": "", "message": "hi" }),
        json!({ "action": "send", "target": "ext_1" }),
        json!({ "action": "send", "target": "ext_1", "task": "hi" }),
        json!({ "action": "send", "target": "ext_1", "message": "   " }),
        json!({ "action": "send", "target": "ext_1", "message": "hi", "agent": "opencode" }),
        // wait errors
        json!({ "action": "wait", "target": "ext_1" }),
        json!({ "action": "wait", "targets": "ext_1" }),
        json!({ "action": "wait", "targets": [123] }),
        json!({ "action": "wait", "targets": ["   "] }),
        json!({ "action": "wait", "targets": too_many_targets }),
        json!({ "action": "wait", "wait_for": "some" }),
        json!({ "action": "wait", "wait_for": 1 }),
        json!({ "action": "wait", "timeout_ms": "30000" }),
        json!({ "action": "wait", "timeout_ms": 1.5 }),
        json!({ "action": "wait", "task": "wrong" }),
        // interrupt / resume / close / list errors
        json!({ "action": "interrupt" }),
        json!({ "action": "interrupt", "target": "  " }),
        json!({ "action": "interrupt", "target": "ext_1", "message": "no" }),
        json!({ "action": "resume" }),
        json!({ "action": "resume", "target": "ext_1", "cwd": "/tmp" }),
        json!({ "action": "close" }),
        json!({ "action": "close", "target": "ext_1", "wait_for": "all" }),
        // set_model errors
        json!({ "action": "set_model" }),
        json!({ "action": "set_model", "target": "ext_1" }),
        json!({ "action": "set_model", "model": "openai/gpt-5" }),
        json!({ "action": "set_model", "target": "  ", "model": "openai/gpt-5" }),
        json!({ "action": "set_model", "target": "ext_1", "model": "   " }),
        json!( {
            "action": "set_model",
            "target": "ext_1",
            "model": "openai/gpt-5",
            "message": "no"
        }),
        json!({ "action": "list", "target": "ext_1" }),
        json!({ "action": "list", "agent": "opencode" }),
    ];

    for bad in invalid_cases {
        let err = parse_hybrid_op(&bad).expect_err(&format!("expected error for {bad}"));
        assert_english_only(&err, &format!("parse error for {bad}"));
    }

    // 验证针对常见模型误用给出的友好纠错提示。
    let send_task_err =
        parse_hybrid_op(&json!({ "action": "send", "target": "ext_1", "task": "hello" }))
            .expect_err("send with task must fail");
    assert!(send_task_err.contains("message"));

    let wait_target_err = parse_hybrid_op(&json!({ "action": "wait", "target": "ext_1" }))
        .expect_err("wait with target must fail");
    assert!(wait_target_err.contains("targets"));
}

#[test]
fn hybrid_outcome_json_roundtrip_and_formatting() {
    let sample_view = ExternalAgentItemView {
        agent_id: "ext_01".into(),
        provider: "opencode".into(),
        title: "Refactor parser".into(),
        status: "completed".into(),
        acp_session_id: Some("ses_123".into()),
        cwd: "/repo".into(),
        model: Some("openai/gpt-5".into()),
        live_activity: Some("Edit src/main.rs".into()),
        report: Some("All checks passed.".into()),
        error: None,
        stopped_by_user: false,
    };
    let sample_minimal = ExternalAgentItemView {
        agent_id: "ext_02".into(),
        provider: "opencode".into(),
        title: "Check tests".into(),
        status: "failed".into(),
        acp_session_id: None,
        cwd: "/repo".into(),
        model: None,
        live_activity: None,
        report: None,
        error: Some("process crashed".into()),
        stopped_by_user: false,
    };

    let cases = [
        (
            HybridOutcome::Spawned {
                agent_id: "ext_01".into(),
                provider: "opencode".into(),
                title: "Refactor parser".into(),
                acp_session_id: "ses_123".into(),
                cwd: "/repo".into(),
                model: Some("openai/gpt-5".into()),
            },
            "spawn",
        ),
        (
            HybridOutcome::Spawned {
                agent_id: "ext_02".into(),
                provider: "opencode".into(),
                title: "No model".into(),
                acp_session_id: "ses_456".into(),
                cwd: "/repo".into(),
                model: None,
            },
            "spawn",
        ),
        (
            HybridOutcome::InputSent {
                agent_id: "ext_01".into(),
                provider: "opencode".into(),
                status: "running".into(),
            },
            "send",
        ),
        (
            HybridOutcome::Waited {
                timed_out: false,
                all: true,
                mode: WaitMode::All,
                agents: vec![sample_view.clone(), sample_minimal.clone()],
            },
            "wait",
        ),
        (
            HybridOutcome::Waited {
                timed_out: true,
                all: false,
                mode: WaitMode::Any,
                agents: vec![],
            },
            "wait",
        ),
        (
            HybridOutcome::Interrupted {
                agent_id: "ext_01".into(),
                provider: "opencode".into(),
                previous_status: "running".into(),
                status: "idle".into(),
            },
            "interrupt",
        ),
        (
            HybridOutcome::Resumed {
                agent_id: "ext_01".into(),
                provider: "opencode".into(),
                acp_session_id: "ses_123".into(),
                title: "Refactor parser".into(),
                cwd: "/repo".into(),
                model: None,
                status: "idle".into(),
            },
            "resume",
        ),
        (
            HybridOutcome::ModelChanged {
                agent_id: "ext_01".into(),
                provider: "opencode".into(),
                title: "Refactor parser".into(),
                model: "openai/gpt-5".into(),
                previous_model: Some("anthropic/claude-sonnet-4".into()),
            },
            "set_model",
        ),
        (
            HybridOutcome::ModelChanged {
                agent_id: "ext_02".into(),
                provider: "opencode".into(),
                title: "No previous model".into(),
                model: "openai/gpt-5".into(),
                previous_model: None,
            },
            "set_model",
        ),
        (
            HybridOutcome::Closed {
                agent_id: "ext_01".into(),
                provider: "opencode".into(),
                previous_status: "idle".into(),
            },
            "close",
        ),
        (
            HybridOutcome::Listed {
                agents: vec![sample_view],
            },
            "list",
        ),
        (HybridOutcome::Listed { agents: vec![] }, "list"),
    ];

    for (outcome, expected_action) in cases {
        assert_eq!(outcome.action_name(), expected_action);
        let json = outcome.to_json();
        assert_eq!(json["tool"], HYBRID_TOOL_NAME);
        assert_eq!(json["action"], expected_action);
        assert_eq!(HybridOutcome::from_json(&json), Some(outcome.clone()));

        let model_text = outcome.format_for_model();
        assert_english_only(&model_text, &format!("format_for_model({expected_action})"));
        let summary = outcome.summary();
        assert_english_only(&summary, &format!("summary({expected_action})"));
    }

    // 超长报告在 `format_for_model` 中也会被安全截断。
    let huge_wait = HybridOutcome::Waited {
        timed_out: false,
        all: false,
        mode: WaitMode::All,
        agents: vec![ExternalAgentItemView {
            agent_id: "ext_big".into(),
            provider: "opencode".into(),
            title: "Huge".into(),
            status: "completed".into(),
            acp_session_id: Some("ses_big".into()),
            cwd: "/repo".into(),
            model: None,
            live_activity: None,
            report: Some("x".repeat(MAX_EXTERNAL_REPORT_CHARS + 500)),
            error: None,
            stopped_by_user: false,
        }],
    };
    assert!(huge_wait.format_for_model().contains("[truncated]"));

    let user_stopped_wait = HybridOutcome::Waited {
        timed_out: false,
        all: false,
        mode: WaitMode::All,
        agents: vec![ExternalAgentItemView {
            agent_id: "ext_stopped".into(),
            provider: "opencode".into(),
            title: "Stopped task".into(),
            status: "stopped".into(),
            acp_session_id: Some("ses_stopped".into()),
            cwd: "/repo".into(),
            model: None,
            live_activity: None,
            report: None,
            error: None,
            stopped_by_user: true,
        }],
    };
    let stopped_json = user_stopped_wait.to_json();
    assert_eq!(stopped_json["agents"][0]["stopped_by_user"], json!(true));
    assert_eq!(
        HybridOutcome::from_json(&stopped_json),
        Some(user_stopped_wait.clone())
    );
    let stopped_text = user_stopped_wait.format_for_model();
    assert!(
        stopped_text.contains("status=stopped stopped_by_user=true"),
        "{stopped_text}"
    );
    assert!(
        hybrid_agent_spec()
            .description
            .contains("stopped_by_user: true"),
        "hybrid_agent tool description must forbid auto-retry on user-stopped external agents"
    );

    assert_eq!(HybridOutcome::from_json(&json!({"tool": "read"})), None);
    assert_eq!(
        HybridOutcome::from_json(&json!({"tool": HYBRID_TOOL_NAME, "action": "unknown"})),
        None
    );
    assert_eq!(
        HybridOutcome::from_json(&json!({"tool": HYBRID_TOOL_NAME, "action": "spawn"})),
        None
    );
}

use std::path::PathBuf;

use serde_json::json;

use crate::openclaw::attachments::{detect_mime, pack_attachments};
use crate::openclaw::events::{ChatTerminalOutcome, OpenClawEvent, ToolPhase, parse_gateway_event};
use crate::openclaw::protocol::{
    GatewayPolicy, WireFrame, build_connect_request, parse_agents_list, parse_chat_history,
    parse_cron_list, parse_cron_runs, parse_hello_ok, parse_mcp_servers_from_config,
    parse_mcp_servers_from_tools_catalog, parse_models_list, parse_sessions_list,
    parse_skills_status, parse_tasks_list,
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lx-openclaw-test-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn gateway_event_parsers_cover_all_streams_and_ignore_agent_assistant() {
    let delta = parse_gateway_event(
        "chat",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "seq": 3,
            "state": "delta",
            "delta": "Hello "
        })),
    );
    assert!(matches!(
        delta,
        Some(OpenClawEvent::ChatDelta {
            delta_text,
            replace: false,
            seq: 3,
            ..
        }) if delta_text == "Hello "
    ));

    let snapshot_delta = parse_gateway_event(
        "chat",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "seq": 4,
            "state": "delta",
            "message": { "role": "assistant", "content": [{ "type": "text", "text": "Hello world" }] }
        })),
    );
    assert!(matches!(
        snapshot_delta,
        Some(OpenClawEvent::ChatDelta {
            delta_text,
            replace: true,
            ..
        }) if delta_text == "Hello world"
    ));

    let final_ev = parse_gateway_event(
        "chat",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "state": "final",
            "usage": { "inputTokens": 10, "outputTokens": 20, "cacheReadTokens": 5, "totalTokens": 30 }
        })),
    );
    assert!(matches!(
        final_ev,
        Some(OpenClawEvent::ChatTerminal {
            outcome: ChatTerminalOutcome::Final,
            usage: Some(u),
            final_text: None,
            ..
        }) if u.total_tokens == 30 && u.cache_read_tokens == 5
    ));

    let err_ev = parse_gateway_event(
        "chat",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "state": "error",
            "errorMessage": "Rate limit",
            "errorKind": "rate_limit"
        })),
    );
    assert!(matches!(
        err_ev,
        Some(OpenClawEvent::ChatTerminal {
            outcome: ChatTerminalOutcome::Error { message, kind: Some(k) },
            final_text: None,
            ..
        }) if message == "Rate limit" && k == "rate_limit"
    ));

    // agent.assistant 必须忽略，防止重复累加正文
    assert!(
        parse_gateway_event(
            "agent",
            Some(&json!({
                "sessionKey": "agent:main:main",
                "runId": "r1",
                "stream": "assistant",
                "data": { "delta": "duplicate text" }
            }))
        )
        .is_none()
    );

    let thinking = parse_gateway_event(
        "agent",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "stream": "thinking",
            "data": { "delta": "Let me check" }
        })),
    );
    assert!(matches!(
        thinking,
        Some(OpenClawEvent::ThinkingDelta { delta, .. }) if delta == "Let me check"
    ));

    let tool = parse_gateway_event(
        "agent",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "stream": "tool",
            "data": {
                "toolCallId": "call-1",
                "name": "read",
                "phase": "result",
                "result": "file contents",
                "durationMs": 12
            }
        })),
    );
    assert!(matches!(
        tool,
        Some(OpenClawEvent::ToolEvent {
            phase: ToolPhase::Result,
            is_error: false,
            duration_ms: Some(12),
            ..
        })
    ));

    let plan = parse_gateway_event(
        "agent",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "r1",
            "stream": "plan",
            "data": {
                "explanation": "Two steps",
                "steps": [{ "step": "Read config", "status": "completed" }]
            }
        })),
    );
    assert!(matches!(
        plan,
        Some(OpenClawEvent::PlanUpdated { steps, .. }) if steps.len() == 1
    ));

    let cron = parse_gateway_event(
        "cron",
        Some(&json!({
            "jobId": "c1",
            "action": "finished",
            "status": "ok",
            "summary": "Time to drink water!",
            "jobName": "Hydration",
            "sessionKey": "agent:main:cron:c1",
            "nextRunAtMs": 1800000000000i64
        })),
    );
    assert!(matches!(
        cron,
        Some(OpenClawEvent::CronEvent {
            action,
            summary: Some(s),
            ..
        }) if action == "finished" && s == "Time to drink water!"
    ));

    let task = parse_gateway_event(
        "task",
        Some(&json!({
            "action": "upserted",
            "task": { "id": "t1", "title": "Build", "status": "running" }
        })),
    );
    assert!(matches!(
        task,
        Some(OpenClawEvent::TaskEvent { task: Some(t), .. }) if t.id == "t1"
    ));

    let sess_msg = parse_gateway_event(
        "session.message",
        Some(&json!({
            "sessionKey": "agent:lily:main",
            "agentId": "lily",
            "role": "assistant",
            "previewText": "Done!",
            "senderIsOwner": false
        })),
    );
    assert!(matches!(
        sess_msg,
        Some(OpenClawEvent::SessionMessage { preview_text, .. }) if preview_text == "Done!"
    ));

    let sess_op = parse_gateway_event(
        "session.operation",
        Some(&json!({
            "sessionKey": "agent:lily:main",
            "operation": "compact",
            "phase": "start"
        })),
    );
    assert!(matches!(
        sess_op,
        Some(OpenClawEvent::SessionOperation { operation, phase, .. })
            if operation == "compact" && phase == "start"
    ));

    let approval = parse_gateway_event(
        "exec.approval.requested",
        Some(&json!({
            "id": "apr-1",
            "sessionKey": "agent:main:main",
            "command": "rm -rf build",
            "cwd": "/tmp"
        })),
    );
    assert!(matches!(
        approval,
        Some(OpenClawEvent::ApprovalRequested(req)) if req.id == "apr-1" && req.command == "rm -rf build"
    ));

    let question = parse_gateway_event(
        "question.requested",
        Some(&json!({
            "id": "q-req-1",
            "sessionKey": "agent:main:main",
            "questions": [{
                "id": "q1",
                "header": "Target",
                "question": "Which environment?",
                "multiSelect": false,
                "options": [{ "label": "dev", "description": "Local dev" }]
            }]
        })),
    );
    assert!(matches!(
        question,
        Some(OpenClawEvent::QuestionRequested(req)) if req.id == "q-req-1" && req.questions.len() == 1
    ));
}

#[test]
fn pack_attachments_enforces_limits_budgets_and_degradation() {
    let dir = unique_temp_dir("attachments");
    let small_png = dir.join("shot.png");
    std::fs::write(&small_png, [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).unwrap();
    assert_eq!(
        detect_mime(&small_png, &[0x89, b'P', b'N', b'G']),
        "image/png"
    );

    let big_img = dir.join("huge.jpg");
    std::fs::write(
        &big_img,
        vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46],
    )
    .unwrap();

    let small_pdf = dir.join("doc.pdf");
    std::fs::write(&small_pdf, b"%PDF-1.7\nhello").unwrap();
    assert_eq!(detect_mime(&small_pdf, b"%PDF-1.7"), "application/pdf");

    let video_mp4 = dir.join("clip.mp4");
    std::fs::write(&video_mp4, vec![0x01; 1024]).unwrap();
    assert_eq!(detect_mime(&video_mp4, &[0x01, 0x02]), "video/mp4");

    let folder = dir.join("src_dir");
    std::fs::create_dir_all(&folder).unwrap();

    let policy = GatewayPolicy {
        max_payload_bytes: 512 * 1024 + 200,
        tick_interval_ms: 30_000,
        max_attachment_bytes: 1_500,
        max_image_bytes: 6,
    };

    let prepared = pack_attachments(
        "Check these".to_string(),
        &[
            small_png.clone(),
            small_pdf.clone(),
            video_mp4.clone(),
            folder.clone(),
        ],
        &policy,
    );

    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].kind, "file");
    assert_eq!(prepared.attachments[0].mime_type, "application/pdf");
    assert_eq!(prepared.degraded_paths.len(), 2);
    assert!(prepared.message.contains("[Referenced local file:"));
    assert!(prepared.message.contains("[Referenced local folder:"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn protocol_parsers_handle_schema_variations_defensively() {
    let hello = parse_hello_ok(Some(&json!({
        "server": { "version": "2026.9.3" },
        "policy": {
            "maxPayload": 10485760,
            "tickIntervalMs": 15000,
            "attachments": { "maxBytes": 4096, "maxImageBytes": 2048 }
        },
        "features": { "methods": ["chat.send", "agents.list"] },
        "auth": { "scopes": ["operator.read"] }
    })));
    assert_eq!(hello.server_version.as_deref(), Some("2026.9.3"));
    assert_eq!(hello.policy.tick_interval_ms, 15_000);
    assert_eq!(hello.methods.len(), 2);

    let agents_arr = parse_agents_list(Some(&json!([{ "id": "main" }])));
    assert_eq!(agents_arr.len(), 1);
    assert_eq!(agents_arr[0].name, "main");

    let models = parse_models_list(Some(&json!({
        "models": [{ "id": "google/gemini-3.8-flash", "contextWindow": 1048576 }]
    })));
    assert_eq!(models[0].provider.as_deref(), Some("google"));

    let sessions = parse_sessions_list(Some(&json!({
        "sessions": [{ "key": "agent:amy:chat-1", "activeRunIds": ["r1"] }]
    })));
    assert_eq!(sessions[0].agent_id.as_deref(), Some("amy"));
    assert!(sessions[0].has_active_run);

    // OpenClaw 2026.9.3 `sessions.subscribe` 包裹在 `list.sessions` 且使用 `lastMessagePreview` / `displayName` / `updatedAt`
    let subscribed_sessions = parse_sessions_list(Some(&json!({
        "subscribed": true,
        "list": {
            "sessions": [{
                "key": "agent:main:main",
                "displayName": "Main Chat",
                "lastMessagePreview": "Latest preview",
                "updatedAt": 1795010827135i64
            }]
        }
    })));
    assert_eq!(subscribed_sessions.len(), 1);
    assert_eq!(
        subscribed_sessions[0].derived_title.as_deref(),
        Some("Main Chat")
    );
    assert_eq!(
        subscribed_sessions[0].last_message.as_deref(),
        Some("Latest preview")
    );
    assert_eq!(subscribed_sessions[0].updated_at_ms, Some(1795010827135i64));

    let agents_identity = parse_agents_list(Some(&json!({
        "agents": [{ "id": "amy", "identity": { "name": "Amy" } }]
    })));
    assert_eq!(agents_identity[0].name, "Amy");

    let history = parse_chat_history(
        "agent:amy:chat-1",
        Some(&json!({
            "messages": [
                { "__openclaw": { "id": "e1", "seq": 1 }, "role": "user", "content": "hi" },
                {
                    "__openclaw": { "id": "e2", "seq": 2, "agentId": "amy" },
                    "role": "assistant",
                    "provider": "anthropic",
                    "model": "claude-4.5",
                    "durationMs": 1450,
                    "usage": { "inputTokens": 320, "outputTokens": 85, "cacheReadTokens": 120 },
                    "content": [
                        { "type": "thinking", "thinking": "hmm" },
                        { "type": "toolCall", "id": "c1", "name": "read", "arguments": { "path": "a.rs" } },
                        { "type": "toolResult", "toolCallId": "c1", "content": "ok", "isError": false },
                        { "type": "text", "text": "answer" },
                        { "type": "image", "url": "https://example.com/a.png", "fileName": "a.png" }
                    ]
                }
            ],
            "hasMore": true
        })),
    );
    assert_eq!(history.messages.len(), 2);
    assert_eq!(history.messages[0].text, "hi");
    assert_eq!(history.messages[1].thinking.as_deref(), Some("hmm"));
    assert_eq!(history.messages[1].tools.len(), 1);
    assert_eq!(
        history.messages[1].tools[0].result_text.as_deref(),
        Some("ok")
    );
    assert_eq!(history.messages[1].attachments.len(), 1);
    assert_eq!(history.messages[1].provider.as_deref(), Some("anthropic"));
    assert_eq!(history.messages[1].model.as_deref(), Some("claude-4.5"));
    assert_eq!(history.messages[1].duration_ms, Some(1450));
    assert_eq!(history.messages[1].agent_id.as_deref(), Some("amy"));
    let msg_usage = history.messages[1].usage.expect("history usage");
    assert_eq!(msg_usage.input_tokens, 320);
    assert_eq!(msg_usage.output_tokens, 85);
    assert_eq!(msg_usage.cache_read_tokens, 120);
    assert!(history.has_more);

    let tasks = parse_tasks_list(Some(&json!({
        "tasks": [{
            "id": "t2",
            "title": "Sync",
            "status": "failed",
            "progressSummary": "Running automation.",
            "createdAt": 1795153458460i64,
            "endedAt": 1795153458724i64
        }]
    })));
    assert!(tasks[0].can_retry);
    assert!(!tasks[0].can_cancel);
    assert_eq!(tasks[0].progress.as_deref(), Some("Running automation."));
    assert!(
        tasks[0].summary.is_none(),
        "终态失败任务不把 progressSummary 误当作终态 summary"
    );
    assert_eq!(tasks[0].started_at_ms, Some(1795153458460i64));
    assert_eq!(tasks[0].updated_at_ms, Some(1795153458724i64));

    let jobs = parse_cron_list(Some(&json!({
        "jobs": [{
            "id": "j1",
            "name": "Ping",
            "schedule": { "expr": "*/5 * * * *" },
            "enabled": false,
            "state": {
                "lastRunStatus": "skipped",
                "lastDiagnosticSummary": "no-route"
            }
        }]
    })));
    assert_eq!(jobs[0].schedule_label, "*/5 * * * *");
    assert!(!jobs[0].enabled);
    assert_eq!(jobs[0].last_status.as_deref(), Some("skipped"));
    assert_eq!(jobs[0].last_summary.as_deref(), Some("no-route"));

    let runs = parse_cron_runs(Some(&json!({
        "entries": [{ "runId": "r1", "status": "ok", "summary": "sent" }]
    })));
    assert_eq!(runs[0].id, "r1");

    let req = build_connect_request("id-1".into(), "tok");
    assert!(matches!(req, WireFrame::Request { method, .. } if method == "connect"));
}

#[test]
fn task_rows_treat_extended_active_statuses_and_us_canceled_spelling() {
    let tasks = parse_tasks_list(Some(&json!({
        "tasks": [
            { "id": "t-running", "status": "active" },
            { "id": "t-starting", "status": "starting" },
            { "id": "t-in-progress", "status": "in_progress" },
            { "id": "t-canceled", "status": "canceled" },
            { "id": "t-cancelled", "status": "cancelled" }
        ]
    })));

    for task in &tasks[..3] {
        assert!(task.can_cancel, "{} should be active", task.id);
        assert!(!task.can_retry, "{} should not be retryable", task.id);
    }
    for task in &tasks[3..] {
        assert!(!task.can_cancel, "{} should be terminal", task.id);
        assert!(task.can_retry, "{} should be retryable", task.id);
    }
}

#[test]
fn chat_final_extracts_gateway_injected_reply_and_display_content_fallback() {
    let models_reply = parse_gateway_event(
        "chat",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "cmd-models-1",
            "state": "final",
            "message": {
                "role": "assistant",
                "content": [
                    { "type": "text", "text": "Providers:\n- google (1)\n- openai (2)" }
                ]
            }
        })),
    );
    assert!(matches!(
        models_reply,
        Some(OpenClawEvent::ChatTerminal {
            outcome: ChatTerminalOutcome::Final,
            final_text: Some(text),
            ..
        }) if text == "Providers:\n- google (1)\n- openai (2)"
    ));

    let display_fallback = parse_gateway_event(
        "chat",
        Some(&json!({
            "sessionKey": "agent:main:main",
            "runId": "cmd-models-2",
            "state": "final",
            "message": {
                "role": "assistant",
                "content": "",
                "openclawDisplayContent": "Providers:\n- anthropic (1)"
            }
        })),
    );
    assert!(matches!(
        display_fallback,
        Some(OpenClawEvent::ChatTerminal {
            outcome: ChatTerminalOutcome::Final,
            final_text: Some(text),
            ..
        }) if text == "Providers:\n- anthropic (1)"
    ));
}

#[test]
fn mention_catalog_parsers_filter_sort_and_dedup() {
    let skills = parse_skills_status(Some(&json!({
        "skills": [
            { "name": "zeta-skill", "description": "Zeta", "filePath": "/skills/zeta/SKILL.md", "source": "workspace", "eligible": true, "disabled": false },
            { "name": "alpha-skill", "description": "Alpha", "eligible": true, "disabled": false },
            { "name": "alpha-skill", "description": "Alpha dup", "eligible": true, "disabled": false },
            { "name": "ineligible-skill", "eligible": false },
            { "name": "disabled-skill", "eligible": true, "disabled": true },
            { "name": "allowlist-blocked", "eligible": true, "blockedByAllowlist": true },
            { "name": "agent-blocked", "eligible": true, "blocked_by_agent_filter": true }
        ]
    })));
    assert_eq!(skills.len(), 2);
    assert_eq!(skills[0].name, "alpha-skill");
    assert_eq!(skills[1].name, "zeta-skill");
    assert_eq!(
        skills[1].file_path.as_deref(),
        Some("/skills/zeta/SKILL.md")
    );
    assert_eq!(skills[1].source.as_deref(), Some("workspace"));

    let mcp_cfg = parse_mcp_servers_from_config(Some(&json!({
        "config": {
            "mcp": {
                "servers": {
                    "zebra": { "command": "npx", "args": ["-y", "zebra-mcp"], "transport": "stdio" },
                    "alpha": { "url": "https://mcp.example.com/sse", "type": "sse" },
                    "disabled-a": { "url": "https://disabled.example.com", "enabled": false },
                    "disabled-b": { "command": "node", "disabled": true }
                }
            }
        }
    })));
    assert_eq!(mcp_cfg.len(), 2);
    assert_eq!(mcp_cfg[0].name, "alpha");
    assert_eq!(mcp_cfg[0].detail, "https://mcp.example.com/sse");
    assert_eq!(mcp_cfg[0].transport.as_deref(), Some("sse"));
    assert_eq!(mcp_cfg[1].name, "zebra");
    assert_eq!(mcp_cfg[1].detail, "npx -y");

    assert!(parse_mcp_servers_from_config(Some(&json!({}))).is_empty());

    let mcp_tools = parse_mcp_servers_from_tools_catalog(Some(&json!({
        "groups": [
            { "id": "core", "source": "core", "label": "Core", "tools": [{ "name": "read" }] },
            { "id": "plugin:git", "source": "plugin", "label": "Git", "tools": [{ "name": "git_status" }] },
            { "id": "mcp:linear", "source": "mcp", "label": "Linear", "tools": [{ "name": "a" }, { "name": "b" }] },
            { "id": "mcp:github", "source": "core", "tools": [{ "name": "issue" }] },
            { "id": "mcp:empty", "source": "mcp", "label": "EmptyMcp", "tools": [] }
        ]
    })));
    assert_eq!(mcp_tools.len(), 3);
    assert_eq!(mcp_tools[0].name, "EmptyMcp");
    assert_eq!(mcp_tools[0].detail, "MCP server");
    assert_eq!(mcp_tools[1].name, "github");
    assert_eq!(mcp_tools[1].detail, "1 tool");
    assert_eq!(mcp_tools[2].name, "Linear");
    assert_eq!(mcp_tools[2].detail, "2 tools");
}

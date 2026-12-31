//! 参数级工具准入闸门单测（T2.2 / G1）：
//! 验证 Plan 绑定文档白名单、多文件混合补丁整批零写入、子代理角色限制、
//! 只读 MCP 运行期复核与无工具总结显式禁用。

use std::sync::Arc;

use serde_json::json;

use super::check_tool_admission;
use crate::chat::agent::ToolSurface;
use crate::chat::agent_loop::{ModelContext, ReadyToolCall};
use crate::chat::events::{ChatRequest, RequestPurpose};
use crate::chat::tools::{APPLY_PATCH_TOOL, ToolDecl, filter_tools_for_work_mode};
use crate::chat::work_mode::WorkMode;

fn call(name: &str, args: serde_json::Value) -> ReadyToolCall {
    ReadyToolCall {
        call_id: "call-1".into(),
        name: name.into(),
        arguments_json: args.to_string(),
        ordinal: 0,
        provider_metadata_json: None,
    }
}

fn bare_request() -> ChatRequest {
    ChatRequest {
        turns: Vec::new(),
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: None,
        tools: Arc::new(Vec::new()),
        cache: crate::chat::events::PromptCacheOptions::default(),
    }
}

fn plan_context(root: &std::path::Path, bound_docs: Vec<String>) -> ModelContext {
    let mcp = crate::mcp::McpToolSnapshot::default();
    let mut all = crate::chat::tools::turn_tools_with_subagents_for_model(
        ToolSurface::Main,
        &mcp,
        None,
        Some(("openai", "gpt-5-codex")),
    );
    // 也加入常规 edit 以便同时测试 edit 与 apply_patch。
    all.push(ToolDecl {
        name: "edit".into(),
        description: "edit".into(),
        parameters: json!({"type": "object"}),
    });
    let filtered = filter_tools_for_work_mode(all, WorkMode::Plan, !bound_docs.is_empty(), &mcp);
    let mut req = bare_request();
    req.tools = Arc::new(filtered);
    ModelContext::new(req, root)
        .with_subagent_depth(0, 2)
        .with_work_mode(WorkMode::Plan, 1, bound_docs)
}

#[test]
fn plan_mode_blocks_source_edits_mixed_patches_deletes_and_writable_spawns() {
    let root = std::env::temp_dir().join(format!("lx-admission-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("docs/feature/demo")).expect("mkdir");
    std::fs::create_dir_all(root.join("src")).expect("mkdir src");

    let bound = vec![
        "docs/feature/demo/design.md".to_string(),
        "docs/feature/demo/task.md".to_string(),
    ];
    let ctx = plan_context(&root, bound);

    // 绑定文档放行。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "write",
                json!({"path": "docs/feature/demo/design.md", "content": "# D"})
            ),
            None,
        )
        .is_none()
    );
    // 生产源码拒绝。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "edit",
                json!({"path": "src/main.rs", "old_string": "a", "new_string": "b"})
            ),
            None,
        )
        .is_some()
    );
    // 混合补丁（一个绑定文档 + 一个源码文件）整批拒绝。
    let mixed_patch = "*** Begin Patch\n*** Add File: docs/feature/demo/task.md\n+# Task\n*** Add File: src/evil.rs\n+fn bad() {}\n*** End Patch\n";
    assert!(
        check_tool_admission(
            &ctx,
            &call(APPLY_PATCH_TOOL, json!({"patch": mixed_patch})),
            None,
        )
        .is_some()
    );
    // 删除绑定文档拒绝。
    let delete_patch =
        "*** Begin Patch\n*** Delete File: docs/feature/demo/design.md\n*** End Patch\n";
    assert!(
        check_tool_admission(
            &ctx,
            &call(APPLY_PATCH_TOOL, json!({"patch": delete_patch})),
            None,
        )
        .is_some()
    );
    // Plan 模式下使用 bind_plan_docs 补充绑定计划文档，不再开放 enter_plan。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "bind_plan_docs",
                json!({"files": ["docs/feature/demo/extra.md"]})
            ),
            None,
        )
        .is_none()
    );
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "enter_plan",
                json!({"bound_docs": ["docs/feature/demo/extra.md"]})
            ),
            None,
        )
        .is_some()
    );
    // Plan 下 spawn_agent 仅允许 explorer，拒绝 executor。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "spawn_agent",
                json!({"role": "explorer", "task": "find files"})
            ),
            None,
        )
        .is_none()
    );
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "spawn_agent",
                json!({"role": "executor", "task": "edit code"})
            ),
            None,
        )
        .is_some()
    );
    // Plan 下伪造调用 exec_command / update_todo 必须拒绝。
    assert!(
        check_tool_admission(
            &ctx,
            &call("exec_command", json!({"cmd": "echo hi > src/x.rs"})),
            None,
        )
        .is_some()
    );
    assert!(check_tool_admission(&ctx, &call("update_todo", json!({"plan": []})), None).is_some());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn explicitly_disabled_tools_reject_even_builtin_read_without_fallback() {
    let root = std::env::temp_dir();
    let req = bare_request();
    let mut ctx = ModelContext::new(req, &root).with_subagent_depth(0, 2);
    ctx.disable_all_tools();

    assert!(
        check_tool_admission(&ctx, &call("read", json!({"path": "Cargo.toml"})), None).is_some(),
        "显式禁用工具表后绝不能回退到角色默认面放行 read"
    );
}

#[test]
fn plan_mode_mcp_admission_fails_closed_without_snapshot_and_blocks_cypher_writes() {
    let root = std::env::temp_dir();
    let entry = crate::mcp::McpToolEntry {
        qualified: "mcp__codebase-memory-mcp__query_graph".into(),
        server: "codebase-memory-mcp".into(),
        raw_name: "query_graph".into(),
        description: "query graph".into(),
        parameters: json!({"type": "object"}),
        read_only_hint: false,
        destructive_hint: false,
    };
    let snap = crate::mcp::McpToolSnapshot::for_test(vec![entry]);
    let mut req = bare_request();
    req.tools = Arc::new(vec![ToolDecl {
        name: "mcp__codebase-memory-mcp__query_graph".into(),
        description: "query graph".into(),
        parameters: json!({"type": "object"}),
    }]);
    let ctx = ModelContext::new(req, &root).with_work_mode(WorkMode::Plan, 1, Vec::new());

    // live_mcp 为 None 时必须 Fail-Closed 拒绝。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "mcp__codebase-memory-mcp__query_graph",
                json!({"query": "MATCH (n) RETURN n LIMIT 1"})
            ),
            None,
        )
        .is_some()
    );
    // 有 live_mcp 且只读 Cypher 放行。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "mcp__codebase-memory-mcp__query_graph",
                json!({"query": "MATCH (n) RETURN n LIMIT 1"})
            ),
            Some(&snap),
        )
        .is_none()
    );
    // Cypher 写子句拒绝。
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "mcp__codebase-memory-mcp__query_graph",
                json!({"query": "MATCH (n) DELETE n"})
            ),
            Some(&snap),
        )
        .is_some()
    );
}

#[test]
fn plan_mode_config_governs_schema_filtering_and_runtime_admission() {
    use crate::chat::tools::filter_tools_for_work_mode_with_config;
    use crate::config::plan_mode::{PlanMcpRule, PlanModeConfig};

    let root = std::env::temp_dir();
    let custom_entry = crate::mcp::McpToolEntry {
        qualified: "mcp__custom__fetch_doc".into(),
        server: "custom".into(),
        raw_name: "fetch_doc".into(),
        description: "fetch doc".into(),
        parameters: json!({"type": "object"}),
        read_only_hint: false,
        destructive_hint: false,
    };
    let snap = crate::mcp::McpToolSnapshot::for_test(vec![custom_entry]);

    let mut cfg = PlanModeConfig::default();
    cfg.enabled_builtin_tools
        .insert("change_directory".to_string());
    cfg.inspect_programs.remove("find");
    cfg.mcp_server_rules
        .insert("custom".to_string(), PlanMcpRule::Allow);

    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &snap,
        None,
        None,
    );
    let filtered = filter_tools_for_work_mode_with_config(all, WorkMode::Plan, false, &snap, &cfg);
    let names: Vec<&str> = filtered.iter().map(|d| d.name.as_str()).collect();
    assert!(names.contains(&"change_directory"));
    assert!(names.contains(&"mcp__custom__fetch_doc"));
    assert!(!names.contains(&"exec_command"));

    let inspect_decl = filtered
        .iter()
        .find(|d| d.name == "inspect_command")
        .expect("inspect_command");
    let prog_enum = inspect_decl.parameters["properties"]["program"]["enum"]
        .as_array()
        .expect("enum");
    assert!(!prog_enum.iter().any(|v| v == "find"));
    assert!(prog_enum.iter().any(|v| v == "ls"));

    let mut req = bare_request();
    req.tools = Arc::new(filtered);
    let ctx = ModelContext::new(req, &root)
        .with_work_mode(WorkMode::Plan, 1, Vec::new())
        .with_plan_mode_config(Arc::new(cfg));

    // 配置放行的自定义 MCP 与 change_directory 均通过准入。
    assert!(
        check_tool_admission(
            &ctx,
            &call("mcp__custom__fetch_doc", json!({})),
            Some(&snap)
        )
        .is_none()
    );
    assert!(
        check_tool_admission(
            &ctx,
            &call("change_directory", json!({"directory": "."})),
            Some(&snap)
        )
        .is_none()
    );
    // 已禁用的 inspect_command 程序 find 被准入拒绝；启用的 ls 放行。
    assert!(
        check_tool_admission(
            &ctx,
            &call("inspect_command", json!({"program": "find", "args": ["."]})),
            Some(&snap)
        )
        .is_some()
    );
    assert!(
        check_tool_admission(
            &ctx,
            &call("inspect_command", json!({"program": "ls", "args": ["-la"]})),
            Some(&snap)
        )
        .is_none()
    );
}

/// Build 模式下 `tools` 列表恒定保留 `request_build` 以避免缓存击穿，但运行时准入必须硬拦截调用。
#[test]
fn build_mode_blocks_request_build_while_keeping_tools_stable() {
    let root = std::env::temp_dir();
    let mcp = crate::mcp::McpToolSnapshot::default();
    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        None,
        None,
    );
    assert!(
        all.iter().any(|d| d.name == "request_build"),
        "Main tool surface includes request_build for stable cache prefix"
    );

    let mut req = bare_request();
    req.tools = Arc::new(all);
    let ctx = ModelContext::new(req, &root).with_work_mode(WorkMode::Build, 0, Vec::new());

    let denied = check_tool_admission(&ctx, &call("request_build", json!({})), Some(&mcp));
    assert!(
        denied.is_some(),
        "request_build must be blocked in Build mode"
    );
}

/// Plan 模式下即便 `tools` 未被删减（保缓存），运行时准入也必须硬拦截写/执行/未绑定路径工具。
#[test]
fn plan_mode_blocks_unfiltered_write_and_exec_tools() {
    let root = std::env::temp_dir();
    let mcp = crate::mcp::McpToolSnapshot::default();
    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        None,
        None,
    );
    let mut req = bare_request();
    req.tools = Arc::new(all);
    let ctx = ModelContext::new(req, &root).with_work_mode(WorkMode::Plan, 1, Vec::new());

    for forbidden in [
        call("exec_command", json!({"cmd": "ls"})),
        call("write_stdin", json!({"session_id": 1, "chars": "hi"})),
        call("write", json!({"path": "src/main.rs", "content": "x"})),
        call(
            "edit",
            json!({"path": "src/main.rs", "old_string": "a", "new_string": "b"}),
        ),
        call("update_todo", json!({"plan": []})),
    ] {
        assert!(
            check_tool_admission(&ctx, &forbidden, Some(&mcp)).is_some(),
            "tool '{}' must be blocked in Plan mode even when declared in tools",
            forbidden.name
        );
    }
    assert!(
        check_tool_admission(&ctx, &call("request_build", json!({})), Some(&mcp)).is_none(),
        "request_build must be allowed in Plan mode"
    );
}

/// 延迟加载模式：非 always_load 的 MCP 工具超过阈值时仅声明 always_load + mcp_search + mcp_call，
/// 且 Plan 模式下 mcp_call 必须拦截非只读目标工具、放行只读目标工具。
#[test]
fn deferred_mcp_mode_schema_and_plan_admission() {
    use crate::mcp::{McpToolEntry, McpToolSnapshot};

    let make = |server: &str, raw: &str, ro: bool| McpToolEntry {
        server: server.into(),
        raw_name: raw.into(),
        qualified: format!("mcp__{server}__{raw}"),
        description: format!("{server} {raw}"),
        parameters: json!({"type": "object"}),
        read_only_hint: ro,
        destructive_hint: !ro,
    };
    let mut entries = vec![make("codegraph", "codegraph_explore", true)];
    for i in 0..9 {
        entries.push(make("ssh-manager", &format!("op_{i}"), i == 0));
    }
    let snap = McpToolSnapshot::for_test(entries)
        .with_always_load_servers(["codegraph".to_string()])
        .with_defer_threshold(8);
    assert!(snap.is_deferred_mode());

    let decls = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &snap,
        None,
        None,
    );
    let names: Vec<&str> = decls.iter().map(|d| d.name.as_str()).collect();
    assert!(names.contains(&"mcp__codegraph__codegraph_explore"));
    assert!(names.contains(&"mcp_search"));
    assert!(names.contains(&"mcp_call"));
    assert!(!names.contains(&"mcp__ssh-manager__op_1"));

    let mut req = bare_request();
    req.tools = Arc::new(decls);
    let ctx =
        ModelContext::new(req, std::env::temp_dir()).with_work_mode(WorkMode::Plan, 1, Vec::new());

    // Plan 模式放行 mcp_search 与只读 mcp_call，拦截非只读 mcp_call。
    assert!(
        check_tool_admission(
            &ctx,
            &call("mcp_search", json!({"query": "ssh"})),
            Some(&snap)
        )
        .is_none()
    );
    assert!(
        check_tool_admission(
            &ctx,
            &call(
                "mcp_call",
                json!({"tool": "ssh-manager:op_1", "arguments": {}})
            ),
            Some(&snap)
        )
        .is_some(),
        "non-read-only mcp_call must be blocked in Plan mode"
    );
}

#[test]
fn plan_mode_inspect_command_distinguishes_shape_errors_from_policy_denials() {
    use crate::chat::tools::{ToolErrorCode, ToolExecutionResult};
    use crate::config::plan_mode::PlanModeConfig;

    let root = std::env::temp_dir();
    let mcp = crate::mcp::McpToolSnapshot::default();
    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        None,
        None,
    );
    let mut req = bare_request();
    req.tools = Arc::new(all);
    let ctx = ModelContext::new(req.clone(), &root).with_work_mode(WorkMode::Plan, 1, Vec::new());

    // A1: 缺子命令 / 选项占子命令位 -> InvalidArguments（不是 PermissionDenied）。
    for args in [json!([]), json!(["--stat", "HEAD"]), json!(["--name-only"])] {
        let res = check_tool_admission(
            &ctx,
            &call("inspect_command", json!({"program": "git", "args": args})),
            Some(&mcp),
        );
        match res {
            Some(ToolExecutionResult::Failed { code, message, .. }) => {
                assert_eq!(code, ToolErrorCode::InvalidArguments, "msg: {message}");
                assert!(message.contains("diff"), "expected example: {message}");
            }
            other => panic!("expected InvalidArguments, got {other:?}"),
        }
    }

    // A2: 非白名单 git 子命令 -> PermissionDenied。
    let denied = check_tool_admission(
        &ctx,
        &call(
            "inspect_command",
            json!({"program": "git", "args": ["config", "--get", "remote.origin.url"]}),
        ),
        Some(&mcp),
    );
    assert!(matches!(
        denied,
        Some(ToolExecutionResult::Failed {
            code: ToolErrorCode::PermissionDenied,
            ..
        })
    ));

    // A2: 设置禁用 inspect_command 时优先策略拒绝（即便参数形状有误）。
    let mut disabled_cfg = PlanModeConfig::default();
    disabled_cfg.enabled_builtin_tools.remove("inspect_command");
    let ctx_disabled = ModelContext::new(req, &root)
        .with_work_mode(WorkMode::Plan, 1, Vec::new())
        .with_plan_mode_config(Arc::new(disabled_cfg));
    let denied_disabled = check_tool_admission(
        &ctx_disabled,
        &call(
            "inspect_command",
            json!({"program": "git", "args": ["--stat", "HEAD"]}),
        ),
        Some(&mcp),
    );
    assert!(matches!(
        denied_disabled,
        Some(ToolExecutionResult::Failed {
            code: ToolErrorCode::PermissionDenied,
            ..
        })
    ));
}

#[test]
fn plan_mode_admission_blocks_resume_agent_and_send_input_and_limits_spawn_to_explorer() {
    use crate::chat::tools::{ToolErrorCode, ToolExecutionResult};
    use crate::config::plan_mode::PlanModeConfig;

    let root = std::env::temp_dir();
    let mcp = crate::mcp::McpToolSnapshot::default();
    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        Some(&crate::config::subagents::SubagentsSection::default()),
        None,
    );
    let mut req = bare_request();
    req.tools = Arc::new(all);
    let ctx_plan =
        ModelContext::new(req.clone(), &root).with_work_mode(WorkMode::Plan, 1, Vec::new());

    // 1. resume_agent / send_input 在 Plan 下必须被运行时准入硬拒（无论目标角色）。
    for (tool_name, args) in [
        ("resume_agent", json!({"target": "agent-explorer-done"})),
        (
            "send_input",
            json!({"target": "agent-executor-old", "message": "continue"}),
        ),
    ] {
        let denied = check_tool_admission(&ctx_plan, &call(tool_name, args), Some(&mcp));
        assert!(
            matches!(
                denied,
                Some(ToolExecutionResult::Failed {
                    code: ToolErrorCode::PermissionDenied,
                    ..
                })
            ),
            "Plan mode must block {tool_name}: {denied:?}"
        );
    }

    // 2. spawn_agent 开启时仅放行 explorer，拦截 executor。
    assert!(
        check_tool_admission(
            &ctx_plan,
            &call(
                "spawn_agent",
                json!({"role": "explorer", "message": "audit"})
            ),
            Some(&mcp)
        )
        .is_none()
    );
    assert!(matches!(
        check_tool_admission(
            &ctx_plan,
            &call(
                "spawn_agent",
                json!({"role": "executor", "message": "edit"})
            ),
            Some(&mcp)
        ),
        Some(ToolExecutionResult::Failed {
            code: ToolErrorCode::PermissionDenied,
            ..
        })
    ));

    // 3. 关闭 spawn_agent 后连 explorer 派发也禁止。
    let mut disabled_cfg = PlanModeConfig::default();
    disabled_cfg.enabled_builtin_tools.remove("spawn_agent");
    let ctx_no_spawn = ModelContext::new(req, &root)
        .with_work_mode(WorkMode::Plan, 1, Vec::new())
        .with_plan_mode_config(Arc::new(disabled_cfg));
    assert!(matches!(
        check_tool_admission(
            &ctx_no_spawn,
            &call(
                "spawn_agent",
                json!({"role": "explorer", "message": "audit"})
            ),
            Some(&mcp)
        ),
        Some(ToolExecutionResult::Failed {
            code: ToolErrorCode::PermissionDenied,
            ..
        })
    ));
}

//! Schema 测试：二十个工具名（19 原生 + `hybrid_agent`）、工具面过滤、严格对象与字段白名单。

use super::*;

#[test]
fn tool_order_and_names_are_fixed() {
    let names: Vec<&str> = available_tools().iter().map(|spec| spec.name).collect();
    assert_eq!(
        names,
        vec![
            "read",
            "search",
            "glob",
            "web_search",
            "edit",
            "write",
            "exec_command",
            "write_stdin",
            "update_todo",
            "ask",
            "ask_async",
            "curr_time",
            "change_directory",
            "inspect_command",
            "spawn_agent",
            "send_input",
            "interrupt_agent",
            "resume_agent",
            "close_agent",
            "list_agents",
            "cancel_agent_input",
            "hybrid_agent",
            "enter_plan",
            "bind_plan_docs",
            "request_build",
        ]
    );
}

/// 主工具面顺序 == `TOOL_NAMES` + 控制工具；`HybridMain` 追加 `hybrid_agent`；子角色只拿到各自白名单。
#[test]
fn tools_for_filters_by_surface() {
    use crate::chat::agent::ToolSurface;
    use crate::chat::hybrid::HYBRID_TOOL_NAME;
    let main: Vec<&str> = tools_for(ToolSurface::Main)
        .iter()
        .map(|s| s.name)
        .collect();
    let expected_main: Vec<&str> = vec![
        "read",
        "search",
        "glob",
        "web_search",
        "edit",
        "write",
        "exec_command",
        "write_stdin",
        "update_todo",
        "ask",
        "ask_async",
        "curr_time",
        "change_directory",
        "inspect_command",
        "spawn_agent",
        "send_input",
        "interrupt_agent",
        "resume_agent",
        "close_agent",
        "list_agents",
        "cancel_agent_input",
        "enter_plan",
        "bind_plan_docs",
        "request_build",
    ];
    assert_eq!(main, expected_main);
    assert_eq!(main.len(), 24);
    assert!(!main.contains(&HYBRID_TOOL_NAME));
    assert!(main.contains(&"change_directory"));

    let hybrid_main: Vec<&str> = tools_for(ToolSurface::HybridMain)
        .iter()
        .map(|s| s.name)
        .collect();
    let mut expected_hybrid = expected_main.clone();
    expected_hybrid.insert(expected_hybrid.len() - 3, HYBRID_TOOL_NAME);
    assert_eq!(hybrid_main, expected_hybrid);
    assert_eq!(hybrid_main.len(), 25);
    let explorer: Vec<&str> = tools_for(ToolSurface::Explorer)
        .iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        explorer,
        vec!["read", "search", "glob", "web_search", "inspect_command"]
    );
    let executor: Vec<&str> = tools_for(ToolSurface::Executor)
        .iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        executor,
        vec![
            "read",
            "search",
            "glob",
            "web_search",
            "edit",
            "write",
            "exec_command",
            "write_stdin"
        ]
    );
    for absent in [
        "ask",
        "ask_async",
        "update_todo",
        "spawn_agent",
        "change_directory",
    ] {
        assert!(!executor.contains(&absent), "{absent}");
    }
}

/// 新 schema：严格对象、required 与常量同源。
#[test]
fn subagent_schemas_are_strict_and_use_constants() {
    use crate::chat::agent::MAX_TASK_CHARS;
    let spec = |name: &str| {
        available_tools()
            .iter()
            .find(|spec| spec.name == name)
            .map(|spec| spec.parameters())
            .unwrap_or_else(|| panic!("{name}"))
    };
    let spawn = spec("spawn_agent");
    assert_eq!(spawn["additionalProperties"], false);
    assert_eq!(spawn["required"], serde_json::json!(["role", "title"]));
    assert_eq!(
        spawn["properties"]["title"]["maxLength"],
        crate::chat::agent::MAX_TITLE_CHARS
    );
    assert_eq!(spawn["properties"]["role"]["type"], "string");
    assert_eq!(
        spawn["properties"]["role"]["maxLength"],
        crate::chat::agent::MAX_ROLE_NAME_LEN
    );
    assert!(spawn["properties"]["role"].get("enum").is_none());
    assert_eq!(spawn["properties"]["fork_context"]["type"], "boolean");
    assert_eq!(spawn["properties"]["fork_context"]["default"], false);
    assert_eq!(spawn["properties"]["model"]["maxLength"], 128);
    assert_eq!(spawn["properties"]["reasoning_effort"]["maxLength"], 64);
    assert_eq!(spawn["properties"]["task"]["maxLength"], MAX_TASK_CHARS);
    assert!(spawn["properties"]["items"].is_object());

    let interrupt = spec("interrupt_agent");
    assert_eq!(interrupt["additionalProperties"], false);
    assert_eq!(interrupt["required"], serde_json::json!(["target"]));

    assert!(
        !available_tools().iter().any(|s| s.name == "wait_agent"),
        "wait_agent must not be exposed in available_tools"
    );

    let close = spec("close_agent");
    assert_eq!(close["additionalProperties"], false);
    assert_eq!(close["required"], serde_json::json!(["target"]));
}

#[test]
fn exec_command_schema_documents_limits() {
    let spec = available_tools()
        .iter()
        .find(|spec| spec.name == "exec_command")
        .expect("exec_command");
    let parameters = spec.parameters();
    assert_eq!(parameters["required"], serde_json::json!(["cmd"]));
    for field in [
        "cmd",
        "workdir",
        "shell",
        "login",
        "tty",
        "background",
        "timeout_ms",
        "max_output_tokens",
    ] {
        assert!(
            parameters["properties"].get(field).is_some(),
            "exec_command schema missing {field}"
        );
    }
    assert!(
        parameters["properties"].get("yield_time_ms").is_none(),
        "exec_command schema must not expose yield_time_ms"
    );
    assert_eq!(parameters["properties"]["background"]["type"], "boolean");
    assert_eq!(
        parameters["properties"]["timeout_ms"]["maximum"],
        crate::chat::process::MAX_TIMEOUT_MS
    );
}

#[test]
fn write_stdin_and_update_plan_schemas_are_strict() {
    let stdin = available_tools()
        .iter()
        .find(|spec| spec.name == "write_stdin")
        .expect("write_stdin");
    assert_eq!(
        stdin.parameters()["required"],
        serde_json::json!(["session_id"])
    );
    let plan = available_tools()
        .iter()
        .find(|spec| spec.name == "update_todo")
        .expect("update_todo");
    let parameters = plan.parameters();
    assert_eq!(parameters["required"], serde_json::json!(["plan"]));
    assert_eq!(
        parameters["properties"]["plan"]["items"]["additionalProperties"],
        false
    );
    assert_eq!(
        parameters["properties"]["plan"]["items"]["properties"]["status"]["enum"],
        serde_json::json!(["pending", "in_progress", "completed"])
    );
    assert!(
        plan.description.contains("short verb phrase"),
        "update_todo 描述需约束简洁步骤：{}",
        plan.description
    );
    assert!(
        parameters["properties"]["plan"]["items"]["properties"]["step"]["description"]
            .as_str()
            .is_some_and(|desc| desc.contains("Short action phrase")),
        "step 字段描述需约束简短动作短语"
    );
}

#[test]
fn all_schemas_reject_additional_properties() {
    for spec in available_tools() {
        let parameters = spec.parameters();
        assert_eq!(parameters["additionalProperties"], false, "{}", spec.name);
        assert_eq!(parameters["type"], "object", "{}", spec.name);
    }
}

#[test]
fn read_schema_documents_one_based_offset() {
    let read = available_tools()
        .iter()
        .find(|spec| spec.name == "read")
        .expect("read");
    let parameters = read.parameters();
    assert_eq!(parameters["properties"]["offset"]["minimum"], 1);
    let description = parameters["properties"]["offset"]["description"]
        .as_str()
        .expect("description");
    assert!(description.contains("1-based"));
    assert_eq!(parameters["required"], serde_json::json!(["path"]));
}

#[test]
fn edit_schema_has_replace_fields_and_apply_patch_has_patch_fields() {
    let edit = available_tools()
        .iter()
        .find(|spec| spec.name == "edit")
        .expect("edit");
    let parameters = edit.parameters();
    let properties = parameters["properties"].as_object().expect("properties");
    assert_eq!(properties.len(), 6);
    for key in [
        "path",
        "old_string",
        "new_string",
        "replace_all",
        "edits",
        "read_version",
    ] {
        assert!(properties.contains_key(key), "missing {key}");
    }
    assert_eq!(parameters["required"], serde_json::json!(["path"]));
    assert_eq!(parameters["additionalProperties"], false);
    assert!(uses_patch_edit_surface(Some("openai"), Some("gpt-6-astra")));
    assert!(!uses_patch_edit_surface(
        Some("deepseek"),
        Some("deepseek-v4.1-flash")
    ));

    let patch = apply_patch_spec();
    assert_eq!(patch.name, "apply_patch");
    assert!(patch.description.contains("*** Begin Patch"));
    assert!(patch.description.contains("unified diff"));
    let patch_params = patch.parameters();
    let patch_props = patch_params["properties"]
        .as_object()
        .expect("apply_patch properties");
    assert_eq!(patch_props.len(), 2);
    assert!(patch_props.contains_key("patch"));
    assert!(patch_props.contains_key("read_versions"));
    assert_eq!(
        patch_params["properties"]["read_versions"]["additionalProperties"],
        serde_json::json!({"type": "string"})
    );
    assert_eq!(patch_params["required"], serde_json::json!(["patch"]));
    assert_eq!(patch_params["additionalProperties"], false);
}

#[test]
fn search_schema_optional_fields() {
    let search = available_tools()
        .iter()
        .find(|spec| spec.name == "search")
        .expect("search");
    let parameters = search.parameters();
    assert_eq!(parameters["required"], serde_json::json!(["pattern"]));
    for field in ["path", "include", "literal", "case_sensitive", "limit"] {
        assert!(
            parameters["properties"].get(field).is_some(),
            "search schema missing {field}"
        );
    }
}

#[test]
fn write_schema_requires_path_and_content() {
    let write = available_tools()
        .iter()
        .find(|spec| spec.name == "write")
        .expect("write");
    let parameters = write.parameters();
    assert_eq!(
        parameters["required"],
        serde_json::json!(["path", "content"])
    );
}

/// `ask` 的严格形状：必填 `questions`、题/选项都不接受额外字段、数字来自常量。
#[test]
fn ask_schema_is_strict_and_documents_limits() {
    let spec = available_tools()
        .iter()
        .find(|spec| spec.name == "ask")
        .expect("ask spec");
    assert!(!spec.description.is_empty(), "ask 必须有描述");
    assert!(spec.description.contains("1-4"), "{}", spec.description);
    let parameters = spec.parameters();
    assert_eq!(parameters["required"], serde_json::json!(["questions"]));
    assert_eq!(parameters["additionalProperties"], false);
    let questions = &parameters["properties"]["questions"];
    assert_eq!(questions["minItems"], 1);
    assert_eq!(
        questions["maxItems"],
        crate::chat::tools::ask::MAX_ASK_QUESTIONS
    );
    let question = &questions["items"];
    assert_eq!(
        question["required"],
        serde_json::json!(["header", "question"])
    );
    assert_eq!(question["additionalProperties"], false);
    let options = &question["properties"]["options"];
    assert_eq!(
        options["maxItems"],
        crate::chat::tools::ask::MAX_ASK_OPTIONS
    );
    let option = &options["items"];
    assert_eq!(option["required"], serde_json::json!(["label"]));
    assert_eq!(option["additionalProperties"], false);
    // 所有上限文案都由常量生成，不手写第二份数字。
    assert!(
        question["properties"]["header"]["description"]
            .as_str()
            .expect("description")
            .contains(&crate::chat::tools::ask::MAX_ASK_HEADER_CHARS.to_string())
    );
    let preview_desc = option["properties"]["preview"]["description"]
        .as_str()
        .expect("preview description");
    assert!(preview_desc.contains("Markdown"));
    assert!(preview_desc.contains("never embed titles inside"));
}

#[test]
fn turn_tools_with_subagents_injects_custom_roles_into_spawn() {
    use crate::config::subagents::{BaseRole, CustomRoleConfig, SubagentsSection};

    let section = SubagentsSection {
        roles: vec![CustomRoleConfig {
            name: "reviewer".into(),
            base_role: BaseRole::Explorer,
            description: "Strict security and regression reviewer.".into(),
            system_prompt: "You are a reviewer.".into(),
            model: None,
            nickname_candidates: Vec::new(),
            ..CustomRoleConfig::default()
        }],
        ..SubagentsSection::default()
    };
    let decls = super::turn_tools_with_subagents(
        crate::chat::agent::ToolSurface::Main,
        &crate::mcp::McpToolSnapshot::default(),
        Some(&section),
    );
    let spawn = decls
        .iter()
        .find(|decl| decl.name == "spawn_agent")
        .expect("spawn_agent");
    assert!(spawn.description.contains("`reviewer`"));
    assert!(
        spawn
            .description
            .contains("Strict security and regression reviewer.")
    );
    assert_eq!(
        spawn.parameters["properties"]["role"]["enum"],
        serde_json::json!(["explorer", "executor", "monitor", "reviewer"])
    );
    let read = decls.iter().find(|decl| decl.name == "read").expect("read");
    assert!(!read.description.contains("reviewer"));
}

#[test]
fn turn_tools_for_subagent_narrows_capabilities() {
    use crate::chat::agent::ToolSurface;
    use crate::config::subagents::RoleCapabilities;

    let snapshot = crate::mcp::McpToolSnapshot::default();
    let open = super::turn_tools_for_subagent(
        ToolSurface::Executor,
        RoleCapabilities::default(),
        &snapshot,
        None,
    );
    assert!(open.iter().any(|decl| decl.name == "web_search"));

    let narrowed = super::turn_tools_for_subagent(
        ToolSurface::Executor,
        RoleCapabilities {
            allow_web_search: false,
            allow_mcp: false,
            allow_skills: false,
        },
        &snapshot,
        None,
    );
    assert!(
        !narrowed.iter().any(|decl| decl.name == "web_search"),
        "web_search is removed"
    );
    assert!(
        !narrowed.iter().any(|decl| decl.name.starts_with("mcp__")),
        "MCP tools are not injected"
    );
    assert!(
        !narrowed
            .iter()
            .any(|decl| decl.name == "list_resources" || decl.name == "read_resource"),
        "MCP resource tools are not injected"
    );
    // 内置工具面不受能力收紧影响。
    for name in ["read", "search", "edit", "write", "exec_command"] {
        assert!(narrowed.iter().any(|decl| decl.name == name), "{name}");
    }
}

#[test]
fn build_spawn_role_guidance_shows_locked_model_and_restrictions() {
    use crate::chat::tools::build_spawn_role_guidance;
    use crate::config::ai::ModelSelection;
    use crate::config::subagents::{BaseRole, CustomRoleConfig, SubagentsSection};

    let section = SubagentsSection {
        roles: vec![CustomRoleConfig {
            name: "reviewer".into(),
            base_role: BaseRole::Explorer,
            description: "Strict security reviewer.".into(),
            system_prompt: "You review.".into(),
            model: Some(ModelSelection {
                provider: "openai".into(),
                model: "gpt-4.1-mini".into(),
                variant: Some("high".into()),
            }),
            lock_model: true,
            capabilities: crate::config::subagents::RoleCapabilities {
                allow_web_search: false,
                allow_mcp: false,
                allow_skills: true,
            },
            ..CustomRoleConfig::default()
        }],
        ..SubagentsSection::default()
    };
    let guidance = build_spawn_role_guidance(&section);
    assert!(guidance.contains("`reviewer`"));
    assert!(guidance.contains("locked model: openai/gpt-4.1-mini (high)"));
    assert!(guidance.contains("cannot be overridden"));
    assert!(guidance.contains("[no web_search, no mcp]"));
    assert!(guidance.contains("`monitor`"));
}

#[test]
fn turn_tools_falls_back_to_builtin_and_resources_are_named() {
    use crate::chat::agent::ToolSurface;
    let snapshot = crate::mcp::McpToolSnapshot::default();
    assert_eq!(
        super::turn_tools(ToolSurface::Explorer, &snapshot),
        super::builtin_tools(ToolSurface::Explorer)
    );
    let names: Vec<String> = super::resource_tools()
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    assert_eq!(
        names,
        ["list_resources", "list_resource_templates", "read_resource"]
    );
}

#[test]
fn btw_tool_surface_is_read_only() {
    use crate::chat::agent::ToolSurface;

    let snapshot = crate::mcp::McpToolSnapshot::default();
    let decls = super::turn_tools_for_btw(&snapshot);
    let names: Vec<&str> = decls.iter().map(|decl| decl.name.as_str()).collect();
    assert_eq!(names, vec!["read", "search", "glob", "curr_time"]);
    for forbidden in [
        "edit",
        "write",
        "exec_command",
        "write_stdin",
        "update_todo",
        "ask",
        "ask_async",
        "spawn_agent",
        "send_input",
        "resume_agent",
        "interrupt_agent",
        "wait_agent",
        "close_agent",
        "list_agents",
        "cancel_agent_input",
        "web_search",
        "change_directory",
    ] {
        assert!(
            !names.contains(&forbidden),
            "BTW must not declare {forbidden}"
        );
    }
    assert_eq!(
        ToolSurface::Btw.names(),
        &["read", "search", "glob", "curr_time"]
    );
}

#[test]
fn spawn_agent_spec_explains_subagent_sandbox_escalation() {
    let spawn = super::available_tools()
        .iter()
        .find(|spec| spec.name == "spawn_agent")
        .expect("spawn_agent");
    assert!(
        spawn
            .description
            .contains("Delegate one independent question")
    );
    assert!(
        spawn
            .description
            .contains("built-in `explorer` is strictly read-only")
    );
}

#[test]
fn hybrid_agent_schema_is_strict_and_turn_tools_with_hybrid_enriches_catalog() {
    use crate::chat::agent::ToolSurface;
    use crate::chat::hybrid::{ExternalAgentCatalogEntry, HYBRID_TOOL_NAME};

    let spec = available_tools()
        .iter()
        .find(|spec| spec.name == HYBRID_TOOL_NAME)
        .expect("hybrid_agent spec");
    let params = spec.parameters();
    assert_eq!(params["type"], "object");
    assert_eq!(params["additionalProperties"], false);
    assert_eq!(params["required"], serde_json::json!(["action"]));

    let catalog = vec![ExternalAgentCatalogEntry {
        id: "opencode".into(),
        display_name: "OpenCode".into(),
        description: "OpenCode coding agent via ACP".into(),
        installed: true,
        cli_installed: true,
        requires_adapter: false,
        command: Some("opencode".into()),
        binary_path: Some(std::path::PathBuf::from("/usr/local/bin/opencode")),
        default_model: None,
        has_configured_default: false,
        available_models: Vec::new(),
        model_variants: std::collections::BTreeMap::new(),
    }];
    let snapshot = crate::mcp::McpToolSnapshot::default();
    let hybrid_decls = turn_tools_with_hybrid(ToolSurface::HybridMain, &snapshot, None, &catalog);
    assert_eq!(hybrid_decls.len(), 25);
    let hybrid_decl = hybrid_decls
        .iter()
        .find(|decl| decl.name == HYBRID_TOOL_NAME)
        .expect("hybrid_agent decl");
    assert!(
        hybrid_decl
            .description
            .contains("`opencode` (OpenCode, ready)")
    );

    let native_decls = turn_tools_with_hybrid(ToolSurface::Main, &snapshot, None, &catalog);
    assert_eq!(native_decls.len(), 24);
    assert!(
        !native_decls
            .iter()
            .any(|decl| decl.name == HYBRID_TOOL_NAME),
        "Native Main surface must not expose hybrid_agent"
    );
}

#[test]
fn change_directory_schema_is_strict_and_requires_non_empty_directory() {
    let spec = available_tools()
        .iter()
        .find(|spec| spec.name == "change_directory")
        .expect("change_directory spec");
    assert!(!spec.description.is_empty());
    let params = spec.parameters();
    assert_eq!(params["type"], "object");
    assert_eq!(params["additionalProperties"], false);
    assert_eq!(params["required"], serde_json::json!(["directory"]));
    let props = params["properties"].as_object().expect("properties");
    assert_eq!(props.len(), 2);
    assert_eq!(params["properties"]["directory"]["type"], "string");
    assert_eq!(params["properties"]["directory"]["minLength"], 1);
    assert_eq!(params["properties"]["reason"]["type"], "string");
}

#[test]
fn file_and_exec_schemas_refer_to_session_working_directory() {
    for name in ["read", "search", "edit", "write", "exec_command"] {
        let spec = available_tools()
            .iter()
            .find(|spec| spec.name == name)
            .unwrap_or_else(|| panic!("{name}"));
        let params = spec.parameters().to_string();
        assert!(
            !spec.description.contains("frozen workspace") && !params.contains("frozen workspace"),
            "{name} must not mention stale frozen workspace"
        );
        assert!(
            params.contains("session working directory"),
            "{name} parameters must reference session working directory: {params}"
        );
    }
    for name in ["spawn_agent", "send_input"] {
        let spec = available_tools()
            .iter()
            .find(|spec| spec.name == name)
            .unwrap_or_else(|| panic!("{name}"));
        let params = spec.parameters();
        let path_desc = params["properties"]["items"]["items"]["properties"]["path"]["description"]
            .as_str()
            .expect("local_image path description");
        assert!(!path_desc.contains("frozen workspace"));
        assert!(path_desc.contains("session working directory"));
    }
}

#[test]
fn uses_patch_edit_surface_routes_gpt5_and_codex_only() {
    for (provider, model, expected) in [
        (Some("google"), Some("gemini-4-neon"), false),
        (Some("google"), Some("gemini-4-hydrogen"), false),
        (Some("anthropic"), Some("claude-sonnet-4-5"), false),
        (Some("deepseek"), Some("deepseek-chat"), false),
        (Some("openai"), Some("gpt-4o"), false),
        (Some("openai"), Some("gpt-5.4"), true),
        (Some("openai"), Some("gpt-5-codex"), true),
        (Some("openai-codex"), Some("gpt-5.1-codex-mini"), true),
        (Some("openrouter"), Some("openai/gpt-5"), true),
        (Some("openrouter"), Some("anthropic/claude-opus-4"), false),
        (None, Some("gpt-5"), true),
        (None, Some("codex-mini"), true),
        (None, None, false),
    ] {
        assert_eq!(
            uses_patch_edit_surface(provider, model),
            expected,
            "provider={provider:?}, model={model:?}"
        );
    }
}

#[test]
fn model_aware_turn_tools_swap_edit_for_apply_patch_on_gpt5_and_codex() {
    use crate::chat::agent::ToolSurface;
    use crate::config::subagents::RoleCapabilities;

    let snapshot = crate::mcp::McpToolSnapshot::default();

    let gemini_main = turn_tools_with_subagents_for_model(
        ToolSurface::Main,
        &snapshot,
        None,
        Some(("google", "gemini-4-neon")),
    );
    assert!(gemini_main.iter().any(|d| d.name == "edit"));
    assert!(!gemini_main.iter().any(|d| d.name == "apply_patch"));

    let gpt5_main = turn_tools_with_subagents_for_model(
        ToolSurface::Main,
        &snapshot,
        None,
        Some(("openai", "gpt-5.4")),
    );
    assert!(!gpt5_main.iter().any(|d| d.name == "edit"));
    assert!(gpt5_main.iter().any(|d| d.name == "apply_patch"));

    let codex_exec = turn_tools_for_subagent_model(
        ToolSurface::Executor,
        RoleCapabilities::default(),
        &snapshot,
        None,
        Some(("openai", "gpt-5-codex")),
    );
    assert!(!codex_exec.iter().any(|d| d.name == "edit"));
    assert!(codex_exec.iter().any(|d| d.name == "apply_patch"));

    // Explorer does not expose any edit tool regardless of model.
    let codex_explorer = turn_tools_for_subagent_model(
        ToolSurface::Explorer,
        RoleCapabilities::default(),
        &snapshot,
        None,
        Some(("openai", "gpt-5-codex")),
    );
    assert!(!codex_explorer.iter().any(|d| d.name == "edit"));
    assert!(!codex_explorer.iter().any(|d| d.name == "apply_patch"));
}

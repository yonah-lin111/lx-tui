//! Runtime Hooks Web API 集成测试：三层读取、400 非法配置拦截、403 未信任项目拒绝、只读仓库保护与启停/信任写盘。

use super::super::ProjectView;
use super::super::SettingsEvent;
use super::super::tests_helpers::{body, get, request, status, write};
use super::start;
use crate::config::hooks::{HookHandlerConfig, HooksFile, MatcherGroup, save_hooks_file};

#[tokio::test]
async fn hooks_api_crud_validation_trust_gate_and_readonly_repo_guard() {
    let (service, mut events, dir) = start("hooks-api").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");

    let trusted_repo = dir.join("trusted-repo");
    let untrusted_repo = dir.join("untrusted-repo");
    std::fs::create_dir_all(&trusted_repo).expect("trusted dir");
    std::fs::create_dir_all(&untrusted_repo).expect("untrusted dir");

    // 预置仓库只读 .lx/hooks.json
    let repo_hooks_path = trusted_repo.join(".lx").join("hooks.json");
    let mut repo_file = HooksFile::default();
    repo_file.hooks.stop.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: "echo repo-check".into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&repo_hooks_path, &repo_file).expect("save repo hooks");
    let repo_raw_before = std::fs::read_to_string(&repo_hooks_path).expect("read repo");

    service.set_projects(vec![
        ProjectView {
            scope: "trusted-proj".into(),
            root: trusted_repo.clone(),
            name: "trusted".into(),
            trusted: true,
        },
        ProjectView {
            scope: "untrusted-proj".into(),
            root: untrusted_repo.clone(),
            name: "untrusted".into(),
            trusted: false,
        },
    ]);

    // 1. GET /api/hooks 返回三层视图 + entries + projects + availableTools
    let list = request(
        port,
        &get(&format!("/api/hooks?token={token}&project=trusted-proj")),
    )
    .await;
    assert_eq!(status(&list), 200, "{list}");
    let list_json: serde_json::Value = serde_json::from_str(body(&list)).expect("json");
    assert_eq!(list_json["entries"].as_array().map(|a| a.len()), Some(1));
    let builtin = list_json["availableTools"]["builtin"]
        .as_array()
        .expect("availableTools.builtin");
    assert_eq!(builtin.len(), crate::chat::tools::available_tools().len());
    assert_eq!(builtin.len(), 20);
    for required in [
        "write",
        "edit",
        "change_directory",
        "exec_command",
        "hybrid_agent",
    ] {
        assert!(
            builtin
                .iter()
                .any(|item| item["name"].as_str() == Some(required)),
            "missing builtin tool {required}"
        );
    }
    let repo_entry = &list_json["entries"][0];
    let repo_key = repo_entry["key"].as_str().expect("key").to_string();
    let repo_hash = repo_entry["contentHash"]
        .as_str()
        .expect("hash")
        .to_string();
    assert_eq!(repo_entry["trustStatus"], "untrusted");

    // 2. PUT /api/hooks/user：非法正则与 async + block 返回 400
    let bad_regex = request(
        port,
        &write(
            "PUT",
            &format!("/api/hooks/user?token={token}"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"[unclosed","hooks":[{"type":"command","command":"echo hi"}]}]}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&bad_regex), 400, "{bad_regex}");

    let bad_async_block = request(
        port,
        &write(
            "PUT",
            &format!("/api/hooks/user?token={token}"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo hi","async":true,"onFailure":"block"}]}]}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&bad_async_block), 400, "{bad_async_block}");

    // 合法 PUT /api/hooks/user 保存并触发 SettingsEvent::HooksChanged
    let ok_user = request(
        port,
        &write(
            "PUT",
            &format!("/api/hooks/user?token={token}"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo user-guard"}]}]}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&ok_user), 200, "{ok_user}");
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::HooksChanged)));

    // 3. PUT /api/hooks/project：未信任工作区 403，已信任工作区 200
    let untrusted_put = request(
        port,
        &write(
            "PUT",
            &format!("/api/hooks/project?token={token}&project=untrusted-proj"),
            r#"{"hooks":{}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&untrusted_put), 403, "{untrusted_put}");

    let trusted_put = request(
        port,
        &write(
            "PUT",
            &format!("/api/hooks/project?token={token}&project=trusted-proj"),
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo local"}]}]}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&trusted_put), 200, "{trusted_put}");
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::HooksChanged)));

    // 4. POST /api/hooks/trust & /api/hooks/toggle 写入 hooks_state.json
    let trust_res = request(
        port,
        &write(
            "POST",
            &format!("/api/hooks/trust?token={token}"),
            &serde_json::json!({ "key": repo_key, "trusted_hash": repo_hash }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&trust_res), 200, "{trust_res}");
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::HooksChanged)));

    let toggle_res = request(
        port,
        &write(
            "POST",
            &format!("/api/hooks/toggle?token={token}"),
            &serde_json::json!({ "key": repo_key, "enabled": false }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&toggle_res), 200, "{toggle_res}");
    assert!(matches!(events.try_recv(), Ok(SettingsEvent::HooksChanged)));

    // 5. POST /api/hooks/validate 返回校验结果
    let validate_bad = request(
        port,
        &write(
            "POST",
            &format!("/api/hooks/validate?token={token}"),
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":""}]}]}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&validate_bad), 200, "{validate_bad}");
    let vjson: serde_json::Value = serde_json::from_str(body(&validate_bad)).expect("vjson");
    assert_eq!(vjson["valid"], false);
    assert!(!vjson["errors"].as_array().expect("errors").is_empty());

    // 6. 仓库 .lx/hooks.json 写保护（405）且磁盘原文件字节未改
    let repo_put = request(
        port,
        &write(
            "PUT",
            &format!("/api/hooks/repo?token={token}"),
            r#"{"hooks":{}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&repo_put), 405, "{repo_put}");
    assert_eq!(
        std::fs::read_to_string(&repo_hooks_path).expect("read repo after"),
        repo_raw_before
    );

    // 7. 静态资源 /settings_hooks.js 与 /settings_hooks_tools.js 已注册
    let asset = request(port, &get("/settings_hooks.js")).await;
    assert_eq!(status(&asset), 200, "{asset}");
    let tools_asset = request(port, &get("/settings_hooks_tools.js")).await;
    assert_eq!(status(&tools_asset), 200, "{tools_asset}");

    // 8. PUT /api/hooks/user 与 POST /api/hooks/validate 支持工具精确匹配（含带连字符 MCP 工具名）
    for matcher in ["write|edit", "mcp__srv-a__tool"] {
        let body_json = serde_json::json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": matcher,
                    "hooks": [{ "type": "command", "command": "echo ok" }]
                }]
            }
        })
        .to_string();
        let val_res = request(
            port,
            &write(
                "POST",
                &format!("/api/hooks/validate?token={token}"),
                &body_json,
                Some(&origin),
            ),
        )
        .await;
        assert_eq!(status(&val_res), 200, "{val_res}");
        let val_json: serde_json::Value = serde_json::from_str(body(&val_res)).expect("vjson");
        assert_eq!(val_json["valid"], true, "matcher {matcher}: {val_json}");

        let put_res = request(
            port,
            &write(
                "PUT",
                &format!("/api/hooks/user?token={token}"),
                &body_json,
                Some(&origin),
            ),
        )
        .await;
        assert_eq!(status(&put_res), 200, "{put_res}");
        assert!(matches!(events.try_recv(), Ok(SettingsEvent::HooksChanged)));
    }

    service.shutdown();
}

#[tokio::test]
async fn hooks_api_lists_enabled_mcp_servers_without_disabled_or_untrusted_ones() {
    use crate::config::mcp::{McpConfigFile, McpServerConfig, McpTransportConfig, save_mcp};
    use crate::mcp::{McpToolEntry, ServerSnapshot, global_manager};

    let stdio_server = |enabled: bool| McpServerConfig {
        enabled,
        transport: McpTransportConfig::Stdio {
            command: "echo".into(),
            args: Vec::new(),
            cwd: None,
            env: Default::default(),
            env_vars: Vec::new(),
        },
        startup_timeout_sec: None,
        tool_timeout_sec: None,
        enabled_tools: None,
        disabled_tools: Vec::new(),
        always_load: false,
    };

    let (service, _events, dir) = start("hooks-mcp-tools").await;
    let port = service.port();
    let token = service.token().to_string();
    let trusted_repo = dir.join("trusted-mcp");
    let untrusted_repo = dir.join("untrusted-mcp");
    std::fs::create_dir_all(&trusted_repo).expect("trusted");
    std::fs::create_dir_all(&untrusted_repo).expect("untrusted");

    let mut user_mcp = McpConfigFile::default();
    user_mcp
        .mcp
        .servers
        .insert("srv-user".into(), stdio_server(true));
    user_mcp
        .mcp
        .servers
        .insert("srv-disabled".into(), stdio_server(false));
    let user_root = dir.join("root");
    save_mcp(&user_root.join("config").join("mcp.json"), &user_mcp).expect("save user mcp");

    let mut proj_mcp = McpConfigFile {
        project_root: Some(trusted_repo.clone()),
        ..McpConfigFile::default()
    };
    proj_mcp
        .mcp
        .servers
        .insert("srv-proj".into(), stdio_server(true));
    let scope = crate::platform::path_text::scope_dir_name(&trusted_repo).expect("scope");
    save_mcp(
        &user_root
            .join("config")
            .join("mcp")
            .join("projects")
            .join(format!("{scope}.json")),
        &proj_mcp,
    )
    .expect("save proj mcp");

    // 为未信任仓库同样写入项目 MCP 配置并注入进程缓存快照，验证两者都会被严格隔离。
    let mut untrusted_mcp = McpConfigFile {
        project_root: Some(untrusted_repo.clone()),
        ..McpConfigFile::default()
    };
    untrusted_mcp
        .mcp
        .servers
        .insert("srv-untrusted".into(), stdio_server(true));
    let untrusted_scope =
        crate::platform::path_text::scope_dir_name(&untrusted_repo).expect("untrusted scope");
    save_mcp(
        &user_root
            .join("config")
            .join("mcp")
            .join("projects")
            .join(format!("{untrusted_scope}.json")),
        &untrusted_mcp,
    )
    .expect("save untrusted mcp");

    global_manager().store_test_snapshot(
        trusted_repo.clone(),
        vec![
            ServerSnapshot {
                name: "srv-proj".into(),
                instructions: None,
                has_resources: false,
            },
            ServerSnapshot {
                name: "srv-disabled".into(),
                instructions: None,
                has_resources: false,
            },
        ],
        vec![
            McpToolEntry {
                qualified: "mcp__srv-proj__ok".into(),
                server: "srv-proj".into(),
                raw_name: "ok".into(),
                description: "ok".into(),
                parameters: serde_json::json!({"type": "object"}),
                read_only_hint: true,
                destructive_hint: false,
            },
            McpToolEntry {
                qualified: "mcp__srv-disabled__secret".into(),
                server: "srv-disabled".into(),
                raw_name: "secret".into(),
                description: "secret".into(),
                parameters: serde_json::json!({"type": "object"}),
                read_only_hint: true,
                destructive_hint: false,
            },
        ],
    );
    global_manager().store_test_snapshot(
        untrusted_repo.clone(),
        vec![ServerSnapshot {
            name: "srv-untrusted-cached".into(),
            instructions: None,
            has_resources: false,
        }],
        vec![McpToolEntry {
            qualified: "mcp__srv-untrusted-cached__ping".into(),
            server: "srv-untrusted-cached".into(),
            raw_name: "ping".into(),
            description: "ping".into(),
            parameters: serde_json::json!({"type": "object"}),
            read_only_hint: true,
            destructive_hint: false,
        }],
    );

    service.set_projects(vec![
        ProjectView {
            scope: "trusted-mcp".into(),
            root: trusted_repo,
            name: "trusted".into(),
            trusted: true,
        },
        ProjectView {
            scope: "untrusted-mcp".into(),
            root: untrusted_repo.clone(),
            name: "untrusted".into(),
            trusted: false,
        },
    ]);

    let res = request(
        port,
        &get(&format!("/api/hooks?token={token}&project=trusted-mcp")),
    )
    .await;
    assert_eq!(status(&res), 200, "{res}");
    let json: serde_json::Value = serde_json::from_str(body(&res)).expect("json");
    let servers: Vec<String> = json["availableTools"]["mcpServers"]
        .as_array()
        .expect("mcpServers")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    assert_eq!(
        servers,
        vec!["srv-proj".to_string(), "srv-user".to_string()]
    );
    let trusted_tools: Vec<String> = json["availableTools"]["mcpTools"]
        .as_array()
        .expect("mcpTools")
        .iter()
        .filter_map(|v| v["name"].as_str().map(str::to_string))
        .collect();
    assert_eq!(trusted_tools, vec!["mcp__srv-proj__ok".to_string()]);

    let encoded_untrusted = untrusted_repo
        .to_string_lossy()
        .replace('%', "%25")
        .replace('+', "%2B")
        .replace(' ', "%20")
        .replace('&', "%26")
        .replace('=', "%3D")
        .replace('#', "%23");
    let untrusted_res = request(
        port,
        &get(&format!(
            "/api/hooks?token={token}&project={encoded_untrusted}"
        )),
    )
    .await;
    assert_eq!(status(&untrusted_res), 200, "{untrusted_res}");
    let untrusted_json: serde_json::Value =
        serde_json::from_str(body(&untrusted_res)).expect("untrusted json");
    let untrusted_servers: Vec<String> = untrusted_json["availableTools"]["mcpServers"]
        .as_array()
        .expect("untrusted mcpServers")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    assert_eq!(untrusted_servers, vec!["srv-user".to_string()]);
    assert!(
        !untrusted_servers
            .iter()
            .any(|s| s == "srv-untrusted" || s == "srv-untrusted-cached"),
        "untrusted MCP servers leaked: {untrusted_servers:?}"
    );
    let untrusted_tools = untrusted_json["availableTools"]["mcpTools"]
        .as_array()
        .expect("untrusted mcpTools");
    assert!(
        untrusted_tools.is_empty(),
        "untrusted cached MCP tools leaked: {untrusted_tools:?}"
    );
    service.shutdown();
}

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::super::tests_helpers::{body, get, request, status, write};
use super::super::{MAX_BODY_BYTES, ProjectView, SettingsEvent};
use super::start;

#[tokio::test]
async fn models_page_scrolls_and_uses_shared_select_toast() {
    let (service, _events, _dir) = start("page-models-ui").await;
    let port = service.port();
    let token = service.token().to_string();
    let html = body(&request(port, &get(&format!("/?token={token}"))).await).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let web_css = body(&request(port, &get("/web.css")).await).to_string();
    let js = body(&request(port, &get("/settings.js")).await).to_string();
    let web_js = body(&request(port, &get("/web.js")).await).to_string();
    let models_js = body(&request(port, &get("/settings_models.js")).await).to_string();
    assert!(
        html.contains("/settings.js") && html.contains("/settings_models.js"),
        "scripts linked"
    );

    // 右栏被视口高度约束，模型很多时编辑容器内出现可见滚动条。
    assert!(
        css.contains(".models-grid { display: grid; flex: 1 1 auto; min-height: 0;"),
        "models grid bounded by viewport"
    );
    assert!(
        web_css.contains("*::-webkit-scrollbar-thumb")
            && web_css.contains("*::-webkit-scrollbar-thumb:hover"),
        "shared scrollbar thumb visible"
    );
    // 左侧列表与右侧内容卡之间是可拖拽分隔条；四个列表各自记住宽度。
    for id in [
        "models-resizer",
        "mcp-resizer",
        "skill-resizer",
        "subagent-resizer",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "list resizer present: {id}"
        );
    }
    assert!(css.contains(".models-resizer"), "models resizer styled");
    assert!(
        css.contains("--models-list-width, 220px"),
        "models list width variable wired"
    );
    assert!(
        js.contains("mcp-resizer") && js.contains("subagent-resizer"),
        "all list resizers wired"
    );

    // 页面上不再有原生下拉，全部换成全局 select 组件挂载点。
    for id in [
        "cmd-filter-select",
        "cmd-scope-select",
        "cmd-kind-select",
        "cmd-md-scope-select",
        "cmd-block-type-select",
        "prov-type-host",
        "default-model-host",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "select mount: {id}");
    }
    assert!(!html.contains("<select"), "no native select left");

    // 全局 toast 与自绘 select：行为在 web.js，toast 样式在 web.css，select 视觉留在 settings.css。
    assert!(web_js.contains("function showToast"), "toast component");
    assert!(web_js.contains("function createSelect"), "select component");
    assert!(web_css.contains(".toast-host"), "toast host styles");
    assert!(css.contains(".select-menu"), "select menu styles");
    // 黑灰分层：色板走变量，悬浮层（toast / select 菜单）比卡片更亮并带阴影层级。
    assert!(
        web_css.contains("--bg: #0f0f0f"),
        "page uses dark gray base"
    );
    assert!(
        web_css.contains("--overlay: #272727"),
        "overlay tone defined"
    );
    assert!(
        css.contains(".select-menu { position: fixed; z-index: var(--z-menu);"),
        "select menu is an elevated fixed layer"
    );
    assert!(
        web_css.contains("--z-toast: 1000") && web_css.contains("--z-menu: 60"),
        "toast stacks above menus"
    );
    // 菜单内选项高亮必须比菜单底色更亮，否则 hover/选中在悬浮层上不可见。
    assert!(
        web_css.contains("--option-hover: #575757")
            && web_css.contains("--option-selected: #666666"),
        "option highlight tones above overlay"
    );
    assert!(
        css.contains(
            ".select-option:hover, .select-option.active { background: var(--option-hover); color: #fff; }"
        ),
        "option hover uses elevated tone"
    );
    assert!(
        css.contains("background: var(--option-selected); color: #fff; font-weight: 600;"),
        "selected option marked by tone and weight"
    );
    // 选中项只靠底色 + 字重区分，不再加左侧竖条。
    assert!(
        !css.contains(".select-option.selected::before"),
        "no selected left bar"
    );
    assert!(
        css.contains(".select-option.selected:hover, .select-option.selected.active"),
        "selected keeps tone while hovered"
    );

    // 模态勾选与思考等级编辑入口（Models 视图资源）。
    assert!(
        models_js.contains("INPUT_MODALITIES") && models_js.contains("OUTPUT_MODALITIES"),
        "modality options"
    );
    assert!(
        models_js.contains("Thinking variants"),
        "thinking variants editor"
    );
    assert!(models_js.contains("VARIANT_PRESETS"), "thinking presets");
    assert!(models_js.contains("reasoningEffort"), "OpenAI preset wired");

    // 全局内存草稿 + 视图操作条统一保存 + 未保存状态。
    assert!(models_js.contains("modelsDraft"), "global draft");
    assert!(models_js.contains("modelsBaseline"), "reset baseline");
    assert!(
        models_js.contains("buildPayload"),
        "single save builds full payload"
    );
    assert!(
        js.contains("createActionBar"),
        "shared action bar component"
    );
    assert!(js.contains("Unsaved changes"), "dirty indicator");
    // provider 启停改为编辑卡内复选框，列表行不再有圆点。
    assert!(
        html.contains("id=\"prov-enabled\""),
        "provider enable checkbox"
    );
    assert!(!css.contains(".prov-toggle"), "no toggle dot styles");
    // API key 明文查看：小眼睛按钮 + 切换逻辑。
    assert!(html.contains("id=\"prov-key-reveal\""), "key reveal button");
    assert!(models_js.contains("Show API key"), "reveal labels wired");
    // 已移除 Clear stored key 复选框与 key 状态行；key 由 GET 直接回传编辑。
    assert!(!html.contains("prov-clear-key"), "no clear-key checkbox");
    assert!(!html.contains("prov-key-state"), "no key state line");
    assert!(!html.contains("Clear stored key"), "no clear-key label");
    assert!(
        models_js.contains("provider.apiKey"),
        "key round-trips via API"
    );
    // toast 顶部居中，并让出全局顶栏高度。
    assert!(
        web_css.contains("left: 50%; top: calc(var(--web-topbar-height) + 12px);"),
        "toast anchored below the global topbar"
    );
    service.shutdown();
}

#[tokio::test]
async fn page_editor_supports_rename_flow() {
    let (service, _events, _dir) = start("page-rename").await;
    let port = service.port();
    let token = service.token().to_string();

    // HTML/JS 层：Name 输入不再被禁用；保存时先调 rename 再 PUT。
    let page = request(port, &get(&format!("/?token={token}"))).await;
    assert_eq!(status(&page), 200);
    let html = body(&page).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let js = body(&request(port, &get("/settings_commands.js")).await).to_string();
    let name_start = html.find("id=\"cmd-name\"").expect("name input present");
    let tag_start = html[..name_start].rfind('<').expect("input tag start");
    let tag_end = name_start + html[name_start..].find('>').expect("input tag end");
    let name_tag = &html[tag_start..=tag_end];
    assert!(
        !name_tag.contains("disabled"),
        "name input never disabled: {name_tag}"
    );
    assert!(!css.contains(".disabled"), "no disabled styling");
    assert!(js.contains("'/rename'"), "rename endpoint wired");
    assert!(
        js.contains("JSON.stringify({to: name})"),
        "rename payload wired"
    );

    // 协议层：复刻前端保存序列（先 rename 后 PUT 新路径），内容跟随新名。
    let origin = Some(format!("http://127.0.0.1:{port}"));
    let payload = "{\"description\":\"d\",\"md_scope\":\"global\",\"body\":\"first\"}";
    let created = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/alpha?token={token}"),
            payload,
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&created), 200, "{created}");
    let renamed = request(
        port,
        &write(
            "POST",
            &format!("/api/commands/user/agentMD/alpha/rename?token={token}"),
            "{\"to\":\"beta\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&renamed), 200, "{renamed}");
    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/beta?token={token}"),
            "{\"description\":\"d\",\"md_scope\":\"global\",\"body\":\"second\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    let state = request(port, &get(&format!("/api/state?token={token}"))).await;
    let state_body = body(&state);
    assert!(state_body.contains("\"name\":\"beta\""), "{state_body}");
    assert!(!state_body.contains("\"name\":\"alpha\""), "{state_body}");
    assert!(state_body.contains("second"), "{state_body}");

    // 改到已存在的名字必须失败，主流程因此不会覆盖另一条命令。
    let created = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/gamma?token={token}"),
            payload,
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&created), 200, "{created}");
    let conflict = request(
        port,
        &write(
            "POST",
            &format!("/api/commands/user/agentMD/beta/rename?token={token}"),
            "{\"to\":\"gamma\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&conflict), 422, "{conflict}");
    let state = request(port, &get(&format!("/api/state?token={token}"))).await;
    assert!(body(&state).contains("\"name\":\"beta\""), "beta kept");
    service.shutdown();
}

#[tokio::test]
async fn command_crud_over_http_and_snapshot() {
    let (service, mut events, _dir) = start("commands").await;
    let port = service.port();
    let token = service.token().to_string();
    let save_url = format!("/api/commands/user/agentMD/review?token={token}");
    let payload = "{\"description\":\"review diff\",\"md_scope\":\"template\",\"body\":\"# Review\\ncheck it\"}";
    let saved = request(
        port,
        &write(
            "PUT",
            &save_url,
            payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::CommandsChanged) => {}
        other => panic!("expected CommandsChanged, got {other:?}"),
    }

    // 保存后无需 TUI 推送：服务端已按磁盘刷新快照。
    let state = request(service.port(), &get(&format!("/api/state?token={token}"))).await;
    assert!(
        body(&state).contains("\"name\":\"review\""),
        "{}",
        body(&state)
    );

    // 非法名与保留名被拒绝。
    let bad = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/..%2Fescape?token={token}"),
            payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert!(status(&bad) == 400 || status(&bad) == 404, "{bad}");
    let reserved = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/add?token={token}"),
            payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&reserved), 400);

    // 重命名与删除。
    let renamed = request(
        port,
        &write(
            "POST",
            &format!("/api/commands/user/agentMD/review/rename?token={token}"),
            "{\"to\":\"review2\"}",
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&renamed), 200, "{renamed}");
    let deleted = request(
        port,
        &write(
            "DELETE",
            &format!("/api/commands/user/agentMD/review2?token={token}"),
            "",
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&deleted), 200, "{deleted}");
    let missing = request(
        port,
        &write(
            "DELETE",
            &format!("/api/commands/user/agentMD/review2?token={token}"),
            "",
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&missing), 404);
    // 删除后无需 TUI 推送：快照同步移除。
    let after = request(service.port(), &get(&format!("/api/state?token={token}"))).await;
    assert!(
        !body(&after).contains("\"name\":\"review\""),
        "{}",
        body(&after)
    );
    service.shutdown();
}

#[tokio::test]
async fn oversized_body_is_rejected_and_service_survives() {
    let (service, _events, _dir) = start("oversize").await;
    let port = service.port();
    let token = service.token().to_string();
    let huge = "x".repeat(MAX_BODY_BYTES + 1);
    let raw = format!(
        "PUT /api/commands/user/agentMD/huge?token={token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{huge}",
        huge.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let _ = stream.write_all(raw.as_bytes()).await;
    let mut out = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_string(&mut out)).await;
    if !out.is_empty() {
        assert_ne!(status(&out), 200);
    }
    // 服务仍可响应正常请求。
    let alive = request(port, &get(&format!("/?token={token}"))).await;
    assert_eq!(status(&alive), 200);
    service.shutdown();
}

#[tokio::test]
async fn shutdown_stops_listening() {
    let (service, _events, _dir) = start("shutdown").await;
    let port = service.port();
    service.shutdown();
    let mut closed = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            closed = true;
            break;
        }
    }
    assert!(closed, "listener stops after shutdown");
}

#[tokio::test]
async fn paste_config_and_meta_roundtrip_and_validation() {
    let (service, mut events, _dir) = start("paste-config").await;
    let port = service.port();
    let token = service.token().to_string();

    // 1. GET /api/state 返回默认阈值 5、空自定义项与 paste_meta（内置 3 项 + 调色板）。
    let initial = request(port, &get(&format!("/api/state?token={token}"))).await;
    assert_eq!(status(&initial), 200, "{initial}");
    let initial_body = body(&initial);
    assert!(initial_body.contains("\"paste_line_threshold\":5"));
    assert!(initial_body.contains("\"paste_custom_items\":[]"));
    assert!(initial_body.contains("\"paste_meta\":{"));
    assert!(initial_body.contains("\"builtins\":["));

    // 2. PUT /api/config 保存新阈值与自定义项，触发 ConfigChanged 事件。
    let valid_payload = r#"{"config":{"paste_line_threshold":6,"paste_custom_items":[{"name":"SQL","color":"purple"},{"name":"diff","color":"orange"}]}}"#;
    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/config?token={token}"),
            valid_payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    let event = events.try_recv().expect("ConfigChanged emitted");
    let SettingsEvent::ConfigChanged(updated) = event else {
        panic!("expected ConfigChanged");
    };
    assert_eq!(updated.paste_line_threshold, 6);
    assert_eq!(updated.paste_config().custom_names(), vec!["sql", "diff"]);

    // 3. 非法阈值与重名返回 422。
    let bad_threshold = request(
        port,
        &write(
            "PUT",
            &format!("/api/config?token={token}"),
            r#"{"config":{"paste_line_threshold":0}}"#,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&bad_threshold), 422, "{bad_threshold}");

    let reserved_name = request(
        port,
        &write(
            "PUT",
            &format!("/api/config?token={token}"),
            r#"{"config":{"paste_custom_items":[{"name":"code","color":"cyan"}]}}"#,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&reserved_name), 422, "{reserved_name}");

    for (label, payload) in [
        (
            "null threshold",
            r#"{"config":{"paste_line_threshold":null}}"#,
        ),
        (
            "float threshold",
            r#"{"config":{"paste_line_threshold":3.5}}"#,
        ),
        (
            "missing color",
            r#"{"config":{"paste_custom_items":[{"name":"sql"}]}}"#,
        ),
        (
            "unknown field colour",
            r#"{"config":{"paste_custom_items":[{"name":"sql","color":"purple","colour":"red"}]}}"#,
        ),
    ] {
        let resp = request(
            port,
            &write(
                "PUT",
                &format!("/api/config?token={token}"),
                payload,
                Some(&format!("http://127.0.0.1:{port}")),
            ),
        )
        .await;
        assert_eq!(status(&resp), 422, "{label}: {resp}");
    }

    // 4. PUT /api/config 同时携带 web_search 与含负数/浮点未知键的 config 应正常保存。
    let mixed_payload = r#"{"config":{"paste_line_threshold":7,"unknown_neg":-1,"unknown_float":2.5},"web_search":{"exa_api_key":"exa-test-key"}}"#;
    let mixed = request(
        port,
        &write(
            "PUT",
            &format!("/api/config?token={token}"),
            mixed_payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&mixed), 200, "{mixed}");
    match events.try_recv() {
        Ok(SettingsEvent::ConfigChanged(cfg)) => assert_eq!(cfg.paste_line_threshold, 7),
        other => panic!("expected ConfigChanged, got {other:?}"),
    }
    match events.try_recv() {
        Ok(SettingsEvent::ModelsChanged(ai)) => {
            assert_eq!(ai.web_search.exa_api_key, "exa-test-key");
        }
        other => panic!("expected ModelsChanged, got {other:?}"),
    }

    service.shutdown();
}

#[tokio::test]
async fn agent_block_supple_type_round_trips_over_http() {
    let (service, _events, _dir) = start("commands-supple").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = Some(format!("http://127.0.0.1:{port}"));
    let url = format!("/api/commands/user/agentBlock/note?token={token}");
    let payload = "{\"description\":\"n\",\"md_scope\":\"template\",\"block_type\":\"supple\",\"title\":\"T\",\"body\":\"+++ note --start\\nx\\n+++ note --end\"}";
    let saved = request(port, &write("PUT", &url, payload, origin.as_deref())).await;
    assert_eq!(status(&saved), 200, "{saved}");

    let state = request(port, &get(&format!("/api/state?token={token}"))).await;
    let body = body(&state);
    assert!(body.contains("\"block_type\":\"supple\""), "{body}");

    // 非法 block_type 被拒绝。
    let bad = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentBlock/bad?token={token}"),
            "{\"body\":\"x\",\"block_type\":\"bogus\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&bad), 422, "{bad}");
    service.shutdown();
}

#[tokio::test]
async fn mcp_api_desensitizes_tokens_and_keeps_existing_secret() {
    let (service, _events, _dir) = start("mcp-api").await;
    let port = service.port();
    let token = service.token().to_string();
    let root = service.user_root_for_tests();
    let project_root = root.join("project");
    std::fs::create_dir_all(&project_root).expect("project");
    service.set_projects(vec![ProjectView {
        scope: crate::platform::path_text::scope_dir_name(&project_root).expect("scope"),
        root: project_root,
        name: "project".into(),
        trusted: true,
    }]);
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(
        config_dir.join("mcp.json"),
        r#"{"mcp":{"servers":{"github":{"enabled":true,"transport":"http","url":"https://mcp.example/mcp","auth":"bearer","bearer_token":"secret-token"}}}}"#,
    )
    .expect("write mcp");

    let response = request(port, &get(&format!("/api/mcp?token={token}"))).await;
    assert_eq!(status(&response), 200, "{response}");
    let body = body(&response);
    assert!(
        !body.contains("secret-token"),
        "token must not be returned: {body}"
    );
    assert!(
        body.contains("\"bearer_token\":true"),
        "secret flag: {body}"
    );
    assert!(body.contains("\"scope\":\"user\""), "scope: {body}");

    // 空串表示保留原 token。
    let put = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/user/github?token={token}"),
            r#"{"enabled":true,"transport":"http","url":"https://mcp.example/mcp","auth":"bearer","bearer_token":""}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put), 200, "{put}");
    let saved = std::fs::read_to_string(config_dir.join("mcp.json")).expect("read mcp");
    assert!(saved.contains("secret-token"), "token kept: {saved}");

    // 切到 auth=none 时必须清掉旧的 bearer 字段，否则校验会报二选一冲突。
    let switch = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/user/github?token={token}"),
            r#"{"enabled":true,"transport":"http","url":"https://mcp.example/mcp","auth":"none"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&switch), 200, "{switch}");
    let saved = std::fs::read_to_string(config_dir.join("mcp.json")).expect("read mcp");
    assert!(!saved.contains("secret-token"), "token cleared: {saved}");
    service.shutdown();
}

#[tokio::test]
async fn mcp_project_scope_requires_trust_and_known_scope() {
    let (service, _events, _dir) = start("mcp-scope").await;
    let port = service.port();
    let token = service.token().to_string();
    let root = service.user_root_for_tests();
    let project_root = root.join("untrusted");
    std::fs::create_dir_all(&project_root).expect("project");
    let scope = crate::platform::path_text::scope_dir_name(&project_root).expect("scope");
    service.set_projects(vec![ProjectView {
        scope: scope.clone(),
        root: project_root,
        name: "project".into(),
        trusted: false,
    }]);
    let put = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/{scope}/x?token={token}"),
            r#"{"enabled":true,"transport":"stdio","command":"true"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put), 403, "{put}");

    let unknown = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/nope/x?token={token}"),
            r#"{"enabled":true,"transport":"stdio","command":"true"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&unknown), 404, "{unknown}");
    service.shutdown();
}

#[tokio::test]
async fn skills_api_lists_creates_disables_and_deletes() {
    let (service, _events, _dir) = start("skills-api").await;
    let port = service.port();
    let token = service.token().to_string();
    let root = service.user_root_for_tests();

    let put = request(
        port,
        &write(
            "PUT",
            &format!("/api/skills/user/demo?token={token}"),
            r##"{"description":"Do demo things","body":"# Demo\n"}"##,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put), 200, "{put}");
    let path = root.join("skills").join("demo").join("SKILL.md");
    assert!(path.is_file(), "skill written");

    let list = request(port, &get(&format!("/api/skills?token={token}"))).await;
    assert_eq!(status(&list), 200, "{list}");
    let listing = body(&list);
    assert!(listing.contains("\"name\":\"demo\""), "{listing}");
    assert!(listing.contains("\"editable\":true"), "{listing}");

    let canonical = std::fs::canonicalize(&path).expect("canonical");
    let disabled = request(
        port,
        &write(
            "PUT",
            &format!("/api/skills/enabled?token={token}"),
            &format!("{{\"path\":\"{}\",\"enabled\":false}}", canonical.display()),
            None,
        ),
    )
    .await;
    assert_eq!(status(&disabled), 200, "{disabled}");
    let config = std::fs::read_to_string(root.join("config").join("skills.json")).expect("config");
    assert!(config.contains("demo"), "{config}");

    let detail = request(
        port,
        &get(&format!(
            "/api/skills/detail?path={}&token={token}",
            canonical.display()
        )),
    )
    .await;
    assert_eq!(status(&detail), 200, "{detail}");
    assert!(body(&detail).contains("# Demo"), "{detail}");

    let delete = request(
        port,
        &write(
            "DELETE",
            &format!("/api/skills/user/demo?token={token}"),
            "{}",
            None,
        ),
    )
    .await;
    assert_eq!(status(&delete), 200, "{delete}");
    assert!(!path.exists(), "skill deleted");
    service.shutdown();
}

#[tokio::test]
async fn oauth_callback_rejects_unknown_state_without_token() {
    let (service, _events, _dir) = start("oauth-callback").await;
    let response = request(
        service.port(),
        &get("/mcp/oauth/callback?code=abc&state=unknown"),
    )
    .await;
    assert_eq!(status(&response), 400, "{response}");
    assert!(
        body(&response).contains("state expired or invalid"),
        "{response}"
    );
    service.shutdown();
}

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

    // 1. GET /api/hooks 返回三层视图 + entries + projects
    let list = request(
        port,
        &get(&format!("/api/hooks?token={token}&project=trusted-proj")),
    )
    .await;
    assert_eq!(status(&list), 200, "{list}");
    let list_json: serde_json::Value = serde_json::from_str(body(&list)).expect("json");
    assert_eq!(list_json["entries"].as_array().map(|a| a.len()), Some(1));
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

    // 7. 静态资源 /settings_hooks.js 已注册
    let asset = request(port, &get("/settings_hooks.js")).await;
    assert_eq!(status(&asset), 200, "{asset}");

    service.shutdown();
}

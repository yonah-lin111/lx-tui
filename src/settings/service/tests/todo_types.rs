use std::collections::HashSet;

use serde_json::Value;

use super::super::tests_helpers::{body, get, request, status, write};
use super::start;

fn json(response: &str) -> Value {
    serde_json::from_str(body(response)).expect("json response")
}

fn types_url(token: &str) -> String {
    format!("/api/todo/types?token={token}")
}

#[tokio::test]
async fn todo_types_get_returns_builtins_palette_and_empty_custom() {
    let (service, _events, _dir) = start("todo-types-get").await;
    let port = service.port();
    let token = service.token().to_string();

    let response = request(port, &get(&types_url(&token))).await;
    assert_eq!(status(&response), 200, "{response}");
    let payload = json(&response);

    let builtins = payload["builtins"].as_array().expect("builtins");
    assert_eq!(builtins.len(), 6);
    let names = builtins
        .iter()
        .map(|entry| entry["name"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(names, ["add", "bug", "fix", "refactor", "docs", "chore"]);
    assert_eq!(builtins[0]["color"], "emerald");
    assert_eq!(builtins[0]["hex"], "#4ade80");
    let colors = builtins
        .iter()
        .map(|entry| entry["color"].as_str().unwrap_or_default())
        .collect::<HashSet<_>>();
    assert_eq!(colors.len(), 6, "built-in colors must not repeat");

    assert!(
        payload["customTypes"]
            .as_array()
            .expect("customTypes")
            .is_empty()
    );

    let palette = payload["palette"].as_array().expect("palette");
    assert_eq!(palette.len(), 10);
    assert_eq!(palette[0]["key"], "emerald");
    assert_eq!(palette[0]["label"], "Emerald");
    assert_eq!(palette[0]["hex"], "#4ade80");

    let asset = request(port, &get("/settings_todo_types.js")).await;
    assert_eq!(status(&asset), 200, "{asset}");
    assert!(asset.contains("text/javascript"), "js content type");
    service.shutdown();
}

#[tokio::test]
async fn todo_types_put_persists_normalized_types_and_roundtrips() {
    let (service, _events, dir) = start("todo-types-put").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let url = types_url(&token);

    let response = request(
        port,
        &write(
            "PUT",
            &url,
            r#"{"customTypes":[{"name":"  Perf  ","color":"yellow"}]}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&response), 200, "{response}");
    let payload = json(&response);
    let custom = payload["customTypes"].as_array().expect("customTypes");
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0]["name"], "perf");
    assert_eq!(custom[0]["color"], "yellow");
    assert_eq!(custom[0]["hex"], "#facc15");

    let path = dir.join("root").join("config").join("todo.json");
    let saved = std::fs::read_to_string(&path).expect("todo.json saved");
    assert!(saved.contains("\"customTypes\""), "{saved}");
    assert!(saved.contains("\"name\": \"perf\""), "{saved}");

    let listing = json(&request(port, &get(&url)).await);
    assert_eq!(
        listing["customTypes"].as_array().expect("customTypes")[0]["name"],
        "perf"
    );

    let second = request(
        port,
        &write(
            "PUT",
            &url,
            r#"{"customTypes":[{"name":"perf","color":"yellow"},{"name":"release","color":"lime"}]}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&second), 200, "{second}");
    let listing = json(&request(port, &get(&url)).await);
    let names = listing["customTypes"]
        .as_array()
        .expect("customTypes")
        .iter()
        .map(|entry| entry["name"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(names, ["perf", "release"]);
    service.shutdown();
}

#[tokio::test]
async fn todo_types_put_rejects_invalid_payloads_with_422() {
    let (service, _events, dir) = start("todo-types-invalid").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let url = types_url(&token);

    for body in [
        r#"{"customTypes":[{"name":"add","color":"blue"}]}"#,
        r#"{"customTypes":[{"name":"perf","color":"blue"},{"name":"PERF","color":"lime"}]}"#,
        r#"{"customTypes":[{"name":"perf!","color":"blue"}]}"#,
        r#"{"customTypes":[{"name":"","color":"blue"}]}"#,
        r#"{"customTypes":[{"name":"1perf","color":"blue"}]}"#,
        r#"{"customTypes":[{"name":"perf type","color":"blue"}]}"#,
        r#"{"customTypes":[{"name":"perf","color":"neon"}]}"#,
        r#"{"customTypes":[{"name":"perf"}]}"#,
        "{not json",
    ] {
        let response = request(port, &write("PUT", &url, body, Some(&origin))).await;
        assert_eq!(status(&response), 422, "payload {body}: {response}");
        let payload = json(&response);
        assert!(
            payload["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty()),
            "payload {body}: {response}"
        );
    }

    let path = dir.join("root").join("config").join("todo.json");
    assert!(!path.exists(), "rejected writes must not create todo.json");
    let listing = json(&request(port, &get(&url)).await);
    assert!(
        listing["customTypes"]
            .as_array()
            .expect("customTypes")
            .is_empty()
    );
    service.shutdown();
}

#[tokio::test]
async fn todo_types_requires_token_and_same_origin_for_writes() {
    let (service, _events, _dir) = start("todo-types-auth").await;
    let port = service.port();
    let token = service.token().to_string();
    let body = r#"{"customTypes":[]}"#;

    let denied = request(port, &get("/api/todo/types")).await;
    assert_eq!(status(&denied), 403, "{denied}");

    let denied = request(port, &write("PUT", "/api/todo/types", body, None)).await;
    assert_eq!(status(&denied), 403, "{denied}");

    let denied = request(
        port,
        &write(
            "PUT",
            &format!("/api/todo/types?token={token}"),
            body,
            Some("https://evil.example"),
        ),
    )
    .await;
    assert_eq!(status(&denied), 403, "{denied}");

    let allowed = request(
        port,
        &write(
            "PUT",
            &format!("/api/todo/types?token={token}"),
            body,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&allowed), 200, "{allowed}");
    service.shutdown();
}

#[tokio::test]
async fn todo_types_put_emits_hot_reload_event() {
    use crate::settings::service::SettingsEvent;

    let (service, mut events, _dir) = start("todo-types-event").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");

    let response = request(
        port,
        &write(
            "PUT",
            &types_url(&token),
            r#"{"customTypes":[{"name":"Perf","color":"yellow"}]}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&response), 200, "{response}");

    match events.try_recv() {
        Ok(SettingsEvent::TodoTypesUpdated(types)) => {
            assert_eq!(types.custom_types.len(), 1);
            assert_eq!(types.custom_types[0].name, "perf", "事件携带归一化配置");
            assert_eq!(
                types.custom_types[0].color,
                crate::config::todo::TodoTypeColor::Yellow
            );
        }
        other => panic!("expected TodoTypesUpdated event, got {other:?}"),
    }
    service.shutdown();
}

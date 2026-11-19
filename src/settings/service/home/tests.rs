//! `/api/home` 只读脱敏聚合接口集成与单元测试。

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::tests_helpers::{body, get, request, status, write};
use super::compute_streaks;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus, shift_date, today_date};
use crate::db::{Database, UsageLogInsert, UsagePurpose, UsageRates, UsageStatus, UsageTokens};
use crate::settings::service::{McpStatusView, ProjectView, SettingsEvent, SettingsService};

fn temp_dir(name: &str) -> PathBuf {
    let unique = format!(
        "lx-tui-home-http-tests-{}-{}-{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

async fn start_home_service(
    name: &str,
) -> (
    SettingsService,
    mpsc::UnboundedReceiver<SettingsEvent>,
    PathBuf,
) {
    let dir = temp_dir(name);
    let config_path = dir.join("settings.json");
    let user_root = dir.join("root");
    std::fs::create_dir_all(&user_root).expect("user root");
    let (sender, receiver) = mpsc::unbounded_channel();
    let service = SettingsService::start_in(sender, config_path, user_root)
        .await
        .expect("service starts");
    (service, receiver, dir)
}

fn db_path_for(service: &SettingsService) -> PathBuf {
    service.user_root_for_tests().join("db").join("lx.db")
}

#[test]
fn streak_computation_allows_yesterday_continuation_and_tracks_longest() {
    let end = "2026-11-19";
    let start = shift_date(end, -364);

    // 昨天与前天连续，今天尚未调用 → currentStreak 应延续为 2，longest 为 3。
    let mut active = HashSet::new();
    active.insert("2026-11-17");
    active.insert("2026-11-18");
    active.insert("2026-10-01");
    active.insert("2026-10-02");
    active.insert("2026-10-03");
    assert_eq!(compute_streaks(&start, end, &active), (2, 3));

    // 今天也有调用 → currentStreak 为 3。
    active.insert("2026-11-19");
    assert_eq!(compute_streaks(&start, end, &active), (3, 3));

    // 今天和昨天都无调用 → currentStreak 归零，longest 保留。
    active.remove("2026-11-19");
    active.remove("2026-11-18");
    assert_eq!(compute_streaks(&start, end, &active), (0, 3));
}

#[tokio::test]
async fn home_api_enforces_token_method_and_param_validation() {
    let (service, _events, _dir) = start_home_service("auth").await;
    let port = service.port();
    let token = service.token().to_string();

    let no_token = request(port, &get("/api/home")).await;
    assert_eq!(status(&no_token), 403);

    let post_resp = request(
        port,
        &write("POST", &format!("/api/home?token={token}"), "{}", None),
    )
    .await;
    assert_eq!(status(&post_resp), 405);

    let unknown_sub = request(port, &get(&format!("/api/home/extra?token={token}"))).await;
    assert_eq!(status(&unknown_sub), 404);

    let bad_range = request(
        port,
        &get(&format!("/api/home?token={token}&usageRange=99d")),
    )
    .await;
    assert_eq!(status(&bad_range), 422);

    let blank = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&blank), 200);
    let payload: Value = serde_json::from_str(body(&blank)).expect("valid json");
    assert_eq!(payload["usageRange"], "7d");
    assert_eq!(payload["heatmap"]["activeDays"], 0);
    assert_eq!(payload["heatmap"]["currentStreak"], 0);
    assert_eq!(payload["usage"]["summary"]["requestCount"], 0);
    assert_eq!(payload["todo"]["items"].as_array().map(Vec::len), Some(0));
    assert_eq!(payload["settings"]["mcp"]["total"], 0);

    service.shutdown();
}

#[tokio::test]
async fn home_api_aggregates_all_sections_and_never_leaks_secrets() {
    let (service, _events, dir) = start_home_service("aggregate").await;
    let port = service.port();
    let token = service.token().to_string();
    let user_root = service.user_root_for_tests();
    let config_dir = user_root.join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");

    // 写入含明文哨兵密钥的配置，验证 /api/home 严禁泄漏任何密钥。
    let sentinel_ai_key = "sk-sentinel-ai-key-must-not-leak";
    let sentinel_mcp_bearer = "mcp-sentinel-bearer-secret-999";
    let sentinel_mcp_client = "mcp-sentinel-client-secret-888";
    let sentinel_exa = "exa-sentinel-search-key-777";

    let ai_json = json!({
        "ai": {
            "providers": {
                "custom-anthropic": {
                    "id": "custom-anthropic",
                    "type": "anthropic",
                    "name": "Anthropic",
                    "options": {
                        "baseURL": "https://api.anthropic.com/v1",
                        "apiKey": sentinel_ai_key
                    },
                    "models": {
                        "claude-sonnet-4": {
                            "id": "claude-sonnet-4",
                            "name": "Claude Sonnet 4",
                            "limit": { "context": 200000, "output": 8192 },
                            "variants": { "high": { "reasoningEffort": "high" } }
                        },
                        "claude-haiku-4": {
                            "id": "claude-haiku-4",
                            "name": "Claude Haiku 4",
                            "limit": { "context": 200000, "output": 8192 }
                        }
                    }
                }
            },
            "enabled_providers": ["custom-anthropic"],
            "defaultModel": {
                "provider": "custom-anthropic",
                "model": "claude-sonnet-4",
                "variant": "high"
            },
            "webSearch": {
                "exaApiKey": sentinel_exa,
                "tavilyApiKey": "tavily-sentinel-key"
            }
        }
    });
    std::fs::write(
        config_dir.join("ai.json"),
        serde_json::to_string_pretty(&ai_json).expect("ai json"),
    )
    .expect("write ai.json");

    let mcp_json = json!({
        "mcp": {
            "servers": {
                "healthy-srv": {
                    "enabled": true,
                    "transport": "http",
                    "url": "https://mcp.example.com/ok",
                    "auth": "bearer",
                    "bearer_token": sentinel_mcp_bearer
                },
                "broken-srv": {
                    "enabled": true,
                    "transport": "http",
                    "url": "https://mcp.example.com/fail",
                    "auth": "oauth",
                    "client_secret": sentinel_mcp_client
                },
                "off-srv": {
                    "enabled": false,
                    "transport": "stdio",
                    "command": "echo"
                }
            }
        }
    });
    std::fs::write(
        config_dir.join("mcp.json"),
        serde_json::to_string_pretty(&mcp_json).expect("mcp json"),
    )
    .expect("write mcp.json");

    let project_root = dir.join("repo-alpha");
    std::fs::create_dir_all(&project_root).expect("project dir");
    service.set_projects(vec![ProjectView {
        scope: "repo-alpha".into(),
        root: project_root.clone(),
        name: "repo-alpha".into(),
        trusted: true,
    }]);
    service.set_mcp_status(vec![
        McpStatusView {
            project: project_root.clone(),
            server: "healthy-srv".into(),
            status: "ready".into(),
            error: None,
        },
        McpStatusView {
            project: project_root,
            server: "broken-srv".into(),
            status: "failed".into(),
            error: Some("connection refused".into()),
        },
    ]);

    // 写入 SQLite 用量与 Todo 数据（含今天、昨天与 15 天前的记录，用于区分 7d 与 30d）。
    let db = Database::open(&db_path_for(&service)).expect("open db");
    let today = today_date();
    let yesterday = shift_date(&today, -1);
    let old_day = shift_date(&today, -15);
    let today_ms = db
        .local_day_start_ms(&today)
        .expect("ms")
        .expect("today ms")
        + 3_600_000;
    let yest_ms = db
        .local_day_start_ms(&yesterday)
        .expect("ms")
        .expect("yest ms")
        + 3_600_000;
    let old_ms = db
        .local_day_start_ms(&old_day)
        .expect("ms")
        .expect("old ms")
        + 3_600_000;

    // 插入 6 个不同模型以验证 Top 5 截断。
    for idx in 0..6 {
        let model_name = format!("model-{idx}");
        db.record_usage_log(&UsageLogInsert {
            external_id: format!("ulog-today-{idx}"),
            session_id: Some("ses-home".into()),
            workspace_id: None,
            purpose: UsagePurpose::Chat,
            provider: "Anthropic".into(),
            model: model_name,
            tokens: UsageTokens {
                input: 1000 * (idx + 1),
                output: 200 * (idx + 1),
                cache_read: 500,
                cache_write: 0,
            },
            rates: UsageRates {
                input_cost_usd: Some(0.01 * (idx + 1) as f64),
                output_cost_usd: Some(0.01),
                cache_read_cost_usd: Some(0.0),
                cache_write_cost_usd: Some(0.0),
                total_cost_usd: Some(0.01 * (idx + 2) as f64),
            },
            duration_ms: Some(400),
            status: UsageStatus::Success,
            error_message: None,
            created_at_ms: today_ms + idx * 1000,
        })
        .expect("insert today usage");
    }
    db.record_usage_log(&UsageLogInsert {
        external_id: "ulog-yest".into(),
        session_id: Some("ses-home".into()),
        workspace_id: None,
        purpose: UsagePurpose::Chat,
        provider: "Anthropic".into(),
        model: "model-5".into(),
        tokens: UsageTokens {
            input: 2000,
            output: 300,
            cache_read: 0,
            cache_write: 0,
        },
        rates: UsageRates {
            total_cost_usd: Some(0.05),
            ..UsageRates::default()
        },
        duration_ms: Some(500),
        status: UsageStatus::Success,
        error_message: None,
        created_at_ms: yest_ms,
    })
    .expect("insert yesterday usage");
    db.record_usage_log(&UsageLogInsert {
        external_id: "ulog-old".into(),
        session_id: Some("ses-home".into()),
        workspace_id: None,
        purpose: UsagePurpose::Chat,
        provider: "Anthropic".into(),
        model: "model-old".into(),
        tokens: UsageTokens {
            input: 5000,
            output: 500,
            cache_read: 0,
            cache_write: 0,
        },
        rates: UsageRates {
            total_cost_usd: Some(0.10),
            ..UsageRates::default()
        },
        duration_ms: Some(600),
        status: UsageStatus::Success,
        error_message: None,
        created_at_ms: old_ms,
    })
    .expect("insert old usage");

    // 写入 6 条待办（含 1 条逾期 P0 + 5 条今日）验证 5 条上限与状态统计。
    let overdue = TodoRecord::new_on(
        &yesterday,
        "overdue-p0",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    db.save_todo(&overdue).expect("save overdue");
    for idx in 0..5 {
        let status = if idx == 0 {
            TodoStatus::InProgress
        } else if idx == 4 {
            TodoStatus::Done
        } else {
            TodoStatus::Todo
        };
        let record = TodoRecord::new_on(
            &today,
            format!("today-task-{idx}"),
            status,
            TodoPriority::P1,
            idx as i64,
        );
        db.save_todo(&record).expect("save today todo");
    }

    let resp_7d = request(
        port,
        &get(&format!("/api/home?token={token}&usageRange=7d")),
    )
    .await;
    assert_eq!(status(&resp_7d), 200);
    let raw_body = body(&resp_7d);
    for secret in [
        sentinel_ai_key,
        sentinel_mcp_bearer,
        sentinel_mcp_client,
        sentinel_exa,
        "tavily-sentinel-key",
    ] {
        assert!(
            !raw_body.contains(secret),
            "home overview must never leak secret `{secret}`"
        );
    }

    let payload_7d: Value = serde_json::from_str(raw_body).expect("json 7d");
    assert_eq!(payload_7d["heatmap"]["activeDays"], 3);
    assert_eq!(payload_7d["heatmap"]["currentStreak"], 2);
    assert_eq!(payload_7d["heatmap"]["totalRequests"], 8);
    assert_eq!(payload_7d["usage"]["range"], "7d");
    assert_eq!(payload_7d["usage"]["summary"]["requestCount"], 7);
    assert_eq!(
        payload_7d["usage"]["topModels"].as_array().map(Vec::len),
        Some(5),
        "top models capped at 5"
    );
    assert_eq!(payload_7d["todo"]["summary"]["overdue"], 1);
    assert_eq!(payload_7d["todo"]["summary"]["inProgress"], 1);
    assert_eq!(payload_7d["todo"]["summary"]["done"], 1);
    assert_eq!(
        payload_7d["todo"]["items"].as_array().map(Vec::len),
        Some(5),
        "focus queue capped at 5 open items"
    );
    assert_eq!(payload_7d["todo"]["items"][0]["text"], "overdue-p0");

    assert_eq!(
        payload_7d["settings"]["errors"].as_array().map(Vec::len),
        Some(0),
        "valid configs should produce no settings errors: {}",
        payload_7d["settings"]["errors"]
    );
    assert_eq!(
        payload_7d["settings"]["defaultModel"]["model"],
        "claude-sonnet-4"
    );
    assert_eq!(payload_7d["settings"]["providers"]["enabled"], 1);
    assert_eq!(payload_7d["settings"]["providers"]["totalModels"], 2);
    assert_eq!(payload_7d["settings"]["mcp"]["total"], 3);
    assert_eq!(payload_7d["settings"]["mcp"]["ready"], 1);
    assert_eq!(payload_7d["settings"]["mcp"]["failed"], 1);
    assert_eq!(payload_7d["settings"]["mcp"]["disabled"], 1);
    assert_eq!(
        payload_7d["settings"]["mcp"]["servers"][0]["name"], "broken-srv",
        "failed server sorted first for visibility"
    );

    // 切换 30d 应把 15 天前的记录纳入 Usage 统计。
    let resp_30d = request(
        port,
        &get(&format!("/api/home?token={token}&usageRange=30d")),
    )
    .await;
    assert_eq!(status(&resp_30d), 200);
    let payload_30d: Value = serde_json::from_str(body(&resp_30d)).expect("json 30d");
    assert_eq!(payload_30d["usage"]["range"], "30d");
    assert_eq!(payload_30d["usage"]["summary"]["requestCount"], 8);

    service.shutdown();
}

#[tokio::test]
async fn home_api_degrades_gracefully_when_sandbox_config_is_corrupted() {
    let (service, _events, _dir) = start_home_service("corrupt-sandbox").await;
    let port = service.port();
    let token = service.token().to_string();
    let config_dir = service.user_root_for_tests().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(config_dir.join("sandbox.json"), "{ invalid json").expect("corrupt sandbox");

    let resp = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&resp), 200);
    let payload: Value = serde_json::from_str(body(&resp)).expect("valid json");
    assert!(
        payload["settings"]["sandbox"]["warning"]
            .as_str()
            .is_some_and(|w| !w.is_empty()),
        "corrupted sandbox config surfaces warning without failing home overview"
    );
    assert!(payload["heatmap"]["error"].is_null());
    assert!(payload["usage"]["error"].is_null());
    assert!(payload["todo"]["error"].is_null());

    service.shutdown();
}

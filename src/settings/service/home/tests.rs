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

    let bad_unified = request(port, &get(&format!("/api/home?token={token}&range=14d"))).await;
    assert_eq!(status(&bad_unified), 422);

    let blank = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&blank), 200);
    let payload: Value = serde_json::from_str(body(&blank)).expect("valid json");
    assert_eq!(payload["range"], "today");
    assert_eq!(payload["usageRange"], "today");
    assert_eq!(payload["usage"]["range"], "today");
    assert_eq!(payload["todo"]["range"], "today");
    assert_eq!(payload["todo"]["rangeDays"], 1);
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
    let today_start = db
        .local_day_start_ms(&today)
        .expect("ms")
        .expect("today ms");
    let now_ms = crate::db::now_ms();
    // 凌晨 00:00–01:00 跑测时避免 `+1h` 落到未来而被 `end_time_ms = now_ms` 滤掉。
    let today_ms = (today_start + 3_600_000)
        .min(now_ms.saturating_sub(10_000))
        .max(today_start);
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

    // 写入 9 条待办（含 1 条逾期 P0 + 7 条未完成今日 + 1 条已完成今日）验证 6 条上限与状态统计。
    let overdue = TodoRecord::new_on(
        &yesterday,
        "overdue-p0",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    db.save_todo(&overdue).expect("save overdue");
    for idx in 0..8 {
        let status = if idx == 0 {
            TodoStatus::InProgress
        } else if idx == 7 {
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
    assert_eq!(payload_7d["todo"]["summary"]["todayOpen"], 7);
    assert_eq!(payload_7d["todo"]["summary"]["inProgress"], 1);
    assert_eq!(payload_7d["todo"]["summary"]["done"], 1);
    assert_eq!(
        payload_7d["todo"]["items"].as_array().map(Vec::len),
        Some(6),
        "focus queue capped at 6 open items"
    );
    assert_eq!(
        payload_7d["todo"]["items"][0]["text"], "today-task-0",
        "in_progress leads the focus queue before higher-priority todo"
    );
    assert!(
        payload_7d["todo"]["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["text"] == "overdue-p0")),
        "逾期 P0 仍应出现在焦点队列中"
    );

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

    // 默认 range=today：Usage 仅统计当日，Todo Completion 仅统计当日，Focus Todos 含今日 + 逾期。
    let resp_today = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&resp_today), 200);
    let payload_today: Value = serde_json::from_str(body(&resp_today)).expect("json today");
    assert_eq!(payload_today["range"], "today");
    assert_eq!(payload_today["usage"]["range"], "today");
    assert_eq!(payload_today["usage"]["summary"]["requestCount"], 6);
    assert_eq!(payload_today["todo"]["range"], "today");
    assert_eq!(payload_today["todo"]["rangeDays"], 1);
    assert_eq!(payload_today["todo"]["summary"]["total"], 8);
    assert_eq!(payload_today["todo"]["summary"]["done"], 1);
    assert_eq!(payload_today["todo"]["summary"]["inProgress"], 1);
    assert_eq!(payload_today["heatmap"]["activeDays"], 3);
    assert_eq!(payload_today["heatmap"]["totalRequests"], 8);
    assert!(
        payload_today["todo"]["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["text"] == "overdue-p0")),
        "Today 模式下逾期 P0 仍应出现在焦点队列中"
    );

    // range 为空串时应正确回退到兼容参数 usageRange=30d。
    let resp_fallback = request(
        port,
        &get(&format!("/api/home?token={token}&range=&usageRange=30d")),
    )
    .await;
    assert_eq!(status(&resp_fallback), 200);
    let payload_fallback: Value =
        serde_json::from_str(body(&resp_fallback)).expect("json fallback");
    assert_eq!(payload_fallback["range"], "30d");
    assert_eq!(payload_fallback["usage"]["summary"]["requestCount"], 8);

    // 切换 30d 应把 15 天前的记录纳入 Usage 统计，且支持新参数 `range=30d`。
    let resp_30d = request(port, &get(&format!("/api/home?token={token}&range=30d"))).await;
    assert_eq!(status(&resp_30d), 200);
    let payload_30d: Value = serde_json::from_str(body(&resp_30d)).expect("json 30d");
    assert_eq!(payload_30d["range"], "30d");
    assert_eq!(payload_30d["usage"]["range"], "30d");
    assert_eq!(payload_30d["todo"]["range"], "30d");
    assert_eq!(payload_30d["todo"]["rangeDays"], 30);
    assert_eq!(payload_30d["usage"]["summary"]["requestCount"], 8);
    assert_eq!(payload_30d["heatmap"]["totalRequests"], 8);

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
    assert!(
        payload["settings"]["errors"]
            .as_array()
            .is_some_and(|errs| errs.iter().any(|e| {
                e.as_str()
                    .is_some_and(|msg| msg.starts_with("sandbox config:"))
            })),
        "sandbox warning also surfaced in settings.errors: {}",
        payload["settings"]["errors"]
    );
    assert!(payload["heatmap"]["error"].is_null());
    assert!(payload["usage"]["error"].is_null());
    assert!(payload["todo"]["error"].is_null());

    service.shutdown();
}

#[tokio::test]
async fn home_api_redacts_connect_secrets_and_deduplicates_enabled_providers() {
    let (service, _events, _dir) = start_home_service("connect-dedup").await;
    let port = service.port();
    let token = service.token().to_string();
    let config_dir = service.user_root_for_tests().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");

    let sentinel_preset_key = "sk-sentinel-connect-apikey-111";
    let sentinel_oauth_access = "oauth-sentinel-access-token-222";
    let sentinel_oauth_refresh = "oauth-sentinel-refresh-token-333";

    let connect_json = json!({
        "providers": {
            "openai": {
                "id": "openai",
                "enabled": true,
                "apiKey": sentinel_preset_key
            },
            "anthropic": {
                "id": "anthropic",
                "enabled": true,
                "oauth": {
                    "methodId": "oauth",
                    "accessToken": sentinel_oauth_access,
                    "refreshToken": sentinel_oauth_refresh,
                    "accountLabel": "test-user"
                }
            }
        }
    });
    std::fs::write(
        config_dir.join("connect.json"),
        serde_json::to_string_pretty(&connect_json).expect("connect json"),
    )
    .expect("write connect.json");

    let ai_json = json!({
        "ai": {
            "providers": {
                "custom-one": {
                    "id": "custom-one",
                    "type": "openai-compatible",
                    "name": "Custom One",
                    "options": {
                        "baseURL": "https://custom.invalid/v1",
                        "apiKey": "sk-custom-secret-444"
                    },
                    "models": {
                        "m1": { "id": "m1", "name": "Model 1" }
                    }
                }
            },
            "enabled_providers": ["custom-one", "custom-one"]
        }
    });
    std::fs::write(
        config_dir.join("ai.json"),
        serde_json::to_string_pretty(&ai_json).expect("ai json"),
    )
    .expect("write ai.json");

    let resp = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&resp), 200);
    let raw_body = body(&resp);
    for secret in [
        sentinel_preset_key,
        sentinel_oauth_access,
        sentinel_oauth_refresh,
        "sk-custom-secret-444",
    ] {
        assert!(
            !raw_body.contains(secret),
            "connect/ai secret `{secret}` must never leak"
        );
    }

    let payload: Value = serde_json::from_str(raw_body).expect("valid json");
    let total = payload["settings"]["providers"]["total"]
        .as_u64()
        .expect("total providers");
    let enabled = payload["settings"]["providers"]["enabled"]
        .as_u64()
        .expect("enabled providers");
    assert!(
        enabled <= total,
        "duplicate enabledProviders must not make enabled ({enabled}) exceed total ({total})"
    );
    assert!(
        payload["settings"]["providers"]["connectedPresets"]
            .as_u64()
            .is_some_and(|n| n >= 2),
        "connectedPresets counts both connect.json providers"
    );

    service.shutdown();
}

#[tokio::test]
async fn home_api_preserves_connect_presets_when_ai_json_is_malformed() {
    let (service, _events, _dir) = start_home_service("bad-ai-keep-connect").await;
    let port = service.port();
    let token = service.token().to_string();
    let config_dir = service.user_root_for_tests().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");

    std::fs::write(config_dir.join("ai.json"), "{ invalid ai json").expect("write bad ai.json");
    let connect_json = json!({
        "providers": {
            "openai": {
                "id": "openai",
                "enabled": true,
                "apiKey": "sk-connect-still-works-555"
            }
        }
    });
    std::fs::write(
        config_dir.join("connect.json"),
        serde_json::to_string_pretty(&connect_json).expect("connect json"),
    )
    .expect("write connect.json");

    let resp = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&resp), 200);
    let raw_body = body(&resp);
    assert!(!raw_body.contains("sk-connect-still-works-555"));

    let payload: Value = serde_json::from_str(raw_body).expect("valid json");
    assert!(
        payload["settings"]["errors"]
            .as_array()
            .is_some_and(|errs| errs
                .iter()
                .any(|e| { e.as_str().is_some_and(|msg| msg.starts_with("ai config:")) })),
        "malformed ai.json reported in settings.errors: {}",
        payload["settings"]["errors"]
    );
    assert!(
        payload["settings"]["providers"]["total"]
            .as_u64()
            .is_some_and(|n| n >= 1),
        "connect.json preset provider preserved despite malformed ai.json"
    );
    assert!(
        payload["settings"]["providers"]["enabled"]
            .as_u64()
            .is_some_and(|n| n >= 1),
        "connect.json preset remains enabled"
    );
    assert!(
        payload["settings"]["providers"]["totalModels"]
            .as_u64()
            .is_some_and(|n| n > 0),
        "connect.json preset models preserved"
    );

    service.shutdown();
}

#[tokio::test]
async fn home_api_surfaces_corrupted_project_mcp_and_skills_configs_in_errors() {
    let (service, _events, dir) = start_home_service("bad-mcp-skills").await;
    let port = service.port();
    let token = service.token().to_string();
    let user_root = service.user_root_for_tests();
    let config_dir = user_root.join("config");

    let project_root = dir.join("repo-broken");
    std::fs::create_dir_all(&project_root).expect("project dir");
    let scope = crate::platform::path_text::scope_dir_name(&project_root).expect("scope");
    service.set_projects(vec![ProjectView {
        scope: scope.clone(),
        root: project_root,
        name: "repo-broken".into(),
        trusted: true,
    }]);

    let project_mcp_dir = config_dir.join("mcp").join("projects");
    std::fs::create_dir_all(&project_mcp_dir).expect("project mcp dir");
    std::fs::write(project_mcp_dir.join(format!("{scope}.json")), "{ bad mcp")
        .expect("corrupt project mcp");
    std::fs::write(config_dir.join("skills.json"), "{ bad skills").expect("corrupt skills.json");

    let resp = request(port, &get(&format!("/api/home?token={token}"))).await;
    assert_eq!(status(&resp), 200);
    let payload: Value = serde_json::from_str(body(&resp)).expect("valid json");
    let errors = payload["settings"]["errors"]
        .as_array()
        .expect("settings.errors array");
    let expected_mcp_prefix = format!("mcp ({scope}):");
    assert!(
        errors.iter().any(|e| {
            e.as_str()
                .is_some_and(|msg| msg.starts_with(&expected_mcp_prefix))
        }),
        "corrupted project mcp.json surfaced in settings.errors: {errors:?}"
    );
    assert!(
        errors.iter().any(|e| {
            e.as_str()
                .is_some_and(|msg| msg.starts_with("skills config:"))
        }),
        "corrupted skills.json surfaced in settings.errors: {errors:?}"
    );
    assert!(
        payload["settings"]["skills"]["errors"]
            .as_u64()
            .is_some_and(|n| n >= 1),
        "skills.errors reflects corrupted skills.json"
    );

    service.shutdown();
}

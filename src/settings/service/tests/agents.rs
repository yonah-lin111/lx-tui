use super::super::tests_helpers::{body, get, request, status, write};
use super::start;

#[tokio::test]
async fn agents_api_enforces_auth_returns_four_cards_and_validates_inputs() {
    let (service, _rx, dir) = start("agents-api").await;
    let port = service.port();
    let token = service.token().to_string();

    // 1. 缺 token 与跨源写操作必须被 403 拒绝。
    let no_tok = request(port, &get("/api/agents")).await;
    assert_eq!(status(&no_tok), 403);

    let bad_origin = request(
        port,
        &write(
            "POST",
            &format!("/api/agents/action?token={token}"),
            r#"{"target":"codex-acp","action":"install"}"#,
            Some("https://evil.example"),
        ),
    )
    .await;
    assert_eq!(status(&bad_origin), 403);

    // 2. GET /api/agents 返回固定 4 张卡片且含完整字段。
    let res = request(port, &get(&format!("/api/agents?token={token}"))).await;
    assert_eq!(status(&res), 200);
    let parsed: serde_json::Value = serde_json::from_str(body(&res)).expect("agents json");
    let cards = parsed["agents"].as_array().expect("agents array");
    assert_eq!(cards.len(), 4);
    let ids: Vec<&str> = cards.iter().filter_map(|c| c["id"].as_str()).collect();
    assert_eq!(ids, vec!["opencode", "codex", "claude", "agy"]);
    assert!(cards[0]["adapter"].is_null());
    assert_eq!(cards[0]["acpMode"], "native");
    assert_eq!(cards[0]["acpTypeLabel"], "Built-in ACP (opencode acp)");
    assert_eq!(cards[1]["acpMode"], "adapter");
    assert_eq!(cards[1]["acpTypeLabel"], "External ACP Adapter (codex-acp)");
    assert_eq!(cards[1]["adapter"]["targetId"], "codex-acp");
    assert_eq!(cards[2]["adapter"]["targetId"], "claude-agent-acp");
    assert!(cards[1]["cli"]["installCommand"].is_string());

    // 3. 非法 target 返回 400。
    let bad_target = request(
        port,
        &write(
            "POST",
            &format!("/api/agents/action?token={token}"),
            r#"{"target":"rm -rf /","action":"install"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&bad_target), 400);

    // 4. 不存在的 job id 返回 404。
    let missing_job = request(
        port,
        &get(&format!("/api/agents/jobs/job_nonexistent?token={token}")),
    )
    .await;
    assert_eq!(status(&missing_job), 404);

    let missing_cancel = request(
        port,
        &write(
            "POST",
            &format!("/api/agents/jobs/job_nonexistent/cancel?token={token}"),
            "{}",
            None,
        ),
    )
    .await;
    assert_eq!(status(&missing_cancel), 404);

    // 5. POST /api/agents/check-updates 非法 JSON body 返回 400。
    let bad_check = request(
        port,
        &write(
            "POST",
            &format!("/api/agents/check-updates?token={token}"),
            "{not-json",
            None,
        ),
    )
    .await;
    assert_eq!(status(&bad_check), 400);

    let _ = std::fs::remove_dir_all(&dir);
}

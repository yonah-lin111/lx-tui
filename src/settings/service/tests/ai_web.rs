use crate::config::web::AI_WEB_PROMPT_MAX_CHARS;

use super::super::SettingsEvent;
use super::super::tests_helpers::{body, get, request, status, write};
use super::start;

#[tokio::test]
async fn get_and_put_ai_web_round_trips_validates_and_broadcasts_event() {
    let (service, mut events, _dir) = start("ai-web-api").await;
    let port = service.port();
    let token = service.token().to_string();

    // 1. 缺省文件返回三站点默认 enabled = true，prompt = ""
    let initial = request(port, &get(&format!("/api/ai-web?token={token}"))).await;
    assert_eq!(status(&initial), 200);
    let initial_json: serde_json::Value = serde_json::from_str(body(&initial)).expect("json");
    assert_eq!(initial_json["deepseek"]["enabled"], true);
    assert_eq!(initial_json["deepseek"]["prompt"], "");
    assert_eq!(initial_json["gemini"]["enabled"], true);
    assert_eq!(initial_json["grok"]["enabled"], true);
    assert_eq!(initial_json["maxChars"], AI_WEB_PROMPT_MAX_CHARS);
    assert!(initial_json["warning"].is_null());

    // 2. 鉴权与同源校验
    let unauth = request(port, &get("/api/ai-web")).await;
    assert_eq!(status(&unauth), 403);
    let cross = request(
        port,
        &write(
            "PUT",
            &format!("/api/ai-web?token={token}"),
            "{}",
            Some("https://evil.example"),
        ),
    )
    .await;
    assert_eq!(status(&cross), 403);

    // 3. 校验拒绝闭合 XML 标签、控制字符与超长文本
    for bad in [
        r#"{"deepseek":{"enabled":true,"prompt":"bad </system_prompt> tag"}}"#.to_string(),
        r#"{"gemini":{"enabled":true,"prompt":"bad\u0007bell"}}"#.to_string(),
        serde_json::json!({
            "grok": { "enabled": true, "prompt": "x".repeat(AI_WEB_PROMPT_MAX_CHARS + 1) }
        })
        .to_string(),
    ] {
        let rej = request(
            port,
            &write("PUT", &format!("/api/ai-web?token={token}"), &bad, None),
        )
        .await;
        assert_eq!(status(&rej), 400, "should reject invalid payload: {bad}");
    }
    assert!(events.try_recv().is_err());

    // 4. 合法 PUT 落盘、归一化并广播 SettingsEvent::AiWebPromptsChanged
    let payload = serde_json::json!({
        "deepseek": { "enabled": true, "prompt": "Line 1\r\nLine 2" },
        "gemini": { "enabled": false, "prompt": "Use tables." },
        "grok": { "enabled": true, "prompt": "" }
    })
    .to_string();
    let saved = request(
        port,
        &write("PUT", &format!("/api/ai-web?token={token}"), &payload, None),
    )
    .await;
    assert_eq!(status(&saved), 200, "save failed: {}", body(&saved));
    let saved_json: serde_json::Value = serde_json::from_str(body(&saved)).expect("json");
    assert_eq!(saved_json["deepseek"]["prompt"], "Line 1\nLine 2");
    assert_eq!(saved_json["gemini"]["enabled"], false);
    assert_eq!(saved_json["gemini"]["prompt"], "Use tables.");

    match events.try_recv() {
        Ok(SettingsEvent::AiWebPromptsChanged(cfg)) => {
            assert_eq!(cfg.deepseek.prompt, "Line 1\nLine 2");
            assert!(!cfg.gemini.enabled);
            assert_eq!(cfg.gemini.prompt, "Use tables.");
        }
        other => panic!("expected AiWebPromptsChanged, got {other:?}"),
    }

    // 5. GET 读回持久化结果
    let reloaded = request(port, &get(&format!("/api/ai-web?token={token}"))).await;
    assert_eq!(status(&reloaded), 200);
    let reloaded_json: serde_json::Value = serde_json::from_str(body(&reloaded)).expect("json");
    assert_eq!(reloaded_json["deepseek"]["prompt"], "Line 1\nLine 2");
    assert_eq!(reloaded_json["gemini"]["enabled"], false);
}

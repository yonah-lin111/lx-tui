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

#[tokio::test]
async fn put_ai_web_partial_patch_preserves_other_sites_on_disk() {
    let (service, mut events, _dir) = start("ai-web-partial-patch").await;
    let port = service.port();
    let token = service.token().to_string();

    let initial_payload = serde_json::json!({
        "deepseek": { "enabled": false, "prompt": "Keep DeepSeek" },
        "gemini": { "enabled": true, "prompt": "Old Gemini" },
        "grok": { "enabled": false, "prompt": "Keep Grok" }
    })
    .to_string();
    let initial = request(
        port,
        &write(
            "PUT",
            &format!("/api/ai-web?token={token}"),
            &initial_payload,
            None,
        ),
    )
    .await;
    assert_eq!(status(&initial), 200);
    let _ = events.try_recv();

    let patch_payload = serde_json::json!({
        "gemini": { "enabled": false, "prompt": "Only gemini" }
    })
    .to_string();
    let patched = request(
        port,
        &write(
            "PUT",
            &format!("/api/ai-web?token={token}"),
            &patch_payload,
            None,
        ),
    )
    .await;
    assert_eq!(status(&patched), 200, "patch failed: {}", body(&patched));
    let patched_json: serde_json::Value = serde_json::from_str(body(&patched)).expect("json");
    assert_eq!(patched_json["deepseek"]["enabled"], false);
    assert_eq!(patched_json["deepseek"]["prompt"], "Keep DeepSeek");
    assert_eq!(patched_json["gemini"]["enabled"], false);
    assert_eq!(patched_json["gemini"]["prompt"], "Only gemini");
    assert_eq!(patched_json["grok"]["enabled"], false);
    assert_eq!(patched_json["grok"]["prompt"], "Keep Grok");

    match events.try_recv() {
        Ok(SettingsEvent::AiWebPromptsChanged(cfg)) => {
            assert!(!cfg.deepseek.enabled);
            assert_eq!(cfg.deepseek.prompt, "Keep DeepSeek");
            assert!(!cfg.gemini.enabled);
            assert_eq!(cfg.gemini.prompt, "Only gemini");
            assert!(!cfg.grok.enabled);
            assert_eq!(cfg.grok.prompt, "Keep Grok");
        }
        other => panic!("expected AiWebPromptsChanged, got {other:?}"),
    }

    let reloaded = request(port, &get(&format!("/api/ai-web?token={token}"))).await;
    assert_eq!(status(&reloaded), 200);
    let reloaded_json: serde_json::Value = serde_json::from_str(body(&reloaded)).expect("json");
    assert_eq!(reloaded_json["deepseek"]["prompt"], "Keep DeepSeek");
    assert_eq!(reloaded_json["gemini"]["prompt"], "Only gemini");
    assert_eq!(reloaded_json["grok"]["prompt"], "Keep Grok");
}

#[tokio::test]
async fn put_ai_web_accepts_large_multibyte_prompts_over_256kib() {
    let (service, _events, _dir) = start("ai-web-large-utf8").await;
    let port = service.port();
    let token = service.token().to_string();

    let large_prompt = "中".repeat(30_000);
    let payload = serde_json::json!({
        "deepseek": { "enabled": true, "prompt": large_prompt },
        "gemini": { "enabled": true, "prompt": large_prompt },
        "grok": { "enabled": true, "prompt": large_prompt }
    })
    .to_string();
    assert!(
        payload.len() > 260 * 1024,
        "expected payload > 260 KiB, got {} bytes",
        payload.len()
    );

    let saved = request(
        port,
        &write("PUT", &format!("/api/ai-web?token={token}"), &payload, None),
    )
    .await;
    assert_eq!(
        status(&saved),
        200,
        "large UTF-8 PUT failed: {}",
        body(&saved)
    );
    let saved_json: serde_json::Value = serde_json::from_str(body(&saved)).expect("json");
    for site in ["deepseek", "gemini", "grok"] {
        assert_eq!(
            saved_json[site]["prompt"]
                .as_str()
                .expect("prompt string")
                .chars()
                .count(),
            30_000
        );
    }
}

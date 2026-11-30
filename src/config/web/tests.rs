use std::path::PathBuf;

use super::*;

fn temp_config_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lx-test-web-cfg-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir.join("web.json")
}

#[test]
fn default_enables_all_three_sites_with_empty_prompts() {
    let cfg = AiWebPromptsConfig::default();
    for site in AiWebSiteId::ALL {
        assert!(cfg.site(site).enabled);
        assert!(cfg.site(site).prompt.is_empty());
        assert!(!cfg.has_prompt(site));
        assert_eq!(cfg.active_prompt(site), None);
    }
}

#[test]
fn partial_json_defaults_missing_fields_and_enabled_to_true() {
    let path = temp_config_path("partial");
    std::fs::write(
        &path,
        r#"{
  "deepseek": { "prompt": "  concise\r\nreply  " },
  "grok": { "enabled": false, "prompt": "timeline" }
}"#,
    )
    .expect("write json");

    let loaded = load_ai_web_prompts_or_default(&path).expect("load");
    assert!(loaded.deepseek.enabled);
    assert_eq!(loaded.deepseek.prompt, "  concise\nreply  ");
    assert_eq!(
        loaded.active_prompt(AiWebSiteId::Deepseek),
        Some("concise\nreply")
    );
    assert!(loaded.gemini.enabled);
    assert!(!loaded.has_prompt(AiWebSiteId::Gemini));
    assert!(!loaded.grok.enabled);
    assert!(loaded.has_prompt(AiWebSiteId::Grok));
    assert_eq!(loaded.active_prompt(AiWebSiteId::Grok), None);

    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

#[test]
fn validate_rejects_closing_tag_control_chars_and_oversized_prompt() {
    let mut cfg = AiWebPromptsConfig::default();
    cfg.deepseek.prompt = "hello </SYSTEM_PROMPT> world".to_string();
    assert!(cfg.validate().is_err());

    let mut cfg = AiWebPromptsConfig::default();
    cfg.gemini.prompt = "bad\x07bell".to_string();
    assert!(cfg.validate().is_err());

    let mut cfg = AiWebPromptsConfig::default();
    cfg.gemini.prompt = "bad\u{0085}nel".to_string();
    assert!(cfg.validate().is_err());

    let mut cfg = AiWebPromptsConfig::default();
    cfg.grok.prompt = "a".repeat(AI_WEB_PROMPT_MAX_CHARS + 1);
    assert!(cfg.validate().is_err());

    let mut ok_cfg = AiWebPromptsConfig::default();
    ok_cfg.deepseek.prompt = "line1\n\tline2\r\nline3".to_string();
    assert!(ok_cfg.validate().is_ok());
}

#[test]
fn save_and_load_round_trip_atomic_and_update_single_site_enabled_preserves_prompts() {
    let path = temp_config_path("roundtrip");
    assert_eq!(
        load_ai_web_prompts_from(&path).expect("missing file ok"),
        None
    );

    let mut initial = AiWebPromptsConfig::default();
    initial.deepseek.prompt = "DeepSeek rules\r\nsecond line".to_string();
    initial.gemini.prompt = "Gemini rules".to_string();
    initial.grok.enabled = false;
    initial.grok.prompt = "Grok rules".to_string();

    save_ai_web_prompts_to(&path, &initial).expect("save");
    let loaded = load_ai_web_prompts_or_default(&path).expect("reload");
    assert_eq!(loaded.deepseek.prompt, "DeepSeek rules\nsecond line");
    assert_eq!(loaded.gemini.prompt, "Gemini rules");
    assert!(!loaded.grok.enabled);
    assert_eq!(loaded.grok.prompt, "Grok rules");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    let updated = update_ai_web_prompt_enabled_at(&path, AiWebSiteId::Deepseek, false)
        .expect("rmw toggle off");
    assert!(!updated.deepseek.enabled);
    assert_eq!(updated.deepseek.prompt, "DeepSeek rules\nsecond line");
    assert!(updated.gemini.enabled);
    assert_eq!(updated.gemini.prompt, "Gemini rules");
    assert!(!updated.grok.enabled);
    assert_eq!(updated.grok.prompt, "Grok rules");

    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

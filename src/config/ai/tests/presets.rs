//! 预设目录测试：A-Z 排序、协议映射、模型合法性与 Base URL 展开。

use std::collections::BTreeMap;

pub use super::super::presets::*;
use super::{ModelConfig, ModelTransport, ProviderTransport};

#[test]
fn presets_are_sorted_by_name_case_insensitively() {
    let presets = all_presets();
    assert_eq!(
        presets.len(),
        BUILTIN_PROVIDER_IDS.len(),
        "预设目录应与 30 家内置白名单严格 1:1 对应"
    );
    assert_eq!(presets.len(), 30);
    let actual_ids: std::collections::BTreeSet<&str> = presets.iter().map(|p| p.id).collect();
    let expected_ids: std::collections::BTreeSet<&str> =
        BUILTIN_PROVIDER_IDS.iter().copied().collect();
    assert_eq!(actual_ids, expected_ids);
    for pair in presets.windows(2) {
        let left = pair[0].name.to_ascii_lowercase();
        let right = pair[1].name.to_ascii_lowercase();
        assert!(
            left <= right,
            "预设未按名称 A-Z 排序: {} ({}) > {} ({})",
            pair[0].name,
            pair[0].id,
            pair[1].name,
            pair[1].id
        );
    }
}

#[test]
fn preset_ids_are_unique() {
    let mut ids = std::collections::BTreeSet::new();
    for preset in all_presets() {
        assert!(ids.insert(preset.id), "重复的预设 ID: {}", preset.id);
    }
}

#[test]
fn preset_base_urls_are_http_or_templates() {
    for preset in all_presets() {
        if preset.default_base_url.contains("${") {
            assert!(
                preset.default_base_url.starts_with("https://"),
                "{} has a malformed template base URL",
                preset.id
            );
            continue;
        }
        super::validate_base_url(preset.default_base_url)
            .unwrap_or_else(|error| panic!("{} has an invalid base URL: {error}", preset.id));
    }
}

#[test]
fn core_presets_exist_with_expected_transports() {
    let cases = [
        ("openai", ProviderTransport::Openai),
        ("anthropic", ProviderTransport::Anthropic),
        ("google", ProviderTransport::Google),
        ("deepseek", ProviderTransport::OpenaiCompatible),
        ("opencode", ProviderTransport::Openai),
        ("opencode-go", ProviderTransport::OpenaiCompatible),
        ("github-copilot", ProviderTransport::Openai),
        ("openrouter", ProviderTransport::OpenaiCompatible),
        ("azure", ProviderTransport::OpenaiCompatible),
        ("lmstudio", ProviderTransport::OpenaiCompatible),
    ];
    for (id, transport) in cases {
        let preset = find_preset(id).unwrap_or_else(|| panic!("missing preset {id}"));
        assert_eq!(preset.transport, transport, "preset {id}");
    }
    for removed in [
        "amazon-bedrock",
        "google-vertex",
        "cloudflare-ai-gateway",
        "gitlab",
        "digitalocean",
        "poe",
    ] {
        assert!(
            find_preset(removed).is_none(),
            "非主流预设 {removed} 应剔除"
        );
    }
}

#[test]
fn catalog_models_are_valid_for_runtime_validation() {
    for preset in all_presets() {
        let models = default_models_for_preset(preset.id);
        assert!(!models.is_empty(), "preset {} has no models", preset.id);
        for (key, model) in &models {
            assert_eq!(&model.id, key, "model key mismatch on {}", preset.id);
            if let Some(variant) = &model.variant {
                assert!(
                    model.variants.contains_key(variant),
                    "{}/{} default variant {variant} missing",
                    preset.id,
                    model.id
                );
            }
            for value in model.variants.values() {
                assert!(value.is_object(), "variant value must be an object");
            }
            if preset.transport == ProviderTransport::Openai {
                assert_ne!(
                    model.transport,
                    Some(ModelTransport::OpenaiCompatible),
                    "{}/{} uses forbidden openai-compatible transport",
                    preset.id,
                    model.id
                );
            }
            assert!(
                model
                    .limit
                    .is_none_or(|limit| limit.context > 0 || limit.output > 0),
                "{}/{} has an empty limit",
                preset.id,
                model.id
            );
            assert!(
                model
                    .modalities
                    .as_ref()
                    .and_then(|value| value.get("output"))
                    .is_some_and(|value| value.is_array()),
                "{}/{} missing output modalities",
                preset.id,
                model.id
            );
        }
    }
}

#[test]
fn responses_models_declare_responses_transport() {
    let openai = find_preset("openai").expect("openai");
    let models = default_models_for_preset(openai.id);
    assert!(
        models
            .values()
            .all(|model| model.transport == Some(ModelTransport::OpenaiResponses)),
        "OpenAI responses 模型必须显式声明 openai-responses"
    );
}

#[test]
fn preset_auth_methods_match_opencode() {
    let opencode = find_preset("opencode").expect("opencode");
    assert_eq!(opencode.name, "OpenCode Zen");
    let oauth = opencode
        .oauth_methods()
        .next()
        .and_then(PresetAuthMethod::oauth_flow)
        .expect("opencode oauth");
    assert!(matches!(
        oauth,
        OAuthFlowKind::DeviceCode {
            device_code_url: "https://opencode.ai/console/auth/device/code",
            token_url: "https://opencode.ai/console/auth/device/token",
            client_id: "opencode-cli",
            scope: "model.request",
        }
    ));
    assert!(opencode.api_key_method().is_some());

    let openai = find_preset("openai").expect("openai");
    let flows: Vec<OAuthFlowKind> = openai
        .oauth_methods()
        .filter_map(PresetAuthMethod::oauth_flow)
        .collect();
    assert!(flows.iter().any(|flow| matches!(
        flow,
        OAuthFlowKind::BrowserPkce {
            fixed_port: Some(1455),
            client_id: "app_EMoamEEZ73f0CkXaXp7hrann",
            ..
        }
    )));
    assert!(flows.iter().any(|flow| matches!(
        flow,
        OAuthFlowKind::DeviceCode {
            device_code_url: "https://auth.openai.com/api/accounts/deviceauth/usercode",
            token_url: "https://auth.openai.com/api/accounts/deviceauth/token",
            ..
        }
    )));

    let copilot = find_preset("github-copilot").expect("copilot");
    let method = copilot.methods.first().expect("copilot method");
    assert_eq!(method.id(), "device");
    assert_eq!(method.form().len(), 2);
    assert_eq!(method.form()[0].key, "deploymentType");
    assert_eq!(
        method.form()[1].when_eq,
        Some(("deploymentType", "enterprise"))
    );
    assert!(
        method.form()[0]
            .options
            .iter()
            .any(|option| option.value == "enterprise")
    );

    for id in ["openai", "xai", "github-copilot", "opencode", "opencode-go"] {
        assert!(
            find_preset(id).is_some_and(PresetProviderSpec::supports_oauth),
            "{id}"
        );
    }
    assert_eq!(
        find_preset("azure")
            .expect("azure")
            .api_key_method()
            .expect("azure key")
            .form()
            .iter()
            .map(|field| field.key)
            .collect::<Vec<_>>(),
        vec!["resourceName", "baseUrl"]
    );
}

#[test]
fn default_models_for_unknown_preset_is_empty() {
    assert!(default_models_for_preset("not-a-preset").is_empty());
}

#[test]
fn resolve_base_url_expands_form_templates() {
    let azure = find_preset("azure").expect("azure");
    let answers = BTreeMap::from([("resourceName".to_string(), "my-models".to_string())]);
    assert_eq!(
        resolve_preset_base_url(azure, &answers, None),
        "https://my-models.openai.azure.com/openai/v1"
    );

    let copilot = find_preset("github-copilot").expect("copilot");
    let answers = BTreeMap::from([
        ("deploymentType".to_string(), "enterprise".to_string()),
        (
            "enterpriseUrl".to_string(),
            "https://company.ghe.com/path".to_string(),
        ),
    ]);
    assert_eq!(
        resolve_preset_base_url(copilot, &answers, None),
        "https://copilot-api.company.ghe.com"
    );
}

fn model_with_limit(id: &str, transport: Option<ModelTransport>) -> ModelConfig {
    ModelConfig {
        id: id.to_string(),
        name: id.to_string(),
        transport,
        limit: Some(super::ModelLimit {
            context: 128_000,
            output: 8_192,
        }),
        modalities: None,
        variants: BTreeMap::new(),
        variant: None,
        pricing: None,
        extra: serde_json::Map::new(),
    }
}

#[test]
fn merge_only_defaults_responses_transport_for_openai_provider() {
    let mut target = BTreeMap::new();
    merge_provider_models(
        &mut target,
        BTreeMap::from([(
            "claude-sonnet".to_string(),
            model_with_limit("claude-sonnet", None),
        )]),
        false,
    );
    assert_eq!(
        target["claude-sonnet"].transport, None,
        "非 openai 官方预设不得默认 openai-responses"
    );

    let mut target = BTreeMap::new();
    merge_provider_models(
        &mut target,
        BTreeMap::from([("gpt-test".to_string(), model_with_limit("gpt-test", None))]),
        true,
    );
    assert_eq!(
        target["gpt-test"].transport,
        Some(ModelTransport::OpenaiResponses)
    );
}

#[test]
fn merge_preserves_existing_model_transport() {
    let mut target = BTreeMap::from([(
        "claude-sonnet".to_string(),
        model_with_limit("claude-sonnet", Some(ModelTransport::Anthropic)),
    )]);
    merge_provider_models(
        &mut target,
        BTreeMap::from([(
            "claude-sonnet".to_string(),
            model_with_limit("claude-sonnet", None),
        )]),
        true,
    );
    assert_eq!(
        target["claude-sonnet"].transport,
        Some(ModelTransport::Anthropic),
        "已有模型的 transport 必须保留"
    );
}

#[test]
fn resolve_base_url_prefers_explicit_override() {
    let openai = find_preset("openai").expect("openai");
    let answers = BTreeMap::from([(
        "baseUrl".to_string(),
        "https://proxy.invalid/v1".to_string(),
    )]);
    assert_eq!(
        resolve_preset_base_url(openai, &answers, Some("https://override.invalid/v1/")),
        "https://override.invalid/v1"
    );
    assert_eq!(
        resolve_preset_base_url(openai, &answers, None),
        "https://proxy.invalid/v1"
    );
}

#[test]
fn embedded_presets_include_pricing_and_free_local_markers() {
    let lm_models = default_models_for_preset("lmstudio");
    assert!(!lm_models.is_empty());
    for model in lm_models.values() {
        let pricing = model
            .parsed_pricing()
            .expect("lmstudio explicit zero pricing");
        assert!(
            pricing.is_explicit_free(),
            "lmstudio/{} must be explicit free",
            model.id
        );
    }

    let anthropic_models = default_models_for_preset("anthropic");
    assert!(
        anthropic_models
            .values()
            .any(|m| m.parsed_pricing().is_some_and(|p| p.has_positive())),
        "anthropic models should embed positive pricing"
    );
    let openai_models = default_models_for_preset("openai");
    assert!(
        openai_models
            .values()
            .any(|m| m.parsed_pricing().is_some_and(|p| !p.tiers.is_empty())),
        "openai models should embed context tiers"
    );
}

#[test]
fn merge_provider_models_preserves_embedded_pricing_when_incoming_has_none() {
    let mut base = default_models_for_preset("anthropic");
    let (sample_id, sample_pricing) = base
        .iter()
        .find_map(|(id, m)| m.pricing.clone().map(|p| (id.clone(), p)))
        .expect("anthropic model with embedded pricing");
    let mut incoming = BTreeMap::new();
    let mut stripped = base[&sample_id].clone();
    stripped.pricing = None;
    incoming.insert(sample_id.clone(), stripped);
    merge_provider_models(&mut base, incoming, false);
    assert_eq!(
        base[&sample_id].pricing,
        Some(sample_pricing),
        "stale cache without pricing must not wipe embedded pricing"
    );
}

#[test]
fn merge_provider_models_overwrites_stale_variants_with_incoming() {
    let mut base = BTreeMap::new();
    let mut old = model_with_limit("gemini-4-neon", Some(ModelTransport::Google));
    old.variants = BTreeMap::from([("low".into(), serde_json::json!({"thinkingLevel": "low"}))]);
    old.variant = Some("obsolete".into());
    base.insert("gemini-4-neon".into(), old);

    let mut incoming_model = model_with_limit("gemini-4-neon", None);
    incoming_model.variants = BTreeMap::from([
        ("low".into(), serde_json::json!({"thinkingLevel": "low"})),
        (
            "xhigh".into(),
            serde_json::json!({"includeThoughts": true, "thinkingLevel": "xhigh"}),
        ),
    ]);
    incoming_model.variant = Some("xhigh".into());

    merge_provider_models(
        &mut base,
        BTreeMap::from([("gemini-4-neon".into(), incoming_model)]),
        false,
    );
    let merged = &base["gemini-4-neon"];
    assert_eq!(merged.transport, Some(ModelTransport::Google));
    assert!(merged.variants.contains_key("xhigh"));
    assert_eq!(merged.variant.as_deref(), Some("xhigh"));
}

#[test]
fn embedded_catalog_contains_gemini_neon_xhigh_and_deepseek_without_medium() {
    let google = default_models_for_preset("google");
    let neon = google
        .get("gemini-4-neon")
        .expect("embedded catalog includes gemini-4-neon");
    assert!(neon.variants.contains_key("xhigh"));

    let deepseek = default_models_for_preset("deepseek");
    for id in ["deepseek-flash", "deepseek-v4-pro"] {
        let model = deepseek.get(id).expect("deepseek model");
        assert!(
            !model.variants.contains_key("medium"),
            "{id} must not have medium variant"
        );
        for expected in ["none", "low", "high", "max"] {
            assert!(
                model.variants.contains_key(expected),
                "{id} missing {expected}"
            );
        }
    }
}

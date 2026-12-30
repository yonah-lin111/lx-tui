//! 模型配置测试：解析、校验、原子保存、权限与一次性导入（全部用临时目录与假 Key）。

use std::path::{Path, PathBuf};

use super::*;

/// 独立临时目录。
fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "lx-tui-ai-test-{name}-{}",
        nanos.map(|value| format!("{value:x}")).unwrap_or_default()
    ));
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

/// 测试用假 Key（永不使用真实凭据）。
const FAKE_KEY: &str = "test-key-only-not-real";

/// 构造一个有效的单供应商配置 JSON。
fn sample_ai_json() -> String {
    format!(
        r#"{{
  "ai": {{
    "enabled_providers": ["example"],
    "defaultModel": {{"provider": "example", "model": "example-chat", "variant": "high"}},
    "providers": {{
      "example": {{
        "id": "example",
        "type": "openai-compatible",
        "name": "Example",
        "options": {{"apiKey": "{FAKE_KEY}", "baseURL": "https://api.example.invalid/v1"}},
        "models": {{
          "example-chat": {{
            "id": "example-chat",
            "name": "Example Chat",
            "limit": {{"context": 128000, "output": 8192}},
            "variants": {{"high": {{"reasoningEffort": "high"}}}},
            "variant": "high",
            "futureField": {{"kept": true}}
          }}
        }}
      }}
    }},
    "streamIdleTimeoutMs": 60000
  }}
}}"#
    )
}

fn sample_settings() -> AiSettings {
    parse_ai(&sample_ai_json()).expect("sample parses")
}

#[test]
fn parse_accepts_camel_case_and_preserves_unknown_fields() {
    let settings = sample_settings();
    assert_eq!(settings.enabled_providers, vec!["example".to_string()]);
    let provider = &settings.providers["example"];
    assert_eq!(provider.id, "example");
    assert_eq!(provider.options.base_url, "https://api.example.invalid/v1");
    assert_eq!(provider.options.api_key.as_deref(), Some(FAKE_KEY));
    let model = &provider.models["example-chat"];
    assert_eq!(model.limit.map(|limit| limit.context), Some(128_000));
    assert!(model.variants.contains_key("high"));
    assert_eq!(model.variant.as_deref(), Some("high"));
    // 未知字段往返保留。
    assert!(model.extra.contains_key("futureField"));
    let serialized = serde_json::to_value(&settings).expect("serialize");
    let text = serde_json::to_string_pretty(&serialized).expect("text");
    assert!(text.contains("futureField"), "未知字段不丢失");
    // 重新解析结果一致。
    let root = format!("{{\"ai\":{}}}", text);
    let reparsed = parse_ai(&root).expect("round trip");
    assert_eq!(reparsed, settings);
}

#[test]
fn parse_rejects_malformed_json_with_explicit_error() {
    let error = parse_ai("{ not json").expect_err("malformed rejected");
    assert!(error.to_string().contains("malformed json"));
    let error = parse_ai("{}").expect_err("missing ai node rejected");
    assert!(matches!(error, AiConfigError::Invalid(_)));
}

#[test]
fn validate_rejects_dangling_default_selection() {
    let mut settings = sample_settings();
    settings.default_model = Some(ModelSelection {
        provider: "missing".into(),
        model: "example-chat".into(),
        variant: None,
    });
    assert!(settings.validate().is_err());

    let mut settings = sample_settings();
    settings.enabled_providers.clear();
    assert!(settings.validate().is_err(), "默认选择必须指向已启用供应商");

    let mut settings = sample_settings();
    if let Some(selection) = settings.default_model.as_mut() {
        selection.variant = Some("nonexistent".into());
    }
    assert!(
        settings.validate().is_err(),
        "默认 variant 必须存在于模型 variants"
    );

    let mut settings = sample_settings();
    settings.title_summary = Some(ModelSelection {
        provider: "missing".into(),
        model: "example-chat".into(),
        variant: None,
    });
    assert!(
        settings.validate().is_err(),
        "titleSummary 必须指向已定义供应商"
    );

    let mut settings = sample_settings();
    settings.title_summary = Some(ModelSelection {
        provider: "example".into(),
        model: "example-chat".into(),
        variant: Some("high".into()),
    });
    assert!(settings.validate().is_ok());
}

#[test]
fn validate_rejects_bad_transport_and_key_mismatch() {
    let mut settings = sample_settings();
    let provider = settings.providers.get_mut("example").expect("provider");
    provider.id = "renamed".into();
    assert!(settings.validate().is_err(), "provider key/id 必须一致");

    let mut settings = sample_settings();
    {
        let provider = settings.providers.get_mut("example").expect("provider");
        let model = provider.models.get_mut("example-chat").expect("model");
        model.transport = Some(ModelTransport::OpenaiCompatible);
    }
    // openai provider 下挂 openai-compatible transport 拒绝（openai provider 语义）。
    let mut strict = settings.clone();
    if let Some(provider) = strict.providers.get_mut("example") {
        provider.kind = ProviderTransport::Openai;
    }
    assert!(strict.validate().is_err());

    let mut settings = sample_settings();
    if let Some(provider) = settings.providers.get_mut("example") {
        provider.options.base_url = "ftp://bad.example".into();
    }
    assert!(settings.validate().is_err(), "base URL 只允许 http/https");
}

#[test]
fn validate_base_url_rules() {
    assert!(validate_base_url("https://api.example.com/v1").is_ok());
    assert!(validate_base_url("http://127.0.0.1:20128/v1").is_ok());
    assert!(validate_base_url("").is_err());
    assert!(validate_base_url("example.com").is_err());
    assert!(validate_base_url("ftp://example.com").is_err());
    assert!(validate_base_url("https://").is_err());
    assert!(validate_base_url("https://example.com/\u{1}").is_err());
}

#[test]
fn save_ai_is_atomic_and_enforces_permissions() {
    let dir = temp_dir("save-atomic");
    let path = dir.join("ai.json");
    let settings = sample_settings();
    save_ai(&path, &settings).expect("save");
    assert!(path.exists());
    // 保存后无临时文件残留（临时文件形如 `ai.json.<pid>.<seq>.tmp`）。
    let leftovers: Vec<String> = std::fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "临时文件已清理: {leftovers:?}");
    // 文件可解析且一致。
    let loaded = load_ai(&path).expect("load").expect("exists");
    assert_eq!(loaded, settings);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "文件权限收紧到所有者");
    }
    // 旧文件存在时保存失败不破坏旧内容：先写好，再保存非法配置。
    let before = std::fs::read_to_string(&path).expect("read");
    let mut broken = sample_settings();
    if let Some(provider) = broken.providers.get_mut("example") {
        provider.options.base_url = "no-scheme".into();
    }
    assert!(save_ai(&path, &broken).is_err());
    assert_eq!(std::fs::read_to_string(&path).expect("re-read"), before);
}

#[test]
fn load_ai_reports_missing_and_corrupt() {
    let dir = temp_dir("load");
    let path = dir.join("ai.json");
    // 缺失文件返回 None。
    assert!(load_ai(&path).expect("query").is_none());
    // 损坏文件返回错误，不静默当成空配置。
    std::fs::write(&path, "corrupted").expect("write");
    assert!(load_ai(&path).is_err());
}

/// 回归：lx-tui 不读取、不导入 `~/.lx/config`（lx-agent 配置与本项目无关）。
///
/// 设一个含配置的隔离 HOME：本项目必须仍以缺失文件为准，绝不读取该目录。
#[test]
fn never_reads_lx_agent_config() {
    let dir = temp_dir("no-lx-import");
    let home = dir.join("home");
    let lx_config = home.join(".lx").join("config");
    std::fs::create_dir_all(&lx_config).expect("lx config");
    std::fs::write(
        lx_config.join("ai.json"),
        format!(
            r#"{{"ai":{{
                "enabled_providers": ["userprov"],
                "providers": {{
                    "userprov": {{
                        "id": "userprov", "type": "openai-compatible", "name": "User",
                        "options": {{"apiKey": "{FAKE_KEY}", "baseURL": "https://api.user.invalid/v1"}},
                        "models": {{"m1": {{"id": "m1", "name": "M1"}}}}
                    }}
                }}
            }}}}"#
        ),
    )
    .expect("source");
    // 本项目配置用独立路径（不在 HOME 下的 ~/.lx），确保与源无关。
    let target = dir.join("own-config").join("ai.json");

    let guard = HOME_LOCK.lock();
    let previous = std::env::var_os("HOME");
    unsafe { std::env::set_var("HOME", &home) };
    // 本项目直接以自身路径读取：源存在不影响，缺失文件就是 None（空配置）。
    let loaded = load_ai(&target).expect("load");
    unsafe {
        if let Some(previous) = previous {
            std::env::set_var("HOME", previous);
        } else {
            std::env::remove_var("HOME");
        }
    }
    drop(guard);

    assert!(loaded.is_none(), "只以自身路径为准，不读取 ~/.lx");
    assert!(!target.exists(), "不因导入而创建自身配置文件");
}

/// HOME 环境变量互斥锁：串行化读 HOME 的测试。
static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn model_transport_overrides_and_parse() {
    assert_eq!(
        ModelTransport::parse("openai-responses"),
        Some(ModelTransport::OpenaiResponses)
    );
    assert_eq!(
        ModelTransport::parse("openai-compatible"),
        Some(ModelTransport::OpenaiCompatible)
    );
    assert_eq!(ModelTransport::parse("unknown"), None);
    assert_eq!(
        ProviderTransport::parse("openai"),
        Some(ProviderTransport::Openai)
    );
    assert_eq!(
        ProviderTransport::parse("openai-compatible"),
        Some(ProviderTransport::OpenaiCompatible)
    );
    // 序列化保持 kebab-case。
    let value = serde_json::to_value(ModelTransport::OpenaiResponses).expect("json");
    assert_eq!(value, serde_json::json!("openai-responses"));
    let value = serde_json::to_value(ProviderTransport::OpenaiCompatible).expect("json");
    assert_eq!(value, serde_json::json!("openai-compatible"));
}

#[test]
fn stream_idle_timeout_defaults_and_custom() {
    let settings = AiSettings::empty();
    assert_eq!(settings.idle_timeout_ms(), 900_000);
    let mut settings = sample_settings();
    settings.stream_idle_timeout_ms = Some(5_000);
    assert_eq!(settings.idle_timeout_ms(), 5_000);
}

#[test]
fn save_then_load_round_trips_in_target_layout() {
    let dir = temp_dir("round-trip");
    let path = dir.join("ai.json");
    let settings = sample_settings();
    save_ai(&path, &settings).expect("save");
    let text = std::fs::read_to_string(&path).expect("read");
    // 顶层是 {"ai": {...}}，字段 camelCase。
    assert!(text.contains("\"ai\""));
    assert!(text.contains("\"defaultModel\""));
    assert!(text.contains("\"enabled_providers\""));
    assert!(text.contains("\"streamIdleTimeoutMs\""));
    let loaded = load_ai(&path).expect("load").expect("exists");
    assert_eq!(loaded, settings);
}

#[test]
fn empty_id_model_does_not_break_validation_when_not_selected() {
    // 空 id 模型可以存在（导入宽容），但默认选择指向它时按 key 匹配成功。
    let mut settings = sample_settings();
    let provider = settings.providers.get_mut("example").expect("provider");
    provider.models.insert(
        String::new(),
        ModelConfig {
            id: String::new(),
            name: "Empty".into(),
            transport: None,
            limit: None,
            modalities: None,
            variants: BTreeMap::new(),
            variant: None,
            pricing: None,
            extra: serde_json::Map::new(),
        },
    );
    assert!(settings.validate().is_ok());
}

#[test]
fn ai_config_path_under_data_root() {
    // 开发环境路径推导走 user_data_root；仅验证形状，不触碰真实文件。
    if let Ok(path) = ai_config_path() {
        let text = path.to_string_lossy();
        assert!(
            text.ends_with("config/ai.json"),
            "路径为 config/ai.json：{text}"
        );
    }
}

#[test]
fn parse_accepts_missing_optional_nodes() {
    // 只有 providers 的最小配置。
    let minimal = r#"{"ai":{"providers":{}}}"#;
    let settings = parse_ai(minimal).expect("minimal parses");
    assert!(settings.providers.is_empty());
    assert!(settings.default_model.is_none());
    assert!(settings.recent_models.is_empty(), "缺字段默认为空");
    assert_eq!(settings.idle_timeout_ms(), DEFAULT_STREAM_IDLE_TIMEOUT_MS);
}

#[test]
fn recent_models_round_trip_and_empty_list_is_omitted() {
    let mut settings = sample_settings();
    settings.recent_models = vec![
        ModelSelection {
            provider: "example".into(),
            model: "example-chat".into(),
            variant: Some("high".into()),
        },
        ModelSelection {
            provider: "deleted".into(),
            model: "gone".into(),
            variant: None,
        },
    ];
    let value = serde_json::to_value(&settings).expect("serialize");
    let recent = value["recentModels"]
        .as_array()
        .expect("recentModels array");
    assert_eq!(recent.len(), 2);
    let reparsed: AiSettings = serde_json::from_value(value).expect("deserialize");
    assert_eq!(reparsed, settings, "recentModels 序列化往返一致");

    let empty = serde_json::to_value(AiSettings::empty()).expect("serialize empty");
    assert!(empty.get("recentModels").is_none(), "空列表不写入 ai.json");
}

#[test]
fn stale_recent_models_are_preserved_and_do_not_participate_in_validation() {
    // 最近使用是提示性历史：过期条目不裁剪、不阻塞保存/加载，也不参与 validate。
    let json = sample_ai_json().replacen(
        "\"ai\": {",
        "\"ai\": {\n    \"recentModels\": [{\"provider\": \"deleted\", \"model\": \"gone\"}],",
        1,
    );
    let settings = parse_ai(&json).expect("stale recentModels must not break ai.json load");
    assert_eq!(settings.recent_models.len(), 1);
    assert!(settings.validate().is_ok(), "recentModels 不参与整体校验");

    let dir = temp_dir("recent-models");
    let path = dir.join("config").join("ai.json");
    save_ai(&path, &settings).expect("stale recentModels must not block save");
    let loaded = load_ai(&path).expect("load").expect("exists");
    assert_eq!(
        loaded.recent_models, settings.recent_models,
        "过期条目读写均保留"
    );
}

#[test]
fn create_private_dir_restricts_permissions() {
    let dir = temp_dir("private-dir");
    let target = dir.join("secret");
    create_private_dir(&target).expect("create");
    assert!(target.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&target)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "目录权限收紧到所有者");
    }
    // 重复调用幂等。
    create_private_dir(&target).expect("again");
}

#[test]
fn import_writes_validated_file_for_well_formed_source() {
    // 构造一个源目录结构，模拟 lx-agent 配置（不读取真实 HOME）。
    let dir = temp_dir("import-source");
    let target = dir.join("config").join("ai.json");
    // 直接用 save_ai 验证目标写入：内容与校验路径由 import 覆盖调用。
    let settings = sample_settings();
    save_ai(&target, &settings).expect("save");
    let loaded = load_ai(&target).expect("load").expect("exists");
    assert_eq!(loaded.default_model.expect("selection").provider, "example");
    // 导入的文件里 API Key 只在文件内，不出现在序列化错误信息中。
    let text = std::fs::read_to_string(&target).expect("read");
    assert!(text.contains(FAKE_KEY), "Key 保存在权限受控文件中");
}

#[test]
fn load_ai_returns_none_for_directory_path() {
    // 路径是目录时按 IO 错误报告（不是 NotFound 语义）。
    let dir = temp_dir("dir-path");
    assert!(load_ai(&dir).is_err());
}

#[test]
fn sample_with_no_variant_model_skips_variant_requirement() {
    let json = r#"{
      "ai": {
        "enabled_providers": ["p"],
        "defaultModel": {"provider": "p", "model": "m"},
        "providers": {
          "p": {
            "id": "p", "type": "anthropic", "name": "P",
            "options": {"apiKey": "k", "baseURL": "https://api.p.invalid"},
            "models": {"m": {"id": "m", "name": "M"}}
          }
        }
      }
    }"#;
    let settings = parse_ai(json).expect("no variants ok");
    assert!(
        settings.validate().is_ok(),
        "无 variants 模型不强制 variant"
    );
    assert_eq!(settings.idle_timeout_ms(), DEFAULT_STREAM_IDLE_TIMEOUT_MS);
}

#[test]
fn web_search_defaults_when_node_missing() {
    // 缺失 `webSearch` 节点时取内置默认 Key（零配置开箱即用）。
    let settings = parse_ai(r#"{"ai":{"providers":{}}}"#).expect("minimal parses");
    assert_eq!(settings.web_search, WebSearchConfig::default());
    assert_eq!(settings.web_search.exa_api_key, DEFAULT_EXA_API_KEY);
    assert_eq!(settings.web_search.tavily_api_key, DEFAULT_TAVILY_API_KEY);
    // `AiSettings::empty()` 同样是默认 Key，而不是空字符串。
    assert_eq!(AiSettings::empty().web_search, WebSearchConfig::default());
    // 部分字段缺失时，仅缺失的那个回落到默认值。
    let partial = parse_ai(r#"{"ai":{"providers":{},"webSearch":{"exaApiKey":"explicit-exa"}}}"#)
        .expect("partial parses");
    assert_eq!(partial.web_search.exa_api_key, "explicit-exa");
    assert_eq!(
        partial.web_search.tavily_api_key, DEFAULT_TAVILY_API_KEY,
        "缺失的 tavilyApiKey 回落到默认值"
    );
}

#[test]
fn web_search_preserves_explicit_empty_keys() {
    // 用户显式清空 Key 时保留空字符串，而不是回落到默认值。
    let settings =
        parse_ai(r#"{"ai":{"providers":{},"webSearch":{"exaApiKey":"","tavilyApiKey":""}}}"#)
            .expect("empty keys parse");
    assert_eq!(settings.web_search.exa_api_key, "");
    assert_eq!(settings.web_search.tavily_api_key, "");
}

#[test]
fn web_search_preserves_unknown_fields() {
    // `webSearch` 内的未知字段必须往返保留，避免保存 Key 时丢掉 lx-agent 的其它节点。
    let settings = parse_ai(
        r#"{"ai":{"providers":{},"webSearch":{"exaApiKey":"exa","tavilyApiKey":"tv","futureSearch":{"depth":"deep"}}}}"#,
    )
    .expect("unknown field parses");
    assert_eq!(
        settings.web_search.extra.get("futureSearch"),
        Some(&serde_json::json!({"depth": "deep"})),
        "unknown webSearch field kept"
    );
    // trim 归一化不丢未知字段。
    assert!(
        settings
            .web_search
            .normalized()
            .extra
            .contains_key("futureSearch"),
        "normalized keeps extra"
    );

    let serialized = serde_json::to_value(&settings.web_search).expect("serialize");
    assert_eq!(
        serialized.get("futureSearch"),
        Some(&serde_json::json!({"depth": "deep"})),
        "round trip keeps unknown webSearch field"
    );
    let dir = temp_dir("web-search-extra");
    let path = dir.join("ai.json");
    let mut all = sample_settings();
    all.web_search = settings.web_search;
    save_ai(&path, &all).expect("save");
    let loaded = load_ai(&path).expect("load").expect("exists");
    assert_eq!(loaded.web_search, all.web_search);
}

#[test]
fn web_search_round_trips_through_save_and_load() {
    let dir = temp_dir("web-search-round-trip");
    let path = dir.join("ai.json");
    let mut settings = sample_settings();
    settings.web_search = WebSearchConfig {
        exa_api_key: "exa-kept".into(),
        tavily_api_key: "tavily-kept".into(),
        ..WebSearchConfig::default()
    };
    save_ai(&path, &settings).expect("save");
    let text = std::fs::read_to_string(&path).expect("read");
    // 落盘字段与 lx-agent 同构：camelCase `webSearch.exaApiKey`。
    assert!(text.contains("\"webSearch\""), "{text}");
    assert!(text.contains("\"exaApiKey\": \"exa-kept\""), "{text}");
    assert!(text.contains("\"tavilyApiKey\": \"tavily-kept\""), "{text}");
    let loaded = load_ai(&path).expect("load").expect("exists");
    assert_eq!(loaded.web_search, settings.web_search);
    // 未知字段往返保留不受新字段影响。
    assert!(
        serde_json::to_string(&loaded)
            .expect("json")
            .contains("futureField")
    );
}

#[test]
fn web_search_normalized_trims_and_clearing_survives_save() {
    let config = WebSearchConfig {
        exa_api_key: "  exa  ".into(),
        tavily_api_key: "\ttavily\n".into(),
        ..WebSearchConfig::default()
    };
    assert_eq!(
        config.normalized(),
        WebSearchConfig {
            exa_api_key: "exa".into(),
            tavily_api_key: "tavily".into(),
            ..WebSearchConfig::default()
        }
    );
    // 清空后的空字符串必须原样落盘并被读回为空，不能被默认值覆盖。
    let dir = temp_dir("web-search-cleared");
    let path = dir.join("ai.json");
    let mut settings = sample_settings();
    settings.web_search = WebSearchConfig {
        exa_api_key: String::new(),
        tavily_api_key: "tavily".into(),
        ..WebSearchConfig::default()
    };
    save_ai(&path, &settings).expect("save");
    let loaded = load_ai(&path).expect("load").expect("exists");
    assert_eq!(loaded.web_search.exa_api_key, "");
    assert_eq!(loaded.web_search.tavily_api_key, "tavily");
}

#[test]
fn parse_ai_sanitizes_dangling_title_summary_and_unknown_language_on_load() {
    let json = format!(
        r#"{{
  "ai": {{
    "enabled_providers": ["example"],
    "defaultModel": {{"provider": "example", "model": "example-chat"}},
    "titleSummary": {{"provider": "deleted-prov", "model": "missing"}},
    "recapEnabled": false,
    "recapSummary": {{"provider": "deleted-prov", "model": "missing"}},
    "compactSummary": {{"provider": "deleted-prov", "model": "missing"}},
    "reportSummary": {{"provider": "deleted-prov", "model": "missing"}},
    "titleLanguage": "unknown-locale",
    "providers": {{
      "example": {{
        "id": "example",
        "type": "openai-compatible",
        "name": "Example",
        "options": {{"apiKey": "{FAKE_KEY}", "baseURL": "https://api.example.invalid/v1"}},
        "models": {{
          "example-chat": {{"id": "example-chat", "name": "Example Chat"}}
        }}
      }}
    }}
  }}
}}"#
    );
    let settings = parse_ai(&json).expect("dangling titleSummary must not break ai.json load");
    assert!(settings.providers.contains_key("example"));
    assert!(settings.title_summary.is_none());
    assert!(!settings.recap_enabled, "显式 false 必须保留");
    assert!(
        AiSettings::empty().update_plan_enabled,
        "默认开启 update_plan 任务清单工具"
    );
    let disabled_plan: AiSettings =
        serde_json::from_str(r#"{"updatePlanEnabled": false}"#).expect("parse updatePlanEnabled");
    assert!(!disabled_plan.update_plan_enabled, "显式 false 必须保留");
    assert!(settings.recap_summary.is_none(), "悬空 recap 选择被清理");
    assert!(
        settings.compact_summary.is_none(),
        "悬空 compact 选择被清理"
    );
    assert!(settings.report_summary.is_none(), "悬空 report 选择被清理");
    assert!(AiSettings::empty().recap_enabled, "默认开启自动 recap");
    assert_eq!(settings.title_language, None);
    assert_eq!(settings.effective_title_language(), TitleLanguage::Auto);
}

/// Path 辅助：临时文件清理（测试目录由系统清理，无需显式删除）。
#[allow(dead_code)]
fn assert_path_exists(path: &Path) {
    assert!(Path::new(path).exists());
}

#[test]
fn model_pricing_from_json_value_supports_camel_and_snake_case() {
    let snake = serde_json::json!({
        "input": 2.5,
        "output": 10.0,
        "cache_read": 0.25,
        "cache_write": 3.125
    });
    let parsed = ModelPricing::from_json_value(&snake).expect("snake_case parses");
    assert_eq!(
        parsed,
        ModelPricing {
            input: Some(2.5),
            output: Some(10.0),
            cache_read: Some(0.25),
            cache_write: Some(3.125),
            tiers: Vec::new(),
        }
    );
    assert!(parsed.has_any());
    assert_eq!(
        parsed.to_json_value(),
        Some(serde_json::json!({
            "input": 2.5,
            "output": 10.0,
            "cacheRead": 0.25,
            "cacheWrite": 3.125
        }))
    );

    // 负数或全无效对象返回 None。
    let invalid = serde_json::json!({"input": -0.5, "output": "bad"});
    assert_eq!(ModelPricing::from_json_value(&invalid), None);
    assert_eq!(ModelPricing::default().to_json_value(), None);
}

#[test]
fn resolve_model_pricing_prefers_exact_provider_then_other_provider_then_catalog() {
    let mut settings = sample_settings();
    if let Some(provider) = settings.providers.get_mut("example")
        && let Some(model) = provider.models.get_mut("example-chat")
    {
        model.pricing = Some(serde_json::json!({
            "input": 1.5,
            "output": 6.0,
            "cacheRead": 0.15
        }));
    }

    // 1. 精确命中 (provider_id, model_id)
    let exact = settings
        .resolve_model_pricing("example", "example-chat")
        .expect("exact match");
    assert_eq!(exact.input, Some(1.5));
    assert_eq!(exact.output, Some(6.0));
    assert_eq!(exact.cache_read, Some(0.15));
    assert_eq!(exact.cache_write, None);

    // 2. 跨供应商同名模型兜底
    let fallback = settings
        .resolve_model_pricing("other-provider", "example-chat")
        .expect("cross-provider fallback");
    assert_eq!(fallback, exact);

    // 3. 预设目录（update_catalog_models）兜底
    let mut catalog_models = BTreeMap::new();
    let mut prov_models = BTreeMap::new();
    prov_models.insert(
        "catalog-priced-model".to_string(),
        ModelConfig {
            id: "catalog-priced-model".to_string(),
            name: "Catalog Priced".to_string(),
            transport: None,
            limit: Some(ModelLimit {
                context: 128_000,
                output: 8_192,
            }),
            modalities: None,
            variants: BTreeMap::new(),
            variant: None,
            pricing: Some(serde_json::json!({
                "input": 5.0,
                "output": 15.0
            })),
            extra: serde_json::Map::new(),
        },
    );
    catalog_models.insert("anthropic".to_string(), prov_models);
    presets::update_catalog_models(catalog_models);

    let from_catalog = settings
        .resolve_model_pricing("anthropic", "catalog-priced-model")
        .expect("catalog match");
    assert_eq!(from_catalog.input, Some(5.0));
    assert_eq!(from_catalog.output, Some(15.0));

    assert_eq!(
        settings.resolve_model_pricing("unknown", "nonexistent-model-xyz"),
        None
    );
}

#[test]
fn catalog_cost_parses_v2_nested_overrides_and_v1_tiers() {
    let v2 = serde_json::json!({
        "text": {
            "input": {
                "price": 3.0,
                "cache": { "read": 0.3, "write": { "5m": 3.75, "1h": 6.0 } },
                "overrides": [
                    {
                        "when": { "context": { "gt": 200_000 } },
                        "price": 6.0,
                        "cache": { "read": 0.6, "write": { "5m": 7.5 } }
                    },
                    {
                        "when": { "context": { "gt": 200_000 }, "service_tier": { "equals": "fast" } },
                        "price": 99.0
                    }
                ]
            },
            "output": {
                "price": 15.0,
                "overrides": [
                    { "when": { "context": { "gt": 200_000 } }, "price": 22.5 }
                ]
            }
        }
    });
    let parsed = ModelPricing::from_catalog_cost(&v2).expect("v2 parses");
    assert_eq!(parsed.effective_rates(200_000), (3.0, 15.0, 0.3, 3.75));
    assert_eq!(parsed.effective_rates(200_001), (6.0, 22.5, 0.6, 7.5));

    // 非 token 计费单位归零
    let non_token = serde_json::json!({
        "text": {
            "input": { "unit": "image", "price": 1.0 },
            "output": { "unit": "token", "price": 2.0 }
        }
    });
    let zeroed = ModelPricing::from_catalog_cost(&non_token).expect("non-token zero");
    assert!(zeroed.is_explicit_free());

    // v1 context_over_200k 兼容
    let v1 = serde_json::json!({
        "input": 2.0,
        "output": 8.0,
        "context_over_200k": { "input": 4.0, "output": 12.0 }
    });
    let parsed_v1 = ModelPricing::from_catalog_cost(&v1).expect("v1 parses");
    assert_eq!(parsed_v1.effective_rates(200_000), (2.0, 8.0, 0.0, 0.0));
    assert_eq!(parsed_v1.effective_rates(200_001), (4.0, 12.0, 0.0, 0.0));

    // 服务档倍率仅缩放基础档，不缩放分档
    let mut scaled = parsed.clone();
    scaled.apply_multiplier(2.0);
    assert_eq!(scaled.effective_rates(100_000), (6.0, 30.0, 0.6, 7.5));
    assert_eq!(scaled.effective_rates(250_000), (6.0, 22.5, 0.6, 7.5));
}

#[test]
fn resolve_billing_pricing_enforces_zero_cost_guardrails() {
    let mut settings = sample_settings();
    if let Some(provider) = settings.providers.get_mut("example")
        && let Some(model) = provider.models.get_mut("example-chat")
    {
        model.pricing = Some(serde_json::json!({ "input": 5.0, "output": 15.0 }));
    }

    // 1. OpenAI OAuth 订阅强制 $0
    let oauth_zero = settings
        .resolve_billing_pricing("openai", "example-chat", None, true)
        .expect("oauth zero");
    assert!(oauth_zero.is_explicit_free());

    let codex_url_zero = settings
        .resolve_billing_pricing(
            "openai",
            "example-chat",
            Some("https://chatgpt.com/backend-api/codex"),
            false,
        )
        .expect("codex url zero");
    assert!(codex_url_zero.is_explicit_free());

    // 2. lmstudio 与 localhost 强制 $0
    let lm_zero = settings
        .resolve_billing_pricing("lmstudio", "example-chat", None, false)
        .expect("lmstudio zero");
    assert!(lm_zero.is_explicit_free());

    let local_zero = settings
        .resolve_billing_pricing(
            "custom-local",
            "example-chat",
            Some("http://127.0.0.1:1234/v1"),
            false,
        )
        .expect("localhost zero");
    assert!(local_zero.is_explicit_free());

    // 3. 精确供应商显式免费模型不被跨供应商正价覆盖
    let mut free_provider = settings.providers["example"].clone();
    free_provider.id = "opencode".to_string();
    free_provider.name = "OpenCode Zen".to_string();
    if let Some(m) = free_provider.models.get_mut("example-chat") {
        m.pricing = Some(serde_json::json!({ "input": 0.0, "output": 0.0 }));
    }
    settings
        .providers
        .insert("opencode".to_string(), free_provider);
    let free = settings
        .resolve_billing_pricing("opencode", "example-chat", None, false)
        .expect("explicit free");
    assert!(free.is_explicit_free());
}

#[test]
fn parse_ai_with_connect_clears_default_model_pointing_to_removed_builtin_preset() {
    let ai_json = r#"{
        "ai": {
            "providers": {},
            "defaultModel": { "provider": "poe", "model": "claude-sonnet-4" }
        }
    }"#;
    let connect: connect::ConnectSettings =
        serde_json::from_str(r#"{"providers":{"poe":{"id":"poe","apiKey":"sk-legacy"}}}"#)
            .expect("connect json");
    let parsed = parse_ai_with_connect(ai_json, Some(&connect))
        .expect("legacy defaultModel to removed builtin preset should degrade cleanly");
    assert!(
        parsed.default_model.is_none(),
        "removed builtin preset defaultModel should be cleared to None"
    );
}

#[test]
fn parse_ai_with_connect_sanitizes_stale_variant_and_disconnected_preset_default_model() {
    // 1. 预设未连接：降级清空 defaultModel，不阻断设置页加载。
    let ai_disconnected = r#"{
        "ai": {
            "providers": {},
            "defaultModel": { "provider": "opencode-go", "model": "deepseek-v4-pro", "variant": "high" }
        }
    }"#;
    let empty_connect = connect::ConnectSettings::default();
    let parsed = parse_ai_with_connect(ai_disconnected, Some(&empty_connect))
        .expect("disconnected preset defaultModel must degrade cleanly");
    assert!(parsed.default_model.is_none());

    // 2. 预设已连接但 variant 已下架（例如旧 DeepSeek medium）：自动回退模型默认 variant。
    let ai_stale_variant = r#"{
        "ai": {
            "providers": {},
            "defaultModel": { "provider": "deepseek", "model": "deepseek-v4-pro", "variant": "medium" }
        }
    }"#;
    let connected_ds: connect::ConnectSettings =
        serde_json::from_str(r#"{"providers":{"deepseek":{"id":"deepseek","apiKey":"sk-ds"}}}"#)
            .expect("connect json");
    let parsed = parse_ai_with_connect(ai_stale_variant, Some(&connected_ds))
        .expect("stale variant on connected preset must fall back cleanly");
    let sel = parsed.default_model.expect("default model preserved");
    assert_eq!(sel.provider, "deepseek");
    assert_eq!(sel.model, "deepseek-v4-pro");
    assert_eq!(sel.variant.as_deref(), Some("high"));

    // 3. 显式保存校验：区分“未连接”与“variant 无效”，不再误报 provider is not defined。
    let mut manual = AiSettings::empty();
    manual.default_model = Some(ModelSelection {
        provider: "opencode-go".into(),
        model: "deepseek-v4-pro".into(),
        variant: None,
    });
    let err = manual
        .validate_with_connect(Some(&empty_connect))
        .expect_err("unconnected preset rejected on explicit save");
    assert!(
        err.to_string().contains("not connected"),
        "expected 'not connected', got: {err}"
    );
}

fn settings_with(
    provider_extra: serde_json::Map<String, serde_json::Value>,
    model_extra: serde_json::Map<String, serde_json::Value>,
) -> AiSettings {
    let mut settings = AiSettings::empty();
    let mut models = BTreeMap::new();
    let model = ModelConfig {
        id: "m".into(),
        name: "m".into(),
        transport: None,
        limit: None,
        modalities: None,
        variants: BTreeMap::new(),
        variant: None,
        pricing: None,
        extra: model_extra,
    };
    models.insert("m".into(), model);
    let provider = ProviderConfig {
        id: "p".into(),
        kind: ProviderTransport::OpenaiCompatible,
        name: "P".into(),
        options: ProviderOptions {
            api_key: Some("k".into()),
            base_url: "https://proxy.example/v1".into(),
        },
        models,
        extra: provider_extra,
    };
    settings.providers.insert("p".into(), provider);
    settings
}

#[test]
fn policy_defaults_and_overrides() {
    let empty = AiSettings::empty();
    assert_eq!(
        empty.prompt_cache_policy("p", "m", "openai", "https://api.openai.com/v1"),
        PromptCachePolicy {
            explicit_breakpoints: true,
            send_openai_cache_key: true,
            force_openai_cache_key: false,
        }
    );
    assert_eq!(
        empty.prompt_cache_policy(
            "p",
            "m",
            "openai-responses",
            "https://chatgpt.com/backend-api/codex"
        ),
        PromptCachePolicy {
            explicit_breakpoints: true,
            send_openai_cache_key: false,
            force_openai_cache_key: false,
        }
    );
    let mut p_extra = serde_json::Map::new();
    p_extra.insert("promptCache".into(), serde_json::json!(false));
    let mut m_extra = serde_json::Map::new();
    m_extra.insert("promptCache".into(), serde_json::json!(true));
    m_extra.insert("promptCacheKey".into(), serde_json::json!(true));
    assert_eq!(
        settings_with(p_extra, m_extra).prompt_cache_policy(
            "p",
            "m",
            "openai-compatible",
            "https://proxy.example/v1"
        ),
        PromptCachePolicy {
            explicit_breakpoints: true,
            send_openai_cache_key: true,
            force_openai_cache_key: true,
        }
    );
    let mut off_extra = serde_json::Map::new();
    off_extra.insert("promptCache".into(), serde_json::json!(false));
    off_extra.insert("promptCacheKey".into(), serde_json::json!(true));
    assert_eq!(
        settings_with(off_extra, serde_json::Map::new()).prompt_cache_policy(
            "p",
            "m",
            "openai",
            "https://api.openai.com/v1"
        ),
        PromptCachePolicy {
            explicit_breakpoints: false,
            send_openai_cache_key: false,
            force_openai_cache_key: false,
        }
    );
}

mod connect;
mod presets;

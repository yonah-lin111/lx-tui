//! 云端模型目录解析测试：models.dev v2/v1、deprecated 过滤与推理等级。

use super::*;

const V2_CATALOG: &str = r#"{
  "openai": {
    "id": "openai",
    "name": "OpenAI",
    "env": ["OPENAI_API_KEY"],
    "models": {
      "gpt-5": {
        "id": "gpt-5",
        "type": "chat",
        "name": "GPT-5",
        "modalities": {"input": ["text", "image"], "output": ["text"]},
        "capabilities": {"reasoning": true},
        "limit": {"context": 400000, "output": 128000}
      },
      "text-embedding-3": {
        "id": "text-embedding-3",
        "type": "embedding",
        "name": "Embedding 3"
      },
      "retired": {
        "id": "retired",
        "type": "chat",
        "name": "Retired",
        "status": "deprecated"
      }
    }
  },
  "anthropic": {
    "id": "anthropic",
    "name": "Anthropic",
    "models": {
      "claude-opus-4": {
        "id": "claude-opus-4",
        "type": "chat",
        "name": "Claude Opus 4",
        "capabilities": {"reasoning": {"supported": true, "effort": ["low", "high"]}},
        "limit": {"context": 200000}
      }
    }
  }
}"#;

const V1_CATALOG: &str = r#"{
  "openai": {
    "id": "openai",
    "name": "OpenAI",
    "npm": "@ai-sdk/openai",
    "models": {
      "o3-mini": {
        "id": "o3-mini",
        "name": "o3-mini",
        "reasoning": true,
        "limit": {"context": 200000, "output": 100000}
      },
      "gpt-4o": {
        "id": "gpt-4o",
        "name": "GPT-4o",
        "reasoning": false
      }
    }
  }
}"#;

#[test]
fn parses_v2_catalog_with_limits_modalities_and_variants() {
    let catalog = parse_models_dev_catalog(V2_CATALOG).expect("v2 parses");
    let openai = &catalog["openai"];
    assert_eq!(openai.len(), 1, "deprecated and non-chat models filtered");
    let gpt5 = &openai["gpt-5"];
    assert_eq!(gpt5.name, "GPT-5");
    assert_eq!(gpt5.limit.map(|limit| limit.context), Some(400_000));
    assert_eq!(gpt5.limit.map(|limit| limit.output), Some(128_000));
    assert_eq!(
        gpt5.modalities
            .as_ref()
            .and_then(|value| value.get("input")),
        Some(&serde_json::json!(["text", "image"]))
    );
    assert_eq!(
        gpt5.variants.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["high", "low", "medium"]
    );

    let opus = &catalog["anthropic"]["claude-opus-4"];
    assert!(opus.variants.contains_key("high"));
    assert_eq!(opus.limit.map(|limit| limit.output), Some(0));
}

#[test]
fn v2_mime_image_modalities_are_normalized_and_deduped() {
    let catalog = r#"{
      "openai": {
        "id": "openai",
        "name": "OpenAI",
        "models": {
          "gpt-vision": {
            "id": "gpt-vision",
            "type": "chat",
            "name": "GPT Vision",
            "modalities": {
              "input": ["text", "image/png", "image/jpeg", "image"],
              "output": ["text"]
            }
          }
        }
      }
    }"#;
    let catalog = parse_models_dev_catalog(catalog).expect("v2 parses");
    let model = &catalog["openai"]["gpt-vision"];
    assert_eq!(
        model
            .modalities
            .as_ref()
            .and_then(|value| value.get("input")),
        Some(&serde_json::json!(["text", "image"]))
    );
    assert!(model.supports_image_input());
}

#[test]
fn parses_v1_catalog_with_reasoning_flag() {
    let catalog = parse_models_dev_catalog(V1_CATALOG).expect("v1 parses");
    let openai = &catalog["openai"];
    assert!(openai["o3-mini"].variants.contains_key("medium"));
    assert!(openai["gpt-4o"].variants.is_empty());
    assert_eq!(
        openai["o3-mini"].limit.map(|limit| limit.context),
        Some(200_000)
    );
}

#[test]
fn rejects_malformed_catalog_json() {
    assert!(parse_models_dev_catalog("{not json").is_err());
    assert!(parse_models_dev_catalog("[]").is_err());
}

#[test]
fn cache_path_lives_under_config() {
    if let Ok(path) = catalog_cache_path() {
        assert!(
            path.to_string_lossy()
                .ends_with("config/models_catalog_cache.json"),
            "{}",
            path.display()
        );
    }
}

#[test]
fn parses_cost_and_pricing_into_normalized_model_pricing() {
    let json = r#"{
      "anthropic": {
        "id": "anthropic",
        "name": "Anthropic",
        "models": {
          "claude-sonnet-4-5": {
            "id": "claude-sonnet-4-5",
            "type": "chat",
            "name": "Claude Sonnet 4.5",
            "cost": {
              "input": 3.0,
              "output": 15.0,
              "cache_read": 0.3,
              "cache_write": 3.75
            }
          },
          "claude-haiku-4": {
            "id": "claude-haiku-4",
            "type": "chat",
            "name": "Claude Haiku 4",
            "pricing": {
              "input": 0.8,
              "output": 4.0,
              "cacheRead": 0.08,
              "cacheWrite": -1.0
            }
          },
          "free-or-unpriced": {
            "id": "free-or-unpriced",
            "type": "chat",
            "name": "Unpriced",
            "cost": {
              "input": -2.0
            }
          }
        }
      }
    }"#;
    let catalog = parse_models_dev_catalog(json).expect("catalog parses");
    let anthropic = &catalog["anthropic"];

    let sonnet = &anthropic["claude-sonnet-4-5"];
    assert_eq!(
        sonnet.parsed_pricing(),
        Some(super::super::ModelPricing {
            input: Some(3.0),
            output: Some(15.0),
            cache_read: Some(0.3),
            cache_write: Some(3.75),
            tiers: Vec::new(),
        })
    );
    assert_eq!(
        sonnet.pricing,
        Some(serde_json::json!({
            "input": 3.0,
            "output": 15.0,
            "cacheRead": 0.3,
            "cacheWrite": 3.75
        }))
    );

    let haiku = &anthropic["claude-haiku-4"];
    assert_eq!(
        haiku.parsed_pricing(),
        Some(super::super::ModelPricing {
            input: Some(0.8),
            output: Some(4.0),
            cache_read: Some(0.08),
            cache_write: None,
            tiers: Vec::new(),
        })
    );

    let unpriced = &anthropic["free-or-unpriced"];
    assert_eq!(unpriced.pricing, None);
    assert_eq!(unpriced.parsed_pricing(), None);
}

#[test]
fn parses_v2_nested_cost_tiers_and_filters_non_builtin_providers() {
    let json = r#"{
      "anthropic": {
        "id": "anthropic",
        "name": "Anthropic",
        "models": {
          "claude-sonnet-5": {
            "id": "claude-sonnet-5",
            "type": "chat",
            "name": "Claude Sonnet 5",
            "cost": {
              "text": {
                "input": {
                  "price": 3.0,
                  "cache": { "read": 0.3, "write": { "5m": 3.75, "1h": 6.0 } },
                  "overrides": [
                    {
                      "when": { "context": { "gt": 200000 } },
                      "price": 6.0,
                      "cache": { "read": 0.6, "write": { "5m": 7.5 } }
                    }
                  ]
                },
                "output": {
                  "price": 15.0,
                  "overrides": [
                    { "when": { "context": { "gt": 200000 } }, "price": 22.5 }
                  ]
                }
              }
            }
          }
        }
      },
      "some-removed-vendor": {
        "id": "some-removed-vendor",
        "name": "Removed Vendor",
        "models": {
          "foo": { "id": "foo", "type": "chat", "name": "Foo" }
        }
      }
    }"#;
    let catalog = parse_models_dev_catalog(json).expect("v2 catalog parses");
    assert!(
        !catalog.contains_key("some-removed-vendor"),
        "非白名单供应商应被过滤"
    );
    let sonnet = &catalog["anthropic"]["claude-sonnet-5"];
    let pricing = sonnet.parsed_pricing().expect("v2 nested pricing parsed");
    assert_eq!(pricing.effective_rates(200_000), (3.0, 15.0, 0.3, 3.75));
    assert_eq!(pricing.effective_rates(200_001), (6.0, 22.5, 0.6, 7.5));
}

#[test]
fn parses_v2_reasoning_caps_for_deepseek_and_google_xhigh() {
    let json = r#"{
      "deepseek": {
        "id": "deepseek",
        "name": "DeepSeek",
        "models": {
          "deepseek-v4-pro": {
            "id": "deepseek-v4-pro",
            "type": "chat",
            "name": "DeepSeek V4 Pro",
            "limit": {"context": 1000000, "output": 131072},
            "capabilities": {
              "reasoning": {
                "supported": true,
                "toggle": true,
                "default": {"type": "effort", "value": "high"},
                "effort": ["low", "high", "max", "default", "high"]
              }
            }
          }
        }
      },
      "google": {
        "id": "google",
        "name": "Google",
        "models": {
          "gemini-4-neon": {
            "id": "gemini-4-neon",
            "type": "chat",
            "name": "Gemini 4 Neon",
            "limit": {"context": 1048576, "output": 65536},
            "capabilities": {
              "reasoning": {
                "supported": true,
                "default": {"type": "effort", "value": "high"},
                "effort": ["low", "medium", "high", "xhigh"]
              }
            }
          },
          "gemini-4-argon": {
            "id": "gemini-4-argon",
            "type": "chat",
            "name": "Gemini 4 Argon",
            "limit": {"context": 1048576, "output": 65536},
            "capabilities": {
              "reasoning": {
                "supported": true,
                "default": {"type": "effort", "value": "medium"},
                "effort": ["low", "medium", "high"]
              }
            }
          }
        }
      }
    }"#;
    let catalog = parse_models_dev_catalog(json).expect("v2 caps parse");
    let ds = &catalog["deepseek"]["deepseek-v4-pro"];
    assert_eq!(
        ds.variants.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["high", "low", "max", "none"],
        "DeepSeek 严禁生成 medium，且必须保留 none/low/high/max"
    );
    assert_eq!(
        ds.variants["none"]["requestExtra"]["thinking"]["type"],
        "disabled"
    );
    assert_eq!(
        ds.variants["max"]["requestExtra"]["thinking"]["type"],
        "enabled"
    );
    assert_eq!(ds.variant.as_deref(), Some("high"));

    let neon = &catalog["google"]["gemini-4-neon"];
    assert_eq!(
        neon.variants.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["high", "low", "medium", "xhigh"]
    );
    assert_eq!(neon.variants["xhigh"]["thinkingLevel"], "xhigh");
    assert_eq!(neon.variants["xhigh"]["includeThoughts"], true);
    assert_eq!(neon.variant.as_deref(), Some("high"));

    let argon = &catalog["google"]["gemini-4-argon"];
    assert_eq!(argon.variant.as_deref(), Some("medium"));
}

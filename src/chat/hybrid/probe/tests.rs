use super::*;

#[test]
fn strip_jsonc_handles_comments_urls_and_trailing_commas() {
    let raw = r#"{
        // "model": "commented/model",
        "baseUrl": "https://api.example.com/v1", /* inline block */
        "model": "opencode-go/deepseek-v4.1-flash#medium",
        "nested": [
            "a",
            "b",
        ],
    }"#;
    let model = parse_opencode_default_model_jsonc(raw);
    assert_eq!(
        model.as_deref(),
        Some("opencode-go/deepseek-v4.1-flash#medium")
    );
}

#[test]
fn parse_opencode_default_model_supports_v2_object_and_agent_fallback() {
    let v2_with_variant = r#"{
        "model": {
            "providerID": "google",
            "model": "gemini-4-neon",
            "variant": "high"
        }
    }"#;
    assert_eq!(
        parse_opencode_default_model_jsonc(v2_with_variant).as_deref(),
        Some("google/gemini-4-neon#high")
    );

    let v2_default_variant = r#"{
        "model": {
            "providerID": "openai",
            "model": "gpt-5",
            "variant": "default"
        }
    }"#;
    assert_eq!(
        parse_opencode_default_model_jsonc(v2_default_variant).as_deref(),
        Some("openai/gpt-5")
    );

    let agent_fallback = r#"{
        "default_agent": "coder",
        "agent": {
            "coder": {
                "model": {
                    "providerID": "anthropic",
                    "model": "claude-sonnet-4",
                    "variant": "medium"
                }
            }
        }
    }"#;
    assert_eq!(
        parse_opencode_default_model_jsonc(agent_fallback).as_deref(),
        Some("anthropic/claude-sonnet-4#medium")
    );

    let agents_default_build = r#"{
        "agents": {
            "build": { "model": "openai/gpt-5" }
        }
    }"#;
    assert_eq!(
        parse_opencode_default_model_jsonc(agents_default_build).as_deref(),
        Some("openai/gpt-5")
    );
}

#[test]
fn parse_opencode_models_output_dedupes_and_filters_noise() {
    let stdout = "\n# header\nopenai/gpt-5\nanthropic/claude-sonnet-4\nopenai/gpt-5\nnot a model line\n9router/gemini/gemini-4-argon\n";
    let options = parse_opencode_models_output(stdout);
    let values: Vec<&str> = options.iter().map(|opt| opt.value.as_str()).collect();
    assert_eq!(
        values,
        vec![
            "openai/gpt-5",
            "anthropic/claude-sonnet-4",
            "9router/gemini/gemini-4-argon",
        ]
    );
}

#[test]
fn parse_opencode_state_model_json_reads_recent_and_non_default_variant() {
    let raw = r#"{
        "recent": [
            {"providerID": "google", "modelID": "gemini-4-neon"},
            {"providerID": "openai", "modelID": "gpt-5"}
        ],
        "variant": {
            "google/gemini-4-neon": "medium"
        }
    }"#;
    assert_eq!(
        parse_opencode_state_model_json(raw).as_deref(),
        Some("google/gemini-4-neon#medium")
    );

    let default_variant = r#"{
        "recent": [{"providerID": "openai", "modelID": "gpt-5"}],
        "variant": {"openai/gpt-5": "default"}
    }"#;
    assert_eq!(
        parse_opencode_state_model_json(default_variant).as_deref(),
        Some("openai/gpt-5")
    );
}

#[test]
fn parse_opencode_model_variants_jsonc_extracts_and_sorts_reasoning_levels() {
    let raw = r#"{
        // provider config
        "provider": {
            "9router": {
                "models": {
                    "beyondpower/ds": {
                        "variants": {
                            "max": {"reasoningEffort": "max"},
                            "low": {"reasoningEffort": "low"},
                            "high": {"reasoningEffort": "high"},
                            "medium": {"reasoningEffort": "medium"},
                        }
                    }
                }
            }
        }
    }"#;
    let map = parse_opencode_model_variants_jsonc(raw);
    assert_eq!(
        map.get("9router/beyondpower/ds"),
        Some(&vec![
            "low".to_string(),
            "medium".to_string(),
            "high".to_string(),
            "max".to_string(),
        ])
    );

    let providers_array = r#"{
        "providers": {
            "google": {
                "models": {
                    "gemini-4-neon": {
                        "variants": ["high", "low", "medium"]
                    }
                }
            }
        }
    }"#;
    let map2 = parse_opencode_model_variants_jsonc(providers_array);
    assert_eq!(
        map2.get("google/gemini-4-neon"),
        Some(&vec![
            "low".to_string(),
            "medium".to_string(),
            "high".to_string(),
        ])
    );
}

#[test]
fn parse_opencode_api_models_json_extracts_builtin_models_and_variants() {
    let raw = r#"{
        "data": [
            {
                "providerID": "google",
                "id": "gemini-4-neon",
                "name": "Gemini 4 Neon",
                "enabled": true,
                "variants": [
                    {"id": "xhigh", "settings": {}},
                    {"id": "low", "settings": {}},
                    {"id": "high", "settings": {}},
                    {"id": "medium", "settings": {}}
                ]
            },
            {
                "providerID": "disabled",
                "id": "hidden-model",
                "name": "Disabled Model",
                "enabled": false,
                "variants": ["low"]
            },
            {
                "providerID": "opencode-go",
                "id": "hungerg-free",
                "name": "HungerG Free",
                "variants": []
            }
        ]
    }"#;
    let (models, variants) = parse_opencode_api_models_json(raw);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].value, "google/gemini-4-neon");
    assert_eq!(models[0].name, "Gemini 4 Neon");
    assert_eq!(models[1].value, "opencode-go/hungerg-free");
    assert!(!models.iter().any(|m| m.value == "disabled/hidden-model"));
    assert!(!variants.contains_key("disabled/hidden-model"));
    assert_eq!(
        variants.get("google/gemini-4-neon"),
        Some(&vec![
            "low".to_string(),
            "medium".to_string(),
            "high".to_string(),
            "xhigh".to_string(),
        ])
    );
    assert!(!variants.contains_key("opencode-go/hungerg-free"));
}

#[cfg(unix)]
#[tokio::test]
async fn run_probe_command_timeout_terminates_isolated_process_group() {
    let pgid_file = std::env::temp_dir().join(format!("lx-probe-pgid-{}.pid", std::process::id()));
    let _ = std::fs::remove_file(&pgid_file);
    let script = format!(
        "python3 -c 'import time; time.sleep(30)' & echo $$ > \"{}\"; wait",
        pgid_file.display()
    );

    let out = run_probe_command(
        Path::new("sh"),
        &["-c", &script],
        None,
        Duration::from_millis(150),
        "test probe",
    )
    .await;
    assert!(out.is_none());

    let raw = std::fs::read_to_string(&pgid_file).expect("pgid file written by probe shell");
    let _ = std::fs::remove_file(&pgid_file);
    let pgid: u32 = raw.trim().parse().expect("valid pgid");
    for _ in 0..20 {
        if !crate::platform::process_group_has_members(pgid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pgid),
        "entire isolated process group {pgid} (including grandchild) must be killed on timeout"
    );
}

#[test]
fn parse_agy_models_output_extracts_tab_rows_and_ignores_status_lines() {
    let raw = "\
Fetching available models...\n\
# comment\n\
\n\
gemini-2.5-pro\tGemini 2.5 Pro\n\
gemini-2.5-flash\tGemini 2.5 Flash\n\
gemini-2.5-pro\tDuplicate Should Be Ignored\n\
";
    let parsed = parse_agy_models_output(raw);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].value, "gemini-2.5-pro");
    assert_eq!(parsed[0].name, "Gemini 2.5 Pro");
    assert_eq!(parsed[1].value, "gemini-2.5-flash");
    assert_eq!(parsed[1].name, "Gemini 2.5 Flash");
}

#[test]
fn parse_codex_config_toml_extracts_top_level_model_and_effort() {
    let raw = r#"
# user comment
model = "gpt-5.4" # inline comment
model_reasoning_effort = 'high'

[profiles.fast]
model = "gpt-5-mini"
"#;
    assert_eq!(
        parse_codex_config_toml(raw).as_deref(),
        Some("gpt-5.4#high")
    );

    let bare = "model = \"o3\"\n";
    assert_eq!(parse_codex_config_toml(bare).as_deref(), Some("o3"));
    assert_eq!(
        parse_codex_config_toml("[profiles.only]\nmodel = \"x\""),
        None
    );
}

#[test]
fn parse_claude_settings_json_extracts_model() {
    let raw = r#"{"model": "claude-sonnet-4-5", "permissions": {}}"#;
    assert_eq!(
        parse_claude_settings_json(raw).as_deref(),
        Some("claude-sonnet-4-5")
    );
    assert_eq!(parse_claude_settings_json(r#"{"model": "  "}"#), None);
    assert_eq!(parse_claude_settings_json("not json"), None);
}

#[test]
fn parse_claude_settings_models_reads_env_defaults_and_aliases() {
    let raw = r#"{
        "env": {
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5[1M]",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-5[1M]",
            "ANTHROPIC_DEFAULT_FABLE_MODEL": "claude-fable-5[1M]",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-haiku-4-5",
            "CLAUDE_CODE_SUBAGENT_MODEL": "ocg/deepseek-v4.1-flash[1M]"
        },
        "modelSettings": {
            "deepseek-flash": {"effortLevel": "xhigh"}
        }
    }"#;
    let (default_model, options, variants) = external::parse_claude_settings_models(raw);
    assert_eq!(default_model.as_deref(), Some("default"));
    let values: Vec<&str> = options.iter().map(|o| o.value.as_str()).collect();
    assert!(values.contains(&"default"));
    assert!(values.contains(&"opus"));
    assert!(values.contains(&"fable"));
    assert!(values.contains(&"sonnet"));
    assert!(values.contains(&"haiku"));
    assert!(values.contains(&"ocg/deepseek-v4.1-flash[1M]"));
    assert!(values.contains(&"deepseek-flash"));
    assert_eq!(
        options
            .iter()
            .find(|o| o.value == "sonnet")
            .and_then(|o| o.description.as_deref()),
        Some("claude-sonnet-5[1M]")
    );
    assert_eq!(
        variants.get("opus").map(Vec::as_slice),
        Some(
            &[
                "default".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
                "xhigh".to_string(),
                "max".to_string()
            ][..]
        )
    );
}

#[test]
fn parse_codex_catalog_json_extracts_slug_and_display_name() {
    let raw = r#"{
        "models": [
            {"slug": "gpt-5.6-sol", "display_name": "5.6 Sol", "description": "Frontier"},
            {"id": "ocg/deepseek-v4", "name": "DeepSeek V4"}
        ]
    }"#;
    let parsed = external::parse_codex_catalog_json(raw);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].value, "gpt-5.6-sol");
    assert_eq!(parsed[0].name, "5.6 Sol");
    assert_eq!(parsed[1].value, "ocg/deepseek-v4");
    assert_eq!(parsed[1].name, "DeepSeek V4");
}

#[cfg(unix)]
#[tokio::test]
async fn probe_provider_models_async_probes_claude_acp_session_models() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("lx-probe-claude-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let script = dir.join("mock_claude_acp.py");
    std::fs::write(
        &script,
        r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rpc_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"close": {}}}}})
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "sessionId": "ses_claude_probe",
                "configOptions": [
                    {
                        "id": "model",
                        "category": "model",
                        "currentValue": "default",
                        "options": [
                            {"value": "default", "name": "Default (recommended)", "description": "Opus"},
                            {"value": "sonnet", "name": "Sonnet 5", "description": "Custom Sonnet"}
                        ]
                    }
                ]
            }
        })
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    )
    .expect("write script");
    let mut perms = std::fs::metadata(&script).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    let probed = probe_provider_models_async("claude".to_string(), script, Some(dir.clone())).await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(probed.provider, "claude");
    assert!(
        probed
            .available_models
            .iter()
            .any(|m| m.value == "sonnet" && m.name == "Sonnet 5"),
        "available_models={:?}",
        probed.available_models
    );
    assert!(probed.model_variants.contains_key("sonnet"));
}

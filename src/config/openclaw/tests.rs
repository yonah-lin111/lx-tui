//! `config::openclaw` 单元测试：默认值、往返、校验、0600 权限、本机探测与生效连接参数。

use std::path::PathBuf;

use super::*;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-openclaw-cfg-{}-{label}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn defaults_and_partial_json_round_trip() {
    let defaults = OpenClawSettings::default();
    assert!(defaults.enabled);
    assert_eq!(defaults.gateway_url, DEFAULT_GATEWAY_URL);
    assert!(defaults.auth_token.is_empty());
    assert!(defaults.default_agent.is_empty());
    assert!(defaults.desktop_notifications);
    assert!(defaults.in_app_alerts);
    assert!(!defaults.background_connect);

    let from_empty: OpenClawSettings = serde_json::from_str("{}").expect("empty object");
    assert_eq!(from_empty, defaults);

    let from_partial: OpenClawSettings =
        serde_json::from_str(r#"{"enabled":false,"default_agent":"lily","unknown":123}"#)
            .expect("partial object");
    assert!(!from_partial.enabled);
    assert_eq!(from_partial.gateway_url, DEFAULT_GATEWAY_URL);
    assert_eq!(from_partial.default_agent, "lily");
    assert!(from_partial.desktop_notifications);
}

#[test]
fn missing_file_returns_defaults_and_malformed_returns_error() {
    let dir = temp_dir("missing");
    let missing_path = dir.join("openclaw.json");
    let loaded = load_openclaw_from(&missing_path).expect("missing file returns default");
    assert_eq!(loaded, OpenClawSettings::default());

    let bad_path = dir.join("bad.json");
    std::fs::write(&bad_path, "{").expect("write malformed json");
    assert!(load_openclaw_from(&bad_path).is_err());

    let invalid_url_path = dir.join("invalid-url.json");
    std::fs::write(
        &invalid_url_path,
        r#"{"gateway_url":"http://127.0.0.1:18789"}"#,
    )
    .expect("write invalid url json");
    assert!(load_openclaw_from(&invalid_url_path).is_err());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn validate_accepts_valid_urls_and_rejects_bad_inputs() {
    for valid_url in [
        "ws://127.0.0.1:18789",
        "wss://gateway.example.com/ws",
        "ws://localhost",
        "ws://[::1]:18789",
        "wss://user@127.0.0.1:18789/path?x=1",
    ] {
        let settings = OpenClawSettings {
            gateway_url: valid_url.to_string(),
            auth_token: "tok_abc123".to_string(),
            default_agent: "main".to_string(),
            ..OpenClawSettings::default()
        };
        assert!(validate(&settings).is_ok(), "expected valid: {valid_url}");
    }

    for invalid_url in [
        "",
        "http://127.0.0.1:18789",
        "https://127.0.0.1:18789",
        "ws://",
        "wss://",
        "ws://:18789",
        "ws:///path",
        "ws://[]",
        "ws://[::1",
        "ws://127.0.0.1:",
        "ws://127.0.0.1:notaport",
        " ws://127.0.0.1:18789",
        "ws://127.0.0.1:18789 ",
        "ws://127.0.0.1:18789\n",
    ] {
        let settings = OpenClawSettings {
            gateway_url: invalid_url.to_string(),
            ..OpenClawSettings::default()
        };
        assert!(
            validate(&settings).is_err(),
            "expected invalid url: {invalid_url:?}"
        );
    }

    let bad_token = OpenClawSettings {
        auth_token: "tok with space".to_string(),
        ..OpenClawSettings::default()
    };
    assert!(validate(&bad_token).is_err());

    let ctrl_token = OpenClawSettings {
        auth_token: "tok\x07".to_string(),
        ..OpenClawSettings::default()
    };
    assert!(validate(&ctrl_token).is_err());

    let bad_agent = OpenClawSettings {
        default_agent: "main agent".to_string(),
        ..OpenClawSettings::default()
    };
    assert!(validate(&bad_agent).is_err());

    let ctrl_agent = OpenClawSettings {
        default_agent: "main\n".to_string(),
        ..OpenClawSettings::default()
    };
    assert!(validate(&ctrl_agent).is_err());
}

#[test]
fn save_and_load_round_trip_with_atomic_write_and_0600_permissions() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("config").join("openclaw.json");
    let settings = OpenClawSettings {
        enabled: false,
        default_gateway: "lab-mac".to_string(),
        gateways: vec![
            OpenClawGatewayProfile::default(),
            OpenClawGatewayProfile {
                id: "lab-mac".to_string(),
                name: "Lab Mac mini".to_string(),
                enabled: true,
                gateway_url: "ws://192.168.1.50:18789".to_string(),
                auth_token: "secret-gateway-token".to_string(),
                device_token: "dev-tok-999".to_string(),
                default_agent: "lily".to_string(),
                allow_empty_token: false,
            },
        ],
        desktop_notifications: false,
        in_app_alerts: true,
        background_connect: false,
        gateway_url: "ws://192.168.1.50:18789".to_string(),
        auth_token: "secret-gateway-token".to_string(),
        default_agent: "lily".to_string(),
    };

    save_openclaw_to(&path, &settings).expect("save openclaw");
    let loaded = load_openclaw_from(&path).expect("load openclaw");
    assert_eq!(loaded, settings);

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

    // 保存非法配置时应先于写盘被拒绝。
    let mut invalid = settings.clone();
    invalid.gateways[1].gateway_url = "http://192.168.1.50:18789".to_string();
    assert!(save_openclaw_to(&path, &invalid).is_err());
    assert_eq!(load_openclaw_from(&path).expect("unchanged"), settings);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn legacy_flat_json_migrates_to_local_gateway_profile() {
    let dir = temp_dir("legacy-migrate");
    let path = dir.join("openclaw.json");
    let legacy_json = r#"{
        "enabled": true,
        "gateway_url": "ws://192.168.1.88:19000",
        "auth_token": "legacy-tok",
        "default_agent": "coder",
        "desktop_notifications": false,
        "in_app_alerts": true,
        "background_connect": false
    }"#;
    std::fs::write(&path, legacy_json).expect("write legacy json");

    let loaded = load_openclaw_from(&path).expect("load legacy");
    assert_eq!(loaded.default_gateway, LOCAL_GATEWAY_ID);
    assert_eq!(loaded.gateways.len(), 1);
    assert_eq!(loaded.gateways[0].id, LOCAL_GATEWAY_ID);
    assert_eq!(loaded.gateways[0].name, "Local");
    assert_eq!(loaded.gateways[0].gateway_url, "ws://192.168.1.88:19000");
    assert_eq!(loaded.gateways[0].auth_token, "legacy-tok");
    assert_eq!(loaded.gateways[0].default_agent, "coder");
    assert!(!loaded.desktop_notifications);
    assert!(!loaded.background_connect);
    assert_eq!(loaded.gateway_url, "ws://192.168.1.88:19000");
    assert_eq!(loaded.auth_token, "legacy-tok");
    assert_eq!(loaded.default_agent, "coder");

    save_openclaw_to(&path, &loaded).expect("save migrated");
    let saved_raw = std::fs::read_to_string(&path).expect("read saved");
    let saved_val: serde_json::Value = serde_json::from_str(&saved_raw).expect("parse saved");
    assert!(saved_val.get("gateways").is_some());
    assert!(saved_val.get("gateway_url").is_none());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn multi_host_validation_rejects_duplicates_bad_ids_and_missing_default() {
    let empty = OpenClawSettings {
        gateways: Vec::new(),
        ..OpenClawSettings::default()
    };
    assert!(validate(&empty).is_err());

    let duplicate = OpenClawSettings {
        gateways: vec![
            OpenClawGatewayProfile::default(),
            OpenClawGatewayProfile::default(),
        ],
        ..OpenClawSettings::default()
    };
    assert!(validate(&duplicate).is_err());

    for bad_id in ["", "bad id", "bad/id", "host:1", "中文"] {
        let mut settings = OpenClawSettings::default();
        settings.gateways[0].id = bad_id.to_string();
        assert!(
            validate(&settings).is_err(),
            "expected invalid id: {bad_id:?}"
        );
    }

    let mut bad_device_token = OpenClawSettings::default();
    bad_device_token.gateways[0].device_token = "tok with space".to_string();
    assert!(validate(&bad_device_token).is_err());

    let mut bad_name = OpenClawSettings::default();
    bad_name.gateways[0].name = "   ".to_string();
    assert!(validate(&bad_name).is_err());

    let missing_default = OpenClawSettings {
        default_gateway: "nonexistent-host".to_string(),
        ..OpenClawSettings::default()
    };
    assert!(validate(&missing_default).is_err());
}

#[test]
fn is_loopback_gateway_url_distinguishes_local_and_lan_hosts() {
    for local_url in [
        "ws://127.0.0.1:18789",
        "ws://127.0.1.5:18789/ws",
        "wss://LOCALHOST:18789",
        "ws://user@sub.localhost:18789/path?x=1",
        "ws://[::1]:18789",
        "ws://[0:0:0:0:0:0:0:1]:18789",
        "ws://::1",
        "WSS://127.0.0.1:18789",
        "ws://[::ffff:127.0.0.1]:18789",
    ] {
        assert!(
            is_loopback_gateway_url(local_url),
            "expected loopback: {local_url}"
        );
    }

    for remote_url in [
        "ws://192.168.1.50:18789",
        "wss://10.0.0.8:18789",
        "ws://mac-mini.local:18789",
        "ws://gateway.internal:18789",
        "http://127.0.0.1:18789",
        "",
    ] {
        assert!(
            !is_loopback_gateway_url(remote_url),
            "expected non-loopback: {remote_url}"
        );
    }
}

#[test]
fn gateway_address_display_extracts_host_and_port() {
    assert_eq!(
        gateway_address_display("ws://127.0.0.1:18789"),
        "127.0.0.1:18789"
    );
    assert_eq!(
        gateway_address_display("wss://192.168.210.219:18789/ws?v=3"),
        "192.168.210.219:18789"
    );
    assert_eq!(
        gateway_address_display("ws://user@mac-mini.local:18789/path"),
        "mac-mini.local:18789"
    );
    assert_eq!(gateway_address_display("ws://[::1]:18789"), "[::1]:18789");
    assert_eq!(
        gateway_address_display("WSS://127.0.0.1:18789"),
        "127.0.0.1:18789"
    );
}

#[test]
fn strip_ws_scheme_handles_case_and_utf8_boundaries() {
    assert_eq!(strip_ws_scheme("ws:中"), None);
    assert_eq!(strip_ws_scheme("中文中文"), None);
    assert_eq!(
        strip_ws_scheme("WSS://127.0.0.1:18789"),
        Some("127.0.0.1:18789")
    );
    assert_eq!(strip_ws_scheme("ws://"), Some(""));
    assert!(validate_gateway_url("WSS://127.0.0.1:18789").is_ok());
    assert!(validate_gateway_url("ws:中").is_err());
    assert!(validate_gateway_url("中文中文").is_err());
}

#[test]
fn resolve_connection_params_for_profile_never_falls_back_for_remote_hosts() {
    let local_detection = LocalOpenClawDetection {
        config_path: PathBuf::from("/tmp/.openclaw/openclaw.json"),
        installed: true,
        gateway_url: "ws://127.0.0.1:19001".to_string(),
        auth_mode: Some("none".to_string()),
        auth_token: Some("local-tok".to_string()),
        default_agent: Some("main".to_string()),
        configured_agents: vec!["main".to_string()],
    };

    let remote_empty = OpenClawGatewayProfile {
        id: "lab".to_string(),
        name: "Lab".to_string(),
        enabled: true,
        gateway_url: "ws://192.168.1.50:18789".to_string(),
        auth_token: String::new(),
        device_token: String::new(),
        default_agent: String::new(),
        allow_empty_token: false,
    };
    assert_eq!(
        resolve_connection_params_for_profile(&remote_empty, Some(&local_detection)),
        None
    );

    let remote_allow_empty = OpenClawGatewayProfile {
        allow_empty_token: true,
        ..remote_empty.clone()
    };
    assert_eq!(
        resolve_connection_params_for_profile(&remote_allow_empty, Some(&local_detection)),
        Some(ResolvedConnectionParams {
            gateway_url: "ws://192.168.1.50:18789".to_string(),
            auth_token: String::new(),
            device_token: String::new(),
            used_auto_detect: false,
            allow_empty_token: true,
        })
    );

    let remote_with_tokens = OpenClawGatewayProfile {
        auth_token: "shared-tok".to_string(),
        device_token: "dev-tok".to_string(),
        ..remote_empty
    };
    assert_eq!(
        resolve_connection_params_for_profile(&remote_with_tokens, Some(&local_detection)),
        Some(ResolvedConnectionParams {
            gateway_url: "ws://192.168.1.50:18789".to_string(),
            auth_token: "shared-tok".to_string(),
            device_token: "dev-tok".to_string(),
            used_auto_detect: false,
            allow_empty_token: false,
        })
    );
}

#[test]
fn device_identity_persists_with_0600_and_rejects_corrupt_file() {
    let dir = temp_dir("device-id");
    let path = dir.join("config").join("openclaw_device.json");

    let created = load_or_create_device_identity_in(&path).expect("create device identity");
    assert_eq!(created.device_id.len(), 64);
    assert!(!created.public_key.is_empty());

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

    let reloaded = load_or_create_device_identity_in(&path).expect("reload device identity");
    assert_eq!(reloaded.device_id, created.device_id);
    assert_eq!(reloaded.public_key, created.public_key);

    let bad_path = dir.join("corrupt.json");
    std::fs::write(&bad_path, "{broken").expect("write corrupt");
    assert!(load_or_create_device_identity_in(&bad_path).is_err());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn detect_local_openclaw_parses_agents_list_array_format() {
    let dir = temp_dir("detect-list");
    let path = dir.join("openclaw.json");
    let json = r#"{
        "gateway": {
            "port": 18789,
            "auth": {
                "mode": "token",
                "token": "local-dev-token"
            }
        },
        "agents": {
            "defaults": {
                "model": { "primary": "google/gemini-3.8-flash" }
            },
            "list": [
                { "id": "main", "default": true },
                { "id": "lily", "name": "Lily" },
                { "id": "lucy", "name": "Lucy" },
                { "id": "amy", "name": "Amy" }
            ]
        }
    }"#;
    std::fs::write(&path, json).expect("write openclaw.json");

    let detected = detect_local_openclaw_from(&path).expect("detect");
    assert_eq!(detected.config_path, path);
    assert!(detected.installed);
    assert_eq!(detected.gateway_url, "ws://127.0.0.1:18789");
    assert_eq!(detected.auth_mode.as_deref(), Some("token"));
    assert_eq!(detected.auth_token.as_deref(), Some("local-dev-token"));
    assert_eq!(detected.default_agent.as_deref(), Some("main"));
    assert_eq!(
        detected.configured_agents,
        vec![
            "main".to_string(),
            "lily".to_string(),
            "lucy".to_string(),
            "amy".to_string()
        ]
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn detect_local_openclaw_parses_agents_entries_map_and_system_agent_default() {
    let dir = temp_dir("detect-entries");
    let path = dir.join("openclaw.json");
    let json = r#"{
        "gateway": {
            "port": 19999,
            "auth": {
                "mode": "token",
                "token": ""
            }
        },
        "agents": {
            "defaults": {
                "systemAgent": { "agentId": "lucy" }
            },
            "entries": {
                "amy": {},
                "lily": {},
                "lucy": {},
                "main": {}
            }
        }
    }"#;
    std::fs::write(&path, json).expect("write openclaw.json");

    let detected = detect_local_openclaw_from(&path).expect("detect");
    assert_eq!(detected.gateway_url, "ws://127.0.0.1:19999");
    assert_eq!(detected.auth_mode.as_deref(), Some("token"));
    assert_eq!(detected.auth_token, None);
    assert_eq!(detected.default_agent.as_deref(), Some("lucy"));
    assert_eq!(
        detected.configured_agents,
        vec![
            "amy".to_string(),
            "lily".to_string(),
            "lucy".to_string(),
            "main".to_string()
        ]
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn detect_local_openclaw_returns_none_for_missing_or_malformed_files() {
    let dir = temp_dir("detect-missing");
    assert_eq!(detect_local_openclaw_from(&dir.join("missing.json")), None);

    let bad = dir.join("bad.json");
    std::fs::write(&bad, "{not-json").expect("write bad");
    assert_eq!(detect_local_openclaw_from(&bad), None);

    let non_object = dir.join("array.json");
    std::fs::write(&non_object, "[1, 2, 3]").expect("write array");
    assert_eq!(detect_local_openclaw_from(&non_object), None);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn effective_connection_params_falls_back_only_when_token_empty_and_url_default() {
    let detection = LocalOpenClawDetection {
        config_path: PathBuf::from("/tmp/.openclaw/openclaw.json"),
        installed: true,
        gateway_url: "ws://127.0.0.1:19001".to_string(),
        auth_mode: Some("token".to_string()),
        auth_token: Some("auto-tok".to_string()),
        default_agent: Some("main".to_string()),
        configured_agents: vec!["main".to_string()],
    };

    let default_settings = OpenClawSettings::default();
    assert_eq!(
        effective_connection_params_with_detection(&default_settings, Some(detection.clone())),
        (
            "ws://127.0.0.1:19001".to_string(),
            "auto-tok".to_string(),
            true
        )
    );
    assert_eq!(
        effective_connection_params_with_detection(&default_settings, None),
        (DEFAULT_GATEWAY_URL.to_string(), String::new(), false)
    );

    let custom_url = OpenClawSettings {
        gateway_url: "ws://127.0.0.1:20000".to_string(),
        ..OpenClawSettings::default()
    };
    assert_eq!(
        effective_connection_params_with_detection(&custom_url, Some(detection.clone())),
        ("ws://127.0.0.1:20000".to_string(), String::new(), false)
    );

    let explicit_token = OpenClawSettings {
        auth_token: "manual-tok".to_string(),
        ..OpenClawSettings::default()
    };
    assert_eq!(
        effective_connection_params_with_detection(&explicit_token, Some(detection)),
        (
            DEFAULT_GATEWAY_URL.to_string(),
            "manual-tok".to_string(),
            false
        )
    );
}

#[test]
fn resolve_connection_params_allows_empty_token_when_local_auth_mode_is_none() {
    let none_detection = LocalOpenClawDetection {
        config_path: PathBuf::from("/tmp/.openclaw/openclaw.json"),
        installed: true,
        gateway_url: "ws://127.0.0.1:19123".to_string(),
        auth_mode: Some("none".to_string()),
        auth_token: None,
        default_agent: Some("main".to_string()),
        configured_agents: vec!["main".to_string()],
    };

    let default_settings = OpenClawSettings::default();
    assert_eq!(
        resolve_connection_params_with_detection(&default_settings, Some(&none_detection)),
        EffectiveOpenClawConnection {
            gateway_url: "ws://127.0.0.1:19123".to_string(),
            auth_token: String::new(),
            used_auto_detect: true,
            allow_empty_token: true,
        }
    );

    let saved_local_settings = OpenClawSettings {
        gateway_url: "ws://127.0.0.1:19123".to_string(),
        ..OpenClawSettings::default()
    };
    assert_eq!(
        resolve_connection_params_with_detection(&saved_local_settings, Some(&none_detection)),
        EffectiveOpenClawConnection {
            gateway_url: "ws://127.0.0.1:19123".to_string(),
            auth_token: String::new(),
            used_auto_detect: false,
            allow_empty_token: true,
        }
    );

    let custom_remote = OpenClawSettings {
        gateway_url: "ws://127.0.0.1:29999".to_string(),
        ..OpenClawSettings::default()
    };
    assert_eq!(
        resolve_connection_params_with_detection(&custom_remote, Some(&none_detection)),
        EffectiveOpenClawConnection {
            gateway_url: "ws://127.0.0.1:29999".to_string(),
            auth_token: String::new(),
            used_auto_detect: false,
            allow_empty_token: false,
        }
    );
}

#[test]
fn token_preview_redacts_and_formats_lengths_safely() {
    assert_eq!(token_preview(""), None);
    assert_eq!(token_preview("   "), None);
    assert_eq!(token_preview("abc"), Some("••••".to_string()));
    assert_eq!(token_preview("1234567"), Some("••••".to_string()));
    assert_eq!(token_preview("12345678"), Some("••••".to_string()));
    assert_eq!(token_preview("abcdefghijkl"), Some("ab...kl".to_string()));
    assert_eq!(
        token_preview("abcdefghijklmno"),
        Some("ab...no".to_string())
    );
    assert_eq!(
        token_preview("abcdefghijklmnop"),
        Some("abcd...mnop".to_string())
    );
    assert_eq!(
        token_preview("  secret-gateway-token  "),
        Some("secr...oken".to_string())
    );
}

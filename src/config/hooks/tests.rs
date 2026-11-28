//! `config::hooks` 单元测试：Schema 往返、哈希稳定性与原子读写。

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::*;

#[test]
fn hooks_file_round_trip_and_strict_unknown_fields() {
    let raw = r#"{
      "description": "Test hooks",
      "hooks": {
        "PreToolUse": [
          {
            "matcher": "Bash|exec_command",
            "hooks": [
              {
                "type": "command",
                "command": "echo hi",
                "timeout": 15,
                "async": false,
                "statusMessage": "Checking...",
                "onFailure": "block",
                "additionalContextLimit": 2500
              }
            ]
          }
        ],
        "Stop": [
          {
            "hooks": [
              {
                "type": "agent",
                "prompt": "Check tests",
                "maxSteps": 10
              }
            ]
          }
        ]
      }
    }"#;
    let parsed = parse_hooks_file(raw).expect("valid hooks json");
    assert_eq!(parsed.hooks.pre_tool_use.len(), 1);
    assert_eq!(parsed.hooks.stop.len(), 1);

    let reserialized = serde_json::to_string_pretty(&parsed).expect("serialize");
    let reparsed = parse_hooks_file(&reserialized).expect("reparse");
    assert_eq!(parsed, reparsed);

    let unknown = r#"{"hooks": {}, "unexpected": true}"#;
    assert!(parse_hooks_file(unknown).is_err());
}

#[test]
fn compute_hook_hash_is_deterministic_and_sensitive_to_changes() {
    let mut input_a = Map::new();
    input_a.insert("b".into(), Value::from(2));
    input_a.insert("a".into(), Value::from(1));

    let mut input_b = Map::new();
    input_b.insert("a".into(), Value::from(1));
    input_b.insert("b".into(), Value::from(2));

    let h1 = HookHandlerConfig::McpTool {
        server: "feishu".into(),
        tool: "send".into(),
        input: input_a,
        timeout_sec: Some(10),
        is_async: true,
        status_message: None,
        on_failure: None,
        additional_context_limit: None,
    };
    let h2 = HookHandlerConfig::McpTool {
        server: "feishu".into(),
        tool: "send".into(),
        input: input_b,
        timeout_sec: Some(10),
        is_async: true,
        status_message: None,
        on_failure: None,
        additional_context_limit: None,
    };
    assert_eq!(
        compute_hook_hash(HookEventName::Stop, Some("  "), &h1),
        compute_hook_hash(HookEventName::Stop, None, &h2)
    );

    let modified = HookHandlerConfig::Command {
        command: "echo v2".into(),
        command_windows: None,
        timeout_sec: None,
        is_async: false,
        status_message: None,
        on_failure: None,
        additional_context_limit: None,
    };
    let original = HookHandlerConfig::Command {
        command: "echo v1".into(),
        command_windows: None,
        timeout_sec: None,
        is_async: false,
        status_message: None,
        on_failure: None,
        additional_context_limit: None,
    };
    assert_ne!(
        compute_hook_hash(HookEventName::PreToolUse, Some("Bash"), &original),
        compute_hook_hash(HookEventName::PreToolUse, Some("Bash"), &modified)
    );
    assert_ne!(
        compute_hook_hash(HookEventName::PreToolUse, Some("Bash"), &original),
        compute_hook_hash(HookEventName::PreToolUse, Some("Edit"), &original)
    );
}

#[test]
fn save_and_load_hooks_file_and_state() {
    let dir = std::env::temp_dir().join(format!("lx-hooks-a2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let hooks_path = dir.join("config").join("hooks.json");
    let state_path = dir.join("config").join("hooks_state.json");

    let mut file = HooksFile::default();
    file.hooks.session_start.push(MatcherGroup {
        matcher: Some("startup".into()),
        hooks: vec![HookHandlerConfig::Command {
            command: "echo hello".into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(&hooks_path, &file).expect("save hooks file");
    assert_eq!(load_hooks_file(&hooks_path).expect("load"), Some(file));

    let mut hooks_map = BTreeMap::new();
    hooks_map.insert(
        "repo:/tmp/x:pre_tool_use:0:0".into(),
        HookEntryState {
            enabled: Some(true),
            trusted_hash: Some("abc123".into()),
        },
    );
    let state = HooksStateFile { hooks: hooks_map };
    save_hooks_state(&state_path, &state).expect("save state");
    assert_eq!(load_hooks_state(&state_path).expect("load state"), state);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn event_name_capabilities_and_parsing() {
    assert_eq!(HookEventName::ALL.len(), 14);
    for event in HookEventName::ALL {
        assert_eq!(HookEventName::parse_name(event.pascal_name()), Some(event));
        assert_eq!(HookEventName::parse_name(event.label()), Some(event));
    }
    assert!(HookEventName::PreToolUse.supports_matcher());
    assert!(!HookEventName::UserPromptSubmit.supports_matcher());
    assert!(!HookEventName::Stop.supports_matcher());
    assert!(!HookEventName::SessionEnd.supports_async());
    assert!(!HookEventName::Interrupt.supports_async());
    assert!(!HookEventName::PostModelRequest.supports_blocking());
}

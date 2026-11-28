//! `config::hooks` 单元测试：Schema 往返、哈希稳定性、三层发现、worktree 归位、信任判定与校验规则。

use std::collections::BTreeMap;
use std::process::Command;

use serde_json::{Map, Value};

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-hooks-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn cmd_handler(command: &str) -> HookHandlerConfig {
    HookHandlerConfig::Command {
        command: command.into(),
        command_windows: None,
        timeout_sec: None,
        is_async: false,
        status_message: None,
        on_failure: None,
        additional_context_limit: None,
    }
}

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

    let original = cmd_handler("echo v1");
    let modified = cmd_handler("echo v2");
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
    let dir = temp_dir("save-load");
    let hooks_path = dir.join("config").join("hooks.json");
    let state_path = dir.join("config").join("hooks_state.json");

    let mut file = HooksFile::default();
    file.hooks.session_start.push(MatcherGroup {
        matcher: Some("startup".into()),
        hooks: vec![cmd_handler("echo hello")],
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

#[test]
fn three_layer_discovery_order_and_repo_trust_state_machine() {
    let dir = temp_dir("three-layer");
    let repo_root = dir.join("repo");
    std::fs::create_dir_all(&repo_root).expect("repo dir");

    let user_path = dir.join("user_hooks.json");
    let project_path = dir.join("project_hooks.json");
    let repo_path = repo_hooks_path(&repo_root);
    let state_path = dir.join("hooks_state.json");

    let mut user_file = HooksFile::default();
    user_file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("Bash".into()),
        hooks: vec![cmd_handler("echo user")],
    });
    save_hooks_file(&user_path, &user_file).expect("user save");

    let mut project_file = HooksFile::default();
    project_file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("Edit".into()),
        hooks: vec![cmd_handler("echo project")],
    });
    save_hooks_file(&project_path, &project_file).expect("project save");

    let mut repo_file = HooksFile::default();
    repo_file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("Write".into()),
        hooks: vec![cmd_handler("echo repo-v1")],
    });
    save_hooks_file(&repo_path, &repo_file).expect("repo save");

    let paths = HookDiscoveryPaths {
        user_path: Some(user_path),
        project_local_path: Some(project_path),
        repo_path: Some(repo_path.clone()),
        repo_root: Some(repo_root),
        state_path: Some(state_path.clone()),
    };

    // 1. 初次发现：User 与 ProjectLocal 自动信任，Repo 为 Untrusted 不入 handlers。
    let r1 = discover_hooks_from_paths(&paths);
    assert_eq!(r1.handlers.len(), 2);
    assert_eq!(r1.handlers[0].source, HookSource::User);
    assert_eq!(r1.handlers[1].source, HookSource::ProjectLocal);
    assert_eq!(r1.handlers[0].display_order, 0);
    assert_eq!(r1.handlers[1].display_order, 1);
    assert_eq!(r1.entries.len(), 3);
    assert_eq!(r1.entries[2].trust_status, HookTrustStatus::Untrusted);
    assert!(!r1.entries[2].runnable);
    assert_eq!(r1.pending_review_count, 1);
    assert!(r1.pending_review_fingerprint.is_some());

    // 2. 写入哈希批准：Repo 进入 handlers。
    let mut state = HooksStateFile::default();
    state.hooks.insert(
        r1.entries[2].key.clone(),
        HookEntryState {
            enabled: Some(true),
            trusted_hash: Some(r1.entries[2].content_hash.clone()),
        },
    );
    save_hooks_state(&state_path, &state).expect("save state");

    let r2 = discover_hooks_from_paths(&paths);
    assert_eq!(r2.handlers.len(), 3);
    assert_eq!(r2.handlers[2].source, HookSource::Repo);
    assert_eq!(r2.entries[2].trust_status, HookTrustStatus::Trusted);
    assert_eq!(r2.pending_review_count, 0);
    assert!(r2.pending_review_fingerprint.is_none());

    // 3. 篡改 Repo 命令：状态变 Modified 且从 handlers 踢出。
    repo_file.hooks.pre_tool_use[0].hooks[0] = cmd_handler("echo repo-tampered");
    save_hooks_file(&repo_path, &repo_file).expect("repo update");
    let r3 = discover_hooks_from_paths(&paths);
    assert_eq!(r3.handlers.len(), 2);
    assert_eq!(r3.entries[2].trust_status, HookTrustStatus::Modified);
    assert!(!r3.entries[2].runnable);
    assert_eq!(r3.pending_review_count, 1);
    assert_ne!(r3.pending_review_fingerprint, r1.pending_review_fingerprint);

    // 4. 禁用 User Hook：即使 Trusted 也不入 handlers。
    state.hooks.insert(
        r3.entries[0].key.clone(),
        HookEntryState {
            enabled: Some(false),
            trusted_hash: None,
        },
    );
    save_hooks_state(&state_path, &state).expect("disable user");
    let r4 = discover_hooks_from_paths(&paths);
    assert_eq!(r4.handlers.len(), 1);
    assert_eq!(r4.handlers[0].source, HookSource::ProjectLocal);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn malformed_layer_produces_warning_without_breaking_other_layers() {
    let dir = temp_dir("malformed");
    let user_path = dir.join("user.json");
    let repo_path = dir.join("repo.json");
    std::fs::write(&user_path, "{ not valid json").expect("write broken");

    let mut project_file = HooksFile::default();
    project_file.hooks.stop.push(MatcherGroup {
        matcher: None,
        hooks: vec![cmd_handler("echo ok")],
    });
    let project_path = dir.join("project.json");
    save_hooks_file(&project_path, &project_file).expect("save project");

    let report = discover_hooks_from_paths(&HookDiscoveryPaths {
        user_path: Some(user_path),
        project_local_path: Some(project_path),
        repo_path: Some(repo_path),
        repo_root: Some(dir.clone()),
        state_path: None,
    });
    assert_eq!(report.handlers.len(), 1);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("failed to load hooks config"))
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validation_clamps_timeouts_rejects_invalid_fields_and_block_policies() {
    let dir = temp_dir("validation");
    let user_path = dir.join("user.json");
    let mut file = HooksFile::default();

    // SessionEnd: async 强制同步，timeout clamp 1..=3，matcher 忽略警告。
    file.hooks.session_end.push(MatcherGroup {
        matcher: Some("exit".into()),
        hooks: vec![
            HookHandlerConfig::Command {
                command: "echo bye".into(),
                command_windows: None,
                timeout_sec: Some(99),
                is_async: true,
                status_message: None,
                on_failure: None,
                additional_context_limit: None,
            },
            // SessionEnd 不支持 onFailure: block -> 跳过。
            HookHandlerConfig::Command {
                command: "echo bad-block".into(),
                command_windows: None,
                timeout_sec: Some(1),
                is_async: false,
                status_message: None,
                on_failure: Some(HookFailurePolicy::Block),
                additional_context_limit: None,
            },
        ],
    });

    // async command 不允许 onFailure: block -> 跳过。
    file.hooks.pre_tool_use.push(MatcherGroup {
        matcher: Some("Bash".into()),
        hooks: vec![
            HookHandlerConfig::Command {
                command: "echo bad-async-block".into(),
                command_windows: None,
                timeout_sec: None,
                is_async: true,
                status_message: None,
                on_failure: Some(HookFailurePolicy::Block),
                additional_context_limit: None,
            },
            HookHandlerConfig::McpTool {
                server: "s".into(),
                tool: "t".into(),
                input: Map::new(),
                timeout_sec: None,
                is_async: false,
                status_message: None,
                on_failure: None,
                additional_context_limit: Some(99_999),
            },
        ],
    });

    // 非法正则 matcher -> 整组跳过。
    file.hooks.post_tool_use.push(MatcherGroup {
        matcher: Some("[unclosed".into()),
        hooks: vec![cmd_handler("echo never")],
    });

    // Prompt 与 Agent 参数限制 + 空命令/空 prompt 跳过。
    file.hooks.stop.push(MatcherGroup {
        matcher: Some("ignored".into()),
        hooks: vec![
            HookHandlerConfig::Prompt {
                prompt: "  ".into(),
                model: None,
                timeout_sec: None,
                status_message: None,
                on_failure: None,
            },
            HookHandlerConfig::Prompt {
                prompt: "review".into(),
                model: Some("openai/gpt-4.1-mini".into()),
                timeout_sec: Some(500),
                status_message: None,
                on_failure: None,
            },
            HookHandlerConfig::Agent {
                prompt: "inspect".into(),
                model: None,
                timeout_sec: Some(999),
                max_steps: Some(99),
                status_message: None,
                on_failure: Some(HookFailurePolicy::Block),
            },
        ],
    });

    save_hooks_file(&user_path, &file).expect("save");
    let report = discover_hooks_from_paths(&HookDiscoveryPaths {
        user_path: Some(user_path),
        ..HookDiscoveryPaths::default()
    });

    // 应保留 4 条合法 handler：SessionEnd 1、PreToolUse MCP 1、Stop Prompt 1、Stop Agent 1。
    assert_eq!(report.handlers.len(), 4, "warnings: {:?}", report.warnings);
    assert_eq!(report.handlers[0].timeout_sec, SHORT_EVENT_MAX_TIMEOUT_SEC);
    assert!(!report.handlers[0].spec.is_async());
    assert_eq!(
        report.handlers[1].spec,
        NormalizedHandlerSpec::McpTool {
            server: "s".into(),
            tool: "t".into(),
            input: Map::new(),
            is_async: false,
            additional_context_limit: Some(MAX_MCP_ADDITIONAL_CONTEXT_LIMIT),
        }
    );
    assert_eq!(report.handlers[2].timeout_sec, PROMPT_MAX_TIMEOUT_SEC);
    assert_eq!(report.handlers[3].timeout_sec, AGENT_MAX_TIMEOUT_SEC);
    assert_eq!(
        report.handlers[3].spec,
        NormalizedHandlerSpec::Agent {
            prompt: "inspect".into(),
            model: None,
            max_steps: AGENT_MAX_STEPS_LIMIT,
        }
    );

    let errors = validate_hooks_file(&file);
    assert!(errors.len() >= 4, "errors: {errors:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_repo_root_maps_linked_worktree_back_to_main_checkout() {
    let dir = temp_dir("worktree");
    let main_repo = dir.join("main");
    let wt_repo = dir.join("wt");
    std::fs::create_dir_all(&main_repo).expect("main dir");

    let ok_init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&main_repo)
        .status()
        .is_ok_and(|s| s.success());
    if !ok_init {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let _ = Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(&main_repo)
        .status();
    let _ = Command::new("git")
        .args(["config", "user.name", "Tester"])
        .current_dir(&main_repo)
        .status();
    let _ = Command::new("git")
        .args(["commit", "--allow-empty", "-m", "init", "-q"])
        .current_dir(&main_repo)
        .status();
    let wt_ok = Command::new("git")
        .args(["worktree", "add", "-q", "-b", "wt-branch"])
        .arg(&wt_repo)
        .current_dir(&main_repo)
        .status()
        .is_ok_and(|s| s.success());
    if wt_ok {
        let canonical_main = std::fs::canonicalize(&main_repo).expect("canonical main");
        assert_eq!(resolve_repo_root(&wt_repo), canonical_main);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

//! `config::plan_mode` 持久化、归一化、校验与三态优先级测试。

use super::*;

fn temp_config_path(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lx-plan-mode-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir.join("plan_mode.json")
}

#[test]
fn default_config_is_valid_and_has_expected_defaults() {
    let cfg = PlanModeConfig::default();
    assert!(cfg.validate().is_ok());
    assert!(cfg.is_builtin_enabled("read"));
    assert!(cfg.is_builtin_enabled("search"));
    assert!(cfg.is_builtin_enabled("web_search"));
    assert!(cfg.is_builtin_enabled("inspect_command"));
    assert!(cfg.is_builtin_enabled("ask"));
    assert!(cfg.is_builtin_enabled("spawn_agent"));
    assert!(cfg.is_builtin_enabled("mcp_resources"));
    assert!(cfg.is_builtin_enabled("change_directory"));
    for prog in ["rg", "git", "wc", "ls", "stat", "file", "diff", "find"] {
        assert!(cfg.is_inspect_program_allowed(prog), "missing {prog}");
    }
}

#[test]
fn validate_rejects_locked_forbidden_and_unknown_items() {
    for forbidden in [
        "exec_command",
        "write_stdin",
        "edit",
        "write",
        "apply_patch",
    ] {
        let mut cfg = PlanModeConfig::default();
        cfg.enabled_builtin_tools.insert(forbidden.to_string());
        let err = cfg.validate().expect_err("must reject forbidden tool");
        assert!(err.to_string().contains("permanently blocked"), "{err}");
    }

    let mut bad_prog = PlanModeConfig::default();
    bad_prog.inspect_programs.insert("bash".to_string());
    assert!(bad_prog.validate().is_err());

    let mut bad_mcp = PlanModeConfig::default();
    bad_mcp
        .mcp_tool_rules
        .insert("no_slash_key".to_string(), PlanMcpRule::Allow);
    assert!(bad_mcp.validate().is_err());
}

#[test]
fn mcp_rule_precedence_prefers_tool_over_server_over_default() {
    let mut cfg = PlanModeConfig::default();
    cfg.mcp_server_rules
        .insert("srv".to_string(), PlanMcpRule::Allow);
    cfg.mcp_tool_rules
        .insert("srv/danger".to_string(), PlanMcpRule::Deny);
    cfg.mcp_server_rules
        .insert("blocked_srv".to_string(), PlanMcpRule::Deny);
    cfg.mcp_tool_rules
        .insert("blocked_srv/safe_get".to_string(), PlanMcpRule::Allow);

    assert_eq!(cfg.mcp_rule_for("srv", "read_item"), PlanMcpRule::Allow);
    assert_eq!(cfg.mcp_rule_for("srv", "danger"), PlanMcpRule::Deny);
    assert_eq!(cfg.mcp_rule_for("blocked_srv", "other"), PlanMcpRule::Deny);
    assert_eq!(
        cfg.mcp_rule_for("blocked_srv", "safe_get"),
        PlanMcpRule::Allow
    );
    assert!(cfg.is_explicit_tool_allow("blocked_srv", "safe_get"));
    assert!(!cfg.is_explicit_tool_allow("srv", "read_item"));
    assert_eq!(cfg.mcp_rule_for("unknown", "foo"), PlanMcpRule::Default);
}

#[test]
fn save_and_reload_round_trips_and_strips_default_rules() {
    let path = temp_config_path("roundtrip");
    let mut cfg = PlanModeConfig::default();
    cfg.enabled_builtin_tools.remove("web_search");
    cfg.enabled_builtin_tools
        .insert("change_directory".to_string());
    cfg.inspect_programs.remove("find");
    cfg.mcp_server_rules
        .insert("ctx".to_string(), PlanMcpRule::Default);
    cfg.mcp_server_rules
        .insert("github".to_string(), PlanMcpRule::Allow);
    cfg.mcp_tool_rules
        .insert("github/delete_repo".to_string(), PlanMcpRule::Deny);

    save_plan_mode_to(&path, &cfg).expect("save");
    let loaded = load_plan_mode_or_default(&path).expect("load");
    assert!(!loaded.is_builtin_enabled("web_search"));
    assert!(loaded.is_builtin_enabled("change_directory"));
    assert!(!loaded.is_inspect_program_allowed("find"));
    assert!(!loaded.mcp_server_rules.contains_key("ctx"));
    assert_eq!(
        loaded.mcp_server_rules.get("github"),
        Some(&PlanMcpRule::Allow)
    );
    assert_eq!(
        loaded.mcp_tool_rules.get("github/delete_repo"),
        Some(&PlanMcpRule::Deny)
    );

    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

#[test]
fn plan_mode_config_hard_blocks_resume_agent_and_send_input_regardless_of_spawn_agent() {
    for toggle_spawn in [true, false] {
        for forbidden in ["resume_agent", "send_input"] {
            let mut cfg = PlanModeConfig::default();
            if !toggle_spawn {
                cfg.enabled_builtin_tools.remove("spawn_agent");
            } else {
                cfg.enabled_builtin_tools.insert("spawn_agent".to_string());
            }
            cfg.enabled_builtin_tools.insert(forbidden.to_string());
            assert!(
                cfg.validate().is_err(),
                "{forbidden} must remain rejected in PlanModeConfig (spawn_agent={toggle_spawn})"
            );
            assert!(!PlanModeConfig::default().is_builtin_enabled(forbidden));
        }
    }
}

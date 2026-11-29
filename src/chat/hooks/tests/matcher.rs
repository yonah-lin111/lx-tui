//! `HookMatcher` 与工具名别名兼容测试。

use crate::chat::hooks::{HookMatcher, HookScope, permission_mode_str, tool_matcher_candidates};
use crate::config::hooks::HookEventName;
use crate::config::sandbox::SandboxMode;

#[test]
fn matcher_all_exact_and_regex_semantics() {
    let all = HookMatcher::parse(None).expect("all");
    assert!(all.matches("anything"));
    assert!(
        HookMatcher::parse(Some("  *  "))
            .expect("star")
            .matches("x")
    );

    let exact = HookMatcher::parse(Some("Bash|Edit")).expect("exact");
    assert!(exact.matches("Bash"));
    assert!(exact.matches("Edit"));
    assert!(!exact.matches("BashTool"));
    assert!(!exact.matches("Editor"));

    let regex = HookMatcher::parse(Some("^mcp__feishu__.*$")).expect("regex");
    assert!(regex.matches("mcp__feishu__send_message"));
    assert!(!regex.matches("mcp__other__send_message"));

    assert!(HookMatcher::parse(Some("[broken")).is_err());
}

#[test]
fn tool_matcher_candidates_support_lx_canonical_and_claude_codex_aliases() {
    let bash = HookMatcher::parse(Some("Bash")).expect("bash");
    assert!(bash.matches_any(&tool_matcher_candidates("exec_command")));

    let apply_patch = HookMatcher::parse(Some("apply_patch")).expect("patch");
    assert!(apply_patch.matches_any(&tool_matcher_candidates("edit")));
    assert!(apply_patch.matches_any(&tool_matcher_candidates("write")));

    let grep = HookMatcher::parse(Some("Grep|Glob")).expect("grep");
    assert!(grep.matches_any(&tool_matcher_candidates("search")));

    let mcp = HookMatcher::parse(Some("mcp__github__.*")).expect("mcp");
    assert!(mcp.matches_any(&tool_matcher_candidates("mcp__github__create_issue")));
}

#[test]
fn permission_mode_and_scope_mappings() {
    assert_eq!(
        permission_mode_str(SandboxMode::ReadOnly, false),
        "readOnly"
    );
    assert_eq!(
        permission_mode_str(SandboxMode::WorkspaceWrite, false),
        "default"
    );
    assert_eq!(
        permission_mode_str(SandboxMode::DangerFullAccess, false),
        "bypassPermissions"
    );
    assert_eq!(
        permission_mode_str(SandboxMode::ReadOnly, true),
        "bypassPermissions"
    );
    assert_eq!(
        HookScope::for_event(HookEventName::SessionStart),
        HookScope::Session
    );
    assert_eq!(
        HookScope::for_event(HookEventName::PreToolUse),
        HookScope::Turn
    );
}

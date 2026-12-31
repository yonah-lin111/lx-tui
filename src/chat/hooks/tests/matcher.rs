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
fn hyphenated_mcp_tool_names_use_exact_match_not_unanchored_regex() {
    let single = HookMatcher::parse(Some("mcp__my-srv__read")).expect("exact hyphenated");
    assert!(matches!(single, HookMatcher::Exact(_)));
    assert!(single.matches("mcp__my-srv__read"));
    assert!(!single.matches("mcp__my-srv__read_file"));
    assert!(!single.matches("prefix_mcp__my-srv__read"));

    let multi = HookMatcher::parse(Some("write|edit|mcp__my-srv__run-cmd")).expect("multi exact");
    assert!(matches!(multi, HookMatcher::Exact(_)));
    assert!(multi.matches("write"));
    assert!(multi.matches("edit"));
    assert!(multi.matches("mcp__my-srv__run-cmd"));
    assert!(!multi.matches("write_stdin"));
    assert!(!multi.matches("mcp__my-srv__run-cmd-v2"));

    for pattern in [
        "^mcp__github__.*",
        "mcp__my-srv__read.*",
        "write.edit",
        "tool[0-9]+",
        "read?",
        "edit$",
    ] {
        let parsed = HookMatcher::parse(Some(pattern)).expect("regex");
        assert!(
            matches!(parsed, HookMatcher::Regex(_)),
            "{pattern} must parse as Regex"
        );
    }
    let gh = HookMatcher::parse(Some("^mcp__github__.*")).expect("gh regex");
    assert!(gh.matches("mcp__github__create_issue"));
    assert!(!gh.matches("other_mcp__github__create_issue"));
}

#[test]
fn tool_matcher_candidates_support_lx_canonical_and_claude_codex_aliases() {
    let bash = HookMatcher::parse(Some("Bash")).expect("bash");
    assert!(bash.matches_any(&tool_matcher_candidates("exec_command")));

    let apply_patch = HookMatcher::parse(Some("apply_patch")).expect("patch");
    assert!(apply_patch.matches_any(&tool_matcher_candidates("edit")));
    assert!(apply_patch.matches_any(&tool_matcher_candidates("write")));
    assert!(apply_patch.matches_any(&tool_matcher_candidates("apply_patch")));

    let edit_matcher = HookMatcher::parse(Some("Edit|edit")).expect("edit matcher");
    assert!(edit_matcher.matches_any(&tool_matcher_candidates("apply_patch")));

    let grep = HookMatcher::parse(Some("Grep|Glob")).expect("grep");
    assert!(grep.matches_any(&tool_matcher_candidates("search")));

    let mcp = HookMatcher::parse(Some("mcp__github__.*")).expect("mcp");
    assert!(mcp.matches_any(&tool_matcher_candidates("mcp__github__create_issue")));
    assert!(!mcp.matches_any(&tool_matcher_candidates("other_mcp__github__create_issue")));
}

#[test]
fn mixed_exact_and_mcp_wildcard_matcher_avoids_substring_false_positives() {
    let mixed = HookMatcher::parse(Some("write|mcp__srv-a__.*")).expect("mixed");
    assert!(matches!(mixed, HookMatcher::Mixed { .. }));
    assert!(mixed.matches("write"));
    assert!(mixed.matches_any(&tool_matcher_candidates("write")));
    assert!(mixed.matches("mcp__srv-a__read"));
    assert!(mixed.matches_any(&tool_matcher_candidates("mcp__srv-a__read")));
    assert!(!mixed.matches("write_stdin"));
    assert!(!mixed.matches_any(&tool_matcher_candidates("write_stdin")));
    assert!(!mixed.matches("other_mcp__srv-a__read"));
    assert!(!mixed.matches_any(&tool_matcher_candidates("other_mcp__srv-a__read")));

    let alias_write = HookMatcher::parse(Some("Write|mcp__srv-a__.*")).expect("alias write");
    assert!(alias_write.matches_any(&tool_matcher_candidates("write")));
    let alias_patch = HookMatcher::parse(Some("apply_patch|mcp__srv-a__.*")).expect("alias patch");
    assert!(alias_patch.matches_any(&tool_matcher_candidates("write")));

    let search_mixed = HookMatcher::parse(Some("search|mcp__srv-a__.*")).expect("search mixed");
    assert!(search_mixed.matches_any(&tool_matcher_candidates("search")));
    assert!(!search_mixed.matches_any(&tool_matcher_candidates("web_search")));
    assert!(!search_mixed.matches("web_search"));

    let multi_mcp = HookMatcher::parse(Some("mcp__srv-a__.*|mcp__srv-b__.*")).expect("multi mcp");
    assert!(matches!(multi_mcp, HookMatcher::Regex(_)));
    assert!(multi_mcp.matches("mcp__srv-a__read"));
    assert!(multi_mcp.matches("mcp__srv-b__write"));
    assert!(!multi_mcp.matches("other_mcp__srv-a__read"));

    let grouped = HookMatcher::parse(Some("^(foo|bar)$")).expect("grouped");
    assert!(matches!(grouped, HookMatcher::Regex(_)));
    assert!(grouped.matches("foo"));
    assert!(grouped.matches("bar"));
    assert!(!grouped.matches("foobar"));
    assert!(!grouped.matches("xfoo"));

    let escaped = HookMatcher::parse(Some(r"write|foo\|bar")).expect("escaped pipe");
    assert!(matches!(escaped, HookMatcher::Mixed { .. }));
    assert!(escaped.matches("write"));
    assert!(escaped.matches("foo|bar"));
    assert!(!escaped.matches("write_stdin"));

    let char_class = HookMatcher::parse(Some("[a|b]|write")).expect("char class");
    assert!(matches!(char_class, HookMatcher::Mixed { .. }));
    assert!(char_class.matches("write"));
    assert!(!char_class.matches("write_stdin"));

    assert!(HookMatcher::parse(Some("write|[broken")).is_err());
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

#[test]
fn todo_tool_matcher_accepts_new_legacy_and_claude_aliases() {
    let from_new = tool_matcher_candidates(crate::chat::plan::UPDATE_TODO_TOOL);
    assert!(from_new.contains(&"update_todo"));
    assert!(from_new.contains(&"update_plan"));
    assert!(from_new.contains(&"TodoWrite"));

    let from_legacy = tool_matcher_candidates(crate::chat::plan::LEGACY_UPDATE_PLAN_TOOL);
    assert!(from_legacy.contains(&"update_todo"));
    assert!(from_legacy.contains(&"update_plan"));
    assert!(from_legacy.contains(&"TodoWrite"));
}

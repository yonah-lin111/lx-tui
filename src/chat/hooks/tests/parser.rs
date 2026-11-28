//! Hook 输出协议解析与校验测试。

use serde_json::json;

use crate::chat::hooks::output_parser::{
    looks_like_json, parse_interrupt, parse_permission_request, parse_post_tool_use,
    parse_pre_tool_use, parse_session_start, parse_stop, parse_universal_only,
    parse_user_prompt_submit,
};
use crate::chat::hooks::types::HookPermissionDecision;

#[test]
fn structured_output_rejects_unknown_fields_and_wrong_shapes() {
    for bad in [
        "[]",
        r#"{"systemMessage":123}"#,
        r#"{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":123}}"#,
        r#"{"hookSpecificOutput":{"additionalContext":"missing event name"}}"#,
        r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"wrong event"}}"#,
        r#"{"unexpectedField":true}"#,
        "{",
    ] {
        assert!(looks_like_json(bad));
        assert!(parse_user_prompt_submit(bad).is_none(), "bad: {bad}");
    }
}

#[test]
fn pre_tool_use_validates_allow_deny_and_updated_input() {
    let allow_rewrite = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "updatedInput": {"command": "echo safe"},
            "additionalContext": "sanitized"
        }
    })
    .to_string();
    let parsed = parse_pre_tool_use(&allow_rewrite).expect("valid");
    assert!(parsed.invalid_reason.is_none());
    assert_eq!(parsed.updated_input, Some(json!({"command": "echo safe"})));
    assert_eq!(parsed.additional_context.as_deref(), Some("sanitized"));

    // allow without updatedInput is invalid
    let allow_no_input = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow"
        }
    })
    .to_string();
    assert!(
        parse_pre_tool_use(&allow_no_input)
            .expect("json")
            .invalid_reason
            .is_some()
    );

    // ask is unsupported
    let ask = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "ask"
        }
    })
    .to_string();
    assert!(
        parse_pre_tool_use(&ask)
            .expect("json")
            .invalid_reason
            .is_some()
    );

    // continue: false is unsupported in PreToolUse
    let cont_false = json!({"continue": false}).to_string();
    assert!(
        parse_pre_tool_use(&cont_false)
            .expect("json")
            .invalid_reason
            .is_some()
    );

    // legacy block requires non-empty reason
    let legacy_block = json!({"decision": "block", "reason": "nope"}).to_string();
    assert_eq!(
        parse_pre_tool_use(&legacy_block)
            .expect("json")
            .block_reason
            .as_deref(),
        Some("nope")
    );
}

#[test]
fn permission_request_and_post_tool_use_and_stop_parsing() {
    let allow = json!({
        "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": { "behavior": "allow" }
        }
    })
    .to_string();
    let p_allow = parse_permission_request(&allow).expect("allow");
    assert_eq!(p_allow.decision, Some(HookPermissionDecision::Allow));
    assert!(p_allow.invalid_reason.is_none());

    let reserved = json!({
        "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": { "behavior": "allow", "updatedInput": {} }
        }
    })
    .to_string();
    let p_res = parse_permission_request(&reserved).expect("reserved");
    assert!(p_res.invalid_reason.is_some());
    assert!(p_res.decision.is_none());

    let post_block = json!({
        "decision": "block",
        "reason": "fix lint",
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": "cargo clippy output"
        }
    })
    .to_string();
    let post = parse_post_tool_use(&post_block).expect("post");
    assert!(post.should_block);
    assert_eq!(post.reason.as_deref(), Some("fix lint"));
    assert_eq!(
        post.additional_context.as_deref(),
        Some("cargo clippy output")
    );

    let stop_missing_reason = json!({"decision": "block", "reason": "  "}).to_string();
    let stop = parse_stop(&stop_missing_reason, "Stop").expect("stop");
    assert!(!stop.should_block);
    assert!(stop.invalid_block_reason.is_some());

    let start = json!({
        "continue": false,
        "stopReason": "blocked start",
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": "hello"
        }
    })
    .to_string();
    let ss = parse_session_start(&start).expect("start");
    assert!(!ss.universal.continue_processing);
    assert_eq!(ss.universal.stop_reason.as_deref(), Some("blocked start"));
    assert_eq!(ss.additional_context.as_deref(), Some("hello"));

    let uni =
        parse_universal_only(r#"{"continue":false,"stopReason":"halt","systemMessage":"msg"}"#)
            .expect("uni");
    assert!(!uni.universal.continue_processing);
    assert_eq!(uni.universal.system_message.as_deref(), Some("msg"));

    let intr = parse_interrupt(r#"{"systemMessage":"interrupted"}"#).expect("intr");
    assert_eq!(intr.system_message.as_deref(), Some("interrupted"));
}

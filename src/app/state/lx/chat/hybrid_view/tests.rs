//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn send_arguments_populate_and_preserve_message() {
    let args = r#"{"action":"send","target":"ext_1","message":"Investigate auth timeout"}"#;
    let from_args = HybridToolDetailView::from_arguments(args).expect("send args");
    assert_eq!(from_args.action, "send");
    assert_eq!(from_args.agent_id.as_deref(), Some("ext_1"));
    assert_eq!(
        from_args.message.as_deref(),
        Some("Investigate auth timeout")
    );

    let outcome = HybridOutcome::InputSent {
        agent_id: "ext_1".into(),
        provider: "opencode".into(),
        status: "running".into(),
    };
    let combined = HybridToolDetailView::from_outcome_with_arguments(&outcome, args);
    assert_eq!(combined.provider.as_deref(), Some("opencode"));
    assert_eq!(combined.status.as_deref(), Some("running"));
    assert_eq!(
        combined.message.as_deref(),
        Some("Investigate auth timeout")
    );

    let outcome_json = outcome.to_json().to_string();
    let from_tool = HybridToolDetailView::from_tool(Some(&outcome_json), args).expect("tool");
    assert_eq!(
        from_tool.message.as_deref(),
        Some("Investigate auth timeout")
    );
}

//! 提示词标记与失败/中断轮次引导原语测试。

use super::{SUBAGENT_TURN_ABORTED_MARKER, format_turn_failed_marker, has_cjk};

#[test]
fn turn_failed_marker_formats_with_and_without_reason() {
    let with_reason = format_turn_failed_marker(Some("timeout"));
    assert!(with_reason.starts_with("<turn_failed reason=\"timeout\">\n"));
    assert!(with_reason.ends_with("\n</turn_failed>"));
    assert!(with_reason.contains("failed before completion"));
    assert!(!has_cjk(&with_reason));

    let without_reason = format_turn_failed_marker(None);
    assert!(without_reason.starts_with("<turn_failed>\n"));
    assert!(!without_reason.contains("reason="));
    assert!(without_reason.ends_with("\n</turn_failed>"));

    let blank_reason = format_turn_failed_marker(Some("   \t\n "));
    assert_eq!(blank_reason, without_reason);

    // 现有中断标记保持逐字不变且全英文。
    assert!(SUBAGENT_TURN_ABORTED_MARKER.starts_with("<turn_aborted>\n"));
    assert!(SUBAGENT_TURN_ABORTED_MARKER.ends_with("\n</turn_aborted>"));
    assert!(!has_cjk(SUBAGENT_TURN_ABORTED_MARKER));
}

#[test]
fn turn_failed_marker_escapes_xml_special_chars_and_control_chars() {
    let marker = format_turn_failed_marker(Some("  http \"503\" <bad>&'x'\n\r\t  "));
    assert!(
        marker.starts_with(
            "<turn_failed reason=\"http &quot;503&quot; &lt;bad&gt;&amp;&#39;x&#39;\">\n"
        ),
        "actual: {marker}"
    );
    assert!(!has_cjk(&marker));

    let embedded_ctrl = format_turn_failed_marker(Some("err\nline\x07two"));
    assert!(
        embedded_ctrl.starts_with("<turn_failed reason=\"err line two\">\n"),
        "actual: {embedded_ctrl}"
    );
}

#[test]
fn turn_failed_marker_omits_control_only_reason_and_caps_long_error_code() {
    let ctrl_only = format_turn_failed_marker(Some("\x00\x07\x1b\n\r"));
    assert!(ctrl_only.starts_with("<turn_failed>\n"));
    assert!(!ctrl_only.contains("reason="));

    let long = "E".repeat(400);
    let capped = format_turn_failed_marker(Some(&long));
    let expected_prefix = format!("<turn_failed reason=\"{}...\">\n", "E".repeat(200));
    assert!(
        capped.starts_with(&expected_prefix),
        "expected capped reason, got len={}",
        capped.len()
    );
}

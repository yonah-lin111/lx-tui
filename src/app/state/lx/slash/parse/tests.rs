//! `lx::slash::parse::slash_trigger` 前导空白兼容测试。

use super::*;

#[test]
fn slash_trigger_allows_leading_spaces_and_tabs_before_slash() {
    assert_eq!(slash_trigger("  /model", 8), Some("/model".to_string()));
    assert_eq!(slash_trigger("\t/model", 7), Some("/model".to_string()));
    assert_eq!(slash_trigger(" \t /", 4), Some("/".to_string()));
    assert_eq!(
        slash_trigger("first\n  /cd", 11),
        Some("/cd".to_string()),
        "多行场景允许第二行有前导空白"
    );
    assert_eq!(slash_trigger("  /model ", 9), None, "命令后带空格关闭触发");
    assert_eq!(slash_trigger("text /model", 11), None, "非空白前缀不触发");
    assert_eq!(
        slash_trigger("```\n  /model", 12),
        None,
        "围栏代码块内不触发"
    );
}

#[test]
fn slash_trigger_ignores_out_of_bounds_or_non_boundary_cursor() {
    let text = "/模型";
    assert_eq!(slash_trigger(text, 99), None);
    assert_eq!(slash_trigger(text, 2), None);
    assert_eq!(slash_trigger(text, text.len()), Some("/模型".to_string()));
}

//! `lx::slash::parse::slash_trigger` 前导空白兼容测试。

use super::*;

#[test]
fn slash_trigger_allows_leading_spaces_and_tabs_before_slash() {
    assert_eq!(slash_trigger("  /model", 8), Some("/model".to_string()));
    assert_eq!(slash_trigger("\t/model", 7), Some("/model".to_string()));
    assert_eq!(slash_trigger(" \t /", 4), Some("/".to_string()));
    assert_eq!(
        slash_trigger("first\n  /cd", 11),
        None,
        "多行场景第 2 行起不再误触发 `/` 命令面板"
    );
    assert_eq!(
        slash_trigger("first\n/plan", 11),
        None,
        "第 2 行 `/plan` 不触发命令面板"
    );
    assert_eq!(
        slash_trigger("first\n/build", 12),
        None,
        "第 2 行 `/build` 不触发命令面板"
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
fn parse_plan_and_build_commands_support_multiline_first_token_only() {
    assert_eq!(parse_plan_command("/plan"), Some(None));
    assert_eq!(parse_plan_command("  /plan   "), Some(None));
    assert_eq!(
        parse_plan_command("/plan design auth"),
        Some(Some("design auth"))
    );
    assert_eq!(
        parse_plan_command("/plan\nstep 1\nstep 2"),
        Some(Some("step 1\nstep 2"))
    );
    assert_eq!(
        parse_plan_command("  /plan\tdesign\nline 2"),
        Some(Some("design\nline 2"))
    );
    assert_eq!(parse_plan_command("line 1\n/plan"), None);
    assert_eq!(parse_plan_command("\n/plan"), None);
    assert_eq!(parse_plan_command("/planner"), None);

    assert_eq!(parse_build_command("/build"), Some(None));
    assert_eq!(parse_build_command(" /build  "), Some(None));
    assert_eq!(
        parse_build_command("/build focus on core"),
        Some(Some("focus on core"))
    );
    assert_eq!(
        parse_build_command("/build\nfirst modify core\nthen add tests"),
        Some(Some("first modify core\nthen add tests"))
    );
    assert_eq!(parse_build_command("line 1\n/build"), None);
    assert_eq!(parse_build_command("\n/build"), None);
    assert_eq!(parse_build_command("/builder"), None);
}

#[test]
fn slash_trigger_ignores_out_of_bounds_or_non_boundary_cursor() {
    let text = "/模型";
    assert_eq!(slash_trigger(text, 99), None);
    assert_eq!(slash_trigger(text, 2), None);
    assert_eq!(slash_trigger(text, text.len()), Some("/模型".to_string()));
}

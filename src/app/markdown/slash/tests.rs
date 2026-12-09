//! `markdown::slash::slash_trigger` 前导空白兼容回归测试。

use super::*;

#[test]
fn slash_trigger_allows_leading_spaces_and_tabs() {
    let spaces = slash_trigger("  /add", 6).expect("leading spaces trigger");
    assert_eq!(spaces.line_start, 0);
    assert_eq!(spaces.line_end, 6);
    assert_eq!(spaces.query, "add");

    let tab = slash_trigger("\t/note", 6).expect("leading tab trigger");
    assert_eq!(tab.line_start, 0);
    assert_eq!(tab.line_end, 6);
    assert_eq!(tab.query, "note");

    let mixed = slash_trigger("first\n \t /bug", 13).expect("mixed indent on second line");
    assert_eq!(mixed.line_start, 6);
    assert_eq!(mixed.line_end, 13);
    assert_eq!(mixed.query, "bug");

    assert_eq!(slash_trigger("text /add", 9), None);
    assert_eq!(slash_trigger("```\n  /add", 10), None);
}

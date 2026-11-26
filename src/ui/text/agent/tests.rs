//! Agent 文案守卫：折叠摘要分句的时态 / 单复数、组头计数与行首指示符对齐。

use super::*;

#[test]
fn summary_thought_label_covers_running_and_duration() {
    assert_eq!(summary_thought_label(true, 0), "thinking");
    assert_eq!(summary_thought_label(true, 4_200), "thinking");
    assert_eq!(summary_thought_label(false, 0), "thought");
    assert_eq!(summary_thought_label(false, 901), "thought for 901ms");
    assert_eq!(summary_thought_label(false, 4_200), "thought for 4.2s");
    assert_eq!(summary_thought_label(false, 65_000), "thought for 1m 5s");
}

#[test]
fn summary_read_label_distinguishes_tense_and_count() {
    assert_eq!(summary_read_label(1, true), "reading 1 file");
    assert_eq!(summary_read_label(3, true), "reading 3 files");
    assert_eq!(summary_read_label(1, false), "read 1 file");
    assert_eq!(summary_read_label(3, false), "read 3 files");
}

#[test]
fn summary_search_label_distinguishes_tense_and_count() {
    assert_eq!(summary_search_label(1, true), "searching for 1 pattern");
    assert_eq!(summary_search_label(2, true), "searching for 2 patterns");
    assert_eq!(summary_search_label(1, false), "searched for 1 pattern");
    assert_eq!(summary_search_label(2, false), "searched for 2 patterns");
}

#[test]
fn summary_web_search_label_uses_count_suffixes() {
    assert_eq!(summary_web_search_label(1, true), "searching the web");
    assert_eq!(summary_web_search_label(2, true), "searching the web (2)");
    assert_eq!(summary_web_search_label(1, false), "searched the web");
    assert_eq!(
        summary_web_search_label(3, false),
        "searched the web 3 times"
    );
}

#[test]
fn summary_shell_label_distinguishes_tense_and_count() {
    assert_eq!(summary_shell_label(1, true), "running 1 shell command");
    assert_eq!(summary_shell_label(2, true), "running 2 shell commands");
    assert_eq!(summary_shell_label(1, false), "ran 1 shell command");
    assert_eq!(summary_shell_label(2, false), "ran 2 shell commands");
}

#[test]
fn summary_mcp_label_counts_per_server() {
    assert_eq!(
        summary_mcp_label("codebase-memory-mcp", 1, true),
        "calling codebase-memory-mcp"
    );
    assert_eq!(
        summary_mcp_label("codegraph", 2, true),
        "calling codegraph 2 times"
    );
    assert_eq!(
        summary_mcp_label("codebase-memory-mcp", 1, false),
        "called codebase-memory-mcp"
    );
    assert_eq!(
        summary_mcp_label("codegraph", 2, false),
        "called codegraph 2 times"
    );
}

#[test]
fn summary_curr_time_label_matches_both_tenses() {
    assert_eq!(summary_curr_time_label(1, true), "checking time");
    assert_eq!(summary_curr_time_label(2, true), "checking time (2)");
    assert_eq!(summary_curr_time_label(1, false), "checked time");
    assert_eq!(summary_curr_time_label(2, false), "checked time 2 times");
}

#[test]
fn summary_tool_label_falls_back_to_tool_name() {
    assert_eq!(summary_tool_label("my_tool", 1, true), "calling my_tool");
    assert_eq!(
        summary_tool_label("my_tool", 2, true),
        "calling my_tool 2 times"
    );
    assert_eq!(summary_tool_label("my_tool", 1, false), "called my_tool");
    assert_eq!(
        summary_tool_label("my_tool", 2, false),
        "called my_tool 2 times"
    );
}

#[test]
fn cancelled_label_matches_group_labels() {
    assert_eq!(group_cancelled_label(0), "0 cancelled");
    assert_eq!(group_cancelled_label(2), "2 cancelled");
}

#[test]
fn capitalize_ascii_sentence_upper_cases_first_letter_only() {
    assert_eq!(
        capitalize_ascii_sentence("called mcp, ran 1 shell command"),
        "Called mcp, ran 1 shell command"
    );
    assert_eq!(
        capitalize_ascii_sentence("ran 1 shell command"),
        "Ran 1 shell command"
    );
    assert_eq!(capitalize_ascii_sentence("read 3 files"), "Read 3 files");
    assert_eq!(capitalize_ascii_sentence("123 abc"), "123 Abc");
    assert_eq!(capitalize_ascii_sentence("123"), "123");
    assert_eq!(capitalize_ascii_sentence(""), "");
}

#[test]
fn summary_prefixes_align_to_two_column_gutter() {
    use unicode_width::UnicodeWidthStr;
    assert_eq!(SUMMARY_COLLAPSED_PREFIX, "» ");
    assert_eq!(SUMMARY_EXPANDED_PREFIX, "« ");
    assert_eq!(SUMMARY_COLLAPSED_PULSE_PREFIX, "› ");
    assert_eq!(SUMMARY_EXPANDED_PULSE_PREFIX, "‹ ");
    assert_eq!(SUMMARY_COLLAPSED_PREFIX.width(), 2);
    assert_eq!(SUMMARY_EXPANDED_PREFIX.width(), 2);
    assert_eq!(SUMMARY_COLLAPSED_PULSE_PREFIX.width(), 2);
    assert_eq!(SUMMARY_EXPANDED_PULSE_PREFIX.width(), 2);
    assert_eq!(format!("{STEP_MARK_DOT_FILLED} ").width(), 2);
    assert_eq!(format!("{STEP_MARK_FILLED} ").width(), 2);
}

//! Agent 文案守卫：折叠摘要稳定计数标签、组头计数与行首指示符对齐。

use super::*;

#[test]
fn summary_count_labels_follow_stable_a1_and_c2_conventions() {
    assert_eq!(summary_thought_count_label(1), "1 thought");
    assert_eq!(summary_thought_count_label(3), "3 thoughts");
    assert_eq!(summary_read_count_label(1), "1 read");
    assert_eq!(summary_read_count_label(3), "3 reads");
    assert_eq!(summary_search_count_label(1), "1 search");
    assert_eq!(summary_search_count_label(2), "2 searches");
    assert_eq!(summary_web_search_count_label(1), "1 web search");
    assert_eq!(summary_web_search_count_label(3), "3 web searches");
    assert_eq!(summary_command_count_label(1), "1 command");
    assert_eq!(summary_command_count_label(2), "2 commands");
    assert_eq!(summary_curr_time_count_label(1), "1 time check");
    assert_eq!(summary_curr_time_count_label(2), "2 time checks");
    // MCP 统一 `<count> <server> call(s)`，不使用 (N)
    assert_eq!(
        summary_mcp_count_label("codebase-memory-mcp", 1),
        "1 codebase-memory-mcp call"
    );
    assert_eq!(summary_mcp_count_label("codegraph", 2), "2 codegraph calls");
    // 非 MCP 系统工具不使用 (N)
    assert_eq!(
        summary_system_tool_count_label("change_directory", 1),
        "1 change_directory"
    );
    assert_eq!(
        summary_system_tool_count_label("list_agents", 2),
        "2 list_agents"
    );
    // 尚无完成项时的首个运行态短状态词
    assert_eq!(summary_busy_label("thought", None), "Thinking");
    assert_eq!(summary_busy_label("read", None), "Reading");
    assert_eq!(summary_busy_label("search", None), "Searching");
    assert_eq!(summary_busy_label("web_search", None), "Searching web");
    assert_eq!(summary_busy_label("command", None), "Running command");
    assert_eq!(summary_busy_label("curr_time", None), "Checking time");
    assert_eq!(
        summary_busy_label("mcp", Some("codegraph")),
        "Calling codegraph"
    );
    assert_eq!(
        summary_busy_label("tool", Some("list_agents")),
        "Running list_agents"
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
    assert_eq!(SUMMARY_COLLAPSED_PREFIX.width(), 2);
    assert_eq!(SUMMARY_EXPANDED_PREFIX.width(), 2);
    assert_eq!(format!("{STEP_MARK_DOT_FILLED} ").width(), 2);
    assert_eq!(format!("{STEP_MARK_FILLED} ").width(), 2);
}

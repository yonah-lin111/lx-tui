//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn unknown_command_is_short_enough_for_one_line() {
    let message = unknown_command("/foo");
    assert_eq!(message, "Unknown command /foo · try /model");
    // 极简：一行内放得下（输入框上方那一行会再按实际宽度截断）。
    assert!(message.chars().count() <= 40, "{message}");
}

#[test]
fn long_commands_are_truncated_with_ellipsis() {
    let long = format!("/{}", "x".repeat(UNKNOWN_COMMAND_SAMPLE + 10));
    let message = unknown_command(&long);
    assert!(message.contains('…'), "超长应截断：{message}");
    // 命令名部分不超过取样上限 + 省略号。
    let name = message
        .strip_prefix(UNKNOWN_COMMAND_PREFIX)
        .and_then(|rest| rest.strip_suffix(UNKNOWN_COMMAND_HINT))
        .expect("前缀/尾巴完整");
    assert_eq!(name.chars().count(), UNKNOWN_COMMAND_SAMPLE + 1);
}

#[test]
fn short_commands_are_not_truncated() {
    let message = unknown_command("/model2");
    assert!(!message.contains('…'), "{message}");
}

#[test]
fn surrounding_whitespace_is_trimmed() {
    assert_eq!(
        unknown_command("  /foo  "),
        "Unknown command /foo · try /model"
    );
}

#[test]
fn session_renamed_formats_and_truncates_title() {
    assert_eq!(session_renamed("  fix login  "), "Renamed to \"fix login\"");
    let long = "x".repeat(UNKNOWN_COMMAND_SAMPLE + 5);
    let msg = session_renamed(&long);
    assert!(msg.contains('…'), "{msg}");
}

/// 只显示输出方向；` tok` 只挂一次。
#[test]
fn stats_label_shows_time_and_downward_tokens_only() {
    assert_eq!(
        stream_stats_label(Some(2_700), Some(320)).as_deref(),
        Some("(3s · ↓320 tok)")
    );
    assert_eq!(
        stream_stats_label(None, Some(1_200)).as_deref(),
        Some("(↓1.2k tok)")
    );
    assert_eq!(
        stream_stats_label(Some(2_000), None).as_deref(),
        Some("(2s)")
    );
    assert_eq!(stream_stats_label(None, None), None, "全空整段不画");
    assert_eq!(stream_stats_label(Some(0), None), None, "0ms 不算耗时");
}

/// 耗时最小单位是秒：永远不会出现 `ms`。
#[test]
fn stats_label_never_shows_milliseconds() {
    for (ms, expected) in [
        (120i64, "0s"),
        (999, "1s"),
        (1_400, "1s"),
        (4_200, "4s"),
        (38_400, "38s"),
        (72_000, "1m 12s"),
    ] {
        let label = stream_stats_label(Some(ms), None).expect("有耗时");
        assert_eq!(label, format!("({expected})"), "{ms}ms");
        assert!(!label.contains("ms"), "不得出现毫秒：{label}");
    }
}

#[test]
fn searching_web_label_shows_the_query_and_extra_count() {
    assert_eq!(SEARCHING_WEB_LABEL, "Searching the web...");
    assert_eq!(
        searching_web_query_label("ratatui 0.29", 0),
        "Searching the web: \"ratatui 0.29\""
    );
    assert_eq!(
        searching_web_query_label("ratatui 0.29", 2),
        "Searching the web: \"ratatui 0.29\" (+2 more)"
    );
}

#[test]
fn resume_status_and_favorite_glyphs_are_single_width_non_pua() {
    let is_pua =
        |ch: char| matches!(ch as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
    for glyph in SESSION_RUNNING_FRAMES.into_iter().chain([
        SESSION_ATTENTION_APPROVAL,
        SESSION_ATTENTION_INPUT,
        SESSION_FAVORITE_STAR,
    ]) {
        assert_eq!(glyph.width(), 1, "glyph {glyph:?} must be single-width");
        assert!(
            glyph.chars().all(|c| !is_pua(c)),
            "glyph {glyph:?} must not use Private Use Area"
        );
    }
}

mod activity_tests;

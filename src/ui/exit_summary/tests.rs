use std::time::Duration;

use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::state::{ExitSummaryData, RunActivitySummary, RunModelUsage, RunUsageSnapshot};

const ALL_WIDTHS: [u16; 12] = [20, 25, 26, 36, 43, 44, 60, 71, 72, 74, 80, 120];

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for code in chars.by_ref() {
                if ('@'..='~').contains(&code) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn visible_width(line: &str) -> usize {
    strip_ansi(line).width()
}

fn has_logo_glyphs(s: &str) -> bool {
    let plain = strip_ansi(s);
    plain.contains('▀') || plain.contains('▄') || plain.contains('█')
}

fn has_box_borders(s: &str) -> bool {
    let plain = strip_ansi(s);
    plain.contains('╭')
        || plain.contains('╮')
        || plain.contains('╰')
        || plain.contains('╯')
        || plain.contains('├')
        || plain.contains('┤')
        || plain.contains('│')
        || plain.contains('─')
}

fn rich_tui_data() -> ExitSummaryData {
    ExitSummaryData {
        standalone: false,
        version: "0.1.0",
        duration: Duration::from_secs(42 * 60 + 18),
        activity: RunActivitySummary {
            prompts_created: 2,
            prompt_pages_created: 1,
            prompt_folders_created: 1,
            docs_created: 3,
            doc_folders_created: 2,
            todos_created: 4,
            todos_completed: 2,
            tabs_created: 1,
            panes_split: 2,
        },
        usage: RunUsageSnapshot {
            sessions: 1,
            turns: 6,
            tool_calls: 14,
            requests: 9,
            input_tokens: 82_000,
            output_tokens: 14_000,
            cache_read_tokens: 24_000,
            cache_write_tokens: 0,
            total_cost_usd: Some(0.184),
            top_models: vec![
                RunModelUsage {
                    model: "claude-sonnet-4".to_string(),
                    requests: 6,
                    total_cost_usd: Some(0.140),
                },
                RunModelUsage {
                    model: "gpt-5.2".to_string(),
                    requests: 3,
                    total_cost_usd: Some(0.044),
                },
                RunModelUsage {
                    model: "ignored-third-model".to_string(),
                    requests: 1,
                    total_cost_usd: Some(0.001),
                },
            ],
        },
        resume_session_id: Some("sess-should-not-appear".to_string()),
        released_items: vec![
            "2 PTY".to_string(),
            "web".to_string(),
            "db flushed".to_string(),
        ],
        daemon_status: None,
    }
}

fn empty_tui_data() -> ExitSummaryData {
    ExitSummaryData {
        standalone: false,
        version: "0.1.0",
        duration: Duration::from_millis(450),
        activity: RunActivitySummary::default(),
        usage: RunUsageSnapshot::default(),
        resume_session_id: None,
        released_items: Vec::new(),
        daemon_status: None,
    }
}

fn standalone_rich_data() -> ExitSummaryData {
    ExitSummaryData {
        standalone: true,
        version: "0.1.0",
        duration: Duration::from_secs(3_600 + 5 * 60),
        activity: RunActivitySummary {
            prompts_created: 9,
            ..RunActivitySummary::default()
        },
        usage: RunUsageSnapshot {
            sessions: 1,
            turns: 3,
            tool_calls: 5,
            requests: 4,
            input_tokens: 12_400,
            output_tokens: 842,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_cost_usd: Some(0.0012),
            top_models: vec![RunModelUsage {
                model: "gpt-5".to_string(),
                requests: 4,
                total_cost_usd: Some(0.0012),
            }],
        },
        resume_session_id: Some("sess-abc-123".to_string()),
        released_items: vec!["db flushed".to_string()],
        daemon_status: None,
    }
}

fn standalone_empty_data() -> ExitSummaryData {
    ExitSummaryData {
        standalone: true,
        version: "0.1.0",
        duration: Duration::from_secs(18),
        activity: RunActivitySummary::default(),
        usage: RunUsageSnapshot::default(),
        resume_session_id: None,
        released_items: Vec::new(),
        daemon_status: None,
    }
}

fn assert_layout_invariants(data: &ExitSummaryData, cols: u16, color: bool) -> String {
    let rendered = format_exit_summary(data, cols, color);
    if !color {
        assert!(
            !rendered.contains('\x1b'),
            "color=false must emit zero ANSI escapes at cols={cols}"
        );
    }

    let lines: Vec<&str> = rendered.lines().collect();
    assert!(
        !lines.is_empty(),
        "summary must not be empty at cols={cols}"
    );

    for (idx, line) in lines.iter().enumerate() {
        let w = visible_width(line);
        assert!(
            w <= usize::from(cols.max(1)),
            "line {idx} exceeded cols={cols} (got {w}): {:?}",
            strip_ansi(line)
        );
    }

    assert!(
        !has_box_borders(&rendered),
        "borderless editorial layout (cols={cols}) must never emit box borders or divider lines"
    );

    if cols >= LOGO_MIN_COLS {
        assert!(
            has_logo_glyphs(&rendered),
            "editorial layout (cols={cols}) must render half-block logo glyphs"
        );
    } else {
        assert!(
            !has_logo_glyphs(&rendered),
            "ultra-narrow layout (cols={cols}) must hide pixel logo"
        );
    }

    rendered
}

#[test]
fn responsive_matrix_holds_for_all_12_widths_colors_and_modes() {
    let scenarios = [
        ("tui_rich", rich_tui_data()),
        ("tui_empty", empty_tui_data()),
        ("standalone_rich", standalone_rich_data()),
        ("standalone_empty", standalone_empty_data()),
    ];

    for (name, data) in scenarios {
        for cols in ALL_WIDTHS {
            for color in [true, false] {
                let rendered = assert_layout_invariants(&data, cols, color);
                let plain = strip_ansi(&rendered);
                if data.standalone {
                    assert!(
                        !plain.contains("Activity"),
                        "{name} at cols={cols} color={color} must omit Activity"
                    );
                } else if cols >= 26 {
                    assert!(
                        plain.contains("Activity"),
                        "{name} at cols={cols} color={color} must include Activity"
                    );
                }
            }
        }
    }
}

#[test]
fn logo_rows_have_exact_dimensions_and_never_leak_background_fill() {
    let plain_rows = render_logo_rows(false);
    assert_eq!(plain_rows.len(), usize::from(LOGO_ROWS));
    for row in &plain_rows {
        assert!(!row.contains('\x1b'));
        assert_eq!(row.width(), usize::from(LOGO_WIDTH));
    }

    let color_rows = render_logo_rows(true);
    assert_eq!(color_rows.len(), usize::from(LOGO_ROWS));
    for row in &color_rows {
        assert_eq!(visible_width(row), usize::from(LOGO_WIDTH));
        // 透明空格不得带有任何背景色或转义；含背景的 `;48;` 只允许紧邻单个 `▀` 后立刻 `\x1b[0m`。
        let mut rest = row.as_str();
        while let Some(pos) = rest.find(";48;") {
            let after_bg = &rest[pos + 4..];
            let m_idx = after_bg
                .find('m')
                .expect("SGR sequence with ;48; must terminate with 'm'");
            let after_m = &after_bg[m_idx + 1..];
            assert!(
                after_m.starts_with("▀\x1b[0m"),
                "only two-color ▀ pixel may set bg and must immediately reset: {after_m:?}"
            );
            rest = &after_m["▀\x1b[0m".len()..];
        }
    }

    // 整张卡片除两个像素半块外绝不出现背景 SGR。
    let card = format_exit_summary(&rich_tui_data(), 80, true);
    for (idx, line) in card.lines().enumerate() {
        let mut rest = line;
        while let Some(pos) = rest.find(";48;") {
            let after_bg = &rest[pos + 4..];
            let m_idx = after_bg.find('m').expect("SGR terminates");
            let after_m = &after_bg[m_idx + 1..];
            assert!(
                after_m.starts_with("▀\x1b[0m"),
                "card line {idx} leaked background outside ▀ pixel: {line:?}"
            );
            rest = &after_m["▀\x1b[0m".len()..];
        }
    }
}

#[test]
fn standalone_and_tui_content_rules_match_spec() {
    let tui_out = strip_ansi(&format_exit_summary(&rich_tui_data(), 80, true));
    assert!(tui_out.contains("lx-tui v0.1.0"));
    assert!(tui_out.contains("42m 18s"));
    assert!(tui_out.contains("+2 prompts"));
    assert!(tui_out.contains("+1 page"));
    assert!(tui_out.contains("+1 folder"));
    assert!(tui_out.contains("+3 docs"));
    assert!(tui_out.contains("+2 doc folders"));
    assert!(tui_out.contains("+4 todos"));
    assert!(tui_out.contains("2 done"));
    assert!(tui_out.contains("+1 tab"));
    assert!(tui_out.contains("+2 panes"));
    assert!(tui_out.contains("1 session · 6 turns · 14 tool calls"));
    assert!(tui_out.contains("96k tok"));
    assert!(tui_out.contains("(82k in · 14k out · 24k cache)"));
    assert!(tui_out.contains("$0.184"));
    // Tier 2 cols=71 下右值列宽 57，整行 Token+费用可以不折行。
    let tui_wide_val = strip_ansi(&format_exit_summary(&rich_tui_data(), 71, false));
    assert!(tui_wide_val.contains("96k tok (82k in · 14k out · 24k cache) · $0.184"));
    assert!(tui_out.contains("Models: claude-sonnet-4, gpt-5.2"));
    assert!(!tui_out.contains("ignored-third-model"));
    assert!(!tui_out.contains("Resume"));
    assert!(!tui_out.contains("sess-should-not-appear"));
    assert!(tui_out.contains("Released  2 PTY · web · db flushed"));

    let empty_tui = strip_ansi(&format_exit_summary(&empty_tui_data(), 80, false));
    assert!(empty_tui.contains("<1s"));
    assert!(empty_tui.contains("No workspace changes"));
    assert!(empty_tui.contains("No lx activity this session"));
    assert!(!empty_tui.contains("Released"));
    assert!(!empty_tui.contains("Resume"));

    let standalone_out = format_exit_summary(&standalone_rich_data(), 80, true);
    let standalone_plain = strip_ansi(&standalone_out);
    assert!(standalone_plain.contains("lx v0.1.0"));
    assert!(standalone_plain.contains("1h 05m"));
    assert!(!standalone_plain.contains("Activity"));
    assert!(standalone_plain.contains("Resume    lx chat --session sess-abc-123"));
    assert!(standalone_plain.contains("Released  db flushed"));
    assert!(standalone_plain.contains("13.2k tok (12.4k in · 842 out)"));
    assert!(standalone_plain.contains("$0.0012"));
    assert!(!standalone_plain.contains("cache"));
    let standalone_wide = strip_ansi(&format_exit_summary(&standalone_rich_data(), 71, false));
    assert!(standalone_wide.contains("13.2k tok (12.4k in · 842 out) · $0.0012"));
    // Resume 命令在 color=true 下使用青色强调转义。
    assert!(standalone_out.contains("\x1b[1;36mlx chat --session sess-abc-123\x1b[0m"));
}

#[test]
fn activity_continuation_lines_align_at_column_10_and_requests_fallback_works() {
    let data = ExitSummaryData {
        standalone: false,
        version: "0.1.0",
        duration: Duration::from_secs(18),
        activity: RunActivitySummary {
            prompts_created: 1,
            prompt_pages_created: 2,
            prompt_folders_created: 3,
            docs_created: 4,
            doc_folders_created: 5,
            todos_created: 6,
            todos_completed: 7,
            tabs_created: 8,
            panes_split: 9,
        },
        usage: RunUsageSnapshot {
            sessions: 0,
            turns: 0,
            tool_calls: 0,
            requests: 3,
            input_tokens: 1_250_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_cost_usd: Some(12.4),
            top_models: Vec::new(),
        },
        resume_session_id: None,
        released_items: Vec::new(),
        daemon_status: None,
    };

    let plain = strip_ansi(&format_exit_summary(&data, 74, false));
    assert!(plain.contains("3 requests"));
    assert!(plain.contains("1.25M tok (1.25M in · 0 out) · $12.40"));
    let lines: Vec<&str> = plain.lines().collect();
    // 找 Activity 及其续行（左侧 2 列缩进 + 10 列标签列 = 12 列）。
    let activity_idx = lines
        .iter()
        .position(|line| line.starts_with("  Activity  "))
        .expect("activity row present");
    let first_col = lines[activity_idx]
        .split("+1 prompt")
        .next()
        .map(UnicodeWidthStr::width)
        .expect("+1 prompt start");
    let next_line = lines[activity_idx + 1];
    assert_eq!(first_col, 12);
    assert!(
        next_line.starts_with("            +"),
        "continuation line must indent 12 spaces (2 margin + 10 label): {next_line:?}"
    );

    // 宽屏下标题贴在像素标末行右下角基线，窄屏（cols=36）下回落至像素标下一行。
    let wide_lines: Vec<&str> = plain.lines().collect();
    let logo_last_row = wide_lines[usize::from(LOGO_ROWS)];
    assert!(
        has_logo_glyphs(logo_last_row) && logo_last_row.contains("lx-tui v0.1.0 · 18s"),
        "wide editorial layout should place header on logo bottom baseline: {logo_last_row:?}"
    );
    let narrow_plain = strip_ansi(&format_exit_summary(&data, 36, false));
    let narrow_lines: Vec<&str> = narrow_plain.lines().collect();
    assert!(
        has_logo_glyphs(narrow_lines[usize::from(LOGO_ROWS)])
            && !narrow_lines[usize::from(LOGO_ROWS)].contains("lx-tui"),
        "narrow layout should keep logo row clean"
    );
    assert!(
        narrow_lines[usize::from(LOGO_ROWS) + 1].contains("lx-tui v0.1.0 · 18s"),
        "narrow layout should place header below logo"
    );
}

#[test]
fn cost_wraps_to_next_line_when_same_line_overflows() {
    let data = ExitSummaryData {
        standalone: true,
        version: "0.1.0",
        duration: Duration::from_secs(18),
        activity: RunActivitySummary::default(),
        usage: RunUsageSnapshot {
            sessions: 1,
            turns: 2,
            tool_calls: 0,
            requests: 2,
            input_tokens: 82_000,
            output_tokens: 14_000,
            cache_read_tokens: 24_000,
            cache_write_tokens: 0,
            total_cost_usd: Some(0.184),
            top_models: Vec::new(),
        },
        resume_session_id: None,
        released_items: Vec::new(),
        daemon_status: None,
    };

    // Editorial cols=58 -> content_w=56 -> value_w=46:
    // "96k tok (82k in · 14k out · 24k cache)" (len 38 <= 46),
    // 但加上 " · $0.184" 后 len=47 > 46 -> 费用必须落到下一行！
    let plain = strip_ansi(&format_exit_summary(&data, 58, false));
    assert!(plain.contains("96k tok (82k in · 14k out · 24k cache)"));
    assert!(!plain.contains("cache) · $0.184"));
    assert!(plain.contains("            $0.184"));
}

#[test]
fn header_renders_native_gradient_bold_and_tiny_cols_zero_does_not_panic() {
    let data = standalone_empty_data();
    let colored = format_exit_summary(&data, 80, true);
    assert!(colored.contains("\x1b[1;38;5;218ml\x1b[0m\x1b[1;38;5;117mx\x1b[0m"));

    let tui_colored = format_exit_summary(&empty_tui_data(), 80, true);
    assert!(tui_colored.contains("\x1b[1;38;5;218ml\x1b[0m"));
    assert!(tui_colored.contains("\x1b[1;38;5;117mi\x1b[0m"));

    for cols in [0u16, 1u16, 5u16] {
        let out = format_exit_summary(&rich_tui_data(), cols, false);
        for line in out.lines() {
            assert!(
                visible_width(line) <= usize::from(cols.max(1)),
                "cols={cols} exceeded max width: {line:?}"
            );
        }
    }
}

#[test]
fn ultra_long_and_wide_inputs_truncate_cleanly_without_breaking_box_width() {
    let long_model = "anthropic/claude-opus-4-6-extended-thinking-very-long-identifier-name";
    let long_session =
        "sess_0123456789abcdef_very_long_session_id_with_日本語_and_newlines\n\x1b[31m";
    let long_released = vec![
        "12 PTY".to_string(),
        "3 background processes".to_string(),
        "4 MCP servers".to_string(),
        "settings web".to_string(),
        "中文资源释放测试项".to_string(),
    ];

    let data = ExitSummaryData {
        standalone: true,
        version: "0.1.0-alpha.super-long-version",
        duration: Duration::from_secs(36_000 + 5 * 60),
        activity: RunActivitySummary::default(),
        usage: RunUsageSnapshot {
            sessions: 2,
            turns: 12,
            tool_calls: 45,
            requests: 18,
            input_tokens: 1_250_000,
            output_tokens: 250_000,
            cache_read_tokens: 500_000,
            cache_write_tokens: 0,
            total_cost_usd: Some(12.40),
            top_models: vec![
                RunModelUsage {
                    model: long_model.to_string(),
                    requests: 10,
                    total_cost_usd: Some(8.0),
                },
                RunModelUsage {
                    model: "openai/gpt-5.2-codex-extra-long".to_string(),
                    requests: 8,
                    total_cost_usd: Some(4.4),
                },
            ],
        },
        resume_session_id: Some(long_session.to_string()),
        released_items: long_released,
        daemon_status: Some(
            "running · pid 9999 · port 55555 · idle (auto-exits in 120s)".to_string(),
        ),
    };

    for cols in ALL_WIDTHS {
        for color in [true, false] {
            let rendered = assert_layout_invariants(&data, cols, color);
            let plain = strip_ansi(&rendered);
            assert!(
                !plain.contains('\u{fffd}'),
                "must never emit U+FFFD at cols={cols}"
            );
            if cols >= 26 {
                assert!(
                    plain.contains('…'),
                    "super-long inputs must truncate with ellipsis at cols={cols}"
                );
            }
        }
    }
}

#[test]
fn formatters_cover_boundary_values() {
    assert_eq!(format_duration(Duration::from_millis(0)), "<1s");
    assert_eq!(format_duration(Duration::from_millis(999)), "<1s");
    assert_eq!(format_duration(Duration::from_secs(18)), "18s");
    assert_eq!(format_duration(Duration::from_secs(65)), "1m 05s");
    assert_eq!(
        format_duration(Duration::from_secs(42 * 60 + 18)),
        "42m 18s"
    );
    assert_eq!(
        format_duration(Duration::from_secs(3_600 + 5 * 60)),
        "1h 05m"
    );

    assert_eq!(format_tokens(0), "0");
    assert_eq!(format_tokens(842), "842");
    assert_eq!(format_tokens(12_400), "12.4k");
    assert_eq!(format_tokens(82_000), "82k");
    assert_eq!(format_tokens(1_250_000), "1.25M");
    assert_eq!(format_tokens(1_000_000), "1M");

    assert_eq!(format_cost(0.0), "$0.00");
    assert_eq!(format_cost(f64::NAN), "$0.00");
    assert_eq!(format_cost(0.0012), "$0.0012");
    assert_eq!(format_cost(0.184), "$0.184");
    assert_eq!(format_cost(12.4), "$12.40");
}

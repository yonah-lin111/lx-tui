//! 应用完全退出后的终端统计卡片渲染器（纯函数，不修改状态，不执行 IO）。
//!
//! 复用 `brand::ICON_LX` 与 `style::{logo_pixel, lx_entry_label_style}`，
//! 先基于结构化 `StyledSpan` 完成纯显示宽度测量、折行、截断与补齐，最后序列化 ANSI SGR。

use std::fmt::Write as _;
use std::time::Duration;

use ratatui::style::{Color, Modifier};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{ExitSummaryData, LxEntry, RunActivitySummary, RunUsageSnapshot};
use crate::ui::main_content::lx::brand::{ICON_LX, LOGO_ROWS, LOGO_WIDTH};
use crate::ui::style::{logo_pixel, lx_entry_label_style};
use crate::ui::text;

const MAX_CARD_WIDTH: u16 = 74;
const TIER1_MIN_COLS: u16 = 72;
const TIER2_MIN_COLS: u16 = 44;
const TIER3_MIN_COLS: u16 = 26;
/// Tier 1 右栏总固定开销：左框(1) + 左栏(22) + 中线(1) + 右框(1) = 25。
const TIER1_NON_RIGHT_COLS: u16 = 25;
const TABULAR_MIN_CONTENT_W: usize = 36;
const LABEL_COL_WIDTH: usize = 10;

const SEP: &str = " · ";
const LABEL_ACTIVITY: &str = "Activity";
const LABEL_USAGE: &str = "lx usage";
const LABEL_RESUME: &str = "Resume";
const LABEL_RELEASED: &str = "Released";
const EMPTY_ACTIVITY: &str = "No workspace changes";
const EMPTY_USAGE: &str = "No lx activity this session";
const RESUME_CMD_PREFIX: &str = "lx chat --session ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SpanStyle {
    #[default]
    Plain,
    Muted,
    AccentCyan,
    Styled {
        fg: Color,
        bold: bool,
    },
    Pixel {
        fg: Color,
        bg: Option<Color>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StyledSpan {
    text: String,
    style: SpanStyle,
}

impl StyledSpan {
    fn new(text: impl Into<String>, style: SpanStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

type SpanLine = Vec<StyledSpan>;

/// 渲染终端退出统计卡片（支持 4 档列宽响应式降级与 ANSI / 无色双模式）。
pub fn format_exit_summary(data: &ExitSummaryData, cols: u16, color: bool) -> String {
    let lines = if cols >= TIER1_MIN_COLS {
        render_tier1(data, cols)
    } else if cols >= TIER2_MIN_COLS {
        render_tier2(data, cols)
    } else if cols >= TIER3_MIN_COLS {
        render_tier3(data, cols)
    } else {
        render_tier4(data, cols)
    };
    lines
        .iter()
        .map(|line| serialize_line(line, color))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 渲染 20×7 半块像素 `LX` 字标（逐行可见宽恒等于 `LOGO_WIDTH`）。
pub fn render_logo_rows(color: bool) -> Vec<String> {
    (0..usize::from(LOGO_ROWS))
        .map(|row| serialize_line(&logo_row_spans(row), color))
        .collect()
}

fn logo_row_spans(row: usize) -> SpanLine {
    let top_row = ICON_LX.get(row * 2).copied().unwrap_or("");
    let bot_row = ICON_LX.get(row * 2 + 1).copied().unwrap_or("");
    let mut line = SpanLine::with_capacity(usize::from(LOGO_WIDTH));
    for col in 0..usize::from(LOGO_WIDTH) {
        let top_ch = top_row.chars().nth(col).unwrap_or('.');
        let bot_ch = bot_row.chars().nth(col).unwrap_or('.');
        match (logo_pixel(top_ch), logo_pixel(bot_ch)) {
            (Some(t), Some(b)) if t == b => {
                line.push(StyledSpan::new("█", SpanStyle::Pixel { fg: t, bg: None }));
            }
            (Some(t), Some(b)) => {
                line.push(StyledSpan::new(
                    "▀",
                    SpanStyle::Pixel { fg: t, bg: Some(b) },
                ));
            }
            (Some(t), None) => {
                line.push(StyledSpan::new("▀", SpanStyle::Pixel { fg: t, bg: None }));
            }
            (None, Some(b)) => {
                line.push(StyledSpan::new("▄", SpanStyle::Pixel { fg: b, bg: None }));
            }
            (None, None) => push_span(&mut line, " ", SpanStyle::Plain),
        }
    }
    line
}

fn render_tier1(data: &ExitSummaryData, cols: u16) -> Vec<SpanLine> {
    let card_w = cols.min(MAX_CARD_WIDTH);
    let content_w = usize::from(card_w.saturating_sub(TIER1_NON_RIGHT_COLS)).saturating_sub(2);
    let right_lines = assemble_metrics(data, content_w, true, true, false);
    let logo_rows = usize::from(LOGO_ROWS);
    let body_rows = right_lines.len().max(logo_rows);
    let logo_top_pad = (body_rows - logo_rows) / 2;
    let left_blank = " ".repeat(usize::from(LOGO_WIDTH) + 2);
    let right_blank = " ".repeat(content_w);

    let mut out = Vec::with_capacity(body_rows + 2);
    out.push(box_border_line('╭', '─', '╮', usize::from(card_w)));
    for row in 0..body_rows {
        let mut line = SpanLine::new();
        push_span(&mut line, "│", SpanStyle::Muted);
        if row >= logo_top_pad && row < logo_top_pad + logo_rows {
            push_span(&mut line, " ", SpanStyle::Plain);
            for span in logo_row_spans(row - logo_top_pad) {
                push_raw_span(&mut line, span);
            }
            push_span(&mut line, " ", SpanStyle::Plain);
        } else {
            push_span(&mut line, left_blank.clone(), SpanStyle::Plain);
        }
        push_span(&mut line, "│ ", SpanStyle::Muted);
        if let Some(content) = right_lines.get(row) {
            let mut fitted = truncate_line(content, content_w);
            pad_line_right(&mut fitted, content_w);
            for span in fitted {
                push_raw_span(&mut line, span);
            }
        } else {
            push_span(&mut line, right_blank.clone(), SpanStyle::Plain);
        }
        push_span(&mut line, " ", SpanStyle::Plain);
        push_span(&mut line, "│", SpanStyle::Muted);
        out.push(line);
    }
    out.push(box_border_line('╰', '─', '╯', usize::from(card_w)));
    out
}

fn render_tier2(data: &ExitSummaryData, cols: u16) -> Vec<SpanLine> {
    let card_w = usize::from(cols);
    let inner_w = card_w.saturating_sub(2);
    let content_w = card_w.saturating_sub(4);
    let logo_w = usize::from(LOGO_WIDTH);
    let left_pad = " ".repeat(inner_w.saturating_sub(logo_w) / 2);
    let right_pad = " ".repeat(inner_w.saturating_sub(logo_w + left_pad.len()));
    let metrics = assemble_metrics(
        data,
        content_w,
        true,
        content_w >= TABULAR_MIN_CONTENT_W,
        true,
    );

    let mut out = Vec::with_capacity(usize::from(LOGO_ROWS) + metrics.len() + 3);
    out.push(box_border_line('╭', '─', '╮', card_w));
    for row in 0..usize::from(LOGO_ROWS) {
        let mut line = SpanLine::new();
        push_span(&mut line, "│", SpanStyle::Muted);
        push_span(&mut line, left_pad.clone(), SpanStyle::Plain);
        for span in logo_row_spans(row) {
            push_raw_span(&mut line, span);
        }
        push_span(&mut line, right_pad.clone(), SpanStyle::Plain);
        push_span(&mut line, "│", SpanStyle::Muted);
        out.push(line);
    }
    out.push(box_border_line('├', '─', '┤', card_w));
    append_boxed_metrics(&mut out, metrics, content_w);
    out.push(box_border_line('╰', '─', '╯', card_w));
    out
}

fn render_tier3(data: &ExitSummaryData, cols: u16) -> Vec<SpanLine> {
    let card_w = usize::from(cols);
    let content_w = card_w.saturating_sub(4);
    let metrics = assemble_metrics(
        data,
        content_w,
        true,
        content_w >= TABULAR_MIN_CONTENT_W,
        true,
    );
    let mut out = Vec::with_capacity(metrics.len() + 2);
    out.push(box_border_line('╭', '─', '╮', card_w));
    append_boxed_metrics(&mut out, metrics, content_w);
    out.push(box_border_line('╰', '─', '╯', card_w));
    out
}

fn render_tier4(data: &ExitSummaryData, cols: u16) -> Vec<SpanLine> {
    let max_w = usize::from(cols.max(1));
    assemble_metrics(data, max_w, false, false, false)
        .into_iter()
        .map(|line| truncate_line(&line, max_w))
        .collect()
}

fn append_boxed_metrics(out: &mut Vec<SpanLine>, metrics: Vec<SpanLine>, content_w: usize) {
    for content in metrics {
        let mut line = SpanLine::new();
        push_span(&mut line, "│", SpanStyle::Muted);
        push_span(&mut line, " ", SpanStyle::Plain);
        let mut fitted = truncate_line(&content, content_w);
        pad_line_right(&mut fitted, content_w);
        for span in fitted {
            push_raw_span(&mut line, span);
        }
        push_span(&mut line, " ", SpanStyle::Plain);
        push_span(&mut line, "│", SpanStyle::Muted);
        out.push(line);
    }
}

fn box_border_line(left: char, fill: char, right: char, width: usize) -> SpanLine {
    let mut s = String::with_capacity(width * 3);
    s.push(left);
    for _ in 0..width.saturating_sub(2) {
        s.push(fill);
    }
    if width >= 2 {
        s.push(right);
    }
    vec![StyledSpan::new(s, SpanStyle::Muted)]
}

fn assemble_metrics(
    data: &ExitSummaryData,
    content_w: usize,
    include_rules: bool,
    tabular: bool,
    indent_narrow: bool,
) -> Vec<SpanLine> {
    let mut lines = vec![build_header_line(data, content_w, !include_rules)];
    if include_rules {
        lines.push(vec![StyledSpan::new(
            "─".repeat(content_w),
            SpanStyle::Muted,
        )]);
    }
    if !data.standalone {
        lines.extend(build_activity_lines(
            &data.activity,
            content_w,
            tabular,
            indent_narrow,
        ));
    }
    lines.extend(build_usage_lines(
        &data.usage,
        content_w,
        tabular,
        indent_narrow,
    ));

    let footer = build_footer_lines(data, content_w, tabular, indent_narrow);
    if !footer.is_empty() {
        if include_rules {
            lines.push(vec![StyledSpan::new(
                "─".repeat(content_w),
                SpanStyle::Muted,
            )]);
        }
        lines.extend(footer);
    }
    lines
}

fn build_header_line(data: &ExitSummaryData, content_w: usize, compact_gap: bool) -> SpanLine {
    let app_name = if data.standalone { "lx" } else { "lx-tui" };
    let dur = format_duration(data.duration);
    let dur_w = dur.width();
    let ver_clean = sanitize_inline(data.version);
    let ver_trim = ver_clean.trim();
    let ver_str = if ver_trim.is_empty() {
        String::new()
    } else if ver_trim.starts_with('v') {
        format!(" {ver_trim}")
    } else {
        format!(" v{ver_trim}")
    };

    let mut left_full = app_gradient_spans(app_name);
    if !ver_str.is_empty() {
        push_span(&mut left_full, ver_str, SpanStyle::Muted);
    }
    let left_full_w = line_width(&left_full);
    if left_full_w + 1 + dur_w <= content_w {
        let gap = if compact_gap {
            1
        } else {
            content_w - left_full_w - dur_w
        };
        push_span(&mut left_full, " ".repeat(gap), SpanStyle::Plain);
        push_span(&mut left_full, dur, SpanStyle::Muted);
        return left_full;
    }

    let mut left_short = app_gradient_spans(app_name);
    let left_short_w = line_width(&left_short);
    if compact_gap && left_short_w + SEP.width() + dur_w <= content_w {
        push_span(&mut left_short, SEP, SpanStyle::Muted);
        push_span(&mut left_short, dur, SpanStyle::Muted);
        return left_short;
    }
    if left_short_w + 1 + dur_w <= content_w {
        let gap = if compact_gap {
            1
        } else {
            content_w - left_short_w - dur_w
        };
        push_span(&mut left_short, " ".repeat(gap), SpanStyle::Plain);
        push_span(&mut left_short, dur, SpanStyle::Muted);
        return left_short;
    }
    push_span(&mut left_short, " ", SpanStyle::Plain);
    push_span(&mut left_short, dur, SpanStyle::Muted);
    truncate_line(&left_short, content_w)
}

fn app_gradient_spans(app_name: &str) -> SpanLine {
    let len = app_name.chars().count();
    app_name
        .chars()
        .enumerate()
        .map(|(pos, ch)| {
            let st = lx_entry_label_style(LxEntry::Native, pos, len, true);
            let fg = st.fg.unwrap_or(Color::Indexed(218));
            let bold = st.add_modifier.contains(Modifier::BOLD);
            StyledSpan::new(ch.to_string(), SpanStyle::Styled { fg, bold })
        })
        .collect()
}

fn build_activity_lines(
    activity: &RunActivitySummary,
    content_w: usize,
    tabular: bool,
    indent_narrow: bool,
) -> Vec<SpanLine> {
    let value_w = section_value_width(content_w, tabular, indent_narrow);
    let value_lines = if activity.is_empty() {
        wrap_prose_line(EMPTY_ACTIVITY, SpanStyle::Muted, value_w)
    } else {
        let mut items: Vec<(String, SpanStyle)> = [
            (activity.prompts_created, "prompt", "prompts"),
            (activity.prompt_pages_created, "page", "pages"),
            (activity.prompt_folders_created, "folder", "folders"),
            (activity.docs_created, "doc", "docs"),
            (activity.doc_folders_created, "doc folder", "doc folders"),
            (activity.todos_created, "todo", "todos"),
        ]
        .into_iter()
        .filter(|(n, _, _)| *n > 0)
        .map(|(n, s, p)| (format!("+{}", count_label(n, s, p)), SpanStyle::Plain))
        .collect();
        if activity.todos_completed > 0 {
            items.push((
                format!("{} done", activity.todos_completed),
                SpanStyle::Plain,
            ));
        }
        for (n, s, p) in [
            (activity.tabs_created, "tab", "tabs"),
            (activity.panes_split, "pane", "panes"),
        ] {
            if n > 0 {
                items.push((format!("+{}", count_label(n, s, p)), SpanStyle::Plain));
            }
        }
        wrap_joined_items(items, SEP, value_w)
    };
    format_labeled_section(LABEL_ACTIVITY, value_lines, tabular, indent_narrow)
}

fn build_usage_lines(
    usage: &RunUsageSnapshot,
    content_w: usize,
    tabular: bool,
    indent_narrow: bool,
) -> Vec<SpanLine> {
    let value_w = section_value_width(content_w, tabular, indent_narrow);
    if usage.is_empty() {
        let lines = wrap_prose_line(EMPTY_USAGE, SpanStyle::Muted, value_w);
        return format_labeled_section(LABEL_USAGE, lines, tabular, indent_narrow);
    }

    let mut value_lines = Vec::new();
    let mut counts = Vec::new();
    if usage.sessions > 0 {
        counts.push((
            count_label(usage.sessions, "session", "sessions"),
            SpanStyle::Plain,
        ));
    }
    if usage.turns > 0 {
        counts.push((count_label(usage.turns, "turn", "turns"), SpanStyle::Plain));
    } else if usage.requests > 0 {
        counts.push((
            count_label(usage.requests, "request", "requests"),
            SpanStyle::Plain,
        ));
    }
    if usage.tool_calls > 0 {
        counts.push((
            count_label(usage.tool_calls, "tool call", "tool calls"),
            SpanStyle::Plain,
        ));
    }
    if !counts.is_empty() {
        value_lines.extend(wrap_joined_items(counts, SEP, value_w));
    }

    push_token_and_cost_lines(usage, value_w, &mut value_lines);

    let models: Vec<String> = usage
        .top_models
        .iter()
        .map(|m| sanitize_inline(&m.model).trim().to_string())
        .filter(|m| !m.is_empty())
        .take(2)
        .collect();
    if !models.is_empty() {
        let model_line = format!("Models: {}", models.join(", "));
        value_lines.push(truncate_line(
            &[StyledSpan::new(model_line, SpanStyle::Muted)],
            value_w,
        ));
    }
    if value_lines.is_empty() {
        value_lines = wrap_prose_line(EMPTY_USAGE, SpanStyle::Muted, value_w);
    }
    format_labeled_section(LABEL_USAGE, value_lines, tabular, indent_narrow)
}

fn push_token_and_cost_lines(usage: &RunUsageSnapshot, value_w: usize, out: &mut Vec<SpanLine>) {
    let has_tokens =
        usage.total_tokens() > 0 || usage.cache_read_tokens > 0 || usage.cache_write_tokens > 0;
    let cost_str = usage.total_cost_usd.map(format_cost);
    if !has_tokens {
        if let Some(cost) = cost_str {
            out.push(truncate_line(
                &[StyledSpan::new(cost, SpanStyle::Plain)],
                value_w,
            ));
        }
        return;
    }

    let total_str = format!("{} tok", format_tokens(usage.total_tokens()));
    let mut breakdown = vec![
        format!("({} in", format_tokens(usage.input_tokens)),
        format!("{} out", format_tokens(usage.output_tokens)),
    ];
    if usage.cache_read_tokens > 0 {
        breakdown.push(format!("{} cache", format_tokens(usage.cache_read_tokens)));
    }
    if let Some(last) = breakdown.last_mut() {
        last.push(')');
    }
    let full_tok = format!("{total_str} {}", breakdown.join(SEP));
    let full_tok_w = full_tok.width();

    if let Some(ref cost) = cost_str {
        let with_cost = format!("{full_tok}{SEP}{cost}");
        if with_cost.width() <= value_w {
            out.push(vec![StyledSpan::new(with_cost, SpanStyle::Plain)]);
            return;
        }
    }
    if full_tok_w <= value_w {
        out.push(vec![StyledSpan::new(full_tok, SpanStyle::Plain)]);
    } else {
        out.push(truncate_line(
            &[StyledSpan::new(total_str, SpanStyle::Plain)],
            value_w,
        ));
        let wrapped = breakdown
            .into_iter()
            .map(|p| (p, SpanStyle::Plain))
            .collect();
        out.extend(wrap_joined_items(wrapped, SEP, value_w));
    }
    if let Some(cost) = cost_str {
        if let Some(last) = out.last_mut()
            && full_tok_w > value_w
            && line_width(last) + SEP.width() + cost.width() <= value_w
        {
            push_span(last, format!("{SEP}{cost}"), SpanStyle::Plain);
        } else {
            out.push(truncate_line(
                &[StyledSpan::new(cost, SpanStyle::Plain)],
                value_w,
            ));
        }
    }
}

fn build_footer_lines(
    data: &ExitSummaryData,
    content_w: usize,
    tabular: bool,
    indent_narrow: bool,
) -> Vec<SpanLine> {
    let value_w = section_value_width(content_w, tabular, indent_narrow);
    let mut lines = Vec::new();
    if data.standalone
        && let Some(raw_id) = data.resume_session_id.as_deref()
    {
        let clean_id = sanitize_inline(raw_id).trim().to_string();
        if !clean_id.is_empty() {
            let cmd = format!("{RESUME_CMD_PREFIX}{clean_id}");
            let value = truncate_line(&[StyledSpan::new(cmd, SpanStyle::AccentCyan)], value_w);
            lines.extend(format_labeled_section(
                LABEL_RESUME,
                vec![value],
                tabular,
                indent_narrow,
            ));
        }
    }
    let released: Vec<String> = data
        .released_items
        .iter()
        .map(|item| sanitize_inline(item).trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    if !released.is_empty() {
        let value = truncate_line(
            &[StyledSpan::new(released.join(SEP), SpanStyle::Muted)],
            value_w,
        );
        lines.extend(format_labeled_section(
            LABEL_RELEASED,
            vec![value],
            tabular,
            indent_narrow,
        ));
    }
    lines
}

fn section_value_width(content_w: usize, tabular: bool, indent_narrow: bool) -> usize {
    if tabular {
        content_w.saturating_sub(LABEL_COL_WIDTH).max(1)
    } else if indent_narrow {
        content_w.saturating_sub(2).max(1)
    } else {
        content_w.max(1)
    }
}

fn format_labeled_section(
    label: &str,
    value_lines: Vec<SpanLine>,
    tabular: bool,
    indent_narrow: bool,
) -> Vec<SpanLine> {
    if value_lines.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(value_lines.len() + usize::from(!tabular));
    if tabular {
        let prefix = format!("{label:<width$}", width = LABEL_COL_WIDTH);
        let cont = " ".repeat(LABEL_COL_WIDTH);
        for (idx, val) in value_lines.into_iter().enumerate() {
            let mut line = SpanLine::new();
            if idx == 0 {
                push_span(&mut line, prefix.clone(), SpanStyle::Muted);
            } else {
                push_span(&mut line, cont.clone(), SpanStyle::Plain);
            }
            for span in val {
                push_raw_span(&mut line, span);
            }
            out.push(line);
        }
    } else {
        out.push(vec![StyledSpan::new(label, SpanStyle::Muted)]);
        for val in value_lines {
            let mut line = SpanLine::new();
            if indent_narrow {
                push_span(&mut line, "  ", SpanStyle::Plain);
            }
            for span in val {
                push_raw_span(&mut line, span);
            }
            out.push(line);
        }
    }
    out
}

fn wrap_joined_items(items: Vec<(String, SpanStyle)>, sep: &str, max_w: usize) -> Vec<SpanLine> {
    let max_w = max_w.max(1);
    let sep_w = sep.width();
    let mut lines = Vec::new();
    let mut current = SpanLine::new();
    let mut current_w = 0usize;
    for (item, style) in items {
        let item_w = item.width();
        if current.is_empty() {
            if item_w <= max_w {
                push_span(&mut current, item, style);
                current_w = item_w;
            } else {
                lines.push(truncate_line(&[StyledSpan::new(item, style)], max_w));
            }
        } else if current_w + sep_w + item_w <= max_w {
            push_span(&mut current, sep, SpanStyle::Plain);
            push_span(&mut current, item, style);
            current_w += sep_w + item_w;
        } else {
            lines.push(std::mem::take(&mut current));
            if item_w <= max_w {
                push_span(&mut current, item, style);
                current_w = item_w;
            } else {
                lines.push(truncate_line(&[StyledSpan::new(item, style)], max_w));
                current_w = 0;
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn wrap_prose_line(raw: &str, style: SpanStyle, max_w: usize) -> Vec<SpanLine> {
    text::wrap(raw, max_w.max(1))
        .into_iter()
        .map(|chunk| vec![StyledSpan::new(chunk, style)])
        .collect()
}

fn count_label(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs == 0 {
        "<1s".to_string()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3_600, (secs % 3_600) / 60)
    }
}

fn format_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    if tokens < 1_000_000 {
        let text = format!("{:.1}", tokens as f64 / 1_000.0);
        if text.starts_with("1000") {
            return "1M".to_string();
        }
        return format!("{}k", text.strip_suffix(".0").unwrap_or(&text));
    }
    let text = format!("{:.2}", tokens as f64 / 1_000_000.0);
    format!("{}M", text.trim_end_matches('0').trim_end_matches('.'))
}

fn format_cost(cost: f64) -> String {
    let cost = if cost.is_finite() && cost > 0.0 {
        cost
    } else {
        0.0
    };
    if cost == 0.0 || cost >= 1.0 {
        format!("${cost:.2}")
    } else if cost >= 0.01 {
        format!("${cost:.3}")
    } else {
        format!("${cost:.4}")
    }
}

fn sanitize_inline(raw: &str) -> String {
    raw.chars()
        .filter_map(|ch| match ch {
            '\r' | '\n' | '\t' => Some(' '),
            c if c.is_control() || c == '\u{fffd}' => None,
            c => Some(c),
        })
        .collect()
}

fn push_span(line: &mut SpanLine, text: impl Into<String>, style: SpanStyle) {
    push_raw_span(line, StyledSpan::new(text, style));
}

fn push_raw_span(line: &mut SpanLine, span: StyledSpan) {
    if span.text.is_empty() {
        return;
    }
    if let Some(last) = line.last_mut()
        && last.style == span.style
        && matches!(span.style, SpanStyle::Plain | SpanStyle::Muted)
    {
        last.text.push_str(&span.text);
        return;
    }
    line.push(span);
}

fn line_width(line: &[StyledSpan]) -> usize {
    line.iter().map(|span| span.text.width()).sum()
}

fn truncate_line(line: &[StyledSpan], max_w: usize) -> SpanLine {
    if line_width(line) <= max_w {
        return line.to_vec();
    }
    if max_w == 0 {
        return Vec::new();
    }
    if max_w == 1 {
        let style = line
            .iter()
            .find(|s| !s.text.is_empty())
            .map_or(SpanStyle::Plain, |s| s.style);
        return vec![StyledSpan::new("…", style)];
    }
    let budget = max_w - 1;
    let mut used = 0usize;
    let mut out = SpanLine::new();
    let mut ellipsis_style = SpanStyle::Plain;
    for span in line {
        if span.text.is_empty() {
            continue;
        }
        ellipsis_style = span.style;
        let span_w = span.text.width();
        if used + span_w <= budget {
            push_raw_span(&mut out, span.clone());
            used += span_w;
            continue;
        }
        let mut prefix = String::new();
        for ch in span.text.chars() {
            let cw = ch.width().unwrap_or(0);
            if used + cw > budget {
                break;
            }
            prefix.push(ch);
            used += cw;
        }
        if !prefix.is_empty() {
            push_span(&mut out, prefix, span.style);
        }
        break;
    }
    push_span(&mut out, "…", ellipsis_style);
    out
}

fn pad_line_right(line: &mut SpanLine, target_w: usize) {
    let w = line_width(line);
    if w < target_w {
        push_span(line, " ".repeat(target_w - w), SpanStyle::Plain);
    }
}

fn serialize_line(line: &[StyledSpan], color: bool) -> String {
    let mut out = String::new();
    for span in line {
        if span.text.is_empty() {
            continue;
        }
        if !color {
            out.push_str(&span.text);
            continue;
        }
        match span.style {
            SpanStyle::Plain => out.push_str(&span.text),
            SpanStyle::Muted => {
                let _ = write!(out, "\x1b[2m{}\x1b[0m", span.text);
            }
            SpanStyle::AccentCyan => {
                let _ = write!(out, "\x1b[1;36m{}\x1b[0m", span.text);
            }
            SpanStyle::Styled { fg, bold } => {
                out.push_str("\x1b[");
                if bold {
                    out.push_str("1;");
                }
                write_sgr_color(&mut out, fg, false);
                let _ = write!(out, "m{}\x1b[0m", span.text);
            }
            SpanStyle::Pixel { fg, bg } => {
                out.push_str("\x1b[");
                write_sgr_color(&mut out, fg, false);
                if let Some(bg_color) = bg {
                    out.push(';');
                    write_sgr_color(&mut out, bg_color, true);
                }
                let _ = write!(out, "m{}\x1b[0m", span.text);
            }
        }
    }
    out
}

fn write_sgr_color(out: &mut String, color: Color, bg: bool) {
    let base: u8 = if bg { 40 } else { 30 };
    let code = match color {
        Color::Reset => base + 9,
        Color::Black => base,
        Color::Red => base + 1,
        Color::Green => base + 2,
        Color::Yellow => base + 3,
        Color::Blue => base + 4,
        Color::Magenta => base + 5,
        Color::Cyan => base + 6,
        Color::Gray => base + 7,
        Color::DarkGray => base + 60,
        Color::LightRed => base + 61,
        Color::LightGreen => base + 62,
        Color::LightYellow => base + 63,
        Color::LightBlue => base + 64,
        Color::LightMagenta => base + 65,
        Color::LightCyan => base + 66,
        Color::White => base + 67,
        Color::Indexed(idx) => {
            let _ = write!(out, "{};5;{idx}", base + 8);
            return;
        }
        Color::Rgb(r, g, b) => {
            let _ = write!(out, "{};2;{r};{g};{b}", base + 8);
            return;
        }
    };
    let _ = write!(out, "{code}");
}

#[cfg(test)]
mod tests;

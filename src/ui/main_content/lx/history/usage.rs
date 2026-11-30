//! 消息尾部 `/usage` 系统事件卡（`◆ Usage`）。
//!
//! 严格使用**一个 `├─` 与一个 `└─`**：
//! - `├─` 仅展示常用核心指标（无表格），采用 Markdown 语法高亮；
//! - `└─` 使用多个独立 Markdown 表格（`Agents` / `By Model` / `By Scope` / `Top Tools`）
//!   展示细分明细，字段保留 GitHub Dark Markdown 高亮并支持点击展开/折叠。

use crate::app::state::lx::MessageUsageCardView;
use crate::db::chat::{
    ExternalProviderRow, SessionUsageSnapshot, UsageBreakdownRow, cache_hit_percent,
};
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::{self, Node, Preview, Section};
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// `└─` 折叠态展示首张表格的表头与首条数据行（5 行），点击展开全部多张表格。
const USAGE_PREVIEW_ROWS: usize = 5;
/// 5 列表格（`| c1 | c2 | c3 | c4 | c5 |`）最小完整不破框列宽（16 装饰 + 5 列各 1 字 = 21）。
const MIN_MULTI_COL_TABLE_WIDTH: u16 = 21;

/// 构建已持久化的 `◆ Usage` 系统事件卡。
pub(super) fn build(card: &MessageUsageCardView, width: u16, expanded: bool) -> SystemCard {
    let snap = &card.snapshot;
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let time_label = crate::platform::local_time_label(card.created_at_ms);
    let total_cost = fmt_cost(&snap.total);
    let cost_style = if snap.total.priced_requests > 0 {
        style::text()
    } else {
        style::muted()
    };
    let header = vec![
        Segment::new(format!("{mark}{}", text::LX_USAGE_TITLE), style::accent()),
        Segment::new(format!(" · {time_label} · "), style::muted()),
        Segment::new(total_cost, cost_style),
    ];

    let inner_width = body_width(width);
    let summary_md = build_summary_markdown(snap);
    let summary_lines = super::tool::muted_markdown_lines(&summary_md, inner_width);
    let fixed = if summary_lines.is_empty() {
        Vec::new()
    } else {
        vec![Node::block(summary_lines)]
    };

    let detail_md = build_tables_markdown(snap, inner_width);
    let content = super::tool::muted_markdown_lines(&detail_md, inner_width);
    SystemCard::new_with_preview(width, header, fixed, content, expanded, USAGE_PREVIEW_ROWS)
}

/// 补全 `◆ Usage` 折叠区表格水平边框行的可点击列区间（`text_cols` 过滤框线，
/// 需补充 `TableLineKind::Border` 行以便点击表格边框同样可展开/折叠）。
pub(super) fn fill_border_click_cols(
    card: &MessageUsageCardView,
    width: u16,
    expanded: bool,
    cols: &mut [Option<(u16, u16)>],
) {
    if !cols.iter().any(Option::is_none) {
        return;
    }
    let inner_width = body_width(width);
    let detail_md = build_tables_markdown(&card.snapshot, inner_width);
    let content = super::tool::muted_markdown_lines(&detail_md, inner_width);
    if content.len() <= USAGE_PREVIEW_ROWS {
        return;
    }
    let preview = (!expanded).then(|| Preview::head(USAGE_PREVIEW_ROWS));
    let layout = tree::layout(&[Section::new(vec![Node::block(content)], preview)], width);
    for (slot, row) in cols.iter_mut().zip(&layout.rows) {
        if slot.is_none() && row_is_table_border(row) {
            *slot = row_raw_cols(row);
        }
    }
}

fn row_is_table_border(row: &tree::Row) -> bool {
    if row.segments.iter().any(|seg| {
        seg.table.as_ref().is_some_and(|t| {
            matches!(
                t.table.lines.get(t.line_offset),
                Some(crate::ui::markdown_render::TableLineKind::Border { .. })
            )
        })
    }) {
        return true;
    }
    let mut has_border_char = false;
    for seg in &row.segments {
        for ch in seg.text.chars() {
            if ch.is_whitespace() {
                continue;
            }
            if matches!(
                ch,
                '┌' | '─' | '┬' | '┐' | '├' | '┼' | '┤' | '└' | '┴' | '┘'
            ) {
                has_border_char = true;
            } else {
                return false;
            }
        }
    }
    has_border_char
}

fn row_raw_cols(row: &tree::Row) -> Option<(u16, u16)> {
    use unicode_width::UnicodeWidthChar;
    let mut col = 0u32;
    let mut first: Option<u32> = None;
    let mut last = 0u32;
    for part in std::iter::once(row.prefix).chain(row.segments.iter().map(|s| s.text.as_str())) {
        for ch in part.chars() {
            let w = u32::try_from(ch.width().unwrap_or(0)).unwrap_or(u32::MAX);
            if !ch.is_whitespace() {
                first.get_or_insert(col);
                last = col.saturating_add(w);
            }
            col = col.saturating_add(w);
        }
    }
    first.map(|start| {
        (
            u16::try_from(start).unwrap_or(u16::MAX),
            u16::try_from(last).unwrap_or(u16::MAX),
        )
    })
}

/// 唯一 `├─` 节点：仅保留最常用汇总指标（Session / Context & Cache & Cost / Tokens），不使用表格。
fn build_summary_markdown(snap: &SessionUsageSnapshot) -> String {
    let tools_part = if snap.failed_tool_calls > 0 {
        format!(
            "`{}` {} ({} {})",
            snap.total_tool_calls,
            text::chat::LX_USAGE_TOOLS_UNIT,
            snap.failed_tool_calls,
            text::chat::LX_USAGE_FAILED_UNIT,
        )
    } else {
        format!(
            "`{}` {}",
            snap.total_tool_calls,
            text::chat::LX_USAGE_TOOLS_UNIT,
        )
    };
    let dur_part = if snap.total.duration_ms > 0 {
        format!(" · `{}`", text::format_duration(snap.total.duration_ms))
    } else {
        String::new()
    };
    let session_line = format!(
        "**{}** `{}` {} · {tools_part} · `{}` {}{dur_part}",
        text::chat::LX_USAGE_SESSION_LABEL,
        snap.turns,
        text::chat::LX_USAGE_TURNS_UNIT,
        snap.total.requests,
        text::chat::LX_USAGE_REQS_UNIT,
    );

    let cache_part = match cache_hit_percent(snap.total.input_tokens, snap.total.cache_read_tokens)
    {
        Some(pct) => format!(
            "**{}** `{pct:.1}%` {}",
            text::chat::LX_USAGE_CACHE_LABEL,
            text::chat::LX_USAGE_HIT_LABEL,
        ),
        None => format!(
            "**{}** `{}`",
            text::chat::LX_USAGE_CACHE_LABEL,
            text::chat::LX_USAGE_NA,
        ),
    };
    let cost_part = format!(
        "**{}** `{}`",
        text::chat::LX_USAGE_COST_LABEL,
        fmt_cost(&snap.total),
    );
    let context_line = match (
        snap.context_tokens.filter(|&used| used > 0),
        snap.context_limit.filter(|&limit| limit > 0),
    ) {
        (Some(used), Some(limit)) => {
            let pct = (used.saturating_mul(100).saturating_add(limit / 2) / limit).min(100);
            format!(
                "**{}** `{}` / `{}` (`{pct}%`) · {cache_part} · {cost_part}",
                text::chat::LX_USAGE_CONTEXT_LABEL,
                text::token_count_precise(used),
                text::token_count_precise(limit),
            )
        }
        (Some(used), None) => format!(
            "**{}** `{}` · {cache_part} · {cost_part}",
            text::chat::LX_USAGE_CONTEXT_LABEL,
            text::token_count_precise(used),
        ),
        (None, _) => format!("{cache_part} · {cost_part}"),
    };

    let tokens_line = format!(
        "**{}** `{}` {} · {} `{}` (`{}` {}, `{}` {}, `{}` {}) · {} `{}`",
        text::chat::LX_USAGE_TOKENS_LABEL,
        fmt_tok(snap.total.total_tokens()),
        text::chat::LX_USAGE_TOTAL_UNIT,
        text::chat::LX_USAGE_IN_UNIT,
        fmt_tok(snap.total.input_tokens),
        fmt_tok(snap.total.fresh_input_tokens),
        text::chat::LX_USAGE_FRESH_UNIT,
        fmt_tok(snap.total.cache_read_tokens),
        text::chat::LX_USAGE_CACHED_UNIT,
        fmt_tok(snap.total.cache_write_tokens),
        text::chat::LX_USAGE_WRITE_UNIT,
        text::chat::LX_USAGE_OUT_UNIT,
        fmt_tok(snap.total.output_tokens),
    );

    [session_line, context_line, tokens_line].join("\n")
}

/// 唯一 `└─` 节点：按维度拆分为多个 Markdown 表格（`Agents` / `By Model` / `By Scope` / `Top Tools`）；
/// 极窄窗格（`inner_width < 21`）自动切换为无边框紧凑列表，防止 5 列表格撕裂。
fn build_tables_markdown(snap: &SessionUsageSnapshot, inner_width: u16) -> String {
    if inner_width < MIN_MULTI_COL_TABLE_WIDTH {
        return build_compact_list_markdown(snap);
    }

    let mut tables = Vec::new();

    if snap.subagents.total_agents > 0 || snap.btw.threads > 0 || snap.external.total_runs > 0 {
        let mut lines = vec![
            format!("### {}", text::chat::LX_USAGE_SECTION_AGENTS),
            format!(
                "| {} | {} | {} | {} |",
                text::chat::LX_USAGE_COL_AGENT,
                text::chat::LX_USAGE_COL_COUNT,
                text::chat::LX_USAGE_COL_ACTIVITY,
                text::chat::LX_USAGE_COL_USAGE,
            ),
            "| --- | --- | --- | --- |".to_string(),
        ];
        if snap.subagents.total_agents > 0 {
            let count = subagent_count_text(snap);
            lines.push(format!(
                "| `{}` | {count} | `{}` {} | `{}` · `{}` |",
                text::chat::LX_USAGE_ROW_SUBAGENTS,
                snap.subagents.tool_calls,
                text::chat::LX_USAGE_TOOLS_UNIT,
                fmt_tok(snap.subagents.usage.total_tokens()),
                fmt_cost(&snap.subagents.usage),
            ));
        }
        if snap.btw.threads > 0 {
            lines.push(format!(
                "| `{}` | `{}` {} | `{}` {} | `{}` · `{}` |",
                text::chat::LX_USAGE_ROW_BTW,
                snap.btw.threads,
                text::chat::LX_USAGE_THREADS_UNIT,
                snap.btw.recipients,
                text::chat::LX_USAGE_QA_UNIT,
                fmt_tok(snap.btw.usage.total_tokens()),
                fmt_cost(&snap.btw.usage),
            ));
        }
        if snap.external.total_runs > 0 {
            let providers: Vec<String> = snap
                .external
                .by_provider
                .iter()
                .map(|p| format!("{} {}", escape_table_plain(&p.provider), p.total))
                .collect();
            let activity = if providers.is_empty() {
                "-".to_string()
            } else {
                providers.join(", ")
            };
            lines.push(format!(
                "| `{}` | `{}` {} | {activity} | `{}` |",
                text::chat::LX_USAGE_ROW_EXTERNAL,
                snap.external.total_runs,
                text::chat::LX_USAGE_RUNS_UNIT,
                text::format_duration(snap.external.duration_ms),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if !snap.by_model.is_empty() {
        let mut lines = vec![
            format!("### {}", text::chat::LX_USAGE_SECTION_BY_MODEL),
            format!(
                "| {} | {} | {} | {} | {} |",
                text::chat::LX_USAGE_COL_MODEL,
                text::chat::LX_USAGE_COL_REQS,
                text::chat::LX_USAGE_COL_TOKENS,
                text::chat::LX_USAGE_COL_CACHE,
                text::chat::LX_USAGE_COL_COST,
            ),
            "| --- | --- | --- | --- | --- |".to_string(),
        ];
        for row in &snap.by_model {
            let cache = cache_hit_percent(row.input_tokens, row.cache_read_tokens).map_or_else(
                || text::chat::LX_USAGE_NA.to_string(),
                |pct| format!("{pct:.1}%"),
            );
            lines.push(format!(
                "| {} | `{}` | `{}` | `{cache}` | `{}` |",
                table_code_cell(&row.label),
                row.requests,
                fmt_tok(row.total_tokens()),
                fmt_cost(row),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if !snap.by_scope.is_empty() || snap.external.total_runs > 0 {
        let mut lines = vec![
            format!("### {}", text::chat::LX_USAGE_SECTION_BY_SCOPE),
            format!(
                "| {} | {} | {} | {} |",
                text::chat::LX_USAGE_COL_SCOPE,
                text::chat::LX_USAGE_COL_REQS,
                text::chat::LX_USAGE_COL_TOKENS,
                text::chat::LX_USAGE_COL_COST,
            ),
            "| --- | --- | --- | --- |".to_string(),
        ];
        for row in &snap.by_scope {
            lines.push(format!(
                "| `{}` | `{}` | `{}` | `{}` |",
                scope_display_label(&row.label),
                row.requests,
                fmt_tok(row.total_tokens()),
                fmt_cost(row),
            ));
        }
        for ext in &snap.external.by_provider {
            let scope_label = format!("{} ({})", text::chat::LX_USAGE_ROW_EXTERNAL, ext.provider);
            lines.push(format!(
                "| {} | `{}` {} | `{}` | {} |",
                table_code_cell(&scope_label),
                ext.total,
                text::chat::LX_USAGE_RUNS_UNIT,
                text::format_duration(ext.duration_ms),
                external_status_text(ext),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if !snap.top_tools.is_empty() {
        let mut lines = vec![
            format!("### {}", text::chat::LX_USAGE_SECTION_TOP_TOOLS),
            format!(
                "| {} | {} | {} | {} |",
                text::chat::LX_USAGE_COL_TOOL,
                text::chat::LX_USAGE_COL_CALLS,
                text::chat::LX_USAGE_COL_FAILED,
                text::chat::LX_USAGE_COL_DURATION,
            ),
            "| --- | --- | --- | --- |".to_string(),
        ];
        for tool in &snap.top_tools {
            lines.push(format!(
                "| {} | `{}` | `{}` | `{}` |",
                table_code_cell(&tool.name),
                tool.total,
                tool.failed,
                text::format_duration(tool.duration_ms),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if tables.is_empty() {
        format!(
            "| {} | {} |\n| --- | --- |\n| `{}` | `{}` |",
            text::chat::LX_USAGE_COL_METRIC,
            text::chat::LX_USAGE_COL_VALUE,
            text::chat::LX_USAGE_ROW_STATUS,
            text::chat::LX_USAGE_NO_DETAILS,
        )
    } else {
        tables.join("\n\n")
    }
}

/// 窄窗格（`inner_width < 21`）无边框紧凑列表回退。
fn build_compact_list_markdown(snap: &SessionUsageSnapshot) -> String {
    let mut sections = Vec::new();

    if snap.subagents.total_agents > 0 || snap.btw.threads > 0 || snap.external.total_runs > 0 {
        let mut lines = vec![format!("### {}", text::chat::LX_USAGE_SECTION_AGENTS)];
        if snap.subagents.total_agents > 0 {
            lines.push(format!(
                "- `{}` {} · `{}` {} · `{}` · `{}`",
                text::chat::LX_USAGE_ROW_SUBAGENTS,
                subagent_count_text(snap),
                snap.subagents.tool_calls,
                text::chat::LX_USAGE_TOOLS_UNIT,
                fmt_tok(snap.subagents.usage.total_tokens()),
                fmt_cost(&snap.subagents.usage),
            ));
        }
        if snap.btw.threads > 0 {
            lines.push(format!(
                "- `{}` `{}` {} · `{}` {} · `{}` · `{}`",
                text::chat::LX_USAGE_ROW_BTW,
                snap.btw.threads,
                text::chat::LX_USAGE_THREADS_UNIT,
                snap.btw.recipients,
                text::chat::LX_USAGE_QA_UNIT,
                fmt_tok(snap.btw.usage.total_tokens()),
                fmt_cost(&snap.btw.usage),
            ));
        }
        if snap.external.total_runs > 0 {
            let providers: Vec<String> = snap
                .external
                .by_provider
                .iter()
                .map(|p| format!("{} {}", escape_list_plain(&p.provider), p.total))
                .collect();
            let activity = if providers.is_empty() {
                "-".to_string()
            } else {
                providers.join(", ")
            };
            lines.push(format!(
                "- `{}` `{}` {} · {activity} · `{}`",
                text::chat::LX_USAGE_ROW_EXTERNAL,
                snap.external.total_runs,
                text::chat::LX_USAGE_RUNS_UNIT,
                text::format_duration(snap.external.duration_ms),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !snap.by_model.is_empty() {
        let mut lines = vec![format!("### {}", text::chat::LX_USAGE_SECTION_BY_MODEL)];
        for row in &snap.by_model {
            let cache = cache_hit_percent(row.input_tokens, row.cache_read_tokens).map_or_else(
                || text::chat::LX_USAGE_NA.to_string(),
                |pct| format!("{pct:.1}%"),
            );
            lines.push(format!(
                "- {} · `{}` {} · `{}` · `{cache}` · `{}`",
                list_code_cell(&row.label),
                row.requests,
                text::chat::LX_USAGE_REQS_UNIT,
                fmt_tok(row.total_tokens()),
                fmt_cost(row),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !snap.by_scope.is_empty() || snap.external.total_runs > 0 {
        let mut lines = vec![format!("### {}", text::chat::LX_USAGE_SECTION_BY_SCOPE)];
        for row in &snap.by_scope {
            lines.push(format!(
                "- `{}` · `{}` {} · `{}` · `{}`",
                scope_display_label(&row.label),
                row.requests,
                text::chat::LX_USAGE_REQS_UNIT,
                fmt_tok(row.total_tokens()),
                fmt_cost(row),
            ));
        }
        for ext in &snap.external.by_provider {
            let scope_label = format!("{} ({})", text::chat::LX_USAGE_ROW_EXTERNAL, ext.provider);
            lines.push(format!(
                "- {} · `{}` {} · `{}` · {}",
                list_code_cell(&scope_label),
                ext.total,
                text::chat::LX_USAGE_RUNS_UNIT,
                text::format_duration(ext.duration_ms),
                external_status_text(ext),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !snap.top_tools.is_empty() {
        let mut lines = vec![format!("### {}", text::chat::LX_USAGE_SECTION_TOP_TOOLS)];
        for tool in &snap.top_tools {
            lines.push(format!(
                "- {} · `{}` {} · `{}` {} · `{}`",
                list_code_cell(&tool.name),
                tool.total,
                text::chat::LX_USAGE_CALLS_UNIT,
                tool.failed,
                text::chat::LX_USAGE_FAILED_UNIT,
                text::format_duration(tool.duration_ms),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if sections.is_empty() {
        format!(
            "- `{}`: `{}`",
            text::chat::LX_USAGE_ROW_STATUS,
            text::chat::LX_USAGE_NO_DETAILS,
        )
    } else {
        sections.join("\n\n")
    }
}

fn subagent_count_text(snap: &SessionUsageSnapshot) -> String {
    let mut status_notes = Vec::new();
    if snap.subagents.running > 0 {
        status_notes.push(format!(
            "{} {}",
            snap.subagents.running,
            text::chat::LX_USAGE_STATUS_RUNNING
        ));
    }
    if snap.subagents.failed > 0 {
        status_notes.push(format!(
            "{} {}",
            snap.subagents.failed,
            text::chat::LX_USAGE_STATUS_FAILED
        ));
    }
    if status_notes.is_empty() {
        format!("`{}`", snap.subagents.total_agents)
    } else {
        format!(
            "`{}` ({})",
            snap.subagents.total_agents,
            status_notes.join(", ")
        )
    }
}

fn external_status_text(ext: &ExternalProviderRow) -> String {
    let mut status_parts = Vec::new();
    if ext.running > 0 {
        status_parts.push(format!(
            "{} {}",
            ext.running,
            text::chat::LX_USAGE_STATUS_RUNNING
        ));
    }
    if ext.idle > 0 {
        status_parts.push(format!("{} {}", ext.idle, text::chat::LX_USAGE_STATUS_IDLE));
    }
    if ext.completed > 0 {
        status_parts.push(format!(
            "{} {}",
            ext.completed,
            text::chat::LX_USAGE_STATUS_COMPLETED
        ));
    }
    if ext.failed > 0 {
        status_parts.push(format!(
            "{} {}",
            ext.failed,
            text::chat::LX_USAGE_STATUS_FAILED
        ));
    }
    if ext.interrupted > 0 {
        status_parts.push(format!(
            "{} {}",
            ext.interrupted,
            text::chat::LX_USAGE_STATUS_INTERRUPTED
        ));
    }
    if ext.cancelled > 0 {
        status_parts.push(format!(
            "{} {}",
            ext.cancelled,
            text::chat::LX_USAGE_STATUS_CANCELLED
        ));
    }
    if status_parts.is_empty() {
        "-".to_string()
    } else {
        status_parts.join(", ")
    }
}

fn sanitize_single_line(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if matches!(ch, '\r' | '\n' | '\t') || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

fn escape_table_plain(raw: &str) -> String {
    sanitize_single_line(raw)
        .replace('|', "\\|")
        .replace('`', "'")
}

fn escape_list_plain(raw: &str) -> String {
    sanitize_single_line(raw).replace('`', "'")
}

fn inline_code(raw: &str) -> String {
    let mut max_run = 0usize;
    let mut run = 0usize;
    for byte in raw.bytes() {
        if byte == b'`' {
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
    }
    let ticks = max_run + 1;
    let fence = "`".repeat(ticks);
    if raw.is_empty() {
        return "` `".to_string();
    }
    if ticks > 1 && raw.bytes().any(|b| b != b' ') {
        format!("{fence} {raw} {fence}")
    } else {
        format!("{fence}{raw}{fence}")
    }
}

fn table_code_cell(raw: &str) -> String {
    inline_code(&sanitize_single_line(raw).replace('|', "\\|"))
}

fn list_code_cell(raw: &str) -> String {
    inline_code(&sanitize_single_line(raw))
}

fn scope_display_label(raw: &str) -> &str {
    match raw {
        "chat" => text::chat::LX_USAGE_ROW_MAIN_CHAT,
        "subagent" => text::chat::LX_USAGE_ROW_SUBAGENTS,
        "btw" => text::chat::LX_USAGE_ROW_BTW,
        "compaction" => text::chat::LX_USAGE_ROW_COMPACTION,
        "recap" => text::chat::LX_USAGE_ROW_RECAP,
        "title" => text::chat::LX_USAGE_ROW_TITLE,
        other => other,
    }
}

fn fmt_tok(value: i64) -> String {
    text::token_count_precise(u64::try_from(value.max(0)).unwrap_or(u64::MAX))
}

fn fmt_cost(row: &UsageBreakdownRow) -> String {
    if row.priced_requests <= 0 {
        return text::chat::LX_USAGE_UNPRICED.to_string();
    }
    let cost = row.total_cost_usd.unwrap_or(0.0);
    let formatted = if cost >= 1.0 {
        format!("${cost:.2}")
    } else {
        format!("${cost:.4}")
    };
    if row.priced_requests < row.requests {
        format!("{formatted} {}", text::chat::LX_USAGE_PARTIAL_SUFFIX)
    } else {
        formatted
    }
}

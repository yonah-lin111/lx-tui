//! 消息尾部 `/usage` 系统事件卡（`◆ Usage`）。
//!
//! 严格使用**一个 `├─` 与一个 `└─`**：
//! - `├─` 仅展示常用核心指标（无表格），采用 Markdown 语法高亮；
//! - `└─` 使用多个独立 Markdown 表格（`Agents` / `By Model` / `By Scope` / `Top Tools`）
//!   展示细分明细，字段保留 GitHub Dark Markdown 高亮并支持点击展开/折叠。

use crate::app::state::lx::MessageUsageCardView;
use crate::db::chat::{SessionUsageSnapshot, UsageBreakdownRow, cache_hit_percent};
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// `└─` 折叠态展示首张表格的表头与首条数据行（5 行），点击展开全部多张表格。
const USAGE_PREVIEW_ROWS: usize = 5;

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

    let detail_md = build_tables_markdown(snap);
    let content = super::tool::muted_markdown_lines(&detail_md, inner_width);
    SystemCard::new_with_preview(width, header, fixed, content, expanded, USAGE_PREVIEW_ROWS)
}

/// 唯一 `├─` 节点：仅保留最常用汇总指标（Session / Context & Cache & Cost / Tokens），不使用表格。
fn build_summary_markdown(snap: &SessionUsageSnapshot) -> String {
    let tools_part = if snap.failed_tool_calls > 0 {
        format!(
            "`{}` tools ({} failed)",
            snap.total_tool_calls, snap.failed_tool_calls
        )
    } else {
        format!("`{}` tools", snap.total_tool_calls)
    };
    let dur_part = if snap.total.duration_ms > 0 {
        format!(" · `{}`", text::format_duration(snap.total.duration_ms))
    } else {
        String::new()
    };
    let session_line = format!(
        "**Session** `{}` turns · {tools_part} · `{}` reqs{dur_part}",
        snap.turns, snap.total.requests
    );

    let cache_part = match cache_hit_percent(snap.total.input_tokens, snap.total.cache_read_tokens)
    {
        Some(pct) => format!("**Cache** `{pct:.1}%` hit"),
        None => "**Cache** `n/a`".to_string(),
    };
    let cost_part = format!("**Cost** `{}`", fmt_cost(&snap.total));
    let context_line = match (snap.context_tokens, snap.context_limit) {
        (Some(used), Some(limit)) if limit > 0 => {
            let pct = (used.saturating_mul(100) / limit).min(100);
            format!(
                "**Context** `{}` / `{}` (`{pct}%`) · {cache_part} · {cost_part}",
                text::token_count_precise(used),
                text::token_count_precise(limit),
            )
        }
        (Some(used), None) => format!(
            "**Context** `{}` · {cache_part} · {cost_part}",
            text::token_count_precise(used),
        ),
        _ => format!("{cache_part} · {cost_part}"),
    };

    let tokens_line = format!(
        "**Tokens** `{}` total · in `{}` (`{}` fresh, `{}` cached, `{}` write) · out `{}`",
        fmt_tok(snap.total.total_tokens()),
        fmt_tok(snap.total.input_tokens),
        fmt_tok(snap.total.fresh_input_tokens),
        fmt_tok(snap.total.cache_read_tokens),
        fmt_tok(snap.total.cache_write_tokens),
        fmt_tok(snap.total.output_tokens),
    );

    [session_line, context_line, tokens_line].join("\n")
}

/// 唯一 `└─` 节点：按维度拆分为多个 Markdown 表格（`Agents` / `By Model` / `By Scope` / `Top Tools`）。
fn build_tables_markdown(snap: &SessionUsageSnapshot) -> String {
    let mut tables = Vec::new();

    if snap.subagents.total_agents > 0 || snap.btw.threads > 0 || snap.external.total_runs > 0 {
        let mut lines = vec![
            "### Agents".to_string(),
            "| Agent | Count | Activity | Usage |".to_string(),
            "| --- | --- | --- | --- |".to_string(),
        ];
        if snap.subagents.total_agents > 0 {
            let mut status_notes = Vec::new();
            if snap.subagents.running > 0 {
                status_notes.push(format!("{} running", snap.subagents.running));
            }
            if snap.subagents.failed > 0 {
                status_notes.push(format!("{} failed", snap.subagents.failed));
            }
            let count = if status_notes.is_empty() {
                format!("`{}`", snap.subagents.total_agents)
            } else {
                format!(
                    "`{}` ({})",
                    snap.subagents.total_agents,
                    status_notes.join(", ")
                )
            };
            lines.push(format!(
                "| `Subagents` | {count} | `{}` tools | `{}` · `{}` |",
                snap.subagents.tool_calls,
                fmt_tok(snap.subagents.usage.total_tokens()),
                fmt_cost(&snap.subagents.usage),
            ));
        }
        if snap.btw.threads > 0 {
            lines.push(format!(
                "| `BTW` | `{}` threads | `{}` Q&A | `{}` · `{}` |",
                snap.btw.threads,
                snap.btw.recipients,
                fmt_tok(snap.btw.usage.total_tokens()),
                fmt_cost(&snap.btw.usage),
            ));
        }
        if snap.external.total_runs > 0 {
            let providers: Vec<String> = snap
                .external
                .by_provider
                .iter()
                .map(|p| format!("{} {}", p.provider, p.total))
                .collect();
            let activity = if providers.is_empty() {
                "-".to_string()
            } else {
                providers.join(", ")
            };
            lines.push(format!(
                "| `External` | `{}` runs | {activity} | `{}` |",
                snap.external.total_runs,
                text::format_duration(snap.external.duration_ms),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if !snap.by_model.is_empty() {
        let mut lines = vec![
            "### By Model".to_string(),
            "| Model | Reqs | Tokens | Cache | Cost |".to_string(),
            "| --- | --- | --- | --- | --- |".to_string(),
        ];
        for row in &snap.by_model {
            let cache = cache_hit_percent(row.input_tokens, row.cache_read_tokens)
                .map_or_else(|| "n/a".to_string(), |pct| format!("{pct:.1}%"));
            lines.push(format!(
                "| `{}` | `{}` | `{}` | `{cache}` | `{}` |",
                escape_cell(&row.label),
                row.requests,
                fmt_tok(row.total_tokens()),
                fmt_cost(row),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if !snap.by_scope.is_empty() || snap.external.total_runs > 0 {
        let mut lines = vec![
            "### By Scope".to_string(),
            "| Scope | Reqs | Tokens | Cost |".to_string(),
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
            let mut status_parts = Vec::new();
            if ext.running > 0 {
                status_parts.push(format!("{} running", ext.running));
            }
            if ext.completed > 0 {
                status_parts.push(format!("{} completed", ext.completed));
            }
            if ext.failed > 0 {
                status_parts.push(format!("{} failed", ext.failed));
            }
            if ext.cancelled > 0 {
                status_parts.push(format!("{} cancelled", ext.cancelled));
            }
            lines.push(format!(
                "| `External ({})` | `{}` runs | `{}` | {} |",
                escape_cell(&ext.provider),
                ext.total,
                text::format_duration(ext.duration_ms),
                status_parts.join(", "),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if !snap.top_tools.is_empty() {
        let mut lines = vec![
            "### Top Tools".to_string(),
            "| Tool | Calls | Failed | Duration |".to_string(),
            "| --- | --- | --- | --- |".to_string(),
        ];
        for tool in &snap.top_tools {
            let failed = if tool.failed > 0 {
                format!("`{}`", tool.failed)
            } else {
                "`0`".to_string()
            };
            lines.push(format!(
                "| `{}` | `{}` | {failed} | `{}` |",
                escape_cell(&tool.name),
                tool.total,
                text::format_duration(tool.duration_ms),
            ));
        }
        tables.push(lines.join("\n"));
    }

    if tables.is_empty() {
        "| Metric | Value |\n| --- | --- |\n| `Status` | `No detailed usage records yet` |"
            .to_string()
    } else {
        tables.join("\n\n")
    }
}

fn escape_cell(raw: &str) -> String {
    raw.replace('|', "\\|")
}

fn scope_display_label(raw: &str) -> &str {
    match raw {
        "chat" => "Main chat",
        "subagent" => "Subagents",
        "btw" => "BTW",
        "compaction" => "Compaction",
        "recap" => "Recap",
        "title" => "Title",
        other => other,
    }
}

fn fmt_tok(value: i64) -> String {
    text::token_count_precise(u64::try_from(value.max(0)).unwrap_or(u64::MAX))
}

fn fmt_cost(row: &UsageBreakdownRow) -> String {
    if row.priced_requests <= 0 {
        return "unpriced".to_string();
    }
    let cost = row.total_cost_usd.unwrap_or(0.0);
    let formatted = if cost >= 1.0 {
        format!("${cost:.2}")
    } else {
        format!("${cost:.4}")
    };
    if row.priced_requests < row.requests {
        format!("{formatted} (partial)")
    } else {
        formatted
    }
}

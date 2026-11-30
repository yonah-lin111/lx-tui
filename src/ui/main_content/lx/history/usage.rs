//! 消息尾部 `/usage` 系统事件卡（`◆ Usage`）。
//!
//! 复用 [`SystemCard`]：标题 + 常显汇总（Session / Tokens / Cache·Context·Cost / 可选 Agents）
//! + 可折叠明细（`By model` / `By scope` / `Top tools`，采用思考块同款压暗 Markdown）。

use crate::app::state::lx::MessageUsageCardView;
use crate::db::chat::{UsageBreakdownRow, cache_hit_percent};
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 构建已持久化的 `◆ Usage` 系统事件卡。
pub(super) fn build(card: &MessageUsageCardView, width: u16, expanded: bool) -> SystemCard {
    let snap = &card.snapshot;
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let header = vec![Segment::new(
        format!("{mark}{}", text::LX_USAGE_TITLE),
        style::accent(),
    )];

    let mut fixed = Vec::new();
    let time_label = crate::platform::local_time_label(card.created_at_ms);
    let tools_part = if snap.failed_tool_calls > 0 {
        format!(
            "{} tools ({} failed)",
            snap.total_tool_calls, snap.failed_tool_calls
        )
    } else {
        format!("{} tools", snap.total_tool_calls)
    };
    let dur_part = if snap.total.duration_ms > 0 {
        format!(" · {}", text::format_duration(snap.total.duration_ms))
    } else {
        String::new()
    };
    fixed.push(Node::text(
        format!(
            "Session · {time_label} · {} turns · {tools_part} · {} reqs{dur_part}",
            snap.turns, snap.total.requests
        ),
        style::muted(),
    ));

    fixed.push(Node::text(
        format!(
            "Tokens · {} total (in {}: {} fresh · {} cache read · {} cache write · out {})",
            fmt_tok(snap.total.total_tokens()),
            fmt_tok(snap.total.input_tokens),
            fmt_tok(snap.total.fresh_input_tokens),
            fmt_tok(snap.total.cache_read_tokens),
            fmt_tok(snap.total.cache_write_tokens),
            fmt_tok(snap.total.output_tokens),
        ),
        style::muted(),
    ));

    let cache_part = match cache_hit_percent(snap.total.input_tokens, snap.total.cache_read_tokens)
    {
        Some(pct) => format!("Cache · {pct:.1}% hit"),
        None => "Cache · n/a".to_string(),
    };
    let context_part = match (snap.context_tokens, snap.context_limit) {
        (Some(used), Some(limit)) if limit > 0 => {
            let pct = (used.saturating_mul(100) / limit).min(100);
            format!(
                " · Context {} / {} ({pct}%)",
                text::token_count_precise(used),
                text::token_count_precise(limit),
            )
        }
        (Some(used), None) => format!(" · Context {}", text::token_count_precise(used)),
        _ => String::new(),
    };
    let cost_part = format!(" · Cost {}", fmt_cost(&snap.total));
    fixed.push(Node::text(
        format!("{cache_part}{context_part}{cost_part}"),
        style::muted(),
    ));

    if let Some(agents_line) = build_agents_line(snap) {
        fixed.push(Node::text(agents_line, style::muted()));
    }

    let markdown = build_detail_markdown(snap);
    let content = super::tool::muted_markdown_lines(&markdown, body_width(width));
    SystemCard::new(width, header, fixed, content, expanded)
}

fn build_agents_line(snap: &crate::db::chat::SessionUsageSnapshot) -> Option<String> {
    let mut parts = Vec::new();
    if snap.subagents.total_agents > 0 {
        let mut status_notes = Vec::new();
        if snap.subagents.running > 0 {
            status_notes.push(format!("{} running", snap.subagents.running));
        }
        if snap.subagents.failed > 0 {
            status_notes.push(format!("{} failed", snap.subagents.failed));
        }
        let status_suffix = if status_notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", status_notes.join(", "))
        };
        parts.push(format!(
            "subagents {}{} ({} tools · {} tok · {})",
            snap.subagents.total_agents,
            status_suffix,
            snap.subagents.tool_calls,
            fmt_tok(snap.subagents.usage.total_tokens()),
            fmt_cost(&snap.subagents.usage),
        ));
    }
    if snap.btw.threads > 0 {
        parts.push(format!(
            "btw {} threads / {} Q&A ({} tok · {})",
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
        let dur = text::format_duration(snap.external.duration_ms);
        let detail = if providers.is_empty() {
            dur
        } else {
            format!("{} · {dur}", providers.join(", "))
        };
        parts.push(format!(
            "external {} runs ({detail})",
            snap.external.total_runs
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("Agents · {}", parts.join(" · ")))
    }
}

fn build_detail_markdown(snap: &crate::db::chat::SessionUsageSnapshot) -> String {
    let mut sections = Vec::new();

    if !snap.by_model.is_empty() {
        let mut lines = vec!["**By model**".to_string()];
        for row in &snap.by_model {
            let cache = cache_hit_percent(row.input_tokens, row.cache_read_tokens)
                .map_or_else(|| "n/a".to_string(), |pct| format!("{pct:.1}%"));
            lines.push(format!(
                "- {} · {} reqs · {} tok · {cache} cache · {}",
                row.label,
                row.requests,
                fmt_tok(row.total_tokens()),
                fmt_cost(row),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !snap.by_scope.is_empty() || snap.external.total_runs > 0 {
        let mut lines = vec!["**By scope**".to_string()];
        for row in &snap.by_scope {
            lines.push(format!(
                "- {} · {} reqs · {} tok · {}",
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
                "- external ({}) · {} runs ({}) · {}",
                ext.provider,
                ext.total,
                status_parts.join(", "),
                text::format_duration(ext.duration_ms),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !snap.top_tools.is_empty() {
        let mut lines = vec!["**Top tools**".to_string()];
        for tool in &snap.top_tools {
            let failed = if tool.failed > 0 {
                format!(" ({} failed)", tool.failed)
            } else {
                String::new()
            };
            lines.push(format!(
                "- {} ×{}{failed} · {}",
                tool.name,
                tool.total,
                text::format_duration(tool.duration_ms),
            ));
        }
        sections.push(lines.join("\n"));
    }

    if sections.is_empty() {
        "No detailed usage records yet.".to_string()
    } else {
        sections.join("\n\n")
    }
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

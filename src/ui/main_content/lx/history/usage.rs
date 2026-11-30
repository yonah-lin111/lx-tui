//! 消息尾部 `/usage` 系统事件卡（`◆ Usage`）。
//!
//! 复用 [`SystemCard`]：保留 `├─` / `│` / `└─` 树形结构，参照主流 Coding Agent CLI
//! 采用固定宽度左对齐键名 + 分层字色 + 换行拆分的清爽排版，避免长串信息拥挤。

use crate::app::state::lx::MessageUsageCardView;
use crate::db::chat::{SessionUsageSnapshot, UsageBreakdownRow, cache_hit_percent};
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{CONTENT_PREVIEW_ROWS, SystemCard, body_width};

/// 左列键名统一占 10 列（含右侧空格），保证各 `├─` 指标列垂直对齐。
const LABEL_WIDTH: usize = 10;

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

    let mut fixed = Vec::new();
    fixed.push(build_session_node(snap));
    fixed.push(build_context_cache_node(snap));
    fixed.push(build_tokens_node(snap));
    if let Some(agents_node) = build_agents_node(snap) {
        fixed.push(agents_node);
    }

    let markdown = build_detail_markdown(snap);
    let content = super::tool::muted_markdown_lines(&markdown, body_width(width));
    SystemCard::new_with_preview(
        width,
        header,
        fixed,
        content,
        expanded,
        CONTENT_PREVIEW_ROWS,
    )
}

fn padded_label(name: &str) -> String {
    format!("{name:<LABEL_WIDTH$}")
}

fn build_session_node(snap: &SessionUsageSnapshot) -> Node {
    let tools_part = if snap.failed_tool_calls > 0 {
        format!(
            " · {} tools ({} failed)",
            snap.total_tool_calls, snap.failed_tool_calls
        )
    } else {
        format!(" · {} tools", snap.total_tool_calls)
    };
    let dur_part = if snap.total.duration_ms > 0 {
        format!(" · {}", text::format_duration(snap.total.duration_ms))
    } else {
        String::new()
    };
    Node::new(vec![
        Segment::new(padded_label("Session"), style::muted()),
        Segment::new(format!("{} turns", snap.turns), style::text()),
        Segment::new(
            format!("{tools_part} · {} reqs{dur_part}", snap.total.requests),
            style::muted(),
        ),
    ])
}

fn build_context_cache_node(snap: &SessionUsageSnapshot) -> Node {
    let cache_text = match cache_hit_percent(snap.total.input_tokens, snap.total.cache_read_tokens)
    {
        Some(pct) => (format!("{pct:.1}% cache hit"), style::text()),
        None => ("cache n/a".to_string(), style::muted()),
    };

    match (snap.context_tokens, snap.context_limit) {
        (Some(used), Some(limit)) if limit > 0 => {
            let pct = (used.saturating_mul(100) / limit).min(100);
            Node::new(vec![
                Segment::new(padded_label("Context"), style::muted()),
                Segment::new(
                    format!(
                        "{} / {} ({pct}%)",
                        text::token_count_precise(used),
                        text::token_count_precise(limit),
                    ),
                    style::text(),
                ),
                Segment::new(" · ", style::muted()),
                Segment::new(cache_text.0, cache_text.1),
            ])
        }
        (Some(used), None) => Node::new(vec![
            Segment::new(padded_label("Context"), style::muted()),
            Segment::new(text::token_count_precise(used), style::text()),
            Segment::new(" · ", style::muted()),
            Segment::new(cache_text.0, cache_text.1),
        ]),
        _ => Node::new(vec![
            Segment::new(padded_label("Cache"), style::muted()),
            Segment::new(cache_text.0, cache_text.1),
        ]),
    }
}

fn build_tokens_node(snap: &SessionUsageSnapshot) -> Node {
    let indent = " ".repeat(LABEL_WIDTH);
    let line1 = vec![
        Segment::new(padded_label("Tokens"), style::muted()),
        Segment::new(
            format!("{} total", fmt_tok(snap.total.total_tokens())),
            style::text(),
        ),
        Segment::new(
            format!(
                "  (in {} · out {})",
                fmt_tok(snap.total.input_tokens),
                fmt_tok(snap.total.output_tokens),
            ),
            style::muted(),
        ),
    ];
    let line2 = vec![
        Segment::new(indent, style::muted()),
        Segment::new(
            format!(
                "fresh {} · cache read {} · cache write {}",
                fmt_tok(snap.total.fresh_input_tokens),
                fmt_tok(snap.total.cache_read_tokens),
                fmt_tok(snap.total.cache_write_tokens),
            ),
            style::muted(),
        ),
    ];
    Node::block(vec![line1, line2])
}

fn build_agents_node(snap: &SessionUsageSnapshot) -> Option<Node> {
    let mut rows: Vec<Vec<Segment>> = Vec::new();
    let indent = " ".repeat(LABEL_WIDTH);

    let mut push_row = |sub_label: &str, primary: String, detail: String| {
        let prefix = if rows.is_empty() {
            padded_label("Agents")
        } else {
            indent.clone()
        };
        rows.push(vec![
            Segment::new(prefix, style::muted()),
            Segment::new(format!("{sub_label:<11}"), style::muted()),
            Segment::new(primary, style::text()),
            Segment::new(detail, style::muted()),
        ]);
    };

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
        push_row(
            "subagents",
            format!("{}{}", snap.subagents.total_agents, status_suffix),
            format!(
                " · {} tools · {} tok · {}",
                snap.subagents.tool_calls,
                fmt_tok(snap.subagents.usage.total_tokens()),
                fmt_cost(&snap.subagents.usage),
            ),
        );
    }

    if snap.btw.threads > 0 {
        push_row(
            "btw",
            format!("{} threads", snap.btw.threads),
            format!(
                " · {} Q&A · {} tok · {}",
                snap.btw.recipients,
                fmt_tok(snap.btw.usage.total_tokens()),
                fmt_cost(&snap.btw.usage),
            ),
        );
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
            format!(" · {dur}")
        } else {
            format!(" ({}) · {dur}", providers.join(", "))
        };
        push_row(
            "external",
            format!("{} runs", snap.external.total_runs),
            detail,
        );
    }

    (!rows.is_empty()).then(|| Node::block(rows))
}

fn build_detail_markdown(snap: &SessionUsageSnapshot) -> String {
    let mut sections = Vec::new();

    if !snap.by_model.is_empty() {
        let mut lines = vec!["**By model**".to_string()];
        for row in &snap.by_model {
            let cache = cache_hit_percent(row.input_tokens, row.cache_read_tokens)
                .map_or_else(|| "n/a".to_string(), |pct| format!("{pct:.1}%"));
            lines.push(format!(
                "- `{}` — {} reqs, {} tok ({cache} cache), {}",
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
                "- {} — {} reqs, {} tok, {}",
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
                "- External ({}) — {} runs ({}), {}",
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
                "- `{}` ×{}{failed}, {}",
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

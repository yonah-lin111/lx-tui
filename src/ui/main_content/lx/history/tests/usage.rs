use super::*;
use crate::app::state::CardSection;
use crate::app::state::lx::MessageUsageCardView;
use crate::db::chat::{
    BtwUsageSummary, ExternalProviderRow, ExternalUsageSummary, SessionUsageSnapshot,
    SubagentUsageSummary, ToolUsageRow, UsageBreakdownRow,
};

fn rows_text(buf: &Buffer, area: Rect) -> Vec<String> {
    (0..area.height).map(|y| row_text(buf, area, y)).collect()
}

fn build_snapshot(with_agents: bool) -> SessionUsageSnapshot {
    let subagents = if with_agents {
        SubagentUsageSummary {
            total_agents: 2,
            running: 1,
            completed: 1,
            failed: 0,
            cancelled: 0,
            tool_calls: 6,
            failed_tool_calls: 1,
            usage: UsageBreakdownRow {
                label: "subagents".into(),
                requests: 4,
                input_tokens: 40_000,
                fresh_input_tokens: 10_000,
                cache_read_tokens: 30_000,
                cache_write_tokens: 0,
                output_tokens: 5_000,
                total_cost_usd: Some(0.12),
                priced_requests: 4,
                duration_ms: 8_000,
            },
        }
    } else {
        SubagentUsageSummary::default()
    };
    let btw = if with_agents {
        BtwUsageSummary {
            threads: 1,
            batches: 2,
            recipients: 3,
            failed_recipients: 0,
            usage: UsageBreakdownRow {
                label: "btw".into(),
                requests: 3,
                input_tokens: 10_000,
                fresh_input_tokens: 4_000,
                cache_read_tokens: 6_000,
                cache_write_tokens: 0,
                output_tokens: 2_000,
                total_cost_usd: Some(0.02),
                priced_requests: 3,
                duration_ms: 3_000,
            },
        }
    } else {
        BtwUsageSummary::default()
    };
    let external = if with_agents {
        ExternalUsageSummary {
            total_runs: 2,
            running: 0,
            completed: 2,
            failed: 0,
            cancelled: 0,
            duration_ms: 12_000,
            by_provider: vec![
                ExternalProviderRow {
                    provider: "claude".into(),
                    total: 1,
                    completed: 1,
                    duration_ms: 7_000,
                    ..ExternalProviderRow::default()
                },
                ExternalProviderRow {
                    provider: "codex".into(),
                    total: 1,
                    completed: 1,
                    duration_ms: 5_000,
                    ..ExternalProviderRow::default()
                },
            ],
        }
    } else {
        ExternalUsageSummary::default()
    };
    SessionUsageSnapshot {
        turns: 3,
        messages: 6,
        total_tool_calls: 12,
        failed_tool_calls: 1,
        total: UsageBreakdownRow {
            label: "total".into(),
            requests: 10,
            input_tokens: 100_000,
            fresh_input_tokens: 20_000,
            cache_read_tokens: 75_000,
            cache_write_tokens: 5_000,
            output_tokens: 10_000,
            total_cost_usd: Some(0.4218),
            priced_requests: 10,
            duration_ms: 25_000,
        },
        context_tokens: Some(42_500),
        context_limit: Some(200_000),
        main: UsageBreakdownRow {
            label: "main".into(),
            requests: 3,
            input_tokens: 50_000,
            fresh_input_tokens: 6_000,
            cache_read_tokens: 39_000,
            cache_write_tokens: 5_000,
            output_tokens: 3_000,
            total_cost_usd: Some(0.2818),
            priced_requests: 3,
            duration_ms: 14_000,
        },
        subagents,
        btw,
        external,
        by_model: vec![UsageBreakdownRow {
            label: "claude-sonnet-4".into(),
            requests: 10,
            input_tokens: 100_000,
            fresh_input_tokens: 20_000,
            cache_read_tokens: 75_000,
            cache_write_tokens: 5_000,
            output_tokens: 10_000,
            total_cost_usd: Some(0.4218),
            priced_requests: 10,
            duration_ms: 25_000,
        }],
        by_scope: vec![UsageBreakdownRow {
            label: "chat".into(),
            requests: 3,
            input_tokens: 50_000,
            fresh_input_tokens: 6_000,
            cache_read_tokens: 39_000,
            cache_write_tokens: 5_000,
            output_tokens: 3_000,
            total_cost_usd: Some(0.2818),
            priced_requests: 3,
            duration_ms: 14_000,
        }],
        top_tools: vec![ToolUsageRow {
            name: "read".into(),
            total: 8,
            failed: 1,
            duration_ms: 900,
        }],
    }
}

#[test]
fn usage_card_hides_agents_row_when_empty_and_toggles_muted_breakdown() {
    let area = Rect::new(0, 0, 100, 50);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-usage-1".into();
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-1".into(),
            message_id: m.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let collapsed = rows_text(&buf, area).join("\n");
    assert!(collapsed.contains("Usage"), "{collapsed}");
    assert!(collapsed.contains("$0.4218"), "{collapsed}");
    assert!(collapsed.contains("├─ Session"), "{collapsed}");
    assert!(collapsed.contains("3 turns"), "{collapsed}");
    assert!(collapsed.contains("12 tools (1 failed)"), "{collapsed}");
    assert!(collapsed.contains("├─ Context"), "{collapsed}");
    assert!(collapsed.contains("42.5k / 200k (21%)"), "{collapsed}");
    assert!(collapsed.contains("75.0% cache hit"), "{collapsed}");
    assert!(collapsed.contains("├─ Tokens"), "{collapsed}");
    assert!(collapsed.contains("110k total"), "{collapsed}");
    assert!(collapsed.contains("└─ By model"), "{collapsed}");
    assert!(!collapsed.contains("Agents"), "{collapsed}");
    assert!(!collapsed.contains("Top tools"), "{collapsed}");

    assert!(
        lx.chat
            .toggle_section("msg-usage-1", "usage", CardSection::Body)
    );
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let expanded = rows_text(&buf, area).join("\n");
    assert!(expanded.contains("By model"), "{expanded}");
    assert!(expanded.contains("By scope"), "{expanded}");
    assert!(expanded.contains("Top tools"), "{expanded}");
    assert!(expanded.contains("read ×8 (1 failed)"), "{expanded}");
}

#[test]
fn usage_card_shows_subagents_btw_and_external_when_present() {
    let area = Rect::new(0, 0, 140, 50);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-usage-2".into();
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-2".into(),
            message_id: m.id.clone(),
            snapshot: build_snapshot(true),
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let rendered = rows_text(&buf, area).join("\n");
    assert!(rendered.contains("├─ Agents"), "{rendered}");
    assert!(rendered.contains("subagents"), "{rendered}");
    assert!(rendered.contains("2 (1 running)"), "{rendered}");
    assert!(rendered.contains("btw"), "{rendered}");
    assert!(rendered.contains("1 threads"), "{rendered}");
    assert!(rendered.contains("external"), "{rendered}");
    assert!(
        rendered.contains("2 runs (claude 1, codex 1)"),
        "{rendered}"
    );
}

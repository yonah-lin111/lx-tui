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
fn usage_card_uses_single_branch_summary_and_multiple_markdown_tables() {
    let area = Rect::new(0, 0, 110, 60);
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
    let collapsed_lines = rows_text(&buf, area);
    let collapsed = collapsed_lines.join("\n");
    assert_eq!(
        collapsed_lines
            .iter()
            .filter(|line| line.starts_with("  ├─ "))
            .count(),
        1,
        "只能有一个 ├─ 树节点: {collapsed}"
    );
    assert_eq!(
        collapsed_lines
            .iter()
            .filter(|line| line.starts_with("  └─ "))
            .count(),
        1,
        "只能有一个 └─ 树节点: {collapsed}"
    );
    assert!(collapsed.contains("├─ Session"), "{collapsed}");
    assert!(collapsed.contains("│  Context"), "{collapsed}");
    assert!(collapsed.contains("│  Tokens"), "{collapsed}");
    assert!(collapsed.contains("└─ By Model"), "{collapsed}");
    assert!(collapsed.contains("┌"), "└─ 使用表格边框: {collapsed}");
    assert!(!collapsed.contains("Top Tools"), "{collapsed}");

    // 验证采用思考块同款的压暗 Markdown 字段配色（保留 GitHub Dark #79c0ff 且叠加 DIM）。
    let tok_row = rows_text(&buf, area)
        .iter()
        .position(|line| line.contains("3 turns"))
        .expect("turns row") as u16;
    let three_x = (0..area.width)
        .find(|&x| buf[(x, tok_row)].symbol() == "3")
        .expect("3 cell");
    assert_eq!(
        buf[(three_x, tok_row)].fg,
        crate::ui::style::md_read_inline_code()
            .fg
            .expect("md constant fg")
    );
    assert!(
        buf[(three_x, tok_row)]
            .modifier
            .contains(ratatui::style::Modifier::DIM),
        "应使用思考块同款压暗 Markdown 格式"
    );

    // 展开后渲染多个独立 Markdown 表格（By Model / By Scope / Top Tools）。
    assert!(
        lx.chat
            .toggle_section("msg-usage-1", "usage", CardSection::Body)
    );
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let expanded = rows_text(&buf, area).join("\n");
    // 表格中的表框 `┌` / `└` 不得干扰树连接符计数；树连接符仍为 1 个 `├─` 与 1 个 `└─`。
    let tree_branch_count = rows_text(&buf, area)
        .iter()
        .filter(|line| line.starts_with("  ├─ "))
        .count();
    let tree_leaf_count = rows_text(&buf, area)
        .iter()
        .filter(|line| line.starts_with("  └─ "))
        .count();
    assert_eq!(tree_branch_count, 1, "{expanded}");
    assert_eq!(tree_leaf_count, 1, "{expanded}");
    assert!(expanded.contains("By Model"), "{expanded}");
    assert!(expanded.contains("By Scope"), "{expanded}");
    assert!(expanded.contains("Top Tools"), "{expanded}");
    assert!(
        expanded.matches("┌").count() >= 3,
        "应包含多个表格: {expanded}"
    );
}

#[test]
fn usage_card_places_agents_table_inside_leaf_when_present() {
    let area = Rect::new(0, 0, 120, 70);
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
    assert!(
        lx.chat
            .toggle_section("msg-usage-2", "usage", CardSection::Body)
    );

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let rendered = rows_text(&buf, area).join("\n");
    let tree_branch_count = rows_text(&buf, area)
        .iter()
        .filter(|line| line.starts_with("  ├─ "))
        .count();
    let tree_leaf_count = rows_text(&buf, area)
        .iter()
        .filter(|line| line.starts_with("  └─ "))
        .count();
    assert_eq!(tree_branch_count, 1, "{rendered}");
    assert_eq!(tree_leaf_count, 1, "{rendered}");
    assert!(rendered.contains("Agents"), "{rendered}");
    assert!(rendered.contains("Subagents"), "{rendered}");
    assert!(rendered.contains("BTW"), "{rendered}");
    assert!(rendered.contains("External"), "{rendered}");
    assert!(
        rendered.matches("┌").count() >= 4,
        "应包含 Agents/By Model/By Scope/Top Tools 4 张表格: {rendered}"
    );
}

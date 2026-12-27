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
            ..ExternalUsageSummary::default()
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

    // 验证采用思考块同款的压暗 Markdown 字段配色（保留 Crisp Slate 常量蓝 #7cc4fa 且叠加 DIM）。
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

#[test]
fn usage_card_renders_on_shell_and_report_messages_and_has_history() {
    let mut shell_msg = message("user", "complete", Vec::new());
    shell_msg.id = "shell-usage-1".into();
    shell_msg.kind = "user_shell".into();
    shell_msg.shell = Some(crate::app::state::UserShellView {
        command: "cargo check".into(),
        cwd: "/tmp/ws".into(),
        shell: "/bin/zsh".into(),
        state: crate::app::state::ProcessStateView::Exited { code: Some(0) },
        exit_code: Some(0),
        duration_ms: Some(120),
        output: "ok".into(),
        output_start: 0,
        output_end: 2,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: None,
        revision: 1,
        backgrounded: false,
    });
    let mut lx_shell = lx_with(vec![shell_msg.clone()]);
    lx_shell.usage_cards.entries.insert(
        shell_msg.id.clone(),
        MessageUsageCardView {
            id: "usage-shell".into(),
            message_id: shell_msg.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 0,
            end_sequence: 0,
            created_at_ms: 1_700_000_000_000,
        },
    );

    let area = Rect::new(0, 0, 100, 40);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx_shell, 0);
    let rendered = rows_text(&buf, area).join("\n");
    assert!(rendered.contains("You run command"), "{rendered}");
    assert!(rendered.contains("◆ Usage"), "{rendered}");

    // 仅存在 reports（非旧版 wait 残留）的消息下挂接 usage_cards 也应渲染。
    let mut report_msg = message("user", "complete", Vec::new());
    report_msg.id = "report-usage-1".into();
    report_msg.turn_index = 0;
    report_msg
        .reports
        .push(crate::app::state::SubagentReportView {
            agent_id: "sub-1".into(),
            nickname: None,
            title: "sub report".into(),
            role: crate::chat::agent::AgentRole::Explorer,
            status: "completed".into(),
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: Some(100),
            body: "done".into(),
            output_truncated: false,
            delivered_at_ms: 1,
        });
    let mut assistant_msg = message("assistant", "complete", vec![text_part("ack")]);
    assistant_msg.id = "asst-usage-1".into();
    assistant_msg.turn_index = 0;
    let mut lx_report = lx_with(vec![report_msg.clone(), assistant_msg]);
    lx_report.usage_cards.entries.insert(
        report_msg.id.clone(),
        MessageUsageCardView {
            id: "usage-report".into(),
            message_id: report_msg.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 0,
            end_sequence: 0,
            created_at_ms: 1_700_000_000_000,
        },
    );
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx_report, 0);
    let rendered_report = rows_text(&buf, area).join("\n");
    assert!(rendered_report.contains("◆ Usage"), "{rendered_report}");

    // 即使 messages 为空，只要 usage_cards 非空，`HistorySource::has_history` 也返回 true。
    let mut lx_only_usage = Lx::new();
    lx_only_usage.usage_cards.entries.insert(
        "orphan".into(),
        MessageUsageCardView {
            id: "usage-orphan".into(),
            message_id: "orphan".into(),
            snapshot: build_snapshot(false),
            end_turn: 0,
            end_sequence: 0,
            created_at_ms: 1_700_000_000_000,
        },
    );
    assert!(has_history(&lx_only_usage));
}

#[test]
fn press_content_hit_toggles_usage_card_on_borders_headings_and_hints_while_preserving_table_cells()
{
    use crate::app::selection::SelectionUnit;
    use crate::app::state::CardTarget;
    use crossterm::event::KeyModifiers;

    let area = Rect::new(0, 0, 110, 60);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-usage-click".into();
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-click".into(),
            message_id: m.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );

    let mut pane_cache = cache();
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render(area, &mut buf, &lx, true, None, &mut pane_cache);
    let lines = rows_text(&buf, area);

    // 1. 折叠态：点击标题（└─ By Model）、表格水平边框（┌ / ├）与 `… N more lines` 均返回 CardTarget::Usage。
    let heading_y = lines
        .iter()
        .position(|line| line.contains("└─ By Model"))
        .expect("heading row") as u16;
    let heading_x = lines[usize::from(heading_y)]
        .find("By Model")
        .expect("heading x") as u16;
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            heading_x,
            heading_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        Some(CardTarget::Usage {
            message_id: m.id.clone(),
        })
    );

    let top_border_y = lines
        .iter()
        .position(|line| line.contains('┌'))
        .expect("top border row") as u16;
    let border_x = lines[usize::from(top_border_y)]
        .chars()
        .position(|ch| ch == '─')
        .expect("border x") as u16;
    assert!(
        !crate::ui::main_content::lx::is_table_cell_at(
            area,
            &lx,
            (i32::from(top_border_y), border_x),
            &mut pane_cache,
        ),
        "表格水平边框行不是单元格"
    );
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            border_x,
            top_border_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        Some(CardTarget::Usage {
            message_id: m.id.clone(),
        }),
        "折叠态点击表格顶部边框必须命中 CardTarget::Usage"
    );

    let mid_border_y = lines
        .iter()
        .position(|line| line.contains('├') && line.contains('┼'))
        .expect("mid border row") as u16;
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            border_x,
            mid_border_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        Some(CardTarget::Usage {
            message_id: m.id.clone(),
        }),
        "折叠态点击表格中部分割边框必须命中 CardTarget::Usage"
    );

    let hint_y = lines
        .iter()
        .position(|line| line.contains("more lines"))
        .expect("more hint row") as u16;
    let hint_x = lines[usize::from(hint_y)]
        .find("more lines")
        .expect("hint x") as u16;
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            hint_x,
            hint_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        Some(CardTarget::Usage {
            message_id: m.id.clone(),
        }),
        "折叠态点击 … N more lines 提示必须命中 CardTarget::Usage"
    );

    // 表格表头/数据单元格行保留双击选词能力（press_content_hit 返回 None）。
    let header_y = lines
        .iter()
        .position(|line| line.contains("│ Model"))
        .expect("table header row") as u16;
    let header_x = lines[usize::from(header_y)].find("Model").expect("Model x") as u16;
    assert!(crate::ui::main_content::lx::is_table_cell_at(
        area,
        &lx,
        (i32::from(header_y), header_x),
        &mut pane_cache,
    ));
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            header_x,
            header_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        None,
        "表头单元格行应放行选区与双击选词"
    );
    let data_y = lines
        .iter()
        .position(|line| line.contains("claude-sonnet-4"))
        .expect("table data row") as u16;
    let data_x = lines[usize::from(data_y)].find("sonnet").expect("sonnet x") as u16;
    let word_range = crate::ui::main_content::lx::unit_cell_range(
        area,
        &lx,
        (i32::from(data_y), data_x),
        SelectionUnit::Word,
        &mut pane_cache,
    );
    assert_eq!(
        crate::ui::main_content::lx::copy_text(area, &lx, word_range, &mut pane_cache),
        "sonnet"
    );

    // 2. 切换为展开态后重新渲染，点击后面表格的边框/标题仍触发 CardTarget::Usage 收起。
    assert!(lx.chat.toggle_section(&m.id, "usage", CardSection::Body));
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render(area, &mut buf, &lx, true, None, &mut pane_cache);
    let expanded_lines = rows_text(&buf, area);

    let bottom_border_y = expanded_lines
        .iter()
        .rposition(|line| line.contains('└') && line.contains('┴'))
        .expect("last table bottom border") as u16;
    let bottom_x = expanded_lines[usize::from(bottom_border_y)]
        .chars()
        .position(|ch| ch == '─')
        .expect("bottom border x") as u16;
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            bottom_x,
            bottom_border_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        Some(CardTarget::Usage {
            message_id: m.id.clone(),
        }),
        "展开态点击表格底部边框必须命中 CardTarget::Usage 以折叠收起"
    );

    let scope_heading_y = expanded_lines
        .iter()
        .position(|line| line.contains("By Scope"))
        .expect("By Scope heading") as u16;
    let scope_x = expanded_lines[usize::from(scope_heading_y)]
        .find("By Scope")
        .expect("By Scope x") as u16;
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            scope_x,
            scope_heading_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        Some(CardTarget::Usage {
            message_id: m.id.clone(),
        }),
        "展开态点击后续子表标题必须命中 CardTarget::Usage"
    );

    // 行尾空白与表间空行不触发误折叠。
    assert_eq!(
        crate::ui::main_content::lx::press_content_hit(
            area,
            &lx,
            area.width.saturating_sub(2),
            bottom_border_y,
            KeyModifiers::NONE,
            &mut pane_cache,
        )
        .and_then(|(_, _, card)| card),
        None
    );
}

#[test]
fn external_idle_interrupted_and_empty_status_fallback_render_cleanly() {
    let area = Rect::new(0, 0, 120, 60);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-ext-statuses".into();
    let mut snap = build_snapshot(true);
    snap.external = ExternalUsageSummary {
        total_runs: 3,
        idle: 1,
        interrupted: 1,
        by_provider: vec![
            ExternalProviderRow {
                provider: "claude".into(),
                total: 2,
                idle: 1,
                interrupted: 1,
                duration_ms: 4_000,
                ..ExternalProviderRow::default()
            },
            ExternalProviderRow {
                provider: "mystery".into(),
                total: 1,
                duration_ms: 1_000,
                ..ExternalProviderRow::default()
            },
        ],
        ..ExternalUsageSummary::default()
    };
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-ext".into(),
            message_id: m.id.clone(),
            snapshot: snap,
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );
    assert!(lx.chat.toggle_section(&m.id, "usage", CardSection::Body));

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let rendered = rows_text(&buf, area).join("\n");
    assert!(rendered.contains("1 idle, 1 interrupted"), "{rendered}");
    assert!(rendered.contains("External (mystery)"), "{rendered}");
    assert!(
        rendered.contains("│ - "),
        "无明细状态时必须兜底 `-`: {rendered}"
    );
}

#[test]
fn rewind_selection_highlights_only_the_targeted_card_kind() {
    use crate::app::state::lx::MessageRecapView;
    use crate::app::state::{RewindTarget, RewindTargetKind};
    use crate::tiling::PaneId;

    let area = Rect::new(0, 0, 90, 40);
    let mut user_msg = message("user", "complete", vec![text_part("user prompt")]);
    user_msg.id = "m-both".into();
    let mut lx = lx_with(vec![user_msg.clone()]);
    lx.recap.entries.insert(
        user_msg.id.clone(),
        MessageRecapView {
            id: "recap-1".into(),
            summary: "recap summary".into(),
            next_action: "".into(),
            model_label: "M".into(),
            end_turn: 0,
            end_sequence: 0,
            created_at_ms: 1_000,
        },
    );
    lx.usage_cards.entries.insert(
        user_msg.id.clone(),
        MessageUsageCardView {
            id: "usage-1".into(),
            message_id: user_msg.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 0,
            end_sequence: 0,
            created_at_ms: 2_000,
        },
    );

    // 选中 RewindTargetKind::Usage 时，只有 `◆ Usage` 卡片高亮，`user prompt` 与 `◆ Recap` 不高亮。
    lx.rewind.selected = Some(RewindTarget {
        session_id: "s".into(),
        user_message_id: user_msg.id.clone(),
        expected_revision: 1,
        pane: PaneId::from_raw_for_test(1),
        input_at_open: String::new(),
        user_text: String::new(),
        kind: RewindTargetKind::Usage,
    });
    let mut buf = Buffer::empty(area);
    let mut pane_cache = cache();
    crate::ui::main_content::lx::render(area, &mut buf, &lx, true, None, &mut pane_cache);
    let lines = rows_text(&buf, area);
    let target_bg = crate::ui::style::chat_user_target_bg().bg;

    let user_row = lines
        .iter()
        .position(|line| line.contains("user prompt"))
        .expect("user row") as u16;
    let recap_row = lines
        .iter()
        .position(|line| line.contains("◆ Recap"))
        .expect("recap row") as u16;
    let usage_row = lines
        .iter()
        .position(|line| line.contains("◆ Usage"))
        .expect("usage row") as u16;

    let user_x = (0..area.width)
        .find(|&x| buf[(x, user_row)].symbol() == "u")
        .expect("user cell");
    let recap_x = (0..area.width)
        .find(|&x| buf[(x, recap_row)].symbol() == "◆")
        .expect("recap cell");
    let usage_x = (0..area.width)
        .find(|&x| buf[(x, usage_row)].symbol() == "◆")
        .expect("usage cell");

    assert_ne!(
        buf[(user_x, user_row)].bg,
        target_bg.expect("target bg"),
        "选中 Usage 时不得高亮同 ID 的用户气泡"
    );
    assert_ne!(
        buf[(recap_x, recap_row)].bg,
        target_bg.expect("target bg"),
        "选中 Usage 时不得高亮同 ID 的 Recap 卡"
    );
    assert_eq!(
        buf[(usage_x, usage_row)].bg,
        target_bg.expect("target bg"),
        "选中 Usage 时必须高亮 Usage 卡"
    );
}

#[test]
fn usage_card_cache_invalidates_when_cost_context_or_details_change() {
    let area = Rect::new(0, 0, 110, 60);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-cache".into();
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-same-id".into(),
            message_id: m.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );
    let mut pane_cache = cache();
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render(area, &mut buf, &lx, true, None, &mut pane_cache);
    let initial_builds = pane_cache.builds();

    // 保持 id/created_at_ms/turns/requests/total_tokens 不变，仅改花费与失败工具数。
    let card = lx.usage_cards.entries.get_mut(&m.id).expect("card");
    card.snapshot.total.total_cost_usd = Some(0.99);
    card.snapshot.failed_tool_calls = 4;
    let mut buf2 = Buffer::empty(area);
    crate::ui::main_content::lx::render(area, &mut buf2, &lx, true, None, &mut pane_cache);
    assert!(
        pane_cache.builds() > initial_builds,
        "仅花费/失败工具数变更时必须使渲染缓存失效"
    );
    let rendered = rows_text(&buf2, area).join("\n");
    assert!(rendered.contains("$0.9900"), "{rendered}");
    assert!(rendered.contains("4 failed"), "{rendered}");
}

#[test]
fn narrow_pane_renders_borderless_list_and_rounds_context_like_status_bar() {
    // area.width = 24 -> 扣 1 列滚动条 = 23，再扣 TREE_COLS(5) -> inner_width = 18 < 21。
    let area = Rect::new(0, 0, 24, 60);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-narrow".into();
    let mut snap = build_snapshot(true);
    // 258.7k / 1M -> 25.87% 四舍五入为 26%（与 status.rs 一致）。
    snap.context_tokens = Some(258_700);
    snap.context_limit = Some(1_000_000);
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-narrow".into(),
            message_id: m.id.clone(),
            snapshot: snap,
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );
    assert!(lx.chat.toggle_section(&m.id, "usage", CardSection::Body));

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let rendered = rows_text(&buf, area).join("\n");
    assert!(
        rendered.contains("26%"),
        "Context 百分比应四舍五入: {rendered}"
    );
    for ch in ['┌', '┐', '┘', '┬', '┼', '┴'] {
        assert!(
            !rendered.contains(ch),
            "窄窗格不得绘制会撕裂的表格边框 {ch}: {rendered}"
        );
    }
    assert!(rendered.contains("By Model"), "{rendered}");

    // context_tokens == 0 时隐藏 Context 段（与 status.rs 一致）。
    let wide = Rect::new(0, 0, 110, 30);
    let mut zero_ctx = build_snapshot(false);
    zero_ctx.context_tokens = Some(0);
    zero_ctx.context_limit = Some(1_000_000);
    lx.usage_cards
        .entries
        .get_mut(&m.id)
        .expect("card")
        .snapshot = zero_ctx;
    let mut wide_buf = Buffer::empty(wide);
    crate::ui::main_content::lx::render_history_for_test(wide, &mut wide_buf, &lx, 0);
    let wide_rendered = rows_text(&wide_buf, wide).join("\n");
    assert!(
        !wide_rendered.contains("Context"),
        "context_tokens == 0 时应隐藏 Context: {wide_rendered}"
    );
}

#[test]
fn pipe_and_backtick_in_provider_model_and_tool_names_render_without_breaking_tables() {
    let area = Rect::new(0, 0, 120, 60);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-escape".into();
    let mut snap = build_snapshot(true);
    snap.by_model[0].label = "mod|a`b".into();
    snap.top_tools[0].name = "tool|x`y".into();
    snap.external.by_provider[0].provider = "prov|1`2".into();
    let mut lx = lx_with(vec![m.clone()]);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-esc".into(),
            message_id: m.id.clone(),
            snapshot: snap,
            end_turn: 2,
            end_sequence: 1,
            created_at_ms: 1_700_000_000_000,
        },
    );
    assert!(lx.chat.toggle_section(&m.id, "usage", CardSection::Body));

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let rendered = rows_text(&buf, area).join("\n");
    assert!(rendered.contains("mod|a`b"), "{rendered}");
    assert!(rendered.contains("tool|x`y"), "{rendered}");
    assert!(rendered.contains("External (prov|1`2)"), "{rendered}");
    assert!(rendered.contains("prov|1'2 1"), "{rendered}");

    // 验证 markdown_render 直接解析带 `\|` 转义的表格单元格。
    let parsed = crate::ui::markdown_render::render_wrapped(
        "| Col1 | Col2 |\n| --- | --- |\n| a\\|b | c\\| |",
        40,
    );
    let joined: String = parsed
        .iter()
        .map(crate::ui::markdown_render::MdLine::text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("a|b"), "{joined}");
    assert!(joined.contains("c|"), "{joined}");
}

#[test]
fn usage_header_shows_time_without_duplicate_cost_and_keeps_neutral_connectors() {
    let area = Rect::new(0, 0, 110, 30);
    let mut m = message("assistant", "complete", vec![text_part("done")]);
    m.id = "msg-usage-hdr".into();
    let mut lx = lx_with(vec![m.clone()]);
    let created_at_ms = 1_700_000_000_000;
    let time_label = crate::platform::local_time_label(created_at_ms);
    lx.usage_cards.entries.insert(
        m.id.clone(),
        MessageUsageCardView {
            id: "usage-hdr".into(),
            message_id: m.id.clone(),
            snapshot: build_snapshot(false),
            end_turn: 2,
            end_sequence: 1,
            created_at_ms,
        },
    );

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let lines = rows_text(&buf, area);
    let header_y = lines
        .iter()
        .position(|line| line.starts_with("◆ Usage"))
        .expect("usage header") as u16;
    let header_line = &lines[usize::from(header_y)];
    assert_eq!(
        header_line,
        &format!("◆ Usage · {time_label}"),
        "header must only show `◆ Usage · HH:MM` without duplicate cost: {header_line:?}"
    );
    assert!(
        !header_line.contains('$') && !header_line.contains("unpriced"),
        "header must not repeat cost: {header_line:?}"
    );

    // `◆ Usage` uses chat_system_event() (softened H1 teal #5ca8cc, BOLD); ` · HH:MM` uses muted().
    assert_eq!(buf[(0, header_y)].fg, Color::Rgb(0x5c, 0xa8, 0xcc));
    assert!(buf[(0, header_y)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(2, header_y)].fg, Color::Rgb(0x5c, 0xa8, 0xcc));
    let dot_x = u16::try_from(unicode_width::UnicodeWidthStr::width(
        &header_line[..header_line.find('·').expect("separator dot")],
    ))
    .expect("dot col");
    assert_eq!(buf[(dot_x, header_y)].fg, Color::Reset);
    assert!(buf[(dot_x, header_y)].modifier.contains(Modifier::DIM));

    // Connectors `├─`, `│`, `└─` remain neutral `chat_notice_connector()`, and cost lives in `├─`.
    let branch_y = lines
        .iter()
        .position(|line| line.starts_with("  ├─ Session"))
        .expect("branch row") as u16;
    let leaf_y = lines
        .iter()
        .position(|line| line.starts_with("  └─ By Model"))
        .expect("leaf row") as u16;
    for y in [branch_y, leaf_y] {
        assert_eq!(buf[(2, y)].fg, Color::Reset);
        assert!(
            buf[(2, y)]
                .modifier
                .contains(style::chat_notice_connector().add_modifier)
        );
    }
    let joined = lines.join("\n");
    assert!(joined.contains("Cost $0.4218"), "{joined}");
}

//! 模型切换提示条目（`◆ Model switched`）：树体详情、折叠/展开、连续 `xN` 合并、压暗 Markdown 样式与按 sequence 交错。

use super::*;

fn switch_view(
    sequence: i64,
    from_label: &str,
    to_provider: &str,
    to_model: &str,
    to_variant: Option<&str>,
    to_label: &str,
) -> crate::app::state::ModelSwitchNoticeView {
    crate::app::state::ModelSwitchNoticeView {
        id: format!("msw-{sequence}"),
        sequence,
        after_user_sequence: None,
        from_provider: Some("anthropic".into()),
        from_model: Some("claude-sonnet-4".into()),
        from_variant: Some("high".into()),
        to_provider: to_provider.into(),
        to_model: to_model.into(),
        to_variant: to_variant.map(str::to_string),
        from_label: Some(from_label.into()),
        to_label: to_label.into(),
        updated_sources: vec!["core/model".into(), "core/agents_md".into()],
        injected_prompt: "# Your Model\n- Name: `DeepSeek V4.1 Flash`\n- Provider ID: 9router"
            .into(),
        created_at_ms: 1_700_000_640_000,
    }
}

/// 读取网格整段文本（逐行，保留行首缩进）。
fn rows_text(grid: &Grid, area: Rect) -> Vec<String> {
    (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect()
}

#[test]
fn model_switch_keeps_meta_and_folds_prompt() {
    let mut lx = Lx::new();
    let mut notice = switch_view(
        2,
        "Claude Sonnet 4 (high)",
        "9router",
        "deepseek-v4.1-flash",
        Some("max"),
        "DeepSeek V4.1 Flash",
    );
    notice.injected_prompt =
        "# Your Model\n- Name: `DeepSeek V4.1 Flash`\n- Provider ID: 9router\n- Line four\n- Line five\n- Line six"
            .into();
    lx.model_switch.replace(vec![notice]);
    let area = Rect::new(0, 0, 130, 20);
    let folded_layout = layout(area, &lx, &mut cache());
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, folded_layout.total_rows);
    // 标题 + 单行跃迁元信息 + 提示词预览 2 行 + 剩余行数 + 呼吸行。
    assert_eq!(folded_layout.total_rows, 6);
    let hit = folded_layout
        .cards
        .first()
        .cloned()
        .expect("提示词超出折叠预算时必须登记点击面");
    assert!(hit.clickable);
    assert_eq!(
        hit.card.y,
        area.y + 2,
        "点击面必须从提示词首行开始（标题+单行元信息之后），不是整卡"
    );
    assert_eq!(hit.card.height, 3, "点击面覆盖预览 2 行 + 折叠提示行");

    let time_label = crate::platform::local_time_label(1_700_000_640_000);
    let folded_text: String = rows_text(&grid, area).join("\n");
    assert!(
        folded_text.contains(&format!("◆ Model switched · {time_label}")),
        "{folded_text}"
    );
    assert!(
        !folded_text.contains("model: ") && !folded_text.contains("instructions: "),
        "不再重复渲染 model:/instructions: 行：{folded_text}"
    );
    assert!(
        folded_text.contains(
            "  ├─ Claude Sonnet 4 (high) → DeepSeek V4.1 Flash (max) (core/model, core/agents_md)"
        ),
        "合并后的单行跃迁元信息默认可见：{folded_text}"
    );
    assert!(
        folded_text.contains("  └─ Your Model"),
        "提示词预览由 `└─` 收口：{folded_text}"
    );
    assert!(
        folded_text.contains("… 4 more lines"),
        "折叠提示给出隐藏行数：{folded_text}"
    );
    assert!(
        !folded_text.contains("Line six"),
        "折叠态不绘制预算之外的正文：{folded_text}"
    );
    assert_eq!(grid.cell(0, area.y).style, style::chat_system_event());
    let dot_x = "◆ Model switched".chars().count() as u16 + 1;
    assert_eq!(grid.cell(dot_x, area.y).style, style::muted());

    // 点击/切换展开后铺开全部提示词
    assert!(lx.model_switch.toggle("msw-2"));
    let expanded_layout = layout(area, &lx, &mut cache());
    let mut grid2 = Grid::new(area);
    let drawn2 = render(&mut grid2, area, &lx, 0, &mut cache());
    assert_eq!(drawn2, expanded_layout.total_rows);
    assert!(expanded_layout.total_rows > folded_layout.total_rows);

    let expanded = rows_text(&grid2, area);
    let expanded_text = expanded.join("\n");
    assert!(
        expanded_text.contains(
            "Claude Sonnet 4 (high) → DeepSeek V4.1 Flash (max) (core/model, core/agents_md)"
        ),
        "{expanded_text}"
    );
    assert!(expanded_text.contains("Line six"), "{expanded_text}");
    assert!(
        !expanded_text.contains("more lines"),
        "展开后不再出现折叠提示：{expanded_text}"
    );

    // 跃迁链是元信息（`├─`），提示词正文才是可折叠内容（`└─`）
    let transition_row = expanded
        .iter()
        .position(|line| line.contains("Claude Sonnet 4 (high) → DeepSeek V4.1 Flash (max)"))
        .expect("transition row");
    assert!(
        expanded[transition_row].starts_with(text::agent::TREE_BRANCH),
        "跃迁链必须常显且带 `├─` 前缀：{:?}",
        expanded[transition_row]
    );
    assert_eq!(
        grid2.cell(area.x, area.y + transition_row as u16).style,
        style::chat_notice_connector(),
        "连接符使用 chat_notice_connector 样式"
    );
    let prompt_row = expanded
        .iter()
        .position(|line| line.contains("Your Model"))
        .expect("prompt row");
    assert!(
        expanded[prompt_row].starts_with("  └─ Your Model"),
        "提示词正文由 `└─` 收口：{:?}",
        expanded[prompt_row]
    );

    // 验证展开正文采用思考块同款的压暗 Markdown 样式（`inline_code` 叠加 `style::muted()`）
    let code_row = (area.y..area.bottom())
        .find(|&y| {
            let line: String = (area.x..area.right())
                .map(|x| grid2.cell(x, y).ch)
                .collect();
            line.contains("DeepSeek V4.1 Flash") && line.contains("Name:")
        })
        .expect("markdown inline code row");
    let has_muted_inline_code = (area.x..area.right()).any(|x| {
        grid2.cell(x, code_row).style == style::md_read_inline_code().patch(style::muted())
    });
    assert!(
        has_muted_inline_code,
        "展开内容中的反引号代码必须使用 md_read_inline_code().patch(style::muted())"
    );
}

/// 展开态：跃迁链常显为 `├─`，注入提示词由 `└─` 收口，续行缩进 5 列并保持压暗。
#[test]
fn expanded_renders_prompt_tree_and_indented_muted_markdown() {
    let mut lx = Lx::new();
    let mut notice = switch_view(
        2,
        "Claude Sonnet 4 (high)",
        "9router",
        "deepseek-v4.1-flash",
        Some("max"),
        "DeepSeek V4.1 Flash",
    );
    notice.injected_prompt =
        "# Your Model\n- Provider ID: 9router-with-a-long-provider-identifier-to-wrap".into();
    lx.model_switch.replace(vec![notice]);
    assert!(lx.model_switch.toggle("msw-2"));

    let area = Rect::new(0, 0, 40, 20);
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, layout(area, &lx, &mut cache()).total_rows);

    let lines = rows_text(&grid, area);
    let transition_row = lines
        .iter()
        .position(|line| line.contains("Claude Sonnet 4 (high) →"))
        .expect("transition row");
    assert!(
        lines[transition_row].starts_with(text::agent::TREE_BRANCH),
        "跃迁链常显且带 `├─` 前缀：{:?}",
        lines[transition_row]
    );
    let body_start = lines
        .iter()
        .position(|line| line.starts_with(text::agent::TREE_LEAF))
        .expect("tree leaf row");
    assert!(
        lines[body_start].starts_with("  └─ Your Model"),
        "提示词首行由 `└─` 收口：{:?}",
        lines[body_start]
    );
    assert_eq!(
        grid.cell(2, area.y + body_start as u16).style,
        style::chat_notice_connector(),
        "`└─` 使用连接符样式"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains(text::agent::TREE_LEAF))
            .count(),
        1,
        "`└─` 只在最后一个节点出现一次：{lines:?}"
    );

    // 提示词正文（含软折行续行）统一从第 5 列起，且保持 `style::muted()` 压暗
    let body_rows: Vec<(usize, &String)> = lines
        .iter()
        .enumerate()
        .skip(body_start + 1)
        .filter(|(_, line)| !line.trim().is_empty())
        .collect();
    assert!(!body_rows.is_empty(), "展开态必须有正文行：{lines:?}");
    for (row, line) in body_rows {
        assert!(
            line.starts_with(text::agent::TREE_PAD),
            "提示词续行必须缩进 5 列：{line:?}"
        );
        assert!(
            grid.cell(5, area.y + row as u16)
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::DIM),
            "提示词正文从第 5 列起必须保持压暗：{line:?}"
        );
    }
}

/// 非末节点折行时续行保留 `│` 树干，末节点用等宽空白收口。
#[test]
fn wrapped_system_detail_keeps_tree_bar() {
    let mut lx = Lx::new();
    let mut notice = switch_view(
        2,
        "Claude Sonnet 4 (high)",
        "9router",
        "deepseek-v4.1-flash",
        Some("max"),
        "DeepSeek V4.1 Flash with a very long display name",
    );
    notice.updated_sources = vec!["core/model".into()];
    lx.model_switch.replace(vec![notice]);

    let area = Rect::new(0, 0, 40, 14);
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, layout(area, &lx, &mut cache()).total_rows);

    let lines = rows_text(&grid, area);
    let branch = lines
        .iter()
        .position(|line| line.starts_with(text::agent::TREE_BRANCH))
        .expect("branch row");
    let next = lines[branch + 1..]
        .iter()
        .position(|line| {
            line.starts_with(text::agent::TREE_BRANCH) || line.starts_with(text::agent::TREE_LEAF)
        })
        .map(|offset| branch + 1 + offset)
        .expect("next node");
    assert!(next > branch + 1, "首个节点必须折行：{lines:?}");
    for line in &lines[branch + 1..next] {
        assert!(
            line.starts_with(text::agent::TREE_BAR),
            "非末节点续行必须保留 `│` 树干：{line:?}"
        );
    }
}

/// 连续切换合并为 `xN`：追加切换不重置展开态，描述行汇总全部指令源，
/// 展开首行保留完整跃迁链（`A -> B -> A`，不退化）。
#[test]
fn consecutive_switches_merge_into_xn_and_keep_expanded_and_chain() {
    let mut lx = Lx::new();
    let first = switch_view(
        2,
        "Claude Sonnet 4 (high)",
        "openai",
        "gpt-5",
        Some("medium"),
        "GPT-5",
    );
    lx.model_switch.replace(vec![first.clone()]);
    assert!(lx.model_switch.toggle("msw-2"), "先展开首条切换");

    // 第二次切换回原模型（A -> B -> A），并追加到同一合并区间
    let mut second = switch_view(
        3,
        "GPT-5 (medium)",
        "anthropic",
        "claude-sonnet-4",
        Some("high"),
        "Claude Sonnet 4",
    );
    second.updated_sources = vec!["core/reasoning_effort".into()];
    lx.model_switch.replace(vec![first, second]);
    assert!(
        lx.model_switch.is_range_expanded(&lx.model_switch.switches),
        "追加连续切换后卡片必须保持展开"
    );

    let area = Rect::new(0, 0, 140, 16);
    let snapshot_layout = layout(area, &lx, &mut cache());
    assert_eq!(
        snapshot_layout.cards.first().map(|card| card.kind.clone()),
        Some(CardKind::ModelSwitch {
            switch_id: "msw-2".into(),
            expanded: true,
        }),
        "合并卡片锚定区间首条 id 并保持展开"
    );
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, snapshot_layout.total_rows);

    let text = rows_text(&grid, area).join("\n");
    assert!(
        text.contains("Model switched") && !text.contains("Model switched x"),
        "连续切换合并标题不带 xN：{text}"
    );
    assert!(
        text.contains(
            "Claude Sonnet 4 (high) → Claude Sonnet 4 (high) (core/model, core/agents_md, core/reasoning_effort)"
        ),
        "回环切换保留卡片并显示首尾单跳 a → a 及合并指令源：{text}"
    );
    assert!(
        !text.contains("GPT-5 (medium)"),
        "不再拼接中间节点 GPT-5：{text}"
    );

    // 再点一次（卡片锚定首条 id）收起整个区间
    assert!(lx.model_switch.toggle("msw-2"));
    assert!(
        !lx.model_switch.is_range_expanded(&lx.model_switch.switches),
        "点击合并卡片必须收起整个区间"
    );
}

#[test]
fn consecutive_model_switches_coalesce_into_x_count() {
    let mut lx = Lx::new();
    let sw1 = switch_view(
        2,
        "Claude Sonnet 4 (high)",
        "openai",
        "gpt-5",
        Some("medium"),
        "GPT-5",
    );
    let sw2 = switch_view(
        3,
        "GPT-5 (medium)",
        "9router",
        "deepseek-v4.1-flash",
        Some("max"),
        "DeepSeek V4.1 Flash",
    );
    lx.model_switch.replace(vec![sw1, sw2]);
    assert!(lx.model_switch.toggle("msw-3"));

    let area = Rect::new(0, 0, 120, 16);
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, layout(area, &lx, &mut cache()).total_rows);

    let text = rows_text(&grid, area).join("\n");
    assert!(
        text.contains("Model switched") && !text.contains("Model switched x"),
        "连续切换合并标题不带 xN：{text}"
    );
    assert!(
        text.contains(
            "Claude Sonnet 4 (high) → DeepSeek V4.1 Flash (max) (core/model, core/agents_md)"
        ),
        "合并后首行应只显示首尾单跳：{text}"
    );
    assert!(
        !text.contains("GPT-5 (medium)"),
        "连续合并不再显示中间模型 GPT-5：{text}"
    );
}

/// 折叠态也展示提示词预览：正文变化必须让已缓存的卡片失效。
#[test]
fn prompt_change_invalidates_cached_collapsed_preview() {
    let mut lx = Lx::new();
    let mut notice = switch_view(
        2,
        "Claude Sonnet 4 (high)",
        "9router",
        "deepseek-v4.1-flash",
        Some("max"),
        "DeepSeek V4.1 Flash",
    );
    notice.injected_prompt = "First prompt\nline two\nline three".into();
    lx.model_switch.replace(vec![notice.clone()]);
    let area = Rect::new(0, 0, 80, 14);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let first = rows_text(&grid, area).join("\n");
    assert!(first.contains("First prompt"), "{first}");

    notice.injected_prompt = "Second prompt\nline two\nline three".into();
    lx.model_switch.replace(vec![notice]);
    let mut grid2 = Grid::new(area);
    render(&mut grid2, area, &lx, 0, &mut pane_cache);
    let second = rows_text(&grid2, area).join("\n");
    assert!(second.contains("Second prompt"), "{second}");
    assert!(!second.contains("First prompt"), "{second}");
}

/// 流中暂存 `PendingTurnAction::Model` 绝不污染历史时间线（未落地前不画 `◆ Model switched` 卡片）。
#[test]
fn pending_model_switch_does_not_render_card_in_history_timeline() {
    use crate::app::state::{PendingModelSwitch, PendingTurnAction};
    use crate::config::ai::ModelSelection;

    let mut lx = Lx::new();
    lx.pending_actions
        .push(PendingTurnAction::Model(PendingModelSwitch {
            from_selection: Some(ModelSelection {
                provider: "anthropic".into(),
                model: "claude-sonnet-4".into(),
                variant: Some("high".into()),
            }),
            from_label: Some("Claude Sonnet 4 (high)".into()),
            to_selection: ModelSelection {
                provider: "openai".into(),
                model: "gpt-5".into(),
                variant: Some("max".into()),
            },
            to_label: "GPT-5 (max)".into(),
        }));

    let area = Rect::new(0, 0, 100, 14);
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, 0, "仅存在 pending 时历史区不应绘制任何模型切换卡片");
    let text = rows_text(&grid, area).join("\n");
    assert!(!text.contains("Model switched"), "{text}");
}

#[test]
fn model_switch_variant_only_and_missing_from_render_cleanly() {
    let mut lx = Lx::new();
    let mut variant_only = switch_view(
        1,
        "GPT-5 (medium)",
        "openai",
        "gpt-5",
        Some("high"),
        "GPT-5",
    );
    variant_only.from_provider = Some("openai".into());
    variant_only.from_model = Some("gpt-5".into());
    variant_only.from_variant = Some("medium".into());
    variant_only.updated_sources.clear();
    variant_only.injected_prompt.clear();

    let mut missing_from = switch_view(2, "", "openai", "gpt-5", Some("high"), "GPT-5");
    missing_from.from_label = None;
    missing_from.from_provider = None;
    missing_from.from_model = None;
    missing_from.updated_sources.clear();
    missing_from.injected_prompt.clear();

    // Separate by placing a message between them so they render as two cards.
    let mut msg = message("assistant", "complete", vec![text_part("mid")]);
    msg.sequence = 1;
    variant_only.sequence = 0;
    missing_from.sequence = 2;
    lx.chat.messages.push(msg);
    lx.model_switch.replace(vec![variant_only, missing_from]);

    let area = Rect::new(0, 0, 100, 14);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text = rows_text(&grid, area).join("\n");
    assert!(
        text.contains("  └─ GPT-5 (medium) → GPT-5 (high)"),
        "{text}"
    );
    assert!(text.contains("  └─ → GPT-5 (high)"), "{text}");
    assert!(
        !text.contains("()"),
        "empty sources must not add (): {text}"
    );
    assert!(
        !text.contains("variant: ") && !text.contains("model: "),
        "{text}"
    );
    assert_eq!(grid.cell(0, area.y).style, style::chat_system_event());
    let dot_x = "◆ Model switched".chars().count() as u16 + 1;
    assert_eq!(grid.cell(dot_x, area.y).style, style::muted());
    assert_eq!(
        grid.cell(2, area.y + 1).style,
        style::chat_notice_connector()
    );
}

#[test]
fn anchored_model_context_update_renders_all_three_variants_without_xml_tags() {
    let mut u0 = message("user", "complete", vec![text_part("turn 1")]);
    u0.id = "u0".into();
    u0.sequence = 0;
    let mut u1 = message("user", "complete", vec![text_part("turn 2")]);
    u1.id = "u1".into();
    u1.sequence = 3;
    let mut u2 = message("user", "complete", vec![text_part("turn 3")]);
    u2.id = "u2".into();
    u2.sequence = 6;

    // 1) 仅切模型
    let mut model_only = switch_view(
        2,
        "Claude Sonnet 4",
        "openai",
        "gpt-5",
        Some("high"),
        "GPT-5",
    );
    model_only.id = "msw-m".into();
    model_only.after_user_sequence = Some(0);
    model_only.injected_prompt =
        "<system-update>\nModel switched cleanly.\n</system-update>".into();

    // 2) 仅切思考等级
    let mut reasoning_only =
        switch_view(5, "GPT-5 (low)", "openai", "gpt-5", Some("high"), "GPT-5");
    reasoning_only.id = "msw-r".into();
    reasoning_only.after_user_sequence = Some(3);
    reasoning_only.from_provider = Some("openai".into());
    reasoning_only.from_model = Some("gpt-5".into());
    reasoning_only.from_variant = Some("low".into());
    reasoning_only.injected_prompt = "Reasoning effort changed from low to high.".into();

    // 3) 同时切模型 + 思考等级
    let mut both = switch_view(
        8,
        "Claude Sonnet 4 (low)",
        "openai",
        "gpt-5",
        Some("high"),
        "GPT-5",
    );
    both.id = "msw-b".into();
    both.after_user_sequence = Some(6);
    both.from_variant = Some("low".into());
    both.injected_prompt = "<system-update>\nBoth changed.\n</system-update>".into();

    let mut lx = Lx::new();
    lx.chat.messages = vec![u0, u1, u2];
    lx.model_switch
        .replace(vec![model_only, reasoning_only, both]);

    let area = Rect::new(0, 0, 96, 32);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let collapsed = rows_text(&grid, area).join("\n");
    assert!(
        collapsed.contains("◆ Context update · Model")
            && collapsed.contains("└─ Claude Sonnet 4 -> GPT-5"),
        "仅切模型:\n{collapsed}"
    );
    assert!(
        collapsed.contains("◆ Context update · Reasoning") && collapsed.contains("└─ low -> high"),
        "仅切思考等级:\n{collapsed}"
    );
    assert!(
        collapsed.contains("└─ Claude Sonnet 4 (low) -> GPT-5 (high)"),
        "同时切模型+思考等级:\n{collapsed}"
    );
    assert_eq!(
        collapsed.matches("◆ Context update · Model").count(),
        2,
        "仅切模型与同时切模型+思考等级标题均为 Context update · Model:\n{collapsed}"
    );

    // 展开首张，验证 `prompt inject:` 与去 XML 标签。
    assert!(lx.model_switch.toggle("msw-m"));
    let mut grid_exp = Grid::new(area);
    render(&mut grid_exp, area, &lx, 0, &mut pane_cache);
    let expanded = rows_text(&grid_exp, area).join("\n");
    assert!(
        expanded.contains("├─ Claude Sonnet 4 -> GPT-5")
            && expanded.contains("└─ prompt inject:")
            && expanded.contains("Model switched cleanly."),
        "展开态应展示完整摘要与 prompt inject:\n{expanded}"
    );
    assert!(
        !expanded.contains("<system-update>") && !expanded.contains("</system-update>"),
        "展开态不得泄露 XML 标签:\n{expanded}"
    );
}

#[test]
fn history_signature_invalidates_when_anchored_model_switch_fields_change() {
    let mut u0 = message("user", "complete", vec![text_part("turn 1")]);
    u0.id = "u0".into();
    u0.sequence = 0;

    let mut sw = switch_view(2, "", "openai", "gpt-5", Some("high"), "GPT-5");
    sw.id = "msw-cache".into();
    sw.after_user_sequence = Some(0);
    sw.from_label = None;
    sw.from_provider = Some("anthropic".into());
    sw.from_model = Some("claude-sonnet-4".into());
    sw.from_variant = Some("low".into());
    sw.injected_prompt = "Model updated.".into();

    let mut lx = Lx::new();
    lx.chat.messages = vec![u0];
    lx.model_switch.replace(vec![sw]);

    let area = Rect::new(0, 0, 96, 16);
    let mut shared_cache = cache();
    let mut grid1 = Grid::new(area);
    render(&mut grid1, area, &lx, 0, &mut shared_cache);
    let first = rows_text(&grid1, area).join("\n");
    assert!(
        first.contains("claude-sonnet-4 (low) -> GPT-5 (high)"),
        "初始应显示 from_model + from_variant:\n{first}"
    );

    // 仅更新 from_variant 与 from_model，复用同一 shared_cache 验证外层签名与块指纹都失效。
    lx.model_switch.switches[0].from_model = Some("claude-opus-4".into());
    lx.model_switch.switches[0].from_variant = Some("medium".into());
    let mut grid2 = Grid::new(area);
    render(&mut grid2, area, &lx, 0, &mut shared_cache);
    let second = rows_text(&grid2, area).join("\n");
    assert!(
        second.contains("claude-opus-4 (medium) -> GPT-5 (high)"),
        "变更 from_model/from_variant 后必须触发缓存失效并刷新渲染:\n{second}"
    );
}

#[test]
fn strip_protocol_xml_tags_preserves_inline_text_and_fenced_code_blocks() {
    let mut u0 = message("user", "complete", vec![text_part("turn 1")]);
    u0.id = "u0".into();
    u0.sequence = 0;

    let mut sw = switch_view(
        2,
        "Claude Sonnet 4",
        "openai",
        "gpt-5",
        Some("high"),
        "GPT-5",
    );
    sw.id = "msw-xml".into();
    sw.after_user_sequence = Some(0);
    sw.injected_prompt = [
        "<system-update>",
        "<previews/>",
        "<system-update id=\"1\">inline kept</system-update>",
        "```xml",
        "<system-update>",
        "inside fence",
        "</system-update>",
        "```",
        "</system-update>",
    ]
    .join("\n");

    let mut lx = Lx::new();
    lx.chat.messages = vec![u0];
    lx.model_switch.replace(vec![sw]);
    assert!(lx.model_switch.toggle("msw-xml"));

    let area = Rect::new(0, 0, 96, 20);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text = rows_text(&grid, area).join("\n");
    assert!(
        !text.contains("<previews/>"),
        "自闭合协议标签应被剥离:\n{text}"
    );
    assert!(
        text.contains("inline kept"),
        "含正文的单行开闭标签不得整行误删:\n{text}"
    );
    assert!(
        text.contains("inside fence") && text.contains("<system-update>"),
        "Markdown 代码围栏内的示例标签必须保留:\n{text}"
    );
}

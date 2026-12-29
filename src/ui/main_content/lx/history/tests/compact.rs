//! compact 检查点条目：折叠/展开、与其他条目交错、窄宽换行。

use super::*;

fn checkpoint(sequence: i64, active: bool) -> crate::app::state::CompactNoticeView {
    crate::app::state::CompactNoticeView {
        id: format!("compact-{sequence}"),
        sequence,
        model_label: "gpt-5".into(),
        created_at_ms: 1_700_000_640_000,
        start_sequence: 0,
        end_sequence: sequence.saturating_sub(1),
        summary: "Condensed context for the earlier work.".into(),
        active,
        auto: false,
        report: false,
        kind: crate::app::state::CompactNoticeKind::Manual,
        header_meta: None,
        detail_meta: None,
        trim_anchor: None,
    }
}

/// 只有检查点时仍显示历史（不退回欢迎页）。
#[test]
fn compact_only_history_stays_on_history_view() {
    let mut lx = Lx::new();
    lx.compact.replace(vec![checkpoint(1, true)]);
    assert!(has_history(&lx));
    let area = Rect::new(0, 0, 60, 10);
    let view = view(area, &lx, &mut cache());
    assert!(view.total_rows > 0);
}

/// 折叠态：元信息常显，短摘要按预览行展示（未超出预算时不登记点击面）。
#[test]
fn compact_entry_folds_to_header_and_meta_rows() {
    let mut lx = Lx::new();
    lx.compact.replace(vec![checkpoint(1, true)]);
    let area = Rect::new(0, 0, 60, 10);
    let layout = layout(area, &lx, &mut cache());
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, layout.total_rows, "布局与渲染行数必须一致");
    // 标题 + 单行元信息 + 摘要（1 行未超预算）+ 末尾呼吸行。
    assert_eq!(
        layout.total_rows, 4,
        "折叠态只占标题+单行元信息+摘要+呼吸行"
    );
    assert!(layout.cards.is_empty(), "正文未超出折叠预算时不登记点击面");
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let time_label = crate::platform::local_time_label(1_700_000_640_000);
    assert!(
        text.contains(&format!("◆ Context compacted · {time_label}")),
        "{text}"
    );
    assert!(
        text.contains("  ├─ gpt-5 · covered sequence 0"),
        "模型与覆盖范围合并为单行 `├─`：{text}"
    );
    assert!(
        !text.contains("model: "),
        "不再重复渲染 model: 前缀或重复时间：{text}"
    );
    assert!(
        text.contains("  └─ Condensed context"),
        "摘要节点由 `└─` 收口：{text}"
    );
    assert_eq!(grid.cell(0, area.y).style, style::chat_system_event());
    let dot_x = "◆ Context compacted".chars().count() as u16 + 1;
    assert_eq!(grid.cell(dot_x, area.y).style, style::muted());
    assert_eq!(
        grid.cell(2, area.y + 1).style,
        style::chat_notice_connector()
    );
    assert_eq!(
        grid.cell(2, area.y + 2).style,
        style::chat_notice_connector()
    );
}

/// 长摘要折叠为预览 + 剩余行数；展开后铺开全部内容。
#[test]
fn compact_content_folds_to_preview_and_expands() {
    let mut lx = Lx::new();
    let mut notice = checkpoint(4, true);
    notice.summary = "Condensed line one.\nLine two.\nLine three.\nLine four.".into();
    lx.compact.replace(vec![notice]);
    let area = Rect::new(0, 0, 60, 20);
    let folded = layout(area, &lx, &mut cache()).total_rows;
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, folded, "折叠态布局与渲染行数必须一致");
    let hit = layout(area, &lx, &mut cache())
        .cards
        .first()
        .cloned()
        .expect("正文超出折叠预算时必须登记点击面");
    assert!(hit.clickable);
    assert_eq!(
        hit.card.y,
        area.y + 2,
        "点击面必须从正文首行开始（标题+单行元信息之后），不是整卡"
    );
    assert_eq!(hit.card.height, 3, "点击面覆盖预览 2 行 + 折叠提示行");
    let folded_text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(folded_text.contains("Condensed line one"), "{folded_text}");
    assert!(
        !folded_text.contains("Line four"),
        "折叠态不绘制预算之外的正文：{folded_text}"
    );
    assert!(
        folded_text.contains("… 2 more lines"),
        "折叠提示给出隐藏行数：{folded_text}"
    );

    lx.compact.toggle("compact-4");
    let expanded = layout(area, &lx, &mut cache()).total_rows;
    let mut grid2 = Grid::new(area);
    let drawn2 = render(&mut grid2, area, &lx, 0, &mut cache());
    assert_eq!(drawn2, expanded, "展开后仍必须一致");
    assert!(expanded > folded, "展开必须增加行数");
    let expanded_text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid2.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(expanded_text.contains("Line four"), "{expanded_text}");
    assert!(
        !expanded_text.contains("more lines"),
        "展开后不再出现折叠提示：{expanded_text}"
    );
}

/// 检查点与消息按 sequence 排序合并（不插在末尾）。
#[test]
fn compact_entry_is_interleaved_by_sequence() {
    let mut lx = lx_with(vec![message(
        "assistant",
        "complete",
        vec![text_part("after")],
    )]);
    lx.chat.messages[0].sequence = 5;
    lx.compact.replace(vec![checkpoint(2, true)]);
    let area = Rect::new(0, 0, 60, 16);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let compact_at = text.find("Context compacted").expect("compact title");
    let message_at = text.find("after").expect("message body");
    assert!(
        compact_at < message_at,
        "sequence 更小的检查点必须排在消息之前：{text}"
    );
}

/// 连续多个检查点各自独立（不合并成 xN）。
#[test]
fn consecutive_compacts_are_not_merged() {
    let mut lx = Lx::new();
    lx.compact
        .replace(vec![checkpoint(1, true), checkpoint(2, true)]);
    let area = Rect::new(0, 0, 60, 12);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        text.matches("Context compacted").count(),
        2,
        "每条检查点都需要独立展开：{text}"
    );
}

/// 已撤销的检查点保留在时间线上但明确标注。
#[test]
fn reverted_checkpoint_is_marked() {
    let mut lx = Lx::new();
    lx.compact.replace(vec![checkpoint(3, false)]);
    let area = Rect::new(0, 0, 60, 10);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("reverted"), "{text}");
}

/// 窄屏：compact 条目按内容宽度换行，布局与渲染行数仍必须一致。
#[test]
fn compact_entry_wraps_on_narrow_width() {
    let mut lx = Lx::new();
    let mut notice = checkpoint(4, true);
    notice.summary =
        "a long summary line that will certainly need to wrap on narrow screens".into();
    lx.compact.replace(vec![notice]);
    lx.compact.toggle("compact-4");
    for width in [16u16, 24, 40, 80] {
        let area = Rect::new(0, 0, width, 30);
        let layout = layout(area, &lx, &mut cache());
        let mut grid = Grid::new(area);
        let drawn = render(&mut grid, area, &lx, 0, &mut cache());
        assert_eq!(
            drawn, layout.total_rows,
            "宽度 {width} 下行数必须一致（换行不得导致滚动漂移）"
        );
        assert!(layout.total_rows > 3, "宽度 {width} 下展开条目应有内容");
    }
}

/// 折叠/展开切换后布局行数随之变化，且锚点由 `pin_lx_viewport` 之外的层处理。
#[test]
fn compact_fold_toggle_changes_row_count_consistently() {
    let mut lx = Lx::new();
    let mut notice = checkpoint(4, true);
    notice.summary = "One.\nTwo.\nThree.\nFour.".into();
    lx.compact.replace(vec![notice]);
    let area = Rect::new(0, 0, 50, 20);
    let folded = layout(area, &lx, &mut cache()).total_rows;
    lx.compact.toggle("compact-4");
    let expanded = layout(area, &lx, &mut cache()).total_rows;
    assert!(expanded > folded, "展开必须增加行数");
    let mut grid = Grid::new(area);
    assert_eq!(render(&mut grid, area, &lx, 0, &mut cache()), expanded);
}

#[test]
fn expanded_compact_summary_uses_muted_markdown_styles() {
    let mut lx = Lx::new();
    let mut notice = checkpoint(4, true);
    notice.summary = "Summary with `inline_code` token".into();
    lx.compact.replace(vec![notice]);
    lx.compact.toggle("compact-4");
    let area = Rect::new(0, 0, 60, 12);
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, layout(area, &lx, &mut cache()).total_rows);
    let summary_y = (area.y..area.bottom())
        .find(|&y| {
            let line: String = (area.x..area.right()).map(|x| grid.cell(x, y).ch).collect();
            line.contains("Summary with inline_code")
        })
        .expect("summary row");
    assert_eq!(
        grid.cell(5, summary_y).style,
        style::md_read_body().patch(style::muted())
    );
    assert_eq!(
        grid.cell(18, summary_y).style,
        style::md_read_inline_code().patch(style::muted())
    );
}

/// 正在执行的压缩请求在时间线末尾显示动态呼吸条目及耗时。
#[test]
fn running_compact_displays_breathing_glyph_and_elapsed() {
    let mut lx = Lx::new();
    lx.compact.start("compact-op-1".into(), 1_000);
    lx.compact.elapsed_ms = Some(3_200);
    assert!(has_history(&lx), "压缩进行中应当有可绘制历史");

    let area = Rect::new(0, 0, 60, 10);
    let layout = layout(area, &lx, &mut cache());
    // 运行条目 1 行 + 末尾呼吸位 1 行 = 2 行
    assert_eq!(layout.total_rows, 2, "运行中只占单行条目+呼吸行");

    // 相位 0（实心菱形）
    lx.chat.loading_frame = 0;
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut cache());
    assert_eq!(drawn, layout.total_rows);
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Compacting context..."), "{text}");
    assert!(text.contains('◆'), "相位 0 必须为实心菱形：{text}");
    assert!(text.contains("3s"), "耗时最小单位为秒：{text}");
    // 整行运行态（含 ` · 3s`）统一橙黄，不得退回暗灰。
    assert_eq!(grid.cell(0, area.y).style, style::chat_step_mark_alive());
    let label_x = "◆ Compacting context...".chars().count() as u16 - 1;
    assert_eq!(
        grid.cell(label_x, area.y).style,
        style::chat_step_label_alive()
    );
    let sec_x = "◆ Compacting context... · 3s".chars().count() as u16 - 1;
    assert_eq!(
        grid.cell(sec_x, area.y).style,
        style::chat_step_label_alive(),
        "耗时后缀必须同为橙黄，消除橙+灰split"
    );

    // 相位 4（呼吸到空心菱形）
    lx.chat.loading_frame = crate::ui::text::agent::STEP_BREATH_TICKS;
    let mut grid_hollow = Grid::new(area);
    render(&mut grid_hollow, area, &lx, 0, &mut cache());
    let text_hollow: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid_hollow.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text_hollow.contains('◇'),
        "呼吸相位必须为空心菱形：{text_hollow}"
    );
    assert_eq!(
        grid_hollow.cell(sec_x, area.y).style,
        style::chat_step_label_alive()
    );
}

/// 折叠态也展示覆盖范围：范围变化必须让已缓存的卡片失效。
#[test]
fn compact_range_change_invalidates_cached_card() {
    let mut lx = Lx::new();
    let mut notice = checkpoint(4, true);
    notice.start_sequence = 1;
    notice.end_sequence = 3;
    lx.compact.replace(vec![notice.clone()]);
    let area = Rect::new(0, 0, 60, 12);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let first: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(first.contains("covered sequence 1–3"), "{first}");

    notice.start_sequence = 5;
    notice.end_sequence = 9;
    lx.compact.replace(vec![notice]);
    let mut grid2 = Grid::new(area);
    render(&mut grid2, area, &lx, 0, &mut pane_cache);
    let second: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid2.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(second.contains("covered sequence 5–9"), "{second}");
    assert!(!second.contains("covered sequence 1–3"), "{second}");
}

/// 报告检查点与 compact 一样按 sequence 交错，不得固定在消息列表底部。
#[test]
fn report_entry_is_interleaved_by_sequence() {
    let mut lx = lx_with(vec![message(
        "assistant",
        "complete",
        vec![text_part("after report")],
    )]);
    lx.chat.messages[0].sequence = 5;
    let mut report = checkpoint(2, true);
    report.report = true;
    lx.compact.replace(vec![report]);
    let area = Rect::new(0, 0, 60, 16);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let report_at = text.find("Report").expect("report title");
    let message_at = text.find("after report").expect("message body");
    assert!(
        report_at < message_at,
        "sequence 更小的报告检查点必须排在消息之前：{text}"
    );
    let time_label = crate::platform::local_time_label(1_700_000_640_000);
    assert!(text.contains(&format!("◆ Report · {time_label}")), "{text}");
    assert!(text.contains("  ├─ gpt-5"), "{text}");
    assert!(
        !text.contains("covered"),
        "report 不应显示 covered 行：{text}"
    );
}

#[test]
fn reverted_compact_and_report_append_reverted_to_single_meta_line() {
    let mut lx = Lx::new();
    let mut c = checkpoint(2, false);
    c.start_sequence = 0;
    c.end_sequence = 7;
    let mut r = checkpoint(3, false);
    r.report = true;
    lx.compact.replace(vec![c, r]);
    let area = Rect::new(0, 0, 70, 14);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("  ├─ gpt-5 · covered sequence 0–7 · reverted"),
        "{text}"
    );
    assert!(text.contains("  ├─ gpt-5 · reverted"), "{text}");
}

/// Style A：正式自动压缩（`AutoCompletedPrefix`）折叠态严格 1 行，点击整行展开模型元信息与压暗 Markdown 摘要。
#[test]
fn auto_completed_prefix_renders_single_line_and_expands_on_click() {
    let mut lx = Lx::new();
    let ts = 1_700_000_640_000;
    let time_label = crate::platform::local_time_label(ts);
    let record = crate::db::chat::CompactCheckpoint {
        id: "compact-auto-1".into(),
        sequence: 10,
        operation_id: "autocompact-1".into(),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence: 9,
        summary_text: "## Handoff Summary\n\nAll prior parts archived.".into(),
        model_label: "deepseek-v4.1-flash".into(),
        kind: crate::db::chat::CompactKind::Compact,
        state: crate::db::chat::COMPACT_ACTIVE.into(),
        created_at_ms: ts,
    };
    let view = crate::app::state::CompactNoticeView::from_record(&record);
    assert_eq!(
        view.kind,
        crate::app::state::CompactNoticeKind::AutoCompletedPrefix
    );
    lx.compact.replace(vec![view]);

    let area = Rect::new(0, 0, 80, 14);
    let folded_layout = layout(area, &lx, &mut cache());
    assert_eq!(folded_layout.cards.len(), 1);
    assert_eq!(
        folded_layout.cards[0].card.height, 1,
        "折叠态卡片本身必须严格占 1 行"
    );
    // 1 行卡片 + 历史尾部 1 行留白 = 2。
    assert_eq!(folded_layout.total_rows, 2);

    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let row0: String = (area.x..area.right())
        .map(|x| grid.cell(x, 0).ch)
        .collect::<String>()
        .trim_end()
        .to_string();
    assert_eq!(row0, format!("◆ Auto-compacted · seq 0–9 · {time_label}"));

    // 点击展开后显示模型/范围与摘要正文。
    lx.compact.toggle("compact-auto-1");
    let expanded_layout = layout(area, &lx, &mut cache());
    assert!(expanded_layout.total_rows >= 4);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("  ├─ deepseek-v4.1-flash · covered sequence 0–9"),
        "{text}"
    );
    assert!(text.contains("Handoff Summary"), "{text}");
    assert!(text.contains("All prior parts archived."), "{text}");
}

/// Style A：`In-turn compacted` 与 `Context trimmed` 折叠态均严格 1 行，点击展开各自详情。
#[test]
fn in_turn_and_context_trimmed_render_single_line_and_expand() {
    let mut lx = Lx::new();
    let ts = 1_700_000_640_000;
    let time_label = crate::platform::local_time_label(ts);
    let in_turn = crate::app::state::CompactNoticeView::from_in_turn(
        "inturn-1".into(),
        2,
        "deepseek-v4.1-flash".into(),
        "Working set summary.".into(),
        810_000,
        1_000_000,
        ts,
    );
    let trimmed = crate::app::state::CompactNoticeView::from_context_trimmed(
        ts + 60_000,
        3,
        14,
        155_295,
        Some("context pressure"),
        vec![
            "read docs/spec_01.md (-11k tok)".into(),
            "read docs/spec_02.md (-11k tok)".into(),
        ],
    );
    let trim_id = trimmed.id.clone();
    let trim_time = crate::platform::local_time_label(ts + 60_000);
    lx.compact.replace(vec![in_turn, trimmed]);

    let area = Rect::new(0, 0, 90, 18);
    let folded = layout(area, &lx, &mut cache());
    assert_eq!(folded.cards.len(), 2);
    assert_eq!(folded.cards[0].card.height, 1);
    assert_eq!(folded.cards[1].card.height, 1);
    // 2 张 1 行卡片 + 卡片间 1 空行 + 尾部 1 空行 = 4 行。
    assert_eq!(folded.total_rows, 4);

    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let text: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains(&format!("◆ In-turn compacted · this turn · {time_label}")),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "◆ Context trimmed · 14 tools · ~155k tok · {trim_time}"
        )),
        "{text}"
    );
    assert!(!text.contains("Working set summary."), "{text}");
    assert!(!text.contains("read docs/spec_01.md"), "{text}");

    // 全部展开后分别展示各自元信息与正文/工具清单。
    lx.compact.toggle("inturn-1");
    lx.compact.toggle(&trim_id);
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let expanded: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        expanded.contains("  ├─ deepseek-v4.1-flash · in-turn only · ~810k / 1M tok"),
        "{expanded}"
    );
    assert!(expanded.contains("Working set summary."), "{expanded}");
    assert!(
        expanded
            .contains("  ├─ reason: context pressure · 14 tool outputs cleared · ~155k tok saved"),
        "{expanded}"
    );
    assert!(
        expanded.contains("read docs/spec_01.md (-11k tok)"),
        "{expanded}"
    );
    assert!(
        expanded.contains("read docs/spec_02.md (-11k tok)"),
        "{expanded}"
    );
}

#[test]
fn trim_stays_between_steps() {
    use crate::app::state::{CompactNoticeView, ToolCallView, ToolStatus, ToolSummary};
    use crate::db::chat::TrimAnchor;

    let mut msg = message("assistant", "streaming", Vec::new());
    msg.id = "msg-trim-1".into();
    msg.sequence = 1;
    msg.turn_index = 1;
    msg.steps.push(AssistantStepView::Part {
        position: 0,
        part: text_part("Step A before trim"),
    });
    msg.steps.push(AssistantStepView::Tool {
        position: 1,
        call: ToolCallView {
            call_id: "call-a".into(),
            name: "read".into(),
            position: 1,
            arguments_json: r#"{"path":"alpha.rs"}"#.into(),
            status: ToolStatus::Completed,
            summary: Some(Box::new(ToolSummary {
                path: Some("alpha.rs".into()),
                ..ToolSummary::default()
            })),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        },
    });
    // 清理发生在 call-a 之后（before_position = 2），随后向同一消息追加 call-b 与正文 C。
    let trimmed = CompactNoticeView::from_context_trimmed_anchored(
        TrimAnchor {
            batch_id: "trim-batch-1".into(),
            assistant_id: "msg-trim-1".into(),
            before_position: 2,
            ordinal: 0,
            left_call_id: Some("call-a".into()),
        },
        1_700_000_000_300,
        1,
        1,
        4_000,
        Some("context pressure"),
        vec!["read old.rs (-4k tok)".into()],
    );
    msg.steps.push(AssistantStepView::Tool {
        position: 2,
        call: ToolCallView {
            call_id: "call-b".into(),
            name: "read".into(),
            position: 2,
            arguments_json: r#"{"path":"beta.rs"}"#.into(),
            status: ToolStatus::Completed,
            summary: Some(Box::new(ToolSummary {
                path: Some("beta.rs".into()),
                ..ToolSummary::default()
            })),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        },
    });
    msg.steps.push(AssistantStepView::Part {
        position: 3,
        part: text_part("Answer after trim"),
    });

    let mut lx = Lx::new();
    lx.chat.messages = vec![msg];
    lx.compact.replace(vec![trimmed]);

    // 1. 流式中：Step A < Context trimmed < Answer C，且左右两侧同类工具分别成组不被合并吞卡。
    let area = Rect::new(0, 0, 80, 24);
    let mut grid = Grid::new(area);
    let mut pane_cache = cache();
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let rendered: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let pos_a = rendered
        .find("Step A before trim")
        .expect("Step A rendered");
    let pos_trim = rendered
        .find("Context trimmed")
        .expect("trim card rendered");
    let pos_c = rendered
        .find("Answer after trim")
        .expect("Answer C rendered");
    assert!(
        pos_a < pos_trim && pos_trim < pos_c,
        "expected Step A < trim < Answer C while streaming, got:\n{rendered}"
    );
    // 两侧的 read 工具各自独立成摘要组，不会跨 trim 卡片合并为 1 组。
    let left_group = lx
        .chat
        .scan_summary_group_in_range(0, &lx.chat.messages[0], 1, 0, 2)
        .expect("left summary group");
    assert_eq!(left_group.end, 2);
    let right_group = lx
        .chat
        .scan_summary_group_in_range(0, &lx.chat.messages[0], 2, 2, 4)
        .expect("right summary group");
    assert_eq!(right_group.start, 2);
    assert_eq!(right_group.end, 3);

    // 2. 展开左侧摘要组不影响右侧摘要组，且展开后仍满足 alpha.rs < trim < Answer C。
    assert!(lx.toggle_summary_group_bounded("msg-trim-1", "call-a"));
    assert!(lx.chat.summary_is_expanded("msg-trim-1", "call-a"));
    assert!(!lx.chat.summary_is_expanded("msg-trim-1", "call-b"));
    let mut grid2 = Grid::new(area);
    render(&mut grid2, area, &lx, 0, &mut pane_cache);
    let rendered2: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid2.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let pos_alpha = rendered2.find("alpha.rs").expect("alpha.rs expanded");
    let pos_trim2 = rendered2
        .find("Context trimmed")
        .expect("trim still rendered");
    let pos_c2 = rendered2
        .find("Answer after trim")
        .expect("Answer C still rendered");
    assert!(
        pos_alpha < pos_trim2 && pos_trim2 < pos_c2,
        "expected alpha.rs < trim < Answer C after expand, got:\n{rendered2}"
    );

    // 3. 结算为 complete 后顺序不变，且不会重复渲染为独立末尾条目。
    lx.chat.messages[0].status = "complete".into();
    let mut grid3 = Grid::new(area);
    render(&mut grid3, area, &lx, 0, &mut pane_cache);
    let rendered3: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid3.cell(x, y).ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        rendered3.matches("Context trimmed").count(),
        1,
        "anchored trim must render exactly once:\n{rendered3}"
    );
}

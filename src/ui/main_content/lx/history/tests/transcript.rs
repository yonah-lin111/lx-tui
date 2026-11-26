//! 真实工具步骤行的整块观感：占行数、步骤标记与 2 列缩进不漂移。

use super::*;

/// 构造工具步骤（`read` / Pending，带路径与行范围摘要）。
fn tool_step(position: i64) -> AssistantStepView {
    AssistantStepView::Tool {
        position,
        call: crate::app::state::ToolCallView {
            call_id: format!("call-{position}"),
            name: "read".into(),
            position,
            arguments_json: r#"{"path":"src/a.rs","offset":3,"limit":5}"#.into(),
            status: crate::app::state::ToolStatus::Pending,
            summary: Some(Box::new(crate::app::state::ToolSummary {
                path: Some("src/a.rs".into()),
                range: Some((3, 7)),
                read_kind: Some(crate::chat::tools::ReadKind::File),
                ..Default::default()
            })),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        },
    }
}

/// `read` 步骤 = 标题（种类）+ 路径一行：布局行数与渲染行数一致。
#[test]
fn tool_step_shows_kind_in_title_and_path_below() {
    let mut message = message("assistant", "complete", vec![text_part("正文")]);
    message.steps.push(tool_step(1));
    let mut lx = lx_with(vec![message]);
    assert!(lx.chat.toggle_summary_group("assistant-1", "call-1"));
    let area = Rect::new(0, 0, 60, 20);
    let computed = layout(area, &lx, &mut cache());
    // 正文 1 + 块间空行 1 + 摘要头 1 + read 2（标题+路径）+ 消息间空行 1 = 6。
    assert_eq!(computed.total_rows, 6);

    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut cache());
    let mut rows: Vec<String> = Vec::new();
    for y in 0..8u16 {
        let mut row = String::new();
        for x in 0..area.right() {
            row.push(grid.cell(x, y).ch);
        }
        rows.push(row);
    }
    let painted = rows.join("\n");
    let squeezed: String = painted
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '\0')
        .collect();
    assert!(squeezed.contains("正文"), "正文仍渲染：{painted}");
    assert!(
        squeezed.contains(text::agent::VERB_TOOL_READ),
        "工具行动词可见：{painted}"
    );
    // 标题行 = 方块 + `Read` + ` · file`（跳过 `« ` / `‹ ` 摘要头行）；路径在树体。
    let header_row = rows
        .iter()
        .find(|row| {
            !row.starts_with(text::agent::SUMMARY_EXPANDED_PREFIX.trim())
                && !row.starts_with(text::agent::SUMMARY_EXPANDED_PULSE_PREFIX.trim())
                && row.contains(text::agent::VERB_TOOL_READ)
        })
        .expect("工具标题行");
    assert!(
        header_row.contains(text::agent::READ_KIND_FILE),
        "{header_row:?}"
    );
    let body_row = rows
        .iter()
        .find(|row| row.contains("src/a.rs"))
        .expect("路径行");
    assert!(body_row.contains(text::agent::TREE_LEAF), "{body_row:?}");
}

/// Agents 详情没有置顶 prompt：plain 视图不得预留一行，否则首行空白且滚动差一行。
#[test]
fn plain_history_view_never_reserves_a_sticky_row() {
    let body = (0..20)
        .map(|index| format!("body line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut lx = lx_with(vec![
        message("user", "complete", vec![text_part("prompt")]),
        message("assistant", "complete", vec![text_part(&body)]),
    ]);
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 2;
    let area = Rect::new(0, 0, 40, 8);
    let source = crate::ui::main_content::lx::history::HistorySource::from(&lx);
    let plain = view_source_plain(area, source, &mut cache());
    assert_eq!(plain.body, area, "Agents 详情不能给置顶行让位");
    assert!(plain.sticky.is_none(), "Agents 详情不画置顶行");
}

/// 仅工具步骤的消息也占行（不会因“没有 text part”而整条消失）。
#[test]
fn tool_only_message_still_occupies_rows() {
    let mut message = message("assistant", "complete", Vec::new());
    message.steps.push(tool_step(0));
    let mut lx = lx_with(vec![message]);
    // 默认折叠摘要 1 行 + 消息间空行/呼吸行 1 = 2。
    let computed = layout(Rect::new(0, 0, 40, 10), &lx, &mut cache());
    assert_eq!(computed.total_rows, 2);

    assert!(lx.chat.toggle_summary_group("assistant-1", "call-0"));
    // 展开后：摘要头 1 + read 2（标题+路径）+ 消息间空行/呼吸行 1 = 4。
    let expanded = layout(Rect::new(0, 0, 40, 10), &lx, &mut cache());
    assert_eq!(expanded.total_rows, 4);
}

#[test]
fn transcript_lays_out_step_marks_with_two_column_gutter() {
    // 一份完整观感锁定：用户消息 `> `、每个步骤的方块标记与 2 列内容缩进
    // （思考头 / 思考正文 / 正文块 / 工具行）、块间空行。
    // 思考块已完成（completed_at_ms 已写入）：展开时正文一次性静态渲染。
    // 仍在流式生成的思考块只显示单行头部，不流式渲染正文（见 cache 签名测试）。
    let mut thinking = reasoning_part("思考甲\n思考乙");
    thinking.completed_at_ms = Some(2_000);
    let mut assistant = message(
        "assistant",
        "streaming",
        vec![thinking, text_part("正文第一行\n正文第二行")],
    );
    assistant.steps.push(tool_step(2));
    let mut lx = lx_with(vec![
        message("user", "complete", vec![text_part("用户问题")]),
        assistant,
    ]);
    lx.chat.toggle_reasoning(1, 0);
    assert!(lx.chat.toggle_summary_group("assistant-1", "call-2"));
    lx.chat.loading_frame = text::agent::STEP_BREATH_TICKS; // 呼吸进入空心相位
    // 动画推进中才呼吸（停止后恒实心，见 `StepMark::glyph`）。
    lx.chat.status.streaming = true;
    let area = Rect::new(0, 0, 56, 13);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    // 12 行内容 + 1 行呼吸位。
    let rows: Vec<String> = (0..13).map(|row| row_text(&buf, area, row)).collect();
    assert_eq!(
        rows,
        vec![
            "> 用户问题",
            "",
            "● Thought",
            "  └─ 思考甲",
            "     思考乙",
            "",
            "● 正文第一行",
            "  正文第二行",
            "",
            "‹ Reading 1 file…",
            "□ Read · file",
            "  └─ src/a.rs",
            "",
        ],
        "步骤方块、2 列缩进与两行式工具行的整块观感"
    );
}

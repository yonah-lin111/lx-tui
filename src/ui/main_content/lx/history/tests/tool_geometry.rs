//! 工具步骤几何一致性测试：`layout` 行数 vs `render` 实际推进行数、滚动条、
//! 置顶用户行、thinking 命中矩形在含工具步骤时仍与 `messages` 行区间一致。
//!
//! 这些断言针对的正是设计 §10 的硬不变量：**布局与绘制共用同一份步骤行数口径**。

use ratatui::layout::Rect;

use super::*;

/// 测试用缓存：每次调用独立，避免测试之间共享几何快照。
fn cache() -> PaneCache {
    PaneCache::default()
}
use crate::app::state::{
    AssistantStepView, ChatMessageView, ToolCallView, ToolStatus, ToolSummary,
};

/// 构造一个 `read` 工具步骤（可选状态）。
fn read_step(position: i64, status: ToolStatus) -> AssistantStepView {
    AssistantStepView::Tool {
        position,
        call: ToolCallView {
            call_id: format!("call-{position}"),
            name: "read".into(),
            position,
            arguments_json: String::new(),
            status,
            summary: Some(Box::new(ToolSummary {
                path: Some("src/ui/style.rs".into()),
                range: Some((12, 40)),
                ..ToolSummary::default()
            })),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        },
    }
}

/// 把工具步骤追加到消息末尾（position 顺延）。
fn push_tool(message: &mut ChatMessageView, status: ToolStatus) {
    let position = message.next_position();
    message.steps.push(read_step(position, status));
}

/// 渲染整块历史并返回绘制推进的行数（与 `layout(...).total_rows` 比对用）。
fn render_rows(area: Rect, lx: &Lx, scroll: usize) -> usize {
    let mut grid = Grid::new(area);
    render(&mut grid, area, lx, scroll, &mut cache())
}

/// 测试用历史：3 条消息 + 多个工具 + thinking 交错，足以溢出小视口。
fn mixed_lx() -> Lx {
    let mut first = message("user", "complete", vec![text_part("第一轮的问题")]);
    let mut assistant = message(
        "assistant",
        "complete",
        vec![reasoning_part("先看看样式"), text_part("A1\nA2\nA3\nA4")],
    );
    push_tool(&mut assistant, ToolStatus::Completed);
    push_tool(&mut assistant, ToolStatus::Failed);
    push_tool(&mut assistant, ToolStatus::Pending);
    let mut second = message("user", "complete", vec![text_part("第二轮的问题")]);
    push_tool(&mut second, ToolStatus::Interrupted);
    first.turn_index = 0;
    assistant.turn_index = 1;
    second.turn_index = 2;
    lx_with(vec![first, assistant, second])
}

#[test]
fn layout_rows_equal_rendered_rows_with_tools_and_thinking() {
    // 多个宽度（含极窄）与展开/折叠组合：布局总行数与实际绘制推进行数逐一相等。
    for width in [4u16, 8, 20, 40, 72] {
        for expanded in [false, true] {
            let mut lx = mixed_lx();
            if expanded {
                // 展开第一条消息里的思考块（步骤下标 0）。
                lx.chat.toggle_reasoning(1, 0);
            }
            let area = Rect::new(0, 0, width, 30);
            let layout = layout(area, &lx, &mut cache());
            assert_eq!(
                render_rows(area, &lx, 0),
                layout.total_rows,
                "宽 {width} / 展开 {expanded}：布局与渲染行数必须相等"
            );
        }
    }
}

#[test]
fn tool_steps_are_counted_inside_message_row_ranges() {
    let lx = mixed_lx();
    let area = Rect::new(0, 0, 60, 30);
    let computed = layout(area, &lx, &mut cache());
    assert_eq!(computed.messages.len(), 3, "三条消息各有行区间");
    // 行区间首尾相接、单调不减，且最后一条覆盖到总行数（含呼吸行）。
    let mut previous_end = 0usize;
    for rows in &computed.messages {
        assert!(rows.start >= previous_end, "行区间不得重叠：{computed:?}");
        assert!(rows.end >= rows.start, "行区间不得倒挂：{computed:?}");
        previous_end = rows.end;
    }
    assert_eq!(previous_end, computed.total_rows, "末条消息含呼吸行");
    // 第二条消息（含 3 个工具步骤）的行区间必须覆盖工具行。
    let assistant = computed.messages[1];
    assert!(
        assistant.end - assistant.start >= 6,
        "3 个工具步骤 + 思考头 + 正文必须都落在区间内：{assistant:?}"
    );
}

#[test]
fn thinking_header_hit_rect_matches_message_row_range_with_tools() {
    let mut lx = mixed_lx();
    lx.chat.toggle_reasoning(1, 0);
    let area = Rect::new(2, 3, 60, 30);
    let computed = layout(area, &lx, &mut cache());
    // thinking 步骤在第二条消息（index 1）的步骤 0，头部必须在它的行区间内。
    let (message_index, step_index, header) = computed
        .thinking
        .first()
        .copied()
        .expect("thinking 头部矩形");
    assert_eq!((message_index, step_index), (1, 0));
    let rows = computed.messages[message_index];
    let row = usize::from(header.y - area.y);
    assert!(
        row >= rows.start && row < rows.end,
        "thinking 头部行 {row} 必须落在消息区间 {rows:?} 内"
    );
    assert_eq!(header.x, area.x);
    assert_eq!(header.width, area.width - SCROLLBAR_COLUMNS);
}

#[test]
fn scrollbar_and_sticky_row_stay_consistent_with_tools() {
    let mut lx = mixed_lx();
    lx.chat.follow_bottom = false;
    let area = Rect::new(0, 0, 24, 6);
    let layout = layout(area, &lx, &mut cache());
    // 顶行落在第一条 assistant 回复里 → 需要钉第一轮 prompt，body 让位一行。
    lx.chat.history_scroll = layout.messages[1].start;
    let computed = view(area, &lx, &mut cache());
    assert_eq!(computed.sticky, Some(0), "含工具步骤时仍能钉住用户消息");
    assert_eq!(computed.body.height, area.height - 1, "让位一行");
    // 滚动条按 body 几何给出，且与渲染同一可见行数。
    let bar = scrollbar(
        computed.body,
        computed.total_rows,
        usize::from(computed.body.height),
        computed.scroll,
    );
    let bar = bar.expect("内容溢出应有滚动条");
    assert_eq!(bar.total, computed.total_rows);
    assert_eq!(bar.visible, usize::from(computed.body.height));
    assert!(bar.thumb.height >= 1 && bar.thumb.bottom() <= computed.body.bottom());
    // 渲染推进的行数与 view 的总行数一致（含工具步骤）。
    assert_eq!(
        render_rows(computed.body, &lx, computed.scroll),
        computed.total_rows,
        "滚动后渲染行数仍与布局一致"
    );
}

#[test]
fn narrow_and_short_viewports_never_panic_with_tools() {
    let lx = mixed_lx();
    for width in [1u16, 2, 4, 8] {
        for height in [0u16, 1, 2, 3] {
            let area = Rect::new(0, 0, width, height);
            let computed = layout(area, &lx, &mut cache());
            let rendered = render_rows(area, &lx, 0);
            if width == 0 {
                assert_eq!(computed.total_rows, 0, "零宽不产生行");
                assert_eq!(rendered, 0);
            } else if height == 0 {
                // 无可见行：渲染不写任何内容（布局仍给出滚动口径，与既有实现一致）。
                assert_eq!(rendered, 0, "零高不高绘制");
            } else {
                assert_eq!(rendered, computed.total_rows, "宽 {width} 高 {height}");
            }
            // 视图 / 滚动条 / 命中都不 panic。
            let view = view(area, &lx, &mut cache());
            let _ = scrollbar(area, view.total_rows, usize::from(area.height), 0);
            let _ = sticky_rect(&view);
        }
    }
}

#[test]
fn tool_steps_occupy_a_header_plus_one_or_two_detail_rows() {
    // 工具步骤 = 1 行标题 + 1~4 行详情（路径/范围/错误/取消各成节点，
    // 折叠态最多 2 行内容 + 1 行省略提示）。布局与渲染必须一致。
    for status in [
        ToolStatus::InputStreaming,
        ToolStatus::Pending,
        ToolStatus::Running,
        ToolStatus::Completed,
        ToolStatus::Failed,
        ToolStatus::Cancelled,
        ToolStatus::Interrupted,
    ] {
        let mut message = message("assistant", "complete", Vec::new());
        push_tool(&mut message, status);
        let mut lx = lx_with(vec![message]);
        assert!(lx.chat.toggle_summary_group("assistant-1", "call-0"));
        let area = Rect::new(0, 0, 40, 10);
        let computed = layout(area, &lx, &mut cache());
        // 摘要组头 1 + `read`（标题 1 + 路径 1 + 错误/取消 0~1 行）+ 呼吸 1 = 4~5。
        assert!(
            (4..=5).contains(&computed.total_rows),
            "{status:?} 应为 4~5 行，实际 {}",
            computed.total_rows
        );
        assert_eq!(
            render_rows(area, &lx, 0),
            computed.total_rows,
            "{status:?} 渲染行数一致"
        );
    }
}

/// 工具与正文之间的空行仍在（异构块保留空行）。
#[test]
fn tool_and_text_still_have_a_blank_line_between_them() {
    let mut message = message("assistant", "complete", vec![text_part("正文")]);
    message.steps.push(read_step(1, ToolStatus::Completed));
    let mut lx = lx_with(vec![message]);
    let area = Rect::new(0, 0, 60, 12);
    // 默认折叠态：正文 1 + 空行 1 + 摘要头 1 + 呼吸行 1 = 4。
    assert_eq!(layout(area, &lx, &mut cache()).total_rows, 4);
    assert_eq!(render_rows(area, &lx, 0), 4);

    assert!(lx.chat.toggle_summary_group("assistant-1", "call-1"));
    let computed = layout(area, &lx, &mut cache());
    // 展开态：正文 1 + 空行 1 + 摘要头 1 + read 2（标题+路径）+ 呼吸行 1 = 6。
    assert_eq!(computed.total_rows, 6, "异构块之间保留空行");
    assert_eq!(render_rows(area, &lx, 0), 6);
}

#[test]
fn completed_thinking_has_no_spinner_even_after_tool_steps() {
    // 思考完成（`completed_at_ms` 有值）后即便消息仍在流中，也不再呼吸（静态方块）；
    // 工具步骤的存在不影响该判断，工具行保留自己的呼吸方块。
    let mut part = reasoning_part("已完成思考");
    part.started_at_ms = Some(1_000);
    part.ended_at_ms = Some(2_000);
    part.completed_at_ms = Some(2_000);
    let mut message = message("assistant", "streaming", vec![part, text_part("接着说话")]);
    push_tool(&mut message, ToolStatus::Running);
    let mut lx = lx_with(vec![message]);
    assert!(lx.chat.toggle_summary_group("assistant-1", "call-2"));
    assert!(
        !lx.chat.reasoning_streaming(0, 0),
        "思考块已有完成时刻 → 不再进行中"
    );
    let area = Rect::new(0, 0, 48, 8);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let header = row_text(&buf, area, 0);
    assert!(
        header.starts_with("● Thought"),
        "完成态显示静态圆点 + Thought：{header}"
    );
    assert!(
        !header
            .chars()
            .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch)),
        "思考完成态不得出现 braille 转轮：{header}"
    );
    // 工具标题行按**动词**定位（跳过 `« ` 摘要头行）：状态词已搬到第 2 行（`  └─ running`），
    // 标题行只剩 `■ Read`，方块呼吸只发生在这里。
    let tool_line = |buf: &Buffer| -> String {
        (0..8)
            .map(|row| row_text(buf, area, row))
            .find(|line| {
                !line.starts_with(text::agent::SUMMARY_EXPANDED_PREFIX.trim())
                    && !line.starts_with(text::agent::SUMMARY_EXPANDED_PULSE_PREFIX.trim())
                    && line.contains(text::agent::VERB_TOOL_READ)
            })
            .expect("工具标题行")
    };
    // 工具行自身仍在进行中 → 它自己的方块呼吸（帧 0 实心）。
    assert!(
        tool_line(&buf).starts_with(text::agent::STEP_MARK_FILLED),
        "工具行带呼吸方块：{}",
        tool_line(&buf)
    );
    // 相位翻到空心帧：只有运行中的工具行变空心，已完成的思考头保持实心。
    lx.chat.loading_frame = text::agent::STEP_BREATH_TICKS;
    // 动画推进中：工具行才允许进入空心相位（停止后恒实心）。
    lx.chat.status.streaming = true;
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    assert!(
        row_text(&buf, area, 0).starts_with("● Thought"),
        "思考头不随 loading 帧变化：{}",
        row_text(&buf, area, 0)
    );
    assert!(
        tool_line(&buf).starts_with(text::agent::STEP_MARK_HOLLOW),
        "运行中的工具行进入空心相位：{}",
        tool_line(&buf)
    );
}

/// 取消 / 完成 / 中断等**终态**的方块必须实心：空心会被读成「还在跑」。
/// 取消曾经恒空心（用户带截图要求修正），这里把两种呼吸相位都锁住。
#[test]
fn terminal_tool_states_keep_a_filled_marker_in_every_frame() {
    for status in [
        ToolStatus::Completed,
        ToolStatus::Cancelled,
        ToolStatus::Interrupted,
        ToolStatus::Failed,
    ] {
        for (frame, streaming) in [
            (0, false),
            (text::agent::STEP_BREATH_TICKS, true),
            (0, true),
        ] {
            let mut message = message("assistant", "complete", Vec::new());
            push_tool(&mut message, status);
            let mut lx = lx_with(vec![message]);
            assert!(lx.chat.toggle_summary_group("assistant-1", "call-0"));
            lx.chat.loading_frame = frame;
            lx.chat.status.streaming = streaming;
            let area = Rect::new(0, 0, 40, 10);
            let mut buf = Buffer::empty(area);
            crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
            // 第 0 行是 `« ` 摘要头，第 1 行是工具标题行。
            let line = row_text(&buf, area, 1);
            assert!(
                line.starts_with(text::agent::STEP_MARK_FILLED),
                "{status:?} frame={frame} streaming={streaming} 必须是实心方块：{line}"
            );
        }
    }
}

/// 长 markdown 正文滚动：绘制必须从增量前缀与活跃尾部无缝读取。
///
/// 正文 80 行（全部固化进稳定前缀）+ 末尾表格（未闭合前留在尾部），
/// 滚动到前缀/尾部交界处，屏幕行必须与源码行一一对应。
#[test]
fn long_markdown_scroll_reads_prefix_and_tail() {
    let mut body = (0..80)
        .map(|index| format!("line {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    body.push_str("\n\n| 名称 | 数值 |\n| --- | ---: |\n| 甲 | 1 |");
    let lx = lx_with(vec![message(
        "assistant",
        "complete",
        vec![text_part(&body)],
    )]);
    let area = Rect::new(0, 0, 40, 10);
    let mut cache = cache();
    let mut grid = Grid::new(area);
    // 先在顶部建快照与增量前缀，再滚到交界处：共享同一份缓存。
    let _ = render(&mut grid, area, &lx, 0, &mut cache);
    let mut grid = Grid::new(area);
    let _ = render(&mut grid, area, &lx, 78, &mut cache);
    let rows: Vec<String> = (0..area.height)
        .map(|y| (0..area.width).map(|x| grid.cell(x, y).ch).collect())
        .collect();
    assert!(rows[0].contains("line 78"), "{rows:?}");
    assert!(rows[1].contains("line 79"), "{rows:?}");
    assert!(rows[2].trim().is_empty(), "段落与表格之间空一行：{rows:?}");
    assert!(rows[3].contains('┌'), "表格尾部在空行后紧接前缀：{rows:?}");
    assert!(rows.iter().any(|row| row.contains('甲')), "{rows:?}");
}

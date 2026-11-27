//! 统计优先布局、极窄降级、宽字符与不安全文本（A12–A17）。

use super::*;

// ===== 统计优先布局（A12–A14）=====

/// 换算让 `available == target`（3/4 上限生效时）所需的最小栏宽。
fn bar_width_for_available(target: u16) -> u16 {
    let mut width = target.saturating_add(2);
    while width.saturating_sub(2).min(loading_max_width(width)) < target {
        width = width.saturating_add(1);
    }
    width
}

/// A12：长中文 todo + 完整统计 → 文字截断、统计完整、整块不超过容器 3/4、行高不变。
#[test]
fn long_todo_keeps_the_full_stats() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[(
        "修复输入框布局与中文截断",
        PlanStepView::InProgress,
    )]));
    with_stats(&mut lx);
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(STATS), "完整统计必须在：{row:?}");
    assert!(row.contains('…'), "长 todo 应截断：{row:?}");
    // 统计紧贴可见文字尾部一格，且文字没有侵入统计预算。
    let stats_col = col_of(&row, STATS);
    assert_eq!(char_before(&row, STATS), Some(' '), "{row:?}");
    let text_end = stats_col - 1;
    assert!(text_end > 1, "应保留可见文字：{row:?}");
    let available = bar
        .width
        .saturating_sub(2)
        .min(loading_max_width(bar.width));
    let max_text_end = 1 + available - u16::try_from(STATS.width()).unwrap_or(0) - STATS_GAP;
    // 文字预算 = 3/4 可用宽度 − 完整统计 − 一格间隔；末尾遇 2 列宽字符时至多少占 1 列。
    assert!(
        text_end <= max_text_end && text_end + 1 >= max_text_end,
        "文字不得吃掉统计预算且整块不得超过 3/4：text_end={text_end}, max={max_text_end}, row={row:?}"
    );
    let stats_end = stats_col + u16::try_from(STATS.width()).unwrap_or(0);
    assert!(
        stats_end <= 1 + loading_max_width(bar.width),
        "整块 loading 宽度不得超过容器 3/4：{row:?}"
    );
}

/// A12 续：512 字符的中英混合 todo 也只截断文字，统计不变、不换行。
#[test]
fn very_long_mixed_todo_truncates_and_keeps_stats() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    let long: String = (0..512)
        .map(|index| if index % 3 == 0 { '修' } else { 'a' })
        .collect();
    lx.chat.plan = Some(plan(&[(long.as_str(), PlanStepView::InProgress)]));
    with_stats(&mut lx);
    for width in [24u16, 40, 80] {
        let (grid, bar) = draw_bar(&lx, width);
        let row = row_text(&grid, bar);
        assert_eq!(bar.height, HEIGHT, "行高不变");
        assert!(row.contains(STATS), "width={width}: {row:?}");
        assert!(row.contains('…'), "width={width}: {row:?}");
        // 文案与统计之间只有一格间隔。
        let stats_col = col_of(&row, STATS);
        assert_eq!(
            char_before(&row, STATS),
            Some(' '),
            "width={width}: {row:?}"
        );
        assert!(
            !row[..row.find(STATS).unwrap_or(0)]
                .trim_end()
                .contains("  "),
            "width={width}: 文字内部不得有多余空格：{row:?}"
        );
        assert!(stats_col < bar.width, "width={width}: 统计必须在栏内");
    }
}

/// A13：宽度只够统计 → 不画文字、完整统计保留、不留无意义间隔。
#[test]
fn width_for_stats_only_hides_the_text() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[("很长的中文任务描述", PlanStepView::InProgress)]));
    with_stats(&mut lx);
    let stats_w = u16::try_from(STATS.width()).unwrap_or(0);
    // 可用宽度（3/4 上限后）恰好等于 S。
    let (grid, bar) = draw_bar(&lx, bar_width_for_available(stats_w));
    let row = row_text(&grid, bar);
    assert!(row.starts_with(&format!(" {STATS}")), "只画统计：{row:?}");
    assert_eq!(row.trim(), STATS, "右侧留白，不出现其他文案：{row:?}");
    assert!(!row.contains('…'), "文字整体隐藏时不留省略号：{row:?}");
}

/// A13 续：文字预算为 0 但统计更窄时，统计紧贴左侧起点（不右对齐）。
#[test]
fn hidden_text_leaves_no_leading_gap() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[("任务", PlanStepView::InProgress)]));
    lx.chat.turn_elapsed_ms = Some(0);
    lx.chat.loading_display.sampled_output_tokens = Some(1);
    // 只有 ↓token 时统计为 `(↓1 tok)` = 9 列，取 available == 9 的栏宽。
    let (grid, bar) = draw_bar(&lx, bar_width_for_available(9));
    let row = row_text(&grid, bar);
    assert!(row.starts_with(" (↓1 tok)"), "{row:?}");
}

/// A14：W<S 时普通运行只画统计的可见前缀，不越界、不 panic、不整段丢。
#[test]
fn narrower_than_stats_clips_stats_safely() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[("任务", PlanStepView::InProgress)]));
    with_stats(&mut lx);
    for width in 0u16..=19 {
        let (grid, bar) = draw_bar(&lx, width);
        let row = row_text(&grid, bar);
        assert!(row.width() <= usize::from(width), "width={width}: {row:?}");
        // 有可用列时必须给出统计前缀（不是整段主动隐藏）。
        if width >= 3 {
            assert!(row.contains('('), "width={width}: {row:?}");
        }
        assert!(
            !row.contains(STATS),
            "width={width} 放不下完整统计：{row:?}"
        );
    }
}

/// A14 续：W 恰好等于 S（或 S+1，仍放不下间隔+文字）时统计完整、文字整体隐藏。
#[test]
fn width_equal_to_stats_shows_full_stats_only() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    with_stats(&mut lx);
    let stats_w = u16::try_from(STATS.width()).unwrap_or(0);
    for extra in [0u16, 1] {
        let (grid, bar) = draw_bar(&lx, bar_width_for_available(stats_w + extra));
        let row = row_text(&grid, bar);
        assert!(row.contains(STATS), "extra={extra}: {row:?}");
        assert!(row.trim().starts_with('('), "extra={extra}: {row:?}");
    }
}

// ===== 宽字符与不安全文本（A15–A17）=====

/// A15：文字只剩一列时遇汉字 → 不半写汉字、不污染统计或外侧保留列。
#[test]
fn wide_character_never_splits_at_the_stats_boundary() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    // 偶数 + 奇数宽度都试：文字预算可能是 1 列（只能画 `…`）。
    lx.chat.plan = Some(plan(&[("汉字汉字汉字", PlanStepView::InProgress)]));
    with_stats(&mut lx);
    let stats_w = u16::try_from(STATS.width()).unwrap_or(0);
    let start_w = bar_width_for_available(stats_w + STATS_GAP + 1);
    for width in start_w..=(start_w + 12) {
        let (grid, bar) = draw_bar(&lx, width);
        let row = row_text(&grid, bar);
        let stats_col = col_of(&row, STATS);
        // 统计前一列必须是空格（不能是汉字或半写占位）。
        assert_eq!(
            char_before(&row, STATS),
            Some(' '),
            "width={width}: {row:?}"
        );
        // 不得出现半写占位或把汉字挤进统计区。
        assert!(!row.contains('\0'), "width={width}: {row:?}");
        assert_eq!(
            char_at_col(&grid, bar, stats_col - 1),
            Some(' '),
            "width={width}: 统计左边一列必须是空格"
        );
    }
}

/// A15 续：预算 1 列时只画 `…`（不画半个汉字）。
#[test]
fn single_column_budget_draws_only_the_ellipsis() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[("中文任务", PlanStepView::InProgress)]));
    with_stats(&mut lx);
    let stats_w = u16::try_from(STATS.width()).unwrap_or(0);
    // 可用宽度 = 1 + S + 1（G=1）→ 文字预算 1 列。
    let (grid, bar) = draw_bar(&lx, bar_width_for_available(stats_w + STATS_GAP + 1));
    let row = row_text(&grid, bar);
    assert!(row.trim_start().starts_with('…'), "{row:?}");
    assert!(row.contains(STATS), "{row:?}");
}

/// 3/4 上限回归：80 列宽窗格下长 todo + 统计总宽 <= 60 列，右侧 `↓ jump to bottom` 保持可见。
#[test]
fn loading_capped_at_three_quarters_preserves_right_quarter_and_jump_bottom() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.follow_bottom = false;
    lx.chat.plan = Some(plan(&[(
        "Refactor loading bar width budget and debounce phase transitions across panes",
        PlanStepView::InProgress,
    )]));
    with_stats(&mut lx);
    let (grid, bar) = draw_bar(&lx, 80);
    let row = row_text(&grid, bar);
    assert!(row.contains(STATS), "统计完整保留：{row:?}");
    assert!(
        row.contains(text::LX_JUMP_BOTTOM_HINT),
        "右侧 1/4 留白足以容纳回到底部控件：{row:?}"
    );
    let stats_end = col_of(&row, STATS) + u16::try_from(STATS.width()).unwrap_or(0);
    assert!(
        stats_end <= 1 + loading_max_width(80),
        "loading 右边界 {stats_end} 超过 3/4 上限：{row:?}"
    );
}

/// A16：todo 含换行 / Tab / CR / ESC / 控制字符时始终单行、无终端转义。
#[test]
fn unsafe_todo_text_stays_single_line() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[(
        "修复\n输入框\t布局\r\u{1b}[31m",
        PlanStepView::InProgress,
    )]));
    let (grid, bar) = draw_bar(&lx, 60);
    let row = row_text(&grid, bar);
    assert!(row.contains("修复 输入框 布局 [31m"), "{row:?}");
    assert!(!row.contains('\n') && !row.contains('\t') && !row.contains('\r'));
    assert!(!row.contains('\u{1b}'), "不得写入终端转义：{row:?}");
    // 原计划未被改写。
    let original = &lx.chat.plan.as_ref().expect("plan").steps[0].0;
    assert_eq!(original, "修复\n输入框\t布局\r\u{1b}[31m");
}

/// A17：净化后为空回退 Working（不留空白动画）；零宽字符不占列。
#[test]
fn blank_or_zero_width_todo_falls_back_to_working() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[(" \n\t ", PlanStepView::InProgress)]));
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(row_text(&grid, bar).contains(text::chat::LOADING_LABEL));

    // 可见字符之间夹零宽字符：可正常绘制，且不额外推进列。
    lx.chat.plan = Some(plan(&[("修复\u{200b}布局", PlanStepView::InProgress)]));
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains("修复布局"), "零宽字符不占列：{row:?}");
}

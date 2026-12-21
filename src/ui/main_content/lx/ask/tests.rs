//! `ask` 面板几何与绘制（方案 B：紧凑单栏卡片流 + 焦点下挂带框预览）：
//! 顶线内嵌标题进度与来源、已答标记滑窗 Tab、加粗题干、编号与折行 label、选项间呼吸空行、
//! 焦点下挂带框预览（无 `(no preview)`）、轻虚线隔开 `Other...` 与结构化 `Submit` 回顾。

use super::super::grid::Grid;
use super::*;
use crate::app::state::RequestKey;
use crate::chat::tools::ask::{AskOption, AskQuestion};
use crate::ui::style;

fn key() -> RequestKey {
    RequestKey {
        pane: crate::tiling::PaneId::alloc(),
        session: "s".into(),
        generation: 1,
    }
}

fn option(label: &str, description: &str, preview: Option<&str>) -> AskOption {
    AskOption {
        label: label.into(),
        description: description.into(),
        preview: preview.map(str::to_string),
    }
}

fn question(id: &str, multi: bool, options: Vec<AskOption>) -> AskQuestion {
    AskQuestion {
        id: id.into(),
        header: id.into(),
        question: format!("{id}?"),
        multi_select: multi,
        options,
    }
}

fn lx_with(questions: Vec<AskQuestion>) -> Lx {
    let mut lx = Lx::new();
    lx.ask = Some(AskState::new(key(), "call".into(), questions));
    lx
}

fn sample() -> Vec<AskQuestion> {
    vec![question(
        "layout",
        false,
        vec![
            option(
                "two columns",
                "left list, right preview",
                Some("┌──┬──┐\n│a │b │\n└──┴──┘"),
            ),
            option("stacked", "top down", None),
        ],
    )]
}

fn surface(width: u16, height: u16) -> Rect {
    Rect::new(0, 0, width, height)
}

fn computed(lx: &Lx, area: Rect) -> AskLayout {
    let rect = rect(area, lx).expect("ask rect");
    AskLayout::compute(rect, lx.ask.as_ref().expect("ask"), AskChrome::of(lx))
}

fn row_text(grid: &Grid, area: Rect, y: u16) -> String {
    (area.x..area.right())
        .map(|x| {
            let ch = grid.cell(x, y).ch;
            if ch == '\0' { ' ' } else { ch }
        })
        .collect()
}

fn paint(lx: &Lx, area: Rect) -> Grid {
    let mut grid = Grid::new(area);
    let _ = draw(
        &mut grid,
        rect(area, lx).expect("ask rect"),
        area.height,
        lx,
        true,
    );
    grid
}

#[test]
fn without_ask_the_input_box_keeps_its_rect() {
    let lx = Lx::new();
    let lay = super::super::layout(surface(80, 40), &lx);
    assert!(lay.ask.is_none());
    assert!(lay.input.is_some(), "无 ask 时输入框必须原样保留");
}

#[test]
fn ask_replaces_the_input_box() {
    let lx = lx_with(sample());
    let lay = super::super::layout(surface(80, 40), &lx);
    assert!(lay.input.is_none(), "ask 激活时输入框必须让位");
    let rect = lay.ask.expect("ask rect");
    assert_eq!(rect.width, 78);
    assert_eq!(rect.bottom(), 40);
}

#[test]
fn height_never_exceeds_eighty_percent() {
    for (width, height) in [(80, 40), (60, 24), (50, 20), (30, 14), (80, 8), (20, 4)] {
        let lx = lx_with(sample());
        let rect = rect(surface(width, height), &lx).expect("ask rect");
        let cap = (height * HEIGHT_PERCENT / 100).max(1).max(3.min(height));
        assert!(
            rect.height <= cap.min(height),
            "{width}x{height}: height {} 超过上限 {cap}",
            rect.height
        );
        assert!(rect.height >= 1);
    }
}

#[test]
fn tiny_pane_keeps_at_least_one_selectable_row() {
    let lx = lx_with(sample());
    let area = surface(80, 8);
    let lay = computed(&lx, area);
    assert!(
        !lay.rows.is_empty(),
        "极矮窗格必须至少落位一行可选行（面板 {} 行）",
        lay.options.height
    );
    let row = lay.rows.first().expect("row");
    assert_eq!(
        hit(area, &lx, row.rect.x + 1, row.rect.y),
        row.hit,
        "落位的行必须可命中"
    );
}

#[test]
fn tabs_show_answered_markers_and_are_always_visible_in_short_panes() {
    let mut lx = lx_with(vec![
        question("layout", false, vec![option("a", "d", None)]),
        question("theme", false, vec![option("b", "d", None)]),
    ]);
    lx.ask.as_mut().expect("ask").choose(0);
    let area = surface(80, 14);
    let lay = computed(&lx, area);
    assert_eq!(lay.tabs.len(), 3, "两题 + Submit 汇总");
    assert_eq!(lay.tabs.last().map(|(index, _)| *index), Some(2));
    assert_eq!(
        tab_label(lx.ask.as_ref().expect("ask"), 0),
        format!(" {} 1 layout ", a::ASK_TAB_DONE)
    );
    assert_eq!(
        tab_label(lx.ask.as_ref().expect("ask"), 1),
        format!(" {} 2 theme ", a::ASK_TAB_TODO)
    );
    assert_eq!(
        tab_label(lx.ask.as_ref().expect("ask"), 2),
        a::ASK_TAB_SUBMIT
    );
    let grid = paint(&lx, area);
    let tabs_line = row_text(&grid, area, lay.tabs_row.y);
    assert!(tabs_line.contains(a::ASK_TAB_DONE));
    assert!(tabs_line.contains(a::ASK_TAB_TODO));
}

#[test]
fn long_headers_ellipsize_and_overflow_tabs_use_centered_sliding_window() {
    let long_header = "超长子代理并行完成唤醒策略配置说明头部标题";
    let mut lx = lx_with(vec![
        AskQuestion {
            id: "q1".into(),
            header: long_header.into(),
            question: "Q1?".into(),
            multi_select: false,
            options: vec![option("A", "d", None)],
        },
        AskQuestion {
            id: "q2".into(),
            header: "Second Long Header Configuration".into(),
            question: "Q2?".into(),
            multi_select: false,
            options: vec![option("B", "d", None)],
        },
        AskQuestion {
            id: "q3".into(),
            header: "Third Long Header Configuration".into(),
            question: "Q3?".into(),
            multi_select: false,
            options: vec![option("C", "d", None)],
        },
        AskQuestion {
            id: "q4".into(),
            header: "Fourth Long Header Configuration".into(),
            question: "Q4?".into(),
            multi_select: false,
            options: vec![option("D", "d", None)],
        },
    ]);
    let label0 = tab_label(lx.ask.as_ref().expect("ask"), 0);
    assert!(
        label0.contains('…'),
        "超长 header 必须截断补省略号：{label0:?}"
    );
    assert!(
        label0.width() <= MAX_TAB_HEADER_COLS + 8,
        "Tab 宽度应受 MAX_TAB_HEADER_COLS 约束：{label0:?}"
    );

    // 切到第 3 题并在窄窗格（44 列）渲染：激活 Tab 必须完全可见且出现左右滑窗指示符。
    lx.ask.as_mut().expect("ask").goto_tab(2);
    let area = surface(44, 24);
    let lay = computed(&lx, area);
    assert!(
        lay.tabs.iter().any(|(idx, _)| *idx == 2),
        "当前激活 Tab 必须留在滑窗中"
    );
    assert!(
        lay.tabs_overflow_left || lay.tabs_overflow_right,
        "窄窗格多 Tab 必须启用横向滑窗指示符"
    );
    let grid = paint(&lx, area);
    let tab_line = row_text(&grid, area, lay.tabs_row.y);
    if lay.tabs_overflow_left {
        assert!(tab_line.contains('‹'), "左溢出应显示 ‹：{tab_line:?}");
    }
    if lay.tabs_overflow_right {
        assert!(tab_line.contains('›'), "右溢出应显示 ›：{tab_line:?}");
    }
    // 滑窗中可见的每个 Tab 点击都必须命中对应的 AskHit::Tab。
    for (idx, tab_rect) in &lay.tabs {
        assert_eq!(
            hit(area, &lx, tab_rect.x, tab_rect.y),
            Some(AskHit::Tab(*idx))
        );
    }
}

#[test]
fn borderless_preview_expands_under_preview_label_and_collapses_when_highlight_leaves() {
    let mut lx = lx_with(sample());
    let area = surface(80, 30);
    let panel = rect(area, &lx).expect("ask rect");
    let lay = computed(&lx, area);
    assert_eq!(lay.options.width, panel.width, "单栏占满全宽");

    let opt0_desc = lay
        .rows
        .iter()
        .position(|row| matches!(row.kind, RowKind::OptionDesc { index: 0, .. }))
        .expect("option 0 desc");
    let prev_header = lay
        .rows
        .iter()
        .position(|row| matches!(row.kind, RowKind::PreviewHeader { index: 0 }))
        .expect("borderless preview header");
    let prev_line0 = lay
        .rows
        .iter()
        .position(|row| matches!(row.kind, RowKind::PreviewLine { index: 0, line: 0 }))
        .expect("preview line 0");
    let opt1_label = lay
        .rows
        .iter()
        .position(|row| matches!(row.kind, RowKind::OptionLabel { index: 1, line: 0 }))
        .expect("option 1 label");

    assert!(
        opt0_desc < prev_header && prev_header < prev_line0 && prev_line0 < opt1_label,
        "无边框 preview: 必须紧跟高亮选项 0 下方，并位于选项 1 上方"
    );
    assert_eq!(
        hit(
            area,
            &lx,
            lay.rows[prev_line0].rect.x + ROW_PREFIX_OPTION,
            lay.rows[prev_line0].rect.y
        ),
        Some(AskHit::Option(0))
    );

    let grid = paint(&lx, area);
    let header_text = row_text(&grid, area, lay.rows[prev_header].rect.y);
    assert!(
        header_text.contains(a::ASK_FIELD_PREVIEW),
        "预览区应显示 preview: 字段标签：{header_text:?}"
    );
    assert!(
        !header_text.contains('┌') && !header_text.contains('┐'),
        "必须移除外层 preview 边框包裹：{header_text:?}"
    );
    assert!(row_text(&grid, area, lay.rows[prev_line0].rect.y).contains("┌──┬──┐"));

    // 高亮切到无预览的选项 1：preview: 彻底收起，不渲染 `(no preview)` 占位。
    lx.ask.as_mut().expect("ask").set_highlight(1);
    let lay2 = computed(&lx, area);
    assert!(
        !lay2.rows.iter().any(|row| matches!(
            row.kind,
            RowKind::PreviewHeader { .. } | RowKind::PreviewLine { .. }
        )),
        "离开有预览选项后预览区必须彻底收起，不占任何占位行"
    );
    let grid2 = paint(&lx, area);
    let all_text: String = (panel.y..panel.bottom())
        .map(|y| row_text(&grid2, area, y))
        .collect();
    assert!(!all_text.contains("(no preview)"));
}

#[test]
fn questions_without_any_preview_reserve_no_space_at_all() {
    let lx = lx_with(vec![question(
        "q",
        false,
        vec![option("a", "da", None), option("b", "db", None)],
    )]);
    let area = surface(80, 30);
    let lay = computed(&lx, area);
    assert!(
        !lay.rows.iter().any(|row| matches!(
            row.kind,
            RowKind::PreviewHeader { .. } | RowKind::PreviewLine { .. }
        )),
        "无 preview 时不得预占任何高度"
    );
}

#[test]
fn long_option_labels_and_descriptions_wrap_and_every_line_hits_the_option() {
    let long_label = "这是一个非常长的选项标题文本，超过单行宽度后必须自动折行完整展示，绝不截断";
    let long_desc = "描述文字非常长，需要按全宽自动折行完整显示，绝不截断任何一段内容。";
    let lx = lx_with(vec![question(
        "q",
        false,
        vec![option(long_label, long_desc, None)],
    )]);
    let area = surface(44, 30);
    let lay = computed(&lx, area);
    let label_lines: Vec<&VisualRow> = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::OptionLabel { index: 0, .. }))
        .collect();
    assert!(
        label_lines.len() > 1,
        "长 label 必须折成多行，实际 {} 行",
        label_lines.len()
    );
    let desc_lines: Vec<&VisualRow> = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::OptionDesc { index: 0, .. }))
        .collect();
    assert!(
        desc_lines.len() > 1,
        "长描述必须折成多行，实际 {} 行",
        desc_lines.len()
    );

    let grid = paint(&lx, area);
    let mut rendered_label = String::new();
    for (i, line) in label_lines.iter().enumerate() {
        assert_eq!(
            hit(area, &lx, line.rect.x + ROW_PREFIX_OPTION, line.rect.y),
            Some(AskHit::Option(0)),
            "第 {i} 行折行 label 必须命中选项 0"
        );
        let text = row_text(&grid, area, line.rect.y);
        let body: String = text.chars().skip(usize::from(ROW_PREFIX_OPTION)).collect();
        rendered_label.push_str(body.trim_end());
    }
    assert!(
        rendered_label
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .contains("绝不截断"),
        "折行 label 不得截断：{rendered_label:?}"
    );

    let mut rendered_desc = String::new();
    for (i, line) in desc_lines.iter().enumerate() {
        assert_eq!(
            hit(area, &lx, line.rect.x + ROW_PREFIX_OPTION, line.rect.y),
            Some(AskHit::Option(0)),
            "第 {i} 行描述必须命中选项 0"
        );
        let text = row_text(&grid, area, line.rect.y);
        let body: String = text.chars().skip(usize::from(ROW_PREFIX_OPTION)).collect();
        rendered_desc.push_str(body.trim_end());
    }
    assert!(
        rendered_desc
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .contains("绝不截断"),
        "折行描述不得截断：{rendered_desc:?}"
    );
}

#[test]
fn descriptions_render_structured_item_and_description_prefixes_in_full() {
    let lx = lx_with(sample());
    let area = surface(80, 30);
    let lay = computed(&lx, area);
    let label0 = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::OptionLabel { index: 0, line: 0 }))
        .expect("标题行");
    let desc0 = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::OptionDesc { index: 0, line: 0 }))
        .expect("描述行");
    let desc1 = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::OptionDesc { index: 1, line: 0 }))
        .expect("非高亮项描述行也必须完整展示");
    let grid = paint(&lx, area);
    let rect = rect(area, &lx).expect("ask rect");
    let label_row = row_text(&grid, area, label0.rect.y);
    assert!(
        label_row.contains(a::ASK_FIELD_ITEM),
        "item: 前缀必须出现：{label_row:?}"
    );
    assert_eq!(
        grid.cell(rect.x + ROW_PREFIX_OPTION, label0.rect.y).ch,
        'i',
        "item: 前缀必须位于列 9：{label_row:?}"
    );
    assert_eq!(
        grid.cell(rect.x + ROW_PREFIX_OPTION, label0.rect.y).style,
        style::border_label_prefix()
    );
    let desc_row = row_text(&grid, area, desc0.rect.y);
    assert!(desc_row.contains(a::ASK_FIELD_DESC));
    assert_eq!(
        grid.cell(rect.x + ROW_PREFIX_OPTION, desc0.rect.y).ch,
        'd',
        "description: 前缀必须对齐列 9：{desc_row:?}"
    );
    assert!(desc_row.contains("left list, right preview"));
    assert!(row_text(&grid, area, desc1.rect.y).contains("description: top down"));
}

#[test]
fn top_rule_embeds_title_progress_source_and_queue_without_box_side_borders() {
    let mut lx = lx_with(vec![
        question("layout", false, vec![option("a", "da", None)]),
        question("theme", false, vec![option("b", "db", None)]),
    ]);
    lx.ask.as_mut().expect("ask").source = Some("claude · plan".into());
    lx.push_ask(AskState::new(
        key(),
        "call-2".into(),
        vec![question("next", false, vec![option("x", "dx", None)])],
    ));
    let area = surface(80, 30);
    let rect = rect(area, &lx).expect("ask rect");
    let grid = paint(&lx, area);
    let rule = row_text(&grid, area, rect.y);
    assert!(rule.contains("Ask · Q1/2"), "顶线应嵌入进度标题：{rule:?}");
    assert!(rule.contains("claude · plan"), "顶线应嵌入来源：{rule:?}");
    assert!(rule.contains("1/2"), "顶线右侧应嵌入排队计数：{rule:?}");
    assert!(rule.contains('─'), "顶线其余部分由 ─ 铺满：{rule:?}");

    // 面板左右两侧无通栏竖边框。
    for y in rect.y + 1..rect.bottom() {
        assert_ne!(grid.cell(rect.x, y).ch, '│', "y={y} 左侧不应有竖边框");
        assert_ne!(
            grid.cell(rect.right() - 1, y).ch,
            '│',
            "y={y} 右侧不应有竖边框"
        );
    }
}

#[test]
fn single_and_multi_select_have_gaps_other_divider_and_no_submit_button_row() {
    let single = lx_with(vec![question(
        "q",
        false,
        vec![option("A", "da", None), option("B", "db", None)],
    )]);
    let lay_single = computed(&single, surface(80, 30));
    assert_eq!(lay_single.tabs.len(), 0, "单题单选无顶部 tab");
    assert!(
        lay_single
            .rows
            .iter()
            .any(|r| matches!(r.kind, RowKind::OptionGap)),
        "选项间应有呼吸空行"
    );
    assert!(
        lay_single
            .rows
            .iter()
            .any(|r| matches!(r.kind, RowKind::OtherDivider)),
        "预设选项与 Other 之间应有轻虚线分隔"
    );
    // 2 个带描述选项 (4) + 1 选项空行 + 1 OtherDivider + 1 Other = 7 行。
    assert_eq!(lay_single.rows.len(), 7);

    let grid = paint(&single, surface(80, 30));
    let divider = lay_single
        .rows
        .iter()
        .find(|r| matches!(r.kind, RowKind::OtherDivider))
        .expect("divider");
    assert!(row_text(&grid, surface(80, 30), divider.rect.y).contains('┄'));

    let multi = lx_with(vec![question("q", true, vec![option("A", "da", None)])]);
    let lay_multi = computed(&multi, surface(80, 30));
    assert_eq!(lay_multi.tabs.len(), 2, "单题多选顶部显示题目与 Submit tab");
    // 1 个带描述选项 (2) + 1 OtherDivider + 1 Other = 4 行。
    assert_eq!(lay_multi.rows.len(), 4);
}

#[test]
fn multi_question_flow_uses_structured_submit_tab_review() {
    let mut lx = lx_with(vec![
        question("layout", false, vec![option("a", "d", None)]),
        question("theme", false, vec![option("b", "d", None)]),
    ]);
    lx.ask.as_mut().expect("ask").choose(0);
    {
        let ask = lx.ask.as_mut().expect("ask");
        assert!(ask.goto_tab(2));
        assert!(ask.is_confirm());
    }
    let area = surface(80, 30);
    let review = computed(&lx, area);
    assert!(
        review.rows.iter().all(|row| matches!(
            row.kind,
            RowKind::ReviewHeader { .. }
                | RowKind::ReviewQuestion { .. }
                | RowKind::ReviewAnswer { .. }
                | RowKind::ReviewGap
        )),
        "Submit 汇总 tab 仅渲染结构化问答回顾"
    );
    let grid = paint(&lx, area);
    let top_line = row_text(&grid, area, review.top_rule.y);
    assert!(
        top_line.contains("Ask · Review"),
        "Submit 汇总顶线显示 Review：{top_line:?}"
    );
    let q0_ans = review
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::ReviewAnswer { index: 0, line: 0 }))
        .expect("q0 answer");
    assert!(row_text(&grid, area, q0_ans.rect.y).contains("→ a"));
    let q1_ans = review
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::ReviewAnswer { index: 1, line: 0 }))
        .expect("q1 answer");
    assert!(row_text(&grid, area, q1_ans.rect.y).contains(a::ASK_NO_ANSWER));
}

#[test]
fn editing_expands_other_in_place_and_returns_the_cursor() {
    let mut lx = lx_with(sample());
    let width = computed(&lx, surface(80, 30)).options.width;
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.resize_editor(width.saturating_sub(ROW_PREFIX_OTHER), 3);
        ask.begin_edit();
        let editor = ask.editor_mut().expect("editor");
        let long = "第一行文字很长需要折行".repeat(6);
        for ch in long.chars() {
            editor.insert_char(ch);
        }
    }
    let area = surface(80, 30);
    let lay = computed(&lx, area);
    let others: Vec<&VisualRow> = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::Other { .. }))
        .collect();
    assert!(others.len() > 1, "编辑态必须原地展开成多行输入框");
    assert!(others.len() <= AskState::MAX_OTHER_EDIT_ROWS);
    let (cursor_row, cursor_column) = {
        let mut grid = Grid::new(area);
        draw(
            &mut grid,
            rect(area, &lx).expect("ask rect"),
            area.height,
            &lx,
            true,
        )
        .expect("编辑态光标")
    };
    assert!(
        others
            .iter()
            .any(|row| row.rect.contains((cursor_column, cursor_row).into())),
        "光标 {cursor_row},{cursor_column} 必须落在原地输入框内"
    );
}

#[test]
fn other_click_maps_back_to_the_active_editor_cell() {
    let mut lx = lx_with(sample());
    let area = surface(80, 30);
    let width = computed(&lx, area).options.width;
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.resize_editor(width.saturating_sub(ROW_PREFIX_OTHER), 3);
        ask.begin_edit();
        ask.editor_mut().expect("editor").insert_str("click me");
    }
    let lay = computed(&lx, area);
    let other = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::Other { line: 0 }))
        .expect("Other 行");
    let cell = ask_editor_cell_at(area, &lx, other.rect.x + ROW_PREFIX_OTHER + 2, other.rect.y)
        .expect("落在输入框正文");
    assert_eq!(cell, (0, 2));
    assert!(
        ask_editor_cell_at(area, &lx, other.rect.x + 1, other.rect.y).is_none(),
        "前缀列不属于输入框正文"
    );
}

#[test]
fn other_without_custom_text_stays_a_single_row() {
    let lx = lx_with(sample());
    let area = surface(80, 30);
    let lay = computed(&lx, area);
    let others = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::Other { .. }))
        .count();
    assert_eq!(others, 1);
    let grid = paint(&lx, area);
    let other = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::Other { .. }))
        .expect("Other 行");
    let row = row_text(&grid, area, other.rect.y);
    assert!(
        row.contains(a::ASK_OTHER_LABEL),
        "空态显示 Other...：{row:?}"
    );
}

#[test]
fn wheel_zone_targets_the_single_unified_list() {
    let lx = lx_with(sample());
    let area = surface(80, 30);
    let lay = computed(&lx, area);
    let preview = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::PreviewLine { line: 0, .. }))
        .expect("preview");
    assert_eq!(
        wheel_zone(area, &lx, preview.rect.x + 1, preview.rect.y),
        Some(AskWheelZone::Options)
    );
    assert_eq!(
        wheel_zone(area, &lx, lay.options.x + 1, lay.options.y),
        Some(AskWheelZone::Options)
    );
    assert_eq!(wheel_zone(area, &lx, 0, 0), None);
}

#[test]
fn explicit_viewport_wins_over_the_highlight_and_keeps_the_highlight_stable() {
    let options = (0..6)
        .map(|index| option(&format!("o{index}"), "desc", None))
        .collect();
    let mut lx = lx_with(vec![question("q", false, options)]);
    let area = surface(80, 20);
    let before = computed(&lx, area);
    assert!(
        before.content_rows > usize::from(before.options.height),
        "内容必须溢出"
    );
    assert_eq!(before.scroll, 0, "初始窗口跟随首个高亮");

    {
        let ask = lx.ask.as_mut().expect("ask");
        assert!(ask.scroll_viewport(
            1,
            before.scroll,
            before.content_rows,
            usize::from(before.options.height)
        ));
    }
    let after = computed(&lx, area);
    assert_eq!(after.scroll, 1, "窗口按显式视口滚动");
    let ask = lx.ask.as_ref().expect("ask");
    assert_eq!(ask.highlight[0], 0, "滚轮不得移动高亮");
    assert_eq!(ask.viewport(), Some(1));
    for row in &after.rows {
        if let Some(expected) = row.hit {
            assert_eq!(hit(area, &lx, row.rect.x + 1, row.rect.y), Some(expected));
        }
    }
}

#[test]
fn list_window_matches_the_rendered_geometry() {
    let mut q = question(
        "q",
        false,
        vec![
            option("a", "da", None),
            option("b", "db", None),
            option("c", "dc", None),
            option("d", "dd", None),
        ],
    );
    q.question = "很长的题干 ".repeat(40);
    let mut lx = lx_with(vec![q]);
    let area = surface(80, 16);
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.set_highlight(3);
    }
    let lay = computed(&lx, area);
    let (scroll, total, visible) = super::list_window(area, &lx).expect("list window");
    assert_eq!(scroll, lay.scroll);
    assert_eq!(total, lay.content_rows);
    assert_eq!(visible, usize::from(lay.options.height));
}

#[test]
fn overflow_draws_one_scrollbar_and_reserves_its_column() {
    let options = (0..8)
        .map(|index| option(&format!("o{index}"), "desc", None))
        .collect();
    let mut lx = lx_with(vec![question("q", true, options)]);
    lx.ask.as_mut().expect("ask").set_highlight(7);
    let area = surface(60, 20);
    let lay = computed(&lx, area);
    assert!(
        lay.content_rows > usize::from(lay.options.height),
        "必须溢出"
    );
    assert!(
        lay.rows
            .iter()
            .all(|row| row.rect.width == lay.options.width - 1),
        "溢出时右侧让出一列给滚动条"
    );
    let grid = paint(&lx, area);
    let thumb = (lay.options.y..lay.options.bottom())
        .filter(|y| grid.cell(lay.options.right() - 1, *y).ch == '▐')
        .count();
    assert!(thumb > 0, "列表右侧必须画出唯一的滚动条");
}

#[test]
fn preview_scrolls_together_with_the_options_through_the_same_viewport() {
    let mut options: Vec<AskOption> = (0..6)
        .map(|index| option(&format!("o{index}"), "desc", None))
        .collect();
    options[0].preview = Some(
        (0..15)
            .map(|i| format!("P{i}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let mut lx = lx_with(vec![question("q", false, options)]);
    let area = surface(60, 20);
    let before = computed(&lx, area);
    assert!(
        before.content_rows > usize::from(before.options.height),
        "内容必须溢出"
    );
    // 高亮项 0 首行优先置顶可见，超长预览末行 P14 在视口外。
    assert!(
        before
            .rows
            .iter()
            .any(|row| matches!(row.kind, RowKind::OptionLabel { index: 0, line: 0 })),
        "超长预览时高亮项标题必须保持可见"
    );
    assert!(
        !before
            .rows
            .iter()
            .any(|row| matches!(row.kind, RowKind::PreviewLine { line: 14, .. }))
    );
    {
        let ask = lx.ask.as_mut().expect("ask");
        assert!(ask.scroll_viewport(
            10,
            before.scroll,
            before.content_rows,
            usize::from(before.options.height)
        ));
    }
    let after = computed(&lx, area);
    let line = after
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::PreviewLine { line: 14, .. }))
        .expect("滚动后预览末行进入同一个视口");
    let grid = paint(&lx, area);
    assert!(row_text(&grid, area, line.rect.y).contains("P14"));
    assert_eq!(lx.ask.as_ref().expect("ask").highlight[0], 0);
}

#[test]
fn ask_editor_width_matches_draw_other_content_width_without_clipping_line_ends() {
    let mut lx = lx_with(sample());
    let pane_rect = Rect::new(0, 0, 42, 30);
    let area = crate::tiling::pane_inner_rect(pane_rect);
    let (editor_w, editor_rows) = crate::tiling::lx_ask_editor_size(pane_rect);
    assert_eq!(editor_rows, AskState::MAX_OTHER_EDIT_ROWS as u16);

    let exact_w = editor_content_width(area, &lx).expect("editor content width");
    assert_eq!(
        editor_w, exact_w,
        "lx_ask_editor_size 宽度必须与无滚动条时的 draw_other content_w 一致"
    );

    let first_line = "A".repeat(usize::from(exact_w));
    let second_line = "TAIL";
    let full = format!("{first_line}{second_line}");
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.resize_editor(editor_w, editor_rows);
        ask.begin_edit();
        ask.editor_mut().expect("editor").insert_str(&full);
    }

    let lay = computed(&lx, area);
    let other_rows: Vec<&VisualRow> = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::Other { .. }))
        .collect();
    assert_eq!(other_rows.len(), 2);
    assert_eq!(
        other_rows[0].rect.width.saturating_sub(ROW_PREFIX_OTHER),
        exact_w
    );

    let grid = paint(&lx, area);
    let mut rendered = String::new();
    for row in &other_rows {
        let line = row_text(&grid, area, row.rect.y);
        let content: String = line
            .chars()
            .skip(usize::from(row.rect.x - area.x + ROW_PREFIX_OTHER))
            .take(usize::from(exact_w))
            .collect();
        rendered.push_str(content.trim_end());
    }
    assert_eq!(rendered, full);
}

#[test]
fn clicking_top_visible_line_of_four_line_other_keeps_sliding_window_stable() {
    let mut lx = lx_with(sample());
    let area = surface(60, 30);
    let content_w = editor_content_width(area, &lx).expect("content width");
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.resize_editor(content_w, 3);
        ask.begin_edit();
        ask.editor_mut()
            .expect("editor")
            .insert_str("row0\nrow1\nrow2\nrow3");
    }
    assert_eq!(other_window(lx.ask.as_ref().expect("ask")), (1, 3));

    let lay = computed(&lx, area);
    let top_other = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::Other { line: 0 }))
        .expect("top visible other row");
    let (visual_row, col) = ask_editor_cell_at(
        area,
        &lx,
        top_other.rect.x + ROW_PREFIX_OTHER + 1,
        top_other.rect.y,
    )
    .expect("hit top visible other row");
    assert_eq!(visual_row, 1, "顶部可见行对应第 1 个视觉行");

    {
        let editor = lx.ask.as_mut().expect("ask").editor_mut().expect("editor");
        editor.begin_text_selection(visual_row, col);
    }
    assert_eq!(other_window(lx.ask.as_ref().expect("ask")), (1, 3));
}

#[test]
fn cursor_cell_never_lands_on_footer_and_drag_cell_clamps_to_other_bounds() {
    let mut q = question(
        "q",
        false,
        (0..5)
            .map(|i| option(&format!("o{i}"), "desc", None))
            .collect(),
    );
    q.options[0].preview = Some("p1\np2\np3\np4\np5".into());
    let mut lx = lx_with(vec![q]);
    let area = surface(60, 14);
    let content_w = editor_content_width(area, &lx).expect("content width");
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.resize_editor(content_w, 3);
        ask.begin_edit();
        ask.editor_mut().expect("editor").insert_str("line0\nline1");
    }
    let lay = computed(&lx, area);
    let visible = usize::from(lay.options.height);
    let other0_idx = rows_model(
        lx.ask.as_ref().expect("ask"),
        lay.row_width,
        lay.preview_option,
        lay.preview_lines.len(),
    )
    .iter()
    .position(|kind| matches!(kind, RowKind::Other { line: 0 }))
    .expect("other0");
    let start = (other0_idx + 1).saturating_sub(visible);
    lx.ask.as_mut().expect("ask").viewport = Some(start);
    let lay = computed(&lx, area);
    let cursor = cursor_cell(&lay, lx.ask.as_ref().expect("ask"), true);
    assert!(cursor.is_none_or(|(y, _)| y < lay.footer.y));

    lx.ask.as_mut().expect("ask").viewport = None;
    let lay = computed(&lx, area);
    let first_other = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::Other { line: 0 }))
        .expect("first other");
    let last_other = lay
        .rows
        .iter()
        .rev()
        .find(|row| matches!(row.kind, RowKind::Other { .. }))
        .expect("last other");
    assert_eq!(ask_editor_drag_cell_at(area, &lx, 0, 0), Some((0, 0)));
    assert_eq!(
        ask_editor_drag_cell_at(area, &lx, 999, 999),
        Some((
            1,
            usize::from(
                last_other
                    .rect
                    .right()
                    .saturating_sub(first_other.rect.x + ROW_PREFIX_OTHER)
            )
        ))
    );
}

#[test]
fn preview_box_diagram_aligns_misaligned_borders_without_outer_frame() {
    let lx = lx_with(vec![question(
        "layout",
        false,
        vec![option(
            "panel",
            "box preview",
            Some("┌Panel──┐\n│ alpha\n│ beta |\n└───────┘"),
        )],
    )]);
    let area = surface(60, 24);
    let lay = computed(&lx, area);
    let preview_rows: Vec<&VisualRow> = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::PreviewLine { .. }))
        .collect();
    assert_eq!(preview_rows.len(), 4);

    let grid = paint(&lx, area);
    let indent = preview_indent(preview_rows[0].rect.width);
    let inner_x = preview_rows[0].rect.x + indent;
    let expected = ["┌Panel──┐", "│ alpha │", "│ beta  │", "└───────┘"];
    for (row, want) in preview_rows.iter().zip(expected) {
        let rendered = row_text(&grid, row.rect, row.rect.y);
        assert_eq!(
            rendered.trim(),
            want,
            "无外层框线包裹时每行应只有原字符图本身：{rendered:?}"
        );
        assert_eq!(grid.cell(inner_x, row.rect.y).style, style::md_read_rule());
        assert_eq!(
            grid.cell(inner_x + 8, row.rect.y).style,
            style::md_read_rule()
        );
    }
    assert_eq!(grid.cell(inner_x + 2, preview_rows[1].rect.y).ch, 'a');
    assert_eq!(
        grid.cell(inner_x + 2, preview_rows[1].rect.y).style,
        style::md_read_body()
    );
}

#[test]
fn preview_fenced_diagram_strips_fence_lines_in_rows_model_and_grid() {
    let fenced = "```text\n┌──┐\n│a│\n└──┘\n```";
    let lx = lx_with(vec![question(
        "layout",
        false,
        vec![option("fenced", "with fence", Some(fenced))],
    )]);
    let area = surface(60, 24);
    let lay = computed(&lx, area);
    let preview_rows: Vec<&VisualRow> = lay
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::PreviewLine { .. }))
        .collect();
    assert_eq!(preview_rows.len(), 3);

    let grid = paint(&lx, area);
    for (row, want) in preview_rows.iter().zip(["┌──┐", "│a │", "└──┘"]) {
        assert!(row_text(&grid, row.rect, row.rect.y).contains(want));
    }
}

#[test]
fn ask_layout_caches_preview_lines_once_and_skips_confirm_step() {
    let mut lx = lx_with(vec![
        question(
            "layout",
            false,
            vec![
                option("box", "preview", Some("┌──┐\n│\tx│\n└──┘")),
                option("plain", "no preview", None),
            ],
        ),
        question("theme", false, vec![option("dark", "d", None)]),
    ]);
    let area = surface(60, 24);
    let lay = computed(&lx, area);
    assert_eq!(
        lay.preview_lines
            .iter()
            .map(MdLine::text)
            .collect::<Vec<_>>(),
        vec!["┌────┐", "│   x│", "└────┘"],
    );
    let grid = paint(&lx, area);
    let first_preview = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::PreviewLine { line: 0, .. }))
        .expect("preview row 0");
    assert!(row_text(&grid, area, first_preview.rect.y).contains("┌────┐"));

    {
        let ask = lx.ask.as_mut().expect("ask");
        assert!(ask.goto_tab(2));
        assert!(ask.is_confirm());
    }
    let confirm_lay = computed(&lx, area);
    assert!(confirm_lay.preview_lines.is_empty());
}

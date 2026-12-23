//! 工具折叠摘要组（大折叠）展开内容背景色端到端回归测试（对应 `design.md` §7 T2–T13）。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::*;
use crate::app::selection::Selection;
use crate::app::state::{CardSection, LxCompact};
use crate::tiling::PaneId;
use crate::ui::main_content::lx::grid::{CONTINUATION, Grid};
use crate::ui::main_content::lx::history::{HistorySource, HistorySurface, render_source};

fn summary_bg_color() -> Color {
    let bg = style::chat_summary_expanded_bg()
        .bg
        .expect("chat_summary_expanded_bg must define bg");
    assert_eq!(bg, Color::Indexed(235));
    bg
}

fn assert_row_bg_and_scrollbar(buf: &Buffer, area: Rect, row: u16, content_bg: Color) {
    let content = content_rect(area);
    let y = area.y + row;
    for x in content.x..content.right() {
        assert_eq!(
            buf[(x, y)].bg,
            content_bg,
            "row {row} col {x} expected bg {content_bg:?}, got {:?}",
            buf[(x, y)].bg
        );
    }
    if area.width > SCROLLBAR_COLUMNS {
        let scrollbar_x = area.right() - 1;
        assert_eq!(
            buf[(scrollbar_x, y)].bg,
            Color::Reset,
            "row {row} scrollbar col {scrollbar_x} must stay transparent"
        );
    }
}

fn render_grid_for_source(area: Rect, source: HistorySource<'_>, scroll: usize) -> Grid {
    let mut grid = Grid::new(area);
    let mut cache = PaneCache::default();
    render_source(&mut grid, area, source, scroll, &mut cache);
    grid
}

fn find_char_col(buf: &Buffer, area: Rect, row: u16, target: char) -> Option<u16> {
    let y = area.y + row;
    (area.x..area.right()).find(|&x| buf[(x, y)].symbol().starts_with(target))
}

#[test]
fn collapsed_summary_has_no_background() {
    let area = Rect::new(0, 0, 80, 8);
    let lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![cmd(0, "c1", Done, Some(0))],
    )]);
    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert!(
        snap.summary_expanded_ranges.is_empty(),
        "折叠态不得记录展开区间"
    );

    let buf = render_buf(&lx, area);
    assert!(row_text(&buf, area, 0).starts_with("» Ran 1 command"));
    for row in 0..area.height {
        assert_row_bg_and_scrollbar(&buf, area, row, Color::Reset);
    }
}

#[test]
fn expanded_summary_tints_body_only_and_keeps_header_and_outer_spacers_transparent() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, text_part("lead answer")),
            cmd(1, "c1", Done, Some(0)),
            gen_tool(2, "e1", "edit"),
            part(3, text_part("final answer")),
        ],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "c1"));

    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert_eq!(snap.summary_expanded_ranges.len(), 1);
    let range = &snap.summary_expanded_ranges[0];
    let (body_start, body_end) = (range.body_start, range.body_end);
    assert!(body_end > body_start);

    let buf = render_buf(&lx, area);
    let lines = render_lines(&lx, area);
    let header_row = lines
        .iter()
        .position(|line| line.starts_with("« Ran 1 command"))
        .expect("expanded header row");
    assert_eq!(
        body_start,
        header_row + 1,
        "摘要头紧贴展开内容，头与首块之间无空行"
    );

    // 组前正文与组前空行保持透明。
    assert_eq!(lines[0], "● lead answer");
    assert_row_bg_and_scrollbar(&buf, area, 0, Color::Reset);
    assert_row_bg_and_scrollbar(&buf, area, 1, Color::Reset);

    // 摘要头行保持透明。
    assert_row_bg_and_scrollbar(
        &buf,
        area,
        u16::try_from(header_row).expect("header row"),
        Color::Reset,
    );

    // 展开内容区从第 0 列铺满至滚动条左侧，滚动条列透明。
    let tinted = summary_bg_color();
    for row in body_start..body_end {
        assert_row_bg_and_scrollbar(&buf, area, u16::try_from(row).expect("body row"), tinted);
    }

    // 组后空行、外部 Edit 卡与正文全部保持透明。
    for row in body_end..snap.total_rows {
        assert_row_bg_and_scrollbar(
            &buf,
            area,
            u16::try_from(row).expect("outer row"),
            Color::Reset,
        );
    }
    assert!(lines[body_end].is_empty(), "组后必须保留透明分隔空行");
    assert!(lines[body_end + 1].starts_with("■ Edit"));
    assert!(lines.iter().any(|line| line == "● final answer"));
}

#[test]
fn expanded_summary_continuously_tints_internal_spacers_and_grouped_tool_separators() {
    let area = Rect::new(0, 0, 80, 20);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("internal thought", 1_000, 1_500)),
            rd(1, "r1", Done),
            cmd(2, "c1", Done, Some(0)),
            cmd(3, "c2", Done, Some(0)),
        ],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "r1"));

    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert_eq!(snap.summary_expanded_ranges.len(), 1);
    let range = &snap.summary_expanded_ranges[0];
    let (body_start, body_end) = (range.body_start, range.body_end);

    let buf = render_buf(&lx, area);
    let lines = render_lines(&lx, area);
    assert!(lines[0].starts_with("« "));
    assert_row_bg_and_scrollbar(&buf, area, 0, Color::Reset);

    // 验证内部确实存在块间空行与多行合并组 `  │` 分隔行，且全部连续铺底。
    let body_lines = &lines[body_start..body_end];
    assert!(
        body_lines.iter().any(|line| line.is_empty()),
        "组内块间应存在分隔空行: {body_lines:?}"
    );
    assert!(
        body_lines.iter().any(|line| line.trim_end() == "  │"),
        "组内多行 Run command x2 合并组应存在 `  │` 分隔行: {body_lines:?}"
    );

    let tinted = summary_bg_color();
    for row in body_start..body_end {
        assert_row_bg_and_scrollbar(&buf, area, u16::try_from(row).expect("row"), tinted);
    }
    assert_row_bg_and_scrollbar(
        &buf,
        area,
        u16::try_from(body_end).expect("trailing spacer"),
        Color::Reset,
    );
}

#[test]
fn multiline_expanded_header_stays_transparent_while_body_is_tinted() {
    // 窄宽迫使摘要头折为 2..=3 行。
    let area = Rect::new(0, 0, 28, 22);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(0, timed_reasoning_part("thinking", 1_000, 1_900)),
            rd(1, "r1", Done),
            srch(2, "s1", Done),
            cmd(3, "c1", Fail, Some(1)),
            mcp(4, "m1", "mcp__codegraph__explore", "codegraph", Done),
        ],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "r1"));

    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert_eq!(snap.summary_expanded_ranges.len(), 1);
    let range = &snap.summary_expanded_ranges[0];
    let (body_start, body_end) = (range.body_start, range.body_end);
    assert!(
        body_start >= 2,
        "窄宽下摘要头必须占 >= 2 行，实际 body_start={body_start}"
    );

    let buf = render_buf(&lx, area);
    let lines = render_lines(&lx, area);
    assert!(lines[0].starts_with("« "));
    for header_row in 0..body_start {
        assert_row_bg_and_scrollbar(
            &buf,
            area,
            u16::try_from(header_row).expect("header row"),
            Color::Reset,
        );
    }
    let tinted = summary_bg_color();
    for body_row in body_start..body_end {
        assert_row_bg_and_scrollbar(
            &buf,
            area,
            u16::try_from(body_row).expect("body row"),
            tinted,
        );
    }
}

#[test]
fn expanded_summary_preserves_foreground_styles_and_wide_char_continuation_bg() {
    let area = Rect::new(0, 0, 80, 24);
    let mut ok_cmd = cmd(0, "c-ok", Done, Some(0));
    if let AssistantStepView::Tool { call, .. } = &mut ok_cmd
        && let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut()
    {
        view.command = "echo 中文测试".into();
        view.output_tail = "完成".into();
    }
    let fail_cmd = cmd(2, "c-fail", Fail, Some(1));

    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![ok_cmd, srch(1, "s1", Done), fail_cmd],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "c-ok"));
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 0;

    let tinted = summary_bg_color();
    let mut cache = PaneCache::default();
    let geom = lx_ui::content_geom(area, &lx, &mut cache).expect("content geom");
    let grid = render_grid_for_source(geom.rect, HistorySource::from(&lx), 0);

    // 通过生产路径 `lx_ui::render` 检查 Buffer（含宽字符 CONTINUATION 与样式）。
    let mut prod_buf = Buffer::empty(area);
    let _ = lx_ui::render(area, &mut prod_buf, &lx, true, None, &mut cache);

    let lines = (0..geom.rect.height)
        .map(|row| row_text(&prod_buf, geom.rect, row))
        .collect::<Vec<_>>();
    let ok_header = lines
        .iter()
        .position(|line| line.trim_end() == "■ Run command")
        .expect("ok command header");
    let cmd_line = lines
        .iter()
        .position(|line| line.contains("echo 中文测试"))
        .expect("chinese command line");
    let output_line = cmd_line + 1;
    let fail_header = lines
        .iter()
        .position(|line| line.starts_with("■ Run command · failed"))
        .expect("failed command header");

    // 成功方块保留绿色前景 + Indexed 235 底色。
    let ok_mark = &prod_buf[(
        geom.rect.x,
        geom.rect.y + u16::try_from(ok_header).expect("y"),
    )];
    assert_eq!(ok_mark.symbol(), "■");
    assert_eq!(Some(ok_mark.fg), style::chat_step_mark_done().fg);
    assert_eq!(ok_mark.bg, tinted);

    // 失败方块保留红色前景 + Indexed 235 底色。
    let fail_mark = &prod_buf[(
        geom.rect.x,
        geom.rect.y + u16::try_from(fail_header).expect("y"),
    )];
    assert_eq!(fail_mark.symbol(), "■");
    assert_eq!(Some(fail_mark.fg), style::agent_fail().fg);
    assert_eq!(fail_mark.bg, tinted);

    // 折叠输出保留 DIM 修饰符 + Indexed 235 底色。
    let out_col = find_char_col(
        &prod_buf,
        geom.rect,
        u16::try_from(output_line).expect("y"),
        '完',
    )
    .expect("output char");
    let out_cell = &prod_buf[(
        out_col,
        geom.rect.y + u16::try_from(output_line).expect("y"),
    )];
    assert!(out_cell.modifier.contains(Modifier::DIM));
    assert_eq!(out_cell.bg, tinted);

    // 宽字符主格与 CONTINUATION 格均写入 Indexed 235 底色。
    let cjk_col = find_char_col(
        &prod_buf,
        geom.rect,
        u16::try_from(cmd_line).expect("y"),
        '中',
    )
    .expect("cjk char");
    let cjk_y = geom.rect.y + u16::try_from(cmd_line).expect("y");
    assert_eq!(grid.cell(cjk_col, cjk_y).ch, '中');
    assert_eq!(grid.cell(cjk_col, cjk_y).style.bg, Some(tinted));
    assert_eq!(grid.cell(cjk_col + 1, cjk_y).ch, CONTINUATION);
    assert_eq!(grid.cell(cjk_col + 1, cjk_y).style.bg, Some(tinted));
    assert_eq!(prod_buf[(cjk_col, cjk_y)].bg, tinted);
    assert_eq!(
        prod_buf[(cjk_col + 1, cjk_y)].diff_option,
        CellDiffOption::Skip
    );
    assert_eq!(prod_buf[(cjk_col + 1, cjk_y)].bg, tinted);
}

#[test]
fn nested_thought_and_command_expansion_keeps_uniform_single_layer_bg() {
    let area = Rect::new(0, 0, 80, 22);
    let mut multi_cmd = cmd(1, "c1", Done, Some(0));
    if let AssistantStepView::Tool { call, .. } = &mut multi_cmd
        && let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut()
    {
        view.output_tail = (1..=6)
            .map(|i| format!("line-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
    }

    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            part(
                0,
                timed_reasoning_part("thought line 1\nthought line 2", 1_000, 1_500),
            ),
            multi_cmd,
        ],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    lx.chat.toggle_reasoning(0, 0);
    assert!(lx.chat.toggle_section("m1", "c1", CardSection::Output));

    let snap = cache().snapshot(content_rect(area).width, &lx);
    assert_eq!(snap.summary_expanded_ranges.len(), 1);
    let range = &snap.summary_expanded_ranges[0];
    let (body_start, body_end) = (range.body_start, range.body_end);

    let buf = render_buf(&lx, area);
    let lines = render_lines(&lx, area);
    let joined = lines[body_start..body_end].join("\n");
    assert!(joined.contains("thought line 1"));
    assert!(joined.contains("thought line 2"));
    assert!(joined.contains("line-1"));
    assert!(joined.contains("line-6"));

    // 二次展开的思考正文与命令输出保持单层统一 Indexed 235。
    let tinted = summary_bg_color();
    assert_row_bg_and_scrollbar(&buf, area, 0, Color::Reset);
    for row in body_start..body_end {
        assert_row_bg_and_scrollbar(&buf, area, u16::try_from(row).expect("row"), tinted);
    }
    assert_row_bg_and_scrollbar(
        &buf,
        area,
        u16::try_from(body_end).expect("spacer"),
        Color::Reset,
    );
}

#[test]
fn scrolled_viewport_tints_visible_body_even_when_header_is_above_viewport() {
    let area = Rect::new(0, 0, 80, 8);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![
            rd(0, "r1", Done),
            cmd(1, "c1", Done, Some(0)),
            cmd(2, "c2", Done, Some(0)),
            part(3, text_part("after answer")),
        ],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "r1"));

    let snap = cache().snapshot(content_rect(area).width, &lx);
    let range = &snap.summary_expanded_ranges[0];
    let (body_start, body_end) = (range.body_start, range.body_end);
    assert!(body_end - body_start >= 5);

    // 滚动使 `« ...` 摘要头与展开体前 3 行移出视口上方，仅露出后段 + 组外正文。
    let scroll = body_start + 3;
    let mut buf = Buffer::empty(area);
    lx_ui::render_history_for_test(area, &mut buf, &lx, scroll);

    let tinted = summary_bg_color();
    let visible_body_rows = body_end - scroll;
    for row in 0..visible_body_rows {
        assert_row_bg_and_scrollbar(&buf, area, u16::try_from(row).expect("vis body"), tinted);
    }
    let after_spacer = u16::try_from(visible_body_rows).expect("spacer");
    assert_row_bg_and_scrollbar(&buf, area, after_spacer, Color::Reset);
    let answer_row = after_spacer + 1;
    assert_eq!(row_text(&buf, area, answer_row), "● after answer");
    assert_row_bg_and_scrollbar(&buf, area, answer_row, Color::Reset);
}

#[test]
fn streaming_running_expanded_summary_shows_bg_and_grows_with_new_steps() {
    let area = Rect::new(0, 0, 80, 18);
    let mut lx = lx_with(vec![msg("m1", "streaming", vec![cmd(0, "c1", Run, None)])]);
    assert!(lx.chat.toggle_summary_group("m1", "c1"));

    let mut c = cache();
    let snap1 = c.snapshot(content_rect(area).width, &lx);
    assert_eq!(snap1.summary_expanded_ranges.len(), 1);
    let (start1, end1) = (
        snap1.summary_expanded_ranges[0].body_start,
        snap1.summary_expanded_ranges[0].body_end,
    );
    let mut grid1 = Grid::new(area);
    lx_ui::history::render(&mut grid1, area, &lx, 0, &mut c);
    let tinted = summary_bg_color();
    for row in start1..end1 {
        assert_eq!(
            grid1.cell(0, u16::try_from(row).expect("r")).style.bg,
            Some(tinted)
        );
    }

    // 流式追加新工具后缓存重建，区间增长并继续全量铺底。
    lx.chat.messages[0].steps.push(rd(1, "r2", Done));
    let snap2 = c.snapshot(content_rect(area).width, &lx);
    assert_eq!(snap2.summary_expanded_ranges.len(), 1);
    let (start2, end2) = (
        snap2.summary_expanded_ranges[0].body_start,
        snap2.summary_expanded_ranges[0].body_end,
    );
    assert_eq!(start2, start1);
    assert!(end2 > end1, "新增工具后展开区间必须增长");

    let mut grid2 = Grid::new(area);
    lx_ui::history::render(&mut grid2, area, &lx, 0, &mut c);
    for row in start2..end2 {
        assert_eq!(
            grid2
                .cell(
                    content_rect(area).right() - 1,
                    u16::try_from(row).expect("r")
                )
                .style
                .bg,
            Some(tinted)
        );
    }
}

#[test]
fn collapsing_summary_clears_background_immediately() {
    let area = Rect::new(0, 0, 80, 12);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![cmd(0, "c1", Done, Some(0))],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "c1"));

    let mut c = cache();
    let snap_expanded = c.snapshot(content_rect(area).width, &lx);
    assert_eq!(snap_expanded.summary_expanded_ranges.len(), 1);
    let mut grid_expanded = Grid::new(area);
    lx_ui::history::render(&mut grid_expanded, area, &lx, 0, &mut c);
    assert_eq!(grid_expanded.cell(0, 1).style.bg, Some(summary_bg_color()));

    // 再次收起后区间清空，整屏不留任何底色残留。
    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    let snap_collapsed = c.snapshot(content_rect(area).width, &lx);
    assert!(snap_collapsed.summary_expanded_ranges.is_empty());

    let mut grid_collapsed = Grid::new(area);
    lx_ui::history::render(&mut grid_collapsed, area, &lx, 0, &mut c);
    for row in 0..area.height {
        for x in area.x..area.right() {
            assert_eq!(
                grid_collapsed.cell(x, row).style.bg,
                None,
                "收起后 row={row} col={x} 不得残留底色"
            );
        }
    }
    let buf_collapsed = render_buf(&lx, area);
    for row in 0..area.height {
        assert_row_bg_and_scrollbar(&buf_collapsed, area, row, Color::Reset);
    }
}

#[test]
fn subagent_and_btw_surfaces_apply_same_expanded_summary_bg() {
    let area = Rect::new(0, 0, 80, 12);
    let content = content_rect(area);
    let mut chat = LxChat::new();
    chat.messages = vec![msg("m1", "complete", vec![cmd(0, "c1", Done, Some(0))])];
    assert!(chat.toggle_summary_group("m1", "c1"));
    let compact = LxCompact::default();
    let tinted = summary_bg_color();

    for surface in [HistorySurface::Subagent, HistorySurface::Btw] {
        let source = HistorySource::from_chat(&chat, &compact).with_surface(surface);
        let grid = render_grid_for_source(area, source, 0);
        assert_eq!(grid.cell(0, 0).style.bg, None, "{surface:?} 摘要头必须透明");
        for row in 1..=3u16 {
            for x in content.x..content.right() {
                assert_eq!(
                    grid.cell(x, row).style.bg,
                    Some(tinted),
                    "{surface:?} 展开内容 row={row} col={x} 必须铺底"
                );
            }
            assert_eq!(
                grid.cell(area.right() - 1, row).style.bg,
                None,
                "{surface:?} 滚动条列必须透明"
            );
        }
        assert_eq!(grid.cell(0, 4).style.bg, None, "{surface:?} 组后空行透明");
    }
}

#[test]
fn tint_row_bg_if_unset_preserves_existing_cell_bg_and_modifiers() {
    let area = Rect::new(0, 0, 8, 2);
    let mut grid = Grid::new(area);
    grid.put(
        0,
        0,
        "A",
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
    );
    grid.put(
        1,
        0,
        "B",
        Style::default()
            .fg(Color::White)
            .bg(Color::Indexed(24))
            .add_modifier(Modifier::DIM),
    );

    grid.tint_row_bg_if_unset(0, 0, 8, style::chat_summary_expanded_bg());

    let tinted = summary_bg_color();
    let cell_a = grid.cell(0, 0);
    assert_eq!(cell_a.ch, 'A');
    assert_eq!(cell_a.style.fg, Some(Color::Green));
    assert_eq!(cell_a.style.bg, Some(tinted));
    assert!(cell_a.style.add_modifier.contains(Modifier::BOLD));

    let cell_b = grid.cell(1, 0);
    assert_eq!(cell_b.ch, 'B');
    assert_eq!(cell_b.style.fg, Some(Color::White));
    assert_eq!(cell_b.style.bg, Some(Color::Indexed(24)));
    assert!(cell_b.style.add_modifier.contains(Modifier::DIM));

    for x in 2..8 {
        assert_eq!(grid.cell(x, 0).style.bg, Some(tinted));
    }
    for x in 0..8 {
        assert_eq!(grid.cell(x, 1).style.bg, None);
    }
}

#[test]
fn selection_copy_text_unchanged_inside_expanded_summary_bg() {
    let area = Rect::new(0, 0, 80, 12);
    let mut lx = lx_with(vec![msg(
        "m1",
        "complete",
        vec![cmd(0, "c1", Done, Some(0))],
    )]);
    assert!(lx.chat.toggle_summary_group("m1", "c1"));
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 0;

    let sel = Selection::text_range(PaneId::from_raw_for_test(1), (1, 0), (2, 79));
    let mut c = PaneCache::default();
    let geom = lx_ui::content_geom(area, &lx, &mut c).expect("content geom");
    let mut buf = Buffer::empty(area);
    let _ = lx_ui::render(area, &mut buf, &lx, true, Some(&sel), &mut c);

    let tinted = summary_bg_color();
    assert_eq!(buf[(geom.rect.x, geom.rect.y + 1)].bg, tinted);
    assert!(
        !buf[(geom.rect.x, geom.rect.y + 1)]
            .modifier
            .contains(Modifier::REVERSED),
        "左侧 2 列步骤标记槽不得被选区反显"
    );
    assert!(
        buf[(geom.rect.x + 2, geom.rect.y + 1)]
            .modifier
            .contains(Modifier::REVERSED),
        "正文列在展开灰底上仍正常反显"
    );
    assert!(
        !buf[(geom.rect.right(), geom.rect.y + 1)]
            .modifier
            .contains(Modifier::REVERSED),
        "滚动条列不得被选区反显"
    );

    let copied = lx_ui::copy_text(area, &lx, ((1, 0), (2, 78)), &mut c);
    assert!(copied.contains("Run command"), "{copied:?}");
    assert!(copied.contains("cargo check"), "{copied:?}");
}

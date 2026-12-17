//! 单元测试；仅测试构建编译。
use super::*;
use ratatui::layout::Rect;
use ratatui::style::Color;

fn bordered_row_buffer(width: u16) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, width, 1));
    for x in 0..width {
        let sym = if x == 0 {
            "┌"
        } else if x + 1 == width {
            "┐"
        } else {
            "─"
        };
        buf[(x, 0)].set_symbol(sym);
    }
    buf
}

fn row_string(buf: &Buffer, width: u16) -> String {
    (0..width)
        .filter_map(|x| {
            let cell = &buf[(x, 0)];
            (cell.diff_option != CellDiffOption::Skip).then_some(cell.symbol())
        })
        .collect()
}

#[test]
fn left_and_right_spans_align_flush_with_corners_without_outer_padding() {
    let mut buf = bordered_row_buffer(24);
    let style = Style::default().fg(Color::Cyan);
    let used = paint_left_spans(
        &mut buf,
        left_padded_start(0),
        0,
        24 - 1 - EDGE_DASHES,
        &[("Title", style)],
    );
    assert_eq!(used, 5);
    let min_x = left_padded_start(0) + used + 1;
    let right_used = paint_right_spans(
        &mut buf,
        min_x,
        24 - 1 - EDGE_DASHES,
        0,
        &[("agent:", style), ("claude", Style::default())],
    );
    assert_eq!(right_used, 12);
    assert_eq!(row_string(&buf, 24), "┌Title─────agent:claude┐");
    assert_eq!(buf[(1, 0)].symbol(), "T");
    assert_eq!(buf[(22, 0)].symbol(), "e");
    assert_eq!(buf[(23, 0)].symbol(), "┐");
}

#[test]
fn narrow_budget_omits_text_without_corrupting_corners_or_left_title() {
    let mut buf = bordered_row_buffer(8);
    let used = paint_left_spans(
        &mut buf,
        left_padded_start(0),
        0,
        8 - 1 - EDGE_DASHES,
        &[("LongTitle", Style::default())],
    );
    assert_eq!(used, 0);
    assert_eq!(row_string(&buf, 8), "┌──────┐");

    let right_used = paint_right_spans(&mut buf, 6, 7, 0, &[("ok", Style::default())]);
    assert_eq!(right_used, 0);
    assert_eq!(row_string(&buf, 8), "┌──────┐");
}

#[test]
fn cjk_wide_chars_set_skip_diff_option_on_continuation_cells() {
    let mut buf = bordered_row_buffer(12);
    let used = paint_left_spans(
        &mut buf,
        left_padded_start(0),
        0,
        12 - 1 - EDGE_DASHES,
        &[("中文", Style::default())],
    );
    assert_eq!(used, 4);
    assert_eq!(buf[(1, 0)].symbol(), "中");
    assert_eq!(buf[(1, 0)].diff_option, CellDiffOption::None);
    assert_eq!(buf[(2, 0)].diff_option, CellDiffOption::Skip);
    assert_eq!(buf[(3, 0)].symbol(), "文");
    assert_eq!(buf[(3, 0)].diff_option, CellDiffOption::None);
    assert_eq!(buf[(4, 0)].diff_option, CellDiffOption::Skip);
    assert_eq!(row_string(&buf, 12), "┌中文──────┐");
}

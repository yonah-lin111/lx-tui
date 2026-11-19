//! 边框/分割线内嵌文字统一绘制与宽度几何辅助（方案 A：`─ 文字 ─`）。
//!
//! 规则：左右拐角/边缘内侧恒保留 `EDGE_DASHES = 1` 列横线 `─`，文字段左右各留 `TEXT_PAD = 1` 列空格。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 边框文字与左右拐角/边缘之间保留的横线列数（1 列 `─`）。
pub const EDGE_DASHES: u16 = 1;
/// 边框文字左右两侧各自的包裹空格数（1 列 `' '`）。
pub const TEXT_PAD: u16 = 1;

/// 左侧内嵌文字包裹区起点：`outer_x + 1(角) + 1(─) = outer_x + 2`。
pub const fn left_padded_start(outer_x: u16) -> u16 {
    outer_x.saturating_add(1 + EDGE_DASHES)
}

/// 左侧内嵌文字在含双角外框宽度下的最大纯文显示列数：
/// 扣除左角(1) + 左 `─`(1) + 左空格(1) + 右空格(1) + 右 `─`(1) + 右角(1) = 6。
pub const fn max_left_content_width(outer_width: u16) -> usize {
    outer_width.saturating_sub(2 + 2 * EDGE_DASHES + 2 * TEXT_PAD) as usize
}

/// 在水平线 `y` 上，自 `start_x` 起左对齐绘制 ` <spans> `（左右各 1 空格），
/// 严格限制不超过 `limit_x`（右开区间，调用方传入右角前 1 列或右侧按钮左缘）；
/// 返回实际占用的总显示宽度（含两侧空格），空间不足或内容为空时返回 0。
pub fn paint_left_spans(
    buf: &mut Buffer,
    start_x: u16,
    y: u16,
    limit_x: u16,
    spans: &[(&str, Style)],
    pad_style: Style,
) -> u16 {
    let content_w: u16 = spans
        .iter()
        .map(|(s, _)| u16::try_from(s.width()).unwrap_or(u16::MAX))
        .fold(0u16, u16::saturating_add);
    let total_w = content_w.saturating_add(TEXT_PAD * 2);
    if content_w == 0 || start_x.saturating_add(total_w) > limit_x {
        return 0;
    }
    let mut x = paint_str(buf, start_x, y, " ", pad_style, limit_x);
    for (text, st) in spans {
        x = paint_str(buf, x, y, text, *st, limit_x);
    }
    paint_str(buf, x, y, " ", pad_style, limit_x);
    total_w
}

/// 在水平线 `y` 上右对齐绘制 ` <spans> `，尾空格紧贴 `end_x` 左侧（落在 `end_x - 1`）；
/// 若左端会越过 `min_x`（防撞左侧标题）或内容为空则跳过并返回 0。
pub fn paint_right_spans(
    buf: &mut Buffer,
    min_x: u16,
    end_x: u16,
    y: u16,
    spans: &[(&str, Style)],
    pad_style: Style,
) -> u16 {
    let content_w: u16 = spans
        .iter()
        .map(|(s, _)| u16::try_from(s.width()).unwrap_or(u16::MAX))
        .fold(0u16, u16::saturating_add);
    let total_w = content_w.saturating_add(TEXT_PAD * 2);
    let Some(start_x) = end_x.checked_sub(total_w) else {
        return 0;
    };
    if content_w == 0 || start_x < min_x {
        return 0;
    }
    let mut x = paint_str(buf, start_x, y, " ", pad_style, end_x);
    for (text, st) in spans {
        x = paint_str(buf, x, y, text, *st, end_x);
    }
    paint_str(buf, x, y, " ", pad_style, end_x);
    total_w
}

/// 在单行上绘制字符串并对多列宽字符续格显式设置 `CellDiffOption::Skip`。
fn paint_str(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    content: &str,
    cell_style: Style,
    limit_x: u16,
) -> u16 {
    for ch in content.chars() {
        let w = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        if w == 0 {
            continue;
        }
        if x.saturating_add(w) > limit_x {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(cell_style);
            cell.set_diff_option(CellDiffOption::None);
        }
        for offset in 1..w {
            if let Some(cell) = buf.cell_mut((x.saturating_add(offset), y)) {
                cell.reset();
                cell.set_char(' ');
                cell.set_style(cell_style);
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        x = x.saturating_add(w);
    }
    x
}

#[cfg(test)]
mod tests {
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
    fn left_and_right_spans_preserve_edge_dash_and_symmetric_space_padding() {
        let mut buf = bordered_row_buffer(28);
        let style = Style::default().fg(Color::Cyan);
        let used = paint_left_spans(
            &mut buf,
            left_padded_start(0),
            0,
            28 - 1 - EDGE_DASHES,
            &[("Title", style)],
            style,
        );
        assert_eq!(used, 7);
        let min_x = left_padded_start(0) + used + 1;
        let right_used = paint_right_spans(
            &mut buf,
            min_x,
            28 - 1 - EDGE_DASHES,
            0,
            &[("agent:", style), ("claude", Style::default())],
            Style::default(),
        );
        assert_eq!(right_used, 14);
        assert_eq!(row_string(&buf, 28), "┌─ Title ─── agent:claude ─┐");
        assert_eq!(buf[(1, 0)].symbol(), "─");
        assert_eq!(buf[(2, 0)].symbol(), " ");
        assert_eq!(buf[(3, 0)].symbol(), "T");
        assert_eq!(buf[(25, 0)].symbol(), " ");
        assert_eq!(buf[(26, 0)].symbol(), "─");
        assert_eq!(buf[(27, 0)].symbol(), "┐");
    }

    #[test]
    fn narrow_budget_omits_text_without_corrupting_corners_or_left_title() {
        let mut buf = bordered_row_buffer(10);
        let used = paint_left_spans(
            &mut buf,
            left_padded_start(0),
            0,
            10 - 1 - EDGE_DASHES,
            &[("LongTitle", Style::default())],
            Style::default(),
        );
        assert_eq!(used, 0);
        assert_eq!(row_string(&buf, 10), "┌────────┐");

        let right_used = paint_right_spans(
            &mut buf,
            6,
            8,
            0,
            &[("ok", Style::default())],
            Style::default(),
        );
        assert_eq!(right_used, 0);
        assert_eq!(row_string(&buf, 10), "┌────────┐");
    }

    #[test]
    fn cjk_wide_chars_set_skip_diff_option_on_continuation_cells() {
        let mut buf = bordered_row_buffer(16);
        let used = paint_left_spans(
            &mut buf,
            left_padded_start(0),
            0,
            16 - 1 - EDGE_DASHES,
            &[("中文", Style::default())],
            Style::default(),
        );
        assert_eq!(used, 6);
        assert_eq!(buf[(3, 0)].symbol(), "中");
        assert_eq!(buf[(3, 0)].diff_option, CellDiffOption::None);
        assert_eq!(buf[(4, 0)].diff_option, CellDiffOption::Skip);
        assert_eq!(buf[(5, 0)].symbol(), "文");
        assert_eq!(buf[(5, 0)].diff_option, CellDiffOption::None);
        assert_eq!(buf[(6, 0)].diff_option, CellDiffOption::Skip);
        assert_eq!(row_string(&buf, 16), "┌─ 中文 ───────┐");
    }
}

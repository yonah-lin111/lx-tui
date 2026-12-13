//! 右侧 `Preview` 面板的文本选区、复制提取与纯文本折行辅助。

use ratatui::layout::Rect;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::selection::SelectionUnit;
use crate::app::state::AppState;

use super::preview_body_geometry;

/// 将屏幕坐标映射到 Preview 内容区 `(内容行索引, 相对列)`；不在内容区内返回 `None`。
pub fn content_cell(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<(i32, u16)> {
    let (body_rect, content_w, start, lines) = preview_body_geometry(panel, state)?;
    if !body_rect.contains((column, row).into()) || lines.is_empty() {
        return None;
    }
    let idx = start
        .saturating_add(usize::from(row.saturating_sub(body_rect.y)))
        .min(lines.len().saturating_sub(1));
    let col = column.saturating_sub(body_rect.x).min(content_w);
    Some((idx as i32, col))
}

/// 拖拽选区时的钳制坐标映射：指针移出内容区边界时自动钳制到边缘行列。
pub fn content_cell_clamped(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<(i32, u16)> {
    let (body_rect, content_w, start, lines) = preview_body_geometry(panel, state)?;
    if lines.is_empty() {
        return None;
    }
    let clamped_row = row.clamp(body_rect.y, body_rect.bottom().saturating_sub(1));
    let clamped_col = column.clamp(body_rect.x, body_rect.x.saturating_add(content_w));
    let idx = start
        .saturating_add(usize::from(clamped_row.saturating_sub(body_rect.y)))
        .min(lines.len().saturating_sub(1));
    let col = clamped_col.saturating_sub(body_rect.x).min(content_w);
    Some((idx as i32, col))
}

/// 按选区粒度（单字 / 双击选词 / 三击选行）计算起止单元格区间。
pub fn unit_cell_range(
    panel: Rect,
    state: &AppState,
    cell: (i32, u16),
    unit: SelectionUnit,
) -> ((i32, u16), (i32, u16)) {
    if unit == SelectionUnit::Character {
        return (cell, cell);
    }
    let Some((_, _, _, lines)) = preview_body_geometry(panel, state) else {
        return (cell, cell);
    };
    let row_idx = usize::try_from(cell.0).unwrap_or(0);
    let Some(line) = lines.get(row_idx) else {
        return (cell, cell);
    };
    let text = line.plain_text();
    let total_w = u16::try_from(UnicodeWidthStr::width(text.as_str())).unwrap_or(0);
    if unit == SelectionUnit::Line {
        let trimmed_start = if text.starts_with("   ") { 3u16 } else { 0u16 };
        let start_col = trimmed_start.min(total_w);
        return ((cell.0, start_col), (cell.0, total_w));
    }
    let (w_start, w_end) = word_col_bounds(&text, cell.1);
    ((cell.0, w_start), (cell.0, w_end))
}

/// 提取 Preview 选区对应的纯文本内容（供 `Cmd/Ctrl+C` 复制）。
pub fn selected_text(panel: Rect, state: &AppState, range: ((i32, u16), (i32, u16))) -> String {
    let Some((_, _, _, lines)) = preview_body_geometry(panel, state) else {
        return String::new();
    };
    let ((r0, c0), (r1, c1)) = range;
    let start_row = usize::try_from(r0.max(0)).unwrap_or(0);
    let end_row = usize::try_from(r1.max(0))
        .unwrap_or(0)
        .min(lines.len().saturating_sub(1));
    if start_row > end_row || lines.is_empty() {
        return String::new();
    }
    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate().take(end_row + 1).skip(start_row) {
        let text = line.plain_text();
        let sc = if idx == start_row { c0 } else { 0 };
        let ec = if idx == end_row { c1 } else { u16::MAX };
        let mut slice = slice_by_display_cols(&text, sc, ec);
        if sc == 0 && slice.starts_with("   ") {
            slice = slice[3..].to_string();
        }
        out.push(slice.trim_end().to_string());
    }
    out.join("\n")
}

fn word_class(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' || ch == '-' || !ch.is_ascii() {
        1
    } else {
        2
    }
}

fn word_col_bounds(text: &str, target_col: u16) -> (u16, u16) {
    let mut spans: Vec<(u16, u16, u8)> = Vec::new();
    let mut col = 0u16;
    for ch in text.chars() {
        let w = u16::try_from(UnicodeWidthChar::width(ch).unwrap_or(0)).unwrap_or(0);
        let cls = word_class(ch);
        if let Some(last) = spans.last_mut()
            && last.2 == cls
        {
            last.1 = col.saturating_add(w);
        } else {
            spans.push((col, col.saturating_add(w), cls));
        }
        col = col.saturating_add(w);
    }
    for (s, e, _) in spans {
        if target_col >= s && target_col < e {
            return (s, e);
        }
    }
    (target_col.min(col), target_col.min(col))
}

fn slice_by_display_cols(text: &str, start_col: u16, end_col: u16) -> String {
    let mut out = String::new();
    let mut col = 0u16;
    for ch in text.chars() {
        let w = u16::try_from(UnicodeWidthChar::width(ch).unwrap_or(0)).unwrap_or(0);
        let next = col.saturating_add(w);
        if next > start_col && col < end_col {
            out.push(ch);
        }
        col = next;
    }
    out
}

/// 按显示宽度对纯文本做安全折行（英文优先按词边界断行，中英文混排及超长词按字符宽度兜底）。
pub(super) fn wrap_plain_text(text: &str, max_width: usize) -> Vec<String> {
    let cap = max_width.max(1);
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        if raw_line.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0usize;
        let mut chars = raw_line.chars().peekable();
        while let Some(ch) = chars.next() {
            // 连续 ASCII 非空白词作为一个整体，避免把英文单词从中间切开。
            if ch.is_ascii_graphic() {
                let mut word = String::new();
                word.push(ch);
                while let Some(&next) = chars.peek() {
                    if next.is_ascii_graphic() {
                        word.push(chars.next().unwrap_or_default());
                    } else {
                        break;
                    }
                }
                let ww = UnicodeWidthStr::width(word.as_str());
                if cur_w > 0 && cur_w + ww > cap {
                    lines.push(cur.trim_end().to_string());
                    cur = String::new();
                    cur_w = 0;
                }
                if ww <= cap {
                    cur.push_str(&word);
                    cur_w += ww;
                } else {
                    for wc in word.chars() {
                        let cw = UnicodeWidthChar::width(wc).unwrap_or(0);
                        if cur_w + cw > cap && !cur.is_empty() {
                            lines.push(cur);
                            cur = String::new();
                            cur_w = 0;
                        }
                        cur.push(wc);
                        cur_w += cw;
                    }
                }
                continue;
            }
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if cur_w + cw > cap && !cur.is_empty() {
                lines.push(cur.trim_end().to_string());
                cur = String::new();
                cur_w = 0;
                if ch == ' ' {
                    continue;
                }
            }
            if cur.is_empty() && ch == ' ' {
                continue;
            }
            cur.push(ch);
            cur_w += cw;
        }
        if !cur.is_empty() {
            lines.push(cur.trim_end().to_string());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

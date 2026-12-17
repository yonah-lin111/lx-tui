//! `Files` 面板只读文件预览视图渲染（64 KiB 硬上限 + 复用 `highlight_line` 语法着色）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::files::{FilePreviewState, PreviewContent, format_file_size};
use crate::ui::markdown_render::highlight::highlight_line;
use crate::ui::style;
use crate::ui::text::files as ft;
use crate::ui::widgets::scrollbar;

use super::geometry::compute_preview_layout;

/// 渲染只读文件预览模式（预览模式无输入框，恒返回 `None`）。
pub fn render(panel_rect: Rect, buf: &mut Buffer, preview: &FilePreviewState, focused: bool) {
    let Some(layout) = compute_preview_layout(panel_rect) else {
        return;
    };

    // 顶栏：`←` 返回按钮 + 文件名 + 大小 + `[Copy]`
    if layout.back_btn.width > 0 {
        buf.set_stringn(
            layout.back_btn.x,
            layout.back_btn.y,
            format!(" {} ", ft::FILES_BTN_BACK),
            usize::from(layout.back_btn.width),
            style::accent(),
        );
    }
    if layout.copy_btn.width > 0 {
        buf.set_stringn(
            layout.copy_btn.x,
            layout.copy_btn.y,
            ft::FILES_BTN_COPY,
            usize::from(layout.copy_btn.width),
            style::muted(),
        );
    }
    let title_x = layout.back_btn.right().saturating_add(1);
    let title_end = if layout.copy_btn.width > 0 {
        layout.copy_btn.x.saturating_sub(1)
    } else {
        layout.header_row.right()
    };
    if title_end > title_x {
        let size_suffix = preview
            .size
            .map(|s| format!(" ({})", format_file_size(s)))
            .unwrap_or_default();
        let title = format!("{}{size_suffix}", preview.file_name);
        buf.set_stringn(
            title_x,
            layout.header_row.y,
            &title,
            usize::from(title_end.saturating_sub(title_x)),
            style::text(),
        );
    }

    if let Some(y) = layout.divider_y {
        let st = style::border(focused);
        for x in layout.header_row.x..layout.header_row.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol("─");
                cell.set_style(st);
            }
        }
    }

    let body = layout.body_area;
    if body.width == 0 || body.height == 0 {
        return;
    }

    match &preview.content {
        PreviewContent::Loading { .. } => {
            paint_centered(buf, body, ft::FILES_PREVIEW_LOADING, style::muted());
        }
        PreviewContent::Empty => {
            paint_centered(buf, body, ft::FILES_PREVIEW_EMPTY, style::muted());
        }
        PreviewContent::Binary { size } => {
            let msg = match size {
                Some(s) => format!("{} ({})", ft::FILES_PREVIEW_BINARY, format_file_size(*s)),
                None => ft::FILES_PREVIEW_BINARY.to_string(),
            };
            paint_centered(buf, body, &msg, style::muted());
        }
        PreviewContent::Failed(err) => {
            buf.set_stringn(
                body.x + 1,
                body.y,
                err,
                usize::from(body.width.saturating_sub(2)),
                style::error(),
            );
        }
        PreviewContent::Text {
            lines,
            lang,
            truncated,
        } => {
            let total = lines.len();
            let visible = usize::from(body.height);
            let sb = scrollbar::layout(body, total, visible, preview.scroll);
            let content_w = if sb.is_some() {
                body.width.saturating_sub(1)
            } else {
                body.width
            };
            let scroll = preview.scroll.min(total.saturating_sub(1));
            let gutter_digits = total.max(1).to_string().len().max(2);
            let gutter_w = u16::try_from(gutter_digits + 2).unwrap_or(4);

            for row_offset in 0..visible {
                let line_idx = scroll + row_offset;
                let Some(line) = lines.get(line_idx) else {
                    break;
                };
                let y = body.y + row_offset as u16;
                let num_str = format!("{:>width$} ", line_idx + 1, width = gutter_digits);
                buf.set_stringn(
                    body.x,
                    y,
                    &num_str,
                    usize::from(gutter_w.min(content_w)),
                    style::muted(),
                );
                let code_x = body.x.saturating_add(gutter_w);
                if code_x >= body.x + content_w {
                    continue;
                }
                let mut draw_x = code_x;
                let right = body.x + content_w;
                let spans = highlight_line(lang.as_deref(), line);
                for (seg, st) in spans {
                    if draw_x >= right {
                        break;
                    }
                    let avail = usize::from(right.saturating_sub(draw_x));
                    buf.set_stringn(draw_x, y, &seg, avail, st);
                    let w = u16::try_from(UnicodeWidthStr::width(seg.as_str())).unwrap_or(0);
                    draw_x = draw_x.saturating_add(w);
                }
            }
            if let Some(sb_layout) = sb {
                scrollbar::render_buffer(buf, &sb_layout);
            }
            if let Some(status_rect) = layout.status_row {
                let status = if *truncated {
                    format!("{total} lines · {}", ft::FILES_PREVIEW_TRUNCATED)
                } else {
                    format!("{total} lines")
                };
                buf.set_stringn(
                    status_rect.x + 1,
                    status_rect.y,
                    &status,
                    usize::from(status_rect.width.saturating_sub(2)),
                    style::muted(),
                );
            }
        }
    }
}

fn paint_centered(buf: &mut Buffer, area: Rect, msg: &str, st: ratatui::style::Style) {
    let text_w = u16::try_from(UnicodeWidthStr::width(msg)).unwrap_or(0);
    let x = area.x.saturating_add(area.width.saturating_sub(text_w) / 2);
    buf.set_stringn(x, area.y, msg, usize::from(area.width), st);
}

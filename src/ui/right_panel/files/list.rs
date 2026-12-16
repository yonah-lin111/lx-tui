//! `Files` 面板目录列表视图渲染（面包屑 + 模糊搜索框 + 虚拟滚动列表 + 状态条）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::files::{
    FileEntryKind, FilesPanel, FilesRow, FolderStage, PathStyle, format_file_size,
};
use crate::ui::style;
use crate::ui::text::files as ft;
use crate::ui::widgets::scrollbar;

use super::geometry::{compute_list_layout, visible_breadcrumb_rects};

/// 渲染目录列表模式；返回顶部模糊搜索框硬件光标坐标（仅聚焦时返回）。
pub fn render(
    panel_rect: Rect,
    buf: &mut Buffer,
    panel: &FilesPanel,
    focused: bool,
) -> Option<(u16, u16)> {
    let layout = compute_list_layout(panel_rect, panel.show_hidden)?;

    render_breadcrumbs(buf, layout.breadcrumb_row, panel);
    render_top_buttons(
        buf,
        layout.hidden_btn,
        layout.refresh_btn,
        panel.show_hidden,
    );
    if let Some(y) = layout.divider1_y {
        paint_divider(
            buf,
            layout.list_area.x.max(layout.breadcrumb_row.x),
            panel_rect.right().saturating_sub(1),
            y,
            focused,
        );
    }

    let cursor = layout
        .search_row
        .and_then(|row| render_search_row(buf, row, panel, focused));

    if let Some(y) = layout.divider2_y {
        paint_divider(
            buf,
            layout.breadcrumb_row.x,
            panel_rect.right().saturating_sub(1),
            y,
            focused,
        );
    }

    render_list_body(buf, layout.list_area, panel);

    if let Some(status_rect) = layout.status_row {
        render_status_row(buf, status_rect, panel);
    }

    cursor
}

fn render_breadcrumbs(buf: &mut Buffer, area: Rect, panel: &FilesPanel) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let Some(dir) = panel.current_dir.as_ref() else {
        buf.set_stringn(
            area.x,
            area.y,
            ft::FILES_LOADING,
            usize::from(area.width),
            style::muted(),
        );
        return;
    };
    let rects = visible_breadcrumb_rects(area, dir);
    let crumbs = dir.breadcrumbs();
    let truncated_left = rects.len() < crumbs.len();
    let sep = if dir.style() == PathStyle::Windows {
        "\\"
    } else {
        "/"
    };

    if truncated_left && area.width >= 2 {
        buf.set_stringn(area.x, area.y, "…", 1, style::muted());
        buf.set_stringn(area.x + 1, area.y, sep, 1, style::muted());
    }
    let last_idx = rects.len().saturating_sub(1);
    for (idx, (label, _, rect)) in rects.iter().enumerate() {
        if idx > 0 {
            let sep_x = rect.x.saturating_sub(1);
            if sep_x >= area.x && sep_x < area.right() {
                buf.set_stringn(sep_x, area.y, sep, 1, style::muted());
            }
        }
        let st = if idx == last_idx {
            style::text()
        } else {
            style::muted()
        };
        buf.set_stringn(rect.x, rect.y, label, usize::from(rect.width), st);
    }
}

fn render_top_buttons(buf: &mut Buffer, hidden_btn: Rect, refresh_btn: Rect, show_hidden: bool) {
    if hidden_btn.width > 0 {
        let (label, st) = if show_hidden {
            (ft::FILES_BTN_HIDDEN_ON, style::accent())
        } else {
            (ft::FILES_BTN_HIDDEN_OFF, style::muted())
        };
        buf.set_stringn(
            hidden_btn.x,
            hidden_btn.y,
            label,
            usize::from(hidden_btn.width),
            st,
        );
    }
    if refresh_btn.width > 0 {
        buf.set_stringn(
            refresh_btn.x,
            refresh_btn.y,
            ft::FILES_BTN_REFRESH,
            usize::from(refresh_btn.width),
            style::muted(),
        );
    }
}

fn paint_divider(buf: &mut Buffer, start_x: u16, end_x: u16, y: u16, focused: bool) {
    let st = style::border(focused);
    for x in start_x..end_x {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol("─");
            cell.set_style(st);
        }
    }
}

fn render_search_row(
    buf: &mut Buffer,
    area: Rect,
    panel: &FilesPanel,
    focused: bool,
) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    buf.set_stringn(
        area.x,
        area.y,
        "> ",
        usize::from(area.width).min(2),
        style::muted(),
    );
    let input_x = area.x.saturating_add(2);
    let input_w = usize::from(area.right().saturating_sub(input_x));
    if input_w == 0 {
        return None;
    }
    let text = panel.filter.text();
    if text.is_empty() {
        buf.set_stringn(
            input_x,
            area.y,
            ft::FILES_SEARCH_PLACEHOLDER,
            input_w,
            style::muted(),
        );
        return focused.then_some((input_x, area.y));
    }
    // 水平滑动视口：保证光标始终落在可见宽度内。
    let chars: Vec<char> = text.chars().collect();
    let cursor = panel.filter.cursor().min(chars.len());
    let mut cursor_col = 0usize;
    for &ch in &chars[..cursor] {
        cursor_col += UnicodeWidthChar::width(ch).unwrap_or(0);
    }
    let scroll_col = cursor_col.saturating_sub(input_w.saturating_sub(1));

    let mut col = 0usize;
    let mut draw_x = input_x;
    for (idx, &ch) in chars.iter().enumerate() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if col + cw <= scroll_col {
            col += cw;
            continue;
        }
        if usize::from(draw_x.saturating_sub(input_x)) + cw > input_w {
            break;
        }
        let selected = panel
            .filter
            .selection()
            .is_some_and(|(s, e)| idx >= s && idx < e);
        let st = if selected {
            style::selection()
        } else {
            style::text()
        };
        let mut s = [0u8; 4];
        let ch_str = ch.encode_utf8(&mut s);
        buf.set_stringn(draw_x, area.y, ch_str, cw.max(1), st);
        draw_x = draw_x.saturating_add(cw as u16);
        col += cw;
    }
    let cursor_screen_x = input_x
        .saturating_add(cursor_col.saturating_sub(scroll_col) as u16)
        .min(area.right().saturating_sub(1));
    focused.then_some((cursor_screen_x, area.y))
}

fn render_list_body(buf: &mut Buffer, area: Rect, panel: &FilesPanel) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if let FolderStage::Failed(err) = &panel.stage {
        let msg = err.display_message();
        buf.set_stringn(
            area.x + 1,
            area.y,
            &msg,
            usize::from(area.width.saturating_sub(2)),
            style::error(),
        );
        return;
    }
    let total = panel.visible_row_count();
    if total == 0 {
        let msg = if panel.stage.is_loading() {
            ft::FILES_LOADING
        } else if !panel.filter.text().trim().is_empty() {
            ft::FILES_NO_MATCHES
        } else {
            ft::FILES_EMPTY_DIR
        };
        let text_w = u16::try_from(UnicodeWidthStr::width(msg)).unwrap_or(0);
        let x = area.x.saturating_add(area.width.saturating_sub(text_w) / 2);
        buf.set_stringn(x, area.y, msg, usize::from(area.width), style::muted());
        return;
    }

    let visible = usize::from(area.height);
    let sb = scrollbar::layout(area, total, visible, panel.scroll);
    let content_w = if sb.is_some() {
        area.width.saturating_sub(1)
    } else {
        area.width
    };
    let scroll = panel.scroll.min(total.saturating_sub(1));

    for row_offset in 0..visible {
        let idx = scroll + row_offset;
        if idx >= total {
            break;
        }
        let y = area.y + row_offset as u16;
        let selected = idx == panel.selected;
        let hovered = panel.hover == Some(idx);
        let row_rect = Rect::new(area.x, y, content_w, 1);

        let base_bg = if selected {
            Some(style::selection())
        } else if hovered {
            Some(style::right_tab_hover())
        } else {
            None
        };
        if let Some(bg) = base_bg {
            buf.set_style(row_rect, bg);
        }

        let Some(row_kind) = panel.row_at(idx) else {
            continue;
        };
        match row_kind {
            FilesRow::Parent => {
                let st = merge_row_style(style::directory(), base_bg);
                buf.set_stringn(
                    area.x + 1,
                    y,
                    "↩ ..",
                    usize::from(content_w.saturating_sub(1)),
                    st,
                );
            }
            FilesRow::Entry(entry_idx) => {
                let Some(entry) = panel.entries.get(entry_idx) else {
                    continue;
                };
                let (icon, suffix, fg) = match entry.kind {
                    FileEntryKind::Drive => ("▤ ", "", style::directory()),
                    FileEntryKind::Directory => ("▸ ", "/", style::directory()),
                    FileEntryKind::SymlinkDir => ("↪ ", "/", style::directory()),
                    FileEntryKind::File => (
                        "  ",
                        "",
                        if entry.is_hidden {
                            style::muted()
                        } else {
                            style::text()
                        },
                    ),
                    FileEntryKind::SymlinkFile => ("↪ ", "", style::muted()),
                };
                let size_str = entry.size.map(format_file_size).unwrap_or_default();
                let size_w = u16::try_from(UnicodeWidthStr::width(size_str.as_str())).unwrap_or(0);
                let reserve_right = if size_w > 0 && content_w > size_w + 6 {
                    size_w + 2
                } else {
                    0
                };
                let name_budget = usize::from(content_w.saturating_sub(reserve_right + 1));
                let display_name = format!("{icon}{}{suffix}", entry.name);
                let name_st = merge_row_style(fg, base_bg);
                buf.set_stringn(area.x + 1, y, &display_name, name_budget, name_st);

                if reserve_right > 0 {
                    let sx = area.x + content_w.saturating_sub(size_w + 1);
                    let size_st = merge_row_style(style::muted(), base_bg);
                    buf.set_stringn(sx, y, &size_str, usize::from(size_w), size_st);
                }
            }
            FilesRow::SearchHit(hit_idx) => {
                let Some(hit) = panel.search_hits.get(hit_idx) else {
                    continue;
                };
                let (icon, suffix, fg) = match hit.kind {
                    FileEntryKind::Drive => ("▤ ", "", style::directory()),
                    FileEntryKind::Directory => ("▸ ", "/", style::directory()),
                    FileEntryKind::SymlinkDir => ("↪ ", "/", style::directory()),
                    FileEntryKind::File => ("  ", "", style::text()),
                    FileEntryKind::SymlinkFile => ("↪ ", "", style::muted()),
                };
                let display = format!("{icon}{}{suffix}", hit.rel_path);
                let st = merge_row_style(fg, base_bg);
                buf.set_stringn(
                    area.x + 1,
                    y,
                    &display,
                    usize::from(content_w.saturating_sub(1)),
                    st,
                );
            }
        }
    }

    if let Some(sb_layout) = sb {
        scrollbar::render_buffer(buf, &sb_layout);
    }
}

fn render_status_row(buf: &mut Buffer, area: Rect, panel: &FilesPanel) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let count = panel.filtered_indices.len();
    let status = if panel.stage.is_loading() {
        format!("{count} items · {}", ft::FILES_LOADING)
    } else if panel.stage.is_truncated() {
        format!("{count} items · {}", ft::FILES_TRUNCATED_LABEL)
    } else {
        format!("{count} items")
    };
    buf.set_stringn(
        area.x + 1,
        area.y,
        &status,
        usize::from(area.width.saturating_sub(2)),
        style::muted(),
    );
}

fn merge_row_style(fg: Style, row_bg: Option<Style>) -> Style {
    match row_bg {
        Some(bg) => bg.patch(Style::default().fg(fg.fg.unwrap_or(ratatui::style::Color::Reset))),
        None => fg,
    }
}

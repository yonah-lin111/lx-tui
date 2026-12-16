//! `Files` 面板底部收藏栏抽屉渲染（对齐 Prompt `recent.rs` 交互与 Prompt 列表悬停配色）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::files::{FilesPanel, FilesSubFocus};
use crate::ui::style;
use crate::ui::text;
use crate::ui::text::files as ft;
use crate::ui::widgets::scrollbar;

/// 绘制 `├favorites───[x]┤` 分割线与收藏列表。
pub fn render(
    buf: &mut Buffer,
    divider: Rect,
    close_btn: Option<Rect>,
    area: Rect,
    panel: &FilesPanel,
    panel_focused: bool,
) {
    let fav_focused = panel_focused && panel.sub_focus == FilesSubFocus::Favorites;
    let border_st = style::border(fav_focused);
    for x in divider.x..divider.right() {
        if let Some(cell) = buf.cell_mut((x, divider.y)) {
            cell.set_symbol("─");
            cell.set_style(border_st);
        }
    }
    let label = format!(" {} ", ft::FILES_FAVORITES_LABEL);
    buf.set_stringn(
        divider.x.saturating_add(1),
        divider.y,
        &label,
        usize::from(divider.width.saturating_sub(2)),
        if fav_focused {
            style::accent()
        } else {
            style::border_title()
        },
    );
    if let Some(close) = close_btn {
        buf.set_stringn(
            close.x,
            close.y,
            ft::FILES_FAVORITES_CLOSE,
            usize::from(close.width),
            style::text_on_border(),
        );
    }

    if area.width == 0 || area.height == 0 {
        return;
    }
    let items = panel.scoped_favorites();
    if items.is_empty() {
        let text_w = u16::try_from(UnicodeWidthStr::width(ft::FILES_FAVORITES_EMPTY)).unwrap_or(0);
        let x = area.x.saturating_add(area.width.saturating_sub(text_w) / 2);
        buf.set_stringn(
            x,
            area.y,
            ft::FILES_FAVORITES_EMPTY,
            usize::from(area.width),
            style::muted(),
        );
        return;
    }

    let total = items.len();
    let visible = usize::from(area.height);
    let sb = scrollbar::layout(area, total, visible, panel.favorites_scroll);
    let content_w = if sb.is_some() {
        area.width.saturating_sub(1)
    } else {
        area.width
    };
    let scroll = panel.favorites_scroll.min(total.saturating_sub(1));

    for row_offset in 0..visible {
        let idx = scroll + row_offset;
        let Some(rec) = items.get(idx) else {
            break;
        };
        let y = area.y + row_offset as u16;
        let hovered = panel.favorites_hover == Some(idx);
        let selected = fav_focused && idx == panel.favorites_selected;
        let highlight = if hovered {
            let row_rect = Rect::new(area.x, y, content_w, 1);
            buf.set_style(row_rect, style::selection());
            style::selection()
        } else {
            Style::default()
        };

        let base = style::text().patch(highlight);
        let muted = style::muted().patch(highlight);
        let icon_st = highlight.patch(if rec.is_dir {
            style::directory()
        } else {
            style::muted()
        });

        let marker = if selected {
            format!("{} ", text::AGENT_SELECTED_MARKER)
        } else {
            "  ".to_string()
        };
        let icon = if rec.is_dir { "▸ " } else { "· " };
        let prefix = format!("{marker}{icon}");
        let prefix_w = u16::try_from(UnicodeWidthStr::width(prefix.as_str())).unwrap_or(4);
        buf.set_stringn(area.x, y, &marker, 2.min(usize::from(content_w)), base);
        if content_w > 2 {
            buf.set_stringn(
                area.x + 2,
                y,
                icon,
                usize::from(content_w.saturating_sub(2)),
                icon_st,
            );
        }
        let name_x = area.x.saturating_add(prefix_w);
        if name_x < area.x + content_w {
            let avail = usize::from((area.x + content_w).saturating_sub(name_x));
            let name_display =
                if rec.is_dir && !rec.name.ends_with('/') && !rec.name.ends_with('\\') {
                    format!("{}/", rec.name)
                } else {
                    rec.name.clone()
                };
            let name_w = UnicodeWidthStr::width(name_display.as_str());
            buf.set_stringn(name_x, y, &name_display, avail, base);
            if name_w + 2 < avail {
                let path_x = name_x.saturating_add((name_w + 1) as u16);
                let path_avail = usize::from((area.x + content_w).saturating_sub(path_x));
                let compact_path = text::ellipsize_middle(&rec.path, path_avail);
                buf.set_stringn(path_x, y, &compact_path, path_avail, muted);
            }
        }
    }

    if let Some(sb_layout) = sb {
        scrollbar::render_buffer(buf, &sb_layout);
    }
}

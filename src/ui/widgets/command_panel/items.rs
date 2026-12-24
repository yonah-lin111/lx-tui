//! 命令面板条目渲染与树形富样式宽度辅助。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::UnicodeWidthStr;

use crate::ui::{style, text};

use super::{
    COLUMN_GAP, CommandItem, CommandPanelView, PanelLayout, TREE_ROW_MIN_LINE1_WIDTH, TreeSubLine,
    item_height, item_label_width, marker_width,
};

/// `Stacked` 条目第 2 行相对第 1 行图标的附加缩进宽度（`icon` 宽 + 1 格间隔；无图标为 0）。
pub(super) fn stacked_detail_indent(icon: Option<&str>) -> usize {
    icon.map_or(0, |glyph| glyph.width() + 1)
}

/// `Stacked` 条目在显示右侧 `[tag]` 时为名称保留的最小列宽，不足则隐藏标签保名称。
const STACKED_MIN_NAME_WIDTH: usize = 4;

/// `Inline` 条目在显示右侧 `[tag]` 时为名称保留的最小列宽，不足则隐藏标签保名称。
const INLINE_MIN_LABEL_WIDTH: usize = 4;

/// 格式化右端标签：已带方括号（含多标签如 `[Hybrid] [5m ago]`）原样输出，否则包裹一层 `[...]`。
pub(super) fn format_tag(tag: &str) -> String {
    if tag.starts_with('[') && tag.ends_with(']') {
        tag.to_string()
    } else {
        format!("[{tag}]")
    }
}

/// 右端标签显示列宽（空串为 0）。
pub(super) fn tag_display_width(tag: &str) -> usize {
    if tag.is_empty() {
        0
    } else if tag.starts_with('[') && tag.ends_with(']') {
        tag.width()
    } else {
        tag.width() + 2
    }
}

/// `TreeRow` 纵向卡片条目的内容显示宽度（不含外侧 `marker`）；非 `TreeRow` 返回 `None`。
pub(super) fn tree_row_width(item: &CommandItem<'_>) -> Option<usize> {
    let CommandItem::TreeRow {
        status,
        badge,
        line1,
        bind_tag,
        sub1,
        sub2,
        ..
    } = item
    else {
        return None;
    };
    let line1_w = if line1.is_empty() {
        0
    } else {
        1 + line1.width()
    };
    let tag_w = if bind_tag.is_empty() {
        0
    } else {
        COLUMN_GAP + bind_tag.width()
    };
    let w0 = status.width() + 1 + badge.width() + line1_w + tag_w;
    let sub_width = |sub: Option<TreeSubLine<'_>>| {
        sub.map_or(0, |line| {
            line.prefix.width() + line.text.width() + line.suffix.width()
        })
    };
    Some(w0.max(sub_width(*sub1)).max(sub_width(*sub2)))
}

/// 绘制可见条目；窗口滚动保证高亮项可见，单行预览列按最长标签对齐。
pub(super) fn render_items(buf: &mut Buffer, layout: &PanelLayout, view: &CommandPanelView<'_>) {
    if layout.content.width == 0 || layout.content.height == 0 {
        return;
    }
    if view.hide_active_marker
        && let [
            CommandItem::Inline {
                label,
                preview: "",
                tag: "",
            },
        ] = view.items
    {
        let available = usize::from(layout.content.width);
        let clipped = text::truncate_to_width(label, available);
        let text_w = u16::try_from(clipped.width()).unwrap_or(0);
        let x = layout
            .content
            .x
            .saturating_add(layout.content.width.saturating_sub(text_w) / 2);
        let y = layout
            .content
            .y
            .saturating_add(layout.content.height.saturating_sub(1) / 2);
        buf.set_stringn(x, y, &clipped, available, style::muted());
        return;
    }
    let label_width = view.items.iter().map(item_label_width).max().unwrap_or(0);
    let marker = marker_width(view);
    let mut y = layout.content.y;
    for (offset, item) in view
        .items
        .iter()
        .skip(layout.start)
        .take(layout.visible)
        .enumerate()
    {
        let index = layout.start + offset;
        let height = item_height(item);
        let row = Rect::new(layout.content.x, y, layout.content.width, height);
        let is_disabled = view
            .disabled
            .and_then(|mask| mask.get(index))
            .copied()
            .unwrap_or(false);
        let show_active = !view.hide_active_marker
            && (!is_disabled || view.window_anchor.is_some())
            && index == view.active;
        let disabled_style = if is_disabled && !view.hide_active_marker {
            view.disabled_label_style
        } else {
            None
        };
        render_item(
            buf,
            row,
            item,
            show_active,
            !is_disabled && view.current == Some(index),
            view.hide_active_marker || is_disabled,
            disabled_style,
            marker,
            label_width,
            view.borderless,
        );
        y = y.saturating_add(height);
    }
}

/// 绘制单条目。
///
/// - 带边框模式（Prompt 面板）：高亮项与当前项整行铺底色，当前项另加行首蓝色 `❯` 标记。
/// - 无边框模式（lx 命令面板）：不铺任何行背景色；正在选择的项（`active`）左侧显示默认颜色 `❯`，
///   已生效项（`current`）主名称标为蓝色（`style::accent()`），且未处于 `active` 时左侧显示蓝色 `❯`。
#[allow(clippy::too_many_arguments)]
fn render_item(
    buf: &mut Buffer,
    area: Rect,
    item: &CommandItem<'_>,
    active: bool,
    current: bool,
    placeholder: bool,
    disabled_style: Option<Style>,
    marker: usize,
    label_width: usize,
    borderless: bool,
) {
    if area.width < 3 {
        return;
    }
    let row_style = if !borderless && active {
        style::overlay_selection()
    } else {
        Style::default()
    };
    let inner = if borderless {
        area
    } else {
        Rect::new(
            area.x + 1,
            area.y,
            area.width.saturating_sub(1),
            area.height,
        )
    };
    let lead = usize::from(!borderless);
    let (marker_span, marker_style) = if borderless {
        if active {
            let s = if placeholder {
                style::muted()
            } else {
                style::text()
            };
            (format!("{} ", text::CURRENT_ITEM_MARKER), s)
        } else if current {
            (format!("{} ", text::CURRENT_ITEM_MARKER), style::accent())
        } else {
            (" ".repeat(marker), style::text())
        }
    } else if current {
        (format!("{} ", text::CURRENT_ITEM_MARKER), style::accent())
    } else {
        // 未标记行补满同一列宽（标记 + 其后空格），名字左缘因此对齐。
        (" ".repeat(marker), style::accent())
    };
    match item {
        CommandItem::Inline {
            label,
            preview,
            tag,
        } => {
            render_aligned_inline_row(
                buf,
                inner,
                row_style,
                lead,
                marker,
                &marker_span,
                marker_style,
                label_width,
                label,
                preview,
                tag,
                style::muted(),
                current,
                placeholder,
                disabled_style,
            );
        }
        CommandItem::McpRow {
            label,
            tools,
            status,
            status_style,
        } => {
            render_aligned_inline_row(
                buf,
                inner,
                row_style,
                lead,
                marker,
                &marker_span,
                marker_style,
                label_width,
                label,
                tools,
                status,
                *status_style,
                current,
                placeholder,
                disabled_style,
            );
        }
        CommandItem::Stacked {
            icon,
            icon_style,
            label,
            label_style,
            detail,
            tag,
        } => {
            let mut spans = Vec::new();
            if lead > 0 {
                spans.push(Span::raw(" ".repeat(lead)));
            }
            if marker > 0 {
                spans.push(Span::styled(marker_span, marker_style));
            }
            if let Some(icon) = icon {
                let item_icon_style = if placeholder {
                    style::muted()
                } else {
                    *icon_style
                };
                spans.push(Span::styled(*icon, item_icon_style));
                spans.push(Span::raw(" "));
            }
            let item_label_style = if borderless && current {
                style::accent()
            } else if placeholder {
                style::muted()
            } else {
                *label_style
            };
            if tag.is_empty() {
                spans.push(Span::styled(*label, item_label_style));
            } else {
                let available = usize::from(inner.width);
                let prefix_w: usize = spans.iter().map(|span| span.content.width()).sum();
                let avail = available.saturating_sub(prefix_w);
                let tag_label = format_tag(tag);
                let tag_w = tag_label.width();
                if avail >= STACKED_MIN_NAME_WIDTH + 1 + tag_w {
                    let max_label_w = avail.saturating_sub(tag_w + 1);
                    let clipped = text::truncate_to_width(label, max_label_w);
                    let clipped_w = clipped.width();
                    spans.push(Span::styled(clipped, item_label_style));
                    let pad = avail.saturating_sub(clipped_w + tag_w);
                    if pad > 0 {
                        spans.push(Span::raw(" ".repeat(pad)));
                    }
                    spans.push(Span::styled(tag_label, style::muted()));
                } else {
                    let clipped = text::truncate_to_width(label, avail);
                    spans.push(Span::styled(clipped, item_label_style));
                }
            }
            let mut lines = vec![Line::from(spans)];
            if !detail.is_empty() {
                let detail_indent = lead + marker + stacked_detail_indent(*icon);
                lines.push(Line::from(vec![
                    Span::raw(" ".repeat(detail_indent)),
                    Span::styled(*detail, style::muted()),
                ]));
            }
            Paragraph::new(lines).style(row_style).render(inner, buf);
        }
        CommandItem::TreeRow {
            status,
            status_style,
            bracket_style,
            badge,
            badge_style,
            line1,
            line1_type_prefix,
            bind_tag,
            bind_tag_style,
            sub1,
            sub2,
            prefix_style,
            text_style,
            suffix_style,
        } => {
            let mut meta_spans = Vec::new();
            if lead > 0 {
                meta_spans.push(Span::raw(" ".repeat(lead)));
            }
            if marker > 0 {
                meta_spans.push(Span::styled(marker_span, marker_style));
            }
            if let Some(b_style) = *bracket_style {
                let mut chars = status.chars();
                if let (Some(open), Some(mid), Some(close), None) =
                    (chars.next(), chars.next(), chars.next(), chars.next())
                {
                    meta_spans.push(Span::styled(open.to_string(), b_style));
                    meta_spans.push(Span::styled(mid.to_string(), *status_style));
                    meta_spans.push(Span::styled(close.to_string(), b_style));
                } else {
                    meta_spans.push(Span::styled(*status, *status_style));
                }
            } else {
                meta_spans.push(Span::styled(*status, *status_style));
            }
            meta_spans.push(Span::raw(" "));
            meta_spans.push(Span::styled(*badge, *badge_style));

            let available = usize::from(inner.width);
            let head_w: usize = meta_spans.iter().map(|span| span.content.width()).sum();
            let rem = available.saturating_sub(head_w);
            if !line1.is_empty() {
                if rem > 1 {
                    meta_spans.push(Span::raw(" "));
                    let avail = rem - 1;
                    let tag_w = bind_tag.width();
                    let min_line1 = line1.width().min(TREE_ROW_MIN_LINE1_WIDTH);
                    if !bind_tag.is_empty() && avail >= min_line1 + COLUMN_GAP + tag_w {
                        let max_line1_w = avail.saturating_sub(tag_w + COLUMN_GAP);
                        let clipped = text::truncate_to_width(line1, max_line1_w);
                        let clipped_w = clipped.width();
                        push_typed_text_spans(
                            &mut meta_spans,
                            clipped,
                            *line1_type_prefix,
                            *text_style,
                        );
                        let pad = avail.saturating_sub(clipped_w + tag_w);
                        if pad > 0 {
                            meta_spans.push(Span::raw(" ".repeat(pad)));
                        }
                        meta_spans.push(Span::styled(*bind_tag, *bind_tag_style));
                    } else {
                        let clipped = text::truncate_to_width(line1, avail);
                        if !clipped.is_empty() {
                            push_typed_text_spans(
                                &mut meta_spans,
                                clipped,
                                *line1_type_prefix,
                                *text_style,
                            );
                        }
                    }
                }
            } else if !bind_tag.is_empty() && rem >= COLUMN_GAP + bind_tag.width() {
                let pad = rem - bind_tag.width();
                meta_spans.push(Span::raw(" ".repeat(pad)));
                meta_spans.push(Span::styled(*bind_tag, *bind_tag_style));
            }

            let mut lines = vec![Line::from(meta_spans)];
            for sub in [sub1, sub2].into_iter().flatten() {
                let mut sub_spans = Vec::new();
                if lead > 0 {
                    sub_spans.push(Span::raw(" ".repeat(lead)));
                }
                if marker > 0 {
                    sub_spans.push(Span::raw(" ".repeat(marker)));
                }
                if !sub.prefix.is_empty() {
                    sub_spans.push(Span::styled(sub.prefix, *prefix_style));
                }
                let used: usize = sub_spans.iter().map(|span| span.content.width()).sum();
                let sub_rem = available.saturating_sub(used);
                if !sub.suffix.is_empty() && sub_rem > sub.suffix.width() {
                    let text_max = sub_rem - sub.suffix.width();
                    let clipped = text::truncate_to_width(sub.text, text_max);
                    if !clipped.is_empty() {
                        push_typed_text_spans(
                            &mut sub_spans,
                            clipped,
                            sub.type_prefix,
                            *text_style,
                        );
                    }
                    sub_spans.push(Span::styled(sub.suffix, *suffix_style));
                } else if !sub.text.is_empty() {
                    let clipped = text::truncate_to_width(sub.text, sub_rem);
                    if !clipped.is_empty() {
                        push_typed_text_spans(
                            &mut sub_spans,
                            clipped,
                            sub.type_prefix,
                            *text_style,
                        );
                    }
                } else if !sub.suffix.is_empty() && sub_rem >= sub.suffix.width() {
                    sub_spans.push(Span::styled(sub.suffix, *suffix_style));
                }
                lines.push(Line::from(sub_spans));
            }
            Paragraph::new(lines).style(row_style).render(inner, buf);
        }
        CommandItem::SessionRow {
            status_glyph,
            status_style,
            show_favorite_slot,
            is_favorite,
            label,
            time,
        } => {
            let available = usize::from(inner.width);
            let mut spans = Vec::new();
            if lead > 0 {
                spans.push(Span::raw(" ".repeat(lead)));
            }
            // 焦点列（2 宽）：仅键盘高亮行显示 `❯ `。
            if marker > 0 {
                if active && !placeholder {
                    spans.push(Span::styled(
                        format!("{} ", text::CURRENT_ITEM_MARKER),
                        style::text(),
                    ));
                } else {
                    spans.push(Span::raw(" ".repeat(marker)));
                }
            }
            // 左侧唯一状态槽（2 宽）：`! ` / `? ` / Braille 旋转帧 / `● ` / `  `。
            let glyph = if status_glyph.is_empty() {
                " "
            } else {
                status_glyph
            };
            spans.push(Span::styled(glyph.to_string(), *status_style));
            spans.push(Span::raw(" "));

            let left_used = lead + marker + 2;
            let cols = resolve_session_row_columns(available, left_used, *show_favorite_slot);
            let title_budget = available.saturating_sub(left_used + cols.right_total);
            let truncated = text::truncate_to_width(label, title_budget);
            let title_used = truncated.width();
            let title_style = if current {
                style::accent()
            } else if let Some(custom) = disabled_style {
                custom
            } else if placeholder {
                style::muted()
            } else {
                style::text()
            };
            spans.push(Span::styled(truncated, title_style));

            if cols.right_total > 0 {
                let pad = available.saturating_sub(left_used + title_used + cols.right_total);
                if pad > 0 {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
                // 标题与右侧元信息之间的固定间距。
                spans.push(Span::raw(" ".repeat(COLUMN_GAP)));

                if cols.show_star {
                    if *is_favorite {
                        spans.push(Span::styled(
                            text::chat::SESSION_FAVORITE_STAR.to_string(),
                            style::session_favorite(),
                        ));
                    } else {
                        spans.push(Span::raw(" "));
                    }
                    if cols.time_width > 0 {
                        spans.push(Span::raw(" ".repeat(COLUMN_GAP)));
                    }
                }

                if cols.time_width > 0 {
                    let time_trunc = text::truncate_to_width(time, cols.time_width);
                    let time_pad = cols.time_width.saturating_sub(time_trunc.width());
                    if time_pad > 0 {
                        spans.push(Span::raw(" ".repeat(time_pad)));
                    }
                    spans.push(Span::styled(time_trunc, style::muted()));
                }
            }

            Paragraph::new(Line::from(spans))
                .style(row_style)
                .render(Rect { height: 1, ..inner }, buf);
        }
        CommandItem::ModelRow {
            label,
            preview,
            show_favorite_slot,
            is_favorite,
        } => {
            let available = usize::from(inner.width);
            let show_star = *show_favorite_slot
                && available >= lead + marker + INLINE_MIN_LABEL_WIDTH + COLUMN_GAP + 1;
            let star_reserved = if show_star { COLUMN_GAP + 1 } else { 0 };
            let max_label_width = available.saturating_sub(lead + marker + star_reserved);
            let effective_label_width = label_width.min(max_label_width);
            let truncated_label = text::truncate_to_width(label, effective_label_width);
            let padding = effective_label_width.saturating_sub(truncated_label.width());
            let padded_label = format!("{truncated_label}{}", " ".repeat(padding));
            let reserved = lead + marker + padded_label.width() + COLUMN_GAP + star_reserved;
            let preview_width = available.saturating_sub(reserved);
            let preview_text = if preview_width == 0 {
                String::new()
            } else {
                text::truncate_to_width(preview, preview_width)
            };
            let mut spans = Vec::new();
            if lead > 0 {
                spans.push(Span::raw(" ".repeat(lead)));
            }
            if marker > 0 {
                spans.push(Span::styled(marker_span.to_string(), marker_style));
            }
            let item_label_style = if current {
                style::accent()
            } else if let Some(custom) = disabled_style {
                custom
            } else if placeholder {
                style::muted()
            } else {
                style::text()
            };
            spans.push(Span::styled(padded_label, item_label_style));
            if !preview_text.is_empty() {
                spans.push(Span::raw(" ".repeat(COLUMN_GAP)));
                spans.push(Span::styled(preview_text, style::muted()));
            }
            if show_star {
                let used: usize = spans.iter().map(|span| span.content.width()).sum();
                if used + 1 <= available {
                    let pad = available - used - 1;
                    if pad > 0 {
                        spans.push(Span::raw(" ".repeat(pad)));
                    }
                    if *is_favorite {
                        spans.push(Span::styled(
                            text::chat::SESSION_FAVORITE_STAR.to_string(),
                            style::session_favorite(),
                        ));
                    } else {
                        spans.push(Span::raw(" "));
                    }
                }
            }
            Paragraph::new(Line::from(spans))
                .style(row_style)
                .render(Rect { height: 1, ..inner }, buf);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_aligned_inline_row(
    buf: &mut Buffer,
    inner: Rect,
    row_style: Style,
    lead: usize,
    marker: usize,
    marker_span: &str,
    marker_style: Style,
    label_width: usize,
    label: &str,
    preview: &str,
    tag: &str,
    tag_style: Style,
    current: bool,
    placeholder: bool,
    disabled_style: Option<Style>,
) {
    let available = usize::from(inner.width);
    let tag_label = (!tag.is_empty()).then(|| format_tag(tag)).filter(|tag| {
        available >= lead + marker + INLINE_MIN_LABEL_WIDTH + COLUMN_GAP + tag.width()
    });
    let tag_width = tag_label.as_ref().map_or(0, |t| t.width());
    let max_label_width = if tag_width > 0 {
        available.saturating_sub(lead + marker + tag_width + 1)
    } else {
        available.saturating_sub(lead + marker)
    };
    let effective_label_width = label_width.min(max_label_width);
    let truncated_label = text::truncate_to_width(label, effective_label_width);
    let padding = effective_label_width.saturating_sub(truncated_label.width());
    let label = format!("{truncated_label}{}", " ".repeat(padding));
    let reserved = lead
        + marker
        + label.width()
        + COLUMN_GAP
        + tag_label.as_ref().map_or(0, |tag| COLUMN_GAP + tag.width());
    let preview_width = available.saturating_sub(reserved);
    let preview = if preview_width == 0 {
        String::new()
    } else {
        text::truncate_to_width(preview, preview_width)
    };
    let mut spans = Vec::new();
    if lead > 0 {
        spans.push(Span::raw(" ".repeat(lead)));
    }
    if marker > 0 {
        spans.push(Span::styled(marker_span.to_string(), marker_style));
    }
    let item_label_style = if current {
        style::accent()
    } else if let Some(custom) = disabled_style {
        custom
    } else if placeholder {
        style::muted()
    } else {
        style::text()
    };
    spans.push(Span::styled(label, item_label_style));
    if !preview.is_empty() {
        spans.push(Span::raw(" ".repeat(COLUMN_GAP)));
        spans.push(Span::styled(preview, style::muted()));
    }
    if let Some(tag) = tag_label {
        let used: usize = spans.iter().map(|span| span.content.width()).sum();
        if used + tag.width() <= available {
            let pad = available - used - tag.width();
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
            spans.push(Span::styled(tag, tag_style));
        }
    }
    let line = Line::from(spans);
    Paragraph::new(line)
        .style(row_style)
        .render(Rect { height: 1, ..inner }, buf);
}

/// `/resume` 右侧固定列宽计算结果（仅星标列 + 时间列，供渲染与鼠标点击星标命中唯一同源复用）。
#[derive(Debug, Clone, Copy)]
struct SessionRowColumns {
    show_star: bool,
    time_width: usize,
    /// 右侧总占用宽度（含前导 `COLUMN_GAP` + 星标列 + 间隔 + 时间列）。
    right_total: usize,
}

fn resolve_session_row_columns(
    available: usize,
    left_used: usize,
    show_favorite_slot: bool,
) -> SessionRowColumns {
    const MIN_TITLE_WIDTH: usize = 8;
    const TIME_COL_WIDTH: usize = 10;

    let star_w = usize::from(show_favorite_slot);
    let calc_total = |star: bool, time_w: usize| -> usize {
        let s = usize::from(star);
        match (s > 0, time_w > 0) {
            (true, true) => COLUMN_GAP + s + COLUMN_GAP + time_w,
            (true, false) => COLUMN_GAP + s,
            (false, true) => COLUMN_GAP + time_w,
            (false, false) => 0,
        }
    };

    // 1) 完整版：星标列 + 时间列。
    let full_total = calc_total(star_w > 0, TIME_COL_WIDTH);
    if full_total > 0 && available >= left_used + MIN_TITLE_WIDTH + full_total {
        return SessionRowColumns {
            show_star: star_w > 0,
            time_width: TIME_COL_WIDTH,
            right_total: full_total,
        };
    }
    // 2) 较窄宽度：隐藏时间列，仅保留星标列 + 标题。
    let star_only_total = calc_total(star_w > 0, 0);
    if star_only_total > 0 && available >= left_used + MIN_TITLE_WIDTH + star_only_total {
        return SessionRowColumns {
            show_star: true,
            time_width: 0,
            right_total: star_only_total,
        };
    }
    // 3) 极窄宽度：只保标题。
    SessionRowColumns {
        show_star: false,
        time_width: 0,
        right_total: 0,
    }
}

/// 计算无边框 `SessionRow` 星标列的可点击 `[start_x, end_x)` 范围（与渲染 100% 同源）。
///
/// 为方便鼠标点击，把星标左右相邻各 0..1 格（星标本格 + 其右侧 1 格空白，共 2 格宽）纳入命中区。
pub(crate) fn session_row_star_hit_range(
    content_x: u16,
    content_width: u16,
    show_favorite_slot: bool,
) -> Option<(u16, u16)> {
    if !show_favorite_slot {
        return None;
    }
    let available = usize::from(content_width);
    // 无边框行左侧固定：焦点列(2) + 状态槽(2) = 4。
    let left_used = 4usize;
    let cols = resolve_session_row_columns(available, left_used, true);
    if !cols.show_star {
        return None;
    }
    // 星标绘制在 `available - cols.right_total + COLUMN_GAP` 处。
    let star_offset = available.saturating_sub(cols.right_total) + COLUMN_GAP;
    let start = content_x.saturating_add(u16::try_from(star_offset).unwrap_or(0));
    let end = start
        .saturating_add(2)
        .min(content_x.saturating_add(content_width));
    Some((start, end))
}

/// 计算无边框 `ModelRow` 右侧星标列的可点击 `[start_x, end_x)` 范围（与渲染 100% 同源）。
///
/// 星标绘制在最右列 `content_x + content_width - 1`，为便于点击把其左侧 1 格一并纳入（共 2 格宽）。
pub(crate) fn model_row_star_hit_range(
    content_x: u16,
    content_width: u16,
    show_favorite_slot: bool,
) -> Option<(u16, u16)> {
    if !show_favorite_slot {
        return None;
    }
    let available = usize::from(content_width);
    // 无边框行左侧固定：焦点列(2)。
    if available < 2 + INLINE_MIN_LABEL_WIDTH + COLUMN_GAP + 1 {
        return None;
    }
    let end = content_x.saturating_add(content_width);
    let start = end.saturating_sub(2).max(content_x);
    Some((start, end))
}

/// 将带可选 `<type>:` 前缀着色的文本拆成 1–2 个 Span 追加到行尾（按字符边界切分，安全兼容截断与宽字符）。
fn push_typed_text_spans(
    spans: &mut Vec<Span<'_>>,
    text: String,
    type_prefix: Option<(usize, Style)>,
    text_style: Style,
) {
    if let Some((prefix_chars, prefix_style)) = type_prefix
        && prefix_chars > 0
    {
        let split = text
            .char_indices()
            .nth(prefix_chars)
            .map_or(text.len(), |(byte, _)| byte);
        let (head, rest) = text.split_at(split);
        if !head.is_empty() {
            spans.push(Span::styled(head.to_string(), prefix_style));
        }
        if !rest.is_empty() {
            spans.push(Span::styled(rest.to_string(), text_style));
        }
        return;
    }
    spans.push(Span::styled(text, text_style));
}

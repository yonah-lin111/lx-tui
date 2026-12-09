//! `lx` 首页资源居中模态弹窗渲染与几何命中（`AGENTS.md` / `MCP Servers` / `Skills`）。
//!
//! 严格复用 `widgets::modal` + `clear::render`（透明底、直角 `accent` 边框、`DIM` 压暗底层、
//! 无内部 `├───┤` 分割线与 `[✕]`），支持双行条目、独立滚动条与纯英文底栏提示。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::overlay::{
    LX_INVENTORY_MAX_ITEMS, LxInventoryItem, LxInventoryKind, LxInventoryOverlay,
};
use crate::ui::widgets;
use crate::ui::{style, text};

/// 弹窗固定目标宽度（窄屏时由 `widgets::modal::layout` 自动夹紧）。
const LX_INVENTORY_WIDTH: u16 = 72;
/// MCP 单行对齐列间距（与 `command_panel::COLUMN_GAP` 一致）。
const MCP_COLUMN_GAP: usize = 2;
/// MCP 单行最多展示条目数（1 行/条）。
const LX_INVENTORY_MCP_MAX_ITEMS: usize = 12;

/// 按弹窗种类返回单条视觉行高（MCP 对齐 `/mcp` 单行展示，其余双行展示路径）。
pub const fn lx_inventory_row_height(kind: LxInventoryKind) -> u16 {
    match kind {
        LxInventoryKind::Mcp => 1,
        LxInventoryKind::AgentsMd | LxInventoryKind::Skills => 2,
    }
}

/// 弹窗几何：高度随条目数与行高增长，外加 6 行上下边框与标题/底栏。
pub fn lx_inventory_shell(
    screen: Rect,
    kind: LxInventoryKind,
    item_count: usize,
) -> Option<widgets::modal::ModalShell> {
    let cap = if kind == LxInventoryKind::Mcp {
        LX_INVENTORY_MCP_MAX_ITEMS
    } else {
        LX_INVENTORY_MAX_ITEMS
    };
    let entries = item_count.clamp(1, cap) as u16;
    let list_rows = entries.saturating_mul(lx_inventory_row_height(kind));
    widgets::modal::layout(screen, LX_INVENTORY_WIDTH, list_rows.saturating_add(6))
}

fn footer_rows(shell: &widgets::modal::ModalShell) -> u16 {
    if shell.inner.height >= 4 {
        2
    } else if shell.inner.height >= 3 {
        1
    } else {
        0
    }
}

/// 列表区域可用视觉行数。
pub fn lx_inventory_max_rows(shell: &widgets::modal::ModalShell) -> usize {
    usize::from(shell.inner.height.saturating_sub(footer_rows(shell)))
}

/// 列表可视完整条目数（MCP 单行、其余双行）。
pub fn lx_inventory_max_items(shell: &widgets::modal::ModalShell, kind: LxInventoryKind) -> usize {
    lx_inventory_max_rows(shell) / usize::from(lx_inventory_row_height(kind))
}

/// 列表窗口起点（条目下标）：与 `LxInventoryOverlay::effective_start` 共用唯一口径。
pub fn lx_inventory_visible_start(overlay: &LxInventoryOverlay, max_items: usize) -> usize {
    overlay.effective_start(max_items)
}

/// 列表矩形：位于 `inner` 顶部至底栏呼吸行/提示行之前。
pub fn lx_inventory_rows_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    let max_rows = lx_inventory_max_rows(shell);
    (shell.inner.width > 0 && max_rows > 0).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y,
        shell.inner.width,
        max_rows as u16,
    ))
}

/// 列表右缘滚动条几何；未溢出或宽度不足 2 列时返回 `None`。
pub fn lx_inventory_scrollbar(
    shell: &widgets::modal::ModalShell,
    overlay: &LxInventoryOverlay,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let area = lx_inventory_rows_rect(shell)?;
    let visible_items = lx_inventory_max_items(shell, overlay.kind);
    if area.width < 2 || visible_items == 0 {
        return None;
    }
    let row_h = usize::from(lx_inventory_row_height(overlay.kind));
    let track_area = Rect {
        height: u16::try_from(visible_items.saturating_mul(row_h))
            .unwrap_or(u16::MAX)
            .min(area.height),
        ..area
    };
    let total = overlay.items.len();
    let start = lx_inventory_visible_start(overlay, visible_items);
    widgets::scrollbar::layout(track_area, total, visible_items, start)
}

/// 命中列表条目；返回 `overlay.items` 下标（排除滚动条列与底部未占满整条的空行）。
pub fn row_at(screen: Rect, overlay: &LxInventoryOverlay, column: u16, row: u16) -> Option<usize> {
    let shell = lx_inventory_shell(screen, overlay.kind, overlay.items.len())?;
    let area = lx_inventory_rows_rect(&shell)?;
    let visible_items = lx_inventory_max_items(&shell, overlay.kind);
    if visible_items == 0 {
        return None;
    }
    let row_h = usize::from(lx_inventory_row_height(overlay.kind));
    let usable_bottom = area
        .y
        .saturating_add(u16::try_from(visible_items.saturating_mul(row_h)).unwrap_or(u16::MAX))
        .min(area.bottom());
    if column < area.x || column >= area.right() || row < area.y || row >= usable_bottom {
        return None;
    }
    if lx_inventory_scrollbar(&shell, overlay)
        .is_some_and(|bar| bar.track.contains((column, row).into()))
    {
        return None;
    }
    let item_offset = usize::from(row - area.y) / row_h;
    let start = lx_inventory_visible_start(overlay, visible_items);
    let index = start.checked_add(item_offset)?;
    (index < overlay.items.len()).then_some(index)
}

/// 渲染 `Overlay::LxInventory` 居中模态弹窗。
pub(super) fn render_lx_inventory(
    frame: &mut Frame<'_>,
    screen: Rect,
    overlay: &LxInventoryOverlay,
) {
    let Some(shell) = lx_inventory_shell(screen, overlay.kind, overlay.items.len()) else {
        return;
    };
    let title = text::lx_inventory_title(overlay.kind, overlay.pane_badge.as_deref());
    widgets::modal::render(frame, &shell, &title);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return;
    }
    render_rows(frame, &shell, overlay);
    if footer_rows(&shell) > 0 {
        let footer = text::lx_inventory_footer(overlay.kind);
        let clipped = text::truncate_to_width(footer, usize::from(shell.inner.width));
        let text_w = u16::try_from(clipped.width()).unwrap_or(0);
        let x = shell
            .inner
            .x
            .saturating_add(shell.inner.width.saturating_sub(text_w) / 2);
        let y = shell.inner.bottom().saturating_sub(1);
        frame.buffer_mut().set_stringn(
            x,
            y,
            &clipped,
            usize::from(shell.inner.width),
            style::muted(),
        );
    }
}

fn render_rows(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    overlay: &LxInventoryOverlay,
) {
    let Some(area) = lx_inventory_rows_rect(shell) else {
        return;
    };
    if overlay.items.is_empty() {
        let message = text::lx_inventory_empty(overlay.kind);
        let clipped = text::truncate_to_width(message, usize::from(area.width));
        let text_w = u16::try_from(clipped.width()).unwrap_or(0);
        let x = area.x.saturating_add(area.width.saturating_sub(text_w) / 2);
        let y = area.y.saturating_add(area.height.saturating_sub(1) / 2);
        frame
            .buffer_mut()
            .set_stringn(x, y, &clipped, usize::from(area.width), style::muted());
        return;
    }
    let max_items = lx_inventory_max_items(shell, overlay.kind);
    if max_items == 0 {
        return;
    }
    let scrollbar = lx_inventory_scrollbar(shell, overlay);
    let list_area = if scrollbar.is_some() {
        Rect {
            width: area.width.saturating_sub(1),
            ..area
        }
    } else {
        area
    };
    let start = lx_inventory_visible_start(overlay, max_items);
    let selected = overlay.selected.min(overlay.items.len() - 1);
    let row_h = usize::from(lx_inventory_row_height(overlay.kind));
    let mcp_label_width = if overlay.kind == LxInventoryKind::Mcp {
        overlay
            .items
            .iter()
            .map(|item| sanitize_line(&item.name).width())
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    for (visible, (index, item)) in overlay
        .items
        .iter()
        .enumerate()
        .skip(start)
        .take(max_items)
        .enumerate()
    {
        let row_y = list_area.y.saturating_add((visible * row_h) as u16);
        if overlay.kind == LxInventoryKind::Mcp {
            render_mcp_item(
                frame,
                list_area,
                row_y,
                item,
                index == selected,
                mcp_label_width,
            );
        } else {
            render_item(frame, list_area, row_y, item, index == selected);
        }
    }
    if let Some(bar) = scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }
}

/// 单行对齐渲染 MCP 条目（与 `/mcp` 面板同构：名称列对齐 + 工具数量列 + 右对齐状态标签）。
fn render_mcp_item(
    frame: &mut Frame<'_>,
    area: Rect,
    y: u16,
    item: &LxInventoryItem,
    selected: bool,
    label_width: usize,
) {
    let highlight = if selected {
        style::overlay_selection()
    } else {
        Style::default()
    };
    let width = usize::from(area.width);
    if width == 0 {
        return;
    }
    if selected {
        frame
            .buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 1), highlight);
    }
    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let marker_w = marker.width();

    let status_raw = item
        .status
        .as_deref()
        .map(sanitize_line)
        .unwrap_or_default();
    let tag_label = (!status_raw.is_empty())
        .then(|| format!("[{status_raw}]"))
        .filter(|tag| width >= marker_w + 4 + MCP_COLUMN_GAP + tag.width());
    let tag_width = tag_label.as_ref().map_or(0, |tag| tag.width());
    let max_label_width = if tag_width > 0 {
        width.saturating_sub(marker_w + tag_width + 1)
    } else {
        width.saturating_sub(marker_w)
    };
    let effective_label_width = label_width.min(max_label_width);
    let clean_name = sanitize_line(&item.name);
    let truncated_name = text::truncate_to_width(&clean_name, effective_label_width);
    let name_pad = effective_label_width.saturating_sub(truncated_name.width());
    let padded_name = format!("{truncated_name}{}", " ".repeat(name_pad));

    let reserved = marker_w
        + padded_name.width()
        + MCP_COLUMN_GAP
        + tag_label
            .as_ref()
            .map_or(0, |tag| MCP_COLUMN_GAP + tag.width());
    let tools_width = width.saturating_sub(reserved);
    let clean_tools = sanitize_line(&item.detail);
    let tools_text = if tools_width == 0 || clean_tools.is_empty() {
        String::new()
    } else {
        text::truncate_to_width(&clean_tools, tools_width)
    };

    let disabled_in_settings = status_raw == text::LX_MCP_STATUS_DISABLED_SETTINGS;
    let name_style = if disabled_in_settings {
        style::muted().patch(highlight)
    } else if selected {
        style::strong().patch(highlight)
    } else {
        style::text()
    };
    let mut spans = vec![
        Span::styled(marker, style::strong().patch(highlight)),
        Span::styled(padded_name, name_style),
    ];
    if !tools_text.is_empty() {
        spans.push(Span::styled(" ".repeat(MCP_COLUMN_GAP), highlight));
        spans.push(Span::styled(tools_text, style::muted().patch(highlight)));
    }
    if let Some(tag) = tag_label {
        let used: usize = spans.iter().map(|span| span.content.width()).sum();
        if used + tag.width() <= width {
            let pad = width - used - tag.width();
            if pad > 0 {
                spans.push(Span::styled(" ".repeat(pad), highlight));
            }
            let tag_style = if status_raw == text::LX_MCP_STATUS_CONNECTED {
                highlight.patch(style::chat_tool_verb())
            } else if status_raw == text::LX_MCP_STATUS_CONNECTING {
                highlight.patch(style::agent_warn())
            } else {
                highlight.patch(style::agent_fail())
            };
            spans.push(Span::styled(tag, tag_style));
        }
    } else {
        let used: usize = spans.iter().map(|span| span.content.width()).sum();
        let pad = width.saturating_sub(used);
        if pad > 0 {
            spans.push(Span::styled(" ".repeat(pad), highlight));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(area.x, y, area.width, 1),
    );
}

fn render_item(frame: &mut Frame<'_>, area: Rect, y: u16, item: &LxInventoryItem, selected: bool) {
    let highlight = if selected {
        style::overlay_selection()
    } else {
        Style::default()
    };
    if selected {
        frame
            .buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 2), highlight);
    }
    let width = usize::from(area.width);
    if width == 0 {
        return;
    }
    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let marker_w = marker.width();

    let scope_tag = if item.scope.is_empty() {
        String::new()
    } else {
        format!(" [{}]", sanitize_line(&item.scope))
    };
    let status_raw = item
        .status
        .as_deref()
        .map(sanitize_line)
        .unwrap_or_default();
    let status_budget = width.saturating_sub(marker_w + 6) / 2;
    let status_text = if !status_raw.is_empty() && status_budget >= 4 {
        text::ellipsize_width(&status_raw, status_budget)
    } else {
        String::new()
    };
    let status_reserved = if status_text.is_empty() {
        0
    } else {
        status_text.width().saturating_add(1)
    };

    let left_budget = width.saturating_sub(marker_w + status_reserved);
    let show_scope = !scope_tag.is_empty() && left_budget >= scope_tag.width().saturating_add(4);
    let scope_w = if show_scope { scope_tag.width() } else { 0 };
    let name_budget = left_budget.saturating_sub(scope_w).max(1);
    let clean_name = sanitize_line(&item.name);
    let clipped_name = text::ellipsize_width(&clean_name, name_budget);

    let name_style = if selected {
        style::strong().patch(highlight)
    } else {
        style::text()
    };
    let mut line1_spans = vec![
        Span::styled(marker, style::strong().patch(highlight)),
        Span::styled(clipped_name.clone(), name_style),
    ];
    let mut used_left = marker_w + clipped_name.width();
    if show_scope {
        line1_spans.push(Span::styled(
            scope_tag.clone(),
            style::muted().patch(highlight),
        ));
        used_left += scope_w;
    }
    if !status_text.is_empty() {
        let pad = width.saturating_sub(used_left + status_text.width());
        if pad > 0 {
            line1_spans.push(Span::styled(
                " ".repeat(pad),
                Style::default().patch(highlight),
            ));
        }
        let status_style = if item.is_error {
            highlight.patch(style::agent_fail())
        } else if status_raw.starts_with("ready") {
            highlight.patch(style::chat_tool_verb())
        } else {
            style::muted().patch(highlight)
        };
        line1_spans.push(Span::styled(status_text, status_style));
    } else {
        let pad = width.saturating_sub(used_left);
        if pad > 0 {
            line1_spans.push(Span::styled(
                " ".repeat(pad),
                Style::default().patch(highlight),
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(line1_spans)),
        Rect::new(area.x, y, area.width, 1),
    );

    let indent = if width > 6 { "  └─ " } else { "  " };
    let detail_budget = width.saturating_sub(indent.width()).max(1);
    let clean_detail = sanitize_line(&item.detail);
    let clipped_detail = if item.reveal_path.is_some() {
        text::compact_path_middle(&clean_detail, detail_budget)
    } else {
        text::ellipsize_width(&clean_detail, detail_budget)
    };
    let pad2 = width.saturating_sub(indent.width() + clipped_detail.width());
    let line2_spans = vec![
        Span::styled(indent, style::muted().patch(highlight)),
        Span::styled(clipped_detail, style::muted().patch(highlight)),
        Span::styled(" ".repeat(pad2), Style::default().patch(highlight)),
    ];
    frame.render_widget(
        Paragraph::new(Line::from(line2_spans)),
        Rect::new(area.x, y.saturating_add(1), area.width, 1),
    );
}

fn sanitize_line(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch == '\n' || ch == '\r' || ch == '\t' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests;

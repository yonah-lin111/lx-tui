//! 菜单组件：锚点定位、项渲染与命中；不依赖应用领域数据。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::ui::widgets::clear;
use crate::ui::{style, text};

/// 菜单最小宽度（列，含边框）。
const MIN_WIDTH: u16 = 14;
/// 菜单左右内边距合计（含边框）。
const HORIZONTAL_PADDING: usize = 4;

/// 菜单几何：整体区域、可见项矩形与当前滚动起点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuLayout {
    pub area: Rect,
    pub item_rects: Vec<Rect>,
    pub scroll: usize,
}

/// 按锚点与标签计算菜单几何；锚点与尺寸均夹取到屏幕内。
///
/// 对齐 herdr 右键菜单：无标题行与内部横线，仅上下直角边框包裹列表项（高 = 项数 + 2）。
pub fn layout<S: AsRef<str>>(
    screen: Rect,
    anchor: (u16, u16),
    title: &str,
    labels: &[S],
) -> MenuLayout {
    layout_scrolled(screen, anchor, title, labels, None, None)
}

/// 按锚点、标签、高亮项与显式滚动偏移计算可滚动菜单几何；仅对可见项生成内框 `item_rects`。
pub fn layout_scrolled<S: AsRef<str>>(
    screen: Rect,
    anchor: (u16, u16),
    _title: &str,
    labels: &[S],
    selected: Option<usize>,
    scroll: Option<usize>,
) -> MenuLayout {
    let max_label = labels
        .iter()
        .map(|label| label.as_ref().width())
        .max()
        .unwrap_or_default();
    let width = u16::try_from(max_label.saturating_add(HORIZONTAL_PADDING))
        .unwrap_or(u16::MAX)
        .max(MIN_WIDTH)
        .min(screen.width);
    let height = u16::try_from(labels.len().saturating_add(2))
        .unwrap_or(u16::MAX)
        .min(screen.height);
    let x = anchor
        .0
        .clamp(screen.x, screen.x + screen.width.saturating_sub(width));
    let y = anchor
        .1
        .clamp(screen.y, screen.y + screen.height.saturating_sub(height));
    let area = Rect::new(x, y, width, height);
    let visible = usize::from(height.saturating_sub(2)).min(labels.len());
    let max_scroll = labels.len().saturating_sub(visible);
    let effective_scroll = if visible == 0 || labels.is_empty() {
        0
    } else {
        match scroll {
            Some(offset) => offset.min(max_scroll),
            None => selected.map_or(0, |sel| {
                let sel = sel.min(labels.len() - 1);
                sel.saturating_add(1)
                    .saturating_sub(visible)
                    .min(max_scroll)
            }),
        }
    };
    let shown = visible.min(labels.len().saturating_sub(effective_scroll));
    let item_top = area.y.saturating_add(1);
    let item_w = area.width.saturating_sub(2);
    let item_rects = (0..shown)
        .map(|index| {
            Rect::new(
                area.x.saturating_add(1),
                item_top.saturating_add(index as u16),
                item_w,
                1,
            )
        })
        .collect();
    MenuLayout {
        area,
        item_rects,
        scroll: effective_scroll,
    }
}

/// 命中菜单项索引；未命中返回 None（不会命中边框行，且自动叠加滚动偏移）。
pub fn item_at(layout: &MenuLayout, column: u16, row: u16) -> Option<usize> {
    layout
        .item_rects
        .iter()
        .position(|rect| rect.contains((column, row).into()))
        .map(|idx| layout.scroll + idx)
}

/// 渲染菜单：清底、强调色边框与顶栏标题框、逐项文本；选中项使用悬停高亮，待确认项使用危险红底高亮。
pub fn render<S: AsRef<str>>(
    frame: &mut Frame<'_>,
    layout: &MenuLayout,
    title: &str,
    labels: &[S],
    selected: Option<usize>,
) {
    render_with_confirm(frame, layout, title, labels, selected, None);
}

/// 渲染菜单（支持指定某一项处于行内二次确认态；对齐 herdr 右键菜单：无标题栏、左侧 1 列内边距）。
pub fn render_with_confirm<S: AsRef<str>>(
    frame: &mut Frame<'_>,
    layout: &MenuLayout,
    _title: &str,
    labels: &[S],
    selected: Option<usize>,
    confirming: Option<usize>,
) {
    clear::render(frame, layout.area);
    let block = Block::bordered().border_style(style::accent());
    frame.render_widget(block, layout.area);
    let width = usize::from(layout.area.width.saturating_sub(2));
    let text_budget = width.saturating_sub(1);
    for (local_idx, rect) in layout.item_rects.iter().enumerate() {
        let index = layout.scroll + local_idx;
        let Some(label) = labels.get(index) else {
            continue;
        };
        if rect.y >= layout.area.bottom().saturating_sub(1) {
            continue;
        }
        let item_style = if confirming == Some(index) {
            style::menu_confirm()
        } else if selected == Some(index) {
            style::overlay_selection()
        } else {
            style::text()
        };
        let label_text = label.as_ref();
        let fitted = if label_text.width() <= text_budget {
            label_text.to_string()
        } else {
            text::ellipsize(label_text, text_budget)
        };
        let rendered = if width > 0 {
            format!(" {fitted}")
        } else {
            String::new()
        };
        let line = Line::from(Span::styled(rendered, item_style));
        frame.render_widget(Paragraph::new(line).style(item_style), *rect);
    }
}

#[cfg(test)]
mod tests;

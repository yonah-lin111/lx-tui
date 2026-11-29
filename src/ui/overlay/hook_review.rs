//! 仓库 `.lx/hooks.json` 信任审查模态弹窗几何、命中与渲染。
//!
//! 严格复用 `widgets::modal` + `clear::render`（无背景底色、直角边框、`DIM` 压暗底层、
//! 无 `├───┤` 分割线与 `[✕]`），展示新增/篡改 Hook 清单、滚动条与三个胶囊按钮。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::overlay::{HookReviewButton, HookReviewDialog};
use crate::ui::widgets;
use crate::ui::{style, text};

const BUTTON_GAP: u16 = 2;

/// 弹窗布局与命中几何（渲染与鼠标命中共用）。
#[derive(Debug, Clone)]
pub struct HookReviewLayout {
    pub area: Rect,
    pub inner: Rect,
    pub list_area: Rect,
    pub scroll: usize,
    pub max_scroll: usize,
    pub visible_rows: usize,
    pub scrollbar: Option<widgets::scrollbar::ScrollbarLayout>,
    pub buttons: [Rect; 3],
}

/// 计算 `HookReview` 弹窗外框（按屏幕 80% 居中，夹紧最小/最大尺寸）。
pub fn hook_review_rect(screen: Rect) -> Option<Rect> {
    if screen.width < 32 || screen.height < 12 {
        return None;
    }
    let max_w = screen.width.saturating_sub(4);
    let max_h = screen.height.saturating_sub(4);
    let w = (u32::from(screen.width) * 80 / 100)
        .clamp(56, 92)
        .min(u32::from(max_w)) as u16;
    let h = (u32::from(screen.height) * 70 / 100)
        .clamp(12, 26)
        .min(u32::from(max_h)) as u16;
    let x = screen.x.saturating_add(screen.width.saturating_sub(w) / 2);
    let y = screen.y.saturating_add(screen.height.saturating_sub(h) / 2);
    Some(Rect::new(x, y, w, h))
}

/// 计算 `HookReview` 弹窗完整布局（警示区 + 滚动清单 + 底部三按钮）。
pub fn compute_hook_review_layout(
    screen: Rect,
    dialog: &HookReviewDialog,
) -> Option<HookReviewLayout> {
    let area = hook_review_rect(screen)?;
    let shell = widgets::modal::layout(screen, area.width, area.height)?;
    let inner = shell.inner;
    if inner.width == 0 || inner.height < 4 {
        return None;
    }

    let warning_lines = text::wrap(
        &text::hook_review_warning(dialog.items.len()),
        usize::from(inner.width),
    );
    let warning_h = warning_lines.len().min(3) as u16;
    // 警告行 + 1 行空行 + 清单 + 1 行空行 + 1 行按钮
    let reserved = warning_h.saturating_add(3);
    let list_h = inner.height.saturating_sub(reserved).max(1);
    let list_area = Rect::new(
        inner.x,
        inner.y.saturating_add(warning_h).saturating_add(1),
        inner.width,
        list_h,
    );

    let total_rows = dialog.items.len();
    let visible_rows = usize::from(list_area.height);
    let max_scroll = total_rows.saturating_sub(visible_rows);
    let scroll = dialog.scroll.min(max_scroll);
    let scrollbar = if total_rows > visible_rows && visible_rows > 0 {
        widgets::scrollbar::layout(list_area, total_rows, visible_rows, scroll)
    } else {
        None
    };

    let trust_label = if dialog.confirming_trust_all {
        text::LX_HOOK_REVIEW_BTN_TRUST_CONFIRM
    } else {
        text::LX_HOOK_REVIEW_BTN_TRUST
    };
    let button_row_y = inner.height.saturating_sub(1);
    let btn_vec = widgets::modal::button_row(
        inner,
        &[
            text::LX_HOOK_REVIEW_BTN_REVIEW,
            trust_label,
            text::LX_HOOK_REVIEW_BTN_SKIP,
        ],
        BUTTON_GAP,
        button_row_y,
    );
    let buttons = [
        btn_vec.first().copied().unwrap_or_default(),
        btn_vec.get(1).copied().unwrap_or_default(),
        btn_vec.get(2).copied().unwrap_or_default(),
    ];

    Some(HookReviewLayout {
        area: shell.area,
        inner,
        list_area,
        scroll,
        max_scroll,
        visible_rows,
        scrollbar,
        buttons,
    })
}

/// 命中底部三个按钮之一。
pub fn hook_review_button_at(
    screen: Rect,
    dialog: &HookReviewDialog,
    column: u16,
    row: u16,
) -> Option<HookReviewButton> {
    let layout = compute_hook_review_layout(screen, dialog)?;
    match widgets::modal::button_at(&layout.buttons, column, row) {
        Some(0) => Some(HookReviewButton::ReviewInHooks),
        Some(1) => Some(HookReviewButton::TrustAll),
        Some(2) => Some(HookReviewButton::SkipUntrusted),
        _ => None,
    }
}

/// 渲染 `Overlay::HookReview` 弹窗。
pub fn render_hook_review(frame: &mut Frame<'_>, screen: Rect, dialog: &HookReviewDialog) {
    let Some(layout) = compute_hook_review_layout(screen, dialog) else {
        return;
    };
    let shell = widgets::modal::ModalShell {
        area: layout.area,
        inner: layout.inner,
    };
    widgets::modal::render(frame, &shell, text::LX_HOOK_REVIEW_TITLE);

    let width = usize::from(layout.inner.width);
    let warning_lines = text::wrap(&text::hook_review_warning(dialog.items.len()), width);
    for (idx, line) in warning_lines.iter().take(3).enumerate() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                text::ellipsize(line, width),
                style::agent_warn(),
            )),
            Rect::new(
                layout.inner.x,
                layout.inner.y.saturating_add(idx as u16),
                layout.inner.width,
                1,
            ),
        );
    }

    let content_w = usize::from(
        layout
            .list_area
            .width
            .saturating_sub(if layout.scrollbar.is_some() { 1 } else { 0 }),
    );
    for row_idx in 0..layout.visible_rows {
        let item_idx = layout.scroll + row_idx;
        let Some(item) = dialog.items.get(item_idx) else {
            break;
        };
        let badge = item.status_badge();
        let line_text = format!(
            "{} · {} · {} · {}",
            item.event_name.pascal_name(),
            badge,
            item.handler_type,
            item.summary
        );
        let clipped = text::ellipsize(&line_text, content_w);
        let y = layout.list_area.y.saturating_add(row_idx as u16);
        let prefix = format!("{} · {badge}", item.event_name.pascal_name());
        let spans = if clipped.starts_with(&prefix) {
            vec![
                Span::styled(
                    item.event_name.pascal_name(),
                    style::text().add_modifier(Modifier::BOLD),
                ),
                Span::styled(" · ", style::muted()),
                Span::styled(badge, style::agent_warn()),
                Span::styled(&clipped[prefix.len()..], style::text()),
            ]
        } else {
            vec![Span::styled(clipped, style::text())]
        };
        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(layout.list_area.x, y, content_w as u16, 1),
        );
    }

    if let Some(bar) = layout.scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }

    let trust_label = if dialog.confirming_trust_all {
        text::LX_HOOK_REVIEW_BTN_TRUST_CONFIRM
    } else {
        text::LX_HOOK_REVIEW_BTN_TRUST
    };
    let trust_style = if dialog.confirming_trust_all {
        style::button_danger()
    } else {
        style::button_secondary()
    };
    let specs = [
        (
            HookReviewButton::ReviewInHooks,
            text::LX_HOOK_REVIEW_BTN_REVIEW,
            style::button_primary(),
        ),
        (HookReviewButton::TrustAll, trust_label, trust_style),
        (
            HookReviewButton::SkipUntrusted,
            text::LX_HOOK_REVIEW_BTN_SKIP,
            style::button_secondary(),
        ),
    ];
    for (idx, (kind, label, base_style)) in specs.into_iter().enumerate() {
        let rect = layout.buttons[idx];
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        let st = if dialog.hovered_button == Some(kind) {
            base_style.add_modifier(Modifier::BOLD)
        } else {
            base_style
        };
        frame.render_widget(Paragraph::new(Span::styled(label, st)), rect);
    }
}

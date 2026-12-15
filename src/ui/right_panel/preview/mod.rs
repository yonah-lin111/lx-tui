//! 右侧统一容器 `Preview` 面板渲染入口与内部子 Tab 分派。
//!
//! 纯只读渲染：严禁修改状态或执行 IO；
//! - 顶栏首行（`inner.y`）左侧展示可扩展子 Tab（本期仅 `Grill`），右侧保留当前 Tab 状态摘要；
//! - `inner.y + 1` 绘制全宽分割线；
//! - 内容区与底部操作栏按 `preview.active_tab` 分派至对应子模块。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::state::AppState;
use crate::app::state::lx::preview::{LxPreviewState, PreviewTab};
use crate::tiling;
use crate::ui::{style, text, widgets};

mod grill;
mod selection;
pub use selection::{content_cell, content_cell_clamped, selected_text, unit_cell_range};

/// Preview 面板可点击命中区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewHit {
    SwitchTab(PreviewTab),
    ToggleRound(usize),
    FocusQuestion(usize),
    SelectOption(usize, usize),
    FocusNotes,
    AcceptRec,
    AcceptAll,
    SubmitRound,
}

pub(super) struct RenderLine {
    pub(super) spans: Vec<(String, Style)>,
    /// 右对齐徽标（如题卡首行右上角 `[✓]`），渲染时贴齐内容区右缘并防止正文覆盖。
    pub(super) right_spans: Vec<(String, Style)>,
    pub(super) fill_bg: Option<(u16, u16, Style)>,
    pub(super) hit: Option<PreviewHit>,
    pub(super) input_cursor: Option<(u16, u16)>,
}

impl RenderLine {
    pub(super) fn plain(text: impl Into<String>, st: Style, hit: Option<PreviewHit>) -> Self {
        Self {
            spans: vec![(text.into(), st)],
            right_spans: Vec::new(),
            fill_bg: None,
            hit,
            input_cursor: None,
        }
    }

    pub(super) fn plain_text(&self) -> String {
        let mut out = String::new();
        for (seg, _) in &self.spans {
            out.push_str(seg);
        }
        out
    }
}

/// 返回子 Tab 的英文展示标签。
pub(super) const fn tab_label(tab: PreviewTab) -> &'static str {
    match tab {
        PreviewTab::Grill => text::PREVIEW_TAB_GRILL,
    }
}

/// 计算顶栏子 Tab 命中矩形（与 `render_header` 严格共享同一排布几何）。
pub fn tab_rects(inner: Rect, preview: &LxPreviewState) -> Vec<(PreviewTab, Rect)> {
    let mut out = Vec::new();
    if inner.width == 0 || inner.height == 0 {
        return out;
    }
    let mut x = inner.x.saturating_add(1);
    let limit = inner.right();
    for (idx, tab) in PreviewTab::ALL.into_iter().enumerate() {
        if idx > 0 {
            if x.saturating_add(1) >= limit {
                break;
            }
            x = x.saturating_add(1);
        }
        let show_badge = preview.active_tab != tab && preview.has_pending_in(tab);
        let label = if show_badge {
            format!(" {} ? ", tab_label(tab))
        } else {
            format!(" {} ", tab_label(tab))
        };
        let w = u16::try_from(UnicodeWidthStr::width(label.as_str())).unwrap_or(0);
        if w == 0 || x >= limit {
            break;
        }
        let clamped_w = w.min(limit.saturating_sub(x));
        out.push((tab, Rect::new(x, inner.y, clamped_w, 1)));
        x = x.saturating_add(clamped_w);
    }
    out
}

/// 统一计算 Preview 内容区矩形与行集，供 `render`、`hit_at`、选区和复制共用。
pub(super) fn preview_body_geometry(
    panel: Rect,
    state: &AppState,
) -> Option<(Rect, u16, usize, Vec<RenderLine>)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height < 3 {
        return None;
    }
    let pane = state.active_pane().filter(|p| p.is_lx_host())?;
    let preview = &pane.lx.preview;
    match preview.active_tab {
        PreviewTab::Grill => grill::body_geometry(inner, preview),
    }
}

/// 计算当前 Preview 内容区的最大合法滚动行号（供滚轮钳制，防止底部过滚后上滚迟滞）。
pub fn max_scroll(panel: Rect, state: &AppState) -> usize {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height < 3 {
        return 0;
    }
    let Some(pane) = state.active_pane().filter(|p| p.is_lx_host()) else {
        return 0;
    };
    let preview = &pane.lx.preview;
    match preview.active_tab {
        PreviewTab::Grill => grill::max_scroll(inner, preview),
    }
}

/// 渲染右侧 `Preview` 面板体；返回硬件光标绝对坐标（仅聚焦且处于文本输入槽时）。
pub(super) fn render(frame: &mut Frame<'_>, panel: Rect, state: &AppState) -> Option<(u16, u16)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let buf = frame.buffer_mut();

    let Some(pane) = state.active_pane().filter(|p| p.is_lx_host()) else {
        render_centered_empty(
            buf,
            inner,
            text::PREVIEW_EMPTY_NO_LX,
            text::PREVIEW_EMPTY_NO_LX_HINT,
        );
        return None;
    };

    let preview = &pane.lx.preview;

    // 1. 顶栏（左侧子 Tab 栏 + 右侧当前 Tab 状态摘要）+ 分割线
    let sid_short = pane
        .effective_lx_session_id()
        .map(|s| s.chars().take(12).collect::<String>())
        .unwrap_or_else(|| "new".to_string());
    render_header(buf, inner, preview, &sid_short);

    if inner.height < 3 {
        return None;
    }
    let div_y = inner.y.saturating_add(1);
    draw_divider(buf, inner.x, div_y, inner.width);

    // 2. 按当前子 Tab 渲染主体与底栏
    match preview.active_tab {
        PreviewTab::Grill => grill::render_body(frame, inner, state, preview),
    }
}

/// 计算鼠标坐标在 Preview 面板中的命中目标。
pub fn hit_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<PreviewHit> {
    let inner = tiling::pane_inner_rect(panel);
    if !inner.contains((column, row).into()) {
        return None;
    }
    let pane = state.active_pane().filter(|p| p.is_lx_host())?;
    let preview = &pane.lx.preview;

    // 顶栏子 Tab 命中（即使内容区为空也允许切换子 Tab）
    if row == inner.y {
        for (tab, rect) in tab_rects(inner, preview) {
            if rect.contains((column, row).into()) {
                return Some(PreviewHit::SwitchTab(tab));
            }
        }
        return None;
    }

    if inner.height < 3 {
        return None;
    }

    match preview.active_tab {
        PreviewTab::Grill => grill::hit_at(inner, preview, column, row),
    }
}

/// 渲染 Preview 顶栏：左侧子 Tab 栏 + 右侧当前 Tab 状态摘要（防重叠）。
fn render_header(buf: &mut Buffer, inner: Rect, preview: &LxPreviewState, sid_short: &str) {
    let rects = tab_rects(inner, preview);
    let mut tabs_end = inner.x;
    for (idx, (tab, rect)) in rects.iter().enumerate() {
        if idx > 0 {
            let sep_x = rect.x.saturating_sub(1);
            if sep_x < inner.right() {
                buf.set_stringn(sep_x, inner.y, "│", 1, style::border(false));
            }
        }
        let active = preview.active_tab == *tab;
        let show_badge = !active && preview.has_pending_in(*tab);
        let base_st = if active {
            style::right_tab_active()
        } else {
            style::muted()
        };
        if show_badge {
            let prefix = format!(" {} ", tab_label(*tab));
            let prefix_w = u16::try_from(UnicodeWidthStr::width(prefix.as_str())).unwrap_or(0);
            buf.set_stringn(rect.x, rect.y, &prefix, usize::from(rect.width), base_st);
            let bx = rect.x.saturating_add(prefix_w);
            if bx < rect.right() {
                let badge_st = Style::default()
                    .fg(Color::Indexed(173))
                    .add_modifier(Modifier::BOLD);
                buf.set_stringn(
                    bx,
                    rect.y,
                    "? ",
                    usize::from(rect.right().saturating_sub(bx)),
                    badge_st,
                );
            }
        } else {
            let label = format!(" {} ", tab_label(*tab));
            buf.set_stringn(rect.x, rect.y, &label, usize::from(rect.width), base_st);
        }
        tabs_end = rect.right();
    }

    let (status_hdr, status_style) = match preview.active_tab {
        PreviewTab::Grill => {
            if let Some(pending) = preview.active_pending() {
                (
                    format!(
                        "● Round {} ({}/{}) ",
                        pending.round_index,
                        pending.answered_count(),
                        pending.question_count()
                    ),
                    Style::default().fg(Color::Indexed(173)),
                )
            } else if !preview.rounds.is_empty() {
                (
                    format!(
                        "{} rounds {} ",
                        preview.rounds.len(),
                        text::PREVIEW_BADGE_LOCKED
                    ),
                    style::muted(),
                )
            } else {
                (format!("lx · {sid_short} "), style::muted())
            }
        }
    };
    let status_w = u16::try_from(UnicodeWidthStr::width(status_hdr.as_str())).unwrap_or(0);
    let sx = inner.right().saturating_sub(status_w);
    if status_w > 0 && sx > tabs_end.saturating_add(1) {
        buf.set_stringn(
            sx,
            inner.y,
            &status_hdr,
            usize::from(status_w),
            status_style,
        );
    }
}

/// 渲染通用文档行集（含背景填充、右对齐徽标、硬件光标与文本选区反色高亮）。
///
/// `virtual_total` 包含底部滚动留白（overscroll padding），确保滚动条滑块与 `max_scroll` 严格同步。
pub(super) fn render_lines_viewport(
    frame: &mut Frame<'_>,
    body_rect: Rect,
    content_w: u16,
    lines: &[RenderLine],
    virtual_total: usize,
    start: usize,
    state: &AppState,
) -> Option<(u16, u16)> {
    let buf = frame.buffer_mut();
    let total = virtual_total.max(lines.len());
    let visible = usize::from(body_rect.height);
    let mut cursor_pos = None;
    let sel_range = state.preview_selection.and_then(|s| s.range());

    for (row_offset, line) in lines.iter().skip(start).take(visible).enumerate() {
        let y = body_rect.y.saturating_add(row_offset as u16);
        let limit = body_rect.x.saturating_add(content_w);
        let line_idx = (start + row_offset) as i32;
        if let Some((x_off, fill_w, bg_style)) = line.fill_bg {
            let fx = body_rect.x.saturating_add(x_off);
            let max_w = limit.saturating_sub(fx);
            let fw = if fill_w == 0 {
                max_w
            } else {
                fill_w.min(max_w)
            };
            if fw > 0 {
                buf.set_style(Rect::new(fx, y, fw, 1), bg_style);
            }
        }

        let right_w: u16 = line
            .right_spans
            .iter()
            .map(|(s, _)| u16::try_from(UnicodeWidthStr::width(s.as_str())).unwrap_or(0))
            .sum();
        let left_limit = if right_w > 0 {
            limit.saturating_sub(right_w.saturating_add(1))
        } else {
            limit
        };

        let mut x = body_rect.x;
        for (seg, st) in &line.spans {
            if x >= left_limit {
                break;
            }
            let avail = usize::from(left_limit.saturating_sub(x));
            buf.set_stringn(x, y, seg, avail, *st);
            let w = u16::try_from(UnicodeWidthStr::width(seg.as_str())).unwrap_or(0);
            x = x.saturating_add(w).min(left_limit);
        }

        if right_w > 0 && right_w <= content_w {
            let mut rx = limit.saturating_sub(right_w);
            for (seg, st) in &line.right_spans {
                if rx >= limit {
                    break;
                }
                let avail = usize::from(limit.saturating_sub(rx));
                buf.set_stringn(rx, y, seg, avail, *st);
                let w = u16::try_from(UnicodeWidthStr::width(seg.as_str())).unwrap_or(0);
                rx = rx.saturating_add(w).min(limit);
            }
        }

        if state.preview_focused()
            && let Some((x_off, cur_col)) = line.input_cursor
        {
            let cx = body_rect
                .x
                .saturating_add(x_off)
                .saturating_add(cur_col)
                .min(limit.saturating_sub(1));
            cursor_pos = Some((cx, y));
        }

        // 文本选区反色高亮（与 lx 消息列表同款）
        if let Some(((r0, c0), (r1, c1))) = sel_range
            && line_idx >= r0
            && line_idx <= r1
        {
            let sc = if line_idx == r0 { c0 } else { 0 };
            let ec = if line_idx == r1 { c1 } else { content_w }.min(content_w);
            for col in sc..ec {
                if let Some(cell) = buf.cell_mut((body_rect.x.saturating_add(col), y)) {
                    cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
                }
            }
        }
    }

    if let Some(sb) = widgets::scrollbar::layout(body_rect, total, visible, start) {
        widgets::scrollbar::render(frame, &sb);
    }

    cursor_pos
}

pub(super) fn render_centered_empty(buf: &mut Buffer, area: Rect, title: &str, hint: &str) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mid_y = area.y.saturating_add(area.height / 2);
    let title_w = u16::try_from(UnicodeWidthStr::width(title)).unwrap_or(0);
    let tx = area
        .x
        .saturating_add(area.width.saturating_sub(title_w) / 2);
    buf.set_stringn(tx, mid_y, title, usize::from(area.width), style::text());
    if mid_y.saturating_add(1) < area.bottom() {
        let hint_w = u16::try_from(UnicodeWidthStr::width(hint)).unwrap_or(0);
        let hx = area.x.saturating_add(area.width.saturating_sub(hint_w) / 2);
        buf.set_stringn(
            hx,
            mid_y.saturating_add(1),
            hint,
            usize::from(area.width),
            style::muted(),
        );
    }
}

pub(super) fn draw_divider(buf: &mut Buffer, x: u16, y: u16, width: u16) {
    let line = "─".repeat(usize::from(width));
    buf.set_stringn(x, y, &line, usize::from(width), style::border(false));
}

#[cfg(test)]
mod tests;

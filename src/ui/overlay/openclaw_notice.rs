//! OpenClaw 通知中心（Notice）大尺寸手风琴模态：几何计算、精确命中测试与纯只读渲染。
//!
//! 视觉与交互严格遵循 `docs/standards/tui-design-requirements.md`：
//! 底层画面施加 `DIM` 压暗、`clear::render_buffer` 清底、直角 `style::accent()` 边框、
//! 顶边框内首行粗体标题与 1 行呼吸区，无内部分割线与 `[✕]` 关闭按钮，
//! 滚动条仅绘制 `▐` 滑块，底部按钮采用无方括号实心胶囊样式。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::overlay::openclaw_notice::{OpenClawNoticeDialog, OpenClawNoticeHit};
use crate::app::state::openclaw_notice::{OpenClawNotice, OpenClawNoticeKind};
use crate::ui::widgets;
use crate::ui::{style, text};

/// 选中展开通知的正文最大显示行数（超出部分在末行尾追加 `…`）。
pub const MAX_EXPANDED_BODY_LINES: usize = 10;

/// 模态标题与空态英文文案。
const NOTICE_MODAL_TITLE: &str = "OpenClaw Notices";
const NOTICE_MODAL_EMPTY: &str = "No OpenClaw notices";

/// 行内动作按钮文案（仅出现在当前选中展开条目第 1 行右侧）。
const INLINE_OPEN_LABEL: &str = "[ Open ]";
const INLINE_DISMISS_LABEL: &str = "[ × ]";

/// 底栏实心胶囊按钮文案（无外侧方括号）。
const FOOTER_OPEN_LABEL: &str = " ↵ open ";
const FOOTER_DISMISS_LABEL: &str = " d dismiss ";
const FOOTER_CLEAR_ALL_LABEL: &str = " c clear all ";
const FOOTER_CLOSE_LABEL: &str = " esc close ";

/// 底栏按钮间距（优先 2 列，窄屏降级为 1 列）。
const FOOTER_BUTTON_GAP: u16 = 2;

/// 通知模态鼠标命中结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoticeModalHit {
    /// 点击在模态框外（关闭模态）。
    Outside,
    /// 点击在模态框内部空白区域、分隔空行、边框或呼吸区（保持模态打开）。
    InsideBlank,
    /// 点击在通知条目可见区域（选中并展开该条）。
    ItemRow(usize),
    /// 点击选中条目的行内 `[ Open ]` 按钮。
    InlineOpen(usize),
    /// 点击选中条目的行内 `[ × ]` 删除按钮。
    InlineDismiss(usize),
    /// 点击底栏 ` ↵ open ` 按钮。
    FooterOpen,
    /// 点击底栏 ` d dismiss ` 按钮。
    FooterDismiss,
    /// 点击底栏 ` c clear all ` 按钮。
    FooterClearAll,
    /// 点击底栏 ` esc close ` 按钮。
    FooterClose,
    /// 点击右侧滚动条槽位（按相对比例 `0.0..=1.0` 定位）。
    ScrollbarTrack { ratio: f32 },
}

impl NoticeModalHit {
    /// 提取用于悬停反馈的动作目标（非按钮区域返回 `None`）。
    pub fn to_hover_action(self) -> Option<OpenClawNoticeHit> {
        match self {
            Self::InlineOpen(idx) => Some(OpenClawNoticeHit::InlineOpen(idx)),
            Self::InlineDismiss(idx) => Some(OpenClawNoticeHit::InlineDismiss(idx)),
            Self::FooterOpen => Some(OpenClawNoticeHit::FooterOpen),
            Self::FooterDismiss => Some(OpenClawNoticeHit::FooterDismiss),
            Self::FooterClearAll => Some(OpenClawNoticeHit::FooterClearAll),
            Self::FooterClose => Some(OpenClawNoticeHit::FooterClose),
            Self::Outside | Self::InsideBlank | Self::ItemRow(_) | Self::ScrollbarTrack { .. } => {
                None
            }
        }
    }

    /// 若命中落在某条通知上，返回其条目索引（供条目悬停高亮）。
    pub fn hovered_row(self) -> Option<usize> {
        match self {
            Self::ItemRow(idx) | Self::InlineOpen(idx) | Self::InlineDismiss(idx) => Some(idx),
            _ => None,
        }
    }
}

/// 单条通知在逻辑行坐标系与屏幕视口中的精确几何。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeItemLayout {
    pub index: usize,
    pub start_line: usize,
    pub content_end_line: usize,
    pub block_end_line: usize,
    pub expanded: bool,
    pub header_rect: Option<Rect>,
    pub visible_rect: Option<Rect>,
    pub inline_open_rect: Option<Rect>,
    pub inline_dismiss_rect: Option<Rect>,
    pub body_lines: Vec<String>,
}

/// Notice 大尺寸模态完整纯几何快照（渲染与鼠标命中共用唯一真源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeModalLayout {
    pub area: Rect,
    pub inner: Rect,
    pub list_area: Rect,
    pub content_area: Rect,
    pub total_lines: usize,
    pub visible_lines: usize,
    pub scroll: usize,
    pub max_scroll: usize,
    pub scrollbar: Option<widgets::scrollbar::ScrollbarLayout>,
    pub items: Vec<NoticeItemLayout>,
    pub footer_open: Rect,
    pub footer_dismiss: Rect,
    pub footer_clear_all: Rect,
    pub footer_close: Rect,
}

/// 计算大尺寸居中 Notice 模态外框矩形；屏幕过小（`< 32×10`）返回 `None`。
pub fn notice_modal_rect(screen: Rect) -> Option<Rect> {
    if screen.width < 32 || screen.height < 10 {
        return None;
    }
    let max_w = screen.width.saturating_sub(4);
    let max_h = screen.height.saturating_sub(4);
    let w = (u32::from(screen.width) * 85 / 100)
        .clamp(64, 108)
        .min(u32::from(max_w)) as u16;
    let h = (u32::from(screen.height) * 75 / 100)
        .clamp(16, 36)
        .min(u32::from(max_h)) as u16;
    let x = screen.x.saturating_add(screen.width.saturating_sub(w) / 2);
    let y = screen.y.saturating_add(screen.height.saturating_sub(h) / 2);
    Some(Rect::new(x, y, w, h))
}

/// 将通知创建时间戳格式化为相对时间标签（`just now` / `2m ago` / `1h ago` / `3d ago`）。
pub fn format_relative_time_ms(created_at_ms: i64, now_ms: i64) -> String {
    let elapsed = now_ms.saturating_sub(created_at_ms);
    if elapsed < 60_000 {
        "just now".to_string()
    } else if elapsed < 3_600_000 {
        format!("{}m ago", elapsed / 60_000)
    } else if elapsed < 86_400_000 {
        format!("{}h ago", elapsed / 3_600_000)
    } else {
        format!("{}d ago", elapsed / 86_400_000)
    }
}

/// 纯函数计算 Notice 手风琴模态的完整布局与全部命中矩形。
pub fn compute_notice_layout(
    screen: Rect,
    notices: &[OpenClawNotice],
    dialog: &OpenClawNoticeDialog,
    now_ms: i64,
) -> Option<NoticeModalLayout> {
    let _ = now_ms;
    let area = notice_modal_rect(screen)?;
    let inner = Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(3),
        area.width.saturating_sub(2),
        area.height.saturating_sub(4),
    );
    if inner.width == 0 || inner.height == 0 {
        return None;
    }

    // 高度 >= 4 时在列表与底栏按钮间保留 1 行呼吸空白。
    let footer_reserved = if inner.height >= 4 { 2 } else { 1 };
    let list_h = inner.height.saturating_sub(footer_reserved);
    let list_area = Rect::new(inner.x, inner.y, inner.width, list_h);
    // 固定预留最右 1 列给滚动条槽位，保证滚动条显隐不引起正文重新换行。
    let content_area = Rect::new(
        list_area.x,
        list_area.y,
        list_area.width.saturating_sub(1),
        list_area.height,
    );

    let content_w = usize::from(content_area.width);
    let body_w = content_w.saturating_sub(4).max(1);
    let selected_idx = (!notices.is_empty()).then(|| dialog.selected.min(notices.len() - 1));

    let mut total_lines = 0usize;
    let mut items = Vec::with_capacity(notices.len());
    for (index, notice) in notices.iter().enumerate() {
        let expanded = selected_idx == Some(index);
        let start_line = total_lines;
        let (body_lines, content_end_line) = if expanded {
            let wrapped = wrap_notice_body(&notice.body, body_w, MAX_EXPANDED_BODY_LINES);
            // 展开行 = 头部 1 行 + 折行正文 N 行 + 元信息尾行 1 行。
            let end = start_line + 1 + wrapped.len() + 1;
            (wrapped, end)
        } else {
            // 未选中项固定 2 行：头部 + 单行截断预览。
            (Vec::new(), start_line + 2)
        };
        // 仅条目之间保留 1 行分隔空行，末项后不留多余尾空行。
        let block_end_line = if index + 1 < notices.len() {
            content_end_line + 1
        } else {
            content_end_line
        };
        total_lines = block_end_line;
        items.push(NoticeItemLayout {
            index,
            start_line,
            content_end_line,
            block_end_line,
            expanded,
            header_rect: None,
            visible_rect: None,
            inline_open_rect: None,
            inline_dismiss_rect: None,
            body_lines,
        });
    }

    let visible_lines = usize::from(list_area.height);
    let max_scroll = total_lines.saturating_sub(visible_lines);
    let mut effective_scroll = dialog.scroll.min(max_scroll);

    // 键盘或初始态下同步保证当前选中条目的头部（并在空间允许时整块内容）可见；
    // 滚轮/滚动条手动滚动期间尊重 `dialog.scroll`（对齐 `tui-design-requirements.md`）。
    if !dialog.manual_scroll
        && visible_lines > 0
        && let Some(sel) = selected_idx.and_then(|idx| items.get(idx))
    {
        if sel.start_line < effective_scroll {
            effective_scroll = sel.start_line;
        } else if sel.content_end_line > effective_scroll.saturating_add(visible_lines) {
            let needed = sel.content_end_line.saturating_sub(visible_lines);
            effective_scroll = needed.min(sel.start_line);
        }
        effective_scroll = effective_scroll.min(max_scroll);
    }

    let scrollbar = if visible_lines > 0 {
        widgets::scrollbar::layout(list_area, total_lines, visible_lines, effective_scroll)
    } else {
        None
    };

    let view_end = effective_scroll.saturating_add(visible_lines);
    for item in &mut items {
        let vis_start = item.start_line.max(effective_scroll);
        let vis_end = item.content_end_line.min(view_end);
        if vis_start < vis_end && content_area.width > 0 {
            let y = content_area
                .y
                .saturating_add(u16::try_from(vis_start - effective_scroll).unwrap_or(0));
            let h = u16::try_from(vis_end - vis_start).unwrap_or(0);
            item.visible_rect = Some(Rect::new(content_area.x, y, content_area.width, h));
        }
        if item.start_line >= effective_scroll
            && item.start_line < view_end
            && content_area.width > 0
        {
            let header_y = content_area
                .y
                .saturating_add(u16::try_from(item.start_line - effective_scroll).unwrap_or(0));
            let header_rect = Rect::new(content_area.x, header_y, content_area.width, 1);
            item.header_rect = Some(header_rect);
            if item.expanded {
                let (open_rect, dismiss_rect) = inline_action_rects(header_rect);
                item.inline_open_rect = open_rect;
                item.inline_dismiss_rect = dismiss_rect;
            }
        }
    }

    let (footer_open, footer_dismiss, footer_clear_all, footer_close) = compute_footer_rects(inner);

    Some(NoticeModalLayout {
        area,
        inner,
        list_area,
        content_area,
        total_lines,
        visible_lines,
        scroll: effective_scroll,
        max_scroll,
        scrollbar,
        items,
        footer_open,
        footer_dismiss,
        footer_clear_all,
        footer_close,
    })
}

/// 模态鼠标命中测试：与 `render_openclaw_notice` 共享同一几何来源。
pub fn notice_hit_at(
    screen: Rect,
    notices: &[OpenClawNotice],
    dialog: &OpenClawNoticeDialog,
    now_ms: i64,
    col: u16,
    row: u16,
) -> NoticeModalHit {
    let Some(layout) = compute_notice_layout(screen, notices, dialog, now_ms) else {
        return NoticeModalHit::Outside;
    };
    let pos = (col, row).into();
    if !layout.area.contains(pos) {
        return NoticeModalHit::Outside;
    }

    if layout.footer_open.width > 0 && layout.footer_open.contains(pos) {
        return NoticeModalHit::FooterOpen;
    }
    if layout.footer_dismiss.width > 0 && layout.footer_dismiss.contains(pos) {
        return NoticeModalHit::FooterDismiss;
    }
    if layout.footer_clear_all.width > 0 && layout.footer_clear_all.contains(pos) {
        return NoticeModalHit::FooterClearAll;
    }
    if layout.footer_close.width > 0 && layout.footer_close.contains(pos) {
        return NoticeModalHit::FooterClose;
    }

    if let Some(bar) = layout.scrollbar
        && bar.track.contains(pos)
    {
        let track_h = usize::from(bar.track.height);
        let rel = usize::from(row.saturating_sub(bar.track.y));
        let ratio = if track_h <= 1 {
            0.0
        } else {
            (rel as f32 / (track_h - 1) as f32).clamp(0.0, 1.0)
        };
        return NoticeModalHit::ScrollbarTrack { ratio };
    }

    for item in &layout.items {
        if item.inline_open_rect.is_some_and(|rect| rect.contains(pos)) {
            return NoticeModalHit::InlineOpen(item.index);
        }
        if item
            .inline_dismiss_rect
            .is_some_and(|rect| rect.contains(pos))
        {
            return NoticeModalHit::InlineDismiss(item.index);
        }
        if item.visible_rect.is_some_and(|rect| rect.contains(pos)) {
            return NoticeModalHit::ItemRow(item.index);
        }
    }

    NoticeModalHit::InsideBlank
}

/// 渲染大尺寸居中 Notice 手风琴模态。
pub fn render_openclaw_notice(
    frame: &mut Frame<'_>,
    screen: Rect,
    notices: &[OpenClawNotice],
    dialog: &OpenClawNoticeDialog,
    now_ms: i64,
) {
    let Some(layout) = compute_notice_layout(screen, notices, dialog, now_ms) else {
        return;
    };

    widgets::modal::dim_background(frame, screen);
    widgets::clear::render_buffer(frame.buffer_mut(), layout.area);
    frame.render_widget(Block::bordered().border_style(style::accent()), layout.area);

    render_title(frame, layout.area, notices.len());

    if notices.is_empty() {
        render_empty_state(frame, layout.content_area);
    } else {
        for (item, notice) in layout.items.iter().zip(notices.iter()) {
            render_item(frame, &layout, item, notice, dialog, now_ms);
        }
        if let Some(bar) = layout.scrollbar {
            widgets::scrollbar::render(frame, &bar);
        }
    }

    render_footer(frame, &layout, notices.is_empty(), dialog.hovered_action);
}

/// 顶边框内首行粗体标题：`OpenClaw Notices (N)`，空列表为 `OpenClaw Notices`。
fn render_title(frame: &mut Frame<'_>, area: Rect, count: usize) {
    if area.height < 4 || area.width < 5 {
        return;
    }
    let title = if count == 0 {
        NOTICE_MODAL_TITLE.to_string()
    } else {
        format!("{NOTICE_MODAL_TITLE} ({count})")
    };
    let avail = usize::from(area.width.saturating_sub(4));
    let clipped = text::truncate_to_width(&title, avail);
    frame.render_widget(
        Paragraph::new(Span::styled(clipped, style::strong())),
        Rect::new(area.x + 2, area.y + 1, area.width.saturating_sub(4), 1),
    );
}

/// 空状态居中提示。
fn render_empty_state(frame: &mut Frame<'_>, content_area: Rect) {
    if content_area.width == 0 || content_area.height == 0 {
        return;
    }
    let clipped = text::truncate_to_width(NOTICE_MODAL_EMPTY, usize::from(content_area.width));
    let text_w = u16::try_from(clipped.width()).unwrap_or(0);
    let x = content_area
        .x
        .saturating_add(content_area.width.saturating_sub(text_w) / 2);
    let y = content_area
        .y
        .saturating_add(content_area.height.saturating_sub(1) / 2);
    frame.buffer_mut().set_stringn(
        x,
        y,
        &clipped,
        usize::from(content_area.width),
        style::muted(),
    );
}

/// 渲染单条通知（按选中状态渲染紧凑 2 行或手风琴展开块）。
fn render_item(
    frame: &mut Frame<'_>,
    layout: &NoticeModalLayout,
    item: &NoticeItemLayout,
    notice: &OpenClawNotice,
    dialog: &OpenClawNoticeDialog,
    now_ms: i64,
) {
    if item.visible_rect.is_none() {
        return;
    }
    let hovered = !item.expanded && dialog.hovered_row == Some(item.index);
    let header_bg = (item.expanded || hovered).then(style::overlay_selection);

    if let Some(header_rect) = item.header_rect {
        if let Some(bg) = header_bg {
            frame.buffer_mut().set_style(header_rect, bg);
        }
        render_header_row(
            frame,
            header_rect,
            item,
            notice,
            now_ms,
            header_bg,
            dialog.hovered_action,
        );
    }

    if !item.expanded {
        if let Some(y) = screen_y_for_line(layout, item.start_line + 1) {
            let row_rect = Rect::new(layout.content_area.x, y, layout.content_area.width, 1);
            if hovered {
                frame
                    .buffer_mut()
                    .set_style(row_rect, style::overlay_selection());
            }
            let preview = sanitize_single_line(&notice.body);
            let clipped =
                text::truncate_to_width(&preview, usize::from(row_rect.width).saturating_sub(4));
            let text_style = header_bg
                .map(|bg| bg.patch(style::muted()))
                .unwrap_or_else(style::muted);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("    ", text_style),
                    Span::styled(clipped, text_style),
                ])),
                row_rect,
            );
        }
        return;
    }

    // 选中展开正文（1..=10 行，保留显式换行并安全折行宽字符）。
    let body_x = layout.content_area.x.saturating_add(4);
    let body_w = layout.content_area.width.saturating_sub(4);
    if body_w > 0 {
        for (offset, line_text) in item.body_lines.iter().enumerate() {
            if let Some(y) = screen_y_for_line(layout, item.start_line + 1 + offset) {
                frame.render_widget(
                    Paragraph::new(Span::styled(line_text.as_str(), style::text())),
                    Rect::new(body_x, y, body_w, 1),
                );
            }
        }
    }

    // 元信息尾行：`    Host: <gateway_name> · Agent: <agent or default> · Target: open/new session`
    let meta_line = item.start_line + 1 + item.body_lines.len();
    if let Some(y) = screen_y_for_line(layout, meta_line) {
        let meta_rect = Rect::new(layout.content_area.x, y, layout.content_area.width, 1);
        let host = sanitize_single_line(gateway_label(notice));
        let agent = notice
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        let target = if notice.has_target_session {
            "open session"
        } else {
            "new session"
        };
        let meta = format!("    Host: {host} · Agent: {agent} · Target: {target}");
        let clipped = text::truncate_to_width(&meta, usize::from(meta_rect.width));
        frame.render_widget(
            Paragraph::new(Span::styled(clipped, style::muted())),
            meta_rect,
        );
    }
}

/// 渲染通知第 1 行：`❯ /  <glyph> [<gateway_name>] <title>  <relative_time>  [ Open ] [ × ]`。
fn render_header_row(
    frame: &mut Frame<'_>,
    header_rect: Rect,
    item: &NoticeItemLayout,
    notice: &OpenClawNotice,
    now_ms: i64,
    bg_override: Option<Style>,
    hovered_action: Option<OpenClawNoticeHit>,
) {
    let base = bg_override.unwrap_or_default();
    let patch_fg = |fg_style: Style| -> Style {
        if let Some(bg) = bg_override {
            bg.patch(fg_style)
        } else {
            fg_style
        }
    };

    let prefix_str = if item.expanded {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let glyph_str = notice.kind.glyph();
    let glyph_style = patch_fg(notice_kind_style(notice.kind));
    let prefix_style = if item.expanded {
        patch_fg(style::strong())
    } else {
        base
    };

    // 右侧动作按钮占用区域（仅选中展开条目存在）。
    let buttons_left_x = item
        .inline_open_rect
        .map(|r| r.x)
        .unwrap_or(header_rect.right());
    let has_buttons = item.inline_open_rect.is_some() && item.inline_dismiss_rect.is_some();

    let rel_time = format_relative_time_ms(notice.created_at_ms, now_ms);
    let time_w = rel_time.width();
    let prefix_w = prefix_str.width() + glyph_str.width() + 1;
    let right_margin_before_buttons = if has_buttons { 2usize } else { 0 };
    let text_limit_x = buttons_left_x.saturating_sub(right_margin_before_buttons as u16);
    let mid_total_w = usize::from(text_limit_x.saturating_sub(header_rect.x));

    let show_time = mid_total_w >= prefix_w + 10 + 2 + time_w;
    let left_limit_w = if show_time {
        mid_total_w.saturating_sub(time_w + 2)
    } else {
        mid_total_w
    };

    let host_raw = sanitize_single_line(gateway_label(notice));
    let title_raw = sanitize_single_line(&notice.title);
    let host_avail = left_limit_w.saturating_sub(prefix_w);
    let host_budget = if host_avail > 16 {
        (host_avail / 2).max(12)
    } else {
        host_avail
    };
    let host_clipped = if host_budget >= 3 {
        let inner_host = text::truncate_to_width(&host_raw, host_budget.saturating_sub(2));
        format!("[{inner_host}]")
    } else {
        String::new()
    };

    let used_before_title = prefix_w + host_clipped.width() + usize::from(!host_clipped.is_empty());
    let title_budget = left_limit_w.saturating_sub(used_before_title);
    let title_clipped = text::truncate_to_width(&title_raw, title_budget);

    let mut spans = vec![
        Span::styled(prefix_str, prefix_style),
        Span::styled(glyph_str, glyph_style),
        Span::styled(" ", base),
    ];
    let mut drawn_w = prefix_w;
    if !host_clipped.is_empty() {
        drawn_w += host_clipped.width();
        spans.push(Span::styled(
            host_clipped,
            patch_fg(style::openclaw_host_badge()),
        ));
        if drawn_w < left_limit_w {
            spans.push(Span::styled(" ", base));
            drawn_w += 1;
        }
    }
    if !title_clipped.is_empty() {
        drawn_w += title_clipped.width();
        let title_style = if item.expanded {
            patch_fg(style::strong())
        } else {
            patch_fg(style::text())
        };
        spans.push(Span::styled(title_clipped, title_style));
    }

    if show_time {
        let pad = mid_total_w.saturating_sub(drawn_w + time_w);
        if pad > 0 {
            spans.push(Span::styled(" ".repeat(pad), base));
            drawn_w += pad;
        }
        spans.push(Span::styled(rel_time, patch_fg(style::muted())));
        drawn_w += time_w;
    }

    let full_text_w = usize::from(header_rect.width);
    let remaining_bg = full_text_w.saturating_sub(drawn_w);
    if remaining_bg > 0 && bg_override.is_some() {
        spans.push(Span::styled(" ".repeat(remaining_bg), base));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), header_rect);

    if let Some(open_rect) = item.inline_open_rect {
        let open_hovered = hovered_action == Some(OpenClawNoticeHit::InlineOpen(item.index));
        let open_style = if open_hovered {
            style::button_primary().add_modifier(Modifier::UNDERLINED)
        } else {
            style::button_primary()
        };
        frame.render_widget(
            Paragraph::new(Span::styled(INLINE_OPEN_LABEL, open_style)),
            open_rect,
        );
    }
    if let Some(dismiss_rect) = item.inline_dismiss_rect {
        let dismiss_hovered = hovered_action == Some(OpenClawNoticeHit::InlineDismiss(item.index));
        let dismiss_style = if dismiss_hovered {
            style::button_danger()
        } else {
            style::button_secondary()
        };
        frame.render_widget(
            Paragraph::new(Span::styled(INLINE_DISMISS_LABEL, dismiss_style)),
            dismiss_rect,
        );
    }
}

/// 渲染底栏实心胶囊按钮（左：` ↵ open ` / ` d dismiss ` / ` c clear all `，右：` esc close `）。
fn render_footer(
    frame: &mut Frame<'_>,
    layout: &NoticeModalLayout,
    empty: bool,
    hovered: Option<OpenClawNoticeHit>,
) {
    if layout.inner.height < 2 {
        return;
    }
    let mut paint = |rect: Rect, label: &str, hit: OpenClawNoticeHit, base: Style, hover: Style| {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let s = if empty && hit != OpenClawNoticeHit::FooterClose {
            style::muted()
        } else if hovered == Some(hit) {
            hover
        } else {
            base
        };
        let clipped = text::truncate_to_width(label, usize::from(rect.width));
        frame.render_widget(Paragraph::new(Span::styled(clipped, s)), rect);
    };
    let hover_primary = style::button_primary().add_modifier(Modifier::UNDERLINED);
    let hover_secondary = style::overlay_selection().add_modifier(Modifier::BOLD);
    let hover_danger = style::button_danger().add_modifier(Modifier::UNDERLINED);
    paint(
        layout.footer_open,
        FOOTER_OPEN_LABEL,
        OpenClawNoticeHit::FooterOpen,
        style::button_primary(),
        hover_primary,
    );
    paint(
        layout.footer_dismiss,
        FOOTER_DISMISS_LABEL,
        OpenClawNoticeHit::FooterDismiss,
        style::button_secondary(),
        hover_secondary,
    );
    paint(
        layout.footer_clear_all,
        FOOTER_CLEAR_ALL_LABEL,
        OpenClawNoticeHit::FooterClearAll,
        style::button_danger(),
        hover_danger,
    );
    paint(
        layout.footer_close,
        FOOTER_CLOSE_LABEL,
        OpenClawNoticeHit::FooterClose,
        style::button_secondary(),
        hover_secondary,
    );
}

/// 计算选中条目的行内 `[ Open ]` 与 `[ × ]` 按钮矩形（右对齐在头部行尾）。
fn inline_action_rects(header_rect: Rect) -> (Option<Rect>, Option<Rect>) {
    let open_w = u16::try_from(INLINE_OPEN_LABEL.width()).unwrap_or(8);
    let dismiss_w = u16::try_from(INLINE_DISMISS_LABEL.width()).unwrap_or(5);
    let needed = open_w
        .saturating_add(1)
        .saturating_add(dismiss_w)
        .saturating_add(4);
    if header_rect.width < needed {
        return (None, None);
    }
    let dismiss_x = header_rect.right().saturating_sub(dismiss_w);
    let open_x = dismiss_x.saturating_sub(1).saturating_sub(open_w);
    (
        Some(Rect::new(open_x, header_rect.y, open_w, 1)),
        Some(Rect::new(dismiss_x, header_rect.y, dismiss_w, 1)),
    )
}

/// 计算底栏四个实心胶囊按钮矩形：左侧主操作，右侧 ` esc close `。
fn compute_footer_rects(inner: Rect) -> (Rect, Rect, Rect, Rect) {
    if inner.height < 2 || inner.width == 0 {
        return (
            Rect::default(),
            Rect::default(),
            Rect::default(),
            Rect::default(),
        );
    }
    let y = inner.bottom().saturating_sub(1);
    let pad = u16::from(inner.width >= 4);
    let left_edge = inner.x.saturating_add(pad);
    let right_edge = inner.right().saturating_sub(pad);

    let close_w = u16::try_from(FOOTER_CLOSE_LABEL.width())
        .unwrap_or(11)
        .min(right_edge.saturating_sub(left_edge));
    let close_x = right_edge.saturating_sub(close_w);
    let close_rect = if close_w > 0 {
        Rect::new(close_x, y, close_w, 1)
    } else {
        Rect::default()
    };

    let avail_left = close_x.saturating_sub(1).saturating_sub(left_edge);
    let open_w = u16::try_from(FOOTER_OPEN_LABEL.width()).unwrap_or(8);
    let dismiss_w = u16::try_from(FOOTER_DISMISS_LABEL.width()).unwrap_or(11);
    let clear_w = u16::try_from(FOOTER_CLEAR_ALL_LABEL.width()).unwrap_or(13);

    let wide_total = open_w + FOOTER_BUTTON_GAP + dismiss_w + FOOTER_BUTTON_GAP + clear_w;
    let gap = if wide_total <= avail_left {
        FOOTER_BUTTON_GAP
    } else {
        1
    };

    let limit_x = close_x.saturating_sub(1);
    let mut cursor_x = left_edge;
    let mut place = |w: u16| -> Rect {
        if cursor_x >= limit_x {
            return Rect::default();
        }
        let clipped_w = w.min(limit_x.saturating_sub(cursor_x));
        if clipped_w == 0 {
            return Rect::default();
        }
        let rect = Rect::new(cursor_x, y, clipped_w, 1);
        cursor_x = cursor_x.saturating_add(clipped_w).saturating_add(gap);
        rect
    };

    let open_rect = place(open_w);
    let dismiss_rect = place(dismiss_w);
    let clear_rect = place(clear_w);

    (open_rect, dismiss_rect, clear_rect, close_rect)
}

/// 将逻辑列表行号映射为屏幕 Y 坐标（若滚出视口则返回 `None`）。
fn screen_y_for_line(layout: &NoticeModalLayout, logical_line: usize) -> Option<u16> {
    if logical_line < layout.scroll {
        return None;
    }
    let rel = logical_line - layout.scroll;
    if rel >= layout.visible_lines {
        return None;
    }
    Some(
        layout
            .list_area
            .y
            .saturating_add(u16::try_from(rel).unwrap_or(u16::MAX)),
    )
}

/// 返回可读主机名称（缺省回退 `gateway_id` 或 `"local"`）。
fn gateway_label(notice: &OpenClawNotice) -> &str {
    let name = notice.gateway_name.trim();
    if !name.is_empty() {
        return name;
    }
    let id = notice.gateway_id.trim();
    if !id.is_empty() {
        return id;
    }
    "local"
}

/// 按通知类型映射状态图标样式（失败红，完成绿）。
fn notice_kind_style(kind: OpenClawNoticeKind) -> Style {
    if kind.is_failure() {
        style::openclaw_dot_offline()
    } else {
        style::openclaw_dot_connected()
    }
}

/// 将单行文本中的换行符与控制字符折叠为空格。
fn sanitize_single_line(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 保留显式换行并对宽字符/CJK 与英文单词按显示宽度安全折行，超出 `max_lines` 时末行尾追加 `…`。
fn wrap_notice_body(body: &str, width: usize, max_lines: usize) -> Vec<String> {
    if body.trim().is_empty() {
        return Vec::new();
    }
    let width = width.max(1);
    let max_lines = max_lines.max(1);
    let normalized = normalize_body_text(body);
    let mut lines = Vec::new();

    for raw_line in normalized.split('\n') {
        if raw_line.is_empty() {
            lines.push(String::new());
        } else {
            wrap_paragraph(raw_line, width, &mut lines);
        }
    }

    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            if last.width() < width {
                last.push('…');
            } else {
                *last = text::ellipsize_width(last, width);
            }
        }
    }
    lines
}

fn normalize_body_text(body: &str) -> String {
    let trimmed = body.trim_end_matches(['\r', '\n']);
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '\r' => {}
            '\t' => out.push_str("  "),
            '\n' => out.push('\n'),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn wrap_paragraph(raw_line: &str, width: usize, lines: &mut Vec<String>) {
    let mut current = String::new();
    let mut col = 0usize;
    let mut seen_non_space = false;
    let mut iter = raw_line.char_indices().peekable();

    let flush = |cur: &mut String, col_ref: &mut usize, out: &mut Vec<String>| {
        out.push(cur.trim_end_matches(' ').to_string());
        cur.clear();
        *col_ref = 0;
    };

    while let Some(&(start, ch)) = iter.peek() {
        if ch == ' ' {
            iter.next();
            if !seen_non_space && col + 1 < width {
                current.push(' ');
                col += 1;
            } else if seen_non_space && col > 0 {
                if col < width {
                    current.push(' ');
                    col += 1;
                } else {
                    flush(&mut current, &mut col, lines);
                }
            }
            continue;
        }

        seen_non_space = true;
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        let mut end = start + ch.len_utf8();
        iter.next();
        if cw < 2 {
            // 收集连续窄字符，保持英文单词不断裂；宽字符与空格处允许断行。
            while let Some(&(idx, next_ch)) = iter.peek() {
                if next_ch == ' ' || UnicodeWidthChar::width(next_ch).unwrap_or(0) >= 2 {
                    break;
                }
                end = idx + next_ch.len_utf8();
                iter.next();
            }
        }

        let token = &raw_line[start..end];
        let tw = token.width();
        if col + tw <= width {
            current.push_str(token);
            col += tw;
        } else if tw <= width {
            if col > 0 {
                flush(&mut current, &mut col, lines);
            }
            current.push_str(token);
            col = tw;
        } else {
            // 超宽无空白片段或 width==1 的宽字符：按字符显示宽度硬断。
            if col > 0 {
                flush(&mut current, &mut col, lines);
            }
            for wch in token.chars() {
                let w_cw = UnicodeWidthChar::width(wch).unwrap_or(0);
                if col > 0 && col + w_cw > width {
                    flush(&mut current, &mut col, lines);
                }
                current.push(wch);
                col += w_cw;
            }
        }
        if col >= width && cw >= 2 {
            flush(&mut current, &mut col, lines);
        }
    }

    if !current.is_empty() || !seen_non_space {
        lines.push(current.trim_end_matches(' ').to_string());
    }
}

#[cfg(test)]
mod tests;

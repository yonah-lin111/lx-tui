//! `Files` 面板几何布局与鼠标命中（渲染与鼠标事件严格共享同一套几何计算）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::files::{FilesPath, FilesViewMode};
use crate::app::state::AppState;
use crate::tiling;
use crate::ui::text::files as ft;
use crate::ui::widgets::scrollbar;

/// 列表视图几何分区。
#[derive(Debug, Clone, Copy)]
pub struct FilesListLayout {
    pub breadcrumb_row: Rect,
    pub hidden_btn: Rect,
    pub refresh_btn: Rect,
    pub divider1_y: Option<u16>,
    pub search_row: Option<Rect>,
    pub divider2_y: Option<u16>,
    pub list_area: Rect,
    pub status_row: Option<Rect>,
}

/// 预览视图几何分区。
#[derive(Debug, Clone, Copy)]
pub struct FilesPreviewLayout {
    pub header_row: Rect,
    pub back_btn: Rect,
    pub copy_btn: Rect,
    pub divider_y: Option<u16>,
    pub body_area: Rect,
    pub status_row: Option<Rect>,
}

/// 鼠标在 `Files` 面板内的命中目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesHit {
    Breadcrumb(FilesPath),
    ToggleHidden,
    Refresh,
    SearchInput { col_offset: u16 },
    ListRow(usize),
    Scrollbar { track_row: u16 },
    PreviewBack,
    PreviewCopy,
    PreviewBody,
}

/// 计算列表模式布局（给定 `panel` 含边框外框矩形）。
pub fn compute_list_layout(panel: Rect, show_hidden: bool) -> Option<FilesListLayout> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let hidden_label = if show_hidden {
        ft::FILES_BTN_HIDDEN_ON
    } else {
        ft::FILES_BTN_HIDDEN_OFF
    };
    let refresh_w = u16::try_from(UnicodeWidthStr::width(ft::FILES_BTN_REFRESH)).unwrap_or(3);
    let hidden_w = u16::try_from(UnicodeWidthStr::width(hidden_label)).unwrap_or(3);

    let refresh_x = inner.right().saturating_sub(refresh_w);
    let hidden_x = refresh_x.saturating_sub(hidden_w + 1);
    let refresh_btn = Rect::new(refresh_x, inner.y, refresh_w.min(inner.width), 1);
    let hidden_btn = if hidden_x > inner.x {
        Rect::new(hidden_x, inner.y, hidden_w, 1)
    } else {
        Rect::ZERO
    };
    let crumb_w = if hidden_btn.width > 0 {
        hidden_btn.x.saturating_sub(inner.x).saturating_sub(1)
    } else {
        refresh_btn.x.saturating_sub(inner.x).saturating_sub(1)
    };
    let breadcrumb_row = Rect::new(inner.x, inner.y, crumb_w, 1);

    let divider1_y = (inner.height > 1).then_some(inner.y + 1);
    let search_row = (inner.height > 2).then_some(Rect::new(inner.x, inner.y + 2, inner.width, 1));
    let divider2_y = (inner.height > 3).then_some(inner.y + 3);

    let (list_area, status_row) = if inner.height <= 4 {
        (Rect::ZERO, None)
    } else if inner.height == 5 {
        (Rect::new(inner.x, inner.y + 4, inner.width, 1), None)
    } else {
        let list_h = inner.height - 5;
        (
            Rect::new(inner.x, inner.y + 4, inner.width, list_h),
            Some(Rect::new(inner.x, inner.bottom() - 1, inner.width, 1)),
        )
    };

    Some(FilesListLayout {
        breadcrumb_row,
        hidden_btn,
        refresh_btn,
        divider1_y,
        search_row,
        divider2_y,
        list_area,
        status_row,
    })
}

/// 计算预览模式布局。
pub fn compute_preview_layout(panel: Rect) -> Option<FilesPreviewLayout> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let back_w = u16::try_from(UnicodeWidthStr::width(ft::FILES_BTN_BACK)).unwrap_or(1) + 2;
    let copy_w = u16::try_from(UnicodeWidthStr::width(ft::FILES_BTN_COPY)).unwrap_or(6);
    let back_btn = Rect::new(inner.x, inner.y, back_w.min(inner.width), 1);
    let copy_x = inner.right().saturating_sub(copy_w);
    let copy_btn = if copy_x > back_btn.right() {
        Rect::new(copy_x, inner.y, copy_w, 1)
    } else {
        Rect::ZERO
    };
    let header_row = Rect::new(inner.x, inner.y, inner.width, 1);
    let divider_y = (inner.height > 1).then_some(inner.y + 1);
    let (body_area, status_row) = if inner.height <= 2 {
        (Rect::ZERO, None)
    } else if inner.height == 3 {
        (Rect::new(inner.x, inner.y + 2, inner.width, 1), None)
    } else {
        let body_h = inner.height - 3;
        (
            Rect::new(inner.x, inner.y + 2, inner.width, body_h),
            Some(Rect::new(inner.x, inner.bottom() - 1, inner.width, 1)),
        )
    };
    Some(FilesPreviewLayout {
        header_row,
        back_btn,
        copy_btn,
        divider_y,
        body_area,
        status_row,
    })
}

/// 计算面包屑可见段及其屏幕矩形（窄宽时从左侧省略，保留末段可点）。
pub fn visible_breadcrumb_rects(area: Rect, dir: &FilesPath) -> Vec<(String, FilesPath, Rect)> {
    if area.width == 0 || area.height == 0 {
        return Vec::new();
    }
    let crumbs = dir.breadcrumbs();
    let max_w = usize::from(area.width);
    // 从右侧向左侧贪心保留完整段。
    let mut kept: Vec<(String, FilesPath, usize)> = Vec::new();
    let mut used = 0usize;
    for (idx, (label, path)) in crumbs.iter().enumerate().rev() {
        let sep_w = if kept.is_empty() { 0 } else { 1 };
        let w = UnicodeWidthStr::width(label.as_str()).max(1);
        let ellipsis_reserve = if idx > 0 { 2 } else { 0 };
        if !kept.is_empty() && used + sep_w + w + ellipsis_reserve > max_w {
            break;
        }
        used += sep_w + w;
        kept.push((label.clone(), path.clone(), w));
    }
    kept.reverse();

    let truncated_left = kept.len() < crumbs.len();
    let mut x = area.x;
    if truncated_left {
        x = x.saturating_add(2); // 预留 "…/"
    }
    let mut out = Vec::with_capacity(kept.len());
    for (i, (label, path, w)) in kept.into_iter().enumerate() {
        if i > 0 {
            x = x.saturating_add(1); // 分隔符 `/` 或 `\`
        }
        let avail = usize::from(area.right().saturating_sub(x));
        if avail == 0 {
            break;
        }
        let draw_w = w.min(avail) as u16;
        out.push((label, path, Rect::new(x, area.y, draw_w, 1)));
        x = x.saturating_add(draw_w);
    }
    out
}

/// 当前列表可见区行数。
pub fn list_visible_rows(panel: Rect, show_hidden: bool) -> usize {
    compute_list_layout(panel, show_hidden)
        .map(|l| usize::from(l.list_area.height))
        .unwrap_or(1)
        .max(1)
}

/// 当前预览可见区行数。
pub fn preview_visible_rows(panel: Rect) -> usize {
    compute_preview_layout(panel)
        .map(|l| usize::from(l.body_area.height))
        .unwrap_or(1)
        .max(1)
}

/// 命中测试：返回屏幕坐标 `(column, row)` 在 `Files` 面板内的目标。
pub fn hit_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<FilesHit> {
    let pos = (column, row).into();
    match state.files_panel.view_mode {
        FilesViewMode::List => {
            let layout = compute_list_layout(panel, state.files_panel.show_hidden)?;
            if layout.refresh_btn.contains(pos) {
                return Some(FilesHit::Refresh);
            }
            if layout.hidden_btn.contains(pos) {
                return Some(FilesHit::ToggleHidden);
            }
            if layout.breadcrumb_row.contains(pos)
                && let Some(dir) = state.files_panel.current_dir.as_ref()
            {
                for (_, target, rect) in visible_breadcrumb_rects(layout.breadcrumb_row, dir) {
                    if rect.contains(pos) {
                        return Some(FilesHit::Breadcrumb(target));
                    }
                }
            }
            if let Some(search) = layout.search_row
                && search.contains(pos)
            {
                // 左侧保留 2 列前缀 `> `
                let col_offset = column.saturating_sub(search.x.saturating_add(2));
                return Some(FilesHit::SearchInput { col_offset });
            }
            if layout.list_area.contains(pos) {
                let total = state.files_panel.visible_row_count();
                let visible = usize::from(layout.list_area.height);
                if let Some(sb) =
                    scrollbar::layout(layout.list_area, total, visible, state.files_panel.scroll)
                    && column == sb.track.x
                {
                    return Some(FilesHit::Scrollbar { track_row: row });
                }
                let rel = usize::from(row.saturating_sub(layout.list_area.y));
                let idx = state.files_panel.scroll.saturating_add(rel);
                if idx < total {
                    return Some(FilesHit::ListRow(idx));
                }
            }
            None
        }
        FilesViewMode::Preview => {
            let layout = compute_preview_layout(panel)?;
            if layout.back_btn.contains(pos) {
                return Some(FilesHit::PreviewBack);
            }
            if layout.copy_btn.contains(pos) {
                return Some(FilesHit::PreviewCopy);
            }
            if layout.body_area.contains(pos) {
                return Some(FilesHit::PreviewBody);
            }
            None
        }
    }
}

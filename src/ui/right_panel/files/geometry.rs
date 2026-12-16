//! `Files` 面板几何布局与鼠标命中（渲染与鼠标事件严格共享同一套几何计算）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::files::{FilesPath, FilesViewMode};
use crate::app::state::AppState;
use crate::tiling;
use crate::ui::text::files as ft;
use crate::ui::widgets::scrollbar;

/// 底部收藏抽屉最大内容行数（不含分割线行）。
const FAVORITES_MAX_ROWS: u16 = 6;
/// 收藏抽屉展开时，为上方文件列表保留的最小可见行数。
const MIN_LIST_ROWS_WITH_FAV: u16 = 3;

/// 列表视图几何分区（含可选底部收藏抽屉）。
#[derive(Debug, Clone, Copy)]
pub struct FilesListLayout {
    pub breadcrumb_row: Rect,
    pub fav_btn: Rect,
    pub hidden_btn: Rect,
    pub refresh_btn: Rect,
    pub divider1_y: Option<u16>,
    pub search_row: Option<Rect>,
    pub divider2_y: Option<u16>,
    pub list_area: Rect,
    pub favorites_divider: Option<Rect>,
    pub favorites_close_btn: Option<Rect>,
    pub favorites_area: Option<Rect>,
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
    ToggleFavorites,
    ToggleHidden,
    Refresh,
    SearchInput { col_offset: u16 },
    ListRow(usize),
    Scrollbar { track_row: u16 },
    FavoritesClose,
    FavoritesRow(usize),
    FavoritesBlank,
    PreviewBack,
    PreviewCopy,
    PreviewBody,
}

/// 计算列表模式布局（给定 `panel` 含边框外框矩形）。
pub fn compute_list_layout(
    panel: Rect,
    show_hidden: bool,
    favorites_open: bool,
    favorites_count: usize,
) -> Option<FilesListLayout> {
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
    let fav_w = u16::try_from(UnicodeWidthStr::width(ft::FILES_BTN_FAVORITES)).unwrap_or(5);

    // 顶栏左右统一 1 列对称内边距
    let right_edge = inner.right().saturating_sub(1);
    let left_edge = inner.x.saturating_add(1).min(right_edge);

    let refresh_x = right_edge.saturating_sub(refresh_w);
    let hidden_x = refresh_x.saturating_sub(hidden_w + 1);
    let fav_x = hidden_x.saturating_sub(fav_w + 1);

    let refresh_btn = if right_edge > inner.x && refresh_x >= left_edge {
        Rect::new(refresh_x, inner.y, refresh_w, 1)
    } else {
        Rect::ZERO
    };
    let hidden_btn = if refresh_btn.width > 0 && hidden_x >= left_edge {
        Rect::new(hidden_x, inner.y, hidden_w, 1)
    } else {
        Rect::ZERO
    };
    let fav_btn = if hidden_btn.width > 0 && fav_x >= left_edge {
        Rect::new(fav_x, inner.y, fav_w, 1)
    } else {
        Rect::ZERO
    };

    let right_limit = if fav_btn.width > 0 {
        fav_btn.x
    } else if hidden_btn.width > 0 {
        hidden_btn.x
    } else if refresh_btn.width > 0 {
        refresh_btn.x
    } else {
        right_edge
    };
    let crumb_w = right_limit.saturating_sub(left_edge).saturating_sub(1);
    let breadcrumb_row = Rect::new(left_edge, inner.y, crumb_w, 1);

    let divider1_y = (inner.height > 1).then_some(inner.y + 1);
    let search_row = (inner.height > 2).then_some(Rect::new(inner.x, inner.y + 2, inner.width, 1));
    let divider2_y = (inner.height > 3).then_some(inner.y + 3);

    // 底部区域切分：状态行（`N items`）始终紧贴文件列表下方；收藏抽屉展开时位于状态行之下。
    let body_top = inner.y.saturating_add(4);
    let body_h = inner.height.saturating_sub(4);

    let (list_area, status_row, favorites_divider, favorites_close_btn, favorites_area) =
        if body_h == 0 {
            (Rect::ZERO, None, None, None, None)
        } else if favorites_open && body_h >= MIN_LIST_ROWS_WITH_FAV + 3 {
            let max_fav_body = body_h
                .saturating_sub(MIN_LIST_ROWS_WITH_FAV + 2)
                .min(FAVORITES_MAX_ROWS);
            let desired_body = u16::try_from(favorites_count.max(1))
                .unwrap_or(FAVORITES_MAX_ROWS)
                .clamp(2, max_fav_body.max(1));
            let fav_body_h = desired_body.min(max_fav_body);
            let list_h = body_h.saturating_sub(fav_body_h + 2);
            let upper = Rect::new(inner.x, body_top, inner.width, list_h);
            let status_y = upper.bottom();
            let status = Rect::new(inner.x, status_y, inner.width, 1);
            let div_y = status_y + 1;
            let divider = Rect::new(inner.x, div_y, inner.width, 1);
            let close_w =
                u16::try_from(UnicodeWidthStr::width(ft::FILES_FAVORITES_CLOSE)).unwrap_or(3);
            // `[x]` 右侧保留 1 列 `─`，与左侧 `─ favorites` 对称
            let close_btn = (divider.width > close_w + 5).then_some(Rect::new(
                divider.right().saturating_sub(close_w + 1),
                div_y,
                close_w,
                1,
            ));
            let fav_area = Rect::new(inner.x, div_y + 1, inner.width, fav_body_h);
            (upper, Some(status), Some(divider), close_btn, Some(fav_area))
        } else if body_h == 1 {
            (
                Rect::new(inner.x, body_top, inner.width, 1),
                None,
                None,
                None,
                None,
            )
        } else {
            let list_h = body_h - 1;
            (
                Rect::new(inner.x, body_top, inner.width, list_h),
                Some(Rect::new(inner.x, inner.bottom() - 1, inner.width, 1)),
                None,
                None,
                None,
            )
        };

    Some(FilesListLayout {
        breadcrumb_row,
        fav_btn,
        hidden_btn,
        refresh_btn,
        divider1_y,
        search_row,
        divider2_y,
        list_area,
        favorites_divider,
        favorites_close_btn,
        favorites_area,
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
    let left_edge = inner.x.saturating_add(1).min(inner.right());
    let right_edge = inner.right().saturating_sub(1);
    let back_btn = Rect::new(left_edge, inner.y, back_w.min(right_edge.saturating_sub(left_edge)), 1);
    let copy_x = right_edge.saturating_sub(copy_w);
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
        x = x.saturating_add(2);
    }
    let mut out: Vec<(String, FilesPath, Rect)> = Vec::with_capacity(kept.len());
    for (label, path, w) in kept.into_iter() {
        if let Some((prev_label, _, _)) = out.last()
            && !prev_label.ends_with('/')
            && !prev_label.ends_with('\\')
        {
            x = x.saturating_add(1);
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
pub fn list_visible_rows(panel: Rect, state: &AppState) -> usize {
    let fav_count = state.files_panel.scoped_favorites().len();
    compute_list_layout(
        panel,
        state.files_panel.show_hidden,
        state.files_panel.favorites_open,
        fav_count,
    )
    .map(|l| usize::from(l.list_area.height))
    .unwrap_or(1)
    .max(1)
}

/// 底部收藏栏可见行数。
pub fn favorites_visible_rows(panel: Rect, state: &AppState) -> usize {
    let fav_count = state.files_panel.scoped_favorites().len();
    compute_list_layout(
        panel,
        state.files_panel.show_hidden,
        state.files_panel.favorites_open,
        fav_count,
    )
    .and_then(|l| l.favorites_area.map(|a| usize::from(a.height)))
    .unwrap_or(1)
    .max(1)
}

/// 坐标是否落在底部收藏抽屉区域（含分割线与空态）。
pub fn favorites_contains(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    if !state.files_panel.favorites_open || state.files_panel.view_mode != FilesViewMode::List {
        return false;
    }
    let fav_count = state.files_panel.scoped_favorites().len();
    let Some(layout) = compute_list_layout(
        panel,
        state.files_panel.show_hidden,
        state.files_panel.favorites_open,
        fav_count,
    ) else {
        return false;
    };
    let pos = (column, row).into();
    layout.favorites_divider.is_some_and(|r| r.contains(pos))
        || layout.favorites_area.is_some_and(|r| r.contains(pos))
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
            let fav_items = state.files_panel.scoped_favorites();
            let layout = compute_list_layout(
                panel,
                state.files_panel.show_hidden,
                state.files_panel.favorites_open,
                fav_items.len(),
            )?;
            if layout.refresh_btn.contains(pos) {
                return Some(FilesHit::Refresh);
            }
            if layout.hidden_btn.contains(pos) {
                return Some(FilesHit::ToggleHidden);
            }
            if layout.fav_btn.contains(pos) {
                return Some(FilesHit::ToggleFavorites);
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
                // 左侧保留 1 列内边距 + `> `（共 3 列）
                let col_offset = column.saturating_sub(search.x.saturating_add(3));
                return Some(FilesHit::SearchInput { col_offset });
            }
            if let Some(close) = layout.favorites_close_btn
                && close.contains(pos)
            {
                return Some(FilesHit::FavoritesClose);
            }
            if let Some(fav_area) = layout.favorites_area
                && fav_area.contains(pos)
            {
                let rel = usize::from(row.saturating_sub(fav_area.y));
                let idx = state.files_panel.favorites_scroll.saturating_add(rel);
                if idx < fav_items.len() {
                    return Some(FilesHit::FavoritesRow(idx));
                }
                return Some(FilesHit::FavoritesBlank);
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

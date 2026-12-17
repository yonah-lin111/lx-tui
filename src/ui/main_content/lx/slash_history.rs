//! `/resume` 历史会话分组与固定列适配器：
//! - 空过滤且存在收藏时按 `Favorites` / `Recent` 分组展示（复用 `/model` 分组头样式）；
//! - 实时展示运行中 Braille 动画、`!` 待审批、`?` 待提问、`●` 当前绑定、`★` 收藏星标；
//! - 负责星标列（2 格宽）与行主体点击命中区分，实现点击 `★` 原地切换收藏不关面板。

use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::state::{HistoryPanel, Lx, SlashPanel};
use crate::daemon::SessionRunStatus;
use crate::ui::widgets::command_panel::{
    CommandItem, CommandPanelView, PanelLayout, PanelPlacement,
};
use crate::ui::{style, text};

/// `/resume` 列表点击命中结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryHit {
    /// 点击落在本地会话的星标列（`[content.x + 4, content.x + 6)`）：原地切换收藏，不关面板。
    ToggleFavorite(usize),
    /// 点击落在会话行其余区域：恢复选中会话。
    SelectSession(usize),
}

enum OwnedHistoryRow {
    Header(String),
    Session {
        status_glyph: &'static str,
        status_style: Style,
        show_favorite_slot: bool,
        is_favorite: bool,
        label: String,
        time: String,
    },
}

/// `/resume` 可见行模型（含分组头与 `filtered` 双向索引映射）。
pub(super) struct HistoryPanelModel {
    rows: Vec<OwnedHistoryRow>,
    pub disabled: Vec<bool>,
    /// 可见行下标 -> `filtered` 下标（分组头为 `None`）。
    pub vis_to_filtered: Vec<Option<usize>>,
    /// `filtered` 下标 -> 可见行下标。
    pub filtered_to_vis: Vec<usize>,
    pub pin_first_header: bool,
    pub show_favorite_slot: bool,
}

impl HistoryPanelModel {
    pub(super) fn items(&self) -> Vec<CommandItem<'_>> {
        self.rows
            .iter()
            .map(|row| match row {
                OwnedHistoryRow::Header(title) => CommandItem::Inline {
                    label: title.as_str(),
                    preview: "",
                    tag: "",
                },
                OwnedHistoryRow::Session {
                    status_glyph,
                    status_style,
                    show_favorite_slot,
                    is_favorite,
                    label,
                    time,
                } => CommandItem::SessionRow {
                    status_glyph,
                    status_style: *status_style,
                    show_favorite_slot: *show_favorite_slot,
                    is_favorite: *is_favorite,
                    label: label.as_str(),
                    time: time.as_str(),
                },
            })
            .collect()
    }

    pub(super) fn window_anchor(&self, window: crate::app::state::PanelWindow) -> Option<usize> {
        if self.pin_first_header && window.viewport.is_none() && window.active == 0 {
            return Some(0);
        }
        Some(
            self.filtered_to_vis
                .get(window.anchor)
                .copied()
                .unwrap_or(window.anchor),
        )
    }

    pub(super) fn viewport_to_vis(&self, vp: usize) -> usize {
        let vis = self.filtered_to_vis.get(vp).copied().unwrap_or(0);
        if vis > 0 && self.vis_to_filtered.get(vis - 1) == Some(&None) {
            vis - 1
        } else {
            vis
        }
    }

    pub(super) fn first_filtered_from(&self, vis_start: usize) -> usize {
        self.vis_to_filtered
            .get(vis_start..)
            .and_then(|slice| slice.iter().flatten().copied().next())
            .unwrap_or(0)
    }
}

/// 根据状态优先级推导 `/resume` 左侧状态槽字形与样式：
/// `!`（待审批）> `?`（待提问）> Braille 旋转帧（运行中）> `●`（当前窗格已绑定）> 空白。
pub(super) fn resolve_status_slot(
    live_status: Option<SessionRunStatus>,
    is_current: bool,
    loading_frame: usize,
) -> (&'static str, Style) {
    match live_status {
        Some(SessionRunStatus::NeedsApproval) => (
            text::chat::SESSION_ATTENTION_APPROVAL,
            style::session_attention(),
        ),
        Some(SessionRunStatus::NeedsInput) => (
            text::chat::SESSION_ATTENTION_INPUT,
            style::session_attention(),
        ),
        Some(SessionRunStatus::Running) => {
            let frames = text::chat::SESSION_RUNNING_FRAMES;
            let glyph = frames[loading_frame % frames.len()];
            (glyph, style::session_running_spinner())
        }
        None if is_current => (text::AGENT_STATUS_DOT, style::accent()),
        None => (" ", style::text()),
    }
}

/// 为非空态的 `/resume` 历史面板构建固定列渲染模型（带 `Favorites` / `Recent` 分组）。
pub(super) fn build_history_panel_model(
    history: &HistoryPanel,
    loading_frame: usize,
) -> Option<HistoryPanelModel> {
    if history.loading || history.entries.is_empty() || history.is_filter_empty() {
        return None;
    }
    let show_sections = history.has_favorite_sections();
    let show_favorite_slot = history.entries.iter().any(|e| e.supports_favorite());

    let mut rows = Vec::with_capacity(history.filtered.len() + 2);
    let mut disabled = Vec::with_capacity(history.filtered.len() + 2);
    let mut vis_to_filtered = Vec::with_capacity(history.filtered.len() + 2);
    let mut filtered_to_vis = vec![0usize; history.filtered.len()];

    let push_session = |f_idx: usize,
                        entry_idx: usize,
                        rows: &mut Vec<OwnedHistoryRow>,
                        disabled: &mut Vec<bool>,
                        vis_to_filtered: &mut Vec<Option<usize>>,
                        filtered_to_vis: &mut [usize]| {
        let Some(entry) = history.entries.get(entry_idx) else {
            return;
        };
        let is_current = history.current == Some(entry_idx);
        let (status_glyph, status_style) =
            resolve_status_slot(entry.live_status, is_current, loading_frame);
        let vis_idx = rows.len();
        filtered_to_vis[f_idx] = vis_idx;
        vis_to_filtered.push(Some(f_idx));
        disabled.push(false);
        rows.push(OwnedHistoryRow::Session {
            status_glyph,
            status_style,
            show_favorite_slot,
            is_favorite: entry.is_favorite,
            label: entry.title.clone(),
            time: entry.time_label(history.now_ms),
        });
    };

    if show_sections {
        let fav_indices: Vec<(usize, usize)> = history
            .filtered
            .iter()
            .enumerate()
            .filter_map(|(f_idx, &entry_idx)| {
                history
                    .entries
                    .get(entry_idx)
                    .filter(|e| e.is_favorite)
                    .map(|_| (f_idx, entry_idx))
            })
            .collect();
        let recent_indices: Vec<(usize, usize)> = history
            .filtered
            .iter()
            .enumerate()
            .filter_map(|(f_idx, &entry_idx)| {
                history
                    .entries
                    .get(entry_idx)
                    .filter(|e| !e.is_favorite)
                    .map(|_| (f_idx, entry_idx))
            })
            .collect();

        // Favorites 分组头。
        rows.push(OwnedHistoryRow::Header(
            text::chat::LX_HISTORY_SECTION_FAVORITES.to_string(),
        ));
        disabled.push(true);
        vis_to_filtered.push(None);
        for (f_idx, entry_idx) in fav_indices {
            push_session(
                f_idx,
                entry_idx,
                &mut rows,
                &mut disabled,
                &mut vis_to_filtered,
                &mut filtered_to_vis,
            );
        }

        if !recent_indices.is_empty() {
            rows.push(OwnedHistoryRow::Header(
                text::chat::LX_HISTORY_SECTION_RECENT.to_string(),
            ));
            disabled.push(true);
            vis_to_filtered.push(None);
            for (f_idx, entry_idx) in recent_indices {
                push_session(
                    f_idx,
                    entry_idx,
                    &mut rows,
                    &mut disabled,
                    &mut vis_to_filtered,
                    &mut filtered_to_vis,
                );
            }
        }
    } else {
        for (f_idx, &entry_idx) in history.filtered.iter().enumerate() {
            push_session(
                f_idx,
                entry_idx,
                &mut rows,
                &mut disabled,
                &mut vis_to_filtered,
                &mut filtered_to_vis,
            );
        }
    }

    Some(HistoryPanelModel {
        rows,
        disabled,
        vis_to_filtered,
        filtered_to_vis,
        pin_first_header: show_sections,
        show_favorite_slot,
    })
}

/// 构造 `/resume` 历史面板的 `CommandPanelView`（复用统一无边框顶线与底部快捷键布局）。
pub(super) fn build_history_view<'a>(
    items: &'a [CommandItem<'a>],
    history: &'a HistoryPanel,
    model: &'a HistoryPanelModel,
    is_automation: bool,
    is_ai_web: bool,
    input: Rect,
    area: Rect,
) -> CommandPanelView<'a> {
    let active = model
        .filtered_to_vis
        .get(history.window.active)
        .copied()
        .unwrap_or(0);
    let current = history
        .current
        .and_then(|idx| history.filtered.iter().position(|item| *item == idx))
        .and_then(|f_idx| model.filtered_to_vis.get(f_idx).copied());
    let window_anchor = model.window_anchor(history.window);
    let window_start = history.window.viewport.map(|vp| model.viewport_to_vis(vp));
    let above = input.y.saturating_sub(area.y);
    let cap = super::mention::MAX_POPUP_ROWS + 5;
    let footer = if is_automation {
        text::OPENCLAW_HISTORY_PANEL_FOOTER
    } else if is_ai_web {
        text::chat::LX_HISTORY_PANEL_FOOTER_REMOTE
    } else {
        text::LX_HISTORY_PANEL_FOOTER
    };
    CommandPanelView {
        items,
        active,
        current,
        window_anchor,
        window_start,
        anchor_row: above,
        max_height: Some(cap),
        fixed_height: false,
        title: Some(text::LX_HISTORY_PANEL_TITLE),
        tabs: None,
        right_title: None,
        footer: Some(footer),
        width: Some(input.width),
        placement: PanelPlacement::Above,
        borderless: true,
        hide_active_marker: false,
        disabled: Some(&model.disabled),
        disabled_label_style: Some(style::panel_section_header()),
        context_lines: &[],
    }
}

/// 判断鼠标左键在 `/resume` 面板上的点击命中（区分星标列切换收藏与常规恢复会话）。
pub(crate) fn history_hit_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<HistoryHit> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let Some(SlashPanel::History(history)) = editor.slash.as_ref() else {
        return None;
    };
    let model = build_history_panel_model(history, lx.chat.loading_frame)?;
    let input = super::input_rect(area, lx)?;
    let items = model.items();
    let is_automation = lx.entry == crate::app::state::LxEntry::Automation;
    let is_ai_web = lx.entry == crate::app::state::LxEntry::AiWeb;
    let panel_area = Rect::new(input.x, area.y, input.width, input.y.saturating_sub(area.y));
    let layout: PanelLayout = crate::ui::widgets::command_panel::layout(
        panel_area,
        &build_history_view(
            &items,
            history,
            &model,
            is_automation,
            is_ai_web,
            input,
            area,
        ),
    )?;
    let vis_hit = crate::ui::widgets::command_panel::item_at(&layout, &items, column, row)?;
    let filtered_idx = model.vis_to_filtered.get(vis_hit).copied().flatten()?;
    let supports_fav = history
        .filtered
        .get(filtered_idx)
        .and_then(|&i| history.entries.get(i))
        .is_some_and(|e| e.supports_favorite());
    // 方案 1：右侧星标列坐标与渲染 100% 同源，点击命中即原地切换收藏。
    if supports_fav
        && let Some((star_start, star_end)) =
            crate::ui::widgets::command_panel::session_row_star_hit_range(
                layout.content.x,
                layout.content.width,
                model.show_favorite_slot,
            )
        && column >= star_start
        && column < star_end
    {
        Some(HistoryHit::ToggleFavorite(filtered_idx))
    } else {
        Some(HistoryHit::SelectSession(filtered_idx))
    }
}

#[cfg(test)]
mod tests;

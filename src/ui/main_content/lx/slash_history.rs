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
        show_mode_slot: bool,
        is_favorite: bool,
        label: String,
        mode: &'static str,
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
    pub show_mode_slot: bool,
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
                    show_mode_slot,
                    is_favorite,
                    label,
                    mode,
                    time,
                } => CommandItem::SessionRow {
                    status_glyph,
                    status_style: *status_style,
                    show_favorite_slot: *show_favorite_slot,
                    show_mode_slot: *show_mode_slot,
                    is_favorite: *is_favorite,
                    label: label.as_str(),
                    mode,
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
    // 方案 1：默认隐藏 Native，仅当列表存在 Hybrid 会话时为右侧元信息列预留 Hybrid 前缀宽度。
    let show_mode_slot = history
        .entries
        .iter()
        .any(|e| e.entry_mode.as_deref() == Some("hybrid"));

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
        let mode = if entry.entry_mode.as_deref() == Some("hybrid") {
            text::LX_ENTRY_HYBRID
        } else {
            ""
        };
        rows.push(OwnedHistoryRow::Session {
            status_glyph,
            status_style,
            show_favorite_slot,
            show_mode_slot,
            is_favorite: entry.is_favorite,
            label: entry.title.clone(),
            mode,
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
        show_mode_slot,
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
                model.show_mode_slot,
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
mod tests {
    use ratatui::buffer::Buffer;

    use super::*;
    use crate::app::state::{HistoryEntry, PanelWindow};
    use crate::ui::main_content::lx::{PaneCache, render};

    fn sample_lx(entries: Vec<HistoryEntry>, current: Option<usize>, active: usize) -> Lx {
        let mut lx = Lx::new();
        let len = entries.len();
        let mut panel = HistoryPanel {
            entries,
            loading: false,
            current,
            now_ms: 10_000 + 5 * 60_000,
            window: PanelWindow::new(active),
            filter: String::new(),
            filtered: (0..len).collect(),
        };
        panel.sort_entries_for_sections();
        panel.refilter("");
        lx.slash = Some(SlashPanel::History(Box::new(panel)));
        lx
    }

    fn mk_entry(
        id: &str,
        title: &str,
        mode: &str,
        updated_at_ms: i64,
        is_favorite: bool,
        live_status: Option<SessionRunStatus>,
    ) -> HistoryEntry {
        HistoryEntry {
            session_id: id.into(),
            title: title.into(),
            status: "active".into(),
            entry_mode: Some(mode.into()),
            updated_at_ms,
            is_favorite,
            favorited_at_ms: is_favorite.then_some(updated_at_ms),
            live_status,
        }
    }

    fn buffer_lines(buf: &Buffer, area: Rect) -> Vec<String> {
        (area.y..area.bottom())
            .map(|y| {
                (area.x..area.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn cell_col_of(buf: &Buffer, area: Rect, y: u16, needle: &str) -> Option<u16> {
        let cells: Vec<&str> = (area.x..area.right())
            .map(|x| buf[(x, y)].symbol())
            .collect();
        let needle_chars: Vec<String> = needle.chars().map(|c| c.to_string()).collect();
        (0..=cells.len().saturating_sub(needle_chars.len())).find_map(|i| {
            let matched = cells[i..i + needle_chars.len()]
                .iter()
                .zip(needle_chars.iter())
                .all(|(cell, ch)| *cell == ch.as_str());
            matched.then_some(area.x + i as u16)
        })
    }

    #[test]
    fn status_slot_priority_approval_over_input_over_running_over_current() {
        assert_eq!(
            resolve_status_slot(Some(SessionRunStatus::NeedsApproval), true, 0).0,
            "!"
        );
        assert_eq!(
            resolve_status_slot(Some(SessionRunStatus::NeedsInput), true, 0).0,
            "?"
        );
        assert_eq!(
            resolve_status_slot(Some(SessionRunStatus::Running), true, 3).0,
            text::chat::SESSION_RUNNING_FRAMES[3]
        );
        assert_eq!(resolve_status_slot(None, true, 0).0, text::AGENT_STATUS_DOT);
        assert_eq!(resolve_status_slot(None, false, 0).0, " ");
    }

    #[test]
    fn resume_layout_groups_favorites_and_recent_and_aligns_columns_without_brackets() {
        let area = Rect::new(0, 0, 76, 24);
        let lx = sample_lx(
            vec![
                mk_entry(
                    "s-fav",
                    "Fix auth token refresh",
                    "hybrid",
                    10_000,
                    true,
                    Some(SessionRunStatus::Running),
                ),
                mk_entry(
                    "s-fav2",
                    "Refactor DB migration",
                    "native",
                    9_500,
                    true,
                    None,
                ),
                mk_entry(
                    "s-apr",
                    "Run deploy checks",
                    "native",
                    10_000 + 5 * 60_000,
                    false,
                    Some(SessionRunStatus::NeedsApproval),
                ),
                mk_entry("s-cur", "Current session", "native", 9_000, false, None),
            ],
            Some(3),
            0,
        );
        let mut buf = Buffer::empty(area);
        let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
        let lines = buffer_lines(&buf, area);
        let all = lines.join("\n");

        assert!(all.contains("Favorites"), "应展示 Favorites 分组头: {all}");
        assert!(all.contains("Recent"), "应展示 Recent 分组头: {all}");
        assert!(all.contains("★"), "收藏项应带右侧星标: {all}");
        assert!(all.contains("⠋"), "运行中项应带 Braille 动画帧: {all}");
        assert!(all.contains("!"), "待审批项应带 ! 标记: {all}");
        assert!(
            all.contains("Hybrid · 5m ago"),
            "方案 1 仅标注非默认 Hybrid 与时间中点连接: {all}"
        );
        assert!(
            !all.contains("Native") && !all.contains("[Hybrid]"),
            "方案 1 默认隐藏 Native 且无方括号: {all}"
        );
        assert!(all.contains("^f fav"), "底栏提示包含 ^f fav: {all}");

        // 校验方案 1 两条收藏行的右侧星标 `★` 严格在同一单元格列纵向对齐，且位于标题右侧。
        let star_cols: Vec<u16> = (area.y..area.bottom())
            .filter_map(|y| cell_col_of(&buf, area, y, "★"))
            .collect();
        assert_eq!(star_cols.len(), 2, "两条收藏行各含一个 ★: {all}");
        assert_eq!(star_cols[0], star_cols[1], "右侧星标列必须严格纵向对齐");
        let title_col = (area.y..area.bottom())
            .find_map(|y| cell_col_of(&buf, area, y, "Fix auth"))
            .expect("title col");
        assert!(star_cols[0] > title_col, "星标位于标题右侧");
    }

    #[test]
    fn resume_layout_degrades_gracefully_at_narrow_widths() {
        let lx = sample_lx(
            vec![mk_entry(
                "s1",
                "VeryLongSessionTitleHere",
                "hybrid",
                10_000,
                true,
                None,
            )],
            None,
            0,
        );
        // 30 列：隐藏 Hybrid 前缀，保留星标列与纯时间列。
        let mid = Rect::new(0, 0, 30, 18);
        let mut mid_buf = Buffer::empty(mid);
        let _ = render(
            mid,
            &mut mid_buf,
            &lx,
            false,
            None,
            &mut PaneCache::default(),
        );
        let mid_all = buffer_lines(&mid_buf, mid).join("\n");
        assert!(
            !mid_all.contains("Hybrid"),
            "30 列应先隐藏 Hybrid 前缀: {mid_all}"
        );
        assert!(mid_all.contains("5m ago"), "30 列应保留时间列: {mid_all}");
        assert!(mid_all.contains("★"), "30 列应保留右侧星标: {mid_all}");

        // 22 列：隐藏模式列与时间列，只保留标题（及可选星标）。
        let narrow = Rect::new(0, 0, 22, 18);
        let mut narrow_buf = Buffer::empty(narrow);
        let _ = render(
            narrow,
            &mut narrow_buf,
            &lx,
            false,
            None,
            &mut PaneCache::default(),
        );
        let narrow_all = buffer_lines(&narrow_buf, narrow).join("\n");
        assert!(!narrow_all.contains("Hybrid"), "22 列隐藏模式列");
        assert!(!narrow_all.contains("5m ago"), "22 列隐藏时间列");
        assert!(narrow_all.contains("Very"), "22 列必须保留标题前缀");
    }

    #[test]
    fn star_column_hit_test_separates_favorite_toggle_from_row_select() {
        let area = Rect::new(0, 0, 76, 24);
        let lx = sample_lx(
            vec![mk_entry("s1", "Alpha", "native", 10_000, true, None)],
            None,
            0,
        );
        let mut buf = Buffer::empty(area);
        let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
        let lines = buffer_lines(&buf, area);
        let alpha_y = lines
            .iter()
            .position(|l| l.contains("Alpha"))
            .expect("Alpha row") as u16;
        let alpha_x = cell_col_of(&buf, area, alpha_y, "Alpha").expect("Alpha col");
        let star_x = cell_col_of(&buf, area, alpha_y, "★").expect("Star col");
        assert!(star_x > alpha_x, "方案 1 星标列位于标题右侧");
        // 点击右侧星标列触发 ToggleFavorite。
        assert_eq!(
            history_hit_at(area, &lx, star_x, alpha_y),
            Some(HistoryHit::ToggleFavorite(0))
        );
        // 点击标题区域触发 SelectSession。
        assert_eq!(
            history_hit_at(area, &lx, alpha_x, alpha_y),
            Some(HistoryHit::SelectSession(0))
        );
    }
}

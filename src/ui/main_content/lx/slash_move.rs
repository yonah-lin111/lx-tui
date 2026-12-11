//! `/move` 双 Tab 会话迁移面板渲染适配器（从 `slash.rs` 拆分以控制单文件行数）。
//!
//! - 顶栏内嵌 `Switched` / `Workspaces` 双 Tab（复用 `command_panel::PanelTab` 渲染与点击命中）；
//! - `Workspaces` Tab 展示 `Active` / `History` 不可选分组头（自动隐藏空组）；
//! - 候选行采用双行 `Stacked`（名称 + `(current)` + `[git: <branch>]` / 中间省略路径）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::state::{Lx, MoveCandidate, MovePanel, MoveSection, MoveTab, SlashPanel};
use crate::chat::tools::cwd::abbreviate_home;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelLayout, PanelPlacement, PanelTab,
};
use crate::ui::{style, text};

use super::mention;

enum OwnedMoveRow {
    Placeholder(&'static str),
    Header(&'static str),
    Candidate {
        label: String,
        detail: String,
        tag: String,
    },
}

/// 路径明细相对面板宽度的留白：与 `@` 面板 `MENTION_DETAIL_MARGIN (7)` 对齐，
/// 扣除无图标少占的 2 列后为 5（`lead + marker + scrollbar` 余量）。
const MOVE_DETAIL_MARGIN: usize = crate::ui::mention::MENTION_DETAIL_MARGIN - 2;

/// `/move` 可见行模型（含占位、分组头与 `filtered` 双向索引映射）。
struct MovePanelModel {
    rows: Vec<OwnedMoveRow>,
    disabled: Vec<bool>,
    vis_to_filtered: Vec<Option<usize>>,
    filtered_to_vis: Vec<usize>,
    tabs: [PanelTab<'static>; 2],
    is_placeholder: bool,
    pin_first_header: bool,
}

impl MovePanelModel {
    fn build(panel: &MovePanel, panel_width: u16) -> Self {
        let tabs = [
            PanelTab {
                label: text::move_ws::LX_MOVE_TAB_SWITCHED,
                active: panel.tab == MoveTab::Switched,
            },
            PanelTab {
                label: text::move_ws::LX_MOVE_TAB_WORKSPACES,
                active: panel.tab == MoveTab::Workspaces,
            },
        ];
        if panel.loading {
            return Self::placeholder(tabs, text::move_ws::LX_MOVE_LOADING);
        }
        if panel.active_candidates().is_empty() {
            let empty = match panel.tab {
                MoveTab::Switched => text::move_ws::LX_MOVE_EMPTY_SWITCHED,
                MoveTab::Workspaces => text::move_ws::LX_MOVE_EMPTY_WORKSPACES,
            };
            return Self::placeholder(tabs, empty);
        }
        if !panel.has_matches() {
            return Self::placeholder(tabs, text::move_ws::LX_MOVE_NO_MATCHES);
        }

        let detail_width = usize::from(panel_width)
            .saturating_sub(MOVE_DETAIL_MARGIN)
            .max(1);
        let candidates = panel.active_candidates();
        let filtered = panel.active_filtered();
        let mut rows = Vec::with_capacity(filtered.len() + 2);
        let mut disabled = Vec::with_capacity(filtered.len() + 2);
        let mut vis_to_filtered = Vec::with_capacity(filtered.len() + 2);
        let mut filtered_to_vis = vec![0usize; filtered.len()];

        let push_header = |title: &'static str,
                           rows: &mut Vec<OwnedMoveRow>,
                           disabled: &mut Vec<bool>,
                           vis_to_filtered: &mut Vec<Option<usize>>| {
            rows.push(OwnedMoveRow::Header(title));
            disabled.push(true);
            vis_to_filtered.push(None);
        };
        let push_candidate = |f_idx: usize,
                              c: &MoveCandidate,
                              rows: &mut Vec<OwnedMoveRow>,
                              disabled: &mut Vec<bool>,
                              vis_to_filtered: &mut Vec<Option<usize>>,
                              filtered_to_vis: &mut [usize]| {
            let vis_idx = rows.len();
            filtered_to_vis[f_idx] = vis_idx;
            vis_to_filtered.push(Some(f_idx));
            disabled.push(false);
            let label = if c.is_current {
                format!("{} {}", c.name, text::move_ws::LX_MOVE_CURRENT_SUFFIX)
            } else {
                c.name.clone()
            };
            let abbr = abbreviate_home(&c.target_path);
            let detail = crate::ui::mention::format_tree_path_detail(&abbr, detail_width);
            let tag = c
                .git_branch
                .as_deref()
                .map(text::move_ws::move_git_branch_tag)
                .unwrap_or_default();
            rows.push(OwnedMoveRow::Candidate { label, detail, tag });
        };

        let pin_first_header = panel.tab == MoveTab::Workspaces;
        if pin_first_header {
            let mut active_indices = Vec::new();
            let mut history_indices = Vec::new();
            for (f_idx, &cand_idx) in filtered.iter().enumerate() {
                let Some(c) = candidates.get(cand_idx) else {
                    continue;
                };
                match c.section {
                    MoveSection::ActiveWorkspaces => active_indices.push((f_idx, c)),
                    MoveSection::HistoryWorkspaces | MoveSection::Switched => {
                        history_indices.push((f_idx, c));
                    }
                }
            }
            if !active_indices.is_empty() {
                push_header(
                    text::move_ws::LX_MOVE_SECTION_ACTIVE,
                    &mut rows,
                    &mut disabled,
                    &mut vis_to_filtered,
                );
                for (f_idx, c) in active_indices {
                    push_candidate(
                        f_idx,
                        c,
                        &mut rows,
                        &mut disabled,
                        &mut vis_to_filtered,
                        &mut filtered_to_vis,
                    );
                }
            }
            if !history_indices.is_empty() {
                push_header(
                    text::move_ws::LX_MOVE_SECTION_HISTORY,
                    &mut rows,
                    &mut disabled,
                    &mut vis_to_filtered,
                );
                for (f_idx, c) in history_indices {
                    push_candidate(
                        f_idx,
                        c,
                        &mut rows,
                        &mut disabled,
                        &mut vis_to_filtered,
                        &mut filtered_to_vis,
                    );
                }
            }
        } else {
            for (f_idx, &cand_idx) in filtered.iter().enumerate() {
                if let Some(c) = candidates.get(cand_idx) {
                    push_candidate(
                        f_idx,
                        c,
                        &mut rows,
                        &mut disabled,
                        &mut vis_to_filtered,
                        &mut filtered_to_vis,
                    );
                }
            }
        }

        Self {
            rows,
            disabled,
            vis_to_filtered,
            filtered_to_vis,
            tabs,
            is_placeholder: false,
            pin_first_header,
        }
    }

    fn placeholder(tabs: [PanelTab<'static>; 2], message: &'static str) -> Self {
        Self {
            rows: vec![OwnedMoveRow::Placeholder(message)],
            disabled: Vec::new(),
            vis_to_filtered: Vec::new(),
            filtered_to_vis: Vec::new(),
            tabs,
            is_placeholder: true,
            pin_first_header: false,
        }
    }

    fn items(&self) -> Vec<CommandItem<'_>> {
        self.rows
            .iter()
            .map(|row| match row {
                OwnedMoveRow::Placeholder(msg) | OwnedMoveRow::Header(msg) => CommandItem::Inline {
                    label: msg,
                    preview: "",
                    tag: "",
                },
                OwnedMoveRow::Candidate { label, detail, tag } => CommandItem::Stacked {
                    icon: None,
                    icon_style: style::text(),
                    label: label.as_str(),
                    label_style: style::text(),
                    detail: detail.as_str(),
                    tag: tag.as_str(),
                },
            })
            .collect()
    }

    fn window_anchor(&self, window: crate::app::state::PanelWindow) -> Option<usize> {
        if self.is_placeholder {
            return None;
        }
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

    fn viewport_to_vis(&self, vp: usize) -> usize {
        let vis = self.filtered_to_vis.get(vp).copied().unwrap_or(0);
        if vis > 0 && self.vis_to_filtered.get(vis - 1) == Some(&None) {
            vis - 1
        } else {
            vis
        }
    }

    fn first_filtered_from(&self, vis_start: usize) -> usize {
        self.vis_to_filtered
            .get(vis_start..)
            .and_then(|slice| slice.iter().flatten().copied().next())
            .unwrap_or(0)
    }

    fn view<'a>(
        &'a self,
        items: &'a [CommandItem<'a>],
        panel: &MovePanel,
        input: Rect,
        area: Rect,
    ) -> CommandPanelView<'a> {
        let above = input.y.saturating_sub(area.y);
        let cap = above.min(
            mention::MAX_POPUP_ROWS
                .saturating_add(mention::PANEL_BORDER_ROWS)
                .saturating_add(mention::PANEL_FOOTER_ROWS),
        );
        let active = if self.is_placeholder {
            0
        } else {
            self.filtered_to_vis
                .get(panel.window.active)
                .copied()
                .unwrap_or(0)
        };
        let current = if self.is_placeholder {
            None
        } else {
            panel
                .current_index()
                .and_then(|fi| self.filtered_to_vis.get(fi).copied())
        };
        let window_start = if self.is_placeholder {
            None
        } else {
            panel.window.viewport.map(|vp| self.viewport_to_vis(vp))
        };
        CommandPanelView {
            items,
            active,
            current,
            window_anchor: self.window_anchor(panel.window),
            window_start,
            anchor_row: above,
            max_height: Some(cap),
            fixed_height: false,
            title: Some(text::move_ws::LX_MOVE_PANEL_TITLE),
            tabs: Some(&self.tabs),
            right_title: None,
            footer: Some(text::move_ws::LX_MOVE_PANEL_FOOTER),
            width: Some(input.width),
            placement: PanelPlacement::Above,
            borderless: true,
            hide_active_marker: self.is_placeholder,
            disabled: (!self.is_placeholder).then_some(self.disabled.as_slice()),
            disabled_label_style: Some(style::panel_section_header()),
            context_lines: &[],
        }
    }
}

fn panel_area(input: Rect, area: Rect) -> Rect {
    Rect::new(input.x, area.y, input.width, input.y.saturating_sub(area.y))
}

/// 纯几何布局（供滚轮与命中复用）。
pub(super) fn layout(area: Rect, input: Rect, panel: &MovePanel) -> Option<PanelLayout> {
    let model = MovePanelModel::build(panel, input.width);
    let items = model.items();
    let mut panel_layout = command_panel::layout(
        panel_area(input, area),
        &model.view(&items, panel, input, area),
    )?;
    if !model.is_placeholder {
        panel_layout.start = model.first_filtered_from(panel_layout.start);
    }
    Some(panel_layout)
}

/// 候选行命中：将可见行映射回 `filtered` 下标（占位与分组头返回 `None`）。
pub(super) fn item_at(
    area: Rect,
    input: Rect,
    panel: &MovePanel,
    column: u16,
    row: u16,
) -> Option<usize> {
    let model = MovePanelModel::build(panel, input.width);
    if model.is_placeholder {
        return None;
    }
    let items = model.items();
    let panel_layout = command_panel::layout(
        panel_area(input, area),
        &model.view(&items, panel, input, area),
    )?;
    let hit = command_panel::item_at(&panel_layout, &items, column, row)?;
    model.vis_to_filtered.get(hit).copied().flatten()
}

/// `/move` 顶部 Tab 命中：返回被点中的 Tab 下标；非 `/move` 面板或未命中返回 `None`。
pub(crate) fn tab_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize> {
    if super::approval::visible(lx) {
        return None;
    }
    let SlashPanel::Move(panel) = lx.active_editor().slash.as_ref()? else {
        return None;
    };
    let input = super::input_rect(area, lx)?;
    let model = MovePanelModel::build(panel, input.width);
    let items = model.items();
    let panel_layout = command_panel::layout(
        panel_area(input, area),
        &model.view(&items, panel, input, area),
    )?;
    command_panel::tab_at(&panel_layout, column, row)
}

/// 绘制 `/move` 双 Tab 面板。
pub(super) fn render(area: Rect, input: Rect, buf: &mut Buffer, panel: &MovePanel) {
    let model = MovePanelModel::build(panel, input.width);
    let items = model.items();
    command_panel::render(
        panel_area(input, area),
        buf,
        &model.view(&items, panel, input, area),
    );
}

#[cfg(test)]
pub(super) fn rendered_labels(panel: &MovePanel) -> Vec<String> {
    let model = MovePanelModel::build(panel, 80);
    model
        .rows
        .iter()
        .map(|row| match row {
            OwnedMoveRow::Placeholder(msg) | OwnedMoveRow::Header(msg) => (*msg).to_string(),
            OwnedMoveRow::Candidate { label, .. } => label.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests;

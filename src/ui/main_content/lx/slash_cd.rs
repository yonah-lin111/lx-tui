//! `/cd` 二级目录选择面板渲染适配器（从 `slash.rs` 拆分以控制单文件行数）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::CdPanel;
use crate::app::state::lx::slash::{CdCandidate, CdGroup};
use crate::db::chat::CwdSwitchSource;
use crate::ui::widgets::command_panel::CommandItem;
use crate::ui::{style, text};

use super::slash_model::GroupedPanelModel;

/// 面板最小可用宽度（对齐 `command_panel::MIN_WIDTH`）。
const PANEL_MIN_WIDTH: u16 = 3;
/// 与 `command_panel::items::INLINE_MIN_LABEL_WIDTH` / `COLUMN_GAP` 一致。
const INLINE_MIN_LABEL_WIDTH: usize = 4;
const COLUMN_GAP: usize = 1;
/// 路径至少预留的可见列数（宽窄降级分界）。
const MIN_PATH_COLS: usize = 12;

fn group_name(group: CdGroup) -> &'static str {
    match group {
        CdGroup::Project => text::LX_CD_GROUP_PROJECT,
        CdGroup::Worktrees => text::LX_CD_GROUP_WORKTREES,
        CdGroup::External => text::LX_CD_GROUP_EXTERNAL,
    }
}

fn format_right_tag(
    entry: &CdCandidate,
    include_branch: bool,
    short_start: bool,
    short_agent: bool,
    include_start: bool,
) -> String {
    let is_agent = entry.last_source == Some(CwdSwitchSource::Tool);
    let mut parts: Vec<&str> = Vec::new();
    if include_branch && let Some(branch) = entry.branch.as_deref().filter(|b| !b.is_empty()) {
        parts.push(branch);
    }
    if include_start && entry.is_start {
        parts.push(if short_start {
            text::LX_CD_TAG_START_SHORT
        } else {
            text::LX_CD_TAG_START
        });
    }
    if is_agent {
        parts.push(if short_agent {
            text::LX_CD_TAG_AGENT_SHORT
        } else {
            text::LX_CD_TAG_AGENT
        });
    }
    parts.join(" · ")
}

/// 构造 `/cd` 面板渲染条目：有匹配时复用分组可见行模型；无匹配时返回单行空态或手敲路径提示占位。
pub(super) fn items<'a>(
    panel: &'a CdPanel,
    grouped: Option<&'a GroupedPanelModel>,
) -> Vec<CommandItem<'a>> {
    if !panel.has_matches() {
        let label = if panel.query.is_empty() {
            text::LX_CD_PANEL_EMPTY
        } else {
            text::LX_CD_PANEL_CUSTOM_HINT
        };
        return vec![CommandItem::Inline {
            label,
            preview: "",
            tag: "",
        }];
    }
    if let Some(model) = grouped {
        return model.items();
    }
    panel
        .filtered
        .iter()
        .filter_map(|&idx| panel.all_entries.get(idx))
        .map(|entry| CommandItem::Inline {
            label: entry.display.as_str(),
            preview: "",
            tag: "",
        })
        .collect()
}

/// 构建 `/cd` 分组可见行模型（参考 `/model` 分组布局：`Project` / `Worktrees` / `External` 独立分组头 + 下方路径条目）。
/// 宽度不足时依次隐藏分支 -> 缩短 `Start` -> 去掉 `Start` 保留 `Agent` -> 缩短 `Agent` 为 `A` -> 路径中间省略。
pub(super) fn build_cd_panel_model(
    panel: &CdPanel,
    input: Rect,
    area: Rect,
) -> Option<GroupedPanelModel> {
    if !panel.has_matches() {
        return None;
    }
    let entries: Vec<(usize, &CdCandidate)> = panel
        .filtered
        .iter()
        .enumerate()
        .filter_map(|(filtered_idx, &idx)| {
            panel
                .all_entries
                .get(idx)
                .map(|entry| (filtered_idx, entry))
        })
        .collect();
    if entries.is_empty() {
        return None;
    }

    let mut group_count = 0usize;
    let mut prev_group: Option<CdGroup> = None;
    for (_, entry) in &entries {
        if prev_group != Some(entry.group) {
            group_count += 1;
            prev_group = Some(entry.group);
        }
    }
    let total_vis_rows = entries.len().saturating_add(group_count);

    let panel_width = usize::from(input.width.max(PANEL_MIN_WIDTH));
    let above = input.y.saturating_sub(area.y);
    let frame_rows = super::mention::PANEL_BORDER_ROWS + super::mention::PANEL_FOOTER_ROWS;
    let cap = above.min(super::mention::MAX_POPUP_ROWS.saturating_add(frame_rows));
    let max_visible = usize::from(cap.saturating_sub(frame_rows));
    let overflow = total_vis_rows > max_visible;
    let content_width = panel_width.saturating_sub(usize::from(overflow));
    let marker_cols = text::CURRENT_ITEM_MARKER.width() + 1;

    let mut labels = Vec::with_capacity(total_vis_rows);
    let mut previews = Vec::with_capacity(total_vis_rows);
    let mut tags = Vec::with_capacity(total_vis_rows);
    let mut disabled = Vec::with_capacity(total_vis_rows);
    let mut favorites = Vec::with_capacity(total_vis_rows);
    let mut vis_to_filtered = Vec::with_capacity(total_vis_rows);
    let mut filtered_to_vis = Vec::with_capacity(entries.len());

    let mut current_group: Option<CdGroup> = None;
    for (filtered_idx, entry) in entries {
        if current_group != Some(entry.group) {
            labels.push(group_name(entry.group).to_string());
            previews.push(String::new());
            tags.push(String::new());
            disabled.push(true);
            favorites.push(None);
            vis_to_filtered.push(None);
            current_group = Some(entry.group);
        }

        // 依次尝试完整标签 -> 隐藏分支 -> 缩短 Start -> 去掉 Start 保留 Agent -> 缩短 Agent 为 A -> 无标签。
        let candidates = [
            format_right_tag(entry, true, false, false, true),
            format_right_tag(entry, false, false, false, true),
            format_right_tag(entry, false, true, false, true),
            format_right_tag(entry, false, true, false, false),
            format_right_tag(entry, false, true, true, false),
            String::new(),
        ];

        let mut chosen_tag = String::new();
        let mut chosen_path_budget = content_width.saturating_sub(marker_cols);
        for tag in candidates {
            let tag_reserved = if tag.is_empty() {
                0
            } else {
                // `command_panel` 在 tag 两侧加 `[` `]` 并保留 COLUMN_GAP。
                COLUMN_GAP + tag.width() + 2
            };
            let avail_label = content_width.saturating_sub(marker_cols + tag_reserved);
            if tag.is_empty()
                || (avail_label >= INLINE_MIN_LABEL_WIDTH
                    && avail_label >= MIN_PATH_COLS.min(entry.display.width()))
            {
                chosen_tag = tag;
                chosen_path_budget = avail_label;
                break;
            }
        }

        let path_text = text::ellipsize_middle(&entry.display, chosen_path_budget);
        let vis_idx = vis_to_filtered.len();
        labels.push(path_text);
        previews.push(String::new());
        tags.push(chosen_tag);
        disabled.push(false);
        favorites.push(None);
        vis_to_filtered.push(Some(filtered_idx));
        filtered_to_vis.push(vis_idx);
    }

    Some(GroupedPanelModel {
        labels,
        previews,
        tags,
        disabled,
        favorites,
        vis_to_filtered,
        filtered_to_vis,
        header_style: Some(style::panel_section_header()),
        pin_first_header: true,
    })
}

/// 是否处于不可选的占位行态（无候选或过滤无命中）。
pub(super) fn is_placeholder(panel: &CdPanel) -> bool {
    !panel.has_matches()
}

/// 面板标题。
pub(super) const fn title() -> &'static str {
    text::LX_CD_PANEL_TITLE
}

/// 面板页脚快捷键提示。
pub(super) const fn footer() -> &'static str {
    text::LX_CD_PANEL_FOOTER
}

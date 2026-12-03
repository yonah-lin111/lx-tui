//! `/cd` 二级目录选择面板渲染适配器（从 `slash.rs` 拆分以控制单文件行数）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::CdPanel;
use crate::ui::text;
use crate::ui::widgets::command_panel::CommandItem;

/// 面板最小可用宽度（对齐 `command_panel::MIN_WIDTH`）。
const PANEL_MIN_WIDTH: u16 = 3;
/// 与 `command_panel::items::INLINE_MIN_LABEL_WIDTH` / `COLUMN_GAP` 一致。
const INLINE_MIN_LABEL_WIDTH: usize = 4;
const COLUMN_GAP: usize = 1;

/// 构造 `/cd` 面板渲染条目：有匹配时优先使用经 `labels` 中间省略的路径（原项目带 `Project` 标签）；
/// 无匹配时返回单行空态或手敲路径提示占位。
pub(super) fn items<'a>(panel: &'a CdPanel, extra_labels: &'a [String]) -> Vec<CommandItem<'a>> {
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
    panel
        .filtered
        .iter()
        .filter_map(|&idx| panel.all_entries.get(idx))
        .enumerate()
        .map(|(vis_idx, entry)| CommandItem::Inline {
            label: extra_labels
                .get(vis_idx)
                .map_or(entry.display.as_str(), String::as_str),
            preview: "",
            tag: if entry.is_project {
                text::LX_CD_TAG_PROJECT
            } else {
                ""
            },
        })
        .collect()
}

/// 按面板可用宽度预生成经中间省略的路径文案，避免尾部截断导致同父目录 worktree 无法区分。
pub(super) fn labels(panel: &CdPanel, input: Rect, area: Rect) -> Vec<String> {
    if !panel.has_matches() {
        return Vec::new();
    }
    let entries: Vec<_> = panel
        .filtered
        .iter()
        .filter_map(|&idx| panel.all_entries.get(idx))
        .collect();
    let panel_width = usize::from(input.width.max(PANEL_MIN_WIDTH));
    let above = input.y.saturating_sub(area.y);
    let frame_rows = super::mention::PANEL_BORDER_ROWS + super::mention::PANEL_FOOTER_ROWS;
    let cap = above.min(super::mention::MAX_POPUP_ROWS.saturating_add(frame_rows));
    let max_visible = usize::from(cap.saturating_sub(frame_rows));
    let overflow = entries.len() > max_visible;
    let content_width = panel_width.saturating_sub(usize::from(overflow));
    let marker_cols = text::CURRENT_ITEM_MARKER.width() + 1;
    let project_tag_width = text::LX_CD_TAG_PROJECT.width() + 2;

    entries
        .into_iter()
        .map(|entry| {
            let show_project_tag = entry.is_project
                && content_width
                    >= marker_cols + INLINE_MIN_LABEL_WIDTH + COLUMN_GAP + project_tag_width;
            let reserved = if show_project_tag {
                marker_cols + project_tag_width + COLUMN_GAP
            } else {
                marker_cols
            };
            let max_label_width = content_width.saturating_sub(reserved);
            text::ellipsize_middle(&entry.display, max_label_width)
        })
        .collect()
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

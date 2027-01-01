//! `/cd` 二级目录选择面板渲染适配器（从 `slash.rs` 拆分以控制单文件行数）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::CdPanel;
use crate::app::state::lx::slash::{CdCandidate, CdGroup};
use crate::db::chat::CwdSwitchSource;
use crate::ui::text;
use crate::ui::widgets::command_panel::CommandItem;

/// 面板最小可用宽度（对齐 `command_panel::MIN_WIDTH`）。
const PANEL_MIN_WIDTH: u16 = 3;
/// 与 `command_panel::items::INLINE_MIN_LABEL_WIDTH` / `COLUMN_GAP` 一致。
const INLINE_MIN_LABEL_WIDTH: usize = 4;
const COLUMN_GAP: usize = 1;
/// 组名与路径之间的列间隔。
const GROUP_GAP: usize = 2;
/// 路径至少预留的可见列数（宽窄降级分界）。
const MIN_PATH_COLS: usize = 12;

fn group_name(group: CdGroup, short: bool) -> &'static str {
    match (group, short) {
        (CdGroup::Project, false) => text::LX_CD_GROUP_PROJECT,
        (CdGroup::Worktrees, false) => text::LX_CD_GROUP_WORKTREES,
        (CdGroup::External, false) => text::LX_CD_GROUP_EXTERNAL,
        (CdGroup::Project, true) => text::LX_CD_GROUP_PROJECT_SHORT,
        (CdGroup::Worktrees, true) => text::LX_CD_GROUP_WORKTREES_SHORT,
        (CdGroup::External, true) => text::LX_CD_GROUP_EXTERNAL_SHORT,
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

/// 构造 `/cd` 面板渲染条目：每行左侧带固定宽度组名前缀，右侧带次要标签（`Start` / `Agent` / 分支）；
/// 无匹配时返回单行空态或手敲路径提示占位。
pub(super) fn items<'a>(
    panel: &'a CdPanel,
    extra_labels: &'a [String],
    extra_tags: &'a [String],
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
            tag: extra_tags.get(vis_idx).map_or("", String::as_str),
        })
        .collect()
}

/// 按面板可用宽度预生成 `(labels, tags)`：
/// 宽度不足时依次隐藏分支 -> 缩短 `Start` -> 缩写组名（`Proj`/`Tree`/`Ext`）-> 路径中间省略 -> 缩短 `Agent` 为 `A`。
pub(super) fn extras(panel: &CdPanel, input: Rect, area: Rect) -> (Vec<String>, Vec<String>) {
    if !panel.has_matches() {
        return (Vec::new(), Vec::new());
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

    // 决定全表统一使用的组名列宽度（避免同一视口内组名对齐参差不齐）。
    let full_group_col = entries
        .iter()
        .map(|e| group_name(e.group, false).width())
        .max()
        .unwrap_or(0);
    let short_group_col = entries
        .iter()
        .map(|e| group_name(e.group, true).width())
        .max()
        .unwrap_or(0);
    let use_short_group = content_width < marker_cols + full_group_col + GROUP_GAP + MIN_PATH_COLS;
    let group_col = if use_short_group {
        short_group_col
    } else {
        full_group_col
    };

    let mut labels = Vec::with_capacity(entries.len());
    let mut tags = Vec::with_capacity(entries.len());

    for entry in entries {
        let gname = group_name(entry.group, use_short_group);
        let pad = group_col.saturating_sub(gname.width()) + GROUP_GAP;
        let prefix = format!("{gname}{}", " ".repeat(pad));
        let prefix_cols = prefix.width();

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
        let mut chosen_path_budget = content_width.saturating_sub(marker_cols + prefix_cols);
        for tag in candidates {
            let tag_reserved = if tag.is_empty() {
                0
            } else {
                // `command_panel` 在 tag 两侧加 `[` `]` 并保留 COLUMN_GAP。
                COLUMN_GAP + tag.width() + 2
            };
            let avail_label = content_width.saturating_sub(marker_cols + tag_reserved);
            let path_budget = avail_label.saturating_sub(prefix_cols);
            if tag.is_empty()
                || (avail_label >= INLINE_MIN_LABEL_WIDTH
                    && path_budget >= MIN_PATH_COLS.min(entry.display.width()))
            {
                chosen_tag = tag;
                chosen_path_budget = path_budget;
                break;
            }
        }

        let label = if content_width <= marker_cols + prefix_cols + 2 {
            // 极窄视口：不溢出、不切半宽字符，仅保留路径尾段。
            let raw_budget = content_width.saturating_sub(marker_cols);
            text::ellipsize_middle(&entry.display, raw_budget)
        } else {
            let path_text = text::ellipsize_middle(&entry.display, chosen_path_budget);
            format!("{prefix}{path_text}")
        };
        labels.push(label);
        tags.push(chosen_tag);
    }

    (labels, tags)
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

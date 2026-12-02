//! `/cd` 二级目录选择面板渲染适配器（从 `slash.rs` 拆分以控制单文件行数）。

use crate::app::state::CdPanel;
use crate::ui::text;
use crate::ui::widgets::command_panel::CommandItem;

/// 构造 `/cd` 面板渲染条目：有匹配时列出候选（原项目带 `Project` 标签，渲染层自动加 `[...]`），
/// 无匹配时返回单行空态或手敲路径提示占位。
pub(super) fn items<'a>(panel: &'a CdPanel) -> Vec<CommandItem<'a>> {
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
        .map(|entry| CommandItem::Inline {
            label: entry.display.as_str(),
            preview: "",
            tag: if entry.is_project {
                text::LX_CD_TAG_PROJECT
            } else {
                ""
            },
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

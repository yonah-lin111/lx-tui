//! `/hooks` 两级斜杠面板条目与标签生成（从 `slash.rs` 拆分以控制单文件行数）。

use unicode_width::UnicodeWidthStr;

use crate::app::state::{HooksPanel, HooksPanelStage};
use crate::chat::hooks::matcher::is_exact_tool_pattern;
use crate::config::hooks::{HookEventName, HookSource, HookTrustStatus};
use crate::ui::text;
use crate::ui::widgets::command_panel::CommandItem;

const TOOL_META_PREFIX: &str = "tools: ";
const TOOL_META_MAX_WIDTH: usize = 36;

pub(super) fn items<'a>(
    panel: &'a HooksPanel,
    extra_labels: &'a [String],
    extra_previews: &'a [String],
    extra_tags: &'a [String],
) -> Vec<CommandItem<'a>> {
    match panel.stage {
        HooksPanelStage::Events => panel
            .event_rows
            .iter()
            .enumerate()
            .map(|(idx, row)| CommandItem::Inline {
                label: row.event.pascal_name(),
                preview: extra_previews.get(idx).map_or("", String::as_str),
                tag: extra_tags.get(idx).map_or("0", String::as_str),
            })
            .collect(),
        HooksPanelStage::Handlers(_) => {
            if panel.handler_indices.is_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_HOOK_PANEL_EMPTY_HANDLERS,
                    preview: "",
                    tag: "",
                }];
            }
            panel
                .visible_handlers()
                .into_iter()
                .enumerate()
                .map(|(idx, _entry)| CommandItem::Inline {
                    label: extra_labels.get(idx).map_or("", String::as_str),
                    preview: extra_previews.get(idx).map_or("", String::as_str),
                    tag: extra_tags.get(idx).map_or("", String::as_str),
                })
                .collect()
        }
    }
}

pub(super) fn extras(panel: &HooksPanel) -> (Vec<String>, Vec<String>, Vec<String>) {
    match panel.stage {
        HooksPanelStage::Events => {
            let mut previews = Vec::with_capacity(panel.event_rows.len());
            let mut tags = Vec::with_capacity(panel.event_rows.len());
            for (idx, row) in panel.event_rows.iter().enumerate() {
                let mut preview = if row.review_needed > 0 {
                    format!(
                        "{} active · {} review needed",
                        row.active, row.review_needed
                    )
                } else if row.total > 0 {
                    format!("{} active", row.active)
                } else {
                    String::new()
                };
                if idx == 0 && !panel.warnings.is_empty() {
                    let warn_label = if panel.warnings.len() == 1 {
                        "1 config warning".to_string()
                    } else {
                        format!("{} config warnings", panel.warnings.len())
                    };
                    if preview.is_empty() {
                        preview = warn_label;
                    } else {
                        preview = format!("{preview} · {warn_label}");
                    }
                }
                previews.push(preview);
                tags.push(row.total.to_string());
            }
            (Vec::new(), previews, tags)
        }
        HooksPanelStage::Handlers(_) => {
            let handlers = panel.visible_handlers();
            let mut labels = Vec::with_capacity(handlers.len());
            let mut previews = Vec::with_capacity(handlers.len());
            let mut tags = Vec::with_capacity(handlers.len());
            for entry in handlers {
                let badge = if entry.source == HookSource::Repo
                    && entry.trust_status != HookTrustStatus::Trusted
                {
                    "[!]"
                } else if entry.enabled {
                    "[x]"
                } else {
                    "[ ]"
                };
                labels.push(format!("{badge} {}", entry.summary));
                let mut meta = Vec::new();
                if let Some(label) = format_matcher_meta(entry.event_name, entry.matcher.as_deref())
                {
                    meta.push(label);
                }
                meta.push(entry.handler_type.clone());
                meta.push(format!("{}s", entry.timeout_sec));
                if entry.is_async {
                    meta.push("async".to_string());
                }
                previews.push(meta.join(" · "));
                let tag = match (entry.source, entry.trust_status) {
                    (HookSource::Repo, HookTrustStatus::Untrusted) => "repo · new",
                    (HookSource::Repo, HookTrustStatus::Modified) => "repo · modified",
                    (HookSource::Repo, HookTrustStatus::Trusted) => "repo",
                    (HookSource::ProjectLocal, _) => "project",
                    (HookSource::User, _) => "user",
                };
                tags.push(tag.to_string());
            }
            (labels, previews, tags)
        }
    }
}

fn is_tool_matcher_event(event: HookEventName) -> bool {
    matches!(
        event,
        HookEventName::PreToolUse | HookEventName::PostToolUse | HookEventName::PermissionRequest
    )
}

fn format_matcher_meta(event: HookEventName, matcher: Option<&str>) -> Option<String> {
    if !is_tool_matcher_event(event) {
        return matcher.map(|m| format!("matcher: {m}"));
    }
    let Some(trimmed) = matcher.map(str::trim).filter(|s| !s.is_empty()) else {
        return Some("tools: *".to_string());
    };
    if trimmed == "*" {
        return Some("tools: *".to_string());
    }
    if is_exact_tool_pattern(trimmed) {
        let parts: Vec<&str> = trimmed
            .split('|')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            return Some("tools: *".to_string());
        }
        let mut shown = Vec::new();
        let mut total_width = TOOL_META_PREFIX.width();
        for (idx, part) in parts.iter().enumerate() {
            let part_width = part.width();
            let extra = if idx == 0 { part_width } else { 2 + part_width };
            let remaining_after = parts.len().saturating_sub(idx + 1);
            let suffix_width = if remaining_after > 0 {
                format!(", +{remaining_after}").width()
            } else {
                0
            };
            if idx > 0
                && (shown.len() >= 3 || total_width + extra + suffix_width > TOOL_META_MAX_WIDTH)
            {
                let remaining = parts.len() - shown.len();
                return Some(format!(
                    "{TOOL_META_PREFIX}{}, +{remaining}",
                    shown.join(", ")
                ));
            }
            shown.push(*part);
            total_width += extra;
        }
        return Some(format!("{TOOL_META_PREFIX}{}", shown.join(", ")));
    }
    Some(format!("tools: {trimmed}"))
}

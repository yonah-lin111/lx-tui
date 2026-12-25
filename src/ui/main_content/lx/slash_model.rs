//! `/model` 与 `/agent` 分组面板适配器：统一可见行模型、分组头渲染样式与双向索引映射。

use ratatui::style::Style;

use crate::app::state::{ModelPicker, ModelPickerStage, OpenClawAgentPanel};
use crate::ui::widgets::command_panel::CommandItem;
use crate::ui::{style, text};

/// `/model` 面板鼠标左键命中结果：区分点击右侧星标列与点击条目主体。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelHit {
    ToggleFavorite(usize),
    SelectModel(usize),
}

/// 分组面板通用可见行模型（含不可选分组头与 `filtered` 双向映射）。
pub(super) struct GroupedPanelModel {
    pub labels: Vec<String>,
    pub previews: Vec<String>,
    pub tags: Vec<String>,
    pub disabled: Vec<bool>,
    /// 可选的模型收藏星标状态：`Some(is_favorite)` 时按 `CommandItem::ModelRow` 渲染右侧星标列。
    pub favorites: Vec<Option<bool>>,
    /// 可见行下标 -> `filtered` 下标（分组头为 `None`，点击/悬停返回 `None`）。
    pub vis_to_filtered: Vec<Option<usize>>,
    /// `filtered` 下标 -> 可见行下标（供 `active` / `current` / `window` 换算）。
    pub filtered_to_vis: Vec<usize>,
    /// 分组头自定义主文案样式；`None` 时走默认 `style::muted()`。
    pub header_style: Option<Style>,
    /// 是否在首项高亮（无显式视口）时锚定第 0 行，防止顶部 `Favorites`/`Recent` 标题滚出视口。
    pub pin_first_header: bool,
}

impl GroupedPanelModel {
    /// 将分组可见行转为借用其切片的 `CommandItem` 列表。
    pub(super) fn items(&self) -> Vec<CommandItem<'_>> {
        (0..self.labels.len())
            .map(|idx| {
                let label = self.labels.get(idx).map_or("", String::as_str);
                let preview = self.previews.get(idx).map_or("", String::as_str);
                if let Some(Some(is_favorite)) = self.favorites.get(idx) {
                    CommandItem::ModelRow {
                        label,
                        preview,
                        show_favorite_slot: true,
                        is_favorite: *is_favorite,
                    }
                } else {
                    CommandItem::Inline {
                        label,
                        preview,
                        tag: self.tags.get(idx).map_or("", String::as_str),
                    }
                }
            })
            .collect()
    }

    /// 把 `filtered` 视口锚点换算为可见行锚点。
    ///
    /// 无显式视口时，若 `pin_first_header` 开启且锚定首项，返回第 0 行保住顶部 `Recent` 标题；
    /// 其余情况按 `filtered_to_vis` 换算（`command_panel::window_start` 自锚点向上回溯预算，
    /// 也会自动把紧贴其上的分组头纳入可见窗口）。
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

    /// 把显式视口 `filtered` 下标换算为可见行起点；若该项是某分组首项，回退 1 行保留紧贴其上的分组头。
    pub(super) fn viewport_to_vis(&self, vp: usize) -> usize {
        let vis = self.filtered_to_vis.get(vp).copied().unwrap_or(0);
        if vis > 0 && self.vis_to_filtered.get(vis - 1) == Some(&None) {
            vis - 1
        } else {
            vis
        }
    }

    /// 把可见行首项索引换算回首个非分组头的 `filtered` 下标。
    pub(super) fn first_filtered_from(&self, vis_start: usize) -> usize {
        self.vis_to_filtered
            .get(vis_start..)
            .and_then(|slice| slice.iter().flatten().copied().next())
            .unwrap_or(0)
    }
}

/// 当 `/model` 处于无过滤且存在可用收藏或最近模型的状态时，构建带分组头的渲染模型；否则返回 `None`。
pub(super) fn build_model_panel_model(
    picker: &ModelPicker,
    show_favorite_slot: bool,
) -> Option<GroupedPanelModel> {
    if !picker.has_recent_sections() || picker.filtered.is_empty() {
        return None;
    }
    let fav_count = picker.favorites.len().min(picker.filtered.len());
    let recent_end = fav_count
        .saturating_add(picker.recent.len())
        .min(picker.filtered.len());
    let has_favorites = fav_count > 0;
    let has_recent = recent_end > fav_count;
    let has_rest = picker.filtered.len() > recent_end;
    let extra_headers =
        usize::from(has_favorites) + usize::from(has_recent) + usize::from(has_rest);
    let cap = picker.filtered.len().saturating_add(extra_headers);

    let mut labels = Vec::with_capacity(cap);
    let mut previews = Vec::with_capacity(cap);
    let mut tags = Vec::with_capacity(cap);
    let mut disabled = Vec::with_capacity(cap);
    let mut favorites = Vec::with_capacity(cap);
    let mut vis_to_filtered = Vec::with_capacity(cap);
    let mut filtered_to_vis = Vec::with_capacity(picker.filtered.len());

    if has_favorites {
        labels.push(text::chat::LX_MODEL_SECTION_FAVORITES.to_string());
        previews.push(String::new());
        tags.push(String::new());
        disabled.push(true);
        favorites.push(None);
        vis_to_filtered.push(None);

        push_model_candidates(
            picker,
            0..fav_count,
            show_favorite_slot,
            &mut labels,
            &mut previews,
            &mut tags,
            &mut disabled,
            &mut favorites,
            &mut vis_to_filtered,
            &mut filtered_to_vis,
        );
    }

    if has_recent {
        labels.push(text::chat::LX_MODEL_SECTION_RECENT.to_string());
        previews.push(String::new());
        tags.push(String::new());
        disabled.push(true);
        favorites.push(None);
        vis_to_filtered.push(None);

        push_model_candidates(
            picker,
            fav_count..recent_end,
            show_favorite_slot,
            &mut labels,
            &mut previews,
            &mut tags,
            &mut disabled,
            &mut favorites,
            &mut vis_to_filtered,
            &mut filtered_to_vis,
        );
    }

    if has_rest {
        labels.push(text::chat::LX_MODEL_SECTION_ALL.to_string());
        previews.push(String::new());
        tags.push(String::new());
        disabled.push(true);
        favorites.push(None);
        vis_to_filtered.push(None);

        push_model_candidates(
            picker,
            recent_end..picker.filtered.len(),
            show_favorite_slot,
            &mut labels,
            &mut previews,
            &mut tags,
            &mut disabled,
            &mut favorites,
            &mut vis_to_filtered,
            &mut filtered_to_vis,
        );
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

/// 把 `picker.filtered[range]` 中的模型候选题逐行写入可见列表，并记录双向映射。
#[allow(clippy::too_many_arguments)]
fn push_model_candidates(
    picker: &ModelPicker,
    range: std::ops::Range<usize>,
    show_favorite_slot: bool,
    labels: &mut Vec<String>,
    previews: &mut Vec<String>,
    tags: &mut Vec<String>,
    disabled: &mut Vec<bool>,
    favorites: &mut Vec<Option<bool>>,
    vis_to_filtered: &mut Vec<Option<usize>>,
    filtered_to_vis: &mut Vec<usize>,
) {
    for filtered_idx in range {
        let Some(&cand_idx) = picker.filtered.get(filtered_idx) else {
            filtered_to_vis.push(0);
            continue;
        };
        let Some(candidate) = picker.candidates.get(cand_idx) else {
            filtered_to_vis.push(0);
            continue;
        };
        let vis_idx = vis_to_filtered.len();
        labels.push(candidate.model_name.clone());
        previews.push(candidate.provider_name.clone());
        tags.push(String::new());
        disabled.push(false);
        favorites.push(show_favorite_slot.then(|| picker.is_favorite(cand_idx)));
        vis_to_filtered.push(Some(filtered_idx));
        filtered_to_vis.push(vis_idx);
    }
}

/// 产出 `/model` 面板条目（空态、无命中、分组态与扁平态同源）。
pub(super) fn model_items<'a>(
    picker: &'a ModelPicker,
    grouped: Option<&'a GroupedPanelModel>,
    show_favorite_slot: bool,
) -> Vec<CommandItem<'a>> {
    if picker.stage_len() == 0 {
        return vec![CommandItem::Inline {
            label: text::LX_CHAT_NO_MODEL,
            preview: "",
            tag: "",
        }];
    }
    if picker.is_filter_empty() {
        return vec![CommandItem::Inline {
            label: text::LX_SLASH_NO_MATCHES,
            preview: "",
            tag: "",
        }];
    }
    if let Some(model) = grouped {
        return model.items();
    }
    picker
        .filtered
        .iter()
        .filter_map(|index| match &picker.stage {
            ModelPickerStage::Models => picker.candidates.get(*index).map(|candidate| {
                if show_favorite_slot {
                    CommandItem::ModelRow {
                        label: candidate.model_name.as_str(),
                        preview: candidate.provider_name.as_str(),
                        show_favorite_slot: true,
                        is_favorite: picker.is_favorite(*index),
                    }
                } else {
                    CommandItem::Inline {
                        label: candidate.model_name.as_str(),
                        preview: candidate.provider_name.as_str(),
                        tag: "",
                    }
                }
            }),
            ModelPickerStage::Variants { variants, .. } => {
                variants.get(*index).map(|variant| CommandItem::Inline {
                    label: variant.as_str(),
                    preview: "",
                    tag: "",
                })
            }
        })
        .collect()
}

/// 构建 OpenClaw `/agent` 分组面板可见行模型（按 gateway 分组，沿用默认暗灰分组头）。
pub(super) fn build_agent_panel_model(panel: &OpenClawAgentPanel) -> GroupedPanelModel {
    let mut labels = Vec::new();
    let mut previews = Vec::new();
    let mut tags = Vec::new();
    let mut disabled = Vec::new();
    let mut vis_to_filtered = Vec::new();
    let mut filtered_to_vis = Vec::with_capacity(panel.filtered.len());
    let mut last_gateway: Option<&str> = None;

    for (filtered_idx, &entry_idx) in panel.filtered.iter().enumerate() {
        let Some(entry) = panel.all_entries.get(entry_idx) else {
            filtered_to_vis.push(0);
            continue;
        };
        if last_gateway != Some(entry.gateway_id.as_str()) {
            last_gateway = Some(entry.gateway_id.as_str());
            labels.push(text::openclaw_agent_group_header(&entry.gateway_name));
            previews.push(String::new());
            tags.push(String::new());
            disabled.push(true);
            vis_to_filtered.push(None);
        }

        let is_current = panel.current.as_ref().is_some_and(|(gw_id, agent_id)| {
            *gw_id == entry.gateway_id
                && (entry.agent.id == *agent_id || entry.agent.name == *agent_id)
        });
        let dot = if is_current {
            text::OPENCLAW_DOT_CONNECTED
        } else {
            text::OPENCLAW_DOT_OFFLINE
        };
        let name = if entry.agent.name.trim().is_empty() {
            entry.agent.id.as_str()
        } else {
            entry.agent.name.as_str()
        };
        labels.push(format!("{dot} {name}"));
        let model = entry
            .agent
            .model
            .as_deref()
            .filter(|m| !m.trim().is_empty());
        let preview = match (entry.agent.id != name, model) {
            (true, Some(m)) => format!("{} · {m}", entry.agent.id),
            (true, None) => entry.agent.id.clone(),
            (false, Some(m)) => m.to_string(),
            (false, None) => String::new(),
        };
        previews.push(preview);
        let tag = if is_current {
            text::OPENCLAW_AGENT_ACTIVE_TAG.to_string()
        } else if entry.agent.is_default {
            text::SLASH_TAG_DEFAULT.to_string()
        } else {
            String::new()
        };
        tags.push(tag);
        disabled.push(false);
        let vis_idx = vis_to_filtered.len();
        vis_to_filtered.push(Some(filtered_idx));
        filtered_to_vis.push(vis_idx);
    }

    GroupedPanelModel {
        labels,
        previews,
        tags,
        disabled,
        favorites: Vec::new(),
        vis_to_filtered,
        filtered_to_vis,
        header_style: None,
        pin_first_header: false,
    }
}

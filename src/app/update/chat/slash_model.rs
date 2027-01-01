//! `/model` 变体解析、模型切换提交与偏好持久化（从 `slash.rs` 拆分）。

use crate::app::state::lx::slash::{ModelPicker, ModelPickerStage, SlashPanel};
use crate::app::state::{AppState, LxEntry, ModelsSnapshot, PendingModelSwitch, PendingTurnAction};
use crate::config::ai::ModelSelection;
use crate::db::chat::ModelSnapshot;
use crate::tiling::PaneId;

use super::refresh_all_lx_status;

/// 格式化模型展示名（含思考等级后缀，如 `Claude Sonnet 4 (high)`）。
pub(crate) fn format_selection_label(
    models: &ModelsSnapshot,
    selection: &ModelSelection,
) -> String {
    let name = models.model_display_name(&selection.provider, &selection.model);
    match selection.variant.as_deref().filter(|v| !v.is_empty()) {
        Some(variant) => format!("{name} ({variant})"),
        None => name,
    }
}

/// 立即把 `normalized` 提交到窗格状态、时间线卡片与持久化队列。
fn commit_model_switch_now(
    state: &mut AppState,
    pane: PaneId,
    models: &ModelsSnapshot,
    normalized: &ModelSelection,
    from_override: Option<Option<ModelSelection>>,
) {
    let workspace = state.chat_session_key_for_pane(pane);
    let pane_cwd = state.workspace_cwd_for_pane(pane);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        let previous = from_override.unwrap_or_else(|| {
            target.lx.chat.effective_selection(models).or_else(|| {
                target
                    .lx
                    .chat
                    .selection
                    .as_ref()
                    .map(|sel| models.normalize_selection(sel.clone()))
            })
        });
        target.lx.slash = None;
        target
            .lx
            .pending_actions
            .retain(|action| !matches!(action, PendingTurnAction::Model(_)));
        target.lx.chat.selection = Some(normalized.clone());
        target.lx.chat.input_tokens_reset();

        if let Some(session_id) = target.lx.chat.session_id.clone() {
            let model_snapshot = ModelSnapshot {
                provider: normalized.provider.clone(),
                model: normalized.model.clone(),
                variant: normalized.variant.clone(),
            };
            let has_messages = !target.lx.chat.messages.is_empty();
            let changed = previous.as_ref() != Some(normalized);
            let commit = if has_messages && changed {
                let from_snapshot = previous.as_ref().map(|prev| ModelSnapshot {
                    provider: prev.provider.clone(),
                    model: prev.model.clone(),
                    variant: prev.variant.clone(),
                });
                let from_label = previous
                    .as_ref()
                    .map(|prev| format_selection_label(models, prev));
                let to_label = models.model_display_name(&normalized.provider, &normalized.model);
                let supports_image_input =
                    crate::app::state::FrozenModel::resolve(models, normalized)
                        .is_some_and(|frozen| frozen.supports_image_input);
                let to_identity = crate::chat::agent::ModelIdentity {
                    display_name: to_label.clone(),
                    provider_id: normalized.provider.clone(),
                    model_id: normalized.model.clone(),
                    variant: normalized.variant.clone(),
                    supports_image_input,
                };
                let updated_sources = crate::chat::agent::compute_updated_sources(
                    from_snapshot.as_ref(),
                    &model_snapshot,
                    false,
                );
                let injected_prompt = crate::chat::agent::render_model_switch_update(
                    from_label.as_deref(),
                    &to_identity,
                    &updated_sources,
                    &[],
                );
                let next_seq = next_pane_sequence(&target.lx);
                target
                    .lx
                    .model_switch
                    .switches
                    .push(crate::app::state::ModelSwitchNoticeView {
                        id: crate::db::new_external_id("msw"),
                        sequence: next_seq,
                        after_user_sequence: None,
                        from_provider: from_snapshot.as_ref().map(|s| s.provider.clone()),
                        from_model: from_snapshot.as_ref().map(|s| s.model.clone()),
                        from_variant: from_snapshot.as_ref().and_then(|s| s.variant.clone()),
                        to_provider: model_snapshot.provider.clone(),
                        to_model: model_snapshot.model.clone(),
                        to_variant: model_snapshot.variant.clone(),
                        from_label: from_label.clone(),
                        to_label: to_label.clone(),
                        updated_sources: updated_sources.clone(),
                        injected_prompt: injected_prompt.clone(),
                        created_at_ms: crate::db::now_ms(),
                    });
                Some(crate::db::chat::ModelSwitchCommit {
                    session_id: session_id.clone(),
                    model: model_snapshot.clone(),
                    from_label,
                    to_label,
                    updated_sources,
                    injected_prompt,
                    cwd: pane_cwd,
                    to_identity,
                })
            } else {
                None
            };
            if let Some(workspace) = workspace {
                state
                    .effects
                    .push(crate::app::effects::Effect::SetChatSessionModel {
                        workspace,
                        session_id,
                        model: model_snapshot,
                        commit,
                    });
            }
        }
    }
}

/// 轮次回到 Idle 时一次性提交一条待生效的模型切换（由 `pending_actions::flush_pending_actions` 调用）。
pub(crate) fn commit_pending_model_switch(
    state: &mut AppState,
    pane: PaneId,
    pending: PendingModelSwitch,
) -> bool {
    if state
        .pane_anywhere(pane)
        .is_none_or(|target| target.lx.chat.session_id.is_none())
    {
        return false;
    }
    let models = state.models.clone();
    let normalized = models.normalize_selection(pending.to_selection);
    let from_selection = pending
        .from_selection
        .map(|sel| models.normalize_selection(sel));
    commit_model_switch_now(state, pane, &models, &normalized, Some(from_selection));
    persist_default_model(state, &normalized);
    super::remember_workspace_model(state, pane, &normalized);
    super::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// 模型默认 variant 在候选中的索引（缺失或不在列表则 0）。
pub(super) fn default_variant_index_for_pane(
    state: &AppState,
    pane: PaneId,
    selection: &ModelSelection,
    variants: &[String],
) -> usize {
    if let Some(idx) = current_variant_index_for_pane(state, pane, selection, variants) {
        return idx;
    }
    0
}

pub(super) fn current_variant_index_for_pane(
    state: &AppState,
    pane: PaneId,
    selection: &ModelSelection,
    variants: &[String],
) -> Option<usize> {
    if let Some(target) = state
        .pane_anywhere(pane)
        .filter(|target| target.lx.entry == LxEntry::AiWeb)
    {
        let site = crate::app::state::AiWebSite::from_label(&selection.provider)
            .unwrap_or(target.lx.ai_web_site);
        let current = match site {
            crate::app::state::AiWebSite::Gemini => target.lx.ai_web_config.gemini_thinking.id(),
            crate::app::state::AiWebSite::Deepseek => {
                target.lx.ai_web_config.deepseek_thinking.id()
            }
            // Grok 没有第二级思考档位，选中模型即完成。
            crate::app::state::AiWebSite::Grok => return None,
        };
        return variants.iter().position(|item| item == current);
    }
    if let Some(pending_variant) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.pending_model_switch())
        .filter(|pending| {
            pending.to_selection.provider == selection.provider
                && pending.to_selection.model == selection.model
        })
        .and_then(|pending| pending.to_selection.variant.as_deref())
        && let Some(idx) = variants.iter().position(|item| item == pending_variant)
    {
        return Some(idx);
    }
    state
        .models
        .settings
        .providers
        .get(&selection.provider)
        .and_then(|provider| provider.models.get(&selection.model))
        .and_then(|model| model.variant.clone())
        .and_then(|variant| variants.iter().position(|item| *item == variant))
}

/// 选择完成后写入窗格选择；已保存 session 同步 DB 三列与切换时间线；并写回配置默认（下次启动沿用）。
pub(crate) fn finish_model_selection(
    state: &mut AppState,
    pane: PaneId,
    selection: ModelSelection,
) {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == LxEntry::Automation)
    {
        super::openclaw::finish_openclaw_model_selection(state, pane, selection);
        return;
    }
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == LxEntry::AiWeb)
    {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            let site = crate::app::state::AiWebSite::from_label(&selection.provider)
                .unwrap_or(target.lx.ai_web_site);
            match site {
                crate::app::state::AiWebSite::Gemini => {
                    if let Some(model) =
                        crate::app::state::GeminiWebModel::from_id(&selection.model)
                    {
                        target.lx.ai_web_config.gemini_model = model;
                    }
                    if let Some(level) = selection
                        .variant
                        .as_deref()
                        .and_then(crate::app::state::GeminiThinkingLevel::from_id)
                    {
                        target.lx.ai_web_config.gemini_thinking = level;
                    }
                }
                crate::app::state::AiWebSite::Deepseek => {
                    if let Some(mode) = selection
                        .variant
                        .as_deref()
                        .and_then(crate::app::state::DeepseekThinkingMode::from_id)
                    {
                        target.lx.ai_web_config.deepseek_thinking = mode;
                    }
                }
                crate::app::state::AiWebSite::Grok => {
                    if let Some(model) = crate::app::state::GrokWebModel::from_id(&selection.model)
                    {
                        target.lx.ai_web_config.grok_model = model;
                    }
                }
            }
        }
        super::refresh_lx_status(state, pane);
        return;
    }
    let models = state.models.clone();
    let normalized = models.normalize_selection(selection.clone());
    if super::pending_actions::should_defer_session_action(state, pane) {
        super::pending_actions::queue_model(state, pane, &models, &normalized);
        super::refresh_lx_status(state, pane);
        crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
        return;
    }
    commit_model_switch_now(state, pane, &models, &normalized, None);
    persist_default_model(state, &normalized);
    super::remember_workspace_model(state, pane, &normalized);
    super::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
}

pub(crate) fn next_pane_sequence(lx: &crate::app::state::Lx) -> i64 {
    let max_msg = lx
        .chat
        .messages
        .iter()
        .enumerate()
        .map(|(idx, m)| m.sequence.max(idx as i64))
        .max();
    let max_notice = lx.chat.notices.iter().map(|n| n.sequence).max();
    let max_compact = lx.compact.checkpoints.iter().map(|c| c.sequence).max();
    let max_switch = lx.model_switch.switches.iter().map(|s| s.sequence).max();
    let max_perm_switch = lx
        .permission_switch
        .switches
        .iter()
        .map(|s| s.sequence)
        .max();
    let max_cwd_switch = lx.cwd_switch.switches.iter().map(|s| s.sequence).max();
    [
        max_msg,
        max_notice,
        max_compact,
        max_switch,
        max_perm_switch,
        max_cwd_switch,
    ]
    .into_iter()
    .flatten()
    .max()
    .map_or(0, |max| max.saturating_add(1))
}

/// 模型的 variants 键列表。
pub(super) fn variant_keys_for_pane(
    state: &AppState,
    pane: PaneId,
    selection: &ModelSelection,
) -> Vec<String> {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == LxEntry::Automation)
    {
        return Vec::new();
    }
    if let Some(target) = state
        .pane_anywhere(pane)
        .filter(|target| target.lx.entry == LxEntry::AiWeb)
    {
        let site = crate::app::state::AiWebSite::from_label(&selection.provider)
            .unwrap_or(target.lx.ai_web_site);
        return match site {
            crate::app::state::AiWebSite::Gemini => crate::app::state::GeminiThinkingLevel::ALL
                .into_iter()
                .map(|level| level.id().to_string())
                .collect(),
            crate::app::state::AiWebSite::Deepseek => crate::app::state::DeepseekThinkingMode::ALL
                .into_iter()
                .map(|mode| mode.id().to_string())
                .collect(),
            crate::app::state::AiWebSite::Grok => Vec::new(),
        };
    }
    state
        .models
        .settings
        .providers
        .get(&selection.provider)
        .and_then(|provider| provider.models.get(&selection.model))
        .map(|model| super::thinking::ordered_variant_keys(model.variants.keys().cloned()))
        .unwrap_or_default()
}

/// 设置页模型配置保存后更新快照（在途请求继续持有旧快照到结束）。
pub fn apply_models_changed(
    state: &mut AppState,
    settings: &crate::config::ai::AiSettings,
) -> bool {
    let changed = state.models.settings != *settings;
    state.models.settings = settings.clone();
    let mut cleaned = false;
    if !state.models.settings.recap_enabled {
        cleaned |= state.recap_due_at.take().is_some();
        for pane in state.all_pane_ids() {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && target
                    .lx
                    .recap
                    .pending
                    .as_ref()
                    .is_some_and(|pending| !pending.manual)
            {
                cleaned |= target.lx.recap.cancel_pending();
            }
        }
    }
    if changed {
        for pane in state.all_pane_ids() {
            let current = state
                .pane_anywhere(pane)
                .filter(|target| target.lx.entry.uses_local_chat())
                .and_then(|target| {
                    target
                        .lx
                        .pending_model_switch()
                        .map(|p| p.to_selection.clone())
                        .or_else(|| target.lx.chat.effective_selection(&state.models))
                });
            if let Some(target) = state.pane_mut_anywhere(pane)
                && target.lx.entry.uses_local_chat()
                && let Some(SlashPanel::Model(picker)) = target.lx.slash.as_mut()
            {
                cleaned |= picker.sync_models(settings, current.as_ref());
            }
        }
    }
    if changed || cleaned {
        refresh_all_lx_status(state);
    }
    changed || cleaned
}

/// 把窗格当前选择的模型写回 `ai.json`：`defaultModel` + `recentModels` 一次落盘。
pub fn persist_default_model(state: &mut AppState, selection: &ModelSelection) -> bool {
    let Some(selection) = state.models.validated_selection(Some(selection)) else {
        return false;
    };
    let mut changed = false;
    if state.models.settings.default_model.as_ref() != Some(&selection) {
        state.models.settings.default_model = Some(selection.clone());
        changed = true;
    }
    changed |= state.models.remember_model(&selection);
    if !changed {
        return false;
    }
    state
        .effects
        .push(crate::app::effects::Effect::SaveModelChoice {
            default_model: Some(selection),
            recent: Some(state.models.settings.recent_models.clone()),
            favorites: None,
        });
    super::refresh_fallback_lx_status(state);
    true
}

/// 记录一次实际使用的模型（发送/恢复会话）；不改 `defaultModel`。
pub fn remember_model_used(state: &mut AppState, selection: &ModelSelection) {
    let Some(selection) = state.models.validated_selection(Some(selection)) else {
        return;
    };
    if !state.models.remember_model(&selection) {
        return;
    }
    state
        .effects
        .push(crate::app::effects::Effect::SaveModelChoice {
            default_model: None,
            recent: Some(state.models.settings.recent_models.clone()),
            favorites: None,
        });
    super::refresh_fallback_lx_status(state);
}

/// 原地切换 `/model` 面板当前高亮模型的收藏状态（仅本地会话第一级，不关闭面板）。
pub fn toggle_model_picker_favorite(state: &mut AppState, pane: PaneId) -> bool {
    let active_idx = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()) {
        Some(SlashPanel::Model(picker)) => picker.window.active,
        _ => return false,
    };
    toggle_model_picker_favorite_at(state, pane, active_idx)
}

/// 按过滤视图下标原地切换 `/model` 候选的收藏状态（供 `^F` 与点击星标列共用）。
pub fn toggle_model_picker_favorite_at(
    state: &mut AppState,
    pane: PaneId,
    filtered_index: usize,
) -> bool {
    let selection = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        if !matches!(
            target.lx.entry,
            crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
        ) {
            return false;
        }
        let Some(SlashPanel::Model(picker)) = target.lx.slash.as_ref() else {
            return false;
        };
        if !matches!(picker.stage, ModelPickerStage::Models) {
            return false;
        }
        let Some(&cand_idx) = picker.filtered.get(filtered_index) else {
            return false;
        };
        let Some(candidate) = picker.candidates.get(cand_idx) else {
            return false;
        };
        candidate.selection.clone()
    };

    state.models.toggle_favorite(&selection);
    let favorites_snapshot = state.models.settings.favorite_models.clone();
    state
        .effects
        .push(crate::app::effects::Effect::SaveModelChoice {
            default_model: None,
            recent: None,
            favorites: Some(favorites_snapshot),
        });

    let settings = state.models.settings.clone();
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(SlashPanel::Model(picker)) = target.lx.slash.as_mut()
    {
        let had_viewport = picker.window.viewport;
        picker.favorites = ModelPicker::resolve_favorite_indices(&picker.candidates, &settings);
        picker.recent = ModelPicker::resolve_recent_indices(&picker.candidates, &settings);
        let query = picker.filter.clone();
        picker.refilter(&query);
        if let Some(new_active) = picker.filtered.iter().position(|&cand_idx| {
            picker.candidates.get(cand_idx).is_some_and(|c| {
                c.selection.provider == selection.provider && c.selection.model == selection.model
            })
        }) {
            picker.window.active = new_active;
            picker.window.anchor = new_active;
            picker.window.viewport = had_viewport;
        }
    }
    true
}

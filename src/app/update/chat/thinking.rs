//! `lx` 窗格 `Ctrl+T` 循环切换当前模型的思考档位，以及思考档位语义排序。

use crate::app::state::{AiWebSite, AppState, Lx, LxEntry, PaneView};
use crate::config::ai::ModelSelection;
use crate::tiling::PaneId;
use crate::ui::text;

use super::slash::{finish_model_selection, variant_keys_for_pane};

/// 思考档位语义权重：从关闭/最弱递进到最强，未知键按字典序排在末尾。
fn variant_semantic_rank(key: &str) -> u8 {
    match key.to_ascii_lowercase().as_str() {
        "none" | "off" => 0,
        "minimal" => 1,
        "low" => 2,
        "medium" => 3,
        "high" => 4,
        "xhigh" => 5,
        "max" => 6,
        _ => u8::MAX,
    }
}

/// 对模型的 variants 键列表按思考深度语义排序（稳定、去重）。
pub(crate) fn ordered_variant_keys(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut list: Vec<String> = keys.into_iter().collect();
    list.sort_by(|left, right| {
        variant_semantic_rank(left)
            .cmp(&variant_semantic_rank(right))
            .then_with(|| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()))
            .then_with(|| left.cmp(right))
    });
    list.dedup();
    list
}

/// 按 `Ctrl+T` 循环切换当前窗格模型的思考档位（Native 与 AI Web 通用）。
///
/// 不支持思考或当前无可用模型时静默无操作；切换成功复用 `finish_model_selection`。
pub fn cycle_thinking_variant(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx {
        return false;
    }
    let lx = &target.lx;
    if lx.task.is_some()
        || !lx.approvals.is_empty()
        || lx.ask.is_some()
        || lx.rewind.panel.is_some()
        || lx.rewind.selected.is_some()
        || lx.paste_panel().is_some()
        || lx.text_paste_panel().is_some()
        || lx.refer_active()
        || lx.mention_open()
        || lx.mention_visible()
        || lx.slash.is_some()
        || lx.panel.is_some()
    {
        return false;
    }
    let selection = match target.lx.entry {
        LxEntry::AiWeb => ai_web_current_selection(&target.lx),
        LxEntry::Native | LxEntry::Hybrid => target
            .lx
            .model_switch
            .pending
            .as_ref()
            .map(|pending| pending.to_selection.clone())
            .or_else(|| target.lx.chat.effective_selection(&state.models)),
        LxEntry::Automation => return false,
    };
    let Some(selection) = selection else {
        return false;
    };
    let variants = variant_keys_for_pane(state, pane, &selection);
    if variants.is_empty() {
        return false;
    }
    let current_index = selection
        .variant
        .as_deref()
        .and_then(|current| variants.iter().position(|item| item == current));
    let next_index = match current_index {
        Some(idx) => (idx + 1) % variants.len(),
        None => 0,
    };
    let next_variant = variants[next_index].clone();
    if selection.variant.as_deref() == Some(next_variant.as_str()) {
        return false;
    }
    let next_selection = ModelSelection {
        provider: selection.provider,
        model: selection.model,
        variant: Some(next_variant),
    };
    finish_model_selection(state, pane, next_selection);
    true
}

/// 提取 AI Web 窗格当前生效的站内模型与思考档位选择。
fn ai_web_current_selection(lx: &Lx) -> Option<ModelSelection> {
    let provider = text::ai_web_site_label(lx.ai_web_site).to_string();
    match lx.ai_web_site {
        AiWebSite::Gemini => Some(ModelSelection {
            provider,
            model: lx.ai_web_config.gemini_model.id().to_string(),
            variant: Some(lx.ai_web_config.gemini_thinking.id().to_string()),
        }),
        AiWebSite::Deepseek => Some(ModelSelection {
            provider,
            model: text::AI_WEB_SITE_DEEPSEEK.to_string(),
            variant: Some(lx.ai_web_config.deepseek_thinking.id().to_string()),
        }),
        AiWebSite::Grok => None,
    }
}

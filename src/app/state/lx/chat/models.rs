//! 模型配置快照与后台任务模型解析。

use crate::config::ai::{AiSettings, ModelSelection};

use super::FrozenModel;

/// 最近使用模型的保留条数（对齐 opencode `recentModels` 的 10 条上限）。
pub const MODEL_RECENT_LIMIT: usize = 10;

/// 模型配置快照：设置页保存后由事件层更新；发送时冻结成 `FrozenModel`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelsSnapshot {
    /// 解析后的 ai 配置（含全部供应商与模型）。
    pub settings: AiSettings,
}

impl ModelsSnapshot {
    /// 是否存在可发送的有效默认模型（provider 启用、模型存在、有 Key）。
    pub fn default_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.default_model.as_ref())
    }

    /// 是否存在可发送的有效标题模型（provider 启用、模型存在、有 Key）。
    pub fn title_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.title_summary.as_ref())
    }

    /// 是否存在可发送的有效 recap 模型（provider 启用、模型存在、有 Key）。
    pub fn recap_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.recap_summary.as_ref())
    }

    /// 是否存在可发送的有效 compact 模型（provider 启用、模型存在、有 Key）。
    pub fn compact_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.compact_summary.as_ref())
    }

    /// 是否存在可发送的有效 report 模型（provider 启用、模型存在、有 Key）。
    pub fn report_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.report_summary.as_ref())
    }

    /// 无窗格选择时的兜底：`defaultModel` → `recentModels`（最近优先、逐条校验）
    /// → 第一个可用模型。
    pub fn fallback_selection(&self) -> Option<ModelSelection> {
        if let Some(selection) = self.default_selection() {
            return Some(selection);
        }
        if let Some(selection) = self
            .settings
            .recent_models
            .iter()
            .find_map(|selection| self.validated_selection(Some(selection)))
        {
            return Some(selection);
        }
        self.first_available_selection()
    }

    /// 第一个可用模型：已启用 + 有 Key 的供应商下按配置顺序取第一个模型。
    fn first_available_selection(&self) -> Option<ModelSelection> {
        crate::app::state::lx::slash::ModelPicker::candidates(&self.settings)
            .into_iter()
            .next()
            .map(|candidate| candidate.selection)
    }

    /// 记录一次实际使用的模型：同 `provider/model` 去重后移到队首（覆盖最新 variant），
    /// 截断到 [`MODEL_RECENT_LIMIT`] 条。返回是否有变化（无变化不触发落盘）。
    pub fn remember_model(&mut self, selection: &ModelSelection) -> bool {
        let mut next = Vec::with_capacity(MODEL_RECENT_LIMIT);
        next.push(selection.clone());
        for existing in &self.settings.recent_models {
            if existing.provider == selection.provider && existing.model == selection.model {
                continue;
            }
            if next.len() >= MODEL_RECENT_LIMIT {
                break;
            }
            next.push(existing.clone());
        }
        if self.settings.recent_models == next {
            return false;
        }
        self.settings.recent_models = next;
        true
    }

    /// 切换指定模型的收藏状态：按 `(provider, model)` 匹配；已收藏则移除返回 `false`，未收藏则插入头部返回 `true`。
    pub fn toggle_favorite(&mut self, selection: &ModelSelection) -> bool {
        let favs = &mut self.settings.favorite_models;
        if let Some(pos) = favs
            .iter()
            .position(|item| item.provider == selection.provider && item.model == selection.model)
        {
            favs.remove(pos);
            return false;
        }
        favs.insert(0, selection.clone());
        true
    }

    pub(crate) fn validated_selection(
        &self,
        selection: Option<&ModelSelection>,
    ) -> Option<ModelSelection> {
        let selection = selection?;
        let provider = self.settings.providers.get(&selection.provider)?;
        if !self
            .settings
            .enabled_providers
            .contains(&selection.provider)
        {
            return None;
        }
        provider.models.get(&selection.model)?;
        let has_key = provider
            .options
            .api_key
            .as_deref()
            .is_some_and(|key| !key.is_empty());
        if !has_key {
            return None;
        }
        // 失效 variant 不拖垮整个模型：交给 normalize 回落到模型默认等级。
        Some(self.normalize_selection(selection.clone()))
    }

    /// 后台任务模型统一解析链：专用槽位 → `defaultModel` → 会话/窗格兜底选择。
    fn resolve_task_model(
        &self,
        dedicated: Option<ModelSelection>,
        session_fallback: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        for selection in [
            dedicated,
            self.default_selection(),
            self.validated_selection(session_fallback),
        ]
        .into_iter()
        .flatten()
        {
            let normalized = self.normalize_selection(selection);
            if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                return Some(frozen);
            }
        }
        None
    }

    /// 为 Prompt 模板块 `/title` 解析有效模型：优先 `titleSummary`，回退 `defaultModel`。
    pub fn resolve_prompt_title_model(&self) -> Option<FrozenModel> {
        self.resolve_task_model(self.title_selection(), None)
    }

    /// 为 `lx` 新会话自动标题解析有效模型：优先 `titleSummary`，回退 `defaultModel`，再回退会话当前选择。
    pub fn resolve_session_title_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.title_selection(), fallback_selection)
    }

    /// 为 recap 解析有效模型：优先 `recapSummary`，回退 `defaultModel`，再回退会话当前选择。
    pub fn resolve_recap_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.recap_selection(), fallback_selection)
    }

    /// 为 `/compact` 解析有效模型：优先 `compactSummary`，回退 `defaultModel`，再回退会话/窗格选择。
    pub fn resolve_compact_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.compact_selection(), fallback_selection)
    }

    /// 为 `/report` 解析有效模型：优先 `reportSummary`，回退 `defaultModel`，再回退会话/窗格选择。
    pub fn resolve_report_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.report_selection(), fallback_selection)
    }

    /// 该选择对应模型的有效 transport（模型级覆盖优先）。
    pub fn transport_of(&self, selection: &ModelSelection) -> Option<String> {
        let provider = self.settings.providers.get(&selection.provider)?;
        let model = provider.models.get(&selection.model)?;
        Some(
            model
                .transport
                .map(|transport| transport.as_str())
                .unwrap_or_else(|| provider.kind.as_str())
                .to_string(),
        )
    }

    /// 该选择对应模型的 base URL 与 Key。
    pub fn endpoint_of(&self, selection: &ModelSelection) -> Option<(String, String)> {
        let provider = self.settings.providers.get(&selection.provider)?;
        let key = provider
            .options
            .api_key
            .clone()
            .filter(|key| !key.is_empty())?;
        Some((provider.options.base_url.clone(), key))
    }

    /// 该选择对应模型的上下文/输出上限。
    pub fn limits_of(&self, selection: &ModelSelection) -> (Option<u64>, Option<u64>) {
        let Some(model) = self
            .settings
            .providers
            .get(&selection.provider)
            .and_then(|provider| provider.models.get(&selection.model))
        else {
            return (None, None);
        };
        match &model.limit {
            Some(limit) => (Some(limit.context), Some(limit.output)),
            None => (None, None),
        }
    }

    /// 模型展示名：配置里的 `name`，缺失回退模型 id（历史行统计用）。
    pub fn model_display_name(&self, provider_key: &str, model_id: &str) -> String {
        self.settings
            .providers
            .get(provider_key)
            .and_then(|provider| provider.models.get(model_id))
            .map(|model| model.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| model_id.to_string())
    }

    /// 该选择对应模型的思考等级参数对象（variants 的 value）。
    pub fn variant_params_of(&self, selection: &ModelSelection) -> Option<serde_json::Value> {
        let variant = selection.variant.as_ref()?;
        let model = self
            .settings
            .providers
            .get(&selection.provider)?
            .models
            .get(&selection.model)?;
        model.variants.get(variant).cloned()
    }

    /// 规范化选择：显式 `variant` 失效或缺失时回落模型配置里的默认思考等级
    /// （模型 `variant` 字段），使「配了默认等级」的模型开箱即用（如 deepseek 思考）。
    pub fn normalize_selection(&self, mut selection: ModelSelection) -> ModelSelection {
        let Some(model) = self
            .settings
            .providers
            .get(&selection.provider)
            .and_then(|provider| provider.models.get(&selection.model))
        else {
            return selection;
        };
        let valid = selection
            .variant
            .as_ref()
            .is_some_and(|variant| model.variants.contains_key(variant));
        if !valid {
            selection.variant = model.variant.clone();
        }
        selection
    }

    /// 流式空闲超时。
    pub fn idle_timeout_ms(&self) -> u64 {
        self.settings.idle_timeout_ms()
    }

    /// 标题生成语言配置（缺省为 `Auto` 自动跟随用户输入语言）。
    pub fn title_language(&self) -> crate::config::ai::TitleLanguage {
        self.settings.effective_title_language()
    }

    /// 该模型选择是否支持图像输入（严格按 `modalities.input` 含 `"image"` 判定）。
    pub fn supports_image_input_of(&self, selection: &ModelSelection) -> bool {
        self.settings
            .providers
            .get(&selection.provider)
            .and_then(|provider| provider.models.get(&selection.model))
            .is_some_and(crate::config::ai::ModelConfig::supports_image_input)
    }
}

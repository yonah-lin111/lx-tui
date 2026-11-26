//! `@` `External` Tab 的二级模型选择器状态与确认逻辑（从 `mention.rs` 拆分）。

use crate::app::overlay::TextInput;
use crate::app::prompt::MentionTab;
use crate::app::state::lx::slash::PanelWindow;
use crate::chat::hybrid::AcpModelOption;

use super::super::mention::{ExternalModelPickerState, ExternalModelStage};
use super::{ExternalMentionCandidate, ExternalModelAction, ExternalModelConfirm, LxMention};

impl LxMention {
    /// 二级模型选择器是否打开。
    pub fn external_models_open(&self) -> bool {
        self.external_models.is_some()
    }

    /// 过滤后的模型条数。
    pub fn external_model_len(&self) -> usize {
        self.external_models
            .as_ref()
            .map_or(0, ExternalModelPickerState::display_len)
    }

    /// 当前高亮的模型。
    pub fn selected_external_model(&self) -> Option<&AcpModelOption> {
        self.external_models
            .as_ref()
            .and_then(|picker| picker.selected())
    }

    /// 二级模型列表（高亮、视口）供渲染使用。
    pub fn external_model_picker(&self) -> Option<&ExternalModelPickerState> {
        self.external_models.as_ref()
    }

    /// 打开二级模型选择器；无模型或高亮条目不是 External 时返回 false。
    pub fn open_external_models(&mut self) -> bool {
        if self.tab != MentionTab::External {
            return false;
        }
        let candidates = self.filtered_external();
        let Some(candidate) = candidates.get(self.ref_active) else {
            return false;
        };
        let (agent_id, provider, current, options, variants_by_model) = match candidate {
            ExternalMentionCandidate::ActiveRun(run) => {
                let catalog_entry = self
                    .external_catalog
                    .iter()
                    .find(|entry| entry.id.eq_ignore_ascii_case(&run.provider));
                let mut options = run.available_models.clone();
                if options.is_empty()
                    && let Some(entry) = catalog_entry
                {
                    options = entry.available_models.clone();
                }
                let current = run
                    .model
                    .clone()
                    .or_else(|| catalog_entry.and_then(|entry| entry.default_model.clone()));
                if let Some(cur) = current.as_deref() {
                    let base = cur.split_once('#').map_or(cur, |(b, _)| b);
                    if !options
                        .iter()
                        .any(|option| option.value == base || option.value == cur)
                    {
                        options.insert(
                            0,
                            AcpModelOption {
                                value: base.to_string(),
                                name: base.to_string(),
                                description: Some("default".to_string()),
                            },
                        );
                    }
                }
                let variants_by_model = catalog_entry
                    .map(|entry| entry.model_variants.clone())
                    .unwrap_or_default();
                (
                    Some(run.agent_id.clone()),
                    run.provider.clone(),
                    current,
                    options,
                    variants_by_model,
                )
            }
            ExternalMentionCandidate::Catalog(entry) => {
                if !entry.installed {
                    return false;
                }
                let mut options = entry.available_models.clone();
                for run in self
                    .external_runs
                    .iter()
                    .filter(|run| run.provider.eq_ignore_ascii_case(&entry.id))
                {
                    for option in &run.available_models {
                        if !options
                            .iter()
                            .any(|existing| existing.value == option.value)
                        {
                            options.push(option.clone());
                        }
                    }
                }
                if let Some(default_model) = entry.default_model.as_deref() {
                    let base = default_model
                        .split_once('#')
                        .map_or(default_model, |(b, _)| b);
                    if !options
                        .iter()
                        .any(|option| option.value == base || option.value == default_model)
                    {
                        options.insert(
                            0,
                            AcpModelOption {
                                value: base.to_string(),
                                name: base.to_string(),
                                description: Some("default".to_string()),
                            },
                        );
                    }
                }
                (
                    None,
                    entry.id.clone(),
                    entry.default_model.clone(),
                    options,
                    entry.model_variants.clone(),
                )
            }
        };
        let active = current
            .as_deref()
            .and_then(|model| {
                let base = model.split_once('#').map_or(model, |(b, _)| b);
                options
                    .iter()
                    .position(|option| option.value == model || option.value == base)
            })
            .unwrap_or(0);
        self.external_models = Some(ExternalModelPickerState {
            agent_id,
            provider,
            current,
            options,
            variants_by_model,
            stage: ExternalModelStage::Models,
            filter: TextInput::default(),
            window: PanelWindow::new(active),
            saved_models_window: None,
        });
        true
    }

    /// 关闭二级模型选择器：若当前处于思考等级阶段则先退回模型列表（与 `/model` 一致）。
    pub fn close_external_models(&mut self) -> bool {
        if let Some(picker) = self.external_models.as_mut()
            && picker.exit_variants()
        {
            return true;
        }
        self.external_models.take().is_some()
    }

    /// 二级模型面板追加过滤字符；返回是否消费。
    pub fn external_model_insert_char(&mut self, ch: char) -> bool {
        let Some(picker) = self.external_models.as_mut() else {
            return false;
        };
        picker.insert_char(ch);
        true
    }

    /// 二级模型面板删除过滤词末尾字符；返回是否消费。
    pub fn external_model_backspace(&mut self) -> bool {
        let Some(picker) = self.external_models.as_mut() else {
            return false;
        };
        picker.backspace();
        true
    }

    /// 二级模型面板删除光标后字符；返回是否消费。
    pub fn external_model_delete(&mut self) -> bool {
        let Some(picker) = self.external_models.as_mut() else {
            return false;
        };
        picker.delete();
        true
    }

    /// 二级模型面板清空过滤词（`Ctrl+U`）；返回是否消费。
    pub fn external_model_clear_filter(&mut self) -> bool {
        let Some(picker) = self.external_models.as_mut() else {
            return false;
        };
        picker.clear_filter();
        true
    }

    /// 二级模型面板向前删词（`Ctrl+W`）；返回是否消费。
    pub fn external_model_delete_word_backward(&mut self) -> bool {
        let Some(picker) = self.external_models.as_mut() else {
            return false;
        };
        picker.delete_word_backward();
        true
    }

    /// 二级模型面板直接编辑过滤输入框（光标移动/删行尾/删后词等）；思考等级阶段静默消费。
    pub fn external_model_edit_filter(&mut self, f: impl FnOnce(&mut TextInput)) -> bool {
        let Some(picker) = self.external_models.as_mut() else {
            return false;
        };
        if picker.in_variants() {
            return true;
        }
        let prev = picker.filter.text().to_string();
        f(&mut picker.filter);
        if picker.filter.text() != prev {
            picker.reset_window();
        }
        true
    }

    /// 确认二级模型选择：
    /// - 第一级选中配置了思考等级的模型时，转入思考等级阶段并返回 `None`（保持面板打开）；
    /// - 否则返回替换区间、插入引用与后续动作。
    pub fn confirm_external_model(&mut self, text_len: usize) -> Option<ExternalModelConfirm> {
        let trigger = self.trigger.as_ref()?;
        if trigger.from > trigger.to || trigger.to > text_len {
            return None;
        }
        let range = trigger.from..trigger.to;
        let picker = self.external_models.as_mut()?;
        let model_value = match &picker.stage {
            ExternalModelStage::Models => {
                let chosen = picker.selected_model_value()?;
                if let Some(variants) = picker.variants_for(&chosen) {
                    let variants = variants.to_vec();
                    picker.enter_variants(chosen, variants);
                    return None;
                }
                chosen
            }
            ExternalModelStage::Variants { model, .. } => {
                let variant = picker.selected_variant()?;
                format!("{model}#{variant}")
            }
        };
        let (insertion, action, catalog_update) = match &picker.agent_id {
            Some(agent_id) => (
                format!("@[refer-external]({}:{}) ", agent_id, picker.provider),
                Some(ExternalModelAction::SwitchActiveRun {
                    agent_id: agent_id.clone(),
                    model: model_value,
                }),
                None,
            ),
            None => (
                format!("@[refer-external]({}:{}) ", picker.provider, model_value),
                Some(ExternalModelAction::SetCatalogDefault {
                    provider: picker.provider.clone(),
                    model: model_value.clone(),
                }),
                Some((picker.provider.clone(), model_value)),
            ),
        };
        if let Some((provider, model)) = catalog_update
            && let Some(entry) = self
                .external_catalog
                .iter_mut()
                .find(|entry| entry.id.eq_ignore_ascii_case(&provider))
        {
            entry.default_model = Some(model);
            entry.has_configured_default = true;
        }
        self.reset_session();
        self.suppressed = true;
        Some((range, insertion, action))
    }
}

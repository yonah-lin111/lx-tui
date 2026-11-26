//! `@` `External` Tab 的二级模型选择器状态与确认逻辑（从 `mention.rs` 拆分）。

use crate::app::prompt::MentionTab;
use crate::app::state::lx::slash::PanelWindow;
use crate::chat::hybrid::AcpModelOption;

use super::super::mention::ExternalModelPickerState;
use super::{ExternalMentionCandidate, ExternalModelConfirm, LxMention};

impl LxMention {
    /// 二级模型选择器是否打开。
    pub fn external_models_open(&self) -> bool {
        self.external_models.is_some()
    }

    /// 过滤后的模型条数。
    pub fn external_model_len(&self) -> usize {
        self.external_models
            .as_ref()
            .map_or(0, |picker| picker.filtered_indices().len())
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
        let (agent_id, provider, current, options) = match candidate {
            ExternalMentionCandidate::ActiveRun(run) => (
                Some(run.agent_id.clone()),
                run.provider.clone(),
                run.model.clone(),
                run.available_models.clone(),
            ),
            ExternalMentionCandidate::Catalog(entry) => {
                let mut options: Vec<AcpModelOption> = Vec::new();
                for run in self
                    .external_runs
                    .iter()
                    .filter(|run| run.provider == entry.id)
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
                (None, entry.id.clone(), None, options)
            }
        };
        if options.is_empty() {
            return false;
        }
        let active = current
            .as_deref()
            .and_then(|model| options.iter().position(|option| option.value == model))
            .unwrap_or(0);
        self.external_models = Some(ExternalModelPickerState {
            agent_id,
            provider,
            current,
            options,
            filter: String::new(),
            window: PanelWindow::new(active),
        });
        true
    }

    /// 关闭二级模型选择器；返回是否原本打开。
    pub fn close_external_models(&mut self) -> bool {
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

    /// 确认二级模型选择：返回替换区间、插入引用与需要实时切换的实例/模型。
    pub fn confirm_external_model(&mut self, text_len: usize) -> Option<ExternalModelConfirm> {
        let trigger = self.trigger.as_ref()?;
        if trigger.from > trigger.to || trigger.to > text_len {
            return None;
        }
        let picker = self.external_models.as_ref()?;
        let option = picker.selected()?;
        let range = trigger.from..trigger.to;
        let (insertion, switch) = match &picker.agent_id {
            Some(agent_id) => (
                format!("@[refer-external]({}:{}) ", agent_id, picker.provider),
                Some((agent_id.clone(), option.value.clone())),
            ),
            None => (
                format!("@[refer-external]({}:{}) ", picker.provider, option.value),
                None,
            ),
        };
        self.reset_session();
        self.suppressed = true;
        Some((range, insertion, switch))
    }
}

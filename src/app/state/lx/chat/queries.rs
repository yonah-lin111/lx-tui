//! `LxChat` 衍生查询、模型回退与流式消息定位。

use crate::app::state::ModelsSnapshot;
use crate::config::ai::ModelSelection;

use super::{AssistantStepView, ChatMessageView, LxChat, RequestState};

/// 摘要组在 [`LxChat::detail_expanded`] 中的槽位前缀。
pub const SUMMARY_SLOT_PREFIX: &str = "summary:";

/// 构造工具折叠摘要组在 [`LxChat::detail_expanded`] 中的稳定槽位键。
pub fn summary_slot(anchor_call_id: &str) -> String {
    format!("{SUMMARY_SLOT_PREFIX}{anchor_call_id}")
}

impl LxChat {
    /// 工具折叠摘要组当前是否处于展开态（按消息 ID 与组锚点 `call_id` 定位）。
    pub fn summary_is_expanded(&self, message_id: &str, anchor_call_id: &str) -> bool {
        self.detail_is_expanded(message_id, &summary_slot(anchor_call_id))
    }

    /// 切换某个工具摘要组的展开状态；返回是否命中有效消息与锚点工具。
    ///
    /// 从展开态收起时，同步清理该组 `[first_step..first_step + count)` 区间内
    /// 手动切换过的思考块记录，防止组内曾手动展开的思考块被单独遗留在组外。
    pub fn toggle_summary_group(
        &mut self,
        message_id: &str,
        anchor_call_id: &str,
        first_step: usize,
        count: usize,
    ) -> bool {
        let Some(message_index) = self.messages.iter().position(|m| m.id == message_id) else {
            return false;
        };
        if self.messages[message_index].tool(anchor_call_id).is_none() {
            return false;
        }
        let slot = summary_slot(anchor_call_id);
        let now_expanded = self.toggle_detail(message_id, &slot);
        if !now_expanded {
            let end = first_step.saturating_add(count);
            self.thinking_toggled.retain(|(msg_idx, step_idx, _)| {
                !(*msg_idx == message_index && *step_idx >= first_step && *step_idx < end)
            });
        }
        true
    }
    /// 切换 thinking 块展开状态（记录显式选择，覆盖流中自动展开）。
    ///
    /// `step_index` 为时间线步骤下标（与 [`Self::reasoning_expanded`] 同口径）。
    pub fn toggle_reasoning(&mut self, message_index: usize, step_index: usize) {
        let next = !self.reasoning_expanded(message_index, step_index);
        if let Some(existing) = self
            .thinking_toggled
            .iter_mut()
            .find(|(message, step, _)| *message == message_index && *step == step_index)
        {
            existing.2 = next;
            return;
        }
        self.thinking_toggled
            .push((message_index, step_index, next));
    }

    /// 当前选择；无有效窗格级选择时回落 `defaultModel` → `recentModels` → 第一个可用
    /// 模型。统一规范化：显式 variant 失效或缺失时回落模型默认思考等级，否则「只配了
    /// 模型默认等级」的模型永远不会带上思考参数。
    pub fn effective_selection(&self, models: &ModelsSnapshot) -> Option<ModelSelection> {
        // 窗格选择必须与 fallback 使用同一套可发送校验：供应商启用、模型存在、有 Key；
        // variant 失效只回落默认等级，不丢弃模型。失效窗格选择不得压住回退链。
        if let Some(selection) = &self.selection
            && let Some(selection) = models.validated_selection(Some(selection))
        {
            return Some(selection);
        }
        models
            .fallback_selection()
            .map(|selection| models.normalize_selection(selection))
    }

    /// 当前仍在流转的 assistant 消息的只读引用。**按本轮 `assistant_id` 定位**，
    /// 不能取 `messages.last()`：本地命令记录可能追加在流式 assistant 之后。
    pub fn streaming_message(&self) -> Option<&ChatMessageView> {
        match &self.request {
            RequestState::Streaming { assistant_id, .. } => self
                .messages
                .iter()
                .find(|message| message.id == *assistant_id && message.role == "assistant"),
            _ => self
                .messages
                .last()
                .filter(|message| message.role == "assistant" && message.status == "streaming"),
        }
    }

    /// 当前仍在流转的 assistant 消息的可变引用（按 `assistant_id` 定位）。
    pub(crate) fn streaming_message_mut(&mut self) -> Option<&mut ChatMessageView> {
        // 多目标旁路流：同一展示历史里可能同时有多条 streaming 助手消息，
        // 事件层按 assistant ID 显式指定目标，避免取到兄弟目标的半截消息。
        if let Some(assistant_id) = self.stream_assistant.clone() {
            return self
                .messages
                .iter_mut()
                .find(|message| message.id == assistant_id && message.role == "assistant");
        }
        let assistant_id = match &self.request {
            RequestState::Streaming { assistant_id, .. } => Some(assistant_id.clone()),
            _ => None,
        };
        match assistant_id {
            Some(assistant_id) => self
                .messages
                .iter_mut()
                .find(|message| message.id == assistant_id && message.role == "assistant"),
            None => self
                .messages
                .last_mut()
                .filter(|message| message.role == "assistant" && message.status == "streaming"),
        }
    }

    /// 提取当前会话中用户历史消息发送过的所有文件及引用路径（按最近使用逆序去重）。
    pub fn user_history_reference_paths(&self) -> Vec<(String, bool)> {
        let mut seen = std::collections::HashSet::new();
        let mut results = Vec::new();

        for msg in self.messages.iter().rev() {
            if msg.role != "user" {
                continue;
            }
            // 1. 从 attachments 提取
            for att in &msg.attachments {
                let path = att.source_path.as_deref().unwrap_or(&att.label);
                let trimmed = path.trim_matches('/');
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    let is_dir = att.kind == crate::db::chat::MessageAttachmentKind::Folder;
                    results.push((trimmed.to_string(), is_dir));
                }
            }
            // 2. 从正文中提取显式 @ 提及（先遮蔽折叠粘贴块正文）
            for step in &msg.steps {
                if let AssistantStepView::Part { part, .. } = step
                    && part.kind == crate::chat::events::PartKind::Text
                {
                    let masked = crate::app::paste::mask_pasted_text(&part.content);
                    for (path, is_dir) in crate::app::markdown::extract_mention_paths(&masked) {
                        let trimmed = path.trim_matches('/');
                        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                            results.push((trimmed.to_string(), is_dir));
                        }
                    }
                }
            }
        }
        results
    }
}

#[cfg(test)]
mod tests;

//! `LxChat` 衍生查询、模型回退与流式消息定位。

use crate::app::state::ModelsSnapshot;
use crate::chat::events::PartKind;
use crate::config::ai::ModelSelection;

use super::{AssistantStepView, ChatMessageView, LxChat, RequestState, ToolCallView};

/// 摘要组在 [`LxChat::detail_expanded`] 中的槽位前缀。
pub const SUMMARY_SLOT_PREFIX: &str = "summary:";

/// 前台 `exec_command` 运行达到此阈值（5 秒）后从大折叠中移出独立展示，且后续不再折回。
pub const LONG_COMMAND_UNFOLD_MS: u64 = 5_000;

/// 判断工具名称是否纳入单行折叠摘要组。
///
/// 排除直接面向用户审阅或交互的步骤（代码编辑、提问、计划、子 agent 控制）；
/// 探索、命令执行、MCP 及未知工具一律纳入。
pub fn is_summary_collapsible_tool_name(name: &str) -> bool {
    !matches!(
        name,
        "edit"
            | "apply_patch"
            | "write"
            | "ask"
            | "update_plan"
            | "change_directory"
            | "spawn_agent"
            | "send_input"
            | "interrupt_agent"
            | "resume_agent"
            | "wait_agent"
            | "close_agent"
            | "list_agents"
            | "cancel_agent_input"
            | "hybrid_agent"
            | "preview"
    )
}

/// 提取工具折叠摘要组的稳定锚点键：优先非空 `call_id`，缺失时回退时间线 `pos:<position>`。
pub fn summary_anchor_key(call: &ToolCallView) -> String {
    if !call.call_id.is_empty() {
        call.call_id.clone()
    } else {
        format!("pos:{}", call.position)
    }
}

/// 构造工具折叠摘要组在 [`LxChat::detail_expanded`] 中的稳定槽位键。
pub fn summary_slot(anchor_call_id: &str) -> String {
    format!("{SUMMARY_SLOT_PREFIX}{anchor_call_id}")
}

/// 一段可折叠的工具摘要组区间（对应 `message.steps[start..end]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryGroupSpan {
    pub start: usize,
    pub end: usize,
    pub anchor_step: usize,
    pub anchor_call_id: String,
    pub expanded: bool,
}

/// 仅含空白字符的助手正文块（`markdown_render` 渲染占 0 行）或不可见 Hook / 已挂载到工具的 Hook：
/// 这类步骤不单独占行，在大折叠扫描中直接透传桥接。
fn is_invisible_text_step(step: &AssistantStepView) -> bool {
    matches!(
        step,
        AssistantStepView::Part { part, .. }
            if part.kind == PartKind::Text && part.content.trim().is_empty()
    ) || matches!(step, AssistantStepView::Hook { event, .. } if !event.visible)
}

fn is_bridge_step(message: &ChatMessageView, step: &AssistantStepView) -> bool {
    is_invisible_text_step(step)
        || matches!(step, AssistantStepView::Hook { event, .. } if message.is_attached_tool_hook(event))
}

fn is_absorbable_inline_hook(message: &ChatMessageView, step: &AssistantStepView) -> bool {
    matches!(
        step,
        AssistantStepView::Hook { event, .. }
            if event.visible && !message.is_attached_tool_hook(event) && !event.is_anomalous()
    )
}

impl LxChat {
    /// 判断命令工具是否应从大折叠中移出独立展示：
    /// 1. 曾因前台运行 ≥ 5s 被提升（粘性标记，后续转后台或结束均不折回）；
    /// 2. 仍在运行中的后台 `exec_command`（显式 `background: true`、超时或 `Ctrl+B` 转后台）；
    /// 3. 已结束且耗时 ≥ 5s（保证 `/resume` 重载历史后仍保持独立不折回）。
    pub fn is_unfolded_long_command(&self, call: &ToolCallView) -> bool {
        if !call.call_id.is_empty() && self.promoted_long_commands.contains(&call.call_id) {
            return true;
        }
        let Some(super::ToolDetailView::Command(view)) = call.detail.as_deref() else {
            return false;
        };
        if view
            .duration_ms
            .is_some_and(|ms| ms >= LONG_COMMAND_UNFOLD_MS)
        {
            return true;
        }
        if let (Some(start), Some(end)) = (view.started_at_ms, view.ended_at_ms)
            && end.saturating_sub(start)
                >= i64::try_from(LONG_COMMAND_UNFOLD_MS).unwrap_or(i64::MAX)
        {
            return true;
        }
        view.state.is_running()
            && !matches!(
                call.status,
                super::ToolStatus::Pending | super::ToolStatus::Running
            )
    }

    /// 巡检当前运行中的前台命令：运行满 `LONG_COMMAND_UNFOLD_MS` 即登记为独立展示。
    ///
    /// 兼容 Daemon 模式与无首帧输出的静默命令（如 `sleep 8`）：此时 `call.detail`
    /// 可能仍为 `None` 或缺少 `started_at_ms`，通过 `running_command_started_at` 记录首次观测时刻。
    pub fn promote_long_running_commands(&mut self, now_ms: i64) -> bool {
        let threshold = i64::try_from(LONG_COMMAND_UNFOLD_MS).unwrap_or(i64::MAX);
        let mut promoted = false;
        let mut active_unpromoted = std::collections::BTreeSet::new();
        for message in &self.messages {
            for step in &message.steps {
                let AssistantStepView::Tool { call, .. } = step else {
                    continue;
                };
                if call.name != "exec_command"
                    || call.call_id.is_empty()
                    || self.promoted_long_commands.contains(&call.call_id)
                {
                    continue;
                }
                let detail_cmd = match call.detail.as_deref() {
                    Some(super::ToolDetailView::Command(view)) => Some(view),
                    _ => None,
                };
                let is_running = matches!(
                    call.status,
                    super::ToolStatus::Pending | super::ToolStatus::Running
                ) || detail_cmd.is_some_and(|view| view.state.is_running());
                if !is_running {
                    continue;
                }
                let started_at = detail_cmd
                    .and_then(|view| view.started_at_ms)
                    .unwrap_or_else(|| {
                        *self
                            .running_command_started_at
                            .entry(call.call_id.clone())
                            .or_insert(now_ms)
                    });
                if now_ms.saturating_sub(started_at) >= threshold {
                    self.promoted_long_commands.insert(call.call_id.clone());
                    promoted = true;
                } else {
                    active_unpromoted.insert(call.call_id.clone());
                }
            }
        }
        // 清理已结束或已晋升的命令时间戳，避免 `running_command_started_at` 在长会话中只增不减。
        self.running_command_started_at
            .retain(|call_id, _| active_unpromoted.contains(call_id));
        promoted
    }

    fn is_summary_collapsible_tool(&self, message: &ChatMessageView, call: &ToolCallView) -> bool {
        is_summary_collapsible_tool_name(&call.name)
            && !message.has_anomalous_tool_hooks(&call.call_id)
            && !self.is_unfolded_long_command(call)
    }

    fn find_summary_anchor_step(
        &self,
        message: &ChatMessageView,
        anchor_key: &str,
    ) -> Option<usize> {
        if message.role == "user" {
            return None;
        }
        message.steps.iter().position(|step| {
            matches!(
                step,
                AssistantStepView::Tool { call, .. }
                    if self.is_summary_collapsible_tool(message, call)
                        && summary_anchor_key(call) == anchor_key
            )
        })
    }

    /// 工具折叠摘要组当前是否处于展开态（按消息 ID 与组锚点键定位）。
    pub fn summary_is_expanded(&self, message_id: &str, anchor_call_id: &str) -> bool {
        self.detail_is_expanded(message_id, &summary_slot(anchor_call_id))
    }

    /// 校验消息内是否存在指定锚点键对应的有效可折叠工具。
    pub fn has_summary_anchor(&self, message_id: &str, anchor_key: &str) -> bool {
        self.messages
            .iter()
            .find(|m| m.id == message_id)
            .and_then(|m| self.find_summary_anchor_step(m, anchor_key))
            .is_some()
    }

    /// 从 `start` 位置扫描一段摘要组；若该位置不构成摘要组则返回 `None`。
    pub fn scan_summary_group_in(
        &self,
        message_index: usize,
        message: &ChatMessageView,
        start: usize,
    ) -> Option<SummaryGroupSpan> {
        if message.role == "user" {
            return None;
        }
        let steps = &message.steps;
        let first_step = steps.get(start)?;

        let first_tool_index = match first_step {
            AssistantStepView::Tool { call, .. }
                if self.is_summary_collapsible_tool(message, call) =>
            {
                start
            }
            step if matches!(
                step,
                AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning
            ) || is_absorbable_inline_hook(message, step) =>
            {
                let mut probe = start;
                while let Some(step) = steps.get(probe) {
                    match step {
                        AssistantStepView::Part { part, .. }
                            if part.kind == PartKind::Reasoning =>
                        {
                            probe += 1;
                        }
                        step if is_absorbable_inline_hook(message, step)
                            || is_bridge_step(message, step) =>
                        {
                            probe += 1;
                        }
                        _ => break,
                    }
                }
                match steps.get(probe) {
                    Some(AssistantStepView::Tool { call, .. })
                        if self.is_summary_collapsible_tool(message, call) =>
                    {
                        probe
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };

        let AssistantStepView::Tool {
            call: anchor_call, ..
        } = &steps[first_tool_index]
        else {
            return None;
        };
        let anchor_call_id = summary_anchor_key(anchor_call);
        let expanded = self.summary_is_expanded(&message.id, &anchor_call_id);

        if !expanded
            && (start..first_tool_index).any(|idx| self.reasoning_expanded(message_index, idx))
        {
            return None;
        }

        let mut last_absorbed_end = first_tool_index + 1;
        let mut cursor = last_absorbed_end;
        while let Some(step) = steps.get(cursor) {
            match step {
                AssistantStepView::Tool { call, .. }
                    if self.is_summary_collapsible_tool(message, call) =>
                {
                    last_absorbed_end = cursor + 1;
                    cursor += 1;
                }
                AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                    if !expanded && self.reasoning_expanded(message_index, cursor) {
                        break;
                    }
                    // 一旦进入大折叠，后续未手动展开的思考（流式中或已完成）立即纳入组尾，
                    // 避免先在折叠行下方跳出再被下一工具吸回导致滚动条抖动。
                    last_absorbed_end = cursor + 1;
                    cursor += 1;
                }
                _ if is_absorbable_inline_hook(message, step) => {
                    last_absorbed_end = cursor + 1;
                    cursor += 1;
                }
                _ if is_bridge_step(message, step) => {
                    // 仅透传桥接，不把末尾孤立空白文本或外挂工具 Hook 强行算进组尾。
                    cursor += 1;
                }
                _ => break,
            }
        }

        Some(SummaryGroupSpan {
            start,
            end: last_absorbed_end,
            anchor_step: first_tool_index,
            anchor_call_id,
            expanded,
        })
    }

    /// 切换某个工具摘要组的展开状态；返回是否命中有效消息与可折叠锚点工具。
    ///
    /// 无论展开或收起，均基于当前实时 `message.steps` 计算 `anchor_key` 所属最大连续
    /// `(Reasoning | NormalInlineHook | CollapsibleTool)` 区间（含中间桥接的不可见空白正文
    /// 与挂载到工具的 Hook，并吸收尾部思考块与正常非工具 Hook），清理区间内其它可折叠工具
    /// 残留的 `summary:<other_key>` 槽位（防止并组后在 `detail_expanded` 留下孤儿条目）；
    /// 收起时额外清理区间内手动切换过的思考块记录，防止组内曾手动展开的思考块被单独遗留在组外。
    pub fn toggle_summary_group(&mut self, message_id: &str, anchor_key: &str) -> bool {
        let Some(message_index) = self.messages.iter().position(|m| m.id == message_id) else {
            return false;
        };
        let Some(anchor_step) =
            self.find_summary_anchor_step(&self.messages[message_index], anchor_key)
        else {
            return false;
        };
        let slot = summary_slot(anchor_key);
        let now_expanded = self.toggle_detail(message_id, &slot);

        let message = &self.messages[message_index];
        let steps = &message.steps;
        let mut start = anchor_step;
        let mut probe = anchor_step;
        while probe > 0 {
            let prev = &steps[probe - 1];
            match prev {
                AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                    probe -= 1;
                    start = probe;
                }
                step if is_absorbable_inline_hook(message, step) => {
                    probe -= 1;
                    start = probe;
                }
                step if is_bridge_step(message, step) => {
                    probe -= 1;
                }
                _ => break,
            }
        }
        let mut last_absorbed_end = anchor_step + 1;
        let mut cursor = last_absorbed_end;
        while let Some(step) = steps.get(cursor) {
            match step {
                AssistantStepView::Tool { call, .. }
                    if self.is_summary_collapsible_tool(message, call) =>
                {
                    last_absorbed_end = cursor + 1;
                    cursor += 1;
                }
                AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                    last_absorbed_end = cursor + 1;
                    cursor += 1;
                }
                _ if is_absorbable_inline_hook(message, step) => {
                    last_absorbed_end = cursor + 1;
                    cursor += 1;
                }
                _ if is_bridge_step(message, step) => {
                    cursor += 1;
                }
                _ => break,
            }
        }

        let stale_slots: Vec<String> = steps[start..last_absorbed_end]
            .iter()
            .filter_map(|step| match step {
                AssistantStepView::Tool { call, .. }
                    if self.is_summary_collapsible_tool(message, call) =>
                {
                    let other_slot = summary_slot(&summary_anchor_key(call));
                    (other_slot != slot).then_some(other_slot)
                }
                _ => None,
            })
            .collect();
        if !stale_slots.is_empty() {
            self.detail_expanded.retain(|(msg_id, key, _, _)| {
                !(msg_id == message_id && stale_slots.iter().any(|stale| stale == key))
            });
        }

        if !now_expanded {
            self.thinking_toggled.retain(|(msg_idx, step_idx, _)| {
                !(*msg_idx == message_index && *step_idx >= start && *step_idx < last_absorbed_end)
            });
        }
        true
    }

    /// 该工具当前是否正处于未展开折叠摘要组内（屏幕上不可见）。
    pub fn tool_hidden_by_collapsed_summary(&self, message_id: &str, call_id: &str) -> bool {
        let Some(message_index) = self.messages.iter().position(|m| m.id == message_id) else {
            return false;
        };
        let message = &self.messages[message_index];
        if message.role == "user" {
            return false;
        }
        let Some(target_idx) = message.steps.iter().position(
            |step| matches!(step, AssistantStepView::Tool { call, .. } if call.call_id == call_id),
        ) else {
            return false;
        };
        let AssistantStepView::Tool { call, .. } = &message.steps[target_idx] else {
            return false;
        };
        if !self.is_summary_collapsible_tool(message, call) {
            return false;
        }
        let mut step_index = 0usize;
        while step_index < message.steps.len() {
            if let Some(group) = self.scan_summary_group_in(message_index, message, step_index) {
                if target_idx >= group.start && target_idx < group.end {
                    return !group.expanded;
                }
                step_index = group.end;
            } else {
                step_index += 1;
            }
        }
        false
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

//! `LxChat` 衍生查询、模型回退与流式消息定位。

use crate::app::state::ModelsSnapshot;
use crate::chat::events::PartKind;
use crate::config::ai::ModelSelection;

use super::{AssistantStepView, ChatMessageView, LxChat, RequestState, ToolCallView};

/// 摘要组在 [`LxChat::detail_expanded`] 中的槽位前缀。
pub const SUMMARY_SLOT_PREFIX: &str = "summary:";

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
            | "ask_async"
            | "update_plan"
            | "enter_plan"
            | "request_build"
            | "spawn_agent"
            | "send_input"
            | "resume_agent"
            | "hybrid_agent"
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

/// 判断工具名称是否纳入独立写工具大折叠摘要组（仅限 `edit` / `apply_patch` / `write`）。
pub fn is_write_collapsible_tool_name(name: &str) -> bool {
    matches!(name, "edit" | "apply_patch" | "write")
}

/// 大折叠摘要组的类型：普通过程步骤（读/搜/命令/MCP）与独立写工具变更（`edit` / `write` / `apply_patch`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryGroupKind {
    Activity,
    Write,
}

/// 一段可折叠的工具摘要组区间（对应 `message.steps[start..end]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryGroupSpan {
    pub kind: SummaryGroupKind,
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

/// 判定单步是否属于可被 `ToolSummary` 吸收的“短过程独白”（U2 智能分层）。
///
/// 仅在同时满足以下条件时返回 `true`（保守宁漏勿误，避免吞掉关键发现）：
/// 1. 为非空助手 `PartKind::Text`（空白文本走 `is_invisible_text_step` 透传）；
/// 2. 非当前正在流式输出的末尾步骤；
/// 3. 非空行数 <= 2 且字符数 <= 220；
/// 4. 不含结构化 Markdown（标题、列表、代码块、表格、引用块、流程图干线）。
pub(crate) fn is_absorbable_commentary_step(message: &ChatMessageView, step_index: usize) -> bool {
    if message.role == "user" {
        return false;
    }
    if message.status == "streaming" && step_index + 1 == message.steps.len() {
        return false;
    }
    let Some(AssistantStepView::Part { part, .. }) = message.steps.get(step_index) else {
        return false;
    };
    if part.kind != PartKind::Text {
        return false;
    }
    is_short_plain_commentary(&part.content)
}

fn is_short_plain_commentary(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 220 {
        return false;
    }
    if trimmed.contains("```") {
        return false;
    }
    let mut non_empty_lines = 0usize;
    let mut saw_blank_line = false;
    for line in trimmed.lines() {
        let s = line.trim_start();
        if s.is_empty() {
            if non_empty_lines > 0 {
                saw_blank_line = true;
            }
            continue;
        }
        // 空行后以 >=4 空格缩进在 markdown_render 中会被解析为缩进代码块。
        if saw_blank_line && (line.starts_with("    ") || line.starts_with('\t')) {
            return false;
        }
        non_empty_lines += 1;
        if non_empty_lines > 2 {
            return false;
        }
        if s.starts_with('#')
            || s.starts_with("- ")
            || s.starts_with("* ")
            || s.starts_with("+ ")
            || s.starts_with('>')
            || s.starts_with('|')
            || s.starts_with('│')
            || s.starts_with("├─")
            || s.starts_with("└─")
            || s.starts_with('▼')
            || s.starts_with('▲')
            || s.starts_with('┌')
            || s.starts_with('╭')
            || s.starts_with('╔')
            || s.starts_with('─')
            || is_horizontal_rule(s)
            || starts_with_ordered_list_marker(s)
        {
            return false;
        }
    }
    non_empty_lines > 0
}

fn is_horizontal_rule(s: &str) -> bool {
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in s.chars() {
        if ch == ' ' || ch == '\t' {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') && marker.is_none_or(|m| m == ch) {
            marker = Some(ch);
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn starts_with_ordered_list_marker(s: &str) -> bool {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0
        && s.as_bytes().get(digits) == Some(&b'.')
        && s.as_bytes()
            .get(digits + 1)
            .is_some_and(|b| *b == b' ' || *b == b'\t')
}

impl LxChat {
    fn is_summary_collapsible_tool(&self, message: &ChatMessageView, call: &ToolCallView) -> bool {
        is_summary_collapsible_tool_name(&call.name)
            && !message.has_anomalous_tool_hooks(&call.call_id)
    }

    fn is_write_collapsible_tool(&self, message: &ChatMessageView, call: &ToolCallView) -> bool {
        is_write_collapsible_tool_name(&call.name)
            && !message.has_anomalous_tool_hooks(&call.call_id)
    }

    fn summary_tool_kind(
        &self,
        message: &ChatMessageView,
        call: &ToolCallView,
    ) -> Option<SummaryGroupKind> {
        if self.is_summary_collapsible_tool(message, call) {
            Some(SummaryGroupKind::Activity)
        } else if self.is_write_collapsible_tool(message, call) {
            Some(SummaryGroupKind::Write)
        } else {
            None
        }
    }

    fn find_summary_anchor_step(
        &self,
        message_index: usize,
        message: &ChatMessageView,
        anchor_key: &str,
    ) -> Option<usize> {
        if message.role == "user" {
            return None;
        }
        let idx = message.steps.iter().position(|step| {
            matches!(
                step,
                AssistantStepView::Tool { call, .. }
                    if self.summary_tool_kind(message, call).is_some()
                        && summary_anchor_key(call) == anchor_key
            )
        })?;
        let AssistantStepView::Tool { call, .. } = &message.steps[idx] else {
            return None;
        };
        if self.summary_tool_kind(message, call) == Some(SummaryGroupKind::Write) {
            self.scan_summary_group_in(message_index, message, idx)
                .filter(|span| {
                    span.kind == SummaryGroupKind::Write && span.anchor_call_id == anchor_key
                })
                .map(|_| idx)
        } else {
            Some(idx)
        }
    }

    /// 工具折叠摘要组当前是否处于展开态（按消息 ID 与组锚点键定位）。
    pub fn summary_is_expanded(&self, message_id: &str, anchor_call_id: &str) -> bool {
        self.detail_is_expanded(message_id, &summary_slot(anchor_call_id))
    }

    /// 校验消息内是否存在指定锚点键对应的有效可折叠工具。
    pub fn has_summary_anchor(&self, message_id: &str, anchor_key: &str) -> bool {
        self.messages
            .iter()
            .enumerate()
            .find(|(_, m)| m.id == message_id)
            .and_then(|(idx, m)| self.find_summary_anchor_step(idx, m, anchor_key))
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

        let (first_tool_index, group_kind) = match first_step {
            AssistantStepView::Tool { call, .. } => {
                let kind = self.summary_tool_kind(message, call)?;
                (start, kind)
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
                    Some(AssistantStepView::Tool { call, .. }) => {
                        let kind = self.summary_tool_kind(message, call)?;
                        (probe, kind)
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

        let mut tool_count = 1usize;
        let mut last_absorbed_end = first_tool_index + 1;
        let mut cursor = last_absorbed_end;
        // 挂起中的短独白只有后续再命中同类可折叠工具时才并入组内，确保最后一个可折叠工具之后
        // 的简短正文（例如 1 行最终回答或 ask/edit 前过渡说明）绝不被误吞。
        let mut has_pending_commentary = false;
        while let Some(step) = steps.get(cursor) {
            match step {
                AssistantStepView::Tool { call, .. }
                    if self.summary_tool_kind(message, call) == Some(group_kind) =>
                {
                    tool_count += 1;
                    last_absorbed_end = cursor + 1;
                    has_pending_commentary = false;
                    cursor += 1;
                }
                AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                    if !expanded && self.reasoning_expanded(message_index, cursor) {
                        break;
                    }
                    // 一旦进入大折叠，后续未手动展开的思考（流式中或已完成）立即纳入组尾，
                    // 避免先在折叠行下方跳出再被下一工具吸回导致滚动条抖动；
                    // 若前面有尚未提交的短独白，则等待后续可折叠工具一并提交。
                    if !has_pending_commentary {
                        last_absorbed_end = cursor + 1;
                    }
                    cursor += 1;
                }
                _ if is_absorbable_inline_hook(message, step) => {
                    if !has_pending_commentary {
                        last_absorbed_end = cursor + 1;
                    }
                    cursor += 1;
                }
                _ if is_absorbable_commentary_step(message, cursor) => {
                    has_pending_commentary = true;
                    cursor += 1;
                }
                _ if is_bridge_step(message, step) => {
                    // 仅透传桥接，不把末尾孤立空白文本或外挂工具 Hook 强行算进组尾。
                    cursor += 1;
                }
                _ => break,
            }
        }

        // 写工具独立大折叠至少包含 2 个连续写工具才合并；单个写工具保持独立 diff 卡片展示。
        if group_kind == SummaryGroupKind::Write && tool_count < 2 {
            return None;
        }

        Some(SummaryGroupSpan {
            kind: group_kind,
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
            self.find_summary_anchor_step(message_index, &self.messages[message_index], anchor_key)
        else {
            return false;
        };
        let group_kind = match &self.messages[message_index].steps[anchor_step] {
            AssistantStepView::Tool { call, .. } => {
                let Some(kind) = self.summary_tool_kind(&self.messages[message_index], call) else {
                    return false;
                };
                kind
            }
            _ => return false,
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
        let mut has_pending_commentary = false;
        while let Some(step) = steps.get(cursor) {
            match step {
                AssistantStepView::Tool { call, .. }
                    if self.summary_tool_kind(message, call) == Some(group_kind) =>
                {
                    last_absorbed_end = cursor + 1;
                    has_pending_commentary = false;
                    cursor += 1;
                }
                AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                    if !has_pending_commentary {
                        last_absorbed_end = cursor + 1;
                    }
                    cursor += 1;
                }
                _ if is_absorbable_inline_hook(message, step) => {
                    if !has_pending_commentary {
                        last_absorbed_end = cursor + 1;
                    }
                    cursor += 1;
                }
                _ if is_absorbable_commentary_step(message, cursor) => {
                    has_pending_commentary = true;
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
                    if self.summary_tool_kind(message, call) == Some(group_kind) =>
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

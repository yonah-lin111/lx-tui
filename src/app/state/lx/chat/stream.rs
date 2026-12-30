//! 流事件 → 消息步骤时间线的纯状态转换。
//!
//! 只改内存状态、不执行 IO：delta 的语义见 [`crate::chat::events::ChatDelta`]。
//! 关键不变量：
//!
//! 1. 一条 assistant 消息只有一个有序步骤列表；新步骤 `position = 已有最大 + 1`。
//! 2. 相邻同 kind 的文本增量只改原 part，`position` 不变。
//! 3. 思考块的**完成**由 `completed_at_ms` 独立表达（`ended_at_ms` 仍表示最后一段增量）；
//!    开始正文、开始工具输入或开始下一个思考块前先关闭当前开放思考块，只写一次。
//! 4. 工具参数未完整接收前不执行任何操作；`ToolInputEnded` 只把状态推进到 `Pending`。
//! 5. 终态（`Finished`）不伪造工具结果：未结算工具标 `Cancelled` / `Interrupted`。

use crate::chat::events::{
    MAX_TOOL_ARGUMENTS_BYTES, ModelStepStop, PartKind, TOOL_ARGUMENTS_INVALID_CODE,
    TOOL_ARGUMENTS_TOO_LARGE_CODE,
};

use super::steps::{ChatMessageView, ChatPartView, ToolCallView, ToolStatus, ToolSummary};
use super::{LxChat, RetryStatus};

/// 工具步骤在终态收尾时的最终去向（只决定状态与原因码，不伪造结果体）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenToolOutcome {
    /// 用户取消且尚未执行：标取消。
    Cancelled,
    /// 结果未知（失败/中断/未结算）：标中断，不伪造结果。
    Interrupted,
}

impl LxChat {
    /// 记录流式请求退避重试的实时状态。
    pub fn set_retrying(
        &mut self,
        attempt: u32,
        max_attempts: u32,
        code: &str,
        delay_ms: u64,
    ) -> bool {
        let next = RetryStatus {
            attempt,
            max_attempts,
            code: code.to_string(),
            delay_ms,
        };
        if self.retry.as_ref() == Some(&next) {
            return false;
        }
        self.retry = Some(next);
        true
    }

    /// 清空退避重试状态；原本存在时返回 true。
    pub fn clear_retry(&mut self) -> bool {
        self.retry.take().is_some()
    }

    /// 追加/合并一个流式 delta part 到最后一条 assistant 消息。
    ///
    /// 相邻同 kind 且元数据兼容的 delta 合并；类型切换或带元数据的空 delta
    /// 新建 part，保持 text/reasoning 交错顺序。切换到正文或新思考块前，
    /// 先关闭当前开放的思考块（完成时间只写一次）。返回是否有状态变化。
    pub fn append_stream_delta(
        &mut self,
        kind: PartKind,
        text: &str,
        metadata: Option<serde_json::Value>,
    ) -> bool {
        self.append_stream_delta_with_boundary(kind, text, metadata, None)
    }

    /// 追加/合并一个流式 delta part；当 `min_merge_position` 存在且末尾块 `position < boundary`
    /// 时禁止把新文本合并回清理边界左侧的旧 part，首次新内容开新 part，后续照常合并。
    pub fn append_stream_delta_with_boundary(
        &mut self,
        kind: PartKind,
        text: &str,
        metadata: Option<serde_json::Value>,
        min_merge_position: Option<i64>,
    ) -> bool {
        let cleared_retry = self.clear_retry();
        let now = crate::db::now_ms();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        // 签名元数据（text 为空）：优先绑定到同 kind 且无签名的相邻 part；
        // 若无相邻同 kind 块（例如工具调用后或独立尾部 thoughtSignature），新建保留元数据的空 part，不静默丢弃。
        if let Some(meta) = metadata.as_ref()
            && text.is_empty()
        {
            if let Some(last) = message.steps.last_mut()
                && let Some(part) = last.part_mut()
                && part.kind == kind
                && part.provider_metadata_json.is_none()
            {
                part.provider_metadata_json = Some(serde_json::to_string(meta).unwrap_or_default());
                return true;
            }
            close_open_reasoning(message, now);
            message.push_part(ChatPartView {
                kind,
                content: String::new(),
                provider_metadata_json: Some(serde_json::to_string(meta).unwrap_or_default()),
                started_at_ms: Some(now),
                ended_at_ms: Some(now),
                completed_at_ms: None,
            });
            return true;
        }
        // 相邻同 kind 的纯文本增量：只改原 part，position 不变（不得越过清理边界）。
        let crossed_trim = min_merge_position.is_some_and(|bound| {
            message
                .steps
                .last()
                .is_some_and(|last| last.position() < bound)
        });
        if !crossed_trim
            && metadata.is_none()
            && let Some(last) = message.steps.last_mut()
            && let Some(part) = last.part_mut()
            && part.kind == kind
            && part.provider_metadata_json.is_none()
        {
            part.content.push_str(text);
            part.ended_at_ms = Some(now);
            return true;
        }
        // 新建块：先关闭仍开放的思考块（完成时间早于新块起始）。
        close_open_reasoning(message, now);
        message.push_part(ChatPartView {
            kind,
            content: text.to_string(),
            provider_metadata_json: metadata
                .map(|meta| serde_json::to_string(&meta).unwrap_or_default()),
            started_at_ms: Some(now),
            ended_at_ms: Some(now),
            completed_at_ms: None,
        });
        true
    }

    /// 关闭当前开放的思考块（完成时间只写一次）。
    ///
    /// 「当前开放」= 时间线末尾且 `completed_at_ms` 为空的 reasoning 块。
    /// **限制**：本组不按 item ID 建索引，`ReasoningEnded` 的 `item_id` 只用于文档
    /// 化契约（见 [`Self::reasoning_ended`]），实际只关闭尾部开放块。
    pub fn close_open_reasoning(&mut self) -> bool {
        let now = crate::db::now_ms();
        let Some(message) = self.streaming_message_mut() else {
            return false;
        };
        close_open_reasoning(message, now)
    }

    /// 显式思考结束事件（`ReasoningEnded`）：关闭对应 item，幂等。
    ///
    /// 无 item ID 的协议只关闭当前开放块；对未开始/已完成的 item 是 no-op（不创建空思考块）。
    pub fn reasoning_ended(&mut self, item_id: Option<&str>) -> bool {
        let cleared_retry = self.clear_retry();
        if let Some(item_id) = item_id {
            // 限制：内存中只保留「当前开放块」这一状态，item ID 仅作诊断记录，
            // 未匹配时不创建、不关闭其它块（跨 item 并发结束由后续阶段补齐）。
            tracing::trace!(target: "lx::chat", item_id, "reasoning ended");
        }
        self.close_open_reasoning() || cleared_retry
    }

    /// 工具参数开始接收（`ToolInputStarted`）：先关闭开放思考，再插入
    /// `InputStreaming` 工具步骤。同 `call_id` 重复事件忽略（不覆盖已有步骤）。
    ///
    /// `ordinal` 为供应商响应内顺序；本组只用于诊断（内存顺序即到达顺序）。
    pub fn start_tool_input(&mut self, call_id: &str, name: &str, ordinal: usize) -> bool {
        let cleared_retry = self.clear_retry();
        let now = crate::db::now_ms();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        if message.tool(call_id).is_some() {
            // 同响应内重复快照（如 Gemini 累计候选）：只执行一次、不覆盖。
            return cleared_retry;
        }
        close_open_reasoning(message, now);
        tracing::trace!(
            target: "lx::chat",
            call_id,
            name,
            ordinal,
            "tool input started"
        );
        let position = message.next_position();
        message.push_tool(ToolCallView::new(call_id, name, position));
        true
    }

    /// 工具参数增量（`ToolInputDelta`）：按 `call_id` 追加到对应步骤。
    ///
    /// 累计超过 [`MAX_TOOL_ARGUMENTS_BYTES`] 或 `call_id` 未知时：前者标记该步骤
    /// `Failed`（错误码 [`TOOL_ARGUMENTS_TOO_LARGE_CODE`]）并停止累计；后者忽略。
    pub fn append_tool_input(&mut self, call_id: &str, chunk: &str) -> bool {
        let cleared_retry = self.clear_retry();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return cleared_retry;
        };
        if call.status != ToolStatus::InputStreaming {
            // 已结束/已失败的调用不再接受增量（迟到帧幂等忽略）。
            return cleared_retry;
        }
        if call.arguments_json.len().saturating_add(chunk.len()) > MAX_TOOL_ARGUMENTS_BYTES {
            call.fail(TOOL_ARGUMENTS_TOO_LARGE_CODE);
            return true;
        }
        call.arguments_json.push_str(chunk);
        true
    }

    /// 工具参数接收完成（`ToolInputEnded`）：写入完整 JSON，状态转 `Pending`。
    ///
    /// 完整参数非法时标 `Failed`（[`TOOL_ARGUMENTS_INVALID_CODE`]）；**不执行任何 IO**。
    /// `call_id` 未知时（缺 `ToolInputStarted`）不创建步骤，返回 false。
    pub fn end_tool_input(&mut self, call_id: &str, arguments_json: &str) -> bool {
        let cleared_retry = self.clear_retry();
        if arguments_json.len() > MAX_TOOL_ARGUMENTS_BYTES {
            return self.tool_fail(call_id, TOOL_ARGUMENTS_TOO_LARGE_CODE) || cleared_retry;
        }
        let root = self.project_root.clone();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return cleared_retry;
        };
        if call.status != ToolStatus::InputStreaming {
            // 参数已结算：重复结束事件幂等忽略，不覆盖已有状态。
            return cleared_retry;
        }
        let accepted = call.accept_arguments(arguments_json.to_string());
        if !accepted {
            call.fail(TOOL_ARGUMENTS_INVALID_CODE);
        } else if let Some(root) = root.as_deref() {
            call.relativize_paths(root);
        }
        true
    }

    /// 运行时合成工具步骤（如写前自动目录切换 `auto-cd:<cid>`）在 DB pending 提交后立即写入内存并置 `Pending`。
    pub fn start_auto_tool_pending(
        &mut self,
        call_id: &str,
        name: &str,
        arguments_json: &str,
        position: i64,
    ) -> bool {
        let cleared_retry = self.clear_retry();
        let root = self.project_root.clone();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        if message.tool(call_id).is_some() {
            return cleared_retry;
        }
        let mut call = ToolCallView::new(call_id, name, position);
        let accepted = call.accept_arguments(arguments_json.to_string());
        if !accepted {
            call.fail(TOOL_ARGUMENTS_INVALID_CODE);
        } else if let Some(root) = root.as_deref() {
            call.relativize_paths(root);
        }
        message.push_tool_at(position, call);
        true
    }

    /// 同步修正指定工具在内存时间线中的 position（DB 冲突顺延后调用）。
    pub fn sync_tool_position(&mut self, call_id: &str, position: i64) -> bool {
        let Some(message) = self.streaming_message_mut() else {
            return false;
        };
        message.sync_tool_position(call_id, position)
    }

    /// 把指定工具步骤标为失败（超限/非法等）；步骤不存在时返回 false。
    pub fn tool_fail(&mut self, call_id: &str, error: &str) -> bool {
        let Some(message) = self.streaming_message_mut() else {
            return false;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return false;
        };
        if call.status.is_terminal() {
            return false;
        }
        call.fail(error);
        true
    }

    /// DB pending 已提交后的状态推进：`InputStreaming -> Pending`。
    ///
    /// 参数已完整接收但与 `ToolInputEnded` 存在竞态时（例如响应收尾先转 Pending），
    /// 本方法补齐一次；已经是 `Pending` 时幂等返回 false，不伪造其他转移。
    pub fn mark_tool_pending(&mut self, call_id: &str) -> bool {
        let root = self.project_root.clone();
        let Some(message) = self.streaming_message_mut() else {
            return false;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return false;
        };
        match call.status {
            ToolStatus::InputStreaming if !call.arguments_json.is_empty() => {
                let arguments = std::mem::take(&mut call.arguments_json);
                let accepted = call.accept_arguments(arguments);
                if !accepted {
                    call.fail(TOOL_ARGUMENTS_INVALID_CODE);
                } else if let Some(root) = root.as_deref() {
                    call.relativize_paths(root);
                }
                true
            }
            // 已 Pending：DB 也已提交，无需再改状态。
            _ => false,
        }
    }

    /// `Pending -> Running`（DB pending 已入库后由 agent loop 通知；本组不执行 IO）。
    ///
    /// 只有 `Pending` 可推进；重复推进或从其它状态推进返回 false（不伪造转移）。
    pub fn mark_tool_running(&mut self, call_id: &str) -> bool {
        let Some(message) = self.streaming_message_mut() else {
            return false;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return false;
        };
        if call.status != ToolStatus::Pending {
            return false;
        }
        call.status = ToolStatus::Running;
        true
    }

    /// 结算为终态（`Completed` / `Failed` / `Cancelled` / `Interrupted`）。
    ///
    /// 只接受从开放状态（`InputStreaming`/`Pending`/`Running`）的转移；已终态时幂等返回
    /// false。本组只写状态与原因码，**不写入任何伪造的结果体**（结果 JSON 由 G3 结算阶段提供）。
    pub fn settle_tool(
        &mut self,
        call_id: &str,
        status: ToolStatus,
        error: Option<String>,
    ) -> bool {
        self.settle_tool_result(call_id, status, None, None, error)
    }

    /// 结果落库后的终态结算：除状态与错误码外还写入**UI 摘要**与结果体原文。
    ///
    /// 摘要由 `chat::tools::to_summary` 生成、事件层做一次字段映射；摘要绝不含文件内容。
    /// `result_json` 是刚落库的规范化结果（上下文回放需要，UI 不铺开全文）。
    /// 只接受从开放状态的转移，已终态时幂等返回 false（迟到结果不覆盖真实终态）；
    /// 例外：对 `end_tool_input` 早期解析失败占位（`Failed` 且 `result_json` 为空）：
    /// - 收到 `Failed` 时允许回填落库 `result_json`、详细 `error` 并将 `arguments_json` 对齐为 `"{}"`；
    /// - 收到 `Cancelled`（用户在结算前取消）时允许转 `Cancelled`、清空 `error`/`summary` 并保持 `arguments_json = "{}"`。
    pub fn settle_tool_result(
        &mut self,
        call_id: &str,
        status: ToolStatus,
        summary: Option<ToolSummary>,
        result_json: Option<String>,
        error: Option<String>,
    ) -> bool {
        if !status.is_terminal() {
            return false;
        }
        let root = self.project_root.clone();
        let Some(message) = self.streaming_message_mut() else {
            return false;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return false;
        };
        if call.status.is_terminal() {
            let early_parse_placeholder =
                call.status == ToolStatus::Failed && call.result_json.is_none();
            if early_parse_placeholder && status == ToolStatus::Cancelled {
                call.arguments_json = "{}".to_string();
                call.summary = None;
                call.settle(ToolStatus::Cancelled, None);
                return true;
            }
            let can_backfill_failed = early_parse_placeholder
                && status == ToolStatus::Failed
                && (result_json.is_some() || error.is_some());
            if !can_backfill_failed {
                return false;
            }
            call.arguments_json = "{}".to_string();
        } else if status == ToolStatus::Failed
            && !serde_json::from_str::<serde_json::Value>(&call.arguments_json)
                .is_ok_and(|value| value.is_object())
        {
            // 非对象 JSON（如 `[1,2,3]`）在 `end_tool_input` 未标 `Failed` 时，
            // 结算失败同样把内存参数对齐为安全空对象 `"{}"`（与 DB 一致）。
            call.arguments_json = "{}".to_string();
        }
        call.settle(status, error);
        if let Some(summary) = summary {
            // 结算只拿到**结果侧**摘要（`chat::tools::to_summary` 没有参数），
            // 因此与重载路径共用同一套合并：参数派生值打底、结果侧覆盖。
            // `tool_view_of` 走 `from_arguments().absorb_result_json()`，两条路同口径。
            let from_args = ToolSummary::from_arguments(&call.arguments_json);
            let merged = from_args.absorb_summary(&summary);
            // 与重载路径同口径：空摘要不挂到步骤上，否则会画出一个孤立的空 `└─`。
            call.summary = (!merged.is_empty()).then_some(Box::new(merged));
        }
        if let Some(root) = root.as_deref() {
            call.relativize_paths(root);
        }
        if result_json.is_some() {
            call.result_json = result_json;
        }
        true
    }

    /// 补充写入工具结算时同步给模型的输出文本（与 DB `agent_tool_call.model_output` 同源）。
    pub fn set_tool_model_output(&mut self, call_id: &str, model_output: Option<String>) {
        let Some(model_output) = model_output else {
            return;
        };
        if let Some(message) = self.streaming_message_mut()
            && let Some(call) = message.tool_mut(call_id)
        {
            call.model_output = Some(model_output);
        }
    }

    /// 本次**模型响应**结束（`ResponseFinished`）：只收尾思考与在途工具输入，
    /// 不结束消息、不产生工具结果（`ToolCalls` 与 `TruncatedToolCalls` 均保持消息流式开放等待工具结算）。
    pub fn finish_response(&mut self, stop: ModelStepStop) -> bool {
        let cleared_retry = self.clear_retry();
        // 单步 usage 到此封口：只清临时聚合槽，保留 `pending_step_estimate` 供紧随其后的尾帧
        // `ChatDelta::Usage` 绑定（OpenAI `include_usage` 与 Google 均在 `ResponseFinished` 之后才发 usage）；
        // `pending_step_estimate` 交由下一步 `begin_step` 或整轮 `close_stream` 统一清理。
        self.step_usage = crate::db::chat::Usage::default();
        let now = crate::db::now_ms();
        let root = self.project_root.clone();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        let mut changed = close_open_reasoning(message, now);
        changed |= settle_streaming_tools(message, root.as_deref());
        // `TruncatedToolCalls` 与 `ToolCalls` 一样保持流式消息开放，等待后续零 IO 失败结算。
        let _keep_open = matches!(
            stop,
            ModelStepStop::ToolCalls | ModelStepStop::TruncatedToolCalls
        );
        tracing::trace!(target: "lx::chat", ?stop, "model response finished");
        changed || cleared_retry
    }

    /// 整轮结束：关闭仍开放的思考块并结算未终态工具（不伪造结果）。
    ///
    /// - `Complete`：未结算工具按「结果未知」标 `Interrupted`；
    /// - `Cancelled`：尚未执行的工具标 `Cancelled`；
    /// - `Failed`：同 `Interrupted`（结果未知，绝不伪造成功）。
    pub fn close_stream(&mut self, reason: &crate::chat::events::StopReason) -> bool {
        use crate::chat::events::StopReason;
        let cleared_retry = self.clear_retry();
        self.reset_step_usage();
        let now = crate::db::now_ms();
        let root = self.project_root.clone();
        let Some(message) = self.streaming_message_mut() else {
            return cleared_retry;
        };
        let mut changed = close_open_reasoning(message, now);
        let outcome = match reason {
            StopReason::Complete => OpenToolOutcome::Interrupted,
            StopReason::Cancelled => OpenToolOutcome::Cancelled,
            StopReason::Failed { .. } => OpenToolOutcome::Interrupted,
        };
        changed |= settle_open_tools(message, outcome, root.as_deref());
        changed || cleared_retry
    }
}

/// 关闭消息末尾仍开放的思考块（完成时间只写一次）。
fn close_open_reasoning(message: &mut ChatMessageView, now: i64) -> bool {
    let Some(part) = message.open_reasoning_mut() else {
        return false;
    };
    part.completed_at_ms = Some(now);
    true
}

/// 把仍处在 `InputStreaming` 的工具收尾为 `Pending`（参数完整）或 `Failed`（参数非法）。
///
/// 响应结束时参数流本应已闭合；未闭合说明协议截断，记失败而不执行。
fn settle_streaming_tools(
    message: &mut ChatMessageView,
    project_root: Option<&std::path::Path>,
) -> bool {
    let mut changed = false;
    for step in &mut message.steps {
        let Some(call) = step.tool_mut() else {
            continue;
        };
        if call.status != ToolStatus::InputStreaming {
            continue;
        }
        let accepted = take_arguments(call);
        if !accepted {
            call.fail(TOOL_ARGUMENTS_INVALID_CODE);
        } else if let Some(root) = project_root {
            call.relativize_paths(root);
        }
        changed = true;
    }
    changed
}

/// 取走工具步骤当前的参数字符串并按完整 JSON 校验（成功则转 `Pending`）。
fn take_arguments(call: &mut ToolCallView) -> bool {
    let arguments = std::mem::take(&mut call.arguments_json);
    call.accept_arguments(arguments)
}

/// 整轮结束时把未终态工具标为取消/中断（不写结果体）。
fn settle_open_tools(
    message: &mut ChatMessageView,
    outcome: OpenToolOutcome,
    project_root: Option<&std::path::Path>,
) -> bool {
    let (status, error) = match outcome {
        OpenToolOutcome::Cancelled => (ToolStatus::Cancelled, None),
        OpenToolOutcome::Interrupted => (
            ToolStatus::Interrupted,
            Some(crate::db::chat::INTERRUPTED_ERROR_CODE.to_string()),
        ),
    };
    let mut changed = false;
    for step in &mut message.steps {
        let Some(call) = step.tool_mut() else {
            continue;
        };
        if !call.status.is_open() {
            continue;
        }
        if call.summary.is_none() && !call.arguments_json.is_empty() {
            call.summary = Some(Box::new(ToolSummary::from_arguments(&call.arguments_json)));
        }
        if let Some(root) = project_root {
            call.relativize_paths(root);
        }
        call.settle(status, error.clone());
        changed = true;
    }
    changed
}

/// 断言步骤时间线位置严格单调递增（测试与不变量自检用）。
#[cfg(test)]
pub(crate) fn positions_are_monotonic(steps: &[super::steps::AssistantStepView]) -> bool {
    steps
        .windows(2)
        .all(|pair| pair[0].position() < pair[1].position())
}

#[cfg(test)]
mod tests;

//! 同一响应内相邻只读工具调用的并行批次执行与统一结算。
//!
//! 边界：
//! - 只负责“已按 ordinal 排好的一段只读调用”；分类与分批由 [`super::run_agent_turn`] 决定；
//! - Begin 必须逐个串行完成（事件层按 `MAX(position)+1` 分配工具位置）；
//! - 执行可并发，但 Finish、DB 终态与模型上下文严格按批次原顺序提交；
//! - 取消语义与串行路径一致：已开始执行的调用跑完并记录真实结果；未执行的票据记
//!   `cancelled`，绝不谎报成功。

use std::path::Path;

use futures::future::{BoxFuture, join_all};
use tokio::sync::watch;

use super::context::ModelContext;
use super::{AgentHost, HostError, ReadyToolCall, ToolExecutor, ToolOutcome};
use crate::chat::agent::UNAVAILABLE_CODE;
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure, format_for_model};

/// 单批最多并行的只读调用数。
pub(super) const MAX_PARALLEL_TOOL_CALLS: usize = 4;

/// 批次执行结局：由调用方映射成 `TurnSummary`。
pub(super) enum BatchOutcome {
    /// 全部调用已执行并按 ordinal 结算。
    Completed,
    /// PostToolUse Hook 请求停止本轮（已落库当前调用）。
    Stopped,
    /// 用户取消：已开始的调用已如实落库，未开始的票据已按 `cancelled` 收尾。
    Interrupted,
    /// 持久化/状态机失败：本轮必须停止且不重试。
    Failed(String),
}

/// 执行一批相邻只读调用；`calls` 里的 `allowed` 已由调用方按冻结工具面判定。
pub(super) async fn execute_batch<H, E>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    calls: Vec<(ReadyToolCall, bool)>,
    auto_switched_cwd: Option<(&Path, &Path)>,
    cancel: &watch::Receiver<bool>,
    pending_contexts: &mut Vec<crate::chat::hooks::HookContextPayload>,
) -> BatchOutcome
where
    H: AgentHost,
    E: ToolExecutor,
{
    let cwd = context.cwd().to_path_buf();
    let supports_image_input = executor.supports_image_input();
    let purpose = context.request.purpose;

    // 1) 全部先 begin：任何一个失败都要把已 begin 的票据结算掉，不能留下 pending 行。
    //    Begin 保持模型原始 `arguments_json` 入库（与 `ModelContext` 逐字节一致，不破坏跨轮缓存）。
    let mut begun = Vec::with_capacity(calls.len());
    for (call, allowed) in calls {
        match host.begin_tool(call.clone()).await {
            Ok(ticket) => begun.push((call, ticket, allowed)),
            Err(error) => {
                cancel_tickets(host, begun.into_iter().map(|(_, ticket, _)| ticket)).await;
                return outcome_of(error);
            }
        }
    }
    let batch_len = begun.len();
    if *cancel.borrow() {
        // 已入库 pending 但尚未执行：全部按 cancelled 结算，零 IO。
        cancel_tickets(host, begun.into_iter().map(|(_, ticket, _)| ticket)).await;
        return BatchOutcome::Interrupted;
    }
    if let Some((old_cwd, new_cwd)) = auto_switched_cwd {
        for (call, _, _) in &mut begun {
            super::cwd_switch::relocate_sibling_call_after_auto_switch(call, old_cwd, new_cwd);
        }
    }

    // 1.5) 先做参数级准入闸门检查，再跑 PreToolUse Hook；Hook 改写参数后再次重判。
    let mut pre_blocked: Vec<Option<ToolExecutionResult>> = Vec::with_capacity(begun.len());
    for (call, _ticket, allowed) in &mut begun {
        if !*allowed {
            pre_blocked.push(None);
            continue;
        }
        if let Some(denied) =
            super::admission::check_tool_admission(context, call, executor.mcp_snapshot())
        {
            pre_blocked.push(Some(denied));
            continue;
        }
        let blocked = super::hooks::run_pre_tool_use(
            host,
            purpose,
            context.work_mode,
            call,
            executor.mcp_snapshot(),
            pending_contexts,
        )
        .await;
        if blocked.is_some() {
            pre_blocked.push(blocked);
        } else if let Some(denied) =
            super::admission::check_tool_admission(context, call, executor.mcp_snapshot())
        {
            pre_blocked.push(Some(denied));
        } else {
            pre_blocked.push(None);
        }
    }

    // 2) 并发执行；不允许的调用与被 PreToolUse 阻断的调用直接产出失败结果，绝不进 executor。
    //    仍先走可取消入口：`web_search` 的 Esc 取消必须直达 HTTP 请求。
    let futures: Vec<BoxFuture<'_, ToolExecutionResult>> = begun
        .iter()
        .zip(pre_blocked.iter())
        .map(|((call, ticket, allowed), blocked)| {
            let future: BoxFuture<'_, ToolExecutionResult> = if let Some(res) = blocked {
                Box::pin(std::future::ready(res.clone()))
            } else if *allowed {
                if call.name == crate::chat::tools::MCP_SEARCH_TOOL
                    && let Some(snap) = executor.mcp_snapshot()
                {
                    Box::pin(std::future::ready(
                        super::executor::execute_mcp_search_for_context(context, snap, call),
                    ))
                } else {
                    Box::pin(run_one(executor, &cwd, call, ticket, cancel.clone()))
                }
            } else {
                Box::pin(std::future::ready(disallowed_tool_result(
                    context, &call.name,
                )))
            };
            future
        })
        .collect();
    let results = join_all(futures).await;

    // 3) 按 ordinal 顺序结算（先过 PostToolUse Hook，再 commit_result）。
    let mut interrupted = false;
    let mut stopped_by_hook = false;
    let mut iter = begun.into_iter().zip(pre_blocked).zip(results);
    while let Some((((call, ticket, allowed), blocked), result)) = iter.next() {
        if result.error_code() == Some(ToolErrorCode::Cancelled) {
            let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
            interrupted = true;
            continue;
        }
        let (feedback, should_stop) = if blocked.is_none() && allowed {
            super::hooks::run_post_tool_use(
                host,
                purpose,
                context.work_mode,
                &call,
                executor.mcp_snapshot(),
                &result,
                pending_contexts,
            )
            .await
        } else {
            (None, false)
        };
        if let Err(error) = commit_result_with_notes(
            host,
            context,
            &call,
            ticket,
            result,
            supports_image_input,
            None,
            feedback,
        )
        .await
        {
            settle_remaining(
                host,
                context,
                iter.map(|((b, _), r)| (b, r)),
                supports_image_input,
            )
            .await;
            return outcome_of(error);
        }
        if should_stop {
            stopped_by_hook = true;
        }
    }
    if interrupted {
        return BatchOutcome::Interrupted;
    }
    if stopped_by_hook {
        return BatchOutcome::Stopped;
    }
    tracing::debug!(
        target: "lx::agent",
        batch = batch_len,
        "parallel read-only tool batch settled"
    );
    BatchOutcome::Completed
}

/// 提交失败后尽力结算剩余结果：失败的票据不重试，但其余真实结果必须落库。
///
/// 某个结果落库失败通常是该行自身的问题（例如终态冲突）；把它之后的已执行结果
/// 全部记成 cancelled 会制造假状态。逐条提交，失败只记 warn，最终仍由调用方按
/// 原始错误结束本轮。
async fn settle_remaining<H: AgentHost>(
    host: &mut H,
    context: &mut ModelContext,
    iter: impl Iterator<
        Item = (
            (ReadyToolCall, crate::db::chat::ToolCallTicket, bool),
            ToolExecutionResult,
        ),
    >,
    supports_image_input: bool,
) {
    for ((call, ticket, _), result) in iter {
        if result.error_code() == Some(ToolErrorCode::Cancelled) {
            let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
            continue;
        }
        if let Err(error) =
            commit_result(host, context, &call, ticket, result, supports_image_input).await
        {
            tracing::warn!(
                target: "lx::agent",
                call_id = %call.call_id,
                error = ?error,
                "failed to settle remaining tool result"
            );
        }
    }
}

/// 可取消入口优先（`web_search` / MCP），其余工具回落到带票据的通用执行入口。
async fn run_one<E: ToolExecutor>(
    executor: &E,
    cwd: &Path,
    call: &ReadyToolCall,
    ticket: &crate::db::chat::ToolCallTicket,
    cancel: watch::Receiver<bool>,
) -> ToolExecutionResult {
    match executor.execute_mcp_cancellable(cwd, call, cancel).await {
        Some(result) => result,
        None => executor.execute_tracked(cwd, call, ticket).await,
    }
}

/// 把一次执行结果按固定口径提交：格式化 → 落库终态 → 进入模型上下文。
///
/// 提交失败直接返回 [`HostError`]，调用方必须停止本轮且不重试。
pub(super) async fn commit_result<H: AgentHost>(
    host: &mut H,
    context: &mut ModelContext,
    call: &ReadyToolCall,
    ticket: crate::db::chat::ToolCallTicket,
    result: ToolExecutionResult,
    supports_image_input: bool,
) -> Result<(), HostError> {
    commit_result_with_notes(
        host,
        context,
        call,
        ticket,
        result,
        supports_image_input,
        None,
        None,
    )
    .await
}

/// 工具结果持久化完成后的延迟回放载荷（用于流式执行：先落库，待模型步结束后按 ordinal 组装上下文）。
pub(super) struct DeferredToolReplay {
    pub(super) call_id: String,
    pub(super) model_output: String,
    pub(super) is_error: bool,
    pub(super) images: Vec<crate::chat::events::ModelImage>,
    pub(super) read_observation: Option<super::doom_loop::ReadObservation>,
}

impl DeferredToolReplay {
    /// 将已落库的工具结果写入 `ModelContext`（必须在对应 assistant 消息压入之后调用）。
    pub(super) fn apply_to_context(self, context: &mut ModelContext) {
        if self.is_error {
            context.record_step_failed_call(self.call_id.clone());
        }
        if let Some(obs) = self.read_observation {
            context.record_step_read_observation(self.call_id.clone(), obs);
        }
        context.push_tool_result(&self.call_id, self.model_output, self.is_error, self.images);
    }
}

/// 为写前自动切目录尾注预留总预算空间（`MAX_TOOL_RESULT_REPLAY_BYTES`）后再裁剪基础输出，
/// 计入换行、截断标记与 UTF-8 字符边界；仅当完整尾注确实保留在最终 `model_output` 中时才返回 `Some(note)`。
/// 第三返回值 `base_truncated` 明确指示基础输出 `base` 本身是否发生过截断（不因追加尾注而失真）。
pub(super) fn finalize_with_note_budget(
    base: &str,
    auto_switch_note: Option<&str>,
) -> (String, Option<String>, bool) {
    use crate::chat::context::{MAX_TOOL_RESULT_REPLAY_BYTES, TRUNCATED_MARKER};

    let Some(note) = auto_switch_note.map(str::trim).filter(|s| !s.is_empty()) else {
        let truncated = crate::chat::context::truncate_result_for_replay(base);
        let base_truncated = truncated.len() != base.len();
        return (truncated, None, base_truncated);
    };
    let separator = if base.is_empty() || base.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let total_needed = base.len() + separator.len() + note.len();
    if total_needed <= MAX_TOOL_RESULT_REPLAY_BYTES {
        let mut combined = String::with_capacity(total_needed);
        combined.push_str(base);
        combined.push_str(separator);
        combined.push_str(note);
        return (combined, Some(note.to_string()), false);
    }
    // 尾注本身超过总预算：退回普通截断，绝不宣称完整片段已交付。
    if note.len().saturating_add(1) > MAX_TOOL_RESULT_REPLAY_BYTES {
        let truncated = crate::chat::context::truncate_result_for_replay(base);
        let base_truncated = truncated.len() != base.len();
        return (truncated, None, base_truncated);
    }
    let reserved_for_note = note.len() + 1; // `\n` + note
    let base_budget = MAX_TOOL_RESULT_REPLAY_BYTES.saturating_sub(reserved_for_note);
    let (mut combined, base_truncated) = if base_budget == 0 {
        (String::new(), !base.is_empty())
    } else if base.len() <= base_budget {
        (base.to_string(), false)
    } else if base_budget > TRUNCATED_MARKER.len() {
        let mut end = base_budget - TRUNCATED_MARKER.len();
        while end > 0 && !base.is_char_boundary(end) {
            end -= 1;
        }
        let mut out = base[..end].to_string();
        out.push_str(TRUNCATED_MARKER);
        (out, true)
    } else {
        let mut end = base_budget.min(base.len());
        while end > 0 && !base.is_char_boundary(end) {
            end -= 1;
        }
        (base[..end].to_string(), true)
    };
    if !combined.is_empty() && !combined.ends_with('\n') {
        combined.push('\n');
    }
    combined.push_str(note);
    // 防御性收口：保证总字节严格不超过 `MAX_TOOL_RESULT_REPLAY_BYTES`。
    if combined.len() <= MAX_TOOL_RESULT_REPLAY_BYTES {
        (combined, Some(note.to_string()), base_truncated)
    } else {
        let truncated = crate::chat::context::truncate_result_for_replay(base);
        let fallback_truncated = truncated.len() != base.len();
        (truncated, None, fallback_truncated)
    }
}

/// 仅执行结果格式化、落盘预览/截断与 `host.finish_tool` 持久化，返回延迟回放载荷（不修改 `ModelContext`）。
#[allow(clippy::too_many_arguments)]
pub(super) async fn persist_result_with_notes<H: AgentHost>(
    host: &mut H,
    call: &ReadyToolCall,
    ticket: crate::db::chat::ToolCallTicket,
    result: ToolExecutionResult,
    supports_image_input: bool,
    auto_switch_note: Option<&str>,
    feedback_message: Option<String>,
) -> Result<DeferredToolReplay, HostError> {
    let mut content = format_for_model(&result);
    if let Some(feedback) = feedback_message.as_deref().filter(|s| !s.trim().is_empty()) {
        content.push_str("\n\n[PostToolUse Hook Feedback]: ");
        content.push_str(feedback.trim());
    }
    let is_error = result.is_failure();
    let mut images = tool_result_images(&result);
    if !supports_image_input && !images.is_empty() {
        images.clear();
        content.push_str("\n[image omitted: this model does not support image input]");
    }
    // 第 1 层治理：超过 20 KiB 的非豁免工具输出落盘至会话输出目录，模型仅接收头尾预览与路径。
    // 若 `execute_process` 已在 `rtk`/边界截断前落盘完整原始输出（`content` 已携带落盘路径），
    // 严禁覆写原文件：仍超 20 KiB 时直接引用既有路径生成头尾预览即可。
    let (effective, was_spilled) =
        if let Some(existing_path) = crate::chat::tools::spill::extract_spilled_path(&content) {
            if !crate::chat::tools::spill::is_spill_exempt(&call.name)
                && content.len() > crate::chat::tools::spill::TOOL_OUTPUT_SPILL_THRESHOLD_BYTES
            {
                (
                    crate::chat::tools::spill::format_spilled_preview(
                        std::path::Path::new(existing_path),
                        &content,
                    ),
                    true,
                )
            } else {
                (content, false)
            }
        } else {
            match crate::chat::tools::spill::spill_if_oversized(
                &ticket.session_id,
                &call.call_id,
                &call.name,
                &content,
            ) {
                Some(preview) => (preview, true),
                None => (content, false),
            }
        };
    // 同轮采样与后续历史回放共用同一份已截断的模型文本（DB 存 `model_output`）；
    // 写前自动切目录尾注先预留预算再裁剪基础输出，确保确认保留下来的片段才进入卡片。
    let (model_output, retained_note, base_truncated) =
        finalize_with_note_budget(&effective, auto_switch_note);
    let auto_cwd_update = retained_note.map(|text| super::AutoCwdUpdate {
        synthetic_call_id: crate::chat::tools::cwd::auto_switch_call_id(&call.call_id),
        text,
    });
    // 在结果移交给 `finish_tool` 前提取有效文本文件读取区间（仅真实未截断/未落盘预览样本）。
    let read_observation = if !was_spilled && !base_truncated {
        extract_read_observation(&result)
    } else {
        None
    };
    // 结果必须先落库再进入上下文；落库失败即停止本轮，**不重试写入**。
    host.finish_tool_with_auto_cwd(
        ticket,
        ToolOutcome::Executed(result),
        Some(model_output.clone()),
        auto_cwd_update,
    )
    .await?;
    Ok(DeferredToolReplay {
        call_id: call.call_id.clone(),
        model_output,
        is_error,
        images,
        read_observation,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn commit_result_with_notes<H: AgentHost>(
    host: &mut H,
    context: &mut ModelContext,
    call: &ReadyToolCall,
    ticket: crate::db::chat::ToolCallTicket,
    result: ToolExecutionResult,
    supports_image_input: bool,
    auto_switch_note: Option<&str>,
    feedback_message: Option<String>,
) -> Result<(), HostError> {
    let replay = persist_result_with_notes(
        host,
        call,
        ticket,
        result,
        supports_image_input,
        auto_switch_note,
        feedback_message,
    )
    .await?;
    replay.apply_to_context(context);
    Ok(())
}

/// 从已执行的 `ToolExecutionResult::Read` 中提取可用于重复读取判定的最小范围元数据。
/// 目录、图片、越界空读、缺少版本或单行截断均排除。
fn extract_read_observation(
    result: &ToolExecutionResult,
) -> Option<super::doom_loop::ReadObservation> {
    let ToolExecutionResult::Read {
        path,
        kind: crate::chat::tools::ReadKind::File,
        image: None,
        start_line,
        end_line,
        version: Some(version),
        line_truncated: false,
        offset_past_eof: None,
        ..
    } = result
    else {
        return None;
    };
    let start_line = u64::try_from(*start_line).ok()?;
    let end_line = u64::try_from(*end_line).ok()?;
    if start_line == 0 || end_line < start_line || version.is_empty() {
        return None;
    }
    Some(super::doom_loop::ReadObservation {
        path: path.clone(),
        version: version.clone(),
        start_line,
        end_line,
    })
}

/// 把 host 错误映射成批次结局：只有 `Cancelled` 代表用户中断。
fn outcome_of(error: HostError) -> BatchOutcome {
    match error {
        HostError::Cancelled => BatchOutcome::Interrupted,
        HostError::Failed { code } => BatchOutcome::Failed(code),
    }
}

/// 把未执行的票据按 cancelled 结算；错误只记 debug，不重试。
async fn cancel_tickets<H: AgentHost>(
    host: &mut H,
    tickets: impl Iterator<Item = crate::db::chat::ToolCallTicket>,
) {
    for ticket in tickets {
        if host
            .finish_tool(ticket, ToolOutcome::Cancelled, None)
            .await
            .is_err()
        {
            tracing::debug!(target: "lx::agent", "failed to settle cancelled tool ticket");
        }
    }
}

/// 本轮冻结工具面是否允许该调用（与串行路径同一判定）。
pub(super) fn call_allowed(context: &ModelContext, name: &str) -> bool {
    if context.tools_explicitly_disabled {
        return false;
    }
    if context.request.tools.is_empty() {
        context
            .request
            .tools_surface_at_depth(context.subagent_depth, context.max_subagent_depth)
            .is_some_and(|surface| surface.names().contains(&name))
    } else {
        context.request.tools.iter().any(|decl| decl.name == name)
    }
}

/// 取消时把**尚未开始**的调用记为 `cancelled`（pending → cancelled），绝不执行文件 IO。
pub(super) async fn cancel_unstarted<H, I>(host: &mut H, calls: I)
where
    H: AgentHost,
    I: IntoIterator<Item = ReadyToolCall>,
{
    for call in calls {
        let call_id = call.call_id.clone();
        let Ok(ticket) = host.begin_tool(call).await else {
            tracing::debug!(target: "lx::agent", call_id = %call_id, "cancelled unstarted tool call");
            continue;
        };
        let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
    }
}

/// 工具面不允许的调用：Plan 模式与无工具收尾阶段返回精确模式说明，
/// 不再对 `exec_command` 等主代理工具误报 `subagent tools unavailable`。
pub(super) fn disallowed_tool_result(context: &ModelContext, name: &str) -> ToolExecutionResult {
    if context.tools_explicitly_disabled {
        return ToolFailure::new(
            ToolErrorCode::PermissionDenied,
            "Tool calls are disabled during the final summary step.",
        )
        .into_result(Vec::new());
    }
    if context.work_mode == crate::chat::work_mode::WorkMode::Plan
        && !crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&name)
    {
        let message = match name {
            "exec_command" | "write_stdin" => format!(
                "Tool '{name}' is not available in Plan mode; use 'inspect_command' for read-only checks."
            ),
            "write" | "edit" | crate::chat::tools::APPLY_PATCH_TOOL => {
                format!(
                    "Tool '{name}' is not available in Plan mode; no writable plan documents are bound."
                )
            }
            _ => format!("Tool '{name}' is not available in Plan mode."),
        };
        return ToolFailure::new(ToolErrorCode::PermissionDenied, message).into_result(Vec::new());
    }
    if crate::chat::plan::is_todo_tool_name(name) {
        return ToolFailure::new(
            ToolErrorCode::PermissionDenied,
            format!("Tool '{name}' is disabled in settings."),
        )
        .into_result(Vec::new());
    }
    ToolFailure::new(ToolErrorCode::Io, UNAVAILABLE_CODE).into_result(Vec::new())
}

/// 取工具结果的图片字节（归档路径缺失或读失败时跳过，不阻断工具结果）。
fn tool_result_images(result: &ToolExecutionResult) -> Vec<crate::chat::events::ModelImage> {
    let archived: Vec<&crate::chat::tools::ArchivedImage> = match result {
        ToolExecutionResult::Mcp(mcp) => mcp.images.iter().collect(),
        ToolExecutionResult::Read {
            image: Some(image), ..
        } => vec![image],
        _ => Vec::new(),
    };
    archived
        .into_iter()
        .filter_map(|image| {
            let bytes = std::fs::read(&image.path).ok()?;
            Some(crate::chat::events::ModelImage {
                mime: image.mime.clone(),
                bytes: std::sync::Arc::new(bytes),
            })
        })
        .collect()
}

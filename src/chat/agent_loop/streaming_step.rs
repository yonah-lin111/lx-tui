//! 单步流式模型采样与工具并发调度器（对齐 OpenCode V2 协议确认边界）。
//!
//! 职责边界：
//! - 网络流 future、有界 `confirm_rx`、只读并行执行（上限 4）与写/Shell 串行屏障在同一任务内协作推进；
//! - 任何 `host` / 审批 / 串行工具等待期间，仍持续轮询网络流，不阻塞帧接收也不误触发空闲超时；
//! - 工具完成后立即经 [`super::tool_batch::persist_result_with_notes`] 持久化结果（`finish_tool`），
//!   而将上下文回放载荷缓存在 `persisted_replays` 中，待整步 assistant 消息压入后再按 ordinal 统一回放；
//! - 晚到协议错误或用户取消立即封闭新派发、向在途工具发送协作取消并等待真实回执，保留已完成结果且绝不重跑。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use futures::stream::{FuturesUnordered, StreamExt};
use tokio::sync::{mpsc, watch};

use crate::chat::client::StreamOutcome;
use crate::chat::events::StopReason;
use crate::chat::hooks::HookContextPayload;
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};
use crate::chat::transport::ConfirmedToolCall;
use crate::db::chat::ToolCallTicket;

use super::ready_calls::StepCall;
use super::tool_batch::{self, DeferredToolReplay, MAX_PARALLEL_TOOL_CALLS, call_allowed};
use super::{
    AgentHost, EnterPlanOutcome, HostError, ModelContext, ReadyToolCall, RequestBuildOutcome,
    ToolExecutor, ToolOutcome, admission, can_parallel_call, canonical_list_agents_key, cwd_switch,
    executor, hooks, sandbox_decision,
};

/// 生产路径流式工具确认有界通道容量。
pub(super) const STREAM_CONFIRM_CHANNEL_CAP: usize = 32;

/// 流式步执行期间的中止原因（区别于模型流自身的 `StopReason`）。
pub(super) enum StreamingStepAbort {
    Cancelled,
    HookStopped,
    Failed(String),
}

/// 单步流式调度的完整产出。
pub(super) struct StreamingStepResult {
    pub(super) outcome: StreamOutcome,
    /// 本步是否至少收到过一次协议确认的工具调用（用于锁定第二层半截流重试）。
    pub(super) confirmed_any: bool,
    /// 本步已进入流式调度的 `call_id` 集合（终态核对时跳过，保证零重复执行）。
    pub(super) dispatched_call_ids: HashSet<String>,
    /// 已完成持久化、待步末按 `call_id` 回放进 `ModelContext` 的工具结果。
    pub(super) persisted_replays: HashMap<String, DeferredToolReplay>,
    pub(super) step_hook_contexts: Vec<HookContextPayload>,
    pub(super) auto_switched_cwd: Option<(PathBuf, PathBuf)>,
    pub(super) work_mode_cancel_rest: bool,
    pub(super) work_mode_end_turn: bool,
    pub(super) abort: Option<StreamingStepAbort>,
}

/// 一条已启动的只读并行工具任务产出。
struct ReadCompletion {
    call: ReadyToolCall,
    ticket: ToolCallTicket,
    result: ToolExecutionResult,
    pre_hook_blocked: bool,
}

/// 驱动单次模型流并与之并发调度协议确认的工具调用。
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_streaming_step<H, E, F>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    stream_fut: F,
    confirm_rx: mpsc::Receiver<Vec<ConfirmedToolCall>>,
    cancel: &watch::Receiver<bool>,
    last_list_agents: &mut Option<(String, String)>,
) -> StreamingStepResult
where
    H: AgentHost,
    E: ToolExecutor,
    F: Future<Output = StreamOutcome>,
{
    let mut stream_fut = Box::pin(stream_fut);
    let mut stream_outcome: Option<StreamOutcome> = None;
    let mut confirm_rx = Some(confirm_rx);
    let mut confirm_closed = false;

    let (step_cancel_tx, step_cancel_rx) = watch::channel(*cancel.borrow());
    let mut ext_cancel = cancel.clone();

    let mut confirmed_any = false;
    let mut dispatch_closed = *cancel.borrow();
    if dispatch_closed {
        confirm_rx.take();
        confirm_closed = true;
    }
    let mut seen_call_ids: HashSet<String> = HashSet::new();
    let mut dispatched_call_ids: HashSet<String> = HashSet::new();
    let mut pending_queue: Vec<StepCall> = Vec::new();
    let mut next_expected_ordinal: usize = 0;
    let mut in_flight_reads: FuturesUnordered<
        Pin<Box<dyn Future<Output = ReadCompletion> + Send + '_>>,
    > = FuturesUnordered::new();
    let mut persisted_replays: HashMap<String, DeferredToolReplay> = HashMap::new();
    let mut step_hook_contexts: Vec<HookContextPayload> = Vec::new();
    let mut auto_switched_cwd: Option<(PathBuf, PathBuf)> = None;
    let mut work_mode_cancel_rest = false;
    let mut work_mode_end_turn = false;
    let mut abort: Option<StreamingStepAbort> = None;

    loop {
        // 1. 尝试从 `pending_queue` 派发队首调用（受只读上限 4、写/Shell 串行屏障与连续 ordinal 门控约束）。
        while !dispatch_closed && !pending_queue.is_empty() {
            if !confirm_closed && pending_queue[0].call.ordinal > next_expected_ordinal {
                break;
            }
            let front_is_parallel = can_parallel_call(&pending_queue[0], executor.mcp_snapshot());
            if front_is_parallel {
                if in_flight_reads.len() >= MAX_PARALLEL_TOOL_CALLS {
                    break;
                }
                let step_call = pending_queue.remove(0);
                next_expected_ordinal =
                    next_expected_ordinal.max(step_call.call.ordinal.saturating_add(1));
                dispatched_call_ids.insert(step_call.call.call_id.clone());
                let mut call = step_call.call;
                let ticket_res = drive_with_stream(
                    host.begin_tool(call.clone()),
                    &mut stream_fut,
                    &mut stream_outcome,
                    &mut confirm_rx,
                    &mut confirm_closed,
                    &mut seen_call_ids,
                    &mut pending_queue,
                    &mut confirmed_any,
                    &mut dispatch_closed,
                    &step_cancel_tx,
                    &mut ext_cancel,
                )
                .await;
                let ticket = match ticket_res {
                    Ok(t) => t,
                    Err(HostError::Cancelled) => {
                        close_dispatch(
                            &mut dispatch_closed,
                            &step_cancel_tx,
                            &mut pending_queue,
                            &mut confirm_rx,
                            &mut confirm_closed,
                        );
                        if abort.is_none() {
                            abort = Some(StreamingStepAbort::Cancelled);
                        }
                        break;
                    }
                    Err(HostError::Failed { code }) => {
                        close_dispatch(
                            &mut dispatch_closed,
                            &step_cancel_tx,
                            &mut pending_queue,
                            &mut confirm_rx,
                            &mut confirm_closed,
                        );
                        if abort.is_none() {
                            abort = Some(StreamingStepAbort::Failed(code));
                        }
                        break;
                    }
                };
                if dispatch_closed || *step_cancel_rx.borrow() {
                    let _ = drive_with_stream(
                        host.finish_tool(ticket, ToolOutcome::Cancelled, None),
                        &mut stream_fut,
                        &mut stream_outcome,
                        &mut confirm_rx,
                        &mut confirm_closed,
                        &mut seen_call_ids,
                        &mut pending_queue,
                        &mut confirmed_any,
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut ext_cancel,
                    )
                    .await;
                    break;
                }
                if let Some((ref old_cwd, ref new_cwd)) = auto_switched_cwd {
                    cwd_switch::relocate_sibling_call_after_auto_switch(
                        &mut call, old_cwd, new_cwd,
                    );
                }
                // 准入与 PreToolUse 检查（改写后复检，不绕过权限边界）。
                let allowed = call_allowed(context, &call.name);
                let mut pre_hook_blocked = false;
                let immediate_result = if !allowed {
                    Some(tool_batch::disallowed_tool_result(context, &call.name))
                } else if let Some(denied) =
                    admission::check_tool_admission(context, &call, executor.mcp_snapshot())
                {
                    pre_hook_blocked = true;
                    Some(denied)
                } else if let Some(blocked) = drive_with_stream(
                    hooks::run_pre_tool_use(
                        host,
                        context.request.purpose,
                        context.work_mode,
                        &mut call,
                        executor.mcp_snapshot(),
                        &mut step_hook_contexts,
                    ),
                    &mut stream_fut,
                    &mut stream_outcome,
                    &mut confirm_rx,
                    &mut confirm_closed,
                    &mut seen_call_ids,
                    &mut pending_queue,
                    &mut confirmed_any,
                    &mut dispatch_closed,
                    &step_cancel_tx,
                    &mut ext_cancel,
                )
                .await
                {
                    pre_hook_blocked = true;
                    Some(blocked)
                } else if let Some(denied) =
                    admission::check_tool_admission(context, &call, executor.mcp_snapshot())
                {
                    pre_hook_blocked = true;
                    Some(denied)
                } else if call.name == crate::chat::tools::MCP_SEARCH_TOOL
                    && let Some(snap) = executor.mcp_snapshot()
                {
                    Some(executor::execute_mcp_search_for_context(
                        context, snap, &call,
                    ))
                } else {
                    None
                };

                if dispatch_closed || *step_cancel_rx.borrow() {
                    let _ = drive_with_stream(
                        host.finish_tool(ticket, ToolOutcome::Cancelled, None),
                        &mut stream_fut,
                        &mut stream_outcome,
                        &mut confirm_rx,
                        &mut confirm_closed,
                        &mut seen_call_ids,
                        &mut pending_queue,
                        &mut confirmed_any,
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut ext_cancel,
                    )
                    .await;
                    break;
                }

                if let Some(res) = immediate_result {
                    let call_id = call.call_id.clone();
                    let persist_res = drive_with_stream(
                        tool_batch::persist_result_with_notes(
                            host,
                            &call,
                            ticket,
                            res,
                            executor.supports_image_input(),
                            None,
                            None,
                        ),
                        &mut stream_fut,
                        &mut stream_outcome,
                        &mut confirm_rx,
                        &mut confirm_closed,
                        &mut seen_call_ids,
                        &mut pending_queue,
                        &mut confirmed_any,
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut ext_cancel,
                    )
                    .await;
                    match persist_res {
                        Ok(replay) => {
                            persisted_replays.insert(call_id, replay);
                        }
                        Err(HostError::Cancelled) => {
                            close_dispatch(
                                &mut dispatch_closed,
                                &step_cancel_tx,
                                &mut pending_queue,
                                &mut confirm_rx,
                                &mut confirm_closed,
                            );
                            if abort.is_none() {
                                abort = Some(StreamingStepAbort::Cancelled);
                            }
                            break;
                        }
                        Err(HostError::Failed { code }) => {
                            close_dispatch(
                                &mut dispatch_closed,
                                &step_cancel_tx,
                                &mut pending_queue,
                                &mut confirm_rx,
                                &mut confirm_closed,
                            );
                            if abort.is_none() {
                                abort = Some(StreamingStepAbort::Failed(code));
                            }
                            break;
                        }
                    }
                } else {
                    let cwd = context.cwd().to_path_buf();
                    let cancel_rx = step_cancel_rx.clone();
                    in_flight_reads.push(Box::pin(async move {
                        let result = if let Some(mcp_res) = executor
                            .execute_mcp_cancellable(&cwd, &call, cancel_rx)
                            .await
                        {
                            mcp_res
                        } else {
                            executor.execute_tracked(&cwd, &call, &ticket).await
                        };
                        ReadCompletion {
                            call,
                            ticket,
                            result,
                            pre_hook_blocked,
                        }
                    }));
                }
            } else {
                // 写文件 / Shell / 控制 / 畸形调用：串行屏障，必须等此前所有在途只读完成。
                if !in_flight_reads.is_empty() {
                    break;
                }
                let step_call = pending_queue.remove(0);
                next_expected_ordinal =
                    next_expected_ordinal.max(step_call.call.ordinal.saturating_add(1));
                dispatched_call_ids.insert(step_call.call.call_id.clone());
                let serial_outcome = execute_serial_streaming_call(
                    host,
                    context,
                    executor,
                    step_call,
                    &mut stream_fut,
                    &mut stream_outcome,
                    &mut confirm_rx,
                    &mut confirm_closed,
                    &mut seen_call_ids,
                    &mut pending_queue,
                    &mut confirmed_any,
                    &mut dispatch_closed,
                    &step_cancel_tx,
                    &step_cancel_rx,
                    &mut ext_cancel,
                    &mut step_hook_contexts,
                    &mut auto_switched_cwd,
                    last_list_agents,
                    &mut persisted_replays,
                    &mut work_mode_cancel_rest,
                    &mut work_mode_end_turn,
                )
                .await;
                if let Some(serial_abort) = serial_outcome {
                    close_dispatch(
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut pending_queue,
                        &mut confirm_rx,
                        &mut confirm_closed,
                    );
                    if abort.is_none() {
                        abort = Some(serial_abort);
                    }
                    break;
                }
                if work_mode_cancel_rest || work_mode_end_turn {
                    close_dispatch(
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut pending_queue,
                        &mut confirm_rx,
                        &mut confirm_closed,
                    );
                    break;
                }
            }
        }

        // 2. 检查是否满足本步收尾条件：流已结束 + 所有在途工具已结算 +（队列空或已封闭派发）。
        if stream_outcome.is_some()
            && in_flight_reads.is_empty()
            && (dispatch_closed || pending_queue.is_empty())
        {
            break;
        }

        // 3. 在单任务内并发等待：模型流完成、新确认工具到达、在途只读完成、或外部取消。
        tokio::select! {
            biased;
            _ = wait_ext_cancel(&mut ext_cancel), if !dispatch_closed => {
                close_dispatch(
                    &mut dispatch_closed,
                    &step_cancel_tx,
                    &mut pending_queue,
                    &mut confirm_rx,
                    &mut confirm_closed,
                );
                if abort.is_none() {
                    abort = Some(StreamingStepAbort::Cancelled);
                }
            }
            Some(done) = in_flight_reads.next(), if !in_flight_reads.is_empty() => {
                let finish_abort = settle_read_completion(
                    host,
                    context,
                    executor,
                    done,
                    &mut stream_fut,
                    &mut stream_outcome,
                    &mut confirm_rx,
                    &mut confirm_closed,
                    &mut seen_call_ids,
                    &mut pending_queue,
                    &mut confirmed_any,
                    &mut dispatch_closed,
                    &step_cancel_tx,
                    &mut ext_cancel,
                    &mut step_hook_contexts,
                    &mut persisted_replays,
                )
                .await;
                if let Some(err) = finish_abort {
                    close_dispatch(
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut pending_queue,
                        &mut confirm_rx,
                        &mut confirm_closed,
                    );
                    if abort.is_none() {
                        abort = Some(err);
                    }
                }
            }
            outcome = &mut stream_fut, if stream_outcome.is_none() => {
                let failed_or_cancelled = matches!(
                    outcome.stop,
                    StopReason::Failed { .. } | StopReason::Cancelled
                );
                stream_outcome = Some(outcome);
                if failed_or_cancelled {
                    close_dispatch(
                        &mut dispatch_closed,
                        &step_cancel_tx,
                        &mut pending_queue,
                        &mut confirm_rx,
                        &mut confirm_closed,
                    );
                }
            }
            batch = recv_confirmed(&mut confirm_rx), if !confirm_closed && !dispatch_closed => {
                match batch {
                    Some(calls) => {
                        ingest_confirmed_batch(
                            calls,
                            &mut seen_call_ids,
                            &mut pending_queue,
                            &mut confirmed_any,
                        );
                    }
                    None => {
                        confirm_rx.take();
                        confirm_closed = true;
                    }
                }
            }
        }
    }

    // 离开主循环前确保释放 `confirm_rx`，避免 `stream_fut` 在任何中止路径下阻塞于 `confirm_tx.send()`。
    confirm_rx.take();
    let outcome = match stream_outcome {
        Some(outcome) => outcome,
        None => stream_fut.await,
    };

    StreamingStepResult {
        outcome,
        confirmed_any,
        dispatched_call_ids,
        persisted_replays,
        step_hook_contexts,
        auto_switched_cwd,
        work_mode_cancel_rest,
        work_mode_end_turn,
        abort,
    }
}

/// 在等待任意 host/审批/串行工具 future 期间，持续并发轮询模型流与确认通道。
#[allow(clippy::too_many_arguments)]
async fn drive_with_stream<T, FHost, FStream>(
    host_fut: FHost,
    stream_fut: &mut Pin<Box<FStream>>,
    stream_outcome: &mut Option<StreamOutcome>,
    confirm_rx: &mut Option<mpsc::Receiver<Vec<ConfirmedToolCall>>>,
    confirm_closed: &mut bool,
    seen_call_ids: &mut HashSet<String>,
    pending_queue: &mut Vec<StepCall>,
    confirmed_any: &mut bool,
    dispatch_closed: &mut bool,
    step_cancel_tx: &watch::Sender<bool>,
    ext_cancel: &mut watch::Receiver<bool>,
) -> T
where
    FHost: Future<Output = T>,
    FStream: Future<Output = StreamOutcome>,
{
    tokio::pin!(host_fut);
    loop {
        tokio::select! {
            biased;
            res = &mut host_fut => return res,
            _ = wait_ext_cancel(ext_cancel), if !*dispatch_closed => {
                close_dispatch(
                    dispatch_closed,
                    step_cancel_tx,
                    pending_queue,
                    confirm_rx,
                    confirm_closed,
                );
            }
            outcome = stream_fut.as_mut(), if stream_outcome.is_none() => {
                let failed_or_cancelled = matches!(
                    outcome.stop,
                    StopReason::Failed { .. } | StopReason::Cancelled
                );
                *stream_outcome = Some(outcome);
                if failed_or_cancelled {
                    close_dispatch(
                        dispatch_closed,
                        step_cancel_tx,
                        pending_queue,
                        confirm_rx,
                        confirm_closed,
                    );
                }
            }
            batch = recv_confirmed(confirm_rx), if !*confirm_closed && !*dispatch_closed => {
                match batch {
                    Some(calls) => {
                        ingest_confirmed_batch(calls, seen_call_ids, pending_queue, confirmed_any);
                    }
                    None => {
                        confirm_rx.take();
                        *confirm_closed = true;
                    }
                }
            }
        }
    }
}

async fn recv_confirmed(
    confirm_rx: &mut Option<mpsc::Receiver<Vec<ConfirmedToolCall>>>,
) -> Option<Vec<ConfirmedToolCall>> {
    match confirm_rx.as_mut() {
        Some(rx) => rx.recv().await,
        None => None,
    }
}

fn close_dispatch(
    dispatch_closed: &mut bool,
    step_cancel_tx: &watch::Sender<bool>,
    pending_queue: &mut Vec<StepCall>,
    confirm_rx: &mut Option<mpsc::Receiver<Vec<ConfirmedToolCall>>>,
    confirm_closed: &mut bool,
) {
    *dispatch_closed = true;
    let _ = step_cancel_tx.send(true);
    pending_queue.clear();
    // 立即释放接收端，解除上游 `confirm_tx.send().await` 背压，杜绝非 `ext_cancel` 中止死锁。
    confirm_rx.take();
    *confirm_closed = true;
}

fn ingest_confirmed_batch(
    calls: Vec<ConfirmedToolCall>,
    seen_call_ids: &mut HashSet<String>,
    pending_queue: &mut Vec<StepCall>,
    confirmed_any: &mut bool,
) {
    for confirmed in calls {
        *confirmed_any = true;
        if !seen_call_ids.insert(confirmed.call_id.clone()) {
            continue;
        }
        let step_call = StepCall::from_confirmed(confirmed);
        let pos = pending_queue
            .iter()
            .position(|existing| existing.call.ordinal > step_call.call.ordinal)
            .unwrap_or(pending_queue.len());
        pending_queue.insert(pos, step_call);
    }
}

async fn wait_ext_cancel(cancel: &mut watch::Receiver<bool>) {
    if *cancel.borrow() {
        return;
    }
    loop {
        match cancel.changed().await {
            Ok(()) => {
                if *cancel.borrow_and_update() {
                    return;
                }
            }
            Err(_) => std::future::pending::<()>().await,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn settle_read_completion<H, E, FStream>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    done: ReadCompletion,
    stream_fut: &mut Pin<Box<FStream>>,
    stream_outcome: &mut Option<StreamOutcome>,
    confirm_rx: &mut Option<mpsc::Receiver<Vec<ConfirmedToolCall>>>,
    confirm_closed: &mut bool,
    seen_call_ids: &mut HashSet<String>,
    pending_queue: &mut Vec<StepCall>,
    confirmed_any: &mut bool,
    dispatch_closed: &mut bool,
    step_cancel_tx: &watch::Sender<bool>,
    ext_cancel: &mut watch::Receiver<bool>,
    step_hook_contexts: &mut Vec<HookContextPayload>,
    persisted_replays: &mut HashMap<String, DeferredToolReplay>,
) -> Option<StreamingStepAbort>
where
    H: AgentHost,
    E: ToolExecutor,
    FStream: Future<Output = StreamOutcome>,
{
    if done.result.error_code() == Some(ToolErrorCode::Cancelled) {
        let _ = drive_with_stream(
            host.finish_tool(done.ticket, ToolOutcome::Cancelled, None),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await;
        return Some(StreamingStepAbort::Cancelled);
    }
    let (post_feedback, post_should_stop) = if !done.pre_hook_blocked {
        drive_with_stream(
            hooks::run_post_tool_use(
                host,
                context.request.purpose,
                context.work_mode,
                &done.call,
                executor.mcp_snapshot(),
                &done.result,
                step_hook_contexts,
            ),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await
    } else {
        (None, false)
    };
    let call_id = done.call.call_id.clone();
    let persist_res = drive_with_stream(
        tool_batch::persist_result_with_notes(
            host,
            &done.call,
            done.ticket,
            done.result,
            executor.supports_image_input(),
            None,
            post_feedback,
        ),
        stream_fut,
        stream_outcome,
        confirm_rx,
        confirm_closed,
        seen_call_ids,
        pending_queue,
        confirmed_any,
        dispatch_closed,
        step_cancel_tx,
        ext_cancel,
    )
    .await;
    match persist_res {
        Ok(replay) => {
            persisted_replays.insert(call_id, replay);
            if post_should_stop {
                Some(StreamingStepAbort::HookStopped)
            } else {
                None
            }
        }
        Err(HostError::Cancelled) => Some(StreamingStepAbort::Cancelled),
        Err(HostError::Failed { code }) => Some(StreamingStepAbort::Failed(code)),
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_serial_streaming_call<H, E, FStream>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    step_call: StepCall,
    stream_fut: &mut Pin<Box<FStream>>,
    stream_outcome: &mut Option<StreamOutcome>,
    confirm_rx: &mut Option<mpsc::Receiver<Vec<ConfirmedToolCall>>>,
    confirm_closed: &mut bool,
    seen_call_ids: &mut HashSet<String>,
    pending_queue: &mut Vec<StepCall>,
    confirmed_any: &mut bool,
    dispatch_closed: &mut bool,
    step_cancel_tx: &watch::Sender<bool>,
    step_cancel_rx: &watch::Receiver<bool>,
    ext_cancel: &mut watch::Receiver<bool>,
    step_hook_contexts: &mut Vec<HookContextPayload>,
    auto_switched_cwd: &mut Option<(PathBuf, PathBuf)>,
    last_list_agents: &mut Option<(String, String)>,
    persisted_replays: &mut HashMap<String, DeferredToolReplay>,
    work_mode_cancel_rest: &mut bool,
    work_mode_end_turn: &mut bool,
) -> Option<StreamingStepAbort>
where
    H: AgentHost,
    E: ToolExecutor,
    FStream: Future<Output = StreamOutcome>,
{
    let mut call = step_call.call;
    let malformed_error = step_call.malformed_error;
    let ticket = match drive_with_stream(
        host.begin_tool(call.clone()),
        stream_fut,
        stream_outcome,
        confirm_rx,
        confirm_closed,
        seen_call_ids,
        pending_queue,
        confirmed_any,
        dispatch_closed,
        step_cancel_tx,
        ext_cancel,
    )
    .await
    {
        Ok(ticket) => ticket,
        Err(HostError::Cancelled) => return Some(StreamingStepAbort::Cancelled),
        Err(HostError::Failed { code }) => return Some(StreamingStepAbort::Failed(code)),
    };
    if *dispatch_closed || *step_cancel_rx.borrow() {
        let _ = drive_with_stream(
            host.finish_tool(ticket, ToolOutcome::Cancelled, None),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await;
        return Some(StreamingStepAbort::Cancelled);
    }
    if let Some((ref old_cwd, ref new_cwd)) = *auto_switched_cwd {
        cwd_switch::relocate_sibling_call_after_auto_switch(&mut call, old_cwd, new_cwd);
    }
    let allowed = call_allowed(context, &call.name);
    let is_control_tool = crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&call.name.as_str());
    let mut pre_hook_blocked = false;
    let mut auto_switch_note: Option<String> = None;

    let result = if is_control_tool && context.is_subagent() && !context.can_delegate() {
        let code = if call.name == "spawn_agent"
            && matches!(
                context.request.purpose,
                crate::chat::events::RequestPurpose::Subagent(role)
                    if role.base() == crate::chat::agent::BaseRole::Executor
            ) {
            crate::chat::agent::DEPTH_LIMIT_REACHED_CODE
        } else {
            crate::chat::agent::UNAVAILABLE_CODE
        };
        ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
    } else if !allowed {
        tool_batch::disallowed_tool_result(context, &call.name)
    } else if let Some(err_msg) = malformed_error {
        ToolFailure::new(ToolErrorCode::InvalidArguments, err_msg).into_result(Vec::new())
    } else if let Some(denied) =
        admission::check_tool_admission(context, &call, executor.mcp_snapshot())
    {
        pre_hook_blocked = true;
        denied
    } else if let Some(blocked) = drive_with_stream(
        hooks::run_pre_tool_use(
            host,
            context.request.purpose,
            context.work_mode,
            &mut call,
            executor.mcp_snapshot(),
            step_hook_contexts,
        ),
        stream_fut,
        stream_outcome,
        confirm_rx,
        confirm_closed,
        seen_call_ids,
        pending_queue,
        confirmed_any,
        dispatch_closed,
        step_cancel_tx,
        ext_cancel,
    )
    .await
    {
        pre_hook_blocked = true;
        blocked
    } else if *dispatch_closed || *step_cancel_rx.borrow() {
        let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
        return Some(StreamingStepAbort::Cancelled);
    } else if let Some(denied) =
        admission::check_tool_admission(context, &call, executor.mcp_snapshot())
    {
        pre_hook_blocked = true;
        denied
    } else if call.name == crate::chat::tools::MCP_SEARCH_TOOL
        && let Some(snap) = executor.mcp_snapshot()
    {
        executor::execute_mcp_search_for_context(context, snap, &call)
    } else if call.name == crate::chat::hybrid::HYBRID_TOOL_NAME {
        let args: serde_json::Value =
            serde_json::from_str(&call.arguments_json).unwrap_or(serde_json::Value::Null);
        match crate::chat::hybrid::parse::parse_hybrid_op(&args) {
            Err(message) => ToolFailure::invalid(message).into_result(Vec::new()),
            Ok(op) => match drive_with_stream(
                host.hybrid_agent(call.call_id.clone(), op),
                stream_fut,
                stream_outcome,
                confirm_rx,
                confirm_closed,
                seen_call_ids,
                pending_queue,
                confirmed_any,
                dispatch_closed,
                step_cancel_tx,
                ext_cancel,
            )
            .await
            {
                Ok(outcome) => ToolExecutionResult::Hybrid(Box::new(outcome)),
                Err(HostError::Cancelled) => {
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    return Some(StreamingStepAbort::Cancelled);
                }
                Err(HostError::Failed { code }) => {
                    ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                }
            },
        }
    } else if let Some(parsed) = crate::chat::agent::parse_control(&call.name, &call.arguments_json)
    {
        match parsed {
            Err(failure) => failure.into_result(Vec::new()),
            Ok(op) => match drive_with_stream(
                host.subagent_with_call(Some(call.call_id.clone()), op),
                stream_fut,
                stream_outcome,
                confirm_rx,
                confirm_closed,
                seen_call_ids,
                pending_queue,
                confirmed_any,
                dispatch_closed,
                step_cancel_tx,
                ext_cancel,
            )
            .await
            {
                Ok(outcome) => {
                    let res = outcome.into_result();
                    if call.name == "list_agents" {
                        let query_key = canonical_list_agents_key(&call.arguments_json);
                        let rendered = crate::chat::tools::format_for_model(&res);
                        let key_pair = (query_key, rendered);
                        if last_list_agents.as_ref() == Some(&key_pair) {
                            ToolExecutionResult::Subagent(Box::new(
                                crate::chat::agent::SubagentOutcome::ListedUnchanged {
                                    summary: "Agent states are unchanged since your previous list_agents call. Do not poll; results arrive automatically via <background-result>. Continue independent work or end your turn.".into(),
                                },
                            ))
                        } else {
                            *last_list_agents = Some(key_pair);
                            res
                        }
                    } else {
                        res
                    }
                }
                Err(HostError::Cancelled) => {
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    return Some(StreamingStepAbort::Cancelled);
                }
                Err(HostError::Failed { code }) => {
                    ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                }
            },
        }
    } else if call.name == crate::chat::tools::ask::ASK_TOOL {
        match crate::chat::tools::ask::parse_arguments(&call.arguments_json) {
            Err(failure) => failure.into_result(Vec::new()),
            Ok(questions) => match drive_with_stream(
                host.ask_user(call.call_id.clone(), questions.clone()),
                stream_fut,
                stream_outcome,
                confirm_rx,
                confirm_closed,
                seen_call_ids,
                pending_queue,
                confirmed_any,
                dispatch_closed,
                step_cancel_tx,
                ext_cancel,
            )
            .await
            {
                Ok(submission) => crate::chat::tools::ask::answered_result(&questions, &submission),
                Err(HostError::Cancelled) => {
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    return Some(StreamingStepAbort::Cancelled);
                }
                Err(HostError::Failed { code }) => {
                    let failure =
                        ToolFailure::new(ToolErrorCode::Io, code.clone()).into_result(Vec::new());
                    let _ = host
                        .finish_tool(ticket, ToolOutcome::Executed(failure), None)
                        .await;
                    return Some(StreamingStepAbort::Failed(code));
                }
            },
        }
    } else if call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL {
        match crate::chat::tools::ask::parse_async_arguments(&call.arguments_json) {
            Err(failure) => failure.into_result(Vec::new()),
            Ok(questions) => match drive_with_stream(
                host.ask_user_async(call.call_id.clone(), questions.clone()),
                stream_fut,
                stream_outcome,
                confirm_rx,
                confirm_closed,
                seen_call_ids,
                pending_queue,
                confirmed_any,
                dispatch_closed,
                step_cancel_tx,
                ext_cancel,
            )
            .await
            {
                Ok(()) => crate::chat::tools::ask::async_accepted_result(&questions, &call.call_id),
                Err(HostError::Cancelled) => {
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    return Some(StreamingStepAbort::Cancelled);
                }
                Err(HostError::Failed { code }) => {
                    ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                }
            },
        }
    } else if call.name == crate::chat::work_mode::ENTER_PLAN_TOOL
        || call.name == crate::chat::work_mode::BIND_PLAN_DOCS_TOOL
    {
        let is_bind_only = call.name == crate::chat::work_mode::BIND_PLAN_DOCS_TOOL;
        let parsed = if is_bind_only {
            crate::chat::work_mode::parse_bind_plan_docs_args(&call.arguments_json)
        } else {
            crate::chat::work_mode::parse_enter_plan_args(&call.arguments_json)
        };
        match parsed {
            Err(msg) => {
                ToolFailure::new(ToolErrorCode::InvalidArguments, msg).into_result(Vec::new())
            }
            Ok(args) => {
                let reason = args.reason.clone();
                match drive_with_stream(
                    host.enter_plan(call.call_id.clone(), args),
                    stream_fut,
                    stream_outcome,
                    confirm_rx,
                    confirm_closed,
                    seen_call_ids,
                    pending_queue,
                    confirmed_any,
                    dispatch_closed,
                    step_cancel_tx,
                    ext_cancel,
                )
                .await
                {
                    Ok(EnterPlanOutcome::Entered {
                        snapshot,
                        bound_docs,
                    }) => {
                        context.work_mode = snapshot.mode;
                        context.work_mode_epoch = snapshot.epoch;
                        context.plan_bound_docs = bound_docs.clone();
                        let empty_mcp = crate::mcp::McpToolSnapshot::default();
                        let live_mcp = executor.mcp_snapshot().unwrap_or(&empty_mcp);
                        *work_mode_cancel_rest = true;
                        let summary = if bound_docs.is_empty() {
                            "Plan mode active (no bound documents). Write tools are disabled until you bind plan documents via bind_plan_docs(files=[...]) or the user approves your proposal via request_build.".to_string()
                        } else {
                            format!(
                                "Plan mode active (bound documents: {}). Write tools are unlocked ONLY for those bound documents until the user approves your plan via request_build.",
                                bound_docs.join(", ")
                            )
                        };
                        if snapshot.mode == crate::chat::work_mode::WorkMode::Plan {
                            context.push_user_context(format!(
                                "<turn_context><runtime_context>\nWork mode epoch: {}.\n{}\n</runtime_context></turn_context>",
                                snapshot.epoch,
                                crate::chat::work_mode::render_plan_mode_context_with_tools(
                                    &bound_docs,
                                    context.plan_mode_config(),
                                    live_mcp,
                                )
                            ));
                        }
                        let action = if is_bind_only {
                            crate::chat::work_mode::BIND_PLAN_DOCS_TOOL
                        } else {
                            crate::chat::work_mode::ENTER_PLAN_TOOL
                        };
                        ToolExecutionResult::WorkMode {
                            action,
                            summary,
                            detail: crate::chat::work_mode::WorkModeToolDetail::EnterPlan {
                                reason,
                                bound_docs,
                            },
                        }
                    }
                    Ok(EnterPlanOutcome::Blocked { reason }) => {
                        *work_mode_cancel_rest = true;
                        ToolFailure::new(ToolErrorCode::PermissionDenied, reason)
                            .into_result(Vec::new())
                    }
                    Err(HostError::Cancelled) => {
                        let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                        return Some(StreamingStepAbort::Cancelled);
                    }
                    Err(HostError::Failed { code }) => {
                        *work_mode_cancel_rest = true;
                        ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                    }
                }
            }
        }
    } else if call.name == crate::chat::work_mode::REQUEST_BUILD_TOOL {
        match crate::chat::work_mode::parse_request_build_args(&call.arguments_json) {
            Err(msg) => {
                ToolFailure::new(ToolErrorCode::InvalidArguments, msg).into_result(Vec::new())
            }
            Ok(args) => {
                match drive_with_stream(
                    host.request_build(call.call_id.clone(), args),
                    stream_fut,
                    stream_outcome,
                    confirm_rx,
                    confirm_closed,
                    seen_call_ids,
                    pending_queue,
                    confirmed_any,
                    dispatch_closed,
                    step_cancel_tx,
                    ext_cancel,
                )
                .await
                {
                    Ok(RequestBuildOutcome::Submitted {
                        content_version,
                        summary,
                        title,
                        files,
                        proposal,
                        ..
                    }) => {
                        *work_mode_end_turn = true;
                        ToolExecutionResult::WorkMode {
                            action: crate::chat::work_mode::REQUEST_BUILD_TOOL,
                            summary,
                            detail: crate::chat::work_mode::WorkModeToolDetail::RequestBuild {
                                title,
                                files,
                                proposal,
                                content_version: Some(content_version),
                            },
                        }
                    }
                    Ok(RequestBuildOutcome::Rejected { reason }) => {
                        ToolFailure::new(ToolErrorCode::InvalidArguments, reason)
                            .into_result(Vec::new())
                    }
                    Err(HostError::Cancelled) => {
                        let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                        return Some(StreamingStepAbort::Cancelled);
                    }
                    Err(HostError::Failed { code }) => {
                        ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                    }
                }
            }
        }
    } else if call.name == "change_directory" {
        match drive_with_stream(
            cwd_switch::execute(host, context, executor, &call),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await
        {
            cwd_switch::ChangeDirectoryStep::Completed(result) => {
                if matches!(
                    result,
                    ToolExecutionResult::ChangeDirectory { changed: true, .. }
                ) {
                    *auto_switched_cwd = None;
                }
                result
            }
            cwd_switch::ChangeDirectoryStep::Cancelled => {
                let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                return Some(StreamingStepAbort::Cancelled);
            }
        }
    } else if call.name == "write" || crate::chat::tools::is_edit_tool_name(&call.name) {
        let (res, note, switched) = drive_with_stream(
            cwd_switch::execute_write_or_edit(host, context, executor, &mut call, &ticket),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await;
        if let Some((from, to)) = switched {
            let origin = auto_switched_cwd
                .as_ref()
                .map_or(from, |(first_from, _)| first_from.clone());
            *auto_switched_cwd = Some((origin, to));
        }
        auto_switch_note = note;
        res
    } else if let Some(result) = drive_with_stream(
        executor.execute_mcp_cancellable(context.cwd(), &call, step_cancel_rx.clone()),
        stream_fut,
        stream_outcome,
        confirm_rx,
        confirm_closed,
        seen_call_ids,
        pending_queue,
        confirmed_any,
        dispatch_closed,
        step_cancel_tx,
        ext_cancel,
    )
    .await
    {
        result
    } else {
        let exec_policy = crate::chat::exec_policy::current_policy();
        let override_res = drive_with_stream(
            sandbox_decision::override_for(host, executor, &call, context.cwd(), &exec_policy),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await;
        // 审批等待期间若收到晚到协议冲突或取消，禁止启动旧票据！
        if *dispatch_closed || *step_cancel_rx.borrow() {
            let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
            return Some(StreamingStepAbort::Cancelled);
        }
        let (result, applied_override) = match override_res {
            Ok(sandbox) => (
                drive_with_stream(
                    executor.execute_tracked_sandboxed(
                        context.cwd(),
                        &call,
                        &ticket,
                        sandbox.clone(),
                    ),
                    stream_fut,
                    stream_outcome,
                    confirm_rx,
                    confirm_closed,
                    seen_call_ids,
                    pending_queue,
                    confirmed_any,
                    dispatch_closed,
                    step_cancel_tx,
                    ext_cancel,
                )
                .await,
                Some(sandbox),
            ),
            Err(result) => (result, None),
        };
        if *dispatch_closed || *step_cancel_rx.borrow() {
            result
        } else {
            drive_with_stream(
                sandbox_decision::maybe_retry_on_denial(
                    host,
                    executor,
                    &call,
                    &ticket,
                    context.cwd(),
                    applied_override.as_ref(),
                    result,
                ),
                stream_fut,
                stream_outcome,
                confirm_rx,
                confirm_closed,
                seen_call_ids,
                pending_queue,
                confirmed_any,
                dispatch_closed,
                step_cancel_tx,
                ext_cancel,
            )
            .await
        }
    };

    if result.error_code() == Some(ToolErrorCode::Cancelled) {
        let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
        return Some(StreamingStepAbort::Cancelled);
    }
    let (post_feedback, post_should_stop) = if !pre_hook_blocked {
        drive_with_stream(
            hooks::run_post_tool_use(
                host,
                context.request.purpose,
                context.work_mode,
                &call,
                executor.mcp_snapshot(),
                &result,
                step_hook_contexts,
            ),
            stream_fut,
            stream_outcome,
            confirm_rx,
            confirm_closed,
            seen_call_ids,
            pending_queue,
            confirmed_any,
            dispatch_closed,
            step_cancel_tx,
            ext_cancel,
        )
        .await
    } else {
        (None, false)
    };
    let call_id = call.call_id.clone();
    match drive_with_stream(
        tool_batch::persist_result_with_notes(
            host,
            &call,
            ticket,
            result,
            executor.supports_image_input(),
            auto_switch_note.as_deref(),
            post_feedback,
        ),
        stream_fut,
        stream_outcome,
        confirm_rx,
        confirm_closed,
        seen_call_ids,
        pending_queue,
        confirmed_any,
        dispatch_closed,
        step_cancel_tx,
        ext_cancel,
    )
    .await
    {
        Ok(replay) => {
            persisted_replays.insert(call_id, replay);
            if post_should_stop {
                Some(StreamingStepAbort::HookStopped)
            } else {
                None
            }
        }
        Err(HostError::Cancelled) => Some(StreamingStepAbort::Cancelled),
        Err(HostError::Failed { code }) => Some(StreamingStepAbort::Failed(code)),
    }
}

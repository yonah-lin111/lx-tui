//! Agent loop 与事件层之间的握手：事件类型 + [`AgentHost`] 的生产实现。
//!
//! loop 只持有 [`mpsc::UnboundedSender<AppEvent>`]：它把 [`AgentHostEvent`] 投回唯一
//! 事件循环，然后等待事件层在 **DB 与状态都就绪后**回执。本文件不直接访问 `Database`
//! 或 `AppState`，因此 loop 的时序可被完全观测与测试。

use std::path::PathBuf;

use tokio::sync::{mpsc, oneshot, watch};

use crate::app::state::RequestKey;
use crate::chat::agent_loop::{
    AgentHost, AgentHostRequest, AgentTools, ChangeDirectoryHostOutcome, ChangeDirectoryTrigger,
    HostError, ModelContext, ReadyToolCall, SteerInput, ToolOutcome, TurnSummary,
};
#[cfg(test)]
use crate::chat::agent_loop::{ToolExecutor, run_agent_turn};
use crate::chat::client::StreamOutcome;
use crate::chat::events::ChatRequest;
use crate::chat::tools::ToolFailure;
use crate::chat::tools::ask::{AskQuestion, AskSubmission};
use crate::db::chat::ToolCallTicket;
use crate::event::AppEvent;
use crate::tiling::PaneId;

/// BeginTool 阶段持久化失败时的稳定错误码前缀。
pub const BEGIN_TOOL_FAILED_CODE: &str = "tool call pending record failed";

/// running 推进失败时的稳定错误码前缀（pending 已提交，恢复时按 interrupted 处理）。
pub const RUNNING_TOOL_FAILED_CODE: &str = "tool call running record failed";

/// 工具结果落库失败时的稳定错误码前缀（文件可能已变化，绝不重试写入）。
pub const FINISH_TOOL_FAILED_CODE: &str = "tool result persistence failed";

/// 事件层收到的工具调用请求。
///
/// 两个变体都携带 oneshot 回执通道：事件层**先做 DB 与状态**，再回执；
/// 回执丢失（窗格关闭、会话切换）等价于取消，loop 不得执行文件 IO。
#[derive(Debug)]
pub enum AgentHostEvent {
    /// pending 落库 + 可见 loading 门槛；回执携带已提交的 ticket。
    BeginTool {
        key: RequestKey,
        call: ReadyToolCall,
        reply: oneshot::Sender<Result<ToolCallTicket, HostError>>,
    },
    /// 结果落库 + 状态终态；回执表示真实结果已持久化。
    ///
    /// 携带 begin 阶段发放的 ticket：事件层据此校验 session/message/call 归属，
    /// 不接受 loop 侧自造的标识。
    FinishTool {
        key: RequestKey,
        ticket: ToolCallTicket,
        outcome: ToolOutcome,
        /// 同轮模型可见文本（已截断）；与历史回放共用同一份字节。
        model_output: Option<String>,
        /// 父写工具确认保留的自动切目录说明片段（供 `auto-cd:` 卡片二阶段补齐 Prompt）。
        auto_cwd_update: Option<crate::chat::agent_loop::AutoCwdUpdate>,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    /// 沙箱审批（显式提权 / on-failure 重试）；回执丢失等价于取消。
    ApproveSandbox {
        key: RequestKey,
        call_id: String,
        request: crate::chat::sandbox::SandboxApprovalRequest,
        reply: oneshot::Sender<Result<crate::chat::sandbox::SandboxApprovalDecision, HostError>>,
    },
    /// 向用户提问并等待作答；回执丢失等价于取消。
    ///
    /// 与 `BeginTool`/`FinishTool` 不同，这里不改 DB：ask 的行状态已由前后两个门槛维护。
    AskUser {
        key: RequestKey,
        call_id: String,
        questions: Vec<AskQuestion>,
        reply: oneshot::Sender<Result<AskSubmission, HostError>>,
    },
    /// 异步提问登记：挂入窗格 pending 队列后立即回执，不等待作答。
    AskUserAsync {
        key: RequestKey,
        call_id: String,
        questions: Vec<AskQuestion>,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    EnterPlan {
        key: RequestKey,
        args: crate::chat::work_mode::EnterPlanArgs,
        reply: oneshot::Sender<Result<crate::chat::agent_loop::EnterPlanOutcome, HostError>>,
    },
    RequestBuild {
        key: RequestKey,
        call_id: String,
        args: crate::chat::work_mode::RequestBuildArgs,
        reply: oneshot::Sender<Result<crate::chat::agent_loop::RequestBuildOutcome, HostError>>,
    },
    /// 文件 mutation 的 Prepare/Commit：worker 在路径锁内等待持久化回执。
    Mutation(super::file_snapshots::MutationHostEvent),
    /// 下一次采样前的本地命令结果增量。
    UserShellUpdates {
        key: RequestKey,
        reply: oneshot::Sender<Vec<String>>,
    },
    RuntimeStateUpdates {
        key: RequestKey,
        reply: oneshot::Sender<Vec<String>>,
    },
    /// 下一次采样前注入当前轮的 steer 批次；事件层负责建轮、落库与可见状态推进。
    SteerInputs {
        key: RequestKey,
        usage: crate::db::chat::Usage,
        throughput: crate::chat::agent_loop::TurnThroughput,
        reply: oneshot::Sender<Result<Vec<SteerInput>, HostError>>,
    },
    /// 只读探测是否还有 pending steer（不消费、不写库）。
    HasPendingSteers {
        key: RequestKey,
        reply: oneshot::Sender<bool>,
    },
    /// 子 agent 控制操作（spawn / send_input / resume / wait / close / list / cancel_input）。
    Subagent {
        key: RequestKey,
        call_id: Option<String>,
        op: crate::chat::agent::SubagentOp,
        reply: oneshot::Sender<Result<crate::chat::agent::SubagentOutcome, HostError>>,
    },
    /// Hybrid 外部 ACP agent 编排操作（spawn / send / wait / interrupt / resume / close / list）。
    HybridAgent {
        key: RequestKey,
        call_id: String,
        op: crate::chat::hybrid::HybridOp,
        reply: oneshot::Sender<Result<crate::chat::hybrid::HybridOutcome, HostError>>,
    },
    /// 会话工作目录切换（`change_directory` 工具或写前自动衔接请求）。
    ChangeDirectory {
        key: RequestKey,
        call_id: String,
        current_cwd: PathBuf,
        directory: String,
        reason: Option<String>,
        trigger: ChangeDirectoryTrigger,
        reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
    },
    /// 内部异步回投：`change_directory` 后台路径解析与 sibling worktree 查询完成。
    FinishToolChangeDirectory {
        key: RequestKey,
        call_id: String,
        current_cwd: PathBuf,
        resolved: Result<PathBuf, ToolFailure>,
        reason: Option<String>,
        siblings: Vec<PathBuf>,
        trigger: ChangeDirectoryTrigger,
        reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
    },
    /// 内部异步回投：外部工作目录切换审批通过后回到事件循环落库并同步状态。
    CompleteApprovedChangeDirectory {
        key: RequestKey,
        current_cwd: PathBuf,
        target: PathBuf,
        approved_by_user: bool,
        trigger: ChangeDirectoryTrigger,
        reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
    },
    /// 内部异步回投：手动 `/cd` 后台路径解析完成。
    FinishManualCd {
        pane: PaneId,
        session_id: Option<String>,
        workspace: Option<PathBuf>,
        startup_cwd: Option<PathBuf>,
        current_cwd: PathBuf,
        raw_path: String,
        draft_revision: u64,
        resolved: Result<PathBuf, String>,
    },
    /// 触发一次运行时 Hook 事件。
    RunHook {
        key: RequestKey,
        request: crate::chat::hooks::HookDispatchRequest,
        reply: oneshot::Sender<crate::chat::hooks::HookDispatchResponse>,
    },
    /// 拉取已完成的异步 Hook 上下文。
    DrainAsyncHooks {
        key: RequestKey,
        reply: oneshot::Sender<Vec<crate::chat::hooks::HookContextPayload>>,
    },
    /// Micro-Compact 非破坏性落库：标记指定工具调用在模型上下文中已折叠。
    MarkToolsContextCleared {
        key: RequestKey,
        /// 入队前分配的批次唯一 ID（与权威锚点共用，供 daemon 直接定位）。
        batch_id: String,
        call_ids: Vec<String>,
        cleared_at_ms: i64,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
}

impl AgentHostEvent {
    /// 与某条在途轮次（含 BTW 旁路会话）直接绑定的 `RequestKey`；内部完成事件不走 BTW 拦截。
    pub(super) fn btw_request_key(&self) -> Option<&RequestKey> {
        match self {
            Self::BeginTool { key, .. }
            | Self::FinishTool { key, .. }
            | Self::AskUser { key, .. }
            | Self::AskUserAsync { key, .. }
            | Self::EnterPlan { key, .. }
            | Self::RequestBuild { key, .. }
            | Self::ApproveSandbox { key, .. }
            | Self::UserShellUpdates { key, .. }
            | Self::RuntimeStateUpdates { key, .. }
            | Self::SteerInputs { key, .. }
            | Self::HasPendingSteers { key, .. }
            | Self::Subagent { key, .. }
            | Self::HybridAgent { key, .. }
            | Self::ChangeDirectory { key, .. }
            | Self::RunHook { key, .. }
            | Self::DrainAsyncHooks { key, .. }
            | Self::MarkToolsContextCleared { key, .. } => Some(key),
            Self::Mutation(_)
            | Self::FinishToolChangeDirectory { .. }
            | Self::CompleteApprovedChangeDirectory { .. }
            | Self::FinishManualCd { .. } => None,
        }
    }
}

/// [`AgentHost`] 的生产实现：把请求转投事件循环并等待回执。
pub(crate) struct EventHost {
    pub(crate) key: RequestKey,
    pub(crate) sender: mpsc::UnboundedSender<AppEvent>,
}

impl AgentHost for EventHost {
    fn notify_model_step_started(
        &mut self,
        step: u64,
        estimate: crate::db::chat::ContextInputEstimate,
    ) {
        let _ = self
            .sender
            .send(AppEvent::ChatNet(super::ChatNetEvent::StepStarted {
                key: self.key.clone(),
                step,
                estimate,
            }));
    }

    fn notify_auto_compact(
        &mut self,
        notice: &crate::chat::compact::AutoCompactNotice,
    ) -> impl std::future::Future<Output = Result<(), HostError>> + Send {
        let sender = self.sender.clone();
        let key = self.key.clone();
        let notice = notice.clone();
        async move {
            let (reply, receiver) = oneshot::channel();
            let _ = sender.send(AppEvent::SubagentAutoCompact {
                key,
                notice,
                reply: Some(reply),
            });
            match receiver.await {
                Ok(result) => result,
                Err(_) => Err(HostError::Cancelled),
            }
        }
    }

    fn mark_tools_context_cleared(
        &mut self,
        call_ids: &[String],
        cleared_at_ms: i64,
    ) -> impl std::future::Future<Output = Result<(), HostError>> + Send {
        let sender = self.sender.clone();
        let key = self.key.clone();
        let batch_id = crate::db::new_external_id("trim");
        let call_ids = call_ids.to_vec();
        async move {
            let (reply, receiver) = oneshot::channel();
            let _ = sender.send(AppEvent::AgentHost(
                AgentHostEvent::MarkToolsContextCleared {
                    key,
                    batch_id,
                    call_ids,
                    cleared_at_ms,
                    reply,
                },
            ));
            match receiver.await {
                Ok(result) => result,
                Err(_) => Err(HostError::Cancelled),
            }
        }
    }

    fn send(&mut self, request: AgentHostRequest) {
        let event = match request {
            AgentHostRequest::BeginTool { call, reply } => AgentHostEvent::BeginTool {
                key: self.key.clone(),
                call,
                reply,
            },
            AgentHostRequest::FinishTool {
                ticket,
                outcome,
                model_output,
                auto_cwd_update,
                reply,
            } => AgentHostEvent::FinishTool {
                key: self.key.clone(),
                ticket,
                outcome,
                model_output,
                auto_cwd_update,
                reply,
            },
            AgentHostRequest::ApproveSandbox {
                call_id,
                request,
                reply,
            } => AgentHostEvent::ApproveSandbox {
                key: self.key.clone(),
                call_id,
                request,
                reply,
            },
            AgentHostRequest::AskUser {
                call_id,
                questions,
                reply,
            } => AgentHostEvent::AskUser {
                key: self.key.clone(),
                call_id,
                questions,
                reply,
            },
            AgentHostRequest::AskUserAsync {
                call_id,
                questions,
                reply,
            } => AgentHostEvent::AskUserAsync {
                key: self.key.clone(),
                call_id,
                questions,
                reply,
            },
            AgentHostRequest::EnterPlan { args, reply, .. } => AgentHostEvent::EnterPlan {
                key: self.key.clone(),
                args,
                reply,
            },
            AgentHostRequest::RequestBuild {
                call_id,
                args,
                reply,
            } => AgentHostEvent::RequestBuild {
                key: self.key.clone(),
                call_id,
                args,
                reply,
            },
            // mutation 请求不经 `EventHost`（由文件 recorder 直接投递）。
            AgentHostRequest::UserShellUpdates { reply } => AgentHostEvent::UserShellUpdates {
                key: self.key.clone(),
                reply,
            },
            AgentHostRequest::RuntimeStateUpdates { reply } => {
                AgentHostEvent::RuntimeStateUpdates {
                    key: self.key.clone(),
                    reply,
                }
            }
            AgentHostRequest::SteerInputs {
                usage,
                throughput,
                reply,
            } => AgentHostEvent::SteerInputs {
                key: self.key.clone(),
                usage,
                throughput,
                reply,
            },
            AgentHostRequest::HasPendingSteers { reply } => AgentHostEvent::HasPendingSteers {
                key: self.key.clone(),
                reply,
            },
            AgentHostRequest::Subagent { call_id, op, reply } => AgentHostEvent::Subagent {
                key: self.key.clone(),
                call_id,
                op,
                reply,
            },
            AgentHostRequest::HybridAgent { call_id, op, reply } => AgentHostEvent::HybridAgent {
                key: self.key.clone(),
                call_id,
                op,
                reply,
            },
            AgentHostRequest::ChangeDirectory {
                call_id,
                current_cwd,
                directory,
                reason,
                trigger,
                reply,
            } => AgentHostEvent::ChangeDirectory {
                key: self.key.clone(),
                call_id,
                current_cwd,
                directory,
                reason,
                trigger,
                reply,
            },
            AgentHostRequest::RunHook { request, reply } => AgentHostEvent::RunHook {
                key: self.key.clone(),
                request,
                reply,
            },
            AgentHostRequest::DrainAsyncHooks { reply } => AgentHostEvent::DrainAsyncHooks {
                key: self.key.clone(),
                reply,
            },
        };
        // 发送失败（事件循环已退出）时 drop 回执通道：调用方按取消处理。
        let _ = self.sender.send(AppEvent::AgentHost(event));
    }
}

/// 一次 agent turn 的驱动入口：注入 host / 执行器 / 单次模型流。
///
/// 生产路径用 [`drive_agent_turn_streaming`]；测试用它替换文件执行器（例如插桩 DB 顺序）。
#[cfg(test)]
pub(crate) async fn drive_with<H, E, S, F>(
    context: ModelContext,
    host: H,
    executor: E,
    stream_one: S,
    cancel: watch::Receiver<bool>,
) -> TurnSummary
where
    H: AgentHost,
    E: ToolExecutor,
    S: Fn(ChatRequest, watch::Receiver<bool>) -> F,
    F: std::future::Future<Output = StreamOutcome>,
{
    run_agent_turn(context, host, executor, stream_one, cancel).await
}

/// 生产流式轮次驱动：接通协议确认通道（`ConfirmedToolSender`），与网络流并发调度已确认工具。
pub(crate) async fn drive_agent_turn_streaming<S, F>(
    key: RequestKey,
    context: ModelContext,
    sender: mpsc::UnboundedSender<AppEvent>,
    executor: AgentTools,
    stream_one: S,
    cancel: watch::Receiver<bool>,
) -> TurnSummary
where
    S: Fn(
            ChatRequest,
            watch::Receiver<bool>,
            Option<crate::chat::client::ConfirmedToolSender>,
        ) -> F
        + Send
        + 'static,
    F: std::future::Future<Output = StreamOutcome> + Send,
{
    let host = EventHost { key, sender };
    crate::chat::agent_loop::run_agent_turn_streaming(context, host, executor, stream_one, cancel)
        .await
}

/// 工具调用请求（BeginTool / FinishTool）的事件层处理：**唯一**写库与状态来源。
pub fn handle_agent_host_event(
    state: &mut crate::app::state::AppState,
    streams: &mut super::ChatStreams,
    persistence: &crate::db::service::Persistence,
    event: AgentHostEvent,
) -> bool {
    let btw_key = event.btw_request_key().cloned();
    if let Some(key) = btw_key
        && (streams.btw.runs.contains_key(&key) || streams.btw.sessions.contains(&key.session))
    {
        return match event {
            AgentHostEvent::BeginTool { key, call, reply } => {
                super::btw::begin_tool(state, streams, persistence, key, call, reply)
            }
            AgentHostEvent::FinishTool {
                key,
                ticket,
                outcome,
                model_output,
                auto_cwd_update: _,
                reply,
            } => super::btw::finish_tool(
                state,
                streams,
                persistence,
                key,
                &ticket,
                outcome,
                model_output,
                reply,
            ),
            other => super::btw::reject_host_request(other),
        };
    }
    match event {
        AgentHostEvent::BeginTool { key, call, reply } => {
            super::begin_tool(state, streams, persistence, key, call, reply)
        }
        AgentHostEvent::FinishTool {
            key,
            ticket,
            outcome,
            model_output,
            auto_cwd_update,
            reply,
        } => super::finish_tool(
            state,
            streams,
            persistence,
            key,
            &ticket,
            outcome,
            model_output,
            auto_cwd_update,
            reply,
        ),
        AgentHostEvent::Mutation(event) => {
            super::file_snapshots::handle_mutation(persistence, event)
        }
        AgentHostEvent::AskUser {
            key,
            call_id,
            questions,
            reply,
        } => super::ask::request(state, streams, key, call_id, questions, reply),
        AgentHostEvent::AskUserAsync {
            key,
            call_id,
            questions,
            reply,
        } => super::ask::request_async(state, streams, key, call_id, questions, reply),
        AgentHostEvent::EnterPlan { key, args, reply } => {
            super::work_mode::handle_enter_plan(state, streams, persistence, key, args, reply)
        }
        AgentHostEvent::RequestBuild {
            key,
            call_id,
            args,
            reply,
        } => super::work_mode::handle_request_build(
            state,
            streams,
            persistence,
            key,
            call_id,
            args,
            reply,
        ),
        AgentHostEvent::ApproveSandbox {
            key,
            call_id,
            request,
            reply,
        } => super::approval::request(state, streams, key, call_id, request, reply),
        AgentHostEvent::UserShellUpdates { key, reply } => {
            let updates = super::user_shell::poll_updates(state, streams, persistence, &key);
            let _ = reply.send(updates);
            false
        }
        AgentHostEvent::RuntimeStateUpdates { key, reply } => {
            let is_subagent = streams.subagents.contains_key(&key.session);
            if is_subagent || !streams.cancels.contains_key(&key) {
                let _ = reply.send(Vec::new());
                return false;
            }
            let Some(xml) = streams.drain_mid_turn_state_update_xml(&key.session) else {
                // 没有用户侧状态更新时，若仍有待答异步题则附一句步边界提醒（不持久化为系统卡片）。
                let updates = super::ask_async::pending_reminder(state, key.pane)
                    .map(|line| vec![line])
                    .unwrap_or_default();
                let _ = reply.send(updates);
                return false;
            };
            let reminder = super::ask_async::pending_reminder(state, key.pane);
            let mut ui_changed = false;
            let assistant_id =
                state
                    .pane_anywhere(key.pane)
                    .and_then(|pane| match &pane.lx.chat.request {
                        crate::app::state::RequestState::Streaming { assistant_id, .. } => {
                            Some(assistant_id.clone())
                        }
                        _ => None,
                    });
            if let Some(assistant_id) = assistant_id {
                let persisted = persistence
                    .database()
                    .zip(streams.db_workspaces.get(&key))
                    .and_then(|(db, ws)| {
                        db.append_context_injection(ws, &key.session, &assistant_id, &xml)
                            .ok()
                    });
                if let Some(pane) = state.pane_mut_anywhere(key.pane)
                    && let Some(msg) = pane
                        .lx
                        .chat
                        .messages
                        .iter_mut()
                        .rev()
                        .find(|m| m.id == assistant_id)
                {
                    let (pos, id, content) = match persisted {
                        Some(rec) => (rec.position, rec.id, rec.content),
                        None => {
                            let next_pos = msg
                                .steps
                                .iter()
                                .map(crate::app::state::AssistantStepView::position)
                                .max()
                                .map_or(0, |p| p + 1);
                            (next_pos, format!("ctxinj-mem-{next_pos}"), xml.clone())
                        }
                    };
                    ui_changed |= msg.upsert_context_injection(pos, id, content);
                }
            }
            let mut updates = vec![xml];
            if let Some(line) = reminder {
                updates.push(line);
            }
            let _ = reply.send(updates);
            ui_changed
        }
        AgentHostEvent::SteerInputs {
            key,
            usage,
            throughput,
            reply,
        } => super::steer::deliver_with_stats(
            state,
            streams,
            persistence,
            key,
            usage,
            throughput,
            reply,
        ),
        AgentHostEvent::HasPendingSteers { key, reply } => {
            let is_subagent = streams.subagents.contains_key(&key.session);
            let pending = super::steer::has_pending(state, &key)
                || (!is_subagent
                    && super::background_reports::has_pending_for_session(
                        state,
                        streams,
                        persistence,
                        key.pane,
                        &key.session,
                    ));
            let _ = reply.send(pending);
            false
        }
        AgentHostEvent::Subagent {
            key,
            call_id,
            op,
            reply,
        } => super::subagent::handle_subagent_op_with_call(
            state,
            streams,
            persistence,
            key,
            call_id.as_deref(),
            op,
            reply,
        ),
        AgentHostEvent::HybridAgent {
            key,
            call_id,
            op,
            reply,
        } => super::hybrid::handle_hybrid_op_with_call(
            state,
            streams,
            persistence,
            key,
            &call_id,
            op,
            reply,
        ),
        AgentHostEvent::RunHook {
            key,
            request,
            reply,
        } => super::hooks::handle_run_hook(streams, key, request, reply),
        AgentHostEvent::DrainAsyncHooks { key, reply } => {
            super::hooks::handle_drain_async_hooks(state, streams, persistence, &key, reply)
        }
        AgentHostEvent::MarkToolsContextCleared {
            key,
            batch_id,
            call_ids,
            cleared_at_ms,
            reply,
        } => {
            let mut ui_changed = false;
            let outcome = if let Some(workspace) = streams.db_workspaces.get(&key).cloned() {
                if !streams.subagents.contains_key(&key.session) {
                    // Native / Hybrid 主轮：校验权威执行窗格与 streaming assistant，冻结单份 TrimAnchor。
                    let frozen = super::active_assistant_id(state, &key).and_then(|assistant_id| {
                        let pane = state.pane_anywhere(key.pane)?;
                        let msg = pane
                            .lx
                            .chat
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.id == assistant_id)?;
                        let before_position = msg.next_position();
                        let ordinal = pane.lx.compact.next_trim_ordinal(&assistant_id);
                        let left_call_id = left_parent_tool_call_id(msg, before_position);
                        let anchor = crate::db::chat::TrimAnchor {
                            batch_id: batch_id.clone(),
                            assistant_id,
                            before_position,
                            ordinal,
                            left_call_id,
                        };
                        Some((msg.sequence, anchor))
                    });
                    if let Some((sequence, anchor)) = frozen {
                        match persistence.mark_tool_calls_context_cleared_anchored(
                            &workspace,
                            &key.session,
                            &call_ids,
                            cleared_at_ms,
                            &anchor,
                        ) {
                            Ok(newly_marked) => {
                                if !newly_marked.is_empty()
                                    && let Some(card) = state
                                        .pane_anywhere(key.pane)
                                        .and_then(|auth| {
                                            crate::app::state::lx::build_anchored_context_trimmed_view(
                                                &auth.lx.chat.messages,
                                                &newly_marked,
                                                cleared_at_ms,
                                                sequence,
                                                anchor,
                                            )
                                        })
                                {
                                    let mut dirty_panes = Vec::new();
                                    for pane_id in state.all_pane_ids() {
                                        if let Some(target) = state.pane_mut_anywhere(pane_id)
                                            && target.lx.chat.session_id.as_deref()
                                                == Some(key.session.as_str())
                                        {
                                            target.lx.compact.upsert_in_order(card.clone());
                                            dirty_panes.push(pane_id);
                                        }
                                    }
                                    for pane_id in dirty_panes {
                                        crate::app::update::mark_pane_layout_dirty(state, pane_id);
                                        ui_changed = true;
                                    }
                                }
                                Ok(())
                            }
                            Err(err) => Err(HostError::Failed {
                                code: err.code().to_string(),
                            }),
                        }
                    } else {
                        Err(HostError::Cancelled)
                    }
                } else {
                    // 子代理会话保持原有无锚点路径。
                    match persistence.mark_tool_calls_context_cleared(
                        &workspace,
                        &key.session,
                        &call_ids,
                        cleared_at_ms,
                    ) {
                        Ok(_) => {
                            let mut dirty_panes = Vec::new();
                            for pane_id in state.all_pane_ids() {
                                if let Some(target) = state.pane_mut_anywhere(pane_id)
                                    && target.lx.chat.session_id.as_deref()
                                        == Some(key.session.as_str())
                                    && let Some(card) =
                                        crate::app::state::build_live_context_trimmed_view(
                                            &target.lx.chat.messages,
                                            &call_ids,
                                            cleared_at_ms,
                                        )
                                {
                                    target.lx.compact.upsert_in_order(card);
                                    dirty_panes.push(pane_id);
                                }
                            }
                            for pane_id in dirty_panes {
                                crate::app::update::mark_pane_layout_dirty(state, pane_id);
                                ui_changed = true;
                            }
                            Ok(())
                        }
                        Err(err) => Err(HostError::Failed {
                            code: err.code().to_string(),
                        }),
                    }
                }
            } else {
                Err(HostError::Cancelled)
            };
            let _ = reply.send(outcome);
            ui_changed
        }
        other @ (AgentHostEvent::ChangeDirectory { .. }
        | AgentHostEvent::FinishToolChangeDirectory { .. }
        | AgentHostEvent::CompleteApprovedChangeDirectory { .. }
        | AgentHostEvent::FinishManualCd { .. }) => {
            super::cwd_switch::handle_host_event(state, streams, persistence, other)
        }
    }
}

/// 返回触发清理时紧邻 `before_position` 左侧的父工具 `call_id`（仅当左侧显示单元为工具时有值）。
fn left_parent_tool_call_id(
    msg: &crate::app::state::ChatMessageView,
    before_position: i64,
) -> Option<String> {
    let last = msg
        .steps
        .iter()
        .rev()
        .find(|step| step.position() < before_position)?;
    match last {
        crate::app::state::AssistantStepView::Tool { call, .. } => Some(call.call_id.clone()),
        crate::app::state::AssistantStepView::Hook { event, .. } => event.tool_call_id.clone(),
        crate::app::state::AssistantStepView::Part { .. }
        | crate::app::state::AssistantStepView::ContextInjection { .. } => None,
    }
}

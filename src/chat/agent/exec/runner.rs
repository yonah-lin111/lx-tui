//! `exec` 无头宿主：把 agent loop 的请求直接落到 Database / 进程管理器 / 子 agent 池。
//!
//! 与 TUI 路径的差异只有门槛的实现位置：TUI 等一帧绘制后才回执 BeginTool，无头模式
//! 没有帧，pending → running → 回执在同一处顺序完成，loop 本身不感知差异。本模块不导入
//! `app` / `ui` / `tui` / `event`。
//!
//! 子 agent 池由 [`super::subagent::ExecSubagentPool`] 实现：`handle_op` 处理控制工具，
//! `handle_event` 处理子轮事件，`shutdown_all` 在主轮结束时收割全部子 agent。
//! 文件 mutation 的持久化桥在 `super::mutation`。

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot, watch};

use crate::chat::agent::EXEC_ASK_UNSUPPORTED_CODE;
use crate::chat::agent_loop::{
    AgentHost, AgentHostRequest, AgentTools, HostError, ModelContext, ReadyToolCall, ToolOutcome,
    TurnExecution, TurnSummary,
};
use crate::chat::compact::AutoCompactNotice;
use crate::chat::events::{ChatDelta, ChatRequest, PartKind};
use crate::chat::process::{ProcessManager, ProcessOwner};
use crate::chat::tools::cwd::paths_same;
use crate::chat::tools::{ToolExecutionResult, read_registry};
use crate::db::Database;
use crate::db::chat::{ChatPart, ToolCallResult, ToolTerminalStatus, Usage};

use super::cli::ExecModelTarget;
use super::cwd_switch::ExecCwdContext;
pub(super) use super::cwd_switch::exec_sandbox_plan;
use super::processor::{ExecEventProcessor, SessionHeader};
use super::subagent::{ExecSubagentEvent, ExecSubagentPool};

pub(crate) use super::mutation::{
    ExecMutationEvent, handle_mutation_event, new_mutation_recorder_factory,
};

/// 一次模型流的 future（boxed，便于注入脚本化假实现）。
pub type BoxStreamFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = crate::chat::client::StreamOutcome> + Send>>;

/// 模型流的构造入口；生产实现是 [`RealStreamFactory`]，测试注入脚本化流。
#[allow(clippy::type_complexity)]
pub trait ExecStreamFactory: Send + Sync {
    fn stream(
        &self,
        model: &super::cli::ExecModelTarget,
        request: crate::chat::events::ChatRequest,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_delta: Box<dyn FnMut(&[crate::chat::events::ChatDelta]) + Send>,
    ) -> BoxStreamFuture;

    fn stream_with_log(
        &self,
        model: &super::cli::ExecModelTarget,
        request: crate::chat::events::ChatRequest,
        stream_log: crate::chat::client::StreamLog,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_delta: Box<dyn FnMut(&[crate::chat::events::ChatDelta]) + Send>,
    ) -> BoxStreamFuture {
        let _ = stream_log;
        self.stream(model, request, cancel, on_delta)
    }

    fn stream_with_log_and_confirm(
        &self,
        model: &super::cli::ExecModelTarget,
        request: crate::chat::events::ChatRequest,
        stream_log: crate::chat::client::StreamLog,
        cancel: tokio::sync::watch::Receiver<bool>,
        confirm_tx: Option<crate::chat::client::ConfirmedToolSender>,
        on_delta: Box<dyn FnMut(&[crate::chat::events::ChatDelta]) + Send>,
    ) -> BoxStreamFuture {
        let _ = confirm_tx;
        self.stream_with_log(model, request, stream_log, cancel, on_delta)
    }
}

/// 真实网络流：按冻结的模型目标调用 `run_stream_with_log_and_confirm`。
#[derive(Debug, Default, Clone, Copy)]
pub struct RealStreamFactory;

#[allow(clippy::type_complexity)]
impl ExecStreamFactory for RealStreamFactory {
    fn stream(
        &self,
        model: &super::cli::ExecModelTarget,
        request: crate::chat::events::ChatRequest,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_delta: Box<dyn FnMut(&[crate::chat::events::ChatDelta]) + Send>,
    ) -> BoxStreamFuture {
        let stream_log = crate::chat::client::StreamLog {
            kind: "exec",
            ..crate::chat::client::StreamLog::default()
        };
        self.stream_with_log_and_confirm(model, request, stream_log, cancel, None, on_delta)
    }

    fn stream_with_log(
        &self,
        model: &super::cli::ExecModelTarget,
        request: crate::chat::events::ChatRequest,
        stream_log: crate::chat::client::StreamLog,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_delta: Box<dyn FnMut(&[crate::chat::events::ChatDelta]) + Send>,
    ) -> BoxStreamFuture {
        self.stream_with_log_and_confirm(model, request, stream_log, cancel, None, on_delta)
    }

    fn stream_with_log_and_confirm(
        &self,
        model: &super::cli::ExecModelTarget,
        request: crate::chat::events::ChatRequest,
        stream_log: crate::chat::client::StreamLog,
        cancel: tokio::sync::watch::Receiver<bool>,
        confirm_tx: Option<crate::chat::client::ConfirmedToolSender>,
        mut on_delta: Box<dyn FnMut(&[crate::chat::events::ChatDelta]) + Send>,
    ) -> BoxStreamFuture {
        let provider = model.provider.clone();
        let transport = model.transport.clone();
        let base_url = model.base_url.clone();
        let api_key = model.api_key.clone();
        let idle_timeout = std::time::Duration::from_millis(model.idle_timeout_ms);
        Box::pin(async move {
            let api_key = crate::event::chat::connect::chat_api_key(&provider, api_key).await;
            crate::chat::client::run_stream_with_log_and_confirm(
                &transport,
                &base_url,
                Some(&api_key),
                idle_timeout,
                request,
                &stream_log,
                cancel,
                confirm_tx,
                move |deltas| on_delta(deltas),
            )
            .await
        })
    }
}

/// loop / 子 agent 池与无头事件循环之间的内部消息。
pub(crate) enum ExecLoopEvent {
    MainDelta(Vec<ChatDelta>),
    Host(AgentHostRequest),
    Mutation(ExecMutationEvent),
    AutoCompact {
        notice: AutoCompactNotice,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    MarkToolsContextCleared {
        call_ids: Vec<String>,
        cleared_at_ms: i64,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    HookStarted {
        summary: crate::chat::hooks::HookRunSummary,
    },
    HookCompleted {
        session_id: String,
        summary: crate::chat::hooks::HookRunSummary,
    },
    Subagent(ExecSubagentEvent),
}

const CHECKPOINT_BYTES: usize = 8 * 1024;
const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(500);
const BEGIN_TOOL_FAILED_CODE: &str = "tool call pending record failed";
const RUNNING_TOOL_FAILED_CODE: &str = "tool call running record failed";
const FINISH_TOOL_FAILED_CODE: &str = "tool result persistence failed";
const AGENT_TURN_ABORTED_CODE: &str = "agent turn aborted";

/// loop 的无头宿主：请求经唯一事件循环落库后回执。
struct ExecHost {
    sender: mpsc::UnboundedSender<ExecLoopEvent>,
}

impl ExecHost {
    fn new(sender: mpsc::UnboundedSender<ExecLoopEvent>) -> Self {
        Self { sender }
    }
}

impl AgentHost for ExecHost {
    fn send(&mut self, request: AgentHostRequest) {
        if self.sender.send(ExecLoopEvent::Host(request)).is_err() {
            // 回执通道随请求一起丢弃：默认方法会把它翻译成取消。
            tracing::warn!(target: "lx::exec", "exec event loop is gone; host request dropped");
        }
    }

    fn notify_auto_compact(
        &mut self,
        notice: &AutoCompactNotice,
    ) -> impl Future<Output = Result<(), HostError>> + Send {
        let (reply, receiver) = oneshot::channel();
        let sent = self
            .sender
            .send(ExecLoopEvent::AutoCompact {
                notice: notice.clone(),
                reply,
            })
            .is_ok();
        async move {
            if !sent {
                return Err(HostError::Cancelled);
            }
            receiver.await.unwrap_or(Err(HostError::Cancelled))
        }
    }

    fn mark_tools_context_cleared(
        &mut self,
        call_ids: &[String],
        cleared_at_ms: i64,
    ) -> impl Future<Output = Result<(), HostError>> + Send {
        let (reply, receiver) = oneshot::channel();
        let sent = self
            .sender
            .send(ExecLoopEvent::MarkToolsContextCleared {
                call_ids: call_ids.to_vec(),
                cleared_at_ms,
                reply,
            })
            .is_ok();
        async move {
            if !sent {
                return Err(HostError::Cancelled);
            }
            receiver.await.unwrap_or(Err(HostError::Cancelled))
        }
    }
}

/// 主轮时间线状态：parts、位置分配与工具调用登记。
struct ExecRunner<'a> {
    db: &'a Database,
    workspace: PathBuf,
    startup_cwd: PathBuf,
    approved_external_dirs: Vec<PathBuf>,
    session_id: String,
    assistant_id: String,
    parts: Vec<ChatPart>,
    next_position: i64,
    open_part_index: Option<usize>,
    active_calls: HashMap<String, ReadyToolCall>,
    last_tool_position: Option<i64>,
    uncheckpointed_bytes: usize,
    last_checkpoint: Instant,
}

impl ExecRunner<'_> {
    fn new(
        db: &Database,
        workspace: PathBuf,
        startup_cwd: PathBuf,
        approved_external_dirs: Vec<PathBuf>,
        session_id: String,
        assistant_id: String,
    ) -> ExecRunner<'_> {
        ExecRunner {
            db,
            workspace,
            startup_cwd,
            approved_external_dirs,
            session_id,
            assistant_id,
            parts: Vec::new(),
            next_position: 0,
            open_part_index: None,
            active_calls: HashMap::new(),
            last_tool_position: None,
            uncheckpointed_bytes: 0,
            last_checkpoint: Instant::now(),
        }
    }

    /// 分发非子 agent 事件；目录切换成功时返回新目录供子 agent 池同步继承。
    fn handle_event(
        &mut self,
        event: ExecLoopEvent,
        processor: &mut dyn ExecEventProcessor,
    ) -> Option<PathBuf> {
        match event {
            ExecLoopEvent::MainDelta(deltas) => {
                self.handle_main_delta(&deltas, processor);
                None
            }
            ExecLoopEvent::Host(request) => self.handle_host(request, processor),
            ExecLoopEvent::Mutation(event) => {
                handle_mutation_event(self.db, event);
                None
            }
            ExecLoopEvent::AutoCompact { notice, reply } => {
                let result =
                    commit_main_compact(self.db, &self.workspace, &self.session_id, &notice)
                        .map_err(|error| HostError::Failed {
                            code: format!("auto-compact persist failed: {}", error.code()),
                        });
                if result.is_ok() {
                    processor.on_warning(&format!(
                        "context compacted: ~{} tokens in use (limit {})",
                        notice.estimated_tokens, notice.context_limit
                    ));
                }
                let _ = reply.send(result);
                None
            }
            ExecLoopEvent::MarkToolsContextCleared {
                call_ids,
                cleared_at_ms,
                reply,
            } => {
                let result = self
                    .db
                    .mark_tool_calls_context_cleared(
                        &self.workspace,
                        &self.session_id,
                        &call_ids,
                        cleared_at_ms,
                    )
                    .map(|_| ())
                    .map_err(|err| HostError::Failed {
                        code: err.code().to_string(),
                    });
                let _ = reply.send(result);
                None
            }
            ExecLoopEvent::HookStarted { summary } => {
                processor.on_hook_started(&summary);
                None
            }
            ExecLoopEvent::HookCompleted {
                session_id,
                summary,
            } => {
                processor.on_hook_completed(&summary);
                super::hooks::persist_exec_hook_summary(
                    self.db,
                    &self.workspace,
                    &session_id,
                    &summary,
                );
                None
            }
            ExecLoopEvent::Subagent(_) => {
                tracing::warn!(target: "lx::exec", "subagent event reached the main runner");
                None
            }
        }
    }

    fn handle_main_delta(&mut self, deltas: &[ChatDelta], processor: &mut dyn ExecEventProcessor) {
        append_deltas_to_parts(
            &mut self.parts,
            &mut self.next_position,
            &mut self.open_part_index,
            deltas,
            |kind, text| notify_part_closed(processor, kind, text),
        );
        self.uncheckpointed_bytes = self
            .uncheckpointed_bytes
            .saturating_add(deltas.iter().map(ChatDelta::payload_bytes).sum::<usize>());
        if self.uncheckpointed_bytes >= CHECKPOINT_BYTES
            || self.last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL
        {
            self.checkpoint();
        }
    }

    fn handle_host(
        &mut self,
        request: AgentHostRequest,
        processor: &mut dyn ExecEventProcessor,
    ) -> Option<PathBuf> {
        match request {
            AgentHostRequest::BeginTool { call, reply } => {
                self.begin_tool(call, reply, processor);
                None
            }
            AgentHostRequest::FinishTool {
                ticket,
                outcome,
                model_output,
                auto_cwd_update,
                reply,
            } => {
                self.finish_tool(
                    ticket,
                    outcome,
                    model_output,
                    auto_cwd_update.as_ref(),
                    reply,
                    processor,
                );
                None
            }
            AgentHostRequest::ApproveSandbox { reply, .. } => {
                // 无头/子 agent 路径没有交互审批面：拒绝并让模型如实报告。
                let _ = reply.send(Err(HostError::Failed {
                    code: "sandbox_escalation_unavailable".to_string(),
                }));
                None
            }
            AgentHostRequest::AskUser { reply, .. } => {
                // 无头模式没有交互界面：让模型按 best-effort 继续，而不是挂起。
                let _ = reply.send(Err(HostError::Failed {
                    code: EXEC_ASK_UNSUPPORTED_CODE.to_string(),
                }));
                None
            }
            AgentHostRequest::AskUserAsync { reply, .. } => {
                let _ = reply.send(Err(HostError::Failed {
                    code: EXEC_ASK_UNSUPPORTED_CODE.to_string(),
                }));
                None
            }
            AgentHostRequest::EnterPlan { reply, .. } => {
                let _ = reply.send(Ok(crate::chat::agent_loop::EnterPlanOutcome::Blocked {
                    reason: "enter_plan is unsupported in headless exec mode".into(),
                }));
                None
            }
            AgentHostRequest::RequestBuild { reply, .. } => {
                let _ = reply.send(Ok(crate::chat::agent_loop::RequestBuildOutcome::Rejected {
                    reason: "request_build requires an interactive host for explicit user approval"
                        .into(),
                }));
                None
            }
            AgentHostRequest::UserShellUpdates { reply }
            | AgentHostRequest::RuntimeStateUpdates { reply } => {
                let _ = reply.send(Vec::new());
                None
            }
            // exec / 无头模式没有交互式 steer：始终返回空批次与无 pending。
            AgentHostRequest::SteerInputs { reply, .. } => {
                let _ = reply.send(Ok(Vec::new()));
                None
            }
            AgentHostRequest::HasPendingSteers { reply } => {
                let _ = reply.send(false);
                None
            }
            AgentHostRequest::Subagent { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
                None
            }
            AgentHostRequest::HybridAgent { reply, .. } => {
                let _ = reply.send(Err(HostError::Failed {
                    code: crate::chat::hybrid::ERR_UNAVAILABLE.into(),
                }));
                None
            }
            AgentHostRequest::ChangeDirectory {
                call_id: _,
                current_cwd,
                directory,
                reason: _,
                trigger,
                reply,
            } => super::cwd_switch::handle_change_directory(
                ExecCwdContext {
                    db: self.db,
                    workspace: &self.workspace,
                    startup_cwd: &self.startup_cwd,
                    approved_external_dirs: &self.approved_external_dirs,
                    session_id: &self.session_id,
                },
                current_cwd,
                directory,
                trigger,
                reply,
            ),
            AgentHostRequest::RunHook { reply, .. } => {
                let _ = reply.send(crate::chat::hooks::HookDispatchResponse::default());
                None
            }
            AgentHostRequest::DrainAsyncHooks { reply } => {
                let _ = reply.send(Vec::new());
                None
            }
        }
    }

    /// 先闭合当前 part 并 checkpoint，保证 `begin_tool_call` 看到真实位置。
    fn begin_tool(
        &mut self,
        call: ReadyToolCall,
        reply: oneshot::Sender<Result<crate::db::chat::ToolCallTicket, HostError>>,
        processor: &mut dyn ExecEventProcessor,
    ) {
        self.close_open_part(processor);
        if let Err(error) = self
            .db
            .checkpoint(&self.workspace, &self.assistant_id, &self.parts)
        {
            tracing::warn!(target: "lx::exec", call_id = %call.call_id, code = error.code(), "tool timeline checkpoint failed");
            return fail_reply(reply, BEGIN_TOOL_FAILED_CODE, error.code());
        }
        let ticket = match self.db.begin_tool_call_with_metadata(
            &self.workspace,
            &self.session_id,
            &self.assistant_id,
            &call.call_id,
            &call.name,
            &call.arguments_json,
            None,
            call.provider_metadata_json.as_deref(),
        ) {
            Ok(ticket) => ticket,
            Err(error) => {
                tracing::warn!(target: "lx::exec", call_id = %call.call_id, code = error.code(), "tool pending record failed");
                return fail_reply(reply, BEGIN_TOOL_FAILED_CODE, error.code());
            }
        };
        // 后续 part 必须严格落在该工具之后：SQLite 侧位置已由 begin_tool_call 占用。
        self.next_position = self.next_position.max(ticket.position.saturating_add(1));
        self.last_tool_position = Some(
            self.last_tool_position
                .map_or(ticket.position, |previous| previous.max(ticket.position)),
        );
        if let Err(error) = self.db.mark_tool_running(&self.workspace, &ticket) {
            tracing::warn!(target: "lx::exec", call_id = %ticket.call_id, code = error.code(), "tool running record failed");
            return fail_reply(reply, RUNNING_TOOL_FAILED_CODE, error.code());
        }
        tracing::debug!(
            target: "lx::agent::tool",
            session = %self.session_id,
            call_id = %call.call_id,
            name = %call.name,
            arguments_bytes = call.arguments_json.len(),
            "tool call started"
        );
        processor.on_tool_started(&call);
        self.active_calls.insert(call.call_id.clone(), call);
        let _ = reply.send(Ok(ticket));
    }

    /// 真实结果落库后才回执；失败不重试写入。
    fn finish_tool(
        &mut self,
        ticket: crate::db::chat::ToolCallTicket,
        outcome: ToolOutcome,
        model_output: Option<String>,
        auto_cwd_update: Option<&crate::chat::agent_loop::AutoCwdUpdate>,
        reply: oneshot::Sender<Result<(), HostError>>,
        processor: &mut dyn ExecEventProcessor,
    ) {
        let result = crate::event::chat::db_result_of_with_context(
            &ticket.call_id,
            &outcome,
            model_output,
            auto_cwd_update,
        );
        match self.db.finish_tool_call(&self.workspace, &ticket, &result) {
            Ok(()) => {
                let duration_ms = crate::db::now_ms()
                    .saturating_sub(ticket.started_at_ms)
                    .max(0);
                let call = self.active_calls.remove(&ticket.call_id);
                let tool_name = call.as_ref().map_or("-", |item| item.name.as_str());
                tracing::info!(
                    target: "lx::agent::tool",
                    session = %self.session_id,
                    call_id = %ticket.call_id,
                    name = %tool_name,
                    duration_ms,
                    is_error = result.error_text.is_some(),
                    result_bytes = result.result_json.as_ref().map_or(0, String::len),
                    "tool call settled"
                );
                if let Some(call) = call {
                    processor.on_tool_finished(&call, &outcome, duration_ms);
                }
                let _ = reply.send(Ok(()));
            }
            Err(error) => {
                tracing::warn!(target: "lx::exec", call_id = %ticket.call_id, code = error.code(), "tool result persistence failed");
                let _ = reply.send(Err(HostError::Failed {
                    code: format!("{FINISH_TOOL_FAILED_CODE} · {}", error.code()),
                }));
            }
        }
    }

    fn close_open_part(&mut self, processor: &mut dyn ExecEventProcessor) {
        close_part(
            &mut self.parts,
            &mut self.open_part_index,
            &mut |kind, text| notify_part_closed(processor, kind, text),
        );
    }

    /// 节流 checkpoint；失败只记日志，终态 `finish` 仍是权威写入。
    fn checkpoint(&mut self) {
        if let Err(error) = self
            .db
            .checkpoint(&self.workspace, &self.assistant_id, &self.parts)
        {
            tracing::warn!(target: "lx::exec", code = error.code(), "stream checkpoint failed");
        }
        self.uncheckpointed_bytes = 0;
        self.last_checkpoint = Instant::now();
    }

    /// 整轮最终回复：仅正常完成且文本位于最后一次工具调用之后时才算数。
    ///
    /// 工具前的说明文字在工具启动时已刷到 `stderr`，不能再次作为最终回复输出。
    fn final_message(&self, outcome: &crate::chat::agent_loop::TurnOutcome) -> Option<String> {
        if !matches!(outcome, crate::chat::agent_loop::TurnOutcome::Complete) {
            return None;
        }
        self.parts
            .iter()
            .rev()
            .find(|part| {
                part.kind == PartKind::Text.as_str()
                    && !part.content.trim().is_empty()
                    && self
                        .last_tool_position
                        .is_none_or(|tool_position| part.position > tool_position)
            })
            .map(|part| part.content.clone())
    }
}

/// 本轮固定的执行参数（由顶层编排装配，runner 不再回读配置）。
pub struct ExecTurnConfig {
    pub workspace: PathBuf,
    pub startup_cwd: PathBuf,
    pub cwd: PathBuf,
    pub session_id: String,
    pub user_message_id: String,
    pub assistant_id: String,
    pub prompt_display: String,
    pub model: ExecModelTarget,
    pub context: ModelContext,
    pub exa_api_key: String,
    pub tavily_api_key: String,
    pub mcp_snapshot: Arc<crate::mcp::McpToolSnapshot>,
    pub is_resume: bool,
    pub hook_discovery: super::hooks::ExecHookDiscovery,
}

/// 执行一整轮：装配宿主、驱动事件循环、收尾清理并提交终态。
pub async fn run_exec_turn(
    db: &Database,
    config: ExecTurnConfig,
    processor: &mut dyn ExecEventProcessor,
    stream_factory: Arc<dyn ExecStreamFactory>,
    cancel_rx: watch::Receiver<bool>,
) -> TurnSummary {
    let ExecTurnConfig {
        workspace,
        startup_cwd,
        cwd,
        session_id,
        user_message_id,
        assistant_id,
        prompt_display,
        model,
        mut context,
        exa_api_key,
        tavily_api_key,
        mcp_snapshot,
        is_resume,
        hook_discovery,
    } = config;

    let started_at_ms = crate::db::now_ms();
    processor.on_session_started(&SessionHeader {
        version: env!("CARGO_PKG_VERSION"),
        workdir: &cwd,
        model: &model.model,
        provider: &model.provider,
        session_id: &session_id,
        prompt: &prompt_display,
    });
    let sandbox_plan = exec_sandbox_plan(db, &workspace, &session_id, &cwd);
    let mut hooks_runtime = super::hooks::ExecHooksRuntime::init(
        hook_discovery,
        &workspace,
        &cwd,
        &session_id,
        &model,
        sandbox_plan.mode,
        Arc::clone(&mcp_snapshot),
        processor,
    );
    if let Err(reason) = hooks_runtime
        .run_preflight(
            db,
            &workspace,
            &mut context,
            is_resume,
            &prompt_display,
            processor,
            cancel_rx.clone(),
        )
        .await
    {
        processor.on_warning(&reason);
        let summary = TurnSummary::interrupted(Usage::default());
        let _ = db.finish(
            &workspace,
            &assistant_id,
            &[],
            &db_turn_outcome(&summary.outcome),
            Usage::default(),
        );
        hooks_runtime.finish(db, &workspace, processor).await;
        let _ = processor.on_turn_finished(&summary, None);
        return summary;
    }
    tracing::info!(
        target: "lx::agent",
        session = %session_id,
        provider = %model.provider,
        model = %model.model,
        "agent turn started"
    );

    let (sender, mut receiver) = mpsc::unbounded_channel::<ExecLoopEvent>();
    let process_manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: cwd.clone(),
            chat_session_id: session_id.clone(),
            runtime_epoch: crate::db::new_external_id("epoch"),
        },
        None,
    ));
    // turn 起点：规则文件变化时重载。
    crate::chat::exec_policy::reload_if_changed();
    let executor = AgentTools::new(
        Arc::clone(&process_manager),
        Arc::new(tokio::sync::Mutex::new(TurnExecution::default())),
    )
    .with_recorder(new_mutation_recorder_factory(
        sender.clone(),
        workspace.clone(),
        session_id.clone(),
        user_message_id.clone(),
    ))
    .with_reads(read_registry(&session_id))
    .with_sandbox(sandbox_plan)
    .with_image_support(model.supports_image_input)
    .with_web_search_keys(exa_api_key.clone(), tavily_api_key.clone())
    .with_mcp(
        crate::mcp::global_manager().clone(),
        Arc::clone(&mcp_snapshot),
        session_id.clone(),
    );

    let mut subagent_pool = ExecSubagentPool::new(
        workspace.clone(),
        startup_cwd.clone(),
        cwd.clone(),
        session_id.clone(),
        model.clone(),
        exa_api_key,
        tavily_api_key,
        mcp_snapshot,
        sender.clone(),
        Arc::clone(&stream_factory),
    )
    .with_hooks(
        hooks_runtime.engine().clone(),
        hooks_runtime.base_common().clone(),
        hooks_runtime.default_model(),
        hooks_runtime.mcp_executor(),
    );
    let host = ExecHost::new(sender.clone());
    let stream_one = {
        let factory = Arc::clone(&stream_factory);
        let sender = sender.clone();
        let stream_session_id = session_id.clone();
        move |request: ChatRequest,
              cancel: watch::Receiver<bool>,
              confirm_tx: Option<crate::chat::client::ConfirmedToolSender>| {
            let factory = Arc::clone(&factory);
            let sender = sender.clone();
            let model = model.clone();
            let stream_log = crate::chat::client::StreamLog {
                kind: "exec",
                session_id: Some(stream_session_id.clone()),
                ..crate::chat::client::StreamLog::default()
            };
            async move {
                let emit = request.purpose != crate::chat::events::RequestPurpose::CompactSummary;
                factory
                    .stream_with_log_and_confirm(
                        &model,
                        request,
                        stream_log,
                        cancel,
                        confirm_tx,
                        Box::new(move |deltas| {
                            if !emit {
                                return;
                            }
                            let _ = sender.send(ExecLoopEvent::MainDelta(deltas.to_vec()));
                        }),
                    )
                    .await
            }
        }
    };

    let mut turn_handle = tokio::spawn(crate::chat::agent_loop::run_agent_turn_streaming(
        context,
        host,
        executor,
        stream_one,
        cancel_rx.clone(),
    ));
    let mut approved_external_dirs = Vec::new();
    if !paths_same(&cwd, &startup_cwd) {
        approved_external_dirs.push(cwd.clone());
    }
    let mut runner = ExecRunner::new(
        db,
        workspace.clone(),
        startup_cwd,
        approved_external_dirs,
        session_id.clone(),
        assistant_id.clone(),
    );
    let mut summary: Option<TurnSummary> = None;
    while summary.is_none() {
        tokio::select! {
            joined = &mut turn_handle => summary = Some(join_summary(joined)),
            event = receiver.recv() => match event {
                Some(event) => dispatch_event(
                    event,
                    &mut runner,
                    processor,
                    &mut subagent_pool,
                    &mut hooks_runtime,
                    &sender,
                    &cancel_rx,
                ),
                // 所有发送端已释放：只等轮次本身收尾。
                None => break,
            },
        }
    }
    let summary = match summary {
        Some(summary) => summary,
        None => join_summary(turn_handle.await),
    };
    // 轮次已结束：把队列里剩下的事件处理完（Begin/Finish 回执都在这里收尾）。
    while let Ok(event) = receiver.try_recv() {
        dispatch_event(
            event,
            &mut runner,
            processor,
            &mut subagent_pool,
            &mut hooks_runtime,
            &sender,
            &cancel_rx,
        );
    }

    runner.close_open_part(processor);
    let final_message = runner.final_message(&summary.outcome);
    let parts = std::mem::take(&mut runner.parts);
    drop(runner);

    subagent_pool.shutdown_all(db).await;
    process_manager.shutdown().await;
    hooks_runtime.finish(db, &workspace, processor).await;
    let duration_ms = crate::db::now_ms().saturating_sub(started_at_ms).max(0);
    let stats = crate::db::chat::TurnStats {
        output_tokens: (summary.throughput.output_tokens > 0)
            .then_some(summary.throughput.output_tokens),
        decode_ms: (summary.throughput.decode_ms > 0).then_some(summary.throughput.decode_ms),
        duration_ms: Some(duration_ms),
    };
    if let Err(error) = db.finish_with_billing_stats_and_reason(
        &workspace,
        &assistant_id,
        Some(&parts),
        &db_turn_outcome(&summary.outcome),
        summary.usage,
        summary.billing,
        stats,
        summary.partial_reason.as_deref(),
    ) {
        tracing::warn!(target: "lx::exec", code = error.code(), "turn completion failed");
    }
    let reason = summary.stop_reason();
    if matches!(reason, crate::chat::events::StopReason::Failed { .. }) {
        tracing::warn!(
            target: "lx::agent",
            session = %session_id,
            reason = reason.as_str(),
            usage_input = summary.usage.input,
            usage_output = summary.usage.output,
            "agent turn failed"
        );
    } else {
        tracing::info!(
            target: "lx::agent",
            session = %session_id,
            reason = reason.as_str(),
            usage_input = summary.usage.input,
            usage_output = summary.usage.output,
            "agent turn finished"
        );
    }
    let _ = processor.on_turn_finished(&summary, final_message.as_deref());
    summary
}

/// 主轮自动压缩：把摘要写成会话检查点（与子 agent 同口径）。
///
/// 内存历史已被 loop 裁剪；不落库会让 `exec resume` / TUI 恢复时丢失检查点。
fn commit_main_compact(
    db: &Database,
    workspace: &Path,
    session_id: &str,
    notice: &AutoCompactNotice,
) -> Result<(), crate::db::DbError> {
    db.persist_auto_compact_boundary(workspace, session_id, &notice.summary, &notice.model_label)?;
    Ok(())
}

/// loop 结局 → DB 终态（`complete` 的 stop reason 与事件层同口径）。
fn db_turn_outcome(outcome: &crate::chat::agent_loop::TurnOutcome) -> crate::db::chat::TurnOutcome {
    match outcome {
        crate::chat::agent_loop::TurnOutcome::Complete => crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        crate::chat::agent_loop::TurnOutcome::Interrupted => {
            crate::db::chat::TurnOutcome::Interrupted
        }
        crate::chat::agent_loop::TurnOutcome::Failed { code } => {
            crate::db::chat::TurnOutcome::Failed {
                error_code: code.clone(),
            }
        }
    }
}

/// 事件 → 主 runner / 子 agent 池 / Hook 运行时。
fn dispatch_event(
    event: ExecLoopEvent,
    runner: &mut ExecRunner<'_>,
    processor: &mut dyn ExecEventProcessor,
    subagents: &mut ExecSubagentPool,
    hooks_runtime: &mut super::hooks::ExecHooksRuntime,
    sender: &mpsc::UnboundedSender<ExecLoopEvent>,
    cancel: &watch::Receiver<bool>,
) {
    match event {
        ExecLoopEvent::Host(AgentHostRequest::Subagent { call_id, op, reply }) => {
            subagents.handle_op(
                runner.db,
                &runner.assistant_id,
                call_id.as_deref(),
                op,
                cancel,
                reply,
            );
        }
        ExecLoopEvent::Host(AgentHostRequest::RunHook { request, reply }) => {
            hooks_runtime.spawn_loop_hook(request, reply, sender.clone(), cancel.clone(), None);
        }
        ExecLoopEvent::Host(AgentHostRequest::DrainAsyncHooks { reply }) => {
            hooks_runtime.drain_async_completions(runner.db, &runner.workspace, processor);
            let _ = reply.send(hooks_runtime.take_async_contexts());
        }
        ExecLoopEvent::Subagent(ExecSubagentEvent::Host {
            agent_id,
            request: AgentHostRequest::RunHook { request, reply },
            ..
        }) => {
            let role = subagents.role_of(&agent_id);
            hooks_runtime.spawn_loop_hook(
                request,
                reply,
                sender.clone(),
                cancel.clone(),
                Some((agent_id, role)),
            );
        }
        ExecLoopEvent::Subagent(ExecSubagentEvent::Host {
            request: AgentHostRequest::DrainAsyncHooks { reply },
            ..
        }) => {
            hooks_runtime.drain_async_completions(runner.db, &runner.workspace, processor);
            let _ = reply.send(hooks_runtime.take_async_contexts());
        }
        ExecLoopEvent::Subagent(event) => subagents.handle_event(runner.db, event),
        other => {
            if let Some(new_cwd) = runner.handle_event(other, processor) {
                subagents.set_cwd(new_cwd);
            }
        }
    }
}

fn join_summary(result: Result<TurnSummary, tokio::task::JoinError>) -> TurnSummary {
    match result {
        Ok(summary) => summary,
        Err(error) => {
            tracing::error!(target: "lx::exec", %error, "agent turn task aborted");
            TurnSummary::failed(AGENT_TURN_ABORTED_CODE, Usage::default())
        }
    }
}

fn fail_reply<T>(reply: oneshot::Sender<Result<T, HostError>>, prefix: &str, code: &str) {
    let _ = reply.send(Err(HostError::Failed {
        code: format!("{prefix} · {code}"),
    }));
}

/// 闭合开放 part：写完成时刻并通知处理器（思考块/正文块各自成段）。
fn close_part(
    parts: &mut [ChatPart],
    open_part_index: &mut Option<usize>,
    on_part_closed: &mut impl FnMut(PartKind, &str),
) {
    let Some(index) = open_part_index.take() else {
        return;
    };
    let Some(part) = parts.get_mut(index) else {
        return;
    };
    part.completed_at_ms = Some(crate::db::now_ms());
    on_part_closed(part_kind_of(&part.kind), &part.content);
}

/// 存储值 → 强类型 part kind；未知值按正文处理（老库兜底）。
fn part_kind_of(kind: &str) -> PartKind {
    if kind == PartKind::Reasoning.as_str() {
        PartKind::Reasoning
    } else {
        PartKind::Text
    }
}

fn notify_part_closed(processor: &mut dyn ExecEventProcessor, kind: PartKind, text: &str) {
    match kind {
        PartKind::Reasoning => processor.on_reasoning(text),
        PartKind::Text => processor.on_assistant_text(text),
    }
}

/// 增量聚合：同 kind 续写；换 kind 先闭合旧块；终态事件闭合当前块。
pub(crate) fn append_deltas_to_parts(
    parts: &mut Vec<ChatPart>,
    next_position: &mut i64,
    open_part_index: &mut Option<usize>,
    deltas: &[ChatDelta],
    mut on_part_closed: impl FnMut(PartKind, &str),
) {
    for delta in deltas {
        match delta {
            ChatDelta::Part(delta) => {
                let meta_json = delta
                    .metadata
                    .as_ref()
                    .and_then(|metadata| serde_json::to_string(metadata).ok())
                    .filter(|raw| !raw.is_empty());
                let open_matches = open_part_index
                    .and_then(|index| parts.get(index))
                    .is_some_and(|part| {
                        part.kind == delta.kind.as_str() && part.provider_metadata_json.is_none()
                    });
                // 对齐 `stream.rs::append_stream_delta`：
                // 1) 空文本 + 签名：绑定到无签名的相邻同 kind part；
                // 2) 非空无签名文本：续写无签名的相邻同 kind part；
                // 3) 其余情形（新签名块、已有签名的块后续来新文本）先闭合旧块再新建，避免覆盖前一个签名。
                let can_merge = open_matches
                    && ((delta.text.is_empty() && meta_json.is_some()) || meta_json.is_none());
                if can_merge {
                    if let Some(part) = open_part_index.and_then(|index| parts.get_mut(index)) {
                        part.content.push_str(&delta.text);
                        if let Some(json) = meta_json {
                            part.provider_metadata_json = Some(json);
                        }
                        part.ended_at_ms = Some(crate::db::now_ms());
                    }
                    continue;
                }
                if delta.text.is_empty() && meta_json.is_none() {
                    continue;
                }
                close_part(parts, open_part_index, &mut on_part_closed);
                let now = crate::db::now_ms();
                parts.push(ChatPart {
                    position: *next_position,
                    kind: delta.kind.as_str().to_string(),
                    content: delta.text.clone(),
                    provider_metadata_json: meta_json,
                    started_at_ms: Some(now),
                    ended_at_ms: Some(now),
                    completed_at_ms: None,
                });
                *next_position = next_position.saturating_add(1);
                *open_part_index = Some(parts.len().saturating_sub(1));
            }
            ChatDelta::ReasoningEnded { .. }
            | ChatDelta::ToolInputStarted { .. }
            | ChatDelta::ResponseFinished { .. }
            | ChatDelta::Finished { .. } => {
                close_part(parts, open_part_index, &mut on_part_closed);
            }
            _ => {}
        }
    }
}

/// 工具结局 → DB 结算记录（取消不带结果体，失败与成功都带规范化 JSON）。
pub(crate) fn db_result_of(outcome: &ToolOutcome, model_output: Option<String>) -> ToolCallResult {
    match outcome {
        ToolOutcome::Cancelled => ToolCallResult {
            status: ToolTerminalStatus::Cancelled,
            result_json: None,
            error_text: None,
            model_output,
        },
        ToolOutcome::Executed(execution) => ToolCallResult {
            status: if execution.is_failure() {
                ToolTerminalStatus::Failed
            } else {
                ToolTerminalStatus::Completed
            },
            result_json: crate::chat::tools::to_result_json(execution),
            error_text: failure_text(execution),
            model_output,
        },
    }
}

/// 失败原因（给模型与 `--json` 的精简单行；不含文件内容与命令输出）。
fn failure_text(execution: &ToolExecutionResult) -> Option<String> {
    match execution {
        ToolExecutionResult::Failed { message, .. } => Some(message.chars().take(512).collect()),
        ToolExecutionResult::Process(result) => result
            .failure_message()
            .map(|message| message.chars().take(512).collect()),
        _ => None,
    }
}

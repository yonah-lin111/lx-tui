//! Agent loop 单元测试：脚本化假 transport + 可控 host / executor。
//!
//! 这里证明的是**编排不变量**：ordinal 串行顺序、DB ack 门槛、取消语义、限额与 usage
//! 累加。端到端（真 DB + 真文件 + 事件层握手）由 `src/event/chat/tests.rs` 覆盖。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;

use super::*;
use crate::chat::client::StreamOutcome;
use crate::chat::events::{PartDelta, PartKind};
use crate::chat::tools::AskAnswers;
use crate::chat::tools::{self, ToolContext, ToolErrorCode};

mod ask_turn;
mod auto_compact;
mod context;
mod cwd_switch;
mod doom_loop;
mod hooks;
mod hybrid;
mod limits;
mod list_agents_dedup;
mod malformed_args;
mod parallel;
mod sandbox_rules;
mod steer;
mod streaming;

/// 一次 host 往返的记录（可观测的执行顺序）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum HostTrace {
    Begin(String),
    /// 向 UI 提问（call ID + 题数）。
    Ask(String, usize),
    /// 向 UI 异步登记提问（call ID + 题数）。
    AskAsync(String, usize),
    /// 工作目录切换（call ID + directory 参数）。
    ChangeDirectory(String, String),
    /// call ID + 是否为「未执行就取消」结算。
    Finish(String, bool),
    /// 沙箱审批（种类）。
    Approval(crate::chat::sandbox::SandboxApprovalKind),
}

/// 脚本化的 `take_steer_inputs` 回执队列；用尽后返回空批次。
type SteerScript = VecDeque<Result<Vec<SteerInput>, HostError>>;

/// steer 相关往返的可观测顺序（与工具 trace 分开，避免影响旧用例的精确断言）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum SteerTrace {
    /// `take_steer_inputs`
    Take,
    /// `has_pending_steers` 的回执值
    HasPending(bool),
    /// `notify_auto_compact`（压缩检查点已持久化）
    AutoCompact,
}

/// 第 N 次 begin 成功后触发取消的脚本。
type BeginCancel = Option<(watch::Sender<bool>, usize)>;

/// `RecordingHost` 捕获的 `change_directory` 请求参数记录（call_id, current_cwd, directory, reason）。
type CwdRequestRecord = (String, PathBuf, String, Option<String>);

/// 可控 host：记录每次请求，并按脚本注入失败。
#[derive(Clone)]
struct RecordingHost {
    trace: Arc<Mutex<Vec<HostTrace>>>,
    /// 依次消费的 begin 注入结果；`None` 表示该次 begin 成功。
    begin_failures: Arc<Mutex<VecDeque<Option<HostError>>>>,
    /// 依次消费的 finish 注入结果；用尽后一律成功。
    finish_failures: Arc<Mutex<Vec<HostError>>>,
    /// 已发放的 ticket（验证 begin 的 ticket 被原样交给 finish）。
    issued: Arc<Mutex<Vec<ToolCallTicket>>>,
    /// 每次 `BeginTool` 收到的调用快照（验证畸形参数规范化为 `{}`）。
    begun_calls: Arc<Mutex<Vec<ReadyToolCall>>>,
    /// 每次 `FinishTool` 收到的结局快照（验证跳过执行器后直接结算为 `InvalidArguments`）。
    finished_outcomes: Arc<Mutex<Vec<(String, ToolOutcome)>>>,
    /// 提问回执脚本（默认空答案）。`HostError` 可 Clone，可重复消费。
    ask_result: Arc<Mutex<Result<AskSubmission, HostError>>>,
    /// 异步提问登记回执脚本（默认成功）。
    ask_async_result: Arc<Mutex<Result<(), HostError>>>,
    /// 子 agent 控制操作回执（默认取消：模拟无事件层）。
    subagent_result: Arc<Mutex<Result<crate::chat::agent::SubagentOutcome, HostError>>>,
    subagent_queue: Arc<Mutex<VecDeque<Result<crate::chat::agent::SubagentOutcome, HostError>>>>,
    /// 收到的子 agent 控制操作（断言有没有真正下发给事件层）。
    subagent_ops: Arc<Mutex<Vec<crate::chat::agent::SubagentOp>>>,
    /// Hybrid 外部 agent 操作回执（默认取消：模拟无事件层）。
    hybrid_result: Arc<Mutex<Result<crate::chat::hybrid::HybridOutcome, HostError>>>,
    /// 收到的 Hybrid 外部 agent 操作（断言有没有真正下发给事件层）。
    hybrid_ops: Arc<Mutex<Vec<(String, crate::chat::hybrid::HybridOp)>>>,
    /// 依次消费的 steer 批次；用尽后返回空批次。
    steer_batches: Arc<Mutex<SteerScript>>,
    /// 依次消费的 `has_pending_steers` 回执；用尽后 false。
    pending_steers: Arc<Mutex<VecDeque<bool>>>,
    /// steer / 压缩的调用顺序。
    steer_trace: Arc<Mutex<Vec<SteerTrace>>>,
    /// 第 N 次 begin 成功后触发取消（模拟批次 begin 期间按 Esc）。
    cancel_on_begin: Arc<Mutex<BeginCancel>>,
    /// 沙箱审批回执（默认事件层不可用）。
    sandbox_result: Arc<Mutex<Result<crate::chat::sandbox::SandboxApprovalDecision, HostError>>>,
    /// `change_directory` 脚本化回执队列（用尽后返回未脚本化失败）。
    cwd_results: Arc<Mutex<VecDeque<Result<ChangeDirectoryHostOutcome, HostError>>>>,
    /// 收到的 `change_directory` 请求快照（call_id, current_cwd, directory, reason）。
    cwd_requests: Arc<Mutex<Vec<CwdRequestRecord>>>,
    /// 收到的 `change_directory` 触发方式快照。
    cwd_triggers: Arc<Mutex<Vec<ChangeDirectoryTrigger>>>,
    /// `enter_plan` 脚本化结果（默认 Cancelled）。
    enter_plan_result: Arc<Mutex<Result<EnterPlanOutcome, HostError>>>,
}

impl Default for RecordingHost {
    fn default() -> Self {
        Self {
            trace: Arc::new(Mutex::new(Vec::new())),
            begin_failures: Arc::new(Mutex::new(VecDeque::new())),
            finish_failures: Arc::new(Mutex::new(Vec::new())),
            issued: Arc::new(Mutex::new(Vec::new())),
            begun_calls: Arc::new(Mutex::new(Vec::new())),
            finished_outcomes: Arc::new(Mutex::new(Vec::new())),
            ask_result: Arc::new(Mutex::new(Ok(AskSubmission::default()))),
            ask_async_result: Arc::new(Mutex::new(Ok(()))),
            subagent_result: Arc::new(Mutex::new(Err(HostError::Cancelled))),
            subagent_queue: Arc::new(Mutex::new(VecDeque::new())),
            subagent_ops: Arc::new(Mutex::new(Vec::new())),
            hybrid_result: Arc::new(Mutex::new(Err(HostError::Cancelled))),
            hybrid_ops: Arc::new(Mutex::new(Vec::new())),
            steer_batches: Arc::new(Mutex::new(VecDeque::new())),
            pending_steers: Arc::new(Mutex::new(VecDeque::new())),
            steer_trace: Arc::new(Mutex::new(Vec::new())),
            cancel_on_begin: Arc::new(Mutex::new(None)),
            sandbox_result: Arc::new(Mutex::new(Err(HostError::Failed {
                code: "approval not scripted".into(),
            }))),
            cwd_results: Arc::new(Mutex::new(VecDeque::new())),
            cwd_requests: Arc::new(Mutex::new(Vec::new())),
            cwd_triggers: Arc::new(Mutex::new(Vec::new())),
            enter_plan_result: Arc::new(Mutex::new(Err(HostError::Cancelled))),
        }
    }
}

impl RecordingHost {
    fn new() -> Self {
        Self::default()
    }

    /// 沙箱审批回给定裁决。
    fn approving(decision: crate::chat::sandbox::SandboxApprovalDecision) -> Self {
        let host = Self::new();
        *host.sandbox_result.lock().expect("lock") = Ok(decision);
        host
    }

    /// 提问时回这些答案（按题目 id 映射）。
    fn answering(answers: AskAnswers) -> Self {
        let host = Self::new();
        *host.ask_result.lock().expect("lock") = Ok(AskSubmission::from_answers(answers));
        host
    }

    /// 提问时注入错误（模拟取消 / 事件层失败）。
    fn ask_failing(error: HostError) -> Self {
        let host = Self::new();
        *host.ask_result.lock().expect("lock") = Err(error);
        host
    }

    fn with_begin_failure(error: HostError) -> Self {
        let host = Self::new();
        host.begin_failures
            .lock()
            .expect("lock")
            .push_back(Some(error));
        host
    }

    /// 前 `successful` 次 begin 成功，随后一次注入失败（并行批次中途失败）。
    fn with_begin_failure_after(successful: usize, error: HostError) -> Self {
        let host = Self::new();
        let mut failures = host.begin_failures.lock().expect("lock");
        for _ in 0..successful {
            failures.push_back(None);
        }
        failures.push_back(Some(error));
        drop(failures);
        host
    }

    fn with_finish_failure(error: HostError) -> Self {
        let host = Self::new();
        host.finish_failures.lock().expect("lock").push(error);
        host
    }

    /// 第 `after` 次 begin 成功后触发取消（批次 begin 期间按 Esc）。
    fn with_begin_cancel(sender: watch::Sender<bool>, after: usize) -> Self {
        let host = Self::new();
        *host.cancel_on_begin.lock().expect("lock") = Some((sender, after));
        host
    }

    /// 子 agent 控制工具调用回执成功（模拟事件层派发）。
    fn subagent_returning(outcome: crate::chat::agent::SubagentOutcome) -> Self {
        let host = Self::new();
        *host.subagent_result.lock().expect("lock") = Ok(outcome);
        host
    }

    fn with_subagent_results(
        self,
        outcomes: Vec<Result<crate::chat::agent::SubagentOutcome, HostError>>,
    ) -> Self {
        *self.subagent_queue.lock().expect("lock") = outcomes.into();
        self
    }

    fn subagent_ops(&self) -> Vec<crate::chat::agent::SubagentOp> {
        self.subagent_ops.lock().expect("lock").clone()
    }

    /// Hybrid 外部 agent 工具调用回执成功（模拟事件层派发）。
    fn hybrid_returning(outcome: crate::chat::hybrid::HybridOutcome) -> Self {
        let host = Self::new();
        *host.hybrid_result.lock().expect("lock") = Ok(outcome);
        host
    }

    /// Hybrid 外部 agent 工具调用注入错误（模拟取消 / 不可用）。
    fn hybrid_failing(error: HostError) -> Self {
        let host = Self::new();
        *host.hybrid_result.lock().expect("lock") = Err(error);
        host
    }

    fn hybrid_ops(&self) -> Vec<(String, crate::chat::hybrid::HybridOp)> {
        self.hybrid_ops.lock().expect("lock").clone()
    }

    fn trace(&self) -> Vec<HostTrace> {
        self.trace.lock().expect("lock").clone()
    }

    /// 下一次 `take_steer_inputs` 返回这一批 steer。
    fn with_steer_batch(self, inputs: Vec<SteerInput>) -> Self {
        self.steer_batches
            .lock()
            .expect("lock")
            .push_back(Ok(inputs));
        self
    }

    /// 下一次 `take_steer_inputs` 注入错误。
    fn with_steer_error(self, error: HostError) -> Self {
        self.steer_batches
            .lock()
            .expect("lock")
            .push_back(Err(error));
        self
    }

    /// 依次返回 `has_pending_steers` 的探测结果；用尽后 false。
    fn with_pending_steers(self, pending: impl IntoIterator<Item = bool>) -> Self {
        self.pending_steers.lock().expect("lock").extend(pending);
        self
    }

    fn with_enter_plan_result(self, result: Result<EnterPlanOutcome, HostError>) -> Self {
        *self.enter_plan_result.lock().expect("lock") = result;
        self
    }

    fn steer_trace(&self) -> Vec<SteerTrace> {
        self.steer_trace.lock().expect("lock").clone()
    }

    /// 追加一次 `change_directory` 脚本化回执。
    fn with_cwd_outcome(self, result: Result<ChangeDirectoryHostOutcome, HostError>) -> Self {
        self.cwd_results.lock().expect("lock").push_back(result);
        self
    }

    fn cwd_requests(&self) -> Vec<CwdRequestRecord> {
        self.cwd_requests.lock().expect("lock").clone()
    }

    fn cwd_triggers(&self) -> Vec<ChangeDirectoryTrigger> {
        self.cwd_triggers.lock().expect("lock").clone()
    }
}

impl AgentHost for RecordingHost {
    fn send(&mut self, request: AgentHostRequest) {
        match request {
            AgentHostRequest::ApproveSandbox { request, reply, .. } => {
                self.trace
                    .lock()
                    .expect("lock")
                    .push(HostTrace::Approval(request.kind));
                let result = self.sandbox_result.lock().expect("lock").clone();
                let _ = reply.send(result);
            }
            AgentHostRequest::UserShellUpdates { reply }
            | AgentHostRequest::RuntimeStateUpdates { reply } => {
                let _ = reply.send(Vec::new());
            }
            AgentHostRequest::SteerInputs { reply, .. } => {
                self.steer_trace
                    .lock()
                    .expect("lock")
                    .push(SteerTrace::Take);
                let result = self
                    .steer_batches
                    .lock()
                    .expect("lock")
                    .pop_front()
                    .unwrap_or_else(|| Ok(Vec::new()));
                let _ = reply.send(result);
            }
            AgentHostRequest::HasPendingSteers { reply } => {
                let pending = self
                    .pending_steers
                    .lock()
                    .expect("lock")
                    .pop_front()
                    .unwrap_or(false);
                self.steer_trace
                    .lock()
                    .expect("lock")
                    .push(SteerTrace::HasPending(pending));
                let _ = reply.send(pending);
            }
            AgentHostRequest::Subagent { op, reply, .. } => {
                self.subagent_ops.lock().expect("lock").push(op);
                let result = self
                    .subagent_queue
                    .lock()
                    .expect("lock")
                    .pop_front()
                    .unwrap_or_else(|| self.subagent_result.lock().expect("lock").clone());
                let _ = reply.send(result);
            }
            AgentHostRequest::HybridAgent { call_id, op, reply } => {
                self.hybrid_ops.lock().expect("lock").push((call_id, op));
                let result = self.hybrid_result.lock().expect("lock").clone();
                let _ = reply.send(result);
            }
            AgentHostRequest::AskUser {
                call_id,
                questions,
                reply,
            } => {
                self.trace
                    .lock()
                    .expect("lock")
                    .push(HostTrace::Ask(call_id, questions.len()));
                let result = self.ask_result.lock().expect("lock").clone();
                let _ = reply.send(result);
            }
            AgentHostRequest::AskUserAsync {
                call_id,
                questions,
                reply,
            } => {
                self.trace
                    .lock()
                    .expect("lock")
                    .push(HostTrace::AskAsync(call_id, questions.len()));
                let result = self.ask_async_result.lock().expect("lock").clone();
                let _ = reply.send(result);
            }
            AgentHostRequest::EnterPlan { reply, .. } => {
                let result = self.enter_plan_result.lock().expect("lock").clone();
                let _ = reply.send(result);
            }
            AgentHostRequest::RequestBuild { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::ChangeDirectory {
                call_id,
                current_cwd,
                directory,
                reason,
                trigger,
                reply,
            } => {
                self.trace
                    .lock()
                    .expect("lock")
                    .push(HostTrace::ChangeDirectory(
                        call_id.clone(),
                        directory.clone(),
                    ));
                self.cwd_requests.lock().expect("lock").push((
                    call_id,
                    current_cwd,
                    directory,
                    reason,
                ));
                self.cwd_triggers.lock().expect("lock").push(trigger);
                let result = self
                    .cwd_results
                    .lock()
                    .expect("lock")
                    .pop_front()
                    .unwrap_or_else(|| {
                        Err(HostError::Failed {
                            code: "change_directory not scripted".into(),
                        })
                    });
                let _ = reply.send(result);
            }
            AgentHostRequest::BeginTool { call, reply } => {
                self.begun_calls.lock().expect("lock").push(call.clone());
                self.trace
                    .lock()
                    .expect("lock")
                    .push(HostTrace::Begin(call.call_id.clone()));
                let injected = {
                    let mut failures = self.begin_failures.lock().expect("lock");
                    failures.pop_front().flatten()
                };
                if let Some(error) = injected {
                    let _ = reply.send(Err(error));
                    return;
                }
                let ticket = ToolCallTicket {
                    session_id: "s".into(),
                    message_id: "m".into(),
                    call_id: call.call_id.clone(),
                    position: self.issued.lock().expect("lock").len() as i64,
                    started_at_ms: 0,
                };
                self.issued.lock().expect("lock").push(ticket.clone());
                // 真实事件层在回执前完成 DB pending + running + 状态推进；此处同步模拟。
                let _ = reply.send(Ok(ticket));
                let issued_count = self.issued.lock().expect("lock").len();
                let should_cancel = {
                    let trigger = self.cancel_on_begin.lock().expect("lock");
                    trigger
                        .as_ref()
                        .is_some_and(|(_, after)| *after == issued_count)
                };
                if should_cancel {
                    let sender = self
                        .cancel_on_begin
                        .lock()
                        .expect("lock")
                        .take()
                        .map(|(sender, _)| sender);
                    if let Some(sender) = sender {
                        let _ = sender.send(true);
                    }
                }
            }
            AgentHostRequest::FinishTool {
                ticket,
                outcome,
                reply,
                ..
            } => {
                // ticket 必须来自 begin（同一 call ID）。
                let issued = self.issued.lock().expect("lock").clone();
                let known = issued.iter().any(|known| known.call_id == ticket.call_id);
                self.finished_outcomes
                    .lock()
                    .expect("lock")
                    .push((ticket.call_id.clone(), outcome.clone()));
                self.trace.lock().expect("lock").push(HostTrace::Finish(
                    ticket.call_id.clone(),
                    outcome == ToolOutcome::Cancelled,
                ));
                if !known {
                    let _ = reply.send(Err(HostError::Failed {
                        code: "missing ticket".into(),
                    }));
                    return;
                }
                let injected = {
                    let mut failures = self.finish_failures.lock().expect("lock");
                    if failures.is_empty() {
                        None
                    } else {
                        Some(failures.remove(0))
                    }
                };
                let _ = reply.send(match injected {
                    Some(error) => Err(error),
                    None => Ok(()),
                });
            }
            AgentHostRequest::RunHook { reply, .. } => {
                let _ = reply.send(crate::chat::hooks::HookDispatchResponse::default());
            }
            AgentHostRequest::DrainAsyncHooks { reply } => {
                let _ = reply.send(Vec::new());
            }
        }
    }

    fn notify_auto_compact(
        &mut self,
        _notice: &crate::chat::compact::AutoCompactNotice,
    ) -> impl std::future::Future<Output = Result<(), HostError>> + Send {
        self.steer_trace
            .lock()
            .expect("lock")
            .push(SteerTrace::AutoCompact);
        async { Ok(()) }
    }
}

/// 记录执行顺序并真正执行文件工具（保证“前一结果对后一调用可见”可断言）。
struct RecordingExecutor {
    executed: Arc<Mutex<Vec<String>>>,
    /// 可选：执行后触发取消（模拟 Esc 落在两个工具之间）。
    cancel: Option<watch::Sender<bool>>,
}

impl RecordingExecutor {
    fn new() -> Self {
        Self {
            executed: Arc::new(Mutex::new(Vec::new())),
            cancel: None,
        }
    }

    fn cancelling(sender: watch::Sender<bool>) -> Self {
        Self {
            executed: Arc::new(Mutex::new(Vec::new())),
            cancel: Some(sender),
        }
    }
}

impl ToolExecutor for RecordingExecutor {
    async fn execute(&self, cwd: &Path, call: &ReadyToolCall) -> ToolExecutionResult {
        self.executed
            .lock()
            .expect("lock")
            .push(call.call_id.clone());
        let context = ToolContext::new(cwd.to_path_buf());
        let result = tools::execute(&context, &call.name, &call.arguments_json);
        if let Some(cancel) = &self.cancel {
            let _ = cancel.send(true);
        }
        result
    }
}

/// 脚本化假 transport：每次调用消费一段预置 delta；记录收到的请求。
struct Script {
    steps: Mutex<Vec<Vec<ChatDelta>>>,
    stop: StopReason,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
}

impl Script {
    fn new(steps: Vec<Vec<ChatDelta>>, stop: StopReason) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps),
            stop,
            requests: Arc::new(Mutex::new(Vec::new())),
        })
    }

    /// 返回可注入 `run_agent_turn` 的 stream 闭包（脚本用尽后复用最后一段）。
    fn stream_one(
        self: &Arc<Self>,
    ) -> impl Fn(ChatRequest, watch::Receiver<bool>) -> std::future::Ready<StreamOutcome> {
        let script = self.clone();
        move |request, _cancel| {
            script.requests.lock().expect("lock").push(request);
            let mut steps = script.steps.lock().expect("lock");
            let mut deltas = if steps.len() > 1 {
                steps.remove(0)
            } else {
                steps.first().cloned().unwrap_or_default()
            };
            let stop = script.stop.clone();
            deltas.push(ChatDelta::Finished {
                reason: stop.clone(),
            });
            std::future::ready(StreamOutcome {
                deltas,
                stop,
                metrics: Default::default(),
            })
        }
    }

    fn request_count(&self) -> usize {
        self.requests.lock().expect("lock").len()
    }

    fn items_of(&self, index: usize) -> Vec<ModelItem> {
        self.requests
            .lock()
            .expect("lock")
            .get(index)
            .map(|request| request.items.clone())
            .unwrap_or_default()
    }

    fn system_prompts(&self) -> Vec<Option<String>> {
        self.requests
            .lock()
            .expect("lock")
            .iter()
            .map(|request| request.system_prompt.clone())
            .collect()
    }

    fn captured_requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

/// 一次工具调用的 delta 序列（Started + Ended + 可选 usage + ResponseFinished）。
fn tool_calls(calls: &[(&str, &str, &str, usize)], usage: Option<(i64, i64)>) -> Vec<ChatDelta> {
    let mut deltas = Vec::new();
    for (call_id, name, arguments, ordinal) in calls {
        deltas.push(ChatDelta::ToolInputStarted {
            call_id: (*call_id).into(),
            name: (*name).into(),
            ordinal: *ordinal,
        });
        deltas.push(ChatDelta::ToolInputEnded {
            call_id: (*call_id).into(),
            arguments_json: (*arguments).into(),
            provider_metadata_json: None,
        });
    }
    if let Some((input, output)) = usage {
        deltas.push(ChatDelta::Usage(Usage {
            input: Some(input),
            output: Some(output),
            cache_read: None,
            cache_write: None,
            reasoning: None,
            reported_cost_nano_usd: None,
        }));
    }
    deltas.push(ChatDelta::ResponseFinished {
        stop: ModelStepStop::ToolCalls,
    });
    deltas
}

/// 无工具的最终响应。
fn final_response(text: &str, usage: Option<(i64, i64)>) -> Vec<ChatDelta> {
    let mut deltas = vec![ChatDelta::Part(PartDelta {
        kind: PartKind::Text,
        text: text.into(),
        metadata: None,
    })];
    if let Some((input, output)) = usage {
        deltas.push(ChatDelta::Usage(Usage {
            input: Some(input),
            output: Some(output),
            cache_read: None,
            cache_write: None,
            reasoning: None,
            reported_cost_nano_usd: None,
        }));
    }
    deltas.push(ChatDelta::ResponseFinished {
        stop: ModelStepStop::Final,
    });
    deltas
}

/// 独立临时工作目录（drop 时递归删除）。
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "lx-agent-loop-{}-{label}-{sequence}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create fixture root");
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).expect("read fixture file")
    }

    fn exists(&self, name: &str) -> bool {
        self.root.join(name).exists()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 空上下文（编排断言不依赖 turns/model）。
fn context(cwd: &Path) -> ModelContext {
    ModelContext::new(
        ChatRequest {
            turns: Vec::new(),
            items: Vec::new(),
            model: crate::db::chat::ModelSnapshot {
                provider: "example".into(),
                model: "example".into(),
                variant: None,
            },
            variant_params: None,
            purpose: crate::chat::events::RequestPurpose::Chat,
            system_prompt: None,
            tools: std::sync::Arc::new(Vec::new()),
            cache: Default::default(),
        },
        cwd.to_path_buf(),
    )
}

/// 未取消的通道：loop 只读 `borrow()`，sender 泄漏到进程结束以保持 false。
fn no_cancel() -> watch::Receiver<bool> {
    let (sender, receiver) = watch::channel(false);
    Box::leak(Box::new(sender));
    receiver
}

/// write(ordinal 1) + read(ordinal 0) 的响应里，执行顺序必须是 ordinal 顺序。
#[tokio::test]
async fn executes_tool_calls_in_ordinal_order_not_arrival_order() {
    let fixture = Fixture::new("ordinal");
    let write_args = r#"{"path":"note.txt","content":"hello\n"}"#.to_string();
    let read_args = r#"{"path":"note.txt"}"#.to_string();
    let script = Script::new(
        vec![
            // 故意让 read（ordinal 1）先到达，write（ordinal 0）后到达。
            tool_calls(
                &[
                    ("call_read", "read", &read_args, 1),
                    ("call_write", "write", &write_args, 0),
                ],
                Some((10, 2)),
            ),
            final_response("done", Some((4, 3))),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        executed.lock().expect("lock").as_slice(),
        &["call_write".to_string(), "call_read".to_string()],
        "执行顺序取供应商 ordinal，不是到达顺序"
    );
    // 每次都夹在 begin/finish 之间（DB ack 门槛），且严格串行。
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("call_write".into()),
            HostTrace::Finish("call_write".into(), false),
            HostTrace::Begin("call_read".into()),
            HostTrace::Finish("call_read".into(), false),
        ]
    );
    assert_eq!(fixture.read("note.txt"), "hello\n");
}

/// 结果成对进入下一次采样：write 的调用 + read 的调用 + 两条结果按 ordinal 顺序。
#[tokio::test]
async fn tool_calls_and_results_are_paired_in_next_request() {
    let fixture = Fixture::new("feed-forward");
    let write_args = r#"{"path":"a.txt","content":"x\n"}"#.to_string();
    let read_args = r#"{"path":"a.txt"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(
                &[
                    ("c1", "write", &write_args, 0),
                    ("c2", "read", &read_args, 1),
                ],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    // 第二个请求里 read 的结果是 write 刚写下的内容（前一调用对后一调用可见）。
    let items = script.items_of(1);
    assert!(matches!(
        items.first(),
        Some(ModelItem::AssistantToolCall { call_id, .. }) if call_id == "c1"
    ));
    assert!(matches!(
        items.get(1),
        Some(ModelItem::AssistantToolCall { call_id, .. }) if call_id == "c2"
    ));
    let read_result = items.iter().find_map(|item| match item {
        ModelItem::ToolResult {
            call_id, content, ..
        } if call_id == "c2" => Some(content.clone()),
        _ => None,
    });
    let read_result = read_result.expect("read result present");
    assert!(
        read_result.contains("x"),
        "read 必须看到刚写入的内容: {read_result}"
    );
    assert!(
        items.iter().any(|item| matches!(
            item,
            ModelItem::ToolResult { call_id, is_error: false, .. } if call_id == "c1"
        )),
        "两个结果都回传模型"
    );
}

/// pending 入库失败：不执行文件 IO，整轮失败。
#[tokio::test]
async fn begin_failure_skips_file_io_and_fails_turn() {
    let fixture = Fixture::new("begin-fail");
    let write_args = r#"{"path":"never.txt","content":"x"}"#.to_string();
    let script = Script::new(
        vec![tool_calls(&[("c1", "write", &write_args, 0)], None)],
        StopReason::Complete,
    );
    let host = RecordingHost::with_begin_failure(HostError::Failed {
        code: "pending failed".into(),
    });
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "pending failed".into()
        }
    );
    assert!(
        executed.lock().expect("lock").is_empty(),
        "pending 失败后不得执行文件 IO"
    );
    assert!(!fixture.exists("never.txt"), "无文件副作用");
}

/// 结果落库失败：不重试写入，整轮失败（文件可能已变化）。
#[tokio::test]
async fn finish_failure_does_not_retry_the_write() {
    let fixture = Fixture::new("finish-fail");
    let write_args = r#"{"path":"once.txt","content":"v1"}"#.to_string();
    let script = Script::new(
        vec![tool_calls(&[("c1", "write", &write_args, 0)], None)],
        StopReason::Complete,
    );
    let host = RecordingHost::with_finish_failure(HostError::Failed {
        code: "result persistence failed".into(),
    });
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "result persistence failed".into()
        }
    );
    assert_eq!(executed.lock().expect("lock").len(), 1, "只执行一次");
    assert_eq!(fixture.read("once.txt"), "v1", "文件已写入且不重复写");
}

/// 参数不是 JSON 对象：绝不进入执行器，经 `BeginTool`/`FinishTool` 结算为 `{}`，连续 3 步熔断。
#[tokio::test]
async fn invalid_arguments_never_reach_executor_and_trip_circuit_breaker() {
    let fixture = Fixture::new("invalid-args");
    let step = |call_id: &str| {
        vec![
            ChatDelta::ToolInputStarted {
                call_id: call_id.into(),
                name: "write".into(),
                ordinal: 0,
            },
            ChatDelta::ToolInputEnded {
                call_id: call_id.into(),
                arguments_json: "[1,2,3]".into(),
                provider_metadata_json: None,
            },
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::ToolCalls,
            },
        ]
    };
    let script = Script::new(
        vec![step("c1"), step("c2"), step("c3")],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: TOOL_ARGUMENTS_INVALID_CODE.into()
        }
    );
    assert!(executed.lock().expect("lock").is_empty(), "绝不进入执行器");
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c1".into()),
            HostTrace::Finish("c1".into(), false),
            HostTrace::Begin("c2".into()),
            HostTrace::Finish("c2".into(), false),
            HostTrace::Begin("c3".into()),
            HostTrace::Finish("c3".into(), false),
        ],
        "每步均须完整走完 Begin/Finish，不留悬空调用"
    );
    assert!(
        host.begun_calls
            .lock()
            .expect("lock")
            .iter()
            .all(|call| call.arguments_json == "{}"),
        "畸形参数在入库与历史中一律归一化为 {{}}"
    );
}

/// 工具输入未闭合：整轮失败，不猜执行。
#[tokio::test]
async fn unclosed_tool_input_fails_without_execution() {
    let fixture = Fixture::new("unclosed");
    let deltas = vec![
        ChatDelta::ToolInputStarted {
            call_id: "c1".into(),
            name: "read".into(),
            ordinal: 0,
        },
        ChatDelta::ToolInputDelta {
            call_id: "c1".into(),
            chunk: "{\"path\":".into(),
        },
        ChatDelta::ResponseFinished {
            stop: ModelStepStop::ToolCalls,
        },
        ChatDelta::Finished {
            reason: StopReason::Complete,
        },
    ];
    let script = Script::new(vec![deltas], StopReason::Complete);
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: TOOL_INPUT_TRUNCATED_CODE.into()
        }
    );
    assert!(host.trace().is_empty());
}

/// 子 agent 上下文里伪造控制工具：必须按工具级失败回给模型，且不触发 host。
#[tokio::test]
async fn control_tool_is_rejected_inside_a_subagent_turn() {
    use crate::chat::agent::{AgentRole, UNAVAILABLE_CODE};
    use crate::chat::events::RequestPurpose;

    let script = Script::new(
        vec![
            tool_calls(
                &[(
                    "call-control",
                    "spawn_agent",
                    r#"{"role":"explorer","task":"x"}"#,
                    0,
                )],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let (_cancel_sender, cancel) = watch::channel(false);
    let mut request = ChatRequest {
        turns: Vec::new(),
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(AgentRole::Explorer),
        system_prompt: None,
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    request
        .items
        .push(ModelItem::UserText("investigate".into()));
    let summary = run_agent_turn(
        ModelContext::new(request, std::env::temp_dir()),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        cancel,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    // 工具结果进入上下文：模型看到稳定错误码。
    let items = script.items_of(1);
    let text = format!("{items:?}");
    assert!(text.contains(UNAVAILABLE_CODE), "{text}");
    // 工具行仍然走完 begin/finish（失败结果要落库），但没有真正派发子 agent。
    let trace = host.trace();
    assert!(
        trace
            .iter()
            .any(|item| matches!(item, HostTrace::Begin(id) if id == "call-control")),
        "{trace:?}"
    );
    // 第二次采样仍是子 agent 工具面：用途随轮次冻结，不能回退成主工具面。
    assert_eq!(
        script.requests.lock().expect("lock")[1].purpose,
        RequestPurpose::Subagent(AgentRole::Explorer)
    );
}

/// explorer 幻觉出 write：执行层必须拒绝，不能因为 schema 没声明就默认安全。
#[tokio::test]
async fn tools_outside_the_role_surface_are_never_executed() {
    use crate::chat::agent::{AgentRole, UNAVAILABLE_CODE};
    use crate::chat::events::RequestPurpose;

    let script = Script::new(
        vec![
            tool_calls(
                &[(
                    "call-write",
                    "write",
                    r#"{"path":"should-not-exist.txt","content":"x"}"#,
                    0,
                )],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let (_cancel_sender, cancel) = watch::channel(false);
    let request = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("investigate".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(AgentRole::Explorer),
        system_prompt: None,
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    let summary = run_agent_turn(
        ModelContext::new(request, std::env::temp_dir()),
        host,
        executor,
        script.stream_one(),
        cancel,
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(executed.lock().expect("lock").is_empty(), "不得执行 write");
    let items = script.items_of(1);
    let text = format!("{items:?}");
    assert!(text.contains(UNAVAILABLE_CODE), "{text}");
}

/// MCP 取消结果：不走普通工具失败，而是按用户取消结算整轮。
struct CancellingMcpExecutor;

impl ToolExecutor for CancellingMcpExecutor {
    async fn execute(&self, _cwd: &Path, _call: &ReadyToolCall) -> ToolExecutionResult {
        panic!("mcp calls must use the cancellable entry");
    }

    async fn execute_mcp_cancellable(
        &self,
        _cwd: &Path,
        _call: &ReadyToolCall,
        _cancel: watch::Receiver<bool>,
    ) -> Option<ToolExecutionResult> {
        Some(ToolExecutionResult::Failed {
            code: crate::chat::tools::ToolErrorCode::Cancelled,
            message: "mcp call cancelled".into(),
            changes: Vec::new(),
        })
    }
}

#[tokio::test]
async fn mcp_cancelled_result_settles_as_cancelled_and_stops_the_turn() {
    let fixture = Fixture::new("mcp-cancel");
    let args = "{}".to_string();
    let script = Script::new(
        vec![tool_calls(
            &[("call_mcp", "mcp__x__tool", &args, 0)],
            Some((2, 1)),
        )],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let mut ctx = context(fixture.path());
    ctx.request.tools = std::sync::Arc::new(vec![crate::chat::tools::ToolDecl {
        name: "mcp__x__tool".into(),
        description: "mcp".into(),
        parameters: serde_json::json!({"type": "object", "properties": {}}),
    }]);
    let summary = run_agent_turn(
        ctx,
        host.clone(),
        CancellingMcpExecutor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    assert_eq!(script.request_count(), 1, "取消后不再采样");
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("call_mcp".into()),
            HostTrace::Finish("call_mcp".into(), true),
        ],
        "取消按 cancelled 结算，不写工具结果"
    );
}

/// 子 agent 上下文：指定角色与递归深度；工具快照留空，走按深度收紧的回退白名单。
fn subagent_context(
    cwd: &Path,
    role: crate::chat::agent::AgentRole,
    depth: usize,
    max_depth: usize,
) -> ModelContext {
    let mut context = context(cwd);
    context.request.purpose = crate::chat::events::RequestPurpose::Subagent(role);
    context
        .request
        .items
        .push(ModelItem::UserText("do work".into()));
    context.with_subagent_depth(depth, max_depth)
}

/// 剩余 25% / 10% 两档各注入一次 `<rollout_budget>`，且提醒进入下一轮采样。
#[tokio::test]
async fn token_budget_injects_reminders_at_25_and_10_percent_remaining() {
    let fixture = Fixture::new("budget-reminder");
    let read_args = r#"{"path":"."}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "read", &read_args, 0)], Some((800, 0))),
            tool_calls(&[("c2", "read", &read_args, 1)], Some((100, 0))),
            final_response("done", Some((0, 0))),
        ],
        StopReason::Complete,
    );
    let summary = run_agent_turn(
        context(fixture.path()).with_token_budget(Some(1000)),
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(!summary.budget_exceeded);
    let first = format!("{:?}", script.items_of(1));
    assert!(
        first.contains("You have 200 tokens left in your token budget"),
        "{first}"
    );
    let second = format!("{:?}", script.items_of(2));
    assert!(
        second.contains("You have 100 tokens left in your token budget"),
        "{second}"
    );
    assert_eq!(
        second.matches("<rollout_budget>").count(),
        2,
        "每个阈值只提醒一次"
    );
}

/// 预算耗尽：当前步工具完整结算后熔断，不再发起下一次采样。
#[tokio::test]
async fn token_budget_exhaustion_stops_the_turn_after_current_tool_step() {
    let fixture = Fixture::new("budget-exhausted");
    let read_args = r#"{"path":"."}"#.to_string();
    let script = Script::new(
        vec![tool_calls(
            &[("c1", "read", &read_args, 0)],
            Some((1000, 0)),
        )],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        context(fixture.path()).with_token_budget(Some(1000)),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    assert!(summary.budget_exceeded);
    assert_eq!(summary.usage.input, Some(1000));
    assert_eq!(summary.billing.input, Some(1000));
    assert_eq!(script.request_count(), 1, "预算耗尽后不再采样");
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c1".into()),
            HostTrace::Finish("c1".into(), false),
        ],
        "当前步工具仍完整结算"
    );
}

/// 未达深度上限的 executor 子 agent 可以派发孙 agent。
#[tokio::test]
async fn executor_subagent_below_depth_limit_can_spawn_children() {
    use crate::chat::agent::{AgentRole, SubagentOp, SubagentOutcome};

    let fixture = Fixture::new("depth-allowed");
    let args = r#"{"role":"explorer","title":"probe","task":"look"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("call_spawn", "spawn_agent", &args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::subagent_returning(SubagentOutcome::Spawned {
        agent_id: "child".into(),
        nickname: None,
        agent_path: Some("/root/turing/curie".into()),
        role: AgentRole::Explorer,
        title: "probe".into(),
        model: None,
        reasoning_effort: None,
        fork_context: false,
        fork_turns: None,
        max_tokens: None,
    });
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        subagent_context(fixture.path(), AgentRole::Executor, 1, 2),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        executed.lock().expect("lock").is_empty(),
        "控制工具不经文件执行器"
    );
    let ops = host.subagent_ops();
    assert_eq!(ops.len(), 1);
    assert!(matches!(
        &ops[0],
        SubagentOp::Spawn {
            role: AgentRole::Explorer,
            ..
        }
    ));
    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains("/root/turing/curie"), "{items}");
}

/// 到达深度上限的 executor 子 agent 派发时得到稳定深度错误，且不下发事件层。
#[tokio::test]
async fn executor_subagent_at_depth_limit_gets_stable_depth_error() {
    use crate::chat::agent::{AgentRole, DEPTH_LIMIT_REACHED_CODE};

    let fixture = Fixture::new("depth-blocked");
    let args = r#"{"role":"explorer","title":"probe","task":"look"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("call_spawn", "spawn_agent", &args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        subagent_context(fixture.path(), AgentRole::Executor, 2, 2),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains(DEPTH_LIMIT_REACHED_CODE), "{items}");
    assert!(host.subagent_ops().is_empty(), "不得下发派发操作");
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("call_spawn".into()),
            HostTrace::Finish("call_spawn".into(), false),
        ],
        "失败结果仍走 begin/finish 落库"
    );
}

/// 整轮吞吐：多步先求和再相除；失败/隐藏未流式推理不污染或回退请求窗口。
#[test]
fn throughput_accumulates_steps_and_falls_back_for_hidden_reasoning() {
    use crate::chat::events::StreamStepMetrics;
    use crate::db::chat::Usage;

    let mut throughput = super::TurnThroughput::default();
    super::accumulate_step_throughput(
        &mut throughput,
        Usage {
            output: Some(30),
            reasoning: Some(10),
            ..Usage::default()
        },
        StreamStepMetrics {
            request_ms: 1_000,
            decode_ms: 400,
            has_first_token: true,
            streamed_reasoning: true,
        },
    );
    super::accumulate_step_throughput(
        &mut throughput,
        Usage {
            output: Some(70),
            ..Usage::default()
        },
        StreamStepMetrics {
            request_ms: 900,
            decode_ms: 600,
            has_first_token: true,
            streamed_reasoning: false,
        },
    );
    assert_eq!(throughput.output_tokens, 100);
    assert_eq!(throughput.decode_ms, 1_000);

    // 隐藏未流式思考：虽然流里没收到 thinking，usage 报了 reasoning，回退请求窗口。
    super::accumulate_step_throughput(
        &mut throughput,
        Usage {
            output: Some(5),
            reasoning: Some(20),
            ..Usage::default()
        },
        StreamStepMetrics {
            request_ms: 2_000,
            decode_ms: 100,
            has_first_token: true,
            streamed_reasoning: false,
        },
    );
    assert_eq!(throughput.decode_ms, 3_000);

    // 无输出时零贡献；零耗时窗口仍计入 output_tokens，避免脚本化测试或极快响应丢计数。
    super::accumulate_step_throughput(
        &mut throughput,
        Usage {
            output: Some(0),
            ..Usage::default()
        },
        StreamStepMetrics {
            request_ms: 500,
            decode_ms: 500,
            has_first_token: true,
            streamed_reasoning: false,
        },
    );
    assert_eq!(throughput.output_tokens, 105);

    super::accumulate_step_throughput(
        &mut throughput,
        Usage {
            output: Some(15),
            ..Usage::default()
        },
        StreamStepMetrics {
            request_ms: 400,
            decode_ms: 0,
            has_first_token: true,
            streamed_reasoning: false,
        },
    );
    assert_eq!(throughput.output_tokens, 120);
    assert_eq!(throughput.decode_ms, 3_400);
}

/// 端到端 `run_agent_turn`：隐藏未流式推理（usage 报 reasoning > 0 且流中未发思考）
/// 必须保留 `usage.reasoning` 并把吞吐分母回退到 `request_ms`。
#[tokio::test]
async fn run_agent_turn_hidden_unstreamed_reasoning_falls_back_to_request_ms() {
    use crate::chat::events::StreamStepMetrics;

    let fixture = Fixture::new("hidden-reasoning-tps");
    let host = RecordingHost::new();
    let stream_one = |_request: ChatRequest, _cancel: watch::Receiver<bool>| {
        let deltas = vec![
            ChatDelta::Part(PartDelta {
                kind: PartKind::Text,
                text: "42".into(),
                metadata: None,
            }),
            ChatDelta::Usage(Usage {
                input: Some(100),
                output: Some(30),
                cache_read: None,
                cache_write: None,
                reasoning: Some(25),
                reported_cost_nano_usd: None,
            }),
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::Final,
            },
            ChatDelta::Finished {
                reason: StopReason::Complete,
            },
        ];
        std::future::ready(StreamOutcome {
            deltas,
            stop: StopReason::Complete,
            metrics: StreamStepMetrics {
                request_ms: 2_500,
                decode_ms: 100,
                has_first_token: true,
                streamed_reasoning: false,
            },
        })
    };
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        RecordingExecutor::new(),
        stream_one,
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(summary.usage.reasoning, Some(25));
    assert_eq!(summary.billing.reasoning, Some(25));
    assert_eq!(summary.throughput.output_tokens, 30);
    assert_eq!(summary.throughput.decode_ms, 2_500);
}

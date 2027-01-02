//! Agent loop：多步模型采样与工具调度的纯编排层（只读调用并行，其余串行）。
//!
//! 边界（对应 design §4 / §7 / §15.3）：
//!
//! - 本模块不依赖 `AppState` / `ui` / `db` 连接 / TUI；只依赖 [`crate::chat`] 的纯数据
//!   事件（[`ChatDelta`]、[`ChatRequest`]）与 `db::chat` 的**记录类型**（ticket / usage）。
//! - 持久化与可见状态由事件层负责：loop 通过 [`AgentHost`] 发请求并等待 ack，
//!   ack 只在“DB pending 已提交 + 状态已转 pending + 该帧已绘制”之后才返回 ticket。
//! - 文件 IO 一律经 [`ToolExecutor`]（生产实现用 `spawn_blocking`），绝不在事件循环执行。
//! - 取消在“网络 → ack → 文件任务”之间都可发生：未开始执行的调用不执行；已开始的调用
//!   必须等其返回后记录**真实结果**，不得谎报取消；随后停止后续调用与采样。
//!
//! 一轮的时序：
//!
//! ```text
//! 采样(step) -> ResponseFinished{ToolCalls} -> 校验调用均闭合
//!   -> 相邻只读调用（最多 4 个）：逐个 begin_tool -> 并发 execute -> 按 ordinal 逐个 finish_tool
//!   -> 其余调用按 ordinal 逐个：begin_tool -> execute -> finish_tool
//!   -> 结果按 ordinal 加入本轮上下文 -> 下一次采样
//! 无工具的 Final -> Complete；其他 -> Failed。步数/调用数不设上限（对齐 codex）；
//! 子 agent 在上下文达到阈值时自动压缩，避免无限执行把上下文撑爆。
//! ```

use std::{future::Future, path::PathBuf};

use tokio::sync::{oneshot, watch};

use crate::chat::client::StreamOutcome;
use crate::chat::compact::AutoCompactNotice;
use crate::chat::events::{
    ChatDelta, ChatRequest, ModelItem, ModelStepStop, PartKind, StopReason,
    TOOL_ARGUMENTS_INVALID_CODE,
};
use crate::chat::tools::ask::{AskQuestion, AskSubmission};
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};
#[cfg(test)]
use crate::chat::transport::tools::TOOL_INPUT_TRUNCATED_CODE;
use crate::db::chat::{ToolCallTicket, Usage};

mod admission;
mod auto_compact;
mod context;
mod cwd_switch;
mod doom_loop;
pub use cwd_switch::{ChangeDirectoryHostOutcome, ChangeDirectoryTrigger};
mod hooks;
pub(crate) mod micro_compact;
mod summary;
pub use summary::{TurnSummary, TurnThroughput};
use summary::{
    accumulate_step_throughput, add_usage, assistant_text, complete_turn, failed_turn,
    interrupted_turn, interrupted_turn_with_reason, model_stop, step_usage,
};
mod executor;
mod ready_calls;
mod sandbox_decision;
mod streaming_step;
mod tool_executor;
pub use tool_executor::{FileTools, ToolExecutor};
mod tool_batch;
use tool_batch::{call_allowed, cancel_unstarted};

#[cfg(test)]
use auto_compact::maybe_auto_compact;
use context::compact_summary_prompt;

#[cfg(test)]
mod tests;

pub use context::ModelContext;
pub use executor::{AgentTools, TurnExecution, plan_snapshot_of};

/// 自动压缩触发线：上下文达到上限的 90% 时压缩。
pub const AUTO_COMPACT_PERCENT: u64 = 90;

/// 模型未配置 `limit.context` 时的保守回退上限（token）。
pub const FALLBACK_CONTEXT_LIMIT_TOKENS: u64 = 200_000;

/// 响应要求工具、但结束原因或内容不自洽（协议层问题）。
pub const UNEXPECTED_STOP_CODE: &str = "unexpected model stop";

/// 工具执行任务异常终止（`spawn_blocking` 失败）时的稳定错误码。
pub const TOOL_EXECUTION_ABORTED_CODE: &str = "tool execution aborted";

/// 连续畸形工具参数步数熔断阈值：防止模型连续只产畸形 JSON 造成死循环。
const MAX_CONSECUTIVE_MALFORMED_TOOL_STEPS: usize = 3;

/// 参数完整、JSON 合法（且为对象）的待执行调用。
///
/// 只有收到 `ToolInputEnded` 且参数可解析的调用才会构造本类型：正在接收参数
/// 或参数非法的调用永远不会进入 [`AgentHost::begin_tool`]，因此不会产生文件副作用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyToolCall {
    /// 供应商 call ID（无原生 ID 时由传输层合成的稳定内部 ID）。
    pub call_id: String,
    /// 稳定工具名（`read` / `search` / `edit` / `write`）。
    pub name: String,
    /// 完整参数 JSON 字符串（已校验为 JSON 对象）。
    pub arguments_json: String,
    /// 供应商响应内顺序（同一响应内的结算顺序即此顺序；执行可乱序完成）。
    pub ordinal: usize,
    /// 供应商专属工具调用元数据（如 Gemini `{"google":{"thoughtSignature":"..."}}`）。
    pub provider_metadata_json: Option<String>,
}

/// 事件层 ack 失败的两类原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// 请求已不再属于在途轮次（窗格关闭、会话切换、Esc 取消、旧 generation）：
    /// **不得**执行文件 IO，本轮按中断收尾。
    Cancelled,
    /// 持久化失败或状态机拒绝：本轮按失败收尾（错误码为稳定值）。
    Failed { code: String },
}

/// 一次注入当前轮的 steer 内容（已由事件层合并）。
#[derive(Debug, Clone)]
pub struct SteerInput {
    /// 原始用户输入（保留 `@` 引用、skill 标记与图片占位符）。
    pub text: String,
    /// 当前模型可用的图片字节；无图时为空。
    pub images: Vec<crate::chat::events::ModelImage>,
    /// skill 正文块；与 turn 起点 assembly 的注入位置一致。
    pub skill_blocks: Vec<String>,
}

/// 一次工具调用的结算输入。
///
/// `Executed` 携带真实执行结果（成功或工具级失败）；`Cancelled` 表示调用已入库
/// pending 但**尚未执行**就被取消，绝不能写成成功结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOutcome {
    Executed(ToolExecutionResult),
    Cancelled,
}

/// `enter_plan` 宿主裁决结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnterPlanOutcome {
    Entered {
        snapshot: crate::chat::work_mode::ModeSnapshot,
        bound_docs: Vec<String>,
    },
    Blocked {
        reason: String,
    },
}

/// `request_build` 宿主裁决结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestBuildOutcome {
    Submitted {
        request_id: String,
        content_version: String,
        summary: String,
        /// 实际落库/复用的审批标题。
        title: String,
        /// 实际经主机核验的文档路径列表（纯文本提案为空）。
        files: Vec<String>,
        /// 实际提交的纯文本提案正文（文档型审批为 `None`，避免工具卡显示被忽略的提案）。
        proposal: Option<String>,
    },
    Rejected {
        reason: String,
    },
}

/// 写前自动切目录确认随父工具模型反馈送达后的结构化展示关联（持久化到父工具 `result_json`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoCwdUpdate {
    /// 对应合成 `auto-cd:<parent_call_id>` 工具调用 ID。
    pub synthetic_call_id: String,
    /// 确认保留在父工具最终 `model_output` 中的目录变更说明片段。
    pub text: String,
}

/// loop 发往事件层的持久化请求；每个请求都带一个 ack 通道。
///
/// 事件层实现 [`AgentHost::send`] 只需把请求转投唯一事件循环；[`AgentHost`] 的
/// `begin_tool` / `finish_tool` 默认方法负责建通道与等待回执，因此 loop 侧看不到
/// channel 细节，也永远不会直接触碰 DB 或 `AppState`。
#[derive(Debug)]
pub enum AgentHostRequest {
    /// pending 落库 + 可见 loading 门槛；ack 携带已提交的 ticket。
    BeginTool {
        call: ReadyToolCall,
        reply: oneshot::Sender<Result<ToolCallTicket, HostError>>,
    },
    /// 结果落库 + 状态终态；ack 表示真实结果已持久化。
    ///
    /// 携带 begin 阶段发放的 ticket：事件层据此校验 session/message/call 归属，
    /// 不接受 loop 侧自造的标识。
    FinishTool {
        ticket: ToolCallTicket,
        outcome: ToolOutcome,
        /// 同轮模型可见文本（已截断）；与历史回放共用同一份字节。
        model_output: Option<String>,
        /// 父写工具最终 `model_output` 实际保留的自动切目录说明（供 `auto-cd:` 卡片二阶段补齐 Prompt）。
        auto_cwd_update: Option<AutoCwdUpdate>,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    /// 把沙箱提权申请交给 UI；回执丢失（窗格关闭）等价于取消。
    ApproveSandbox {
        call_id: String,
        request: crate::chat::sandbox::SandboxApprovalRequest,
        reply: oneshot::Sender<Result<crate::chat::sandbox::SandboxApprovalDecision, HostError>>,
    },
    /// 把提问交给 UI 并等待作答；回执携带用户答案（`id -> 答案数组`）。
    ///
    /// 与 `BeginTool` 不同，这里没有 DB 写入：ask 的 pending/running 行已由
    /// `BeginTool` 提交，本请求只负责阻塞等待 UI 的答案或取消。
    AskUser {
        call_id: String,
        questions: Vec<AskQuestion>,
        reply: oneshot::Sender<Result<AskSubmission, HostError>>,
    },
    /// 异步提问登记：把题目挂入窗格 pending 队列后立即回执；不等待用户作答。
    AskUserAsync {
        call_id: String,
        questions: Vec<AskQuestion>,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    /// 模型在安全边界申请进入 Plan 模式。
    EnterPlan {
        call_id: String,
        args: crate::chat::work_mode::EnterPlanArgs,
        reply: oneshot::Sender<Result<EnterPlanOutcome, HostError>>,
    },
    /// 模型在 Plan 模式下提交待审提案/绑定文档以申请用户批准切入 Build。
    RequestBuild {
        call_id: String,
        args: crate::chat::work_mode::RequestBuildArgs,
        reply: oneshot::Sender<Result<RequestBuildOutcome, HostError>>,
    },
    /// 下一次采样前取已落库的本地命令结果（按提交序的连续终态前缀）。
    UserShellUpdates { reply: oneshot::Sender<Vec<String>> },
    /// 下一次采样前取本轮内用户手动停止 Subagent/External 的状态更新（仅在有工具边界后顺带注入，不额外触发采样）。
    RuntimeStateUpdates { reply: oneshot::Sender<Vec<String>> },
    /// 下一次采样前取当前轮的 steer 批次（事件层负责落库与 UI 推进）。
    SteerInputs {
        /// 切段前已采集的最后一步 usage，随封口写回旧 assistant 消息。
        usage: Usage,
        /// 切段前累计的输出吞吐，随封口写回旧 assistant 消息。
        throughput: TurnThroughput,
        reply: oneshot::Sender<Result<Vec<SteerInput>, HostError>>,
    },
    /// 只读探测当前轮是否还有未注入的 steer（不消费、不写库）。
    HasPendingSteers { reply: oneshot::Sender<bool> },
    /// 子 agent 控制工具（spawn / send_input / resume / wait / close / list / cancel_input）。
    Subagent {
        call_id: Option<String>,
        op: crate::chat::agent::SubagentOp,
        reply: oneshot::Sender<Result<crate::chat::agent::SubagentOutcome, HostError>>,
    },
    /// Hybrid 外部 agent 编排工具（spawn / send / wait / interrupt / resume / close / list）。
    HybridAgent {
        call_id: String,
        op: crate::chat::hybrid::HybridOp,
        reply: oneshot::Sender<Result<crate::chat::hybrid::HybridOutcome, HostError>>,
    },
    /// 会话工作目录切换（显式 `change_directory` 工具或写前自动衔接）：校验、必要时审批、落库并返回新 `SandboxPlan`。
    ChangeDirectory {
        call_id: String,
        current_cwd: PathBuf,
        directory: String,
        reason: Option<String>,
        trigger: ChangeDirectoryTrigger,
        reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
    },
    /// 触发一次运行时 Hook 事件并等待控制决策（无 Hook 宿主默认回传空响应）。
    RunHook {
        request: crate::chat::hooks::HookDispatchRequest,
        reply: oneshot::Sender<crate::chat::hooks::HookDispatchResponse>,
    },
    /// 在采样/步边界拉取已完成的异步 Hook 上下文（非阻塞）。
    DrainAsyncHooks {
        reply: oneshot::Sender<Vec<crate::chat::hooks::HookContextPayload>>,
    },
}

async fn recv_or_cancel<T>(
    receiver: oneshot::Receiver<Result<T, HostError>>,
) -> Result<T, HostError> {
    receiver.await.unwrap_or(Err(HostError::Cancelled))
}

/// loop 对事件层的依赖（持久化门槛 + 可见状态门槛）。
///
/// 实现只能把请求转投唯一事件循环并等待 ack；loop 自身从不触碰 DB 或 `AppState`。
/// 默认方法把通道细节收敛在一处，并统一处理“回执丢失 = 取消”。
pub trait AgentHost: Send {
    /// 把一次请求交给事件层（实现方不得在本地执行任何 IO）。
    fn send(&mut self, request: AgentHostRequest);

    /// pending 落库并让 UI 先看到 loading；返回 ticket 才允许执行文件 IO。
    fn begin_tool(
        &mut self,
        call: ReadyToolCall,
    ) -> impl Future<Output = Result<ToolCallTicket, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::BeginTool { call, reply });
            recv_or_cancel(receiver).await
        }
    }

    /// 结果落库并把状态推进到终态；失败时调用方必须**停止本轮且不重试**。
    fn finish_tool(
        &mut self,
        ticket: ToolCallTicket,
        outcome: ToolOutcome,
        model_output: Option<String>,
    ) -> impl Future<Output = Result<(), HostError>> + Send
    where
        Self: Sized,
    {
        self.finish_tool_with_auto_cwd(ticket, outcome, model_output, None)
    }

    /// 结果落库并可选附带父写工具确认保留的自动切目录反馈片段（design §4.3）。
    fn finish_tool_with_auto_cwd(
        &mut self,
        ticket: ToolCallTicket,
        outcome: ToolOutcome,
        model_output: Option<String>,
        auto_cwd_update: Option<AutoCwdUpdate>,
    ) -> impl Future<Output = Result<(), HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::FinishTool {
                ticket,
                outcome,
                model_output,
                auto_cwd_update,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 把提问交给 UI 并阻塞等待作答；回执丢失（窗格关闭、会话切换）等价于取消。
    ///
    /// 与 `begin_tool` 一样，通道细节收敛在这里：loop 侧看不到 oneshot。
    fn ask_user(
        &mut self,
        call_id: String,
        questions: Vec<AskQuestion>,
    ) -> impl Future<Output = Result<AskSubmission, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::AskUser {
                call_id,
                questions,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 把异步提问登记给 UI；只等待登记结果，不等待用户作答。
    fn ask_user_async(
        &mut self,
        call_id: String,
        questions: Vec<AskQuestion>,
    ) -> impl Future<Output = Result<(), HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::AskUserAsync {
                call_id,
                questions,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 主对话/Hybrid 单步模型请求发包前通知宿主本步的结构化输入估算（默认空操作，不阻塞）。
    fn notify_model_step_started(
        &mut self,
        _step: u64,
        _estimate: crate::db::chat::ContextInputEstimate,
    ) {
    }

    /// 申请进入 Plan 模式；回执丢失等价于取消。
    fn enter_plan(
        &mut self,
        call_id: String,
        args: crate::chat::work_mode::EnterPlanArgs,
    ) -> impl Future<Output = Result<EnterPlanOutcome, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::EnterPlan {
                call_id,
                args,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 提交待审提案以申请用户批准切入 Build；回执丢失等价于取消。
    fn request_build(
        &mut self,
        call_id: String,
        args: crate::chat::work_mode::RequestBuildArgs,
    ) -> impl Future<Output = Result<RequestBuildOutcome, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::RequestBuild {
                call_id,
                args,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 执行一次子 agent 控制操作；回执丢失（事件循环退出）等价于取消。
    fn subagent(
        &mut self,
        op: crate::chat::agent::SubagentOp,
    ) -> impl Future<Output = Result<crate::chat::agent::SubagentOutcome, HostError>> + Send
    where
        Self: Sized,
    {
        self.subagent_with_call(None, op)
    }

    /// 携带外层工具 `call_id` 执行子 agent 控制操作（用于入队幂等去重键）。
    fn subagent_with_call(
        &mut self,
        call_id: Option<String>,
        op: crate::chat::agent::SubagentOp,
    ) -> impl Future<Output = Result<crate::chat::agent::SubagentOutcome, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::Subagent { call_id, op, reply });
            recv_or_cancel(receiver).await
        }
    }

    /// 执行一次 Hybrid 外部 agent 编排操作；回执丢失（事件循环退出）等价于取消。
    fn hybrid_agent(
        &mut self,
        call_id: String,
        op: crate::chat::hybrid::HybridOp,
    ) -> impl Future<Output = Result<crate::chat::hybrid::HybridOutcome, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::HybridAgent { call_id, op, reply });
            recv_or_cancel(receiver).await
        }
    }

    /// 请求宿主校验、必要时审批并持久化工作目录切换；回执丢失等价于取消。
    fn change_directory(
        &mut self,
        call_id: String,
        current_cwd: PathBuf,
        directory: String,
        reason: Option<String>,
        trigger: ChangeDirectoryTrigger,
    ) -> impl Future<Output = Result<ChangeDirectoryHostOutcome, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::ChangeDirectory {
                call_id,
                current_cwd,
                directory,
                reason,
                trigger,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 下一次采样前读取本次请求尚未吸收的本地命令结果。
    ///
    /// 回执丢失（事件循环退出）按空集处理：命令结果仍在库里，下一轮聊天会回放。
    fn user_shell_updates(&mut self) -> impl Future<Output = Vec<String>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::UserShellUpdates { reply });
            receiver.await.unwrap_or_default()
        }
    }

    /// 下一次采样前取当前轮的 steer 批次。
    ///
    /// 回执丢失（事件循环退出、窗格关闭）等价于取消：pending 仍留在 state，
    /// 由终态 handler 决定提升或退回输入框。
    fn take_steer_inputs(
        &mut self,
        usage: Usage,
        throughput: TurnThroughput,
    ) -> impl Future<Output = Result<Vec<SteerInput>, HostError>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::SteerInputs {
                usage,
                throughput,
                reply,
            });
            recv_or_cancel(receiver).await
        }
    }

    /// 只读探测是否还有 pending steer；回执丢失（事件循环退出）按无 steer 处理。
    fn has_pending_steers(&mut self) -> impl Future<Output = bool> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::HasPendingSteers { reply });
            receiver.await.unwrap_or(false)
        }
    }

    /// 子 agent 完成一次运行时自动压缩：事件层持久化检查点并更新面板里的 compact 条目。
    ///
    /// 默认空实现直接返回 `Ok(())`（无 DB 的单元测试 host 不需要持久化）；
    /// 生产 host 等待事件层完成 DB 检查点写入后才允许丢弃旧 items。
    fn notify_auto_compact(
        &mut self,
        _notice: &AutoCompactNotice,
    ) -> impl Future<Output = Result<(), HostError>> + Send
    where
        Self: Sized,
    {
        async { Ok(()) }
    }

    /// Micro-Compact 非破坏性落库：先持久化清理标记再允许原地替换内存 `ToolResult`。
    fn mark_tools_context_cleared(
        &mut self,
        _call_ids: &[String],
        _cleared_at_ms: i64,
    ) -> impl Future<Output = Result<(), HostError>> + Send
    where
        Self: Sized,
    {
        async { Ok(()) }
    }

    /// 触发运行时 Hook 事件；回执丢失按无动作/放行处理。
    fn run_hook(
        &mut self,
        request: crate::chat::hooks::HookDispatchRequest,
    ) -> impl Future<Output = crate::chat::hooks::HookDispatchResponse> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::RunHook { request, reply });
            receiver.await.unwrap_or_default()
        }
    }

    /// 拉取本轮工具边界内用户侧状态变更（如 Subagent/External 手动停止）；回执丢失返回空。
    fn runtime_state_updates(&mut self) -> impl Future<Output = Vec<String>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::RuntimeStateUpdates { reply });
            receiver.await.unwrap_or_default()
        }
    }

    /// 拉取已完成的异步 Hook 上下文。
    fn drain_async_hooks(
        &mut self,
    ) -> impl Future<Output = Vec<crate::chat::hooks::HookContextPayload>> + Send
    where
        Self: Sized,
    {
        async move {
            let (reply, receiver) = oneshot::channel();
            self.send(AgentHostRequest::DrainAsyncHooks { reply });
            receiver.await.unwrap_or_default()
        }
    }
}

/// 工具执行入口：生产实现走 `spawn_blocking`；测试可注入可控执行器。
/// 判定某次工具调用是否允许进入只读并行批处理：
/// 覆盖内置只读工具、`mcp_search`、以及具备 `read_only_hint == true` 的直出 MCP 或 `mcp_call` 目标工具。
fn can_parallel_call(
    step_call: &ready_calls::StepCall,
    mcp: Option<&crate::mcp::McpToolSnapshot>,
) -> bool {
    if step_call.malformed_error.is_some() {
        return false;
    }
    if step_call.can_parallel() || step_call.call.name == crate::chat::tools::MCP_SEARCH_TOOL {
        return true;
    }
    let Some(snap) = mcp else {
        return false;
    };
    if crate::mcp::is_mcp_tool(&step_call.call.name) {
        return snap.tool(&step_call.call.name).is_some_and(|entry| {
            crate::chat::tools::is_mcp_tool_read_only(entry)
                && crate::chat::tools::is_read_only_mcp_arguments(
                    &entry.server,
                    &entry.raw_name,
                    &step_call.call.arguments_json,
                )
                .is_ok()
        });
    }
    if step_call.call.name == crate::chat::tools::MCP_CALL_TOOL {
        let parsed = serde_json::from_str::<serde_json::Value>(&step_call.call.arguments_json).ok();
        let target = parsed
            .as_ref()
            .and_then(|v| v.get("tool"))
            .and_then(serde_json::Value::as_str);
        if let Some(raw_target) = target {
            let target_args = parsed
                .as_ref()
                .and_then(|v| v.get("arguments"))
                .and_then(|v| serde_json::to_string(v).ok())
                .unwrap_or_else(|| "{}".to_string());
            return crate::mcp::search::resolve_mcp_call_target(snap, raw_target).is_some_and(
                |entry| {
                    crate::chat::tools::is_mcp_tool_read_only(entry)
                        && crate::chat::tools::is_read_only_mcp_arguments(
                            &entry.server,
                            &entry.raw_name,
                            &target_args,
                        )
                        .is_ok()
                },
            );
        }
    }
    false
}

/// 一轮的最终结局（映射到 `StopReason`：Complete / Cancelled / Failed）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    /// 收到无工具的正常终态响应。
    Complete,
    /// 用户取消（含等待 ack 期间窗格关闭）。
    Interrupted,
    /// 失败；`code` 为稳定错误码。
    Failed { code: String },
}

/// 执行一轮 agent 任务：多步采样 + 工具调度（相邻只读调用并行，其余串行）。
///
/// `stream_one` 只执行**一次**模型流并返回其全部增量与结束原因（测试或旧式整步适配器入口；
/// 生产流式入口请使用 [`run_agent_turn_streaming`]）。
/// 返回 [`TurnSummary`]：调用方据此提交整轮终态与最后一次响应的 usage。
pub async fn run_agent_turn<H, E, S, F>(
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
    F: Future<Output = StreamOutcome>,
{
    run_agent_turn_streaming(
        context,
        host,
        executor,
        move |request, cancel, _confirm_tx| stream_one(request, cancel),
        cancel,
    )
    .await
}

/// 流式执行一轮 agent 任务：协议确认工具调用后即可在模型流未 EOF 时启动（含读写与 Shell），
/// 保留权限、审批、Hook、只读并发上限（4）与写入串行屏障，且严格保证单次执行与顺序回放。
pub async fn run_agent_turn_streaming<H, E, S, F>(
    context: ModelContext,
    host: H,
    executor: E,
    stream_one: S,
    cancel: watch::Receiver<bool>,
) -> TurnSummary
where
    H: AgentHost,
    E: ToolExecutor,
    S: Fn(
        ChatRequest,
        watch::Receiver<bool>,
        Option<crate::chat::client::ConfirmedToolSender>,
    ) -> F,
    F: Future<Output = StreamOutcome>,
{
    run_agent_turn_streaming_with_cap(
        context,
        host,
        executor,
        stream_one,
        cancel,
        streaming_step::STREAM_CONFIRM_CHANNEL_CAP,
    )
    .await
}

/// 可指定有界确认通道容量的流式入口（生产固定 [`streaming_step::STREAM_CONFIRM_CHANNEL_CAP`]，
/// 测试可用 `cap = 1` 验证背压与取消安全性）。
pub(crate) async fn run_agent_turn_streaming_with_cap<H, E, S, F>(
    context: ModelContext,
    mut host: H,
    executor: E,
    stream_one: S,
    cancel: watch::Receiver<bool>,
    confirm_channel_cap: usize,
) -> TurnSummary
where
    H: AgentHost,
    E: ToolExecutor,
    S: Fn(
        ChatRequest,
        watch::Receiver<bool>,
        Option<crate::chat::client::ConfirmedToolSender>,
    ) -> F,
    F: Future<Output = StreamOutcome>,
{
    let compact_stream = |request: ChatRequest, cancel: watch::Receiver<bool>| {
        // 摘要/压缩等无工具请求绝不接收 `confirm_tx`。
        stream_one(request, cancel, None)
    };
    let mut context = context;
    let mut usage = Usage::default();
    let mut billing = Usage::default();
    let mut throughput = TurnThroughput::default();
    // 首次采样前不注入 steer：避免抢在起始 prompt 前面；第一次流返回后才允许。
    let mut can_drain_steer = false;
    // 最终响应后因 pending steer 而继续；下一次 take 为空说明用户已撤回，直接收轮。
    let mut awaited_steer = false;
    // 连续“全部调用均为畸形参数”的模型步数（防止死循环）。
    let mut consecutive_malformed_steps: usize = 0;
    // Stop / SubagentStop Hook 状态：记录是否处于续写中及连续拦截次数（硬上限 5）。
    let mut stop_hook_active = false;
    let mut consecutive_stop_blocks: u8 = 0;
    let mut consecutive_partial_retries: u32 = 0;
    let mut model_attempt_number: u32 = 0;
    let mut doom_loop = doom_loop::DoomLoopDetector::new();
    // 同父轮内 `list_agents` 相同快照去重记忆（按查询参数与可见状态摘要隔离，不返回过期状态）。
    let mut last_list_agents: Option<(String, String)> = None;
    // 上一次成功模型响应的时刻（用于缓存感知空闲 Micro-Compact TTL 判断）。
    let mut last_response_at: Option<std::time::Instant> = None;
    // 不设步数/调用数上限：子 agent 靠自动压缩控制上下文，主会话靠用户停止与
    // `/compact`。这里只保留取消、协议错误与连续畸形参数熔断三类终止条件。
    loop {
        if *cancel.borrow() {
            hooks::fire_interrupt_if_main(&mut host, &context).await;
            return interrupted_turn(usage, billing, throughput);
        }
        // 在步边界注入已完成的异步 Hook 上下文。
        hooks::drain_async_hooks(&mut host, &mut context).await;
        // 每次采样前吸收已落库的本地命令结果；不额外触发模型请求。
        for text in host.user_shell_updates().await {
            context.push_user_context(text);
        }
        // 工具边界后顺带注入本轮内用户手动停止 Subagent/External 的状态更新。
        for text in host.runtime_state_updates().await {
            context.push_user_context(text);
        }
        // 第 2/3 层统一治理（设计 C §7.4）：先判高缓存保护与强制条件，每次检查只选一种清理模式。
        let idle_elapsed_ms = match last_response_at {
            Some(ts) => Some(u64::try_from(ts.elapsed().as_millis()).unwrap_or(u64::MAX)),
            None => context
                .previous_turn_finished_at_ms
                .and_then(|prev| u64::try_from(crate::db::now_ms().saturating_sub(prev)).ok()),
        };
        if let Err(error) = auto_compact::govern_context_before_step(
            &mut context,
            &mut host,
            &compact_stream,
            &cancel,
            idle_elapsed_ms,
        )
        .await
        {
            return match error {
                HostError::Cancelled => interrupted_turn(usage, billing, throughput),
                HostError::Failed { code } => failed_turn(code, usage, billing, throughput),
            };
        }
        // 安全边界注入：只在 loop 顶部（工具批处理全部结算、压缩完成之后）。
        if can_drain_steer {
            match host.take_steer_inputs(usage, throughput).await {
                Ok(inputs) => {
                    if inputs.is_empty() && awaited_steer {
                        // 等待期间用户撤回了 pending：不要空跑一次模型。
                        return complete_turn(usage, billing, throughput);
                    }
                    if !inputs.is_empty() {
                        // 已切换到新的 assistant 消息：重置单段上下文用量、吞吐与连续异常计数，保留跨段 billing。
                        usage = Usage::default();
                        throughput = TurnThroughput::default();
                        consecutive_malformed_steps = 0;
                        consecutive_partial_retries = 0;
                        doom_loop.reset();
                    }
                    let had_steers = !inputs.is_empty();
                    for input in inputs {
                        context.push_steer_input(input);
                    }
                    awaited_steer = false;
                    // 吸收新 steer 后作为新检查点重新评估上下文空间（steer 已清空缓存命中资格）。
                    if had_steers
                        && let Err(error) = auto_compact::govern_context_before_step(
                            &mut context,
                            &mut host,
                            &compact_stream,
                            &cancel,
                            Some(0),
                        )
                        .await
                    {
                        return match error {
                            HostError::Cancelled => interrupted_turn(usage, billing, throughput),
                            HostError::Failed { code } => {
                                failed_turn(code, usage, billing, throughput)
                            }
                        };
                    }
                }
                Err(HostError::Cancelled) => return interrupted_turn(usage, billing, throughput),
                Err(HostError::Failed { code }) => {
                    return failed_turn(code, usage, billing, throughput);
                }
            }
        }
        // 最后一道发送前空间保护：吸收 steer 与压缩后，若主会话仍无安全输出预留空间，
        // 绝不向供应商发出已知超限的普通请求，也不再原地循环重压。
        if !context.is_subagent() && context.has_no_room_for_next_request() {
            return failed_turn(
                "context_limit_exceeded".to_string(),
                usage,
                billing,
                throughput,
            );
        }
        model_attempt_number = model_attempt_number.saturating_add(1);
        let request_id = crate::logging::new_request_id();
        if hooks::pre_model_request(
            &mut host,
            context.request.purpose,
            context.work_mode,
            &request_id,
            model_attempt_number,
        )
        .await
        {
            return interrupted_turn_with_reason("hook_stopped", usage, billing, throughput);
        }
        let request = context.next_request();
        if matches!(
            request.purpose,
            crate::chat::events::RequestPurpose::Chat
                | crate::chat::events::RequestPurpose::HybridChat
        ) {
            let estimate = context.estimate_input_breakdown(&request);
            host.notify_model_step_started(model_attempt_number as u64, estimate);
        }
        let allow_stream_tools =
            request.purpose != crate::chat::events::RequestPurpose::CompactSummary;
        let (confirm_tx, confirm_rx) = tokio::sync::mpsc::channel(confirm_channel_cap.max(1));
        let stream_fut = stream_one(
            request,
            cancel.clone(),
            allow_stream_tools.then_some(confirm_tx),
        );
        let mut step_res = streaming_step::run_streaming_step(
            &mut host,
            &mut context,
            &executor,
            stream_fut,
            confirm_rx,
            &cancel,
            &mut last_list_agents,
        )
        .await;
        let outcome = step_res.outcome;
        let step_u = step_usage(&outcome.deltas);
        hooks::post_model_request(
            &mut host,
            context.request.purpose,
            context.work_mode,
            request_id,
            model_attempt_number,
            &outcome.stop,
            step_u,
        )
        .await;
        // 上下文占用只认最后一次模型响应的 usage；账单口径单独跨步累加。
        let mut budget_exhausted = false;
        let mut budget_reminder = None;
        if let Some(latest) = step_usage(&outcome.deltas) {
            add_usage(&mut billing, latest);
            usage = latest;
            budget_exhausted = context
                .token_budget
                .as_mut()
                .is_some_and(|budget| budget.record_step_usage(latest));
            if !budget_exhausted {
                budget_reminder = context
                    .token_budget
                    .as_mut()
                    .and_then(crate::chat::agent::SubagentTokenBudget::take_pending_reminder);
            }
        }
        // 失败步不进入吞吐累计；成功/中断步按纯生成窗口求和。
        if !matches!(outcome.stop, StopReason::Failed { .. })
            && let Some(latest) = step_usage(&outcome.deltas)
        {
            accumulate_step_throughput(&mut throughput, latest, outcome.metrics);
        }
        match &outcome.stop {
            StopReason::Cancelled => {
                hooks::fire_interrupt_if_main(&mut host, &context).await;
                let reason = if *cancel.borrow() {
                    "user_cancelled"
                } else {
                    "stream_interrupted"
                };
                return interrupted_turn_with_reason(reason, usage, billing, throughput);
            }
            StopReason::Failed { code } => {
                // 第二层重试锁：一旦本步已有工具通过协议确认（即使流尚未产生正文），严禁自动重放。
                if step_res.confirmed_any {
                    return failed_turn(code.clone(), usage, billing, throughput);
                }
                match summary::maybe_retry_partial_stream(
                    &outcome.deltas,
                    code,
                    budget_exhausted,
                    &mut consecutive_partial_retries,
                    cancel.clone(),
                )
                .await
                {
                    Some(true) => {
                        // 半截流重试绕过步末实测记录：显式清零旧高缓存命中证据，避免残留资格。
                        context.clear_cache_hit_evidence();
                        if let Some(reminder) = budget_reminder {
                            context.push_user_context(reminder);
                        }
                        continue;
                    }
                    Some(false) => {
                        hooks::fire_interrupt_if_main(&mut host, &context).await;
                        return interrupted_turn(usage, billing, throughput);
                    }
                    None => return failed_turn(code.clone(), usage, billing, throughput),
                }
            }
            StopReason::Complete => {
                consecutive_partial_retries = 0;
                last_response_at = Some(std::time::Instant::now());
            }
        }
        // 流式执行期间触发的取消、Hook 停止或持久化失败：不进入下一轮。
        if let Some(abort) = step_res.abort {
            hooks::flush_hook_contexts(&mut context, step_res.step_hook_contexts);
            return match abort {
                streaming_step::StreamingStepAbort::Cancelled => {
                    hooks::fire_interrupt_if_main(&mut host, &context).await;
                    interrupted_turn(usage, billing, throughput)
                }
                streaming_step::StreamingStepAbort::HookStopped => {
                    interrupted_turn_with_reason("hook_stopped", usage, billing, throughput)
                }
                streaming_step::StreamingStepAbort::Failed(code) => {
                    failed_turn(code, usage, billing, throughput)
                }
            };
        }
        let stop = model_stop(&outcome.deltas);
        let truncated_tool_calls = stop == Some(ModelStepStop::TruncatedToolCalls);
        // 参数未闭合 / call ID 冲突：绝不执行文件 IO，本轮失败。
        // 协议已闭合但参数畸形或被输出上限截断：在 `ready_calls` 中规范为 `{}` +
        // `malformed_error`，走工具级失败反馈给模型自纠。
        let step_calls = match ready_calls::ready_calls(&outcome.deltas, truncated_tool_calls) {
            Ok(calls) => calls,
            Err(code) => return failed_turn(code, usage, billing, throughput),
        };
        let ready_for_context: Vec<ReadyToolCall> =
            step_calls.iter().map(|item| item.call.clone()).collect();
        let last_assistant_msg = assistant_text(&outcome.deltas);
        let step_items = response_items(&outcome.deltas, &ready_for_context);
        context.push_response_items(step_items);
        if let Some(measured) = step_usage(&outcome.deltas) {
            context.record_measured_step(measured);
        } else {
            // 缺失 usage 必须显式清零高缓存命中证据，不能沿用更早步骤的命中资格。
            context.clear_cache_hit_evidence();
        }
        let mut explorer_nudge: Option<String> = None;
        let mut explorer_enter_summary_only: Option<String> = None;
        if let Some(eb) = context.explorer_budget.as_mut() {
            match eb.record_effective_step(!step_calls.is_empty()) {
                crate::chat::agent::ExplorerStepAction::Continue
                | crate::chat::agent::ExplorerStepAction::CompletedNormally => {}
                crate::chat::agent::ExplorerStepAction::InjectNudge(msg) => {
                    explorer_nudge = Some(msg);
                }
                crate::chat::agent::ExplorerStepAction::EnterFinalSummaryOnly(msg) => {
                    explorer_enter_summary_only = Some(msg);
                }
                crate::chat::agent::ExplorerStepAction::StopPartial => {
                    return complete_turn(usage, billing, throughput)
                        .with_partial_reason("step_limit");
                }
            }
        }
        can_drain_steer = true;
        if step_calls.is_empty() {
            consecutive_malformed_steps = 0;
            doom_loop.reset();
            match stop {
                // 无工具的 Final（以及没有 `ResponseFinished` 的旧式纯文本流）即整轮完成。
                Some(ModelStepStop::Final) | None => {
                    // Explorer 已达步数上限进入最终无工具总结步：总结完成立即收口，
                    // 绝不允许 steer 或 Stop Hook 把它再推入第 10/22/42 步。
                    if context
                        .explorer_budget
                        .as_ref()
                        .is_some_and(|b| b.hit_step_limit())
                    {
                        return complete_turn(usage, billing, throughput)
                            .with_partial_reason("step_limit");
                    }
                    // 只探测、不在这里注入：回到 loop 顶部先压缩再 take，
                    // 避免刚注入的 steer 被紧接着的压缩摘要吞掉。
                    if host.has_pending_steers().await {
                        awaited_steer = true;
                        continue;
                    }
                    let done = complete_turn(usage, billing, throughput);
                    if let Some(outcome) = hooks::handle_stop_hook(
                        &mut host,
                        &mut context,
                        last_assistant_msg,
                        &mut stop_hook_active,
                        &mut consecutive_stop_blocks,
                    )
                    .await
                    {
                        match outcome {
                            hooks::StopHookAction::ContinueLoop => continue,
                            hooks::StopHookAction::Finish => return done,
                        }
                    }
                    return done;
                }
                Some(
                    ModelStepStop::ToolCalls
                    | ModelStepStop::TruncatedToolCalls
                    | ModelStepStop::Failed
                    | ModelStepStop::Cancelled,
                ) => return failed_turn(UNEXPECTED_STOP_CODE, usage, billing, throughput),
            }
        }
        // 新协议下“要求工具”的响应必须声明 ToolCalls 或 TruncatedToolCalls；否则不猜、不执行。
        if !matches!(
            stop,
            Some(ModelStepStop::ToolCalls | ModelStepStop::TruncatedToolCalls)
        ) {
            return failed_turn(UNEXPECTED_STOP_CODE, usage, billing, throughput);
        }
        if step_calls.iter().all(|item| item.malformed_error.is_some()) {
            consecutive_malformed_steps += 1;
        } else {
            consecutive_malformed_steps = 0;
        }
        // 同一响应内的调用按供应商 ordinal 处理：
        // - 已在流式阶段完成持久化（`dispatched_call_ids`）的调用不再重复执行，仅按 ordinal 回放进上下文；
        // - 未在流式阶段派发的调用（如旧式整步适配器或 `TruncatedToolCalls`）走原有并发/串行分支。
        let mut step_hook_contexts = step_res.step_hook_contexts;
        let mut auto_switched_cwd = step_res.auto_switched_cwd;
        let mut remaining = step_calls.into_iter().peekable();
        if step_res.work_mode_end_turn || step_res.work_mode_cancel_rest {
            let mut unstarted = Vec::new();
            for item in remaining {
                if step_res.dispatched_call_ids.contains(&item.call.call_id) {
                    if let Some(replay) = step_res.persisted_replays.remove(&item.call.call_id) {
                        replay.apply_to_context(&mut context);
                    }
                } else {
                    if step_res.work_mode_cancel_rest && !step_res.work_mode_end_turn {
                        context.push_tool_result(
                            &item.call.call_id,
                            "Cancelled because work mode changed.".to_string(),
                            true,
                            Vec::new(),
                        );
                    }
                    unstarted.push(item.call);
                }
            }
            if !unstarted.is_empty() {
                cancel_unstarted(&mut host, unstarted).await;
            }
            if !step_res.persisted_replays.is_empty() {
                tracing::warn!(
                    target: "lx::agent",
                    remaining_replays = step_res.persisted_replays.len(),
                    "unconsumed streaming tool replays after work mode transition"
                );
            }
            if step_res.work_mode_end_turn {
                hooks::flush_hook_contexts(&mut context, step_hook_contexts);
                return TurnSummary::complete(usage)
                    .with_billing(billing)
                    .with_throughput(throughput);
            }
        } else {
            while let Some(step_call) = remaining.next() {
                if step_res
                    .dispatched_call_ids
                    .contains(&step_call.call.call_id)
                {
                    if let Some(replay) = step_res.persisted_replays.remove(&step_call.call.call_id)
                    {
                        replay.apply_to_context(&mut context);
                    }
                    continue;
                }
                if *cancel.borrow() {
                    // 未开始的调用：只在库里留下 `cancelled` 记录（pending → cancelled），
                    // **绝不执行**文件 IO，然后停止本轮。
                    let rest = std::iter::once(step_call.call)
                        .chain(remaining.map(|item| item.call))
                        .filter(|call| !step_res.dispatched_call_ids.contains(&call.call_id));
                    cancel_unstarted(&mut host, rest).await;
                    hooks::fire_interrupt_if_main(&mut host, &context).await;
                    return interrupted_turn(usage, billing, throughput);
                }
                if can_parallel_call(&step_call, executor.mcp_snapshot()) {
                    let mut batch = vec![step_call.call];
                    while batch.len() < tool_batch::MAX_PARALLEL_TOOL_CALLS
                        && remaining.peek().is_some_and(|next| {
                            !step_res.dispatched_call_ids.contains(&next.call.call_id)
                                && can_parallel_call(next, executor.mcp_snapshot())
                        })
                    {
                        if let Some(next) = remaining.next() {
                            batch.push(next.call);
                        }
                    }
                    let batch = batch
                        .into_iter()
                        .map(|call| {
                            let allowed = call_allowed(&context, &call.name);
                            (call, allowed)
                        })
                        .collect();
                    match tool_batch::execute_batch(
                        &mut host,
                        &mut context,
                        &executor,
                        batch,
                        auto_switched_cwd
                            .as_ref()
                            .map(|(from, to)| (from.as_path(), to.as_path())),
                        &cancel,
                        &mut step_hook_contexts,
                    )
                    .await
                    {
                        tool_batch::BatchOutcome::Completed => {}
                        tool_batch::BatchOutcome::Stopped => {
                            let rest = remaining.map(|item| item.call).filter(|call| {
                                !step_res.dispatched_call_ids.contains(&call.call_id)
                            });
                            cancel_unstarted(&mut host, rest).await;
                            hooks::flush_hook_contexts(&mut context, step_hook_contexts);
                            return interrupted_turn_with_reason(
                                "hook_stopped",
                                usage,
                                billing,
                                throughput,
                            );
                        }
                        tool_batch::BatchOutcome::Interrupted => {
                            let rest = remaining.map(|item| item.call).filter(|call| {
                                !step_res.dispatched_call_ids.contains(&call.call_id)
                            });
                            cancel_unstarted(&mut host, rest).await;
                            hooks::fire_interrupt_if_main(&mut host, &context).await;
                            return interrupted_turn(usage, billing, throughput);
                        }
                        tool_batch::BatchOutcome::Failed(code) => {
                            return failed_turn(code, usage, billing, throughput);
                        }
                    }
                    // 批次执行期间按了 Esc：已启动的已如实落库，未启动的全部退单。
                    if *cancel.borrow() {
                        let rest = remaining
                            .map(|item| item.call)
                            .filter(|call| !step_res.dispatched_call_ids.contains(&call.call_id));
                        cancel_unstarted(&mut host, rest).await;
                        hooks::fire_interrupt_if_main(&mut host, &context).await;
                        return interrupted_turn(usage, billing, throughput);
                    }
                    continue;
                }
                let mut call = step_call.call;
                let malformed_error = step_call.malformed_error;
                // 门槛一：pending 已提交且可见 loading。ack 前不会有任何文件副作用。
                let ticket = match host.begin_tool(call.clone()).await {
                    Ok(ticket) => ticket,
                    Err(HostError::Cancelled) => {
                        return interrupted_turn(usage, billing, throughput);
                    }
                    Err(HostError::Failed { code }) => {
                        return failed_turn(code, usage, billing, throughput);
                    }
                };
                if *cancel.borrow() {
                    // 已入库 pending 但尚未执行：结算为 cancelled，绝不执行文件 IO。
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                    hooks::fire_interrupt_if_main(&mut host, &context).await;
                    return interrupted_turn(usage, billing, throughput);
                }
                // 仅在 `begin_tool` 以原始参数落库之后重定位执行副本，确保跨轮 DB 回放与内存 `ModelContext` 逐字节一致。
                if let Some((ref old_cwd, ref new_cwd)) = auto_switched_cwd {
                    cwd_switch::relocate_sibling_call_after_auto_switch(
                        &mut call, old_cwd, new_cwd,
                    );
                }
                // 门槛二：running 已推进（事件层在 ack 内完成），此后才允许进入执行或直接结算错误。
                //
                // 执行层不信任模型：即使供应商/模型幻觉出未声明工具，也不能越过本角色的
                // 工具面执行文件、进程或递归控制工具。深度守卫与工具面校验优先于参数畸形检查，
                // 避免诱导模型按不存在的工具 schema 重发合法 JSON；失败结果仍走 begin/finish 落库。
                // 唯一权威是本轮冻结的工具声明：内置白名单 + MCP + resources 都已在里面。
                let allowed = call_allowed(&context, &call.name);
                let is_control_tool =
                    crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&call.name.as_str());
                let mut pre_hook_blocked = false;
                let mut auto_switch_note: Option<String> = None;
                let mut work_mode_cancel_rest = false;
                let mut work_mode_end_turn = false;
                let result = if is_control_tool && context.is_subagent() && !context.can_delegate()
                {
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
                    tool_batch::disallowed_tool_result(&context, &call.name)
                } else if let Some(err_msg) = malformed_error {
                    // 畸形参数或截断调用绝不进入 `ToolExecutor` / 沙箱 / 提问 / 子 agent，
                    // 直接结算为 `InvalidArguments` 并回传简洁英文提示，同时让同一步其它合法调用照常执行。
                    ToolFailure::new(ToolErrorCode::InvalidArguments, err_msg)
                        .into_result(Vec::new())
                } else if let Some(denied) =
                    admission::check_tool_admission(&context, &call, executor.mcp_snapshot())
                {
                    pre_hook_blocked = true;
                    denied
                } else if let Some(blocked) = hooks::run_pre_tool_use(
                    &mut host,
                    context.request.purpose,
                    context.work_mode,
                    &mut call,
                    executor.mcp_snapshot(),
                    &mut step_hook_contexts,
                )
                .await
                {
                    pre_hook_blocked = true;
                    blocked
                } else if let Some(denied) =
                    admission::check_tool_admission(&context, &call, executor.mcp_snapshot())
                {
                    // Hook 改写参数后再次复核准入，绝不允许借 Hook 绕过 Plan / 只读约束。
                    pre_hook_blocked = true;
                    denied
                } else if call.name == crate::chat::tools::MCP_SEARCH_TOOL
                    && let Some(snap) = executor.mcp_snapshot()
                {
                    executor::execute_mcp_search_for_context(&context, snap, &call)
                } else if call.name == crate::chat::hybrid::HYBRID_TOOL_NAME {
                    let args: serde_json::Value = serde_json::from_str(&call.arguments_json)
                        .unwrap_or(serde_json::Value::Null);
                    match crate::chat::hybrid::parse::parse_hybrid_op(&args) {
                        Err(message) => ToolFailure::invalid(message).into_result(Vec::new()),
                        Ok(op) => match host.hybrid_agent(call.call_id.clone(), op).await {
                            Ok(outcome) => ToolExecutionResult::Hybrid(Box::new(outcome)),
                            Err(HostError::Cancelled) => {
                                let _ =
                                    host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                                cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                                return interrupted_turn(usage, billing, throughput);
                            }
                            Err(HostError::Failed { code }) => {
                                ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                            }
                        },
                    }
                } else if let Some(parsed) =
                    crate::chat::agent::parse_control(&call.name, &call.arguments_json)
                {
                    match parsed {
                        Err(failure) => failure.into_result(Vec::new()),
                        Ok(op) => match host
                            .subagent_with_call(Some(call.call_id.clone()), op)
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
                                        last_list_agents = Some(key_pair);
                                        res
                                    }
                                } else {
                                    res
                                }
                            }
                            Err(HostError::Cancelled) => {
                                let _ =
                                    host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                                cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                                return interrupted_turn(usage, billing, throughput);
                            }
                            // 并发超限 / 目标不存在：工具级失败，轮次继续。
                            Err(HostError::Failed { code }) => {
                                ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                            }
                        },
                    }
                } else if call.name == crate::chat::tools::ask::ASK_TOOL {
                    match crate::chat::tools::ask::parse_arguments(&call.arguments_json) {
                        Err(failure) => failure.into_result(Vec::new()),
                        Ok(questions) => {
                            match host.ask_user(call.call_id.clone(), questions.clone()).await {
                                Ok(submission) => crate::chat::tools::ask::answered_result(
                                    &questions,
                                    &submission,
                                ),
                                Err(HostError::Cancelled) => {
                                    // 本轮被取消：只结算这一行，未开始的调用按 cancelled
                                    // 处理，不再采样。
                                    let _ = host
                                        .finish_tool(ticket, ToolOutcome::Cancelled, None)
                                        .await;
                                    cancel_unstarted(&mut host, remaining.map(|item| item.call))
                                        .await;
                                    return interrupted_turn(usage, billing, throughput);
                                }
                                Err(HostError::Failed { code }) => {
                                    let failure = crate::chat::tools::ToolFailure::new(
                                        ToolErrorCode::Io,
                                        code.clone(),
                                    )
                                    .into_result(Vec::new());
                                    let _ = host
                                        .finish_tool(ticket, ToolOutcome::Executed(failure), None)
                                        .await;
                                    return failed_turn(code, usage, billing, throughput);
                                }
                            }
                        }
                    }
                } else if call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL {
                    match crate::chat::tools::ask::parse_async_arguments(&call.arguments_json) {
                        Err(failure) => failure.into_result(Vec::new()),
                        Ok(questions) => {
                            match host
                                .ask_user_async(call.call_id.clone(), questions.clone())
                                .await
                            {
                                Ok(()) => crate::chat::tools::ask::async_accepted_result(
                                    &questions,
                                    &call.call_id,
                                ),
                                Err(HostError::Cancelled) => {
                                    let _ = host
                                        .finish_tool(ticket, ToolOutcome::Cancelled, None)
                                        .await;
                                    cancel_unstarted(&mut host, remaining.map(|item| item.call))
                                        .await;
                                    return interrupted_turn(usage, billing, throughput);
                                }
                                // 上限 / 窗格冲突：工具级失败回给模型，本轮继续。
                                Err(HostError::Failed { code }) => {
                                    ToolFailure::new(ToolErrorCode::Io, code)
                                        .into_result(Vec::new())
                                }
                            }
                        }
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
                        Err(msg) => ToolFailure::new(ToolErrorCode::InvalidArguments, msg)
                            .into_result(Vec::new()),
                        Ok(args) => {
                            let reason = args.reason.clone();
                            match host.enter_plan(call.call_id.clone(), args).await {
                                Ok(EnterPlanOutcome::Entered {
                                    snapshot,
                                    bound_docs,
                                }) => {
                                    context.work_mode = snapshot.mode;
                                    context.work_mode_epoch = snapshot.epoch;
                                    context.plan_bound_docs = bound_docs.clone();
                                    let empty_mcp = crate::mcp::McpToolSnapshot::default();
                                    let live_mcp = executor.mcp_snapshot().unwrap_or(&empty_mcp);
                                    // 保持 `context.request.tools` 不变，避免轮中切入 Plan 或绑定 `bound_docs`
                                    // 改动工具前缀导致 Prompt Cache 失效；模式与路径限制由 `admission` 硬拦截。
                                    work_mode_cancel_rest = true;
                                    let summary = if bound_docs.is_empty() {
                                        "Plan mode active (no bound documents). Write tools are disabled until you bind plan documents via bind_plan_docs(files=[...]) or the user approves your proposal via request_build.".to_string()
                                    } else {
                                        format!(
                                            "Plan mode active (bound documents: {}). Write tools are unlocked ONLY for those bound documents until the user approves your plan via request_build.",
                                            bound_docs.join(", ")
                                        )
                                    };
                                    // 仅确认进入/处于 Plan 模式时注入最新 Plan 规则边界与实际开放的工具/MCP 清单。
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
                                        detail:
                                            crate::chat::work_mode::WorkModeToolDetail::EnterPlan {
                                                reason,
                                                bound_docs,
                                            },
                                    }
                                }
                                Ok(EnterPlanOutcome::Blocked { reason }) => {
                                    work_mode_cancel_rest = true;
                                    ToolFailure::new(ToolErrorCode::PermissionDenied, reason)
                                        .into_result(Vec::new())
                                }
                                Err(HostError::Cancelled) => {
                                    let _ = host
                                        .finish_tool(ticket, ToolOutcome::Cancelled, None)
                                        .await;
                                    cancel_unstarted(&mut host, remaining.map(|item| item.call))
                                        .await;
                                    return interrupted_turn(usage, billing, throughput);
                                }
                                Err(HostError::Failed { code }) => {
                                    work_mode_cancel_rest = true;
                                    ToolFailure::new(ToolErrorCode::Io, code)
                                        .into_result(Vec::new())
                                }
                            }
                        }
                    }
                } else if call.name == crate::chat::work_mode::REQUEST_BUILD_TOOL {
                    match crate::chat::work_mode::parse_request_build_args(&call.arguments_json) {
                        Err(msg) => ToolFailure::new(ToolErrorCode::InvalidArguments, msg)
                            .into_result(Vec::new()),
                        Ok(args) => match host.request_build(call.call_id.clone(), args).await {
                            Ok(RequestBuildOutcome::Submitted {
                                content_version,
                                summary,
                                title,
                                files,
                                proposal,
                                ..
                            }) => {
                                work_mode_end_turn = true;
                                ToolExecutionResult::WorkMode {
                                    action: crate::chat::work_mode::REQUEST_BUILD_TOOL,
                                    summary,
                                    detail:
                                        crate::chat::work_mode::WorkModeToolDetail::RequestBuild {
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
                                let _ =
                                    host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                                cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                                return interrupted_turn(usage, billing, throughput);
                            }
                            Err(HostError::Failed { code }) => {
                                ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                            }
                        },
                    }
                } else if call.name == "change_directory" {
                    match cwd_switch::execute(&mut host, &mut context, &executor, &call).await {
                        cwd_switch::ChangeDirectoryStep::Completed(result) => {
                            if matches!(
                                result,
                                ToolExecutionResult::ChangeDirectory { changed: true, .. }
                            ) {
                                auto_switched_cwd = None;
                            }
                            result
                        }
                        cwd_switch::ChangeDirectoryStep::Cancelled => {
                            let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                            cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                            return interrupted_turn(usage, billing, throughput);
                        }
                    }
                } else if call.name == "write" || crate::chat::tools::is_edit_tool_name(&call.name)
                {
                    let (res, note, switched) = cwd_switch::execute_write_or_edit(
                        &mut host,
                        &mut context,
                        &executor,
                        &mut call,
                        &ticket,
                    )
                    .await;
                    if let Some((from, to)) = switched {
                        let origin = auto_switched_cwd
                            .as_ref()
                            .map_or(from, |(first_from, _)| first_from.clone());
                        auto_switched_cwd = Some((origin, to));
                    }
                    auto_switch_note = note;
                    res
                } else if let Some(result) = executor
                    .execute_mcp_cancellable(context.cwd(), &call, cancel.clone())
                    .await
                {
                    result
                } else {
                    let exec_policy = crate::chat::exec_policy::current_policy();
                    let (result, applied_override) = match sandbox_decision::override_for(
                        &mut host,
                        &executor,
                        &call,
                        context.cwd(),
                        &exec_policy,
                    )
                    .await
                    {
                        Ok(sandbox) => (
                            executor
                                .execute_tracked_sandboxed(
                                    context.cwd(),
                                    &call,
                                    &ticket,
                                    sandbox.clone(),
                                )
                                .await,
                            Some(sandbox),
                        ),
                        Err(result) => (result, None),
                    };
                    // on-failure：沙箱拒绝后最多重试一次（design §8.5；已裸跑的命令不再二次询问）。
                    sandbox_decision::maybe_retry_on_denial(
                        &mut host,
                        &executor,
                        &call,
                        &ticket,
                        context.cwd(),
                        applied_override.as_ref(),
                        result,
                    )
                    .await
                };
                // MCP 取消不是工具结果：按用户取消结算，不再采样。
                if result.error_code() == Some(ToolErrorCode::Cancelled) {
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                    hooks::fire_interrupt_if_main(&mut host, &context).await;
                    return interrupted_turn(usage, billing, throughput);
                }
                let (post_feedback, post_should_stop) = if !pre_hook_blocked {
                    hooks::run_post_tool_use(
                        &mut host,
                        context.request.purpose,
                        context.work_mode,
                        &call,
                        executor.mcp_snapshot(),
                        &result,
                        &mut step_hook_contexts,
                    )
                    .await
                } else {
                    (None, false)
                };
                if let Err(error) = tool_batch::commit_result_with_notes(
                    &mut host,
                    &mut context,
                    &call,
                    ticket,
                    result,
                    executor.supports_image_input(),
                    auto_switch_note.as_deref(),
                    post_feedback,
                )
                .await
                {
                    return match error {
                        HostError::Cancelled => interrupted_turn(usage, billing, throughput),
                        HostError::Failed { code } => failed_turn(code, usage, billing, throughput),
                    };
                }
                if work_mode_end_turn {
                    cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                    hooks::flush_hook_contexts(&mut context, step_hook_contexts);
                    return TurnSummary::complete(usage)
                        .with_billing(billing)
                        .with_throughput(throughput);
                }
                if work_mode_cancel_rest {
                    cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                    break;
                }
                if post_should_stop {
                    cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                    hooks::flush_hook_contexts(&mut context, step_hook_contexts);
                    return interrupted_turn_with_reason(
                        "hook_stopped",
                        usage,
                        billing,
                        throughput,
                    );
                }
            }
            if !step_res.persisted_replays.is_empty() {
                tracing::warn!(
                    target: "lx::agent",
                    remaining_replays = step_res.persisted_replays.len(),
                    "unconsumed streaming tool replays at end of step"
                );
            }
        }
        // 所有 call/result 对已成对闭合后，再追加本步 Hook 上下文。
        hooks::flush_hook_contexts(&mut context, step_hook_contexts);
        // 连续 3 步全部为畸形参数：在全部调用结算落库后熔断终止，避免死循环。
        if consecutive_malformed_steps >= MAX_CONSECUTIVE_MALFORMED_TOOL_STEPS {
            return failed_turn(TOOL_ARGUMENTS_INVALID_CODE, usage, billing, throughput);
        }
        // 当前步的全部工具已结算：预算耗尽时在此熔断，保证 call/result 成对落库。
        if budget_exhausted {
            return TurnSummary::budget_exceeded(usage)
                .with_billing(billing)
                .with_throughput(throughput);
        }
        match doom_loop.observe_step(&ready_for_context, &mut context, executor.mcp_snapshot()) {
            doom_loop::StepObservation::Continue => {}
            doom_loop::StepObservation::Break(code) => {
                return failed_turn(code, usage, billing, throughput);
            }
            doom_loop::StepObservation::Pause(reason) => {
                return interrupted_turn_with_reason(reason, usage, billing, throughput);
            }
        }
        // 未耗尽时把跨过 25% / 10% 阈值的提醒注入下一轮采样。
        if let Some(reminder) = budget_reminder {
            context.push_user_context(reminder);
        }
        // Explorer 到达 60% 阈值：仅注入一次收敛提醒。
        if let Some(nudge) = explorer_nudge {
            context.push_user_context(nudge);
        }
        // Explorer 到达工具采样上限：本步合法工具已全部结算，立即显式禁用工具面并仅允许一次无工具总结。
        if let Some(summary_note) = explorer_enter_summary_only {
            context.disable_all_tools();
            context.push_user_context(summary_note);
        }
    }
}

/// 将本步流式 `Part` 与工具调用增量按真实到达顺序折叠为同轮上下文 `ModelItem`
/// （保留思考块、签名元数据以及 `Part` 与 `ToolCall` 的交错顺序）。
fn response_items(deltas: &[ChatDelta], calls: &[ReadyToolCall]) -> Vec<ModelItem> {
    let mut call_map: std::collections::HashMap<&str, &ReadyToolCall> =
        std::collections::HashMap::with_capacity(calls.len());
    for call in calls {
        call_map.insert(call.call_id.as_str(), call);
    }
    let mut emitted_calls: std::collections::HashSet<&str> =
        std::collections::HashSet::with_capacity(calls.len());
    let mut items: Vec<ModelItem> = Vec::new();
    for delta in deltas {
        match delta {
            ChatDelta::Part(part) => {
                let meta = part
                    .metadata
                    .as_ref()
                    .and_then(|value| serde_json::to_string(value).ok())
                    .filter(|raw| !raw.is_empty());
                match part.kind {
                    PartKind::Reasoning => {
                        if part.text.is_empty() {
                            if let Some(meta) = meta {
                                if let Some(ModelItem::AssistantReasoning {
                                    provider_metadata_json,
                                    ..
                                }) = items.last_mut()
                                    && provider_metadata_json.is_none()
                                {
                                    *provider_metadata_json = Some(meta);
                                } else {
                                    items.push(ModelItem::AssistantReasoning {
                                        text: String::new(),
                                        provider_metadata_json: Some(meta),
                                    });
                                }
                            }
                            continue;
                        }
                        if meta.is_none()
                            && let Some(ModelItem::AssistantReasoning {
                                text,
                                provider_metadata_json,
                            }) = items.last_mut()
                            && provider_metadata_json.is_none()
                        {
                            text.push_str(&part.text);
                            continue;
                        }
                        items.push(ModelItem::AssistantReasoning {
                            text: part.text.clone(),
                            provider_metadata_json: meta,
                        });
                    }
                    PartKind::Text => {
                        if part.text.is_empty() {
                            if let Some(meta) = meta {
                                let upgraded = if let Some(last) = items.last_mut() {
                                    if let ModelItem::AssistantText(existing) = last {
                                        let existing_text = std::mem::take(existing);
                                        *last = ModelItem::AssistantSignedText {
                                            text: existing_text,
                                            provider_metadata_json: meta.clone(),
                                        };
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                if !upgraded {
                                    items.push(ModelItem::AssistantSignedText {
                                        text: String::new(),
                                        provider_metadata_json: meta,
                                    });
                                }
                            }
                            continue;
                        }
                        if let Some(meta) = meta {
                            items.push(ModelItem::AssistantSignedText {
                                text: part.text.clone(),
                                provider_metadata_json: meta,
                            });
                        } else if let Some(ModelItem::AssistantText(existing)) = items.last_mut() {
                            existing.push_str(&part.text);
                        } else {
                            items.push(ModelItem::AssistantText(part.text.clone()));
                        }
                    }
                }
            }
            ChatDelta::ToolInputEnded { call_id, .. } => {
                if let Some(&call) = call_map.get(call_id.as_str())
                    && emitted_calls.insert(call.call_id.as_str())
                    && let Ok(input) =
                        serde_json::from_str::<serde_json::Value>(&call.arguments_json)
                {
                    items.push(ModelItem::AssistantToolCall {
                        call_id: call.call_id.clone(),
                        name: call.name.clone(),
                        input,
                        provider_metadata_json: call.provider_metadata_json.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    // 防御：若有合法调用未匹配到 ToolInputEnded，按原始 ordinal 补齐在尾部。
    for call in calls {
        if emitted_calls.contains(call.call_id.as_str()) {
            continue;
        }
        let Ok(input) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) else {
            tracing::debug!(
                target: "lx::agent",
                call_id = %call.call_id,
                name = %call.name,
                "skip tool call in current turn: arguments are not valid JSON"
            );
            continue;
        };
        items.push(ModelItem::AssistantToolCall {
            call_id: call.call_id.clone(),
            name: call.name.clone(),
            input,
            provider_metadata_json: call.provider_metadata_json.clone(),
        });
    }
    items
}

/// 规范化 `list_agents` 的筛选参数键（忽略空白与键序），用于同父轮内相同快照去重。
fn canonical_list_agents_key(raw: &str) -> String {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.trim().to_string();
    };
    let prefix = val
        .get("path_prefix")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let include_private = val
        .get("include_private")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    format!("prefix={prefix}|private={include_private}")
}

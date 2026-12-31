//! 生产工具执行器：文件工具走 `spawn_blocking`，进程/计划工具走会话持有的运行实例。
//!
//! 分派规则（对应 design §5 / §8.1）：
//!
//! ```text
//! exec_command -> ProcessManager::exec（跨轮复用同一实例）
//! write_stdin  -> ProcessManager::interact / stop
//! update_todo  -> 纯校验 + 修订号分配（提交由 FinishTool 后的落库完成）
//! 其它         -> 既有两个文件工具执行器（保持 `spawn_blocking`）
//! ```
//!
//! BeginTool 门槛由 agent loop 原调用链先取得：执行器入口不会被绕过来 spawn 进程。
//! 执行器不修改 `AppState`、不写数据库、不碰 UI：结果只经 `ToolExecutionResult` 返回。

use std::path::Path;
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::chat::plan::PlanSnapshot;
use crate::chat::process::{ProcessManager, ProcessResultKind, Rtk};
use crate::chat::sandbox::{CommandSandbox, SandboxPlan};
use crate::chat::tools::{
    MutationRecorder, MutationRecorderFactory, ToolErrorCode, ToolExecutionResult, ToolFailure,
    build_plan_result, parse_stdin_args, process_failure,
};
use crate::db::chat::ToolCallTicket;

use super::{ReadyToolCall, ToolExecutor};

/// 一轮执行上下文：本轮新建的进程集合与当前正在等待/交互的进程。
///
/// 供 D9 的停止语义使用：收到停止请求时清理「本轮新建集合 ∪ 当前活动交互」，
/// 本轮曾经读过、但此刻不再等待的旧服务不因这次停止被清理。
#[derive(Debug, Default)]
pub struct TurnExecution {
    /// 本轮新建的进程会话 ID。
    pub created: std::collections::BTreeSet<u64>,
    /// 当前正在等待/交互的进程（工具调用存续期间）。
    pub active_interaction: Option<u64>,
}

impl TurnExecution {
    /// 停止目标 = 本轮新建 ∪ 当前活动交互。
    pub fn stop_targets(&self) -> std::collections::BTreeSet<u64> {
        let mut targets = self.created.clone();
        if let Some(active) = self.active_interaction {
            targets.insert(active);
        }
        targets
    }

    /// 在 `exec_command` **spawn 成功后立刻**登记该进程。
    ///
    /// 与 [`Self::observe`] 的区别是时机：`observe` 只在工具返回后才被调用，而
    /// 命令的等待窗口默认 10s（上限 30s）。不提前登记的话，用户在等待窗口里按
    /// Esc 时 `stop_targets()` 是空集，命令会一直跑在后台。
    fn observe_spawned(&mut self, session_id: u64) {
        self.created.insert(session_id);
        self.active_interaction = Some(session_id);
    }

    /// 记录本次调用涉及的进程（新建或交互）。
    fn observe(&mut self, name: &str, result: &ToolExecutionResult) {
        let ToolExecutionResult::Process(result) = result else {
            return;
        };
        if result.kind == ProcessResultKind::ExecCommand {
            self.created.insert(result.session_id);
        }
        // 仍在运行的进程是本轮“当前活动交互”；已退出则清除，避免误杀历史服务。
        if result.state.is_terminal() {
            if self.active_interaction == Some(result.session_id) {
                self.active_interaction = None;
            }
        } else {
            self.active_interaction = Some(result.session_id);
        }
        let _ = name;
    }
}

/// 生产执行器：持有会话进程管理器、计划修订计数与本轮执行上下文。
///
/// `Clone` 只复制共享句柄（进程管理器、修订计数、本轮上下文共用同一份），
/// 因此「同一轮的多个执行器」不会各自持有互相矛盾的进程状态。
#[derive(Clone)]
pub struct AgentTools {
    processes: Arc<ProcessManager>,
    turn: Arc<Mutex<TurnExecution>>,
    /// 计划修订计数（每次成功 update_todo 单调递增）。
    plan_revision: Arc<std::sync::atomic::AtomicU64>,
    /// 文件 mutation recorder 工厂；生产入口必注入，测试可留空。
    recorder: Option<Arc<dyn MutationRecorderFactory>>,
    /// 会话级读版本登记表（读后版本保护）；生产入口必注入。
    reads: Option<Arc<crate::chat::tools::ReadRegistry>>,
    /// 当前模型是否支持图像输入模态。
    supports_image_input: bool,
    /// Exa MCP API Key（联网搜索优先引擎）。
    exa_api_key: String,
    /// Tavily REST API Key（联网搜索回退引擎）。
    tavily_api_key: String,
    /// rtk 后端（外部优先，缺失时内置过滤）；随执行器复用检测结果。
    rtk: Rtk,
    /// 本轮的 MCP 管理器与冻结快照；None = 本轮没有 MCP。
    mcp: Option<McpRuntime>,
    /// 会话 id：工具结果图片归档目录。
    session_id: String,
    /// 本轮沙箱计划（支持运行期内因 `change_directory` 热更新）。
    sandbox: Arc<std::sync::RwLock<SandboxPlan>>,
}

/// 本轮 MCP 依赖。
#[derive(Clone)]
struct McpRuntime {
    manager: Arc<crate::mcp::McpManager>,
    snapshot: Arc<crate::mcp::McpToolSnapshot>,
}

impl std::fmt::Debug for AgentTools {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentTools")
            .field("owner", self.processes.owner())
            .finish_non_exhaustive()
    }
}

impl AgentTools {
    /// 以会话进程管理器构造执行器（`turn` 由事件层在创建轮次时传入同一实例）。
    pub fn new(processes: Arc<ProcessManager>, turn: Arc<Mutex<TurnExecution>>) -> Self {
        Self {
            processes,
            turn,
            plan_revision: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            recorder: None,
            reads: None,
            supports_image_input: true,
            exa_api_key: crate::config::ai::DEFAULT_EXA_API_KEY.to_string(),
            tavily_api_key: crate::config::ai::DEFAULT_TAVILY_API_KEY.to_string(),
            rtk: Rtk::detect(),
            mcp: None,
            session_id: String::new(),
            sandbox: Arc::new(std::sync::RwLock::new(SandboxPlan::unsandboxed())),
        }
    }

    /// 注入本轮冻结的沙箱计划（生产入口必须调用）。
    pub fn with_sandbox(mut self, sandbox: SandboxPlan) -> Self {
        self.sandbox = Arc::new(std::sync::RwLock::new(sandbox));
        self
    }

    /// 读取当前生效的沙箱计划快照（短锁，绝不跨 `.await`）。
    fn sandbox_snapshot(&self) -> SandboxPlan {
        match self.sandbox.read() {
            Ok(guard) => guard.clone(),
            Err(poison) => poison.into_inner().clone(),
        }
    }

    /// 注入每轮 mutation recorder 工厂（生产路径必须调用）。
    pub fn with_recorder(mut self, recorder: Arc<dyn MutationRecorderFactory>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// 注入会话级读版本登记表（生产路径必须调用；`read` 据此登记、写工具据此核对）。
    pub fn with_reads(mut self, reads: Arc<crate::chat::tools::ReadRegistry>) -> Self {
        self.reads = Some(reads);
        self
    }

    /// 注入当前模型是否支持图像输入（生产路径按 `FrozenModel` 设置）。
    pub fn with_image_support(mut self, supports: bool) -> Self {
        self.supports_image_input = supports;
        self
    }

    /// 注入联网搜索的两把 API Key（生产路径取当前 `AiSettings.web_search`）。
    pub fn with_web_search_keys(
        mut self,
        exa_api_key: impl Into<String>,
        tavily_api_key: impl Into<String>,
    ) -> Self {
        self.exa_api_key = exa_api_key.into();
        self.tavily_api_key = tavily_api_key.into();
        self
    }

    /// 当前模型是否支持图片输入。
    pub fn supports_image_input(&self) -> bool {
        self.supports_image_input
    }

    /// 注入本轮 MCP 管理器、冻结快照与会话 id（图片归档目录）。
    pub fn with_mcp(
        mut self,
        manager: Arc<crate::mcp::McpManager>,
        snapshot: Arc<crate::mcp::McpToolSnapshot>,
        session_id: String,
    ) -> Self {
        self.mcp = Some(McpRuntime { manager, snapshot });
        self.session_id = session_id;
        self
    }

    /// 异步冷启动短等拿到新快照后原地替换本轮 MCP 快照。
    pub fn set_mcp_snapshot(&mut self, snapshot: Arc<crate::mcp::McpToolSnapshot>) {
        if let Some(runtime) = &mut self.mcp {
            runtime.snapshot = snapshot;
        }
    }

    /// MCP 工具：按冻结快照反查 server / 原始工具名并调用。
    async fn execute_mcp(
        &self,
        call: &ReadyToolCall,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> ToolExecutionResult {
        let Some(runtime) = &self.mcp else {
            return crate::chat::tools::ToolFailure::new(
                crate::chat::tools::ToolErrorCode::UnknownTool,
                "mcp tools are not available in this turn",
            )
            .into_result(Vec::new());
        };
        let Some(entry) = runtime.snapshot.tool(&call.name).cloned() else {
            return crate::chat::tools::ToolFailure::new(
                crate::chat::tools::ToolErrorCode::UnknownTool,
                format!("mcp tool no longer available: {}", call.name),
            )
            .into_result(Vec::new());
        };
        let arguments = match serde_json::from_str::<serde_json::Value>(&call.arguments_json) {
            Ok(value) => value,
            Err(error) => {
                return crate::chat::tools::ToolFailure::invalid(format!(
                    "arguments are not valid JSON: {error}"
                ))
                .into_result(Vec::new());
            }
        };
        let started = std::time::Instant::now();
        let outcome = runtime
            .manager
            .call_tool(
                &runtime.snapshot,
                &self.session_id,
                &call.name,
                arguments,
                cancel,
            )
            .await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        mcp_outcome_result(entry.server, entry.raw_name, outcome, Some(duration_ms))
    }

    /// resources 三工具：参数解析后交给共享连接管理器（支持 Esc 取消与超时）。
    async fn execute_mcp_resource(
        &self,
        call: &ReadyToolCall,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> ToolExecutionResult {
        let Some(runtime) = &self.mcp else {
            return crate::chat::tools::ToolFailure::new(
                crate::chat::tools::ToolErrorCode::UnknownTool,
                "mcp resources are not available in this turn",
            )
            .into_result(Vec::new());
        };
        let arguments = match serde_json::from_str::<serde_json::Value>(&call.arguments_json) {
            Ok(value) => value,
            Err(error) => {
                return crate::chat::tools::ToolFailure::invalid(format!(
                    "arguments are not valid JSON: {error}"
                ))
                .into_result(Vec::new());
            }
        };
        let server = arguments.get("server").and_then(serde_json::Value::as_str);
        let cursor = arguments.get("cursor").and_then(serde_json::Value::as_str);
        let started = std::time::Instant::now();
        let outcome = match call.name.as_str() {
            "list_resources" => {
                runtime
                    .manager
                    .list_resources(&runtime.snapshot, server, cursor, cancel)
                    .await
            }
            "list_resource_templates" => {
                runtime
                    .manager
                    .list_resource_templates(&runtime.snapshot, server, cursor, cancel)
                    .await
            }
            _ => {
                let (Some(server), Some(uri)) = (
                    server,
                    arguments.get("uri").and_then(serde_json::Value::as_str),
                ) else {
                    return crate::chat::tools::ToolFailure::invalid(
                        "read_resource needs string `server` and `uri`",
                    )
                    .into_result(Vec::new());
                };
                runtime
                    .manager
                    .read_resource(&runtime.snapshot, &self.session_id, server, uri, cancel)
                    .await
            }
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let label = server.unwrap_or("all servers").to_string();
        mcp_outcome_result(label, call.name.clone(), outcome, Some(duration_ms))
    }

    /// 文件工具：在阻塞线程池执行，并注入本次调用的 recorder（仅带票据时绑定）。
    async fn execute_file(
        &self,
        cwd: &Path,
        call: &ReadyToolCall,
        ticket: Option<&ToolCallTicket>,
    ) -> ToolExecutionResult {
        let mut context = crate::chat::tools::ToolContext::new(cwd.to_path_buf())
            .with_image_support(self.supports_image_input)
            .with_session_id(self.session_id.clone())
            .with_sandbox(self.sandbox_snapshot().policy_view());
        if let Some(reads) = self.reads.as_ref() {
            context = context.with_reads(Arc::clone(reads));
        }
        let name = call.name.clone();
        let arguments_json = call.arguments_json.clone();
        let call_id = call.call_id.clone();
        // 只有带 BeginTool 票据的调用才绑定 mutation recorder；无票据入口不落库快照。
        let recorder: Option<Arc<dyn MutationRecorder>> = if ticket.is_some() {
            self.recorder
                .as_ref()
                .map(|factory| factory.for_call(&call_id))
        } else {
            None
        };
        let worker_name = name.clone();
        match tokio::task::spawn_blocking(move || {
            crate::chat::tools::execute_with(
                &context,
                &worker_name,
                &arguments_json,
                recorder.as_deref(),
            )
        })
        .await
        {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(
                    target: "lx::agent",
                    call_id = %call_id,
                    name = %name,
                    %error,
                    "tool execution task failed"
                );
                ToolExecutionResult::Failed {
                    code: crate::chat::tools::ToolErrorCode::Io,
                    message: crate::chat::agent_loop::TOOL_EXECUTION_ABORTED_CODE.to_string(),
                    changes: Vec::new(),
                }
            }
        }
    }

    /// 会话进程管理器（事件层清理与查询用）。
    pub fn processes(&self) -> &Arc<ProcessManager> {
        &self.processes
    }

    /// 本轮执行上下文（Esc 停止时由事件层取停止目标）。
    pub fn turn(&self) -> &Arc<Mutex<TurnExecution>> {
        &self.turn
    }

    /// 执行进程工具：`exec_command` / `write_stdin`。
    async fn execute_process(
        &self,
        cwd: &Path,
        name: &str,
        arguments_json: &str,
        call_id: &str,
        session_id: Option<&str>,
        sandbox: &crate::chat::sandbox::SandboxOverride,
    ) -> ToolExecutionResult {
        if name == "exec_command" {
            let request = match crate::chat::tools::parse_exec_request(arguments_json) {
                Ok(request) => request,
                Err(failure) => return failure.into_result(Vec::new()),
            };
            let mut args = request.args;
            let current_sandbox = self.sandbox_snapshot();
            let approved = current_sandbox.command_is_approved(&args.cmd);
            let plan = if approved {
                current_sandbox.with_override(&crate::chat::sandbox::SandboxOverride::Unsandboxed)
            } else {
                current_sandbox.with_override(sandbox)
            };
            // rtk：外部安装优先；否则用内置过滤。包装只改实际执行的脚本，
            // 结果里的 command 仍还原为用户原始命令（卡片/上下文事实不变）。
            let prepared = self.rtk.prepare(&args.cmd);
            args.cmd = prepared.command.clone();
            let spec = match plan.command_sandbox() {
                CommandSandbox::Wrap => Some(plan.spec(cwd)),
                CommandSandbox::None => None,
                CommandSandbox::Unavailable => {
                    return ToolFailure::new(
                        ToolErrorCode::SandboxUnavailable,
                        "process sandbox is unavailable on this platform; install the backend or switch to danger-full-access",
                    )
                    .into_result(Vec::new());
                }
            };
            // 用 `exec_observed` 提前登记：等待窗口期间也能被本轮停止杀掉。
            let turn = Arc::clone(&self.turn);
            let on_spawn = move |session_id: u64| {
                // `TurnExecution` 锁仅包裹纳秒级内存集合操作且绝不跨 `.await`，
                // 做极短有界自旋即可同步拿到锁，避免 `tokio::spawn` 乱序晚于快退 `observe()`。
                for _ in 0..8 {
                    if let Ok(mut guard) = turn.try_lock() {
                        guard.observe_spawned(session_id);
                        return;
                    }
                    std::hint::spin_loop();
                }
            };
            return match self
                .processes
                .exec_observed(args, cwd, call_id, spec.as_ref(), &on_spawn)
                .await
            {
                Ok(mut result) => {
                    result.command = prepared.original.clone();
                    if !approved && let Some(retry) = sandbox.approval_summary(&prepared.original) {
                        result.sandbox_retry = Some(retry);
                    }
                    // 仅在原始输出 >20 KiB 且后续确实发生 `rtk` 过滤或边界截断时，才落盘完整原始输出
                    //（未截断时留给 `tool_batch.rs` 统一单次落盘，避免孤儿文件与重复覆写）。
                    let raw_snapshot = if session_id.is_some()
                        && result.output.len()
                            > crate::chat::tools::spill::TOOL_OUTPUT_SPILL_THRESHOLD_BYTES
                    {
                        Some(result.output.clone())
                    } else {
                        None
                    };
                    // 只有真实终态才过滤：等待窗口到期仍 Running 时返回的是半截输出，
                    // 不能把“还在编译”压缩成“ok”；后续 write_stdin 继续读原始增量。
                    if result.state.is_terminal() && self.rtk.should_filter_builtin(&prepared) {
                        let (filtered, omitted) = self
                            .rtk
                            .filter_output_flagged(&prepared.original, &result.output);
                        result.output = filtered;
                        result.truncated |= omitted;
                    }
                    result.enforce_output_bounds();
                    if result.truncated
                        && let Some(raw) = raw_snapshot
                        && let Some(sid) = session_id
                        && let Some(path) =
                            crate::chat::tools::spill::spill_raw_output(sid, call_id, &raw)
                    {
                        result.output.push_str(
                            &crate::chat::tools::spill::format_raw_spilled_note(&path, raw.len()),
                        );
                    }
                    ToolExecutionResult::Process(Box::new(result))
                }
                Err(error) => process_failure(error),
            };
        }
        let args = match parse_stdin_args(arguments_json) {
            Ok(args) => args,
            Err(failure) => return failure.into_result(Vec::new()),
        };
        let proc_session_id = args.session_id;
        let result =
            match self.processes.interact_raw(args).await {
                Ok(mut result) => {
                    let raw_snapshot = if session_id.is_some()
                        && result.output.len()
                            > crate::chat::tools::spill::TOOL_OUTPUT_SPILL_THRESHOLD_BYTES
                    {
                        Some(result.output.clone())
                    } else {
                        None
                    };
                    result.enforce_output_bounds();
                    if result.truncated
                        && let Some(raw) = raw_snapshot
                        && let Some(sid) = session_id
                        && let Some(path) =
                            crate::chat::tools::spill::spill_raw_output(sid, call_id, &raw)
                    {
                        result.output.push_str(
                            &crate::chat::tools::spill::format_raw_spilled_note(&path, raw.len()),
                        );
                    }
                    ToolExecutionResult::Process(Box::new(result))
                }
                Err(error) => process_failure(error),
            };
        // 交互失败（进程不存在/已过期）不改变本轮活动集合，但也清除指向它的活动项。
        if result.is_failure() && self.processes.snapshot(proc_session_id).is_none() {
            let mut turn = self.turn.lock().await;
            if turn.active_interaction == Some(proc_session_id) {
                turn.active_interaction = None;
            }
        }
        result
    }
}

impl ToolExecutor for AgentTools {
    async fn execute(&self, cwd: &Path, call: &ReadyToolCall) -> ToolExecutionResult {
        self.run(cwd, call, None, crate::chat::sandbox::SandboxOverride::None)
            .await
    }

    async fn execute_tracked(
        &self,
        cwd: &Path,
        call: &ReadyToolCall,
        ticket: &ToolCallTicket,
    ) -> ToolExecutionResult {
        self.run(
            cwd,
            call,
            Some(ticket),
            crate::chat::sandbox::SandboxOverride::None,
        )
        .await
    }

    async fn execute_tracked_sandboxed(
        &self,
        cwd: &Path,
        call: &ReadyToolCall,
        ticket: &ToolCallTicket,
        sandbox: crate::chat::sandbox::SandboxOverride,
    ) -> ToolExecutionResult {
        self.run(cwd, call, Some(ticket), sandbox).await
    }

    fn sandbox_plan(&self) -> Option<crate::chat::sandbox::SandboxPlan> {
        Some(self.sandbox_snapshot())
    }

    fn update_sandbox_plan(&self, plan: crate::chat::sandbox::SandboxPlan) {
        match self.sandbox.write() {
            Ok(mut guard) => *guard = plan,
            Err(poison) => {
                let mut guard = poison.into_inner();
                *guard = plan;
                drop(guard);
                self.sandbox.clear_poison();
            }
        }
    }

    async fn execute_mcp_cancellable(
        &self,
        _cwd: &Path,
        call: &ReadyToolCall,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> Option<ToolExecutionResult> {
        let result = if crate::mcp::is_mcp_tool(&call.name) {
            self.execute_mcp(call, cancel).await
        } else if call.name == crate::chat::tools::MCP_SEARCH_TOOL {
            self.execute_mcp_search(call)
        } else if call.name == crate::chat::tools::MCP_CALL_TOOL {
            self.execute_mcp_call_proxy(call, cancel).await
        } else if matches!(
            call.name.as_str(),
            "list_resources" | "list_resource_templates" | "read_resource"
        ) {
            self.execute_mcp_resource(call, cancel).await
        } else if call.name == crate::chat::tools::WEB_SEARCH_TOOL {
            crate::chat::tools::web_search::execute(
                &call.arguments_json,
                &self.exa_api_key,
                &self.tavily_api_key,
                cancel,
            )
            .await
        } else {
            return None;
        };
        if !call.name.is_empty() {
            let mut turn = self.turn.lock().await;
            turn.observe(&call.name, &result);
        }
        Some(result)
    }

    fn supports_image_input(&self) -> bool {
        self.supports_image_input
    }

    fn mcp_snapshot(&self) -> Option<&crate::mcp::McpToolSnapshot> {
        self.mcp.as_ref().map(|m| m.snapshot.as_ref())
    }
}

impl AgentTools {
    async fn run(
        &self,
        cwd: &Path,
        call: &ReadyToolCall,
        ticket: Option<&ToolCallTicket>,
        sandbox: crate::chat::sandbox::SandboxOverride,
    ) -> ToolExecutionResult {
        let result = match call.name.as_str() {
            "exec_command" | "write_stdin" => {
                self.execute_process(
                    cwd,
                    &call.name,
                    &call.arguments_json,
                    &call.call_id,
                    ticket.map(|t| t.session_id.as_str()),
                    &sandbox,
                )
                .await
            }
            name if crate::mcp::is_mcp_tool(name) => {
                // 无取消信号的测试入口：通道永不取消，由 manager 超时兜底。
                let (_tx, cancel) = tokio::sync::watch::channel(false);
                self.execute_mcp(call, cancel).await
            }
            name if name == crate::chat::tools::MCP_SEARCH_TOOL => self.execute_mcp_search(call),
            name if name == crate::chat::tools::MCP_CALL_TOOL => {
                let (_tx, cancel) = tokio::sync::watch::channel(false);
                self.execute_mcp_call_proxy(call, cancel).await
            }
            "list_resources" | "list_resource_templates" | "read_resource" => {
                let (_tx, cancel) = tokio::sync::watch::channel(false);
                self.execute_mcp_resource(call, cancel).await
            }
            name if name == crate::chat::tools::WEB_SEARCH_TOOL => {
                // 无取消信号的测试入口：通道永不取消，由单次引擎超时兜底。
                let (_tx, cancel) = tokio::sync::watch::channel(false);
                crate::chat::tools::web_search::execute(
                    &call.arguments_json,
                    &self.exa_api_key,
                    &self.tavily_api_key,
                    cancel,
                )
                .await
            }
            name if name == crate::chat::tools::INSPECT_COMMAND_TOOL => {
                crate::chat::tools::execute_inspect_command(cwd, &call.arguments_json).await
            }
            "update_todo" => {
                // 修订号先取号后校验：校验失败不消耗可观察的提交（顶层不落库）。
                let next = self
                    .plan_revision
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    .saturating_add(1);
                match build_plan_result(&call.arguments_json, next) {
                    Ok(snapshot) => ToolExecutionResult::Plan(snapshot),
                    Err(failure) => failure.into_result(Vec::new()),
                }
            }
            _ => self.execute_file(cwd, call, ticket).await,
        };
        if !call.name.is_empty() {
            let mut turn = self.turn.lock().await;
            turn.observe(&call.name, &result);
        }
        result
    }

    /// 执行延迟加载模式下的本地只读 `mcp_search` 工具（不触发网络/进程 IO）。
    fn execute_mcp_search(&self, call: &ReadyToolCall) -> ToolExecutionResult {
        use crate::chat::tools::{McpToolResult, ToolErrorCode, ToolFailure};
        let Some(mcp) = &self.mcp else {
            return ToolFailure::new(
                ToolErrorCode::McpError,
                "no MCP servers are connected in this session",
            )
            .into_result(Vec::new());
        };
        let parsed: serde_json::Value = match serde_json::from_str(&call.arguments_json) {
            Ok(v) => v,
            Err(err) => {
                return ToolFailure::new(
                    ToolErrorCode::InvalidArguments,
                    format!("invalid mcp_search arguments: {err}"),
                )
                .into_result(Vec::new());
            }
        };
        let query = parsed
            .get("query")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let server = parsed.get("server").and_then(serde_json::Value::as_str);
        let limit = parsed
            .get("limit")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(crate::mcp::search::DEFAULT_SEARCH_LIMIT);
        let search_res =
            crate::mcp::search::search_mcp_tools(&mcp.snapshot, query, server, false, limit);
        let text = crate::mcp::search::format_search_result_for_model(&search_res);
        ToolExecutionResult::Mcp(Box::new(McpToolResult {
            server: "mcp".to_string(),
            tool: crate::chat::tools::MCP_SEARCH_TOOL.to_string(),
            text,
            images: Vec::new(),
            images_omitted: 0,
            duration_ms: Some(0),
            truncated: false,
        }))
    }

    /// 执行延迟加载模式下的 `mcp_call` 代理工具：解析目标工具名并复用现有 `execute_mcp` 管线。
    async fn execute_mcp_call_proxy(
        &self,
        call: &ReadyToolCall,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> ToolExecutionResult {
        use crate::chat::tools::{ToolErrorCode, ToolFailure};
        let Some(mcp) = &self.mcp else {
            return ToolFailure::new(
                ToolErrorCode::McpError,
                "no MCP servers are connected in this session",
            )
            .into_result(Vec::new());
        };
        let parsed: serde_json::Value = match serde_json::from_str(&call.arguments_json) {
            Ok(v) => v,
            Err(err) => {
                return ToolFailure::new(
                    ToolErrorCode::InvalidArguments,
                    format!("invalid mcp_call arguments: {err}"),
                )
                .into_result(Vec::new());
            }
        };
        let Some(raw_tool) = parsed
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolFailure::new(
                ToolErrorCode::InvalidArguments,
                "mcp_call requires a non-empty string 'tool' field",
            )
            .into_result(Vec::new());
        };
        let Some(entry) = crate::mcp::search::resolve_mcp_call_target(&mcp.snapshot, raw_tool)
        else {
            return ToolFailure::new(
                ToolErrorCode::UnknownTool,
                format!(
                    "MCP tool '{raw_tool}' not found in active snapshot; call `mcp_search` to discover valid tool names."
                ),
            )
            .into_result(Vec::new());
        };
        let target_args = match parsed.get("arguments") {
            None | Some(serde_json::Value::Null) => "{}".to_string(),
            Some(obj @ serde_json::Value::Object(_)) => {
                serde_json::to_string(obj).unwrap_or_else(|_| "{}".to_string())
            }
            Some(_) => {
                return ToolFailure::new(
                    ToolErrorCode::InvalidArguments,
                    "mcp_call 'arguments' must be a JSON object",
                )
                .into_result(Vec::new());
            }
        };
        let proxied = ReadyToolCall {
            call_id: call.call_id.clone(),
            name: entry.qualified.clone(),
            arguments_json: target_args,
            ordinal: call.ordinal,
            provider_metadata_json: call.provider_metadata_json.clone(),
        };
        self.execute_mcp(&proxied, cancel).await
    }
}

/// 按当前会话模式与 `PlanModeConfig` 过滤执行本地只读 `mcp_search` 工具（不触发网络/进程 IO）。
pub(super) fn execute_mcp_search_for_context(
    context: &super::ModelContext,
    snapshot: &crate::mcp::McpToolSnapshot,
    call: &ReadyToolCall,
) -> ToolExecutionResult {
    use crate::chat::tools::{McpToolResult, ToolErrorCode, ToolFailure};
    let parsed: serde_json::Value = match serde_json::from_str(&call.arguments_json) {
        Ok(v) => v,
        Err(err) => {
            return ToolFailure::new(
                ToolErrorCode::InvalidArguments,
                format!("invalid mcp_search arguments: {err}"),
            )
            .into_result(Vec::new());
        }
    };
    let query = parsed
        .get("query")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let server = parsed.get("server").and_then(serde_json::Value::as_str);
    let limit = parsed
        .get("limit")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(crate::mcp::search::DEFAULT_SEARCH_LIMIT);

    let is_explorer = matches!(
        context.request.purpose,
        crate::chat::events::RequestPurpose::Subagent(role)
            if role.base() == crate::chat::agent::BaseRole::Explorer
    );
    let is_btw = matches!(
        context.request.purpose,
        crate::chat::events::RequestPurpose::Btw
    );
    let plan_cfg = context.plan_mode_config();
    let search_res = if is_explorer || is_btw {
        crate::mcp::search::search_mcp_tools_with_filter(
            snapshot,
            query,
            server,
            crate::chat::tools::is_mcp_tool_read_only,
            limit,
        )
    } else if context.work_mode.is_plan() {
        crate::mcp::search::search_mcp_tools_with_filter(
            snapshot,
            query,
            server,
            |entry| crate::chat::tools::is_mcp_tool_allowed_in_plan(entry, plan_cfg),
            limit,
        )
    } else {
        crate::mcp::search::search_mcp_tools(snapshot, query, server, false, limit)
    };
    let text = crate::mcp::search::format_search_result_for_model(&search_res);
    ToolExecutionResult::Mcp(Box::new(McpToolResult {
        server: "mcp".to_string(),
        tool: crate::chat::tools::MCP_SEARCH_TOOL.to_string(),
        text,
        images: Vec::new(),
        images_omitted: 0,
        duration_ms: Some(0),
        truncated: false,
    }))
}

/// MCP 结果 → 执行层结果。
fn mcp_outcome_result(
    server: String,
    tool: String,
    outcome: crate::mcp::McpCallOutcome,
    duration_ms: Option<u64>,
) -> ToolExecutionResult {
    use crate::chat::tools::{ArchivedImage, McpToolResult, ToolErrorCode, ToolFailure};
    use crate::mcp::McpFailureKind;
    match outcome {
        crate::mcp::McpCallOutcome::Success {
            text,
            images,
            images_omitted,
            truncated,
        } => ToolExecutionResult::Mcp(Box::new(McpToolResult {
            server,
            tool,
            text,
            images: images
                .into_iter()
                .map(|image| ArchivedImage {
                    path: image.path,
                    mime: image.mime,
                    width: image.width,
                    height: image.height,
                })
                .collect(),
            images_omitted,
            duration_ms,
            truncated,
        })),
        crate::mcp::McpCallOutcome::Failure { kind, text } => {
            let code = match kind {
                McpFailureKind::Timeout => ToolErrorCode::Timeout,
                McpFailureKind::InvalidArguments => ToolErrorCode::InvalidArguments,
                McpFailureKind::ToolMissing => ToolErrorCode::UnknownTool,
                McpFailureKind::AuthRequired
                | McpFailureKind::ToolError
                | McpFailureKind::Server => ToolErrorCode::McpError,
            };
            ToolFailure::new(code, text).into_result(Vec::new())
        }
        crate::mcp::McpCallOutcome::Cancelled => {
            ToolFailure::new(ToolErrorCode::Cancelled, "mcp call cancelled").into_result(Vec::new())
        }
    }
}

/// 计划快照的修订号（测试与事件层断言用）。
pub fn plan_snapshot_of(result: &ToolExecutionResult) -> Option<&PlanSnapshot> {
    match result {
        ToolExecutionResult::Plan(snapshot) => Some(snapshot),
        _ => None,
    }
}

#[cfg(test)]
mod tests;

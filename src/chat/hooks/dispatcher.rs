//! 并发同步 Hook 调度与有界异步 Hook 池。

use std::path::Path;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;

use super::command_runner::run_command;
use super::llm_runner::{
    HookLlmKind, HookLlmRequest, HookLlmRunner, HookModelTarget, run_llm_hook,
};
use super::matcher::{HookMatcher, tool_matcher_candidates};
use super::mcp_runner::{HookMcpExecutor, run_mcp_tool};
use super::output_spill::HookOutputSpiller;
use super::types::{
    AsyncHookCompletion, HandlerRunResult, HookContextPayload, HookExecutionMode, HookHandlerType,
    HookOutputEntry, HookOutputEntryKind, HookRunStatus, HookRunSummary, HookScope,
};
use crate::config::hooks::{DiscoveredHook, HookEventName, NormalizedHandlerSpec};

/// 后台异步 Hook 最大并发数。
pub const MAX_CONCURRENT_ASYNC_HOOKS: usize = 8;

/// 预编译了 matcher 的运行时 Hook 条目。
#[derive(Debug, Clone)]
pub struct ConfiguredRuntimeHandler {
    pub hook: DiscoveredHook,
    pub matcher: HookMatcher,
}

impl ConfiguredRuntimeHandler {
    /// 从已发现的配置条目构造；正则非法时回退失败警告并跳过（已在 discovery 校验）。
    pub fn from_discovered(hook: DiscoveredHook) -> Option<Self> {
        let matcher = HookMatcher::parse(hook.matcher.as_deref()).ok()?;
        Some(Self { hook, matcher })
    }

    pub fn handler_type(&self) -> HookHandlerType {
        match self.hook.spec {
            NormalizedHandlerSpec::Command { .. } => HookHandlerType::Command,
            NormalizedHandlerSpec::McpTool { .. } => HookHandlerType::McpTool,
            NormalizedHandlerSpec::Prompt { .. } => HookHandlerType::Prompt,
            NormalizedHandlerSpec::Agent { .. } => HookHandlerType::Agent,
        }
    }

    pub fn execution_mode(&self) -> HookExecutionMode {
        if self.hook.spec.is_async() {
            HookExecutionMode::Async
        } else {
            HookExecutionMode::Sync
        }
    }

    pub fn additional_context_limit(&self) -> Option<usize> {
        match self.hook.spec {
            NormalizedHandlerSpec::Command {
                additional_context_limit,
                ..
            }
            | NormalizedHandlerSpec::McpTool {
                additional_context_limit,
                ..
            } => additional_context_limit,
            NormalizedHandlerSpec::Prompt { .. } | NormalizedHandlerSpec::Agent { .. } => None,
        }
    }
}

/// 运行期回调：在同步 Hook 启动与完成时通知 UI / `lx-tui exec`。
#[derive(Default)]
pub struct HookRunCallbacks<'a> {
    pub on_started: Option<&'a mut (dyn FnMut(&HookRunSummary) + Send)>,
    pub on_completed: Option<&'a mut (dyn FnMut(&HookRunSummary) + Send)>,
}

impl<'a> HookRunCallbacks<'a> {
    pub fn emit_started(&mut self, summary: &HookRunSummary) {
        if let Some(cb) = self.on_started.as_deref_mut() {
            cb(summary);
        }
    }

    pub fn emit_completed(&mut self, summary: &HookRunSummary) {
        if let Some(cb) = self.on_completed.as_deref_mut() {
            cb(summary);
        }
    }
}

/// 单条 Hook 解析后的结构化输出（含稳定完成序）。
#[derive(Debug)]
pub struct ParsedHandler<T> {
    pub summary: HookRunSummary,
    pub data: T,
    pub completion_order: usize,
}

/// 异步 Hook 后台池（每会话/工作区共享）。
#[derive(Clone)]
pub struct AsyncHookPool {
    result_tx: mpsc::UnboundedSender<AsyncHookCompletion>,
    state: Arc<Mutex<AsyncPoolState>>,
}

struct AsyncPoolState {
    semaphore: Arc<Semaphore>,
    tasks: JoinSet<()>,
}

impl AsyncHookPool {
    pub fn new(result_tx: mpsc::UnboundedSender<AsyncHookCompletion>) -> Self {
        Self {
            result_tx,
            state: Arc::new(Mutex::new(AsyncPoolState {
                semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_ASYNC_HOOKS)),
                tasks: JoinSet::new(),
            })),
        }
    }

    pub fn spawn_task(&self, fut: impl std::future::Future<Output = ()> + Send + 'static) {
        if self.result_tx.is_closed() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.semaphore.is_closed() {
            return;
        }
        while state.tasks.try_join_next().is_some() {}
        let permit_sem = Arc::clone(&state.semaphore);
        state.tasks.spawn(async move {
            let Ok(_permit) = permit_sem.acquire_owned().await else {
                return;
            };
            fut.await;
        });
    }

    pub fn send_completion(&self, completion: AsyncHookCompletion) {
        let _ = self.result_tx.send(completion);
    }

    /// 强行取消全部后台异步 Hook 并回收任务。
    pub async fn shutdown(&self) {
        let mut tasks = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            state.semaphore.close();
            std::mem::take(&mut state.tasks)
        };
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

/// 按事件名和匹配候选选出唯一的 Hook 列表（即使多个别名命中也只入队一次）。
pub fn select_handlers(
    handlers: &[ConfiguredRuntimeHandler],
    event_name: HookEventName,
    matcher_input: Option<&str>,
    is_tool_event: bool,
) -> Vec<ConfiguredRuntimeHandler> {
    handlers
        .iter()
        .filter(|handler| handler.hook.event_name == event_name)
        .filter(|handler| {
            if !event_name.supports_matcher() {
                return true;
            }
            let Some(raw) = matcher_input else {
                return matches!(handler.matcher, HookMatcher::All);
            };
            if is_tool_event {
                let candidates = tool_matcher_candidates(raw);
                handler.matcher.matches_any(&candidates)
            } else {
                handler.matcher.matches(raw)
            }
        })
        .cloned()
        .collect()
}

/// 构造运行中摘要（用于启动通知）。
pub fn running_summary(handler: &ConfiguredRuntimeHandler, run_id: String) -> HookRunSummary {
    HookRunSummary {
        run_id,
        event_name: handler.hook.event_name,
        handler_type: handler.handler_type(),
        execution_mode: handler.execution_mode(),
        scope: HookScope::for_event(handler.hook.event_name),
        source: handler.hook.source,
        source_label: handler.hook.source.display_label().to_string(),
        display_order: handler.hook.display_order,
        status: HookRunStatus::Completed,
        status_message: handler.hook.status_message.clone(),
        duration_ms: 0,
        entries: Vec::new(),
        target_summary: handler_target_summary(&handler.hook.spec),
        trigger_detail: None,
        tool_call_id: None,
    }
}

fn handler_target_summary(spec: &NormalizedHandlerSpec) -> Option<String> {
    let text = match spec {
        NormalizedHandlerSpec::Command {
            command,
            command_windows,
            ..
        } => {
            let raw = if !command.trim().is_empty() {
                command.trim()
            } else {
                command_windows.as_deref().map(str::trim).unwrap_or("")
            };
            if raw.is_empty() {
                return None;
            }
            format!("$ {raw}")
        }
        NormalizedHandlerSpec::McpTool { server, tool, .. } => format!("mcp: {server}/{tool}"),
        NormalizedHandlerSpec::Prompt { prompt, .. } => {
            let trimmed = prompt.trim();
            if trimmed.is_empty() {
                return None;
            }
            format!("prompt: {trimmed}")
        }
        NormalizedHandlerSpec::Agent { prompt, .. } => {
            let trimmed = prompt.trim();
            if trimmed.is_empty() {
                return None;
            }
            format!("agent: {trimmed}")
        }
    };
    Some(text)
}

fn enrich_summary_context(
    summary: &mut HookRunSummary,
    handler: &ConfiguredRuntimeHandler,
    event_input: &Value,
) {
    if summary.target_summary.is_none() {
        summary.target_summary = handler_target_summary(&handler.hook.spec);
    }
    if summary.tool_call_id.is_none() {
        summary.tool_call_id = event_input
            .get("tool_use_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
    }
    if summary.trigger_detail.is_none() {
        let mut parts: Vec<String> = Vec::new();
        if let Some(tool) = event_input
            .get("tool_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("tool: {tool}"));
        } else if let Some(src) = event_input
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("source: {src}"));
        } else if let Some(trig) = event_input
            .get("trigger")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("trigger: {trig}"));
        } else if let Some(agent) = event_input
            .get("agent_type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("agent: {agent}"));
        } else if let Some(reason) = event_input
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("reason: {reason}"));
        }
        if let Some(matcher) = handler
            .hook
            .matcher
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty() && *m != "*")
        {
            parts.push(format!("matcher: {matcher}"));
        }
        if !parts.is_empty() {
            summary.trigger_detail = Some(parts.join(" · "));
        }
    }
}

/// 单个 handler 的运行上下文（支持跨任务 `Send + 'static`）。
#[derive(Clone)]
pub struct DispatchContext {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub cwd: std::path::PathBuf,
    pub default_model: Option<HookModelTarget>,
    pub spiller: HookOutputSpiller,
    pub mcp_executor: Option<Arc<dyn HookMcpExecutor>>,
    pub llm_runner: Arc<dyn HookLlmRunner>,
    pub async_pool: AsyncHookPool,
}

/// 执行单条 Hook（同步或异步后台任务共用的底层分发器）。
pub async fn execute_single_handler(
    ctx: &DispatchContext,
    handler: &ConfiguredRuntimeHandler,
    event_input: &Value,
    cancel: watch::Receiver<bool>,
) -> HandlerRunResult {
    let timeout_sec = handler.hook.timeout_sec;
    match &handler.hook.spec {
        NormalizedHandlerSpec::Command {
            command,
            command_windows,
            ..
        } => {
            let input_json = serde_json::to_string(event_input).unwrap_or_else(|_| "{}".into());
            run_command(
                command,
                command_windows.as_deref(),
                timeout_sec,
                &input_json,
                &ctx.cwd,
                cancel,
            )
            .await
        }
        NormalizedHandlerSpec::McpTool {
            server,
            tool,
            input,
            ..
        } => {
            run_mcp_tool(
                ctx.mcp_executor.as_deref(),
                server,
                tool,
                input,
                timeout_sec,
                event_input,
                cancel,
            )
            .await
        }
        NormalizedHandlerSpec::Prompt { prompt, model } => {
            let input_json = serde_json::to_string(event_input).unwrap_or_else(|_| "{}".into());
            run_llm_hook(
                Some(ctx.llm_runner.as_ref()),
                HookLlmRequest {
                    kind: HookLlmKind::Prompt,
                    prompt: prompt.clone(),
                    model_override: model.clone(),
                    timeout_sec,
                    cwd: ctx.cwd.clone(),
                    event_input_json: input_json,
                    default_model: ctx.default_model.clone(),
                },
                cancel,
            )
            .await
        }
        NormalizedHandlerSpec::Agent {
            prompt,
            model,
            max_steps,
        } => {
            let input_json = serde_json::to_string(event_input).unwrap_or_else(|_| "{}".into());
            run_llm_hook(
                Some(ctx.llm_runner.as_ref()),
                HookLlmRequest {
                    kind: HookLlmKind::Agent {
                        max_steps: *max_steps,
                    },
                    prompt: prompt.clone(),
                    model_override: model.clone(),
                    timeout_sec,
                    cwd: ctx.cwd.clone(),
                    event_input_json: input_json,
                    default_model: ctx.default_model.clone(),
                },
                cancel,
            )
            .await
        }
    }
}

/// 并发调度同步 Hook 并投递异步 Hook 到后台池。
pub async fn dispatch_handlers<T, F>(
    ctx: &DispatchContext,
    handlers: Vec<ConfiguredRuntimeHandler>,
    event_input: &Value,
    mut callbacks: HookRunCallbacks<'_>,
    cancel: watch::Receiver<bool>,
    parse: F,
) -> Vec<ParsedHandler<T>>
where
    T: Send + 'static,
    F: Fn(&ConfiguredRuntimeHandler, String, HandlerRunResult) -> ParsedHandler<T>
        + Copy
        + Send
        + Sync
        + 'static,
{
    let mut pending = FuturesUnordered::new();

    for (configured_order, handler) in handlers.into_iter().enumerate() {
        let run_id = crate::logging::new_request_id();
        if handler.execution_mode() == HookExecutionMode::Async {
            let pool = ctx.async_pool.clone();
            let ctx = ctx.clone();
            let input_owned = event_input.clone();
            pool.spawn_task(async move {
                let (_tx, async_cancel) = watch::channel(false);
                let result =
                    execute_single_handler(&ctx, &handler, &input_owned, async_cancel).await;
                let mut parsed = parse(&handler, run_id, result);
                enrich_summary_context(&mut parsed.summary, &handler, &input_owned);
                let mut kept = Vec::new();
                let mut warnings = Vec::new();
                let mut contexts = Vec::new();
                let limit = handler.additional_context_limit();
                for entry in std::mem::take(&mut parsed.summary.entries) {
                    match entry.kind {
                        HookOutputEntryKind::Context => {
                            let text = ctx.spiller.maybe_spill_with_limit(entry.text, limit).await;
                            contexts.push(HookContextPayload {
                                event_name: handler.hook.event_name,
                                text: text.clone(),
                            });
                            kept.push(HookOutputEntry {
                                kind: HookOutputEntryKind::Context,
                                text,
                            });
                        }
                        HookOutputEntryKind::Warning => warnings.push(entry),
                        HookOutputEntryKind::Error => kept.push(entry),
                        // 异步 Hook 不得在后台触发阻断/停止/反馈控制。
                        HookOutputEntryKind::Stop | HookOutputEntryKind::Feedback => {}
                    }
                }
                kept.extend(warnings);
                parsed.summary.entries = kept;
                if matches!(
                    parsed.summary.status,
                    HookRunStatus::Blocked | HookRunStatus::Stopped
                ) {
                    parsed.summary.status = HookRunStatus::Completed;
                }
                ctx.async_pool.send_completion(AsyncHookCompletion {
                    session_id: ctx.session_id.clone(),
                    turn_id: ctx.turn_id.clone(),
                    summary: parsed.summary,
                    contexts,
                });
            });
            continue;
        }

        let started_summary = running_summary(&handler, run_id.clone());
        callbacks.emit_started(&started_summary);

        let ctx_ref = ctx.clone();
        let input_ref = event_input.clone();
        let cancel_rx = cancel.clone();
        pending.push(async move {
            let result = execute_single_handler(&ctx_ref, &handler, &input_ref, cancel_rx).await;
            let mut parsed = parse(&handler, run_id, result);
            enrich_summary_context(&mut parsed.summary, &handler, &input_ref);
            (configured_order, parsed)
        });
    }

    let mut completed = Vec::new();
    let mut completion_order = 0usize;
    while let Some((configured_order, mut parsed)) = pending.next().await {
        parsed.completion_order = completion_order;
        completion_order += 1;
        callbacks.emit_completed(&parsed.summary);
        completed.push((configured_order, parsed));
    }

    completed.sort_by_key(|(configured_order, _)| *configured_order);
    completed.into_iter().map(|(_, parsed)| parsed).collect()
}

/// 构造通用失败摘要（供序列化失败等边缘场景复用）。
pub fn failed_summary(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    duration_ms: u64,
    message: String,
) -> HookRunSummary {
    let mut summary = running_summary(handler, run_id);
    summary.status = HookRunStatus::Failed;
    summary.duration_ms = duration_ms;
    summary.entries.push(HookOutputEntry {
        kind: HookOutputEntryKind::Error,
        text: message,
    });
    summary
}

/// 确保 `cwd` 是存在的路径占位（保留参数以供事件侧扩展）。
#[allow(dead_code)]
fn _cwd_exists(cwd: &Path) -> bool {
    cwd.exists()
}

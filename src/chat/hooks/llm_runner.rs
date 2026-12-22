//! `prompt` 与 `agent` 类型 Hook 执行器。
//!
//! - `prompt`：无工具单轮 LLM 判定，输出严格 JSON `{"ok": bool, "reason": "..."}`；
//! - `agent`：只读本地检查（`read` / `search` / `curr_time`），默认上限 10 步 / 60s，
//!   **内部固定禁用 Hook（递归深度 = 0）**。

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{oneshot, watch};

use super::types::{HandlerRunResult, LlmHookVerdict};
use crate::chat::agent::{AgentRole, ToolSurface};
use crate::chat::agent_loop::{
    AgentHost, AgentHostRequest, FileTools, HostError, ModelContext, TurnOutcome, run_agent_turn,
};
use crate::chat::client::{StreamLog, StreamOutcome, run_stream_with_log};
use crate::chat::events::{
    ChatDelta, ChatRequest, ChatTurn, ModelItem, PartKind, PromptCacheOptions, RequestPurpose,
    StopReason,
};
use crate::chat::sandbox::SandboxApprovalDecision;
use crate::chat::tools::builtin_tools;
use crate::db::chat::{ModelSnapshot, ToolCallTicket};

/// `prompt` 类型 Hook 专用英文系统提示词。
pub const PROMPT_HOOK_SYSTEM_PROMPT: &str = "\
You are the `lx` lifecycle hook evaluator. You have NO tools.
Evaluate the user's hook instruction against the provided JSON hook event payload.
Respond with ONLY a single JSON object matching:
{\"ok\": true} or {\"ok\": false, \"reason\": \"concise explanation\"}
Do not wrap the JSON in markdown code fences or add extra prose.";

/// `agent` 类型 Hook 专用英文系统提示词。
pub const AGENT_HOOK_SYSTEM_PROMPT: &str = "\
You are a read-only `lx` hook reviewer. You may inspect workspace files using `read`, `search`, and `curr_time` only.
Do not attempt to modify files or run commands. Stay within your step budget.
When you finish your inspection, respond with ONLY a single JSON object matching:
{\"ok\": true} or {\"ok\": false, \"reason\": \"concise explanation\"}
Do not wrap the JSON in markdown code fences or add extra prose.";

/// 模型解析回调所需的请求目标（隔离 `app` 层依赖）。
#[derive(Debug, Clone)]
pub struct HookModelTarget {
    pub model: ModelSnapshot,
    pub transport_kind: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub variant_params: Option<Value>,
    pub idle_timeout: Duration,
}

/// LLM Hook 运行种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookLlmKind {
    Prompt,
    Agent { max_steps: usize },
}

/// 传入 [`HookLlmRunner`] 的一次执行请求。
#[derive(Debug, Clone)]
pub struct HookLlmRequest {
    pub kind: HookLlmKind,
    pub prompt: String,
    pub model_override: Option<String>,
    pub timeout_sec: u64,
    pub cwd: PathBuf,
    pub event_input_json: String,
    pub default_model: Option<HookModelTarget>,
}

/// LLM Hook 执行抽象（生产接真实模型客户端，测试可注入桩）。
pub trait HookLlmRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        request: HookLlmRequest,
        cancel: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<LlmHookVerdict, String>> + Send + 'a>>;
}

/// 按 `"provider/model"` 解析模型配置的回调类型。
pub type HookModelResolver = Arc<dyn Fn(&str) -> Option<HookModelTarget> + Send + Sync>;

/// 生产默认 LLM Hook 执行器。
#[derive(Clone, Default)]
pub struct DefaultHookLlmRunner {
    resolver: Option<HookModelResolver>,
}

impl DefaultHookLlmRunner {
    /// 构造支持 `model` 覆盖解析的默认执行器。
    pub fn new(resolver: Option<HookModelResolver>) -> Self {
        Self { resolver }
    }

    fn resolve_target(&self, request: &HookLlmRequest) -> Result<HookModelTarget, String> {
        if let Some(spec) = request
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            return self
                .resolver
                .as_ref()
                .and_then(|resolve| resolve(spec))
                .ok_or_else(|| format!("hook model '{spec}' was not found"));
        }
        request
            .default_model
            .clone()
            .ok_or_else(|| "no active session model available for LLM hook".to_string())
    }
}

impl HookLlmRunner for DefaultHookLlmRunner {
    fn run<'a>(
        &'a self,
        request: HookLlmRequest,
        cancel: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<LlmHookVerdict, String>> + Send + 'a>> {
        Box::pin(async move {
            let target = self.resolve_target(&request)?;
            let timeout_budget = Duration::from_secs(request.timeout_sec.max(1));
            match request.kind {
                HookLlmKind::Prompt => {
                    let target_for_stream = target.clone();
                    run_prompt_with_stream(
                        &request,
                        &target,
                        timeout_budget,
                        cancel,
                        move |req, step_cancel| async move {
                            run_stream_with_log(
                                &target_for_stream.transport_kind,
                                &target_for_stream.base_url,
                                target_for_stream.api_key.as_deref(),
                                target_for_stream.idle_timeout,
                                req,
                                &StreamLog {
                                    kind: "hook_prompt",
                                    ..StreamLog::default()
                                },
                                step_cancel,
                                |_| {},
                            )
                            .await
                        },
                    )
                    .await
                }
                HookLlmKind::Agent { max_steps } => {
                    let target_for_stream = target.clone();
                    run_agent_with_stream(
                        &request,
                        &target,
                        max_steps,
                        timeout_budget,
                        cancel,
                        move |req, step_cancel| {
                            let target = target_for_stream.clone();
                            async move {
                                run_stream_with_log(
                                    &target.transport_kind,
                                    &target.base_url,
                                    target.api_key.as_deref(),
                                    target.idle_timeout,
                                    req,
                                    &StreamLog {
                                        kind: "hook_agent",
                                        ..StreamLog::default()
                                    },
                                    step_cancel,
                                    |_| {},
                                )
                                .await
                            }
                        },
                    )
                    .await
                }
            }
        })
    }
}

/// 用可注入的流函数执行 `prompt` Hook（便于无网络单测）。
pub async fn run_prompt_with_stream<S, F>(
    request: &HookLlmRequest,
    target: &HookModelTarget,
    timeout_budget: Duration,
    cancel: watch::Receiver<bool>,
    stream_one: S,
) -> Result<LlmHookVerdict, String>
where
    S: FnOnce(ChatRequest, watch::Receiver<bool>) -> F,
    F: Future<Output = StreamOutcome>,
{
    let user_text = format_hook_user_message(&request.prompt, &request.event_input_json);
    let chat_req = ChatRequest {
        turns: vec![ChatTurn {
            role: "user".into(),
            text: user_text.clone(),
            reasoning_metadata: None,
        }],
        items: vec![ModelItem::UserText(user_text)],
        model: target.model.clone(),
        variant_params: target.variant_params.clone(),
        purpose: RequestPurpose::Report,
        system_prompt: Some(PROMPT_HOOK_SYSTEM_PROMPT.to_string()),
        tools: Arc::new(Vec::new()),
        cache: PromptCacheOptions::default(),
    };
    let outcome = tokio::time::timeout(timeout_budget, stream_one(chat_req, cancel))
        .await
        .map_err(|_| format!("hook timed out after {}s", request.timeout_sec))?;
    match outcome.stop {
        StopReason::Complete => {}
        StopReason::Cancelled => return Err("hook cancelled".to_string()),
        StopReason::Failed { code } => return Err(format!("hook model failed: {code}")),
    }
    let text = collect_assistant_text(&outcome.deltas);
    parse_llm_hook_verdict(&text)
}

/// 用可注入的流函数执行只读 `agent` Hook（强制 `Explorer` + `max_steps` + 零递归）。
pub async fn run_agent_with_stream<S, F>(
    request: &HookLlmRequest,
    target: &HookModelTarget,
    max_steps: usize,
    timeout_budget: Duration,
    mut parent_cancel: watch::Receiver<bool>,
    stream_one: S,
) -> Result<LlmHookVerdict, String>
where
    S: Fn(ChatRequest, watch::Receiver<bool>) -> F + Send + Sync,
    F: Future<Output = StreamOutcome> + Send,
{
    let user_text = format_hook_user_message(&request.prompt, &request.event_input_json);
    // 只读本地文件/搜索/时间工具，不暴露写文件、shell、web_search 与 spawn_agent。
    let tools = Arc::new(builtin_tools(ToolSurface::Btw));
    let chat_req = ChatRequest {
        turns: vec![ChatTurn {
            role: "user".into(),
            text: user_text.clone(),
            reasoning_metadata: None,
        }],
        items: vec![ModelItem::UserText(user_text)],
        model: target.model.clone(),
        variant_params: target.variant_params.clone(),
        purpose: RequestPurpose::Subagent(AgentRole::Explorer),
        system_prompt: Some(AGENT_HOOK_SYSTEM_PROMPT.to_string()),
        tools,
        cache: PromptCacheOptions::default(),
    };
    let context = ModelContext::new(chat_req, &request.cwd).with_subagent_depth(1, 1);

    let (local_cancel_tx, local_cancel_rx) = watch::channel(*parent_cancel.borrow());
    let cancel_forward = tokio::spawn(async move {
        while parent_cancel.changed().await.is_ok() {
            if *parent_cancel.borrow_and_update() {
                let _ = local_cancel_tx.send(true);
                break;
            }
        }
    });

    let steps = Arc::new(AtomicUsize::new(0));
    let step_limit_hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let last_text = Arc::new(std::sync::Mutex::new(String::new()));

    let turn_fut = run_agent_turn(
        context,
        NoopHookAgentHost,
        FileTools,
        |req, step_cancel| {
            let current_step = steps.fetch_add(1, Ordering::AcqRel) + 1;
            let step_limit_hit = Arc::clone(&step_limit_hit);
            let last_text = Arc::clone(&last_text);
            let fut = stream_one(req, step_cancel);
            async move {
                if current_step > max_steps.max(1) {
                    step_limit_hit.store(true, Ordering::Release);
                    return StreamOutcome {
                        deltas: Vec::new(),
                        stop: StopReason::Cancelled,
                        metrics: Default::default(),
                    };
                }
                let outcome = fut.await;
                let step_text = collect_assistant_text(&outcome.deltas);
                if !step_text.trim().is_empty()
                    && let Ok(mut guard) = last_text.lock()
                {
                    *guard = step_text;
                }
                outcome
            }
        },
        local_cancel_rx,
    );

    let summary = tokio::time::timeout(timeout_budget, turn_fut).await;
    cancel_forward.abort();

    let summary = summary.map_err(|_| format!("hook timed out after {}s", request.timeout_sec))?;
    if step_limit_hit.load(Ordering::Acquire) {
        return Err(format!("agent hook exceeded maxSteps ({max_steps})"));
    }
    match summary.outcome {
        TurnOutcome::Complete => {}
        TurnOutcome::Interrupted => return Err("hook cancelled".to_string()),
        TurnOutcome::Failed { code } => return Err(format!("hook agent failed: {code}")),
    }
    let final_text = last_text
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    parse_llm_hook_verdict(&final_text)
}

/// 统一执行一次 `prompt` 或 `agent` Hook，并将结果折算为 [`HandlerRunResult`]。
pub async fn run_llm_hook(
    runner: Option<&dyn HookLlmRunner>,
    request: HookLlmRequest,
    cancel: watch::Receiver<bool>,
) -> HandlerRunResult {
    let started = Instant::now();
    if *cancel.borrow() {
        return HandlerRunResult {
            duration_ms: 0,
            error: Some("hook cancelled".to_string()),
            ..HandlerRunResult::default()
        };
    }
    let Some(runner) = runner else {
        return HandlerRunResult {
            duration_ms: elapsed_ms(started),
            error: Some("LLM hook runner is unavailable".to_string()),
            ..HandlerRunResult::default()
        };
    };
    match runner.run(request, cancel).await {
        Ok(verdict) => HandlerRunResult {
            duration_ms: elapsed_ms(started),
            exit_code: Some(0),
            llm_verdict: Some(verdict),
            ..HandlerRunResult::default()
        },
        Err(error) => HandlerRunResult {
            duration_ms: elapsed_ms(started),
            error: Some(error),
            ..HandlerRunResult::default()
        },
    }
}

/// 解析 LLM 返回的 JSON 判定（容忍首尾空白或单一 ```json ... ``` 围栏）。
pub fn parse_llm_hook_verdict(raw: &str) -> Result<LlmHookVerdict, String> {
    let stripped = strip_optional_code_fence(raw.trim());
    serde_json::from_str::<LlmHookVerdict>(stripped)
        .map_err(|err| format!("LLM hook returned invalid verdict JSON: {err}"))
}

fn strip_optional_code_fence(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    let rest = rest
        .strip_prefix("json")
        .or_else(|| rest.strip_prefix("JSON"))
        .unwrap_or(rest);
    let rest = rest.trim_start_matches(['\r', '\n']);
    let Some(body) = rest.strip_suffix("```") else {
        return text;
    };
    body.trim()
}

fn format_hook_user_message(instruction: &str, event_input_json: &str) -> String {
    format!("Hook instruction:\n{instruction}\n\nHook event JSON payload:\n{event_input_json}")
}

fn collect_assistant_text(deltas: &[ChatDelta]) -> String {
    let mut out = String::new();
    for delta in deltas {
        if let ChatDelta::Part(part) = delta
            && part.kind == PartKind::Text
        {
            out.push_str(&part.text);
        }
    }
    out
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// `agent` Hook 内部专用空宿主：零 DB 写入、零沙箱弹窗、**零 Hook 递归**。
struct NoopHookAgentHost;

impl AgentHost for NoopHookAgentHost {
    fn send(&mut self, request: AgentHostRequest) {
        match request {
            AgentHostRequest::BeginTool { call, reply } => {
                let _ = reply.send(Ok(ToolCallTicket {
                    session_id: "hook-agent".to_string(),
                    message_id: "hook-agent-msg".to_string(),
                    call_id: call.call_id,
                    position: call.ordinal as i64,
                    started_at_ms: 0,
                }));
            }
            AgentHostRequest::FinishTool { reply, .. } => {
                let _ = reply.send(Ok(()));
            }
            AgentHostRequest::ApproveSandbox { reply, .. } => {
                let _ = reply.send(Ok(SandboxApprovalDecision::Denied));
            }
            AgentHostRequest::AskUser { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::AskUserAsync { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::EnterPlan { reply, .. } => {
                let _ = reply.send(Ok(crate::chat::agent_loop::EnterPlanOutcome::Blocked {
                    reason: "hooks cannot change work mode".into(),
                }));
            }
            AgentHostRequest::RequestBuild { reply, .. } => {
                let _ = reply.send(Ok(crate::chat::agent_loop::RequestBuildOutcome::Rejected {
                    reason: "hooks cannot request build approval".into(),
                }));
            }
            AgentHostRequest::UserShellUpdates { reply }
            | AgentHostRequest::RuntimeStateUpdates { reply } => {
                let _ = reply.send(Vec::new());
            }
            AgentHostRequest::SteerInputs { reply, .. } => {
                let _ = reply.send(Ok(Vec::new()));
            }
            AgentHostRequest::HasPendingSteers { reply } => {
                let _ = reply.send(false);
            }
            AgentHostRequest::Subagent { reply, .. } => {
                let _ = reply.send(Err(HostError::Failed {
                    code: "subagent_disabled_in_hook".to_string(),
                }));
            }
            AgentHostRequest::HybridAgent { reply, .. } => {
                let _ = reply.send(Err(HostError::Failed {
                    code: "hybrid_disabled_in_hook".to_string(),
                }));
            }
            AgentHostRequest::RunHook { reply, .. } => {
                let _ = reply.send(crate::chat::hooks::HookDispatchResponse::default());
            }
            AgentHostRequest::DrainAsyncHooks { reply } => {
                let _ = reply.send(Vec::new());
            }
            crate::chat::agent_loop::AgentHostRequest::ChangeDirectory { reply, .. } => {
                let _ = reply.send(Err(crate::chat::agent_loop::HostError::Cancelled));
            }
        }
    }
}

/// 供 `spawn_agent` / 测试确认无额外嵌套的 `oneshot` 占位引用。
#[allow(dead_code)]
fn _assert_oneshot_imported(_: oneshot::Sender<()>) {}

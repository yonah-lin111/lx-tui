//! 流式聊天请求执行：reqwest 客户端、超时、取消与事件回流。
//!
//! 网络在独立 Tokio 任务运行；输出经 channel 送回事件循环。
//! 取消通过 `CancellationToken` 触发；超时包括连接超时与流空闲超时
//! （活动流不受固定总时长误杀）。Key 只出现在请求 header/URL，
//! 不进入错误消息与日志。

use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};

use crate::logging::{PayloadCapture, PayloadMeta, PayloadRequest};

use super::events::{
    ChatDelta, ChatRequest, MAX_FRAME_BYTES, MAX_TOTAL_TEXT_BYTES, PartKind, StopReason,
    StreamStepMetrics,
};
use super::sse::{SseFrame, SseParser};
use super::transport::tools::{TOOLS_UNSUPPORTED_CODE, is_tools_unsupported_status};
use super::transport::{self, TransportRequest};

mod headers;
pub(crate) mod retry;
pub(crate) use retry::is_reliable_context_overflow_code;

/// 有界流式确认通道：transport/client 在协议确认单帧后将已校验的工具调用批量交接给调度器。
pub type ConfirmedToolSender = tokio::sync::mpsc::Sender<Vec<transport::ConfirmedToolCall>>;

/// 一次流式请求的最终结果（恰好一个终态）。
#[derive(Debug, Clone, PartialEq)]
pub struct StreamOutcome {
    /// 全部增量（含终态事件）。
    pub deltas: Vec<ChatDelta>,
    /// 最终结束原因（Cancelled / Failed / Complete）。
    pub stop: StopReason,
    /// 最后一次尝试的纯生成耗时指标；测试桩可用默认值。
    pub metrics: StreamStepMetrics,
}

/// 等待「取消」信号；**发送端全部被丢弃不算取消**。
///
/// `watch::Receiver::changed()` 在发送端被丢弃时返回 `Err`。取消是「有人明确要求停止」，
/// 不是「没人再持有取消柄」——把 `Err` 当取消会让一个根本没人取消的请求自己中止
/// （`/compact` 摘要请求曾因此必然失败并报 `summary request failed: cancelled`）。
/// 这里只在**收到 `true`** 时返回；发送端消失后永久等待（请求按自身超时/EOF 收尾）。
async fn wait_cancel(cancel: &mut watch::Receiver<bool>) {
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

/// 不可取消请求的取消通道。
///
/// **两个返回值必须一起活到请求结束**：`watch::Sender` 一旦被丢弃，
/// `watch::Receiver::changed()` 会立刻返回 `Err`，而 [`run_stream`] 的 `select!` 把它
/// 当成用户取消——`/compact` 的摘要请求曾因此必然失败并报
/// `summary request failed: cancelled`。这里把「需要同时持有」写进签名与命名，
/// 避免调用方写成 `watch::channel(false).1`。
pub fn uncancellable() -> (watch::Sender<bool>, watch::Receiver<bool>) {
    watch::channel(false)
}

/// 账本落库成功后的实例级轻量通知回调（仅传已入账会话 ID，绝不序列化到请求或日志）。
#[derive(Clone)]
pub struct UsageCommittedNotifier(std::sync::Arc<dyn Fn(&str) + Send + Sync>);

impl UsageCommittedNotifier {
    pub fn new<F>(f: F) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        Self(std::sync::Arc::new(f))
    }

    pub fn notify(&self, session_id: &str) {
        (self.0)(session_id);
    }
}

impl std::fmt::Debug for UsageCommittedNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UsageCommittedNotifier(..)")
    }
}

/// 网络流的关联快照；由调用点构造，供日志与 payload 使用。
#[derive(Debug, Clone)]
pub struct StreamLog {
    pub kind: &'static str,
    pub pane: Option<u32>,
    pub session_id: Option<String>,
    pub turn_index: Option<i64>,
    pub generation: Option<u64>,
    pub agent_id: Option<String>,
    pub parent_session: Option<String>,
    /// 单次模型请求 usage 成功写入 `usage_log` 后触发的通知回调。
    pub on_usage_committed: Option<UsageCommittedNotifier>,
}

impl Default for StreamLog {
    fn default() -> Self {
        Self {
            kind: "unknown",
            pane: None,
            session_id: None,
            turn_index: None,
            generation: None,
            agent_id: None,
            parent_session: None,
            on_usage_committed: None,
        }
    }
}

impl StreamLog {
    fn payload_meta(&self) -> PayloadMeta {
        PayloadMeta {
            kind: self.kind,
            pane: self.pane,
            session_id: self.session_id.clone(),
            turn_index: self.turn_index,
            generation: self.generation,
            agent_id: self.agent_id.clone(),
            parent_session: self.parent_session.clone(),
        }
    }

    fn session_str(&self) -> &str {
        self.session_id.as_deref().unwrap_or("-")
    }

    fn agent_str(&self) -> &str {
        self.agent_id.as_deref().unwrap_or("-")
    }

    fn parent_str(&self) -> &str {
        self.parent_session.as_deref().unwrap_or("-")
    }
}

/// 连接超时。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 非 2xx 错误体读取短超时，避免 5xx 挂住错误体空等 300s。
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(10);
/// TCP Keep-Alive 探测间隔，避免长思考静默期被 NAT / 代理回收连接。
const TCP_KEEPALIVE: Duration = Duration::from_secs(30);
/// 连接池空闲连接淘汰时长。
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// 进程级共享 HTTP 客户端：跨正常请求复用连接池与 TLS 会话，启用 TCP keepalive。
fn shared_http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| build_http_client(true))
        .as_ref()
        .map_err(Clone::clone)
}

/// 构造 HTTP 客户端；`pooled = false` 时禁用空闲连接池，避免复用到半断开连接。
fn build_http_client(pooled: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(Some(TCP_KEEPALIVE))
        .pool_idle_timeout(Some(POOL_IDLE_TIMEOUT))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(headers::CLIENT_USER_AGENT);
    if !pooled {
        builder = builder.pool_max_idle_per_host(0);
    }
    builder
        .build()
        .map_err(|error| format!("client build failed: {error}"))
}

/// 生成退避抖动种子（仅用于打散并发重试，无需密码学随机）。
fn backoff_seed(attempt: u32) -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    nanos ^ u64::from(attempt).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// 执行一次流式请求。
///
/// `cancel` 收到 `true`（或以 `true` 创建）时请求立即中止，已收 partial 保留在返回值中。
/// **发送端全部被丢弃不算取消**：那种情况按请求自身超时/EOF 收尾（见 [`wait_cancel`]）。
/// 事件层按 request key 过滤过期结果；本函数不触碰应用状态。
/// 每个新产出的增量批经 `on_delta` 即时回调（打字机效果：内容随网络分块实时到达），
/// 同时仍完整累计在返回值里供终态/usage 使用。
/// 仅在**尚未产出任何内容、也没有任何工具输入事件**时重试（最多 5 次、超时最多 3 次，
/// 常规 200ms→10s、断连 2s→30s，对齐 Codex）。一旦本响应出现过 `ToolInputStarted/Delta/Ended`，
/// 说明模型已经规划了文件操作，重试可能造成重复副作用：该响应绝不重试。
/// 半截流同样不重试，避免重复内容。
pub async fn run_stream(
    transport_kind: &str,
    base_url: &str,
    api_key: Option<&str>,
    idle_timeout: Duration,
    request: ChatRequest,
    cancel: watch::Receiver<bool>,
    on_delta: impl FnMut(&[ChatDelta]),
) -> StreamOutcome {
    run_stream_with_log(
        transport_kind,
        base_url,
        api_key,
        idle_timeout,
        request,
        &StreamLog::default(),
        cancel,
        on_delta,
    )
    .await
}

/// 与 [`run_stream`] 相同，但带上会话/轮次关联字段用于日志与 payload。
#[allow(clippy::too_many_arguments)]
pub async fn run_stream_with_log(
    transport_kind: &str,
    base_url: &str,
    api_key: Option<&str>,
    idle_timeout: Duration,
    request: ChatRequest,
    log: &StreamLog,
    cancel: watch::Receiver<bool>,
    on_delta: impl FnMut(&[ChatDelta]),
) -> StreamOutcome {
    run_stream_with_log_and_confirm(
        transport_kind,
        base_url,
        api_key,
        idle_timeout,
        request,
        log,
        cancel,
        None,
        on_delta,
    )
    .await
}

/// 与 [`run_stream_with_log`] 相同，并允许接入有界流式工具确认通道（`confirm_tx`）。
///
/// 无工具请求（`!built.tools_requested` 或 `CompactSummary`）绝不向 `confirm_tx` 投递任何调用。
#[allow(clippy::too_many_arguments)]
pub async fn run_stream_with_log_and_confirm(
    transport_kind: &str,
    base_url: &str,
    api_key: Option<&str>,
    idle_timeout: Duration,
    request: ChatRequest,
    log: &StreamLog,
    mut cancel: watch::Receiver<bool>,
    confirm_tx: Option<ConfirmedToolSender>,
    mut on_delta: impl FnMut(&[ChatDelta]),
) -> StreamOutcome {
    let request_id = crate::logging::new_request_id();
    let started = Instant::now();
    let mut built = match transport::build_request(transport_kind, base_url, api_key, &request) {
        Ok(built) => built,
        Err(code) => {
            tracing::warn!(
                target: "lx::agent::request",
                request_id = %request_id,
                kind = log.kind,
                pane = log.pane,
                session = %log.session_str(),
                turn = log.turn_index,
                generation = log.generation,
                agent_id = %log.agent_str(),
                parent_session = %log.parent_str(),
                transport = transport_kind,
                provider = %request.model.provider,
                model = %request.model.model,
                code = %code,
                "agent request build failed"
            );
            let stop = StopReason::Failed { code };
            return StreamOutcome {
                deltas: vec![ChatDelta::Finished {
                    reason: stop.clone(),
                }],
                stop,
                metrics: StreamStepMetrics::default(),
            };
        }
    };
    headers::apply_provider_headers(
        &mut built,
        &request.model.provider,
        base_url,
        log,
        &request_id,
    );
    let cache_ctx = crate::chat::cache_diag::observe_request(log, &request);
    tracing::info!(
        target: "lx::agent::request",
        request_id = %request_id,
        kind = log.kind,
        pane = log.pane,
        session = %log.session_str(),
        turn = log.turn_index,
        generation = log.generation,
        agent_id = %log.agent_str(),
        parent_session = %log.parent_str(),
        transport = transport_kind,
        provider = %request.model.provider,
        model = %request.model.model,
        variant = ?request.model.variant,
        purpose = ?request.purpose,
        turns = request.turns.len(),
        items = request.items.len(),
        tools = request.tools.len(),
        body_bytes = built.body.len(),
        system_bytes = request.system_prompt.as_ref().map_or(0, String::len),
        url = %crate::logging::url_origin_and_path(&built.url),
        "agent request built"
    );
    let effective_confirm_tx = if built.tools_requested
        && request.purpose != crate::chat::events::RequestPurpose::CompactSummary
    {
        confirm_tx
    } else {
        None
    };
    let mut deltas = Vec::new();
    let mut attempt = 0u32;
    let mut timeout_retries = 0u32;
    let mut force_fresh_client = false;
    let mut metrics = StreamStepMetrics::default();
    let stop = loop {
        if *cancel.borrow() {
            if attempt > 0 {
                metrics = StreamStepMetrics::default();
            }
            break StopReason::Cancelled;
        }
        let attempt_started = Instant::now();
        let mut attempt_deltas = Vec::new();
        let (reason, attempt_metrics, meta) = stream_once(
            &built,
            transport_kind,
            idle_timeout,
            force_fresh_client,
            &mut cancel,
            effective_confirm_tx.as_ref(),
            &mut attempt_deltas,
            &mut on_delta,
            &request_id,
            log,
            attempt,
            attempt_started,
        )
        .await;
        metrics = attempt_metrics;
        tracing::debug!(
            target: "lx::agent::request",
            request_id = %request_id,
            session = %log.session_str(),
            attempt,
            reason = reason.as_str(),
            attempt_deltas = attempt_deltas.len(),
            elapsed_ms = attempt_started.elapsed().as_millis() as u64,
            "agent request attempt finished"
        );
        // 只在“本响应零真实输出、零工具输入”时重试：已有 partial 说明请求已被接受，
        // 重试会导致重复内容；已出现工具输入说明可能有文件副作用，绝不重试。
        let retryable = !*cancel.borrow()
            && retry::should_retry_attempt_for_purpose(
                &attempt_deltas,
                &reason,
                &meta,
                attempt,
                timeout_retries,
                request.purpose,
            );
        if !retryable {
            deltas = attempt_deltas;
            break reason;
        }
        let StopReason::Failed { code } = reason else {
            deltas = attempt_deltas;
            break reason;
        };
        if retry::is_timeout_code(&code) {
            timeout_retries += 1;
        }
        attempt += 1;
        force_fresh_client = retry::needs_fresh_client(&code);
        let backoff =
            retry::compute_retry_delay(attempt, &code, meta.retry_after, backoff_seed(attempt));
        let max_attempts = retry::effective_max_attempts(&code, attempt, timeout_retries);
        tracing::warn!(
            target: "lx::agent::request",
            request_id = %request_id,
            session = %log.session_str(),
            attempt,
            timeout_retries,
            force_fresh_client,
            reason = %code,
            backoff_ms = backoff.as_millis() as u64,
            retry_after_ms = meta.retry_after.map(|d| d.as_millis() as u64),
            "agent request retrying"
        );
        on_delta(&[ChatDelta::Retrying {
            attempt,
            max_attempts,
            code,
            delay_ms: backoff.as_millis() as u64,
        }]);
        let deadline = tokio::time::Instant::now() + backoff;
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {}
            _ = wait_cancel(&mut cancel) => {
                tracing::debug!(
                    target: "lx::agent::request",
                    request_id = %request_id,
                    session = %log.session_str(),
                    stage = "backoff",
                    "agent request cancelled"
                );
                metrics = StreamStepMetrics::default();
                break StopReason::Cancelled;
            }
        }
    };
    // 保证 deltas 恰好含一个终态（stream_once 中途路径可能尚未追加）。
    if !deltas
        .iter()
        .any(|delta| matches!(delta, ChatDelta::Finished { .. }))
    {
        deltas.push(ChatDelta::Finished {
            reason: stop.clone(),
        });
    }
    let elapsed_ms = started.elapsed().as_millis();
    tracing::info!(
        target: "lx::agent::request",
        request_id = %request_id,
        kind = log.kind,
        pane = log.pane,
        session = %log.session_str(),
        turn = log.turn_index,
        generation = log.generation,
        agent_id = %log.agent_str(),
        parent_session = %log.parent_str(),
        attempts = attempt + 1,
        reason = stop.as_str(),
        deltas = deltas.len(),
        elapsed_ms = elapsed_ms as u64,
        "agent request finished"
    );
    let step_cost = crate::chat::usage_recorder::record_stream_finish(
        log,
        &request,
        Some(base_url),
        &deltas,
        &stop,
        metrics.request_ms,
    );
    crate::chat::cache_diag::observe_response_usage(cache_ctx, &deltas, step_cost);
    if let Some(cost) = step_cost.filter(|c| c.is_finite() && *c > 0.0) {
        on_delta(&[ChatDelta::StepCost(cost)]);
    }
    StreamOutcome {
        deltas,
        stop,
        metrics,
    }
}

/// 把 HTTP 失败归类成稳定错误码。
///
/// 本轮请求带了 `tools` 且状态码属于能力类 4xx/501 时，错误码前缀明确为
/// [`TOOLS_UNSUPPORTED_CODE`]（“该接口不支持工具调用”），**不**静默移除 tools 重试；
/// 认证/限流/超时仍按 `http <status>` 原样上报，保留既有重试与诊断语义。
fn http_error_code(status: u16, detail: Option<&str>, tools_requested: bool) -> String {
    let base = if tools_requested && is_tools_unsupported_status(status) {
        format!("{TOOLS_UNSUPPORTED_CODE} · http {status}")
    } else {
        format!("http {status}")
    };
    match detail {
        Some(detail) => format!("{base} · {detail}"),
        None => base,
    }
}

/// 测试用：暴露 HTTP 错误归类函数（保持 `http_error_code` 私有 + 可断言）。
#[cfg(test)]
pub(crate) fn http_error_code_for_tests(status: u16, detail: Option<&str>, tools: bool) -> String {
    http_error_code(status, detail, tools)
}

/// 把 HTTP 错误体裁剪成一行、单行、限长的可读说明（脱敏后进入 UI/DB）。
fn sanitize_error_detail(body: &str) -> String {
    crate::logging::sanitize_text(body, 160)
}

/// 单次尝试执行流：返回结束原因（已收 partial 在 `deltas`）。
///
/// 每次解析出新增量后立即把**新增切片**交给 `on_delta`（打字机效果），
/// 同时累计进 `deltas` 供终态与 usage 使用。
// 参数承载请求、取消、增量与日志上下文，拆结构体反而掩盖执行顺序。
#[allow(clippy::too_many_arguments)]
async fn stream_once(
    built: &TransportRequest,
    transport_kind: &str,
    idle_timeout: Duration,
    force_fresh_client: bool,
    cancel: &mut watch::Receiver<bool>,
    confirm_tx: Option<&ConfirmedToolSender>,
    deltas: &mut Vec<ChatDelta>,
    on_delta: &mut impl FnMut(&[ChatDelta]),
    request_id: &str,
    log: &StreamLog,
    attempt: u32,
    attempt_started: Instant,
) -> (StopReason, StreamStepMetrics, retry::AttemptMeta) {
    let mut capture = PayloadCapture::start(
        crate::logging::payload_enabled(),
        crate::logging::active_log_dir(),
        request_id,
        attempt,
        log.payload_meta(),
        PayloadRequest {
            method: "POST",
            url: &built.url,
            headers: &built.headers,
            body: &built.body,
            tools_requested: built.tools_requested,
        },
    );
    let mut timing = StreamTiming::default();
    let (reason, meta) = stream_once_inner(
        built,
        transport_kind,
        idle_timeout,
        force_fresh_client,
        cancel,
        confirm_tx,
        deltas,
        on_delta,
        request_id,
        &mut capture,
        &mut timing,
    )
    .await;
    let stream_ended = Instant::now();
    let metrics = StreamStepMetrics {
        request_ms: stream_ended
            .saturating_duration_since(attempt_started)
            .as_millis() as i64,
        decode_ms: stream_ended
            .saturating_duration_since(timing.first_token_at.unwrap_or(attempt_started))
            .as_millis() as i64,
        has_first_token: timing.first_token_at.is_some(),
        streamed_reasoning: timing.streamed_reasoning,
    };
    let error = (!matches!(reason, StopReason::Complete)).then(|| reason.as_str());
    capture.finish(error);
    (reason, metrics, meta)
}

/// 单次流尝试内的首个输出时刻与思考流特征。
#[derive(Default)]
struct StreamTiming {
    first_token_at: Option<Instant>,
    streamed_reasoning: bool,
}

impl StreamTiming {
    /// 记录一批新增量中的首个输出事件与思考内容（只读扫描，不改增量）。
    fn observe(&mut self, deltas: &[ChatDelta]) {
        for delta in deltas {
            if self.first_token_at.is_none() && is_first_output_delta(delta) {
                self.first_token_at = Some(Instant::now());
            }
            if let ChatDelta::Part(part) = delta
                && part.kind == PartKind::Reasoning
                && !part.text.is_empty()
            {
                self.streamed_reasoning = true;
            }
        }
    }
}

/// 首个真实输出：非空正文/思考，或工具参数开始流入。
fn is_first_output_delta(delta: &ChatDelta) -> bool {
    match delta {
        ChatDelta::Part(part) => !part.text.is_empty(),
        ChatDelta::ToolInputStarted { .. } | ChatDelta::ToolInputDelta { .. } => true,
        _ => false,
    }
}

/// 有效首字节超时：默认封顶 300s（卡死尽快零输出重试），用户调小 `idle_timeout` 时同步缩小。
pub(super) fn effective_first_byte_timeout(idle_timeout: Duration) -> Duration {
    idle_timeout.min(Duration::from_millis(
        crate::config::ai::DEFAULT_FIRST_BYTE_TIMEOUT_MS,
    ))
}

// 同上：与 stream_once 保持一一对应，避免额外抽象层。
#[allow(clippy::too_many_arguments)]
async fn stream_once_inner(
    built: &TransportRequest,
    transport_kind: &str,
    idle_timeout: Duration,
    force_fresh_client: bool,
    cancel: &mut watch::Receiver<bool>,
    confirm_tx: Option<&ConfirmedToolSender>,
    deltas: &mut Vec<ChatDelta>,
    on_delta: &mut impl FnMut(&[ChatDelta]),
    request_id: &str,
    capture: &mut PayloadCapture,
    timing: &mut StreamTiming,
) -> (StopReason, retry::AttemptMeta) {
    let client = if force_fresh_client {
        build_http_client(false)
    } else {
        shared_http_client().cloned()
    };
    let client = match client {
        Ok(client) => client,
        Err(code) => {
            tracing::warn!(
                target: "lx::agent::request",
                request_id,
                code = %code,
                "agent http client build failed"
            );
            return (StopReason::Failed { code }, retry::AttemptMeta::default());
        }
    };
    let mut builder = client
        .post(&built.url)
        .header("Accept", "text/event-stream");
    for (name, value) in &built.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    // 首字节超时封顶 300s（对齐 OpenCode headerTimeout），卡死时可尽快触发零输出重试；
    // 用户显式调小 `streamIdleTimeoutMs` 时首字节与流空闲同步缩小。
    // 一旦收到响应头进入流，chunk 间空闲超时使用完整的 `idle_timeout`（默认 900s）。
    let first_byte_timeout = effective_first_byte_timeout(idle_timeout);
    let response = tokio::select! {
        response = tokio::time::timeout(
            first_byte_timeout,
            builder
                .header("Content-Type", "application/json")
                .body(built.body.clone())
                .send(),
        ) => match response {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => {
                let code = request_error_code(error);
                tracing::warn!(
                    target: "lx::agent::request",
                    request_id,
                    code = %code,
                    "agent http request failed"
                );
                return (
                    StopReason::Failed { code },
                    retry::AttemptMeta::default(),
                );
            }
            Err(_) => {
                tracing::warn!(
                    target: "lx::agent::request",
                    request_id,
                    timeout_ms = first_byte_timeout.as_millis() as u64,
                    "agent http first byte timeout"
                );
                return (
                    StopReason::Failed {
                        code: "timeout".into(),
                    },
                    retry::AttemptMeta::default(),
                );
            }
        },
        _ = wait_cancel(cancel) => {
            tracing::debug!(
                target: "lx::agent::request",
                request_id,
                stage = "send",
                "agent request cancelled"
            );
            return (StopReason::Cancelled, retry::AttemptMeta::default());
        }
    };
    let status = response.status();
    capture.response_status(status.as_u16());
    if !status.is_success() {
        // 先提取重试相关响应头，再消费响应体（response.text() 会拿走 response 所有权）。
        let headers = response.headers();
        let mut meta = retry::AttemptMeta {
            should_retry_header: retry::parse_should_retry(headers),
            retry_after: retry::parse_retry_after(headers, std::time::SystemTime::now()),
            ..retry::AttemptMeta::default()
        };
        // 错误体使用短超时，避免 5xx 响应体挂起导致白等 300s。
        let body_timeout = ERROR_BODY_TIMEOUT.min(idle_timeout);
        // 读取错误体用于诊断，但只取截断/脱敏后的一段说明（设计允许：错误体经裁剪
        // 后可进入 UI/DB，且不得含密钥——Key 只在 header）。
        let raw_body = tokio::time::timeout(body_timeout, response.text())
            .await
            .ok()
            .and_then(Result::ok);
        if let Some(body) = raw_body.as_deref() {
            capture.response_body(body);
            if status.as_u16() == 429 && meta.retry_after.is_none() {
                meta.retry_after = retry::parse_retry_after_from_body(body);
            }
            meta.terminal_error =
                retry::is_terminal_http_error(status.as_u16(), body, meta.retry_after.is_some());
        }
        let detail = raw_body
            .as_deref()
            .map(sanitize_error_detail)
            .filter(|detail| !detail.is_empty());
        let code = http_error_code(status.as_u16(), detail.as_deref(), built.tools_requested);
        tracing::warn!(
            target: "lx::agent::request",
            request_id,
            status = status.as_u16(),
            tools_requested = built.tools_requested,
            terminal_error = meta.terminal_error,
            should_retry_header = ?meta.should_retry_header,
            retry_after_ms = meta.retry_after.map(|d| d.as_millis() as u64),
            detail = %crate::logging::sanitize_text(
                raw_body.as_deref().unwrap_or_default(),
                2048
            ),
            "agent http error response"
        );
        return (StopReason::Failed { code }, meta);
    }
    // 成功建流前仅保留 200 响应的显式否决头（`false`）与等待提示，禁止 `true` 升级协议/未知错误。
    let stream_headers = response.headers();
    let stream_base_meta = retry::AttemptMeta {
        should_retry_header: (retry::parse_should_retry(stream_headers) == Some(false))
            .then_some(false),
        retry_after: retry::parse_retry_after(stream_headers, std::time::SystemTime::now()),
        ..retry::AttemptMeta::default()
    };
    // 逐 chunk 喂入 SSE 解析器。
    let mut stream = response.bytes_stream();
    let mut parser = SseParser::new();
    // 解码器实例按“一次模型响应”创建：序号从进程内计数器取，
    // Google 用它合成跨响应唯一的 call ID（同轮第 2 次采样不得复用第 1 次）。
    let mut decoder = transport::decoder_for(transport_kind, transport::next_response_seq());
    let mut total_text = 0_usize;
    let mut confirmed_any_tool = false;
    let mut active_confirm_tx = confirm_tx;
    use tokio_stream::StreamExt;
    loop {
        let chunk = tokio::select! {
            chunk = tokio::time::timeout(idle_timeout, stream.next()) => match chunk {
                Ok(Some(Ok(bytes))) => bytes,
                Ok(Some(Err(error))) => {
                    let code = request_error_code(error);
                    tracing::warn!(
                        target: "lx::agent::request",
                        request_id,
                        code = %code,
                        "agent stream read failed"
                    );
                    return (
                        finalize_partial(
                            decoder.as_mut(),
                            deltas,
                            StopReason::Failed { code },
                            on_delta,
                            timing,
                        ),
                        retry::AttemptMeta {
                            confirmed_tool_call: confirmed_any_tool,
                            ..stream_base_meta.clone()
                        },
                    );
                }
                Ok(None) => break,
                Err(_) => {
                    tracing::warn!(
                        target: "lx::agent::request",
                        request_id,
                        timeout_ms = idle_timeout.as_millis() as u64,
                        "agent stream idle timeout"
                    );
                    return (
                        finalize_partial(
                            decoder.as_mut(),
                            deltas,
                            StopReason::Failed {
                                code: "timeout".into(),
                            },
                            on_delta,
                            timing,
                        ),
                        retry::AttemptMeta {
                            confirmed_tool_call: confirmed_any_tool,
                            ..stream_base_meta.clone()
                        },
                    );
                }
            },
            _ = wait_cancel(cancel) => {
                tracing::debug!(
                    target: "lx::agent::request",
                    request_id,
                    stage = "stream",
                    "agent request cancelled"
                );
                return (
                    finalize_partial(
                        decoder.as_mut(),
                        deltas,
                        StopReason::Cancelled,
                        on_delta,
                        timing,
                    ),
                    retry::AttemptMeta {
                        confirmed_tool_call: confirmed_any_tool,
                        ..retry::AttemptMeta::default()
                    },
                );
            }
        };
        if let Err(_too_large) = parser.feed(&chunk, MAX_FRAME_BYTES) {
            tracing::warn!(
                target: "lx::agent::request",
                request_id,
                max_frame_bytes = MAX_FRAME_BYTES,
                "agent stream frame exceeds size limit"
            );
            return (
                finalize_partial(
                    decoder.as_mut(),
                    deltas,
                    StopReason::Failed {
                        code: "frame exceeds size limit".into(),
                    },
                    on_delta,
                    timing,
                ),
                retry::AttemptMeta {
                    confirmed_tool_call: confirmed_any_tool,
                    ..retry::AttemptMeta::default()
                },
            );
        }
        for frame in parser.take_frames() {
            capture.record_frame(frame.event.as_deref(), &frame.data);
            match decode_frame(
                decoder.as_mut(),
                &frame,
                deltas,
                &mut total_text,
                on_delta,
                timing,
            ) {
                Ok(confirmed) => {
                    if !confirmed.is_empty() && built.tools_requested {
                        confirmed_any_tool = true;
                        if let Some(tx) = active_confirm_tx {
                            // 有界通道背压等待独立于上游空闲超时，且随时响应取消。
                            tokio::select! {
                                biased;
                                _ = wait_cancel(cancel) => {
                                    let meta = collect_stream_meta(
                                        &stream_base_meta,
                                        decoder.as_ref(),
                                        confirmed_any_tool,
                                    );
                                    return (
                                        finalize_partial(
                                            decoder.as_mut(),
                                            deltas,
                                            StopReason::Cancelled,
                                            on_delta,
                                            timing,
                                        ),
                                        meta,
                                    );
                                }
                                send_res = tx.send(confirmed) => {
                                    if send_res.is_err() {
                                        tracing::debug!(
                                            target: "lx::agent::request",
                                            request_id,
                                            "confirmed tool receiver dropped; stop forwarding confirmations while finishing stream"
                                        );
                                        active_confirm_tx = None;
                                    }
                                }
                            }
                        }
                    }
                    // Responses `response.failed` 等明确失败终态：及时结束本次尝试，
                    // 防止连接迟迟不关闭时被空闲超时覆写，且复用已有 Finished 不补第二个。
                    if let Some(reason @ StopReason::Failed { .. }) =
                        deltas.iter().rev().find_map(|delta| match delta {
                            ChatDelta::Finished { reason } => Some(reason.clone()),
                            _ => None,
                        })
                    {
                        let meta = collect_stream_meta(
                            &stream_base_meta,
                            decoder.as_ref(),
                            confirmed_any_tool,
                        );
                        return (reason, meta);
                    }
                }
                Err(code) => {
                    // 终帧带 usage 且身份校验失败：只提取可信 usage 供计费路径落账，绝不放行未校验工具。
                    if let Some(usage) = decoder.take_failed_frame_usage() {
                        let usage_delta = ChatDelta::Usage(usage);
                        on_delta(std::slice::from_ref(&usage_delta));
                        deltas.push(usage_delta);
                    }
                    tracing::warn!(
                        target: "lx::agent::request",
                        request_id,
                        code = %code,
                        frame_event = ?frame.event,
                        frame_bytes = frame.data.len(),
                        "agent stream frame decode failed"
                    );
                    let meta = collect_stream_meta(
                        &stream_base_meta,
                        decoder.as_ref(),
                        confirmed_any_tool,
                    );
                    return (
                        finalize_partial(
                            decoder.as_mut(),
                            deltas,
                            StopReason::Failed { code },
                            on_delta,
                            timing,
                        ),
                        meta,
                    );
                }
            }
        }
    }
    // EOF：半帧 flush（协议层判定完成性）。
    if let Some(frame) = parser.flush() {
        capture.record_frame(frame.event.as_deref(), &frame.data);
        match decode_frame(
            decoder.as_mut(),
            &frame,
            deltas,
            &mut total_text,
            on_delta,
            timing,
        ) {
            Ok(confirmed) => {
                if !confirmed.is_empty() && built.tools_requested {
                    confirmed_any_tool = true;
                    if let Some(tx) = active_confirm_tx {
                        tokio::select! {
                            biased;
                            _ = wait_cancel(cancel) => {
                                let meta = collect_stream_meta(
                                    &stream_base_meta,
                                    decoder.as_ref(),
                                    confirmed_any_tool,
                                );
                                return (
                                    finalize_partial(
                                        decoder.as_mut(),
                                        deltas,
                                        StopReason::Cancelled,
                                        on_delta,
                                        timing,
                                    ),
                                    meta,
                                );
                            }
                            send_res = tx.send(confirmed) => {
                                if send_res.is_err() {
                                    tracing::debug!(
                                        target: "lx::agent::request",
                                        request_id,
                                        "confirmed tool receiver dropped on EOF flush"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Err(code) => {
                if let Some(usage) = decoder.take_failed_frame_usage() {
                    let usage_delta = ChatDelta::Usage(usage);
                    on_delta(std::slice::from_ref(&usage_delta));
                    deltas.push(usage_delta);
                }
                tracing::warn!(
                    target: "lx::agent::request",
                    request_id,
                    code = %code,
                    frame_event = ?frame.event,
                    frame_bytes = frame.data.len(),
                    "agent stream frame decode failed"
                );
                let meta =
                    collect_stream_meta(&stream_base_meta, decoder.as_ref(), confirmed_any_tool);
                return (
                    finalize_partial(
                        decoder.as_mut(),
                        deltas,
                        StopReason::Failed { code },
                        on_delta,
                        timing,
                    ),
                    meta,
                );
            }
        }
    }
    let residual = decoder.finish();
    if !residual.is_empty() {
        timing.observe(&residual);
        on_delta(&residual);
        deltas.extend(residual);
    }
    // EOF 时工具参数仍未闭合：半截 JSON 不得执行，按协议错误结束（不补造 Ended）。
    if decoder.has_open_tool_input() {
        tracing::warn!(
            target: "lx::agent::request",
            request_id,
            "agent stream ended with open tool input"
        );
        return (
            StopReason::Failed {
                code: super::transport::tools::TOOL_INPUT_TRUNCATED_CODE.to_string(),
            },
            retry::AttemptMeta {
                open_tool_input: true,
                confirmed_tool_call: confirmed_any_tool,
                ..stream_base_meta
            },
        );
    }
    // 已有协议终态（finish_reason / message_stop / response.completed 等）则沿用；
    // 缺完成信号按设计视为中断/协议错误，不擅自标记完成。
    if let Some(reason) = deltas.iter().rev().find_map(|delta| match delta {
        ChatDelta::Finished { reason } => Some(reason.clone()),
        _ => None,
    }) {
        let meta = collect_stream_meta(&stream_base_meta, decoder.as_ref(), confirmed_any_tool);
        return (reason, meta);
    }
    let reason = if decoder.has_completion() {
        StopReason::Complete
    } else {
        StopReason::Failed {
            code: "stream ended without completion".into(),
        }
    };
    tracing::debug!(
        target: "lx::agent::request",
        request_id,
        reason = reason.as_str(),
        "agent stream eof"
    );
    (
        reason,
        retry::AttemptMeta {
            confirmed_tool_call: confirmed_any_tool,
            ..stream_base_meta
        },
    )
}

/// 从流内解码器提取尝试级错误分类与未闭合工具状态，合并响应头否决信息。
fn collect_stream_meta(
    base: &retry::AttemptMeta,
    decoder: &dyn transport::StreamDecoder,
    confirmed_tool_call: bool,
) -> retry::AttemptMeta {
    let failure = decoder.stream_failure();
    retry::AttemptMeta {
        should_retry_header: base.should_retry_header,
        retry_after: base.retry_after,
        terminal_error: matches!(failure, Some(transport::StreamFailure::Terminal)),
        stream_failure: failure,
        open_tool_input: decoder.has_open_tool_input(),
        confirmed_tool_call,
    }
}

/// 解码一帧并累计正文大小；新增量即时回调 `on_delta`（打字机效果），随后返回本帧已确认的工具调用。
fn decode_frame(
    decoder: &mut dyn transport::StreamDecoder,
    frame: &SseFrame,
    deltas: &mut Vec<ChatDelta>,
    total_text: &mut usize,
    on_delta: &mut impl FnMut(&[ChatDelta]),
    timing: &mut StreamTiming,
) -> Result<Vec<transport::ConfirmedToolCall>, String> {
    // [DONE] 标记：OpenAI 兼容流的正常结束信号，等价于完成（EOF 后据此判定完成，
    // 不再误报 "stream ended without completion"）。跳过 JSON 解析。
    if frame.data.trim() == "[DONE]" {
        decoder.mark_done();
        return Ok(Vec::new());
    }
    let produced = decoder.decode_frame(&frame.data)?;
    let mut fresh: Vec<ChatDelta> = Vec::new();
    for delta in produced {
        if let ChatDelta::Part(part) = &delta {
            *total_text += part.text.len();
            if *total_text > MAX_TOTAL_TEXT_BYTES {
                if !fresh.is_empty() {
                    timing.observe(&fresh);
                    on_delta(&fresh);
                }
                return Err("response exceeds size limit".into());
            }
        }
        // 整轮终态由 `Finished` 事件单独回投，不进增量批（避免重复/顺序歧义）；
        // 其余（含 `ResponseFinished`）都是状态层需要即时消费的增量。
        if delta.is_incremental() {
            fresh.push(delta.clone());
        }
        deltas.push(delta);
    }
    if !fresh.is_empty() {
        timing.observe(&fresh);
        on_delta(&fresh);
    }
    Ok(decoder.take_confirmed_tool_calls())
}

/// 流中断时：冲刷解码器残余内容（不产生终态），再追加**恰好一个**终态。
fn finalize_partial(
    decoder: &mut dyn transport::StreamDecoder,
    deltas: &mut Vec<ChatDelta>,
    stop: StopReason,
    on_delta: &mut impl FnMut(&[ChatDelta]),
    timing: &mut StreamTiming,
) -> StopReason {
    let residual = decoder.finish();
    if !residual.is_empty() {
        timing.observe(&residual);
        on_delta(&residual);
        deltas.extend(residual);
    }
    deltas.push(ChatDelta::Finished {
        reason: stop.clone(),
    });
    stop
}

/// 从 reqwest 底层错误链中提取脱敏的传输层原因（绝不包含 URL / query / 密钥）。
fn classify_reqwest_cause(error: &reqwest::Error) -> Option<&'static str> {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(err) = cur {
        let lower = err.to_string().to_ascii_lowercase();
        if lower.contains("dns")
            || lower.contains("failed to lookup address")
            || lower.contains("nodename nor servname")
            || lower.contains("name or service not known")
        {
            return Some("dns lookup failed");
        }
        if lower.contains("connection refused") {
            return Some("connection refused");
        }
        if lower.contains("tls")
            || lower.contains("ssl")
            || lower.contains("certificate")
            || lower.contains("handshake")
        {
            return Some("tls handshake failed");
        }
        if lower.contains("connection reset") || lower.contains("reset by peer") {
            return Some("connection reset");
        }
        if lower.contains("network is unreachable")
            || lower.contains("host is unreachable")
            || lower.contains("no route to host")
        {
            return Some("network unreachable");
        }
        if lower.contains("proxy") {
            return Some("proxy error");
        }
        if lower.contains("broken pipe") {
            return Some("broken pipe");
        }
        if lower.contains("unexpected eof") || lower.contains("early eof") {
            return Some("unexpected eof");
        }
        cur = err.source();
    }
    None
}

/// reqwest 错误转稳定错误码（剥离 URL 与 query，绝不泄漏 `?key=`）。
fn request_error_code(error: reqwest::Error) -> String {
    let cause = classify_reqwest_cause(&error);
    if error.is_timeout() {
        match cause {
            Some(detail) => format!("timeout · {detail}"),
            None => "timeout".into(),
        }
    } else if error.is_connect() {
        match cause {
            Some(detail) => format!("connection failed · {detail}"),
            None => "connection failed".into(),
        }
    } else {
        format!("request failed: {}", error.without_url())
    }
}

/// 后台流式任务的启动辅助：spawn 到 Tokio 并把结果送回 channel。
///
/// 事件层用 request key 过滤过期结果；此处只负责数据搬运。
pub fn spawn_stream(
    transport_kind: String,
    base_url: String,
    api_key: Option<String>,
    idle_timeout: Duration,
    request: ChatRequest,
    cancel: watch::Receiver<bool>,
    sender: mpsc::UnboundedSender<StreamOutcome>,
) {
    tokio::spawn(async move {
        let outcome = run_stream(
            &transport_kind,
            &base_url,
            api_key.as_deref(),
            idle_timeout,
            request,
            cancel,
            |_| {},
        )
        .await;
        let _ = sender.send(outcome);
    });
}

#[cfg(test)]
mod tests;

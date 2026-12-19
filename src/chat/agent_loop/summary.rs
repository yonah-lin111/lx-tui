//! 轮次结算摘要与整轮吞吐累计。

use crate::chat::events::{ChatDelta, ModelStepStop, PartKind, StopReason, StreamStepMetrics};
use crate::db::chat::Usage;

use super::TurnOutcome;

/// 一轮内多个成功模型步的吞吐累计（先求和再相除，禁止算术平均）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnThroughput {
    /// 累计已生成 token（含思考），用于 tok/s 分子与页脚 `out` 展示。
    pub output_tokens: i64,
    /// 累计纯生成耗时（毫秒），已剔除工具耗时、重试退避与可测 TTFT。
    pub decode_ms: i64,
}

/// 一轮结算：终态 + 最后一次模型响应的 usage（上下文/消息口径）与整轮累计 usage（账单口径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSummary {
    pub outcome: TurnOutcome,
    /// 最后一次模型响应的 usage：上下文占用与消息统计只认它，不跨步累加。
    pub usage: Usage,
    /// 整轮累计 usage：会话账单与 CLI 统计使用，跨步求和。
    pub billing: Usage,
    /// 整轮累计吞吐（仅成功/中断步；失败步不污染）。
    pub throughput: TurnThroughput,
    /// 是否因 Token 预算耗尽而熔断（终态仍为 `Interrupted`，可恢复）。
    pub budget_exceeded: bool,
    /// 若本轮以部分结果收尾（如 Explorer 触及采样步数上限），记录稳定原因（如 `"step_limit"`）。
    pub partial_reason: Option<String>,
}

impl TurnSummary {
    /// 正常完成。
    pub fn complete(usage: Usage) -> Self {
        Self {
            outcome: TurnOutcome::Complete,
            usage,
            billing: usage,
            throughput: TurnThroughput::default(),
            budget_exceeded: false,
            partial_reason: None,
        }
    }

    /// 取消/中断。
    pub fn interrupted(usage: Usage) -> Self {
        Self {
            outcome: TurnOutcome::Interrupted,
            usage,
            billing: usage,
            throughput: TurnThroughput::default(),
            budget_exceeded: false,
            partial_reason: None,
        }
    }

    /// 失败。
    pub fn failed(code: impl Into<String>, usage: Usage) -> Self {
        Self {
            outcome: TurnOutcome::Failed { code: code.into() },
            usage,
            billing: usage,
            throughput: TurnThroughput::default(),
            budget_exceeded: false,
            partial_reason: None,
        }
    }

    /// Token 预算耗尽：按中断收尾，但标记 `budget_exceeded` 供事件层生成半程汇报。
    pub fn budget_exceeded(usage: Usage) -> Self {
        Self {
            outcome: TurnOutcome::Interrupted,
            usage,
            billing: usage,
            throughput: TurnThroughput::default(),
            budget_exceeded: true,
            partial_reason: Some("token_budget".into()),
        }
    }

    /// 标记部分结果收尾原因（保留业务终态兼容性，供报告与 UI 展示 `partial`）。
    pub fn with_partial_reason(mut self, reason: impl Into<String>) -> Self {
        self.partial_reason = Some(reason.into());
        self
    }

    /// 附加整轮累计吞吐；未采集时保持空累计。
    pub fn with_throughput(mut self, throughput: TurnThroughput) -> Self {
        self.throughput = throughput;
        self
    }

    /// 附加整轮累计 usage（账单口径）；默认与单步 usage 相同。
    pub fn with_billing(mut self, billing: Usage) -> Self {
        self.billing = billing;
        self
    }

    /// 转成事件层使用的结束原因。
    pub fn stop_reason(&self) -> StopReason {
        match &self.outcome {
            TurnOutcome::Complete => StopReason::Complete,
            TurnOutcome::Interrupted => StopReason::Cancelled,
            TurnOutcome::Failed { code } => StopReason::Failed { code: code.clone() },
        }
    }
}

/// 合并单次模型响应内分帧到达的 usage（后到的非 None 字段覆盖先到的）。
///
/// 同一次 HTTP 响应可能先报 input、再报 output（Anthropic / Google）；这里合并成
/// 一个完整快照。返回 None 表示该次响应没有任何 usage 帧。
/// 本次响应声明的结束原因（最后一次 `ResponseFinished`）。
pub(super) fn model_stop(deltas: &[ChatDelta]) -> Option<ModelStepStop> {
    deltas.iter().rev().find_map(|delta| match delta {
        ChatDelta::ResponseFinished { stop } => Some(*stop),
        _ => None,
    })
}

/// 本次响应的可见正文（Text part 按出现顺序拼接；思考不回传）。
pub(super) fn assistant_text(deltas: &[ChatDelta]) -> String {
    let mut text = String::new();
    for delta in deltas {
        if let ChatDelta::Part(part) = delta
            && part.kind == PartKind::Text
        {
            text.push_str(&part.text);
        }
    }
    text
}

/// 合并单次模型响应内分帧到达的 usage（后到的非 None 字段覆盖先到的）。
pub(super) fn step_usage(deltas: &[ChatDelta]) -> Option<Usage> {
    let mut step = Usage::default();
    let mut seen = false;
    for delta in deltas {
        let ChatDelta::Usage(part) = delta else {
            continue;
        };
        seen = true;
        if part.input.is_some() {
            step.input = part.input;
        }
        if part.output.is_some() {
            step.output = part.output;
        }
        if part.cache_read.is_some() {
            step.cache_read = part.cache_read;
        }
        if part.cache_write.is_some() {
            step.cache_write = part.cache_write;
        }
        if part.reasoning.is_some() {
            step.reasoning = part.reasoning;
        }
        if part.reported_cost_nano_usd.is_some() {
            step.reported_cost_nano_usd = part.reported_cost_nano_usd;
        }
    }
    seen.then_some(step)
}

/// 把一次成功模型步计入整轮吞吐。
///
/// 隐藏未流式推理（usage 报 reasoning>0 但流中从未收到思考内容）以及无首 token
/// 的非流式响应，起点回退到请求发起时刻，避免把隐藏思考时间踢出分母后虚高。
pub(super) fn accumulate_step_throughput(
    throughput: &mut TurnThroughput,
    usage: Usage,
    metrics: StreamStepMetrics,
) {
    let Some(output) = usage.output.filter(|value| *value > 0) else {
        return;
    };
    let hidden_reasoning = usage.reasoning.is_some_and(|value| value > 0);
    let step_ms = if metrics.has_first_token && (!hidden_reasoning || metrics.streamed_reasoning) {
        if metrics.decode_ms > 0 {
            metrics.decode_ms
        } else {
            metrics.request_ms
        }
    } else {
        metrics.request_ms
    };
    throughput.output_tokens = throughput.output_tokens.saturating_add(output);
    if step_ms > 0 {
        throughput.decode_ms = throughput.decode_ms.saturating_add(step_ms);
    }
}

/// 累加整轮账单 usage：多次采样求和；未知（None）不写 0 冒充真实值。
pub(super) fn add_usage(total: &mut Usage, step: Usage) {
    let total_was_empty = total.input.is_none()
        && total.output.is_none()
        && total.cache_read.is_none()
        && total.cache_write.is_none()
        && total.reasoning.is_none()
        && total.reported_cost_nano_usd.is_none();
    total.input = add_optional(total.input, step.input);
    total.output = add_optional(total.output, step.output);
    total.cache_read = add_optional(total.cache_read, step.cache_read);
    total.cache_write = add_optional(total.cache_write, step.cache_write);
    total.reasoning = add_optional(total.reasoning, step.reasoning);
    total.reported_cost_nano_usd = match (total.reported_cost_nano_usd, step.reported_cost_nano_usd)
    {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        // 仅当之前尚未累加任何步时采用本步实报；混步部分缺失时置 None 避免与全轮 token 失真。
        (None, Some(b)) if total_was_empty => Some(b),
        _ => None,
    };
}

/// Agent Loop 层半截流（已产出正文/思考、但零工具输入）因临时中断自动重试上限。
pub(super) const MAX_PARTIAL_STREAM_RETRIES: u32 = 1;

/// 判定失败步是否适合在 Agent Loop 层自动重试：
/// 仅限“临时流中断 + 已产出部分正文/思考 + 零工具输入 + 未收到响应终态”。
/// 零输出故障已在传输层耗尽重试，不再重复；一旦出现任何工具输入，绝不重试以防重复副作用。
pub(super) fn is_retryable_partial_stream(deltas: &[ChatDelta], code: &str) -> bool {
    if !matches!(
        code,
        "timeout" | "stream ended without completion" | "connection failed"
    ) && !code.starts_with("timeout · ")
        && !code.starts_with("connection failed · ")
        && !code.starts_with("request failed:")
    {
        return false;
    }
    let mut has_part = false;
    for delta in deltas {
        match delta {
            ChatDelta::Part(part) if !part.text.is_empty() => has_part = true,
            ChatDelta::ToolInputStarted { .. }
            | ChatDelta::ToolInputDelta { .. }
            | ChatDelta::ToolInputEnded { .. }
            | ChatDelta::ResponseFinished { .. } => return false,
            _ => {}
        }
    }
    has_part
}

/// 半截流失败后的重试决策：满足条件时递增计数、记录日志并执行可取消退避。
/// 返回 `Some(true)` 表示应继续重试，`Some(false)` 表示退避期间被取消，`None` 表示不重试。
pub(super) async fn maybe_retry_partial_stream(
    deltas: &[ChatDelta],
    code: &str,
    budget_exhausted: bool,
    consecutive_partial_retries: &mut u32,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Option<bool> {
    if *cancel.borrow()
        || budget_exhausted
        || *consecutive_partial_retries >= MAX_PARTIAL_STREAM_RETRIES
        || !is_retryable_partial_stream(deltas, code)
    {
        return None;
    }
    *consecutive_partial_retries += 1;
    tracing::warn!(
        target: "lx::agent",
        attempt = *consecutive_partial_retries,
        max_attempts = MAX_PARTIAL_STREAM_RETRIES,
        code = %code,
        "partial stream interrupted before tool calls; retrying step"
    );
    Some(!wait_partial_retry_backoff(cancel).await)
}

/// 半截流重试前的短暂退避；等待期间收到取消返回 `true`（发送端全部丢弃不算取消）。
async fn wait_partial_retry_backoff(mut cancel: tokio::sync::watch::Receiver<bool>) -> bool {
    if *cancel.borrow() {
        return true;
    }
    #[cfg(test)]
    let delay = std::time::Duration::ZERO;
    #[cfg(not(test))]
    let delay = std::time::Duration::from_secs(2);
    if delay.is_zero() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => *cancel.borrow(),
        _ = async {
            while !*cancel.borrow() {
                if cancel.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => true,
    }
}

/// 可选数值累加：两侧都未知时为 None。
fn add_optional(total: Option<i64>, step: Option<i64>) -> Option<i64> {
    match (total, step) {
        (None, None) => None,
        (total, step) => Some(total.unwrap_or(0).saturating_add(step.unwrap_or(0))),
    }
}

pub(super) fn complete_turn(
    usage: Usage,
    billing: Usage,
    throughput: TurnThroughput,
) -> TurnSummary {
    TurnSummary::complete(usage)
        .with_billing(billing)
        .with_throughput(throughput)
}

pub(super) fn interrupted_turn(
    usage: Usage,
    billing: Usage,
    throughput: TurnThroughput,
) -> TurnSummary {
    interrupted_turn_with_reason("user_cancelled", usage, billing, throughput)
}

pub(super) fn interrupted_turn_with_reason(
    reason: &str,
    usage: Usage,
    billing: Usage,
    throughput: TurnThroughput,
) -> TurnSummary {
    TurnSummary::interrupted(usage)
        .with_billing(billing)
        .with_throughput(throughput)
        .with_partial_reason(reason)
}

pub(super) fn failed_turn(
    code: impl Into<String>,
    usage: Usage,
    billing: Usage,
    throughput: TurnThroughput,
) -> TurnSummary {
    TurnSummary::failed(code, usage)
        .with_billing(billing)
        .with_throughput(throughput)
}

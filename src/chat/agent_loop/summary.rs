//! 轮次结算摘要与整轮吞吐累计。

use crate::chat::events::StopReason;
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
        }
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

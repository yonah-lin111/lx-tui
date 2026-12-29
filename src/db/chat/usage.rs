//! 供应商用量与上下文反馈纯数据模型：单步上下文占用、清理卡锚点与输入构成估算。

use serde::{Deserialize, Serialize};

/// 上下文输入估算 JSON 版本号；遇到未知高版本时保守降级为 `None`。
pub const CONTEXT_INPUT_ESTIMATE_VERSION: u32 = 1;

/// `Context trimmed` 卡片在助手消息步骤间的持久化定位锚点（不含正文、参数或坐标）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrimAnchor {
    pub batch_id: String,
    pub assistant_id: String,
    pub before_position: i64,
    pub ordinal: u64,
    /// 触发时紧邻左侧的父工具 `call_id`（仅当左侧显示单元为工具时提供）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_call_id: Option<String>,
}

impl TrimAnchor {
    /// 校验并序列化为紧凑 JSON。
    pub fn to_json(&self) -> Option<String> {
        if self.batch_id.is_empty() || self.assistant_id.is_empty() || self.before_position < 0 {
            return None;
        }
        serde_json::to_string(self).ok()
    }

    /// 反序列化并校验基本不变量；损坏或无效数据保守返回 `None`。
    pub fn from_json(raw: &str) -> Option<Self> {
        let mut parsed: Self = serde_json::from_str(raw).ok()?;
        if parsed.batch_id.is_empty()
            || parsed.assistant_id.is_empty()
            || parsed.before_position < 0
        {
            return None;
        }
        if parsed.left_call_id.as_deref().is_some_and(str::is_empty) {
            parsed.left_call_id = None;
        }
        Some(parsed)
    }
}

/// 单次模型请求发送前的七类结构化输入估算（仅含版本号、非负整数与媒体不完整标志）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextInputEstimate {
    pub version: u32,
    pub system: u64,
    pub tool_definitions: u64,
    pub summary: u64,
    pub user_context: u64,
    pub assistant: u64,
    pub tool_calls: u64,
    pub tool_results: u64,
    #[serde(default)]
    pub media_incomplete: bool,
}

impl ContextInputEstimate {
    /// 以当前版本号构造。
    pub const fn v1(
        system: u64,
        tool_definitions: u64,
        summary: u64,
        user_context: u64,
        assistant: u64,
        tool_calls: u64,
        tool_results: u64,
        media_incomplete: bool,
    ) -> Self {
        Self {
            version: CONTEXT_INPUT_ESTIMATE_VERSION,
            system,
            tool_definitions,
            summary,
            user_context,
            assistant,
            tool_calls,
            tool_results,
            media_incomplete,
        }
    }

    /// 序列化为紧凑 JSON（仅版本、数字与布尔标志，绝不含原文）。
    pub fn to_json(&self) -> Option<String> {
        if self.version != CONTEXT_INPUT_ESTIMATE_VERSION {
            return None;
        }
        serde_json::to_string(self).ok()
    }

    /// 反序列化并校验版本号；损坏或未知版本保守返回 `None`。
    pub fn from_json(raw: &str) -> Option<Self> {
        let parsed: Self = serde_json::from_str(raw).ok()?;
        (parsed.version == CONTEXT_INPUT_ESTIMATE_VERSION).then_some(parsed)
    }
}

/// 状态栏上下文 tooltip 的权威快照：同一步实测输入/输出 + 可选结构化输入估算。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsageView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<ContextInputEstimate>,
}

impl ContextUsageView {
    /// 单步上下文占用（与 [`Usage::context_tokens`] 同口径）。
    pub fn context_tokens(&self) -> Option<u64> {
        if self.input.is_none() && self.output.is_none() {
            return None;
        }
        Some(
            self.input
                .unwrap_or(0)
                .saturating_add(self.output.unwrap_or(0)),
        )
    }
}

/// 供应商返回的用量；未知字段保持 None，不写 0 冒充真实值。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    /// 本步思考/推理 token；仅用于隐藏未流式推理保护，不计入上下文占用。
    pub reasoning: Option<i64>,
    /// 服务端实报的本次请求费用（单位：nano-USD，1 USD = 1_000_000_000）。
    ///
    /// 对齐 `opencode-v2/packages/core/src/session/usage.ts::record`：
    /// 只要服务端显式回报有限非负数（含 `0`），即具权威性，优先于目录单价。
    pub reported_cost_nano_usd: Option<u64>,
}

impl Usage {
    /// 单步上下文占用：一次模型请求的输入 + 输出。
    ///
    /// 两侧都未知时返回 None（不写 0 冒充真实值）；只有一侧已知时另一侧按 0 计。
    pub fn context_tokens(&self) -> Option<u64> {
        if self.input.is_none() && self.output.is_none() {
            return None;
        }
        let input = self.input.unwrap_or(0).max(0);
        let output = self.output.unwrap_or(0).max(0);
        Some(u64::try_from(input.saturating_add(output)).unwrap_or(u64::MAX))
    }
}

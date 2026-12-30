//! 流式聊天协议适配：五种 transport 的请求编码与事件解码。
//!
//! 公共入口只接收 `ChatRequest + cancellation`，输出 `Vec<ChatDelta>`；
//! 每个 transport 分别封装请求 JSON、URL/header 与事件解码，SSE 帧层共用。
//! 模型级 `transport` 覆盖 provider `type`。

pub mod anthropic;
pub mod google;
pub mod openai;
pub mod responses;
pub(crate) mod stream_failure;
pub mod tools;

pub use stream_failure::StreamFailure;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use super::events::{ChatDelta, ChatRequest, PartDelta, PartKind};

/// 单条 system 消息的长度上限，单位是 **UTF-16 码元**（代理安全线）。
///
/// 动机是一条实测：9router 的 CodeBuddy CN 执行器会把**任何超过 2000 长度单位**的
/// system 消息整条替换成
/// `You are a helpful AI assistant that helps with software engineering tasks.`
/// （源码 `open-sse/executors/codebuddy-cn.js`：`text.length > 2000 || AGENT_PATTERN`）。
/// 被替换后 lx 的身份、工具纪律与语言规则全部失效，模型开始自称「混元 / AI 助手」。
///
/// 单位必须是 UTF-16 码元，不是 Unicode 字符：代理跑在 JS 里，`text.length` 对
/// 增补平面字符（emoji）计 2。实测 1000 个 emoji（1000 字符 / 2000 码元）会被保留，
/// 1001 个（2002 码元）会被整条替换——按字符数切分会在 emoji 场景下静默失效。
///
/// 取 1900 留 100 单位余量。**多段 system 消息只有 OpenAI Chat 的 `messages` 形状
/// 会被逐条判定**；Anthropic 的 `system` 多 block 与 Responses 的多 system 项都会被
/// 代理拼回一条再判，因此统一形状见 [`SystemPromptParts`]。
pub const MAX_SYSTEM_MESSAGE_UNITS: usize = 1900;

/// 第 2 段起的系统规则包裹标签：内容必须以 `user` 角色前置发送。
pub const SYSTEM_INSTRUCTIONS_TAG: &str = "system-instructions";

/// 一段系统提示的文本长度（UTF-16 码元，与代理的 `String.length` 同口径）。
fn utf16_len(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.len_utf16() == 2 { 2 } else { 1 })
        .sum()
}

/// 系统提示的线上拆分结果：权威段（进 system 槽）+ 其余规则（降级为 user 文本）。
///
/// 形状借鉴 opencode 的 `SystemPart` + `wrapSystemUpdate`：
/// - 系统提示本身是**多段**语义（身份 / 规则 / 环境），但只有第一段能占用原生
///   system 槽——代理只按 2000 码元判定 system，超长即整条丢弃；
/// - 其余段**合并成一条** `user` 消息前置，用 `<system-instructions>` 包裹，
///   既保留权威顺序，又避开长度 gate（user 消息没有该限制，实测 12k 正常送达）。
///
/// 为什么不是「多条 system」：OpenAI Chat 的数组会被逐条判定，但 Anthropic 的多个
/// `text` block 与 Responses 的多个 system 项会被代理**拼回一条**再判，超过 2000 依旧
/// 整条替换（已实测）。为什么不是「多条 user」：`joinText` 式扁平化少一轮往返、
/// 三种 transport 的 token 数完全一致，且不会让历史里出现一长串"用户消息"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPromptParts {
    /// 进入各 transport 原生 system 槽的首段（UTF-16 码元数 ≤ [`MAX_SYSTEM_MESSAGE_UNITS`]）。
    pub head: String,
    /// 其余规则段落（原样，未包裹）；空串表示没有剩余内容。
    pub tail: String,
}

impl SystemPromptParts {
    /// 在段落/行边界上切出首段；单行本身超限时按字符边界硬切。
    ///
    /// 优先落在 `<= MAX_SYSTEM_MESSAGE_UNITS` 范围内的最后一个 `\n\n` 段落边界，
    /// 避免把标题或段落腰斩；无可用 `\n\n` 时回退到行边界。环境快照已移入
    /// 当前轮 `<turn_context>`，不再进入系统前缀。
    pub fn split(prompt: &str) -> Self {
        if prompt.is_empty() {
            return Self {
                head: String::new(),
                tail: String::new(),
            };
        }
        let mut line_end = 0usize; // 已并入 head 的字节边界
        let mut line_units = 0usize;
        let mut exceeded = false;
        for line in prompt.split_inclusive('\n') {
            let units = utf16_len(line);
            if line_units + units > MAX_SYSTEM_MESSAGE_UNITS {
                exceeded = true;
                if line_units == 0 {
                    // 首行就超限：按字符边界硬切（不产生非法 UTF-8）。
                    let mut used = 0usize;
                    for ch in line.chars() {
                        let cell = ch.len_utf16();
                        if used + cell > MAX_SYSTEM_MESSAGE_UNITS {
                            break;
                        }
                        used += cell;
                        line_end += ch.len_utf8();
                    }
                }
                break;
            }
            line_end += line.len();
            line_units += units;
        }
        let split_at = if exceeded && line_units > 0 {
            prompt[..line_end]
                .rfind("\n\n")
                .map(|idx| idx + 2)
                .filter(|&idx| idx > 0)
                .unwrap_or(line_end)
        } else {
            line_end
        };
        Self {
            head: prompt[..split_at].to_string(),
            tail: prompt[split_at..].to_string(),
        }
    }

    /// 其余规则的前置消息（已包裹并转义）；没有剩余内容时返回 `None`。
    pub fn tail_message(&self) -> Option<String> {
        (!self.tail.is_empty()).then(|| wrap_system_instructions(&self.tail))
    }
}

/// 系统规则包裹：标注这是规则而非用户自由输入，并对 XML 元字符转义。
///
/// 转义是硬要求（对齐 opencode 的 `escapeSystemUpdateText`）：提示正文里一旦出现
/// `</system-instructions>`，未转义就会提前闭合包裹，后面的规则会被当成用户输入。
pub fn wrap_system_instructions(text: &str) -> String {
    format!(
        "<{SYSTEM_INSTRUCTIONS_TAG}>\n{}\n</{SYSTEM_INSTRUCTIONS_TAG}>",
        escape_instruction_text(text)
    )
}

/// XML 元字符转义（只用于包裹内部，不改原文本语义）。
fn escape_instruction_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            ch => out.push(ch),
        }
    }
    out
}

/// 一次 transport 请求的完整描述（URL、header、body）；由 client 执行。
#[derive(Debug, Clone)]
pub struct TransportRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// 本次请求是否声明了 `tools`。
    ///
    /// 用于把 4xx 归类成“该端点不支持工具调用”（[`tools::TOOLS_UNSUPPORTED_CODE`]）：
    /// 只有确实带了工具定义时，能力类 4xx 才应归因于 tools，绝不静默降级重试。
    pub tools_requested: bool,
}

/// 协议层已确认可进入持久化与调度的单个工具调用（内部流式确认载荷，不直接发给渲染层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedToolCall {
    pub call_id: String,
    pub name: String,
    pub ordinal: usize,
    pub arguments_json: String,
    pub provider_metadata_json: Option<String>,
}

/// 适配器解码出的流结果：完整 delta 列表 + 结束原因。
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedStream {
    pub deltas: Vec<ChatDelta>,
    pub done: bool,
}

/// 按 transport 构造请求（URL、认证 header、JSON body）。
///
/// 返回错误为稳定错误码（不含密钥与原始响应）。
pub fn build_request(
    transport: &str,
    base_url: &str,
    api_key: Option<&str>,
    request: &ChatRequest,
) -> Result<TransportRequest, String> {
    match transport {
        "openai" => openai::build(base_url, api_key, request, false),
        "openai-compatible" => openai::build(base_url, api_key, request, true),
        "openai-responses" => responses::build(base_url, api_key, request),
        "anthropic" => anthropic::build(base_url, api_key, request),
        "google" => google::build(base_url, api_key, request),
        other => Err(format!("unsupported transport: {other}")),
    }
}

/// 按 transport 解码一帧 SSE data（已去掉 `data:` 前缀）。
///
/// 适配器内部维护跨帧状态（如 Anthropic content_block_index）；
/// 返回错误为稳定错误码。`finish` 只冲刷残余内容（如半截标签），
/// **不产生终态**——终态由 client 统一追加，保证恰好一个。
pub trait StreamDecoder {
    /// 喂入一帧；返回新产生的 delta。
    fn decode_frame(&mut self, frame: &str) -> Result<Vec<ChatDelta>, String>;
    /// 流 EOF 时冲刷残余内容（不追加 Finished；完成性由 client 判定）。
    fn finish(&mut self) -> Vec<ChatDelta>;
    /// 协议是否已显式收到完成信号（client 在 EOF 无信号时报中断错误）。
    fn has_completion(&self) -> bool;
    /// 收到协议级结束标记（OpenAI 兼容的 `[DONE]`）。
    ///
    /// 默认忽略：仅对 `[DONE]` 有语义的解码器（Chat Completions）覆写为置完成位；
    /// 其余协议（Anthropic/Google/Responses）由本协议事件判定完成。
    fn mark_done(&mut self) {}

    /// 是否仍有未闭合的工具参数（EOF/中断时校验：半截参数不得执行）。
    fn has_open_tool_input(&self) -> bool {
        false
    }

    /// 若本次尝试因上游协议错误帧失败，返回提取的尝试级错误分类；
    /// `None` 表示并非上游错误帧（不可与已识别但不可判定的 `Unknown` 混用）。
    fn stream_failure(&self) -> Option<StreamFailure> {
        None
    }

    /// 取出本帧（或最近已接受帧）新确认可执行的工具调用；调用后清空内部缓冲。
    ///
    /// 必须晚于同帧 `ToolInputStarted` / `ToolInputEnded` 展示事件消费；
    /// 绝不可从 `ToolInputEnded` 直接推导可执行，必须遵循各协议确认边界。
    fn take_confirmed_tool_calls(&mut self) -> Vec<ConfirmedToolCall> {
        Vec::new()
    }

    /// 若最近一帧校验失败返回 `Err`，但同帧包含可信的 `Usage`（如终帧校验失败但带账单），
    /// 返回该 `Usage` 供计费路径单次落账，同时绝不放行未校验的工具事件。
    fn take_failed_frame_usage(&mut self) -> Option<crate::db::chat::Usage> {
        None
    }
}

/// 按 transport 构造解码器。
///
/// `response_seq` 是**本次模型响应**的进程内唯一序号（见 [`next_response_seq`]）。
/// 有原生 call ID 的协议忽略它；Google 协议没有原生 ID，必须靠它在合成 ID 里
/// 区分“同一会话内的第 N 次模型采样”，否则两次采样的同名调用会撞上
/// `UNIQUE(session_id, call_id)`。
pub fn decoder_for(transport: &str, response_seq: u64) -> Box<dyn StreamDecoder + Send> {
    match transport {
        "anthropic" => Box::new(anthropic::Decoder::default()),
        "google" => Box::new(google::Decoder::new(response_seq)),
        "openai-responses" => Box::new(responses::Decoder::default()),
        // openai 与 openai-compatible 共用 Chat Completions 事件形状。
        _ => Box::new(openai::Decoder::default()),
    }
}

/// 分配一次模型响应的唯一序号：`(request generation, model step)` 的进程内投影。
///
/// 解码器实例按**一次模型响应**创建，因此该序号天然就是“第几次采样”：
/// 需要在合成 call ID 里区分跨响应归属的协议（Google）把它并入 ID，
/// 保证“同响应稳定、跨响应唯一”。
///
/// 起点是一次性随机种子，之后进程内单调递增：随机种子不读系统时钟、也不是
/// 时间戳，只用来让**不同进程**（退出后重新 `/resume` 同一会话）不会从 0 重新
/// 计数而不小心复用上一条会话记录里的 ID。
pub(crate) fn next_response_seq() -> u64 {
    static COUNTER: OnceLock<AtomicU64> = OnceLock::new();
    COUNTER
        .get_or_init(|| AtomicU64::new(random_seed()))
        .fetch_add(1, Ordering::Relaxed)
}

/// 进程级随机种子（只用于 [`next_response_seq`] 的起点）。
///
/// 复用标准库 `RandomState`（HashMap 的 OS 熵种子），不新增依赖、不读时钟。
fn random_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u8(0);
    hasher.finish()
}

/// 把标签拆分器的段列表转换为 delta 列表。
pub(crate) fn segments_to_deltas(segments: Vec<crate::chat::thinking::Segment>) -> Vec<ChatDelta> {
    segments
        .into_iter()
        .map(|segment| {
            ChatDelta::Part(PartDelta {
                kind: segment.kind,
                text: segment.text,
                metadata: None,
            })
        })
        .collect()
}

/// 追加一个 reasoning part delta。
pub(crate) fn reasoning_delta(text: impl Into<String>) -> ChatDelta {
    ChatDelta::Part(PartDelta {
        kind: PartKind::Reasoning,
        text: text.into(),
        metadata: None,
    })
}

/// 安全合并 base URL 与路径：避免重复 `/v1`、保留用户路径前缀。
pub(crate) fn join_url(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    // base 已以 /v1 结尾且 path 以 v1/ 开头时去重。
    if let Some(stripped) = path.strip_prefix("v1/")
        && base.ends_with("/v1")
    {
        return format!("{base}/{stripped}");
    }
    format!("{base}/{path}")
}

/// 从 JSON 对象取字符串字段。
pub(crate) fn json_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// 从 JSON 对象取数字字段（i64）。
pub(crate) fn json_i64(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

/// 从响应帧中提取服务端实报费用（单位：nano-USD，1 USD = 1e9）。
///
/// 优先级：
/// 1. `usage.cost > 0`（OpenRouter / LiteLLM / OpenCode Zen 等网关实报正数 USD）；
/// 2. `usage.opencode.allowance > 0`、`root.opencode.allowance > 0` 或 `root.response.opencode.allowance > 0`
///    （OpenCode Go 订阅在 `cost: 0` 时通过 `opencode.allowance` 报告实际消耗的订阅额度 USD，含实时高峰倍率）；
/// 3. `usage.cost == 0` 或 `opencode.allowance == 0`（显式免费或无正向 allowance 的零计费）；
/// 4. `copilot_usage.total_nano_aiu`（GitHub Copilot 实报 nano-AIU；
///    `1 AIU = $0.01 = 1e7 nano-USD`，换算：`nano_usd = (total_nano_aiu / 100.0).round()`）。
pub(crate) fn extract_reported_cost_nano_usd(root: &Value, usage: Option<&Value>) -> Option<u64> {
    let reported_cost = usage
        .and_then(|u| u.get("cost"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0);
    if let Some(cost_usd) = reported_cost.filter(|v| *v > 0.0) {
        return Some((cost_usd * 1_000_000_000.0).round() as u64);
    }
    let opencode_allowance = usage
        .and_then(|u| u.get("opencode"))
        .or_else(|| root.get("opencode"))
        .or_else(|| root.get("response").and_then(|r| r.get("opencode")))
        .and_then(|oc| oc.get("allowance"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0);
    if let Some(allowance_usd) = opencode_allowance.filter(|v| *v > 0.0) {
        return Some((allowance_usd * 1_000_000_000.0).round() as u64);
    }
    if reported_cost.is_some() || opencode_allowance.is_some() {
        return Some(0);
    }
    let copilot_nano_aiu = root
        .get("copilot_usage")
        .or_else(|| root.get("response").and_then(|r| r.get("copilot_usage")))
        .and_then(|c| c.get("total_nano_aiu"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0);
    if let Some(nano_aiu) = copilot_nano_aiu {
        return Some((nano_aiu / 100.0).round() as u64);
    }
    None
}

/// 构造 OpenAI 风格 usage 增量（prompt/completion/total_tokens，兼容 DeepSeek/Z.ai/Moonshot 缓存字段）。
pub(crate) fn openai_usage(value: &Value) -> Option<ChatDelta> {
    let usage = value.get("usage");
    let input = usage.and_then(|u| json_i64(u, "prompt_tokens"));
    let output = usage.and_then(|u| json_i64(u, "completion_tokens"));
    let cache_read = usage.and_then(|u| {
        u.get("prompt_tokens_details")
            .and_then(|details| json_i64(details, "cached_tokens"))
            .or_else(|| json_i64(u, "prompt_cache_hit_tokens"))
            .or_else(|| json_i64(u, "cached_tokens"))
            .or_else(|| json_i64(u, "cache_read_input_tokens"))
    });
    let cache_write = usage.and_then(|u| {
        json_i64(u, "cache_created_input_tokens")
            .or_else(|| json_i64(u, "cache_creation_input_tokens"))
    });
    let reasoning = usage.and_then(|u| {
        u.get("completion_tokens_details")
            .and_then(|details| json_i64(details, "reasoning_tokens"))
            .or_else(|| json_i64(u, "reasoning_tokens"))
    });
    let reported_cost_nano_usd = extract_reported_cost_nano_usd(value, usage);
    if input.is_none()
        && output.is_none()
        && cache_read.is_none()
        && cache_write.is_none()
        && reasoning.is_none()
        && reported_cost_nano_usd.is_none()
    {
        return None;
    }
    Some(ChatDelta::Usage(crate::db::chat::Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning,
        reported_cost_nano_usd,
    }))
}

#[cfg(test)]
mod tests;

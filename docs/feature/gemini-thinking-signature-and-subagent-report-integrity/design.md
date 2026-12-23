# Gemini 思考签名往返、原生传输去标签与 Subagent 报告完整性设计方案

> - 状态：已完成并合入 `dev`（Grill Me 5 项 + 桌面复测 2 项 + Review P0–P3 全部闭环，详见 `review.md`）
> - 归属目录：`docs/feature/gemini-thinking-signature-and-subagent-report-integrity/`
> - 取证来源：`~/.lx-t-dev/db/lx.db`（`sess-18f34af2e1a0dd88-b`、`sess-18f3bd7298a18338-0`）与 `/Users/yonah/projects/agent/opencode-v2`
> - 遵循规范：`docs/standards/code-writing-standards.md`、`docs/standards/project-directory-structure.md`、`docs/standards/tui-design-requirements.md`

---

## 1. 背景与取证分析

### 1.1 会话取证总表（`~/.lx-t-dev/db/lx.db`）

| 目标会话 | 模型与传输 | 数据库关键现象 | 根因归类 |
|---|---|---|---|
| `sess-18f34af2e1a0dd88-b` (`v2-lx长任务`) | `seq=23` 从 `opencode-go / deepseek-v4.1-flash (high)` 切换至 `google / gemini-4-neon (high)`；日志确认走原生 `transport="google"` (`:streamGenerateContent`) | Google 轮次共落库 `reasoning` 9 段（5,708 字符，全为英文 thought summary）与 `text` 124 段（38,119 字符）；Turn 10 (`msg-18f37015abbcdbe8-2db`) 仅 1 段 `reasoning` + 100 段中文过程独白 `text`（31,131 字符）；全部 283 个 part 的 `provider_metadata_json` 均为 `NULL`；无任何 `<think>` / `<thought>` 标签 | 1) 中文过程独白系模型以 `thought: false`/缺省直接输出的正文（非 `thought: true` 路由错误）；<br>2) `lx-tui` 相比 `opencode-v2` 缺失 `thoughtSignature` 采集/落库/回放、未做 `thinkingBudget` 限幅，且对原生 Google 正文误挂 `TagSplitter` |
| `sess-18f3bd7298a18338-0` (`v3-lx长任务`) | 父会话 `google / gemini-4-neon (high)`；3 个 explorer 子 agent（Turing / Curie / Euler）均走原生 `google / gemini-4-helium (medium)` | Curie 终答 `msg-18f3bd879b23fef0-5b` 仅前 101 字符在 `pos=24 (text)`，后 3,161 字符全部落入 `pos=25 (reasoning)`；Turing 终答 `msg-18f3bd8533f0a9b0-3a` 被切成 `text/reasoning` 交替 6 段（4,972 字符落入 `pos=32,34,36 (reasoning)`）；Euler 未提及标签故 5,098 字符完整落在 `pos=27 (text)`；父会话收到的汇报被严重截断（Curie 101 字符、Turing 395 字符） | 1) 原生 `google` 传输把 `thought == false` 正文喂给 `TagSplitter`（`src/chat/transport/google/mod.rs:506-508`）；<br>2) `TagSplitter::feed` 不识别 Markdown 行内代码/围栏代码块，把报告里的 `` `<think>` `` / `` `<thinking>` `` 当作真实标签剥离并翻转 `in_reasoning = true`；<br>3) `exec/subagent/settle.rs::last_text_body` 仅取最后一个非空 `text` part，`event/chat/subagent/settle.rs::last_text_segment` 遇 `Reasoning` 即截断 |

### 1.2 问题一深度拆解：对照 `opencode-v2` 的 Gemini 协议差距

查阅 `/Users/yonah/projects/agent/opencode-v2` 后，原生 Gemini 协议核心实现位于：
- `packages/ai/src/protocols/gemini.ts`（`fromRequest` L425-475、`lowerMessages` L297-423、`step` L609-771、`finish` L567-607）
- `packages/ai/src/protocols/shared.ts`（`fitThinkingBudget` L196-197）
- `packages/core/src/session/runner/to-llm-message.ts`（`assistant` L146-225）

| 能力维度 | `opencode-v2` 现状 | `lx-tui` 现状 | 影响 |
|---|---|---|---|
| `thought` 与正文区分 | 严格仅按 `part.thought === true` 路由，**绝不对原生 Gemini 正文跑 `<think>` 标签拆分**（`gemini.ts:711-729`） | `thought == false` 正文喂给 `self.splitter.feed(text)`（`google/mod.rs:506-508`） | 正文含 `` `<think>` `` 时直接把后半段吞入思考块（直接引发问题二） |
| `thoughtSignature` 采集 | 从每个 `part` 提取 `thoughtSignature`，按 `thought` / `text` / `functionCall` 分别记录，**即使 `part.text === ""` 也保留尾部签名**（`gemini.ts:695-699, 577-590`） | 完全忽略 `thoughtSignature`，`agent_message_part.provider_metadata_json` 全为 `NULL`，`agent_tool_call` 无该列 | 多步工具循环丢失模型思考加密态，破坏 Gemini 推理连续性 |
| `thoughtSignature` 回放 | `to-llm-message.ts:147-217` 按 `sameModel` 隔离元数据（中断消息尾部不带签名）；`gemini.ts:343-370` 回放 `reasoning` (`thought: true` + `thoughtSignature`)、`text` (`thoughtSignature`)、`functionCall` (`thoughtSignature`，仅当轮首个无签名调用兜底 `skip_thought_signature_validator`) | `ModelItem` 无 `AssistantReasoning` 与 `provider_metadata_json`；`google/mod.rs:189-198` 对所有 `functionCall` 硬编码 `skip_thought_signature_validator` | 同模型多轮工具链无法复用真实思考签名；每次都绕过校验器 |
| `thinkingBudget` 限幅 | `MIN_THINKING_BUDGET = 512`，`fitThinkingBudget(budget, maxTokens, 512)` 限制不超过 `maxTokens / 2`（`<= 0` 原样透传） | 直接透传原始 `thinkingBudget` | 当 `thinkingBudget >= maxTokens` 时可能导致思考耗尽输出预算、正文为空 |
| `thought=false` 正文独白 | 不做启发式分类，原样作为可见正文 | 原样作为可见正文 | 双方一致；不做不可控的文本启发式改判 |

### 1.3 问题二深度拆解：为何 Subagent 报告被切进思考块并截断

1. **传输层误用 `TagSplitter`**：`google`、`anthropic`、`responses` 三个 transport 均已具备协议原生结构化思考事件（`part.thought`、`thinking_delta`、`response.reasoning_*.delta`），却仍在正文增量路径调用了 `self.splitter.feed(text)`。
2. **`TagSplitter` 缺乏 Markdown 代码上下文感知**：`src/chat/thinking/mod.rs:41-77` 在原始字符流上裸扫 `<think>` / `<thinking>` / `</think>` / `</thinking>`。当子 agent 在技术分析报告中用反引号或代码块引用标签（例如 `` `<think>` ``）时，状态机直接吃掉标签并翻转 `in_reasoning`，使后续全部报告正文进入 `PartKind::Reasoning`。
3. **报告提取逻辑过于脆弱**：
   - `src/chat/agent/exec/subagent/settle.rs:803-810` 的 `last_text_body(parts: &[ChatPart])` 仅取最后一个非空 `kind == "text"` 的单个 `ChatPart`。一旦某段最终正文被 `provider_metadata_json`（如 `thoughtSignature`）或中途思考块拆成多个 `text` part，就会丢失前面的正文。
   - `src/event/chat/subagent/settle.rs:869-891` 的 `last_text_segment(message)` 逆序收集连续 `Text` part，遇到任意 `Tool` 或 `Reasoning` 均 `break`，导致最终回答中穿插一段思考块时前半段正文被丢弃。

---

## 2. 已确认的 5 项架构决策（Grill Me 收口）

| # | 决策主题 | 已确认方案 | 核心不变量 |
|---|---|---|---|
| 1 | Gemini 原生协议对齐范围 | 对齐 `opencode-v2`：移除原生 Google 传输的 `TagSplitter`，补齐 `thoughtSignature` 采集/落库/回放与 `thinkingBudget` 限幅；不对 `thought=false` 正文独白做启发式改判或修改系统提示词 | 原生 Google `thought` 布尔值是思考/正文的唯一真源 |
| 2 | `TagSplitter` 作用范围与升级 | 从 `google`、`anthropic`、`responses` 三个原生结构化思考传输中彻底移除 `TagSplitter`；仅 `openai` 保留，并升级 `TagSplitter` 忽略 Markdown 行内代码（`` `...` ``）与围栏代码块（```` ``` ```` / `~~~`）内的字面量标签 | 原生结构化传输绝不因正文内容触发标签误切；`openai` 兼容网关在讨论标签时也不误切 |
| 3 | Subagent 报告正文提取 | 统一 `exec/subagent/settle.rs` 与 `event/chat/subagent/settle.rs`：按「最后一次 `Tool` 边界之后的所有非空 `Text` part 拼接」，跳过中间穿插的 `Reasoning`，仅在 `Tool` 边界截断（若结尾全是工具则回退最近工具段之前的文本） | 工具调用前的过程独白不进报告；终轮内被签名或思考块分段的正文不截断 |
| 4 | `thoughtSignature` 持久化与 DB 迁移 | 新增增量迁移 v56：`ALTER TABLE agent_tool_call ADD COLUMN provider_metadata_json TEXT`（`SCHEMA_VERSION: 55 -> 56`）；在 `ChatDelta::ToolInputEnded`、`agent_tool_call`、`ModelItem`、`HistoryBlock` 透传 `provider_metadata_json` 及 `AssistantReasoning` | 轻量可空列迁移、零整表重建；`/resume` 与 `fork` 后工具签名完整保留 |
| 5 | 跨模型回放与历史数据策略 | Google 元数据采用命名空间 JSON `{"google":{"thoughtSignature":"..."}}`；签名严格按 `sameModel`（同 provider 且同 model_id）隔离，中断/失败消息的尾部孤立 `reasoning` 与尾部 `text` 签名不回放；`!sameModel` 时直接跳过历史 `reasoning` 并剥离签名，由 `google` 协议对无签名 `functionCall` 自动兜底 `skip_thought_signature_validator`；历史已落库旧会话不做回溯洗库 | 跨模型切换不把 DeepSeek 等数十万字符历史思考塞进 Gemini；与 Anthropic `{"signature":...}` 命名空间隔离 |

---

## 3. 详细模块设计

### 3.1 元数据约定与公共辅助（Google 命名空间）

在 `src/chat/transport/google/mod.rs`（或 `src/chat/transport/google/signature.rs`）中定义统一的 Google 元数据编解码函数，禁止在多处手拼 JSON 字符串：

```rust
/// Google Gemini 官方哨兵：当同轮首个 functionCall 缺失真实签名时用于跳过校验。
const SKIP_THOUGHT_SIGNATURE_VALIDATOR: &str = "skip_thought_signature_validator";
/// Gemini 2.5 Flash-Lite 等模型要求的最小正思考预算（对齐 opencode-v2）。
const MIN_THINKING_BUDGET: i64 = 512;

/// 构造落库用的命名空间 JSON：`{"google":{"thoughtSignature":"..."}}`。
pub(crate) fn encode_google_signature(signature: &str) -> Option<String> {
    let trimmed = signature.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "google": { "thoughtSignature": trimmed }
    }).to_string())
}

/// 从 `provider_metadata_json` 中提取 `google.thoughtSignature`。
/// 非法 JSON、其他供应商元数据（如 Anthropic `{"signature":...}`）均返回 `None`。
pub(crate) fn extract_google_signature(metadata_json: Option<&str>) -> Option<String> {
    let raw = metadata_json?;
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    value
        .get("google")
        .and_then(|google| google.get("thoughtSignature"))
        .and_then(serde_json::Value::as_str)
        .filter(|sig| !sig.is_empty())
        .map(ToOwned::to_owned)
}

/// 按 `max_tokens / 2` 限幅思考预算（对齐 opencode-v2 `shared.ts:196-197`）。
/// `budget <= 0`（关闭或动态 `-1`）或未设置 `max_tokens` 时原样返回。
pub(crate) fn fit_thinking_budget(budget: i64, max_tokens: Option<u64>) -> i64 {
    if budget <= 0 {
        return budget;
    }
    let Some(max_tokens) = max_tokens else {
        return budget;
    };
    let half = (max_tokens / 2) as i64;
    if budget <= half {
        budget
    } else {
        half.max(MIN_THINKING_BUDGET)
    }
}
```

> **注意**：`ChatRequest` 需检查是否已有 `max_tokens: Option<u64>` 字段；若在 `google::build` 中可读取 `request.max_tokens`（或 `generationConfig.maxOutputTokens` 来源），统一传入 `fit_thinking_budget`。

---

### 3.2 数据库迁移 v56 与读写适配

#### 3.2.1 Schema 版本与迁移文件
- `src/db/mod.rs`：`pub const SCHEMA_VERSION: i64 = 56;`
- 新增 `src/db/migration/v56_tool_call_provider_metadata.rs`（及外部测试 `src/db/migration/v56_tool_call_provider_metadata/tests.rs`）：
  ```rust
  /// v55 -> v56：为 `agent_tool_call` 增加可空列 `provider_metadata_json`
  ///（持久化 Gemini `functionCall` 的 `thoughtSignature` 等供应商专属元数据）。
  pub(super) fn migrate_to_v56(conn: &rusqlite::Connection) -> Result<()> {
      if !super::has_column(conn, "agent_tool_call", "provider_metadata_json")? {
          conn.execute(
              "ALTER TABLE agent_tool_call ADD COLUMN provider_metadata_json TEXT",
              [],
          )?;
      }
      Ok(())
  }
  ```
- 在 `src/db/migration.rs` 中接入 `if version < 56 { v56_tool_call_provider_metadata::migrate_to_v56(&conn)?; set_user_version(&conn, 56)?; }`。
- 新建库初始化 DDL（`src/db/migration/schema/legacy.rs` 或对应最新初始化建表 SQL）同步补上 `provider_metadata_json TEXT`。

#### 3.2.2 DB 模型与查询/写入/Fork 同步
- `src/db/chat/mod.rs`：
  - `ToolCallRecord` 新增 `pub provider_metadata_json: Option<String>`。
  - `load_chat_session` 查询 `agent_tool_call` 时增加 `provider_metadata_json` 列并映射到 `ToolCallRecord`。
- `src/db/chat/tools/`（工具调用落库写入路径）：
  - 工具调用插入/更新参数时持久化 `provider_metadata_json`（初始 `None`，在 `ToolInputEnded` / `record_tool_call` 写入非空值）。
- `src/db/chat/fork/rows.rs`：
  - 复制 `agent_tool_call` 行时一并复制 `provider_metadata_json`，确保 `/fork` 后的会话不丢失工具签名。

---

### 3.3 事件层、上下文模型与 `sameModel` 回放规则

#### 3.3.1 `ChatDelta` 与 `ModelItem` 扩展（`src/chat/events.rs`）
```rust
pub enum ChatDelta {
    // ... 既有变体不变 ...
    ToolInputEnded {
        call_id: String,
        arguments_json: String,
        /// 供应商专属工具调用元数据（如 Gemini `{"google":{"thoughtSignature":"..."}}`）。
        provider_metadata_json: Option<String>,
    },
    // ...
}

pub enum ModelItem {
    UserText(String),
    UserContent {
        text: String,
        images: Vec<ModelImage>,
    },
    /// assistant 思考块（仅同模型历史或本轮内多步循环回放；非 Google 传输忽略）。
    AssistantReasoning {
        text: String,
        provider_metadata_json: Option<String>,
    },
    /// assistant 可见正文（可携带供应商元数据，如 Gemini text part 的 thoughtSignature）。
    AssistantText {
        text: String,
        provider_metadata_json: Option<String>,
    },
    /// assistant 发起的一次工具调用。
    AssistantToolCall {
        call_id: String,
        name: String,
        input: serde_json::Value,
        provider_metadata_json: Option<String>,
    },
    ToolResult {
        call_id: String,
        content: String,
        is_error: bool,
        images: Vec<ModelImage>,
    },
}
```
> 为减小对既有测试与调用点的机械修改，可在 `ModelItem` 上提供便捷构造器 `ModelItem::assistant_text(text: impl Into<String>) -> Self`（或将 `AssistantText` 保持清晰结构体变体并统一更新匹配处；执行阶段按编译器全量检查逐点更新，确保无遗漏）。

#### 3.3.2 `HistoryBlock` 扩展（`src/chat/transport/tools/mod.rs`）
```rust
pub(crate) enum HistoryBlock {
    Text {
        role: Role,
        text: String,
        provider_metadata_json: Option<String>,
    },
    Reasoning {
        text: String,
        provider_metadata_json: Option<String>,
    },
    UserContent {
        text: String,
        images: Vec<crate::chat::events::ModelImage>,
    },
    ToolCall {
        call_id: String,
        name: String,
        input: Value,
        provider_metadata_json: Option<String>,
    },
    ToolResult {
        call_id: String,
        name: String,
        content: String,
        is_error: bool,
        images: Vec<crate::chat::events::ModelImage>,
    },
}
```
- `openai/mod.rs`、`anthropic/mod.rs`、`responses/mod.rs` 在匹配 `HistoryBlock::Reasoning { .. }` 时直接 `continue` 跳过（忽略），且忽略 `Text`/`ToolCall` 的 `provider_metadata_json`（行为零回归）。

#### 3.3.3 历史回放 `sameModel` 与中断尾部保护（`src/chat/context/replay.rs`）
对齐 `opencode-v2` `to-llm-message.ts:146-217` + 决策 5（方案 A2）：

```rust
/// 目标模型标识（用于 `sameModel` 判定）。
pub(crate) struct ReplayModel<'a> {
    pub provider: &'a str,
    pub model_id: &'a str,
}

fn is_same_model(message: &ChatMessage, target: Option<ReplayModel<'_>>) -> bool {
    let Some(target) = target else {
        return false;
    };
    message.model_provider.as_deref() == Some(target.provider)
        && message.model_id.as_deref() == Some(target.model_id)
}
```

在 `assistant_items(message: &ChatMessage, target: Option<ReplayModel<'_>>) -> Vec<ModelItem>` 中：
1. 计算 `same_model = is_same_model(message, target)` 与 `is_cut = message.status != "complete"`。
2. 将 `message.parts` 与 `message.tools` 按 `position` 合并排序为 `steps`。
3. 预计算 `last_step_index`（用于 `is_cut` 尾部保护）与每个 `index` 之后是否存在可回放的 `Tool` 或非空 `text` part（`has_following_output[i]`）。
4. 遍历 `steps`：
   - **`Step::Part(part)` 且 `part.kind == "reasoning"`**：
     - 若 `!same_model`：**直接跳过**（决策 5 A2：不把跨模型历史思考塞进新模型上下文）。
     - 若 `is_cut && !has_following_output[i]`：跳过尾部孤立思考。
     - 若 `part.content.is_empty() && part.provider_metadata_json.is_none()`：跳过空块。
     - 否则先冲刷当前累积的 `text` 缓冲（若有），再推入 `ModelItem::AssistantReasoning { text: part.content.clone(), provider_metadata_json: part.provider_metadata_json.clone() }`。
   - **`Step::Part(part)` 且 `part.kind == "text"`**：
     - 计算 `meta = if same_model && !(is_cut && i == last_step_index) { part.provider_metadata_json.clone() } else { None }`。
     - 若 `meta.is_some()` 或当前缓冲已有不同 `meta`：先冲刷已有缓冲，再以独立 `ModelItem::AssistantText { text, provider_metadata_json: meta }` 保留签名边界；无元数据的连续纯文本仍合并，保持与旧逻辑一致。
   - **`Step::Tool(tool)`**：
     - 调用 `replay_pair(tool, same_model)`：仅 `same_model` 时保留 `tool.provider_metadata_json.clone()`，否则置 `None`。
     - 冲刷文本缓冲后推入 `call` 与 `result`。
5. 兼容既有测试：`estimate_tokens` / `auto_compact.rs` / `cache_diag.rs` 补全 `ModelItem::AssistantReasoning` 分支（`cache_diag` 纳入哈希，`auto_compact` 摘要不把内部思考拼进可见对话摘要，token 估算计入 `estimate_tokens(text)`）。

#### 3.3.4 本轮内多步工具循环的签名保留（`src/chat/agent_loop/`）
在单次 turn 内（如 step 0 发起工具调用 → step 1 把工具结果回传模型），历史尚未从 DB 重载，而是通过 `AgentLoop` 内存中的 `TurnContext::items`（`src/chat/agent_loop/context.rs:325` `push_response`）推进：
- `StreamAccumulator`（或 `agent_loop` 收集本步增量处）需按出现顺序收集本步的：
  - `AssistantReasoning { text, provider_metadata_json }`（同 kind 连续增量合并，遇到非空 `metadata` 绑定到当前块或新开块，与 `append_stream_delta` 语义一致）
  - `AssistantText { text, provider_metadata_json }`
  - `ReadyToolCall` 新增 `pub provider_metadata_json: Option<String>`（从 `ChatDelta::ToolInputEnded` 获取，并透传给 DB `record_tool_call` 与 `push_response`）。
- `push_response` 按本步真实片段顺序把 `AssistantReasoning` / `AssistantText` / `AssistantToolCall` 推入 `self.items`（同轮必为 `same_model`），确保 Gemini step 1 立即拿到 step 0 的真实 `thoughtSignature`。

---

### 3.4 原生传输层改动

#### 3.4.1 `src/chat/transport/google/mod.rs`
1. **移除 `TagSplitter`**：
   - 删除 `Decoder` 的 `splitter: TagSplitter` 字段与 `use crate::chat::thinking::TagSplitter;`。
   - `Decoder::finish(&mut self)` 返回 `Vec::new()`。
2. **流式解码 `thoughtSignature` 与 `thought`（`Decoder::decode_frame`）**：
   - 遍历 `candidates[].content.parts[]`：
     - 提取 `let sig_meta = part.get("thoughtSignature").and_then(Value::as_str).and_then(encode_google_signature);`
     - 若为 `functionCall` 对象：将 `sig_meta` 传入 `absorb_function_call`，写入 `ChatDelta::ToolInputEnded { call_id, arguments_json, provider_metadata_json: sig_meta }`。
     - 否则读取 `let thought = part.get("thought").and_then(Value::as_bool).unwrap_or(false);` 与 `let text = part.get("text").and_then(Value::as_str).unwrap_or("");`：
       - 若 `text.is_empty() && sig_meta.is_none()`：`continue`。
       - 若 `thought`：直接发出 `ChatDelta::Part(PartDelta { kind: PartKind::Reasoning, text: text.to_string(), metadata: sig_meta })`。
       - 若 `!thought`：直接发出 `ChatDelta::Part(PartDelta { kind: PartKind::Text, text: text.to_string(), metadata: sig_meta })`（**不再经过 `TagSplitter`**）。
   - 注意：`append_stream_delta`（`src/app/state/lx/chat/stream.rs:62-111`）已支持「空文本 + `Some(metadata)` 绑定到最后一个同 `kind` 且 `metadata.is_none()` 的 step」，恰好承接 Gemini 尾部空文本签名 part；需核对非空文本 + `Some(metadata)` 的合并/追加路径确保不丢失签名。
3. **请求构建 `contents_of`**：
   - 维护 `let mut has_signed_tool_call = false;`（每当写入 `role != "model"` 时重置为 `false`）。
   - `HistoryBlock::Reasoning { text, provider_metadata_json }`：
     - 构造 `part = json!({"text": text, "thought": true})`，若有 `extract_google_signature(provider_metadata_json.as_deref())`，写入 `part["thoughtSignature"] = json!(sig)`；推入 `role = "model"`。
   - `HistoryBlock::Text { role, text, provider_metadata_json }`：
     - 构造 `part = json!({"text": text})`，仅 `role == Role::Assistant` 且存在 `google.thoughtSignature` 时写入 `part["thoughtSignature"]`；推入 `google_role(role)`；若 `role == Role::User` 重置 `has_signed_tool_call = false`。
   - `HistoryBlock::ToolCall { name, input, provider_metadata_json, .. }`：
     - 提取 `let sig = extract_google_signature(provider_metadata_json.as_deref());`
     - 签名选择逻辑完全对齐 `opencode-v2`（`gemini.ts:362-368`）：
       ```rust
       let effective_sig = match sig {
           Some(real_sig) => {
               has_signed_tool_call = true;
               Some(real_sig)
           }
           None if !has_signed_tool_call => {
               Some(SKIP_THOUGHT_SIGNATURE_VALIDATOR.to_string())
           }
           None => None,
       };
       let mut part = json!({
           "functionCall": { "name": name, "args": input }
       });
       if let Some(sig) = effective_sig {
           part["thoughtSignature"] = json!(sig);
       }
       push_parts(&mut contents, "model", part);
       ```
   - `HistoryBlock::ToolResult { .. }`：写入 `role = "user"` 并重置 `has_signed_tool_call = false`。
4. **`thinkingBudget` 限幅（`google::build`）**：
   - 对 `thinking_config` 中的 `thinkingBudget`（含 `legacy_tool_media_model` 映射出的预算），调用 `fit_thinking_budget(budget, request.max_tokens)`。

#### 3.4.2 `src/chat/transport/anthropic/mod.rs` 与 `src/chat/transport/responses/mod.rs`
- `anthropic/mod.rs`：
  - 删除 `Decoder.splitter: TagSplitter` 与 `use crate::chat::thinking::TagSplitter;`。
  - `text_delta` 分支直接发出 `ChatDelta::Part(PartDelta { kind: PartKind::Text, text: text.to_string(), metadata: None })`。
  - `Decoder::finish` 返回 `Vec::new()`。
- `responses/mod.rs`：
  - 删除 `Decoder.splitter: TagSplitter` 与 `use crate::chat::thinking::TagSplitter;`。
  - `response.output_text.delta` 分支直接发出 `ChatDelta::Part(PartDelta { kind: PartKind::Text, text: text.to_string(), metadata: None })`。
  - `Decoder::finish` 返回 `Vec::new()`。

---

### 3.5 `TagSplitter` 升级：Markdown 代码上下文感知（`src/chat/thinking/mod.rs`）

仅 `src/chat/transport/openai/mod.rs` 保留 `TagSplitter`。为其增加跨 chunk 稳定的 Markdown 代码状态跟踪，确保代码中的 `` `<think>` `` / `` `<thinking>` `` / `` `</think>` `` / `` `</thinking>` `` 绝不翻转 `in_reasoning`：

```rust
#[derive(Debug, Default)]
pub struct TagSplitter {
    /// 当前是否处于 `<think>`/`<thinking>` 思考段内。
    in_reasoning: bool,
    /// 尚未判定的尾部缓冲（可能是半截标签或半截围栏标记）。
    pending: String,
    /// 是否位于行首（或行首仅有最多 3 个空格，用于识别围栏代码块开/闭）。
    at_line_start: bool,
    /// 行首已见到的前导空格数（0..=3）。
    leading_spaces: u8,
    /// 当前围栏代码块状态：`Some((fence_char, fence_len))`（``'`'`` 或 `'~'`，`len >= 3`）。
    fenced_code: Option<(char, usize)>,
    /// 当前行内代码反引号数量（`0` 表示不在行内代码中）。
    inline_code_ticks: usize,
    /// 连续换行计数（`\n\n` 空行用于重置未闭合的孤立反引号，防止单个孤立 `` ` `` 永久屏蔽后续标签）。
    consecutive_newlines: u8,
}
```

**核心状态转换规则：**
1. **围栏代码块优先**：
   - 在 `at_line_start && leading_spaces <= 3 && inline_code_ticks == 0` 位置，若出现连续 `>= 3` 个 `` ` `` 或 `~`：
     - 当前不在围栏内 → 进入 `fenced_code = Some((ch, count))`（注：CommonMark 要求反引号围栏的 info string 不含反引号；简单按首行其余字符直到 `\n` 视为 info string 即可）。
     - 当前已在同字符围栏内且 `count >= open_len` 且该行后续仅空白/换行 → 退出 `fenced_code = None`。
   - 处于 `fenced_code.is_some()` 时：**完全不匹配** `OPEN_TAGS` / `CLOSE_TAGS`，原样按当前 `in_reasoning` 吐出。
2. **行内代码跨度**：
   - 不在围栏内时，遇到连续 `k >= 1` 个 `` ` ``：
     - 若 `inline_code_ticks == 0` → 设为 `inline_code_ticks = k`。
     - 若 `inline_code_ticks == k` → 闭合，设为 `inline_code_ticks = 0`。
     - 若遇到连续两个换行（`\n\n`，段落边界）且 `inline_code_ticks > 0` → 重置 `inline_code_ticks = 0`（防止自然语言里落单的反引号永久关闭标签识别）。
   - 处于 `inline_code_ticks > 0` 时：**完全不匹配** `OPEN_TAGS` / `CLOSE_TAGS`，原样吐出。
3. **跨 chunk 边界缓冲**：
   - 尾部若以反引号/波浪线串结尾（可能是跨 chunk 的 ` `` ` + `` ` `` 或 `~~` + `~`）或以候选标签真前缀结尾（仅在非代码态时），保留在 `pending` 中等待下一 chunk 判定；`finish()` 时按当前 `in_reasoning` 全部吐出。
4. **不在代码态时**：
   - 保持既有精确匹配逻辑（`<think>` / `<thinking>` 开启、`</think>` / `</thinking>` 关闭），对非代码态的真实思考标签 100% 向后兼容。

---

### 3.6 Subagent 报告正文提取统一（`exec` 与 `event` 双路径）

#### 3.6.1 `src/event/chat/subagent/settle.rs`（`last_text_segment`）
修改 `last_text_segment`（L869-891）：
- 逆序遍历 `message.steps`：
  - 遇到 `AssistantStepView::Part { part, .. }` 且 `part.kind == PartKind::Text`：收集 `part.content`（非空即置 `found = true`）。
  - 遇到 `AssistantStepView::Part { part, .. }` 且 `part.kind == PartKind::Reasoning`：**跳过继续向前扫描**（不再 `break`！）。
  - 遇到 `AssistantStepView::Tool { .. }`：若 `found` 则 `break`；若 `!found` 则继续向前扫描（保持「结尾全是工具时回退到最近工具段之前的文本」语义）。
- 翻转 `chunks` 并 `concat()` 返回。

```rust
/// 取单条 assistant 消息最后一次工具调用之后的全部非空 `Text` part 拼接
///（跳过中间穿插的 `Reasoning`，仅在 `Tool` 边界截断；若结尾全是工具则回退最近工具段之前的文本）。
fn last_text_segment(message: &crate::app::state::ChatMessageView) -> Option<String> {
    let mut chunks = Vec::new();
    let mut found = false;
    for step in message.steps.iter().rev() {
        match step {
            crate::app::state::AssistantStepView::Part { part, .. }
                if part.kind == crate::chat::events::PartKind::Text
                    && (!part.content.trim().is_empty() || found) =>
            {
                chunks.push(part.content.as_str());
                found = true;
            }
            crate::app::state::AssistantStepView::Tool { .. } if found => break,
            _ => {}
        }
    }
    if !found {
        return None;
    }
    chunks.reverse();
    let joined = chunks.concat();
    (!joined.trim().is_empty()).then_some(joined)
}
```

#### 3.6.2 `src/chat/agent/exec/subagent/settle.rs`（`last_text_body`）
核查 `ChildHandle`（`src/chat/agent/exec/subagent/`）：
- `ChildHandle` 当前仅维护 `parts: Vec<ChatPart>`，未记录工具调用插入点。
- 在 `ChildHandle` 中新增 `tool_part_boundaries: Vec<usize>`（每次该子 agent 发生工具调用落位时，记录当前 `handle.parts.len()`，去重递增）。
- 重写 `last_text_body(parts: &[ChatPart], tool_boundaries: &[usize]) -> String`：
  - 将 `parts` 按 `tool_boundaries` 划分为若干「工具间片段」（从最后一段向前遍历）；
  - 对每个片段，按正序拼接其中所有 `part.kind == "text"` 的内容（自动跳过 `part.kind == "reasoning"`）；
  - 返回最后一个 `trim()` 非空的片段拼接结果；若全为空则返回 `String::new()`。
- 这样 `exec` 路径与 `event` 路径在以下所有场景下语义 100% 一致：
  - 终轮含多个被 `provider_metadata_json` 拆分的 `text` part → 完整拼接；
  - 终轮含 `text -> reasoning -> text` → 跳过 `reasoning`，完整拼接两段 `text`；
  - 前置工具调用前有过程独白 `text -> tool -> text` → 只取工具后的最终 `text`；
  - 结尾全是工具调用 `text -> tool` → 回退取工具前的 `text`。

---

### 3.7 补充修复：OpenAI 结构化推理旁路与 `read` 工具 `NotFound` 诊断

1. **OpenAI 兼容传输结构化推理旁路（`src/chat/transport/openai/mod.rs`）**：
   - `Decoder` 新增 `saw_structured_reasoning: bool`：一旦本响应收到非空原生结构化推理字段（`reasoning_content` / `reasoning` / `reasoning_text` / `reasoning_details`，且当前不处于标签思考块内），先冲刷 `splitter` 残余并置位，后续 `delta.content` 直出 `PartKind::Text` 不再经过 `TagSplitter`；空串占位（如 `reasoning_content: ""`）仍允许旧网关走 Markdown 感知 `TagSplitter`。
2. **`read` 工具 `NotFound` 诊断增强（`src/chat/tools/read.rs`）**：
   - 报错统一附带 `(current working directory: <cwd>)`；
   - 缺失中间父目录时，经词法归一化 `normalize_lexical` 校验严格位于 `ctx.cwd` 内，向上定位首个缺失目录与最近存在父目录并给出相似目录名建议；
   - 父目录存在且词法归一化后位于 `ctx.cwd` 内时，在 `rank <= 1` 兄弟匹配之后、`same_ext`（`rank = 2`）兜底之前执行有界 1 级子目录同名文件探测（先收集上限 512 排序再截断 64，跳过隐藏与构建噪音目录），仅提供 `Did you mean:` 建议、绝不静默代读。
3. **实现细节与实际符号对齐说明**：
   - `ModelItem` 保留 `AssistantText(String)`，新增 `AssistantReasoning { text, provider_metadata_json }` 与 `AssistantSignedText { text, provider_metadata_json }`；
   - `ReplayModel { provider, model }` + `assistant_items_for_model`；`ChatMessageView` / `ToolCallView` 透传 `model_provider`、`model_id` 与 `provider_metadata_json` 以保障 TUI 主聊同模型回放；
   - `google::build` 从 `variant_params` 的 `maxOutputTokens`/`maxTokens` 读取上限并执行 `fit_thinking_budget`（`max_tokens <= 512` 返回 `0`，否则夹在 `[512, max_tokens - 1]` 且不超请求 `budget`）；
   - `ChildHandle` 使用 `tool_positions: Vec<i64>` 记录 DB 分配的 `ticket.position`，并与 `event/chat/subagent/settle.rs` 共用「跨 `Reasoning` 补 `\n\n`、同段签名拆分用 `""` 直连」的报告拼接规则。

## 4. 风险与兼容性评估

| 风险项 | 缓解措施 |
|---|---|
| `SCHEMA_VERSION` 推进至 56 影响已有开发库 | 仅执行幂等 `ALTER TABLE agent_tool_call ADD COLUMN provider_metadata_json TEXT`，无表重建；旧库自动平滑升级，旧数据 `NULL` 自动回退 `skip_thought_signature_validator` |
| `ModelItem::AssistantText` 签名变更影响全仓匹配点 | 变更集中在 `src/chat/`，编译期穷尽检查所有 match 分支；优先提供辅助构造器降低测试样板噪音 |
| `append_stream_delta` 处理带 `metadata` 的非空 Gemini `text` / `reasoning` delta 时可能拆分 part | 保持与 Anthropic `signature_delta` 一致的绑定策略，且 `last_text_segment` / `last_text_body` 已支持多 `text` part 拼接，双保险无截断风险 |
| `TagSplitter` 在 `openai` 中遇到未闭合孤立反引号 `` ` `` | 通过 `\n\n` 段落边界自动重置 `inline_code_ticks = 0`，避免单个 typo 反引号永久关闭后续 `<think>` 识别 |
| 历史已损坏会话（`sess-18f3bd7298a18338-0`） | 按决策 5 不做回溯洗库，仅向前修复新会话与新轮次 |

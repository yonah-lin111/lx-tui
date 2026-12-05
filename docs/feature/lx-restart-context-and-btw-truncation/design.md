# lx 重启后 Agent 上下文丢失与 `/btw` 参考上下文截断修复设计

> 状态：已完成实现、验证与代码评审修复（详见 [task.md](task.md)、[verification.md](verification.md)、[review.md](review.md)）
> 关联任务：[task.md](task.md)
> 问题触发位置：`src/ui/main_content/lx/`（用户侧观测入口与 `/btw` 面板），核心修复落在 `src/chat/context/`、`src/chat/compact.rs`、`src/chat/btw.rs`、`src/event/chat/subagent/context.rs`、`src/chat/agent/exec/subagent/context.rs`
> 复现会话证据：`~/.lx-t-dev/db/lx.db` 主会话 `sess-18ee390da71899e0-50` 及其 `/btw` 子会话 `sess-18ee3c6018f10818-4e`
> 参考实现：`opencode-v2`（`packages/core/src/session/runner/to-llm-message.ts`、`compaction.ts`、`generate.ts`）、`codex-main`（`codex-rs/core/src/tasks/mod.rs`、`context_manager/normalize.rs`、`context-fragments/src/side_conversation.rs`）

---

## 1. 问题背景与现场取证

### 1.1 `sess-18ee390da71899e0-50` 数据库精确取证

通过对 `~/.lx-t-dev/db/lx.db` 只读查询（`agent_session`、`agent_message`、`agent_message_part`、`agent_tool_call`、`agent_compact_checkpoint`、`agent_btw_thread`、`usage_log`），还原该会话完整时间线如下：

- **会话配置**：`model = google/gemini-4-neon (high)`，`limit.context = 1,048,576`，`limit.output = 65,536`；`agent_compact_checkpoint` 为 **0 条**（从未执行 `/compact`）。
- **主会话消息与 token 轨迹**：

| seq | turn | role | status | error_code | 工具数 / 字符数 | `usage_log` input_tokens | `cache_read_tokens` | 说明 |
|---:|---:|---|---|---|---|---:|---:|---|
| 0 | 0 | user | `complete` | — | 0 | — | — | 初始 `# Execute Task`（3 项需求） |
| 1 | 0 | assistant | `complete` | — | 30 / 185,052 | 23,057 → **100,345** | 97,573 | 派 3 个 explorer 子代理，提出 Q1~Q4 |
| 2 | 1 | user | `complete` | — | 0 | — | — | 用户回答 Q1~Q4（`1. a，使用lxc ...`） |
| 3 | 1 | assistant | `complete` | — | 8 / 34,941 | 100,779 → **114,911** | 112,309 | 提出 Q5~Q8（`output_tokens = 2,285`） |
| 4 | 2 | user | `complete` | — | 0 | — | — | 用户回答 Q5~Q8（`5. a\n6. a\n7. a\n8. a`） |
| 5 | 2 | assistant | **`failed`** | `timeout` | **64 / 230,761** | 117,188 → **206,529** | 204,480 | 读完所有目标文件，正要写 `design.md`/`task.md` 时超时 |
| — | — | — | *应用重启* | — | — | — | — | 约 36 分钟后重启恢复会话（ID 计数器归零为 `-0`） |
| 6 | 3 | user | `complete` | — | 0 | — | — | 用户输入 `继续执行`（后被用户 `/rewind` 撤销） |
| 7 | 3 | assistant | `interrupted` | — | 17 / 69,081 | **117,590** → 143,317 | **115,139** | **首步 `input_tokens` 从 206,529 断崖跌回 117,590**，且 `cache_read_tokens = 115,139` 与 Turn 2 第 2 步（`ulog-18ee39f698d96a50-6e6`）逐字相同，随即重读文件 |

- **同一时刻 `/btw` 子会话取证（`btw-18ee3c6018f10fe8-4f` → `sess-18ee3c6018f10818-4e`）**：
  - 锚定在 seq 6（`继续执行`），用户提问：`我问了几个问题？`
  - `usage_log.id = 1447`：`input_tokens = 20,573`，`output_tokens = 454`。
  - 助手思考与回复原文：
    - 思考：`I then checked the <btw-context> element, immediately noticing the <btw-context-truncated/> tag. Further, I see the <main-reference> tag, and that its earlier content was truncated, only showing tool read completions.`
    - 回复：`看不到完整数量——传入这次 /btw 的主对话上下文已被截断，前面的历史消息不在可见范围内。我这里能看到的只有主对话最后一条消息「继续执行」，以及你现在这一条 /btw 问题本身。`

- **排除的伪假设**：
  1. `Database::load_chat_session`（`src/db/chat/mod.rs:288-410`）无 `LIMIT`、无 `status` 过滤，重启后 DB 完整加载了 `seq 0..5` 全部消息、parts 与 102 个工具调用。
  2. `src/ui/main_content/lx/` 的历史快照、时间线与渲染缓存均为纯只读展示，没有截断任何会话数据。
  3. 会话无 `/compact` 记录，且 `gemini-4-neon` 拥有 1M 上下文窗口，未触发 `context::assemble` 的 token 预算裁剪。

### 1.2 两个独立且叠加触发的真实根因

#### 根因 1：主会话与 `/compact` 对 `failed` / `interrupted` 轮次整轮丢弃

- **代码定位**：
  - `src/chat/context/mod.rs:566-569`（`plan_turns`）：
    ```rust
    // 失败/中断轮次整体排除：既不回放正文，也不回放其工具（避免伪造）。
    if user.status != "complete" || assistant.status != "complete" {
        continue;
    }
    ```
  - `src/chat/compact.rs:135-140, 154-156`（`playable_messages`）：同样要求 `user.status == "complete" && assistant.status == "complete"`。
  - `src/event/chat/subagent/context.rs:853-856` 与 `src/chat/agent/exec/subagent/context.rs:86-89`：已放行 `interrupted` / `cancelled`，但仍遗漏 `failed`。
- **实际后果**：
  - 只要上一轮因超时/503 变为 `failed`，或因应用重启/崩溃恢复（`recover_interrupted_streams`，`src/db/chat/mod.rs:785-812`）被标为 `interrupted`，下一轮请求会把**整轮**（包含 `complete` 的 `user` 消息 `5.a~8.a` 以及助手已完成的 64 个工具调用与正文，约 90k tokens）彻底抹除。
  - 同时，状态栏显示层 `LxChat::recompute_context_tokens`（`src/app/state/lx/chat/usage.rs:91-103`）在重启加载后仍读取 `seq 5` 的 `206,529` tokens，用户一发「继续执行」立刻跌回 `117,590` tokens，造成「重启后上下文被截断」的直接失忆现象。

#### 根因 2：`/btw` 被工具原始 JSON 撑爆，且 `trim_reference` 从头部按字符横劈 XML

对 `sess-18ee390da71899e0-50`（`seq 0..5`）逐条套用 `src/chat/btw.rs` 当前算法（`MAX_MESSAGE_CHARS = 8192`、`MAX_TOOL_RESULT_CHARS = 2048`、`MAX_REFERENCE_CHARS = 49152`）的精确统计：

| seq | role | status | 对话正文字符 | 工具数 | 工具 JSON 字符 | 单条总字符 |
|---:|---|---|---:|---:|---:|---:|
| 0 | user | complete | 560 | 0 | 0 | 568 |
| 1 | assistant | complete | 5,331 | 30 | 50,283 | 55,627 |
| 2 | user | complete | 51 | 0 | 0 | 59 |
| 3 | assistant | complete | 4,931 | 8 | 16,568 | 21,512 |
| 4 | user | complete | 19 | 0 | 0 | 27 |
| 5 | assistant | failed | 245 | 64 | 122,955 | 123,213 |
| **合计** | — | — | **11,137 (5.5%)** | **102** | **189,806 (94.4%)** | **201,006** |

- **代码定位（`src/chat/btw.rs`）**：
  1. **硬编码过小上限**（L18）：`const MAX_REFERENCE_CHARS: usize = 48 * 1024;`（49,152 字符），完全无视 `input.context_limit`（如 `gemini-4-neon` 的 1M 窗口）。
  2. **工具 JSON 淹没对话正文**（L228-243）：每条 `completed`/`failed` 工具直接把 `result_json` 截到 2 KiB 平铺进 `<main-reference>`，102 个工具占 94.4%（仅 `seq 5` 一条就是总上限的 2.5 倍），而全部对话正文只有 11,137 字符。
  3. **粗暴按字符从头部截断**（L282-295）：`trim_reference` 用 `text.chars().rev().take(MAX_REFERENCE_CHARS)` 只留尾部 48K 字符并前缀 `<btw-context-truncated/>\n`，直接砍掉 `<btw-context>` / `<main-reference>` 开标签以及 `seq 0..4` 全部历史问答，只留下 `seq 5` 末尾约 24 个读盘工具 JSON + `[user]\n继续执行`。
  4. **未接入 Compact 检查点**（L59-82）：既未读取父会话 `active_checkpoint`，也未读取 `child_session_id` 的 `active_checkpoint`，即使执行过 `/compact` 或自动压缩，下一次 `/btw` 仍会全量渲染原始消息再被截爆。

### 1.3 参考实现对比（`opencode-v2` & `codex-main`）

| 维度 | `opencode-v2` | `codex-main` | `lx-tui` 现有实现 | 本次设计选型 |
|---|---|---|---|---|
| 失败/中断轮的 `user` 消息 | **始终保留**（`to-llm-message.ts` 逐条映射） | **始终保留**（`turn.rs:289` 显式先落盘再采样） | 整轮丢弃（Bug） | **始终保留**（只要 `user.status == "complete"`） |
| 失败/中断轮的 `assistant` 与工具 | `aborted` 全留；非 abort `error` 留至最后一个已执行工具；未执行工具丢弃；空 assistant 省略 | 保留已落盘项；未配对 call 由 `normalize` 补合成 `"aborted"`；中断追加 `<turn_aborted>` | 主会话整轮丢弃；子 agent 仅留 `interrupted`/`cancelled` + `<turn_aborted>` | **统一对齐**：保留已有 `text` + 已终态工具（跳过未终态工具，剥离空 `AssistantText("")`），末尾追加 `<turn_aborted>` 或 `<turn_failed reason="..."/>` |
| Compaction 对失败/中断轮 | 复用 `toLLMMessages`，不丢弃 | 复用 `for_prompt`/`normalize_history`，不丢弃 | `playable_messages` 整轮丢弃 | **与主会话同口径**，纳入并在转写中显式标注状态 |
| `/btw` 历史装配 | `SessionHistory.preview`（从最新 compact 起）+ 同结构历史，无 48K 死截断 | `ForkSnapshot::Interrupted` + `<side_conversation>` 策略 + 边界消息 | `<btw-context>` 文本包裹 + 48K 字符头部硬切 + 无视 compact | **保留 `<btw-context>` 只读边界**（适配 `BTW_SYSTEM_PROMPT` 与只读 `ToolSurface::Btw`）+ **动态预算 + Compact 检查点 + 两级结构化裁剪** |

---

## 2. 已确认的边界决策（Grill Me 闭环）

| # | 决策主题 | 最终结论 | 关键取舍 |
|---|---|---|---|
| Q1 | 修复范围 | **根因 1 + 根因 2 同时修复** | 主会话失忆与 `/btw` 只见最后一条消息互为叠加现象，必须同步闭合 |
| Q2 | 主会话与 `/compact` 对 `failed`/`interrupted` 轮（含零产出轮）的回放口径 | **方案 A（全部保留 + 显式英文终态标记）**：`user.status == "complete"` 且 `assistant.status ∈ {"complete", "interrupted", "failed"}` 均回放（含零产出轮）；`interrupted` 追加 `<turn_aborted>`，`failed` 追加 `<turn_failed reason="..."/>`；`/compact` 同步纳入并标注状态 | 防止用户刚提交关键决策后首包即超时/503 时决策丢失；与子 agent 现有 `<turn_aborted>` 体系一致；四类 transport 同 role 自动合并，协议安全 |
| Q3 | `/btw` 上下文装配架构 | **方案 A（保留 `<btw-context>` 只读包裹 + 动态预算 + Compact 检查点 + 分级结构化裁剪）** | 守住只读隔离边界与 `BTW_SYSTEM_PROMPT` 契约，避免向只读 `ToolSurface::Btw` 注入未声明的写工具调用导致协议 400 |
| Q4 | 子 agent 路径对齐 | **方案 A（一并补齐 `failed` 轮次回放）** | `src/event/chat/subagent/context.rs` 与 `src/chat/agent/exec/subagent/context.rs` 复用同一 `turn_status_marker`，消除长任务超时后 `send_input` 失忆 |
| Q5 | `/btw` 预算与工具结果降级策略 | **方案 A（预算驱动的渐进降级）**：按 `context_limit` 扣除预留后的 60% 换算字符预算（封顶 `512 KiB`，缺失时兜底 `128 KiB`）；预算内全保真；超限时先从最老消息起将工具结果折叠为 `[tool <name> <status>]` 保全对话正文，仍超限再按**完整消息边界**丢弃最老条目并在段内插入 `<btw-context-truncated omitted-messages="N"/>` | 大窗口模型下类似 `sess-18ee390da71899e0-50`（201K chars）可 100% 无损保真；小窗口或超长会话下优先保住全部用户/助手对话正文，绝不切碎 XML 或丢掉 QA 锚点 |

---

## 3. 目标、非目标与核心不变量

### 3.1 目标

1. 主会话在 `failed`（如 `timeout`、`http 503`）或重启崩溃恢复产生的 `interrupted` 轮次之后继续对话时，完整保留该轮 `user` 消息、已完成的 `text` 与已终态工具调用对，并通过英文标记显式告知模型该轮未完成。
2. `/compact` 摘要与 TUI/Exec 子 agent 历史装配与主会话保持完全一致的 `failed` / `interrupted` 轮次回放口径。
3. `/btw` 参考上下文按模型 `context_limit` 动态分配预算、接入主会话与 BTW 子会话的 `active_checkpoint`，并在超预算时采用「先折叠旧工具结果 → 再按整条消息边界裁剪」的两级结构化策略，保证 XML 完整、对话正文优先、当前 QA 锚点永不丢失。
4. 顺带消除超限单文件债务：拆分 `src/chat/context/replay.rs`（`mod.rs` 现为 1006 行）、拆出 `src/chat/compact/tests.rs`（`compact.rs` 现为 990 行）、拆分 `src/chat/btw/reference.rs`，确保所有改动生产文件远低于 1000 行上限。

### 3.2 非目标

- **不修改 SQLite Schema**：不新增表或列，`SCHEMA_VERSION` 保持 `48`。
- **不修改 `PROMPT_VERSION` 与 `BTW_SYSTEM_PROMPT` 契约**。
- **不修改 `src/ui/main_content/lx/` 的布局、渲染管线或折叠样式**：历史 UI 本身完整展示所有消息，状态栏 `recompute_context_tokens` 在根因 1 修复后自然与真实上下文恢复一致。
- **不回放未终态工具**（`pending` / `running` / `cancelled` / `interrupted` 工具仍只在 UI 可见，绝不伪造工具结果进入模型请求）。
- **不回放 `streaming` 轮次**：当前正在流式生成中的轮次绝不作为历史重复装配。

### 3.3 核心不变量

1. **`streaming` 严格隔离**：`assistant.status == "streaming"` 在主会话、子 agent、`/compact`、`/btw` 四条路径中一律排除，防止当前轮草稿或活跃半成品重复进入请求。
2. **工具成对不变量**：所有路径中的 `ModelItem::ToolResult` 前面必须紧邻同 `call_id` 的 `ModelItem::AssistantToolCall`；`pending`/`running`/`cancelled`/`interrupted` 工具永不进入 `ModelItem`，也不进入 `/compact` 工具转写。
3. **整轮原子裁剪**：`context::assemble` 中的 `PlannedTurn` 与 `ContextGroup` 将单轮的 `user` + `assistant_items` + `<turn_aborted>`/`<turn_failed>` 标记视为同一原子组，`budget` 裁剪与 `shrink_once` 要么整轮保留要么整轮丢弃，绝不遗留孤立标记或孤立工具。
4. **Prompt Cache 前缀稳定**：已完成的旧轮次序列化字节零变化；仅在 `interrupted`/`failed` 轮次末尾追加确定性英文标记，且该标记随持久化状态决定，不引入时间戳或随机字段。
5. **`/btw` QA 隔离边界**：父会话 `active_checkpoint` 仅当 `cp.end_sequence < next_qa_sequence`（即检查点完全覆盖在当前 QA 锚点区间内，未包含后续 QA）时才能被 `/btw` 使用，严禁通过摘要把后续主 QA 泄漏进早期 QA 的 `/btw`。
6. **模型可见文本全英文 + XML 转义**：所有注入模型的标记文本（`<turn_aborted>`、`<turn_failed reason="..."/>`、`<btw-context-truncated .../>`、`<compact-summary ...>`）一律英文编写，动态属性值（`reason`、`model`）必须经 XML 元字符转义。

---

## 4. 详细架构设计与关键代码

### 4.1 统一终态回放判据与标记模块（`src/chat/context/replay.rs` + `src/chat/agent/prompts.rs`）

#### 4.1.1 文件拆分规划

`src/chat/context/mod.rs` 当前已有 **1006 行**，超过规范 1000 行上限。本次按职责拆出子模块 `src/chat/context/replay.rs`：

- `src/chat/context/mod.rs`（拆分后约 **490 行**）：保留 `AssemblyInput`、`CompactContext`、`Assembly`、`ContextGroup`、`assemble()`、`shrink_once()`、图片裁剪 `trim_tool_images_in_turn_items`、`estimate_tokens()` 及子模块重导出。
- `src/chat/context/replay.rs`（新增，约 **530 行**）：承载 `PlannedTurn`、`is_replayable_assistant_status()`、`turn_status_marker()`、`plan_turns()`、`plan_turn()`、`planned_tokens()`、`plan_user_shell()`、`assistant_items()`、`replay_pair()`、`failure_content()`、`strip_ui_diff_json()`、`describe_change_json()`、`replay_tool_images()`、`item_tokens()`、`message_text_of()`。

#### 4.1.2 英文终态标记规范（`src/chat/agent/prompts.rs` + `src/chat/context/replay.rs`）

在 `src/chat/agent/prompts.rs` 保留 `SUBAGENT_TURN_ABORTED_MARKER`（逐字不变，保障现有子 agent 测试零破坏），并新增通用失败标记构造函数与辅助逻辑：

```rust
// src/chat/agent/prompts.rs

/// 历史轮次因运行错误/超时失败（`failed`）后注入下一轮的英文引导标记。
///
/// 原因码经 XML 属性转义；无原因码时省略 `reason` 属性。
/// 失败轮次原因码在 XML 转义前的最大字符数，防止异常长错误反复膨胀后续重放。
const MAX_TURN_FAILED_REASON_CHARS: usize = 200;

pub fn format_turn_failed_marker(error_code: Option<&str>) -> String {
    let reason = error_code.and_then(|raw| {
        let normalized: String = raw
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let trimmed = normalized.trim();
        if trimmed.is_empty() {
            return None;
        }
        let capped = if trimmed.chars().count() > MAX_TURN_FAILED_REASON_CHARS {
            let mut s: String = trimmed.chars().take(MAX_TURN_FAILED_REASON_CHARS).collect();
            s.push_str("...");
            s
        } else {
            trimmed.to_string()
        };
        Some(escape_xml_attr(&capped))
    });
    let open = match reason {
        Some(code) => format!("<turn_failed reason=\"{code}\">"),
        None => "<turn_failed>".to_string(),
    };
    format!(
        "{open}\n\
The previous turn failed before completion. Any tool calls shown above were already \
executed; do not repeat completed edits. Follow the new instructions below.\n\
</turn_failed>"
    )
}

fn escape_xml_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out
}
```

在 `src/chat/context/replay.rs` 提供全库统一的回放判据与标记映射（由主会话、TUI 子 agent、Exec 子 agent、`/compact` 共同调用）：

```rust
// src/chat/context/replay.rs

/// assistant 消息是否处于可参与历史回放/压缩的终态。
///
/// 排除 `streaming`（进行中未封口）；`complete` / `interrupted` / `failed` / `cancelled`
/// 均纳入回放，避免失败或崩溃重启导致整轮上下文（含 user 决策与已完成工具）丢失。
pub(crate) fn is_replayable_assistant_status(status: &str) -> bool {
    matches!(status, "complete" | "interrupted" | "failed" | "cancelled")
}

/// 根据 assistant 终态生成需要追加在轮次末尾的英文引导标记。
///
/// - `complete` → `None`（正常完成轮次不注入额外标记，保持前缀逐字节稳定）；
/// - `interrupted` / `cancelled` → `Some(SUBAGENT_TURN_ABORTED_MARKER)`；
/// - `failed` → `Some(format_turn_failed_marker(error_code))`。
pub(crate) fn turn_status_marker(status: &str, error_code: Option<&str>) -> Option<String> {
    match status {
        "interrupted" | "cancelled" => Some(crate::chat::agent::SUBAGENT_TURN_ABORTED_MARKER.to_string()),
        "failed" => Some(crate::chat::agent::format_turn_failed_marker(error_code)),
        _ => None,
    }
}
```

#### 4.1.3 `plan_turns` 与 `plan_turn` 关键改造（`src/chat/context/replay.rs`）

```rust
pub(super) fn plan_turns(messages: &[ChatMessage]) -> Vec<PlannedTurn> {
    let mut planned = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        if messages[index].kind == "user_shell" {
            if let Some(group) = plan_user_shell(&messages[index]) {
                planned.push(group);
            }
            index += 1;
            continue;
        }
        let turn_index = messages[index].turn_index;
        let mut user: Option<&ChatMessage> = None;
        let mut assistant: Option<&ChatMessage> = None;
        while index < messages.len()
            && messages[index].turn_index == turn_index
            && messages[index].kind != "user_shell"
        {
            let message = &messages[index];
            match message.role.as_str() {
                "user" if user.is_none() => user = Some(message),
                "assistant" if assistant.is_none() => assistant = Some(message),
                _ => {}
            }
            index += 1;
        }
        let (Some(user), Some(assistant)) = (user, assistant) else {
            continue;
        };
        // user 必须已落盘完成，assistant 必须处于非 streaming 终态。
        if user.status != "complete" || !is_replayable_assistant_status(&assistant.status) {
            continue;
        }
        planned.push(plan_turn(user, assistant));
    }
    planned
}

fn plan_turn(user: &ChatMessage, assistant: &ChatMessage) -> PlannedTurn {
    let mut user_text = message_text_of(user);
    // skill 历史回放只给一行来源摘要，不重读全文。
    let mut replayed_skills = std::collections::HashSet::new();
    for attachment in user
        .attachments
        .iter()
        .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Skill)
    {
        if let Some(path) = attachment.source_path.as_deref()
            && replayed_skills.insert(path)
        {
            user_text.push('\n');
            user_text.push_str(&crate::skills::render_replay_line(
                &attachment.label,
                std::path::Path::new(path),
            ));
        }
    }
    let mut assistant_text = message_text_of(assistant);
    let mut items = assistant_items(assistant);
    if let Some(marker) = turn_status_marker(&assistant.status, assistant.error_code.as_deref()) {
        // 中断/失败且零产出时，剥离 assistant_items 兜底生成的空 AssistantText("")，
        // 避免向模型发送空 assistant 气泡；随后追加英文状态标记（UserText）。
        items.retain(|item| !matches!(item, ModelItem::AssistantText(text) if text.is_empty()));
        items.push(ModelItem::UserText(marker.clone()));
        // 同步维护旧纯文本视图 `turns`，保持 user/assistant 严格交替且语义一致。
        if !assistant_text.is_empty() {
            assistant_text.push('\n');
        }
        assistant_text.push_str(&marker);
    }
    let user_images: Vec<crate::db::chat::MessageAttachmentMeta> = user
        .attachments
        .iter()
        .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Image)
        .cloned()
        .collect();
    let turn = PlannedTurn {
        user_sequence: user.sequence,
        user_text,
        assistant_text: Some(assistant_text),
        items,
        tokens: 0,
        user_images,
        turn_context: user.turn_context.clone(),
    };
    let tokens = planned_tokens(&turn);
    PlannedTurn { tokens, ..turn }
}
```

#### 4.1.4 关键边界核查（四类 Transport & Token 预算 & `turn_context`）

1. **有部分正文/工具的失败轮（如 `sess-18ee390da71899e0-50` Turn 2）**：
   - `items` 序列：`UserText("5. a\n6. a\n7. a\n8. a")` → `AssistantText("我将先读取...")` → 64 对 `AssistantToolCall` + `ToolResult`（`completed`/`failed`）→ `AssistantText("我将现在在 docs/feature/...")` → `UserText("<turn_failed reason='timeout'>...")` →（下一轮）`UserText("<turn_context>...")` → `UserText("继续执行")`。
   - 四类 transport 编码：
     - OpenAI Chat / Responses：各 `UserText` 作为 `user` 消息，64 对 tool call/result 严格相邻，合法。
     - Anthropic：`push_block` 自动将相邻 `user` blocks 合并入同一条 `role: "user"` message，满足严格交替规范。
     - Google Gemini：`push_parts` 自动将相邻 `user` parts 合并入同一条 `role: "user"` content，满足严格交替规范。
2. **零产出失败轮（如刚发 `5.a~8.a` 就 `http 503`）**：
   - `assistant_items` 原本返回 `[AssistantText("")]`，被 `retain` 清除后，`items` 为 `[UserText("5.a~8.a"), UserText("<turn_failed reason='http 503'>...")]`，紧接下一轮 `UserText("继续")`。
   - Anthropic / Google 自动合并连续 `user` 块；OpenAI / Responses 支持连续 `user` 消息；`turns` 视图则保持 `("user", "5.a~8.a")`, `("assistant", "<turn_failed ...>")`, `("user", "继续")`。
3. **带未终态工具的崩溃恢复轮（`interrupted`）**：
   - `replay_pair` 只接受 `completed` / `failed` 工具，自动跳过 `pending` / `running` / `cancelled` / `interrupted` 工具，绝不伪造结果；之前已完成的工具调用对完整保留，末尾挂 `<turn_aborted>`。
4. **`ContextGroup` 与 `shrink_once`**：
   - `turn.items` 包含末尾的 `UserText(marker)`，`ContextGroup` 覆盖整个 `[item_start..item_end]`。当预算裁剪或 `shrink_once` 淘汰该轮时，用户消息、工具对与终态标记一并原子移除，无孤立残留。
5. **Prompt Cache 稳定性**：
   - 完整轮次（`status == "complete"`）`turn_status_marker` 返回 `None`，与改动前**逐字节一致**。
   - 在 `sess-18ee390da71899e0-50` 场景下，Turn 2 末尾原本已达 `206,529` tokens，Turn 3 重放 Turn 2 后前缀 `0..206k` 仍可命中服务端缓存，且模型直接保有全部 64 次读盘结果与 Q5~Q8 决策，不再重头读盘。

---

### 4.2 子 Agent 路径对齐（`src/event/chat/subagent/context.rs` & `src/chat/agent/exec/subagent/context.rs`）

两处子 agent 历史装配代码改为统一复用 `crate::chat::context::{is_replayable_assistant_status, turn_status_marker}`：

1. **`src/event/chat/subagent/context.rs:850-887`（`plan_child_historical_turns`）**：
   ```rust
   if user.status != "complete"
       || !crate::chat::context::is_replayable_assistant_status(&assistant.status)
   {
       continue;
   }
   // ...
   let mut assistant_text = message_text(assistant);
   let mut assistant_items = crate::chat::context::assistant_items(assistant);
   if let Some(marker) = crate::chat::context::turn_status_marker(
       &assistant.status,
       assistant.error_code.as_deref(),
   ) {
       assistant_items
           .retain(|item| !matches!(item, ModelItem::AssistantText(text) if text.is_empty()));
       assistant_items.push(ModelItem::UserText(marker.clone()));
       if !assistant_text.is_empty() {
           assistant_text.push('\n');
       }
       assistant_text.push_str(&marker);
   }
   ```
2. **`src/chat/agent/exec/subagent/context.rs:86-115, 152-161`（`ExecSubagentPool::child_context`）**：
   - 将原先 `let aborted = matches!(assistant.status.as_str(), "interrupted" | "cancelled");` 替换为：
     ```rust
     if user.status != "complete"
         || !crate::chat::context::is_replayable_assistant_status(&assistant.status)
     {
         continue;
     }
     let status_marker = crate::chat::context::turn_status_marker(
         &assistant.status,
         assistant.error_code.as_deref(),
     );
     ```
   - `turns` 与 `items` 均在 `if let Some(marker) = status_marker` 分支内剥离空 `AssistantText("")` 并追加 `marker`。
   - 对现有 `interrupted` / `cancelled` 子轮行为**100% 保持原样**（`turn_status_marker` 返回的仍是逐字相同的 `SUBAGENT_TURN_ABORTED_MARKER`），同时补齐 `failed` 子轮回放。

---

### 4.3 `/compact` 转写与筛选对齐（`src/chat/compact.rs` + `src/chat/compact/tests.rs`）

#### 4.3.1 测试拆出（合规性保障）

`src/chat/compact.rs` 当前 990 行（其中 L636-990 为内联 `mod tests`）。按 `docs/standards/code-writing-standards.md` 规定，将内联 `mod tests` 迁入同级 `src/chat/compact/tests.rs`，`src/chat/compact.rs` 末尾保留 `#[cfg(test)] mod tests;`，生产文件降至约 **655 行**。

#### 4.3.2 `playable_messages` 与 `render_group` 关键改动

1. **`playable_messages`（`src/chat/compact.rs:115-160`）**：
   ```rust
   match message.role.as_str() {
       "user" if message.status == "complete" => entry.0 = true,
       "assistant" if crate::chat::context::is_replayable_assistant_status(&message.status) => {
           entry.1 = true
       }
       _ => {}
   }
   ```
   - `streaming` 轮次与旧版 `/report` 轮次继续排除。
   - `complete`、`interrupted`、`failed` 轮次全部纳入，与 `chat::context` 保持单一事实来源。

2. **`render_group` 与 `render_tool`（`src/chat/compact.rs:223-295`）**：
   - 在转写中显式标出非 `complete` assistant 的状态与失败原因，确保摘要模型**绝不把失败/中断轮次写成“已完成”**；
   - 仅转写已终态工具（`completed` / `failed`），跳过 `pending` / `running` / `cancelled` / `interrupted` 工具（与 `assistant_items` 一致），且工具结果优先使用 `tool.model_output`（回退 `result_json`）：
   ```rust
   "assistant" => {
       match message.status.as_str() {
           "complete" => text.push_str("### Assistant\n"),
           "failed" => {
               if let Some(code) = message
                   .error_code
                   .as_deref()
                   .map(str::trim)
                   .filter(|c| !c.is_empty())
               {
                   text.push_str(&format!("### Assistant (failed: {code})\n"));
               } else {
                   text.push_str("### Assistant (failed)\n");
               }
           }
           other => text.push_str(&format!("### Assistant ({other})\n")),
       }
       if !body.trim().is_empty() {
           text.push_str(&body);
           text.push('\n');
       }
       for tool in &message.tools {
           if tool.status != "completed" && tool.status != "failed" {
               continue;
           }
           text.push_str(&render_tool(tool));
       }
       if message.status != "complete" {
           text.push_str(&format!(
               "[note: assistant turn ended with status `{}` before completion]\n",
               message.status
           ));
       }
   }
   ```
   - `render_tool` 同样跳过 `auto-cd:<cid>` 展示行，并优先用 `tool.model_output`（回退 `tool.result_json`），避免冗余 UI diff 占用 `MAX_TRANSCRIPT_CHARS`。

---

### 4.4 `/btw` 动态预算、Compact 检查点与两级结构化裁剪（`src/chat/btw.rs` + `src/chat/btw/reference.rs`）

#### 4.4.1 模块拆分

- `src/chat/btw.rs`（约 **210 行**）：保留 `BtwAgentReference`、`BtwContextInput`、`assemble_btw_context()`、`btw_relocated_references_block()`，编排 DB 查询、检查点判定、`reference::build_reference(...)` 调用与 `ModelContext` 构造。
- `src/chat/btw/reference.rs`（新增，约 **290 行**）：封装预算计算、消息结构化渲染、工具摘要降级、整条消息边界裁剪与 XML 组装。

#### 4.4.2 动态预算计算公式

```rust
// src/chat/btw/reference.rs

/// 最小参考预算下限（当模型自身上下文窗口足够大时至少给足 48 KiB 字符）。
const MIN_REFERENCE_CHARS: usize = 48 * 1024;
/// 模型未声明 `context_limit` 时的兜底参考字符预算（约 32K tokens）。
const DEFAULT_REFERENCE_CHARS: usize = 128 * 1024;
/// 大窗口模型的参考字符预算封顶（512 KiB 字符 ≈ 128K tokens），防止单次 `/btw` 无限膨胀。
const MAX_REFERENCE_CHARS: usize = 512 * 1024;
/// 为 `/btw` 的输出与多步只读工具调用（`read`/`search`）预留的 token 空间。
const OUTPUT_AND_TOOL_RESERVE_TOKENS: u64 = 16 * 1024;
/// 参考上下文最多占用剩余可用上下文的比例（60%）。
const REFERENCE_BUDGET_NUMERATOR: u64 = 60;
const REFERENCE_BUDGET_DENOMINATOR: u64 = 100;
/// 与 `chat::context` 一致的估算口径：每 token 约 4 字符。
const CHARS_PER_TOKEN: usize = 4;
/// 单条消息正文上限。
const MAX_MESSAGE_CHARS: usize = 8 * 1024;
/// 单条工具结果完整模式上限。
const MAX_TOOL_RESULT_CHARS: usize = 2 * 1024;
/// 极端小窗口下仍保留的最低参考字符数（防止锚点 QA 被彻底清空）。
const FLOOR_REFERENCE_CHARS: usize = 4 * 1024;

/// 按模型 `context_limit` 与固定请求开销动态计算 `<btw-context>` 字符预算。
pub(super) fn compute_reference_budget_chars(
    context_limit: Option<u64>,
    fixed_prompt_chars: usize,
) -> usize {
    let Some(limit) = context_limit else {
        return DEFAULT_REFERENCE_CHARS;
    };
    let fixed_tokens = (fixed_prompt_chars.div_ceil(CHARS_PER_TOKEN)) as u64;
    // 小模型（如 8K/16K）按上限的 25% 封顶输出/工具预留，避免直接扣成 0。
    let reserve = OUTPUT_AND_TOOL_RESERVE_TOKENS.min(limit / 4);
    let available_tokens = limit.saturating_sub(reserve).saturating_sub(fixed_tokens);
    let target_tokens =
        available_tokens.saturating_mul(REFERENCE_BUDGET_NUMERATOR) / REFERENCE_BUDGET_DENOMINATOR;
    let target_chars = usize::try_from(target_tokens.saturating_mul(CHARS_PER_TOKEN as u64))
        .unwrap_or(MAX_REFERENCE_CHARS);
    if target_chars < MIN_REFERENCE_CHARS {
        // 小窗口模型按实际可用比例给，但至少保留 FLOOR_REFERENCE_CHARS。
        target_chars.max(FLOOR_REFERENCE_CHARS)
    } else {
        target_chars.min(MAX_REFERENCE_CHARS)
    }
}
```

典型模型预算对照：
- `gemini-4-neon`（`context_limit = 1,048,576`）：`available ≈ 1.03M` → `60% × 4 ≈ 2.47M` → 封顶 **`512 KiB`（524,288 字符）**。本次事故会话 `sess-18ee390da71899e0-50`（201,006 字符）可 **100% 无损保真**。
- 200K 上下文模型（如 Claude / GPT）：`available ≈ 180K` → `60% × 4 ≈ 432K` 字符（~108K tokens）。
- 32K 上下文小模型：`available ≈ 22K` → `60% × 4 ≈ 52.8K` 字符；若遇到 201K 字符会话，自动触发第 1 级工具折叠（将 189K 工具 JSON 压缩为 ~3.5K 单行摘要，总计 ~15K 字符），**仍完整保留全部 11,137 字符对话正文**！
- `context_limit = None`：兜底 **`128 KiB`（131,072 字符）**。

#### 4.4.3 Compact 检查点接入与 QA 隔离边界

在 `src/chat/btw.rs` 中查询两份可选检查点，严格校验 sequence 边界：

```rust
// src/chat/btw.rs::assemble_btw_context

// 1. 父会话活跃 compact 检查点：
//    只有当检查点完全落在当前 QA 锚点区间内（end_sequence <= max_main_seq）时才能生效！
//    若用户在更晚的 QA 上执行了 /compact，该检查点覆盖了后续 QA 的内容，
//    绝不能注入到早期 QA 的 /btw 中（防止未来 QA 泄漏）。
let max_main_seq = main_messages.last().map(|m| m.sequence).unwrap_or(i64::MIN);
let main_compact = input
    .database
    .active_checkpoint(input.workspace, input.parent_session_id)
    .ok()
    .flatten()
    .filter(|cp| cp.end_sequence <= max_main_seq);
let main_start_after = main_compact.as_ref().map_or(i64::MIN, |cp| cp.end_sequence);
let main_slice: Vec<&ChatMessage> = main_messages
    .iter()
    .filter(|m| m.sequence > main_start_after)
    .collect();

// 2. BTW 自身子会话活跃 compact 检查点：
//    只接受严格早于当前提问（current_sequence）的检查点。
let current_btw_seq = btw_messages
    .iter()
    .find(|m| m.external_id == input.current_user_message_id)
    .map(|m| m.sequence);
let btw_compact = current_btw_seq.and_then(|cur_seq| {
    input
        .database
        .active_checkpoint(input.workspace, input.child_session_id)
        .ok()
        .flatten()
        .filter(|cp| cp.end_sequence < cur_seq)
});
```

#### 4.4.4 结构化渲染与两级渐进降级算法（`src/chat/btw/reference.rs`）

1. **工具渲染来源升级**：
   - 跳过 `auto-cd:<cid>` 内部展示工具；
   - 工具结果优先使用 `tool.model_output`（已剥离 UI diff、与主模型所见同源），缺失时回退 `tool.error_text`（失败调用）或 `tool.result_json`（经 `strip_ui_diff_json` 剥离 diff）；
   - 每个工具在内存中同时持有两种表示：
     - `compact_line`: `format!("[tool {} {}]\n", tool.name, tool.status)`（仅约 25 字符）
     - `full_block`: `format!("[tool {} {}]\n{}\n", tool.name, tool.status, clip(body, MAX_TOOL_RESULT_CHARS))`
2. **结构化消息条目**：
   ```rust
   struct RenderedEntry {
       /// 是否为当前 QA 锚点消息（受保护：第 2 级裁剪永不丢弃）。
       is_anchor: bool,
       /// 是否属于当前 QA 锚点所在轮次（Level 1 工具折叠靠后；Level 2 优先保护整个锚点轮次，先于旧 BTW 历史保留）。
       is_anchor_turn: bool,
       /// 头部与对话正文（`[role]\n...` + 可选失败/中断尾注；已中和字面量外层 XML 闭合标签）。
       header_and_text: String,
       /// 预计算的 `header_and_text` 字符数。
       header_and_text_chars: usize,
       /// 该消息内已终态工具（`completed`/`failed`）。
       tools: Vec<RenderedTool>,
       /// 当前是否已降级为单行工具摘要。
       tools_compacted: bool,
   }
   ```
   - 同时对 `assistant.status ∈ {"interrupted", "failed", "cancelled"}` 的主历史消息追加一行状态说明 `[status: failed (timeout)]` / `[status: interrupted]`（`error_code` 经控制字符归一、限长 200 字符与外层闭合标签中和），让 `/btw` 明确知晓该轮未完成。
   - `compute_reference_budget_chars` 对 `context_limit` 过滤 `filter(|value| *value > 0)`，将 `None` 与 `Some(0)` 统一视作未知上限并回落到 `DEFAULT_REFERENCE_CHARS`（128 KiB）。

3. **两级降级裁剪核心流程（`build_reference` 内联实现）**：
   - **Level 1（保正文、压旧工具）**：先折叠非锚点主轮工具 → 再折叠锚点主轮工具 → 再折叠 `<btw-history>` 工具，直到 `total_chars <= budget`。
   - **Level 2（整条消息边界裁剪，三阶段顺序）**：
     1. 先丢弃 `main_entries` 中非锚点轮次（`!is_anchor && !is_anchor_turn`）的最老消息，首次丢弃时预留约 52 字符给 `<btw-context-truncated omitted-messages="N"/>`；
     2. 若仍超预算，再丢弃最老的 `btw_entries`（保护当前锚点 QA 的 `user` 与 `assistant` 回答先于旧旁路历史被保留）；
     3. 极端兜底：仅当非锚点主历史与全部 `btw_entries` 均已清空仍超预算时，才允许裁剪锚点轮内非 `is_anchor` 条目。
   ```rust
   // 计算固定骨架开销（<btw-context> 开闭标签、<main-reference>/<btw-history> 标签、
   // <agent-reference> 区块、以及 <compact-summary> 摘要）。
   // total_chars = envelope_chars + main_entries_chars + btw_entries_chars

   // ── Level 1：保正文、压旧工具 ──────────────────────────────────────
   // 先从最老的 main_entries 开始折叠工具（最后才折叠当前 QA 轮），
   // 再从最老的 btw_entries 开始折叠工具，直到 total_chars <= budget。
   if total_chars > budget {
       // 非锚点轮优先折叠
       for entry in main_entries.iter_mut().filter(|e| !e.is_anchor_turn) {
           if total_chars <= budget {
               break;
           }
           let saved = entry.savings_if_compact_tools();
           if saved > 0 {
               entry.tools_compacted = true;
               total_chars = total_chars.saturating_sub(saved);
           }
       }
       // 仍超限时折叠锚点轮工具
       for entry in main_entries.iter_mut().filter(|e| e.is_anchor_turn) {
           if total_chars <= budget {
               break;
           }
           let saved = entry.savings_if_compact_tools();
           if saved > 0 {
               entry.tools_compacted = true;
               total_chars = total_chars.saturating_sub(saved);
           }
       }
       // 仍超限时折叠旧 BTW 历史工具
       for entry in btw_entries.iter_mut() {
           if total_chars <= budget {
               break;
           }
           let saved = entry.savings_if_compact_tools();
           if saved > 0 {
               entry.tools_compacted = true;
               total_chars = total_chars.saturating_sub(saved);
           }
       }
   }

   // ── Level 2：整条消息边界裁剪（绝不切碎 XML，绝不丢弃锚点消息） ─────
   let mut omitted_main = 0usize;
   while total_chars > budget {
       // 找最老一条非锚点主消息丢弃
       let Some(pos) = main_entries.iter().position(|e| !e.is_anchor) else {
           break;
       };
       let removed = main_entries.remove(pos);
       total_chars = total_chars.saturating_sub(removed.char_len());
       omitted_main += 1;
   }
   let mut omitted_btw = 0usize;
   while total_chars > budget && !btw_entries.is_empty() {
       let removed = btw_entries.remove(0);
       total_chars = total_chars.saturating_sub(removed.char_len());
       omitted_btw += 1;
   }
   ```
   - 渲染 XML 时：
     - `<btw-context parent-session="..." qa-anchor="..." answerer="...">` **始终完整闭合**；
     - 若 `omitted_main > 0`，在 `<main-reference>` 内部首行写入 `<btw-context-truncated omitted-messages="{omitted_main}"/>\n`；
     - 若 `main_compact` 生效，在 `<main-reference>` 内部（截断标记之后）写入 `<compact-summary model="...">...</compact-summary>\n`；
     - 若 `omitted_btw > 0`，在 `<btw-history>` 内部首行写入 `<btw-context-truncated omitted-messages="{omitted_btw}"/>\n`；
     - 同样对 `btw_compact` 注入 `<compact-summary>`；
     - 所有动态属性与文本中可能破坏外层标签的尖括号按规范安全处理（标签结构永不被截断破坏）。

4. **实际案例演练验证（`sess-18ee390da71899e0-50`）**：
   - 场景 1（`gemini-4-neon`，1M 上下文，预算 `512 KiB`）：
     - `201,006 <= 524,288` → **零截断、零降级**，`/btw` 完整看见全部 4 轮用户提问（seq 0、2、4、6）与全部 102 个工具结果！
   - 场景 2（32K 上下文小模型，预算约 `52 KiB`）：
     - 初始 `201,006 > 52,000` → Level 1 依次把 `seq 1`、`seq 3`、`seq 5` 的工具结果折叠为单行摘要 → 总大小立刻降到约 **`14.8 KiB`**（`<= 52 KiB`）→ **不进入 Level 2，0 条对话消息被丢弃**，`/btw` 依然完整看见全部 4 轮用户提问与助手回答！
   - 场景 3（超长 50 轮对话 + 小模型，折叠工具后仍超预算）：
     - Level 2 按整条消息从最老处丢弃，输出合法的 `<btw-context>...<main-reference>\n<btw-context-truncated omitted-messages="N"/>\n...</main-reference>...</btw-context>`，永不切碎 XML，且保留当前 QA 锚点与最近多轮对话。

---

## 5. UI / 状态层影响核查（`src/ui/main_content/lx/` & `src/app/`）

- `src/app/state/lx/chat/usage.rs:91-103`（`LxChat::recompute_context_tokens`）：加载会话时取 compact 边界之后最后一条含 token 的 assistant 消息。修复根因 1 后，重启恢复 `sess-18ee390da71899e0-50` 显示 `206k`，下一轮发「继续执行」实际送给模型的也是 `~206k+`，显示值与真实请求完全对齐，**无需修改 UI**。
- `src/ui/main_content/lx/status.rs`：`omitted_turns` 提示在真正发生 `context_limit` 预算裁剪时正常显示，语义更准确。
- `src/ui/main_content/lx/history/` & `task/btw.rs`：纯只读渲染，无截断逻辑，无需改动。

---

## 6. 变更文件清单与行数控制

| 文件路径 | 操作 | 改动前行数 | 实际改动后行数 | 职责说明 |
|---|---|---:|---:|---|
| `src/chat/agent/prompts.rs` | 修改 | 199 | 254 | 新增 `format_turn_failed_marker`（控制字符归一、200 字符上限与标准 XML 实体转义） |
| `src/chat/agent/tests/prompts.rs` | **新增** | 0 | 59 | `format_turn_failed_marker` 有/无原因码、XML 转义、纯控制字符与超长截断单测 |
| `src/chat/context/mod.rs` | 修改（拆分） | 1006 | 584 | 保留 `assemble`/`shrink_once`/图片裁剪，重导出 `replay` 公共项 |
| `src/chat/context/replay.rs` | **新增** | 0 | 474 | 迁入 `PlannedTurn`/`plan_turns`/`plan_turn`/`assistant_items`/`replay_pair` 等，新增 `is_replayable_assistant_status` 与 `turn_status_marker`，剥离空/纯空白失败占位 |
| `src/event/chat/subagent/context.rs` | 修改 | 972 | 975 | 复用 `is_replayable_assistant_status` / `turn_status_marker`，补齐 `failed` 子轮回放与纯空白剥离 |
| `src/chat/agent/exec/subagent/context.rs` | 修改 | 625 | 628 | 同上，对齐 Exec 子 agent `failed` 子轮回放与纯空白剥离 |
| `src/chat/compact.rs` | 修改（拆测试） | 990 | 680 | `playable_messages` 与 `render_group`/`render_tool` 对齐 `failed`/`interrupted`；测试迁出 |
| `src/chat/compact/tests.rs` | **新增** | 0 | 472 | 迁入原 `compact.rs` 内联测试 + 新增 `failed`/`interrupted` 转写与工具过滤测试 |
| `src/chat/btw.rs` | 修改（拆分） | 314 | 254 | 接入父/子会话 `active_checkpoint`（含 QA 隔离校验），调用 `reference::build_reference` |
| `src/chat/btw/reference.rs` | **新增** | 0 | 486 | 动态预算（含 `Some(0)` 过滤）+ `model_output` 优先 + 两级结构化降级（三阶段保护锚点轮）+ XML 闭合标签中和 |
| `src/chat/btw/reference/tests.rs` | **新增** | 0 | 443 | 预算缩放、Level 1 锚点优先级、Level 2 锚点助手保护、`<btw-history>` 降级与 XML 中和单测 |
| `src/chat/context/tests/legacy.rs` | 修改 | 205 | 328 | 更新旧排除断言，新增 `failed`/`interrupted`/零产出/纯空白/`streaming` 隔离测试 |
| `src/chat/context/tests/tools.rs` | 修改 | ~760 | 867 | 更新 `tools_of_failed_turn_are_not_replayed` 为「已完成工具保留、未终态工具跳过 + `<turn_failed>`」 |
| `src/chat/context/tests/roundtrip.rs` | 修改 | ~200 | 236 | 更新 `resume_view_keeps_interrupted_tool_visible_but_not_replayed` 断言 |
| `src/chat/btw/tests.rs` | 修改 | 393 | 973 | 新增端到端 DB `/btw` 动态预算、Level 1/Level 2 降级与父/子 `active_checkpoint` QA 隔离测试 |
| `src/event/chat/tests/subagent_failed_replay.rs` | **新增** | 0 | 255 | TUI 子 agent 零产出与含工具/部分正文 `failed` 轮次回放测试 |
| `src/chat/agent/exec/tests/subagent_tests.rs` | 修改 | ~901 | 1046 | Exec 子 agent 零产出与含工具/部分正文 `failed` 轮次回放测试 |
| `tests/restart_context_btw_verify.rs` | **新增** | 0 | 1083 | 跨模块 DB/协议/compact/btw 集成验证套件（V1–V4）与实网 DeepSeek `/btw` 验证（V10） |
| `docs/feature/lx-restart-context-and-btw-truncation/{verification.md,review.md}` | **新增** | 0 | — | 10 项验证报告与 3 路评审整改报告 |

所有生产文件均严格控制在 **≤ 975 行**（核心拆分文件 254–680 行），所有测试文件均 **< 1500 行**，生产实现与单元测试完全分离，完全符合 `docs/standards/code-writing-standards.md`。

---

## 7. 测试策略与验证计划

严格遵循 **先补复现测试 → 再实施修改 → 精确验证 → 全量回归**（TDD）：

1. **主会话与子 agent 复现与回归测试**：
   - 失败轮（`status = "failed"`, `error_code = Some("timeout")`）带多个已完成/失败工具调用 + 正文 → 回放保留 `user` + 正文 + 已终态工具对 + `<turn_failed reason="timeout">`，跳过未终态工具。
   - 中断轮（`status = "interrupted"`，模拟崩溃重启 `recover_interrupted_streams`）带已完成工具 + `interrupted` 工具 → 回放保留 `user` + 已完成工具对 + `<turn_aborted>`，`interrupted` 工具绝不进入请求。
   - 零产出失败/中断轮（无正文、无工具）→ 仍保留 `user` + `<turn_failed>`/`<turn_aborted>`，且不产生空 `AssistantText("")`。
   - `streaming` 轮次（当前在途生成）→ 仍严格排除，不重复进入请求。
   - `shrink_once` 与 token 预算裁剪 → 失败/中断轮作为一个原子 `ContextGroup` 整体淘汰，不留孤立标记。
   - TUI / Exec 子 agent `failed` 轮次 → 同样回放 `user` + 已完成工具 + `<turn_failed>`。
   - `src/chat/context/tests/cache_stability.rs` → 完整轮次前后缀 100% 字节不变。
2. **`/compact` 测试（`src/chat/compact/tests.rs`）**：
   - `failed` / `interrupted` 轮次进入 `playable_messages` 与转写，带显式状态标题与尾注，不把未终态工具写入转写。
   - `streaming` 轮次与旧 `/report` 轮次仍严格排除。
3. **`/btw` 测试（`src/chat/btw/tests.rs`）**：
   - 复现 `sess-18ee390da71899e0-50` 场景（多轮对话 + 64 个大体积工具调用）：
     - `context_limit = Some(1_048_576)` → 全部对话与工具 100% 无损保留，无 `<btw-context-truncated`。
     - `context_limit = Some(32_768)` → 触发 Level 1 折叠旧工具为 `[tool <name> <status>]`，**全部历史用户问题与助手正文 100% 保留**，无消息被丢弃，XML 标签完整。
     - `context_limit = Some(4_096)` + 超长正文 → 触发 Level 2 按整条消息边界丢弃最老消息，`<btw-context>`/`<main-reference>` 开闭标签完整，段内包含 `<btw-context-truncated omitted-messages="..."/>`，当前 QA 锚点绝不丢失。
   - 父会话 `active_checkpoint`：
     - 检查点覆盖在当前 QA 之前 → 注入 `<compact-summary>` 且不重复渲染检查点之前消息；
     - 检查点覆盖到当前 QA 之后（覆盖了后续 QA）→ 拒绝使用该检查点，不泄漏后续 QA 摘要！
   - BTW 子会话 `active_checkpoint`：早于当前批次的检查点生效并注入 `<btw-history>` 的 `<compact-summary>`。
4. **最终门禁命令**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`

---

## 8. 风险与缓解

| 风险 | 影响 | 缓解措施 |
|---|---|---|
| 旧测试锁定「排除 failed/interrupted 轮次」导致单测失败 | 已知 4 处旧单测需同步迁移 | 已提前 grep 锁定全部 4 处测试点（`legacy.rs`、`tools.rs`、`roundtrip.rs`、`compact.rs`），更新语义并补充新边界单测 |
| 零产出失败轮导致连续 `UserText` 在某协议报错 | Anthropic / Google / OpenAI 协议兼容性 | 已源码核实 Anthropic `push_block` 与 Google `push_parts` 均自动合并连续同 role 块；补充四类 transport 编码回归测试确认 |
| `/btw` 接入父会话 compact 检查点导致未来 QA 摘要泄漏到早期 QA | 破坏 `/btw` 核心 QA 隔离不变量 | 严格校验 `cp.end_sequence <= max_main_seq`，并编写专项防泄漏单测锁定 |
| `src/chat/context/mod.rs` / `compact.rs` 行数超限 | 违反项目 1000 行规范 | 本次同步拆出 `context/replay.rs`、`compact/tests.rs`、`btw/reference.rs`，合并前用 `wc -l` 逐文件复核 |

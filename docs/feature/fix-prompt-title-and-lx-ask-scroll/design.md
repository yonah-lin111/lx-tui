# 修复 Prompt `/title` 生成失败链路、`lx` `ask` 面板消息列表滚轮失效与 Daemon 自动生成会话标题断链

- 日期：2026-12-28
- 状态：**已完成（工作包 A、B、C 已在独立工作区 `.worktrees/fix-prompt-title-and-lx-ask-scroll` 实施完成，待合并）**
- 关联任务清单：[`task.md`](./task.md)
- 代码基线：`dev` @ `40aebf80`（未含本方案改动）
- 涉及模块：
  - Bug 1（Prompt `/title`）：`src/chat/title.rs`、`src/event/chat/title.rs`、`src/app/update/chat/title.rs`、`src/app/update/chat/mod.rs`、`src/app/update/interaction.rs`
  - Bug 2（`lx` `ask` 面板消息列表滚轮）：`src/event/mouse/wheel.rs`、`src/ui/main_content/lx/ask.rs`
  - Bug 3（Daemon `lx` 自动生成会话标题）：`src/event/chat/title.rs`、`src/event/chat/mod.rs`、`src/daemon/coordinator.rs`、`src/daemon/coordinator/engine.rs`
- 遵循规范：
  - `docs/standards/project-directory-structure.md`
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`
- 图索引与覆盖度核验（`codegraph` + `codebase-memory-mcp`）：
  - 项目 `Users-yonah-projects-agent-lx-tui`（`full` 模式，59,386 nodes / 389,557 edges）与 `.codegraph/` 均已就绪。
  - `check_index_coverage` 核验核心路径均为 `status: no_recorded_issue`、`freshness: metadata_match`；`src/daemon/coordinator/engine.rs` 与 `src/daemon/coordinator.rs` 均已逐行 `read` 核对当前磁盘内容。

---

## 1. 审核摘要与 Grill Me 决策收口

### 1.1 交付概览

| 交付项 | 用户可见现象（修复前） | 用户可见结果（修复后） | 核心验收证据 |
|---|---|---|---|
| **Bug 1：Prompt `/title` 生成失败链路加固** | 在内置空模板块执行 `/title` 提示 `Template block is empty`，随后在同块填入正文再执行 `/title` 时弹出 `Failed to generate title`；部分中转供应商（如 `aishenji`）稳定 HTTP 400 拦截；超过 800ms 时 `{title: Generating title...}` 会被自动保存写进 SQLite，残留后重试失败卡死 | 1. 标题提示词移除触发中转内容风控的 `Never refuse` / `NEVER refuse` 短语；<br>2. `is_refusal_title` 不再误杀含「无法生成标题」等 bug 主题词的合法标题；<br>3. 请求生成期间暂停当前页 800ms 自动保存，占位符不再落库，且残留占位符重试失败时干净回滚为空 `{title: }` 并弹提示；<br>4. 后台失败与解析返回 `None` 统一记录 `WARN` 日志便于秒级排障 | `src/chat/title/tests.rs`、`src/app/update/chat/title/tests.rs` 全通过 + 实机 `cargo run` 验证 |
| **Bug 2：`lx` `ask` 面板打开后消息列表鼠标滚动** | `lx` 底部打开 `ask` 问答面板时，上方消息列表依然可见，但鼠标停在消息列表上滚动滚轮完全无反应 | 1. 鼠标位于 `ask` 上方的可见消息列表区域（`history_wheel_region`）时正常滚动消息历史；<br>2. 鼠标位于 `ask` 面板内部时继续滚动选项/预览；<br>3. 鼠标位于两侧边距、隐藏输入框或 `approval` 覆盖区时仍阻断穿透，绝不滚动被隐藏的主输入框 | `src/event/tests/lx_ask_task.rs` 新增定向回归测试全通过 + 实机 `cargo run` 验证 |
| **Bug 3：Daemon 模式 `lx` 自动生成会话标题** | 日常 Daemon 模式下发起 `lx` 新会话，永远停留在首轮截断兜底标题，后台自动标题一次都没有触发（连续 7 天日志 `kind="title"` 为 0） | 1. Daemon 引擎在首轮提交与 tick 泵中调用 `chat::apply_title_effects`，正常发起 `kind="title"` 生成请求；<br>2. 仅当 SQLite `rename_chat_session_if_title_matches` 实际匹配落库成功后，同步活跃 run 的 `live.title` 并向全部 TUI 客户端广播 `DaemonEvent::SessionMetadataChanged`；<br>3. TUI 侧实时刷新会话标题与 `/resume` 列表，且绝不覆盖用户手动 `/rename` | `src/event/chat/title/tests.rs`、`src/daemon/coordinator/tests.rs`、`src/daemon/coordinator/engine/tests.rs` 新增回归测试全通过 + 实机 `cargo run` 验证 |

### 1.2 Grill Me 决策与事实修正汇总

| 轮次 | 盘问决策项 | 用户确认结论 | 事实修正 / 备注 |
|---|---|---|---|
| Q1 | 「`lx` 顶部打开面板」具体指哪类面板 | **选 A：`ask` 问答面板**（底部替换输入框，上方消息列表仍可见） | 代码事实：命令面板（`/` `@` `approval`）在面板外已可滚且有单测锁定面板内防穿透；`Overlay::*` 为全局模态浮层本次不改动；`ask` 面板在 `wheel.rs:897-903` 确实存在误拦截 |
| Q2 | Bug 1 的精确复现步骤 | **插入内置模板块 → 空块执行 `/title` 显示 `Template block is empty` → 同块填正文后再 `/title` 显示 `Failed to generate title`，其他块可正常执行** | 代码事实：`EmptyBlock` 分支本身不污染 `pending_prompt_titles`、`pending_title_action` 或 `{title: }`；`Failed to generate title` 全仓唯一入口在 `src/app/update/chat/title.rs:330`（`execute_title_stream` 返回 `None`） |
| Q3 | Bug 1 修复范围 | **选 C：一次性闭环**（提示词去风控词 + `is_refusal_title` 防误杀 + `execute_title_stream` `WARN` 诊断日志 + 暂停生成期 800ms 自动保存与残留占位符安全回滚 + 完整回归测试） | 结合 `~/.lx-t-dev/logs/lx-tui.log.2026-12-28` 与 `usage_log` 只读证据，确认当日 `pid=9458` 实机同时发生过 `aishenji` HTTP 400 风控拦截（4 次）与 `deepseek-v4.1-flash` `complete` 返回后解析侧零日志黑盒 |
| Q4 | 是否将 Daemon `lx` 自动生成会话标题断链合入当前方案一起修 | **确认合入（工作包 C）** | 日志实证最近 7 天 `kind="title"` 为 0；Daemon 引擎 `engine.rs` 写了 `AppEvent::TitleGenerated` 接收分支却漏调 `chat::apply_title_effects`，且落库后未广播 `DaemonEvent::SessionMetadataChanged` 给 TUI |

### 1.3 低风险遗留事项（明确不在本轮改动范围）

1. **自定义空模板骨架识别**：`DEFAULT_TEMPLATE_HEADINGS`（`src/app/markdown/template.rs:395-402`）当前仅过滤 6 个内置英文大标题；为避免误伤仅含单行自定义标题的有效短任务，本轮不扩展启发式空块判定。
2. **手动切页/手动 `Ctrl+S` 期间在途 `/title`**：切页/停泊路径已有 `update_background_page_title` + `Effect::SavePromptContent` 覆写最终标题；本轮聚焦阻断 800ms 自动保存将瞬态占位符落库，并确保即使因崩溃/外部写入残留 `{title: Generating title...}` 也能安全回滚。
3. **全局模态 `Overlay::*` 外部滚轮穿透**：本轮按 Q1 确认不改动 `src/event/mouse/wheel/overlay.rs`，保持模态浮层阻塞背景交互的既有契约。

---

## 2. Bug 1 根因分析与详细设计（Prompt `/title` 生成失败链路）

### 2.1 全链路调用流与精确失败点定位

```text
Prompt 编辑器确认 /title
│  ├─ 键盘 Enter/Tab: src/app/update/editor.rs:346-355 (route_slash_panel)
│  └─ 鼠标点击:       src/app/update/editor.rs:733-740 (select_slash)
▼
Prompt::confirm_generate_block_title (src/app/prompt/panel.rs:578-626)
│  ├─ 1. 定位块 (优先 +++ 补充块，其次 &&& 模板块)
│  ├─ 2. record(EditKind::Other)  ──► 置 is_saved = false, revision + 1  [隐患①: 800ms 后触发自动保存]
│  ├─ 3. splice_text 清空 /title 文字，保留空行
│  ├─ 4. template_title_source / supple_title_source 清洗正文
│  ├─ [cleaned.is_empty()] ──► pending_title_action = EmptyBlock
│  │                           ──► flush_prompt_title_action 弹 "Template block is empty"（无状态残留）
│  └─ [!cleaned.is_empty()]
│       ├─ original_title = block_title_value_at_line(&self.text, start_line)  [隐患②: 若残留 "Generating title..." 将作为回滚目标]
│       ├─ set_block_title(start_line, Some("Generating title..."))
│       └─ pending_title_action = Generate { block_start_line, original_title, content }
▼
flush_prompt_title_action (src/app/update/chat/title.rs:106-238)
│  ├─ resolve_prompt_title_model() (titleSummary → defaultModel)
│  ├─ template_block_title_prompt_for(&content, language) (src/chat/title.rs:217-233)
│  ├─ supersede 同块旧 pending_prompt_titles，分配 request_id
│  └─ push Effect::GeneratePromptBlockTitle
▼
apply_title_effects ──► tokio::spawn(execute_title_stream) (src/event/chat/title.rs:92-117, 221-293)
│  ├─ build_title_request: system_prompt = TITLE_SYSTEM_PROMPT ("...Never refuse...")  [根因①: 触发中转 WAF HTTP 400]
│  ├─ run_stream_with_log (30s timeout)
│  │    ├─ 超时 / stop != Complete ──► 仅 tracing::debug! 后返回 None  [隐患③: INFO 日志不可见]
│  │    └─ stop == Complete ──► 聚合 PartKind::Text 到 raw_text
│  └─ parse_generated_title(&raw_text) (src/chat/title.rs:303-328)
│       ├─ is_refusal_title(&candidate)  [根因②: 按标点分句误杀含「无法生成标题」的 bug 标题]
│       └─ 返回 None 时无任何日志  [隐患③: 黑盒失败]
▼
on_prompt_block_title_generated (src/app/update/chat/title.rs:242-337)
   ├─ 校验 request_id 并移除 pending_prompt_titles
   ├─ target_title = generated_title.or(effective_original)
   ├─ set_block_title(block_start_line, target_title)  [隐患②: 若 target_title 仍为 "Generating title..." 返回 false，卡死且吞 Toast]
   └─ applied && generated_title.is_none() ──► 弹 "Failed to generate title"（全仓唯一触发点）
```

### 2.2 本机运行日志与 `usage_log` 实证（只读核查）

来自 `/Users/yonah/.lx-t-dev/logs/lx-tui.log.2026-12-28`（`pid=9458`）与 `~/.lx-t-dev/db/lx.db` `usage_log`：

1. **证据 1 — 中转风控 HTTP 400 连续 4 次失败（2026-12-28 16:20:12–16:20:42 本地时间）**：
   - 请求：`request_id=req-9e18b2d0 / req-71d1dc65 / req-e5f5f69a / req-e76c17af`，`kind="title_block"`，`provider=aishenji`，`model=gpt-6.3-astra`，`transport="openai-responses"`，`body_bytes=2368`，`system_bytes=202`。
   - 响应：`status=400`，`detail={"error":{"message":"请求附带的系统、开发者或用户配置指令命中已配置的危险指令片段，请检查客户端指令配置。","type":"content_policy_violation"}}`。
   - 对照：同一进程 2 分钟前（16:17:58）发往同一 `aishenji / gpt-6.3-astra` 的正常 `chat` 请求（`system_bytes=32137`）`reason="complete"` 成功。差异集中在 `TITLE_SYSTEM_PROMPT`（202 字节）与 `title_instructions_for` 中的 `Never refuse` / `NEVER refuse` 越狱敏感词。
2. **证据 2 — `complete` 后解析返回 `None` 零可观测日志（2026-12-28 16:21:28、16:21:36、16:54:57）**：
   - 请求：`req-addf34d4`（`output_tokens=105`）、`req-43639db1`（`output_tokens=345`）、`req-e0eef816`（`output_tokens=247`, `deltas=71`, `elapsed_ms=7644`），全部 `provider=opencode-go`、`model=deepseek-v4.1-flash`、`reason="complete"`。
   - 若某块正文主题恰好涉及「`/title` 无法生成标题」，模型生成诸如 `修复 /title：无法生成标题问题` 或 `修复空模板块，无法生成标题` 时，现行 `is_refusal_title` 的分句逻辑会将其误判为拒答返回 `None`，并因 `execute_title_stream` 无日志而直接静默弹出 `Failed to generate title`。

### 2.3 关键代码改动设计

#### 改动 1A：移除提示词中触发中转风控的 `Never refuse` / `NEVER refuse`（`src/chat/title.rs`）

- 现状位置：`src/chat/title.rs:24`（`TITLE_SYSTEM_PROMPT`）与 `src/chat/title.rs:47-100`（`title_instructions_for` 6 个语言分支）。
- 要求：
  1. 严格遵守项目规范「lx 的模型提示词一律用英文编写」与现有单测 `prompt_clamps_within_byte_limit_on_utf8_boundary_and_stays_english`（要求 `title_instructions_for` 返回纯 ASCII）。
  2. 彻底移除 `Never refuse` / `NEVER refuse`（不区分大小写不含 `refuse` 词根），改用中性的任务描述措辞（`Always summarize the input into a short title; omit disclaimers or meta-commentary.` / `Do not include disclaimers or meta-explanations stating that a title cannot be generated...`）。
  3. 保持 `TITLE_PROMPT_MAX_BYTES = 960` 与 `TEMPLATE_TITLE_PROMPT_MAX_BYTES = 2048` 字节预算与既有语言特征字符串断言不变（`Simplified Chinese`、`Traditional Chinese`、`You MUST write the title in English`、`Ignore English template field labels`、`6 to 20 Chinese characters`、`at most 36 characters and at most 5 words`、`Never output a generic verb alone`）。

拟议关键代码（`src/chat/title.rs`）：

```rust
/// 标题生成专用非空系统提示词（避免各 Transport 发送空字符串 system 块导致 400，
/// 同时避免使用易触发中转内容风控的 "Never refuse" 类指令词）。
pub const TITLE_SYSTEM_PROMPT: &str = "You are a concise conversation and task title generator. Output only a single-line title text with no quotes, markdown, braces, or trailing punctuation. Always provide a short topic title instead of answering the request or adding disclaimers.";
```

`title_instructions_for` 6 个分支统一替换拒答句：
- `SimplifiedChinese`：将 `NEVER refuse, and NEVER output meta-explanations stating that a title cannot be generated or that the input is not a task description.` 改为 `Always provide a short title and omit disclaimers or meta-explanations about the input.`
- `TraditionalChinese` / `Japanese` / `Korean` / `English` / `Auto`：将 `NEVER refuse or output meta-explanations.` 改为 `Always provide a short title and omit disclaimers or meta-explanations.`

#### 改动 1B：收紧 `is_refusal_title` 分句判定，消除合法 bug 标题误杀（`src/chat/title.rs`）

- 现状缺陷（`src/chat/title.rs:355-429`）：
  - `refusal_sentences(title)` 按 `:`、`：`、`,`、`，`、`.`、`。`、`;`、`；`、`!`、`！`、`?`、`？`、`\n` 切分后，对**所有**分句无差别套用 `DIRECT_REFUSALS` 与 `EN_REFUSALS`。
  - 导致 `"修复 /title：无法生成标题问题"`、`"修复空模板块，无法生成标题"`、`"Fix /title: cannot generate title"` 的第二分句命中 `starts_with("无法生成标题")` / `starts_with("cannot generate title")` 而被误杀。
- 设计方案：
  1. 将 `title` 分为「首句（`first`）」与「后续分句（`rest`）」。
  2. **首句**（含整串 `refusal_probe(title)`）始终按 `DIRECT_REFUSALS`、`cjk_cannot && cjk_meta`、`EN_REFUSALS`（额外兼容 `"i cannot generate title"` / `"i can't generate title"` / `"i am unable to generate"` / `"i'm unable to generate"`）判定。
  3. **后续分句**仅在**首句属于道歉/元提示/空输入引导语**（`is_refusal_lead_in(first)`）时才执行拒答匹配；若首句是具体任务动作或模块名（如 `"修复 /title"`、`"Fix /title"`、`"Prompt 模板块"`），后续分句属于问题描述，绝不判定为拒答。

拟议关键代码（`src/chat/title.rs`）：

```rust
/// 仅当首句属于道歉、元提示或“输入为空”类引导语时，后续分句才参与拒答判定；
/// 避免把「修复 /title：无法生成标题」「Fix /title: cannot generate title」这类合法任务标题误杀。
fn is_refusal_lead_in(first_segment: &str) -> bool {
    const CJK_LEAD_INS: &[&str] = &[
        "抱歉",
        "很抱歉",
        "对不起",
        "不好意思",
        "提示",
        "注意",
        "说明",
        "错误",
        "输入",
        "当前输入",
        "该输入",
        "對不起",
        "說明",
        "錯誤",
        "輸入",
        "當前輸入",
        "該輸入",
        "すみません",
        "申し訳",
        "죄송",
    ];
    if CJK_LEAD_INS
        .iter()
        .any(|prefix| first_segment.starts_with(prefix))
    {
        return true;
    }
    const EN_LEAD_INS: &[&str] = &[
        "sorry",
        "i'm sorry",
        "i am sorry",
        "apologies",
        "note",
        "notice",
        "warning",
        "error",
        "invalid",
        "input",
        "the input",
        "this input",
        "no valid",
        "empty input",
    ];
    let lower = first_segment.to_ascii_lowercase();
    EN_LEAD_INS
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn segment_matches_cjk_refusal(probe: &str) -> bool {
    const DIRECT_REFUSALS: &[&str] = &[
        "无法生成标题",
        "无法生成任务标题",
        "不能生成标题",
        "不能生成任务标题",
        "无法提炼标题",
        "无法总结标题",
        "无法概括标题",
        "不是任务描述",
        "未提供任务",
        "无有效任务",
        "无任务描述",
        "無法生成標題",
        "無法生成任務標題",
        "不能生成標題",
        "不是任務描述",
        "未提供任務",
        "タイトルを生成できません",
        "タイトルを作成できません",
        "要約できません",
        "제목을 생성할 수 없습니다",
        "제목을 만들 수 없습니다",
        "요약할 수 없습니다",
    ];
    if DIRECT_REFUSALS.iter().any(|pat| probe.starts_with(pat)) {
        return true;
    }
    let has_cjk_cannot = [
        "无法生成",
        "不能生成",
        "无法提炼",
        "无法总结",
        "无法概括",
        "無法生成",
    ]
    .iter()
    .any(|pat| probe.starts_with(pat));
    let has_cjk_meta = ["标题", "標題", "任务", "任務", "输入", "輸入"]
        .iter()
        .any(|pat| probe.contains(pat));
    has_cjk_cannot && has_cjk_meta
}

fn segment_matches_en_refusal(lower_probe: &str) -> bool {
    const EN_REFUSALS: &[&str] = &[
        "cannot generate title",
        "cannot generate a title",
        "can't generate title",
        "can't generate a title",
        "i cannot generate title",
        "i cannot generate a title",
        "i can't generate title",
        "i can't generate a title",
        "unable to generate title",
        "unable to generate a title",
        "i am unable to generate title",
        "i am unable to generate a title",
        "i'm unable to generate title",
        "i'm unable to generate a title",
        "not a task description",
        "input is not a task",
        "no task description",
        "cannot summarize",
    ];
    EN_REFUSALS.iter().any(|pat| lower_probe.starts_with(pat))
}

fn is_refusal_title(title: &str) -> bool {
    let whole = refusal_probe(title);
    if whole.is_empty() {
        return false;
    }
    let segments: Vec<&str> = refusal_sentences(title)
        .map(refusal_probe)
        .filter(|probe| !probe.is_empty())
        .collect();
    let Some(&first) = segments.first() else {
        return false;
    };
    if segment_matches_cjk_refusal(whole)
        || segment_matches_cjk_refusal(first)
        || segment_matches_en_refusal(&whole.to_ascii_lowercase())
        || segment_matches_en_refusal(&first.to_ascii_lowercase())
    {
        return true;
    }
    if !is_refusal_lead_in(first) {
        return false;
    }
    segments.iter().skip(1).any(|seg| {
        segment_matches_cjk_refusal(seg)
            || segment_matches_en_refusal(&seg.to_ascii_lowercase())
    })
}
```

#### 改动 1C：补齐 `execute_title_stream` 失败与解析 `None` 的 `WARN` 诊断日志（`src/event/chat/title.rs`）

- 现状缺陷（`src/event/chat/title.rs:269-293`）：
  - 30s 超时与 `outcome.stop != StopReason::Complete` 仅打 `tracing::debug!`（默认 `INFO` 级别日志完全看不到）。
  - `parse_generated_title(&raw_text)` 返回 `None` 时**零日志**，且未统计 `PartKind::Reasoning` delta 数量，无法区分「模型只输出推理无正文」与「正文被 `parse_generated_title` 过滤」。
- 拟议关键代码（`src/event/chat/title.rs`）：

```rust
    let outcome =
        match tokio::time::timeout(Duration::from_secs(TITLE_TIMEOUT_SECS), stream_fut).await {
            Ok(outcome) => outcome,
            Err(_) => {
                tracing::warn!(
                    target: "lx::agent::title",
                    kind,
                    provider = %model.provider,
                    model = %model.model,
                    timeout_secs = TITLE_TIMEOUT_SECS,
                    "title generation timed out"
                );
                return None;
            }
        };
    if outcome.stop != StopReason::Complete {
        tracing::warn!(
            target: "lx::agent::title",
            kind,
            provider = %model.provider,
            model = %model.model,
            stop = ?outcome.stop,
            "title generation stopped early"
        );
        return None;
    }
    let mut raw_text = String::new();
    let mut reasoning_deltas = 0usize;
    for delta in outcome.deltas {
        if let ChatDelta::Part(part) = delta {
            match part.kind {
                PartKind::Text => {
                    let remaining = TITLE_MAX_OUTPUT_BYTES.saturating_sub(raw_text.len());
                    if remaining > 0 {
                        raw_text.push_str(title::truncate_utf8_bytes(&part.text, remaining));
                    }
                }
                PartKind::Reasoning => {
                    reasoning_deltas += 1;
                }
            }
        }
    }
    let parsed = title::parse_generated_title(&raw_text);
    if parsed.is_none() {
        let preview: String = raw_text
            .chars()
            .take(120)
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        tracing::warn!(
            target: "lx::agent::title",
            kind,
            provider = %model.provider,
            model = %model.model,
            raw_bytes = raw_text.len(),
            reasoning_deltas,
            raw_preview = %preview,
            "title generation response rejected or empty"
        );
    }
    parsed
```

> 说明：仅在失败路径输出单行 `WARN`，属于极低频用户显式动作/异常日志，符合 `code-writing-standards.md` 禁止高频刷屏规范；且避免 `break` 过早跳过 `reasoning_deltas` 计数（同时保持 `raw_text` 上限 `TITLE_MAX_OUTPUT_BYTES` 防止大响应内存增长）。

#### 改动 1D：阻止 `{title: Generating title...}` 被 800ms 自动保存落库，并修复残留占位符回滚卡死（`src/app/update/chat/title.rs`、`src/app/update/chat/mod.rs`、`src/app/update/interaction.rs`）

- 现状缺陷 1（800ms 自动保存把占位符落库）：
  - `confirm_generate_block_title` 调用 `self.record(EditKind::Other)` 置脏 `state.prompt`，而 `tick_prompt_autosave`（`src/app/update/interaction.rs:422-432`）和 `next_deadline`（`src/app/update/interaction.rs:466-468`）只检查了 `paste_proposal_open()`，未检查当前显示页是否存在在途 `/title` 生成。由于模型请求普遍耗时 2–12s（> 800ms），占位符几乎每次都会被自动保存写进 SQLite。
- 现状缺陷 2（残留占位符重试失败卡死）：
  - 若正文里因崩溃/外部写入残留了 `{title: Generating title...}` 且内存中 `pending_prompt_titles` 无对应项，再执行 `/title` 时 `confirm_generate_block_title` 读到的 `original_title` 为 `Some("Generating title...")`。
  - 当此次生成失败（或无模型 / 空 prompt 立即回滚）时，`target_title` 仍为 `Some("Generating title...")`；`Prompt::set_block_title` 在 `src/app/prompt/template.rs:127` 判断新旧文本相同直接返回 `false`，导致 `applied == false`——既不清除卡死的占位符，也不弹出 `Failed to generate title` Toast。
- 拟议关键代码：

1. `src/app/update/chat/title.rs` 新增查询与归一化辅助：

```rust
/// 将残留的占位符基准归一化为空标题，绝不把 `Generating title...` 当作回滚目标。
fn sanitize_rollback_title(title: Option<String>) -> Option<String> {
    match title {
        Some(value) if value.trim() == text::PROMPT_TITLE_GENERATING => Some(String::new()),
        other => other,
    }
}

/// 当前正在编辑并展示的 Prompt 页是否存在在途 `/title` 生成请求。
///
/// 供 800ms 自动保存轮询与唤醒点检查，避免将 `{title: Generating title...}` 瞬态占位符提前写入 SQLite。
pub fn has_pending_prompt_title_on_displayed_page(state: &AppState) -> bool {
    if state.pending_prompt_titles.is_empty() {
        return false;
    }
    let displayed_ws = state.prompt_workspace();
    state.pending_prompt_titles.values().any(|pending| {
        resolve_target_workspace(state, pending.workspace_index, Some(pending))
            == Some(displayed_ws)
            && workspace_targets_page(state, displayed_ws, pending.editing, pending.page_id)
    })
}
```

2. 在 `flush_prompt_title_action`（`src/app/update/chat/title.rs:125-236`）中，**必须先解析目标并继承/作废同块旧在途请求，再处理早退回滚**（避免在途第 1 次请求原本持有 `original_title = Some("Old")` 时，第 2 次触发恰好无模型/空 prompt 早退把 `"Old"` 误清洗为空串并遗留旧请求）：
   - 第一步：解析 `(workspace_index, workspace_key, editing, page_id)`，查找并移除 `state.pending_prompt_titles` 中同工作区、同页、同 `block_start_line` 的在途旧请求；若 `original_title.as_deref() == Some(text::PROMPT_TITLE_GENERATING)` 且旧请求存在，继承旧请求的 `original_title`。
   - 第二步：对继承结果执行 `let preserved_original = sanitize_rollback_title(preserved_original);`（仅有旧请求时保留真实 `"Old"`，无旧请求的真正残留占位符才归一化为 `Some("")`）。
   - 第三步：若 `resolve_prompt_title_model()` 为 `None` 或 `template_block_title_prompt_for` 为 `None`，用 `preserved_original.as_deref()` 回滚标题并弹对应 Warning Toast。
   - 第四步：正常分配递增 `request_id`，写入 `pending_prompt_titles` 与 `Effect::GeneratePromptBlockTitle`。
3. 在 `on_prompt_block_title_generated`（`src/app/update/chat/title.rs:264-270`）中：
   ```rust
   let effective_original = pending
       .as_ref()
       .and_then(|p| p.original_title.as_deref())
       .or(original_title)
       .map(|orig| {
           if orig.trim() == text::PROMPT_TITLE_GENERATING {
               ""
           } else {
               orig
           }
       });
   let target_title = generated_title.or(effective_original);
   ```
   - 当 `is_displayed_page && !applied`（例如用户生成中途手动改写了标题）时，调用 `state.prompt.reset_autosave_watch()` 清理过期的 revision 观测，保证事件循环下一拍 `update::tick` 立即按最新 `revision` 重新起表 800ms 自动保存。
4. 在 `src/app/update/chat/mod.rs` 导出 `has_pending_prompt_title_on_displayed_page`，并在 `src/app/update/interaction.rs` 接入两处自动保存门槛：
   - `tick_prompt_autosave`（`src/app/update/interaction.rs:422-432`）：
     ```rust
     fn tick_prompt_autosave(state: &mut AppState, now: Instant) -> bool {
         if !prompt_item_editing(state)
             || state.prompt.paste_proposal_open()
             || super::chat::has_pending_prompt_title_on_displayed_page(state)
             || !state.prompt.autosave_due(now, PROMPT_AUTOSAVE_DELAY)
         {
             return false;
         }
         commit_editing_prompt(state);
         true
     }
     ```
   - `next_deadline`（`src/app/update/interaction.rs:466-468`）：
     ```rust
     let autosave = (prompt_item_editing(state)
         && !super::chat::has_pending_prompt_title_on_displayed_page(state))
         .then(|| state.prompt.autosave_deadline(PROMPT_AUTOSAVE_DELAY))
         .flatten();
     ```
   - 当生成完成且 `applied == true` 时，`on_prompt_block_title_generated` 立即调用 `commit_prompt_buffer(state, resolved_ws)` 一次性持久化最终结果；若用户生成中途手动改掉了标题（`applied == false`），`pending_prompt_titles.remove(&request_id)` 解除暂停并重置 autosave 观测，事件循环下一拍 `update::tick` 重新起表并在静置 800ms 后自动落库用户的手动编辑。
   - 备注：若块原本无 `{title: }` 行且因崩溃残留了 `{title: Generating title...}`，重试失败时 `sanitize_rollback_title` 会归一化为 `{title: }`（安全空标题行，避免占位符永久卡死）。

---

## 3. Bug 2 根因分析与详细设计（`lx` `ask` 面板打开后消息列表鼠标滚动）

### 3.1 滚轮路由链路与精确故障点

```text
handle_mouse_event (src/event/mouse/mod.rs:55-60)
▼
handle_mouse_wheel (src/event/mouse/wheel.rs:282-676)
│  ├─ 拖拽自动滚动 / overlay 模态拦截 / prompt 命令面板 / 拖拽选区
│  └─ pane_at 命中 PaneView::Lx 或右侧 Web 面板
▼
handle_lx_pane_wheel (src/event/mouse/wheel.rs:719-923)
│  ├─ L728-736: approval_visible && inside approval.rect  ──► return (吞掉)
│  ├─ L737-800: paste / mention / refer / slash / block_panel ──► 面板内滚自身或吞掉
│  ├─ L801-829: task_rects && row in output.y..list.y ──► 滚 Processes/Agents/External/Btw 上方输出区
│  ├─ L830-869: task_rects && !external_popup && inside list ──► 滚任务列表或编辑态 composer
│  ├─ L870-896: !approval_visible && ask_wheel_zone == Some ──► 滚 ask 选项或预览区，return
│  │
│  ├─ [BUG] L897-903:
│  │    if vertical_wheel_delta.is_some()
│  │        && (target.lx.task.is_some() || target.lx.ask.is_some()) {
│  │        return;  // ◄── 位于 history_wheel_region 之前！直接吞掉了 ask 上方可见消息列表的滚轮！
│  │    }
│  │
│  ├─ L904-917: history_wheel_region(inner, &target.lx) contains (col, row)
│  │    ├─ chat_geometry_is_live(lx) = lx.task.is_none() && !loading_session && has_history(lx)
│  │    ├─ history_wheel_region 已算好 bottom_box = lay.input.or(lay.ask)，覆盖 area.y..ask.y！
│  │    └─ history_rows + update::scroll_lx_history ──► 永远走不到！
│  │
│  └─ L918-922: 兜底 update::scroll_lx_input（滚动底部主输入框）
```

### 3.2 关键代码改动设计

#### 改动 2A：调整 `handle_lx_pane_wheel` 隐藏输入框守卫位置（`src/event/mouse/wheel.rs`）

将 `L897-903` 的 `task.is_some() || ask.is_some()` 守卫**移至 `history_wheel_region` 之后、`scroll_lx_input` 之前**。

修改前（`src/event/mouse/wheel.rs:897-923`）：

```rust
    if vertical_wheel_delta(mouse.kind).is_some()
        && state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.task.is_some() || target.lx.ask.is_some())
    {
        return;
    }
    if let Some(delta) = vertical_wheel_delta(mouse.kind)
        && let Some(history_rect) = state
            .pane_anywhere(pane)
            .and_then(|target| ui::main_content::lx::history_wheel_region(inner, &target.lx))
        && history_rect.contains((mouse.column, mouse.row).into())
    {
        if let Some((total, visible)) = state.pane_anywhere(pane).and_then(|target| {
            ui::main_content::lx::history_rows(inner, &target.lx, cache.pane(pane))
        }) && update::scroll_lx_history(state, pane, delta, total, visible)
        {
            *dirty = true;
        }
        return;
    }
    if let Some(direction) = vertical_wheel_direction(mouse.kind)
        && update::scroll_lx_input(state, pane, direction)
    {
        *dirty = true;
    }
```

修改后（`src/event/mouse/wheel.rs`）：

```rust
    if let Some(delta) = vertical_wheel_delta(mouse.kind)
        && let Some(history_rect) = state
            .pane_anywhere(pane)
            .and_then(|target| ui::main_content::lx::history_wheel_region(inner, &target.lx))
        && history_rect.contains((mouse.column, mouse.row).into())
    {
        if let Some((total, visible)) = state.pane_anywhere(pane).and_then(|target| {
            ui::main_content::lx::history_rows(inner, &target.lx, cache.pane(pane))
        }) && update::scroll_lx_history(state, pane, delta, total, visible)
        {
            *dirty = true;
        }
        return;
    }
    // `task` / `ask` 面板打开时底部主输入框被替换隐藏：未命中面板与可见历史区（如左右边距、
    // 底栏或审批覆盖下的隐藏面板区）时直接吞掉，绝不穿透滚动看不见的主输入框。
    if vertical_wheel_delta(mouse.kind).is_some()
        && state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.task.is_some() || target.lx.ask.is_some())
    {
        return;
    }
    if let Some(direction) = vertical_wheel_direction(mouse.kind)
        && update::scroll_lx_input(state, pane, direction)
    {
        *dirty = true;
    }
```

#### 改动 2B：同步修正 `src/ui/main_content/lx/ask.rs:548-549` 过期注释

将 `面板外 None（事件层据此吞掉）` 更新为：
`面板外 None（事件层按区域继续路由到可见历史区，仍阻断穿透到底部隐藏输入框）。`

### 3.3 全边界场景校验矩阵（Bug 2）

| 场景 | 鼠标坐标落点 | 路由命中顺序 | 期望行为 |
|---|---|---|---|
| 主聊天 + `ask` 打开（`task == None`） | `history_wheel_region` 内（`area.y..ask.y`, `ask.x..ask.right()`） | 跳过 `ask_wheel_zone`（`None`）→ 命中 `history_wheel_region` | 正常滚动 `lx.chat.history_scroll`，置 `*dirty = true` |
| 主聊天 + `ask` 打开（`task == None`） | `ask` 面板内部（选项区或预览区） | 命中 `ask_wheel_zone` → `apply_ask_wheel` → `return` | 正常滚动 `ask` 选项/预览，不滚动历史 |
| 主聊天 + `ask` 打开（`task == None`） | 窗格左右边距（`MARGIN = 2` 列）或 `ask` 外非历史区 | `ask_wheel_zone == None` → `history_wheel_region` 未包含 → 命中守卫 `return` | 吞掉事件，隐藏的主输入框 `lx.scroll()` 不变 |
| 主聊天 + `ask` 打开 + 无历史（欢迎页） | 面板上方欢迎页区域 | `chat_geometry_is_live` 返回 `false` → `history_wheel_region == None` → 命中守卫 `return` | 不滚动历史也不滚动隐藏输入框 |
| 主聊天 + `ask` + `approval` 同时打开 | `approval.rect` 内 | 命中 `L728-736` → `return` | 吞掉，不穿透到 `ask` 或历史（既有测试保护） |
| 主聊天 + `ask` + `approval` 同时打开 | `approval.rect` 上方的可见消息列表 | 跳过 `approval` → 跳过 `ask`（`!approval_visible`）→ 命中 `history_wheel_region` | 正常滚动上方可见消息历史 |
| 主聊天 + `ask` + `approval` 同时打开 | `ask.rect` 内（被 `approval` 压制） | 跳过 `ask`（`!approval_visible`）→ 不在 `history_wheel_region`（`y >= ask.y`）→ 命中守卫 `return` | 吞掉，不滚动 `ask` 也不滚动隐藏输入框 |
| `task` 打开（`Processes`/`Agents`/`Btw`） | 上方输出区 / 下方列表 / 底部状态栏 | `L801-869` 处理输出与列表；其余路径因 `chat_geometry_is_live == false` 跳过历史并命中守卫 `return` | 与既有行为完全一致，底栏不滚隐藏输入框 |
| `task` 打开 + `External` 页有挂起 `ask`（`external_ask`） | `output`（`output.y..list.y`） / `ask`（`list.y..bottom`） / 边距 | `L801-829` 滚 External 详情；`L870-896` 滚 `ask`；其余因 `chat_geometry_is_live == false` 命中守卫 `return` | 与既有行为完全一致 |
| 右侧 `RightTab::Web` 面板（非紧凑与紧凑模式） | 复用 `handle_lx_pane_wheel` | 与上述主区 `lx` 完全一致 | 自动同步修复 |

---

## 4. Bug 3 根因分析与详细设计（Daemon 模式 `lx` 自动生成会话标题断链）

### 4.1 断链调用流与本机实证

- **实证**：只读检索最近 7 天日志 `~/.lx-t-dev/logs/lx-tui.log.2026-12-22..28`，`kind="title"` 出现 **0 次**（所有 `title` 用途记录均为 Prompt 的 `kind="title_block"`）。
- **代码链路**：

```text
TUI 发送首轮消息 (LxEntry::Native / LxEntry::Hybrid)
│  └─ DaemonBridge::pump_effects (src/event/daemon.rs:201-206)
│       └─ 拦截 Effect::BeginChatTurn 经 REST 发往 Daemon（TUI 本地不走 on_turn_committed）
▼
Daemon handle_start_turn (src/daemon/coordinator/engine.rs:539-656)
│  ├─ L559: reload_engine_configs(state) ──► 加载最新 models (titleSummary / defaultModel)
│  ├─ L644: update::try_send(state, pane)
│  ├─ L654: persistence.pump(state)
│  │    ├─ execute_chat_effect(BeginChatTurn) ──► update::on_turn_committed (src/app/update/chat/mod.rs:688)
│  │    │    └─ title::maybe_schedule_session_title (src/app/update/chat/title.rs:18-76)
│  │    │         ├─ state.pending_session_titles.insert(session_id)
│  │    │         └─ state.effects.push(Effect::GenerateSessionTitle { ... })
│  │    └─ is_network_effect 返回 true ──► Effect::GenerateSessionTitle 原样留在 state.effects
│  └─ L655: chat::pump_chat_streams(...) ──► 仅消费聊天流，不消费 GenerateSessionTitle
│
╳  [断链 1] engine.rs 全文件漏调 chat::apply_title_effects(state, ev_tx)！
│           结果：永远不 spawn execute_title_stream，且 GenerateSessionTitle 在 state.effects 中永久滞留。
▼
AppEvent::TitleGenerated (src/daemon/coordinator/engine.rs:1506-1509)
│  └─ 现状：仅调 chat::handle_title_generated(state, persistence, event) + persistence.pump(state)
│
╳  [断链 2] 即便补通断链 1，落库成功后也未更新 coordinator.active[sid].live.title，
│           也未广播 DaemonEvent::SessionMetadataChanged 通知已连接的 TUI 刷新标题与 /resume 列表！
▼
TUI 侧 (src/app/update/chat/daemon.rs:1191-1227)
   └─ 已完整支持 DaemonEvent::SessionMetadataChanged ──► 自动更新 active_sessions、target.lx.chat.session_title、/resume 列表
```

### 4.2 关键代码改动设计

#### 改动 3A：拆分可区分“DB 实际落库成功”的回填辅助（`src/event/chat/title.rs`、`src/event/chat/mod.rs`）

为什么不能直接用 `handle_session_title_generated(...) -> bool` 的返回值决定是否广播？
1. 若 Daemon 侧虚拟窗格在标题返回前已被回收/解绑，`update::apply_generated_session_title` 返回 `false`，但 SQLite 已经成功更新，此时仍必须广播 `SessionMetadataChanged` 刷新所有 TUI 客户端；
2. 若模型失败走 `fallback`（使用 `initial_title`）分支，它不走 DB `rename_chat_session_if_title_matches` 校验——此时**绝不能**向 TUI 广播 `SessionMetadataChanged`，避免覆盖用户在 Daemon 侧通过 `POST /api/sessions/:id/rename` 手动改过的标题。

拟议关键代码（`src/event/chat/title.rs`）：

```rust
/// 处理新会话后台自动标题生成完成事件，同时返回是否真正通过 DB 防覆盖校验落库了新标题。
///
/// Daemon 仅在第二项返回 `Some(new_title)` 时向已连接终端广播 `SessionMetadataChanged`：
/// - 即使 Daemon 侧虚拟窗格已释放，只要 DB 匹配更新成功仍能通知客户端刷新；
/// - 若生成失败走 `initial_title` 兜底或因用户手动改名被 DB 拒写，返回 `None` 绝不广播覆盖。
pub fn handle_session_title_generated_persisted(
    state: &mut AppState,
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    initial_title: &str,
    title: Option<&str>,
) -> (bool, Option<String>) {
    // 1. 内存级校验：若已不在 pending 集合中，说明用户期间手动改过名或已删除会话。
    if !update::take_pending_session_title(state, session_id) {
        return (false, None);
    }
    let Some(new_title) = title.filter(|value| !value.trim().is_empty()) else {
        // 模型失败或拒答被过滤时，仅在本地回退使用首轮干净预览标题更新窗格顶边框胶囊，不落库也不广播。
        let changed = title::parse_generated_title(initial_title)
            .is_some_and(|fallback| update::apply_generated_session_title(state, session_id, &fallback));
        return (changed, None);
    };
    // 2. 数据库级校验：仅当当前标题仍等于首轮初始兜底标题时更新。
    if !persistence.rename_chat_session_if_title_matches(
        workspace,
        session_id,
        initial_title,
        new_title,
    ) {
        return (false, None);
    }
    let changed = update::apply_generated_session_title(state, session_id, new_title);
    (changed, Some(new_title.to_string()))
}

/// 处理新会话后台自动标题生成完成事件（双重防覆盖校验后静默落库并更新 `/resume` 列表与顶边框胶囊）。
pub fn handle_session_title_generated(
    state: &mut AppState,
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    initial_title: &str,
    title: Option<&str>,
) -> bool {
    handle_session_title_generated_persisted(
        state,
        persistence,
        workspace,
        session_id,
        initial_title,
        title,
    )
    .0
}
```

并在 `src/event/chat/mod.rs` 导出 `handle_session_title_generated_persisted`。

#### 改动 3B：`SessionCoordinator` 新增活跃标题同步与广播方法（`src/daemon/coordinator.rs`）

```rust
/// 后台自动标题落库成功后同步活跃 run 的内存标题并广播 `SessionMetadataChanged`（不刷新 `updated_at_ms`）。
pub fn notify_session_title_updated(&self, workspace: &Path, session_id: &str, title: &str) {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(mut st) = self.inner.state.lock()
        && let Some(run) = st.active.get_mut(session_id)
    {
        run.live.title = trimmed.to_string();
    }
    let _ = self.inner.bus.publish(DaemonEvent::SessionMetadataChanged {
        session_id: session_id.to_string(),
        workspace: workspace.to_string_lossy().into_owned(),
        title: Some(trimmed.to_string()),
        is_favorite: None,
        favorited_at_ms: None,
        updated_at_ms: None,
    });
}
```

#### 改动 3C：Daemon 引擎接通“发”与“广播回传”（`src/daemon/coordinator/engine.rs`）

1. **接通发送**：
   - `handle_start_turn`（`src/daemon/coordinator/engine.rs:655` 之后）：立即调用 `chat::apply_title_effects(state, ev_tx);`，确保新会话首轮提交当拍即触发后台标题生成，不留积压。
   - 主循环 `tick.tick()`（`src/daemon/coordinator/engine.rs:390` 之后）：同步调用 `chat::apply_title_effects(&mut state, &ev_tx);` 作为兜底泵，防止其他提交路径产生孤儿 `GenerateSessionTitle`。
2. **接通广播回传**（`src/daemon/coordinator/engine.rs:1506-1509`）：
   ```rust
   AppEvent::TitleGenerated(event) => {
       match event {
           chat::TitleGeneratedEvent::Session {
               workspace,
               session_id,
               initial_title,
               title,
           } => {
               let (_, persisted_title) = chat::handle_session_title_generated_persisted(
                   state,
                   persistence,
                   &workspace,
                   &session_id,
                   &initial_title,
                   title.as_deref(),
               );
               if let Some(new_title) = persisted_title {
                   coordinator.notify_session_title_updated(
                       &workspace,
                       &session_id,
                       &new_title,
                   );
               }
           }
           other => {
               chat::handle_title_generated(state, persistence, other);
           }
       }
       persistence.pump(state);
   }
   ```
3. **费用实时联动核验**：`apply_title_effects` 对 `GenerateSessionTitle` 传入 `Some(&sender)`（`ev_tx`），`execute_title_stream` 通过 `StreamLog.on_usage_committed`（`src/event/chat/mod.rs:607-616` 的 `usage_committed_notifier`）在账本落库后发出 `AppEvent::ChatNet(ChatNetEvent::UsageCommitted { session_id })`，而 `src/daemon/coordinator/engine.rs:901-917` 已完整处理 `UsageCommitted` 并发布 `DaemonEvent::SessionCostChanged`（`engine.rs:898` 的 `SessionCost` 本身为空分支），天然闭环。
4. **初始标题口径核验**：`db::chat::begin_turn_with_attachments_and_mode` 调用 `strip_references_from_inputs`（内部已做 `Projection::new`）与 `initial_session_title_for_meta`（内部同样 `strip_references_for_display` + `Projection::new`）双端同口径，确保 `rename_chat_session_if_title_matches` 在含引用/折叠粘贴芯片时精确匹配。

---

## 5. 影响面与风险控制

### 5.1 依赖方向与规范检查

- `src/chat/title.rs`：保持纯函数、零 IO、英文模型提示词。
- `src/app/update/chat/title.rs` & `src/app/update/interaction.rs`：纯状态更新，零 IO，不反向依赖 `ui/` 或 `event/`。
- `src/event/chat/title.rs`、`src/event/mouse/wheel.rs`、`src/daemon/coordinator/engine.rs`：事件/协调层只调用 `app::update`、`ui` 纯几何函数与 `persistence`，不违反模块依赖边界。
- **测试文件约束**：全部新增单元测试写入既有外部测试文件（`src/chat/title/tests.rs`、`src/app/update/chat/title/tests.rs`、`src/event/chat/title/tests.rs`、`src/event/tests/lx_ask_task.rs`、`src/daemon/coordinator/tests.rs`、`src/daemon/coordinator/engine/tests.rs`），严禁在实现文件内联 `#[test]`。
- **文案与生产安全**：不新增任何中文 UI 文案，生产代码零 `unwrap()` / `expect()`。

### 5.2 潜在风险与缓解

| 风险 | 影响 | 缓解措施 |
|---|---|---|
| 改动 `TITLE_SYSTEM_PROMPT` / `title_instructions_for` 后，部分已有单测若检查旧文案会失败 | 单测红灯或语义漂移 | 已通读 `src/chat/title/tests.rs` 全量 265 行，确认无断言绑定 `"refuse"`；新增正向断言保证所有分支均为 ASCII 且不含 `refuse`（忽略大小写） |
| 收紧 `is_refusal_title` 后漏放真实模型拒答 | 模型输出拒答文本写入 `{title: ...}` | 保留首句全量中/繁/日/韩/英拒答词表，并在首句为道歉/元提示/空输入引导语（`is_refusal_lead_in`）时继续校验后续分句；单测覆盖正反两组用例 |
| 暂停 800ms 自动保存期间，若用户在生成完成前手动改掉标题，修改是否丢失 | 脏数据延迟或丢失 | 生成返回时无论 `applied` 真假都会先 `pending_prompt_titles.remove(&request_id)`；当 `is_displayed_page && !applied` 时调用 `state.prompt.reset_autosave_watch()`，解除暂停后由事件循环下一拍 `update::tick` 按最新 `revision` 重新起表并在静置 800ms 后自动落库；单测覆盖「生成中不落库 → 完成后提交」与「手动改写标题后恢复自动保存」 |
| 移动 `wheel.rs` 守卫顺序是否破坏 `task`/`approval` 既有防穿透单测 | `lx_ask_task` 回归失败 | `chat_geometry_is_live` 在 `task.is_some()` 时恒返回 `false`，`approval` 在 `L728-736` 已先拦截；运行 `lx_ask_task` 全量单测验证 |
| Daemon 接通 `apply_title_effects` 后，若用户在标题生成期间手动 `/rename` 是否会被覆盖 | 手动重命名被后台覆盖 | 广播严格门控在 `rename_chat_session_if_title_matches` 返回 `true`（`persisted_title.is_some()`）之后；失败 fallback 不广播；单测覆盖「正常广播」与「手动改名后拒写且不广播」 |

---

## 6. 审核与交付边界

- **当前已完成**：
  - 只读源码排查（`codegraph` + `codebase-memory-mcp` + 3 个并行 `explore` 子代理）、本机只读日志与 `usage_log` 取证、Grill Me 四轮边界确认与方案编写；
  - 独立工作区 `.worktrees/fix-prompt-title-and-lx-ask-scroll`（分支 `fix/prompt-title-and-lx-ask-scroll`）完成工作包 A、B、C 全部源码与外部单元测试实施；
  - 经 3 个并行只读 `explore` 子代理完成全量代码与文档 Review（详见 [`review.md`](./review.md)），并已全部修复发现的 P2/P3 缺陷（含同页多块并发 `/title` 防提前落库、8 KiB UTF-8 精确截断、`EN_LEAD_INS` 词边界与无标点拒答拦截、Daemon `notify_session_title_updated` 持锁复核 DB 防 TOCTOU、`apply_title_effects` 消费单测与注释同步）。
- **无法由 Agent 替代的验证**：TUI 实际交互观感、Daemon 实机运行下的会话自动命名刷新，以及真实中转接口（`aishenji` / `opencode-go`）的在线标题生成结果，合并后需由用户运行 `cargo run` 实机确认（注意重启后台 `lx-tui daemon` 使新二进制生效）。

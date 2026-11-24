# Worktree 连接符固定色、`lx`/`ask` 字符图表边框优化与畸形工具参数自纠设计

> **状态：已完成实施、Review（P0–P3 全量修复）、校验并合并至 `dev`**（合并提交 `f48feade`；临时工作区 `.worktrees/sidebar-ws-status-and-lx-diagram-borders`、分支 `feat/sidebar-ws-status-and-lx-diagram-borders` 及隔离开发库已清理）。
> **范围变更说明**：初版曾包含“侧栏 WS Agent 四态标识、后台轮询与悬停 Tooltip（Phase 1–2 / 决策 D3–D6、D8）”，用户实机体验后已于 **Phase 5** 完整撤销并清理，仅保留 git worktree `├─`/`└─` 固定暗灰连接符（D7）及 `src/app/state.rs` 中 `workspace_for_pane` 复用的 8 行去重。本文档已按最终落盘代码同步收口，审查发现与修复记录见同目录 `review.md`。

---

## 0. 背景与现状核查

### 0.1 问题域与核心缺口

| 需求域 | 变更前现状 | 关键问题 / 缺口 |
|---|---|---|
| **Git Worktree `├─`/`└─` 连接符颜色** | `src/ui/left_panel/mod.rs`（Active 列表）将 `Open { child: true }` 的 `prefix_style` 设为青色 `worktree_style`；`src/ui/left_panel/history.rs`（History 列表）将 `row.child` 的 `prefix_style` 设为 `item_style`（存在为青、失效为红）。 | 树形骨架连接符 `├─` / `└─` 随条目状态变红/变青，造成同一棵树内视觉断层；应固定为弱化暗灰 `style::muted_on_border()`，仅右侧标题随状态着色。 |
| **`lx` 字符图表去围栏 & 边框闭合** | `src/chat/prompt.rs`（`PROMPT_VERSION = "lx-19"`）仅有简要草图说明；`src/ui/markdown_render/diagram.rs`（65 行）仅豁免无围栏单行框线，不拆 ```` ``` ```` 围栏、不闭合错位右边框、不对框线弱化着色。 | 真实会话 `sess-18ead8f4dab974f8-0` 复盘证实：模型仍将 5 张布局草图包进裸 ```` ``` ```` 触发代码块 chrome，且多行因缺 1 空格导致右边框不闭合。 |
| **`ask` 工具预览图表对齐** | `src/ui/main_content/lx/ask.rs` 的 `draw_preview_line` 直接 `grid.put_clipped(..., style::text())`，`src/chat/tools/schema.rs` 中 `ask`/`preview` 说明未对齐 `lx` 框图闭合规范。 | `ask` 预览区无法拆壳误包围栏、无法修复错位边框、边框与正文同色且无制表位/控制字符净化。 |
| **`malformed tool arguments` 整轮崩溃** | 传输层在解码闭合处直接 `validate_arguments(&arguments_json)?` 杀流，`openai` `finish_reason="length"` 等场景下整轮立即 `◆ Failed`。 | 真实会话 `sess-18eadd7380ad75a8-0`（`openai-compatible` / `cbcn/deepseek-v4.1-flash`，183 delta 后 755 字节末帧）因参数畸形直接中断整轮，模型无自纠机会。 |
| ~~**WS Agent 状态标识**~~ | *（历史归档：Phase 1–2 曾实现，已于 Phase 5 完整撤销，代码与测试零残留。）* | — |

### 0.2 工具提取可行性评估（字符布局图 & `->` 逻辑链路）

| 候选能力 | 是否提取为 Agent 工具 | 核心工程依据 |
|---|---|---|
| **`->` 逻辑链路** | **不提取** | 不存在右边框对齐问题；穿插在解释正文中间，抽为工具会增加额外 LLM 往返与 schema 膨胀；渲染层自动拆壳即可零延迟解决。 |
| **字符布局图表** | **不提取（渲染层兜底 + 提示词/Schema 强化）** | 零额外延迟、零工具 schema 膨胀、跨全部模型生效，且直接修复 `sess-18ead8f4dab974f8-0` 等存量历史会话显示。 |

### 0.3 最终文件行数与红线核查

严格遵守 `docs/standards/code-writing-standards.md`（生产单文件 ≤ 1000 行，测试单文件 ≤ 1500 行）：

| 文件 | 最终行数 | 职责与拆分说明 |
|---|---:|---|
| `src/ui/markdown_render.rs` | 973 | 接入 `PrevBlock::Diagram`、围栏拆壳与裸框图块调度 |
| `src/ui/markdown_render/diagram/mod.rs` | 981 | 由原 `diagram.rs` 迁为目录模块；承载围栏判定、两阶段闭合对齐、边框着色与 `render_preview_diagram` |
| `src/ui/markdown_render/code_block.rs` | 507 | `extract_code_block` 共用拆壳判定；提供 `pub(super) sanitize_code_line` 与 `can_start_indented_code` |
| `src/ui/markdown_render/incremental.rs` | 299 | 流式增量与全量等价保护（候选图表围栏 + 裸框图尾部暂留） |
| `src/ui/main_content/lx/ask.rs` | 563 | 布局与 `AskLayout.preview_lines` 一次性缓存；绘制职责已拆出至 `ask/render.rs` |
| `src/ui/main_content/lx/ask/render.rs` | 449 | `ask` 面板纯绘制（`draw_preview_line` O(1) 读取 `lay.preview_lines`） |
| `src/ui/left_panel/mod.rs` / `history.rs` | 900 / 459 | Active 与 History 列表 worktree `├─`/`└─` 连接符固定暗灰 |
| `src/chat/transport/tools/mod.rs` | 746 | `ToolCallBuffer` 安全快照回退、`end_all_open_truncated`、`normalize_tool_arguments` / `normalize_or_defer_arguments` |
| `src/chat/transport/{openai,anthropic,responses,google}/mod.rs` | 642 / 879 / 544 / 547 | 四协议参数延迟结算与三协议输出上限截断统一发射 `ModelStepStop::TruncatedToolCalls` |
| `src/chat/agent_loop/mod.rs` / `ready_calls.rs` | 920 / 132 | 抽出 `ready_calls.rs`（`StepCall`），零 IO 畸形/截断工具级自纠与 3 步熔断 |
| `src/app/state/lx/chat/steps.rs` / `stream.rs` / `view.rs` | 988 / 503 / 204 | 对象校验、`"{}"` 即时归一、取消/详因回填、`/resume` 错误体不兜底构造详情树 |
| `src/chat/prompt.rs` / `src/chat/tools/schema.rs` | 599 / 705 | `PROMPT_VERSION = "lx-20"` 与 `ask`/`preview` 英文框图规范 |

---

## 1. 最终生效边界决策

| 编号 | 决策主题 | 最终结论 |
|---|---|---|
| **D1** | 图表/链路是否提取为工具 | **均不提取为工具**；采用「提示词/Schema 强化 + 渲染层围栏拆壳 + 两阶段边框闭合对齐」。 |
| **D2** | 字符布局图围栏拆壳与边框着色 | 仅自动剥离无语言/纯文本图表围栏（`""`/`text`/`plaintext`/`plain`/`txt`/`ascii`/`diagram`/`box`/`wireframe`/`layout`/`flowchart`/`flow`/`art`），绝不动真实编程语言代码块；框线字符着弱化灰 `style::md_read_rule()`（`#7d8590`），框内文字保持 `style::text()` 且不做行内 Markdown 折叠。 |
| **D7** | Git Worktree `├─`/`└─` 颜色 | **Active 列表与 History 列表统一**将 `├─`/`└─` 固定为 `style::muted_on_border()`（悬停/拖拽仅叠加 `selection()` 底色）；仅标题按状态着色（已打开/存在为青、失效为红、未打开为暗灰）。 |
| **D9（Phase 6）** | `ask` 预览图对齐 | `ask` 预览与 `lx` 消息列表共享 `diagram::render_preview_diagram`，在 `AskLayout::compute` 一次性缓存 `preview_lines`，同步英文 `ask`/`preview` schema。 |
| **D10（Phase 7 + Review）** | 畸形/截断工具参数恢复（加固版方案 A） | 传输层无损归一并避免流中途误覆写合法嵌套 JSON；四协议正常闭合畸形不杀流、三协议输出上限截断统一发 `ModelStepStop::TruncatedToolCalls`；`agent_loop` 零 IO 结算工具级 `Failed`（安全 `{}` 落库回放、不回显原串、3 步连续熔断）；EOF 断流仍按 `tool input truncated` 失败。 |
| ~~**D3–D6, D8**~~ | ~~WS Agent 状态与后台轮询~~ | ~~已于 Phase 5 完整撤销（历史归档）。~~ |

---

## 2. 最终架构与数据流全景

严格保持 `app/`（纯状态与更新）← `event/`（IO/调度）与 `ui/`（纯只读渲染）的单向边界：

```text
src/
  app/
    state.rs                                `workspace_cwd_for_pane` / `chat_session_key_for_pane` 复用 `workspace_for_pane` 去重保留
    state/lx/chat/
      steps.rs                              `accept_arguments` 强制根为 JSON 对象，非法立即归一 `"{}"`
      stream.rs                             `finish_response` 兼容 `TruncatedToolCalls`；`settle_tool_result` 支持早停占位回填 `Failed` 或转 `Cancelled`
    update/chat/
      view.rs                               `tool_view_of` 对 `Failed` + `{"tool":"error"}` 跳过 Subagent/WebSearch 参数兜底树
  event/chat/subagent/
    tools.rs                                `finish_child_tool` 向影子 `handle.chat` 回填真实 `summary`/`result_json`/`error`
  chat/
    events.rs                               `ModelStepStop` 新增 `TruncatedToolCalls`
    prompt.rs                               `PROMPT_VERSION: "lx-19" -> "lx-20"`；强化裸文本图表约束并使用纯 ASCII 令牌示例（`[=]`/`[<]`）
    tools/schema.rs                         同步 `ask` 与 `preview` 英文框图规范
    transport/
      tools/mod.rs                          `ToolCallBuffer` 精确重发去重 + 闭合期累计快照回退 + `end_all_open_truncated` + 流式 O(1) `normalize_tool_arguments` / `normalize_or_defer_arguments`
      openai/mod.rs                         闭合畸形延迟；`finish_reason="length"` 有调用时发 `TruncatedToolCalls`
      anthropic/mod.rs                      `content_block_stop` 延迟；`stop_reason="max_tokens"` 有调用时发 `TruncatedToolCalls`
      responses/mod.rs                      闭合延迟；`response.incomplete` 有调用时发 `TruncatedToolCalls`
      google/mod.rs                         非对象/畸形参数经 `normalize_or_defer_arguments` 延迟结算
    agent_loop/
      ready_calls.rs                        [新增] `StepCall`、`ready_calls(deltas, truncated)`：畸形或截断统一转 `"{}"` + 英文错因
      mod.rs                                权限/深度校验先于畸形结算；零 IO 结算；`steer` 重置计数；3 步全畸形/截断熔断
      tests/malformed_args.rs               [新增] 畸形参数自纠、混合步、截断零执行、3 步熔断、不可用工具优先级回归
  ui/
    style.rs                                更新 `workspace_worktree()` 注释（仅用于 worktree 标题）
    left_panel/
      mod.rs / history.rs                   Active 与 History 的 git worktree `├─`/`└─` 恒为 `highlight.patch(style::muted_on_border())`
    main_content/lx/
      ask.rs                                `AskLayout.preview_lines` 单次缓存解析结果，`rows_model` 取 `.len()`
      ask/render.rs                         [新增拆分] `draw_preview_line` 按下标 O(1) 绘制带缩进与分色 span 的预览行
    markdown_render.rs                      `PrevBlock::Diagram`；围栏拆壳；裸框图整块交 `diagram` 渲染
    markdown_render/
      code_block.rs                         `extract_code_block` 同步拆壳；提供 `pub(super) sanitize_code_line`、`can_start_indented_code`
      incremental.rs                        候选图表围栏（前 4 非空行探测）与未闭合裸框图尾部暂留，流式与全量逐字节等价
      diagram/mod.rs                        [重构自 diagram.rs] 围栏拆壳、4 列制表位/控制字符净化、两阶段边框闭合（含左侧/并排内框）、弱化灰描边、`render_preview_diagram`
      diagram/tests.rs                      [新增] `sess-18ead8f4dab974f8-0` 回归、目录树/代码防误伤、并行流图、制表位净化、内嵌子框与流式等价
```

---

## 3. 模块一设计：Git Worktree `├─`/`└─` 连接符固定色

1. **Active 列表（`src/ui/left_panel/mod.rs`）**：`Open { child: true }` 的 `prefix_style` 固定为 `highlight.patch(style::muted_on_border())`，`content_style` 保持 `worktree_style`（青色）；`UnopenedWorktree` 沿用暗灰。
2. **History 列表（`src/ui/left_panel/history.rs`）**：`row.child` 前置分支固定 `prefix_style = highlight.patch(style::muted_on_border())`，不再随 `entry.exists` 变青或变红；仅右侧标题按 `exists` 着青色/红色。
3. **样式注释（`src/ui/style.rs`）**：明确 `workspace_worktree()` 仅用于 worktree 名称/分支文本。

---

## 4. 模块二设计：`lx` 与 `ask` 字符图表去围栏、两阶段边框闭合、弱化灰描边与提示词/Schema 强化

### 4.1 提示词与 Schema 强化
- **`src/chat/prompt.rs`**：`PROMPT_VERSION` 递增为 `"lx-20"`；强化 `### Logic chains and flow diagrams` 与 `### Layout sketches`（禁止任何 Markdown 围栏、轻量制表符严格同宽闭合、禁混用 ASCII `|`、框内避用宽窄歧义符而使用 ASCII 令牌 `[+]`/`[=]`/`[<]`/`[v]`/`[x]`/`[ ]`/`[R]`、`<= 78` 列）。
- **`src/chat/tools/schema.rs`**：同步更新 `ask` 工具说明与 `preview` 参数英文描述，与 `LX_SYSTEM_PROMPT` 保持同一口径。

### 4.2 图表围栏自动拆壳（三路扫描器单一事实来源）
- **候选语言白名单**（`diagram::is_diagram_fence_lang`）：`""`、`text`、`plaintext`、`plain`、`txt`、`ascii`、`diagram`、`box`、`wireframe`、`layout`、`flowchart`、`flow`、`art`；真实编程语言绝不拆壳。
- **正文判定与防误伤**（`diagram::is_diagram_block`）：
  - 前 4 个非空行内必须存在图表特征（与 `is_pending_diagram_fence` 前 4 非空行探测窗口一致，确保长普通裸围栏早固化且流式与全量等价）；
  - **框图块**：满足 `is_box_frame_line_relaxed`（`┌╭╔└╰╚├╠│║` 起始）的行 ≥ 2 且占非空行一半以上；
  - **流图块**：包含纯竖柱连接行（支持单柱 `│` 与并行多柱 `│   │`）、行首/竖柱后的分支箭头（`├─>`、`├───>`、`└─>`、`└───>`）或独立竖向箭头（`▼`/`▲`），**且必须出现真实流向指示**（`▼`/`▲`/`->`/`─>`），避免含 `│` 隔行的 `tree` 目录树或含 `"├─>"` 字符串字面量的代码被误拆。
- **三处调用点**：
  - `markdown_render.rs::render_blocks_stateful`：拆壳后切 `PrevBlock::Diagram` 且不递增代码块编号；裸框图连续行经 `collect_box_frame_block` 批量送 `render_box_frame_block`（对空 `│`/`║` 行仅检查紧邻下一行 `rest.first()`，杜绝流式跨行前瞻分歧）。
  - `code_block.rs::extract_code_block`：复用同一 `try_unwrap_fenced_diagram` 跳过拆壳围栏，保证 `[❐]` 序号 100% 同步。
  - `incremental.rs::safe_line_count`：候选围栏前 4 非空行探测期内暂留尾部，裸框图延伸至当前行尾时暂留尾部。

### 4.3 统一净化、两阶段边框闭合与 `ask` 缓存渲染
- **统一行净化**：`code_block::sanitize_code_line` 提升为 `pub(super)`，在 `render_unwrapped_diagram`、`render_preview_diagram`、`render_box_frame_block` 入口统一执行 **4 列制表位对齐**（`4 - col % 4`）、控制字符替换为空格与零宽字符剔除。
- **两阶段闭合与弱化灰描边**：
  1. 剥离公共左缩进、末尾 ASCII `|` 归一为 `│`/`║`、在闭合顶/底框块内补齐缺失右 `│`；
  2. **Pass 1（内嵌子框对齐）**：支持独立嵌套表格子框、左侧内框 + 右侧分栏（`│ ┌──┐ │ side │`）及并排子框按列区间对齐；
  3. **Pass 2（外框列宽对齐）**：按 `display_width` 向右延展水平边（`─`/`═`）与内容行空格至最大列宽（多列 `┬`/`┴`/`┼` 框仅延展最右列、绝不截断正文）；
  4. 框线字符着 `style::md_read_rule()`（`#7d8590`），框内正文保持 `style::text()` 且不做行内 Markdown 折叠。
- **`ask` 预览接入与缓存（`ask.rs` + `ask/render.rs`）**：
  - `AskLayout` 持有 `preview_lines: Vec<MdLine>`，在 `AskLayout::compute` 中（非确认页且存在预览时）仅调用一次 `diagram::render_preview_diagram(content)`；
  - `rows_model` 仅接收 `preview_lines.len()`，`draw_preview_line` 按 `index` O(1) 读取 `MdLine` 并按 `line.indent` 与 span 显示宽度调用 `grid.put_clipped`。

---

## 5. 模块三设计：`malformed tool arguments` 与输出截断工具级自纠

### 5.1 传输层无损归一与协议闭合延迟
1. **`ToolCallBuffer`（`src/chat/transport/tools/mod.rs`）**：
   - **精确重发去重**：`entry.arguments` 已是完整合法 JSON 对象且再次收到完全相同 `chunk` 时幂等忽略；
   - **无误伤累计快照回退**：收到更长前缀且本身为合法 JSON 对象的 `chunk` 时，记录 `pending_cumulative_snapshot` 并照常拼接（后续若有更多增量则清空候选），仅在正常闭合 `end()` 时常规拼接结果解析失败才回退返回该快照，彻底杜绝误伤合法嵌套 JSON（如 `{"filter":{"filter":true}}`）；
   - **`end_all_open` / `end_all_open_truncated`**：均校验开放项具备 `call_id` 与 `name`；`end_all_open_truncated` 保留原始片段（**绝不把空串 `""` 伪造成 `"{}"`**）并丢弃快照候选。
2. **`normalize_tool_arguments` 与 `normalize_or_defer_arguments`**：
   - 去首尾空白/BOM/NUL，空串与空围栏（```` ```json\n\n``` ````）归一 `"{}"`；
   - 剥离外层 Markdown 代码围栏、解包双重序列化 JSON 对象（`"{...}"` → `{...}`）；
   - 流式 O(1) 状态去重完全相同的串联 JSON 对象（`{...}{...}` → `{...}`，遇错/非对象/不同对象立即早退）；
   - 无法归一为 JSON 对象时记录 `tracing::warn!`（仅 `call_id`/`args_bytes`/`parse_error`，不记录原文）并原样透传 `ToolInputEnded`，不再杀流。
3. **四协议解码器统一**：
   - 正常闭合（`openai` `tool_calls`/`function_call`、`anthropic` `content_block_stop`、`responses` `arguments.done`/`output_item.done`、`google` `functionCall`）均走 `normalize_or_defer_arguments`；
   - 输出上限截断（`openai` `finish_reason="length"`、`anthropic` `stop_reason="max_tokens"`、`responses` `response.incomplete`）在 `self.calls.has_calls()` 时统一闭合剩余开放项并输出 `ResponseFinished { stop: ModelStepStop::TruncatedToolCalls }`；无工具调用时仍走 `Final`；意外 EOF 断流仍报 `TOOL_INPUT_TRUNCATED_CODE`。

### 5.2 Agent Loop 零 IO 自纠、状态与视图一致性
1. **`src/chat/agent_loop/ready_calls.rs` & `mod.rs`**：
   - `ready_calls(deltas, truncated)`：当 `truncated == true` 或参数无法归一为 JSON 对象时，生成 `StepCall { call: ReadyToolCall { arguments_json: "{}" }, malformed_error: Some(concise_english_msg) }`（`can_parallel() == false`）；
   - 执行顺序：先检查子 agent 深度上限与 `call_allowed`（幻觉/禁用工具直接返回 `UNAVAILABLE_CODE`），再检查 `malformed_error`；命中后绕过 `ToolExecutor` 直接走 `BeginTool -> FinishTool(Executed(ToolFailure(InvalidArguments)))`；
   - 防坑闭环：落库与回放恒为安全 `"{}"`（防历史毒化）、仅回传简洁英文错因或截断提示（不回显坏串）、`steer` 注入清零计数器、连续 `MAX_CONSECUTIVE_MALFORMED_TOOL_STEPS = 3` 步全畸形/截断熔断终止本轮。
2. **状态与历史视图一致（`steps.rs` / `stream.rs` / `view.rs` / `subagent/tools.rs`）**：
   - `ToolCallView::accept_arguments` 强制要求 JSON 根为对象，非法时立即归一 `"{}"` 再返回 `false`；
   - `stream.rs::finish_response` 对 `TruncatedToolCalls` 保持流式消息开放；`settle_tool_result` 对早停占位（`Failed` 且 `result_json.is_none()`）支持 `Failed` 详因回填与 `Cancelled` 取消覆写；
   - `view::tool_view_of` 对 `Failed` 且 `result_json` 为 `{"tool":"error",...}` 的 `Subagent`/`WebSearch` 卡片跳过参数兜底树，保证实时与 `/resume` 渲染 1:1 一致；
   - `finish_child_tool` 向影子 `handle.chat.settle_tool_result` 回填真实 `summary`/`result_json`/`error`。

---

## 6. 验收标准

- **自动校验**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、行数红线（生产 ≤ 1000 / 测试 ≤ 1500）、受影响模块与全量 `cargo test` 通过。
- **人工实机验收（`cargo run`）**：
  1. Active 与 History 工作区列表中 git worktree 的 `├─` / `└─` 始终暗灰（悬停仅叠底色），仅右侧标题变青/变红/变灰。
  2. 打开历史会话 `sess-18ead8f4dab974f8-0`，确认布局草图无代码块外框、外框与内嵌子框闭合对齐、边框呈弱化灰。
  3. 触发带字符布局草图 `preview` 的 `ask` 交互，确认围栏自动拆壳、边框闭合对齐且弱化灰描边、滚动流畅无卡顿。
  4. 遇到兼容网关参数重发、畸形 JSON 或输出上限截断工具调用时，单条工具卡片显示失败错因且模型可在下一步自动纠正，不再整轮崩溃。

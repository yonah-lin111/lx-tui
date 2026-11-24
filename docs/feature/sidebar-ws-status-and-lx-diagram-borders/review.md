# 代码与文档审查报告：`feat/sidebar-ws-status-and-lx-diagram-borders`

> 审查基准：`dev...HEAD`（提交 `932bb2d4`，38 个变更文件，+3518 / -538）
> 审查方法：结合 `codegraph` / `codebase-memory-mcp` 知识图谱与 3 路并行对抗审查（Transport/AgentLoop/Stream、Markdown/Diagram/Ask/Prompt、LeftPanel/Standards/Docs）。
> 排序规则：按影响严重程度从 **P0 → P3** 严格排序；修复完成后在各条目补充修复提交与验证状态。

---

## 问题总览（按 P0–P3 排序）

| 编号 | 级别 | 域 | 关键点摘要 | 状态 |
|---|---|---|---|---|
| **P0-1** | **P0** | Transport | `ToolCallBuffer::push_delta` 流中途累计前缀覆盖误伤合法嵌套 JSON 参数 | ✅ 已修复（`da425e1`） |
| **P0-2** | **P0** | Transport / AgentLoop | `openai` `finish_reason="length"` 将空/截断调用补成 `{}` 并照常发 `ToolCalls`；`anthropic` `max_tokens` 与 `responses` `response.incomplete` 在有工具调用时发 `Final`/杀流 | ✅ 已修复（`da425e1`） |
| **P1-1** | **P1** | Markdown / Incremental | 裸框图含空左边框 `│`/`║` 时跨行前瞻导致流式增量与全量渲染永久分歧 | ✅ 已修复（`aef10a5`） |
| **P1-2** | **P1** | Ask UI / 行数红线 | `ask.rs` 绘制阶段逐行全量重跑 `render_preview_diagram`（`O(H * N)`/帧）且 `ask.rs`（978 行）逼近 1000 行上限 | ✅ 已修复（`aef10a5`） |
| **P1-3** | **P1** | Feature Docs | `design.md` 与 `task.md` 仍将已撤销的 WS Agent 状态作为现役方案/已完成项，且 §8.3 遗漏关键实现与语义偏差 | ✅ 已修复（`d0b624b1`） |
| **P2-1** | **P2** | Chat State / View | 畸形参数在取消、`accept_arguments` 非对象 JSON、`/resume` 重载 `wait_agent`/`list_agents`/`web_search` 时出现实时/落库状态分裂 | ✅ 已修复（`da425e1`） |
| **P2-2** | **P2** | Diagram | `is_diagram_block` 误拆带 `│` 隔行的 `tree` 目录树与含 `"├─>"` 字面量代码，同时漏判并行竖柱 `│  │` 与加长分支箭头 `├───>` | ✅ 已修复（`aef10a5`） |
| **P2-3** | **P2** | Diagram / Sanitize | 聊天区拆壳图表与裸框图缺失 `\t` 制表位展开与控制字符净化；`expand_preview_tabs` 为固定 4 空格而非 4 列制表位 | ✅ 已修复（`aef10a5`） |
| **P2-4** | **P2** | Diagram 结构 | Pass 1 内嵌子框对齐跳过左侧子框/并排子框；CommonMark `can_start_indented_code` 误放 `diagram/mod.rs` | ✅ 已修复（`aef10a5`） |
| **P3-1** | **P3** | Transport 细节 | `normalize_tool_arguments` 串联去重先 `collect::<Vec<_>>()`（非 O(1) 早退）且空围栏 ```` ```json\n\n``` ```` 未归一 `{}`；`end_all_open` 未检 `name.is_none()` | ✅ 已修复（`da425e1`） |
| **P3-2** | **P3** | AgentLoop / Subagent | `malformed_error` 先于 `call_allowed` 判定（幻觉工具多绕一步）；`steer` 未重置 `consecutive_malformed_steps`；`finish_child_tool` 未回填影子 `handle.chat` | ✅ 已修复（`da425e1`） |
| **P3-3** | **P3** | 卫生与提示词 | `UnwrappedFence::closed` 为死字段；`diagram/mod.rs:148` 注释不实；`prompt.rs` 示例含宽窄歧义符 `≡`/`◀` 与前句自相矛盾 | ✅ 已修复（`aef10a5`） |

---

## 详细发现与根因分析

### P0-1：`ToolCallBuffer::push_delta` 流中途累计前缀覆盖误伤合法嵌套 JSON 参数
- **位置**：`src/chat/transport/tools/mod.rs:404-419`
- **关键点**：当外层键名与内层对象前缀相同（如 `{"filter":{"filter":true}}`、`{"data":{"data":1}}`、`{"input":{"input":"x"}}`）且流分片恰好切在 Chunk 1 = `{"filter":`、Chunk 2 = `{"filter":true}`、Chunk 3 = `}` 时，Chunk 2 满足 `chunk.starts_with(&entry.arguments)` 且自身是合法 JSON 对象，导致 `entry.arguments` 被覆盖成 `{"filter":true}`，再拼 Chunk 3 变成畸形 `{"filter":true}}`。
- **错误原因**：在流尚未闭合时凭 `starts_with` 猜测网关“累计快照重发”并原地丢弃已有缓冲，忽略了合法嵌套 JSON 对象天然可能与未闭合外层前缀完全重合。
- **修复方案**：
  1. `push_delta` 中仅对**完整合法 JSON 对象之后紧跟完全相同对象**（`entry.arguments == chunk` 且自身为合法 JSON 对象）做幂等忽略（此形态在合法 JSON 中绝不可能成立）。
  2. 对“未闭合前缀 + 更长合法 JSON 对象快照”不再中途覆盖 `entry.arguments`，而是仅记录 `pending_cumulative_snapshot: Option<String>` 并照常拼接（若后续还有 Chunk 3 到达则清除该候选）；仅在闭合阶段常规拼接结果**解析失败**时，才回退使用该最终累计快照。合法嵌套 JSON 100% 零误伤，同时完整保留兼容网关末帧累计快照重发恢复能力。

---

### P0-2：超长输出截断（`length` / `max_tokens` / `response.incomplete`）在工具调用阶段语义错误且三协议不统一
- **位置**：
  - `src/chat/events.rs:91-100`
  - `src/chat/transport/tools/mod.rs:464-506`
  - `src/chat/transport/openai/mod.rs:522-532`
  - `src/chat/transport/anthropic/mod.rs:833-848`
  - `src/chat/transport/responses/mod.rs:413-427`
  - `src/chat/agent_loop/{mod.rs,ready_calls.rs}`
  - `src/app/state/lx/chat/stream.rs:367-390`
- **关键点**：
  1. `openai/mod.rs` 在 `finish_reason == "length"` 时直接调用 `end_all_open()` 并发射 `ModelStepStop::ToolCalls`。当某调用尚未吐出任何参数（`arguments == ""`）时，`end()` 会伪造 `"{}"`，导致 `curr_time`、`list_agents`、`wait_agent` 或零参/全可选参 MCP 工具在**响应被 `max_output_tokens` 截断**的情况下被真实执行；且即使参数为半截 JSON，模型也只看到普通 JSON 语法错而非“输出超长被截断，请拆分或缩短参数”。
  2. `anthropic/mod.rs` 收到 `stop_reason == "max_tokens"`、`responses/mod.rs` 收到 `response.incomplete` 时，若已有已闭合工具调用，仍发出 `ModelStepStop::Final`（进入 `agent_loop` 触发 `UNEXPECTED_STOP_CODE` 杀轮）；`responses` 有未闭合调用时直接 `protocol_error` 杀流，与 OpenAI 行为割裂。
- **错误原因**：`ModelStepStop` 缺少“工具调用被输出上限截断”的独立语义，传输层被迫复用 `ToolCalls` 或 `Final`，且 `ToolCallBuffer::end()` 对空串无条件补 `"{}"`。
- **修复方案**：
  1. 在 `ModelStepStop` 新增 `TruncatedToolCalls` 变体；`stream.rs::finish_response` 与 `ToolCalls` 同口径保持流式消息开放等待结算。
  2. `ToolCallBuffer` 新增 `end_all_open_truncated()`：校验 `call_id` 与 `name` 存在，但**绝不把空参数伪造成 `"{}"`**，原样透传已收片段。
  3. 三协议统一：`openai`（`"length"`）、`anthropic`（`"max_tokens"`）、`responses`（`"response.incomplete"`）在 `self.calls.has_calls()` 时均闭合剩余开放调用并发射 `ModelStepStop::TruncatedToolCalls`（无工具调用时仍走原 `Final`）。
  4. `agent_loop` / `ready_calls` 收到 `ModelStepStop::TruncatedToolCalls` 时，将该步所有调用统一落 `arguments_json = "{}"` 与明确英文截断错因（`"Tool call `<name>` was truncated because the response hit the output token limit. Split or shorten the tool arguments and resend a valid JSON object."`），**零 IO 结算为 `Failed`**，绝不进入 `ToolExecutor`，并计入 3 步连续异常熔断。

---

### P1-1：裸框图含空左边框 `│`/`║` 时流式增量与全量渲染永久分歧
- **位置**：`src/ui/markdown_render/diagram/mod.rs:267-327`、`src/ui/markdown_render/incremental.rs:240-252`
- **关键点**：输入 `"┌──────┐\n│\nplain\n└──────┘\n"` 逐字节流式渲染时，增量输出与全量 `render_wrapped_code_blocks` 永久不一致（增量提前固化普通段落且不补右侧 `│`，全量把 `"│"` 拉入框图并补右边框和块间空行）。
- **错误原因**：`is_open_box_content_line` 对仅有 `"│"`/`"║"` 的行使用 `rest.iter().take_while(|next| !next.trim().is_empty()).any(is_box_frame_line_relaxed)` 跨越任意普通文本行向后看，在流式阶段尚未收到后续 `"└──────┘"` 时返回 `false`，导致 `safe_line_count` 提前固化。
- **修复方案**：
  1. 收窄 `is_open_box_content_line` 对空竖线行（`"│"`/`"║"`）的前瞻：只检查**紧邻下一行**（`rest.first()`），仅当紧邻下一行本身属于框线或同框内容行时归入框块，不再跨普通文本行前瞻。
  2. 在 `incremental.rs:240-252` 中，当 `collect_box_frame_block` 退出时若末行之后尚未出现空行且块内框深 `depth > 0`，继续暂留活跃尾部直至闭合或遇到空行，保证逐字节流式与全量 100% 等价。

---

### P1-2：`ask.rs` 绘制阶段逐行重复解析 `render_preview_diagram` 且逼近 1000 行红线
- **位置**：`src/ui/main_content/lx/ask.rs:641-660, 782-789, 862-871`（当前 978 / 1000 行）
- **关键点**：每帧渲染 `H` 行预览时，`draw_preview_line` 逐行调用 `diagram::render_preview_diagram(content)`，叠加 `rows_model` 与 `place_rows` 二次排版，单帧重绘最多执行 `H + 3` 次完整图表解析与两阶段对齐（最坏 ~28 次/帧）；同时 `ask.rs` 仅剩 22 行即突破 1000 行生产文件上限。
- **错误原因**：预览解析结果未在布局计算期缓存，且布局与绘制代码长期集中在单一 `ask.rs` 文件中。
- **修复方案**：
  1. 在 `AskLayout` 缓存 `preview_lines: Vec<MdLine>`，`AskLayout::compute` 中对当前选项预览**仅调用一次** `diagram::render_preview_diagram(content)`，同时供 `rows_model` 取 `.len()` 与 `draw_preview_line` 按 `index` `O(1)` 渲染。
  2. 若改动后 `ask.rs` 仍超过 950 行，按职责拆出子模块（如 `src/ui/main_content/lx/ask/layout.rs` 或 `render.rs`）将生产文件稳控在 ~500–700 行。

---

### P1-3：`design.md` 与 `task.md` 严重落后于最终代码实现
- **位置**：`docs/feature/sidebar-ws-status-and-lx-diagram-borders/{design.md, task.md}`
- **关键点**：
  1. `design.md` 标题、第 3 行横幅（“仅文档定稿，待用户审核确认后方可实施代码变更”）、§0–§3、D3–D6/D8、§6.2 测试矩阵、§7 验收第 1 条仍把 Phase 5 已彻底删除的“侧栏 WS Agent 状态标识”当现役设计；
  2. `design.md` §8.3 遗漏了实际产物 `src/chat/agent_loop/ready_calls.rs`、`normalize_or_defer_arguments`、`src/chat/agent_loop/tests/malformed_args.rs`，且未登记 `src/app/state.rs` 保留的 `workspace_for_pane` 去重；D2 白名单漏写 `plain`、§5.2 `box_lines` 描述与代码不符；
  3. `task.md` 中已撤销的 Phase 1–2 仍标 `[x]`、4.1 仍声称规范文档含 WS 四态、残留“Subagent 执行编排”过程段、7.2 缺实际新增文件路径。
- **错误原因**：Phase 5–7 仅在文档末尾追加段落，未同步整理历史章节状态与新增产物路径。
- **修复方案**：全面回写 `design.md` 与 `task.md`（同步本次 Review P0–P3 修复），明确标记 Phase 1–2 为“已于 Phase 5 撤销（历史归档）”，更新架构全景、行数表、测试矩阵、人工验收清单与 `ModelStepStop::TruncatedToolCalls` 等最终实现细节。

---

### P2-1：畸形参数在取消、非对象 JSON 与 `/resume` 重载下存在实时/DB 状态分裂
- **位置**：
  - `src/app/state/lx/chat/steps.rs:571-597`
  - `src/app/state/lx/chat/stream.rs:210-213, 317-333`
  - `src/app/update/chat/view.rs:125-148`
- **关键点**：
  1. `end_tool_input` 判畸形后把原始坏串留在内存 `call.arguments_json` 并提前标 `Failed`；若用户在 `settle_tool_result` 前按 `Esc` 取消，`settle_tool_result(..., Cancelled, ...)` 被 `early_parse_placeholder` 拒收，导致实时 UI 永久停在红色 `Failed` 且残存坏串，而 DB 与 `/resume` 为 `Cancelled` + `{}`。
  2. `ToolCallView::accept_arguments` 仅检查 `serde_json::from_str::<Value>().is_ok()`，未检查 `is_object()`，导致 `[1,2,3]` / `null` / `42` 在 UI 上先闪烁 `Pending -> Running` 再回退 `Failed`。
  3. `/resume` 重载 `view::tool_view_of` 对落库为 `arguments_json = "{}"` 且 `result_json = {"tool":"error",...}` 的 `wait_agent` / `list_agents` / `web_search` 畸形调用，回退到 `from_arguments("{}")` 生成虚假默认详情树，与实时失败卡片不一致。
- **错误原因**：状态层 `accept_arguments` 与传输层 `normalize_tool_arguments` 对象约束未对齐；早停占位未覆盖取消转移；历史视图构建未过滤 `tool == "error"` 错误结果体。
- **修复方案**：
  1. `ToolCallView::accept_arguments` 统一要求 JSON 根必须为对象（`is_object()`），不合法时立即将 `self.arguments_json = "{}".to_string()` 再返回 `false`。
  2. `stream.rs::settle_tool_result` 中，当 `call.status == ToolStatus::Failed && call.result_json.is_none()` 时，同时允许 `ToolStatus::Cancelled` 覆写（清空 `error`/`summary`）与 `ToolStatus::Failed` 回填详因。
  3. `view::tool_view_of` 在检测到 `result_json` 为错误结果体（`tool == "error"`）且 `status == ToolStatus::Failed` 时，跳过 `SubagentDetailView` / `WebSearchDetailView` 的参数兜底构造，保证实时与 `/resume` 渲染 1:1 一致。

---

### P2-2：`is_diagram_block` 存在目录树/代码字面量误判与多分支流图漏判
- **位置**：`src/ui/markdown_render/diagram/mod.rs:105-191`
- **关键点**：
  1. **误判（False Positive）**：含 `│` 隔行的 `tree` 目录树（如 `project/\n├─ src/\n│\n└─ Cargo.toml`）和含 `"├─>"` / `"└─>"` 字符串字面量的无语言代码块（如 `fn is_branch(s: &str) -> bool { s.contains("├─>") }`）被误拆壳丢失 `[❐]` 复制按钮。
  2. **漏判（False Negative）**：并行双竖柱流图（`  │          │`）与加长分支箭头（`  ├───>` / `  └───>`）无法命中 `is_flow_connector_line`。
- **错误原因**：`is_flow_connector_line` 对 `"│"` 未要求上下文存在明确流向符，对 `"├─>"`/`"└─>"` 使用全局 `.contains()` 而非行首连接符匹配，且硬编码单柱/单横线。
- **修复方案**：
  1. 收紧分支箭头判定：跳过前导空白与 `│`/`║` 后，必须以 `├─` / `└─` 开头且后续仅由 `─` 延伸至 `>`（如 `├─>`、`├───>`、`└─>`、`└───>`），杜绝代码字符串字面量误触发。
  2. 支持由多个 `│`/`║` 与空白组成的并行竖柱行；当仅靠竖柱触发 `is_flow_block` 时，要求块内同时出现真实流向指示（`▼`、`▲`、`->`、`─>`），避免 `tree` 隔行误拆。

---

### P2-3：聊天区拆壳图表与裸框图缺少 `\t` 制表位展开与控制字符净化
- **位置**：`src/ui/markdown_render/diagram/mod.rs:330-447, 578-605`、`src/ui/markdown_render/code_block.rs:154-184`
- **关键点**：
  1. 模型输出含 `\t`、`\r`、`\x1b` 或零宽字符的框图/拆壳图表到聊天区时，`diagram` 路径未调用净化逻辑：`char_width('\t')` 被按 1 列估算导致对齐错乱，原生控制字符还会穿透到 `Grid` 单元格。
  2. `expand_preview_tabs` 将 `\t` 固定替换为 4 个空格，而非按 4 列制表位（`4 - col % 4`）对齐，与 `code_block::sanitize_code_line` 口径不一致。
- **错误原因**：`diagram` 重构时只给 `render_preview_diagram` 写了简单 `expand_preview_tabs`，未复用 `code_block::sanitize_code_line`。
- **修复方案**：将 `code_block::sanitize_code_line` 提升为 `pub(super)` 并在 `diagram` 的 `render_unwrapped_diagram`、`render_box_frame_block`、`render_preview_diagram` 入口统一调用（零拷贝快路径 + 4 列制表位对齐 + 控制字符/零宽字符净化），删除冗余的 `expand_preview_tabs`。

---

### P2-4：Pass 1 内嵌子框对齐跳过左侧/并排子框 & `can_start_indented_code` 模块归属不当
- **位置**：`src/ui/markdown_render/diagram/mod.rs:254-257, 682-731`
- **关键点**：
  1. `find_single_inner_top_col` 要求内嵌子框从 `'┌'`/`'╭'`/`'╔'` 一直延伸到 `interior` 尾部仅有一个闭合角，导致“左侧内框 + 右侧分栏”（`│ ┌───┐ │ side │`）或“并排两个内框”（`│ ┌───┐  ┌───┐ │`）的左侧内框被跳过。
  2. `can_start_indented_code` 属于 CommonMark §4.4 段落打断规则，与 `diagram` 职责无关。
- **错误原因**：Pass 1 初始实现只考虑了整行唯一的嵌套表格子框；共享 helper 临时放进了 `diagram/mod.rs`。
- **修复方案**：
  1. 将 `can_start_indented_code` 移回 `src/ui/markdown_render/code_block.rs`（与 `fence_ticks` / 缩进代码规则归属一致）。
  2. 改进 `align_nested_inner_boxes`：扫描 `interior` 中首个匹配闭合角（`┌..┐` / `╭..╮` / `╔..╗`）并支持其后跟随其他文本/并排框的列区间切片对齐，同时在注释中写明多列表格 `┬`/`┴`/`┼` 仅延展最右列的边界。

---

### P3-1：`normalize_tool_arguments` 流式 O(1) 去重、空围栏处理与 `end_all_open` 校验补齐
- **位置**：`src/chat/transport/tools/mod.rs:496-506, 537-607`
- **关键点**：
  1. `Deserializer::from_str(candidate).into_iter::<Value>().collect::<Vec<_>>()` 在极端输入（如 `"{}".repeat(500_000)`）下会先分配巨量 `Vec<Value>`；改用流式迭代与首对象比对可在遇到首个不匹配或非对象时 O(1) 早退。
  2. 剥离围栏后若为空（如 ```` ```json\n\n``` ````）当前报错 EOF，应与裸空串一致归一为 `"{}"`。
  3. `ToolCallBuffer::end_all_open` 仅校验 `call_id.is_none()`，未同步校验 `name.is_none()`。
- **修复方案**：流式早退遍历、围栏内空白归一 `"{}"`、`end_all_open` / `end_all_open_truncated` 均校验 `call_id.is_none() || name.is_none()`。

---

### P3-2：`agent_loop` 校验顺序、`steer` 计数重置与 `finish_child_tool` 影子状态回填
- **位置**：`src/chat/agent_loop/mod.rs:419-423, 615-640`、`src/event/chat/subagent/tools.rs:175-180`
- **关键点**：
  1. 幻觉工具名同时携带畸形 JSON 时，当前先命中 `malformed_error` 让模型重发合法 JSON，再在下一步报 `UNAVAILABLE_CODE`；应先校验 `call_allowed`，不可用工具直接报 `UNAVAILABLE_CODE`。
  2. 用户发送 `steer` 切入新指令时未重置 `consecutive_malformed_steps = 0`，可能沿用旧指令累计次数提前熔断。
  3. `finish_child_tool` 传 `None, None` 给 `handle.chat.settle_tool_result`，导致影子状态未回填 `result_json` 与详因。
- **修复方案**：调整 `call_allowed` 先于 `malformed_error`、`steer` 注入时清零 `consecutive_malformed_steps`、`finish_child_tool` 传入真实 `result_json` 与 `error`。

---

### P3-3：代码卫生与提示词细节修正
- **位置**：`src/ui/markdown_render/diagram/mod.rs:24, 148`、`src/chat/prompt.rs:129-132`
- **关键点**：
  1. `UnwrappedFence::closed` 从未被读取，删除死字段；
  2. `diagram/mod.rs:148` 注释称“前 4 行窗口与 `is_pending_diagram_fence` 判定口径 100% 一致”不准确（后者全扫描），同步修正注释说明（或统一前 4 非空行判定）；
  3. `prompt.rs:129-132` 刚要求禁止宽窄歧义符号，下一行示例仍使用 `≡`（U+2261）与 `◀`（U+25C0），改为纯 ASCII 令牌 `[=]` 与 `[<]` 消除自相矛盾。

---

## 修复执行计划（3 路并行 Subagent）

1. **Stream A（`complex-task`）**：修复 **P0-1、P0-2、P2-1、P3-1、P3-2**（Transport + AgentLoop + Stream/View/Subagent + 全部回归测试，同时拆分/保持 `openai/tests.rs` 与 `agent_loop/tests.rs` 整洁 ≤ 1500 行）。
2. **Stream B（`complex-task`）**：修复 **P1-1、P1-2、P2-2、P2-3、P2-4、P3-3**（Diagram + Incremental + CodeBlock + AskLayout 缓存与行数控制 + Prompt 示例 + 全部回归测试）。
3. **主 Agent 收口（Stream C）**：完成 **P1-3**（全面回写 `design.md`、`task.md`、`review.md` 状态与 `docs/standards/tui-design-requirements.md`）、按任务分批提交、执行行数红线 / `cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` 全量校验。

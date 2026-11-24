# lx 消息列表工具调用折叠摘要（Claude Code 风格）：设计

> 状态：**已完成实现与自动化验证，待用户确认是否合并入 `dev`**（分支 `feat/lx-tool-summary-collapse` @ `.worktrees/lx-tool-summary-collapse`）。
> 日期：2026-11-24。
> 目标模块：`src/ui/main_content/lx/history/`、`src/app/state/lx/chat*`、`src/app/update/chat/`、`src/ui/text/agent.rs`。
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/lx-message-block-display.md`。
> 数据库变更：**无**（纯展示层派生状态，不修改 schema，不递增 `SCHEMA_VERSION`）。

---

## 1. 背景与目标

### 1.1 现状痛点

当前 `lx-tui` 的消息列表在 `src/ui/main_content/lx/history/snapshot/steps.rs` 中仅实现了「连续**完全同名**工具」的标题上提合并（`■ Run command · N calls`），存在三个导致工具调用铺满屏幕的问题：

1. **展开体仍占大量行数**：哪怕合并为同名组，每个 `Run command` / `Search` / `Web search` / `MCP` / `Read` 仍展开 2～8 行树体（命令行、输出预览、路径、身份行、组内分隔行 `  │`）。
2. **思考块与异种工具高频打断**：模型常见的工作流是 `Thought → exec_command → Thought → exec_command → read → search → mcp`。由于中间夹着 `Thought` 且工具名不断切换，几乎无法合并，整屏被过程步骤占满。
3. **正文与关键改动被淹没**：用户的核心关注点是助手正文回答、`edit`/`write` 代码改动、`ask` 交互、`update_plan` 计划和子 agent 委派，而探索与命令执行的中间噪音将它们挤出视口。

### 1.2 参考标杆（Claude Code 折叠纳入逻辑）

综合联网核查 Claude Code（2026 年 CLI v2.1+）的折叠摘要设计与用户提供的参考截图，核心逻辑如下：

| 维度 | Claude Code 行为 | 本次 `lx-tui` 对齐方案 |
| --- | --- | --- |
| 纳入折叠的步骤 | 连续的探索/执行工具（`Read` / `Grep` / `Glob` / `WebSearch` / `Bash` / `MCP`）以及夹在中间的已收起 `Thought` | 对齐：纳入 `read` / `search` / `web_search` / `curr_time` / `exec_command` / `write_stdin` / MCP（含 resources 桥接）/ 未知工具 + 紧邻工具的未展开 `Thought` |
| 保持展开的步骤 | 助手正文、`Write` / `Edit`（代码改动直接看 diff）、`AskUserQuestion` | 对齐：正文、`edit` / `write`、`ask`、`update_plan`、全部子 agent 控制工具保持展开并打断分组 |
| 触发门槛 | 满 1 次可折叠工具调用即折叠（如 `Ran 1 shell command`） | 对齐：组内至少含 1 次可折叠工具即折叠；纯单独 `Thought` 保持原样 |
| 运行中展示 | 实时折叠为进行时摘要（`Reading…` / `Running…`），结束后切为过去时（`Read` / `Ran`） | 对齐：运行中即显示 1 行进行时摘要 + `…`，避免每条工具完成时视口剧烈跳动 |
| 失败/中断处理 | 不允许失败/中断命令伪装成成功，摘要尾部显式标注 `· N failed` 等异常状态 | 对齐：保留在折叠组内，行尾以红/黄语义色追加 `· N failed` / `· N interrupted`（取消追加 `· N cancelled`） |
| 视觉风格 | 无方块/圆点、顶格左对齐、压暗灰字单行（如 `Called codebase-memory-mcp, ran 1 shell command`） | 对齐（用户确认 **Option I**）：不画方块/圆点，改用 2 列压暗左槽位前缀（与 `● ` / `■ ` 对齐）：折叠态 `» `（`U+00BB` + 空格）、展开态 `▾ `（`U+25BE` + 空格），整句压暗单行 |
| 展开与收起 | `Ctrl+O` 全局展开（带鼠标 UI 支持单组点击） | 适配 `lx-tui`：仅鼠标逐组点击展开/收起（不动现有 `Ctrl+O`），展开后直接复用 `lx-tui` 现有卡片与同名合并组 |

---

## 2. 已确认的产品决策（Grill Me 收口）

以下 8 项边界决策均已由用户逐项确认：

| # | 决策项 | 已确认行为 |
| --- | --- | --- |
| Q1 | 纳入与排除范围 | **纳入**：`read` / `search` / `web_search` / `curr_time` / `exec_command` / `write_stdin` / MCP（含 resources 桥接）/ 未知工具 + 紧邻工具的未手动展开 `Thought`。<br>**保持展开并打断分组**：助手正文、`edit` / `write`、`ask`、`update_plan`、全部子 agent 工具（`spawn_agent` / `send_input` / `interrupt_agent` / `resume_agent` / `wait_agent` / `close_agent` / `list_agents` / `cancel_agent_input`）。 |
| Q2 | 触发门槛 | 满 **1 次**可折叠工具调用即触发折叠；前后无工具的独立 `Thought` 保持原有 `● Thought · 320ms`。 |
| Q3 | 运行中展示 | **运行中即折叠**为进行时单行摘要 + `…`（如 `Running 1 shell command…`），全部完成后自动切换为过去时（`Ran 1 shell command`）；运行期间点击可随时展开查看卡片或打开后台任务页。 |
| Q4 | 失败/中断处理 | 留在折叠组内，行尾按语义色标注异常计数：`· N failed`（红 `style::agent_fail()`）、`· N interrupted`（黄 `style::agent_warn()`）、`· N cancelled`（次要 `style::muted()`），绝不伪装成正常完成；点击展开可看完整报错卡片。 |
| Q5 | 展开形态与收起 | 点击折叠摘要行原地展开：顶部保留 1 行可点击摘要头（用于再次点击收起），下方直接复用 `lx-tui` 现有步骤渲染（`● Thought`、单工具卡、连续同名工具的 `■ Verb · N calls` 合并组），内部各卡片原有点击展开/折叠、后台任务跳转等交互完全保留。 |
| Q6 | 全局快捷键 | **仅支持鼠标逐组点击展开/收起**；现有 `Ctrl+O`（切换当前选中卡片/Compact 详情或打开任务面板）保持原样，不做改动。 |
| Q7 | 视觉样式 | **Option I（用户已确认，与 `● ` / `■ ` 2 列左槽位对齐）**：<br>- **折叠态**：行首固定 `» `（`U+00BB` + 空格，2 显示列，`style::muted()`），无方块/圆点，正文 `style::muted()` 压暗单行（异常后缀带语义色）。<br>- **展开态顶行**：行首切换为 `▾ `（`U+25BE` + 空格，2 显示列，`style::muted()`），无方块无底色。点击命中严格遵循「仅命中实际文字列（含 2 列前缀），不命中行尾空白」。 |
| Q8 | 适用视图与持久化 | **主对话 + Subagent 详情页 + BTW 面板**三处统一生效；展开状态仅存内存（不落库、不改 `SCHEMA_VERSION`），切会话与 `/resume` 后默认全部折叠。 |

---

## 3. 步骤分类与分组扫描算法

### 3.1 完整步骤分类表

`lx-tui` 当前 `AssistantStepView` 的全部步骤分类如下：

| 步骤 / 工具名 | 分类 | 摘要归类槽位（`SummaryBucket`） | 说明 |
| --- | --- | --- | --- |
| `PartKind::Text` | 永不折叠（打断） | — | 助手正文或用户正文，天然切分过程段 |
| `PartKind::Reasoning` | 条件纳入 | `Thought` | 若未手动展开（或所属摘要组已展开），且与至少 1 个可折叠工具相邻，则吸收进该组；独立存在时不折叠 |
| `read` | 纳入折叠 | `Read` | 归入 `read N file(s)` / `reading N file(s)` |
| `search` | 纳入折叠 | `Search` | 归入 `searched for N pattern(s)` / `searching for N pattern(s)` |
| `web_search` | 纳入折叠 | `WebSearch` | 归入 `searched the web` / `searched the web N times` / `searching the web` |
| `exec_command` | 纳入折叠 | `Shell` | 归入 `ran N shell command(s)` / `running N shell command(s)` |
| `write_stdin` | 纳入折叠 | `Shell` | 与 `exec_command` 同属 shell 进程交互，归入 `Shell` 计数（展开后仍按原 `Send input` / `Read command output` / `Stop command` 显示） |
| `mcp__*` / `list_resources` / `list_resource_templates` / `read_resource` | 纳入折叠 | `Mcp(server)` | 按 server 名保序聚合：`called <server>` / `called <server> N times` |
| `curr_time` | 纳入折叠 | `Other("checked time")` | 归入 `checked time` / `checked time N times` |
| 未知工具 | 纳入折叠 | `Tool(name)` | 按原工具名保序聚合：`called <name>` / `called <name> N times` |
| `edit` | 保持展开（打断） | — | 代码差异需直接审阅 |
| `write` | 保持展开（打断） | — | 新建/覆写文件需直接审阅 |
| `ask` | 保持展开（打断） | — | 阻塞式用户问答 |
| `update_plan` | 保持展开（打断） | — | 任务计划进度需直接可见 |
| `spawn_agent` / `send_input` / `interrupt_agent` / `resume_agent` / `wait_agent` / `close_agent` / `list_agents` / `cancel_agent_input` | 保持展开（打断） | — | 子 agent 编排状态与跳转链接需直接可见 |

> 注：用户消息（`message.role == "user"`）不参与摘要折叠（其 `steps` 仅含用户 `Text`）。

### 3.2 关键边界：稳定组标识与 `Thought` 展开态的防跳变规则

这里存在两个必须在设计阶段封死的边界坑：

#### 坑 1：流式追加或内部 `Thought` 展开导致组键漂移
- 如果用 `first_step`（数组下标）做展开状态键：当 `steps[0]` 是手动展开的 `Thought`、随后又收起，或前导 `Thought` 进出组时，`first_step` 会在 `0` 与 `1` 之间跳动，导致用户已展开的组突然自己合上。
- **解法**：每个摘要组必定包含至少 1 个可折叠工具（Decision Q2）。因此**组稳定身份统一取组内第一个可折叠工具的 `call_id`**，并复用 `LxChat::detail_expanded`（与 `report:{agent_id}`、`recap`、`shell` 完全同款）：

```rust
/// 摘要组在 `LxChat::detail_expanded` 中的槽位前缀。
pub const SUMMARY_SLOT_PREFIX: &str = "summary:";

pub fn summary_slot(first_tool_call_id: &str) -> String {
    format!("{SUMMARY_SLOT_PREFIX}{first_tool_call_id}")
}
```

- 收益：
  1. `first_tool_call_id` 在整条消息生命周期内不可变（流式尾部追加工具、重进会话、前导 `Thought` 展开/收起都不会改变它）；
  2. 无需向 `LxChat` 新增字段（当前 `src/app/state/lx/chat.rs` 已达 996 行，距 1000 行上限仅差 4 行）；
  3. `reset_session_view()`、`session.rs` 与 `rewind.rs` 已清空 `detail_expanded`，自动零泄漏重置；
  4. 主聊天、Subagent 详情页（`run.chat`）、BTW 线程（`thread.chat`）天然隔离且共用同一存储。

#### 坑 2：用户在展开的摘要组内点击展开了某个 `Thought`，再点击顶行 `▾` 收起整组
- 场景 A（组未展开，前导 `Thought` 原本就是独立的且被用户先手动展开）：
  - 当 `Thought(0)` 是独立思考块时用户点开阅读它（`reasoning_expanded(msg, 0) == true`），随后模型发起 `exec_command(1)`。
  - 此时 `summary:<call_1>` 处于**未展开**态，而 `Thought(0)` 是用户主动展开阅读中的。按照 Q1，未手动展开的 `Thought` 才被吸收——因此 `Thought(0)` 留在组外继续展示，下面紧跟 `» Running 1 shell command…`，不粗暴夺走用户正在读的思考文本。
- 场景 B（组已展开，用户在组内点开 `Thought(0)`，随后点击 `▾` 顶行收起整组）：
  - 当摘要组本身已展开（`summary_expanded == true`）时，扫描器应把组内所有相邻 `Thought`（无论其是否已点开）稳定保留在组内，避免点开内部 `Thought` 时把 `Thought` 突然“弹”出组外。
  - 当用户点击 `▾` 顶行将摘要组从**展开 → 收起**时，update 层同步把该组范围 `[first_step..end_step)` 内已置 `true` 的 `thinking_toggled` 条目复位为 `false`（折叠），使整组干净收起为 1 行 `» Thought for Xs, ran ...`。

#### 3.3 扫描状态机（精确定义）

在 `src/ui/main_content/lx/history/tool_summary.rs` 中定义纯扫描函数 `scan_group`：

```rust
/// 一段可折叠的工具摘要组（半开区间 `[start..end)`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SummaryGroup {
    /// 组内首个步骤下标（可能是被吸收的前导 `Reasoning`，也可能是首个工具）。
    pub(crate) start: usize,
    /// 组结束下标（不含）。
    pub(crate) end: usize,
    /// 组内首个可折叠工具的 `call_id`（全局稳定的展开状态键）。
    pub(crate) anchor_call_id: String,
    /// 当前是否处于用户展开态。
    pub(crate) expanded: bool,
}
```

扫描算法（从 `cursor` 起）：

1. 若 `message.role == "user"`，直接返回 `None`。
2. **判断起点**：
   - 若 `steps[cursor]` 是可折叠工具（`is_summary_collapsible_tool(call)`）：`start = cursor`，`anchor_call_id = call.call_id`，确定 `expanded = chat.detail_is_expanded(&message.id, &summary_slot(&anchor_call_id))`。
   - 若 `steps[cursor]` 是 `PartKind::Reasoning`：
     - 先向后跳过连续的 `PartKind::Reasoning`（且若目标组未展开，跳过条件要求每条 `Reasoning` 均满足 `!chat.reasoning_expanded(message_index, idx)`；一旦遇到首个可折叠工具，检查其 `summary_slot` 是否已展开）。
     - 具体实现用两步无回溯前瞻：
       - 从 `cursor` 起收集连续 `Reasoning` 直到遇到非 `Reasoning` 的位置 `first_non_reasoning`；
       - 若 `steps.get(first_non_reasoning)` 不是可折叠工具，则这批 `Reasoning` 属于独立思考块，返回 `None`；
       - 若是可折叠工具 `first_tool`，先读 `expanded = chat.detail_is_expanded(&message.id, &summary_slot(&first_tool.call_id))`；
       - 若 `!expanded` 且 `steps[cursor]` 本身已被用户手动展开（`chat.reasoning_expanded(message_index, cursor)`），则 `steps[cursor]` 留在组外，返回 `None`（下次循环 `cursor += 1` 继续判断后面的步骤）；
       - 否则确认前导 `Reasoning` 从 `cursor` 起全部纳入（若 `!expanded`，遇手动展开的 `Reasoning` 不应出现在 `cursor..first_non_reasoning` 之间；若中间某条 `k` 手动展开，则 `cursor..k` 之前没有工具，均为独立思考块，只有 `k+1..` 会和后面的工具成组——因此只要 `cursor..first_non_reasoning` 内**存在任一**已手动展开的 `Reasoning` 且 `!expanded`，就直接返回 `None`，让 `cursor` 按原独立思考块逐条发射，直到越过那条已展开的 `Reasoning` 后，剩余未展开的 `Reasoning` 再自然与工具成组！）。
   - 其他步骤：返回 `None`。
3. **向右贪心扩张 `end`**：
   - 从 `first_tool_idx + 1` 向右扫描：
     - 遇到可折叠工具：吸收，更新 `last_tool_end = idx + 1`；
     - 遇到 `PartKind::Reasoning`：
       - 若 `expanded` 为 `true` 或 `!chat.reasoning_expanded(message_index, idx)`：暂存为待吸收（允许继续向后看）；
       - 若 `!expanded` 且该 `Reasoning` 已被手动展开：停止扩张。
     - 遇到不可折叠工具 / `PartKind::Text` / 序列结束：停止扩张。
   - **尾部 `Thought` 归属规则**：
     - 如果组末尾紧跟着一条（或多条）未展开的 `Thought`，但后面是助手正文 `Text` / `edit` / `write` / 消息结束：
       - **场景分析**：例如 `Run command → Thought(300ms) → 助手正文`，这条尾随的 `Thought` 属于「紧邻可折叠工具的思考」，还是属于「准备写正文前的独立思考」？
       - 对照用户提供的 Claude Code 截图底部：`Thought for 4s, ran 1 shell command` 是前导思考 + 工具；而在 `Run command` 之后如果是 `Thought → Write`，在 `lx-tui` 中 `Run command → Thought → 助手正文` 里的 `Thought` 经常只有 300ms（如截图 1：`Run command → Thought · 320ms → Run command → Thought · 581ms → Run command → 正文`）。中间的 `Thought` 被前后工具夹住肯定吸收；**尾部的 `Thought` 呢**？
       - 若最后一条 `Reasoning` 正在流式生成（`chat.reasoning_streaming(message_index, idx)`）且后面还没有新工具，或是已经结束但后面紧跟正文/编辑：
         - 若把它吸收进前面的工具组，则 `Ran 2 shell commands` 会变成 `Thought for 1s, ran 2 shell commands`，但当模型先跑完命令再思考 5 秒准备回复时，把它并进前面已经结束的命令组会让 `Thought` 的时序略微反直觉（先 `Ran` 后 `Thought`，合并后读成 `Thought, ran`）；反之如果只在「前方/中间」吸收（即 `end` 只吸收工具之前的 `Thought` 及工具之间的 `Thought`，**除非**末尾 `Thought` 后面继续出现工具），那么：
           - `Thought → Tool` ✅ 吸收（`Thought for 4s, ran 1 shell command`，与 Claude Code 截图 100% 一致）
           - `Tool → Thought → Tool` ✅ 中间 `Thought` 吸收（`Thought for 1s, ran 2 shell commands`，完美解决截图 1！）
           - `Tool → Thought(streaming) → Text`：如果 `Thought` 后紧跟正文，不强行倒吸进前面的工具组；**而且**正在流式思考最后答案时用户还能看到 `● Thinking` 呼吸！
       - Wait — let's double check! What if a turn is `Tool → Thought → (next tool arrives)`? While `Thought` is streaming, user sees `Ran 1 shell command` + `● Thinking`; the moment the next tool arrives, `Tool → Thought → Tool` smoothly folds into `Thought for 1s, running 2 shell commands…`! That matches BOTH natural chronological order AND Claude Code's `Thought for 4s, ran 1 shell command`!
       - **精确结论**：`end = last_tool_end`（即只吸收**前导**与**工具之间**的 `Thought`，不倒吸最后一个工具之后的尾随 `Thought`）。

---

## 4. 摘要文案生成规则（严格英文，对齐 Claude Code）

依据 `AGENTS.md`，所有用户可见文案一律英文，且常量统一收敛在 `src/ui/text/agent.rs`。

### 4.1 聚合桶与排序

组内按**固定语义顺序**输出非零分句（以 `, ` 连接，首分句首字母大写，其余分句小写）：

1. **Thinking**（若组内包含 ≥ 1 个 `Reasoning` 步骤）：
   - 任一 `Reasoning` 仍在流式生成（`reasoning_streaming`）→ `thinking`
   - 否则累加组内所有 `Reasoning` 的正时长 `total_ms`（复用 `thinking_duration` 口径，`ended_at_ms - started_at_ms > 0`）：
     - `total_ms > 0` → `thought for <dur>`（`<dur>` 复用 `text::format_duration(total_ms)`，如 `thought for 901ms`、`thought for 4.2s`、`thought for 1m 5s`）
     - `total_ms == 0`（无时间戳的旧记录）→ `thought`
2. **Read**（`call.name == "read"`，计数 `n`）：
   - 组内存在运行中 `read` → `reading {n} file` / `reading {n} files`
   - 否则 → `read {n} file` / `read {n} files`
3. **Search**（`call.name == "search"`，计数 `n`）：
   - 组内存在运行中 `search` → `searching for {n} pattern` / `searching for {n} patterns`
   - 否则 → `searched for {n} pattern` / `searched for {n} patterns`
4. **WebSearch**（`call.name == "web_search"`，计数 `n`）：
   - 组内存在运行中 `web_search` → `searching the web`（`n == 1`）/ `searching the web ({n})`（`n >= 2`）
   - 否则 → `searched the web`（`n == 1`）/ `searched the web {n} times`（`n >= 2`）
5. **MCP**（`crate::mcp::is_mcp_or_resource_tool(&call.name)`，按 **server 名首次出现顺序**分组计数）：
   - server 名提取优先级：
     1. `ToolDetailView::Mcp(view)` 且 `!view.server.trim().is_empty()` → `view.server`
     2. 回退 `crate::mcp::naming::split_qualified(&call.name)` 的 server 段
     3. 兜底 `"mcp"`
   - 单 server 计数 `n`：
     - 该 server 存在运行中调用 → `calling {server}`（`n == 1`）/ `calling {server} {n} times`（`n >= 2`）
     - 否则 → `called {server}`（`n == 1`）/ `called {server} {n} times`（`n >= 2`）
   - 例：`Called codebase-memory-mcp, ran 1 shell command`（与用户提供的 Claude Code 截图红框逐字一致！）
6. **Shell**（`call.name == "exec_command" || call.name == "write_stdin"`，计数 `n`）：
   - 组内存在运行中 shell 工具（含后台仍在跑 `CommandView.state.is_running()`）→ `running {n} shell command` / `running {n} shell commands`
   - 否则 → `ran {n} shell command` / `ran {n} shell commands`
7. **Other / Unknown**（`curr_time` 与未知工具，按工具名首次出现顺序聚合）：
   - `curr_time`：运行中 `checking time`；完成 `checked time`（`n == 1`）/ `checked time {n} times`（`n >= 2`）
   - 未知工具 `name`：运行中 `calling {name}` / `calling {name} {n} times`；完成 `called {name}` / `called {name} {n} times`

### 4.2 时态、运行中省略号与异常后缀

- **整体是否运行中（`any_running`）**：组内任一 `Reasoning` 仍在流式生成，或任一工具的 `effective_status(call)` 为 `InputStreaming | Pending | Running`。
- **首字母大写**：把拼接后的正文字符串首 ASCII 字母大写（如 `called codebase-memory-mcp, ran 1 shell command` → `Called codebase-memory-mcp, ran 1 shell command`）。
- **运行中省略号**：若 `any_running == true`，在正文句尾紧跟 `…`（U+2026，例如 `Running 1 shell command…`、`Called codebase-memory-mcp, running 1 shell command…`）。
- **异常后缀**（紧接在正文之后，独立着色，绝不隐藏失败/中断）：
  - 统计组内工具 `effective_status(call)`：
    - `failed > 0` → ` · {failed} failed`（分隔符 `style::muted()`，文案 `style::agent_fail()` 红粗）
    - `interrupted > 0` → ` · {interrupted} interrupted`（分隔符 `style::muted()`，文案 `style::agent_warn()` 黄粗）
    - `cancelled > 0` → ` · {cancelled} cancelled`（分隔符与文案 `style::muted()`）
- **2 列左槽位前缀（Option I，与 `● ` / `■ ` 对齐）**：
  - 折叠态：行首增加 `Segment::new("» ", style::muted())`（常量 `text::agent::SUMMARY_COLLAPSED_PREFIX`，`U+00BB` + 空格，2 显示列）；
  - 展开态：行首增加 `Segment::new("▾ ", style::muted())`（常量 `text::agent::SUMMARY_EXPANDED_PREFIX`，`U+25BE` + 空格，2 显示列）。

### 4.3 示例对照

| 组内步骤序列 | 折叠态渲染 | 展开态顶行渲染 |
| --- | --- | --- |
| `[exec_command(running)]` | `» Running 1 shell command…` | `▾ Running 1 shell command…` |
| `[exec_command(done)]` | `» Ran 1 shell command` | `▾ Ran 1 shell command` |
| `[mcp(codebase-memory-mcp), exec_command(done)]` | `» Called codebase-memory-mcp, ran 1 shell command` | `▾ Called codebase-memory-mcp, ran 1 shell command` |
| `[Thought(4s), exec_command(done)]` | `» Thought for 4s, ran 1 shell command` | `▾ Thought for 4s, ran 1 shell command` |
| `[exec_command(failed), Thought(320ms), exec_command(done), Thought(581ms), exec_command(done)]` | `» Thought for 901ms, ran 3 shell commands · 1 failed`（`1 failed` 红） | `▾ Thought for 901ms, ran 3 shell commands · 1 failed` |
| `[read x3, search x2, mcp(codegraph) x2]` | `» Read 3 files, searched for 2 patterns, called codegraph 2 times` | `▾ Read 3 files, searched for 2 patterns, called codegraph 2 times` |

### 4.4 宽度裁切与单行不变量

- 摘要行**恒定占 1 个物理行**（`width == 0` 时占 0 行，与 `ToolGroupHeader` 同口径）。
- 超出 `width` 时，复用 `tool::header::truncate_segments`（或按显示列宽度逐段裁切并在末尾补 `…`），**绝不软换行**、**绝不截断半个宽字符**。
- 当 `width` 过窄导致连后缀都放不下时，优先保留前部摘要并尾部省略，保证渲染列数 `<= width`。
- 点击热区列区间 `(0, text_cols.min(width))` 严格等于实际绘制的文字显示宽度（符合 `lx-fold-hit-text-only` 规则，行尾空白不可点击）。

---

## 5. 架构与数据流设计

### 5.1 文件拆分与 1000 行红线控制

现有相关文件行数现状：
- `src/app/state/lx/chat.rs`: **996 行**（严禁大幅追加！）
- `src/ui/main_content/lx/history/snapshot.rs`: **924 行**
- `src/ui/main_content/lx/history/paint.rs`: **895 行**
- `src/ui/main_content/lx/history/snapshot/steps.rs`: **249 行**
- `src/ui/main_content/lx/history/paint/legacy.rs`: **169 行**
- `src/ui/main_content/lx/history/cache.rs`: **684 行**
- `src/ui/main_content/lx/history/cache/signature.rs`: **410 行**

因此采用**职责内聚的新独立模块**设计：

| 文件 | 变更类型 | 职责与预期增量 |
| --- | --- | --- |
| `src/ui/main_content/lx/history/tool_summary.rs` | **新增（~350 行）** | 摘要组判定、扫描（`scan_group`）、文案与分段构造（`build_segments`）、单行宽裁切与绘制（`draw_header`）、点击文字列宽（`header_cols`）、组内 `Thought` 下标收集 |
| `src/ui/main_content/lx/history/snapshot/steps.rs` | 修改（+60 行，总 ~310 行） | `steps()` 中优先调用 `tool_summary::scan_group()`；折叠态只发 1 行 `ToolSummaryHeader` 块 + `CardKind::ToolSummary`；展开态先发 `ToolSummaryHeader` 块，再调用抽取出的 `emit_step_range(start..end)` 复用原有 `ToolGroupHeader`/`ToolBody`/`build_step` 逻辑 |
| `src/ui/main_content/lx/history/paint.rs` | 修改（+12 行，总 ~907 行） | `BlockSource` 新增 `ToolSummaryHeader { message_index, first_step, count, expanded }` |
| `src/ui/main_content/lx/history/paint/legacy.rs` | 修改（+15 行，总 ~184 行） | `draw_legacy` 新增 `BlockSource::ToolSummaryHeader` 分支，调用 `tool_summary::draw_header` |
| `src/ui/main_content/lx/history/cache.rs` | 修改（+4 行，总 ~688 行） | 新增安全槽位常量 `pub(crate) const SUMMARY_GROUP_SLOT_BASE: usize = (usize::MAX / 8) * 3;` |
| `src/ui/main_content/lx/history/cache/signature.rs` | 修改（+45 行，总 ~455 行） | ① `list_signature` 为每个可折叠工具写入其 `summary:{call_id}` 展开位；② 新增 `tool_summary_header_signature()` 覆盖组内起止步数、每步的 `Reasoning` 状态/时长与 `Tool` 状态/server/name、以及 `expanded` 布尔值 |
| `src/ui/main_content/lx/history/cards.rs` | 修改（+8 行，总 ~152 行） | `CardKind` 新增 `ToolSummary { message_id: String, anchor_call_id: String, first_step: usize, count: usize, expanded: bool }` |
| `src/app/state/lx/chat.rs` | 修改（+6 行，控制在 <= 1000 行；若超则把 `CardTarget` 移出或精简注释，绝不超 1000） | `CardTarget` 新增 `ToolSummary { message_id: String, anchor_call_id: String, first_step: usize, count: usize }` |
| `src/app/state/lx/chat/queries.rs` | 修改（+35 行，总 ~153 行） | 新增 `summary_slot()`、`summary_is_expanded()`、`toggle_summary_group()`（展开→收起时顺带清理该组区间内手动展开的 `thinking_toggled`） |
| `src/ui/main_content/lx/history_hit.rs` | 修改（+10 行，总 ~800 行） | `target_of` 映射 `CardKind::ToolSummary => CardTarget::ToolSummary` |
| `src/app/update/chat/viewport.rs` | 修改（+15 行） | `toggle_lx_card` 新增 `CardTarget::ToolSummary` 分支：`pin_lx_viewport` + `toggle_summary_group` |
| `src/app/update/chat/subagent_page.rs` | 修改（+18 行） | `toggle_agent_card` 新增 `CardTarget::ToolSummary` 分支：解除 `follow`、置 `rows_dirty = true` + `toggle_summary_group` |
| `src/app/update/chat/btw/mod.rs` | 修改（+15 行） | `toggle_btw_card` 新增 `CardTarget::ToolSummary` 分支：解除 `follow`、置 `rows_dirty = true` + `toggle_summary_group` |
| `src/ui/text/agent.rs` | 修改（+60 行，总 ~600 行） | 新增摘要文案前缀与英文短语格式化函数 |
| `src/ui/main_content/lx/history/tests/tool_summary.rs` | **新增（~450 行）** | 完整单元与快照/渲染/命中/缓存回归测试 |

> 特别检查：`src/app/state/lx/chat.rs` 当前 996 行，新增 `CardTarget::ToolSummary` 变体（5 行）会使文件变为 1001 行超过 1000 行红线！实施时必须同步将 `CardTarget` + `CardSection` + `SHELL_SLOT`（现 L470-535，约 65 行）抽到子模块 `src/app/state/lx/chat/cards.rs` 并由 `chat.rs` `pub use cards::*;` 重导出，使 `chat.rs` 降至 ~935 行，严格守住 `AGENTS.md` 单文件 ≤ 1000 行规则且对外路径零破坏。

### 5.2 块间空行规则

严格遵守 `AGENTS.md`（空行只由 `history::snapshot` 累加，绘制路径不得另算）：

1. **折叠态**：
   - 摘要行本身是 1 个块（`rows = 1`）。
   - 与前一个块（如助手正文或 `Edit` 卡）之间调用 `self.spacer()` 空 1 行；
   - 与后一个块（如助手正文或 `Write` 卡）之间由下一个块调用 `self.spacer()` 空 1 行。
2. **展开态**：
   - 顶行摘要头块（`rows = 1`）与前一个外部块之间空 1 行；
   - **顶行摘要头与组内首个展开块之间不插空行**（紧贴显示，清晰表达「此头统领下方步骤」的视觉归属，与同名组 `ToolGroupHeader` 紧贴 `ToolBody` 一致）；
   - 组内展开的各个块之间按 `emit_step_range` 现有规则正常留空行（不同工具/思考之间空 1 行；连续同名工具仍自动合并为 `■ Verb · N calls` 组且组内由 `  │` 分隔）；
   - 组内最后一个块与组外下一个块之间由下一个块正常 `self.spacer()` 空 1 行。

### 5.3 核心数据结构与关键代码设计

#### 5.3.1 `src/ui/main_content/lx/history/tool_summary.rs`

```rust
//! Claude Code 风格的过程步骤单行折叠摘要：
//! 扫描相邻可折叠步骤（探索/执行工具 + 夹在中间的未展开思考）、
//! 聚合统计与英文摘要渲染。

use std::collections::HashMap;

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::lx::chat::summary_slot;
use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, ToolCallView, ToolDetailView, ToolStatus,
};
use crate::chat::events::PartKind;
use crate::ui::grid::Grid;
use crate::ui::{style, text};

use super::HistorySource;
use super::tool::{Segment, group::effective_status, put_segments, segments_cols};
use super::visible_row;

/// 摘要组描述符（对应 `message.steps[start..end]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SummaryGroup {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) anchor_call_id: String,
    pub(crate) expanded: bool,
}

/// 判断工具是否纳入单行折叠摘要组。
pub(crate) fn is_collapsible_tool(call: &ToolCallView) -> bool {
    !matches!(
        call.name.as_str(),
        "edit"
            | "write"
            | "ask"
            | "update_plan"
            | "spawn_agent"
            | "send_input"
            | "interrupt_agent"
            | "resume_agent"
            | "wait_agent"
            | "close_agent"
            | "list_agents"
            | "cancel_agent_input"
    )
}

/// 从 `start` 位置扫描一段摘要组；若该位置不构成摘要组则返回 `None`。
pub(crate) fn scan_group(
    source: HistorySource<'_>,
    message_index: usize,
    message: &ChatMessageView,
    start: usize,
) -> Option<SummaryGroup> {
    if message.role == "user" {
        return None;
    }
    let steps = &message.steps;
    let first_step = steps.get(start)?;

    // 1. 寻找首个可折叠工具，确定组锚点与展开态。
    let first_tool_index = match first_step {
        AssistantStepView::Tool { call, .. } if is_collapsible_tool(call) => start,
        AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
            let mut probe = start;
            while let Some(AssistantStepView::Part { part, .. }) = steps.get(probe) {
                if part.kind != PartKind::Reasoning {
                    break;
                }
                probe += 1;
            }
            match steps.get(probe) {
                Some(AssistantStepView::Tool { call, .. }) if is_collapsible_tool(call) => probe,
                _ => return None,
            }
        }
        _ => return None,
    };

    let AssistantStepView::Tool {
        call: anchor_call, ..
    } = &steps[first_tool_index]
    else {
        return None;
    };
    let anchor_call_id = anchor_call.call_id.clone();
    let slot = summary_slot(&anchor_call_id);
    let expanded = source.chat.detail_is_expanded(&message.id, &slot);

    // 2. 折叠态下，前导区间若包含用户手动展开的思考块，则该思考块留在组外，
    //    此处返回 None 让调用方先按独立块输出，待越过该思考块后再与工具成组。
    if !expanded
        && (start..first_tool_index)
            .any(|idx| source.chat.reasoning_expanded(message_index, idx))
    {
        return None;
    }

    // 3. 向右扩张：吸收所有相邻可折叠工具，以及工具之间允许吸收的思考块；
    //    不倒吸最后一个工具之后的尾随思考块。
    let mut last_tool_end = first_tool_index + 1;
    let mut cursor = last_tool_end;
    while let Some(step) = steps.get(cursor) {
        match step {
            AssistantStepView::Tool { call, .. } if is_collapsible_tool(call) => {
                last_tool_end = cursor + 1;
                cursor += 1;
            }
            AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                if !expanded && source.chat.reasoning_expanded(message_index, cursor) {
                    break;
                }
                cursor += 1;
            }
            _ => break,
        }
    }

    Some(SummaryGroup {
        start,
        end: last_tool_end,
        anchor_call_id,
        expanded,
    })
}
```

#### 5.3.2 摘要统计、MCP Server 提取与渲染

```rust
/// 从 MCP 工具调用中提取用于摘要展示的 server 名。
pub(crate) fn mcp_server_name(call: &ToolCallView) -> String {
    if let Some(ToolDetailView::Mcp(view)) = call.detail.as_deref() {
        let server = view.server.trim();
        if !server.is_empty() {
            return server.to_string();
        }
    }
    if let Some((server, _)) = crate::mcp::naming::split_qualified(&call.name)
        && !server.is_empty()
    {
        return server.to_string();
    }
    "mcp".to_string()
}

/// 组内统计快照（纯值，供文案构造与测试直接断言）。
#[derive(Debug, Default, PartialEq, Eq)]
struct SummaryStats {
    thought_count: usize,
    thought_running: bool,
    thought_duration_ms: i64,
    read_count: usize,
    read_running: bool,
    search_count: usize,
    search_running: bool,
    web_search_count: usize,
    web_search_running: bool,
    /// `(server_name, count, any_running)` 按首次出现保序。
    mcp_servers: Vec<(String, usize, bool)>,
    shell_count: usize,
    shell_running: bool,
    curr_time_count: usize,
    curr_time_running: bool,
    /// `(tool_name, count, any_running)` 按首次出现保序。
    other_tools: Vec<(String, usize, bool)>,
    failed: usize,
    interrupted: usize,
    cancelled: usize,
}
```

渲染分段构造（`build_segments`）与按列宽安全裁切（`fit_single_line`）：
- 前缀段（Option I，2 列左槽位与 `● ` / `■ ` 对齐）：
  - 折叠态：先压入 `Segment::new(text::agent::SUMMARY_COLLAPSED_PREFIX, style::muted())`（`"» "`）；
  - 展开态：先压入 `Segment::new(text::agent::SUMMARY_EXPANDED_PREFIX, style::muted())`（`"▾ "`）；
- 正文段：压入 `Segment::new(body_text, style::muted())`；
- 异常后缀：
  - `failed > 0` → `Segment::new(" · ", style::muted())` + `Segment::new(text::agent::group_failed_label(failed), style::agent_fail())`
  - `interrupted > 0` → `Segment::new(" · ", style::muted())` + `Segment::new(text::agent::group_interrupted_label(interrupted), style::agent_warn())`
  - `cancelled > 0` → `Segment::new(" · ", style::muted())` + `Segment::new(text::agent::group_cancelled_label(cancelled), style::muted())`
- 裁切函数 `fit_single_line(segments, width)`：
  - 总显示宽度 `<= width` 时原样返回；
  - 否则保留前 `width.saturating_sub(1)` 列（按字符边界与 `UnicodeWidthChar::width`，不切半个宽字符）并在末尾补一个 `Segment::new("…", style::muted())`；
  - `width == 0` 返回空；`width == 1` 返回单个 `"…"`。
- `header_cols(source, message_index, first_step, count, expanded, width) -> Option<(u16, u16)>`：
  - 计算 `fit_single_line` 后的 `segments_cols(&fitted)`，非零时返回 `Some((0, cols))`，作为 `CardCols::Text(vec![cols])` 注册进 `CardRegion`。

#### 5.3.3 `snapshot/steps.rs` 的双层嵌套（折叠摘要组 + 展开后复用现有渲染）

在 `src/ui/main_content/lx/history/snapshot/steps.rs` 中把当前 `while let Some(step) = message.steps.get(step_index)` 的主体拆为两层：

```rust
pub(super) fn steps(
    &mut self,
    source: HistorySource<'_>,
    message_index: usize,
    message: &crate::app::state::ChatMessageView,
    blocks: &mut Vec<SnapBlock>,
) {
    let mut has_previous = false;
    let mut step_index = 0usize;
    while step_index < message.steps.len() {
        if let Some(group) =
            super::super::tool_summary::scan_group(source, message_index, message, step_index)
        {
            if has_previous {
                self.spacer();
            }
            has_previous = true;
            let count = group.end - group.start;
            self.emit_summary_header(
                source,
                message_index,
                message,
                group.start,
                count,
                &group.anchor_call_id,
                group.expanded,
                blocks,
            );
            if group.expanded {
                // 展开态：紧贴摘要头之下（首块不额外插 spacer），直接复用原有步骤/同名组渲染！
                self.emit_step_range(
                    source,
                    message_index,
                    message,
                    group.start,
                    group.end,
                    false,
                    blocks,
                );
            }
            step_index = group.end;
            continue;
        }
        // 非摘要组步骤（正文、独立思考、edit/write/ask/plan/subagent）：走原有单步/同名组逻辑。
        step_index = self.emit_one_or_same_tool_group(
            source,
            message_index,
            message,
            step_index,
            message.steps.len(),
            &mut has_previous,
            blocks,
        );
    }
}
```

关键不变式：
- `emit_one_or_same_tool_group` 接受 `range_end` 上界（在 `emit_step_range` 内传 `group.end`，在顶层传 `message.steps.len()`），保证组内同名合并（如展开后的连续 3 个 `read` → `■ Read · 3 calls`）绝不越过 `group.end`！
- `emit_summary_header` 构造的 `BlockKey`：
  - `step_index: SUMMARY_GROUP_SLOT_BASE.saturating_sub(first_step)`
  - `sig: tool_summary_header_signature(source, message_index, message, first_step, count, expanded)`
  - `BlockSource::ToolSummaryHeader { message_index, first_step, count, expanded }`
  - `BlockPaint::Legacy { rows: 1, spans: Vec::new() }`
  - 点击面登记：
    ```rust
    if let Some(cols) = tool_summary::header_cols(
        source,
        message_index,
        first_step,
        count,
        expanded,
        self.width,
    ) {
        self.snapshot.cards.push(CardRegion {
            kind: CardKind::ToolSummary {
                message_id: message.id.clone(),
                anchor_call_id: anchor_call_id.to_string(),
                first_step,
                count,
                expanded,
            },
            card_start: header_start,
            card_rows: 1,
            card_cols: CardCols::Text(vec![Some(cols)]),
            clickable: true,
        });
    }
    ```

#### 5.3.4 展开/收起状态切换（三视图统一 + 视口无跳动）

在 `src/app/state/lx/chat/queries.rs` 中新增纯状态切换方法：

```rust
pub const SUMMARY_SLOT_PREFIX: &str = "summary:";

pub fn summary_slot(anchor_call_id: &str) -> String {
    format!("{SUMMARY_SLOT_PREFIX}{anchor_call_id}")
}

impl LxChat {
    /// 切换某个工具摘要组的展开状态；返回是否命中有效消息与锚点工具。
    ///
    /// 从展开态收起时，同步复位该组 `[first_step..first_step + count)` 区间内
    /// 手动展开过的思考块，防止收起时内部思考块被单独遗留在组外。
    pub fn toggle_summary_group(
        &mut self,
        message_id: &str,
        anchor_call_id: &str,
        first_step: usize,
        count: usize,
    ) -> bool {
        let Some(message_index) = self.messages.iter().position(|m| m.id == message_id) else {
            return false;
        };
        if self.messages[message_index].tool(anchor_call_id).is_none() {
            return false;
        }
        let slot = summary_slot(anchor_call_id);
        let now_expanded = self.toggle_detail(message_id, &slot);
        if !now_expanded {
            let end = first_step.saturating_add(count);
            self.thinking_toggled.retain(|(msg_idx, step_idx, _)| {
                !(*msg_idx == message_index && *step_idx >= first_step && *step_idx < end)
            });
        }
        true
    }
}
```

三视图点击路由：
1. **主对话**（`src/app/update/chat/viewport.rs` `toggle_lx_card`）：
   ```rust
   CardTarget::ToolSummary {
       message_id,
       anchor_call_id,
       first_step,
       count,
   } => {
       super::pin_lx_viewport(state, pane);
       state.pane_mut_anywhere(pane).is_some_and(|target| {
           target
               .lx
               .chat
               .toggle_summary_group(&message_id, &anchor_call_id, first_step, count)
       })
   }
   ```
2. **Subagent 详情页**（`src/app/update/chat/subagent_page.rs` `toggle_agent_card`）：
   - 与 `Tool`/`Thinking` 同口径：先校验命中有效，再 `if run.follow { run.scroll = ...; run.follow = false; }` + `run.rows_dirty = true` + `run.chat.toggle_summary_group(...)`（由 `resolve_task_agents_visible` 的 `HistoryAnchor` 自动补偿滚位）。
3. **BTW 线程**（`src/app/update/chat/btw/mod.rs` `toggle_btw_card`）：
   - 与 `Tool`/`Thinking` 同口径：先解 `follow` + `thread.rows_dirty = true` + `thread.chat.toggle_summary_group(...)`。

#### 5.3.5 缓存与指纹一致性

1. **`list_signature`（`src/ui/main_content/lx/history/cache/signature.rs`）**：
   - 在 `step_signature` 对 `AssistantStepView::Tool { call, .. }` 哈希时，若 `tool_summary::is_collapsible_tool(call)`，追加写入 1 字节 `u8::from(source.chat.detail_is_expanded(&message.id, &summary_slot(&call.call_id)))`。
   - 效果：用户点击任意摘要组切换展开/收起，无论当前是主对话、Subagent 还是 BTW，`list_signature` 立即变化并重建 `HistorySnapshot`，绝不返回陈旧快照！
2. **`tool_summary_header_signature`**：
   - 哈希：`first_step`、`count`、`expanded`（u8）；
   - 组内每个步骤：
     - `Reasoning`：tag `0` + `streaming` (u8) + `started_at_ms` + `ended_at_ms`（仅 `!streaming` 时写入时间戳，避免流式思考每 token 刷重建）；
     - `Tool`：tag `1` + `call.call_id` + `call.name` + `effective_status(call)` +（若为 MCP 则写入 `mcp_server_name(call)`）。
   - 不包含 `loading_frame` / `hover`：呼吸动画与鼠标移动不触发块缓存失效。
3. **离屏流式节流（`non_stream_signature_source` / `skip_streaming_tail`）**：
   - `skip_streaming_tail` 仅针对最后一条 streaming 消息；用户点击历史消息中的摘要组会立即变化 `non_stream_signature`，点击当前 streaming 消息中的摘要组也会因为 `steps` 以外的展开位或直接命中 `detail_expanded` 变更而刷新——为保证用户在当前 streaming 消息里点击摘要组也能即时响应而不被离屏节流误挡，在 `list_signature(..., skip_streaming_tail: true)` 尾部对当前消息的 `summary:` 展开计数或开关位同样做轻量哈希。
4. **滚动锚点（`src/ui/main_content/lx/history/anchor.rs`）**：
   - `BlockSource::ToolSummaryHeader` 携带 `{ message_index, first_step, count, expanded }`。
   - 当组被展开/收起时，`expanded` 改变会导致按 `==` 匹配旧 `BlockSource` 落空并回退到 `entry.blocks.get(anchor.block)` 或 `entry.start`——在 `anchor.rs` 的 `find` 匹配里，将两个 `ToolSummaryHeader` 只要 `(message_index, first_step)` 相同即视为同一锚点块（或 `BlockSource` 匹配时单独加 `same_anchor_block(a, b)` 辅助函数），这样在 Subagent / BTW 里展开或收起摘要组时，滚动视口会精准锚定在**该摘要组顶行**而不发生任何跳动！

---

## 6. 兼容性、边界情况与测试影响

### 6.1 边界情况处理清单

| 边界场景 | 预期行为 |
| --- | --- |
| 宽度 `width == 0` | 摘要块占 0 行，不绘制、不登记点击面 |
| 极窄宽度（如 `width = 12`） | 单行尾部 `…` 截断，绝不折成 2 行，不截半个宽字符，不 panic |
| 宽字符工具名 / 中文 MCP server 名 | 按 `UnicodeWidthStr` 计算显示列宽，点击热区与绘制列宽完全对齐 |
| 仅 1 条独立 `Thought`（前后无工具或前后都是正文/`Edit`） | 不折叠，保持 `● Thought · 320ms` 原样 |
| 独立 `Thought` 先被用户手动展开，随后模型发出 `exec_command` | 已展开的 `Thought` 留在组外继续可读，下方 `exec_command` 折叠为 `» Running 1 shell command…` |
| 摘要组展开后，用户点开内部 `Thought` 再点 `▾` 收起整组 | 收起时同步清除该组区间内的 `thinking_toggled`，整组干净收起为 1 行 |
| `exec_command` 以非零退出码退出（如 `grep` 返回 1） | 遵循 `lx-tui` 既定 `effective_status` 语义（`Exited { code: Some(1) }` 不是进程级失败），不误报 `failed`；进程级超时/启动失败/工具报错才计入 `failed` |
| `exec_command` 仍在后台运行 | `effective_status` 返回 `Running` → 摘要行保持进行时 `» Running N shell command…`；展开后仍可点击 `open task panel · live output` 打开任务面板 |
| 多个 MCP 调用含不同 server（如 `codegraph` → `codebase-memory-mcp` → `codegraph`） | 按首次出现顺序聚合为 `» Called codegraph 2 times, called codebase-memory-mcp` |
| MCP resources 桥接工具（`list_resources` / `read_resource`） | 同属 MCP 桶，server 取 `McpDetailView.server`（如 `all servers` 或指定 server 名） |
| 文本选区与拖拽复制 | 摘要行是标准网格文本，可拖拽选中复制；拖动产生选区时松开鼠标只复制不触发折叠切换（由现有 `end_lx_selection_drag` 保证） |
| `/resume` 重进历史会话 | 历史工具与思考走同一套 `steps()`，默认全部折叠为单行摘要，与实时会话 100% 一致 |
| 现有 `Ctrl+O` | 完全保留现有 `open_task_for_selected_tool` 语义；不改变行为与现有测试 |

### 6.2 现有测试影响评估

1. **工具单卡单元测试（~80 个）**：`history/tool/tests/*`、`tool/mcp/tests.rs`、`tool/web_search/tests.rs`、`tool/file_diff/tests.rs`、`tool/search.rs` 等直接调用 `tool::rows`/`tool::draw`，**不受影响**。
2. **历史快照级测试（受默认折叠影响，需按新语义更新）**：
   - `src/ui/main_content/lx/history/tests/tool_grouping.rs`：测试连续 `read`/`search`/`exec_command`/`mcp`/`web_search` 的同名合并组渲染。更新策略：
     - 涉及 `edit` / `write` / `update_plan` / `spawn_agent` / `wait_agent` 的测试保持默认展开不变；
     - 涉及 `read` / `search` / `exec_command` / `mcp` / `web_search` 检验「同名合并组树体」的测试，显式展开摘要组（`toggle_summary_group`）后再断言展开后的同名合并组几何与渲染，确保两层能力同时被测试覆盖！
   - `src/ui/main_content/lx/history/tests/tool_geometry.rs`、`cards.rs`、`transcript.rs`、`text_hit.rs`、`cache/tests.rs`：
     - 同样对依赖展开态工具卡片几何/点击面的测试，显式展开摘要组（或换用 `edit`），并保留原断言意图不变。
3. **新增专项测试套件**：
   - `src/ui/main_content/lx/history/tests/tool_summary.rs`（覆盖扫描、文案、时态、异常后缀、展开/收起对称、嵌套同名合并组、点击热区仅文字、窄宽裁切、缓存失效、锚点无跳动、Subagent/BTW 视图一致）。

---

## 7. 规范文档同步

实施完成后，同步更新：
1. `docs/standards/lx-message-block-display.md`：新增「工具折叠摘要组」章节，明确 Option I 2 列左槽位前缀（`» ` 折叠 / `▾ ` 展开）例外规则、纳入/排除清单与英文文案模板。
2. `docs/standards/project-directory-structure.md`：若新增模块（`history/tool_summary.rs`、`app/state/lx/chat/cards.rs`）需要登记，同步补充说明。

---

## 8. 风险与缓解

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| `src/app/state/lx/chat.rs` 当前 996 行，直接加枚举变体会突破 1000 行上限 | 违反项目文件行数规范 | 将 `CardTarget` / `CardSection` / `SHELL_SLOT` 抽到 `src/app/state/lx/chat/cards.rs` 并由 `chat.rs` 重导出 |
| 忘记在 `list_signature` 里纳入 `summary:` 展开位 | 点击摘要行后画面不刷新，直到下次其他事件触发重绘 | 在 `step_signature` 与 `skip_streaming_tail` 路径显式写入 `summary:` 展开位，并编写缓存失效单测 |
| 展开/收起后 `HistoryAnchor` 找不到 `BlockSource` 导致 Subagent/BTW 视口跳顶 | 破坏阅读位置 | 在 `anchor.rs` 中将相同 `(message_index, first_step)` 的 `ToolSummaryHeader` 视为同一锚点块，并加锚点回归测试 |
| 历史测试中部分测试依赖默认展开工具卡片 | `cargo test` 失败 | 在实施 Phase 5 逐一精准适配为“展开摘要组后验证原树体”并全量跑 `cargo test` 核验 |

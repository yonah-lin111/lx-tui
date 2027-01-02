# lx 消息列表工具与非正文块显示规范

> 状态：**已实现**（2026-11-24）。
> 本文件是 `tui-design-requirements.md` 的 lx 消息块分册，专门记录消息列表里每个工具、每个非正文块的单体显示与合并显示。
> 合并与 `read` 单条路径的历史设计见 `docs/feature/lx-tool-call-grouping/`；
> MCP 身份卡、`read` 行数与合并组分隔行的最新设计见 `docs/feature/mcp-identity-card-and-group-spacing/`；
> 工具折叠摘要组（Claude Code 风格）的设计见 `docs/feature/lx-tool-summary-collapse/design.md`。

## 1. 适用范围

本文覆盖 lx 聊天历史区（消息列表）里的全部非正文块：

- 全部工具调用：`read` / `search` / `web_search` / `edit` / `write` / `exec_command` / `write_stdin` / `update_todo` / `ask` / `curr_time` / `change_directory`；
- 八个子 agent 控制工具：`spawn_agent` / `send_input` / `interrupt_agent` / `resume_agent` / `wait_agent` / `close_agent` / `list_agents` / `cancel_agent_input`；
- MCP 工具与 MCP resources 桥接工具；
- 未知工具名的兜底卡片；
- 用户消息、助手正文、思考块；
- 本地命令卡片、消息底部通知、统计行、附件引用树、子 agent 汇报块；
- 系统事件卡片：`Rewind`、`Context compacted`、`Model switched`、`Working directory`、`Recap`，以及两个运行中占位行；
- 置顶用户消息行（sticky prompt header）与置顶展开大折叠行（sticky expanded tool summary header，四视图统一启用）。

不覆盖：输入框、状态栏、右侧面板、弹窗、toast、后台任务页。

## 2. 全局规则

### 2.1 字形与角色

| 角色 | 字形 | 用途 |
| --- | --- | --- |
| 文字数据 | `●` / `○` | 用户消息、助手正文、思考块 |
| 工具调用 | `■` / `□` | 所有工具卡片、工具合并组头、本地命令卡片 |
| 子 agent 汇报 | `▲` / `△` | 仅 `Subagent report` |
| 系统事件 | `◆` / `◇` | `Rewind`、`Context compacted`、`Model switched`、`Working directory`、`Recap`、失败/中断通知 |

- 运行中为实心/空心两帧呼吸；终态一律实心。
- 字形只在 `ui::text::agent::STEP_MARK_*` 定义，渲染层不得写死字符。
- **例外（工具折叠摘要组）**：折叠摘要行与展开态摘要头不是工具块也不是文字块，不取 `●`/`■`/`▲`/`◆` 等步骤字形——行首固定为 2 列压暗指示符（折叠态 `» `，展开态 `« `，与 `● ` / `■ ` 保持 2 列左对齐槽位，均用 `style::muted()`）。详见 §3.5。

### 2.2 颜色

- 采用 **H1-Soft（Crisp Slate 阅读 + 柔化步骤色，`sysBold = true`）** 清晰三层层级 TrueColor 色板（12 枚阅读 RGB 与 8 枚步骤/状态 RGB 100% 不相交）：
  - 工具运行中 / `◇` 运行中：柔暖橙 `#de8f54`（方块加粗呼吸，动词不加粗）；工具完成 / `▲ Subagent report`：柔玉绿 `#56b88e`（去加粗）；`Todo [~]` 进行中条目复用 `style::todo_status_active()`（黄色）。
  - 思考 `●`/`○`：展开态柔烟玫瑰粉 `#d48aa8`，折叠态暗烟粉 `#a6748a`。
  - 失败：柔珊瑚红 `#d96b6b + BOLD`（`style::agent_fail`）；中断：柔琥珀金 `#deb052 + BOLD`（`style::agent_warn`）；取消在工具行用 `muted()`，其余角色沿用完成色实心。
  - 工具参数（路径、搜索模式、命令）用柔沙金 `#dfc17a`（`chat_tool_param()`）；只读元信息（计数、行号、状态词）用 `muted()`。
  - `◆` 系统事件完成标题与 `→` 跃迁箭头用柔青蓝 `#5ca8cc + BOLD`（`style::chat_system_event()`，不动全局 `style::accent()`）；用户消息 `> ` 前缀用 `chat_user_prefix_with(bg)`（`#5ca8cc + BOLD`）；详情用 `muted()`。
  - 合并组标题行永不标红或标黄（仅运行中取运行态，其余取常规完成色）；组内出错/中断条目仅对其自身文字内容标红/标黄。

### 2.3 树体

- 标题行是唯一不带连接符的行。
- 单卡树体使用 `├─` / `└─` / `│`，一级前缀固定 5 列（`TREE_COLS = 5`）；末节点续行用等宽空白，不补 `│`。
- 工具列表合并组内：每个调用的一级首节点在非末调用时用 `  ├─ `、末调用最后一个一级节点用 `  └─ `（5 列前缀）；该调用内部的后续子节点（结果、命令输出、搜索命中、diff、子 agent 报告等）缩进为二级子树，前缀固定 8 列（`TREE_NESTED_COLS = 8`：非末调用 `  │  └─ ` + 续行 `  │     `，末调用 `     └─ ` + 续行 `        `），并按 `width - 8` 折行，防止右侧 3 列被裁切。
- 列表合并组的**非末尾调用体**尾部多一行 `  │  ` 分隔（5 列树前缀、无正文）；末尾调用与快照合并组不追加。分隔行只在 `width > TREE_NESTED_COLS` 时绘制竖线，更窄时仅占一行空白（仍计入行数、不登记点击面），避免孤立竖线。
- 极窄宽度放不下树体前缀（单卡 `width <= 5`、二级子树 `width <= 8`）时整段让位，内容按整宽折行，不画半个宽字符。

### 2.4 空行

- 同一条消息内任意两个块之间**空一行**。
- 工具合并组：组头与第一个调用紧邻；调用体之间由**非末尾调用尾部的一行 `  │  `** 分隔（不是 `snapshot::spacer()` 的整行空行）；末尾调用后不再追加，组与前后块之间仍空一行。
- 快照合并组只有一个调用体，天然没有调用间分隔行。
- 空行只由 `history::snapshot` 累加，绘制路径不得另算。

### 2.5 折叠

- 每个可折叠块独立；点击一块只切换该块。
- 工具折叠摘要组是一层独立折叠：点击摘要行只切换该组，展开后内部卡片/同名组仍各自折叠。详见 §3.5。
- 工具合并组头不可点击，不提供“整组折叠”。
- `read` 标题下方只显示一条路径（结果体确认后带 `:12-40 · 29 lines` 后缀）；路径不换行，结果正文不占第二行。
- 折叠提示行属于折叠区，计入点击面；`… N more lines` 不单独收口。
- 执行阶段发生输出截断（`truncated == true`）时，不在工具标题栏、组头或输出正文中显示截断标签或 `output limited`，统一在 `… N more lines` 提示行末尾追加 `[truncated]`（`… N more lines [truncated]`）；无 `more lines` 提示行时不单独渲染 `[truncated]` 行。

## 3. 工具合并总则

### 3.1 合并键

- 同一条 assistant 消息内、相邻的 `Tool` 步骤。
- 精确工具名相同（`call.name`）才合并；`edit` 与 `write` 不合并，`read` 与 `search` 不合并。
- **MCP 例外**：所有相邻 MCP 工具与 resources 桥接工具统一按常量键 `mcp` 合并，不区分 server / tool。
- `wait_agent` 不合并：每次等待的目标集合与条件独立，各自成卡。
- `change_directory` 不合并：每次工作目录切换都有独立的原因与起止路径，各自成卡。
- `write_stdin` 额外按**显示动词**区分：`Send input` / `Read command output` / `Stop command` 不同动词不合并。
- 正文、思考、消息结束打断分组；跨消息不合并。
- 组内至少 2 个调用才显示组头；单调用保持单体卡片。

### 3.2 组头

```text
■ <动词> · N calls[ · 聚合信息]
```

- `N calls` 用 dim；不出现 `1 call`。
- `edit` / `write`：追加组内增删合计 `· +A -R`；任一计数未知或被裁时合计后加 `(?)`。
- `search`：追加组内命中合计 `· N matches`；未知时不写。
- 组内存在非完成态时追加 `· N running` / `· N failed` / `· N interrupted`；全部完成不写。
- 组头只有 1 行，超宽尾部省略，不换行。
- 组头不登记点击面。

### 3.3 组内调用

- 每个调用的第一个可见树节点就是该调用的摘要行。
- 原单体标题状态（`Exited 0 · 241ms`、`3 matches`、`1/3 completed`、`2 questions` 等）移动到该调用首节点尾部，仍用 ` · ` 分隔。
- 每个调用保留完整树体；`read` 例外：标题下方只显示一条路径（可带结果体行区间/行数）；MCP 例外：只显示 server/tool 身份行。
- 失败/中断调用保留错误/中断文案；连接符与状态文字用对应语义色，错误正文保持正常前景。
- 每个调用体保留自己的折叠状态、点击面、行底色、链接热区；末尾的分隔行只占行数，不登记任何点击面。

### 3.4 合并形态分类

| 形态 | 含义 | 适用 |
| --- | --- | --- |
| 列表合并 | 组头下按顺序显示每个调用 | 大多数工具 |
| 快照合并 | 组头下只显示**最后一次**调用，组头标注更新次数 | 状态快照类工具 |
| 不合并 | 每个调用/块独立显示，中间空一行 | `ask`、`wait_agent`、`change_directory`、系统事件、消息级块 |

### 3.5 工具折叠摘要组（Tool Summary Collapse）

完整设计与逐项边界决策见 `docs/feature/lx-tool-summary-collapse/design.md`。

在 §3 的同名合并之上再加一层「过程段」折叠：把相邻的探索/执行步骤压成 **1 行压暗摘要**，需要审阅或交互的步骤原样保留。

**纳入与排除**

| 类别 | 步骤 | 行为 |
| --- | --- | --- |
| 纳入折叠 | `read` / `search` / `web_search` / `curr_time` / `exec_command` / `write_stdin` / MCP（含 resources 桥接）/ 未知工具 | 计入摘要组 |
| 条件纳入 | 未手动展开的 `Thought`（`PartKind::Reasoning`），且与至少 1 个可折叠工具相邻；**夹在可折叠工具之间的短非结构化过程独白**（`PartKind::Text`，非流式末尾、非空行数 `<= 2`、字符数 `<= 220`、无标题/列表/代码块/表格/引用/流程图干线） | 思考计入摘要头（`Thought for 900ms`）；短独白折叠态不污染摘要头计数，展开态按 `style::muted()` 压暗渲染并共享 `chat_summary_expanded_bg()` 浅灰底 |
| 保持展开（打断分组） | 首句方向说明、多行/结构化关键发现与末尾/非折叠工具前的助手正文 `Text`、`edit`、`write`、`ask`、`update_todo`、`change_directory`、全部子 agent 工具（`spawn_agent` / `send_input` / `interrupt_agent` / `resume_agent` / `wait_agent` / `close_agent` / `list_agents` / `cancel_agent_input`） | 各自成块，不进入摘要组，并把过程段切成两段 |

- 门槛：组内 **>= 1** 个可折叠工具即折叠（`» Ran 1 shell command`），不需要满 2 个调用。
- 尾部 `Thought` 吸收：未手动展开且前序无挂起短独白时，紧随可折叠工具之后的 `Thought`（流式中或已完成）立即并入组尾，避免先在折叠行下方跳出再被下一工具吸回导致滚动条抖动；手动展开的思考块或紧跟挂起短独白后的思考块保持独立。
- 组锚点是组内首个可折叠工具的 `call_id`，展开态存 `LxChat::detail_expanded` 的 `summary:<call_id>` 槽；组内思考的展开态走原有 `thinking_toggled`。

**摘要文案**

- 行首固定 2 列压暗前缀（Option I，与 `● ` / `■ ` 左槽位对齐）：折叠态 `» `（`SUMMARY_COLLAPSED_PREFIX`），展开态 `« `（`SUMMARY_EXPANDED_PREFIX`）。
- 组内按固定语义顺序拼接非零分句（`, ` 连接，首分句首字母大写）：Thinking → Read → Search → WebSearch → MCP（按 server 首现保序）→ Shell → Other/Unknown。
- 运行中为进行时并在句尾加 `…`（`» Running 1 shell command…`、`» Called codebase-memory-mcp, running 1 shell command…`）；全部完成后切过去时（`» Ran 1 shell command`）。
- 异常绝不隐藏，句尾按语义色追加：`· N failed`（红 `style::agent_fail()`）、`· N interrupted`（黄 `style::agent_warn()`）、`· N cancelled`（`style::muted()`）；分隔符恒 `muted`。
- 最多 3 个物理行（`MAX_SUMMARY_LINES = 3`）：第 2、3 行采用 2 列悬挂缩进，优先按词/后缀边界自然折行；超 3 行时末尾异常状态后缀保底在第 3 行最末尾不省略，仅裁切前置步骤并在后缀前补 `…`；`width == 0` 占 0 行、不登记点击面。

```text
» Ran 3 shell commands
» Thought for 901ms, read 3 files, searched for 2 patterns · 1 failed

« Ran 1 shell command
■ Run command · Exited 0 · 241ms
  ├─ $ cargo check
  └─ Finished `dev` profile ...
```

**展开与收起**

- 只有点击落在实际文字列才切换（行尾空白不可点），命中区间等于绘制出的显示列宽（含行首 2 列 `» ` / `« ` 前缀）；带选区拖拽释放只复制、不切换。
- 展开态保留顶部透明底摘要头 `« ...`（1..=3 行，折叠态与组外空行同样保持透明），**头与首个展开块之间不空行**，其下直接复用原有卡片与同名合并组（`■ Verb · N calls`）；组内块之间、组与组外块之间仍按 §2.4 空一行。
- **展开内容整行底色**：展开态下摘要头下方全部内容行（含组内块间空行、同名合并组 `  │` 分隔行以及组内二次展开的思考/命令/搜索子卡片）从内容区第 0 列铺满至滚动条左侧（滚动条列不铺），统一采用 `style::chat_summary_expanded_bg()`（`Indexed 235`）单层背景（保留单元格已有前景色、修饰符与显式子底色，不额外增减空行与缩进）；主对话、Subagent 详情页、BTW 线程、外部 Agent 详情页四处统一生效。
- 再次点击 `«` 收起，并同步清空该组区间内已置 `true` 的 `thinking_toggled`，整组干净收回。
- 折叠态下用户已手动展开的 `Thought` 留在组外继续可读；组本身展开时，组内相邻 `Thought` 稳定保留在组内，不会因点开内部思考被弹出。
- 主对话、Subagent 详情页、BTW 线程三处行为一致；展开状态只存内存，不落库、不改 `SCHEMA_VERSION`，切会话或 `/resume` 后默认全部折叠。
- 摘要组与子卡片折展统一由鼠标点击驱动（已移除消息列表 `Ctrl+O` 与 `Alt+↑/↓` 选卡快捷键）。

## 4. 工具清单

| 工具 | 单体标题 | 合并形态 | 合并键 | 实现位置 |
| --- | --- | --- | --- | --- |
| `read` | `■ Read · file` / `· folder · N files` / `· image` | 列表合并；路径 + 结果体行区间/行数 | `read` | `tool/file_summary.rs` |
| `search` | `■ Search · N matches` | 列表合并；组头可汇总命中 | `search` | `tool/search.rs` |
| `web_search` | `■ Web search · provider · 840ms` | 列表合并 | `web_search` | `tool/web_search.rs` |
| `edit` | `■ Edit` | 列表合并；组头汇总增删 | `edit` | `tool/file_diff.rs` / `file_summary.rs` |
| `write` | `■ Write` | 列表合并；组头汇总增删 | `write` | 同上 |
| `exec_command` | `■ Run command · Exited 0 · 241ms` | 列表合并；每调用保留退出状态 | `exec_command` | `tool/command.rs` |
| `write_stdin` | `■ Send input` / `■ Read command output` / `■ Stop command` | 列表合并；按显示动词分组 | `(write_stdin, 动词)` | `tool/command.rs` |
| `update_todo` | `■ Todo · 1/3 completed` | 顶部连续已完成 ≥ 3 条折叠（首行 `… N completed` ↔ `collapse`），其余条目原序常展；**快照合并**：只显示最新一次，组头 `· N updates` | `update_todo` | `tool/plan.rs` |
| `ask` | `■ Ask · N questions` | **不合并**；每次阻塞问答独立 | — | `tool/ask.rs` |
| `curr_time` | `■ Current time` | 列表合并 | `curr_time` | `tool/file_summary.rs` |
| `change_directory` | `■ Change directory`（可选 `· already in directory` / `· running` / `· failed`） | **不合并**；每次路径切换独立成卡，直接展开、不进入摘要组 | — | `tool/cwd.rs` |
| `spawn_agent` | `■ Spawn agent · status` | 列表合并 | `spawn_agent` | `tool/subagent.rs` |
| `send_input` | `■ Send agent input · status` | 列表合并 | `send_input` | `tool/subagent.rs` |
| `interrupt_agent` | `■ Interrupt agent` | 列表合并 | `interrupt_agent` | `tool/subagent.rs` |
| `resume_agent` | `■ Resume agent · status` | 列表合并 | `resume_agent` | `tool/subagent.rs` |
| `wait_agent` | `■ Wait agents · 条件` | **不合并**；每次等待独立 | — | `tool/subagent.rs` |
| `close_agent` | `■ Close agent` | 列表合并 | `close_agent` | `tool/subagent.rs` |
| `list_agents` | `■ List agents` | **快照合并**：只显示最新列表，组头 `· N updates` | `list_agents` | `tool/subagent.rs` |
| `cancel_agent_input` | `■ Cancel agent input · status` | 列表合并 | `cancel_agent_input` | `tool/subagent.rs` |
| MCP 工具 | `■ MCP · 840ms` | 列表合并；纯身份卡，无参数/结果 | `mcp` | `tool/mcp.rs` |
| MCP resources | `■ MCP · 840ms` | 与 MCP 工具同组同规则 | `mcp` | `tool/mcp.rs` |
| 未知工具 | `■ <tool name>` | 列表合并 | 完整工具名 | `tool/file_summary.rs` |

## 5. 各工具显示

### 5.1 `read`

单体：

```text
■ Read · file
  └─ src/event/mod.rs:12-40 · 29 lines
```

合并：

```text
■ Read · 3 calls
  ├─ src/event/mod.rs:12-40 · 29 lines
  │
  ├─ src/app/state.rs:1-20 · 20 lines
  │
  └─ src/main.rs:7 · 1 line
```

规则：

- 标题保留 `file` / `folder · N files` / `image` 状态；目录条目数照常显示。
- 标题下方**只显示一条路径**：路径、目录条目、图片路径都一样，不出现第二条内容行。
- 结果体确认后，路径后追加 `:start-end · N lines`（单行 `:start · 1 line`）；`range` 与 `read_lines` **只认结果体**，运行中/旧记录只显示路径，绝不拿参数 `offset`/`limit` 预估。
- 目录与图片不显示行区间；也不显示 `output limited`、`… N more lines`，不渲染读取结果正文。
- 路径超宽时**后缀优先保留**，路径自身单行尾部省略；后缀放不下时整段丢弃，只显示路径。
- 失败/中断：显示一条错误/中断原因（单行尾部省略），不显示路径与结果正文。
- `read` 没有可展开内容，不登记点击面。
- 合并后每个调用只保留自己的一条路径（带各自行区间），不扁平混合成多行参数。

### 5.2 `search`

单体：

```text
■ Search · 3 matches
  ├─ "fixme" in src
  └─ src/ui/main_content/lx/history.rs:42: // FIXME...
     … 2 more lines
```

合并：

```text
■ Search · 2 calls · 5 matches
  ├─ "fixme" in src · 3 matches
  │  └─ src/ui/main_content/lx/history.rs:42: // FIXME...
  │     … 1 more line
  └─ "todo" in docs · 2 matches
     └─ docs/standards/tui-design-requirements.md:120: TODO...
```

规则：

- 摘要节点为 `"pattern" in path`；没有 pattern 时退回路径。
- 命中行按 `path:line: text`，折叠态最多 2 行 + `… N more lines`（截断时为 `… N more lines [truncated]`）；展开铺开全部。
- 结果级截断不放标题或组头，统一在折叠提示行末尾追加 `[truncated]`。
- 组头命中合计取各调用 `summary.matches` 之和；未知时不写。

### 5.3 `web_search`

单体：

```text
■ Web search · exa · 840ms
  ├─ "rust tui"
  └─ Search result markdown...
     … 2 more lines
```

合并：

```text
■ Web search · 2 calls
  ├─ "rust tui" · exa · 840ms
  │  └─ Search result...
  └─ "ratatui" · tavily · 620ms
     └─ Search result...
```

规则：

- 组头不显示 provider/耗时，各调用首节点保留自己的 ` · provider · 耗时`。
- 查询块与结果块各自独立折叠；合并后仍按调用区分。
- 结果正文是压暗 Markdown，折叠 3 行 + `… N more lines`。

### 5.4 `edit` / `write`

单体（带 diff）：

```text
■ Edit
  ├─ src/a.rs (+5 -2)
  └─ 1 - old
     1 + new
```

合并：

```text
■ Edit · 2 calls · +8 -4
  ├─ src/a.rs (+5 -2)
  │  └─ 1 - old
  │     1 + new
  └─ src/b.rs (+3 -2)
     └─ …
```

单体（无 diff 的旧记录）：

```text
■ Edit
  └─ src/a.rs (+5 -2)
```

规则：

- 标题只写裸动词；文件头 `path (+A -R)`；计数未知时 `(?)`。
- 折叠态每文件最多 3 个新增/删除物理行；展开铺开全部 hunks、1 行上下文、`⋮` 分隔。
- 新增绿、删除红，底色从 `└─` 右侧 1 列空白起铺至行尾（单卡前 4 列、合并组前 7 列树连接符不铺底色）；文件头路径恒浅黄，展开不改色。
- 合并组头汇总全部调用的增删；同一文件被两次 `edit` 会出现两行。
- `edit` 与 `write` 不合并。

### 5.5 `exec_command`

单体：

```text
■ Run command · Exited 0 · 241ms
  ├─ $ cargo test
  └─ test one ... ok
     … 18 more lines
```

运行中：

```text
■ Run command · Running
  ├─ $ cargo test
  └─ open task panel · live output
```

合并：

```text
■ Run command · 2 calls · 1 running
  ├─ $ cargo check · Exited 0 · 1.2s
  │  └─ Finished `dev` profile ...
  └─ $ cargo test · Running
     └─ open task panel · live output
```

规则：

- 参数区恒为浅黄；输出区折叠 dim、展开为终端默认前景。
- 参数区与输出区各自独立折叠；合并后仍按调用独立。
- 进程存活时方块与动词橙黄；进程停止回绿；工具失败红、中断黄。
- 组头 `· N running` 只统计进程/调用非完成态，不替代每个调用的退出码。

### 5.6 `write_stdin`

单体：

```text
■ Send input
  ├─ $ ...
  └─ ...
```

合并：

```text
■ Send input · 2 calls
  ├─ $ ...
  └─ $ ...
```

规则：

- 显示动词由动作决定：`Send input` / `Read command output` / `Stop command`。
- 合并键包含显示动词；不同动词不合并，避免组头只能写一个动词。
- 输入预览与输出区各自折叠；`Read command output` 只显示命令快照，不跟随后台输出。

### 5.7 `update_todo`

默认折叠顶部连续已完成段（≥ 3 条），其余所有条目（含穿插的已完成项）按原始顺序直接展示：

```text
■ Todo · 3/6 completed
  └─ … 3 completed
     [~] Verify process cleanup
     [ ] Review terminal display
     [ ] Add regression tests
```

快照合并：

```text
■ Todo · 3 updates · 3/6 completed
  └─ … 3 completed
     [~] Verify process cleanup
     [ ] Review terminal display
     [ ] Add regression tests
```

规则：

- 连续 `update_todo` 是同一清单的状态快照，组内只显示最后一次快照，组头写 `· N updates`；仅在存在已结算非空快照时附加完成计数（`X/Y completed`），运行态不重复拼接状态词。
- 顶部连续已完成项（第一个未完成项之前的 `[x]`，含全部完成场景）达到 3 条及以上时默认折叠为首行 `… N completed`；不足 3 条以及其后的所有条目（含穿插已完成项、进行中与待办）全部按模型原始顺序直接展示。
- 点击首行 `… N completed` 原位展开顶部已完成项并把首行切换为 `collapse`；仅点击 `collapse` 行收起，Todo 条目本身不响应点击；顶部连续已完成项不足 3 条（含 0 条）时不显示摘要行也不登记点击面。
- 单条步骤最多折行 2 行，超出在第二行用 `…` 截断；保持中英文词边界、中文避头点与零宽组合符保护；续行额外缩进 4 列与标记正文对齐（总前缀 9 列）；极窄屏退回无悬挂缩进。
- 接收参数/等待/运行中（`InputStreaming` / `Pending` / `Running`）且尚未结算时，标题显示 `■ Todo · receiving input` / `pending` / `running`，绝不回落展示裸参数 JSON。
- 空清单固定显示 `Todo cleared`，不显示完成计数。

### 5.8 `ask`

不合并。单体：

```text
■ Ask · 2 questions
  ├─ Q1: 你要哪种布局？
  │  A1: 双栏
  └─ Q2: 深色还是浅色？
     A2: 深色, 用青色
```

规则：

- 每次 `ask` 是阻塞交互，问题编号与答案状态属于该次调用；连续 ask 各自成块，中间空一行。
- 运行中只写 `waiting for you`，不解析、不猜题数。
- 不显示 preview 字符画。
- 标题状态 `N questions`；整块一个 Body 点击面，展开前后行数不变时不登记。

### 5.9 `curr_time`

单体：

```text
■ Current time
  └─ <摘要路径或状态>
```

合并：

```text
■ Current time · 2 calls
  ├─ <摘要>
  └─ <摘要>
```

规则：

- 无路径时按普通工具兜底：一行状态词或空 `└─`。
- 合并键 `curr_time`；列表合并。

### 5.10 子 agent 控制工具

动词：

| 工具 | 动词 |
| --- | --- |
| `spawn_agent` | Spawn agent |
| `send_input` | Send agent input |
| `interrupt_agent` | Interrupt agent |
| `resume_agent` | Resume agent |
| `wait_agent` | Wait agents |
| `close_agent` | Close agent |
| `list_agents` | List agents |
| `cancel_agent_input` | Cancel agent input |

单体 `spawn_agent`：

```text
■ Spawn agent · running
  ├─ explorer · 调查事件流
  └─ Report: ...
```

合并 `spawn_agent`：

```text
■ Spawn agent · 2 calls
  ├─ explorer · 调查事件流
  │  └─ Report: ...
  └─ executor · 修改存储层
     └─ Report: ...
```

`wait_agent`（**不合并**，每次等待独立成卡）：

```text
■ Wait agents · 2 targets · all · until done
  ├─ ■ explorer · completed
  └─ ■ executor · running

■ Wait agents · 1 target · any · until done
  └─ ■ explorer · running
```

规则：

- 目标行是链接，点击打开 Agents 面板并定位；链接偏移按每张卡自己的树体重新计算。
- `spawn_agent` / `send_input` / `resume_agent` / `cancel_agent_input` 的状态在首节点尾部；`wait_agent` 的等待条件在首节点尾部；`close_agent` 无状态。
- `list_agents` 连续调用是状态快照：**快照合并**，只显示最新列表，组头 `· N updates`。
- 其他子 agent 工具列表合并；`spawn_agent` 重复调用是多个独立委派，不折叠。
- `wait_agent` 退出列表合并：等待目标集合与条件属于每次调用自己的语义，合并会丢失“这一次等了谁”；连续等待之间走普通块间空行。
- `wait_agent` 不用呼吸动画，目标状态只用静态绿/黄/红。

### 5.11 MCP 工具与 resources

MCP 卡片是**纯身份卡**：只回答“哪个 server、调了哪个 tool、花了多久、有没有图片、失败原因是什么”，**不显示参数与结果正文**，也不可展开。

单体成功：

```text
■ MCP · 120ms
  └─ filesystem · read_file
```

单体带图片：

```text
■ MCP · 120ms · 1 image(s)
  └─ filesystem · read_file
```

单体失败/中断（不写耗时）：

```text
■ MCP
  ├─ filesystem · read_file
  └─ failed: server not connected
```

合并：

```text
■ MCP · 2 calls
  ├─ codegraph · 38ms
  │  └─ codegraph_explore
  │
  └─ codebase-memory-mcp · 38ms
     └─ list_projects
```

规则：

- 标题动词固定为 `MCP`；状态为耗时与图片数。失败/中断不写耗时，标题与首节点连接符走语义色。
- 单体身份行 `server · tool`：server 浅黄（`chat_tool_param()`），` · ` 用次要信息色（`agent_step_detail()`），tool 名用正常文字色；身份行超宽时按普通树体规则折行，不做单行截断（超长 server/tool 有 512 字符安全上限）。
- 合并组内 server 是一级节点（承载耗时/图片状态），tool 是二级子节点；失败/中断原因行是 tool 的兄弟二级节点，恒单行尾部省略。
- **所有相邻 MCP 调用共用常量合并键 `mcp`**，不区分 server/tool；MCP resources 桥接工具 `list_resources` / `list_resource_templates` / `read_resource` 同组同规则。
- 不渲染参数、结果、图片元数据行、`… N more lines`、`[truncated]`，也不登记任何点击面；需要完整结果请查日志/调试输出。
- 调用体之间由合并组统一的分隔行承担空行（非末尾调用尾部一行 `  │`）。

### 5.12 `change_directory`

不合并、直接展示完整树体。单体：

```text
■ Change directory
  ├─ reason: fix workspace test
  ├─ from: ~/projects/lx-tui
  └─ to: ~/projects/opencode-v2
```

未变更目录且无 `reason`：

```text
■ Change directory · already in directory
  ├─ from: ~/projects/lx-tui
  └─ to: ~/projects/lx-tui
```

规则：

- 标题行只显示方块、动词 `Change directory` 与可选状态（`· already in directory` / `· running` / `· failed` 等），不拼接长路径参数。
- 树体直接展示、不折叠隐藏详情：存在 `reason` 时首行优先展示 `├─ reason: <reason>`（仅取首行，浅黄参数色 `style::chat_tool_param()`），随后按 `├─ from: <abbreviated_from>`、`└─ to: <abbreviated_to>` 使用 `style::muted()` 展示；运行中无结果详情时回退显示参数中的 `reason` 与 `to`；失败/中断时 `└─` 显示单行错误原因（`style::text()`）。
- 不参与同名合并分组（连续调用各自成卡）；按 B1 规则纳入 §3.5 工具折叠摘要组，展开后逐条展示。
- 无可展开内容（`has_more` 恒为 `false`），不登记点击面，无 `… N more lines`。
- 工具调用产生的 `CwdSwitchSource::Tool` 记录不进入 §6.7 系统事件时间线，避免与本卡片重复展示。

### 5.13 未知工具

```text
■ <tool name>
  └─ <摘要或状态>
```

- 动词位置显示原始工具名；正文走普通工具摘要。
- 合并键为完整工具名；两个不同未知工具不合并。

## 6. 非正文块

| 块 | 单体显示 | 合并形态 |
| --- | --- | --- |
| 用户消息 | `> 文本`，可带附件引用树 | 不合并 |
| 助手正文 | `● Markdown` | 不合并 |
| 思考块 | `● Thinking` / `● Thought · 6.3s` | 不合并 |
| 工具调用 | 见 §4–§5 | 见 §3 |
| 本地命令卡片 | `■ You run command · exit 2 · 1.2s` | 不跨消息合并 |
| 消息底部通知 | `◆ Failed` / `◆ Interrupted` + 原因 | 不合并 |
| 统计行 | `模型 · 2.9k in · 307 out · 115.6 tok/s · 2.7s` | 不合并 |
| 附件/生成图片引用树 | `├─ Image (preview): ...` | 不合并 |
| 子 agent 汇报块 | `▲ Subagent report · completed` | 不合并 |
| `Rewind` | `◆ Rewind` + 描述 | 已有 `xN` 合并 |
| `Context compacted` | `◆ Context compacted` + 元信息 + 摘要 | 不合并 |
| `Context update` | 折叠态 `◆ Context update · Directory/Model/Reasoning` + `└─ <单行摘要>`；整卡可点展开 `├─ <完整摘要>` + `└─ prompt inject:`（去 XML 外壳压暗正文） | 不合并（逐条独立；锚定模型卡紧随宿主用户消息，Agent 成功切目录原位替换） |
| `Model switched`（旧无锚点记录） | `◆ Model switched` + 元信息 + 跃迁链 + 提示词 | 兼容旧会话 `xN` 合并 |
| `Session moved` | `◆ Session moved` + 跃迁链 + 提示词 | 仅 `Move` 来源 |
| `Recap` | `◆ Recap` + 元信息 + 摘要 | 不合并 |
| 运行中 compact | `◇ Compacting context... · 3s` | 唯一 |
| 运行中 recap | `◇ Generating recap... · 3s` | 唯一 |
| 置顶用户消息行 | `> <摘要>` | 不合并 |

### 6.1 思考块

```text
● Thinking
  └─ 正文...
```

完成：

```text
● Thought · 6.3s
```

- 折叠态只显示头部（流式期间不触发正文排版与快照重建）；展开显示压暗 Markdown 正文（流式生成期间点击展开同样实时流式渲染，走增量 Markdown 前缀缓存，完成后保持展开直至手动收起）。
- 圆点与文案折叠态暗烟粉 `#a6748a`，展开态柔烟玫瑰粉 `#d48aa8`（见 §2.2）。
- 不合并；连续思考块各自独立。

### 6.2 本地命令卡片

```text
■ You run command · exit 2 · 1.2s
  ├─ $ cargo test
  └─ error[E0308]: mismatched...
     … 18 more lines
```

- 与工具命令卡片同一套树体与折叠；参数区恒浅黄，输出区折叠 dim、展开默认前景。
- 每条消息最多一个 `message.shell`；不跨消息合并。

### 6.3 消息底部通知

```text
◆ Failed
  └─ no error details provided
```

```text
◆ Interrupted
  └─ interrupted before completion
```

- 固定枚举标题，只有红/黄两档；原因行连接符用供应商灰 + 加粗。
- 每条消息最多一条通知；不合并。

### 6.4 统计行

```text
gpt-5 · 2.9k in · 307 out · 115.6 tok/s · 2.7s
```

- 助手消息末尾，流中不显示；无用量/耗时时不显示。
- 宽度不足依次隐藏 `in+out` → 模型名 → `tok/s`，最后对时长尾部省略。
- 不合并。

### 6.5 附件与生成图片引用树

```text
├─ Image (preview): foo.png  [Download original]
└─ File: src/main.rs
```

- 用户消息下引用文件/文件夹/图片/技能；助手消息下生成图片带预览与下载按钮。
- 预览文件名与已下载按钮需按住 Ctrl/Cmd 点击。
- 每条消息一棵引用树；不合并。

### 6.6 子 agent 汇报块

```text
▲ Subagent report · completed
  ├─ explorer · compact 的触发点
  └─ Report:
     report body...
     … 8 more lines
```

- 状态：completed / failed / cancelled；失败红、取消黄。
- 折叠预览 2 行；展开每次追加 24 行；压暗 Markdown。
- 同一消息内多份汇报各自独立，不合并。

### 6.7 系统事件卡片

共用结构：`◆ <标题>` + 常显元信息 + 可折叠正文。

`Rewind`：

```text
◆ Rewind
  └─ Conversation undone; restored files.
```

连续撤销提示合并：

```text
◆ Rewind x3
  └─ <最后一条描述>
```

- 已有 `xN` 合并；描述取最后一条；不进一步合并。

`Context compacted`：

```text
◆ Context compacted
  ├─ model: gpt-5 · 10:42
  ├─ covered sequence 0–7
  └─ summary...
```

- 每个检查点独立；**不合并**（每条摘要都要独立展开）。

`Model switched`：

```text
◆ Model switched
  ├─ model: gpt-5 (high) · 10:42
  ├─ instructions: core/model
  └─ switched A -> B -> A
     injected prompt...
```

连续切换合并：

```text
◆ Model switched x2
  ├─ ...
  └─ switched A -> B -> A
```

- 已有 `xN` 合并；保留完整跃迁链，不退化；正文是最后一次注入提示词。
- 不进一步合并。

`Working directory`：

```text
◆ Working directory
  ├─ cwd: ~/projects/opencode-v2 · 14:25
  ├─ switched ~/projects/lx-tui -> ~/projects/opencode-v2
  └─ <system-update>
     ...
     … 6 more lines
```

连续切换合并：

```text
◆ Working directory x2
  ├─ cwd: ~/projects/opencode-v3 · 14:26
  ├─ switched ~/projects/lx-tui -> ~/projects/opencode-v2 -> ~/projects/opencode-v3
  └─ <system-update>
     ...
```

- 仅消费手动 `/cd` 产生的 `CwdSwitchSource::User` 记录；模型调用 `change_directory` 产生的 `CwdSwitchSource::Tool` 记录从系统时间线卡片排除（由 §5.12 工具卡片独立渲染）。
- 常显元信息为目标目录与时间（`cwd: ... · HH:MM`）及完整跃迁链（`switched A -> B -> C`）；正文为最后一次注入的 `<system-update>` 文本，按压暗 Markdown 折叠/展开（点击正文切换）。
- 连续紧邻的 `User` 目录切换合并为 `◆ Working directory xN`（遇到消息、`Tool` 切换或其他时间线条目立即停止合并）；不进一步合并。

`Recap`：

```text
◆ Recap
  ├─ model: gpt-5 · 10:42
  ├─ Next: ...
  └─ summary...
```

- 每条 recap 独立；不合并。

### 6.8 运行中占位行

```text
◇ Compacting context... · 3s
```

```text
◇ Generating recap... · 3s
```

- 单行，空心菱形；耗时按秒刷新。
- 同一时间最多一个；完成后由对应系统事件卡片替换。

## 7. 合并算法

```text
for step in message.steps:
  if step is Tool:
    if previous is same group key and groupable:
      append to group
    else:
      close previous group; start new group
  else:
    close previous group; emit part block
```

- 组大小 >= 2 才渲染组头；否则按单体。
- 快照合并工具（`update_todo` / `list_agents`）在组内只保留最后一次调用的正文，组头计数为调用次数。
- 不合并工具（`ask` / `wait_agent` / `change_directory`）遇到同种调用也各自成块。
- 非工具块不参与工具分组。
- 组合并键在 `write_stdin` 上为 `(name, display verb)`；MCP 工具与 resources 桥接工具统一为常量 `mcp`。

## 8. 几何与命中

- 组头块 1 行，不可点击。
- 每个调用体一个独立块；组内连续放置，不插入 `snapshot::spacer()`。
- 列表合并组的非末尾调用体尾部多 1 行 `  │`（计入该块行数与滚动几何），分隔行不属于任何点击面。
- 调用体的点击面、折叠 hover 区、agent 链接偏移都相对**该调用体块首**，不含组头与分隔行。
- `read` 只有一条路径，不登记点击面；MCP 身份卡不显示参数/结果，也不登记点击面。
- `rows` / `draw` / 命中 / 滚动条 / 置顶行全部读同一份 `history::snapshot`，禁止在绘制路径另算行数。

## 9. 新增工具时的更新清单

新增工具必须同时完成：

- [ ] 在 §4 表格增加一行：工具名、单体标题、合并形态、合并键、实现位置。
- [ ] 在 §5 增加单体示例、合并示例与折叠规则。
- [ ] 明确状态文字：运行中 / 完成 / 失败 / 中断 / 取消。
- [ ] 明确是否有可展开内容、点击面范围、折叠提示。
- [ ] 明确合并形态：列表合并 / 快照合并 / 不合并，并写理由。
- [ ] 若新增字形或颜色，先更新 `ui::text::agent` / `ui::style`，再更新本文。
- [ ] 同步检查 `tui-design-requirements.md` 与 `project-directory-structure.md`，避免两处描述冲突。

## 10. 相关文档

- `docs/feature/lx-tool-call-grouping/design.md`：合并与 `read` 单条路径的详细设计与待确认项。
- `docs/feature/lx-tool-summary-collapse/design.md`：工具折叠摘要组的纳入/排除、文案、展开态与缓存/锚点设计。
- `docs/feature/mcp-identity-card-and-group-spacing/design.md`：MCP 身份卡、`read` 行数与合并组分隔行的详细设计。
- `docs/feature/lx-tool-call-grouping/task.md`：实施步骤与测试矩阵。
- `docs/standards/tui-design-requirements.md`：lx 聊天区的完整交互与视觉规范。
- `docs/feature/lx-file-tool-diff/design.md`：文件 diff 卡的历史设计（其旧合并卡描述已被本文取代）。

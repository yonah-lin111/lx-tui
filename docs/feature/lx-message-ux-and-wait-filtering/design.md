# `lx` 消息列表流图悬挂缩进、回到底部窄宽保底、`wait` 过滤与卡片精简设计文档

> 状态：**已完成全部 7 项需求实现、端到端验证及代码评审 P1–P3 修复（待用户验收并确认是否合并至 `dev`）**
> 关联文档：[task.md](task.md) · [review.md](review.md) · [verification.md](verification.md)
> 目标目录：`docs/feature/lx-message-ux-and-wait-filtering/`

---

## 1. 背景与目标

本次优化聚焦于 `src/ui/main_content/lx/` 及其关联事件/状态层的 7 项体验打磨（首期 5 项 + 增补需求六/七合并演进为统一有序待生效队列；经与用户确认，右侧 `Todo` item 缩进本次不做修改）：

1. **消息列表箭头与树形分支前缀悬挂缩进（`src/ui/markdown_render/`）**：
   - **现状**：`markdown_render.rs` 仅给列表项（`• ` / `1. ` / `[ ] `）和引用（`> `）设置了悬挂缩进 `hang`；普通段落行、列表内流图续行以及围栏拆壳后的非框图流图（`diagram::render_unwrapped_diagram`）均构造 `hang = 0`，软折续行直接顶回第 0 列（或退回列表 `cont_indent`，压在 `├─>` / `└─>` / `->` 正下方），破坏逻辑链与树形回复的可读性。
   - **目标**：自动识别行首树形分支（`├─>` / `└─>` / `├─` / `└─` 及任意多 `─` 变体，可带前导空白与多层 `│  ` 竖干）与箭头前缀（`-> ` / `→ `），折行续行严格对齐符号后的正文起始列；`├─` / `├─>`（及其前导 `│`）的续行自动补齐等宽 `│` 竖干，`└─` / `└─>` / `->` / `→` 续行使用纯空白填充；闭合框图与围栏代码块保持原样；窄屏保留最小正文列宽保护。

2. **回到底部按钮在小宽度下永不隐藏（`src/ui/main_content/lx/chat_bar.rs`）**：
   - **现状**：聊天栏遵循 `loading > 回到底部` 优先级，`loading` 最大占容器宽度的 `3/4`，而 `jump_rect(bar)` 只判断 `bar.width >= 17` 就返回完整 `↓ jump to bottom`（宽 16 列 + 右留白 1 列），导致中等偏窄宽度（如 `bar.width ∈ [17, 68]` 且正在 `loading`）下 `loading_end >= button.x` 直接把整个回到底部按钮隐藏掉（甚至未降级成纯箭头 `↓`）；同时 `jump_bottom_rect` 未计入 `loading` 竞争，存在命中与绘制口径漂移风险。
   - **目标**：需要显示回到底部按钮（未跟随底部）时，始终保证按钮可见——空间充足显示 `↓ jump to bottom`，与 `loading` 冲突或宽度不足时自动降级为紧凑 `↓` 并反向约束左侧 `loading` 的最大宽度预算；绘制与 `jump_bottom_rect` 点击命中共享同一布局计算函数。

3. **`wait_agent` 与 `hybrid_agent(action="wait")` 空 `targets` 过滤已完成旧 agent（`src/event/chat/subagent/wait.rs`、`src/chat/agent/exec/subagent/settle.rs`、`src/app/update/chat/subagent_cards.rs`、`src/event/chat/hybrid/`、`src/app/update/chat/hybrid.rs`）**：
   - **现状**：
     - 内置子代理 `wait_agent` 省略/空 `targets` 时，工具层收集全量严格后代，运行期卡片刷新（`subagent_cards.rs`）也同步全量严格后代，导致前面轮次已完成且报告已交付的旧 subagent 每次 `wait_agent` 都会重复显示并返回。
     - 外部 ACP agent `hybrid_agent(action="wait")` 省略/空 `targets` 时，同样拉取全量内存/DB 会话记录且没有“报告已通过 wait 交付”标记，已完成且之前等过的旧外部 agent 会反复出现在后续 `wait` 中。
   - **目标**：空 `targets` 全量等待时，内置 `wait_agent`（含 TUI 与 headless）与外部 `hybrid_agent(action="wait")` 在工具结算层与运行期 UI 卡片层同步过滤“已完成且本轮结果已交付、当前无新活动”的旧 agent；当旧 agent 被重新唤醒并投入使用（`running` / `queued` / 产生未交付新结果）时立即重新纳入显示与等待；显式指定 `targets` 时仍尊重调用方点名语义。

4. **Plan 卡片隐藏底部 `explanation` 文字（`src/ui/main_content/lx/history/tool/plan.rs`）**：
   - **现状**：`plan::nodes` 在全部 `[x]` / `[>]` / `[ ]` 步骤之后额外追加了一行灰色的 `explanation` 文本，在界面上显得冗余。
   - **目标**：移除 Plan 卡片底部的 `explanation` 渲染行，仅显示标题进度与计划步骤列表；保持模型侧 `format_plan` 输出与 `PlanSnapshotView` 数据结构不变。

5. **连续模型 / 权限 / 工作目录切换卡片收敛为单跳 `a -> b`（`src/ui/main_content/lx/history/{model_switch,permission_switch,cwd_switch}.rs`、`src/ui/text.rs`、`src/ui/text/sandbox.rs`）**：
   - **现状**：连续多次切换时，标题显示 `Model switched x11`（及 `Permission switched xN` / `Working directory xN`），且元信息行把中间每一次切换拼成长链 `switched A -> B -> C -> ...`，占用多行非常冗余。
   - **目标**：连续合并卡标题去掉冗余的 `xN` 计数，统一显示 `Model switched` / `Permission switched` / `Working directory`；跃迁元信息行仅保留首尾单跳 `switched <初始 a> -> <最终 b>`（回环 `a -> b -> a` 保留卡片并显示 `switched a -> a`）；底部折叠正文保持显示最后一条记录真实的 `injected_prompt`。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属模块 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | 消息列表 Markdown | **悬挂缩进前缀识别范围** | 识别行首（允许前导空白与任意层 `│  ` 竖干）的 `├─>`、`└─>`、`├─`、`└─`（含多 `─` 变体）及 `-> `、`→ ` | 覆盖普通消息正文、列表内续行与拆壳流图；**不**影响闭合框图（`┌...┐`/`│...│`）与真实围栏代码块；行中 `A -> B` 不拆行、不缩进 |
| Q2 | 消息列表 Markdown | **软折续行左侧填充字符** | `├─` / `├─>`（含前导 `│`）续行在对应列补齐 `│` 竖干；`└─` / `└─>` / `->` / `→` 续行使用纯空白对齐正文起始列 | 竖干与首行 `├` / `│` 严格同列；续行正文与首行前缀后的第一个正文字符严格同列 |
| Q8 | 消息列表 Markdown | **续行竖干配色与极窄保护** | 树形/箭头符号与续行补齐的 `│` 保持正文前景 `style::text()`；正文可用宽 `< 4` 列时停止追加悬挂缩进 | 避免破坏现有流图配色与单测基线；防止窄屏把续行正文压成 1 列竖排 |
| Q3 | lx 聊天栏 | **回到底部按钮窄宽保底策略** | 未在底部时回到底部按钮**永不因窄宽度或 `loading` 隐藏**；空间够显示 `↓ jump to bottom`，与 `loading` 冲突或窄宽度下自动降级为 `↓` 并反向压缩 `loading` 预算 | `draw` 与 `jump_bottom_rect` 共享同一几何求解器；极端窄至 `bar.width >= 1` 仍渲染并可命中 `↓` |
| Q4 | Subagent & External | **`wait` 过滤生效层面与显式目标语义** | 空 `targets` 全量等待在**工具结算层 + 运行期 UI 卡片回填层**同步过滤；显式指定 `targets` 尊重调用方点名，已完成目标仍照常返回与展示 | 避免仅 UI 隐藏导致模型上下文仍被旧 agent 报告刷屏；过滤后为空时立即返回 `agents: []` |
| Q5 | Subagent & External | **“重新唤醒并使用”精确判定** | 按**正在运行 / 有排队任务 / 有未交付新结果**判定；仅 `resume` 停在 `idle` 尚未 `send_input` / `send` 发任务时不纳入全量 `wait` | `WaitMode::Any` 不会被刚 `resume` 的空转 `idle` 误触发提前结算；发新任务后立即纳入显示 |
| Q10 | Subagent & External | **空结果兜底与 External 同步范围** | 过滤后无活跃/未交付目标时立即返回空 `agents: []`，UI 卡片沿用现有空列表兜底；**同步修改 `hybrid_agent(action="wait")`** | 不改变数据库 Schema（无需迁移版本号） |
| Q6 / Q9 | 系统切换事件卡 | **连续切换卡片收敛与回环处理** | `Model switched` / `Permission switched` / `Working directory` 三类卡片统一去掉标题 `xN`，跃迁行精简为 `switched <首条 from> -> <末条 to>`；`a == b` 保留卡片显示 `switched a -> a`；折叠正文保留末条真实 `injected_prompt` | 不修改数据库记录与上下文装配；连续合并分组逻辑（`timeline.rs`）不变，仍只占一张卡 |
| Q7 | Plan 卡片 & Todo | **Plan 底部文字 & Todo 缩进范围** | Plan 卡片隐藏底部 `explanation` 灰字行（仅保留标题与步骤列表，不影响 `format_plan`）；**右侧 `Todo` item 缩进本次不修改** | 明确排除 `src/ui/right_panel/todo/` 的一切改动 |

---

## 3. 总体架构、模块影响面与 1000 行红线预算

经 `wc -l` 实测，涉及修改的生产文件行数及预算如下（单文件上限严格 ≤ 1000 行，超出风险点提前按职责拆子模块）：

| 文件路径 | 当前行数 | 预计增量 | 变更职责与超限管控 |
|---|---|---|---|
| `src/ui/markdown_render/hang_prefix.rs` *(新增)* | 0 | +180 | 独立承载行首树形/箭头前缀解析（`parse_tree_hang_prefix`）、续行前缀构造（`cont_prefix` 把 `├` 转 `│`、其余转空格）与窄宽降级策略，避免把 `markdown_render.rs`（901 行）与 `diagram/mod.rs`（981 行）撑爆 1000 行 |
| `src/ui/markdown_render.rs` | 901 | +30 | `MdLine` 增加 `cont_prefix: Option<Vec<(String, Style)>>`（或 `Option<String>`）；在普通段落与列表内续行接入 `hang_prefix::build_line`（总行数 ~931 ≤ 1000） |
| `src/ui/markdown_render/wrap.rs` | 137 | +55 | `wrap_md_line_inner` 支持 `cont_prefix` 与 `MIN_HANG_BODY_WIDTH = 4` 窄宽退避保护，续行按 `cont_prefix` 补齐 `│` 竖干或等宽空白，且超链接列偏移基于首行/续行正文起点正确同步 |
| `src/ui/markdown_render/diagram/mod.rs` | 981 | +8 | `render_unwrapped_diagram` 非框图行调用 `super::hang_prefix::build_plain_line(clean, style::text())`，仅增 ≤ 8 行，总行数 ~989 ≤ 1000 |
| `src/ui/main_content/lx/chat_bar.rs` | 895 | +55 | 新增纯几何布局函数 `resolve_bar_layout(bar, lx)`，统一求解回到底部按钮矩形（完整/紧凑 `↓`）与左侧 `loading` 允许的最大宽度；`draw` 与 `jump_bottom_rect` 共用同一函数（总行数 ~950 ≤ 1000） |
| `src/event/chat/subagent/wait.rs` | 466 | +55 | 新增 `is_wait_all_candidate` 过滤器，空 `targets` 仅纳入 running / queued / 有未投递 `pending_reports` 的严格后代；`settle_wait` 对显式与过滤后的 `targets` 正常结算并标记报告已投递 |
| `src/chat/agent/exec/subagent/settle.rs` | 677 | +45 | headless `wait` 空 `targets` 与 TUI `wait.rs` 使用完全一致的活跃/未投递过滤规则 |
| `src/app/update/chat/subagent_cards.rs` | 284 | +35 | 运行期 `wait_agent`（空 `targets`）卡片实时回填只纳入活跃（`Running` / `queued_count > 0`）或有未交付报告的严格后代，避免把已完成的旧 run 写进正在等待的卡片 |
| `src/app/state/lx/agents.rs` *(核查)* | — | ±10 | 如需区分某个 `SubagentRunView` 是否有未交付报告/刚完成待等，补轻量只读投影字段（不改动持久化表） |
| `src/event/chat/hybrid/mod.rs` | 923 | +25 | `ExternalRunHandle` 新增 `report_delivered: bool`；`HybridRuntimeStore` 新增 `delivered_final_runs: HashSet<String>`（或 `undelivered_final_runs: HashSet<String>`）追踪“本会话已完成但尚未通过 `wait` 交付结果”的外部实例（总行数 ~948 ≤ 1000） |
| `src/event/chat/hybrid/wait.rs` | 506 | +65 | 空 `targets` `collect_all_session_targets` 仅收集正在运行（含 `pending_spawns`）或结果尚未通过 `wait` 交付的外部实例；`settle` 返回结果时将非运行态目标标记为已交付；显式 `targets` 仍可随时查历史记录 |
| `src/event/chat/hybrid/lifecycle.rs` | 608 | +12 | `send` 重置 `report_delivered = false` 并从已交付集合移除；`interrupt` / `stop` 产生新终态时标记为未交付等待一次结算（若用户手动停则按终态规则处理） |
| `src/event/chat/hybrid/stream.rs` | 876 | +15 | `TurnFinished`（成功进入 `Idle` 或失败进入 `Failed`）及进程异常退出时置 `report_delivered = false` / 加入未交付集合，并同步投影到 `ExternalAgentRunView` |
| `src/event/chat/hybrid/spawn_resume.rs` | 971 | +12 | `spawn` 初始化 `report_delivered = false`；`resume` 恢复到 `Idle`（尚未 `send`）时保持 `report_delivered = true`（确保仅 `resume` 未 `send` 不出现在全量 `wait` 中，总行数 ~983 ≤ 1000） |
| `src/app/state/lx/external.rs` *(核查)* | — | +8 | `ExternalAgentRunView` 增加 `wait_pending_delivery: bool`（纯内存只读投影，不落库）供运行期卡片刷新判断是否需要显示刚结束待交付的外部 agent |
| `src/app/update/chat/hybrid.rs` | 673 | +20 | 运行期 `hybrid_agent(action="wait")` 卡片实时回填：空 `targets` 仅填充 `status == Running || wait_pending_delivery` 的外部实例，不再把处于 `Idle` 且早已交付过的历史实例填进新 `wait` 卡片 |
| `src/ui/main_content/lx/history/tool/plan.rs` | 260 | -15 | 移除 `nodes` 尾部追加 `explanation_of(view)` 行及死代码 `explanation_of` |
| `src/ui/main_content/lx/history/model_switch.rs` | 102 | -12 | `transition_line` 仅输出首条 `from` -> 末条 `to`；`title` 不再拼 `xN` |
| `src/ui/main_content/lx/history/permission_switch.rs` | 74 | -10 | `transition_line` 仅输出首条 `from` -> 末条 `to`；`title` 不再拼 `xN` |
| `src/ui/main_content/lx/history/cwd_switch.rs` | 70 | -10 | `transition_line` 仅输出首条 `from` -> 末条 `to`；`title` 不再拼 `xN` |
| `src/ui/text.rs` & `src/ui/text/sandbox.rs` | 995 / — | ±6 | `model_switch_notice_title` / `permission_switch_notice_title` / `cwd_switch_notice_title` 统一返回基础标题（去掉 `x{count}`，避免死参数或直接简化调用） |

> - **数据库 Schema 零变更**：不新增表、不加列、不改 `SCHEMA_VERSION`。
> - **依赖方向合规**：`ui` 只读 `app::state`，不修改状态、不做 IO；`app` 不反向依赖 `ui` 或 `event`。
> - **无 `unwrap()` / `expect()`**，全部用户可见 TUI 文案保持全英文。

---

## 4. 需求一详细设计：lx 消息列表箭头与树形边框符号悬挂缩进

### 4.1 现状根因分析

1. `src/ui/markdown_render.rs:589-623`：
   - 非列表下：`let (line_indent, body) = (0, trimmed);`，随后 `MdLine::spans_with_links(0, spans, links)` 构造出 `indent = 0, hang = 0`；
   - 列表内：虽对 `diagram::is_diagram_line(trimmed)` 计算了 `extra` 并加到 `line_indent`，但：
     - `is_diagram_line` 不认识 `->` / `→`；
     - `hang` 仍为 `0`，软折续行只对齐到 `├─>` 符号正下方而非符号后的正文列。
2. `src/ui/markdown_render/diagram/mod.rs:416-418`：
   - 围栏拆壳后的非框图流图行直接 `MdLine::plain(0, clean, style::text())`（`indent = 0, hang = 0`），前导空格和树形符号在软折行后被 `wrap.rs:127` 吞掉，续行全部顶到第 0 列。
3. `src/ui/markdown_render/wrap.rs:64-131`：
   - 仅支持数字宽度 `hang: u16`（纯空格缩进），不支持在续行左侧绘制对应的 `│` 竖干字符；
   - 也没有在极窄宽度下的最小正文列宽退避保护。

### 4.2 数据模型与前缀解析规则（新建 `src/ui/markdown_render/hang_prefix.rs`）

#### 4.2.1 `MdLine` 扩展

在 `src/ui/markdown_render.rs` 中给 `MdLine` 增加可选的续行前缀字段：

```rust
pub struct MdLine {
    pub indent: u16,
    /// 悬挂缩进列宽（软折续行相对首行的额外缩进；若 `cont_prefix` 为 `Some`，
    /// 则 `hang` 等于 `display_width(cont_prefix)`，同时用于首行孤儿标记保护）。
    pub hang: u16,
    /// 软折续行在 `indent` 之后绘制的树形续干前缀（如 `"│   "` 或 `"  │   "`）；
    /// 为 `None` 时续行沿用纯空白缩进 `indent + hang`（列表/引用默认行为不变）。
    pub cont_prefix: Option<(String, Style)>,
    pub spans: Vec<(String, Style)>,
    pub links: Vec<MdLinkSpan>,
    pub table: Option<TableLineRef>,
    pub code: Option<CodeLineKind>,
}
```

> 设计要点：`cont_prefix` 使用 `(String, Style)` 而非复杂枚举，零额外堆分配开销（绝大多数普通行都是 `None`），且天然保留竖干样式（本次确认与正文一致用 `style::text()`，也便于未来按需调整）。

#### 4.2.2 前缀语法识别规则（`parse_tree_hang_prefix`）

给定已去除尾部空白的一行（在非列表下含前导空格；在列表内已由调用方拆出列表级缩进，传 `body` 含可选 `extra` 缩进）：

```rust
/// 识别行首树形分支 / 箭头前缀的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TreeHangPrefix<'a> {
    /// 首行前缀原文切片（如 `"  ├─> "`、`"  │ └─ "`、`"- >"`不命中、`"-> "`命中）。
    pub(super) raw_prefix: &'a str,
    /// 前缀后的正文切片（调用方继续走 `spans_and_links` 行内渲染）。
    pub(super) body: &'a str,
    /// 软折续行在 `line.indent` 之后绘制的等宽续干串（如 `"  │   "`、`"      "`）。
    /// 当全部为空格时为 `None`（直接由 `hang` 完成纯空白缩进，避免多余空白 span）。
    pub(super) cont_prefix: Option<String>,
    /// `raw_prefix` 的显示列宽（= 悬挂缩进 `hang`）。
    pub(super) hang_width: u16,
}
```

精确匹配状态机（按字符顺序消费，不依赖正则）：

1. **前导缩进与外层竖干循环**：
   - 消费任意个 `' '`（`cont` 追加等量 `' '`）。
   - 循环检查：若当前字符是 `'│'` 且紧随至少 1 个 `' '`（例如 `"│  "` 或 `"│ "`），消费 `'│'` 及后续空格（`cont` 追加 `'│'` 与等量空格）；注意若该行是闭合框图行（已先由 `diagram::is_box_frame_line(trimmed)` 拦截）绝不进入本函数。
2. **核心分支 / 箭头标记（必选其一）**：
   - **树形分支**：
     - 起始字符为 `'├'` 或 `'└'`；
     - 紧跟 ≥ 1 个 `'─'`；
     - 可选 1 个 `'>'`（覆盖 `├─>`、`└─>`、`├──>`、`└──>` 与 `├─`、`└─`、`├──`、`└──`）；
     - 紧跟 ≥ 1 个 `' '`（避免误伤紧贴连画的框线字符）。
     - 续行映射规则：
       - 若起始字符是 `'├'`：`cont` 对应位置写 `'│'`，其余 `'─'` / `'>'` / 空格全部写 `' '`；
       - 若起始字符是 `'└'`：整个标记与空格全部写 `' '`。
   - **箭头前缀**：
     - 匹配 `"->"` 或 `"→"`，后跟 ≥ 1 个 `' '`（覆盖 `-> foo`、`  -> foo`、`→ foo`、`  │ -> foo`）；
     - 续行映射规则：箭头与空格全部写 `' '`（外层已消费的 `'│'` 仍保留为 `'│'`）。
3. **正文非空校验**：
   - `body`（前缀之后的剩余切片）必须非空（`!body.trim().is_empty()`），纯连接线（如孤立的 `"  ├─>"`）无需悬挂缩进。
4. **多列并行分支保护**：
   - 若 `body` 内部还包含平行框线分列符号（如 `"├───> C    └───> D"` 这类横向多列树图，简单判定 `body` 中不含 `'├'`/`'└'`/`'┌'`/`'┐'`/`'┘'`），避免把并列双栏图拆成悬挂文本。
5. **返回**：
   - 若 `cont` 中包含 `'│'`，则 `cont_prefix = Some(cont)`；否则 `cont_prefix = None`（纯空格直接由 `hang = hang_width` 承担）。

#### 4.2.3 渲染接入点

1. **普通段落与列表内续行（`src/ui/markdown_render.rs:588-624`）**：
   - 扩展 `diagram::is_diagram_line` 或单独增加 `hang_prefix::starts_with_tree_or_arrow(trimmed)`：在列表内续行（`in_list == true`）时，若 `trimmed` 以 `-> ` / `→ ` / 框线字符开头，同样保留相对列表正文的 `extra` 缩进。
   - 跳过 `is_box_frame_line(body)` 与 `image(body)` 后，对剩余文本调用 `hang_prefix::parse_tree_hang_prefix(body)`：
     - **未命中**：维持现有 `MdLine::spans_with_links(line_indent, spans, links)`；
     - **命中**：
       - 保留前导与标记为 `style::text()`（经 `marker_spans_and_links(prefix.raw_prefix, style::text(), prefix.body, None)`，确保正文里的行内代码/加粗/链接照常高亮与点击！且 `MdLinkSpan` 的列区间自动加上 `raw_prefix` 宽度偏移）；
       - 构造 `MdLine`：`indent = line_indent`、`hang = prefix.hang_width`、`cont_prefix = prefix.cont_prefix.map(|s| (s, style::text()))`。
2. **拆壳后的纯文本流图（`src/ui/markdown_render/diagram/mod.rs:416-418`）**：
   - `let clean = line.trim_end_matches(' ');`
   - 若 `hang_prefix::parse_tree_hang_prefix(clean)` 命中，则构造带 `hang` 与 `cont_prefix` 的纯文本 `MdLine`（`spans = vec![(clean.to_string(), style::text())]`，不走 Markdown 行内折叠以保持拆壳图表语义）；否则保持 `MdLine::plain(0, clean, style::text())`。

#### 4.2.4 软折行引擎升级（`src/ui/markdown_render/wrap.rs`）

在 `wrap_md_line_inner` 中：

```rust
/// 悬挂缩进续行要求保留的最少正文列宽；低于该值时放弃额外悬挂缩进以防 1 列竖排。
const MIN_HANG_BODY_WIDTH: usize = 4;
```

核心处理逻辑：
1. 计算有效悬挂缩进：
   - 若 `first_indent + hang + MIN_HANG_BODY_WIDTH <= width`，使用完整悬挂缩进：`effective_hang = hang`，续行使用 `line.cont_prefix`；
   - 否则（极窄屏）：若 `line.cont_prefix.is_some()` 或属于树形/箭头长前缀，退化为 `effective_hang = 0` 且不画 `cont_prefix`（保持基础 `first_indent` 不越界），防止出现每行只剩 1 列的竖排文字。
   - 注：原有列表项（`• ` 宽 2）与引用（`> ` 宽 2）在常见宽度 `>= 8` 下满足 `first_indent + 2 + 4 <= width`，行为 100% 不变。
2. 续行绘制 `cont_prefix`：
   - 当 `!first` 且 `effective_hang > 0` 且 `let Some((prefix_text, prefix_style)) = &line.cont_prefix` 时：
     - 续行 `MdLine` 的 `indent` 为 `first_indent`（而非 `first_indent + hang`）；
     - 续行 `spans` 头部插入 `(prefix_text.clone(), *prefix_style)`；
     - 续行 `links` 的每个 `MdLinkSpan` 的 `start` / `end` 统一加上 `effective_hang as u16`（因为 `links` 列坐标相对 `indent` 之后起点）；
     - 续行可用正文列宽仍严格为 `width.saturating_sub(first_indent + effective_hang).max(1)`！
   - 当 `line.cont_prefix.is_none()` 时，完全走原有路径（`indent = first_indent + effective_hang`，纯空白缩进）。

#### 4.2.5 视觉效果验证示例

```text
示例 1：顶层分支（宽 36 列）
  ├─> [when valid] save state and
  │   emit Saved event downstream
  └─> [when invalid] show error and
      keep dialog open

示例 2：带嵌套竖干与箭头（宽 32 列）
  │ └─> step detail with long
  │     explanation text here
  -> standalone arrow item wraps
     aligned to text start

示例 3：含 Markdown 行内样式与链接
  ├─> see `wrap.rs` and [docs](https://example.com)
  │   for continuation alignment
（首行与续行的行内代码与链接高亮、点击坐标均准确对齐）
```

---

## 5. 需求二详细设计：lx 回到底部按钮在小宽度下永不隐藏

### 5.1 现状问题与精确计算分析

当前 `src/ui/main_content/lx/chat_bar.rs`：
- `RIGHT_PAD = 1`，`HINT_GAP = 1`；
- 完整按钮 `"↓ jump to bottom"` 宽 `1 + 1 + 14 = 16`，加右留白共需 `17` 列；
- 紧凑按钮 `"↓"` 宽 `1`，加右留白共需 `2` 列（现状 `bar.width > arrow + RIGHT_PAD` 需要 `>= 3`）；
- `draw` 先以 `loading_max_width(bar.width) = bar.width * 3 / 4` 绘制 `loading`，然后检查 `loading_end < button.x`：
  - 当 `bar.width = 48` 时：`loading` 最多占 `36` 列（画到 `x = 1 + 36 = 37`），`jump_rect(48)` 却盲目返回完整按钮 `x = 48 - 1 - 16 = 31` → `37 < 31` 为 false → **整个按钮被吞掉隐藏**！
  - 即便用户正在滚动翻看历史消息，也看不到任何回到底部入口。

### 5.2 新布局算法：统一纯几何求解器 `resolve_bar_layout`

将“左侧 loading 预算”与“右侧回到底部按钮形态/矩形”收拢到同一个纯函数 `resolve_bar_layout(bar: Rect, lx: &Lx) -> BarLayout`，供 `draw` 与 `jump_bottom_rect` 共同调用：

```rust
/// 聊天栏单行排布结果（绘制与点击命中唯一事实来源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BarLayout {
    /// 左侧 loading 允许占用的最大列宽（已为右侧回到底部按钮预留安全空间）；0 表示不画 loading。
    loading_budget: u16,
    /// 右侧回到底部按钮矩形（`None` 仅当不需要显示或 `bar.width == 0`）。
    jump_rect: Option<Rect>,
    /// 回到底部按钮是否显示完整文案（`↓ jump to bottom`）；`false` 时为紧凑箭头 `↓`。
    jump_show_hint: bool,
}
```

#### 5.2.1 分档决策规则（设 `has_loading = task_loading(lx).is_some() || loading_visible(lx)`，`show_jump = jump_visible(lx)`）

记常量：
- `LEFT_PAD = 1`
- `RIGHT_PAD = 1`
- `GAP = 1`（`loading` 尾部与回到底部按钮之间的最小呼吸空档）
- `arrow_w = display_width(LX_JUMP_BOTTOM)`（`= 1`）
- `full_inner = arrow_w + HINT_GAP + display_width(LX_JUMP_BOTTOM_HINT)`（`= 16`）

**Case A：`!show_jump`（已在底部或无历史）**
- `jump_rect = None`
- `loading_budget = loading_max_width(bar.width)`（与现状 100% 一致，不改动纯 loading 布局）

**Case B：`show_jump && !has_loading`（未在底部，当前空闲无 loading）**
- 若 `bar.width >= full_inner + RIGHT_PAD`（`>= 17`）：
  - 完整按钮：`Rect::new(bar.right() - RIGHT_PAD - full_inner, bar.y, full_inner, 1)`，`jump_show_hint = true`
- 否则若 `bar.width >= arrow_w + RIGHT_PAD`（`>= 2`）：
  - 紧凑箭头（保留右侧 1 列留白）：`Rect::new(bar.right() - RIGHT_PAD - arrow_w, bar.y, arrow_w, 1)`，`jump_show_hint = false`
- 否则若 `bar.width >= arrow_w`（`== 1`）：
  - 极窄 1 列保底：`Rect::new(bar.x, bar.y, arrow_w, 1)`，`jump_show_hint = false`
- `loading_budget = 0`

**Case C：`show_jump && has_loading`（未在底部，且同时在 loading）**
1. 先计算**完整按钮**是否能与 `loading` 和谐共存：
   - 完整按钮右对齐位置：`full_x = bar.right().saturating_sub(RIGHT_PAD + full_inner)`；
   - 给 `loading` 留出的无冲突上限：`room_for_full = full_x.saturating_sub(bar.x + LEFT_PAD + GAP)`；
   - 判断当前实际 `loading` 所需宽度（可通过纯函数估算 `desired_loading_width(lx)`，或先比较 `room_for_full >= loading_max_width(bar.width)` / 实际文案宽度）：
     - 更简洁且无闪烁的规则：计算实际 loading 内容需求宽 `needed = measure_loading_width(lx)`（文案宽 + 可选统计宽 + `STATS_GAP`），夹在 `loading_max_width(bar.width)` 内；
     - **档位 1（完整按钮不挤压 loading）**：当 `bar.width >= full_inner + RIGHT_PAD` 且 `room_for_full >= needed.min(loading_max_width(bar.width))` 时：
       - 显示完整 `↓ jump to bottom`，`loading_budget = room_for_full.min(loading_max_width(bar.width))`。
     - **档位 2（降级紧凑 `↓` 保底显示，并反向约束 loading）**：否则，按钮降级为紧凑 `↓`：
       - 若 `bar.width >= arrow_w + RIGHT_PAD`（`>= 2`）：
         - `btn_x = bar.right() - RIGHT_PAD - arrow_w`
         - `jump_rect = Some(Rect::new(btn_x, bar.y, arrow_w, 1))`，`jump_show_hint = false`
         - `loading_budget = btn_x.saturating_sub(bar.x + LEFT_PAD + GAP).min(loading_max_width(bar.width))`
       - 否则（`bar.width == 1`）：
         - `jump_rect = Some(Rect::new(bar.x, bar.y, arrow_w, 1))`，`jump_show_hint = false`
         - `loading_budget = 0`

#### 5.2.2 绘制与命中同源保证

- `draw_loading` 与 `draw_task_loading` 增加参数 `max_width: u16`（替换内部硬编码的 `loading_max_width(bar.width)`），当 `max_width == 0` 直接返回，确保 `loading` 绝对不会覆盖到 `jump_rect.x - 1` 之后。
- `draw` 调用 `let layout = resolve_bar_layout(bar, lx);`：
  - 若 `has_loading && layout.loading_budget > 0`，按 `layout.loading_budget` 绘制 `loading`；
  - 若 `let Some(button) = layout.jump_rect`，直接绘制箭头及可选 `jump_show_hint` 文案，**不再需要 `loading_end < button.x` 事后丢弃按钮**！
- `jump_bottom_rect(area, lx)` 改为：
  ```rust
  pub(crate) fn jump_bottom_rect(area: Rect, lx: &Lx) -> Option<Rect> {
      let bar = bar_rect(area, lx)?;
      resolve_bar_layout(bar, lx).jump_rect
  }
  ```
- 核对已有回归测试 `chat_bar/tests/label.rs:271`（`wide_reconnecting_label_does_not_leave_jump_bottom_residue`）：在新规则下，长 reconnecting 标签 + 未跟随底部不会再残留半截 `ottom`，而是平滑降级成右侧干净的 `↓`，左侧 reconnecting 标签安全截断并保留 1 列间距，测试断言同步更新以验证“无半截残余且 `↓` 依然可见可点击”。

---

## 6. 需求三详细设计：`wait_agent` 与 `hybrid_agent(action="wait")` 过滤已完成旧 agent

### 6.1 内置 Subagent：`wait_agent`

#### 6.1.1 “需要纳入空 `targets` 等待/展示”的单一判定法则

对调用者（`caller_session = key.session`，`caller_path = tree.caller_path`）的任意严格后代 `record`：

```rust
/// 判定一个严格后代是否应被空 `targets` 的 `wait_agent` 纳入：
/// 1. 正在运行中（内存句柄 `STATUS_RUNNING` 且未被用户停止，或数据库记录 `STATUS_RUNNING`）；
/// 2. 存在待执行的排队输入（`queued_count > 0`，即 `send_input(trigger_turn=false)` 或并发排队中）；
/// 3. 存在尚未投递给父会话的报告（`pending_reports` 包含该 `agent_id`）。
///
/// 反之：已到达终态（completed/failed/cancelled/stopped）或仅 `resume_agent` 后停在 `idle`
/// 且无排队输入、无未投递报告的旧 agent，一律过滤。
```

让我们逐一验证全部生命周期场景：

| 场景 | `is_running` | `has_queued` | `has_pending_report` | 空 `targets` `wait_agent` 是否包含？ |
|---|---|---|---|---|
| 刚 `spawn_agent` 正在跑 | `true` | `false` | `false` | **是** |
| 第 1 轮已跑完，还未 `wait_agent` 领取报告 | `false` | `false` | `true` | **是**（领取并交付报告） |
| 第 1 轮已跑完，上次 `wait_agent` 已领取报告 | `false` | `false` | `false` | **否**（已过滤） |
| 第 1 轮失败 / 被取消 / 被用户停止，且已交付过 | `false` | `false` | `false` | **否**（已过滤） |
| 对已完成 agent 仅调 `resume_agent`（停在 `idle`） | `false` | `false` | `false` | **否**（尚未投入使用） |
| `resume_agent` 后调用 `send_input` 开始跑新 turn | `true` | `false` | `false` | **是**（重新唤醒并使用） |
| `resume_agent` 后调用 `send_input(trigger_turn=false)` 入队 | `false` | `true` | `false` | **是**（有待执行任务） |
| 重新唤醒的新 turn 刚结束、新报告尚未被 `wait_agent` 领取 | `false` | `false` | `true` | **是**（领取并交付新报告） |
| 显式传 `targets: ["Turing"]`（即便已完成已交付） | — | — | — | **是**（尊重显式点名） |

> 边界核查：**用户主动停止一个正在运行中的子 agent（`^d`）且未产出报告**
> - 若 `wait_agent` 已经在等它：它已经在 `watched` 列表里，`user_stops` 订阅通道会立刻触发结算返回 `status: "stopped", stopped_by_user: true`；
> - 若在调用 `wait_agent()` 之前用户就已经把它停了：它的报告若从未交付则会被过滤（因为 `stopped_by_user` 且无运行/排队），符合“已完成/已结束未调用的旧 agent 不再重复显示”。
> - 边界核查：**孙 agent（depth 2）**：祖辈（`/root`）调 `wait_agent()` 时，孙 agent 的 `pending_reports` 属于其直接父级（depth-1 Executor），不归 `/root` 领取；因此在 `wait.rs` 中判断 `has_pending_report` 时**仅检查 `record.parent_session_id == key.session` 下的未投递报告**，避免 `/root` 反复把孙 agent 的待父级领取报告当成自己的未交付项永远过滤不掉！

#### 6.1.2 三处同步改造点

1. **TUI 事件层 `src/event/chat/subagent/wait.rs`**：
   - 在 `wait(...)` 收集 `all && requested.is_empty()` 分支（约第 52-66 行）：
     - 读取 `queue_states = super::runner::tree_queue_states(database, workspace, &tree)`；
     - 读取 `pending_agent_ids: HashSet<String>` 来自 `database.pending_reports(workspace, &key.session)`；
     - 过滤 `records`：保留满足 `is_strict_descendant && (is_running || has_queued || has_pending_report)` 的 `agent_id`；
     - 补充内存里尚未落库但已在 `streams.subagents` 运行中的严格后代（防竞态）。
   - 若过滤后 `unique.is_empty()`：在 `mode == WaitMode::Any` 检查与 `receivers.is_empty()` 分支都会直接走 `settle_wait(..., &[], false, all, mode)` 返回 `SubagentOutcome::Waited { timed_out: false, agents: vec![], all, mode }`，不阻塞。

2. **Headless 执行层 `src/chat/agent/exec/subagent/settle.rs`**：
   - 在 `wait(...)` 收集 `if all` 分支（约第 305-316 行）：
     - 同步读取 `db.pending_reports(&self.workspace, &self.parent_session_id)` 与队列状态（`queued_count > 0`），只保留 `self.running.contains_key(&r.agent_id) || has_queued || has_pending_report` 的严格后代；
     - `unique.is_empty()` 时立刻返回 `agents: vec![]`。

3. **运行期 UI 卡片回填 `src/app/update/chat/subagent_cards.rs`**：
   - 现状（第 227-249 行）：`if view.all || view.targets.is_empty()` 直接遍历全部 `scoped` runs 全部塞入 `view.agents`，导致即使工具层过滤了，在 `wait_agent` 运行期间旧的已完成 run 依然会闪现到卡片里！
   - 改造：
     - 同步检查 `SubagentRunView` 是否属于“活跃或有未交付报告”：
       - `run.is_running()`（即 `status == "running"`）
       - 或 `run.queued_count > 0`
       - 或 `reports.get(&run.agent_id)` 为尚未交付的新报告（或在 `RunCardSnapshot` 上记录 `has_undelivered_report: bool`，由事件层在报告写入/交付时通过已有 `apply_subagent_run_update` / `mark_reports_delivered` 同步更新）；
     - 规则：
       - **已经出现在 `view.agents` 里的条目**（说明是本次 `wait_agent` 开始等待时追踪的目标）：继续原地刷新状态（哪怕它在本次 `wait` 期间跑完变成了 `completed`，也要留在卡片上显示完成绿点！绝不能在它刚跑完那一瞬间消失）；
       - **新增补入 `view.agents` 的条目**（`for run in scoped`）：只补入 `run.is_running() || run.queued_count > 0 || run.has_undelivered_report` 的条目，**绝不补入**早已完成且报告已交付的旧 run！

> 这一细节非常关键：
> - 卡片里**正在等**的 agent A 在等待期间完成了 → 因为它已经在 `view.agents` 里，保留并变绿；
> - 卡片新建时，旧的已完成且交付过的 agent X 不在 `view.agents` 里且不满足活跃/未交付条件 → 永远不会被补进本次 `wait_agent` 卡片；
> - 等待结束工具结算时，`settle_wait` 返回精确的 `agents` 覆盖写入最终 `ToolDetailView::Subagent`，前后完全一致、零闪烁！

### 6.2 External ACP Agent：`hybrid_agent(action="wait")`

#### 6.2.1 交付状态追踪设计（零数据库 Schema 变更）

目前 `agent_external_run` 表没有 `report_delivered` 列，也没有独立 `pending_reports` 表。结合 `HybridRuntimeStore` 生命周期与应用重启行为，设计一套**纯内存交付追踪 + 清晰重启语义**（无需数据库迁移）：

1. **`ExternalRunHandle`（`src/event/chat/hybrid/mod.rs`）新增字段**：
   ```rust
   /// 本轮输出/结果是否已被 `hybrid_agent(action="wait")` 交付给主代理。
   /// - `spawn` / `send` 启动新轮次时置 `false`；
   /// - `resume` 仅恢复到 `Idle`（未发新消息）时置 `true`；
   /// - `TurnFinished` 正常转 `Idle` 时保持 `false`（待主代理 `wait` 领取一次）；
   /// - `wait` 结算返回该 agent 后置 `true`。
   pub(crate) wait_result_delivered: bool,
   ```
2. **`HybridRuntimeStore`（`src/event/chat/hybrid/mod.rs`）新增映射**：
   ```rust
   /// 本次进程生命周期内已脱离 `runs`（如 `Failed` / `Interrupted` / `user_stopped` / 空闲自动关闭）
   /// 但终态结果尚未被 `hybrid_agent(action="wait")` 交付一次的外部实例（`agent_id -> parent_session`）。
   /// - `finalize_removed_handle`（除 `Cancelled` 外）写入 `(agent_id, parent_session)`；
   /// - `wait` 结算交付后移除；
   /// - `handle_cancel_external_agents` 在会话删除/全窗格关闭时按 `parent_session == session_id` 清理，防止跨会话泄漏或重开串味；
   /// - `resume` 仅在非活跃/DB 重建句柄时初始化 `wait_result_delivered = true`；已存活 `Idle` 句柄的幂等快速路径保持原有交付标志不变，避免误吞未交付结果。
   pub(crate) undelivered_terminal_runs: HashMap<String, String>,
   ```
3. **跨进程重启语义**：
   - 应用重启后重新打开历史会话时，`streams.hybrid.runs` 为空且 `undelivered_terminal_runs` 为空，历史 DB 中已结束的外部实例天然不会被空 `targets` 的 `wait` 再次捞出（旧历史记录仍可通过 `list` 查看或显式 `targets` / `resume`+`send` 重新唤醒使用）。
   - 如果用户或模型对历史记录调用 `resume`：创建句柄时 `status = Idle, wait_result_delivered = true`，此时尚未发新任务，空 `targets` `wait` **不显示它**；
   - 一旦接着调用 `send`：句柄置 `status = Running, wait_result_delivered = false`，此时空 `targets` `wait` **立即纳入并显示它**，直到本轮结束并被 `wait` 交付一次后再次置 `wait_result_delivered = true`。

#### 6.2.2 精确筛选规则对比表

| External Agent 状态 | `status` | `wait_result_delivered` / `undelivered_terminal_runs` | 空 `targets` `wait` 是否纳入？ |
|---|---|---|---|
| `pending_spawns` 后台拉起中 | 启动中 | — | **是** |
| `spawn` 后正在跑 | `Running` | `false` | **是** |
| `TurnFinished` 刚完成转 `Idle`，未调过 `wait` | `Idle` | `false` | **是**（交付后置 `true`） |
| `Idle` 且上次 `wait` 已交付结果 | `Idle` | `true` | **否**（已过滤） |
| `Failed` / `Interrupted` 刚结束，未调过 `wait` | 终态 | 在 `undelivered_terminal_runs` | **是**（交付后移除） |
| 历史 DB 中已结束/已交付记录 | `Completed`/`Failed`/等 | 不在集合中 | **否**（已过滤） |
| 仅 `resume` 唤醒至 `Idle`，未调 `send` | `Idle` | `true` | **否**（尚未投入使用） |
| `resume` 后调用 `send` 跑新轮次 | `Running` | `false` | **是**（重新唤醒并使用） |
| 显式传 `targets: ["ext-..."]` | 任意 | 任意 | **是**（尊重显式点名） |

#### 6.2.3 三处同步改造点

1. **`src/event/chat/hybrid/wait.rs`**：
   - 重写 `collect_all_session_targets(streams, parent_session, db_records)`：
     - 收集 `streams.hybrid.runs` 中 `parent_session` 匹配且 `h.status == ExternalAgentStatus::Running || !h.wait_result_delivered` 的句柄（按 `(started_at_ms, agent_id)` 排序；注：常规串行工具调度下 `spawn` 完成并落入 `runs` 后才会向模型返回 `agent_id`，故不单独扫 `pending_spawns`）；
     - 补充 `streams.hybrid.undelivered_terminal_runs` 中属于当前 `parent_session` 且非 `Cancelled` 的 DB 记录；
     - **不再**把 `runs` 中 `Idle && wait_result_delivered == true` 的句柄或全部历史 `db_records` 盲目捞出。
   - 在 `wait(...)` 立即结算与 `handle_wait_ready(...)` 异步结算处：
     - 结算生成 `agents` 后，对每一个**非 `Running`** 的返回目标执行 `mark_wait_delivered(streams, &id)`：
       - 若在 `runs` 中且 `status != Running`：`handle.wait_result_delivered = true`；
       - 从 `streams.hybrid.undelivered_terminal_runs` 移除 `id`；
       - 同步更新对应 `ExternalAgentRunView.wait_pending_delivery = false`（通过 `broadcast_external_run_update` 或状态投影，保持 UI 运行期卡片视图一致）。
     - 注意：如果 `timed_out == true` 且目标仍在 `Running`，不标为已交付。
2. **`src/event/chat/hybrid/{spawn_resume,lifecycle,stream}.rs`**：
   - `spawn_resume.rs`：`spawn` 创建句柄置 `wait_result_delivered: false`；`resume` 创建/刷新 `Idle` 句柄置 `wait_result_delivered: true` 并从 `undelivered_terminal_runs` 移除。
   - `lifecycle.rs`：`send` 置 `handle.wait_result_delivered = false` 并从 `undelivered_terminal_runs` 移除；`interrupt` 保留 `handle.wait_result_delivered = false`（让后续一次 `wait` 能拿到中断结果）；`close`（显式关闭）视为用户主动销毁，从 `undelivered_terminal_runs` 移除。
   - `stream.rs`：`TurnFinished(Ok)` 保持 `wait_result_delivered = false`；`finalize_removed_handle` 对 `Failed` / `Interrupted` / `Completed`（空闲回收时若原 `wait_result_delivered == false`）写入 `undelivered_terminal_runs`；`Cancelled` 不写入。
3. **`src/app/state/lx/external.rs` & `src/app/update/chat/hybrid.rs`**：
   - `ExternalAgentRunView` 新增 `pub wait_pending_delivery: bool`（由 `ExternalRunHandle::to_run_view` 投影为 `self.status == ExternalAgentStatus::Running || !self.wait_result_delivered`，DB 回退记录投影为 `streams.hybrid.undelivered_terminal_runs.contains(&record.agent_id)`）；
   - `src/app/update/chat/hybrid.rs:115-120` 运行期 `wait` 卡片初始化：
     - 将原来的 `.filter(|run| run.is_active())`（之前包含了已交付的 `Idle`！）改为 `.filter(|run| run.status == ExternalAgentStatus::Running || run.wait_pending_delivery)`，避免已交付的 `Idle` 外部实例闪现进新 `wait` 卡片。

---

## 7. 需求四详细设计：Plan 卡片隐藏底部 `explanation` 文字

### 7.1 改造点

`src/ui/main_content/lx/history/tool/plan.rs`：
- 删除 `nodes(view)` 第 56-58 行的 `explanation_of(view)` 追加逻辑；
- 删除不再使用的 `explanation_of` 私有函数；
- 保留 `EXPLANATION_SAMPLE_CHARS`（或更名为 `STEP_SAMPLE_CHARS = 512` 供步骤单行截断使用）；
- 保留 `PlanSnapshotView.explanation` 字段与 `src/chat/tools/output.rs::format_plan` 中面向模型的 `note:` 段落，不影响数据库持久化、历史回放和模型上下文。

### 7.2 改造前后效果

```text
改造前：
■ Plan · 3/4 completed
  └─ [x] Step 1
     [x] Step 2
     [x] Step 3
     [>] Step 4
     P1-P3 代码修复与测试已完成，正在同步更新...   <-- 冗余灰字

改造后：
■ Plan · 3/4 completed
  └─ [x] Step 1
     [x] Step 2
     [x] Step 3
     [>] Step 4
```

---

## 8. 需求五详细设计：连续切换卡片精简为单跳 `a -> b`

### 8.1 改造范围（三类切换卡统一）

涉及 3 张系统事件卡片 + 2 处文案函数：

1. **`src/ui/main_content/lx/history/model_switch.rs`**：
   - `transition_line(slice)`：
     ```rust
     /// 单跳跃迁摘要（首行元信息，不随正文折叠）：`switched A -> B`。
     ///
     /// 连续多次切换合并时只取首条的切换前模型与末条的目标模型，不再累加中间链条；
     /// 回环切换（`A -> B -> A`）如实保留为 `switched A -> A`。
     fn transition_line(slice: &[ModelSwitchNoticeView]) -> String {
         let Some(last) = slice.last() else {
             return String::new();
         };
         let first_from = slice
             .first()
             .and_then(|first| first.from_label.as_deref())
             .filter(|label| !label.trim().is_empty());
         last.transition_line(first_from)
     }
     ```
   - `title(count)`：直接返回 `text::LX_MODEL_SWITCH_NOTICE_TITLE.to_string()`（去掉 `xN`）。
   - `head_line(slice)`：保持现有逻辑（展示末条目标模型/时间；注意单条仅切 variant 仍显示 `variant: ...`，多条合并走 `model: ...`）。
   - `injected_prompt(slice)`：保持取 `slice.last()` 真实注入正文不变。
   - `merged_sources(slice)`：保持区间去重保序的 `instructions: ...`。

2. **`src/ui/main_content/lx/history/permission_switch.rs`**：
   - `transition_line(slice)`：
     ```rust
     fn transition_line(slice: &[PermissionSwitchNoticeView]) -> String {
         let (Some(first), Some(last)) = (slice.first(), slice.last()) else {
             return String::new();
         };
         format!(
             "switched {} -> {}",
             first.from_short_label(),
             last.to_short_label()
         )
     }
     ```
   - `title(_count)`：返回 `text::LX_PERMISSION_SWITCH_NOTICE_TITLE.to_string()`（去掉 `xN`）。

3. **`src/ui/main_content/lx/history/cwd_switch.rs`**：
   - `transition_line(slice)`：
     ```rust
     fn transition_line(slice: &[CwdSwitchNoticeView]) -> String {
         let (Some(first), Some(last)) = (slice.first(), slice.last()) else {
             return String::new();
         };
         format!(
             "switched {} -> {}",
             first.abbreviated_from(),
             last.abbreviated_to()
         )
     }
     ```
   - `title(_count)`：返回 `text::LX_CWD_SWITCH_NOTICE_TITLE.to_string()`（去掉 `xN`）。

4. **`src/ui/text.rs` & `src/ui/text/sandbox.rs`**：
   - 核查 `model_switch_notice_title`、`permission_switch_notice_title`、`cwd_switch_notice_title` 的所有调用方（含单测），统一去掉 `x{count}` 拼接，使 `count >= 1` 均返回基础标题常量（如 `"Model switched"` / `"Permission switched"` / `"Working directory"`）。

### 8.2 改造前后效果

```text
改造前：
◆ Model switched x11
  ├─ model: Gemini 4 Neon (medium) · 17:50
  ├─ instructions: core/reasoning_effort, core/agents_md
  ├─ switched Gemini 4 Neon (high) -> Gemini 4 Neon (low) -> Gemini 4 Neon (medium) -> ...
  └─ Model switched from Gemini 4 Neon (low) to Gemini 4 Neon (medium)...

改造后：
◆ Model switched
  ├─ model: Gemini 4 Neon (medium) · 17:50
  ├─ instructions: core/reasoning_effort, core/agents_md
  ├─ switched Gemini 4 Neon (high) -> Gemini 4 Neon (medium)
  └─ Model switched from Gemini 4 Neon (low) to Gemini 4 Neon (medium)...
```

---

## 9. 测试与验证计划

1. **单元测试与回归覆盖**：
   - **需求一**：新增 `src/ui/markdown_render/hang_prefix/tests.rs`（或接入现有 `markdown_render/tests/`），覆盖：
     - `├─>` / `└─>` / `├─` / `└─` / `├──>` / `-> ` / `→ ` 在普通正文、列表内续行、拆壳流图中的悬挂缩进；
     - `├─` / `├─>` 续行补 `│` 与 `└─` / `->` 续行纯空格对齐；
     - 嵌套 `│  ├─>` 续行保留外层与内层 `│`；
     - 行内 `A -> B`、闭合框图 `┌...┐` / `│...│`、围栏代码块不受影响；
     - 行内代码与超链接跨折行时 `MdLinkSpan` 列偏移精确；
     - 窄屏 `width < indent + hang + 4` 安全降级，不出现 1 列竖排。
   - **需求二**：更新并新增 `src/ui/main_content/lx/chat_bar/tests/` 测试，覆盖：
     - 空闲状态在 `width = 30 / 16 / 2 / 1` 下按钮形态（完整 -> 紧凑 `↓`）且始终可见可命中；
     - `loading` + 未跟随底部在 `width = 80 / 48 / 30 / 16 / 8 / 2` 下按钮绝不隐藏（宽屏完整，窄屏自动降级 `↓` 并收紧 `loading`，无半截残余）；
     - `jump_bottom_rect` 与实际绘制单元格坐标 100% 一致；
     - 同步更新 `wide_reconnecting_label_does_not_leave_jump_bottom_residue`。
   - **需求三**：
     - Subagent：更新/新增 `src/event/chat/subagent/tests/`（或 `src/event/chat/tests/`）、`src/chat/agent/exec/subagent/` 及 `src/app/update/chat/subagent_cards` 单测，覆盖：已完成且已交付旧 agent 被过滤、仅 `resume_agent`（idle）被过滤、`resume_agent` + `send_input` 重新纳入、过滤为空立即返回空列表、显式 `targets` 仍可查已完成 agent、祖辈不误含孙 agent 报告、运行期卡片不闪现旧 run。
     - External (`hybrid_agent`)：更新/新增 `src/event/chat/hybrid/tests/` 与 `src/app/update/chat/hybrid` 单测，覆盖：`spawn` 运行中纳入、首轮完成未交付纳入、交付一次后再次 `wait` 被过滤、仅 `resume`（idle）被过滤、`resume` + `send` 重新纳入、过滤为空立即返回 `agents: []`、显式 `targets` 仍可查旧实例、运行期 `wait` 卡片不填已交付 `Idle` 实例。
   - **需求四**：更新 `src/ui/main_content/lx/history/tool/plan.rs` 及 `tool/tests/command_cards.rs` 单测，断言 Plan 卡片不再包含 `explanation` 文案，标题进度与步骤列表完整。
   - **需求五**：更新 `model_switch` / `permission_switch` / `cwd_switch` 及 `ui::text` 相关单测，断言多次合并卡标题无 `xN`、跃迁行仅为 `switched a -> b`、回环显示 `switched a -> a`、折叠正文保留末条 `injected_prompt`。
   - **需求六/七（增补与升级）**：覆盖流式期间 `/model`、`Ctrl+T`、`/permission`、`/usage`、`!cmd` 统一入队 `Lx.pending_actions`（首轮 `Committing` 同样延迟入队）、原位覆盖与回退无痕取消、`Model` 偏好持久化延后至轮末真正提交时（`Esc` 撤回零磁盘污染）、`steer_strip` 独立排布与多条序号对齐、`Esc` 按「`Steering` LIFO → `pending_actions` LIFO → 双击停止」依次撤销、轮末 FIFO 执行（含 `Model -> Usage` 上下文快照保真、`Shell` 拒发/终态续推与后台报告 drain 互斥守卫）。

2. **工程门禁**：
   - `cargo fmt --check`（及 `cargo fmt`）
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`
   - 核查所有改动生产文件行数 ≤ 1000 行，无 `unwrap()` / `expect()`，TUI 文案全英文。

---

## 10. 需求六详细设计（Phase 7 历史方案，已由第 11 节 Phase 8 统一队列取代）

> **演进说明**：本节记录 Phase 7 初版设计（独立 `LxModelSwitch.pending`、流中权限即时生效、`Esc` 不撤待生效切换）。在后续 Phase 8（第 11 节）中已全面升级为统一有序队列 `Lx.pending_actions: Vec<PendingTurnAction>`（`Model`/`Permission`/`Usage`/`Shell` 全部延迟生效且支持 `Esc` LIFO 依次撤销），当前代码以**第 11 节**为准。

### 10.1 背景与痛点

当前在 Agent 正在流式输出（`lx.chat.request.is_busy()`，覆盖 `Committing` / `Streaming` / `Finishing`）期间：
- `/model` 或 `Ctrl+T` 调用 `finish_model_selection` 会立刻分配 `next_pane_sequence(&lx) > streaming.sequence` 并推入 `ModelSwitchNoticeView`；由于本轮请求已冻结 `streams.frozen`，新模型实际要到**下一轮才生效**，结果卡片被持续增长的流式正文一路顶在最底部，既遮挡阅读又与真实生效时机错位；
- `/permission` 调用 `apply_permission_selection` 同样立刻分配 `next_pane_sequence(&lx)` 写入 `PermissionSwitchNoticeView`，虽然沙箱权限对后续工具调用即时生效，但卡片也会一直挂在流式输出最底部。

### 10.2 已确认交互边界（Grill Me 决策）

1. **视觉落点（参考 `steer_strip`，与 `Steering` 分开排队）**：
   - 复用 `chat_bar` 正上方的 `steer_strip` 槽位，配置切换行独立排布在 `Steering` 队列上方，互不挤占 `Steering` 的 `MAX_VISIBLE = 3` 额度；
   - 左缩进 `INDENT = 1`、标签区统一对齐（参考 `Steering` 视觉节奏，`muted` 柔和前景色），单行超宽以 `…` 安全截断：
     - `Model       <from> -> <to>`
     - `Permission  <from> -> <to>`
     - `Steering    <正文>`（若有）
2. **模型切换（Deferred Commit）**：
   - 流式期间触发 `/model` 或 `Ctrl+T`：
     - **不**修改 `chat.selection`（底部状态行继续诚实显示当前运行中的冻结模型），**不**向 `model_switch.switches` push，**不**发送 `Effect::SetChatSessionModel` 写库；
     - 暂存到 `LxModelSwitch.pending: Option<PendingModelSwitch>`，记录 `from_selection` / `from_label` 与当前目标 `to_selection` / `to_label`；
     - 连续切换（`A -> B -> C`）：覆盖 `to_*`，保留 `from_* = A`；
     - 切回本轮原模型（`A -> B -> A`）：清除 `pending` 并弹窗格内 Toast `Reverted to current model`，轮末不落库、不生成卡片；
     - 流中再次打开 `/model` 或按 `Ctrl+T` 时，以 `pending.to_selection` 优先于 `chat.effective_selection` 作为当前选中基准；
     - `default_model` 与工作区记忆偏好照常即时保存；
   - 本轮结束（`on_finish_ack` 成功、`on_turn_failed`、AI Web 结束），且仍在同一会话时：
     - 统一调用 `flush_pending_model_switch(state, pane)`，在派发下一轮（`promote_after_finish` / 排队项 / `request_report_drain_if_idle`）**之前**把最终有效切换一次性提交到 `chat.selection`、`model_switch.switches` 与 `Effect::SetChatSessionModel`，卡片自然落在刚结束的助手回复之后、下一轮之前；
     - 切离会话 / 新建会话 / 删除会话时由 `model_switch.reset()` 清空 `pending`，绝不污染旧会话。
3. **权限切换（即时生效 + 流中不挂底）**：
   - 流式期间切换沙箱权限仍**即时生效并落库**（确保同轮后续工具调用立即按新沙箱权限执行），顶边规则行权限标签同步更新；
   - 在 `timeline()` 中：当存在流式进行中的主会话（`source.chat.request.is_busy()`）且最后一条消息正在流式（或 `streaming_message()` 存在）时，所有 `sequence > streaming_seq` 的 `perm_switches` **暂不在消息列表底部渲染**；
   - 同步在 `steer_strip` 独立配置区展示 `Permission  <first.from_short_label()> -> <last.to_short_label()>`（按所有 `sequence > streaming_seq` 的权限切换首尾单跳计算；若用户流中切回原权限 `a -> b -> a`，仍按首尾策略或隐藏：当首条 `from == 末条 to` 仍清晰显示或按实际切换呈现，流结束后自动无缝切换为消息列表末尾的 `◆ Permission switched` 卡片）。
4. **`Esc` 与 `steer` 完全解耦**：
   - 流中按 `Esc` 只按原逻辑回退 `pending_steers` 或触发双击停止，**绝不**撤销 `pending` 模型切换或权限切换。
   - `steer`（中途插话）沿用本轮冻结模型，`pending_model_switch` 继续保持挂起直到整轮彻底结束再落地。

### 10.3 关键代码结构与文件行数控制

| 文件 | 职责与改动 | 行数控制 |
|---|---|---|
| `src/app/state/lx/model_switch.rs` | 新增 `PendingModelSwitch { from_selection, from_label, to_selection, to_label }`；`LxModelSwitch` 增加 `pub pending: Option<PendingModelSwitch>`，并在 `EMPTY` / `reset()` 同步初始化与清空 | ~195 行 ≤ 1000 |
| `src/app/update/chat/slash_model.rs` | 抽出 `commit_model_switch`；`finish_model_selection` 在 `is_busy_for_session` 时走暂存 `pending` + Toast（切回原值则清空）；新增 `pub(crate) fn flush_pending_model_switch(state, pane)` 供轮末提交 | ~470 行 ≤ 1000 |
| `src/app/update/chat/thinking.rs` & `slash.rs` | 打开 `/model` 与 `Ctrl+T` 取基准模型时优先读取 `lx.model_switch.pending.as_ref().map(|p| p.to_selection.clone())` | ≤ 150 / ≤ 900 行 |
| `src/app/update/chat/steer.rs` & `mod.rs` | 在 `on_finish_ack`（回 Idle 后、`promote_after_finish` 前）、`on_turn_failed` 与 AI Web 结束点各插入 1 行 `super::slash_model::flush_pending_model_switch(state, pane)`（`mod.rs` 仅增 2 行调用，不膨胀） | ≤ 410 行 |
| `src/ui/main_content/lx/history/timeline.rs` | 当 `streaming_seq = source.chat.streaming_message().map(|m| m.sequence)` 且 `source.chat.request.is_busy()` 时，暂缓渲染 `sequence > streaming_seq` 的 `perm_switches`（与流中尚未落库的 `pending_model_switch` 保持一致不挂底） | ~315 行 ≤ 1000 |
| `src/ui/main_content/lx/steer_strip.rs` | 在 `Steering` 队列上方增加独立配置切换区（最多 2 行：`Model` + `Permission`），不占用 `Steering` 的 `MAX_VISIBLE = 3` 额度；`height(lx)` 与 `draw(grid, rect, lx)` 统一包含配置行与 steer 行 | ~360 行 ≤ 1000 |
| `src/ui/text.rs` | 在现有位置或 `ui/text/chat.rs` 补充英文常量 `LX_PENDING_MODEL_LABEL = "Model"`、`LX_PENDING_PERMISSION_LABEL = "Permission"` 及 Toast 文案（避免 `ui/text.rs` 超 1000 行，统一放在 `src/ui/text/chat.rs` 并由 `ui/text.rs` 重导出） | `text.rs` ≤ 996 行 |

---

## 11. 需求七详细设计（升级）：流式期间统一有序待生效队列（Model / Permission / Usage / `!cmd`）与 `Esc` 依次撤销

在需求六落地后，进一步把 `/usage`（别名 `/cost`、`/stats`）、`!cmd`（`UserShell`）与 `/model`、`/permission` 统一收纳进**独立于 `Steering` 队列的有序待生效队列**，彻底消除流式输出期间任何非主回复卡片挂在正文底部的问题，并提供清晰的排队序号与可预测的 `Esc` 依次撤销体验。

### 11.1 统一数据模型：`PendingTurnAction`

在独立轻量模块 `src/app/state/lx/pending_action.rs` 中定义：

```rust
/// 流式输出期间入队的待生效会话动作（按触发先后 FIFO 排布，与 `pending_steers` 完全独立）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingTurnAction {
    Model(PendingModelSwitch),
    Permission {
        from_mode: SandboxMode,
        to_mode: SandboxMode,
    },
    Usage,
    Shell {
        /// 含 `!` 前缀的原始完整输入（用于 `Esc` 撤回回显输入框或轮末提交）。
        full_text: String,
        /// 去除前导 `!` 后的展示命令文本（单行化显示在 `steer_strip`）。
        command: String,
        /// 入队时刻冻结的工作目录。
        cwd: PathBuf,
    },
}
```

挂载位置：`Lx` 顶层字段 `pub pending_actions: Vec<PendingTurnAction>`，在新建会话 / 加载会话 / 加载失败复位 / 删除会话 / 切离本地聊天模式 / 轮次保存失败时清空。

### 11.2 入队、原位合并、反悔出队与去重规则

触发条件：当前窗格为本地聊天且主会话忙碌（`should_defer_session_action` 覆盖已有消息的活跃流式期以及首轮 `RequestState::Committing`，其中 `Usage` 仍额外要求已有持久化消息；`should_defer_shell_action` 只要 `!web_only && entry.uses_local_chat() && request.is_busy()` 即可入队）：

1. **`Model`（`/model` / `Ctrl+T`）**：
   - 基准模型为当前冻结模型 `active = lx.chat.effective_selection(&models)`；
   - 若目标 == `active`：移除队列中已有的 `PendingTurnAction::Model(_)`（若有）并弹窗格内 Toast `Reverted to current model`；
   - 否则：若队列中已有 `PendingTurnAction::Model(existing)`，**原位更新** `existing.to_selection` / `existing.to_label`（保持排队位置与最初 `from_*` 不变）；否则 `push(PendingTurnAction::Model(...))` 到队尾；弹窗格内 Toast `Model queued for next turn: <to>`；
   - `default_model`、`recent_models` 与工作区默认模型持久化延后至轮末 `commit_pending_model_switch` 真正落地时写入，确保流中 `Esc` 撤销或切回原模型零磁盘/偏好污染；
   - 面板/快捷键读基准：`/model` 打开与 `Ctrl+T` 循环思考等级时，优先读取队列中已有 `PendingTurnAction::Model.to_selection`。
2. **`Permission`（`/permission` / `/sandbox`）**：
   - 改为**延迟生效**（与 `Model` 完全对称，流中不修改 `lx.sandbox_mode`、不写库、不插 `PermissionSwitchNoticeView`）；
   - 基准权限为 `active = lx.sandbox_mode.unwrap_or(sandbox_settings.mode)`；
   - 若目标 == `active`：移除队列中已有的 `PendingTurnAction::Permission { .. }`（若有）并弹 Toast `Reverted to current permission`（若无 pending 但 `allow_all` 为真则照旧关闭 `allow_all`）；
   - 否则：若队列中已有 `PendingTurnAction::Permission { to_mode, .. }`，**原位更新** `to_mode`（保持排队位置与最初 `from_mode`）；否则 `push(PendingTurnAction::Permission { from_mode: active, to_mode: mode })`；弹窗格内 Toast `Permission queued for next turn: <label>`；
   - `/permission` 面板打开时优先高亮队列中已有 `PendingTurnAction::Permission.to_mode`。
3. **`Usage`（`/usage` / `/cost` / `/stats`）**：
   - 流中敲 `/usage`：若队列中尚无 `PendingTurnAction::Usage`，`push(PendingTurnAction::Usage)` 并弹 Toast `Usage queued for after turn`；若已存在则幂等不重复追加（可弹 `Usage already queued`）；
   - 绝不在流中算半成品快照，也不往流式消息尾部挂大卡片。
4. **`Shell`（`!cmd`，`Enter` 或 `Tab` 提交）**：
   - 流中处于 `shell_mode()` 且 `request.is_busy()` 时，无论按 `Enter` 还是 `Tab`，均直接 `push(PendingTurnAction::Shell { full_text, command, cwd })` 到队尾并清空输入框（允许连续排多条不同 `!cmd`，不去重），绝不在流中并发插卡挂底；
   - 空闲态（`!request.is_busy()`）下 `!cmd` 行为保持不变（立即执行；若前一条 shell 仍在跑，按 `Tab` 仍走原 `chat.queue` 排队）。
5. **无 `message_id` 的 `HookGroup`**：
   - 在 `timeline()` 中，当 `streaming_seq` 存在时同步跳过 `sequence > streaming_seq` 的无 `message_id` `HookGroup`，避免流中挂底，流结束后自动归位。

### 11.3 `steer_strip` 展示规范（带序号 + 与 `Steering` 独立排队）

- 待生效队列位于 `Steering` 队列**上方**，与 `Steering` 各自独立计数（待生效队列最多显示 `MAX_PENDING_ACTIONS = 4` 行，超出末行显示 `+N more queued`；`Steering` 维持最多 `MAX_VISIBLE = 3` 行，互不挤占）；
- **序号显示规则**：
  - 待生效队列仅 1 项时：不加编号，清爽显示：
    - `Model       deepseek-v4.1-flash (medium) -> deepseek-v4.1-flash (high)`
    - `Permission  Workspace Write -> Full Access`
    - `Usage       Show after turn`
    - `Shell       !git status`
  - 待生效队列 ≥ 2 项时：统一加 1-based 编号 `1. ` / `2. ` / `3. `，且所有行（含其下的 `Steering`）正文起始列严格对齐：
    ```text
    1. Model       deepseek-v4.1-flash (medium) -> deepseek-v4.1-flash (high)
    2. Permission  Workspace Write -> Full Access
    3. Usage       Show after turn
    4. Shell       !git status
    Steering       顺便把单元测试也补齐
    ```
- 窄宽安全截断复用 `folded_prefix` + `…`，样式统一使用 `style::muted()`。

### 11.4 `Esc` 依次撤销协议（LIFO）

在 `src/app/update/chat/stop.rs::escape_stop` 中（`ask.is_none()` 时）：
1. **优先**：若 `pending_steers` 非空，按原有逻辑 LIFO 弹出最近一条 `Steering` 回显输入框；
2. **其次**：若 `pending_steers` 已空且 `pending_actions` 非空，LIFO 弹出队尾最近一条 `PendingTurnAction`：
   - `Shell { full_text, .. }`：将 `full_text` 回显到输入框（支持用户继续编辑或删除），并弹 Toast `Cancelled queued shell`；
   - `Model(_)`：撤销待生效模型切换（保留本轮原模型），弹 Toast `Cancelled model switch`；
   - `Permission { .. }`：撤销待生效权限切换（保留本轮原权限），弹 Toast `Cancelled permission switch`；
   - `Usage`：取消待执行用量快照，弹 Toast `Cancelled queued usage`；
   - 标记布局脏并刷新状态行；
3. **最后**：当 `pending_steers` 与 `pending_actions` 全部清空后，再按 `Esc` 才进入原有“双击停止当前流”待命窗口。

### 11.5 轮末按 FIFO 顺序依次执行

本轮回到 `RequestState::Idle` 时（`steer::on_finish_ack` 成功、`mod.rs::on_turn_failed`、`mod.rs::on_stream_finished` AI Web 分支），在派发下一轮（`promote_after_finish` / `drain_queue` / `request_report_drain_if_idle`）之前调用 `pending_actions::flush_pending_actions(state, pane)`：

- 按 FIFO 顺序逐项 `remove(0)` 取出队列头部执行（启动前先捕获当前刚结束轮次的 `(input_tokens, context_limit)` 快照）：
  - `Model(pending)` → 一次性提交 `commit_pending_model_switch`（含 `chat.selection`、`ModelSwitchNoticeView`、`Effect::SetChatSessionModel` 及 `default_model`/工作区偏好持久化）；
  - `Permission { to_mode, .. }` → 调用 `permission_switch::commit_permission_selection_now` 落地沙箱模式、`PermissionSwitchNoticeView` 与 `Effect::PersistSandboxMode`；
  - `Usage` → 调用 `usage::execute_usage_command_with_context`（若同批前方刚提交过 `Model`，沿用切换前捕获的本轮上下文快照生成准确的 `◆ Usage` 卡片）；
  - `Shell { command, cwd, .. }` → 调用 `user_shell::submit_command_directly` 立即启动命令并 `break` 暂停推进，队列中其后的剩余项保留在 `pending_actions` 中，待该 Shell 终态（含 `on_user_shell_rejected` 拒发路径）触发 `on_user_shell_terminal` 时自动继续按 FIFO 推进；
- **并发互斥保护**：`request_report_drain_if_idle`、`parent_idle` 与 `compact_command` 均检查 `!has_running_shell() && pending_actions.is_empty()`（报告 drain 同时检查 `pending_steers.is_empty()`），防止队列 `Shell` 运行中子 agent 报告或 `/compact` 抢跑。

> **顺序保真**：如果用户流中依次排了 `1. Model -> 2. Shell(!cargo test) -> 3. Usage`，则轮末先完成 Model 切换并启动 `!cargo test`，等 `!cargo test` 结束再继续落 `Usage`；若是 `1. Model -> 2. Permission -> 3. Usage`（全为非阻塞瞬时动作），轮末一次性全部按序落地！

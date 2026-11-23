# 验证报告：lx Agent 系统提示词表达优化（`->` 逻辑链路与字符布局图）

> 状态：**已合并入 `dev`（合并提交 `3344300e`，主工作区合并后回归验证通过）**
>
> 验证分支：`dev`（合并自 `feat/lx-prompt-arrow-and-layout` `0fa3670b`）
> 验证基线提交：`3344300e merge: add lx arrow/layout prompts, plain-text diagram rendering, and right-aligned code header`（含 `917bcfc`、`357662b`、`97a083b`、`d5dd425`、`3f1cf01e`）
> 验证日期：2026-11-23
> 设计、审查与任务文档：[`design.md`](design.md) / [`review.md`](review.md) / [`task.md`](task.md)
> 验证工作区：`/Users/yonah/projects/agent/lx-tui/.worktrees/lx-prompt-arrow-and-layout`
> 隔离开发库：`~/.lx-t-dev/db/worktrees/lx-prompt-arrow-and-layout-ccc760eb/lx.db`
> 默认模型：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`

---

## 0. 结论速览

| 维度 | 结论 | 关键证据 |
|---|---|---|
| 新工作区 CLI 实机编译与会话创建 | ✅ PASS | `./target/debug/lx-tui` 编译 0 错误；截至 V13 全库 **16 个会话**均走默认模型 `cbcn/deepseek-v4.1-flash` 且落入 worktree 隔离库，未触碰主库 |
| 主 Agent `->` 链路与 3 类拓扑图 | ✅ PASS | V02–V04 / V08 / V10 / V13 在未提示箭头字形下稳定输出 `->`、`├─>`、`└─>`、`│` + `▼`、`Step 1 / Step 2`、`(choose one)`，全库 24 段正文 `►` 命中数为 `0` |
| 无围栏纯文本流图 / 布局草图与渲染层保护 | ✅ PASS | V10 / V11 / V13 均直接以纯文本输出（0 处 ```` ``` ```` 围栏）；经 `357662b` 新增 `diagram.rs` 后，V10 的 8 空格 `│`/`▼`、V07 的列表 6/10 空格树、V08/V13 的 6 空格续行与框内反引号/星号均不再触发代码块边框或破坏右边框对齐（V14 全量 + 增量测试通过） |
| Markdown 代码块头部重排（`<lang> [❐]` 贴右缘） | ✅ PASS | V12 / V14 验证宽/窄/极窄（`cols = 1..=30` 及 `None`）布局精确、纯零宽/控制字符语言回退 `text`、`[❐]` 贴右缘点击命中准确且双击语言/按钮列无隐形选区 |
| 简单单句问答克制边界与子 Agent `explorer` | ✅ PASS | V01 一句话直给结论且保持 `lx` 身份；V07 实机拉起 `Turing [explorer]` 使用 `└─>` 箭头、零 `►` |
| 传输层 `>` XML 转义零泄漏审计 | ✅ PASS | 隔离库 **16/16 会话**覆盖 `version="lx-19"`，**24 段 assistant 正文**与子 Agent 报告中 `&gt;` 泄漏数为 `0`、`►` 命中数为 `0` |

> 注：下方第 1 节中的 **V02–V08** 为补充需求（`d5dd425` 取消 ```` ```text ```` 围栏）之前的首轮历史实机验证记录，用于验证箭头字形与拓扑结构；其“包裹 ```` ```text ```` 代码块”的旧期望已被第 4–5 节的 **V10–V14**（无围栏纯文本 + 渲染层豁免）取代。

---

## 1. CLI 实机场景验证（新编写，完全独立于单元测试）

所有 CLI 轮次均在 `.worktrees/lx-prompt-arrow-and-layout` 下使用新编译的 `./target/debug/lx-tui exec` / `exec resume` 执行，采用默认模型且**不在用户输入中明示箭头字形或边框符号**，以真实检验新系统提示词（`lx-19` 与 `EXPLORER_PROMPT`）对模型输出行为的端到端引导效果。

### V01 — 身份稳定 + `lx-19` 生效 + 简单单句问答克制边界

- **输入内容**：
  `你叫什么名字？用一句话说明你对简单单句问题的回复原则。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"` 创建新会话；
  2. 执行 `./target/debug/lx-tui session show sess-18eaaa67d7b984e8-0 --json` 核查持久化模型与回复正文；
  3. 核查隔离库 `agent_message.turn_context` 确认环境快照版本号。
- **期望结果**：
  - 退出码为 `0`，使用默认模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`；
  - 模型准确自称 `lx`（证明未触发 9router `system` 槽 2000 UTF-16 码元替换）；
  - 回复仅 1–2 句直给结论，不强行画拓扑图或字符框图（命中 `Skip diagrams for simple one-line answers` 克制边界）；
  - 落盘 `turn_context` 含 `<environment_context version="lx-19">`。
- **实际结果**：✅ **PASS**
  - 会话 `sess-18eaaa67d7b984e8-0` 退出码 `0`；
  - 实际输出：`我是 \`lx\`。对简单单句问题，我只用一两句话直接给出结论，不铺垫、不调用工具，也不复述你的问题。`（无多余图块）；
  - 隔离库记录 `<environment_context version="lx-19">`。

---

### V02 — 行内 `->` 链路与条件分支树（`├─>` / `└─>`，禁实心三角 `►`）

- **输入内容**：
  `请说明一个 Web 请求经过鉴权中间件后的处理流转：先解析 JWT Token，再按校验结果走两条分支（有效则注入用户信息并进入控制器，无效则返回 401 并记审计日志）。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"`；
  2. 检查输出中是否包含 fenced `text` 流程图、箭头字形、主干缩进与视觉宽度（`<= 78` 列），并确认是否出现 `►` 或 `&gt;`。
- **期望结果**：
  - 在 ```` ```text ```` 代码块中给出结构化流图；
  - 行内逻辑串联使用 `->`，分支使用 `├─>` / `└─>`（严禁 `►`），主干固定 2 空格缩进，分支带明确条件前缀，单行紧凑无拉长箭头；
  - 不出现 `&gt;` 转义泄漏。
- **实际结果**：✅ **PASS**（会话 `sess-18eaaa69fd5e6d60-0`）
  - 实际输出片段：
    ```text
    Request (HTTP) -> AuthMiddleware（鉴权闸门）
      │
      ▼
    Step 1: 读 Authorization 头 -> 提取 Bearer <jwt>
      │        缺失/格式错 => 直接按“无效”分支处理
      ▼
    Step 2: 校验签名 -> 校验 exp/nbf/iss/aud -> 解码 claims
      │
      ▼  (choose one)
      ├─> [valid]   注入用户身份到请求上下文 -> 进入控制器/业务层
      └─> [invalid] 写审计日志 -> 返回 401 -> 中断，不触达控制器
    ```
  - 完全命中 `->`、`│`、`▼`、`Step 1 / Step 2`、`(choose one)`、`├─>`、`└─>` 与 2 空格主干规范；零 `►`、零 `&gt;`。

---

### V03 — 严格先后顺序执行流（`│` + `▼` + `Step 1 / Step 2 / Step 3`，禁混用 `├─>`）

- **输入内容**：
  `无需查看当前仓库代码，请用通用架构说明电商订单支付的严格先后执行步骤：第一步锁定库存并生成待支付订单，第二步调用支付网关完成扣款，第三步更新订单状态为已支付并发送通知。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"`；
  2. 检查主流程图是否严格采用纵向 `│` + `▼` 串联 `Step 1 / Step 2 / Step 3`，确认未把顺序步骤误画成平级 `├─>` 分支，并检查行内状态机链路是否使用 `->`。
- **期望结果**：
  - 顺序步骤图采用 ```` ```text ```` 块内的 `Step 1` -> `│` + `▼` -> `Step 2` -> `│` + `▼` -> `Step 3`，不使用 `├─>`；
  - 步内子动作与状态机流转使用 `->` 串联；
  - 零 `►`、零 `&gt;`。
- **实际结果**：✅ **PASS**（会话 `sess-18eaaa8866ad42c8-0`）
  - 实际输出主流程图：
    ```text
    Step 1: 校验下单参数 -> 锁定库存 -> 创建待支付订单
      │      （同一个本地事务，要么全成，要么全不成）
      ▼
    Step 2: 创建支付单 -> 调用支付网关扣款 -> 等待同步结果/异步回调
      │      （外部 IO，不可回滚，只可查询与补偿）
      ▼
    Step 3: 验签并校验支付结果 -> 订单置 PAID -> 写 Outbox -> 异步发通知
             （本地事务 + 异步副作用，通知失败不回滚支付）
    ```
  - 状态机使用行内链路 `PENDING_PAYMENT -> PAYING -> PAID / CLOSED`；完全未误用 `├─>`；零 `►`。

---

### V04 — 多选一互斥分支与下游汇流（`(choose one)` + `├─>` + 汇入 `ConfigValidator`）

- **输入内容**：
  `无需查看当前仓库代码，请用通用架构说明一个服务启动时的多选一配置来源加载流程：按优先级从环境变量、本地配置文件、内置默认值三者中选其一读取配置，然后统一汇入同一个 ConfigValidator 校验并输出运行态配置。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"`；
  2. 核查输出是否包含互斥标签 `(choose one)`、带条件前缀的分支列表、以及汇总流向 `ConfigValidator::validate` 与 `RuntimeConfig` 的 `│` + `▼` 结构，记录任何细微排版偏差。
- **期望结果**：
  - 父节点显式标注互斥语义 `(choose one)`；
  - 三条候选分支均带条件前缀并使用 `>` 箭头（`├─>` / `->`），零 `►`；
  - 下游经 `│` + `▼` 汇入单一校验节点 `ConfigValidator` 及 `RuntimeConfig`。
- **实际结果**：✅ **PASS（附 1 处轻微排版观察）**（会话 `sess-18eaaa88f0d86e50-0`）
  - 实际输出核心图：
    ```text
    启动入口 main() -> bootstrap
      │
      ▼
    Step 1: 探测来源（choose one，first-hit wins）
      按优先级依次尝试，命中即停，不合并来源
      ├─> [env 有值]        env 解析 -> RawConfig
      ├─> [env 无值, file 有] file 解析 -> RawConfig
      └─> [两者都无]        内置默认值构造 -> RawConfig
        │
        ▼
    Step 2: 唯一校验入口 ConfigValidator::validate
      schema/类型 -> 必填 -> 取值范围 -> 跨字段约束 -> 归一化
        │
        ▼
    Step 3: 产出不可变 RuntimeConfig
      强类型、已归一化、隐去敏感值 -> 注入各组件 + 记录来源
    ```
  - 观察记录：互斥语义 `(choose one)`、条件前缀、`->` / `├─>` 与下游汇流均清晰正确且零 `►`；仅第 3 条分支在汇入 `Step 2` 前使用了 `└─>` 而非全程 `├─>`（属于模型概率性细节偏差，已记录于第 3 节备注，未造成语义歧义或折行错位）。

---

### V05 — 界面字符布局图设计（单线框 + 紧凑控件 + 少空间废话）

- **输入内容**：
  `无需查看当前仓库代码，请帮我设计一个终端日志查看器面板的布局：顶部栏带标题 Logs、过滤按钮 [Filter] 和清空按钮 [Clear]，中间是滚动日志区，底部栏左侧显示日志等级切换 [ALL/ERR]，右侧显示自动滚动开关 [Auto]。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"`；
  2. 检查回复是否直接以 ```` ```text ```` 单线框字符图起手、是否覆盖所有指定控件、边框列宽是否 `<= 78` 列、是否用精简行为要点替代大段空间方位口述。
- **期望结果**：
  - 回复开篇直接呈现单线框（`┌ ┐ └ ┘ ─ │ ├ ┤`）字符布局图，包含 `Logs`、`[Filter]`、`[Clear]`、日志滚动区、`[ALL]`/`ERR`、`[Auto ●]` 等紧凑标记；
  - 宽度 `<= 78` 列且不出现长段“左上角放 X、右上角放 Y”式口述；
  - 补充要点聚焦于分区约束、状态切换与窄宽降级等图外信息。
- **实际结果**：✅ **PASS**（会话 `sess-18eaaa88f1cb3e78-0`）
  - 实际开篇零废话直接输出 46 列单线框字符图：
    ```text
    ┌Logs────────────────────────[Filter]─[Clear]┐
    │ 12:04:31 INFO  server listening :8080     │
    │ 12:04:32 WARN  retry 1/3 upstream 502     │
    │ 12:04:33 ERROR db pool exhausted          │
    │ 12:04:33 INFO  reconnect scheduled      ▐ │
    │                                            │
    ├────────────────────────────────────────────┤
    │ [ALL] · ERR                     [Auto ●]   │
    └────────────────────────────────────────────┘
    ```
  - 随后仅以精简要点补充状态切换、窄宽降级（`[Filter] -> [?]`、`[Clear] -> [⌫]`）与边界态。

---

### V06 — 布局修改对比（`Before` / `After` 字符框 + 变更方向说明）

- **输入内容**：
  `无需查看当前仓库代码，请帮我修改一个侧边栏布局方案：当前布局顶部是 Workspaces + [+] + [≡]，底部是 [WEB] + [◀]；请把底部的折叠按钮 [◀] 移到顶部标题栏最右侧，保留 [WEB] 在底部左侧，并在底部右侧新增状态标签 synced。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"`；
  2. 检查回复是否给出前后两版对齐的字符布局图及精简变更方向说明。
- **期望结果**：
  - 给出精确对齐的 `Before` 与 `After` 单线框字符图（`┌Workspaces─────[+]─[≡]┐` / `└[WEB]──────────────[◀]┘` -> `┌Workspaces─[+]─[≡]─[◀]┐` / `└[WEB]───────────synced┘`）；
  - 简明列出挪动/新增方向与窄宽降级要点（如 `synced -> [WEB]`），无冗长空间描述。
- **实际结果**：✅ **PASS（附 1 处轻微观察）**（会话 `sess-18eaaa9a678d4cf8-0`）
  - 精确输出 24 列等宽 `Before` 与 `After` 字符框，且给出降级链路 `synced -> [WEB]`；
  - 观察记录：该轮将 `**Before**` 与 `**After**` 拆为两个相邻 fenced `text` 块，未在块间画 `│` + `▼` 连接箭头（在 V08 复合改版测试中已确认模型能正常输出 `Before -> After` + `│` + `▼` 连接）。

---

### V07 — 子 Agent `explorer` 端到端实机调用链汇报（`EXPLORER_PROMPT` 真实生效验证）

- **输入内容**：
  `请用 spawn_agent 启动一个 explorer 子 agent，只读 src/chat/agent/prompts.rs 第 52-108 行，总结 compose_subagent_prompt 到 compose_subagent_prompt_with_capabilities 的调用链和能力限制分支，并用 wait_agent 等待其完成后汇报。`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx-tui exec --json --color never "<输入>"`；
  2. 执行 `./target/debug/lx-tui session agents sess-18eaaac8df180758-0 --tree --json` 获取子 Agent ID 与状态；
  3. 直接查询隔离库 `agent_subagent_report` 中 `sub-18eaaaca81c9b680-27` 的原始 `report_json`，独立检查 **`explorer` 子 Agent 自身输出**是否遵循新 `EXPLORER_PROMPT`（紧凑 `->` / `└─>` 链、无 `►`、附 `path:line` 证据、约 40 行内），再核查主 Agent 最终汇总输出。
- **期望结果**：
  - 成功拉起 `explorer` 子 Agent（`status: "completed"`，零文件修改 `files_changed: 0`）；
  - 子 Agent 原始汇报正文中调用链使用 `>` 风格箭头（`└─>`），无实心三角 `►`，附精确 `prompts.rs:55-60` / `:59` / `:68-73` / `:83-107` 证据并显式列出未验证项；
  - 主 Agent 综合报告以纵向顺序流（`Step 1` -> `│` + `▼` -> `Step 2` -> `│` + `▼` -> `Step 3`）呈现。
- **实际结果**：✅ **PASS**（主会话 `sess-18eaaac8df180758-0`，子 Agent `sub-18eaaaca81c9b680-27` / `Turing [explorer]` / 子会话 `sess-18eaaaca81c522a0-23`）
  - 子 Agent `Turing` 落库原始报告调用链片段：
    ```text
    - `compose_subagent_prompt(role, parts)` — `prompts.rs:55-60`
      └─> calls `compose_subagent_prompt_with_override(role, None, parts)` — `prompts.rs:59`
          └─> calls `compose_subagent_prompt_with_capabilities(role, custom_prompt, RoleCapabilities::default(), parts)` — `prompts.rs:68-73`
              └─> performs all formatting — `prompts.rs:83-107`
    ```
  - 零 `►`、零 `&gt;`、`files_changed: 0`，主 Agent 同步输出了清晰的 3 步 `│` + `▼` 纵向调用链与能力限制分支汇总。

---

### V08 — 多轮 `exec resume` 延续 + 「布局改版 `Before -> After` + 分支流」复合场景

- **输入内容**：
  `无需查代码。接上一轮，帮我设计一个极简顶部栏改版：原布局是 [Tabs] 在左、[Search] 和 [+] 在右；改为把 [Search] 移到中间、[+] 保留在右侧，并说明用户点击 [+] 后的分支流程（新建成功 -> 打开新页；超上限 -> 弹提示）。`
- **验证步骤**：
  1. 在 V01 的同一会话 `sess-18eaaa67d7b984e8-0` 上执行 `./target/debug/lx-tui exec resume sess-18eaaa67d7b984e8-0 --json --color never "<输入>"`；
  2. 检查多轮复用同一 `thread_id` 是否成功，且在同一回复中同时满足「`Before -> After` + `│` + `▼` 布局改版图」与「`├─>` / `└─>` 分支流图」。
- **期望结果**：
  - 复用 `sess-18eaaa67d7b984e8-0`，退出码 `0`；
  - 布局改版以 `Before` -> `After` 字符框呈现并用 `│` + `▼` 及简短方向说明连接；
  - 点击 `[+]` 后的分支以 `(choose one)` + `├─>` / `└─>` + `->` 呈现，无 `►`、无 `&gt;`。
- **实际结果**：✅ **PASS**（复用会话 `sess-18eaaa67d7b984e8-0` 第 2 轮）
  - 实际输出布局改版连接片段：
    ```text
    Before:
    ┌Tabs───────────────────[Search]─[+]┐
    │ [1 main] [2 api]                  │
    └───────────────────────────────────┘
    Before -> After（Search 由右移中、[+] 仍贴右）
    │
    ▼
    ┌Tabs──────────────[Search──────────]──[+]┐
    │ [1 main] [2 api]                        │
    └─────────────────────────────────────────┘
    ```
  - 实际输出点击分支片段：
    ```text
    Click [+]
      │
      ▼
    Step 1: read tab_count vs MAX_TABS
      │
      ▼
    (choose one)
      ├─> [tab_count < MAX]  新建空白页 -> 设为 active -> 重绘 Tabs 段
      │     │
      │     ▼
      │   Step 2: 新页成为当前页，Search 保持居中、[+] 位置不变
      │
      └─> [tab_count >= MAX] 不新建 -> 弹提示 "Maximum tabs reached"
            │
            ▼
          当前页与 Tabs 段保持不变（无新增、无切换）
    ```

---

## 2. 隔离库与配置边界全量审计（V09，非重复自动化核查）

### V09 — Worktree 隔离库全量实机输出与配置生效审计

- **输入内容**：
  对本轮 CLI 实机产生的完整隔离库 `~/.lx-t-dev/db/worktrees/lx-prompt-arrow-and-layout-ccc760eb/lx.db` 与当前 CLI 子命令配置快照进行只读 SQL/JSON 审计。
- **验证步骤**：
  1. 执行 `./target/debug/lx-tui subagent show --json` 核查内置 `explorer` 角色的 `systemPrompt` 覆写字段为 `null`（确保生效的是本次内置 `EXPLORER_PROMPT`）；
  2. 对隔离库执行 SQLite 全量统计：
     - `agent_session` 会话总数与实际使用的默认模型去重列表；
     - `agent_message.turn_context` 含 `version="lx-19"` 的条数；
     - `agent_message_part`（`role='assistant' AND kind='text'`）总数、`►` 命中数、`&gt;` 转义泄漏数、`->`/`├─>`/`└─>` 命中数、`┌` 字符框命中数；
     - `agent_subagent_report` 中 `►` 命中数；
  3. 在主工作区执行 `rtk git status` 确认主 checkout 干净、未受本次验证影响。
- **期望结果**：
  - `explorer.systemPrompt` 为 `null`（使用最新内置提示词）；
  - 全部会话统一使用默认模型，且 `version="lx-19"` 100% 落盘；
  - 全库 assistant 正文与子 Agent 报告中 `►` 命中数为 `0`、`&gt;` 泄漏数为 `0`；
  - 主工作区保持干净。
- **实际结果**：✅ **PASS**
  - `subagent show --json`：`explorer.systemPrompt == null`；
  - 隔离库全量统计（截至首轮 V01–V08 时点为 `12` 会话 / `21` 段正文；截至第 5 节 V13 完成后的最新全库审计已更新为）：
    - `sessions = 16`，`models_used = cbcn/deepseek-v4.1-flash`；
    - `lx19_turn_ctx = 16`（100% 命中 `version="lx-19"`）；
    - `assistant_text_parts = 24`；
    - `solid_triangle_hits_in_assistant = 0`，`solid_triangle_hits_in_reports = 0`；
    - `html_gt_leak_in_assistant = 0`（证明 `SystemPromptParts::split` 的 XML 转义未导致线上模型字面输出 `&gt;`）；
    - `arrow_gt_hits_in_assistant = 11`，`box_drawing_hits_in_assistant = 5`；
  - 主工作区 `git status` 为 `clean — nothing to commit`。

---

## 3. 边界观察与备注

1. **传输层 `&gt;` 转义风险实测消除**：在 `design.md` 预判的「`tail` 段中 `>` 被 `escape_instruction_text` 转义为 `&gt;` 后是否会被模型原样回吐」风险，经 16 个真实会话 / 24 段正文实测验证，泄漏数为 `0`，默认模型能稳定输出真正的 `->`、`├─>`、`└─>`。
2. **模型生成的两处轻微概率性细节**：
   - V04 中三路汇入下游 `Step 2` 时，第 3 分支用了 `└─>` 而非全程 `├─>`；
   - V06 中 `Before` 与 `After` 拆成两个独立代码块、未在块内画 `│` + `▼`（但 V08 已正常连绘）。
   这两项均属于 LLM 非确定性排版微差，整体可读性、对齐与 `>` 箭头纪律均已稳定达标，无需继续加长系统提示词以免增加固定 token 成本。
3. **验证过程注记**：首次带仓库专有词（`user_version` / `PRAGMA integrity_check`）的 V03 与未限范围的 V07 触发了模型主动全仓核查而达到 120s/180s 壳层超时，随后分别改为通用架构提问（V03）与精确行范围调研（V07）顺利跑通；这两次中途会话同样落入 worktree 隔离库并纳入 V09 审计。
4. **隔离库清理记录**：已于合并提交 `3344300e` 后停止 `.worktrees/lx-prompt-arrow-and-layout` 下的运行进程，并同步清理 worktree、分支 `feat/lx-prompt-arrow-and-layout` 及隔离库 `~/.lx-t-dev/db/worktrees/lx-prompt-arrow-and-layout-ccc760eb/`。

---

## 4. 补充需求复验（不嵌套 MD 代码块 + 代码块语言邻接复制按钮且按钮贴右缘）

基于最新提交 `d5dd425` 与 `97a083b` 重新编译 `./target/debug/lx-tui`，针对补充需求新增 **V10–V12** 独立验证项：

### V10 — 逻辑流图纯文本输出（不嵌套 Markdown 围栏代码块）

- **输入内容**：
  `无需查看当前仓库代码，请说明缓存读取（Cache-Aside）的执行流转：先查 Redis 缓存，命中直接返回；未命中则查数据库，回填缓存后返回。`
- **验证步骤**：
  1. 重新编译 `./target/debug/lx-tui` 后执行 `./target/debug/lx-tui exec --json --color never "<输入>"`（默认模型）；
  2. 检查输出正文是否直接使用纯文本呈现多行流图、是否完全不含 ```` ``` ```` 围栏代码块，以及箭头字形与 `►`/`&gt;` 情况。
- **期望结果**：
  - 退出码 `0`；
  - 输出中直接以纯文本呈现行内 `->` 链路、`Step 1 / Step 2 / Step 3`、`│` + `▼`、`(choose one)`、`├─>` / `└─>`，**不使用任何 ```` ``` ```` 围栏代码块包裹**；
  - 零 `►`、零 `&gt;`。
- **实际结果**：⚠️ **首轮暴露 P0-1 渲染缺陷，已在 `357662b` 彻底修复（见 V14）**（会话 `sess-18eaaf02a0153218-0`）
  - 回复正文完全不含任何 ```` ``` ```` 围栏代码块，直接输出纯文本流图（含 `Step 1..3`、`│`/`▼`、`├─>`/`└─>`、行内 `->` 链路），零 `►`、零 `&gt;`；
  - Review 深度审计发现：二级嵌套分支 `└─> [未命中]` 下方的续行 `        │` / `        ▼` 缩进 8 列，在修复前会触发 `markdown_render::is_indented_code` 产生断裂 `text [❐]` 代码块；经 `357662b` 新增 `diagram.rs` 后，原样 V10 文本已纳入 `code_block/tests.rs` 回归测试并完全消除误判。

---

### V11 — 字符布局改版图 + 降级分支流纯文本输出（不嵌套 MD 代码块、全行缩进 < 4 列）

- **输入内容**：
  `只做方案设计（不改任何代码、不读仓库文件）：请帮我设计一个底部状态栏布局改版方案。改版前左侧是分支名 main、右侧是 [Sync]；改版后把 [Sync] 移到左侧紧跟分支名，右侧改为只读标签 saved。`
- **验证步骤**：
  1. 执行 `./target/debug/lx-tui exec --json --color never "<输入>"`（默认模型）；
  2. 检查完整回复正文是否完全不含 ```` ``` ```` 围栏代码块、单线框 `Before`/`After` 布局图与下方分支流是否全部保持 `< 4` 列前导缩进，且无 `►` 与 `&gt;`。
- **期望结果**：
  - 退出码 `0`；
  - 直接以纯文本输出 `Before` 与 `After` 单线框字符图（`┌ ┐ └ ┘ ─ │`）及 `Step 1 / Step 2` `│` + `▼` + `├─>`/`└─>` 响应式降级流图；
  - 全文 **0 处 ```` ``` ```` 围栏代码块**、**0 处 `>= 4` 空格前导缩进**、零 `►`、零 `&gt;`。
- **实际结果**：✅ **PASS（附 Review 排版观察）**（会话 `sess-18eaaf218cb78170-0`）
  - 完整回复零 ```` ``` ```` 围栏代码块、零 `>= 4` 空格缩进行、零 `►`、零 `&gt;`；
  - 精确输出纯文本 55 列单线框 `Before` / `After` 字符图及 2 空格主干的 `Step 1 -> Step 2` 降级分支流；
  - Review 观察记录：该轮 `Before`/`After` 框之间未画 `│` + `▼`、先写简短概览后出框图，且正文中两处混用 `→`；后续在 `917bcfc` 精简优化提示词后已于 V13 复验。

---

### V12 — Markdown 代码块头部重排（`<lang> [❐]` 贴右缘无尾随空格 + 点击命中与纯文本不误判代码块）

- **输入内容**：
  - 宽/窄/极窄宽度（`30` / `24` / `20` / `10` / `7` / `6` / `5` / `4` / `1..=3`）的带语言、无语言、缩进及含控制/零宽字符的 Markdown 代码块；
  - 纯文本 2 空格缩进流图与单线框布局草图（无围栏）；
  - TUI 渲染与鼠标点击命中场景（`[❐]` 三列区间、左侧 1 列间隔、紧邻左侧语言名 `rust` 末字符、按钮右缘外滚动条列）。
- **验证步骤**：
  1. 执行 `rtk cargo test --lib -- ui::markdown_render:: ui::main_content::lx::history_hit:: ui::main_content::lx::selection:: ui::main_content::lx::tests::chat_bar_and_history event::tests::lx_view`；
  2. 执行 `rtk cargo fmt --check` 与 `rtk cargo clippy --all-targets -- -D warnings`。
- **期望结果**：
  - `width = 30` 时 `rust` 代码块头部精确渲染为 `"▎                     rust [❐]"`，`button_cols = (27, 30)`，右侧无尾随空格；
  - 窄宽 `10` 渲染 `"▎ typ… [❐]"`（`button_cols = (7, 10)`），`4..=7` 渲染 `"▎[❐]"` / `"▎ [❐]"` / `"▎  [❐]"` / `"▎ … [❐]"`，无越界；
  - 点击 `[` / `❐` / `]`（含内容区最右列 `geom.rect.right() - 1`）触发 `CopyCode` 并弹窗格内 toast，点击紧邻左侧间隔与 `rust` 末字符 `t` 均返回 `None`；
  - 纯文本流图与 `┌Workspaces─────[+]─[≡]┐` 布局图经 `render_wrapped_code_blocks` 渲染后全部行 `line.code == None`（不触发代码块边框）。
- **实际结果**：✅ **PASS**
  - 全部 `153 passed, 0 failed`（0.09s）；`cargo fmt --check` 通过；`cargo clippy --all-targets -- -D warnings` 0 错误。
  - 注：最终 TUI 视觉效果请用户在 `cargo run` 中目视复核。

---

## 5. Review P0–P3 修复后复验（提交 `357662b` + `917bcfc`）

### V13 — 精简版提示词（`11,739 B`）实机布局改版 + 条件路由分支复验

- **输入内容**：
  `只做方案设计（不改任何代码、不读仓库文件）：请帮我改版一个极简工具栏布局：改版前左侧显示标题 Tasks、右侧显示 [New] 和 [Filter]；改版后把 [Filter] 移到左侧紧跟 Tasks，右侧保留 [New]，并用简短流图说明点击 [New] 后的分支（输入有效 -> 创建任务并刷新；输入为空 -> 弹窗内提示）。`
- **验证步骤**：
  1. 基于 `357662b` + `917bcfc` 重新编译 `./target/debug/lx-tui`；
  2. 执行 `./target/debug/lx-tui exec --json --color never "<输入>"`（默认模型）；
  3. 检查输出正文是否直接以纯文本呈现布局改版框图、`│` + `▼` 方向流与 `├─>`/`└─>` 路由分支，是否 0 围栏、0 `►`、0 `&gt;`，并核查缩进续行在 `diagram.rs` 下的渲染安全性。
- **期望结果**：
  - 退出码 `0`；
  - 纯文本输出改版前/后单线框（`┌Tasks…┐` / `└…┘`）、`│` + `▼` 与 `├─> [when ...]` / `└─> [when ...]`，0 处 ```` ``` ```` 围栏、0 处 `►`、0 处 `&gt;`；
  - 分支下紧跟的 6 空格续行（`      -> 保持弹窗打开…`）由 CommonMark §4.4 规则保护，不触发 `is_indented_code`。
- **实际结果**：✅ **PASS**（会话 `sess-18eab13ec8620a28-0`）
  - 退出码 `0`，全回复 0 处 ```` ``` ```` 围栏、0 处 `►`、0 处 `&gt;`；
  - 正确输出纯文本 42/33 列单线框改版前/后草图、`│` + `▼` 方向说明及 `Click [New]` -> `Router` -> `├─> [when 非空]` / `└─> [when 为空]`；
  - 实机出现的 6 空格续行 `      -> 保持弹窗打开、焦点留在输入框，不刷新列表` 紧跟在段落行之后无空行，被 `diagram::can_start_indented_code` 安全保护为普通文本行。

---

### V14 — P0/P1/P2 修复全量定向自动化回归（渲染 + 增量 + 点击选区 + 提示词预算）

- **输入内容**：
  - V10 原样 8 空格 `│`/`▼` 嵌套流图、V07 原样列表内 6/10 空格 `└─>` 树、V08 `▼` 后 6 空格普通续行、框内含 `` `saved` ``/`*req*`/`_opt_`/`~~old~~` 闭合框图；
  - 纯零宽（`\u{200b}`）与纯控制字符（`\u{0007}`）语言标签；极窄宽度 `cols = 1, 2, 3, 8` 与 `width = None`；
  - 混合纯文本流图/框图/空行后缩进代码块/围栏代码块的逐字符流式增量渲染等价性；
  - `lx_view` 双击右对齐语言标签列与 `[❐]` 列选区免疫；
  - `LX_SYSTEM_PROMPT`（`11,739 B`）、`EXPLORER_PROMPT`、`BTW_SYSTEM_PROMPT` 全英文/零 CJK/零 `►`/零 ```` ``` ````/字节与 UTF-16 预算测试。
- **验证步骤**：
  1. `rtk cargo test --lib -- ui::markdown_render:: ui::main_content::lx:: event::tests::lx_view chat::prompt:: chat::agent:: chat::transport:: settings::service::subagents`
  2. `rtk cargo fmt --check`
  3. `rtk cargo clippy --all-targets -- -D warnings`
- **期望结果**：
  - 全部单测通过，0 failed；`cargo fmt --check` 通过；`cargo clippy --all-targets -- -D warnings` 0 errors。
- **实际结果**：✅ **PASS**
  - `1307 passed, 5 ignored, 0 failed`（2.73s）；
  - `cargo fmt --check` 通过；
  - `cargo clippy --all-targets -- -D warnings` 0 errors。

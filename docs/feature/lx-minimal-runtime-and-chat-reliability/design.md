# lx Minimal：FreeHand 式会话、阅读位置与委派兼容性

2026-12-28 · **已交付并合并 `dev`（仅交付 B 与 C；A. Minimal 模式按用户决定取消移除）** · [执行与验收清单](task.md)

> **交付结论**：经用户确认，**A. Minimal 模式**（入口、DB v59、Daemon v4、`$LX_TRANSCRIPT` 可编辑上下文与菱形卡片）已整体取消并从合并分支移除；仅保留并合并 **B. 聊天阅读位置防跳动（`6651cf63`）** 与 **C. OpenAI Responses 子 agent 委派 schema 与 `null` 占位兼容（`f09c1ac4`）** 至 `dev`。下文 A 节内容仅作历史方案存档。

lx 源码基线 `40aebf80348d0bd56d6f2d0cef6d14c99db56fee`。参考 [microsoft/FreeHand](https://github.com/microsoft/FreeHand/tree/4d9a82a64d6561cbca5931d6e471a29c03294637) `4d9a82a64d6561cbca5931d6e471a29c03294637`。以下行号指这两个基线。标有“拟议”的类型、协议、伪代码和测试是审核对象，不代表已经存在。

## 1. 审核摘要

| 交付 | 用户可见结果 | 验收时最有区分度的证据 |
| --- | --- | --- |
| A. Minimal | 首页选 `Minimal`，用同一个 lx 聊天界面运行轻量 agent；恢复后仍是该模式 | 实际送出的工具名恰好是 `bash`、`ask`；模型删掉一段旧历史后，下一次请求和重启续问均不再携带该段，TUI 仍可查看原文 |
| B. 阅读位置 | 上翻阅读期间，回复结束、重连或后台回填不会抢走视口 | 必须执行完结算引发的数据库重载，再重建渲染快照；原阅读块仍在原屏幕行或合法最近位置 |
| C. 委派兼容 | 支持委派的入口可在 Responses 全字段输出条件下合法发起委派 | 从真实生成的工具声明构造全字段合法输入，只建一个子会话；双非空、伪图片字段仍零派发 |

三项独立验收。C 针对已有委派入口，**不能为了验证 C 而给 Minimal 添加子代理**。B 由主聊天共用，不能只在新模式生效。

### 1.1 Grill Me 已确认的十一项决定

1. 对齐 FreeHand **运行机制**；保留 lx 的完整聊天界面、权限与审批策略。
2. 允许模型重写独立的模型上下文副本，支持删减、摘要和重排；保护系统指令、当前用户输入及在途调用。合法修改跨轮、跨恢复保留，失败可回退。
3. `Minimal` 为 Native 后面的一级入口。空首页左右键或点击选择，首轮后锁定；`/resume` 自动恢复，`/new` 可以重新选；新窗格默认 Native。
4. 采用交互版边界：`bash` 执行，`ask` 结构化提问。无 `ask_async`、MCP、原生文件工具、计划工具或委派工具。
5. 保留受信任的 `AGENTS.md`，独立于短提示预算。Skills、MCP、子代理目录不自动注入。
6. 主聊天仅主动发送、主动打开会话、手动回到底部恢复跟随。底部用户继续跟随；离底用户在结算、重连、后台报告、自动轮和图片回填时继续阅读。子视图维持现有交互。
7. 委派问题从只分析扩展为兼容性修复，覆盖 `spawn_agent` 与 `send_input`。
8. 从参数定义消除歧义；合法旧形状与明确的 `null` 占位兼容。两个非空输入即使相同也拒绝，不猜优先级。
9. Minimal 的前台 Bash 到期终止，默认 120 秒，范围 1–86400 秒。显式脱离的后台工作另计。
10. 平时不做阈值压缩或闲时清理。只有下一次请求已放不下时，允许一次有界、可能计费的摘要；失败停止并给出可操作的反馈。
11. 无头 `lx-tui exec resume` 按 ID 或 `--last` 解析到 Minimal 时，在写入前拒绝并提示使用 lx `/resume`。不得回落为 ExecTurn，不得自动选上一条非 Minimal 会话。

### 1.2 需要本轮审核的实现选择

| 决策 | 拟议方案 | 主要取舍 |
| --- | --- | --- |
| 数据库 | 用一张按会话关联的扩展表同时表示 Minimal 身份和最近一次已接受的上下文；保持原表约束 | 避免重建高关联主表；必须统一查询入口并防止新旧 daemon 混用 |
| 可编辑格式 | 可读 JSON，文本可改，工具按已完成的调用组引用；模型能把组替换为摘要，不能伪造执行结果 | 比上游任意改原生 API 数组更窄，避免跨模型签名、图片和工具配对失效 |
| 文件所在位置 | 执行端沙箱已有可写临时根下的本轮独占目录；数据库保存接受的版本 | 不把聊天内容放进项目目录；只读沙箱下明确提示本轮不能编辑 |
| Plan 边界 | Minimal 新会话用 Build 语义和当前沙箱；不提供 Plan 切换。已处于 Plan 的绑定会话不能借入口切换绕过限制 | 不把任意 bash 当只读工具，不自动将已有 Plan 会话调成 Build |
| 委派传输 | 只改 Responses 的两个工具声明，唯一输入为 `items`，兼容解析留在公共解析器 | 隔离其他协议；需要处理动态角色说明以及旧会话参数 |
| 交付顺序 | 先 B、C 两项独立回归，再落地 A；各阶段均在两份文档获批后启动 | 不让基础缺陷被新模式的测试掩盖 |

### 1.3 第二版复审记录

下表是**文档中已修订的问题**，不是已经通过的测试。P0 指原方案有机会越过权限、丢数据、重复执行或多次计费；P1 指行为不一致或缺少足够的验收证据。

| 等级 | 首版缺口及复核结果 | 修订位置 | 验收编号 |
| --- | --- | --- | --- |
| P0 | `exec resume` 写消息后固定选 `ExecTurn`，可能让 Minimal 脱离工具约束 | §3.4 | A-18 |
| P0 | `bash` 只在执行器新增分支，会错过按名称判断的命令策略和 Hook | §4.1–4.2 | A-19、A-20 |
| P0 | 文件版本、DB 版本与压缩边界未关联；候选失败可能漏掉新输入 | §3.2、§5.4–5.5 | A-21–A-23 |
| P0 | 复用普通压缩入口会微压缩、滚动分块和重试；主请求还缺溢出分流 | §5.6–5.7 | A-24、A-25 |
| P0 | 内层拒绝对账不代表外层停止；过期结果仍可能覆盖工作模式和沙箱 | §6.4 | B-11、B-12 |
| P1 | 展开状态含位置下标；撤回选中居中被误归为异步回填 | §6.3–6.5 | B-13、B-14 |
| P1 | 只改 Responses 参数会丢角色指导；纯文本成功不能证明兼容图片或送达 | §7.4–7.6 | C-09–C-12 |

### 1.4 从用户操作到发包：一条可检查的主线

以临时项目中有 `AGENTS.md`、两个 MCP、三个 Skill 为例。以下是预期行为，不是实机日志。

| 时刻 | 用户在 lx 看到的内容 | 宿主必须能证明的事实 |
| --- | --- | --- |
| 打开新窗格 | 默认 `Native`；右移一次到 `Minimal` | 尚未创建会话或启动模型；原窗格的选择不变 |
| 发送“找出解析失败的原因，先问清输入格式” | 普通用户消息和流式回复 | 会话身份与消息一起提交；首个请求只有短框架提示、受信任指令、必要环境和显式输入；工具名恰为 `bash` 和 `ask` |
| 模型调用 `ask` 后回答 | 原有问答面板，回答后继续 | 等候期间零采样；问题结果按原 `call_id` 返回一次，工具选择不变化 |
| 模型调用 Bash 检查文件 | 命令卡、运行状态、输出和退出状态 | 执行命令与获准命令一致；每个成功模型步只更新一行计量 |
| 第二轮模型删除旧检查输出 | 旧工具卡仍可展开 | 新请求不再带原输出，保留当前输入、刚完成的编辑调用与结果；历史本身未被修改 |
| 途中上翻，回复结束 | 保持阅读原段落 | 数据库用量和富卡片已同步，视口未被对账重置 |
| 重开并 `/resume`，再问一句 | `[Minimal]` 标识和完整历史 | 打开动作不发包；续问从有效投影加后续原始记录构建，不重新注入被删除的原文 |
| 同一 ID 交给 `exec resume` | 提示回到交互式 lx | 当前 ID 的消息数、修订号、用量和子会话数都不变 |

## 2. FreeHand 实际契约及对应关系

参考仓库位于 `/Users/yonah/projects/reference/FreeHand`。CodeGraph 初始化结果：318 个文件、8,939 个节点、42,125 条边；Codebase Memory 项目 `Users-yonah-projects-reference-FreeHand`，full 索引，0 跳过，1 个部分解析文件为 Web 样式。两个图均已查到运行时代码。lx 使用主目录对应的 `Users-yonah-projects-agent-lx-tui`，不混用同名旧索引。`src/chat/tools/subagent.rs` 的局部解析缺口已直接核对原文件。

| 参考证据（路径相对 FreeHand） | 观察到的行为 | lx 采用方式 |
| --- | --- | --- |
| `README.md:145–178`、`src/freehand/prompt.md:1–7` | 描述循环、工具、可编辑记忆、计量和停止条件，约 200 个英文词；人用界面仍有历史、恢复和中断 | 约 200 词以内的英文框架说明；沿用 lx 身份和界面，不把营销数据当 lx 性能指标 |
| `src/freehand/runtime/agent.py:277–324,814–822,977–991` | 基础 `bash(command, timeout_s?)`，交互版要求 `description`，按条件增加 `request_user_input`，提示同步切换 | 提供 `bash(command, description, timeout_s?)` 和已有同步 `ask`；不再注册同义提问工具 |
| 同文件 `1660–1736` | 真实 Bash、工作目录、合并输出、超时清理、退出码与耗时；默认 120 秒，硬范围 1–86400；长输出保留头尾 | 复用 lx 会话进程管理、沙箱、停止和输出存储；改变此调用的到期动作，不能只改工具名 |
| 同文件 `1066–1128,1999,2054–2061,2211–2218` | 读取编辑后的 `transcript.json`，补回文件快照以后的尾项；请求接受后才转为 last good；拒绝可回退 | 编辑文件是候选，可信尾项归宿主；接受后保存跨轮版本；不写回原始消息 |
| 同文件 `1828–1837` | 一行报告步号、当前窗口、累计输入、缓存、输出、已知费用和耗时 | 追加模型可见的短计量行，不混入用户正文，不产生额外 usage 记录 |
| `README.md:167–178`、`src/freehand/runtime/agent.py:1544–1654,2024–2053` | 默认关闭常规自动压缩，窗口耗尽保留兜底 | Minimal 单独走触底分支；强制摘要最多一次，保留可恢复的历史 |
| `docs/config.md:11,68,290,426`、`README.md:41–43` | 项目指令受信任状态影响；上游不提供 lx 的沙箱模型 | 使用 lx 可信指令来源、已生效权限和 Hook。模式选择不授予额外权限 |

本次借鉴的是运行时行为。在 Rust 主程序中实现，参考项目不参与编译或部署。FreeHand 支持直接编辑供应商数组、追加图片等能力；本设计通过已授权历史引用及 lx 附件入口处理图片，不把任意路径、签名或系统消息作为可编辑数据。

## 3. A1：从首页到运行时

### 3.1 入口与交互

`src/app/state/lx.rs:130–174` 的 `LxEntry` 是首页入口；`src/chat/work_mode.rs:36–71` 的 `WorkMode` 是 Build/Plan 权限语义。两者不能合并。拟议首页标签顺序：

**Native · Minimal · Hybrid · Automation · Web**

| 位置 | 拟议变化与不变量 |
| --- | --- |
| `src/app/state/lx.rs` | `LxEntry::ALL` 增加 Minimal；前后循环从同一顺序推导；`uses_local_chat()` 包含它，`is_hybrid()` 不包含。独立区分“可本地聊天”和“可委派/可切换 Plan”。 |
| `src/app/update/pane.rs:615–633,724–764`、`src/app/update/pane/entry.rs:8–185` | 沿用 `home_nav_ready`，键盘和点击共享前置条件。已有草稿、浮层、加载、正在发送、Shell 队列时不越过原守卫；Web 专用面板只能选 Web。`Tab` 仍属于 Web 二级焦点，Minimal 不复用 `Shift+Tab`。 |
| `src/ui/text.rs:91–149`、`src/ui/main_content/lx/brand.rs:71–99` | 英文标签 `Minimal`，Tip 拟为 `uses bash, asks questions and manages context`；标题、入口样式、品牌像素复用现有语义色。只呈现参与本模式的项目指令计数，避免把 MCP/Skills 计数显示成可用能力。 |
| `src/ui/main_content/lx/page_layout.rs:223–305`、`src/ui/main_content/lx.rs:399–416` | 现有横排宽度按标签显示列和间隔求和，放不下转竖排。五项竖排高度不足时，优先收起 Tip、装饰和资源行；仍不足则仅显示当前项及左右切换提示，当前项和方向的点击热区来自同一布局。不可留下隐藏命中区。 |
| `src/app/state/lx/slash.rs:800–825`、`src/app/update/chat/mod.rs:285–521` | 选项过滤与手输命令执行共用能力判断。保留 `/new`、`/resume`、`/model`、`/usage`、`/rewind`、`/compact`、`/cd` 等会话操作以及用户自用 `!`；屏蔽 `/btw`、`/plan`、`/build`、委派/外部 agent 专属操作与相关提及。预处理先于通用命令分派，禁止隐藏后仍可手输触发。 |

`/new` 仅解除本窗格绑定并回首页，不删除旧会话；拟保留当前入口为选中项。`/rewind` 到空历史时只要仍绑定 session，不能在该 ID 上换入口；要换模式必须新建会话。切换入口时清除上一个入口专属的面板、草稿引用状态和缓存键，不影响其他窗格。恢复失败不能先把已绑定窗格换成半初始化的 Minimal。

### 3.2 模式透传和持久化

现状 `src/db/mod.rs:48` 为 v58。`src/db/migration.rs:558–566` 的 v40 列有硬约束：

```sql
CHECK (entry_mode IN ('native', 'hybrid'))
```

另外 `src/db/chat/mod.rs:432`、`src/db/chat/user_shell.rs:129` 把非 `hybrid` 值归入 `native`。仅修改 UI 会造成首轮、`!` 首条记录、恢复或后台续跑改变工具权限。直接向旧列写 `minimal` 会违反约束。

**拟议扩展**：`entry_mode` 继续表示本地执行族，新增扩展行表示 Native 族中的 Minimal 专用运行时。逻辑入口在进程间和查询结果中明确为 `minimal`。下列为 DDL 草案，迁移版本在实施时核对，若仍为 v58 才用 v59。

```sql
CREATE TABLE agent_minimal_context (
    session_id TEXT PRIMARY KEY NOT NULL
        REFERENCES agent_session(external_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    format_version INTEGER NOT NULL DEFAULT 1,
    base_checkpoint_id TEXT,
    through_sequence INTEGER,
    through_message_id TEXT,
    projection_json TEXT,
    CHECK ((through_sequence IS NULL AND through_message_id IS NULL AND projection_json IS NULL
            AND base_checkpoint_id IS NULL)
        OR (through_sequence IS NOT NULL AND through_message_id IS NOT NULL AND projection_json IS NOT NULL))
);
```

- **身份与内容分开判断**：有行且父行为本地主会话 `native` 即 Minimal。首轮只插空行，表示尚无自定义投影；`projection_json` 中空数组是模型有意删除旧前缀，不等于 `NULL`。清空投影只更新列，不删身份行。Hybrid 加扩展行、无效版本、数据库查询失败一律阻止发包并报告，不降级为 Native。`base_checkpoint_id` 是构建这份投影时的活跃检查点标识，允许确实没有检查点；与版本及边界一起验证，见 §5.5。
- **原子创建和读取**：`begin_turn_with_attachments_and_mode`、`begin_user_shell_with_mode` 在建会话的同一事务写身份。存量 Native/Hybrid 无需回填。查询单会话、历史列表、收藏统一复用同一逻辑映射；列表用关联查询避免逐行查库。`src/db/chat/hybrid.rs:329–346`、`favorite.rs:18–58`、`src/app/state/lx/slash/history.rs:40–59` 显示 `[Minimal]`。DB 不依赖 UI 枚举。
- **启动与恢复**：`src/db/service/chat.rs:651–658`、`chat_load.rs:160–220`、`src/event/daemon.rs:347–360`、`src/daemon/coordinator/engine.rs:565–619`、`engine/background.rs:277` 统一编解码；新会话只接受已知值，续轮以数据库身份为准，客户端冲突返回错误。禁止失败后自动改成本地 Native 重发。
- **协议升级**：`src/daemon/protocol.rs:11` 当前为 v3，`src/daemon/discovery.rs:343–379` 对同协议旧实例允许降载复用。旧端会把未知入口解读为 Native，属于不兼容变更。拟将协议递增到 v4（实施时复核）；沿用发现流程的空闲替换与忙碌拒绝，不强停旧任务。协议升级影响所有使用共享 daemon 的客户端，需在实施前确认该取舍。
- **分叉与回退**：`src/db/chat/fork.rs:38–137` 按真实 `sequence` 截断。子会话继承身份，只有边界完整包含、相关 ID 能重映射时才复制投影；否则在新 ID 上重建剩余历史。父子不得共享可编辑文件。撤回、删除或手动压缩穿过投影覆盖范围时，在同一写事务清空失效投影并递增版本；优先从剩余原始消息和有效检查点重建，禁止复活被撤回内容。删除会话由外键清理。
- **版本与回滚**：此表不重建 `agent_session`。上线前用临时库和库副本校验外键、完整性、行数及老会话；防止旧客户端把身份误判为 Native。回滚时先停新入口写入，旧程序不得直接打开含 Minimal 的新库；若必须降级，停进程并使用升级前备份，新写入数据先单独保全。不得靠手改 `user_version` 降级。

### 3.3 装配必须早于默认注入与裁剪

Step 1: 首页选择 -> 冻结入口 -> 建会话或校验已绑定身份
  │
  ▼
Step 2: 本地或 daemon 启动 -> 选择目的与工具面 -> 构造模型上下文
  │
  ▼
Step 3: 采样 -> 工具校验与执行 -> 接收候选上下文 -> 下次采样

`src/event/chat/stream_start.rs:180–273,401–555,598–774,835+` 当前按 `is_hybrid` 组装目录、提示尾部与工具；`src/event/chat/timeline.rs:146–218` 委托 `src/chat/context/mod.rs:396–648` 的 `assemble`。后者在身份提示之后会按预算从后往前装箱，超限可能先截断。Minimal 必须在此之前选历史来源，不能先调用完整 Native 装配，再删字符串或替换工具。

拟议关键分派（示意，省略其它入口）：

```rust
LxEntry::Minimal => RequestPurpose::MinimalChat,
RequestPurpose::MinimalChat => Some(ToolSurface::Minimal),
ToolSurface::Minimal => &["bash", "ask"],
```

1. `src/chat/events.rs:242–276,333–359` 的普通与按深度分派、`src/chat/agent/mod.rs:59–229` 的白名单、`src/chat/tools/schema.rs` 的声明必须一致。`CompactSummary` 等无工具请求保留空工具面。不能把 `bash` 加进所有 Main 工具数组。
2. `src/chat/agent_loop/tool_batch.rs:412–423` 有显式 `request.tools` 时按声明判断，否则回退到 surface。Minimal 在两条分支都要满足专属白名单，显式列表只能再收紧。`admission.rs:27–48` 与 `agent_loop/mod.rs:1098–1185` 的串行、并行、Hook 改参后都要拒绝越权名称。不得通过别名、控制工具早分支绕过。
3. 不构造额外 MCP/Skills/外部代理快照、不等待这些目录就绪，不在首轮或后续 `turn_context`、提示尾部变更、历史回放中重新注入。保持工作区信任、沙箱、工具否决 Hook、取消、流式输出、计费和审计；Hook 或用户显式附加内容不能提升为系统指令。`@` 文件/目录仅提供用户显式引用，图片沿用 lx 附件管线。
4. `src/chat/prompt.rs:25–28,509–586` 保留 `AGENT_NAME` 唯一身份源，按规范更新提示版本及测试。Minimal 有独立短模板；首段稳定，继续经 `SystemPromptParts::split`，单段上限 2000 UTF-16 码元。项目指令、真实目录、权限、临时路径和用量是单独的受保护上下文，按变更更新。缓存键含入口与模板版本，避免重用 Native 尾部。

拟议英文模板，`{agent_name}` 是由 `AGENT_NAME` 生成的占位，首行沿用现有身份格式。`$LX_TRANSCRIPT` 仅在实际可写时描述为可编辑：

> You are {agent_name}, a coding agent. Reply in the language of the user's current request unless asked otherwise.
>
> The runtime sends this conversation, executes your tool calls and returns their results. You choose how to do the work. Use bash for commands and ask for structured questions. Commands run in the session working directory under the current permissions. A foreground command that reaches its timeout is stopped.
>
> When available, $LX_TRANSCRIPT points to a JSON file of editable history. You can shorten, reorder or remove entries and replace groups with notes. Keep the revision and existing references intact. Valid changes take effect on the next request. The current user request, runtime instructions and pending calls are preserved separately.
>
> A meter reports context, tokens, cost when known, and elapsed time. A reply without tool calls ends the turn.

### 3.4 谁可以创建、恢复和续写这条会话

`source` 判断主会话与子会话，`entry_mode` 是数据库现有的执行族，`WorkMode` 是权限状态；三个维度不可互相替代。拟用一个纯映射函数将数据库事实解码为逻辑入口，在 UI、daemon 和 CLI 共用同一判断，而不让 DB 引用 `LxEntry`。先核验工作区归属，再按下表判定：

| `source` | `entry_mode` | 扩展行 | 逻辑入口或处理 |
| --- | --- | --- | --- |
| `native` | `native` | 无 | Native，沿用旧行为 |
| `native` | `native` | 有，格式受支持 | Minimal；即使 `projection_json IS NULL` 也一样 |
| `native` | `hybrid` | 无 | Hybrid |
| `native` | `hybrid` | 有 | 数据矛盾，拒绝启动并记录脱敏原因 |
| 子会话、BTW 或其他来源 | 任意 | 任意 | 不允许作为本地主会话恢复，沿用专属入口 |
| 查库失败、格式版本未知、非法枚举 | 任意 | 任意 | 错误返回，禁止用默认值猜测身份 |

**创建和续写检查点**：

1. 普通消息在发起效应时冻结入口，`src/db/service/chat.rs:651–658` 不再等处理效应时从可变焦点反推入口。`!` 首条记录另走 `src/event/chat/user_shell.rs:249–269`，同样必须传递冻结值。命令尚未登记时若用户已取消或窗格消失，不能创建空的 Minimal 身份。
2. `ClientTurnEnv.entry_mode`（`src/daemon/protocol.rs:53–61`）使用逻辑值。服务端将请求中的入口与 DB 事实比较，不能 `load_chat_session_into_pane` 后紧接着用客户端字段覆盖真实身份。首轮 `minimal + Plan`、续轮 Minimal 被要求按 Native 启动、存量 Plan 会话尝试强制 Build 都拒绝。回报英文原因，保留原始草稿及绑定。
3. `src/daemon/coordinator/engine.rs:234–265` 的 `entry_mode: "native"` 是撤回异步回答时分配虚拟窗格的合成请求。它后面还会读库，不能仅凭这个字面值认定发生了 Native 发包。这里要求**读库成功并确认支持该操作**才继续；Minimal 没有 `ask_async`，不得用此入口合成异步回答。后台启动镜像同样用已解析身份。
4. `src/chat/agent/exec/mod.rs:61–91` 显式 ID 走 `load_chat_session`，`--last` 走 `list_chat_sessions(workspace, 0, 1)`；`:226` 已经开始写入，`:321` 才固定为 `RequestPurpose::ExecTurn`。因此在**选出 ID 之后、构造轮次之前**检查并返回 `Minimal sessions require interactive lx. Open this session with /resume.`。直接调用 `assemble_exec_turn_with_snapshot` 时亦必须到达同一守卫；写事务再核验绑定，防止绕开上层查找入口。
5. 老程序重新开库有 `src/db/migration.rs:37` 的版本检查；已经打开的旧连接不靠这个检查自动退出。升级测试必须同时覆盖已有 daemon 忙碌、新进程试图迁移两种时序。禁止旧写入端仍活跃时推进共享库版本；不能依赖事后发现协议漂移来修复已写入的数据。

### 3.5 入口切换时序和降级尺寸

| 事件 | 允许条件 | 成功结果 | 拒绝或过期结果 |
| --- | --- | --- | --- |
| 左右键/点击标签 | 未绑定的空白首页、可导航、非 Web 专属页 | 只变窗格入口及专属显示 | 保持原焦点、草稿和绑定，不偷偷清空历史 |
| 首次发送 | 入口已冻结、模型可用、身份与权限可验证 | 事务成功后锁定 session；异步回执只作用于原窗格和代次 | DB 失败保留草稿；DB 成功但请求失败仍是该模式的失败轮，不新建第二条会话 |
| `/new` | 沿用当前会话停止和解绑语义 | 可重新选入口；旧会话能恢复 | 旧回执不得把新首页重新绑定回去 |
| `/resume` | 工作区和主会话身份有效 | 完整加载后切换，更新命令、模型、资源和标题 | 加载失败不落入半切换状态，不重置旧窗格权限 |
| `/rewind` 至空会话 | 仍有 session 绑定 | 可再次发送；模式不变 | 不得因为没有历史行就允许覆盖原入口 |

横排阈值取五个标签的实际列宽之和加四个 `ENTRY_GAP`。临界值恰好等宽时横排，再少一列切竖排。竖排高度由 `5 × ENTRY_HEIGHT + 4 × ENTRY_VGAP` 加焦点下划线计算，先为输入框及底栏留位。极矮时只显示 `← Minimal →` 一类单项选择器，箭头与键盘使用同一个前后项计算；当前标签区不触发切换。低于项目最小尺寸时复用现有尺寸提示。测试从实际命中矩形取首尾列，验证分隔符、裁掉的旧标签和输入框都不会触发入口动作。

## 4. A2：Bash 与 Ask 契约

| 字段 | 约束 | 处理 |
| --- | --- | --- |
| `command` | 必填非空字符串；保留脚本原文 | 真实 Bash 的登录命令模式；不把脚本文本拼进第二层命令。冻结 cwd，禁止隐式切换执行主机 |
| `description` | 必填非空单行，拟上限 240 个字符 | 作为用户可读的简要说明。审批仍展示实际命令，不能只展示模型说明 |
| `timeout_s` | 可省略或 `null`，默认 120；整数 1–86400 | 先验范围再换算毫秒；布尔、零、负数、小数、溢出一律在启动前拒绝 |
| 其余字段 | `additionalProperties: false` | 拒绝 `shell`、`background`、`sandbox_permissions` 等未声明选项，不借用户 `!` 执行链绕过策略 |

关键区别：`src/chat/tools/schema.rs:932–975` 现有 `exec_command` 默认行为不是硬超时。`src/chat/process/manager/mod.rs:232–251,493–520` 的两个到期出口都调用：

```rust
let _ = handle.try_mark_backgrounded(BackgroundReason::Timeout);
```

拟在现有进程等待处分离前台到期策略，两个到期出口走同一处理函数。复用 `src/chat/process/manager/types.rs:106,120` 已有的 120 秒默认与 24 小时上限。`exec_command` 仍可转后台，`bash` 到期走已有停止与回收链；只在进程确实终止后报告超时，停止失败明确报告未知运行状态，不重复启动。退出、停止、超时同时到来只结算一次，正常退出先到则保留原退出码。超时不能再发一条后台完成消息。

- `src/chat/agent_loop/executor.rs` 在已有执行器复用进程、沙箱、审计和输出通道。让 Bash 与现有命令共享同等的权限判定和 Hook 匹配，保留原始工具名用于调用配对。平台查找、进程组终止及 Windows 特例放 `src/platform/`，找不到 Bash 明确失败，不能偷偷改用另一种 shell。
- `bash` 按发出顺序串行。长任务可通过上游所述的显式脱离与日志方式交给 shell；不添加新的轮询工具，也不保证独立会话进程仍受前台进程组控制。用户主动停止走现有停止语义。后台进程不能发布过期的上下文版本。
- 优先返回命令实际合并输出及 `[exit 0, 0.4s]` 或 `[killed after 120s timeout]` 这类单行结尾。长输出受 lx 现有字节和回放限制，拟另设 40,000 字符展示上界，保留首尾及省略信息；只有实际保存且可读时才给完整输出路径。避免自动改写模型脚本而改变真实 Bash 语义；保留必要的安全净化与限额。TUI 复用命令卡片、独立折叠及停止控件。
- 注意 `bash` 文件变更不等于 lx 原生 `edit/write` 的可逆补丁。撤回消息或回退模型上下文不承诺撤销任意 Shell 副作用。不能把一次失败的模型请求转成重跑上一步命令。
- `src/chat/tools/ask.rs:17–22,95–154` 与 `src/chat/agent_loop/mod.rs:1181–1210` 已支持同步提问。沿用问题校验、选择面板、暂停计时、答案回传及取消。`ask_async` 不进入声明；等候期间不发下一次模型请求。

### 4.1 关键接入点：名字可以不同，执行策略必须相同

现有 `src/chat/agent_loop/sandbox_decision.rs:34,323` 的前置审批和拒绝后处理都只认 `exec_command`。例如前置分支有这一行：

```rust
if call.name != "exec_command" {
```

只在 `executor` 新增 `"bash"` 分支，无法保证命令进入已有策略决策。反过来，若一开始就把名字改成 `exec_command`，又会破坏 Minimal 白名单、回放和工具结果配对。拟将**模型调用**和**内部执行参数**区分开，只在实际需要命令语义的边界做转换，模型绝不获得第二个命令工具。

| 边界 | 要保留的事实 | 实施约束 |
| --- | --- | --- |
| 声明与准入 | 原名 `bash`、原 `call_id`、原 `command`/`description` | `agent_loop/mod.rs:1070–1119` 先认冻结工具集，检查参数后再进 Hook。Minimal 的拒绝结果可审计，但不进入执行器。 |
| 前后 Hook | `src/chat/agent_loop/hooks.rs:16–31` 的用途列表需显式接受 `MinimalChat` | 现有命令 Hook 按 `exec_command` 和 `cmd` 工作，提供同一命令的兼容视图，使规则只运行一次。`updatedInput` 只能映射回允许的脚本和合法秒数；禁止变更执行主机、shell、工作目录或权限。无法无损映射则拒绝。 |
| 规范化 | `command` 映射到 `cmd`，`timeout_s` 映射到受校验的毫秒值；进程选择 `Bash`、登录模式、非交互管道、非自动后台 | 截止策略和 `$LX_TRANSCRIPT` 由宿主指定，不能由传入 JSON 覆盖。Hook 改写后用最终脚本重新判定；原说明不视为批准依据。 |
| 策略与审批 | `sandbox_decision::override_for`、`maybe_retry_on_denial` 及 `admission.rs:164+` | 两个入口均消费同一规范化命令；Plan 禁止 Bash。执行策略拒绝时不启动；只有既有沙箱判拒并取得用户重试授权时才允许受控的第二次执行。普通非零退出、超时、取消和模型重试不能走这个分支。 |
| 进程执行 | `src/chat/agent_loop/executor.rs:382–455,620,674` 现有命令会进行 RTK 包装与过滤 | Minimal 直接运行模型给出的最终 Bash 脚本，不自动前缀 RTK、二次拼接或替换命令。保留受控输出、会话归属和 `on_spawn` 登记。默认 `exec_command` 继续原行为。 |
| 持久化与显示 | `src/event/chat/tool_calls.rs:715–730`、`src/app/state/lx/chat.rs:696–717`、`history/tool_summary.rs:45,201,224`、`history/tool/file_summary.rs:554,688` | 将 `bash` 纳入主会话潜在写入、运行中进程识别、实时与重放卡片分组。不能因工具名不同误显示为普通文件读取；不得把命令成功当作已有可撤销 diff。 |

关键验收脚本为合成命令：模型提交 `printf 'original'`，允许的测试 Hook 把它替换为 `printf 'changed'`。审批须看到 `changed`，执行器只能执行 `changed` 一次；若 Hook 注入 `background: true`，进程登记必须为零。结果回到原始 `bash` 调用，不能构造第二条 `exec_command` 工具卡。

### 4.2 超时、停止与结果的竞态

`src/chat/process/manager/spawn.rs:73–118` 目前分别读取 stdout 与 stderr。拟沿用双流按捕获顺序合并，保留流内顺序；不声称跨流顺序与 FreeHand 单文件重定向逐字一致。时间从进程实际启动起算，不把等待审批、排队和模型思考算进 `timeout_s`。

| 第一个有效事件 | 后续动作 | 终态约束 |
| --- | --- | --- |
| 自然退出且已取得退出状态 | 收完有界输出，忽略迟到定时器 | 成功或真实非零退出；不将迟到通知翻译为超时 |
| 截止时进程仍运行 | 原子取得停止权，仅终止该调用受管的进程组，等待 supervisor 确认 | 确认终止才报 timeout；不走 `BackgroundReason::Timeout`，不发第二条后台结果 |
| 用户停止或窗格关闭 | 复用现有取消通道，阻止未启动的后续调用 | 用户取消不触发下一轮采样；晚到的退出通知只回收资源 |
| 用户显式要求后台化 | 仅在现有交互允许、尚未取得停止权时转交任务管理器 | 显式动作有明确归属和一次后台结果；不把超时当作用户操作。独立 `nohup` 作业与受管后台任务需区分 |
| 停止失败或回收未确认 | 记录脱敏错误，保留可处理的进程归属 | 不假报已终止，不自动重复执行具有副作用的命令 |

同一采样步内含多个 `bash` 或 `ask` 时按 ordinal 依次处理。第一个 Bash 超时并已回收时，返回工具级错误，由正常循环决定后续；用户主动取消则将尚未开始的调用标为取消。`ask` 的等待不能占用尚未启动的下一条命令的时限。重复的进程终态事件不能再次完成相同 `call_id`。

## 5. A3：可编辑记忆的具体协议

### 5.1 数据所有权与一个完整例子

| 数据 | 谁能写 | 作用 |
| --- | --- | --- |
| 原始消息、调用/结果、用量、审批、附件 | 现有宿主及数据库流程 | TUI、审计、计费、恢复与重建的原始证据 |
| 最近一次已接受投影 | 会话执行端，校验版本后提交 | 替换已覆盖的历史前缀；不改原记录 |
| `transcript.json` | 当前执行端发布，模型可通过 Bash 编辑 | 下次请求候选。不是可信数据库文件，不持有密钥、内部指令或供应商签名 |
| 保护区 | 宿主 | 身份、受信任指令、真实用户当前输入、在途调用及结果、尚未写入快照的新输入、最新计量行 |

示例：第一轮读了十份文件，第二轮要求修改一个函数。第二轮开始时，第一轮是可编辑区，第二轮用户文本在保护区。模型用 Bash 把十份结果改成一条短笔记。该 Bash 调用和它的真实输出是在文件发布之后产生的，宿主必须把它们追加到新前缀之后。下一次采样应看到笔记、第二轮请求和这次 Bash 的结果各一次。关闭重进再问时，保留这份笔记并追加后来完成的记录；TUI 仍能展开第一轮十份结果。

拟议文件示例（ID 仅为演示）：

```json
{
  "version": 1,
  "revision": 7,
  "items": [
    {"kind": "text", "id": "m1", "text": "Review the parser."},
    {"kind": "group", "id": "g2"},
    {"kind": "note", "text": "The empty-input case still needs a test."}
  ]
}
```

- 文件是**中立格式**。`text` 只能引用已导出的历史正文 ID，原始角色绑定于宿主，可改文字不可改角色。`group` 表示一个完整步骤的调用及对应结果，不能拆配对、拼入新工具或重新执行；可在导出时附只读摘要帮助辨认。`note` 是模型笔记，以非特权内容进入请求，不能冒充用户、系统或审批。替换组时删组并插入笔记即可。
- `src/chat/events.rs:193–233` 的 `ModelItem` 包含图片字节、签名、推理元数据和调用 ID。重建时按当前会话、模型、边界解析引用；原样引用才保留兼容元数据，改写文本丢弃旧签名。缺失引用、重复 ID、跨会话 ID、悬空结果、无效顺序、伪角色、任意路径和未知字段拒绝整次编辑。不反序列化外部文件为执行请求。
- 可编辑区包含历史已封口轮次；本轮已经完整返回且已被后续有效采样消费的工具组，也可在下一版中删减。当前输入及其后的未消费尾项始终由宿主补回。跨越当前轮时分开记录历史前缀与本轮已封口段，不允许把当前调用移到其用户输入之前。跨轮持久化仅覆盖能用真实消息边界表示的前缀，本轮中途改写的段在轮末事务里封口；中断未封口则从原始尾项恢复。

### 5.2 发布、接收、接受、回退

Step 1: 读取已接受版本 -> 追加未覆盖的历史 -> 冻结受保护尾部
  │
  ▼
Step 2: 原子发布可编辑快照 -> 运行工具 -> 读取并校验候选
  │
  ▼
Step 3: 候选加保护尾部 -> 窗口校验 -> 发下一次请求
  │
  ▼
Step 4: 成功后确认版本 -> 保存已封口前缀 -> 发布下一版

1. **位置**：遵循 `src/platform/sandbox/roots.rs:11–24` 与 `src/chat/sandbox/permissions.rs` 的有效策略，在执行端已允许的临时根创建本轮私有目录。仅向本轮 Bash 传 `$LX_TRANSCRIPT`，不把真实临时路径写进全局提示、工程目录、普通日志或历史回放。受限环境若无合法可写根，显式报告副本只读，保留原历史及触底兜底，不扩大可写根。远程执行若不能保证读写同一个文件，禁止误用本机副本。
2. **发布**：同目录临时文件原子替换；文件为普通文件，限定当前用户访问。拟限制文件 8 MiB、项目 16,384 个；超大历史优先以只读引用组替代大正文，不静默丢条目。解析前后核验路径与文件类型，拒绝软链、特殊文件、越界大小和并发撕裂写。正常退出清理本轮目录，异常退出后的旧文件不能作为恢复来源。
3. **版本**：文件 revision 是本次发布的快照代号；持久化 revision 是会话投影的并发写版本，不信任文件内给出的 DB 边界。执行端持有 `session_id + generation + 发布序号 + 基准 DB revision + 边界消息 ID`。同版未变直接复用；过期、错会话或迟到写入不得覆盖新版本。多条 Bash 同步完成后只接收最终稳定文件一次。
4. **合并**：边界取真实消息 `sequence` 与 ID，不用数组下标或 `turn_index` 冒充。按“投影覆盖的前缀 + 未覆盖原始历史 + 当前保护区”重建唯一的 `items`，同步更新兼容 `turns`、合成用户索引和估算锚点。`src/chat/agent_loop/context.rs:98–108,226–251,533+` 已有独立 `items` 与 `measured_anchor`，只替换初始 `request.items` 不会持续生效。重写后废弃原覆盖计数和前缀缓存，重新估算，下一次真实 usage 覆盖估算。
5. **提交**：解析通过只进入 pending。收到该候选对应的完整有效模型步后才提升为已接受版本；部分流、失败、取消不提升。由现有 host/event 持久化通道做带版本条件的事务，核对身份、消息仍存在、检查点未越界；执行器不得直接在渲染线程或 `chat` 里写库。重复 ACK 幂等。保存失败明确告知并保留上次可靠版本，不声称重启可恢复。
6. **回退**：坏 JSON、未知字段或错版本用旧版本加尾部，并给模型一条短英文原因，不回显原文件。仅当服务端明确拒绝编辑后的消息形状且尚无输出，回退上一个有效前缀后最多重试一次；鉴权、限流、网络、内容拒绝、用户取消、已有 partial 均不走编辑回退。绝不重放工具和用户审批。旧版本仍不可用时停止，显示窗格内反馈。
7. **封口与恢复**：保存的是通过校验的编辑结果与边界，不逐步复制整份未改聊天记录。正常无编辑时继续回放边界后的原始事实。恢复时先检查 `through_message_id`、`through_sequence`、投影格式与当前会话一致；失效时按保留历史重建并提示，不能丢掉 Minimal 身份。只打开历史不请求模型、不计费。

### 5.3 计量与触底摘要

`src/chat/agent_loop/mod.rs:710,747,772,793,881–883` 在普通采样前和追加 steer 后都可能治理上下文，随后调用 `next_request`，成功步记录实测值。计量按**成功模型步**更新，不按网络分片、工具个数或重试次数更新。示意：

> [lx] step 4 | context 18,240 / 128,000 tokens | total in 42,100 (cached 19,000) out 1,280 | $0.14 | 0.6 min elapsed

计量取当前会话已结算用量与尚未计入的本步增量，按请求去重。上下文取最近一次实际占用，改写后估算标 `~`；缓存为输入子集，不再相加。未知窗口、费用或缓存不伪造 0，省略对应字段。以本次活动运行时长计时，不把关机时间算入。下一次请求只注入最新一行，最终答复不另起一次采样。与用户界面计费同源，不重复入账。

触底条件沿用 `src/chat/agent_loop/auto_compact.rs:261–265` 的安全判断形式；Minimal 需要用 §5.6 中包含编辑和保护尾部的预测量代替原 `predicted`，不能原样调用旧估算：

```rust
let reserve = self.output_reserve_tokens.min(thresholds.window / 2);
let predicted = self.predicted_next_tokens();
predicted.saturating_add(reserve) >= thresholds.window
```

| 情况 | Minimal 决策 |
| --- | --- |
| 正常阈值、空闲、缓存失效，但 `P + R < W` | 不运行阈值清理、闲时微压缩或摘要。`native_main_dynamic_thresholds = false` 仍有旧阈值，不能用它代替独立分支。 |
| 用户编辑缩小了输入 | 先接收编辑再重新估算；已可容纳就发普通请求。计入 prompt、声明、计量、保护尾部、附件和实际新增输入。 |
| `P + R >= W` 或上游明确报告窗口溢出且还没有输出 | 使用本次普通采样唯一的兜底额度。只摘要可证明已完成的旧前缀；复用 `compute_summary_input_budget` 和既有无工具摘要请求。一次装不下完整候选时选择装得下的连续前缀，保留其余原文，不滚动多次收费。 |
| 无完整前缀、保护区本身过大、摘要失败或仍不够 | 停止本轮并提示手动 `/compact`、缩小输入或换大窗口。不得静默丢用户输入、工具结果或自动重试摘要。 |
| 恢复、手动 `/compact`、`/rewind` | 手动摘要使用当前有效投影。摘要边界和投影只能覆盖同一段一次；同一事务更新或失效旧投影。撤回不能混入新边界之后的旧笔记。 |

正常阈值决策在 `govern_context_before_step` 的 Minimal 专属分支短路；最终输出预留检查始终保留。一次额度绑定同一待采样步，steer 二次检查、服务端再次超限、编辑回退都不能重置。无工具摘要关闭自动多次模型重发，出现不确定计费结果时停止。Native 原有策略参见 [自动压缩设计](../lx-auto-compact-reuse-and-budget/design.md)，不得把本方案应用到 Native、Hybrid、子代理或 CLI exec。

### 5.4 候选版本的状态机与失败样例

以下名称是语义字段，可以由现有状态组合表达。文件中的 `revision` 只用于匹配一次发布，不是提交授权，也不能直接充当数据库修订号。

| 状态 | 所有者与有效期 | 变化规则 |
| --- | --- | --- |
| `published` | 本次执行，包含版本、导出 ID 集合、受保护项边界 | 仅宿主发布；文件必须引用同一份映射，不能由下次发布重新解释旧 ID |
| `last_seen` | 本次发布，记录已读取文件的内容指纹 | 连续相同坏文件只给一次短提示；读到半写或暂时 IO 失败不提升为已接受的内容 |
| `last_good` | 已通过模型步验证的运行中投影；另有最近一次已封口的 DB 版本 | 成功提升前不可覆盖。进程退出只信任已提交的 DB 版本，不信任孤立临时文件 |
| `pending` | 一份待验证候选及实际发出的版本号 | 发送前同一发布可再次编辑，替换的是候选；发出后该请求快照不可变，后到文件不得由前一个响应确认 |
| `recovery_tail` | 首次进入 pending 时冻结保护区和发布后增量，记录已应用事件 ID | 后续 steer、已结算 Shell、Hook、工具结果等只追加一次；再次编辑不重置该尾部。保护项与编辑组不相交 |

参考 `src/freehand/runtime/agent.py:1091–1114,1889–1890,2054–2061,2121–2122`。具体顺序用以下合成反例验收：

1. 已接受上下文是 `H0`，当前问题是 `U`。第一次合法修改把 `H0` 换成 `H1`，编辑命令及结果记 `G1`。冻结回退基线 `H0` 和受保护段 `U,G1`。
2. 同一发布又改成 `H2`，新增完整工具组 `G2`，用户补充 `S`。请求真正发出时，只看到 `H2,U,G1,G2,S`，每项一次；不同时带 `H0` 和 `H1`。这里省略固定指令与计量行。
3. 若上游明确拒绝候选的消息结构，恢复 `H0,U,G1,G2,S`。`G1/G2` 是已有调用与结果，只重建模型输入；不得让执行器再次运行。若文件在请求途中再次变化，前一响应只能确认它实际使用的版本，下一次按发布版本重新检查，过期修改被拒绝并提示。
4. 若 `H2` 被接受，历史已封口部分可以提交。涉及活动轮工具组的编辑先只存在内存，最终成功封口才允许推进 DB 边界。取消、崩溃或落库中断后，从最近一次正式投影和未覆盖的原始消息恢复；不能把未完成助手消息标成已覆盖。

### 5.5 唯一历史来源与事务约束

**单一来源**：`src/chat/context/mod.rs:398–407` 先按检查点过滤旧消息；`src/chat/agent_loop/context.rs:533–551` 又可能在 `next_request()` 中临时前插 `compact_summary` 并克隆冻结的 `request.turns`。Minimal 如果只替换 `items`，同一摘要可能出现两次，旧文字也可能留在 `turns`。拟将以下三种输入互斥处理：

| 恢复状态 | 模型历史前缀 | 后续从哪里读 |
| --- | --- | --- |
| 无投影、无活跃检查点 | 空 | 从第一条保留的原始记录开始 |
| 无投影、有检查点 `C` | 一份已有摘要，作为合成的非特权上下文项 | 仅追加 `sequence > C.end_sequence` 的记录 |
| 有有效投影 `P` | 只使用 `P`；导出时已包含当时可见的摘要或模型对它的替代，可有意删空 | 仅追加 `sequence > P.through_sequence` 的记录；不再次加载原摘要 |

在 Minimal 中把检查点摘要显式放入可编辑历史，走已有的合成上下文标记，不伪装成新用户消息；`ModelContext.compact_summary` 不再额外前插。由最终 `items` 同步生成协议兼容的纯文本 `turns` 与合成索引，工具调用和结果仍按结构成对存在。对每种实际 transport 检查最终发包，不仅检查中间向量。`record_measured_step` 的覆盖长度必须匹配实际构建的历史，临时计量行归属单独记录。

**三个不同的版本**：发布序号防旧文件，扩展行 `revision` 防并发投影覆盖，`agent_session.revision` 与活跃检查点防历史改写。参照 `auto_compact.rs:1055–1101` 的现有乐观并发检查，拟议提交步骤如下：

1. 在同一写事务内核对工作区、会话、活动代次、预期会话修订、原投影 revision、当前检查点 ID。预期会话修订取本次提交快照，宿主自身正常写入后应刷新，不能拿首轮旧值比较所有后续操作。
2. 核验 `through_message_id` 仍属于本会话且 `sequence` 精确相等，是完整、已结束的边界。有检查点时，投影的 `base_checkpoint_id` 必须等于当前 ID，覆盖终点不得早于 `C.end_sequence`；无检查点时基准为 `NULL`。重新使用相同数字的 sequence 不足以证明消息身份。
3. 以期望版本更新一行并递增 revision。未命中时回读：同一提交结果已持久化则重复 ACK 成功；不同结果标记过期，丢弃候选并重载，不盲写。事务失败回滚；不得清除旧的 Minimal 标识。
4. 手动摘要或触底摘要成功时，同事务切换检查点并清理或重建关联投影。若摘要只覆盖已编辑历史的一部分，未覆盖部分必须由当前有效投影保留，不能简单删掉投影再回放原文。若新的边界无法完整表示，继续保留上一个正式版本，本轮变化仅内存有效并给出提示。
5. 恢复时校验检查点与 ID，不要求当前会话修订永远等于投影提交时的值：正常追加新轮本来就会使它增长。发现撤回、换检查点、缺失引用等结构冲突，回退至当前有效检查点及仍存在的历史，提示版本失效。无法判定会话身份或未知格式版本则停止；两种失败不可混用。

### 5.6 实测、估算与预算的区别

`src/db/chat/usage.rs:23–30` 的 `context_tokens()` 是输入加输出，已有缓存属于输入子集；FreeHand `runtime/agent.py:1518` 通常取最近的输入。Minimal 采用 lx 的口径来预测**下一步**，计量应能与现有状态行解释一致。`auto_compact.rs:224–248,444–457` 的字符估算在重写中文或密集代码后可能偏低，且 `ToolResult` 图片不能只按正文计算。以下拟议估算限定于 Minimal，不修改其他模式的阈值。

- `T0` 为最近一次已成功步的同模型实测，覆盖当时的输入和本步输出。`F` 为不可编辑的固定开销估算。`B0/B1` 为同一覆盖段编辑前后的文本 UTF-8 字节数；工具名、参数和结构开销必须同口径。`I0/I1` 为该段前后图片成本；用户和工具两类图片都计入，沿用 lx 的每张 6400 token 等价保守值。`D` 是还未被该步实测覆盖的新增尾项。
- 若实测与模型、固定前缀及覆盖边界匹配，按 `F + ceil(max(T0 - F - I0, 0) × B1 / B0) + I1 + D` 得到改写后预测。无改写用实测加真正新增的尾项。临时计量行、变更指令、Hook、工具结果等按实际新增或替换计入，不把旧计量行和新计量行叠加。
- 例如 `T0=24000,F=2000,I0=I1=0,B1/B0=1/2,D=900`，得到 `~13900`，不是把整段实测简单减半。比例仅用于估计，实际计费仍来自供应商；不能把预测值写入 `usage_log` 或伪造成实测锚点。
- 基准不匹配、空分母、切模型或换检查点时，重新对最终请求估算。对无法实测的文本采用保守 UTF-8 字节估算并单计图片，不重复计算图片编码和图片开销。计量行先格式化上一步数据，再计入本次实际请求大小，避免数字递归自增。使用饱和运算和向上取整，未知窗口走现有保守回退并标明估算。

### 5.7 只有一次付费摘要：明确入口、额度和停止条件

**不能复用整个普通自动压缩循环。** `auto_compact.rs:701–708` 可先强制微压缩，`:819` 起有滚动分块循环，`:966–993` 溢出时允许缩块再发；`agent_loop/mod.rs:838–862` 的普通失败路径也不会自动处理 Minimal 的服务端触底。应只复用预算、历史单元规划、摘要请求构造及合法提交能力。

| 事件 | 处理 | 至多增加的请求 |
| --- | --- | --- |
| 本地 `P + R >= W` | 在进入常规清理前走单次摘要；追加 steer 后再算一次 | 同一逻辑步共用 1 次摘要额度 |
| 上游明确报告窗口溢出，无任何增量 | 在 `StopReason::Failed` 内用 `src/chat/client/retry.rs:194–212` 的可靠错误分类；不把普通 400 视为溢出 | 若额度未用，1 次摘要，成功后至多重发该普通请求 1 次 |
| 明确为编辑后消息结构错误，无任何增量 | 仅有 pending 时回退 last good；不能吞掉窗口溢出、限流或拒绝 | 至多 1 次普通请求回退，不重置摘要额度 |
| 部分正文、推理或工具参数已经流出；或用户取消 | 服从现有部分流和取消规则，不走本节的自动重发 | 0 次本节新增请求 |
| 摘要超限、超时、空结果、无改善、请求次数不确定 | 保留旧边界并停止；不进入缩块循环，不据此重跑工具 | 0 次追加重试 |

拟在单个待采样步保留 `summary_used` 和 `edit_rollback_used`，在调度前消耗额度，只有普通模型步完成并推进到下一步才重置。重试、重复回调、steer 二次治理不创建新步。摘要传输本身仅发一次；不允许通用网络重试把一个逻辑摘要扩成多次物理请求。

1. 先计算不可切分的保护尾部能否容纳；它本身超限时直接停止，不浪费一次摘要。取有效历史中**能装下的最长连续已完成前缀**，不能切断调用/结果、删除未消费问答或跨过缺口。只有活动轮时，允许用已封口且已消费的完整工具组形成仅本轮的摘要，不能持久化未完成轮次为正式边界。
2. `compute_summary_input_budget` 是候选装箱上限；对最终摘要请求按实际 UTF-8 载荷再次估算，包含提示、结构和图片。拟设输出上限为模型可用输出上限、窗口扣输入与 1024 安全余量、拟定 4096 三者的最小值；未知输出上限先按 4096 约束，非正余量拒绝。`auto_compact.rs:88–92` 的估算若已计 1024，只扣一次。中文和长 JSON 使用同一摘要估算口径做筛选和终检，不能用主请求字符估算替代终检。
3. 使用 `CompactSummary` 请求，无工具。只在结果非空、估算确实缩小且重建后 `P' + R < W` 时采纳，再发普通请求。若摘要只覆盖部分前缀，原顺序保留剩余部分。原始用量和失败计费仍真实记录；无效摘要不写正式边界。

## 6. B：回复完成后保持阅读位置

### 6.1 可证根因

`src/app/update/chat/daemon.rs:1084–1154` 的 `SessionExecutionSettled` 会写回用量、状态并清理等待项；未提升 steer 时，代码注释称“静默重载”，实际派发的是普通加载：

```rust
if !promoted {
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: session_id.clone(),
    });
}
```

Step 1: `SessionExecutionSettled` 或失联后 `Connected` -> 入队加载
  │
  ▼
Step 2: `db/service/chat.rs:782` -> `load_chat_session_into_pane`
  │
  ▼
Step 3: `on_session_loaded_full` -> `follow_bottom = true`

`src/app/update/chat/session.rs:441–629` 虽然计算了 `session_changed`，但 :577 无条件设置跟随，:579、:585–586 清展开状态，:629 清选区。渲染前 `viewport.rs:117–219` 只为离底用户捕获原阅读锚点，标志提前置真就失去补偿机会。重连分支见 `daemon.rs:71–88`。本地 `on_stream_finished_with_interrupt_reason` 本身不写跟随；本地提交、队列和后台派生轮次还有其他写入。以上是源码可证路径，尚未做用户终端交互复现。

### 6.2 拟议修复：区分打开与对账，跟随由用户触发

1. `Effect::LoadChatSession` 区分 `Open` 与 `Reconcile`；后者携带目标会话及可用的代次/修订信息，沿 DB 服务传到具体加载函数。`/resume` 和显式打开保持 Open，daemon 结算与补偿重连用 Reconcile。不能用 `session_changed == false` 推断用户意图，也不能删除加载，否则其他终端的工具详情、文件差异、用量会不完整。
2. 对账前后核对 pane 仍绑定同一会话、没有更新轮次或更新 revision。旧结果直接丢弃；不能把迟到的对账当成 Open，不能让旧终态把新的流改为 Idle。重连没有完整代次时以当前绑定、活跃流和可比修订判定，无法证实时不覆盖在途流。
3. 成功对账只替换持久消息、工具详情和元数据。保留每个 pane 当下的 `follow_bottom`、`history_scroll`、`viewport_top`、置顶抑制状态和有效展开键；选择、展开项按稳定消息/步骤身份校验，失效只清对应项。草稿、队列、待提交 Shell、撤回操作不因同会话对账重置。终态清理只处理已结束轮次。
4. 保留绘制前的旧快照以供 `history_anchor_before` 捕获，按 `history_anchor_row` 重新定位后由 `resolve_lx_history` 钳制。内容变短优先同一块；块消失回退到同一条消息最近可见行，再退到合法范围。绝不因为恰好只剩一屏把 `false` 改成 `true`。缓存与 UI 不写状态。

拟议分支（语义示例，不是完整函数）：

```rust
match intent {
    LoadIntent::Open => reset_for_explicit_open(target),
    LoadIntent::Reconcile { .. } if stale => return,
    LoadIntent::Reconcile { .. } => merge_persisted_history(target, history),
}
```

### 6.3 跟随触发点清单

| 路径 | 当前风险 | 目标语义 |
| --- | --- | --- |
| `src/app/update/chat/mod.rs:493,573–590,668`、`daemon.rs:263–287` | 发送、提交回执都可能贴底；本地提升 steer 也会贴底 | 仅主动提交被接受时贴一次。若用户在提交后、ACK 前上翻，ACK 保留更晚的用户动作。不能只对 `promoting_steers` 加条件。 |
| `src/app/update/chat/steer.rs:193`、`src/event/chat/steer.rs:207,396,680` | 主动 steer 与稍后交付可能重复抢位置 | 保留主动提交时的跟随；交付、分段、后台报告和异步答案不触发。 |
| `src/app/update/chat/subagent.rs:635,741` | 异步答复、后台报告自动轮重置 | 消息照常追加，离底状态不变，子代理独立的详情视图不在此次修改内。 |
| `src/app/update/chat/user_shell.rs:377,525–571`、`openclaw.rs:365,386,527` | `!` 预登记完成、队列出队、自动续发复用主动发送逻辑 | 显式提交或入队时执行一次用户意图，后台出队、晚到的提交回执不再跳。 |
| `src/app/update/chat/web.rs:467–525`、`openclaw/history.rs:31–61` | 生图落盘无条件贴底；OpenClaw 已有静默加载先例 | 图片附加后由现有锚点处理；保留显式打开历史时的跟随。 |
| `src/app/update/chat/compact.rs:202,360`、`src/event/chat/rewind.rs:176,239,301,363` | 摘要完成、撤销压缩或删除回执会写跟随 | 异步回填不改跟随；删掉锚点按最近可见位置处理。 |
| `src/app/update/chat/usage.rs:217–237`、`rewind_system.rs:46,71,97,250`、`rewind.rs:350,665`、`web.rs:411,460` | `select_usage` 是撤回目标选择，设置 `center_target`；还存在撤回后的回执 | 区分一次性居中和持续跟随。选择目标仍要定位，不能靠开启跟随实现居中；异步回执不覆盖用户刚做的滚动。 |
| `src/app/update/chat/pending_actions.rs:306–310`、`openclaw/stream.rs:562–579` | 待处理 Shell 和 `next_queued` 复用主动发送函数 | 将触发来源传给共用入口，避免仅删除最后一处写入后仍被上游重新贴底。 |

验收要量化**看见的内容**。原滚动行 120，若上方新增 8 行，同一逻辑内容应移至滚动行 128；只断言仍为 120 反而错误。同一会话两窗格分别离底/跟随时，结算后各自维持选择。

已有 `src/app/update/chat/tests/prompt_history.rs:293–416` 的第二段特意在发送后把跟随设为 `false`，却要求 `TurnSubmitted` 再次贴底。这条旧断言与本轮“只由主动操作恢复”冲突。应改为真实上翻后 ACK 不覆盖，同时保留主动发送、清 hover、清草稿、记录历史与后台提升的独立断言，不能整段删除。

另一个旧断言是 `src/app/update/chat/tests/compact.rs:160–195` 的 `success_backfills_checkpoints_and_model_label`。它在完成回执后直接要求 `follow_bottom` 为真。改成跟随与离底两组前置条件，保持检查点、模型标签、计时结束和默认折叠断言。不能仅因为原夹具默认跟随就把现有绿灯当作已覆盖离底。

### 6.4 对账不是一次隐式 `/resume`

`on_session_loaded_full` 在 `session.rs:460–470` 已有同会话忙碌时返回 `false` 的保护。外层 `src/db/service/chat_load.rs:175–251` 只在少数位置判断 `changed`，之后仍可能写入口、工作模式、沙箱，或入队外部代理加载。只给 `follow_bottom` 加条件无法解决过期结果覆盖新轮的问题。

**拟议两道检查**：第一道在 `SessionExecutionSettled` 处理器修改 `request`、清审批和移除活动记录之前，校验事件是否仍对应此轮；第二道在 DB 对账真正应用时，比较该窗格最新绑定与请求。不能在收到事件时保存一个滚动数字，随后覆盖用户在等待期间做出的选择。

| 情形 | 处理方式 | 必须不发生的副作用 |
| --- | --- | --- |
| 迟到的旧终态，当前 assistant ID 或已知 daemon 代次与新轮不同 | 不结算新轮；必要时仅刷新已结束旧消息对应的元数据 | 不删除新 active 记录、不设新轮 Idle、不清新的 ask 和审批 |
| 加载排队后用户 `/new`、切换 pane 绑定或同 ID 重新打开 | 对账携带 pane、会话、绑定代次和可用的修订；当前绑定已变则丢弃 | 不以旧结果重新绑定；同 ID 也不能只比字符串 |
| 同会话已开始更新轮，或 DB 快照修订落后 | 本次对账终止，交由后续有效终态/重连同步 | 不覆盖 `work_mode_epoch`、绑定计划、沙箱规则、模型、费用或消息；不入队 `ListSubagents`、`LoadExternalAgents` |
| 重连无可靠代次 | 按当前活动会话集合、最近助手消息和库中终态判断；无法证实已结束时暂缓 | 不能用 `0` 当“比所有轮次都新”；不能因未见单个事件就清理在途轮次 |
| 同会话、无更新轮且有效 | 合并已提交历史、差异、用量和可验证的会话元数据，触发布局刷新 | 不调用显式打开时的输入清空、队列清空或展开重置 |

对账返回值需要区分“允许且已应用”和“跳过”。若现有 `bool` 在这条路径能唯一表达跳过，外层在 `false` 时立即返回；否则加局部结果枚举，不能继续执行 `chat_load.rs:186–386` 的回填及派发。比较 daemon 代次和本地 `generation_counter` 时各自使用同一来源，不能直接跨计数域比较数值。若用快照修订判旧，允许同修订补齐缺失卡片，合并需幂等。

### 6.5 展开、选区和滚动锚点的恢复顺序

1. **合并前**：记录仍处于阅读态的实际窗格状态。`session.rs:525–539` 会清待处理动作、重置 model/permission/recap/usage/hooks、撤回和粘贴状态、剥离草稿报告芯片、清待提交命令与队列。以上属于显式切换的清理，静默对账不得整体执行。保留有效的计时、编辑与后台状态，已终态轮的瞬态等待按其所属 ID 单独清理。
2. **重映射**：`src/app/state/lx/chat.rs:325` 的 `thinking_toggled` 实际是 `(消息下标, part 下标, 是否展开)`。更新列表前先在原消息中解析出 `(message_id, step.position(), part_kind)`；在新列表中找到唯一同身份思考块，转换回新下标。缺失、位置复用但类型改变、匹配不唯一时只丢该键。消息按 `id`、工具按 `call_id`、其他展开项按对应稳定键校验；不得把旧下标套到新数组。
3. **恢复阅读**：在替换快照前保留历史锚点所需的旧布局。若缓存已经失效无法反查，退到上一帧可证的消息身份；避免把旧几何当作新几何。按新旧锚点行差补偿，计入置顶行让位后的 body 高度。钳制仅修正行号，不改变跟随意图。选择涉及的内容确实不存在或变更而无法映射时清对应选区，禁止复制到另一条消息。
4. **异常对照**：滚动过程中上方补回一条通知，原索引 7 的消息变为索引 8。正确结果是原思考块仍展开、原可见第一行仍可读，新的第 7 条没有继承展开。若用户在等待中点了回底，则服从新动作，不用旧锚点拉回。

## 7. C：`sess-18f55cf4326c1d58-0` 委派失败

### 7.1 证据与置信边界

来源：本机开发库 `~/.lx-t-dev/db/lx.db` 目标会话的 `agent_tool_call`、`agent_subagent` 等记录，及 `~/.lx-t-dev/logs/lx-tui.log.2026-12-28:691–744`。仅记录形状和统计，不复制任务正文、附件、凭据或其他会话内容。时间统一为 **2026-12-28 UTC**。本机源码解释下述行为，不能据此证明当时运行的二进制与当前 HEAD 逐字相同。

| 时间 | 观察 |
| --- | --- |
| 08:17:10.092 | Native 主会话，Plan，`aishenji / gpt-6.3-astra / high`，`openai-responses`，第 0 轮启动 |
| 08:17:18–08:17:32 | #01–13 工具全部成功，包括只读检索和命令检查 |
| 08:17:42.302 | #14 首次 `spawn_agent` 失败；同批 #15、#16 的其他工具成功 |
| 08:17:51.094、08:17:58.441 | #17、#18 再次失败，错误完全相同 |
| 08:18:10.997–08:18:11.006 | #19–21 同批三次失败；`task` 已缩成 4 字符占位，仍为非空 |
| 08:18:13.516 | 主轮取消。六次本地拒绝均发生在取消之前 |

**确定结论**：21 次调用中 6 次委派全部 `failed / invalid_arguments`，错误都是 ``cannot specify both `task` and `items` ``，每次约 1–3 ms。六次均指定 `explorer`，顶层 11 个键都存在；`items` 长度 1，`type=text` 却同时含非空 `text`、`path` 和 `image_url`。#14、#17 的 `task` 与 `items[0].text` 完全相同；不能推断其余均重复。没有创建子会话或 `agent_subagent` 记录。不能归因于子模型不可用、Plan 禁止 explorer、并行数量或最终取消。

**可能诱因**：本次 21/21 次调用均出现各自工具的全部顶层属性。`src/chat/transport/tools/mod.rs:67–81` 的 `openai_responses_tools` 未显式给出 `strict`，`src/chat/transport/responses/mod.rs:88–91` 使用该工具列表。[Responses 官方工具调用指南](https://developers.openai.com/api/docs/guides/function-calling?api-mode=responses) 说明省略时会尝试严格化，不兼容时可回退。该事实与现象一致；没有该次原始请求/网关转发证据，不能判定是代理、上游规范化还是模型生成习惯。客户端抓包也只能证明客户端发出了什么。

### 7.2 冲突如何产生

`src/chat/tools/subagent.rs:169–313` 在平铺对象同时声明 `task` 和 `items`，只将 `role/title` 标为必需；`send_input` 同样暴露 `message/items`。结构化项只要求 `type`，其他三个内容键均为不可空字符串。若所有键都要填，合法的互斥形状就难以表达。

`src/chat/agent_loop/mod.rs:1141–1145` 将控制调用交给 `src/chat/agent/parse.rs`。`parse_spawn:174–181` 当前按键存在判定：

```rust
let has_task = object.contains_key("task");
let has_items = object.contains_key("items");
if has_task && has_items {
    return Err(ToolFailure::invalid(
        "cannot specify both `task` and `items`",
    ));
}
```

`parse_send_input:320–327` 同构。即使删除这一层，`parse_input_items:495–611` 中 `text` 分支也只接受 `type/text`，会继续拦截不相关的 `path/image_url`。以某一份输入为准或吞掉图片字段会改变任务意图，违反已确认规则。

### 7.3 拟议修复：声明只提供一种编码，解析兼容旧编码

1. **Responses 专属声明**：`spawn_agent` 和 `send_input` 唯一内容字段为非空 `items`；普通文本是一个 `text` 项。`spawn_agent` 必填 `role/title/items`，`send_input` 必填 `target/items`。新声明不平铺 `task` 或 `message`。仅这两个工具显式传 `strict: false`，不能只依赖该标志；即使中间层把可选字段填满，也应有合法的无歧义表达。
2. **嵌套项**：在 `properties.items.items` 放 `anyOf`，根仍为对象。三种对象各自用单值 `type` 枚举区分，只包含 `type` 与一种对应字段，保留原有长度、数量、来源与路径约束。每个对象关闭额外属性。可选控制项允许 `null`，带枚举的字段也要允许 `null`；对 `send_input` 新声明只保留 `delivery` 表达交付语义，旧 `interrupt` 仍可解析。不要改其他工具或所有供应商的共享 JSON。
3. **动态信息**：从已注入的声明派生，保留 `enrich_spawn_tool_decl:147–166` 的自定义角色枚举、说明、模型锁与深度限制。把 `src/chat/prompt.rs:138–154` 和两个工具说明改为遵循当前声明，避免固定要求使用已隐藏的 `task`。不对生成的整段字符串做全局替换。其他协议仍可使用原合法形状。
4. **兼容解析**：在 `parse_spawn`、`parse_send_input` 及 `parse_input_items` 中先挡住未知键，只将白名单可选键的显式 `null` 当作缺省；旧的互斥对允许一侧为 `null`。嵌套项仅允许非本类型的**已知**空占位缺省。`role/target/type` 与选中分支的必需值不得为空。旧版省略 `title` 的容忍逻辑继续保留，不能把显式空字符串当合法标题。
5. **保留原语义**：`false`、`0` 仍是具体值，不把空串、空数组或字符串 `"null"` 当缺省；保留 `fork_turns=0`、`fork_context`、模型锁、预算、`thoroughness` 角色限制、`delivery/interrupt/trigger_turn` 一致性校验。冲突失败返回短英文纠正提示，零派发，不自动改写或重试。修复不会复活原会话的六个失败调用。

新声明下一个可成功解析的全字段示例（顶层所有属性 + 被选中 `text` 分支的所有属性，脱敏合成）。旧网关把三分支拍平成四键项的兼容性另测，不能由此例代替：

```json
{
  "role": "explorer", "title": "Inspect parsing",
  "items": [{"type": "text", "text": "Find the parser and report its location."}],
  "task_name": null, "fork_context": null, "fork_turns": null,
  "max_tokens": null, "model": null, "reasoning_effort": null,
  "thoroughness": "quick"
}
```

| 输入 | 期望 |
| --- | --- |
| 旧 `task` 单传 / 旧 `message` 单传 / 原本合法的混合图片 `items` | 保留语义，送交原有角色、权限及附件检查 |
| `task:null` + 合法 `items`，或文本项中的 `path:null` | 去掉已知无意义空占位，解析一次 |
| `task` 与 `items` 同时非空，哪怕文本一致 | 明确失败，不创建子会话 |
| `type=text` 携带非空 `image_url` / `path`，未知字段即使为 `null` | 失败，不忽略、不读取额外路径 |
| 两者都缺、都为 `null`、空数组、空白文本、参数截断 | 零派发，继续现有合法错误回传 |
| `delivery=steer` 且 `trigger_turn=false`，或旧 `interrupt` 语义冲突 | 失败，不改变队列与在途执行 |

### 7.4 Responses 声明的生成位置与具体形状

`src/chat/tools/schema.rs:241–245` 先调用 `enrich_spawn_tool_decl`，`src/chat/tools/subagent.rs:147–166` 把动态说明追加到基础描述后，再写 `properties.role.enum`。随后才由 transport 序列化。若重新从静态 spec 生成两个工具，会悄悄丢掉当前工作区的角色和限制。

**拟议实现**：在工具模块集中提供两种基础文案和参数构造，动态角色指导只计算一次。Responses 适配从冻结声明复制参数，保留实际 `role` 属性的完整对象和控制项限制；工具描述只将**已知完整基础前缀**替换为 Responses 版本并原样附加动态说明，不按关键词全局替换。若遇到未知来源的同名工具，不按名字强行改写；适配只接受确认来自内置委派声明的对象。数组自身的旧描述（`:174` 仍指向 `task/message`）也要同步改成描述 `items` 顺序及类型。非 Responses 请求不修改冻结对象。

| 工具 | 必需字段 | 可省略或为 `null` 的控制项 | 不再向 Responses 模型声明 |
| --- | --- | --- | --- |
| `spawn_agent` | `role, title, items` | `task_name, fork_context, fork_turns, max_tokens, model, reasoning_effort, thoroughness` | `task` |
| `send_input` | `target, items` | `delivery, trigger_turn` | `message, interrupt`；`delivery: "interrupt"` 是有效值 |

示例为局部声明片段。`maxItems`、`maxLength` 实现时取 `src/chat/agent/mod.rs:285–289` 中的 `MAX_INPUT_ITEMS` 和 `MAX_TASK_CHARS`；保留对整份输入的二次校验。嵌套联合参考 [结构化输出说明](https://developers.openai.com/api/docs/guides/structured-outputs?api-mode=responses)，不是对第三方网关的兼容承诺。

```json
{
  "items": {
    "type": "array", "minItems": 1, "maxItems": 32,
    "items": {
      "anyOf": [
        {"type":"object", "additionalProperties":false, "required":["type","text"],
         "properties":{"type":{"type":"string","enum":["text"]},"text":{"type":"string","minLength":1,"maxLength":8000}}},
        {"type":"object", "additionalProperties":false, "required":["type","path"],
         "properties":{"type":{"type":"string","enum":["local_image"]},"path":{"type":"string","minLength":1}}},
        {"type":"object", "additionalProperties":false, "required":["type","image_url"],
         "properties":{"type":{"type":"string","enum":["image"]},"image_url":{"type":"string","minLength":1}}}
      ]
    }
  },
  "thoroughness": {"type":["string","null"],"enum":["quick","medium","very_thorough",null]}
}
```

`delivery` 同理将 `null` 同时放入 `type` 和 `enum`。`image` 只接受原校验允许的内联 `data:image/...;base64,...`，**不接受远程 HTTP(S) URL**。`local_image` 保持现有路径、大小、工作目录与审批检查。只有在兼容解析时才容忍历史形状里非当前分支的已知 `null` 值，新声明本身不鼓励再生成这些键。

### 7.5 兼容解析的真值表

先使用允许键全集检查未知字段，再按具体 `type` 处理已知空占位，最后进入原有严格解析。禁止递归删除所有 `null`，否则未知字段与缺失必需值可能被掩盖。

| 形状 | 允许移除 | 必须存在且有效 | 保留的拒绝规则 |
| --- | --- | --- | --- |
| `text` | `path:null, image_url:null` | `type, text` | 空白文本、非空异类字段、未知键 |
| `local_image` | `text:null, image_url:null` | `type, path` | 空路径、越权读取、非空异类字段 |
| `image` | `text:null, path:null` | `type, image_url` | 远程 URL、非法内联数据、非空异类字段 |
| `spawn_agent` | 可选控制项及未选内容一侧的 `null` | `role`，合法内容；新声明要求 `title` | 省略标题仅保留旧解析兼容；显式 `title:null`、空标题均拒绝。非 explorer 有非空 `thoroughness` 仍拒绝 |
| `send_input` | 未选内容一侧、`delivery/interrupt/trigger_turn` 的 `null` | `target`，合法内容 | 已有队列冲突检查继续生效，不能把显式 `false` 当缺省 |

`parse_send_input:264–318` 已经对三个控制字段处理 `null`，这部分应复用，不重复写默认值。`delivery` 缺省或 `queue` 时默认排队，`trigger_turn:false` 只入队不唤醒；`steer` 指向下一步边界；`interrupt` 先中断再优先处理。`steer/queue` 搭配旧 `interrupt:true`、`interrupt` 搭配旧 `interrupt:false`、中断或 steer 搭配 `trigger_turn:false` 仍拒绝。`parse_spawn:131–137` 的 `fork_turns:0` 应关闭历史克隆，即使同时给了 `fork_context:true`。

### 7.6 分层证据：声明正确、派发正确、显示正确

1. **请求体**：`src/chat/transport/tools/tests.rs:25–36` 与 `src/chat/transport/responses/tests.rs:175–190` 目前按静态 spec 逐项全等。对两个工具改成显式新形状断言，其他工具继续逐项全等；保留工具数、顺序、扁平 `function` 和名称断言。`src/chat/tools/schema/tests.rs:121–162` 配合检查默认工具目录不漂移。断言不要调用被测转换函数生成期望值。
2. **模型提示**：联合核对 `src/chat/prompt.rs:139,152`、`src/skills/render.rs:16` 和 `src/skills/assets/lx-guide/references/subagents.md:126–127`。区分普通语义的“任务”与参数名；不让说明继续指导模型提交 `task`、`message` 或旧布尔 `interrupt`。`delivery` 枚举中的 `interrupt` 仍是合法文案。
3. **执行**：假 host 只证明分派次数；另以临时数据库和受控模型驱动 `src/event/chat/subagent/runner.rs:28–214` 的真实角色、模型、fork、预算和附件准备。断言开出一个关联到目标父会话的子会话及一条关系记录。非法输入最多保留失败工具记录，不能创建子会话或读取额外附件。
4. **回放**：`src/app/state/lx/chat/subagent_view.rs:50–55,105–127,207–218` 复用控制参数解析，`src/ui/main_content/lx/history/tool/subagent.rs:325–331,463–476` 绘制错误和输入预览。验证新旧格式的实时与重开显示一致；纯图片走 `[N image(s)]`，失败只显示脱敏原因，不回显占位路径或原始数据。
5. **失败边界**：网关若拒绝 `anyOf`，保留明确的 schema 错误，不自动再发旧双输入请求。若网关把分支拍平但无关值均为 `null`，可经兼容解析；仍塞入非空占位则拒绝。旧事故中的六条双非空调用继续失败是预期行为，成功标准是新合法声明能表达并完成一次委派。

## 8. 审核与交付边界

这份设计和 [task.md](task.md) 是实施前的审核稿。已完成参考仓库拉取、双索引、三路只读调查及边界确认。没有运行迁移、启动真实会话、重发失败任务或改动 Rust 源码。后续测试以临时库、合成记录、受控模型响应和真实请求序列化为主；真实供应商是否接受新的嵌套声明，必须单独列出验证状态。TUI 外观和真实滚动手感由用户执行 `cargo run` 验收。

# lx Minimal、阅读位置与委派兼容：实施及验收清单

2026-12-28 · **已交付并合并 `dev`（仅交付 B 与 C；A. Minimal 模式按用户决定取消移除）** · [设计、会话证据与关键代码](design.md)

> **交付结论**：
> - **B. 阅读位置稳定**：已完成并合并至 `dev`（提交 `6651cf63`），覆盖 `LoadChatIntent::{Open, Reconcile}`、`SessionExecutionSettled` 过期轮守卫、`chat_load.rs`/`session.rs` 静默对账早退、`thinking_toggled` 稳定身份重映射、选区失效清理，以及移除非用户主动触发的 `follow_bottom = true` 写入。
> - **C. 委派输入契约修复**：已完成并合并至 `dev`（提交 `f09c1ac4`），覆盖 `spawn_agent`/`send_input` 的 Responses 专属 `responses_tool_override`（仅声明 `items` + `anyOf` 分支 + `strict: false` + 保留动态角色说明）、`parse.rs` 容忍已知可选 `null` 占位同时拒绝双非空/未知键/远程图片 URL，以及 `prompt.rs` / `subagents.md` 同步更新。
> - **A. Minimal 模式（A1–A4）**：按用户决定**已取消并移除**，未合入 `dev`（不引入 DB v59 与 Daemon 协议 v4）。

`[x]` 表示已完成或已确认边界。`[ ]` 表示已取消（A 节）或留作后续实机回归。

## 0. 审核门槛

- [x] 拉取 `microsoft/FreeHand` 至 `/Users/yonah/projects/reference/FreeHand`，基线 `4d9a82a6`。初始化 CodeGraph 与 Codebase Memory，在两个图中定位运行时和工具定义。记录对照见设计 §2。
- [x] 确认 lx 主目录与基线 `40aebf80`；比对双图覆盖，对 `src/chat/tools/subagent.rs` 部分解析位置用真实文件补证。读取项目目录、代码、TUI、HTML 及三站点规范。
- [x] 三个只读 `explore` 并行完成：① 首页/持久化/发送链；② 结算重载/阅读锚点；③ 指定会话的本地数据、日志和参数校验。没有把原会话重新提交给模型。
- [x] Grill Me 十一项已确认，见设计 §1.1。重点：`bash + ask`、受信任项目指令、可重写的独立历史、触底一次摘要、超时终止、只由主动操作恢复跟随、兼容性修复且拒绝歧义。复审新增：无头续跑选中 Minimal 时写入前拒绝，不自动跳过。
- [x] 第二轮 3 个只读 `explore` 复审记忆与预算、视口、委派。主线复查 CLI、入口、沙箱、命令执行、旧测试与两份文档的一致性。问题索引见设计 §1.3；各新增用例仍待实施。
- [x] **用户审核通过 `design.md` 和 `task.md`。**
- [x] 审核核对完成；最终经用户决定取消 A（Minimal 模式），仅交付并合并 B 与 C 至 `dev`。

## 1. 执行规则与交付顺序

| 阶段 | 依赖 | 可验收结果 |
| --- | --- | --- |
| B 阅读位置 | 审核通过 | 本地与 daemon 的回归测试先失败再通过，真实对账后不抢视口 |
| C 委派兼容 | 审核通过，可与 B 独立交付 | 真实序列化的 Responses 工具声明没有双输入陷阱，合法调用一次派发，冲突零派发 |
| A1 入口与身份 | 审核通过，确认版本、迁移和入口暴露时机 | 首页选择、持久化、恢复、协议拒绝行为一致 |
| A2 执行面 | A1 的模式类型 | 精确工具集、短提示、受控 Bash、同步 Ask 可测试 |
| A3 记忆与计量 | A1 的身份与 A2 的执行回路 | 单步改写、回退、跨轮和重开恢复、触底兜底可验证 |
| A4 整合 | A1–A3 | 开放可发送入口，验证 A/B/C 互不串线；交用户实机确认 |

- [ ] 每个阶段动手前复核 HEAD、已有改动、目标文件与调用关系，确认索引没有陈旧或遗漏。主分支可能有新迁移；按当时最新版本顺延。不要清理、覆盖用户工作或操作 Git 暂存区。
- [ ] 允许阶段性只在测试中构建 Minimal；在工具面、沙箱和恢复闭环就绪前，不允许生产入口显示 Minimal 却实际跑 Native。
- [ ] 所有测试体放外部 `tests.rs` 或 `tests/<topic>.rs`。实现遵守纯状态、只读渲染、后台 IO、英文界面/提示、`tracing` 脱敏、生产路径无 `unwrap/expect` 的规范。
- [ ] 只针对改动运行下列检查，记录具体过滤器、实际命中数量、失败详情和复测结果。过滤器命中 0 项不算通过。任何需真实供应商、用户数据库写入或交互 TUI 的项目单列状态。

## 2. B：先复现，再修复主历史的跟随策略（已完成并合并 `6651cf63`）

### B1. 固定最小复现

- [x] 在 `src/app/update/chat/tests/daemon_sync.rs` 和 `src/db/service/tests/chat_load.rs` 复用已有会话、面板与临时库夹具。构造两屏以上历史、至少一个已展开工具结果、一段正文和末尾 streaming 助手消息。首屏绘制后用真实滚动更新将视口移到上一条消息中部。
- [x] 记录 `session_id`、正在阅读的消息 ID、步骤身份、首个可见正文片段、屏幕行、`follow_bottom`、`history_scroll`、选区与展开键。在库中结束本轮，投递 `SessionExecutionSettled`，**真正消费**产生的加载效应，并调用 `resolve_lx_history`。不得只测事件入队时的状态。
- [x] 在旧代码上确认失败位于同会话加载重置；另设 `Connected` 补偿重载与用户显式 `/resume` 对照组。若复现与设计不符，先修正证据，不能靠只测一个布尔值掩盖。
- [x] 在 `src/app/update/chat/tests/prompt_history.rs:293–416` 拆开主动发送、投递回执、主动 steer、后台提升四个断言场景；增加本地 `on_turn_committed` 对照。用上翻动作代替直接改布尔值，复现等待 ACK 期间的操作顺序。
- [x] `src/app/update/chat/tests/compact.rs:160–195` 改成原本跟随和原本离底两组，核对回执保留原意图。保留真实模型名、已结束计时、检查点及折叠断言。

### B2. 修复与约束

- [x] 为显式加载和静默对账建立可辨别的请求意图，逐个分类 `LoadChatSession` 的构造点。`daemon.rs:81,1150` 为对账，正常打开为显式加载。对账不得调用会清空整个窗格的入口切换逻辑。
- [x] 在终态处理器改变当前轮、移除活动记录、清审批之前校验会话和助手身份。随后在 `session.rs:441–629`、`db/service/chat_load.rs:48–386` 应用对账前再校验绑定、代次、修订。内层跳过时外层立即结束，不能再改入口、计划、沙箱、标题、成本或派发派生效应。有效对账仍回填已提交的富工具详情和用量。
- [x] 保护 `session.rs:525–539` 的待处理动作、报告芯片、粘贴态、草稿、队列和正在运行的操作。`thinking_toggled` 按旧消息 ID、步骤位置和类型重映射为新下标；找不到唯一身份时仅丢该项。不要原样复制旧位置数组。
- [x] 输入发送时贴底一次；本地/daemon ACK、后台提升、下一段交付、自动答复、后台报告、队列出队不再重复贴底。`try_send_internal` 等共享入口显式区分用户调用与后台续跑，不能把有用户文本等同于用户此刻操作。
- [x] 检查 `src/app/update/chat/{user_shell,web,openclaw,compact,usage,subagent}.rs` 与 `src/event/chat/steer.rs` 的主视口写入点。图片、命令、用量、摘要结果延迟到达时保留离底状态；保留按钮、滚动条到底、主动打开及主动发送入口。
- [x] 按设计 §6.3 补查 `pending_actions`、`openclaw/stream` 的队列续发及 `rewind_system`、`rewind` 和 `event/chat/rewind` 的选中/回执。`select_usage` 是撤回目标导航，保留一次性居中与后续阅读；不得把子代理的私有 `follow` 当作主聊天字段修改。
- [x] 在 `src/app/update/chat/tests/viewport_anchor.rs` 用真实旧快照验证展开、折叠、末行统计、置顶行和宽度变化。选择内容失效才清对应选择，不能在 UI 绘制过程中补写状态。

### B3. 验收矩阵

| ID | 输入与时序 | 必须断言 |
| --- | --- | --- |
| B-01 | 离底，成功、失败、取消各一次，执行完整对账 | 保持离底、原可见块一致；终态和用量正确，工具详情可展开 |
| B-02 | 已跟随，完成后增加 10 行 | 仍跟随最后可见行；没有误设为离底 |
| B-03 | 阅读中重连，服务端已结束；同一事件重复到达 | 不重置到尾部，不重复插入消息，不重置草稿和队列 |
| B-04 | 对账已入队，用户切会话或开始更新一轮 | 旧对账不换回旧会话，不把新轮改 Idle，不动新视口 |
| B-05 | 同一会话两个窗格，一边阅读一边跟随 | 各自维持独立状态，展开和选区互不污染 |
| B-06 | 主动发送后立刻上翻，再收到本地或 daemon ACK | 发送时贴底；ACK 后仍离底；输入历史恰好写入一次 |
| B-07 | 后台汇报、异步答案、steer 提升、已排队 Shell/Chat 出队 | 正常开始或交付，视口不跳；用户刚输入的草稿未丢 |
| B-08 | Web 生图回填、OpenClaw 排队续发、摘要结束 | 阅读块稳定，无隐藏热区；后台任务详情页保持原语义 |
| B-09 | 上方插入 8 行、当前块缩短或被删除、内容缩至一屏 | 优先同一逻辑行，再按有效范围钳制；后续又增长也不自行恢复跟随 |
| B-10 | 点击回底、手动滚到底、显式打开历史、主动提交 steer | 明确恢复跟随，清理回底控件悬停，不干扰输入历史 |
| B-11 | 新一轮含待答 ask 或待审批，收到旧 assistant 的迟到终态 | 新 active 记录、请求状态、问题与审批仍存在；不触发旧轮的提升或加载 |
| B-12 | 同一会话入队对账后开启新轮，或 `/new` 后重新打开相同 ID；刻意让旧快照有不同的模式/权限 | 检查外层回填及派发均为零，不写工作模式、沙箱、标题、选择、费用；保留芯片、草稿与 Shell 队列 |
| B-13 | 对账在上方插入、删除、重排消息和 part，含两个思考块及选区 | 展开只跟随原消息及步骤；身份失效只清对应项，不出现错误复制或错位高亮 |
| B-14 | 选 `/rewind` 的 usage 目标，随后上翻，最后收到删除/回滚回执 | 先居中正确目标，回执不重新贴底；锚点删除时回退到最近可见位置 |

## 3. C：修复委派输入契约（已完成并合并 `f09c1ac4`）

### C1. 脱敏复现与基线

- [x] 仅使用合成参数。保持事故的 11 键顶层、单个 4 键 `text` 项、`task/items` 都非空、两份文本相同/不同两种变化。旧代码应得到 `invalid_arguments`。该拒绝在新代码中仍应成立，不能把错误输入变成成功用例。
- [x] **真正先红的测试**：从 `openai_responses_tools` 的实际 JSON 检查新工具不再同时声明两条内容通道；再构造全键合法输入，可选项显式 `null`，验证 `parse_control` 接受。旧代码在声明和空占位两处均应失败。
- [x] 保存最小对照：旧 `task`、旧 `message`、`items` 内纯文本/本地图片/内联 `data:image`、角色别名与模型锁。远程 HTTP(S) 图片只作拒绝用例。保留原有限制和上限，不复制事故正文和路径。

### C2. 变更顺序

- [x] `src/chat/tools/subagent.rs:17–34,147–313`：按设计 §7.4 在 `properties.items.items` 声明 `anyOf`，每种分支只有 `type` 和对应数据字段，不能把联合放在根。可空枚举的 `type` 和 `enum` 都包含空值；数组和元素说明一致。保留注入的完整角色属性和动态说明后缀，`send_input` 只用 `delivery` 表达中断。
- [x] `src/chat/transport/tools/mod.rs:67–81`：限两个目标工具应用声明，显式 `strict: false`。验证 `src/chat/transport/responses/mod.rs:88–91` 最终请求体，避免只改单个 helper。检查其他工具与 Chat、Anthropic、Google 等原协议形状。
- [x] `src/chat/agent/parse.rs:48–211,250–350,495–611`：仅跳过已知可选空占位，先过滤再以**同一份归一化对象**判互斥并取值，避免判断用了过滤结果、分支仍读原对象的 `null`。错误文本给出正确字段组合，不泄漏原任务。
- [x] `src/chat/prompt.rs:138–154`、`src/skills/render.rs:16` 和 `src/skills/assets/lx-guide/references/subagents.md:126–127`：核对模型是否仍被引导使用已隐藏字段，避免修改普通语义的“任务”措辞。与 A2 合并核对提示版本、预算和缓存变化。
- [x] `src/chat/transport/tools/tests.rs:25–36`、`src/chat/transport/responses/tests.rs:175–190` 的旧全等断言只为两个目标工具增加专属期望，其他逐项不变。结合 `src/chat/tools/schema/tests.rs:121–162` 核对目录和经自定义角色注入的最终 wire，不能用转换函数自身生成期望值。
- [x] 在 `src/chat/agent/tests/mod.rs` 补解析正反例，假 host 只统计分派和回执；另用临时库和受控模型经过 `src/event/chat/subagent/runner.rs:28–214` 验证实际父子关系、角色默认与模型锁。再验证 `subagent_view` 和工具卡片的实时/历史一致性。

拟议判断的核心语义（伪代码；`validate_keys` 必须早于忽略 `null`）：

```rust
validate_keys(raw, allowed)?;
let text = raw.get(text_key).filter(|value| !value.is_null());
let items = raw.get("items").filter(|value| !value.is_null());
match (text, items) {
    (Some(value), None) => parse_legacy_text(value),
    (None, Some(value)) => parse_input_items(value),
    (Some(_), Some(_)) => reject_conflicting_inputs(),
    (None, None) => reject_missing_input(),
}
```

### C3. 验收矩阵

| ID | 合成用例 | 结果 |
| --- | --- | --- |
| C-01 | 完整 Responses 声明，含自定义角色 | `role/title/items` 或 `target/items` 必填；无互斥双输入；嵌套分支只含对应字段；角色未丢失 |
| C-02 | 使用设计 §7.3 新声明完整样例，Plan 下分派 explorer；在允许 executor 的模式另测自定义角色、`thoroughness:null` | 一次合法派发，非 explorer 不被空占位误伤；实际落库见 C-11 |
| C-03 | `send_input` 文本和混合图片，分别设置 `delivery` 为缺省、`null`、`queue`、`steer`、`interrupt`；旧控制项可为 `null` | 仅交付一次，队列、下一步插入、中断后优先执行正确；缺省触发不被错误关闭 |
| C-04 | 旧纯文本、旧 `items`、旧缺标题形状、有效旧 `interrupt`；对照 `title:null` 和空标题 | 保留省略标题的兼容解析，显式空值拒绝，历史记录不被改写 |
| C-05 | 两份内容非空且相同、不同或占位；两者都空 | 全部失败且零派发，不自动删字段、不调模型重试 |
| C-06 | 三种 `type` 分别构造拍平四键项：无关两键均 `null`、任意一个为非空、未知键 `null`、本类型必填值 `null` | 只允许已知的无关空占位；其余拒绝，额外图片路径零读取 |
| C-07 | `fork_turns=0` 且 `fork_context=true`、`trigger_turn=false`、不匹配角色、冲突 `interrupt/delivery` | 0 显式关闭克隆；false 保留不唤醒语义；非法组合不影响原执行或队列 |
| C-08 | 其他协议、其他工具、无工具摘要、Minimal | 其他协议仍可用，最小模式不出现委派工具，摘要无工具 |
| C-09 | 自定义角色注入后，分别序列化 Responses 与其他协议，再以反序执行 | 角色枚举、动态指导、模型锁说明未丢；两个专属声明无陈旧输入指令；冻结声明未被就地修改 |
| C-10 | 合法 `local_image` 和内联 `image`；非法远程 URL、错误数据、超上限数组、非空占位 | 合法图片顺序及归属正确；非法输入不能执行、读取无关文件或自动改成纯文本 |
| C-11 | 临时库真实 runner：一次合法 spawn、一次跟进，再投递一个冲突输入 | 只有一条对应 `agent_subagent` 关系及一个子会话，角色、模型、fork、预算符合配置；冲突不多建记录 |
| C-12 | `spawn_agent` 和 `send_input` 新旧格式、steer、纯图片和失败卡片，重开后重复查看 | 预览与原记录一致，纯图片展示 `[N image(s)]`，失败不泄漏原参数；历史回放不执行工具 |

真实网关是否接受嵌套分支不由离线测试证明。若后续获准联调，使用独立合成会话、一条短只读任务、一次 `send_input`，记录结果码、参数键集合、子会话数量和实际角色。不得重发原会话或为排障默认打开全局明文 payload 日志。

## 4. A1：入口、会话和协议

- [ ] `src/app/state/lx.rs` 增加独立 `Minimal`，五项顺序与循环键统一。`uses_local_chat` 的调用逐个核对，不能把允许本地会话误解为自动允许所有 Native 功能。
- [ ] `src/app/update/pane.rs`、`pane/entry.rs` 统一键盘、点击、首页绑定状态、非空草稿与面板优先级。跨入口清除专属瞬态；不要继承旧请求、工具列表或可编辑文件句柄。
- [ ] `src/ui/text.rs`、`src/ui/main_content/lx/{brand,page_layout}.rs` 和 `src/ui/main_content/lx.rs` 增加英文标签、Tip、标题与几何；首页资源计数只显示生效项。验证 40×10、窄而高、横排临界宽度前后各一列、常规桌面及 Web 专属面板。
- [ ] 命令、提及和执行前门禁复用同一能力边界。确认 `/resume`、`/model`、`/usage`、`/new`、`/rewind`、`/compact`、`/cd`、`!` 可用。`/plan`、`/build`、`/btw`、委派和外部代理入口既不推荐也不能绕过。
- [ ] 数据库核对 `SCHEMA_VERSION` 和并行迁移。采用设计 §3.2 的扩展表；首次普通发送、首条 Shell 在同一事务创建身份行，任一步失败整体回滚。旧数据无需逐条迁移。所有身份查询区分“没有扩展行”和“读取失败”。
- [ ] `src/db/chat/{mod,user_shell,hybrid,favorite,fork}.rs` 与 `src/db/service/{chat,chat_load}.rs` 处理首轮、续轮、历史标签、收藏、分叉、重开与删除。检查跨工作区约束、子会话不可作为主会话恢复、回退后的投影有效性。
- [ ] `src/event/daemon.rs`、`src/daemon/coordinator/engine.rs` 与后台重启入口编码 `minimal`。既有会话客户端值与库不一致时拒绝，不自动重试 Native。按审批决定更新 `src/daemon/protocol.rs`，验证 `src/daemon/discovery.rs` 忙碌旧端、空闲旧端和协议漂移。
- [ ] `src/event/chat/user_shell.rs:249–269` 的独立模式映射改用冻结入口。审查 `src/daemon/coordinator/engine.rs:234–265` 的合成请求：虚拟窗格重建后按 DB 身份校验，不为 Minimal 执行不支持的异步答案流程。核对旧写入端仍活跃时升级门禁发生在迁移之前。
- [ ] `src/chat/agent/exec/mod.rs:61–91,121–226,321` 对显式 ID、`--last` 以及绕过命令行直接装配的调用复用同一个身份检查。选中 Minimal 后返回英文提示，拒绝时不新增消息、不改变模型选择、不发请求、不改选上一条 Native。
- [ ] 先在临时库/获准的副本验证版本升级、无变化重开、记录数和约束。记录 `PRAGMA user_version`、`integrity_check`、`foreign_key_check`；失败即停。不得在用户真实库上做破坏性验证或回退版本号。

## 5. A2：执行面和短提示

- [ ] `src/chat/events.rs` 与 `src/chat/agent/mod.rs` 新增专属 purpose/surface，普通、深度和声明回退分派一致。`src/chat/tools/schema.rs` 单独组装 Bash 与同步 Ask；冻结的声明、实际请求与执行授权三者逐一比对。
- [ ] `src/event/chat/stream_start.rs` 选择模式早于 MCP 等待、目录注入、提示尾部缓存、环境与普通阈值计划。`src/event/chat/timeline.rs`、`src/chat/context/mod.rs` 提供专属装配路径，不能在 Native 预裁剪之后重新拼接历史。
- [ ] `src/chat/prompt.rs` 生成以 `AGENT_NAME` 开头的短英文模板；测静态词数、UTF-16 上限、首段跨轮稳定、受信任指令独立生效。用长 `AGENTS.md`、不受信任目录和跨模式同模型缓存作为反例。
- [ ] 检查 `src/chat/agent_loop/{admission,tool_batch,executor,mod}.rs`：串行、并行、别名、Hook 改参后、空工具列表回退均限制工具名。伪造 `spawn_agent`、`exec_command`、`ask_async`、`mcp_call` 不产生执行副作用。
- [ ] Bash 只接收 `command/description/timeout_s`。接入已有进程管理器和沙箱，明确 Bash 可执行文件、cwd、非 PTY、命令审批与当前会话环境。不要由普通用户 `!` 快捷入口代跑。对原 `exec_command` 生效的限制不能因为改名失效。
- [ ] 按设计 §4.1 检查 `agent_loop/hooks.rs:16–31` 的用途开关、`sandbox_decision.rs:34,323` 的名称守卫和 `executor.rs:382–455` 的 RTK 改写。按 `exec_command` 匹配既有命令策略，模型消息保留 `bash`。同一个 Hook 不得运行两次；拒绝非法 `updatedInput` 后零启动。
- [ ] 对齐 `src/event/chat/tool_calls.rs:715–730` 的潜在修改判断、`LxChat::has_running_exec_command`、进程登记、回放与工具分组。明确双流按捕获顺序展示，不用跨流精确顺序作为断言。
- [ ] `src/chat/process/manager/mod.rs:493–520` 两个到期分支统一按策略处理，复用停止与回收流程。覆盖自然退出、超时、用户取消同帧竞争及用户明确后台化。等到真实终态才报告超时，保证一次结算、没有重复后台通知。
- [ ] Bash 卡片完整呈现实际命令、退出码、耗时与受限输出；长 UTF-8 首尾剪裁不切坏字符。审批、失败和停止遵守现有 pane toast 归属及工具树规范。
- [ ] 复用同步 `ask`，验证选项、手填、等待、取消、恢复。问答结果必须与原调用配对；无独立异步自动轮。

## 6. A3：可编辑副本、计量与触底保护

### A3.1 候选副本与事务

- [ ] 纯数据转换和边界验证放在 `src/chat/agent/` 的对应职责模块，`agent_loop` 只负责在采样边界收发数据，平台目录和原子文件处理走 `src/platform/`，数据库写入由 host/event 通道完成。不要在 UI 或 `app` 内执行文件 IO。
- [ ] 确认当前执行主机、会话、代次、临时根的真实访问能力。为每次运行创建独占目录，使用 `$LX_TRANSCRIPT`，只读/不可达时如实降级；不将整个 lx 配置目录设置为可写。
- [ ] 按设计 §5.1 生成中立投影。建立稳定 ID 与可信历史组映射，区分可编辑的已完成前缀、已消费本轮组、当前输入、未消费尾部；保护消息不出现在可写区。图片与供应商元数据不接受任意路径或未验证输入。
- [ ] 加入长度、版本、未知字段、重复引用、成对结构、错误角色、路径类型、并发写入校验。解析或版本冲突时整体保留上一版本，不半采用。记录每次发布已见的内容指纹，同一坏文件只提示一次，不反复扩充模型输入。
- [ ] 实现设计 §5.4 的候选生命周期：首个 pending 冻结 `recovery_tail`，二次编辑替换候选而非尾部。后到 steer、已结束 Shell、Hook 和工具结果按身份去重。请求发出时锁定候选版本，响应不能提升尚未发出的版本。partial、失败、取消不提升。
- [ ] `run_agent_turn` 发包前重建 `ModelContext.items`、`request.turns` 和合成索引。Minimal 禁止 `next_request` 隐式重复前插 `compact_summary`；有有效投影时只用投影及其边界后的增量。分别捕获请求实际输出，搜索已删除的合成标记，确保所有协议均无旧文本。
- [ ] 原子校验 `session_id + generation + 投影 revision + 预期会话 revision + base_checkpoint_id + 边界消息 ID/sequence`。验证 ACK 重复、丢失、旧代次迟到、两窗格和重启。当前轮已消费组的编辑在内存有效，正常封口再提交；崩溃时只恢复已封口版本和真实尾项。
- [ ] 处理 `/new`、切模式、`/resume`、`/rewind`、分叉、切模型、手动摘要和删除。覆盖仅清投影不删身份；完整删除父会话才级联清理。崩溃恢复不能误采纳上次临时文件。

### A3.2 用量与压缩

- [ ] 在 `record_measured_step` 附近基于实测 usage 生成下一步计量，只保留最新一行。按设计 §5.6 区分输入加输出、累计账单与编辑后估算；校验两种图片、中文、空分母、前缀变化、计量行自身、未知费用和切模型。估算不能写回真实用量。
- [ ] 在 `src/chat/agent_loop/auto_compact.rs` 为 Minimal 选择独立策略，保留最终预留检查。覆盖普通采样及追加 steer 后的两次入口；禁止走 `maybe_auto_compact_with_idle` 的强制微压缩、多块循环或缩块重发。使用最终摘要请求估算约束输入和输出，恰好一次扣安全余量。
- [ ] 在 `src/chat/agent_loop/mod.rs:838–862` 的普通请求失败路径区分已输出、编辑形状拒绝、可靠窗口溢出及其他错误，复用 `src/chat/client/retry.rs:194–212` 的分类。绑定独立的编辑回退额度与摘要额度，发前预测与上游超限共享后者。只有成功推进至下一步才重置。
- [ ] 按设计 §5.7 用可计数的模拟传输断言物理请求次数。摘要本身不走通用多次重试；仅在有效缩小且可继续时采纳。无前缀、无安全输出空间、摘要失败或费用不确定时明确停止，不重放任何有副作用的工具。
- [ ] 启用受控假模型逐步捕获请求，验证实际序列化请求内容，而非只比较界面文本、DB 行或模型自述。

### A4. 整合验收矩阵

| ID | 场景 | 可判定结果 |
| --- | --- | --- |
| A-01 | 首页五项正反循环、点击、草稿、弹层、Web 二级焦点 | 焦点唯一、编辑键不被吞、窄屏所有入口可达、隐藏元素不可点 |
| A-02 | 普通首条、`!` 首条、首轮提交失败 | 成功的身份和消息同事务；失败无孤儿行，草稿仍在 |
| A-03 | 新旧数据库、收藏、重开、分叉、`/new` | 存量用户入口不漂移；Minimal 重新打开仍为 Minimal，父子文件及上下文独立 |
| A-04 | 本地、daemon、协议漂移、后台续跑 | 同一入口和工具面；未知入口或旧端不兼容时不发包、不默认为 Native |
| A-05 | 受信任与不受信任指令、MCP 冷启动、长指令 | 英文短提示身份正确；信任规则有效；无隐含目录注入与 MCP 等待 |
| A-06 | 检查多协议最终请求及越权伪调用 | 声明精确为 `bash + ask`，无工具摘要为空；执行端不能绕过冻结集合 |
| A-07 | 命令默认值、1、86400、0、86401、负数、小数 | 上下限判断与秒转毫秒正确；非法值零启动；用模拟时钟验证长时限 |
| A-08 | 短命令、非零退出、输出过大、超时与取消竞争 | 合并输出、退出码、耗时、截断提示正确；一次回收，无意外挂后台；Native 仍按原策略 |
| A-09 | 受限根、无 Bash、Hook 拒绝、审批拒绝、同步 Ask 中止 | 无权限提升、无未批准命令、无卡死等待、无多余工具回执 |
| A-10 | 删除旧前缀、改写文本、重排、以笔记替代调用组 | 下一次真实请求已变；当前输入和未消费尾项各一次；原消息与原始调用可查看 |
| A-11 | 半写 JSON、超限、越界引用、重复、伪造调用、链接替换 | 整份拒绝、沿用 last good；错误脱敏，不读额外文件、不触发副作用 |
| A-12 | 同步追加 steer、迟到旧版本、部分流、服务端拒绝 | 不丢新输入；仅明确的编辑形状拒绝且无输出时至多回退一次，不重跑 Bash |
| A-13 | 完整结束、崩溃重开、手动压缩、撤回穿越边界 | 正式版本只覆盖一次，空数组与未初始化可区分，不复活撤回数据 |
| A-14 | 计量跨步、一个步骤多个工具、缓存命中与无定价 | 最新计量行一条，无额外模型请求、重复计费或虚构零值 |
| A-15 | 设 `W=100000,R=4000,P=95999/96000/96001` | 第一项不压缩；后两项有前缀时可触底一次。先编辑到可容纳则摘要为零次 |
| A-16 | 重复治理、服务端超限、无前缀、摘要失败或仍超限 | 每次溢出最多一次摘要；无法继续明确停止，当前输入仍可恢复 |
| A-17 | Native/Hybrid/Minimal 在同一工作区轮流切换、流中上翻 | 不串提示、声明、沙箱与上下文文件；均通过 B；仅支持委派的入口验证 C |
| A-18 | 显式 ID、`--last` 最新为 Minimal 且存在更旧 Native、直接构造 exec 续轮 | 三种均在写入前拒绝，提示 `/resume`，不换会话；消息数、revision、用量不变，模型请求为 0 |
| A-19 | `exec_command` 规则拦截 Bash；Hook 改写命令或插入后台/提权参数 | 同一规则只匹配一次；允许改写时审批与执行命令相同；非法改写、策略拒绝均零启动 |
| A-20 | Bash 正常退出、用户取消和到期竞争；对照批准的沙箱重试、未批准重试 | 原始调用 ID 与卡片一致，普通路径最多执行一次，只有已批准的沙箱重试允许额外一次；超时无第二条后台消息 |
| A-21 | 相同坏 JSON 连续两步，随后合法二次编辑并追加 steer，再遇服务端结构拒绝 | 同一坏版本仅提示一次；回退至 `H0,U,G1,G2,S` 各一次；执行器没有重跑 G1/G2 |
| A-22 | 手动压缩后编辑、恢复，撤销检查点后创建同号 sequence 的另一条消息 | 摘要恰好一份，旧投影不能覆盖新消息；失效后保留 Minimal 身份；有效的空投影不恢复原文 |
| A-23 | 候选在途再次写入、重复 ACK、崩溃重开、改写后切换协议 | 只提升实际发出的版本，旧写入不能覆盖新投影；`items`、`turns` 和实际请求均无误删或复活 |
| A-24 | 中文混合代码、两类图片、空文本、未知输出上限以及设计 §5.6 数值样例 | 示例得到 `~13900`，图片及计量开销各计一次，未知值保守降级，估算不改实测与账单 |
| A-25 | 发前触底后上游再报溢出；另测仅服务端溢出、普通 400、partial、摘要超时/无收益 | 第一种和单独溢出至多一次真实摘要发包；普通 400、partial 不触发摘要；超时不重发、无改善不写新边界 |

## 7. 定向验证与提交审核材料

拟用过滤器，实施时按真实模块名调整；同一阶段已命中目标就不为凑次数重复运行。受影响的 Rust 代码满足格式和 Clippy 要求，交互部分单列用户验收。

| 工作包 | 定向检查命令（待执行） |
| --- | --- |
| B | `rtk cargo test app::update::chat::tests::daemon_sync`、`rtk cargo test db::service::tests::chat_load`、`rtk cargo test app::update::chat::tests::prompt_history`、`rtk cargo test app::update::chat::tests::compact`、`rtk cargo test viewport_anchor` 及 B-07、B-08、B-11 至 B-14 的命名回归用例 |
| C 声明及解析 | `rtk cargo test chat::agent::tests`、`rtk cargo test chat::transport::tools`、`rtk cargo test chat::transport::responses`、`rtk cargo test chat::tools::schema`、`rtk cargo test chat::tools::tests` |
| C 执行与卡片 | `rtk cargo test event::chat::subagent`、`rtk cargo test subagent_view`、`rtk cargo test ui::main_content::lx::history::tool::subagent`；若夹具位于上层测试模块，改用确切用例名 |
| A1 | `rtk cargo test home_nav`、`rtk cargo test db::service::tests::resume`、`rtk cargo test daemon::coordinator::engine`、`rtk cargo test daemon::discovery`、`rtk cargo test chat::agent::exec::tests` 及模式迁移、布局、分叉用例 |
| A2 | `rtk cargo test chat::prompt::tests`、`rtk cargo test chat::process::manager`、`rtk cargo test chat::agent_loop::tests::sandbox_rules` 及 Bash、Ask、权限拒绝用例 |
| A3/A4 | `rtk cargo test minimal`、`rtk cargo test chat::agent_loop::tests::auto_compact` 及真实协议序列化、撤回与重启夹具 |
| Rust 收口 | `rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`。有差异时仅格式化本次所改文件；按项目规范在提交前完成必要检查。 |

### 跨阶段复核及退出标准

共 51 个验收编号（A 25、B 14、C 12），每个编号允许包含多组参数。**编号数不是已运行的测试数**。按以下证据归档，缺少前置就标为待验证。

| 证据 | 最少需要记录的内容 | 不足以证明的单一证据 |
| --- | --- | --- |
| Minimal 身份 | 首次落库与重开后的逻辑入口、daemon 编码、最终工具名集合、CLI 拒绝前后计数 | 仅首页出现标签 |
| 记忆改写 | 合成标记出现次数、保护尾部顺序、检查点及边界、普通/摘要请求物理次数 | 仅 `transcript.json` 已变或界面仍有历史 |
| 阅读位置 | 结算前、应用完 DB 效应后、快照重建后三个时点的可见内容、意图和代次 | 仅事件刚入队时的 `follow_bottom` |
| 委派 | 最终工具声明、合法/非法参数分派次数、父子关系行数、恢复后卡片 | 仅假 host 返回成功，或只有模型的文字说明 |

### 用户手动验收脚本（实施后）

1. 用 `cargo run` 开一个新窗格，确认默认 Native。空输入按右键选 `Minimal`，再点邻项切回；缩窄窗口确认没有标签或输入框重叠。验证 Web 专用页与原来的 `Tab` 操作。
2. 在临时项目让模型执行一个短命令并用 `ask` 提问。确认真实命令、回答、费用、取消和输出符合预期。`/new` 后 `/resume` 回来，确认入口和上下文仍为 Minimal。
3. 发一条多屏回复，生成途中上翻，展开旧工具结果，记下首行；等回复结束并完成用量刷新。保持原位置后手动回底，确认仍能跟随。分别验证正常结束、取消和两个窗格观看同一会话。
4. 如批准真实网关联调，在 Native 的独立测试会话用 explorer 处理无敏感信息的短只读任务，确认创建一次且能收到后续输入。此项不能用 Minimal 测试代替。

### 完成记录（实施后据实填写）

- [ ] 每组记录：基线、变更位置、失败复现、修复后结果、命中测试数、仍未验证项。源码分析不能代替真实运行证据。
- [ ] 核对没有因修复 C 加入 Minimal 委派工具，没有因修复 B 删除必要的数据库对账，没有因 A 影响 Native 正常阈值和前台超时行为。
- [ ] 将最终入口、跟随语义、提示预算例外和目录归属同步到受影响的现有规范；补全审核与实施日期。若范围变化，先更新两份文档重新确认相关变更。
- [ ] 风险收口：临时目录已清理、无真实会话正文进入日志与夹具；迁移副本检查记录可追溯；真实网关、跨平台 Bash、交互观感各自标明通过或待验。

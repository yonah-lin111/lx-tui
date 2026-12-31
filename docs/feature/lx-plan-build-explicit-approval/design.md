# lx：Plan 显式退出、文档版本审批与 Build 消息

**第三版 · 已完成实施、自动化验证与 P1–P3 Review 修复（见 [review.md](./review.md)，待用户手测 T6.2 并确认合并）。** 调研时间：2026-12-30 至 12-31。配套：[task.md](./task.md)、[review.md](./review.md)。

**实施补充演进**：
- 首轮空窗格模式同步（`f3d656c3`）：未落库空窗格（`session_id == None`）本地切换 Plan/Build 保持 `work_mode_epoch = 0`，`TurnSubmitted` 首次绑定新会话时复位 `0`，避免首轮 `request_build` 广播 `epoch = 1` 被误判过期丢弃；
- Plan 绑文档独立工具（`0e8ebb81`）：Build 模式保留 `enter_plan`，Plan 模式拆出独立 `bind_plan_docs(files=[...])` 与 `◆ Bind plan docs` 系统卡片，避免已在 Plan 下重复展示 `◆ Enter plan`；`PROMPT_VERSION` 递增至 `lx-36`；
- 权威同步回执：为 `DaemonEvent::WorkModeUpdated` 增加 `authoritative: bool`，打破同 epoch 模式冲突的无限同步回环。

**本次复审改变了什么**：执行时始终带上当前草稿；Plan 内子代理详情页也不能续发；新增一个会话字段表示本段是否已进入文档审批流程。第一版按历史 `stale` 反推资格的 SQL 已撤销。完整冲突对照见 §7；审批状态表、迁移与回退见 §4.3–4.6；用户消息和复制规则见 §6。

## 1. 要解决的三个问题

1. **发送是在讨论，批准是在选择动作。** 在 Plan 输入框发任何自然语言都不能切 Build。包括「批准并执行」、执行模板、讨论里引用的命令和模型给出的执行建议。`/build [note]` 只打开面板。只有明确选择实施或只切换，才允许离开 Plan。
2. **讨论已生成的 MD 不应丢掉审批资格。** 用户要能问「为什么这样设计？」、追问几轮、看完回答后批准原文件。决定是否还能批的是被提交的文件版本，不是对话轮数或问题措辞。原文件变了就必须重审。
3. **实施轮先看到用户发了什么，再看到批准了什么。** 上方是完整附言（无附言时显示 `Implement the plan.`），下方是独立可折叠的 `Build approved` 卡片。仍是一条消息、一个实施轮。

### 1.1 Grill Me 决策记录

| 决策 | 用户已确认的边界 | 验收口径 |
| --- | --- | --- |
| Q1 退出条件 | 仅显式切换，保留 `Switch to Build only` | 输入框发送不产生 Build 裁决；只切换不发消息 |
| Q2 复现位置 | 暂时不确定是首发、追问还是面板按键 | 三类场景独立复现，不能把文本直批当成所有现象的唯一根因 |
| Q3 防误批 | 默认 `Stay in plan`，`Shift+Tab` 仅开关审批面板 | 在面板中方向键选项后 Enter，或直接点击动作；默认 Enter 不执行 |
| Q4 无附言 | 默认英文短句＋卡片 | 有附言时不加默认短句，不复述上一轮问题 |
| Q5 续用子代理 | Plan 保持 `resume_agent`、`send_input` 禁用，修正引导 | 允许按配置新开只读 Explorer，允许利用已有报告 |
| Q6 消息语义 | 单消息展示拆分 | 不追加模型消息、用户记录或 Hook；复制和置顶只用显示正文；保留编辑、分叉限制 |
| Q7–8 追问 | 否决「所有追问统一撤单」，按文档版本保留 | `Documents` 保留待审；`Proposal` 在有效普通追问后失效；收起不等于否决 |
| Q9 文档失效 | 重新提审后才可一键执行 | 不准退回按讨论执行，仍可只切换。纯讨论、从未提审的绑定文档仍可显式按上下文执行 |
| Q10 附言来源 | 自动弹窗和手动打开都带上确认瞬间的当前草稿 | 有正文时提示会一并发送；只切换、Stay、Esc 不发送。压缩过程中再写的新草稿不属于本次批准 |
| Q11 手动续用 | 父会话为 Plan 时，详情页也禁发追问，包括向运行中实例 steer | 允许查看已有报告、停止任务；拦截发生在清稿、记历史、入队或恢复之前 |
| Q12 数据持久化 | 允许新增一个会话字段；此次只更新方案 | 首次正式提交文档时置位，失效保留，退出 Plan 清零；不改变聊天记录与模型交接格式 |

覆盖 Native / Hybrid 主聊天，本地和共享 Daemon。无头 exec 仅对齐共用提示与工具准入。Web 站点的模型名、`/resume` 会话列表、`update_plan` 进度清单、独立权限/沙箱审批均非这里的模式开关。

## 2. 联网依据与取舍

通过 Context7 查询官方文档，联网搜索后复核官方原文和发布标签。查询 GitHub `releases/latest` 时返回 [Claude Code v2.1.358](https://github.com/anthropics/claude-code/releases/tag/v2.1.358)（12-24 UTC）与 [Codex CLI rust-v0.180.0](https://github.com/openai/codex/releases/tag/rust-v0.180.0)（12-23 UTC）。Claude 文档为滚动更新页，以下仅引用交互规则；Codex 源码固定到发布标签。未把讨论帖当作版本规范，也未安装运行两款 CLI。

| 参考 | 核实到的行为 | lx 的选择 |
| --- | --- | --- |
| [Claude Code：Review and approve a plan](https://code.claude.com/docs/en/permission-modes#review-and-approve-a-plan) | 交互式 Plan 中，用户可同意实施并选择权限方式，也可 `No, keep planning` 继续讨论。经典审批提示打开时 `Shift+Tab` 可以批准；无审批提示时是切换模式。部分会话另有规划侧栏。 | 采用「审查 / 继续规划」分离；不照搬二次 `Shift+Tab` 批准，也不把批准计划当成批准所有后续工具。 |
| [Codex：Plan 模板，Mode rules](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/collaboration-mode-templates/templates/plan.md#L5-L16) | 明确结束模式之前，用户意图、语气、命令式表达不改变模式。要求实施时仍规划实施。`update_plan` 是独立工具。 | 删掉自然语言直批，运行时状态决定权限。提示词解释行为，不承担授权。 |
| [Codex：实现选择器](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/tui/src/chatwidget/plan_implementation.rs#L9-L103) | `Implement this plan?` 提供当前会话执行、清上下文新会话执行、留在 Plan。当前会话用 `SubmitUserMessageWithMode` 发送 `Implement the plan.` 和 Default 模式；留在 Plan 无执行动作。 | 借用短句和用户轮表现。lx 的 compact 是压缩当前上下文，不称为新会话。默认 Stay 是本次决策，不宣称是 Codex 默认值。 |
| [Claude Code：子代理权限](https://code.claude.com/docs/en/sub-agents#permission-modes)、[恢复子代理](https://code.claude.com/docs/en/sub-agents#resume-subagents) | 普通子代理在父会话 Plan 下受 Plan 限制，团队成员另有规则。`SendMessage` 可唤起已完成或已退出的停止实例，恢复沿用原工具集。 | 续用的前提是父级限制仍生效；不能仅根据工具名称判断安全性。 |
| [Codex：子代理](https://developers.openai.com/codex/subagents/)、[V1 resume handler](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/tools/handlers/multi_agents/resume_agent.rs#L32-L103)、[child config](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/agent/child_config.rs#L136-L244) | 实现有目标 ID、深度和同会话检查，并据当前 turn 构造恢复配置；子代理沙箱和审批设置有继承机制。 | 这证明有恢复机制，不证明所有 Plan 会话始终可调用它，也不等于 lx 的 WorkMode 已继承。 |

两者可借鉴的共同点是「讨论与执行有不同入口」。文档版本保留、默认 Stay、只切模式和失败后的重审限制是 lx 自己的产品决策。

## 3. 当前行为：已定位的代码与尚未证实的现象

### 3.1 三条会让用户感觉“刚发送就进 Build”的路径

**A. 文本直批，条件明确。** `src/app/update/pane.rs:648–655` 的输入框 Enter -> `src/app/update/chat/mod.rs:258–260` `try_send` -> `try_send_internal`。在普通追问逻辑之前，`:463–496` 先检查 `DirectComposer`、无附件、Native/Hybrid、Plan、非空、同会话同 epoch 的待审请求，并运行 `is_explicit_build_execution_command`。命中且空闲时直接返回：

```rust
// 现状节选：这里截走了本应进入普通发送路径的草稿。
return work_mode::submit_direct_build_approval(state, pane, req, draft);
```

`src/app/update/chat/work_mode.rs:644–901` 包括短语归一、中英文白名单、双 MD 文件名检查和 `## Supplementary Requirements` 模板匹配，最终发 `ApproveAndBuildWithMessage`。这是 [旧设计](../lx-interaction-ordering/design.md) 的明确特例。本次删除整条特例及仅服务于它的辅助函数，不改白名单，不新增意图识别。保留 `SendOrigin`：`mod.rs:556–574` 仍用它登记 `direct_turn_candidate`，关系到快速撤回。

`src/event/chat/mod.rs:667–714` 在实际派发前处理工作模式效应。`src/event/chat/work_mode.rs:568–675` 先验待审内容、再提交 DB、同步窗格、发合成交接。所以用户能看到一次发送直接触发真正的 Build，不只是底栏图标变化。Daemon 的 `src/daemon/coordinator/engine.rs:662–676` 对无附件请求也可能再走 `try_send`；只改键盘层不能消除直批。

**B. 面板截走输入。** `src/app/state/lx/work_mode.rs:127–257` 的三种面板都用 `PanelWindow::new(0)`。有内容时第 0 项是执行或压缩执行（占用 `>= 40%` 时优先压缩）；空白 Plan 第 0 项是只切模式。`pane.rs:463–468` 再按 `Shift+Tab` 直接确认。`src/app/update/chat/slash.rs:118–147` 让 Tab 和 Enter 共享确认。`src/app/update/pane/popups.rs:348–375` 悬停与点击都会改变 `active`。因此单改默认索引不够。

**C. 首轮与跨端状态，需复现。** 无待审单不能命中 A。`src/app/update/chat/tests/work_mode.rs:64–83` 只证明 `/plan task` 产生 `BeginChatTurn` 前是 Plan，未覆盖首轮建库至重载。必须比较以下四个观察点，区分标签偏差和真正的权限变化：

| 阶段 | 核对点 | 具体风险，不作为已复现结论 |
| --- | --- | --- |
| 进入 Plan | `src/app/update/chat/work_mode.rs:158–186` | 新会话还没有 ID，只改窗格；既有会话发 `PersistWorkMode`。 |
| 提交 | `src/event/daemon.rs:335–391`，`src/daemon/coordinator/engine.rs:613–651` | 客户端把窗格模式写到 `env`，新会话按它初始化且 epoch 为 0；既有会话读 DB。窗格消失、旧请求晚到、已有 DB 记录均需区分。 |
| 首轮执行 | `src/event/chat/stream_start.rs:304–325,451–477,627` | **静态确认：落库结果被丢弃。** 首轮 `set_session_work_mode(..., false)` 会增加 DB epoch，代码只处理 `Err`。Daemon 新会话内存从 0 开始；若没有中间重新绑定，首轮直接提审会带旧 epoch。这能导致提审失败，不能据此断言已切 Build。 |
| 模式投影 | `src/daemon/live_state.rs:88–89`、`src/daemon/coordinator.rs:379–424`、`engine.rs:739–766`、`src/app/update/chat/daemon/projection.rs:576–593`、`src/app/update/chat/daemon.rs:1513–1589` | Live 初值 Build/0，登记后才同步实际模式；投影接受相等 epoch。用可控顺序验证初始快照与同 epoch 冲突。不能把其他终端合法批准的新 epoch 一并吞掉。 |

成功标准同时检查 `pane.lx.work_mode`、数据库模式与 epoch、Daemon live、实际 `ModelContext` 的工具准入。首轮快照丢失和先发布后补模式是能从代码确认的缺口，必须补回归；用户现场究竟命中哪条仍待验证。与上述路径无关的全局同步逻辑不据猜测改写。

### 3.2 首轮和跨端的快照契约

**可构造的反例**：Daemon `handle_start_turn` 接到无 session ID 的 Plan 首发，`engine.rs:647–650` 写 Plan/0。新建会话行默认 Build/0。`stream_start.rs:458` 以 `record_switch = false` 写 Plan/1，`src/db/work_mode.rs:149–168` 只跳过切换历史，仍递增 epoch。若模型首轮直接发 `request_build(proposal=...)`，`src/event/chat/work_mode.rs:869,908–916` 从窗格采集 0，`create_build_review` 在 `src/db/work_mode.rs:252–255` 比较 1 与 0 后拒绝。先调用一次新增绑定的 `enter_plan` 可能刷新 epoch，掩盖问题，所以两条用例必须分开。

| 位置 | 权威来源与改动 | 不允许的结果 |
| --- | --- | --- |
| 新会话首次持久化 | 入口携带“本次新建”的事实，只有该分支可把初始 Build 行写成 Plan；取回 `ModeSnapshot`。已为 Plan 时读取完整 `SessionWorkModeState` | 仅因当前窗格是 Plan 就覆写库里其他端刚确认的 Build |
| 启动模型前 | 在冻结请求和工具准入前统一取同一份最终快照。先结束对窗格的只读借用，按 pane、session、generation 校验后回写，后续 `.with_work_mode(...)` 取该快照 | 只修底栏，模型仍以错误模式运行；或把已有 `pending_review` / 绑定清空 |
| Daemon 登记 | `src/daemon/coordinator/engine.rs:739–766` 和 `engine/background.rs:292–316` 都把初始模式、epoch、绑定、pending 传入 `begin_run_with_reports`，在 `active.insert` 及发布启动事件**之前**完成 `live` 初始化 | 订阅者在启动事件后第一次查询仍看到占位 Build/0；只修主轮漏掉后台轮 |
| 提交旧草稿 | 已有会话在客户端提交时冻结期望模式；服务端比较请求 `env.work_mode` 与 DB 实际模式。冲突时取消本次发送、重载状态、留稿，由用户重新提交 | 手动切换尚未成功，或另一个终端先批准时，把旧 Plan 追问转成 Build 工作 |
| 模式更新与重连 | 在同一 session、同一活跃 generation 内拒绝较小 epoch。相等且模式相同允许处理 pending 的提交/撤销；相等但模式冲突或两个不同请求竞争时核对当前 DB，不依到达顺序、不按 ID 字典序 | 无条件 `>=` 覆盖新状态，或一律 `>` 导致同 epoch 的审批变化不可见 |

这里的 generation 用于本地开轮、live 快照和异步回执；`WorkModeUpdated` 现有字段不含 generation，按会话、epoch 和请求身份核对。`src/daemon/coordinator.rs:734–778` 更新 live 和发布事件都要遵守同一规则。`src/app/update/chat/daemon.rs:1551–1558` 现在 pending 为空就收起任意 Build 面板，修订后只关闭失效的正式请求或不再适用的面板，不能因一次无变化刷新关闭手动打开的讨论/重审面板。

## 4. 目标交互

### 4.1 面板与键鼠

Plan 下的输入（按事件分派）  
  ├─> 普通发送 -> 本轮保持 Plan -> 按提案类型处理待审状态  
  ├─> `/build [note]` 或 `Shift+Tab` -> 打开面板，选中 Stay  
  └─> `request_build` -> 提交版本 -> 新版本才提示审批

面板内的动作（互斥）  
  ├─> Stay / Esc / Shift+Tab -> 收起，保留草稿  
  ├─> Switch to Build only -> 只切模式，不开轮  
  ├─> 执行 -> 校验通过 -> 切 Build -> 一条实施消息  
  └─> 压缩执行 -> 留在 Plan 压缩 -> 复核通过 -> 切换并发送

| 事件 | 决策 | 约束 |
| --- | --- | --- |
| Build 下 `Shift+Tab`、`/plan [task]` | 沿用忙态检查，进入 Plan | 前者留稿，后者可发首轮；不回到 Build |
| Plan 下直接发送 `按方案执行`、`approve and build`、模板、附件或普通文本 | 作为 Plan 请求，不弹执行确认、不批准 | 允许模型按计划工作流提出新版本；`request_build` 只能请求审批 |
| `/build`、`/build 先做第一步`、带草稿按 `Shift+Tab` | 提交命令时仅剥离一次真实命令头；多行附言留在编辑器 | 手动打开与模型弹窗一样，都在确认执行时取当前草稿；不取上一轮已发消息 |
| 面板刚打开按 Enter | 执行 `Stay in plan`，只收起 | 消费该键，不穿透发送；再按 Enter 才是普通发送 |
| 面板已开按 `Shift+Tab`、Esc | 即使选中执行也只收起 | 与 Stay 共享收起逻辑，记录当前 `dismissed_build_review_id` |
| 方向键后 Enter / 点击有效选项 | 确认该动作一次 | 普通 `Tab` 消费但不确认；悬停不改选择；实际滚动后撤销执行选择；点空白不确认 |
| 真空 Plan | 只有 `Switch to Build only` 和 Stay | 仍默认 Stay；只切换时保留草稿，不制造用户消息或卡片 |
| 需要重审 | 仅 Stay 和只切换，标题 `Plan needs review` | 显示 `The plan documents changed. Submit them for review again.`；不是 Empty Plan |

**布局策略**：保留现有选项顺序、40% 排序与英文预览，使用 `kind == StayInPlan` 定位默认项，窗口跟随选中项；不得写死第 3 项。对两项/四项、低可见高度都必须看得见当前选择。绘制在 `src/ui/main_content/lx/slash.rs:748–758,863–865`，文案集中 `src/ui/text/work_mode.rs`。无新弹窗或动画。危险操作的授权来源是选择，不是鼠标路过或焦点变化。

```rust
// 拟议：四种构造路径共用“追加 Stay 并把它设为键盘锚点”。
// 已先放好允许的动作，stay_option 是 StayInPlan 类型的现有选项。
let stay_index = options.len();
options.push(stay_option);
let window = PanelWindow::new(stay_index);
```

`PanelWindow::new` 同步设置 `active`、`anchor` 且清 `viewport`。`src/app/state/lx/slash.rs:33–86,976–1034` 的普通滚轮允许把选中项滚出视口；Build 面板必须防止对屏幕外的执行项按 Enter。拟议仅对该面板在滚轮真正移动时撤销之前的执行选择，恢复 Stay 并允许查看其他行；下一次方向键重建锚点，鼠标点击以实际命中项为准。默认项和键盘导航必须可见；滚动浏览中未重新选项的 Enter 最多收起。`is_empty_plan()` 现在靠「无 request 且无上下文动作」推断，重审面板必须有独立原因，不能冒充空白。

#### 4.1.1 草稿的来源、提示和消费时点

**统一规则：确认执行时读当前输入框一次。** 自动弹出的正式审批、用户主动重开、上下文执行都一样。保留正在写的讨论作为附言是 Q10 的明确选择。以下是同一个草稿在不同动作下的实际结果：

| 入口 / 确认时编辑器内容 | 选择 | 用户正文与草稿 |
| --- | --- | --- |
| 自动弹窗前已写 `先别改 API` | Approve | 面板显示 `Your draft will be sent with the plan.`；实施消息正文为 `先别改 API`，只消费一次 |
| 手动提交 `/build 先测 A`，在面板打开后改成 `只测 B` | Compact and build | 只冻结 `只测 B`。压缩期间再输入 `再问 C`，执行消息仍是 `只测 B`，编辑器保留 `再问 C` |
| `/build /build 是命令名` | Approve | 只剥第一层，附言保留 `/build 是命令名`；确认阶段不再运行斜杠解析器 |
| 只有空白 | 任一执行项 | 沿用现有 trim，无 `Additional user instructions:`，展示默认短句 |
| 任意多行草稿 | Stay、Esc、再次 `Shift+Tab`、只切换 | 不发消息、草稿和芯片保留；此前真实命令头已经被消费，不补回 |

`src/app/state/lx/slash.rs:345–346`、`src/app/update/chat/slash.rs:792–834` 先回显 `/build `；**采纳命令候选的 Enter/Tab 与批准是不同事件**。只有在提交命令时，`src/app/state/lx/slash/parse.rs:113–132` 按首行首词解析并由 `apply_build_command_with_note` 装入附言。`src/app/update/chat/work_mode.rs:331–338` 目前又解析一遍，需改为读取编辑器中的已处理正文。普通 `Shift+Tab` 与自动弹窗不把草稿再当命令执行。

提示从当前编辑器实时派生，不复制一份可过期的附言到 `BuildReviewPanel`。窄屏先保留可见选择、短版本与有稿提示 `Includes draft`，再显示标题、路径和描述；`Switch to Build only` 明示 `Keeps your draft. No message will be sent.`。若编辑器内容在选中执行项后又发生变化，恢复 Stay，防止按发送键时批准未查看的改稿。草稿冻结遵循既有文本交接语义，不新增独立附件上传或再次触发 `@` 解析。

`src/app/update/pane.rs:114,328–423` 的已有优先级继续生效：先清有效选区、先处理已接管输入的提及/粘贴等面板，再处理 Build 面板。鼠标使用 `src/event/mouse/press/lx.rs:292–311` 的 `slash_item_at` 和容器拦截；上下文、页脚、滚动条和空白都不是批准动作。其他 slash 菜单保留 hover 改高亮与 Tab 采纳规则。

### 4.2 讨论与提审：以请求正文为准

`src/chat/work_mode.rs:90–169` 已有 `ReviewBody::{Documents, Proposal}`，文件版按路径排序，版本输入包括规范化路径、内容摘要和字节数。`src/event/chat/work_mode.rs:875–899` 允许使用已绑定列表，也允许 `request_build(files=...)`。所以不能用 `plan_bound_docs.is_empty()` 代替 `req.body` 判断。

| 起点 | 输入或事件 | 待审、提示与下一步 |
| --- | --- | --- |
| 未提审、有讨论或仅绑定文件 | 普通消息 | 保留 Plan；显式 `/build` 可按当前讨论执行，未提审文件沿用 `unsubmitted` 提示 |
| 任意待审 | Stay / Esc / 发送校验未过 | 不撤单；无新的普通消息，不注入 `plan_review_superseded` |
| `Documents` v1 | 问「这份 MD 为什么要迁移？」或发任何文字 | 仍 pending v1、收起且不重弹；不发 `RequestChanges`，不清绑定，不把问题带进执行附言 |
| `Documents` v1 | 聊天提出修改但文件还没写 | 仍只可批 v1。面板列标题、文件、短版本和 `Approval covers these documents and your note.`；要实施讨论中的更改，先更新文件并重审，或明确写入此次附言 |
| `Documents` v1 | 模型对相同文件版本再次 `request_build` | 返回已存在的待审 ID 和版本；不插第二条、不重弹、不重置光标；已有标题为准 |
| `Documents` v1 | 确认文件变化、缺失、空白、越界，或新增绑定 | 不允许原批准；仅将匹配的旧版本标记 stale，进入需重审 |
| `Documents` v1 | 工作区未就绪、权限错误、临时 IO 或 DB 故障 | 不能核实时拒绝执行并允许重试，保留原单；不得把 `verify_bound_documents(...).ok()` 的空结果一律解释成文件变化 |
| 需重审 | 新 `request_build` 验证了当前文件集合 | 用新请求替代旧版，显示新审批，默认 Stay；不能用文字提案悄悄替代失效文件 |
| `Proposal` | 通过校验的普通追问 | 复用现有 `RequestChanges { feedback: "" }` 与 `plan_review_superseded`；原裁决不可重放。此后允许按当前讨论显式执行 |
| 任意状态 | 另一终端已合法切到新 epoch | 跟随权威状态，撤回过期操作，不在新模式下偷偷重发旧 Plan 草稿 |

拟议普通发送分支，位置 `src/app/update/chat/mod.rs:498–534`，**放在现有发送校验之后**：

```rust
// 保留原有 record_history、预装附件、非空、Plan 和来源约束。
match &req.body {
    ReviewBody::Documents { .. } => { /* 保留 pending，不生成否决或批准 */ }
    ReviewBody::Proposal { .. } => { /* 现有撤单 + 系统修订提示 */ }
}
// 两支都继续走原始 BeginChatTurn，不提前返回，用户正文不包 XML。
```

`record_history` 不是授权标志。直接提交、队列出队、`/plan task`、Daemon 重提交均不得推断授权；合成回报、轮内 steer 既不批准也不撤单，压缩回调只能完成之前冻结的确认。排队时只保存输入，真正出队且通过普通发送检查时才分流。有效普通发送的界线沿用当前「本地校验通过、准备入队」，不是等待供应商首个 token。Daemon 预装附件不得重复撤单。

**提案选择规则**：`handle_request_build` 当前优先取非空 `bound_docs`，否则取 `args.files`，都为空才取 `args.proposal`。版本以实际核验的集合为准，不能用工具调用里的原始 `files` 给另一组文件贴版本。拟议维持这一优先级：显式提交的文件列表与已有绑定范围冲突时返回可纠正的英文错误，要求通过 `enter_plan` 更新绑定；同一规范化集合仅顺序不同视作相同。文件和文字同时给出时，审批面板、提交结果、工具卡均表明审批对象是文件，文字不是另一个审批依据。`src/chat/agent_loop/mod.rs:1494–1519` 和 `streaming_step.rs:1105` 两条装配路径需共同核对，避免工具卡显示被忽略的提案或路径。

### 4.3 防止同版重弹、失效绕过与并发误批

**同版复用**：`src/db/work_mode.rs:236–280` 当前先作废本会话全部 pending 再插入新行；对同一 session、epoch、文档型和完整 `content_version`，在同一写事务中先查 pending，再决定复用还是替换。复用只返回旧 ID、标题与版本，不调用 `open_build_review_panel`；`src/chat/agent_loop/mod.rs:1503–1519` 与 `streaming_step.rs:1105` 仍以已提交结果结束提审轮。`src/daemon/coordinator/engine.rs:1222–1245` 按请求 ID 变化决定是否广播。主动 `/build` 可随时重开；被动重复 `WorkModeUpdated` 和 live 投影尊重已收起 ID，不能重开同单或重置正在看的选择。新版本使旧面板失效，重置为 Stay。

**版本复核**：复用 `verify_bound_documents`（`src/chat/work_mode.rs:464–502`）及 `verify_pending_review_for_approval`（`src/event/chat/work_mode.rs:475–564`）。显示只取前 8 位，判定使用完整值。确认时重新核对 `session_id / epoch / request_id / content_version` 和当前根目录下的文件；压缩路径在压缩前及完成后都核验。只读讨论不每轮读文件，不在 `app/`、`ui/` 做 IO。没有文件监听器，外部修改最迟在批准复核时发现；内容改回原样且从未被判失效时，按内容版本视作原版。一旦记录已 stale，改回原样也必须重新提审。

**重审不可降级**：当前 `verify_pending_review_for_approval` 校验失败会清 pending，而 `open_build_panel_for_plan` 只看 pending、消息、绑定；这会重新暴露 `BuildFromPlanContext`。新设计区分三种「没有可批请求」：真正空白、可执行的未提审讨论、曾提审文档现需重审。后者不显示直接执行和压缩执行。只切换不派发工具或交接。

**第二版判定依据**：增加 `agent_session.plan_doc_review_started`（下表简称 `D`）。表示当前这段 Plan 是否已经正式提交过文档，不表示是否已批准。`D=1` 与 `pending` 同时存在是正常状态；不能把这一位直接当作 `needs_review`。当前有效单必须属于同一 `session_id`、当前 epoch，且 DB 状态为 pending。优先级自上而下：

| 模式与快照 | 视图 | 允许的动作 | 处理原则 |
| --- | --- | --- | --- |
| 非 Plan / 会话已切走 | 不再打开 | 无 | 丢弃旧回执；以权威状态为准 |
| 读库失败、损坏、出现多张互斥 pending、`D` 与当前类型矛盾 | 载入失败 | 重试读取或取消 | 不把读失败当无审批；不授权，提示落原窗格 |
| Plan，`D=1`，有效 Documents | 正式审批 | 批准、压缩批准、只切换、Stay | 确认时复核文件；有单不代表内容仍有效 |
| Plan，`D=1`，无有效单 | 需要重审 | 只切换、Stay | 不允许 `Proposal` 或上下文执行；提交新的 Documents 才恢复 |
| Plan，`D=0`，有效 Proposal | 正式审批 | 批准、压缩批准、只切换、Stay | 有效普通追问使该单失效 |
| Plan，`D=0`，无单，有消息或绑定 | 讨论上下文 | 两种上下文执行、只切换、Stay | 明示绑定文件尚未提审 |
| Plan，`D=0`，无单、无消息和绑定 | 空白 | 只切换、Stay | 仅有编辑器草稿不算已讨论；未创建会话时只切本地模式 |

**为什么不能从旧单推断**：`src/db/chat/rewind.rs:783–791` 将 pending 标 stale、删除切换记录但没有同时删除审批历史。假设会话 A 已经结束过一次文档 Plan，后来进入纯讨论 Plan，再撤销一段包含切换记录的历史。第一版 `MAX(epoch)` 可能回退到错误的 Plan 段甚至 0，把以前的 stale 永久套到新讨论。相反，仅查当前 epoch 又会在追加绑定时漏掉已经失效的文档。第二版运行时不扫历史推断资格，旧数据仅在迁移时初始化一次。

#### 4.3.1 从打开到确认的责任边界

1. 已有会话手动打开时由 `app` 发读取效应，`event` 经持久化服务取 `SessionWorkModeState`（新增字段与 pending 同一读取快照）。无 ID 的空 Plan 直接显示两项。`src/app/effects.rs:287–306` 邻近定义意图，沿用 `src/event/chat/mod.rs` 的 work-mode 泵；不在渲染路径读库，不为 `D` 新增每帧查询。
2. 发起者保存本次打开标识、pane、session 与期望 epoch。等待期间 Esc / 再按 `Shift+Tab` 使标识失效；Enter 不落到旧面板或普通发送。换会话、新提案、后一次打开都能使前一次回执过期。读到更高 epoch 先同步并取消旧选择；相同 epoch 也要比较 request ID。主动打开才可清掉该单的已收起标识。
3. 面板确认只产生**类型化意图**。实际动作依据 `BuildReviewOptionKind`，不靠索引、标题、草稿或 `is_empty_plan()` 猜测。正式批准带请求 ID、完整版本、epoch 和幂等 ID；上下文执行带预期无 pending、epoch、绑定快照；只切换带开面板时的请求 ID（可空）与 epoch。提交后到回执前，重复确认不能产生第二个操作。
4. `src/db/work_mode.rs:282–291` 的整会话失效更新不适合异步校验失败。按 `session_id + request_id + epoch + content_version + pending` 条件失效；若影响 0 行，重读最新状态，不能清掉别人刚提的 v2。只关闭对应旧面板，保留新请求及绑定。`D` 始终保持置位，`request_build(files=...)` 无绑定也纳入保护。
5. `src/app/update/chat/work_mode.rs:477–562` 的即时上下文执行不再乐观改 Build；与 `src/event/chat/work_mode.rs:354–455` 压缩后执行共享最终检查。正式审批仍用 `approve_build_review`。只切换允许 `D=1`，但必须校验打开时的模式、epoch 和 pending 身份，不能隐式丢弃期间出现的另一张新单。

```sql
-- 拟议：上下文执行在现有写事务内的必要前置条件，不独立提交。
SELECT 1 FROM agent_session AS s
 WHERE s.external_id = :sid AND s.work_mode = 'plan'
   AND s.work_mode_epoch = :epoch AND s.plan_doc_review_started = 0
   AND NOT EXISTS (
     SELECT 1 FROM agent_build_review AS r
      WHERE r.session_id = s.external_id AND r.status = 'pending'
   );
```

同一事务内还要核对绑定与目标、推进 epoch、写切换记录、清绑定与 `D`；不能先查库再另开事务无条件 `set_session_work_mode`。无结果返回 `Stale`，错误传播 `Result`，仅本次提交成功返回 `Switched(snapshot)` 并允许派发。`src/event/chat/work_mode.rs:25–105` 的 `bool` 表示是否处理事件：无 DB 返回 false，**写失败经回滚也返回 true**。它既不是落库成功标志，也不能用“窗格最终为 Build”替代本次提交成功，否则竞态失败方也可能发送第二轮。

### 4.4 失败、重试与草稿

| 阶段 | 失败时的可见结果 |
| --- | --- |
| 模型/附件/输入校验不通过 | 不动待审单、绑定和草稿。无批准、无实施消息 |
| 忙、队列非空、同会话写者未结束 | `is_session_busy_for_build` 在所有离开动作确认前检查，包括当前单独的 `ApproveAndBuild` 分支；留在 Plan，提示在该 lx 窗格。Stay 始终可用 |
| 提案过期、文件无效、压缩失败/取消 | 不切换，不发实施消息。旧附言只在仍是原会话且输入为空时恢复，不能覆盖压缩期间的新草稿 |
| 迟到回执、连按、另一端批准 | 对齐权威模式；`approve_build_review` 的 `operation_id` 去重及请求状态校验仍生效；只允许一次成功切换和一次派发 |
| DB 已提交 Build，但实施轮未成功派发 | 如实提示已切换但未开始；不假装仍为 Plan、不自动重试、不留交接 XML 在输入框、不提前绘制用户消息。保留可恢复的真实附言 |

以上保证的是应用内同一裁决的单次派发。文件复核与外部编辑器没有共同事务，批准后外部仍可能改文件；DB 批准与网络请求也不是原子事务。本期不增加文件锁、永久重试队列或自动恢复执行。

#### 4.4.1 冻结附言与压缩回执

| 时点 | 必须持有 | 处理 |
| --- | --- | --- |
| 确认 | 当前输入及修订号、所属 pane/session、模式版本、申请身份 | 先完成忙态检查；冻结当前附言。不把 `Stay` 和只切换放入附言消费路径 |
| 压缩启动 | 上述信息和新 `compact_operation_id` | 只有确认压缩实际启动，且输入仍是原版本时才消费旧稿；前置校验失败不清稿 |
| 压缩回执 | 匹配的 `PendingBuildAfterCompact`，区分 `Reviewed` / `DirectPlanContext` | 只消费匹配项一次；成功或现有可继续的空压缩结果才复核；失败/取消停在 Plan。回调不重新读取编辑器生成附言 |
| 写库与发送 | 明确的本次批准/切换成功结果 | 先提交再派发。`try_send_synthetic` 的返回值不能独自证明写入成功，按本轮 `BeginChatTurn`、generation 及提交回执判断 |
| 还原输入 | 原会话、消费草稿后的编辑器修订号、当前编辑器是否已有新内容 | 新稿优先；仅无后续编辑才恢复原附言。消费动作自身可能改变修订号，需要保存**消费后的基准**，避免永远匹配不上。不得复活用户主动清空的稿或保留临时交接信封 |

### 4.5 新字段、旧库与版本管理

`src/db/mod.rs:48` 当前 `SCHEMA_VERSION = 59`；`src/db/migration.rs:384–386` 最后分支是 v59。下文以 **v60 候选**说明，实施前及合并前再次核对；若被占用则整体顺延。`src/db/migration/schema/recent.rs:634–662` 中 v55 是旧建表定义，不回写历史版本。

```sql
-- 拟议：仅在新迁移事务里、column_exists 判定缺列后执行。
ALTER TABLE agent_session ADD COLUMN plan_doc_review_started
  INTEGER NOT NULL DEFAULT 0 CHECK (plan_doc_review_started IN (0, 1));
```

沿用 `src/db/migration/v59_context_feedback.rs:10–25` 的增量迁移方式，建列、初始化、检查外键、推进本次 `user_version`、提交在同一写事务。已有同名列先核对约束与取值，不接受同名不同义；高于本二进制支持的库沿用 `UnsupportedSchema`。不重建表、不关闭外键，不改 `agent_message`、`agent_message_part`、现有 review body 或模型信封。

**初始化策略（仅一次）**：

| 旧库快照 | 初值与依据 |
| --- | --- |
| Build、新会话、仅绑定未正式提交且无文档审批历史 | `0` |
| Plan 有同 epoch 的文档 pending，包括 `files` 提交 | `1`；保留原 ID 和完整版本，批准时重新核验 |
| Plan 有同 epoch 的纯文字 pending | `0`，按既有可见提案迁移；若多单并存或类型损坏则阻止批准并报告异常 |
| Plan 无单，能确定本段有文档被作废或退回 | `1`，不把 `rejected` 一律当作从未提审；旧版本普通追问也可能写 rejected |
| Plan 无单，文档记录均早于最近一次可证实的进入 Plan | `0`，不污染新段 |
| 首轮无切换记录、旧撤销删除边界，存在无法归段的文档历史 | 保守置 `1`，提示重新提审；无任何文档历史则 `0`。这是旧库一次性兼容限制，不是新会话的常规条件 |

迁移在 **DB 副本/临时 fixture** 验证空库、完整 v59、有数据的旧版、重复启动、已有列、故障回滚、行数与完整性。`user_version` 只在成功时改变。发布时旧客户端和旧 Daemon 不能继续按旧写入逻辑操作新库，先停旧进程并保留升级前可恢复副本。功能回退优先使用支持新 schema 的修复版；若必须降级旧二进制，只能在明确同意后恢复匹配旧版本的备份，并说明备份后的新数据不会自动合并。不得手工降低版本号欺骗旧程序。

### 4.6 会话字段的写入清单

| 事件 | `D` / 同事务状态 | 回执和缓存处理 |
| --- | --- | --- |
| 新建、真正的 Build 转 Plan | `0`；同一 Plan 内重复 `enter_plan` 不清位 | 返回真实 epoch，不因重复进入遗失审批资格 |
| 首次创建文档待审、换版本、同版重提 | 插入成功同事务置 `1`；同版复用不重置；失败整个事务回滚 | 只有新 ID 打开新面板 |
| 提交 `Proposal` | 要求 `D=0`；`D=1` 且没有可核验文件时拒绝，保留旧状态 | 不能把“文字替换文档”作为绕过重审的路径 |
| 讨论文档、Stay、只编辑草稿、压缩中 | 不变 | 同一请求保留；仅显式选择进入执行路径 |
| 追加绑定、发现版本变化、文档待审失效 | 保持 `D=1`；只绑定未提审仍 `0` | 失效后回读资格，不从 `pending=None` 推断可按讨论执行 |
| 手动 `/cd` 或工具切目录 | 真实目录变化且为 Plan 时，在目录事务内失效旧单、清相对绑定、推进 epoch 一次，**保留原 D** | 同步所有绑定窗格和 Daemon。旧目录相对路径不得在新根下继续生效；相同路径不变 |
| 正式批准、上下文执行、只切换 | 成功写入 Build 时同事务清为 `0`；清绑定、推进 epoch、处理旧单 | 只切换不派发；执行必须由成功提交方派发 |
| `/rewind` 仅恢复文件 | 保持模式和 `D` | 文件是否仍可批由正式复核决定 |
| 截断对话但仍在同一段 Plan | 保持 `D`，失效原请求，清过期绑定并同步新 epoch | 不复活被撤销的批准、不重放合成交接 |
| 跨模式边界撤销，回到过去的 Plan | 在删除切换记录**前**取目标段进入和退出 epoch，检查该段文档审批记录。目标段曾提审则 `1`，纯讨论段为 `0`；缺少边界且有不可归段文档时保守 `1` | 不借用撤销前最新段的 `D`。目标为 Build 则清 `0`；删空后按新会话处理 |
| `/fork` | 沿用 `src/db/chat/fork.rs:286–322`：新会话按边界继承模式，但不复制审批与绑定，字段初值 `0` | 不修改源会话，不继承旧单 ID 或代替旧单批准 |

**切目录实现落点**：`src/db/cwd_switch.rs:189–197` 现在只将 pending 置 stale；`src/event/chat/cwd_switch.rs:463–471` 的工具分支又单独清绑定，手动分支 `:624–665` 只更新 cwd。把失效与递增收回同一 DB 事务，删掉重复递增路径。工具回执 `src/chat/agent_loop/cwd_switch.rs:88,263` 还要刷新轮内 `ModelContext` 的绑定与 epoch，防止同一轮后续工具继续用旧目录文档权限。不得仅清 UI。

**撤销实现落点**：`src/db/chat/rewind.rs:740–795,871–897` 在删前用目标 `sequence` 划分段，取严格小于目标的最后一次切入 Plan 为下界，目标处及之后首次离开该段的切换 epoch 为排他上界；不得把之后全新 Plan 的单计入。审批表只有 epoch 没有消息 sequence，因此无法区分同一段内精确哪条消息先于提审，同段只保留重审要求、不恢复 pending。`src/event/chat/rewind.rs:593–676` 非删空路径需在重载后重新读取 `session_work_mode`，同步同会话窗格和 Daemon，清除不再适用的确认及压缩回调。恢复模式属于历史操作，**不等于用户在当前 Plan 批准执行**。

## 5. Plan 下是否需要 `resume_agent`

**结论：本期不开放。** 查阅旧报告不需要唤醒实例；缺证据时允许按配置派新的只读 `explorer`。保留已有 Build 模式的子代理能力。

| 层 | 代码事实 | 设计决定 |
| --- | --- | --- |
| 工具集 | `src/chat/agent/mod.rs:81–210` 主工具集含 `send_input` / `resume_agent`，Explorer 仅有五个内置只读工具。`src/chat/tools/schema.rs:497–543` 有过滤函数，但 `src/event/chat/stream_start.rs:498–500` 为缓存稳定保留声明 | 不把工具名出现在请求中误当成可执行，也不每次切模式就重建整个 schema |
| 配置和执行 | `src/config/plan_mode.rs:45–83,189–204` 硬禁续用；`src/chat/agent_loop/admission.rs:157–174,240–262` 拦截续用，`spawn_agent` 必须配置允许且角色为 Explorer | 测试配置拒绝与运行时拒绝；拒绝必须发生在宿主恢复、领队列之前 |
| 恢复 | `src/event/chat/subagent/runner.rs:608–731` 恢复后尝试 `schedule_next_queued_input`；`src/chat/agent/exec/subagent/mod.rs:631–679` 调 `claim_and_launch` | 恢复可能立即启动旧任务；仅开 resume 不能保证「只看报告」，关闭 send_input 时也不能可靠提交新问题 |
| 子轮 | `src/event/chat/subagent/context.rs:654–680` 构造子上下文，`src/chat/agent_loop/context.rs:120` 默认 Build。角色工具面、沙箱继承不等于继承父级 Plan | 不直接唤起既有可写角色。若以后单独立项，需在 TUI/exec 同验归属、实际角色、实时父级限制与旧队列隔离 |
| 引导冲突 | `src/chat/prompt.rs:138–159` 有通用续用指引，`src/event/chat/subagent/snapshot.rs:303–323,402–408` 对活动实例、结束实例和角色分别鼓励发消息、恢复或按角色派发 | 通用规则限定适用模式；Plan 下实例和角色引用都不能推荐不可用动作或 `wait_agent`。保留角色事实和报告，不把规格当成本轮授权 |

**拟议提示内容**（放在 `src/chat/work_mode.rs:605–617` 的动态 Plan 规则中；不在 transport 重复拼装）：

```text
User messages do not authorize Build. Plan the work even when asked to execute it.
Only the host can switch modes after an explicit selection in the Build panel.
Discuss submitted documents without resubmitting an unchanged version.
After revising the documents, request a new review when the plan is ready.
Do not resume or send input to existing subagents in Plan mode.
Use available reports to answer questions about earlier work.
```

仅当 `spawn_agent` 可用时追加 `For new research, spawn only a read-only explorer.`。关闭时不推荐派发或 `list_agents`。普通开轮 `src/event/chat/stream_start.rs:262`、steer `src/event/chat/steer.rs:722`、无头 `src/chat/agent/exec/mod.rs:157,219,329` 要给 `subagent_reference_blocks` 一致的模式和配置判断；exec 当前先组引用后读模式，调整顺序复用同一份快照。不要向历史用户文本塞修订说明。

### 5.1 哪些提示必须一起改

| 来源 | 改法 | 验收 |
| --- | --- | --- |
| `src/chat/prompt.rs:82,138–159` | 将续用规则限定为 Build 且工具可用，计划工作流注明仅面向具备对应交互工具的宿主，Plan 内绑文档改用 `bind_plan_docs(files=[...])`。`PROMPT_VERSION` 经 `lx-35` 递增至 `lx-36` | 不改身份名；动态模式不进入固定前缀。系统提示 12 KiB、含环境 16 KiB、单段 2000 UTF-16 码元限制继续通过 |
| `src/chat/work_mode.rs:628–737` | **替换**现有无条件“收敛后立即提审”文字，区分首次就绪、原版讨论、修订后重审，并统一引导 Plan 内通过 `bind_plan_docs(files=[...])` 绑定文档 | 模型可回答针对旧版的问题，不必为结束每次讨论调用 `request_build` |
| `src/chat/tools/schema.rs:110–125` | `request_build` 描述说明不重复提交未变化文档；`enter_plan` 限定 Build 模式切入，`bind_plan_docs` 承担 Plan 内追加绑定（卡片标题 `◆ Bind plan docs`） | 生产 `stream_start.rs` 保持会话级 `tools` 数组恒定以保 Prompt Cache，模式与路径限制由运行期 `admission` 硬拦截 |
| 交互主轮、steer、角色引用 | 模式判断以本轮有效快照为准，`instance_reference_block` 和 `role_reference_block` 都受约束；工具清单可作事实说明，`guidance` 不推荐已禁用动作 | 活动/已结束、Explorer/可写角色、允许/禁用派发分别验证，不能简单断言字符串里绝不出现工具名 |
| 无头 `ExecMain` | `src/chat/agent/mod.rs:135–157` 未注册 `ask`、`ask_async`、`enter_plan`、`request_build`。`exec/mod.rs:242–259` 的 `runtime_summary` 需合入裁剪后的 Plan 限制，保留既有委派与已知代理信息 | 只复用权限、文档与调查约束，不要求打开审批面板，不虚构可用的交互工具。需要批准时以文字说明应回交互会话处理，不能自行改变模式 |

### 5.2 详情页也不得恢复旧工作

`check_plan_mode_admission` 是模型工具入口。用户在 Agents 详情页按 Enter 不经这里：`src/app/update/pane/task_page.rs:807–903` 对运行中实例发 `SteerSubagent`，其余发 `SendSubagentUserInput`，随后记历史并清稿。`src/event/chat/subagent/mod.rs:942–975` 经 `panel.rs` 分派；`snapshot.rs:490–510` 对非活跃实例会先 `runner::resume` 再 `runner::send_input`。因此仅测试模型禁令不够。

| 动作 | Plan 下结果 | 截止位置 |
| --- | --- | --- |
| 查看实例、已有报告、复制、停止 | 保留 | 不为读取信息创建新子轮 |
| 主聊天轮内 steer | 保留当前 Plan 限制，不改变审批 | 与 `SteerSubagent` 区分 |
| 详情页向运行中或终态实例发送，包括 Explorer、用户停止过的实例 | 一律拒绝，原编辑器留稿，显示 `Subagent follow-ups are disabled in Plan mode.` | `task_page.rs` 在记历史、清输入、发 effect 之前拦截 |
| 提交时是 Build，处理 effect 时已是 Plan 或换会话 | 不投递、不恢复、不自动延后到下次 Build | `subagent/panel.rs` 的两个分支共用父会话校验，核对归属及当前模式；可恢复时仅回填原实例空编辑器，不能覆盖新稿 |
| 子轮完成前未送达的 steer | Plan 下不因正常结束而续开新轮 | `src/event/chat/subagent/settle.rs:219–258` 走已有 `restore_steer_draft` 分支，不转成新的 `SendSubagentUserInput` |
| 详情 `/report` | 保留已有报告展示及基于既有记录的独立总结 | `src/app/update/chat/detail_report.rs:87–101,212–249` 的 `SendSubagentReport` 经 `src/event/chat/compact.rs:106–124,227` 走报告生成，不是恢复旧实例。不能粗暴封掉整个详情页 |

拒绝时不能插入子代理输入队列、预先恢复、领旧任务或给父会话发送虚假报告。用户切回 Build 后须重新主动提交。主聊天和详情的草稿各归原编辑器，提示按 lx 窗格显示。

## 6. 实施轮的用户消息和附卡片

### 6.1 当前为什么只剩卡片

`src/chat/work_mode.rs:767–871` 的两个生成器将正式审批或上下文指令及可选 `Additional user instructions:` 放在同一个 `<build_approved ...>` 中。`try_send_synthetic` 发一条 user 消息但不进输入历史。`src/app/state/lx/chat/steps.rs:517–522` 识别交接；`src/ui/main_content/lx/history/snapshot.rs:555–572` 命中后只画卡片并标记 `is_user = false`。现有 `history/build_approved.rs:113–124` 只取附言第一行作 `note:`，展开又显示包含附言的完整指令。原始内容仍在，问题主要发生在投影层。

| Before | After | Why |
| --- | --- | --- |
| 只有系统卡，附言只是 `note:` 首行 | 一条可复制用户正文，空一行，下挂 `◆ Build approved` | 先看本轮要求，再看审批依据 |
| 没有附言就没有可见用户动作 | `> Implement the plan.` | 明确是批准动作的显示名，不冒充上一轮问题 |
| 展开时重复附言 | 卡片只保留交接说明、标题、版本、路径或提案正文 | 附言只有一个阅读与复制位置 |
| 不作为用户消息置顶 | 正文可置顶，卡片仍按系统事件绘制 | 长执行过程中能找回当时的要求 |

**有附言，压缩后执行**（示意，颜色和缩进复用现有组件）：

    > 先实现缓存失效，再跑回归测试。                 [c]
      这次先不要改 API。

    ◆ Build approved · compacted · v:57be78a1 · 16:05
      ├─ plan -> build · Cache invalidation
      ├─ docs: docs/feature/cache/design.md, docs/feature/cache/task.md
      └─ Approved after compacting context. …

**无附言，按当前讨论执行**：

    > Implement the plan.                            [c]

    ◆ Build approved · 16:05
      └─ plan -> build

示意省略超长交接预览。无正式版本不制造 `v:`，非压缩不添加 `compacted`。`Switch to Build only`、取消和校验失败都没有这条消息。UI 固定文案英文，中文示例为用户原文。

### 6.2 数据与渲染边界

1. **原始消息不变**：保留 `ChatMessageView::text()`、`is_build_approved()` 和 `BuildApprovedPromptInfo.prompt_body` 的原义。回放 `src/chat/context/replay.rs:245–271` 仍给模型同一条完整消息；`src/app/state/prompt_history.rs:70–77,108–111`、`src/event/chat/subagent/snapshot.rs:169–177` 仍按合成消息处理。旧历史按同一规则实时展示，不重写 DB。
2. **一个展示来源**：在现有 `parse_build_approved_prompt` 旁统一拆出附言与去附言的交接正文，不让卡片、复制和 sticky 分别匹配文本。对无附言返回明确的「默认动作」而非改写 raw；默认短句的英文常量放 `src/ui/text/work_mode.rs`。复用常规用户正文的粘贴芯片处理。不要将整份 XML 交给普通 `self.steps(...)`。
3. **边界与旧数据**：现有解析器 `:703–708` 使用首个精确换行分隔符 `\n\nAdditional user instructions:\n`。只拆生成器认可的完整信封，保留多行、空行和芯片，沿用发送时已做的首尾 trim。文档与讨论路径能定位固定元数据尾部；内联 proposal 也可能含同样的标题。多个无法区分的候选遵循 §6.4 的降级规则。仅有一个同形分隔符恰在纯文本提案内部时旧格式本身不可无损区分，沿用既有解析含义并记录该限制；本期不改 wire、不靠 UI 解析产生授权。
4. **快照**：抽出 `snapshot.rs:999–1063,1162–1235` 已有用户排版与热区登记能力，传入投影正文。复用原消息 ID、真实文本 step 的槽位及缓存签名，和 `BUILD_APPROVED_SLOT_BLOCK` 区分。用户折叠、粘贴展开、卡片展开各用原来的 key。快照累加一次 `spacer()`，卡片在 `:797–844` 延续 `BlockPaint::SystemEvent`、`CardKind::BuildApproved` 和 `click_span()`；`usage_card_tail` 只追加一次。`MessageRows.is_user` 供置顶定位，用户底色、`[c]` 和 `UserAction` 热区仅覆盖 `BlockPaint::UserText`。
5. **交互**：`history/sticky.rs:171–188,220–247` 当前直接读 `text_parts`；改为取同一展示正文并复用 512 字符采样，避免每个滚轮帧复制整份提案。`history_hit.rs:483–526` 与 `src/app/update/chat/user_actions.rs:39–79` 的 `[c]`、菜单 Copy 都只取正文并展开粘贴芯片。框选仍只复制选中可见文字。卡片折叠时不吞掉用户正文；正文超过 5 行沿用现有折叠规则。
6. **撤销与历史操作**：`user_actions.rs:48–58`、`fork.rs:30–36,125–132`、`recap.rs:417` 保持合成交接的限制。`src/app/update/chat/rewind.rs:321–345,606–617,721–758` 的 `user_text` 可能被准备回执重新赋值；只在最终允许回填草稿时取真实附言，无附言则不回填，保留已有 `bound/unchanged/fills_draft` 判断。不得跳过该轮误撤上一轮，不能回填默认动作或内部 XML。`history/timeline.rs:178–183` 继续防止重复注入卡。

```rust
// 拟议快照顺序，方法名仅说明职责。一次构建，两个独立块。
let display = project_build_handoff(message);
self.user_text_block(display.note_or_default(), /* 原 ID、原文本槽、宽度和折叠态 */);
self.spacer(); // 仅前后均有可见行时
self.build_approved_card(display.handoff_without_note(), /* 原卡片槽 */);
self.usage_card_tail(source, message_index, message, &mut blocks);
```

### 6.3 不变量和审核标准

- 一次确认最多产生一次模式提交和一次实施请求；禁止把用户气泡再作为另一次 `try_send` 发出。
- `message.id`、`sequence`、原始交接 payload、回放、压缩上下文和 Hook 语义保持一致。**自动补出的** `Implement the plan.` 只用于展示、复制和置顶，不写入附言、输入历史或模型上下文；用户手写同一句按真实附言处理。
- 宽窄布局共用 `history::snapshot` 的实际行数和热区，系统事件沿用 `StepMark`、`SystemCard` 和 muted Markdown。正文/卡片之间恰好一空行，提示落在对应 lx 窗格。
- 详细复现场景、改动顺序、并发和回归矩阵见 [task.md](./task.md)。此文及配套任务单获批前，不执行实现阶段。

### 6.4 一条数据的四种读取方式

| 输入 | 消息正文 / 置顶 / Copy | 展开的卡片 | 撤销后可回填的内容 |
| --- | --- | --- | --- |
| 合法交接，有一段明确附言 | 附言；置顶取样，Copy 展开芯片 | 交接指令、方案或文件信息，去掉已展示的附言段 | 真实附言，保留芯片原标记 |
| 合法交接，无附言 | `Implement the plan.` | 原交接正文 | 无；不能把默认句当成用户输入 |
| 用户自己输入恰好是 `Implement the plan.` | 与默认动作视觉一致 | 不重复这段真实附言 | **有**。判断依据是附言来源，不能按字符串相等与否判定 |
| 文档或上下文交接，附言内又包含相同的小标题 | 使用已知格式边界后的完整附言，保留内部小标题 | 不重复已拆分部分 | 完整附言；先拆结构再做芯片展示 |
| 内联方案有多个无法确认的附言分隔符 | 默认动作 | 保留整个去外层标签的正文，不猜作者 | 无；不把方案段误回填成用户草稿 |
| 普通输入引用标签、无闭合的示例、仅含类似前缀 | 原普通消息语义；不能因含某个片段变为批准 | 不生成真实审批或额外卡片 | 依普通消息规则 |

模型与 DB 永远使用原始交接。投影只在 UI 和用户操作场景使用，**不要全局替换 `message.text()` 或 `text_parts()`**。`ChatMessageView::is_build_approved()` 目前依赖宽松首尾检查，展示侧需核对合法标签边界与已知开场语；消息内容即使恰好完全仿真信封，也只能影响显示，不能驱动状态机。格式不含可靠来源元数据，完整仿真和单处分隔符歧义是本期已知限制。

### 6.5 绘制、缓存与撤销的同一性

1. `src/ui/main_content/lx/history/paint.rs:674–676` 的 `draw_user_text` 只接受 `BlockSource::Step`，否则直接返回。正文借用真实首个 `PartKind::Text` 的 `step_index`，不能用 `BlockSource::BuildApproved` 绘制 `UserText`。多个文本 part 时仅合并到一次投影，确保其余 part 不重新输出原始信封。异常缺文本时不制造虚假 step。
2. `history/cache/signature.rs:117–242` 的列表指纹没有专门记录 `build_approved` 展开位。块级 `build_approved::block_signature` 已包含展开态，但列表若命中旧快照，块可能没有重算机会。在列表签名中纳入该消息的 `detail_is_expanded(id, "build_approved")`；保留 `:445–455` 真实 user step 对正文与芯片展开态的计算。不要为每帧签名拼接整条长文本，优先使用已有 ID 与槽位。**用同一 `PaneCache` 跨帧验证**，不能只测每次都新建缓存的截图。
3. `history/paint.rs:515–536` 的 `system_event_selected` 需为 `RewindTargetKind::Turn` 的 `BlockSource::BuildApproved` 比较相同 message ID。普通显示仍为上正文、下系统卡；进入撤销选择时两块共同表示本轮目标，不能让下方卡片看起来属于另一轮。卡片不是第二个撤销目标。
4. `src/app/update/chat/rewind.rs:403–409` 的特殊面板用于异步答案，Build 仍走普通轮次面板，保留原文件/对话操作。`on_prepared` 可用 DB 文本覆盖临时 `user_text`，因此最终 `on_succeeded` 再投影；不提前把 `user_text` 改成展示短句。`history/sticky.rs` 仍以整条 `MessageRows` 为定位单位，视口顶行在正文或附卡中都不重复钉这条消息；滑到后续助手内容才置顶。

## 7. 第二版冲突复审记录

严重度按可能导致的实际后果划分。下列「处理」代表已在方案中消除矛盾，**不代表源码已修复或测试已通过**。编号与任务单 §7 对应。

| ID | 严重度 | 旧规则 / 实现冲突与反例 | 本版处理、验收位置 |
| --- | --- | --- | --- |
| C01 | 高 | [旧交互排序](../lx-interaction-ordering/design.md) 允许白名单直批，与仅面板退出相反 | 删除整条特例，保留普通快速撤回；§3.1、R3 |
| C02 | 高 | [旧快捷键方案](../lx-ux-fold-plan-qa-polish/design.md) 允许双按确认，通用 Tab、hover、滚轮还能改变实际确认目标 | Build 面板单独消费输入，重置 Stay；§4.1、K1–K5 |
| C03 | 高 | [旧追问方案](../lx-ux-review-model-improvements/design.md) 统一撤单；文档讨论后丢失原版 | 只有 Proposal 有效追问撤单；§4.2、D1/D7 |
| C04 | 高 | 第一版历史 SQL 在撤销后把旧段 stale 当当前限制，只看新 epoch 又会漏拦 | 显式会话字段及迁移，分开普通读取与撤销恢复；§4.3–4.6、M1–M8 |
| C05 | 高 | 新会话写库后丢 epoch；Daemon 登记到补写之间可见默认快照 | 初始快照同源，先初始化后发布；§3.2、R1/S1–S4 |
| C06 | 高 | 正式即时批准缺忙态检查，上下文执行先切后验，错误处理布尔值被当成功 | 预检、事务复核、明确提交结果；§4.3.1、D6/D11/D12/S5 |
| C07 | 高 | 仅禁模型工具挡不住详情页自动恢复与未送达 steer 续开 | 三处拦截，保留浏览、停止和独立报告；§5.2、A1–A5 |
| C08 | 中 | 通用提示引导续用，交互 Plan 提示又要求无头 exec 使用缺失工具 | 按能力裁剪静态及动态提示；§5.1、A6–A8 |
| C09 | 中 | 自动弹窗未说明会发送草稿；命令头可能被解析两遍，压缩时可能拿错稿 | 当前草稿始终附带，界面明示、确认时冻结；§4.1.1、K6–K8 |
| C10 | 中 | [旧交接设计](../lx-session-flow-ask-steer-and-build-compact/design.md) 仅画卡；正文若用错来源会消失，列表缓存未覆盖附卡折叠 | 保留原交接、真实 step 加卡片、持久缓存回归；§6.2、§6.5、U11–U13 |
| C11 | 中 | 复制、sticky、撤销读取原文，附言分隔符也可能在计划内出现 | 明确原文、展示、复制、回填四种读取；§6.4、U7/U14–U16 |
| C12 | 高 | 切目录两条路径清理不一致，撤销回到旧段后模式可能只在 DB 更新 | 目录、绑定和模式同事务；撤销后重新同步；§4.6、S6–S8 |

**仍需实测**：现场切换的实际触发点、极窄终端面板的可见性、跨帧展开是否已被其他失效机制覆盖、并发时序和旧库样本。当前复审没有运行程序，也没有给任一实现用例标记通过。

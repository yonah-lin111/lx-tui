# 执行单：Plan 显式退出与 Build 交接显示

**第二版 · 已完成实现与自动化验证（待用户手动 TUI 体验验收与确认合并）。** 设计依据：[design.md](./design.md)。以下自动化检查已在独立 worktree（`feat/lx-plan-build-explicit-approval`）完成；T6.2 交互体验项待用户运行 `cargo run` 验收。

## 0. 审核门槛

- [x] 读取项目规范；核对历史方案中「输入识别直批」「二次 Shift+Tab 确认」及「追问撤单」的来源。
- [x] 通过 Context7、联网搜索、官方文档和 Codex 发布源码区分产品交互、权限继承和实际工具行为，参考链接见设计 §2。
- [x] 并行委派 3 个只读 Explore，覆盖发送切换、子代理、消息展示三条链路。结合 Codegraph 与 Codebase Memory 核对结构和调用者。后者的 `lx-tui` 索引存在 `metadata_changed` / `not_tracked`，`docs` 和部分工具目录未覆盖，关键判断以当前工作区源码为准。
- [x] 逐项确认：仅面板显式退出、默认 Stay、附言或默认短句＋卡片、单消息、关闭子代理续用、文档原版可以讨论后再批、失效须重审。
- [x] 第二轮 3 个只读 Explore 分别复查事务和快照、工具与提示、历史渲染；主审补查菜单、草稿来源、迁移版本及旧规范。冲突编号见 [设计 §7](./design.md#7-第二版冲突复审记录)。
- [x] 已确认 Q10–Q12：执行必带确认时的当前草稿；父会话 Plan 时详情追问也禁用；方案允许新增 `agent_session.plan_doc_review_started` 一列。此处确认的是设计边界。
- [x] **用户审核本目录两份文档，明确同意实施。此前不修改 Rust、测试、数据库或配置，不执行下面的开发步骤。**

审核时优先看设计 §4.1.1 的附言消费、§4.3–4.6 的重审与迁移、§5.2 的手动追问、§6.4 的显示边界。若审核意见有变，先同步用例和状态表。

### 实施依赖与停点

| 批次 | 先决条件 | 本批产物 | 阻止进入下一批的条件 |
| --- | --- | --- | --- |
| B1 基线 | 文档获批 | T1 的失败样本、T2 旧输入路径测试 | 无法区分面板确认、实际模式提交与单纯标签变化 |
| B2 模式权威 | B1 | 首轮 epoch、Daemon 初始化、T3.0 增量迁移 | 测试库升级不完整、失败后版本号前进、首次提审仍因旧 epoch 被拒 |
| B3 裁决与版本 | B2 | T2、T3.1–T3.4；正式批准与上下文执行共用提交边界 | 旧请求可实施、只切换会开轮、旧稿可以被重复派发 |
| B4 工具与显示 | B3 接口稳定 | T4 禁续用和提示，T5 单消息双块 | 任一人工或模型入口能续用、复制或撤销泄漏内部信封 |
| B5 验收 | B1–B4 | T6 精确检查、§7 场景结果与用户手测清单 | 关键路径未覆盖、未区分自动化结果与待手测项目 |

T1.1 先加测试，T1.2 与 T3.0 可以各自完成；同一测试同时覆盖两个编号时只保留一份实现。所有回归场景以真实事件/效应和持久状态断言为准，不要求逐行翻译伪代码。

## 1. 基线与复现（获批后首先执行）

### T1.1 四套最小复现，各自定位首次偏差

使用外部 `tests.rs` 或 `tests/<topic>.rs`，用现有 `ready_state`、临时测试 DB、模拟 host 和受控 Daemon 事件。禁止拿用户开发库或真实服务做回归。先记录旧行为，再改实现。用户尚不能确定现场是哪一种，四套都必须覆盖。

| ID | 操作 | 必须观察 | 判定 |
| --- | --- | --- | --- |
| R1 | 新空会话 `Shift+Tab`，输入「分析缓存策略」再 Enter；另测 `/plan 分析缓存策略` | 开轮前、建立会话后、首帧、首轮结束和重新加载的模式与 epoch | 全程 Plan；无新审批也不能默认 Build；首轮可成功 `request_build` |
| R2 | 已有会话切 Plan，发送两轮追问；从未弹过审批，再携带附件发送 | `BeginChatTurn`、实际 `ModelContext`、DB、live、状态栏 | 保持 Plan、绑定不丢；执行工具仍受限 |
| R3 | 构造 `Documents` 和 `Proposal` 两类 pending；分别 Stay / Esc 后输入旧白名单与普通文本 | 实际裁决、草稿、DB 状态、时间线 | 旧版白名单应能复现直批；改后两类都不批准，只有纯文本旧单失效 |
| R4 | 自动打开审批时按 Enter / Tab，连续 Shift+Tab；把鼠标留在执行行再按 Enter | `PanelWindow.active`、`ResolveBuildReview` 决策、`PersistWorkMode`、压缩效应 | 区分发送与面板吃键，默认不执行、不切换 |

- [ ] 对 R1/R2 分别覆盖 Native / Hybrid、本地 / Daemon；复用同一断言表。`src/app/update/chat/tests/work_mode.rs:64–83` 的 `plan_command_with_task_on_fresh_session_enters_plan_before_first_turn` 只测入队前，不能作为首轮完成证明。
- [ ] 记录 `session_id`、本地/远端 generation、`work_mode`、epoch、是否有 pending、决策种类。测试断言直接取值；如确需临时诊断只用 `tracing` 元数据，不写正文、附言、文件内容或请求体。
- [ ] 复现旧行为时分别标记：**实际提交 Build**、**仅 UI 标签改变**、**进了 Plan 但提审 epoch 不一致**。将红灯用例与具体失败点写回执行记录。无法复现的路径明确标记，不用推测代替结果。

### T1.2 修复已确认的首轮快照缺口，再用测试定位其他偏差

- [ ] 核对 `src/event/daemon.rs:335–391` 的 `StartTurnRequest.env.work_mode` 和 `src/daemon/coordinator/engine.rs:613–651` 既有 / 新会话分支。缺失来源窗格或绑定已变的提交必须终止；已有会话以 DB 权威状态判定，来自旧 Plan UI 的普通消息不能在已被别人切成 Build 的会话直接启动实施。
- [ ] `src/event/chat/stream_start.rs:451–477,627`：当前确实丢弃首次落库的 `ModeSnapshot`。在构造 `ModelContext`、创建待审单、发布 live 前应用 DB 已有 Plan 快照或 `set_session_work_mode` 返回值。只允许本次新建会话初始化，既有会话不重复推进 epoch、不回写覆盖其他端新状态。读写失败不得静默放行 Build。
- [ ] `src/daemon/coordinator.rs:379–424`、`src/daemon/coordinator/engine.rs:739–766`、`src/daemon/coordinator/engine/background.rs:292–316`：把真实快照随 live 初始化一起写入，再登记和对外发布。覆盖 `begin_run_with_reports` 的主轮、后台及测试调用者。禁止引入定时器、延时再切回或全局固定 Plan。
- [ ] `src/app/update/chat/daemon.rs:1513–1589`、`daemon/projection.rs:576–593`：旧 epoch 忽略，同 epoch 同模式允许同步 pending/绑定；同 epoch 模式冲突需要权威核对，不直接把 `>=` 改成 `>`。更高 epoch 的合法远端批准仍切换、只提示一次。

**完成条件**：R1–R4 有确定观察点；既要验证不经额外 `enter_plan` 的首轮提审，也要测先绑定后提审。对其他未出现失败的同步路径只保留针对性断言。后续 T2 不得以「R1 通过」为由遗漏可静态确认的直批路径。

## 2. 消除输入授权与误按

### T2.1 拆除直批，保留发送能力

- [ ] 将 `src/app/update/chat/tests/work_mode.rs:1144–1308` 的识别器表和直批正向测试改为真实输入行为测试。保留旧的命中样本：`批准并执行`、`按方案执行`、`approve and build`、`根据这两个md执行任务`、`根据design.md和task.md执行任务` 和原 `## Supplementary Requirements` 多行模板。追加 `Implement the plan.`、普通疑问、否定句、引用代码和附件场景。
- [ ] 删除 `src/app/update/chat/mod.rs:463–496` 白名单直批分支，删除 `src/app/update/chat/work_mode.rs:644–901` 的 `is_explicit_build_execution_command`、`normalize_phrase`、`compact_cjk_phrase`、`is_explicit_execution_sentence`、`is_whitelisted_execution_constraint`、`submit_direct_build_approval` 及其专用引用。先核对没有其他调用者，不移除被面板使用的 `ApproveAndBuildWithMessage`。
- [ ] 保留 `SendOrigin` 和 `direct_turn_candidate`，覆盖直接发送快速撤回、队列出队、`PlanCommand`、无附件 Daemon 二次分派、`DaemonPrebuilt`、`Synthetic`。不把任意来源或 `record_history` 本身当授权。
- [ ] 保留 `/build [note]` 命令解析优先级；普通文本中的 `/build`、代码片段、非首命令行不能触发审批。模型通过 `request_build` 只能提交提案并结束该轮。

核心断言示意（拟议，使用测试工程已有 fixture）：

```rust
assert_eq!(pane_mode(), WorkMode::Plan);
assert_eq!(approved_effects(), 0); // 含直接、附言、压缩、上下文执行四类
assert_eq!(switches_to_build(), 0);
assert_eq!(ordinary_turns(), 1);
assert_eq!(submitted_text(), original_draft);
```

`RequestChanges` 也是 `ResolveBuildReview`，不是批准；测试要匹配具体 `decision`，不能误写成「所有 Resolve 效应都为零」。

### T2.2 面板的输入与默认项

- [ ] `src/app/state/lx/work_mode.rs:127–257`：正式、讨论、空白、重审四种状态统一选 `StayInPlan`。保留现有执行项排序，阈值用原 `BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT`。测试未知、39%、40%、高占用和窄窗口，选中项须在视口内。
- [ ] `src/app/update/pane.rs:418–423,463–468`：面板内 `PrevStep` 与 Esc 走同一收起动作。记录当前请求 ID、保留正文与粘贴芯片，不调用批准分派；面板外仍走 `toggle_work_mode_shortcut`。
- [ ] `src/app/update/chat/slash.rs:118–147`：在共用 `apply_slash_confirm` 中针对 `BuildReview` 消费 `from_tab`，不确认、不穿透。其他 slash 面板的 Tab 不受影响。
- [ ] `src/app/update/pane/popups.rs:348–387`：Build 面板 hover 不调用 `set_active`；有效点击才选中并确认。越界、滚轮、空白点击不批准。实际滚动面板后把执行选择重置为 Stay，防止 Enter 确认不可见项。检查鼠标点击和键盘 Enter 只走一次 `apply_build_review_enter`。
- [ ] `src/app/update/chat/work_mode.rs:323–562`：执行类动作在消费草稿、关闭面板、开始压缩或乐观切模式前做会话、面板版本与 `is_session_busy_for_build` 复核；只切模式不发交接。不要让 `Stay` 因忙态无法关闭。
- [ ] `src/ui/main_content/lx/slash.rs:748–758`、`src/ui/text/work_mode.rs`：重审态标题、文件版本说明、底部按键提示与实际一致。保留 `Esc`、`Enter` 等项目统一符号，别显示 Tab 批准。
- [ ] 替换 `shift_tab_switches_modes_opens_qa_four_option_panel_and_confirms_active_item` 的旧二次确认断言。上下文执行、空 Plan、压缩的已有正例都要显式选择目标 `kind`，避免顺序变化导致假通过。

**完成条件**：键盘和鼠标分支均只能通过真实选择退出；面板弹出时多按一次 Enter 的最坏结果只是收起；草稿仍在。连续按键不会重复产生实施轮。

### T2.3 当前草稿始终随执行提交

- [ ] `src/app/state/lx/slash/parse.rs:113–132` 只在真正提交 `/build` 时消费命令头。区分命令面板采纳前缀、命令提交、审批确认三个事件。去掉 `src/app/update/chat/work_mode.rs:331–338` 确认时的第二次命令解析，避免把附言里的 `/build` 再次剥掉。
- [ ] `src/ui/main_content/lx/slash.rs:695–704,748–758` 由编辑器实时正文派生有稿提示，覆盖自动提审与手动打开；确认前改稿时重置 Stay；只切换时明确不发。测试普通文本、多行、空白、粘贴芯片。文字见设计 §4.1.1，不能仅靠颜色提示。
- [ ] 正式即时、正式压缩、讨论即时、讨论压缩共用取稿规则。确定 `operation_id` 时冻结一份当前稿和修订号。恢复时检查绑定与修订号；有新稿或用户主动清空时，不靠 `input.is_empty()` 盲目还原。保留新草稿优先级高于恢复旧附言。
- [ ] `src/event/chat/work_mode.rs:252–308,354–455,568–675` 核对提交前失败、压缩未启动、压缩失败、已切换却未开始、确认后回执迟到。断言每次正文取值、输入框剩余稿和模型消息数量，不能只检查 toast。

## 3. 文档版本、重审和事务

### T3.0 单列增量迁移（先于依赖该列的逻辑）

- [ ] 实施前核对 `src/db/mod.rs:48` 与 `src/db/migration.rs:384–386`，当前版本 59。候选 v60；若已占用，按实际顺延，更新模块名、迁移分支、局部常量、注释和测试。合并前再次核对，不能让不同分支复用同一版本号。
- [ ] 参照 `src/db/migration/v59_context_feedback.rs` 和其 `tests.rs`，在 `src/db/migration/` 新增对应迁移及外部测试。只给 `agent_session` 加 `plan_doc_review_started INTEGER NOT NULL DEFAULT 0 CHECK (plan_doc_review_started IN (0, 1))`。保留旧表、审批 JSON、消息历史、所有旧版本迁移步骤。
- [ ] 在一个写事务中检查已有列、增量加列、按设计 §4.5 初始化、检查外键、写**本分支**版本号、提交。只针对旧库执行一次初始化；正常重启绝不能用历史 stale 行重新覆盖本段状态。未提交时出错，原版本与原数据一起保留。
- [ ] 准备临时旧库 fixture，记录升级前后 `agent_session`、`agent_message`、`agent_message_part`、`agent_build_review` 和 `agent_work_mode_switch` 行数；逐例检查原始 ID、内容版本、状态、正文和新增标志。断言 `PRAGMA integrity_check` 为 `ok`、`PRAGMA foreign_key_check` 为空、`user_version` 达到预期。
- [ ] `src/db/work_mode.rs:17–75` 的会话读取包含 `D` 和同快照 pending。检查默认值、测试构造、未知模式与损坏数据。只在资格读取或提交时需要该字段，避免把它作为 UI 自行授权或额外写入聊天记录的依据。
- [ ] 发布前记录旧客户端兼容与停进程、备份、恢复方案。此任务的自动测试只对临时库及明确授权的副本操作；不运行会直接打开个人开发库的试验。

### T3.1 普通追问按提案类型分流（C03）

- [ ] 在 `src/app/update/chat/mod.rs:498–534` 的有效普通发送分支按 `req.body` 分流，核对 session / epoch。`Documents` 不清 pending、不发 `RequestChanges`、不写 `superseded_build_review_title`；`Proposal` 复用旧的作废和系统提示。不要依据文件名、是否出现 `md` 或消息措辞判断。
- [ ] 对 `Documents` 的普通追问保留本窗格收起状态；同一请求在被动刷新、重复广播、Daemon live 重放时不抢焦点。主动 `/build` 和 `Shift+Tab` 仍能重开。只收起并不持久化否决；重启可重新查看待审单，不自动批准。
- [ ] `src/event/chat/work_mode.rs:875–934` 与 `src/db/work_mode.rs:236–280`：按 session、epoch、`Documents`、完整版本在事务内复用相同 pending。复用时返回原请求，不走重新开面板分支；新文件版本产生新 ID，旧项 stale。保留原 `request_build` 成功结束轮次语义，避免重复调用风暴。
- [ ] 复核 `src/chat/work_mode.rs:605–636`：文档讨论的动态指令不要求重复提审；真正需要更新文件时再提交。只有纯文本提案被有效追问取代后注入 `plan_review_superseded`。不会把系统提示写进用户气泡。

### T3.2 失效状态与持久化判定

- [ ] 在 `src/db/work_mode.rs` 增加可被读路径及切换写事务共用的审批资格判定。按设计 §4.3 的 `D + 当前有效单 + 上下文` 真值表执行，不再用历史 stale、当前绑定是否为空或最近一条消息内容反推。`D=1` 且有文档 pending 是正常审批，`D=1` 且无单才是重审。即使 `plan_bound_docs` 为空也覆盖显式 `files` 提案。
- [ ] 在 `create_build_review` 写事务中仅在有效文档单成功插入时置 `D=1`；重复提交同版本复用；新文档替代旧单不清 `D`；`D=1` 时纯文字不能覆盖。已有绑定与显式文件列表范围不符必须给英文纠正提示。比对两条 agent loop 返回的工具详情，不能以错误的文件或文字冒充实际提审内容。
- [ ] 拆开未提审、真空 Plan 和重审面板判定。`src/app/update/chat/work_mode.rs:284–306` 对需查库的打开请求发类型化 effect，`src/event/chat/mod.rs`/`work_mode.rs` 处理，回执校验 pane/session/epoch/打开请求标识。立即取消、换会话、重复打开和晚到结果不能覆盖新输入、偷偷重新开面板或启动 Build。`app`/`ui` 不查询 DB。
- [ ] `verify_pending_review_for_approval` 区分已确定的文件失效与暂时性读取错误，不能用 `.ok()` 抹平错误。已确认的缺失、空白、越界、内容或集合变化按版本条件失效；根目录暂不可用、权限或 DB 读取异常时停止执行并允许重试，不清单。复用 `verify_bound_documents`，必要时为内部错误增加类型，避免靠英文错误字符串分支。不能用 `invalidate_pending_build_reviews(session_id)` 把新 v2 连带置 stale。同步状态只清匹配旧单，写失败保留 Plan 并提示。
- [ ] `set_plan_bound_docs` 追加绑定、工作目录变化、重新加载、撤销后的既有失效规则与重审判定一致。重审需要新的文档型待审请求；不接受纯文字提案替代已失效的文档审批。原文档未绑定、仅由 `files` 提交时也要能重提。
- [ ] 对历史边界做临时库测试：首轮 Plan 无切换行、同段多次 epoch 递增、已有 v1 stale 和 v2 pending、在其他段出现过 stale 后重新进入 Plan、重启重载、撤销截断。旧库边界不可还原的样本按 §4.5 保守处理，显式离开后新进入的 Plan 必须清零。

### T3.3 执行入口共用最后一道检查

- [ ] `src/app/update/chat/work_mode.rs:477–562` 的即时上下文执行与 `src/event/chat/work_mode.rs:354–455` 的压缩后执行共用最终确认。DB 写事务复核预期 Plan、epoch、无新 pending、无需文档重审，再推进模式和切换记录。不可通过过期的四项菜单绕过检查。正式审批仍调用 `approve_build_review`；只切模式仍是独立动作。
- [ ] `src/event/chat/work_mode.rs:25–105,374–395`：原 `persist_work_mode` 的 `bool` 用于标识事件是否处理，不能当作提交结果。切换调用处仅在明确取得本次 `Switched(snapshot)` 或 `Approved` 时发实施请求。取消持久会话无 DB 时的内存成功兜底；失败后即使回读显示别的终端已切 Build，也不在本地补发。
- [ ] 真实离开 Plan 的三条成功路径都在切换事务内同步清 `D` 和绑定；有 pending 的只切换使之失效而非 approved。压缩开始前不能清 `D`；失败、取消、迟到结果也不能清位。
- [ ] `src/event/chat/work_mode.rs:475–675`、`src/event/chat/compact.rs:949–978`：压缩启动前后复核版本，完成回调先验证目标会话和 epoch。压缩中改文档、换会话、另一终端批准或取消时，不重复批准、不发送过期实施轮。保留冻结附言及期间新输入；不得把新草稿错作执行附言。
- [ ] 检查 `try_send_synthetic` 路径的实际 `BeginChatTurn` 和提交回执；返回值为“已处理”不一定等于消息已成功落库。提交前失败不发成功提示；提交后派发失败须区分“已切换、未启动”，不能在输入框留下 `<build_approved>` 或回滚别人的新状态。
- [ ] 多端验证：相同 `operation_id` 重放、两个不同操作争同一请求、旧 v1 校验失败晚于 v2 提交、晚到的压缩结果、同版重复 `request_build`。每例断言 DB 行状态、模式切换记录数、真实派发数、当前面板和草稿。

**完成条件**：以下数据矩阵逐项通过。`v1/v2` 表示完整内容版本；界面短码只作展示。

| ID | 准备与操作 | 期望 |
| --- | --- | --- |
| D1 | v1 文档待审，Stay 后连续问两次原因 | 一张 pending v1；旧 ID 不变；两条真实 Plan 请求；无重弹、无修订注入 |
| D2 | D1 后手动 `/build 先处理第一步`，选批准 | 只提交一次；带 v1 和本次附言；两次历史追问不成为附言 |
| D3 | 同内容换标题重提；再更新一份文件重提 | 同版复用、不重弹；新版本替代旧请求并默认 Stay |
| D4 | 已提审后文件改动、丢失、空白、越界或新增绑定，点批准 | 不实施、旧单失效；重开仅 Stay 和只切换；原附言可恢复 |
| D5 | D4 后重新打开、重启、从另一端打开，尝试上下文或压缩执行 | 均不可执行；新文件提审后才恢复正式执行选项 |
| D6 | v1 校验迟到，v2 已提交 | 旧响应不关闭 v2，不用整会话失效覆盖新版 |
| D7 | 有文件名但为 `Proposal`，普通有效追问；另测未通过校验 | 有效则旧单不可批、仍在 Plan；无效则旧单仍在 |
| D8 | 有讨论无正式单、绑定但从未提审、真空三组 | 前两组可显式按上下文实施；真空只能只切换或留在 Plan |
| D9 | 仅选 `Switch to Build only`，含重审态、输入有草稿 | 状态 Build、保留草稿、无交接、无模型调用、无新增用户气泡 |
| D10 | 已批后再次进入新的 Plan 段 | 不继承上一段过期限制；旧请求 ID 无效 |
| D11 | 压缩时变化或取消，期间另输入草稿 | 未批准则不切换，保留新草稿；成功只使用冻结的附言一次 |
| D12 | 插入同 epoch 的真实待审更新、旧快照与新 epoch 的远端批准 | 同模式更新可达，旧快照不能覆盖；远端只同步，不在本地重启一轮 |

### T3.4 切目录、撤销与新分支

- [ ] `src/db/cwd_switch.rs:189–197`：真实目录变化且为 Plan 时，在写目录的同一事务失效当前待审、清绑定、递增一次 epoch，保持 `D`。`src/event/chat/cwd_switch.rs:463–471,624–665` 合并手动和工具路径的模式同步，去掉旧分支里第二次写绑定；回读失败时不允许使用旧根继续操作。
- [ ] `src/chat/agent_loop/cwd_switch.rs:88,263`：更新轮内目录、沙箱时同时刷新当前 Plan 限制。对 `ChangeDirectoryHostOutcome::Moved` 的相关构造点与 `src/chat/agent_loop/tests/cwd_switch.rs` 补测试，不能在新 cwd 用旧相对路径执行 `edit` 或提审。
- [ ] `src/db/chat/rewind.rs:740–795,871–897`：区分只恢复文件、同段截断、跨模式截断与删空。跨段需在删除切换记录前采集目标段边界；按设计 §4.6 得出目标 `D`，随模式一次落库，不复活被撤单据。`src/event/chat/rewind.rs:593–676` 非删空重载后读取权威工作模式、绑定与待审，同步窗格、清过期面板、通知 Daemon。
- [ ] `src/db/chat/fork.rs:286–322`：新会话继承有效模式，使用字段默认值 0，不继承审批 ID、绑定和重审限制；验证源会话未被修改。对照 `/new` 与真正重新进入 Plan 也不能继承旧段标志。

## 4. 子代理边界与提示

- [ ] `src/config/plan_mode/tests.rs`：分别尝试配置 `resume_agent` 和 `send_input`，均被拒绝；切换 `spawn_agent` 配置不解除禁令。
- [ ] `src/chat/agent_loop/admission/tests.rs`：用存在于声明数组的有效调用检查 Plan 仍拒绝两个工具；目标含已完成 Explorer 和遗留可写角色，验证不触发 host、不认领旧输入。`spawn_agent` 开时只许 Explorer，关时禁止派发和相关控制；普通 Build 路径继续受原角色权限控制。
- [ ] `src/chat/work_mode.rs` 动态说明里明确输入不是授权、不续用实例；仅在配置允许时推荐新的只读 Explorer。替换无条件重复提审指令。同步 `src/chat/tools/schema.rs:110–120` 工具说明与 `src/chat/prompt.rs:82,138–159` 的常驻指导，明确交互能力与模式限制。`PROMPT_VERSION` 从当前 `lx-34` 递增至下一个可用版本，验证英文、身份、预算、分段和前缀稳定性。
- [ ] `src/event/chat/subagent/snapshot.rs:181–229,303–323,402–408` 给活动实例、已结束实例、角色规格使用基于当前权限的指导；报告和已知事实可读，不能建议 Plan 去 `resume_agent`、`send_input`、`wait_agent` 或派可写角色。关闭派发时不要推荐 `list_agents`。
- [ ] 调用处 `src/event/chat/stream_start.rs:262`、`src/event/chat/steer.rs:722`、`src/chat/agent/exec/mod.rs:157,219,329` 对齐同一模式与配置来源。复用一次读取的配置快照，避免时序上先生成 Build 指导后读取 Plan。`src/event/chat/tests/subagent_roles.rs` 覆盖主轮、steer 与角色/实例引用；校验语义，不用整段提示字符串快照锁死无关文案。
- [ ] 无头 `src/chat/agent/exec/mod.rs:242–259` 将不含交互式提审指令的 Plan 限制合入 `runtime_summary`，与既有委派信息、子代理列表共存。按 `src/chat/agent/mod.rs:135–157` 实际 `ExecMain` 工具面构造，不给 exec 增加审批工具或通过自然语言切模式。
- [ ] `src/app/update/pane/task_page.rs:807–903`：对详情追问加 Plan 前置拒绝，覆盖 `SteerSubagent`、`SendSubagentUserInput`。禁止记发送历史、清稿或消耗追问；反馈在 lx 所属窗格。父会话正常讨论与主轮 steer 不受这条子代理限制。
- [ ] `src/event/chat/subagent/panel.rs` 在两个入口校验父会话身份与权威模式，阻止晚到 effect 在 `snapshot.rs:496` 调 `runner::resume` 或发送输入。已换会话时不写当前编辑器。`src/event/chat/subagent/settle.rs:219–258` 对未投递的子轮 steer 在 Plan 下走原草稿恢复路径，禁止转投新轮。覆盖状态切换发生在 UI 提交和实际处理之间的情况。
- [ ] `src/app/update/chat/detail_report.rs` 与 `src/event/chat/compact.rs:106–124` 的报告路径单独核对：查看已有报告、停止、读取已有记录生成独立报告可用，不唤醒原实例。`src/event/chat/tests/subagent_private.rs` 和 `src/app/update/chat/tests/task_page.rs` 的 Build 私聊行为继续通过。
- [ ] 保留会话级声明缓存策略；不要通过直接移除主工具集或修改恢复调度器实现禁用。`src/chat/agent/mod.rs`、`src/event/chat/subagent/runner.rs`、`src/chat/agent/exec/subagent/mod.rs` 是权限行为核对点，不新增恢复通道。

**完成条件**：Plan 读取旧结果不唤醒实例，新增调查只按设置开只读 Explorer。模型调用、详情页人工追问和迟到的子轮输入都不能启动旧工作。工具声明、运行时拒绝、引用引导三者可解释，无矛盾的行动建议。

## 5. 一条交接，两块展示

### T5.1 显示数据与协议

- [ ] 在 `src/chat/work_mode/tests.rs` 先覆盖 `Documents` / `Proposal` / 当前讨论 × 即时 / 压缩 × 有 / 无附言。保留原生成器的完整 `prompt_body` 与首尾标签断言。添加附言含中文、多行、空行、芯片、重复标题、无完整闭合标签等输入。
- [ ] `src/chat/work_mode.rs:662–754` 单点提供展示拆分结果。普通用户消息不新增全量复制和二次解析；默认句只在展示时取 `src/ui/text/work_mode.rs` 常量。不重写交接提示、用户原始 `text()` 或 DB 消息记录。模糊的旧信封遵循设计 §6.4 的降级规则。保留 `Option` 形式的真实附言来源，不能靠正文是否等于默认句推断。
- [ ] `src/app/state/lx/chat/steps.rs:517–522` 保留 `is_build_approved` 作为合成交接判定；增加或复用纯展示访问方式，不让用户正文直接决定授权。`src/app/state/prompt_history.rs`、回放、Hook、`@` 处理仍识别原交接。

### T5.2 历史快照与交互

- [ ] 先更新 `src/ui/main_content/lx/history/build_approved/tests.rs:70–119`：旧用例锁定 `!is_user`、不含 `> ` 及 `note:` 首行，改为断言一个消息 ID、两个可见块、一次空行、正文在上、系统卡在下。
- [ ] `src/ui/main_content/lx/history/snapshot.rs:544–588,797–844,999–1063,1162–1235` 抽取用户文本排版与热区登记能力。正文复用 `BlockPaint::UserText`，保留芯片、软换行、5 行折叠、用户复制按钮。卡片复用 `BUILD_APPROVED_SLOT_BLOCK`，缓存签名区分宽度、真实正文和各自展开态。无重复 `usage_card_tail` 或 `ContextInjection`。
- [ ] `history/build_approved.rs:44–86,102–126` 删除 `note:` 及其第一行裁剪，卡片展示正文去掉已经独立显示的附言；保留标题、版本、时间、压缩标记、文档/提案与系统标记。小宽度和 0 宽度下行数、绘制与点击范围同源。
- [ ] `history/sticky.rs:171–188,220–247` 从同一投影取样。用户正文上屏时不再重复置顶；滚到下方助手执行结果可置顶，点击跳回同一条。验证 `history_hit.rs:483–526` 的按钮确实命中正文块，不把卡片当正文。
- [ ] `src/app/update/chat/user_actions.rs:39–79` 的菜单 Copy 和 `[c]` 都只取可见正文，展开芯片；保留 `Edit in input`、`Fork from here` 对合成轮的限制。确认 `fork.rs`、`recap.rs`、`history/timeline.rs` 不因 `is_user` 改动误纳入。
- [ ] `src/ui/main_content/lx/history/paint.rs:674–676` 只画来源为 `BlockSource::Step` 的用户块。验证首个真实文本槽可绘制、卡片使用独立槽，不能只检查布局行数。`paint.rs:515–536` 让撤销选中态在同 ID 的用户正文与附卡一致，普通态卡片不铺正文底色。
- [ ] `src/ui/main_content/lx/history/cache/signature.rs:117–242,445–455` 核对两个层级：列表签名纳入 `build_approved` 的展开状态；块签名与真实 user step 保留原有正文和芯片状态。用同一实例的 `PaneCache` 测折叠、展开、收起、宽度切换，分别断言行数、下一条起点、点击热点和实际字符。
- [ ] `src/app/update/chat/rewind.rs:321–345,403–409,606–617,721–758` 保留普通撤销面板及原目标 ID，用最终回执文本决定回填。只在原有条件满足时恢复真实附言，无附言不填任何字。T3.4 处理截断后的模式同步；此处不更改文件回滚操作或异步答案语义。

### T5.3 必过的显示与协议断言

| ID | 输入 | 期望 |
| --- | --- | --- |
| U1 | 正式文件审批，有两行附言 | 正文完整两行，下面只有一张卡；展开也不重复 `note:` 或附言 |
| U2 | 正式文本审批，无附言、全空白附言 | 显示 `Implement the plan.`；不复制前一轮问题，不把默认句追加到 wire |
| U3 | 无正式提案按上下文执行，分别压缩与不压缩 | 同样的用户正文＋卡片；无伪造版本，压缩标记正确 |
| U4 | 6 行以上、中文宽字符、粘贴芯片，展开和收起 | 三种展开状态互不影响；软换行合并正确；行数、滚动条与热区一致 |
| U5 | 正文 `[c]`、菜单 Copy、置顶和跳回 | 只见展示正文，不含信封、路径元数据和卡片文字；卡片可独立选择可见文字 |
| U6 | 老记录重载、Daemon 中途挂载、流结束刷新 | 时间线仅一个 ID；正文和卡片顺序稳定，`usage` 尾部与上下文卡不重复 |
| U7 | 批准后 `/rewind`，对比有无附言；期间编辑草稿 | 只回填真实附言，用户新输入优先；不回填默认句或内部信封 |
| U8 | 任一实施路径检查交接协议 | 一次真实请求、一条 user 记录；模型仍能看到完整计划和附言；无重复 Hook、历史条目或 `@` 展开 |
| U9 | 只切换、Stay、过期、忙态、压缩失败 | 均不生成交接气泡或批准卡片 |
| U10 | 交接正文与普通消息交错、窄屏、无效信封 | 不越界、不出现孤立空行；普通用户输入不因相似文字获得切换权限 |

## 6. 精确验证与交付

### T6.1 验证顺序

以下为预期过滤器；实施时按实际测试名检查匹配数量，`0 tests` 不算通过。每一组先跑本次新增的复现用例，再跑受影响的同模块测试。仅在相应模块确实变更或有未决风险时运行关联组。

| 检查 | 获批后执行 | 关注点 |
| --- | --- | --- |
| 迁移 | `rtk cargo test v60_plan_doc_review`、`rtk cargo test v59_context_feedback` | v60 为候选，若顺延同步替换过滤器；旧升级链、兼容和重开 |
| 模式及版本 | `rtk cargo test work_mode` | 覆盖 app、chat、DB、compact 的同名模块；检查显式确认、重审及 epoch |
| 共享会话 | `rtk cargo test daemon_sync`、`rtk cargo test daemon::coordinator::tests` | 首轮快照、异步同步、真实模式变化、同单重复广播 |
| 目录、截断与新分支 | `rtk cargo test cwd_switch`、`rtk cargo test db::chat::rewind`、`rtk cargo test db::chat::fork` | 手动与模型切目录、历史段边界、`D` 与原会话隔离 |
| 工具边界 | `rtk cargo test agent_loop::admission`、`rtk cargo test config::plan_mode` | 真实准入与配置禁令 |
| 子代理详情 | `rtk cargo test subagent_private`、`rtk cargo test task_page`、`rtk cargo test subagent_report` | 详情发稿前拦截、轮内 steer 结算与报告 |
| 提示 | `rtk cargo test subagent_roles`、`rtk cargo test chat::prompt::tests` | 角色、活动/终态实例、模式动态指令、预算 |
| 交接卡 | `rtk cargo test build_approved` | 用户正文、默认句、折叠、显示回放 |
| 交互 | `rtk cargo test user_actions`、`rtk cargo test sticky`、`rtk cargo test app::update::chat::tests::rewind` | 复制、置顶、撤销回填及原限制 |
| 格式与静态检查 | `rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings` | 仅格式化本次涉及文件，区分已有失败与新增失败；不借机改动无关模块 |

- [ ] 新测试放模块同层 `tests.rs` 或对应 `tests/`，禁止在实现文件内联 `#[test]`。被测接口如有新增，按真实职责放入现有模块，禁止只为示意函数新增空抽象。
- [ ] 按实际变更核对 `src/app/update/chat/tests/work_mode.rs`、`src/chat/work_mode/tests.rs`、`src/db/work_mode/tests.rs`、`src/event/chat/tests/work_mode_compact.rs`、`src/app/update/chat/tests/daemon_sync.rs` 的新增用例都被命令命中。为无头 Plan、首轮、跨帧缓存等命名未被现有过滤器覆盖的测试按实际函数名补跑。记录实际匹配数、通过数和失败点。
- [ ] 仅当修正相关逻辑后同步项目交互规范，标明旧功能文档的直接批准与二次快捷键规则被本设计取代。避免修改无关历史文档。

### T6.2 用户手动体验验收

由用户运行 `cargo run` 验证真实 TUI。建议先在普通宽度走通，再在 40×10、80 列和窄窗格复核面板行、中文、复制、滚动与光标。

1. 新建对话，切 Plan，发送「先分析方案」与「批准并执行」。两轮都在 Plan；即使模型提审，默认高亮 Stay。直接 Enter 只关闭，连按 `Shift+Tab` 不执行。
2. 让 lx 提交 `design.md` 和 `task.md`。按 Esc 收起，问「为什么拆成两个阶段？」。回答后按 `/build`，检查原文件和短版本可见，默认仍在 Stay。
3. 更改已提交的测试文档后尝试批准。确认提示在当前窗格；再次 `/build` 只允许留在 Plan 或只切换，重开会话也不能按讨论执行。让 lx 提交新版本，确认可重新审批。
4. 输入 `/build 先做第一步` 并附第二行，主动选执行。核对用户正文在上、卡片在下，点击展开不重复附言，复制仅得原文。另起一次无附言执行，检查默认短句。
5. 另测 `Switch to Build only` 保留输入、无自动执行；选择压缩执行后输入新草稿，完成后保留新草稿。重载并核对历史与置顶行。
6. 在自动审批出现前写一半追问。确认面板提示将带上草稿；若不想作为附言，按 Esc 关闭再普通发送。重复一遍并选择执行，检查历史和模型都只出现一次当时的正文。
7. 在 Plan 打开以前的子代理，输入追问并发送。应有窗格内提示，文字仍在编辑器里，旧实例没有被恢复。查阅报告和停止任务仍可用。

### T6.3 异常处理与收尾

- 若首发进入 Build 仍可复现，报告首个偏离 Plan 的阶段和该阶段的实际模式/epoch，不能以移除白名单宣告已解决全部现象。
- 对旧库无法归段的文档样本按设计 §4.5 保守重审。获批后数据库变更边界仅为 Q12 的会话单列；若需要第二个字段、改变消息 wire 或丢弃历史记录，暂停并重新提审。
- 显示回归可独立撤回展示投影，仍用原始交接回放；审批回归优先保留“无文本直批”和运行时禁令，禁用有问题的执行入口。迁移未提交时事务回滚；已升级后优先修复同版本程序，旧二进制不能直接使用高版本库。按设计 §4.5 处理备份恢复，不清库、不伪改 `user_version`。
- 最终记录改动文件、通过的过滤器与数量、用户尚需手测的项。**当前已完成 T1–T6.1 实现、Review（[review.md](./review.md)）及 P1–P3 全部修复，仅剩 T6.2 交互手测待用户运行 `cargo run` 验收。**

## 7. 二次复审新增用例（已自动化覆盖，待手测 T6.2）

复审编号对应设计 §7 的 C01–C12。每行是一个可观察的行为约束，可用参数化 fixture 一起覆盖。实现后在每组后记录实际测试函数、命令、结果与未通过原因。`D` 是 `plan_doc_review_started`，不是审批成功标志。

### 7.1 菜单与草稿：C01、C02、C09

| ID | 输入序列 | 必须断言 |
| --- | --- | --- |
| K1 | 四种面板分别打开，实际按 Enter、Tab、Esc 和 `Shift+Tab` | 初始选中 Stay；Enter/Esc/Shift+Tab 收起，Tab 只消费；无批准、切换、压缩或普通发送 |
| K2 | 鼠标悬停执行项，再按 Enter；另测点击真实行及页脚 | hover 后仍为 Stay；有效点击只有一次裁决；标题、页脚、空白不触发 |
| K3 | 矮屏中方向键选执行，滚轮将该行移出视口，再按 Enter | 隐藏项不会执行；重新用方向键选择后窗口锚点跟随 |
| K4 | 命令候选中输入 `/bui` 采纳、再提交 `/build `、再按 Enter | 第一次只回显，第二次打开或等待面板，第三次至多 Stay；不把三种确认合并 |
| K5 | 先打开讨论面板，DB 读回前取消、改绑到另一个会话或收到新提审 | 旧回执不改变新界面，不丢稿，不重新打开或覆盖新请求 |
| K6 | 自动弹窗时输入框已有草稿，确认前又编辑一次，选择批准 | 提示随内容变化，编辑后撤回原执行选择；确认只带最新正文，既不漏发也不发两遍 |
| K7 | `/build /build 是命令名`；另一例为多行附言加粘贴芯片 | 只剥一层命令，保留正文换行和芯片标记；只切换时仍是可编辑草稿 |
| K8 | 点击压缩执行后输入新稿，另测新稿被用户主动清空、切走会话和压缩失败 | 旧附言只属于该次操作；新稿不被覆盖，主动清空后不复活；取消或晚到结果不重复执行 |

### 7.2 新字段与旧库：C04、C12

| ID | 初始样本 | 成功条件 |
| --- | --- | --- |
| M1 | 空库、v59 库、经 v58 升级的库 | 最终版本一致；只新增一列；原消息、审批、切换记录条数和内容不变 |
| M2 | Build 有旧文档记录；Plan 仅绑定从未提审；Plan 纯文字 pending | 均为 `D=0`。纯文字 pending 仍呈正式审批，不能按讨论绕过 |
| M3 | Plan 同 epoch 文档 pending，分别含绑定和仅 `files` | `D=1`、旧请求 ID 和版本完整；可重开正式审批，不误进重审面板 |
| M4 | 旧版同段文档 stale / rejected、前一段 stale、撤销导致无法归段 | 同段为 `1`，可证实前段为 `0`，有歧义时为 `1`；新入 Plan 不继承 |
| M5 | 首次文档提审写入中途注入失败；另测 v2 替代失败 | 首次失败不置位；替换失败仍为 v1 pending 且 `D=1`，没有半张单 |
| M6 | 迁移建列后、版本推进前失败，随后重开 | 原有库版本不变、无部分回填，重试成功且前后完整性与外键检查通过 |
| M7 | 兼容同名列已存在、重复打开、版本高于程序支持值 | 合法升级不重复加列；重复启动不重复回填；更高版本明确拒绝 |
| M8 | 文档首次提审、失效、重启、显式只切、再次进 Plan | `D` 依次为 `1 / 1 / 1 / 0 / 0`；只切一次不创建交接轮 |

### 7.3 真实执行状态与竞态：C05、C06、C12

| ID | 故障或事件安排 | 判断标准 |
| --- | --- | --- |
| S1 | 新会话 Plan/0 首发后直接 `request_build(proposal=...)`，中间没有 `enter_plan` | DB、窗格、模型、live 与待审单均为实际落库的 Plan/1；无 `RewindTargetChanged` |
| S2 | 新会话先绑定再提审；已有会话重复普通发送 | 仅真实绑定变化推进 epoch；普通发送不重复切换。不可把一次重新绑定掩盖的旧 epoch 当作首发通过 |
| S3 | 订阅者在启动事件后立即读取首个 live；切换到后台启动分支再验证 | 第一份快照已包含真实模式、epoch、绑定和当前单。用受控回调或事件顺序，不依赖 sleep |
| S4 | 模拟同 epoch 不同请求 ID、相同 ID 的重连、过期 DB 快照和新 epoch 的远端确认 | 按 DB 真值解冲突，已收起同单不重弹；新提审默认 Stay；同模式无额外切换提示 |
| S5 | DB 不可用、写失败且另端先切 Build、发起端已丢失、失败发生在提交之后 | 持久会话无内存成功兜底；失败方不发第二轮；已提交后失败如实显示，不留 XML |
| S6 | `/cd` 与 `change_directory` 各测真实变化、同目录、写库失败 | 真实切换只推进一次，清旧绑定与旧请求、保留 `D`；同目录或失败不改；同轮不能写旧根绑定路径 |
| S7 | 只回滚文件、同段撤销、跨两次模式切换撤销、删空各一次 | 同段保留限制；跨段按目标段重算，不复活旧单；非删空后 DB、所有窗格和 Daemon 结果一致 |
| S8 | 从 Plan 历史节点 fork，源会话处于需重审状态 | 新会话保留边界模式但无审批和绑定、`D=0`，源会话仍须重审 |

### 7.4 子代理与提示：C07、C08

| ID | 输入 | 判断标准 |
| --- | --- | --- |
| A1 | Plan 下向已完成的 Explorer、Executor 和用户停止过的实例发送 | 0 次恢复、0 次入队，草稿与输入历史不变，当前窗格提示一次 |
| A2 | Plan 下向运行中的 Explorer 输入消息；对照主会话 steer | 不发 `SteerSubagent`；主聊天 steer 可用，不批准也不作废待审 |
| A3 | Build 入队的追问未处理前切 Plan；子轮正常结束仍有未消费 steer | 不领旧任务、不自动起下一轮、可恢复文本只回原实例；其他实例和新稿不变 |
| A4 | 查看旧报告、复制、独立 `/report`、停止任务 | 不恢复原子代理、不增加其输入队列，已有只读和停止能力保留 |
| A5 | 重新切回 Build，再主动发送 | 不自动重发被拦截内容；用户主动发送按旧权限正常工作 |
| A6 | 主轮和 steer 分别引用活动实例、终态实例、角色，`spawn_agent` 开/关两组 | 描述与报告可读，指导不鼓励 Plan 续发，关闭派发时不建议调用依赖该开关的工具 |
| A7 | 无头 exec 恢复 Plan，会话已有绑定和代理记录 | 运行时提示保留 Plan 和绑定，不引导调用缺失的交互工具；权限检查仍拒绝续用 |
| A8 | 两条模型执行路径分别提交同版、不同版、绑定与 `files` 冲突、同时提供文字与文件 | 同版不重弹；异版新 ID；冲突可纠正；提交结果、工具卡、面板与实际文件范围一致 |

### 7.5 消息投影与可逆操作：C10、C11

| ID | 输入 | 判断标准 |
| --- | --- | --- |
| U11 | 同一 `PaneCache` 连续绘制收起、展开、收起，助手仍在流式生成 | 每帧折叠状态、命中范围、实际绘制行、下一条消息起点一致；不靠重新建 cache 才生效 |
| U12 | 正文和卡片分别展开再折叠，粘贴芯片独立点击，改变宽度 | `BlockSource::Step` 真实绘制，卡片仍是 `BuildApproved`；两块分别失效，无串联或错位 |
| U13 | 选中本轮撤销，随后取消 | 上下两块指向同一 ID，选中时共同标记；取消还原，无新增目标或重复操作按钮 |
| U14 | 无附言 vs 用户手动填写 `Implement the plan.` | 两者可见与复制结果相同；仅第二种回填真实输入，不能靠字符串比较 |
| U15 | 附言内含同名小标题、正文多处歧义分隔符、芯片中含标签 | 确定边界正常拆；不确定时完整内容留卡片，无内部指令误回填；原始消息逐字不变 |
| U16 | 长交接、旧格式、普通文本引用 `<build_approved>` | 置顶不取内部信封；普通引用不产生审批效果；选择、复制、回放各取自己的数据来源 |

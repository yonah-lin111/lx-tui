# lx 交互修复设计：求助提示、未答撤回、结果分页、压缩顺序与 Build 审批

状态：已实施（含评审 P0–P3 修复与最新 UI 补充需求），待用户人工 TUI 验收与合并确认。日期：2026-12-29。配套：[task.md](./task.md)、[review.md](./review.md)。

## 1. 审核摘要与边界

| 项 | 已确认的行为 | 不做什么 |
|---|---|---|
| 等待通知 | Ask、异步问题、权限、外部求助、提交提案不打断当前窗格；真正切换 Plan / Build 提示一次 | 不静音错误、必填校验、复制、用户命令反馈；不移除交互面板或系统卡 |
| Workspaces 与收藏标识 | 去掉启动目录的 `*`；启动路径（`is_initial`，含 worktree 启动目录）使用柔和灰紫色（`Indexed(139)` `#af87af`，激活态加粗）；非启动激活项与 worktree 沿用高亮与青色；左侧 WS 与顶部 Tab 的 `?` 统一对齐 lx 工具 loading 柔琥珀黄（`#de8f54`）；`/resume` 与 `/model` 收藏标识改为 `*` | 不删除 `is_initial` 的其他用途，不改下方 Agents 定位或紧凑顶栏活动标识 |
| 双击 Esc | Native / Hybrid 当前直接用户轮无正文、无工具时直接中断并把原消息还给输入框；纯思考算未答 | 不弹停止或撤销选择面板，不回滚文件，不把已答轮、合成轮当成可撤回轮 |
| more lines | 真实可读的内容分批加载；源头没有的内容显示不可点的截断说明 | 不重跑工具，不在绘制时查库/解 JSON，不把父组或相邻区块收起 |
| compact | 同一进程同一会话统一排队；摘要冻结不变。结束后先处理动作，成功再继续已选择的 Build，后台汇报和异步答案不得抢跑 | 不改摘要模型策略，不引入跨进程持久队列；另一个客户端遇忙保留输入、拒绝插队 |
| 执行意图 | 仅有待审版本且用户直接提交明确执行句时，由宿主复用批准事务；允许受限的执行约束 | 不让模型判断授权，不用摘要、引用、工具结果、问答或标题批准；不替代首次 `request_build` |

代码范围以责任划分为准。用户指定的 `src/chat/agent/` 负责模型/权限变更等上下文内容，不是鼠标命中、会话排队或批准事务的所有者。主要落点是 `src/app/state/`、`src/app/update/chat/`、`src/event/chat/`、`src/ui/left_panel/`、`src/ui/main_content/lx/`；涉及跨进程取消、会话互斥和事务时才触及 `src/daemon/`、`src/db/`。不改浏览器站点驱动、Automation 协议、Git 操作、配置格式或模型身份；不计划增加依赖、数据库表或迁移。

调查依据：Codegraph 符号关系和源码、Codebase Memory `list_projects` 确认当前根目录已有索引，三个只读 explorer 分别核对卡片、Esc、压缩。Plan 白名单没有开放 Memory 的 `search_graph`、`trace_path`、`check_index_coverage`，未做图覆盖率断言；关键分支用实际源码逐项复核。静态定位不等于已经复现或测试通过。

## 2. 等待提示与工作区归属

### 2.1 视觉差异

Before
┌──────────────────────────┐
│ Workspaces               │
│   > project-a [S]        │
│ =>  project-b            │
│   > project-c            │
└──────────────────────────┘
  │
  ▼
After
┌──────────────────────────┐
│ Workspaces               │
│   > project-a ?          │
│ =>  project-b            │
│   > project-c ?          │
└──────────────────────────┘

示意中 `[S]` 代指旧星号，`=>` 代指原定位箭头，`>` 代指行类型图标；不新增这些字符。After 中 `project-b` 的**名称**用高亮前景，A、C 各有至少一个求助。切到 A 后，箭头与名称高亮迁移，A 的 `?` 在最后一个求助消解前仍保留。问号是状态，不增加按钮或点击区域。

### 2.2 目前是哪一条提示在打扰用户

- `src/event/chat/ask.rs:78-79` 本地同步提问进 `push_ask` 并挂应答通道，并不要求 toast。`src/app/update/chat/daemon.rs:936-1005` 收到 `AttentionRaised` 后先更新会话状态、投影给所有绑定窗格，随后在焦点不属于该会话时额外调用 `show_active_lx_notice`。`daemon/projection.rs:616-643` 甚至能把它发到其他窗格或全局槽。这条跨会话通知是明确的移除点。
- `src/app/update/chat/daemon.rs:1007-1076` 的 `AttentionResolved`、`AsyncAskAdded/Resolved` 承担清理与重绘。保留状态投影、队列、状态刷新和历史列表；只删等待 toast 及其专用 `DaemonUiState::notified_requests`、`claim_notification` 和无调用文案。版本漂移仍使用 `show_active_lx_notice`，不能删整个 helper。
- `src/event/chat/hybrid/elicitation.rs:125-145,210-225` 的表单与 URL、`hybrid/permission.rs:187-207` 的授权会在非 External 任务页再发一次 `needs ...`。删 `notify_bg` 及仅供提醒的分支，保留 `push_ask`、`approvals`、`sync_waiting_interaction`、原应答通道和停止清理。
- `src/app/update/chat/ask.rs:378-390,577` 的未答必填、`src/event/chat/ask_async.rs:191-233,252-264` 的投递失败属于纠错；保留。不能全局过滤 Warning，不能清空正显示的其他 toast。`ask_async_pending_reminder` 属于模型上下文，不属于 TUI toast。
- `src/app/update/chat/work_mode.rs:187-214,248-267` 区分真实切换和 Already；重复进入同一模式不报成功。`src/event/chat/work_mode.rs:776-837,920-930` 的重新绑定和提审不是模式变化。`src/app/update/chat/daemon.rs:1446-1483` 目前投影快照但没有向真实客户端提示切换，需要覆盖本地和 daemon 两条路径。

**拟议判定**：仅在已绑定的 lx 收到真实模式变化时显示对应英文成功提示，按旧模式和新模式比较，旧 epoch 丢弃；同模式换文档、同步回声、首次加载历史、重连快照、打开或关闭审批面板都静默。本地切换路径已有更具体的成功文案，保留一处发射，不能在 `sync_work_mode_across_panes` 和回声各发一次。失败和忙碌保留原因。不要将真实的工作模式切换与模型选择、sandbox 等同。

### 2.3 WS 的事实来源

`src/ui/left_panel/mod.rs:163-183,224-253` 已分开 `active_workspace` 与 `workspace.is_initial`，后者只决定星号的显示及预留宽度。`src/ui/text/workspace.rs:298-301` 定义了两个独立标记。删除 WS 的星号显示、列预算与失效文案，不删除启动路径元数据。`src/app/state/compact.rs:156-174` 的紧凑顶栏把 Working 与 Blocked 都计入，它不是本功能的谓词。

实际结构为终端内嵌独立 lx：`src/app/state/lx/status.rs:28-30,51-80` 从 `ask`、`async_asks`、`approvals`、阻塞子代理算 `AgentState::Blocked`；`src/event/standalone_osc.rs:261-269` 经 OSC 777 上报，`src/app/update/pane/runtime.rs:214` 消费状态。`src/app/state/pane.rs:209-211` 的 `Tab::has_pending_ask` 只看 `pane.lx`，单独使用会漏真实终端。`src/app/state/compact.rs:177-205` 给出了实际 workspace 内遍历终端 Agent 的方式。

拟议纯查询及约束：

```rust
// 逻辑示意：按实际窗格归属，不按仓库目录或标题猜会话。
let waiting = !ws.is_remote() && ws.tabs.iter().any(|tab| {
    tab.panes_iter().any(|p| match p.view {
        PaneView::Lx => p.lx.agent_state() == AgentState::Blocked,
        _ => p.agent.is_some() && p.retained_terminal_agent()
            .is_some_and(|(_, s)| s == AgentState::Blocked),
    })
});
```

- 现有 `agent_state()` 未覆盖正式 Build 审批。把**实际打开且带待审请求**的 `BuildReview` 视为等待，随 lx 的 Blocked 信号上报；仅 `pending_build_review` 存在、用户已选 Stay 或按 Esc 收起、空 Plan 手动切换选项都不持续亮问号。不扩展 OSC 协议，不把权限自动批准。普通 CLI 只认其已有探测结果，精度以该信号为限。未挂载到任何终端的 daemon 会话只保留会话列表状态，不用共享 repo key 在多个 worktree 上乱标。
- `workspace_rows()` 与 `workspace_block()`（`src/app/state/workspace.rs:570,800-827`）决定真实分组和可见项。每帧一次得到打开项的等待位与可见索引；折叠父行只额外汇总本组**隐藏**的已打开子项。被保留显示的激活子项自己标记，不能在父行重复。展开后只显示自身等待。外层滚动裁剪不等于分组隐藏。远程、未打开、仅保留退出标题、History 不造等待。
- 启动路径（`workspace.is_initial`，本地普通工作区或 git worktree）统一使用柔和灰紫色（`style::workspace_initial()` `Indexed(139)` `#af87af`，激活态 `style::workspace_initial_active()` 加粗）；非启动的当前激活名称用语义高亮前景并加粗；普通非激活项、worktree、远程图标沿用原色。已是青色的非启动 worktree 激活时用亮青加粗，远程缺失配置的红色优先。hover/drag 只叠对应背景，不覆盖当前项和问号颜色。保留去重序号。优先为 ` ?` 留两列，再按终端显示宽度截名称；极窄先保留可容纳的问号，不拆宽字符、不溢出。左侧 WS 与顶部 Tab 共用 `style::tab_ask_marker()`（对齐 lx 工具运行中柔琥珀黄 `CHAT_STEP_AMBER` `#de8f54`）和问号文案（青底激活 Tab 上对比度需人工 `cargo run` 实测确认）。`/resume` 与 `/model` 收藏标识 `SESSION_FAVORITE_STAR` 统一改为单宽 ASCII `*`。鼠标、拖动、组箭头命中仍按原行索引。

## 3. 双击 Esc：只撤回当前未答用户轮

### 3.1 外部参照与 lx 的差异

本次联网检索可核验的最新 v2 条目是 [OpenCode v2.6.7，2026-12-22](https://opencode.ai/changelog/v2.6.7)，不据此断言搜索引擎覆盖了所有后续版本。撤回行为见 [v2.4.2 发布说明](https://opencode.ai/changelog/v2.4.2) 和 [实现 PR #65505](https://github.com/anomalyco/opencode/pull/65505)：无新草稿或排队消息、还没有正文或工具调用时，中断后恢复输入和图片，思考不算回答，不改文件。[TUI 输入实现](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/component/prompt/index.tsx) 还区分实际中断与重复按键，并排除 shell、压缩、合成轮；这是开发分支参考，不是固定发行版代码证明。lx 复用自己的 3 秒双击窗口和原有已答停止菜单，不移植整个 `/undo`。

`src/app/update/chat/stop.rs:14-93` 已处理 steer、pending action 的 LIFO、3 秒待命、Ask 特殊取消与 Stop 面板。`src/app/update/chat/rewind.rs:35-44,150-192` 是另一条空闲选择路径，会按时间线选择最新操作，可能选到模型切换或检查点。快速撤回**不能**通过模拟 Enter、调用 `select_latest` 或执行 Stop all 完成。

### 3.2 判定表

| 第二次 Esc 的状态 | 行为 |
|---|---|
| 焦点在选择、浮层、Ask、权限、任务、Shell 编辑等现有专用路由 | 原路由优先。同步 Ask 已经有工具调用，原双 Esc 只停本轮，不能删提问 |
| 有 steer 或待生效动作 | 按原顺序撤回队尾，本次不是快速撤回的第一击；不覆盖新草稿 |
| Native / Hybrid 本窗格直接发送、仍在同一轮、仅等待或 reasoning、无新草稿/排队/其他可停目标 | 第二击直接定向取消并登记一次撤回，不开 Stop、Rewind 或选中态 |
| 有非空正文，包括 commentary；或有任一工具步骤，哪怕刚开始收参数、失败或被取消 | 已答，沿用 Stop 面板 |
| `/compact`、后台报告、异步答案、审批交接、steer 分段、恢复的未知来源轮、Web、Automation、详情线程 | 不自动删历史；沿用原路由 |
| 第一击后过期、切会话、换轮、回复到达、用户开始新输入 | 过期或换轮清待命；同轮已答重新按普通停止条件判断；不能沿用旧目标 |
| 空闲 | 保留双击选择、`/rewind`、`/undo` 和文件恢复面板 |

拟议判定片段，`src/app/state/lx/chat/steps.rs:510-552` 已提供视图迭代器：

```rust
let answered = assistant.text_parts().any(|p| !p.content.trim().is_empty())
    || assistant.tools().next().is_some();
```

只对确定的当前用户消息与同轮 assistant 运行该判断；不是搜历史里最后一行空文本。`Hook`、`ContextInjection` 不是模型正文，但出现其他独立时间线事件、分段、未决交互或异常来源时宁可退回普通停止。权限判定、卡片是否折叠和 loading 文案都不能替代真实步骤。

### 3.3 生命周期、取消与持久化

Step 1: second Esc -> capture exact turn -> cancel main only
  │
  ▼
Step 2: wait for matching interrupted settlement -> recheck target
  │
  ▼
Step 3: locked transaction -> remove exact pair -> restore composer

1. 在直接发送入口冻结来源、原始可编辑文本、附件/受保护 span、窗格和本地 generation。`src/app/update/chat/mod.rs:248-299,543-605` 与 `daemon.rs:197-257` 表明 `Committing` 时原稿可能尚未清除；只有和冻结版本相同的未清原稿不算新输入。首轮尚无 session ID 时只记本地代次，ack 后补齐 `session_id + user_id + assistant_id + generation`；daemon 本地代次和服务端代次不保证相等。提交失败保留原稿，不寻找更早轮次。不要从 `role=user` 或 `record_history` 独自推断来源。
2. 只在二击满足条件时建立一次性意图。`CancelChatCommit` 在 `src/db/service/chat.rs:699-704` 仅消费标记，不能假定已停。若 ack 先到，可在同一代次转入定向取消；尚未启动本地流则直接按既有中断收尾，不发额外模型请求。重复 Esc 在等待结算时消费，不重复取消或回退上一轮。取消失败、开始新轮或换会话清意图。
3. `src/event/daemon.rs:421-431` 现用 session 级取消并忽略 false；`src/daemon/coordinator.rs:1076-1109` 与 `coordinator/engine.rs:150-154` 仅按 sid 查活跃任务。快速路径必须带期望的 `generation + assistant_message_id`，协调器在发送取消前比对 `live`，引擎真正处理命令时再核 assistant ID。为快速路径提供受保护的取消请求与结果回执，保留旧普通取消接口；旧 daemon 不支持时明确退回普通停止交互，不将带条件的请求发送到可能忽略条件的旧路由。取消拒绝或断线不删。取消回执和结算事件可乱序，必须同时匹配才继续。
4. 本地接 `src/app/update/chat/steer.rs:397-425` 的成功 finish ack；daemon 接 `src/app/update/chat/daemon.rs:1090-1228` 的匹配 `interrupted` 终态。只消费发起窗格的意图；失败、正常完成、旧 generation、别的 assistant、保存失败、收到迟到正文或工具一律不删。`src/daemon/coordinator/engine.rs:851-864` 先发 settled 再释放 stream，不能把广播时刻等同已经释放执行权；确保快速撤回所依赖的释放确认有序。协调同轮 `Reconcile`，避免旧快照把已撤消息放回；其他窗格只重载，不回填输入。
5. `RewindAction::DeleteOnly` 虽然不恢复文件，`src/db/chat/rewind.rs:756-815,871-921` 仍会删目标以后整段历史、回滚模式、清绑定文档、写 notice，首轮还会删会话。因此复用其**执行保护与回填能力**，而不是裸调有副作用的通用删除。拟在 `db/chat/rewind.rs` 增加受限的末轮撤回事务入口，沿用现有 workspace 所有权、未完成操作保护、`try_lock_session`、终态 revision 与目标校验。事务内验证唯一尾部用户/助手对、同 turn、助手 interrupted、无可见 text、无 tool、无新用户/独立切换/检查点/外部写者；不确定时中止。只按两条稳定 ID 删除本轮及其从属记录，清该轮文件范围元数据但**不恢复文件**，保留已有模式、权限、前序记录与版本，更新 revision 和会话尾部统计，不写普通 Rewind notice。重复请求因 ID/revision 不再匹配而无副作用。首轮无历史时沿用空会话回首页语义，保留所选模式和原稿；有需保留的独立记录则不得级联删会话。
6. 复用 `src/event/chat/rewind/restore.rs:158-195,461-516` 的图片归档路径处理、`src/app/update/chat/rewind.rs:630` 的重载保护。快速路径先验证能恢复文本和附件，再允许删除；不能照搬默认空附件降级。原图不存在时使用可读的托管副本，不删除用户文件。文本、引用、折叠粘贴和图片可再次编辑、发送。结算等待时输入有变化则放弃撤回；真正提交期间沿用执行中输入保护，已提交后的迟到回执不得覆盖其他草稿。无 session 锁、读库失败或无可恢复附件时保留中断记录并给出可操作错误，不自动重试删除。

## 4. more lines：展开、续页和不可恢复截断分开

### 4.1 根因与复现

`src/ui/main_content/lx/history/tool/tree.rs:354-383` 将两类数量相加：`section_hidden` 为本次排版隐藏的物理行，`section.omitted_lines` 为视图窗口外的逻辑行。二者都被画成普通文字行。展开后前者归零，后者仍可能大于零。`history_hit.rs:747-775` 按第一个匹配区域分派，`src/app/update/chat/viewport.rs:363` 走普通切换，于是展开态被反转为关闭。

| 场景 | 证据 | 原结果 |
|---|---|---|
| MCP 21 行以上，展开身份卡后点尾行 | `src/app/state/lx/chat/tool_view/mcp.rs:206-218` 只留 20 行；`history/tool/mcp.rs:123-171` 使用 `fixed + with_omitted`；`history/tool.rs:993-1011` 登记 Body | 整个 MCP Body 收起 |
| 网页搜索超过 40 行，展开结果后再点尾行 | `tool_view/web_search.rs:11-15,102-118`；`history/tool/web_search.rs:192-199,231-240`；`history/tool.rs:805-865` | Output 收起，查询区不变；不足预览高度但存在余量时还可能完全无命中 |
| 展开 ToolSummary 后重复上面两条 | `history/snapshot/steps.rs:253-265,466-472,513-519`、`history/tool_summary.rs:818-828` | 大折叠只登记组头，不是上述路径的根因；另测置顶组头与组内坐标 |
| Report、普通 diff、命令、用户消息 | `history/snapshot.rs:742-771`、`viewport.rs:341-355`；其他卡片有各自的预览状态 | Report 已有独立 more 动作；不应统一劫持所有含该短语的文字 |

### 4.2 方案

- 首次展开仍取 MCP 20 / Web 40 个过滤后逻辑行。`ToolCallView.result_json`（`src/app/state/lx/chat/steps.rs:128-139`）是已存结果，不是 `model_output`。在 `tool_view` 提供带上限的结果提取方法，结算和重载复用同一过滤、单行净化和计数。只有明确点击下一页时，更新层才从已有结果的 `text` 追加下一批，不能从用户工作区读文件、重新联网、要求模型续写或改原始 JSON。无原文、已裁剪、旧格式或已无可新增文本，显示 ` [truncated]` 等不可点击说明，不承诺恢复上游未返回的数据。
- 拟让 `tree::Row` 带明确的提示语义而非按字符串反查：`TogglePreview`（仅本块物理行）、`MoreResult`（只读下一批逻辑行）、`Truncated`（无动作）。折叠预览优先展开现有窗口，再点击才追加；不把物理行和逻辑行相加。没有隐藏预览行但有下一页时仍给有效入口。真正截断且还有本地余量，先显示可续页提示，最后只保留不可点的截断说明。宽度不足时按原规则隐藏放不下的提示，不生成幽灵点击面。
- 独立传递 `CardSpanKind::ToolMore`、`CardKind::ToolMore`、`CardTarget::ToolMore { message_id, call_id, section, ... }`（拟议，携带当前窗口长度以拒绝失效点击）。参考 `history/paint.rs:126-136`、`history/snapshot.rs:1221-1254` 和 `src/app/state/lx/chat/cards.rs:8-14`。普通 toggle 区域剔除特殊行，分页区域只覆盖真实文字列，避免 `CardCols::Text` 全为 None 时回退整块。单体、合并组、详情历史共用卡片几何和来源；组内无标题时只扣一次偏移。正文点击收回本块；不改变大折叠、其他 call、查询区、Hook、链接和选区行为。
- `src/app/update/chat/viewport.rs` 先固定视口，按消息和调用 ID 找到仍展开的目标，校验页长后扩展类型化 `detail.result` 与 `result_more`。逻辑示意：`next = min(available, shown.saturating_add(page_size))`；`next <= shown` 时取消续页标记，绝不回落 `toggle_section`。无需持久页码，折回重开恢复首批；会话重载可重置阅读窗口。`history/cache/tool_signature.rs:17-36,84,226` 纳入可见内容、剩余数和截断标记；只让受影响块失效，不在逐帧签名中解析全 JSON。保持压暗 Markdown、树连接符和单行采样上限。
- MCP 参数行的内联 `… N more` 与结果的 `more lines` 不同。原 `arguments_json` 存在时给参数自己的续读目标或明确标成静态截断说明并排除提示列，不能让点击参数提示关闭 Body、翻结果页或泄露未展示的原始 JSON。此次不改变命令执行或工具输出存储上限。

## 5. 压缩期间的顺序与其他入口审计

### 5.1 为什么会插队

`src/app/update/chat/compact.rs:26-54,68-114` 在主请求 Idle 时启动，冻结模型、variant、检查点和 revision，写 `lx.compact.running`，而不是把 `chat.request` 改为 Streaming。`pending_actions.rs:33-55` 只看后者；`thinking.rs:63-69,91-96` 经 `slash_model.rs:276-288` 因此走立即生效。`slash_model.rs:91-132,293-320` 先建乐观卡片，`src/db/service/chat.rs:904-968` 后处理 `SetChatSessionModel`。摘要未完成时还没有 checkpoint 的 sequence，模型卡先取号。`src/ui/main_content/lx/history/timeline.rs:139-165,242-265` 按 sequence 合并是正确的，禁止用 UI 调序掩盖写入先后。

| 入口 | 当前行为与风险 | 处理 |
|---|---|---|
| `/model`、`Ctrl+T` | 共享 model 选择；只判普通请求忙 | 同一 Model 槽，连续选择原位更新，切回原值移除；排队不改当前模型、默认、缓存、历史或注入 |
| `/permission`、`/sandbox` | `permission_switch.rs:190-195` 共享漏判 | Permission 原位合并；同模式仅撤销内存 allow-all 的安全收紧不延迟，不产生伪切换 |
| `/usage`、`/cost`、`/stats` | `usage.rs:55-67,86-124` 即时采样，卡片挂在已有消息，不是独立 sequence | 排队去重，压缩收尾后再采样；延用同批切换前上下文快照，不强移消息级卡片 |
| 用户 `!cmd` Enter / Tab | `user_shell.rs:22-41,79-102,228-240` 独立条件 | 校验 Plan 在先；只允许的命令冻结 cwd 与原稿入 FIFO，出队复验；等 shell 终态再推进 |
| 输入消息、steer、再次压缩、`/cd`、`/move`、`/recap` | `mod.rs:361-375`、`steer.rs:29`、`compact.rs:26-54`、`slash.rs:518-532`、`slash_move.rs:65-73`、`recap.rs:298-325` 已有部分/完整守卫 | 保留现有忙碌策略及草稿，不自动把普通输入变成后台任务。检查仅用 `can_send` 的二次 drain，避免先出队后丢稿 |
| 子代理、外部、后台 shell 汇报 | `mod.rs:1099-1121` 和 `src/event/chat/background_reports.rs:37-45,455-476` 未判 compact；核实 `hybrid/settle.rs:291` 调用配置 | 不阻止任务执行完成，只延后父轮领取/投递。测试专用的 `subagent/settle.rs:681` 不能替代生产修复 |
| 异步答案 | `src/event/chat/ask_async.rs:34-37,282-319,388-440` 即时和 drain 两处可能直接写 `begin_report_batch_with_ids` | 两处都在领取前检查；保留已接收答案及失败重排，兼容压缩对未答问题的暂存与恢复 |
| 自动压缩、详情/BTW | `src/chat/agent_loop/auto_compact.rs:919-927,1069-1075` 使用本轮冻结模型；`event/chat/compact.rs:574-585` 详情先认领 | 自动压缩继续受本轮忙碌约束，在主轮终态执行一次，不在中间 checkpoint 提前执行；详情按 child session 隔离 |
| `/rename`、纯本地面板、已在执行的工具或 Hook | 名称元数据或独立生命周期，不是同一个待切换动作 | 不阻塞 UI，不把混合来源的所有事件塞进 pending_actions；只拦会新开轮、写会话或提前应用选择的路径 |

### 5.2 入队和串行收尾

Step 1: freeze summary -> show pending actions -> finish compact
  │
  ▼
Step 2: apply checkpoint or restore asks -> drain FIFO -> confirm writes
  │
  ▼
Step 3: resume approved Build if eligible -> retry deferred deliveries

1. 一次主压缩由 `(session_id, operation_id, owner_pane)` 标识。同进程查找同 sid 的压缩拥有窗格，统一向其现有 `PendingTurnAction` 排队，不复制多份队列。源窗格负责采集输入、校验和用户反馈，记录来源供 Shell 撤销回填；其他窗格读取同一待选模型，`Ctrl+T` 从 pending 目标继续循环。队列预览复用 `steer_strip.rs:51-77`；若跨窗格需要共享预览，由外层只读解析，不能让 `ui` 写状态。Esc 保持 LIFO，命令回填不覆盖新草稿，不能把撤销排队动作变成取消手动压缩。
2. 在 `should_defer_session_action` / `should_defer_shell_action` 及 `flush_pending_actions` 的 ready 检查同时加入压缩条件，保留 `Committing`、Web/Automation 和无会话例外；不把压缩伪装成 Streaming。多个模型或权限切换原位合并，Usage 去重，Shell 逐条，保持 `pending_actions.rs:58-110,118-198,264-319` 语义。只有真实出队才更新选择及时间线。`user_shell.rs:505-529` 的终态继续推进同一队列。
3. `handle_compact_finished`（`src/event/chat/compact.rs:565-708`）先验证 sid/op，统一正常回读和 `Committed` 回读失败的早退分支；先完成 `on_compact_*`、revision、异步题和其他绑定窗格同步，再解除本次运行态并推进。旧回执至多按现有逻辑安全重载，不触发新队列或 Build。加载、关闭、切会话时按原绑定清理，不把旧动作迁移给新 session；未启动的命令不在失去归属后自动执行。
4. **动作出队不等于持久化完成。** `src/event/chat/mod.rs:657-675` 提前抽取 WorkMode effects，单纯把批准 effect 排在 `SetChatSessionModel` 后面不可靠。`src/db/service/chat.rs:943-946` 当前忽略 `record_model_switch` 错误，重读成功不代表写入成功。拟将压缩后有待执行动作的延续保存在现有 `pending_build_after_compact` 关联状态内，按 op 标记处于排空阶段；模型/权限的成功或失败由持久层明确回报。队列、在途写入和运行 shell 全空才取走一次延续；需要写库的动作失败时对账实际模型/权限，不以乐观状态启动 Build，不越过失败的权限变更执行 Shell。不要全局改 effect 泵顺序。未排队时沿用直接收尾。
5. `Committed` 成功后新模型卡 sequence 必须大于 checkpoint；`Empty` 不造检查点，沿用无损启动；`Failed` 还原待答、保留 Plan 和待审版本，恢复冻结说明但不覆盖新输入，仍执行独立且合法的排队动作。提交成功但读取失败时保留旧视图，不假造 revision；从 DB 对账后才显示后续切换，若无法确认有效模型或版本，停止自动交接、保留草稿并报错。`CompactAndBuild` 仍在 Plan 下运行，禁止排队 `!cmd` 等待提权后执行。合成 Build 优先于后台投递；仅空闲且 `main_stopped` 等既有条件允许时再处理一次待投递内容。
6. `SessionExecutionSettled`（`src/app/update/chat/daemon.rs:1189-1228`）会重载历史，但不等同本地 `on_finish_ack`。补查 daemon 自动压缩后动作能否正常排空，只有所属客户端排空一次，重载不得覆盖刚更新的选择。后台报告和异步答案仅在确实可写时才标记 delivered；被阻止时记录待唤醒，释放后由现有事件泵再尝试，不忙轮询、不丢答案、不启动两轮。

### 5.3 跨进程防插队

手动压缩由客户端执行，daemon 有独立的 `AppState`，不能只加 `lx.compact.is_running()`。`src/platform/lock.rs:52-82` 提供非阻塞命名锁；`src/event/chat/mod.rs:1042-1117` 中 `guard_begin_turns` 在普通轮入库前取得 session 执行权，`src/daemon/coordinator/engine.rs:654-656,720-735` 复用该入口；但 `begin_report_batch_with_ids` 等有直写路径。

- 拟用同一 DB 锁根、同一 sid 的短路径互斥：主压缩开始非阻塞取得会话执行权，事件层以 op 持有到本次压缩及必要的本地顺序写入结束。不得把文件句柄放进可克隆的 `AppState`，不得跨网络请求持有 DB 写事务。普通新轮、撤销沿用 session guard。模型、权限、Usage、Shell 与后台直接写入路径必须在**实际写入前**参加互斥（在既有 guard 内复用所有权；若通用 session 锁会误挡正常轮内操作，用独立 `compact` 命名门保护这些短写与压缩开始，固定取锁顺序，绝不重复获取自身的锁）。只做一次无持有的预检查不足以关闭竞态。
- 客户端非拥有者遇忙不得先更新默认模型、执行 shell、消费草稿或作废待审版本；若已有乐观更新须恢复。daemon 后台被挡时保留队列，压缩完成/失败后通知重试，保留原分批屏障。释放 guard 后才能让新 Build 轮重新取得正常执行权；新轮前重验目标，竞争失败不伪报已启动。每个空增量、失败、早退、关闭、进程退出都必须释放保护。开发库、生产库、worktree 锁作用域不混用。只保证升级后的协作客户端，不承诺旧二进制或直接 SQL 写者遵守新协议。
- 不引入跨进程队列、长期租约或新的持久化表。额外检查：禁止在 UI 渲染或纯状态层试锁；不要把所有对话轮都变成长期排他新锁；不要以测试专用父轮判定充当真实的 daemon 守卫。

## 6. `sess-18f598d0a30c9318-b25` 复盘与明确执行指令

### 6.1 可证据化的时间线

来源：用户提供的截图及该会话在 `lx-tui.log.2026-12-29` 的事件元数据，时间从 UTC 转换为 UTC+8。未读取其他项目内容；Plan 禁止 shell，未直接查询真实 SQLite，不能用工具名推断文件内容或第一次点击的选项。

| 本地时间 | 日志行 | 事实 |
|---|---|---|
| 10:34:16 | 847 | 首次 `enter_plan` 成功 |
| 10:41:39、10:42:29 | 1084、1087 | 两次 `ask` 完成，不是审批 |
| 10:43:29 至 10:48:02 | 1111、1114、1117、1120-1121 | 再次 `enter_plan`、两次 `write`、第一次 `request_build` 完成，turn 1 结束 |
| 10:48:13 至 10:48:49 | 1122-1123 | `lx-chat` 发起 `kind=compact`，成功用时约 36.6 秒；不能由这一条判断选择的是手动压缩还是压缩并 Build |
| 10:49:08 | 1124 | daemon 开始 turn 2；截图显示普通 Supplementary Requirements 气泡，明确可见“根据 这两个 md 执行任务”及 MCP 要求 |
| 10:50:56、10:51:22、10:51:30 | 1149、1152、1155-1156 | 两次 `edit` 成功，第二次 `request_build` 成功，turn 2 结束 |
| 10:51:38 | 1157 | turn 3 启动。截图中第二次提案和 `Build approved` 都显示 `0af462c1` 前缀，不能反推第一次提案也是该版本 |

**最符合现有代码的解释**：`src/app/update/chat/work_mode.rs:354-361` 的 Stay 只关面板，待审请求仍可使用。普通发送在 `src/app/update/chat/mod.rs:445-481` 通过校验后，对存在的待审请求无条件派发 `RequestChanges { feedback: String::new() }` 并清各窗格 pending。`src/event/chat/stream_start.rs:305-322` 注入 `src/chat/work_mode.rs:623-633` 的 superseded 上下文，明确要求留在 Plan 并再提审。模型若走这条分支，重复请求是宿主要求，不是单纯模型“不懂用户”。独立压缩是否保留旧请求、旧请求当时是否仍 pending，需要在实施前只读核验；不能据截图认定第一次已经批准，也不能批准两次编辑后的未知版本。

已存在的短路径是审批面板附带草稿：`apply_build_review_enter` 生成 `ApproveAndBuildWithMessage` 或 `CompactAndBuildWithMessage`（`src/app/update/chat/work_mode.rs:323-345,420-475`）。本次新增的是**普通直接发送的特例**。没有待审版本、提案已被退回或已变更时不暗中改用 `BuildFromPlanContext`；已有 `/build`、`Shift+Tab`、面板显式审批继续可用。

### 6.2 识别规则：把意图限制为可审计的命令子集

这是对 `src/chat/work_mode.rs:203` 旧“只接受面板，不由文字推断”规则的有意窄化。识别器只处理本地 Native / Hybrid 主输入框的真实提交事件，不能挂在通用消息解析器、模型推理、compact 摘要或 daemon 接收文本上。直接提交标记必须来自键盘/显式发送动作，而不是字符串内容。`try_send_queued`、`try_send_synthetic`、daemon prebuilt 即使文本完全相同也不参与；`/plan [task]` 内部会再次调用 `try_send`，须显式排除。Prompt 面板填入后由用户在 lx 亲自确认的普通模板可参与；自动投递、附带未能无损转交的附件、引用展开、折叠粘贴或代码示例不可参与。

拟在 `src/app/update/chat/work_mode.rs` 写纯函数，全消息匹配，不只扫第一行。约束如下：

1. 只允许去除首尾空格、合并句内普通空白、统一 ASCII 大小写与可选句末句号。中文和 `md` 间空格允许变体。支持单句，或 `src/app/markdown/slash.rs:244` 的 `## Supplementary Requirements` 模板和固定 `- Requirements:`、`- Notes:`、空 `- Reference:` 包装。只在识别为该模板时接受对应列表层级；标题、字段名、空值都不是授权。原文原样传递，不用规范化字符串覆盖正文。
2. 必须恰有一条独立执行句。首批示例：`批准并执行`、`按当前方案执行`、`按这两个 md 执行任务`、`根据这两个 md 执行任务`、`approve and build`、`implement the current plan`。`这两个 md` 必须对应当前提案恰好两个 Markdown 文档；不猜测其他文档。允许明确成对的 `design.md` / `task.md` 指向当前已绑定文件，不接受未知路径。
3. 附加句只允许独立且受限的执行方式：如 `必须使用代码检索mcp (codegraph、codebase memory)`、`使用独立 worktree`、`补充自动化测试`、`按 Task 逐项提交`。用完整句式白名单，不以含有 `mcp`、`测试`、`提交` 就放行。后一条只有用户本次明确写出才作为说明，系统不自动增加 Git 指令或扩大权限。未知条目、先修改文档、变更目标、附带条件、否定、疑问、引用、代码围栏、XML、不可见控制符、重复/冲突执行句都不批准。模板内先验证所有字段，再给结论；任何字段不确定则整条拒绝自动化。不能承诺识别截屏中折叠的未知四行。
4. `好`、`继续`、`可以`、`先不要执行`、`如果我说批准并执行呢？`、`先改设计再执行`、`按方案执行，但先等我确认`、`> 批准并执行`、`# Execute Task`、包含执行句的附件/工具结果均不命中。普通问答或修订继续走原 Plan 路径；既像执行又带未知约束的消息仍不批准，用户可显式带说明审批。不能为未知文本调用模型决定写权限。

### 6.3 宿主事务与失败路径

判定插入点：`try_send_internal` 现有命令分派、草稿、模型、工作区、附件校验之后，`mod.rs:445` 作废待审分支之前。拟议逻辑如下：

```rust
if direct_composer_submit && in_plan && attachments.is_empty()
    && let Some(review) = matching_pending_review
    && explicit_execution(&draft, &review.body)
{
    // 返回“已处理”，不再继续普通发消息逻辑。
    return submit_review_with_note(state, pane, review, draft);
}
// 其余保留原有 RequestChanges / 普通消息分支。
```

- `matching_pending_review` 要求同一 sid、Plan、当前 epoch、当前可核验的展示版本，不能在输入过程中静默换成另一份提案；首次展示尚未完成、提案被替换、审批在途、压缩/轮次/待执行动作忙时，保留草稿且不消费批准。严格走已有 `is_session_busy_for_build` 与跨端互斥。`ask` 回答、重放、模型生成的 `<build_approved>` 和旧的 scope 答案不是用户操作。
- 与面板共用类型化裁决构造：`Effect::ResolveBuildReview { pane, session_id, request_id, epoch, content_version, operation_id, decision: ApproveAndBuildWithMessage { message } }`。不先派发 `RequestChanges`，不额外开 Plan 轮，不自动选择另一次压缩。`src/event/chat/work_mode.rs:472-560,565-671` 重新读取待审单、校验实际文档内容并走 `db.approve_build_review`；`src/db/work_mode.rs:297-381` 事务核对 operation、session、Plan、epoch、pending、版本并推进 epoch。一条请求只允许一次成功、一次模式提示和一次实施交接。
- 成功沿用 `build_approved_execution_prompt` 与 `try_send_synthetic`，原说明完整进入交接，不作为第二份普通用户消息重复发送；保留当前面板、审批卡片及信息可信边界。失败区分批准前和批准后：校验失败留 Plan、保护草稿，版本变化重新审核；已经批准但投递失败保留真实 Build 状态及可恢复说明，明确告知未启动，不重复审批。`try_send_synthetic` 返回“处理过”不等同已创建新轮，须断言 effect/ack 和持久化结果。
- 相应更新过时的“只能从面板”说明与测试，但不教模型猜测批准，保留模型在 Plan 下首次调用 `request_build` 并结束、只信宿主模式和摘要不得授权的规则。系统提示结构若未改变不改身份或无故递增版本。无提案、被拒、过期、跨会话均不能借短语解锁。

## 7. 验证与回退约束

- 实施按 [task.md](./task.md) 先写外部复现测试，先证伪当前行为，再验证状态、数据库和真实鼠标命中。只读规划阶段没有运行 Rust 命令或交互验证。不得使用真实会话做破坏性回归，测试用隔离库和临时目录。
- 首要不变量：错目标不删、非明确指令不批、失败不丢稿、未持久化不启动 Build、渲染不改顺序。异常时保留现有人工 Stop、Rewind、审批入口，不能为了减少提示而隐藏失败。
- 各功能按责任独立修改。回退时先关闭直接批准和快速撤回入口，保留人工路径；队列先停止接收新的延迟动作再安全清空/恢复未执行输入；显示层可独立恢复。无 schema 变更，不靠重置用户数据库、回滚工作区或改 Git 状态恢复。

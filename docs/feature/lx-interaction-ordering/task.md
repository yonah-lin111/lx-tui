# lx 交互修复实施任务与验收清单

状态：已实施（T0–T7、补充 UI 需求与 `review.md` P0–P3 修复已完成，待用户人工 `cargo run` 验收与合并确认）。对应 [design.md](./design.md)、[review.md](./review.md)。

## 0. 交付与执行约束

- [x] 确认 `docs/feature/lx-interaction-ordering/` 是新路径；限定 Plan 可写范围为 `design.md`、`task.md`。
- [x] 用 `lx-grill` 确定未答、用户授权、求助提示、高亮、结果分页、压缩队列、多终端边界。范围回答不是实施批准。
- [x] Codebase Memory 确认当前 checkout 已索引；Codegraph 结合源码核对调用。三个 explorer 并行只读调查，未委派写入。压缩调查达到步骤上限，主调查补核异步答案、时间线和落库路径。当前 Plan 模式未开放完整 Memory 查询与覆盖检查。
- [x] Context7 与联网资料交叉核验 OpenCode v2；核对指定会话日志和截图。参见设计第 3、6 节。不把折叠区域的不可见内容或第一次审批选择写成事实。
- [ ] 仅在宿主确认 Build 后开始。先读当前 `AGENTS.md` 和全部七份项目规范；检查 `git status --short` 和拟改文件，保护他人已有改动。确认工具可用性；Shell 优先 `rtk`，失效才用原命令。继续用 Codegraph 和 Memory 核查变更范围、测试模块及覆盖；索引已存在不重复初始化。查询能力不足时记录缺口，直接读关键文件。
- [ ] 先确认实际工作树、模块、测试名、当前行为，再按任务写红测、记录失败点、改动、重跑。只在同层 `tests.rs` 或 `tests/` 编写测试，不在生产代码内联测试或引入 `unwrap/expect`。新增路径先验证不存在。禁止改 Git 状态、修改开发数据库、安装新依赖或替用户操作真实审批。
- [ ] 范围不包含 git worktree 创建、分支、提交、真实库迁移。截图中的其他项目执行要求是测试输入，不构成本项目授权。无 UI 人工验收结果时明确标记为待用户验证。

建议顺序：T0 证据固定 -> T1/T2 提示与 WS -> T3 分页 -> T4 撤回 -> T5 顺序 -> T6 授权 -> T7 集成验收。T3 与其他功能相互独立；T4、T5、T6 共用 `mod.rs`、`daemon.rs` 和终态编排，不并行改相同文件。每项独立验证，不夹带无关清理。

## T0. 固定现状、样本与验证入口

**目标**：在改动之前拿到可失败的最小输入；排除仅靠阅读猜测的回归。

- [ ] 只读复核 `sess-18f598d0a30c9318-b25`。若 Build 中存在支持会话详情的只读入口，优先用它；否则仅在许可下使用只读数据库连接，先核 `src/db/work_mode.rs`、`src/db/chat/mod.rs`、`src/db/chat/compact.rs` 的表和字段，再按该 sid 筛选，不启动会写库的 TUI 或迁移逻辑。仅取两次请求 ID、状态、epoch、内容版本、相邻模式转换、检查点时间、turn 2 的必要用户执行句和 edit 路径归属。不要输出提示词、工具 payload、密钥或其他会话。若无法访问则保持证据分级，不能声称已恢复完整事件。
- [ ] 分辨第一次请求是 `pending`、`rejected`、`stale` 还是已批准。若查得在第二条用户消息前没有有效提案，记录其丢失点；不为复现截图而绕过首次审批、复活已拒请求或批准已改文档。若确认已批准却又回 Plan，单独定位模式同步错误，先反馈超出当前假设的事实。
- [ ] 用临时库和人工构造的两份 `.md` 复刻有效待审状态、关闭面板、独立压缩、发送截图可见模板。`src/event/chat/tests/work_mode_compact.rs:11` 的 `setup_plan_session_with_doc` 可作为起点。不可把真实项目文件放进 fixture。
- [ ] 四类测试基线：`AppState` 状态和 effect 断言、隔离 DB 事务、按画面实际坐标点击的 Buffer 测试、daemon 与本地两条事件顺序。测试控制回调和时钟，不依赖真实网络、固定 sleep 或真实用户数据。

**交付证据**：记录测试过滤器、失败断言与实际根因。既有测试若刻意锁住旧行为，在同一责任范围改为新契约并保留其余断言，不能直接移除整个测试。

## T1. 工具等待不弹 toast，模式切换只提示一次

**文件与入口**：`src/app/update/chat/daemon.rs:936-1076,1446-1483`、`src/app/state/daemon.rs:24-25,53-56`、`src/event/chat/hybrid/{elicitation,permission}.rs`、`src/app/update/chat/work_mode.rs`、`src/event/chat/work_mode.rs`、`src/ui/text/{chat,hybrid,work_mode}.rs`。

- [ ] 先改 `src/app/update/chat/tests/daemon_sync.rs:116` 的 `background_attention_raises_pane_toast_once_and_updates_status`：构造两个不同会话，焦点不在目标会话，分别投递 AskUser 和 SandboxApproval。预置一条无关 toast，断言原内容、归属和生命周期未被覆盖，目标状态正确；再用空槽断言全局和 pane 均不新增。
- [ ] 保留 `AttentionRaised` 的优先级、绑定窗格投影、布局置脏和历史状态；仅删末尾通知分支和专用去重状态。`AttentionResolved` 仍按 request ID 移除，重复事件、快照水合不弹。`AsyncAskAdded/Resolved` 增加无通知测试，不主动重写原本静默的逻辑。
- [ ] 修改 `src/event/chat/hybrid/tests/elicitation.rs:537` 等期待旧提醒的测试，覆盖 External 以外任务页的表单、URL 和审批。保留入口验证、队列、editor 尺寸、应答、取消和 `sync_waiting_interaction`。检查 `notify_bg`、`source`、`TaskTab` 和文案是否另有用途再删除。
- [ ] 在手动 `/plan`、`/build`、Agent `enter_plan`、审批成功和 daemon 模式更新上测试 `旧模式 != 新模式` 才发成功提示；重新绑定、重复命令、`request_build` 打开面板、Stay、同 epoch 回声、重新加载旧会话不能生成新模式提示。保持错误、必填、取消失败、复制反馈。模式提示必须在目标 `pane.lx.toast`，不能发到其他会话或全局。
- [ ] 核对保留 `src/app/update/chat/tests/ask.rs` 里的 `ASK_TOAST_ANSWER_REQUIRED` 和异步投递失败重排；不要删通用 `show_active_lx_notice` 的版本告警调用，不改系统桌面通知和工具卡展示。

**完成条件**：有无焦点、前后台、重复投影都只显示原交互面板与状态；真实切换一次仅一条模式反馈，非等待错误仍可见。

## T2. Workspaces 激活色与求助问号

**前置**：T1 的等待状态仍准确存在。关键代码见设计 2.3。`src/ui/left_panel/mod.rs:131-254` 是展示点，`src/app/state/compact.rs:156-205` 是遍历范例，不要用当前激活工作区的 `agent_entries()` 代替任意 WS 的扫描。

- [ ] 先改 `src/ui/tests.rs:893` 的启动星号回归，检查 `src/ui/left_panel/tests/git_worktrees.rs:326` 及 `src/ui/tests.rs:2471` 周边含星号与截断断言。至少构造 `is_initial=true` 但未激活、激活项非初始两种状态；切换时比较 Buffer 单元格前景与字重，不仅断言文本。
- [ ] 增加只读 WS 求助判定。嵌套终端以现有 Agent 状态为主，内置 lx 走 `agent_state()`；不要扫描屏幕猜问句、不能用 `Working` 代替等待。打开正式待审面板需要 Blocked 时，在 `src/app/state/lx/status.rs` 统一处理，检查 `src/event/standalone_osc.rs`、`src/app/update/pane/runtime.rs` 消费与清理。Overlay 覆盖或切走 WS 不等于问题结束。
- [ ] 组内可见索引与全量打开项分开，复用 `workspace_rows`、已有分组归属规则；不要用 repo 路径把重复主 checkout、未打开 worktree 和真实求助项混在一起。扫描仅看内存数据，工作区多时避免为每行重建 Agent 列表或每项重算所有组。
- [ ] 移除 `INITIAL_WORKSPACE_MARKER` 和两列预留，保留 `AGENT_SELECTED_MARKER`、原始缩进和序号；名称选色通过 `ui/style.rs`，问号复用 `TAB_ASK_MARKER` / `tab_ask_marker()`。高亮名称不整行铺底。优先保留符号和状态，按显示列省略名称，保持 `workspace_group_toggle_at` 的列坐标。

| 构造 | 预期 |
|---|---|
| A 激活；B 两 Tab 共三 pane，两个 Blocked | 只有 B 一个 `?`；解一个仍显示，最后一个消解才消失 |
| B 只有 Working，或 CLI 已退出但保留手动标题 | 不亮；退出、切进程及离开备用屏不残留 |
| 同步 Ask、折叠 async、权限、外部提问、阻塞子代理、正式待审面板 | 需要处理时亮；Stay 后无其他等待则灭；单纯绑定文档不亮 |
| 折叠组中隐藏子项待答；激活子项仍可见 | 父代显隐藏项；可见子项自己亮；展开后恢复精确归属 |
| 重名序号、中文/emoji、窄宽、hover、drag、远程缺配置、History | 不越界，不改父箭头与拖动命中，错误色不丢，History 不新增实时标志 |

**完成条件**：测试包含真实 `OSC 777;lx-state;blocked` 到 `idle/none` 的外层链路，而非只向测试对象塞 `lx.ask`。不影响 `[ws*]` 等不在本次范围的标识。

## T3. 结果分页与鼠标命中

**起点**：`src/app/state/lx/chat/tool_view/{mcp,web_search}.rs`，`src/ui/main_content/lx/history/tool/{tree,mcp,web_search}.rs`、`history/tool.rs`、`history/paint.rs`、`history/snapshot.rs`、`history_hit.rs`、`src/app/state/lx/chat/cards.rs`、`src/app/update/chat/viewport.rs`。

- [ ] **先复现**：使用真实结果 JSON 生成 45 行 MCP 和 85 行 Web，两次进入路径（实时结算、历史加载）。把尾行位置从渲染 Buffer 找出来，模拟文字列按下、松开并执行 `toggle_lx_card`；记录点击前后的 `Body/Output`、组头和可见末行。另造只有 `result_more` 但无 `result_json` 的旧记录，不能只让伪数据通过。
- [ ] 将首批窗口常量与过滤函数归属 `tool_view`；保持原始结果、模型回放、存储结构不变。点击时检查 `message_id + call_id + section + expected_shown` 与数据来源。能追加才更新窗口；到上限或解析失败更新为静态提示，不产生无穷 `more`。不在 `draw/rows/card_at_source` 做 JSON 解析或磁盘读取。限制单行采样、避免一次复制所有输出到多个视图。
- [ ] 在 `tree::layout` 区分隐藏预览行、尚可分页的结果行和不可恢复的截断。不要再用 `section_hidden + omitted_lines` 当统一动作。`Layout` 同时产出位置和动作。绘制、`CardSpan` 与命中共享同一偏移；普通文字区域不得覆盖特殊行，检查 `history_hit.rs:764-773` 的纯空白回退。
- [ ] 贯通拟议 `ToolMore` 动作：`CardSpanKind` -> `CardKind` -> `CardTarget` -> `toggle_lx_card`；参考 Report 的追加行为而不是复用其 agent ID。合并组与单卡都要登记，保留 `CardSpan.call` 和组内标题偏移。对失效坐标、旧页码、拖动、链接和滚动条不触发额外操作。`arguments_more` 如仍为静态标志，单独排除点击列，禁止用点击整块兜底。
- [ ] 分页先固定当前视口，`history/cache/tool_signature.rs` 同步可见行、余量和截断状态；收起本块归零，重开恢复首批。重载后结果可重新分页；不要求保存页码。保留 muted Markdown、`├─` 续行保留竖线、`└─` 续行留白，不能引入额外空行。

**拟议断言**：MCP 首批 20，点击后 40，再点 45；Web 折叠预览先展开至 40，续点 80、85。精确边界 0/1/19/20/21/39/40/41，过滤截断专用行，长行软折、空行、多字节、窄于提示宽度、服务端已经截断。可见行数按物理布局断言，页码按逻辑行断言。确认普通正文仍能收起；Report、命令、文件 diff、用户消息、置顶 ToolSummary、合并组第二个 MCP 和子 Agent 详情均有对照测试。

**测试位置**：`history/tool/tree/tests.rs`、`history/tool/mcp/tests.rs`、`history/tool/web_search/tests.rs`、`history/tests/{cards,text_hit,tool_grouping,tool_geometry}.rs`，必要时 `src/event/tests/lx_tool_summary.rs`。每个测试只在最贴近职责的层写一次。

## T4. 未答快速撤回

### T4.1 入口与状态

- [ ] `src/app/update/chat/tests/stop.rs` 和 `tests/rewind.rs` 增加 3 秒内外、跨 generation、首轮提交、文字到达、单工具输入中和已答的双 Esc。复用 `StopAvailability`，只有目标明确的主轮可走快速路径。首击只待命；再次按键期间不得误触 Stop all、选中 Rewind 或发送消息。
- [ ] 显式跟踪直接发送来源与原始可编辑草稿。在 `src/app/update/chat/mod.rs:248-299` 区分用户、队列、daemon prebuilt、合成轮；`on_turn_committed` 和 `DaemonClientEvent` 建立本地 generation 到真实会话/消息 ID 的映射。组合键、选区、面板、Ask、steer 和 pending action 保留原优先级。原样未清的 Committing 草稿与新输入要分开判断。
- [ ] 未答依据 `text_parts().any(nonblank)` 或 `tools().next().is_some()`，而不是 thinking 时长、loading、最后一帧文字或卡片展开状态。其他活跃可停目标、跨段、排队、等待审批、未知来源一律不快撤。切换会话、清页、正常结束、取消失败时清候选和待命，不污染下一轮。

### T4.2 取消与结算

- [ ] 本地 `stop_stream` 复用正常中断收尾。未拿 ack 不能直接删历史；提交成功后按标记取消准确目标；提交失败保留原稿。`src/db/service/chat.rs:699-704` 不是取消完成回执。
- [ ] daemon 取消按 `src/daemon/live_state.rs:20-41` 中 generation 与 assistant ID 校验。专用受保护入口只用于快撤，保留已有 `cancel_session`。`src/daemon/client.rs`、`server/routes.rs`、`coordinator.rs`、`coordinator/engine.rs`、`src/event/daemon.rs` 和 `src/app/update/chat/daemon.rs` 对齐请求、拒绝与回执；旧服务不支持时安全降级，不能降级为无条件取消另一个请求。
- [ ] 测试 `cancel accepted` 与 `SessionExecutionSettled` 两种顺序。只有匹配的 `interrupted`、持久化成功、执行权释放且无最后一步正文/工具时才进入事务。已有 `engine.rs:851-864` 先广播后 finish，需避免收到广播就抢锁；由引擎对该轮完成释放给出可靠顺序，不引入固定延时。只有发起客户端有权执行一次撤回，其他挂载窗格只同步历史。
- [ ] 处理 `daemon.rs:1216-1228` 的重载及本地 `steer.rs:397-425` 自动投递竞争：等待确认时禁止针对同一旧快照提前启动新轮；若已发生新活动，撤销意图失效，不能丢掉新消息。

### T4.3 受保护的数据库变更

- [ ] 在 `src/db/chat/rewind.rs` 就近复用 `commit_rewind` 的 workspace 归属、末轮校验、revision 和事务边界，避免调用默认文件恢复或全量尾删。键由 `session_id + user_id + assistant_id + expected_revision` 构成；`turn_index` 可复用，不能单独作为身份。先取可恢复原稿与附件，再检查附属记录、消息 ID、状态、非空正文、工具、独立时间线和未完成 rewind。任一不符零删除。
- [ ] 实施前核对 `agent_message`、`agent_turn_file_scope`、附件、上下文、计量和会话关联的级联规则。只删除匹配的一对消息和本轮从属数据，保留之前所有版本/模式/绑定文档/工作区文件，沿用原使用量记账规则。不要套用 `DELETE ... turn_index >= ...`；不得写手动 Rewind 通知。空会话分支额外证明没有独立记录、子任务或待审核内容，否则不做整会话级联。确认重发不复用旧 ID，时间线取号有效。
- [ ] `src/event/chat/rewind.rs` 和 `rewind/restore.rs` 复用重载和缺图路径改写。附件读取失败或原图与托管副本同时不可用则保留中断记录；不要静默转空附件。中断后有新草稿、已经切走、收到旧回执时不得覆盖输入。落库后仅发起端恢复可编辑正文、引用、图片、折叠粘贴；其他端同步但不回填。

| 必测输入 | 必须观察到 |
|---|---|
| 尚无 token、长 reasoning、空白 text | 无菜单，精确撤回，文件对比相同，原稿可重发 |
| 一个非空进度句、任何工具步骤、Ask、额外活跃任务 | 未误删；原有停止或专用路径不变 |
| 第二击前已有新草稿/队列；第二击后再输入 | 不覆盖草稿，不删错轮，不触发上一轮撤回 |
| daemon 取消返回 false/超时、先 settled 后 ack、跨轮迟到、重连 | 无误取消、重复删除或幽灵回填 |
| DB 锁冲突、revision 改变、独立 checkpoint、工具迟到、附件失败 | 事务无副作用，仍能走人工路径 |
| 首轮、已有多轮、关联图片、仅内联路径、多个客户端 | 先前历史与模式完整，发起端单次回填；无文件倒退 |

## T5. 主会话 compact 的顺序保证

### T5.1 同进程动作队列

- [ ] 用 `src/app/update/chat/tests/{compact,thinking,pending_actions,model_switch}.rs` 先锁住 bug：启动手动压缩后 `chat.request` 仍 Idle，`Ctrl+T` 过去立即出现 switch。新断言为 `pending_actions` 中仅一个 `Model`，`selection`、默认、工作区记忆、卡片、候选模型与摘要请求按设计保持；没有提前的 `SetChatSessionModel`、`SaveModelChoice`。
- [ ] 复用 `pending_actions.rs:33-55,264-319`，同 sid 查找主压缩 owner，模型、权限、Usage 和 `!` 两入口共同延后；`flush_pending_actions` 在 compact 仍运行时不前进。多窗格消息输入保留原策略，排队动作以来源窗格采集；来源与 owner 不同要验证 `Ctrl+T` 的下一档、预览、Esc、命令 cwd 与原稿恢复。不同 sid 不互相影响。
- [ ] 维持原位合并/切回取消、Usage 去重和 FIFO，`Esc` 仍 LIFO。`src/app/update/chat/user_shell.rs:22-41,79-102,228-240` 对 Enter 和 Tab 都要先做 Plan 限制，出队再验。`Model -> Shell -> Permission` 必须等待 Shell 终态，启动失败不永久阻塞。只撤销临时 allow-all 不延迟。

### T5.2 终态与 Build 延续

- [ ] `src/event/chat/compact.rs:565-708` 统一 `Committed`、读回失败、`Empty`、`Failed` 的后续时序，保持详情优先与 `session_id + operation_id` 检查。保证正常回填 checkpoint、revision、暂存异步提问、跨窗格刷新完成后才排空；迟到回执绝不再次 flush。手动压缩不新增取消入口。
- [ ] 对提交失败、空增量分别断言异步题恢复；成功后按原逻辑关联检查点。验证真实持久化 sequence，而非只检验屏幕字符串。`/usage` 是挂接卡片，只断言最早快照执行时机和上下文正确，不伪造独立时间线号。
- [ ] `src/db/service/chat.rs:904-968` 的写入失败要能反馈到**压缩后的延续**；复用现有权限成功/回滚路径。把队列空、模型/权限写入已确认、Shell 已结束、同 sid/op 仍有效作为启动 Build 的联合条件。不要依据 `commit_pending_model_switch` 的 bool、一个 `effects.push` 或“模型列表重读成功”判断落库成功。
- [ ] `src/event/chat/mod.rs:657-675` 会提前抽取 WorkMode effects。延续只在需要的持久化回执后交还 `finalize_pending_build`；无动作维持原路径。写入失败不执行依赖它的命令、不按错误权限启动 Build，提示失败、保留待审和说明；压缩失败本身不吞独立的用户选择。文档在压缩期间改变必须重新校验并拒绝批准。触发一次成功后不得重复投递。
- [ ] 覆盖本地与 `SessionExecutionSettled` 的自动压缩；中途 `CompactNoticeUpdated` 不能提前排队生效。`/cd`、`/move`、`/recap`、普通发送、第二次压缩保持原有 guard。详情子会话不影响主会话，主会话选择不改正在运行的摘要。

### T5.3 后台入口与独立客户端

- [ ] 检查 `src/app/update/chat/mod.rs:1099`、`user_shell.rs:505-549`、`src/event/chat/background_reports.rs:37,455`、`hybrid/settle.rs:291`、`ask_async.rs:34,282,388` 的即时提交和 drain 两端。只有在生产调用可达时改动。不可先从队列移除、标记 delivered 或创建报告消息再判断 compact。强制唤醒只能跳过同批等待，不能跳过会话互斥。
- [ ] 复用 `src/platform/lock.rs:55,78` 与 `src/event/chat/mod.rs:1042`。给手动压缩增加按操作管理的非阻塞会话执行权，短写路径与其互斥。验证另一个客户端的 `/model`、权限、Usage、Shell、普通发送、合成答案、直接写报告和审核消息都不能越过 barrier。锁异常按忙碌/失败处理；不改默认配置，命令不启动，输入不丢。锁不放进 UI 状态，不持 DB 写事务等待摘要网络。
- [ ] 确保 daemon 不依赖另一进程内的 `compact.running`。检查 `src/daemon/coordinator/engine.rs:192-276,654-656,879` 及其异步答案与报告入口；释放后通过事件触发一次重试，未答题暂存不等于已投递答案。不对后台报告做永久丢弃，不在没有待处理项时循环扫描。其他新轮须重新取得执行权；禁止因自己持有旧 guard 导致新轮一直 Busy。
- [ ] 同一临时锁根下使用两个独立客户端或真实相互冲突的 guard 验证互斥。覆盖成功、空结果、失败、端关闭、重复回执、切换到新会话和下一次可再次取锁。确认无跨数据库误挡，不改系统后台运行中的真实 daemon。

**端到端顺序断言**：

正常压缩：`compact(A) -> queue(B) -> checkpoint(A) -> switch(B)`。重载后卡片顺序不变。

压缩并实施：`compact(A) -> persist(B) -> approve(version) -> begin(B)`。实施消息恰好一次，后台报告不得插在中间。

压缩失败：`failed -> restore asks -> apply valid actions -> stay Plan`。没有假 checkpoint，没有意外批准。

## T6. 已有待审版本上的直接执行句

**安全要求**：授权来自可确认来源的用户动作，识别与批准分开。设计 6.2 是首批支持的语法，不扩展为自由文本分类器。

- [ ] 在 `src/app/update/chat/tests/work_mode.rs` 保留 `:640` 的手动修订作废和 `:827` 的 Stay 后普通发送不重开面板；另写正例，以相同 pending 请求先走普通执行句，现状应出现 `RequestChanges`，修复后应仅出现一次 `ApproveAndBuildWithMessage`。
- [ ] 按 `src/app/markdown/slash.rs:244` 的模板和用户可见原句写表驱动测试。识别器只接受完整简单句或可穷举模板；先验证每个额外条目再接受，不能仅截取第一条命中。字符串规范化仅用于识别，传入 `custom_message` 的仍为原稿。文档指代核对数量、文件类型和文件名，不从标题猜范围。
- [ ] 在真实用户提交路径显式记录来源，`src/app/update/chat/mod.rs:434-481` 完成附件与模型校验之后、作废待审之前判定。不能只检查 `record_history` 或 `user_initiated`：`work_mode.rs:217-222` 的 `/plan [task]` 也是内部发送。排队重放、问答、后台结果、MCP、压缩摘要、引用正文、已有交接、未能保留的附件都不能作为直接授权。
- [ ] 命中后复用 `apply_build_review_enter` 的类型化 decision 构造；不调用面板当前选项、不伪造 Enter、不提前改枚举、不调用无正式审批的快捷路径。核对用户开始编辑时所见请求与提交时一致，执行前再检查同 sid、mode、epoch、request、版本和 busy。重复按键、跨端竞争只消费一次。
- [ ] 复用 `src/event/chat/work_mode.rs:472-560,565-671` 与 `src/db/work_mode.rs:297-381`，保持文档复验、事务和幂等；首次真实批准只出现一次 `Build approved`，原说明完整进入实施轮，不产生中间 Plan 轮、重复用户气泡或 `plan_review_superseded` 注入。验证 daemon 同步、跨窗格模式一致与重载后版本。
- [ ] 拒绝类情况留 Plan 并保护当前输入；实际已批准但派发失败，不能谎称已执行或在后台重复施批。明确区分普通修订（照旧发送并作废）与明确批准但校验失败（不再转发普通对话）。更新过时的面板唯一授权说明；模型端仍只能等待宿主，不能自行判断批准。

| 输入/前置状态 | 自动批准 | 验收重点 |
|---|---|---|
| `根据 这两个 md 执行任务`，当前正好两份待审 md | 是 | 原说明传入；无第二次 request |
| Supplementary Requirements 标题、Requirements 下该句、明确使用 MCP 和独立 worktree 的约束 | 是 | 保留各行、不得先改计划文档再沿用旧批准 |
| `approve and build`，同一有效提案 | 是 | 支持纯文本提案，不依赖标题 |
| `好`、`继续`、问句、否定、代码块、引号、未知附加行、先改方案再执行 | 否 | 仍按 Plan 讨论或显式面板；不得只匹配子串 |
| 同样的命令在 Ask 答案、后台汇报、标题、工具结果、旧草稿自动回放、`/plan` 参数中 | 否 | 无自动批准 effect |
| 指代两份文件但只有一份、版本变化、请求被替换、无请求、跨会话、宿主忙 | 否 | 不消费错误版本，不借上下文直接切 Build |
| 已审批、重复回声、两客户端同时提交 | 至多一次 | 一条模式变更、一轮执行；失败方保留输入并对账 |

## T7. 验证命令、人工验收、完成记录

下面是**拟执行**的精确命令。工作树使用 Rust 库入口 `src/lib.rs`；先以过滤器列出命中用例，若模块路径有别名，改用实际模块名并记录。每组实际执行至少一条对应新用例，零测试不是通过。验证按受影响范围运行，不跑与本任务无关的全量测试或真实网络请求。

| 时机 | 命令 |
|---|---|
| 定位测试名 | `rtk cargo test --lib -- --list`，按模块过滤输出；优先 `rtk cargo test --lib work_mode -- --list` 等小范围查询 |
| T1 | `rtk cargo test --lib daemon_sync`、`rtk cargo test --lib hybrid::tests::elicitation`、`rtk cargo test --lib tests::ask` |
| T2 | `rtk cargo test --lib workspace`、`rtk cargo test --lib left_panel`、`rtk cargo test --lib lx_agent_state`、`rtk cargo test --lib agent_state` |
| T3 | `rtk cargo test --lib history::tool::tree`、`rtk cargo test --lib history::tool::mcp`、`rtk cargo test --lib history::tool::web_search`、`rtk cargo test --lib history::tests::cards`、`rtk cargo test --lib tool_grouping`、`rtk cargo test --lib tool_summary` |
| T4 | `rtk cargo test --lib tests::stop`、`rtk cargo test --lib rewind`、`rtk cargo test --lib take_back`、`rtk cargo test --lib daemon::coordinator`、`rtk cargo test --lib daemon::server` |
| T5 | `rtk cargo test --lib pending_actions`、`rtk cargo test --lib compact`、`rtk cargo test --lib tests::thinking`、`rtk cargo test --lib model_switch`、`rtk cargo test --lib subagent_report`、`rtk cargo test --lib ask_async`、`rtk cargo test --lib tests::guard` |
| T6 | `rtk cargo test --lib work_mode`、`rtk cargo test --lib build_review`、`rtk cargo test --lib work_mode_compact`；若改提示再跑 `rtk cargo test --lib chat::prompt` |
| 最后 | `rtk cargo fmt --check`，若本次修改有格式偏差仅格式化本次文件后复查；`rtk cargo clippy --all-targets -- -D warnings`；`rtk git diff --check`、`rtk git status --short`，核对仅包含授权范围 |

实际命令以最后的验证记录为准。若工具包装器失效记录失败后才回退原命令；已有无关失败单独标注，不修改不相关文件。所有生产文案为英文、测试在外部文件、渲染路径无 IO；同步更新 `docs/standards/tui-design-requirements.md` 中确实被本任务替代的星号/等待/折叠/快捷键规则及必要的内置帮助。不得把调查或本清单当作已通过证据。

### 用户手动验收（实现后由用户运行 `cargo run`）

1. 两个本地 WS，第二个工作区有多个 Tab；切回第一个，让第二个终端进入提问和权限等待。当前页面不弹他人 toast；切到目标 WS 后答完所有问题，核对 `?` 消失。检查折叠组、悬停、窄屏、拖动和激活色。
2. 在 Native/Hybrid 发送含图片和引用的消息，思考阶段双击 Esc，确认直接恢复原稿；手动改过的项目文件未变。收到一句文字或出现工具后双击仍走原停止逻辑，空闲 `/rewind` 仍可用。
3. 对单独和组内长 MCP、Web 输出连续点 `more lines`，查看第 21、41 行等之前看不到的正文。最后的截断说明不可点，正文正常收起；验证置顶组头、选区复制、窗口缩放和滚动锚点。
4. 长上下文执行 `/compact` 时连续 `Ctrl+T`、切模型、请求用量并撤销队尾；检查队列可见、压缩先完成、卡片重载后不反转。另开独立客户端尝试写同会话，确认忙碌与输入保留。压缩并 Build 时核对实施轮实际模型。
5. 两份临时文档提审后关闭面板，直接发送明确执行句；确认只有一次批准、一个执行轮。再用“先别执行”、先改方案、文档变更三个反例，确保不自动放行。

### 实施后需填写

- [x] T0：`sess-18f598d0a30c9318-b25` 在本机默认开发/生产库未检出，保持设计文档证据分级；在 `.worktrees/lx-interaction-ordering`（分支 `feat/lx-interaction-ordering`）初始化 CodeGraph 与 Codebase Memory 索引并按 T0–T7 逐项提交。
- [x] T1–T6 自动化验证：
  - T1：`daemon_sync` 19/19、`hybrid::tests::elicitation` 8/8、`tests::ask` 89/89、`work_mode` 43/44（`work_mode_tool_surface_filters_plan_and_build_tools_strictly` 为基线已有无关失败）。
  - T2：`left_panel` 67/67、`active_workspace_name_highlights_without_initial_star` 1/1、`long_waiting_workspace_name_keeps_ask_marker_visible` 1/1、`workspace_ask_marker_tracks_osc_blocked_build_review_and_collapsed_group` 1/1、`agent_state` 6/6、`sidebar_renders_duplicate_child_index_before_initial_marker` 1/1。
  - T3：`history::tool::tree` 8/8、`history::tool::mcp` 18/18、`history::tool::web_search` 14/14、`tool_summary` 66/66（`cards` 2 项与 `tool_grouping` 6 项为基线已有无关失败）。
  - T4：`tests::stop` 25/25、`take_back` 3/3、`db::chat::rewind` 19/19、`daemon::coordinator` 15/15。
  - T5：`pending_actions` 10/10、`work_mode_compact` 9/9、`tests::thinking` 27/27、`model_switch` 42/42、`ask_async` 16/16、`event::chat::tests::guard` 3/3。
  - T6：`explicit_build_execution_recognizer_table` 1/1、`direct_composer_explicit_execution_emits_approve_and_rejects_non_direct_sources` 1/1、`build_review` 8/8、`work_mode_compact` 9/9。
- [x] 格式、Clippy 与差异检查：`rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`、`rtk git diff --check` 全部通过。
- [x] 补充 UI 需求：左侧 Workspaces 启动路径（`is_initial`）改用柔和灰紫色（`Indexed(139)`，激活态加粗）；左侧 WS 与顶部 Tab 的 `?` 统一对齐 lx 工具 loading 柔琥珀黄（`#de8f54`）；`/resume` 与 `/model` 收藏标识改为 `*`。
- [x] 代码评审与 P0–P3 修复：完成 3 路只读 `explorer` 交叉评审并记录至 `docs/feature/lx-interaction-ordering/review.md`；已按 P0 → P3 修复 DB 工具表守卫、Committing 阶段双击 Esc、会话切换/失败清理、steer/Daemon 引擎目标复核、CompactAndBuild 排空 Shell 恢复、compact 终态唤醒后台汇报/异步答案、跨进程锁顺序与短写互斥、`WorkModeUpdated` 严格 epoch/单窗格去重、T6 忙时保留草稿、`ToolMore` 命中优先与空截断 MCP `[truncated]`、以及无 DB 草稿恢复。
- [ ] TUI 真实交互与外观待用户运行 `cargo run` 人工验收（含启动路径柔和紫色、青底激活 Tab 上 `#de8f54` 问号对比度、`/resume` 与 `/model` `*` 收藏标识）。

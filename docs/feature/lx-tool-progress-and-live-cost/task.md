# lx 工具可靠性、重复读取与费用同步执行清单

> 基线 `6b0561e2` · 2026-12-27 · [设计、现场数据和关键代码](design.md) · [代码评审报告](review.md)
>
> **当前状态：已完成 T1–T6、Shell 卡片视觉打磨、热缓存 `micro_compact` 保护、CLI 实测及 Review P1–P3 修复**（分支 `feat/lx-tool-progress-and-live-cost`）。待用户最终确认是否合并回 `dev`。

## T0 · 已完成的调查与决策

- [x] 读取项目规范；使用 Codegraph 和 Codebase Memory 检索符号、调用链、索引覆盖。3 个只读 explore 各查 1 个会话；主线交叉核对关键记录、计费与客户端同步。
- [x] A：35 次工具，6 条 `failed`，另有 3 条 `completed` 但退出 1。逐项核对参数、失败层级和恢复动作，见 [设计](design.md) §2。
- [x] B：按 `runtime_epoch`、进程号和来源调用匹配 5 条报告，2 成功、3 次命令退出 101；确认 3 条失败的输出证据、时钟偏差与尾部截断。
- [x] C：区分 74 次实际变更、等待人工、失败后重试、末两段 93 次只读；区分 378 次主工具调用、393 笔主请求、60 笔未定价子请求。
- [x] 联网核对 Codex 0.180.0 主循环、Claude Code 2.1.358 更新记录和官方文档；离线回放拟议重读规则。第 19 段位置 81 预警、105 暂停，第 0–18 段不命中。回放不等于 Rust 测试已通过。
- [x] 费用根因：运行中有 `step_cost_usd`，daemon 内存窗格更新，`mirror_deltas_after_state_update` 没有发布费用；结束后加载 `session_family_cost_coverage` 才恢复。
- [x] Grill Me 确认：修已证实的 lx 缺陷；仅对高上下文 Build 主会话先提示、持续重读才暂停；tooltip 按 Main/Subagents/BTW 展示；允许跨模块修费用同步，不迁移表。
- [x] 在当前目录新增 `design.md` 与 `task.md`，基线已有其他任务目录，保持原样。
- [x] **G0 用户明确审核通过**：已批准按 `design.md` 与 `task.md` 在 `.worktrees/lx-tool-progress-and-live-cost` 执行全部任务，按 task 粒度提交并补充测试。

## T1 · Plan 工具说明和错误分类

**目标**：修正“参数写错却像权限不足”和模式说明歧义，不把授权范围交给模型自行决定。

### T1.1 先写回归

- [x] 在 `chat::agent_loop` 准入测试和 `chat::tools::inspect_command` 的外部测试中，用现有测试宿主覆盖下表；不在实现文件内联测试。确认当前 `git --stat HEAD` 命中 `deny`，记录红测。

| 用例 | 输入/前置 | 必须断言 |
| --- | --- | --- |
| A1 | Plan，`git` + `["--stat","HEAD"]`、`["--name-only"]`、空数组 | 形状错误，英文提示带正确子命令例子；无执行副作用 |
| A2 | Plan，`git config`、禁用 `inspect_command`、越界目录、未授权选项 | 仍为策略拒绝，不能靠改参数分类取得执行权限 |
| A3 | `ls` + `["ls","-la"]` 非零；`ls` + `["--","ls"]` 操作同名真实文件 | 前者可见纠错提示及退出码；后者不误拒绝。传给程序的 argv 未被静默调整 |
| A4 | 轮中 `enter_plan` 后调用只读形式 `exec_command` | 保持禁用且说明点名工具；工具前缀稳定，`inspect_command` 禁用时不推荐它 |
| A5 | `git diff --stat HEAD`、普通 `ls -la`、缺少 `AGENTS.md` | 合法检查通过，缺失文件保留 `not_found`，不自动重试 |

### T1.2 改动与验收

- [x] `src/chat/tools/inspect_command.rs`：在现有参数校验中区分形状和策略，保持 Git 白名单、路径和受限选项规则。调用方使用有类型的结果，不比较错误文案。
- [x] `src/chat/agent_loop/admission.rs:164–198`：优先执行模式/配置限制，明确形状错误再返回 `InvalidArguments`；实际执行入口与准入分类一致。
- [x] `src/chat/tools/schema.rs:635` 和 `src/chat/work_mode.rs:599–604`：补排除程序名、Git 示例和 Plan 明确限制。核对模型提示、缓存、预算及版本要求。用户可见与模型可见新增文案均为英文。
- [x] 确认修复前失败用例转绿。验收看错误语义与下一步提示，不以“以后所有模型都不传错参数”作为承诺。

## T2 · Shell 命令结果、摘要、时间和截断

**目标**：原样保留工具执行结果与命令退出码，模型和用户看到一致的结果，能直接定位到测试或链接阶段。

### T2.1 先写回归

- [x] 用合成进程快照和极短脱敏输出构造 5 条历史等价用例，连同拒绝/取消边界一起验证 `PendingShellReport`、模型 envelope 和持久化卡片 JSON。不要依赖本机运行 Cargo 失败来制造夹具。
- [x] 用显式时间戳、revision 和输出偏移构造存储测试。无需休眠 120 秒。先证明 `begin_process` 错用落库时间以及迟到更高 revision 覆写结束时间。

| 编号 | 最小触发数据 | 验收条件 |
| --- | --- | --- |
| B1 | `exit=101`，`test result: FAILED. 71 passed; 6 failed;`，无具名 `... FAILED` 行 | 模型和卡片均失败；摘要保留 6 failed，不只输出 101 |
| B2 | `exit=101`，多条通过统计后最后 `181 passed; 1 failed` | 摘要指向失败套件，不以第一条通过判成功 |
| B3 | `exit=101`，`ld: symbol(s) not found ...` 和 `clang: error: linker command failed ...` | 明确链接诊断，区分外层退出 101 和内层退出 1 |
| B4 | 两条 `exit=0`，输出为压缩后的通过行 | 各自成功各投 1 次；不能凭截断尾部宣称全部套件通过 |
| B5 | 无退出码、启动失败、超时、主动停止、中断、重复终态事件 | 保留细分原因；未知不标成功；同一进程只能认领一次；不同 epoch 的同号进程不冲突 |
| B6 | 输出起点 851957，末偏移 903157，环形缓冲淘汰 641013 | 标记尾部省略；不能把后两个省略量累加；中文/emoji、超长单行和半行开头可读 |
| B7 | 49 KiB 完整输出、短但非零起点、正文恰好包含 `lines omitted` | 实际偏移决定 lx 截断；不按长度和内容误报，外部省略与本地裁切区分 |
| B8 | 启动 1000、转后台 121000、退出 162035、清理 442000 ms | DB 保留 1000/162035，汇报耗时 161035；晚到快照不能让进程复活或改写时钟 |

### T2.2 实施落点

- [x] `src/event/chat/process_events.rs:168–192`、`src/event/chat/background_reports.rs:171–223`：一次推导终态，对应说明见设计 §3。保持原认领、排队、投递顺序和失败时的原始输出。
- [x] `src/chat/tools/output.rs:346–478`：补失败套件和链接摘要；继续验证已有编译错误、零命中、超时、截断、多套件和普通非零返回。
- [x] `src/chat/process/manager/handle.rs`、`src/event/chat/tool_calls.rs`、`src/db/chat/process.rs`：真实启动与首次终态时间，验证前台、显式后台、等待超时转后台、手动转后台、退出清理。禁止整表修复历史数据。
- [x] `src/ui/main_content/lx/history/report.rs`：透传截断事实，英文短标识和折叠行数一致；旧汇报 JSON 可以加载，正文不丢失，保留既有压暗 Markdown。
- [x] 验证 5 条汇报等价夹具精确为 3 失败/2 成功，全部可按命令与退出码解释；不把真实测试或链接失败改成成功。

## T3 · 高上下文重复读取保护

**目标**：识别反复滑窗读取；只有同版本、已返回给模型的实际重叠行符合条件时才计数。与现有精确重复规则独立。

### T3.1 回放输入和边界测试

- [x] 先将 C 第 19 段抽象为文件代号、版本代号、闭区间、position、只读操作类型。只保留数值与匿名标签。先证明原检测器不会对该滑窗模式暂停。在外部测试文件生成可复现的区间序列，不把整份 DB 或模型原文加入仓库。
- [x] 用下列查询取得复核所需字段；只在用户授权的本机开发库只读执行。`file_version` 仅作相等比较；夹具用稳定小整数替换。`rn` 是调用序号，绝不代替 `position`。

```sql
SELECT m.turn_index, t.position,
       row_number() OVER (PARTITION BY m.turn_index ORDER BY t.position) AS rn,
       t.name, t.status,
       json_extract(t.result_json, '$.path') AS path,
       json_extract(t.result_json, '$.file_version') AS version,
       json_extract(t.result_json, '$.start_line') AS first_line,
       json_extract(t.result_json, '$.end_line') AS last_line,
       t.completed_at_ms, t.context_cleared_at_ms
FROM agent_tool_call t JOIN agent_message m ON m.external_id = t.message_id
WHERE t.session_id = :sid AND m.session_id = :sid
ORDER BY m.turn_index, t.position;
```

| 编号 | 输入 | 验收条件 |
| --- | --- | --- |
| C1 | 先读 1–60、41–80，再读 1–100；换为 1–79 再读 1–100 | 前者并集为 80%，计重读；后者 79%，不计。不能重复计算 41–60 |
| C2 | 目录、图片、EOF、没有版本、读失败、长行裁切、仅头尾预览、正常翻页 | 不把未实际交付的范围计为已读；正常相邻页不重叠 |
| C3 | 相同路径不同版本、不同根下同名文件；超过 32 条历史 | 不跨版本或目录串计，淘汰最早记录，空间有界 |
| C4 | 最近 11 条已重读 6 次；满 12 条分别 5/12 和 6/12 | 仅满 12 且至少 6 次提醒，最多一次；新提示不能提前触发精确重复熔断 |
| C5 | 提示后再读 7 次、满 8 次为 4/8 或 5/8 | 7 次不暂停；4/8 解除；5/8 暂停。触发提示的同批不能同时用于第二窗口 |
| C6 | C 第 19 段，穿插 `search`、`glob` 和只读图查询，期间发生微清理 | 位置 81 提示，105 暂停；暂停前 call/result 数量相同，下一次采样未启动 |
| C7 | 49,999/50,000 token，Plan、Explorer、BTW、无头任务，普通 Build 主线 | 仅满足作用域的主线进入新逻辑；旧保护按既有规则运行 |
| C8 | 编辑、验证、模式/目录切换、steer、下一轮，未知 MCP 操作 | 清除旧证据窗口；下一轮不在首次读取时误停；用户能继续 |
| C9 | 多调用批次、Host 写失败、取消/预算/精确熔断同一步抵达 | 按实际结算 ordinal 推进；未提交结果不入窗口。高优先级原因不丢、仅一次终态 |

### T3.2 实施落点

- [x] `src/chat/agent_loop/tool_batch.rs:268–329`：结果移交前提取小型范围元数据，成功提交后再记入当前步；覆盖普通、并行只读、取消和 Hook 路径。
- [x] `src/chat/agent_loop/doom_loop.rs`：在已有检测器内维护有界区间窗口和两阶段计数器。用区间合并算交集并集，不按行数分配内存。用现成模式/角色/只读准入信息判定作用域；不硬编码现场文件名。
- [x] `src/chat/agent_loop/mod.rs:1435–1457`：在本批工具结算和既有高优先级保护之后决策。提醒经 `wrap_system_update` 注入一次；暂停带 `repeated_read_no_progress`，沿用现有中断收尾，保留 usage、billing、throughput。
- [x] 验证新原因在本地、daemon 结算与历史恢复都可辨识，英文提示说明“为何停、如何继续”；不是 `user_cancelled`，不发多余的总结采样，未消费 steer 不丢失。
- [x] 记录回放和负例覆盖结果。观察到必需重读误判时先补反例并复审规则，不改变通用 Micro-Compact/Auto-Compact 阈值。

## T4 · 入账通知与会话族快照

**最高优先级复现**：模拟 daemon 客户端收到第一笔费用后仍忙，随后继续第二次工具采样。断言客户端在 `SessionExecutionSettled` **之前**已经更新。仅验证 `on_stream_delta` 返回值或数据库总价都不能覆盖本次缺陷。

### T4.1 红测和计价数据

- [x] `src/app/update/chat/tests/daemon_sync.rs` 与 daemon 引擎现有测试宿主：构造 `Usage` 已到、费用待写、写成功、第二笔、手动停止、迟到末笔。使用可控通知顺序，不靠睡眠或真实供应商。
- [x] 独立临时库建一个主会话、两层子代理和直接 BTW，另建不相关根。覆盖同名模型、子会话已退出、标题/回顾/压缩、部分未定价、合法零费、取消仍有账单。先确认旧 `StepCost` 无法表达这些情况。
- [x] 增加 C 等价汇总：主 392 笔成功和 1 笔取消，子代理 21/18/21 笔全 `NULL`。断言 `393/453`、`$29.11`、`Subagents 0/60`，不能显示“全部已计价”。

### T4.2 查询和投递

- [x] `src/db/chat/usage_card.rs:198–266`：复用原成员加载、去重和分块查询，按会话 ID 分桶。一次读取返回三组金额、总笔数、已定价笔数。总计从三组派生。覆盖大 ID 集合、多层级、去重、防环、空账和 `NULL` 区别。
- [x] `src/chat/usage_recorder.rs:330–417`：统一测试和生产的提交后通知时点；写失败不通知成功。提交线程持有实例级轻量通知端，不依赖流仍然活跃。检查 `src/db/usage/mod.rs` 重复插入路径，重复通知不得重复记账。
- [x] 接通主请求、子代理、BTW、压缩、标题、回顾和取消的通知端。针对隐藏 `CompactSummary` 单独验证，不能依赖内容回调。计价与原始 `usage_log` 写入仍仅执行一次。
- [x] `src/daemon/coordinator/engine.rs`、`src/daemon/coordinator.rs`、`src/daemon/protocol.rs`：增加会话费用失效事件，复用事件流。明确影响的会话 ID，空闲会话也能收到末笔，不产生伪聊天 revision。同步核对协议版本和发现/兼容测试。
- [x] `src/app/update/chat/daemon.rs`、`src/app/update/chat/mod.rs`：接收失效并调度后台费用查询。同根只查一次；有在途标记时合并通知，完成后消化 dirty。仅向仍绑定且查询代号匹配的窗格写入完整快照。
- [x] `src/app/state/lx/chat/usage.rs` 和加载、重连、回退、回填、`/usage` 入口统一赋值。移除已切换路径的旧费用加法；逐个核对 `StepCost`、`SessionCost` 消费者，保留与显示无关的缓存观测。`app` 不读库，`ui` 不写状态。

### T4.3 并发与恢复门槛

| 编号 | 人工控制的事件顺序 | 预期 |
| --- | --- | --- |
| D1 | 第一笔提交，下一次模型请求挂起，尚未结束 | TUI 总额和明细立即可刷新，消息仍在流式状态，未加载整段历史 |
| D2 | `Usage` 先到，写线程尚未提交；写失败 | 不提前加价，不把失败当免费，旧值保留，可诊断 |
| D3 | 同一提交重放两次；旧查询回包晚于新绑定 | 总金额不翻倍，旧值不能覆盖其他会话或新绑定 |
| D4 | 主、子、BTW 并发提交；查询飞行中再提交三次 | 在途查询有界，至少一次补查，最终与账本一致 |
| D5 | 两窗格同一根，第三窗格另一根；子代理已从运行表移除 | 前两者一致，第三者不变化；只更新正确来源 |
| D6 | `Settled` 早于取消末笔写入；反向再测一次 | 末笔都只计一次，原 393 笔账不会变 392 或 394 |
| D7 | 丢失 SSE 后重连、恢复仍在运行的快照、切换会话后切回 | 从同库恢复准确绝对值，不依赖下一次用户操作或新 token |
| D8 | `/rewind`、配置回填、`/usage`、合法零价、全未知价 | 合法降低允许生效；总数、分组、覆盖同时变化，无旧分组残留 |
| D9 | 老 daemon 握手、新协议事件解码、旧进程有活跃任务 | 遵循已有协商机制，无未知事件解码死循环，不强杀活跃进程 |

## T5 · 金额与悬浮明细

**依赖 T4 的同一份来源快照。** 布局单测可先用静态夹具，集成验收必须接真实投影。

- [x] `src/ui/main_content/lx/tests/bottom_bar.rs` 先构造部分计价、未定价、极小正数和宽度边界的失败用例。测试字符矩形而非只比字符串。
- [x] `src/ui/main_content/lx/status.rs:125–158,394–397,534–544`：测宽与绘制都用纯金额文案，复用 `StatusLayout.cost`；`src/ui/main_content/lx.rs` 暴露锚点，禁止按字符串长度反算位置。
- [x] `src/app/tooltip.rs`、`src/ui/tooltip.rs`、`src/ui/text/tooltip.rs`：目标绑定 `PaneId`，复用 400 ms 生命周期、遮挡和清底，增加英文多行动态内容。费用无点击动作，不改变既有按钮提示。
- [x] 更新 `docs/standards/tui-design-requirements.md` 的右下角费用规则和交互说明。必要时同步目录职责说明。复核所有新英文文案集中管理。

| 编号 | 输入 | 预期 |
| --- | --- | --- |
| E1 | 29.113998、覆盖 393/453 | 底栏只有 `$29.11`；400 ms 显示 Main 393/393、Subagents 0/60 `Unpriced`、BTW 无请求和总覆盖 |
| E2 | 0、负值或非法值、全未知、0.009、0.01 | 前几类不画费用且无热区；正数分别 `<$0.01`、`$0.01` |
| E3 | 费用字符首尾、前一格空白、活动指标、其他窗格 | 仅真实金额矩形命中；不抢任务按钮或跨窗格串值 |
| E4 | 399 ms、400 ms、移出、切换会话、模态打开、缩窄到费用消失 | 延迟与隐藏准确；无残影、不改变底栏或历史区尺寸 |
| E5 | 总额未跨分位但新增子任务计价信息，tooltip 正打开 | 同一份快照更新覆盖，金额列保持稳定；不因 hover 发 IO |
| E6 | 当前窗格金额增加一位、极窄终端、Automation、分屏 | 重新计算锚点，绝不越界或显示半个金额，保持原布局优先级 |

## T6 · 校验、交付与回退

- [x] 按实际改动选择以下测试过滤器，执行前核实其命中非零测试。新增回归先记录红测原因，改完再记录绿测数量；现有失败与新增失败分开登记。只在涉及对应模块时执行。

| 范围 | 拟执行命令（审核后） |
| --- | --- |
| Plan 工具与准入 | `rtk cargo test --lib chat::tools::inspect_command`；`rtk cargo test --lib chat::agent_loop::tests` 中相关模式用例 |
| Shell 与时钟 | `rtk cargo test --lib shell_report`；`rtk cargo test --lib summarize_shell_verification`；`rtk cargo test --lib db::chat::process` |
| 无进展保护 | `rtk cargo test --lib doom_loop`；`rtk cargo test --lib repeated_read`；`rtk cargo test --lib chat::agent_loop::tests::steer` |
| 费用与同步 | `rtk cargo test --lib session_cost`；`rtk cargo test --lib session_family_cost`；`rtk cargo test --lib daemon_sync`；`rtk cargo test --lib usage_recorder`，另跑新增引擎和握手用例 |
| UI | `rtk cargo test --lib bottom_bar`；`rtk cargo test --lib tooltip`；新增长度变化、遮挡及动态覆盖用例 |
| 格式和静态检查 | 对修改范围执行格式化后 `rtk cargo fmt --check`；按项目要求 `rtk cargo clippy --all-targets -- -D warnings`。按影响面跑 `cargo test`，提交前依项目规范扩大验证 |

- [x] 任何过滤器命中 0 项都不算通过。已有无关改动先核对，避免批量格式化覆盖用户工作。不得擅自切换分支、暂存、提交或清理 worktree。
- [ ] **用户手动验收**：运行 `cargo run`，使用已配置且有定价的测试模型进行多步任务；首个请求入账后、整轮尚未结束时观察金额，悬停对比 `/usage`；停止后无重复计费。再检查同根分屏和窄窗、模态、移出与历史恢复。无需重跑三个历史任务。
- [x] 将最终涉及的文件、测试结果、未验证事项及必要回退动作更新到此处。回退按设计 §7 分组；涉及协议须同时恢复客户端与 daemon 的兼容组合。无需清库或改写旧会话。

### 交付记录

| 项目 | 当前状态 |
| --- | --- |
| 调查与离线回放 | 已完成，详见 [design.md](design.md) |
| 用户文档审核 | **已通过** |
| 实现、Rust 回归、静态检查 | **已完成**（T1–T5 + `b3751b0a` Shell 卡片视觉 + `2218c9f6` 热缓存 `micro_compact`/只读 MCP 探测 + [review.md](review.md) P1–P3 全部修复与回归测试；`cargo fmt` 与 `cargo clippy --all-targets -- -D warnings` 全绿） |
| CLI 实测验证 | **已完成**（默认 DeepSeek 模型 3 个新建 `lx exec` 会话 + TUI 高上下文对照，详见 `/Users/yonah/Desktop/lx-tool-cost-verify/verification-report.md`） |
| 真机交互与外观 | 待用户运行 `cargo run` 验收；待用户确认是否合并分支 `feat/lx-tool-progress-and-live-cost` |

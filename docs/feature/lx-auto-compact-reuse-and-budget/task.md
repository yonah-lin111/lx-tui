# lx 自动压缩：执行清单、复核与验收

状态：**已实施、完成 DeepSeek 实机验证与 Review 修复（待合并）** · 对应 [design.md](design.md) / [review.md](review.md) · 2026-12-28

本文件的 `[x]` 仅代表已完成的调查或范围确认。`[ ]` 是审批后的工作，不能按已修复、已通过测试或已测得收益解读。

## 0. 审核门槛

- [x] Grill Me 确认：只读查询目标开发会话、关联日志和必要的模型上限。证据脱敏，不修改会话、不重发请求。
- [x] 3 个只读 explore 分别检索工具失败、用量重进、自动摘要。主线核对 daemon、正式检查点、临时游标和实际时间线。使用 CodeGraph 与 Codebase Memory，项目为 `Users-yonah-projects-agent-lx-tui`，对引用路径复核索引覆盖。
- [x] 用户选择：解释三个现象，设计完整历史轮跨轮复用；保留活跃轮；单轮特别长时仍可走现有临时机制。
- [x] 用户选择：按可用 token 预算优先一次摘要，放不下再分块。官方 Claude Code 文档与 Codex 稳定版源码对照见设计第 4 节。
- [x] 用户选择触发策略 B「分级动态阈值 + 缓存感知」，本清单用 C 标识该工作，避免与摘要装箱 B 混淆。
- [x] 复审确认：有效高命中且未到 D 时，同时暂缓普通压力清理和自动摘要；空闲过期、强制压力和预留不足优先。
- [x] **用户审核通过两份文档后，才开始以下代码、测试及实验。** 审核重点：正式边界、预算公式、触发比例、缓存资格、回退与首次启用范围。仅批准部分时，未批准的部分不启用。
- [x] 任何真实供应商调用、使用真实会话正文做回放或改动开发库都不包含在当前只读取证授权内。后续经用户明确授权，在桌面独立目录 `~/Desktop/lx-compact-live-test` 与 worktree 隔离库中使用默认 `opencode-go/deepseek-v4.1-flash#high` 完成实机端到端验证。

### 0.1 本次双文档复审记录

下列问题已在**设计和任务描述**中修订。编号指向 §3 验收矩阵，不代表程序已经通过验收。

| 优先级 | 原有缺口 | 修订位置 | 验收 |
| --- | --- | --- | --- |
| P0 | 视图下标可能冒充消息序号；仅凭分组尾下标不能证明完整覆盖 | design §5.2：以真实消息 ID、双切点和已封口问答为准 | A-01、A-05、A-09 |
| P0 | 窗格刷新与数据库提交混用；operation 命中不代表范围相同 | design §5.3.1：事务验证、幂等、ACK 中断、失效请求分开处理 | A-06、A-10、A-11 |
| P0 | 防抖、Hook、无前缀等提前返回可能跳过输出预留保护 | design §7.4：统一普通发包前的最终检查 | C-03、C-08 |
| P1 | 当前输出上限已夹到 8,192，不能当作摘要原始输出限制；缩块单位含混 | design §6.1–6.2：保留原值，token 和字符分别限制 | B-03、B-04、B-05 |
| P1 | 在缓存门控前清理可能让延期自我抵消；缺失样本和部分重试可能残留资格 | design §7.3–7.4：先判保护，单次选一种模式 | C-01、C-06、C-07 |
| P1 | 自动检查点不可单独撤销，且卡片位置不同于压缩终点 | design §5.3.2：分别验自动检查点、撤回轮次、分叉 | A-07 |
| P1 | 一次没有触发摘要，容易被误判为复用成功 | design §1.1、task A0/C0：分别验证真实触发后的复用与新阈值 | A-02、C-04 |

## 1. 可复核基线（已查，非待执行脚本）

### 1.1 证据查询

以下是等价的只读复核 SQL。连接时使用 `rtk sqlite3 -readonly ~/.lx-t-dev/db/lx.db`。不通过启动 lx 获取证据，避免启动恢复流程改变现场。若会话日后继续使用，按本次 `sequence`、日志时间、用量行号锁定历史范围，实时的检查点数量可能已经改变。

**工具失败**：校验最终状态、稳定码、原因和时间；不输出工具参数或原文。

```sql
SELECT m.turn_index, t.name, json_extract(t.result_json, '$.code') AS code,
       CASE WHEN t.error_text LIKE '%old_string not found%' THEN 'missing_anchor'
            WHEN t.error_text LIKE '%old_string matches%' THEN 'ambiguous_anchor'
            WHEN t.error_text LIKE '%does not exist%' THEN 'missing_path'
            ELSE 'other' END AS reason,
       count(*) AS failures, group_concat(t.id) AS local_ids,
       max(time(t.started_at_ms / 1000, 'unixepoch', '+8 hours')) AS last_time
FROM agent_tool_call t JOIN agent_message m
  ON m.external_id = t.message_id AND m.session_id = t.session_id
WHERE t.session_id = 'sess-18f51215ce1dd928-0'
  AND t.status = 'failed' AND m.sequence <= 54
GROUP BY 1, 2, 3, 4 ORDER BY 1, 2, 4;
```

- [x] 14 次 `missing_anchor`、3 次 `ambiguous_anchor`、2 次 `missing_path`；失败仅分布在 turn 5、9、11、14、17、20。`turn=22/23` 无失败。
- [x] 根据 `result_json.changes` 核对失败记录无报告变更；对照相关成功调用。不要把 `usage_log.status` 用作工具失败计数。

**底栏**：区分最后一步、缓存、整轮输出和当前本机模型上限。

```sql
SELECT sequence, turn_index, status, model_provider, model_id, variant,
       input_tokens, output_tokens, cache_read_tokens, turn_output_tokens,
       input_tokens + output_tokens AS last_step_tokens,
       time(completed_at_ms / 1000, 'unixepoch', '+8 hours') AS finished
FROM agent_message
WHERE session_id = 'sess-18f51215ce1dd928-0' AND role = 'assistant'
  AND sequence IN (49, 51, 54) ORDER BY sequence;
```

- [x] 对应最后一步总量分别为 361,388、42,588、20,352。`20,352 / 1,048,576 × 100 ≈ 1.941%`，底栏 `20.4k(2%)`。本例输入输出均存在，通用逻辑对缺失侧另有处理。
- [x] 末轮 `1,830` 为整轮输出，不能替代最后一步 `742`；`17,116` 为已含缓存。`usage_log` 本会话总费用四舍五入为 `$24.02`。

**压缩账单**：该查询的分组标签仅对应本机此样本，通用诊断不得依赖行号连续性。

```sql
SELECT CASE WHEN id BETWEEN 11115 AND 11122 THEN 'first'
            WHEN id BETWEEN 11143 AND 11150 THEN 'second' END AS batch,
       status, count(*) AS calls, sum(input_tokens) AS input,
       sum(output_tokens) AS output, sum(duration_ms) AS elapsed_ms,
       round(sum(total_cost_usd), 7) AS usd
FROM usage_log
WHERE session_id = 'sess-18f51215ce1dd928-0' AND purpose = 'compaction'
  AND id BETWEEN 11114 AND 11154
GROUP BY 1, 2;
```

| 组 | calls | input | output | ms | USD |
| --- | ---: | ---: | ---: | ---: | ---: |
| first | 8 | 326848 | 30031 | 215649 | 1.431009 |
| second | 8 | 335885 | 32038 | 240623 | 1.3646376 |

- [x] 日志按 `session` 精确匹配；筛选 `kind="chat"`、`purpose=CompactSummary`、`agent_id=-`。按 `request_id` 找 finished；`turn=22/generation=1` 与 `turn=23/generation=2` 各 8 个不同请求，全部 `attempts=1`、`reason="complete"`。同一组无普通请求穿插。
- [x] 对比 `usage_log` 行 11114、11123、11141、11142、11151、11154 的 `input_tokens`：361962、17985、42240、388537、18639、19610。重建日志中两组末尾均出现 `reason="auto_compact"` 与 `history_shortened=true`。

**检查点**：空表结果只能表示取证当时的状态，需结合代码和下轮请求推断历史。

```sql
SELECT 'formal' AS boundary, count(*) AS rows_found
FROM agent_compact_checkpoint WHERE session_id = 'sess-18f51215ce1dd928-0'
UNION ALL
SELECT 'in_turn', count(*) FROM agent_turn_compact_cursor
WHERE session_id = 'sess-18f51215ce1dd928-0';
```

- [x] 结束后两者都是 0。`agent_cwd_switch.sequence=52` 是目录切换；不能把 `MAX(sequence)` 视为可压缩助手终点。没有把现场的临时游标写入过程当成直接观测。

## 2. 实施顺序及变更边界（待审批）

### A0. 先复现：两轮、一次有效前缀

- [x] 从 `src/chat/agent_loop/tests/auto_compact.rs` 的 `case_c_main_turn_auto_compacts_mid_turn_and_preserves_tail_without_orphans`、`one_million_window_caps_auto_compact_trigger_at_360k` 入手，复用模拟 stream 和 host。DB 侧参照 `src/db/chat/compact/tests.rs:577–670`，保留原“活跃轮绝不直接标为完成”的回归断言。
- [x] 在外部测试文件构造合成历史：旧轮包含唯一标记 `OLD_PREFIX`、早期用户约束、工具错误和变更结果；最后已完成 assistant 的逻辑终点为 49。后缀含当前用户 `CURRENT_USER`、在途 assistant、`change_directory` 及后续时间线事件。测试允许 DB 自动取号，按消息 ID 找实际序号。
- [x] A0 单独固定旧触发策略，首次普通响应返回用量 `361962/694`，随后提供工具结果；摘要输入有可回收旧历史，避免轻量清理先把样本降到线下。模拟压缩后的 18 个工具及最终 `FINAL_AFTER_COMPACT`，以 `42240/348` 结束。第二轮只追加短用户问题。启用 C 的组合用例另构造达到新 T 的合成样本，防止因根本没触发压缩而误判复用成功。
- [x] 在旧实现确认失败点：finish 后无正式边界，第二轮装配会重新包含 `OLD_PREFIX`。要检查实际组装的请求内容；不能直接给第二轮硬塞 388537 的固定用量、再把重压当成复现。让模拟用量取决于是否真的回放了大前缀。
- [x] 同时覆盖同进程继续、销毁内存后从测试 DB 重新加载两种情况。不连接开发库，不重放真实请求。

**通过标准**：旧版失败准确落在“前缀回来了”；新版两个入口都只有一份摘要，完整后缀只出现一次，新轮不因旧前缀再次压缩。单独的纯函数测试不能代替这条组合验证。

### A1. 生成完整轮边界

| 文件 / 符号 | 待做 | 不变量 |
| --- | --- | --- |
| `src/chat/context/replay.rs`、`src/chat/context/mod.rs`：`PlannedTurn`、`assemble`、`ContextGroup` | 记录已配对用户和助手真实 ID、终点、回放缺口；区分 `user_shell` 组、旧摘要和组外更新 | `item_end`、`turn_end` 分别是各自视图排他索引；`end_sequence` 为 DB 包含式序号。不得用角色扫描、文本查找或连续整数猜测。 |
| `src/event/chat/stream_start.rs`：`start_stream` | `begin_turn` 登记后冻结 session、活跃和终点 assistant、基准检查点、revision 和实际组装切点；只为 Native 主轮提供计划 | 按稳定 ID 对照 `stored_messages`，拒绝 `view_map` 的下标兜底。图片水合不得改变切点对应关系；旧 active 摘要只保留一个来源。 |
| `src/chat/agent_loop/context.rs`：`ModelContext` | 保存一次性候选；在切段、前缀结构变化、临时替换后使候选失效 | 只追加后缀不影响切点，任何不能证明仍有效的情况停止正式提交。 |
| `src/chat/compact.rs`：`AutoCompactNotice` | 增加明确的覆盖范围，完善所有构造点，保持原有无计划分支 | 元数据不进 prompt。无明确边界时不能使活跃摘要变成正式检查点。 |

- [x] 审查 `Assembly.groups` 的现有消费者、`turns/items` 双视图和附件索引。更新前后不得导致合成 user 被误认为真实用户、工具批次被拆开、原计划漏掉 hook 或目录切换。
- [x] 用 4 类反例测试：空历史、前缀非连续或曾被裁剪、包含未闭合工具、活跃后缀自身已近上限。全部应保守降级，绝不标为已完整覆盖。

### A2. 只压前缀并原子提交

- [x] `src/chat/agent_loop/auto_compact.rs`：触发与强制轻量清理后选范围，正式请求不得包含当前用户、活跃工具或切换后的新事实。完整覆盖后才发送一次通知。临时路径保留现有安全尾部逻辑。
- [x] `src/event/chat/host.rs`、`src/daemon/coordinator/engine.rs`、`src/event/chat/subagent/settle.rs`：核验传递范围、请求存活性、持久化结果和回复时序。正式路径无持久化能力必须明确失败，不能以 UI 更新成功代替 DB 成功。
- [x] `src/db/chat/compact.rs`：复用 `commit_checkpoint` 写事务。校验会话归属、活跃段、基准 ID、版本、完整轮终点及 `autocompact-…` 操作身份。相同 ID 不同会话、范围、基准、正文、记录类型或已失效时拒绝当作成功；完全相同的有效提交重放不二次增版。单独覆盖写入后清旧游标及同轮再次生成临时游标绑定新基准。
- [x] 分别制造两种并发：工具切目录不增 revision，计划不应误拒绝，也不能重复注入更新；steer、报告投递或轮次撤回改变 revision，原计划必须失败。禁止用提交时的新版本覆盖预期版本。
- [x] 将数据库提交结果与 UI 是否刷新分离。验证无可见窗格时仍能识别已提交；缺 DB/工作区、错误 generation 或已切换 assistant 时不能给正式计划回复成功。按操作 ID 查证 ACK 中断，不因丢 ACK 重发摘要。状态版本只前进，过期投影重载。
- [x] 核查 `src/event/chat/ask_async.rs` 和 `src/daemon/coordinator.rs` 两端，保证仅覆盖过去轮的正式摘要不会清空当前轮待答问题。不能证明归属时保留，不改变手动压缩的既有清理测试。
- [x] `src/db/chat/finish.rs`：保留清理本段游标的原行为，证明不会删正式摘要。对照 `src/db/chat/rewind.rs` 和 `src/db/chat/fork/tests.rs` 确认撤回、分叉语义。不要直接移除清理 SQL 或将旧游标无条件升级。
- [x] 在正式提交回执后应用后缀，移除旧前缀、平移索引、刷新模型实测锚点和旧防抖状态。主会话使用 `CompactContext::as_prompt`，不可生成两份摘要或注入子 agent 身份提示。
- [x] 同步 pane revision 和检查点列表；检查 `src/db/service/chat_load.rs`、`src/app/update/chat/compact.rs` 现有恢复能力是否足够，优先复用。渲染层不访问 DB、不修正后台行为。

**失败注入**：DB 提交前失败、成功后 ACK 丢失、重复通知、并发撤销、等待期间切段或切换会话。要求当前上下文和持久化状态可核对，无双写、无跨会话写入、无只在内存丢弃的历史。若无法确认提交结果，先按原 operation 查证再恢复。

### B0. 先建立可比的预算基线

- [x] 独立于 A 的覆盖范围，对相同合成转写分别执行旧装箱和新装箱。用多组 ASCII 代码、中文、混排、重复工具结果、超长单个工具组、空 reasoning、旧摘要和 4 个并发调用构造夹具。
- [x] 旧策略固定 120,000 字符。建立一个确定性可产生 8 块且可放入候选大窗口的夹具；使用不同长度的滚动摘要，防止测试依赖固定标题长度。保留实际样本中的输入输出统计用于比较规模，不复制会话正文。
- [x] 给每个原子单元加入独立标识，校验正文全覆盖、顺序不变、无跳项、无重叠。滚动摘要携带的内容不算重复转写。首、中、末部分别埋入约束、失败码、最终验证事实，确认分块边界不截走这些标识。

### B1. 单次优先与预算回退

- [x] 在 `src/chat/agent_loop/auto_compact.rs` 复用 `atomic_compact_unit_end`、`render_item_for_compact`、`pack_next_compact_chunk`。若需拆函数，保持单一装箱实现；预算模式作为数据传入。不得把 `src/chat/compact.rs` 的共享字符常量整体改大。
- [x] 在 `with_output_reserve` 夹取前保留 `FrozenModel.output_limit` 原值和 `None`，与普通请求的 8,192 预留分开。首期模型配置无独立输入上限字段，不新增虚构的配置依赖。
- [x] 实现 [设计 §6](design.md#6-设计-b按可用预算优先一次摘要) 的候选预算，计入真实提示、滚动摘要及标题。`E=ceil(实际摘要文本 UTF-8 字节数/2)+1,024`，按一次实际发送口径计算。使用饱和运算，不引入额外线上计数请求。
- [x] 验证 `W=1,048,576`、`R=65,536`、`S=104,858` 候选 `B=524,288`；未知窗口、未知输出、`W <= R+S`、无有效可用空间、极小预算都应有明确分支。已知小窗口不得因回退到字符上限而忽略更小的可用预算。
- [x] 边界测试：`E=B-1`、`E=B`、`E=B+1`。完整请求可放下则仅 1 次；超出按原子组拆分；前一摘要接近 24k 字符时重新扣预算。禁止仅以 `len()` 判断字符数或将字节数当 token。
- [x] 单次操作最多一次缩块回退：明确零正文、零推理、零工具输入且可靠识别输入超限时，从最后已确认位置继续；`B_retry=min(B,floor(E_failed/2))` token，另限 120,000 字符。新正文必须严格缩短且有进展。没有可靠分类则沿用现有退避。通用 400、429、5xx、超时、中途取消、部分输出、超长摘要、无效摘要不得触发附加整段重跑。
- [x] 失败第 N 块：前 `N-1` 次实际用量能追溯，无部分正式检查点，无重放已完成块。成功滚动必须以 `cursor == planned_end` 结束；空块不发请求，避免停在同一游标上。

### B2. 观测、成本和启用条件

- [x] 用一次 operation 关联所有块及最终持久化结果，区分 `completed_prefix`、`in_turn`。记录块序号、排他区间、估算值、预算、回退原因和是否成功；原有 `request_id`、`attempts`、`purpose` 保留。只记录元数据。
- [x] `src/chat/usage_recorder.rs`、`src/chat/client/mod.rs`：验证每个实际逻辑摘要请求独立记账，不按块数虚拟收费，也不为隐藏多次请求合并账单。优先补测试，无证据时不改账务逻辑。
- [x] 预算特性与跨轮复用独立验证。离线成功只证明组装和请求数；真实耗时、价格阶梯与摘要准确度需另行授权后使用合成输入对照。没有有效数据时保留原预算作为默认回退，不能宣称节省 7/8 费用。

### C0. 冻结旧行为，分离触发和装箱

- [x] `src/chat/agent_loop/tests/auto_compact.rs` 保留旧 `one_million_window_caps_auto_compact_trigger_at_360k` 的兼容覆盖，明确验证未启用 C 的路径。另加启用 C 的表驱动测试；事故样本约 389k 时不触发普通摘要，不能把原因归给单次 93.16% 命中。
- [x] `src/chat/agent_loop/auto_compact.rs` 与 `src/chat/agent_loop/micro_compact.rs` 共享同一轮冻结的窗口参数。在 `auto_compact_trigger_state`、清理后复判、失败回退和防抖处使用一致策略，不能在触发后又用旧 360k 封顶计算是否超限。保留微清理候选保护和最低收益门槛。
- [x] 针对设计 §7.2 的精确数值逐项校验，覆盖每条线 `−1 / 等于 / +1`、窗口跨档前后、极小值与未知限制。验证 `M ≤ T ≤ D ≤ H`，各线随 W 增大不下降，输出预留可提前触发保护。
- [x] `src/chat/agent_loop/auto_compact.rs:301–346,499–526` 的无前缀、退避/防抖、Hook 拒绝、摘要失败分支及压后仍超限都须测试。Native 主路径在 `mod.rs:749–780` 的普通请求发送前再校验 `P + output_reserve >= W`，不循环重压；子 agent 原有降级预算仍用原阈值。

### C1. 缓存证据只来自当前普通采样

- [x] `src/chat/agent_loop/context.rs`：从结算后的 `Usage.input` 和 `Usage.cache_read` 更新连续命中计数与有效时间，必须独立于 `measured_anchor.total_tokens`。沿用已有时钟及空闲 TTL，测试用可控时间，不真实等待。
- [x] `src/chat/agent_loop/mod.rs`：同一步多帧只计一个样本。验证 89.99%、90%、100%、0 输入、负值、缺失字段、读取量超过输入、一次高命中后失败以及高命中后冷却。两次连续有效高命中才可延期，一次不合格立即清零。
- [x] 确认 `src/chat/cache_diag.rs` 的 session 级读缓存量仅用于诊断，不能作为跨轮命中证据。模型或前缀改变、micro 实际改写、安装摘要、切段、重进均重新积累；子会话和摘要调用不贡献主轮命中次数。
- [x] 在 `mod.rs:711–726` 常规轻量清理**之前**判断保护资格。有效高命中在 `[M,D)` 暂缓普通压力清理，在 `[T,D)` 同时暂缓自动摘要。空闲过期或 P 到 D 即退出保护；`P ≥ H` 或预留不足不能被防抖或退避挡住。每次检查只选择一种清理模式，实际清理后重算 P，不递归；吸收 steer 后用新输入重新检查。
- [x] 在 `mod.rs:826–840,867–869` 覆盖半截流重试和 `step_usage == None` 的清零分支。旧命中资格不可跨越失败或未知采样。清理前后分别用含中文的已覆盖工具和新尾部工具验证：不按字节数从锚点多扣，不对未覆盖尾部重复扣减。

### C2. 比较总开销和独立回退

- [x] 在同一组合成任务上比较旧策略、A、A+B、A+B+分级阈值、A+B+分级阈值及缓存感知。分别运行持续高命中、命中骤降、缓存未知、巨型工具结果跨线四种轨迹。
- [x] 仅在触发、首次延期、延期结束或降级时记录 `predicted`、`window`、`threshold`、`defer_until`、`force_at`、`cache_hit_pct`、`decision` 和原因，避免按每个流式帧打点。不记录原文或密钥。
- [x] 验证延期后转写估算仍受 B 约束：1M 下 `E=480k` 可一次、`E=680k` 需要分块。对照普通输入、缓存读写、输出与摘要合计费用，区分模拟和真实观测。若没有真实价格、响应质量和延迟依据，不将“摘要次数下降”写成“总成本下降”。

## 3. 验收矩阵

| ID | 场景 | 必须满足 |
| --- | --- | --- |
| A-01 | 前缀可压、首工具已完成 | 正式终点为上一完整轮，当前用户、19 次工具和最终回复均仅回放一次。 |
| A-02 | 结束、重进、继续 | 正式检查点仍有效；旧前缀不重复出现；新输入很小时无第二组压缩。 |
| A-03 | 既有正式摘要、后续再压 | 前一摘要只进入一次，基准关联正确；不会把 report 当成摘要。 |
| A-04 | 没有完整历史或单轮超长 | 仍能轮内压缩；无非法正式覆盖；终态游标按原策略清理。 |
| A-05 | 并发批、图片、steer、cwd、hook | 工具结果均有对应调用，附件索引正确；新事件不被过滤，旧计划不跨段套用。 |
| A-06 | DB 拒绝、重复回执、取消 | 不错误替换原历史，重复处理同一 operation 不新增卡片；能与持久化边界重新同步。 |
| A-07 | 撤销、撤回、分叉 | 自动检查点不可单独手动撤销；轮次撤回按卡片 sequence 清理，回放只认仍有效的覆盖边界；分叉保留自动标识且无父会话临时游标。 |
| A-08 | 用量显示 | 最近一步 `19610 + 742` 得 `20.4k(2%)`，非累计费用；边界之后无用量时遵循现有空值语义。 |
| A-09 | 视图伪序号、未配对消息、组外更新、`user_shell` | 不用伪序号或命令当正式终点；不跨缺口，目录更新和附件归属正确。 |
| A-10 | DB 成功但无窗格、无 DB 但窗格可见、同 ID 不同内容 | 写库和刷新可独立断言；前者成功，后两者拒绝正式替换；当前轮异步提问仍可答。 |
| A-11 | 正式提交后同轮再次增长 | 不再次提交同一前缀；临时游标关联新基准，finish 只删临时记录。 |
| B-01 | 大窗口、旧策略需 8 块的可容纳合成样本 | 新策略只有 1 个摘要请求，覆盖范围相同；不再额外合并。 |
| B-02 | 超预算、滚动摘要逐渐增长 | 多块严格串行，每个原子单元只转写一次，无遗漏。 |
| B-03 | 未知、小窗口、不可拆超大原子组 | 不盲目放大、不会死循环，不把被省略的完整轮标为已完整覆盖。 |
| B-04 | 第 N 块失败或中途取消 | 已发生调用仍有账目，无部分覆盖；可靠输入超限最多一次额外缩块回退。 |
| B-05 | 原始输出限制与协议包装 | 原始 65,536 不被误读为 8,192；正文及提示合计 900,000 字节时 E=451,024，1,200,000 字节时 E=601,024。 |
| C-01 | 1M，P=760k，连续两步 94%、96% | 在有效期内暂缓；仅一次高命中、已过期或无缓存字段时按 T 处理。 |
| C-02 | 1M，P=770k，命中降到 75% | 本次检查即失去延期资格，不再额外等一轮；清理后回到 T 以下则不发摘要。 |
| C-03 | 1M，P=838,860 或 950k，命中 99% | 前者不因缓存延期；后者还须绕过软防抖。预留空间不足不能继续发超限请求。 |
| C-04 | 1M，旧事故规模与放大后的组合样本 | 前者不因原 360k 封顶过早压缩；后者真实触发并验证跨轮复用、动态装箱。 |
| C-05 | CLI、子 agent、手动 compact、报告、未知模型 | 未启用策略的入口保留各自既有行为；不因窗口缺失擅自放大。 |
| C-06 | 1M，P=500k、760k，均有 35k 可清理，连续两步命中有效 | 两者都不写清理标记、不发摘要；TTL 到期后再按压力选择一种模式，不重复清理。 |
| C-07 | 缺 usage、部分流重试、中文工具、尾部新增项 | 旧命中计数清零；清理后的 P 不会因字节/字符混用或重复扣尾部而虚低。 |
| C-08 | P 仍小于 W，但加输出预留已到 W | 无前缀、Hook 拒绝、摘要失败及压后仍超限时，均不得发送普通请求；可安全发送时不把 H 误判为硬上限。 |

## 4. 审批后的精确验证

依据实际修改选择过滤器，新增测试只放同层 `tests.rs` 或对应 `tests/`。以下验证命令均已执行并通过（非零命中，0 失败）：

```sh
rtk cargo test --lib chat::agent_loop::tests::auto_compact
rtk cargo test --lib chat::agent_loop::micro_compact::tests
rtk cargo test --lib chat::context::tests::compact
rtk cargo test --lib db::chat::compact::tests
rtk cargo test --lib event::chat::tests::compact
rtk cargo test --lib event::chat::subagent::tests::main_completed_prefix
rtk cargo test --lib app::state::lx::compact::tests
rtk cargo test --lib app::update::chat::tests::compact
rtk cargo test --lib app::update::chat::tests::session
rtk cargo test --lib ui::main_content::lx::history::tests::compact
rtk cargo test --lib chat::usage_recorder::tests
rtk cargo test --lib ui::main_content::lx::status::tests
rtk cargo fmt --check
rtk cargo clippy --all-targets -- -D warnings
```

- [x] 先跑 A0 失败再跑 A1/A2 修复验证；B0 旧行为基准和 B1 新行为分开记录。按实际落点补充组合测试、daemon、steer、fork、rewind 精确过滤器，不用全量跑测替代关键路径。
- [x] 补充 Style A 单行折叠卡片（`Auto-compacted` / `In-turn compacted` / `Context trimmed`）实现、Daemon SSE 实时同步及第一轮 3 路并行 explore Review 修复（见 [review.md](review.md)）。
- [x] 完成桌面 DeepSeek 对照实测及缓存/目录/兄弟工具链稳定性增强（并行工具批次保序回放、会话级 `FrozenSystemTail` 冻结与冷启动 MCP 回写、`change_directory` 约束收窄、历史 `cwd` 精确播种、`AutoBeforeWrite` 落库后执行副本重定位），并完成第二轮 3 路并行 explore Review 全量 P0–P3 修复（7 组定向单测 114/114 通过，`cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings` 0 errors）。
- [ ] 用户 `cargo run` 交互确认 Native 主会话正式检查点卡片与单行折叠卡片点击展开观感、底栏和重进结果。
- [x] 验收记录填入：分支 `feat/lx-auto-compact-reuse-and-budget`（基于 `fc23d0b1`）；B0 16 单元合成样本旧 120k 字符为 8 块，B1 1M 候选 `B=524,288` 收敛为 1 块；A0 旧实现复现失败于 `formal_checkpoint_end_seq=None` 与 `OLD_PREFIX` 回流，A1/A2 后同进程与 DB 重载 `OLD_PREFIX` 出现 0 次、正式摘要 1 次、当前轮与最终回复 1 次；桌面 DeepSeek（`deepseek-v4.1-flash`, `W=1M`, `R=384k`, `B=500k`）实机验证两会话：`sess-18f5279e4c881d30-0` 在 `791,895` 触发 `completed_prefix` 正式提交 `seq 0–9` 并在 Turn 7 降至 `34,068`（99.2% 缓存命中、0 重复压缩），`sess-18f527e7d3b9c508-98` 在 `702,001` 保持 97.7% 缓存命中成功触发 `defer / hot_cache`；未测项：用户交互式 `cargo run` 视觉确认。

## 5. 停止与回退

1. 若无法证明某段历史完整覆盖，停止推进正式边界，保留原轮内路径。若实现必须改变数据库 schema、持久化部分消息或改变现有权限/撤回语义，先回到设计审核。
2. C 的缓存延期可单独停用；若分级阈值也有问题，回到原轻量清理及摘要封顶。若扩大预算导致误估、迟延或质量退化，停用 C 的放大和 B，恢复原 120k 字符策略，保留已验证的 A。若 A 也有问题，停止生成新正式计划；已有兼容检查点仍按原读取逻辑处理。
3. 禁止以删掉游标清理、清空会话、篡改历史账单或人为提高底栏百分比作为修复。事故会话现有历史不做回填。

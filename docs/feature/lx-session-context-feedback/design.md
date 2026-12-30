# lx 会话异常诊断、清理卡定位与上下文明细设计

状态：已完成实施、三路审查修复并合入 `dev`（基线 `4db4a764`，2026-12-30）。执行清单：[task.md](task.md)，审查报告：[review.md](review.md)。

## 1. 审核要点与已确认边界

| 问题 | 决策 | 不做什么 |
|---|---|---|
| `sess-18f5ad8d1bec4848-320c` | 复审后追加开发：主对话与子代理五种格式统一识别可恢复的流内临时错误，复用原请求重试预算，见 §2.3 | 不重跑子任务，不改调度、报告投递、模型选择、重试次数或工具执行 |
| `sess-18f59a6126378478-301e` | 同来源；按失败调用逐条核查，再按根因归类，给出可操作建议 | 不改 `edit` 匹配、版本或沙箱保护；不重放失败调用 |
| `Context trimmed` | 主会话中每批清理固定在当时的助手步骤间隙；运行、结束、重连、重开一致，可随历史自然滚走 | 不是固定屏幕行，不置顶，不改变滚动跟随、压缩算法或其他事件卡 |
| 上下文 tooltip | Native / Hybrid 主会话，悬停**已有** `45.2k(23%)`，400 ms；实测总量 + 主会话累计缓存命中率 + 四类压缩次数 + 七类内容估算；压缩后立即展示估算并兼容旧会话基线反推 | 不搬状态行、不新增顶边数字、不覆盖 `↓N tok`；不扩展 Web、Automation、BTW、子代理和外部代理详情 |
| 存储 | 两项功能共用一次增量迁移；新记录精确保存位置和最后有效用量对应的估算。旧记录尽力还原、无分项则只显示已知数 | 不回填伪造数据、不保存额外原文、不扫描用户数据库做修复 |

`src/ui/main_content/lx/` 是展示入口，`src/chat/agent/` 含代理能力与 CLI 执行代码；本次真实路径还包括 `chat/agent_loop`、`event/chat`、`app`、`daemon`、`db`。只改两个入口目录无法同时保证流式、重连和持久化一致。代码检索使用 Codegraph、Codebase Memory 项目清单和 3 个只读 explorer；Plan 允许的 Memory 工具仅列项目及索引，已有主 checkout 索引，未重建；未声称完成 Memory 的符号覆盖检查。关键位置回到源码核对。仓库规范以 `AGENTS.md`、`docs/standards/` 为准，三个 `docs/web/web-*.md` 所述网页驱动和浏览器资源不在本次范围。

## 2. 运行证据与诊断

证据源 `~/.lx-t-dev/logs/lx-tui.log.2026-12-29`；下列时间均为 **UTC**，北京时间加 8 小时。行号指本次读取的日志，轮转后以会话、调用和请求 ID 为准。不复制请求体、网关地址、文件正文、密钥或私人对话。只查普通日志；Plan 不能运行 SQLite，数据库问题留到批准后只读核查。

### 2.1 `320c`：第三个 explorer 在生成时失败，父会话随后正常采样

**分开看两个原因。** 上游在已经建立的流中报 500，这是子轮失败的直接原因。lx 把错误帧变成普通说明字符串，未保留可重试分类，这是为什么一次上游故障最终暴露给父会话。错误早于父轮接收报告，不是返回报告的格式校验触发。网关内部为什么发生 500，客户端无法回答；唯一可靠的追溯方法是请网关维护者按 `2026-12-29 09:00:16 UTC`、`conn:35650fac` 对照服务端记录。

| UTC / 日志行 | 事实 | 能推出什么 |
|---|---|---|
| 08:57:03 / 6185–6186；08:57:14 / 6205–6206；08:57:22 / 6236–6237 | 三次 `spawn_agent` 都是 `completed`，分别启动 `…3279`、`…32b6`、`…3335` | 创建成功不等于子轮最终成功 |
| 08:57:48 / 6301；08:59:40 / 6566 | 父轮 `generation=1` 完成；第一个 explorer 完成 | 父轮可先结束，子轮继续 |
| 08:59:44 / 6574–6576 | 子会话 `sess-18f5adba7597c868-3331`，`sub-18f5adba759caa68-3335`，请求 `req-06a53ce2`；`company/ds` 首次 HTTP 429，`ALL_TARGETS_SKIPPED`，两个候选均 `persisted_cooldown`，实际派发数 0，`retry_after_ms=3000` | 网关当时没有可用候选；lx 已按提示退避，并非完全没重试 |
| 09:00:16 / 6589–6591 | 同请求第二次尝试在流帧中收到 `api error: … [500]: Internal Server Error`，上游关联号 `conn:35650fac`；`attempts=2`、`deltas=1`、`elapsed_ms=31934`，随后 `subagent turn failed` | 最终失败来自上游错误帧。不能把它写成第二次握手 HTTP 状态，也不能仅凭 `decode failed` 推断 JSON 损坏 |
| 09:00:16 / 6592；09:02:59 / 6728；09:14:35 / 6821 | 父会话启动 `generation=2`，第二个 explorer 正常完成；父轮 `reason=complete` | 失败先于父轮续跑；2 成 1 败。是否一次投递、具体哪批触发续跑，仍以报告表为准 |
| 09:03:27 / 6736；09:29:10 / 7052 | 父会话另有 `…84327-0-0-inspect_command` 失败，后续父轮仍完成 | 这是另一次工具错误，不能和 500 合并；未见其错误正文 |

**交叉验证：不是完全没有重试。** 将三个子会话的 `agent request retrying` 与 `agent request finished` 按 `request_id` 逐一关联，只统计这三个子会话的 429 请求，不按相邻日志猜所属关系。

| explorer / 子会话尾号 | 429 后成功的请求（省略 `req-`） | 最终失败 | 最终子轮 |
|---|---|---|---|
| `3279 / 3275` | `248e5ef8`、`62649de6`、`1ed36c34` | 无 | complete |
| `32b6 / 32b2` | `4f05495e`、`305564ee`、`4843baaa`、`16e6bf98`、`3e987c2c`、`9e2827d4` | 无 | complete |
| `3335 / 3331` | `68f18428`、`e3487ba2` | `06a53ce2` | failed |

合计 **12 个请求发生 429 退避，11 个次尝试成功，1 个次尝试流内失败**。日志 6273、6323、6328、6414、6422、6436、6443、6451、6457、6463、6529、6590 均为 `attempts=2`。失败子轮自身前两次遇到 429 也成功恢复。`persisted_cooldown`、池中两个候选和 `attempted=0` 是 6575 的网关自报，只描述 `06a53ce2` 首次尝试，既非 lx 自行判定，也不证明后续 500 同源。

**为何第二次没有继续自动重试。** `src/chat/client/mod.rs:814,847` 记录错误帧；`src/chat/client/retry.rs:42–65,91–128` 先看预算、是否已经产出、服务端明示和终结错误，默认临时错误分类使用以下前缀：

```rust
if let Some(rest) = code.strip_prefix("http ")
    && let Some(status) = rest.split_whitespace().next()
        .and_then(|token| token.parse::<u16>().ok())
{
    return matches!(status, 408 | 409 | 429 | 500 | 502..=599);
}
```

第一次走 HTTP 非成功分支 `http 429 …`；第二次进入 SSE 解析，`openai/mod.rs:334–344` 读到了 `error.message`，返回 `api error: … (HTTP 500)`，不命中前缀。若 JSON 解析失败会是 `invalid json: …`。`client/mod.rs:807–825,833–858` 对正常帧与 EOF 补帧都返回默认 `AttemptMeta`，并未把上游状态带到重试策略。`agent_loop/summary.rs:222–270` 的半截流补偿也不匹配该错误。不能据此断言并发、上下文过长或某个具体后端缺陷。

**复审修正 `deltas=1`。** `client/mod.rs:307–345,371–376,393–417,947–965` 逐次创建 `attempt_deltas`，只有最终尝试进入终态日志；退避通知只经 `on_delta`，不在最终计数中。错误路径先冲刷残余内容，再追加 `Finished`。按此基线，`1` 对应最后一次尝试仅有失败终态，未记录正文、思考或工具输入。子轮终态 `usage_input=86805` 等不是该帧已输出的证明。也不能从终态日志反推上游一定未计费。

**为什么像是返回后才报错。** `09:00:16.804970` 出现 500，`.805026` 请求结束，`.814722` 子轮失败，`.818797` 父轮启动，父轮在约 4 ms 后续跑。日志 6594、6601 的父请求 `req-9019eae0` 使用 `google`，一次成功。日志 6733、6736、6739 的 `inspect_command` 则为成功、失败、成功，失败已是约 191 秒后，属于另一个事件。

1. `src/chat/agent_loop/mod.rs:838–875` 在 `StopReason::Failed` 路径直接结束，本步未进入 `ready_calls` 的参数校验。`src/event/chat/subagent/settle.rs:71–138` 先标 `STATUS_FAILED`，才合成可带 `[Partial report …]` 的报告；不是报告校验失败反过来改变子轮结果。
2. `src/event/chat/background_reports.rs:340–443` 对同 `spawn_message_id` 的成功报告可等待兄弟任务，失败报告不等。`subagent/settle.rs:416–429` 可令 `force_wake=true`；这只跳过分批等待，不绕过父轮忙碌、手动停止或没有待投报告等条件。空闲时 `collect_pending` 可能同时带回早已完成的成功报告；忙碌时走 `src/event/chat/steer.rs:482–507` 的分段路径。**这是和日志吻合的解释，不是已核实的批次内容。**
3. `src/db/chat/subagent.rs:432–489` 写逐轮报告；`src/db/chat/subagent/report.rs:38–152` 对空闲父轮在同一事务插消息、按报告 ID 标 `delivered_at_ms IS NULL` 的行。`src/event/chat/subagent/wait.rs:487–515` 也可直接领取且不插入父报告气泡。`delivered_at_ms` 只能证明标记被更新，不能独立证明谁消费、界面展示次数或模型读懂了内容。批准后对照子任务 `spawn_message_id`、逐轮报告、父消息和直接领取路径。

**Build 阶段只读核库结论（`~/.lx-t-dev/db/lx.db`，`user_version=58`，`PRAGMA query_only=ON`）**：

- **子代理报告与投递（DB 事实）**：三名 explorer 均由同一父消息 `msg-18f5ad8d1bf50a78-3211` 派发，各自仅 1 条报告记录（无 `rep-legacy-*`、无重复投递）：
  - `sub-18f5adb5f830c608-3279`（`completed`）：报告 `rep-18f5adda9a15e880-4eab`（`completed`），完成于 `1798534780603`（08:59:40.603 UTC），投递于 `1798534816816`（09:00:16.816 UTC）——按兄弟屏障等待，直到 `3335` 失败触发 `force_wake=true` 才与 `3335` 同毫秒合批投递到父消息 `msg-18f5ade30887a918-527c`（`turn_index=1, sequence=3`）。
  - `sub-18f5adba759caa68-3335`（`failed`）：报告 `rep-18f5ade30864aff8-527b`（`failed`），完成于 `1798534816814`（09:00:16.814 UTC），投递于 `1798534816816`（同批进入 `msg-18f5ade30887a918-527c`）。
  - `sub-18f5adb89d156d20-32b6`（`completed`）：报告 `rep-18f5ae08d0014a10-7af8`（`completed`），完成于 `1798534979076`（09:02:59.076 UTC），投递于 `1798534989648`（09:03:09.648 UTC），单独投递到父消息 `msg-18f5ae0b462b47c0-7b19`（`turn_index=2, sequence=5`）。
- **父会话独立工具失败（DB 事实）**：`gemini-14236935709415184327-0-0-inspect_command`（`turn_index=2, sequence=6, position=4`，`1798535007646–1798535007647`）为 `permission_denied`（在只读 `inspect_command` 中调用了未放行的 `git ls-tree` 子命令），与 `req-06a53ce2` 的上游 500 及子代理回报完全无关。

**规避**：遇到 `ALL_TARGETS_SKIPPED` 先看模型池冷却与可用配额，按返回的退避等待；多个只读任务同时走同一池时可分批或选择已确认健康的替代模型。用 UTC、`req-06a53ce2` 和上游关联号排查网关，不把限流直接定性成余额不足。两份成功报告继续使用，只在缺口确实存在时重派失败的只读子任务；有写副作用的工作先核对已提交结果，不盲目重跑。此次不做「匹配字符串里任意 500 即重试」的补丁。

### 2.2 `301e`：13 条工具失败，具体错误码尚未从库中取得

筛选条件：`session=sess-18f59a6126378478-301e call_id=.*status="failed".*is_error=true`，`rg -c` 计数 13。按父会话精确匹配，不把 `parent_session`、缓存诊断或 `cancelled` 算成工具失败。普通日志没有给出这些调用的失败正文；按发生秒筛选工具 WARN/ERROR 亦无匹配。表内 `gemini` 列的短号应拼到 `gemini-294097629875831<短号>-0-0-edit`，不凭 `call_…` 猜工具名。

| 日志行 | UTC | pane | 调用标识 | 目前能确认 |
|---:|---|---:|---|---|
| 1603 | 03:03:38 | 33 | `call_2e334421bbdf455eaaba4ad6d48d1fcc` | failed，99 B |
| 1729 | 03:03:58 | 33 | `call_4604d8fe2f1e4ec8b1dab502df7590cc` | failed，139 B |
| 2333 | 03:13:41 | 33 | `call_228d705565cf401fbc82311f0b70e851` | failed，297 B |
| 3288 | 04:15:40 | 37 | `5895` | edit；3291 有后续 edit 成功 |
| 3312、3315 | 04:17:13、04:17:28 | 37 | `5903`、`5904` | 连续两次 edit 失败；3318 成功 |
| 3342 | 04:18:46 | 37 | `5913` | edit；3345 read、3348 edit 成功 |
| 3363、3582 | 04:19:39、04:40:16 | 37 | `5920`、`5993` | edit；3366、3585 有成功调用 |
| 4895、4911 | 07:08:21、07:09:04 | 49 | `6293`、`6298` | edit；4902、4914 有成功调用 |
| 4929、4974 | 07:09:35、07:11:47 | 49 | `6304`、`6319` | edit；4932、4977 有成功调用 |

日志 2492、3714、5104 显示对应时段之后父轮均有 `complete`；这不证明失败任务已由紧邻成功调用修复，更不证明目标文件相同。三个不同 pane 也不是并发覆盖证据。**尚不能下结论说十次都是版本冲突或补丁不匹配。**

#### 2.2.1 定位到哪一层，尚缺什么

按 `session=…301e call_id=gemini-.*-edit status=…` 分别统计，**157 次 completed、10 次 failed，10/167 约 6.0%**。分母只有可由 ID 确认且为这两种终态的 Gemini edit，不含三个工具名未知的 `call_…`，也不是全会话工具失败率。十次失败集中在两个时段，耗时 3–12 ms。`5903`、`5904` 之间有新一轮模型请求，`5913` 后有一次 read 再 edit；说明流程能继续，但没有证据证明重发了相同参数或读写了同一文件。

| 层次 | 当前证据与判别规则 |
|---|---|
| 模型/协议 | `src/chat/agent_loop/mod.rs:868–876`：未闭合或冲突的工具调用可终止整步；已闭合但畸形的参数可进入工具级失败。不能把有 `tool call settled` 的 13 条一概称为 SSE 解码失败 |
| 工具执行与写库 | `src/event/chat/tool_calls.rs:392–424,620–638` 仅在工具结算入库成功分支记录 `tool call settled`；入库失败另记 `tool result persistence failed`。这 13 条是**成功记下失败结果**，不是这 13 次工具结算写库报错，也不能推断文件一定未变 |
| 错误信息 | 同文件 `:736–744` 的 `error_text` 最多 512 字符。`src/chat/tools/output/file.rs:65–82` 的通用失败 JSON 提供 `tool=error`、`code/message/changes`。以 `t.name` 定工具名而非 `$.tool`；若是进程结果按其真实结构分类，不把缺 `$.code` 当成功 |
| 状态与 UI | `src/chat/tools/types.rs:453–468` 普通命令非零退出不等于工具失败；取消、崩溃恢复的 interrupted 单列。`src/app/update/chat/view.rs:120–158` 重载时可重判旧命令。13 是指定日志过滤口径，不是所有屏幕红字数量 |

#### 2.2.2 `edit` 两条路径不能混诊

`src/chat/tools/edit.rs:61–74` 按参数中是否存在 `patch` 分流，不由 Gemini 前缀决定。只检查 JSON 键是否存在，不能记录旧文、新文或补丁正文。

| 入口 | 真实行为 | 失败后的第一步 |
|---|---|---|
| `path + old_string + new_string` | `edit/replace.rs:194–210,248–259,292–358,444–465`：锁内核对当前镜像；精确、Unicode、行尾空白、公共缩进四级匹配；缩进容错档必须唯一 | 先看 `old_string not found` 与 `matches N places` 的区别。未命中查行号前缀、旧版本或替换已生效；多命中加周围独有原文，不能用 `replace_all` 掩盖歧义 |
| `path + edits[]` | 同文件 `:55–167,268–290,315–324,361–428`：单文件、逐项匹配前项修改后的工作副本，整批确认后写入。匹配失败时未提交前面的内存替换；成功也可能跳过 no-op | 定位 `edits[#n]`，核查第 n 项依赖的旧串是否已被前项改变。保留未提交的有效项，移除已验证无须修改的项，按依赖顺序重建整个批次 |
| `patch + read_versions` | `edit.rs:198–249,517–557`、`edit/locate.rs:154–206,220–345`：预检后按文件提交，后一个文件失败可能带回前面已写的 `changes`。乱序定位有回退，但拒绝重叠等歧义 | 先核对已提交集合与当前文件，仅重做剩余文件；上下文锚、旧行、纯插入、末尾标记和重叠分别处理。不要整批重放 |

`stale_read` 也不是“肯定没有先 read”。未传显式版本且没有读登记的 `edit` 不能仅凭这一点判失败；若显式版本不符、发现外改且原文已不匹配、或预期不存在的目标已出现，则可能走版本保护。唯一匹配的 Update 在部分外改场景仍可带警告提交。见 `src/chat/tools/read_version.rs:233–271,320–358`。另发现 `src/chat/tools/cwd.rs:388–408` 的自动目录切换目标提取只接受单项替换字段，和 `edits[]` 入口不完全一致；只有**批量模式 + 路径/沙箱证据**齐备才值得单独复现，不能认定为本次根因，不顺手修改。

**审批后只读取证**：先确认 `~/.lx-t-dev/db/lx.db` 存在，用 `sqlite3 -readonly` 和 `PRAGMA query_only=ON`，不用会自动迁移的应用入口。以下为参数化查询草案；`:sid` 绑定完整会话 ID，不输出原始参数或结果体。先查列与计数，再按需在本地将错误文本归类、脱敏。不要用 `immutable=1` 忽略活动 WAL。

```sql
SELECT m.turn_index, m.sequence, t.position, t.call_id, t.name, t.status,
       CASE WHEN t.name='edit' AND json_valid(t.arguments_json) THEN
         CASE WHEN json_type(t.arguments_json,'$.patch') IS NOT NULL THEN 'patch'
              WHEN json_type(t.arguments_json,'$.edits') IS NOT NULL THEN 'batch'
              WHEN json_type(t.arguments_json,'$.old_string') IS NOT NULL THEN 'single'
              ELSE 'other' END END AS edit_mode,
       CASE WHEN json_valid(t.result_json)
            THEN json_extract(t.result_json, '$.code') END AS code,
       CASE WHEN json_valid(t.result_json)
            THEN json_array_length(t.result_json, '$.changes') END AS changed,
       t.started_at_ms, t.completed_at_ms
FROM agent_tool_call t JOIN agent_message m ON m.external_id=t.message_id
WHERE t.session_id=:sid AND m.session_id=:sid AND t.status='failed'
ORDER BY m.sequence, t.position;
```

```sql
SELECT a.external_id, a.child_session_id, a.spawn_message_id,
       r.external_id, r.child_user_message_id, r.status,
       r.completed_at_ms, r.delivered_at_ms
FROM agent_subagent a LEFT JOIN agent_subagent_report r
  ON r.agent_id=a.external_id
WHERE a.parent_session_id=:sid ORDER BY r.completed_at_ms, r.external_id;
```

#### 2.2.3 如何判定已恢复，而不是仅仅没再报错

1. 以 `(session_id, call_id)` 对账；三条不透明 ID 逐条查名称，十条 `edit` 补 `edit_mode`。若不是通用错误 JSON，按实际结果结构核实，`NULL` 与空 `changes` 不是一回事。对同一子轮的多个报告按 `(agent_id, child_user_message_id, report_id)` 审查，辨别 `rep-legacy-*` 同步行，不用 `DISTINCT` 提前抹去重复证据。
2. 仅在本地对必要的 `$.message` 做模式归类，`error_text` 是后备而非无损原因。记录 `零命中 / 多命中 / 外改 / 已应用提示 / 重叠 / 参数冲突 / 其他` 等短标签和项号；原文可能含匹配预览，不复制进报告。显式区分 `changes` 已提交数和 skipped no-op 数。
3. 查同一会话同一目标的前次读、前次成功写和下一次成功写。单项替换比较作用目标与预期新内容是否对应，批量逐项比较，补丁逐文件比较。目录切换或移动导致路径不确定时标未知。只输出比较结论，不输出文件内容。即使同路径也可能是不同改动。
4. 结果分 `已证实同一变更完成 / 部分已提交 / 后续同目标但意图不明 / 未见恢复 / 记录缺失`。若库已清理或记录被 rewind，列缺失项并请用户补脱敏卡片，不查其他库或 payload。所有 13 条均有独立结果；同一条若含多个子原因，计数只按主因一次。

| 若核实为 | 避免方式（不是对本次的预判） |
|---|---|
| `patch_context_mismatch` | 回读同一目标附近原文，区分零命中、多命中和块重叠；选唯一短上下文，合并重叠改动，同文件按原始行序一次提交 |
| `stale_read` | 重新读取最新版本并对比改动，避免多代理写同一文件；按最新原文重新定位，只重做未提交部分，不绕开版本校验 |
| `patch_invalid` / `invalid_arguments` / `no_changes` | 校验工具契约、补丁边界及新旧差异；已达目标则停止，不循环发送相同参数 |
| `not_found` / `path_unresolvable` / `offset_out_of_range` | 先核对当前工作目录、路径和行范围，移动后重定位 |
| `mcp_error` / `timeout` / `sandbox_denied` 等 | 结合对应工具的具体诊断检查可用性、范围或模式；缩小请求、选允许的只读能力，不绕过限制 |

**Build 阶段只读核库结论（`301e`，`已定位 13 + 证据不足 0 = 13`，库中无额外失败行，所有 13 条 `changes = 0` 即零部分提交）**：

| 类别 | 数量 | 入口/模式 | 错误码与细类 | 代表调用 ID（`turn/seq/pos`） | 触发条件与代码位置 | 恢复判定 | 下次如何避免 |
|---|---:|---|---|---|---|---|---|
| `web_search` 参数约束 | 1 | `other` | `invalid_arguments`（参数约束冲突） | `call_2e334421bbdf455eaaba4ad6d48d1fcc`（`0/1/21`） | 查询参数不满足 schema 约束（参数校验层） | 未见恢复（`changes=0`） | 按 schema 校验必填/互斥与长度上限 |
| `search` 路径不存在 | 1 | `other` | `not_found`（路径不存在） | `call_4604d8fe2f1e4ec8b1dab502df7590cc`（`0/1/33`） | 目标路径不存在（文件工具路径解析） | 未见恢复（`changes=0`） | 先用 `glob` 或确认相对路径再 `search` |
| `read` 路径不存在 | 1 | `other` | `not_found`（路径不存在） | `call_228d705565cf401fbc82311f0b70e851`（`1/4/148`） | 目标文件不存在（`read` 路径解析） | 未见恢复（`changes=0`） | 先确认路径存在再读取 |
| `edit` 多处命中（批量） | 6 | `batch`（2–4 项） | `patch_context_mismatch`（全部为 `multi_match(2)`） | `…5895`（`5/21/161`）、`…5913`（`5/21/189`）、`…5920`（`5/21/199`）、`…5993`（`5/21/290`）、`…6293`（`11/34/49`）、`…6304`（`11/34/61`） | 均已有 `prev_read=true`，因 `old_string` 在目标文件命中 2 处触发唯一性拒绝（`src/chat/tools/edit/replace.rs:248–259,361–428`），未写盘 | 5 条已证实同一变更完成（下一紧邻 `edit` 含全部新串）；`…5913` 重读后下一次 `edit` 命中 3/4 项，标「后续同目标但意图不明」 | 扩大 `old_string` 前后独有上下文行，避免短片段多命中 |
| `edit` 多处命中（单项） | 4 | `single` | `patch_context_mismatch`（`multi_match(2)` x3、`multi_match(3)` x1） | `…5903`（`5/21/174`）、`…5904`（`5/21/175`）、`…6298`（`11/34/54`）、`…6319`（`11/34/84`） | 均已有 `prev_read=true`，`old_string` 命中 2–3 处拒绝替换（`src/chat/tools/edit/replace.rs:248–259`），无 `stale_read`、无 `patch` 模式、未写盘 | 全部 4 条已证实同一变更完成（下一紧邻 `edit` 扩充上下文后成功） | 首次即附带足够唯一上下文；连续两次多命中时先读周围代码再改 |

- 关键辟谣：10 次 `edit` 失败中 **0 次 `stale_read`、0 次 `zero_match`、0 次 `patch`、0 次部分提交**；全部是因 `old_string` 上下文过短导致的多处命中保护生效。`src/chat/tools/edit*` 与 `cwd.rs` 均未修改。

**现在就可执行的防错策略**：第一次 `edit` 失败先确认有无已提交内容，再读失败片段。连续两次同目标同类型失败时停止原样重发，重新校验路径、唯一上下文和批次依赖；同一文件只交给一个写入者。若每次都依赖完整日志文本才能判断，后续可另案在 `tool call settled` 增加稳定工具类别、错误码、匹配子类和已提交数，禁止打印参数、错误预览或路径。这个可观测性方案与修改匹配引擎一样，**不在本次实现范围**。

### 2.3 本次新增开发：修复主、子代理的流内临时错误漏判

#### 2.3.1 已有两层重试，缺口发生在第一层

| 环节 | 现状 | 本次改动 |
|---|---|---|
| 主、子入口 | `src/event/chat/stream_start.rs:964–994`、`src/event/chat/subagent/launch.rs:540–565` 都调 `run_stream_with_log` | 按请求用途限定，不按供应商、代理昵称或模型名开关 |
| 客户端单次模型请求 | `src/chat/client/mod.rs:294–417` 的一个循环；`retry.rs:9–20,42–65,91–128` 允许特定 HTTP 错误、连接失败、超时等在未产出时退避。总上限 5 次重试，超时最多占其中 3 次 | 在同一决策点接入明确的流内临时错误。首次请求加 5 次，最多 6 次发送；主、子**各自的每个请求**独立计数，不是共用全会话的 5 次，也不是每种错误各有 5 次 |
| agent loop 的部分输出补偿 | `src/chat/agent_loop/summary.rs:216–270`、`mod.rs:838–860`：仅特定传输断流、已有部分文字/思考、无工具输入且未收到响应完成时，连续补偿上限 1 次，还受取消、预算约束 | 不扩展此列表。不把业务错误伪装成断流以便重试，也不给两层各添一份流内预算 |
| 工具和报告 | 工具 `failed` 由模型接收；子轮终态才结算报告 | 不重放 edit、命令或已完成工具，不重建子会话，不自动换模型/清空上下文，不再触发一轮父级委派 |

本次覆盖 `RequestPurpose::Chat`、`HybridChat`、`Subagent(_)`、`SubagentFinalSummary`；后者仍属于子代理采样，不是 `/compact`。`ExecTurn`、`Btw`、`CompactSummary`、`Report`、标题等辅助用途不获得新增重试资格。按实际用途审查调用点，不能只看 `StreamLog.kind`；不改变现有的 HTTP 非成功分支与已有重试语义。外部 ACP、网页驱动、Automation 不走这套适配器，不在范围内。

#### 2.3.2 五个 transport，四个解码器，两种失败出口

下表是本项目源码行为，不是对所有第三方实现的保证。`src/chat/transport/mod.rs:173–186,194–226` 是分派依据；只有 `openai-compatible` 有本次真实失败样本，其他格式应以本地合成帧覆盖。

| transport | 源码与现有出口 | 需要提取的信号及反例 |
|---|---|---|
| `openai`、`openai-compatible` | `openai/mod.rs:334–344,663–670`：`error.message` 变为截断后的 `Err("api error: …")` | 在截断前读取错误对象的状态、类型及码。兼容本次只有说明文本可用的网关形状。不能扫描 `choices` 正文里的数字 |
| `openai-responses` | `responses/mod.rs:415–435`：`type=error` 返回 Err；`response.failed` 从 `response.error` 生成 `Finished(Failed)`，并非 Err | 两条都带分类；`response.incomplete` 保持原截断语义，正常 `response.completed` 不可误判。仅改 `Err` 分支会漏掉 `response.failed` |
| `anthropic` | `anthropic/mod.rs:798–802`：`type=error` 当前只读顶层 message | 同时识别嵌套 `error.type/message` 与既有顶层形式；明确过载可候选，普通 `api_error` 无额外证据不补试。`message_stop` 或工具输入后禁重放 |
| `google` | `google/mod.rs:541–552`：`error.message` 返回 Err | 优先看 `error.code` 数字及 `error.status`；`UNAVAILABLE` 与无明确信号的资源耗尽分开。`usageMetadata`、正常候选及拦截结果不当作临时错误 |

#### 2.3.3 最小实现契约

**错误身份与展示字符串分离。** 保留 `StopReason`、用户可见的最终错误、协议帧和既有日志关联 ID。复用解码器已解析的错误对象，不在每个成功 token 上重复解析 JSON。`StreamDecoder` 增默认只读访问器，四个解码器只在已有错误出口记录本次尝试的失败分类，重建 decoder 自然清空。类型和命名为草案：

```rust
enum StreamFailure {
    Transient { status: u16 },
    Terminal,
    Unknown,
}
// None 表示不是上游错误帧，不能和已识别但不可判定的 Unknown 混用。
fn stream_failure(&self) -> Option<StreamFailure> { None }
```

1. **识别**：只在协议定义的错误对象或错误事件里看状态，优先明确 `status/status_code`、数字 `code` 或已识别的语义码。首版候选仅 `429`（临时限流）、`500/502/503/504`、明确的 `overloaded_error` / `UNAVAILABLE` 等价过载。符号映射只用于内部分类，不把映射结果冒充握手 HTTP 状态。`429` 需速率限制或具体等待提示，不因含糊的 quota/资源不足自动重发。
2. **否决优先**：复用 `retry.rs:137–212` 的终结错误和上下文超限判断，并检查结构化类型。鉴权、硬配额、计费、内容策略、无效参数、模型或工具不支持、上下文超限、冲突状态，以及 `x-should-retry=false` 都不能被文字中的 500 覆盖。未知错误仍失败；现有 HTTP 头的处理顺序不改。成功建流的响应头当前未进入错误分支，要在 `client/mod.rs:657–709` 取流前保留适用的显式否决和等待提示，`true` 不能单独把未知流内错误升级为可试。
3. **本次回归样本**：若无有效结构化临时状态且没有终结/冲突证据，仅允许在错误 message 中识别严格的网关标记，例如 `provider — [500]: Internal Server Error (request_id: …) (HTTP 500)`；要求两处三位数一致且在允许集合，末尾锚定、无任意子串搜索。`500 tokens`、普通正文、`[403] … (HTTP 500)`、错误类型与文案矛盾都不能重试。不要绑定真实网关地址、模型名或请求 ID。异常 ID 仅作本次取证，不进测试夹具。
4. **传播**：`client/mod.rs:796–859` 的普通帧和 EOF flush 走同一套错误元信息收集；`:881–888` 的 `Finished(Failed)` 同样携带分类。`response.failed` 后若连接迟迟不结束，不能把明确失败覆写成超时；识别失败终态后及时结束本次尝试，复用已有 `Finished`，不得再补第二个。`finalize_partial` 冲刷残余后再判真实输出，保留未闭合工具输入检查。协议错误、截断工具参数、超大帧不借此获得新资格。
5. **决策**：在 `AttemptMeta` 增可选分类，`should_retry_attempt` 在既有预算和产出检查后处理新增分支。非目标用途保留原行为。只要有正文/思考、工具输入任一阶段、尚在 decoder 缓存的工具、签名等已经发布的内容、`ReasoningEnded`、`ResponseFinished` 或已成功的终态，均不重放；单独的失败 `Finished` 不当作成功产出。对新增流内分支，遇到已上报的非零用量/费用也保守停下，防止前次尝试的数字污染下一次；原 `usage_only_delta_does_not_block_retry` 等既有普通 HTTP/断连规则不改。
6. **执行**：沿用 `compute_retry_delay`、现有退避抖动、`Retry-After` 上限和 `wait_cancel`。若可试，计数只加一、发送同请求，保持相同模型、请求体和工具声明，创建新解析器。失败 attempt 只向外发原有 `Retrying`，不提前结算子轮、不生成失败报告；最终只保留一次终态和一次本地用量结算。上游实际是否重复计费不可由客户端保证。取消或用户停止优先；持续失败到预算上限仍真实回报最后原因，保留已有 partial report 行为。

决策草案只描述新增分支，不用 `is_transient_code` 全局模糊匹配 `api error:`：

```rust
// 进入此处之前已校验取消、失败终态、预算和真实产出。
if in_scope && let Some(failure) = meta.stream_failure {
    return matches!(failure, StreamFailure::Transient { .. })
        && !meta.terminal_error && meta.should_retry_header != Some(false)
        && !meta.open_tool_input && !has_exposed_state(attempt_deltas);
}
// 否则沿用现有 HTTP / 网络重试路径。
```

**本次若已修复会怎样**：第 1 次收到 429，退避后发送第 2 次；第 2 次若只有样本形状的上游错误、没有其他否决信号，消耗第 2 个重试名额后发送第 3 次。第 3 次能否成功由网关决定。既不保证修好上游，也不自动重派已经做过工作的子代理。

#### 2.3.4 必须用离线回归证明的条件

| 场景 | 判定标准 |
|---|---|
| 实际序列的脱敏复现：429、流内 `[500] … (HTTP 500)`、正常完成 | 正好 3 次发送、2 个 `Retrying`、1 个最终 `Finished`；同一逻辑请求。子代理仅最终成功报告一次，父轮不因中间异常启动 |
| 五种格式分别跑主对话和子代理 | 每组至少 1 个明确临时错误后成功、1 个终结错误。额外覆盖 Responses 的两个出口、正常帧/无末尾空行的 EOF 帧、Anthropic 嵌套错误和 Google 符号状态 |
| 正文、思考、工具开始/片段/结束、未闭合工具、响应已结束、用量已暴露 | 新分支不重发；工具不执行第二遍，错误不能污染下一步 tooltip。确认已有断流补偿测试仍通过 |
| 永久配额、鉴权、上下文超限、501、未知 code、误导文本、结构冲突 | 即便 message 包含 500 也只发送一次，返回原失败原因，不自动换模型 |
| 持续 503、混合 HTTP/流内错误/超时、退避中取消 | 总重试不超过 5、超时重试不超过 3，取消后不再发送；耗尽只结算一份最终失败报告，不重复计费或唤醒 |
| 非目标用途和原有工具错误 | 原有请求次数、`StopReason`、`tool call settled`、报告投递和计费口径不变。不得用线上模型或真实用户会话做回放 |

## 3. 交互目标

Before（同一条 assistant 边生成边追加，清理在 A 后发生）

┌────────────────────────────────────┐
│ Tool A                             │
│ Tool B                             │
│ Answer streaming                   │
│ Context trimmed                    │
└────────────────────────────────────┘
  │
  ▼
After（逻辑块示意，省略已有空行及装饰）

┌────────────────────────────────────┐
│ Tool A                             │
│ Context trimmed                    │
│ Tool B                             │
│ Answer streaming                   │
└────────────────────────────────────┘

Before（输入框下方原有数字）

┌────────────────────────────────────┐
│ >                                  │
├────────────────────────────────────┤
│ Model  45.2k(23%)           $0.24  │
└────────────────────────────────────┘
  │
  ▼
After（仅悬停，示意值，不增加永久行）

┌────────────────────────────────────┐
│ Context  45.2k / 200k (23%)        │
│ Remaining                   154.8k │
│ Input 43.2k            Output 2.0k │
│ Estimated input                    │
│ System                       ~4.0k │
│ Tool definitions             ~6.0k │
│ Summary                      ~3.0k │
│ User / context               ~5.0k │
│ Assistant                    ~7.0k │
│ Tool calls                   ~1.0k │
│ Tool results                ~16.0k │
└────────────────────────────────────┘
┌────────────────────────────────────┐
│ Model  45.2k(23%)           $0.24  │
└────────────────────────────────────┘

估算示例合计 42k，实测输入 43.2k，故意不相等。浮层不挤动历史或编辑器，收起后原位恢复。内容均为英文，最终沿用项目数字格式、边框、透明背景和颜色。

## 4. `Context trimmed`：稳定的消息内间隙

### 4.1 为什么仅改排序不能修好

- `src/chat/agent_loop/mod.rs:710,747` 在采样前及吸收 steer 后执行治理；`micro_compact.rs:318–355` 先交给 host 标记旧工具，再把模型侧结果替换为占位。**被清理的工具可能来自很早的轮次，不是事件出现位置。**
- `src/event/chat/host.rs:665–711` 目前 `Ok(_)` 就从各窗格各自构卡。`src/app/state/lx/compact.rs:247–351` 在线取 `messages.last().sequence`，重载取清理时已创建的最后消息序号并与工具所属序号取最大。`src/db/chat/tools.rs:413–449` 只存 `context_cleared_at_ms`；卡 ID 为 `trim-{ms}`，同毫秒两批还可能碰撞。
- `history/timeline.rs:139–194,242–246` 同序号先推整条 `Message` 再推 `Compact`；`history/snapshot.rs:531–575` 一次发出所有 `steps` 和 `tail`。同消息持续变高，独立卡自然一直在末尾。改为消息时间戳、改变同序号优先级、暂停自动滚动都不能插入中间。
- `src/daemon/coordinator/engine.rs:1183–1205` 还按时间拼 ID 查找刚生成的卡；`src/db/service/chat_load.rs:299–302` 和 `src/event/chat/rewind.rs:613–621` 又会从工具重建。只改 UI 本地数组会在对账时被覆盖。

### 4.2 拟定数据契约和事务

采用**显示间隙而非模型步骤**。复用 `CompactNoticeView` 的 `id/sequence/created_at_ms` 和 `LxCompact` 的展开状态，补可选 `trim_anchor`，非 trim 一律 `None`。新批次由 `EventHost::mark_tools_context_cleared` 在入队前用 `db::new_external_id("trim")` 分配 ID，随 `MarkToolsContextCleared` 传递，daemon 直接按该 ID 探测；不改变 `AgentHost` 原有清理接口和 CLI 无头调用的语义。时间仍表示真实触发时刻，不充当唯一键。

```rust
// 设计草案：持久化的小型定位数据；不含工具参数、消息正文或像素坐标。
struct TrimAnchor {
    batch_id: String,
    assistant_id: String,
    before_position: i64,
    ordinal: u64,
    left_call_id: Option<String>, // 仅当左侧显示单元为工具时提供
}
```

`before_position` 是触发时 `ChatMessageView::next_position()`，即 `max(position)+1`，空消息为 0（`src/app/state/lx/chat/steps.rs:566–575`）。语义为已有 `< p` 的块在前，未来 `>= p` 的块在后。不占用真实 position，不写伪 `part`、`tool`、`agent_context_injection`，不让卡进入 prompt、复制原文或账单。`ordinal` 是同一助手片段内清理的递增序号，区分同一空隙同一毫秒的多个批次；恢复时取已知最大值续排。最终以 `(before_position, ordinal, batch_id)` 排序。

1. 对 Native / Hybrid 主轮，以 `src/event/chat/mod.rs:1231` 的 `active_assistant_id(state,key)` 校验 pane、session、generation，再取对应 streaming 消息；从**权威执行窗格**冻结一次 `assistant_id/sequence/next_position/ordinal`。先应用已排队的前序流增量，后续采样等待现有回执。没有合法主轮时拒绝迟到事件，不以另一个窗格的末条消息冒充。子代理、BTW 和 CLI 保持其原有处理。
2. 建议在 `agent_tool_call` 新增可空 `context_trim_anchor_json TEXT`，**与原 `context_cleared_at_ms` 同一 UPDATE、同一事务**写入各实际命中的行。同批重复一个小型定位值，换取不新建事件表、不重写历史工具输出、不在加载时额外 join。原 `message_id` 仍是工具所属消息，绝不能改成触发消息。事务校验会话归属及锚点确属该会话的 streaming assistant；由 DB 返回实际新标记的 ID（或等价结果），只按实际集合生成卡。无新行不发卡，部分已标记不重复统计；真正的缺行或事务失败不得宣称已同步，按原失败路径跳过内存清理。保留只更新 `IS NULL` 和原始结果不变的契约。
3. 同一份卡按 ID 幂等发到同会话各窗格。只在提交成功后插入、标 dirty、广播；禁止在渲染取库或按帧重找锚点。同 ID 重放不重复，重载保留仍在的 `expanded`。不改变 `active=false`、`auto=true`、非 rewind 目标和 `clear_context_tokens=false`。
4. `src/db/chat/mod.rs:355`、`src/db/chat/tools.rs:382,456` 两个 SELECT 与共用行映射一起追加字段。恢复先按 `batch_id` 分组，在本会话中按 `assistant_id` 找唯一消息并取其 sequence；不能只用毫秒或工具归属分组。`/rewind` 删除锚消息后不把新卡挪给幸存的旧工具，也不修改幸存工具的回放标记。新批次缺目标的临时快照先挂起，目标到达再显示；完整重载确认为已删除则不展示。原 `/fork` 未复制清理标记（`src/db/chat/fork/rows.rs:206–215`），不借此任务改变 fork 回放策略或引用原会话 ID。
5. 旧行 `NULL` 保持 `trim-{ms}` 合批，按现有时间规则确定消息。只有 `started_at_ms`、工具时间等给出无歧义的前后分界时才推导间隙；时间缺失、同毫秒歧义或无有效助手消息，沿用原消息级卡。旧行不反写；损坏的扩展元数据不阻断会话加载，不把缺失目标的新批次当旧批次随意漂移。

**复审补充：顺序由谁决定。** `batch_id` 是入队前分配的不透明关联键，不负责排序。只有主轮权威事件处理器在前一批提交且 upsert 后，从本片段已落地的锚点中取 `max(ordinal)+1`（首批为 0），同一 `RequestKey` 的下一次采样受 host 回执串行约束，不在各客户端重算。DB 事务确认归属、写锚点并返回准确的 `newly_marked_call_ids`；实际集合为空不插卡。载入时同批锚点必须一致，损坏行不伪造一个旧批次；可由有效同批记录恢复时只认一张卡，无法归属的坏行只保留原工具清理标记。

`steps.rs:605–633` 的 `push_tool_at`、`sync_tool_position` 可能让临时位置改变。正常触发在前一轮工具结算之后，禁止用尚未确认 position 的工具作为唯一定位依据。若左侧是工具，记录**触发时紧邻的父工具** `left_call_id`（不是候选清理集合中的最后一个 ID）；回放和位置对账时优先解析其当前原始位置并取其后间隙。工具未水合时等目标到达，完整历史中确实缺失时退回保存的 `before_position`。若左侧不是工具，直接用保存的间隙。跨卡插入、重新定位及同毫秒事件必须在回归中覆盖。对 N 个工具，该方案为 N 次既有更新各附一份相同的小锚点；不写 N 份明细列表。用 1/100/1000 行测试事务及列字节增量，确认无额外逐行查询。

### 4.3 组装、绘制、点击必须共用一个边界

| 位置 | 改法及约束 |
|---|---|
| `history/timeline.rs`、`history/snapshot.rs:190–265` | 在构建一次快照时分流锚定 trim；外层遍历跳过内联项，原检查点下标不重排。按消息 ID 预分组，避免每条消息全扫所有卡。不要先加条目间空行再跳过。每条消息仍只有一段 `MessageRows` |
| `history/snapshot/steps.rs:16–139` | 把现有显示顺序按间隙分段，段前、段间、末尾发卡；空步骤也显示。`display_step_indices()` 处理的 auto-cd、附属 Hook 和父工具视为同一显示单元，不按重排后的数组下标判断原始 position。没有卡走原路径 |
| `src/app/state/lx/chat/queries.rs:122–226,236–315` | 给摘要探测、前后扫描、收起清理传同一个原始区间 `[lo, hi)`；不只截短 `group.end`，否则前导思考会绑定到另一侧工具，或点击清掉另一组状态。主页面 `viewport.rs:534` 与 `sticky.rs:104` 同用边界，其他详情维持无限制的旧入口 |
| `history/tool_summary.rs:56–72`、`snapshot/steps.rs` | 同名工具、折叠摘要、展开体、Hook 组均在间隙处截断；左右两段分别选 anchor，并各自展开。生成 `BlockSource::Compact` 时复用 `snapshot.rs:464–502` 的绘制与 `CardKind::Compact` 点击面，抽出产出单块的部分，不再推第二个 `SnapEntry` |
| `src/app/state/lx/chat/stream.rs:73–119` | 下次采样若又是同类文本，不能 `push_str` 回前一间隙左侧。用当前消息的末端边界阻断跨界合并，首次新内容开新 part，后续照常合并。保留已有签名配对和 reasoning 完成规则，不拆已结算工具、不凭空产生空正文 |
| `history/cache/signature.rs:250–267`、`cache/block_signature.rs:126` | 快照指纹覆盖身份、锚点、排序、折叠和可见元信息；块指纹复用内容，避免仅改变位置命中旧几何。新增/恢复/展开时失效，不逐 token 重建所有静态块 |

建议由 `LxCompact` 提供按消息取边界的纯函数，供 `app` 主会话操作和快照共用；流增量入口从同一边界派生是否禁并，避免平行维护第二份卡状态。关键结构伪代码：

```rust
let raw = &message.steps; // 原始 position 有序，绝不是 display_step_indices()
let mut lo = 0;
for notice in ordered_trims_for_message {
    let cut = resolved_boundary(raw, notice); // 优先左侧父工具的已确认位置
    let hi = raw.partition_point(|step| step.position() < cut).max(lo);
    emit_display_units_for_raw_range(lo..hi, &mut has_previous);
    emit_trim_block(notice, &mut has_previous); // 只由快照补一行
    lo = hi;
}
emit_display_units_for_raw_range(lo..raw.len(), &mut has_previous);
// 统计、附件、轮末提示仍只在 message.tail 调用一次。
```

`hi` 是原始步骤上界。先建立一次父工具与附属 Hook、auto-cd 的对应关系，按父工具原始索引分配整个单元，同单元不得分置卡片两边，最后按既有显示顺序画。禁止对重排后的显示数组二分；不要在每段重扫全量显示顺序。已过滤的空正文不计空行。自动跟随到底部时卡可以滚出视口；用户回滚时不因新卡强制跳转。

### 4.4 Daemon 一致性

`CompactNoticeUpdated` 携带可兼容的新字段，保留 `revision` 及旧模式。`src/daemon/coordinator.rs:700–719` 除发 SSE 外，将当前执行期已提交的锚定卡按 ID 放入 live 投影；`LiveTurnSnapshot` 加默认空的卡列表，按当前执行期限制，不复制整段历史。`src/app/update/chat/daemon/projection.rs:427` 先还原消息和步骤再合并，按 `snapshot_seq`、会话和活跃片段处理乱序。封口前后、`TurnSegmentStarted`、reconcile 和重连均不得给旧卡重选位置。DB 已有卡与 snapshot、SSE 同 ID 只画一次；旧客户端只认识 `sequence` 时可退化为原显示。新字段 `#[serde(default)]`，不新增强制协议事件种类。

## 5. 上下文 tooltip：一份快照，两种精度

### 5.1 数据来源与计算

`src/ui/main_content/lx.rs:322–325` 画 `bottom_bar`，`status.rs:210–214,563–577` 用 `ChatStatus.input_tokens` 画上下文。字段名有误导性：`src/app/state/lx/chat/usage.rs:153–159` 赋的是 `self.context_tokens`，不是纯输入。`src/db/chat/usage.rs:19–30` 取**最后一次有用量的模型步**的输入加输出，不是整轮累计，不从 `usage_log`、`TurnStats.output_tokens`、工具回收估值或 `/usage` 卡相减。

```rust
let used = usage.context_tokens().filter(|n| *n > 0)?;
let capacity = limit.filter(|v| *v > 0).map(|window| {
    let pct = used.saturating_mul(100).saturating_add(window / 2) / window;
    (window.saturating_sub(used), pct.min(100))
});
```

`window` 必须大于 0，百分比封顶 100；缺上限只给已知量，不写百分比/剩余；缺一侧用量该行显示 `Unknown` 或省略，不能把未知当实报 0。缓存、推理不再加到 `used`，不将缓存分类和内容分类混加。清理前的最新实测仍属之前请求，直到下一步出现有效 usage 才切换；正式压缩沿用现有清空边界。

**估算时点**：在 `src/chat/agent_loop/mod.rs:780–812` 通过治理、steer、hook 闸门后，仅生成一次 `let request = context.next_request()`，在交给 `stream_one` 之前用该对象和 `ModelContext` 的来源标记计算。只看 `RequestPurpose::Chat | HybridChat`，不采集标题、摘要生成、报告生成、子代理和旁路请求。这里是 lx 的结构化请求估算，不宣称逐字节测量供应商最终序列化或 tokenizer。

| 英文分项 | 数据口径 |
|---|---|
| `System` | `request.resolve_system_prompt()`，模型前缀只计一次 |
| `Tool definitions` | `declared_tools()` 生效的内置与 MCP 声明，复用 `estimate_tools_chars`；工具调用参数另列，不把定义按调用次数相乘 |
| `Summary` | 已装配首项 `Assembly.has_compact_prompt` 与 `ModelContext.compact_summary` 生成的首项按真实来源计；`context.rs:533–549` 只注入一次。保留装配标记随前缀替换/清除变化，不扫描用户文本猜标签，不依赖压缩候选计划永远有效 |
| `User / context` | 其余 `UserText`、`UserContent`，包括环境、运行时注入、报告和用户输入。合成项不是用户亲写，故不标 `User only` |
| `Assistant` | 输入里已有的 `AssistantText`、`AssistantSignedText` 和结构化 `AssistantReasoning` 文本；不计签名，不叠加当前响应输出。不同传输可能忽略历史思考，因此标估算 |
| `Tool calls` | `AssistantToolCall` 名称与序列化参数；复用 `item_chars` |
| `Tool results` | `ToolResult` 此刻的内容；已清理结果只计实际占位，不反查原始 DB 输出 |

`src/chat/agent_loop/auto_compact.rs:224–235,444–459,1471` 已有估算基准。每桶先按字符饱和累加，再 `div_ceil(4)`；用户图片沿用每张 6400 字符等价值。工具图片现有 `item_chars` 不计，展示估算亦不假装知道图片 token；有未计媒体时加 `Media not fully estimated`。`items` 与 `turns` 不双算，无法识别来源时隐藏相应细分或归入 `User / context`，不能伪造精度。不可改现有预算阈值、`estimated_tokens` 数值、`predicted_next_tokens` 或供应商请求。分项与实测不按比例硬凑，显示 `Estimated input` 和 `~`。不引入 tokenizer、联网请求或新依赖。

**摘要来源的实际传递点**：`src/chat/context/mod.rs:170–173` 已在 `Assembly` 标注首项。生产代码在 `src/event/chat/stream_start.rs:583–612` 移走 `assembled.request` 前读取 `has_compact_prompt`，和 `synthetic_user_indices` 一起传入 `prepared.context`。不要只改 `timeline.rs:233–244` 的 `#[cfg(test)] AssembledTurn`。保存 `initial_summary_index: Option<usize>`，初始为 `Some(0)` 或 `None`，Hook 前插时按同一索引偏移规则移动，前缀裁剪/替换时删除失效索引。`apply_auto_compact`、正式前缀替换之后只统计 `next_request` 实际插入的摘要，不能依赖随时可能失效的 `completed_prefix_plan`。校验无前缀计划的 Hybrid、手写同名标签、一次旧摘要接一次新摘要三个反例。

### 5.2 同一次请求绑定、实时镜像和落库

1. 形状草案：`ContextInputEstimate { system, tool_definitions, summary, user_context, assistant, tool_calls, tool_results, media_incomplete }`，数值用无符号整数；`ContextUsageView { input: Option<u64>, output: Option<u64>, estimate: Option<…> }`。类型放在现有纯数据层（如 `db/chat/usage.rs` 并重导出），不让 `db` 依赖 `app/ui`。锚点 ID 与用量明细是两套独立数据，勿塞进 `Usage` 的计费加法。
2. 在 `AgentHost` 增加默认无操作的请求开始通知，由 `EventHost` 用同一 sender 向 `ChatNetEvent` 投递内部开始事件，带 `RequestKey`、步号与纯数字估算；不改变外部 transport 或生成假的模型 delta。`src/event/chat/stream_start.rs:962–995` 实际增量走同一队列，合并器不能跨开始事件合批。只有主轮需要计算；不要额外 clone 整个请求或在 hover 时扫描历史。冻结的工具与系统部分可在同一轮复用，不能跨不同快照串用。
3. `app` 校验当前 key 与 assistant，开始事件只更新 `pending`，清空本步合并槽，不改当前显示。`src/app/update/chat/mod.rs`、`chat/usage.rs` 在收到有效 input 或 output 时将该步合并值和对应估算一起提升为 `latest` 并写入 `message_context_estimates`。`ResponseFinished` 仅清空单步 `step_usage` 聚合槽而保留 `pending_step_estimate`，使 OpenAI `include_usage` / Google 等在 `ResponseFinished` 后到达的尾帧 `ChatDelta::Usage` 仍能准确绑定估算；`pending_step_estimate` 由下一步 `begin_step`、整轮 `close_stream` 或 `input_tokens_reset` 统一清理。一次采样无 usage 时保留上一次有效组合。分帧 input 后 output 只覆盖非空字段；相同总数不同分项也算变化。新片段不能继承旧片段的 pending。迟到、取消及无归属数据不得覆盖其他请求。
4. `src/daemon/coordinator/engine/background.rs:379–388`、`coordinator.rs:614–625`、`live_state.rs:141–145,248`、`protocol.rs:210–247,502–506`：保留原 `context_tokens`，新增可选最新明细和归属信息；去重从仅比较总数改成比较总数与明细。`ContextUsageUpdated`、`LiveTurnSnapshot`、`TurnSegmentStarted` 的封口数据与 `SessionExecutionSettled` 共用相同投影。`app/update/chat/daemon.rs:941–958`、`daemon/projection.rs:459` 按 session、generation、assistant 和现有同步序列校验，旧协议缺明细则清掉不匹配的估算，不能拼新总数和旧内容。
5. 每条新 assistant 消息仅保存**最后有效步**的估算，不存每帧。`src/db/chat/finish.rs:234–279` 普通封口、`src/db/chat/steer.rs:99–125,266` steer 与后台报告封口，在原写入 `input_tokens/output_tokens` 的事务中写可空 `context_input_estimate_json`。只写与封口消息、模型、有效步对应的值；缺失或不相符留空。不得另起延迟 UPDATE 去猜最新消息，不重复计账。中断/失败有有效 usage 则按同样规则，无则降级。
6. `src/db/chat/mod.rs` 批量读取、`app/update/chat/session.rs` 与 `rewind.rs` 重建 `message_context_estimates`（`session.rs` 重载时保留在途 streaming assistant 的内存估算）；`recompute_context_tokens_for_model` 优先从生效压缩边界之后的最新有效 assistant 消息恢复实测总量与明细。当生效非报告压缩检查点覆盖全部消息（如刚完成 `/compact` 尚未发新消息）时：若存在先前估算，按 `system + tool_definitions + summary.chars().div_ceil(4)` 立即展示压缩后占用与估算构成；若为无 `context_input_estimate_json` 的历史旧会话，则从最早同模型 assistant 的实测 `input_tokens` 扣除前序消息与工具步骤估算反推固定基线并叠加摘要估算（标记为估算态，Tooltip 不冒充实测 `Input` 且不虚构七类拆分）。切模型、会话、`/new`、`/rewind` 同步清理或重算。缺列由迁移处理，旧行 `NULL`、非法 JSON、未来未知版本不阻断加载。`/fork` 不要求复原原会话估算，不改变既有选择策略。

**跨请求生命周期**：统一在 `begin_step` 设 pending，在现有 `reset_step_usage` 同步清 pending，保留最后有效组合。`src/app/state/lx/chat/stream.rs:419–447` 的 response/stream 结束及 `src/event/chat/steer.rs:209,399,684,976` 的分段重置都要覆盖。`Retrying` 表示同一逻辑请求的新 attempt，只清本次尝试的临时用量，不丢该请求估算；agent loop 的新采样才有新步号。先前 attempt 的分帧值不得与重试结果合并。整轮终态和分段封口按对应消息最后已确认的有效值落库，不用总数相等当成同一步的唯一判据。

### 5.3 真实命中与窄屏

- `src/app/tooltip.rs:8,28,134–163` 增 `TooltipTarget::LxContext(PaneId)`，沿用 400 ms、移出清理、切目标重新计时。`src/ui/main_content/lx/status.rs:543–557` 将金额命中与上下文命中收口到同一次 `effective_bar_for_status` 和 `layout`；从 `StatusLayout.context` 直接取可见矩形。`lx.rs:107–111` 复用 `page_layout` 的实际 `bottom_bar`，不拿字符串搜索或固定偏移推列。
- `src/ui/tooltip.rs:20–59,363–435` 独立和可见平铺窗格一起挂目标。仅数字及括号百分比命中；不含分隔符、模型、金额、输出估算、后台任务计数。任务面板、命令覆盖、模态、上下文隐藏、无历史数据和不可见窗格不挂目标。会话切换清理当前 pane 的两类 tip；费用归零只清费用，不误伤上下文。
- `src/ui/text/tooltip.rs` 负责英文行（标题 `Estimated input breakdown`），在实测摘要区（`Input / Output` 之下、七类估算之上）新增两项会话级指标：
  1. **主会话累计缓存命中率**（`Cache hit: XX.X%` / `Cache hit: —`）：复用 `Database::session_family_cost_breakdown` 同一条 `usage_log` 聚合查询补充 `input_tokens` / `cache_read_tokens`，仅取 `main` 桶（不含 Subagents / BTW）经 `cache_hit_percent` 计算。
  2. **压缩上下文类型与次数**（`Compactions: Trimmed xN · Auto xM · ...` / `Compactions: None`）：经 `LxCompact::compaction_counts()` 统计 `Trimmed`（`ContextTrimmed`）/ `Auto`（`AutoCompletedPrefix`）/ `In-turn`（`AutoInTurn`，运行态临时计数，`/resume` 后不保留）/ `Manual`（`Manual`），排除 `/report`，仅展示非零项。
- 窄屏/低高降级链按「全量对齐表（含缓存/压缩与七类估算）→ 紧凑表（含缓存/压缩与七类估算）→ 实测 + 缓存/压缩（宽/紧凑，优先裁掉七类估算）→ 仅实测（宽/紧凑）→ 单行 → 隐藏」逐级退化，不截断数字。保持 `clear::render`、透明底、语义样式、光标遮挡和 toast 层级；不抢焦点，不做 I/O；`status_context_rect` 显式校验 `lx.entry.uses_local_chat()`，`refresh_lx_status` 在切到 `Automation`/`AiWeb` 后清理残留 `LxContext` 提示。

## 6. 迁移、风险与验收门槛

`src/db/mod.rs:48` 当前 `SCHEMA_VERSION=58`，`src/db/migration.rs:377–386` 已有 v57/v58。实现前再次核对，下一空闲版本暂记 **v59**。沿用 v57 的事务、`column_exists` 和外键检查，两列都成功才推进该版本；新库与升级链一致，无重建、无回填。

```sql
ALTER TABLE agent_tool_call ADD COLUMN context_trim_anchor_json TEXT;
ALTER TABLE agent_message ADD COLUMN context_input_estimate_json TEXT;
```

- 风险：大量工具重复存小锚点。只序列化一次、批内复用，查询追加列不增加 N+1。估算 JSON 仅含版本、数字和必要标志，不含路径、提示词、调用参数、密钥、图片或原始结果。处理坏数据时日志不打印原文。
- 疑难处：流增量与 host 事件顺序、同毫秒多批、跨卡分组、分段旧消息封口、等总数不同分项、重连时同 ID 多源到达。每处必须有反例测试，不能只验证静态标题。任务清单列出文件、失败条件和建议命令。
- 验证只在临时库和合成消息进行；真实开发库只读诊断，禁止用新二进制自动升级真实库。回退验证使用原始副本，不降低 `user_version`、不删列，不让旧进程混用新库。若要迁移真实库，另行确认停进程及备份。
- 不改代理身份、提示词、工具契约、预算上限或 Web 资源。通过条件：两会话分清事实与未证实项；主、子请求流内错误恢复满足 §2.3.4；新清理卡不漂移、不被分组吞没；tooltip 精确命中，实测与估算来自同一步，旧数据安全降级。交互和外观最后由用户手验。

## 7. 设计复审记录（不是测试通过声明）

| 优先级 | 初稿问题 | 修订与关闭标准 |
|---|---|---|
| P0 | 只展示 429/500 时间线，未给出程序可执行的恢复规则 | §2.1、§2.3 区分上游失败与本地漏判；五种格式、两个出口、主子用途、预算与否决测试均为实施门槛 |
| P0 | 报告投递时刻和失败终态混淆，可能误判重复、丢失或需要重派 | §2.1 补失败提前唤醒、分批等待与直接领取；核库后才确认是否同批 |
| P0 | 用 `edit` 名或统一错误码推断文件未修改 | §2.2 按参数形态、错误细类、已提交集合和同意图证据分类；批量定位与多文件提交分开核实 |
| P1 | 仅依赖可变 position，重排、同毫秒、多窗格可能漂移 | §4.2–4.3 以权威消息和左邻工具校正间隙，按原序切段、按显示单元绘制 |
| P1 | 估算有串步风险，旧摘要可能计入用户输入 | §5.1–5.2 明确生产装配、重试、分段封口和持久化位置，补等总量不同分项测试 |

复审依据为 3 个只读 explorer 及主会话源码、日志交叉核对。仍未验证：真实库中的工具细类与报告领取、上游内部故障原因、新增设计实际编译及运行行为。`cwd.rs` 批量目标提取差异只列为独立风险，不作为本次变更依据。

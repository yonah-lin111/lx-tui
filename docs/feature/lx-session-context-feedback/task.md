# lx 会话异常与上下文交互任务清单

状态：**实施中（Build 模式）**。配套 [design.md](design.md)，基线 `4db4a764`，工作区 `.worktrees/lx-session-context-feedback`（分支 `feat/lx-session-context-feedback`）。

## P0. 计划阶段与执行约束

- [x] 读取本项目 `AGENTS.md`，核对分层、历史块、tooltip、日志隐私、测试与迁移要求；确认 `docs/feature/lx-session-context-feedback/` 原不存在。
- [x] `lx-grill` 最终边界：主开发日志；`301e` 工具错误只诊断；`320c` 追加主、子代理五种格式的流内故障分类，沿用既有重试额度。Native / Hybrid 主会话悬停现有数字查看实测加估算；重开保留清理位置和新消息估算。
- [x] `codebase-memory-mcp:list_projects` 确认主 checkout 已索引；`codegraph:codegraph_explore` 与 3 个只读 explorer 分别核查清理、上下文、诊断链路。Plan 未开放 Memory 结构查询及覆盖工具，未重新建索引。
- [x] 只读核查指定开发版日志；按请求 ID 回溯 429、退避和流内 500；`301e` 精确匹配 13 条失败。范围、行号、查询草案见设计 §2。
- [x] **审批门**：已获用户显式批准进入 Build 模式，按补充要求在 `.worktrees/lx-session-context-feedback` 独立工作区执行、每完成一个 task 提交一次、完成后询问是否合并。
- [x] 开工核对：`git rev-parse --short HEAD`=`4db4a764`、`SCHEMA_VERSION=58`、`rtk` 与 `sqlite3` 可用；已在工作区完成 `codebase-memory-mcp`（`lx-tui-session-context-feedback`）与 `codegraph init -i` 索引。

**执行顺序**：先做 P1 只读诊断；R1 单独复现并修复流内重试，不依赖数据库迁移。再做 P2 位置和悬停红测、临时库迁移。P3 定位与 P4 数字采集共用 daemon 与加载链路，P5 展示依赖 P4，P6 验证重试与 UI 联动。P1 证据不足只标记对应诊断项，不靠猜测补齐，也不阻塞可离线复现的开发项。

## P1. 只读核对两条会话（绝不修工具）

### P1.1 数据来源与最小化

- [x] 用 `command -v sqlite3` 确认只读客户端，确认 `~/.lx-t-dev/db/lx.db`（`user_version=58`）存在。全程以只读模式（`sqlite3 -readonly` / `file:...?mode=ro` + `PRAGMA query_only=ON`）核对表结构与指定两会话。
- [x] 使用参数化 `:sid` 查询 `320c` 与 `301e`，仅提取结构化字段与脱敏分类标签，未输出文件正文或工具参数原文。
- [x] 已完成同目标相邻调用意图比对与错误细类本地归类。

### P1.2 `320c` 交付标准

- [x] 已关联 `agent_subagent` 与 `agent_subagent_report`：`…3279`（`completed`）与 `…3335`（`failed`）于 `1798534816816` 同批投递至 `msg-18f5ade30887a918-527c`；`…32b6`（`completed`）于 `1798534989648` 单独投递至 `msg-18f5ae0b462b47c0-7b19`；均无 `rep-legacy-*` 与重复投递。
- [x] 已核实 `gemini-14236935709415184327-0-0-inspect_command` 为独立 `permission_denied`（禁止 `git ls-tree`），与上游 500 无关。
- [x] 已回填 `design.md` §2.1（区分日志事实与 DB 事实）。

### P1.3 `301e` 交付标准

- [x] 已逐条对账全部 13 条失败记录（3 条非 edit：`web_search`/`invalid_arguments`、`search`/`not_found`、`read`/`not_found`；10 条 `edit`：6 `batch` + 4 `single`，均为 `patch_context_mismatch` 多处命中、`changes=0`、`prev_read=true`）。
- [x] 已按类别回填数量、代表 ID、触发条件、代码位置、部分提交判定、恢复判定与规避建议。
- [x] `已定位 13 + 证据不足 0 = 13`，库中无额外失败行；未改动 `src/chat/tools/edit*` 或 `cwd.rs`。

## R1. 主、子代理流内临时故障恢复（复审新增，待批准）

依据 `design.md` §2.3。**仅修正客户端是否重试同一个模型请求**，不重新调用 `spawn_agent` 或重做上一步工具。普通 HTTP 错误与新流内分类合计最多重试 5 次，超时仍最多占 3 次。现有部分断流补偿独立且不扩大。

### R1.1 先证实漏判

- [ ] 复用 `src/chat/client/tests/mod.rs`、`tests/retry.rs` 的本地 mock，拟增 `stream_retry_429_then_gateway_500_then_success`。首个响应非成功 429 且有短等待提示，第二个响应成功建流后发 `error.message`，仅含脱敏 `[500] … (HTTP 500)` 网关形状，第三个正常。旧实现应在第二次失败；断言不是解析失败、取消或次数耗尽。用本地合成事件，绝不重发真实用户请求。
- [ ] 对 `openai`、`openai-compatible`、`openai-responses`、`anthropic`、`google` 各做主、子两组；单列 `response.failed` 和 `type=error`、常规 SSE 和 EOF 补帧。每个适配器至少覆盖明确临时错误与不可重试错误；新增夹具不得含用户日志正文、地址、真实 ID 或凭据。

### R1.2 最小改动

- [ ] 在 `src/chat/transport/mod.rs` 定义尝试级分类，加入 `StreamDecoder` 默认访问器。四个解码器在已解析的错误事件提取分类，不对成功帧重复解析。支持错误码、类型、终结语义与严格双标记回退，截断前判断，不扫描普通回答。保留既有用户错误文本，不对所有 `api error:` 开放重试。
- [ ] `src/chat/client/mod.rs:657–709,796–888` 将流内失败分类和否决信息传回 `AttemptMeta`，覆盖常规解码错误、EOF 补帧错误、`Finished(Failed)` 三处。保留未闭合工具状态和冲刷后的真实产出，不产生两个 `Finished`。显式失败不被后续 EOF/超时覆写。
- [ ] `src/chat/client/retry.rs` 在既有安全判断下加入新分类。按用途限于 `Chat / HybridChat / Subagent(_) / SubagentFinalSummary`。原预算和退避循环保持一个，不新增 agent loop 重试；取消、已产出、已有工具输入、非零用量/费用、明确终结或冲突信号都不得进入新增分支。`ExecTurn`、BTW、标题、compact、report 不新增重试。
- [ ] 保持当前逻辑请求的模型、工具快照与上下文不变。保留 `Retrying` 展示和取消，最终只结算一次本地 usage 和子轮；成功不先发失败报告，耗尽仍正常报告失败。不要把“本地只结算一次”表述成供应商不收费的保证。

### R1.3 回归门槛

- [ ] R1.1 复现转绿：3 次请求、2 个重试通知、1 个最终完成。连续临时故障最多 6 次发送；检查混合超时/HTTP/流内错误不会各自重新计数。退避中取消、父轮停止或关闭时不发下一次请求，不复活子任务。
- [ ] 逐一验证正文、思考、签名、工具开始/分片/结束、半截工具参数、成功终态、非零用量、账单硬限、上下文超限、501、未知错误、正文出现数字 500、标记冲突、服务端明确不重试。断言本次新增路径不产生额外请求。保持既有普通网络重试和用量单帧测试。
- [ ] 通过模拟主轮、子轮的运行测试观测：退避不提前标记 failed，终态只有一次；成功只产一份成功报告，耗尽只产一份失败报告并按原规则唤醒。复核 `event/chat/background_reports/tests.rs:677` 的失败提前唤醒、`app/update/chat/tests/retry.rs` 的重试清理。核对 `320c` 真实报告仍按 P1 只读进行，不更改历史状态。

## P2. 先补复现与最小迁移

### P2.1 先证明问题

- [ ] `src/ui/main_content/lx/history/tests/compact.rs`：构造 assistant `m`，已显示工具 A，插入清理卡，向**同一消息**追加工具 B 与正文 C。分别在执行中、结算后、模拟重载后断言 `A < trim < B < C`；旧逻辑应出现 `A < B < C < trim`。先以现有 API 写能运行的复现，记录失败断言，不能以编译失败代替红测。
- [ ] `src/ui/tooltip/tests.rs`：按 `lx_session_cost_tooltip_hits_exact_amount_rect_and_renders_source_breakdown` 的 Buffer 用例，定位已有数字，先断言该位置有悬停目标；旧实现无该目标。保留费用区计时、命中和窄屏基线。
- [ ] `src/app/state/lx/compact/tests.rs` 保留 `derive_context_trimmed_groups_by_cleared_timestamp_and_skips_rewind`，覆盖旧格式。已有 `in_turn_and_context_trimmed_render_single_line_and_expand` 不得替代跨步位置测试。

### P2.2 原子升级与类型

- [ ] 核对 `src/db/mod.rs:48`、`src/db/migration.rs:377–386` 与新库初始化路径。当前是 v58，未冲突时新增 `src/db/migration/v59_context_feedback.rs` 与同名子目录 `tests.rs`；创建前检查路径不存在。若版本已占，顺延并同步所有引用和断言，不复用已发布版本号。
- [ ] `agent_tool_call.context_trim_anchor_json TEXT NULL` 和 `agent_message.context_input_estimate_json TEXT NULL` 同次增量迁移。沿用 `column_exists`、`write_transaction`、`ensure_no_foreign_key_violation`、`pragma_update` 和显式提交，禁止覆盖已有列内容或整表重建。
- [ ] 在 `db/chat` 现有纯数据模块定义小型结构并由 `mod.rs` 导出。锚点含 `batch_id/assistant_id/before_position/ordinal`；估算只含版本、七个数字和可选媒体标记。新版字段按 `Option` 读取；写入有效范围和非空 ID，缺失、坏 JSON、未知版本保守降级。补齐 `ChatMessage`、`ToolCallRecord` 映射与直接构造的测试夹具，禁止给旧数据伪造分项。
- [ ] 临时数据库覆盖空库、v58 有行、已有一列、重复启动、迁移失败回滚。对照升级前后 `PRAGMA user_version; PRAGMA integrity_check; PRAGMA foreign_key_check;`、消息数/工具数以及原始结果字段未变。验证旧行新增列为 NULL。绝不在真实开发库上跑该迁移或回退脚本。

## P3. 每批 `Context trimmed` 固定在步骤间隙

### P3.1 事件到事务

- [ ] `src/event/chat/host.rs:182–187,247–269,665–711`：入队只生成批次 ID；收到后校验 `active_assistant_id(state,key)`，取权威 `streaming_message`、`sequence`、`next_position()`、可选左邻父工具 ID 和该片段已确认最大序号的下一值。先处理前序增量。App、DB、daemon 使用同一值，禁止各终端自行调用 `now_ms()` 求顺序。
- [ ] `src/db/service/chat.rs:333`、`src/db/chat/tools.rs:413–449`：保留 CLI/子任务旧接口，锚定主轮路径共用标记逻辑。校验 workspace/session/assistant/streaming 归属。批次去重、序列化一次，事务内标记并返回新标记集合。更新语义草案：

```sql
UPDATE agent_tool_call
SET context_cleared_at_ms=?1, context_trim_anchor_json=?2
WHERE session_id=?3 AND call_id=?4 AND context_cleared_at_ms IS NULL;
```

- [ ] 不改 `result_json/model_output`。既有已标记行保持不变，重复全命中不产生新卡；新的请求包含找不到的调用时，不视为已成功持久化。DB 故障保持 `micro_compact.rs:318–331` 的“先持久化失败就跳过内存清理”语义。确认空批、部分重复、重复批次、其他会话同名调用和过期 generation 均无幽灵卡。
- [ ] 构卡只算新标记集合。`src/app/state/lx/compact.rs` 抽共用的统计和定位逻辑，`CompactNoticeView.trim_anchor` 用 serde 默认值。保留 `ContextTrimmed` 展开详情、旧 ID、`active=false` 和现有节省量算法；同一张卡按 ID 在各窗格 upsert。

### P3.2 恢复、同步与顺序

- [ ] `db/chat/mod.rs` 与 `db/chat/tools.rs` 的批量 SELECT/解码同序；按新锚点 ID 分组，旧行才按毫秒合批。新位置按消息 ID 解析，既不挂在旧工具上，也不按最后一条消息补位置。排序按间隙和片段内序号，不依赖只精确到毫秒的时间。
- [ ] `db/service/chat_load.rs:299–302`、`event/chat/rewind.rs:613–621`、`app/update/chat/compact.rs:439` 统一入口。旧批次在时间明确时尽力推导，歧义时按旧顺序；新锚点消息被撤销后不改挂旧轮。普通检查点刷新不丢卡，不把 `AutoInTurn` 或正式 compact 也改为内联。
- [ ] `daemon/coordinator/engine.rs:1183–1205` 去掉 `format!("trim-{cleared_at_ms}")` 反查，按真实事件 ID 找卡。`coordinator.rs`、`live_state.rs`、`protocol.rs` 加执行期投影和默认空快照；`app/update/chat/daemon.rs`、`daemon/projection.rs` 按 ID 去重。验证 DB 先、SSE 先、重连中途挂载、分段、终态对账、旧帧、旧客户端缺字段。不要为 trim 清空已有实测数字。

### P3.3 快照与分组边界

- [ ] `history/timeline.rs` 只保留非内联项；`history/snapshot.rs` 用原检查点索引构造内联块，复用系统卡绘制、展开和点击区域，不重复生成独立条目或尾部空行。`MessageRows`、`CardRegion`、代码块置顶范围与滚动上限从同份快照产出。
- [ ] `history/snapshot/steps.rs` 和 `history/tool_summary.rs` 复用原始步骤范围，只在按 position 排序的原始 `steps` 上二分，绝不在显示索引上二分。零步骤、位置 0、稀疏 position、工具落库后顺延、同毫秒多卡、最后一步之后均覆盖；跨边界的 Hook/auto-cd 随父工具显示。卡两侧同名工具不得合并，摘要折叠不吞卡。
- [ ] `app/state/lx/chat/queries.rs:122,236`：首工具探测、尾部扫描、反向清理和展开状态清除都限制在当前段内；同步 `app/update/chat/viewport.rs:534` 与 `sticky.rs:104`。点左组不能清右组的折叠或思考状态。无锚点的 BTW/子代理/外部详情行为不变。
- [ ] `app/state/lx/chat/stream.rs:73–119`：若末尾正好是清理边界，后续同 kind 文本不能追加到旧 part；验证新 part 后连续增量仍合并，签名元数据和 reasoning 正常收尾。代理实际请求不多出任何 trim 文本、消息、工具或假注入。
- [ ] `history/cache/signature.rs` 等覆盖锚点和显示内容；新增、替换和展开使旧几何失效。相同位置重复事件不重复登记点击区。对比冷/热缓存行数、折叠命中和重新换行，确认只有快照添加块间空行。

**P3 通过条件**：每次清理一次显示；追加 100 个增量，已完成左右邻接关系不变；拖动滚动条、缩放、展开、失败、中断、同轮多次清理、`/resume` 和 daemon 重连都不漂移。禁止用恒定的屏幕 y 坐标作唯一断言，按逻辑块和行范围判定。

## P4. 明细必须来自最近有效的同一次模型请求

### P4.1 请求装配与用量绑定

- [ ] 从 `event/chat/stream_start.rs:583–612` 的 `assembled.has_compact_prompt` 把真实摘要位置带入 `ModelContext`；前插同步移位，前缀替换清旧标记。测试 Hybrid 没有前缀计划、用户手写标签、旧摘要被新摘要替换，不重复计数。不要只改测试用 `AssembledTurn`。
- [ ] 统一 `begin_step/reset_step_usage`，检查 `event/chat/steer.rs:209,399,684,976`、`finish_response`、`close_stream` 和 `Retrying`：同一请求重试清临时用量、保留请求估算；新采样或新片段清 pending。不得把上一次失败尝试的输出或用量带入新组合。
- [ ] 在 `chat/agent_loop/context.rs`、`auto_compact.rs` 和 `mod.rs:780–812` 附近复用已有估算函数。创建最终请求一次，对 `RequestPurpose::Chat/HybridChat` 分类，其他调用无新增统计。按设计 §5.1 覆盖七桶、图片、空工具、签名正文、合成用户项和已清理占位。断言估算前后发给 transport 的内容一致，原有 `estimated_tokens()`、预算阈值和扣减结果不变。
- [ ] `AgentHost` 默认通知不引入额外等待；`EventHost` 使用现有 sender 在流增量前投递当前采样元数据。`ChatNetEvent` 新内部边界不被批处理越过，校验 key、片段和步号；CLI、旁路和子任务保持原行为。核查 `event/chat`、daemon 及测试的穷尽匹配。
- [ ] `app/state/lx/chat/usage.rs` 与 `app/update/chat/mod.rs` 分开 pending 与 latest。开始新采样不立即替换已显示数据。下列为状态测试预期，所有实测口径仍用 `Usage::context_tokens()`：

| 顺序 | 期望 |
|---|---|
| 步 A 估算 a，input=100，随后 output=8 | 先显示 100，后 108；都属于 a，未知 output 不冒充实测 0 |
| A 结束，步 B 估算 b，B 没有 usage | 上次有效显示仍为 108 和 a，不展示 b |
| 步 C input=106，output=2 | 总数仍 108，分项和估算必须刷新到 C，不能被等值去重吞掉 |
| 缓存命中 80，另报 reasoning | 总量仍为对应一步的 input+output，不额外相加 |
| 模型切换或正式 compact 后无有效消息 | 按原规则清空数字并撤销对应 tooltip |
| 新助手片段/旧 generation 迟到 | 不将上一片段的 pending 或旧帧装到当前消息 |

### P4.2 终态、重载和 daemon

- [ ] `src/db/chat/finish.rs:234–279` 在原幂等事务写入新列；`src/db/chat/steer.rs:15–18,99–125,266` 两条分段路径都携带同一份封口明细。通过现有 finish effect/结算参数或同层专用结构传递，不塞入累计 `billing` 或 `TurnStats.output_tokens`。若最后一步无 usage，使用最新有实测的同一组合，无对应估算则写 NULL。
- [ ] `db/chat/mod.rs`、`app/update/chat/view.rs`、`app/state/lx/chat/usage.rs` 在加载消息、重算可用边界、回滚时一起恢复。旧记录只用原 input/output；无分项不凭当前配置或 UI 正文重建历史请求。损坏 JSON 不阻断整个会话。
- [ ] `daemon/coordinator/engine/background.rs:379–388`、`coordinator.rs:614–625`、`live_state.rs`：同步总量及内容差异。`ContextUsageUpdated`、`LiveTurnSnapshot`、`TurnSegmentStarted`、`SessionExecutionSettled` 增可选字段；老消息 serde 缺字段可读。`app/update/chat/daemon.rs` 和 `daemon/projection.rs` 处理新旧帧，拒绝过期或不符的明细。测试重连、跨窗格、同总数不同输入输出、正式压缩重置、重载期间旧帧和终态未触发全量加载。
- [ ] 核实落盘扩展只包含允许字段；引入一段唯一的哨兵提示词/工具参数，断言新增列与上下文统计事件序列化值均不含该串。不可扩大常规日志记录范围。

## P5. Tooltip 交互与降级

- [ ] `src/app/tooltip.rs` 增 `LxContext(PaneId)`；`src/ui/main_content/lx/status.rs`、`lx.rs` 从真实 `bottom_bar` 和 `StatusLayout.context` 导出矩形。和现有费用命中共用宽度预算、活动计数与右侧省略提示预留；数字隐藏时 `None`。
- [ ] `src/ui/tooltip.rs` 在独立、平铺可见 lx 两条路径挂载，复用悬停计时和清底。`src/ui/text/tooltip.rs` 增英文文案与降级函数，统一 `context_text` 的舍入。全量、紧凑、仅实测、完全隐藏均有测试。费用 tooltip 的锚点、样式及窗口降级不变。
- [ ] 覆盖数字第一列、最后一列、左侧分隔符、数字右侧、上方 `↓N tok`、模型名、活动数、金额。验证 399 ms 不显示、400 ms 显示，移动到金额重新计时、按下清理、移开消失、切会话清理、同屏另一窗格不串值。`app/update/chat/mod.rs:955` 拆清理语义：费用单独消失不能关闭有效的上下文提示。
- [ ] `45,200/200,000` 应显示 `45.2k(23%)` 和约 `154.8k` 剩余；缺 limit 不算百分比，超限剩余为 0；中英文宽字符模型名不挤偏命中区。无明细旧端显示已知数据，不能出现空框或 `NaN`。浮层不改变编辑区高度、光标焦点、历史滚动、选区或点击行为。
- [ ] 文案和视觉规范如需同步，只更新 `docs/standards/tui-design-requirements.md` 中本功能对应条目；不重排整份文档，不动浏览器资源、工具卡标记与无关代码。

## P6. 验证与交付

### P6.1 执行命令（审批后，尚未运行）

以下列原始命令便于复核。按本机能力优先 `rtk` 等价调用，记录实际命令、测试命中数和结果。先失败复现，再逐组变绿。模块若有重导出导致过滤为 0，先用 `cargo test --lib -- --list` 仅查测试名再调整，**0 个测试不算通过**。不使用全量 `cargo test` 代替定向验证。

| 阶段 | 建议命令 | 验证内容 |
|---|---|---|
| R1 单例 | `cargo test --lib stream_retry_429_then_gateway_500_then_success` | 新增离线复现，记录红、绿时各自请求次数 |
| R1 协议与重试 | `cargo test --lib chat::client::tests::retry`、`cargo test --lib stream_failure`、`cargo test --lib app::update::chat::tests::retry` | 新增分类测试统一使用 `stream_failure` 名称，检查五格式、分支、终结否决和取消 |
| R1 终态 | `cargo test --lib event::chat::background_reports::tests`、`cargo test --lib subagent_stream_retry` | 失败提前唤醒基线、模拟重试后单次结算与报告 |
| 红测及单例复跑 | `cargo test --lib trim_stays_between_steps`、`cargo test --lib lx_context_tooltip_hits` | 拟新增名称，先确认旧逻辑失败再修复 |
| 迁移与事务 | `cargo test --lib db::migration::v59_context_feedback`、`cargo test --lib db::chat::tools::tests`、`cargo test --lib db::chat::tests::steer`、`cargo test --lib context_estimate_roundtrip` | 版本按实际名称更新；提交/回滚、原结果不变、正常及分段封口 |
| 位置与状态 | `cargo test --lib app::state::lx::compact::tests`、`cargo test --lib app::state::lx::chat::queries::tests`、`cargo test --lib event::chat::tests::compact` | 新旧卡、摘要边界、去重、事件守卫 |
| 历史展示 | `cargo test --lib ui::main_content::lx::history::tests::compact`、`cargo test --lib ui::main_content::lx::history::tests::tool_grouping`、`cargo test --lib ui::main_content::lx::history::tests::tool_summary`、`cargo test --lib ui::main_content::lx::history::cache::tests` | 空行、折叠、原始下标、缓存命中与失效 |
| 估算与实测 | `cargo test --lib chat::agent_loop::tests::context`、`cargo test --lib chat::agent_loop::tests::limits`、`cargo test --lib chat::agent_loop::micro_compact::tests`、`cargo test --lib app::state::lx::chat::tests` | 逐项计数、原预算不变、分帧、切模型 |
| 同步 | `cargo test --lib app::update::chat::tests::daemon_sync`、`cargo test --lib context_feedback_snapshot` | 兼容字段、乱序、重连、分段、等总数更新 |
| 悬停 | `cargo test --lib ui::main_content::lx::status::tests`、`cargo test --lib ui::tooltip::tests`、`cargo test --lib event::tests::mouse_click` | 精确列、延时、降级、费用不回归 |
| 收尾 | `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`git diff --check` | 仅格式化所改 Rust 文件；报告无关基线失败，不修无关代码。全目标 lint 用于跨层字段及穷尽匹配，不运行全量测试 |

### P6.2 人工验收（由用户跑隔离环境）

- [ ] 在已确认使用临时数据路径的环境运行 `cargo run --bin lx -- chat`，或通过 `cargo run` 打开工作区中的 lx。不要让测试进程升级真实用户库。使用合成测试数据或正常长会话，不修改真实阈值或为验收强制调用付费模型。
- [ ] 工具 A 后清理、工具 B 和正文继续增长；看卡片是否自然上移离开底部。展开卡、滚回前文、缩放、切窗格、重开后顺序正确，同轮第二次清理独立展开。正式 `Context compacted`、`In-turn compacted` 没有被误改。
- [ ] 在 Native 与 Hybrid 主会话悬停已显示的上下文数字；检查实测、估算标题、费用旁边的间距、窄窗降级、覆盖面板和离开清理。重连与 `/resume` 对同一消息显示同一批数字。旧会话只有已知用量，不出现伪估算。

### P6.3 结果回填模板

| 项目 | 计划阶段结果 | Build 后应补证据 |
|---|---|---|
| `320c` | 3 次创建成功，12 个请求 429 退避，11 个恢复，1 个流内 500 | 报告投递和父工具独立错误、五格式红绿测试和实际发送次数 |
| `301e` | 13 条失败；可识别的 Gemini edit 157 成功、10 失败；另 3 条不透明 ID | 逐条对应工具、分类、恢复证据、避免方法 |
| 清理与 tooltip | 交互、恢复、数据边界已确认 | 实际文件、红/绿测试、迁移号、降级行为 |
| 风险 | 未读 SQLite、未改代码、未跑 Rust、未人工验收 | 命令及结果、剩余未知、未做的手验 |

交付时核对 `git status --short`，不得提交、暂存、覆盖无关修改。若实现需要额外存储正文、更改会话回放或工具安全策略，停下另行确认，不把本次批准扩展到这些操作。

# lx 会话异常与上下文交互任务清单

状态：**已完成实施、三路审查修复并合入 `dev`**。配套 [design.md](design.md)、[review.md](review.md)，基线 `4db4a764`。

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

- [x] 已增 `stream_retry_429_then_gateway_500_then_success`（红测失败于第 2 次流内 500，修复后转绿：3 次发送、2 次 `Retrying`、1 次 `Finished`）。
- [x] 已覆盖 `openai`、`openai-compatible`、`openai-responses`（`response.failed` + `type=error` + 连接挂起）、`anthropic`、`google` 五格式主/子两组与 EOF 补帧、终结否决。

### R1.2 最小改动

- [x] 已在 `src/chat/transport/stream_failure.rs` 与 `src/chat/transport/mod.rs` 定义 `StreamFailure` 及 `StreamDecoder::stream_failure()`，四个解码器在已解析错误出口记录分类，保留原错误文案。
- [x] 已在 `src/chat/client/mod.rs` 保留 200 响应头否决/等待提示并将流内分类与 `has_open_tool_input` 传回 `AttemptMeta`，`response.failed` 立即结束尝试且不补第二个 `Finished`。
- [x] 已在 `src/chat/client/retry.rs` 按 `RequestPurpose`（`Chat/HybridChat/Subagent/SubagentFinalSummary`）门控流内重试，复用单循环预算并保守拦截已产出/工具输入/非零用量/费用/签名/否决头。
- [x] 保持当前逻辑请求的模型、工具快照与上下文不变，保留 `Retrying` 展示与取消语义。

### R1.3 回归门槛

- [x] `chat::client::tests::retry`（34 passed）：覆盖 429->流内 500->成功、五格式主/子矩阵、6 次上限、非目标用途、`response.failed` 挂起、退避取消与全套否决项。
- [x] 逐项验证正文、思考、签名、工具输入、非零用量/费用、`x-should-retry=false`、`x-should-retry=true` 不升级 `Unknown`、终结错误与冲突标记。
- [x] `event::chat::background_reports::tests`（9 passed）与 `app::update::chat::tests::retry`（4 passed）全部通过。

## P2. 先补复现与最小迁移

### P2.1 先证明问题

- [x] 已在 `src/ui/main_content/lx/history/tests/compact.rs` 添加红测 `trim_stays_between_steps` 并确认旧逻辑失败（暂标 `#[ignore]`，P3 启用转绿）。
- [x] 已在 `src/ui/tooltip/tests.rs` 添加红测 `lx_context_tooltip_hits` 并确认旧逻辑在 `(14, 23)` 无悬停目标而失败（暂标 `#[ignore]`，P5 启用转绿）。
- [x] 已保留并验证 `app::state::lx::compact::tests`（9 passed，含 `derive_context_trimmed_groups_by_cleared_timestamp_and_skips_rewind`）。

### P2.2 原子升级与类型

- [x] 已将 `SCHEMA_VERSION` 推进至 `59`，新增 `src/db/migration/v59_context_feedback.rs` 与 `v59_context_feedback/tests.rs` 并接入 `src/db/migration.rs`。
- [x] 同次增量事务幂等新增 `agent_tool_call.context_trim_anchor_json TEXT` 与 `agent_message.context_input_estimate_json TEXT`，含外键检查与 `user_version=59`。
- [x] 已在 `src/db/chat/usage.rs` 定义并由 `src/db/chat/mod.rs` 导出 `TrimAnchor`、`ContextInputEstimate`（`v1`）、`ContextUsageView`；已补齐 `ChatMessage` / `ToolCallRecord` 映射与全部测试夹具，损坏 JSON 与未知版本均保守降级为 `None`。
- [x] `db::migration::v59_context_feedback`（2 passed）：覆盖新库、v58 有行且已有一列升级、重复启动、`integrity_check` / `foreign_key_check`、原 `result_json`/`model_output` 不变及坏 JSON 降级。

## P3. 每批 `Context trimmed` 固定在步骤间隙

### P3.1 事件到事务

- [x] `src/event/chat/host.rs`：入队分配 `batch_id`；收到后经 `active_assistant_id` 校验权威执行窗格与 streaming assistant，冻结 `sequence`/`before_position`/`next_trim_ordinal`/`left_call_id`，主轮权威构卡并按 ID 幂等 upsert 至同会话各窗格。
- [x] `src/db/service/chat.rs`、`src/db/chat/tools.rs`：保留旧接口，新增 `mark_tool_calls_context_cleared_anchored` 单事务校验会话与 streaming assistant 归属、去重保序、一次序列化并仅更新 `context_cleared_at_ms IS NULL` 行，返回 `newly_marked`。
- [x] 不改 `result_json/model_output`；缺失调用整批回滚，已标记行不重复统计，空新标记不插幽灵卡。
- [x] `src/app/state/lx/compact.rs` 抽共用统计与定位逻辑（`from_context_trimmed_anchored`、`build_anchored_context_trimmed_view`、`next_trim_ordinal`、`resolved_trim_cut`、`trim_segment_bounds`），`CompactNoticeView.trim_anchor` 使用 `#[serde(default)]`。

### P3.2 恢复、同步与顺序

- [x] `derive_context_trimmed_views` 按新锚点 `batch_id` 分组并按 `assistant_id` 解析消息；锚消息被 `/rewind` 删除时省略卡片不改挂旧工具；旧行保持 `trim-{ms}` 合批。
- [x] `LxCompact::replace` / `upsert_in_order` 按 `(sequence, (before_position, ordinal), created_at_ms, id)` 确定性排序，不改动 `AutoInTurn` 或正式 compact。
- [x] `daemon/coordinator/engine.rs` 改为按 `batch_id` 反查；`LiveTurnSnapshot` / `LiveTurnBuffer` / `coordinator.rs` / `daemon/projection.rs` 同步 `trim_notices` 并按 ID 幂等去重。

### P3.3 快照与分组边界

- [x] `history/timeline.rs` 外层跳过带锚点的 `ContextTrimmed`；`history/snapshot.rs` 抽出 `emit_compact_block` 复用于消息内联步骤间隙，不另推 `SnapEntry`。
- [x] `history/snapshot/steps.rs` 与 `history/tool_summary.rs` 仅在按 `position` 排序的原始 `message.steps` 上二分并按 `[lo, hi)` 分段，左右两侧同类工具与摘要组不跨界合并。
- [x] `app/state/lx/chat/queries.rs` 新增 `scan_summary_group_in_range` / `toggle_summary_group_in_range`，`Lx::toggle_summary_group_bounded` 接入 `viewport.rs` 与 `sticky.rs`。
- [x] `app/state/lx/chat/stream.rs` 新增 `append_stream_delta_with_boundary` 并接入 `app/update/chat/mod.rs`，阻断跨清理边界的 `push_str` 合并。
- [x] `history/cache/signature.rs` 与 `block_signature.rs` 纳入 `trim_anchor` 指纹；P3 回归（98 passed，含 `trim_stays_between_steps` 转绿）全部通过。

**P3 通过条件**：每次清理一次显示；追加 100 个增量，已完成左右邻接关系不变；拖动滚动条、缩放、展开、失败、中断、同轮多次清理、`/resume` 和 daemon 重连都不漂移。禁止用恒定的屏幕 y 坐标作唯一断言，按逻辑块和行范围判定。

## P4. 明细必须来自最近有效的同一次模型请求

### P4.1 请求装配与用量绑定

- [x] `event/chat/stream_start.rs` 在移走 `assembled.request` 前读取 `assembled.has_compact_prompt` 传入 `ModelContext::with_initial_compact_summary`；`initial_summary_index` 随 Hook 前插右移、随前缀替换/自动压缩清除。
- [x] `app/state/lx/chat/usage.rs` 统一 `begin_step`、`on_retry_attempt`（`Retrying` 清临时用量、保留估算）、`absorb_usage_delta` 与 `reset_step_usage`（同步清 pending）。
- [x] `ModelContext::estimate_input_breakdown` 对最终 `ChatRequest` 分类七桶，复用 `estimate_tools_chars` / `item_chars`，不改 `estimated_tokens()` 或预算阈值，工具结果带图置 `media_incomplete=true`。
- [x] `AgentHost::notify_model_step_started` + `ChatNetEvent::StepStarted` 仅对 `Chat/HybridChat` 生效，已补齐 `event/chat` 与 daemon 全部分支。
- [x] `app/state/lx/chat/tests.rs` 与 `chat/agent_loop/tests/context.rs` 已验证分帧、无用量步、同总数不同内容、重试、索引平移与哨兵隐私零泄漏。

| 顺序 | 期望 |
|---|---|
| 步 A 估算 a，input=100，随后 output=8 | 先显示 100，后 108；都属于 a，未知 output 不冒充实测 0 |
| A 结束，步 B 估算 b，B 没有 usage | 上次有效显示仍为 108 和 a，不展示 b |
| 步 C input=106，output=2 | 总数仍 108，分项和估算必须刷新到 C，不能被等值去重吞掉 |
| 缓存命中 80，另报 reasoning | 总量仍为对应一步的 input+output，不额外相加 |
| 模型切换或正式 compact 后无有效消息 | 按原规则清空数字并撤销对应 tooltip |
| 新助手片段/旧 generation 迟到 | 不将上一片段的 pending 或旧帧装到当前消息 |

### P4.2 终态、重载和 daemon

- [x] `src/db/chat/finish.rs` 与 `src/db/chat/steer.rs` 在写 `input_tokens/output_tokens` 同事务写入 `context_input_estimate_json`（仅有效用量时写入）。
- [x] `app/update/chat/session.rs` 与 `app/state/lx/chat/usage.rs` 按原压缩边界恢复 `context_usage`；坏 JSON 与未知版本保守降级为 `None`。
- [x] `daemon/protocol.rs`、`live_state.rs`、`coordinator.rs`、`background.rs`、`app/update/chat/daemon.rs`、`projection.rs` 同步 `ContextUsageView`，支持同总数不同内容刷新与旧帧清估算。
- [x] 哨兵提示词/工具参数测试证实估算 JSON 与事件序列化均零泄漏；P4 测试（`steer` 6 + `context` 11 + `chat::tests` 18 + `daemon_sync` 20 = 55 passed）全部通过。

## P5. Tooltip 交互与降级

- [x] `src/app/tooltip.rs` 新增 `LxContext(PaneId)`；`src/ui/main_content/lx/status.rs`、`lx.rs` 导出 `status_context_rect`，与 `status_cost_rect` 共用真实 `bottom_bar` 与 `StatusLayout.context`。
- [x] `src/ui/tooltip.rs` 在独立与平铺两条 lx 路径挂载 `LxContext` 并实现 `render_context_tooltip`；`src/ui/text/tooltip.rs` 新增英文 `context_tooltip_lines`（统一 `context_text` 四舍五入口径，全量/紧凑/仅实测/单行/隐藏逐级降级）。
- [x] `src/app/update/chat/mod.rs`、`session.rs`、`loading.rs` 拆分 `clear_pane_cost_tooltip` / `clear_pane_context_tooltip` / `clear_pane_status_tooltips`（费用归零不关闭有效上下文提示；会话切换/上下文隐藏精准清理）。
- [x] `ui::tooltip::tests`（22 passed，含 `lx_context_tooltip_hits` 转绿，覆盖首末列命中、邻近边界排除、中文宽字符模型名、399ms/400ms 计时、全量七桶渲染、缺 limit、超限剩余 0、媒体不完整提示、矮窄屏降级与费用归零隔离）与 `ui::main_content::lx::status::tests`（33 passed）全部通过。
- [x] 未改动浏览器资源、工具卡标记与无关文档。

## P7. 补充需求与三路审查修复

### P7.1 补充需求实现

- [x] 上下文 Tooltip 新增主会话累计缓存命中率（复用 `usage_log` / `session_family_cost_breakdown` 主会话桶 + `cache_hit_percent`）与四类压缩次数（`Trimmed`/`Auto`/`In-turn`/`Manual`，排除 `/report`，仅显非零项，置于实测摘要区且降级时优先保留）。
- [x] 修复主动 `/compact` 后上下文统计消失：边界覆盖全部消息时按 `summary` + 压缩前 `system + tool_definitions` 估算立即显示；历史旧消息无 `context_input_estimate_json` 时从首轮同模型实测输入反推基线并叠加摘要估算。
- [x] 修复 OpenAI `include_usage` / Google 协议 `ResponseFinished` 先于尾帧 `ChatDelta::Usage` 到达导致 `pending_step_estimate` 被提前清空、`context_input_estimate_json` 落库 `NULL` 的时序 Bug。

### P7.2 代码审查与 P1–P3 修复（见 [review.md](review.md)）

- [x] 3 个只读 `explorer` subagent 分维度审查并落盘 `review.md`（P0=0, P1=2, P2=5, P3=2）。
- [x] **P1.1** `src/chat/client/mod.rs`：200 流建立后读流失败/空闲超时/未闭合工具输入/EOF 无完成统一透传 `stream_base_meta`（仅保留 `x-should-retry: false` 否决与 `Retry-After`，防止 `x-should-retry: true` 误升级协议错误）。
- [x] **P1.2** `src/app/update/chat/loading.rs`：`Automation` 分支与 `AiWeb` 状态应用后清理残留 `LxContext` tooltip。
- [x] **P2.1** `src/app/update/chat/{session.rs,rewind.rs}`：重载保留在途 streaming assistant 内存估算；`/rewind` 按剩余消息重建 `message_context_estimates` 并清理旧估算态。
- [x] **P2.2** `src/app/state/lx/chat/{mod,usage}.rs`：显式区分估算态 `context_is_estimated`，禁止 `refresh_status` 将旧会话反推基线冒充为实测 `Input`。
- [x] **P2.3** `src/app/update/chat/daemon.rs`：`ContextUsageUpdated` 校验 `generation`，拒绝旧 generation 迟到覆盖。
- [x] **P2.4** `src/ui/main_content/lx/status.rs`：`status_context_rect` 显式门控 `!lx.entry.uses_local_chat()`。
- [x] **P2.5** `src/app/state/lx/compact.rs`：`derive_context_trimmed_views` 校验同 `batch_id` 锚点一致性，冲突批次整批丢弃不静默合并。
- [x] **P3.1** `src/app/state/lx/compact.rs` & `src/app/update/chat/compact.rs`：统一使用 `sort_compact_notices` 排序后再做等价比较。
- [x] **P3.2** 同步更新 `design.md`、`task.md` 并新增 `review.md`。

## P6. 验证与交付

### P6.1 执行命令（已完成：全部定向验证、`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`git diff --check` 均通过）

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

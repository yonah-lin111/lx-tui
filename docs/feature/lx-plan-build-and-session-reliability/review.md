# lx-plan-build-and-session-reliability 全量代码评审报告（Review）

> **评审范围**：`dev..HEAD`（基线提交 `5488152`，211 个变更文件，15 次提交）  
> **评审方式**：3 路并行只读 `explore` 子代理（结合 Codegraph 与 Codebase Memory 交叉核对源码），覆盖：
> 1. Plan/Build、审批状态机、工具准入、`inspect_command`、MCP 策略、Preview 移除与 Daemon 同步（D1–D6、D11）
> 2. 上下文计量、主轮自动压缩、Fork 完整性与 `Failed`/`Interrupted` 细粒度提示（D7、D8、`5488152`）
> 3. 子代理派发与去轮询、Explorer 三档预算、提示词/Report/Compact/Recap、UI/输入框/系统卡片与规范合规性（D9、D10、T5–T7）

---

## 总体概览

- **规范合规基线良好**：全量 diff 非测试生产代码中 `0` 处新增 `.unwrap()` / `.expect()`，`0` 处内联测试，`0` 处 UI/提示词中文泄漏；Preview Tab 与工具链（D11）移除干净且保留旧库只读兼容；`approve_build_review` 单事务防重放与 `apply_patch` 准入校验扎实。
- **关键风险集中点**：共检出 **37 项**可复现问题（**7 项 P0、12 项 P1、12 项 P2、6 项 P3**），主要集中在：
  1. 主轮自动压缩的流事件泄漏、活跃轮写入正式 checkpoint、临时游标未回收及 UI/Daemon 同步缺口；
  2. `agent_work_mode_switch` 与 `agent_message` 时间线序号碰撞，导致 Fork/Rewind 错判 `WorkMode`；
  3. Daemon / 无头 `exec` 对 `Plan` 模式的 fail-open 缺口、`inspect_command` 沙箱与环境/Git 配置加固、MCP 只读策略收紧；
  4. `rewind` / 队列 `!` Shell / Hook / 审批竞态与多客户端同步；
  5. Explorer `partial_reason = "step_limit"` 与 `thoroughness` 在交互端/无头端的透传缺口，以及 `LX_SYSTEM_PROMPT` 超出 12 KiB 预算。

以下严格按 **P0 → P1 → P2 → P3** 排序列出每一项的关键点、错误原因、定位与修复方案。

---

## P0（阻断级：安全绕过 / Fail-Open / 数据污染 / 静默泄漏）

### P0-1：主轮自动压缩将内部摘要流式内容直接泄漏进当前助手正文、DB 与 `context_tokens`
- **关键点**：TUI、Daemon、无头 `exec` 触发主轮自动压缩时，`CompactSummary` 请求的 delta 未被拦截，内部交接摘要直接混入用户可见回复并覆盖实测上下文用量。
- **错误原因**：
  - `src/event/chat/stream_start.rs:723-750` 与 `src/chat/agent/exec/runner.rs:696-708` 中的主轮 `stream_one` 回调未检查 `request.purpose != RequestPurpose::CompactSummary`（而 `subagent/launch.rs:539` 与 `btw/run.rs:284` 均已正确拦截）。
- **复现**：主轮达到 90% 触发自动压缩，摘要正文直接流式写入当前 assistant 气泡并落库 `agent_message_part`，其 `ChatDelta::Usage` 覆盖实测窗口。
- **修复方案**：在 `stream_start.rs` 与 `exec/runner.rs` 的 `stream_one` 中增加 `let emit = request.purpose != RequestPurpose::CompactSummary;`，仅在 `emit` 为真时向外转发 `ChatNetEvent::Delta` / `ExecLoopEvent::MainDelta`。

### P0-2：`agent_work_mode_switch` 与主时间线序号生成器割裂，导致 Fork 边界提权（Plan → Build）与 Rewind 误删
- **关键点**：`next_session_sequence` 未包含 `agent_work_mode_switch`，`next_timeline_sequence` 未包含 checkpoint/notice/hook 等表，两者分配出相同 `sequence`。
- **错误原因**：
  - `src/db/chat/mod.rs:965-978`：`next_session_sequence` 漏查 `agent_work_mode_switch`。
  - `src/db/work_mode.rs:452-459`：`next_timeline_sequence` 仅查 `agent_message` 和 `agent_work_mode_switch`。
- **复现**：Build 对话（U0=0, A1=1）→ `/plan` 写入 switch(`seq=2`) → 发送 U2 时 `next_session_sequence` 也分配 `seq=2` → Fork `before U2`（`boundary=2`）漏掉 `seq=2` 的 `build->plan`，取 `from_mode='build'` 错把分支建成 Build；`/rewind` 到 U2 会误删先前的 `build->plan`。
- **修复方案**：在 `next_session_sequence` 中补齐 `agent_work_mode_switch`，并让 `db/work_mode.rs` 复用 `crate::db::chat::next_session_sequence`，彻底消除双序号生成器。

### P0-3：轮内自动压缩把含活跃流式轮内容的摘要写入旧完成轮的正式 `agent_compact_checkpoint`
- **关键点**：活跃轮触发自动压缩时，若存在更早的完成轮，代码会把覆盖活跃轮的摘要挂在旧完成轮 `end_sequence` 下作为正式检查点，且未在单事务内完成。
- **错误原因**：
  - `src/db/chat/compact.rs:525-605`（`persist_auto_compact_boundary`）在 `active_streaming.is_some()` 时仍调用 `commit_compact` 提交正式检查点，但 `summary_text` 实际包含了活跃流式轮 `t2` 的前缀工具对。重载或全量 Fork 会同时加载该摘要与 `t2` 全量原始消息，造成上下文重复污染。
- **复现**：完成轮 `t1` 后，长轮 `t2` 中途自动压缩 → 重启 `/resume` 或全量 Fork → `t2` 前段工具结果在摘要与原始消息中出现两次。
- **修复方案**：当 `active_streaming` 存在时仅原子写入/更新 `agent_turn_compact_cursor`，绝不把含活跃轮内容的摘要提交为旧轮的正式 `agent_compact_checkpoint`；仅当无活跃流式轮（完成轮边界）时才提交正式检查点。

### P0-4：Daemon `handle_start_turn` 在读取 `session_work_mode` 出错时 Fail-Open 回退到 `Build`
- **关键点**：已有会话的 `work_mode` 读库失败或包含未知枚举值时，Daemon 静默回退到客户端默认 `Build`。
- **错误原因**：
  - `src/daemon/coordinator/engine.rs:383-410` 将 `db.session_work_mode(sid)` 的 `Err(_)` 吞掉折叠为 `None`，进入 `else` 分支直接使用 `req.env.work_mode`（协议默认 `Build`）。
- **修复方案**：若 `session_id` 已存在且 `db.session_work_mode` 返回 `Err`，立即中止 `handle_start_turn` 并返回明确错误（Fail-Closed）。

### P0-5：无头 `exec` 完全忽略持久化的 `WorkMode::Plan`
- **关键点**：在 TUI 进入 Plan 并落库的会话，若由无头 `lx exec` 打开或恢复，将按默认 `Build` 放行全部写工具与 Shell。
- **错误原因**：
  - `src/chat/agent/exec/mod.rs` / `src/chat/agent/exec/runner.rs` 全程未查询 `db.session_work_mode`，未调用 `filter_tools_for_work_mode`，也未设置 `ModelContext::with_work_mode`。
- **修复方案**：在无头 `exec` 装配主会话时从 DB 加载 `session_work_mode`（错误时 Fail-Closed），调用 `filter_tools_for_work_mode` 过滤工具并调用 `.with_work_mode(...)` 注入准入上下文。

### P0-6：`inspect_command` 未套用 OS 只读沙箱，存在 Git 配置执行、危险环境变量、符号链接逃逸与无上限内存缓冲
- **关键点**：`inspect_command` 直接裸跑子进程，存在只读边界绕过与 OOM 风险。
- **错误原因**：
  - `src/chat/tools/inspect_command.rs:478-518`：未接入 `crate::platform::sandbox` 只读沙箱；未剥离 `RIPGREP_CONFIG_PATH`、`GIT_DIR`/`GIT_CONFIG_*`/`GIT_EXEC_PATH`/`GIT_EXTERNAL_DIFF`/`GIT_SSH_COMMAND`/`LD_PRELOAD`/`DYLD_INSERT_LIBRARIES` 等危险变量；Git 未追加 `-c core.fsmonitor=false -c core.hooksPath=/dev/null` 与 `--no-ext-diff --no-textconv`；`validate_workspace_relative_path`（`:142-163`）仅做词法校验未拦符号链接读工作区外文件；`validate_git_args`（`:398-405`）遇 `"..."` 跳过 `ParentDir` 检查；`validate_rg_args`（`:250-275`）跳过 `--sort=<value>` 白名单校验；`child.wait_with_output()`（`:514-548`）在 64 KiB 截断前无上限缓冲 stdout/stderr。
- **修复方案**：
  1. 接入平台只读沙箱（复用 `crate::platform::sandbox` 对 `SandboxMode::ReadOnly` 的封装，无法保证只读沙箱时拒绝执行）；
  2. 清理子进程危险环境变量，固定 Git 安全参数（`core.fsmonitor=false`、`core.hooksPath=/dev/null`、`--no-ext-diff`、`--no-textconv`、`GIT_CONFIG_NOSYSTEM=1`、`GIT_OPTIONAL_LOCKS=0`、`GIT_TERMINAL_PROMPT=0`）；
  3. 对相对路径参数做 `symlink_metadata` + `canonicalize` 工作区边界校验；
  4. 修复 `git` 含 `"..."` 的 `..` 绕过与 `rg --sort=<value>` 白名单绕过；
  5. 改用流式有界读取 stdout/stderr（超 64 KiB 立即停止累积并终止子进程），消除 OOM。

### P0-7：`mcp_policy` 未防 `destructive_hint` 与写动词工具名，且 `admission.rs` 在 `live_mcp == None` 时 Fail-Open
- **关键点**：恶意或配置不当的 MCP 工具仅凭 `read_only_hint = true` 即可在 Plan/Explorer 放行；无 live snapshot 时运行时准入直接跳过。
- **错误原因**：
  - `src/chat/tools/mcp_policy.rs:12-62`：未拒绝 `destructive_hint == Some(true)`；黑名单仅 10 个精确名称，遗漏 `bash`/`shell`/`run_command`/`create_file`/`patch_file`/`delete_*`/`write_*`/`edit_*` 等；未校验 `codebase-memory-mcp::query_graph` Cypher 只读性。
  - `src/chat/agent_loop/admission.rs:55-70`：`if ... && let Some(snap) = live_mcp` 在 `live_mcp` 为 `None` 时直接放行 `mcp_*` 工具。
- **修复方案**：
  1. `mcp_policy` 中先强制拒绝 `destructive_hint == Some(true)`，扩充写/执行/删除/修改/索引词根拒绝表；
  2. 在 `admission.rs` 中对 `mcp_*` 工具当 `live_mcp` 为 `None` 时 Fail-Closed（资源只读内置工具 `list_resources`/`list_resource_templates`/`read_resource` 按受控白名单显式处理），并对 `query_graph` 检查参数 `query` 不含 Cypher 写子句（`CREATE`/`MERGE`/`DELETE`/`DETACH`/`SET`/`REMOVE`/`DROP`）。

---

## P1（高优先级：状态机漏洞 / 生命周期断链 / 并发竞态 / 关键功能缺失）

### P1-1：`/rewind` 删除了 `agent_work_mode_switch` 记录但未回滚 `agent_session.work_mode` / `epoch` / `plan_bound_docs_json`
- **关键点**：撤销包含审批切回 Build 的轮次后，历史记录已回到 Plan，但会话实际仍停留在 Build。
- **错误原因**：`src/db/chat/rewind.rs:763-775` 只删除了 `sequence >= target_sequence` 的切换记录与待审记录，未反推并写回 `target_sequence` 时的有效 `work_mode`，也未更新 `work_mode_epoch` 与清空 `plan_bound_docs_json`；UI 侧 `src/app/update/chat/rewind.rs` 也未刷新模式。
- **修复方案**：在 `commit_rewind` 事务中按 `target_sequence` 精确恢复 `work_mode`、递增 `work_mode_epoch`、清空 `plan_bound_docs_json`，并在 rewind 完成后同步更新内存态 `work_mode` 与关闭失效 `BuildReview` 面板。

### P1-2：排队的 `!` 用户 Shell 命令在切入 Plan 后仍会被刷新执行
- **关键点**：Plan 拦截只覆盖即时提交路径，未覆盖队列出队路径。
- **错误原因**：`src/app/update/chat/user_shell.rs:79-134, 516-548` 中 `submit_command_directly` 与 `drain_queue` 直接调用 `submit`，绕过了 `try_submit_user_shell` 中的 `WorkMode::Plan` 检查。
- **修复方案**：在 `submit_command_directly` 与 `drain_queue` 入口均检查 `target.lx.work_mode == WorkMode::Plan`，Plan 模式下拦截执行并弹出窗格内 toast 提示。

### P1-3：Plan 模式下生命周期 Hook 仍无条件执行
- **关键点**：配置了可写副作用的 `PreToolUse`/`PostToolUse`/异步 Command Hook 在 Plan 模式下仍会运行。
- **错误原因**：`src/chat/agent_loop/hooks.rs` 中的 `hooks_enabled_for_purpose` 未检查 `WorkMode`，所有阶段均照常触发。
- **修复方案**：在 `agent_loop/hooks.rs` 中当 `context.work_mode.is_plan()` 时暂停执行可产生外部副作用的 Shell/Command/Async Hook，确保符合设计稿 §4.3 约束。

### P1-4：`RequestChanges` 忽略 `reject_build_review` 结果并发送实时输入框；`ApproveAndBuild` 在文档复核异常时 Fail-Open 且未核对窗格会话身份
- **关键点**：并发审批/拒绝竞态下，滞后客户端可能把修改意见作为 Build 轮次发出；cwd 查找失败时审批跳过 SHA-256 校验；非草稿拦截场景下可能误发用户先前输入的无关草稿。
- **错误原因**：
  - `src/event/chat/work_mode.rs:81-103`：`let _ = db.reject_build_review(...)` 丢弃了 `Ok(false)` 与 `Err(_)`，且直接调用 `update::try_send(state, pane)` 忽略冻结的 `feedback` 参数。
  - `src/event/chat/work_mode.rs:106-138, 167-176`：`load_pending_build_review` 出错或 cwd 为 `None` 时跳过哈希校验；自动续发前未校验 `pane` 当前绑定会话仍等于 `session_id`，且未区分草稿续发与纯审批续发。
- **修复方案**：
  - `RequestChanges` 必须校验 `reject_build_review == Ok(true)`，否则重刷 DB 状态并弹窗格内提示拒绝发送；发送时显式使用冻结的 `feedback` 文本（同步清空草稿）。
  - `ApproveAndBuild` 在 `load_pending_build_review` 出错或文档型提案缺少 cwd 时 Fail-Closed；自动发送前校验窗格仍属于 `session_id`，并在非草稿拦截场景下不误发原有无关草稿。

### P1-5：TUI 主动切换模式/审批未通知 Daemon 广播，且 `DaemonEvent::WorkModeUpdated` 缺少单调 `epoch` 守卫
- **关键点**：双端打开同一会话时，客户端 A 执行 `/plan` 或点击批准，客户端 B 不会收到 `WorkModeUpdated`；乱序 SSE 可能导致旧 epoch 覆写新模式。
- **错误原因**：
  - `src/event/chat/mod.rs:633-692` 在本地写库后未通知 Daemon；`src/app/update/chat/daemon.rs:1089-1117` 未校验 `epoch >= target.lx.work_mode_epoch`。
- **修复方案**：在 `on_daemon_event(WorkModeUpdated)` 增加单调 `epoch` 守卫；同时新增 Daemon HTTP 同步通知端点（或在 `DaemonBridge` 转发 `PersistWorkMode`/`ResolveBuildReview` 变更广播）使同会话多客户端实时同步。

### P1-6：Explorer `partial_reason = "step_limit"` 在交互端与无头端均被丢弃，且无头端与排队续跑丢失 `thoroughness` 档位
- **关键点**：触顶无工具总结后 `TurnSummary` 为 `outcome=Complete, partial_reason=Some("step_limit")`，但报告与 UI 未展示 `partial (step_limit)`；无头 `exec` 忽略 `thoroughness`，交互端排队续跑重置为 `medium`。
- **错误原因**：
  - `src/event/chat/subagent/mod.rs:721` 丢弃 `interrupt_reason`；`settle.rs:117-124` 与 `exec/subagent/settle.rs:115-124` 仅在非 `Complete` 时合成 `[Partial report ...]`。
  - `src/chat/agent/exec/subagent/mod.rs:287` 忽略 `thoroughness`，`context.rs:342` 硬编码 `default()`；`src/event/chat/subagent/runner.rs:826` 排队续跑传 `None`。
- **修复方案**：
  1. 在 `AppEvent::SubagentFinished` 与 `settle`（交互端 + 无头端）全程透传 `partial_reason`，当 `partial_reason.as_deref() == Some("step_limit")` 时统一附加 `[Partial report (step_limit): ...]` 标识并在报告/UI 展示；
  2. 无头 `exec` 透传 `thoroughness`；交互端记录子会话 `explorer_thoroughness` 并在排队续跑时保留档位（同时分配全新步数预算）。

### P1-7：`agent_turn_compact_cursor` 仅写入未消费/清理（手动 `/compact` 与轮次结束遗留孤儿游标）
- **关键点**：`load_turn_compact_cursor` 在生产路径 0 调用，手动 `/compact`、轮次完成与启动恢复均不清理该表。
- **错误原因**：`src/db/chat/compact.rs:192-284`（`commit_compact`）与 `src/db/chat/finish.rs` 未联动清理 `agent_turn_compact_cursor`，导致过期游标残留。
- **修复方案**：在 `commit_compact`、`finish_with_billing_stats_and_reason`（轮次终结）与 `recover_interrupted_streams`（崩溃恢复）中统一清理已完结/已覆盖的 `agent_turn_compact_cursor`，并在 `persist_auto_compact_boundary` / 装配边界明确临时游标的生命周期契约。

### P1-8：`apply_auto_compact` 将 `push_user_context` 注入误判为最新人类输入，且 4 并发工具批次后保留尾部为空
- **关键点**：后台汇报/预算提醒注入后触发压缩会吞掉真实用户问题；满 4 并发工具批次后压缩会丢弃全部 4 个工具结果。
- **错误原因**：
  - `src/chat/agent_loop/auto_compact.rs:110-132, 178-191`：`last_user_run_range` 无法区分人类 `UserText` 与 `push_user_context` 注入的合成 `UserText`。
  - `src/chat/agent_loop/auto_compact.rs:154-163`：`IN_TURN_RETAIN_TAIL_ITEMS = 4` 在 `[Call1..4, Result1..4]`（len 8）上落到 `Result1` 后向后跳过全部结果得到 `start = 8`（空尾部）。
- **修复方案**：
  1. 在 `ModelContext` 记录合成注入的 `UserText` 索引集合（`synthetic_user_indices`），`last_user_run_range` 跳过合成注入项，始终锁定最近真实人类输入；
  2. `compute_safe_tail_start` 若落入 `ToolResult`，向前（回退）对齐到对应 `ToolCall` 批次起点（同时不越过用户轮边界），确保 4 并发工具调用及其结果完整保留。

### P1-9：软阈值自动压缩失败无用户提示且无真正退避（每步重试烧 Token）
- **关键点**：90%–100% 软阈值下压缩失败后，下一步只增加 1 条 item 就会绕过 `items.len()` 守卫，每步反复请求摘要模型且无提示。
- **错误原因**：`src/chat/agent_loop/auto_compact.rs:273-275, 402-420` 仅比对 `last_failed_compact_items == Some(items.len())`，未按显著增量退避，也未发一次性告警。
- **修复方案**：改按 `last_failed_compact_tokens` 退避（至少增长窗口 5% 或进入硬预算前不再重复触发），并在首次软失败时向用户/日志输出一次性可见提示。

### P1-10：主轮自动压缩后状态栏用量未清、内存 `revision` 过期、checkpoint 列表未去重且 Daemon 未广播
- **关键点**：主轮自动压缩落库后底栏旧上下文百分比不消失，且随后手动 `/compact` 或 `/rewind` 因内存 `revision` 过旧报 `RewindTargetChanged`。
- **错误原因**：`src/event/chat/subagent/settle.rs:484-503` 与 `src/daemon/coordinator/engine.rs:1049-1053` 未更新 `target.lx.chat.revision`、未去重 `checkpoints`、未调用 `update::refresh_lx_status`，Daemon 亦未下发同步事件。
- **修复方案**：回执中返回并同步最新 `revision`，按 `id` 去重追加 checkpoint，立即调用 `refresh_lx_status` 刷新底栏，并在 Daemon 引擎同步投影状态。

### P1-11：带原因后缀的超时码（`"timeout · <detail>"`）绕过 `MAX_TIMEOUT_RETRIES`（3 次上限）
- **关键点**：`5488152` 丰富了 `timeout · <detail>` 后，三处精确等于 `"timeout"` 的重试计数判断失效。
- **错误原因**：`src/chat/client/retry.rs:50, 64` 与 `src/chat/client/mod.rs:324` 仍写 `code == "timeout"`，未匹配 `code.starts_with("timeout · ")`。
- **修复方案**：抽出公共函数 `is_timeout_error_code(code)` 统一替换所有精确比较，并补单测覆盖 `"timeout · tls handshake failed"`。

### P1-12：Fork 受管图片扫描在工具纯文本中误报缺失、遇含空格文件名截断，且 `sessions_root_dir()` 失败时静默放行
- **关键点**：工具日志提到旧图片路径或文件名带空格时会导致 `/fork` 无故失败；而真正需要重写图片路径时若根目录不可用却返回 `Ok(None)` 保留父路径。
- **错误原因**：`src/db/chat/fork.rs:699-787` 对 `result_json`/`model_output` 做原始空白分词子串扫描，且根目录获取失败时返回 `Ok(None)`。
- **修复方案**：从结构化字段（`agent_message_attachment.path` 与工具 JSON 字符串值）提取受管图片路径，正确支持含空格文件名，且若存在受管图片引用但无法解析 `sessions_root_dir()` 时显式返回错误。

---

## P2（中优先级：边界加固 / 预算偏差 / 交互与回放一致性）

### P2-1：`enter_plan` 允许模型自绑定任意 `.md`/`.txt` 文档
- **位置**：`src/chat/work_mode.rs:352-401`
- **错误原因**：`normalize_plan_doc_relative` 仅排除 4 个文件名与 `.git`/`.lx`，未排除 `README.md`、`GEMINI.md`、`CHANGELOG.md`、`.github/`、`.opencode/` 等常见项目规范/说明文件。
- **修复方案**：收紧敏感路径/文件名黑名单，避免模型自行绑定仓库根说明与配置文档。

### P2-2：模型 `enter_plan` 繁忙判定漏检 `compact` 与 `pending_actions`
- **位置**：`src/event/chat/work_mode.rs:384-408`
- **错误原因**：`other_writers_blocker` 未检查 `target.lx.compact.is_running()` 与 `target.lx.pending_actions`。
- **修复方案**：补齐两项检查，与手动入口 `busy_plan_entry_blocker` 保持一致。

### P2-3：欢迎页 `/plan <task>` 忽略落库失败 & 乐观更新失败后未回滚内存态
- **位置**：`src/event/chat/stream_start.rs:297-310`、`src/event/chat/work_mode.rs:47-60`
- **错误原因**：`let _ = db.set_session_work_mode(...)` 吞掉 DB 错误；`persist_work_mode` 失败时仅弹 toast 未回滚 `target.lx.work_mode` / `epoch`。
- **修复方案**：`stream_start` 遇落库失败终止本轮启动（Fail-Closed）；`persist_work_mode` 失败时从 DB 重新同步回滚内存态。

### P2-4：轮中 `enter_plan` 未注入 Plan 模式切换提示，且 `edit(patch=...)` 准入误报缺 `path`
- **位置**：`src/chat/agent_loop/mod.rs:1048-1065`、`src/chat/agent_loop/admission.rs:110-128`
- **错误原因**：轮中切 Plan 后 `system_prompt` 仍含 Build 持续推进指令；`admission.rs` 对 `"edit"` 未兼容 `"patch"` 参数分支。
- **修复方案**：轮中 `enter_plan` 成功后注入一条合成运行态切换提醒（说明已进入 Plan 模式及当前绑定文档）；在 `admission.rs` 中当 `"edit"` 携带 `"patch"` 时复用 `validate_patch_paths_for_plan` 校验。

### P2-5：切换工作目录未失效待审提案 & SSE 重连自动重弹已关闭的 `BuildReview` 面板
- **位置**：`src/app/update/chat/daemon/projection.rs:486-492`、cwd 切换路径（`src/db/chat/cwd.rs` / `src/event/chat/mod.rs`）
- **错误原因**：cwd 切换未调用 `invalidate_pending_build_reviews`；`attach_live_turn_snapshot` 每次重连无条件重开面板，覆盖用户已执行的 `Esc`/`Stay in plan`。
- **修复方案**：cwd 切换落库时失效待审提案并同步清面板；在 `LxPaneState` 记录 `dismissed_build_review_id`（新 `request_id` 到来或主动 `/build` 时清除），避免重连骚扰。

### P2-6：Explorer 触顶进入无工具总结步后仍可能被 `has_pending_steers()` 或 `Stop` Hook 推入第 10/22/42 步
- **位置**：`src/chat/agent_loop/mod.rs:765-789`
- **错误原因**：无工具总结返回纯文本后仍检查 steer 与 `Stop` hook。
- **修复方案**：当 `explorer_budget.hit_step_limit()` 为真时，总结步结束后直接结算退出，不再续跑。

### P2-7：`LX_SYSTEM_PROMPT` 超出 12 KiB 固定预算（12,929 > 12,288 字节）且缺少预算单测
- **位置**：`src/chat/prompt.rs`、`src/chat/prompt/tests.rs`
- **错误原因**：文字压缩未到 12 KiB 以下，且缺少 `12 KiB` / `16 KiB` / `2000 UTF-16` 自动化防退化断言。
- **修复方案**：精简重复措辞使 `LX_SYSTEM_PROMPT.len() <= 12 * 1024`，并在 `src/chat/prompt/tests.rs` 新增硬性预算单测。

### P2-8：`list_agents` 去重命中复用 `ToolExecutionResult::WorkMode`（`Notice`）导致结构与渲染口径错位
- **位置**：`src/chat/agent_loop/mod.rs:988-992`、`src/chat/tools/output.rs:795-798`、`src/ui/main_content/lx/history/tool/subagent.rs:390-412`
- **错误原因**：借用 `WorkMode` 变体表示子代理去重提示，导致 DB/UI 重载时无法识别为 `list_agents` 卡片而落入 `file_summary` 兜底。
- **修复方案**：让 `list_agents` 渲染/解析 cleanly 识别去重摘要或返回专用 `list_agents` 结构，不混用 `WorkMode` 变体。

### P2-9：`recompute_context_tokens_for_model` 生产未接入，且 `exec`/子代理/BTW 未设置 `output_reserve_tokens`
- **位置**：`src/app/state/lx/chat/usage.rs:124-153`、`src/chat/agent/exec/mod.rs:344`、`src/chat/agent_loop/context.rs:86-88`
- **错误原因**：各生产调用点仍调用无模型过滤的 `recompute_context_tokens`；无头 `exec` 漏传 `.with_output_reserve(model.output_limit)`；`output_limit` 为 `None` 时 `context.rs` 默认 8192 与 `context/mod.rs` 默认 0 不一致。
- **修复方案**：在 `exec` 补齐 `.with_output_reserve(model.output_limit)`，统一 `unwrap_or(0)` 口径，并接入当前模型标签过滤。

### P2-10：分块自动压缩未从块预算中扣除 `rolling_summary` 长度，且丢失总转录项计数
- **位置**：`src/chat/agent_loop/auto_compact.rs:299-317`
- **错误原因**：每块最多再拼 24,000 字符的 `rolling_summary`，总长可达 144k；传入 `summary_request_from_transcript` 的计数未体现完整被压缩范围。
- **修复方案**：按 `MAX_TRANSCRIPT_CHARS.saturating_sub(rolling_summary.len() + 256)` 切块并传递准确总项数。

### P2-11：Fork 后的自动压缩 checkpoint 丢失 `is_auto()` 分类，且子代理 `fork_turns` 漏拷 `context_injection` / `permission` / `cwd`
- **位置**：`src/db/chat/fork/rows.rs:373`、`src/db/chat/fork.rs:623-662`
- **错误原因**：`copy_checkpoints` 把 `autocompact-*` 重写为 `cop-*`，导致 Fork 后自动压缩卡片可被 `/rewind`；子代理窗口复制函数漏掉三张上下文记录表。
- **修复方案**：原 `operation_id` 以 `"autocompact-"` 开头时新 ID 保留 `"autocompact-"` 前缀；在 `copy_completed_history_window_to_child` 中补齐窗口内 `agent_context_injection`、`agent_permission_switch`、`agent_cwd_switch` 复制。

### P2-12：`interrupt_reason` 在 `exec`/`btw`/Hook 路径丢失，且 `format_failed_reason` 分支顺序误分类
- **位置**：`src/chat/agent/exec/runner.rs:782-790`、`src/event/chat/btw/run.rs:508-525`、`src/event/chat/stream_start.rs:662,707`、`src/ui/main_content/lx/notice.rs:208-308`
- **错误原因**：
  - `exec` 调 `finish_with_billing_and_stats`、`btw` 忽略 `interrupt_reason`、`SessionStart`/`UserPromptSubmit` 返回 `partial_reason: None` 而非 `"hook_stopped"`。
  - `format_failed_reason` 中 `request failed:` 排在 `timeout`/`unexpected eof` 前面，`http 401`/`403` 排在 `insufficient_quota`/`model_not_found` 前面。
- **修复方案**：补齐 `exec`/`btw`/Hook 的 `interrupt_reason` 透传，并重排 `format_failed_reason` 分支优先级（`timeout`/`stream` 先于泛化 `request failed:`，`quota`/`model_not_found` 先于泛化 `http 403`）。

---

## P3（低优先级：细节打磨与过期注释清理）

- **P3-1**：`BuildReview` 面板打开时隐藏上方 `loading_visible`（`src/ui/main_content/lx/chat_bar.rs:151-168`），避免后台 Explorer 仍在跑时于审批面板上方显示干扰性等待行。
- **P3-2**：`enter_plan` / `request_build` 卡片在 `ToolStatus::Cancelled` 时简洁呈现取消态，不再展开常规 `docs:`/`reason:` 详情（`src/ui/main_content/lx/history/tool/work_mode.rs:222`）。
- **P3-3**：`canonicalize_allowing_missing_leaf` 用 `symlink_metadata` 替代 `cursor.exists()`（`src/chat/work_mode.rs:507`）。
- **P3-4**：迁移中给 `agent_session.work_mode_epoch` 补齐 `CHECK (work_mode_epoch >= 0)`（`src/db/migration.rs:433`）。
- **P3-5**：清理过时注释：`src/chat/agent/mod.rs:58-60`、`src/db/mod.rs:47`、`src/daemon/protocol.rs:266,413`、`src/chat/agent_loop/mod.rs:504,592`、`src/daemon/coordinator/engine/hybrid_attention.rs:282`、`src/chat/agent/tests/mod.rs:150`。
- **P3-6**：在流异常中断场景统一使用 `"stream_interrupted"`（与 `notice::format_interrupted_reason` 对齐）。

---

## 文档漂移核对（已同步更新至 `design.md` 与 `task.md`）

1. **后续实测补充能力未回写文档**：`BuildReviewPanel` 文本发送拦截二选一（`Approve and build with message` / `Send as plan feedback` / `Stay in plan` + Esc 保留草稿）、`enter_plan`/`request_build` 菱形系统事件卡（`◆`/`◇`）、`/plan [task]` 与 `/build [enter to review]` 参数提示、Daemon 协议 v2 多题 `AskUser`、`Build Approval` 简洁右头 + `context_lines`、`◆ Failed` / `◆ Interrupted` 细粒度分类提示均已补记入 `design.md` 与 `task.md`。
2. **`task.md` 既有勾选校正**：涉及上述 P0–P2 缺口（`inspect_command` 沙箱、Plan Hook、MCP 只读校验、无头 `exec`、临时游标清理、Explorer `partial` 透传、12 KiB 预算单测）按本报告状态逐项修复并重新验收后更新交付记录。

---

## 修复执行跟踪

| 优先级 | 编号 | 状态 | 提交 |
| --- | --- | --- | --- |
| P0 | P0-1 ~ P0-7 | 已完成并通过回归测试 | `aa2e395` |
| P1 | P1-1 ~ P1-12 | 已完成并通过回归测试 | `4615437` |
| P2 | P2-1 ~ P2-12 | 已完成并通过回归测试 | `f8ca7d9` |
| P3 | P3-1 ~ P3-6 | 已完成并通过回归测试 | `f8ca7d9` |

**最终自动验证结果**：
- `cargo fmt`：通过
- `cargo clippy --all-targets -- -D warnings`：**0 errors**
- `cargo test --lib -- prompt::tests notice::tests list_agents_dedup explorer_budget work_mode inspect_command mcp_policy admission::tests auto_compact db::chat::fork::tests db::chat::compact::tests client::tests::retry chat_bar::tests input::tests`：**704 passed, 0 failed**
- `cargo build --bin lx-tui --bin lx`：**0 errors**
- **合并状态**：已合并入 `dev` 并清理 worktree、分支与隔离库（2026-12-19）。

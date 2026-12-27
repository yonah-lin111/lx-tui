# lx 工具进度、重复读取保护与实时费用 — 代码评审报告

> 评审范围：`6b0561e2..HEAD`（分支 `feat/lx-tool-progress-and-live-cost`，共 9 个提交，含 T1–T6、Shell report 绿标题+红徽标 `b3751b0a`、热缓存 `micro_compact` 与只读 MCP 单发探测 `2218c9f6`）  
> 评审方法：3 个并行只读 `explore` subagent 分区审查（Area 1: T1/T3/`micro_compact`；Area 2: T2 Shell 汇报与诊断；Area 3: T4/T5 实时费用与 tooltip）+ 主线源码复核  
> 规范核查：全部新增生产代码 0 `unwrap()`/`expect()`、无内联 `#[test]`、新增文案全英文、UI 渲染保持只读。

---

## 总览（按优先级排序）

| 优先级 | 数量 | 摘要 |
| --- | ---: | --- |
| **P0** | 0 | 无崩溃、无数据损坏、无安全越权或编译阻断 |
| **P1** | 3 | 旧 `StepCost`/`SessionCost` 增量路径与 `UsageCommitted` 并存导致快照分裂；重连后未刷新费用；`ProcessHandle::tail_text` 混用清洗下标与原始字节偏移且误删完整首行/超长单行 |
| **P2** | 12 | `status_cost_rect` 漏扣 `omitted_turns` 预留宽；tooltip 切会话/归零未清；加载 DB 瞬时错误清空费用；Shell 卡片把超时/中断/启动失败全标成 `command failed`；`background_reports` 缺失退出码回落 `completed`；链接器诊断抢占测试失败并丢内层退出码 & `failed` 分号限制；`top_repeated_read_filenames` 全窗 basename 误报；`extract_spilled_path` 正文误判；`ReadObservation.path` 未规范化 `..`；失败写工具误清重复读窗口；`validate_git_args` 宽泛归为 `Shape`；`insert_hook_context_before_last_user` 未平移 `synthetic_user_indices` |
| **P3** | 5 | 历史缓存签名漏 `output_truncated`；`load_subagent_tree` `UNION ALL` 环路与 BTW 深度 1 偏移；`Persistence` 同步执行口径与 `daemon.rs` 冗余重绘；`mcp_search` 与 tooltip 金额格式小重复；`design.md`/`task.md` 文档漂移与回归测试补齐 |

---

## P0（阻断级）

无。

---

## P1（高优先级：数据一致性与核心正确性）

### P1-1 · 旧 `StepCost` / `SessionCost` 增量路径仍与 `UsageCommitted` 并存，导致底栏与 tooltip 分裂及写库失败幻影金额
- **关键点**：`src/app/update/chat/mod.rs:773-777,820-826`、`src/app/update/chat/subagent.rs:176-185`、`src/app/update/chat/btw/events.rs:383-393`、`src/event/chat/mod.rs:1256-1259`、`src/daemon/coordinator/engine.rs:898-903`、`src/event/chat/{compact,title,recap}.rs`、`src/event/chat/btw/run.rs`、`src/event/chat/subagent/launch.rs`、`src/event/chat/web/report.rs`、`src/event/chat/usage.rs:48-54`。
- **错误原因**：`add_session_cost_usd` / `set_session_cost_usd` 只改 `session_cost_usd`，不更新 `session_cost_breakdown`，且在后台写线程提交 `usage_log` **之前**触发。若写库尚在途中或失败，底栏提前显示未落库金额而悬停 tooltip 仍为旧分桶/旧笔数，违反 `design.md` §5.3.A.6 与 `task.md` D2。
- **修复方案**：移除已接入 `UsageCommitted` 路径上对 `LxChat` 费用的旧增量写入（保留 `observe_response_usage` 与整轮 `billing` 统计）；`web/report.rs` 同步补齐 `on_usage_committed`；`event/chat/usage.rs` 在分桶查询失败时保留上一份已知快照，不再退回只改总额。

### P1-2 · Daemon SSE 重连（`Connected`）后未为绑定会话补发 `RefreshSessionCost`
- **关键点**：`src/app/update/chat/daemon.rs:63-91,125-147`。
- **错误原因**：`DaemonClientEvent::Connected` 仅对活跃会话发 `RequestDaemonSessionSnapshot`（不含费用快照），对空闲会话仅在 `locally_streaming == true` 时发 `LoadChatSession`。断线期间提交的子代理、BTW、压缩、标题/回顾或末笔取消入账若落入断线窗口，重连后永久滞后。
- **修复方案**：在 `DaemonClientEvent::Connected` 中，对每个已绑定原生会话且未排入 `LoadChatSession` 的会话，去重派发 `Effect::RefreshSessionCost { session_id }`。

### P1-3 · `ProcessHandle::tail_text()` 混用清洗后下标与原始字节偏移，且可能误删完整首行或超长单行
- **关键点**：`src/chat/process/manager/handle.rs:284-301`、`src/chat/process/output.rs:173-212`。
- **错误原因**：
  1. `start = start.saturating_add((pos + 1) as u64)` 把已剥离 ANSI/CRLF 归一后的 `text` 下标直接加到原始字节流偏移 `read.start` 上，造成落库 `output_start` 系统性漂移；
  2. `if start > 0` 未检查 `from - 1` 是否本身已是换行符，恰好落在行边界时会误删第一条完整行；
  3. 超过 50 KiB 的单行若末尾带空行（`\n\n`），`pos + 1 < text.len()` 为真会把整条有效内容丢弃，只剩空行。
- **修复方案**：在 `OutputBuffer` 增加基于**原始字节**的行对齐尾部读取 `read_tail_line_aligned(max_bytes)`：检查 `from - 1` 是否为 `b'\n' | b'\r'`；仅当确认位于行中且首个原始 `b'\n'` 之后仍有非空白有效内容时，才推进原始 `from` 偏移，保证 `start` 恒为真实原始字节偏移。

---

## P2（中优先级：边界准确性、UI 一致性与保护精度）

### P2-1 · `status_cost_rect` 未扣除 `omitted_turns` 预留宽度，导致热区与渲染位置错位
- **关键点**：`src/ui/main_content/lx/status.rs:294-321,539-552`。
- **错误原因**：`render_with_openclaw` 先扣除 `omitted_turns` 预留宽度得到 `effective` 再算 `layout`，但 `status_cost_rect` 直接对原始 `bar` 调用 `layout`。
- **修复方案**：提取共享函数 `effective_bar_for_status(bar, status)`，由渲染与热区计算共同调用。

### P2-2 · 会话切换或费用归零时未清理 `TooltipTarget::LxSessionCost(PaneId)`
- **关键点**：`src/app/tooltip.rs:120`、`src/app/update/chat/session.rs`、`src/app/update/chat/mod.rs`、`src/event/chat/rewind.rs`。
- **错误原因**：`LxSessionCost` 仅按 `PaneId` 标识，切换会话、重置视图或费用降为隐藏态时未清空 `state.tooltip`，导致键盘切会话后无 400 ms 延迟直接跳变展示新会话明细，或费用隐藏后重现时 0 ms 弹出。
- **修复方案**：封装 `clear_pane_cost_tooltip(state, pane)`，在会话切换、视图重置、以及 `set_session_cost_breakdown` 导致费用不再可见时清除该窗格的 `LxSessionCost` tooltip 状态。

### P2-3 · 会话加载期间瞬时 DB 失败将费用快照静默清零
- **关键点**：`src/db/service/chat_load.rs:181-188`。
- **错误原因**：`self.with_db(...).unwrap_or_default()` 将查询失败转为空快照，覆盖已有已知金额。
- **修复方案**：仅在 `self.with_db(...)` 返回 `Some(breakdown)` 时写入；切换新会话时由 `reset_session_view` 负责清旧值。

### P2-4 · `Shell report` 卡片将 `timed_out` / `interrupted` / `error` / 缺失退出码统一渲染为 `command failed`
- **关键点**：`src/event/chat/background_reports.rs:213-217`、`src/ui/main_content/lx/history/report.rs:234-251`。
- **错误原因**：`background_reports` 把 4 种非取消异常全压扁为 `card_status = "failed"`，`report.rs` 再把所有 `status == "failed"` 统一渲染成 `command failed`，把超时/中断/启动故障误标为命令自身失败。
- **修复方案**：Shell 汇报在 `SubagentReportView.status` 中保留细分终态（`"failed"` / `"timed_out"` / `"interrupted"` / `"error"` / `"cancelled"` / `"completed"`），`report.rs` 保持 `▲ Shell report` 绿色并按细分终态渲染 `command failed` / `timed out` / `interrupted` / `process error` / `cancelled`。

### P2-5 · `background_reports.rs` 对非白名单 `state` 且 `exit_code == None` 静默回落为 `completed`
- **关键点**：`src/event/chat/background_reports.rs:185-191`。
- **错误原因**：`_ => "completed"` 兜底会把 `state == "exited"` 且 `exit_code == None` 误判为成功。
- **修复方案**：仅 `("completed" | "exited") if item.exit_code == Some(0)` 返回 `"completed"`，其余 `exit_code == None` 保守归为 `"failed"`。

### P2-6 · 链接器错误优先级高于测试失败且丢内层退出码；`parse_test_result_line` 强依赖 `failed;` 分号
- **关键点**：`src/chat/tools/output.rs:325-340,388-399,447-456`。
- **错误原因**：
  1. 链接器检查排在测试失败之前，若测试断言输出中包含 `ld: symbol(s) not found` 会误判为链接失败；
  2. `find(...)` 只保留第一条链接器行，丢弃 `clang: error: linker command failed with exit code 1`；
  3. `parse_metric(" failed;")` 要求 `failed` 后必须跟分号，紧凑格式 `test result: FAILED. 2 passed; 1 failed`（无分号）在 `exit_code == Some(0)` 时漏报警告。
- **修复方案**：先判定测试失败再查链接器错误；链接器摘要保留最多 2 条关键行（同时包含 `ld:`/`rust-lld:` 与 `clang: error: linker command failed`）；`parse_test_result_line` 支持 `failed` 无尾随分号，并对 `exit_code == Some(0)` 含 `test result: FAILED.` 做兜底告警。

### P2-7 · `top_repeated_read_filenames` 统计全 32 条窗口且不区分 `is_repeat` / 目录，会误报文件名
- **关键点**：`src/chat/agent_loop/doom_loop.rs:370,436-459`。
- **错误原因**：按 `obs.path.file_name()` 统计整个 32 条历史中出现 `>= 2` 次的文件，不同目录的 `mod.rs` 或无重叠分页也会被点名。
- **修复方案**：在 `ReadObservation` 记录 `is_repeat: bool`，仅统计最近 `REPEATED_READ_WARN_WINDOW`（12）条中 `is_repeat == true` 的条目，按 `(path, version)` 分组计数，展示时取 `file_name` 并在同名冲突时补父目录名消歧。

### P2-8 · `extract_spilled_path` 文本启发式误判导致含 `"saved to: "` 的文件绕过重复读监控
- **关键点**：`src/chat/agent_loop/tool_batch.rs:299-328`。
- **错误原因**：通过扫描正文是否含 `"saved to: "` 判断是否落盘预览，导致读取包含该字面量的源码/文档文件时 `read_observation` 恒为 `None`。
- **修复方案**：在 `spill_if_oversized` 调用点记录显式 `was_spilled: bool`，不再反扫正文。

### P2-9 · `ReadObservation.path` 未词法规范化 `..`，可通过 `src/../src/a.rs` 绕过重叠判定
- **关键点**：`src/chat/agent_loop/doom_loop.rs:333`、`src/chat/agent_loop/tool_batch.rs`。
- **错误原因**：`Path::eq` 不折叠 `..` 分量，同文件不同词法路径被当作不同文件。
- **修复方案**：提供无 IO 的纯词法路径规范化函数 `normalize_lexical_path(&Path) -> PathBuf`，写入 `ReadObservation.path` 前统一规范化。

### P2-10 · 失败的非探测工具调用（如 `edit` 未匹配）无条件清空重复读窗口
- **关键点**：`src/chat/agent_loop/doom_loop.rs:314-323`、`src/chat/agent_loop/tool_batch.rs`。
- **错误原因**：仅按工具名判断是否重置，未区分该调用是否执行成功；反复读 + 失败 `edit` 会持续重置窗口。
- **修复方案**：由 `tool_batch` 将本步成功执行的 `call_id` 集合暂存到 `ModelContext`，`observe_repeated_reads` 仅在非探测调用**成功执行**时清空重复读窗口。

### P2-11 · `validate_git_args` 对未知前导选项一律归为 `Shape` 并生成错误示例
- **关键点**：`src/chat/tools/inspect_command.rs:285-334`。
- **错误原因**：`-C`、`--bare`、`--delete`、`-D`、`--namespace` 等未在 `is_disallowed_git_option` 中，被归类为 `InvalidArguments` 且给出 `e.g. ["diff", "-C"]` 误导示例。
- **修复方案**：将 `-C`、`--bare`、`--namespace`、`--super-prefix`、`--literal-pathspecs`、`--delete`、`-D` 加入禁用选项；仅对常见只读展示选项（如 `--stat`、`--name-only`、`--name-status`、`--oneline`、`--cached`、`--staged`、`--short`、`--porcelain`、`-p`、`--patch` 等）返回 `Shape` 提示，其余未知前导选项保持 `Policy`。

### P2-12 · `insert_hook_context_before_last_user` 未同步平移 `synthetic_user_indices`
- **关键点**：`src/chat/agent_loop/context.rs:608-620`、`src/chat/agent_loop/micro_compact.rs:4,113-125`。
- **错误原因**：在 `pos` 插入项后未将 `synthetic_user_indices` 中 `>= pos` 的索引 `+1` 且未标记 `pos` 为合成消息，可能让 `last_real_user_index` 错位。
- **修复方案**：插入后平移 `>= pos` 索引并插入 `pos`；同步修正 `micro_compact.rs:4` 过期的 `10K tokens` 注释。

---

## P3（低优先级：缓存完整性、微优化、文档与测试补齐）

### P3-1 · 历史缓存签名遗漏 `report.output_truncated`
- **关键点**：`src/ui/main_content/lx/history/cache/signature.rs:605-615`、`src/ui/main_content/lx/history/cache/block_signature.rs:21-39`。
- **修复方案**：在两处签名哈希补充 `report.output_truncated`。

### P3-2 · `load_subagent_tree` 递归 CTE 与 `affected_root_sessions_for_usage` BTW 深度边界
- **关键点**：`src/db/chat/usage_card.rs:325-356,789-799`。
- **修复方案**：`affected_root_sessions_for_usage` 将直接 BTW 父会话按 `depth = 0` 入队（对齐 32 跳子代理上限）；`load_subagent_tree` 保持深度 32 上限并改用 `UNION` 去重降低环路展开。

### P3-3 · `Persistence` 同步查询口径与 `daemon.rs` 冗余重绘
- **关键点**：`src/db/service/chat.rs:795-802`、`src/app/update/chat/daemon.rs:895-911`。
- **说明与修复**：`lx-tui` 的 `Persistence` 架构所有 DB 读取（含 `LoadChatSession`）均在 `pump` 同步执行，无独立异步 DB 池；将该既定架构决策同步写入 `design.md` §5.3.B；`daemon.rs` 在 `already_queued == true` 时返回 `false` 避免无意义重绘。

### P3-4 · 次要重复与一致性清理
- **关键点**：`src/chat/agent_loop/doom_loop.rs:261-266`（将 `mcp_search` 纳入 `is_single_probe`）；`src/ui/text/tooltip.rs:145-164,208-223`（提取公共金额格式化函数）。

### P3-5 · `design.md` / `task.md` 文档同步与回归测试补齐
- **关键点**：`docs/feature/lx-tool-progress-and-live-cost/{design,task}.md` 需同步 `b3751b0a`、`2218c9f6`、`output_truncated: bool`、同步 `Persistence` 口径及本轮 P1–P3 修复；同步补齐上述修复点对应的单元测试。

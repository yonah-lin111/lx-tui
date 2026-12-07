# `lx` 工具错误着色、模型适配编辑工具与 Subagent 可靠性及 MCP 唤醒设计文档

> 状态：**已完成 Phase 1–8 全部实现、Code Review 修复（P0–P3 全部清零）与验证（位于独立工作区 `.worktrees/lx-tool-error-edit-and-subagent-reliability`，待用户确认是否合并至 `dev`）**
> 关联文档：[task.md](task.md) · [review.md](review.md) · [verification.md](verification.md)
> 目标目录：`docs/feature/lx-tool-error-edit-and-subagent-reliability/`
> 取证基线：会话 `sess-18ee890138a1efe0-4a6`（`~/.lx-t-dev/db/lx.db` 及 `~/.lx-t-dev/logs/lx-tui.log.2026-12-06` / `2026-12-07`）

---

## 1. 背景、问题与 `sess-18ee890138a1efe0-4a6` 真实取证分析

本次改造覆盖 UI 渲染、文件编辑工具、Subagent 生命周期与等待模型、Subagent 提示词与 MCP 检索、以及应用重启恢复五个紧密关联的域。结合真实问题会话 `sess-18ee890138a1efe0-4a6` 的 SQLite 记录与运行日志，已逐项定位全部根因：

### 1.1 问题一：连续调用工具合并时的错误着色与 `├─` / `└─` 染色（`src/ui/main_content/lx/`）
- **现状**：
  1. `group::group_header`（`src/ui/main_content/lx/history/tool/group.rs:95-134`）按 `worst_status(calls)` 给整个合并组标题（`■ <verb>`）叠加红字（`style::agent_fail()`）或黄字（`style::agent_warn()`），导致 10 个工具合并只错 1 个时整组标题变红。
  2. `tree::connector_style_of` / `tree::decorate_group_call`（`tree.rs:455-508`）、`file_summary::draw_body`（`file_summary.rs:566`）、`file_diff::content_rows_with_group`（`file_diff.rs:287`）、`group::draw_body_animated`（`group.rs:385`，连同组间分隔竖线 `  │  `）以及**单卡 `mcp::draw`**（`mcp.rs:177-183`）都在给树形符号 `├─` / `└─` / `│` 染红/染黄；而失败子条目的主体文案反而多为默认白色 `style::text()`。
- **目标**：
  - 只有**单个工具**出错/中断时才在标题行（`■ <verb>`）显示红/黄字；
  - **多个工具合并**时，组标题行不标红/黄，只在出错/中断的**具体 item 文字内容**上使用红/黄字；
  - 所有直角树形字符 `├─`、`└─` 及续干 `│` 恒定保持默认连接符色 `style::chat_notice_connector()`，绝不改变颜色。

### 1.2 问题二：编写/编辑工具（`edit` / `write`）频繁出错
- **`sess-18ee890138a1efe0-4a6` 实测统计**（主会话 + 21 个 subagent 共计 ~24 次 `edit` 失败）：
  - **58%（14 次）**：模型按 git unified diff 习惯输出 `@@ -1,11 +1,10 @@` / `@@ -76,6 +76,9 @@` / `@@ -207,7 +207,7 @@`，而 `src/chat/tools/patch.rs:265-285` 直接把 `@@ ` 后文本整体当作字面锚点行 `context = Some("-76,6 +76,9 @@")`，在源码中必然找不到，报 `context '-76,6 +76,9 @@' for hunk #1 not found`（如 `Feynman` 连续失败 4 次、`Shannon` 连续失败 3 次）。
  - **17%（4 次）**：短上下文命中 2–3 处（如 `match 2 places (lines 134, 154)`），即使模型给了行号也没用来就近消歧。
  - **17%（4 次）**：内容行微差导致不匹配，但 `edit/locate.rs` 报错只回显模型自己写的 `expected:`，**不回显目标文件最接近处的真实行号与实际源码**，迫使模型盲猜或额外 `read`。
  - **其余**：强制所有非 GPT 模型（Gemini / Claude / DeepSeek）写 Codex 私有 `*** Begin Patch` 语法带来的额外前缀/格式负担（对比 OpenCode v2 / Claude Code：非 Codex 模型使用 `old_string`/`new_string` 精确+宽容替换的首遍成功率显著更高）。

### 1.3 问题三：多个 Subagent 莫名中断 + 主 Agent 等待期无法介入重试导致卡死
- **`sess-18ee890138a1efe0-4a6` 实测取证（两起独立事故）**：
  - **事故 1（11:24:54–11:25:04，3 个运行中子代理 `Gauss`/`Lovelace`/`Feynman` 同时神秘崩溃）**：
    - 日志 `lx-tui.log.2026-12-06:1291-1319` 抓到实锤：
      ```text
      role=lx-chat pid=40077 03:24:33.956Z INFO recovery: cancelled unfinished subagents recovered=3
      role=lx-chat pid=40077 03:24:33.961Z INFO recovery: skipping recovery: session is owned by another instance session=sess-18ee8baeb42d1b80-16d0
      role=lx-chat pid=2712  03:24:54.720Z WARN child tool timeline sync failed ... error=assistant message is not streaming
      ```
    - 根因：`src/db/chat/subagent.rs:1022-1045` 的 `recover_running_subagents()` **未校验 `try_lock_session` 跨进程锁**，且在 `recovery.rs:20` 先于 session guard 扫描执行！只要用户在后台新开一个 `lx` 实例，就会把另一个存活实例正在跑的所有 subagent 的数据库状态全部改成 `cancelled`/`interrupted`，导致它们在下一次工具写入时集体因 `assistant message is not streaming` 崩溃。
  - **事故 2（19:38–20:29，主 Agent 卡死 50.7 分钟，`Archimedes` 失败无响应、`Ramanujan`/`Galois` 死循环烧掉 177 万 tokens）**：
    - `wait_agent`（`src/event/chat/subagent/mod.rs:283`、`wait.rs:566-590`）对 `wait_for="all"` 硬编码 `auto_continue = true`，`timeout_ms = 300000` 仅作内部重检间隔，**永不返回超时**；
    - 19:59:56 `Archimedes` 触发 HTTP 429 失败（且 Google Gemini 429 限流文案含 `"exceeded your current quota"` 被 `src/chat/client/retry.rs:132` 误判为不可重试终态，`attempts=1` 直接挂掉），但因同批 `Ramanujan`/`Galois` 仍在跑，`wait_for="all"` **未唤醒主 Agent**，主 Agent 无法调用 `resume_agent`/`send_input` 重试；
    - 与此同时，`run_agent_turn`（`src/chat/agent_loop/mod.rs:499`）无步数上限且无 `doom_loop` 重复相同工具调用检测，`Ramanujan` 连续调用同一参数 `read({"limit":80,"offset":300,"path":"src/app/update/chat/mod.rs"})` **586 次**（`body_bytes=2.74 MB`、`usage_input=893,311`），`Galois` 循环 4 个文件 `read` **490 次**（`usage_input=875,116`），直到用户 50 分钟后手动中止；
    - 此外，源码核查还发现两处潜伏崩溃点：`launch.rs:386` 直接复用 `frozen.api_key` 而未像主会话 `stream_start.rs:647` 那样调用 `connect::chat_api_key` 刷新 OAuth token（长任务会 401 中断）；`launch.rs:390` 的 `tokio::spawn` 无 panic 兜底（一旦 panic，`handle.done` 永不触发，`wait_agent` 永久死等）。

### 1.4 问题四：Subagent 几乎不用 Code MCP（21 个里 20 个 0 次调用）与提示词分析
- **核查结论**：
  1. **Subagent 技术上能用 MCP**：日志证实 `explorer` / `complex` / `simple` 分别注入了 `33 / 45 / 44` 个工具（含全部 `mcp__*`），`Hamming`（`complex`）也成功调用过 `mcp__codegraph__codegraph_explore`。
  2. **主 Agent 传给 Subagent 的内容**：只传 `task`/`items`（用户消息），不传主 Agent 的 `LX_SYSTEM_PROMPT`。子会话系统提示由 `compose_subagent_prompt_with_capabilities`（`src/chat/agent/prompts.rs:132-163`）拼装：`head`（角色提示词）+ `# Capability Restrictions` + `render_tail_with(false)`（`# Your Model` → `AGENTS.md` → `## Skills` → `## MCP servers`）。
  3. **为什么不调 MCP（四重叠加原因）**：
     - `EXPLORER_PROMPT`（`prompts.rs:166-197`）显式引导“直接定位路径并 `read`”，提到 MCP 仅有一句负面警告（副作用提醒），完全没有正向的 MCP 优先检索引导；
     - `compose_subagent_prompt_with_capabilities` 在存在自定义 `systemPrompt`（如 `complex`/`simple`）时**直接覆盖替换**内置角色基座，导致内置 `EXECUTOR_PROMPT` 工具纪律丢失；
     - `SystemPromptParts::split`（`src/chat/transport/mod.rs:73`）在 1900 UTF-16 码元处截断，`## MCP servers` 排在 `AGENTS.md` 和 `## Skills` 之后被推到 `<system-instructions>` 用户消息最末端，对 `gemini-4-hydrogen` 等轻量模型权重很弱；
     - `src/event/chat/mcp.rs:46-47` 冷启动不等待直接返回空 `cached_snapshot`（Turn 13 日志 `tools=20` 丢光 29 个 MCP 工具），且 `subagent/context.rs:265` 按主仓 `workspace` 而非子代理有效 `child_cwd`（worktree）取快照。

### 1.5 问题五：未完成任务在重新打开应用后是否会自动运行
- **完整核查结论**：
  - **普通未完成任务不会自动运行**：`recover_startup`（`src/event/chat/rewind/recovery.rs`）与 `btw::recover_startup` 会把所有中断的流式消息、工具调用、子进程、user shell、subagent 统一标为 `interrupted`/`cancelled`（`lx-tui` 重开终端窗格时仅自动拉起 `lxc --session <id>` 恢复视图，不会续跑旧回合）。
  - **但存在一处隐蔽的自动开跑入口（已在 `sess-18ee890138a1efe0-4a6` Turn 13 真实复现）**：`Persistence::load_chat_session_into_pane`（`src/db/service/chat_load.rs:348`）在加载历史会话末尾无条件调用了 `update::request_report_drain_if_idle(state, pane)`。若该会话上次关闭/中止前残留了未投递的 `agent_subagent_report`（`report_delivered = 0`，如 `Archimedes` 的失败报告），次日重开会话就会**自动注入 `[local runtime] subagent reports:` 并启动新一轮 LLM 请求**（Turn 13 在已删除的 worktree 下自动开跑，直到被用户手动打断）。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属模块 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | 重启恢复 & 会话加载 | **重开应用/加载历史会话行为** | **选 A：严格静默，绝不自动开跑**。重启/加载会话只恢复展示态，绝不自动续跑中断任务，也**不在加载历史会话时自动 drain 历史残留的未投递 subagent 报告**；同时修复 `recover_running_subagents` 缺失 `try_lock_session` 跨进程锁导致误杀存活实例 subagent 的 Bug | 仅当前进程内实时完成的后台子代理才经 `drain_reports` 唤醒空闲主会话；重启/重开历史会话不消耗任何模型请求；不新增数据库迁移 |
| Q2 | Subagent 等待 & 可靠性 | **主 Agent 暂停等待 + `wait_agent` 加固 + 防卡死** | **选 A（双轨制，结合 `opencode-v2`）**：① 主推主 Agent 派发子代理后结束本轮**暂停等待**，`drain_reports` 唤醒信封附带 `still_running` 兄弟子代理清单（失败即唤醒重试，其余未完可再次暂停）；② 保留 `wait_agent`（兼容 `exec` 与显式同步），取消 `wait_for="all"` 无限 `auto_continue`，严格遵守 `timeout_ms` 且单目标 `failed` 时立刻提前唤醒并返回各目标实时进度；③ `agent_loop` 新增 `doom_loop` 重复相同工具调用熔断；④ 修复 `launch.rs` OAuth 刷新、panic 兜底、`lifecycle.rs` 死句柄落库与 `retry.rs` Gemini 429 速率限制误判 | 主会话在 TUI 下绝不再因 `wait_for="all"` 无限死等；`exec` 无头模式行为保持兼容；子代理无法重复同一调用超过阈值 |
| Q3 | Subagent 提示词 & MCP | **系统提示词组装与 MCP 优先策略** | **选 A**：① `compose_subagent_prompt_with_capabilities` 改为**基座 + 自定义角色分层叠加**（保留 `EXPLORER_PROMPT`/`EXECUTOR_PROMPT`/`MONITOR_PROMPT` 核心规则，自定义 `systemPrompt` 作为 `# Role Instructions` 追加）；② 在 `EXPLORER_PROMPT`/`EXECUTOR_PROMPT` 加入英文通用 MCP 优先检索引导；③ 在子代理 `render_tail` 中将 `## MCP servers` 提前到 `## Skills` 之前；④ 修复 MCP 冷启动丢工具（优先继承父回合已就绪快照 + 短时等待）并对齐有效 `child_cwd` | 全部模型提示词（系统提示、工具描述、报错）严格使用英文；保持提示词缓存前缀稳定 |
| Q4 | 编辑/写入工具 | **减少编写/编辑工具错误** | **选 A（对齐 `opencode-v2` 模型族适配 + 双向加固）**：① 非 GPT/Codex 模型（Gemini / Claude / DeepSeek 等）默认暴露 `edit(path, old_string, new_string, replace_all)`（精确 → Unicode/引号/破折号归一化 → 行级尾空白忽略，保留 CRLF/LF，未命中返回最接近处的真实行号与源码片段）；② GPT/Codex 模型暴露 `apply_patch(patch)`（`*** Begin Patch` 格式，兼容 `@@ -a,b +c,d @@ [ctx]`、`line_hint` 安全消歧、剥离 `---`/`+++`/`\ No newline` 与真实临近代码片段报错）；③ 两者使用独立规范名避免会话内切模型 schema 冲突，且 `edit` 执行器兼容历史 `{"patch": ...}` 入参，全量复用 `file_diff` / `MutationRecorder` / `ReadRegistry` / `sandbox_gate` / `cwd_switch` | 保留 `read`-before-`edit` 安全门；多处命中无 `replace_all` 或无安全 `line_hint` 时绝不盲改；所有报错全英文 |
| Q5 | lx UI 工具错误渲染 | **单工具与合并组错误着色及 `├─`/`└─` 颜色** | **选 A**：① 所有 `├─`/`└─`/`│`（含修复单卡 `mcp::draw` 与组间分隔竖线）恒定使用 `style::chat_notice_connector()`，绝不染红/黄；② 单工具出错/中断仅标题行（`■ <verb>`）用 `style::agent_fail()`/`style::agent_warn()`；③ 合并组标题行不标红/黄（`■` 与 `<verb>` 保持正常色，尾部 `· N calls · M failed` 保持 muted；若有运行中项按运行态渲染），仅出错/中断的子条目文字内容用红/黄字，`Failed` 与 `Interrupted` 严格对称 | 渲染层严格只读状态，不写死字形；同步更新 `docs/standards/tui-design-requirements.md` |

---

## 3. 总体架构、模块影响面与 1000 行红线预算

经 `wc -l` 实测，涉及修改与新增的生产文件预算如下（生产单文件严格 ≤ 1000 行，临近或超限文件通过抽离职责子模块严格控行）：

| 文件路径 | 当前行数 | 预计变动 | 职责与红线管控 |
|---|---:|---:|---|
| `src/ui/main_content/lx/history/tool/group.rs` | 633 | +15 | `group_header` 取消基于 `worst_status` 的红/黄标题染色（仅保留运行中呼吸态，其余稳态 `Done` + `tint: None`）；`draw_body_animated` 兜底行与组间 `TREE_BAR` 固定用 `style::chat_notice_connector()`，失败兜底文本标红/黄 |
| `src/ui/main_content/lx/history/tool/tree.rs` | 703 | +25 | `decorate_group_call` 不再覆写 `row.prefix_style`（彻底保留 `├─`/`└─`/`│` 默认色），改为对失败/中断 item 的首节点（或全部失败文本行）文本段着色为 `style::agent_fail()`/`style::agent_warn()`；移除不再使用的 `connector_style_of` |
| `src/ui/main_content/lx/history/tool/file_summary.rs` | 576 | +18 | `draw_body`（`Read` 与其他分支）不再把 `first.prefix_style` 染红/黄；失败/中断的组内 item 文本（路径/错误文案）使用 `style::agent_fail()`/`style::agent_warn()` |
| `src/ui/main_content/lx/history/tool/file_diff.rs` | 786 | +15 | `content_rows_with_group` 连接符固定 `style::chat_notice_connector()`；若组内 `file_diff` 项处于 `Failed`/`Interrupted`，对其头部路径段标红/黄 |
| `src/ui/main_content/lx/history/tool/mcp.rs` | 211 | -4 | 修复单卡 `mcp::draw` 把 `├─`/`└─` 染红/黄的违例（删除 `first.prefix_style = Some(connector_style_of)`） |
| `src/ui/main_content/lx/history/tool/subagent.rs` | 1005 | -10 | 仅微调 `list_agents` 快照或复用公共辅助，确保净减行至 ≤ 1000 行 |
| `src/ui/main_content/lx/history/tool/hybrid.rs` | 668 | +6 | 核查 `action == "list"` 快照在合并组出错时的 item 文字着色一致性 |
| `src/chat/tools/edit/replace.rs` *(新增)* | 0 | +320 | 独立实现 `old_string`/`new_string`/`replace_all` 精确与宽容替换引擎（Exact → Unicode 归一化 → 行级忽略尾空白匹配、CRLF/LF 区间保留、`ReadRegistry` + `sandbox_gate` + `MutationRecorder` 原子写盘、未命中返回最接近源码片段） |
| `src/chat/tools/edit/diagnostics.rs` *(新增)* | 0 | +140 | 供 `locate.rs` 与 `replace.rs` 复用的最接近位置相似度搜索与真实文件行号+源码片段错误格式化器 |
| `src/chat/tools/patch.rs` | 418 | +65 | `Block` 增加 `line_hint: Option<usize>`；识别 unified diff `@@ -a,b +c,d @@ [trailing_ctx]`；兼容跳过 `\ No newline at end of file`、外层围栏/heredoc 及误插 `---`/`+++` 行 |
| `src/chat/tools/edit/locate.rs` | 432 | +70 | 支持 `block.line_hint` 安全邻近消歧（多处命中时仅当唯一候选落在邻近窗口内才采用）；未命中时调用 `diagnostics.rs` 输出目标文件最接近处的真实行号与源码片段 |
| `src/chat/tools/edit.rs` | 697 | +35 | 入口 `run` 支持分发 `patch` 模式与 `replace` 模式（`apply_patch` 走 `patch`，`edit` 优先走 `old_string`/`new_string` 并向后兼容历史 `patch` 入参）；保持 ≤ 740 行 |
| `src/chat/tools/mod.rs` & `types.rs` | 220 / 595 | +25 / +20 | 注册 `apply_patch` 工具执行分派；`ToolKind`/`ToolMetadata` 与 `ui/main_content/lx/history/tool/file_diff.rs`、`app/update/chat/view.rs` 同步识别 `apply_patch` 与 `edit` |
| `src/chat/tools/schema.rs` | 759 | +95 | 新增 `uses_patch_edit_surface(provider, model)` 判定（GPT/Codex 家族返回 `true`，其余返回 `false`）；新增 `edit_replace_spec` 与 `apply_patch_spec`；`turn_tools_for_*` 按模型族暴露对应工具（总行数 ~855 ≤ 1000） |
| `src/chat/tools/cwd.rs` & `agent_loop/cwd_switch.rs` | 533 / 422 | +35 / +15 | `extract_write_or_edit_targets` 与 `relocate_write_or_edit_arguments` 同时支持 `edit(path, old_string, ...)` 与 `apply_patch(patch)` |
| `src/chat/agent_loop/doom_loop.rs` *(新增)* | 0 | +160 | 独立实现重复相同工具调用检测器（规范化工具名 + 参数指纹、连续相同与小周期循环检测、先软警告纠偏再硬熔断机制），避免撑爆已达 1000 行的 `agent_loop/mod.rs` |
| `src/chat/agent_loop/mod.rs` | 1000 | ±0（微拆 ≤ 995） | 将 `doom_loop` 接入工具执行后判定；同时抽离 1 个小辅助到 `doom_loop.rs` 保证 `mod.rs` ≤ 995 行 |
| `src/chat/client/retry.rs` | 340 | +25 | 精细化 429 分类：仅当明确属于账单/余额/硬配额耗尽（如 `billing_hard_limit` / `insufficient_quota` / `out of credits`）或无 `Retry-After` 且属于非速率错误时判终态；Google Gemini RPM/TPM 限流 429（含 `Retry-After` / `retryDelay` / `RESOURCE_EXHAUSTED` per-minute quota）允许退避重试 |
| `src/db/chat/subagent/recovery.rs` *(新增)* | 0 | +95 | 从已达 1122 行的 `src/db/chat/subagent.rs` 迁出并升级启动恢复逻辑：提供 `subagent_sessions_needing_recovery()` + `recover_running_subagents_for_sessions(guarded)`，按跨进程 session 锁逐会话恢复，绝不误杀其他存活进程 |
| `src/db/chat/subagent.rs` | 1122 | -35 | 移除旧的无锁全局 `recover_running_subagents` 主体，委托至 `recovery.rs`（净减行，逐步回落至红线内） |
| `src/event/chat/rewind/recovery.rs` | 311 | +35 | 将 `recover_running_subagents` 纳入 `try_lock_session` 跨进程锁保护（同时校验父/子会话锁，拿不到锁一律跳过） |
| `src/db/service/chat_load.rs` | 366 | -10 | 移除加载历史会话末尾无条件调用 `request_report_drain_if_idle`（彻底阻止重开/切历史会话时自动消费旧未投递报告开跑模型） |
| `src/event/chat/subagent/launch.rs` | 748 | +45 | ① 子代理请求前通过 `connect::chat_api_key(&provider, api_key).await` 实时刷新 OAuth token；② 为 `tokio::spawn` 增加 `SubagentPanicGuard`（RAII Drop 兜底发送 `Finished(Failed("subagent task panicked"))`，彻底杜绝 panic 永久挂死） |
| `src/event/chat/subagent/lifecycle.rs` | 312 | +18 | 修复 `cancel_for_session` 遇到死 `handle`（`cancel.send` 失败）时同步调用 `finish_subagent_with_billing` 落库终态，不留僵尸 `running` 行 |
| `src/event/chat/subagent/settle.rs` | 685 | +55 | `drain_reports` 唤醒信封对齐 `opencode-v2` `formatBody`：查询同父会话下仍在运行/排队的兄弟子代理，追加 `<still_running>` / `Background work still running:` 清单与明确重试/继续暂停指引 |
| `src/event/chat/subagent/wait.rs` | 608 | +65 | ① 取消 `wait_for="all"` 无限 `auto_continue`（`handle_subagent_wait_ready` 遵守 `timeout_ms` 返回 `timed_out: true`）；② `wait_for="all"` 监听到任一目标进入 `failed` 终态时立刻提前唤醒主 Agent；③ 返回结果附带仍在运行目标的实时进度摘要（已跑步数、最近工具名、已运行耗时） |
| `src/event/chat/subagent/mod.rs` | 981 | +4 | `handle_subagent_op_with_call` 将 `auto_continue` 置 `false`（不再对 `WaitMode::All` 无限续等） |
| `src/chat/agent/exec/subagent/settle.rs` | 717 | +45 | 无头 `exec` 模式与 TUI `wait.rs` 保持一致的超时返回、单失败早唤醒与进度摘要 |
| `src/chat/agent/prompts.rs` | 254 | +55 | ① `compose_subagent_prompt_with_capabilities` 改为**基座 + 自定义角色分层叠加**；② `EXPLORER_PROMPT` / `EXECUTOR_PROMPT` 增加英文通用 MCP 优先检索引导与防循环提醒 |
| `src/chat/prompt.rs` | 637 | +25 | `PromptParts::render_tail_with` 增加 `mcp_before_skills`（或统一将 `## MCP servers` 置于 `## Skills` 之前）；主系统提示补充 `opencode-v2` 风格的“派发子代理后可暂停等待异步唤醒”引导 |
| `src/chat/tools/subagent.rs` | 472 | +25 | 更新 `spawn_agent` / `wait_agent` 描述与 `spawn_agent` 返回提示文本（引导默认后台暂停等待，失败即唤醒重试；`wait_agent` 明确说明遵守 `timeout_ms` 且失败提前唤醒） |
| `src/event/chat/mcp.rs` & `event/chat/subagent/context.rs` | 169 / 975 | +35 / +18 | MCP 冷启动支持有界短等（或复用父回合已就绪快照，避免首轮 0 工具）；子代理优先按 `child_cwd`（worktree）关联 MCP 上下文并保证 `context.rs` ≤ 995 行 |

> - **数据库 Schema 零变更**：不改 `SCHEMA_VERSION`，不增删表/列，零迁移风险。
> - **依赖方向合规**：`ui/` 仅只读 `app::state`，不做状态修改或 IO；`app/` 不反向依赖 `ui/` 或 `event/`。
> - **规范红线**：生产代码零 `unwrap()`/`expect()`；全部模型提示词与 TUI 可见文案全英文；生产文件严格 ≤ 1000 行。

---

## 4. 需求一详细设计：`src/ui/main_content/lx/` 工具错误显示与树形前缀不染色

### 4.1 逐模块现状清查与目标规则

| 渲染场景 | 当前实现与问题 | 改造后目标效果 |
|---|---|---|
| **单工具 `Failed`** | `header_with_mark`（`header.rs:186`）给 `■` + `<verb>` 染 `style::agent_fail()`；`mcp::draw`（`mcp.rs:177`）错误地把 `├─`/`└─` 也染红 | 仅第 1 行标题（`■ <verb>`）用 `style::agent_fail()`；`├─`/`└─` 恒为 `style::chat_notice_connector()`；第 2 行错误详情维持 `style::text()`（修复 `mcp::draw` 例外） |
| **单工具 `Interrupted`** | 同上用 `style::agent_warn()`；`mcp::draw` 把 `├─`/`└─` 染黄 | 与 `Failed` 严格对称：仅第 1 行标题标黄，`├─`/`└─` 恒为灰，详情行维持正常色 |
| **合并组标题行 (`group_header`)** | `group.rs:95-134` 用 `worst_status(calls)`，只要有 1 个 `Failed`/`Interrupted`，整行 `■ <verb>` 变红/变黄 | `group_header` 不再按 `worst_status` 给标题标红/黄：`tint` 恒为 `None`；`mark` 仅区分是否有仍在运行中的项（有则 `StepMark::Alive(loading_frame)`，否则 `StepMark::Done`）；标题 `■ <verb>` 保持工具常规绿（或运行态青），尾部 `· N calls · M failed` 保持 `agent_step_detail()`（muted） |
| **合并组内出错/中断 item** | `tree::decorate_group_call`、`file_summary::draw_body`、`file_diff::content_rows_with_group`、`group::draw_body_animated` 均把 `├─`/`└─`/`│` 染红/黄，而正文大多是白字 | 1. 所有 `├─`/`└─`/`│`（含组间分隔线 `TREE_BAR`）恒为 `style::chat_notice_connector()`；<br>2. 出错 item 的**正文文字**（含首行摘要/路径/错误文案与尾部状态）统一使用 `style::agent_fail()`，中断 item 正文统一使用 `style::agent_warn()`；<br>3. 成功或运行中的兄弟 item 保持原有配色不变 |

### 4.2 关键代码设计

#### 1. `src/ui/main_content/lx/history/tool/group.rs` — 组标题不标红/黄 + 分隔线不染色
```rust
// src/ui/main_content/lx/history/tool/group.rs
pub(crate) fn group_header(
    calls: &[&ToolCallView],
    total_count: usize,
    mode: GroupMode,
    width: u16,
    loading_frame: usize,
    animating: bool,
) -> Vec<Segment> {
    let Some(first) = calls.first() else {
        return Vec::new();
    };
    let any_running = calls.iter().any(|call| {
        matches!(
            effective_status(call),
            ToolStatus::Running | ToolStatus::InputStreaming | ToolStatus::Pending
        )
    });
    let mark = if any_running {
        StepMark::Alive(loading_frame)
    } else {
        StepMark::Done
    };
    let status = aggregate_status(calls, total_count, mode);
    header_with_tint(
        None, // 合并组标题永不整体标红/标黄；错误反馈收敛到具体失败 item
        width,
        loading_frame,
        animating,
        &display_verb(first),
        status,
        mark,
    )
}
```
在 `draw_body_animated`（`group.rs:385-405`）：
- 空详情兜底行：前缀 `prefix`（`TREE_BRANCH`/`TREE_LEAF`）恒用 `style::chat_notice_connector()`；文本段按 `effective_status(call)` 取 `style::agent_fail()`（`Failed`）/ `style::agent_warn()`（`Interrupted`）/ `style::agent_step_detail()`（其余）。
- 组间分隔行 `TREE_BAR`（`"  │  "`）：恒用 `style::chat_notice_connector()`，严禁受前一条失败状态污染。

#### 2. `src/ui/main_content/lx/history/tool/tree.rs` — 仅着色失败/中断 item 文字，绝不触碰 `prefix_style`
```rust
// src/ui/main_content/lx/history/tool/tree.rs
/// 返回合并组内条目在失败/中断时的正文高亮色；正常态返回 `None`。
pub(crate) fn group_item_error_style(call: &crate::app::state::ToolCallView) -> Option<Style> {
    match super::group::effective_status(call) {
        crate::app::state::ToolStatus::Failed => Some(style::agent_fail()),
        crate::app::state::ToolStatus::Interrupted => Some(style::agent_warn()),
        _ => None,
    }
}

pub(crate) fn decorate_group_call(
    rows: &mut [Row],
    call: &crate::app::state::ToolCallView,
    status: Option<String>,
    width: u16,
) {
    // 不再修改 row.prefix_style：所有 ├─ / └─ / │ 恒保持默认连接符色。
    if let Some(item_style) = group_item_error_style(call)
        && let Some(first_node) = rows.iter().find_map(|row| row.node)
    {
        for row in rows.iter_mut() {
            if row.node == Some(first_node) {
                for seg in &mut row.segments {
                    seg.style = item_style;
                }
            }
        }
    }
    // 尾部状态文本同样按 effective_status 着色（Failed 红 / Interrupted 黄 / 其余按原样）
    let effective = super::group::effective_status(call);
    let tail_status = status.or_else(|| match effective {
        crate::app::state::ToolStatus::Failed if call.error.as_deref().unwrap_or("").is_empty() => {
            Some("failed".to_string())
        }
        crate::app::state::ToolStatus::Interrupted
            if call.error.as_deref().unwrap_or("").is_empty() =>
        {
            Some("interrupted".to_string())
        }
        _ => None,
    });
    if let Some(text) = tail_status {
        append_status_styled(rows, &text, effective, width);
    }
}
```
> **设计要点**：
> - 对 `node == Some(first_node)` 全部物理折行染色（而非仅 `row.first`），保证失败条目的长路径或错误文本换行后依然整条红色，且每行行首的 `├─` / `└─` / `│` 前缀因为存储在 `row.prefix` + `row.prefix_style = None`，恒定渲染为 `style::chat_notice_connector()`。
> - 当出错条目展开子节点（例如 `├─` 的命令参数 + `└─` 的错误输出）时，折叠态下所有错误信息和标题行均呈红色；展开后的嵌套输出行遵循全局规范（`└─` 压暗 markdown）或错误行自身样式，树干 `│` / `├─` / `└─` 始终保持默认灰。

#### 3. 特殊渲染器对齐清单
- **`file_summary.rs:552-575`（`Read` 与通用文件工具 `draw_body`）**：移除 `first.prefix_style = Some(tree::connector_style_of(call))`；对 `Kind::Read` 等跳过 `decorate_group_call` 的路径，若 `let Some(item_style) = tree::group_item_error_style(call)`，将 `first_node` 所有 `row.segments` 着色为 `item_style`。
- **`file_diff.rs:287-291`（`content_rows_with_group`）**：`connector_style` 恒为 `style::chat_notice_connector()`；若 `in_group && index == 0` 且 `let Some(item_style) = tree::group_item_error_style(call)`，将文件头路径段着色为 `item_style`。
- **`mcp.rs:177-183`（单卡 `mcp::draw`）**：删除给 `first.prefix_style` 染红/黄的代码，恢复单卡 `└─` 为默认灰连接符。
- **`hybrid.rs:650-664`（`action == "list"`）**：若 `list` 合并快照失败/中断，同样只对 `first_node` 文字段施加 `group_item_error_style`，不染前缀。

#### 4. 文档与既有测试同步
- 更新 `docs/standards/tui-design-requirements.md`（合并工具组规则段落）明确记录该着色规范；
- 同步更新 `src/ui/main_content/lx/history/tests/tool_grouping.rs` 与 `src/ui/main_content/lx/history/tool/mcp/tests.rs` 中断言旧行为（组标题染红、连接符染红）的用例，并新增完整回归断言。

---

## 5. 需求二详细设计：模型族自适应编辑工具（`edit` 精确/宽容替换 + `apply_patch` 补丁加固）

### 5.1 架构决策：独立规范名 + 按模型族路由 + 向后兼容

对齐 `opencode-v2` 的双工具模型适配架构，同时解决会话中途切换模型（例如从 Gemini 切到 GPT-5）时的历史回放 schema 冲突问题：

| 工具规范名 | 暴露对象（`uses_patch_edit_surface`） | 参数结构 | 适用优势 |
|---|---|---|---|
| **`edit`** | **非 GPT/Codex 模型**（Gemini、Claude、DeepSeek、Qwen、Llama 等所有通用模型） | `{ path, old_string, new_string, replace_all?, read_version? }` | 零 diff 语法负担，直接粘贴 `read` 原文即可替换，首遍成功率最高 |
| **`apply_patch`** | **GPT-5 / Codex 系列模型**（模型 ID 匹配 `gpt-5` / `codex` 的 OpenAI patch 训练分布） | `{ patch, read_versions? }` | 发挥 Codex 原生 RL 训练的多文件补丁与重命名/删除能力 |

> **关键兼容不变量**：
> 1. **执行器双兼容**：`src/chat/tools/mod.rs` 对 `"apply_patch"` 路由到 `edit::run_patch`；对 `"edit"` 优先检测 `old_string` / `new_string` 路由到 `edit::replace::run_replace`，若入参包含 `"patch"` 键（历史会话、旧测试、模型偶发幻觉调用）则无缝回退到 `edit::run_patch`，确保零破坏性回归。
> 2. **全链路复用**：`edit::replace::run_replace` 产出与 `edit::run_patch` 完全相同的 `ToolExecutionResult::Completed { changes: vec![FileChange { ... }], ... }`，无缝复用现有的 `ReadRegistry`（read-before-edit）、`sandbox_gate`、`cwd_switch` 自动切目录、`MutationRecorder`（rewind 账本与并发文件锁）、`file_diff` UI diff 卡片。
> 3. **UI 卡片与 Hook 识别**：`src/app/update/chat/view.rs`、`src/ui/main_content/lx/history/tool/file_diff.rs`、`group.rs`、hooks 工具清单同步将 `"apply_patch"` 识别为与 `"edit"` 同类的文件编辑工具（动词 `Edit`、支持 diff 卡片与合并分组）。

### 5.2 模型族判定函数（`src/chat/tools/schema.rs`）

```rust
/// 判定当前模型是否优先使用 Codex 风格 `apply_patch`（`*** Begin Patch`）格式。
///
/// 仅对经过 Codex/apply_patch 专项训练的 OpenAI GPT-5 / Codex 模型启用 `apply_patch`；
/// Gemini、Claude、DeepSeek 及其他通用模型默认使用出错率更低的 `edit(path, old_string, new_string)`。
pub fn uses_patch_edit_surface(provider: Option<&str>, model_id: Option<&str>) -> bool {
    let Some(model) = model_id.map(str::trim).filter(|m| !m.is_empty()) else {
        return false;
    };
    let lower = model.to_ascii_lowercase();
    let is_openai_family = provider
        .map(|p| p.to_ascii_lowercase())
        .is_some_and(|p| p.contains("openai") || p.contains("codex"))
        || lower.starts_with("gpt-")
        || lower.contains("/gpt-")
        || lower.contains("codex");
    if !is_openai_family {
        return false;
    }
    lower.contains("codex") || lower.contains("gpt-5")
}
```
> 若调用方未传入模型信息（如单测或通用 catalog），保持确定性默认回退（按需传入 `Option<(&str, &str)>`）。

### 5.3 新增精确/宽容替换引擎（`src/chat/tools/edit/replace.rs`）

#### Schema 定义（全英文，对齐 `opencode-v2` `edit.ts`）
```json
{
  "type": "object",
  "properties": {
    "path": {
      "type": "string",
      "description": "Target file path; relative paths resolve against the current session working directory."
    },
    "old_string": {
      "type": "string",
      "description": "Exact text to find and replace. Preserve indentation and omit line-number prefixes such as `1: ` from `read` output."
    },
    "new_string": {
      "type": "string",
      "description": "Replacement text (must differ from old_string)."
    },
    "replace_all": {
      "type": "boolean",
      "description": "Replace every occurrence of old_string when true; when false (default), old_string must match uniquely."
    },
    "read_version": {
      "type": "string",
      "description": "Optional `file_version` token from `read`. The session tracks read/written versions automatically."
    }
  },
  "required": ["path", "old_string", "new_string"],
  "additionalProperties": false
}
```

#### 三级匹配与行尾保留策略
1. **前置校验**：
   - `old_string.is_empty()` → `InvalidArguments("old_string must not be empty; use write to create or overwrite a file")`;
   - `old_string == new_string` → `NoChanges("new_string is identical to old_string; no changes made")`;
   - `sandbox_gate::ensure_writable` + `ReadRegistry`（未读过或磁盘已变报 `StaleRead`）+ `lock::with_path_locks` + `mutation::lock_external` + `ensure_single_link`。
2. **在 LF 视图上执行分层匹配**（先将原文件按 `SourceText::parse` 解析出 `bom`、`newline`、`trailing_newline` 与 LF 标准化文本 `lf_content`）：
   - **Tier 1（Exact 子串匹配）**：直接查找 `old_string` 在 `lf_content` 中的非重叠出现区间。
   - **Tier 2（Unicode 排版标点归一化子串匹配）**：映射弯引号 `‘’`/`“”`、Unicode 破折号 `–—−`、不间断空格 `\u{00A0}` 后查找非重叠匹配（同时记录原始字节边界）。
   - **Tier 3（行级忽略行尾空白 + Unicode 归一化匹配，对齐 `opencode-v2` `findLineOccurrences`）**：按行切分，忽略每行尾随空白与 Unicode 标点差异；保留最后一行是否含尾随 `\n` 的精确边界。
   - **唯一性检查**：
     - 任一层找到 `hits.len() == 1` → 直接应用替换；
     - `hits.len() > 1` 且 `replace_all == true` → 倒序全部替换；
     - `hits.len() > 1` 且 `replace_all == false` → 返回 `PatchContextMismatch`，列出全部命中行号与每处 1 行预览，提示补充上下文或设 `replace_all: true`；
     - 全部层均为 0 命中 → 调用 `diagnostics::format_closest_mismatch(...)` 返回文件中最相似区域的真实行号与实际源码片段（最多 12 行）。
3. **写盘与行尾还原**：
   - 使用原文件的 `bom` 与 `newline`（CRLF / LF）编码新内容，经 `mutation::capture` + `write_file_atomic` 落盘，刷新 `ReadRegistry`，计算 unified diff 生成 `FileChange` 返回。

### 5.4 `apply_patch` 解析、定位与诊断加固（`patch.rs` / `locate.rs` / `diagnostics.rs`）

#### 1. `src/chat/tools/patch.rs` 容错增强
- `Block` 结构增加 `pub line_hint: Option<usize>`（0-based 建议起始行号）。
- **解析 unified diff `@@` 头部**（彻底根治 `sess-18ee890138a1efe0-4a6` 58% 的 `edit` 报错）：
  ```rust
  /// 解析 `@@` 之后的头部：
  /// - `@@`                         -> (None, None)
  /// - `@@ fn foo()`                -> (Some("fn foo()"), None)
  /// - `@@ -76,6 +76,9 @@`          -> (None, Some(75))
  /// - `@@ -76,6 +76,9 @@ fn foo()` -> (Some("fn foo()"), Some(75))
  fn parse_hunk_header(rest: &str) -> (Option<String>, Option<usize>) {
      let trimmed = rest.trim();
      if trimmed.is_empty() {
          return (None, None);
      }
      if let Some((range_part, after_close)) = trimmed.split_once("@@")
          && let Some(line_hint) = parse_unified_old_start(range_part.trim())
      {
          let trailing = after_close.trim();
          let ctx = (!trailing.is_empty()).then(|| trailing.to_string());
          return (ctx, Some(line_hint));
      }
      (Some(trimmed.to_string()), None)
  }

  fn parse_unified_old_start(range: &str) -> Option<usize> {
      // 匹配 `-<old_start>[,<old_count>] +<new_start>[,<new_count>]`
      let mut parts = range.split_whitespace();
      let old_part = parts.next()?.strip_prefix('-')?;
      let new_part = parts.next()?.strip_prefix('+')?;
      if parts.next().is_some() {
          return None;
      }
      let old_start: usize = old_part.split(',').next()?.parse().ok()?;
      let _new_start: usize = new_part.split(',').next()?.parse().ok()?;
      Some(old_start.saturating_sub(1))
  }
  ```
- **其他高频 git diff 残留兼容**：
  - `parse()` 入口自动剥离外层 Markdown 围栏（```` ```diff ```` / ```` ``` ````）或 Codex 风格的 heredoc 包装（`<<'EOF'` ... `EOF`）；
  - `parse_update()` 内忽略 `\ No newline at end of file` 行；
  - `parse_update()` 在首个 `@@` 出现之前忽略冗余的 `--- a/...` / `+++ b/...` 头行。

#### 2. `src/chat/tools/edit/locate.rs` 行号提示安全消歧
- 当 `hits.len() > 1` 且 `block.line_hint` 为 `Some(hint)` 时：
  ```rust
  const LINE_HINT_DISAMBIGUATION_WINDOW: usize = 30;
  ```
  统计落在 `|pos - hint| <= LINE_HINT_DISAMBIGUATION_WINDOW` 内的候选：
  - **仅当窗口内恰好有 1 个候选**（或最近候选距离 `<= 5` 行且次近候选距离 `> 30` 行）时安全选中该候选；
  - 否则依然拒绝修改并返回 `PatchContextMismatch`（绝不盲改错误位置），同时附带各候选位置的 1 行代码预览。

#### 3. `src/chat/tools/edit/diagnostics.rs` 真实源码最接近片段反馈
- 当 `old_lines` 未在文件中匹配时，滑动窗口按归一化行重合率（matched non-empty lines / total non-empty lines，要求相似度 `>= 0.4`）找出最接近位置 `best_start`，在报错文本中附加：
  ```text
  closest match in src/foo.rs around lines 72-81 (actual file content):
    72: ...
    73: ...
  ```
- 限制最多回显 12 行、单行截断 160 字符，避免污染上下文，让模型无需额外 `read` 即可一次修正。

#### 4. `cwd.rs` 与 `cwd_switch.rs` 适配
- `extract_write_or_edit_targets(tool_name, args_json)` 同时支持：
  - `tool_name == "write"` → 提取 `path`；
  - `tool_name == "edit"` → 若含 `path` 提取 `path`，若含 `patch` 提取 patch 目标；
  - `tool_name == "apply_patch"` → 提取 patch 目标。
- `relocate_write_or_edit_arguments` 同步覆盖 `edit`（`path` + 可选 `read_version`）与 `apply_patch`（`patch` + `read_versions`）。

---

## 6. 需求三详细设计：Subagent 中断根因修复、暂停等待异步唤醒、`wait_agent` 加固与 `doom_loop` 熔断

### 6.1 根治多实例误杀 Subagent（P0 Bug 修复）

- **问题代码**：`src/event/chat/rewind/recovery.rs:20` 无锁调用 `database.recover_running_subagents()`，直接全局 `UPDATE agent_subagent SET status = 'cancelled' WHERE status IN ('pending', 'running')`。
- **修复方案**（新增 `src/db/chat/subagent/recovery.rs`）：
  1. 新增查询 `Database::subagent_sessions_needing_recovery(&self) -> Result<Vec<(String, String)>>`，返回所有处于 `pending`/`running` 状态、或存在 `streaming` 子消息、或存在 `running` 子输入的 `(parent_session_id, child_session_id)` 对。
  2. 在 `src/event/chat/rewind/recovery.rs::recover_startup` 中：
     - 对每组 `(parent_session_id, child_session_id)`，**必须同时尝试获取子会话锁 `try_lock_session(&child_session_id)`**（若父会话未锁定则也可并入，核心是：存活子代理在 `launch.rs:434` 持有 `try_lock_session(&child_session_id)`！拿不到 `child_session_id` 锁就说明另一个进程正在运行该子代理，**必须跳过！**）；
     - 仅把拿到锁的 `guarded_child_sessions` 传给 `database.recover_running_subagents_for(&guarded_child_sessions)`，在单事务中只更新 `child_session_id IN (...)` 对应的 `agent_subagent` / `agent_message` / `agent_subagent_input` 行！
  3. 同步保留 `recover_running_subagents()` 仅作测试/全量内部封装（或内部直接走同一按列表过滤 SQL），彻底消灭跨进程误杀。

### 6.2 根治 Subagent 运行期静默崩溃与假死（3 处底层加固）

1. **OAuth Token 运行期实时刷新（`src/event/chat/subagent/launch.rs:386, 452-465`）**：
   - 在 `launch_child_turn` 传入 `provider_id: frozen.provider.clone()`（或在每次 `stream_one` 调用前），与主会话 `stream_start.rs:647` 完全对齐：
     ```rust
     let fresh_key = crate::connect::chat_api_key(&provider_id, api_key.clone()).await;
     ```
   - 避免长周期子代理因 OAuth token 过期而收到不可重试的 HTTP 401。
2. **Spawn Task Panic RAII 兜底守卫（`src/event/chat/subagent/launch.rs:390-510`）**：
   - 定义轻量 `struct FinishGuard { sent: bool, key: RequestKey, sender: UnboundedSender<AppEvent> }`：
     ```rust
     impl Drop for FinishGuard {
         fn drop(&mut self) {
             if !self.sent {
                 let _ = self.sender.send(AppEvent::ChatNet(ChatNetEvent::Finished {
                     key: self.key.clone(),
                     reason: StopReason::Failed {
                         code: "subagent task panicked".into(),
                     },
                     budget_exceeded: false,
                     usage: Usage::default(),
                     billing: Usage::default(),
                     throughput: Default::default(),
                 }));
             }
         }
     }
     ```
   - 正常发送 `Finished` 后置 `guard.sent = true`。一旦任务内部发生任何 panic 或意外提前 unwind，`Drop` 必然投递 `Finished(Failed)`，触发 `finish_subagent_with_billing` 清理句柄、写库并唤醒 `handle.done`，彻底消除永久僵尸 `STATUS_RUNNING`。
3. **`cancel_for_session` 死句柄落库（`src/event/chat/subagent/lifecycle.rs:104-107`）**：
   - 当 `handle.cancel.send(true).is_err()` 时，调用 `finish_subagent_with_billing` 将 DB 行置为 `cancelled`，不再遗留脏 `running` 状态。
4. **Gemini 429 速率限制误判修复（`src/chat/client/retry.rs:122-145`）**：
   - `is_terminal_error(status, detail)` 对 HTTP 429 区分**硬账单配额耗尽**与**每分钟 RPM/TPM 速率限流**：
     - 若 detail 包含 `per minute` / `rate limit` / `retry in` / `retryDelay` / `generativelanguage.googleapis.com` 的临时限流信号（或响应头含 `Retry-After`），不判为 `terminal_error`，允许走 `retry.rs` 的退避重试（最多 5 次，最长尊重 `Retry-After`）；
     - 真正不可重试的硬账单耗尽（`insufficient_quota`、`billing_hard_limit`、`credit balance is too low`、`out of credits`）以及非 429 的 402/403 配额错误仍保持 `terminal_error = true`。

### 6.3 对齐 `opencode-v2`：主 Agent 暂停等待 + 异步事件唤醒（附带 `still_running` 清单）

#### 1. `drain_reports` 信封升级（`src/event/chat/subagent/settle.rs:450-539`）
- 在 `drain_reports` 组装 `[local runtime] subagent reports:` 信封时，同步从 `streams.subagents` + `database.list_subagents(&workspace, &session_id)` 收集同一父会话下**仍在运行或有排队任务的兄弟子代理**（`still_running`）：
  ```text
  [local runtime] subagent reports:
  <subagent_report agent_id="..." nickname="Archimedes" title="..." role="explorer" status="failed" files_changed="0" duration_ms="...">
  [Partial report (failed; ...)] ...
  </subagent_report>

  Background subagents still running:
  - Ramanujan (agent_id="...", role="explorer", status="running"): 审查待生效队列与流式交互改动
  - Galois (agent_id="...", role="explorer", status="running"): 审查Subagent与Hybrid等待过滤改动

  Note: If any subagent above failed and needs retry, use `resume_agent`/`send_input` or `spawn_agent`. If you are waiting for the remaining running subagents above, briefly note your action and end your response — you will be woken automatically when they finish.
  ```
- **交互闭环**：
  1. 主 Agent 调 `spawn_agent` 派发 3 个子代理 → `spawn_agent` 返回文案提示主 Agent：继续不重叠工作，或简短汇报并**直接结束本轮（暂停等待）**，无需阻塞轮询；
  2. 主 Agent 结束本轮，TUI 窗格回到 Idle（用户随时可发消息、可查看 Agents 面板中实时运行的 3 个子代理）；
  3. 其中 1 个子代理失败（或完成）→ `finish_subagent_with_billing` → `drain_reports` 立刻唤醒空闲的主 Agent，并带上另外 2 个仍在跑的清单；
  4. 主 Agent 看到失败项 → 立即 `resume_agent`/`send_input` 或重派 1 个替代子代理 → 简短说明“已重试 Archimedes，继续等待其余子代理”并再次结束本轮暂停；
  5. 其余子代理全部完成后，`Background subagents still running:` 为空，主 Agent 汇总并输出最终结论。

#### 2. 防止与决策 [1]（重开历史会话静默）冲突
- `drain_reports` 仅在以下**当前进程实时运行期**时机触发：
  1. 存活子代理本轮结束回调 `settle::finish_subagent_with_billing`（`settle.rs:380`）；
  2. 主回合刚结束或本地 `!cmd` 结束回到 Idle（`steer.rs::on_finish_ack`、`user_shell.rs::on_user_shell_terminal`）且内存中该会话存在本进程刚产出的未投递报告；
- **绝不在 `Persistence::load_chat_session_into_pane`（重启/切历史会话加载）中触发 `request_report_drain_if_idle`**（详见第 8 节）。

### 6.4 加固 `wait_agent`（双轨兼容 `exec` 与显式等待）

1. **取消 `wait_for="all"` 的无限 `auto_continue`**：
   - `src/event/chat/subagent/mod.rs:283`：`auto_continue` 不再对 `WaitMode::All` 置 `true`（直接移除 `auto_continue` 无限续等分支，使 `timeout_ms` 成为真实截止时间）。
2. **`wait_for="all"` 遇到任一目标 `failed` 时提前唤醒主 Agent**：
   - 在 `src/event/chat/subagent/wait.rs` 中，等待循环监听每个目标的 `done` watch：
     - 当 `WaitMode::All` 时，某目标完成：若该目标终态为 `STATUS_FAILED`（含异常终止/熔断），**立即跳出等待并唤醒主 Agent**（顺带收集此刻其他已终态的目标，其余仍在跑的目标返回 `status: "running"` + 进度快照），并在工具输出摘要中明确提示：
       `"Wait returned early because 1 target failed while N target(s) are still running. You can retry the failed target via resume_agent/send_input or spawn_agent."`
     - 若全部目标均正常 `completed`/`cancelled`/`stopped`，则等全部到达终态后一并返回；
     - 若到达 `timeout_ms` 仍有目标在跑，返回 `timed_out: true` 与各目标实时进度快照（已执行工具步数、最近工具名、已运行时长），把控制权交还主 Agent。
3. **无头 `exec` 模式同步对齐**（`src/chat/agent/exec/subagent/settle.rs`）：同样遵守 `timeout_ms` 且单目标 `failed` 时提前唤醒。

### 6.5 `agent_loop` 重复相同工具调用熔断器（`src/chat/agent_loop/doom_loop.rs`）

针对 `Ramanujan`（586 次相同 `read`）和 `Galois`（490 次 4 文件循环 `read`）的真实事故，参考 `opencode-v2` 的 `doom_loop` 护栏设计两级防护：

```rust
// src/chat/agent_loop/doom_loop.rs
/// 连续完全相同调用（工具名 + 规范化参数 JSON）触发软警告与硬熔断阈值。
pub(super) const IDENTICAL_WARN_THRESHOLD: usize = 3;
pub(super) const IDENTICAL_BREAK_THRESHOLD: usize = 5;
/// 小周期循环（周期 P ∈ 2..=4，如 A→B→A→B 或 A→B→C→D 反复循环）检测窗口与阈值。
pub(super) const CYCLE_WINDOW: usize = 24;
pub(super) const CYCLE_MIN_REPEATS: usize = 3; // 同一周期模式连续重复 ≥ 3 轮（至少 6~12 次调用）

pub(super) enum LoopAction {
    Continue,
    /// 首次触达阈值：向模型注入纠偏提示（禁止重复同一调用，要求换工具/换策略或结束汇总）。
    Warn(String),
    /// 纠偏无效后再次触达：强制终止本轮，避免无限烧 token。
    Break(String),
}
```
- **参数指纹规范化**：对工具参数解析为 `serde_json::Value` 并按 key 排序序列化（抹除空格/键序抖动），与 `call.name` 拼接做指纹；
- **排除合法轮询工具**：对 `write_stdin`（等待长命令输出，且 `chars` 为空）与 `wait_agent` 不触发 `doom_loop` 误杀（仍对极长无输出轮询可设更高独立阈值，如 20 次无新字节输出警告）；
- **两级处置**：
  1. **第 1 次命中（`Warn`）**：不立即杀掉子代理，而是把明确的英文系统提醒附加到该次工具返回之后（或作为本步注入）：`"Loop detected: you have called `read` with identical arguments 3 times in a row. Stop repeating the same call; use code-search MCP tools, change parameters, or finish and report your findings."` 给模型一次自救机会；
  2. **仍不收敛（`Break`）**：到达 `IDENTICAL_BREAK_THRESHOLD`（5 次）或周期循环达标后，直接以 `StopReason::Failed { code: "tool call loop detected" }` 结束当前子代理回合，附带清晰部分报告唤醒主 Agent，彻底杜绝 50 分钟烧掉百万 token 的惨剧！

---

## 7. 需求四详细设计：Subagent 提示词分层叠加与 MCP 优先调用优化

### 7.1 提示词组装重构（`src/chat/agent/prompts.rs`）

1. **基座 + 自定义角色分层叠加**：
   - 修复前：`let head = custom_prompt.unwrap_or_else(|| role.system_prompt());`（自定义角色直接抹掉 `EXECUTOR_PROMPT`/`EXPLORER_PROMPT`）。
   - 修复后：
     ```rust
     pub fn compose_subagent_prompt_with_capabilities(
         role: AgentRole,
         custom_prompt: Option<&str>,
         capabilities: crate::config::subagents::RoleCapabilities,
         parts: crate::chat::prompt::PromptParts<'_>,
     ) -> String {
         let base = role.system_prompt();
         let custom = custom_prompt.map(str::trim).filter(|s| !s.is_empty());
         let mut sections: Vec<String> = vec![base.to_string()];
         if let Some(custom) = custom {
             sections.push(format!("# Role Instructions\n\n{custom}"));
         }
         // Capability Restrictions ...
         // Tail（MCP servers 提前至 Skills 之前）
         sections.push(parts.render_tail_for_subagent());
         format!("{}\n", sections.join("\n\n"))
     }
     ```
   - 效果：自定义角色 `complex`/`simple` 既保留用户自定义的职责边界，又完整保留 `EXECUTOR_PROMPT` 的 `read`-before-`edit`、最小改动、沙箱审批与验证纪律。

2. **显式、通用的 MCP 优先检索引导（英文，写入 `EXPLORER_PROMPT` 与 `EXECUTOR_PROMPT`）**：
   - 在 `EXPLORER_PROMPT` 的 `# How you work` 顶部加入明确工具选择层级：
     - 当本轮工具列表中挂载了代码图谱/结构检索类 MCP 工具（见 `## MCP servers` 与 `mcp__*` 声明）时，**优先使用它们定位符号定义、调用链、依赖与受影响文件**，不要盲目逐个 `read` 猜测文件路径；
     - 仅在已定位具体文件/行范围、或检查非索引文档/配置时再使用 `read`（单次按合理窗口读取，禁止对同一文件同一 offset 重复 `read`）；
     - 保留只读安全约束（仅调用只读 MCP 工具，不通过 MCP 写状态）。
   - 在 `EXECUTOR_PROMPT` 的 `# How you work` 补充同类精简条款：修改跨模块代码前，若已挂载代码检索 MCP 工具，优先用它确认调用方与影响面。

3. **提升 `## MCP servers` 权重（`src/chat/prompt.rs`）**：
   - `PromptParts::render_tail_for_subagent()` 将段落顺序调整为：
     `# Your Model` → `## MCP servers` → `AGENTS.md`（instructions）→ `## Skills`。
   - 原因：让 `## MCP servers`（含 CodeGraph / Codebase-Memory 等服务器使用说明）尽可能靠近提示词头部，减少被 `AGENTS.md` + `## Skills` 推挤到尾部弱注意区的问题（同时保持 `PromptParts::render_tail_with` 既有快照测试可平滑更新或独立方法隔离）。

### 7.2 MCP 冷启动丢工具修复与 Worktree `child_cwd` 对齐

1. **优先继承父回合已就绪快照 + 冷启动短等（`src/event/chat/mcp.rs` & `src/event/chat/subagent/context.rs`）**：
   - 在 `src/event/chat/mcp.rs` 新增：
     ```rust
     /// 尝试获取 MCP 快照；若预热刚发起且缓存为空，最多等待 `wait_budget`（如 1500ms）让冷启动 server 就绪。
     pub(crate) async fn snapshot_for_turn_with_wait(
         persistence: &Persistence,
         workspace_root: Option<&Path>,
         disabled_servers: &BTreeSet<String>,
         wait_budget: Duration,
     ) -> Arc<McpToolSnapshot>
     ```
   - 同时检查 `subagent/context.rs:265`：解析 MCP 快照时，若 `child_cwd` 已切入 linked worktree（与主仓 `workspace` 不同），先检查 `child_cwd` 的项目级 MCP 配置（若无则回退 `workspace`），确保在 worktree 内不丢失项目 MCP 配置，且在 `<environment_context>` 中清晰展示当前有效 `cwd`，方便子代理向 codegraph 等 MCP 正确传入 `projectPath`。
   - `spawn_agent` 的工具说明（`src/chat/tools/subagent.rs`）补充提醒：主 Agent 委派任务时应写明关键目录/worktree 路径，无需重复粘贴系统提示词（子代理已自带角色系统提示、项目 `AGENTS.md` 与已连接 MCP 工具）。

---

## 8. 需求五详细设计：重启/重开会话行为与严格静默恢复

### 8.1 全量重启/重开场景行为矩阵

| 实体 / 场景 | 改造前行为 | 改造后行为（严格静默） |
|---|---|---|
| 未完成的 `streaming` assistant 消息 | `recover_startup` 标 `interrupted`，不重跑 | 保持不变（标 `interrupted`，不自动续跑） |
| 未完成的 `pending`/`running` 工具调用 & 进程 & `!cmd` | `recover_startup` 标 `interrupted`，不重跑 | 保持不变 |
| 未完成的 `pending`/`running` subagent（已退出进程遗留） | `recover_running_subagents` **无锁全局**标 `cancelled`（会误杀其他存活进程！） | 经 `try_lock_session(&child_session_id)` 保护，仅将**无人持有锁的孤儿**子代理标 `cancelled`，存活进程不受影响，绝不自动重跑 |
| 历史残留未投递 `agent_subagent_report`（`report_delivered = 0`） | **`chat_load.rs:348` 加载会话时无条件调 `request_report_drain_if_idle`，导致重开应用/切历史会话自动注入报告并发起 LLM 请求！** | **彻底静默**：`load_chat_session_into_pane` 移除 `request_report_drain_if_idle`；历史未投递报告保留在 `agent_subagent` 卡片供用户查阅，绝不在重开或 `/resume` 时自动触发模型回合 |
| 当前进程内用户手动切换回仍在运行子代理的会话 | 后台子代理继续运行，完成后 `settle::finish_subagent_with_billing` 调 `drain_reports` 唤醒 | 保持实时唤醒（由活跃 `settle` 触发，不依赖 `chat_load.rs`） |
| `lx-tui` 重开终端窗格 | 仅自动拉起 `lxc --session <id>` 恢复会话查看界面 | 保持不变（加载界面后严格静默等待用户输入） |

### 8.2 关键代码变更（`src/db/service/chat_load.rs:344-365`）

```rust
// src/db/service/chat_load.rs
let recaps_changed = update::set_message_recaps(state, pane, &recaps);
let usage_cards_changed = update::set_message_usage_cards(state, pane, &usage_cards);
let hook_events_changed = update::set_hook_events(state, pane, &hook_events);
// 加载历史会话 / 重启恢复保持严格静默：不自动 drain 历史遗留的未投递子代理报告，
// 避免在用户未发指令时自动消耗 token 或在过期环境（如已删除 worktree）下误执行。
update::reconcile_process_records(state, pane, &processes)
    | changed
    | sandbox_rules_changed
    | title_changed
    | checkpoints_changed
    | switches_changed
    | perm_switches_changed
    | cwd_active_changed
    | cwd_switches_changed
    | mention_changed
    | missing_cwd_toast
    | recaps_changed
    | usage_cards_changed
    | hook_events_changed
    | entry_changed
```
同时在 `src/event/chat/subagent/settle.rs::drain_reports` 中增加轻量防误触发检查：若用户随后在该会话手动发起新回合，历史在重启前遗留的旧 `pending_reports`（对应子代理状态已是重启取消/上个进程终态且不再属于当前活跃批次）是否需要随用户新消息清掉？
- 为避免用户下次发普通消息结束轮次时被“昨天的失败报告”突然自动续一轮：在 `recover_running_subagents_for` / 会话重启恢复阶段（或 `load_chat_session_into_pane` 确认该会话无存活子代理句柄时），仅标记历史孤儿报告为已完结/不再触发自动 `drain_reports`（`report_json` 完整保留在 `agent_subagent` 表供 UI Agents 面板与历史卡片查阅，绝不丢数据）！
- 具体实现：在 `src/db/chat/subagent/recovery.rs` 增加 `dismiss_stale_pending_reports_for_sessions(guarded)`（仅对拿到 `try_lock_session` 锁的孤儿父会话，把重启前未投递的 `agent_subagent_report.delivered_at_ms` 标为已静默完结，保留 `report_json` 展示不变），这样无论是重开瞬间还是重开后用户发第一句话结束后，都不会被前一天的残留报告幽灵唤醒！

---

## 9. 风险、边界条件与验证计划

### 9.1 潜在风险与缓解
1. **模型中途切模型（Gemini ↔ GPT-5）工具名兼容**：
   - 缓解：`edit` 与 `apply_patch` 独立规范名，互不覆盖 schema；且 `edit` 执行器兼容历史 `{"patch": ...}` JSON，避免历史上下文里出现旧 `edit(patch)` 调用时模型模仿失败。
2. **`doom_loop` 误杀合法重复工具调用**：
   - 缓解：显式豁免空输入 `write_stdin` 轮询与 `wait_agent`；且采用“第 3 次软警告纠偏 → 第 5 次才硬熔断”两级策略，正常探索工作几乎不可能连续 5 次传一模一样的只读参数。
3. **跨进程 session 锁在多子代理恢复时的顺序**：
   - 缓解：统一以 `child_session_id` 锁为准判定子代理是否仍被存活进程持有（因为 `launch.rs:434` 精确持有 `child_session_id` 文件锁），避免只锁父会话漏掉独立存活的后台子会话。
4. **单文件 1000 行红线**：
   - 缓解：`edit/replace.rs`、`edit/diagnostics.rs`、`agent_loop/doom_loop.rs`、`db/chat/subagent/recovery.rs` 全部拆成职责单一的新子模块；`ui/.../tool/subagent.rs` 严控净减行至 ≤ 1000 行。

### 9.2 分层验证计划
1. **单元测试**：
   - UI 工具错误着色：单工具失败/中断、合并组部分失败/中断（含 `read`、`edit`/`file_diff`、`command`、`search`、`mcp`、`subagent`、`hybrid`、`plan`），逐格断言标题行色、`├─`/`└─`/`│` 连接符恒为 `chat_notice_connector()`、失败 item 正文标红/黄、成功兄弟项保持原色。
   - 编辑工具：`replace.rs`（Exact / Unicode / 行尾空白 / `replace_all` / CRLF 保留 / `StaleRead` / 多处命中 / 最近似片段报错）、`patch.rs`（`@@ -a,b +c,d @@` 各种变体 + 尾随函数上下文 + `\ No newline` + `---`/`+++`）、`locate.rs`（`line_hint` 安全消歧与越界拒绝）、`schema.rs` 模型族判定与 `cwd_switch` 路径提取。
   - Subagent & 恢复：跨进程锁保护 `recover_running_subagents_for`（模拟存活锁不被误杀、无锁孤儿被清理）、`chat_load` 加载含未投递报告的会话不产生 `DrainSubagentReports`、`drain_reports` 附带 `still_running` 清单、`wait_agent` `timeout_ms` 真实超时返回与单目标 `failed` 早唤醒、`doom_loop` 连续相同与小周期循环两级触发、`retry.rs` Gemini 429 可重试判定、`prompts.rs` 分层叠加与 `## MCP servers` 前置。
2. **静态与编译校验**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 影响范围定向 `cargo test` + 最终回归测试
3. **手动交互确认项**（由用户运行 `cargo run` 确认）：
   - 观察连续多个 `read`/`edit` 合并组中某一项报错时，标题不红、`├─`/`└─` 不变色、仅出错项红字；单工具出错时标题红字、`└─` 灰。
   - 观察主 Agent 派发多个子代理后可暂停等待、单子代理失败自动唤醒重试、重启应用不自动开跑。

---

## 10. Phase 7 增补设计：工具颜色冻结与全量 `├─`/`└─` 及 `◆` 系统事件卡展示重构

本节记录在初版验收后经 15 轮 `grill-me` 逐项确认的 UI 重构规范（Q1–Q15）：

### 10.1 全局配色不变量与「已完成工具禁止事后变色」（Q1 / Q2）
- **单卡标题行（`■ 动词 · 状态`）强制全段同源同色**：
  - `InputStreaming / Pending / Running` → 橙黄（`■` + `动词` + `· 状态` 全橙黄）；
  - `Completed` → 翡翠绿（`■` + `动词` 绿，常规指标如 `· 2 questions` / `· 1/3 completed` 保持暗灰 muted）；
  - `Failed` → 红色（`■` + `动词` + `· 状态` 全红）；
  - `Interrupted` → 黄色（`■` + `动词` + `· 状态` 全黄）；
  - `Cancelled` → 暗灰 muted（`■` + `动词` + `· cancelled` 全暗灰，区别于成功绿与中断黄）。
- **全局零例外冻结规则**：所有工具卡片（单卡标题与合并组条目）的颜色**严格且仅由本次 `call.status` 决定**；工具调用一旦结算完成，禁止随事后子代理状态（`spawn_agent`、`hybrid_agent`）或后台进程生命周期（`exec_command`、`write_stdin`）回写变色。`group::effective_status(call)` 收敛为直接返回 `call.status`。

### 10.2 合并组树体骨架：智能 `│` 分隔（Q3）
- 合并组头恒不染红/黄（仅存在运行中调用时呼吸橙黄，否则恒绿）；全部 `├─` / `└─` / `│` 连接符恒为 `style::chat_notice_connector()`。
- **智能分隔**：组内非末尾调用若树体只占 1 个物理行（如单行 `read`、`mcp`、`spawn_agent`、`close_agent`），其后**不插入**空 `  │` 分隔行；若占 ≥ 2 个物理行（带输出预览、命中行、diff、或展开正文），其后保留 1 行中性 `  │` 呼吸分隔。

### 10.3 全量 11 组工具 `├─` / `└─` 统一文法（Q4–Q14）
| 工具 | 单个状态 | 合并状态 |
|---|---|---|
| `read` | `■ Read` + `└─ path:start-end (N lines)` / `(folder, N items)` / `(image)`；失败 `■ Read · failed` + `└─ path — error` | `■ Read · N calls [· M failed]`，每条同单卡一行紧排，失败项正文标红 |
| `search` | `■ Search` + `├─ "pat" in path (N matches)` + `└─` 2 行压暗命中预览；0 命中/失败单行 | `■ Search · N calls · K matches`，带预览项用二级 `│  └─` 且后留 `│` |
| `edit` / `apply_patch` / `write` | 单文件 `■ Edit` + `├─ path (+a -r)` + `└─` 3 行 diff；多文件每文件一级节点 + 二级 `└─` diff（文件间留 `│`）；失败 `└─ path — error` | `■ Edit · N calls · +A -R`，每文件一级节点 + 二级 diff，失败项单行标红 |
| `exec_command` & `write_stdin` | `■ Run command` + `├─ $ cmd (exit N, dur)` / `(running)` + `└─` 首 3 尾 2 预览（后台运行中 `└─ open task panel · live output`）；`Send input` 增加 `├─ stdin: ...`；失败 `└─ $ cmd — error` | `■ Run command · N calls`，同文法二级输出 + 智能 `│` |
| `mcp` | `■ MCP` + `└─ server / tool (dur, N images)`；失败 `└─ server / tool — error`；点击展开显示 `args:` 与压暗结果 | `■ MCP · N calls`，默认全单行紧排，支持单条独立点击展开 |
| `web_search` | `■ Web search` + `├─ "query" (provider, dur)` + `└─` 3 行压暗结果预览（独立折叠）；失败 `└─ "query" — error` | `■ Web search · N calls`，同文法二级结果 + 智能 `│` |
| `spawn_agent` | `■ Spawn agent` + `└─ Nickname [role] — title (model#effort[, forked])`（去供应商前缀、无 `effort:` 前缀、兼容旧 `model (effort)` 并从 `SubagentRun` 回填真实模型；零事后状态词、颜色锁定绿；点击跳 Agents 面板，有报告可展开） | `■ Spawn agent · N calls`，单行紧排 |
| `wait_agent` / `list_agents` | 移除行内彩色 `■`，统一 `Nickname [role] — title (status)`；`wait_agent` 有 `timeout_ms` 如实展示时长（如 `8s`） | `wait_agent` 不合并；`list_agents` 快照合并 `■ List agents · N updates` |
| 子代理控制 5 工具 | `close`/`interrupt`/`resume`/`cancel` 单行 + `(was running[, N paused])`；`send_input` 增加一行压暗 `"instruction"` 预览，点击可展开完整压暗 Markdown 正文 | 同单卡文法，单行紧排 / `send_input` 多行留 `│` |
| `hybrid_agent` & `external` | 镜像内置 subagent，外部实例前置 `[provider] title (model)`（`send` 支持点击展开完整指令正文）；`external` 同色标题 + 3 行压暗预览 | 同上（`wait`/`external` 不合并，`list` 快照合并） |
| `update_plan` / `ask` / `change_directory` / `curr_time` / 兜底 | `Plan`/`Ask` 保留结构；`Change directory` 改为 `from → to`（路径浅黄、`→` 使用 `style::accent()` 青色独立强调）+ 可选 `reason:` / `(already in directory)`；`Current time` 展示 UTC 时间戳；兜底展示路径/单行参数或 `— error` | `Plan` 快照合并；`Current time` / 兜底单行紧排 |

### 10.4 `◆` 系统事件全家族统一（Q15）
- 标题统一 `◆ 事件名 · HH:MM`（完成青色 `accent` / 运行整行橙黄 / 单卡失败红 / 单卡阻塞中断黄 / 合并组头恒青色）。
- `◆ Usage · HH:MM`：去掉标题内重复白字费用；`├─` 核心摘要 + `└─` 5 行可折叠明细表。
- `◆ Model switched · HH:MM` / `◆ Permission switched · HH:MM` / `◆ Working directory · HH:MM`：去重合并为单行 `A → B`（两端 `muted()`、`→` 统一用 `style::accent()` 青色独立强调；Model 括号附 `(sources)`）+ `└─` 可折叠 `<system-update>`。
- `◆ Context compacted · HH:MM` / `◆ Report · HH:MM` / `◆ Recap · HH:MM`：时间挪至标题，运行中 `◇ Compacting context... · 3s` / `◇ Generating recap... · 3s` 均整行橙黄并支持窄屏折行。
- `◆ Hooks`（单个 & 合并）：单卡 `◆ Hook <status> · <Event> · <dur>` + `├─ <target> (<source>, <type>)` + `└─ <output>`；合并组头恒青色 `◆ Hooks · N calls · total_dur [· M blocked/failed]`，仅异常条目正文标红/黄、连接符中性，应用智能 `│` 分隔。
- `◆ Rewind` / `◆ Failed` / `◆ Interrupted`：保持极简一致。

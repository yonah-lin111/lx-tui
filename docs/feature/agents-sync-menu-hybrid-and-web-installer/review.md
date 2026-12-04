# Code Review 报告 — `agents-sync-menu-hybrid-and-web-installer` (`review.md`)

- **评审范围**：`git diff dev...HEAD`（涵盖左侧 Agents 同步与右键菜单精简、Hybrid 多 Agent 统一 ACP 与模型探测、退出/重开状态收口与 15m 空闲自动关闭、Web Settings `Agents` Tab 与跨平台安装引擎）
- **评审方式**：3 路并行只读 `explore` 子代理分域全量审查 + 代码规范与文档对齐核查
- **优先级说明**：按 `P0`（阻塞/崩溃/数据损坏）→ `P1`（高优先级：硬性规范违背/进程泄漏/状态污染）→ `P2`（中优先级：边界缺陷/竞态/超时与解析问题）→ `P3`（低优先级：体验打磨/日志清洗/注释测试与文档漂移）排序。

---

## P0（阻塞 / 崩溃 / 数据损坏）

无 P0 级问题。

---

## P1（高优先级）

### [P1-1] `src/ui/style.rs` 行数达到 1003 行，超过生产代码单文件 1000 行硬上限
- **位置**：`src/ui/style.rs:1-1003`（新增 `agent_name_synced` / `agent_name_exited_synced` 位于 `91-105` 行）
- **错误原因**：`dev` 基线为 992 行，本次净增 11 行后突破 `AGENTS.md` 单文件 1000 行红线。
- **修复计划**：参照已有 `src/ui/style/lx.rs` 与 `src/ui/style/todo.rs`，将侧栏/工作区/Agent/Prompt 与面板等样式按职责拆出子模块并在 `src/ui/style.rs` 重导出，使单文件回归 500 行左右。
- **状态**：已修复

### [P1-2] `SettingsService::shutdown` 未终止运行中的 Agent 安装/更新后台任务及隔离进程组
- **位置**：`src/settings/service.rs:541-543`、`src/settings/agents/jobs.rs:240-242`、`src/event/cleanup.rs:379-382`
- **错误原因**：`SettingsService::shutdown()` 仅置位停止 accept loop，未通知 `AgentJobManager` 取消并强杀活跃安装进程组；游离 `tokio::spawn` 任务的 `kill_on_drop` 只杀直接子进程，不会调用 `force_kill_process_group`，导致 `curl`/`tar`/`npm` 后代进程在退出 `lx` 后残留。
- **修复计划**：在 `AgentJobManager` 增加 `shutdown_all()` 取消全部活跃任务并清理进程组，在 `SettingsService::shutdown()` 中调用。
- **状态**：已修复

### [P1-3] `AgentJobManager` 使用 `BufReader::lines()` 读取日志，遇到非 UTF-8 字节会提前退出并关闭管道
- **位置**：`src/settings/agents/jobs.rs:337-358`
- **错误原因**：`Lines::next_line()` 遇到非法 UTF-8（如 Windows 本地化 `cmd`/`powershell`/`npm` 报错）返回 `Err(InvalidData)`，`while let Ok(Some(line))` 立即退出循环并 drop 读端，既丢日志又可能引发子进程 `EPIPE` 异常中止。
- **修复计划**：改用 `BufReader::read_until(b'\n', &mut buf)` + `String::from_utf8_lossy` 循环解码。
- **状态**：已修复

### [P1-4] `infer_install_source` 在 Windows 反斜杠路径及 `pnpm`/`yarn`/`bun`/`nodejs` `.cmd` shim、Homebrew Cask 场景误判
- **位置**：`src/platform/agent_install.rs:95-124`
- **错误原因**：硬编码 Unix `/` 分隔符在 Windows 反斜杠路径下失效；Windows `npm -g` 的 `.cmd` shim 位于 `nodejs/` 等非 `node_modules` 路径会被误判为 `Native` 而尝试执行 `<binary> update`；未覆盖 `pnpm`/`yarn`/`bun` 及 `/caskroom/`。
- **修复计划**：匹配前归一化 `\` → `/`，补充 `pnpm`/`yarn`/`bun`/Windows `nodejs` `.cmd` shim 与 `/caskroom/` 识别逻辑并补充跨路径单测。
- **状态**：已修复

### [P1-5] `cancelAgentJob` 命中已终态任务时导致卡片状态不刷新且丢失终态 Toast
- **位置**：`assets/settings_agents.js:175-189, 201-256`、`src/settings/agents/jobs.rs:161-171`
- **错误原因**：若后端任务在收到 `cancel` 请求前一刻已结束，`cancel_job` 直接返回终态 Job；前端覆写 `agentsJobsById[id]` 后，下一次 1s 轮询发现无 `running` Job 直接停表返回，不再刷新 `agentsState.agents` 也不弹终态 Toast。
- **修复计划**：`cancelAgentJob` 收到 `data.job.status !== 'running'` 时按 `agentsToastedJobIds` 去重弹终态 Toast、调用 `ensureAgentJobsPolling()` 并刷新 `loadAgents(false)`。
- **状态**：已修复

### [P1-6] 离开 `Agents` Tab 或 `Settings` 视图时未停止 `agentsPollTimer` 后台轮询
- **位置**：`assets/settings_agents.js:201-211`、`assets/settings.js:69-118`、`assets/web.js:633-704`
- **错误原因**：`agentsPollTimer` 仅在全部 Job 终态后停止；用户切往其他 Tab 或 `Home`/`Usage`/`Todo` 视图后仍每秒持续轮询（而切回 `Agents` Tab 时 `loadAgents(false)` 本身就会重新拉起轮询）。
- **修复计划**：暴露 `stopAgentsPolling()`，在 `showTab(name)`（`name !== 'agents'`）与 `showView(view)`（`view !== 'settings'`）中停止定时器。
- **状态**：已修复

### [P1-7] `refresh_external_catalog` 未清理旧模型探测缓存，热刷新后可能残留陈旧模型与默认配置
- **位置**：`src/event/chat/hybrid/mod.rs:405-422, 660-669`
- **错误原因**：`refresh_external_catalog` 仅重置 `catalog_probe_started = false`，未清理 `probed_models`/`probed_variants`/`detected_defaults`；`handle_catalog_probed` 仅在新结果非空时插入，不会清理卸载或清空后的旧缓存。
- **修复计划**：在 `refresh_external_catalog` 中清理旧探测缓存，在 `handle_catalog_probed` 中对空/无默认结果移除对应 provider 旧条目。
- **状态**：已修复

### [P1-8] `record_live_model_options` 会把单次显式 `spawn(..., model=...)` 的模型误写入全局默认模型
- **位置**：`src/event/chat/hybrid/mod.rs:629-657`、`src/event/chat/hybrid/spawn_resume.rs:179-188, 280-284`
- **错误原因**：`prepare_new_acp_session` 执行 `session_set_model` 后把 `model_config.current` 改成单次委派的模型，`handle_spawn_ready` 调用 `record_live_model_options` 会将该单次模型写入 `streams.hybrid.detected_defaults`，污染全局目录默认值。
- **修复计划**：仅在未显式覆盖 `model`（或保留 `session/new` 初始 `default_model`）时写入 `detected_defaults`。
- **状态**：已修复

### [P1-9] `handle_load_external_agents` 运行前，`known_external_lines` / `lifecycle::list` / `wait` 会透传无活进程的陈旧 DB `idle` / `running`
- **位置**：`src/event/chat/hybrid/snapshot.rs:125-150`、`src/event/chat/hybrid/lifecycle.rs:375-390`、`src/event/chat/hybrid/wait.rs:284-315, 377-418`
- **错误原因**：重启恢复 `recover_stale_external_runs` 延迟在 `handle_load_external_agents` 执行，而 `known_external_lines` / `list` / `wait` 读取不在内存的 DB 行时直接透传原 `status`，会导致主模型误判为活跃 `idle` 并错误调用 `send` 而非 `resume`。
- **修复计划**：对不在 `runs`/`pending_spawns`/`pending_resumes` 中的 DB 回退记录，统一将 `"running"` 归并为 `"interrupted"`、`"idle"` 归并为 `"completed"`（同步更新相关测试）。
- **状态**：已修复

---

## P2（中优先级）

### [P2-1] `state.agent_row_click` 未在右键、非条目左键、工作区切换、滚轮滚动及窗格清理时复位
- **位置**：`src/event/mouse/press.rs`、`src/event/mouse/press/right_click.rs`、`src/app/update/workspace.rs`、`src/app/update/workspace_list.rs`
- **错误原因**：左键点击条目 A 后 400ms 内若经过右键、空白区/其他区左键、工作区往返切换或滚轮滚动再点回条目 A，仍会误判为双击并同步 Prompt。
- **修复计划**：在上述全部交互路径清零 `state.agent_row_click = None`。
- **状态**：已修复

### [P2-2] `probe_acp_session_models` 将 `client.shutdown()` 纳入 18s 超时预算，且 `AcpClient::spawn` 缺少 Windows 无窗口管道配置
- **位置**：`src/chat/hybrid/probe/external.rs:297-330`、`src/chat/hybrid/acp/client.rs:141-148`
- **错误原因**：`shutdown` 最长可耗时 ~4.8s，导致 14–17s 内刚拿到的真实模型列表在关闭阶段超时被整包丢弃；Windows 下缺少 `configure_background_pipe_command` 可能闪烁控制台窗口。
- **修复计划**：仅对 `spawn + session_new_with_config` 施加 18s 超时，拿到结果后异步/独立清理 `shutdown`；在 `AcpClient::spawn` 补充 `configure_background_pipe_command`。
- **状态**：已修复

### [P2-3] `parse_claude_settings_models` 未配置 `"model"` 时默认返回 `Some("default")`，遮蔽 ACP 实测默认模型
- **位置**：`src/chat/hybrid/probe/external.rs:117-122`、`src/chat/hybrid/probe.rs:547-549`
- **错误原因**：`detect_provider_default_model` 提前返回 `Some("default")`，导致 `probe_provider_models_async` 中 `if detected_default_model.is_none()` 恒为假，无法采纳 `claude-agent-acp` 返回的真实 `live_current`。
- **修复计划**：未显式配置时返回 `None`，在异步探测后再按 `live_current` → `"default"` 顺序回退。
- **状态**：已修复

### [P2-4] 多窗格共享同一会话时，`reap_idle_external_agents` 等仅刷新 `parent_pane` 的外部视图与卡片
- **位置**：`src/event/chat/hybrid/stream.rs:668-669`
- **错误原因**：同一 `session_id` 在多窗格打开时，其余窗格中的 `external_agents` 列表、`@` 活跃项与工具卡片保留旧 `Idle` 状态。
- **修复计划**：新增按 `session_id` 广播更新全部匹配窗格的辅助函数并用于空闲回收（及终态同步）。
- **状态**：已修复

### [P2-5] `shutdown_all_for_exit` 对 `Running` 实例未封口末尾 `Thought` 也未保存 `current_turn_text` 到 `last_report`
- **位置**：`src/event/chat/hybrid/mod.rs:557-590`
- **错误原因**：流式输出中途退出时，尾部 `Thought` 缺失 `ended_at_ms` 且已输出的部分文本丢失，DB 仍残留旧轮次 `last_report`。
- **修复计划**：在退出落库前对 `Running` 句柄调用 `close_trailing_thought` 并在 `current_turn_text` 非空时截断写入 `last_report`。
- **状态**：已修复

### [P2-6] `should_fallback_legacy_set_model` 漏匹配 `"not supported"` 错误文案
- **位置**：`src/chat/hybrid/acp/client.rs:585-593`
- **错误原因**：仅检查了 `"unsupported"`，遇到 `"configId 'model' is not supported"` 时不会回退 `session/set_model`。
- **修复计划**：补充 `lower.contains("not supported")` 判定及单测。
- **状态**：已修复

### [P2-7] 缺 ACP 适配器时确认 `@Codex`/`@Claude Code` 提示与 `resolve_provider_launch` 仍报 CLI 缺失
- **位置**：`src/ui/text/hybrid.rs:14-16`、`src/app/state/lx/panels.rs`、`src/app/update/pane.rs`、`src/app/update/pane/popups.rs`、`src/event/chat/hybrid/lifecycle.rs:510-529`
- **错误原因**：当 `cli_installed == true` 但缺少适配器（`requires_adapter == true && !installed`）时，确认弹窗和工具报错仍误导用户“CLI not found in PATH”。
- **修复计划**：按 `entry.cli_installed && entry.requires_adapter` 分支给出缺失 ACP 适配器英文引导（指向 `Settings -> Agents`）。
- **状态**：已修复

### [P2-8] 任务成功后 `invalidate_target` 删除缓存条目，造成刚更新完的组件丢失 `Up to date` / `Latest v...` 徽标
- **位置**：`src/settings/agents/jobs.rs:381-386`、`src/settings/agents/remote.rs:37-40`
- **错误原因**：直接 `entries.remove(&target)` 导致 `latest_version` 变 `None`、`remote_status` 变 `idle`，且因已自动检查过不再重查。
- **修复计划**：`invalidate_target` 仅置 `checked_at = None` 保留 `entries`，使组件以最新本地版本立即重算 `update_available`（呈现 `Up to date`）。
- **状态**：已修复

### [P2-9] 前端 `check-updates` 与任务完成轮询存在覆盖竞态，`startAgentAction` 缺防重入，且 `start_job` 互斥检查晚于 3s 探测
- **位置**：`assets/settings_agents.js:83-161`、`src/settings/agents/jobs.rs:174-227`
- **错误原因**：慢速 `check-updates` 返回可能覆盖刚完成的安装态；快速双击按钮在 3s 探测期间会触发二次请求误弹 `409 Conflict`。
- **修复计划**：前端加入请求序号 `agentsRenderSeq` 防过期覆盖、引入 `agentsPendingTargets` 禁用在途按钮；后端 `start_job` 入口先查 `running_by_target` 快速返回 `409`。
- **状态**：已修复

### [P2-10] `buildAgentJobPanel` 在 DOM 挂载前设置 `scrollTop`，实时日志无法自动滚动到底部
- **位置**：`assets/settings_agents.js:274-281, 439-446`
- **错误原因**：未挂载节点的 `scrollHeight` 为 `0`，且每秒重建卡片会重置滚动位置回顶部。
- **修复计划**：在 `renderAgentsCards()` 将卡片全部挂载到 `#agents-list` 后统一置底 `.agent-job-log`。
- **状态**：已修复

### [P2-11] SemVer 预发布段字典序比较、`extract_semver` 标点/build 元数据边界，以及异步线程同步 FS/PATH 扫描
- **位置**：`src/settings/agents/detect.rs:66, 271-342`、`src/settings/agents/jobs.rs:191`
- **错误原因**：`"alpha.2" > "alpha.10"` 字典序错误；未剥离 `+build` 与引号/句号等包裹字符；Tokio worker 线程直接调用 `canonicalize` 与 `PATH` 扫描。
- **修复计划**：按 SemVer 2.0 逐段比较数字/文本 prerelease 标识符、剥离 `+build` 与包裹标点；将 `infer_install_source` 与 `check_required_bins` 移入 `spawn_blocking`。
- **状态**：已修复

### [P2-12] `service/agents.rs` 使用 `trim_*_matches` 裁剪路由，及 `remote.rs` 离线全败缓存与 `reqwest::Client` 重复构建
- **位置**：`src/settings/service/agents.rs:65-80`、`src/settings/agents/remote.rs:42-46, 101-106, 172-203`
- **错误原因**：`trim_start_matches`/`trim_end_matches` 会误剥重复路径段；离线全失败仍写 `checked_at` 造成 60s 错误缓存；每次查询新建 `reqwest::Client`。
- **修复计划**：改为 `strip_prefix`/`strip_suffix`；仅在至少一个远端目标成功时刷新 `checked_at`；以 `OnceLock<Result<Client, ...>>` 复用客户端。
- **状态**：已修复

---

## P3（低优先级）

### [P3-1] 已存活 `Idle` 实例调用 `resume` 未刷新 `idle_since`；`build_enriched_catalog` 在 `catalog_override` 模式下仍读宿主机配置
- **位置**：`src/event/chat/hybrid/spawn_resume.rs:390-404`、`src/event/chat/hybrid/mod.rs:712-737`
- **错误原因**：幂等 `resume` 未刷新 `idle_since` 可能临近 15m 边界被回收；测试中 `catalog_override` 可能受宿主机 `~/.claude`/`~/.codex` 影响。
- **修复计划**：`resume` 命中已存活 `Idle` 句柄时刷新 `idle_since = Some(Instant::now())`；`build_enriched_catalog` 在 `catalog_override.is_some()` 时跳过宿主机磁盘探测。
- **状态**：已修复

### [P3-2] `strip_ansi_line` 未处理 OSC 序列与 `\r` 回车覆写
- **位置**：`src/settings/agents/jobs.rs:494-516`
- **错误原因**：遇到 `\x1b]...BEL/ST` 超链接/标题控制码会残留碎片；`\r` 进度条直接丢弃导致多帧拼接。
- **修复计划**：补充 OSC 序列跳过与 `\r` 仅保留最后一段覆写文本。
- **状态**：已修复

### [P3-3] 前端 Toast 使用原始 `targetId` 且刷新远端版本时替换状态文案
- **位置**：`assets/settings_agents.js:43, 235-243`
- **错误原因**：Toast 直接拼接 `codex-acp` 而非翻译后的组件名；刷新远端版本时把已有状态改写成 `Checking updates…`。
- **修复计划**：通过辅助函数映射翻译后的组件名；已有远端检查时间时不把按钮/状态文本清空重写，仅展示轻量 spinner/disabled。
- **状态**：已修复

### [P3-4] 清理过期注释并补全左侧 Agents 单元测试覆盖
- **位置**：`src/ui/left_panel/agents.rs:1`、`src/ui/text/workspace.rs:356`、`src/ui/left_panel/tests/pair_sync.rs:63-95`、`src/event/tests/agent_menu.rs:1437-1525`
- **错误原因**：两处注释仍描述已删除的 `[⇄]` 按钮与 `打开工作区`；`pair_sync.rs` 缺少非悬停 `exited + Synced` 断言，`agent_menu.rs` 缺少未绑定双击与跨条目快速点击的端到端鼠标测试。
- **修复计划**：同步更新注释并补充对应单元测试。
- **状态**：已修复

### [P3-5] 文档与资产清单同步
- **位置**：`docs/feature/agents-sync-menu-hybrid-and-web-installer/{design.md, task.md}`、`docs/standards/html-assets.md`
- **错误原因**：文档尚未同步后续增量改动（100% 纵向卡片 + ACP 类型说明、Claude/Codex 模型探测、单次终态 Toast、退出落库/陈旧 `idle` 恢复/15m 空闲自动关闭、实际路径 `src/ui/mention.rs` 与 `src/event/inventory.rs`），`html-assets.md` 未登记 `settings_agents.js`。
- **修复计划**：立即同步更新 `design.md`、`task.md` 与 `docs/standards/html-assets.md`。
- **状态**：已完成

# 左侧 Agents 同步与右键菜单精简、Hybrid 多 Agent 接入与 Web Agents 安装管理 — 执行任务清单 (`task.md`)

- **状态**：已完成并合并至 `dev`（Phase 1 ～ Phase 6 全部代码、测试、Code Review 修复与文档均已收口）
- **设计依据**：[`design.md`](design.md) · [`review.md`](review.md)

---

## 0. 开工门禁与硬性规范

- [x] **0.1 审核门禁**：等待用户审核并确认 `design.md` 与 `task.md`，未确认前不得修改任何代码文件。
- [x] **0.2 项目规范红线**：
  - **单文件行数**：生产代码单文件上限 **1000 行**，超限必须按职责拆分并控制在 500 行左右；单元测试镜像被测子模块目录（`<module>/<submodule>/tests.rs`），严禁堆积超大单体测试。
  - **错误处理与日志**：生产代码禁止 `unwrap()` / `expect()`；统一 `Result` + `?` 传播；日志用 `tracing`，禁止 `println!` / `eprintln!`。
  - **语言规范**：TUI 用户可见文案、模型提示词/工具描述/错误消息**一律英文**；Web 控制台默认英文并支持 EN / 简体中文切换（`assets/i18n_dict.js`）；中文仅用于代码注释与内部日志。
  - **边界纪律**：保持 `app/`（纯状态与更新，无 IO）与 `ui/`（纯渲染，不改状态、无 IO）清晰边界；OS 专属代码只在 `src/platform/` 按 `#[cfg(...)]` 门控。
  - **Web 资产规范**：遵循 `docs/standards/html-assets.md`，零外部请求、零构建步骤、零 Tailwind、零 `innerHTML` XSS 面、脚本按序共享全局作用域、同步更新 `src/settings/service/page.rs` 与 `tests/web_assets/main.rs`。
  - **Git 安全**：未经用户明确授权，绝不执行任何修改 Git 状态的命令。

---

## Phase 1：左侧 Agents 移除 `[⇄]`、同步名称变紫、双击同步与右键菜单精简

> **目标**：完成需求 1（修正后全部要求），同步更新受影响的左侧栏、菜单、鼠标与 tooltip 单元测试。

- [x] **1.1 新增同步态 Agent 名称样式 Token（`src/ui/style.rs`）**
  - 新增 `agent_name_synced()`（`Color::Magenta` + `BOLD` - `DIM`）与 `agent_name_exited_synced()`（`Color::Indexed(139)` - `BOLD` - `DIM`）。
  - 保留 `agent_prompt_synced()` 与 `agent_prompt_bound_on_border()` 供右侧 Prompt 栏 `[⇄]` 继续使用。
- [x] **1.2 更新左侧 Agents 条目渲染与几何（`src/ui/left_panel/agents.rs`、`src/ui/left_panel/mod.rs`、`src/ui/mod.rs`）**
  - `agent_list_items`：
    - 第 1 行按 `(item.pair_state == Some(AgentPromptPairState::Synced), item.exited)` 四象限计算 `name_style`，使用 `highlight.patch(...)` 保证 hover 时保留紫色前景色。
    - 第 2 行删除 `[⇄]` 图标分支，统一使用整行可用宽度截断标题。
  - 删除 `agent_sync_rects` 与 `agent_sync_at` 及其模块重导出。
  - 清理左侧 `TooltipTarget::AgentPromptSync`（`src/ui/tooltip.rs`、`src/ui/text/tooltip.rs` 及 `TooltipTarget` 定义处），确认右侧 `PromptAgentSync` 不受影响。
- [x] **1.3 实现左侧 Agents 条目双击快速打开绑定内容（`src/app/state.rs`、`src/app/update/agent_title.rs`、`src/event/mouse/hit.rs`）**
  - `AppState` 新增 `pub agent_row_click: Option<((usize, PaneId), Instant)>`。
  - `src/app/update/agent_title.rs` 新增 `AGENT_ITEM_DOUBLE_CLICK_WINDOW`（400ms）与 `agent_item_double_click(state, pane, now) -> bool`。
  - `src/event/mouse/hit.rs`（`handle_sidebar_press`）：移除 `ui::agent_sync_at` 分支；命中 Agents 条目时先执行 `activate_agent_item`，若判定构成双击则调用 `sync_agent_target_with_prompt`，已绑定时立即打开并同步右侧 Prompt，未绑定时无额外副作用。
- [x] **1.4 精简 Agents 条目右键菜单与清理冗余命令（`src/app/update/menu/agent.rs`、`src/app/overlay/mod.rs`、`src/ui/overlay/menu.rs`、`src/ui/text/workspace.rs`）**
  - `open_agent_menu` 按新顺序与互斥规则组装菜单：
    1. `SyncBoundPrompt`（`prompt_target.is_some()` 时置顶第 1 项）
    2. `EditAgentTitle`
    3. `RemoveAgentTitle`（`agent_title_override.is_some()` 时）
    4. Session 互斥单行：`has_session` → `UnbindAgentSession`；否则 `!exited` → `BindAgentSession`
    5. Worktree 互斥单行：`has_worktree` → `UnbindAgentWorktree`；否则 `ws.git.is_some()` → `BindAgentWorktree`
    6. `RestartAgent`（`!exited` 时）
    7. `CloseAgent`
  - 从条目菜单移除 `NewAgent`（保留 `open_agents_blank_menu` 中的 `NewAgent`）。
  - 核查并清理不再被任何入口引用的 `MenuCommand::OpenAgentWorktree` 与 `MenuCommand::CopyAgentWorktreePath` 及其 UI 文案、分支与死函数。
- [x] **1.5 Phase 1 单元测试更新与新增**
  - 更新 `src/ui/left_panel/tests/pair_sync.rs`、`agent_worktrees.rs`：断言第 2 行不再绘制 `[⇄]` 且标题占满整行；断言 `Synced` 态活跃名称为亮紫、`exited` 为灰紫（`Color::Indexed(139)`）、非 `Synced` 维持原色、hover 不覆盖紫色前景。
  - 更新 `src/app/update/menu/tests.rs`、`bind_session/tests.rs`、`agent_worktree/tests.rs`：断言精简后菜单项顺序、`SyncBoundPrompt` 置顶、Session/Worktree 互斥单行，且不再包含 `NewAgent`/`OpenAgentWorktree`/`CopyAgentWorktreePath`。
  - 在 `src/event/mouse/` 或 `src/app/update/agent_title/tests.rs` 新增双击测试：400ms 内双击已绑定条目打开 Prompt、超窗不触发、双击未绑定条目仅聚焦、跨条目快速点击不误判。
  - 局部验证：`cargo test left_panel`、`cargo test menu`、`cargo test agent_title`、`cargo test tooltip`。

---

## Phase 2：Hybrid 接入 `codex`、`claude`、`agy`（统一 ACP 协议与模型探测）

> **目标**：完成需求 2，覆盖左侧栏全部 4 个外部 Agent，增强 ACP 协议兼容性与模型探测，保证新版本绝不阻塞委派。

- [x] **2.1 扩展 `ExternalAgentSpec` 与目录探测（`src/chat/hybrid/adapters.rs`）**
  - 为 `ExternalAgentSpec` 增加 `acp_launch_names: &'static [&'static str]` 与 `adapter_package: Option<&'static str>`。
  - 在 `EXTERNAL_AGENT_SPECS` 注册 `opencode`、`codex`（`codex-acp`）、`claude`（`claude-agent-acp`）、`agy`（`agy acp`）4 项规格。
  - `ExternalAgentCatalogEntry` 增加 `cli_installed: bool` 与 `requires_adapter: bool`；`discover_catalog_with` 分别探测 `acp_launch_names` 与 `launch_names(spec.detect_kind)`（不回退 `npx`）。
- [x] **2.2 ACP 协议兼容增强（`src/chat/hybrid/acp/{protocol.rs, client.rs}`）**
  - `parse_initialize_result` 同时兼容 `loadSession`/`load_session` 与 `sessionCapabilities`/`session_capabilities`。
  - `protocol.rs` 新增 `session_set_model_legacy_params(session_id, model_id)`。
  - `AcpClient::session_set_model` 先尝试 `session/set_config_option`，若服务端返回 method-not-found / unsupported 错误则自动回退 `session/set_model`，保证 `agy acp` / `codex-acp` / `claude-agent-acp` 切模型可用。
  - `src/event/chat/hybrid/spawn_resume.rs` 的 `resume` 路径校验 `client.capabilities().load_session`，并在 `handle_spawn_ready` 收到 `model_config.options` 时自动回填到 `streams.hybrid.probed_models` 并广播更新目录。
- [x] **2.3 扩展多 Provider 轻量模型探测与目录热刷新（`src/chat/hybrid/probe.rs`、`src/event/chat/hybrid/mod.rs`）**
  - `probe.rs`：
    - 新增 `agy` 模型探测：执行 `<agy> models`（5s 超时），解析 `model_id\tdisplay_name` 表格行。
    - 新增 `codex` 默认模型只读探测：解析 `$CODEX_HOME/config.toml` 或 `~/.codex/config.toml` 的 `model` 与 `model_reasoning_effort`。
    - 新增 `claude` 默认模型只读探测：解析 `$CLAUDE_CONFIG_DIR/settings.json` 或 `~/.claude/settings.json` 的 `model`。
  - `src/event/chat/hybrid/mod.rs` 新增 `refresh_external_catalog(state, streams, sender)`，支持安装/更新后无需重启即热刷新目录并重跑探测。
- [x] **2.4 更新 Hybrid `@` 面板引导与工具 Schema（`src/ui/text/hybrid.rs`、`src/ui/mention.rs`、`src/chat/hybrid/schema.rs`、`src/event/chat/hybrid/lifecycle.rs`）**
  - `src/ui/text/hybrid.rs` 新增 `EXTERNAL_MENTION_ADAPTER_MISSING` 与 `EXTERNAL_MENTION_NOT_INSTALLED` 英文常量。
  - `src/ui/mention.rs` 对 `!entry.installed` 条目按 `entry.requires_adapter` 区分展示缺适配器引导或未安装引导。
  - `schema.rs`（`enrich_hybrid_tool_decl`）对 4 个外部 Agent 准确列出就绪与缺适配器状态；确认全链路无任何按版本阻塞委派的逻辑。
- [x] **2.6 Claude / Codex 本地与后台 ACP 模型探测（`src/chat/hybrid/probe/external.rs`）**
  - 新增 0ms 本地同步兜底解析（`~/.claude/settings.json` `model`/`env.ANTHROPIC_*_MODEL`/`modelSettings` + 默认别名与 effort variants、`~/.codex/config.toml` + `model_catalog_json`）与后台 18s 超时 `probe_acp_session_models` 实时探测。
- [x] **2.7 退出 DB 终态持久化、陈旧 `idle` 恢复与 15 分钟空闲自动关闭（`src/db/chat/hybrid.rs`、`src/event/chat/hybrid/{mod.rs, stream.rs, lifecycle.rs, spawn_resume.rs}`、`src/event/{cleanup.rs, mod.rs, standalone.rs}`）**
  - `shutdown_all_for_exit` 落库 `idle -> completed` / `running -> interrupted`；
  - `recover_stale_external_runs` 与 `handle_load_external_agents` 同时收口无活进程的遗留 `idle` → `completed` 并冻结 `completed_at_ms`；
  - 新增 `EXTERNAL_IDLE_TTL`（15m）、`next_idle_reap_deadline` 与 `reap_idle_external_agents` 接入双事件循环，自动回收超时 `idle` 进程并支持后续 `resume`。
- [x] **2.5 Phase 2 单元测试**
  - `src/chat/hybrid/acp/tests.rs`（或子测试）：
    - 测试 `EXTERNAL_AGENT_SPECS` 包含全部 4 个 provider 及各自 `acp_launch_names` / `acp_args`；
    - 测试 `discover_catalog_with` 区分 `cli_installed` 与 `installed`（如装了 `codex` 未装 `codex-acp`）；
    - 测试 `session_set_model` 在 `session/set_config_option` 返回 `-32601` 时回退 `session/set_model`；
    - 测试 `parse_initialize_result` 兼容 `agy acp` 真实握手 JSON（含 `agentInfo.version` 旧版时不阻塞）。
  - `src/chat/hybrid/probe/tests.rs`（或 `probe.rs` 对应测试模块）：测试 `agy models` 输出解析、`codex` `config.toml` 默认模型解析、`claude` `settings.json` 默认模型解析。
  - 更新 `src/ui/main_content/lx/tests/hybrid_mention.rs` 验证缺适配器提示文案与 4 provider 展示。
  - 局部验证：`cargo test hybrid`。

---

## Phase 3：跨平台安装命令与后端 Agents 管理引擎（`src/platform/` + `src/settings/agents/`）

> **目标**：为 Web Settings `Agents` Tab 构建纯本地探测、远端新版异步检查、以及隔离进程组可取消安装/更新任务引擎。

- [x] **3.1 新增平台命令构造模块 `src/platform/agent_install.rs`（~160 行）并在 `src/platform/mod.rs` 导出**
  - 定义 `AgentCommandSpec { display, program, args, required_bins }` 与 `InstallSource { Npm, Homebrew, Native }`。
  - 按 `#[cfg(windows)]` / `#[cfg(not(windows))]` 门控构造 `opencode`、`codex`、`codex-acp`、`claude`、`claude-agent-acp`、`agy` 的 Install 与 Update 命令规格（含 npm 同源更新策略）。
  - 提供 `infer_install_source(binary_path: &Path) -> InstallSource`。
- [x] **3.2 新增 `src/settings/agents/mod.rs`（~180 行）**
  - 定义 `ManagedAgentId`、`InstallTargetId`（6 个白名单变体 + 解析/序列化）、`AgentCardView`、`ComponentStatusView`、`AgentJobView`、`AgentActionKind { Install, Update }`。
- [x] **3.3 新增 `src/settings/agents/detect.rs`（~260 行）**
  - 实现本地纯离线探测 `detect_all_agents`：PATH 查找、规范路径、安装源判定、3s 超时 `--version` 执行与 `extract_semver`、`package.json` 零进程读取适配器版本、`is_newer_version` 数值比较。
- [x] **3.4 新增 `src/settings/agents/remote.rs`（~220 行）**
  - 实现 `RemoteVersionCache`（60s TTL）与 `check_all_remote_versions(force)`：并发请求 npm registry（`codex`、`codex-acp`、`claude-agent-acp`、`claude`）与 GitHub Releases（`opencode`，兼容 v2 不被 v1 降级误判）；`agy` 明确返回 `cli_managed`。
  - 8s 超时与单目标隔离降级（单源失败不影响其余卡片）。
- [x] **3.5 新增 `src/settings/agents/jobs.rs`（~320 行）**
  - 实现 `AgentJobManager`：
    - 同目标互斥（运行中返回 `Conflict`）；
    - 前置 `required_bins` 检查；
    - 隔离进程组运行、`stdin(Stdio::null())`、stdout/stderr ANSI 清洗后写入有界环形日志缓冲（400 行 / 64 KiB）、300s 超时保护；
    - `cancel_job(job_id)` 终止整个进程组；
    - 任务成功结束后失效缓存、刷新状态并推送 `SettingsEvent::InstalledAgentsChanged`。
- [x] **3.6 Phase 3 单元测试（`src/settings/agents/tests.rs`）**
  - 测试 `extract_semver` 覆盖 `codex-cli 0.167.1`、`2.1.331 (Claude Code)`、`opencode v2.4.3`、`1.5.9` 与异常输出。
  - 测试 `is_newer_version` 边界（主/次/修订号、前导 `v`、prerelease、相同版本、本机高于远端）。
  - 测试 `infer_install_source` 识别 `.nvm` / `node_modules` / `homebrew` / `.local/bin`。
  - 测试 `AgentJobManager` 互斥拦截、日志截断、前置依赖缺失报错与取消进程组（使用跨平台短命令或 mock 命令，不访问外网）。
  - 局部验证：`cargo test settings::agents`。

---

## Phase 4：Web Settings HTTP API 与 TUI 事件热同步

> **目标**：把 `AgentJobManager` 接入 `SettingsService` 路由与 TUI 事件循环。

- [x] **4.1 扩展 `SettingsEvent` 与 `ServiceState`（`src/settings/service.rs`、`src/event/inventory.rs`、`src/event/{mod.rs, standalone.rs}`）**
  - `SettingsEvent` 新增 `InstalledAgentsChanged`。
  - `ServiceState` 挂载 `agents: Arc<crate::settings::agents::AgentJobManager>`。
  - `src/event/inventory.rs` 消费 `SettingsEvent::InstalledAgentsChanged` 刷新 `state.installed_agents`，主循环调用 `event::chat::hybrid::refresh_external_catalog(state, streams, &sender)` 并标 `dirty = true`。
- [x] **4.2 新增 `src/settings/service/agents.rs`（~190 行）并注册至 `handlers.rs`**
  - 实现路由分发：
    - `GET /api/agents`
    - `POST /api/agents/check-updates`
    - `POST /api/agents/action`
    - `GET /api/agents/jobs/<job_id>`
    - `POST /api/agents/jobs/<job_id>/cancel`
  - 复用 `handlers.rs` 既有 `?token=...` 鉴权与非 GET loopback `Origin` 校验。
- [x] **4.3 Phase 4 单元测试（`src/settings/service/tests/agents.rs`）**
  - 验证未带 token 拒绝、非法 target 名返回 `400`、`GET /api/agents` 返回固定 4 张卡片且结构完整、不存在的 job id 返回 `404`。
  - 局部验证：`cargo test settings::service`。

---

## Phase 5：Web Settings 前端 `Agents` Tab 与静态资产注册

> **目标**：在 `assets/web.html` 新建 `Agents` Tab，实现秒开本地状态 + 进页自动异步查新版 + 命令预览 + 1s 轮询实时安装日志 + 双语 i18n。

- [x] **5.1 更新 `assets/web.html`、`src/settings/service/page.rs` 与 `tests/web_assets/main.rs`**
  - `assets/web.html`：
    - `<nav class="side">` 在 `Skills` 与 `Subagents` 之间新增 `<button id="tab-agents" onclick="showTab('agents')" data-i18n>Agents</button>`；
    - 新增 `<section id="view-agents" class="view hidden">`，含顶栏 `Refresh` / `Check Updates` 按钮、Hybrid ACP 说明横幅、`#agents-list` 卡片容器；
    - 在 `<script>` 列表引入 `<script src="/settings_agents.js"></script>`。
  - `src/settings/service/page.rs`：`asset()` 注册 `"/settings_agents.js"`。
  - `tests/web_assets/main.rs`：`SCRIPTS` 列表按完全一致顺序登记 `settings_agents.js`。
- [x] **5.2 新增 `assets/settings_agents.js`（~360 行）并接入 `assets/settings.js`**
  - 实现 `loadAgents(forceCheck)`：立即拉取 `GET /api/agents` 渲染 4 张卡片；首次进页自动并发触发 `POST /api/agents/check-updates` 回填远端版本与更新徽标；若有进行中 Job 自动恢复 `1000ms` 轮询。
  - 实现安全 DOM 构建（纯 `createElement` + `textContent`，零 `innerHTML`）：每张卡片展示 CLI 状态/路径/当前版/最新版/命令预览/`Install`或`Update`按钮，以及 `Codex`/`Claude Code` 的内嵌 Hybrid ACP 适配器行；点击后显示实时日志 `<pre>`、耗时与 `Cancel` 按钮。
  - `assets/settings.js`：`TAB_KEYS` 加入 `'agents'`，`showTab('agents')` 调用 `loadAgents(false)`。
- [x] **5.3 补充样式与国际化（`assets/settings.css`、`assets/theme.css`、`assets/i18n_dict.js`）**
  - 新增 `.agents-grid`、`.agent-card`、`.agent-card-head`、`.agent-component-row`、`.agent-badge`（`ready`/`update`/`missing`/`checking`）、`.agent-cmd-preview`、`.agent-job-panel`、`.agent-job-log` 样式（复用 `:root` 颜色 Token，并在 `theme.css` 补充 `html[data-theme="glass"]` 适配）。
  - 在 `assets/i18n_dict.js` 补全全部英文默认文案及简体中文译文。
- [x] **5.4 Phase 5 前端契约测试**
  - 运行 `cargo test --test web_assets` 确保 HTML/JS 语法、加载顺序与全部 `getElementById` 契约全绿。

---

## Phase 6：全量验证与文档收口

- [x] **6.1 代码格式与静态检查**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
- [x] **6.2 测试回归**
  - `cargo test --test web_assets`（及 `--test web_i18n`）
  - `cargo test`（受影响子系统 649 个单测 + 23 个 Web 集成测试全部通过；注：`dev` 基线既有的 `db::*` `duplicate column name: message_id` 迁移测试与 `event::chat::tests::flow::two_calls_in_one_response_run_serially_in_ordinal_order` 为与本特性无关的基线失败）
- [x] **6.3 检查单文件行数与规范合规**
  - 核查所有新增/改动生产文件均 ≤ 1000 行（目标 ~500 行内）、无 `unwrap()`/`expect()`、无中文泄漏到 TUI 文案或模型提示词。
- [x] **6.4 更新文档状态与全量 Code Review 修复**
  - 完成 3 路并行只读 `explore` 评审并输出 [`review.md`](review.md)；
  - 按 `P0`～`P3` 逐项修复评审问题并补充回归测试，同步更新 `design.md`、`task.md` 与 `docs/standards/html-assets.md`。

# 左侧 Agents 同步与右键菜单精简、Hybrid 多 Agent 接入与 Web Agents 安装管理 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/agents-sync-menu-hybrid-and-web-installer/`
- **关联任务**：[`task.md`](task.md) · [`review.md`](review.md)
- **目标范围**：`src/app/`、`src/ui/`、`src/event/`、`src/chat/hybrid/`、`src/db/chat/`、`src/platform/`、`src/settings/`、`assets/`、`tests/web_assets/`
- **当前状态**：**已完成并合并至 `dev`（含全量 Code Review P1～P3 修复）**

---

## 0. 代码库事实核验与实测基线

通过 `codegraph`、`codebase-memory-mcp`、联网核查 `herdr` 官方文档及本机实测，核验当前真实状态如下（设计严格建立在以下事实之上）：

| 核验维度 | 当前代码库 / 本机 / 外部真实状态 | 设计影响与应对策略 |
| :--- | :--- | :--- |
| **左侧 Agents 枚举与顺序** | `src/detect/mod.rs:5-12, 40-57` 定义 `AgentKind` 与 `ALL_AGENT_KINDS = [Lx, OpenCode, Codex, Claude, Antigravity]`；启动命令表 `launch_names`：`opencode`/`opencode2`/`open-code`、`codex`、`claude`/`claude-code`、`agy`/`antigravity`/`antigravity-cli`。 | 除宿主 `Lx` 外的外部 Agent 共 4 个：`opencode`、`codex`、`claude`、`agy`，Hybrid 与 Settings Agents 页均与该集合对齐。 |
| **左侧 Agents 渲染与 `[⇄]`** | `src/ui/left_panel/agents.rs:333-389, 461-557` 在第 2 行最右侧绘制 `[⇄]`，并通过 `agent_sync_rects` / `agent_sync_at` 暴露给 `src/event/mouse/hit.rs:65-72` 与 `src/ui/tooltip.rs:132-134`。 | 移除左侧条目 `[⇄]` 按钮、命中与 tooltip；第 2 行标题恢复整行宽度；当 `pair_state == Some(AgentPromptPairState::Synced)`（定义于 `src/app/state/sidebar_agents.rs:125-151`）时，第 1 行 Agent 名称改绘亮紫（正常）或灰紫（`exited`）；右侧 Prompt 面板边框的 `[⇄]` 保持不动。 |
| **左侧 Agents 右键菜单** | `src/app/update/menu/agent.rs:18-81` 当前最多生成 **12 项**：`NewAgent`、`RestartAgent`、`BindAgentSession`、`UnbindAgentSession`、`BindAgentWorktree`、`OpenAgentWorktree`、`CopyAgentWorktreePath`、`UnbindAgentWorktree`、`EditAgentTitle`、`SyncBoundPrompt`、`RemoveAgentTitle`、`CloseAgent`。 | 精简至最多 5~7 项：`SyncBoundPrompt`（已绑定时置顶第 1 项）、`EditAgentTitle`、可选 `RemoveAgentTitle`、Session 互斥单行（`Bind` / `Unbind`）、Worktree 互斥单行（`Bind` / `Unbind`）、未退出时 `RestartAgent`、`CloseAgent`。删除条目菜单中的 `NewAgent`（空白区保留）、`OpenAgentWorktree`、`CopyAgentWorktreePath`。 |
| **侧栏双击模式** | `src/app/update/workspace_history/mod.rs:556-581` 采用 `400ms` 窗口 + 稳定身份标识（避免滚动/重排误判）+ 双击后清零记录。 | 为左侧 Agents 条目引入同构的 `agent_row_click: Option<((usize, PaneId), Instant)>` 与 `agent_item_double_click`，单击维持原有聚焦/恢复行为，双击已绑定 Prompt 的条目立即调用 `sync_agent_with_prompt`。 |
| **Hybrid 外部 Agent 协议现状** | `src/chat/hybrid/adapters.rs:30-37` 仅注册 `opencode`（`opencode acp`）；`src/chat/hybrid/acp/client.rs` 与 `protocol.rs` 仅支持 ACP stdio NDJSON JSON-RPC 2.0。`protocol::parse_model_config`（`protocol.rs:251-312`）已同时兼容 `configOptions` 与 `models.availableModels`，但 `client::session_set_model`（`client.rs:292-355`）仅调用 `session/set_config_option`。 | 统一采用 ACP 协议接入 4 个外部 Agent：`opencode acp`（原生）、`agy acp`（原生，已实测 `initialize` 与 `session/new` 通过）、`codex-acp`（`@agentclientprotocol/codex-acp` v2.13.0）、`claude-agent-acp`（`@agentclientprotocol/claude-agent-acp` v0.114.0）。在 `session_set_model` 补充 `session/set_model` 回退以完整兼容 `agy` / `codex-acp` / `claude-agent-acp`。 |
| **新版本是否阻塞 Hybrid 委派（实测结论）** | 本机实测：`codex-cli 0.167.1`，`~/.codex/version.json` 已记录待更新新版 `0.173.0`（`dismissed_version: "0.172.0"`），npm 最新 `0.174.0`。实测运行 `codex exec --json --ephemeral -s read-only "Reply with only the word OK"` 与 `codex app-server` `initialize` **均直接正常完成，不弹出交互式更新提示、不阻塞委派**；`lx-tui` 现有 Hybrid 代码亦无任何版本拦截。 | 交互式更新提示仅发生在 TTY 交互模式下；非交互 stdio 通道（ACP / JSON-RPC）不受新版本阻断。**架构不变量**：`lx-tui` 永不因存在新版本而阻塞 `hybrid_agent` 委派，版本提示只展示在 Web Settings 页面。 |
| **`herdr` 安装逻辑核查** | 查阅 `herdr.dev/tui/docs/integrations/`、`herdr.dev/tui/docs/agents/` 与本地 `herdr-master`：`herdr` 官方**不安装**各 Agent CLI 本体（文档明确写 *"Herdr doesn't install Claude Code or Codex for you"*），其 `herdr integration install <agent>` 仅安装状态/会话上报钩子脚本与插件。 | `lx-tui` 无 herdr socket 钩子服务，不照搬空钩子写入；在 Web Settings 新建 `Agents` Tab，统一管理 **4 个 Agent CLI 本体 + 2 个 Hybrid ACP 适配器** 的本机状态探测、远端新版检测与一键安装/更新。 |
| **Web Settings 服务端架构** | `src/settings/service.rs` 为标准 `HTTP/1.1` 请求-响应服务（无 SSE/WebSocket），通过 `SettingsEvent` 向 TUI 事件循环投递变更；静态资源经 `src/settings/service/page.rs` `include_str!` 嵌入；长耗时操作（OAuth / MCP）统一用 `POST` 启动 + `1s` `setInterval` 轮询；`tests/web_assets/main.rs` 校验 `<script>` 顺序、全局语法与 DOM id。 | 沿用现有架构：新增 `src/settings/agents/` + `src/settings/service/agents.rs` + `assets/settings_agents.js`；纯本地探测秒开渲染 + 进页自动非阻塞异步查新版 + 异步后台 Job 1s 轮询日志与取消 + 完成后推送 `SettingsEvent::InstalledAgentsChanged` 热刷新 TUI。 |

---

## 1. 目标与非目标

### 1.1 目标（Goals）
1. **左侧栏 Agents 条目交互与菜单升级**：
   - 移除左侧 Agents 条目第 2 行右侧的 `[⇄]` 按钮、命中几何与 Tooltip，释放第 2 行整行宽度用于显示标题。
   - 当 Agent 与右侧 Prompt 处于严格同步配对态（`AgentPromptPairState::Synced`）时，第 1 行 Agent 名称以紫色高亮（活跃 Agent 亮品红加粗，`exited` 灰紫色不加粗）。
   - 支持在 400ms 窗口内双击左侧 Agents 条目快速打开并同步其绑定的 Prompt 内容（未绑定时保持单击聚焦/恢复，不额外弹窗）。
   - 将 Agents 条目右键菜单从最多 12 项精简至最多 5~7 项：`Sync prompt` 置顶，移除 `New agent` / `Open worktree` / `Copy worktree path`，将 `Bind/Unbind session` 与 `Bind/Unbind worktree` 收敛为互斥单行。
2. **Hybrid 外部 Agent 扩展（全 4 外部 Agent 统一走 ACP）**：
   - 在 `EXTERNAL_AGENT_SPECS` 中接入 `codex`（`codex-acp`）、`claude`（`claude-agent-acp`）、`agy`（`agy acp`），与现有 `opencode`（`opencode acp`）共同覆盖左侧栏全部 4 个外部 Agent。
   - 严格区分 CLI 可执行文件与 ACP 可执行文件，仅认本地已安装的 ACP 可执行文件（不隐式调用 `npx -y`），缺适配器时在 `@` 面板与 `hybrid_agent` 工具描述中给出明确英文引导（前往 `Settings → Agents` 安装）。
   - 补齐 `agy` / `codex` / `claude` 的轻量只读模型探测、`AcpClient::session_set_model` 的 `session/set_model` 兼容回退，以及 `session/new` 模型列表自动回填缓存。
   - 明确保障并测试：外部 Agent 存在新版本时**不阻止** Hybrid 委派。
3. **Web Settings 新增 `Agents` Tab（安装 / 更新 / 异步新版检测）**：
   - 在 `assets/web.html` Settings 侧栏新增 `Agents` Tab，按 4 张卡片展示 `OpenCode`、`Codex`、`Claude Code`、`Antigravity (agy)` 的 CLI 状态、路径、本地版本、最新版本与安装/更新操作；`Codex` / `Claude Code` 卡片内置各自的 Hybrid ACP 适配器行（`codex-acp` / `claude-agent-acp`），`OpenCode` / `Antigravity` 标注 `Built-in ACP`。
   - 进页即秒开渲染本地探测结果，同时自动发起非阻塞异步远端版本检查（支持手动点击 `Check Updates` 强制刷新，离线/超时优雅降级）。
   - 安装/更新前明文预览将执行的命令；点击后由后端异步 Job 在隔离进程组内执行，前端每 1 秒轮询实时日志尾行、支持取消与同目标互斥；完成后自动刷新版本并推送 `SettingsEvent::InstalledAgentsChanged` 热更新 TUI 的 `installed_agents` 与 Hybrid 目录。

### 1.2 非目标（Non-Goals）
- **不移除右侧 Prompt 面板边框上的 `[⇄]` 按钮**：仅移除左侧 Agents 条目内的 `[⇄]`。
- **不引入非 ACP 协议驱动（如 `codex app-server` / `claude stream-json`）**：全部外部 Agent 统一经 `AcpClient` 通信。
- **不隐式运行 `npx -y` 拉起未安装的 ACP 适配器**：适配器必须经 Settings 或用户显式安装到 `PATH`。
- **不复刻 `herdr` 的 hook 脚本写入与本地 socket 上报服务**：`lx-tui` 不存在消费这些钩子的宿主服务。
- **不修改数据库 Schema 版本**：无需新增表或列（`agent_external_run.provider` 已为自由 `TEXT` 列，直接支持 `"codex"` / `"claude"` / `"agy"`）。

---

## 2. Grill Me 已确认决策表

| # | 决策维度 | 最终确认结论 |
| :--- | :--- | :--- |
| **Q1** | **Hybrid 接入协议** | **方案 A（统一 ACP 协议）**：`opencode acp`、`agy acp` 原生接入，`codex` 通过 `@agentclientprotocol/codex-acp`（`codex-acp`）、`claude` 通过 `@agentclientprotocol/claude-agent-acp`（`claude-agent-acp`）接入，并由 Settings 页一键安装/更新。 |
| **Q2** | **Settings `Agents` Tab 管理范围** | **方案 A（Agent CLI + Hybrid ACP 适配器一体化管理）**：4 张 Agent 卡片管理 `opencode`/`codex`/`claude`/`agy` CLI 本体，并在 `codex`/`claude` 卡片内联管理 `codex-acp`/`claude-agent-acp` 适配器；不照搬 `herdr` 空钩子脚本。 |
| **Q3** | **版本检测与安装执行机制** | **方案 A + 进页自动异步查新版**：打开 Tab 纯本地秒开渲染，同时自动非阻塞异步查远端新版（支持手动 `Check Updates` 强刷）；安装/更新明文展示命令、异步后台 Job 执行、前端 1s 轮询实时日志、支持取消与同目标互斥、完成后同步刷新 TUI。 |
| **Q4** | **Hybrid 就绪判定、模型探测与新版阻塞** | **方案 A**：仅认本地已安装 ACP 可执行文件，不走 `npx -y`；缺适配器时在 `@` 面板与工具描述给出清晰引导；轻量本地模型探测 + `session/new` 回填缓存 + `session/set_model` 回退；有新版本**绝不阻塞**委派。 |
| **Q5/Q6** | **左侧 Agents 条目同步与右键菜单精简** | **移除 `[⇄]` 按钮 + 菜单方案 A**：删除左侧条目 `[⇄]`，右键菜单精简为：`Sync prompt`（绑定时置顶）→ `Edit title` → 可选 `Unbind recent`/`Remove title` → 互斥 `Bind/Unbind session` → 互斥 `Bind/Unbind worktree` → 可选 `Restart` → `Close`；移除 `New agent`、`Open worktree`、`Copy worktree path`。 |
| **Q7** | **变紫时机、双击与右侧栏边界** | **方案 A**：仅在严格 `AgentPromptPairState::Synced`（左侧聚焦该 Agent 且右侧打开其绑定页）时名称变紫（活跃亮品红加粗、`exited` 灰紫不加粗）；400ms 内双击已绑定条目触发 `sync_agent_with_prompt`，未绑定不额外弹窗；右侧 Prompt 栏 `[⇄]` 保持不动。 |

---

## 3. 详细架构与关键代码设计

### 3.1 模块一：左侧 Agents 同步交互、名称变紫与右键菜单精简

#### 3.1.1 样式 Token（`src/ui/style.rs`）
新增两个语义样式函数（保持现有 `agent_prompt_synced` 与 `agent_prompt_bound_on_border` 专供右侧 Prompt 栏使用）：

```rust
/// 左侧 Agents 条目名称（已与右侧绑定 Prompt 同步打开，运行/存活态）：亮品红加粗，移除 DIM。
pub fn agent_name_synced() -> Style {
    Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

/// 左侧 Agents 条目 `exited` 名称（已与右侧绑定 Prompt 同步打开）：柔和灰紫色（ANSI 256 色 139 `#af87af`），不加粗。
pub fn agent_name_exited_synced() -> Style {
    Style::default()
        .fg(Color::Indexed(139))
        .remove_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}
```

#### 3.1.2 左侧 Agents 渲染与几何清理（`src/ui/left_panel/agents.rs`、`src/ui/left_panel/mod.rs`、`src/ui/mod.rs`）
1. 在 `agent_list_items` 中（`src/ui/left_panel/agents.rs:492-558`）：
   - **第 1 行 `name_style`**：
     ```rust
     let is_synced = item.pair_state == Some(AgentPromptPairState::Synced);
     let name_style = match (is_synced, item.exited) {
         (true, false) => highlight.patch(style::agent_name_synced()),
         (true, true) => highlight.patch(style::agent_name_exited_synced()),
         (false, false) => style::strong().patch(highlight),
         (false, true) => style::muted().patch(highlight),
     };
     ```
     > 注意 `highlight.patch(...)` 顺序：悬停底色（`highlight`）铺在底层，同步紫色前景色盖在上层，保证 hover 时仍可分辨紫色与灰紫色。
   - **第 2 行**：移除整个 `if let Some(pair_state) = item.pair_state { ... icon ... }` 分支，统一按整行宽度绘制：
     ```rust
     let title = text::ellipsize_width(title, width.saturating_sub(prefix_w));
     let title_padding = width.saturating_sub(prefix_w + title.width());
     lines.push(Line::from(vec![
         Span::styled(prefix, style::muted().patch(highlight)),
         Span::styled(title, highlight.patch(title_style)),
         Span::styled(" ".repeat(title_padding), Style::default().patch(highlight)),
     ]));
     ```
2. 删除 `agent_sync_rects`、`agent_sync_at`（`src/ui/left_panel/agents.rs:332-389`）及其在 `src/ui/left_panel/mod.rs`、`src/ui/mod.rs` 的重导出。
3. 清理 `TooltipTarget::AgentPromptSync`：
   - `src/ui/tooltip.rs:132-134` 移除 `left_panel::agent_sync_rects` 注册循环。
   - `src/app/state/tooltip.rs`（或 `TooltipTarget` 所在枚举）与 `src/ui/text/tooltip.rs:88-102` 移除 `AgentPromptSync` 分支，保留右侧 Prompt 面板的 `PromptAgentSync` 与 `text::AGENT_PROMPT_SYNC_ICON`（右侧 Prompt 栏继续复用该常量）。

#### 3.1.3 双击快速同步打开绑定内容（`src/app/state.rs`、`src/app/update/agent_title.rs`、`src/event/mouse/hit.rs`）
1. 在 `AppState`（`src/app/state.rs`）新增纯内存点击追踪字段（对齐 `workspace_history.row_click` 模式）：
   ```rust
   /// 左侧 Agents 条目最近一次左键点击记录（按 `(workspace, pane_id)` 识别，用于 400ms 双击判定）。
   pub agent_row_click: Option<((usize, PaneId), Instant)>,
   ```
2. 在 `src/app/update/agent_title.rs` 新增纯状态判定函数：
   ```rust
   /// 左侧 Agents 条目双击判定窗口（与历史工作区双击窗口保持一致）。
   const AGENT_ITEM_DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

   /// 登记左侧 Agents 条目左键点击并判定是否构成双击；双击命中后复位点击记录。
   ///
   /// 以 `(active_workspace, pane_id)` 为身份标识，滚动或条目重排不会把不同条目误判为双击。
   pub fn agent_item_double_click(state: &mut AppState, pane: PaneId, now: Instant) -> bool {
       let identity = (state.active_workspace, pane);
       let double = state.agent_row_click.is_some_and(|(last, at)| {
           last == identity && now.saturating_duration_since(at) <= AGENT_ITEM_DOUBLE_CLICK_WINDOW
       });
       state.agent_row_click = (!double).then_some((identity, now));
       double
   }
   ```
   并在 `switch_workspace` / 关闭窗格等路径无需强清理（因为 `(workspace, pane_id)` 自带隔离，400ms 后自动失效）。
3. 在 `src/event/mouse/hit.rs:58-80`（`handle_sidebar_press`）移除 `ui::agent_sync_at` 分支，改为先命中条目索引，单击激活、双击且有绑定时同步打开 Prompt：
   ```rust
   if let Some(index) = ui::agent_item_index_at(view, state, column, row) {
       if let Some(entry) = state.agent_entries().get(index).copied() {
           let now = Instant::now();
           let activated = update::activate_agent_item(state, entry.pane_id);
           let double = update::agent_item_double_click(state, entry.pane_id, now);
           let synced = double
               && update::sync_agent_target_with_prompt(
                   state,
                   state.active_workspace,
                   entry.tab_index,
                   entry.pane_id,
                   entry.kind,
               );
           if activated || synced {
               ensure_workspace_visible(state, view);
               reveal_active_tab(state, view);
               *dirty = true;
           }
       }
       return true;
   }
   ```
   > 关键细节：
   > - 使用 `sync_agent_target_with_prompt`（传入已捕获的 `pane_id` / `tab_index` / `kind`），避免 `activate_agent_item` 触发重排或状态变化后下标漂移。
   > - 若条目未绑定 Prompt，`sync_agent_target_with_prompt` 在入口 `agent_title_prompt(...).is_none()` 直接返回 `false`，零副作用。

#### 3.1.4 Agents 条目右键菜单精简（`src/app/update/menu/agent.rs`）
`open_agent_menu` 按以下精简顺序构造菜单（5~7 项封顶）：

```rust
let mut commands = Vec::with_capacity(7);
// 1. 已绑定 Prompt 时置顶，替代原左侧 `[⇄]` 快捷按钮。
if prompt_target.is_some() {
    commands.push(MenuCommand::SyncBoundPrompt);
}
// 2. 编辑标题 / 绑定 Prompt 弹窗（始终提供）。
commands.push(MenuCommand::EditAgentTitle);
// 3. 仅在已设自定义标题或已绑定 Prompt 时提供清除/解绑。
if state.agent_title_override(entry.pane_id, entry.kind).is_some() {
    commands.push(MenuCommand::RemoveAgentTitle);
}
// 4. Session 绑定/解绑互斥单行。
if entry.has_session {
    commands.push(MenuCommand::UnbindAgentSession);
} else if !entry.exited {
    commands.push(MenuCommand::BindAgentSession);
}
// 5. Worktree 绑定/解绑互斥单行。
if entry.has_worktree {
    commands.push(MenuCommand::UnbindAgentWorktree);
} else if state.workspaces.get(workspace).is_some_and(|ws| ws.git.is_some()) {
    commands.push(MenuCommand::BindAgentWorktree);
}
// 6. 仅运行中/存活条目支持 Restart。
if !entry.exited {
    commands.push(MenuCommand::RestartAgent);
}
// 7. 关闭窗格（始终在末尾）。
commands.push(MenuCommand::CloseAgent);
```

同步清理死代码（核查全仓无其他调用点后）：
- 从 `MenuCommand` 枚举（`src/app/overlay/mod.rs`）、`activate_agent_menu`（`src/app/update/menu/agent.rs`）、`src/ui/overlay/menu.rs`、`src/ui/text/workspace.rs` 移除 `OpenAgentWorktree` 与 `CopyAgentWorktreePath`（保留 `open_agents_blank_menu` 中的 `MenuCommand::NewAgent` 不受影响）。

---

### 3.2 模块二：Hybrid 多外部 Agent 统一 ACP 接入与模型探测

#### 3.2.1 外部 Agent 注册表扩展（`src/chat/hybrid/adapters.rs`）
区分“CLI 本体命令（`detect_kind`）”与“ACP 启动命令（`acp_launch_names`）”，引入 4 个外部 Agent 规格：

```rust
/// 外部 ACP Agent 静态规格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalAgentSpec {
    /// 稳定 ID（工具参数、DB `provider`、引用语法 `@[refer-external](<id>)` 共用）。
    pub id: &'static str,
    /// 面向用户的英文展示名。
    pub display_name: &'static str,
    /// 一句话英文能力说明（用于 `@` 面板副行与工具描述）。
    pub description: &'static str,
    /// 对应 `detect::AgentKind`，用于检测 CLI 本体是否在 PATH。
    pub detect_kind: AgentKind,
    /// 启动 ACP 服务器的 PATH 可执行文件候选名（优先命中第一个）。
    pub acp_launch_names: &'static [&'static str],
    /// 启动 ACP 服务器的固定参数。
    pub acp_args: &'static [&'static str],
    /// 若需额外 ACP 适配器，给出对应 npm 包名（用于缺适配器引导与 Settings 对齐）；原生 ACP 为 `None`。
    pub adapter_package: Option<&'static str>,
    /// 是否原生支持 ACP `session/load` 恢复历史会话。
    pub supports_load_session: bool,
}

pub const EXTERNAL_AGENT_SPECS: &[ExternalAgentSpec] = &[
    ExternalAgentSpec {
        id: "opencode",
        display_name: "OpenCode",
        description: "OpenCode coding agent via native ACP",
        detect_kind: AgentKind::OpenCode,
        acp_launch_names: &["opencode", "opencode2", "open-code"],
        acp_args: &["acp"],
        adapter_package: None,
        supports_load_session: true,
    },
    ExternalAgentSpec {
        id: "codex",
        display_name: "Codex",
        description: "OpenAI Codex coding agent via codex-acp",
        detect_kind: AgentKind::Codex,
        acp_launch_names: &["codex-acp"],
        acp_args: &[],
        adapter_package: Some("@agentclientprotocol/codex-acp"),
        supports_load_session: true,
    },
    ExternalAgentSpec {
        id: "claude",
        display_name: "Claude Code",
        description: "Anthropic Claude Code via claude-agent-acp",
        detect_kind: AgentKind::Claude,
        acp_launch_names: &["claude-agent-acp"],
        acp_args: &[],
        adapter_package: Some("@agentclientprotocol/claude-agent-acp"),
        supports_load_session: true,
    },
    ExternalAgentSpec {
        id: "agy",
        display_name: "Antigravity",
        description: "Google Antigravity CLI via native ACP",
        detect_kind: AgentKind::Antigravity,
        acp_launch_names: &["agy", "antigravity", "antigravity-cli"],
        acp_args: &["acp"],
        adapter_package: None,
        supports_load_session: true,
    },
];
```

`ExternalAgentCatalogEntry` 新增字段：
- `pub cli_installed: bool`：CLI 本体（`launch_names(spec.detect_kind)`）是否在 PATH。
- `pub requires_adapter: bool`：`spec.adapter_package.is_some()`。

`discover_catalog_with`：
- `installed` / `command` / `binary_path` 严格基于 `find(spec.acp_launch_names)` 判定（无隐式 `npx -y`）。
- `cli_installed` 基于 `find(crate::detect::launch_names(spec.detect_kind)).is_some()`。

#### 3.2.2 ACP 协议兼容增强（`src/chat/hybrid/acp/{protocol.rs, client.rs}`）
1. **`parse_initialize_result` 兼容 `load_session` 下划线字段**（`protocol.rs:209-216`）：
   ```rust
   let load_session = agent_caps
       .and_then(|c| c.get("loadSession").or_else(|| c.get("load_session")))
       .and_then(Value::as_bool)
       .unwrap_or(false);
   let supports_close = agent_caps
       .and_then(|c| c.get("sessionCapabilities").or_else(|| c.get("session_capabilities")))
       .and_then(|s| s.get("close"))
       .is_some_and(|v| !v.is_null());
   ```
2. **`session/set_model` 回退兼容**（`protocol.rs` + `client.rs:292-355`）：
   - `protocol::session_set_model_legacy_params(session_id: &str, model_id: &str) -> Value` 构造 `json!({ "sessionId": session_id, "modelId": model_id })`。
   - `AcpClient::session_set_model` 先尝试标准 `session/set_config_option`（`configId = "model"`）；若收到 JSON-RPC 错误（如 `-32601` Method not found 或不支持 `configId = "model"`），自动回退调用 `session/set_model`（传入 `base_model`），若成功则构造/合并 `AcpModelConfig { current: Some(base_model), options: ... }` 返回。
3. **动态遵循服务端 `load_session` 能力**：
   - 在 `src/event/chat/hybrid/spawn_resume.rs` `resume` 路径中，`AcpClient::spawn` 完成后若 `!client.capabilities().load_session`，立即 shutdown 并返回明确错误 `"external agent `{provider}` server does not advertise loadSession capability"`。

#### 3.2.3 多 Provider 轻量模型探测、实时 ACP 探测与 `session/new` 自动回填
1. **探测模块扩展（`src/chat/hybrid/probe.rs` + `src/chat/hybrid/probe/external.rs`）**：
   - `detect_provider_default_model(provider, cwd)`：
     - `"opencode"` → 保持现有 `detect_opencode_default_model(cwd)`；
     - `"codex"` → 只读解析 `$CODEX_HOME/config.toml` 或 `~/.codex/config.toml` 中的顶层 `model = "..."`（以及可选 `model_reasoning_effort = "..."` 组合为 `model#effort`）；
     - `"claude"` → 只读解析 `$CLAUDE_CONFIG_DIR/settings.json` 或 `~/.claude/settings.json` 中的显式 `"model"` / `env.ANTHROPIC_MODEL`；
     - `"agy"` → 默认 `None`（由 `agy models` / `session/new` 返回）。
   - `detect_provider_models_sync(provider, cwd)`（0ms 零子进程兜底）：
     - `"claude"` → 解析 `~/.claude/settings.json` 的 `model`、`env.ANTHROPIC_*_MODEL`、`CLAUDE_CODE_SUBAGENT_MODEL`、`modelSettings` 与内置别名（`default`/`opus`/`fable`/`sonnet`/`haiku`）及思考等级（`CLAUDE_EFFORT_VARIANTS`）；
     - `"codex"` → 解析 `~/.codex/config.toml` 的 `model` 与可选 `model_catalog_json`。
   - `probe_provider_models_async(provider, binary_path, cwd)`：
     - `"opencode"` → 保持现有 `opencode api GET /api/model` → `opencode models`；
     - `"agy"` → 执行 `<binary_path> models`（5s 超时），解析 `model_id\tDisplay Name` 行（过滤非 `\t` 状态行）；
     - `"claude"` / `"codex"` → 后台拉起短生命周期 ACP `initialize` + `session/new`（18s 探测超时，拿到结果后异步优雅关闭子进程）获取真实可用模型与当前默认模型，失败时回退 `detect_provider_models_sync`。
2. **首次 `session/new` 模型回填（`src/event/chat/hybrid/spawn_resume.rs`）**：
   - 在 `handle_spawn_ready` 收到 `Ok(prepared)` 时，若 `prepared.model_config` 中 `options` 非空，自动调用 `record_live_model_options(state, streams, &provider, &config, payload.model.is_none())`：将 `options` 缓存至 `streams.hybrid.probed_models`（仅未显式覆盖单次 `model` 时补写 `detected_defaults`），并重建目录广播到所有窗格。
3. **热刷新入口（`src/event/chat/hybrid/mod.rs`）**：
   - 新增 `pub(crate) fn refresh_external_catalog(state: &mut AppState, streams: &mut ChatStreams, sender: &mpsc::UnboundedSender<AppEvent>)`：
     - 清理旧的 `probed_models`/`probed_variants`/`detected_defaults` 缓存并重置 `catalog_probe_started = false`，重建并广播目录到所有窗格，随后调用 `ensure_catalog_probed` 重新探测新安装的外部 Agent / 适配器。
     - 当 Web Settings 完成任意 Agent 或 ACP 适配器的安装/更新后，事件循环（`src/event/inventory.rs` + `src/event/{mod.rs, standalone.rs}`）收到 `SettingsEvent::InstalledAgentsChanged` 时调用该方法并刷新 `state.installed_agents`。

#### 3.2.4 Hybrid UI 与 Schema 提示优化（`src/ui/mention.rs`、`src/chat/hybrid/schema.rs`、`src/ui/text/hybrid.rs`、`src/event/chat/hybrid/lifecycle.rs`）
- `src/ui/text/hybrid.rs` 新增英文常量：
  - `EXTERNAL_MENTION_ADAPTER_MISSING = "ACP adapter not installed · install in Settings → Agents"`
  - `EXTERNAL_MENTION_NOT_INSTALLED = "not installed · install in Settings → Agents"`
- `src/ui/mention.rs`：当 `Catalog(entry)` 满足 `!entry.installed` 时，按 `entry.requires_adapter` 区分渲染上述两条英文引导；确认选择缺适配器项及 `lifecycle.rs::resolve_provider_launch` 也明确区分 CLI 缺失与 ACP 适配器缺失。
- `src/chat/hybrid/schema.rs`（`enrich_hybrid_tool_decl`）：将 `unavailable` 项按 `requires_adapter` 细化为例如 `codex (codex-acp adapter not installed; install via Settings -> Agents)`，且**绝不检查或阻塞于新版本状态**。

#### 3.2.5 Hybrid 外部实例生命周期收口与 15 分钟空闲自动关闭（`src/db/chat/hybrid.rs`、`src/event/chat/hybrid/{mod.rs, stream.rs, lifecycle.rs, spawn_resume.rs}`、`src/event/{cleanup.rs, mod.rs, standalone.rs}`）
- **退出 DB 终态持久化（`shutdown_all_for_exit`）**：退出 `lx` 时除 2.5s 超时收割所有 ACP 子进程组外，同步回写活跃句柄终态：`idle` → `completed`（`completed_at_ms = last_active_at_ms`），`running` → `interrupted`（封口末尾 `Thought` 与 `current_turn_text` 并写 `completed_at_ms = now_ms`）。
- **崩溃/重开陈旧 `idle` 与 `running` 恢复**：`recover_stale_external_runs` 与 `handle_load_external_agents` 将内存中无活进程（且不在 `pending_spawns`/`pending_resumes`）的遗留 `running` 修正为 `interrupted`、遗留 `idle` 收口为 `completed`，并按最后活跃时间 `updated_at_ms` 冻结 `completed_at_ms`；`known_external_lines`/`list`/`wait` 读取 DB 回退项时也按同样规则归并，杜绝重开后“幽灵 `idle`”与无限计时。
- **运行期 15 分钟空闲自动关闭（`EXTERNAL_IDLE_TTL = 15m`）**：
  - `ExternalRunHandle` 维护 `idle_since: Option<Instant>` 与 `last_active_at_ms: i64`；
  - `next_idle_reap_deadline` 与 `reap_idle_external_agents` 接入 `src/event/mod.rs` 与 `src/event/standalone.rs` 主事件循环；
  - 连续空闲满 15 分钟且无挂起人工交互的实例自动优雅关闭子进程释放内存、向同会话全部窗格广播 `completed`（冻结在 `last_active_at_ms`），后续需要时仍可通过 `resume` 按 `acp_session_id` 恢复。

---

### 3.3 模块三：Web Settings `Agents` Tab 与后台安装/更新引擎

#### 3.3.1 平台命令构造封装（`src/platform/agent_install.rs`）
遵守“OS 专属代码只在 `src/platform/` 按 `#[cfg(...)]` 门控”规范，所有 Unix (`sh`/`bash`/`curl`) 与 Windows (`powershell.exe`) 命令差异集中在 `src/platform/agent_install.rs`：

```rust
/// 跨平台可执行命令规格（供后端执行与前端命令预览共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommandSpec {
    /// 展示给用户的明文命令字符串。
    pub display: String,
    /// 主进程可执行程序名（经 `find_executable` 校验前置依赖）。
    pub program: String,
    /// 传给 `Command::args` 的参数数组。
    pub args: Vec<String>,
    /// 执行前必须存在于 PATH 的前置二进制列表（如 `["npm"]` 或 `["curl", "bash"]`）。
    pub required_bins: Vec<&'static str>,
}
```

各目标的跨平台安装 / 更新命令矩阵（全部透明展示给用户）：

| `target_id` | 所属 Agent | 类型 | Install 命令（Unix / macOS） | Install 命令（Windows） | Update 命令（已安装时） |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `opencode` | OpenCode | CLI（内置 ACP） | `curl -fsSL https://opencode.ai/install \| bash` | `powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://opencode.ai/install.ps1 \| iex"` | `<binary> upgrade` |
| `codex` | Codex | CLI | `npm install -g @openai/codex@latest` | `npm install -g @openai/codex@latest` | 若路径在 npm/node_modules 下则 `npm install -g @openai/codex@latest`，否则 `<binary> update` |
| `codex-acp` | Codex | Hybrid ACP 适配器 | `npm install -g @agentclientprotocol/codex-acp@latest` | `npm install -g @agentclientprotocol/codex-acp@latest` | `npm install -g @agentclientprotocol/codex-acp@latest` |
| `claude` | Claude Code | CLI | `curl -fsSL https://claude.ai/install.sh \| bash` | `powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://claude.ai/install.ps1 \| iex"` | 若路径在 npm/node_modules 下则 `npm install -g @anthropic-ai/claude-code@latest`，否则 `<binary> update` |
| `claude-agent-acp` | Claude Code | Hybrid ACP 适配器 | `npm install -g @agentclientprotocol/claude-agent-acp@latest` | `npm install -g @agentclientprotocol/claude-agent-acp@latest` | `npm install -g @agentclientprotocol/claude-agent-acp@latest` |
| `agy` | Antigravity | CLI（内置 ACP） | `curl -fsSL https://antigravity.google/cli/install.sh \| bash` | `powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://antigravity.google/cli/install.ps1 \| iex"` | `<binary> update` |

> 关键健壮性设计：
> - **npm 包检测**：通过检查解析后的 `binary_path` 及其规范路径（`fs::canonicalize`）是否包含 `node_modules`、`/.nvm/`、`/.volta/`、`/fnm` 或 `.cmd`（Windows npm shim）判断安装源；确保用 npm 装的 `codex` / `claude` 更新时也走 `npm install -g`，避免双份二进制冲突。
> - **前置依赖预检**：启动子进程前先检查 `required_bins` 是否都在 `PATH` 中，缺失时立刻返回友好错误（如 `"Missing required tool `npm` in PATH. Install Node.js (>= 22) first."`）。

#### 3.3.2 后端 Agents 管理模块（`src/settings/agents/`）
按职责拆分为 5 个紧凑文件（均控制在 150~350 行）：

1. **`src/settings/agents/mod.rs`**：
   - 定义 `ManagedAgentId`（`OpenCode` / `Codex` / `Claude` / `Agy`）、`InstallTargetId`（6 个枚举值，严格白名单反序列化，拒绝任意字符串注入）。
   - 定义返回给前端的 JSON DTO：
     ```rust
     #[derive(Debug, Clone, Serialize)]
     #[serde(rename_all = "camelCase")]
     pub struct AgentCardView {
         pub id: &'static str,               // "opencode" | "codex" | "claude" | "agy"
         pub display_name: &'static str,
         pub description: &'static str,
         pub acp_mode: &'static str,         // "native" | "adapter"
         pub hybrid_ready: bool,
         pub cli: ComponentStatusView,
         pub adapter: Option<ComponentStatusView>,
     }

     #[derive(Debug, Clone, Serialize)]
     #[serde(rename_all = "camelCase")]
     pub struct ComponentStatusView {
         pub target_id: &'static str,        // "opencode" | "codex" | "codex-acp" | ...
         pub label: &'static str,
         pub installed: bool,
         pub command: Option<String>,
         pub binary_path: Option<String>,
         pub install_source: Option<&'static str>, // "npm" | "homebrew" | "native"
         pub current_version: Option<String>,
         pub latest_version: Option<String>,
         pub update_available: bool,
         pub remote_status: &'static str,    // "idle" | "ok" | "cli_managed" | "error"
         pub remote_error: Option<String>,
         pub install_command: String,
         pub update_command: String,
         pub active_job_id: Option<String>,
     }
     ```
2. **`src/settings/agents/detect.rs`**：
   - 纯本地探测 `detect_all_agents(remote_cache, active_jobs) -> Vec<AgentCardView>`（并发 `tokio::task::spawn_blocking` / `tokio::process::Command`，每个 `--version` 限 3 秒超时）：
     - 版本号正则/轻量解析器 `extract_semver(raw: &str) -> Option<String>`：能正确提取 `codex-cli 0.167.1` → `0.167.1`、`2.1.331 (Claude Code)` → `2.1.331`、`opencode v2.4.3` → `2.4.3`、`1.5.9` → `1.5.9`；
     - 适配器 `codex-acp` / `claude-agent-acp`：优先读 `<canonical_script_dir>/../package.json` 的 `"version"` 字段（零子进程开销、毫秒级！），读不到再回退 `--version`；
     - 版本比较 `is_newer_version(current: &str, latest: &str) -> bool`：按 `(major, minor, patch)` 数值比较，支持 prerelease 降权，无第三方 semver crate 依赖。
3. **`src/settings/agents/remote.rs`**：
   - 远端最新版本并发查询 `check_all_remote_versions(force: bool, cache: &RemoteVersionCache)`：
     - 内置 60 秒内存缓存，`force = false` 且缓存有效时直接命中，避免反复切换 Tab 触发限流；
     - 使用已有 `reqwest::Client`（8s 超时 + `User-Agent: lx-tui/<version>`），6 个目标经 `futures::future::join_all` / `tokio::join!` 并行请求：
       - `codex` → `https://registry.npmjs.org/@openai/codex/latest`（解析 JSON `.version`）
       - `codex-acp` → `https://registry.npmjs.org/@agentclientprotocol/codex-acp/latest`
       - `claude-agent-acp` → `https://registry.npmjs.org/@agentclientprotocol/claude-agent-acp/latest`
       - `claude` → `https://registry.npmjs.org/@anthropic-ai/claude-code/latest`
       - `opencode` → `https://api.github.com/repos/anomalyco/opencode/releases/latest`（解析 `.tag_name` 去前缀 `v`；失败时回退 npm `opencode-ai`，若本机主版本高于 npm v1 主版本则不误报降级）
       - `agy` → 返回 `remote_status: "cli_managed"`（说明由 `agy update` 自检，不造假版本；若日后有官方匿名版本接口可直接接入）
     - 单项网络失败或超时只标记该项 `remote_status: "error"` 与简短英文错误信息，绝不影响其余卡片。
4. **`src/settings/agents/jobs.rs`**：
   - `AgentJobManager` 持有：
     - `jobs: HashMap<String, Arc<Mutex<AgentJobRecord>>>`（保留最近 20 条已完成记录）；
     - `running_by_target: HashMap<InstallTargetId, String>`（同目标互斥表）；
     - `remote_cache: Arc<tokio::sync::Mutex<RemoteVersionCache>>`。
   - `start_job(target, action, sender: UnboundedSender<SettingsEvent>)`:
     1. 校验目标互斥：若该 `target` 已有 `running` Job，返回 `Err(JobConflict)` → HTTP `409 Conflict`。
     2. 解析 `AgentCommandSpec` 并做 `required_bins` 前置检查，失败返回 `400 Bad Request`。
     3. 在 `tokio::spawn` 中以 `configure_isolated_process_group` 拉起子进程，`stdin(Stdio::null())`，并发读取 `stdout` 与 `stderr`（通过 `strip_ansi_codes` 清洗后写入最多 400 行 / 64 KiB 环形缓冲），整体超时 300 秒。
     4. 支持 `cancel_job(job_id)`：触发取消令牌并终止整个隔离进程组（`crate::platform::kill_process_group`），标记 `status = "cancelled"`。
     5. 子进程正常退出（`exit_code == 0`）后：失效对应目标远端缓存检查、重新探测组件状态并写入 Job 结果、通过 `sender.send(SettingsEvent::InstalledAgentsChanged)` 通知 TUI 立即刷新 `state.installed_agents` 与 Hybrid 目录。

#### 3.3.3 HTTP API 与事件循环接线（`src/settings/service/agents.rs`、`handlers.rs`、`service.rs`、`src/event/`）
新增路由（全部受 `?token=...` 鉴权，写操作受 loopback `Origin` 校验）：

| Method & Path | 用途 | 响应示例 |
| :--- | :--- | :--- |
| `GET /api/agents` | 即时纯本地探测 4 张 Agent 卡片 + 缓存的远端版本 + 当前运行中 Job | `200 OK` `{ "agents": [AgentCardView, ...], "jobs": [AgentJobView, ...] }` |
| `POST /api/agents/check-updates` | 异步并发检查远端最新版（body 可选 `{"force": true}`） | `200 OK` `{ "agents": [AgentCardView, ...], "checkedAtMs": 1796350... }` |
| `POST /api/agents/action` | 启动安装/更新后台任务，body `{"target": "codex-acp", "action": "install" \| "update"}` | `202 Accepted` `{ "job": AgentJobView }` / `409 Conflict` / `400 Bad Request` |
| `GET /api/agents/jobs/<job_id>` | 前端 1s 轮询任务状态与实时日志尾行 | `200 OK` `{ "job": AgentJobView, "agents": Option<Vec<AgentCardView>> }` |
| `POST /api/agents/jobs/<job_id>/cancel` | 取消运行中的安装/更新任务 | `200 OK` `{ "job": AgentJobView }` |

TUI 事件循环消费 `SettingsEvent::InstalledAgentsChanged`（`src/event/inventory.rs`、`src/event/mod.rs`、`src/event/standalone.rs`）：
```rust
SettingsEvent::InstalledAgentsChanged => {
    state.installed_agents = crate::detect::installed_agents_with_builtin_lx();
    *agents_reload = true; // 由主事件循环随后调用 chat::hybrid::refresh_external_catalog
    changed = true;
}
```

#### 3.3.4 Web 前端设计与规范合规（`assets/web.html`、`assets/settings_agents.js`、`assets/settings.js`、`assets/settings.css`、`assets/theme.css`、`assets/i18n_dict.js`）
严格遵循 `docs/standards/html-assets.md`：
- **零外部请求、零构建步骤、零 `innerHTML`（全部用 `document.createElement` + `textContent`）**。
- **`assets/web.html`**：
  - 侧栏 `<nav class="side">` 在 `Skills` 与 `Subagents` 之间插入：
    ```html
    <button id="tab-agents" onclick="showTab('agents')" data-i18n>Agents</button>
    ```
  - `<main class="settings-main">` 新增 `<section id="view-agents" class="view hidden">`：
    - 顶栏 `.view-head`：标题 `Agents` + 操作按钮 `#agents-refresh-btn`（`Refresh`）与 `#agents-check-btn`（`Check Updates`）；
    - 说明条 `#agents-note`（100% 宽度）：简明说明 Hybrid 委派需要 ACP 就绪（`OpenCode`/`Antigravity` 原生内置，`Codex`/`Claude Code` 需安装官方 ACP 适配器），且 CLI 有新版本不会阻止 Hybrid 委派；
    - 卡片列表容器 `#agents-list`（**100% 宽度单列纵向堆叠**，按 4 张卡片渲染，每张卡片内包含：Agent 标题 + `Hybrid Ready` / `ACP Adapter Missing` / `Not Installed` 状态徽标 + 显式 ACP 类型说明盒 `.agent-acp-box`（`Built-in ACP` vs `External ACP Adapter` 及清晰说明）+ CLI 组件行 + 若为 `adapter` 模式则附带 Hybrid ACP 适配器组件行 + 命令明文预览 `<code class="agent-cmd-preview">` + `Install` / `Update` 按钮 + 实时任务日志输出区 `<pre class="agent-job-log">` 与 `Cancel` 按钮）；
    - `<script src="/settings_agents.js"></script>` 紧随 `settings_skills.js` 引入，并同步登记至 `src/settings/service/page.rs`、`tests/web_assets/main.rs` 与 `docs/standards/html-assets.md`。
- **`assets/settings_agents.js`**（所有函数以 `agents` 前缀命名防全局冲突）：
  - `loadAgents(forceRemoteCheck)`：
    1. 立即 `GET /api/agents` 渲染本机状态（毫秒级首屏，零阻塞）；
    2. 若本会话尚未自动检查远端版本（或 `forceRemoteCheck === true`），立刻并发触发 `POST /api/agents/check-updates`（结合递增请求序号避免覆盖更新快照）；
    3. 若服务端返回存在 `running` 状态 Job（如用户刷新了浏览器页面），自动接管 `1000ms` 轮询继续展示实时输出。
  - `startAgentAction(targetId, action)`：客户端防重入禁用该目标按钮 → `POST /api/agents/action` → 启动每 `1000ms` 轮询（带并发互斥锁 `agentsPollingInFlight` 与 `agentsToastedJobIds` 终态去重，确保每个完成任务仅弹 1 次 Toast）→ 日志区挂载后自动滚动到底部；离开 `Agents` Tab 或 `Settings` 视图时自动调用 `stopAgentsPolling()` 清理定时器。
  - `cancelAgentJob(jobId)`：调用 `POST /api/agents/jobs/<id>/cancel`，若返回已终态则同步刷新卡片并去重补弹终态 Toast。
- **`assets/settings.js`**：
  - `TAB_KEYS` 加入 `'agents'`（仅用于面板切换，不挂载 Save/Reset dirty 栏，因为 Agent 安装是即时动作而非表单草稿）。
  - `showTab('agents')` 时调用 `if (typeof loadAgents === 'function') loadAgents(false);`，切离 `'agents'` 时停止轮询。

---

## 4. 风险、边界条件与缓解策略

| 风险 / 边界场景 | 潜在影响 | 缓解策略 |
| :--- | :--- | :--- |
| **`npm` 或 `curl`/`bash` 不在 `PATH`** | 安装任务启动即失败或报错不直观 | `AgentCommandSpec::required_bins` 事前校验，返回明确英文指引（如安装 Node.js >= 22）。 |
| **本机通过 `nvm` / `volta` / `homebrew` 安装导致更新源不一致** | 用错误包管理器更新产生双份二进制，PATH 仍命中旧版 | `detect.rs` 按 canonical 路径识别 `npm` vs `native`，同源更新；完成后重新 `find_executable` 刷新真实版本。 |
| **用户多次连点 Install/Update 或刷新网页** | 同一包并发写入损坏 npm 全局目录 | 后端 `running_by_target` 互斥返回 `409 Conflict`；前端刷新后从 `GET /api/agents` 自动恢复活跃 Job 的日志轮询。 |
| **无网络 / 防火墙拦截 GitHub 或 npmjs** | 进页自动检查新版卡死或报错刷屏 | 本地渲染与远端检查彻底解耦；8s 超时 + 卡片级 `remote_status: "error"` 静默降级，绝不阻断本地探测或安装按钮。 |
| **安装进程挂起（如等待交互输入）** | 后台任务永不结束、占用互斥锁 | 子进程强制 `stdin(Stdio::null())` + 独立进程组 + 300s 超时强杀 + 前端随时可点 `Cancel` 终止进程组。 |
| **`agy acp` / `codex-acp` / `claude-agent-acp` 模型切换 RPC 差异** | `session/set_config_option` 报 method not found 导致切模型失败 | `AcpClient::session_set_model` 自动回退 `session/set_model`，并用单元测试覆盖两条路径。 |
| **左侧 Agents 菜单删除 `OpenAgentWorktree` / `CopyAgentWorktreePath` 影响既有单测** | `src/app/update/agent_worktree/tests.rs` 与 `menu/tests.rs` 旧用例失败 | 在 Phase 1 同步审计并更新所有引用这两个菜单项的测试，同时保留非菜单核心逻辑（如 worktree 绑定/解绑）。 |

---

## 5. 验证与验收标准

1. **自动化验证**（按影响范围分阶段执行，最终全量收口）：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test --test web_assets`（校验 `web.html` 脚本顺序、JS 全局语法、DOM id 契约）
   - `cargo test left_panel`、`cargo test menu`、`cargo test hybrid`、`cargo test settings::agents`、`cargo test settings::service`
   - 全量 `cargo test`
2. **人工交互验收（用户执行 `cargo run` 验证）**：
   - 左侧 Agents 条目不再显示 `[⇄]`，第 2 行长标题可完整展示；
   - 绑定 Prompt 后，单击聚焦 Agent、双击 400ms 内快速打开绑定 Prompt，左侧 Agent 名称变为亮紫（已退出条目变为柔和灰紫）；
   - Agents 右键菜单精简为 5~7 项，`Sync prompt` 位于第 1 项；
   - Hybrid `@` 面板可见 `opencode`、`codex`、`claude`、`agy` 4 个外部 Agent，缺适配器时清晰提示去 `Settings → Agents` 安装；
   - 打开 Web Settings → `Agents` Tab：秒开显示本机版本，异步回填远端最新版；点击安装 `codex-acp` / 更新 `codex` 可看到实时日志与取消按钮，完成后无需重启 TUI，Hybrid `@` 面板立刻识别 `codex` 为就绪态且可正常委派（有新版本也不阻塞）。

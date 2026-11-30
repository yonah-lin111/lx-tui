# Hook 指定工具配置、写前工作区自动切换与 Panel 右上角路径：执行任务清单

> 对应设计文档：`docs/feature/lx-hook-tools-write-cwd-and-panel-path/design.md`
> 执行前提：**需经用户审核确认 `design.md` 与 `task.md` 后方可执行**
> 并行协作策略：三大模块（M1 Hook 指定工具 / M2 写前工作区切换 / M3 Panel 右上角路径）代码边界高度解耦，按需委派最多 **3 个并行 subagent**（`explore` 只读检索 / `simple-task` 简单执行 / `complex-task` 复杂核心逻辑），每阶段完成后精确跑受影响单测，最终统一执行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings` 与受影响模块 `cargo test`。

---

## Phase 1：模块一（M1）— Hook 支持对指定工具添加 Hook

> 预计委派策略：后端 Rust（M1.1–M1.2）与前端 Web 资源（M1.3）可串行或拆分为 `simple-task`；与 M2/M3 可并行推进。

### Task 1.1：修复 `HookMatcher` 带连字符工具名精确匹配
- **修改文件**：`src/chat/hooks/matcher.rs`（及同文件/子模块单测）
- **核心改动**：
  - `HookMatcher::parse` 将精确匹配字符集扩展为 `ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '|')`，确保 `mcp__codebase-memory-mcp__search_graph` 等工具名走 `HookMatcher::Exact` 而非未锚定 `Regex`；
  - 验证正则元字符（`.`、`*`、`^`、`$`、`[`、`?`、`+`）仍走 `HookMatcher::Regex`。
- **单测验收**：
  - `mcp__my-srv__read` 仅匹配 `mcp__my-srv__read`，**不**误匹配 `mcp__my-srv__read_file`；
  - `write|edit|mcp__my-srv__run-cmd` 精确命中三者，不命中 `write_stdin`；
  - `^mcp__github__.*` 走正则并正常匹配。

### Task 1.2：`GET /api/hooks` 暴露内置工具与 MCP 工具清单
- **修改文件**：`src/settings/service/hooks.rs`（及 `src/settings/service/hooks/tests.rs` 或对应单测）
- **核心改动**：
  - 新增 `AvailableHookToolsView { builtin, mcp_servers, mcp_tools }`；
  - `builtin` 从 `crate::chat::tools::available_tools()` 动态派生，附 `category` 与 `aliases`（来自 `tool_matcher_candidates`）；
  - `mcp_servers` 来自当前项目/全局已启用 MCP 配置，`mcp_tools` 来自 `crate::mcp::global_manager()` 已缓存工具快照（零网络 IO）；
  - 在 `get_hooks` JSON 载荷中增加 `"availableTools"` 字段。
- **单测验收**：
  - `GET /api/hooks` 返回的 `availableTools.builtin` 包含全部 20 个内置工具（含 `write`/`edit`/`change_directory`/`exec_command`/`hybrid_agent`），且数量与 `available_tools().len()` 一致；
  - `PUT /api/hooks/user` 与 `POST /api/hooks/validate` 对 `write|edit`、`mcp__srv-a__tool` 校验通过。

### Task 1.3：Web 设置页可视化指定工具选择器 + 同组拆组 + i18n
- **新增文件**：`assets/settings_hooks_tools.js`
- **修改文件**：
  - `src/settings/service/page.rs`（注册 `/settings_hooks_tools.js` 静态路由）
  - `assets/web.html`（引入 `settings_hooks_tools.js`，增加 `#hook-tool-picker` 三态切换 + 过滤 + 芯片容器）
  - `assets/settings_hooks.js`（接入工具选择器状态同步、反向解析、只读态禁用、以及多 handler 同组修改 `matcher` 时自动拆组）
  - `assets/settings.css`（新增 `.hooks-tool-picker` / `.hooks-tools-chips` / `.hooks-tool-chip` 等样式，遵循无构建变量体系）
  - `assets/i18n_dict.js`（补齐新增英文 UI 文案的中文字典映射）
- **核心改动**：
  - 事件为 `PreToolUse` / `PostToolUse` / `PermissionRequest` 时展示三态切换：`All tools (*)` / `Specific tools` / `Custom regex`；
  - `Specific tools` 按分类渲染内置工具 + MCP 服务器通配（`mcp__<server>__.*`）与具体 MCP 工具芯片，支持搜索过滤、点击切换与一键清空；选中结果排序去重写入 `group.matcher`（如 `edit|write`）；
  - 既有配置打开编辑时自动反解为对应模式（含正则/未知表达式无损回落至 `Custom regex`）；
  - 非工具类 matcher 事件（`SessionStart`/`PreCompact`/`SubagentStart` 等）隐藏工具选择器并展示对应事件的 placeholder 提示；
  - `repo` 只读层芯片与模式切换按钮全部禁用；
  - 修改多 handler 共享 `MatcherGroup` 的 `matcher` 时自动拆出新组，不污染同组其他 Hook。
- **单测验收**：
  - `src/settings/service/` 页面资源测试验证 `/settings_hooks_tools.js` 200 返回且 `web.html` 引用正确；
  - Node 语法检查（`node --check assets/settings_hooks_tools.js assets/settings_hooks.js`）通过。

### Task 1.4：TUI `/hooks` 面板优化工具目标展示
- **修改文件**：`src/ui/main_content/lx/slash_hooks.rs`（及 `src/ui/main_content/lx/tests/hook_events.rs`）
- **核心改动**：
  - 对 `PreToolUse` / `PostToolUse` / `PermissionRequest` 事件，把 `matcher: write|edit` 格式化为更易读的 `tools: write, edit`（无 matcher 或 `*` 显示 `tools: *`）；非工具事件维持 `matcher: ...`。
- **单测验收**：
  - 更新/补充 `hook_events.rs` 测试验证指定工具 Hook 在 `/hooks` 面板中的标签显示。

---

## Phase 2：模块二（M2）— 写工具调用前工作区感知与自动切换（防重输）

> 预计委派策略：复杂核心链路，建议由 `complex-task` subagent 负责 M2.1–M2.4（或分两步：先完成 `tools` 底层纯函数 + `sandbox_gate`，再接 `agent_loop` + `event` + `exec`）。

### Task 2.1：工作区单焦点边界检测与相对路径重定位（纯函数）
- **修改文件**：`src/chat/tools/cwd.rs`（及 `src/chat/tools/cwd/tests.rs`）
- **核心改动**：
  - 新增 `find_git_checkout_root(path: &Path) -> Option<PathBuf>`（纯文件系统向上查找 `.git` 目录或文件，零 subprocess）；
  - 新增 `is_system_temp_path(path: &Path) -> bool`；
  - 新增 `WorkspaceWriteCheck { InsideActiveWorkspace, ExemptTempDir, NeedsSwitch { suggested_root, nested_git_checkout } }` 与 `check_write_workspace_boundary(cwd: &Path, target: &Path) -> WorkspaceWriteCheck`；
  - 新增写工具目标抽取与重定位函数：
    - `extract_write_or_edit_targets(tool_name: &str, arguments_json: &str, cwd: &Path) -> Option<Vec<PathBuf>>`；
    - `relocate_write_or_edit_arguments(tool_name: &str, arguments_json: &str, old_cwd: &Path, new_cwd: &Path) -> Option<String>`（同时处理 `write.path`、`edit.patch` 四类 hunk 路径与 `edit.read_versions` 的键重定位）。
- **单测验收**：
  - 主仓库内写普通文件 → `InsideActiveWorkspace`；
  - 主仓库内写 `.worktrees/feat/src/a.rs`（含不存在的子目录）→ `NeedsSwitch { suggested_root: .../.worktrees/feat, nested_git_checkout: true }`；
  - worktree 内写主仓库文件 → `NeedsSwitch { suggested_root: <main_repo> }`；
  - 写 `/tmp/foo.txt` → `ExemptTempDir`；
  - 写外部非 git 目录的新文件 → `NeedsSwitch { suggested_root: <nearest_existing_parent> }`；
  - 相对路径重定位：`write` 与 `edit`（含 `Move to:` 与 `read_versions`）在 `old_cwd -> new_cwd` 切换后仍精确指向同一物理文件。

### Task 2.2：收紧 `sandbox_gate.rs` 兜底防线 + 强化模型提示词与 Schema
- **修改文件**：
  - `src/chat/tools/sandbox_gate.rs`（及 `src/chat/tools/sandbox_gate/tests.rs`）
  - `src/chat/tools/schema.rs`
  - `src/chat/prompt.rs`
- **核心改动**：
  - `sandbox_gate::ensure_writable_resolved` 在 `ReadOnly` 检查之后统一调用 `check_write_workspace_boundary(&ctx.cwd, candidate)`，阻断所有绕过切目录直接写入嵌套 worktree / 子仓库 / 外部目录（含 `extra_writable_roots`）的行为，并在错误信息中携带 `suggested_root`；
  - 更新 `write` 与 `edit` 的工具描述（英文），明确嵌套 worktree/跨目录写入需先 `change_directory`；
  - `PROMPT_VERSION` 递增为 `"lx-23"`，在 `# Tools` 段补充嵌套 worktree 属于独立工作区的英文说明，确保长度上限测试全部通过。
- **单测验收**：
  - `sandbox_gate` 单测覆盖 `WorkspaceWrite` 与 `DangerFullAccess` 均禁止不切目录直接写 `.worktrees/*` 与外部 `writable_roots`，同时放行 `/tmp` 与当前 checkout 内文件；
  - `chat::prompt` 单测（含长度与 `PROMPT_VERSION` 测试）全部通过。

### Task 2.3：`agent_loop` 写前自动切换与重定位衔接（零重输核心）
- **修改文件**：
  - `src/chat/agent_loop/mod.rs`（新增 `ChangeDirectoryTrigger`，在 `AgentHostRequest::ChangeDirectory` / `AgentHost::change_directory` 透传，在工具派发处插入写前预检调用）
  - `src/chat/agent_loop/cwd_switch.rs`（新增 `PreWriteSwitchOutcome` 与 `maybe_auto_switch_for_write`）
  - `src/chat/agent_loop/tests.rs` & `src/chat/agent_loop/tests/cwd_switch.rs`
- **核心改动**：
  - 在 `PreToolUse` Hook 之后、`execute_tracked_sandboxed` 之前拦截 `write` / `edit`；
  - `ReadOnly` 模式或无 `change_directory` 工具面（子 Agent）直接跳过自动切换，交由 `sandbox_gate` 硬拒；
  - 提取全部写目标并逐一校验 `check_write_workspace_boundary`：
    - 若需要切换且唯一归属一个目标工作区 → 调用 `host.change_directory(..., ChangeDirectoryTrigger::AutoBeforeWrite { tool_name })`；
    - 收到 `Moved { from, to, sandbox_plan }` → 热更新 `context.set_cwd(to)`、`executor.update_sandbox_plan(sandbox_plan)`，对 `call.arguments_json` 执行相对路径重定位，然后**直接执行本次 `write`/`edit`**，并在模型可见输出尾部附加一行英文自动切换提示；
    - 收到 `Rejected` → 直接返回拒绝失败（不写盘）；
    - 收到 `Cancelled` → 结算 `Cancelled` 并中断本轮；
    - 单次 `edit` 跨 2+ 不同工作区（或混合当前 + 外部）→ 直接返回明确 `SandboxDenied` 错误。
- **单测验收**：
  - 模型直接调 `write` 写 `.worktrees/feat/src/a.rs`（含相对路径与绝对路径）→ 自动触发一次 `AutoBeforeWrite` 目录切换 + 当场写入成功（模型无需重输！）；
  - 模型直接调 `edit`（带 `read_versions`）修改外部已读文件 → 自动切换并成功落盘；
  - `PreToolUse` 拦截 `write` 时，**不**触发目录切换；
  - `ReadOnly` 模式 / 子 Agent `Executor` / 跨两仓库单次 `edit` / 用户拒绝审批 → 均拒绝写入且不改目录。

### Task 2.4：事件层与无头 `exec` 宿主支持 `AutoBeforeWrite` 落库留卡
- **修改文件**：
  - `src/chat/agent/cwd_switch.rs`（新增 `render_auto_cwd_switch_update` 英文注入文本）
  - `src/event/chat/cwd_switch.rs`（处理 `ChangeDirectoryTrigger::AutoBeforeWrite`：审批理由兜底、落库 `CwdSwitchSource::User` + 非空 `injected_prompt`，使时间线立即展示 `◆ Working directory` 系统提示卡并完整支持 `/resume`/`/fork`/`/rewind`）
  - `src/event/chat/host.rs` & `src/event/mod.rs`（透传 `trigger` 字段）
  - `src/chat/agent/exec/cwd_switch.rs` & `src/chat/agent/exec/runner.rs`（无头模式同步透传 `trigger`：免批自动切、外部需批直接拒）
- **单测验收**：
  - `event/chat/tests/cwd_switch.rs`：
    - 同仓库 worktree 写前自动切换 → 免弹窗自动落库 `agent_cwd_switch`、时间线可见 `◆ Working directory`、随后写入成功；
    - 外部仓库写前自动切换 → 弹出 `Directory switch approval` 面板，批准后落库留卡并当场写入刚才的内容；拒绝后不切目录不写盘；
    - `/rewind` 回滚到自动切换前 → `agent_session.cwd` 精确还原、时间线卡片同步清除。

---

## Phase 3：模块三（M3）— 路径移至 Panel 容器右上角（全 Agent + 中间省略）

> 预计委派策略：与 M1/M2 无文件冲突，可由独立 `simple-task` / `complex-task` subagent 并行实现。

### Task 3.1：`OSC 777;lx-cwd` 协议与嵌套模式状态标志
- **修改文件**：
  - `src/app/state.rs`（新增 `pub nested_in_tui: bool`，默认 `false`）
  - `src/terminal/mod.rs`（`ClearWatcher` 解析 `OSC 777;lx-cwd;<path|none>`，`Terminal` 存储 `lx_cwd: Option<PathBuf>`，新增 `lx_cwd()` / `clear_lx_cwd()`，退备用屏自动清空）
  - `src/event/standalone.rs`（启动时写入 `state.nested_in_tui = is_nested_lx_pane()`；主循环新增 `sync_cwd_osc`、退出新增 `reset_cwd_osc`）
  - `src/app/update/pane/runtime.rs`（`mark_pane_exited` 与切换非 Lx Agent 时调用 `pane.terminal.clear_lx_cwd()`）
  - `src/event/session.rs`（`poll_process_cwds` 优先读取 `pane.terminal_agent_pid` cwd，失败回退 shell PID）
- **单测验收**：
  - `src/terminal/tests.rs`：`OSC 777;lx-cwd;/abs/path` 捕获、非法控制字符/超长丢弃、`none` 清空、退备用屏清空；
  - `src/event/standalone/tests.rs`：`next_cwd_osc_sequence` 去重、切换路径发射、切入 AiWeb/退出发射 `none`。

### Task 3.2：Panel 顶边框右上角全 Agent 路径展示与中间省略
- **修改文件**：
  - `src/ui/main_content/panes.rs`
  - `src/ui/main_content/lx.rs`（`render_with_paste_items` / `build_with_paste_items` / `build_chat` 接收 `show_input_cwd: bool`，嵌套模式传 `false` 不再画输入框左上角路径）
  - `src/ui/standalone.rs`（传入 `!state.nested_in_tui`）
  - `src/ui/tests.rs` & `src/ui/main_content/lx/tests/`（同步更新原有 `agent:xxx` 与输入框路径断言）
- **核心改动**：
  - `panes.rs` 取消 `agent:xxx` 绘制，改为在 `pane.kind == PaneKind::Terminal && pane.agent.is_some()` 时绘制 `~` 缩写后的纯路径：
    - `AgentKind::Lx` 优先 `pane.terminal.lx_cwd()`，回退 `pane.cwd` / `workspace_cwd`；
    - 其他 Agent（`claude`/`codex`/`opencode`/`agy`）优先 `pane.cwd`，回退 `workspace_cwd`；
  - 实现 `top_border_budgets`（标题保底 12 上限 36，右侧路径优先争取最多 28，超宽统一走 `text::ellipsize_middle`，不足 `12 + 1 + 6` 隐藏路径）；
  - 未切离工作区用 `style::border_label_value()`，切离工作区（纯内存 `roots::paths_equal` 比较，零磁盘 IO）用 `style::lx_cwd_switched()`；
  - 纯 shell 窗格（`pane.agent.is_none()`）右上角维持留空；
  - 外部独立终端运行 `lx`（`nested_in_tui == false`）时，输入框左上角仍自动回退显示路径。
- **单测验收**：
  - `panes.rs` 单测覆盖：
    - `lx` 窗格显示 `lx_cwd`（覆盖旧 `agent:lx-*`），切离工作区后应用 `lx_cwd_switched()` 青色样式；
    - `claude`/`codex`/`opencode` 窗格右上角显示 `pane.cwd`（不再出现 `agent:claude`）；
    - 普通 shell 窗格右上角保持空白；
    - 超长路径走 `ellipsize_middle` 中间省略且保留头尾；
    - 窄窗格（如 48 列）同时有长标题与长路径时按预算均衡分配；极端窄窗格（如 16 列）隐藏路径保标题、不越界；
  - `lx/tests/` 单测覆盖：嵌套模式（`show_input_cwd = false`）输入框顶边框左侧无路径，独立模式（`show_input_cwd = true`）保留回退路径。

---

## Phase 4：文档同步与精确验收

### Task 4.1：同步项目规范文档
- **修改文件**：`docs/standards/tui-design-requirements.md`
- **改动**：将窗格右上角 `agent:<模式>` 同步更新为“Agent 窗格顶边框右上角显示当前路径（`~` 缩写 + `ellipsize_middle` 中间省略，切离工作区高亮；嵌套 `lx` 经 `OSC 777;lx-cwd` 同步，纯外部独立终端回退到输入框左上角）”。

### Task 4.2：验证与自检（按项目规范执行）
1. 格式化检查：`cargo fmt --check`
2. 静态检查：`cargo clippy --all-targets -- -D warnings`
3. 前端语法检查：`node --check assets/settings_hooks_tools.js assets/settings_hooks.js`
4. 精确单元测试：
   - `cargo test chat::hooks::matcher`
   - `cargo test settings::service::hooks`
   - `cargo test chat::tools::cwd`
   - `cargo test chat::tools::sandbox_gate`
   - `cargo test chat::agent_loop::tests::cwd_switch`
   - `cargo test event::chat::tests::cwd_switch`
   - `cargo test terminal::tests`
   - `cargo test event::standalone::tests`
   - `cargo test ui::main_content::panes`
   - `cargo test ui::main_content::lx`
   - `cargo test ui::tests`
5. 行数审计：核查所有修改/新增生产文件均 ≤ 1000 行（且无生产 `unwrap()`/`expect()`、无中文泄漏到 TUI/Web 界面、无渲染层 IO）。
6. 最终汇总改动、风险与建议用户运行的 `cargo run` 手动 TUI 体验验收步骤。

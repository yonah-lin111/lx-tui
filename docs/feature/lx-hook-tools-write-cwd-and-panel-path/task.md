# Hook 指定工具配置、写前工作区自动切换与 Panel 右上角路径：执行任务清单

> 对应设计文档：`docs/feature/lx-hook-tools-write-cwd-and-panel-path/design.md`
> 审查报告：`docs/feature/lx-hook-tools-write-cwd-and-panel-path/review.md`
> 状态：**Phase 1–5 全部完成（含 P1–P3 Review 修复），待用户运行 `cargo run` 验收后合并**

---

## Phase 1：模块一（M1）— Hook 支持对指定工具添加 Hook

### Task 1.1：修复 `HookMatcher` 带连字符精确匹配与混合通配语义
- **状态**：[x] 已完成
- **修改文件**：`src/chat/hooks/matcher.rs`、`src/chat/hooks/mod.rs`、`src/config/hooks/discovery.rs`、`src/chat/hooks/tests/matcher.rs`
- **核心改动**：
  - [x] 新增 `is_exact_tool_name` 与 `pub fn is_exact_tool_pattern`（支持 `[A-Za-z0-9_-|]`），并由 `discovery.rs` 与 `slash_hooks.rs` 共同复用；
  - [x] 新增 `HookMatcher::Mixed { exact, regex }` 与 `split_top_level_alternations`，确保 `write|mcp__srv__.*` 混选时 `write` 仍走严格精确匹配、`mcp__<server>__.*` 按 `^(?:...)$` 锚定、复杂正则（如 `^(foo|bar)$`）不被误拆。
- **单测验收**：
  - [x] `mcp__my-srv__read` 精确命中，不误命中 `mcp__my-srv__read_file`；
  - [x] `write|mcp__srv-a__.*` 不误命中 `write_stdin` 或 `other_mcp__srv-a__read`；
  - [x] `search|mcp__srv-a__.*` 不误命中 `web_search`。

### Task 1.2：`GET /api/hooks` 暴露内置工具与已信任 MCP 工具清单
- **状态**：[x] 已完成
- **修改文件**：`src/settings/service/hooks.rs`、`src/mcp/manager.rs`、`src/settings/service/tests/hooks.rs`
- **核心改动**：
  - [x] 新增 `AvailableHookToolsView { builtin, mcp_servers, mcp_tools }`，`builtin` 从 `available_tools()` 动态派生；
  - [x] `mcp_servers` 与 `mcp_tools` 仅对 `proj.trusted == true` 的项目读取项目级配置与 `cached_snapshot`（零网络 IO），杜绝未信任仓库泄露。
- **单测验收**：
  - [x] `GET /api/hooks` 返回全部 20 个内置工具；
  - [x] `hooks_api_lists_enabled_mcp_servers_without_disabled_or_untrusted_ones` 真实覆盖已禁用与未信任项目的 MCP 过滤。

### Task 1.3：Web 设置页可视化指定工具选择器 + 拆组同步 + Glass/i18n
- **状态**：[x] 已完成
- **新增文件**：`assets/settings_hooks_tools.js`
- **修改文件**：`src/settings/service/page.rs`、`assets/web.html`、`assets/settings_hooks.js`、`assets/settings.css`、`assets/theme.css`、`assets/i18n_dict.js`、`docs/standards/html-assets.md`
- **核心改动**：
  - [x] 工具类事件三态选择器（`All tools (*)` / `Specific tools` / `Custom regex`）、分类芯片过滤、双向解析与别名映射提示；
  - [x] `*` 与空值归一化防无谓拆组、多 handler 共享 `MatcherGroup` 修改 `matcher` 自动拆组，并通过 `remapHooksStateEntriesAfterEdit` 同步维护 `hooksState.entries` 下标与开关；
  - [x] `repo` 只读态禁用全部控件（含 `#hook-tools-filter`），补充 Glass 主题胶囊/毛玻璃样式并同步 `html-assets.md`。
- **单测验收**：
  - [x] `tests/web_assets/*` 与 `node --check` 全部通过（含 `write|mcp__srv-a__.*`、拆组/移动/删除后 `entryForRef` 保真与只读过滤禁用验证）。

### Task 1.4：TUI `/hooks` 面板优化工具目标展示
- **状态**：[x] 已完成
- **修改文件**：`src/ui/main_content/lx/slash_hooks.rs`、`src/ui/main_content/lx/tests/hook_events.rs`
- **核心改动**：
  - [x] 复用 `is_exact_tool_pattern`，按 `UnicodeWidthStr::width` 计入 `"tools: "` 前缀与 `, +N` 预算（上限 36 列）展示友好标签。

---

## Phase 2：模块二（M2）— 写工具边界、写前自动切换与读写增强

### Task 2.1：工作区单焦点边界检测与相对路径重定位（纯函数）
- **状态**：[x] 已完成
- **修改文件**：`src/chat/tools/cwd.rs`、`src/chat/tools/cwd/tests.rs`
- **核心改动**：
  - [x] 实现 `find_git_checkout_root`、`is_system_temp_path`、`check_write_workspace_boundary`；
  - [x] 实现 `extract_write_or_edit_targets`、`relocate_write_or_edit_arguments` 与 `AUTO_CD_CALL_ID_PREFIX`。

### Task 2.2：收紧 `sandbox_gate.rs` 兜底防线 + `ReadRegistry` 刷新与 `edit` 定位引擎增强
- **状态**：[x] 已完成
- **修改文件**：`src/chat/tools/sandbox_gate.rs`、`src/chat/tools/read_version.rs`、`src/chat/tools/write.rs`、`src/chat/tools/edit.rs`、`src/chat/tools/edit/locate.rs`、`src/chat/tools/schema.rs`、`src/chat/prompt.rs` 及对应子模块测试
- **核心改动**：
  - [x] `sandbox_gate::ensure_writable_resolved` 仅对 `logical` 做单焦点工作区边界判定（避免外部授权符号链接与 `resolved` 互弹死锁），沙箱策略仍同时护航 `logical_entry` 与 `resolved_target`；
  - [x] `write`/`edit`（`Add`/`Update`/`Update+Move`/`Delete`）提交后在锁内刷新/移除 `ReadRegistry`，`read_version`/`read_versions` 改为可选参数（显式传入时仍校验）；
  - [x] 拆分 `edit/locate.rs`，实现正序优先 + 乱序独立 hunk 回退（不重叠校验 + 多尾插声明顺序保留）+ 四级安全匹配（`Exact` → `Rstrip` → `TrimBoth` → `NormalizedUnicode`）+ 可操作失配提示；
  - [x] `PROMPT_VERSION` 递增至 `"lx-23"`，同步更新 `schema.rs` 描述。

### Task 2.3：`agent_loop` 写前自动切换、内联卡与重定位护栏
- **状态**：[x] 已完成
- **修改文件**：`src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/cwd_switch.rs`、`src/chat/agent_loop/tool_batch.rs`、`src/chat/context/mod.rs`、`src/chat/agent_loop/tests/cwd_switch.rs`、`src/chat/context/tests/tools.rs`
- **核心改动**：
  - [x] `maybe_auto_switch_for_write` 在 `PreToolUse` 之后拦截，生成 `auto-cd:<parent_call_id>` 合成 `change_directory` 工具卡并执行 D3 授权与热更新；
  - [x] `Moved` 后若 `relocate_write_or_edit_arguments` 失败直接拒绝写入，混合多工作区拒绝提示附带冲突路径摘要；
  - [x] `context/mod.rs::replay_pair` 跳过 `auto-cd:` 工具记录，避免模型上下文重复。

### Task 2.4：事件层、UI 排序与无头 `exec` 宿主支持 `AutoBeforeWrite`
- **状态**：[x] 已完成
- **修改文件**：`src/chat/agent/cwd_switch.rs`、`src/event/chat/cwd_switch.rs`、`src/event/chat/host.rs`、`src/event/chat/tool_calls.rs`、`src/chat/agent/exec/cwd_switch.rs`、`src/chat/agent/exec/runner.rs`、`src/app/state/lx/chat/steps.rs`、`src/app/state/lx/chat/stream.rs`、`src/app/update/chat/mod.rs` 及对应测试
- **核心改动**：
  - [x] `AutoBeforeWrite` 落库 `CwdSwitchSource::Tool` + 英文 `injected_prompt`（由 `replay_pair` / `<system-update>` 注入），时间线经 `display_step_indices` 在父写工具前渲染内联 `■ Change directory` 卡片（不重复画 `◆ Working directory`）；
  - [x] 完整覆盖免批 worktree、外部目录审批、拒绝、取消与 `/rewind` 回滚测试。

---

## Phase 3：模块三（M3）— 路径移至 Panel 容器右上角（全 Agent + 层级折叠）

### Task 3.1：`OSC 777;lx-cwd` 协议、嵌套标志与菜单对齐
- **状态**：[x] 已完成
- **修改文件**：`src/app/state.rs`、`src/terminal/mod.rs`、`src/event/standalone.rs`、`src/app/update/pane/runtime.rs`、`src/event/session.rs`、`src/app/update/menu/mod.rs`、`src/app/update/workspace.rs` 及对应测试
- **核心改动**：
  - [x] 新增 `nested_in_tui`、`sync_cwd_osc`、`reset_cwd_osc(bool)`；
  - [x] `ClearWatcher` 兼容含 `;` 路径拼接与绝对路径校验，退出备用屏/退场/切换非 Lx Agent 自动清空；
  - [x] `Copy path` 与 `Sync workspace` 对 `AgentKind::Lx` 同步优先读取 `terminal.lx_cwd()`。

### Task 3.2：Panel 顶边框右上角全 Agent 路径展示、`compact_path_middle` 与回退
- **状态**：[x] 已完成
- **修改文件**：`src/ui/main_content/panes.rs`、`src/ui/text/workspace.rs`、`src/ui/text.rs`、`src/ui/main_content/lx.rs`、`src/ui/standalone.rs`、`src/ui/right_panel/web.rs`、`src/ui/tests.rs`、`src/ui/text/tests.rs`、`src/ui/main_content/lx/tests/input_cwd.rs`、`src/ui/standalone/tests.rs`
- **核心改动**：
  - [x] 所有 Agent 窗格（`lx`/`claude`/`codex`/`opencode`/`agy`）右上角替换为纯路径，宽窗格封顶 `MAX_PATH_WIDTH = 36` 并经 `compact_path_middle` 按目录层级折叠（保留根前缀与末段，极窄退化 `12 / 28 / 6`），普通 shell 窗格保持空白；
  - [x] `lx.rs` 抽取共用 `draw_local_input_top_labels`，嵌套模式隐藏输入框左上角路径，外部独立终端保留回退（含切离青色与窄宽隐藏测试）。

---

## Phase 4–5：规范同步、Code Review 与 P1–P3 修复验收

- [x] 同步 `docs/standards/tui-design-requirements.md` 与 `docs/standards/html-assets.md`；
- [x] 拆分子模块 `tests/web_assets/{main,hooks,i18n,openclaw,glass}.rs`，全部测试文件 ≤ 1500 行、生产文件 ≤ 1000 行；
- [x] 完成 `docs/feature/lx-hook-tools-write-cwd-and-panel-path/review.md` 并闭环全部 P1（1 项）、P2（7 项）及高价值 P3（P3-1 ~ P3-6）修复；
- [x] 最终验证：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`node --check`、`cargo test --test web_assets` 与全量受影响 `--lib` 套件全部通过。

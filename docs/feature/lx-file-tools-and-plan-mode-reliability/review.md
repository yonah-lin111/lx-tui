# 代码评审报告：`lx` 文件读写工具可靠性与 Plan 模式能力/配置升级 (`review.md`)

- **评审日期**：2026-12-22
- **评审分支**：`feat/lx-file-tools-and-plan-mode-reliability`（基线 `dev` `9b0d77bc`）
- **评审方式**：3 路并行只读 `explore` subagent 分域审查（文件工具与 CAS 域、Plan 模式与 UI 域、Web 设置页与文档一致性域）
- **安全基线核查**：
  - 生产代码新增 diff 零 `unwrap()` / `expect()`；
  - 全部新增单元测试均在外部 `tests.rs` / `tests/` 编写；
  - `assets/settings_plan.js` 零 `.innerHTML`（无 XSS 注入面）；
  - `/api/plan-mode` 具备 token + 同源校验与 `0600` 原子落盘；
  - `inspect_command` 强制套用 OS 只读沙箱（`writable_roots = []`、禁网）。

---

## 缺陷总览（按 P0 → P3 排序）

| 编号 | 级别 | 关键点 | 涉及位置 | 状态 |
|---|---|---|---|---|
| — | **P0** | 无（未发现崩溃、数据丢失、XSS 或沙箱逃逸级缺陷） | — | — |
| `P1-1` | **P1** | `glob` 使用 `WalkBuilder::overrides` 导致 `.gitignore`/`.ignore` 失效，且未过滤目录/悬空符号链接 | `src/chat/tools/glob.rs` | 待修复 |
| `P1-2` | **P1** | `glob` 会话重载丢结果与计数，`/resume` 遗漏 `seed_known_paths` | `src/app/state/lx/chat/{tool_view.rs,steps.rs,steps/summary.rs}`、`src/event/chat/stream_start.rs` | 待修复 |
| `P1-3` | **P1** | `glob` 实时卡片与合并组仍显示 `Search` 且每行带 `:0: ` 伪行号 | `src/ui/main_content/lx/history/tool/{search.rs,group.rs}` | 待修复 |
| `P1-4` | **P1** | Plan 模式 `change_directory` 切目录后未清空旧工作区的 `plan_bound_docs` | `src/event/chat/cwd_switch.rs` | 待修复 |
| `P1-5` | **P1** | 冷启动 MCP 预热 `replace_mcp_snapshot` 未按 `PlanModeConfig` 过滤 | `src/chat/agent_loop/context.rs` | 待修复 |
| `P1-6` | **P1** | Daemon `engine.rs` 与跨进程 `config_reload` 未加载/热重载 `config/plan_mode.json` | `src/daemon/coordinator/engine.rs`、`src/event/config_reload/mod.rs` | 待修复 |
| `P1-7` | **P1** | `#view-plan` 滚动修复导致 `settings/service/tests/page.rs:1199` 旧 CSS 断言失效 | `src/settings/service/tests/page.rs` | 待修复 |
| `P2-1` | **P2** | `read_large_file_slice` 1 MiB 按字节截断可能切断多字节 UTF-8 误报 `NotUtf8` | `src/chat/tools/read.rs` | 待修复 |
| `P2-2` | **P2** | `apply_patch` 尾空行重试无条件 `pop()` `new_lines` 且未限定 EOF | `src/chat/tools/edit/locate.rs` | 待修复 |
| `P2-3` | **P2** | `require_write_eligibility` 对 0 字节文件在 CAS 查表前提前放行 | `src/chat/tools/read_version.rs` | 待修复 |
| `P2-4` | **P2** | `inspect_command` 捆绑短旗标绕过黑名单、BSD `find` 前置旗标漏识别、`resolve_trusted_program` 未排除外部 `effective_cwd`、`diff --from-file` 误拒 | `src/chat/tools/inspect_command.rs` | 待修复 |
| `P2-5` | **P2** | `close_agent` 幂等早退漏查非运行态后代，且已完成子代理输出误导文案 `"It produced no report."` | `src/event/chat/subagent/mod.rs`、`src/chat/tools/output/subagent.rs` | 待修复 |
| `P2-6` | **P2** | Web `Plan Mode` 页缺 13 条后端文案中文翻译、`#plan-status` 报错后切语言被覆盖、`inspect_command` 说明文案过期 | `assets/{i18n_dict.js,settings_plan.js,web.html}` | 待修复 |
| `P2-7` | **P2** | `settings_plan.js` 缺少 `hasOwnProperty` 防护、斜杠校验与后端不一致、保存后未主动 `refreshActionBars()` | `assets/settings_plan.js` | 待修复 |
| `P2-8` | **P2** | `GET /api/plan-mode` 在 linked worktree 缺 `resolve_repo_root` 回退，且缺未信任项目隔离单测 | `src/settings/service/plan_mode.rs`、`src/settings/service/tests/plan_mode.rs` | 待修复 |
| `P3-1` | **P3** | `to_result_json` 未持久化 `offset_past_eof`/`large_file_slice`/`skipped_noops`/`external_change_warning` | `src/chat/tools/output.rs`、`src/chat/tools/output/file.rs` | 待修复 |
| `P3-2` | **P3** | `render_plan_mode_context_with_tools` 与 `EXPLORER_PROMPT` 漏列 `glob` / `change_directory` / `inspect_command` | `src/chat/work_mode.rs`、`src/chat/agent/prompts.rs` | 待修复 |
| `P3-3` | **P3** | `design.md` / `task.md` 未同步后续演进（`glob`、OS 沙箱黑名单、`change_directory` 默认启用、`lx-28` 与完成状态） | `docs/feature/lx-file-tools-and-plan-mode-reliability/{design.md,task.md}` | 待修复 |

---

## 详细原因分析

### P1（高优先级）

- **`P1-1`（`glob.rs` `.gitignore` 失效与符号链接过滤）**：`ignore` crate 中 `WalkBuilder::overrides(...)` 优先级高于 `.gitignore`/`.ignore`，正向模式会直接短路放行被忽略文件（如 `target/`、`node_modules/`）。应取消 `walk_builder.overrides(...)`，改为在遍历循环内对相对路径调用 `overrides.matched(rel, false).is_whitelist()`（与 `search.rs` 一致），拒绝纯 `!` 否定模式，并仅保留 `std::fs::metadata(&p)` 确认为文件的条目（排除目录软链与悬空软链），同时修复 `files_scanned` 计数口径。
- **`P1-2`（`glob` 重载与 `/resume` 丢失）**：`to_result_json` 写入 `{"tool":"glob","paths":[...]}`，但 `ToolDetailView::from_result_json`、`ToolSummary::absorb_result_json`、`rebuild_paths` 与 `stream_start.rs:seed_known_paths` 均未适配 `"glob"` / `"paths"`。
- **`P1-3`（`glob` TUI 渲染伪装成 `Search` 且带 `:0: `）**：`search.rs` 与 `group.rs` 对 `ToolDetailView::Search` 硬编码 `VERB_TOOL_SEARCH` 并无条件拼接 `{path}:{line}: `，导致 `glob` 单卡与合并组仍显示 `Search` 且每行末尾出现 `:0: `。
- **`P1-4`（Plan 切目录残留旧 `plan_bound_docs`）**：`change_directory` 现已在 Plan 模式默认开启，`commit_tool_move` 更新 `active_cwd` 时未清空 `plan_bound_docs`，导致旧工作区相对路径可能在新工作区命中同名文件。
- **`P1-5`（冷启动 MCP 注入绕过 `PlanModeConfig`）**：`ModelContext::replace_mcp_snapshot` 仍调用 `is_mcp_tool_read_only` 而非 `is_mcp_tool_allowed_in_plan`，与 `admission.rs` 策略漂移。
- **`P1-6`（Daemon 与 `config_reload` 未监听 `plan_mode.json`）**：`src/daemon/coordinator/engine.rs` 与 `src/event/config_reload/mod.rs` 均未加载/热重载 `config/plan_mode.json`，导致 Daemon 轮次和跨进程窗口无法感知 Settings 保存。
- **`P1-7`（`page.rs:1199` 旧 CSS 精确断言）**：`#view-plan` 加入滚动规则后需同步更新 `src/settings/service/tests/page.rs:1199` 断言。

### P2（中优先级）

- **`P2-1`（大文件 1 MiB 行截断 UTF-8 边界）**：`read_line_bounded` 在 1 MiB 字节处硬截断，多字节 UTF-8 跨边界会被 `from_utf8` 误报 `NotUtf8`，需在截断时回退 1–3 字节至完整字符边界。
- **`P2-2`（`apply_patch` 尾空行重试误删 `Add ""`）**：`locate.rs` 在剥离尾随空 `Remove` 行后仍无条件 `pop()` `trimmed_new`，应改用 `block_new_lines(&trimmed_block)` 并限定仅在 EOF（`pos + trimmed_old.len() == lines.len()`）生效。
- **`P2-3`（0 字节文件 CAS 顺序）**：`require_write_eligibility` 先放行 `bytes.is_empty()` 再查 `ReadRegistry`，被外部清空的已读文件会绕过 `StaleRead` 校验；应先查表再放行未登记空文件。
- **`P2-4`（`inspect_command` 边界加固）**：识别捆绑短旗标（`git branch -Dv`/`-dv`/`-mv`/`-cf`/`-uf`、`git -oout`、`file -bC`）；macOS BSD `find` 识别 `-E`/`-X`/`-d`/`-s`/`-x` 前置选项并保留有效 `--`；`resolve_trusted_program` 同步排除外部 `effective_cwd`；`validate_diff_args` 计入 `--from-file`/`--to-file`。
- **`P2-5`（`close_agent` 幂等后代与文案）**：早退前增加检查 `idle`/排队后代，且 `output/subagent.rs` 仅在原状态为 `running`/`idle` 时输出 `"It produced no report."`。
- **`P2-6` & `P2-7`（Web Plan Mode 国际化、错误态与边界）**：补全 13 条后端文案中文翻译；记录 `planModeLoadError` 防止切语言覆写；更新 `inspect_command` 过期文案；使用 `Object.prototype.hasOwnProperty.call`、`indexOf('/')` 对齐后端，并在 `savePlanMode()` 内主动 `refreshActionBars()`。
- **`P2-8`（`/api/plan-mode` linked worktree 回退与安全测试）**：`collect_mcp_servers` 在空快照时回退 `resolve_repo_root(&proj.root)`，并补齐未信任项目不泄露 MCP 单测。

### P3（低优先级）

- **`P3-1`**：`to_result_json` / `file.rs` 持久化 `offset_past_eof`、`large_file_slice`、`skipped_noops`、`external_change_warning`。
- **`P3-2`**：`render_plan_mode_context_with_tools` 补列 `glob` 与启用中的 `change_directory`；`EXPLORER_PROMPT` 补列 `glob` 与 `inspect_command`。
- **`P3-3`**：同步 `design.md` 与 `task.md` 状态及后续演进记录。

# Review 记录：Web 长文本 Markdown 编辑器、TUI 快捷面板改名与退出终端统计卡片

> 日期：2026-12-03
> 评审范围：`dev..HEAD`（`.worktrees/web-md-editor-panel-names-and-exit-summary` 全量改动）
> 结论：**P0 = 0；发现 6 项 P1 与 6 项 P2，已全部修复并通过回归测试，准备合入 `dev`**

---

## 1. Web Markdown 编辑器侧评审与修复

| 级别 | 位置 | 问题描述 | 修复方案 | 回归验证 |
| --- | --- | --- | --- | --- |
| **P1** | `assets/settings_md_editor.js:219-224` | `window` 捕获阶段 `scroll` 监听未豁免 `.md-editor-backdrop`，同步 `backdrop.scrollTop` 触发原生滚动事件会导致刚打开的快捷菜单闪退 | 在捕获 `scroll` 监听中豁免当前与已挂载编辑器的 `backdrop` 元素 | `tests/web_assets/md_editor.rs` 新增 `backdrop` 捕获滚动不关闭菜单、外部滚动关闭菜单断言 |
| **P1** | `assets/settings_md_editor.js:283-320` | 打开快捷菜单时未对 `ArrowDown`/`ArrowUp` 限制无修饰键（劫持 `Shift+ArrowDown/Up` 选区）；`keyup` 仅白名单校验，导致 `Cmd/Ctrl+A` 全选后菜单不关闭 | `ArrowDown`/`ArrowUp` 增加 `!shiftKey && !ctrlKey && !metaKey && !altKey`；新增 `select` 监听，且 `keyup` 对非纯导航键一律执行 `validateOpenMenuCursor()` | `tests/web_assets/md_editor.rs` 新增 `Shift+ArrowDown`、`Cmd+A`、`Ctrl+E` 选区/光标回归 |
| **P2** | `assets/settings_md_editor.js:122-177` | `applyMdTextEdit` 中 `execCommand` 若派发过过期 `input` 但最终回退 `setRangeText`，未重新派发 `input`，导致脏状态与字数统计滞后 | 计算 `needFallback = !applied || textarea.value !== expected`，在 `!sawInput || needFallback` 时重新派发 `input` 并确保 `suppressNextInput` 在 `finally` 中复位 | `tests/web_assets/md_editor.rs` 新增回退补发 `input` 与菜单抑制断言 |
| **P2** | `assets/settings.css:380`、`assets/theme.css:755`、`assets/settings_md_editor.js:26,125`、`assets/web.js:638` | Safari/WebKit 禁用态 `<textarea>` 可能透出原生文字重影；点击菜单非按钮区触发失焦；`mdConfirmMenuActive` 缺只读兜底；`hashchange` 切视图未关闭菜单 | 补充 `-webkit-text-fill-color: transparent`（保留 `::placeholder` 显式 `-webkit-text-fill-color: var(--muted)`）；`mousedown` `preventDefault()` 提升至 `mdMenuEl`；`mdConfirmMenuActive` 兜底校验 `disabled || readOnly`；`web.js::showView()` 调用 `mdCloseQuickMenu()` | `tests/web_assets/md_editor.rs` 新增静态 CSS/JS 契约与 `disabled`/`readOnly` 完整 VM 用例 |

---

## 2. Rust 统计 / DB / 退出卡片 / 面板改名侧评审与修复

| 级别 | 位置 | 问题描述 | 修复方案 | 回归验证 |
| --- | --- | --- | --- | --- |
| **P1** | `src/db/usage/exit_stats.rs:149-196, 240-263` | `exit_message_counts` 未过滤 `agent_session.source = 'native'` 与 `subagent_report_json IS NULL`，导致子代理 prompt、`/btw` 提问与合成汇报虚增 `turns`/`sessions`；`usage_sessions` 同样未排除子会话且在 `msg_sessions > 0` 时丢弃仅 `/compact` 会话 | 联查 `agent_session` 仅将 `source = 'native'` 且 `subagent_report_json IS NULL` 计入 `turns`/`sessions`，并以 `msg_sessions.max(usage.usage_sessions)` 合并原生会话数；同时全量保留子代理与 `/btw` 的 Token/费用/工具统计 | `src/db/usage/exit_stats/tests.rs` 新增 subagent/btw/合成汇报过滤与仅 `/compact` 会话回归 |
| **P1** | `src/db/usage/exit_stats.rs:26-67` | 独立 `lx` 模式白名单 CTE 仅递归 `agent_subagent`，遗漏 `agent_btw_thread` 派生会话的 Token 与工具调用 | CTE 拆为递归 `sub_scope` + `scope` 并入 `agent_btw_thread.child_session_id` | `src/db/usage/exit_stats/tests.rs` 新增独立模式 `/btw`（含挂在 subagent 下的 `/btw`）归集验证 |
| **P1** | `src/db/service/chat.rs:736-740`、`src/event/chat/user_shell.rs:278-280` | `Effect::DeleteChatSession` 删会话后 `last_session_id` 悬空指向已删除会话；`!cmd`（`begin_user_shell_with_mode`）创建新会话未登记 `touched_sessions` | 删除会话成功时清空匹配的 `last_session_id`（保留 `touched_sessions` 计费）；`user_shell::begin` 成功后登记 `record_touched_session` | `src/app/state/run_stats/tests.rs` 新增删会话与 `!cmd` 会话登记回归 |
| **P1** | `src/event/cleanup.rs:307-311, 415-421` | `NO_COLOR=""` 空串误禁用 ANSI 颜色（违背 no-color.org）；`crossterm::terminal::size()` 返回 `Ok((0, _))` 时退化为 1 列 | 提取 `should_use_color(is_tty, no_color)` 仅在 `NO_COLOR` 非空时禁色；终端列宽增加 `.filter(\|&w\| w > 0).unwrap_or(80)` | `src/event/tests/cleanup/exit_summary.rs` 新增 `should_use_color` 矩阵测试 |
| **P2** | `src/app/update/todo/group.rs:149-189, 226-239`、`src/app/update/todo/drag.rs:91-115` | 键盘/右键/拖拽将非 `Done` Todo 并入已 `Done` 锚点或组时未计入 `todos_completed` | 合并前统计将被吸收的非 `Done` 条目数，合并成功后累加到 `state.run_stats.todos_completed` | `src/app/state/run_stats/tests.rs` 新增键盘/右键/拖拽合并完成计数回归 |
| **P2** | `src/db/usage/exit_stats.rs:198-238` | `exit_usage_top_models` 未排除空白 `model` 脏数据，可能挤占 `LIMIT 2` 名额 | `WHERE` 补充 `AND TRIM(model) != ''` | `src/db/usage/exit_stats/tests.rs` 新增空白模型名过滤用例 |

---

## 3. 已知统计口径边界（不作为缺陷）

- 同一运行周期内执行 `/fork` 复制的历史 `agent_message` / `agent_tool_call` 保留原始时间戳，可能计入子会话的 `turns`/`tool_calls`（`usage_log` 不复制，Token/成本/模型保持精确）；无 schema 改动前提下保持现状。
- `src/tui/mod.rs` 终端恢复顺序零改动，`tui::tests` 顺序回归全部通过。

---

## 4. 复核验证结果

- `rtk cargo fmt --check`：通过
- `rtk cargo clippy --all-targets -- -D warnings`：0 errors
- `rtk cargo test --test web_assets --test web_i18n --test prompt_template_commands`：27 passed, 0 failed
- `rtk cargo test --lib -- settings::service::tests::page ui::text::tests ui::right_panel::prompt ui::right_panel::todo ui::main_content::lx::tests ui::widgets::command_panel ui::exit_summary app::state::run_stats app::update::todo app::update::tests app::update::menu db::service db::usage::exit_stats event::tests::cleanup tui::tests`：全部通过

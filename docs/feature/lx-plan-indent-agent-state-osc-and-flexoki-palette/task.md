# 执行任务清单：`lx` Plan 悬挂缩进、左侧 Agent 状态 OSC 同步与 H1-Soft（Crisp Slate）色板

> 状态：**已完成 Phase 1–7 全部任务、Code Review 修复与全套校验，并已合并至 `dev`（合并提交 `66994de1`，工作区与分支已清理）**
> 关联设计：[design.md](design.md) · [review.md](review.md) · [verification.md](verification.md)
> 目标目录：`docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/`

---

## Phase 1：`Plan`（`update_plan`）工具卡片 4 列悬挂缩进与词边界软折行 — 已完成

- [x] **Task 1.1**：在 `src/ui/main_content/lx/history/tool/plan.rs` 实现 `MARKER_COLS = 4`、`MIN_HANG_BODY_WIDTH = 4`、`wrap_step_text`（中英文词边界软折行、中文避头点 Kinsoku 与零宽/ZWJ 组合符保护）与 `nodes(view, width)`，统一 `rows`/`draw`/`draw_body` 宽度口径。
- [x] **Task 1.2**：在 `plan.rs`、`src/ui/main_content/lx/history/tool/tests/command_cards.rs`、`src/ui/main_content/lx/history/tests/tool_grouping.rs` 补齐 9 列悬挂缩进、断词、Kinsoku、ZWJ、合并快照及完整宽度矩阵 `[0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 20, 30, 40, 80]` 回归测试。

---

## Phase 2：左侧 `Agents` 状态同步（`OSC 777;lx-state` + `Lx::agent_state()`） — 已完成

- [x] **Task 2.1**：新增 `src/app/state/lx/btw.rs::has_active_work()`，将 `Lx::agent_state()` 及只读状态方法抽离至 `src/app/state/lx/status.rs`（`lx.rs` 降至 910 行），补齐 `background_tasks`、`btw`、`detail_rewind`、`web_report`、`any_detail_compacting`、`hooks.has_visible_live_runs` 与 `blocked_subagents`。
- [x] **Task 2.2**：抽离 `src/event/standalone_osc.rs`（245 行，`standalone.rs` 降至 786 行），统一以 `state.nested_in_tui` 门控全部 4 条 `OSC 777` 通道，接入 `sync_state_osc` / `reset_state_osc`。
- [x] **Task 2.3**：在 `src/terminal/mod.rs` 解析 `OSC 777;lx-state` 并在同帧 `!ALT_SCREEN` 清理时保留 `Some(None)` 清除通知；在 `src/app/update/pane/runtime.rs` 的 `feed_pane` 实时同步 `Some(Some(s))` 与 `Some(None)` 回退仲裁并刷新 `Working → Idle` 时间戳；在 `src/event/session.rs` 优先采信 `lx_agent_state()` 并扩展 `should_poll_inactive_pane` 覆盖 `Blocked` 与存活已识别 Agent 窗格。
- [x] **Task 2.4**：补齐 `src/terminal/tests.rs`、`src/event/standalone_osc/tests.rs`、`src/event/session/tests.rs`、`src/app/update/pane/runtime_tests.rs`、`src/app/state/lx/tests.rs` 与 `src/ui/left_panel/tests/agents_lifecycle.rs` 全链路回归测试。

---

## Phase 3：`lx` 消息列表阅读色板接入与 `inline.rs` 样式合成防护 — 已完成

- [x] **Task 3.1**：在 `src/ui/style/markdown.rs` 新增 `md_read_body()`，在 `src/ui/style/lx.rs` 与 `src/ui/style.rs` 同步正文圆点与 `chat_user_text_with(bg)`，保持全局 `style::text()`、`style::accent()` 与编辑器 `markdown_*` 独立。
- [x] **Task 3.2**：迁移 `src/ui/markdown_render/**`、`paint.rs`、`sticky.rs`、`notice.rs`、`report.rs`、`hook_event.rs` 与全部工具卡（`plan`/`ask`/`file_diff`/`file_summary`/`mcp`/`subagent`/`hybrid`/`command`/`cwd`/`web_search`）正文至 `md_read_body()`，修复 `inline.rs` 引用 `patch_base`、嵌套强调及粗体/引用嵌套超链接保留链接蓝。
- [x] **Task 3.3**：更新并补齐 `src/ui/style/tests.rs`（`markdown_palette_is_crisp_slate_truecolor`、`editor_palette_stays_ansi_and_independent_from_reading`、`markdown_palette_is_disjoint_from_chat_steps`）、`src/ui/markdown_render/tests.rs`（含 `blockquote_keeps_quote_fg_over_crisp_slate_body`、`nested_links_inside_bold_strong_emphasis_and_blockquote_preserve_link_color`）及 `lx/history` 全部单测。

---

## Phase 4–6：步骤/系统事件色板迭代与终版 H1-Soft 定案 — 已完成

- [x] **Task 4.1**：从 Flexoki V2 + S1 经 H1 / H5 实机对比，最终定版 **H1-Soft（`mod crisp_slate` 12 枚清透冷银白阅读色 + 8 枚柔化步骤/系统/状态色，`sysBold = true`）**，新增 `chat_system_event()`（`#5ca8cc + BOLD`）与 `chat_user_prefix_with(bg)` 并迁移全部 8 类 `◆` 系统事件卡与 `→` 箭头。
- [x] **Task 4.2**：使用 CLI + 默认 DeepSeek 模型创建并保留实测会话 `sess-18ef294e1a4af080-0` 与全工具 + Hook + 子代理 + Compact 全景演示会话 `sess-18ef30ff2d520d18-0`（配置项目本地测试 Hook `/Users/yonah/.lx-t-dev/config/hooks/projects/lx-tui-6aa811a3.json`）。
- [x] **Task 4.3**：新增并持续升级独立 PTY / 子进程端到端验证套件 `tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`（1463 行 ≤ 1500）与验证报告 `verification.md`。

---

## Phase 7：3 路 Code Review 审查与 P0–P3 全部清零修复 — 已完成

- [x] **Task 7.1**：完成 3 路并行只读 `explore` 审查并输出 `review.md`（0 P0、6 P1、4 P2、3 P3）。
- [x] **Task 7.2**：全部修复 P1-1 – P3-3（含 `should_poll_inactive_pane`、`Terminal::feed` 同帧离屏清除、`Lx::agent_state` 抽离与补齐、`inline.rs` 嵌套链接、`Plan` Kinsoku/ZWJ、工具卡残余 `style::text()` 清扫、`lx_tool_error...verify.rs` 压回 1483 行、规范与特性文档全面统一）。
- [x] **Task 7.3**：全量 `fmt`、`clippy --all-targets -- -D warnings`、受影响单元测试、两套 PTY E2E 集成测试全部通过，并重新构建 `./target/debug/lx` 与 `./target/debug/lxc`。

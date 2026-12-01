# 代码审查记录：侧栏 Agents 后台任务 / 子 Agent 运行状态高亮

> 审查基线：`dev..feat/sidebar-agent-background-status`（提交 `6dfbd3dc`–`55255fde`）
> 审查日期：2026-12-01
> 审查范围：`src/detect/mod.rs`、`src/detect/tests.rs`、`src/ui/left_panel/tests/agents_lifecycle.rs`、`docs/feature/sidebar-agent-background-status/`

---

## 1. 审查结论

- **架构与职责边界**：改动严格收敛在 `src/detect/mod.rs`（状态仲裁纯函数）及对应测试，未破坏 `app/` 与 `ui/` 边界，未新增第三方 crate 依赖；`src/ui/left_panel/agents.rs` 与 `src/event/session.rs` 无需改动生产代码。
- **状态优先级与防误报**：
  - `arbitrate_state` 保持 `Blocked > Working > Idle`，新增 `Claude` ultraplan 待输入、`Codex` 子 agent 审批与独立 `lx` 单独 `N blocked` 均正确优先于运行态；
  - 所有新增后台检测均限制在底部 5 个非空行窗口（OpenCode 无 `↓` 回退限定底部 2 个非空行），且强制正整数计数（首字符 `'1'..='9'`）、词边界及结构锚点，聊天正文、`0` 计数、`v1` / `1.5` / `1 shellscript` / `phase-1` 等均不误报。
- **安全性与规范**：
  - 全程通过 `char_indices()` 与 `.get(..)` 切片处理多字节 UTF-8 字符（`↓`、`·`、`●`、中文文本），无 panic 风险；
  - 生产代码无 `unwrap()` / `expect()`，无残留 `#[allow(dead_code)]`；
  - 文件行数合规：`src/detect/mod.rs` 685 行、`src/detect/tests.rs` 868 行、`src/ui/left_panel/tests/agents_lifecycle.rs` 231 行（均低于 1000 行上限）。
- **低优先级观察项（无需阻塞合入）**：
  - `claude_background_working` 中 `trimmed.contains('·')` 依赖 `BackgroundTaskStatus` 同行携带 `·`；若极少数场景下聊天回复末 5 行内恰好同时出现 `1 shell` 与 `·`，理论上存在边缘命中可能，后续可按需收紧为 `contains_prefixed_positive_count(trimmed, '·', CLAUDE_BG_UNITS)`。

## 2. 合并前验证清单

- `rtk cargo fmt --check`：通过
- `rtk cargo clippy --all-targets -- -D warnings`：零告警通过
- `rtk cargo test detect::`：25 passed, 0 failed
- `rtk cargo test ui::left_panel::`：57 passed, 0 failed
- `rtk cargo test event::tests::`：392 passed, 0 failed

# 代码审查报告（Review）：lx-tui 交互与视觉综合优化

> - **状态**：已全部修复、验证通过并合并至 `dev`
> - **审查范围**：`dev..HEAD`（分支 `feat/lx-ux-fold-plan-qa-polish`，工作区 `.worktrees/lx-ux-fold-plan-qa-polish`）
> - **审查方式**：3 路并行只读 `explore`（大折叠与提示词/缓存、Work Mode/Slash/Compact 状态机、UI 删除线与 Ask 配色）交叉核验
> - **关联文档**：`design.md`、`task.md`

---

## 审查结果汇总（P0 → P3）

- **P0**：0 项。
- **P1（7 项，全部已修复）**：
  1. `src/event/standalone.rs:290-298`：将 `chat::pump_work_mode_effects` 前移至 `daemon_bridge.pump_effects` 之前，对齐 `event/mod.rs` 与 `event/chat/mod.rs:640` 顺序契约。
  2. `src/event/chat/work_mode.rs:53-79`：`persist_work_mode` 落库失败回滚时，撤回同 `(pane, session_id)` 已入队的 `BeginChatTurn` 并复位 `RequestState::Committing -> Idle`。
  3. `src/event/chat/work_mode.rs:542-701`：`finalize_approve_and_build` 所有失败/未派发分支均在输入框为空时还原 `custom_message`（修复即时 `ApproveAndBuildWithMessage` 失败丢稿）。
  4. `src/app/update/chat/work_mode.rs`：新增 `is_session_busy_for_build`（覆盖主轮、压缩、命令、子代理、外部代理、队列及同会话跨窗格忙态），统一用于 `BuildFromPlanContext` / `CompactAndBuild` / `CompactAndBuildFromPlanContext`。
  5. `src/app/update/chat/work_mode.rs`：`ReturnToBuildEmpty` 补齐 `is_session_busy_for_build` 门禁，`sync_work_mode_across_panes` 清空 `pending_build_after_compact` 前若输入框为空还原冻结草稿。
  6. `src/ui/main_content/lx/history/async_answer.rs:152-175`：`◆ Async answer` 卡片同步采用 `style::chat_ask_*` 统一配色。
  7. `docs/standards/tui-design-requirements.md:133, 159`：修正 `+? -> (?)` 及取消短独白吸收后的大折叠规范描述。
- **P2（7 项核心已修复）**：
  8. `finalize_direct_build_from_plan` 改用 `serialized_input()` 保留 `!` 前缀，且 `BuildFromPlanContext` / `finalize_direct_build_from_plan` 改为按 `dispatched` 结果弹出成功或警告 Toast。
  9. `CompactAndBuildFromPlanContext` 在 `session_id == None` 时弹出 `LX_COMPACT_NO_SESSION` 警告 Toast。
  10. `src/app/state/lx/slash/parse.rs:62`：`slash_trigger` 补充拦截裸 `\r`。
  11. `src/app/update/chat/work_mode.rs`：Plan 模式下对 `/build\n<note>` 按 `Shift+Tab` 确认时剥离 `/build` 命令头。
  12. `src/ui/main_content/mod.rs:141-143` + `tests.rs`：`Flags::HIDDEN` 时不映射 `CROSSED_OUT`，并补充 CJK 宽字符、选区 `REVERSED` 与 `HIDDEN | STRIKEOUT` 单测。
  13. `src/ui/main_content/lx/history/tool_summary.rs`：移除冗余 `has_writes`、合并写工具 diff 累计逻辑，且仅在 `ToolStatus::Completed` 时置位 `counts_unknown`。
  14. `src/ui/right_panel/prompt/panels/tests.rs`：加强 `/addTodo` `[x]` 同行坐标与 3 列无删除线断言。
- **P3（已清理）**：
  - `tool_summary_header_signature` 补入 `is_skill` 标志位；`CHAT_ASK_QUESTION` / `CHAT_ASK_ANSWER` 常量重命名；修正 `todo/item.rs:519` 与 `event/chat/mod.rs:640` 陈旧注释；移除无引用死常量 `LX_WORK_MODE_REVIEW_MISSING_DOCS`。

## 验证记录

- `cargo fmt` 通过
- `cargo clippy --all-targets -- -D warnings` 通过（0 errors）
- 受影响 12 组定向单测：171 passed（唯一失败 `work_mode_tool_surface_filters_plan_and_build_tools_strictly` 为 `dev` 基线既有失败，本分支未触及 `src/chat/tools/`）

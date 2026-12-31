# Review：`update_todo` 更名与历史 Todo 卡片折叠

> 审查范围：分支 `feat/lx-ask-notes-plan-compact-and-no-live-timer`（`2f5cbe20..HEAD` 及工作区改动），通过 3 路只读 `explore` subagent 并行审查（UI/命中几何、更名与兼容性、文档与规范一致性）。
>
> 修复状态：以下全部 P0–P3 项均已完成修复并回归验证通过。

## P0

### P0-1：`design.md` 标题与背景仍描述已废弃的“常驻 Todo 清单 + 最多 5 条窗口”
- **位置**：`docs/feature/lx-todo-tool-and-persistent-checklist/design.md:1,11,18`
- **关键点**：标题写“常驻 Todo 清单设计”，背景写“清单应独立于消息流展示、条目最多同时展示 5 条”，与 §2“不显示常驻区”及当前实现（仅历史卡片内顶部连续 ≥ 3 条已完成折叠）自相矛盾。
- **错误原因**：方案从“常驻栏 + 5 条窗口”演进为“历史卡片单折叠区”后，只局部改了 §2，未重写标题与背景。
- **修复**：重写 `design.md` 标题与 §1 背景，明确历史演进并补全已定稿实现细节。

## P1

### P1-1：Hooks matcher 对旧工具名 `update_plan` 反向兼容缺失
- **位置**：`src/chat/hooks/matcher.rs:179-193`
- **关键点**：`tool_matcher_candidates("update_todo")` 只返回 `["update_todo", "TodoWrite"]`，未包含 `"update_plan"`。
- **错误原因**：旧版用户 Hook 规则直接匹配 `"update_plan"`，更名后调用规范名变为 `"update_todo"`，候选集缺失 `"update_plan"` 导致旧 Hook 规则静默失效。
- **修复**：在 `is_todo_tool_name(name)` 分支统一展开 `[UPDATE_TODO_TOOL, LEGACY_UPDATE_PLAN_TOOL, "TodoWrite"]`（去重），并在 `src/chat/hooks/tests/matcher.rs` 补双向命中回归测试。

### P1-2：两个“旧记录兼容”单测误用新工具名 `update_todo`，兼容分支未被覆盖
- **位置**：
  - `src/chat/plan/tests.rs:155-168`
  - `src/app/state/lx/chat/tool_view/tests.rs:160-171`
- **关键点**：测试名为 `legacy_update_plan_*`，但 JSON 里写的是 `"tool": "update_todo"`。
- **错误原因**：批量更名替换时误改了兼容测试的输入字面量，即使删除 `LEGACY_UPDATE_PLAN_TOOL` 这两个测试也会通过。
- **修复**：将输入改为 `LEGACY_UPDATE_PLAN_TOOL`（`"update_plan"`），真正锁死旧记录解析兼容。

### P1-3：运行时豁免与准入路径仍硬编码 `"update_todo"`，旧名处理不一致
- **位置**：
  - `src/chat/agent_loop/micro_compact.rs:69-80`
  - `src/chat/tools/spill.rs:17-35`
  - `src/chat/agent_loop/admission.rs:133-141,167-174`
  - `src/chat/agent_loop/tool_batch.rs:514-518`
  - `src/config/plan_mode.rs:63,76`
  - `src/chat/tools/mod.rs:208-213`
- **关键点**：历史/渲染/restore 使用了 `is_todo_tool_name`，但 micro-compact 豁免、spill 豁免、Plan 模式拦截与设置关闭拦截仍只认 `"update_todo"`。
- **错误原因**：恢复旧会话时上下文中的旧 `update_plan` 工具结果会失去 micro-compact/spill 豁免；准入路径遇到旧名不会命中既有策略拒绝。
- **修复**：统一使用 `crate::chat::plan::is_todo_tool_name(...)` 判断。

### P1-4：3 个既有集成验证测试仍使用旧名 `update_plan` / 标题 `Plan` / 标记 `[>]`
- **位置**：
  - `tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs:839-926`
  - `tests/lx_delegation_write_guard_plan_and_context_stats_verify.rs:347,363,479`
  - `tests/lx_message_ux_and_wait_filtering_verify.rs:690-700`
- **关键点**：mock SSE 调用名仍为 `update_plan`，断言 `■ Plan` 或 `[>]`。
- **错误原因**：执行器已更名为 `update_todo`、卡片动词为 `Todo`、进行中标记为 `[~]`，旧集成测试未同步更新导致必然失败。
- **修复**：同步更新为 `update_todo`、`Todo` 与 `[~]`。

### P1-5：规范文档与实现存在多处口径冲突
- **位置**：
  - `docs/standards/lx-message-block-display.md:42,172,376,398-400`
  - `docs/standards/tui-design-requirements.md:127`
  - `docs/feature/lx-todo-tool-and-persistent-checklist/{design,task}.md`
- **关键点**：
  - `lx-message-block-display.md:172` 表格仍写“默认折叠（点击展开完整快照）”，第 42 行仍写 `Plan [>]`，第 400 行漏掉 1–2 条不达阈值不登记点击面；
  - `tui-design-requirements.md:127` 写进行中 `#de8f54`（实现为 `style::todo_status_active()` 黄色 `Color::Yellow`），未说明已完成正文删除线（`CROSSED_OUT`）；
  - 多处文档只写“底部未完成项全量展示”，遗漏“穿插在后续条目中的已完成项同样按原序保留”。
- **修复**：统一各文档表述，与实现和测试完全对齐。

## P2

### P2-1：Snapshot 组无 Plan 详情时的 fallback 状态行在极窄宽度下折行导致行数失真
- **位置**：`src/ui/main_content/lx/history/tool/plan.rs:195-209,257-283`、`src/ui/main_content/lx/history/tool/group.rs:195-201`
- **关键点**：无 detail 且无 error 时 `body_tree_rows` 预留 1 行，但 `draw_body` 直接构造 `Node::text(tool_status_label(call.status))`，在宽度 6–12 下会被 `tree::layout` 折成多行，导致绘制行数大于快照预留行数。
- **错误原因**：`draw_body` 的 fallback 文本未按 `tree::content_width` 截断为单行，与 `body_tree_rows` 的 1 行契约不对称。
- **修复**：在 `draw_body` 中先用 `truncate_with_ellipsis` 将 fallback 文本截断到 `tree::content_width(rect.width)`，并补极窄宽回归测试。

### P2-2：极窄宽度（`body_width <= MARKER_COLS`）下条目会被二次折行超过 2 行
- **位置**：`src/ui/main_content/lx/history/tool/plan.rs:116-150`
- **关键点**：`body_width <= 4` 时，`marker(4 列) + chunk(>=1 列) > body_width`，`tree::layout` 二次折行把单条拆成 3+ 行甚至拆碎 `[ ] `。
- **错误原因**：`nodes()` 在极窄宽度下仍按 `MARKER_COLS + text_width` 拼接两段。
- **修复**：当 `body_width <= MARKER_COLS` 时，直接把整条文本按 `body_width` 截断为 1 行，确保每条恒定 `<= MAX_ITEM_LINES` 且不破坏几何。

### P2-3：模型可见运行时上下文摘要仍使用旧术语 `[local runtime] current plan:`
- **位置**：`src/event/chat/context_summary.rs:68-75`、`src/event/chat/stream_start.rs:1029-1036`
- **关键点**：注入模型上下文的摘要仍写 `current plan:`，与消除 `plan` / Plan 模式歧义的更名目标矛盾。
- **错误原因**：更名时遗漏运行时上下文摘要模板。
- **修复**：改为 `[local runtime] current todo:` 并同步相关单测。

### P2-4：模型可见工具结果 `format_plan` 仍使用 `[>]` 进行中标记
- **位置**：`src/chat/tools/output.rs:558-566`
- **关键点**：`format_plan` 给模型返回 `[>]`，而 UI 历史卡片与右侧 Todo 面板统一使用 `[~]`。
- **错误原因**：结果文本格式化函数未随 UI 标记切换同步更新。
- **修复**：统一改为 `[~]` 并同步测试。

### P2-5：Snapshot 组运行态组头状态词重复（`1 running · running`）及无 error Failed 重复（`failed · failed`）
- **位置**：`src/ui/main_content/lx/history/tool/group.rs:551-559`、`src/ui/main_content/lx/history/tool/plan.rs:271-281`
- **关键点**：
  - `aggregate_metric` 对 todo 组调用 `plan::status_of`，运行态返回 `running`/`pending`，与 `aggregate_status` 的 `1 running` 拼接重复；
  - `draw_body` 无 detail 的 Failed/Interrupted 已渲染状态文本，随后 `decorate_group_call` 又追加 `· failed`。
- **错误原因**：组头与组体状态文案存在双来源叠加。
- **修复**：`aggregate_metric` 仅从已结算非空 `PlanSnapshotView` 取进度计数；`draw_body` 走状态词 fallback 时不再重复调用 `decorate_group_call` 追加同义状态后缀。

## P3

### P3-1：残留死常量、过时注释与多余空行清理
- **位置**：
  - `src/ui/text/agent.rs:549-551`（未使用的 `PLAN_PENDING` / `PLAN_IN_PROGRESS` / `PLAN_COMPLETED`）
  - `src/ui/style/lx.rs:14`（注释仍写 `Plan [>]`）
  - `src/ui/main_content/lx/history/tool.rs:141`（注释仍写 `+ 解释行`）
  - `src/ui/main_content/lx/history/tool/plan.rs:12-13`（注释漏写“不足 3 条不登记点击面”）
  - `src/settings/service/hooks.rs:97-99`（多余空行，且可复用 `is_todo_tool_name`）
  - `docs/feature/lx-todo-tool-and-persistent-checklist/design.md:23`（残留 `Next:` 人工验证项）
- **关键点**：不影响运行时主逻辑，但保留过时术语与死常量会误导后续维护。
- **修复**：删除死常量，修正注释与文档残留项。

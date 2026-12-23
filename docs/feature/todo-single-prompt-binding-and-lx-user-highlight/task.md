# Todo 单 Prompt 绑定与 lx 用户消息高亮 任务清单

> **状态**：已实现、完成 `review.md` 的 P1/P2/P3 修复，并合并到 `dev`（merge commit `690627d6`）；合并后定向测试通过，待用户 `cargo run` 交互确认
> **归属目录**：`docs/feature/todo-single-prompt-binding-and-lx-user-highlight/`
> **关联文档**：`docs/feature/todo-single-prompt-binding-and-lx-user-highlight/design.md`、`docs/feature/todo-single-prompt-binding-and-lx-user-highlight/review.md`
> **项目规范**：`docs/standards/code-writing-standards.md`（测试放同层 `tests.rs` / `tests/`、生产代码禁止 `unwrap()`/`expect()`）、`docs/standards/tui-design-requirements.md`（语义样式取自 `ui/style.rs`、两套 Markdown 色板隔离）、`docs/standards/lx-message-block-display.md`

---

## 阶段 1：Todo 单绑定（内存 + 数据模型）

### T1.1 冲突目标展开与内存清理辅助
- **涉及文件**：`src/app/state/todo/prompt_binding.rs`、`src/db/prompt_todo.rs`
- **关键改动**：
  - `PromptTodoBinding` 派生 `Hash`（供收敛去重）。
  - `TodoPanel::binding_targets_for_binding(&self, binding)`：`Group(gid)` 展开为 `Group(gid)` + 全组成员 `Item(id)`；`Item(id)` 通过 `record_by_id` 复用 `binding_targets_for_record`，找不到记录时退回 `vec![Item(id)]`。
  - `AppState::clear_prompt_bindings_for_targets(state, targets, keep_saved_page, keep_temp) -> (bool, Vec<i64>)`：清除所有工作区已载入树与临时页中命中 targets 的页面绑定（保留当前页 identity），返回内存是否有变化和被清掉的 Saved 页 id（供清理快照/effect 用）。
  - `TodoPanel::remove_saved_prompt_bindings_for_targets_except(targets, keep_page)` 与 `TodoPanel::remove_saved_prompt_pages(&[i64])`。
- **完成标准**：辅助函数有单测覆盖（与阶段 4 测试同步），不改变任何现有公共行为（暂未接线）。

### T1.2 Reducer 抢占逻辑
- **涉及文件**：`src/app/update/prompt/todo_bind.rs`、`src/app/effects.rs`
- **关键改动**：
  - `set_current_page_todo_binding`：
    - 新绑定为 `Some(new_binding)` 时，先算 `targets = state.todo.binding_targets_for_binding(new_binding)`；
    - 调 `clear_prompt_bindings_for_targets` 清理其它页内存树/临时页（排除当前页），并调 `remove_saved_prompt_bindings_for_targets_except` 清快照索引；
    - 更新当前页绑定后，Saved 页推 `Effect::SetPromptPageTodoBinding`（载荷不变，DB 侧事务排他）；Temp 页若清掉过已保存页面绑定，推 `Effect::UnbindAllPromptTodoPages { targets }`；
    - `Saved` 页在抢占清理前校验持久化 `workspace_key` 存在，缺失直接返回 false；
    - 保留原有 todo 栏展开、滚动/选区重置、`sync_prompt_todo_bound_flag`、模板块状态同步。
  - `Effect::CreatePage.todo_binding` 注释同步（Fork 不再透传绑定）。
- **完成标准**：新绑定抢占后旧页正文不变、绑定清空；同等价类换绑当前页不被自己清空；已绑定同目标 no-op 返回 `false`。

### T1.3 Fork 取消绑定继承
- **涉及文件**：`src/app/update/prompt/pages.rs`
- **关键改动**：
  - `fork_prompt_page` 不再读取/传递源页 `todo_binding`，新页 `todo_binding = None`；如无可复用调用可简化 `open_new_page_with_content_and_binding` 为无 binding 版本，或直接传 `None`。
  - 更新相关注释/effect 文档说明。
- **完成标准**：Fork 带绑定页后，新页底部无 Todo 栏，源页绑定保持不变。

---

## 阶段 2：Todo 单绑定（DB 事务 + Effect 服务 + 历史收敛）

### T2.1 DB 事务内排他清理
- **涉及文件**：`src/db/prompt_todo.rs`
- **关键改动**：
  - 新增私有辅助：
    - `conflict_targets_for_binding(conn/tx, &PromptTodoBinding) -> Result<Vec<PromptTodoBinding>>`：基于 `todo.group_id` 展开（`Group(gid)` → `Group` + 同组 `Item(id)`；`Item(id)` → 自身 + 组关系等价类）。
    - `clear_conflicting_pages(tx, targets, keep_page_id) -> Result<Vec<i64>>`：查询并清空命中目标的其它页 `todo_binding_kind/id`，返回被清页 id。
  - `set_prompt_page_todo_binding` 改为事务：校验/更新当前页；`Some(binding)` 时先清其它冲突页（排除 `page_id`）；返回 `Result<Vec<i64>>`（被清页 id；解绑返回空）。
  - `conflict_targets_for_binding` 的 `Group` 分支过滤空/纯空白 `group_id` 不展开成员；
  - `create_prompt_with_bindings` / `create_prompt_page_with_binding`：插入带绑定页前在事务内清理冲突页，避免建页/升格保存引入多绑定；返回 `(new_id, cleared_page_ids)` 供 Service 同步其它已打开工作区内存/快照。
- **完成标准**：DB 层单测通过；跨工作区、Group ↔ 成员 Item 均只保留最新绑定。

### T2.2 启动/重载收敛历史重复（G3）
- **涉及文件**：`src/db/prompt_todo.rs`、`src/db/service.rs`、`src/db/service/workspace.rs`
- **关键改动**：
  - 新增 `Database::converge_prompt_todo_bindings(&self) -> Result<(Vec<PromptTodoPageBinding>, Vec<i64>)>`：
    - 事务内按 `updated_at DESC, page_id DESC` 遍历所有非空绑定（共用 `query_raw_prompt_todo_binding_rows` 查询辅助）；
    - 以 `HashSet<PromptTodoBinding>` 记录已占用的展开 targets，首个保留、后续重复（含无法解码的脏绑定行）收集 page id；
    - 对重复页批量置空 `todo_binding_kind/id`（并更新 `updated_at`），commit 返回保留行与被清页 id；
    - 保留行路径规范化与现有 `list_all_prompt_todo_bindings` 一致。
  - 不新增 migration、不改 `SCHEMA_VERSION`。
  - `Service::load_todos` / `reload_saved_prompt_bindings` 改用 `converge_prompt_todo_bindings`，并用返回的 cleared ids 同步已载入工作区内存树与快照。
  - `list_all_prompt_todo_bindings` 保留只读语义。
- **完成标准**：预置重复数据启动后旧页清空、保留最新页、重复调用幂等；原有无重复场景返回列表顺序不变。

### T2.3 Effect 服务同步
- **涉及文件**：`src/db/service.rs`
- **关键改动**：
  - `Effect::SetPromptPageTodoBinding` 分支接收 `set_prompt_page_todo_binding` 返回的 `cleared_ids`：
    - `state.todo.remove_saved_prompt_pages(&cleared_ids)`；
    - 清所有工作区内存树/临时页中 `Saved(id) ∈ cleared_ids` 的 `todo_binding`（置 None），`changed |= ...`；
    - 继续执行原有：`set_saved_prompt_binding` 更新当前页快照、同 `repo_key` 工作区同步当前页绑定、`sync_prompt_todo_bound_flag`、`prompt_resize_pending`。
  - `Effect::SetPromptPageTodoBinding` 同时按 `binding_targets_for_binding(binding)` 清理冲突 Temp 页（排除当前页）。
  - `Effect::SaveDraft` / `Effect::CreatePage` 接收 DB 返回 cleared ids 并同步其它已打开工作区内存树与快照。
  - `Effect::UnbindAllPromptTodoPages` 写入成功后按 targets 清理所有已载入工作区内存树 Saved 页与快照（不动 Temp），避免 reload 竞态复活旧绑定。
- **完成标准**：effect 泵送后 DB、内存树、快照索引一致；跨工作区与竞态场景测试通过。

---

## 阶段 3：lx 用户消息高亮

### T3.1 用户消息 span 携带 token 类型
- **涉及文件**：`src/ui/main_content/lx/history/rows.rs`
- **关键改动**：
  - `UserSpanKind` 增加 `Token(crate::ui::markdown::TokenKind)`。
  - `wrap_user_projection`：
    - 计算 `display_text` 行首字节偏移 `raw_line_starts`；
    - `let masked = crate::app::paste::mask_pasted_text(display_text); let tokens = crate::ui::markdown::scan_plain(&masked);`
    - 删除 `if !proj.has_tokens()` 纯文本短路，统一走投影逐字符换行循环；
    - 对非芯片字符用 `proj.display_to_raw(disp_pos)` 定位 `raw_line` 与 `rel_raw`，匹配 `tokens[raw_line]` 范围得到 `Token(kind)`，否则 `Plain`；
    - 相邻相同 `UserSpanKind` 合并；`UserPasteSpan` 计算与折行几何保持不变。
- **完成标准**：无芯片与有芯片用户消息均产出 `Token` / `Plain` / Chip spans；文本与原字符串逐字节一致；换行与折叠行数不变。

### T3.2 绘制期上色与底色叠加
- **涉及文件**：`src/ui/main_content/lx/history/paint.rs`
- **关键改动**：
  - `draw_user_text` 的 `span_style` 匹配新增分支走 `user_token_style(kind, bg)`：有前景色 token 用 `token_style(kind).patch(bg)`，无前景色 token（`CodeBlock`/`Marker`）以 `chat_user_text_with(bg)` 为底再叠加修饰符。
  - `Plain`、`CollapsedChip`、`ExpandedChip` 分支保持原样；不调用阅读色板 `md_read_*`。
- **完成标准**：token 前景/修饰符来自 `token_style`，前景/背景组合在所有用户消息底色（main/steer/private/BTW/rewind）下正确；芯片与展开原文颜色不变。

### T3.3 Sticky prompt 行 token 着色
- **涉及文件**：`src/ui/main_content/lx/history/sticky.rs`
- **关键改动**：
  - `sticky_display` 保留投影芯片区间并在折叠前按原始逻辑行 `scan_plain`（扫描前屏蔽芯片标签），映射到折叠后的单行文本；`sticky_text` 仍返回纯文本。
  - `render_sticky_prompt_with_style` 接收 `custom_paste_items`，按截断后的 `highlight_end` 区分省略号；`draw_sticky_highlighted` 逐字符按优先级绘制：省略号/空档 `chat_user_text_with(bg)`、芯片 `pasted_chip_with(kind, custom_paste_items)`、token `user_token_style(kind, bg)`。
  - `> ` 前缀、整行底色、尾部留白逻辑不变。
- **完成标准**：sticky 可见 token 着色且底色一致；无 token 摘要与原行为一致；截断 `…` 正常显示。

### T3.4 规范文档同步
- **涉及文件**：`docs/standards/tui-design-requirements.md`（粘贴折叠规范位于 `:179`；`lx-message-block-display.md:179` 为 `resume_agent` 工具表行，无需修改）
- **关键改动**：
  - 更新用户消息正文/置顶行颜色描述：普通文本 `chat_user_text_with(bg)`，Markdown/提及 token 用编辑器同款 `token_style` 叠加 `bg`，保留原文与标记；
  - `tui-design-requirements.md:179` 粘贴折叠说明补充用户历史消息普通正文 token 着色、芯片/展开原文不套 Markdown。
- **完成标准**：文档描述与实现一致。

---

## 阶段 4：测试

### T4.1 DB 与 Effect 测试
- **涉及文件**：
  - `src/db/prompt_todo/tests.rs`
  - `src/db/service/tests/prompt_todo.rs`
- **用例**：
  - `set_prompt_page_todo_binding` 跨工作区抢占并返回 cleared ids；
  - `Group` 与成员 `Item` 互相抢占；
  - `create_prompt_with_bindings` / `create_prompt_page_with_binding` 排他；
  - `converge_prompt_todo_bindings` 保留最新、清旧、幂等（用 raw SQL 造重复）；
  - `SetPromptPageTodoBinding` effect 同步 DB/内存树/快照；
  - 适配 `unbind_all_prompt_pages_for_todo_clears_item_and_group_across_workspaces`（改用 raw SQL 造重复以独立测试批量解绑）。

### T4.2 Reducer / Fork / 选择器测试
- **涉及文件**：
  - `src/app/update/prompt/todo_bind/tests.rs`（或 `tests/` 子目录）
  - `src/app/update/prompt/tests.rs`（或 pages 对应测试）
  - `src/ui/right_panel/todo/tests/binding.rs`、`src/event/tests/prompt_todo/chooser.rs`（按需补充）
- **用例**：
  - 新绑定抢占旧 Saved 页（旧页正文不动、绑定 None、effect 正确）；
  - Temp 页抢占 Saved 页并推 `UnbindAllPromptTodoPages`；
  - Group ↔ 成员 Item 互相抢占；
  - 当前页同等价类换绑不被自身清空；
  - 重复绑定同目标返回 false；
  - Fork 不继承绑定；
  - 选择器 `[bound]` 项直接确认抢占并转移标记。

### T4.3 lx 高亮测试
- **涉及文件**：
  - 新建 `src/ui/main_content/lx/history/tests/user_highlight.rs`，并在 `src/ui/main_content/lx/history/tests.rs` 增加 `mod user_highlight;`
  - `src/ui/main_content/lx/history/tests/sticky.rs`
- **用例**：
  - 纯文本回归：fg `chat_user_text_with(bg)` + bg；
  - Markdown 标记/行内代码/加粗/链接/`@file`/`@[refer-*]`/`@ref/` 着色，原文与符号保留，所有正文 cell 底色仍为气泡 bg；
  - main/steer/private/BTW/rewind 底色均正确叠加；
  - 展开粘贴正文不套 Markdown、折叠芯片专用色不变；
  - 5 行折叠、粘贴芯片点击列区间、附件引用树等既有测试回归；
  - sticky token 着色 + 底色一致 + 无 token 摘要回归。

---

## 阶段 5：验证与收尾

### T5.1 精确验证
- 运行受影响模块测试：
  - `cargo test db::prompt_todo`
  - `cargo test db::service::tests::prompt_todo`
  - `cargo test app::update::prompt::todo_bind`
  - `cargo test app::update::todo::tests::prompt`
  - `cargo test ui::right_panel::todo`
  - `cargo test ui::right_panel::prompt`
  - `cargo test ui::main_content::lx::history`
  - `cargo test ui::main_content::lx::tests`
  - `cargo test ui::style::tests`
- 全量验证：
  - `cargo fmt`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`

### T5.2 用户确认项
- 由用户运行 `cargo run` 验证：
  - `/addTodo` 抢占已绑定 Todo 的视觉与旧页 Todo 栏消失；
  - 合并绑定 Todo 为聚合组后的单绑定收敛；
  - 历史重复数据启动收敛；
  - 用户消息气泡内 Markdown/提及着色观感与芯片/折叠交互；
  - sticky prompt 行着色（含芯片与截断省略号）。
- `review.md` 已补充。

---

## 阶段 6：Review 修复（见 `review.md`）

### T6.1 修复 P1（全部完成）
- P1-1 DB/内存 `Group` 展开过滤空/空白 `group_id`。
- P1-2 `SaveDraft` / `CreatePage` 接收 cleared ids 并同步其它已打开工作区内存树与快照。
- P1-3 `load_todos` / `reload_saved_prompt_bindings` 收敛后同步已载入内存树；`DeleteWorkspaceHistory` 不再重复收敛。
- P1-4 sticky 截断省略号保持普通正文色。
- P1-5 sticky 芯片专用色不参与 token 扫描；token 在折叠前按逻辑行扫描，避免块前缀跨行吞并。
- P1-6 `UnbindAllPromptTodoPages` 写入成功后按 targets 清内存树 Saved 页与快照，避免 reload 竞态复活。
- P1-7 Todo 合并（拖拽/`m`/右键按 ID）后立即按新组等价类收敛绑定并登记排他 Effect。
- P1-8 `Saved` 页抢占前校验 `workspace_key`，缺失拒绝且不清理；快照统一 `repo_key`。

### T6.2 修复 P2/P3
- P2-1 收敛清空无法解码的脏绑定行。
- P2-2 共用查询注释说明 `w.path IS NULL` 口径。
- P2-3 `SetPromptPageTodoBinding` 直接 effect 同步清理冲突 Temp 页。
- P2-4/P2-7 补齐 DB/Service/Reducer/高亮边界测试。
- P2-5 新增 `user_token_style`，无前景 token 回落正文前景。
- P2-6 design/task 修正规范引用位置。
- P2-8 design 记录 Temp 抢占降级边界。
- P3-1 抽取共用绑定行查询；去除 `DeleteWorkspaceHistory` 重复收敛。
- P3-2 `unbind_todo_prompt` 复用 `clear_prompt_bindings_for_targets`；补充 Effect 注释。

### T6.3 合并与清理
- 合并 `todo-single-prompt-binding-and-lx-user-highlight` 到主工作区 `dev`（merge commit `690627d6`，无冲突）。
- 删除 worktree 目录、分支及隔离开发库 `~/.lx-t-dev/db/worktrees/todo-single-prompt-binding-and-lx-user-highlight-693aae0d/`。
- 合并后定向测试通过：`prompt_todo`、`app::state::todo::prompt_binding`、`app::update::prompt::todo_bind`、`app::update::todo::tests`、`ui::main_content::lx::history::tests::{user_highlight,sticky}`。

---

## 实施顺序与依赖

1. T1.1 → T1.2 → T1.3（reducer/Fork 可先落地）
2. T2.1 → T2.2 → T2.3（DB 与 service，依赖 T1.1 类型变更）
3. T3.1 → T3.2 → T3.3 → T3.4（lx 高亮独立，可与阶段 1/2 并行开发，但最终统一验证）
4. T4.1–T4.3 随各阶段补测，T5 收尾验证

## 明确不做（Out of Scope）

- 不改 `workspace_prompt_page` schema，不新增 migration/`SCHEMA_VERSION`。
- 不实现“拒绝绑定/二次确认弹窗”，按 G2/G5 直接抢占。
- 不把用户消息改为阅读型 Markdown 渲染（不去除 `**`/反引号等标记、不做代码块头/边框/表格渲染）。
- 不改变粘贴芯片配色、折叠块点击/展开交互与特殊卡片绘制。
- 不改阅读色板 `md_read_*` / 编辑器色板 `markdown_*` 定义与守卫测试。

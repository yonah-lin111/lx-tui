# Todo 单 Prompt 绑定与 lx 用户消息高亮 代码审查（Review）

> **审查范围**：`git diff dev..HEAD`（Todo 单绑定 reducer/内存/DB/Service + lx 用户消息/sticky 高亮 + 文档与测试）
> **审查方式**：3 个只读 explore 并行审查（reducer/内存层、DB/Service 层、lx 高亮层），逐条对照 `design.md` / `task.md` 与实际代码核验
> **状态**：P1 全部修复，P2/P3 按项修复（见各条状态）；已合并到 `dev`（merge commit `690627d6`）

---

## P0（阻断性正确性问题）

无。

---

## P1（必须修复的正确性 / 不变量问题）

### P1-1 DB `Group` 分支未过滤空/空白 `group_id`，可误清无关条目绑定
- **位置**：`src/db/prompt_todo.rs:61-68`（对照 `:79` 的 Item 分支与 `decode_prompt_todo_binding`）
- **错误原因**：`Item` 分支与解码都过滤了 `!trim().is_empty()`，但 `Group` 分支直接 `SELECT id FROM todo WHERE group_id = ?1`。`todo.group_id` 无 CHECK 约束，若传 `Group("")` 会把所有空 `group_id` 条目一并纳入冲突集合清空。
- **修复**：`Group` 分支仅在 `!group_id.trim().is_empty()` 时展开成员；内存侧 `binding_targets_for_binding` 同步补齐空/空白判断。
- **状态**：已修复

### P1-2 `Effect::SaveDraft` / `Effect::CreatePage` 未同步其它工作区被 DB 抢占页的内存树与快照
- **位置**：`src/db/service.rs:405-436, 542-561`；`src/db/prompt_todo.rs:173-304`
- **错误原因**：`create_prompt_with_bindings` / `create_prompt_page_with_binding` 在事务内会清理其它工作区冲突行，但只返回新 id；服务层仅 `reload_tree` 当前键，其它已打开工作区内存树与 `saved_prompt_bindings` 残留旧绑定，违反不变量 I2。
- **修复**：两个 DB 方法返回 `(new_id, cleared_page_ids)`；Service 复用统一的 cleared 同步逻辑（清内存树绑定、移除快照旧页、同步 `sync_prompt_todo_bound_flag` / `prompt_resize_pending`），与 `SetPromptPageTodoBinding` 对齐。
- **状态**：已修复

### P1-3 `load_todos` / `reload_saved_prompt_bindings` 收敛后未同步已载入工作区内存树
- **位置**：`src/db/service.rs:149-161`、`src/db/service/workspace.rs:459-475`、`src/db/prompt_todo.rs:382-454`
- **错误原因**：收敛只替换 `saved_prompt_bindings` 快照；`DeleteFolder` / `DeleteWorkspaceHistory` 触发重载收敛时，其它已载入工作区内存树仍保留被收敛掉的绑定，内存与 DB/快照不一致。
- **修复**：`converge_prompt_todo_bindings` 返回 `(kept_bindings, cleared_page_ids)`；Service 在替换快照前清理已载入内存树并移除对应快照，同时同步绑定标记/重排标志。
- **状态**：已修复

### P1-4 Sticky 行截断省略号 `…` 被 token 着色（违反 design §4.4）
- **位置**：`src/ui/main_content/lx/history/sticky.rs:365-368, 382-436`
- **错误原因**：先 `truncate_with_ellipsis` 再 `scan_plain`；裸 URL/标题/引用等 token 会吞掉行尾，导致追加的 `…` 被染成 `Url`/`Heading`/`Quote`/`Marker`，而规范要求省略号保持普通正文色。
- **修复**：记录是否截断并在 token 扫描/绘制时把高亮范围截止到追加的 `…` 之前，`…` 用 `chat_user_text_with(bg)` 绘制。
- **状态**：已修复

### P1-5 Sticky 行对粘贴芯片与折叠后块前缀误着色
- **位置**：`src/ui/main_content/lx/history/sticky.rs:154-211, 331-436`
- **错误原因**：
  1. `sticky_text` 已把 `<pasted-...>` 投影为 `[Pasted ...]` 标签并丢失芯片范围，`scan_plain` 会把加粗等包裹中的标签一并着色，违反 G7 / 芯片不套 Markdown 规范；
  2. `sticky_text` 把 `\n` 折叠为空格后再整段扫描，代码围栏/标题/引用跨原逻辑行吞并整行（如 ` ```rust fn main... ` 整行被当 `Marker`）。
- **修复**：计算摘要时保留投影芯片区间与原始逻辑行 token（扫描前屏蔽芯片标签字节，按行扫描后再映射到折叠后的单行文本）；绘制时芯片区间使用 `pasted_chip_with(kind, custom_paste_items)`，普通区间按 token 着色，其余正文色；截断 `…` 保持正文色。
- **状态**：已修复

### P1-6 `reload_tree` 与 Temp 抢占的 `UnbindAllPromptTodoPages` 竞态可复活旧绑定
- **位置**：`src/app/update/prompt/todo_bind.rs:219-267`、`src/app/update/prompt/mod.rs:120-178`、`src/db/service/workspace.rs:170-172`
- **错误原因**：同一 pump 中若 `SetActivePage`/`CreatePage` 触发 `reload_tree` 先读回尚未解绑的 `Saved` 页写回内存与快照，随后 `UnbindAllPromptTodoPages` 仅写 DB 不清内存/快照，最终 Temp 与 Saved 在内存同时绑定，违反 I1/I2。
- **修复**：`UnbindAllPromptTodoPages` 写入成功后按 `targets` 清理所有已载入工作区内存树中的 Saved 页绑定与快照旧条目（保留 Temp 页），并同步绑定标记/重排标志；失败沿用 `todo_write` 的失败反馈。
- **状态**：已修复

### P1-7 合并两条已绑定 Todo 到同一聚合组会产生多页共绑
- **位置**：`src/app/update/todo/drag.rs:108-114`、`src/app/update/todo/group.rs:185-189, 233-237`
- **错误原因**：拖拽合并 / `group_todo_with_next` / `group_todo_by_id_with_next` 只同步 Todo 状态，不做绑定收敛。若原两条分别被不同 Prompt 页绑定，合并后共享 `group_id`，内存与 DB 同时存在两个绑定，直到下次启动收敛前一直违反 I1。
- **修复**：合并完成后按新 `group_id` 的等价类收敛绑定：按 `updated_at DESC, page_id DESC` 保留最新一页，清理其余内存树/临时页/快照；保留者为 Saved 页时推 `Effect::SetPromptPageTodoBinding` 借 DB 事务清冲突，保留者为 Temp 页时推 `Effect::UnbindAllPromptTodoPages { targets }` 清旧 Saved 行。
- **状态**：已修复

### P1-8 `set_current_page_todo_binding` 在确认持久化键前就清理其它工作区绑定
- **位置**：`src/app/update/prompt/todo_bind.rs:152-278`
- **错误原因**：`Saved` 页若 `workspace_key` 为 `None`，先清空跨工作区内存与全局快照，随后因无 `workspace_key` 跳过 `SetPromptPageTodoBinding`，DB 未同步，违反 I2；同时 Effect 键（`persistence_key`）与快照键（`repo_key`）在 git worktree 下不一致时可能先删后未补写。
- **修复**：`Saved` 页在抢占清理前先校验 `workspace_key`，缺失时直接返回 `false` 不做任何清理；快照更新统一按 `repo_key` 口径，Effect 仍以 `workspace_key` 供服务层映射到 `prompt_key_for`。
- **状态**：已修复

---

## P2（次要问题 / 规范与测试缺口）

### P2-1 `converge_prompt_todo_bindings` 未清理空/空白 `todo_binding_id` 的脏行
- **位置**：`src/db/prompt_todo.rs:424-426`
- **错误原因**：解码失败（未知 kind 或空白 id）时仅 `continue`，脏行永久保留，不符合“收敛清空非法绑定”的语义。
- **修复**：解码失败的页 id 同样加入 `duplicates` 置空并落库。
- **状态**：已修复

### P2-2 `list_all` / `converge` 与 `clear_conflicting_pages` 对 `w.path IS NULL` 口径不一致
- **位置**：`src/db/prompt_todo.rs:349, 393`
- **错误原因**：`workspace.path` 可空；只读/收敛查询跳过 `w.path IS NULL` 行，但清理会命中它。影响极小（仅无路径遗留工作区），但需明确口径。
- **修复**：保留跳过行为（快照模型要求稳定路径键），在共用查询处补注释说明该口径；清理按 `(kind,id)` 匹配不受影响。
- **状态**：已修复（注释说明）

### P2-3 直接执行 `Effect::SetPromptPageTodoBinding` 不清理冲突的 Temp 页
- **位置**：`src/db/service.rs:562-603`
- **错误原因**：UI 路径由 reducer 清理 Temp 页，但直接泵送 effect 或异步竞态时只按 `cleared` Saved 页清理，Temp 页残留同目标绑定。
- **修复**：effect 成功后按 `state.todo.binding_targets_for_binding(binding)` 清理冲突页（排除当前 `page_id`，含 Temp 页），同步移除被清 Saved 页快照。
- **状态**：已修复

### P2-4 测试覆盖缺口：批量解绑退化、缺少边界用例
- **位置**：`src/db/prompt_todo/tests.rs:312-315`、`src/db/service/tests/prompt_todo.rs:938-1036`
- **错误原因**：`unbind_all_prompt_pages_for_todo_clears_item_and_group_across_workspaces` 未按 design 用 raw SQL 造跨区重复，清理全部落在 B 工作区；缺少 `PageMissing` 回滚、收敛同 `updated_at` 按 `page_id DESC` tie-break、悬挂绑定/空 `group_id` 等边界用例。
- **修复**：恢复 raw SQL 跨区重复种子；补充 `PageMissing` 回滚、收敛 tie-break、空 `group_id` 不误清、`clear_prompt_bindings_for_targets` / `clear_saved_prompt_bindings_for_pages` 单测及 reducer 跨工作区/`Temp` 排除场景。
- **状态**：已修复

### P2-5 `TokenKind::CodeBlock` / `Marker` 无前景色时在深色气泡上落到终端默认色
- **位置**：`src/ui/main_content/lx/history/paint.rs:682-684`、`src/ui/main_content/lx/history/sticky.rs:415-422`
- **错误原因**：`token_style(CodeBlock)`（`style::text()`）与 `token_style(Marker)`（`style::muted()`）`fg: None`，直接 `.patch(bg)` 保留 `Color::Reset`，浅色终端下深底对比不足。
- **修复**：新增统一辅助 `user_token_style(kind, bg)`：token 无前景时以 `chat_user_text_with(bg)` 为底再叠加 token 修饰符，有前景时 `token_style(kind).patch(bg)`；用户消息正文与 sticky 共用。
- **状态**：已修复

### P2-6 design/task 引用了错误的规范文件位置
- **位置**：`design.md:39, 473`、`task.md:111, 114`
- **错误原因**：粘贴折叠不套 Markdown 的规范实际位于 `docs/standards/tui-design-requirements.md:179`，`lx-message-block-display.md:179` 是 `resume_agent` 工具表行；`tui-design-requirements.md` 已同步更新，无需改 `lx-message-block-display.md`。
- **修复**：修正 design/task 中的引用位置并注明T3.4实际更新文件。
- **状态**：已修复

### P2-7 lx 高亮测试缺口：rewind 底色、sticky 截断/CJK/芯片
- **位置**：`src/ui/main_content/lx/history/tests/user_highlight.rs:130-170`、`.../tests/sticky.rs:557-594`
- **错误原因**：`preserves_surface_backgrounds` 未覆盖 rewind 选中态（`chat_user_target_bg`）；sticky 仅覆盖未截断 main-bg ASCII 文本。
- **修复**：补充 rewind 目标底色断言，以及 sticky 截断 token/省略号、CJK、芯片在加粗内不被 token 化、块前缀按原行着色等测试。
- **状态**：已修复

### P2-8 Temp 抢占依赖内存快照判断是否推 `UnbindAllPromptTodoPages`
- **位置**：`src/app/update/prompt/todo_bind.rs:213-227`
- **错误原因**：若启动收敛失败降级或外部进程写入新绑定，内存快照为空时 Temp 抢占不会推 `UnbindAllPromptTodoPages`，DB 旧 Saved 行残留。
- **修复**：按 design §3.3 保持“无旧绑定可不推”的语义，但在 design 中补充该降级边界说明；同时在内存同步与 effect 侧（P1-6）保证一旦推送即清理内存，避免竞态复活。
- **状态**：已修复（文档说明 + 服务同步加固）

---

## P3（清理与建议）

### P3-1 `DeleteWorkspaceHistory` 重复触发收敛；查询/解码逻辑重复
- **位置**：`src/db/service/workspace.rs:269, 283`、`src/db/prompt_todo.rs:341-441`
- **错误原因**：`reload_saved_prompt_bindings` 与 `load_todos` 都调 `converge_prompt_todo_bindings`；只读与收敛各自拷贝 SQL/行解码。
- **修复**：抽出共用 `query_raw_prompt_todo_bindings` 与 `decode` 路径；`DeleteWorkspaceHistory` 去掉多余的显式 `reload_saved_prompt_bindings`（由随后 `load_todos` 统一收敛与同步）。
- **状态**：已修复

### P3-2 reducer/工具层小清理
- **位置**：`src/app/update/prompt/todo_bind.rs:218`、`src/app/update/todo/prompt.rs:128-173`、`src/app/effects.rs:122`
- **错误原因**：忽略清理返回的 `bool`；`unbind_todo_prompt` 重复实现与 `clear_prompt_bindings_for_targets` 相同的遍历；Effect 注释未说明 Temp 抢占触发源。
- **修复**：复用 `clear_prompt_bindings_for_targets(&targets, None, None)` 并消费返回变化；补充 Effect 注释说明 Temp 抢占来源。
- **状态**：已修复

---

## 验证方式
- 受影响模块测试：
  - `cargo test db::prompt_todo`
  - `cargo test db::service::tests::prompt_todo`
  - `cargo test app::update::prompt::todo_bind`
  - `cargo test app::update::todo::tests`
  - `cargo test app::state::todo::prompt_binding`
  - `cargo test ui::main_content::lx::history`
- 静态检查：`cargo fmt`、`cargo clippy --all-targets -- -D warnings`
- TUI 交互与外观仍由用户运行 `cargo run` 确认。

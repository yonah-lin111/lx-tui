# Feature Code Review：`lx` 思考档位循环、Prompt 页绑定 Todo 与后台详情追问历史

- **审查对象**：worktree `.worktrees/lx-thinking-prompt-todo-detail-history`（分支 `feature/lx-thinking-prompt-todo-detail-history`，基准 `dev` `9ddd3671`，含未提交精修改动）
- **合并记录**：全部 P1–P3 修复与回归测试落地为 `703e3b6d`，经 `--no-ff` 合并入 `dev`（merge `f37a8460`，无冲突）；合并后 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、全量 `cargo test`（6246 passed, 8 ignored）通过，worktree 与分支已清理。
- **审查方式**：三路并行静态审查 + 关键调用链源码核验 + 项目规范（`AGENTS.md`、`docs/standards/`、`docs/web/`）逐条对照
- **严重度定义**：
  - **P0**：崩溃 / Panic / 不可逆数据丢失 / 安全破坏（**本次发现 0 项**）
  - **P1**：功能缺陷 / 跨工作区或撤销路径状态错写 / 交互边界破坏（**4 项**）
  - **P2**：明显渲染/交互/同步/规范超限问题（**10 项**）
  - **P3**：窄屏边界、视觉细节、防御性收口与文档/注释残留（**6 项**）

---

## P0（阻塞 / 崩溃 / 不可逆损坏）

- 无（未发现生产 `unwrap()` / `expect()`、越界 panic 或 SQLite 破坏性迁移）。

---

## P1（功能缺陷与状态错写）

### [P1-1] 多 worktree 共享 `repo_key` 时，`sync_all_bound_pages_from_todos` 会用旧正文覆写未保存编辑并重复发库写效应
- **关键点**：`src/app/update/prompt/todo_bind.rs:227-426`
- **错误原因**：
  - 同仓库主 checkout（如 `w = 0`，当前 `prompt_ws`）与 linked worktree（`w = 1`）共享同一棵 Prompt 树与 `(item_id, page_id)`。
  - 当前按工作区下标循环处理：步骤 1 对 `w = 0` 执行 `commit_prompt_buffer` 更新 `workspaces[0]` 并登记包含本地未保存修改的 `Effect::SavePromptContent`；但步骤 2 遍历到同 `repo_key` 的 `w = 1` 时，`workspaces[1].prompt_panel.tree` 仍持有旧正文，再次匹配同一 `(item_id, page_id)` 并发出第二条 `Effect::SavePromptContent { revision: 0, ... }`。
  - DB 顺序执行后第二条旧正文覆写数据库，且 `mark_prompt_page_persisted` 会同步把 `workspaces[0]` 的 `page.content` 覆写为旧正文（若此时 `revision == 0` 甚至误确认保存点）。
- **修复方案**：
  - 在 `sync_all_bound_pages_from_todos` 中以 `(repo_key / ws_idx, item_id, page_id)` 去重：优先使用活跃编辑缓冲（`state.prompt` 或 `ws.prompt`）同步出的最新正文，同步刷新同 `repo_key` 所有工作区内存中的对应 `page.content`（及干净停泊缓冲），每个持久化页最多发射一次 `Effect::SavePromptContent`。
- **状态**：[x] 已修复并附回归测试

### [P1-2] `Ctrl+Z` 撤销或回退历史快照时，会反向篡改已绑定 Todo 的状态
- **关键点**：`src/app/prompt/template.rs:170-193`、`src/app/update/editor.rs:157-172`、`src/app/update/prompt/todo_bind.rs:152-159, 192-224`
- **错误原因**：
  1. `Prompt::set_first_template_status` 是由系统自动对齐调用的（`/addTodo` 绑定、`(None, Some(_))` 刚插入 `/add` 块、Todo 面板状态同步），但它内部执行了 `self.record(EditKind::Other)`，在 `undo` 栈中留下了一步“未对齐前（`--end` 为 `Todo`）”的中间快照。
  2. `apply_editor` 在 `EditorCommand::Undo` / `Redo` 之后无条件调用 `sync_bound_todo_after_prompt_edit`。
  3. 因此，当页已绑定 `Done` Todo 且插入 `/add` 或改过正文后按 `Ctrl+Z`（哪怕撤销的是绑定前的输入），`Undo` 恢复旧的 `--end` 快照，紧接着触发 `Some(Done) -> Some(Todo)`，把 `TodoPanel` 与数据库中的已完成 Todo 反向改回 `Todo`。
- **修复方案**：
  - `set_first_template_status` 改为原地更新并调用 `mark_dirty()`，不再额外压入中间 `undo` 快照（保证插入 `/add` 后单步 `Ctrl+Z` 完整撤回）。
  - `apply_editor` 中 `EditorCommand::Undo | EditorCommand::Redo` 不触发 Page → Todo 反向状态写库；若页已绑定 Todo 且恢复后的文本仍存在闭合 `&&&` 块，则保持与绑定 Todo 当前状态对齐。
- **状态**：[x] 已修复并附回归测试

### [P1-3] BTW 粘贴（`handle_lx_paste`）与 Subagent/BTW 剪切（`cut_lx_selection`）未退出历史浏览态
- **关键点**：`src/event/paste.rs:58-102`、`src/event/input.rs:556-560`
- **错误原因**：
  - BTW 编辑态粘贴走 `paste::handle_lx_paste`，在 `insert_str` / `paste_open` / `begin_text_paste`（以及取消折叠粘贴面板）路径上均未调用 `end_history_browse()`。
  - `cut_lx_selection` 只在主输入框分支（`event/input.rs:584`）调用了 `end_history_browse()`，在 `btw_editing() || agents_editing()` 分支（`556-560`）遗漏。
  - 导致在浏览历史后执行粘贴或剪切，编辑器仍停留在 `history_browsing() == true`：后续按 `Esc` 会先吞键只退浏览态而不退出编辑，在末尾按 `↓` 会用旧草稿覆盖已粘贴/剪切后的文本。
- **修复方案**：
  - 在 `handle_lx_paste` 取消或插入/打开粘贴面板后调用 `end_history_browse()`；
  - 在 `cut_lx_selection` 的 `btw_editing() || agents_editing()` 分支于 `text.is_some()` 时补调 `end_history_browse()`。
- **状态**：[x] 已修复并附回归测试

### [P1-4] `pane_content_inner` 仍调用三参 `prompt_body_split`，导致拖选与自动滚动越界进入底部 Todo 栏
- **关键点**：`src/event/mouse/hit.rs:805-826`（关联 `src/event/mouse/drag.rs:601,622`、`src/event/mouse/wheel.rs:443`、`src/event/mouse/hover.rs:359-367`）
- **错误原因**：
  - `pane_content_inner` 对 `state.prompt.id()` 调用了不含 Todo 栏高度的三参 `prompt_body_split`，返回矩形底边直接覆盖底部 Todo 栏，而渲染与 `resize_panes` 均使用 `prompt_body_split_with_todo` 缩减了 `main.height`。
  - 结果是在存在底部 Todo 栏时，拖拽文本选区会越过编辑器下沿继续选中被遮挡行，且边缘自动滚动底线判定失效。
- **修复方案**：
  - `pane_content_inner` 在 `pane == state.prompt.id()` 分支改用 `crate::ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state)`（`hover.rs:359-367` 同步统一）。
- **状态**：[x] 已修复并附回归测试

---

## P2（明显交互、渲染、同步与规范超限问题）

### [P2-1] `DetailComposer` 处于 `@` 提及面板可见态时编辑文本未退出历史浏览态
- **关键点**：`src/app/update/pane/task_page.rs:252-254, 355-367`、`src/app/update/chat/btw/input.rs:43-45, 358-360`
- **错误原因**：历史召回以 `@...` 结尾的条目会自动打开 `@` 面板（`mention_visible() == true`），此时若继续键入过滤字符、`Backspace` 或确认候选，事件在进入 `history_route_for` 前被面板分支消费，但面板消费分支未调用 `end_history_browse()`。
- **修复方案**：在 `apply_agent_mention_input`、`btw::input::apply_composer_panel_input` 消费编辑按键（`apply_editor_edit` 返回 `true`）或确认 `@`/面板项时同步调用 `end_history_browse()`。
- **状态**：[x] 已修复并附回归测试

### [P2-2] `Lx::apply_history_text` 无条件调用 `shell::split_mode`，导致 `DetailComposer` 召回 `!` 开头历史时吞掉 `!`
- **关键点**：`src/app/state/lx.rs:902-919`
- **错误原因**：`DetailComposer` 构造时 `no_shell = true`，发送时保留字面量 `!cmd`；但 `↑`/`↓` 召回时 `apply_history_text` 无条件执行 `shell::split_mode(text)`，将首部 `!`/`！` 剥除并把 `input_mode` 改为 `Shell`，再次发送读取 `composer.text()` 时首字符 `!` 丢失。
- **修复方案**：在 `apply_history_text` 仅当 `!self.plain && !self.no_shell && self.entry != LxEntry::AiWeb` 时调用 `shell::split_mode(text)`，否则保持 `(LxInputMode::Chat, text.to_string())`。
- **状态**：[x] 已修复并附回归测试

### [P2-3] `todo_bar` 悬停绘制宽字符未标记 `Skip`，且 `.patch(row_bg)` 顺序反了抹掉 `InProgress` 青色前景
- **关键点**：`src/ui/right_panel/prompt/todo_bar.rs:100, 119-169`
- **错误原因**：
  1. `tree::fill_row` 先填充 `' '`（`CellDiffOption::None`），而 `tree::paint_text` 跳步 `x += width` 时未对双宽 CJK 字符续格标记 `CellDiffOption::Skip`，导致后端 diff 用空格覆盖 CJK 右半格。
  2. `status_style(*status).patch(row_bg)` / `text_style(*status).patch(row_bg)` 把含前景色的 `style::selection()` 放在 `.patch(...)` 右侧，覆写了 `InProgress` 的青色前景。
- **修复方案**：在 `todo_bar.rs` 使用 `buf.set_stringn` 绘制文本（自动标记宽字符续格 `Skip`），并将样式顺序改为 `row_bg.patch(...)`。
- **状态**：[x] 已修复并附回归测试

### [P2-4] `TodoChooser` 空态/无匹配占位行文案写在 `preview` 而非 `label`，导致居中渲染失效
- **关键点**：`src/ui/right_panel/prompt/panels.rs:518-522`（及 `:416`）对比 `src/ui/widgets/command_panel/items.rs:47-69`
- **错误原因**：`items::render_items` 仅在匹配 `CommandItem::Inline { label, preview: "", tag: "" }` 时执行居中占位绘制；`panels.rs` 将 `item.preview` 传入 `preview` 且 `label` 留空，落入普通左对齐列宽路径。
- **修复方案**：将 `SlashInsertion::Placeholder` 映射改为 `SlashRow::Inline { label: item.preview.clone(), preview: String::new(), tag: String::new() }`。
- **状态**：[x] 已修复并附回归测试

### [P2-5] 折叠态下在底部 Todo 分割线上滚动滚轮会暗中修改 `todo_scroll`
- **关键点**：`src/ui/right_panel/prompt/frame.rs:568-576`、`src/event/mouse/wheel.rs:495-508`
- **错误原因**：折叠态下 `prompt_todo_metrics` 仍返回 `Some((0, total))`，`scroll_prompt_todo` 内部执行 `visible.max(1)` 并推进 `todo_scroll`，虽画面无变化但展开时位置已偏移。
- **修复方案**：`prompt_todo_metrics` 在 `split.todo_visible_rows == 0` 时返回 `None`；`wheel.rs` 仍由 `prompt_todo_contains` 命中后直接 `return`，继续阻断滚轮穿透上方编辑器。
- **状态**：[x] 已修复并附回归测试

### [P2-6] 多种界面路径未清理 `prompt_todo_hover`，且 `press.rs` / `drag.rs` 漏处理 `prompt_todo_scroll_drag`
- **关键点**：`src/event/mouse/hover.rs:139-147, 187-294`、`src/app/update.rs:71-83`、`src/app/update/editor.rs:520-527`、`src/event/mouse/press.rs:51-66`、`src/event/mouse/drag.rs:266-277`
- **错误原因**：打开模态浮层、右栏折叠、释放 pin、鼠标进入 Prompt 命令面板时漏清 `prompt_todo_hover`；新一轮 `Down` 事件未兜底重置 `prompt_todo_scroll_drag`；拖拽分支缺少 `state.overlay.is_none()` 守卫。
- **修复方案**：补齐各路径对 `prompt_todo_hover` 与 `prompt_todo_scroll_drag` 的清理，并在 `drag.rs:266` 补加 `state.overlay.is_none()` 守卫。
- **状态**：[x] 已修复并附回归测试

### [P2-7] `move_prompt_recent` 与 `clamp_prompt_list_scroll` 未按当前底部 Todo 栏高度计算/钳制滚动偏移
- **关键点**：`src/app/update/prompt/recent.rs:221-223`、`src/app/update/prompt/mod.rs:271-280`、`src/app/update/pane.rs:914-920`
- **错误原因**：
  - `move_prompt_recent` 使用三参 `prompt_body_split` 估算 `recent` 可见条数，绑定 Todo 展开时高估 `visible`，导致键盘下移不触发滚动。
  - `clamp_prompt_list_scroll` 仅按 `todo_len.saturating_sub(1)` 钳制 `todo_scroll`，未扣除真实 `todo_visible_rows`。
- **修复方案**：`move_prompt_recent` 改用 `resize_panes` 同步好的 `panel_state.recent_visible.max(1)`；`PromptPanel` 新增 `todo_visible: usize` 并在 `resize_panes` 写入、`clamp_prompt_list_scroll` 中按 `todo_len.saturating_sub(panel.todo_visible.max(1))` 钳制。
- **状态**：[x] 已修复并附回归测试

### [P2-8] `TodoChooser` 打开期间在命令行内左右移动光标会无条件重置高亮与滚动
- **关键点**：`src/app/prompt/panel.rs:554-567`、`src/app/update/prompt/todo_bind.rs:78-82`
- **错误原因**：`todo_chooser_open()` 下只要光标未离开 `/addTodo ` 行，`settle_moved()` 调用 `refresh_slash_panel()` 会无条件写入 `PromptTodoAction::RefreshChooser(query)`，随后 `set_todo_chooser_entries` 将 `active` 与 `viewport` 归零。
- **修复方案**：在 `panel.rs` 记录/比对当前 `panel.trigger().query`（或在 `TodoChooser` 上保留一个“是否刚打开待填充”标记），仅当首次打开或 `query` 实际变化时才派发 `RefreshChooser`。
- **状态**：[x] 已修复并附回归测试

### [P2-9] `Effect::SetPromptPageTodoBinding` 未同步同仓库其余 worktree，且部分切页路径漏调 `sync_prompt_todo_bound_flag`
- **关键点**：`src/db/service.rs:465-470`、`src/app/update/prompt/items.rs:163-184`、`src/app/update/editor.rs:451-488`
- **错误原因**：`SetPromptPageTodoBinding` 写库后直接返回 `false`，未同步同 `repo_key` 其他工作区内存中对应页的 `todo_binding`；`open_temp_prompt` 与 `restore_prompt_view` 末尾未立即刷新 `sync_prompt_todo_bound_flag`。
- **修复方案**：在 `SetPromptPageTodoBinding` 写库后同步同 `repo_key` 其余工作区对应 `(prompt_id, page_id)` 的 `todo_binding` 并按需更新 `sync_prompt_todo_bound_flag`；在 `open_temp_prompt` 与 `restore_prompt_view` 补齐 `sync_prompt_todo_bound_flag(state)`。
- **状态**：[x] 已修复并附回归测试

### [P2-10] 本分支触及/加剧的生产与测试文件超出规范行数上限
- **关键点**：`src/ui/text.rs`（1092 行，上限 1000）、`src/app/prompt.rs`（1033 行，上限 1000）、`src/db/service/tests.rs`（1557 行，上限 1500）、`src/app/update/chat/tests.rs`（1553 行，上限 1500）
- **错误原因**：在已超限或临近上限的文件中继续叠加新分支、方法和测试用例，违反 `docs/standards/code-writing-standards.md:50-63`。
- **修复方案**：
  - 将 `src/ui/text.rs` 的 `tooltip_hint` 拆入 `src/ui/text/tooltip.rs`（`src/ui/text.rs` 降至 1000 行以内）；
  - 将 `src/app/prompt.rs` 中面板转发/辅助方法拆入 `src/app/prompt/panel.rs`（`src/app/prompt.rs` 降至 1000 行以内）；
  - 将 `src/db/service/tests.rs` 中的 `save_draft_and_binding_effect_persist_prompt_todo_bindings` 及相关 Todo 绑定服务测试拆入 `src/db/service/tests/prompt_todo.rs`（或子模块测试，使 `src/db/service/tests.rs` < 1500 行）；将 `src/app/update/chat/tests.rs` 中超出部分整理迁移使主测试文件 < 1500 行。
- **状态**：[x] 已修复并附回归测试

---

## P3（边界体验、视觉细节与文档残留）

### [P3-1] `todo_bar` 折叠按钮 `[▼]`/`[▲]` 继承了分割线的 `Modifier::DIM`
- **关键点**：`src/ui/right_panel/prompt/todo_bar.rs:77-83`
- **错误原因**：`render_rule` 先写入 `Modifier::DIM`，后续 `buf.set_stringn(..., style::accent())` 保留了原有 `DIM`（对比侧栏 `Agents` 按钮先 `cell.reset()`）。
- **修复方案**：写入 `[▼]`/`[▲]` 前先对 `btn` 区间 cell 执行 `cell.reset()`。
- **状态**：[x] 已修复并附回归测试

### [P3-2] 极窄面板下 `TodoChooser` 强制 `.max(12)` / `.max(4)` 导致尾部 `(+N)` 被硬截断
- **关键点**：`src/ui/right_panel/prompt/panels.rs:381-383, 458-469`
- **错误原因**：人为把 `content_avail` 抬高到 `12`、`member_w` 抬高到 `4`，使窄面板下行宽超出 `inner.width`，`Paragraph` 渲染时硬切末尾 `(+N)` / `…`。
- **修复方案**：改按真实 `panel_width.saturating_sub(marker_cols + 5).max(1)` 与 `content_avail.saturating_sub(prefix_w + branch1.width()).max(1)` 计算预算。
- **状态**：[x] 已修复并附回归测试

### [P3-3] `rewind.selected` 选中态下按 `Ctrl+T` 穿透切换思考档位
- **关键点**：`src/app/update/chat/thinking.rs:47-60`
- **错误原因**：仅拦截 `lx.rewind.panel.is_some()`，未拦截双击 `Esc` 后的 `lx.rewind.selected.is_some()`。
- **修复方案**：在守卫条件补充 `|| lx.rewind.selected.is_some()`。
- **状态**：[x] 已修复并附回归测试

### [P3-4] `ordered_variant_keys` 未知键字典序兜底大小写敏感
- **关键点**：`src/app/update/chat/thinking.rs:25-34`
- **错误原因**：`.then_with(|| left.cmp(right))` 按 ASCII 字节序比较，大写键排在小写键前。
- **修复方案**：改为 `.then_with(|| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase())).then_with(|| left.cmp(right))`。
- **状态**：[x] 已修复并附回归测试

### [P3-5] `composer::clear` 未同步 `end_history_browse()`，且 `create_prompt_page_with_binding` 错误码不准确
- **关键点**：`src/app/update/chat/composer.rs:350-357`、`src/db/prompt_todo.rs:149-151`
- **错误原因**：`composer::clear` 直接 `editor.clear()` 存在浏览游标残留风险；`create_prompt_page_with_binding` 在缺失 `workspace_prompt` 时沿袭旧写法返回 `DbError::WorkspaceMissing`。
- **修复方案**：`composer::clear` 补调 `editor.end_history_browse()`；`create_prompt_page_with_binding` 改为 `Err(DbError::PromptMissing)`。
- **状态**：[x] 已修复并附回归测试

### [P3-6] `SLASH_TAG_TODO` 常量未复用，且文档/注释残留 `Ctrl+T` 折叠描述
- **关键点**：`src/app/markdown/slash.rs:382`、`docs/standards/tui-design-requirements.md:129`、`src/app/update/chat/viewport.rs:703`、`src/ui/main_content/lx/history/tool.rs:110`
- **错误原因**：`CommandSource::Todo.label()` 返回字面量 `"todo"` 未复用 `text::SLASH_TAG_TODO`；三处文档/注释仍残留旧 `Ctrl+T` / `^t` 折叠说明。
- **修复方案**：统一复用 `text::SLASH_TAG_TODO` 并清理三处旧 `Ctrl+T` / `^t` 描述。
- **状态**：[x] 已修复并附回归测试

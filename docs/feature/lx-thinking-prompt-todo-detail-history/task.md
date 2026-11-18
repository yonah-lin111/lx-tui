# `lx` 思考等级快捷键循环、Prompt 页绑定 Todo 与后台详情追问输入历史实施任务

- 状态：**已合并到 `dev`（merge `f37a8460`）；Tasks 1–7 全部完成，工作区与分支已清理**
- 关联设计：`docs/feature/lx-thinking-prompt-todo-detail-history/design.md`
- 审查报告：`docs/feature/lx-thinking-prompt-todo-detail-history/review.md`

---

## 1. 需求与边界确认（Grill Me 已完成）

- [x] **问题 1（需求 1 - `Ctrl+T` 键位冲突）**：直接释放 `Ctrl+T`（不再保留快捷键折叠/展开最近一条思考块，保留鼠标点击折叠）。
- [x] **问题 2（需求 1 - 循环范围与顺序）**：仅循环模型当前可用的具体思考档位；Native 按语义深度递增排序（`none`/`off` → `minimal` → `low` → `medium` → `high` → `xhigh` → `max` → 未知键字典序）；同步支持 AI Web（`web-deepseek`: `deepthink ↔ off`、`web-gemini`: `low → medium → high`）；不支持思考的模型静默无操作。
- [x] **问题 3（需求 1 - 持久化与通知）**：仅在 `lx` 主输入态触发，复用 `finish_model_selection`（即时刷新状态栏黄字 `variant`、无 toast、写入会话 DB 与 `ai.json` `defaultModel`，有消息时写入可自动合并的 `ModelSwitchNoticeView`）。
- [x] **问题 4（需求 2 - `/` 命令与候选范围）**：新增 `/addTodo` 与 `/removeTodo` 命令（非代码块任意位置可用，`/removeTodo` 仅当前页已绑定时显示）；`/addTodo` 打开二级选择器 `TodoChooser`，仅列出今天（`today_date`）条目与聚合组（树形同款对齐、无日期/无 `[todo]` 标签，已绑定项标 `❯`）；确认后清空命令行文本并保留当前空行。
- [x] **问题 5（需求 2 - 绑定存储与 Temp Prompt）**：SQLite `workspace_prompt_page` 新增 v36 迁移持久化绑定目标（单条 `id` 或聚合组 `group_id`）；Temp prompt 内存支持绑定并在 `SaveDraft` 保存入库时自动继承。
- [x] **问题 6（需求 2 - 底部固定栏布局与 `recent` 共存）**：绑定 Todo 固定在最底部（`recent` 展开时位于其上方）；对齐 `recent` 分割线外观 `todo` + `[▼]`/`[▲]`（折叠态占 1 行贴底，展开态底部内留 1 行空行），单条直接显示，聚合组以 `┌─ / ├─ / └─` 树形展示，矮屏保护收起以保住编辑区。
- [x] **问题 7（需求 2 - 底部栏交互与状态同步）**：支持点 `[▼]`/`[▲]` 折叠展开、点 Todo 内容区任意位置统一跳至 `Todo` 标签页并选中对应条目（正文悬停保持高亮但不显示 Tooltip）；Todo 与 Page 首个闭合 `&&&` 模板块支持双向状态同步；删除或聚合组解散后显示灰色失效占位以便 `Ctrl+Z` 撤销恢复。
- [x] **问题 8（需求 3 - 目标输入框范围）**：仅指 Subagent 与 BTW 后台详情的追问输入框 `DetailComposer`（列表搜索框维持 `↑`/`↓` 选条目）。
- [x] **问题 9（需求 3 - 缓存作用域与交互规则）**：在 `AppState` 分别维护 `agent_detail_history` 与 `btw_detail_history`（纯内存、各上限 100 条、去重置顶、不落库）；交互完全复用主 `lx` `HistoryBrowse`（文首 `↑`、文末 `↓`、草稿保留、面板优先、`Esc` 先退出浏览态）。

---

## 2. 实施步骤拆解

### Task 1：实现 `lx` `Ctrl+T` 循环切换模型思考等级（需求 1）
- [x] **1.1 键位与动作重构（`src/app/actions.rs`、`src/input/mod.rs`、`src/app/update/pane.rs`）**
  - 将 `LxInput::ToggleThinking` 替换为 `LxInput::CycleThinking`。
  - `lx_input_key` 中 `(true, false, KeyCode::Char('t' | 'T'))` 映射为 `Some(LxInput::CycleThinking)`。
  - `apply_lx_input` 中 `LxInput::CycleThinking` 分派至 `super::chat::cycle_thinking_variant(state, pane_id)`。
- [x] **1.2 思考强度排序与循环切换逻辑（`src/app/update/chat/slash.rs` 或拆出 `src/app/update/chat/thinking.rs`）**
  - 实现 `ordered_variant_keys` 语义排序，并接入 `variant_keys_for_pane`（使 `/model` 与 `Ctrl+T` 排序一致）。
  - 实现 `cycle_thinking_variant(state, pane)` 与 `ai_web_current_selection(lx)`，覆盖 Native 模型、AI Web（Gemini / Deepseek / Grok）以及不支持思考/非可用入口的静默 no-op。
  - 复用 `finish_model_selection` 完成状态栏更新、DB 落库、`ai.json` 写回与时间线切换提示。
- [x] **1.3 清理废弃路径与文档（`src/app/update/chat/viewport.rs`、`src/app/update/chat/mod.rs`、文档）**
  - 移除无用的 `toggle_latest_thinking` 及其 re-export（保留鼠标点击使用的 `toggle_thinking_at`）。
  - 同步更新 `docs/standards/tui-design-requirements.md` 与 `src/skills/assets/lx-guide/references/commands-and-mentions.md` 中的 `Ctrl+T` 说明。
- [x] **1.4 单元测试**
  - `src/input/process_keys.rs`：验证 `Ctrl+T` 映射为 `LxInput::CycleThinking`。
  - `src/app/update/chat/tests/`：覆盖 Native 多档位按深度递增循环、到末尾回绕首档、无 variants 静默、AI Web（Deepseek/Gemini/Grok）切换、浮层/`TaskPage`/面板打开时不穿透触发、以及与 `finish_model_selection` 的状态栏与切换记录一致性。

### Task 2：数据库与领域模型支持 Prompt Page 绑定 Todo（需求 2 - 数据层）
- [x] **2.1 绑定类型与 DB v36 迁移（`src/db/mod.rs`、`src/db/migration/schema.rs`、`src/db/migration.rs`）**
  - 定义 `PromptTodoBinding { Item(String), Group(String) }`，在 `PromptPageRecord` 新增 `pub todo_binding: Option<PromptTodoBinding>`。
  - `SCHEMA_VERSION` 升至 `36`，新增 `SCHEMA_V36_PROMPT_PAGE_TODO` 与 `migrate_v36_prompt_page_todo`（增量 `ALTER TABLE` 添加 `todo_binding_kind` 与 `todo_binding_id`）。
  - 更新 `list_prompts` 查询两列并解析；更新 `create_prompt` / `fork_prompt_page` 支持写入页绑定；新增 `Database::set_prompt_page_todo_binding(page_id, binding)`。
- [x] **2.2 `PromptPage`、`PromptPageDraft` 与异步 Effect 接入（`src/app/prompt/tree.rs`、`src/app/effects.rs`、`src/db/service/`、`src/app/update/prompt/draft.rs`）**
  - `PromptPage` 与 `PromptPageDraft` 新增 `pub todo_binding: Option<PromptTodoBinding>`；确保 `TempPrompt` 升格保存（`SaveDraft`）时携带每一页的 `todo_binding` 一并落库。
  - 新增 `Effect::SetPromptPageTodoBinding { workspace, prompt_id, page_id, binding }` 并在 `db/service` 处理。
- [x] **2.3 `TodoPanel` 绑定解析、候选汇总与联动操作（`src/app/state/todo.rs` 或拆出 `src/app/state/todo/binding.rs`）**
  - 定义 `ResolvedTodoBinding::{Item, Group, Missing}` 与 `TodoBindCandidate::{Item, Group}`。
  - 实现 `TodoPanel::resolve_bound_todo`（跨 `selected_date` 与 `other_dates` 查找；聚合组要求 `count >= 2` 才有效，否则 `Missing`）。
  - 实现 `TodoPanel::bind_candidates`（选中日期 + 今天全部 + 其余日期未完成；聚合组折叠为整体）及关键词过滤方法。
  - 实现 `TodoPanel::cycle_bound_status`（原地切换单条或整组状态，返回变更 `TodoRecord` 集合）与 `TodoPanel::jump_to_bound`（切日期并选中高亮）。
- [x] **2.4 数据库与模型单元测试**
  - `src/db/tests.rs` & `src/db/service/tests.rs`：验证 v35 → v36 迁移幂等与旧数据保留、`set_prompt_page_todo_binding` 读写/清空、`SaveDraft` 携带 Temp 页绑定落库。
  - `src/app/state/todo/tests.rs`：验证单条/聚合组解析、拆组/删除退化为 `Missing`、`Ctrl+Z` 恢复后重新解析、跨日候选收集与状态切换。

### Task 3：Prompt `/todo` 斜杠命令与 `TodoChooser` 二级选择器（需求 2 - 交互绑定）
- [x] **3.1 `/todo` 命令与 `TodoChooser` 类型定义（`src/app/markdown/slash.rs`、`src/ui/text.rs`）**
  - 在 `src/ui/text.rs` 集中添加 `/todo`、选择器标题 `Todo`、`Unbind current todo`、空态/无匹配提示及底部 Todo 栏英文文案与 Tooltip。
  - 在 `src/app/markdown/slash.rs` 新增 `CommandSource::Todo`、`SlashItem::todo()`、`SlashInsertion::{TodoChooser, TodoBind, TodoUnbind}` 与 `SlashPanelKind::TodoChooser { line }`；在 `BlockContext::Normal` 与 `Template/Supple` 均纳入 `/todo`。
- [x] **3.2 `Prompt` 与 `update::editor` 动作桥接（`src/app/prompt/panel.rs`、`src/app/prompt.rs`、`src/app/update/editor.rs`、`src/app/update/prompt/todo_bind.rs`）**
  - `Prompt` 新增 `pending_todo_action: Option<PromptTodoAction>`，确认 `/todo` 时回显 `/todo ` 并置 `OpenChooser`，确认选择器条目时触发 `Bind` / `Unbind`。
  - 实现 `flush_prompt_todo_action(state)`：打开 `TodoChooser` 填充 `state.todo.bind_candidates()`（已绑定时首项置入 `Unbind`）；输入过滤关键词时同步刷新 `TodoChooser` 匹配列表；确认绑定/解绑时消费 `/todo ...` 命令行、更新页绑定并发送持久化 Effect、置 `prompt_resize_pending = true`。
  - 在 `src/ui/right_panel/prompt/panels.rs` 适配 `TodoChooser` 的标题 `Todo` 与条目 `[todo]` 标签/状态图标展示。
- [x] **3.3 单元测试**
  - `src/app/markdown/tests.rs` & `src/app/prompt/tests.rs` & `src/app/update/prompt/tests.rs`：验证块外/块内 `/todo` 触发、围栏代码块内不触发、关键词过滤、`Unbind` 首项、替换已有绑定、命令行消费与单步撤销。

### Task 4：Prompt 底部固定 Todo 栏几何、渲染与事件交互（需求 2 - 界面与鼠标）
- [x] **4.1 几何分割扩展（`src/app/prompt/geometry.rs`、`src/app/prompt/tree/panel.rs`、`src/app/state.rs`）**
  - 扩展 `PromptBodySplit` 增加 `todo_divider` / `todo_text` / `todo_scrollbar` / `todo_visible_rows`，实现 `prompt_body_split_with_todo`（最底固定 Todo 栏，之上为 `recent` 抽屉，顶部为 `main`）。
  - `PromptPanel` 新增 `todo_scroll: usize`（切页/换绑归零）；`AppState` 新增 `prompt_todo_hover` 与 `prompt_todo_scroll_drag`。
  - 确保 `resize_panes` 同步按包含绑定 Todo 行高的新分割重算 `state.prompt.resize(...)`。
- [x] **4.2 底部 Todo 栏渲染（新建 `src/ui/right_panel/prompt/todo_bar.rs`，更新 `src/ui/right_panel/prompt/frame.rs`、`mod.rs`）**
  - 实现 `bound_todo_layout`（纯布局函数，统一计算内容视觉总行高、`[x]` 关闭矩形、`[ ]` 状态框矩形与每行映射，供渲染与鼠标命中共用）。
  - 渲染 `├─ todo ─── [x] ─┤` 分割线，以及单条（状态框 + 优先级徽标 + 折行文本）、聚合组（`┌─ / ├─ / └─` 树形连线 + 居中唯一状态框 + 组最高优先级徽标）和失效占位行（`Bound todo no longer exists`），溢出时绘制 `▐` 滚动条。
  - 在 `frame.rs` 的 `render_body` 中（仅 `PromptMode::Editor`）接入底部 Todo 栏绘制并暴露 `prompt_todo_*` 几何命中辅助函数。
- [x] **4.3 鼠标点击、滚轮、悬停与拖拽接入（`src/event/mouse/`、`src/app/update/prompt/todo_bind.rs`）**
  - 在 `update/prompt/todo_bind.rs` 实现 `unbind_current_page_todo`、`toggle_current_page_bound_todo_status`、`jump_to_current_page_bound_todo`、`scroll_prompt_todo`、`set_prompt_todo_scroll`。
  - 在 `src/event/mouse/press.rs`、`wheel.rs`、`hover.rs`、`drag.rs`、`hit.rs` 接入 `[x]` 解绑、`[ ]` 状态切换、条目跳转 `Todo` 标签页、独立滚动条与 Tooltip 提示。
- [x] **4.4 几何、渲染与事件测试**
  - `src/app/prompt/geometry/tests.rs`：验证无绑定兼容、`recent` + 绑定 Todo 共存顺序、最底固定与矮屏压制边界。
  - `src/ui/right_panel/prompt/tests/`：验证单条/聚合组树形/失效占位渲染与 `[x]`/`[ ]` 命中矩形对齐。
  - `src/event/tests/`：验证点击 `[x]` 解绑、点击 `[ ]` 切换状态写库、点击正文跳转 `Todo` 页并选中目标、滚轮独立滚动。

### Task 5：Subagent 与 BTW 详情追问 `DetailComposer` 内存输入历史（需求 3）
- [x] **5.1 状态与通用历史路由（`src/app/state.rs`、`src/app/update/pane.rs`）**
  - 在 `AppState` 新增 `pub agent_detail_history: PromptHistory` 与 `pub btw_detail_history: PromptHistory`（纯内存、无 DB 持久化）。
  - 从 `lx_history_route` 提炼通用 `history_route_for(lx, entries, command, escape_allowed)`，供主聊天、`Agents` 与 `Btw` 共用。
- [x] **5.2 接入 Subagent `DetailComposer`（`src/app/update/pane/task_page.rs`）**
  - 在 `apply_agent_edit_input` 中（面板路由之后）接入 `history_route_for(..., state.agent_detail_history.entries(), ..., true)`。
  - 在 `submit_agent_edit` 成功发出 `SteerSubagent` / `SendSubagentUserInput` 后记录 `state.agent_detail_history.record(&text)`，并在 `composer.clear()` 前调用 `composer.editor_mut().end_history_browse()`。
- [x] **5.3 接入 BTW `DetailComposer`（`src/app/update/chat/btw/input.rs`、`events.rs`）**
  - 在 `btw::input::apply_input` 中（`/` 与 `panel_open` 之后）接入 `history_route_for(..., state.btw_detail_history.entries(), ..., true)`。
  - 在 `btw::events::on_accepted` 中记录 `state.btw_detail_history.record(&event.text)`，并在 `thread.composer.clear()` 前调用 `thread.composer.editor_mut().end_history_browse()`。
- [x] **5.4 单元测试**
  - `src/app/update/chat/tests/detail_history.rs`：验证 Subagent 与 BTW 各自 `↑`/`↓` 翻阅、草稿保留与还原、连续多行仅文首/文末触发、`/`/`@` 面板优先、`Esc` 先退浏览再退编辑、去重置顶与 100 条上限、两者历史互不干扰、切会话不丢失 BTW 缓存且无 DB Effect 产生。

### Task 6：Prompt Todo 交互精修（Grill Me 二次确认后调整）
- [x] **6.1 `/todo` 与 `/removeTodo` 保留当前空行 + `/removeTodo` 命令（`src/app/markdown/slash.rs`、`src/app/prompt/panel.rs`、`src/ui/right_panel/prompt/panels.rs`、`src/ui/text/workspace.rs`）**
  - `/todo` 与 `/removeTodo` 确认后仅清空命令行文本并把光标置于行首，保留当前空行（对齐 `/title`、`/gitWorkTree`）。
  - 新增 `/removeTodo` 命令（仅当前 Page 已绑定 Todo 时在 `/` 候选中出现），解除当前 Page 的 Todo 绑定而不删原 Todo 数据；从 `TodoChooser` 移除 `Unbind current todo` 首项。
- [x] **6.2 底部 Todo 栏由 `[x]` 关闭改为 `[▼]`/`[▲]` 折叠，内容区统一跳转（`src/app/prompt/geometry.rs`、`src/app/prompt/tree/panel.rs`、`src/ui/right_panel/prompt/todo_bar.rs`、`frame.rs`、`src/event/mouse/`）**
  - `PromptPanel` 新增 `todo_collapsed: bool`（绑定/换绑时自动展开）；折叠态在底部保留 1 行 `├─ todo ─── [▲] ─┤`。
  - 移除底部 Todo 栏状态点击切换与状态框独立悬停/Tooltip；点击 Todo 内容区任意位置（含状态图标列）统一跳转 `Todo` 标签页并选中对应条目。
- [x] **6.3 Todo 与 Page 闭合 `&&&` 模板块状态双向同步（`src/app/markdown/template.rs`、`blocks.rs`、`src/app/prompt/template.rs`、`src/app/state/todo/binding.rs`、`src/app/update/prompt/todo_bind.rs`、`src/app/update/editor.rs`、`src/app/update/todo/`）**
  - 首次绑定以 Todo 当前状态对齐 Page 闭合 `&&&` 块；`Todo` 面板切换状态或合并入组同步所有已绑定 Page；Page 已有 `&&&` 块状态变更（`Some(old) -> Some(new)`）同步更新绑定 Todo 并写库；无块 Page 新建 `&&&` 块（`None -> Some`）时自动采用已绑定 Todo 的当前状态。
- [x] **6.4 单元测试与事件测试补齐**
  - 更新并补充 `app::markdown::tests`、`app::state::todo::tests`、`app::prompt::geometry::tests`、`ui::right_panel::prompt::todo_bar::tests`、`app::update::prompt::todo_bind::tests` 与 `event::tests::prompt_todo`。
- [x] **6.5 `/addTodo` 改名、今日默认范围、双行优化与表头对齐（二次精修）**
  - `/todo` 改名为 `/addTodo`；`TodoPanel::bind_candidates` 改为固定仅收集今天（`today_date`）条目与聚合组。
  - `TodoChooser` 移除日期与 `[todo]` 标签，改为支持 1~2 行自适应的 `CommandItem::Stacked`（状态图标+优先级+文本，已绑定项以 `❯` 标记）。
  - 底部 `todo` 栏与 `recent` 抽屉分割线标题左对齐 `divider.x` 并改用 `style::border_title()`，`[▼]`/`[▲]` 与 `[x]` 按钮右对齐 `divider.right() - width`（与左侧 `Agents` 及右栏底栏同列），`[▼]`/`[▲]` 恒用 `style::accent()`。
- [x] **6.6 底部 Todo 栏内底空行 & `/addTodo` 树形同款对齐重构（三次精修）**
  - `prompt_body_split_with_todo` 在展开态底部 Todo 栏内部底端固定预留 1 行空行（`todo_height = (bound_todo_rows + 2).min(max_todo)`，`todo_height >= 3` 时内容区高度 `todo_height - 2`）。
  - `command_panel` 拆分 `items.rs` 并新增 `CommandItem::TreeRow`，`TodoChooser` 改用树形同款对齐渲染：保留彩色 `[ ]`/`[~]`/`[x]` 与 `P0`~`P3` 徽标，单条无框线且 2 行折行对齐正文首列并保持正文色，聚合组使用 `┌─`/`└─` 树形连接（≥3 条末行附 muted `(+N)`）。
- [x] **6.7 移除底部 Todo 栏正文 Tooltip（四次精修）**
  - 移除 `TooltipTarget::PromptTodoJump` 与 `PROMPT_TODO_JUMP_TOOLTIP`，保留 `[▼]`/`[▲]` 的 `PromptTodoCollapse` Tooltip、正文悬停高亮与点击跳转行为，并补充 `ui::tooltip::tests` 回归。

### Task 7：Code Review 缺陷修复与超限文件治理（对应 `review.md`）
- [x] **7.1 P1 修复（跨 worktree 同步、`Ctrl+Z` 撤销保护、DetailHistory 粘贴/剪切、`pane_content_inner` 几何）**
  - [P1-1] `sync_all_bound_pages_from_todos` 按 `repo_key` 与页身份去重，避免同仓库多 worktree 互相覆写未保存编辑并重复发库写效应。
  - [P1-2] `set_first_template_status` 改为原地对齐不压入多余中间 `undo` 快照，且 `Undo`/`Redo` 不反向改写 Todo 状态并保持与绑定 Todo 对齐。
  - [P1-3] `handle_lx_paste` 与 `cut_lx_selection`（`btw_editing() || agents_editing()` 分支）在生效后调用 `end_history_browse()`。
  - [P1-4] `pane_content_inner` 改用 `prompt_main_rect(view.right_panel, state)` 扣除底部 Todo 栏高度。
- [x] **7.2 P2 修复（DetailHistory 补完、`todo_bar` 渲染/滚轮/悬停、`TodoChooser` 占位与光标、多 worktree 绑定同步、超限文件拆分）**
  - [P2-1] `DetailComposer` `@` 面板可见态编辑与确认后退出历史浏览态；[P2-2] `apply_history_text` 对 `no_shell` 保留 `!` 前缀。
  - [P2-3] `todo_bar` 改用 `paint_text_in` 显式标记 `CellDiffOption::Skip` 与 `row_bg.patch(...)` 保留 `InProgress` 前景色。
  - [P2-4] `panels.rs` 占位行文案移入 `label` 恢复居中渲染；[P2-5] 折叠态 `prompt_todo_metrics` 返回 `None` 避免滚轮暗改 `todo_scroll`。
  - [P2-6] `hover.rs`、`update.rs`、`editor.rs`、`press.rs`、`drag.rs` 补全 `prompt_todo_hover` 与 `prompt_todo_scroll_drag` 清理及 `overlay` 守卫。
  - [P2-7] `move_prompt_recent` 计入底部 Todo 栏高度，`PromptPanel` 记录 `todo_visible` 并精确钳制 `todo_scroll`。
  - [P2-8] `TodoChooser` 仅在查询词变化时触发 `RefreshChooser`；[P2-9] `SetPromptPageTodoBinding` 同步同 `repo_key` 工作区，补齐 `open_temp_prompt`/`restore_prompt_view` 的 `sync_prompt_todo_bound_flag`。
  - [P2-10] 拆分超限文件：`src/ui/text.rs`（995 行）拆出 `src/ui/text/tooltip.rs`、`src/app/prompt.rs`（895 行）拆出面板辅助到 `panel.rs`、`src/db/service/tests.rs`（1459 行）拆出 `src/db/service/tests/prompt_todo.rs`、`src/app/update/chat/tests.rs` 迁出折叠历史回归到 `detail_history.rs`（<= 1500 行）。
- [x] **7.3 P3 修复（按钮 `DIM` 残留、窄屏预算、`rewind.selected`、`ordered_variant_keys`、`composer::clear`、常量与注释清理）**
  - [P3-1~6] 完成 `todo_bar` `[▼]`/`[▲]` cell reset、`panels.rs` 真实窄宽预算、`rewind::apply_input` 拦截 `CycleThinking`（及 `cycle_thinking_variant` 守卫 `rewind.selected`）、`ordered_variant_keys` 大小写无关兜底、`composer::clear` 退浏览态、`DbError::PromptMissing`、`SLASH_TAG_TODO` 复用与旧 `Ctrl+T` 文档/注释清理。
- [x] **7.4 回归测试补齐与全量门禁复验**

---

## 3. 质量验证门禁（实施完成后执行）

- [x] `rtk cargo fmt --check`
- [x] `rtk cargo clippy --all-targets -- -D warnings`
- [x] 精确跑受影响测试集（`input`、`db`、`app::prompt`、`app::state::todo`、`app::update::chat`、`app::update::prompt`、`ui::right_panel::prompt`、`event`），随后全量 `rtk cargo test`
- [x] 合并到 `dev`：`--no-ff` 合并 `feature/lx-thinking-prompt-todo-detail-history`（merge `f37a8460`），无冲突；合并后 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与全量 `cargo test`（6246 passed）通过
- [x] 用户已确认合入；`cargo run` 实机交互验证由用户在合并后的 `dev` 继续确认

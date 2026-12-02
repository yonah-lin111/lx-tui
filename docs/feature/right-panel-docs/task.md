# 右侧容器新增 `Docs` Tab — 执行任务清单 (`task.md`)

- **关联设计**：[`design.md`](design.md) | [`review.md`](review.md)
- **当前状态**：**已完成开发、Review 修复与 `dev` 合并校验（已合入 `dev`）**
- **行数硬约束**：所有新增及修改的生产文件必须严格 `< 1000` 行，单测试文件建议 `≤ 1000` 行；禁止生产代码出现 `unwrap()` / `expect()`；所有用户可见文案统一收敛至 `src/ui/text/` 且全英文。

---

## T1. SQLite Schema v48 迁移与 `db::docs` CRUD（`src/db/`）

**目标**：建立全局 `docs_folder` 与 `docs_item` 表及完整事务级 CRUD（含 **3 层嵌套** `depth 0/1/2`、防环与级联删除校验；`Prompt` 仍保持 2 层），升级 `SCHEMA_VERSION` 至 `48`。

- [x] `src/db/migration/schema/v48_docs.rs`（新建）：定义 `SCHEMA_V48_DOCS`（`docs_folder`、`docs_item` 建表与索引）。
- [x] `src/db/migration/schema/mod.rs`：注册 `mod v48_docs;` 并精确重导出 `SCHEMA_V48_DOCS`。
- [x] `src/db/migration/v48_docs.rs`（新建）：实现 `Database::migrate_v48_docs(&mut self) -> Result<()>`（事务建表 + `ensure_no_foreign_key_violation` + `user_version = 48`）。
- [x] `src/db/migration.rs`：声明 `mod v48_docs;`，在 `migrate()` 尾部追加 `if version < 48 { self.migrate_v48_docs()?; }`（必要时将 `migrate_v47_worktree_and_usage` 顺手迁入 `v47_worktree_and_usage.rs` 确保 `migration.rs` 稳居 `< 1000` 行）。
- [x] `src/db/docs.rs`（新建）：
  - 定义 `DocFolderRecord { id, parent_id, name }` 与 `DocRecord { id, folder_id, name, content, updated_at }`；
  - 实现 `list_doc_folders`、`list_docs`、`create_doc_folder`（3 层深度校验 `parent_depth < 2`）、`rename_doc_folder`、`delete_doc_folder`、`move_doc_folder`（自身/成环/`target_depth + 1 + subtree_height <= 2` 校验，分别返回 `FolderHasChildren` / `DepthExceeded`）、`create_doc`、`rename_doc`、`update_doc_content`、`move_doc`、`delete_doc`。
- [x] `src/db/mod.rs`：
  - `SCHEMA_VERSION: i64 = 48`；
  - `DbError` 新增 `DocMissing`（`Display` 与 `code() = "doc missing"`）；
  - 声明 `mod docs;` 并 `pub use docs::{DocFolderRecord, DocRecord};`。
- [x] `src/db/docs/tests.rs`（新建，通过 `#[cfg(test)] mod tests;` 挂载）：覆盖空库建表、v47→v48 升级幂等、全部 CRUD、3 层深度允许与第 4 层阻断、子树超 3 层移动阻断、成环阻断、级联删除。

**验收**：`rtk cargo test db::docs`、`rtk cargo test db::migration` 全绿。

---

## T2. `PromptFeatures` 编辑器门控与 Docs `/` 纯 Markdown 模板（`src/app/prompt/` & `src/app/markdown/` & `src/ui/right_panel/prompt/`）

**目标**：为 `Prompt` 引入 `SlashMode` 与 `PromptFeatures`（`FULL` / `DOCS`），让 Docs 开启 `SlashMode::Docs` 纯 Markdown `/` 模板（5 个内置命令 + 全局 `docsMD` 自定义命令）并精确禁用 `&&&`/`+++` 模板块与 Prompt 专属斜杠命令，零复制提供 Docs 所需的全部编辑与辅助面板内核。

- [x] `src/app/prompt.rs`：
  - 新增 `SlashMode { None, Prompt, Docs }` 与 `PromptFeatures { pub slash: SlashMode, pub templates: bool }`（`FULL`: `SlashMode::Prompt` + `templates: true`；`DOCS`: `SlashMode::Docs` + `templates: false`）；
  - `Prompt` 新增 `features: PromptFeatures`、`Prompt::with_features(id, features)`、`Prompt::new_docs(id)`、`Prompt::features(&self)`；
  - `protected_edit` 在 `!self.features.templates` 时直接返回 `false`；
  - `settle_panels` 在 `self.features.slash == SlashMode::None` 时跳过 `refresh_slash_panel()`。
- [x] `src/app/markdown/docs_slash.rs`（新建）：定义 `DocsSlashId`（`Note` / `Meeting` / `Checklist` / `Table` / `Callout`）、`DOCS_RESERVED_NAMES`、`docs_slash_content` 与 `docs_slash_filter`（仅保留 5 个内置纯 Markdown 模板 + 全局 `docsMD` `SlashInsertion::Raw` 自定义命令，屏蔽 `/gitWorkTree`/`/addTodo`/`/title` 等 Prompt 模板）。
- [x] `src/app/prompt/panel.rs`：`refresh_slash_panel` 按 `self.features.slash` 分派（`None` 清空早退、`Docs` 走 `docs_slash_filter`、`Prompt` 走原有全量过滤）。
- [x] `src/app/prompt/viewport.rs`：`visual_rows` 与 `line_gutter` 在 `!self.features.templates` 时跳过 `markdown::block_scan` 与 block gutter 计算。
- [x] `src/app/prompt/mention.rs`：`MentionState` 增加 `allow_block_binding: bool`（默认 `true`，`Prompt::new_docs` 置 `false`），`block_binding` 在关闭时早退 `None`。
- [x] `src/app/prompt/refer.rs`：`refresh_refer_panel` 在 `!self.features.templates` 时使用纯全文作用域（配合 `refer_shortcut.rs` 无模板结构行拦截的触发辅助 `refer_trigger_plain`），保证全篇文档内 `@` 引用均可快捷复用。
- [x] `src/ui/right_panel/prompt/mod.rs`：
  - `render_with_paste_items` 在 `!prompt.features().templates` 时传空 `infos`、跳过 `render_block_buttons` / `render_template_buttons`（并走 `ui::markdown::scan_plain`）；
  - 空文本占位文案按 `prompt.features().templates` 区分 `PROMPT_PLACEHOLDER` 与 `DOCS_PLACEHOLDER`。
- [x] 新增门控单测：验证 `Prompt::new_docs` 下 `SlashMode::Docs` 仅弹出 5 个纯 Markdown 模板与 `docsMD` 自定义命令（不含 `/gitWorkTree`/`/addTodo`/`/title`）、`&&&`/`+++` 按普通文本折行且无保护行/无块按钮，`@` 提及四 Tab / `References` 全文复用 / `md` `#` 块面板 / 粘贴面板均正常；现有 `Prompt` 测试 100% 不变。

**验收**：`rtk cargo test app::prompt`、`rtk cargo test ui::right_panel::prompt` 全绿。

---

## T3. `RightTab::Docs`、`FocusedContainer::Docs`、`Docs` 数据模型与 `Effect`（`src/app/docs/` & `src/app/state/`）

**目标**：建立全局 `DocsTree`、`DocsPanel`、`DocsDrag`、`DocsEffect` 与 `AppState` 焦点/可见性/动态根查询。

- [x] `src/app/state/interaction.rs`：`RightTab` 新增 `Docs`；`FocusedContainer` 新增 `Docs`；新增 `DocsDragSource`、`DocsDropMark`、`DocsDrag`（或放 `src/app/docs/panel.rs` 重导出）。
- [x] `src/app/docs/mod.rs`（新建）：导出 `tree`、`panel`、`effects`。
- [x] `src/app/docs/tree.rs`（新建）：实现 `DocsFolder`、`DocsItem`、`DocsRowKind`、`DocsRow`、`DocsDropHit`、`DocsTree`（`replace` 保留折叠态、`folder_depth`、`can_create_subfolder` 允许 `depth < 2` 支持 3 层嵌套、`doc_path` 返回 `/a/b/c/xxx` 或 `/xxx` 完整嵌套路径、`rows`、`filtered_rows`、`folder_of_row`、`item_of_row`、`From<DocFolderRecord>`、`From<DocRecord>`）。
- [x] `src/app/docs/panel.rs`（新建）：实现 `DocsMode { Tree, Editor }`、`DocsEditorStash`、`DocsPanel`（`pending_saves`、`editor_stash`、`enter_tree_view`、`tree_restore_target`、`rows`、`clamp_selection`）。
- [x] `src/app/docs/effects.rs`（新建）：定义 `DocsEffect` 枚举（Folder/Doc CRUD、Move、SaveContent）。
- [x] `src/app/effects.rs`：`Effect` 新增 `Docs(DocsEffect)`（仅增 1 个变体，保持 `< 1000` 行）；更新 `is_network_effect` 确认 `Effect::Docs` 走本地 DB 泵。
- [x] `src/app/state.rs` & `src/app/state/docs.rs`（新建）：
  - `AppState` 新增 `pub docs: Prompt`、`pub docs_panel: DocsPanel`、`pub docs_hover: Option<usize>`、`pub docs_drag: Option<DocsDrag>`、`pub docs_row_click: Option<(DocsDragSource, Instant)>`（`demo()` 初始化 `Prompt::new_docs(PaneId::alloc())`）；
  - `src/app/state/docs.rs` 实现 `docs_focused()`、`docs_panel_visible()`、`docs_mention_root()`（焦点终端实时 cwd → 回退激活工作区 cwd）；
  - `state.rs`：`compact_panel()` 将 `FocusedContainer::Docs` 映射至 `Some(CompactPanel::Right)`；`referenced_key()` 在 `right_tab == RightTab::Docs` 时取 `active_workspace.repo_key()`。
- [x] `src/app/docs/tests.rs`（新建）：覆盖 `DocsTree` 排序/折叠/过滤/祖先链、`DocsPanel` 模式与 stash。

**验收**：`rtk cargo test app::docs`、`rtk cargo test app::state` 全绿。

---

## T4. Persistence Service 接入（`src/db/service/docs.rs`）

**目标**：打通 `Effect::Docs(DocsEffect)` 的同步落库、惰性加载、失败回灌与退出兜底保存。

- [x] `src/db/service/docs.rs`（新建）：
  - `handles(effect: &Effect) -> bool`
  - `ensure_docs_loaded(&self, state: &mut AppState) -> bool`
  - `reload_docs_tree(&self, state: &mut AppState) -> bool`
  - `execute_docs_effect(&mut self, state: &mut AppState, effect: DocsEffect) -> bool`（全部 CRUD + `CreateDoc.open` 打开行为 + Move 失败回灌 DB 并弹精准 Danger Toast + `SaveContent` 确认/失败回调）。
- [x] `src/db/service.rs`：
  - 声明 `mod docs;`；
  - `execute()` 分派 `docs::handles(&effect)` → `self.execute_docs_effect(state, ...)`；
  - `pump()` 末尾追加 `self.ensure_docs_loaded(state)`；
  - `shutdown()` 在退出落库前追加 `update::commit_editing_doc(state)`。
- [x] `src/db/service/workspace.rs`：`reload_referenced` / `ensure_referenced_loaded` 同步 `state.docs.sync_referenced_folders(&folders)`。
- [x] `src/db/service/docs_tests.rs`（新建）：覆盖惰性加载、Folder/Doc CRUD、`CreateDoc { open: true/false }`、Move 非法落点回灌与 Toast、SaveContent 成功与失败、shutdown 兜底落库。

**验收**：`rtk cargo test db::service` 全绿。

---

## T5. Overlay 扩展与 `app::update::docs` 状态机（`src/app/overlay/` & `src/app/update/`）

**目标**：实现 Docs 全部纯状态转换（树导航/搜索/折叠/CRUD/拖拽/编辑/保存/右键菜单/浮层提交），以及右栏切换、焦点、紧凑布局、选区、`[refDir]` 与 Toast 锚点协同。

- [x] `src/app/overlay/mod.rs`：
  - `OverlayTarget` 新增 `DocsFolder { folder_id }`、`DocsItem { item_id }`、`DocsTree`、`DocsEditor { item_id }`（含 `DocsSelectionWrap` / `DocsPasteChip`）；
  - `NewNodeKind` 新增 `DocsFolder { parent_id }`、`DocsItem { folder_id, open }`；
  - `RenameTarget` 新增 `DocsFolder { folder_id }`、`DocsItem { item_id }`；
  - `MenuCommand` 新增 `NewDoc` / `NewDocFolder` / `NewDocSubFolder` / `EditDoc` / `RenameDocFolder` / `DeleteDocFolder` / `RenameDoc` / `DeleteDoc` / `CopyDocContent` / `DocsSelectAll`（`DeleteDoc` / `DeleteDocFolder` 纳入 `requires_confirm` 行内二次确认）。
- [x] `src/app/update/docs/`（新建子模块目录）：
  - `mod.rs`：`apply_docs_tree`（保留 `pending_saves` 脏正文、处理删除解绑）、`focus_docs`、`show_docs_tree`、`toggle_docs_panel_mode`、`restore_or_edit_selected_doc`；
  - `tree_view.rs`：树选中移动/单击/400ms 双击/回车打开或折叠/搜索框编辑与光标/滚动钳制/`select_docs_folder`/`select_docs_item`；
  - `items.rs`：`edit_docs_item`（stash 恢复历史）、`open_new_doc`、`open_new_doc_folder`、`commit_new_doc_node`、`commit_docs_rename`、`copy_docs_content`、`delete_docs_item`、`delete_docs_folder`；
  - `menu.rs`：`open_docs_item_menu`、`open_docs_folder_menu`、`open_docs_tree_menu`、`open_docs_editor_menu`、`open_docs_rename`；
  - `drag.rs`：`begin_docs_drag`（搜索非空禁拖）、`drag_docs_to`、`docs_drop_mark`、`finish_docs_drag`、`docs_drop_container`（3 层深度 `target_depth + 1 + subtree_height <= 2`、防环与 `TOAST_DOCS_MOVE_DEPTH` / `TOAST_DOCS_MOVE_NESTED` 校验）；
  - `save.rs`：`commit_editing_doc`（先 `paste_cancel`/`text_paste_cancel` 再入队 `DocsEffect::SaveContent`）、`mark_doc_persisted`、`reset_docs_autosave`、`save_docs_now`、`save_docs_shortcut`；
  - `editor.rs`：`apply_docs_editor(state, cmd)`（面板路由顺序：`Paste → Mention → Refer → Slash → Block`，含 `route_docs_slash_panel` / `select_docs_slash`；树态路由至搜索框与树导航；编辑态直接驱动 `state.docs` 并处理 `Ctrl/Cmd+L`、`SelectAll`、选区复制/剪切）。
- [x] 既有 `app/update/` 接线：
  - `src/app/update/right_panel.rs`：`focus_right_tab`、`select_right_tab`（切离 Docs 提交编辑并清理瞬态选区/面板/悬停/拖拽，切入置 `prompt_resize_pending = true`）、新增 `docs_panel_active`；
  - `src/app/update/compact_layout.rs`：`sync_compact_layout`、`toggle_compact_right`、`back_to_compact_chat`、`clear_compact_transition_drags` 纳入 `Docs`；
  - `src/app/update/selection/mod.rs`：`clear_selection`、`has_visible_selection`、`selection_text` 覆盖 `state.docs.id()` 与 `docs_panel.search`；
  - `src/app/update/pane.rs`：`resize_panes` 在 `*id == state.prompt.id()` 分支同步 `state.docs.resize(cols, rows)`；
  - `src/app/update/interaction.rs`：`tick` 追加 `tick_docs_autosave`、`next_deadline` 纳入 `state.docs` 自动保存与提及重扫截止时间、`show_toast_at` 放行 `state.docs.id()` 锚点；
  - `src/app/update/menu/mod.rs` & `src/app/update/dialog.rs`：分派 `Docs*` 菜单命令、`NewNodeKind::Docs*` 与 `RenameTarget::Docs*`；
  - `src/app/update/referenced.rs` & `src/app/update/referenced/search.rs`：`open_referenced_folder_menu` 支持 `RightTab::Docs && DocsMode::Editor`，关闭弹窗后的 Toast 锚点与搜索插入目标按 `state.right_tab` 分流到 `state.docs` 或 `state.prompt`。
- [x] `src/app/update/docs/tests.rs`（新建）：覆盖树操作、CRUD、拖拽校验、800ms 自动保存与 `revision` 竞争、切 Tab 保留编辑态与撤销栈恢复、紧凑布局与 `[refDir]` 插入回流。

**验收**：`rtk cargo test app::update::docs`、`rtk cargo test app::update::right_panel`、`rtk cargo test app::update::compact_layout`、`rtk cargo test app::update::selection` 全绿。

---

## T6. 文案集中与 UI 渲染层（`src/ui/`）

**目标**：渲染 `Prompt │ Docs │ Todo │ Web` 顶边框、`Global` 底边框（隐藏 `[pin]`）、Docs 工具栏/标题行完整路径/树视图/编辑视图/滚动条/辅助面板/Tooltip 与 Toast 锚点。

- [x] `src/ui/text/workspace.rs`：新增英文文案常量（`RIGHT_TAB_DOCS_LABEL = "Docs"`、`DOCS_PLACEHOLDER = "Write notes... (/ cmd, # md, @)"`、`DOCS_TREE_EMPTY`、`DOCS_TREE_SEARCH_PLACEHOLDER`、`DOCS_NEW_BUTTON_LABEL = "[+]"`、`MENU_DOCS_NEW_DOC`、`NEW_DOC_TITLE`、`RENAME_DOC_TITLE`、`TOAST_DOCS_SAVE_FAILED`、`TOAST_DOCS_MOVE_DEPTH`、`TOAST_DOCS_MOVE_NESTED`、tooltip 文案等），并在 `src/ui/text/mod.rs` 提供 `truncate_left_to_width`。
- [x] `src/ui/right_panel/docs/`（新建子模块目录）：
  - `geometry.rs`：`DocsToolbarButton { Mode, New, Undo, Redo, Folders, Save }`、工具栏按钮矩形与窄屏退让优先级、正文与滚动条区域计算；
  - `tree.rs`：渲染搜索框 `> search docs…`、分割线、3 层文件夹树连接符 `├─`/`└─`/`│`（文档最高 `depth 3`）、`▾`/`▸` 与 `•`、空态/无命中占位、拖拽源压暗与目标高亮/`→ move to root`、`row_at` / `drop_hit_at` / `search_char_at`；
  - `mod.rs`：`render_body(frame, area, state) -> Option<(u16, u16)>`（工具栏 + 标题行展示 `DocsTree::doc_path` 完整路径 `/a/b/c/xxx` 或 `/xxx` 并经 `text::truncate_left_to_width` 从左侧省略截断如 `…/c/xxx` + 树或编辑态 `prompt::render_with_paste_items` + 主滚动条 + 硬件光标）；
  - `frame.rs`：命中与几何导出（`docs_scrollbar`、`docs_main_rect`、`docs_title_at`、`docs_toolbar_button_at`、`docs_command_panel_contains` 等，统一校验 `right_tab == RightTab::Docs && !collapsed`）。
- [x] `src/ui/right_panel/mod.rs`：
  - 注册 `pub mod docs;`；
  - `tab_label` / `tab_rects` 改为 `[RightTab::Prompt, RightTab::Docs, RightTab::Todo, RightTab::Web]`；
  - `render()` 聚焦判断与面板体分发支持 `RightTab::Docs`；
  - `render_bottom()` 在 `RightTab::Docs` 左侧绘制 `Global`，不预留 `[pin]`。
- [x] `src/ui/controls/panels.rs`：`[pin]` 绘制与命中条件改为 `matches!(state.right_tab, RightTab::Prompt | RightTab::Todo)`（Docs 与 Web 均隐藏 `[pin]`）。
- [x] `src/ui/tooltip.rs`：`PromptPin` 仅对 `Prompt | Todo` 生效；新增 `RightTab::Docs` 下各工具栏按钮 tooltip。
- [x] `src/ui/toast.rs`：锚点匹配 `Some(id) if id == state.prompt.id() || id == state.docs.id() => Some(view.right_panel)`。
- [x] `src/ui/widgets/compact_header.rs`：`right_active` 纳入 `state.docs_focused()`。
- [x] `src/ui/right_panel/docs/tests.rs`（新建）与更新 `src/ui/right_panel/tests.rs`：覆盖 4 Tab 顺序与窄屏尾部丢弃、底边框 `Global` 且无 `[pin]`、3 层树与完整路径标题行 `truncate_left_to_width` 左侧截断、编辑渲染、`/` / `@` / `References` / `md` 面板与光标位置。

**验收**：`rtk cargo test ui::right_panel`、`rtk cargo test ui::toast`、`rtk cargo test ui::tooltip`、`rtk cargo test ui::controls`、`rtk cargo test ui::widgets::compact_header` 全绿。

---

## T7. 键盘、粘贴与事件循环接线（`src/input/` & `src/event/`）

**目标**：打通 `FocusedContainer::Docs` 键盘路由、系统粘贴、动态工作区 `@` 扫描与 Skills/MCP 同步。

- [x] `src/input/mod.rs`：
  - `Routed` 新增 `DocsEditor(EditorCommand)`、`SaveDocs`；
  - `route_for_pane` 在 `FocusedContainer::Prompt` 后新增 `FocusedContainer::Docs` 分支（`Ctrl/Cmd+C`/`X`/`S` + `docs_editor_command(key)`，过滤分页/recent/模板快捷，未映射吞掉绝不写 PTY）。
- [x] `src/event/input.rs`：
  - 消费 `Routed::DocsEditor` / `Routed::SaveDocs`，更新 `Routed::Copy` / `Routed::Cut` 覆盖 `docs_focused()`；
  - `handle_paste_event` 新增 `state.docs_focused() && state.right_tab == RightTab::Docs` 分流（树态进搜索框，编辑态进 `paste::handle_docs_paste`）。
- [x] `src/event/paste.rs`：实现 `handle_docs_paste(state, text)` 与 `docs_paste_anchor`（路径/长文本粘贴面板及多行缩进对齐）。
- [x] `src/event/commands.rs`：新增 `sync_docs_mention_root(state)`、`pump_docs_mention_scan(state, sender)` 与 `reload_docs_commands(state, force)`（从 `<user-root>/command/docsMD` 加载纯 Markdown 自定义命令写入 `state.docs`）。
- [x] `src/event/inventory.rs`：Skills 刷新同步写入 `state.docs.set_mention_skills(...)`；新增 `sync_docs_mentions(state, persistence)` 按 `active_workspace.repo_key()` 同步 MCP 与 Skills 列表；响应 `SettingsEvent::DocsCommandsChanged` 调用 `reload_docs_commands(state, true)`。
- [x] `src/event/mod.rs`：
  - `AppEvent` 新增 `DocsMentionScanned { editor: PaneId, generation: u64, entries: Vec<MentionEntry> }` 及回投处理；
  - 启动及每轮循环同步 `docs` 提及根、`docs_commands`、MCP/Skills（工作区变化时）并调用 `commands::pump_docs_mention_scan(state, &sender)`。

**验收**：`rtk cargo test input::` 与粘贴/扫描相关单测全绿。

---

## T8. 鼠标左/右键、拖拽、悬停、滚轮与自动滚动路由（`src/event/mouse/` & `src/event/overlay/`）

**目标**：补齐 Docs 全量鼠标交互，与 Prompt 树与编辑区手感完全一致，同时保持 `press.rs` / `drag.rs` / `hit.rs` / `wheel.rs` / `overlay/mod.rs` 均 `< 1000` 行。

- [x] `src/event/mouse/press/docs.rs`（新建）：完整实现 `handle_docs_mouse_down_left`（滚动条 → 辅助面板/Slash/粘贴面板 → 工具栏 → 标题行 → 搜索框 → 树行单击/双击/拖拽起点 → 编辑区光标/选区/双击三击）。
- [x] `src/event/mouse/press.rs`：
  - `tab_row_at` 空白点击新增 `RightTab::Docs => update::focus_docs(state)`；
  - 新增 `RightTab::Docs` 分派至 `press::docs::handle_docs_mouse_down_left`。
- [x] `src/event/overlay/mod.rs`：`open_right_click_menu` 新增 `RightTab::Docs` 分支（经 `mouse::docs::open_docs_right_click_menu` 保持 `< 1000` 行）。
- [x] `src/event/mouse/docs.rs`（新建）：集中处理 Docs 滚动条拖拽、树拖拽、搜索框拖拽、编辑区选区/预览拖拽、悬停（含 Slash 面板）、滚轮（含 `slash_layout`/`slash_scroll`）与右键菜单。
- [x] `src/event/mouse/drag.rs`：接入 `mouse::docs` 拖拽、选区拖拽与松手清理（含 `state.docs.id()`）。
- [x] `src/event/mouse/autoscroll.rs`：`DragScrollSurface::DocsTree` 边缘 30ms 自动滚动与移出右栏取消。
- [x] `src/event/mouse/hover.rs`：Docs 树行悬停与编辑区候选面板悬停。
- [x] `src/event/mouse/wheel.rs`：Docs 拖拽期滚轮、右栏与紧凑模式下候选面板/树/编辑器滚轮。
- [x] `src/event/tests/docs.rs`（新建独立测试模块）：端到端覆盖键盘不泄 PTY、鼠标切换 Tab 与焦点、工具栏 `[+]` / `[≡]` / `[←]` / `[→]` / `[refDir]` / `●`、树双击与右键行内二次确认、拖拽归类与 `/` / `@` / `References` / `md` 面板键鼠操作、切工作区不切文档但 `@` 扫描根随动。

**验收**：`rtk cargo test event::tests::docs`、`rtk cargo test event::tests::right_web`、`rtk cargo test event::tests::focus_and_paste`、`rtk cargo test event::tests::compact` 全绿。

---

## T9. Web 设置页（`Right Panel -> Docs`）与 `docsMD` 全局命令（`src/settings/` & `assets/`）

**目标**：在浏览器设置页新增 `Right Panel -> Docs` 管理界面，支持用户增删改查并热重载 `<user-root>/command/docsMD/<name>.md` 纯 Markdown `/` 自定义命令。

- [x] `src/settings/docs_commands.rs`（新建）：实现全局 `<user-root>/command/docsMD/<name>.md` 目录读写、Frontmatter（`description`）解析与序列化、`DOCS_RESERVED_NAMES` 与合法名校验、`list_docs_commands` / `save_docs_command` / `rename_docs_command` / `delete_docs_command` 及单测。
- [x] `src/settings/service/docs_commands.rs`（新建）：实现 `/api/docs-commands` CRUD 与 `/rename` HTTP 处理、`/api/state` 注入 `docs_commands` 字段，写盘成功触发 `SettingsEvent::DocsCommandsChanged` 通知 TUI `reload_docs_commands`。
- [x] `assets/web.html`：侧边栏 `Right Panel` 分组排布 **`Prompt` / `Docs` / `Todo`**，新增 `#view-docs` 视图与 `#docs-editor` 表单，引入 `/settings_docs.js`（及拆出后的 `/settings_commands.js`）。
- [x] `assets/settings_docs.js`（新建）：实现 Docs 自定义命令列表渲染、草稿/脏点状态、新建/重命名/保存/删除与 i18n 刷新。
- [x] `assets/settings.js`、`assets/settings.css`、`assets/i18n_dict.js`：接入 `Right Panel -> Docs` resizer 与刷新，补充 `#docs-editor` 样式与 `Docs` 词条中英文翻译。
- [x] `assets/settings_commands.js`（对应 Review P1-7）：将 Prompt Custom Commands 逻辑从 `assets/settings.js` 拆出至独立模块并在 `assets/web.html` 与服务端静态路由注册，使 `settings.js` 严格 `< 1000` 行。

---

## T10. Code Review 修复与全量校验（对应 `review.md`）

**目标**：逐项解决 `review.md` 标出的 P1–P3 缺陷、完成规范文档同步并执行全量静态检查与回归测试。

### P1 修复（高优先级）
- [x] **P1-1 / P1-6**：修复 `assets/settings_docs.js` `saveDocsCommands()` 同步更新 `docsCmdBaselines`、失败分支重载状态，以及草稿态点击 `Reload` 正确关闭 `#docs-editor`（`applyDocsCommandsData`）。
- [x] **P1-2 / P1-3 / P1-4**：修复 `src/settings/service/docs_commands.rs` 与 `src/settings/docs_commands.rs`——按 HTTP 方法与精确后缀分派避免 `"rename"` 命令名冲突、校验并拒绝含 `\r`/`\n` 的 `description`、`GET /api/docs-commands` 与 `GET /api/state` 直接读盘加载 `<user-root>/command/docsMD`。
- [x] **P1-5 / P1-7 / P1-8**：为 `#docs-editor` 与 `#docs-cmd-body` 补充 Flex 滚动 CSS；拆出 `assets/settings_commands.js` 将 `assets/settings.js` 压回 `< 1000` 行；在 `src/settings/docs_commands.rs` 独立定义保留名常量以消除对 `crate::app` 的反向依赖。
- [x] **P1-9 / P1-10 / P1-11**：修复 `Prompt::set_custom_commands()` 仅在 `SlashPanelKind::Commands` 已打开时刷新；修复 `save_docs_now()` 不提前 `mark_saved()` 且 `SaveContent` 失败路径返回 `true`；统一 `can_return_to_docs_editor()` 与 `restore_or_edit_selected_doc()` 判定口径。
- [x] **P1-12 / P1-13 / P1-14 / P1-15**：修复 `docs_drag_hit` 在边缘自动滚动区与滚动条列钳位；修复树分割线右端 `┤` 对齐外框；为 `handle_docs_selection_drag` 补全 `selection.is_dragging()` 与 `state.overlay.is_none()` 守卫；右键按下时清理 `docs_drag` / `docs_scroll_drag` / `docs_search_drag`。
- [x] **P1-16 / P1-17**：将 `sync_docs_mentions` 的磁盘 Skills 扫描改为异步 `spawn_blocking`；已合入 `dev` 并于 `referenced_key()`、`docs_referenced_key()`、`docs_mention_root()`、`ensure_referenced_loaded` 补齐 `!workspace.is_remote()` 与远端连接窗格过滤，同时在激活远程工作区时隐藏 Docs 工具栏 `[refDir]` 按钮与 tooltip。

### P2 修复（中优先级）
- [x] **P2-1 ~ P2-6**：完善 `tooltip.rs` 面板抑制与 `handle_docs_hover` 拦截；统一面板点击/悬停顺序与聚焦行为；钳位 `search_char_at` 拖拽边界；防止终端鼠标上报劫持 Docs 预览拖选；防御零宽/零高 `text_area` 光标与补全 `stop_active_selection_drags` 清理。
- [x] **P2-7 ~ P2-11**：修复 `editor_stash` 同步已落库状态、`DeleteDoc`/`DeleteFolder`/`apply_docs_tree` 残留清理、`mark_doc_persisted` 按 `revision` 门控、`slash_confirm()` 对 `Raw(body)` 走 `sanitize()`，以及 `split_pane()` 调用 `state.docs.clear_panel()`。
- [x] **P2-12 ~ P2-18**：转义 Frontmatter 引号并拦截空白正文；兼容 APFS 大小写不敏感重命名与重名校验；记录解析异常日志；修正 `/api/docs-commands` 405/前缀/`validate` 错误细节；修复 `renderDocsCommands` 首屏 `0 command(s)` 闪烁、`deleteDocsCommand` 并发关闭竞态及 `?tab=docs` URL 查询参数识别。
- [x] **P2-19 / P2-20 & 规范文档同步**：更新 `docs/standards/project-directory-structure.md`（补充 3 层嵌套、`docs_slash.rs`、`settings/docs_commands.rs`、`service/docs_commands.rs`、`settings_docs.js`、`settings_commands.js`）与 `docs/standards/tui-design-requirements.md`（确认 3 层树、标题完整路径、`/` 纯 Markdown 面板等最新规范）。

### P3 修复（低优先级加固与测试补齐）
- [x] **P3-1 ~ P3-5**：为 `folder_subtree_height_tx` 增加 `> 16` 深度守卫；统一 `DocsTree::doc_path` 与 `folder_depth` 环守卫口径；补全 `reload_referenced` 无库分支同步与横向滚轮面板态选区保护。
- [x] **P3-6 ~ P3-8**：修复 `settings_docs.js` `saveNew`/Toast/ActionBar 边界、`DELETE` 非 `NotFound` IO 错误码，清理各文件遗留过时注释（如 2 层/禁用斜杠等旧注释）。
- [x] **P3-9**：补齐 `tests/web_assets/glass.rs`、`src/settings/service/tests/page.rs` 与 `tests/web_i18n.rs` 对 `settings_docs.js`、`settings_commands.js` 与 `#docs-editor` 的测试覆盖。

### 最终校验与验收
- [x] 检查所有改动与新增生产文件行数严格 `< 1000` 行，生产代码无 `unwrap()` / `expect()`，界面无中文文案泄漏。
- [x] 执行验证命令并全部通过：
  ```bash
  rtk cargo fmt --check
  rtk cargo clippy --all-targets -- -D warnings
  rtk cargo test
  ```
- [ ] 交互与视觉验收提示：交由用户运行 `cargo run` 在终端与浏览器设置页中实际确认 4 Tab 视觉、`Docs` 3 层文件夹 CRUD/拖拽、完整路径标题行、`/` + `@` + `References` + `md` 面板与 `Right Panel -> Docs` 设置页表现。

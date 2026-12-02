# 右侧容器新增 `Docs` Tab — 执行任务清单 (`task.md`)

- **关联设计**：[`design.md`](design.md)
- **当前状态**：**待用户审核确认（未开始编码）**
- **行数硬约束**：所有新增及修改的生产文件必须严格 `< 1000` 行，单测试文件建议 `≤ 1000` 行；禁止生产代码出现 `unwrap()` / `expect()`；所有用户可见文案统一收敛至 `src/ui/text/` 且全英文。

---

## T1. SQLite Schema v48 迁移与 `db::docs` CRUD（`src/db/`）

**目标**：建立全局 `docs_folder` 与 `docs_item` 表及完整事务级 CRUD（含 2 层嵌套与级联删除校验），升级 `SCHEMA_VERSION` 至 `48`。

- [x] `src/db/migration/schema/v48_docs.rs`（新建）：定义 `SCHEMA_V48_DOCS`（`docs_folder`、`docs_item` 建表与索引）。
- [x] `src/db/migration/schema/mod.rs`：注册 `mod v48_docs;` 并精确重导出 `SCHEMA_V48_DOCS`。
- [x] `src/db/migration/v48_docs.rs`（新建）：实现 `Database::migrate_v48_docs(&mut self) -> Result<()>`（事务建表 + `ensure_no_foreign_key_violation` + `user_version = 48`）。
- [x] `src/db/migration.rs`：声明 `mod v48_docs;`，在 `migrate()` 尾部追加 `if version < 48 { self.migrate_v48_docs()?; }`（必要时将 `migrate_v47_worktree_and_usage` 顺手迁入 `v47_worktree_and_usage.rs` 确保 `migration.rs` 稳居 `< 1000` 行）。
- [x] `src/db/docs.rs`（新建）：
  - 定义 `DocFolderRecord { id, parent_id, name }` 与 `DocRecord { id, folder_id, name, content, updated_at }`；
  - 实现 `list_doc_folders`、`list_docs`、`create_doc_folder`（2 层校验）、`rename_doc_folder`、`delete_doc_folder`、`move_doc_folder`（自身/2 层/`FolderHasChildren` 三重校验）、`create_doc`、`rename_doc`、`update_doc_content`、`move_doc`、`delete_doc`。
- [x] `src/db/mod.rs`：
  - `SCHEMA_VERSION: i64 = 48`；
  - `DbError` 新增 `DocMissing`（`Display` 与 `code() = "doc missing"`）；
  - 声明 `mod docs;` 并 `pub use docs::{DocFolderRecord, DocRecord};`。
- [x] `src/db/docs/tests.rs`（新建，通过 `#[cfg(test)] mod tests;` 挂载）：覆盖空库建表、v47→v48 升级幂等、全部 CRUD、2 层深度阻断、含子文件夹移动阻断、级联删除。

**验收**：`rtk cargo test db::docs`、`rtk cargo test db::migration` 全绿。

---

## T2. `PromptFeatures` 编辑器门控与复用准备（`src/app/prompt/` & `src/ui/right_panel/prompt/`）

**目标**：为 `Prompt` 引入 `PromptFeatures`（`FULL` / `DOCS`），精确门控 `/` 斜杠与 `&&&`/`+++` 模板块，零复制提供 Docs 所需的全部编辑与三大面板内核。

- [x] `src/app/prompt.rs`：
  - 新增 `PromptFeatures { pub slash: bool, pub templates: bool }`（`FULL` / `DOCS`）；
  - `Prompt` 新增 `features: PromptFeatures`、`Prompt::with_features(id, features)`、`Prompt::new_docs(id)`、`Prompt::features(&self)`；
  - `protected_edit` 在 `!self.features.templates` 时直接返回 `false`；
  - `settle_panels` 在 `!self.features.slash` 时跳过 `refresh_slash_panel()`。
- [x] `src/app/prompt/panel.rs`：`refresh_slash_panel` 首行在 `!self.features.slash` 时清空 `self.slash` 并返回。
- [x] `src/app/prompt/viewport.rs`：`visual_rows` 与 `line_gutter` 在 `!self.features.templates` 时跳过 `markdown::block_scan` 与 block gutter 计算。
- [x] `src/app/prompt/mention.rs`：`MentionState` 增加 `allow_block_binding: bool`（默认 `true`，`Prompt::new_docs` 置 `false`），`block_binding` 在关闭时早退 `None`。
- [x] `src/app/prompt/refer.rs`：`refresh_refer_panel` 在 `!self.features.templates` 时使用纯全文作用域（配合 `refer_shortcut.rs` 无模板结构行拦截的触发辅助 `refer_trigger_plain`），保证全篇文档内 `@` 引用均可快捷复用。
- [x] `src/ui/right_panel/prompt/mod.rs`：
  - `render_with_paste_items` 在 `!prompt.features().templates` 时传空 `infos`、跳过 `render_block_buttons` / `render_template_buttons`（并走 `ui::markdown::scan_plain`）；
  - 空文本占位文案按 `prompt.features().templates` 区分 `PROMPT_PLACEHOLDER` 与 `DOCS_PLACEHOLDER`。
- [x] 新增门控单测：验证 `Prompt::new_docs` 下 `/` 不弹面板、`&&&`/`+++` 按普通文本折行且无保护行/无块按钮，`@` 提及四 Tab / `References` 全文复用 / `md` `#` 块面板 / 粘贴面板均正常；现有 `Prompt` 测试 100% 不变。

**验收**：`rtk cargo test app::prompt`、`rtk cargo test ui::right_panel::prompt` 全绿。

---

## T3. `RightTab::Docs`、`FocusedContainer::Docs`、`Docs` 数据模型与 `Effect`（`src/app/docs/` & `src/app/state/`）

**目标**：建立全局 `DocsTree`、`DocsPanel`、`DocsDrag`、`DocsEffect` 与 `AppState` 焦点/可见性/动态根查询。

- [x] `src/app/state/interaction.rs`：`RightTab` 新增 `Docs`；`FocusedContainer` 新增 `Docs`；新增 `DocsDragSource`、`DocsDropMark`、`DocsDrag`（或放 `src/app/docs/panel.rs` 重导出）。
- [x] `src/app/docs/mod.rs`（新建）：导出 `tree`、`panel`、`effects`。
- [x] `src/app/docs/tree.rs`（新建）：实现 `DocsFolder`、`DocsItem`、`DocsRowKind`、`DocsRow`、`DocsDropHit`、`DocsTree`（`replace` 保留折叠态、`folder_depth`、`can_create_subfolder`、`rows`、`filtered_rows`、`folder_of_row`、`item_of_row`、`From<DocFolderRecord>`、`From<DocRecord>`）。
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
  - `drag.rs`：`begin_docs_drag`（搜索非空禁拖）、`drag_docs_to`、`docs_drop_mark`、`finish_docs_drag`、`docs_drop_container`（2 层与含子文件夹校验）；
  - `save.rs`：`commit_editing_doc`（先 `paste_cancel`/`text_paste_cancel` 再入队 `DocsEffect::SaveContent`）、`mark_doc_persisted`、`reset_docs_autosave`、`save_docs_now`、`save_docs_shortcut`；
  - `editor.rs`：`apply_docs_editor(state, cmd)`（面板路由顺序：Paste → Mention → Refer → Block，无 Slash；树态路由至搜索框与树导航；编辑态直接驱动 `state.docs` 并处理 `Ctrl/Cmd+L`、`SelectAll`、选区复制/剪切）。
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

**目标**：渲染 `Prompt │ Docs │ Todo │ Web` 顶边框、`Global` 底边框（隐藏 `[pin]`）、Docs 工具栏/标题行/树视图/编辑视图/滚动条/三大面板/Tooltip 与 Toast 锚点。

- [ ] `src/ui/text/workspace.rs`：新增英文文案常量（`RIGHT_TAB_DOCS_LABEL = "Docs"`、`DOCS_PLACEHOLDER`、`DOCS_TREE_EMPTY`、`DOCS_TREE_SEARCH_PLACEHOLDER`、`DOCS_NEW_BUTTON_LABEL = "[+]"`、`MENU_NEW_DOC`、`DIALOG_NEW_DOC_TITLE`、`TOAST_DOCS_SAVE_FAILED`、tooltip 文案等）。
- [ ] `src/ui/right_panel/docs/`（新建子模块目录）：
  - `geometry.rs`：`DocsToolbarButton { Mode, New, Undo, Redo, Folders, Save }`、工具栏按钮矩形与窄屏退让优先级、正文与滚动条区域计算；
  - `tree.rs`：渲染搜索框 `> search docs…`、分割线、2 层树连接符 `├─`/`└─`/`│`、`▾`/`▸` 与 `•`、空态/无命中占位、拖拽源压暗与目标高亮/`→ move to root`、`row_at` / `drop_hit_at` / `search_char_at`；
  - `mod.rs`：`render_body(frame, area, state) -> Option<(u16, u16)>`（工具栏 + 标题行 + 树或编辑态 `prompt::render_with_paste_items` + 主滚动条 + `prompt::panels::render_panels` + 硬件光标）；
  - `frame.rs`：命中与几何导出（`docs_scrollbar`、`docs_main_rect`、`docs_title_at`、`docs_toolbar_button_at`、`docs_command_panel_contains` 等，统一校验 `right_tab == RightTab::Docs && !collapsed`）。
- [ ] `src/ui/right_panel/mod.rs`：
  - 注册 `pub mod docs;`；
  - `tab_label` / `tab_rects` 改为 `[RightTab::Prompt, RightTab::Docs, RightTab::Todo, RightTab::Web]`；
  - `render()` 聚焦判断与面板体分发支持 `RightTab::Docs`；
  - `render_bottom()` 在 `RightTab::Docs` 左侧绘制 `Global`，不预留 `[pin]`。
- [ ] `src/ui/controls/panels.rs`：`[pin]` 绘制与命中条件改为 `matches!(state.right_tab, RightTab::Prompt | RightTab::Todo)`（Docs 与 Web 均隐藏 `[pin]`）。
- [ ] `src/ui/tooltip.rs`：`PromptPin` 仅对 `Prompt | Todo` 生效；新增 `RightTab::Docs` 下各工具栏按钮 tooltip。
- [ ] `src/ui/toast.rs`：锚点匹配 `Some(id) if id == state.prompt.id() || id == state.docs.id() => Some(view.right_panel)`。
- [ ] `src/ui/widgets/compact_header.rs`：`right_active` 纳入 `state.docs_focused()`。
- [ ] `src/ui/right_panel/docs/tests.rs`（新建）与更新 `src/ui/right_panel/tests.rs`：覆盖 4 Tab 顺序与窄屏尾部丢弃、底边框 `Global` 且无 `[pin]`、树/编辑渲染、三大面板与光标位置。

**验收**：`rtk cargo test ui::right_panel`、`rtk cargo test ui::toast`、`rtk cargo test ui::tooltip`、`rtk cargo test ui::controls`、`rtk cargo test ui::widgets::compact_header` 全绿。

---

## T7. 键盘、粘贴与事件循环接线（`src/input/` & `src/event/`）

**目标**：打通 `FocusedContainer::Docs` 键盘路由、系统粘贴、动态工作区 `@` 扫描与 Skills/MCP 同步。

- [ ] `src/input/mod.rs`：
  - `Routed` 新增 `DocsEditor(EditorCommand)`、`SaveDocs`；
  - `route_for_pane` 在 `FocusedContainer::Prompt` 后新增 `FocusedContainer::Docs` 分支（`Ctrl/Cmd+C`/`X`/`S` + `docs_editor_command(key)`，过滤分页/recent/模板快捷，未映射吞掉绝不写 PTY）。
- [ ] `src/event/input.rs`：
  - 消费 `Routed::DocsEditor` / `Routed::SaveDocs`，更新 `Routed::Copy` / `Routed::Cut` 覆盖 `docs_focused()`；
  - `handle_paste_event` 新增 `state.docs_focused() && state.right_tab == RightTab::Docs` 分流（树态进搜索框，编辑态进 `paste::handle_docs_paste`）。
- [ ] `src/event/paste.rs`：抽取与 `Prompt` 共用的编辑器粘贴核心（路径/长文本粘贴面板），提供 `handle_docs_paste(state, text, sender)` 与异步路径读取回投到 `state.docs`。
- [ ] `src/event/commands.rs`：新增 `sync_docs_mention_root(state)` 与 `pump_docs_mention_scan(state, sender)`。
- [ ] `src/event/inventory.rs`：Skills 刷新同步写入 `state.docs.set_mention_skills(...)`；新增 `sync_docs_mcp_mentions(state, persistence)` 按 `active_workspace.repo_key()` 同步 MCP 列表。
- [ ] `src/event/mod.rs`：
  - `AppEvent` 新增 `DocsMentionScanned { generation: u64, root: PathBuf, entries: Vec<MentionEntry> }` 及回投处理；
  - 粘贴路径读取回投按目标区分 `Prompt` 与 `Docs`；
  - 每轮循环同步 `docs` 提及根、MCP（工作区变化/配置重载时）并调用 `commands::pump_docs_mention_scan(state, &sender)`。

**验收**：`rtk cargo test input::` 与粘贴/扫描相关单测全绿。

---

## T8. 鼠标左/右键、拖拽、悬停、滚轮与自动滚动路由（`src/event/mouse/` & `src/event/overlay/`）

**目标**：补齐 Docs 全量鼠标交互，与 Prompt 树与编辑区手感完全一致，同时保持 `press.rs` / `drag.rs` / `hit.rs` / `wheel.rs` / `overlay/mod.rs` 均 `< 1000` 行。

- [ ] `src/event/mouse/press/docs.rs`（新建）：完整实现 `handle_docs_mouse_down_left`（滚动条 → 三大面板/粘贴面板 → 工具栏 → 标题行 → 搜索框 → 树行单击/双击/拖拽起点 → 编辑区光标/选区/双击三击）。
- [ ] `src/event/mouse/press.rs`：
  - `tab_row_at` 空白点击新增 `RightTab::Docs => update::focus_docs(state)`；
  - 新增 `RightTab::Docs` 分派至 `press::docs::handle_docs_mouse_down_left`。
- [ ] `src/event/overlay/mod.rs`：`open_right_click_menu` 新增 `RightTab::Docs` 分支（命令面板拦截 → 树行/树空白菜单 → 编辑区菜单，提取小 helper 防超 1000 行）。
- [ ] `src/event/mouse/hit.rs`：新增 `handle_docs_scrollbar_press` 与 Docs 编辑区矩形辅助。
- [ ] `src/event/mouse/drag.rs`：接入 Docs 滚动条拖拽、Docs 树行拖拽与松手 `finish_docs_drag`、Docs 编辑区/搜索框选区拖拽。
- [ ] `src/event/mouse/autoscroll.rs`：Docs 树拖拽边缘 30ms 自动滚动与移出右栏取消。
- [ ] `src/event/mouse/hover.rs`：Docs 树行悬停与编辑区候选面板悬停。
- [ ] `src/event/mouse/wheel.rs`：Docs 拖拽期滚轮、右栏与紧凑模式下候选面板/树/编辑器滚轮。
- [ ] `src/event/tests/docs.rs`（新建独立测试模块）：端到端覆盖键盘不泄 PTY、鼠标切换 Tab 与焦点、工具栏 `[+]` / `[≡]` / `[←]` / `[→]` / `[refDir]` / `●`、树双击与右键行内二次确认、拖拽归类与非法落点 Toast、三大面板键鼠操作、切工作区不切文档但 `@` 扫描根随动。

**验收**：`rtk cargo test event::tests::docs`、`rtk cargo test event::tests::right_web`、`rtk cargo test event::tests::focus_and_paste`、`rtk cargo test event::tests::compact` 全绿。

---

## T9. 文档同步与全量校验收尾

**目标**：更新项目架构与设计规范文档，确保格式、静态检查、行数规范与测试全部通过。

- [ ] 更新 `docs/standards/project-directory-structure.md`（补充 `app/docs/`、`db/docs.rs`、`db/service/docs.rs`、`ui/right_panel/docs/`、`event/mouse/press/docs.rs` 与 `v48` 描述）。
- [ ] 更新 `docs/standards/tui-design-requirements.md`（右栏顶边框 `Prompt │ Docs │ Todo │ Web`、`Docs` 面板交互与底边框 `Global` 规范）。
- [ ] 检查所有改动与新增生产文件行数严格 `< 1000` 行，生产代码无 `unwrap()` / `expect()`，界面无中文文案泄漏。
- [ ] 执行验证命令：
  ```bash
  rtk cargo fmt --check
  rtk cargo clippy --all-targets -- -D warnings
  rtk cargo test
  ```
- [ ] 交互与视觉验收提示：交由用户运行 `cargo run` 在终端中实际确认 4 Tab 视觉、`Docs` CRUD/拖拽、`@`/`References`/`md` 三大面板与跨工作区表现。

# 右侧容器新增 `Docs` Tab（全局笔记与文档管理器）设计文档

> 状态：**已完成开发、Review 修复与 `dev` 合并校验（已合入 `dev`）**
> 关联文档：[task.md](task.md) | [review.md](review.md)
> 目标目录：`docs/feature/right-panel-docs/`

---

## 1. 背景与目标

`lx-tui` 右侧统一容器（`src/ui/right_panel/`）当前承载三个 Tab：`Prompt`（工作区级提示词树与多页编辑器）、`Todo`（全局/工作区双作用域待办清单）与 `Web`（全局常驻 AI Web 对话）。用户在日常开发中缺少一个**轻量、跨工作区常驻的个人笔记/文档空间**，用于在终端和 Agent 协作过程中随手记录排障记录、架构笔记、命令速查与代码引用。

本需求在右侧容器顶边框新增 **`Docs`** Tab，排布顺序为 **`Prompt │ Docs │ Todo │ Web`**，提供：

1. **全局持久化文档树**：跨所有工作区共享，支持 **3 层文件夹嵌套**（`depth 0/1/2`，文档条目最高 `depth 3`；区别于 `Prompt` 的 2 层上限）、文档条目、实时搜索过滤、右键 CRUD（行内二次确认）与鼠标拖拽归类（reparent），数据落盘至现有 SQLite 数据库（Schema `v47 → v48`）。
2. **复用 `Prompt` 编辑器内核的实时 Markdown 编辑体验**：一文档一正文、Markdown 语法高亮、列表续行、撤销/重做、选区复制、800ms 防抖自动保存与 `Ctrl/Cmd+S` 手动保存。
3. **四大内嵌辅助面板**：
   - **`/` 纯 Markdown 命令面板**（`SlashMode::Docs`：5 个内置纯 Markdown 模板 `/note`、`/meeting`、`/checklist`、`/table`、`/callout` + 全局 `docsMD` 自定义命令，并在浏览器 Web 设置页 `Right Panel -> Docs` 管理）；
   - **`@` 命令面板**（`Files` / `refDir` / `Skills` / `MCP` 四 Tab，其中 `Files` 扫描根与 `refDir` 列表动态跟随当前激活工作区）；
   - **`References` 面板**（正文打字触发的快捷复用面板 `ReferPanel` + 工具栏 `[refDir]` 引用文件夹管理弹窗）；
   - **`md` 命令面板**（行尾 `#` / `-` / `1.` / `>` / ```` ``` ```` / `|` 触发的 Markdown 块命令面板 `BlockPanel`）。
4. **严格剔除 Prompt 专属复杂度**：无多页分页（`‹ n/m ›` / `Pages`）、无内存 `tmp:` 临时草稿区、无 `[rec]` 最近抽屉、无 Prompt 专属模板斜杠命令（`/gitWorkTree`、`/addTodo`、`/title` 等）、无 `&&&`/`+++` 任务状态块与块按钮、无 Agent `[⇄]` 配对与 Todo 绑定。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 决策项 | 已确认结论 | 关键约束与影响 |
|---|---|---|---|
| 1 | **数据作用域** | **纯全局级**（跨所有工作区共用同一棵文档树） | 切工作区不切文档与编辑态；底边框左侧显示 `Global`，右侧仅留 `[▶]` 折叠按钮（隐藏 `[pin]`）；无需 per-workspace draft 泊车 |
| 2 | **文档结构模型** | **精简笔记模型**：3 层文件夹 + 单正文文档条目，直接落库 | `Docs` 支持 3 层文件夹嵌套（`depth 0/1/2`，文档条目最高 `depth 3`），`Prompt` 仍保持 2 层上限；无多页（无 `docs_page` 表、无 `‹ n/m ›`）；无内存 `tmp:` 临时区；无 `[rec]` 抽屉；保留搜索过滤、右键 CRUD（行内二次确认）、拖拽归类、800ms 自动保存与 `Ctrl/Cmd+S` |
| 3 | **持久化后端** | **现有 SQLite 数据库**（`SCHEMA_VERSION`: `47 → 48`） | 新增全局表 `docs_folder` 与 `docs_item`；经 `Effect::Docs(DocsEffect)` → `db::service::docs` 执行，自动继承主库与开发 worktree 隔离库 |
| 4 | **面板与能力边界** | **保留 `/` 纯 Markdown 面板 + `@`（四 Tab）+ `References`（复用面板 + `[refDir]`）+ `md` 块命令面板**；剔除 Prompt 专属能力 | `SlashMode::Docs` 仅提供 5 个内置纯 Markdown 模板与 `<user-root>/command/docsMD` 全局自定义命令；`Files` 扫描根与 `refDir` 列表动态跟随当前激活工作区（焦点终端实时 cwd → 回退工作区 cwd）；禁用 `&&&`/`+++` 块渲染与按钮、模板保护行、worktree 块绑定及 `/gitWorkTree`、`/addTodo`、`/title` 等 Prompt 专属命令 |
| 5 | **编辑/阅读模式** | **仅保留实时 Markdown 语法高亮编辑态** | 不引入独立的只读渲染预览模式；首次打开 `Docs` 默认落 **Tree 视图**（工具栏右侧提供 `[+]` 快捷新建文档），进入文档后切走其他右栏 Tab 再切回保持原视图与编辑状态 |
| 6 | **Tab 栏顺序** | **`Prompt │ Docs │ Todo │ Web`** | 窄屏按尾部丢弃顺序依次隐藏 `Web → Todo → Docs → Prompt` |
| 7 | **本轮范围边界** | **覆盖 TUI 与浏览器 Web 设置页 `Right Panel -> Docs`** | TUI 完整笔记与面板体验 + 浏览器 Web 控制台 `Right Panel -> Docs` 全局 `docsMD` `/` 自定义命令管理；暂不包含无头 CLI（`lx-tui docs`） |

---

## 3. 总体架构与模块拆分（含行数预算）

### 3.1 架构原则与行数红线

当前代码库多个核心文件已逼近生产代码 **1000 行上限**（`src/db/migration.rs` 998 行、`src/app/state.rs` 988 行、`src/event/mouse/drag.rs` 973 行、`src/event/mouse/hit.rs` 968 行、`src/app/update/editor.rs` 966 行、`src/event/overlay/mod.rs` 959 行、`src/app/effects.rs` 946 行、`src/db/mod.rs` 905 行）。

因此本设计采用 **“核心复用 + 独立子模块 + 极薄接线”** 策略，严禁向上述临近上限的文件堆积业务代码：

1. **编辑器内核零复制**：在 `src/app/prompt.rs` 中引入 `SlashMode`（`None` / `Prompt` / `Docs`）与 `PromptFeatures { slash: SlashMode, templates: bool }`，`AppState.docs: Prompt` 通过 `Prompt::new_docs(PaneId::alloc())`（`PromptFeatures::DOCS`：`SlashMode::Docs` + `templates: false`）构造，直接复用 100% 的文本编辑、软折行、列表续行、撤销重做、选区、`/` 纯 Markdown 面板（由 `src/app/markdown/docs_slash.rs` 提供候选）、`@` 提及、`References`、`md` 块命令与粘贴面板逻辑，以及 `ui::right_panel::prompt::render_with_paste_items` / `panels::render_panels` 渲染与命中逻辑。
2. **数据与业务全独立子模块**：
   - DB CRUD：`src/db/docs.rs`（新建，~280 行）
   - DB 迁移 DDL：`src/db/migration/schema/v48_docs.rs`（新建，~35 行）+ `src/db/migration/v48_docs.rs`（新建，~30 行；同时将 `migration.rs` 尾部调用保持单行，确保 `migration.rs` ≤ 1000 行）
   - DB Service：`src/db/service/docs.rs`（新建，~200 行）
   - App 纯状态与树模型：`src/app/docs/`（`mod.rs` / `tree.rs` / `panel.rs` / `effects.rs`，新建，单文件 ≤ 400 行）与 `src/app/markdown/docs_slash.rs`（新建，~110 行）
   - App 状态转换：`src/app/update/docs/`（`mod.rs` / `editor.rs` / `tree_view.rs` / `items.rs` / `menu.rs` / `drag.rs` / `save.rs`，新建，单文件 ≤ 400 行）
   - UI 渲染与几何命中：`src/ui/right_panel/docs/`（`mod.rs` / `geometry.rs` / `tree.rs` / `frame.rs`，新建，单文件 ≤ 450 行）
   - 鼠标分派：`src/event/mouse/press/docs.rs`（新建，~220 行，镜像 `press/todo.rs`）与 `src/event/mouse/docs.rs`（新建，~450 行）
   - Web 设置与全局命令存储：`src/settings/docs_commands.rs`（`<user-root>/command/docsMD/<name>.md`）+ `src/settings/service/docs_commands.rs`（`/api/docs-commands`）+ `assets/settings_docs.js` / `assets/settings_commands.js`（从 `settings.js` 拆出 Prompt 命令以控行）。

### 3.2 端到端数据流

```text
┌────────────────────────────────────────────────────────────────────────────┐
│                                 TUI 输入                                    │
│  键盘: src/input/mod.rs (FocusedContainer::Docs → Routed::DocsEditor/...)  │
│  鼠标: src/event/mouse/press/docs.rs + drag.rs + hover.rs + wheel.rs       │
│  粘贴: src/event/input.rs → src/event/paste.rs (handle_docs_paste)         │
└─────────────────────────────────┬──────────────────────────────────────────┘
                                  ▼
┌────────────────────────────────────────────────────────────────────────────┐
│                       纯状态更新 (src/app/update/docs/)                     │
│  AppState.docs: Prompt (PromptFeatures::DOCS, 全局单实例)                    │
│  AppState.docs_panel: DocsPanel (DocsTree + DocsMode + search + stash)     │
│  AppState.docs_drag / docs_hover / docs_row_click                          │
│  状态变更只产出 Effect::Docs(DocsEffect::*) 与 Toast / Overlay              │
└──────────┬───────────────────────────────────────────────┬─────────────────┘
           │ 同步持久效应 (db.pump)                         │ 异步后台请求 (event/commands.rs)
           ▼                                               ▼
┌──────────────────────────────┐            ┌────────────────────────────────┐
│ src/db/service/docs.rs       │            │ 1. @ 文件扫描 (files::scan)     │
│   → src/db/docs.rs (SQLite)  │            │    根 = active_workspace cwd   │
│   → docs_folder / docs_item  │            │ 2. refDir / Skills / MCP 同步  │
│   → apply_docs_tree /        │            │    跟随 active_workspace        │
│     mark_doc_persisted       │            │ 3. 粘贴路径读取 / 剪贴板        │
└──────────┬───────────────────┘            └──────────────┬─────────────────┘
           └──────────────────────┬────────────────────────┘
                                  ▼
┌────────────────────────────────────────────────────────────────────────────┐
│                         纯只读渲染 (src/ui/right_panel/)                    │
│  mod.rs: 顶边框 Prompt │ Docs │ Todo │ Web + 底边框 Global + [▶]            │
│  docs/mod.rs: 工具栏 + 标题行 + 树(docs/tree.rs) 或 编辑(prompt::render +   │
│               prompt::panels::render_panels) + 滚动条 + 硬件光标            │
└────────────────────────────────────────────────────────────────────────────┘
```

---

## 4. 数据库 Schema 与持久化设计（SQLite v47 → v48）

### 4.1 Schema 变更（`src/db/migration/schema/v48_docs.rs`）

- `src/db/mod.rs`：`pub const SCHEMA_VERSION: i64 = 48;`
- 新增两张**全局表**（无 `workspace_id` 列），通过 `parent_id` 自引用实现 **3 层文件夹嵌套**（`depth 0/1/2`），`ON DELETE CASCADE` 保证删文件夹自动级联删除其子文件夹与下属文档：

```sql
-- src/db/migration/schema/v48_docs.rs
pub(super) const SCHEMA_V48_DOCS: &str = r#"
CREATE TABLE IF NOT EXISTS docs_folder (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id  INTEGER REFERENCES docs_folder(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_folder_parent
    ON docs_folder(parent_id, id);

CREATE TABLE IF NOT EXISTS docs_item (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    folder_id  INTEGER REFERENCES docs_folder(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_item_folder
    ON docs_item(folder_id, id);
"#;
```

### 4.2 迁移逻辑（`src/db/migration/v48_docs.rs`）

遵循既有 `v44..v47` 的只增表安全迁移模式（不关闭外键、不触碰既有表、独立事务、仅推进到 `48`）：

```rust
// src/db/migration/v48_docs.rs
impl Database {
    /// v48：全局 Docs 文件夹与文档条目表（只增表，不触碰既有数据）。
    pub(super) fn migrate_v48_docs(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(super::schema::SCHEMA_V48_DOCS)?;
        super::ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 48)?;
        transaction.commit()?;
        Ok(())
    }
}
```

> 注意：因 `src/db/migration.rs` 已有 998 行，在 `migration.rs` 中仅引入 `mod v48_docs;` 并在 `migrate()` 尾部追加 3 行分派 `if version < 48 { self.migrate_v48_docs()?; }`；同时可将 `migrate_v47_worktree_and_usage`（14 行）一并迁出到 `src/db/migration/v47_worktree_and_usage.rs` 或把 `v48_docs` 放独立子模块，保证 `migration.rs` 严格低于 1000 行（约 988 行）。

### 4.3 `Database` CRUD 契约（`src/db/docs.rs`）

新增记录类型与错误变体：
- `DbError` 新增 `DocMissing`（对应 `code() = "doc_missing"`），复用既有 `FolderMissing`、`DepthExceeded`、`FolderHasChildren`。
- 记录结构体：
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct DocFolderRecord {
      pub id: i64,
      pub parent_id: Option<i64>,
      pub name: String,
  }

  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct DocRecord {
      pub id: i64,
      pub folder_id: Option<i64>,
      pub name: String,
      pub content: String,
      pub updated_at: i64,
  }
  ```
- CRUD 方法清单（全部使用 `write_transaction()` `BEGIN IMMEDIATE` 保证 WAL 并发安全，严禁 `unwrap`/`expect`）：
  1. `list_doc_folders(&self) -> Result<Vec<DocFolderRecord>>`（`ORDER BY id ASC`）
  2. `list_docs(&self) -> Result<Vec<DocRecord>>`（`ORDER BY id ASC`）
  3. `create_doc_folder(&self, parent_id: Option<i64>, name: &str) -> Result<i64>`
     - 若 `parent_id == Some(pid)`：沿祖先链查 `docs_folder` 计算父节点深度（`depth` 从 `0` 起），不存在返 `DbError::FolderMissing`，若 `parent_depth >= 2`（或成环）则返 `DbError::DepthExceeded`（强制 3 层上限，允许 `depth 0/1/2`，禁止第 4 层）。
  4. `rename_doc_folder(&self, id: i64, name: &str) -> Result<()>`（0 行影响返 `FolderMissing`）
  5. `delete_doc_folder(&self, id: i64) -> Result<()>`（外键级联删除子文件夹与文档）
  6. `move_doc_folder(&self, id: i64, parent_id: Option<i64>) -> Result<()>`
     - 事务内校验：
       - 源文件夹存在且非移入自身及自身后代（防环，否则 `DepthExceeded`）；
       - 若 `parent_id == Some(target)`：
         - 目标存在（否则 `FolderMissing`）；
         - 沿祖先链计算目标深度 `target_depth`，并计算源文件夹的子树高度 `subtree_height`（`folder_subtree_height_tx`）；
         - 若 `target_depth + 1 + subtree_height > 2`：当 `subtree_height > 0` 时返 `DbError::FolderHasChildren`（对应 `TOAST_DOCS_MOVE_NESTED`），否则返 `DbError::DepthExceeded`（对应 `TOAST_DOCS_MOVE_DEPTH`）。
  7. `create_doc(&self, folder_id: Option<i64>, name: &str, content: &str) -> Result<i64>`（若 `folder_id == Some(fid)` 先校验存在）
  8. `rename_doc(&self, id: i64, name: &str) -> Result<()>`（0 行影响返 `DocMissing`）
  9. `update_doc_content(&self, id: i64, content: &str) -> Result<i64>`（返回新 `updated_at`，0 行影响返 `DocMissing`）
  10. `move_doc(&self, id: i64, folder_id: Option<i64>) -> Result<()>`（校验源 doc 与目标 folder 存在）
  11. `delete_doc(&self, id: i64) -> Result<()>`

### 4.4 `Effect::Docs(DocsEffect)` 与 `src/db/service/docs.rs`

为保持 `src/app/effects.rs`（946 行）不膨胀，在 `src/app/docs/effects.rs` 定义独立枚举，并在 `Effect` 中仅增加一个变体 `Docs(DocsEffect)`：

```rust
// src/app/docs/effects.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocsEffect {
    CreateFolder { parent_id: Option<i64>, name: String },
    RenameFolder { id: i64, name: String },
    DeleteFolder { id: i64 },
    MoveFolder { id: i64, parent_id: Option<i64> },
    CreateDoc { folder_id: Option<i64>, name: String, open: bool },
    RenameDoc { id: i64, name: String },
    DeleteDoc { id: i64 },
    MoveDoc { id: i64, folder_id: Option<i64> },
    SaveContent { id: i64, content: String, editor: PaneId, revision: u64 },
}
```

> 说明：`CreateDoc.open` 用于区分两种新建场景：
> - 树视图右键 `New doc` → `open: false`（对齐 `Prompt`：创建后停留在树视图并选中新建文档）；
> - 树视图工具栏快捷 `[+]` 按钮 → `open: true`（创建后直接选中并进入编辑视图，零障碍开写笔记）。

`src/db/service/docs.rs` 核心职责：
- `handles(effect: &Effect) -> bool`：匹配 `Effect::Docs(_)`。
- `ensure_docs_loaded(&self, state: &mut AppState) -> bool`：在 `Persistence::pump()` 末尾调用；若 `!state.docs_panel.loaded` 则调用 `reload_docs_tree(state)` 惰性加载全局树。
- `execute_docs_effect(&mut self, state: &mut AppState, effect: DocsEffect) -> bool`：
  - `CreateFolder` → `create_doc_folder` → `reload_docs_tree` → `select_docs_folder(state, id)`；
  - `CreateDoc { folder_id, name, open }` → `create_doc(folder_id, &name, "")` → `reload_docs_tree` → `select_docs_item(state, id)`，若 `open` 则 `edit_docs_item(state, id)`；
  - `MoveDoc` / `MoveFolder` → 失败时同样 `reload_docs_tree` 回灌 DB 真值，并通过 `show_toast_at(state, Some(state.docs.id()), Toast::danger(move_reject_message(err)))` 给出精确原因（`TOAST_DOCS_MOVE_DEPTH` / `TOAST_DOCS_MOVE_NESTED` / 通用失败）；
  - `SaveContent { id, content, editor, revision }` → `update_doc_content(id, &content)` → 成功调 `mark_doc_persisted(state, id, &content, updated_at, editor, revision)`；失败调 `reset_docs_autosave(state)` 并弹 `Toast::danger(text::TOAST_DOCS_SAVE_FAILED)`（锚点 `Some(state.docs.id())`）。
- `Persistence::shutdown`：在关闭前追加调用 `update::commit_editing_doc(state)`，保证退出应用前未满 800ms 的脏正文必定落盘。

---

## 5. 核心复用设计：`PromptFeatures` 门控 `Prompt` 编辑器

### 5.1 设计动机

`Prompt` 编辑器（`src/app/prompt.rs` + `wrap.rs` + `viewport.rs` + `navigation.rs` + `list.rs` + `text.rs` + `folded.rs` + `mention.rs` + `refer.rs` + `paste.rs` + `panel.rs`）合计超过 4,000 行，覆盖了中文/宽字符软折行、光标与选区、列表自动续行、撤销重做、`@` 提及四 Tab、`References` 快捷复用、`md` 块命令与粘贴折叠芯片。

对全目录精确扫描后确认：**Prompt 专属的 `/` 模板命令与 `&&&`/`+++` 模板块逻辑只耦合在 6 个精确入口点**。通过引入 `SlashMode` 与 `PromptFeatures` 即可实现 100% 零复制复用，同时让 `Docs` 拥有独立的纯 Markdown `/` 命令面板（`SlashMode::Docs`）：

```rust
// src/app/prompt.rs
/// `/` 斜杠命令面板工作模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashMode {
    /// 禁用 `/` 命令面板。
    None,
    /// Prompt 完整模式：内置模板块、`&&&`/`+++` 与自定义命令。
    Prompt,
    /// Docs 全局笔记模式：内置纯 Markdown 模板与 `docsMD` 自定义命令（不含 `&&&`/`+++`）。
    Docs,
}

/// 编辑器特性开关：Prompt 开启完整能力；Docs 启用纯 Markdown `/` 模板，禁用 `&&&`/`+++` 模板块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptFeatures {
    /// `/` 斜杠命令面板工作模式。
    pub slash: SlashMode,
    /// 是否启用 `&&&` / `+++` 模板块与补充块（视觉边框、gutter、保护行、块按钮与 worktree 块绑定）。
    pub templates: bool,
}

impl PromptFeatures {
    pub const FULL: Self = Self { slash: SlashMode::Prompt, templates: true };
    pub const DOCS: Self = Self { slash: SlashMode::Docs, templates: false };
}
```

### 5.2 全部 6 处门控点清单（经源码核实）

| # | 文件与位置 | 当前行为 | `features` 门控修改 |
|---|---|---|---|
| 1 | `src/app/prompt.rs` (`Prompt` 构造与 `features()`) | 仅有 `Prompt::new(id)` | 新增 `features: PromptFeatures` 字段、`Prompt::with_features(id, features)`、`Prompt::new_docs(id)`、`Prompt::features(&self)` |
| 2 | `src/app/prompt.rs` (`protected_edit`) | 阻止编辑 `{wt:}` 与 `{title:}` 行 | 首行加 `if !self.features.templates { return false; }` |
| 3 | `src/app/prompt.rs` (`settle_panels`) + `src/app/prompt/panel.rs` (`refresh_slash_panel`) + `src/app/markdown/docs_slash.rs` | 文本变更后重算 `SlashPanel` | `SlashMode::None` 清空早退；`SlashMode::Docs` 走 `docs_slash_filter(&self.custom, &query)`（仅匹配 5 个内置纯 Markdown 模板 `/note`、`/meeting`、`/checklist`、`/table`、`/callout` 与全局 `docsMD` `SlashInsertion::Raw` 命令，屏蔽 `/gitWorkTree`、`/addTodo`、`/title` 等 Prompt 模板）；`SlashMode::Prompt` 保持原有逻辑 |
| 4 | `src/app/prompt/viewport.rs` (`visual_rows` 与 `line_gutter`) | 扫描 `&&&`/`+++` 计算 `top_border` 行与 2 列 block gutter | `!self.features.templates` 时跳过 `markdown::block_scan`，`line_gutter` 恒返回 `0`，保证笔记里的 `&&&`/`+++` 文本按普通行折行与定位 |
| 5 | `src/app/prompt/mention.rs` (`block_binding`) | 在 `&&&` 块内解析 `{wt:...}` 触发取根选择器 | `MentionState` 增加 `allow_block_binding: bool`（`PromptFeatures::DOCS` 下为 `false`），`block_binding` 首行早退 `None` |
| 6 | `src/app/prompt/refer.rs` (`refresh_refer_panel`) + `src/ui/right_panel/prompt/mod.rs` (`render_with_paste_items`) | `refer_scope` 按模板块切分作用域；渲染层画块边框与块按钮 | 1. `!self.features.templates` 时，`refresh_refer_panel` 使用纯全文作用域 `vec![0..masked.len()]` 与无模板行过滤的触发检测（使全篇文档内的 `@` 引用均可互相快捷复用）；<br>2. `render_with_paste_items` 在 `!prompt.features().templates` 时传空 `infos` 并跳过 `render_block_buttons` / `render_template_buttons` |

> 验证不变量：当 `PromptFeatures::FULL` 时，上述 6 处行为与既有代码逐字节等价，**对现有 `Prompt` 零行为改变**。

---

## 6. 状态模型设计（`app/`）

### 6.1 `RightTab` 与 `FocusedContainer` 扩展（`src/app/state/interaction.rs`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightTab {
    #[default]
    Prompt,
    Docs,
    Todo,
    Web,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusedContainer {
    Sidebar,
    #[default]
    Panes,
    Prompt,
    Docs,
    Todo,
    Web,
}
```

### 6.2 Docs 树与面板状态（`src/app/docs/`）

严格保持纯数据、无 IO，模型高度精简（无 `pages`、无 `temps`、无 `recent`、无 `todo_binding`）：

```rust
// src/app/docs/tree.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsFolder {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsItem {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub name: String,
    pub content: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsRowKind {
    Folder,
    Item,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocsRow {
    pub kind: DocsRowKind,
    /// `DocsTree::folders` 或 `DocsTree::items` 的下标。
    pub index: usize,
    /// 树缩进深度：文件夹 `0..=2`（3 层嵌套），文档条目 `0..=3`。
    pub depth: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsDropHit {
    Row(usize),
    Root,
    Outside,
}

#[derive(Debug, Default, Clone)]
pub struct DocsTree {
    folders: Vec<DocsFolder>,
    items: Vec<DocsItem>,
}
```

树排序与层级规则与 `PromptTree` 保持一致（深度上限放宽至 3 层）：
- 同级内按 `id ASC` 稳定排序；
- `rows()` 展开顺序：根文件夹（先子文件夹及其文档，再该文件夹直属文档）→ 根层文档；
- `can_create_subfolder(id)` 判 `self.folder_depth(id).is_some_and(|depth| depth < 2)`（允许 depth 0 与 depth 1 创建子文件夹，禁止 depth 2，实现严格 **3 层文件夹嵌套**；`Prompt` 仍保持 2 层上限）；
- `doc_path(item_id)` 沿祖先文件夹拼接生成完整嵌套路径（如 `/a/b/c/xxx`，根目录文档为 `/xxx`），供编辑态标题行展示；
- 搜索过滤（大小写不敏感子串匹配）：命中文件夹展示整棵子树、命中文档展示祖先链；过滤词非空时忽略折叠状态，清空后自动恢复原折叠状态。

```rust
// src/app/docs/panel.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocsMode {
    /// 默认落点：树状目录管理器。
    #[default]
    Tree,
    /// 编辑视图：编辑绑定文档正文。
    Editor,
}

#[derive(Debug)]
pub struct DocsEditorStash {
    pub doc_id: i64,
    pub history: PromptHistory,
}

#[derive(Debug)]
pub struct DocsPanel {
    pub tree: DocsTree,
    pub loaded: bool,
    pub mode: DocsMode,
    pub selected: usize,
    pub editing: Option<i64>,
    pub scroll: usize,
    /// 进入树视图前的绑定文档 id（用户未改过树选中时点 `[/]` 原样返回）。
    pub tree_return: Option<i64>,
    pub tree_selection_touched: bool,
    pub search: TextInput,
    /// 尚未收到 DB 确认的在途保存 doc id 集合（防止重载覆盖本地脏文本）。
    pending_saves: Vec<i64>,
    /// 离开编辑视图时暂存的撤销/重做历史，回到同一文档时无损恢复。
    editor_stash: Option<DocsEditorStash>,
}
```

### 6.3 拖拽状态与 `AppState` 新增字段

```rust
// src/app/state/interaction.rs（或 src/app/docs/panel.rs 重导出）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsDragSource {
    Folder(i64),
    Item(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsDropMark {
    None,
    Row(usize),
    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocsDrag {
    pub source: DocsDragSource,
    pub from_row: usize,
    pub dragging: bool,
    pub drop_mark: DocsDropMark,
}
```

`AppState`（`src/app/state.rs`，仅增字段，helper 方法放 `src/app/state/docs.rs` 避免突破 1000 行）：
- `pub docs: Prompt`（`demo()` 中 `Prompt::new_docs(PaneId::alloc())`）
- `pub docs_panel: DocsPanel`（`DocsPanel::new()`，默认 `DocsMode::Tree`）
- `pub docs_hover: Option<usize>`
- `pub docs_drag: Option<DocsDrag>`
- `pub docs_row_click: Option<(Instant, DocsDragSource)>`（400ms 双击编辑判定）

`AppState` 派生查询（`src/app/state/docs.rs`）：
- `docs_focused(&self) -> bool`：`self.focused == FocusedContainer::Docs`
- `docs_panel_visible(&self) -> bool`：`!self.standalone_lx && self.right_tab == RightTab::Docs && (!self.prompt_collapsed || self.compact_panel() == Some(CompactPanel::Right))`
- `docs_mention_root(&self) -> Option<PathBuf>`：**动态跟随当前激活工作区**——优先取当前聚焦终端实时 `cwd`，回退到激活工作区路径（与全局 `Web` 面板 `web_reference_root_for_pane` 同一口径）。
- `docs_referenced_key(&self) -> Option<PathBuf>`：取 `self.workspaces.get(self.active_workspace)?.repo_key()`，用于 `[refDir]` 弹窗与 `@` 面板 `refDir` Tab 同步。
- `compact_panel()`：`FocusedContainer::Docs => Some(CompactPanel::Right)`。

---

## 7. 编辑器辅助面板与动态活跃工作区同步

### 7.1 `@` 命令面板（`MentionState` 四 Tab）

`state.docs` 复用 `Prompt` 内置的 `MentionState`（`MentionTab::PROMPT_ALL = [Files, RefDir, Skills, Mcp]`）：

1. **扫描根动态同步**：
   - 在 `src/event/commands.rs` 新增 `sync_docs_mention_root(state)`（或在 `sync_prompt_repo` 同位置调用）：每轮比较 `state.docs_mention_root()`，变化时调用 `state.docs.set_mention_root(root)`（自动清空旧文件缓存、递增 generation 作废在途扫描、若面板正开则重扫）。
   - 切入 `Docs` Tab 或聚焦 `Docs` 编辑器时同样触发一次根同步。
2. **后台文件扫描泵**：
   - 在 `src/event/commands.rs` 新增 `pump_docs_mention_scan(state, sender)`：当 `state.docs_focused() && state.right_tab == RightTab::Docs && state.docs_panel.mode == DocsMode::Editor` 时调用 `state.docs.take_mention_scan_request()`，走 `spawn_blocking(crate::files::scan)`，完成后发 `AppEvent::DocsMentionScanned { generation, root, entries }`，在事件循环调用 `state.docs.apply_mention_entries(generation, &root, entries)`。
   - `next_deadline(state)` 纳入 `state.docs.mention_rescan_deadline()`（当 `docs_focused()` 时），支持 5s SWR 过期静默刷新。
3. **`refDir` / `Skills` / `MCP` 快照同步**：
   - `refDir`：在 `src/db/service/workspace.rs` 的 `ensure_referenced_loaded` / `reload_referenced` 中，以及工作区切换、切入 `Docs` Tab 时，将当前激活工作区的 `referenced_folders` 同步至 `state.docs.sync_referenced_folders(&folders)`。
     - **关键细节**：当 `Prompt` 被 `[pin]` 钉在工作区 A，而当前激活工作区是 B 时，`state.referenced` 按 `prompt_workspace()`（A）加载；为避免 `Docs`（跟随激活工作区 B）拿到 A 的 `refDir`，在 `AppState` 新增轻量 `active_referenced` 或让 `state.referenced_key()` 在 `right_tab == RightTab::Docs` 时返回 `active_workspace.repo_key()`！
     - **推荐实现（最小修改）**：让 `state.referenced_key()` 按当前右栏 Tab 决策：
       ```rust
       pub fn referenced_key(&self) -> Option<PathBuf> {
           let ws = if self.right_tab == RightTab::Docs {
               self.active_workspace
           } else {
               self.prompt_workspace()
           };
           self.workspaces.get(ws).and_then(|w| w.repo_key())
       }
       ```
       当 `right_tab` 在 `Prompt` 与 `Docs` 间切换或激活工作区切换时，`ensure_referenced_loaded` 检测到 `state.referenced.matches(key)` 变化会自动重查并同时调用 `state.prompt.sync_referenced_folders` 与 `state.docs.sync_referenced_folders`！零额外状态、零重复缓存、`[refDir]` 弹窗天然无冲突。
   - `Skills`：在 `src/event/inventory.rs` skills 回投处同步调用 `state.docs.set_mention_skills(skills.clone())`。
   - `MCP`：在 `src/event/inventory.rs` 新增 `sync_docs_mcp_mentions(state, persistence)`（按 `active_workspace.repo_key()` 取 `effective_for_root` 启用的 MCP 写入 `state.docs.set_mention_mcp_servers(...)`），在工作区切换、配置热更新和切入 `Docs` 时同步。

### 7.2 `References` 面板与 `[refDir]` 弹窗

1. **正文快捷复用面板（`ReferPanel`）**：
   - 完全由 `Prompt::refresh_refer_panel` 自动驱动：光标前输入 ≥2 个路径字符（不在围栏代码块、不以 `@` 开头）时，扫描当前文档中已出现的所有 `@path`、`@[refer-*]`、`@ref/...`，弹出标题为 `References` 的候选面板，`↑`/`↓` 选择、`Enter`/`Tab` 替换插入（单步可撤销）、`Esc` 关闭、鼠标悬停/点击/滚轮全支持。
2. **工具栏 `[refDir]` 按钮与弹窗**：
   - 在 `DocsMode::Editor` 工具栏右侧（保存点 `●` 左侧 1 列）渲染 `[refDir]` 按钮（与 `Prompt` 同款样式与宽度 `8` 列，tooltip `Manage referenced folders`）。
   - 修改 `src/app/update/referenced.rs` 的 `open_referenced_folder_menu(state, anchor)`：
     - 当 `state.right_tab == RightTab::Docs` 且 `!state.prompt_collapsed && state.docs_panel.mode == DocsMode::Editor` 时放行打开；
     - 归属键由前述 `state.referenced_key()` 自动落到激活工作区；
     - `ReferencedFolderMenu` / `ReferencedFolderInput` / `ReferencedFolderDelete` / `ReferencedFolderSearch` 关闭全部模态弹窗后，Toast 源锚点根据当前 `state.right_tab` 传入 `Some(state.docs.id())`（模态未全关时依然按规范走顶部居中全局 Toast `anchor: None`）；
     - 在 `ReferencedFolderSearch` 里回车选中文件插入引用时，按 `state.right_tab` 写入 `state.docs` 还是 `state.prompt`（必须核对插入目标，防止从 `Docs` 打开 `[refDir]` 搜索却误插进 `Prompt`！）。

### 7.3 `/` 纯 Markdown 命令面板、`md` 命令面板与粘贴面板

- **`/` 纯 Markdown 命令面板（`SlashPanel`，`SlashMode::Docs`）**：
  - 由 `src/app/markdown/docs_slash.rs` 提供候选：5 个内置纯 Markdown 模板（`/note`、`/meeting`、`/checklist`、`/table`、`/callout`，对应 `DocsSlashId` 与保留名 `DOCS_RESERVED_NAMES`）+ 全局自定义 `docsMD` 命令（仅过滤 `SlashInsertion::Raw`），**不注入** `/gitWorkTree`、`/addTodo`、`/title` 等 `Prompt` 专属模板命令，也不使用 `&&&`/`+++` 包裹。
  - `src/app/update/docs/editor.rs` 通过 `route_docs_slash_panel` 与 `select_docs_slash` 支持 `↑`/`↓`/`Tab`/`Enter`/`Esc` 与点击确认；`src/event/mouse/press/docs.rs` 与 `src/event/mouse/docs.rs` 支持 Slash 面板点击、悬停与滚轮。
- **`md` 命令面板（`BlockPanel`）**：行尾敲 `#` / `-` / `1.` / `>` / ```` ``` ```` / `|` 弹出 `Commands` 面板（标题 `text::BLOCK_PANEL_TITLE`，复用 `prompt::panels::render_panels` 与 `panel_item_at` / `panel_layout`），`↑`/`↓` 移动、`Tab`/`Enter` 采纳、`Esc` 关闭。
- **粘贴面板**：粘贴文件/目录路径或超长文本时复用 `PasteState` / `TextPasteState` 与 `paste::handle_docs_paste`（抽取 `paste::handle_editor_paste(editor, ...)` 与 `Prompt` 共享），面板优先级保持 `Paste > Mention > Refer > Slash > Block`。

---

## 8. UI 布局、视觉样式与交互规范（`src/ui/right_panel/`）

### 8.1 顶边框 Tab 栏与底边框（`src/ui/right_panel/mod.rs`）

1. **Tab 顺序与文案**：
   - `src/ui/text/workspace.rs` 新增 `pub const RIGHT_TAB_DOCS_LABEL: &str = "Docs";`
   - `tab_rects()` 遍历顺序改为：`[RightTab::Prompt, RightTab::Docs, RightTab::Todo, RightTab::Web]`
   - 顶边框视觉：`┌ Prompt │ Docs │ Todo │ Web ────┐`
   - 总宽：`8 + 1 + 6 + 1 + 6 + 1 + 5 = 28` 列（两侧各留边框 1 列与右角缓冲 1 列，即面板宽 ≥ 31 列时 4 Tab 全显）；窄于阈值时从尾部依次隐藏 `Web → Todo → Docs → Prompt`。
   - 激活/悬停样式复用既有 `style::right_tab_active()`、`style::right_tab_hover()`、`style::muted()`。
2. **底边框（`render_bottom`）**：
   - `RightTab::Docs` 左侧渲染 `Global`（复用 `text::TODO_SCOPE_GLOBAL_LABEL` + `style::border_label_prefix()`，与 `Todo` 的 `Global` 底栏视觉完全统一）；
   - 右侧仅保留 `[▶]` 折叠按钮，**隐藏 `[pin]`**（`src/ui/controls/panels.rs` 与 `src/ui/tooltip.rs` 将 `right_tab != RightTab::Web` 更新为 `matches!(state.right_tab, RightTab::Prompt | RightTab::Todo)`）。

### 8.2 工具栏与标题行布局（`src/ui/right_panel/docs/geometry.rs`）

沿用右栏统一的 2 行表头结构（第 1 行工具栏 `height = 1`，第 2 行分割线/标题行 `height = 1`）：

1. **树视图（`DocsMode::Tree`）**：
   - **第 1 行工具栏**：
     - 左侧：`[/]`（宽 3，点击或 `Ctrl/Cmd+L` 返回编辑视图；若有已绑定文档或选中项则打开对应文档，空树置灰不可点）；
     - 右侧：`[+]`（宽 3，强调色 `style::accent()`，贴右缘；点击弹出 `New doc` 命名弹窗，确认后立即建库并直接进入编辑视图）。
   - **第 2 行标题行**：纯横向分割线 `├───┤`（样式随焦点态变化）。
   - **主体区**：
     - 顶部常显搜索框：`> search docs…`（硬件光标随焦点态显示，复用 `widgets::input::view`）；
     - 下方 `├───┤` 分割线；
     - 文档与文件夹树列表（3 层文件夹缩进连接符 `├─` / `└─` + 祖先续接线 `│`，文件夹 `depth 0/1/2`、文档条目最高 `depth 3`；文件夹 `▾`/`▸` 用 `accent` 色，文档 `•`，无 `tmp:` 分区、无右侧 `n|m|x` 状态计数）；
     - 空树居中 muted `no docs yet`，搜索无命中居中 muted `no matches`；
     - 溢出时右缘 1 列滚动条（仅画 thumb `▐`，不画轨道竖线）；
     - 拖拽中：源行压暗 `muted`，合法目标容器行铺 `selection`，根层落点在末行下空白铺 `→ move to root`。

2. **编辑视图（`DocsMode::Editor`）**：
   - **第 1 行工具栏**：
     - 左侧组：`[≡]`（宽 3，切回树视图）+ `[←]`（撤销，宽 3）+ `[→]`（重做，宽 3）；
     - 右侧组（自右向左）：保存状态点 `●`（宽 1，已保存绿实心 / 未保存黄实心；点击或 `Ctrl/Cmd+S` 立即保存）+ `[refDir]`（宽 8，距保存点 1 列）；
     - 窄屏退让优先级：先隐藏 `[refDir]` → 再隐藏 `[←] [→]`，始终优先保留 `[≡]` 与保存点 `●`。
   - **第 2 行标题行**：贯穿 `├───┤`，左侧内嵌当前文档完整嵌套路径（由 `DocsTree::doc_path` 生成，如 `/a/b/c/xxx`，根目录文档为 `/xxx`，使用 `style::border_title()`；窄屏超宽时调用 `text::truncate_left_to_width` 从左侧省略截断，如 `…/c/xxx`，确保末尾文件名保留），点击标题行吞掉点击并聚焦编辑器（不移动光标）。
   - **主体区**：
     - 复用 `ui::right_panel::prompt::render_with_paste_items(text_area, buf, &state.docs, selection, paste_items)`（`!templates` 模式，无 `&&&`/`+++` 块渲染与按钮）；
     - 空文档占位文案：`text::DOCS_PLACEHOLDER = "Write notes... (/ cmd, # md, @)"`（dim 样式，按 `prompt.features().templates` 切换占位文案，既提示 `/` 纯 Markdown 命令又避免在 Docs 里混淆为 Prompt 模板）；
     - 溢出时右缘 1 列滚动条 `▐`；
     - 顶层浮层面板复用 `ui::right_panel::prompt::panels::render_panels(buf, text_area, &state.docs)`。

### 8.3 右键菜单与模态弹窗（`src/app/overlay/mod.rs`）

新增 `OverlayTarget`、`MenuCommand`、`NewNodeKind` 与 `RenameTarget` 变体（零耦合 `workspace: usize`）：

```rust
// OverlayTarget 新增
DocsFolder { folder_id: i64 },
DocsItem { item_id: i64 },
DocsTree,
DocsEditor { item_id: i64 },

// NewNodeKind 新增
DocsFolder { parent_id: Option<i64> },
DocsItem { folder_id: Option<i64>, open: bool },

// RenameTarget 新增
DocsFolder { folder_id: i64 },
DocsItem { item_id: i64 },

// MenuCommand 新增（复刻 Prompt 树与编辑区菜单语义，Delete 均走行内二次确认）
NewDoc,            // "New doc"
NewDocFolder,      // "New folder"
NewDocSubFolder,   // "New subfolder"
EditDoc,           // "Edit"
RenameDocFolder,   // "Rename"
DeleteDocFolder,   // "Delete" -> 行内二次确认 "Confirm delete"
RenameDoc,         // "Rename"
DeleteDoc,         // "Delete" -> 行内二次确认 "Confirm delete"
CopyDocContent,    // "Copy content"
DocsSelectAll,     // "Select All"
```

菜单项编排（遵循「新建/打开 → 重命名/复制 → 删除」规范，删除恒在末位且行内二次确认）：
- **文档行**：`Edit` / `Rename` / `Copy content` / `Delete`
- **第 1/2 层文件夹行（`depth 0 / 1`）**：`New doc` / `New subfolder` / `Rename` / `Delete`
- **第 3 层文件夹行（`depth 2`，最深层）**：`New doc` / `Rename` / `Delete`（无 `New subfolder`）
- **树空白区**：`New doc` / `New folder`
- **编辑区正文**：`Select All` / `Copy content` / `Rename` / `Delete`（若命中粘贴芯片或选区则复用既有粘贴芯片/包裹菜单或保持选区复制）

> 所有新建/重命名弹窗统一走既有 `Overlay::NewNode` 与 `Overlay::Rename`（标题 `New doc` / `New folder` / `Rename`，英文文案，提交空名拒绝、弹窗保持打开）。

---

## 9. 键盘、鼠标、粘贴与事件循环全链路路由

### 9.1 键盘路由（`src/input/mod.rs` + `src/event/input.rs`）

在 `route_for_pane()` 中紧跟 `FocusedContainer::Prompt` 新增 `FocusedContainer::Docs` 分支（未映射按键一律吞掉，绝不泄漏至终端 PTY）：
- `Ctrl/Cmd+C` → `Routed::Copy`（有选区复制选区，无选区在编辑态复制全文，树态复制搜索框选区）
- `Ctrl/Cmd+X` → `Routed::Cut`（编辑态剪贴选区，树态剪贴搜索框选区）
- `Ctrl/Cmd+S`（无 Alt）→ `Routed::SaveDocs`（编辑态立即落库，复用同一保存反馈语义）
- 其余走 `docs_editor_command(key)`（复用 `editor_command(key)`，过滤掉 Prompt 专属的 `TogglePageList` / `ToggleRecentPages` / `PagePrev` / `PageNext` / `NewPage` / `CopyTemplateBlock`，保留 `TogglePromptList`（`Ctrl/Cmd+L` 切换树/编辑）、移动、编辑、列表缩进、Undo/Redo、全选、面板导航/确认/关闭）→ `Routed::DocsEditor(EditorCommand)`。

### 9.2 鼠标路由全清单

| 模块 | 精确改动点 |
|---|---|
| `src/event/mouse/press.rs` | 1. `tab_row_at` 空白点击新增 `RightTab::Docs => update::focus_docs(state)`；<br>2. 在 `RightTab::Todo` / `RightTab::Web` 旁新增 `RightTab::Docs` 分派，委托 `press::docs::handle_docs_mouse_down_left(...)`（不膨胀 `press.rs`）。 |
| `src/event/mouse/press/docs.rs`（新建） | 处理顺序与 Prompt 一致：滚动条按下 → 候选面板（paste/mention/refer/slash/block tab+item + `command_panel_contains` 兜底吞掉）→ 工具栏按钮（`Mode`/`New`/`Undo`/`Redo`/`Folders`/`Save`）→ 标题行吞点击并聚焦 → 树搜索框落光标/拖选 → 树行按下登记拖拽起点与双击计数 → 编辑器选区/双击/三击落光标。 |
| `src/event/overlay/mod.rs` | `open_right_click_menu` 在 `RightTab::Docs` 下：命令面板拦截 → 树视图按行/空白打开 `DocsFolder`/`DocsItem`/`DocsTree` 菜单 → 编辑视图打开 `DocsEditor` 菜单（含粘贴芯片处理）。 |
| `src/event/mouse/drag.rs` | 1. 新增 Docs 树滚动条/编辑器滚动条拖拽；<br>2. 新增 Docs 树行拖拽（`docs_drag` 更新与松手 `finish_docs_drag`）；<br>3. 文本选区拖拽与搜索框拖拽支持 `state.docs.id()`。 |
| `src/event/mouse/autoscroll.rs` | 树拖拽期间支持上下 2 行边缘 30ms 自动滚动（同 `prompt_drag`），拖出右栏进入主区自动取消。 |
| `src/event/mouse/hover.rs` | 1. `RightTab::Docs` 树视图行悬停更新 `state.docs_hover`（拖拽期抑制悬停）；<br>2. 编辑视图候选面板（paste/mention/refer/slash/block）悬停联动 `state.docs`。 |
| `src/event/mouse/wheel.rs` | 1. Docs 拖拽期间滚轮滚动树并刷新落点高亮；<br>2. 命中右栏且 `RightTab::Docs`（含紧凑模式兜底）：候选面板（paste/mention/refer/slash/block）优先吃滚轮 → 树视口按行滚 → 编辑器视口滚。 |
| `src/event/mouse/hit.rs` | 新增 `handle_docs_scrollbar_press` 与 `docs_text_rect` 辅助（小而薄，控制文件 < 1000 行）。 |
| `src/event/paste.rs` & `src/event/input.rs` | `handle_paste_event` 新增 `state.docs_focused() && state.right_tab == RightTab::Docs`：树视图写入 `docs_panel.search`，编辑视图走 `paste::handle_docs_paste`（复用路径/长文本粘贴状态机）。 |

### 9.3 焦点、切换、紧凑布局、Resize 与 Toast

1. **`src/app/update/right_panel.rs`**：
   - `focus_right_tab` 新增 `RightTab::Docs => FocusedContainer::Docs`；
   - `select_right_tab`：
     - 切离 `Docs` 时：先 `commit_editing_doc(state)` 兜底落库，再清 `clear_selection`、`state.docs.clear_panel()`、`state.docs_hover = None`、`state.docs_drag = None`、`state.docs_row_click = None`，**文档正文、光标、滚动、撤销栈、绑定文档与视图模式原样保留**；
     - 切入 `Docs` 时：置 `state.prompt_resize_pending = true`，同步 `docs` 提及根与 `refDir` 快照；
   - 新增 `docs_panel_active(state)`。
2. **`src/app/update/compact_layout.rs`**：
   - `sync_compact_layout`、`toggle_compact_right`、`back_to_compact_chat`、`clear_compact_transition_drags` 全部纳入 `FocusedContainer::Docs` 与 `RightTab::Docs`。
3. **`src/app/update/selection/mod.rs`**：
   - `clear_selection`、`has_visible_selection`、`selection_text` 覆盖 `state.docs.id()` 与 `docs_panel.search` 选区。
4. **`src/app/update/pane.rs` (`resize_panes`)**：
   - 在 `*id == state.prompt.id()` 分支同步计算 Docs 编辑内容区尺寸并调用 `state.docs.resize(docs_cols, docs_rows)`。
5. **`src/app/update/interaction.rs` & `src/ui/toast.rs`**：
   - `tick(state, now)` 追加 `tick_docs_autosave(state, now)`（同样 `800ms` 静置防抖，粘贴提案打开时暂停）；
   - `next_deadline(state)` 纳入 `state.docs.autosave_deadline(PROMPT_AUTOSAVE_DELAY)` 与 `mention_rescan_deadline()`；
   - `show_toast_at` 与 `ui/toast.rs` 均将 `state.docs.id()` 识别为右栏容器锚点（与 `state.prompt.id()` 等价）。
6. **`src/event/mod.rs` & `src/event/commands.rs` & `src/event/inventory.rs`**：
   - 切工作区 / 聚焦变化 / `FocusGained` 时同步 `docs` 提及根、MCP 与 Skills；
   - 启动与收到 `SettingsEvent::DocsCommandsChanged` 时调用 `commands::reload_docs_commands(state, force)`，将全局 `docsMD` 命令加载并写入 `state.docs.set_custom_commands(...)`；
   - 每轮循环追加 `commands::pump_docs_mention_scan(state, &sender)`；
   - 新增 `AppEvent::DocsMentionScanned { generation, root, entries }` 处理分支。

---

## 10. Web 设置页（`Right Panel -> Docs`）与 `docsMD` 全局命令管理

为支持用户在浏览器设置页可视化维护 `Docs` 专属的 `/` 纯 Markdown 自定义模板命令，新增全局文件存储与设置页视图（不涉及数据库 Schema 变更）：

1. **全局文件存储（`src/settings/docs_commands.rs`）**：
   - 存储路径：`<user-root>/command/docsMD/<name>.md`（`~/.lx-t[-dev]/command/docsMD`），与 `Prompt` 的 `<user-root>/command/<name>.md` 及工作区 `.lx-t/command/` 物理隔离；
   - 格式与校验：Frontmatter（`description`）+ 纯 Markdown 正文，独立校验保留名（`note` / `meeting` / `checklist` / `table` / `callout`，避免反向依赖 `crate::app`）与合法文件名，支持 `list_docs_commands`、`save_docs_command`、`rename_docs_command`、`delete_docs_command`。
2. **HTTP API 与热更新（`src/settings/service/docs_commands.rs`）**：
   - `GET /api/state` 附带 `docs_commands` 字段；
   - 新增 `/api/docs-commands` 路由组：`GET /api/docs-commands`、`PUT /api/docs-commands/<name>`、`POST /api/docs-commands/<name>/rename`、`DELETE /api/docs-commands/<name>`（严格按 HTTP 方法与后缀边界分派，避免 `"rename"` 合法命令名冲突）；
   - 写盘成功后广播 `SettingsEvent::DocsCommandsChanged` → TUI `event/inventory.rs` 调用 `commands::reload_docs_commands(state, true)` 实时刷新 `state.docs` 自定义 `/` 列表。
3. **浏览器前端资源（`assets/`）**：
   - `assets/web.html`：侧边栏 `Right Panel` 分组下排布 **`Prompt` / `Docs` / `Todo`**，新增 `#view-docs` 视图与 `#docs-editor` 编辑区；
   - `assets/settings_docs.js`：独立实现 `Docs` 自定义命令列表、草稿脏点追踪、新建/重命名/保存/删除与 i18n 刷新；
   - `assets/settings.js` & `assets/settings_commands.js`：接入 `Docs` 面板 resizer 与全局刷新，同时按 `< 1000` 行红线将 `Prompt` Custom Commands 逻辑从 `settings.js` 拆入 `assets/settings_commands.js`；
   - `assets/settings.css` & `assets/i18n_dict.js`：为 `#docs-editor` / `#docs-cmd-body` 提供 Flex 滚动约束，并在字典补充 `Right Panel -> Docs` 完整中英文对照词条。

---

## 11. 边界条件、错误处理与一致性保障

1. **脏正文并发保护（`pending_saves` + `revision`）**：
   - 编辑停顿 800ms 或切回树视图/切 Tab/切文档/关闭应用时，均调用 `commit_editing_doc`：先 `paste_cancel` / `text_paste_cancel` 回滚未确认粘贴占位符，再将正文写入内存树节点、登记 `pending_saves.push(id)` 并发出 `Effect::Docs(DocsEffect::SaveContent { id, content, editor, revision })`。
   - DB 重载树 `apply_docs_tree` 时，对仍在 `pending_saves` 中的 `doc_id` 保留内存最新正文，避免慢落库回流冲掉用户刚敲的字。
   - 落库回执 `mark_doc_persisted` 严格核对 `editor == state.docs.id()` 与 `revision`，仅在期间未发生新编辑时复位 `is_saved = true`（亮绿点）。
2. **编辑中文档被删除或重命名**：
   - 编辑视图右键 `Delete`（行内二次确认）删除当前文档后：解除 `editing = None`，切回 `DocsMode::Tree`，清空编辑器与 stash，并弹提示。
   - 重命名当前文档后：`apply_docs_tree` 自动更新标题行，不打断编辑光标与撤销栈。
3. **3 层文件夹嵌套与拖拽归类双重防线**：
   - App 层（`app/update/docs/drag.rs` `target_depth + 1 + subtree_height <= 2` + `can_create_subfolder` `depth < 2` 隐藏第 3 层 `New subfolder`）与 DB 层（`db/docs.rs` 事务校验 `DepthExceeded` / `FolderHasChildren` 与防环校验）双重阻断第 4 层嵌套（`Prompt` 仍保持 2 层上限）。
   - 搜索过滤词非空时禁用树拖拽；拖到自身或原容器为静默 no-op；拖到非法落点不亮目标高亮，松手弹 Danger Toast（`TOAST_DOCS_MOVE_DEPTH` / `TOAST_DOCS_MOVE_NESTED`）解释原因；写库失败自动重载 DB 真值。
4. **切出编辑视图再返回同一文档保留撤销栈**：
   - `show_docs_tree` 时将 `(doc_id, state.docs.history())` 暂存入 `docs_panel.editor_stash`；点击 `[/]` 或再次打开同一文档时经 `restore_history` 无损恢复撤销栈、光标与滚动位置。
5. **全英文界面文案**：
   - 全部用户可见文本集中在 `src/ui/text/workspace.rs`（`RIGHT_TAB_DOCS_LABEL`、`DOCS_PLACEHOLDER`、`DOCS_TREE_EMPTY`、`DOCS_TREE_SEARCH_PLACEHOLDER`、`DOCS_NEW_BUTTON_LABEL`、`MENU_DOCS_NEW_DOC`、`TOAST_DOCS_SAVE_FAILED`、`TOAST_DOCS_MOVE_DEPTH`、`TOAST_DOCS_MOVE_NESTED` 等），严禁中文文案泄漏到 TUI。

---

## 12. 测试策略（严格遵守单测文件 ≤ 1000 行规范）

所有新增测试严格镜像生产模块目录，不向已有超大测试文件（如 `src/app/update/tests.rs` 5749 行）堆积：

1. **DB 与迁移测试**：`src/db/docs/tests.rs`（v47→v48 升级幂等性、空库直建、`docs_folder` / `docs_item` CRUD、3 层深度允许与第 4 层拒绝、子树超 3 层移动拒绝、成环拒绝、文件夹级联删除）。
2. **Persistence Service 测试**：`src/db/service/docs_tests.rs`（惰性加载、`CreateFolder`/`CreateDoc`/`MoveDoc`/`MoveFolder`/`SaveContent` 成功与失败回滚、`shutdown` 自动提交脏文档）。
3. **PromptFeatures 与 Docs Slash 门控测试**：`src/app/prompt/tests.rs` 与 `src/app/markdown/` 测试（验证 `Prompt::new_docs` 下 `SlashMode::Docs` 仅弹出 5 个内置纯 Markdown 命令与 `docsMD` 自定义命令而不出现 `/gitWorkTree`/`/addTodo`/`/title`，`&&&`/`+++` 不触发 gutter/保护行/模板按钮，`@` 面板 4 Tab / `References` 全文复用 / `md` 块命令全部正常工作，且 `Prompt::new` 行为 100% 不变）。
4. **Docs 状态机与交互测试**：`src/app/docs/tests.rs`、`src/app/update/docs/tests.rs`（树过滤/折叠恢复、`doc_path` 嵌套路径、CRUD、拖拽 3 层校验与落点反显、800ms 自动保存与 `revision` 竞争、切 Tab 保留编辑态与撤销栈恢复、紧凑模式切换）。
5. **UI 渲染与命中测试**：`src/ui/right_panel/docs/tests.rs` + 更新 `src/ui/right_panel/tests.rs`（4 Tab 顺序 `Prompt │ Docs │ Todo │ Web`、窄屏逐个尾部丢弃、底边框 `Global` 且隐藏 `[pin]`、工具栏按钮退让、标题行完整路径与 `truncate_left_to_width` 左侧截断、树连接符/搜索框/拖拽落点渲染、编辑态 `/` / `@` / `References` / `md` 面板渲染与光标定位）。
6. **输入与事件层集成测试**：`src/event/tests/docs.rs`（新建独立场景文件：键盘路由不泄 PTY、鼠标点击/双击/右键行内确认/拖拽与滚轮、粘贴、`[refDir]` 从 Docs 打开并插回 `state.docs`、跨工作区切换动态更新 `@` 扫描根而文档内容不变、Web 设置页变更触发 `reload_docs_commands`）。
7. **Settings 与 Web 前端测试**：`src/settings/docs_commands.rs`（单测）、`src/settings/service/tests/`（`/api/docs-commands` CRUD/重命名/405/多行校验与 `/settings_docs.js`、`/settings_commands.js` 路由）、`tests/web_assets/` 与 `tests/web_i18n.rs`（DOM 约束与 `settings_docs.js` 词条/草稿回归）。

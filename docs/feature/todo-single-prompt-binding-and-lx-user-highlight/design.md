# Todo 单 Prompt 绑定与 lx 用户消息高亮 技术设计文档

> **状态**：待用户审核（未开始实现）
> **归属目录**：`docs/feature/todo-single-prompt-binding-and-lx-user-highlight/`
> **关联文档**：`docs/feature/todo-single-prompt-binding-and-lx-user-highlight/task.md`
> **依据／分析来源**：`src/db/prompt_todo.rs`、`src/app/update/prompt/todo_bind.rs`、`src/app/state/todo/prompt_binding.rs`、`src/ui/main_content/lx/history/{rows,paint,snapshot,sticky}.rs`、`src/ui/right_panel/prompt/mod.rs`、`src/ui/markdown.rs`；已完成 7 项 grill 确认（G1–G7）
> **涉及模块／遵循规范**：`app/`（纯状态与更新）、`db/`、`ui/right_panel/prompt/`、`ui/main_content/lx/`；遵循 `docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/lx-message-block-display.md`

---

## 1. 背景、代码事实与目标

### 1.1 Todo ↔ Prompt 绑定现状（多绑定漏洞）

| 事实 | 位置 | 说明 |
|---|---|---|
| Prompt 页只有单值绑定槽 | `src/app/prompt/tree.rs:33-41` | `PromptPage { ..., todo_binding: Option<PromptTodoBinding> }`，单页本身只能绑 1 个 Todo |
| DB 无唯一约束 | `src/db/migration.rs:609-629`（v36） | `workspace_prompt_page` 只有 `(todo_binding_kind, todo_binding_id)` 两列，未加 UNIQUE |
| 写入不清理其它页 | `src/app/update/prompt/todo_bind.rs:145-232` | `set_current_page_todo_binding` 只覆盖当前页；DB `set_prompt_page_todo_binding`（`src/db/prompt_todo.rs:194-211`）只更新目标页 |
| Fork 透传绑定 | `src/app/update/prompt/pages.rs:347-370` | 取源页 `todo_binding` 传给 `open_new_page_with_content_and_binding`，新页复制绑定，天然形成多页共绑 |
| `/addTodo` 允许重绑 | `src/ui/right_panel/prompt/panels/slash.rs:234-245` | `BoundOther` 只显示 `[bound]` 提示，确认仍覆盖当前页，不阻止其它页绑定同一 Todo |
| 解绑/同步是全局语义 | `src/app/update/todo/prompt.rs:115-187`、`src/app/state/todo/prompt_binding.rs:176-188`、`src/db/prompt_todo.rs:263-288` | `binding_targets_for_record` 把 `Group(gid)` 与全组成员 `Item(id)` 视为等价类；`unbind_all_prompt_pages_for_todo` 跨工作区清所有匹配页 |
| 等价匹配判定 | `src/app/state/todo/prompt_binding.rs:375-403` | `binding_matches_record`：`Group(gid)` 匹配同组记录；`Item(id)` 匹配自身或同 `group_id` 的成员 id |
| 启动/重载索引 | `src/db/service.rs:149-161`、`src/db/service/workspace.rs:459-475` | `list_all_prompt_todo_bindings`（`src/db/prompt_todo.rs:217-261`）按 `updated_at DESC, page_id DESC` 返回全库绑定快照，可能含历史重复 |
| 建页/升格写库 | `src/db/prompt_todo.rs:68-191`、`src/db/service.rs:405-436, 542-561` | `create_prompt_with_bindings`、`create_prompt_page_with_binding` 直接写入 `todo_binding_*` |

### 1.2 lx 用户消息渲染现状（纯文本无高亮）

| 事实 | 位置 | 说明 |
|---|---|---|
| 用户消息正文数据 | `src/ui/main_content/lx/history/rows.rs:13-32` | `UserSpanKind { Plain, CollapsedChip(FoldedKind), ExpandedChip(FoldedKind) }`；单行 `UserTextSpan { text, kind }` |
| 投影与软换行 | `src/ui/main_content/lx/history/rows.rs:119-253` | `wrap_user_projection` 用 `Projection` 展开/折叠粘贴芯片后逐字符按显示宽度换行；无芯片时走 `wrap()` 返回单个 `Plain` span |
| Snapshot 构造 | `src/ui/main_content/lx/history/snapshot.rs:842-905` | 取 `trim_matches(['\r','\n']).trim_end()` 后的原文，`wrap_user_projection` 后做 5 行折叠与 `UserRefLine` 附件树 |
| 用户消息绘制 | `src/ui/main_content/lx/history/paint.rs:632-701` | 整块铺 `user_message_bg(...)` 底色；`Plain` 一律 `style::chat_user_text_with(bg)`（`#dce2ec`）；芯片保持 `pasted_chip_with` / `pasted_bg_with` |
| 置顶摘要绘制 | `src/ui/main_content/lx/history/sticky.rs:154-211, 331-385` | `sticky_text` 用 `Projection` 得芯片标签后折叠空白成单行；正文单段 `chat_user_text_with(bg)` |
| 编辑器 token 扫描 | `src/ui/markdown.rs:130-145` | `scan(&text)`（含 `&&&`/`+++` 模板）与 `scan_plain(&text)`（纯 Markdown + `@` 提及/引用），返回逐逻辑行 `Vec<Token>`（字节范围 + `TokenKind`） |
| Token → 样式映射 | `src/ui/right_panel/prompt/mod.rs:768-803` | `pub(crate) fn token_style(kind: TokenKind) -> Style`，prompt 与 lx 输入框共用 |
| 编辑器显示→原文映射范式 | `src/ui/main_content/lx/input.rs:215-232, 400-441` | `mask_pasted_text` 等长屏蔽折叠 token 后扫描；`proj.display_to_raw(disp_pos)` 定位原文行与 token；代码 token 优先、`tracked_spans` 次之、再词法 token |
| 粘贴芯片不可套 Markdown 着色 | `docs/standards/lx-message-block-display.md:179` | 折叠块展开后的文本自身铺类型底色、普通前景、**不套 Markdown 词法着色** |
| 阅读/编辑器两套色板隔离 | `docs/standards/tui-design-requirements.md:55-57` | 阅读渲染用 `md_read_*`/`code_*`（Crisp Slate TrueColor）；编辑器高亮用 `markdown_*` ANSI/Indexed，带下划线提及；两者不得混用，由 `ui::style::tests` 守卫 |
| 用户消息底色规范 | `docs/standards/tui-design-requirements.md:127` | 首行 `> ` 用 `chat_user_prefix_with(bg)`；正文当前写明“纯文本正文用 `chat_user_text_with(bg)`”；整块铺底色 |

### 1.3 目标

1. 同一个 Todo 目标（`Item(id)` 或 `Group(gid)`，按等价类）在全局范围（跨工作区已保存页、临时页、DB）最多被一个 Prompt 页绑定；冲突时新绑定生效，旧页静默解绑。
2. lx 消息列表中所有用户消息气泡与置顶 sticky prompt 行支持与输入框同款的 Markdown/`@` 提及 token 着色，保留原文（不隐藏标记）、保留现有底色、换行、5 行折叠、粘贴芯片与选区/点击几何。

---

## 2. 已确认的架构决策（Grill 结论）

| 编号 | 决策 | 说明 |
|---|---|---|
| G1 | 唯一性作用域：**全局唯一，组等价** | 跨所有工作区、已保存页、临时页；`Item(id)` 与包含它的 `Group(gid)` 互相冲突；新绑定抢占并清除旧页绑定 |
| G2 | 抢占时旧页：**静默解绑** | 只清除旧页 `todo_binding`，不动旧页正文与编辑状态；旧页若正在编辑器打开，底部 Todo 栏立即消失；不弹确认/提示 |
| G3 | 历史重复数据：**加载时按最新收敛** | 启动加载绑定快照时，每个冲突目标保留 `updated_at DESC, page_id DESC` 最新一页，其余写入清空 `todo_binding` 并同步内存快照；不新增迁移版本、不改 `SCHEMA_VERSION` |
| G4 | Fork / 复制页：**不继承绑定** | 新页 `todo_binding = None`，源页绑定保持不变 |
| G5 | `/addTodo` 的 `[bound]` 条目：**直接确认抢占** | 不加二次确认、不禁用；保留 `[bound]` 标记提示 |
| G6 | lx 用户消息高亮语义：**编辑器同款 token 着色并保留原文** | 复用 `ui::markdown::scan_plain` + `token_style`；Markdown 符号与文字原样显示，只增加前景色/修饰符，不改变布局；颜色叠在用户消息底色 `bg` 上 |
| G7 | 高亮覆盖范围：**所有用户气泡 + sticky** | main / subagent / BTW / steer / private / rewind 选中态全部继承；顶部 sticky prompt 同样着色；粘贴芯片保持芯片专用色、不参与 token 着色；特殊卡片（`user_shell`、`reports`、build approved 等）不改 |

---

## 3. Todo 单绑定详细设计

### 3.1 不变量与边界

- **不变量 I1**：任意时刻，对任一冲突等价类（`Item(id)` 与其所在 `Group(gid)` 及同组全部 `Item(member)`），全局最多存在 1 个 Prompt 页持有其中之一。
- **不变量 I2**：内存（所有工作区 prompt tree、temp pages、`TodoPanel.saved_prompt_bindings`）与 DB `workspace_prompt_page` 行为一致。
- **等价类展开**：
  - 新绑定 `Group(gid)` → `{Group(gid)} ∪ {Item(m) | m.group_id == Some(gid)}`。
  - 新绑定 `Item(id)` → 若内存/DB 中 `id` 属于 `gid`，则同 `Group(gid)` 展开；否则仅 `{Item(id)}`。
  - 已删除/不存在的悬挂绑定只能按精确 `(kind, id)` 匹配（无记录可证明组关系）。
- **不新增 schema 变更**：SQLite `UNIQUE` 无法表达 `Item ↔ Group` 等价冲突，交给应用层 + DB 事务内查询 `todo.group_id` 展开解决。

### 3.2 内存侧：目标展开与冲突清理

在 `src/app/state/todo/prompt_binding.rs` 增加：

```rust
impl TodoPanel {
    /// 将单个绑定目标展开为完整冲突目标集合（含自身、聚合组与全部成员 Item）。
    pub fn binding_targets_for_binding(
        &self,
        binding: &PromptTodoBinding,
    ) -> Vec<PromptTodoBinding> {
        match binding {
            PromptTodoBinding::Group(group_id) => {
                let mut targets = vec![PromptTodoBinding::Group(group_id.clone())];
                for member in self.group_member_ids(group_id) {
                    push_unique(&mut targets, PromptTodoBinding::Item(member));
                }
                targets
            }
            PromptTodoBinding::Item(id) => self
                .record_by_id(id)
                .map(|record| self.binding_targets_for_record(record))
                .unwrap_or_else(|| vec![PromptTodoBinding::Item(id.clone())]),
        }
    }
}
```

> `group_member_ids` 目前已覆盖 `items`、`other_dates`、`other_scopes`（`src/app/state/todo/prompt_binding.rs:159-174`），与 `binding_matches_record` 等价语义一致。可能需将其可见性从私有调整为 `pub(super)` 或直接复用 `binding_targets_for_record`。

在 `src/app/state/todo/prompt_binding.rs` 增加内存清理辅助（供 reducer 和 service 共用）：

```rust
/// 清除所有工作区内存树/临时页中命中 targets 的绑定，返回被清除的已保存页 id。
/// `keep_saved_page` / `keep_temp` 用于排除当前正在设置绑定的页。
pub fn clear_prompt_bindings_for_targets(
    state: &mut AppState,
    targets: &[PromptTodoBinding],
    keep_saved_page: Option<i64>,
    keep_temp: Option<(usize, u64, u64)>,
) -> (bool, Vec<i64>)
```

实现遍历：
- 每个 `workspace.prompt_panel.tree.items()` 的所有 `item.pages`：`page.id == Saved(id)` 且 `Some(id) != keep_saved_page` 且 `page.todo_binding` 命中 `targets` → 置 `None`，记录 `id`；
- 每个 `workspace.prompt_panel.temps()` 的所有 `temp.pages`：`PromptPageId::Temp(id)` 且 `!keep_temp` 且命中 `targets` → 置 `None`；
- 不触碰 `content` / `updated_at` / `pending_saves`。

`Panel` 页在 `PromptPageId::Temp` 上的 `todo_binding` 仅内存存在，无需落库；已保存页需由 DB/effect 清库。

`TodoPanel` 快照索引新增辅助：

```rust
pub fn remove_saved_prompt_bindings_for_targets_except(
    &mut self,
    targets: &[PromptTodoBinding],
    keep_page: Option<i64>,
);

pub fn remove_saved_prompt_pages(&mut self, page_ids: &[i64]);
```

### 3.3 Reducer：`set_current_page_todo_binding`（`src/app/update/prompt/todo_bind.rs:145-232`）

改造核心流程（保持现有“绑定后展开栏、同步模板状态、清选区”等尾巴不变）：

```rust
pub fn set_current_page_todo_binding(
    state: &mut AppState,
    binding: Option<PromptTodoBinding>,
) -> bool {
    // 1. 取当前 workspace / editing / 当前页 identity；与现有相同。
    // 2. 若当前页 todo_binding == binding 直接返回 false（现有逻辑）。
    // 3. 若 binding 为 Some(new_binding)：
    if let Some(new_binding) = binding.as_ref() {
        let targets = state.todo.binding_targets_for_binding(new_binding);
        let (memory_changed, cleared_saved_ids) = clear_prompt_bindings_for_targets(
            state,
            &targets,
            current_page.saved_id(),          // 排除当前页
            current_page.temp_identity(),     // 排除当前页
        );
        // 同步内存快照索引：清掉其它页
        state.todo.remove_saved_prompt_bindings_for_targets_except(
            &targets,
            current_page.saved_id(),
        );
        // 记录是否清掉了 DB 索引中的旧绑定（供 Temp 页决定是否推 UnbindAll 效应）
        let cleared_any_saved = memory_changed || !cleared_saved_ids.is_empty();
    }
    // 4. 现有：更新当前页 todo_binding。
    // 5. 现有：Saved 页 push Effect::SetPromptPageTodoBinding（DB 事务内做排他清理）；
    //    Temp 页若刚清掉了其它已保存页绑定 → push Effect::UnbindAllPromptTodoPages { targets }。
    // 6. 现有：更新 saved_prompt_bindings（当前页）、todo_scroll/todo_collapsed/选区/flag/模板同步。
}
```

关键点：
- Saved 页设置绑定时，`Effect::SetPromptPageTodoBinding` 载荷保持现结构 `{ workspace, prompt_id, page_id, binding }`；DB 方法自行按 `todo.group_id` 计算冲突集合并在**同一事务**先清理其它页再更新目标页，返回被清页 id 列表 `Result<Vec<i64>>`。
- Temp 页设置绑定时无自身 DB 行；若冲突清理涉及已保存页（或索引中存在旧绑定），推 `Effect::UnbindAllPromptTodoPages { targets }`（`targets` 由 `TodoPanel::binding_targets_for_binding` 给出）。若没有任何旧绑定被清，可不推。
- 换绑同一冲突等价类内目标（如当前页从 `Group(gid)` 改为 `Item(member)`）时，靠 `keep_saved_page / keep_temp` 排除当前页，避免把当前页自己清空。
- `sync_bound_todo_after_prompt_edit` 的 `sync_all_bound_pages_from_todos` 可保留（虽然在唯一性下多数只命中当前页，仍作为安全网）。

### 3.4 DB 排他写入（`src/db/prompt_todo.rs`）

新增事务内冲突展开与清理辅助：

```rust
/// 在事务/连接上按 `todo.group_id` 展开绑定目标的冲突集合（含自身）。
fn conflict_targets_for_binding(
    conn: &rusqlite::Connection, // 或 &Transaction
    binding: &PromptTodoBinding,
) -> Result<Vec<PromptTodoBinding>> {
    let mut targets = Vec::new();
    match binding {
        PromptTodoBinding::Group(gid) => {
            push target Group(gid);
            query "SELECT id FROM todo WHERE group_id = ?1" -> Item(id);
        }
        PromptTodoBinding::Item(id) => {
            push target Item(id);
            if let Some(gid) = query "SELECT group_id FROM todo WHERE id = ?1"? {
                if let Some(gid) = gid.filter(non_empty) {
                    push Group(gid);
                    query ids WHERE group_id = ?gid -> Item(member);
                }
            }
        }
    }
    dedup(targets);
    Ok(targets)
}

/// 清除命中 targets 的其它页绑定（排除 keep_page_id），返回被清除的页 id。
fn clear_conflicting_pages(
    tx: &rusqlite::Transaction,
    targets: &[PromptTodoBinding],
    keep_page_id: Option<i64>,
) -> Result<Vec<i64>> {
    // 先 SELECT id WHERE (kind,id) IN targets AND (?keep IS NULL OR id != ?keep)
    // 再 UPDATE workspace_prompt_page SET todo_binding_kind=NULL, todo_binding_id=NULL,
    //      updated_at=datetime('now') WHERE id IN (...)
    // 返回被清页 id
}
```

改造持久化入口：

1. `set_prompt_page_todo_binding(&self, page_id, binding) -> Result<Vec<i64>>`
   - 开 `write_transaction()`；
   - `binding == Some(b)`：`targets = conflict_targets_for_binding(&tx, b)`；`cleared = clear_conflicting_pages(&tx, &targets, Some(page_id))`；
   - `UPDATE ... WHERE id = page_id`，`updated == 0` 返回 `Err(DbError::PageMissing)`；
   - `binding == None`：仅更新当前页为 NULL，`cleared` 为空；
   - commit 返回 `cleared`。
2. `create_prompt_with_bindings`、`create_prompt_page_with_binding`
   - 每插入一个带 `Some(binding)` 的页前，在事务中调用 `clear_conflicting_pages(&tx, &conflict_targets_for_binding(&tx, binding)?, None)`，保证建页/升格保存/Fork 携带绑定时同样不会产生多绑定（Fork 实际传 `None`）。
3. 新增启动收敛方法：

```rust
/// 全库绑定快照收敛：按 `updated_at DESC, page_id DESC` 每冲突等价类保留最新一页，
/// 其余页置空 `todo_binding_*` 并落库；返回保留下来的绑定列表。
pub fn converge_prompt_todo_bindings(&self) -> Result<Vec<PromptTodoPageBinding>>
```

实现步骤：
- 开事务；按现有 `list_all_prompt_todo_bindings` 的 JOIN + 排序取出所有非空绑定行；
- 维护 `claimed: HashSet<PromptTodoBinding>`（需为 `PromptTodoBinding` 派生 `Hash`）；
- 对每行计算 `conflict_targets_for_binding`：若任一 target 已在 `claimed`，该行为重复 → 收集 `page_id` 到 `duplicate_ids` 并跳过；否则全部 target 插入 `claimed`，保留该行；
- 对 `duplicate_ids` 批量执行 `UPDATE ... SET todo_binding_kind=NULL, todo_binding_id=NULL, updated_at=datetime('now') WHERE id IN (...)`；
- commit；返回保留行（路径规范化逻辑与 `list_all_prompt_todo_bindings` 一致，可抽取共用 `decode_page_binding_row` 辅助避免复制）。
- `Database::list_all_prompt_todo_bindings` 保持只读语义不变（测试/工具仍可用），仅新增 `converge_prompt_todo_bindings`。

### 3.5 Effect 服务层（`src/db/service.rs`、`src/db/service/workspace.rs`）

1. `Service::load_todos`（`src/db/service.rs:149-161`）：
   - 绑定加载由 `db.list_all_prompt_todo_bindings()` 改为 `db.converge_prompt_todo_bindings()`；
   - 失败仍 `tracing::warn!` 不阻断启动。
2. `reload_saved_prompt_bindings`（`src/db/service/workspace.rs:459-475`）：
   - 同样改调 `converge_prompt_todo_bindings()`，保证任何重载都顺带收敛。
3. `Effect::SetPromptPageTodoBinding` 分支（`src/db/service.rs:562-600`）：
   - `db.set_prompt_page_todo_binding(page_id, binding.as_ref())` 现返回 `Result<Vec<i64>>`（被清除的旧页 id 列表）；
   - 成功后：`state.todo.remove_saved_prompt_pages(&cleared_ids)`；遍历所有工作区内存树/临时页，把 `PromptPageId::Saved(id)` 在 `cleared_ids` 中的页 `todo_binding=None`（防直接 effect 测试/异步竞态），`changed |= ...`；
   - 再执行现有逻辑：`set_saved_prompt_binding` 更新当前页快照、同步同 `repo_key` 工作区页（排除 page_id 本身）、同步 `sync_prompt_todo_bound_flag` / `prompt_resize_pending`。
   - 注意：cleared 页可能处于其它工作区甚至未载入工作区；内存树里有的都要清，快照索引移除。
4. `Effect::UnbindAllPromptTodoPages`（`workspace.rs:170-172`）保持现状；Temp 抢占时若需清库走它即可。

### 3.6 Fork 取消绑定继承（`src/app/update/prompt/pages.rs`）

- `fork_prompt_page`（`src/app/update/prompt/pages.rs:345-383`）：
  - 不再读取/传递源页 `binding`；调用 `open_new_page_with_content(state, fork_page_content(&content))` 或 `open_new_page_with_content_and_binding(state, ..., None)`。
  - 文案/注释同步：`Effect::CreatePage.todo_binding`（`src/app/effects.rs:105-113`）注释改为“新页初始 Todo 绑定（当前仅普通新建/Fork 均为 None；保留字段供建页通路）”。若确认无其它调用，可移除 `_and_binding` 形参简化 `open_new_page_with_content`。
- `DB::create_prompt_page_with_binding` 仍保留（测试或用例），但事务内强制排他。

### 3.7 `/addTodo` 选择器与 Todo 面板

- `/addTodo` 选择器：不改过滤与 `[bound]` 显示逻辑；选中 `BoundOther` 后仍走 `PromptTodoAction::SetBinding` → `set_current_page_todo_binding` 抢占旧页（G5）。
- `todo_chooser` 的 `TodoBindState` 仍按现有 `is_todo_candidate_bound` 判定；唯一性下至多一页，但 `[bound]`/`[current]` 标记逻辑无需改。
- 右侧 Todo 面板：`is_todo_record_bound` / `open_todo_prompt` / `Unbind prompt` 沿用现有全局匹配；绑定唯一后 `todo_prompt_target` 自然只有一个目标，无需改排序逻辑。
- 文档/测试中需要确认无任何路径再产生多绑定：`Effect::SetActivePage` 等不涉及。

### 3.8 历史数据收敛语义（G3）

- 启动时 `load_todos` 调用 `converge_prompt_todo_bindings`：
  - 对每个冲突等价类按 `updated_at DESC, page_id DESC` 保留最新一页（与现有 `list_all_prompt_todo_bindings` 排序一致，即“优先给新的”）；
  - 重复页写空两列并更新 `updated_at=datetime('now')`（或保持原时间，建议更新以与现有解绑写库风格一致）；
  - 不 bump `SCHEMA_VERSION`，无新 migration。
- 若存在跨组等价（`Group(gid)` vs 同组成员 `Item(id)`），依赖 `todo.group_id` 查询识别；已删除成员的悬挂 `Item(id)` 不参与组等价，按精确目标冲突处理（边界说明）。

### 3.9 测试设计（Todo）

| 测试文件 | 用例设计 |
|---|---|
| `src/db/prompt_todo/tests.rs` | ① `set_prompt_page_todo_binding_clears_conflicting_pages_in_transaction`：两工作区不同页绑同一 `Item`，再绑新页 → 旧页被清，返回值含旧页 id；② `group_and_member_item_bindings_conflict`：`todo` 表中同 `group_id` 两条记录，先绑 `Group`，再绑成员 `Item` 或反之 → 旧绑定被清；③ `create_prompt_with_bindings_keeps_latest_binding_only`：批量/建页携带重复目标 → 旧页清空；④ `converge_prompt_todo_bindings_keeps_newest_and_clears_duplicates`：用 raw SQL 造重复行（同 Item 跨工作区、Group vs member Item），设不同 `updated_at`/`page_id`，断言保留最新、旧行 DB 为 NULL、返回列表无重复、二次调用幂等。 |
| `src/db/service/tests/prompt_todo.rs` | ① `SetPromptPageTodoBinding` effect 抢占后 DB 与内存树/快照/其它工作区全部只剩新页；② `load_todos` 对预置重复数据收敛；③ `UnbindAllPromptTodoPages` 既有测试适配（见下）。 |
| `src/app/update/prompt/todo_bind/tests.rs`（或其 `tests/` 子目录） | ① Saved 页绑定已被另一页绑定的 Todo → 旧页 `todo_binding=None`、正文不变、新页生效、effect 发出；② Temp 页抢占 Saved 页 → Saved 页内存清空且推 `UnbindAllPromptTodoPages`；③ Group ↔ 成员 Item 互相抢占；④ 当前页在同等价类内从 `Group` 换绑 `Item` 不被自己清空；⑤ 自身重复绑定同目标仍返回 `false`。 |
| `src/app/update/prompt/tests.rs` / `pages` 相关测试 | fork 带绑定页后，新页 `todo_binding=None`，源页仍保持原绑定。 |
| `src/ui/right_panel/todo/tests/binding.rs`、`src/event/tests/prompt_todo/chooser.rs` | 选择器选中 `[bound]` 项后直接抢占、其 `[bound]` 标记随后转移；既有渲染测试不破。 |
| 既有测试适配 | `db/prompt_todo/tests.rs::unbind_all_prompt_pages_for_todo_clears_item_and_group_across_workspaces` 原先依赖 `create_prompt_with_bindings` 造出重复绑定（`todo-1` 跨 A/B 两页）。改为用 raw SQL 直接写重复行（或调整期望为建库时已抢占后剩多少条），保留对 `unbind_all_prompt_pages_for_todo` 跨区批量清理的覆盖。 |

---

## 4. lx 用户消息高亮详细设计

### 4.1 总体方案（G6/G7）

复用编辑器词法扫描与样式映射，**不引入阅读渲染器**、不消费 Markdown 标记、不改行几何：

1. 在用户消息 snapshot 的 `wrap_user_projection` 中，对非芯片的普通文本字符，通过 `Projection::display_to_raw` 映射回原文位置，在 `mask_pasted_text(display_text)` 的 `ui::markdown::scan_plain` 结果中查找所属 token；把结果写入 `UserSpanKind::Token(TokenKind)`，相邻同 token 合并。
2. `paint.rs::draw_user_text` 对 `UserSpanKind::Token(kind)` 使用 `crate::ui::right_panel::prompt::token_style(kind).patch(bg)`，保留气泡底色；`Plain` 仍用 `style::chat_user_text_with(bg)`；芯片分支不变。
3. `sticky.rs::render_sticky_prompt_with_style` 对截断后的摘要文本同样 `scan_plain` 分段着色并 `.patch(bg)`，保持整行底色与 `> ` 前缀不变。
4. 不修改 `BlockKey` / `list_signature` / `step_signature` 缓存键：token 类型完全由内容决定，缓存失效条件不变；芯片颜色已在绘制期动态取，同理 token 样式也在绘制期/span 构造期由内容决定。

### 4.2 用户消息 Span 与换行（`src/ui/main_content/lx/history/rows.rs`）

数据模型改动：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UserSpanKind {
    Plain,
    /// 命中编辑器词法 token（Markdown 标记/行内代码/提及/链接等）。
    Token(crate::ui::markdown::TokenKind),
    CollapsedChip(crate::app::paste::FoldedKind),
    ExpandedChip(crate::app::paste::FoldedKind),
}
```

`wrap_user_projection` 关键改动（重点）：

```rust
pub(crate) fn wrap_user_projection(
    display_text: &str,
    expanded: &ExpandedPastes,
    width: u16,
) -> (Vec<UserTextLine>, Vec<UserPasteSpan>) {
    // 1. 原文行首字节偏移表（与 input.rs / prompt mod.rs 同口径）
    let mut raw_line_starts = Vec::new();
    let mut offset = 0usize;
    for line in display_text.split('\n') {
        raw_line_starts.push(offset);
        offset += line.len() + 1;
    }
    // 2. 等长屏蔽 <pasted-...> 后扫描；忽略 &&&/+++ 模板语义
    let masked = crate::app::paste::mask_pasted_text(display_text);
    let tokens = crate::ui::markdown::scan_plain(&masked);
    // 3. 删除原 `if !proj.has_tokens() { return wrap(...) }` 纯文本短路：
    //    统一走逐字符换行循环，以便对无芯片消息也输出 Token spans。
    let proj = Projection::new(display_text, expanded);
    let proj_text = proj.text();
    // ... 现有逐行/逐字符宽度换行逻辑保持不变（row_ranges 计算同原实现）...
    for (offset, ch) in proj_text[row_start..row_end].char_indices() {
        let disp_pos = row_start + offset;
        let kind = match proj.segment_at(disp_pos).map(|s| &s.kind) {
            Some(SegmentKind::Chip { kind, expanded: false, .. }) =>
                UserSpanKind::CollapsedChip(kind.clone()),
            Some(SegmentKind::Chip { kind, expanded: true, .. }) =>
                UserSpanKind::ExpandedChip(kind.clone()),
            _ => {
                let raw_pos = proj.display_to_raw(disp_pos);
                let raw_line = raw_line_starts
                    .partition_point(|&start| start <= raw_pos)
                    .saturating_sub(1);
                let line_start = raw_line_starts.get(raw_line).copied().unwrap_or(0);
                let rel_raw = raw_pos.saturating_sub(line_start);
                let lex_token = tokens.get(raw_line).and_then(|line_tokens| {
                    line_tokens.iter().find(|token| token.range.contains(&rel_raw))
                });
                lex_token.map_or(UserSpanKind::Plain, |token| {
                    UserSpanKind::Token(token.kind)
                })
            }
        };
        if let Some(last) = spans.last_mut().filter(|s| s.kind == kind) {
            last.text.push(ch);
        } else {
            spans.push(UserTextSpan { text: ch.to_string(), kind });
        }
    }
    // 4. paste_spans 计算完全不变
}
```

关键点：
- **芯片优先**：`SegmentKind::Chip`（折叠/展开）直接定为芯片 span，不查 token；展开芯片原文仍走 `pasted_bg_with`、不套 Markdown（符合 `docs/standards/lx-message-block-display.md:179`）。
- **原文映射**：`proj.display_to_raw` 的输入是投影文本字节偏移，输出是 `display_text` 原始字节偏移；`mask_pasted_text` 等长替换折叠 token 为空格，token range 与原文偏移一一对应，切片安全。
- **不含模板块**：选 `scan_plain` 而非 `scan`，避免把用户消息中的 `&&&`/`+++` 按 Prompt 模板语义着色（G6 已确认“等价扫描 + `token_style`”，`scan_plain` 覆盖全部 Markdown + `@` 提及/引用）。
- **不改变几何**：`row_ranges` 换行、空行、`UserPasteSpan` 列区间、5 行折叠判断（`snapshot.rs:886-898`）完全不改；仅 span 切分更细，文本拼接与显示宽度一致。
- `UserSpanKind` 仍派生 `Clone/PartialEq/Eq`（`TokenKind` 已 `Clone, Copy, PartialEq, Eq`）。

### 4.3 绘制（`src/ui/main_content/lx/history/paint.rs:662-701`）

```rust
let span_style = match &span.kind {
    UserSpanKind::Plain => style::chat_user_text_with(bg),
    UserSpanKind::Token(kind) => {
        crate::ui::right_panel::prompt::token_style(*kind).patch(bg)
    }
    UserSpanKind::CollapsedChip(kind) => {
        style::pasted_chip_with(kind, history.custom_paste_items)
    }
    UserSpanKind::ExpandedChip(kind) => {
        style::pasted_bg_with(kind, history.custom_paste_items)
    }
};
```

说明：
- `token_style(kind)` 返回编辑器 ANSI/Indexed 色板语义样式（`summary` 提及带下划线、`@ref/` 加粗等，见 `src/ui/style/markdown.rs:171-547`）；`.patch(bg)` 把 `bg`（`chat_user_bg` / steer / private / BTW / rewind target 等）叠加为背景，保证整块底色一致，不破坏“阅读色板 vs 编辑器色板隔离”。
- `bg` 是 `Style`（仅 `bg` 字段），`token_style` 不设背景；patch 后前景/修饰符来自 token，背景来自气泡。

### 4.4 Sticky prompt 行（`src/ui/main_content/lx/history/sticky.rs:331-385`）

在 `render_sticky_prompt_with_style` 的正文绘制处，用分段辅助替换单段 `put_buffer_line`：

```rust
let truncated = truncate_with_ellipsis(&text, remaining);
x = draw_sticky_highlighted(buf, x, row.rect.y, &truncated, bg, content.right());
```

辅助函数：

```rust
fn draw_sticky_highlighted(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    text: &str,
    bg: Style,
    limit: u16,
) -> u16 {
    // sticky 文本已由 Projection 折叠为芯片标签且空白压成单行，无需再 mask；
    // 截断后的文本直接 scan_plain，token range 为单行字节偏移。
    let tokens = crate::ui::markdown::scan_plain(text)
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut cursor = 0usize;
    for token in tokens {
        let start = token.range.start.min(text.len());
        let end = token.range.end.min(text.len());
        if start < cursor || start > end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if cursor < start {
            x = put_buffer_line(
                buf, x, y, &text[cursor..start],
                style::chat_user_text_with(bg), limit,
            );
        }
        x = put_buffer_line(
            buf, x, y, &text[start..end],
            crate::ui::right_panel::prompt::token_style(token.kind).patch(bg),
            limit,
        );
        cursor = end;
    }
    if cursor < text.len() {
        x = put_buffer_line(
            buf, x, y, &text[cursor..],
            style::chat_user_text_with(bg), limit,
        );
    }
    x
}
```

关键点：
- `> ` 前缀与整行底色、尾部留白逻辑不变；`sticky_text` 的摘要来源与 512 字符采样不变。
- 截断后 `…` 落在末尾无 token 区间，按普通正文色绘制。
- 所有 token span 在 `put_buffer_line` 内按宽字符两列写入，不跨 `limit` 半写；列宽截断由 `truncate_with_ellipsis` 先行处理。

### 4.5 规范文档同步

实现时需更新：
- `docs/standards/tui-design-requirements.md:127`：用户消息正文描述从“纯文本正文用 `chat_user_text_with(bg)`”改为“普通文本底色/前景 `chat_user_text_with(bg)`，Markdown/提及 token 采用编辑器同款 `token_style` 叠加在用户消息 `bg` 上；保留原文与标记，不改布局”。
- `docs/standards/tui-design-requirements.md:55` 中提及“用户消息与置顶行纯文本”措辞同步为“普通文本部分”。
- `docs/standards/tui-design-requirements.md:148-149` sticky 单行摘要描述补充 token 着色。
- `docs/standards/lx-message-block-display.md:179` 补充：用户历史消息普通正文支持编辑器同款 token 着色，折叠芯片与展开原文仍不套 Markdown 着色。

### 4.6 测试设计（lx 高亮）

| 测试文件 | 用例设计 |
|---|---|
| `src/ui/main_content/lx/history/tests/user_highlight.rs`（新文件，并在 `history/tests.rs` 声明 `mod user_highlight;`） | ① `user_message_plain_text_keeps_body_style_and_bg`：纯文本每个 cell 仍 `chat_user_text_with(bg)` + `bg`（回归）；② `user_message_highlights_markdown_and_mentions_preserving_raw_text`：输入 `**bold** \`code\` @[refer-file](a.rs) @ref/a/b` 等，断言屏幕文本原样保留（含 `**`/反引号/提及语法），对应字符前景/修饰符等于 `token_style(TokenKind::...)` 且所有正文 cell 背景仍为 `chat_user_bg()`；③ `user_message_highlight_preserves_steer_private_btw_rewind_bg`：不同 `bg` 下 token cell 仍带对应背景；④ `user_message_expanded_paste_keeps_paste_bg_without_token_style`：展开粘贴正文不被 Markdown 着色；⑤ `user_message_folded_paste_chip_keeps_chip_style_and_token_neighbors`：芯片与相邻文本各自样式正确，点击列区间/折叠几何回归；⑥ `user_message_highlight_does_not_change_folding_rows`：带 token 的 6 行长消息仍折叠 5 行 + hint。 |
| `src/ui/main_content/lx/history/tests/sticky.rs`（追加） | ① `sticky_prompt_highlights_tokens_and_keeps_bg`：摘要含 `**bold**` 或 `@ref/a/b`，断言 token cell 样式为 `token_style(...).patch(bg)` 且整行底色一致；② 既有无 token 测试 `sticky_prompt_plain_text_uses_crisp_slate_body_fg` 保持通过。 |
| `src/ui/main_content/lx/history/tests/user_folding.rs`（追加或回归） | 既有粘贴芯片、附件引用树、首行缩进、`@` 原文保留测试全部通过；新增断言 `@[refer-*]` 在正文中着色、下方引用树仍保持 `user_ref_*` 标签色。 |
| 规范守卫 | 运行 `ui::style::tests`，确保两套色板隔离守卫未被破坏（不改 `style/` 语义函数，仅消费 `token_style`）。 |

---

## 5. 影响面与风险

| 风险／注意点 | 缓解 |
|---|---|
| 旧 DB 存在多绑定，`unbind_all` 既有测试依赖重复种子 | 明确调整该测试：用 raw SQL 构造重复行测试 `unbind_all`，不依赖 `create_prompt_with_bindings` 产生重复 |
| `PromptTodoBinding` 需 `Hash` 用于收敛去重 | 在 `src/db/prompt_todo.rs:11-15` 派生 `Hash`（字段为 String，无副作用） |
| `set_prompt_page_todo_binding` 返回值签名变化 | 更新调用点与测试；`Service` 使用返回的 cleared ids 同步快照/内存 |
| 未载入工作区内存树/停泊树缓存 | DB 已清理，下次加载读 DB；已打开工作区内存同步由 reducer + service 双重清除；`saved_prompt_bindings` 索引同步清理 |
| 临时页绑定被抢占时仅内存、无 DB 行 | reducer 清内存其它页，Temp 抢占 Saved 时补 `UnbindAllPromptTodoPages`；Saved 抢占 Temp 时直接清内存 temp |
| 悬挂/已删除 Todo 的组等价识别 | 以当前内存/DB `todo` 表现有记录展开；已删除条目仅精确匹配，并在文档中说明 |
| lx 用户消息逐字符查 token 性能 | 复用 `scan_plain` 一次扫描 + 顺序查找；历史块有 snapshot 缓存，仅内容/宽度变化时重算；单消息内 token 列表小 |
| 用户消息底色被 token 样式覆盖 | 统一 `token_style(kind).patch(bg)`，测试覆盖多种用户消息底色 |
| `scan_plain` 在粘贴 token 内误识别 | 扫描前 `mask_pasted_text(display_text)` 等长屏蔽；芯片走 `SegmentKind::Chip` 专用样式 |
| 与阅读渲染色板混用 | 仅使用 `token_style`（编辑器 ANSI/Indexed 色板），不调用 `markdown_render`；`ui::style::tests` 守卫 |

---

## 6. 验收标准

1. **Todo 唯一性**：
   - `/addTodo` 在任意 Prompt 页（保存页/临时页，任意工作区）绑定已绑定目标时，旧 Prompt 页绑定静默清除、正文不变、底部 Todo 栏消失（若打开中）；数据库与内存/快照仅保留新页。
   - `Item` 与同 `Group` 的成员互相抢占生效。
   - Fork 带绑定页后新页未绑定、源页绑定不变。
   - 预置重复 DB 启动后收敛为最新一页绑定，旧行置空且幂等。
2. **lx 用户消息高亮**：
   - 所有用户气泡（main/subagent/BTW/steer/private/rewind）与 sticky prompt 中 Markdown 与 `@` 提及按编辑器 `token_style` 着色，原文和符号原样显示，气泡底色在所有 cell 保持正确。
   - 软换行、5 行折叠、粘贴芯片折叠/展开、芯片命中列、附件引用树、选区复制等既有行为无回归。
   - 规范文档同步更新。
3. **验证命令**：
   - 按影响范围先跑：`cargo test db::prompt_todo`、`cargo test db::service::tests::prompt_todo`、`cargo test app::update::prompt::todo_bind`、`cargo test app::update::todo::tests::prompt`、`cargo test ui::right_panel::todo`、`cargo test ui::right_panel::prompt`、`cargo test ui::main_content::lx::history`、`cargo test ui::main_content::lx::tests`；
   - 最终：`cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；
   - TUI 交互与外观由用户运行 `cargo run` 自行确认（agent 无法交互式验证 TUI）。

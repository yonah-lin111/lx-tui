# 右侧 Todo 面板体验增强、Web 设置分组重组与 Prompt 底部 Todo 栏交互对齐：执行任务清单

> 特性目录：`docs/feature/todo-panel-enhancements/`
> 详细设计：[design.md](./design.md)
> 审查记录：[review.md](./review.md)
> 分支 / 工作区：`feat/todo-panel-enhancements`（`.worktrees/todo-panel-enhancements`；已合入 `dev` merge commit `f821fc2b`，工作树与分支已移除）
> 日期：2026-11-22

---

## 1. 核心功能与补充需求实施清单

### Phase 1：Todo 排序与 Prompt 底部 Todo 栏基础改造
- [x] `3ff1f960` — 显式排序升级为 `InProgress → Todo → Done`，再按聚合组最高优先级与原位置稳定排序（`src/db/todo.rs`、`src/app/state/todo/{group,binding}.rs`、`src/db/todo/query.rs`）。
- [x] `b19c062b` — Prompt 底部绑定 Todo 栏移除正文点击跳转与悬停、新增正文拖选复制与右上角独立 `[↗]` / `[▼]`/`[▲]` 按钮。

### Phase 2：Todo 快捷键、绑定态增强与 `@Types` 类型体系
- [x] `55ffcf74` / `6a2e5169` — Todo 列表态与编辑态新增独立项/分组项新建快捷键及延迟聚合组幽灵行预览。
- [x] `bf79c529` — 跨工作区绑定索引、已绑定 Todo 琥珀色 `[ ]`（`Color::Indexed(214)`）、右键菜单新增 `Open prompt` 与行内确认 `Unbind prompt`。
- [x] `2844d143` — Todo 6 个只读内置类型 + 自定义类型（10 色安全调色板）、`config/todo.json` 持久化与热重载、`GET/PUT /api/todo/types`、类型前缀着色与命令面板。

### Phase 3：补充打磨与交互对齐
- [x] `d658f74e` — 采纳类型前缀保留光标后正文、触发符切换为 `@`、`@Types` 面板布局与 Prompt 命令面板对齐。
- [x] `87fe77d4` — Web Settings 左侧栏新增可折叠 `Right Panel` 分组（`Prompt` + `Todo`），迁移 `Commands` 与 `Todo Types`，顶栏 Todo 看板容器重命名为 `#view-todo-page`。
- [x] `576a4abc` — Prompt 底部 Todo 栏右上角按钮互换为 `[↗]─[▼]` / `[↗]─[▲]`（1 列分割线横线间隔），移除按钮悬停高亮与关联死代码。
- [x] `9e0542d0` — Prompt 底部 Todo 栏选区增加 `dragging` 生命周期、按下自动聚焦 Prompt、松开保留高亮不再自动复制，统一经 `Ctrl/Cmd+C` 复制并锚定右栏 Toast。
- [x] `262ed88d` — 精简 Todo 新建快捷键为 `Shift+Enter`（独立项）与 `Ctrl+Enter`（分组项），移除并吞掉 `Shift+Ctrl/Cmd+Enter` 与 `Cmd+Enter`。
- [x] `c88c2e4e` — Prompt 底部 Todo 栏选区 1:1 对齐 `lx` 消息列表（双击选词/按词拖拽、三击逻辑行/按行拖拽、四击循环、拖拽中滚轮联动、右键菜单抑制）。

---

## 2. 全面代码审查与缺陷整改（P0–P3）

### Review 产出与文档补全
- [x] 三路并行只读审查全部分支变更（`dev..HEAD`，12 commits / 107 files），完成 `design.md`、`task.md`、`review.md` 编写与分级排序（P0 × 0、P1 × 9、P2 × 8、P3 × 9）。

### P1 整改（全部必修）
- [x] **P1-1**：修复 `src/ui/right_panel/todo/item.rs` 行内编辑首行含 `<type>:` 前缀与选区时 `cur_x` 重复累加 `head_width` 错位，并补测。
- [x] **P1-2**：在 `src/event/overlay.rs` 右键分发中拦截 `@Types` 面板区域，避免穿透提交编辑并弹出右键菜单，并补测。
- [x] **P1-3**：在 `TodoEdit::adopt_type` 校验 `MAX_TODO_TEXT_CHARS (500)` 上限（超限拒绝采纳并提示），避免提交写库失败致内存/DB 失步，并补测。
- [x] **P1-4**：`Effect::DeleteWorkspaceHistory` 删除工作区后同步刷新 `saved_prompt_bindings`（并在最后一个打开工作区时重载树），消除永久幽灵绑定，并补测。
- [x] **P1-5**：`open_prompt_item_page` / `open_prompt_temp_page` 增加同页短路保护保留撤销栈与光标，并统一关闭 Recent 抽屉、命令面板与旧选区，并补测。
- [x] **P1-6**：`src/event/input.rs` 在 `prompt_recent_visible` 拦截中放行底部 Todo 栏选区的 `Routed::Copy`，并补测。
- [x] **P1-7**：修复 `TodoBarSelection::selection_text` 从行尾留白起拖跨硬换行产生前导/尾随 `\n` 与纯 `"\n"` 幽灵选区，并补测。
- [x] **P1-8**：修复 `cell_slice` 对零宽组合字符/变体选择符归列错误，确保组合字符跟随前一个基字符，并补测。
- [x] **P1-9**：为 `handle_mouse_drag` 的 `prompt_todo_selection` 分支补齐 `overlay.is_none()` 与有效绑定守卫，并在 `handle_mouse_down_right` 收束进行中拖选与滚动条拖拽，并补测。

### P2 整改（全部必修）
- [x] **P2-1**：鼠标点击/拖选 Todo 编辑框光标时补调 `state.todo.sync_type_panel()`，并补测。
- [x] **P2-2**：`assets/web.js` `segmentTarget` 与 `assets/settings.js` `syncSideGroupState` 过滤隐藏子 tab，修复 Glass 主题折叠 `Right Panel` 时 `.seg-pill` 消失。
- [x] **P2-3**：`assets/settings_todo_types.js` 改为切换 `Todo` 子 tab 懒加载 + 在途请求去重 + 加载失败内联展示错误。
- [x] **P2-4**：统一 Todo 列表、行内编辑与 Prompt 底部 Todo 栏的长 `<type>:` 跨软折行连续着色，并禁止底部 Todo 栏对记录内 `\n` 次行误匹配前缀，并补测。
- [x] **P2-5**：`delete_prompt_folder` 立即驱逐内存绑定快照，`Effect::DeleteFolder` 在无打开目标工作区时回退刷新全库快照，并补测。
- [x] **P2-6**：`Database::list_all_prompt_todo_bindings` 加载时一次性 canonical 化 `workspace_path`，并补测。
- [x] **P2-7**：`todo/item.rs` 幽灵行成为聚合组状态锚点时通过 `group_bound` 继承琥珀色 `[ ]`，并补测。
- [x] **P2-8**：`show_prompt_pages`、`apply_todo_list`、`delete_prompt_folder` 补清 `prompt_todo_selection` / `prompt_todo_scroll_drag`，点击 Todo 分割线/占位行调用 `update::clear_selection`，并补测。

### P3 整改（全部必修）
- [x] **P3-1**：`@Types` 候选行在窄面板下保留类型名最小宽度，空间不足时优先隐藏 `[built-in]`/`[custom]` 标签，并补测。
- [x] **P3-2**：`todo/item.rs` 绑定方括号渲染改为按字符拆分，消除字节下标切片脆弱性。
- [x] **P3-3**：`row_view` 仅对状态锚点行判定绑定，`is_todo_record_bound` 改为早退判定避免热路径分配 `Vec`。
- [x] **P3-4**：在 `open_target` 入口与 `close_workspace` 中清理/同步 `pending_todo_prompt_open`。
- [x] **P3-5**：统一 `PROMPT_TODO_JUMP_TOOLTIP` 为小写 `"jump to todo"`，修正方向注释，`divider_buttons` 独立计算 `[↗]` 宽度，并同步测试。
- [x] **P3-6**：`wheel.rs` 对落在底部 Todo 栏/Recent 抽屉上的横向滚轮提前返回，防止误清选区，并补测。
- [x] **P3-7**：新增 `DragScrollSurface::PromptTodoSelection` 接入边缘自动滚动，实现与 `lx` 消息列表拖拽自动滚动对齐，并补测。
- [x] **P3-8**：将 `src/event/tests/prompt_todo.rs`（1485 行）按场景聚类拆分为 `src/event/tests/prompt_todo/{mod.rs, buttons.rs, selection.rs, multi_click.rs, chooser.rs}`。
- [x] **P3-9**：同步 `docs/standards/html-assets.md` 与 `settings.css` / `update/todo.rs` / `inventory.rs` / `db/todo/query.rs` 过期注释。

---

## 3. 最终验证与交付门禁

- [x] `cargo fmt --check` 通过
- [x] `cargo clippy --all-targets -- -D warnings` 零警告
- [x] 受影响模块单元测试（630 passed）与 `tests/web_assets.rs`（8 passed）全部通过
- [x] 全部生产文件 ≤ 993 行（上限 1000）、测试文件 ≤ 1189 行（上限 1500）、生产代码零 `unwrap()`/`expect()`
- [x] `review.md`、`design.md`、`task.md` 状态同步更新并独立提交
- [x] 用户确认后已合并至 `dev`（merge commit `f821fc2b`，2026-11-22）
- [x] `.worktrees/todo-panel-enhancements` 工作树、`feat/todo-panel-enhancements` 分支与隔离开发库已清理

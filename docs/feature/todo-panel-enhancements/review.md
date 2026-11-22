# 右侧 Todo 面板增强、Web 设置重组与 Prompt 底部 Todo 栏交互对齐（`feat/todo-panel-enhancements`）代码审查报告

> 审查范围：`.worktrees/todo-panel-enhancements` 分支相对 `dev`（`042a27ae..c88c2e4e`，12 commits，107 files）的全部代码与静态资源变更；含 3 个整改提交（`719a22ca`、`ff0448c2`、`80d62e43`）与文档提交 `5a384fde`。
> 合并状态：**已合入 `dev`（merge commit `f821fc2b`，2026-11-22），工作树与分支已移除**。
> 审查日期：2026-11-22
> 审查方式：三路并行深度只读代码审查（Domain 1：Todo `@Types`/Web Settings/排序；Domain 2：绑定索引/右键菜单/快捷键与延迟聚合组；Domain 3：Prompt 底部 Todo 栏/多击选区复制/体积与规范）+ 主线去重与交叉复核。
> 处置状态：**全部 26 项（P1 × 9、P2 × 8、P3 × 9）已修复并通过回归验证**（`cargo fmt --check` 通过、`cargo clippy --all-targets -- -D warnings` 0 警告、受影响模块 630 条 lib 单测 + 8 条 `web_assets` 集成测试全过、生产代码零 `unwrap()`/`expect()`、生产文件 ≤ 993 行、拆分后 `prompt_todo` 单测文件 ≤ 399 行）
> 严重级别定义：
> - **P0**：崩溃/Panic、数据损坏/丢数据或阻断主流程；
> - **P1**：核心功能失效、渲染/复制错位、内存与 DB 失步、浮层穿透或跨容器交互越界；
> - **P2**：边界场景功能缺陷、状态清理遗漏、跨软折行/路径规范化/主题状态不一致；
> - **P3**：窄屏体验、热路径分配、边缘自动滚动补齐、测试文件拆分与规范/注释漂移。

---

## 一、审查总览

- **无 P0 阻断缺陷**：无新增 Schema 迁移风险、无生产代码 `unwrap()`/`expect()`、无 `println!`/`eprintln!`、无中文界面文案泄漏、无 `innerHTML` XSS 面、所有生产文件均 ≤ 1000 行。
- 去重合并后共定位 **26 项可执行问题**（**P0 × 0**、**P1 × 9**、**P2 × 8**、**P3 × 9**），按 `P0 → P3` 排序如下：

| 编号 | 优先级 | 涉及位置 | 关键点 | 状态 |
| :--- | :--- | :--- | :--- | :--- |
| **P1-1** | P1 | `src/ui/right_panel/todo/item.rs:666-676` | 行内编辑首行同时含 `<type>:` 前缀与选区时 `cur_x` 重复累加 `head_width` 导致选区右移错位 | 已修复 |
| **P1-2** | P1 | `src/event/overlay.rs:789-796` | `@Types` 面板打开时右键穿透到底层 Todo 列表，误提交在途编辑并弹右键菜单 | 已修复 |
| **P1-3** | P1 | `src/app/state/todo.rs:114-132` | `TodoEdit::adopt_type` 绕过 `MAX_TODO_TEXT_CHARS (500)` 上限，提交后写库失败致内存与 DB 失步 | 已修复 |
| **P1-4** | P1 | `src/db/service/workspace.rs:225-237` | `Effect::DeleteWorkspaceHistory` 级联删 Prompt 后未刷新 `saved_prompt_bindings`，产生永久幽灵绑定 | 已修复 |
| **P1-5** | P1 | `src/app/update/prompt/items.rs:89-155,193-242` | `Open prompt` 对已打开同页重载缓冲清空撤销栈与光标，且未关闭 Recent 抽屉、命令面板与旧选区 | 已修复 |
| **P1-6** | P1 | `src/event/input.rs:141-148` | `recent` 抽屉与底部 Todo 栏同屏可见时，`prompt_recent_visible` 拦截导致底部 Todo 栏 `Ctrl/Cmd+C` 失效 | 已修复 |
| **P1-7** | P1 | `src/app/prompt/todo_selection.rs:267-290` | 底部 Todo 栏从行尾留白起拖跨硬换行时，`selection_text` 产生前导/尾随 `\n` 或不可见的纯 `"\n"` 幽灵选区 | 已修复 |
| **P1-8** | P1 | `src/app/prompt/todo_selection.rs:311-322` | `cell_slice` 对零宽组合字符/Emoji 变体选择符归列错误，复制丢组合符并污染相邻字符 | 已修复 |
| **P1-9** | P1 | `src/event/mouse/drag.rs:53-76`<br>`src/event/mouse/press.rs:927-949` | Todo 栏拖选期间浮层打开或右键时缺 `overlay.is_none()` / 有效绑定守卫及拖拽终止，事件穿透浮层 | 已修复 |
| **P2-1** | P2 | `src/event/mouse/press.rs:482-499`<br>`src/event/mouse/drag.rs:524-533` | 鼠标点击或拖选 Todo 编辑框光标时未调用 `sync_type_panel()`，`dismissed`/`query`/`active` 失真 | 已修复 |
| **P2-2** | P2 | `assets/web.js:384-408`<br>`assets/settings.js:36-51` | Glass 主题下折叠 `Right Panel` 时焦点仍在隐藏子 Tab 上导致 `.seg-pill` 消失 | 已修复 |
| **P2-3** | P2 | `assets/settings.js:905`<br>`assets/settings_todo_types.js:104-161` | `Todo Types` 在 `General` 首屏提前拉取（直达 `?tab=todo` 并发两次），加载失败页面空白且无内联错误 | 已修复 |
| **P2-4** | P2 | `src/ui/right_panel/todo/item.rs:514,642`<br>`src/app/prompt/geometry.rs:145-164`<br>`src/ui/right_panel/prompt/todo_bar.rs:195-199` | 长 `<type>:` 前缀跨软折行边界着色断裂；底部 Todo 栏窄宽丢前缀色且对 `\n` 次行误再匹配 | 已修复 |
| **P2-5** | P2 | `src/app/update/prompt/items.rs:377-431`<br>`src/db/service.rs:395-398` | `Effect::DeleteFolder` 缺内存即时驱逐与无打开目标回退刷新，特定路径残留子条目陈旧绑定 | 已修复 |
| **P2-6** | P2 | `src/db/prompt_todo.rs:217-255` | `list_all_prompt_todo_bindings` 返回未 canonical 化的原始 `workspace.path`，旧库/符号链接工作区匹配失败 | 已修复 |
| **P2-7** | P2 | `src/ui/right_panel/todo/item.rs:325-346` | 已绑定偶数聚合组中部插入幽灵行成为状态锚点时，`bound: false` 导致琥珀色 `[ ]` 闪烁消失 | 已修复 |
| **P2-8** | P2 | `src/app/update/prompt/pages_view.rs:25-57`<br>`src/app/update/todo.rs:380-390`<br>`src/app/update/prompt/items.rs:416-426`<br>`src/event/mouse/press.rs:597-606` | `show_prompt_pages`、`apply_todo_list`、`delete_prompt_folder` 漏清 `prompt_todo_selection`，点击 Todo 分割线漏清他处选区 | 已修复 |
| **P3-1** | P3 | `src/ui/right_panel/todo/type_panel.rs:219-247` | 窄面板（`list.width == 17/18`）下 `@Types` 候选行未为类型名保留最小宽度，仅显示 `● [built-in]` | 已修复 |
| **P3-2** | P3 | `src/ui/right_panel/todo/item.rs:425-445` | 绑定方括号渲染使用硬编码字节下标切片 `[..1]`/`[1..2]`/`[2..]`，对未来多字节状态符号脆弱 | 已修复 |
| **P3-3** | P3 | `src/ui/right_panel/todo/item.rs:376`<br>`src/app/state/todo/prompt_binding.rs:199-202` | 渲染热路径对非锚点行无条件构造完整绑定候选 `Vec` | 已修复 |
| **P3-4** | P3 | `src/app/update/todo/prompt.rs:27-80`<br>`src/app/update/workspace.rs:496-600` | `pending_todo_prompt_open` 未在 `open_target` 入口与 `close_workspace` 中清理或同步索引 | 已修复 |
| **P3-5** | P3 | `src/ui/text/workspace.rs:571-573`<br>`src/ui/right_panel/prompt/todo_bar.rs:52,63` | `[↗]` Tooltip `"Jump to todo"` 大写与全应用不一致、注释方向写反、宽度复用折叠钮常量 | 已修复 |
| **P3-6** | P3 | `src/event/mouse/wheel.rs:581-616` | 悬停底部 Todo 栏/Recent 抽屉时横向滚轮绕过早退并误清选区 | 已修复 |
| **P3-7** | P3 | `src/event/mouse/drag.rs:53-76`<br>`src/event/mouse/autoscroll.rs:21-83` | 底部 Todo 栏拖拽越过视口上下边缘缺少自动滚动（未与 `lx` 消息列表完全 1:1 对齐） | 已修复 |
| **P3-8** | P3 | `src/event/tests/prompt_todo.rs`（1485 行） | 测试文件紧逼 1500 行上限且混合 5 类场景，需按场景拆分子模块 | 已修复 |
| **P3-9** | P3 | `docs/standards/html-assets.md:24-25`<br>`assets/settings.css:234`<br>`src/app/update/todo.rs` / `src/event/inventory.rs` / `src/db/todo/query.rs` | 规范文档与多处代码注释仍滞留旧 `General` 位置、`-` 触发符及旧排序口径 | 已修复 |

---

## 二、逐项详细分析（关键点、错误原因与修复方案）

### P0（阻断级）

无。

---

### P1（高优先级）

#### [P1-1] 行内编辑首行同时含 `<type>:` 前缀与选区时，`cur_x` 重复累加 `head_width` 导致选区右移错位
- **状态**：已修复
- **涉及位置**：`src/ui/right_panel/todo/item.rs:666-676`（`render_edit_item`）
- **关键点**：编辑态首行同时包含 `<type>:` 前缀与后续文本选区（或跨前缀选区）时，后续文本和选区整体右移 `head_width` 列并留下空白裂口，行尾被提前截断。
- **错误原因**：在拆分绘制 `head` 与 `rest` 的分支中，第 669 行先执行了 `cur_x = cur_x.saturating_add(head_width)` 来定位 `rest`，但退出 `if/else` 后第 674-676 行又将完整 `content`（`head + rest`）的显示宽度 `span_width` 再次累加到 `cur_x`，导致 `head_width` 被重复计算两次。
- **修复方案**：移除第 669 行对 `cur_x` 的原地自增，绘制 `rest` 时直接传入 `cur_x.saturating_add(head_width)`；在 `src/ui/right_panel/todo/tests/type_prefix.rs` 补测前缀后选区与跨前缀选区的精确列坐标与 `REVERSED` 样式。

#### [P1-2] `@Types` 面板打开时右键点击穿透到底层 Todo 列表，误提交在途编辑并弹右键菜单
- **状态**：已修复
- **涉及位置**：`src/event/overlay.rs:789-796`（`open_right_click_menu`）
- **关键点**：左键、悬停与滚轮均拦截了 `todo_type_panel_rect`，唯独右键事件遗漏了该守卫。
- **错误原因**：`open_right_click_menu` 直接检查 `effective_list_rect` 并调用 `update::right_click_todo_list`，后者立即执行 `commit_todo_edit`，把未输入完的 `@bu` 直接提交入库并弹出被面板遮挡条目的右键菜单。
- **修复方案**：在 `open_right_click_menu` 进入 Todo 列表右键逻辑前，判断 `todo_type_panel_rect(view.right_panel, state).is_some_and(|r| r.contains(...))` 并直接 `return false`；在 `src/event/mouse/tests/type_panel.rs` 补测。

#### [P1-3] `TodoEdit::adopt_type` 绕过 `MAX_TODO_TEXT_CHARS (500)` 上限，导致提交后写库失败、内存与 DB 失步
- **状态**：已修复
- **涉及位置**：`src/app/state/todo.rs:114-132`（`TodoEdit::adopt_type`）、`src/app/update/todo/key.rs`、`src/db/todo.rs:753`（`normalize_text`）
- **关键点**：键盘输入与粘贴均受 `MAX_TODO_TEXT_CHARS = 500` 保护，但采纳类型前缀未做长度上限校验。
- **错误原因**：若 499 字符条目在行首输入 `@`（500 字符）后采纳 `refactor`（替换为 `"refactor: "`，总长 509 字符），`adopt_type` 直接写入编辑缓冲；提交后内存条目保留 509 字符，而 DB `normalize_text` 返回 `DbError::MessageTooLarge` 拒写并弹保存失败提示，导致内存与 DB 失步。
- **修复方案**：在 `TodoEdit::adopt_type` 计算替换后总字符数，超过 `MAX_TODO_TEXT_CHARS` 时拒绝替换返回 `false`（并在键盘/鼠标采纳路径返回 `TOAST_TODO_TOO_LONG` 反馈或安全中止）；在 `src/app/update/todo/tests/type_panel.rs` 补测边界长度。

#### [P1-4] `Effect::DeleteWorkspaceHistory` 级联删除 Prompt 后未同步刷新 `saved_prompt_bindings`，产生永久幽灵绑定
- **状态**：已修复
- **涉及位置**：`src/db/service/workspace.rs:225-237`（`Effect::DeleteWorkspaceHistory`）、`src/db/workspace.rs:510-517`
- **关键点**：`db.delete_workspace(&path)` 通过外键级联删除该工作区及 canonical 等价路径下全部 Prompt 与 Page，但 `state.todo.saved_prompt_bindings` 未更新。
- **错误原因**：删除历史成功后仅刷新了工作区历史缓存与布局缓存，未调用 `db.list_all_prompt_todo_bindings()` 同步回 `state.todo`；已关闭工作区不会再触发 `apply_prompt_tree`，导致原绑定了 Global/其他工作区 Todo 的记录在本会话永久显示琥珀色 `[ ]` 且 `Open prompt` 误报工作区未打开。
- **修复方案**：删除成功后刷新 `state.todo.replace_saved_prompt_bindings(db.list_all_prompt_todo_bindings())`，并在目标工作区仍处于打开态时补调 `self.reload_tree(state, &path)`；在 `src/db/service/tests/prompt_todo.rs` 补测。

#### [P1-5] `Open prompt` 对已打开同页重载缓冲清空撤销栈与光标，且未关闭 Recent 抽屉、命令面板与旧选区
- **状态**：已修复
- **涉及位置**：`src/app/update/prompt/items.rs:89-155, 193-242`（`open_prompt_item_page`、`open_prompt_temp_page`）
- **关键点**：对比既有 `recent.rs:115-201`（`open_prompt_page`），从 Todo 右键触发 `Open prompt` 漏掉了同页短路保护与瞬态清理。
- **错误原因**：
  1. 未检查目标是否已是当前 `editing + active_page`，直接 `load_editor_target` → `state.prompt.set_text(&content)`，覆盖清空编辑撤销栈并重置光标/滚动；
  2. 未调用 `recent::close_prompt_recent(state)`、`state.prompt.clear_panel()` 与 `clear_selection(state)`，若目标工作区此前展开了 Recent 抽屉，打开后会持续拦截键盘输入与粘贴。
- **修复方案**：在 `open_prompt_item_page` 与 `open_prompt_temp_page` 增加同页短路分支，并在同页与切页两条路径统一关闭 Recent 抽屉、清空命令面板与旧选区；在 `src/app/update/todo/tests/prompt.rs` 补测撤销栈保留与 Recent 关闭。

#### [P1-6] `recent` 抽屉与底部 Todo 栏同屏可见时，底部 Todo 栏选区无法通过 `Ctrl/Cmd+C` 复制
- **状态**：已修复
- **涉及位置**：`src/event/input.rs:141-148, 232-239`（`handle_key_event`、`Routed::Copy`）
- **关键点**：`prompt_body_split_with_todo` 允许 `recent` 抽屉与底部 Todo 栏同屏展示，且用户在 Todo 栏可正常拖选高亮与 `Esc` 清除，但按 `Ctrl/Cmd+C` 无任何反应。
- **错误原因**：`src/event/input.rs:141-148` 在进入 `match routed` 前检测到 `prompt_recent_visible(state, view)` 即直接吞掉 `Routed::Copy` 返回，截断了下方 `prompt_todo_copy_text` 分支。
- **修复方案**：在 `prompt_recent_visible` 拦截分支中，若 `routed == Routed::Copy` 且 `prompt_todo_copy_text(view.right_panel, state)` 返回 `Some(text)`，立即执行 `copy_with_toast(state, &text, Some(state.prompt.id()))` 并置 `*dirty = true` 后返回；无 Todo 选区时继续吞掉 `Routed::Copy`；在 `src/event/tests/prompt_todo/` 补测。

#### [P1-7] 底部 Todo 栏从行尾留白起拖并跨硬换行时，`selection_text` 产生前导/尾随 `\n` 或纯 `"\n"` 幽灵选区
- **状态**：已修复
- **涉及位置**：`src/app/prompt/todo_selection.rs:267-290`（`selection_text`）、`src/event/mouse/drag.rs:694-698`
- **关键点**：从 row 0 右侧留白起拖到 row 1 时，界面上 row 0 零字符高亮，但复制出带前导 `\n` 的文本；若拖到空行甚至返回 `Some("\n")` 导致松开后保留零高亮幽灵选区。
- **错误原因**：`text_pos` 将行尾留白吸附到 `text.width()`，使首行 `cell_slice` 为 `""`，但 `selection_text` 仍将 `previous = Some(0)`，进入下一硬换行时无条件拼入 `'\n'`；尾随空行同样多出孤立 `'\n'`。
- **修复方案**：在 `selection_text` 中延迟记账换行——在写入首个非空切片前跳过空行不推进 `previous`，之后遇到硬换行先累计待补换行数，仅当后续出现非空切片时再补入对应数量的 `'\n'`（保留中间真实空行如 `"a\n\nb"`，消除前导/尾随孤立 `\n`）；在 `src/app/prompt/todo_selection/tests.rs` 补测。

#### [P1-8] `cell_slice` 对零宽组合字符 / Emoji 变体选择符归列错误，导致复制丢字符并污染相邻字符
- **状态**：已修复
- **涉及位置**：`src/app/prompt/todo_selection.rs:311-322`（`cell_slice`）
- **关键点**：NFD 组合音标（如 `cafe\u{0301}`）与变体选择符（如 `⚠\u{FE0F}`）宽度为 0，语义上隶属于前一个基字符所在列，而非下一列。
- **错误原因**：`cell_slice` 在处理基字符后已将列游标 `x` 推进至 `x + width`，随后的零宽字符按推进后的 `x` 判定范围，导致选中基字符时丢失紧随零宽字符，选中后续空格时反而混入前一字符的零宽符。
- **修复方案**：在 `cell_slice` 中维护 `prev_included: bool`；遇到 `width == 0` 字符时按 `prev_included` 决定是否输出而不推进 `x`；在 `src/app/prompt/todo_selection/tests.rs` 补测 NFD 与 `U+FE0F` 的双击/三击/单选空格用例。

#### [P1-9] Todo 栏拖选期间浮层打开或触发右键时，`handle_mouse_drag` 缺守卫导致拖拽穿透浮层
- **状态**：已修复
- **涉及位置**：`src/event/mouse/drag.rs:53-76`（`handle_mouse_drag`）、`src/event/mouse/press.rs:927-949`（`handle_mouse_down_right`）
- **关键点**：`drag.rs:53` 位于 `handle_overlay_scroll_drag` 之前，却缺少 `state.overlay.is_none()` 与有效绑定校验；右键取消拖拽清单也漏掉了 `prompt_todo_selection` 与 `prompt_todo_scroll_drag`。
- **错误原因**：拖选中途弹出浮层或触发右键菜单后，后续 `Drag` 事件仍命中 `drag.rs:53` 改写底层 Todo 栏选区并劫持浮层滚动条拖拽；若拖选中途绑定切换，未校验 `active_prompt_todo_selection` 也会把新布局坐标写入旧选区。
- **修复方案**：在 `drag.rs:53` 检查 `state.overlay.is_some()` 或 `active_prompt_todo_selection(state).is_none()` 时清理失联拖拽并交回后续浮层流程；在 `press.rs:927-949` 同步收束进行中的 `prompt_todo_selection`（有范围则 `finish()`、空范围置 `None`）与 `prompt_todo_scroll_drag`；在 `src/event/tests/prompt_todo/` 补测。

---

### P2（中优先级）

#### [P2-1] 鼠标点击或拖选 Todo 编辑框光标时未同步 `@Types` 面板，`dismissed` / `query` / `active` 状态失真
- **状态**：已修复
- **涉及位置**：`src/event/mouse/press.rs:482-499`、`src/event/mouse/drag.rs:524-533`
- **关键点**：键盘移光标与粘贴均调用 `state.todo.sync_type_panel()`，鼠标点击/拖选移光标遗漏调用。
- **错误原因**：对 `"@bu rest"` 按 `Esc` 抑制面板后，用鼠标点击 `"rest"` 再点回 `"@bu"`，`dismissed` 未重置导致面板无法重开；在首 token 内鼠标移光标也不更新 `query`/`active`/`scroll`。
- **修复方案**：在 `press.rs:498` 与 `drag.rs:531` 后补调 `state.todo.sync_type_panel()`；在 `src/event/mouse/tests/type_panel.rs` 补测。

#### [P2-2] Glass 主题下折叠 `Right Panel` 时，若子 Tab 曾持焦点，`segmentTarget` 命中隐藏元素导致 `.seg-pill` 消失
- **状态**：已修复
- **涉及位置**：`assets/web.js:384-408`（`segmentTarget`）、`assets/settings.js:36-51`（`syncSideGroupState`）
- **关键点**：折叠分组给子容器加 `[hidden]`（`display: none`）但子按钮仍 `isConnected === true`。
- **错误原因**：`preview.focus` 停留在已隐藏的子按钮上时，`segmentTarget` 仍返回该隐藏节点，`syncSegmentPill` 测得 `rect.width === 0` 并将胶囊 `opacity` 置为 `'0'`。
- **修复方案**：在 `assets/web.js` 的 `segmentTarget` 过滤隐藏元素（`!el.closest('[hidden]') && el.getBoundingClientRect().width > 0`），并在 `syncSideGroupState` 折叠隐藏子项且焦点在其内部时主动清理或转移焦点并重算胶囊；在 `tests/web_assets.rs` 补契约断言。

#### [P2-3] Web Settings `Todo Types` 在 `General` 首屏提前拉取且加载失败时页面空白、点击 `Add` 静默无反馈
- **状态**：已修复
- **涉及位置**：`assets/settings.js:905`（`initSettingsView`）、`assets/settings_todo_types.js:104-161`
- **关键点**：`Todo Types` 移入 `Right Panel -> Todo` 后仍保留了原 `General` 首屏直拉行为。
- **错误原因**：`initSettingsView` 同步调 `initTodoTypes()` 发 `GET /api/todo/types`，直达 `#/settings?tab=todo` 时 `showTab('todo')` 立即二次并发拉取；`loadTodoTypes()` `catch` 分支未调 `todoTypeShowError`，导致错误页空白且 `Add` 静默早退。
- **修复方案**：`initTodoTypes()` 仅做一次性 DOM 事件绑定，数据改由 `showTab('todo')` 懒加载并增加在途 Promise 去重，`catch` 中调用 `todoTypeShowError(error.message)`；在 `tests/web_assets.rs` 补断言。

#### [P2-4] 长 `<type>:` 前缀跨软折行边界着色断裂；底部 Todo 栏窄宽丢前缀色且对 `\n` 次行误再匹配
- **状态**：已修复
- **涉及位置**：`src/ui/right_panel/todo/item.rs:514, 642`、`src/app/prompt/geometry.rs:145-164`、`src/ui/right_panel/prompt/todo_bar.rs:195-199`
- **关键点**：自定义类型最长 24 字符（`<type>:` 25 列），在窄右栏中可能跨行折断；底部 Todo 栏又在每个 `hard_break` 视觉行上重复调用 `match_prefix`。
- **错误原因**：
  1. `todo/item.rs` 仅在 `offset == 0` 着色，折到第 2 行的前缀尾段掉回正文色，且编辑态 `scroll_row > 0` 时表现不一致；
  2. `todo_bar.rs` 对软折后的单行文本匹配前缀，首行不含 `:` 时整段失色，而多行 `\n` 记录的第 2 逻辑行又会被误染前缀色。
- **修复方案**：
  - `todo/item.rs` 列表与编辑态均按从条目首字符累计的剩余前缀字符数跨折行连续着色；
  - `BoundTodoRow::Item` 改为记录源条目匹配到的前缀覆盖范围（`prefix_chars` 或在源文本一次匹配并向后续软折行传递剩余字符数，仅针对条目首逻辑段而非 `\n` 次行），`todo_bar::render` 据此连续着色；补齐 Todo 与 Todo 栏窄宽折行及多行 `\n` 测试。

#### [P2-5] `Effect::DeleteFolder` 缺少内存即时驱逐与无打开目标回退刷新，特定路径残留子条目陈旧绑定
- **状态**：已修复
- **涉及位置**：`src/app/update/prompt/items.rs:377-431`、`src/db/service.rs:395-398`
- **关键点**：对比 `DeletePrompt` 与 `DeletePage`，`DeleteFolder` 完全依赖 `reload_tree` 成功写回，在工作区已关闭/无 DB/读库异常时失效。
- **错误原因**：`delete_prompt_folder` 未先按 `removed_with_folder` 驱逐 `saved_prompt_bindings`；`Effect::DeleteFolder` 在 `reload_tree` 返回无打开目标工作区时也未刷新全库绑定快照。
- **修复方案**：在 `delete_prompt_folder` 删除内存树前逐一调用 `state.todo.remove_saved_prompt(id)`；在 `Effect::DeleteFolder` 中当 `reload_tree` 无打开目标时回退调用 `db.list_all_prompt_todo_bindings()` 同步快照；在 `src/db/service/tests/prompt_todo.rs` 补测。

#### [P2-6] `list_all_prompt_todo_bindings` 返回未 canonical 化的原始 `workspace.path`，导致旧库/符号链接工作区匹配失败
- **状态**：已修复
- **涉及位置**：`src/db/prompt_todo.rs:217-255`
- **关键点**：`workspace.path` 列可存非规范化历史路径，而内存 `workspace.repo_key()` 已 canonical 化。
- **错误原因**：`list_all_prompt_todo_bindings` 直接 `PathBuf::from(workspace_path)`，导致 `open_workspace_for` 找不到已打开工作区、`replace_saved_prompt_bindings_for_workspace` 无法替换旧快照。
- **修复方案**：加载时一次性执行 `let raw = PathBuf::from(workspace_path); let workspace_path = std::fs::canonicalize(&raw).unwrap_or(raw);`；在 `src/db/prompt_todo/tests.rs` 补测非规范路径。

#### [P2-7] 已绑定偶数成员聚合组中部插入幽灵行落为状态锚点时，琥珀色 `[ ]` 闪烁消失
- **状态**：已修复
- **涉及位置**：`src/ui/right_panel/todo/item.rs:325-346`（`row_view`）
- **关键点**：2 条已绑定组在首项按 `Ctrl+Enter` 时幽灵行成为新状态锚点，但幽灵行 `RowView.bound` 硬编码为 `false`。
- **错误原因**：`row_view` 幽灵行分支计算了 `group_priority` 却漏算 `group_bound`，导致编辑期间状态框琥珀色褪色。
- **修复方案**：新增 `group_bound(state, display, ghost, total)` 复用 `group_range` 遍历同组真实成员判定绑定态，仅在 `role.is_status_anchor()` 时求值；在 `src/ui/right_panel/todo/tests/binding.rs` 补测。

#### [P2-8] 多处状态变更路径遗漏清理 `prompt_todo_selection` / `prompt_todo_scroll_drag`
- **状态**：已修复
- **涉及位置**：`src/app/update/prompt/pages_view.rs:25-57`、`src/app/update/todo.rs:380-390`、`src/app/update/prompt/items.rs:416-426`、`src/event/mouse/press.rs:597-606`
- **关键点**：`active_prompt_todo_selection` 仅比对绑定身份而不校验正文变更，遗漏清理会导致双选区或旧行列坐标错位。
- **错误原因**：`show_prompt_pages`、`apply_todo_list` 与 `delete_prompt_folder`（`editing_removed`）未清 `prompt_todo_selection` / `prompt_todo_scroll_drag`；`press.rs:597-606` 点击 Todo 分割线/占位行只清 `prompt_todo_selection` 而未调用 `clear_selection(state)`。
- **修复方案**：补齐上述 3 处清理并将 `press.rs:604` 改为 `update::clear_selection(state)`；补齐对应单元测试。

---

### P3（低优先级）

#### [P3-1] 窄面板下 `@Types` 候选行未为类型名保留最小宽度，仅显示 `● [built-in]`
- **状态**：已修复
- **涉及位置**：`src/ui/right_panel/todo/type_panel.rs:219-247`
- **关键点**：`list.width == 17`（或含滚动条 `18`）时 `name_limit == 0`，所有内置候选全部渲染为相同标签。
- **错误原因**：`show_tag` 仅判 `tag_x > name_x`，未预留名称最小可读列宽。
- **修复方案**：设置 `const MIN_NAME_WIDTH: u16 = 4`，仅当 `tag_x >= name_x.saturating_add(MIN_NAME_WIDTH + 1)` 时才绘制右侧标签；在 `src/ui/right_panel/todo/tests/type_panel.rs` 补测。

#### [P3-2] 绑定方括号渲染使用硬编码字节下标切片（`[..1]`/`[1..2]`/`[2..]`）
- **状态**：已修复
- **涉及位置**：`src/ui/right_panel/todo/item.rs:425-445`
- **关键点**：若状态符号改为多字节 Unicode 字符会触发 UTF-8 字节切片 panic。
- **错误原因**：直接对 `&str` 按 ASCII 字节偏移切片。
- **修复方案**：改为 `label.chars()` 提取 `(open, mid, close)` 字符级绘制，非 3 字符安全回退整串。

#### [P3-3] 渲染热路径对非锚点行无条件构造绑定候选 `Vec`
- **状态**：已修复
- **涉及位置**：`src/ui/right_panel/todo/item.rs:376`、`src/app/state/todo/prompt_binding.rs:199-202`
- **关键点**：聚合组非锚点行从不渲染 `[ ]`，但每帧每行均分配候选向量。
- **错误原因**：`row_view` 未以 `item.role.is_status_anchor()` 短路，且 `is_todo_record_bound` 调用 `!self.bound_prompts_for_todo(record).is_empty()` 构造整份 `Vec`。
- **修复方案**：`row_view` 增加 `item.role.is_status_anchor() && ...` 短路；`is_todo_record_bound` 改为无分配早退检查。

#### [P3-4] `pending_todo_prompt_open` 未在 `open_target` 入口与 `close_workspace` 中清理/同步
- **状态**：已修复
- **涉及位置**：`src/app/update/todo/prompt.rs:27-80`、`src/app/update/workspace.rs:496-600`
- **关键点**：`PendingTodoPromptOpen` 持有工作区下标，在并发关闭工作区或重复调用 `open_target` 时可能指向错位工作区。
- **错误原因**：`open_target` 入口未先清空旧值，`close_workspace` 调整工作区索引时未处理 `pending_todo_prompt_open`。
- **修复方案**：`open_target` 入口先置 `state.pending_todo_prompt_open = None`；`close_workspace` 中同步清理（被关闭）或递减索引（前序工作区被关闭）。

#### [P3-5] `[↗]` Tooltip 大小写不一致、注释方向写反且宽度复用折叠钮常量
- **状态**：已修复
- **涉及位置**：`src/ui/text/workspace.rs:571-573`、`src/ui/right_panel/prompt/todo_bar.rs:52, 63`
- **关键点**：全应用 Tooltip 均采用全小写（如 `collapse todo`），仅此处为 `"Jump to todo"`；注释仍写“紧贴折叠钮右侧”；`jump` 按钮宽复用了 `AGENTS_COLLAPSE_LABEL`。
- **错误原因**：按钮互换后注释与文案风格未同步收口。
- **修复方案**：`PROMPT_TODO_JUMP_TOOLTIP` 统一为 `"jump to todo"`，修正注释为“位于折叠钮左侧”，`divider_buttons` 独立取 `PROMPT_TODO_JUMP_LABEL.width()`，同步更新测试断言。

#### [P3-6] 悬停底部 Todo 栏/Recent 抽屉时触发横向滚轮会穿透误清选区
- **状态**：已修复
- **涉及位置**：`src/event/mouse/wheel.rs:581-616`
- **关键点**：触控板横向滚动因 `vertical_wheel_direction == None` 绕过 Todo 栏早退，误执行下方 `clear_selection`。
- **错误原因**：`prompt_todo_contains` / `prompt_recent_contains` 早退被嵌套在 `if let Some(direction) = vertical_wheel_direction(...)` 内。
- **修复方案**：先命中 `prompt_todo_contains` / `prompt_recent_contains` 并统一 `return`（仅纵向滚轮时滚动），避免横向滚轮穿透清选区；补测。

#### [P3-7] 底部 Todo 栏拖拽越过视口上下边缘缺少边缘自动滚动
- **状态**：已修复
- **涉及位置**：`src/app/state/interaction.rs:70`、`src/event/mouse/drag.rs:53-76`、`src/event/mouse/autoscroll.rs:21-83`
- **关键点**：溢出聚合组仅支持拖选中滚轮滚动，不支持指针拖出上下边缘自动滚动延伸选区。
- **错误原因**：未接入现有 `DragScrollSurface` 自动滚动节拍器。
- **修复方案**：新增 `DragScrollSurface::PromptTodoSelection`（零新增 `AppState` 字段），复用 `autoscroll::arm_drag` / `tick_drag` 推进 `todo_scroll` 并通过 `prompt_todo_unit_range_clamped` + `drag_range` 延伸选区，在松开左键/右键/失焦时清理；补测。

#### [P3-8] `src/event/tests/prompt_todo.rs` 达 1485 行逼近 1500 行硬上限
- **状态**：已修复
- **涉及位置**：`src/event/tests/prompt_todo.rs`
- **关键点**：单测试文件混杂按钮/Tooltip、单字拖选、多击选词/选行、滚动条与 `/addTodo` 选择器 5 类场景，且余量仅 15 行。
- **错误原因**：多轮补充测试持续追加至单文件。
- **修复方案**：按场景聚类拆分为 `src/event/tests/prompt_todo/{mod.rs, buttons.rs, selection.rs, multi_click.rs, chooser.rs}`，共用夹具留存 `mod.rs`，单文件控制在 200–450 行。

#### [P3-9] 规范文档与多处代码注释漂移
- **状态**：已修复
- **涉及位置**：`docs/standards/html-assets.md:24-25`、`assets/settings.css:234`、`src/app/update/todo.rs:225,371,668,673,678,789`、`src/event/inventory.rs:114`、`src/db/todo/query.rs:53`
- **关键点**：注释仍描述 `General` 页放置 `Todo Types`、`-` 触发符及旧排序口径。
- **修复方案**：同步更正上述文档与代码注释，与当前实现保持 100% 一致。

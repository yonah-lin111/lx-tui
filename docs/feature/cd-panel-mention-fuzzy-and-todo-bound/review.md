# Code Review：`lx` `/cd` 二级面板、`@` 全路径模糊匹配与 `Prompt` `/addTodo` 绑定标记

> 审查范围：分支 `feat/cd-panel-mention-fuzzy-and-todo-bound` 相对 `dev`（`3e9c9ae6`）全部改动（40 files, +4134 / -158）
> 审查日期：2026-12-03
> 审查状态：**全部 P1 / P2（本分支项）/ P3 已修复并通过校验（仅 P2-8 为既有公共布局留档）**

---

## 总览

| 级别 | 数量 | 结论 |
| --- | --- | --- |
| **P0**（崩溃 / 越界 / 数据损坏 / 核心阻断） | 0 | 未发现 panic、`unwrap()`/`expect()`、越界切片或数据损坏风险 |
| **P1**（功能缺陷 / 状态失步 / 规格冲突） | 6 | 需全部立即修复 |
| **P2**（顺序缺陷 / 同步缺口 / 性能与测试补强） | 8（7 项本分支修复，1 项既有布局记为延期） | 7 项随本次修复，1 项既有布局问题留档 |
| **P3**（死代码 / 语义歧义） | 1 | 清理删除 |

---

## P0 — 无

- `src/app/markdown/fuzzy.rs`：UTF-16 长度与 `next_beginnings` 在变长大小写折叠（`İ` → `i\u{0307}`）及代理对（emoji）下索引一致，200 步回溯上限、`normalize` / `total_cmp` / `is_finite()` 防护完备。
- `src/ui/widgets/command_panel/items.rs`：`TreeRow` 状态方括号拆分基于 `chars()` 迭代 4 次，无字节切片或 `unwrap()`，非 3 字符/多字节 UTF-8 安全回退。
- 生产代码 diff 零 `unwrap()` / `expect()`，全部改动生产文件 ≤ 997 行，用户可见文案 100% 英文。

---

## P1 — 功能缺陷、状态失步与规格冲突

### [P1-1] `lx` `/cd` 面板打开时粘贴文本未刷新过滤，且粘贴已有目录被 `PastePanel` 劫持
- **关键点**：`src/event/input.rs:550-553`、`src/event/paste.rs:134-169`、`src/app/state/lx/panels.rs:644`
- **错误原因**：
  1. 主 `lx` 编辑器粘贴成功后未调用 `update::refresh_slash_panel(state, id)`（对比同文件 `btw_editing` 与 `cut_lx_selection` 均有调用）。当 `SlashPanel::Cd` 打开且输入为 `"/cd "` 时，粘贴新路径或关键词会改变 `lx.input` 却不更新 `CdPanel.query` 与 `filtered`，用户回车会误切第 0 项 `[Project]`（或提示 `Already in` 并清空粘贴草稿）；粘贴多行文本后 `CdPanel` 也不会关闭。
  2. 当粘贴的是磁盘已存在的目录路径时，`handle_lx_paste_for` 命中 `parse_path_text` 并调用 `lx.paste_open`，强行关闭 `SlashPanel::Cd` 并弹出 `PastePanel`，回车将 `/cd ` 改写为 `/cd @[refer-folder](...) `。
- **修复方案**：
  1. 在 `src/event/paste.rs::handle_lx_paste_for` 中，当活跃编辑器处于 `Some(SlashPanel::Cd(_))` 时跳过 `paste_open`，直接按字面量文本插入。
  2. 在 `src/event/input.rs:550-553` 主编辑器粘贴成功后调用 `update::refresh_slash_panel(state, id)`。
- **修复状态**：[x] 已修复

### [P1-2] `lx` `/cd` 面板打开期间按 `Shift+Enter` / `Ctrl+Enter` 插入换行且跳过面板刷新
- **关键点**：`src/app/update/pane.rs:378-382, 474, 721`
- **错误原因**：
  `SlashPanel::Cd(_)` 纳入了 `editable = true` 以允许 `←`/`→` 等行内编辑，导致 `LxInput::Newline`（`Ctrl+Enter`）与 `LxInput::EnterFolder`（`Shift+Enter`）穿透到 `target.newline()` 把 `/cd ...` 改成多行文本；而 `after_editor_edit` 显式跳过对 `Newline | EnterFolder` 的 `refresh_slash_panel`。由于 `/cd` 严格要求单行，`CdPanel` 会卡在多行输入上，后续按 `Enter` 无法提交目录切换甚至将 `/cd ...` 作为普通消息发出。
- **修复方案**：
  在 `src/app/update/pane.rs` 的 `if let Some(slash) = lx.slash.as_ref()` 分支中，对 `SlashPanel::Cd(_)` 拦截 `LxInput::Newline | LxInput::EnterFolder` 并直接返回（no-op）。
- **修复状态**：[x] 已修复

### [P1-3] `@` `scope_relative` 对 UTF-8 大小写变长目录静默丢弃直属子项
- **关键点**：`src/app/markdown.rs:437-442, 497-504`
- **错误原因**：
  `scope_relative` 先用 `path.to_lowercase()` 检查 `strip_prefix(scope)`，随后用**小写后的 `scope.len()`** 去字节切片**原大小写 `path`**（`path.get(scope.len()..)`）。当目录名包含大小写折叠会改变 UTF-8 字节长度的字符（如 `'İ'` 2→3 字节、`'K'` 3→1 字节）时，`scope.len()` 可能落在多字节字符内部使 `get` 返回 `None`，`.unwrap_or(path)` 退回含 `'/'` 的完整原路径，导致模式 A 的 `!rel.contains('/')` 误判为 `false` 而丢失所有直属子项。
- **修复方案**：
  取消对原字符串按小写长度切片的写法，改为直接基于前缀匹配后的剩余串判定“是否非空”及“是否不含 `'/'`”（ASCII 路径走零分配 `eq_ignore_ascii_case`，非 ASCII 走 `to_lowercase()` 后 `strip_prefix`）。
- **修复状态**：[x] 已修复

### [P1-4] `@` `@src/foo` 显示误导性 `scope` 标题，且真实空目录 `@empty_dir/` 回退全局模糊匹配
- **关键点**：`src/app/markdown.rs:425-465`
- **错误原因**：
  1. 在 `@src/zzz`（非尾 `/`）走模式 B 全仓库 `fuzzy::rank_paths` 时，只要根目录存在 `src/`，代码仍将 `scope` 设为 `Some("src")`。若命中 `packages/web/src/zzz.rs` 等 `src/` 外部路径，面板右上角标题显示 `src` 与实际候选范围矛盾。
  2. `exact_dir_exists` 仅判断“存在 `scope` 下后代”，未识别空目录自身（`entry.is_directory` 且路径等于去尾 `/` 的 `scope`），导致手敲 `@empty_dir/` 时回退全局模糊匹配而非进入该空目录的空态。
- **修复方案**：
  1. `exact_dir_exists` 同时识别“存在后代”或“存在同名目录项”，确保 `@empty_dir/` 进入模式 A（返回空列表 + `scope = Some("empty_dir")`）。
  2. 模式 B（全局全路径模糊匹配）仅在**全部返回结果均位于该 `scope` 前缀下**（且结果非空）时保留 `scope = Some(...)`，否则置 `None`，杜绝标题与候选范围不一致。
- **修复状态**：[x] 已修复

### [P1-5] `Prompt` 切工作区与顶栏切标签未收起 `/addTodo` 面板，导致陈旧 `bind_state` 快照与失焦残留
- **关键点**：`src/app/update/editor.rs:469-497`（`swap_display_prompt`）、`src/app/update/focus.rs:30-35`（`focus_panes`）
- **错误原因**：
  1. `swap_display_prompt` 换出工作区草稿时仅调用 `state.prompt.paste_cancel()` 而未调用 `state.prompt.clear_panel()`，使持有旧快照（含 `bind_state` 与 Todo 列表）的 `TodoChooser` 滞留在原工作区草稿中；在另一工作区修改绑定或删除 Todo 后切回，面板展示陈旧状态。
  2. `focus_panes`（顶部标签栏切标签/新建标签路径）未调用 `state.prompt.clear_panel()`（不同于 `focus_pane`/`focus_sidebar`/`focus_todo`），导致 Prompt 失焦后 `/addTodo` 面板仍滞留界面。
- **修复方案**：
  1. `src/app/update/editor.rs` 的 `swap_display_prompt` 将 `state.prompt.paste_cancel()` 替换为 `state.prompt.clear_panel()`。
  2. `src/app/update/focus.rs` 的 `focus_panes` 补充 `state.prompt.clear_panel()`。
- **修复状态**：[x] 已修复

### [P1-6] `design.md` / `task.md` 将 `@` 进入目录键位误记为 `→`，实际绑定为 `Shift+Enter`（`⇧↵`）
- **关键点**：`docs/feature/cd-panel-mention-fuzzy-and-todo-bound/design.md:19, 33, 578`、`task.md`
- **错误原因**：
  在 `Prompt` / `Docs` / `Lx` 三端中，`→` 绑定的是 `mention_switch_tab(1)`（切换 `Files`/`refDir` Tab），`mention_enter_folder()` 实际绑定在 `Shift+Enter`（`⇧↵`）。文档误记易误导后续维护。
- **修复方案**：
  同步修正 `design.md` 与 `task.md` 中的键位描述。
- **修复状态**：[x] 已修复

---

## P2 — 排序缺陷、多窗格同步、性能与测试覆盖

### [P2-1] `/cd` `visited_history_newest_first()` 将 `mention_cwd` 置于 `switches` 之前，导致多次 Agent 切换后倒序错乱
- **关键点**：`src/app/state/lx/cwd_switch.rs:251-278`
- **错误原因**：
  用户手动 `/cd /user-dir` 后，若 Agent 连续 2 次调用 `change_directory`（`/tool-1` → `/tool-2`，不改 `mention_cwd`），由于 `mention_cwd` 在 `switches.iter().rev()` 之前被压入，历史变成 `[/tool-2, /user-dir, /tool-1]` 而非按真实访问倒序的 `[/tool-2, /tool-1, /user-dir]`。
- **修复方案**：
  将 `self.mention_cwd` 移至 `switches.iter().rev()` 与 `draft_history.iter().rev()` 之后作为兜底，并补充 2+ 次 Tool 切换的回归单测。
- **修复状态**：[x] 已修复

### [P2-2] 同会话多窗格切换目录或 `/rewind` 未同步刷新另一窗格已打开的 `CdPanel`
- **关键点**：`src/app/update/chat/cwd_switch.rs:54-97, 114-165`、`src/app/update/chat/slash_cd.rs:148-171`
- **错误原因**：
  同会话另一窗格若正打开 `SlashPanel::Cd`，目录切换或 `/rewind` 后仅同步了 `cwd_switch` 字段但未重建该窗格的 `CdPanel` 快照；不仅 `is_current`（蓝 `❯`）过期，且当 Agent 从 `D1` 切到 `D2` 后在旧快照里点 `D1` 会因旧 `entry.is_current == true` 误判 `already_in_entry` 拒绝回切。
- **修复方案**：
  在 `slash_cd.rs` 新增 `refresh_open_cd_panel(state, pane)`，并在 `apply_session_cwd_switched` 与 `sync_session_cwd_after_rewind` 中对所有受影响窗格调用。
- **修复状态**：[x] 已修复

### [P2-3] `/cd` 面板超宽路径尾部截断，同父目录 worktree 无法区分
- **关键点**：`src/ui/main_content/lx/slash_cd.rs:26-34`、`src/ui/main_content/lx/slash.rs`
- **错误原因**：
  `CommandItem::Inline` 默认走 `text::truncate_to_width` 从尾部截断，较窄窗格下 `~/projects/repo/.worktrees/feat-a` 与 `.../feat-b` 会被截成相同前缀。
- **修复方案**：
  在 `src/ui/main_content/lx/slash.rs` 的 `panel_extras` 中为 `SlashPanel::Cd` 按可用宽度经 `text::ellipsize_middle` 预压缩展示路径，保留首尾目录名可辨识度。
- **修复状态**：[x] 已修复

### [P2-4] `@` 热路径每键产生万级 `to_lowercase()` 堆分配与全量排序
- **关键点**：`src/app/markdown.rs:425-442, 498`、`src/app/markdown/fuzzy.rs:67, 90-116`
- **错误原因**：
  1. `scope_relative` 对每条路径执行 `path.to_lowercase()` 分配 `String`，在 20k 文件仓库中每键分配 20k–40k 次。
  2. `fuzzy::rank_paths` 在 `!query_has_slash` 时循环内对每个命中调用 `to_lowercase()`，且全量排序后再截断前 100 项。
- **修复方案**：
  1. `scope_relative` 改为 ASCII 零分配路径，并合并模式 A 存在性判定与直属子项收集为单趟遍历。
  2. `rank_paths` 直接从 `scratch.target_lower`（剥离尾 `/`）按 `b'/' as u16` 切片做零分配文件名精确/前缀比较；当 `scored.len() > limit` 时用 `select_nth_unstable_by` 局部排序再对前 `limit` 项精排。
- **修复状态**：[x] 已修复

### [P2-5] `@` 边界细节与冗余比较清理
- **关键点**：`src/app/markdown.rs:483-486`、`src/app/markdown/fuzzy.rs:91`、`src/app/prompt/mention.rs:978-979`、`src/app/state/lx/mention.rs:561-562`
- **错误原因**：
  1. `scope_last_segment("src//")` 返回 `Some("")` 而非 `None`；
  2. `rank_paths` 提取文件名时未剥离外部路径自带尾 `'/'`；
  3. `!from_changed && !query_changed` 分支中 `mention_scope(panel.trigger().query) == mention_scope(trigger.query)` 恒为真，属于冗余比较（清理后还可让 997 行的 `src/app/prompt/mention.rs` 释放缓冲空间）。
- **修复方案**：
  `scope_last_segment` 增加 `.filter(|s| !s.is_empty())`；`rank_paths` 统一剥离尾 `'/'` 后取文件名；删除两处冗余 `mention_scope` 比较。
- **修复状态**：[x] 已修复

### [P2-6] `/addTodo` `is_todo_candidate_bound` 对聚合组存在重复全表扫描
- **关键点**：`src/app/state/todo/prompt_binding.rs:221-233`
- **错误原因**：
  `TodoBindCandidate::Group` 内所有成员同属一个 `group_id`，而 `is_todo_record_bound` 内部 `binding_matches_record` 已按 `group_id` 等价类匹配组及所有同组成员；对每个成员重复调用会导致未绑定大组按成员数 `K` 倍放大全表扫描。
- **修复方案**：
  核验 `is_todo_record_bound` 对同组任意成员的等价性后，对 `TodoBindCandidate::Group` 仅检查首个代表成员（空组返回 `false`），消除 `K` 倍重复扫描。
- **修复状态**：[x] 已修复

### [P2-7] `/addTodo` 边界场景与 UI 回归单测覆盖缺口
- **关键点**：`src/app/update/prompt/todo_bind/tests_bound_marker.rs`、`src/ui/right_panel/prompt/panels/tests.rs`
- **错误原因**：
  缺少以下回归测试：同组 2 成员分别被当前页与其他页绑定时 `BoundCurrent` 胜出；已绑定成员删除/拆组后恢复 `Unbound`；`swap_display_prompt` / `focus_panes` 关闭 `TodoChooser`；窄屏保留 `[~] · P1` 及边框完整；`active == true` 落在 `BoundOther` 行保留高亮底色且 `active != current` 对齐正确。
- **修复方案**：
  补齐上述单元测试。
- **修复状态**：[x] 已修复

### [P2-8]（既有布局，本次不改）窄面板下 `CommandPanelView` 顶栏 `tabs` 挤占导致 `scope_name()` 被隐藏
- **关键点**：`src/ui/widgets/command_panel.rs:324, 470-485, 561-577`
- **错误原因**：
  `command_panel::layout` 计算 `tabs` 槽位时未替 `view.right_title` 预留空间，在 120 列终端默认 ~38–40 列右侧面板中 `right_title` 可用宽度退化为 0。属 `command_panel.rs` 既有跨面板布局策略，非本分支引入，留待后续独立 UI 布局优化处理。
- **修复状态**：[-] 留档（既有问题，本分支不改动公共布局策略）

---

## P3 — 死代码清理

### [P3-1] `CdPanel::item_count()` 生产代码未使用且与 `SlashPanel::item_count()` 语义冲突
- **关键点**：`src/app/state/lx/slash/cd.rs:142-145` vs `src/app/state/lx/slash.rs:678`
- **错误原因**：
  `CdPanel::item_count()` 在空匹配时返回 `1`，而 `SlashPanel::item_count()` 必须返回 `0` 以跳过占位行导航与点击；保留同名不同义的死代码存在误用风险。
- **修复方案**：
  删除未使用的 `CdPanel::item_count()` 及对应冗余测试断言。
- **修复状态**：[x] 已修复

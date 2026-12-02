# 实施任务清单：`lx` `/cd` 二级面板、`@` 全路径模糊匹配与 `/addTodo` 绑定标记

> 状态：**已完成开发与校验（待确认合并至 `dev`）**
> 关联设计：[design.md](design.md)
> 执行原则：先写/更新单元测试锁定预期，严格控制所有生产与测试文件行数 ≤ 1000 行；可独立并行的 Phase 按最大并行 3 个 subagent 推进。

---

## Phase 1：`@` 文件/文件夹全路径模糊匹配（优先实现，供 Phase 2 `/cd` 过滤复用）

- [x] **T1.1 实现 `opencode-v2` 风格零依赖 `fuzzysort` 匹配模块**
  - **新建**：`src/app/markdown/fuzzy.rs`（436 行）
  - **关键点**：
    - 移植 `lower_info`（UTF-16 小写 + 32-bit 位掩码）、`next_beginnings`（识别 `/` `_` `-` `.` 与驼峰词首）、`single`（`simple` + `strict` 200 步回溯 + 连续子串/词首子串加权 + `normalize`）
    - 暴露 `pub fn fuzzy_score(query: &str, target: &str) -> Option<f64>` 与 `pub fn rank_paths<T>(...) -> Vec<usize>`
    - 全程零 `unwrap()` / `expect()`，复用 `MatchScratch` 避免循环堆分配
    - 路径开头前缀给 `2.0x` 加成；无 `/` 查询时文件名精确/前缀命中分别给 `1.5x` / `1.25x` 加成；目录用临时缓冲追加尾 `/` 参与匹配但不改动 `MentionEntry.path`

- [x] **T1.2 改造 `filter_mentions` 并接入 `Prompt` / `Docs` / `Lx`**
  - **修改**：
    - `src/app/markdown.rs`（752 行，挂 `pub mod fuzzy;`；新增 `MentionFilterResult` 与 `filter_mentions_with_scope`；`filter_mentions` 委托前者；`MentionPanel` 增 `scope: Option<String>` 字段、`with_scope` 构造器与更新 `scope_name()`）
    - `src/app/prompt/mention.rs`（997 行，`MentionState::refresh` 改用 `filter_mentions_with_scope` + `MentionPanel::with_scope`）
    - `src/app/state/lx/mention.rs`（837 行，`LxMention::refresh` 同步改用 `filter_mentions_with_scope` + `MentionPanel::with_scope`）
  - **关键点**：
    - 仅当 `query.ends_with('/')` 且非 `"/"` 且存在真实根相对后代时进入直属子项模式（保留 `→` 进目录体验）
    - 其余一律走 `fuzzy::rank_paths` 全路径匹配（含 `@ui/lx`、`@prompt/sl`、`@ui/`、`@sr/ui`）
    - `scope_name()` 在精确目录前缀命中时返回目录末段名，非根相对路径模糊匹配时返回 `None`

- [x] **T1.3 补齐 `@` 模糊匹配单元测试并回归**
  - **新建**：`src/app/markdown/fuzzy/tests.rs`（379 行）
  - **校验**：`rtk cargo test --lib -- app::markdown app::prompt::tests::mention app::state::lx::mention ui::right_panel::prompt::tests::mention`

---

## Phase 2：`lx` `/cd` 二级命令面板（复用 Phase 1 `fuzzy_score`）

- [x] **T2.1 扩展 `LxCwdSwitch` 内存访问历史并新建 `CdPanel` 状态模型**
  - **修改**：`src/app/state/lx/cwd_switch.rs`（292 行，新增 `draft_history: Vec<PathBuf>`、`record_visited_cwd`、`visited_history_newest_first`，`reset()` 清空 `draft_history`）
  - **新建**：`src/app/state/lx/slash/cd.rs`（149 行，`CdCandidate`、`CdPanel::new` / `set_query` / `has_matches` / `active_entry` / `current_index` / `item_count`）
  - **修改**：`src/app/state/lx/slash.rs`（824 行，新增 `mod cd; pub use cd::*;`、`SlashPanel::Cd(Box<CdPanel>)` 及 `item_count` / `window` / `current_index` / `set_window` 4 处分派）

- [x] **T2.2 接入 `/cd` 二级面板交互状态机与生命周期同步**
  - **新建**：`src/app/update/chat/slash_cd.rs`（201 行）
  - **修改**：
    - `src/app/update/chat/slash.rs`（888 行）与 `src/app/update/chat/mod.rs`（992 行）
    - `src/app/update/chat/cwd_switch.rs`（251 行）
    - `src/app/update/pane.rs`（981 行）

- [x] **T2.3 接入 `/cd` 二级面板渲染与文案**
  - **修改**：`src/ui/text/sandbox.rs`（145 行）
  - **新建**：`src/ui/main_content/lx/slash_cd.rs`（51 行）
  - **修改**：`src/ui/main_content/lx.rs`（979 行）与 `src/ui/main_content/lx/slash.rs`（986 行）

- [x] **T2.4 补齐 `/cd` 二级面板单元测试并更新受影响旧断言**
  - **新建**：
    - `src/app/state/lx/slash/cd/tests.rs`（170 行）
    - `src/app/update/chat/tests/cd_panel.rs`（361 行）
    - `src/ui/main_content/lx/tests/cd_panel.rs`（156 行）
  - **修改**：`src/app/update/chat/tests/cwd_switch.rs`（885 行）与 `src/event/tests/lx_cwd_switch.rs`

---

## Phase 3：`Prompt` `/addTodo` 条目绑定状态标记（可与 Phase 1/2 并行）

- [x] **T3.1 引入 `TodoBindState` 三态模型与全局绑定判定**
  - **修改**：
    - `src/app/markdown/slash.rs`（959 行）
    - `src/app/state/todo/prompt_binding.rs`（423 行）
    - `src/app/update/prompt/todo_bind.rs`（822 行）

- [x] **T3.2 扩展 `CommandItem::TreeRow` 与 `/addTodo` 渲染（橙色括号 + `[current]` / `[bound]` 标签）**
  - **修改**：
    - `src/ui/text/todo.rs`（171 行）
    - `src/ui/style/todo.rs`（113 行）
    - `src/ui/widgets/command_panel.rs`（822 行）
    - `src/ui/widgets/command_panel/items.rs`（401 行）
    - `src/ui/right_panel/prompt/panels/slash.rs`（409 行）

- [x] **T3.3 补齐 `/addTodo` 绑定标记测试**
  - **新建**：`src/app/update/prompt/todo_bind/tests_bound_marker.rs`（271 行）、`src/ui/widgets/command_panel/tests/tree_row.rs`（145 行）
  - **修改**：`src/ui/right_panel/prompt/panels/tests.rs`（732 行）、`src/ui/widgets/command_panel/tests.rs`（1080 行）

---

## Phase 4：全量校验与行数/规范审计

- [x] **T4.1 生产文件与测试文件行数审计**
  - 所有修改/新建生产文件 `wc -l ≤ 997`（严格 ≤ 1000）
  - 所有新增测试文件 `wc -l ≤ 379`（严格 ≤ 1000）
  - 生产代码 diff 零 `unwrap()` / `expect()`，TUI 用户可见文案 100% 英文
- [x] **T4.2 格式化、Lint 与受影响测试全绿**
  - `rtk cargo fmt --check` 通过
  - `rtk cargo clippy --all-targets -- -D warnings` 0 errors
  - 受影响模块单测与集成测试全部通过；全量 `cargo test` 7837 passed（已核实 35 条 `db::*` 与 1 条 `event::chat::tests::flow` 失败为 `dev` 基线既有问题，`event::tests::lx_cwd_switch` 已同步更新并通过）
- [ ] **T4.3 交付用户手工 TUI 验收清单**（供 `cargo run` 实测）
  1. `lx` 中输入 `/cd` 选中或敲 `/cd `，验证原项目 `[Project]` 固定首位、历史切换倒序展示、输入过滤、回车切换与手敲新路径直切、`Esc` 保留输入；
  2. `lx` 与右侧 `Prompt`（及 `Docs`）中输入 `@ui/lx`、`@prompt/sl`、`@ui/`、`@src/`，验证跨段全路径模糊匹配与 `→` 进目录钻取；
  3. 右侧 `Prompt` 中输入 `/addTodo`，验证当前页（`❯` + 橙色 `[]` + 蓝 `[current]`）、其他页（橙色 `[]` + 橙 `[bound]`）与未绑定（普通 `[]` 留白）三态展示。

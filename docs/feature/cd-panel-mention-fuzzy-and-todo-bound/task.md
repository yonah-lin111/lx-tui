# 实施任务清单：`lx` `/cd` 二级面板、`@` 全路径模糊匹配与 `/addTodo` 绑定标记

> 状态：**待用户审核确认后开始执行**
> 关联设计：[design.md](design.md)
> 执行原则：先写/更新单元测试锁定预期，严格控制所有生产与测试文件行数 ≤ 1000 行；可独立并行的 Phase 按最大并行 3 个 subagent 推进。

---

## Phase 1：`@` 文件/文件夹全路径模糊匹配（优先实现，供 Phase 2 `/cd` 过滤复用）

- [ ] **T1.1 实现 `opencode-v2` 风格零依赖 `fuzzysort` 匹配模块**
  - **新建**：`src/app/markdown/fuzzy.rs`（预计 ~310 行）
  - **关键点**：
    - 移植 `lower_info`（UTF-16 小写 + 32-bit 位掩码）、`next_beginnings`（识别 `/` `_` `-` `.` 与驼峰词首）、`single`（`simple` + `strict` 200 步回溯 + 连续子串/词首子串加权 + `normalize`）
    - 暴露 `pub fn fuzzy_score(query: &str, target: &str) -> Option<f64>` 与 `pub fn rank_paths<T>(...) -> Vec<usize>`
    - 全程零 `unwrap()` / `expect()`，复用 `MatchScratch` 避免循环堆分配
    - 路径开头前缀给 `2.0x` 加成；无 `/` 查询时文件名精确/前缀命中分别给 `1.5x` / `1.25x` 加成；目录用临时缓冲追加尾 `/` 参与匹配但不改动 `MentionEntry.path`

- [ ] **T1.2 改造 `filter_mentions` 并接入 `Prompt` / `Docs` / `Lx`**
  - **修改**：
    - `src/app/markdown.rs`（挂 `pub mod fuzzy;`；新增 `MentionFilterResult` 与 `filter_mentions_with_scope`；`filter_mentions` 委托前者；`MentionPanel` 增 `scope: Option<String>` 字段、`with_scope` 构造器与更新 `scope_name()`）
    - `src/app/prompt/mention.rs`（996 行 → 控制改动 ≤ 4 行，`MentionState::refresh` 改用 `filter_mentions_with_scope` + `MentionPanel::with_scope`）
    - `src/app/state/lx/mention.rs`（`LxMention::refresh` 同步改用 `filter_mentions_with_scope` + `MentionPanel::with_scope`）
  - **关键点**：
    - 仅当 `query.ends_with('/')` 且非 `"/"` 且存在真实根相对后代时进入直属子项模式（保留 `→` 进目录体验）
    - 其余一律走 `fuzzy::rank_paths` 全路径匹配（含 `@ui/lx`、`@prompt/sl`、`@ui/`、`@sr/ui`）
    - `scope_name()` 在精确目录前缀命中时返回目录末段名，非根相对路径模糊匹配时返回 `None`

- [ ] **T1.3 补齐 `@` 模糊匹配单元测试并回归**
  - **新建**：`src/app/markdown/fuzzy/tests.rs`（≤ 400 行）
  - **校验**：`rtk cargo test app::markdown app::prompt::tests::mention app::state::lx::mention ui::right_panel::prompt::tests::mention`

---

## Phase 2：`lx` `/cd` 二级命令面板（复用 Phase 1 `fuzzy_score`）

- [ ] **T2.1 扩展 `LxCwdSwitch` 内存访问历史并新建 `CdPanel` 状态模型**
  - **修改**：`src/app/state/lx/cwd_switch.rs`（新增 `draft_history: Vec<PathBuf>`、`record_visited_cwd`、`visited_history_newest_first`，`reset()` 清空 `draft_history`）
  - **新建**：`src/app/state/lx/slash/cd.rs`（`CdCandidate`、`CdPanel::new` / `set_query` / `has_matches` / `active_entry` / `current_index` / `item_count`）
  - **修改**：`src/app/state/lx/slash.rs`（新增 `mod cd; pub use cd::*;`、`SlashPanel::Cd(Box<CdPanel>)` 及 `item_count` / `window` / `current_index` / `set_window` 4 处分派）
  - **关键点**：
    - `startup_cwd` 固定排第 0 位且 `is_project = true`（过滤命中时依然排首位）
    - 合并 `switches`（User + Tool）+ `draft_history` + `active_cwd` / `mention_cwd`，按最近切换倒序规范化去重

- [ ] **T2.2 接入 `/cd` 二级面板交互状态机与生命周期同步**
  - **新建**：`src/app/update/chat/slash_cd.rs`（`build_cd_panel`、`open_cd_panel`、`sync_cd_panel_after_edit`、`apply_cd_panel_enter`）
  - **修改**：
    - `src/app/update/chat/slash.rs`（`SlashCommand::Cd` 打开 `CdPanel`；`refresh_slash_panel` 接入 `sync_cd_panel_after_edit`；`apply_slash_enter` / `apply_slash_tab` 分派 `SlashPanel::Cd`；提取 `pub(super) fn is_cd_session_busy` 复用）
    - `src/app/update/chat/cwd_switch.rs`（`apply_session_cwd_switched` 调用 `record_visited_cwd`；`sync_session_cwd_after_rewind` 清空 `draft_history`）
    - `src/app/update/pane.rs`（`Esc` 对 `SlashPanel::Cd` 仅关面板保留输入；`Tab` 调 `apply_slash_tab` 防止无匹配占位行误提交）
  - **关键点**：
    - 命中历史项回车切换；选中当前目录关闭面板、清空输入并轻提示 `cwd_already_in_toast`；无匹配时回车直接走 `try_submit_cd_command` 提交手敲新路径
    - 退格从 `/cd ` 回到 `/cd` 时关闭 `CdPanel` 并无缝恢复 `SlashPanel::Commands`

- [ ] **T2.3 接入 `/cd` 二级面板渲染与文案**
  - **修改**：`src/ui/text/sandbox.rs`（新增 `LX_CD_PANEL_TITLE`、`LX_CD_PANEL_FOOTER`、`LX_CD_TAG_PROJECT`、`LX_CD_PANEL_CUSTOM_HINT`、`LX_CD_PANEL_EMPTY`）
  - **新建**：`src/ui/main_content/lx/slash_cd.rs`（`items`、`is_placeholder`、`title`、`footer`）
  - **修改**：`src/ui/main_content/lx/slash.rs`（979 行 → 仅增 ~14 行，4 处 `SlashPanel::Cd` 单行委托至 `slash_cd`）
  - **关键点**：
    - 复用无边框透明面板样式；当前生效目录显示蓝色 `❯` 与蓝色名称；原项目显示右侧 `[Project]` 标签；无匹配显示居中 muted 提示行且隐藏 `❯`、不可点击

- [ ] **T2.4 补齐 `/cd` 二级面板单元测试并更新受影响旧断言**
  - **新建**：
    - `src/app/state/lx/slash/cd/tests.rs`
    - `src/app/update/chat/tests/cd_panel.rs`
    - `src/ui/main_content/lx/tests/cd_panel.rs`
  - **修改**：`src/app/update/chat/tests/cwd_switch.rs`（同步更新 `selecting_cd_from_slash_panel_echoes_prefix_and_handles_standalone` 与 `cd_empty_at_startup_keeps_echo_and_warns_without_effect` 至新面板语义）
  - **校验**：`rtk cargo test app::state::lx::slash::cd app::update::chat::tests::cd_panel app::update::chat::tests::cwd_switch ui::main_content::lx::tests::cd_panel`

---

## Phase 3：`Prompt` `/addTodo` 条目绑定状态标记（可与 Phase 1/2 并行）

- [ ] **T3.1 引入 `TodoBindState` 三态模型与全局绑定判定**
  - **修改**：
    - `src/app/markdown/slash.rs`（新增 `TodoBindState::{Unbound, BoundOther, BoundCurrent}`；`TodoChooserEntry.bound: bool` 替换为 `bind_state: TodoBindState`）
    - `src/app/state/todo/prompt_binding.rs`（新增 `binding_matches_candidate` 与 `is_todo_candidate_bound`）
    - `src/app/update/prompt/todo_bind.rs`（`build_todo_chooser_items_for_tab` 改为 `todo_candidate_bind_state` 计算三态）
  - **关键点**：
    - 统一单条 `Item` 与聚合组 `Group` 判定：聚合组任一成员被当前页绑即 `BoundCurrent`，任一成员被其他页绑即 `BoundOther`，全未绑即 `Unbound`

- [ ] **T3.2 扩展 `CommandItem::TreeRow` 与 `/addTodo` 渲染（橙色括号 + `[current]` / `[bound]` 标签）**
  - **修改**：
    - `src/ui/text/todo.rs`（新增 `TODO_CHOOSER_TAG_CURRENT = "[current]"`、`TODO_CHOOSER_TAG_BOUND = "[bound]"`）
    - `src/ui/style/todo.rs`（新增 `todo_chooser_current_tag()` 与 `todo_chooser_bound_tag()`）
    - `src/ui/widgets/command_panel.rs`（`CommandItem::TreeRow` 增 `bracket_style` / `bind_tag` / `bind_tag_style`）
    - `src/ui/widgets/command_panel/items.rs`（`tree_row_width` 计入 `bind_tag` 宽；`render_item` 3 字符拆分绘制橙色方括号并在 `· P1` 右侧绘制绑定标签，继承 `row_style` 选区底色）
    - `src/ui/right_panel/prompt/panels/slash.rs`（`SlashRow::TodoTree` 透传三态样式；`current` 仅匹配 `entry.bind_state.is_current()`）

- [ ] **T3.3 补齐 `/addTodo` 绑定标记测试**
  - **新建**：`src/app/update/prompt/todo_bind/tests_bound_marker.rs`
  - **修改**：`src/ui/right_panel/prompt/panels/tests.rs`（同步既有构造器 `bind_state` 并新增三态渲染断言测试：橙色方括号 `Color::Indexed(214)`、蓝色 `❯` + `[current]`、橙色 `[bound]`、未绑定留白、高亮底色保留）
  - **修改/新建**：`src/ui/widgets/command_panel/tests.rs`（更新既有 `TreeRow` 构造器字段，并在新子测试文件补充 `TreeRow` 绑定方括号与宽度测量测试，不使原 1072 行文件膨胀）
  - **校验**：`rtk cargo test app::update::prompt::todo_bind ui::right_panel::prompt::panels::tests ui::widgets::command_panel::tests`

---

## Phase 4：全量校验与行数/规范审计

- [ ] **T4.1 生产文件与测试文件行数审计**
  - 确认所有修改/新建生产文件 `wc -l ≤ 1000`
  - 确认所有新增测试文件 `wc -l ≤ 1000`
  - 确认生产代码零 `unwrap()` / `expect()`，TUI 用户可见文案 100% 英文
- [ ] **T4.2 格式化、Lint 与测试全绿**
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo test`
- [ ] **T4.3 交付用户手工 TUI 验收清单**（供 `cargo run` 实测）
  1. `lx` 中输入 `/cd` 选中或敲 `/cd `，验证原项目 `[Project]` 固定首位、历史切换倒序展示、输入过滤、回车切换与手敲新路径直切、`Esc` 保留输入；
  2. `lx` 与右侧 `Prompt`（及 `Docs`）中输入 `@ui/lx`、`@prompt/sl`、`@ui/`、`@src/`，验证跨段全路径模糊匹配与 `→` 进目录钻取；
  3. 右侧 `Prompt` 中输入 `/addTodo`，验证当前页（`❯` + 橙色 `[]` + 蓝 `[current]`）、其他页（橙色 `[]` + 橙 `[bound]`）与未绑定（普通 `[]` 留白）三态展示。

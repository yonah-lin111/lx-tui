# 代码审查报告（Review）：Prompt 模板字段/命令背景与 Todo `/` 类型面板

> 审查对象：worktree `.worktrees/prompt-field-bg-todo-slash`（分支 `feat/prompt-field-bg-todo-slash`，审查基线 `956503fa..d2085515`，代码整改提交 `53f6b923`）
> 审查状态：**全部 P0–P3 共 8 项审查问题已完成修复、文档同步与精准回归验证**
> 合并状态：**已合并入 `dev`（合并提交 `2ff7d61b`，特性提交 `39e11a65..c78fb0df`，2026-11-23），冲突仅涉及 `docs/standards/tui-design-requirements.md`（保留 `dev` 代码块右对齐头与本特性编辑器/Todo 规格），主工作区合并后 `cargo fmt`、`clippy` 及 12 组精准集成/单元测试（含 `web_assets` 9 passed、`prompt_template_commands` 6 passed）全部复验通过；工作树、分支与隔离库已移除**
> 关联文档：`docs/feature/prompt-field-bg-todo-slash/design.md`、`docs/feature/prompt-field-bg-todo-slash/task.md`
> 审查维度：集成测试契约、WCAG 2.1 对比度与明暗终端可读性、词法边界与共享消费端（`lx::input` / `file_diff`）、Todo `/` 触发防误触与撤销快照、文档代码一致性及项目开发规范（生产 ≤1000 行 / 测试 ≤1500 行、零 `unwrap()`、全英文 UI、`app/`/`ui/` 边界）

---

## 审查总览

| 级别 | 数量 | 覆盖模块 | 处理状态 |
| --- | --- | --- | --- |
| **P0** | 2 | 集成测试契约（`tests/prompt_template_commands.rs`、`tests/web_assets.rs`） | **已全部修复（`53f6b923`）** |
| **P1** | 2 | Todo `/` 查询字符集防误触（`app/state/todo.rs`）、模板字段与命令名高对比度配色（`ui/style.rs`） | **已全部修复（`53f6b923`）** |
| **P2** | 2 | 起止行词法越序与 `file_diff` 重复/底色泄漏防护、共享消费端与 Prompt 边界测试缺口 | **已全部修复（`53f6b923`）** |
| **P3** | 2 | 采纳类型吃掉尾随空格后撤销光标偏移、样式模块归属/测试守卫与规范文档同步 | **已全部修复（`53f6b923`）** |

---

## P0（阻塞：集成测试直接失败）

### P0-1 · Part B：`tests/prompt_template_commands.rs` 集成测试未随命令背景同步更新导致失败 `[已修复]`

- **位置**：`tests/prompt_template_commands.rs:133-158`、`177-186`（`slash_command_inserts_template_with_highlight_and_buttons`）
- **关键点**：`&&& addTemplate --start` 起始行在 `todo` 与 `in_progress` 两种状态下，集成测试仍遍历整行全部列断言 `bg == Color::Reset`，实际运行时直接在 `addTemplate` 首格（`(66,5)`）触发 `left: Indexed(22), right: Reset` 断言失败。
- **错误原因**：提交 `d2085515` 为 `style::template_command` 增加深暗 ANSI-256 背景时仅同步了单元测试 `src/ui/right_panel/prompt/tests.rs::template_block_keeps_transparent_background`，遗漏了集成测试 `tests/prompt_template_commands.rs`，且初版仅跑了 `--lib` 定向单测，未跑对应集成测试目标。
- **修复结果（`53f6b923`）**：同步 `tests/prompt_template_commands.rs` 起始行断言，校验 `command_x..command_x + "addTemplate".len()` 为 `Color::Indexed(120)` 前景 + `Color::Indexed(22)` 背景、其余列与标题行保持 `Color::Reset`；复跑 `cargo test --test prompt_template_commands` 6 passed。

### P0-2 · Part C：`tests/web_assets.rs` 集成测试仍断言 `"@"` 触发提示导致失败 `[已修复]`

- **位置**：`tests/web_assets.rs:237-240`（`settings_right_panel_group_and_tab_contract`）
- **关键点**：`assets/web.html:568` 已更新为 `Type prefixes triggered by "/" at the start of a Todo item`，但集成测试仍断言 `todo.contains("triggered by \"@\"")`，实测直接失败。
- **错误原因**：提交 `39e11a65` 修改 `assets/web.html` 提示文案后，未检索 `tests/` 根目录下的 Web 资源契约测试 `tests/web_assets.rs`，导致跨 crate 集成测试断裂。
- **修复结果（`53f6b923`）**：将 `tests/web_assets.rs:237-240` 更新为 `todo.contains("triggered by \"/\"")` 及对应断言说明；复跑 `cargo test --test web_assets` 8 passed。

---

## P1（高优：可用性与视觉可读性缺陷）

### P1-1 · Part C：`TodoEdit::type_query` 未限制合法类型字符集，导致 Unix 路径与既有 `/` 条目误触发并劫持导航键 `[已修复]`

- **位置**：`src/app/state/todo.rs:98-122`（`TodoEdit::type_query`、`TodoEdit::adopt_type`）、`src/app/update/todo/key.rs:117-137`（`apply_type_panel_key`）
- **关键点**：在 Todo 输入 `/usr/bin`、`/src/main.rs`、`/api/v1` 或进入既有 `/api/v1` 条目的行内编辑时，面板会持续悬浮并显示 `"No matching types"`，同时优先截走 `←`/`→`（切 Tab）、`↑`/`↓`（移高亮）和首次 `Esc`（仅关面板），导致用户无法正常移动光标或直接退出编辑。
- **错误原因**：Todo 类型名在 `src/config/todo.rs::normalize_type_name` 中严格限定为 `[a-z0-9_-]`，但 `type_query()` 从 `@` 切到 `/` 时沿用了宽松的 `!ch.is_whitespace()` 词界判定，未像 Prompt 的 `slash_trigger` 那样限制合法字符集；而 `/` 在开发 Todo 中高频出现在绝对路径与 API 路由开头。
- **修复结果（`53f6b923`）**：在 `src/app/state/todo.rs` 抽取 `is_valid_type_query_char(ch)`（`ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'`），统一收紧 `type_query()` 与 `adopt_type()`；保留在既有中文/英文正文前插 `/b` 的前缀采纳能力。在 `src/app/update/todo/tests/type_panel.rs` 新增 `unix_paths_and_urls_close_panel_without_hijacking_navigation_or_esc`、`inline_edit_on_existing_path_does_not_open_panel_or_hijack_keys` 与 `prefix_slash_b_before_cjk_text_keeps_query_and_adopts` 回归测试。

### P1-2 · Part A/B：`template_command` / `supple_command` 与部分 `template_field` 存在低对比度、浅色终端不可读及三方撞色 `[已修复]`

- **位置**：`src/ui/style.rs:656-666`（`template_command`）、`src/ui/style.rs:707-718`（`template_field_colors`）、`src/ui/style/lx.rs:193-198`（`supple_command`）
- **关键点**：
  1. `template_command` 混用随终端主题漂移的 ANSI-16 前景与固定深暗 256 色背景：`Common`（`LightBlue` on `24`）对比度仅 **1.38–1.48:1**，`Style`（`Magenta` on `54`）仅 **1.74–2.44:1**，`Add`（`Green` on `22`）在常见暗色方案下仅 **2.26–2.56:1**；且浅色终端会把 ANSI-16 槽位调暗，叠到固定深底上退化为暗字压暗底，违反 `docs/standards/tui-design-requirements.md:55`“明暗终端均须可读”。
  2. `Refactor`、自定义模板 `None` 与 `supple_command` 三者共用完全相同的 `(LightMagenta, Indexed(53))`，无法用颜色区分 `&&& refactorTemplate` 与 `+++ supplement`。
  3. 非加粗的 `template_field_colors` 中，`Reference`（`73` on `23` = **2.94:1**）、`Location`（`215` on `94` = **3.15:1**）、`Description`（`111` on `24` = **3.22:1**）均低于常规字重 WCAG 2.1 AA 4.5:1 基线。
- **错误原因**：初版挑选深色背景时按色相直觉配对，未做相对亮度/WCAG 对比度计算，且沿用原有 ANSI-16 命令前景色导致与固定 256 色背景解耦失衡。
- **修复结果（`53f6b923`）**：
  - 8 个预设字段升级为固定高对比度 256 色配对（`Reference` `116/23` 4.54:1、`Location` `215/88` 5.69:1、`Description` `111/17` 8.24:1，其余 5 项 4.59–6.24:1，8 组前景与 8 组背景均两两互异且不与保留色冲突）。
  - 7 个命令名全部升级为固定 256 色亮前景 + 同色系深底 + `BOLD`（`Add` `120/22` 6.33:1、`Bug` `210/52` 6.10:1、`Refactor` `213/53` 6.15:1、`Common` `75/17` 7.78:1、`Style` `183/54` 6.24:1、`None` `159/23` 6.63:1、`supple_command` `219/89` 5.84:1），彻底消除浅色终端暗字压暗底与三方撞色。
  - 在 `src/ui/style/tests.rs` 新增 WCAG 2.1 对比度 ≥ 4.5:1 自动化守卫与三方互异断言。

---

## P2（中优：词法健壮性与共享消费端回归防线）

### P2-1 · Part B：`scan_template_start` / `scan_supple_start` 越序重叠 token 与 `file_diff` 未剥离胶囊底色 `[已修复]`

- **位置**：`src/ui/markdown.rs:249-273, 317-333`（`scan_template_start` / `scan_supple_start`）、`src/ui/main_content/lx/history/tool/file_diff.rs:665, 712-746`（`markdown_spans`）
- **关键点**：当模板起始行省略 `--start` 且标题内含 `--start`（如 `&&& addTemplate {title: --start }`）或命令名紧贴 `{title:` 时，词法器全行查找 `--start` 会在 `TemplateTitle` 之前先产出落在标题内部的 `TemplateMarker`，在编辑器中误染标题文字，并在 `file_diff::markdown_spans` 中因游标未钳制重叠区间导致文本重复输出；此外 `markdown_spans` 直接透传 `token_style` 的 `bg`，当 `fill` 为 `None` 时会把模板命令深底泄漏进 `.md` diff 卡片。
- **错误原因**：`scan_template_start` / `scan_supple_start` 对整行执行 `word_spans(line)` 查找而未在 `{title:` / `「title:` 前截断；`file_diff::markdown_spans` 假设上游 token 严格有序、不重叠且不带 `bg`。
- **修复结果（`53f6b923`）**：
  - `scan_template_start` 与 `scan_supple_start` 先求 `title_start`，仅对 `&line[..title_start]` 执行 `word_spans` 扫描；新增 `src/ui/markdown/tests.rs::template_and_supple_start_do_not_mis_tokenize_flag_inside_title`。
  - `file_diff::markdown_spans` 增加 `if end <= cursor { continue; } let start = start.max(cursor);` 防御钳位，并显式剥离 `token_style.bg = None`；新增 `src/ui/main_content/lx/history/tool/file_diff/tests.rs::markdown_diff_template_lines_do_not_duplicate_text_or_leak_badge_bg`。

### P2-2 · Part A/B：Prompt 渲染边界与共享消费端 `lx::input` 缺少回归测试 `[已修复]`

- **位置**：`src/ui/right_panel/prompt/tests/template_fields.rs`、`src/ui/main_content/lx/input/tests.rs`
- **关键点**：初版缺少以下关键渲染边界断言：(1) `TemplateCommand`/`SuppleCommand` 叠加选区 `Modifier::REVERSED`；(2) 窄窗下字段与命令软换行时左侧 `▎` 色条与续行缩进保持透明底；(3) 窄起始行被 `[copy][clean][del]` 截断出 `…` 时不残留命令背景；(4) 自定义 `+++ customSupple` 起止双行样式；(5) 共用 `token_style` 的 `lx::input` 多行输入框渲染无底色泄漏。
- **错误原因**：初版测试仅覆盖宽屏未选区、未折行、内置 `supplement` 场景，未把共享消费端 `lx::input` 纳入回归护栏。
- **修复结果（`53f6b923`）**：在 `src/ui/right_panel/prompt/tests/template_fields.rs` 补齐 4 项渲染边界单测，并在 `src/ui/main_content/lx/input/tests.rs` 新增 `lx_input_renders_template_command_and_field_badges_without_bg_leak`。

---

## P3（低优：撤销体验、模块内聚与文档/守卫同步）

### P3-1 · Part C：`adopt_type` 吃掉光标后空格时，撤销光标落点偏后 1 位导致无法自动重开面板 `[已修复]`

- **位置**：`src/app/state/todo.rs:123-138`（`TodoEdit::adopt_type`）、`src/app/overlay/text_input.rs:122-128, 243`
- **关键点**：光标在 `"/| hello world"`（`cursor == 1`）采纳类型后，`adopt_type` 一并吃掉紧邻空格；此时按 `Ctrl+Z` 撤销，文本虽恢复为 `"/ hello world"`，但光标停在 `2`（空格后），`type_query()` 返回 `None`，面板不会自动重新打开。
- **错误原因**：`adopt_type` 先调用 `set_selection(0, replace_end)` 将 `self.input.cursor` 推进到 `2`，随后 `insert_str` 内部调用 `push_undo()` 保存的已是推进后的错误光标位置 `2` 而非采纳前的 `1`。
- **修复结果（`53f6b923`）**：在 `TextInput` 新增 `replace_char_range(start, end, replacement)`，先压撤销快照（保留原 `cursor`）再替换区间并移动光标；`adopt_type` 切换为调用该方法。新增 `src/app/overlay/tests.rs::text_input_replace_char_range_preserves_original_cursor_for_undo` 与 `src/app/update/todo/tests/type_panel.rs::undo_after_adopting_slash_before_space_restores_cursor_and_reopens_panel`。

### P3-2 · 全范围：样式模块归属错位、`TemplateFieldKind::ALL` 顺序偏差、测试守卫与规范文档缺口 `[已修复]`

- **位置**：`src/ui/style/lx.rs:193`、`src/ui/style.rs`、`src/ui/style/tests.rs`、`src/ui/markdown.rs:70-80`、`src/ui/text/tests.rs`、`src/event/tests/todo.rs`、`docs/standards/tui-design-requirements.md`、`docs/feature/prompt-field-bg-todo-slash/`
- **关键点**：
  1. `supple_command()` 属于编辑器 `token_style` 体系却散落在 `src/ui/style/lx.rs`（`lx` 页专属样式）；`style/tests.rs` 的非 truecolor 检查未同时校验 `.bg`。
  2. `TemplateFieldKind::ALL` 中 `Notes` 排在 `Goal` 之前，与注释及 `REFACTOR_TEMPLATE` 不一致。
  3. `SLASH_PANEL_TITLE` 未列入 `ui::text::tests::user_visible_labels_are_clean_ascii`；`event::tests::todo` 缺少 `KeyCode::Char('/')` 事件级用例。
  4. `docs/standards/tui-design-requirements.md` 尚未收录字段/命令胶囊背景与 Todo `/` 类型面板规格，分支也未建立对应 `docs/feature/prompt-field-bg-todo-slash/` 文档集。
- **错误原因**：分阶段快速迭代时将 `supple_command` 留在旧位置，未同步更新项目活文档与跨层测试守卫。
- **修复结果（`53f6b923` + 文档提交）**：`supple_command()` 迁回 `src/ui/style.rs`；`style/tests.rs` 扩展 `.fg`/`.bg` 非 truecolor 覆盖；`TemplateFieldKind::ALL` 对齐为 `Goal` 先于 `Notes`；`SLASH_PANEL_TITLE` 加入纯 ASCII 守卫、`event::tests::todo` 新增 `inline_edit_slash_opens_type_panel_while_at_sign_does_not`；同步 `docs/standards/tui-design-requirements.md` 并补齐 `docs/feature/prompt-field-bg-todo-slash/{design,task,review}.md`。

---

## 整改后验证结果（worktree 内执行）

| 验证项 | 命令 | 结果 |
| --- | --- | --- |
| 格式检查 | `cargo fmt --check` | 通过 |
| 静态检查 | `cargo clippy --all-targets -- -D warnings` | 通过（0 error，0 lint warning） |
| 模板命令集成测试 | `CARGO_INCREMENTAL=0 rtk cargo test --test prompt_template_commands` | **6 passed, 0 failed** |
| Web 资源集成测试 | `CARGO_INCREMENTAL=0 rtk cargo test --test web_assets` | **8 passed, 0 failed** |
| 样式与对比度单测 | `rtk cargo test --lib ui::style::tests` | **24 passed, 0 failed** |
| Markdown 词法单测 | `rtk cargo test --lib ui::markdown::tests` | **26 passed, 0 failed** |
| Prompt 编辑器渲染单测 | `rtk cargo test --lib ui::right_panel::prompt::` | **160 passed, 0 failed** |
| `.md` Diff 卡片单测 | `rtk cargo test --lib ui::main_content::lx::history::tool::file_diff::tests` | **12 passed, 0 failed** |
| `lx::input` 共享渲染单测 | `rtk cargo test --lib ui::main_content::lx::input::tests` | **10 passed, 0 failed** |
| Todo 类型面板全套单测 | `rtk cargo test --lib type_panel` | **46 passed, 0 failed** |
| Todo 模块全套单测 | `rtk cargo test --lib todo::` | **410 passed, 0 failed** |
| UI 文案纯 ASCII 守卫 | `rtk cargo test --lib ui::text::tests` | **32 passed, 0 failed** |
| Todo 事件层单测 | `rtk cargo test --lib event::tests::todo` | **27 passed, 0 failed** |
| 文本输入撤销单测 | `rtk cargo test --lib app::overlay::tests` | **22 passed, 0 failed** |

### 文件行数合规核查（规范：生产 ≤ 1000 行，测试 ≤ 1500 行）

- 变更生产文件最大行数：`src/event/mouse/press.rs`（999 行，仅改 4 行注释/引用）、`src/ui/style.rs`（908 行）、`src/app/update/todo.rs`（885 行）、`src/app/state/todo.rs`（802 行）、`src/ui/main_content/lx/history/tool/file_diff.rs`（786 行）、`src/ui/markdown.rs`（705 行）——**全部 ≤ 1000 行**。
- 变更测试文件最大行数：`src/event/tests/todo.rs`（1446 行）、`src/ui/right_panel/prompt/tests.rs`（1400 行）、`tests/web_assets.rs`（987 行）、`src/ui/style/tests.rs`（967 行）、`src/ui/right_panel/prompt/tests/template_fields.rs`（526 行）——**全部 ≤ 1500 行**。
- 零 `unwrap()` / `expect()` 新增于生产代码；用户可见文案均为英文；`app/` 与 `ui/` 边界保持清晰。

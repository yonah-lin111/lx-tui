# Prompt 模板字段/命令背景与 Todo `/` 类型面板实施任务

- 状态：**已随 `feat/prompt-field-bg-todo-slash` 合并入 `dev`（合并提交 `2ff7d61b`，特性提交 `39e11a65..c78fb0df`，2026-11-23），Review P0–P3 整改完成，合并后精准复验全绿，工作树与分支已移除**
- 后续演进（2026-11-24，合并提交 `cf483a88`，特性提交 `0791e0ed..71e15c0d`）：Part A / Part B 中的模板命令名（`xxxTemplate` / `supplement`）与预设字段名（`- xxx:`）背景色已统一从 `src/ui/style.rs` 移除（保持透明底并保留各字段独立前景与命令名加粗，`addTemplate` 前景调暗为 `Indexed(71)`）；折叠粘贴芯片与选区反显保持不变。
- 关联设计：`docs/feature/prompt-field-bg-todo-slash/design.md`
- 审查报告：`docs/feature/prompt-field-bg-todo-slash/review.md`
- 日期：2026-11-23

---

## 1. 需求与边界确认（Grill Me 已完成）

- [x] **Q1（字段背景覆盖范围）**：只为 8 个预设字段名铺深色胶囊底，不做任意 `xxx:` 通用高亮。
- [x] **Q2（结构符是否铺底）**：`- `、`:`、`：` 保持与字段名同前景、透明底、不加粗。
- [x] **Q3（命令名铺底范围）**：`&&&` 与 `+++` 的起始行与结束行命令名都铺底，其余结构标记保持透明。
- [x] **Q4（对比度与终端兼容）**：前景/背景对固定 ANSI-256，WCAG 2.1 ≥ 4.5:1，明暗终端均可读；命令名加粗。
- [x] **Q5（Todo 触发符）**：`/` 完全替代 `@`，顶栏标题 `/Command`，查询字符集收紧为 `[A-Za-z0-9_-]`。
- [x] **Q6（`.md` 差异卡片防护）**：`file_diff::markdown_spans` 剥离 token `bg` 并钳制游标，禁止重叠越序 token 丢字/重复。

---

## 2. 实施步骤拆解

### Phase 1：Prompt 预设字段背景与结构符透明

#### Task 1.1：字段 token 与样式函数

**涉及文件：**
- `src/ui/markdown.rs`
- `src/ui/right_panel/prompt/mod.rs`
- `src/ui/style.rs`

**步骤：**
- [x] 在 `TokenKind` 中保留并接线 `TemplateField(TemplateFieldKind)` 与 `TemplateFieldMarker(TemplateFieldKind)`；`preset_template_field` 只识别 `- 名称:` / `- 名称：`，缩进空格不进入 token。
- [x] `token_style` 分别映射 `template_field(kind)`（前景 + 深底）与 `template_field_marker(kind)`（仅前景）。
- [x] `template_field_colors` 作为 8 组配对的唯一来源，`template_field` 不加粗、`template_field_marker` 不铺底。

#### Task 1.2：渲染与选区一致性

**涉及文件：**
- `src/ui/right_panel/prompt/mod.rs`
- `src/ui/style.rs`

**步骤：**
- [x] 确认字段胶囊只覆盖字段名本体，换行续行不继承底色。
- [x] 选区统一 `Modifier::REVERSED`，反显不污染未选中单元格的胶囊底色。
- [x] 保持与黄/青/蓝下划线/`Indexed 208`/`Indexed 218`/`Indexed 141` 等既有语义色的可区分性。

---

### Phase 2：`&&&` / `+++` 起止行命令名深底

#### Task 2.1：命令样式统一

**涉及文件：**
- `src/ui/style.rs`
- `src/ui/style/lx.rs`

**步骤：**
- [x] `template_command` 覆盖 `Add` / `Bug` / `Refactor` / `Common` / `Style` / 自定义模板名（`None`），起止行同色。
- [x] `supple_command` 收敛到 `src/ui/style.rs`，覆盖 `supplement` / 自定义补充块名。
- [x] 命令名均 `BOLD` + 固定 ANSI-256 前景 + 深底；块体、`--start`/`--end`、状态词与 `{id:}`/`{wt:}` 保持透明。

#### Task 2.2：词法与差异卡片安全

**涉及文件：**
- `src/ui/markdown.rs`
- `src/ui/main_content/lx/history/tool/file_diff.rs`

**步骤：**
- [x] `scan_template_start` / `scan_supple_start` 将命令词扫描限制在标题占位符之前的头部区间。
- [x] 命中命令名后从后续匹配中排除该 span，token 区间保持单调不重叠。
- [x] `markdown_spans` 钳制 `start/end` 到文本长度、跳过空区间、`cursor = cursor.max(end)`；输出前清除 token 样式的 `bg`。

---

### Phase 3：Todo 类型面板 `/` 触发与 Web 提示同步

#### Task 3.1：查询与采纳口径

**涉及文件：**
- `src/app/state/todo.rs`
- `src/app/state/todo/type_panel.rs`
- `src/app/update/todo.rs`

**步骤：**
- [x] `TodoEdit::type_query()` 改为仅接受行首 `/` 且 `1..cursor` 全部属于 `[A-Za-z0-9_-]`。
- [x] `adopt_type()` 使用同一守卫，把 `/<query>` 采纳为 `<type>: `。
- [x] 空查询（仅 `/`）仍列出全部类型；`/usr/bin`、`/src/main.rs`、`/api/v1`、`@bug` 不触发，方向键不再被面板接管。

#### Task 3.2：面板标题与 Web 文案

**涉及文件：**
- `src/ui/right_panel/todo/type_panel.rs`
- `assets/web.html`

**步骤：**
- [x] 面板顶栏标题改为 `text::SLASH_PANEL_TITLE`（`/Command`），支持 `All / Built-in / Custom` 分组。
- [x] `Enter` / `Tab` / 鼠标点击采纳为 `<type>: `，`Esc` 关闭且不修改文本。
- [x] `assets/web.html:568` Todo Types 提示同步为 `Type prefixes triggered by "/" at the start of a Todo item`。

---

### Phase 4：代码审查 Review P0–P3 整改（提交 `53f6b923`）

#### Task 4.1：集成测试修复与高对比度 256 色升级（P0-1 / P0-2 / P1-2）

**涉及文件：**
- `tests/prompt_template_commands.rs`
- `tests/web_assets.rs`
- `src/ui/style.rs`
- `src/ui/style/lx.rs`
- `src/ui/style/tests.rs`
- `src/ui/right_panel/prompt/tests.rs`
- `src/ui/right_panel/prompt/tests/template_fields.rs`

**步骤：**
- [x] 修复 `tests/prompt_template_commands.rs`（起始行 `addTemplate` 区间断言 `Indexed(22)`、其余保持 `Color::Reset`）与 `tests/web_assets.rs`（`triggered by "/"`），恢复两条集成测试全绿。
- [x] 将 8 个预设字段与 7 个命令名配对升级为固定高对比度 ANSI-256 表（字段 4.54–8.24:1，命令 5.84–7.78:1），并将 `supple_command()` 收敛回 `src/ui/style.rs`。
- [x] 在 `ui::style::tests` 补充 WCAG 2.1 ≥ 4.5:1 对比度、无 truecolor（含 `.fg`/`.bg`）与 `Refactor` / `None` / `supple_command` 互异断言。

#### Task 4.2：`type_query` 字符集收敛与事件/文案守卫（P1-1 / P3-2）

**涉及文件：**
- `src/app/state/todo.rs`
- `src/app/update/todo/tests/type_panel.rs`
- `src/ui/text/tests.rs`
- `src/event/tests/todo.rs`

**步骤：**
- [x] `TodoEdit::type_query` 与 `adopt_type` 引入 `is_valid_type_query_char`（`[A-Za-z0-9_-]`），补齐 `/usr/bin`、`/src/main.rs`、`/api/v1`、行内编辑既有路径不弹出面板、行首 `/b` 插在中文正文前仍可采纳等回归测试。
- [x] 将 `SLASH_PANEL_TITLE` 纳入 `ui::text::tests::user_visible_labels_are_clean_ascii`，在 `event::tests::todo` 补充 `KeyCode::Char('/')` 与 `'@'` 端到端回归测试。

#### Task 4.3：词法越序、`file_diff` 防护与渲染边界回归（P2-1 / P2-2 / P3-2）

**涉及文件：**
- `src/ui/markdown.rs`
- `src/ui/markdown/tests.rs`
- `src/ui/main_content/lx/history/tool/file_diff.rs`
- `src/ui/main_content/lx/history/tool/file_diff/tests.rs`
- `src/ui/right_panel/prompt/tests/template_fields.rs`
- `src/ui/main_content/lx/input/tests.rs`

**步骤：**
- [x] 对齐 `TemplateFieldKind::ALL` 顺序（`Goal` 先于 `Notes`）；`scan_template_start` / `scan_supple_start` 限定头部词扫描在 `{title:` / `「title:` 之前并补单测。
- [x] `file_diff::markdown_spans` 增加 `cursor` 防御钳位并剥离 `token_style.bg = None`，补齐 `.md` diff 模板行防重与防底色泄漏测试。
- [x] 在 `template_fields.rs` 与 `lx/input/tests.rs` 补全命令选区反显、软换行透明续行/色条、窄起始行 `…` 截断透明、自定义 `+++ customSupple` 双行与 `lx::input` 渲染回归测试。

#### Task 4.4：`replace_char_range` 撤销修复（P3-1）

**涉及文件：**
- `src/app/overlay/text_input.rs`
- `src/app/overlay/tests.rs`
- `src/app/state/todo.rs`
- `src/app/update/todo/tests/type_panel.rs`

**步骤：**
- [x] 新增 `TextInput::replace_char_range`，在修改文本与光标前压入撤销快照；`TodoEdit::adopt_type` 改用该入口。
- [x] 补齐 `text_input_replace_char_range_preserves_original_cursor_for_undo` 与 `undo_after_adopting_slash_before_space_restores_cursor_and_reopens_panel` 单测，确认撤销后恢复 `/` 且 `cursor == 1`、面板重开。

---

### Phase 5：文档同步与精准验证

**步骤：**
- [x] 同步 `docs/standards/tui-design-requirements.md` 的编辑器高亮、例外三、模板块描述与 Todo 面板条目。
- [x] 完善本目录 `design.md` / `task.md` / `review.md` 整改结论与验证数据。
- [x] 执行 `cargo fmt --check`。
- [x] 执行 `cargo clippy --all-targets -- -D warnings`。
- [x] 执行受影响集成测试与单元测试（`prompt_template_commands`、`web_assets`、`ui::style::tests`、`ui::markdown::tests`、`ui::right_panel::prompt::`、`file_diff::tests`、`lx::input::tests`、`type_panel`、`todo::`、`ui::text::tests`、`event::tests::todo`、`app::overlay::tests`）。
- [x] 汇报改动文件、验证结果与残留风险。

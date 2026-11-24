# Prompt 模板字段/命令背景与 Todo `/` 类型面板：设计文档

- 状态：**已合并入 `dev`（合并提交 `2ff7d61b`，特性提交 `39e11a65..c78fb0df`，2026-11-23），Review P0–P3 全部清零，工作树与分支已移除**
- 后续演进（2026-11-24，合并提交 `cf483a88`，特性提交 `0791e0ed..71e15c0d`）：已移除 Part A（8 个预设字段名）与 Part B（`template_command` / `supple_command` 命令名）的背景色，改为透明底仅保留各自 256 色前景与字重，并将 `addTemplate` 前景色由 `Indexed(120)` 调暗为 `Indexed(71)`（`docs/standards/tui-design-requirements.md` 与测试已同步）。
- 关联任务：`docs/feature/prompt-field-bg-todo-slash/task.md`
- 审查报告：`docs/feature/prompt-field-bg-todo-slash/review.md`
- 日期：2026-11-23
- 范围：
  - **Part A**：Prompt 模板块 8 个预设字段名深色背景（`- ` 与 `:`/`：` 结构符保持同前景透明底）
  - **Part B**：`&&&` 模板块与 `+++` 补充块起止行命令名（`xxxTemplate` / 自定义模板名 / `supplement` / 自定义补充块名）高对比度 ANSI-256 前景 + 深底
  - **Part C**：Todo 条目行内编辑类型命令面板触发符由 `@` 切换为 `/`、标题切换为 `/Command`、查询字符集收紧为 `[A-Za-z0-9_-]`、Web 设置页提示文案同步

---

## 0. 背景与代码现状核验

设计前通过 `codegraph` 与 `codebase-memory-mcp` 核验了真实实现，并复用以下既有特性文档的结论：

- `docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/`（编辑器 token 高亮与 Todo 面板的上一轮演进）
- `docs/feature/prompt-template-commands/`（`&&&` 模板块命令词法与命令体系）
- `docs/feature/todo-panel-enhancements/`（Todo 行内编辑与类型体系）

### 0.1 Prompt 编辑器 token 词法现状（初版实现、Review 整改前）

1. **词法与 token 枚举（`src/ui/markdown.rs`）**：
   - `TokenKind` 已含 `TemplateCommand(Option<SlashCommandId>)`、`TemplateTitle`、`SuppleMarker`、`SuppleCommand`、`TemplateField(TemplateFieldKind)`、`TemplateFieldMarker(TemplateFieldKind)`。
   - `TemplateFieldKind` 为 8 个预设字段（`Reference` / `Location` / `Description` / `Reproduction` / `Requirements` / `Expectations` / `Goal` / `Notes`），`TemplateFieldKind::ALL` 为唯一顺序来源（整改前 `Notes` 位于 `Goal` 之前，已修正）。
   - `preset_template_field` 只识别 `- 名称:` / `- 名称：` 这类行；字段名与结构符（`- `、`:`/`：`）已拆成 `TemplateField` 与 `TemplateFieldMarker` 两种 token。
   - 起止行扫描由 `scan_template_start` / `scan_supple_start`（及对应 end 扫描）负责，初版用 `word_spans(line).iter().find(...)` 全行查找命令名与 `--start`。
2. **token → 样式映射（`src/ui/right_panel/prompt/mod.rs` 的 `token_style`）**：prompt 编辑器与 lx 多行输入框共用；`TemplateField` / `TemplateFieldMarker` / `TemplateCommand` / `SuppleCommand` 已各有分支。
3. **配色实现**：
   - `src/ui/style.rs`：`template_command(id)` 现为 ANSI-16 前景 + 深底；`template_field_colors` 为 `(fg, bg)` 单一来源；`template_field` 铺底、`template_field_marker` 只给前景。
   - `src/ui/style/lx.rs`：`supple_command()` 独立实现为 `LightMagenta` on `Indexed(53)`。
   - 现存配色未做 WCAG 校验，且 `Reference`（73 on 23）、`Location`（215 on 94）、`Description`（111 on 24）等组合对比度不足 4.5:1，浅色终端下深底胶囊会发灰。
4. **第三消费方（`src/ui/main_content/lx/history/tool/file_diff.rs` 的 `markdown_spans`）**：`.md` 差异卡片复用 `token_style`，当前未剥离 token 的 `bg`，也未对越序/重叠 token 做游标钳制。

### 0.2 Todo 行内编辑类型面板现状

1. **查询与采纳（`src/app/state/todo.rs`）**：
   - `TodoEdit::type_query()`：文本以首字符开头且光标仍处于首个 token 内（`1..cursor` 无空白）时返回 `Some(query)`。
   - `TodoEdit::adopt_type(entry)`：把行首 `/<query>` 替换为 `<type>: `，光标后若已有一个空格一并吃掉。
2. **面板状态（`src/app/state/todo/type_panel.rs`）**：`TodoTypeTab::{All, BuiltIn, Custom}` 分组、候选过滤、高亮/锚点/视口、`dismissed` 关闭态均由该模块派生。
3. **渲染（`src/ui/right_panel/todo/type_panel.rs`）**：复用 `command_panel`，顶栏 `title: Some(text::SLASH_PANEL_TITLE)`（`/Command`），底栏 `text::TODO_TYPE_PANEL_FOOTER`（`↔ tab · ↑↓ select · ↵ confirm · esc close`）。
4. **输入缓冲（`src/app/overlay/text_input.rs`）**：`push_undo` 在文本实质变动前登记 `(文本, 光标)`；`insert_str` / `set_selection` 等编辑入口负责快照与光标移动顺序。
5. **Web 设置页（`assets/web.html:568`）**：Todo Types 提示文案已为 `Type prefixes triggered by "/" at the start of a Todo item`。

---

## 1. Grill Me 已确认决策汇总

| 编号 | 决策项 | 已确认结论 |
| --- | --- | --- |
| Q1 | 字段背景覆盖范围 | 只为 **8 个预设字段名**铺深色胶囊底，不做任意 `xxx:` 通用高亮，避免正文误伤 |
| Q2 | 结构符是否铺底 | `- `、`:`、`：` 保持与字段名**同前景、透明底**（不加粗），字段标签只由字段名本体承担 |
| Q3 | 命令名铺底范围 | `&&&` 与 `+++` 的**起始行与结束行**命令名都要铺底，命令行与正文其余部分保持透明 |
| Q4 | 对比度与终端兼容 | 全部前景/背景对固定为 ANSI-256，**WCAG 2.1 对比度 ≥ 4.5:1**，明暗终端均可读；不加粗无法达标时命令名允许加粗 |
| Q5 | Todo 触发符 | `/` **完全替代** `@`：`@` 不再触发类型面板；顶栏标题 `/Command`；查询字符集收紧为 `[A-Za-z0-9_-]` |
| Q6 | `.md` 差异卡片防护 | `file_diff::markdown_spans` 必须剥离 token `bg` 并钳制游标，禁止重叠越序 token 造成重复/丢失文本 |

---

## 2. 目标与非目标

### 2.1 目标

1. 模板块 8 个预设字段名在 prompt 编辑器与 lx 多行输入框中呈现可区分的深色胶囊，字段名色相互之间、与既有语义色（黄/青/蓝下划线/`Indexed 208`/`Indexed 218`/`Indexed 141`）均可区分。
2. `- ` 与 `:`/`：` 结构符保留字段前景但不铺底、不加粗，视觉上从属于字段名。
3. `&&&` 模板块与 `+++` 补充块的起止行命令名统一为高对比度 256 色亮前景 + 深底 + 加粗，浅色与深色终端均可读。
4. Prompt 与 lx 输入框共享同一套 token 样式，`.md` 差异卡片复用词法时不得出现底色或文本重叠。
5. Todo 行内编辑仅在行首输入 `/` 且后续字符属于 `[A-Za-z0-9_-]` 时打开类型面板；路径样文本（`/usr/bin`、`/src/main.rs`、`/api/v1`）不误触发，方向键不再被面板劫持。
6. 采纳类型前缀后单步撤销可完整回退，光标回到 `/` 之后并重新打开类型面板。
7. Web 设置页 Todo Types 提示与 TUI 行为一致。

### 2.2 非目标

- 不新增依赖、不引入 truecolor（仍限 ANSI-256/ANSI-16 槽位），不改阅读侧 GitHub Dark 色板。
- 不改变 `&&&` / `+++` 的块体、标题占位符、状态标签、边框色与折叠/复制语义。
- 不改变 Todo 类型配置结构（`config/todo.json`）与内置类型集合。
- 不改动 prompt 的 `@` 文件候选面板、`/` 斜杠命令面板与块命令面板的触发规则。

---

## 3. Part A：Prompt 预设字段词法与配色设计

### 3.1 token 模型

字段名与结构符严格分离，渲染层不得自行推断：

```rust
pub enum TokenKind {
    // ...
    /// 模板块预设字段名（`- Requirements:` 中的 `Requirements`）。
    TemplateField(TemplateFieldKind),
    /// 模板块预设字段结构符（`- ` 与 `:`/`：`）。
    TemplateFieldMarker(TemplateFieldKind),
}
```

- 行首缩进空格不进入任何 token，天然透明。
- `- `（项目符号 + 空格）与 `:`/`：` 均归 `TemplateFieldMarker`；字段名本身归 `TemplateField`。
- 只有命中 `TemplateFieldKind::from_name` 的 8 个预设名称才产出该 token，其余 `xxx:` 保持普通正文。

### 3.2 最终配色表（`src/ui/style.rs` 的 `template_field_colors`）

全部为 ANSI-256 配对，对比度按 WCAG 2.1 相对亮度公式计算，均 ≥ 4.5:1：

| 字段 | 前景 | 背景 | 对比度 |
| --- | --- | --- | --- |
| `Reference` | `Indexed(116)` | `Indexed(23)` | 4.54:1 |
| `Location` | `Indexed(215)` | `Indexed(88)` | 5.69:1 |
| `Description` | `Indexed(111)` | `Indexed(17)` | 8.24:1 |
| `Reproduction` | `Indexed(203)` | `Indexed(52)` | 4.75:1 |
| `Requirements` | `Indexed(114)` | `Indexed(22)` | 4.59:1 |
| `Expectations` | `Indexed(222)` | `Indexed(58)` | 4.91:1 |
| `Goal` | `Indexed(175)` | `Indexed(53)` | 4.83:1 |
| `Notes` | `Indexed(183)` | `Indexed(54)` | 6.24:1 |

样式函数：

```rust
pub fn template_field(kind: TemplateFieldKind) -> Style {
    let (fg, bg) = template_field_colors(kind);
    Style::default().fg(fg).bg(bg) // 不加粗
}

pub fn template_field_marker(kind: TemplateFieldKind) -> Style {
    let (fg, _) = template_field_colors(kind);
    Style::default().fg(fg) // 同前景，bg: None
}
```

### 3.3 渲染与选区规则

- 字段名与结构符**都不加粗**；字段名靠色相 + 深底区分，结构符只保留色相。
- 选区高亮沿用编辑器统一路径（`Modifier::REVERSED`）：反显只翻转单元格前景/背景，不参与 `template_field_colors` 决策，也不得把胶囊底色透传到未选中区域。
- 换行后字段名胶囊不跨行：token 以单行区间为单位，续行按普通正文着色。
- 左右两侧消费方（prompt 编辑器、lx 多行输入框）共用 `token_style`，任一方的 `TemplateField` / `TemplateFieldMarker` 分支改动必须同时被 `ui::style::tests` 的对比度与色相分离断言覆盖。

---

## 4. Part B：&&& / +++ 起止行命令名配色与词法安全

### 4.1 统一样式入口

`template_command`（`&&&`，含自定义模板名）与 `supple_command`（`+++`，含自定义补充块名）**统一收敛到 `src/ui/style.rs`**，语义为：固定 ANSI-256 亮色前景 + 同色系暗色背景 + `BOLD`。起始行与结束行使用同一函数，不因块状态（todo/in_progress/done）变化。

| 命令 | 前景 | 背景 | 对比度 |
| --- | --- | --- | --- |
| `Add` | `Indexed(120)` | `Indexed(22)` | 6.33:1 |
| `Bug` | `Indexed(210)` | `Indexed(52)` | 6.10:1 |
| `Refactor` | `Indexed(213)` | `Indexed(53)` | 6.15:1 |
| `Common` | `Indexed(75)` | `Indexed(17)` | 7.78:1 |
| `Style` | `Indexed(183)` | `Indexed(54)` | 6.24:1 |
| `None`（自定义模板名） | `Indexed(159)` | `Indexed(23)` | 6.63:1 |
| `supple_command` | `Indexed(219)` | `Indexed(89)` | 5.84:1 |

约束：

- 全部 ≥ 4.5:1，浅色（白底）与深色终端均满足可读性。
- `Refactor`(213 on 53)、`None`(159 on 23)、`supple_command`(219 on 89) 三者在色相/明度上必须两两可区分，`None` 不得复用 `Refactor` 的配对。
- 命令名保持加粗；块体、`&&&`/`+++` 边框、`--start`/`--end`、状态词与 `{id:}`/`{wt:}` 元数据仍走 `template_marker` / `supple_marker`（`muted()` 或既有固定色），不铺底。

### 4.2 词法越序防护

1. **头部词扫描边界**：`scan_template_start` / `scan_supple_start` 查找命令名时必须限制在标题占位符之前的头部词区间。命令名之后出现 `{title: …}` / `「title: …` 等标题结构时，若全行 `find` 会把标题内同名词（如 `Bug`）也标成命令色并与标题 token 区间重叠。实现上先确定标题起点（`&&&` 认 `{title:`；`+++` 认 `{title:` 或 `「title:`），再只在 `line[..title_start]` 的词 span 中匹配命令名与 `--start`。
2. **token 区间不重叠**：扫描结果按区间起点单调递增，一旦命中命令名即从后续匹配中排除该 span，避免同一区间被多条 `push` 覆盖。
3. **`file_diff::markdown_spans` 防御**：
   - `start = token.range.start.min(text.len())`、`end = token.range.end.min(text.len())`，`start >= end` 直接跳过；
   - 游标只前进不后退：`cursor = cursor.max(end)`，gap 取 `text[cursor..start]`，越序 token 不得回卷；
   - 输出 span 前对样式执行 `style.bg = None`（剥离胶囊底色），`.md` 差异卡片只保留前景色，禁止整行铺底。
4. **测试**：覆盖“命令名后紧跟 `{title: Bug}`”“标题内含命令词”“自定义模板名 = `Refactor` 单词”等场景，断言 token 区间有序、无重叠、无丢字。

---

## 5. Part C：Todo 类型命令面板 `/` 触发与交互边界

### 5.1 触发与查询字符集

`TodoEdit::type_query()` 与 `adopt_type()` 的门槛从“首字符 `/` + 首个 token 内”收紧为：

```rust
fn is_valid_type_query_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

pub fn type_query(&self) -> Option<String> {
    let characters: Vec<char> = self.input.text().chars().collect();
    if characters.first() != Some(&'/') {
        return None;
    }
    let cursor = self.input.cursor().min(characters.len());
    if cursor < 1 || !characters[1..cursor].iter().all(|ch| is_valid_type_query_char(*ch)) {
        return None;
    }
    Some(characters[1..cursor].iter().collect())
}
```

- 允许字符集：`[A-Za-z0-9_-]`，不含空白、标点与路径分隔符。
- `adopt_type` 使用同一守卫，避免“已离开查询态但仍能采纳”的不一致。
- 空查询（仅 `/`）仍打开面板（列出全部类型，支持 `All / Built-in / Custom` 分组）。

### 5.2 误触发与按键劫持边界

| 输入 | 行为 | 原因 |
| --- | --- | --- |
| `/` | 打开面板 | 空查询 |
| `/bug` | 打开并过滤 | 全为允许字符 |
| `/usr/bin` | **不打开** | 第二个 `/` 不在字符集 |
| `/src/main.rs` | **不打开** | `/` 与 `.` 均越界 |
| `/api/v1` | **不打开** | `/` 越界 |
| `@bug` | **不打开** | `@` 不再触发（`@` 保留给其他语义） |
| 正文中间的 `foo/bug` | 不打开 | 只认行首 `/` |

面板关闭后方向键恢复行内编辑语义；面板打开时才由面板接管 `↑/↓`/`←/→`，杜绝路径文本导致的“方向键失灵”。

### 5.3 采纳后的撤销语义

`adopt_type` 统一走 `TextInput::replace_char_range(start, end, replacement)`：

1. 校验光标状态与目标长度（不超过 `MAX_TODO_TEXT_CHARS`）；
2. **先**调用 `push_undo()` 登记 `(原文, 原光标)`；
3. 再替换 `0..replace_end` 为 `<type>: `（`replace_end` 在光标处已有空格时包含该空格）；
4. 光标落到前缀之后，重置 `type_panel`。

撤销被采纳的前缀时，快照里的光标为采纳前位置（例如 `/` 后的 `1`），文本恢复为 `/`，`type_query()` 重新命中并**自动重开面板**——此前“吞掉尾随空格 + 光标错位”会让撤销后面板不再出现，属于必须修复的回归。

### 5.4 标题与 Web 文案

- 面板顶栏标题固定 `text::SLASH_PANEL_TITLE`（`/Command`），与 prompt 斜杠命令面板同款，不再使用 `@Command`。
- 底栏保持 `↔ tab · ↑↓ select · ↵ confirm · esc close`，Tab 循环 `All / Built-in / Custom`，`Enter`/`Tab`/鼠标点击采纳为 `<type>: `。
- `assets/web.html:568` 的 Todo Types 提示为 `Type prefixes triggered by "/" at the start of a Todo item`，与 `/` 触发一致。

---

## 6. 受影响文件与测试验证矩阵

### 6.1 生产代码

| 文件 | 改动 |
| --- | --- |
| `src/ui/style.rs` | `template_field_colors` 换为最终 8 组高对比度配对；`template_command` 改用固定 256 色 + 加粗；`supple_command` 从 `style/lx.rs` 收敛至此并统一配色 |
| `src/ui/style/lx.rs` | 移除独立 `supple_command` 实现（唯一实现落 `style.rs`，经 `pub use lx::*` 保持 `style::supple_command` 调用路径） |
| `src/ui/markdown.rs` | `scan_template_start` / `scan_supple_start` 限制头部词扫描边界，排除标题区间 |
| `src/ui/main_content/lx/history/tool/file_diff.rs` | `markdown_spans` 钳制游标、跳过空区间、剥离 token `bg` |
| `src/app/state/todo.rs` | `type_query` / `adopt_type` 统一 `/` 查询并把字符集收紧为 `[A-Za-z0-9_-]`；`adopt_type` 改调 `TextInput::replace_char_range` 保证单步撤销还原光标 |
| `src/app/state/todo/type_panel.rs` | 面板开关与过滤沿用新查询口径，空查询列全量 |
| `src/app/overlay/text_input.rs` | 新增 `replace_char_range(start, end, replacement)`，先压撤销快照再替换区间与移动光标 |
| `src/app/update/todo.rs` / `key.rs` | `/` 触发联动同步与类型面板键盘路由更新 |
| `src/ui/right_panel/todo/type_panel.rs` | 标题使用 `text::SLASH_PANEL_TITLE`，无 `@` 残留 |
| `assets/web.html` | Todo Types 提示同步为 `triggered by "/"` |

### 6.2 验证矩阵

| 范围 | 测试/命令 | 断言 |
| --- | --- | --- |
| 字段配色 | `src/ui/style/tests.rs` | 8 组配对 WCAG 2.1 ≥ 4.5:1、无 truecolor，且与既有语义色不重复 |
| 字段词法 | `src/ui/markdown/tests.rs` | `TemplateField` / `TemplateFieldMarker` 区间、`- ` 与 `:`/`：` 分离、非预设名称不命中 |
| 命令配色 | `src/ui/style/tests.rs` | `Add/Bug/Refactor/Common/Style/None/supple_command` 互异、≥ 4.5:1、`BOLD` |
| 命令词法 | `src/ui/markdown/tests.rs` | 起止行命令名 token 有序不重叠；`{title: --start }` 内 `--start` 不误染 |
| 编辑器渲染 | `src/ui/right_panel/prompt/tests/template_fields.rs`、`tests/prompt_template_commands.rs`、`src/ui/main_content/lx/input/tests.rs` | 字段与命令双行底色、选区反显、软换行/窄截断透明、lx 输入框渲染无底色泄漏 |
| 差异卡片 | `src/ui/main_content/lx/history/tool/file_diff/tests.rs` | `.md` 分段无胶囊底色、无丢字/重复，越序 token 不回卷 |
| Todo 触发 | `src/app/update/todo/tests/type_panel.rs`、`src/event/tests/todo.rs` | `/` 打开、`/usr/bin` / `/src/main.rs` / `/api/v1` 与 `@` 不打开、方向键与 `Esc` 不被劫持 |
| 撤销 | `src/app/overlay/tests.rs`、`src/app/update/todo/tests/type_panel.rs` | 采纳吃掉尾随空格后撤销恢复 `/` 与 `cursor == 1`，面板重开 |
| 面板渲染与文案 | `src/ui/right_panel/todo/tests/type_panel.rs`、`src/ui/text/tests.rs` | 标题 `/Command`、纯 ASCII 文案、三 Tab 分组、采纳结果 `<type>: ` |
| Web 契约 | `tests/web_assets.rs` | `assets/web.html:568` 提示文案为 `triggered by "/"` |

统一校验：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`，并按影响面执行 `tests/prompt_template_commands`、`tests/web_assets` 及 `ui::style::tests` / `ui::markdown::tests` / `ui::right_panel::prompt::` / `file_diff::tests` / `lx::input::tests` / `type_panel` / `todo::` / `ui::text::tests` / `event::tests::todo` / `app::overlay::tests`。

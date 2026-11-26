# lx 与 Prompt 输入框粘贴行数阈值、自定义粘贴/选区右键菜单及折叠首行缩进对齐：执行任务清单

> 状态：**已完成并合并到 `dev`**（原开发分支 `feat/paste-threshold-custom-menu-and-indent` 与对应 worktree 已删除）
>
> 关联文档：
> - 设计方案：`docs/feature/paste-threshold-custom-menu-and-indent/design.md`
> - 代码评审：`docs/feature/paste-threshold-custom-menu-and-indent/review.md`
> - 项目规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`

---

## Task 1：配置模型与 `settings.json` 持久化（`src/config/`）

**目标**：建立粘贴阈值与自定义粘贴/选区菜单项的数据结构、调色板、校验规则及 `settings.json` 读写。

- [x] 新建 `src/config/paste.rs`：
  - 定义 `DEFAULT_PASTE_LINE_THRESHOLD = 5`、`MIN_PASTE_LINE_THRESHOLD = 1`、`MAX_PASTE_LINE_THRESHOLD = 99`、`MAX_CUSTOM_PASTE_ITEM_NAME_LEN = 24`、`MAX_CUSTOM_PASTE_ITEMS = 30`、`RESERVED_PASTE_NAMES`。
  - 定义 `PasteItemColor`（10 色枚举，含 `ALL` / `as_str` / `label` / `hex` / `FromStr`）。
  - 定义 `BuiltinPasteItem` 与 `BUILTIN_PASTE_ITEMS`（`text/Yellow`、`code/Cyan`、`log/Green`）。
  - 定义 `CustomPasteItem { name, color }`（含 `#[serde(deny_unknown_fields)]`）与 `PasteConfig { line_threshold, custom_items }`。
  - 实现 `is_valid_paste_item_name`、`is_valid_custom_paste_item_name`、`validate_paste_config`、`normalize_custom_paste_items`。
- [x] 在 `src/config/mod.rs` 注册 `pub mod paste;`：
  - `Config` 新增 `paste_line_threshold: usize`（默认 `5`）与 `paste_custom_items: Vec<CustomPasteItem>`（默认 `[]`）。
  - 新增 `Config::paste_config(&self) -> PasteConfig`。
  - `Config::validate()` 接入 `validate_paste_config`。
  - 更新 `Config::to_json()` 与 `Config::from_json()`，支持读写新字段并兼容缺少新字段的旧 `settings.json`。
- [x] 补齐 `src/config/paste.rs` 内联测试及 `src/config/tests.rs` 单测：
  - 默认值（5 行、空自定义列表）、旧 JSON 兼容、非法阈值（0 / 100）、非法名称（大写/超长/含空格/与内置或报告重名/重复项）校验。

**验收**：`cargo test config::` 全绿。

---

## Task 2：动态 `FoldedKind` 与通用 `<pasted-<name>>` 编解码（`src/app/paste/folded.rs`）

**目标**：让折叠 token 编解码、转义、投影与稳定哈希原生支持自定义名称，且已删除自定义项仍可安全解析。

- [x] `src/app/paste/folded.rs`：
  - `FoldedKind` 新增 `Custom(String)`（移除 `Copy`，保留 `Clone, PartialEq, Eq, Hash`）。
  - 更新 `tag_name(&self) -> Cow<'static, str>`、`chip_word(&self) -> &str`、`is_report(&self)`，新增 `FoldedKind::from_name(&str) -> Option<Self>`。
  - 更新 `encode_kind(&FoldedKind, &str)` 与 `encode_report(&FoldedKind, &str, &str)`。
  - 更新 `try_parse_token`：优先解析报告标签，其次通用解析 `<pasted-<name> lines="<n>">...</pasted-<name>>`（含同名未闭合防护）。
  - 更新 `escape_body` / `unescape_body`：改用 `starts_with_close_tag_suffix` 语法匹配 `/pasted-<valid-name>>`。
  - 更新 `compute_id`：内置 0..=4 保持原哈希字节序不变，`Custom(name)` 写入判别字节 `5` + `name` 字节。
  - 适配 `SegmentKind::Chip`、`ChipHit` 及 `Projection` 中因 `FoldedKind` 去掉 `Copy` 引起的借用/克隆。
- [x] 适配全库 `FoldedKind` 既有调用点（`src/app/prompt/folded.rs`、`src/app/state/lx/folded.rs`、`src/app/update/chat/`、`src/ui/main_content/lx/history/`）。
- [x] 补充 `src/app/paste/folded/tests.rs` 单测：
  - 自定义类型（如 `sql`、`my-tag_1`）编解码往返、围栏内忽略、正文含闭合标签转义/反转义、未闭合拒绝、FNV-1a 稳定性、内置类型哈希回归。

**验收**：`cargo test app::paste::folded` 全绿。

---

## Task 3：粘贴行数阈值、多行粘贴续行缩进与动态粘贴面板（`src/app/paste/text.rs`、`src/app/prompt/wrap.rs`、`src/event/paste.rs`、`src/ui/`）

**目标**：接入行数阈值（默认 5 行）、多行纯文本/`Paste raw` 续行缩进对齐与动态自定义面板项（含溢出滚轮滚动）。

- [x] `src/app/paste/text.rs`：
  - `text_paste_candidate(raw: &str, min_lines: usize) -> Option<TextPasteCandidate>`：当 `line_count < min_lines.max(1)` 时返回 `None`。
  - `TextPasteAction` 重构为 `Raw | Fold(FoldedKind)`，提供 `folded_kind(&self)` 与 `label(&self) -> Cow<'static, str>`。
  - `TextPastePanel` 增加 `pub actions: Vec<TextPasteAction>` 与 `viewport: Option<usize>`，`new` 接收 `custom_names: &[String]`；`disabled_mask(&self) -> Vec<bool>`；支持 `scroll(delta, base, visible)` 与键盘移动自动复位。
- [x] `AppState` 接入 `PasteConfig`：
  - `src/app/state.rs`：`AppState` 新增 `pub paste_config: crate::config::paste::PasteConfig`，在初始化时由 `config.paste_config()` 填充。
- [x] `src/app/prompt/wrap.rs`、`src/app/prompt/folded.rs`、`src/app/state/lx/folded.rs` 与 `src/event/paste.rs`：
  - 新增 `paste_continuation_indent(raw_buffer, insert_at)`（基于折叠投影避免芯片 XML 产生幽灵空格，代码围栏内返回 `0`）与 `indent_pasted_lines(text, indent)`（第 2 行起非空行补齐缩进，保留相对缩进）。
  - `handle_terminal_paste`、`handle_lx_paste`（含 `shell_mode() || is_plain()` 守卫与 `paste_anchor` 单格词/行选区兼容）及 `Prompt`/`Lx` 的 `text_paste_confirm(Raw)` 统一接入阈值、自定义项与多行粘贴续行缩进。
- [x] 粘贴面板渲染与滚轮：
  - `src/ui/main_content/lx/panels.rs::text_paste_panel_rows` 与 `src/ui/right_panel/prompt/panels.rs::text_paste_panel_data` 遍历 `panel.actions` 并透传 `window_start: panel.viewport()`；`src/event/mouse/wheel.rs` 接入滚轮滚动。
- [x] 更新并补充 `src/app/paste/text/tests.rs`、`src/app/prompt/wrap/tests.rs`、`src/event/paste.rs`、`src/event/tests/{focus_and_paste,lx_ask_task,lx_view}.rs`、`src/app/prompt/tests/paste_folded.rs`、`src/app/state/lx/tests/paste_folded.rs` 单测：
  - 1~4 行（默认阈值 5）直接原文插入、5 行弹出面板；自定义阈值生效；`- text\n  - ` 粘贴 `11111111\n  22222` 产出 `- text\n  - 11111111\n      22222`；折叠芯片后粘贴无幽灵空格；自定义项排序、键盘移动、鼠标滚轮与确认折叠。

**验收**：`cargo test app::paste::text`、`cargo test event::paste` 通过。

---

## Task 4：动态选区右键菜单与芯片配色（`src/app/overlay.rs`、`src/app/update/menu/paste.rs`、`src/ui/`）

**目标**：自定义项同步出现在 Prompt 与 lx 输入框的选中文字右键菜单，并按配置色板渲染芯片与展开底色（已删除项优雅回退灰底）。

- [x] `src/app/overlay.rs`：
  - `OverlayTarget::PromptSelectionWrap` 与 `LxSelectionWrap` 新增 `custom_names: Vec<String>`。
  - `MenuCommand` 新增 `WrapAsCustom(usize)`（保持 `MenuCommand: Copy`）。
- [x] `src/app/update/menu/paste.rs`：
  - `open_prompt_selection_wrap_menu` / `open_lx_selection_wrap_menu` 从 `state.paste_config.custom_items` 填充 `custom_names` 与 `WrapAsCustom(idx)` 命令。
  - `activate_paste_menu` / `wrap_kind` 解析 `WrapAsCustom(idx)` 并包裹为 `FoldedKind::Custom(name)`。
- [x] `src/ui/overlay/menu.rs`：
  - `menu_labels` 返回 `Vec<Cow<'static, str>>`，为 `WrapAsCustom(idx)` 输出 `Fold as <name>`。
- [x] `src/ui/style.rs` 与渲染链路：
  - 新增 `pasted_chip_with(kind, custom_items)` 与 `pasted_bg_with(kind, custom_items)`，保留 `pasted_chip` / `pasted_bg` 兼容入口；未命中的自定义项回退 `(Color::Indexed(250), Color::Indexed(238))`。
  - `src/ui/right_panel/prompt/mod.rs`、`src/ui/main_content/lx/input.rs`、`src/ui/main_content/lx/history/paint.rs` 透传 `&state.paste_config.custom_items`。
- [x] 补充 `src/event/tests/paste_menu.rs`、`src/ui/overlay/tests.rs`、`src/ui/style/tests.rs` 单测：
  - 选区右键菜单包含内置 + 自定义项；点击自定义项正确生成 `<pasted-<name> lines="N">...</pasted-<name>>`；自定义色板着色与删除后默认灰底回退。

**验收**：`cargo test event::tests::paste_menu`、`cargo test ui::style`、`cargo test ui::overlay` 通过。

---

## Task 5：折叠展开文字首行缩进对齐（`src/app/prompt/`、`src/app/state/lx/`、`src/ui/`）

**目标**：展开折叠块的多行内容及软折续行在 Prompt 与 lx 输入框中统一对齐首行缩进（前导空格 + 列表标记宽度），窄窗自动降级。

- [x] `src/app/prompt/wrap.rs`：
  - 新增 `leading_space_width(segment: &str) -> usize`。
  - 新增 `line_base_indent(segment: &str, row_width: usize, allow_list: bool) -> u16`（列表标记优先，否则前导空格；超过 `row_width / 2` 或剩余不足 `MIN_CONT_WIDTH` 降级为 `0`）。
  - 新增 `wrap_indented_segment(line_start, segment, row_width, indent) -> Vec<WrappedSlice>`（首片与所有软折续片统一带 `hang = indent`）。
- [x] `src/app/prompt/viewport.rs::visual_rows`：
  - 跟踪当前展开芯片的 `active_chip_indent`（基于首行 `line_base_indent`）。
  - 展开芯片后续行调用 `wrap_indented_segment`。
  - 首行若包含芯片且有纯空格缩进（非列表、非围栏、非块边行），其软折续行同样应用 `line_base_indent`。
- [x] `src/app/state/lx/folded.rs::visual_rows`：
  - 在 `rich_wrap` 分支应用完全相同的 `active_chip_indent` 与 `wrap_indented_segment` 逻辑。
- [x] 核查并补充边界测试：
  - `src/app/prompt/wrap/tests.rs`：`line_base_indent`（列表、纯空格、无缩进、窄窗降级）与 `wrap_indented_segment`（多行、超宽软折、空行、CJK 宽字符）。
  - `src/ui/right_panel/prompt/tests/paste_folded.rs`：列表项内与纯空格缩进行内展开折叠块，验证后续行绘制起始列、`pasted_bg` 边界、光标定位、点击收起命中（缩进留白不命中、文字区命中）及模板块内缩进叠加。
  - `src/ui/main_content/lx/input/tests.rs` & `src/app/state/lx/tests/paste_folded.rs`：lx 输入框同等验证（绘制列、点击命中、预览选区、上下移动光标）。

**验收**：`cargo test app::prompt::wrap`、`cargo test paste_folded`、`cargo test ui::main_content::lx::input` 全绿。

---

## Task 6：Web 设置服务、前端页面与 TUI 热重载（`src/settings/service/`、`assets/`、`src/event/`）

**目标**：在 `Settings → General` 提供可视化配置界面，支持保存后 TUI 热生效。

- [x] `src/settings/service/handlers.rs`：
  - `state_json` / `config_json` 输出 `paste_line_threshold`、`paste_custom_items` 及顶层 `paste_meta`（`builtins`、`palette`、阈值与数量上限）。
  - `put_config` / `config_from_json` 解析并校验 `paste_line_threshold` 与 `paste_custom_items`，落盘 `settings.json` 并发送 `SettingsEvent::ConfigChanged(config)`。
- [x] TUI 热重载接入：
  - `src/event/inventory.rs::drain_settings_events`：`ConfigChanged(updated)` 同步 `state.paste_config = updated.paste_config()`。
  - `src/event/config_reload/mod.rs::reload_settings`：磁盘重载后同步更新 `state.paste_config`。
  - `src/event/standalone.rs`：独立 `lx` 模式启动与 `ConfigChanged` 同步 `state.paste_config`。
- [x] `assets/web.html`：
  - 在 `#view-general` 的 `Layout` 下方新增 `Paste & Selection Menu` `<fieldset>`（行数阈值数字框、Built-in 芯片、Custom 芯片、新增名称输入框 + 调色板 + `Add` 按钮 + 错误提示）。
- [x] `assets/settings_paste.js` & `assets/settings.js` & `src/settings/service/page.rs` & `tests/web_assets.rs`：
  - 将 Paste & Selection Menu 前端逻辑抽离为独立脚本 `assets/settings_paste.js`（路由 `/settings_paste.js`），保持 `assets/settings.js` 行数 <= 1000。
  - 将 `paste_line_threshold`（含提交前有限整数校验）与 `paste_custom_items` 接入 `generalValues()` / `generalDirty()` / `resetGeneral()`（同步清空草稿输入） / `saveGeneral()`。
- [x] `assets/settings.css`：
  - 复用 `.todo-type-*` 样式类，补充 `.paste-menu-group` 等必要微调。
- [x] 补充 `src/settings/service/tests/api.rs`、`src/event/config_reload/tests.rs` 单测：
  - `GET /api/state` 返回 `paste_line_threshold`（默认 5）、`paste_custom_items` 与 `paste_meta`；
  - `PUT /api/config` 合法保存（含与 `web_search` 共存）、非法阈值/`null`/缺失 `color`/未知字段返回 `422`；
  - 磁盘热重载同步 `state.paste_config` 且覆盖 `Paste` 与右键 `Mouse` 事件。

**验收**：`cargo test settings::service`、`cargo test event::config_reload`、`cargo test --test web_assets` 全绿。

---

## Task 7：最终全量校验与代码评审修复

- [x] 运行 `cargo fmt --check`
- [x] 运行 `cargo clippy --all-targets -- -D warnings`
- [x] 完成 `review.md` 全量评审（P0–P3 共 19 项发现）并逐项修复
- [x] 运行全量 `cargo test --lib` 与 `cargo test --test web_assets`
- [x] 核对单文件行数上限（生产代码与前端脚本 <= 1000 行，测试文件 <= 1500 行）与界面文案全英文约束。
- [x] 合并到 `dev`（快进合并、无冲突），并删除开发分支与 worktree 及其隔离开发库。

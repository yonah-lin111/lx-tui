# lx 与 Prompt 输入框粘贴行数阈值、自定义粘贴/选区右键菜单及折叠首行缩进对齐：设计方案

> 状态：**已完成自动化验证与代码评审修复（位于独立 worktree 分支 `feat/paste-threshold-custom-menu-and-indent`），待用户确认是否合并**
>
> 关联文档：
> - 任务清单：`docs/feature/paste-threshold-custom-menu-and-indent/task.md`
> - 代码评审：`docs/feature/paste-threshold-custom-menu-and-indent/review.md`
> - 项目规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`
>
> 适用范围：
> - `src/config/`、`src/settings/service/`、`assets/web.html`、`assets/settings.js`、`assets/settings_paste.js`、`assets/settings.css`（配置模型、Web 设置 API 与前端界面、TUI 热重载）
> - `src/app/paste/`、`src/app/overlay.rs`、`src/app/update/menu/paste.rs`、`src/event/paste.rs`（粘贴阈值、动态自定义 `FoldedKind`、粘贴面板与选区右键菜单）
> - `src/app/prompt/`、`src/app/state/lx/`、`src/ui/right_panel/prompt/`、`src/ui/main_content/lx/`、`src/ui/style.rs`（芯片渲染着色、展开折叠块首行缩进对齐）

---

## 1. 需求背景与已确认边界（Grill Me 结论）

| # | 决策项 | 已确认结论 |
|---|---|---|
| 1 | 粘贴触发行数阈值 | 按 `trim()` 后的**逻辑换行数（`\n` 切分行数）>= 阈值**触发粘贴面板；默认值 **`5`**（1~4 行直接原文粘贴，5 行及以上弹出粘贴面板）；Web 设置页可配置，范围 `1..=99`；单行超长文本不按字符数额外触发；多行纯文本直接粘贴或 `Paste raw` 时，后续非空行自动补齐目标行首缩进（前导空格 + Markdown 列表标记宽度，如 `  - ` 补 4 空格，保留原相对缩进）。 |
| 2 | 自定义 item 行为 | 与内置 `text / code / log` 走同一套折叠机制，**同时出现在粘贴面板与选中文字右键菜单**；包裹格式为 `<pasted-<name> lines="N">...</pasted-<name>>`，渲染为彩色芯片 `[Pasted <name> N lines]`，支持点击展开/收起与右键 `Remove tag`；删除自定义项后，历史已存在的旧标签仍能正常解析为折叠芯片并回退默认灰底样式，不退化为裸 XML。 |
| 3 | 自定义 item 字段与内置项 | 对齐 `Todo Types` 设计：**内置项（`text`、`code`、`log`）只读固定**；自定义项只需配置 **`name`**（`^[a-z][a-z0-9_-]{0,23}$`，禁止与内置及 `subagent-report` / `btw-report` 重名）与 **`color`**（预设 10 色调色板），支持增删；面板文案自动派生为 `Paste <name>`，右键菜单文案自动派生为 `Fold as <name>`，芯片文案自动派生为 `[Pasted <name> N lines]`。 |
| 4 | Web 设置页入口与落盘 | 放在 **Settings → General** 页面中（紧跟 `Layout` 下方）新增 `Paste & Selection Menu` 区块，跟随 General 统一的脏态检测与 `Save / Reset` 动作条；配置持久化到现有的 **`settings.json`**，并经 `SettingsEvent::ConfigChanged` + 磁盘热重载链路在 TUI 中即时生效（无需重启）。 |
| 5 | 折叠文字首行缩进对齐 | 展开折叠块后的后续逻辑行及其软折续行，统一对齐到**芯片所在首行的行首缩进（前导空格 + Markdown 列表标记宽度，如 `  - ` 算 4 列）**；若缩进宽度超过可用宽度的 `1/2`（或剩余宽度不足 `MIN_CONT_WIDTH = 4`），自动降级为 `0`；作用范围为 `lx` 输入框与 `prompt` 输入框。 |

---

## 2. 代码现状与关键痛点（事实核验）

1. **粘贴触发无行数阈值**
   - `src/app/paste/text.rs:44` `text_paste_candidate(raw)` 只要 `trimmed` 非空就返回 `Some(...)`，导致粘贴 1 个词也会弹出粘贴面板。
   - `src/event/paste.rs:42`（Prompt）与 `src/event/paste.rs:110`（lx）直接调用 `text_paste_candidate(&text)`，且未接入任何配置项。
2. **折叠类型与菜单项全硬编码**
   - `src/app/paste/folded.rs:40` `FoldedKind` 为静态 5 变体枚举（`Text | Code | Log | SubagentReport | BtwReport`），`try_parse_token` / `escape_body` / `unescape_body` 只认静态 5 种标签。
   - `src/app/paste/text.rs:8` `TextPasteAction` 为固定 4 项数组 `[Raw, Text, Code, Log]`，`disabled_mask()` 返回 `[bool; 4]`。
   - `src/app/update/menu/paste.rs:33,73` 右键选区菜单固定写入 `[WrapAsText, WrapAsCode, WrapAsLog]`；`src/ui/overlay/menu.rs:124` `menu_labels` 返回 `Vec<&'static str>`。
   - `src/ui/style.rs:605,618` `pasted_chip` / `pasted_bg` 硬编码 5 种配色。
   - `AppState` 当前不持有 `PasteConfig`，配置仅停留在事件循环局部变量 `config: Config` 中。
3. **展开折叠块后续行无缩进对齐**
   - `src/app/prompt/viewport.rs:47-62` 与 `src/app/state/lx/folded.rs:315-321` 在检测到 `in_expanded_chip == true` 时，显式把 `allow_list = false`、`word_wrap = false`，导致 `list_wrap_meta` 返回 `hang = 0`，展开块第 2 行起全部顶到第 0 列。
   - 若首行是纯空格缩进（非列表，例如 `    [Pasted code 3 lines]`），首行软折与后续行也均无缩进继承。

---

## 3. 详细设计

### 3.1 配置模型与持久化（`src/config/paste.rs` & `src/config/mod.rs`）

新建 `src/config/paste.rs`，集中管理粘贴阈值、内置项元数据、调色板及自定义项校验（避免把 `src/config/mod.rs` 撑大）。

#### 关键数据结构

```rust
// src/config/paste.rs

pub const DEFAULT_PASTE_LINE_THRESHOLD: usize = 5;
pub const MIN_PASTE_LINE_THRESHOLD: usize = 1;
pub const MAX_PASTE_LINE_THRESHOLD: usize = 99;
pub const MAX_CUSTOM_PASTE_ITEM_NAME_LEN: usize = 24;
pub const MAX_CUSTOM_PASTE_ITEMS: usize = 30;

/// 保留名称：内置折叠类型与报告类型，禁止自定义项重名。
pub const RESERVED_PASTE_NAMES: [&str; 5] = [
    "text",
    "code",
    "log",
    "subagent-report",
    "btw-report",
];

/// 自定义粘贴/折叠芯片调色板（同时定义 TUI 前景/背景色与 Web 色值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PasteItemColor {
    #[default]
    Purple,
    Blue,
    Orange,
    Red,
    Pink,
    Teal,
    Indigo,
    Yellow,
    Cyan,
    Green,
}

impl PasteItemColor {
    pub const ALL: &'static [Self] = &[
        Self::Purple,
        Self::Blue,
        Self::Orange,
        Self::Red,
        Self::Pink,
        Self::Teal,
        Self::Indigo,
        Self::Yellow,
        Self::Cyan,
        Self::Green,
    ];

    pub const fn as_str(self) -> &'static str { /* ... */ }
    pub const fn label(self) -> &'static str { /* ... */ }
    pub const fn hex(self) -> &'static str { /* ... */ }

    /// 终端前景/背景配色由 `src/ui/style.rs::paste_item_color_pair` 统一映射为 `ratatui::Color`：
    /// - Yellow: (Yellow, 236), Cyan: (Cyan, 23), Green: (LightGreen, 22)
    /// - Purple: (LightMagenta, 53), Blue: (LightBlue, 17), Orange: (214, 52)
    /// - Red: (LightRed, 52), Pink: (212, 89), Teal: (43, 23), Indigo: (147, 17)
}

/// 内置只读项描述（供 Web 设置页展示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinPasteItem {
    pub name: &'static str,
    pub color: PasteItemColor,
}

pub const BUILTIN_PASTE_ITEMS: [BuiltinPasteItem; 3] = [
    BuiltinPasteItem { name: "text", color: PasteItemColor::Yellow },
    BuiltinPasteItem { name: "code", color: PasteItemColor::Cyan },
    BuiltinPasteItem { name: "log", color: PasteItemColor::Green },
];

/// 用户自定义的折叠粘贴/选区右键菜单项。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomPasteItem {
    pub name: String,
    #[serde(default)]
    pub color: PasteItemColor,
}

/// 注入到 `AppState` 的只读快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteConfig {
    pub line_threshold: usize,
    pub custom_items: Vec<CustomPasteItem>,
}

impl Default for PasteConfig {
    fn default() -> Self {
        Self {
            line_threshold: DEFAULT_PASTE_LINE_THRESHOLD,
            custom_items: Vec::new(),
        }
    }
}
```

#### 名称校验规则（前后端与解析器三方同源）

```rust
/// 校验 `<pasted-<name>>` 中的 `<name>` 合法性：
/// 1..=24 字节，首字节为 ASCII 小写字母 `a..=z`，其余为 `a..=z` / `0..=9` / `-` / `_`。
pub fn is_valid_paste_item_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_CUSTOM_PASTE_ITEM_NAME_LEN {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

/// 自定义项额外禁止与 `RESERVED_PASTE_NAMES` 冲突。
pub fn is_valid_custom_paste_item_name(name: &str) -> bool {
    is_valid_paste_item_name(name) && !RESERVED_PASTE_NAMES.contains(&name)
}
```

#### `Config`（`src/config/mod.rs`）扩展

- 新增字段：
  - `pub paste_line_threshold: usize`（默认 `DEFAULT_PASTE_LINE_THRESHOLD = 5`）
  - `pub paste_custom_items: Vec<CustomPasteItem>`（默认 `Vec::new()`）
- 新增方法：`pub fn paste_config(&self) -> PasteConfig`
- `Config::validate()`：校验 `paste_line_threshold` 在 `1..=99`，校验 `paste_custom_items` 数量不超过 `30`、每项 `is_valid_custom_paste_item_name` 且无重复。
- `Config::to_json()`：在现有字段后追加输出 `"paste_line_threshold"` 与 `"paste_custom_items"`（`serde_json::to_string` 序列化数组，保持整体 2 空格缩进风格）。
- `Config::from_json()`：使用 `serde_json::from_str::<serde_json::Value>`（或保持向后兼容的宽松解析：旧 `settings.json` 缺少这两个键时自动落默认值，未知键继续忽略）。

---

### 3.2 动态 `FoldedKind` 与通用 `<pasted-<name>>` 解析（`src/app/paste/folded.rs`）

#### 枚举演进

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FoldedKind {
    Text,
    Code,
    Log,
    SubagentReport,
    BtwReport,
    /// 用户自定义的折叠类型（如 `sql`、`diff`）；即使配置删除后仍可解析并渲染。
    Custom(String),
}
```

关键方法变更：
- `tag_name(&self) -> Cow<'static, str>`：`Custom(name)` 返回 `Cow::Owned(format!("pasted-{name}"))`。
- `chip_word(&self) -> &str`：`Custom(name)` 返回 `name.as_str()`。
- `is_report(&self) -> bool`：`matches!(self, Self::SubagentReport | Self::BtwReport)`。
- `from_name(name: &str) -> Option<Self>`：`"text"`/`"code"`/`"log"` 映射到内置，其余合法名称映射 `Custom(name.to_string())`（拒绝 `"subagent-report"`/`"btw-report"`，这两者只走带 `source=` 的报告路径）。

#### 通用解析器 `try_parse_token`

```rust
fn try_parse_token(text: &str, start: usize) -> Option<FoldedToken> {
    let slice = &text[start..];
    if !slice.starts_with("<pasted-") {
        return None;
    }

    // 1) 优先匹配带 source="..." 的报告类型（保持既有逻辑完全不变）
    if let Some(tok) = try_parse_report_token(text, start) {
        return Some(tok);
    }

    // 2) 通用普通/自定义标签：`<pasted-<name> lines="<digits>">...</pasted-<name>>`
    let after_prefix = &slice["<pasted-".len()..];
    let space_pos = after_prefix.find(" lines=\"")?;
    let name = &after_prefix[..space_pos];
    let kind = FoldedKind::from_name(name)?;

    let digits_start = start + "<pasted-".len() + space_pos + " lines=\"".len();
    let digits_slice = &text[digits_start..];
    let digit_len = digits_slice.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
    let line_count: usize = digits_slice[..digit_len].parse().ok()?;
    if line_count == 0 || !digits_slice[digit_len..].starts_with("\">") {
        return None;
    }

    let body_start = digits_start + digit_len + 2;
    let close_tag = format!("</pasted-{name}>");
    let body_rel_end = text[body_start..].find(&close_tag)?;
    let body_end = body_start + body_rel_end;
    if body_end <= body_start {
        return None;
    }

    let raw_body = &text[body_start..body_end];
    if raw_body.len() > MAX_FOLDED_BYTES * 2 {
        return None;
    }
    // 未闭合防护：比较正文内同名开标签与转义闭合标签数量
    let open_needle = format!("<pasted-{name} ");
    let escaped_close = format!("<\\/pasted-{name}>");
    if raw_body.contains(&open_needle)
        && raw_body.matches(&open_needle).count() > raw_body.matches(&escaped_close).count()
    {
        return None;
    }

    let body = unescape_body(raw_body);
    if body.is_empty() {
        return None;
    }
    let id = compute_id(&kind, None, line_count, &body);
    Some(FoldedToken {
        range: start..body_end + close_tag.len(),
        kind,
        source: None,
        line_count,
        body,
        id,
    })
}
```

#### 通用闭合标签转义 `starts_with_close_tag_suffix`

把原先静态数组 `CLOSE_TAG_SUFFIXES` 替换为语法判定函数，自动覆盖所有内置与自定义标签（包括已被用户删除的历史自定义标签），并将前瞻扫描窗口限定在 `MAX_CUSTOM_PASTE_ITEM_NAME_LEN + 1` 字节以内以避免畸形输入 $O(N^2)$ 退化：

```rust
/// 判定 `rest` 是否以 `/pasted-<valid-name>>` 开头。
fn starts_with_close_tag_suffix(rest: &str) -> bool {
    let Some(after) = rest.strip_prefix("/pasted-") else {
        return false;
    };
    let Some(gt) = after.find('>') else {
        return false;
    };
    crate::config::paste::is_valid_paste_item_name(&after[..gt])
}
```

#### FNV-1a `compute_id` 兼容

```rust
let kind_byte: u8 = match kind {
    FoldedKind::Text => 0,
    FoldedKind::Code => 1,
    FoldedKind::Log => 2,
    FoldedKind::SubagentReport => 3,
    FoldedKind::BtwReport => 4,
    FoldedKind::Custom(_) => 5,
};
// Built-in 0..=4 哈希字节序列与现状完全一致；Custom 额外混入 name.as_bytes() + 0xff。
```

---

### 3.3 粘贴行数阈值与动态粘贴面板（`src/app/paste/text.rs` & `src/event/paste.rs`）

#### 1. 阈值检测

```rust
// src/app/paste/text.rs
pub fn text_paste_candidate(raw: &str, min_lines: usize) -> Option<TextPasteCandidate> {
    let full_text = crate::app::prompt::text::sanitize(raw);
    let trimmed = full_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let line_count = trimmed.split('\n').count();
    if line_count < min_lines.max(1) {
        return None;
    }
    let too_large = trimmed.len() > MAX_FOLDED_BYTES;
    Some(TextPasteCandidate {
        content: trimmed.to_string(),
        full_text,
        line_count,
        too_large,
    })
}
```

调用点（`src/event/paste.rs`）：
- `handle_terminal_paste`：使用 `state.paste_config.line_threshold` 调用 `text_paste_candidate`，并通过 `begin_text_paste_with_custom` 透传 `custom_names`。
- `handle_lx_paste`：在 `shell_mode() || is_plain()` 时直接原文插入，否则同样使用 `line_threshold` 与 `begin_text_paste_with_custom`。
- 当 `text_paste_candidate` 返回 `None`（例如粘贴了 1~4 行文本），落入普通文本插入分支，先经 `wrap::paste_continuation_indent` 与 `wrap::indent_pasted_lines` 按目标行首缩进（前导空格或 Markdown 列表标记宽）为第 2 行起的非空行补齐空格（保留相对缩进；空行不补尾随空格；代码围栏内不改写），再交给 Prompt `update::apply_pasted_text` 或 `lx.insert_str`；同样，在粘贴面板选择 `Paste raw`（`Prompt::text_paste_confirm` / `Lx::text_paste_confirm`）时也复用同一缩进补齐逻辑。
- `paste_continuation_indent(raw_buffer, insert_at)` 接收**原始缓冲区**：先用 `in_fence(&mask_pasted_text(raw_buffer), offset)` 判定代码围栏，再经折叠投影 `Projection::new(raw_buffer, &ExpandedPastes::default())` 将 `offset` 映射到显示行前缀，避免折叠芯片 XML 被 `mask_pasted_text` 替换成空格而产生幽灵缩进。

#### 2. 动态 `TextPasteAction` 与 `TextPastePanel`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextPasteAction {
    Raw,
    Fold(FoldedKind),
}

impl TextPasteAction {
    pub fn folded_kind(&self) -> Option<&FoldedKind> {
        match self {
            Self::Raw => None,
            Self::Fold(kind) => Some(kind),
        }
    }

    /// 面板项展示文案：`Paste raw` / `Paste text` / `Paste code` / `Paste log` / `Paste <name>`。
    pub fn label(&self) -> Cow<'static, str> {
        match self {
            Self::Raw => Cow::Borrowed("Paste raw"),
            Self::Fold(FoldedKind::Text) => Cow::Borrowed("Paste text"),
            Self::Fold(FoldedKind::Code) => Cow::Borrowed("Paste code"),
            Self::Fold(FoldedKind::Log) => Cow::Borrowed("Paste log"),
            Self::Fold(kind) => Cow::Owned(format!("Paste {}", kind.chip_word())),
        }
    }
}
```

`TextPastePanel` 增加 `pub actions: Vec<TextPasteAction>`：
- `TextPastePanel::new(content, full_text, anchor, custom_names: &[String])` 构造顺序：
  1. `TextPasteAction::Raw`
  2. `TextPasteAction::Fold(FoldedKind::Text)`
  3. `TextPasteAction::Fold(FoldedKind::Code)`
  4. `TextPasteAction::Fold(FoldedKind::Log)`
  5. `custom_names` 依次追加 `TextPasteAction::Fold(FoldedKind::Custom(name.clone()))`
- `disabled_mask(&self) -> Vec<bool>` 长度与 `self.actions` 对齐。
- `move_active` / `set_active` / `active_action` / `first_enabled` 全部基于 `self.actions`；并支持 `viewport: Option<usize>` 与 `scroll(delta, base, visible)`，使自定义项溢出可见高度时可用鼠标滚轮浏览（键盘 `move_active` 自动复位 `viewport = None`）。
- 渲染侧：
  - `src/ui/main_content/lx/panels.rs::text_paste_panel_rows` 与 `src/ui/right_panel/prompt/panels.rs::text_paste_panel_data` 改为遍历 `&panel.actions` 生成行，并向 `CommandPanelView` 透传 `window_start: panel.viewport()`。

---

### 3.4 动态选区右键菜单（`src/app/overlay.rs` & `src/app/update/menu/paste.rs` & `src/ui/overlay/menu.rs`）

为了保持 `MenuCommand: Copy`（避免牵动全库 50+ 处 `MenuCommand` 模式匹配），采用“索引 + 目标快照”方案：

```rust
// src/app/overlay.rs
pub enum OverlayTarget {
    // ...
    PromptSelectionWrap {
        range: Range<usize>,
        custom_names: Vec<String>,
    },
    LxSelectionWrap {
        pane: PaneId,
        range: Range<usize>,
        custom_names: Vec<String>,
    },
    // ...
}

pub enum MenuCommand {
    // ...
    WrapAsText,
    WrapAsCode,
    WrapAsLog,
    /// 包裹为自定义折叠类型；索引指向 `OverlayTarget::*SelectionWrap.custom_names`。
    WrapAsCustom(usize),
    UnwrapPasteTag,
}
```

- **打开菜单（`src/app/update/menu/paste.rs`）**：
  - `open_prompt_selection_wrap_menu` / `open_lx_selection_wrap_menu` 读取 `state.paste_config.custom_items`，提取 `custom_names: Vec<String>` 存入 `OverlayTarget`，并生成：
    ```rust
    let mut commands = vec![
        MenuCommand::WrapAsText,
        MenuCommand::WrapAsCode,
        MenuCommand::WrapAsLog,
    ];
    for idx in 0..custom_names.len() {
        commands.push(MenuCommand::WrapAsCustom(idx));
    }
    ```
- **菜单渲染（`src/ui/overlay/menu.rs`）**：
  - `menu_labels(menu: &Menu) -> Vec<Cow<'static, str>>`（从 `Vec<&'static str>` 升级为 `Cow<'static, str>`，现有静态常量零分配）：
  - `MenuCommand::WrapAsCustom(idx)` 从 `menu.target` 读取 `custom_names.get(idx)`，返回 `Cow::Owned(format!("Fold as {name}"))`。
- **菜单滚动与底边框防误触（`src/app/overlay.rs`、`src/ui/widgets/menu.rs`、`src/event/mouse/wheel.rs`）**：
  - `Menu` 新增 `scroll: Option<usize>`（`None` 自动跟随 `selected`，`Some(offset)` 为滚轮显式视口偏移，键盘移动时复位）。
  - `widgets::menu::layout_scrolled` 仅对内框可见行生成 `item_rects` 并记录 `scroll`，`item_at` 返回 `scroll + local_idx`，保证 30 个自定义项溢出终端高度时可滚动且绝不穿透命中底边框。

---

### 3.5 芯片与展开区着色（`src/ui/style.rs` & 渲染透传）

```rust
// src/ui/style.rs
pub fn pasted_chip_with(
    kind: &crate::app::paste::FoldedKind,
    custom_items: &[crate::config::paste::CustomPasteItem],
) -> Style {
    use crate::app::paste::FoldedKind;
    let (fg, bg) = match kind {
        FoldedKind::Text => (Color::Yellow, Color::Indexed(236)),
        FoldedKind::Code => (Color::Cyan, Color::Indexed(23)),
        FoldedKind::Log => (Color::LightGreen, Color::Indexed(22)),
        FoldedKind::SubagentReport => (Color::LightMagenta, Color::Indexed(53)),
        FoldedKind::BtwReport => (Color::LightBlue, Color::Indexed(17)),
        FoldedKind::Custom(name) => custom_paste_colors(name, custom_items),
    };
    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
}

pub fn pasted_bg_with(
    kind: &crate::app::paste::FoldedKind,
    custom_items: &[crate::config::paste::CustomPasteItem],
) -> Style {
    let (_, bg) = /* 同上配色表，未命中回退 Color::Indexed(238) */;
    Style::default().bg(bg)
}

/// 配色查询辅助：内置 5 种固定配色 + 自定义项查表；已删除自定义项回退柔和浅灰字 + 深灰底。
fn pasted_color_pair(
    kind: &crate::app::paste::FoldedKind,
    custom_items: &[crate::config::paste::CustomPasteItem],
) -> (Color, Color) {
    // ...
}
```

- 保留 `pasted_chip(kind)` / `pasted_bg(kind)` 作为空切片快捷包装（方便既有单元测试与无自定义项场景）。
- 渲染调用链把 `&state.paste_config.custom_items` 全链路透传至：
  - `src/ui/right_panel/prompt/mod.rs::paint_row`
  - `src/ui/main_content/lx/input.rs::paint_line`（主输入框及 BTW / Agents 追问编辑框）
  - `src/ui/main_content/lx/history/paint.rs`（主会话 / BTW / Agents / External 聊天历史中的折叠芯片）

---

### 3.6 折叠展开文字首行缩进对齐（`src/app/prompt/wrap.rs`、`src/app/prompt/viewport.rs`、`src/app/state/lx/folded.rs`）

#### 核心算法与不变量

在 `src/app/prompt/wrap.rs` 新增两个纯函数（Prompt 与 Lx 共用，保证两处行为 100% 一致）：

```rust
// src/app/prompt/wrap.rs

/// 计算首行的有效缩进列数（用于展开折叠块后续行对齐）：
/// 1. 若 `allow_list` 且首行是 Markdown 列表项，取列表悬挂缩进（如 `"  - "` -> 4、`"  - [x] "` -> 8）；
/// 2. 否则取首行前导空白字符显示宽度（如 `"    "` -> 4）；
/// 3. 窄窗口降级：若 `raw_indent > row_width / 2` 或 `raw_indent + MIN_CONT_WIDTH > row_width`，降级为 0。
pub(crate) fn line_base_indent(segment: &str, row_width: usize, allow_list: bool) -> u16 {
    let raw = if allow_list {
        let meta = list_wrap_meta(segment, row_width, true);
        if meta.marker_end > 0 {
            display_width(&segment[..meta.marker_end])
        } else {
            leading_space_width(segment)
        }
    } else {
        leading_space_width(segment)
    };
    if raw > 0 && raw <= row_width / 2 && raw + MIN_CONT_WIDTH <= row_width {
        raw.min(usize::from(u16::MAX)) as u16
    } else {
        0
    }
}

/// 将带有统一左侧缩进 `indent` 的单条逻辑行按 `row_width` 软换行：
/// - **首片与所有续片均携带 `hang = indent`**；
/// - 每片可用列宽为 `row_width.saturating_sub(indent).max(1)`；
/// - 空行产出单片 `start == end, hang = indent`；
/// - 切片字节区间严格连续，不丢字节。
pub(crate) fn wrap_indented_segment(
    line_start: usize,
    segment: &str,
    row_width: usize,
    indent: u16,
) -> Vec<WrappedSlice> {
    if segment.is_empty() {
        return vec![WrappedSlice {
            start: line_start,
            end: line_start,
            hang: indent,
        }];
    }
    let avail = row_width.saturating_sub(usize::from(indent)).max(1);
    let mut slices = Vec::new();
    let mut pos = 0usize;
    while pos < segment.len() {
        let mut col = 0usize;
        let mut end = pos;
        for (rel, ch) in segment[pos..].char_indices() {
            let cell = char_width(ch);
            if col > 0 && col + cell > avail {
                break;
            }
            col += cell;
            end = pos + rel + ch.len_utf8();
        }
        if end == pos {
            let ch = segment[pos..].chars().next().expect("non-empty slice");
            end = pos + ch.len_utf8();
        }
        slices.push(WrappedSlice {
            start: line_start + pos,
            end: line_start + end,
            hang: indent,
        });
        pos = end;
    }
    slices
}
```

#### 在 `Prompt::visual_rows()` 与 `Lx::visual_rows()` 中的接入逻辑

对 `proj_text.split('\n')` 顺序遍历时，维护 `active_chip_indent: Option<(usize /*seg.display.start*/, u16 /*indent*/)>`：

1. **普通行（`line_start` 不在展开芯片内部）**：
   - 计算 `meta = wrap::list_wrap_meta(segment, row_width, allow_list)`。
   - 若该行包含折叠芯片（展开或折叠态）且 `meta.hang == 0` 且 `!in_fence && !is_block_edge`，则用 `line_base_indent(segment, row_width, allow_list)` 作为该行软折续行的 `meta.hang`（确保纯空格缩进下的折行续行也对齐首行缩进）。
   - 如果该行末尾落在某个**已展开芯片**内（即 `line_end > line_start`，检查 `proj.segment_at(line_end - 1)` 是否为 `SegmentKind::Chip { expanded: true, .. }` 且 `seg.display.end > line_end`），记录：
     ```rust
     let base = wrap::line_base_indent(segment, row_width, allow_list);
     active_chip_indent = Some((seg.display.start, base));
     ```
2. **展开芯片后续行（`proj.segment_at(line_start)` 是 `SegmentKind::Chip { expanded: true, .. }` 且 `line_start > seg.display.start`）**：
   - 取出对应的 `indent`（若 `active_chip_indent` 匹配当前 `seg.display.start` 则复用，否则按 `0` 处理）。
   - 调用 `wrap::wrap_indented_segment(line_start, segment, row_width, indent)` 生成视觉行（首片与所有软折续片全部带上 `hang = indent`）。
   - 若 `line_end >= seg.display.end`，清空 `active_chip_indent` 后继续检查该行末尾（`line_end - 1` 或从 `line_end` 起始且正文以 `\n` 开头的展开芯片）是否进入下一个尚未结束的展开芯片，若有则延续同一 `indent`（确保同行双展开多行芯片与前导 `\n` 芯片不丢缩进）。

#### 渲染、光标、命中与选区一致性核验

- **Prompt 渲染（`ui/right_panel/prompt/mod.rs:230`）**：`text_start = area.x + block_gutter + row.hang`，`paint_row` 从 `text_start` 起绘制芯片字符与 `pasted_bg`，左侧缩进空白保持默认背景，视觉上整块展开区整齐右移并与首行齐平。
- **Lx 渲染（`ui/main_content/lx/input.rs:254`）**：`cx = x + row.hang`，同上。
- **光标与上下键导航**：
  - `Prompt::row_indent` 已累加 `row.hang`；`Prompt::move_up/down` 已按 `row.hang` 换算屏幕列。
  - `Lx::cursor_visual_in` 已累加 `row.hang`；`Lx::move_up/down` 已减去目标行 `row.hang`。
- **鼠标点击与芯片命中**：
  - `Prompt::paste_hit_at_content` 与 `Lx::paste_hit_at` 在 `col < indent` 时返回 `None`（点缩进留白不误触发收起，点正文文字准确命中）。
  - `Prompt::display_content_offset_at` 与 `Lx::display_offset_at_cell` 在 `col < indent` 时钳位到 `row.start`。
- **预览选区**：`begin_preview_selection` / `drag_preview_selection` 全部经 `display_*_offset_at` 换算，自动兼容 `hang`。

---

### 3.7 Web 设置页与服务端 API（`src/settings/service/` & `assets/`）

#### 后端 API（`src/settings/service/handlers.rs`）

1. `GET /api/state`（`state_json`）：
   - `config` 对象新增：
     - `"paste_line_threshold": 5`
     - `"paste_custom_items": [{"name": "sql", "color": "purple"}, ...]`
   - 顶层新增只读元数据 `"paste_meta"`：
     ```json
     "paste_meta": {
       "min_threshold": 1,
       "max_threshold": 99,
       "max_custom_items": 30,
       "builtins": [
         {"name": "text", "color": "yellow", "hex": "#facc15"},
         {"name": "code", "color": "cyan", "hex": "#22d3ee"},
         {"name": "log", "color": "green", "hex": "#4ade80"}
       ],
       "palette": [
         {"key": "purple", "label": "Purple", "hex": "#c084fc"},
         ...
       ]
     }
     ```
2. `PUT /api/config`（`put_config`）：
   - 从请求体 `config` 中读取 `paste_line_threshold`（正整数）和 `paste_custom_items`（对象数组 `[{name, color}]`），归一化 `name` 为 `trim().to_lowercase()`，调用 `config.validate()`（校验失败返回 `422` + 英文错误文案）。
   - 原子写入 `settings.json` 并发送 `SettingsEvent::ConfigChanged(config)`。
3. **TUI 热重载**：
   - `src/event/inventory.rs::drain_settings_events`：收到 `SettingsEvent::ConfigChanged(updated)` 时，同步更新 `state.paste_config = updated.paste_config()`。
   - `src/event/config_reload/mod.rs::reload_settings` & `should_sync_before_terminal_event`：检测到磁盘 `settings.json` 变更并成功重载后，同步更新 `state.paste_config = config.paste_config()`；且在 `TerminalEvent::Paste(_)` 与右键按下事件前同样触发磁盘变更检查。
   - `src/event/standalone.rs` & `src/event/mod.rs`：工作区模式与独立 `lx` 窗口均在启动、事件前热同步及 `ConfigChanged` 时同步 `state.paste_config`。

#### 前端 UI（`assets/web.html`、`assets/settings.js`、`assets/settings_paste.js`、`assets/settings.css`）

遵循 `docs/standards/html-assets.md`（HTML/CSS/JS 分文件、全英文用户可见文案、复用现有 CSS token 与 `.todo-type-*` 视觉体系）：

- **`assets/web.html`**（在 `#view-general` 的 `Layout` `<fieldset>` 下方新增）：
  ```html
  <fieldset>
    <legend>Paste &amp; Selection Menu</legend>
    <p class="todo-type-hint">Configure when pasted text opens the paste panel and manage custom fold tags for both the paste panel and selection context menu.</p>
    <div class="grid">
      <div>
        <label for="paste_line_threshold">Paste panel line threshold</label>
        <input id="paste_line_threshold" type="number" min="1" max="99">
      </div>
    </div>
    <div class="todo-type-group paste-menu-group">
      <span class="todo-type-group-label">Built-in</span>
      <div id="paste-item-builtins" class="todo-type-chips" aria-label="Built-in paste items"></div>
    </div>
    <div class="todo-type-group">
      <span class="todo-type-group-label">Custom</span>
      <div id="paste-item-custom" class="todo-type-chips" aria-label="Custom paste items"></div>
    </div>
    <div class="todo-type-add">
      <label for="paste-item-name">Add custom item</label>
      <div class="todo-type-add-row">
        <input id="paste-item-name" type="text" autocomplete="off" maxlength="24" placeholder="e.g. sql" spellcheck="false">
        <button id="paste-item-add" type="button" class="ghost">Add</button>
      </div>
      <div id="paste-item-palette" class="todo-type-palette" role="group" aria-label="Paste item color"></div>
      <p id="paste-item-error" class="status error" role="alert" hidden></p>
    </div>
  </fieldset>
  ```
- **`assets/settings_paste.js` & `assets/settings.js`**（遵循 1000 行脚本拆分规范，独立路由 `/settings_paste.js`）：
  - `assets/settings_paste.js` 维护 `pasteMeta`（`builtins` / `palette`）、`pasteCustomItems`（当前编辑态数组）、`pasteSelectedColor` 及内置/自定义芯片与调色板渲染、增删校验。
  - `assets/settings.js` 的 `generalValues()` 纳入 `paste_line_threshold` 与 `getPasteCustomItems()`，自动融入现有 `generalDirty()` / `resetGeneral()`（同步清空 `#paste-item-name` 草稿） / `saveGeneral()`（提交前校验所有数值项为有限整数且 `paste_line_threshold` 在 `1..=99`）。
- **`assets/settings.css`**：
  - 复用 `.todo-type-*` 样式，仅补充 `.paste-menu-group { margin-top: 12px; }` 与必要的间距微调。

---

## 4. 风险与边界清单

1. **旧 `settings.json` 兼容性**：老配置文件没有 `paste_line_threshold` 和 `paste_custom_items` 键，解析时必须优雅回退为 `5` 和 `[]`，不可报 `ConfigError`。
2. **展开芯片首行缩进与 Prompt 模板块左边框叠加**：模板块内 `row_width` 已扣除 `PROMPT_BLOCK_GUTTER_LEFT`，`line_base_indent` 基于 `row_width` 计算，`paint_row` 的 `start_x = area.x + block_gutter + row.hang`，不发生双重缩进也不越界。
3. **已有单测适配**：
   - `text_paste_candidate` 新增 `min_lines` 参数，现有单测需明确传入阈值（例如 `1` 或 `5`），并新增阈值边界测试（4 行不触发、5 行触发、自定义阈值触发）。
   - `FoldedKind` 移除 `Copy`（因含 `Custom(String)`），所有按值拷贝处改为引用或 `.clone()`。
   - `MenuCommand` 保持 `Copy`，不破坏现有右键菜单测试。
4. **安全与注入防护**：
   - Web 前端渲染自定义项名称全部使用 `domEl(..., textContent)`，绝不拼接 `innerHTML`。
   - 解析 `<pasted-<name>>` 严格限定 `[a-z][a-z0-9_-]{0,23}`，杜绝任意 HTML/XML 标签误匹配。

# lx 代码块边框与顶部吸附 + Web 控制台多 Agent 用量统计：详细设计方案

> 状态：**已实现并完成 Review 修复（分支 `feat/lx-codeblock-sticky-and-external-usage`）**
> 日期：2026-12-27
> 项目：`/Users/yonah/projects/agent/lx-tui`
> 作用域：
> - Pillar A：`src/ui/text/workspace.rs`、`src/ui/markdown_render*`、`src/ui/main_content/lx/*`、`src/app/update/chat/sticky.rs`、`src/event/mouse/hit.rs`、`docs/standards/tui-design-requirements.md`
> - Pillar B：`src/db/mod.rs`、`src/db/migration/*`、`src/db/usage/*`、`src/usage_external/*`（新增）、`src/settings/service/{mod,usage,home}.rs`、`assets/{web.html,usage.js,usage.css,theme.css,i18n_dict.js}`、`docs/standards/html-assets.md`
> 配套文档：[task.md](./task.md)

---

## 1. 背景、目标与已确认边界

### 1.1 背景

1. **`lx` 代码块视觉边界与长代码浏览体验不足**：
   - 现有 `lx` 助手正文代码块（`src/ui/markdown_render/code_block.rs`）采用顶部 `▂` + 左侧 `▎` 单栏，头部为右对齐 `<lang> [c]`，缺少右边框、底边框以及头部与正文之间的细分割线；语言标签靠右堆叠在复制按钮旁，扫读不够直观。
   - 当代码块超过一屏高度、向下滚动查看代码正文时，原代码块头部滚出视口，用户既看不到当前代码块的语言标签，也无法快速复制代码或一键跳回代码块开头。
2. **Web 控制台仅统计 `lx` 自身用量**：
   - `assets/web.html` 的 `#view-usage`（Usage 看板）与 `#view-home`（Home 首页）当前只读取 `lx` 自己写入的 SQLite `usage_log`，无法统一查看本机并行使用的 **Claude Code**、**Codex**、**OpenCode**、**Antigravity (`agy`)** 的 Token 消耗、缓存命中与成本估算。

### 1.2 已确认设计边界（经 `lx-grill` 确认）

| 编号 | 决策项 | 已确认最终行为 |
| :--- | :--- | :--- |
| **D1** | 代码块边框与内边距 | 采用**粗外框 + 细内分割线**（`┏━┓` / `┃ ... ┃` / `┠─┨` / `┗━┛`）；头部与代码正文两侧各留 **1 列内边距**（对齐语言首列与代码第 0 列）；头部最左显示语言、最右显示现有 `[c]`（`text::TEMPLATE_BUTTON_COPY`）；头部下方紧接 `┠───...───┨` 细分割线；选区/复制剥离顶/分割/底边行与左右边框+内边距。 |
| **D2** | 代码块顶部吸附层级与热区 | 复用现有双层置顶架构：第 0 行用户消息置顶、第二层为 **3 行透明无背景色代码块吸附框**（`┏━┓` / `┃ <lang> ... [c] ┃` / `┠─┨`，`Color::Reset` 无底色，与展开大折叠互斥；单层视口高度要求 `>= 6`，叠放用户置顶要求 `>= 7`）。仅助手正文（`PartKind::Text`）触发，思考块（`PartKind::Reasoning`）与工具卡片绝不触发。点击中行 `[c]` 仅复制原始代码并弹窗格内 Toast（不跳转）；点击 3 行吸附框其余任意位置按跳转后视口高度计算 `max_top` 并跳回该代码块 `TopBorder` 起始行。 |
| **D3** | Web 控制台 UI 与 Home 范围 | **Usage (`#/usage`)** 顶部新增 Agent 分段切换（`All` / `lx` / `Claude Code` / `Codex` / `OpenCode` / `Antigravity`，窄屏支持横向滚动），明细区新增 `Agent Stats` 表格标签页（支持高亮当前行与点击切换/复位），`Request Logs` 表新增 `Agent` 列（使用独立 `.usage-agent-badge` 避免与 Settings 页 `.agent-badge` 冲突）；**Home (`#/`)** 保持极简布局默认聚合全部 5 类 Agent（52 周热力图与 7d/30d KPI 自动覆盖全部 Agent，点击单日仍下钻 Usage 该日）。 |
| **D4** | 外部用量存储与非阻塞并发增量同步 | 扩展现有 `usage_log`（`SCHEMA_V58` 新增 `agent` 列，默认 `'lx'`）+ 新增 `external_usage_sync_state` 增量游标表。`SettingsService` 启动时后台非阻塞预热，`/api/home` 与 `/api/usage/*` **直接读 SQLite 毫秒级返回**并附带 `syncing: bool`（前端在 `syncing` 态显示 `Syncing external agents…` 并每 2.5s 静默补刷，切页清理定时器）；后台线程持有单飞锁 `SYNC_IN_PROGRESS` + `RESYNC_REQUESTED` 补跑标记，用 `std::thread::scope` 4 路并行扫盘（Claude 字节偏移续读、OpenCode 完成态安全水位 `>= ?1`、Antigravity 伴生原生库单次批量预取）。 |
| **D5** | 外部 Agent 计费口径 | 严格对齐 `cc-switch`：Claude Code / Codex / Antigravity 按内置目录单价计算（含 Codex `> 272k` 长上下文 `2x` 输入与缓存 / `1.5x` 输出及 Fast 档倍率、Antigravity 模型别名回退与 `unknown -> $0`）；OpenCode 优先使用 `opencode.db` 实报 `cost`（`> 0` 时），否则走目录单价；`lx` 自身的 `backfill_usage_costs` 仅作用于 `agent = 'lx'`，绝不把外部 Codex CLI 费用清零。 |
| **D6** | `cc-switch` 拉取与 MCP 初始化时机 | 当前 `/Users/yonah/projects/reference` 下尚无 `cc-switch`，且 Plan 模式禁用 `exec_command`。因此 **Build 阶段 Task 0** 第一步先 `git clone https://github.com/farion1231/cc-switch.git /Users/yonah/projects/reference/cc-switch`，立即用 `codebase-memory-mcp` 与 `codegraph` 完成初始化并逐行核对最新上游源码与本设计中的统计细节差异，确认无偏移后再落代码。 |

---

## 2. Pillar A：`lx` 代码块全边框、头部重排与顶部吸附

### 2.1 生效范围与视觉几何

- **生效范围**：与现有 `RenderOptions::ASSISTANT`（`code_chrome = true`）完全一致，仅作用于 `lx` 助手正文 `PartKind::Text`（含主对话 `MainChat` 与 Subagent 详情页 `TaskAgents`）。思考块（`THINKING`）、工具/命令/Subagent 汇报/Compact 压暗 Markdown、用户消息气泡不启用。
- **列几何**：`STEP_GUTTER = 2`，代码块从 `body.x + STEP_GUTTER` 起排，内容总宽 `cols = body.width.saturating_sub(STEP_GUTTER)`。

#### 标准宽度（`cols >= 6`）

```text
列（相对 body.x）:
0 1 2 3 4 ...                                    cols+1
●   ┌────────────────────────────────────────────┐
    │ rust                                   [c] │
    ├────────────────────────────────────────────┤
    │ fn main() {                                │
    │     println!("hi");                        │
    │ }                                          │
    └────────────────────────────────────────────┘
```

- 顶边框：`┌` + `─`.repeat(`cols - 2`) + `┐`（总宽恰好 `cols`，样式 `style::md_read_rule()`）。
- 头部行：`│` + `" "` + `<lang>` + `" ".repeat(fill)` + `"[c]"` + `" "` + `│`：
  - 固定开销（含语言）：左框 `1` + 左内边距 `1` + 语言与按钮间最少 `1` 空白 + 按钮 `3` + 右内边距 `1` + 右框 `1` = **`8` 列**；
  - `lang_budget = cols.saturating_sub(8)`；`cols >= 9` 时用 `truncate_with_ellipsis(&label, lang_budget)` 截断；
  - 当 `cols` 在 `6..=8` 时无法放进语言名（`lang_budget == 0`），隐藏语言名，只画 `│` + 右对齐 `[c]` + 留白 + `│`（例如 `cols == 7` 为 `│ [c] │`，`cols == 6` 为 `│[c] │` 或 `│[c]│` 见下方降级表）；
  - 按钮列区间 `button_cols: (btn_start, btn_end)` 相对 `MdLine` 起点（`0..cols`），用于正文内点击与吸附栏点击共用命中。
- 分割线：`├` + `─`.repeat(`cols - 2`) + `┤`（总宽恰好 `cols`，样式 `style::md_read_rule()`）。
- 正文行（含空代码行、软换行续行）：`│` + `" "` + `<代码片段，宽 <= cols - 4>` + `" ".repeat(right_pad)` + `" "` + `│`（总宽恰好 `cols`）：
  - 软换行宽度 `body_width = cols - 4`（当 `cols >= 6`）；
  - 无论代码行多短，右侧补足空格后再闭合右边框 `│`，确保每行右边框笔直对齐！
- 底边框：`└` + `─`.repeat(`cols - 2`) + `┘`（总宽恰好 `cols`，样式 `style::md_read_rule()`）。

#### 窄屏降级表（永不越界、永不 panic）

| `cols` 宽度 | 边框策略 | 正文可用宽度 `body_width` | 头部布局 | 选区正文区间 `[min, max)` |
| :--- | :--- | :--- | :--- | :--- |
| `>= 9` | 完整框 + 左右 1 列内边距 | `cols - 4` | `│ <lang> ... [c] │` | `[2, cols - 2)` |
| `7..=8` | 完整框 + 左右 1 列内边距（省略语言） | `cols - 4` | `│ ... [c] │` | `[2, cols - 2)` |
| `6` | 完整框 + 左右 1 列内边距（按钮贴内边） | `2` | `│[c] │`（或紧凑无左垫） | `[2, 4)` |
| `4..=5` | 完整框，**去掉左右 1 列内边距** | `cols - 2` | `│[c]│` / `│ [c]│` | `[1, cols - 1)` |
| `2..=3` | 顶/底/分割仅画角 `┌┐`/`├┤`/`└┘`，正文去右框 | `cols - 1` | `│` + 裁剪按钮 | `[1, cols)` |
| `1` | 单列 `│` | `0`（每逻辑行 1 行 `│`） | `│` | 不可选（空区间） |

> 关键点：用单一纯函数 `pub(crate) fn body_inner_bounds(cols: usize) -> (usize, usize)` 返回 `(left_chrome_cols, right_chrome_cols)`，供 `wrap.rs`、`code_block.rs`、`paint.rs` 与 `grid.rs` 共享，彻底杜绝宽度计算分叉！

### 2.2 关键数据结构与核心代码设计（Pillar A）

#### 2.2.1 边框字形常量（`src/ui/text/workspace.rs`）

遵守 `docs/standards/code-writing-standards.md` 不在组件中硬编码边框字形，在 `src/ui/text/workspace.rs` 定义代码块直角细框常量（与表格/面板直角边框保持统一风格）：

```rust
// src/ui/text/workspace.rs
pub const CODE_BLOCK_TOP_LEFT: &str = "┌";
pub const CODE_BLOCK_TOP_RIGHT: &str = "┐";
pub const CODE_BLOCK_BOTTOM_LEFT: &str = "└";
pub const CODE_BLOCK_BOTTOM_RIGHT: &str = "┘";
pub const CODE_BLOCK_DIVIDER_LEFT: &str = "├";
pub const CODE_BLOCK_DIVIDER_RIGHT: &str = "┤";
pub const CODE_BLOCK_HORIZONTAL: &str = "─";
pub const CODE_BLOCK_VERTICAL: &str = "│";
```

#### 2.2.2 `CodeLineKind` 与共享布局函数（`src/ui/markdown_render/code_block.rs`）

```rust
/// 代码块单条渲染行的角色（仅在 `code_chrome = true` 时附着于 `MdLine`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeLineKind {
    /// 顶部边框行：`┌───...───┐`。
    TopBorder,
    /// 代码块头部行：`│ <lang> ... [c] │`。
    Header {
        /// 当前 Markdown 文本块内的代码块序号（0-based，与 `extract_code_block` 一致）。
        block_index: usize,
        /// 规范化后的语言名（缺省 `"text"`），供快照构建 `CodeBlockRange` 与吸附栏复用。
        lang: String,
        /// 复制按钮在行内的列区间 `[start_col, end_col)`（相对 `MdLine` 起点）。
        button_cols: (u16, u16),
    },
    /// 头部下方的细分割线：`├───...───┤`。
    Divider,
    /// 代码块正文行（含软换行续行），左右由 `│` 包裹。
    Body {
        /// 可选正文相对 `MdLine` 起点的起始列（跳过左框及左内边距）。
        content_min_col: u16,
        /// 可选正文相对 `MdLine` 起点的结束列（不含右内边距及右框）。
        content_max_col: u16,
    },
    /// 底部边框行：`└───...───┘`。
    BottomBorder,
}

/// 单行代码块头部布局结果（正文头部行与顶部吸附栏共用单一真源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodeHeaderLayout {
    pub(crate) spans: Vec<(String, Style)>,
    /// 复制按钮相对代码块起点（`STEP_GUTTER` 之后）的列区间 `[start, end)`。
    pub(crate) button_cols: (u16, u16),
}

/// 根据内容总宽 `cols` 计算正文行的 `(left_chrome, right_chrome)` 宽度。
/// - `cols >= 6`: `│ ` (2) + ` │` (2)
/// - `4..=5`:     `│` (1) + `│` (1)
/// - `2..=3`:     `│` (1) + 0
/// - `<= 1`:      `1` + `0`
pub(crate) fn body_chrome_widths(cols: usize) -> (usize, usize) {
    if cols >= 6 {
        (2, 2)
    } else if cols >= 4 {
        (1, 1)
    } else {
        (cols.min(1), 0)
    }
}

/// 构造 `│ <lang> ... [c] │` 头部 Spans 与精确按钮列区间。
/// `bg` 在正文流中为 `None`（透明底），在顶部吸附栏中传 `Some(style::chat_sticky_bg())`。
pub(crate) fn build_header_layout(
    lang: &str,
    cols: usize,
    bg: Option<ratatui::style::Color>,
) -> CodeHeaderLayout {
    let cols = cols.max(1);
    let label = normalize_lang_label(lang);
    let btn = text::TEMPLATE_BUTTON_COPY;
    let btn_w = display_width(btn);
    let patch_bg = |s: Style| match bg {
        Some(color) => s.bg(color),
        None => s,
    };
    let rule = patch_bg(style::md_read_rule());
    let lang_style = patch_bg(style::muted());
    let btn_style = patch_bg(style::template_button());
    let fill_style = patch_bg(style::md_read_body());

    // 1) cols <= 3：极窄兜底，仅左框 + 裁剪按钮，不越界。
    if cols <= 3 {
        let clipped = clip_width(btn, cols.saturating_sub(1));
        let clipped_w = display_width(&clipped);
        let mut spans = vec![(text::CODE_BLOCK_VERTICAL.to_string(), rule)];
        if !clipped.is_empty() {
            spans.push((clipped, btn_style));
        }
        let used = 1 + clipped_w;
        if cols > used {
            spans.push((" ".repeat(cols - used), fill_style));
        }
        return CodeHeaderLayout {
            spans,
            button_cols: (1, u16::try_from(1 + clipped_w).unwrap_or(u16::MAX)),
        };
    }

    // 2) cols in 4..=5：左右有框但无内边距，省略语言名，按钮右对齐紧贴右框。
    if cols < 6 {
        let inner = cols - 2; // 2 或 3
        let clipped = clip_width(btn, inner);
        let clipped_w = display_width(&clipped);
        let pad = inner.saturating_sub(clipped_w);
        let btn_start = 1 + pad;
        let mut spans = Vec::with_capacity(4);
        spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
        if pad > 0 {
            spans.push((" ".repeat(pad), fill_style));
        }
        spans.push((clipped, btn_style));
        spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
        return CodeHeaderLayout {
            spans,
            button_cols: (
                u16::try_from(btn_start).unwrap_or(u16::MAX),
                u16::try_from(btn_start + clipped_w).unwrap_or(u16::MAX),
            ),
        };
    }

    // 3) cols >= 6：完整框 + 左右内边距；cols >= 9 时显示左对齐语言名。
    //    固定宽度（含语言）= 左框(1) + 左垫(1) + 间距(1) + 按钮(btn_w) + 右垫(1) + 右框(1) = 5 + btn_w (8)
    let right_pad = if cols >= 7 { 1 } else { 0 };
    let left_pad = 1;
    let fixed_with_lang = 1 + left_pad + 1 + btn_w + right_pad + 1;
    let lang_budget = cols.saturating_sub(fixed_with_lang);
    let lang_display = truncate_with_ellipsis(&label, lang_budget);
    let lang_w = display_width(&lang_display);

    let btn_end = cols - 1 - right_pad;
    let btn_start = btn_end.saturating_sub(btn_w);
    let content_after_lang = 1 + left_pad + lang_w;
    let fill = btn_start.saturating_sub(content_after_lang);

    let mut spans = Vec::with_capacity(7);
    spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
    spans.push((" ".repeat(left_pad), fill_style));
    if !lang_display.is_empty() {
        spans.push((lang_display, lang_style));
    }
    if fill > 0 {
        spans.push((" ".repeat(fill), fill_style));
    }
    spans.push((btn.to_string(), btn_style));
    if right_pad > 0 {
        spans.push((" ".repeat(right_pad), fill_style));
    }
    spans.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));

    CodeHeaderLayout {
        spans,
        button_cols: (
            u16::try_from(btn_start).unwrap_or(u16::MAX),
            u16::try_from(btn_end).unwrap_or(u16::MAX),
        ),
    }
}
```

#### 2.2.3 边框行构造与正文行包裹（`code_block.rs` & `wrap.rs`）

```rust
/// 构造水平边框行（顶边 `┌─┐` / 分割 `├─┤` / 底边 `└─┘`）。
fn box_horizontal_line(
    width: Option<usize>,
    left: &str,
    right: &str,
    kind: CodeLineKind,
) -> MdLine {
    let cols = width.unwrap_or(40).max(1);
    let text_line = if cols == 1 {
        text::CODE_BLOCK_VERTICAL.to_string()
    } else {
        let mut s = String::with_capacity(cols * 3);
        s.push_str(left);
        for _ in 0..(cols - 2) {
            s.push_str(text::CODE_BLOCK_HORIZONTAL);
        }
        s.push_str(right);
        s
    };
    MdLine {
        indent: 0,
        hang: 0,
        cont_prefix: None,
        spans: vec![(text_line, style::md_read_rule())],
        links: Vec::new(),
        table: None,
        code: Some(kind),
        hang_pad: 0,
        soft_wrap: super::SoftWrapJoin::None,
    }
}

/// 包裹单个已折行正文视觉行：`│ ` + spans + 右补空格 + ` │`，返回 `(spans, content_min_col, content_max_col)`。
pub(super) fn frame_body_line(
    mut spans: Vec<(String, Style)>,
    cols: usize,
) -> (Vec<(String, Style)>, u16, u16) {
    let (left_c, right_c) = body_chrome_widths(cols);
    let max_body = cols.saturating_sub(left_c + right_c);
    let rule = style::md_read_rule();
    let mut out = Vec::with_capacity(spans.len() + 4);
    if left_c >= 1 {
        out.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
    }
    if left_c >= 2 {
        out.push((" ".to_string(), style::md_read_body()));
    }
    let mut used = 0usize;
    'spans: for (value, span_style) in spans.drain(..) {
        let mut kept = String::new();
        for ch in value.chars() {
            let cell = ch.width().unwrap_or(0);
            if used.saturating_add(cell) > max_body {
                break 'spans;
            }
            kept.push(ch);
            used = used.saturating_add(cell);
        }
        if !kept.is_empty() {
            out.push((kept, span_style));
        }
        if used >= max_body {
            break;
        }
    }
    if right_c >= 1 {
        let pad = max_body.saturating_sub(used) + usize::from(right_c >= 2);
        if pad > 0 {
            out.push((" ".repeat(pad), style::md_read_body()));
        }
        out.push((text::CODE_BLOCK_VERTICAL.to_string(), rule));
    }
    let min_col = u16::try_from(left_c).unwrap_or(u16::MAX);
    let max_col = u16::try_from(left_c + max_body).unwrap_or(u16::MAX);
    (out, min_col, max_col)
}
```

#### 2.2.4 流式增量渲染底边闭合不变量（`markdown_render.rs` & `incremental.rs`）

这是**极易踩坑的关键点**：
1. 在 `render_blocks_stateful` 中：
   - 遇到开启围栏 ```` ```lang ```` 且 `opts.code_chrome == true`：依次 push `top_border_line(width)`、`header_line(lang, block_index, width)`、`divider_line(width)`。
   - 遇到闭合围栏 ```` ``` ```` 且 `opts.code_chrome == true`：push `bottom_border_line(width)`，然后清除 `open_fence_lang`。
   - 遇到 4 空格缩进代码块（`code_block::indented_code`）且 `opts.code_chrome == true`：开头依次 push `top_border_line`、`header_line`、`divider_line`，末尾 push `bottom_border_line`。
2. 在 **EOF 尾声统一补齐未闭合围栏的底边**（`finish_open_code_block`）：
   ```rust
   pub(super) fn finish_open_code_block(
       state: &ParserState,
       width: Option<usize>,
       opts: RenderOptions,
       lines: &mut Vec<MdLine>,
   ) {
       if opts.code_chrome && state.open_fence_lang.is_some() {
           lines.push(code_block::bottom_border_line(width));
       }
   }
   ```
   - `IncrementalMarkdownState::update_with_options` 中：
     - **固化前缀循环**（`committed`）**绝不调用** `finish_open_code_block`（保证 `stable_lines` 中不会提前固化假底边）；
     - **活跃尾部**（`tail`）在 `render_blocks_stateful` 之后调用 `finish_open_code_block(&parser, Some(wrap_width), options, &mut produced)`；
   - 全量 `render_wrapped_with_options` 同样在 `render_blocks_stateful` 之后调用 `finish_open_code_block`；
   - 结论：**流式增量 `stable_lines + tail` 与全量 `render_wrapped_code_blocks` 逐行完全一致**，且流式输出中的代码块实时拥有完整闭合的 `└────┘` 底边！

#### 2.2.5 选区与复制隔离（`grid.rs` & `paint.rs`）

- `GridCodeRow`（`src/ui/main_content/lx/grid.rs`）：
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub(crate) enum GridCodeRow {
      /// 顶边 `┌─┐`、头部 `│ lang [c] │`、分割线 `├─┤`、底边 `└─┘`：不可选中、复制跳过。
      Chrome,
      /// 正文行：仅允许选中 `[content_min_col, content_max_col)` 区间（相对 `Grid.area.x`）。
      Body {
          content_min_col: u16,
          content_max_col: u16,
      },
  }
  ```
- `Grid::set_code_row`：
  ```rust
  GridCodeRow::Body { content_min_col, content_max_col } => GridRowMeta {
      content_min_col,
      content_max_col: Some(content_max_col),
      selectable: content_min_col < content_max_col,
      soft_wrap: crate::ui::markdown_render::SoftWrapJoin::None,
  },
  ```
- `paint.rs`（`draw_markdown`）在写行后：
  ```rust
  match &line.code {
      Some(CodeLineKind::TopBorder | CodeLineKind::Header { .. } | CodeLineKind::Divider | CodeLineKind::BottomBorder) => {
          grid.set_code_row(y, GridCodeRow::Chrome);
      }
      Some(CodeLineKind::Body { content_min_col, content_max_col }) => {
          let base = x.saturating_sub(grid.area().x);
          grid.set_code_row(
              y,
              GridCodeRow::Body {
                  content_min_col: base.saturating_add(*content_min_col),
                  content_max_col: base.saturating_add(*content_max_col),
              },
          );
      }
      None => {}
  }
  ```
  由于 `selection.rs` 已原生尊重 `GridRowMeta.content_min_col` 与 `content_max_col`（用户消息首行 `[c]` 按钮就是用 `content_max_col` 截断选区的），拖拽高亮与复制会自动跳过左右边框 `│` 与内外填充空白，且末尾自动 trim 右侧对齐空格（需在 `selection.rs` 验证单行尾部空白裁剪逻辑：当前 `selection.rs` 提取文本时会 `trim_end()` 每行右侧空白，与代码框右对齐填充空格天然契合！）。

---

### 2.3 代码块顶部吸附（Sticky Code Block）架构

#### 2.3.1 数据结构（`snapshot.rs` & `sticky.rs`）

1. **`CodeBlockRange`**（记录在 `HistorySnapshot.code_block_ranges: Vec<CodeBlockRange>`，按 `top_border_row` 单调递增）：
   ```rust
   /// 历史快照中单个带框代码块的全局行区间与元信息（用于顶部吸附与点击跳转/复制）。
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub(crate) struct CodeBlockRange {
       /// 所属消息下标（与 `HistorySource.messages` 对齐）。
       pub(crate) message_index: usize,
       /// 所属消息的 `entry.id`（防止异步快照错位）。
       pub(crate) message_id: String,
       /// 所属消息内 `PartKind::Text` 在 `message.parts` 中的下标（定位原始 Markdown 源码以提取纯代码）。
       pub(crate) part_index: usize,
       /// 该 Markdown 文本块内的代码块 0-based 序号（传给 `extract_code_block`）。
       pub(crate) block_index: usize,
       /// 规范化语言标签（如 `"rust"` / `"text"`）。
       pub(crate) lang: String,
       /// 代码块 `TopBorder` (`┌─┐`) 所在全局行号（点击吸附栏跳转的目标行）。
       pub(crate) top_border_row: usize,
       /// 触发吸附的起始行：等于 `Divider` 行的下一行（即第一行代码正文，或紧邻 `Header` 之下），
       /// 确保 `scroll >= body_start` 时原 `Header` 已完全滚出视口，绝不同屏重复出现两个头部。
       pub(crate) body_start: usize,
       /// 退出吸附的行上限：等于 `BottomBorder` (`└─┘`) 所在行（半开区间 `[body_start, block_end)`）。
       /// 当 `scroll == bottom_border_row`（只剩底边框在顶行）时自动取消吸附。
       pub(crate) block_end: usize,
   }
   ```
   **快照收集逻辑**（在 `snapshot::build` 构建完每个 `BlockPaint::Markdown` 时扫描 `prefix` + `tail`）：
   - 遇到 `CodeLineKind::TopBorder`：记录 `pending_top = Some(global_row)`；
   - 遇到 `CodeLineKind::Header { block_index, lang, .. }`：记录 `pending_header = Some((block_index, lang.clone(), global_row))`；
   - 遇到 `CodeLineKind::Divider`：记录 `body_start = global_row + 1`；
   - 遇到 `CodeLineKind::BottomBorder`：若 `pending_header` 存在且 `body_start < global_row`（至少有 1 行正文，避免空块吸附），推入 `CodeBlockRange { top_border_row: pending_top.unwrap_or(header_row), body_start, block_end: global_row, .. }` 并清空 pending 状态。

2. **`StickyCodeRow`** & 扩展 `StickyHeaders`（`src/ui/main_content/lx/history/sticky.rs`）：
   ```rust
   /// 置顶代码块单行吸附描述符（位于用户消息置顶行正下方或第 0 行，与 `StickySummaryRow` 互斥）。
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct StickyCodeRow {
       /// 屏幕矩形（高度恒为 1，整区宽度，绘制时扣除右侧滚动条列）。
       pub rect: Rect,
       pub message_index: usize,
       pub message_id: String,
       pub part_index: usize,
       pub block_index: usize,
       pub lang: String,
       /// 代码块 `TopBorder` 起始行（点击非复制区跳回此行）。
       pub top_border_row: usize,
   }

   #[derive(Debug, Clone, PartialEq, Eq, Default)]
   pub(crate) struct StickyHeaders {
       pub(crate) prompt: Option<StickyRow>,
       pub(crate) summary: Option<StickySummaryRow>,
       pub(crate) code_block: Option<StickyCodeRow>,
   }
   ```

#### 2.3.2 判定与双 pass 防抖（`sticky.rs` & `history.rs`）

- 二分查询（`sticky.rs`）：
  ```rust
  /// 查找 `scroll` 是否严格落在某个代码块正文 `[body_start, block_end)` 内。
  pub(super) fn code_block_at(
      ranges: &[CodeBlockRange],
      scroll: usize,
  ) -> Option<&CodeBlockRange> {
      let idx = ranges
          .partition_point(|range| range.body_start <= scroll)
          .checked_sub(1)?;
      let range = ranges.get(idx)?;
      (scroll < range.block_end).then_some(range)
  }
  ```
- 双层让位（`src/ui/main_content/lx/history.rs:472-508`）：
  - Layer 1（第 0 行）：保持现有 `sticky_candidate` 用户消息置顶判定不变；
  - Layer 2（第 `reserved` 行，要求 `reserved == 0` 时 `full_height >= MIN_HEIGHT` (4)，`reserved == 1` 时 `full_height >= MIN_HEIGHT_DOUBLE` (5)）：
    1. 先检查 `sticky::summary_at(&snapshot.summary_expanded_ranges, view.scroll)`（现有逻辑不变）；
    2. `else if let Some(first_code) = sticky::code_block_at(&snapshot.code_block_ranges, view.scroll)`：
       - 计算 `body_after_2`（高度减 1）、`scroll_2 = scroll_for(body_after_2.height)`；
       - 双重校验：`prompt_still_valid`（Layer 1 仍成立）且 `code_still_valid`（`code_block_at(..., scroll_2)` 仍命中同一个 `(message_index, part_index, block_index)`）；
       - 成立则提交 `view.body = body_after_2`、`view.scroll = scroll_2`、`view.sticky_code = Some(StickyCodeRow::from_range(Rect::new(area.x, area.y + reserved, area.width, 1), first_code))`；
       - 若不成立且 `chosen_prompt.is_none()`，设置 `view.suppressed = position` 防抖（与 `summary` 对称）。

> 为什么 `summary` 与 `code_block` 天然互斥？
> 因为 `summary_expanded_ranges` 仅覆盖工具调用步骤（`ToolCallView`），而 `code_block_ranges` 仅来源于 `PartKind::Text`（助手 Markdown 正文），二者行区间严格不相交。

#### 2.3.3 吸附栏绘制（`sticky.rs`）

在 `render_sticky_overlay` 中继 `headers.prompt`、`headers.summary` 之后绘制 `headers.code_block`：
- 背景整行铺 `style::chat_sticky_bg()`（与用户消息置顶行、大折叠置顶行视觉统一，明确区分「固定吸附栏」与「下方滚动正文」）；
- 宽度计算扣除右侧滚动条（调用现有 `content_rect(row.rect)`）；
- 左侧留 `STEP_GUTTER = 2` 列空白（铺 `chat_sticky_bg`），右侧用 `code_block::build_header_layout(&row.lang, code_cols, Some(bg))` 绘制 `│ <lang> ... [c] │`，保证：
  - 左框 `│`、语言名、`[c]`、右框 `│` 与下方代码块边框**像素级逐列对齐**；
  - 直写 `Buffer`（表现层，不进 `Grid`），永不污染聊天选区与框选复制！

#### 2.3.4 命中测试与点击分发（`history_hit.rs`、`event/mouse/hit.rs`、`app/update/chat/sticky.rs`）

1. **`LxChatHit` 新增变体**（`src/ui/main_content/lx/history_hit.rs`）：
   ```rust
   pub enum LxChatHit {
       PromptHeader { surface: StickyTargetSurface, target_row: usize },
       SummaryHeader { surface: StickyTargetSurface, message_id: String, anchor_call_id: String, header_start: usize },
       /// 点击代码块顶部吸附栏的非按钮区域：跳回该代码块 `TopBorder` 起始行。
       CodeBlockHeader { surface: StickyTargetSurface, target_row: usize },
       StickyBlocked,
       JumpBottom,
       CopyCode(String),
   }
   ```
2. **`sticky_hit_for_view` 命中逻辑**（紧接 `summary` 判断之后）：
   ```rust
   if let Some(code) = view.sticky_code.as_ref()
       && code.rect.contains((column, row).into())
   {
       let content = history::content_rect(code.rect);
       let gutter = u16::try_from(history::STEP_GUTTER).unwrap_or(2);
       let code_x = content.x.saturating_add(gutter);
       let code_w = usize::from(content.width.saturating_sub(gutter));
       if code_w > 0 {
           let layout = crate::ui::markdown_render::code_block::build_header_layout(
               &code.lang,
               code_w,
               None,
           );
           let btn_start = code_x.saturating_add(layout.button_cols.0);
           let btn_end = code_x.saturating_add(layout.button_cols.1);
           if column >= btn_start && column < btn_end {
               // 命中 [c] 复制按钮：直接提取原始代码；空块返回 StickyBlocked 阻断穿透且不跳转。
               if let Some(raw) = extract_sticky_code_source(source, code)
                   && !raw.is_empty()
               {
                   return Some(LxChatHit::CopyCode(raw));
               }
               return Some(LxChatHit::StickyBlocked);
           }
       }
       // 点击吸附栏其他任意位置：参考用户消息置顶跳转逻辑，跳回代码块 TopBorder 起始行。
       let max_top = view
           .total_rows
           .saturating_sub(usize::from(view.body.height));
       return Some(LxChatHit::CodeBlockHeader {
           surface,
           target_row: code.top_border_row.min(max_top),
       });
   }
   ```
   其中 `extract_sticky_code_source` 校验 `message.id == code.message_id`，读取 `message.parts.get(code.part_index)`（确认 `PartKind::Text`），再调用 `code_block::extract_code_block(&part.content, code.block_index)`。
3. **点击状态更新**（`src/event/mouse/hit.rs` & `src/app/update/chat/sticky.rs`）：
   - `LxChatHit::CodeBlockHeader { surface, target_row }` 直接复用 `update::jump_sticky_prompt(state, pane_id, surface, target_row)`（可重命名或保留别名 `jump_sticky_row`）：
     - 设置 `follow_bottom = false`
     - 设置 `scroll = target_row` / `viewport_top = target_row`
     - 清空 `suppressed_prompt_header = None`
     - 清空选区 `clear_lx_selection`
   - 跳转完成后，代码块 `TopBorder` 与 `Header` 回到视口第 0/1 行，此时 `scroll <= top_border_row < body_start`，代码块吸附栏自动消失（零闪烁、不重复显示）！

> 跳转后的一点边界考量：如果该代码块上方有一条用户消息，跳转到 `top_border_row` 后，Layer 1 用户消息置顶行仍然存在（占第 0 行），`view.body` 从第 1 行开始，代码块 `TopBorder` 正好紧贴用户消息置顶行正下方完整展示——与用户期望完全吻合！同时 `max_top` 使用 `view.body.height` 计算，与 `PromptHeader` 一致。

---

## 3. Pillar B：`assets/web.html` 多 Agent 用量统计（对齐 `cc-switch`）

### 3.1 Build 阶段 Task 0：`cc-switch` 本地拉取、双 MCP 初始化与源码核对

因为当前 Plan 模式禁用终端命令且 `/Users/yonah/projects/reference/cc-switch` 尚未克隆，进入 Build 模式后的 **Task 0** 必须先执行：

1. 克隆最新上游代码到参考目录：
   ```bash
   git clone https://github.com/farion1231/cc-switch.git /Users/yonah/projects/reference/cc-switch
   ```
   （若目录已存在则执行 `git -C /Users/yonah/projects/reference/cc-switch pull --ff-only`。）
2. 使用两个代码检索 MCP 初始化 `/Users/yonah/projects/reference/cc-switch`：
   - `codebase-memory-mcp`: `index_repository(repo_path="/Users/yonah/projects/reference/cc-switch", mode="full")`
   - `codegraph`: 运行 `codegraph` 索引/初始化命令（或确认 `.codegraph/` 生成）并调用 `codegraph_explore(projectPath="/Users/yonah/projects/reference/cc-switch", query="session_usage codex opencode antigravity calculator")` 验证可用。
3. 核对清单（以拉取到的最新 `cc-switch` 源码为准，若与下述调研基线有细微更新如新模型价格/新表字段/新倍率，立即同步修正实现与 `design.md`）：
   - `src-tauri/src/services/session_usage.rs`（Claude Code 扫描路径、去重、过滤、request_id 前缀）
   - `src-tauri/src/services/session_usage_codex.rs`（Codex JSONL 事件解析、`last_token_usage` / `total_token_usage`、`service_tier`、`>272k` 长上下文与 `fast` / `ultrafast` 倍率）
   - `src-tauri/src/services/session_usage_opencode.rs`（OpenCode `opencode.db` V1/V2 表结构、`tokens`/`cost`/`model`/`providerID` 字段、去重 ID）
   - `src-tauri/src/services/session_usage_antigravity.rs`（Antigravity 双目录扫描、`transcript_full.jsonl`、`conversation_summaries.db`、`conversations/<id>.db` protobuf 提取字段号、模型别名回退、`unknown` 费用为 `0.0` 还是 `None`）
   - `src-tauri/src/proxy/usage/calculator.rs` & `src-tauri/src/services/sql_helpers.rs`（`CACHE_INCLUSIVE_APP_TYPES`、公式、内置模型价格表）

---

### 3.2 数据库迁移设计（`SCHEMA_V57 -> SCHEMA_V58`）

#### 3.2.1 迁移原则

- `src/db/mod.rs` 当前 `SCHEMA_VERSION = 57`，本次顺延至 **`58`**（合并前再次核对 `SCHEMA_VERSION` 防冲突）。
- **纯增量 DDL，不重建 `usage_log` 表**：零数据迁移风险，无需关闭外键或 `DROP TABLE`！
- 现有 `usage_log` 的 `purpose CHECK('chat'|'subagent'|'compaction'|'title'|'recap')` 与 `status CHECK('success'|'error'|'aborted')` 完整兼容外部 Agent 记录（Claude Code 子代理写 `'subagent'`，其余写 `'chat'`，状态写 `'success'`）。

#### 3.2.2 `SCHEMA_V58` SQL（`src/db/migration/schema/recent.rs` + `src/db/migration/mod.rs`）

```sql
-- v58: usage_log 新增 agent 维度，并新增外部 Agent 用量扫描增量游标表
ALTER TABLE usage_log
    ADD COLUMN agent TEXT NOT NULL DEFAULT 'lx'
    CHECK (agent IN ('lx', 'claude_code', 'codex', 'opencode', 'antigravity'));

CREATE INDEX IF NOT EXISTS idx_usage_log_agent_created
    ON usage_log(agent, created_at_ms DESC, id DESC);

CREATE TABLE IF NOT EXISTS external_usage_sync_state (
    agent         TEXT    NOT NULL CHECK (agent IN ('claude_code', 'codex', 'opencode', 'antigravity')),
    source_path   TEXT    NOT NULL,
    mtime_ms      INTEGER NOT NULL,
    file_size     INTEGER NOT NULL,
    cursor_text   TEXT    NOT NULL DEFAULT '',
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (agent, source_path)
);
```

> 关键保护：`Database::backfill_usage_costs`（`src/db/usage/mod.rs`）的 SQL 必须增加 **`AND agent = 'lx'`** 条件！否则每次打开 Usage 页，`lx` 的 `resolve_billing_pricing` 可能会因为本地 Codex OAuth `$0` 规则或缺失自定义配置而改写外部 Agent 的费用记录。

---

### 3.3 统一 Token 口径与 `cc-switch` 计费映射

`lx-tui` 现有 `usage_log` 与 SQL 聚合（`src/db/usage/queries.rs:57`）的权威不变量为：
- `input_tokens` = **总输入 Token（包含 `cache_read_tokens + cache_write_tokens`）**
- `fresh_input` = `MAX(0, input_tokens - cache_read_tokens - cache_write_tokens)`
- `total_tokens` = `input_tokens + output_tokens`（即 `Tokens Processed = fresh_in + cache_read + cache_write + output`）
- `cache_hit_rate` = `cache_read / (fresh_in + cache_read + cache_write)` = `cache_read / input_tokens`（当 `input_tokens > 0`）
- `output_tokens` 已包含 reasoning / thinking tokens，绝不重复叠加。

因此各 Agent 入库映射如下：

| Agent (`usage_log.agent`) | 原始语义（`cc-switch`） | 入库 `input_tokens` 换算 | `cache_read` / `cache_write` | `output_tokens` | 计费规则（严格对齐 `cc-switch`） |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `lx` | 总输入（inclusive） | 原样 | 原样 | 原样（含 reasoning） | 原有 `resolve_billing_pricing` + `reported_cost_nano_usd` |
| `claude_code` | 新鲜输入（fresh） | `fresh_in + cache_read + cache_write` | `cache_read_input_tokens` / `cache_creation_input_tokens` | `output_tokens` | 目录单价：`(fresh_in*P_in + out*P_out + cr*P_cr + cw*P_cw) / 1e6` |
| `codex` | 总输入（inclusive） | `raw_input`（clamp `cached <= raw_input`） | `cached_input.min(raw_input)` / `0` | `output_tokens` | 规范化模型名 -> 目录单价 -> 若 `total_input > 272_000`：`2x` 输入与缓存、`1.5x` 输出 -> 再乘 `service_tier`（`fast`）倍率 |
| `opencode` | 新鲜输入（fresh） | `fresh_in + cache_read + cache_write` | `cache.read` / `cache.write` | `output + reasoning`（核对 Task 0 `cc-switch` 实现是否已含 reasoning） | 若 `opencode.db` 实报 `cost > 0` 直接采纳 `total_cost_usd = cost`；否则按目录单价计算 |
| `antigravity` | 新鲜输入（fresh） | `fresh_in + cache_read` | `cache_read_tokens` / `0` | `output_tokens`（已含 thinking） | 去 effort 后缀 + 别名回退（`gemini-4-hydrogen-orchestrator` / `gemini-flash-worker-agy` / `gemini-4-hydrogen-tiered-high` -> `gemini-4-hydrogen`；`gemini-*-flash-tiered` -> `gemini-*-flash`）；无法解析归 `unknown` 记 `$0` |

> 检验公式一致性：
> 对 `claude_code`（设 `fresh=100, cr=800, cw=100, out=50`）：入库 `input_tokens = 1000, cache_read = 800, cache_write = 100, output = 50`。
> 查询层算出的：
> - `fresh_input = MAX(0, 1000 - 800 - 100) = 100` ✅
> - `total_tokens = 1000 + 50 = 1050`（等价 `100 + 800 + 100 + 50`） ✅
> - `cache_hit_rate = 800 / 1000 = 80%` ✅
> 零 SQL 分叉，前端 8 张汇总卡与 4 层堆叠趋势图天然精确！

---

### 3.4 外部 Agent 扫描器架构（新增 `src/usage_external/`）

目录划分遵循 `docs/standards/project-directory-structure.md` 与 `docs/standards/code-writing-standards.md`（测试全部放外部 `tests.rs`）：

```text
src/usage_external/
  mod.rs           协调器 ExternalUsageSyncCoordinator（冷却锁、per-agent 隔离容错、workspace cwd 反查、批量事务入库）
  claude.rs        Claude Code (~/.claude/projects/**/*.jsonl) 解析与 message.id 去重
  codex.rs         Codex (~/.codex/sessions & archived_sessions *.jsonl) 解析与 delta/去重
  opencode.rs      OpenCode (~/.local/share/opencode/opencode.db) 只读 SQLite V1+V2 解析
  antigravity.rs   Antigravity (~/.gemini/antigravity[-cli]/brain + 只读 sqlite/protobuf 模型恢复) 解析
  pricing.rs       外部 Agent 模型规范化、别名回退、Codex 长上下文/Fast 倍率与目录计费
  tests.rs         单元测试入口（或 tests/ 子目录按 agent 分文件）
```

#### 3.4.1 核心协调器与批量入库（`src/usage_external/mod.rs`）

```rust
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::db::{Database, ExternalSyncCursor, ExternalUsageRow, UsageAgent};

/// 自动同步冷却窗口（避免高并发或短时间连续切换筛选条件时反复扫盘）。
const SYNC_COOLDOWN: Duration = Duration::from_secs(5);

static LAST_SYNC: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

#[derive(Debug, Default, Clone)]
pub struct ExternalSyncReport {
    pub skipped_by_cooldown: bool,
    pub inserted_or_updated: usize,
    pub per_agent_errors: Vec<(UsageAgent, String)>,
}

/// 在 `spawn_blocking` 中调用：按冷却窗口增量扫描四个外部 Agent 并将新记录写入 `usage_log`。
/// 单个 Agent 目录缺失、权限不足或某条日志损坏只记录 tracing::warn，绝不阻断其余 Agent 或 API 返回。
pub fn sync_external_usage(db: &Database, force: bool) -> ExternalSyncReport {
    let lock = LAST_SYNC.get_or_init(|| Mutex::new(None));
    {
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !force
            && guard.is_some_and(|last| last.elapsed() < SYNC_COOLDOWN)
        {
            return ExternalSyncReport {
                skipped_by_cooldown: true,
                ..Default::default()
            };
        }
        *guard = Some(Instant::now());
    }

    let Some(home) = dirs::home_dir() else {
        return ExternalSyncReport::default();
    };
    let workspaces = load_workspace_prefix_map(db);
    let mut report = ExternalSyncReport::default();

    run_agent_sync(db, UsageAgent::ClaudeCode, &workspaces, &mut report, |cursors| {
        claude::scan(&home, cursors)
    });
    run_agent_sync(db, UsageAgent::Codex, &workspaces, &mut report, |cursors| {
        codex::scan(&home, cursors)
    });
    run_agent_sync(db, UsageAgent::Opencode, &workspaces, &mut report, |cursors| {
        opencode::scan(&home, cursors)
    });
    run_agent_sync(db, UsageAgent::Antigravity, &workspaces, &mut report, |cursors| {
        antigravity::scan(&home, cursors)
    });

    report
}
```

#### 3.4.2 四个 Agent 解析器关键逻辑

1. **Claude Code（`src/usage_external/claude.rs`）**：
   - 扫描根：`~/.claude/projects/`，递归匹配 `*.jsonl`（覆盖 `<proj>/*.jsonl`、`<proj>/<sid>/subagents/*.jsonl`、`<proj>/<sid>/subagents/workflows/wf_*/*.jsonl`）。
   - 增量跳过：对比 `external_usage_sync_state` 的 `(mtime_ms, file_size)`，一致直接跳过该文件。
   - 逐行解析 JSON，仅保留 `type == "assistant"` 且包含 `message.usage` 与 `message.id` 的记录：
     - `input = usage.input_tokens`（fresh）
     - `output = usage.output_tokens`
     - `cache_read = usage.cache_read_input_tokens`
     - `cache_write = usage.cache_creation_input_tokens`
     - **过滤**：`input + output + cache_read + cache_write > 0`（任何计费 token > 0 即入库，避免 ~4.1% subagent 漏记）。
     - **文件内按 `message.id` 去重**（流式写入会产生多条同 `message.id` 的中间帧）：优先保留 `stop_reason.is_some()` 的记录；若均无或均有，取 `output_tokens` 更大者。
     - `external_id = format!("ext:claude:{message_id}")`；使用 `ON CONFLICT(external_id) DO UPDATE`（当流式记录从中间态更新为带 `stop_reason` 的最终态时自动刷新 token 与费用！）。
     - `purpose`：路径含 `/subagents/` 时为 `UsagePurpose::Subagent`，否则 `UsagePurpose::Chat`。
     - `provider = "anthropic"`，`session_id = record.sessionId`（回退文件名 stem），`cwd = record.cwd`。

2. **Codex（`src/usage_external/codex.rs`）**：
   - 扫描根：`~/.codex/sessions/YYYY/MM/DD/*.jsonl` 与 `~/.codex/archived_sessions/*.jsonl`。
   - 增量跳过：同 `(mtime_ms, file_size)`。
   - 单文件顺序状态机维护：`thread_id`（来自 `session_meta`）、`cwd`（来自 `session_meta`）、`current_model` 与 `current_service_tier`（来自 `turn_context`）、`prev_total`（累计快照）与 `last_total_sig`（防重复快照签名）。
   - 遇到 `event_msg` 且 `payload.type == "token_count"`：
     - 优先取 `info.last_token_usage`；缺失时计算 `info.total_token_usage - prev_total`（差值任一为负则忽略）；
     - 若本次 `total_token_usage` 的 `(input, cached, output, total)` 与 `last_total_sig` 完全一致，视为重复快照直接跳过；
     - `cached = raw_cached.min(raw_input)`（严格 clamp）；
     - 入库 `input_tokens = raw_input`（Codex 原生 inclusive，不再重复加 `cached`）、`cache_read_tokens = cached`、`cache_write_tokens = 0`、`output_tokens = raw_output`；
     - 计费调用 `pricing::calculate_codex_cost(model, raw_input, raw_output, cached, service_tier)`（含 `> 272_000` 长上下文倍率与 Fast 倍率）；
     - `external_id = format!("ext:codex:{session_id}:{event_index}")`（`event_index` 为该文件内有效 `token_count` 序号，确保幂等）。

3. **OpenCode（`src/usage_external/opencode.rs`）**：
   - 数据库定位：优先环境变量 `OPENCODE_DB`；否则 `${XDG_DATA_HOME:-$HOME/.local/share}/opencode/opencode.db`（全平台一致，遵守 `cc-switch` 规则）。
   - **严格只读打开**：
     ```rust
     let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
     let conn = Connection::open_with_flags(&db_path, flags)?;
     conn.busy_timeout(Duration::from_millis(500))?;
     conn.execute_batch("PRAGMA query_only = ON;")?;
     ```
     绝不对外部 `opencode.db` 执行任何写操作或 WAL checkpoint！
   - 增量判断：检查 `opencode.db` 与同目录 `opencode.db-wal` 的最大 `mtime_ms` 与总 `file_size`（防止 WAL 模式下主文件 mtime 未变导致漏同步！）。
   - **同时兼容 V1 与 V2 表**（修复 `cc-switch` Issue #8558 混合库卡死问题）：
     - 通过 `sqlite_master` 探测是否存在 `message` + `session`（V1）以及 `session_message` + `session_v2`（V2），**两套表若同时存在则分别扫描并用 `msg_id` 去重合并**；
     - 解析 assistant JSON payload 中的 `tokens.{input, output, reasoning, cache.{read, write}}`、`cost`、`modelID`/`model.modelID`、`providerID`/`model.providerID`、`time.created`；
     - `stored_input = fresh_input + cache_read + cache_write`；
     - 费用：若实报 `cost > 0.0` 直接写入 `total_cost_usd = Some(cost)`，否则走目录单价；
     - `external_id = format!("ext:opencode:{msg_id}")`。

4. **Antigravity (`agy`)（`src/usage_external/antigravity.rs`）**：
   - 双根目录扫描：`~/.gemini/antigravity-cli/brain/<sid>/.system_generated/logs/transcript_full.jsonl` 与 `~/.gemini/antigravity/brain/<sid>/.system_generated/logs/transcript_full.jsonl`；同一 `<sid>` 跨双目录出现时只保留较新/较完整的一份，杜绝双计！
   - 模型恢复（只读 SQLite + 轻量 Protobuf wire parser，零新增重依赖）：
     - 若 JSONL 步内缺少模型名，只读打开 `conversation_summaries.db` 或 `conversations/<sid>.db`，解析 `steps.metadata` 的 protobuf wire bytes（按 Task 0 核对 `cc-switch` 精确 field number 提取 `gen_metadata` 中的 model 字符串）。
   - 仅提取终态完成的 `PLANNER_RESPONSE` 步骤：
     - `input_tokens` 为 fresh，`cache_read_tokens` 独立，`output_tokens` 已含 thinking；
     - 入库 `stored_input = fresh_input + cache_read_tokens`、`cache_write_tokens = 0`、`output_tokens = raw_output`；
     - 去重键 `(session_id, step_index)` -> `external_id = format!("ext:agy:{session_id}:{step_index}")`，`ON CONFLICT(external_id) DO UPDATE` 实现 last-wins 覆盖更新；
     - 模型名剥离 effort 后缀，按 `cc-switch` 别名表回退（`gemini-4-hydrogen-orchestrator` / `gemini-flash-worker-agy` / `gemini-4-hydrogen-tiered-high` -> `gemini-4-hydrogen`；`gemini-*-flash-tiered` -> `gemini-*-flash`），无法解析则记 `model = "unknown"`、费用 `$0`；
     - `provider = "google"`。

#### 3.4.3 Workspace 路径反查（`load_workspace_prefix_map`）

- 扫描前从 `lx-tui` 的 `workspace` 表加载全部本地工作区 `(normalized_path, workspace_id)`，按路径长度降序排列；
- 当外部日志携带 `cwd`（如 Claude Code `record.cwd`、Codex `session_meta.cwd`、OpenCode `session.directory`）时，做路径规范化后的最长目录前缀匹配：命中则写入 `usage_log.workspace_id`，未命中则写 `None`（绝不向 `workspace` 表自动插入新工作区）。

---

### 3.5 DB 查询层与 HTTP API 契约更新

#### 3.5.1 `src/db/usage/mod.rs` 与 `src/db/usage/queries.rs`

1. **新增枚举与聚合结构**：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
   #[serde(rename_all = "snake_case")]
   pub enum UsageAgent {
       #[default]
       Lx,
       ClaudeCode,
       Codex,
       Opencode,
       Antigravity,
   }

   impl UsageAgent {
       pub fn as_str(&self) -> &'static str {
           match self {
               Self::Lx => "lx",
               Self::ClaudeCode => "claude_code",
               Self::Codex => "codex",
               Self::Opencode => "opencode",
               Self::Antigravity => "antigravity",
           }
       }

       pub fn parse(raw: &str) -> Option<Self> {
           match raw.trim() {
               "lx" => Some(Self::Lx),
               "claude_code" => Some(Self::ClaudeCode),
               "codex" => Some(Self::Codex),
               "opencode" => Some(Self::Opencode),
               "antigravity" => Some(Self::Antigravity),
               _ => None,
           }
       }
   }

   #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
   #[serde(rename_all = "camelCase")]
   pub struct UsageAgentStats {
       pub agent: String,
       pub request_count: i64,
       pub input_tokens: i64,
       pub output_tokens: i64,
       pub cache_read_tokens: i64,
       pub cache_write_tokens: i64,
       pub total_tokens: i64,
       pub total_cost_usd: f64,
       pub avg_cost_per_request_usd: f64,
       pub success_rate: f64,
       pub avg_duration_ms: f64,
   }
   ```
2. **`UsageQuery` 扩展**：新增 `pub agent: Option<String>`；`build_where` 增加 `agent = ?` 过滤分支（`usage_filter_options` 查询 `agents` 列表时排除 `agent` 自身维度，与其他 4 个级联筛选项保持一致）。
3. **`UsageLogEntry` 扩展**：新增 `pub agent: String`；`usage_logs` 的 `SELECT` 增加 `u.agent`。
4. **新增 `Database::usage_agent_stats(&self, query: &UsageQuery) -> Result<Vec<UsageAgentStats>>`**：按 `agent` 分组统计请求数、四类 Token、总成本、均价、成功率与平均耗时，按 `total_cost_usd DESC, total_tokens DESC, request_count DESC` 排序。
5. **批量事务 Upsert**：`Database::upsert_external_usage_batch(&self, rows: &[ExternalUsageRow], cursors: &[ExternalSyncCursor]) -> Result<usize>` 在单事务内写入 `usage_log`（`INSERT INTO usage_log (...) VALUES (...) ON CONFLICT(external_id) DO UPDATE SET ...`）并同步更新 `external_usage_sync_state`，保证数据与游标原子提交。

#### 3.5.2 HTTP API 更新（`src/settings/service/usage.rs` & `src/settings/service/home.rs`）

- 所有 `/api/usage/*` 路由新增可选 query 参数：
  - `agent`: `"lx" | "claude_code" | "codex" | "opencode" | "antigravity"`（空或省略表示全部；非法值返回 `422`）
  - `sync`: `"1" | "true"` 时强制绕过 5 秒冷却重新扫盘（前端点击 `#refresh-btn` 时附带）
- **阻塞隔离**：在 `src/settings/service/handlers.rs` 中确认 `/api/usage/*` 是否已在 `spawn_blocking` 中运行（目前 `home.rs` 已用 `spawn_blocking`，若 `usage.rs` 在异步任务直跑则统一迁入 `spawn_blocking`，符合 `docs/standards/code-writing-standards.md` 阻塞 IO 不阻塞事件循环原则）。
- 新增路由 `GET /api/usage/agents` -> `Vec<UsageAgentStats>`。
- `GET /api/usage/overview` 返回结构扩展为：
  ```json
  {
    "summary": { ... },
    "daily": [ ... ],
    "models": [ ... ],
    "providers": [ ... ],
    "agents": [ ... ],
    "filters": { "agents": [...], "providers": [...], "models": [...], "workspaces": [...], "sessions": [...] }
  }
  ```
- `GET /api/home`：在其 `spawn_blocking` 内先调用 `usage_external::sync_external_usage(&db, false)`，再以 `UsageQuery { agent: None, .. }` 查询 365 天热力图与 7d/30d KPI——自然聚合全部 5 类 Agent，保持 Home 极简布局不变！

---

### 3.6 Web 前端设计（`assets/web.html`、`usage.js`、`usage.css`、`theme.css`、`i18n_dict.js`）

严格遵守 `docs/standards/html-assets.md`：
- 零外部请求、零内联 `<style>`/`<script>`、零 `innerHTML`（全量 `createElement` + `textContent`）；
- 静态 HTML 英文原文 + `data-i18n` 标记，简体中文映射集中进 `assets/i18n_dict.js`；
- Glass 主题覆盖集中放 `assets/theme.css`（`html[data-theme="glass"]` 前缀），支持 `.agent-group` 滑动指示块 `.seg-pill`。

#### 3.6.1 `assets/web.html` 结构变更

1. 在 `#view-usage .usage-controls` 顶部（时间范围 `.range-group` 旁或独立首行）新增 Agent 分段切换组：
   ```html
   <div id="usage-agent-group" class="range-group agent-group" role="group" aria-label="Agent source" data-i18n-aria>
     <button type="button" class="range-btn active" data-agent="" aria-pressed="true" data-i18n>All</button>
     <button type="button" class="range-btn" data-agent="lx" aria-pressed="false">lx</button>
     <button type="button" class="range-btn" data-agent="claude_code" aria-pressed="false">Claude Code</button>
     <button type="button" class="range-btn" data-agent="codex" aria-pressed="false">Codex</button>
     <button type="button" class="range-btn" data-agent="opencode" aria-pressed="false">OpenCode</button>
     <button type="button" class="range-btn" data-agent="antigravity" aria-pressed="false">Antigravity</button>
   </div>
   ```
2. 在 `#view-usage .usage-tabs` 新增第 4 个标签页：
   ```html
   <button type="button" class="provider-tab" data-tab="agents" id="tab-btn-agents" role="tab" aria-selected="false">Agent Stats (0)</button>
   ```

#### 3.6.2 `assets/usage.js` 关键逻辑

- `usageState` 新增：`agent: ''`、`agents: []`（来自 `overview.agents`）。
- 格式化工具 `formatAgentLabel(agent)`：
  - `'lx'` -> `'lx'`
  - `'claude_code'` -> `'Claude Code'`
  - `'codex'` -> `'Codex'`
  - `'opencode'` -> `'OpenCode'`
  - `'antigravity'` -> `'Antigravity'`
- `buildUsageParams(extra)`：当 `usageState.agent` 非空时追加 `params.set('agent', usageState.agent)`；手动点击 `#refresh-btn` 时传 `sync=1`。
- `renderLogsTable`：在 Time 与 Provider 之间新增 `Agent` 列，使用紧凑徽标 `<span class="agent-badge agent-badge-<agent>">` 展示可读名称。
- `renderAgentsTable`：渲染 `Agent Stats` 表（列：`Agent`、`Requests`、`Fresh Input`、`Output`、`Cache Read`、`Cache Write`、`Cache Hit Rate`、`Total Tokens`、`Total Cost`、`Avg Cost`）；点击某一行可直接将顶部 Agent 分段切换到该 Agent 查看细分趋势与日志！
- `usageFocusDateFromHome(dateKey)`：保持 `agent: ''`（All），与 Home 首页聚合口径一致。

#### 3.6.3 `assets/usage.css`、`assets/theme.css`、`assets/i18n_dict.js`

- `assets/usage.css`：为 `.agent-group` 提供响应式折行布局，为 `.agent-badge` 及 5 种 Agent 提供基于 `:root` CSS 变量的柔和语义色徽标（不写死裸色值）。
- `assets/theme.css`：在 `html[data-theme="glass"]` 规则下复用 `.range-group` 的 `.seg-pill` 滑动胶囊动效（在 `web.js` / `usage.js` 中复用现有 `initSegPill` / `positionSegPill`）。
- `assets/i18n_dict.js`：补充新增英文词条（`"Agent source"`、`"Agent"`、`"Agent Stats"`、`"Agent Stats ({n})"` 等）的简体中文映射。

---

## 4. 风险、边界与验证矩阵

### 4.1 关键风险与防护

| 风险点 | 防护措施 |
| :--- | :--- |
| 流式代码块未闭合时底边提前固化进 `stable_lines` | `BottomBorder` 仅在闭合围栏或 `finish_open_code_block`（仅 `tail` 与全量路径）产出，单测对比流式逐字节喂入与全量渲染逐行相等。 |
| 窄屏（`cols < 6`）代码块边框溢出或选区 `min > max` | 单一真源 `body_chrome_widths(cols)` + `selectable: content_min_col < content_max_col` + 宽度 1..=20 边界单元测试。 |
| 代码块吸附栏与大折叠/用户消息吸附层叠抖动 | 复用两轮 `scroll_2` 防抖校验与 `suppressed_prompt_header`，单测覆盖高度 3/4/5、滚动进入/退出、点 `[c]` 复制与点非按钮区跳转。 |
| 外部 `opencode.db` / `conversations/<id>.db` 并发锁冲突 | 严格 `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` + `PRAGMA query_only = ON` + 500ms `busy_timeout`，出错降级跳过不阻断其他 Agent。 |
| 重复导入导致外部用量翻倍 | 全局确定性 `external_id`（`ext:<agent>:<unique_key>`）+ `ON CONFLICT(external_id) DO UPDATE` + Antigravity 双目录按 `session_id` 去重。 |
| `lx` 的 `backfill_usage_costs` 误清零外部 Codex 费用 | `backfill_usage_costs` SQL 强制限定 `AND agent = 'lx'`。 |
| 静态资源 JS 语法/DOM ID 漂移 | 修改后必跑 `cargo test --test web_assets` 与 `src/settings/service/tests.rs`。 |

### 4.2 验收测试清单（所有测试放外部 `tests.rs`）

1. **Pillar A 单元测试**：
   - `src/ui/markdown_render/code_block/tests.rs`：全边框布局、语言左对齐/按钮右对齐、分割线、底边、窄屏 1..=12 列降级、流式增量未闭合/闭合逐行一致性。
   - `src/ui/main_content/lx/tests/selection_copy.rs`：框选拖拽跳过 `TopBorder`/`Header`/`Divider`/`BottomBorder` 及左右 `│ ` / ` │` 边框与对齐填充空格。
   - `src/ui/main_content/lx/history/tests/sticky.rs`：代码块吸附出现/隐藏区间 `[body_start, block_end)`、与用户消息双层叠放、高度阈值 4/5、防抖。
   - `src/ui/main_content/lx/history_hit/tests.rs`：点击吸附栏 `[c]` 复制原始代码（不跳转、空块阻断）、点击语言/空白区返回 `CodeBlockHeader { target_row: top_border_row }` 并正确滚动到位。
2. **Pillar B 单元测试与集成测试**：
   - `src/db/usage/tests.rs`：`SCHEMA_V58` 升级路径、`agent` 过滤、`usage_agent_stats`、upsert 幂等性、`backfill_usage_costs` 不影响非 `lx` 行。
   - `src/usage_external/tests.rs`（或 `tests/{claude,codex,opencode,antigravity,pricing}.rs`）：用临时目录构造 4 类 Agent 的真实格式样本（Claude subagent + 流式去重；Codex `last_token_usage` + delta + 重复快照 + `>272k` 长上下文与 Fast 计费；OpenCode V1+V2 混合只读 SQLite；Antigravity 双目录去重 + protobuf 模型恢复 + 别名回退 + last-wins 更新），验证 token 口径、费用与增量游标跳过。
   - `src/settings/service/tests.rs`：`/api/usage/overview` 含 `agents`、`/api/usage/agents`、`agent=` 筛选、`422` 非法 `agent` 参数、`/api/home` 全 Agent 聚合。
   - `tests/web_assets.rs`：`web.html` 脚本顺序、JS 语法校验、`getElementById` 静态 ID 完整性、零外链断言。
3. **最终项目级校验**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 精确范围测试 + 最终全量 `cargo test`
   - TUI 外观交互与浏览器 Web 看板效果由用户执行 `cargo run` 实机确认。

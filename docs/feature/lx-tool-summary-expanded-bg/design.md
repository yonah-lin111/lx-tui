# lx 消息列表大折叠（工具折叠摘要组）展开内容背景色：详细设计

> 状态：**已合并到 `dev`（自动化校验通过，待用户 `cargo run` 实机交互验收）**
> 日期：2026-11-30
> 目标模块：`src/ui/style/lx.rs`、`src/ui/main_content/lx/grid.rs`、`src/ui/main_content/lx/history/`
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/lx-message-block-display.md`
> 关联前置设计：`docs/feature/lx-tool-summary-collapse/design.md`、`docs/feature/lx-loading-summary-and-thinking-ux/design.md`
> 数据库变更：**无**（纯展示层渲染，不改 `src/db/`，不递增 `SCHEMA_VERSION`，不改 `src/app/` 状态结构）

---

## 1. 背景与目标

### 1.1 现状痛点

当前 `lx` 聊天历史区已经实现了 Claude Code 风格的过程步骤大折叠摘要组（`ToolSummary`，由 `src/ui/main_content/lx/history/tool_summary.rs` 与 `snapshot/steps.rs` 承担）：

- **折叠态**：显示 1..=3 行压暗摘要（如 `» Thought for 901ms, ran 3 shell commands · 1 failed`）；
- **展开态**：顶部摘要头切换为 `« ...`，紧贴其下展开内部全部步骤（`● Thought`、单工具卡、连续同名工具的 `■ Verb · N calls` 合并组，以及步骤间的空行）。

当前展开态的视觉缺陷在于：**展开后的内容区与外部正文、独立思考块、不可折叠工具卡（`Edit`/`Write`/`Ask`/`Plan`/子 Agent）共用完全相同的透明背景**。当一条助手消息同时包含多个展开的大折叠、独立 `Edit` 卡片和正式回答正文时，用户很难快速扫一眼分辨：

1. 哪一段属于刚才点开的 `« ...` 大折叠内部；
2. 大折叠在什么位置结束、从哪一行重新回到正式回答或 `Edit` 代码修改区。

### 1.2 参考标杆与 `lx-tui` 视觉层级

参考 Claude Code 暗色卡片的视觉层次，并结合 `lx-tui` 现有底色体系，建立清晰的四层背景对比：

| 视觉层级 | 对应内容 | 背景色 Token | 色值 | 说明 |
| --- | --- | --- | --- | --- |
| L1 最高强调 | `/rewind` 选中的目标消息/系统事件 | `style::chat_user_target_bg()` | `Indexed 24` | 深青蓝，选中态最高优先级 |
| L2 用户输入 | 普通用户消息 / `Edit`·`Write` 展开 diff 上下文 | `style::chat_user_bg()` / `style::chat_expanded_bg()` | `Indexed 236` (`#303030`) | 方便快速定位每轮用户提问 |
| L3 过程展开（**本次新增**） | 大折叠展开后的内容区 | `style::chat_summary_expanded_bg()` | **`Indexed 235` (`#262626`)** | 比用户消息略暗半档的柔和炭灰，明确界定折叠归属但不抢提问主次 |
| L0 默认透明 | 助手正文、折叠态 `» ...`、展开态顶行 `« ...`、组外空行、独立 `Edit`/`Write`/`Ask` 等 | `None`（终端默认透明） | 透明 | 保持终端原生透明基线 |

> 注：Steer / 子 Agent 私聊 / BTW 用户消息仍沿用各自低饱和色相底色（`#1b2a38` / `#272138` / `#32261a`），与炭灰 `Indexed 235` 色相完全错开。

---

## 2. 已确认的产品边界（Grill Me 收口）

以下 5 项核心边界决策已逐项与用户确认，作为本次实现的唯一行为口径：

| # | 决策维度 | 已确认行为 |
| --- | --- | --- |
| Q1 | 垂直覆盖范围 | **仅铺展开后的内容区域，顶部的 `« ...` 摘要头（无论 1 行还是折行到 2～3 行）保持透明底**；展开内容内部各步骤之间的空行（`self.spacer()`）**连续铺满同一底色**，形成完整的一块区域；组前后不额外增加上下 padding 空行，总行数与滚动几何零变化。 |
| Q2 | 水平覆盖范围与左边缘 | **从内容区第 0 列（`content.x`）铺满到滚动条列左侧（`content.right()`，滚动条那一列不铺）**，与用户消息底色块横向完全对齐；不改动内部任何卡片的缩进与折行宽度，不额外添加左竖线或左留白。 |
| Q3 | 背景色 Token 与色值 | 在 `src/ui/style/lx.rs` 新增独立语义函数 `chat_summary_expanded_bg()`（经 `src/ui/style.rs` 既有 `pub use lx::*;` 自动导出为 `style::chat_summary_expanded_bg()`），使用 **`Color::Indexed(235)`（`#262626`）**，比普通用户消息 `Indexed 236` 略暗半档、256 色原生兼容。 |
| Q4 | 适用视图范围 | **全部共用 `history::render` 的视图统一生效**：主对话（Main）、Subagent 详情页（Agents panel）、BTW 线程面板（BTW）、外部 Agent 详情页（External）。 |
| Q5 | 内部子卡片二次展开与层级 | 展开的大折叠内继续点开子卡片（如 `● Thought` 正文、`■ Run command` 输出、`■ Search` 命中、`■ Web search` 结果）时，**统一保持单层 `Indexed 235` 背景色，不做双层嵌套变色**；若未来某个子块单元格已自带显式 `bg`，补色逻辑保留其原有 `bg` 不覆盖。 |

---

## 3. 架构与核心数据流设计

### 3.1 为什么采用「快照记录行区间 + 绘制后补底色」架构

对比两种可能实现方案：

| 方案 | 做法 | 优缺点评估 |
| --- | --- | --- |
| 方案 A（侵入式逐块透传） | 修改 `BlockPaint`、`draw_thinking`、`tool::draw_animated`、`tool::draw_body_animated`、`tree::draw` 等十余个绘制函数，传入 `row_bg: Option<Style>` | ❌ 改动面极大（10+ 文件）；❌ 无法覆盖组内空行（空行无 `SnapBlock`，没有绘制函数会被调用）；❌ 会污染 `BlockKey` / 二级绘制缓存复用。 |
| **方案 B（推荐：快照记录区间 + `render` 后置非破坏性补底）** | 1. `snapshot/steps.rs` 在展开 `emit_step_range` 前后记录内容行区间 `(body_start, body_end)` 到 `HistorySnapshot::summary_expanded_ranges`；<br>2. `history/render.rs` 在完成视口内所有块绘制后，对 `summary_expanded_ranges` 与当前视口 `[scroll, viewport_end)` 的交集行调用 `grid.tint_row_bg_if_unset(...)`。 | ✅ **最小侵入**（仅触及 5 个核心生产文件，零 `app/` 状态改动、零 `tool/*` 改动）；<br>✅ **天然覆盖组内空行**（无需创建伪空行块）；<br>✅ **天然兼容局部滚动裁剪**（即使 `« ...` 头滚出屏幕上方，露出的展开内容行仍精准铺底）；<br>✅ **零缓存污染、零几何/命中偏移**；<br>✅ **四视图一次打通**（全部经 `render_source_inner`）。 |

### 3.2 完整数据流

```text
用户点击 » 摘要行
  └─ app::update::toggle_*_card -> LxChat::toggle_summary_group()
       └─ detail_expanded["summary:<anchor_call_id>"] = true

下一帧渲染（主对话 / Subagent / BTW / External）
  └─ history::render_source_inner(grid, rect, source, scroll, cache, ready)
       ├─ 1. content = content_rect(rect)       // 扣除最右 1 列滚动条槽
       ├─ 2. snapshot = cache.snapshot_source(content.width, source)
       │      └─ list_signature 含 summary_is_expanded -> 缓存自动失效并重建
       │      └─ snapshot::build -> Builder::steps()
       │           ├─ emit_summary_header(...)   // 推进 self.rows (+1..=3 行)，不入区间
       │           └─ if group.expanded:
       │                body_start = self.rows
       │                emit_step_range(...)     // 含内部所有块 + 块间 spacer 空行
       │                body_end = self.rows
       │                if body_end > body_start:
       │                    snapshot.summary_expanded_ranges.push((body_start, body_end))
       ├─ 3. 遍历视口内 entry / block -> block.paint.draw(grid, content, scroll, ...)
       │      // 所有字符、前景色、BOLD/DIM/UNDERLINED 修饰符写入 grid
       └─ 4. 后置补底：二分定位 summary_expanded_ranges 与 [scroll, viewport_end) 交集
              └─ 对交集内每个 content_row：
                   if let Some(y) = visible_row(content, scroll, content_row) {
                       grid.tint_row_bg_if_unset(content.x, y, content.width, style::chat_summary_expanded_bg());
                   }

lx.rs blit 到 ratatui Buffer
  ├─ 遍历 grid 每个 cell（含宽字符 CONTINUATION 单元格，同样写入 glyph.style）
  ├─ selection::paint_selection(buf, &grid, geom, sel)  // 选区叠加 REVERSED，在深灰底上清晰反显
  └─ 滚动条在 rect.right() - 1 独立绘制（不在 content 宽度内，保持透明）
```

---

## 4. 关键技术点与防坑分析

### 关键点 1：`Grid::set` 覆盖式写入陷阱（必须「先画块、后补底」）

查看 `src/ui/main_content/lx/grid.rs:168-172`：

```rust
pub(super) fn set(&mut self, x: u16, y: u16, ch: char, style: Style) {
    if let Some(index) = self.index(x, y) {
        self.cells[index] = Glyph { ch, style };
    }
}
```

`Grid::set` 会直接用新 `Style` **覆盖**整个单元格，而不是合并已有 `bg`。如果在 `block.paint.draw` **之前**铺底色，后续 `put` / `put_clipped` / `put_char` 写入 `Style { fg: Some(...), bg: None }` 时会把有字单元格的 `bg` 全部擦回 `None`，导致画面出现“文字下方抠空、空白处有底色”的严重花屏。

因此必须**在 `block.paint.draw` 全部完成之后**再执行补底操作。

### 关键点 2：`tint_row_bg_if_unset` vs 现有 `tint_row_bg`

现有 `Grid::tint_row_bg`（`grid.rs:235-241`）是给 `/rewind` 选中系统事件卡片用的，采用 `cell.style.patch(style)`，会强行覆盖单元格已有的 `bg`。

本次新增的 `Grid::tint_row_bg_if_unset` 语义更安全：

- **只读取 `style.bg`**（不覆盖前景、不增删任何 `BOLD`/`DIM`/`UNDERLINED` 修饰符）；
- **仅当 `cell.style.bg.is_none()` 时设置 `.bg(bg)`**：
  - 空白缩进格、行尾空白格、组内空行（`Glyph::blank()`）：`bg == None` → 补齐 `Indexed 235`；
  - 全部文本/图标/树线单元格（`●`、`■`、`├─`、`└─`、浅黄参数、压暗输出、链接、Thinking Markdown 语法高亮）：`bg == None` → 保留原 `fg` 与 `modifier`，补齐 `Indexed 235`；
  - 宽字符续格（`CONTINUATION`）：`bg == None` → 同步补齐 `Indexed 235`，在 `lx.rs:211-214` blit 时写入 `cell.set_style(glyph.style)`，避免中文/emoji 右半格漏底色；
  - 任何自带显式 `bg` 的单元格（防御性保护）：`bg.is_some()` → 保持原样不被覆盖。

### 关键点 3：多行摘要头（1..=3 行）严格不染色

`src/ui/main_content/lx/history/tool_summary.rs` 支持摘要头在窄宽下折为最多 3 行（`MAX_SUMMARY_LINES = 3`），并有末尾异常状态保底。

在 `snapshot/steps.rs` 中：

- `emit_summary_header` 先执行并把 `self.rows` 推进了 `header.rows`（1、2 或 3 行）；
- 紧接着才记录 `let body_start = self.rows;`。

因此无论摘要头是 1 行、2 行还是 3 行，摘要头全部严格位于 `body_start` 之前，绝对不会被染上背景色。

### 关键点 4：组内空行连续铺底，组外空行严格透明

- **组前空行**：在 `steps.rs:57-59`（`if has_previous { self.spacer(); }`）发生在 `emit_summary_header` 之前，行号 `< header_start < body_start` → 透明。
- **摘要头与首个展开块之间**：`emit_step_range(..., spacer_before_first: false)`，0 空行紧贴 → 视觉上「把手紧贴抽屉顶沿」。
- **组内块间空行**：`emit_step_range` 内部不同工具/思考块之间通过 `self.spacer()` 推进 `self.rows += 1`，这些空行严格落在 `[body_start, body_end)` 之内 → 连续铺满 `Indexed 235`，整块连贯不断裂。
- **组内同名合并组调用间分隔行 `  │  `**：属于 `ToolBody` 块自身行数，落在 `[body_start, body_end)` 之内 → 连续铺满 `Indexed 235`。
- **组后空行**：由下一个顶层块（如助手正文、`Edit` 卡、下一个大折叠）或下一条消息在 `body_end` 之后调用 `spacer()` 产生，行号 `>= body_end` → 透明。

### 关键点 5：局部滚动、长会话性能与边界裁剪

- **头部滚出视口**：当一个展开的大折叠高达 100 行，用户滚到中间位置时，`ToolSummaryHeader` 早已在 `scroll` 上方不可见。因为区间 `(body_start, body_end)` 独立存放在 `HistorySnapshot.summary_expanded_ranges` 中，`render_source_inner` 用 `partition_point(|&(_, end)| end <= scroll)` 直接定位第一个与视口相交的区间，时间复杂度 **`O(log G + visible_rows)`**（`G` 为展开摘要组数），对千条消息会话几乎零开销。
- **窄屏退化**：`content = content_rect(rect)` 在 `rect.width > 1` 时扣除最右 1 列滚动条槽，确保滚动条列永远保持透明；`rect.width == 1` 时退化为整宽（此时无独立滚动条槽）；`rect.width == 0 || rect.height == 0` 在函数入口直接返回。

### 关键点 6：缓存一致性与离屏流式节流

- **展开/收起大折叠**：`cache/signature.rs::step_signature` 已对可折叠工具写入 `u8::from(source.chat.summary_is_expanded(...))`，切换瞬间 `list_signature` 变化，重建 `HistorySnapshot` 与 `summary_expanded_ranges`。
- **组内子卡片展开/收起**（如点开 `● Thought`、`■ Run command`、`■ Search`、`■ Web search`）：`step_signature` 已包含 `reasoning_expanded` 与 `tool_signature` 的折叠位，快照重建后 `body_end` 自动随子卡片高度伸缩。
- **流式运行中展开**：展开后新工具/新输出持续追加时，快照重建后 `body_end` 自动增长，底色无缝覆盖新行。
- **离屏流式节流（`offscreen_stream_throttled`）**：命中节流时返回同一份旧 `Arc<HistorySnapshot>`，其 `entries` 与 `summary_expanded_ranges` 同源一致，不会出现块与底色错行。

### 关键点 7：选区高亮、文本复制与置顶用户行兼容

- **鼠标拖选复制（`selection.rs`）**：
  - `copy_text` / `unit_cell_range_opt` / `probe_row_cell` 复用 `render_source_ready` 并只读取 `glyph.ch`，`tint_row_bg_if_unset` 绝不修改 `glyph.ch`，因此复制文本、双击选词、三击选行、表格选区全部 100% 保持原样。
  - `paint_selection` 在 `lx.rs:225`（Grid blit 之后）对选中单元格追加 `Modifier::REVERSED`，在 `Indexed 235` 深灰底上反显清晰可读。
- **置顶用户消息行（`sticky`）**：`render_source_inner` 只绘制在 `view.body` 矩形内，置顶行在 blit 后直写 `area.y`，完全隔离不互相串色。

---

## 5. 逐文件详细设计与关键代码

### 5.1 文件改动清单与行数红线检查

| 文件 | 变更类型 | 当前行数 | 预计增量 | 预计行数 | 红线（≤1000 / 测试 ≤1500） |
| --- | --- | ---: | ---: | ---: | --- |
| `src/ui/style/lx.rs` | 修改 | 545 | +10 | ~555 | ✅ 安全 |
| `src/ui/main_content/lx/grid.rs` | 修改 | 257 | +14 | ~271 | ✅ 安全 |
| `src/ui/main_content/lx/history/snapshot.rs` | 修改 | 954 | +4 | ~958 | ✅ 安全 |
| `src/ui/main_content/lx/history/snapshot/steps.rs` | 修改 | 550 | +9 | ~559 | ✅ 安全 |
| `src/ui/main_content/lx/history/render.rs` | 修改 | 115 | +22 | ~137 | ✅ 安全 |
| `src/ui/style/tests.rs` | 修改 | 928 | +16 | ~944 | ✅ 安全 |
| `src/ui/main_content/lx/history/tests/tool_summary/mod.rs` | 修改 | 935 | +2 | ~937 | ✅ 安全（仅声明 `mod background;`） |
| `src/ui/main_content/lx/history/tests/tool_summary/background.rs` | **新增** | 0 | ~320 | ~320 | ✅ 安全（独立场景测试子模块） |
| `docs/standards/lx-message-block-display.md` | 修改 | 824 | +6 | ~830 | ✅ 同步规范 |
| `docs/standards/tui-design-requirements.md` | 修改 | 201 | +2 | ~203 | ✅ 同步规范 |

> 说明：`src/ui/style.rs` 当前 986 行，因第 18 行已有 `pub use lx::*;`，本次**无需修改 `src/ui/style.rs`**。

---

### 5.2 关键代码详设

#### 5.2.1 `src/ui/style/lx.rs`：新增大折叠展开背景语义 Token

位置：紧邻现有 `chat_expanded_bg()`（约 L171 之后）。

```rust
/// 工具折叠摘要组（大折叠）展开后内容区的整行背景（参考 Claude Code 暗色展开块，
/// 比普通用户消息底色 `Indexed 236` 略暗半档，避免与用户提问气泡混淆）。
pub fn chat_summary_expanded_bg() -> Style {
    Style::default().bg(Color::Indexed(CHAT_SUMMARY_EXPANDED_BG))
}

/// 大折叠展开内容区整行底色：`Indexed 235`（`#262626`）。
const CHAT_SUMMARY_EXPANDED_BG: u8 = 235;
```

#### 5.2.2 `src/ui/main_content/lx/grid.rs`：新增非破坏性行补底助手

位置：紧邻现有 `tint_row_bg`（约 L241 之后）。

```rust
    /// 为整段（`width` 列）中尚未设置背景色的单元格补齐底色，保留已有字符、
    /// 前景色、修饰符以及子块自带的显式底色（大折叠展开内容区底色）。
    pub(super) fn tint_row_bg_if_unset(&mut self, x: u16, y: u16, width: u16, style: Style) {
        let Some(bg) = style.bg else {
            return;
        };
        for offset in 0..width {
            if let Some(index) = self.index(x.saturating_add(offset), y)
                && self.cells[index].style.bg.is_none()
            {
                self.cells[index].style = self.cells[index].style.bg(bg);
            }
        }
    }
```

#### 5.2.3 `src/ui/main_content/lx/history/snapshot.rs`：快照记录展开区间

位置：`HistorySnapshot` 结构体（约 L121-135）。

```rust
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct HistorySnapshot {
    /// 每条时间线条目的起止行。
    pub(crate) entries: Vec<SnapEntry>,
    /// 每条消息的行区间（置顶行归属判定用；下标即消息下标）。
    pub(crate) messages: Arc<Vec<MessageRows>>,
    /// （消息索引, 步骤下标, (起始行, 行数)）：thinking 头部。
    pub(crate) thinking: Vec<(usize, usize, (usize, usize))>,
    /// 可折叠块的内容行区间。
    pub(crate) cards: Vec<CardRegion>,
    /// 展开态工具折叠摘要组的内容行区间 `[start, end)`（不含顶部 `« ...` 摘要头，
    /// 包含组内所有展开块及其间空行；按 `start` 严格递增且互不重叠）。
    pub(crate) summary_expanded_ranges: Vec<(usize, usize)>,
    /// 内容总行数（滚动上限用）。
    pub(crate) total_rows: usize,
}
```

#### 5.2.4 `src/ui/main_content/lx/history/snapshot/steps.rs`：构建期采集展开内容区间

位置：`Builder::steps` 中 `if group.expanded` 分支（约 L73-83）。

```rust
                if group.expanded {
                    let body_start = self.rows;
                    self.emit_step_range(
                        source,
                        message_index,
                        message,
                        group.start,
                        group.end,
                        false,
                        blocks,
                    );
                    let body_end = self.rows;
                    if body_end > body_start {
                        self.snapshot
                            .summary_expanded_ranges
                            .push((body_start, body_end));
                    }
                }
```

#### 5.2.5 `src/ui/main_content/lx/history/render.rs`：绘制后按视口交集补齐底色

位置：`render_source_inner`（约 L106 之后、`cache.mark_used` 之前），提取清晰的内部辅助函数 `tint_expanded_summary_rows` 保持主循环简洁：

```rust
    for entry in &snapshot.entries {
        // 整条在视口外：不排版、不绘制。
        if entry.end <= scroll || entry.start >= viewport_end {
            continue;
        }
        for block in &entry.blocks {
            let end = block.start.saturating_add(block.rows);
            if end <= scroll || block.start >= viewport_end {
                continue;
            }
            used.push(block.key);
            block
                .paint
                .draw(grid, content, scroll, block.start, source, block.source);
        }
    }
    tint_expanded_summary_rows(
        grid,
        content,
        scroll,
        viewport_end,
        &snapshot.summary_expanded_ranges,
    );
```

辅助函数实现：

```rust
/// 为视口内可见的展开大折叠内容行补齐整行底色（不含 `« ...` 摘要头、不含右侧滚动条列）。
///
/// 必须在全部块绘制完成之后调用：`Grid::set` 会覆盖单元格样式；使用 `tint_row_bg_if_unset`
/// 可在保留字符、前景色、修饰符与子块自带底色的前提下，连续覆盖内容行与组内空行。
fn tint_expanded_summary_rows(
    grid: &mut super::Grid,
    content: Rect,
    scroll: usize,
    viewport_end: usize,
    ranges: &[(usize, usize)],
) {
    if ranges.is_empty() || content.width == 0 {
        return;
    }
    let summary_bg = crate::ui::style::chat_summary_expanded_bg();
    let first = ranges.partition_point(|&(_, end)| end <= scroll);
    for &(range_start, range_end) in &ranges[first..] {
        if range_start >= viewport_end {
            break;
        }
        let vis_start = range_start.max(scroll);
        let vis_end = range_end.min(viewport_end);
        for content_row in vis_start..vis_end {
            if let Some(y) = super::visible_row(content, scroll, content_row) {
                grid.tint_row_bg_if_unset(content.x, y, content.width, summary_bg);
            }
        }
    }
}
```

---

## 6. 规范文档同步更新点

实现完成后需同步更新两份项目设计规范，保持文档与代码唯一真相一致：

1. **`docs/standards/lx-message-block-display.md`（§3.5「展开与收起」）**：
   - 补充说明：展开态保留顶部透明底摘要头 `« ...`（1..=3 行），其下展开的全部内容行（含内部步骤间空行及二次展开的子卡片）从第 0 列至滚动条左侧统一铺设 `style::chat_summary_expanded_bg()`（`Indexed 235`）单层整行背景；折叠态与组外空行保持透明；主对话 / Subagent 详情页 / BTW / 外部 Agent 详情页统一生效。
2. **`docs/standards/tui-design-requirements.md`（配色与样式例外条款）**：
   - 在默认不铺自绘背景的例外说明中登记 `style::chat_summary_expanded_bg()`（`Indexed 235`，大折叠展开内容整行底色）。

---

## 7. 测试设计矩阵

严格遵守 `AGENTS.md` 测试组织规范：

- 样式层测试写在 `src/ui/style/tests.rs`；
- 大折叠展开背景的端到端历史/渲染/滚动/多视图测试独立新建在 `src/ui/main_content/lx/history/tests/tool_summary/background.rs`，在 `mod.rs` 中以 `mod background;` 挂载，不把 `mod.rs` 撑超 1000 行。

### 7.1 测试用例详单

| 编号 | 模块 | 测试名 | 验证要点 |
| --- | --- | --- | --- |
| T1 | `ui::style::tests` | `chat_summary_expanded_bg_uses_indexed_235_distinct_from_user_bg` | `bg == Some(Color::Indexed(235))`、`fg == None`、修饰符为空、且 `bg != chat_user_bg().bg` |
| T2 | `history::tests::tool_summary::background` | `collapsed_summary_has_no_background` | 折叠态 `» ...` 整行与前后空行 `bg == None`，且 `snapshot.summary_expanded_ranges.is_empty()` |
| T3 | `history::tests::tool_summary::background` | `expanded_summary_tints_body_only_and_keeps_header_and_outer_spacers_transparent` | 展开态：`« ...` 头行整行 `bg == None`；展开体首行至末行全宽 `0..content.width` 均 `bg == Indexed(235)`；右侧滚动条列 `rect.right() - 1` 保持 `bg == None`；组前与组后空行及前后助手正文/`Edit` 卡保持 `bg == None` |
| T4 | `history::tests::tool_summary::background` | `expanded_summary_continuously_tints_internal_spacers_and_grouped_tool_separators` | 组内含 `Thought` + `Read x2`（合并组带 `  │` 分隔行）+ `Run command`：验证块间空行与 `  │` 行全部连续铺满 `Indexed 235`，无透明断层 |
| T5 | `history::tests::tool_summary::background` | `multiline_expanded_header_stays_transparent_while_body_is_tinted` | 窄宽使 `« ...` 摘要头折为 2～3 行：验证全部头部行均为 `bg == None`，紧接其下的第一行展开体开始铺 `Indexed 235` |
| T6 | `history::tests::tool_summary::background` | `expanded_summary_preserves_foreground_styles_and_wide_char_continuation_bg` | 验证展开区内绿方块 `■`、浅黄参数、失败红字、压暗输出、以及含中文/宽字符行的主格与 `CONTINUATION` 格均保留原前景/修饰符且同步获得 `Indexed 235` 底色 |
| T7 | `history::tests::tool_summary::background` | `nested_thought_and_command_expansion_keeps_uniform_single_layer_bg` | 在展开的大折叠内继续展开 `● Thought` 正文与 `■ Run command` 多行输出：整段（含新展开的思考正文与命令输出）全量统一 `Indexed 235`，且无双层变色 |
| T8 | `history::tests::tool_summary::background` | `scrolled_viewport_tints_visible_body_even_when_header_is_above_viewport` | 设置 `scroll` 使 `« ...` 摘要头完全滚出视口上方、视口只露出展开体中后段 + 组外后续正文：露出的展开体行全铺 `Indexed 235`，组外空行与后续正文 `bg == None` |
| T9 | `history::tests::tool_summary::background` | `streaming_running_expanded_summary_shows_bg_and_grows_with_new_steps` | 运行中展开大折叠立即铺底；流式追加新工具后缓存失效重建，新增步骤自动纳入背景区间 |
| T10 | `history::tests::tool_summary::background` | `collapsing_summary_clears_background_immediately` | 展开 → 再次收起 `toggle_summary_group` 后，`summary_expanded_ranges` 清空，渲染无残留底色 |
| T11 | `history::tests::tool_summary::background` | `subagent_and_btw_surfaces_apply_same_expanded_summary_bg` | 通过 `HistorySource::from_chat_surface(..., Subagent / Btw)` 渲染展开大折叠，验证与主对话行为 100% 一致 |
| T12 | `history::tests::tool_summary::background` | `tint_row_bg_if_unset_preserves_existing_cell_bg_and_modifiers` | 构造已带显式 `bg` 的单元格与无 `bg` 的单元格，调用 `grid.tint_row_bg_if_unset` 验证不覆盖已有 `bg` 且不破坏 `fg`/`modifier` |
| T13 | `history::tests::tool_summary::background` | `selection_copy_text_unchanged_inside_expanded_summary_bg` | 通过 `lx::render` + 选区反显确认选区在 `Indexed 235` 上正常叠加 `Modifier::REVERSED`，且提取文本不变 |

---

## 8. 风险、性能与回滚

- **视觉可读性风险**：在少数本身背景为 `#262626`–`#282c34` 的浅暗色终端主题上，`Indexed 235` 与终端底色对比度可能较轻。由于颜色收敛在单一常量 `CHAT_SUMMARY_EXPANDED_BG` 与单一函数 `style::chat_summary_expanded_bg()`，若用户实机 `cargo run` 验收觉得偏暗/偏浅，仅需改一行常量即可微调，零架构返工。
- **性能影响**：每帧只对视口内实际露出的展开摘要行做简单循环赋值（最坏 ≤ 视口高度 × 内容宽度，典型 < 50 × 120 次内存写），无额外堆分配；快照构建期每个展开组只追加一个 `(usize, usize)`（16 字节）。
- **回滚成本**：改动严格局部化在 5 个 UI 文件，无 DB/配置/状态结构变更，回滚零副作用。

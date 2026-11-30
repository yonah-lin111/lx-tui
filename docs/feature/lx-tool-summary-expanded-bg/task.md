# lx 消息列表大折叠展开内容背景色：任务拆解与执行清单

> 状态：**已合并到 `dev`（自动化校验通过，待用户 `cargo run` 实机交互验收）**
> 日期：2026-11-30
> 关联设计：`docs/feature/lx-tool-summary-expanded-bg/design.md`
>
> 已确认边界：
> 1. **垂直范围**：仅展开内容区铺底色，`« ...` 摘要头（1..=3 行）透明；组内块间空行连续铺底；组外不额外增减空行。
> 2. **水平范围**：从内容区第 0 列铺满至滚动条左侧（滚动条列透明）；不改变文字缩进与宽度，不加左竖线。
> 3. **背景色**：新增 `style::chat_summary_expanded_bg()` = `Color::Indexed(235)`（`#262626`），略暗于普通用户消息 `Indexed 236`。
> 4. **适用范围**：主对话、Subagent 详情页、BTW 面板、外部 Agent 详情页四处统一生效。
> 5. **内部嵌套**：大折叠内子卡片二次展开保持单层统一底色，不叠第二层；若单元格已有显式 `bg`，保留不覆盖。

---

## Task 1：新增语义样式 Token（`src/ui/style/lx.rs` + `src/ui/style/tests.rs`）

**目标**：建立唯一的大折叠展开背景色语义来源，禁止组件写死颜色，且不修改已达 986 行的 `src/ui/style.rs`。

- [x] 在 `src/ui/style/lx.rs`（紧邻 `chat_expanded_bg`）新增：
  - 常量 `const CHAT_SUMMARY_EXPANDED_BG: u8 = 235;`
  - 公共函数 `pub fn chat_summary_expanded_bg() -> Style { Style::default().bg(Color::Indexed(CHAT_SUMMARY_EXPANDED_BG)) }`
  - 确认通过 `src/ui/style.rs` 第 18 行 `pub use lx::*;` 自动导出为 `crate::ui::style::chat_summary_expanded_bg`。
- [x] 在 `src/ui/style/tests.rs` 新增单测 `chat_summary_expanded_bg_uses_indexed_235_distinct_from_user_bg`：
  - 断言 `bg == Some(Color::Indexed(235))`；
  - 断言 `fg == None` 且 `add_modifier.is_empty()` / `sub_modifier.is_empty()`；
  - 断言 `chat_summary_expanded_bg().bg != chat_user_bg().bg`。

**验收**：`rtk cargo test ui::style::tests::chat_summary_expanded_bg` 通过。

---

## Task 2：新增非破坏性行补底方法（`src/ui/main_content/lx/grid.rs`）

**目标**：为 `Grid` 提供绘制后安全补齐未设底色的方法，规避 `Grid::set` 覆盖式写入导致文字下方漏底的问题，同时保护子块自有 `bg`、前景色与修饰符。

- [x] 在 `src/ui/main_content/lx/grid.rs`（紧邻 `tint_row_bg`）新增：
  ```rust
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
- [x] 核对 `src/ui/main_content/lx.rs` 的 blit 路径：确认宽字符 `CONTINUATION` 格已经写入 `cell.set_style(glyph.style)`（已核实 L211-214 满足，无需改 `lx.rs`）。

**验收**：代码编译通过，无 clippy 警告。

---

## Task 3：快照采集展开摘要组内容行区间（`snapshot.rs` + `snapshot/steps.rs`）

**目标**：在 `HistorySnapshot` 构建阶段精准记录每个展开大折叠的纯内容行区间 `[body_start, body_end)`（不含顶部 1..=3 行 `« ...` 摘要头，包含组内所有块与内部空行）。

- [x] 在 `src/ui/main_content/lx/history/snapshot.rs` 的 `HistorySnapshot` 新增字段：
  ```rust
  pub(crate) summary_expanded_ranges: Vec<(usize, usize)>,
  ```
- [x] 检查全仓 `HistorySnapshot` 构造点（确认仅 `snapshot::build` 使用 `..HistorySnapshot::default()`，无其他手写字面量受影响）。
- [x] 在 `src/ui/main_content/lx/history/snapshot/steps.rs` 的 `Builder::steps` 中更新 `if group.expanded` 分支：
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
- [x] 确认 `snapshot.rs` 与 `snapshot/steps.rs` 行数均严格 ≤ 1000 行。

**验收**：`rtk cargo test ui::main_content::lx::history::tests::tool_summary` 既有测试全绿。

---

## Task 4：历史绘制层后置补齐视口内展开区底色（`src/ui/main_content/lx/history/render.rs`）

**目标**：在所有视口内块绘制完成后，按二分定位与视口交集，对可见的展开摘要内容行在 `content` 宽度内（不含右侧滚动条列）补齐 `style::chat_summary_expanded_bg()`。

- [x] 在 `src/ui/main_content/lx/history/render.rs` 新增私有函数 `tint_expanded_summary_rows(grid, content, scroll, viewport_end, ranges)`：
  - `ranges.is_empty() || content.width == 0` 快速返回；
  - 用 `ranges.partition_point(|&(_, end)| end <= scroll)` 跳过视口上方区间；
  - 遍历直到 `range_start >= viewport_end` 提前 `break`；
  - 对 `range_start.max(scroll)..range_end.min(viewport_end)` 每行经 `super::visible_row(content, scroll, content_row)` 转屏幕 `y`，调用 `grid.tint_row_bg_if_unset(content.x, y, content.width, summary_bg)`。
- [x] 在 `render_source_inner` 的块绘制循环结束后、`cache.mark_used` 之前调用 `tint_expanded_summary_rows`。
- [x] 验证四处调用方（主对话 `render_with_paste_items`、Subagent `task/agents.rs`、BTW `task/btw.rs`、External `task/external.rs`）均经 `render_source_inner` 自动生效。

**验收**：`rtk cargo test ui::main_content::lx::history` 全绿。

---

## Task 5：补充完整单元测试与端到端场景回归测试

**目标**：按 `design.md` §7 测试矩阵补齐全部 13 个验证点，独立拆分在 `tool_summary/background.rs` 避免测试文件超限。

- [x] 在 `src/ui/main_content/lx/history/tests/tool_summary/mod.rs` 顶部声明 `mod background;`。
- [x] 新建 `src/ui/main_content/lx/history/tests/tool_summary/background.rs`，覆盖以下全部场景（T2–T13）：
  - [x] T2：折叠态无底色且 `summary_expanded_ranges` 为空；
  - [x] T3：展开态顶行 `« ...` 透明、展开体 `0..content.width` 全铺 `Indexed 235`、滚动条列透明、组前/组后空行及外部正文/`Edit` 卡透明；
  - [x] T4：组内 `Thought` + `Read x2` 合并组（含 `  │` 分隔行）+ `Run command` 之间的内部空行连续铺满无断层；
  - [x] T5：窄宽下多行 `« ...` 摘要头（2～3 行）全部透明、紧接其下的展开体正确铺底；
  - [x] T6：展开区内前景色（绿方块、浅黄参数、红失败字、压暗输出）与宽字符（中文 `CONTINUATION` 格）完整保留前景/修饰符并同步带 `Indexed 235` 底色；
  - [x] T7：大折叠内二次展开 `● Thought` 正文与 `■ Run command` 多行输出，保持单层统一 `Indexed 235` 底色；
  - [x] T8：`scroll` 使摘要头滚出视口上方，视口内露出的展开体行依然完整铺底、组外行透明；
  - [x] T9：运行中（streaming）展开大折叠立即铺底，追加新工具后区间同步增长；
  - [x] T10：再次收起后背景色立即清空无残留；
  - [x] T11：`HistorySurface::Subagent` 与 `HistorySurface::Btw` 视图下行为完全一致；
  - [x] T12：`Grid::tint_row_bg_if_unset` 不覆盖单元格已有显式 `bg`、不破坏 `fg`/`modifier`；
  - [x] T13：经 `lx::render` 带 `Selection` 渲染，验证选区 `Modifier::REVERSED` 正常叠加且复制文本不受影响。

**验收**：新增测试全部通过，文件行数远低于 1000 行上限。

---

## Task 6：同步项目设计规范文档与精确校验

**目标**：更新规范文档并完成受影响范围的格式、静态检查与测试验证。

- [x] 更新 `docs/standards/lx-message-block-display.md` §3.5（补充大折叠展开内容整行底色规范）。
- [x] 更新 `docs/standards/tui-design-requirements.md` 配色与样式例外说明（登记 `style::chat_summary_expanded_bg()`）。
- [x] 更新 `docs/feature/lx-tool-summary-expanded-bg/design.md` 与 `task.md` 状态为已完成（仅在代码实现并验收通过后）。
- [x] 执行精确校验命令：
  - `cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo test --lib ui::style::tests` / `ui::main_content::lx::history` / `ui::main_content::lx::tests`
- [ ] 提交用户手工交互验收清单（供用户 `cargo run` 实机确认）：
  1. 主对话点击 `» ...` 展开：确认顶行 `« ...` 透明、下方展开内容区（含块间空行）呈柔和炭灰（`#262626`），与上方普通用户消息（`#303030`）区分清晰；
  2. 窄屏下多行 `« ...` 展开：确认所有摘要头行均无底色，展开体紧贴下方铺底；
  3. 在展开的大折叠内再点开 `● Thought` 或 `■ Run command` 更多行：确认底色单层平顺扩展，右侧滚动条列不沾底色；
  4. 向上滚动使 `« ...` 移出屏幕顶部：确认留在视口内的展开内容底色不消失；
  5. 拖选展开区文字复制：确认反显可见、复制内容无异常；
  6. 在 Subagent 详情页与 BTW 面板中展开大折叠：确认视觉一致。

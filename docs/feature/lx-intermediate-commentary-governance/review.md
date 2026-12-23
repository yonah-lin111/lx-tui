# `lx-intermediate-commentary-governance` 代码与文档 Review 报告

> - **审查范围**：`a38c37e8..HEAD` 中与中间正文独白治理相关的全部实现、单测、规范文档与本目录 `design.md` / `task.md`
> - **审查方式**：3 个并行只读 `explore` subagent 对抗式源码审查 + 跨模块核查
> - **分级汇总**：P0: 0 ｜ P1: 2 ｜ P2: 3 ｜ P3: 3（已于 `6890f882` 全部修复并合并到 `dev`）

---

## P0（阻塞 / 崩溃 / 数据损坏）

无。生产代码 diff 中未引入 `unwrap()` / `expect()` / `println!`，无数据库变更。

---

## P1（严重：文档与最终实现直接冲突）

### P1-1：`design.md` 与 `task.md` 仍沿用已废弃的“吸收前导短独白”设计与旧统计数据
- **位置**：
  - `docs/feature/lx-intermediate-commentary-governance/design.md`（§1.3、§2、§4.2.2、§4.2.3、§4.2.4、§5.2）
  - `docs/feature/lx-intermediate-commentary-governance/task.md`（T2、T3、T4）
- **错误原因**：
  - T3（`485abce6`）已从 `scan_summary_group_in` 与 `toggle_summary_group` 中移除“前导短独白吸收”，仅吸收夹在两个可折叠工具之间的短独白（从而保留 D3 首句方向说明并兼容全部 6 个既有首句测试），但 `design.md` 与 `task.md` 未同步更新，仍写着“夹在可折叠工具前/间”与旧的 `start=0, end=4` / `40/54` 模拟口径。
- **修复方案**：同步更新 `design.md` 与 `task.md` 为“仅吸收夹在两个可折叠工具之间的短独白，首句方向说明恒定保持独立”，并同步更新模拟说明。

### P1-2：`design.md` 与 `task.md` 中的提示词原文、行号与字节增量与最终代码不一致
- **位置**：
  - `docs/feature/lx-intermediate-commentary-governance/design.md`（§4.1.2）
  - `docs/feature/lx-intermediate-commentary-governance/task.md`（T1）
- **错误原因**：
  - T1 为守住 `LX_SYSTEM_PROMPT <= 12 KiB`（12,288 bytes）硬预算，精简了 `## Responsiveness`、`## Presenting your work and final message` 与 `Plan-first workflow` 措辞，最终字节数为 `12,126 -> 12,152 bytes`（净增 `+26 bytes`，距上限余 `136 bytes`），但 `design.md` 仍记录初版较长英文原文与 `+380 bytes`。
- **修复方案**：将 `design.md` §4.1.2 与 `task.md` T1 同步为实际落地的英文提示词、单测关键字与真实字节数。

---

## P2（中等：边界逻辑漏洞与规范冲突）

### P2-1：`is_short_plain_commentary` 与 `markdown_render.rs` 块级解析口径不一致，可能误吸结构化 Markdown
- **位置**：`src/app/state/lx/chat/queries.rs:111-144`
- **错误原因**：
  1. **4 空格缩进代码块**：循环内先 `line.trim_start()` 再判定，导致 `"Checking:\n\n    let x = 1;"`（2 个非空行）绕过过滤被吸收，实际 `markdown_render` 会将其渲染为带边框与复制按钮的代码块；
  2. **2 行 Markdown 表格**：仅检查 `"|---"` / `"| ---"`，漏掉 `|:---|---:|`、`| A | B |\n| 1 | 2 |` 等以 `|` 开头的表格行；
  3. **无空格引用块**：仅检查 `s.starts_with("> ")`，而 `markdown_render` 对任意 `>` 开头均按引用块渲染；
  4. **水平分割线**：未拦截 `---` / `***` / `___`；
  5. **2 行字符框图**：未拦截 `┌` / `╭` / `╔` / `─` / `▲` 起始行（如 `"┌───┐\n└───┘"`）。
- **修复方案**：
  - 在 `trim_start()` 前检测“空行后 4 空格缩进”并返回 `false`；
  - 拦截 `s.starts_with('>')`、`s.starts_with('|')`、纯水平线（`is_horizontal_rule(s)`）以及完整框线字符集（补 `┌`/`╭`/`╔`/`─`/`▲`）；
  - 在 `src/app/state/lx/chat/queries/tests.rs` 新增 5 组边界单测锁定不误吸。

### P2-2：连续多条短独白累计段数/长度未在文档明确边界
- **位置**：`src/app/state/lx/chat/queries.rs:292-295`、`docs/feature/lx-intermediate-commentary-governance/design.md`
- **错误原因**：`has_pending_commentary` 按单步判定，连续多条工具间短独白（中间无非折叠工具）会合并进入同一 `ToolSummary`。这符合清理机械独白的目标，但设计文档未显式说明该行为。
- **修复方案**：在 `design.md` §4.2.2 显式记录该边界。

### P2-3：`docs/standards/lx-message-block-display.md` 存在两处既有规则冲突
- **位置**：`docs/standards/lx-message-block-display.md:130, 139`
- **错误原因**：第 130 行仍写“尾部 `Thought` 不吸收”、第 139 行仍写“恒定 1 个物理行”，均与当前实现及同文件后续 `1..=3 行` 规则矛盾。
- **修复方案**：同步修正这两条过时表述，保持 §3.5 自洽。

---

## P3（轻微：视觉细节与代码规范）

### P3-1：`draw_markdown` 压暗态圆点 `●` 前景色与正文不一致
- **位置**：`src/ui/main_content/lx/history/paint.rs:960-964`
- **错误原因**：正文 span 用 `span_style.patch(style::muted())`（保留 Crisp Slate `#dce2ec` + `DIM`），而圆点直接用 `style::muted()`（`Color::Reset` + `DIM`）。
- **修复方案**：改为 `mark.style(StepKind::Body, false).patch(crate::ui::style::muted())`，与正文同源压暗。

### P3-2：`BlockPaint::draw` 的 `#[allow(clippy::too_many_arguments)]` 缺少原因注释
- **位置**：`src/ui/main_content/lx/history/paint.rs:420`
- **错误原因**：`docs/standards/code-writing-standards.md:9` 要求所有 `#[allow]` 附注释说明原因。
- **修复方案**：补充一行中文注释说明原因。

### P3-3：`is_short_plain_commentary` 按标量字符数 `<= 220` 对 CJK 较宽松
- **位置**：`src/app/state/lx/chat/queries.rs:113`
- **错误原因**：220 汉字约 440 列，宽于 220 英文字符；但结合 `<= 2` 非空行限制，实测在 `sess-18f3d17fd6c76f30-0` 上分类完全准确，暂维持 `<= 220` 并在文档注明。

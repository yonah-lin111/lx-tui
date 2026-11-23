# Review 报告：lx Agent 提示词优化与 Markdown 代码块头部重排

> Review 分支：`feat/lx-prompt-arrow-and-layout`（基线 `dev` `956503fa`，审查基线 `0ac13b39`，已于 `3344300e` 合并入 `dev`）
> 工作区：`/Users/yonah/projects/agent/lx-tui/.worktrees/lx-prompt-arrow-and-layout`
> Review 日期：2026-11-23
> 对应文档：[`design.md`](design.md) / [`task.md`](task.md) / [`verification.md`](verification.md)
> 审查结论：**发现 2 个 P0 渲染缺陷、2 个 P1 提示词与预算缺陷、2 个 P2 边界与测试缺口、4 个 P3 文档与注释不一致；已按 P0–P3 顺序全部完成修复并通过定向 1307 项单测、`fmt`、`clippy` 与 CLI 实机复验。**

---

## 问题总览（按 P0 → P3 排序）

| 优先级 | 编号 | 关键点 | 核心模块 | 状态 |
|---|---|---|---|---|
| **P0** | P0-1 | 无围栏纯文本多级流图与嵌套树分支（`>= 4` 空格）被 `is_indented_code` 劫持为代码块并撕裂流程图；列表内树形续行缩进被抹平 | `src/ui/markdown_render/diagram.rs`、`markdown_render.rs`、`incremental.rs`、`code_block.rs` | ✅ 已修复（`357662b`） |
| **P0** | P0-2 | 无围栏纯文本字符框图经过 `inline_spans_with_links`，框内反引号/星号/下划线被折叠导致右侧 `│` 边框错位 | `src/ui/markdown_render/diagram.rs`、`markdown_render.rs` | ✅ 已修复（`357662b`） |
| **P1** | P1-1 | `LX_SYSTEM_PROMPT` 存在 4 空格禁令与多级树几何矛盾、0 缩进范例打断列表结构、`single-line` 英文歧义、`ask.preview` 括号过时，且距 12 KiB 预算仅剩 276 B | `src/chat/prompt.rs`（压至 `11,739 B`，余量 `549 B`） | ✅ 已修复（`917bcfc`） |
| **P1** | P1-2 | `EXPLORER_PROMPT` 缺紧凑宽度/扁平链约束导致超宽与深层嵌套；`BTW_SYSTEM_PROMPT` 共享渲染栈但未同步纯文本 `->` 约束 | `src/chat/agent/prompts.rs`、`src/chat/prompt.rs` | ✅ 已修复（`917bcfc`） |
| **P2** | P2-1 | `normalize_lang_label` 先 `trim()` 判空后过滤零宽/控制字符，纯零宽语言标签（如 ```` ```\u{200b} ````）不回退 `text` | `src/ui/markdown_render/code_block.rs` | ✅ 已修复（`357662b`） |
| **P2** | P2-2 | 回归测试缺口与旧测试脱靶（`lx_view.rs:1318` 双击坐标过时、缺 V10/V07/V08/框内标记/极窄 `cols=1..=3,8,None`/增量渲染测试、`prompt/tests.rs` 冗余断言与 `has_cjk` 盲区） | `code_block/tests.rs`、`incremental/tests.rs`、`lx_view.rs`、`prompt/tests.rs`、`agent/tests/mod.rs` | ✅ 已修复（`357662b`、`917bcfc`） |
| **P3** | P3-1 | `design.md` 第 0–5 节与第 6 节及当前代码自相矛盾（文件数、改 TUI 渲染、围栏代码块、字节预算严重失实） | `docs/feature/lx-prompt-arrow-and-layout/design.md` | ✅ 已修复（`0fa3670b`） |
| **P3** | P3-2 | `task.md` 顶部阶段声明与 P0–P3 描述过期，未覆盖 P4–P6 及本轮 Review 修复阶段 | `docs/feature/lx-prompt-arrow-and-layout/task.md` | ✅ 已修复（`0fa3670b`） |
| **P3** | P3-3 | `verification.md` 速览与 V09 统计过期（12/21 vs 实测 16/24）、V02–V08 未标历史轮次、V10/V11 未如实反映缺陷 | `docs/feature/lx-prompt-arrow-and-layout/verification.md` | ✅ 已修复（`0fa3670b`） |
| **P3** | P3-4 | 源码旧头部布局注释残留（`grid.rs:26`、`selection/tests.rs:626`）与标准文档窄宽裁剪阈值描述不精确（`tui-design-requirements.md:50`） | `grid.rs`、`selection/tests.rs`、`tui-design-requirements.md` | ✅ 已修复（`357662b`） |

---

## P0 — 严重缺陷（实机可复现的渲染断裂与错位）

### P0-1：无围栏纯文本多级流图与嵌套树分支触发 `is_indented_code`，腰斩流图并抹平列表树缩进

- **关键点**：
  - `src/ui/markdown_render.rs:427-441, 501-511, 578-583`
  - `src/ui/markdown_render/incremental.rs:163-171`
  - `src/ui/markdown_render/code_block.rs:353-377`
- **错误原因**：
  1. `is_indented_code(line, min_indent)` 仅检查 `indent >= min_indent && !line.trim().is_empty() && list_item(line).is_none()`，既未识别纯文本流图/框线连接符（`│`、`▼`、`▲`、`├─>`、`└─>`、`┌`、`├`、`└` 等），也未遵循 CommonMark §4.4「缩进代码块不得在无空行情况下打断段落（`Paragraph`）」。
  2. 多分支流程图在几何上必然产生 `>= 4` 列前导缩进（如 V10 实机输出 `        │` / `        ▼` 为 8 空格，V07 `explorer` 实机输出 `      └─>` / `          └─>` 为 6/10 空格，V08 实机输出 `      当前页与 Tabs 段保持不变` 紧跟 `        ▼` 为 6 空格）。单靠提示词禁止 `4+` 空格无法在嵌套分支下成立。
  3. 触发 `is_indented_code` 后，渲染器会在流图中间凭空插入整行 `▂` 顶边、`▎ ... text [❐]` 代码块头部，并对每行 `strip_prefix("    ")` 削掉 4 空格，随后在恢复段落时经 `should_insert_blank_line` 再插一行空行，把整张流程图撕成两截。
  4. 即使流图位于列表项内且未触发代码块，第 507–511 行 `if cont_indent > 0 { trimmed.trim_start() }` 也会把列表续行的额外树形缩进全部剥光，导致 `  └─>`、`      └─>`、`          └─>` 全部塌缩到同一列。
- **修复方案**：
  - 新增聚焦辅助模块 `src/ui/markdown_render/diagram.rs`（保持 `markdown_render.rs` 远低于 1000 行上限）：
    - `is_diagram_line(line)`：识别以单/双/圆角框线字符或纵向流向箭头（`┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼ ─ │ ▼ ▲ ╭ ╮ ╰ ╯ ╔ ╗ ╚ ╝ ╠ ╣ ╦ ╩ ╬ ═ ║`）开头的非空行，在 `is_indented_code` 中直接豁免；
    - `can_start_indented_code(prev_block, saw_blank_line)`：遵循 CommonMark §4.4，仅在 `saw_blank_line || !matches!(prev_block, Some(PrevBlock::Paragraph { .. }))` 时允许开启新的缩进代码块；
    - 将完全一致的 `prev_block` / `saw_blank_line` 判定同步接入 `render_blocks_stateful`、`incremental::safe_line_count` 与 `code_block::extract_code_block`，确保全量渲染、流式增量渲染与 `[❐]` 代码块序号提取三者严格同口径；
  - 在 `render_blocks_stateful` 的列表续行分支中，若 `diagram::is_diagram_line(trimmed)` 成立，按 `cont_indent + raw_indent.saturating_sub(base_content_indent)` 保留相对树形缩进（普通文本列表续段维持原有对齐逻辑不变）。

### P0-2：无围栏纯文本字符框图经过 `inline_spans_with_links`，框内 Markdown 标记折叠导致右边框错位

- **关键点**：
  - `src/ui/markdown_render.rs:512-528`
  - `src/ui/markdown_render/inline.rs:209-353`
- **错误原因**：
  - 移除 ```` ```text ```` 围栏后，纯文本单线框布局草图（如 `┌...┐` / `│ ... │` / `├...┤` / `└...┘`）每一行都按普通段落送入 `inline_spans_with_links`。
  - 提示词同时要求 `Backtick paths, commands, and identifiers`，模型极易在框图内写出 `` │ `main` [Sync] `saved` │ ``、`│ *req* _opt_ │` 或 `│ ~~old~~ │`；行内解析器会吃掉反引号/星号/下划线/波浪线等定界符，导致该行视觉宽度缩短 2–8 列，右侧 `│` 边框整体左移错位。
- **修复方案**：
  - 在 `src/ui/markdown_render/diagram.rs` 新增 `is_box_frame_line(line)`，识别闭合框线行（`┌`/`╭`/`╔` 配 `┐`/`╮`/`╗`、`└`/`╰`/`╚` 配 `┘`/`╯`/`╝`、`├`/`╠` 配 `┤`/`╣`，或以 `│`/`║` 开头且行内含第二个 `│`/`║` 的框内行）；
  - 在 `render_blocks_stateful` 中命中 `is_box_frame_line(body)` 时直接产出 `MdLine::plain(line_indent, body, style::text())`，跳过 `image()` 与 `inline_spans_with_links`，确保所有框内字符与空格原样等宽渲染、右侧 `│` 精确对齐；非闭合的流图行（如 `  └─> [未命中] 回源数据库 \`SELECT\``）仍正常保留行内代码着色。

---

## P1 — 重要缺陷（提示词自相矛盾、预算逼近红线、次要角色覆盖缺口）

### P1-1：`LX_SYSTEM_PROMPT` 规则存在几何矛盾、列表结构断裂、措辞歧义与 12 KiB 预算告警

- **关键点**：
  - `src/chat/prompt.rs:110-132`
  - `src/chat/prompt/tests.rs:321-333`（实测 `LX_SYSTEM_PROMPT.len() == 12_012 B`，距 `12_288 B` 硬上限仅剩 `276 B`）
- **错误原因**：
  1. **几何矛盾**：第 113 行硬禁 `indent by 4+ spaces`，而第 119–124 行要求画互斥汇流与条件路由分支；P0-1 在渲染层修复后，流图缩进不再误触发代码块，但提示词仍应鼓励扁平 2 空格主干、避免在分支下套多层竖线（同分支子动作放同行 `->` 链），从源头保持流图简洁。
  2. **列表断裂**：第 115–118、121–123、129–130 行把 0 缩进范例直接贴在有序列表 `1.` / `2.` / `3.` 与无序列表 `-` 下方，破坏 Markdown 列表层级结构。
  3. **英文歧义与过时说明**：
     - `"a single-line box-drawing sketch"` 在英文中易被理解为“只有一行的草图”，本意是单线框（light box-drawing `┌─┐`）；
     - `(In \`ask\` \`preview\`, keep raw monospace plain text without Markdown fences.)` 沿袭自“普通回复包围栏”时期，现普通回复也无围栏，应改写为对齐第 195 行的真实差异：`spaces only, no Markdown at all`；
     - 未提示在框图内尽量避免混入行内 Markdown 标记（与 P0-2 双重保险）。
  4. **预算吃紧**：当前 `12,012 B` 距 `12,288 B` 仅余 `276 B`（`2.2%`），后续任何微小提示词更新都会触红线。
- **修复方案**：
  - 精简并重写 `src/chat/prompt.rs` 的 `### Logic chains and flow diagrams` 与 `### Layout sketches`：
    - 合并重复的“plain text / never wrap in Markdown fenced code blocks”声明，清理冗词，使 `LX_SYSTEM_PROMPT.len()` 显著低于 `12,288 B`（目标留出 `>= 500 B` 余量）；
    - 将 3 段紧凑范例独立成行并用空行与列表清晰分隔，同时在 Pattern 2 明确用 `├─>` 接下游 `  │` + `  ▼`，并提示分支内子步骤直接用同行 `->` 串联；
    - 将 `"single-line box-drawing sketch"` 改为 `"light box-drawing sketch"`，补充 `Before` / `After` 用 `│` + `▼` 连接提示，并将 `ask` 括号对齐为 `(In ask preview, use spaces only with no Markdown at all.)`。

### P1-2：`EXPLORER_PROMPT` 缺紧凑宽度/扁平链提示；`BTW_SYSTEM_PROMPT` 缺纯文本 `->` 约束

- **关键点**：
  - `src/chat/agent/prompts.rs:135-141`（`EXPLORER_PROMPT`）
  - `src/chat/prompt.rs:571-582`（`BTW_SYSTEM_PROMPT`）
- **错误原因**：
  - `EXPLORER_PROMPT` 鼓励 `├─>` / `└─>` 但未约束优先扁平 `->` 链与单行宽度，实机 V07 中出现了 137 列超宽树形行与深层 `6/10` 空格嵌套；
  - `/btw` 回答经同一 `render_wrapped_code_blocks` 渲染栈展示，用户在 `/btw` 中追问调用链时若无轻量引导，仍可能包围栏代码块或输出实心三角 `►`。
- **修复方案**：
  - 在 `EXPLORER_PROMPT` 的 `# Final message` 补充 `keep lines compact` / 扁平优先，减少不必要的深层嵌套；
  - 在 `BTW_SYSTEM_PROMPT` 末尾追加一句轻量英文规则：`When explaining flows or call paths, prefer plain-text -> chains without Markdown fenced code blocks or solid triangles.`。

---

## P2 — 边界缺陷与回归测试缺口

### P2-1：`normalize_lang_label` 对纯零宽/控制字符语言标签未回退 `DEFAULT_CODE_LANG`

- **关键点**：`src/ui/markdown_render/code_block.rs:220-247`
- **错误原因**：
  - `normalize_lang_label` 先对原始 `lang` 调用 `.trim()` 判空回退 `"text"`，再清洗控制字符（转为空格）和零宽字符（删除）。当围栏语言仅包含零宽字符（如 ```` ```\u{200b} ````）或控制字符（如 ```` ```\u{0007} ````）时，清洗后变成 `""` 或 `" "`，未再次判空回退 `DEFAULT_CODE_LANG`，导致头部渲染为空白而非 `text [❐]`。
- **修复方案**：
  - 清洗完成后对结果再次 `.trim()`，若为空则回退 `Cow::Borrowed(DEFAULT_CODE_LANG)`；在 `code_block/tests.rs` 新增针对纯零宽/纯控制字符语言标签的回归测试。

### P2-2：测试覆盖盲区与过期断言

- **关键点**：
  - `src/event/tests/lx_view.rs:1318`
  - `src/ui/markdown_render/code_block/tests.rs`
  - `src/ui/markdown_render/incremental/tests.rs`
  - `src/chat/prompt/tests.rs:95, 146, 243-253`
  - `src/chat/agent/tests/mod.rs:1343`
- **错误原因**：
  1. `lx_view.rs:1318`（`code_block_chrome_double_or_triple_click_does_not_leave_invisible_selection`）仍双击 `(row=1, col=5)`，在 `<lang>` 右移后该列为空白填充而非语言标签，测试目标脱靶；
  2. `code_block/tests.rs` 缺少：
     - V10（8 空格嵌套 `│`/`▼`）、V07（列表内 6/10 空格树形续行）、V08（`▼` 后 6 空格非框线文本）与框内含 `` `saved` ``/`*req*`/`_opt_` 等宽保真的回归测试；
     - `header_line` 极窄宽度 `cols = 1, 2, 3, 8` 与 `width = None`（40 列）的精确文本和 `button_cols` 断言；
  3. `incremental/tests.rs` 缺少含纯文本流图（含 `>= 4` 空格续行）与闭合字符框图的流式增量 vs 全量等价性测试；
  4. `prompt/tests.rs:146` 负向断言 `"├─►"` / `"└─►"` 是 `"►"` 的超串、`"```text"` 是 `"```"` 的超串；`PROMPT_VERSION` 断言错放在 `prompt_documents_the_ask_tool`；`has_cjk` 范围不完整且漏测 `BTW_SYSTEM_PROMPT`；
  5. `agent/tests/mod.rs:1343` 硬编码 `"without Markdown fenced\ncode blocks"` 换行，折行微调即脆断。
- **修复方案**：
  - 逐项补齐并清理上述全部测试点，确保每项 P0/P1/P2 修复都有精准的自动化回归测试守护。

---

## P3 — 文档、标准规范与注释一致性缺陷

### P3-1：`docs/feature/lx-prompt-arrow-and-layout/design.md` 前后矛盾与数据失实

- **关键点**：`design.md:15, 20, 22, 33, 40-57, 83-120, 129-133, 142-158, 172-204, 214-233`
- **错误原因**：补充需求后仅在末尾追加第 6 节，未同步更新前文，导致正文仍宣称“仅改 4 个 Rust 文件”“不改 TUI 渲染”“包在 ```` ```text ```` 围栏”“`LX_SYSTEM_PROMPT` 原 `8.6 KiB` / 现 `10.1 KiB` / 余量 `2.1 KiB`”（实测基线 `10,095 B`、审查时 `12,012 B`、余量 `276 B`）。
- **修复方案**：通篇重构同步 `design.md`，统一为最终架构（涵盖提示词、渲染器纯文本流图/框图豁免、代码块头部右对齐与真实实测字节数/文件清单）。

### P3-2：`docs/feature/lx-prompt-arrow-and-layout/task.md` 阶段与清单口径过期

- **关键点**：`task.md:3, 5, 12, 22, 25, 34, 43-47, 51, 64, 76`
- **错误原因**：顶部仍写“P0–P3 全部执行完毕”，P0–P3 条目仍引用旧版 4 文件与 ```` ```text ```` 口径，测试过滤范围表述前后不一。
- **修复方案**：更新 `task.md` 状态、阶段划分与历史阶段说明，并追加 **P7（Review P0–P3 缺陷修复与回归验证）** 完整任务清单。

### P3-3：`docs/feature/lx-prompt-arrow-and-layout/verification.md` 统计过期且 V10/V11 结论偏乐观

- **关键点**：`verification.md:19-24, 60, 90, 150, 184, 281-286, 293, 318-320, 335-337`
- **错误原因**：第 0 节与 V09 仍引用补充需求前的 `12 会话 / 21 段正文`（实际库中已为 `15 会话 / 23 段`），且未注明 V02–V08 为早期围栏版历史轮次；V10 未将 8 空格实机文本送入 `render_wrapped_code_blocks` 校验便判定通过，V11 未记录 `Before`/`After` 缺少 `│` + `▼` 等偏离。
- **修复方案**：在完成 P0–P2 修复后同步更新 `verification.md`，标注历史轮次、刷新实测数据并新增 Review 修复后的渲染与实机复验记录。

### P3-4：源码旧头部布局注释与标准文档窄宽阈值残留

- **关键点**：
  - `src/ui/main_content/lx/grid.rs:26`（仍写 `▎ <lang> ... [❐]`）
  - `src/ui/main_content/lx/selection/tests.rs:626`（仍写 `▎ rust ... [❐]`）
  - `docs/standards/tui-design-requirements.md:50`（写 `内容宽度 < 7 列时允许省略语言名并裁剪按钮片段`，实际 `< 7` 省略语言、`< 4` 才裁剪按钮）
- **修复方案**：一并修正 2 处注释与 1 处标准文档精确表述。

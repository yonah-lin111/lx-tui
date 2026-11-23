# lx Agent 提示词表达优化与 Markdown 代码块渲染改造 — 设计文档

> 状态：**已完成（含 Review P0–P3 全部修复，待用户确认合并入 `dev`）**（在 `.worktrees/lx-prompt-arrow-and-layout` 分支 `feat/lx-prompt-arrow-and-layout` 完成编码、审查修复与全部校验）
> 参考规范：
> - `/Users/yonah/projects/company/doc/bp soundbar/AGENTS.md`（链路表达与拓扑图防变形规范）
> - `docs/standards/code-writing-standards.md`（模型提示词英文约束、12 KiB / 16 KiB 字节预算、UTF-16 2000 码元拆分与 XML 转义约束）
> - `docs/standards/tui-design-requirements.md`（Markdown 代码块边框、语言标签与复制按钮排版规范）
> 配套文档：[task.md](task.md) / [review.md](review.md) / [verification.md](verification.md)

---

## 0. 现状与基线核实（以分支起点 `dev` `956503fa` 为基准）

| 事实 | 代码位置 | 对本设计的影响 |
|---|---|---|
| 主对话 Agent `lx` 的系统提示词位于 `src/chat/prompt.rs`（`dev` 基线 `LX_SYSTEM_PROMPT = 10,095 B`、`PROMPT_VERSION = "lx-18"`），`/btw` 位于同文件 `BTW_SYSTEM_PROMPT` | `src/chat/prompt.rs:28, 52-207, 571-583` | 主对话格式化规范落地于 `LX_SYSTEM_PROMPT` 的 `## Presenting your work and final message` 下，递增 `PROMPT_VERSION` 至 `"lx-19"`；`BTW_SYSTEM_PROMPT` 同步补充一句轻量纯文本 `->` 约束 |
| `src/chat/agent/prompts.rs` 存放子 Agent 角色提示词（`EXPLORER_PROMPT`、`EXECUTOR_PROMPT`、`MONITOR_PROMPT`） | `src/chat/agent/prompts.rs:111-198` | 仅在只读调研角色 `EXPLORER_PROMPT` 的 `# Final message` 补充纯文本紧凑 `->` / `├─>` / `└─>` 汇报规则；`EXECUTOR_PROMPT`、`MONITOR_PROMPT` 保持精简不改 |
| 设置页 API `build_response_json` / `put_builtin` 直接引用 `EXPLORER_PROMPT` 常量 | `src/settings/service/subagents.rs:144, 347` | 修改 `EXPLORER_PROMPT` 后设置页默认文案自动同步，无需改动设置页服务或前端资源 |
| 全部模型可见提示词严格英文零 CJK、零第三方品牌（`Codex`/`OpenAI`/`Anthropic`） | `src/chat/prompt/tests.rs`、`src/chat/agent/tests/mod.rs` | 所有新增提示词正文与示例 100% 英文；中文仅用于代码注释、日志与设计文档 |
| `LX_SYSTEM_PROMPT` 字节门限 `< 12_288 B`（12 KiB），完整 `system_prompt() < 16_384 B`（16 KiB） | `src/chat/prompt/tests.rs:321-333` | 经 P1 精简后实测 `LX_SYSTEM_PROMPT = 11,739 B`（`+1,644 B`，距 12 KiB 硬上限留有 **`549 B`** 余量），完整 `system_prompt() = 12,558 B`（距 16 KiB 余 **`3,826 B`**） |
| 传输层 `SystemPromptParts::split` 切分首段 `<= 1900` UTF-16 码元进 `system` 槽，其余并入 `<system-instructions>` 并对 `&`/`<`/`>` 做 XML 转义 | `src/chat/transport/mod.rs:35-148` | 首段实测稳定为 `1,514` UTF-16 码元（`<= 1900`）；新段落位于 `tail`，不破坏 Prompt Cache 首段，且经 16 个实机 CLI 会话验证 `&gt;` 零泄漏 |
| `lx-tui` 的 Markdown 渲染器原对 4 空格缩进非列表行一律套 `is_indented_code` 边框，且对普通段落全部运行 `inline_spans_with_links` | `src/ui/markdown_render.rs`、`incremental.rs`、`code_block.rs` | 补充需求取消流图与框图的 ```` ``` ```` 围栏后，多级流图缩进（`>= 4` 列）与框内反引号/星号会触发代码块边框或错位；必须在渲染层新增 `diagram.rs` 豁免纯文本流图与闭合框图，并同步增量渲染与代码块序号提取 |
| Markdown 代码块头部原布局为 `▎ <lang> ... [❐] `（`right_pad = 1`，语言靠左、按钮右侧留 1 空格） | `src/ui/markdown_render/code_block.rs:55-126` | 调整为 `▎ ... <lang> [❐]`：移除右侧 1 空格使 `[❐]` 贴齐内容区右缘，并将 `<lang>` 右对齐紧邻 `[❐]` 左侧（间隔 1 列空白） |

---

## 1. 已确认设计决策汇总

| 编号 | 决策维度 | 最终结论 |
|---|---|---|
| D1 | **提示词生效范围** | 主 Agent（`LX_SYSTEM_PROMPT`）落地完整规则（`->` 逻辑链路、3 类拓扑图、单线字符框图与 `Before -> After` 修改方向）；子 Agent `EXPLORER_PROMPT` 落地精简紧凑纯文本 `->` / `├─>` / `└─>` 汇报规则；`/btw`（`BTW_SYSTEM_PROMPT`）补充 1 句纯文本 `->` 约束。`EXECUTOR_PROMPT`、`MONITOR_PROMPT` 保持原状。 |
| D2 | **箭头体系与防变形** | 统一 `>` 风格箭头（`->`、`├─>`、`└─>`，严禁实心三角 `►`），纵向顺序流用 `│` + `▼`。区分 3 类图：① 顺序执行 `Step 1 / Step 2` + `│` + `▼`（禁 `├─>`）；② 互斥选择 `(choose one)` + `[or]`/`[case 1]` + `├─>`（下游汇流不断主干）；③ 条件路由 `[when ...]` + 仅无下游叶子用 `└─>`。固定 2 空格主干缩进、分支内子动作同行 `->` 串联、统一短箭头不拉长、单行 `<= 78` 列，简单单句问答不画图。 |
| D3 | **无围栏纯文本输出与渲染层协同** | 逻辑流图与字符框图**直接以纯文本输出，绝不包裹 Markdown 围栏代码块**（避免叠出 `▂` / `▎ ... [❐]` 双层厚重边框）。配套在渲染层新增 `src/ui/markdown_render/diagram.rs`：① 豁免框线/流向箭头行触发 `is_indented_code`；② 遵循 CommonMark §4.4 禁止缩进代码块无空行打断段落；③ 列表内流图保留相对树形缩进；④ 闭合字符框线行跳过行内 Markdown 折叠，保证右边框 `│` 精确对齐。 |
| D4 | **字符布局草图与 `ask.preview` 对齐** | 涉及 UI/TUI/面板布局设计或改版时，直接以紧凑单线框字符图（`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼` + `[+]`/`[≡]`/`[WEB]`/`[◀]`，`<= 78` 列）起手，框内纯文本不混行内 Markdown 标记，图后仅附简短非显性行为要点；改版用 `Before` -> `After` + `│` + `▼` + 方向说明。同时注明 `ask` `preview` 仍遵循 `spaces only with no Markdown at all`（与 `## Asking the user (ask)` 一致）。 |
| D5 | **Markdown 代码块头部重排** | 移除 `[❐]` 复制按钮右侧 1 列空白，按钮贴齐内容区右缘（`button_cols = (cols - 3, cols)`）；将 `<lang>` 移至右侧紧邻 `[❐]` 左侧（中间固定 1 列空白）；窄宽 `< 7` 列省略语言名、`< 4` 列裁剪按钮片段；纯零宽/纯控制字符语言标签清洗后回退 `"text"`。 |

---

## 2. 涉及模块与文件清单（`git diff 956503fa..HEAD` 共 20 个文件）

- **生产 Rust（7 个文件，均远低于 1000 行上限，零 `unwrap()`/`expect()`）**：
  - `src/chat/prompt.rs`（598 行）：`PROMPT_VERSION` 升至 `"lx-19"`；`LX_SYSTEM_PROMPT` 新增 `### Logic chains and flow diagrams` 与 `### Layout sketches`；`BTW_SYSTEM_PROMPT` 补纯文本 `->` 约束。
  - `src/chat/agent/prompts.rs`（199 行）：`EXPLORER_PROMPT` 的 `# Final message` 补纯文本紧凑 `->` / `├─>` / `└─>` 与 `<= 78` 列约束。
  - `src/ui/markdown_render/diagram.rs`（新增，65 行）：`is_diagram_line`、`is_box_frame_line`、`can_start_indented_code` 共享判定助手。
  - `src/ui/markdown_render.rs`（986 行）：接入 `diagram` 模块；缩进代码块增加 `is_diagram_line` 豁免与 CommonMark §4.4 段落保护；列表内流图保留相对缩进；闭合字符框线行直出字面量文本；同步头部注释。
  - `src/ui/markdown_render/incremental.rs`：`safe_line_count` 同步 `prev_block`/`saw_blank_line` 状态机与 `can_start_indented_code`，保持流式增量与全量渲染逐行一致。
  - `src/ui/markdown_render/code_block.rs`：`header_line` 改为右对齐 `▎ ... <lang> [❐]` 贴右缘布局；`normalize_lang_label` 修复纯零宽/纯控制字符回退 `"text"`；`extract_code_block` 同步 `prev_block`/`saw_blank_line` 与 `can_start_indented_code`。
  - `src/ui/main_content/lx/grid.rs`：同步代码块头部注释为 `▎ ... <lang> [❐]`。
- **测试 Rust（8 个文件，均低于 1500 行上限）**：
  - `src/chat/prompt/tests.rs`、`src/chat/agent/tests/mod.rs`
  - `src/ui/markdown_render/code_block/tests.rs`、`src/ui/markdown_render/incremental/tests.rs`
  - `src/ui/main_content/lx/history_hit/tests.rs`、`src/ui/main_content/lx/selection/tests.rs`、`src/ui/main_content/lx/tests/chat_bar_and_history.rs`、`src/event/tests/lx_view.rs`
- **规范与 Feature 文档（5 个文件）**：
  - `docs/standards/tui-design-requirements.md`
  - `docs/feature/lx-prompt-arrow-and-layout/{design.md, task.md, review.md, verification.md}`

---

## 3. 核心设计详解

### 3.1 提示词设计（`src/chat/prompt.rs` & `src/chat/agent/prompts.rs`）

1. **版本递增**：`pub const PROMPT_VERSION: &str = "lx-19";`（同步落盘到 `<environment_context version="lx-19">`）。
2. **`LX_SYSTEM_PROMPT` 新增段落（`src/chat/prompt.rs:110-135`）**：
   - `### Logic chains and flow diagrams`：行内 `->` 优先、简单单句不画图；多行流图与框图一律纯文本无围栏、统一 `>` 箭头禁实心三角、2 空格主干缩进、分支内子动作同行 `->` 串联、短等长箭头、`<= 78` 列；区分顺序/互斥/路由 3 类模式，并在列表后以空行分隔附上 `Step 1 / Step 2` 与 `Router` 两段超短范例（不打断有序列表结构）。
   - `### Layout sketches`：以 `light box-drawing sketch`（`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼`）替代空间废话，框内保持纯文本（禁反引号/`*`/`_`）、紧凑控件标记、`<= 78` 列，附 `┌Workspaces─────[+]─[≡]┐` / `└[WEB]──────────────[◀]┘` 迷你范例；改版用 `Before` -> `After` + `│` + `▼` + 方向说明；对齐 `ask` `preview` 的 `spaces only with no Markdown at all`。
   - **避免反例污染**：正文不出现 `►` 或 ```` ``` ```` 反例字形，由单元测试强制锁定。
3. **`EXPLORER_PROMPT`（`src/chat/agent/prompts.rs:135-142`）**：优先紧凑扁平纯文本 `->` 链（分支用 `├─>` / `└─>`，禁实心三角、禁围栏代码块、`<= 78` 列），保留 40 行上限与只读边界。
4. **`BTW_SYSTEM_PROMPT`（`src/chat/prompt.rs:585`）**：末尾追加一句纯文本 `->` 链（无围栏、无实心三角）约束。

### 3.2 纯文本流图与字符框图渲染保护（`src/ui/markdown_render/diagram.rs`）

- **解决的问题**：无围栏纯文本输出下，真实 LLM 输出在嵌套分支会产生 `6–12` 空格缩进（如 V10 `        │` / V07 `      └─>` / V13 `      -> ...`），且字符框图内偶现反引号或强调符；若不做渲染层协同，会被 `is_indented_code` 撕裂为 `text [❐]` 代码块或被 `inline_spans_with_links` 吃掉字符导致右边框错位。
- **三态同口径机制**：
  - `diagram::is_diagram_line(line)`：识别以单/双/圆角框线或 `▼`/`▲` 开头的高置信图元行，从 `is_indented_code` 豁免。
  - `diagram::can_start_indented_code(prev_block, saw_blank_line)`：遵循 CommonMark §4.4，段落后无空行不得直接开启缩进代码块；`render_blocks_stateful`、`incremental::safe_line_count` 与 `code_block::extract_code_block` 同步维护 `prev_block`/`saw_blank_line`，保证全量、流式增量与 `[❐]` 提取 100% 一致。
  - **列表内流图相对缩进**：列表续段命中 `is_diagram_line` 时保留 `cont_indent + (raw_indent - base_content)`，避免多级树被 `trim_start()` 拍扁到同一列；普通文本列表续段维持原对齐逻辑不变。
  - **闭合框线字面量保护**：`diagram::is_box_frame_line(body)` 识别 `┌…┐` / `└…┘` / `├…┤` / `│…│` 闭合框线行，直接产出 `MdLine::plain(line_indent, body, style::text())` 跳过行内 Markdown 折叠。

### 3.3 Markdown 代码块头部重排（`src/ui/markdown_render/code_block.rs`）

- **布局变化（以宽度 30 为例，此处仅作设计文档对比示意）**：
  - Before：`▎ rust                    [❐] `（`right_pad = 1`，`button_cols = (26, 29)`）
  - After ：`▎                     rust [❐]`（无尾随空格，`button_cols = (27, 30)`）
- **宽度分档策略（`header_line`）**：
  - `cols >= 7`：`fixed_with_lang = bar_w(1) + left_pad(1) + lang_gap(1) + btn_w(3) = 6`，`lang_budget = cols - 6`；渲染 `▎` + `fill` 空白（`>= 1`）+ `lang_display`（`muted`，超宽截断为 `…`）+ `1` 空格 + `[❐]`（`template_button`）。
  - `4 <= cols <= 6`：`lang_budget == 0`，省略语言名，保持完整 `[❐]` 贴右缘（`"▎[❐]"` / `"▎ [❐]"` / `"▎  [❐]"`）。
  - `1 <= cols <= 3`：极窄兜底，画 `▎` + 裁剪后的 `[❐]` 片段（`"▎"` / `"▎["` / `"▎[❐"`），严格不越界。
- **语言标签清洗兜底（`normalize_lang_label`）**：控制字符转空格、零宽/组合字符剔除后再次 `.trim()`，若为空则回退 `DEFAULT_CODE_LANG`（`"text"`）。

---

## 4. 风险与边界核查

| 风险项 | 评估与缓解 |
|---|---|
| `SystemPromptParts::split` 在 `tail` 对 `>` 转义为 `&gt;` | 经 16 个实机 CLI 会话 / 24 段正文审计，`&gt;` 泄漏数为 `0`，默认模型稳定输出 `->`/`├─>`/`└─>`。 |
| `LX_SYSTEM_PROMPT` 12 KiB 预算约束 | 实测 `11,739 B < 12,288 B`，留有 `549 B` 余量；受 `prompt_stays_small` 单元测试自动守护。 |
| 窄分屏窗格下纯文本框图软折行 | 提示词限制 `<= 78` 列并强调紧凑布局；极端窄窗格下 `wrap_md_line` 保证不越界、不丢字符。 |
| 已有 4 空格缩进代码块兼容性 | 独立起始行、空行后、标题/引用后的 4 空格缩进代码块均 100% 保持既有行为，全量与增量测试全部通过。 |
| TUI 视觉手感 | 终端渲染观感与右缘 `[❐]` 点击手感需用户在 `cargo run` 中最终目视复核。 |

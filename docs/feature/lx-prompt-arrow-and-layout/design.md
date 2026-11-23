# lx Agent 系统提示词表达优化（`->` 逻辑链路与字符布局图）— 设计文档

> 状态：**已完成（待用户确认合并入 `dev`）**（在 `.worktrees/lx-prompt-arrow-and-layout` 分支 `feat/lx-prompt-arrow-and-layout` 完成编码与全部校验）
> 参考规范：
> - `/Users/yonah/projects/company/doc/bp soundbar/AGENTS.md`（链路表达与拓扑图防变形规范）
> - `docs/standards/code-writing-standards.md`（模型提示词英文约束、12 KiB / 16 KiB 字节预算、UTF-16 2000 码元拆分与 XML 转义约束）
> 执行任务清单见 [task.md](task.md)。

---

## 0. 现状核实（经 `codegraph` + `codebase-memory-mcp` + 源码核对）

| 事实 | 现有代码位置 | 对本设计的影响 |
|---|---|---|
| 主对话 Agent `lx` 的系统提示词位于 `src/chat/prompt.rs`（`LX_SYSTEM_PROMPT`，当前约 `8.6 KiB`，`PROMPT_VERSION = "lx-18"`），而非 `src/chat/agent/` | `src/chat/prompt.rs:25-184` | 主对话格式化规范必须落地在 `src/chat/prompt.rs::LX_SYSTEM_PROMPT` 的 `## Presenting your work and final message` 章节下，并同步将 `PROMPT_VERSION` 递增为 `"lx-19"` |
| `src/chat/agent/prompts.rs` 仅存放子 Agent 角色提示词（`EXPLORER_PROMPT`、`EXECUTOR_PROMPT`、`MONITOR_PROMPT`）及委派模式引导 | `src/chat/agent/prompts.rs:110-196` | 仅在只读调研角色 `EXPLORER_PROMPT` 的 `# Final message` 中追加精简 `->` / `├─>` / `└─>` 链路汇报规则；`EXECUTOR_PROMPT`、`MONITOR_PROMPT` 与 `BTW_SYSTEM_PROMPT` 保持轻量不修改 |
| 设置页 API `build_response_json` 与 `put_builtin` 直接引用 `EXPLORER_PROMPT` 常量作为内置默认值与覆写判等基准 | `src/settings/service/subagents.rs:144, 347` | 修改 `EXPLORER_PROMPT` 后设置页默认文案自动同步，无需额外改动设置页服务或前端资源 |
| 全部模型可见提示词严格禁止出现 CJK 字符（`U+4E00..=U+9FFF` 等），且不得出现第三方品牌（`Codex`/`OpenAI`/`Anthropic`） | `src/chat/prompt/tests.rs:69-78, 207-229`、`src/chat/agent/tests/mod.rs:11-28, 1312-1336` | 所有新增提示词正文与示例必须 100% 英文编写；中文仅用于 Rust 注释与设计文档 |
| `LX_SYSTEM_PROMPT` 须保留 codex `base_instructions` 章节标题骨架（含 `## Presenting your work and final message`） | `src/chat/prompt/tests.rs:181-201` | 新增内容以三级标题 `### Logic chains and flow diagrams` 与 `### Layout sketches` 挂在 `## Presenting your work and final message` 下，不破坏既有章节检查 |
| 系统提示字节上限：`LX_SYSTEM_PROMPT.len() < 12_288`（12 KiB），完整 `system_prompt().len() < 16_384`（16 KiB） | `src/chat/prompt/tests.rs:287-298` | 新增两段规则 + 3 个超短范例约 `+1.4 KiB`，更新后 `LX_SYSTEM_PROMPT` 约 `10.0 KiB`，距 12 KiB 红线仍留 `~2.2 KiB` 余量 |
| 线上发送经 `SystemPromptParts::split` 切分：首段 `<= 1900` UTF-16 码元进原生 `system` 槽，其余规则并入首条 `user` 消息的 `<system-instructions>` 并对 `&`/`<`/`>` 做 XML 转义 | `src/chat/transport/mod.rs:35-148`、`src/chat/transport/tests.rs:21-125` | `## Presenting your work and final message` 位于 `tail` 段，不会挤占前 1900 码元的身份与语言首段（上游 Prompt Cache 首段保持稳定）；`>` 在传输层由 `escape_instruction_text` 统一转义（与现有 `<=4`、`>/dev/null` 机制一致），拆分与回拼不变量零破坏 |
| `ask` 工具规则已声明 `For visual choices, put a monospace plain-text sketch (spaces only, no Markdown) in preview.` | `src/chat/prompt.rs:172` | 新 `### Layout sketches` 需明确区分「普通对话回复用 ```` ```text ```` 代码块」与「`ask.preview` 用纯等宽文本不加围栏」，避免两条规则打架 |
| 现有测试中有 1 处硬编码断言 `PROMPT_VERSION == "lx-18"`；`turn_env.rs` / `cache_stability.rs` 中 `"lx-18"` 仅为静态测试夹具字符串；`subagent_roles.rs` 仅校验 `EXPLORER_PROMPT` 首行 `You are an explorer:` | `src/chat/prompt/tests.rs:95`、`src/chat/context/turn_env.rs:155`、`src/chat/context/tests/cache_stability.rs:243`、`src/event/chat/tests/subagent_roles.rs:836` | 只需更新 `src/chat/prompt/tests.rs:95` 的版本号断言并新增覆盖测试，其余测试天然兼容 |

---

## 1. 已确认决策汇总（Grill Me 收口）

| 编号 | 决策维度 | 确认结论 |
|---|---|---|
| D1 | **提示词生效范围** | **主 Agent（`src/chat/prompt.rs::LX_SYSTEM_PROMPT`）落地完整规则**（`->` 逻辑链路、3 类拓扑图、字符布局图与修改方向箭头）；**子 Agent（`src/chat/agent/prompts.rs::EXPLORER_PROMPT`）仅补充精简版 `->` / `├─>` / `└─>` 链路汇报规则**。`EXECUTOR_PROMPT`、`MONITOR_PROMPT`、`BTW_SYSTEM_PROMPT` 保持轻量不改。 |
| D2 | **箭头符号体系与参考文档取舍** | ① **统一使用 `>` 风格箭头**：行内链路用 `->`，分支树用 `├─>` / `└─>`（将参考文档的 `├─►` / `└─►` 替换为 `>`，严禁使用实心三角 `►`），分支内用 `->` / `──>`，纵向顺序流保留 `│` + `▼`。② **吸收结构与防变形规则**：严格区分 3 类图（顺序 `│` + `▼` + `Step 1 / Step 2` 禁用 `├─>`；多选一父节点标 `(choose one)` + `[or]`/`[case 1]` 且汇入下游时全用 `├─>` 不断主干；并联/条件路由标 `[when ...]` 且仅最底叶子用 `└─>`）；主干固定 2 空格缩进；禁止拉长箭头凑对齐；单行视觉宽度 `<= 78` 列防窄窗格折行。③ **剔除飞书硬件汇报专属限制**：不引入“禁止贴代码”“每篇必写 `## 0. 结论速览` 表格”“飞书预览”等限制。 |
| D3 | **字符布局图规范与修改方向箭头** | ① **触发边界**：用户要求设计、评审、对比或修改任何 UI/TUI/页面/面板/组件布局时触发。② **少描述、多图示**：先在 ```` ```text ```` 代码块中给出紧凑单线框字符图（`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼` + 紧凑控件标记如 `[+]` `[≡]` `[WEB]` `[◀]`，宽 `<= 78` 列），后仅补简短要点说明图里看不出的交互/约束，避免大段空间方位口述。③ **修改方向箭头**：涉及布局改造时，用 `Before` -> `After` 字符框通过 `│` + `▼` 连接并附简短变更说明（可配合 `->` 标注移动/增删方向）。④ **与 `ask.preview` 兼容**：调用 `ask` 工具展示视觉选项时，仍将字符图以无围栏纯等宽文本写入 `preview`。 |
| D4 | **写法强度、范例与克制边界** | 采用 **“规则 + 3 个 2~3 行迷你范例（Few-shot）+ 明确克制边界”** 的写法：直接内联顺序流、条件分支、迷你边框布局（`┌Workspaces─────[+]─[≡]┐` / `└[WEB]──────────────[◀]┘`）三段超短范例以保证模型稳定遵守字形；同时明确“简单单句问答不强画图”，防止过度排版干扰日常简洁回复。同步递增 `PROMPT_VERSION`（`"lx-18"` -> `"lx-19"`）。 |

---

## 2. 涉及模块与文件清单

本次改动严格遵循最小修改原则，不新增模块、不改动数据库 Schema、不修改 TUI 渲染或传输层逻辑，共涉及 **4 个 Rust 文件**（2 个生产文件 + 2 个单元测试文件）：

```text
src/
  chat/
    prompt.rs              修改：PROMPT_VERSION 升至 "lx-19"；LX_SYSTEM_PROMPT 的
                                 `## Presenting your work and final message` 下新增
                                 `### Logic chains and flow diagrams` 与 `### Layout sketches`
    prompt/
      tests.rs             修改：更新 PROMPT_VERSION 断言为 "lx-19"；新增提示词链路规范、
                                 禁止 `►` 回归、字符布局示例与字节/UTF-16 拆分验证测试
    agent/
      prompts.rs           修改：EXPLORER_PROMPT 的 `# Final message` 补充精简 `->` / `├─>` / `└─>`
                                 链路汇报指引
      tests/
        mod.rs             修改：在 prompts_have_no_cjk_and_are_composed 中补充 EXPLORER_PROMPT
                                 的链路箭头断言与禁止 `├─►` / `└─►` 回归断言
```

**间接受益但无需改动的代码路径**：
- `src/chat/agent/role.rs:127-133`：`AgentRole::Explorer.system_prompt()` 自动返回更新后的 `EXPLORER_PROMPT`。
- `src/settings/service/subagents.rs:144, 347`：设置页读取内置默认 `explorer` 提示词及保存判等自动同步。
- `src/chat/transport/mod.rs:73-148`：`SystemPromptParts::split` 与 `wrap_system_instructions` 自动处理新长度与 XML 转义。

---

## 3. 核心设计详解与关键代码

### 3.1 主 Agent 系统提示词（`src/chat/prompt.rs`）

#### 3.1.1 版本号递增

```rust
/// 系统提示词版本：提示词语义变化时必须递增（测试与日志据此判定版本）。
pub const PROMPT_VERSION: &str = "lx-19";
```

变更理由：
- 依据 `AGENTS.md` 与 `docs/standards/code-writing-standards.md`，系统提示词发生语义/输出规范变更时必须递增 `PROMPT_VERSION`；
- 环境快照 `<environment_context version="lx-19">` 与日志诊断据此区分不同版本的提示词行为。

#### 3.1.2 `LX_SYSTEM_PROMPT` 新增段落（位于 `## Presenting your work and final message` 下）

将现有 `src/chat/prompt.rs:104-108` 扩展为如下完整英文文本（零 CJK、零第三方品牌、零双引号转义风险）：

```rust
## Presenting your work and final message

- Lead with the outcome, then main changes and why; use bullets for multiple points and prose for one.
- Backtick paths, commands, and identifiers (`path:line`); never paste large files or raw tool payloads.
- End with a concise next step if natural, noting anything unverified.

### Logic chains and flow diagrams

- When explaining call paths, data/signal flows, state transitions, causal steps, or multi-step changes, prefer inline `->` chains (`Input -> parse -> dispatch -> render`) over verbose prose. Skip diagrams for simple one-line answers.
- For multi-line flows, wrap in a fenced `text` code block using `>` arrowheads (`->`, `──>`, `├─>`, `└─>`) — never solid triangle arrowheads — and distinguish 3 patterns:
  1. Sequential steps: vertical `│` + `▼` with `Step 1 / Step 2` (never `├─>`):
     ```text
     Step 1: validate input -> write DB
       │
       ▼
     Step 2: refresh view -> show toast
     ```
  2. Exclusive choice: label parent `(choose one)` and prefix branches `[or]` / `[case 1]` with `├─>`; when branches merge downstream, keep the trunk continuous (`├─>` then `│` + `▼`).
  3. Parallel / conditional routing: prefix each branch with its trigger (`[when ...]`); use `└─>` only on the final leaf with no downstream node:
     ```text
     Router (dispatch by event)
       ├─> [when valid] save state -> emit Saved
       └─> [when invalid] show error -> keep open
     ```
- Trunk indent is fixed at 2 spaces (`  │`, `  ├─>`, `  └─>`, `  ▼`); use short uniform arrows (never stretch arrows to align columns) and keep lines `<= 78` display columns to avoid wrapping.

### Layout sketches

- When asked to design, review, compare, or modify a UI/TUI/page/panel layout, lead with a compact box-drawing sketch (`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼`) in a fenced `text` block instead of long spatial prose; use compact control tokens (`[+]`, `[≡]`, `[WEB]`, `[◀]`), keep width `<= 78` columns, and add only brief bullets for non-obvious behavior:
  ```text
  ┌Workspaces─────[+]─[≡]┐
  └[WEB]──────────────[◀]┘
  ```
- For layout modifications, show `Before` -> `After` sketches linked by `│` + `▼` with a short change note showing move/add/remove direction. (Inside `ask` tool `preview`, use raw monospace plain text without Markdown fences.)
```

#### 3.1.3 关键设计考量

1. **避免负面样本污染模型输出**：
   - 在禁止 `►` 与禁止拉长箭头两条规则中，刻意写为 `never solid triangle arrowheads` 和 `never stretch arrows to align columns`，**不在提示词正文里出现反例符号 `├─►` 或 `───────>`**，防止注意力机制在生成时反向复现反例字形。
2. **三类拓扑图语义边界清晰**：
   - 顺序执行（`Step 1 / Step 2` + `│` + `▼`）、互斥多选一（`(choose one)` + `[or]`/`[case 1]` + 不断主干汇流）、并联/条件路由（`[when ...]` + 尾叶 `└─>`）三者职责完全正交，复刻 `bp soundbar/AGENTS.md` 核心价值。
3. **字符布局图与 `ask.preview` 的协同**：
   - 普通聊天回复里若不包 ```` ```text ````，Markdown 解析器会折叠连续空格或将 `[WEB]` / `─` 渲染失真；因此强制要求在普通回复中包进 fenced `text` block。
   - 同时括号显式注明 `ask` 工具的 `preview` 字段仍维持无 Markdown 围栏的纯等宽草图，与第 172 行 `## Asking the user (ask)` 完全一致无冲突。
4. **字节预算与 Prompt Cache 安全**：
   - 新增文本约 `1,480` 字节（含 UTF-8 框线字符）；`LX_SYSTEM_PROMPT` 总长从约 `8,650` 字节增至约 `10,130` 字节，远低于 `12_288` 字节（12 KiB）硬上限；
   - 完整 `system_prompt()` 约 `11,050` 字节，远低于 `16_384` 字节（16 KiB）硬上限；
   - 新增段落在 `LX_SYSTEM_PROMPT` 的中后部（第 104 行之后），位于 `SystemPromptParts::split` 的 `1900` UTF-16 码元切分点之后：
     - `head`（原生 `system` 槽）保持原有身份、性格、语言、`AGENTS.md`、响应与规划规则，字节完全不变，**不触发 9router 2000 UTF-16 码元截断替换风险**；
     - `tail`（`<system-instructions>` user 前置段）按既有 `escape_instruction_text` 统一转义 `&`/`<`/`>`，不破坏闭合标签安全边界。

---

### 3.2 子 Agent `explorer` 系统提示词（`src/chat/agent/prompts.rs`）

#### 3.2.1 `EXPLORER_PROMPT` 修改内容（`src/chat/agent/prompts.rs:135-139`）

将 `# Final message` 段落更新为：

```rust
# Final message

Your final message is the report and the only thing the caller reads. Lead with the answer, then
the evidence, then anything the caller must know to act on it. When summarizing call chains, data
flows, or branching paths, use compact `->` chains (and `├─>` / `└─>` with `>` arrowheads when
branching, never solid triangles) rather than long prose. Keep it under roughly 40 lines. State
explicitly what you could not verify.
```

#### 3.2.2 关键设计考量

- **定位精准**：`explorer` 专职只读代码/调用链调研，向主 Agent 交付 40 行以内的结构化报告；增加约 `195` 字节的精简链路约束，让主 Agent 拿到的调研结果天然具备 `A -> B -> C` 结构，避免二次转译，同时不塞入与只读调研无关的 UI 框图规范。
- **首行零破坏**：保留 `You are an explorer: ...` 首行与全部工具/只读边界规则，`src/event/chat/tests/subagent_roles.rs:836` 与设置页展示均完全兼容。
- **其他角色不动**：`EXECUTOR_PROMPT`（代码修改执行）、`MONITOR_PROMPT`（命令轮询监控）、`BTW_SYSTEM_PROMPT`（旁路简答）不承担架构讲解或布局设计主责，保持原状以节省每轮 token。

---

## 4. 单元测试与回归防护设计

### 4.1 `src/chat/prompt/tests.rs`

1. 更新既有版本号断言（第 95 行）：
   ```rust
   assert_eq!(PROMPT_VERSION, "lx-19");
   ```
2. 新增单元测试 `prompt_documents_arrow_chains_and_layout_sketches`：
   ```rust
   /// 输出格式规范：逻辑链路必须用 `->` / `├─>` / `└─>`（禁 `►`），
   /// 布局设计优先给等宽字符框图并支持 `Before -> After` 修改方向箭头。
   #[test]
   fn prompt_documents_arrow_chains_and_layout_sketches() {
       for needle in [
           "### Logic chains and flow diagrams",
           "### Layout sketches",
           "->` chains",
           "`├─>`, `└─>`",
           "Step 1 / Step 2",
           "(choose one)",
           "[when ...]",
           "<= 78",
           "┌Workspaces─────[+]─[≡]┐",
           "└[WEB]──────────────[◀]┘",
           "`Before` -> `After`",
           "Skip diagrams for simple one-line answers",
       ] {
           assert!(
               LX_SYSTEM_PROMPT.contains(needle),
               "提示缺少表达格式规则 `{needle}`"
           );
       }
       for forbidden in ["├─►", "└─►", "►"] {
           assert!(
               !LX_SYSTEM_PROMPT.contains(forbidden),
               "提示不得包含旧实心三角箭头 `{forbidden}`"
           );
       }
   }
   ```
3. 复用并跑通既有核心守护测试：
   - `model_facing_prompts_are_english_only`（校验全英文、零 CJK）
   - `prompt_stays_small`（校验 `LX_SYSTEM_PROMPT < 12_288`、`system_prompt() < 16_384`）
   - `prompt_mirrors_the_codex_section_structure`（校验章节骨架未破坏）
   - `prompt_is_lx_specific_and_tool_scoped`（校验零第三方品牌、18 个工具齐全）
   - `chat::transport::tests::*`（校验 `SystemPromptParts::split` 首段 `<= 1900` UTF-16 码元、逐字节无损回拼与 XML 转义）

### 4.2 `src/chat/agent/tests/mod.rs`

在现有 `prompts_have_no_cjk_and_are_composed`（或新增独立测试 `explorer_prompt_prefers_arrow_chains_without_solid_triangles`）中增加断言：

```rust
#[test]
fn explorer_prompt_prefers_arrow_chains_without_solid_triangles() {
    assert!(!has_cjk(EXPLORER_PROMPT));
    assert!(EXPLORER_PROMPT.contains("`->` chains"));
    assert!(EXPLORER_PROMPT.contains("`├─>` / `└─>`"));
    assert!(!EXPLORER_PROMPT.contains('►'));
}
```

---

## 5. 风险与边界核查

| 风险项 | 评估与缓解 |
|---|---|
| `SystemPromptParts::split` 在 `tail` 中对 `>` 进行 `&gt;` 转义 | 现有 `LX_SYSTEM_PROMPT` 与 `LX_BACKGROUND_NOTE` 的 `tail` 已包含 `<=4`、`>/dev/null` 等 `<`/`>` 字符；`escape_instruction_text` 是防止 `</system-instructions>` 注入闭合的强制安全边界，不可关闭。主流模型在 XML 标签内能正确解码 `&gt;` 为 `>`。若后续实测发现某特定弱模型偶发原样输出 `&gt;`，再针对性做回归评估。 |
| 字节预算膨胀 | 新增约 `1.48 KiB`，`LX_SYSTEM_PROMPT` 约 `10.1 KiB`，距 `12 KiB` 测试门限仍有 `~2.1 KiB` 安全缓冲。 |
| 用户已自定义覆写 `explorer` 提示词 | 若用户在设置页手动覆写了 `explorer` 的 `system_prompt`，自定义配置优先于内置 `EXPLORER_PROMPT`（设计预期行为）；未覆写用户自动生效。 |
| 过度画图导致简单回复变啰嗦 | 已在 `### Logic chains and flow diagrams` 中写入 `Skip diagrams for simple one-line answers`，并在 `### Layout sketches` 明确限定于布局设计/评审/对比/修改场景。 |

---

## 6. 补充需求变更（不嵌套 MD 代码块 + 代码块头部右对齐布局）

### 6.1 提示词禁止嵌套 Markdown 围栏代码块（`src/chat/prompt.rs` / `src/chat/agent/prompts.rs`）

- **问题原因**：`lx-tui` 对 AI 助手正文内的 Markdown 围栏代码块（```` ``` ````）与 4 空格缩进代码块均渲染 `▂` 顶边、`▎ ... <lang> [❐]` 头部与每行 `▎` 左栏；若把逻辑流图或单线框布局草图再包一层 ```` ```text ````，会产生视觉厚重的双层边框并污染阅读观感。
- **关键改动**：
  - `src/chat/prompt.rs::LX_SYSTEM_PROMPT`：
    - 明确要求多行逻辑流图与单线框布局草图**直接以纯文本输出，绝不包裹 Markdown 围栏代码块，且行首缩进不得 `>= 4` 空格**（避免触发 `markdown_render::is_indented_code` 缩进代码块）；
    - 移除提示词正文中 3 段迷你范例的 ```` ```text ```` 围栏，并统一顶格/2 空格主干缩进；
    - 精简措辞，使 `LX_SYSTEM_PROMPT` 总长控制在 `12 KiB`（`12_288` 字节）测试预算以内。
  - `src/chat/agent/prompts.rs::EXPLORER_PROMPT`：同步要求 `->` / `├─>` / `└─>` 链路汇报直接以纯文本输出、不包 Markdown 围栏代码块。

### 6.2 Markdown 代码块头部重排（`src/ui/markdown_render/code_block.rs`）

- **布局变化（以宽度 30 为例）**：
  ```text
  Before:
  ▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂
  ▎ rust                    [❐] 
    │
    ▼  语言右移紧邻复制按钮左侧（隔 1 列空白）；移除按钮右侧 1 列空白，按钮贴右缘
  After:
  ▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂
  ▎                     rust [❐]
  ```
- **关键代码（`src/ui/markdown_render/code_block.rs::header_line`）**：
  - 移除原 `right_pad = 1`；`btn_start = cols.saturating_sub(btn_w)`、`btn_end = cols`（例如 `width = 30` 时 `button_cols` 从 `(26, 29)` 右移为 `(27, 30)`）。
  - `fixed_with_lang = bar_w(1) + left_pad(1) + lang_gap(1) + btn_w(3) = 6`；`lang_budget = cols.saturating_sub(6)`：
    - `cols >= 7`：渲染 `▎` + `fill` 空白（`>= 1`）+ `lang_display`（`muted`，超宽截断为 `…`）+ `1` 空格 + `[❐]`（`template_button`）；
    - `4 <= cols <= 6`：`lang_budget == 0`，省略语言并保持 `[❐]` 贴右缘（`"▎[❐]"` / `"▎ [❐]"` / `"▎  [❐]"`）；
    - `1 <= cols <= 3`：极窄兜底，画 `▎` + 裁剪后的 `[❐]` 片段，不越界。
  - 同步更新 `src/ui/markdown_render.rs` 文档注释、`docs/standards/tui-design-requirements.md` 代码块格式规范，以及 `code_block/tests.rs`、`chat_bar_and_history.rs`、`history_hit/tests.rs`、`lx_view.rs` 单元测试与点击命中边界断言。


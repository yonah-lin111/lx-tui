# lx Agent 提示词表达优化与 Markdown 代码块渲染改造 — 执行任务清单

> 状态：**已合并入 `dev`（合并提交 `3344300e`；P0–P7 全部执行完毕并已清理 worktree 与开发分支）**
> 设计依据：[design.md](design.md) | 审查记录：[review.md](review.md) | 验证报告：[verification.md](verification.md)
> 阶段划分：P0（设计与审核）-> P1（主 Agent 提示词）-> P2（`explorer` 提示词）-> P3（首轮单测与 CLI 验证）-> P4（补充需求：无围栏纯文本提示词）-> P5（补充需求：代码块头部右对齐重排）-> P6（补充需求复验）-> P7（Review P0–P3 深度修复与收口）

---

## P0. 开工与初版设计（提交 `1730ef84`）

- [x] 通过 `codegraph` + `codebase-memory-mcp` 核实提示词与渲染链路现状，输出 `design.md` 与 `task.md`。
- [x] 创建独立 worktree `.worktrees/lx-prompt-arrow-and-layout`（分支 `feat/lx-prompt-arrow-and-layout`）并初始化本地代码图谱索引。

## P1. 主 Agent 系统提示词初版更新（提交 `a34982ee`）

- [x] 将 `src/chat/prompt.rs::PROMPT_VERSION` 从 `"lx-18"` 递增至 `"lx-19"`。
- [x] 在 `LX_SYSTEM_PROMPT` 的 `## Presenting your work and final message` 下新增 `### Logic chains and flow diagrams` 与 `### Layout sketches`（后续在 P4 升级为无围栏纯文本、在 P7 精简预算并消除措辞歧义）。

## P2. 子 Agent `explorer` 提示词初版更新（提交 `f568845c`）

- [x] 在 `src/chat/agent/prompts.rs::EXPLORER_PROMPT` 的 `# Final message` 补充 `->` / `├─>` / `└─>` 链路汇报规则，保持 `EXECUTOR_PROMPT`、`MONITOR_PROMPT` 不改（后续在 P4/P7 同步升级为纯文本无围栏与紧凑宽度约束）。

## P3. 首轮单元测试与 CLI 实机验证（提交 `3f1cf01e`、`a7d1364b`）

- [x] 更新 `src/chat/prompt/tests.rs` 与 `src/chat/agent/tests/mod.rs`，定向运行 `chat::prompt::` / `chat::agent::` / `chat::transport::` / `subagent_roles` / `settings::service::subagents` 全部通过（381 passed）。
- [x] 编译 `./target/debug/lx-tui` 并运行首轮独立 CLI 实机验证 V01–V09，编写 `verification.md`。

## P4. 补充需求：提示词取消嵌套 Markdown 围栏代码块（提交 `d5dd425a`）

- [x] 更新 `LX_SYSTEM_PROMPT` 与 `EXPLORER_PROMPT`，要求逻辑流图与字符布局草图直接以纯文本输出，移除 3 段迷你范例中的 ```` ```text ```` 围栏。
- [x] 更新 `src/chat/prompt/tests.rs` 与 `src/chat/agent/tests/mod.rs` 锁定零 ```` ``` ```` 与零 `►` 负向断言，定向测试（`chat::prompt::` / `chat::agent::` / `chat::transport::`）360 passed。

## P5. 补充需求：Markdown 代码块头部 `<lang> [❐]` 右对齐贴右缘（提交 `97a083b6`）

- [x] 修改 `src/ui/markdown_render/code_block.rs::header_line`：移除复制按钮右侧 1 列空白使 `[❐]` 贴齐内容区右缘（`button_cols = (cols - 3, cols)`），将 `<lang>` 移至右侧紧邻 `[❐]` 左侧（间隔 1 列空白），并处理窄宽 `1..=7` 截断/省略兜底。
- [x] 同步更新 `src/ui/markdown_render.rs` 与 `docs/standards/tui-design-requirements.md`，适配并补充 `code_block/tests.rs`、`chat_bar_and_history.rs`、`history_hit/tests.rs`、`lx_view.rs` 单元测试（153 passed）。

## P6. 补充需求端到端复验与文档同步（提交 `0ac13b39`）

- [x] 重新编译 `./target/debug/lx-tui` 并执行 V10–V12 实机与 UI 复验，同步更新 `design.md`、`task.md`、`verification.md`。

---

## P7. 深度 Review（`review.md`）与 P0–P3 全部修复

- [x] **Review 建档（提交 `74655fc`）**：通过多维只读审查输出 `docs/feature/lx-prompt-arrow-and-layout/review.md`，按 `P0 -> P3` 完整记录关键点、根因、实机证据与修复方案。
- [x] **P0 + P2-1 + P2-2(UI/Render) + P3-4 修复（提交 `357662b`）**：
  - 新增 `src/ui/markdown_render/diagram.rs`（65 行）：实现 `is_diagram_line`、`is_box_frame_line`、`can_start_indented_code`（CommonMark §4.4）；
  - 更新 `src/ui/markdown_render.rs`、`incremental.rs` 与 `code_block.rs`：三套状态机同步 `prev_block`/`saw_blank_line` 与缩进代码块守卫，豁免纯文本流图（含 V10 8 空格、V07 6/10 空格列表树、V08 6 空格续行），列表内流图保留相对树形缩进，闭合框线行按字面量等宽渲染跳过行内 Markdown 折叠；
  - 修复 `code_block::normalize_lang_label` 纯零宽/纯控制字符语言标签回退 `DEFAULT_CODE_LANG`（`"text"`）；
  - 补全 `code_block/tests.rs`（V10/V07/V08/闭合框图含标记/纯零宽与控制字符语言/`cols = 1, 2, 3, 8` 与 `width = None`）、`incremental/tests.rs`（混合纯文本流图/框图增量等价）与 `lx_view.rs`（双击右对齐语言列与按钮列）；
  - 修正 `grid.rs:26`、`selection/tests.rs:626` 旧注释及 `docs/standards/tui-design-requirements.md:50`（明确 `< 7` 省略语言、`< 4` 裁剪按钮）。
- [x] **P1 + P2-2(Chat Prompts) 修复（提交 `917bcfc`）**：
  - 精简重写 `LX_SYSTEM_PROMPT` 的 `### Logic chains and flow diagrams` 与 `### Layout sketches`：消除 4 空格禁令几何矛盾、以空行分隔 3 段范例避免打断有序列表、`single-line` 改为 `light box-drawing sketch`、补充框内纯文本提示、对齐 `ask.preview` 为 `spaces only with no Markdown at all`，将体积从 `12,012 B` 压至 `11,739 B`（留出 `549 B` 预算余量）；
  - 完善 `EXPLORER_PROMPT`（紧凑扁平 `->` 链与 `<= 78` 列）并在 `BTW_SYSTEM_PROMPT` 追加轻量纯文本 `->` 约束；
  - 清理 `src/chat/prompt/tests.rs`（精简 `forbidden`、迁移 `PROMPT_VERSION` 断言、扩展 `has_cjk` 并纳入 `BTW_SYSTEM_PROMPT`）与 `src/chat/agent/tests/mod.rs`（消除脆弱换行绑定）。
- [x] **验证与收口**：
  - 受影响模块全量测试：`rtk cargo test --lib -- ui::markdown_render:: ui::main_content::lx:: event::tests::lx_view chat::prompt:: chat::agent:: chat::transport:: settings::service::subagents`（**1307 passed, 0 failed**）；
  - `rtk cargo fmt --check` 与 `rtk cargo clippy --all-targets -- -D warnings` 全部通过（0 errors）；
  - 重新编译 `./target/debug/lx-tui` 完成 V13 实机复验（`sess-18eab13ec8620a28-0`），全库 16 会话 / 24 段正文保持 0 `►`、0 `&gt;`；
  - 同步更新 `design.md`、`task.md`、`verification.md` 与 `review.md` 状态为已修复并提交（`0fa3670b`）。
- [x] **合并与清理**：
  - 将 `feat/lx-prompt-arrow-and-layout` 合并入主工作区 `dev`（`3344300e`，无冲突）；
  - 在主工作区 `dev` 完成合并后定向单测（`1307 passed, 5 ignored, 0 failed`）、`cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`（0 errors）；
  - 停止该 worktree 下的运行进程并移除 `.worktrees/lx-prompt-arrow-and-layout`、分支 `feat/lx-prompt-arrow-and-layout` 及隔离开发库 `~/.lx-t-dev/db/worktrees/lx-prompt-arrow-and-layout-ccc760eb/`。

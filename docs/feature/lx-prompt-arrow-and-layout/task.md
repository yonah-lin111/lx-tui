# lx Agent 系统提示词表达优化（`->` 逻辑链路与字符布局图）— 执行任务清单

> 状态：**执行中**（正在 `.worktrees/lx-prompt-arrow-and-layout` 分支 `feat/lx-prompt-arrow-and-layout` 逐项执行并按 task 提交）
> 设计依据：[design.md](design.md)
> 阶段划分：P0（审核门槛）-> P1（主 Agent 提示词更新）-> P2（`explorer` 子 Agent 提示词更新）-> P3（单元测试与回归校验）

---

## P0. 开工门槛

- [x] 用户审核确认 [design.md](design.md) 与本 `task.md` 后再开始编码。
- [x] 核对工作区当前修改状态，仅触碰设计范围内的 4 个文件（不改无关代码、不修改 Git 状态）。

---

## P1. 主 Agent 系统提示词更新（`src/chat/prompt.rs`）

- [ ] 将 `PROMPT_VERSION`（第 28 行）从 `"lx-18"` 更新为 `"lx-19"`。
- [ ] 在 `LX_SYSTEM_PROMPT` 的 `## Presenting your work and final message` 章节（第 104–108 行）下新增两个三级小节（全英文、零 CJK、零第三方品牌、零 `►` 反例字符）：
  - `### Logic chains and flow diagrams`：
    - 逻辑链路/调用路径/数据流/状态流转/因果步骤优先使用行内 `->` 串联（`Input -> parse -> dispatch -> render`）；简单单句回答不强行画图。
    - 多行流图包在 ```` ```text ```` 代码块中，统一使用 `>` 风格箭头（`->`、`──>`、`├─>`、`└─>`），严禁使用实心三角箭头；明确区分 3 类图（顺序 `│` + `▼` + `Step 1 / Step 2` 禁 `├─>`；互斥多选一 `(choose one)` + `[or]`/`[case 1]` 且下游汇流保持主干不断；并联/条件路由 `[when ...]` 且仅末尾叶子用 `└─>`），内联 2 段超短 3 行范例。
    - 防变形约束：主干固定 2 空格缩进（`  │`、`  ├─>`、`  └─>`、`  ▼`）、统一短箭头不拉长凑对齐、单行宽度 `<= 78` 视觉列。
  - `### Layout sketches`：
    - 用户要求设计、评审、对比或修改 UI/TUI/页面/面板布局时，优先在 ```` ```text ```` 代码块中给出单线框字符布局图（`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼`）+ 紧凑控件标记（`[+]`、`[≡]`、`[WEB]`、`[◀]`），宽度 `<= 78` 列，替代长篇空间方位描述；图后仅附极简非显性约束要点；内联 `┌Workspaces─────[+]─[≡]┐` / `└[WEB]──────────────[◀]┘` 迷你范例。
    - 涉及布局改造时，使用 `Before` -> `After` 字符框通过 `│` + `▼` 连接并附简短方向说明。
    - 注明 `ask` 工具 `preview` 仍维持无 Markdown 围栏的纯等宽文本草图，与 `## Asking the user (ask)` 保持一致。
- [ ] 核查 `src/chat/prompt.rs` 总行数 `< 1000` 行，且 `LX_SYSTEM_PROMPT` 总字节数 `< 12_288`。

---

## P2. 子 Agent `explorer` 提示词更新（`src/chat/agent/prompts.rs`）

- [ ] 在 `EXPLORER_PROMPT` 的 `# Final message` 段落（第 135–139 行）补充精简链路表达指引：总结调用链、数据流或分支路径时优先使用紧凑 `->` 链（分支用 `├─>` / `└─>` 的 `>` 箭头，不用实心三角），替代冗长文字描述。
- [ ] 保持 `EXPLORER_PROMPT` 首行 `You are an explorer:`、40 行报告上限、只读边界声明完全不变。
- [ ] 保持 `EXECUTOR_PROMPT`、`MONITOR_PROMPT` 与 `BTW_SYSTEM_PROMPT` 原样不改。

---

## P3. 单元测试补充与精确校验

- [ ] 更新 `src/chat/prompt/tests.rs`：
  - 第 95 行版本号断言更新为 `assert_eq!(PROMPT_VERSION, "lx-19");`。
  - 新增 `prompt_documents_arrow_chains_and_layout_sketches` 测试，锁定：
    - 两个新子标题与核心规则关键词（`->`、`├─>`、`└─>`、`Step 1 / Step 2`、`(choose one)`、`[when ...]`、`<= 78`、`Before` -> `After`、简单问答克制边界）；
    - 迷你边框布局范例（`┌Workspaces─────[+]─[≡]┐`、`└[WEB]──────────────[◀]┘`）；
    - 禁止出现 `├─►`、`└─►`、`►` 的负向断言。
- [ ] 更新 `src/chat/agent/tests/mod.rs`：
  - 新增 `explorer_prompt_prefers_arrow_chains_without_solid_triangles` 测试，锁定 `EXPLORER_PROMPT` 的 `->` / `├─>` / `└─>` 规则、无 CJK、无 `►`。
- [ ] 执行精确校验（优先通过 `rtk` 封装）：
  - `rtk cargo test chat::prompt::`
  - `rtk cargo test chat::agent::`
  - `rtk cargo test chat::transport::`
  - `rtk cargo test event::chat::tests::subagent_roles`
  - `rtk cargo test settings::service::subagents`
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
- [ ] 校验无误后更新 `design.md` 与 `task.md` 状态为已完成并汇总变更结果。

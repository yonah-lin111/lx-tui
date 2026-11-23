# lx Agent 系统提示词表达优化（`->` 逻辑链路与字符布局图）— 执行任务清单

> 状态：**已完成（待用户确认合并入 `dev`）**（P0–P3 全部执行完毕并按 task 提交，定向测试 / `fmt` / `clippy` 全绿）
> 设计依据：[design.md](design.md)
> 阶段划分：P0（审核门槛）-> P1（主 Agent 提示词更新）-> P2（`explorer` 子 Agent 提示词更新）-> P3（单元测试与回归校验）

---

## P0. 开工门槛

- [x] 用户审核确认 [design.md](design.md) 与本 `task.md` 后再开始编码。
- [x] 核对工作区当前修改状态，仅触碰设计范围内的 4 个文件（不改无关代码、不修改 Git 状态）。

---

## P1. 主 Agent 系统提示词更新（`src/chat/prompt.rs`）

- [x] 将 `PROMPT_VERSION`（第 28 行）从 `"lx-18"` 更新为 `"lx-19"`。
- [x] 在 `LX_SYSTEM_PROMPT` 的 `## Presenting your work and final message` 章节（第 104–108 行）下新增两个三级小节（全英文、零 CJK、零第三方品牌、零 `►` 反例字符）：
  - `### Logic chains and flow diagrams`：
    - 逻辑链路/调用路径/数据流/状态流转/因果步骤优先使用行内 `->` 串联（`Input -> parse -> dispatch -> render`）；简单单句回答不强行画图。
    - 多行流图包在 ```` ```text ```` 代码块中，统一使用 `>` 风格箭头（`->`、`──>`、`├─>`、`└─>`），严禁使用实心三角箭头；明确区分 3 类图（顺序 `│` + `▼` + `Step 1 / Step 2` 禁 `├─>`；互斥多选一 `(choose one)` + `[or]`/`[case 1]` 且下游汇流保持主干不断；并联/条件路由 `[when ...]` 且仅末尾叶子用 `└─>`），内联 2 段超短 3 行范例。
    - 防变形约束：主干固定 2 空格缩进（`  │`、`  ├─>`、`  └─>`、`  ▼`）、统一短箭头不拉长凑对齐、单行宽度 `<= 78` 视觉列。
  - `### Layout sketches`：
    - 用户要求设计、评审、对比或修改 UI/TUI/页面/面板布局时，优先在 ```` ```text ```` 代码块中给出单线框字符布局图（`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼`）+ 紧凑控件标记（`[+]`、`[≡]`、`[WEB]`、`[◀]`），宽度 `<= 78` 列，替代长篇空间方位描述；图后仅附极简非显性约束要点；内联 `┌Workspaces─────[+]─[≡]┐` / `└[WEB]──────────────[◀]┘` 迷你范例。
    - 涉及布局改造时，使用 `Before` -> `After` 字符框通过 `│` + `▼` 连接并附简短方向说明。
    - 注明 `ask` 工具 `preview` 仍维持无 Markdown 围栏的纯等宽文本草图，与 `## Asking the user (ask)` 保持一致。
- [x] 核查 `src/chat/prompt.rs` 总行数 `< 1000` 行，且 `LX_SYSTEM_PROMPT` 总字节数 `< 12_288`。

---

## P2. 子 Agent `explorer` 提示词更新（`src/chat/agent/prompts.rs`）

- [x] 在 `EXPLORER_PROMPT` 的 `# Final message` 段落（第 135–139 行）补充精简链路表达指引：总结调用链、数据流或分支路径时优先使用紧凑 `->` 链（分支用 `├─>` / `└─>` 的 `>` 箭头，不用实心三角），替代冗长文字描述。
- [x] 保持 `EXPLORER_PROMPT` 首行 `You are an explorer:`、40 行报告上限、只读边界声明完全不变。
- [x] 保持 `EXECUTOR_PROMPT`、`MONITOR_PROMPT` 与 `BTW_SYSTEM_PROMPT` 原样不改。

---

## P3. 单元测试补充与精确校验

- [x] 更新 `src/chat/prompt/tests.rs`：
  - 第 95 行版本号断言更新为 `assert_eq!(PROMPT_VERSION, "lx-19");`。
  - 新增 `prompt_documents_arrow_chains_and_layout_sketches` 测试，锁定：
    - 两个新子标题与核心规则关键词（`->`、`├─>`、`└─>`、`Step 1 / Step 2`、`(choose one)`、`[when ...]`、`<= 78`、`Before` -> `After`、简单问答克制边界）；
    - 迷你边框布局范例（`┌Workspaces─────[+]─[≡]┐`、`└[WEB]──────────────[◀]┘`）；
    - 禁止出现 `├─►`、`└─►`、`►` 的负向断言。
- [x] 更新 `src/chat/agent/tests/mod.rs`：
  - 新增 `explorer_prompt_prefers_arrow_chains_without_solid_triangles` 测试，锁定 `EXPLORER_PROMPT` 的 `->` / `├─>` / `└─>` 规则、无 CJK、无 `►`。
- [x] 执行精确校验（优先通过 `rtk` 封装）：
  - `rtk cargo test --lib -- chat::prompt:: chat::agent:: chat::transport:: event::chat::tests::subagent_roles settings::service::subagents`（381 passed, 0 failed）
  - `rtk cargo fmt --check`（通过）
  - `rtk cargo clippy --all-targets -- -D warnings`（0 errors，仅 Cargo.toml 既有双 bin target 提示）
- [x] 校验无误后更新 `design.md` 与 `task.md` 状态为已完成并汇总变更结果。

---

## P4. 补充需求：提示词禁止嵌套 Markdown 围栏代码块（`src/chat/prompt.rs`、`src/chat/agent/prompts.rs`）

- [x] 更新 `LX_SYSTEM_PROMPT` 的 `### Logic chains and flow diagrams` 与 `### Layout sketches`：
  - 明确要求流图与字符布局草图直接以纯文本输出，禁止包裹 Markdown 围栏代码块，禁止 `>= 4` 前导空格缩进；
  - 移除提示词 3 段迷你范例中的 ```` ```text ```` 围栏并优化措辞，确保 `LX_SYSTEM_PROMPT.len() < 12_288`。
- [x] 更新 `EXPLORER_PROMPT` 的 `# Final message`，明确纯文本无围栏代码块输出。
- [x] 更新 `src/chat/prompt/tests.rs` 与 `src/chat/agent/tests/mod.rs` 锁定负向断言（禁止提示词正文出现 ```` ``` ```` 与 `►`），通过 `chat::prompt::` / `chat::agent::` / `chat::transport::` 共 360 项单测并原子提交（`d5dd425`）。

---

## P5. 补充需求：Markdown 代码块语言右对齐邻接复制按钮且按钮贴右缘（`src/ui/markdown_render/code_block.rs`）

- [x] 修改 `src/ui/markdown_render/code_block.rs::header_line`：
  - 移除复制按钮右侧 1 列尾随空白，按钮位置右移至贴齐内容区右缘（`button_cols = (cols - 3, cols)`）；
  - 将语言标签移至右侧紧邻 `[❐]` 左侧（间隔 1 列空白），`▎` 与语言之间保留弹性填充空白（至少 1 列）；
  - 覆盖极窄宽度 `1..=7` 的省略语言与裁剪按钮兜底。
- [x] 同步更新 `src/ui/markdown_render.rs` 与 `docs/standards/tui-design-requirements.md` 规范描述。
- [x] 适配并补充回归测试：
  - `src/ui/markdown_render/code_block/tests.rs`（覆盖标准宽度、默认 `text`、窄宽 `4..=10`、控制/零宽字符清洗，以及纯文本流图/布局框图不触发代码块 chrome 回归）；
  - `src/ui/main_content/lx/tests/chat_bar_and_history.rs`（断言 `js [❐]` 且不再出现 `▎ js`）；
  - `src/ui/main_content/lx/history_hit/tests.rs`（断言紧邻左侧间隔与 `rust` 末字符均不触发复制、`[❐]` 贴右缘命中）；
  - `src/event/tests/lx_view.rs`（验证右缘 `geom.rect.right() - 1` 点击 `[❐]` 正常复制并弹窗格内 toast）。
- [x] 通过受影响 UI/事件单测（153 passed）、`cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings` 并原子提交（`97a083b`）。

---

## P6. 补充需求端到端复验与文档收口

- [x] 重新编译 `./target/debug/lx-tui` 并在隔离 worktree 下执行新 CLI 实机验证（V10 / V11）及代码块头部渲染/点击验证（V12），确认纯文本流图与布局图均不再嵌套 Markdown 围栏代码块。
- [x] 同步更新 `design.md`、`task.md` 与 `verification.md` 并提交。

# `lx` 消息列表流图悬挂缩进、回到底部窄宽保底、`wait` 过滤与卡片精简 — 验证报告 (`verification.md`)

- **执行日期**：2026-12-06
- **工作区**：`.worktrees/lx-message-ux-and-wait-filtering`（分支 `feat/lx-message-ux-and-wait-filtering`）
- **相关提交**：
  - `8fb42b10` `docs: add design and task plan for lx message ux and wait filtering`
  - `aeedf72b` `feat(lx): add hanging indent and tree trunk continuation for arrow and tree prefixes`
  - `58b544aa` `feat(lx): keep jump-to-bottom button visible at narrow widths with compact arrow fallback`
  - `dba746b3` `feat(lx): hide bottom explanation line in Plan tool card`
  - `a0a9b44a` `feat(lx): simplify merged switch cards to single a -> b transition without xN count`
  - `99183cb4` `feat(subagent): filter completed delivered agents from wait_agent unless reused`
  - `bb3bfb55` `feat(hybrid): filter completed delivered external agents from wait unless reused`
  - `03a18879` `chore(lx): fix clippy lint and mark design/task plan completed`
  - `8e17b0ed` `test(lx): add end-to-end PTY verification suite and verification report`
  - `14df0783` `feat(lx): defer mid-stream model/permission switch cards to dedicated steer_strip rows until turn end`
  - `abd08409` `test(lx): add V12 PTY E2E verification for mid-stream switch strip and update docs`
  - `c6e30b4b` `feat(lx): unify ordered pending turn actions queue (model/permission/usage/shell) with numbered strip and LIFO Esc recall`
- **二进制**：`./target/debug/lx` 与 `./target/debug/lxc`（`CARGO_INCREMENTAL=0 cargo build --bin lx --bin lxc` 通过）
- **默认模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`（用户环境默认 DeepSeek 模型）
- **隔离数据库**：`~/.lx-t-dev/db/worktrees/lx-message-ux-and-wait-filtering-04da8f48/lx.db`
- **CLI 实测保留会话（供用户验收）**：
  - Session ID：`sess-18ee96d1d39018f0-0`
  - 标题：`Verify lx-message-ux-and-wait-filtering`
  - 用户可直接在该 worktree 下执行 `./target/debug/lx chat --session sess-18ee96d1d39018f0-0`（或 `./target/debug/lxc --session sess-18ee96d1d39018f0-0`）打开并验收真实会话的 TUI 渲染效果。
- **验证方式**：
  1. **静态校验（V0）**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo build --bin lx --bin lxc`。
  2. **真实 CLI + 默认 DeepSeek 模型端到端会话验证（V1–V5）**：在 `.worktrees/lx-message-ux-and-wait-filtering` 中直接调用 `./target/debug/lx exec` / `lx exec resume` / `lx session show` 驱动真实默认 DeepSeek 模型创建并续跑持久化会话 `sess-18ee96d1d39018f0-0`（注：关闭本次不参与验证的 4 个外部 MCP 避免重复启动 MCP 进程，完全使用原生内置工具与真实默认 DeepSeek 推理接口）。
  3. **全新 PTY 端到端集成测试（V6–V13）**：新建独立集成测试文件 `tests/lx_message_ux_and_wait_filtering_verify.rs`（**不与已有单元测试重复**），通过 `portable_pty` + `lx_tui::terminal::Terminal` 驱动真实 `lx chat` / `lx chat --session` 与 `lx exec` 进程二进制，在终端仿真屏幕上逐格校验全部 7 项功能（流图树形/箭头悬挂缩进、窄屏回到底部按钮与鼠标点击、Plan 卡片隐藏底部灰字、合并模型/权限/目录切换卡片单跳 `a -> b` 无 `xN`、内置 `wait_agent` 与外部 `hybrid_agent(action="wait")` 过滤与重新唤醒、流式输出期间统一有序待生效队列 `Model`/`Permission`/`Usage`/`!cmd` 序号展示 + `Esc` 依次 LIFO 撤销 + 轮末 FIFO 落位）。

---

## 总结论

| 类别 | 覆盖范围 | 项数 | 结果 |
|---|---|---:|---|
| 静态校验 | `fmt` / `clippy` / `build` / 文件行数与规范 | V0-1 – V0-4 | **全部通过** |
| CLI 真实 DeepSeek 会话验证 | 工作区默认模型 + `update_plan` + 树形/箭头回复 + `wait_agent` 过滤/唤醒/显式点名 + 连续模型切换 | V1 – V5 | **全部通过** |
| 全新 PTY 端到端集成测试 | `tests/lx_message_ux_and_wait_filtering_verify.rs` 覆盖全部 7 项改动（含统一有序待生效队列与 `Esc` 依次撤销） | V6 – V13 | **8/8 通过（8.49s）** |
| 已有相关单元测试复核 | `markdown_render` / `chat_bar` / `history` / `text` / `subagent` / `hybrid` | 944 项 | **944 passed, 0 failed** |

> 附注（基线已有无关项）：全量 `cargo test --lib` 中发现主线 `dev` 已存在的无关 `db::*` 历史迁移升级测试（`duplicate column name: message_id`）及 `event::chat::tests::flow::two_calls_in_one_response_run_serially_in_ordinal_order`，本次改动未触碰 `src/db/` 或文件工具并发调度，相关问题已如实记录，不混入本分支修复。

---

## 1. 静态校验（V0）

### V0-1 `cargo fmt --check`

- **输入内容**：`.worktrees/lx-message-ux-and-wait-filtering` 全部 Rust 源码及新建集成测试 `tests/lx_message_ux_and_wait_filtering_verify.rs`。
- **验证步骤**：
  1. `cd .worktrees/lx-message-ux-and-wait-filtering`
  2. `cargo fmt --check`
- **期望结果**：退出码 `0`，无任何格式差异。
- **实测结果**：通过（退出码 `0`，0 diff）。

### V0-2 `cargo clippy --all-targets -- -D warnings`

- **输入内容**：全部 lib、bin、单元测试与全新集成测试目标。
- **验证步骤**：
  1. `CARGO_INCREMENTAL=0 cargo clippy --all-targets -- -D warnings`
  2. `CARGO_INCREMENTAL=0 cargo clippy --test lx_message_ux_and_wait_filtering_verify -- -D warnings`
- **期望结果**：退出码 `0`，0 errors、0 warnings。
- **实测结果**：通过（退出码 `0`，0 errors、0 warnings）。

### V0-3 生产二进制构建

- **输入内容**：`lx` 与 `lxc` 目标二进制。
- **验证步骤**：
  1. `CARGO_INCREMENTAL=0 cargo build --bin lx --bin lxc`
- **期望结果**：退出码 `0`，生成 `./target/debug/lx` 与 `./target/debug/lxc`。
- **实测结果**：通过（耗时 `1m 32s`，生成可执行文件）。

### V0-4 生产代码规范核查

- **输入内容**：本次改动涉及的全部 26 个生产源文件。
- **验证步骤**：
  1. 使用 `wc -l` 检查每个改动生产文件总行数；
  2. 使用 `git diff` 检查生产代码新增行是否包含 `.unwrap(` 或 `.expect(`；
  3. 检查数据库 `src/db/mod.rs` 的 `SCHEMA_VERSION` 与 `src/ui/right_panel/todo/` 是否零改动。
- **期望结果**：
  - 全部生产文件严格 ≤ 1000 行（最大为 `src/ui/text.rs` 991 行、`src/event/chat/hybrid/spawn_resume.rs` 983 行、`src/ui/markdown_render/diagram/mod.rs` 982 行）；
  - 生产代码新增 0 处 `unwrap()` / `expect()`；
  - `src/db/` 与 `src/ui/right_panel/todo/` 零改动。
- **实测结果**：全部通过。

---

## 2. 真实 CLI + 默认 DeepSeek 模型端到端会话验证（V1–V5）

> 以下全部命令在 `.worktrees/lx-message-ux-and-wait-filtering` 中直接调用 `./target/debug/lx` 执行，使用环境默认的 DeepSeek 模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`，并保留真实会话 `sess-18ee96d1d39018f0-0`（标题 `Verify lx-message-ux-and-wait-filtering`）供用户直接启动 TUI 验收。

### V1 工作区隔离库与默认 DeepSeek 模型核验

- **输入内容**：无用户对话输入，读取当前 worktree 工作区状态与模型列表。
- **验证步骤**：
  1. `./target/debug/lx workspace status --json`
  2. `./target/debug/lx model list --json`
- **期望结果**：
  - `workspace status` 显示 `branch = "feat/lx-message-ux-and-wait-filtering"`、`trusted = true`，且隔离库落在 `~/.lx-t-dev/db/worktrees/lx-message-ux-and-wait-filtering-04da8f48/lx.db`（不污染主 checkout 数据库）；
  - `defaultModel` 指向默认 DeepSeek 模型 `provider-alq374 / cbcn/deepseek-v4.1-flash (medium)`。
- **实测结果**：通过。
  - `database`: `/Users/yonah/.lx-t-dev/db/worktrees/lx-message-ux-and-wait-filtering-04da8f48/lx.db`
  - `defaultModel`: `{"model":"cbcn/deepseek-v4.1-flash","provider":"provider-alq374","variant":"medium"}`

### V2 创建真实会话：触发 `update_plan`（含 `explanation`）+ 首轮 `spawn_agent` / `wait_agent` + 树形/箭头长行回复

- **输入内容**：
  - 模型：默认 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`
  - Prompt：要求模型依次调用 `update_plan`（带 `explanation = "VERIFY_HIDDEN_PLAN_EXPLANATION_TOKEN"` 与 3 个状态各异的步骤）、派发 1 个 `explorer` 子代理 `wave_one`（`WAVE_ONE_DONE`）、调用空 `targets` `wait_agent`，并输出不含代码围栏的 `├─>` / `└─>` / `->` 长流图文本。
- **验证步骤**：
  1. 运行 `./target/debug/lx exec --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<prompt>" </dev/null`
  2. 记录新建会话 ID，通过 `./target/debug/lx session show <session_id> --tools --json` 核查工具调用与助手回复落库结果。
- **期望结果**：
  - 成功创建持久化会话；
  - `update_plan` 正常落库，保留 `explanation` 字段在 JSON 中（确保模型上下文不丢失，供 TUI 验证渲染层隐藏）；
  - 首轮空 `targets` `wait_agent` 返回 `agents: [wave_one]` 且携带 `report: "WAVE_ONE_DONE"`；
  - 助手最终正文完整输出 3 条长树形/箭头文本行（`  ├─> ...`、`  └─> ...`、`  -> ...`）。
- **实测结果**：通过。
  - 创建会话：`sess-18ee96d1d39018f0-0`
  - `update_plan` 落库：`{"explanation":"VERIFY_HIDDEN_PLAN_EXPLANATION_TOKEN","plan":[...],"revision":1,"tool":"update_plan"}`
  - `spawn_agent` 派发：`sub-18ee96d32336ac10-15`（`Turing`, `/root/wave_one`）
  - 首轮 `wait_agent(targets=[])` 返回：`agents` 长度 `1`（`Turing`, `report: "WAVE_ONE_DONE"`）
  - 助手正文完整包含 3 条长 `├─>` / `└─>` / `->` 文本行。

### V3 续跑会话：真实多步验证 `wait_agent` 过滤已完成旧 agent、忽略仅 `resume` 的 `idle`、重新纳入 `send_input` 唤醒的 agent

- **输入内容**：
  - 会话：`sess-18ee96d1d39018f0-0`
  - Prompt：要求模型严格按顺序执行 4 次空 `targets` `wait_agent`：
    1. 立即调用 `wait_agent(targets=[])`（此时仅存在第 1 轮已完成且已交付的 `wave_one`）；
    2. 派发新 `explorer` 子代理 `wave_two`（`WAVE_TWO_DONE`），再调 `wait_agent(targets=[])`；
    3. 调用 `resume_agent("/root/wave_one")`（只唤醒至 `idle`，不发消息），立即调 `wait_agent(targets=[])`；
    4. 调用 `send_input("/root/wave_one", "Reply concisely with WAVE_ONE_REUSED and nothing else.")`，再调 `wait_agent(targets=[])`。
- **验证步骤**：
  1. 运行 `./target/debug/lx exec resume sess-18ee96d1d39018f0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<prompt>" </dev/null`
  2. 运行 `./target/debug/lx session show sess-18ee96d1d39018f0-0 --tools --json` 逐条校验 `seq=3` 中的 7 次工具调用原始返回 JSON。
- **期望结果**：
  - 第 1 次 `wait_agent(targets=[])`：`agents: []`（已完成已交付的 `wave_one` 被彻底过滤）；
  - 第 2 次 `wait_agent(targets=[])`：`agents: [wave_two]`（仅返回新派发的 `wave_two`，绝不夹带旧 `wave_one`）；
  - 第 3 次 `wait_agent(targets=[])`（`resume_agent` 后未 `send_input`）：`agents: []`（仅唤醒停在 `idle` 仍不显示）；
  - 第 4 次 `wait_agent(targets=[])`（`send_input` 后）：`agents: [wave_one]` 且携带第 2 轮新报告 `WAVE_ONE_REUSED`（绝不夹带已完成的 `wave_two`）。
- **实测结果**：通过。`session show --tools --json` 实测工具结果摘录：
  1. `wait_agent(targets=[])` → `{"agents":[],"all":true,"timed_out":false,"tool":"wait_agent","wait_for":"all"}`
  2. `spawn_agent(wave_two)` → `sub-18ee96d94e5320f8-1a`（`Curie`, `/root/wave_two`）
  3. `wait_agent(targets=[])` → `{"agents":[{"agent_id":"sub-18ee96d94e5320f8-1a","agent_path":"/root/wave_two","nickname":"Curie","report":"WAVE_TWO_DONE","status":"completed",...}]}`
  4. `resume_agent("/root/wave_one")` → `{"agent_id":"sub-18ee96d32336ac10-15","queued_count":0,"status":"idle"}`
  5. `wait_agent(targets=[])` → `{"agents":[],"all":true,"timed_out":false,"tool":"wait_agent","wait_for":"all"}`
  6. `send_input("/root/wave_one", ...)` → `{"agent_id":"sub-18ee96d32336ac10-15","status":"running",...}`
  7. `wait_agent(targets=[])` → `{"agents":[{"agent_id":"sub-18ee96d32336ac10-15","agent_path":"/root/wave_one","nickname":"Turing","report":"WAVE_ONE_REUSED","status":"completed",...}]}`

### V4 续跑会话：显式 `targets` 点名已完成旧 agent 仍正常返回

- **输入内容**：
  - 会话：`sess-18ee96d1d39018f0-0`
  - Prompt：要求模型调用 `wait_agent(targets=["/root/wave_two"])` 显式点名已在上一轮完成的 `wave_two`。
- **验证步骤**：
  1. `./target/debug/lx exec resume sess-18ee96d1d39018f0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<prompt>" </dev/null`
  2. 检查 `session show --tools --json` 中 `seq=14` 的 `wait_agent` 工具输出。
- **期望结果**：`all: false`，返回 `agents: [wave_two]`（`status: "completed"`，`report: null`，不重复投递已领过的报告）。
- **实测结果**：通过。实测输出：
  `{"agents":[{"agent_id":"sub-18ee96d94e5320f8-1a","agent_path":"/root/wave_two","nickname":"Curie","report":null,"role":"explorer","status":"completed","title":"Verify wave two agent"}],"all":false,"timed_out":false,"tool":"wait_agent","wait_for":"all"}`

### V5 续跑会话：在同一会话上执行 3 次模型思考等级切换并重命名会话供验收

- **输入内容**：在同一会话 `sess-18ee96d1d39018f0-0` 上依次以 `-m provider-alq374/cbcn/deepseek-v4.1-flash#low`、`#high`、`#medium` 执行 3 轮对话。
- **验证步骤**：
  1. 依次执行 3 条 `lx exec resume sess-18ee96d1d39018f0-0 -m ...` 命令；
  2. 查询隔离 SQLite DB 中的 `agent_model_switch` 表确认切换记录落库；
  3. 执行 `./target/debug/lx session rename sess-18ee96d1d39018f0-0 "Verify lx-message-ux-and-wait-filtering"` 便于用户在 `/resume` 列表直接定位。
- **期望结果**：3 轮全部成功返回 `SWITCH_1_OK` / `SWITCH_2_OK` / `SWITCH_3_OK`，`agent_model_switch` 正确落库 3 条记录（`medium -> low`、`low -> high`、`high -> medium`），会话重命名成功。
- **实测结果**：通过。SQLite 实测查询结果：
  - `seq=4`: `provider-alq374/cbcn/deepseek-v4.1-flash (medium) -> deepseek-v4.1-flash (low)`
  - `seq=7`: `provider-alq374/cbcn/deepseek-v4.1-flash (low) -> deepseek-v4.1-flash (high)`
  - `seq=10`: `provider-alq374/cbcn/deepseek-v4.1-flash (high) -> deepseek-v4.1-flash (medium)`

---

## 3. 全新 PTY 端到端集成测试验证（V6–V11）

> 测试文件：`tests/lx_message_ux_and_wait_filtering_verify.rs`（全新编写，不重复任何既有单元测试）。
> 全部 6 项均启动真实 `./target/debug/lx` 进程运行于 `portable_pty`，通过 `lx_tui::terminal::Terminal` 捕获终端屏幕单元格内容进行精确端到端校验。
> 执行命令：`CARGO_INCREMENTAL=0 cargo test --test lx_message_ux_and_wait_filtering_verify -- --nocapture --test-threads=1`

### V6 `v1_pty_tree_and_arrow_prefixes_wrap_with_stem_and_indent` — 消息列表树形/箭头前缀悬挂缩进与竖干延续

- **输入内容**：在隔离 DB 写入一条包含以下内容的助手消息，在真实 PTY `46x28` 窄窗口启动 `lx chat --session`：
  - 长分支行 `  ├─> [when valid] Verify that long tree branch lines wrap cleanly...`
  - 长末分支行 `  └─> [when invalid] Verify that the final leaf branch wraps cleanly...`
  - 长箭头行 `  -> Verify that standalone arrow items hang-indent subsequent wrapped lines...`
  - 嵌套树形行 `  │ └─> Nested child branch with long detail text...`
  - 闭合字符框图 `┌──────┐` / `│ keep │` / `└──────┘`
- **验证步骤**：
  1. 在隔离目录与 DB 写入该会话并启动真实 PTY `lx chat --session <id>`（`46x28`）；
  2. 等待屏幕渲染完结尾标记后，逐行提取终端屏幕文本；
  3. 计算首行 `├`、`[when valid]`、`[when invalid]`、`Verify` 等字符所在列号，并与各自紧随的软折续行列号逐格比对。
- **期望结果**：
  - `├─>` 续行在首行 `├` 所在列绘出 `│` 竖干，续行正文起始列与首行 `[when valid]` 严格同列；
  - `└─>` 续行使用纯空白缩进（不补 `│`），续行正文与首行 `[when invalid]` 严格同列；
  - `->` 续行使用纯空白缩进，续行正文与首行 `-> ` 后正文严格同列；
  - `  │ └─>` 续行保留外层 `│` 竖干并对齐正文列；
  - 闭合框图 `┌──────┐` / `│ keep │` / `└──────┘` 原样完整显示，未受悬挂逻辑破坏。
- **实测结果**：通过（`ok`）。

### V7 `v2_pty_jump_to_bottom_stays_visible_at_narrow_widths_when_scrolled_up` — 回到底部按钮窄宽保底与鼠标点击

- **输入内容**：含 36 条长历史消息的会话，分别在中等窄屏（`34x18`）与极窄屏（`16x18`，`bar.width = 16 < 17` 强制触发紧凑降级）下运行真实 PTY `lx chat --session`。
- **验证步骤**：
  1. 在 `34x18` 启动会话并等待尾部哨兵 `TAIL_SENTINEL` 渲染；
  2. 发送多次 SGR 鼠标滚轮上滚事件 `\x1b[<64;...M` 脱离底部；
  3. 断言屏幕上出现 `↓ jump to bottom`，定位按钮所在 `(col, row)` 并发送 SGR 左键点击（press + release），断言列表回到 `TAIL_SENTINEL` 且按钮消失；
  4. 在 `16x18` 重复上述上滚与点击步骤，断言紧凑模式下屏幕仍清晰显示 `↓`（不含被截断的 `jump to bottom`），点击 `↓` 坐标成功回到底部并隐藏按钮。
- **期望结果**：中等宽度与极窄宽度下回到底部按钮均永不隐藏，紧凑 `↓` 与点击命中坐标 100% 一致，点击可恢复跟随底部。
- **实测结果**：通过（`ok`）。

### V8 `v3_pty_plan_card_omits_bottom_explanation_while_keeping_steps` — Plan 卡片隐藏底部 `explanation` 灰字

- **输入内容**：包含 `update_plan` 工具记录的真实会话，其中 `explanation = "HIDDEN_E2E_EXPLANATION_SHOULD_NOT_APPEAR"`，包含 3 条步骤（`completed` / `in_progress` / `pending`）。
- **验证步骤**：
  1. 在隔离 DB 写入该会话并启动真实 PTY `lx chat --session <id>`（`80x24`）；
  2. 等待 `PLAN_CARD_DONE` 与 `1/3 completed` 渲染完成后抓取全屏文本；
  3. 断言标题进度、全部 3 条步骤文本与状态标记 `[x]`/`[>]`/`[ ]` 完整可见，且屏幕任意行均不包含 `HIDDEN_E2E_EXPLANATION_SHOULD_NOT_APPEAR`。
- **期望结果**：Plan 卡片只展示进度标题与步骤列表，底部 `explanation` 文字完全不渲染。
- **实测结果**：通过（`ok`）。

### V9 `v4_pty_merged_switch_cards_show_single_hop_without_xn_count` — 连续模型 / 权限 / 工作目录切换卡片收敛为单跳 `a -> b`

- **输入内容**：在同一会话时间线中连续写入无消息间隔的：
  - 4 条模型切换记录：`Model A -> Model B -> Model C -> Model B -> Model D`；
  - 3 条权限切换记录：`Read Only -> Workspace Write -> Read Only -> Full Access`；
  - 3 条用户工作目录切换记录：`~/ws -> ~/ws/sub1 -> ~/ws -> ~/ws/sub2`。
- **验证步骤**：
  1. 在隔离 DB 写入上述记录并启动真实 PTY `lx chat --session <id>`（`100x34`）；
  2. 抓取真实终端屏幕文本，分别验证三张合并卡片的标题行与跃迁行。
- **期望结果**：
  - 标题均为 `Model switched` / `Permission switched` / `Working directory`，不包含 `x4` / `x3`；
  - 跃迁行分别为 `switched Model A -> Model D`、`switched Read Only -> Full Access`、`switched ~/ws -> ~/ws/sub2`；
  - 屏幕不出现中间累加链节点（`Model B`、`Model C`、`Workspace Write`、`sub1`）。
- **实测结果**：通过（`ok`）。

### V10 `v5_pty_real_session_snapshot_with_wait_agent_and_external_wait_cards` — 真实 `lx exec` 二进制全链路 `wait_agent` 过滤与 PTY 卡片渲染

- **输入内容**：本地 `TcpListener` Mock OpenAI SSE 服务驱动真实 `./target/debug/lx exec` 二进制，按序执行：
  `spawn_agent(round_one_worker)` → `wait_agent()` → `wait_agent()` → `resume_agent(/root/round_one_worker)` → `wait_agent()` → `send_input(/root/round_one_worker, CHILD_TASK_ROUND_2)` → `wait_agent()`。
- **验证步骤**：
  1. 调用 `./target/debug/lx exec "run wait filtering flow"` 跑完整个多步工具轮次；
  2. 调用 `./target/debug/lx session show --last --tools --json` 解析全部 4 次 `wait_agent` 的真实落库 JSON；
  3. 启动真实 PTY `./target/debug/lx chat --session <id>`（`100x38`），验证历史消息列表中被过滤的空 `wait_agent` 卡片渲染为 `■ All`，不重复堆叠已完成旧 agent。
- **期望结果**：
  - `call_wait_1` 返回 `1` 条（第 1 轮报告）；
  - `call_wait_2_empty` 返回 `0` 条（旧已完成被过滤）；
  - `call_wait_3_idle_empty` 返回 `0` 条（仅 `resume_agent` 未 `send_input` 仍被过滤）；
  - `call_wait_4_rewoken` 返回 `1` 条且含 `CHILD_REPORT_ROUND_2`；
  - PTY 屏幕正确呈现 `■ All` 与两次有效等待记录。
- **实测结果**：通过（`ok`）。

### V11 `v6_pty_hybrid_external_wait_cards_render_filtered_empty_and_reused_states` — External ACP Agent (`hybrid_agent(action="wait")`) 过滤空态与重新唤醒卡片渲染

- **输入内容**：包含 3 次 `hybrid_agent(action="wait", targets=[])` 工具结果的真实会话：① 首次等待返回 `ExternalAlpha`（`ALPHA_TURN_1_DONE`）；② 交付后二次等待过滤返回 `agents: []`；③ `send` 重新唤醒使用后三次等待重新返回 `ExternalAlpha`（`ALPHA_TURN_2_REUSED`）。
- **验证步骤**：
  1. 写入隔离 DB 并启动真实 PTY `lx chat --session <id>`（`100x34`）；
  2. 捕获屏幕内容，检查被过滤的二次 `wait` 卡片与 `ExternalAlpha` 出现次数。
- **期望结果**：
  - 被过滤的二次空 `wait` 卡片渲染 `■ All` 占位；
  - `ExternalAlpha` 在屏幕上恰好出现 2 次（第 1 次完成交付 + 第 3 次重新唤醒使用），第 2 次过滤后的卡片绝不重复列出 `ExternalAlpha`；
  - 结合 `event::chat::hybrid::tests::wait::*` 与 `app::update::chat::tests::hybrid::refresh_external_wait_card_excludes_delivered_idle_and_keeps_tracked_or_pending`（均已实测通过），完整覆盖 External Agent 的事件层过滤、交付标记、运行期卡片回填与 PTY 渲染全链路。
- **实测结果**：通过（`ok`，全部 6 项 PTY 集成测试 3.20s 通过）。

### V12 `v7_pty_streaming_model_and_permission_switch_show_in_strip_then_settle` — 流式输出期间四类动作统一有序排队（不挂底）与轮末 FIFO 落位

- **输入内容**：
  - 隔离 AI 配置包含 `Model Alpha`（`variants: low / high`，默认 `low`）；
  - 本地受控流式 Mock OpenAI SSE Server（发送首段 `STREAMING_ALPHA_BODY ` 后暂停保持真实流式态，收到释放信号后再发送 `STREAM_FINISHED_OK` + `[DONE]`）；
  - 真实 `./target/debug/lx chat` 进程（`100x52` PTY）。
- **验证步骤**：
  1. 启动 `lx chat`，发送 `"start streaming\r"`，等待屏幕出现 `STREAMING_ALPHA_BODY` 确认进入真实流式输出；
  2. 流中按 `Ctrl+T`（`\x14`）切换思考等级（`low -> high`），确认单条待生效动作无编号（出现 `Model`，无 `1. Model`）；
  3. 流中依次输入 `/permission` 选 `Read Only`、`/usage\r`、`!echo QUEUED_SHELL_OK\r`，确认升级为 `1. Model`、`2. Permission`、`3. Usage`（`Show after turn`）、`4. Shell`（`!echo QUEUED_SHELL_OK`）；
  4. 检查流中屏幕：历史消息列表中**不存在** `◆ Model switched`、`◆ Permission switched`、`◆ Usage` 与 shell 命令挂底卡片；
  5. 流中再发送 `"extra steer note\r"` 触发 `Steering`，确认 4 行带序号动作 + 1 行 `Steering` 共 5 行独立共存；按单次 `Esc`（`\x1b`）确认先撤回 `Steering` 回到输入框，而 `1. Model`–`4. Shell` 全部保留；
  6. 释放 Mock SSE 流让本轮完成（`STREAM_FINISHED_OK`），检查最终屏幕。
- **期望结果**：
  - 流式期间：单条无序号、多条自动带 `1.`–`4.` 序号，与 `Steering` 分开排队，消息区零挂底卡片；
  - 轮末结束：`◆ Model switched`（`switched Model Alpha (low) -> Model Alpha (high)`）、`◆ Permission switched`（`switched Workspace Write -> Read Only`）、`◆ Usage` 与 `$ echo QUEUED_SHELL_OK`（输出 `QUEUED_SHELL_OK`）按 FIFO 全部正式落地，`steer_strip` 待生效行清空无残留。
- **实测结果**：通过（`ok`）。

### V13 `v8_pty_streaming_ordered_queue_esc_lifo_recall_and_shell_fifo` — 流式待生效队列连续 `Esc` LIFO 依次撤销与 `!cmd` 回显输入框

- **输入内容**：受控流式 Mock OpenAI SSE Server（首段 `STREAMING_LIFO_BODY `，尾段 `LIFO_FINISHED_OK`）+ 真实 `./target/debug/lx chat`（`100x36` PTY）。
- **验证步骤**：
  1. 进入流式输出后，依次入队 `Ctrl+T`（`Model`）→ `/usage\r`（`Usage`）→ `!echo RECALL_ME\r`（`Shell`），确认显示 `1. Model`、`2. Usage`、`3. Shell`；
  2. 第 1 次按 `Esc`：断言 `3. Shell` 被撤销且 `! echo RECALL_ME` 以 Shell mode 回显到输入框，队列保留 `1. Model` 与 `2. Usage`；
  3. 按 `Ctrl+C` 清空输入框后，第 2 次按 `Esc`：断言 `2. Usage` 被撤销，剩余单条 `Model` 自动退回无序号显示（无 `1. Model`）；
  4. 第 3 次按 `Esc`：断言最后一条 `Model` 被撤销，待生效队列彻底清空；
  5. 释放 Mock SSE 流等待 `LIFO_FINISHED_OK` 结束，检查历史消息列表。
- **期望结果**：连续 `Esc` 严格按 LIFO 顺序逐项撤销（撤 `Shell` 自动回显命令到输入框），全部撤销后轮末绝不产生任何 `◆ Model switched`、`◆ Usage` 或 `RECALL_ME` 卡片。
- **实测结果**：通过（`ok`，全套 8 项 PTY 集成测试 8.49s 全部通过）。

---

## 4. 用户验收指引

你可以在当前 worktree 目录直接启动 TUI 打开本次 CLI 使用默认 DeepSeek 模型创建的真实会话进行目视验收：

```bash
cd /Users/yonah/projects/agent/lx-tui/.worktrees/lx-message-ux-and-wait-filtering
./target/debug/lx chat --session sess-18ee96d1d39018f0-0
```

验收重点：
1. 查看第 1 轮回复中的 `Plan` 卡片：只显示 `1/3 completed` 和 3 条步骤，底部 `VERIFY_HIDDEN_PLAN_EXPLANATION_TOKEN` 已隐藏；
2. 调整终端窗口宽度（如拉窄到 35 列或更窄），查看第 1 轮回复中的 `├─>` / `└─>` / `->` 长行：`├─>` 折行续行自动延续 `│` 竖干并对齐正文，`└─>` 与 `->` 续行空白对齐正文；
3. 在窄终端下向上滚动消息列表：输入框上方右侧回到底部按钮在窄宽度下自动降级为 `↓` 且永不隐藏，点击可回到最底部；
4. 查看第 2 轮的 4 次 `wait_agent` 卡片与第 5 轮的显式 `wait_agent` 卡片：已完成旧 agent 在无参 `wait_agent` 中不再重复列出，仅 `resume` 未发消息不显示，`send_input` 重新使用后恢复显示，显式点名 `/root/wave_two` 仍可显示；
5. 在会话内测试**在 Agent 流式回复过程中**依次触发 `/model`（或 `Ctrl+T`）、`/permission`、`/usage`、`!cmd` 与 `steer`：确认输出期间在输入框上方 `steer_strip` 独立显示带序号的待生效队列（与 `Steering` 分开排队），连续按 `Esc` 先撤回 `Steering` 再按 LIFO 依次撤销排队项（撤 `!cmd` 会回显到输入框），未撤销项在本轮结束后按 FIFO 顺序正式落位，消息区全程零挂底干扰。

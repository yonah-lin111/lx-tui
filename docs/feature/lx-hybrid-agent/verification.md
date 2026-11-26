# lx Hybrid Agent — 验收验证报告 (`verification.md`)

- **分支 / Worktree**：`feat/lx-hybrid-agent`（`.worktrees/lx-hybrid-agent`）
- **关联文档**：[`design.md`](design.md) / [`task.md`](task.md)
- **验收日期**：2026-11-25

---

## 1. 门禁与测试结果汇总

| 校验项 | 执行命令 | 结果 |
| :--- | :--- | :--- |
| **代码格式化** | `cargo fmt --check` | **通过（0 差异）** |
| **Clippy 静态检查** | `cargo clippy --all-targets -- -D warnings` | **通过（0 warnings / 0 errors）** |
| **全量库单元测试** | `cargo test --lib` | **6,998 passed, 0 failed, 7 ignored** |
| **全量集成测试** | `env -u LX_TUI_PANE cargo test --tests` | **全部通过（0 failed）**（注：宿主环境设置了 `LX_TUI_PANE`，取消该变量后 `prompt_copy` 与 `prompt_panel_interaction` 均 100% 通过） |
| **真实 `opencode acp` 冒烟测试** | `cargo test --lib real_opencode_acp_smoke -- --ignored --nocapture` | **1 passed, 0 failed（2.81s）**，验证本机 `opencode v2.2.7` 的 `initialize` → `session/new` → `session/close` → `shutdown()` 完整闭环与零残留进程 |
| **进程组防孤儿单测** | `cargo test --lib platform::process_group::` | **3 passed, 0 failed** |
| **Hybrid 领域/ACP/DB/事件单测** | `cargo test --lib chat::hybrid` + `event::chat::hybrid` | **27 passed, 0 failed** |
| **Hybrid UI 与状态单测** | `app::update::chat::tests::hybrid` + `ui::main_content::lx::tests::hybrid_mention` + `history::tool::hybrid::tests` + `task::tests::external_list` | **全部通过（0 failed）** |

---

## 2. 规范红线核查

- **文件行数核查（148 个受影响 `.rs` 文件全量扫描）**：
  - 生产文件超 1000 行：`0` 个（全部满足 ≤ 1000 行，其中临界文件 `src/ui/text.rs` 999 行、`src/app/update/chat/mod.rs` 998 行、`src/ui/main_content/lx/task.rs` 990 行）；
  - 测试文件超 1500 行：`0` 个（全部满足 ≤ 1500 行）。
- **错误处理与日志**：新增生产代码零 `unwrap()` / `expect()`，零 `println!` / `eprintln!`，ACP stderr 统一走 `tracing::debug!`。
- **文案语言**：所有模型可见提示词、工具 Schema 与错误码均为英文；TUI 用户可见文案全部收口至 `src/ui/text/hybrid.rs` 且为纯英文。
- **OS 专属代码**：进程组隔离与强杀全部收口至 `src/platform/process_group.rs` 并由 `#[cfg(unix)]` 门控。
- **Native 零回归**：`ToolSurface::Main` 仍精确保持 18 个工具，`PROMPT_VERSION` 未变更，`Native` 模式 `@` 面板保持 5 Tab、`TaskPage` 保持 3 Tab。

---

## 3. 待用户人工确认项

- 请在终端进入 `.worktrees/lx-hybrid-agent` 或合并后运行 `cargo run` 验证以下 TUI 交互与视觉呈现：
  1. `lx` 首页切至 `Hybrid` 入口发送消息；
  2. 在 `Hybrid` 输入框输入 `@` 切换至第 6 个 `External` Tab，选择 `opencode` 插入 `@[refer-external](opencode) ` 并验证整块退格删除；
  3. 触发 `hybrid_agent` 调用后观察主聊天区工具卡片呼吸方块、实时摘要与折叠/展开压暗 markdown 汇报；
  4. 打开后台任务页切至 `External` Tab 查看实时执行流并按 `^d` 停止，以及 `WorkspaceWrite` 模式下外部权限弹出底部审批条的交互；
  5. 确认是否将分支 `feat/lx-hybrid-agent` 合并回 `dev`（并在合并后清理 worktree 及对应隔离库 `~/.lx-t-dev/db/worktrees/`）。

---

## 4. 验收增补（External 对齐 + 运行时模型切换）

### 4.1 External 详情对齐与 follow-bottom
- 固定元信息头已删除，详情第一行直接是首条 transcript item；空态按 error / report / `Waiting for output...` 顺序回退。
- 助手正文补齐 `●/○` 与 `STEP_GUTTER=2` 缩进；思考/工具输出树体统一 5 列 `  └─ `；下半实例列表改为固定列并右对齐 age。
- `external_follow` 默认 true：流式输出自动贴底，上翻退出、触底恢复，切换实例回到最新。
- 新增/更新测试：
  - `ui::main_content::lx::task::tests::external_list` 12 项，覆盖无 header、正文列、树体前缀、follow、固定列、搜索行、工具点击面；
  - `app::update::chat::tests::hybrid` 10 项，覆盖模型选择器打开/过滤/Enter effect/非活跃拒绝。

### 4.2 ACP 模型切换（工具 + UI）
- ACP `configOptions` / `config_option_update` 解析、`session/set_config_option` 调用与 `set_model` 工具动作已落地；未知模型在发 ACP 前以 `ERR_UNKNOWN_MODEL` 拒绝。
- （已被第 5 节取代）后台面板模型选择器已移除；模型切换入口迁移到 `@ External` 二级 command panel，活跃实例实时切换、目录条目写入 `provider:model` 引用。
- 真实 `opencode v2.2.7` 探针：
  - `session/new` 返回 `model` select（当前 `opencode-go/hungerg-free`）；
  - `session/set_config_option` 切换到 `9router/cbcn/deepseek-v4.1-flash` 后，响应 `configOptions.currentValue` 同步更新：`MODEL_SWITCH_OK`。

### 4.3 全量门禁
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过
- `cargo test --lib`：**7,010 passed, 0 failed, 7 ignored**
- `env -u LX_TUI_PANE cargo test --tests`：全部非忽略集成测试通过（0 failed）
- 变更 `.rs` 文件行数：生产文件超 1000 行 **0** 个；测试文件超 1500 行 **0** 个。


---

## 5. 验收复核（T7：@ 模型面板、列表/composer、详情与卡片对齐）

### 5.1 @ External 二级模型面板
- 后台 `TaskTab::External` 的 `m` 模型选择器已移除，入口统一到 `@ External`。
- 存活实例：`Enter` 打开二级 command panel（标题 `Model`，无 Tab，底部 `↑↓ select · ↵ open · esc close`），查询词过滤、圆点标记当前模型、Enter 应用并实时切换。
- 目录条目：使用本会话内同 provider 运行实例上报的模型缓存，确认后插入 `@[refer-external](provider:model)`；未上报模型时回退普通引用。
- `<external_agent_reference>` 已支持 `provider:model`，并注入 `model` 与 `spawn` 参数指引。

### 5.2 External 列表 / composer / 详情
- 列表对齐 Agents：搜索行、`all · active · done` 胶囊、`Tab` 切筛选、`Esc` 清搜索；列固定为状态、身份、状态文字、时长、标题。
- `⇧↵` 进入 composer，`↵` 产生 `Effect::SendExternalAgentPrompt`，`^d` 停止；外部追问走 ACP `session/prompt`。
- 详情流改为 transcript → `LxChat` 合成后走公共历史渲染：正文 `●/○` + `STEP_GUTTER`、思考/工具 5 列树体、工具卡点击折叠/展开、默认跟随底部。
- 空 transcript 仍按 error / report / `Waiting for output...` 回退。

### 5.3 主 agent 卡片对齐
- `hybrid_agent` 卡片新增 `agent_id [provider] · model · status` 身份行；点击打开 External 列表并定位实例。
- `wait`/`list` 的每个 agent 行也注册 `ExternalAgentLink`；链接先于整卡折叠面登记。

### 5.4 验证结果
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过
- `cargo test --lib`：**7,015 passed, 0 failed, 7 ignored**
- `env -u LX_TUI_PANE cargo test --tests`：全部非忽略集成测试通过（0 failed）
- 新增/更新单测：
  - `app::update::chat::tests::hybrid`：@ 活跃实例模型切换并插入引用、目录模型写入引用、External 列表快捷键、composer 提交、工具卡折叠；
  - `ui::main_content::lx::task::tests::external_list`：列表固定列/状态、搜索行、详情工具点击面、follow-bottom；
  - `ui::main_content::lx::tests::hybrid_mention`：二级模型面板渲染/过滤；
  - `ui::main_content::lx::history::tool::hybrid::tests`：身份行与 agent link；
  - `event::chat::hybrid::tests`：`provider:model` 引用解析。
- 变更 `.rs` 行数：生产文件 > 1000 **0** 个；测试文件 > 1500 **0** 个。

---

## 6. 验收复核（T7.4：主卡片对齐 subagent、移除 External 输入、详情摘要折叠）

### 6.1 修改摘要
- 主 agent `hybrid_agent` 卡片对齐 `subagent.rs`：`spawn` 显示 `■ Spawn external · <status>`（绿实心）+ `provider · title [· model]`；`wait` 显示 `■ Wait external · <wait_condition>`（不呼吸）+ 静态绿/黄/红方块 `■ provider · title`；移除长 `ext-...` ID 与实时内部活动（`Thinking...`），汇报折叠到展开态（`Report:` + 压暗 markdown）。
- 移除 External 后台 `⇧↵` / 双击进入编辑态、`external_composer` 与 `Effect::SendExternalAgentPrompt`，同步底部提示行为 `[↑↓ select]  [tab filter]  [^d stop]  [←→ tabs]  [esc close]`。
- External 详情启用主历史单行摘要折叠：`Thought` 记录 `started_at_ms`/`ended_at_ms`（旧库 JSON 兼容），外部工具按 ACP `kind`/标题归类为 `read`/`search`/`exec_command`/`web_search`/`edit`/`write`，`edit`/`write` 保持摘要外，其余与思考合并折叠为 `» Thought for 1.1s, ran 3 shell commands`（点击可展开/收起）。

### 6.2 验证结果
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过（0 errors）
- 受影响单测全绿：`hybrid`（69 passed）、`external_list`（15 passed）、`tool_summary`（39 passed）、`ui::text`（62 passed）、`task_page`（66 passed）
- 变更 `.rs` 行数：生产文件 > 1000 **0** 个；测试文件 > 1500 **0** 个。

---

## 7. 验收复核（T7.5：首页 Tab 切模式、/resume 模式区分与自动切换、External 列表对齐）

### 7.1 修改摘要
- **lx 首页 `Tab` 循环切换 4 模式**：`LxEntry::next` + `Lx::is_home`，在 lx 首页且无浮层/非 `!` Shell 态下按 `Tab` 依次循环 `Native → Hybrid → Automation → AiWeb → Native`，进入对话后不再切换。
- **`/resume` 区分 Native/Hybrid 并自动切换模式（DB v40）**：
  - `SCHEMA_VERSION` 升至 `40`，`migrate_v40_session_entry_mode` 以无损 `ALTER TABLE` 新增 `agent_session.entry_mode` 列并把已有 `agent_external_run` 的旧会话回填为 `hybrid`；
  - `BeginChatTurn` / `begin_user_shell` / `fork_chat_session` 持久化并继承 `entry_mode`；
  - `/resume` 右端标签显示 `[Native] [5m ago]` / `[Hybrid] [5m ago]`（支持按 `native`/`hybrid` 过滤，远端 AI Web / Automation 会话保持原样）；
  - 打开对应会话时自动切至 `LxEntry::Hybrid` 或 `LxEntry::Native`，切入 Hybrid 立即加载外部实例、切离旧 Hybrid 时清理旧外部实例。
- **External 后台列表视觉对齐 `Agents`**：移除行灰底背景，改用 `❯`（accent）+ 选中 `style::text()` / 未选中 `style::muted()`；状态方块改用 `StepMark::Done/Running/Failed/Interrupted/Cancelled`（空闲与完成为绿方块）；搜索框占位统一为 `search external…`。

### 7.2 验证结果
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过（0 errors）
- 受影响单测全绿：`hybrid`（71 passed）、`external_list`（15 passed）、`slash_panels`（74 passed）、`resume_tests`（12 passed）、`db::migration`（23 passed）、`fork_tests`（5 passed）、`ui::text`（62 passed）
- 变更 `.rs` 行数：生产文件 > 1000 **0** 个；测试文件 > 1500 **0** 个。

---

## 8. 验收复核（Phase 8：外部 Agent ACP Elicitation Form+URL 与原生权限审批增强）

### 8.1 修改摘要
- **ACP 协议层（T8.1）**：
  - `src/chat/hybrid/acp/protocol.rs`：`initialize_params()` 声明 `clientCapabilities.elicitation: { form: {}, url: {} }`；`parse_permission_request` 兼容 ACP v1 `toolCall`（含 `diff` 提取）与 v2 `title`/`description`/`subject`。
  - `src/chat/hybrid/acp/elicitation.rs` + `client/io.rs`：实现 `elicitation/create`（`form` 与 `url`）双向编解码与 `elicitation/complete` 通知分发；`form` 支持单选/多选/布尔/自由文本/数值及 OpenCode `<key>_custom` 字段合并与回写；`url` 严格限制 `http://`/`https://` 并提取 `host`，非法 scheme 或未知 mode 返回 `-32602`；`shutdown` 时挂起请求自动回 `cancel`。
- **状态层与队列模型（T8.2）**：
  - `AskState.source` + `Lx.ask_queue`（`src/app/state/lx/ask/queue.rs`）支持主 Agent 与多外部 Agent 提问 FIFO 排队及 0 选项自由文本自动进入编辑态；
  - `ApprovalState` 扩展支持 `ExternalApprovalKind::Permission`（原样保留 ACP `optionId`/`name`/`kind` + `Allow all for session` 快捷项）与 `ExternalApprovalKind::Url`（`Open in browser` / `Decline` / `Cancel`）；
  - `ExternalAgentRunView.waiting_interaction` 标记等待审批/提问状态；新增 `Effect::AnswerExternalApproval`、`Effect::AnswerExternalUrl`、`Effect::CancelExternalAsk`。
- **事件层与 `wait` 超时冻结（T8.3）**：
  - `src/event/chat/hybrid/elicitation.rs` + `permission.rs`：保留三档沙箱总闸门；弹窗使用 `provider · title` 来源并按原生 `optionId` 回传（`allow_always` 记入 `session_allowed_kinds`；`AllowAllForSession` 仅放行权限项，保留队列中的 `Url` 确认项）；`Accept` 外链触发 `Effect::OpenBrowser` 并回传 `accept`；外部提问按 `Esc` 仅取消该外部 elicitation，不打断主 Agent 轮次；
  - `wait.rs` 订阅 `interaction_paused` 通道，在任一被等待实例等待用户审批或作答期间暂停消耗 `timeout_ms`；停实例/切会话/关窗格同步取消所有挂起审批与 elicitation。
- **UI 与 `TaskTab::External` 就地弹出（T8.4）**：
  - `ask` 面板绘制来源头（`provider · title`）与排队计数（`1/N`），0 选项题直接渲染内联输入框；
  - `approval` 面板在主对话页与 `TaskTab::External` 页底部均可就地弹出（保留上方 External 详情流上下文与滚轮浏览），`Url` 模式显式高亮 `Host` + 完整 `URL` + `Message`；停留在 `Processes` / `Agents` / `Btw` 页时不抢焦点，仅弹出窗格内英文 toast；External 列表等待态显示黄色 `waiting`。

### 8.2 验证结果
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过（0 errors）
- 受影响单测全绿：`chat::hybrid::acp`（14 passed）、`event::chat::hybrid`（16 passed）、`app::state::lx::ask`（21 passed）、`app::update::chat::tests::approval`（24 passed）、`app::update::chat::tests::ask`（44 passed）、`external_popup`（8 passed）、`external_list`（16 passed）
- 真实 `opencode acp` 冒烟：`real_opencode_acp_smoke`（1 passed, 3.14s，验证声明 `elicitation: { form, url }` 后与本机 `opencode` 正常握手与回收）
- 变更 `.rs` 行数：生产文件 > 1000 **0** 个；测试文件 > 1500 **0** 个；Phase 8 生产代码零 `unwrap()`/`expect()`。

---

## 9. 代码评审与 P0–P3 修复验收（T8.6）

> 评审清单详见 [`review.md`](review.md)（共 21 项：P0×1、P1×8、P2×8、P3×4，已全部修复并补充回归单测）。

### 9.1 修复要点
- **P0-1**：外部权限与 URL 确认卡片屏蔽原生单字母快捷键 `y`/`r`/`a`，收紧 `A` 与 `commit_allow_all` 过滤，杜绝 URL 卡片按 `y` 静默吞掉弹窗并永久挂起外部 Agent。
- **P1-1 ~ P1-8**：修复 `TaskTab::External` 就地弹窗粘贴/剪贴板/翻页/`Esc` 优先级、URL 校验拒绝 `@` userinfo + 校验 IPv6/`u16` 端口、JSON Schema 可空 `type` 数组与 `required` 可选字段/空 `properties` 透传、`interrupt` 在途请求拦截、`TaskPage::is_at_bottom` 过滤下标、External 代码块 `[❐]` 复制命中、极矮 `ask` 布局保底与 `CommandItem::Inline` 窄窗格名称保底。
- **P2-1 ~ P2-8 & P3-1 ~ P3-4**：修复 0 选项自由文本交互、`ask_queue` resize 同步、首页 `Tab` 守卫、会话生命周期 `ask_queue` 清理与 `LoadExternalAgents` 去重、双弹窗光标屏蔽、长来源头 `1/N` 宽度预留、审批上下文净化与尾部渐进裁剪、重名选项去重、窗格隔离取消、`elicitation/complete` 残余清理、External `approval` 滚轮屏蔽、`wait_any_pause_change` 发送端丢弃重算、英文文案抽离，以及 `design.md`/`task.md` 全量文档同步。

### 9.2 验证结果
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过（0 errors）
- `git diff --check`：通过
- 针对性单测全绿（15 套件 282 passed）：`chat::hybrid::acp`（15）、`event::chat::hybrid`（20）、`app::state::lx::ask`（23）、`app::update::chat::tests::approval`（26）、`app::update::chat::tests::ask`（47）、`app::update::chat::tests::hybrid`（16）、`app::update::chat::tests::session`（8）、`app::update::selection`（14）、`event::tests::focus_and_paste`（27）、`external_popup`（13）、`external_list`（16）、`ui::main_content::lx::history_hit`（12）、`ui::widgets::command_panel`（32）、`resume_tests`（12）、`real_opencode_acp_smoke`（1, 3.28s）
- 规范核查：102 个变更 `.rs` 文件中生产文件 > 1000 行 **0** 个（最高 998 行），测试文件 > 1500 行 **0** 个。

---

## 10. 合并至 `dev` 复验记录

- **合并提交**：`332bbb24`（`--no-ff` 合并 `feat/lx-hybrid-agent` 至 `dev`，无冲突；`dev` 原 HEAD `d4be40c8` 已是特性分支的祖先）。
- **数据库**：`SCHEMA_VERSION` 由 `38` 推进至 `40`（v39 `agent_external_run` + v40 `agent_session.entry_mode`），`dev` 侧无并行迁移占用版本号；迁移前已备份主开发库为 `~/.lx-t-dev/db/lx.db.v38.bak-*`。
- **清理**：临时工作区 `.worktrees/lx-hybrid-agent`、分支 `feat/lx-hybrid-agent` 及其隔离开发库 `~/.lx-t-dev/db/worktrees/lx-hybrid-agent-5bfdfbf2/` 已删除；`git worktree list` 仅剩主 checkout。
- **文档同步**：`design.md` / `task.md` 状态、`review.md` 修复状态与本节合并记录一并提交。

| 验证命令（主工作区 `dev`） | 结果 |
| --- | --- |
| `cargo fmt --check` | 通过（0 差异） |
| `cargo clippy --all-targets -- -D warnings` | 通过（0 errors） |
| `cargo test --lib` | **7083 passed, 7 ignored, 0 failed** |
| `cargo test --tests` | **7154 passed, 12 ignored, 0 failed**（20 suites） |
| `cargo test --lib real_opencode_acp_smoke -- --ignored` | **1 passed**（真实 `opencode acp` 握手、`elicitation: { form, url }` 声明与回收） |

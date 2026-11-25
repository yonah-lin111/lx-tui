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

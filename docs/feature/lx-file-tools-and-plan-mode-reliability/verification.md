# `lx` 文件读写工具可靠性与 Plan 模式能力/配置升级 — 验证报告 (`verification.md`)

- **执行日期**：2026-12-22
- **工作区 / 分支**：`.worktrees/lx-file-tools-and-plan-mode-reliability`（分支 `feat/lx-file-tools-and-plan-mode-reliability`，基于 `dev` `9b0d77bc`）
- **关联文档**：[design.md](design.md) · [task.md](task.md)
- **构建产物**：`./target/debug/lx`（`cargo build --bin lx` 通过）
- **默认模型**：`opencode-go / deepseek-v4.1-flash#high`
- **工作区隔离数据库**：`~/.lx-t-dev/db/worktrees/lx-file-tools-and-plan-mode-reliability-7c01bf89/lx.db`
- **CLI 实测保留会话（供用户直接验收）**：
  - Session ID：`sess-18f38838f33c47c0-0`
  - 标题：`Verify lx-file-tools-and-plan-mode-reliability`
  - 复核命令：在当前 worktree 根目录执行 `./target/debug/lx session show sess-18f38838f33c47c0-0 --tools` 或 `./target/debug/lx chat --session sess-18f38838f33c47c0-0`
- **验证分层（与阶段一～五既有模块单元测试零重复）**：
  1. **静态与规范校验（`V0-1` ~ `V0-4`）**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo build --bin lx`、生产代码 `unwrap`/`expect` 与数据库 `SCHEMA_VERSION` 不变量核查。
  2. **真实 CLI + 默认模型多轮会话实测（`V1` ~ `V4`）**：在新建工作区直接调用 `./target/debug/lx`，基于隔离库创建并保留持久化会话 `sess-18f38838f33c47c0-0`，实测 `read` 软越界/零偏移/`not_found` 建议、`edit(edits=[...])` 原子批量与双诊断、`inspect_command` 扩展只读程序。
  3. **全新独立端到端集成测试（`V5` ~ `V12`）**：新建 `tests/lx_file_tools_and_plan_mode_reliability_verify.rs`（经公开 crate 边界驱动真实文件 IO、SQLite `Database::prepare_mutations`、真实 `git` 仓库 `inspect_command`、Plan 模式声明面过滤、`PROMPT_VERSION=lx-27` 契约与真实 `SettingsService` HTTP 服务），另附 `tests/web_assets` 浏览器脚本语法与 DOM 契约复测。

---

## 总结论

| 类别 | 覆盖范围 | 验证项 | 结果 |
|---|---|---:|---|
| 静态与规范检查 | `fmt`、`clippy --all-targets -D warnings`、`build --bin lx`、零 `unwrap`/`expect`、零 schema 变更 | `V0-1` ~ `V0-4` | **4 / 4 通过** |
| 工作区真实 CLI 会话实测 | 隔离库与默认模型核验、`read` 容错与近邻建议、`edit(edits=[...])` 原子批量与双诊断、`inspect_command` 扩展只读命令 | `V1` ~ `V4` | **4 / 4 通过** |
| 全新端到端集成测试（`tests/lx_file_tools_and_plan_mode_reliability_verify.rs`） | `stale read` CAS 修复与外部变更分级策略、批量 `edits[]`/`gpt-6` 路由/4 级缩进/`apply_patch` 末尾空行重试、`read` 软越界/大文件流式/目录软链、`PlanModeConfig` 与 MCP 优先级/条件 `index_repository`、`inspect_command` 真机与拦截、Plan 声明面联动、`lx-27` 提示词与动态上下文、真实 HTTP `/api/plan-mode` 与 Web 资产 | `V5` ~ `V12` | **8 / 8 通过** |
| 浏览器资产契约回归（`tests/web_assets`） | `node --check` 逐文件与拼接解析、`/settings_plan.js` 顺序与静态 DOM id、i18n 字典 | 20 项 | **20 / 20 通过** |

---

## 1. 静态与规范检查（`V0`）

### `V0-1` 代码格式校验
- **输入内容**：本分支全部新增与修改的 Rust 源码及新建集成测试 `tests/lx_file_tools_and_plan_mode_reliability_verify.rs`。
- **验证步骤**：
  1. 在工作区根目录执行 `cargo fmt --check`。
- **期望结果**：退出码 `0`，无未格式化差异。
- **实测结果**：**通过**（退出码 `0`，0 diff）。

### `V0-2` 全目标 Clippy 静态检查
- **输入内容**：工作区全部 lib / bin / unit test / integration test 目标（含 `lx_file_tools_and_plan_mode_reliability_verify`）。
- **验证步骤**：
  1. 执行 `rtk cargo clippy --all-targets -- -D warnings`。
- **期望结果**：`0 errors`，代码级 `0 warnings`。
- **实测结果**：**通过**（`0 errors`；仅 Cargo 清单既有的 `src/main.rs` 多 bin 目标提示，零代码告警）。

### `V0-3` 生产二进制构建
- **输入内容**：当前工作区最新提交代码。
- **验证步骤**：
  1. 执行 `rtk cargo build --bin lx`。
- **期望结果**：退出码 `0`，生成 `./target/debug/lx` 供后续 CLI 实测使用。
- **实测结果**：**通过**（`0 errors`）。

### `V0-4` 生产代码安全与数据库 Schema 不变量
- **输入内容**：相对 `dev` 新增或修改的全部生产 `.rs` 文件与 `src/db/mod.rs`。
- **验证步骤**：
  1. 执行 `git diff dev -- 'src/*.rs' 'src/**/*.rs' ':!*tests*' | grep -E '^\+.*\.(unwrap|expect)\('`；
  2. 执行 `git diff dev -- src/db/mod.rs`。
- **期望结果**：生产代码新增 `0` 处 `unwrap()` / `expect()`；`SCHEMA_VERSION` 零变更。
- **实测结果**：**通过**（返回 `ZERO_UNWRAP_EXPECT`，`src/db/mod.rs` 零差异）。

---

## 2. 真实 CLI + 默认模型多轮会话实测（`V1` ~ `V4`）

> 全部命令在 `.worktrees/lx-file-tools-and-plan-mode-reliability` 中直接调用 `./target/debug/lx` 执行，落库至本工作区隔离库并保留会话 `sess-18f38838f33c47c0-0`（标题 `Verify lx-file-tools-and-plan-mode-reliability`）。

### `V1` 工作区隔离库与默认模型确认
- **输入内容**：无对话输入，读取当前工作区状态与模型列表。
- **验证步骤**：
  1. `./target/debug/lx workspace status --json`
  2. `./target/debug/lx model list --json`
- **期望结果**：
  - `git.branch == "feat/lx-file-tools-and-plan-mode-reliability"`，`git.is_linked == true`，`trusted == true`；
  - `database` 指向隔离库 `~/.lx-t-dev/db/worktrees/lx-file-tools-and-plan-mode-reliability-7c01bf89/lx.db`；
  - 返回可用默认模型。
- **实测结果**：**通过**（隔离库路径与分支均精确匹配，默认模型为 `opencode-go / deepseek-v4.1-flash#high`）。

### `V2` 真实会话 Turn 0：`read` 零偏移归一、软越界恢复与 `not_found` 近邻建议
- **输入内容**：
  - Prompt：`"请严格按顺序只执行以下 3 次 read 工具调用（不要修改任何文件，不要重试失败的 read）：1) read path=\"Cargo.toml\" offset=0 limit=5；2) read path=\"Cargo.toml\" offset=99999 limit=10；3) read path=\"src/config/plan_mode/mod.rs\"。完成后简短汇报 3 次工具返回的关键内容即可。"`
- **验证步骤**：
  1. `./target/debug/lx exec --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Prompt>" </dev/null`
  2. `./target/debug/lx session rename sess-18f38838f33c47c0-0 "Verify lx-file-tools-and-plan-mode-reliability"`
  3. `./target/debug/lx session show sess-18f38838f33c47c0-0 --tools --json` 核查落库结果。
- **期望结果**：
  - 第 1 次调用 `offset=0` 归一化返回 1-based 第 `1`–`5` 行，状态 `completed`；
  - 第 2 次调用 `offset=99999` 不再报工具错误，状态为 `completed` 且返回 `total_lines: 101` 与有效 `file_version`；
  - 第 3 次调用 `src/config/plan_mode/mod.rs` 报 `not_found` 并在消息中给出 `Did you mean: .../src/config/plan_mode.rs, tests.rs?`。
- **实测结果**：**通过**。落库记录核验：`call_9b41fe3055994effaf5cb386`（`start_line=1, end_line=5, completed`）、`call_17c4943dd6124d0aa6eb28f2`（`total_lines=101, file_version="lxv1-055d1407c3689fd0e6202e1e1da9a956", completed`）、`call_2c5e8ef9cfea4a04a1642bad`（`code="not_found"`, `Did you mean: .../src/config/plan_mode.rs, tests.rs?`）。

### `V3` 真实会话 Turn 1：`edit(edits=[...])` 原子批量、部分空项跳过与行号前缀/已生效双诊断
- **输入内容**：
  - Prompt：在临时文件 `/private/var/folders/8p/m6b108k50m7d4xgb37c5dxnh0000gn/T/opencode/lx_verify_batch.rs` 上依次执行：1) `write` 写入含 `// keep`、`alpha`、`beta` 的 Rust 文件；2) 单次 `edit(edits=[...])` 同时更新 `alpha`/`beta` 并附带 `// keep -> // keep` 空项；3) 故意传入 `"1: fn alpha() -> i32 { 10 }"` 触发诊断且不重试；4) `exec_command` 执行 `rm -f` 清理。
- **验证步骤**：
  1. `./target/debug/lx exec resume sess-18f38838f33c47c0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Prompt>" </dev/null`
  2. 核查事件流与助手汇报。
- **期望结果**：
  - 第 2 步单次 `edit` 原子完成两处替换，并输出 `skipped no-op edit item(s): #3`；
  - 第 3 步失败并同时返回行号前缀污染提示与 `new_string` 已存在提示；
  - 第 4 步退出码 `0`，临时文件被清理。
- **实测结果**：**通过**（全部 4 步按序命中预期行为，临时文件已删除）。

### `V4` 真实会话 Turn 2：扩展 `inspect_command`（`git rev-parse` 与 `ls`）实机执行
- **输入内容**：
  - Prompt：要求做只读设计调研（不修改代码），依次调用 `inspect_command` 执行 `git rev-parse --abbrev-ref HEAD` 与 `ls src/config`。
- **验证步骤**：
  1. `./target/debug/lx exec resume sess-18f38838f33c47c0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Prompt>" </dev/null`
  2. 核查事件流中两条 `inspect_command` 结果。
- **期望结果**：
  - `inspect_command(program="git", args=["rev-parse", "--abbrev-ref", "HEAD"])` 成功返回当前分支 `feat/lx-file-tools-and-plan-mode-reliability`（`exit 0`）；
  - `inspect_command(program="ls", args=["src/config"])` 成功列出 `plan_mode.rs` 等文件（`exit 0`）。
  - 注：无头 `lx exec` 模式按设计不暴露交互式 UI 工具（`ask`/`enter_plan`/`request_build`），交互式 `WorkMode::Plan` 首步 `enter_plan` 契约与动态过滤由 `V10`/`V11` 专项验证。
- **实测结果**：**通过**（两次 `inspect_command` 均 `exit 0` 完成并准确回报分支与目录内容）。

---

## 3. 全新独立端到端集成测试（`V5` ~ `V12`）

- 测试文件：`tests/lx_file_tools_and_plan_mode_reliability_verify.rs`
- 执行命令：`rtk cargo test --test lx_file_tools_and_plan_mode_reliability_verify`

### `V5` `stale read` CAS 脑裂修复与外部修改分级策略（真实 SQLite `prepare_mutations`）
- **输入内容**：临时工作区预置 `unread_target.rs`、`known_target.rs`（登记 `seed_known_path`）、`tracked_target.rs`（含 `header`/`middle`/`footer` 三段），接入真实 `Database::open` + `prepare_mutations` 的 `DbCasRecorder` 与共享 `ReadRegistry`。
- **验证步骤**：
  1. 对未读 `unread_target.rs` 直接执行 `edit`；
  2. 对 `is_known` 的 `known_target.rs` 直接执行 `write`；
  3. 先 `read` `tracked_target.rs`，再外部覆写其 `footer` 行；
  4. 依次尝试 `write` 整文件覆写、`apply_patch` `Delete`、`edit` 修改冲突区 `footer`、`edit` 修改未冲突区 `header`。
- **期望结果**：
  - 步骤 1、2 经真实 DB CAS 校验成功落盘（彻底消除 `stale read` 脑裂）；
  - 步骤 4 中 `write`、`apply_patch Delete` 与冲突区 `edit` 均返回 `ToolErrorCode::StaleRead`；
  - 未冲突区 `edit` 成功落盘，`changes[0].external_change_warning == true`，模型可见输出包含外部变更告警。
- **实测结果**：**通过**（`v5_stale_read_cas_and_external_change_tiered_policy_e2e`）。

### `V6` `edit` 原子批量 `edits[]`、`gpt-6` 路由、第 4 级缩进容错、诊断与 `apply_patch` 末尾空行重试
- **输入内容**：
  - 模型名列表：`gpt-6-luna`、`gpt-5.6-luna`、`o3-codex`、`deepseek-v4.1-flash`、`claude-sonnet-4`、`gemini-4-neon`；
  - `batch.rs`、`indent.rs`（4 空格嵌套块）、`eof.txt`。
- **验证步骤**：
  1. 校验 `uses_patch_edit_surface` 对 6 个模型的路由结果；
  2. 对 `batch.rs` 执行含 2 实质项 + 1 空项的 `edits[]`；再测试全空 `edits[]`、第 2 项失配回滚、单点与批量参数互斥；
  3. 对 `indent.rs` 传入 2 空格基准缩进的 `old_string`/`new_string`；
  4. 对 `batch.rs` 传入带 `"2: "` 行号前缀且 `new_string` 已存在的替换；
  5. 对 `eof.txt` 执行末尾多一个空行的 `apply_patch`。
- **期望结果**：
  - `gpt-6*`/`gpt-5*`/`codex` 走 `apply_patch`，其余走 `edit`；
  - 批量成功且 `skipped_noops == [2]` + 输出含 `skipped no-op edit item(s)`；全空报 `NoChanges`；中途失败零写入；互斥报 `InvalidArguments`；
  - 第 4 级缩进匹配成功并保真还原 4/8 空格嵌套缩进；
  - 错误消息同时含行号前缀与 `already applied` 诊断；
  - `apply_patch` 自动剥离末尾多余空行重试成功。
- **实测结果**：**通过**（`v6_edit_atomic_batch_tier4_indent_diagnostics_and_apply_patch_eof_retry`）。

### `V7` `read` 零偏移归一、软越界、近邻建议、>16 MiB 流式切片与目录软链 `[dir]`
- **输入内容**：临时工作区含 `src/widget.rs`（3 行）、`src/widget/helper.rs`、目录软链 `link_to_sub -> real_sub`、以及真实 >16 MiB 文本文件 `large_17m.log`（17,000 行），绑定 `ReadRegistry`。
- **验证步骤**：
  1. `read("src/widget.rs", offset=0, limit=2)`；
  2. `read("src/widget.rs", offset=50, limit=10)` 与 `read("src/widget", offset=99, limit=10)`；
  3. `read("src/widget/mod.rs")` 与 `read("src/widget.rs:1-2")`；
  4. `read(".")` 检查 `link_to_sub` 类型标签；
  5. 对 `large_17m.log` 分别执行无分页 `read` 与显式 `offset=16500, limit=3` 分页 `read`。
- **期望结果**：
  - `offset=0` 返回 `1: line1\n2: line2`；
  - 文件越界返回 `offset_past_eof: Some(50)`、`total_lines: 3`、`version: Some(_)` 及 `3 total lines` 软提示；目录越界返回带 `entries` 措辞的软提示；
  - `mod.rs` 缺失建议 `widget.rs`，`:1-2` 提示改用 `offset`/`limit`；
  - `link_to_sub` 标记为 `[dir]`；
  - >16 MiB 无分页报 `TooLarge`，显式分页以 `large_file_slice == true` 成功流式返回第 16500–16502 行。
- **实测结果**：**通过**（`v7_read_soft_eof_zero_offset_suggestions_large_stream_and_symlink_dir`）。

### `V8` `PlanModeConfig` 持久化、硬禁校验、MCP 五级优先级与条件 `index_repository`
- **输入内容**：临时 `config/plan_mode.json`、`PLAN_LOCKED_FORBIDDEN_TOOLS` 全表、自定义 `PlanModeConfig`（含 Server/Tool Allow/Deny 规则）及 `codebase-memory-mcp:index_repository` 参数样本。
- **验证步骤**：
  1. 逐一将 `PLAN_LOCKED_FORBIDDEN_TOOLS` 插入 `enabled_builtin_tools` 调用 `validate()`；
  2. 保存自定义配置至 `config/plan_mode.json` 再调用 `load_plan_mode_or_default` 读回；
  3. 校验 4 组 MCP 冲突覆写用例的 `is_mcp_tool_allowed_in_plan` 结果；
  4. 校验 `index_repository` 缺省、`persistence: false`、`persistence: true` 三种参数。
- **期望结果**：
  - 所有锁定禁止工具均校验失败；
  - 持久化与重读完全一致；
  - 严格遵守 `Tool Deny > Tool Allow > Server Deny > Server Allow > Default`；
  - `index_repository` 在 `persistence != true` 时放行，`persistence: true` 时拒绝。
- **实测结果**：**通过**（`v8_plan_mode_config_persistence_validation_and_mcp_precedence`）。

### `V9` `inspect_command` 扩展只读程序真机执行与危险参数/配置边界拦截
- **输入内容**：临时初始化的真实 `git` 仓库（含 `a.txt`、`b.txt` 与初始提交）及 11 条合法只读命令 + 5 条危险命令。
- **验证步骤**：
  1. 在默认 `PlanModeConfig::default().inspect_programs` 下真实执行 `git rev-parse`/`ls-files`/`show`/`blame`/`branch --list`/`worktree list` 与 `ls`/`stat`/`file`/`diff`/`find`；
  2. 解析拦截 `git branch -D`、`git worktree add`、`find -exec`、`find -delete`、`ls ../`；
  3. 将白名单收窄为 `["git"]`，尝试解析 `ls .`。
- **期望结果**：
  - 11 条只读命令全部解析并成功执行（`diff` 退出码 `1`，其余 `0`）；
  - 5 条危险命令与白名单外的 `ls` 全部被拒绝。
- **实测结果**：**通过**（`v9_inspect_command_expanded_readonly_programs_and_safety_guards`）。

### `V10` Plan 模式工具声明面动态过滤联动 `PlanModeConfig`
- **输入内容**：自定义 `PlanModeConfig`（关闭 `web_search`/`spawn_agent`，收窄 `inspect_programs` 为 `["git", "ls"]`，配置 `alpha` Server Allow + `alpha/mutate` Tool Deny）与 `ToolSurface::Main` 全量声明。
- **验证步骤**：
  1. 调用 `filter_tools_for_work_mode_with_config(..., WorkMode::Plan, false, &empty_mcp, &cfg)`；
  2. 检查输出工具集合与 `inspect_command` schema 的 `program.enum`；
  3. 复核 `alpha/inspect_data`、`alpha/mutate`、`beta/write_db` 的 Plan MCP 放行判定。
- **期望结果**：
  - 保留 `read`/`inspect_command`/`request_build`，剔除 `web_search`/`spawn_agent`/`exec_command`/`write_stdin`；
  - `inspect_command` 的 `program.enum` 精确收窄为 `["git", "ls"]`；
  - `alpha/inspect_data` 放行，`alpha/mutate` 与 `beta/write_db` 拦截。
- **实测结果**：**通过**（`v10_plan_mode_schema_filtering_aligns_with_plan_mode_config`）。

### `V11` `PROMPT_VERSION=lx-27` 首步 `enter_plan` 契约、批量 `edit` 指引与动态 Plan 上下文
- **输入内容**：`PROMPT_VERSION`、`LX_SYSTEM_PROMPT`、`edit_replace_spec()`、以及 `inspect_programs = ["find", "git", "ls"]` 的 `PlanModeConfig`。
- **验证步骤**：
  1. 校验 `PROMPT_VERSION == "lx-27"`；
  2. 检查 `LX_SYSTEM_PROMPT` 包含 `enter_plan` 与 `edits` 契约，且 `edit_replace_spec().parameters()` 暴露 `edits` 属性；
  3. 调用 `render_plan_mode_context_with_tools(&["docs/feature/demo/design.md"], &cfg, &empty_mcp)`。
- **期望结果**：
  - 版本与提示词契约完整匹配；
  - 动态上下文精确渲染 `find, git, ls` 与绑定文档路径 `docs/feature/demo/design.md`。
- **实测结果**：**通过**（`v11_prompt_v27_plan_first_contract_and_dynamic_plan_context`）。

### `V12` 真实 `SettingsService` HTTP 服务 `/api/plan-mode` 与 Web 资产端到端验证
- **输入内容**：本地随机端口启动的真实 `SettingsService::start`，依次发送 `GET /?token=...`、`GET /settings_plan.js`、`GET /api/plan-mode`（无 token 与带 token）、`PUT /api/plan-mode`（含非法锁定工具 `exec_command`）。
- **验证步骤**：
  1. 启动 `SettingsService::start` 并通过真实 TCP `TcpStream` 发送 HTTP/1.1 请求；
  2. 校验 HTML 中 `id="tab-plan"`、`id="view-plan"`、`id="actions-plan"` 与 `/settings_plan.js`；
  3. 校验 `/settings_plan.js` 返回 `200`、调用 `/api/plan-mode` 且不含 `.innerHTML`；
  4. 校验无 token 返回 `403`，带 token 返回 `200` 及完整 4 段 `catalog`；
  5. 校验 `PUT /api/plan-mode` 携带 `exec_command` 返回 `400` 且不污染本地配置。
- **期望结果**：全部 HTTP 状态码、鉴权、JSON 契约与 XSS 安全断言严格通过。
- **实测结果**：**通过**（`v12_settings_http_api_plan_mode_and_web_assets_e2e`；另 `cargo test --test web_assets` 20/20 全通过）。

### `V13` `sess-18f38f471734cc50-c7` 复盘后补充加固：内置 `glob`、`inspect_command` 黑名单 + 绝对路径与 `exec_command`/`close_agent` 容错
- **输入内容**：
  - 临时工作区（含 `src/main.rs`、`src/nested/mod.rs`、`README.md`）；
  - `glob(pattern="**/*.rs")`；
  - `PLAN_REQUIRED_BUILTIN_TOOLS`；
  - `parse_exec_request(r#"{"cmd":"echo ok","justification":"checking output"}"#)`；
  - `inspect_command` 的 `git status --short --ignored`、无起始路径 `find -maxdepth 1 -name *.txt -ls` 及绝对路径 `ls`。
- **验证步骤**：
  1. 执行 `v13_builtin_glob_plan_integration_and_exec_justification_tolerance` 与更新后的 `v9`、`v11`（`PROMPT_VERSION == "lx-28"`）；
  2. 执行 `cargo test --lib -- chat::tools::glob chat::tools::inspect_command chat::tools::process_args chat::prompt`。
- **期望结果**：
  - `glob` 精准匹配 2 个 `.rs` 文件且归入 `PLAN_REQUIRED_BUILTIN_TOOLS`；
  - `inspect_command` 放行合法只读参数（`--ignored`、`-L`、`-ls`、可读绝对路径）同时硬禁写/执行旗标（`-exec`/`-delete`/`file -C`/`git branch -D`）；
  - `exec_command` 未请求提权时忽略多余 `justification`；`close_agent` 对已结束子代理幂等返回 `Closed`。
- **实测结果**：**通过**（`v9`/`v11`/`v13` 及对应模块单测全通过）。

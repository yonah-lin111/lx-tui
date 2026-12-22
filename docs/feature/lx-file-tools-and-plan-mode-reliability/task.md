# `lx` 文件读写工具可靠性与 Plan 模式能力/配置升级任务清单

> **状态**：已完成实现与审查修复（详见 `verification.md` 与 `review.md`）
> **设计依据**：`docs/feature/lx-file-tools-and-plan-mode-reliability/design.md`
> **代码规范**：严格遵守 `docs/standards/code-writing-standards.md`（测试一律写外部文件、生产代码零 `unwrap`/`expect`、英文提示词与可见文案）与 `docs/standards/html-assets.md`

---

## 阶段一：写工具可靠性修复与多厂商批量编辑升级

### T1.1 修复 `stale read` 契约脑裂与外部变更分级策略
- **涉及文件**：
  - `src/chat/tools/read_version.rs`
  - `src/chat/tools/edit/replace.rs`
  - `src/chat/tools/edit.rs`
  - `src/chat/tools/write.rs`
  - `src/chat/tools/types.rs`
  - `src/chat/tools/output.rs`
  - `src/chat/tools/output/file.rs`
- **关键改动**：
  1. 在 `read_version.rs` 新增 `EditVersionCheck { expected_version: String, modified_externally: bool }` 与 `check_edit_version(registry, key, current)`；保留 `require_write_eligibility` 严格外部修改拦截，但在放行（空文件 / `is_known`）时返回 `Some(version_token_of(current))` 而非 `None`；
  2. `write.rs`：非新建操作通过准入后一律向 `PathMutation.expected_version` 传入锁内计算的真实 `before` token（含 `ctx.reads == None` 兜底）；
  3. `edit/replace.rs`：持锁后用 `check_edit_version` 取得真实 `expected_version`；若 `modified_externally == true` 且匹配失败则报 `StaleRead`，若唯一匹配则落盘并置 `FileChange.external_change_warning = true`；
  4. `edit.rs`（`apply_patch`）：`Update` 与 `replace.rs` 同口径（外部修改时先在锁内尝试定位，匹配失败报 `StaleRead`，成功落盘并置 `external_change_warning = true`）；`Delete` 外部修改仍硬拒，未读文件填锁内 `before_entry` 真实 token；
  5. `output.rs`：当 `change.external_change_warning == true` 时在模型输出中追加外部变更告警行；
  6. 确认 `src/db/chat/rewind.rs:416-431` 事务内 CAS 断言保持不变，编写联调回归测试验证 worktree 切换后首次 `edit` / `is_known` `write` 不再触发 `failed to persist file snapshot: stale read`。

### T1.2 扩展 `edit` 工具支持同文件原子批量替换 `edits[]` 与模型路由升级
- **涉及文件**：
  - `src/chat/tools/schema.rs`
  - `src/chat/tools/edit/replace.rs`
  - `src/chat/tools/types.rs`
  - `src/chat/tools/output.rs`
- **关键改动**：
  1. `schema.rs`：`uses_patch_edit_surface` 增配 `gpt-6`；`edit_replace_parameters()` 新增 `edits: [{old_string, new_string, replace_all?}]`（`minItems: 1`, `maxItems: 64`），`required` 调整为 `["path"]`，更新 `edit_replace_spec()` 描述；
  2. `edit/replace.rs`：
     - `ALLOWED` 加入 `"edits"`，实现单点与批量互斥解析，错误消息带 `edits[#i]` 定位；
     - 在内存 `lf_working` 上原子顺序执行各 item，任一失败零写入；
     - 空操作语义（对齐 Claude Code & Codex `#37438`）：单点或整批全无变化报 `ToolErrorCode::NoChanges`；批量中部分项无变化且其余项有实质改动时跳过空项，写入 `ToolExecutionResult::Edit.skipped_noops` 并在 `output.rs` 输出 `Note: skipped no-op edit item(s): ...`。

### T1.3 `edit` 升级第 4 级块缩进容错、精准自救诊断与 `apply_patch` 末尾空行重试
- **涉及文件**：
  - `src/chat/tools/edit/replace.rs`
  - `src/chat/tools/edit/diagnostics.rs`
  - `src/chat/tools/edit/locate.rs`
- **关键改动**：
  1. `replace.rs`：在现有 3 级匹配后新增第 4 级 `find_indented_block_matches()`（按块相对缩进列差 + Unicode 归一化匹配，仅全局唯一命中时触发，按目标文件实际缩进字符与基准列重排 `new_string`）；
  2. `diagnostics.rs`：新增 `detect_line_number_prefix(old_string)`（识别 `123: ` / `123\t` / `123→` 行号前缀污染）与 `detect_already_applied(lf_content, lf_new)`（识别 `new_string` 已存在于文件并返回行号），挂载进 `old_string not found` 错误消息；
  3. `locate.rs`：当 `block.old_lines` 匹配失败且末尾为单个空行时，参考 Codex `file_update.rs` 剥离末尾空行重试 4 级定位一次。

### T1.4 阶段一单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/chat/tools/edit/tests.rs`（或现有测试子模块）
  - `src/chat/tools/write/tests.rs`
  - `src/chat/tools/schema/tests.rs`
  - `src/db/chat/rewind/tests.rs`
- **测试覆盖**：
  - 复现并验证 `stale read` 脑裂修复（真实 `Database::prepare_mutations` 联调）；
  - 外部变更后 `edit`/`apply_patch` 放行+告警 vs 失配报 `StaleRead` vs `write` 硬拒；
  - `edits[]` 批量原子成功、顺序依赖、中途失败零写入、部分空项跳过、全空报错、互斥参数报错；
  - 第 4 级缩进容错（tab↔space、嵌套缩进保真、多命中拒绝）；
  - 行号前缀提示、`already applied` 提示、`apply_patch` 末尾空行重试。

---

## 阶段二：读工具（`read`）容错、路径建议与流式大文件切片

### T2.1 `offset == 0` 归一化与 `offset > total_lines` 降级软提示
- **涉及文件**：
  - `src/chat/tools/read.rs`
  - `src/chat/tools/args.rs`
  - `src/chat/tools/types.rs`
  - `src/chat/tools/output.rs`
  - `src/ui/main_content/lx/history/tool/file_summary.rs`（检查 summary 展示是否需适配）
- **关键改动**：
  1. `read.rs` 解析 `offset` 时将 `0` 归一化为 `1`（严格保持 1-based 输出行号），并记录 `explicit_slice: bool`；
  2. `ToolExecutionResult::Read` 新增 `offset_past_eof: Option<usize>` 与 `large_file_slice: bool`；
  3. `read_file` 与 `read_directory` 在 `offset > total_lines`（或空对象且 `offset > 1`）时返回 `Ok(ToolExecutionResult::Read { offset_past_eof: Some(offset), ... })` 而非 `Err(OffsetOutOfRange)`；
  4. `output.rs` 对 `offset_past_eof` 分别格式化文件（带 `total_lines` 与 `file_version`）与目录（用 `entries` 措辞）的清晰英文提示。

### T2.2 `not_found` 近邻路径建议与行选择器检测
- **涉及文件**：
  - `src/chat/tools/read.rs`
- **关键改动**：
  1. 实现 `suggest_similar_paths(ctx, raw_path, target) -> Vec<String>`：
     - 检测 `path:line` / `path:start-end` 行选择器误用；
     - 检测 Rust/JS 模块双形映射（`foo/mod.rs` ↔ `foo.rs`、`foo/index.ts` ↔ `foo.ts`）；
     - 扫描父目录（上限 512 项）按前缀/子串/编辑距离排序取前 5 条；
  2. 将 `Did you mean: ...` 拼入 `ToolErrorCode::NotFound` 错误消息。

### T2.3 超 16 MiB 大文件显式 `offset`/`limit` 流式切片 + 卫生缺陷修复
- **涉及文件**：
  - `src/chat/tools/read.rs`
  - `src/platform/raw_image.rs`（如需从已知字节构造 `RawImage`）
  - `src/chat/tools/schema.rs`
- **关键改动**：
  1. 超 16 MiB 且显式传 `offset`/`limit` 时改走 `read_large_file_slice()`（`BufReader` 流式读取目标窗口、单行原始缓冲上限 1 MiB、NUL/UTF-8 校验、50 KiB 输出预算、`large_file_slice: true`）；无分页参数仍拒整文件读入；
  2. 常规非软链文件复用已读字节构造 `followed`/`entry` `RawImage`，读盘次数从 3 次降为 1 次；
  3. `read_directory` 对符号链接调用 `std::fs::metadata(entry.path())` 准确判定 `[dir]` / `[file]`；
  4. 更新 `read` 工具描述，准确说明大文件分页流式能力与越界行为。

### T2.4 阶段二单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/chat/tools/read/tests.rs`
  - `src/chat/tools/output/tests.rs`
- **测试覆盖**：
  - `offset == 0` 归一且首行编号为 `1:`；
  - 文件/目录 `offset > total_lines` 返回成功软提示与正确 `total_lines`/`entries` 措辞；
  - `not_found` 命中 `mod.rs`↔`.rs`、同级拼写相近文件与 `foo.rs:10-20` 提示；
  - 注入小 `InputCaps::file_bytes` 验证显式 `offset`/`limit` 流式读取成功、无分页参数拒读、二进制 NUL 拒读；
  - 目录软链指向目录显示 `[dir]`。

---

## 阶段三：Plan 模式配置模型、MCP/只读命令扩展与执行面联动

### T3.1 新建 `src/config/plan_mode.rs` 持久化配置模型
- **涉及文件**：
  - `src/config/plan_mode.rs`（新增）
  - `src/config/mod.rs`
  - `src/app/state.rs`（持有 `plan_mode_config: PlanModeConfig`）
  - `src/event/config_reload/mod.rs`（支持 `config/plan_mode.json` 跨进程增量重读）
- **关键改动**：
  1. 定义 `PLAN_REQUIRED_BUILTIN_TOOLS`、`PLAN_CONFIGURABLE_BUILTIN_TOOLS`、`PLAN_LOCKED_FORBIDDEN_TOOLS`、`INSPECT_PROGRAMS_CATALOG`、`PlanMcpRule`、`PlanModeConfig`；
  2. 实现 `normalize()`、`validate()`（硬拒锁定禁止项与未知项）、`load_plan_mode_or_default`、`save_plan_mode_to`（原子写 + 0600 权限）、`is_builtin_enabled`、`is_inspect_program_allowed`、`is_mcp_tool_allowed_in_plan`。

### T3.2 升级 `mcp_policy.rs` 与 `inspect_command.rs`
- **涉及文件**：
  - `src/chat/tools/mcp_policy.rs`
  - `src/chat/tools/inspect_command.rs`
  - `src/chat/tools/mod.rs`
- **关键改动**：
  1. `mcp_policy.rs`：将 `codebase-memory-mcp:index_repository` 移入 `AUDITED_READ_ONLY_PAIRS`，并在 `is_read_only_mcp_arguments` 中硬拒 `persistence == true`；新增 `is_mcp_tool_allowed_in_plan(tool, policy)`；
  2. `inspect_command.rs`：
     - 扩展 `InspectProgram`：`Rg | Git | Wc | Ls | Stat | File | Diff | Find`；
     - 扩展 `validate_git_args` 支持只读 `show`/`rev-parse`/`ls-files`/`blame`/`branch`（只读查询态）/`worktree list`；
     - 新增 `validate_ls_args`/`validate_stat_args`/`validate_file_args`/`validate_diff_args`/`validate_find_args`（严禁写/执行选项及 `..` 路径逃逸）；
     - 同步扩展 `collect_path_args`、`build_program_argv` 与 `parse_inspect_args_with_allowed(raw, allowed_programs)`。

### T3.3 声明面、准入面、执行器与轮次装配联动 `PlanModeConfig`
- **涉及文件**：
  - `src/chat/tools/schema.rs`
  - `src/chat/agent_loop/context.rs`
  - `src/chat/agent_loop/admission.rs`
  - `src/chat/agent_loop/mod.rs`
  - `src/chat/agent_loop/executor.rs`
  - `src/event/chat/stream_start.rs`
  - `src/daemon/coordinator/engine.rs`（确认 Daemon 轮次也加载最新 `PlanModeConfig`）
- **关键改动**：
  1. `schema.rs`：`filter_tools_for_work_mode` 接收 `&PlanModeConfig`，按配置过滤可选内置工具、动态收窄 `inspect_command` `program` 枚举，并用 `is_mcp_tool_allowed_in_plan` 过滤 MCP 工具；
  2. `ModelContext` 持有 `plan_mode_config: Arc<PlanModeConfig>`；
  3. `admission.rs`：Plan 模式下使用 `plan_mode_config` 统一复核 MCP 工具、可选内置工具（含 `change_directory`）及 `inspect_command` 允许的程序；硬锁 `PLAN_LOCKED_FORBIDDEN_TOOLS` 与非绑定写工具；
  4. `stream_start.rs`、`daemon/coordinator/engine.rs`、`agent_loop/mod.rs`（轮中 `enter_plan`）全部透传最新 `PlanModeConfig`。

### T3.4 阶段三单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/config/plan_mode/tests.rs`（新增）
  - `src/chat/tools/mcp_policy/tests.rs`
  - `src/chat/tools/inspect_command/tests.rs`
  - `src/chat/tools/schema/tests.rs`
  - `src/chat/agent_loop/tests/`（Plan 准入测试）

---

## 阶段四：Plan 模式首步进入时机与提示词升级

### T4.1 更新系统提示词、工具描述与动态 Plan 运行时上下文
- **涉及文件**：
  - `src/chat/prompt.rs`
  - `src/chat/agent/prompts.rs`
  - `src/chat/tools/schema.rs`
  - `src/chat/work_mode.rs`
  - `src/event/chat/stream_start.rs`
  - `src/chat/agent_loop/mod.rs`
  - `src/chat/prompt/tests.rs`
  - `src/chat/work_mode/tests.rs`
- **关键改动**：
  1. `prompt.rs`：`PROMPT_VERSION` 递增为 `"lx-27"`；更新 `## Task execution` 明确“需要设计/审核/写 design & task 时首步立刻调用 `enter_plan`（可先不带 `bound_docs`），调研定名后再二次调用绑定文档，最后 `request_build`”；更新编辑指引鼓励同文件多处改动用 `edit(edits=[...])` 批量提交、大幅重写用 `write`；
  2. `agent/prompts.rs`：同步清理 `EXECUTOR_PROMPT` 中过度要求“smallest single edit”及与新读版本契约矛盾的旧表述；
  3. `schema.rs`：更新 `enter_plan` 描述强调首步调用与两阶段绑定；
  4. `work_mode.rs`：新增 `render_plan_mode_context_with_tools(bound_docs, plan_config, mcp_snapshot)`，动态透出当前开放的 `inspect_command` 程序清单与可用 MCP 工具清单（并提醒 `index_repository` 不带 `persistence: true` 可直接索引），在 `stream_start.rs` 与 `agent_loop/mod.rs` 中接入；
  5. 更新 `prompt/tests.rs`（核验 12 KiB / 首段 2000 UTF-16 预算与新契约关键词）与 `work_mode/tests.rs`。

---

## 阶段五：Web 控制台新增 `Plan Mode` 左侧 Tab 与 API 联调

### T5.1 后端 `/api/plan-mode` 接口与热更新事件
- **涉及文件**：
  - `src/settings/service/plan_mode.rs`（新增）
  - `src/settings/service/mod.rs`（或 `src/settings/service.rs`）
  - `src/settings/service/handlers.rs`
  - `src/settings/service/page.rs`
  - `src/event/mod.rs`（或 settings 事件处理文件，响应 `SettingsEvent::PlanModeConfigChanged` 更新 `AppState.plan_mode_config`）
- **关键改动**：
  1. `ServiceState` 新增 `plan_mode_path(&self) -> PathBuf`；`SettingsEvent` 新增 `PlanModeConfigChanged(Box<PlanModeConfig>)`；
  2. 实现 `GET /api/plan-mode`（返回 `config` + 完整内置/命令/MCP `catalog` + `warning`；复用可信项目快照发现 MCP 工具，避免未信任仓库泄露）与 `PUT /api/plan-mode`（校验、原子落盘、广播事件）；
  3. `page.rs` 注册 `"/settings_plan.js"`。

### T5.2 前端 `Plan Mode` 左侧 Tab 与交互脚本
- **涉及文件**：
  - `assets/web.html`
  - `assets/settings.js`
  - `assets/settings_plan.js`（新增）
  - `assets/settings.css`
  - `assets/i18n_dict.js`
  - `docs/standards/html-assets.md`
- **关键改动**：
  1. `web.html`：`nav.side` 在 `Sandbox` 后新增 `<button id="tab-plan" onclick="showTab('plan')" data-i18n>Plan Mode</button>`；`<main class="settings-main">` 新增 `<section id="view-plan" class="view hidden">`（含 `actions-plan`、Built-in Tools、Inspect Commands、MCP Tools Policy 三态覆写与自定义条目添加、Always Blocked 锁定说明区）；按顺序引入 `<script src="/settings_plan.js"></script>`；
  2. `settings.js`：`TAB_KEYS` 加入 `'plan'`、`showTab('plan')` 懒加载 `loadPlanMode()`；
  3. `settings_plan.js`：实现 `loadPlanMode`、草稿/基线 diff（`planModeDirty`）、三态切换（`default`/`allow`/`deny`）、筛选搜索、自定义离线 MCP 规则添加、Reset Defaults、接入统一 `createActionBar('actions-plan', ...)` 与 `onWebLangChange` 重绘；严格禁止 `innerHTML` 拼接用户数据；
  4. `settings.css`：使用 CSS 变量补充 `.plan-*` 样式（兼容 Default 与 Glass 主题）；
  5. `i18n_dict.js`：补齐全部新增英文文案的简体中文翻译；
  6. `docs/standards/html-assets.md`：更新目录与脚本加载顺序表。

### T5.3 阶段五测试补全
- **涉及文件**：
  - `src/settings/service/tests.rs`
  - `tests/web_assets.rs`（验证自动覆盖新增脚本与静态 id）
- **测试覆盖**：
  - `GET /api/plan-mode` 默认配置与目录返回、未信任项目不泄露 MCP；
  - `PUT /api/plan-mode` 正常保存热更新、非法内置工具/试图放开 `exec_command` 返回 400；
  - `GET /settings_plan.js` 返回 200 与正确 `Content-Type`；
  - `cargo test --test web_assets` 全绿（含 `node --check` 语法与 DOM id 契约）。

---

## 阶段六：全量精确校验与收尾

- [x] `cargo fmt --check`
- [x] `cargo clippy --all-targets -- -D warnings`
- [x] `cargo test --test web_assets`
- [x] `cargo test --lib chat::tools chat::prompt chat::work_mode chat::agent_loop config::plan_mode settings::service db::chat::rewind`
- [x] 独立端到端验证套 `tests/lx_file_tools_and_plan_mode_reliability_verify.rs`（`V5`–`V13`）与 `verification.md`
- [x] 3 路 `explore` 代码评审与 `review.md` P1–P3 全量修复

---

## 阶段七：实机会话复盘与 Grill-Me 演进增补（已实施）

- [x] **T7.1 `inspect_command` 架构升级**：从严格旗标白名单改为**强制 OS 只读沙箱（`writable_roots = []`、禁网）+ 只读子命令边界 + 危险写/执行/配置覆写旗标黑名单**，放开可读绝对路径与 `cwd`，自动兼容 macOS BSD `find` 省略起始路径与前置选项。
- [x] **T7.2 新增一等内置 `glob` 工具**：`glob(pattern, path?, limit?)` 全模式常驻（纳入 `PLAN_REQUIRED_BUILTIN_TOOLS` 与并行只读白名单），尊重 `.gitignore`，独立显示为 `■ Glob` 并完整接入 DB 重载与 `/resume` 已知路径。
- [x] **T7.3 Plan 模式默认启用 `change_directory`**：`PlanModeConfig` 默认开启 `change_directory`（仍受用户审批弹窗保护），切目录自动清空旧 `plan_bound_docs`，`enter_plan` 报错直接引导先切目录。
- [x] **T7.4 跨工具高频误报收口与 `PROMPT_VERSION = lx-28`**：`exec_command` 在默认沙箱下忽略无害 `justification`；`close_agent` 对已结束子代理幂等关闭；系统提示词递增至 `lx-28` 引导优先使用 `glob` + `read`。

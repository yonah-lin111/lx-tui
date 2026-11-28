# lx Agent 运行时 Hook 系统实施任务清单

> 对应设计文档：`docs/feature/lx-agent-hooks/design.md`
> 审核状态：**待用户审核确认后开始执行**（本阶段未改动任何生产代码）。
> 拆分约束：生产代码单文件 ≤ 1000 行（按职责控制在 ~500 行左右）；单元测试严格镜像生产模块层级拆分（单测试文件 ≤ 1000 行，上限 1500 行）；生产代码禁止 `unwrap()` / `expect()`；TUI 文案一律英文。

---

## 阶段 A：平台进程助手与配置发现层（`platform` + `config/hooks`）

- [x] **A1. 平台 Hook 进程生命周期助手（`src/platform/hook_process.rs`）**
  - 封装跨平台 shell 命令构造（Unix `$SHELL -lc` / 回退 `/bin/sh -lc`；Windows `commandWindows` 优先、`%COMSPEC% /C` 与 PowerShell 退出码保真包装）。
  - 封装 `HookChildGuard`：Unix 创建独立进程组（`setsid`/`setpgid`）并在 Drop 时整组强杀；Windows 绑定 Job Object 并在 Drop 时 `TerminateJobObject`（正常退出后可释放）。
  - 导出至 `src/platform/mod.rs`，确保核心代码零 `#[cfg(target_os)]`。
  - 单测：`src/platform/hook_process/tests.rs`（子进程超时强杀、孙子进程清理）。

- [x] **A2. Hook 配置 Schema 与哈希模型（`src/config/hooks/schema.rs`、`src/config/hooks/mod.rs`）**
  - 定义 `HookEventName`（14 变体、`ALL`、`supports_matcher()`、`label()`、`pascal_name()`）。
  - 定义 `HooksFile`、`HookEventsConfig`、`MatcherGroup`、`HookHandlerConfig`（`Command`/`McpTool`/`Prompt`/`Agent`）、`HookFailurePolicy`、`HooksStateFile`、`HookEntryState`、`HookSource`、`HookTrustStatus`。
  - 实现确定性规范化身份哈希 `compute_hook_hash(&HookEventName, Option<&str>, &HookHandlerConfig) -> String`（基于 `sha2::Sha256`）。
  - 实现路径解析与原子读写（0600 权限）：`user_hooks_path()`、`project_local_hooks_path(repo_root)`、`repo_hooks_path(repo_root)`、`hooks_state_path()`、`load_hooks_file`、`save_hooks_file`、`load_hooks_state`、`save_hooks_state`。

- [x] **A3. 三层发现、校验与信任判定（`src/config/hooks/discovery.rs`）**
  - 按 `User -> ProjectLocal -> Repo` 顺序发现并分配全局单调 `display_order` 与稳定持久化 `key`。
  - 实现全套校验规则：超时 clamp（`SessionEnd`/`Interrupt` 1..=3s、`Prompt` 1..=120s、`Agent` 1..=300s & `max_steps` 1..=25、其余 ≥1s 默认 600s）、`async` 强制同步告警、`onFailure: "block"` 合法性拒绝、空字段拒绝、非法正则 matcher 跳过、`additionalContextLimit` 校验（默认 2500、MCP 1..=10000）。
  - 计算 `HookTrustStatus`（本机默认 `Trusted`，仓库级比对 `hooks_state.json` 得出 `Trusted`/`Modified`/`Untrusted`）与 `DiscoveryReport { handlers, entries, warnings, pending_review_count }`。
  - 单测：`src/config/hooks/tests.rs`（三层合并顺序、worktree 归位、修改任意字段导致哈希变更触发 `Modified`、损坏 JSON 局部容错不拖垮其它层、各类非法字段校验）。

---

## 阶段 B：Hook 运行时引擎（`src/chat/hooks/`）

- [x] **B1. 核心类型与 Matcher / 别名系统（`src/chat/hooks/mod.rs`、`matcher.rs`）**
  - 定义 `HooksEngine`、`HookRunSummary`、`HookRunStatus`、`HookOutputEntry`、`HookOutputEntryKind`、`HookHandlerType`、`HookExecutionMode`、`HookScope`、`HookContextPayload`、`AsyncHookCompletion`。
  - 实现 `HookMatcher`（`All`/`Exact`/`Regex`）与 `tool_matcher_candidates()`（lx 真实工具名 + Claude/Codex 别名 `Bash`/`Edit`/`Write`/`Read`/`Grep`/`WebSearch`/`Agent`/`TodoWrite`）。

- [x] **B2. 14 事件输入/输出协议、解析器与超长输出落盘（`protocol.rs`、`output_parser.rs`、`output_spill.rs`）**
  - 定义全部 14 事件的 `#[serde(deny_unknown_fields)]` stdin 输入结构与 stdout 输出 wire 结构（camelCase）。
  - 实现退出码语义（`0` / `2` / 其它非零 / 无退出码）、JSON 严格校验（`looks_like_json` 解析失败记 `Failed`）、纯文本回退（`SessionStart`/`SubagentStart`/`UserPromptSubmit` 当 `additionalContext`，`Interrupt` 非 JSON 报错）。
  - 实现 `spill_if_needed()`（按 `additionalContextLimit` 阈值写 `<temp_dir>/lx-hook-outputs/<session_id>/<id>.txt` 并返回 head/tail 截断预览 + 文件路径）。

- [x] **B3. 四种执行器（`command_runner.rs`、`mcp_runner.rs`、`llm_runner.rs`）**
  - `command_runner.rs`：并发 `try_join!` 写 stdin（容忍 `BrokenPipe`）+ 有界（1 MiB）读 stdout/stderr + `timeout` + `HookChildGuard` 进程树清理 + 取消支持。
  - `mcp_runner.rs`：递归 `${a.b}` 占位展开（保留标量/对象类型与字符串插值，缺失键报错）+ 调用 `McpManager::call_tool` + 文本块聚合。
  - `llm_runner.rs`：定义 `HookLlmRunner` trait 与 `LlmHookVerdict { ok, reason }` 解析器；定义 `prompt` 与 `agent` 专用英文提示词模板；提供基于 `chat::client::run_stream_with_log`（无工具单轮）与只读 `ToolSurface::Explorer`（`max_steps` 默认 10、`timeout` 默认 60s、`hooks: None` 严禁递归）的默认生产实现。

- [x] **B4. 并发调度器与 14 事件折叠器（`dispatcher.rs`、`events/*.rs`）**
  - `dispatcher.rs`：按事件+matcher 选出唯一去重 handler 列表；异步 handler 投入 `Semaphore(8)` + `JoinSet` 后台池并在完成后发往 `AsyncHookCompletion` 通道（丢弃 `Stop`/`Feedback`，保留 `Context`/`Warning`/`Error`）；同步 handler 以 `FuturesUnordered` 并发执行并按 `configured_order` 排序输出、保留 `completion_order`；提供 `shutdown()` 硬取消所有在途异步任务。
  - `events/{session,user_prompt,tool,compact,stop,model_request}.rs`：实现全部 14 事件的请求构造、结果解析、多 handler 折叠（`PreToolUse` 最后完成 `updatedInput` 胜出、`PermissionRequest` 任意 `Deny` 胜出、`Stop` 合并 `continuation_fragments`）与 `onFailure: "block"` 折算。
  - 单测：`src/chat/hooks/tests/{matcher,parser,spill,command,mcp,llm,events}.rs`（全路径覆盖，含超时、BrokenPipe、模板缺失、非递归防套娃）。

---

## 阶段 C：数据库迁移 v42 与上下文回放（`src/db/` + `src/chat/context/`）

- [x] **C1. Schema v42 迁移（`src/db/mod.rs`、`src/db/migration.rs`、`src/db/migration/schema/recent.rs`）**
  - 将 `SCHEMA_VERSION` 从 `41` 推进至 `42`。
  - 新增 `SCHEMA_V42_HOOK_EVENT` 与 `migrate_v42_hook_event()`（增量建表 `agent_hook_event` 与索引，推进 `user_version = 42`）。

- [x] **C2. `agent_hook_event` 持久层与 Rewind/Reload 联动（`src/db/chat/hooks.rs`、`mod.rs`、`rewind.rs`、`src/db/service/chat.rs`、`chat_load.rs`）**
  - 实现 `HookEventRecord`、`insert_hook_event`、`load_hook_events`（含全量与仅可见/仅上下文查询）。
  - 将 `agent_hook_event` 并入 `next_session_sequence()`（保证与 `agent_message` / `compact` / `model_switch` / `permission_switch` / `notice` 共享单调 sequence）。
  - 在 `commit_rewind()` 同事务删除 `sequence >= target` 的 `agent_hook_event`。
  - 在 `Persistence` 暴露 `record_hook_event` / `load_hook_events`，在 `load_chat_session_into_pane()` 中随会话一起加载并回投。

- [ ] **C3. 上下文装配集成（`src/chat/context/mod.rs`、`src/chat/context/switches.rs`）**
  - `AssemblyInput` 增加 `hook_contexts: Vec<HookContextRecord>`。
  - 按 `sequence` 与 `model_switches`/`permission_switches` 统一排序插入，用 `<hook-context event="...">...</hook-context>`（XML 元字符转义）作为 `ModelItem::UserText` 注入并计入 token 预算。
  - 单测：`src/db/migration/tests/v42_hook_event.rs`、`src/db/chat/hooks/tests.rs`、`src/chat/context/tests/`（v41→v42 升级、sequence 不撞号、rewind 清理、XML 转义防注入、`/resume` 恢复 `visible=0` 上下文）。

---

## 阶段 D：Agent Loop、Event 编排与无头 `lx-tui exec` 接入

- [ ] **D1. `agent_loop` 完整事件插桩（`src/chat/agent_loop/{mod.rs,tool_batch.rs,sandbox_decision.rs,auto_compact.rs}`）**
  - 在 `AgentHostRequest` / `AgentHost` 新增 `RunHook` 与 `DrainAsyncHooks`（默认 no-op，不破坏现有测试与 `/btw`）。
  - `run_agent_turn` 接入：
    - loop 顶部 drain 异步 Hook 上下文；
    - `stream_one` 前后触发 `PreModelRequest`（支持 `should_stop` 中止采样）与 `PostModelRequest`（含取消态上报）；
    - `PreToolUse`（支持 `Blocked` 短路与 `updatedInput` 改写后重走参数白名单/读后版本/沙箱校验）；
    - `sandbox_decision.rs` 在 `ApproveSandbox` 前触发 `PermissionRequest`（`Allow` 自动放行、`Deny` 拒绝、`None` 退回人工审批）；
    - `PostToolUse`（反馈包裹模型结果、注入 `additionalContext`、支持 `continue: false` 停止）；
    - `Stop` / `SubagentStop`（注入 `continuation_fragments` 继续循环、`stop_hook_active = true`、硬上限 **5 次**连续拦截后强制放行并警告）；
    - `Interrupt`（主会话取消时触发）；
    - `auto_compact.rs` 前后触发 `PreCompact` / `PostCompact`。
  - 单测：`src/chat/agent_loop/tests/hooks.rs`（覆盖 PreToolUse 拦截与参数改写复检、PermissionRequest 放行/拒绝、PostToolUse 反馈、Stop 连续 5 次熔断、PreModelRequest 中止）。

- [ ] **D2. Event 层运行时编排与热重载（`src/event/chat/hooks.rs`、`mod.rs`、`host.rs`、`stream_start.rs`、`compact.rs`、`subagent/`、`src/event/config_reload/mod.rs`）**
  - 新增 `EventHooksRuntime`：按仓库根缓存 `HooksEngine`、持有 `AsyncHookCompletion` 通道、构造生产 `HookLlmRunner`（复用会话 `FrozenModel` + `Explorer` 只读工具面 + `hooks: None`）。
  - 接线 `SessionStart`（`startup`/`resume`/`clear`/`compact`/`fork`）、`UserPromptSubmit`（提交拦截与上下文注入）、`PreCompact`/`PostCompact`（手动压缩）、`SubagentStart`/`SubagentStop`、`SessionEnd`（切会话/关闭窗格/退出）。
  - Hook 开始/完成实时推送 `AppEvent::HookStarted` / `AppEvent::HookCompleted` 驱动 TUI 状态机，并在满足留卡或含 `injected_context` 条件时写库 `agent_hook_event`。
  - 扩展 `DiskConfigWatcher` 监控 4 类 Hook 配置文件（`hooks.json`、`hooks/projects/<scope>.json`、`<repo>/.lx/hooks.json`、`hooks_state.json`）及 `mark_synced` 防抖。
  - 集成测试：`src/event/chat/tests/hooks.rs`、`src/event/config_reload/tests.rs`。

- [ ] **D3. 无头 `lx-tui exec` 接入（`src/chat/agent/exec/{mod.rs,runner.rs,events.rs,processor.rs,subagent/}`）**
  - `exec/mod.rs` 初始化 `HooksEngine`（严格跳过未信任仓库 Hook 并输出警告）、驱动 `SessionStart` / `UserPromptSubmit` / `SessionEnd`。
  - `ExecHost` 与 `ChildHost` 实现 `RunHook` / `DrainAsyncHooks`。
  - `events.rs` 与 `processor.rs` 新增 `hook.started` / `hook.completed` JSONL 事件与人类可读错误/拦截摘要。
  - 单测：`src/chat/agent/exec/tests/hooks_tests.rs`。

---

## 阶段 E：App 状态机与 `src/ui/main_content/lx/` TUI 呈现

- [ ] **E1. `app` 层状态与更新（`src/app/state/lx/hooks.rs`、`slash.rs`、`chat/cards.rs`、`overlay.rs`、`src/app/update/chat/hooks.rs`）**
  - 实现 `LxHooksState`、防闪烁计时状态机（`300ms` reveal / `600ms` quiet linger）、`tick_hooks(now_ms)` 定时器推进与下一唤醒时刻计算。
  - 新增 `SlashCommand::Hooks` 与 `SlashPanel::Hooks(Box<HooksPanel>)`（`Events` / `Handlers(HookEventName)` 两级导航、Space 启停、`t` 信任/撤销、`r` 重载）。
  - 新增 `Overlay::HookReview(HookReviewDialog)`（滚动清单、`review in /hooks`、`trust all` 二次确认、`skip untrusted`），按 Toast 归属规范使用 `show_toast_at` / `show_lx_toast`。
  - 扩展 `CardTarget::HookEvent { event_id }` 与 `toggle_lx_card` 折叠展开。
  - 单测：`src/app/update/chat/tests/hooks.rs`（300ms/600ms 状态机、`/hooks` 按键状态转换、`HookReview` 信任流与 Toast 归属）。

- [ ] **E2. `src/ui/main_content/lx/` 渲染与命中（`history/hook_event.rs`、`timeline.rs`、`source.rs`、`cards.rs`、`snapshot.rs`、`history_hit.rs`、`chat_bar.rs`、`slash.rs`、`src/ui/overlay/hook_review.rs`、`src/ui/text.rs`）**
  - 全部英文文案写入 `src/ui/text.rs`（`LX_HOOK_*`）。
  - `history/hook_event.rs`：复用 `SystemCard` 渲染呼吸态 `◇ Hook running · <Event>` 与终态 `◆ Blocked by hook` / `◆ Hook failed` / `◆ Hook · <Event>`（`├─`/`└─` 树体、压暗 Markdown 详情、超 2 行折叠可点击）。
  - `timeline.rs` / `source.rs` / `snapshot.rs` / `cards.rs` / `history_hit.rs` 接入六路 sequence 归并、绘制缓存与点击命中。
  - `chat_bar.rs` 优先显示同步 Hook 的 `statusMessage`。
  - `slash.rs` 渲染 `SlashPanel::Hooks`；`ui/overlay/hook_review.rs` 渲染 `Overlay::HookReview`（复用 `modal` 与 `clear::render`）。
  - 单测：`src/ui/main_content/lx/tests/hook_events.rs`（卡片行数/绘制/命中一致、折叠展开、`chat_bar` 截断、`SlashPanel::Hooks` 与 `HookReview` 边界尺寸）。

---

## 阶段 F：Web 设置页 `Hooks` 标签页（`settings/service` + `assets/`）

- [ ] **F1. 服务端 REST API 与静态资源注册（`src/settings/service/hooks.rs`、`service.rs`、`handlers.rs`、`page.rs`、`src/event/inventory.rs`）**
  - 实现 `GET /api/hooks`、`PUT /api/hooks/user`、`PUT /api/hooks/project`、`POST /api/hooks/toggle`、`POST /api/hooks/trust`、`POST /api/hooks/validate`。
  - 新增 `SettingsEvent::HooksChanged` 并在 `src/event/inventory.rs` 消费，触发 TUI 热刷新与 `mark_synced`。
  - 在 `page.rs` 注册 `"/settings_hooks.js"`。
  - 单测：`src/settings/service/tests/`（API CRUD、非法配置 400、未信任工作区 403、只读保护不写仓库文件）。

- [ ] **F2. 前端页面与脚本（`assets/web.html`、`assets/settings.js`、`assets/settings_hooks.js`、`assets/i18n_dict.js`）**
  - 在 `web.html` 添加 `Hooks` 导航按钮、`<section id="view-hooks">` 与脚本引入。
  - 实现 `assets/settings_hooks.js`：三层切换（`User` / `Project Local` / `Repo` 只读审批）、按 14 事件展示、4 种 handler 动态表单、实时正则与字段校验、批量保存动作条（`createActionBar`）、全量使用 `textContent` 防 XSS。
  - 在 `assets/i18n_dict.js` 补全全部中英文映射。
  - 更新 `tests/web_assets.rs` 校验脚本加载顺序、语法与 DOM id 契约。

---

## 阶段 G：文档同步与全量验证

- [ ] **G1. 规范文档同步**
  - 按实际新增模块更新 `docs/standards/project-directory-structure.md` 与 `docs/standards/html-assets.md`（清单补充 `settings_hooks.js`）。

- [ ] **G2. 精确校验与全量门禁**
  - 运行：
    - `cargo fmt --check`
    - `cargo clippy --all-targets -- -D warnings`
    - `cargo test --test web_assets`
    - `cargo test`（含新增各阶段单测与集成测试）
  - 人工交互验证清单（交由用户 `cargo run` 确认）：
    1. 在 `~/.lx-t-dev/config/hooks.json` 配置 `SessionStart`/`PreToolUse`/`PostToolUse`/`Stop` 脚本，确认 `chat_bar` 状态文案、300ms 防闪烁、`Blocked`/`Failed` 卡片折叠与 `/resume` 持久化回看；
    2. 在测试仓库创建并修改 `.lx/hooks.json`，确认 `Overlay::HookReview` 弹窗、拒绝执行与信任后生效、修改后变 `Modified` 重审；
    3. `/hooks` 面板切换事件、空格启停、`t` 审批；
    4. Web 设置页 `Hooks` 标签页编辑保存与热生效（含 EN/中文 切换与 Default/Glass 主题）。

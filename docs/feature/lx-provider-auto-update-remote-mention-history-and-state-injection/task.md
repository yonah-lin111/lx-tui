# 任务清单 — 内置 Provider 模型自动更新、@ Remote Item、Report 历史污染修复与状态注入

> **状态**：Phase 0–6（含全量 Code Review 与 P0–P2 修复）已在 `.worktrees/lx-provider-remote-history-state`（分支 `feat/provider-remote-history-state`）全部实现并验证，**待用户确认后合并至 `dev`**。  
> **设计文档**：[`design.md`](./design.md)  
> **审查记录**：[`review.md`](./review.md)  
> **基线**：`dev` 分支当前代码；实施前先确认 `git status` 与工作区无冲突改动，不触碰无关用户改动。

---

## Phase 0：实施前检查

- [ ] 用户已审核并确认 `design.md` 与 `task.md`（Q1–Q14 决策全部冻结）。
- [ ] 运行 `wc -l` 核对将修改文件当前行数，确认单文件 `< 1000` 行；超限文件先规划拆分点（`mention`、`catalog_refresh`、`stream_start`、`daemon/coordinator/engine.rs` 等）。
- [ ] 确认当前分支基线、开发库隔离路径、本任务不涉及数据库 Schema 变更（除禁止写入历史外无迁移）。
- [ ] 确认 `codegraph` / `codebase-memory-mcp` 索引为最新（`lx-tui` 项目已索引）。

---

## Phase 1：内置 Provider 模型与思考等级自动更新

### 1.1 models.dev v2 能力解析

- [ ] `src/config/ai/catalog_refresh.rs`
  - [ ] 新增 `ReasoningCaps { supported, toggle, efforts, budget, default }` 与 `parse_reasoning_caps`。
  - [ ] 过滤 `effort` 中的 `"default"`、空串与重复项，保持上游顺序。
  - [ ] `parse_models_dev_catalog` 将能力传入 variant 生成；默认 variant 优先 `caps.default`，校验存在后回退 `"high"` / 首个。
- [ ] 新增/调整 variant 生成函数，按协议映射：
  - [ ] Google 非 legacy：`includeThoughts=true` + `thinkingLevel=effort`，支持 `minimal/low/medium/high/xhigh/max`；`toggle` 支持时补 `none`。
  - [ ] Google legacy：`thinkingBudget` 映射（含 `xhigh/max`）。
  - [ ] DeepSeek：`toggle` → `none`（`thinking disabled`）；effort 列表默认 `low/high/max`，**永不生成 medium**；每项 `{reasoningEffort, requestExtra.thinking}`。
  - [ ] OpenAI Responses / Anthropic / Alibaba / 其他 OpenAI-compatible 保留既有字段形状。
  - [ ] 无 reasoning 能力的模型 variants 为空。
- [ ] `src/config/ai/verify.rs`
  - [ ] `protocol_reasoning_variants` 改为供应商感知兜底：DeepSeek `none/low/high/max`；Google 及其他 `low/medium/high`。
  - [ ] 新增 `fallback_model_for_discovered`（或同级函数）供刷新发现模型使用，DeepSeek 探测新模型不生成 `medium`。
- [ ] `src/chat/transport/google/mod.rs`
  - [ ] 删除 `xhigh` 过滤；非 legacy 模型透传 `thinkingLevel`（含 `xhigh`/`max`）。
  - [ ] legacy 模型 budgets 增加 `xhigh`/`max` 映射。
  - [ ] 补 `src/chat/transport/google/tests.rs` 覆盖 `xhigh` 透传。

### 1.2 覆盖合并与持久化刷新

- [ ] `src/config/ai/presets.rs::merge_provider_models`
  - [ ] incoming `variants/limit/modalities/pricing` 覆盖旧内嵌值，不再保留旧 `variants`。
  - [ ] 仅在 incoming 缺失时保留 `transport`/`pricing`/`limit`/`modalities`；旧默认 variant 仍存在于新 variants 才保留。
  - [ ] 更新 `src/config/ai/presets_tests.rs` 对应旧断言，补覆盖测试。
- [ ] `src/config/ai/catalog_refresh.rs::refresh_connected_provider_models` 与 `CatalogCache`
  - [ ] `CatalogCache` 新增 `version: u32`（`CATALOG_CACHE_VERSION = 2`）：启动合并与 `If-None-Match` 仅在版本匹配时生效，避免旧缓存 + 304 锁死旧解析结果。
  - [ ] 内置预设连接：以最新 `default_models_for_preset`（含云端更新）为底本，叠加 `/models` 发现的新模型；`merge_catalog_for_builtin_preset(provider_id, transport, catalog, previous, discovered)` 覆盖旧 `record.models` 中内置模型元数据。
  - [ ] 保留旧 `record.models` 中不在云端目录与发现列表中的用户自建模型。
  - [ ] 自定义 provider（`ai.json`）维持原有仅补全逻辑，不覆盖用户 variants。
  - [ ] 304 跳过重写缓存文件与内存 `CATALOG`，但仍检查已连接内置预设的 `connect.json` 是否需与最新 `CATALOG` 同步；仅在 `CATALOG` 或 `connect.json` 实际变化时发 `ConnectEvent::ModelsRefreshed`。
- [ ] 检查 `materialize_preset_provider_with_env` / `load_models_snapshot`：刷新后已连接与仅环境变量 provider 均拿到新模型/等级。

### 1.3 5 分钟后台定期刷新

- [ ] `src/app/state.rs`：`AppState` 新增 `models_catalog_refresh_due: Option<Instant>` 并初始化 `None`；确认构造器与 `Default` 路径全部覆盖。
- [ ] `src/app/update/chat/connect/` 或 `interaction.rs`
  - [ ] 增加 `MODELS_CATALOG_REFRESH_INTERVAL = 300s` 与 `tick_models_catalog_refresh(state, now)`（到点推 `Effect::RefreshModelsCatalog { pane: None, provider_id: None }` 并顺延 deadline）。
  - [ ] 接入 `update::tick`；`next_deadline` 纳入该时刻。
  - [ ] 工作区 `event/mod.rs` 与 `event/standalone.rs` 启动时首次 push 后设置首 deadline。
- [ ] `src/event/chat/connect.rs`：防止并发刷新重叠（in-flight 标记/与手动刷新互斥；若已有保护则复用）；失败静默日志，不弹 Toast。
- [ ] 单测：到点触发一次、顺延、no-op、next_deadline、静默失败。

### 1.4 静态兜底目录与脚本

- [ ] 升级 `scripts/sync_builtin_presets.py`：从 opencode-v2 `snapshot.txt` 同步内置 30 家模型清单、reasoning effort/toggle/budget/default 与 pricing/variants 到 `src/config/ai/presets_catalog.json`（保持 `i/n/l/m/v/d/p` 结构）。
- [ ] 重新生成 `presets_catalog.json`，确保含 `gemini-4-neon`（`low/medium/high/xhigh`）、DeepSeek 无 `medium`。
- [ ] 补/更新静态目录测试（模型能力断言）。

---

## Phase 2：`@` Remote Item（lx 与 Prompt）

### 2.1 枚举、Tab 与状态

- [ ] `src/app/prompt/mention/types.rs`
  - [ ] `MentionTab` 新增 `Remote`；更新 `ALL`（6）、`HYBRID_ALL`（7）、`PROMPT_ALL`（5），新增 `DOCS_ALL`（4，无 Remote）、`OPENCLAW_ALL`（4，无 Remote）。
  - [ ] 更新索引/循环方法（`from_*_index`、`next*`、`prev*`）。
  - [ ] 新增 `RemoteMentionEntry { host_id, name, detail }`。
- [ ] `src/app/state/lx/panels.rs::mention_tabs`
  - [ ] AiWeb → `[Files]`；Automation → `OPENCLAW_ALL`；`mention_minimal` → `PROMPT_ALL`；Hybrid → `HYBRID_ALL`；Native → `ALL`；核对 BTW 使用含 Remote 的列表。
- [ ] `Prompt` 与 `Docs` 实例级隔离：
  - [ ] `MentionState` 增加实例级 Tab 集（默认 `PROMPT_ALL`，`state.docs` 构造时设为 `DOCS_ALL`）；`switch_tab` / `set_tab` 仅在 `self.tabs()` 内循环与校验。
  - [ ] `src/app/update/docs/editor.rs:372` 由 `MentionTab::from_prompt_index(tab)` 改为 `MentionTab::from_docs_index(tab)`。
  - [ ] 更新既有断言回归测试：`src/app/update/chat/openclaw/tests.rs:107, 1268`、`src/app/update/chat/tests/hybrid.rs:222`。
- [ ] `src/app/prompt/mention/mod.rs`：`MentionState` 新增 `remote_hosts`、`set_remote_hosts`、`filtered_remote_hosts`；补 `secondary_count`、`view`、`confirm`、`switch_tab`/`set_tab` 全部 Remote 分支。
- [ ] `src/app/state/lx/mention.rs`：`LxMention` 新增 `remote_hosts`、`set_remote_hosts`、`filtered_remote_hosts`；补 `confirm`（含 plain 模式）、`secondary_count`、`view`、`refresh_if_active` 等 Remote 分支。
- [ ] 同步入口：`src/app/update/editor.rs`、`src/app/update/pane.rs` / `popups.rs`、`src/event/mod.rs` remote 配置热重载时，将 `state.remote_config.hosts` 转 `RemoteMentionEntry` 写入 Prompt 与 lx 编辑器。
- [ ] `src/app/markdown/refer.rs`：`ReferKind` 新增 `Remote`（as_str/parse）；同步 `refer_shortcut.rs`、`src/ui/markdown.rs` token 映射。

### 2.2 UI 渲染

- [ ] `src/ui/main_content/lx/mention.rs`：`tab_label` 与 `panel_data` 支持 `MentionTab::Remote`；条目双行/单行展示 `name` + `detail`；空态 `No remote hosts configured`；鼠标 `tab_at`/`item_at` 复用动态 tabs。
- [ ] `src/ui/right_panel/prompt/panels.rs`：`MentionPanelData.tabs` 由定长数组改为 `Vec<PanelTab<'static>>`，按当前 Tab 集生成；新增 `Remote` 渲染分支与空态/过滤文案。
- [ ] `src/ui/text.rs` / `src/ui/text/remote.rs`：新增英文常量和远端历史前缀（如 `MENTION_TAB_REMOTE`、`LX_MENTION_REMOTE_EMPTY`、`USER_REF_REMOTE_PREFIX`）。
- [ ] `src/ui/main_content/lx/history/paint.rs`：补 `MessageAttachmentKind::Remote` 渲染前缀/样式；`src/chat/prepare.rs` 的 `user_references` skip 分支加入 Remote。

### 2.3 发送解析、附件与 `<remote_reference>` 注入

- [ ] `src/db/chat/attachment.rs`：`MessageAttachmentKind` 新增 `Remote`（as_str/parse 含 `"remote"`）；核对无 DB CHECK/迁移约束；补附件读写测试。
- [ ] `src/chat/prepare.rs`
  - [ ] 定义 `RemoteReferenceSnapshot`（含 `host_id/name/os/ip/username/auth_type/display_target/password`）。
  - [ ] `prepare_user_message_with_spans` 新增 `ReferKind::Remote` 分支，并通过新增包装入口（如 `prepare_user_message_with_remote` / `PrepareOptions`）透传 `&RemoteSettings`，保留旧 4 个便捷函数默认 `remote: None` 不破坏既有调用。
  - [ ] 新增 `remote_reference_blocks(attachments) -> Vec<String>` 与纯文本版 `remote_reference_blocks_from_text(text, remote) -> Vec<String>`，生成英文 `<remote_reference>` XML（`password` 非空时原样输出、空密码省略该行；不含 `private_key_path/passphrase/host_key_fingerprint`；XML 属性转义；按 host 去重）。
- [ ] 注入调用点：
  - [ ] 主会话：`src/event/chat/stream_start.rs` 调用 `remote_reference_blocks(&draft_attachments)`。
  - [ ] Steer：`src/event/chat/steer.rs` 调用 `remote_reference_blocks`。
  - [ ] BTW：`src/chat/btw.rs:190-235`（`BtwContextInput` 透传 `remote: &RemoteSettings`，由 `src/event/chat/btw/run.rs` 传入 `&state.remote_config`）。
  - [ ] Agents 追问：`src/event/chat/subagent/snapshot.rs:476-489` / `src/chat/agent/exec/subagent/context.rs::child_context` 调用 `remote_reference_blocks_from_text`。
- [ ] `src/app/state/lx/mention.rs` / Prompt confirm 插入 `@[refer-remote](host_id) `；plain 模式同样插入 marker 以保证可注入。
- [ ] 确保 AI Web 不展示/不解析 Remote；OpenClaw 不展示 Remote Tab。

---

## Phase 3：Report 历史污染修复

### 3.1 合成轮不写输入历史

- [ ] `src/app/state/lx/chat.rs`：`RequestState::Committing` 增加 `record_history: bool`；更新所有构造/匹配点。
- [ ] `src/app/update/chat/mod.rs`
  - [ ] 普通用户 `try_send_internal` 传 `record_history: true`。
  - [ ] 新增 `try_send_synthetic` / `try_send_synthetic_with_prebuilt_attachments`（或内部参数），设置 `record_history: false`；保持普通 `try_send*` 外部签名兼容。
  - [ ] `on_turn_committed` 读取冻结 `record_history`，为 false 时跳过 `record_main_history`（保留取消 recap、清草稿、message 展示等其它逻辑）。
- [ ] `src/daemon/coordinator/engine.rs::handle_start_turn`
  - [ ] `req.subagent_report_json.is_some()` 时走 synthetic 入口（`record_history=false`）；普通用户轮不变。
- [ ] `src/event/chat/preview.rs` 本地 fallback：构造 `Committing` 时 `record_history: false`。
- [ ] `src/event/daemon.rs` / daemon 协议：`StartTurnResponse` 与 `DaemonClientEvent::TurnSubmitted` 透传 `record_history: bool`；`src/app/update/chat/daemon.rs:158-190` 在 `was_committing == true`（取 `local && event.record_history`）与 `was_committing == false`（SSE 先到已进 `Streaming`，取 `event.record_history`）两个分支均校验，避免竞态误写历史。
- [ ] 更新全仓库其余 `RequestState::Committing` 构造与单测点（`src/app/update/chat/steer.rs:347`、`openclaw.rs:447` 及 20+ 测试用例），按语义显式填 `record_history: true/false`。
- [ ] 确认 Agents/BTW `/report`、Web `/report`、subagent/external 自动报告链路不写 `prompt_history`（补行为回归测试，不改其语义）。

### 3.2 旧污染记录加载过滤

- [ ] `src/db/service.rs::load_prompt_history`（或 `PromptHistory` 入口）过滤 trim_start 以 `<preview-result` / `<background-result` 开头的记录，不显示旧条目；保持旧→新顺序与上限。
- [ ] `src/app/state/prompt_history.rs` 可选补 `record_entry` 双保险拒绝合成文本。
- [ ] 单测：混合旧历史过滤、正常含 `<` 的用户文本不误删、`preview-result` 带前导空白过滤、不新增 DB 迁移。

---

## Phase 4：Preview / Subagent / External 状态自动注入

### 4.1 Preview 摘要

- [ ] 新增 `src/event/chat/preview/snapshot.rs`（或 `src/event/chat/preview_snapshot.rs`）：
  - [ ] `known_preview_lines(database, session_id) -> Option<String>`：所有 `pending` + 最近一轮终态（`submitted`/`cancelled`），英文 `<previews>` 块、带 `round/format/status/note`，上限保护。
  - [ ] 单测覆盖 pending、cancelled、submitted、多条 pending、空、上限。
- [ ] `src/event/chat/stream_start.rs`：在 `runtime_summary` 中追加 preview 摘要。
- [ ] **顺序前移与借用拆分**：在 `stream_start.rs` 的 `FrozenModel::resolve` 校验成功后拆分 `state.pane_anywhere(key.pane)` 不可变借用，先计算 `bypass_cancel` 并释放借用 → 执行 DB `cancel_pending_previews_by_message` 与内存 `mark_cancelled` → 再借用 `pane` 构造 `runtime_summary` 与 `context::assemble`，保证新消息绕过 Preview 的同一轮注入 cancelled 且无借用冲突。
- [ ] 核对 `src/event/chat/steer.rs` 绕过 Preview 时同样在装配前完成取消。

### 4.2 Subagent / External 最近终态保留

- [ ] `src/event/chat/subagent/snapshot.rs::known_subagent_lines`
  - [ ] 维持现有活跃项与 `completed/failed` 展示规则，额外从 `Cancelled` 条目中保留最近 **1** 条（优先 `streams.user_stopped`，带 `stopped_by_user=true`），总条数/字节上限不变（8 / 1024B）。
  - [ ] `cancelled` 行附英文说明（closed/cancelled，不再等待/勿自动恢复或发送输入，除非用户要求）。
  - [ ] 子 agent 侧 `src/chat/agent/exec/subagent/context.rs:519` 保持不展示 `Cancelled`。
- [ ] `src/event/chat/hybrid/snapshot.rs::known_external_lines`
  - [ ] 维持现有活跃项与 `completed/failed/interrupted` 展示规则，额外保留最近 **1** 条 `Cancelled`/用户 stopped 终态并输出 `stopped_by_user=true`；上限不变（8 / 1024B）。
- [ ] `src/chat/context/turn_env.rs`：无需改算法；补测试验证同状态不变不注入、变化只发一份最新完整 `<runtime_context>`、清空发 `none`。
- [ ] 单测：`<previews>` 与 `<subagents>/<external_agents>` 合并后 `build_turn_context_delta` 差量行为；取消后下一轮请求包含正确状态；多次变化合并覆盖旧值。

---

## Phase 5：验证与收尾

- [ ] `rtk cargo fmt`（检查无格式 diff）。
- [ ] `rtk cargo clippy --all-targets -- -D warnings`。
- [ ] 按影响范围运行测试：`rtk cargo test --lib` + 受影响模块测试（`config::ai`、`chat::transport::google`、`event::chat`、`app::update::chat`、`ui::main_content::lx`、`ui::right_panel::prompt`、`db`、`daemon`）。
- [ ] 提交前全量 `rtk cargo test`。
- [ ] 更新 `design.md` 状态为已实现（或在 `review.md` 记录差异/审查结果）；补充实际测试验证记录。
- [ ] 检查无 `unwrap()`/`expect()` 进入生产代码、无中文模型可见文案、无 stdout 调试输出、单文件行数红线。
- [x] 向用户汇报：已完成项、验证结果、风险（尤其 Remote 明文密码落库/注入模型上下文、模型目录覆盖用户内置模型手工编辑）、需用户 `cargo run` 手工确认的 TUI/设置页交互项。

---

## Phase 6：后续增量收敛、UI 打磨与 Code Review 修复

- [x] **DB v53 & v54**：`v53_remote_attachment.rs` 放行 `'remote'` 附件；`v54` 新增 `agent_context_injection` 表支持轮中内联与空闲独立持久化，补齐 `/rewind` 与 `/fork` 同步。
- [x] **设置与独立 `lx` 补齐**：`parse_ai_with_connect` 失效 `default_model` 清洗；独立 `lx` 启动加载 `remote.json` 并同步全部 `@` 入口；`@[refer-*]` 全类型差异化高亮色。
- [x] **状态注入收敛与即时落卡**：剔除 Agent 主动 `close` 与 `submitted` Preview 冗余终态；保留全部 `stopped_by_user=true`；主 Agent 工作中工具边界内联注入 + 轮末兜底落卡；空闲态立即落卡并原位合并；`<turn_aborted>` 附带被打断在途工具名清单。
- [x] **`◆ Context injected` 卡片与 `RecapRunning`**：单行菱形折叠卡（`Preview`/`Subagent`/`External`/`N updates`、整卡点击切换）、按事件键逐行去重、Daemon 实时同步；`RecapRunning` 菱形加载闪烁修复。
- [x] **3 路并行 Code Review 与 P0–P2 全量修复**：输出 [`review.md`](./review.md) 并修复 P0-1~P0-3、P1-1~P1-5、P2-1~P2-3 共 11 项问题。

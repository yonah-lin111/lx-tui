# lx 首页左右键切 Agent、Hybrid `@External` 模型/思考等级选择器与用户消息 `@` Tag 展示设计方案

> 任务目录：`docs/feature/lx-home-nav-hybrid-model-and-mention-tags/`
> 状态：已实现、完成评审修复并合并至 `dev`（见同目录 `review.md` 与 `task.md`）

---

## 1. 背景与目标

本次特性在 `src/ui/main_content/lx/` 及对应的状态、事件、ACP 协议、提示词与持久化链路中完成以下核心能力与缺陷修复：

1. **需求 1（lx 首页空输入框左右键切 Agent）**
   - 在 lx 首页且输入框为空时，使用键盘 `←` / `→` 双向首尾循环切换 4 个 Agent 入口（`Native ↔ Hybrid ↔ Automation ↔ AiWeb`），并保留现有 `Tab` 键切换。
2. **需求 2（Hybrid `@External` 模型/思考等级两级选择器与默认模型探测）**
   - 不启动 `opencode acp` 实例即可通过后台只读探测获取默认模型、可用模型列表与思考等级（`variants`）；
   - `@External` 二级选择器提供 Subagent 风格的 `> ` 单行搜索框（带硬件光标与完整编辑/粘贴隔离）、模糊匹配与自定义模型输入，并支持两级选择（`Models` → `Variants`）；
   - 区分首次未配置默认模型（`Enter` 自动打开选择器并保存至 `config/hybrid.json`）与已配置默认模型/活跃实例（`Enter` 直接插入引用，`Shift+Enter` 重新打开选择器）；
   - ACP 协议层支持将 `provider/model#effort` 拆分为 `configId="model"` 与 `configId="effort"` 两次 `session/set_config_option` 调用，并在回推 `configOptions` 时还原 `#effort`。
3. **需求 3（用户消息下方 `@<Tab>: <content>` 分色 Tag 树、`@[refer-*]` 语义增强与历史修复）**
   - DB v40 → v41 迁移补齐 `mcp` / `subagent` / `external` 三类 `@` 提及附件记录；
   - 用户消息下方统一以 `@<Tab>: <content>` 渲染，仅 `@<Tab>`（剪贴板图片为 `Image`）按 7 种独立颜色高亮，`: <content>` 保持默认前景色；
   - 补齐系统提示 `# User @ references`（`PROMPT_VERSION` 递增为 `lx-21`）、`lx-guide` 文档与轮次级 `<user_references>` XML 注入；
   - 对齐外部 Agent 手动停止的 `stopped_by_user` 反重试语义与重试次数显示；
   - 修复含 `@` 提及的消息在 `prompt_history` 中被跳过导致 `↑`/`↓` 无法召回的问题。

---

## 2. 已确认的边界决策

| 编号 | 决策项 | 最终结论 |
| :--- | :--- | :--- |
| D1 | 首页 `←` / `→` 切换范围与循环方式 | 双向首尾循环（`Native ↔ Hybrid ↔ Automation ↔ AiWeb`），保留 `Tab`；仅在 `is_home() && input.is_empty() && !shell_mode() && !chat.request.is_busy() && pending_shells.is_empty() && !has_running_shell()` 且无任何输入面板/浮层打开时触发。 |
| D2 | OpenCode 默认模型与模型/变体探测 | 零实例只读探测：默认模型优先级为 `config/hybrid.json` > `opencode.json[c]`（含 v2 对象型 `model`、`agents`/`agent` 默认代理） > `$XDG_STATE_HOME/opencode/model.json`（`~/.local/state/opencode/model.json`）`recent[0]`；模型与 `variants` 优先探测 `opencode api GET /api/model`（过滤 `enabled: false`），回退 `opencode models` + `opencode.json[c]` `provider`/`providers` 变体表。 |
| D3 | `@External` 交互与作用域 | 首次无 `hybrid.json` 配置（`!has_configured_default`）按 `Enter` 自动打开模型选择器；已配置或 `ActiveRun` 按 `Enter` 直接插入引用、`Shift+Enter` 打开选择器。若模型含 `variants` 则进入二级 `Variants` 阶段（`"default"` 归一为裸模型，`Esc` 退回 `Models` 再退回 `External`）。`Catalog` 确认同时插入 `@[refer-external](<provider>:<model>) ` 并持久化至 `hybrid.json`；`ActiveRun` 确认发送 ACP 切模。 |
| D4 | ACP `model#effort` 协议适配 | `AcpClient::session_set_model` 按 `#` 拆分：先设 `configId="model"`，再按需设 `configId="effort"`（切回裸模型时若远端残余非 default effort 则补发 `effort="default"` 复位）；`parse_model_config` 同步解析 `effort`/`thought_level` 拼回 `current`。 |
| D5 | 用户消息 `@<Tab>: <content>` 标签与高亮 | 仅对 `@<Tab>`（或非 `@` 粘贴图片的 `Image`）着色，`: <content>` 保持 `Style::default()`；7 类独立色：`@File` LightGreen、`@Folder` Indexed(208)、`@Image`/`Image` LightMagenta、`@Skills` Yellow、`@MCP` Cyan、`@Subagents` LightBlue、`@External` Indexed(141)。 |
| D6 | `@[refer-*]` 模型理解与 `prompt_history` | 系统提示新增简洁 `# User @ references`（`lx-21`），主路径与 `steer::deliver` 注入 `<user_references>` XML（`Image` 使用 `label` 不暴露内部归档路径）；`prompt_history` 仅跳过无正文标记区间的剪贴板粘贴图片，保留所有内联 `@` 提及轮次。 |

---

## 3. 详细技术设计

### 3.1 需求 1：lx 首页空输入框 `←` / `→` 切换 Agent

- `src/app/state/lx.rs`：为 `LxEntry` 新增 `pub const fn prev(self) -> Self`。
- `src/app/update/pane.rs`：在 `apply_lx_input_inner` 中 `apply_editor_edit` 之前拦截 `LxInput::Left | LxInput::Right`，守卫条件覆盖 `!panel_open`、`is_home()`、`input.is_empty()`、`!shell_mode()`、`!mention_visible()`、`!refer_active()`、`slash.is_none()`、`!chat.request.is_busy()`、`chat.pending_shells.is_empty()` 与 `!chat.has_running_shell()`，统一复用 `entry::set_lx_entry(state, pane_id, next)`。

### 3.2 需求 2：Hybrid `@External` 模型/思考等级选择器与探测

1. **持久化配置（`src/config/hybrid.rs` + `src/config/hybrid/tests.rs`）**
   - `HybridSettings { default_models: BTreeMap<String, String> }` 持久化至 `~/.lx-t[-dev]/config/hybrid.json`；
   - 复用 `crate::platform::write_file_atomic` 原子写入，加载时做归一化与 `validate()`（拒绝控制字符与空白），保存时遇到损坏/IO 错误向上返回 `Err` 不静默覆写原文件。
2. **只读配置与 CLI 探测（`src/chat/hybrid/probe.rs` + `src/chat/hybrid/probe/tests.rs`）**
   - 同步只读解析 `opencode.json[c]`（带字符串字面量状态机的 JSONC 清洗，兼容字符串/对象型 `model`、`agents`/`agent`、`provider`/`providers` 及对象/数组型 `variants`）与 `model.json`；
   - 后台异步探测 `opencode api GET /api/model`（过滤 `enabled == false`，覆盖内置与自定义模型 `variants`），失败回退 `opencode models`；子进程配置独立进程组（`configure_isolated_process_group`），超时后终止进程组并收割。
3. **ACP 协议与客户端（`src/chat/hybrid/acp/{protocol,client}.rs`）**
   - `split_model_and_effort` 拆分 `provider/model#effort`（清理尾部空 `#` 并将 `#default` 归一为裸模型）；
   - `parse_model_config` 兼容 `configOptions` 与 `models` 两种形态，并合并 `id="effort"` / `category="thought_level"` 的当前值；
   - `AcpClient::session_set_model` 先设 `model` 再按需设/复位 `effort`。
4. **状态机与 UI（`src/app/state/lx/mention/{external,model,catalog}.rs`、`src/app/update/pane/external_model.rs`、`src/event/paste.rs`、`src/ui/main_content/lx/mention.rs`、`src/ui/mention.rs`、`src/ui/text/agent.rs`）**
   - `ExternalModelPickerState` 维护 `stage: ExternalModelStage::{Models, Variants}`、`filter: TextInput`、模糊匹配评分 `model_option_score` 与 `custom_model()`（拒绝空白、控制字符与 `(`/`)`）；
   - `external_models_open()` 时由 `pane/external_model.rs` 闭环消费全部键盘输入（含空列表吞键防误发），`event/paste.rs` 将剪贴板粘贴路由到 `picker.filter`；
   - 鼠标悬停仅更新 `window.set_active(index)` 不破坏滚轮视口；弹窗高度计入 `context_lines` 分隔空行以完整展示 8 条；`CatalogProbed` 到达时实时合并刷新已打开的模型面板。
5. **事件层与外部 Agent 语义（`src/event/chat/hybrid/{mod,model,lifecycle,snapshot,spawn_resume,stream,wait}.rs`、`src/event/config_reload/mod.rs`）**
   - `HybridRuntimeStore` 维护 `probed_models`、`probed_variants`、`detected_defaults`、`configured_defaults`、`user_stopped`；`DiskConfigWatcher::reload_all` 清空并重载 `configured_defaults`；
   - `model_matches` 按基础模型 ID 校验允许带 `#effort` 切换；`spawn_resume` 仅在 `session_set_model` 成功时采用请求模型，失败时回落远端实际模型；
   - `user_stopped` 仅记录已持久化被用户手动停止的实例，与 `lifecycle::interrupt` 的 `interrupted_by_user` 解耦；`wait()` 全等路径合并 `user_stopped` 记录，`<external_agents>` 快照为 `"stopped"` 赋予高优先级 `2`；
   - `RetryNotice` 统一使用 `attempt.unwrap_or(handle.retry_count)` 编号，并在流进展块与 `interrupt` 时复位 `retry_count = 0`。

### 3.3 需求 3：用户消息 `@<Tab>: <content>` 标签、`@[refer-*]` 理解与 `prompt_history`

1. **DB v40 → v41 迁移（`src/db/mod.rs`、`src/db/migration.rs`、`src/db/migration/schema/recent.rs`、`src/db/chat/attachment.rs`）**
   - `SCHEMA_VERSION` 递增为 `41`，通过 `rebuild_attachment_with_mention_kinds()` 重建 `agent_message_attachment` 并将 `CHECK` 扩展至 `('file', 'folder', 'image', 'skill', 'mcp', 'subagent', 'external')`，保留所有列、外键 `ON DELETE CASCADE` 与索引。
2. **发送准备与 `<user_references>` XML（`src/chat/prepare.rs`、`src/event/chat/{stream_start,steer}.rs`）**
   - 提取非空 `Mcp`/`Subagent`/`External` 提及为附件（`source_path: None`），跳过空/纯空白 `@[refer-*]()`；
   - `render_user_references_block` 为 `file`/`folder`/`image`/`mcp` 生成 `<user_references>` XML（`Image` 使用 `label` 避免泄露内部归档路径，去重归一末尾 `/`，`escape_xml_attr` 清洗 `\t` 与控制字符），主发送与 `steer::deliver` 均同步注入。
3. **系统提示与 `lx-guide`（`src/chat/prompt.rs`、`src/skills/assets/lx-guide/`）**
   - 新增 `# User @ references` 章节并递增 `PROMPT_VERSION` 至 `"lx-21"`；同步 `SKILL.md` 与 `references/commands-and-mentions.md`。
4. **渲染与 `prompt_history`（`src/ui/style.rs`、`src/ui/text/agent.rs`、`src/ui/main_content/lx/history/paint.rs`、`src/app/update/chat/{mod,openclaw}.rs`、`src/event/chat/steer.rs`）**
   - `draw_ref_lines` 按 `UserRefLine` 渲染 `  ├─ ` / `  └─ `，仅 `@<Tab>`（或粘贴图片 `Image`）着色，`: <content>` 使用默认色；
   - `has_non_inline_attachment` 仅拦截无正文标记区间的剪贴板粘贴图片，Native / Hybrid / Steer / Automation 均正常记录含 `@` 提及的 `prompt_history`。

---

## 4. 模块归属与影响范围

| 模块 / 文件 | 改动性质 | 说明 |
| :--- | :--- | :--- |
| `src/app/state/lx.rs`、`src/app/state.rs`、`src/app/effects.rs` | 修改 | `LxEntry::prev()`、`ExternalModelAction`、`Effect::SetExternalDefaultModel` |
| `src/app/state/lx/mention.rs` + `mention/{external,model,catalog}.rs` | 新增/修改 | `@External` 两级选择器、模糊搜索、自定义模型、目录实时同步与拆分（均 ≤ 1000 行） |
| `src/app/update/pane.rs` + `pane/{external_model,history}.rs` | 新增/修改 | 首页 `←`/`→` 守卫、模型选择器输入闭环与历史路由拆分（均 ≤ 1000 行） |
| `src/app/update/chat/{mod,stop,openclaw,hybrid}.rs` | 新增/修改 | `has_non_inline_attachment`、`stop.rs` 拆分（`mod.rs` ≤ 1000 行）、`Automation` 历史修复 |
| `src/config/hybrid.rs` + `src/config/hybrid/tests.rs` | 新增 | `HybridSettings`（`config/hybrid.json`）读写、校验与 `platform::write_file_atomic` |
| `src/chat/hybrid/{probe.rs,probe/tests.rs,adapters.rs,outcome.rs,schema.rs}` | 新增/修改 | OpenCode 只读配置与 `/api/model` 异步探测、反重试规范 |
| `src/chat/hybrid/acp/{protocol,client,tests}.rs` | 修改 | `model#effort` 拆分与复位、`parse_model_config` 兼容 `models` 与 `effort` |
| `src/event/chat/hybrid/{mod,model,lifecycle,snapshot,spawn_resume,stream,wait}.rs` | 修改 | 异步探测、持久化回滚与重载、`model#effort` 校验、`stopped_by_user` 与重试复位 |
| `src/event/config_reload/mod.rs`、`src/event/paste.rs`、`src/event/chat/{mod,stream_start,steer}.rs` | 修改 | 配置重载联动、粘贴路由至搜索框、`<user_references>` 注入与 steer 历史记录 |
| `src/db/{mod.rs,migration.rs,migration/schema/recent.rs,chat/attachment.rs}` | 修改 | DB v40 → v41 迁移、`MessageAttachmentKind` 扩展及真实升级测试 |
| `src/chat/{prepare.rs,prompt.rs}`、`src/skills/assets/lx-guide/` | 修改 | `@` 附件提取、`<user_references>` XML、`PROMPT_VERSION = "lx-21"` 与指南更新 |
| `src/ui/{style.rs,mention.rs,text/agent.rs,main_content/lx/{mention.rs,history/paint.rs}}` | 修改 | 搜索栏与 `Variants` 渲染、集中英文文案、用户消息底部 `@<Tab>` 分色标签 |

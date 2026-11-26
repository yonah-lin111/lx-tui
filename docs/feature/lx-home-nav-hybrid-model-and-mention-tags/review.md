# 功能代码评审报告（Review）：lx 首页左右键切 Agent、Hybrid `@External` 模型/思考等级选择器与用户消息 `@` Tag 展示

## 1. 评审范围与概览

- **状态**：**全部 P0–P3（18 项）已修复、验证并合并至 `dev`**（2026-11-26）
- **合并方式**：`feat/lx-home-nav-hybrid-model-and-mention-tags` 以 `--no-ff` 合并回 `dev`，唯一冲突 `src/event/paste.rs` 的测试尾部按“两侧用例全保留”解决；合并后 `cargo test` 全绿
- **评审工作区**：`.worktrees/lx-home-nav-hybrid-model-and-mention-tags`（分支 `feat/lx-home-nav-hybrid-model-and-mention-tags`，对比基线 `6b0239ef37f0f6b72a11656398a5fd24e32ddd02`）；合并完成后 worktree、分支与隔离开发库已清理
- **评审范围**：
  - 首页空输入框 `←`/`→` 双向循环切换 Agent
  - Hybrid `@External` 模型/思考等级两级选择器、模糊搜索、自定义模型输入、OpenCode 只读默认模型与 `/api/model` 探测、`config/hybrid.json` 持久化、ACP `model#effort` 拆分
  - 用户消息底部 `@<Tab>: <content>` 树形标签与 `@<Tab>` 分色高亮
  - `@[refer-*]` 系统提示 / `lx-guide` / `<user_references>` XML 注入、DB v40 → v41 迁移、`prompt_history` `@` 提及记录、外部 Agent `stopped_by_user` 语义与重试计数
  - 项目规范核查（`docs/standards/{project-directory-structure,code-writing-standards,tui-design-requirements}.md`）

### 问题优先级汇总表（P0 → P3）

| 编号 | 优先级 | 涉及文件与行号 | 关键点 | 状态 |
| :--- | :--- | :--- | :--- | :--- |
| **P0-1** | **P0** | `src/event/chat/hybrid/model.rs:70,120,252-254`<br>`src/chat/hybrid/acp/protocol.rs:247-264`<br>`src/event/chat/hybrid/stream.rs:226-249` | 活跃外部实例切换 `model#effort` 被 `model_matches` 拒绝为 `Unknown model`；`parse_model_config` 忽略 ACP `effort` 配置导致回推覆盖 `#effort` | 已修复 |
| **P0-2** | **P0** | `src/event/chat/hybrid/mod.rs:192-206`<br>`src/event/chat/hybrid/lifecycle.rs:266`<br>`src/event/chat/hybrid/wait.rs` | `hybrid_agent(action="interrupt")` 误将存活 `Idle` 实例投影为 `stopped_by_user=true`，破坏主模型防重试语义 | 已修复 |
| **P1-1** | **P1** | `src/app/update/pane.rs:334-450,631-674`<br>`src/app/state/lx/mention.rs:291-294`<br>`src/event/paste.rs:58-126` | `@External` 模型面板在空列表下泄露 `Enter`/`↑`/`↓` 到发送与历史/任务页，且全程泄露编辑器快捷键与剪贴板粘贴到主草稿 | 已修复 |
| **P1-2** | **P1** | `src/chat/hybrid/acp/client.rs:291-335`<br>`src/event/chat/hybrid/spawn_resume.rs:178-195,252-257,505-522,603-608` | `spawn`/`resume` 吞掉 `session_set_model` 失败却上报/落库虚假生效模型；切回裸模型时未复位旧 `effort` | 已修复 |
| **P1-3** | **P1** | `src/config/hybrid.rs:65-76,100-125` | `hybrid.json` 损坏/IO 失败时保存新默认模型会静默清空其余 provider 配置；加载路径跳过 `validate()` | 已修复 |
| **P1-4** | **P1** | `src/event/chat/hybrid/wait.rs:281-302`<br>`src/event/chat/hybrid/snapshot.rs:136-140,315-325` | `wait()` 省略目标时若存在其他存活实例会遗漏 `user_stopped` 实例；`<external_agents>` 快照将 `stopped` 排在最低优先级导致最先被截断 | 已修复 |
| **P1-5** | **P1** | `src/chat/hybrid/probe.rs:157-216,402-466` | `/api/model` 未过滤 `enabled: false` 模型；配置解析遗漏 OpenCode v2 对象型 `model`、`"agent"` 键与 `"providers"`/数组型 `variants` | 已修复 |
| **P2-1** | **P2** | `src/app/state/lx/mention.rs:624-640` | 鼠标悬停在 `@External` 模型/思考等级行上时误清 `viewport` 并改写 `anchor`，导致滚轮视口跳回 | 已修复 |
| **P2-2** | **P2** | `src/app/state/lx/mention/external.rs:226-238`<br>`src/app/state/lx/mention/model.rs:238-269`<br>`src/chat/hybrid/acp/protocol.rs:140-154` | 选中 `"default"` 思考等级生成 `model#default`；自定义模型含 `#variant` 触发二次拼接；自定义模型未拒空白/括号且 `split_model_and_effort` 未清理尾部空 `#` | 已修复 |
| **P2-3** | **P2** | `src/ui/main_content/lx/mention.rs:511-518` | `@External` 模型面板高度上限少算 `context_lines` 分隔空行，最多只显示 7 条而非 `MAX_POPUP_ROWS`(8) 条 | 已修复 |
| **P2-4** | **P2** | `src/event/chat/hybrid/mod.rs:338-373`<br>`src/event/config_reload/mod.rs`<br>`src/app/state/lx/mention.rs:535-551` | `configured_defaults` 缓存不随 `/new` 重载；持久化失败未回滚乐观更新的窗格目录；`CatalogProbed` 到达时未刷新已打开的模型面板 | 已修复 |
| **P2-5** | **P2** | `src/event/chat/hybrid/stream.rs:94-225,450-478`<br>`src/event/chat/hybrid/spawn_resume.rs:211-229,547-565`<br>`src/event/chat/hybrid/wait.rs:191-194` | 停止未落库 `pending_spawns` 泄漏幽灵 `user_stopped` ID 且取消后误报 `Failed`；`retry_count` 在恢复流进展/`interrupt` 时未清零；`wait` `JoinSet` `None` 存在忙轮询风险 | 已修复 |
| **P2-6** | **P2** | `src/chat/prepare.rs:411-424`<br>`src/event/chat/steer.rs:213-249`<br>`src/app/update/chat/openclaw.rs:353-411` | `<user_references>` 对 `Image` 暴露内部归档路径且未按末尾 `/` 归一去重；`steer::deliver` 漏注 `<user_references>`；`Automation` 仍因内联 `@` 跳过 `prompt_history` | 已修复 |
| **P2-7** | **P2** | `src/chat/prompt.rs:28`<br>`src/chat/prompt/tests.rs:25`<br>`src/skills/assets/lx-guide/references/commands-and-mentions.md` | 新增 `# User @ references` 系统提示章节未递增 `PROMPT_VERSION`（`lx-20` → `lx-21`）；`lx-guide` 对 `Enter`/`Shift+Enter`/`Esc` 及 `Automation` Tab 数描述与实现不符 | 已修复 |
| **P2-8** | **P2** | `src/app/update/pane.rs` (1090行)<br>`src/app/state/lx/mention.rs` (1006行)<br>`src/app/update/chat/mod.rs` (1008行)<br>`src/config/hybrid.rs`、`src/chat/hybrid/probe.rs`<br>`src/db/chat/attachment/tests.rs` | 3 个生产文件超 1000 行上限；2 个新文件测试未拆出独立 `tests.rs`；`config/hybrid.rs` 重复实现 `write_file_atomic`；缺少真实 DB v40 → v41 迁移单测 | 已修复 |
| **P3-1** | **P3** | `src/chat/prepare.rs:138-238,434-447` | 手打空/纯空白 `@[refer-*]()` 会产生空标签附件与空 UI Tag 行；`escape_xml_attr` 未清洗 `\t` 与控制字符 | 已修复 |
| **P3-2** | **P3** | `src/ui/main_content/lx/mention.rs`<br>`src/ui/mention.rs`<br>`src/app/update/pane.rs`<br>`src/ui/text/agent.rs` | 部分新增英文 UI 文案硬编码在视图与更新层，未集中到 `src/ui/text/agent.rs` | 已修复 |
| **P3-3** | **P3** | `src/app/update/pane.rs:649-666`<br>`src/chat/hybrid/probe.rs:516-567` | 首页 `←`/`→` 未守卫在途 `pending_shells` / 运行中本地 shell；`probe.rs` 子进程超时缺少进程组隔离清理 | 已修复 |

---

## 2. 逐项详细分析（关键点、错误原因与修复方案）

### P0-1：活跃外部实例切换 `model#effort` 被拒，且 `parse_model_config` 丢弃 `effort`

- **关键点**：`src/event/chat/hybrid/model.rs` 的 `model_matches`；`src/chat/hybrid/acp/protocol.rs` 的 `parse_model_config`；`src/event/chat/hybrid/stream.rs` 的 `ModelConfigUpdated`。
- **错误原因**：
  1. OpenCode ACP 上报的 `available_models` 仅包含基础模型 ID（如 `company/ds`），不含 `#<effort>` 后缀；但 `model_matches` 做 `option.value == requested` 精确匹配，导致带思考等级的切换请求在事件层直接被拦截报 `Unknown model`，根本到不了 `AcpClient::session_set_model`。
  2. `parse_model_config` 仅解析 `id == "model"` 项而忽略同级的 `id == "effort"` / `category == "thought_level"`，导致任何 `session/new`、`session/load` 或 `config_option_update` 回推都会抹掉 `#effort` 并覆盖 `handle.model` 与数据库记录。
- **修复方案**：
  1. `model_matches` 通过 `protocol::split_model_and_effort(requested).0` 提取基础模型 ID，按 `option.value == requested || option.value == base` 校验；
  2. `parse_model_config` 同步读取 `configOptions` 中 `id == "effort"` / `category == "thought_level"` 的 `currentValue`（非空且非 `"default"`），拼接为 `"{base}#{effort}"` 写入 `AcpModelConfig.current`。

---

### P0-2：`hybrid_agent(action="interrupt")` 误将存活 `Idle` 实例投影为 `stopped_by_user=true`

- **关键点**：`src/event/chat/hybrid/mod.rs` 的 `ExternalRunHandle::to_item_view`；`src/event/chat/hybrid/lifecycle.rs` 的 `interrupt`。
- **错误原因**：`lifecycle::interrupt` 会置 `handle.interrupted_by_user = true`（用于区分主动中断退出与异常退出），而 `to_item_view()` 直接将 `stopped_by_user` 绑定到 `self.interrupted_by_user`。这使得主模型调用 `action="interrupt"` 后，仍存活于 `runs` 且状态为 `idle` 的实例在 `list`/`wait` 中被标记为 `stopped_by_user=true`，触发反重试约束误判。
- **修复方案**：`to_item_view(stopped_by_user: bool)` 改为显式接收布尔值，由调用方统一从 `streams.hybrid.user_stopped.contains(&handle.agent_id)` 传入，与 `interrupted_by_user` 解耦。

---

### P1-1：`@External` 二级模型面板在空列表下泄露按键，且全程泄露编辑器快捷键与粘贴

- **关键点**：`src/app/update/pane.rs`、`src/app/state/lx/mention.rs`、`src/event/paste.rs`。
- **错误原因**：
  1. `LxMention::is_open()` 在 `external_models.is_some()` 时依赖 `self.external_model_len() > 0`；列表为空且未输入过滤词时 `mention_open()` 返回 `false`，导致 `Enter` 漏入发送路径直接发送残缺 `@` 草稿、`↓` 打开任务页、`↑` 移动草稿光标或触发历史。
  2. `pane.rs` 中 `external_models_open()` 分支未拦截 `LineStart`/`LineEnd`/`DocStart`/`DocEnd`/`Undo`/`Redo`/`Clear`/`Select*`/`Newline`，且 `event/paste.rs` 直接把剪贴板文本写入主输入框而非 `picker.filter`。
- **修复方案**：在 `pane.rs` 的 `if lx.mention().external_models_open()` 分支内闭环处理所有按键（映射 `LineStart`/`LineEnd`/`Undo`/`Redo`/`Clear` 到 `picker.filter`，空列表时吞掉 `Up`/`Down`/`Tab`/`Enter`，其余未识别键直接 `return`）；在 `src/event/paste.rs` 中当 `external_models_open()` 且处于 `Models` 阶段时将粘贴写入 `picker.filter`。

---

### P1-2：`spawn`/`resume` 吞掉切模失败却落库虚假模型；切回裸模型未复位旧 `effort`

- **关键点**：`src/chat/hybrid/acp/client.rs::session_set_model`、`src/event/chat/hybrid/spawn_resume.rs`。
- **错误原因**：
  1. `spawn_resume.rs` 吞掉 `client.session_set_model` 的 `Err`，但在 `handle_spawn_ready` / `handle_resume_ready` 中仍无条件用 `payload.model` 覆盖 `prepared.model_config.current`，导致远端实际运行默认模型而 lx 记录并展示被拒绝的模型。
  2. `acp/client.rs` 对 `"default"` 变体拼接了 `#default`，且当从带 `#effort` 模型切回无后缀裸模型时未发送 `configId="effort", value="default"` 复位思考等级。
- **修复方案**：
  1. `PreparedNewAcpSession` / `PreparedResumedAcpSession` 记录 `model_applied: bool`，仅在切模成功时回退使用 `payload.model`，失败时以 `model_config.current` 为准；
  2. `acp/client.rs::session_set_model` 对 `"default"` 变体归一化为无后缀；若未指定 `#effort` 且切模响应中包含非 `"default"` 的当前 `effort`，补发 `configId="effort", value="default"` 复位。

---

### P1-3：`config/hybrid.json` 损坏时覆写丢失原配置，加载缺少 `validate()`

- **关键点**：`src/config/hybrid.rs` 的 `load_hybrid_from` 与 `set_default_model_in`。
- **错误原因**：`set_default_model_in` 使用 `load_hybrid_from(path).unwrap_or_default()`，把 `Invalid` / `Io` 错误当成空配置直接覆写磁盘，销毁其他 provider 配置；`load_hybrid_from` 仅做 `.normalize()` 未调用 `validate()`，无法拦截手改的控制字符。
- **修复方案**：`set_default_model_in` 改为 `let mut settings = load_hybrid_from(path)?;`（缺失文件在 `load_hybrid_from` 已返回 `Ok(Default)`）；`load_hybrid_from` 归一化后执行 `validate(&normalized)?;`。

---

### P1-4：`wait()` 省略目标漏报 `user_stopped` 实例；`<external_agents>` 快照 `stopped` 优先级最低

- **关键点**：`src/event/chat/hybrid/wait.rs::collect_all_session_targets`、`src/event/chat/hybrid/snapshot.rs::status_priority`。
- **错误原因**：
  1. `collect_all_session_targets` 在 `live` 非空时提前返回，跳过 `db_records`，导致会话里同时有存活实例和刚被用户停止的实例时，省略 `targets` 的 `wait()` 漏掉 `stopped_by_user=true` 条目。
  2. `status_priority` 用 `ExternalAgentStatus::parse("stopped")` 得到 `None` → 优先级 `5`（最低），截断时最先丢失用户刚停止的实例。
- **修复方案**：`collect_all_session_targets` 将 `db_records` 中位于 `streams.hybrid.user_stopped` 的条目并入返回列表；`status_priority` 显式匹配 `"stopped"` 给予高优先级 `2`。

---

### P1-5：`probe.rs` 未过滤禁用模型且遗漏 OpenCode v2 配置形态

- **关键点**：`src/chat/hybrid/probe.rs` 的 `parse_opencode_api_models_json`、`parse_opencode_default_model_jsonc`、`parse_opencode_model_variants_jsonc`。
- **错误原因**：
  1. `parse_opencode_api_models_json` 未跳过 `enabled == false` 项，将未启用/未鉴权模型混入选择器。
  2. `opencode.json[c]` 解析未覆盖 v2 对象型 `model: { providerID, model, variant }`、`"agent"` 键以及 `"providers"` / 数组型 `variants`。
- **修复方案**：跳过 `enabled == Some(false)` 项；补充对象型 `model`、`"agent"` 键与 `"providers"`/数组型 `variants` 解析并加单测。

---

### P2-1：鼠标悬停在 `@External` 模型/思考等级条目时破坏滚轮视口

- **关键点**：`src/app/state/lx/mention.rs::set_active`。
- **错误原因**：对 `external_models` 误写 `picker.window.anchor = index; picker.window.viewport = None;`，破坏“悬停不滚动视口”不变量。
- **修复方案**：改为 `picker.window.set_active(index);`。

---

### P2-2：`"default"` 变体拼接、自定义模型含 `#` 二次拼接与非法字符校验

- **关键点**：`src/app/state/lx/mention/external.rs`、`src/app/state/lx/mention/model.rs`、`src/chat/hybrid/acp/protocol.rs`。
- **错误原因**：
  1. `confirm_external_model` 对 `"default"` 变体拼成 `"{model}#default"`；手输带 `#variant` 的自定义模型会再次进入 `Variants` 拼出双 `#`。
  2. `custom_model()` 未拒绝中间空白与 `(`/`)`，插入 `@[refer-external](...)` 时可能破坏引用解析。
  3. `split_model_and_effort` 对尾部空 `#`（如 `"provider/model#"`）未剥离 `#`。
- **修复方案**：
  1. `confirm_external_model` 在进入 `Variants` 前若选中项已显式含 `#variant` 则直接确认；`Variants` 选中 `"default"` 时返回裸 `model`；
  2. `custom_model()` 拒绝空白与 `(`/`)`；
  3. `split_model_and_effort` 在 `effort.is_empty()` 且 `!base.is_empty()` 时返回 `(base, None)`。

---

### P2-3：`@External` 模型面板高度上限少算 `context_lines` 分隔空行

- **关键点**：`src/ui/main_content/lx/mention.rs:511-518`。
- **错误原因**：`command_panel::layout` 对非空 `context_lines` 额外预留 1 行分隔空行，但 `extra_context` 只加了 `data.context_lines.len()`，导致实际最多显示 7 条候选而非 8 条。
- **修复方案**：`extra_context` 改为 `if data.context_lines.is_empty() { 0 } else { data.context_lines.len() + 1 }`。

---

### P2-4：`configured_defaults` 重载、失败回滚与打开面板实时刷新

- **关键点**：`src/event/chat/hybrid/mod.rs`、`src/event/config_reload/mod.rs`、`src/app/state/lx/mention.rs`。
- **错误原因**：
  1. `configured_defaults` 缓存后从未随 `ReloadDiskConfig` 清除；写盘失败只弹 toast 未回滚乐观更新的窗格目录。
  2. `CatalogProbed` 回投时 `set_external_catalog` 若面板已打开会提前 `return`，不更新当前弹窗里的 `options`/`variants_by_model`。
- **修复方案**：保存失败分支补调 `apply_catalog_to_state` 回滚；`ReloadDiskConfig` 清空 `configured_defaults` 并重同步目录；`set_external_catalog` 在 `external_models.is_some()` 时同步合并对应 provider 的模型与变体。

---

### P2-5：停止未落库 `pending_spawns` 清理、取消优先级、`retry_count` 复位与 `wait` `JoinSet`

- **关键点**：`src/event/chat/hybrid/{stream,spawn_resume,lifecycle,wait}.rs`。
- **错误原因**：
  1. `handle_stop_external_agents` 将未落库的 `pending_spawns` 插入永不清理的 `user_stopped`；
  2. `handle_spawn_ready`/`handle_resume_ready` 先匹配 `outcome` 报错再判断取消，导致已取消的失败任务误报 `Failed`；
  3. `handle.retry_count` 在流恢复输出（`ThoughtChunk`/`TextChunk`/`ToolCallStart`/`ToolCallUpdate`）和 `interrupt` 时未清零；
  4. `wait.rs` 中 `watchers.join_next()` 返回 `None` 时 `continue` 会导致忙轮询。
- **修复方案**：仅对已持久化实例写 `user_stopped`；`spawn_resume` 先判取消再判错误；流进展与 `interrupt` 复位 `retry_count = 0`；`watchers.join_next()` 返回 `None` 时退出循环。

---

### P2-6：`<user_references>` 路径规范、`steer::deliver` 补注与 `Automation` 历史记录

- **关键点**：`src/chat/prepare.rs`、`src/event/chat/steer.rs`、`src/app/update/chat/openclaw.rs`。
- **错误原因**：
  1. `render_user_references_block` 对 `Image` 取 `source_path` 暴露内部归档路径，且去重未归一末尾 `/`；
  2. `steer::deliver` 遗漏 `render_user_references_block(&committed.attachments)`；
  3. `openclaw.rs` 仍用 `attachment_paths.is_empty()` 跳过带内联 `@` 提及的 `prompt_history`。
- **修复方案**：`Image` 改用 `&att.label` 并对去重键 `.trim_end_matches('/')`；`steer::deliver` 补注 `<user_references>`；`openclaw.rs` 改按非内联粘贴图片判断，允许内联 `@` 提及记入 `prompt_history`。

---

### P2-7：`PROMPT_VERSION` 未递增与 `lx-guide` 文档失实

- **关键点**：`src/chat/prompt.rs`、`src/chat/prompt/tests.rs`、`src/skills/assets/lx-guide/references/commands-and-mentions.md`。
- **错误原因**：新增 `# User @ references` 章节后 `PROMPT_VERSION` 仍停留在 `"lx-20"`；`commands-and-mentions.md` 未准确区分首次 `Enter` 与已配置后 `Shift+Enter`、`Esc` 两级退回（`Variants → Models → External`）以及 `Automation` 4 Tab。
- **修复方案**：`PROMPT_VERSION` 递增为 `"lx-21"` 并同步测试；修正 `commands-and-mentions.md` 表述。

---

### P2-8：代码规范与 DB 迁移测试缺口

- **关键点**：文件行数上限（1000 行）、独立 `tests.rs`、复用 `platform::write_file_atomic`、DB v40 → v41 升级测试。
- **错误原因**：
  1. `src/app/update/pane.rs`（1090 行）、`src/app/state/lx/mention.rs`（1006 行）、`src/app/update/chat/mod.rs`（1008 行）超出 1000 行上限；
  2. `src/config/hybrid.rs` 与 `src/chat/hybrid/probe.rs` 将测试内联在生产文件末尾；
  3. `src/config/hybrid.rs` 重复实现 `write_file_atomic`（未复用 `crate::platform::write_file_atomic` 且不兼容裸相对路径与 Windows 覆盖写）；
  4. 缺少从真实 v40 旧库升级至 v41 的迁移回归测试。
- **修复方案**：拆分 3 个超限生产文件至 1000 行以内；抽离 `src/config/hybrid/tests.rs` 与 `src/chat/hybrid/probe/tests.rs`；改用 `crate::platform::write_file_atomic`；在 `src/db/chat/attachment/tests.rs` 补全 v40 → v41 真实升级回归测试。

---

### P3-1：空 `@[refer-*]()` 过滤与 `escape_xml_attr` 控制字符清洗

- **关键点**：`src/chat/prepare.rs`。
- **错误原因**：手打 `@[refer-mcp]()` / `@[refer-external](   )` 会生成空标签附件；`escape_xml_attr` 未清洗 `\t` 与其他 ASCII 控制字符。
- **修复方案**：提取 `Mcp`/`Subagent`/`External` 附件前忽略 `reference.path.trim().is_empty()`；`escape_xml_attr` 将 `\t` 与控制字符转为空格。

---

### P3-2：新增 UI 文案集中至 `src/ui/text/agent.rs`

- **关键点**：`src/ui/main_content/lx/mention.rs`、`src/ui/mention.rs`、`src/app/update/pane.rs`、`src/ui/text/agent.rs`。
- **错误原因**：部分新增英文提示文案硬编码在渲染/更新函数中。
- **修复方案**：将模型搜索占位符、自定义模型提示、空态提示、footer 提示、默认模型标签与切换 toast 模板统一迁移至 `src/ui/text/agent.rs`。

---

### P3-3：首页 `←`/`→` 守卫 `pending_shells` 与 `probe.rs` 子进程组隔离

- **关键点**：`src/app/update/pane.rs`、`src/chat/hybrid/probe.rs`。
- **错误原因**：首页 `←`/`→` 未检查 `pending_shells.is_empty() && !has_running_shell()`；`probe.rs` 超时仅杀直属子进程，未配置独立进程组。
- **修复方案**：补齐首页切换守卫；`probe.rs` 子进程使用 `crate::platform::configure_isolated_process_group` 并在超时后终止进程组并收割。

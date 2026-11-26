# 任务清单：lx 首页左右键切 Agent、Hybrid `@external` 模型修复与用户消息 `@` Tag 展示

> 关联设计文档：`docs/feature/lx-home-nav-hybrid-model-and-mention-tags/design.md`
> 执行前提：需用户审核确认 `design.md` 与本 `task.md` 后再开始编码。

---

## Phase 1：需求 1 — lx 首页空输入框左右键切换 Agent

### T1.1 扩展 `LxEntry::prev()` 并接入键盘分发
- **目标文件**：
  - `src/app/state/lx.rs`
  - `src/app/update/pane.rs`
- **关键改动**：
  1. 在 `LxEntry` 新增 `pub const fn prev(self) -> Self`，实现 `Native → AiWeb → Automation → Hybrid → Native` 反向循环。
  2. 在 `src/app/update/pane.rs::apply_lx_input_inner` 中，于 `apply_editor_edit` 之前新增 `LxInput::Left | LxInput::Right` 守卫分支：
     - 仅当 `!panel_open && lx.is_home() && lx.input.is_empty() && !lx.shell_mode() && !lx.mention_visible() && !lx.refer_active() && lx.slash.is_none() && !lx.chat.request.is_busy()` 时触发；
     - 调用 `entry::set_lx_entry(state, pane_id, next)`；
     - 保留原有 `LxInput::Tab` 分支逻辑不变。
- **验收与测试**：
  - 在 `src/app/update/` 对应测试中新增用例：
    - 首页空输入框按 `→` 依次 `Native → Hybrid → Automation → AiWeb → Native`；
    - 首页空输入框按 `←` 依次 `Native → AiWeb → Automation → Hybrid → Native`；
    - 输入任意字符后按 `←` / `→` 仅移动光标，不切换 `LxEntry`；
    - 非首页（已有消息或绑定会话）、Shell 模式、`@` 面板打开时按 `←` / `→` 不切换 `LxEntry`。

---

## Phase 2：需求 2 — Hybrid `@external` 模型设置 Bug 修复与默认模型显示

### T2.1 新增 `src/config/hybrid.rs`（lx 侧外部 Agent 默认模型持久化）
- **目标文件**：
  - `src/config/hybrid.rs`（新建）
  - `src/config/mod.rs`（导出 `pub mod hybrid;`）
- **关键改动**：
  1. 定义 `HybridSettings { default_models: BTreeMap<String, String> }`，对应 `~/.lx-t[-dev]/config/hybrid.json`。
  2. 实现 `load_hybrid` / `load_hybrid_from`、`save_hybrid` / `save_hybrid_to`、`set_default_model`（带进程互斥锁 + 临时文件原子替换 + provider ID 小写归一与非空校验）。
- **验收与测试**：
  - 单元测试：缺文件返回空默认、读写往返一致、非法空白 model 被拒绝、覆盖已有 provider 默认模型。

### T2.2 新增 `src/chat/hybrid/probe.rs` 并扩展 `ExternalAgentCatalogEntry` 与 ACP 解析
- **目标文件**：
  - `src/chat/hybrid/probe.rs`（新建）
  - `src/chat/hybrid/mod.rs`（导出）
  - `src/chat/hybrid/adapters.rs`
  - `src/chat/hybrid/acp/protocol.rs`
- **关键改动**：
  1. `ExternalAgentCatalogEntry` 增加 `default_model: Option<String>` 与 `available_models: Vec<AcpModelOption>`。
  2. `probe.rs` 实现：
     - `strip_jsonc(input: &str) -> String`（安全剥离 `//`、`/* */` 与尾逗号，不破坏字符串字面量内的 `https://` 等）；
     - `detect_opencode_default_model(cwd: Option<&Path>) -> Option<String>`（按项目级 → `~/.config/opencode/` 只读解析 `opencode.json` / `opencode.jsonc` 的顶层 `"model"`）；
     - `parse_opencode_models_output(stdout: &str) -> Vec<AcpModelOption>`（按行去重解析）；
     - `probe_provider_models_async(provider: &str, binary_path: &Path, cwd: Option<&Path>) -> ProviderProbeResult`（5s 超时执行 `<binary> models`，不阻塞事件循环）。
  3. `acp/protocol.rs::parse_model_config` 补充兼容 `models.availableModels` + `models.currentModelId` 协议形态。
- **验收与测试**：
  - 单元测试：JSONC 注释/URL/尾逗号解析、`opencode models` 输出去重解析、`parse_model_config` 兼容 `models` 字段。

### T2.3 修复 `LxMention` 二级模型选择器与默认模型联动
- **目标文件**：
  - `src/app/state/lx/mention.rs`
  - `src/app/state/lx/mention/model.rs`
  - `src/app/state/lx.rs`
  - `src/app/effects.rs`
  - `src/app/update/pane.rs`
- **关键改动**：
  1. `open_external_models()`：
     - `Catalog` 条目合并 `entry.available_models` 与活跃实例模型，若 `entry.default_model` 存在且不在列表中则置顶补入，并将 `current` 设为 `entry.default_model`；
     - `ActiveRun` 条目若自身 `available_models` 为空则回退对应 `Catalog` 的模型列表，`current` 回退 `default_model`；
     - 默认高亮 `window.active` 精准落在 `current` 对应项。
  2. 引入 `ExternalModelAction::{SwitchActiveRun, SetCatalogDefault}`，升级 `Lx::pending_external_model` 与 `drain_pending_external_model`：
     - `SetCatalogDefault` 不依赖 `session_id`，在 Hybrid 首页也可触发 `Effect::SetExternalDefaultModel`。
  3. 新增 `Effect::SetExternalDefaultModel { pane, provider, model }`。
- **验收与测试**：
  - 单元测试：零活跃实例时对 `Catalog` 条目按 Enter 能正常打开二级模型面板、默认模型高亮 `●`、选中新模型后生成 `@[refer-external](opencode:<model>) ` 且产生 `Effect::SetExternalDefaultModel`。

### T2.4 事件层异步探测、持久化处理、`spawn` 回退默认模型与 UI 展示
- **目标文件**：
  - `src/event/chat/hybrid/mod.rs`
  - `src/event/chat/hybrid/model.rs`
  - `src/event/chat/hybrid/spawn_resume.rs`
  - `src/event/mod.rs`（或 `Effect` 派发入口）
  - `src/ui/mention.rs`
- **关键改动**：
  1. `HybridRuntimeStore` 增加目录模型/默认模型缓存；`sync_catalog_to_state` 合并 `hybrid.json` 覆盖与 `opencode.json` 默认模型，并调度后台异步探测 `HybridAcpEvent::CatalogProbed`。
  2. 处理 `Effect::SetExternalDefaultModel`：写入 `hybrid.json`、更新运行时缓存并同步全部窗格目录；失败则在 `pane.lx.toast` 弹出英文 Warning Toast。
  3. `spawn_resume.rs` 中 `hybrid_agent(action="spawn")` 未显式传 `model` 时回退使用该 provider 的 `default_model`。
  4. `src/ui/mention.rs::external_agent_row`：
     - `Catalog` 已安装条目副行显示 `Ready · default: <model> · <desc>`；
     - `ActiveRun` 条目副行显示 `Active · <status> · <model> · <title>`。
- **验收与测试**：
  - UI 单测（`src/ui/main_content/lx/tests/hybrid_mention.rs`）：验证 `Catalog` 条目展示默认模型、`ActiveRun` 条目展示当前模型、二级模型面板默认高亮 `●`；
  - Update/Event 单测（`src/app/update/chat/tests/hybrid.rs`）：验证目录选模型派发 `SetExternalDefaultModel` 且更新目录默认模型。

---

## Phase 3：需求 3 — 用户消息下方统一显示 `@<Tab>: <内容>` Tag

### T3.1 数据库 v41 迁移与 `MessageAttachmentKind` 扩展
- **目标文件**：
  - `src/db/mod.rs`（`SCHEMA_VERSION = 41`）
  - `src/db/migration/schema/recent.rs`（新增 `SCHEMA_V41_ATTACHMENT` 并同步初始 schema）
  - `src/db/migration.rs`（接入 v41 迁移步骤）
  - `src/db/chat/attachment.rs`（`MessageAttachmentKind` 新增 `Mcp` / `Subagent` / `External`）
- **关键改动**：
  1. 整表重建 `agent_message_attachment`，将 `kind` CHECK 约束扩展为 `('file', 'folder', 'image', 'skill', 'mcp', 'subagent', 'external')`。
  2. `MessageAttachmentKind::as_str` / `parse` 支持 `"mcp"` / `"subagent"` / `"external"`。
  3. 核查所有 `match MessageAttachmentKind` 调用点（`context/mod.rs`、`sticky.rs`、`prepare/web.rs`、`fork.rs` 等），确保穷举无遗漏且非文件附件不触发磁盘读取或图片 GC。
- **验收与测试**：
  - DB 迁移单测：v40 升级到 v41 后既有附件完整保留、新写入 `mcp`/`subagent`/`external` 成功且 `load_attachments_by_session` 正确读回、`PRAGMA integrity_check` 通过。

### T3.2 发送准备阶段提取 `MCP` / `Subagent` / `External` 附件
- **目标文件**：
  - `src/chat/prepare.rs`
- **关键改动**：
  1. 在 `prepare_user_message` 中为 `ReferKind::Mcp`、`ReferKind::Subagent`、`ReferKind::External` 生成对应的 `MessageAttachmentInput`（`marker_start`/`marker_end` 记录原文范围，`source_path: None`，`label` 设为简洁可读名，如 `codegraph`、`explorer`、`opencode:gpt-5`）。
  2. 保持正文原文与既有 `<external_agent_reference>` / MCP / Subagent 引导块生成逻辑不变。
- **验收与测试**：
  - `prepare.rs` 单测：验证包含 `@[refer-external](opencode:gpt-5)`、`@[refer-mcp](codegraph)`、`@[refer-subagent](explorer)`、`@src/main.rs` 的消息能正确产出全部 4 种附件元数据。

### T3.3 历史渲染统一为 `@<类型>: <内容>` 树形标签
- **目标文件**：
  - `src/ui/text/agent.rs`
  - `src/ui/main_content/lx/history/paint.rs`
  - `src/ui/main_content/lx/history/tests/user_folding.rs`
- **关键改动**：
  1. `src/ui/text/agent.rs` 更新并新增用户引用树前缀常量：
     - `@File: `、`@Folder: `、`@Image: `（粘贴图片保持 `Image: `）、`@Skills: `、`@MCP: `、`@Subagents: `、`@External: `。
  2. `UserRefLine` 记录 `from_at_mention: bool`（由 `att.marker_start.is_some()` 派生），`draw_ref_lines` 按类型输出前缀与配色。
  3. 更新 `user_folding.rs` 既有断言并新增测试：
     - 混合 `@External` + `@MCP` + `@File` 的树形输出精确匹配：
       ```text
         ├─ @External: opencode:gpt-5
         ├─ @MCP: codegraph
         └─ @File: src/main.rs
       ```
     - 重复 `@` 提及自动去重；
     - 纯粘贴图片仍按 `Image: ...` 显示且不铺用户背景色。

---

## Phase 4：验证与收尾

1. 执行受影响范围的精确校验：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 针对受影响模块运行 `cargo test`（`db::`、`config::hybrid`、`chat::hybrid`、`chat::prepare`、`app::state::lx`、`app::update`、`ui::main_content::lx`）。
2. 如存在本地开发库 `~/.lx-t-dev/db/lx.db`，按规范在副本上验证 v40 → v41 迁移（`user_version`、行数、`integrity_check`）后提示用户或按授权处理。
3. 汇总修改清单、验证结果与风险点交付用户进行 TUI 交互自检（`cargo run`）。

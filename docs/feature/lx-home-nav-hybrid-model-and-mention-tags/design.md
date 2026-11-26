# lx 首页左右键切 Agent、Hybrid `@external` 模型修复与用户消息 `@` Tag 展示设计方案

> 任务目录：`docs/feature/lx-home-nav-hybrid-model-and-mention-tags/`
> 状态：待用户审核确认（确认后再进入实现阶段）

---

## 1. 背景与目标

本次任务在 `src/ui/main_content/lx/` 及对应的状态/事件/持久化链路中完成 3 项紧密关联的交互与缺陷修复：

1. **需求 1（lx 首页空输入框左右键切 Agent）**
   - 在 lx 首页且输入框为空时，使用键盘 `←` / `→` 双向首尾循环切换 4 个 Agent 入口（`Native ↔ Hybrid ↔ Automation ↔ AiWeb`），并保留现有 `Tab` 键切换。
2. **需求 2（修复 Hybrid 模式下 `@external` 无法设置模型，并显示外部默认模型）**
   - 修复未启动过外部实例时，`@` → `External` 无法打开二级模型选择器的 bug；
   - 不启动 `opencode acp` 实例即可异步探测 `opencode models` 可选模型列表与 `~/.config/opencode/opencode.json`（JSONC）默认模型；
   - 在 `@` → `External` 列表与二级模型面板中展示默认/当前模型；
   - 在目录条目选择模型时，同时写入本次引用 `@[refer-external](provider:model) ` 并在 lx 侧跨重启持久化为该外部 Agent 的默认模型（不修改用户的 `opencode.json`）。
3. **需求 3（用户消息下方统一展示 `@<Tab>: <内容>` Tag 树）**
   - 补齐 `MCP`、`Subagent`、`External` 三类目前在发送准备阶段被跳过的 `@` 提及附件记录；
   - 将用户消息下方所有 `@` 提及统一渲染为带 `@` 命令顶部 Tab 名的树形标签格式，例如：
     ```text
     > 帮我用 @[refer-external](opencode:gpt-5) 配合 @[refer-mcp](codegraph) 查一下 @src/main.rs
       ├─ @External: opencode:gpt-5
       ├─ @MCP: codegraph
       └─ @File: src/main.rs
     ```

---

## 2. 已确认的边界决策（Grill Me 收口）

| 编号 | 决策项 | 已确认结论 |
| :--- | :--- | :--- |
| D1 | 首页 `←` / `→` 切换范围与循环方式 | 双向**首尾循环**（`Native ← AiWeb`、`AiWeb → Native`），保留 `Tab` 切换；仅在 `is_home() && input.is_empty() && !shell_mode() && !chat.request.is_busy()` 且无任何输入面板/浮层打开时触发。 |
| D2 | `@external` 模型获取是否依赖已启动实例 | **不依赖**启动 `opencode acp` 实例；通过后台异步探测 `opencode models`（实测 ~90ms）+ 只读解析 `opencode.json` / `opencode.jsonc` 获取默认模型并缓存。 |
| D3 | 目录条目设置模型的作用范围 | **同时生效**：既写入本次输入框引用 `@[refer-external](opencode:<model>) `，又更新 lx 侧记住的该外部 Agent 默认模型（不回写 `opencode.json`）。活跃实例仍走实时 ACP `SetExternalAgentModel`。 |
| D4 | lx 侧外部默认模型持久化 | 跨重启持久化至 `~/.lx-t[-dev]/config/hybrid.json`（遵循 `config/openclaw.json` 同款独立配置文件模式），未设置时回退外部 Agent 自身配置默认模型。 |
| D5 | 用户消息下方 `@` Tag 范围与格式 | 补齐 `MCP` / `Subagent` / `External`，所有 `@` 提及在用户消息下方统一按 `@<类型>: <内容>` 格式渲染（显示 `@` 命令顶部 Tab 名），正文仍保留原文本。 |

---

## 3. 详细技术设计

### 3.1 需求 1：lx 首页空输入框 `←` / `→` 切换 Agent

#### 3.1.1 现状分析
- `src/app/state/lx.rs`：
  - `LxEntry::ALL = [Native, Hybrid, Automation, AiWeb]`，已有 `next(self)`，缺少 `prev(self)`。
  - `Lx::is_home(&self)` 判定无会话、无历史、非加载中且无 `task` / `approvals` / `ask` 接管。
- `src/app/update/pane.rs`：
  - `LxInput::Tab`（L638-653）在 `!shell_mode() && is_home() && !mention_visible() && !chat.request.is_busy()` 时调用 `entry::set_lx_entry(state, pane_id, next)`。
  - `LxInput::Left` / `LxInput::Right` 当前直接落入 L576 `apply_editor_edit(lx, command)` → `lx.move_left()` / `lx.move_right()`，在空输入框下是无副作用空操作。

#### 3.1.2 核心改动与关键代码

1. **`src/app/state/lx.rs`：为 `LxEntry` 新增 `prev(self)`**
```rust
impl LxEntry {
    /// 首页 `←` 循环切换到上一个模式（`Native → AiWeb → Automation → Hybrid → Native`）。
    pub const fn prev(self) -> Self {
        match self {
            Self::Native => Self::AiWeb,
            Self::Hybrid => Self::Native,
            Self::Automation => Self::Hybrid,
            Self::AiWeb => Self::Automation,
        }
    }
}
```

2. **`src/app/update/pane.rs`：在 `apply_editor_edit` 分支之前拦截空输入框首页 `Left` / `Right`**
- 触发守卫（必须全部满足，避免与任何面板、编辑或选区冲突）：
  - `lx.is_home()`
  - `lx.input.is_empty()`（只要输入了任意字符包括空格，立即恢复普通光标移动）
  - `!lx.shell_mode()`
  - `!lx.chat.request.is_busy()`
  - `!panel_open`（md 块面板未打开；`@` 提及面板、refer 面板、paste 面板、`/` 面板已在更上方分支消费或返回，此处额外确认无遗漏）
- 关键分发代码（置于 `apply_lx_input_inner` 中 `match command` 内、`apply_editor_edit` 之前）：
```rust
        LxInput::Left | LxInput::Right
            if !panel_open
                && lx.is_home()
                && lx.input.is_empty()
                && !lx.shell_mode()
                && !lx.mention_visible()
                && !lx.refer_active()
                && lx.slash.is_none()
                && !lx.chat.request.is_busy() =>
        {
            let next = if command == LxInput::Left {
                lx.entry.prev()
            } else {
                lx.entry.next()
            };
            entry::set_lx_entry(state, pane_id, next);
        }
```
- 复用了 `entry::set_lx_entry(state, pane_id, next)`，天然继承所有既有副作用：
  - 切换 `LxEntry` 时的状态栏刷新、OpenClaw / AI Web 上下文同步、`@` External Tab 可见性切换与布局重绘。

3. **首页提示文案检查（`src/ui/main_content/lx/brand.rs` / `src/ui/text/`）**
   - 检查首页是否展示切换提示（如 `Tab` 提示），若有则保持英文简洁或同步注明 `Tab / ←→`（不引入中文文案，遵守 AGENTS.md 规范）。

---

### 3.2 需求 2：Hybrid `@external` 模型设置 Bug 修复与默认模型显示

#### 3.2.1 根因定位
代码核实发现 3 处叠加问题导致“无法设置模型 & 不显示默认模型”：
1. **目录条目无模型列表来源**（`src/app/state/lx/mention/model.rs:51-72`）：
   - `LxMention::open_external_models()` 处理 `ExternalMentionCandidate::Catalog(entry)` 时，只遍历 `self.external_runs` 汇总 `available_models`；
   - 会话未启动过外部实例时 `self.external_runs` 为空 → `options.is_empty()` → 直接返回 `false`，无法打开二级模型选择器，退化为直接插入无模型的 `@[refer-external](opencode) `。
2. **目录条目默认模型写死为 `None`**（`src/app/state/lx/mention/model.rs:67` & `src/ui/mention.rs:224-248`）：
   - `ExternalAgentCatalogEntry` 没有 `default_model` 与 `available_models` 字段；
   - `external_agent_row` 渲染 `Catalog` 和 `ActiveRun` 副行时都未展示当前/默认模型。
3. **ACP 协议与本地探测未互补**：
   - `src/chat/hybrid/acp/protocol.rs:221` 的 `parse_model_config` 仅解析 `configOptions`；若外部 ACP Agent 在 `session/new` / `session/load` 中使用 ACP `models` 对象（`availableModels` + `currentModelId`）返回模型，也会漏解析。
   - 目录条目选择模型后，`confirm_external_model()` 只插入 `@[refer-external](provider:model) `，没有触发 lx 侧默认模型保存。

#### 3.2.2 数据模型与配置持久化

1. **新增独立配置模块 `src/config/hybrid.rs`（持久化路径 `~/.lx-t[-dev]/config/hybrid.json`）**
   - 遵循 `src/config/openclaw.rs` 同款规范：`serde_json` 序列化 + 互斥锁 + 临时文件原子替换 + 缺失文件返回默认值。
```rust
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HybridSettings {
    /// 按外部 provider ID（如 `"opencode"`）记录的 lx 侧默认模型覆盖。
    #[serde(rename = "defaultModels")]
    pub default_models: BTreeMap<String, String>,
}
```
   - 提供纯函数接口：
     - `load_hybrid() -> Result<HybridSettings, ConfigError>` / `load_hybrid_from(path: &Path)`
     - `save_hybrid(settings: &HybridSettings) -> Result<(), ConfigError>` / `save_hybrid_to(path: &Path, settings: &HybridSettings)`
     - `set_default_model(provider: &str, model: &str) -> Result<HybridSettings, ConfigError>`

2. **扩展 `ExternalAgentCatalogEntry`（`src/chat/hybrid/adapters.rs`）**
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub installed: bool,
    pub command: Option<String>,
    pub binary_path: Option<PathBuf>,
    /// 生效默认模型：优先 lx 侧 `hybrid.json` 覆盖，其次外部 Agent 自身配置（如 `opencode.json`）。
    pub default_model: Option<String>,
    /// 后台探测缓存的可用模型列表（如 `opencode models` 输出）。
    pub available_models: Vec<AcpModelOption>,
}
```

3. **新增只读外部配置与模型探测模块 `src/chat/hybrid/probe.rs`**
   - **JSONC 去注释解析器**（纯函数，无新 crate 依赖）：
     - 剥离 `// ...` 行注释、`/* ... */` 块注释以及尾随逗号（安全跳过双引号字符串内部的 `//` 和 `/*`），再交给 `serde_json::from_str::<Value>` 解析顶层 `"model"` 字符串。
     - 探测路径顺序（针对 `opencode`）：
       1. 项目级 `<cwd>/opencode.json` / `<cwd>/opencode.jsonc`（若提供 `cwd`）
       2. 用户级 `~/.config/opencode/opencode.json` / `~/.config/opencode/opencode.jsonc`
       3. `XDG_CONFIG_HOME/opencode/opencode.json[c]`（若环境变量已设）
     - 绝不写回任何 OpenCode 配置文件。
   - **非阻塞 CLI 模型列表探测**：
     - 对已安装的 `opencode` 适配器，在后台 `tokio::task` 执行 `<binary> models`（带 5 秒超时、stdin=null、收集 stdout 逐行去空白去重），每行映射为 `AcpModelOption { value: line, name: line, description: None }`。
     - 如果探测出的 `default_model` 非空但未出现在 `opencode models` 输出中（例如带 `#medium` 变体后缀，如 `opencode-go/deepseek-v4.1-flash#medium`），**在模型列表顶部补一条对应选项**（或把匹配项与默认项对齐），确保二级选择器打开时默认模型一定能被高亮并带 `●` 标记！

4. **增强 ACP 协议模型解析（`src/chat/hybrid/acp/protocol.rs`）**
   - `parse_model_config(result: &Value)` 在原有 `configOptions` 基础上增加回退分支：兼容 ACP `models` 对象形态：
     ```json
     {
       "models": {
         "currentModelId": "provider/model",
         "availableModels": [{ "modelId": "provider/model", "name": "...", "description": "..." }]
       }
     }
     ```
   - 这样即使 `opencode acp` 不同版本使用 `configOptions` 或 `models`，活跃实例也能完整拿到模型列表和当前模型。

#### 3.2.3 `@` 面板二级模型选择器与默认模型联动

1. **`src/app/state/lx/mention/model.rs`：`open_external_models()` 修复**
```rust
        let (agent_id, provider, current, options) = match candidate {
            ExternalMentionCandidate::ActiveRun(run) => {
                // 活跃实例优先用实例自身上报的模型列表，为空时回退目录缓存的模型列表。
                let mut options = run.available_models.clone();
                if options.is_empty()
                    && let Some(entry) = self
                        .external_catalog
                        .iter()
                        .find(|entry| entry.id.eq_ignore_ascii_case(&run.provider))
                {
                    options = entry.available_models.clone();
                }
                let current = run.model.clone().or_else(|| {
                    self.external_catalog
                        .iter()
                        .find(|entry| entry.id.eq_ignore_ascii_case(&run.provider))
                        .and_then(|entry| entry.default_model.clone())
                });
                (Some(run.agent_id.clone()), run.provider.clone(), current, options)
            }
            ExternalMentionCandidate::Catalog(entry) => {
                if !entry.installed {
                    return false;
                }
                // 合并目录探测模型 + 当前会话活跃实例上报模型（按 value 去重）。
                let mut options = entry.available_models.clone();
                for run in self
                    .external_runs
                    .iter()
                    .filter(|run| run.provider.eq_ignore_ascii_case(&entry.id))
                {
                    for option in &run.available_models {
                        if !options.iter().any(|existing| existing.value == option.value) {
                            options.push(option.clone());
                        }
                    }
                }
                // 确保 default_model 存在时一定可被高亮选中。
                if let Some(default_model) = entry.default_model.as_deref()
                    && !options.iter().any(|opt| opt.value == default_model)
                {
                    options.insert(
                        0,
                        AcpModelOption {
                            value: default_model.to_string(),
                            name: default_model.to_string(),
                            description: Some("default".to_string()),
                        },
                    );
                }
                (None, entry.id.clone(), entry.default_model.clone(), options)
            }
        };
```

2. **确认选择后的双路径副作用**
   - `ExternalModelConfirm`（`src/app/state/lx/mention.rs`）改为明确结构：
     ```rust
     pub enum ExternalModelAction {
         /// 活跃实例实时切换模型（发送 ACP `session/set_config_option`）。
         SwitchActiveRun { agent_id: String, model: String },
         /// 目录条目更新 lx 侧默认模型（持久化到 `hybrid.json` 并刷新所有窗格目录）。
         SetCatalogDefault { provider: String, model: String },
     }
     ```
   - `Lx` 上将 `pending_external_model` 升级或并列保存 `pending_external_model_action: Option<ExternalModelAction>`；
   - `src/app/update/pane.rs::drain_pending_external_model` 排空并派发：
     - `SwitchActiveRun` → `Effect::SetExternalAgentModel { pane, session_id, agent_id, model }`（保持现有逻辑，且若当前窗格未绑定会话也能在目录分支正常工作）；
     - `SetCatalogDefault` → `Effect::SetExternalDefaultModel { pane, provider, model }`（**不依赖 `session_id`**，因此在 Hybrid 首页首次 `@external` 也能正常保存默认模型！）。
   - **特别注意原有隐性 Bug**：原 `drain_pending_external_model` 在 `pane.lx.chat.session_id` 为 `None`（即首页第一条消息还没发送时）会直接 `return` 丢弃动作；新的 `SetCatalogDefault` 分支必须允许 `session_id == None` 正常派发！

3. **事件层处理与 `spawn` 默认模型生效（`src/event/chat/hybrid/`）**
   - 启动时 & 切换到 Hybrid 入口时，调用 `schedule_catalog_probe(state, streams)`：
     - 同步阶段立刻加载 `discover_catalog()` + `config::hybrid::load_hybrid()` + 读取 OpenCode JSONC 默认模型，写入 `streams.hybrid.catalog_cache` 并广播给所有窗格；
     - 异步阶段 `tokio::spawn` 跑 `probe_provider_models`（`opencode models`），完成后回投 `HybridAcpEvent::CatalogProbed { provider, models, detected_default }`，合并缓存（`hybrid.json` 优先于 `detected_default`）并更新全部窗格 `LxMention`。
   - 处理 `Effect::SetExternalDefaultModel { pane, provider, model }`：
     - 调用 `config::hybrid::set_default_model(&provider, &model)` 持久化；
     - 更新 `streams.hybrid.catalog_cache` 中对应 provider 的 `default_model = Some(model)`；
     - 同步所有窗格的 `LxMention` 目录（即时可见）；
     - 若持久化失败，在 `pane.lx.toast` 显示英文 Warning Toast。
   - `spawn_resume.rs` 中 `hybrid_agent(action="spawn")` 未显式传 `model` 参数时，自动回退读取 `streams.hybrid` 中该 provider 的 `default_model`（若由 lx 侧配置覆盖，则在 `session/new` 后自动调用 `session_set_model` 应用该模型）。

4. **UI 展示默认/当前模型（`src/ui/mention.rs`）**
   - `external_agent_row`：
     - `ActiveRun(run)`：副行展示 `Active · <status> [· <model>] [· <title>]`（有 `run.model` 时优先显示模型名）。
     - `Catalog(entry)`（已安装）：副行展示 `Ready · default: <default_model> · <description>`（无 `default_model` 时维持 `Ready · <description>`）。
   - 二级模型面板（`src/ui/main_content/lx/mention.rs:183-220`）：
     - `picker.current` 命中项继续显示 `● <model>`，其余显示 `○ <model>`；打开时高亮自动落在 `current` 所在行，用户直接再按一次 `Enter` 即沿用默认模型，输入字符模糊过滤后按 `Enter` 即切换新模型。

---

### 3.3 需求 3：用户消息下方统一显示 `@<Tab>: <内容>` Tag

#### 3.3.1 现状分析
- `src/db/chat/attachment.rs`：`MessageAttachmentKind` 目前只有 4 个变体：`File`、`Folder`、`Image`、`Skill`。
- `src/db/migration/schema/recent.rs`：`agent_message_attachment` 表的 `kind` 列有 `CHECK (kind IN ('file', 'folder', 'image', 'skill'))` 约束。
- `src/chat/prepare.rs:203-205`：`ReferKind::Mcp | ReferKind::Subagent | ReferKind::External` 被显式跳过，没有写入 `attachments`。
- `src/ui/main_content/lx/history/paint.rs:676-734`：`draw_ref_lines` 当前渲染 `  ├─ File: ...` / `  └─ Skill: ...`（无 `@` 前缀，且不支持 MCP / Subagent / External）。

#### 3.3.2 数据库迁移（DB v40 → v41）
- 核对 `src/db/mod.rs`：当前 `SCHEMA_VERSION = 40`。
- 递增为 `SCHEMA_VERSION = 41`，新增 `SCHEMA_V41_ATTACHMENT`（在 `src/db/migration/schema/recent.rs`）：
  - 与 v20 完全相同的整表重建模式（SQLite 无法 `ALTER CHECK` 约束）：
    - 在事务外 `PRAGMA foreign_keys = OFF`（对齐 v20 迁移模式，检查现有 `src/db/migration.rs` 中 v20 的实现方式保持 100% 一致）；
    - 创建 `agent_message_attachment_v41`，将 `CHECK` 扩展为：
      ```sql
      kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image', 'skill', 'mcp', 'subagent', 'external'))
      ```
    - 全量拷贝旧表数据 → `DROP TABLE agent_message_attachment` → `ALTER TABLE ... RENAME` → 重建索引 `idx_agent_message_attachment_message`。
  - 同步更新全量初始化建表脚本中 `agent_message_attachment` 的 `CHECK` 约束，使全新库直接以 v41 结构创建。
  - **执行前安全规范**：开发库升级前先在副本上验证 `user_version`、行数与 `PRAGMA integrity_check`，再迁移真实库并保留 `.v40.bak`。

#### 3.3.3 附件类型与发送提取逻辑

1. **扩展 `MessageAttachmentKind`（`src/db/chat/attachment.rs`）**
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAttachmentKind {
    File,
    Folder,
    Image,
    Skill,
    Mcp,
    Subagent,
    External,
}
```
   - `as_str` / `parse` 补齐 `"mcp"` / `"subagent"` / `"external"`。
   - **注意上下文拼装不受污染**：检查 `src/chat/context/mod.rs`、`src/chat/prepare.rs`、`src/db/chat/attachment.rs`（图片 GC `load_referenced_attachment_paths`、fork 复制等）中所有匹配 `MessageAttachmentKind` 的位置：
     - `Mcp` / `Subagent` / `External` 的 `source_path` 设为 `None`（或仅把 `label` 存入展示字段），避免被图片 GC 当成磁盘路径，也不参与文件系统读取或图片 payload 加载；
     - `from_attachments` 去重键使用 `display_target(att)`（`source_path.as_deref().unwrap_or(&att.label)`），`source_path: None` 时天然按 `label` 去重！

2. **在 `src/chat/prepare.rs` 中提取 `Mcp`、`Subagent`、`External` 附件**
```rust
            ReferKind::Mcp => {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Mcp,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::Subagent => {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Subagent,
                    label: format_subagent_tag_label(&reference.path),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::External => {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::External,
                    label: format_external_tag_label(&reference.path),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
```
   - **Label 规范化**：
     - `Mcp`：`@[refer-mcp](codegraph)` → `label = "codegraph"`
     - `Subagent`：`@[refer-subagent](explorer)` → `"explorer"`；`@[refer-subagent](sub-1a2b:explorer)` → `"sub-1a2b (explorer)"` 或保持 `"sub-1a2b:explorer"`（简短直观）
     - `External`：`@[refer-external](opencode)` → `"opencode"`；`@[refer-external](opencode:gpt-5)` → `"opencode:gpt-5"`；`@[refer-external](ext-1a2b:opencode)` → `"ext-1a2b:opencode"`
   - 同时检查 `src/chat/prepare/web.rs`（AI Web 发送路径），确保 `MessageAttachmentKind` 的穷举匹配无遗漏。

#### 3.3.4 渲染格式与颜色规范

1. **前缀文案常量（`src/ui/text/agent.rs`）**
   - 统一带上 `@` 前缀与对应类型/Tab 名（英文）：
     | `MessageAttachmentKind` | 来自 `@` 引用（`marker_start.is_some()`） | 非 `@` 粘贴草稿附件（`marker_start.is_none()`） | 前景色风格 |
     | :--- | :--- | :--- | :--- |
     | `File` | `@File: ` | `@File: ` | `style::user_ref_file()` |
     | `Folder` | `@Folder: ` | `@Folder: ` | `style::user_ref_folder()` |
     | `Image` | `@Image: ` | `Image: `（粘贴图片保持语义区分） | `style::user_ref_image()` |
     | `Skill` | `@Skills: ` | `@Skills: ` | `style::user_ref_file()`（或独立青色） |
     | `Mcp` | `@MCP: ` | `@MCP: ` | `style::chat_tool_param()` |
     | `Subagent` | `@Subagents: ` | `@Subagents: ` | `style::accent()` |
     | `External` | `@External: ` | `@External: ` | `style::chat_tool_param()` |

   > 注：`UserRefLine` 增加 `from_at_mention: bool`（由 `att.marker_start.is_some()` 派生），从而精准区分 `@` 图片引用（`@Image: foo.png`）与剪贴板粘贴图片（`Image: error.png`）；同时文件/目录/Skill/MCP/Subagent/External 均以 `@<名称>: ` 呈现，完全匹配你确认的示例：
   > ```text
   > > 帮我用 @[refer-external](opencode:gpt-5) 配合 @[refer-mcp](codegraph) 查一下 @src/main.rs
   >   ├─ @External: opencode:gpt-5
   >   ├─ @MCP: codegraph
   >   └─ @File: src/main.rs
   > ```
   > 备注：如果你希望 `Skill` / `Subagent` 用单数 `@Skill: ` / `@Subagent: `，或者粘贴图片也统一成 `@Image: `，审核时告诉我，我可以直接按你的偏好微调这 2 个常量。

2. **树连接符与背景规则（`src/ui/main_content/lx/history/paint.rs`）**
   - 保持既有视觉不变量：
     - 引用树行不铺设 `chat_user_bg`；
     - 非末项使用 `  ├─ `，末项使用 `  └─ `；
     - 同条消息内重复出现的同一 `@引用` 经 `UserRefLine::from_attachments` 去重，只显示一行；
     - 历史加载（`/resume` 或重启恢复）直接从 DB `agent_message_attachment` 读回，与实时发送渲染完全一致。

3. **置顶用户消息行（`src/ui/main_content/lx/history/sticky.rs`）与首轮标题（`src/db/chat/mod.rs`）**
   - 检查所有对 `MessageAttachmentKind` 做 `match` 的地方，确保编译期穷举安全，且 `Mcp` / `Subagent` / `External` 在置顶摘要和会话标题推导中合理展示。

---

## 4. 模块归属与影响范围

| 模块 / 文件 | 改动性质 | 说明 |
| :--- | :--- | :--- |
| `src/app/state/lx.rs` | 修改 | `LxEntry::prev()`、`Lx::pending_external_model` 升级为 `ExternalModelAction` |
| `src/app/update/pane.rs` | 修改 | 首页空输入框 `Left`/`Right` 切 `LxEntry`；`drain_pending_external_model` 支持目录默认模型派发 |
| `src/app/effects.rs` | 修改 | 新增 `Effect::SetExternalDefaultModel { pane, provider, model }` |
| `src/config/mod.rs` + `src/config/hybrid.rs` | 新增/修改 | `HybridSettings`（`~/.lx-t[-dev]/config/hybrid.json`）读写与原子保存 |
| `src/chat/hybrid/adapters.rs` | 修改 | `ExternalAgentCatalogEntry` 增加 `default_model`、`available_models` |
| `src/chat/hybrid/probe.rs` | 新增 | JSONC 解析 `opencode.json[c]` 默认模型 + 异步 `opencode models` 探测 |
| `src/chat/hybrid/acp/protocol.rs` | 修改 | `parse_model_config` 兼容 `models.availableModels` / `currentModelId` |
| `src/app/state/lx/mention.rs` + `model.rs` | 修改 | 修复 `open_external_models` 目录模型合并与默认高亮；`confirm_external_model` 返回 `ExternalModelAction` |
| `src/event/chat/hybrid/mod.rs` + `model.rs` + `spawn_resume.rs` | 修改 | 启动/切换异步探测目录模型、处理 `SetExternalDefaultModel`、`spawn` 应用默认模型 |
| `src/ui/mention.rs` | 修改 | `external_agent_row` 展示 `ActiveRun` 当前模型与 `Catalog` 默认模型 |
| `src/db/mod.rs` + `src/db/migration/` + `src/db/chat/attachment.rs` | 修改 | `SCHEMA_VERSION` 40 → 41、扩展 `MessageAttachmentKind`（`Mcp`/`Subagent`/`External`） |
| `src/chat/prepare.rs` + `src/chat/context/mod.rs` | 修改 | 提取 `Mcp`/`Subagent`/`External` 为附件记录；上下文组装安全忽略非文件附件 |
| `src/ui/text/agent.rs` + `src/ui/main_content/lx/history/paint.rs` | 修改 | 统一用户消息下方 `@<类型>: <内容>` 树形标签渲染 |

---

## 5. 风险与缓解措施

1. **SQLite v41 整表重建风险**
   - 缓解：严格复用 v20 已验证的迁移框架；写专门的 v40 → v41 迁移单测（验证旧数据保留、新 `kind` 插入成功、非法 `kind` 被 CHECK 拒绝、`PRAGMA integrity_check` 通过）；开发库操作前先在副本验证并保留 `.v40.bak`。
2. **`opencode models` 慢或环境缺失导致卡顿**
   - 缓解：探测完全在后台 `tokio::spawn` 中执行并带 5s 超时，绝不阻塞 UI 事件循环；失败静默降级（仍保留 `opencode.json` 默认模型或已有活跃实例模型）。
3. **JSONC 解析边界（含注释/尾逗号/字符串内的 `//`）**
   - 缓解：实现带字符串字面量状态机的 JSONC 清洗函数，并补充含 URL（`https://...`）、行注释、块注释、尾逗号的单测。
4. **已有用户消息树形渲染单测断言变更**
   - 缓解：`user_folding.rs` 中断言 `"  ├─ Folder: ..."` / `"  └─ File: ..."` 的历史测试需同步更新为 `"  ├─ @Folder: ..."` / `"  └─ @File: ..."`，并新增 `MCP` / `Subagent` / `External` 及去重回归测试。

# `lx` 思考等级快捷键循环、Prompt 页绑定 Todo 与后台详情追问输入历史设计

- 状态：**待审核（设计阶段，未开始编码）**
- 适用范围：`src/input/`、`src/app/actions.rs`、`src/app/state/`、`src/app/prompt/`、`src/app/markdown/`、`src/app/effects.rs`、`src/app/update/`、`src/db/`、`src/event/`、`src/ui/`
- 架构约束：
  - 保持 `app/`（纯状态与更新，无 IO）与 `ui/`（纯渲染，只读 `&AppState`，禁止 IO/改状态）边界清晰；
  - 全部用户可见英文文案与 Tooltip 集中定义在 `src/ui/text.rs`，禁止中文文案泄漏到界面；
  - 生产代码严禁 `unwrap()` / `expect()`，错误用 `Result` + `?` 传播；
  - 生产代码单文件行数上限 1000（按职责拆分子模块控制在 500 行左右）；测试严格镜像生产模块层级拆分，单测试文件控制在 1000 行以内（上限不超过 1500 行）。

---

## 1. 背景与需求目标

本次迭代同时覆盖三个紧贴日常高频操作的增强需求：

1. **需求 1（`lx` 窗格 `Ctrl+T` 循环切换模型思考等级，参考 `opencode`）**
   - 释放原 `Ctrl+T` 占用的“切换最近思考块折叠态”（`ToggleThinking`），思考块折叠仅保留鼠标点击切换；
   - 将 `Ctrl+T` 绑定为循环切换当前模型的思考档位（Native 模型按思考强度语义排序循环，同时支持 AI Web 的 `web-deepseek` / `web-gemini`；无思考档位的模型静默无操作）；
   - 复用 `finish_model_selection` 统一完成状态栏刷新、会话 DB 落库、`ai.json` 默认模型写回及时间线切换提示卡片合并，不额外弹窗 Toast。

2. **需求 2（`Prompt` 编辑区 Page 绑定 Todo Item 或聚合 Item）**
   - 每个 Prompt Page（含已入库页与内存临时页 Temp prompt）至多绑定**一个独立 Todo Item** 或**一个 Todo 聚合组（Group）**；
   - 新增 `/todo` 斜杠命令（编辑器任意非代码块位置可用）：确认后弹出二级 Todo 选择器（`TodoChooser`），支持搜索过滤、绑定/覆盖换绑，并在已绑定时于首项提供 `Unbind todo` 解绑；确认后消费命令行，不污染正文 Markdown；
   - 已保存页的绑定关系经 SQLite v36 迁移持久化到 `workspace_prompt_page`，临时提示词保存升格时自动继承；
   - 已绑定 Todo 的 Page 在底部**最底端固定显示**（参考 `recent` 分割线与高度保护规则，当 `recent` 展开时 `recent` 位于其上方）；支持 `[x]` 解绑、点击 `[ ]` 原地切换完成状态、点击文本跳转并定位到 `Todo` 标签页；Todo 完成保留展示，被删除或聚合组解散时保留失效占位以保护 `Ctrl+Z` 撤销恢复。

3. **需求 3（`lx` Subagent 与 BTW 后台详情追问输入框缓存输入历史，不持久化）**
   - 为 `TaskPage` 下 `Agents` 与 `Btw` 两个后台标签页的**详情追问输入框（`DetailComposer`）**接入纯内存输入历史（不写入数据库，进程退出即清空）；
   - 在 `AppState` 上分别维护 `agent_detail_history` 与 `btw_detail_history`（复用 `PromptHistory`，各自上限 100 条、去重置顶）；
   - 复用主 `lx` 输入框的 `HistoryBrowse` 游标与路由规则（文首 `↑` 上翻并保留草稿、文末 `↓` 下翻还原草稿、`/` 或 `@` 等面板优先、`Esc` 先退浏览再退编辑）。

---

## 2. 已确认的边界决策汇总（Grill Me 结论）

| 需求 | 决策项 | 确认方案 |
| --- | --- | --- |
| **需求 1** | **1. `Ctrl+T` 键位冲突处理** | **直接释放 `Ctrl+T`**（选 B）：不再保留快捷键折叠/展开最近思考块，思考块折叠仅保留鼠标点击切换；`Ctrl+T` 专用于循环切换模型思考等级。 |
| **需求 1** | **2. 循环范围、排序与不支持处理** | **仅循环具体思考档位 + 语义排序 + 含 AI Web**（选 A）：<br>- Native 模型对 `model.variants` 键按语义强度排序（`none`/`off` → `minimal` → `low` → `medium` → `high` → `xhigh` → `max` → 未知键按字母序兜底）；<br>- AI Web：`web-deepseek` 切换 `deepthink ↔ off`，`web-gemini` 循环 `low → medium → high`；<br>- 无思考档位（`variants` 为空或 `web-grok`）静默无操作（no-op）。 |
| **需求 1** | **3. 反馈、持久化与触发边界** | **复用 `finish_model_selection`**（选 A）：<br>- 仅在 `lx` 主输入态触发（模态浮层、`TaskPage`、`Ask`/`Approval`/`Rewind`、`/`、`@`、粘贴、md 面板打开时不触发；仅对 `Native` 与 `AiWeb` 入口生效）；<br>- 即时刷新状态栏黄字 `variant`（不弹 toast），写入会话 DB 与 `ai.json` `defaultModel`，并在有历史消息时写入可自动合并的 `ModelSwitchNoticeView`。 |
| **需求 2** | **4. `/` 命令形式与候选范围** | **新增 `/todo` 二级选择器（不写正文）**（选 A）：<br>- 在非围栏代码块任意行触发，选中 `/todo` 后弹出 `TodoChooser`，列表列出「Todo 当前选中日期 + 今天全部条目，以及其余日期未完成条目」（聚合组折叠为单一整体选项）；<br>- 已绑定时首项显示 `Unbind todo`；选新条目直接覆盖换绑；确认后删掉 `/todo` 命令行。 |
| **需求 2** | **5. 存储与 Temp Prompt 支持** | **DB v36 持久化 + 临时提示词内存支持**（选 A）：<br>- 已保存页通过 `workspace_prompt_page` 新列落库；<br>- 临时提示词页在内存中可绑定并在底部显示，调用 `SaveDraft` 保存升格入库时一并携带写入 DB。 |
| **需求 2** | **6. 底部固定栏结构、画法与共存顺序** | **最底部固定 + 树形展示 + `recent` 之上**（选 A）：<br>- 上下位置：`正文主区 → [recent 抽屉（展开时）] → 绑定 Todo 固定栏（最底）`；<br>- 外观对齐 `recent`：`├─ todo ─── [x] ─┤` 分割线 + 内容区；单条直接展示 `[ ]` + 优先级 + 文本；聚合组复用 `┌─ / ├─ / └─` 树形连线与居中唯一状态框，超长可滚动、极端矮屏保护收起以保住编辑区。 |
| **需求 2** | **7. 底部 Todo 栏交互与联动** | **完整双向交互 + 撤销安全占位**（选 A）：<br>- 点 `[x]` 解绑；点 `[ ]/[~]/[x]` 原地循环切换单条/整组状态并入库；点条目文本切至 `Todo` 标签页、切换到对应日期并选中高亮；<br>- Todo 面板完成（`done`）后保留显示 `[x]`；改名/改优先级/跨天顺延实时同步；删除或聚合组解散后显示灰色失效提示并可点 `[x]` 解绑，以便 Todo `Ctrl+Z` 撤销后自动恢复。 |
| **需求 3** | **8. 目标输入框范围** | **仅 `DetailComposer` 详情追问框**（选 A）：列表态搜索框维持 `↑`/`↓` 选条目语义，不做提交历史。 |
| **需求 3** | **9. 缓存作用域与交互规则** | **进程内按通道全局共享，不落库**（选 A）：<br>- `AppState` 维护 `agent_detail_history` 与 `btw_detail_history`（各上限 100 条、去重置顶、不写 DB）；<br>- 每个 `DetailComposer` 内部 `Lx` 的 `HistoryBrowse` 独立持有游标与草稿，完全复用主输入框规则。 |

---

## 3. 核心架构与数据流

```text
┌──────────────────────────────────────────────────────────────────────────────────────────┐
│ 模块 1：lx Ctrl+T 模型思考等级循环                                                        │
│   Key(Ctrl+T) ──► input::lx_input_key ─► LxInput::CycleThinking                          │
│     ──► update::pane::apply_lx_input（面板/浮层/TaskPage 拦截之后）                        │
│     ──► update::chat::cycle_thinking_variant(state, pane_id)                             │
│           ├─ Native: model.variants -> ordered_variant_keys() -> 下一档                   │
│           ├─ AiWeb : Gemini (low/medium/high) / Deepseek (deepthink/off) / Grok (no-op)   │
│           └─ finish_model_selection() -> 状态栏刷新 + DB + ai.json + ModelSwitchNotice    │
├──────────────────────────────────────────────────────────────────────────────────────────┤
│ 模块 2：Prompt Page 绑定 Todo                                                            │
│   存储：SQLite v36 `workspace_prompt_page(todo_binding_kind, todo_binding_id)`            │
│     ◀──► PromptPageRecord.todo_binding ◀──► PromptPage.todo_binding (Saved & Temp)       │
│   绑定：Editor `/todo` ──► SlashPanelKind::TodoChooser (绑定 / 换绑 / Unbind)             │
│     ──► flush_prompt_todo_action(state)                                                  │
│           ├─ 消费 `/todo` 命令行                                                          │
│           ├─ 更新 PromptPage.todo_binding + `prompt_resize_pending = true`               │
│           └─ Saved 页发送 Effect::SetPromptPageTodoBinding 异步写库                       │
│   解析与渲染：                                                                           │
│     state.todo.resolve_bound_todo(binding) -> ResolvedTodoBinding::{Item, Group, Missing}│
│     prompt_body_split(panel, recent_open, recent_count, bound_todo_rows)                 │
│       ├─ split.main（上）                                                                 │
│       ├─ split.recent_*（中下，若 recent_open）                                            │
│       └─ split.todo_*（最底，若 bound_todo_rows > 0）                                      │
│     event::mouse：点 `[x]` 解绑 / 点 `[ ]` 切换状态 / 点文本跳 Todo 页 / 滚轮滚动           │
├──────────────────────────────────────────────────────────────────────────────────────────┤
│ 模块 3：Subagent & BTW DetailComposer 内存输入历史                                        │
│   AppState::{agent_detail_history, btw_detail_history}: PromptHistory (纯内存，上限 100)  │
│   输入路由：                                                                              │
│     apply_agent_edit_input ──► detail_history_route(editor, &state.agent_detail_history)  │
│     btw::input::apply_input ──► detail_history_route(editor, &state.btw_detail_history)   │
│       ├─ 面板打开时跳过（`/` / `@` / 粘贴 / md）                                          │
│       ├─ ↑ (cursor == 0) / ↓ (cursor == len && browsing) -> apply_history                │
│       ├─ Esc (browsing) -> end_history_browse（不直接退出编辑态）                          │
│       └─ edits_text -> end_history_browse 后继续正常编辑                                  │
│   提交记录：                                                                              │
│     submit_agent_edit 成功提交 ──► state.agent_detail_history.record(&text) + clear      │
│     btw::events::on_accepted   ──► state.btw_detail_history.record(&event.text) + clear  │
└──────────────────────────────────────────────────────────────────────────────────────────┘
```

---

## 4. 详细技术设计与关键代码

### 4.1 需求 1：`lx` 中 `Ctrl+T` 循环切换模型思考等级

#### 关键点
1. **释放 `Ctrl+T` 旧语义**：
   - `src/app/actions.rs`：将 `LxInput::ToggleThinking` 重命名为 `LxInput::CycleThinking`。
   - `src/input/mod.rs`：`lx_input_key` 中 `(true, false, KeyCode::Char('t' | 'T'))` 映射为 `Some(LxInput::CycleThinking)`。
   - `src/app/update/chat/viewport.rs`：移除无其他调用方的 `toggle_latest_thinking`（保留供鼠标点击思考块头部的 `toggle_thinking_at`）；同步清理 `src/app/update/chat/mod.rs` 的 re-export。
   - 同步更新 `src/skills/assets/lx-guide/references/commands-and-mentions.md` 与 `docs/standards/tui-design-requirements.md` 中的快捷键说明。
2. **思考强度语义排序（解决 `BTreeMap` 字典序错乱）**：
   - `ModelConfig.variants` 是 `BTreeMap<String, Value>`，直接 `.keys()` 会按字母序产出 `["high", "low", "medium"]`（或包含 `"max"`/`"minimal"`/`"none"`/`"off"`/`"xhigh"`）。
   - 新增纯函数 `ordered_variant_keys(keys: impl IntoIterator<Item = String>) -> Vec<String>`：
     按 `(semantic_rank(key), key)` 排序：
     - `0`: `"none"` / `"off"`
     - `1`: `"minimal"`
     - `2`: `"low"`
     - `3`: `"medium"`
     - `4`: `"high"`
     - `5`: `"xhigh"`
     - `6`: `"max"`
     - `10`: `"deepthink"`（保证 DeepSeek Web 顺序为 `["deepthink", "off"]` 或按现有 `DeepseekThinkingMode::ALL` 固定顺序）
     - `u8::MAX`: 其余自定义键按字母序兜底。
   - `/model` 第二级面板 `variant_keys_for_pane` 也复用此排序函数，保证 `Ctrl+T` 与 `/model` 的档位顺序完全一致。
3. **触发守卫与状态解析**：
   - `apply_lx_input`（`src/app/update/pane.rs`）中，`task_page`、`approvals`、`ask`、`rewind`、`text_paste_panel`、`paste_panel`、`mention`、`refer`、`slash`、`panel` 均先于通用命令匹配；因此打开任何子页面、浮层或输入面板时 `Ctrl+T` 不会穿透触发。
   - 进入 `cycle_thinking_variant(state, pane_id)` 后：
     - 检查 `pane.view == PaneView::Lx`；
     - 检查 `pane.lx.entry` 仅为 `LxEntry::Native` 或 `LxEntry::AiWeb`（`Hybrid`/`Automation` 不可用入口直接 `return false`）；
     - **AiWeb 分支**：按 `pane.lx.ai_web_site` 取对应站点可选列表（`Gemini` -> `["low", "medium", "high"]`；`Deepseek` -> `["deepthink", "off"]`；`Grok` -> 空列表直接静默返回 `false`），按当前 `ai_web_config` 中的档位定位下标并取 `(idx + 1) % len`，构造当前模型 + 新 variant 的 `ModelSelection` 交给 `finish_model_selection`。
     - **Native 分支**：取 `pane.lx.chat.effective_selection(&state.models)`（无有效选择时静默返回 `false`），调用 `variant_keys_for_pane` 获取有序档位；若 `variants.is_empty()`（不支持思考的模型）静默返回 `false`；否则定位当前 `selection.variant`（缺失时先经 `normalize_selection` 或从 `0` 开始），算得下一个 `next_variant`，若与当前相同（如仅 1 个档位）则不重复写库，直接返回 `false`；否则调用 `finish_model_selection(state, pane, next_selection)`。
   - 注意：`finish_model_selection` 内部会更新 `target.lx.chat.selection`、在有历史消息时追加 `ModelSwitchNoticeView`（支持连续切换折叠合并）、发送 `Effect::SetChatSessionModel`、写回 `ai.json` `defaultModel`、更新工作区记忆并调用 `refresh_lx_status` 即时更新状态栏黄字。

#### 关键代码

```rust
// src/app/update/chat/slash.rs

/// 思考档位语义权重：从关闭/最弱递进到最强，未知键按字典序排在末尾。
fn variant_semantic_rank(key: &str) -> u8 {
    match key.to_ascii_lowercase().as_str() {
        "none" | "off" => 0,
        "minimal" => 1,
        "low" => 2,
        "medium" => 3,
        "high" => 4,
        "xhigh" => 5,
        "max" => 6,
        _ => u8::MAX,
    }
}

/// 对模型的 variants 键列表按思考深度语义排序（稳定、去重）。
pub(crate) fn ordered_variant_keys(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut list: Vec<String> = keys.into_iter().collect();
    list.sort_by(|left, right| {
        variant_semantic_rank(left)
            .cmp(&variant_semantic_rank(right))
            .then_with(|| left.cmp(right))
    });
    list.dedup();
    list
}

/// 按 `Ctrl+T` 循环切换当前窗格模型的思考档位（Native 与 AI Web 通用）。
///
/// 不支持思考或当前无可用模型时静默无操作；切换成功复用 `finish_model_selection`。
pub fn cycle_thinking_variant(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != crate::app::state::PaneView::Lx {
        return false;
    }
    let selection = match target.lx.entry {
        crate::app::state::LxEntry::AiWeb => ai_web_current_selection(&target.lx),
        crate::app::state::LxEntry::Native => target.lx.chat.effective_selection(&state.models),
        _ => return false,
    };
    let Some(selection) = selection else {
        return false;
    };
    let variants = variant_keys_for_pane(state, pane, &selection);
    if variants.is_empty() {
        return false;
    }
    let current_index = selection
        .variant
        .as_deref()
        .and_then(|current| variants.iter().position(|item| item == current));
    let next_index = match current_index {
        Some(idx) => (idx + 1) % variants.len(),
        None => 0,
    };
    let next_variant = variants[next_index].clone();
    if selection.variant.as_deref() == Some(next_variant.as_str()) {
        return false;
    }
    let next_selection = ModelSelection {
        provider: selection.provider,
        model: selection.model,
        variant: Some(next_variant),
    };
    finish_model_selection(state, pane, next_selection);
    true
}

/// 提取 AI Web 窗格当前生效的站内模型与思考档位选择。
fn ai_web_current_selection(lx: &crate::app::state::Lx) -> Option<ModelSelection> {
    use crate::app::state::AiWebSite;
    let provider = lx.ai_web_site.label().to_string();
    match lx.ai_web_site {
        AiWebSite::Gemini => Some(ModelSelection {
            provider,
            model: lx.ai_web_config.gemini_model.id().to_string(),
            variant: Some(lx.ai_web_config.gemini_thinking.id().to_string()),
        }),
        AiWebSite::Deepseek => Some(ModelSelection {
            provider,
            model: "deepseek-chat".to_string(),
            variant: Some(lx.ai_web_config.deepseek_thinking.id().to_string()),
        }),
        AiWebSite::Grok => None,
    }
}
```

---

### 4.2 需求 2：Prompt Page 绑定 Todo Item 或聚合 Item

#### 关键点 1：数据模型与数据库 v36 迁移
1. **绑定类型定义（`PromptTodoBinding`）**：
   - 定义在 `src/db/mod.rs`（或公共类型模块并被 `app::prompt` 重导出）：
     ```rust
     #[derive(Debug, Clone, PartialEq, Eq)]
     pub enum PromptTodoBinding {
         Item(String),
         Group(String),
     }
     ```
   - `PromptPageRecord`、`PromptPage`（同时覆盖 `Saved` 与 `Temp` 页）、`PromptPageDraft` 均新增字段 `pub todo_binding: Option<PromptTodoBinding>`。
   - 临时提示词通过 `SaveDraft` 升格入库时，`Database::create_prompt_with_bindings`（或扩展 `PromptPageDraft` 传入 `create_prompt`）将每一页的 `todo_binding` 一并写入 `workspace_prompt_page`。
   - Fork 页时建议保留或复制源页绑定（或新建空白页时为 `None`），`fork_prompt_page` 显式透传源页绑定。
2. **数据库迁移 v36（`SCHEMA_VERSION = 36`）**：
   - `src/db/migration/schema.rs` 新增：
     ```sql
     ALTER TABLE workspace_prompt_page
         ADD COLUMN todo_binding_kind TEXT CHECK (todo_binding_kind IN ('item', 'group'));
     ALTER TABLE workspace_prompt_page
         ADD COLUMN todo_binding_id TEXT;
     ```
   - 在 `src/db/migration.rs` 添加 `if version < 36 { self.migrate_v36_prompt_page_todo()?; }`，使用 `write_transaction()` 执行增量 `ALTER TABLE` 并更新 `PRAGMA user_version = 36`，保留旧库升级路径，不重建表。
   - **不设外键级联删除**：Todo 表允许被用户删除后通过 `Ctrl+Z` 撤销（`RestoreTodos` 会用原 `id`/`group_id` 恢复记录），且聚合组是逻辑派生概念没有独立表；因此 `todo_binding_kind`/`todo_binding_id` 不绑定 SQL 外键，由展示层实时校验。
   - 新增 `Database::set_prompt_page_todo_binding(&self, page_id: i64, binding: Option<&PromptTodoBinding>) -> Result<()>`，并更新 `list_prompts` 的 SELECT 语句读取 `pg.todo_binding_kind, pg.todo_binding_id`（需兼容列容错解码：两者均非空且合法才构造成 `Some(PromptTodoBinding)`）。
   - `Effect` 新增 `Effect::SetPromptPageTodoBinding { workspace: PathBuf, prompt_id: i64, page_id: i64, binding: Option<PromptTodoBinding> }`，并在 `src/db/service/` 中实现落库与回执（若 DB 更新失败记录日志并保持状态一致）。

#### 关键点 2：Todo 解析、候选收集与跨日联动（`TodoPanel`）
1. **全局索引解析 `TodoPanel::resolve_bound_todo(&self, binding: &PromptTodoBinding) -> ResolvedTodoBinding`**：
   - `TodoPanel` 在内存中持有 `selected_date` 的 `items: Vec<TodoRecord>` 以及其它日期归档 `other_dates: BTreeMap<String, Vec<TodoRecord>>`。
   - 查找顺序：先查 `self.items`（当前日期），未命中则遍历 `self.other_dates`：
     - `PromptTodoBinding::Item(id)`：找到首条 `record.id == *id` 即返回 `ResolvedTodoBinding::Item { date, record }`；找不到返回 `ResolvedTodoBinding::Missing`。
     - `PromptTodoBinding::Group(gid)`：在某个日期切片内收集连续共享 `record.group_id.as_deref() == Some(gid)` 的记录块；只有 `records.len() >= 2` 时返回 `ResolvedTodoBinding::Group { date, group_id, records }`；若仅剩 0 或 1 条（已拆分/解散/删除）则返回 `ResolvedTodoBinding::Missing`。
2. **`/todo` 选择器候选构建 `TodoPanel::bind_candidates(&self) -> Vec<TodoBindCandidate>`**：
   - 收集范围：
     1. 当前查看日期（`selected_date`）的全部条目与聚合组（按列表顺序）；
     2. 若 `today_date != selected_date`，追加 `today_date` 的全部条目与聚合组；
     3. 遍历 `other_dates` 中其余日期（按日期倒序），仅收集未完成条目/聚合组（`status != TodoStatus::Done`）。
   - 组折叠规则：同一日期切片中连续共享 `Some(group_id)` 且 `len >= 2` 的块合并为一个 `TodoBindCandidate::Group`，携带全部成员文本摘要、成员数、整组状态与组内最高优先级；单条为 `TodoBindCandidate::Item`。
3. **底部栏反向操作（切换状态 & 跳转定位）**：
   - `TodoPanel::cycle_bound_status(&mut self, binding: &PromptTodoBinding) -> Vec<TodoRecord>`：
     - 若绑定目标在当前 `selected_date`（`self.items`），直接调用现有 `self.cycle_status(index)`；
     - 若在 `other_dates[date]`，复用相同的整组状态切换算法（单条切换该条、聚合组全部成员同步切换 `status` 与 `completed_date`），返回所有被修改的 `TodoRecord` 供调用方发出 `Effect::SaveTodo`。
   - `TodoPanel::jump_to_bound(&mut self, binding: &PromptTodoBinding) -> Option<String>`：
     - 解析目标所在 `date` 与首个成员 `id`；
     - 若 `date != self.selected_date`，调用 `self.switch_date(&date)`；
     - 在 `self.items` 中定位 `id` 下标并 `self.select(index)`，开启 `follow_selected = true` 以便渲染时自动滚入视口。

#### 关键点 3：`/todo` 斜杠命令与 `TodoChooser` 二级选择器
1. **`SlashCommand` 与上下文扩展（`src/app/markdown/slash.rs`）**：
   - 新增 `CommandSource::Todo`（标签 `"todo"`，渲染 `[todo]`）。
   - 新增 `SlashItem::todo()`（`name: "todo"`, `preview: "Bind todo item or group"`, `insertion: SlashInsertion::TodoChooser`）。
   - 在 `slash_filter` 中：**`BlockContext::Normal` 与 `BlockContext::Template | BlockContext::Supple` 均添加 `SlashItem::todo()`**（即非围栏代码块内任意位置可用）。
   - 新增 `SlashInsertion::TodoBind(PromptTodoBinding)`、`SlashInsertion::TodoUnbind`，以及 `SlashPanelKind::TodoChooser { line: String }`（记录回显命令行 `/todo ` 以便实时过滤与关闭校验）。
2. **输入过滤与确认状态机（`Prompt` + `update::editor`）**：
   - 借鉴 `/title` 的 `PromptTitleAction` 桥接模式（因为 `Prompt` 不持有 `AppState.todo`）：
     - 在 `Prompt` 上新增 `pending_todo_action: Option<PromptTodoAction>`（`OpenChooser(SlashTrigger)` / `Bind(PromptTodoBinding)` / `Unbind` / `RefreshFilter(String)`）。
     - 当用户在第一级 `/` 面板确认 `/todo` 时，`Prompt::slash_confirm()` 回显 `/todo `（单步撤销），设置 `SlashPanelKind::TodoChooser { line: "/todo ".into() }` 并置 `pending_todo_action = Some(PromptTodoAction::OpenChooser)`。
     - `update::editor::route_slash_panel` 与 `select_slash` 在 `slash_confirm` 后立即调用 `flush_prompt_todo_action(state)`，从 `state.todo.bind_candidates()` + 当前页 `todo_binding` 填充 `TodoChooser` 条目（已绑定时第一项为 `Unbind current todo`，无可用 Todo 且未绑定时展示不可选占位行 `No todos available`）。
     - 当 `TodoChooser` 打开时：
       - 用户继续在 `/todo ` 后输入关键词（如 `/todo login`），只允许编辑当前命令行（逻辑对齐 `WorktreeChooser` 锚定校验，行起始偏移不变且前缀仍为 `/todo` 时实时按子串过滤候选；光标离开该行或删掉 `/todo` 即关闭面板）；
       - 按 `↑`/`↓` 跳过占位行移动高亮；`Esc` 关闭面板并保留文本；
       - 按 `Enter`/`Tab` 或鼠标点击某一项：
         - 消耗掉整条 `/todo ...` 命令行（从 `Prompt` 文本中移除该命令行，若该行前后有多余空行妥善收敛，作为单步撤销）；
         - 关闭面板；
         - 更新当前编辑页的 `todo_binding`（绑定新项或 `None` 解绑），已入库页发送 `Effect::SetPromptPageTodoBinding`；置 `state.prompt_resize_pending = true` 立即重算布局。

#### 关键点 4：底部固定 Todo 栏几何分割、渲染与鼠标交互
1. **几何分割（`src/app/prompt/geometry.rs`）**：
   - `PromptBodySplit` 扩展以下字段：
     ```rust
     pub todo_divider: Option<Rect>,
     pub todo_text: Option<Rect>,
     pub todo_scrollbar: Option<Rect>,
     pub todo_visible_rows: usize,
     ```
   - 更新 `prompt_body_split(panel: Rect, recent_open: bool, recent_count: usize, bound_todo_rows: usize) -> PromptBodySplit`（保留旧 3 参签名作为兼容包装或同步更新全部调用点）：
     1. 先计算最底部的 **绑定 Todo 栏**（仅当 `bound_todo_rows > 0`）：
        - 所需理想总高 = `1`（分割线） + `bound_todo_rows`；
        - 可用最大高度上限 = `body.height / 2`（且至少给上方留出 2 行编辑区 `body.height.saturating_sub(2)`）；
        - 若剩余可用高度 `< 2`（连 1 行分割线 + 1 行内容都放不下），自动压制收起底部 Todo 栏；
        - 否则在 `body` 最底部分配 `todo_height = (1 + bound_todo_rows).min(max_todo_height)`：
          - `todo_divider`：`body.bottom() - todo_height`
          - `todo_text` / `todo_scrollbar`：`todo_divider.y + 1 .. body.bottom()`；
     2. 从 `body` 扣除 `todo_height` 得到 `remaining_body`，再按现有 `recent` 半屏规则（`remaining_body.height / 2`、最低 2 条或空态 2 行）在 `remaining_body` 底部切出 `recent_divider` / `recent_text` / `recent_scrollbar`；
     3. 剩余顶部空间归 `split.main` 与 `split.main_scrollbar`。
   - 这样保证：
     - 未绑定 Todo 时，分割结果与原逻辑**100% 字节级一致**；
     - 开关 `recent` 时，绑定 Todo 固定在最底端**位置纹丝不动**，`recent` 始终贴在 Todo 分割线上方。
   - 在 `PromptPanel` 新增 `pub todo_scroll: usize`（切换页或切换绑定时归零）与 `AppState` 新增 `pub prompt_todo_hover: Option<PromptTodoHover>`（区分悬停 `[x]` / 状态框 / 条目行）及 `pub prompt_todo_scroll_drag: Option<u16>`。

2. **渲染模块（新建 `src/ui/right_panel/prompt/todo_bar.rs`）**：
   - **重要边界**：固定 Todo 栏只在 `PromptMode::Editor` 下渲染（`Tree` 与 `Pages` 视图不显示页级绑定 Todo，仅 `Editor` 视图绑定当前活跃 Page）。
   - 分割线：调用 `super::render_rule(panel, divider.y, buf, focused)`，左侧写 `" todo "`（`style::muted_on_border()`），右侧写 `"[x]"`（`style::text_on_border()`，可点击解绑）。
   - 内容区布局计算函数 `bound_todo_visual_lines(resolved: &ResolvedTodoBinding, width: u16) -> BoundTodoLayout`（纯函数，渲染与命中共用同一套行坐标计算，确保点击 `[ ]` 状态框位置零偏差）：
     - `ResolvedTodoBinding::Item { record, .. }`：复用 `todo` 列表行排版规则（`[ ]` 状态框 + `P0..P3` 徽标 + 最多 3 行折行文本）；
     - `ResolvedTodoBinding::Group { records, .. }`：逐成员渲染 `┌─ ` / `├─ ` / `└─ ` 树形前缀，仅在中间锚点成员 `(count - 1) / 2` 处画唯一 `[ ]` 状态框，仅在组内最高优先级首成员处画 `P0..P3` 徽标，各成员文本最多 2~3 行折行；
     - `ResolvedTodoBinding::Missing { .. }`：居中或左对齐渲染一行 `style::muted()` 提示 `Bound todo no longer exists`。
   - 内容溢出时在 `todo_scrollbar` 槽绘制 `▐` 拇指滚动条（风格与 `recent` / `todo` 完全一致）。

3. **事件层接入（`src/event/mouse/` & `src/app/update/prompt/`）**：
   - `press.rs`（优先级高于 `main` 文本区）：
     - 命中 `prompt_todo_close_at`（分割线 `[x]`）→ 调用 `update::unbind_current_page_todo(state)`；
     - 命中 `prompt_todo_status_at`（单条或聚合组锚点 `[ ]` 区域）→ 调用 `update::toggle_current_page_bound_todo_status(state)`；
     - 命中 `prompt_todo_body_at`（有效绑定条目正文）→ 调用 `update::jump_to_current_page_bound_todo(state)`（切至 `RightTab::Todo`、聚焦 `FocusedContainer::Todo`、切换日期并选中该项）；
     - 命中 `prompt_todo_scrollbar` → 点击跳转或开启 `prompt_todo_scroll_drag`。
   - `wheel.rs`：鼠标悬停在 `todo_text` 区域内时滚动 `panel.todo_scroll`（不穿透上方编辑器或 `recent`）。
   - `hover.rs`：悬停 `[x]` 触发 Tooltip `Unbind todo`，悬停状态框触发 `Toggle todo status`，悬停正文触发 `Jump to todo` 并铺轻量悬停底色。

#### 关键代码

```rust
// src/app/prompt/geometry.rs

/// 分割主视图、可选 `recent` 抽屉（中下）与可选绑定 Todo 固定栏（最底）。
pub fn prompt_body_split_with_todo(
    panel: Rect,
    recent_open: bool,
    recent_count: usize,
    bound_todo_rows: usize,
) -> PromptBodySplit {
    let inner = pane_inner_rect(panel);
    let body = prompt_body_rect(inner);
    if body.height == 0 {
        return suppressed_split(body);
    }

    // 1. 优先在最底部保留绑定 Todo 固定栏（需至少留出 2 行给正文或 recent）。
    let (body_above_todo, todo_divider, todo_text, todo_scrollbar, todo_visible_rows) =
        if bound_todo_rows > 0 && body.height >= 4 {
            let max_todo = (body.height / 2).min(body.height.saturating_sub(2));
            let desired = u16::try_from(bound_todo_rows.saturating_add(1)).unwrap_or(u16::MAX);
            let todo_height = desired.min(max_todo);
            if todo_height >= 2 {
                let div_y = body.bottom() - todo_height;
                let divider = Rect::new(body.x, div_y, body.width, 1);
                let content = Rect::new(body.x, div_y + 1, body.width, todo_height - 1);
                let scrollbar = (body.width >= 2)
                    .then_some(Rect::new(body.right() - 1, content.y, 1, content.height));
                let text = body_text_rect(content);
                let above = Rect {
                    height: body.height - todo_height,
                    ..body
                };
                (
                    above,
                    Some(divider),
                    Some(text),
                    scrollbar,
                    usize::from(content.height),
                )
            } else {
                (body, None, None, None, 0)
            }
        } else {
            (body, None, None, None, 0)
        };

    // 2. 在剩余区域内按原规则分配 `main` 与 `recent` 抽屉。
    let mut split = split_main_and_recent(body_above_todo, recent_open, recent_count);
    split.todo_divider = todo_divider;
    split.todo_text = todo_text;
    split.todo_scrollbar = todo_scrollbar;
    split.todo_visible_rows = todo_visible_rows;
    split
}
```

```rust
// src/db/migration/schema.rs
/// v36：Prompt Page 绑定单个 Todo 或聚合组（可空二元列，不设外键以兼容撤销恢复）。
pub(super) const SCHEMA_V36_PROMPT_PAGE_TODO: &str = r#"
ALTER TABLE workspace_prompt_page
    ADD COLUMN todo_binding_kind TEXT CHECK (todo_binding_kind IN ('item', 'group'));
ALTER TABLE workspace_prompt_page
    ADD COLUMN todo_binding_id TEXT;
"#;
```

---

### 4.3 需求 3：`lx` Subagent 与 BTW 后台详情追问输入历史（纯内存）

#### 关键点
1. **双通道纯内存历史存储**：
   - 复用现有 `PromptHistory`（`src/app/state/prompt_history.rs`，上限 `PROMPT_HISTORY_LIMIT = 100`，单条上限 `PROMPT_HISTORY_MAX_BYTES = 32 KiB`，自动 `trim`、去重置顶）。
   - 在 `AppState`（`src/app/state.rs`）新增两个不落库字段：
     - `pub agent_detail_history: PromptHistory`
     - `pub btw_detail_history: PromptHistory`
   - 不新增任何 `Effect` 或 SQLite 表，进程退出后自动丢弃；也不随 `LxBtw::clear()`（切主会话/新建会话）而销毁，保证同一进程内切换不同子 Agent、不同 BTW 问答或主会话后均可复用同类追问。
2. **复用并泛化 `history_route` 状态机**：
   - 将 `src/app/update/pane.rs` 中的 `lx_history_route` 抽取出通用核心函数：
     `pub(crate) fn history_route_for(lx: &Lx, entries: &[String], command: LxInput, escape_allowed: bool) -> LxHistoryRoute`
     - `panel_busy` 检查统一覆盖 `paste_panel`、`text_paste_panel`、`refer_active`、`mention_open`、`mention_visible`、`slash`、`panel`：任一面板打开时历史不接管方向键。
     - `LxInput::Up`：仅 `cursor == 0` 时调用 `lx.pending_history_move(entries, -1)`；
     - `LxInput::Down`：仅 `cursor == lx.input.len()` 且 `lx.history_browsing()` 时调用 `lx.pending_history_move(entries, 1)`；未处于浏览态时返回 `None`，交给各 composer 正常执行 `move_down()`（不触发 `open_task_page`）。
     - `LxInput::Escape`：若 `escape_allowed && lx.history_browsing()`，返回 `LxHistoryRoute::EndBrowse`（首按 `Esc` 只退历史浏览态、保留文本；再按 `Esc` 才调用 `leave_agent_edit` / `leave_btw_edit` 返回列表态）。
     - `edits_text(command)`：返回 `LxHistoryRoute::ClearBrowse`，先退出浏览态再执行字符输入/退格/换行等编辑。
3. **接入点（避免 borrow checker 冲突）**：
   - **Subagent（`src/app/update/pane/task_page.rs`）**：
     - `apply_agent_edit_input(state, pane, command)` 在 `apply_slash_input` 与 `apply_agent_mention_input` 之后（或直接先判 `history_route_for`——注意面板优先！因 `apply_slash_input` 和 `apply_agent_mention_input` 会优先消耗 `Up/Down/Esc`，先让面板路由处理完，未被面板消费再走 `history_route_for` 更加安全清晰，不改变现有任何面板行为！）：
       - 唯一注意：`edits_text` 命令如 `Char` 在 `/` 或 `@` 打开时也会穿透到 `edit_agent_composer` 以实时过滤面板，因此若处于 `history_browsing()` 且输入字符，只需调 `editor.end_history_browse()` 即可。
     - `submit_agent_edit(state, pane)`：在发出 `Effect::SteerSubagent` 或 `Effect::SendSubagentUserInput` 且确认成功分支后、清空 composer 前，执行：
       - `state.agent_detail_history.record(&text);`
       - `composer.editor_mut().end_history_browse();`
       - `composer.clear();`
   - **BTW（`src/app/update/chat/btw/input.rs` & `events.rs`）**：
     - `btw::input::apply_input` 在 `apply_slash_input` 与 `if panel_open { return apply_composer_panel_input(...); }` 之后、进入 `match command` 之前，调用 `history_route_for(editor, state.btw_detail_history.entries(), command, true)` 处理 `Move` / `EndBrowse` / `ClearBrowse`；
     - `btw::events::on_accepted`（`Effect::Btw` 提交确认回调）：在 `thread.composer.clear()` 前后执行：
       - `state.btw_detail_history.record(&event.text);`
       - `thread.composer.editor_mut().end_history_browse();`
       - `thread.composer.clear();`
     - 同时 `btw::events::on_accepted` 处注意 `event.text` 即真正提交的追问文本（含 `/btw prompt` 自动发起并被接受的文本），保证历史记录与真实对话严格一致；失败被拒的提交不会污染历史。

#### 关键代码

```rust
// src/app/update/pane.rs

/// 通用历史路由：供主 `Lx` 与后台详情 `DetailComposer` 共用。
///
/// 面板占用时历史一律不接管；`Up` 仅文首触发、`Down` 仅文末且浏览态触发；
/// `Esc` 仅在浏览态且允许退出浏览时先行结束浏览态。
pub(crate) fn history_route_for(
    lx: &crate::app::state::Lx,
    entries: &[String],
    command: LxInput,
    escape_allowed: bool,
) -> LxHistoryRoute {
    let panel_busy = lx.paste_panel().is_some()
        || lx.text_paste_panel().is_some()
        || lx.refer_active()
        || lx.mention_open()
        || lx.mention_visible()
        || lx.slash.is_some()
        || lx.panel.is_some();
    if panel_busy {
        return LxHistoryRoute::None;
    }
    match command {
        LxInput::Up => match lx.pending_history_move(entries, -1) {
            Some(next) => LxHistoryRoute::Move(next),
            None => LxHistoryRoute::None,
        },
        LxInput::Down => match lx.pending_history_move(entries, 1) {
            Some(next) => LxHistoryRoute::Move(next),
            None => LxHistoryRoute::None,
        },
        LxInput::Escape if escape_allowed && lx.history_browsing() => LxHistoryRoute::EndBrowse,
        command if edits_text(command) => LxHistoryRoute::ClearBrowse,
        _ => LxHistoryRoute::None,
    }
}
```

```rust
// src/app/update/pane/task_page.rs (apply_agent_edit_input 片段)
fn apply_agent_edit_input(state: &mut AppState, pane: PaneId, command: LxInput) -> bool {
    if super::super::chat::composer::apply_slash_input(state, pane, command) {
        return true;
    }
    if apply_agent_mention_input(state, pane, command) {
        return true;
    }
    let history_route = state
        .pane_anywhere(pane)
        .and_then(|target| {
            let id = target.lx.agent_edit_id()?;
            target.lx.agents.composer(id).map(|c| c.editor())
        })
        .map_or(super::LxHistoryRoute::None, |editor| {
            super::history_route_for(editor, state.agent_detail_history.entries(), command, true)
        });
    match history_route {
        super::LxHistoryRoute::Move(next) => {
            if let Some(editor) = active_agent_editor_mut(state, pane) {
                editor.apply_history(next);
            }
            return true;
        }
        super::LxHistoryRoute::EndBrowse => {
            if let Some(editor) = active_agent_editor_mut(state, pane) {
                editor.end_history_browse();
            }
            return true;
        }
        super::LxHistoryRoute::ClearBrowse => {
            if let Some(editor) = active_agent_editor_mut(state, pane) {
                editor.end_history_browse();
            }
        }
        super::LxHistoryRoute::None => {}
    }
    // ... 保持原有 Escape / Enter / StopProcess / PageUp/Down / edit_agent_composer
}
```

---

## 5. `src/ui/text.rs` 新增与修改文案清单（全英文）

1. **Prompt 底部 Todo 栏**：
   - `PROMPT_TODO_SECTION_LABEL = " todo "`
   - `PROMPT_TODO_MISSING = "Bound todo no longer exists"`
   - `PROMPT_TODO_CLOSE_TOOLTIP = "Unbind todo"`
   - `PROMPT_TODO_STATUS_TOOLTIP = "Toggle todo status"`
   - `PROMPT_TODO_JUMP_TOOLTIP = "Open in Todo tab"`
2. **`/todo` 斜杠命令与二级选择器**：
   - `SLASH_TODO_LABEL = "/todo"`
   - `SLASH_TODO_PREVIEW = "Bind todo item or group"`
   - `TODO_PANEL_TITLE = "Todo"`
   - `SLASH_TODO_UNBIND_LABEL = "Unbind current todo"`
   - `SLASH_TODO_UNBIND_PREVIEW = "Remove bound todo from this page"`
   - `SLASH_TODO_EMPTY = "No todos available"`
   - `SLASH_TODO_NO_MATCH = "No matching todos"`

---

## 6. 风险与边界处理清单

1. **数据库迁移安全**：v36 只做 `ALTER TABLE workspace_prompt_page ADD COLUMN ...` 增量加列，禁止整表重建或删列；同步检查 `src/db/tests.rs` 与 `src/db/migration/tests.rs` 中的 `SCHEMA_VERSION` 断言与旧版本升级路径。
2. **文件行数控制**：
   - `src/app/update/pane/task_page.rs` 与 `src/app/update/chat/slash.rs` 与 `src/ui/right_panel/prompt/frame.rs` 修改前先检查当前行数（若接近或超过 1000 行则顺手按职责抽子模块，如 `src/ui/right_panel/prompt/todo_bar.rs`、`src/app/update/prompt/todo_bind.rs`、`src/app/update/chat/thinking.rs`）。
3. **测试分离镜像**：
   - 新增/改动子模块时测试同步放在 `<module>/tests.rs` 或 `<module>/tests/<feature>.rs`，不向父文件堆积单体测试。
4. **`Lx::clear` 与浏览游标复位**：
   - `Lx::clear` 当前只清空文本、不自动调用 `end_history_browse()`，因此在 `submit_agent_edit` 与 `btw::events::on_accepted` 必须显式调用 `end_history_browse()`，否则清空后用户按 `↓` 会误判仍在浏览旧索引。
5. **`DetailComposer` 多行文本光标与历史边界**：
   - 多行输入时，`↑` 在非首行继续向上移动光标，只有当 `cursor == 0` 时才上翻历史；`↓` 只有当处于浏览态且 `cursor == input.len()` 时才下翻历史，否则向下移动光标，与主输入框行为一致。
6. **Prompt `Editor` 视图切换与滚动复位**：
   - 切换 Prompt Page、创建新页、或通过 `recent` 跳转时，归零 `prompt_panel.todo_scroll` 并置 `prompt_resize_pending = true`，确保底部绑定 Todo 栏高度变化时同步重算上方编辑器视口高度。

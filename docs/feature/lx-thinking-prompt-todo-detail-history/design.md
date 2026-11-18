# `lx` 思考等级快捷键循环、Prompt 页绑定 Todo 与后台详情追问输入历史设计

- 状态：**已合并到 `dev`（merge `f37a8460`）；Code Review P1–P3 缺陷全部修复，全量测试通过**
- 关联文档：`docs/feature/lx-thinking-prompt-todo-detail-history/task.md`、`docs/feature/lx-thinking-prompt-todo-detail-history/review.md`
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
   - 复用 `finish_model_selection` 统一完成状态栏刷新；其中 Native 模型同时写入会话 DB、`ai.json` `defaultModel` 及可自动合并的 `ModelSwitchNoticeView`，AI Web 仅更新内存 `ai_web_config` 并刷新状态栏（DeepSeek `off` 时状态栏隐藏 variant）。

2. **需求 2（`Prompt` 编辑区 Page 绑定 Todo Item 或聚合 Item）**
   - 每个 Prompt Page（含已入库页与内存临时页 Temp prompt）至多绑定**一个独立 Todo Item** 或**一个 Todo 聚合组（Group）**；
   - 新增 `/addTodo` 与 `/removeTodo` 斜杠命令（非代码块任意位置可用，`/removeTodo` 仅当前页已绑定时显示）：`/addTodo` 确认后弹出二级 Todo 选择器（`TodoChooser`），仅列出**今天（`today_date`）**的 Todo 条目与聚合组，支持关键词过滤与树形同款对齐展示（无日期、无 `[todo]` 标签，已绑定项以 `❯` 标记）；`/removeTodo` 直接解除当前页绑定；确认后仅清空命令行文本并保留当前空行；
   - 已保存页的绑定关系经 SQLite v36 迁移持久化到 `workspace_prompt_page`，临时提示词保存升格时自动继承；
   - 已绑定 Todo 的 Page 在底部**最底端固定显示**（`├─ todo ─── [▼] ─┤` / `[▲]` 折叠态贴底占 1 行，展开态底部内留 1 行呼吸空行；`recent` 展开时位于其上方）；支持 `[▼]`/`[▲]` 折叠展开，点击 Todo 内容区任意位置统一跳转并定位到 `Todo` 标签页（正文悬停保留轻量高亮，不弹出 Tooltip）；Todo 完成保留展示，被删除或聚合组解散后保留灰色失效占位以保护 `Ctrl+Z` 撤销恢复；同时支持 Todo 与 Page 首个闭合 `&&&` 模板块状态的双向同步。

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
| **需求 1** | **3. 反馈、持久化与触发边界** | **复用 `finish_model_selection`**（选 A）：<br>- 仅在 `lx` 主输入态触发（模态浮层、`TaskPage`、`Ask`/`Approval`/`Rewind`（含 `selected`）、`/`、`@`、粘贴、md 面板打开时不触发；仅对 `Native` 与 `AiWeb` 入口生效）；<br>- 即时刷新状态栏黄字 `variant`（不弹 toast）：Native 模型写入会话 DB、`ai.json` `defaultModel` 并在有历史消息时追加可自动合并的 `ModelSwitchNoticeView`；AI Web 仅更新内存 `ai_web_config` 并刷新状态栏（DeepSeek `off` 时状态栏隐藏 variant）。 |
| **需求 2** | **4. `/` 命令形式与候选范围** | **新增 `/addTodo` + `/removeTodo`（保留空行、今日范围）**：<br>- 在非围栏代码块任意行触发：`/addTodo` 弹出 `TodoChooser`，仅收集今天（`today_date`）的全部条目与聚合组（聚合组折叠为整体，树形 `┌─`/`└─` 展示，`>= 3` 附 muted `(+N)`，单条最多 2 行折行，已绑定项标 `❯`）；<br>- `/removeTodo` 仅当前页已绑定 Todo 时在 `/` 候选中出现，直接解除绑定；两者确认后均仅清空命令行文本、保留当前空行。 |
| **需求 2** | **5. 存储与 Temp Prompt 支持** | **DB v36 持久化 + 临时提示词内存支持**（选 A）：<br>- 已保存页通过 `workspace_prompt_page` 新列落库；<br>- 临时提示词页在内存中可绑定并在底部显示，调用 `SaveDraft` 保存升格入库时一并携带写入 DB。 |
| **需求 2** | **6. 底部固定栏结构、画法与共存顺序** | **最底部固定 + `[▼]`/`[▲]` 折叠 + 内底空行 + `recent` 之上**：<br>- 上下位置：`正文主区 → [recent 抽屉（展开时）] → 绑定 Todo 固定栏（最底）`；<br>- 分割线对齐 `recent`（左 `todo` 用 `style::border_title()`，右 `[▼]`/`[▲]` 用 `style::accent()` 贴右缘），折叠态保留 1 行分割线，展开态底部固定预留 1 行内底空行；单条直接展示 `[ ]` + 优先级 + 文本，聚合组复用 `┌─ / ├─ / └─` 树形连线与居中唯一状态框。 |
| **需求 2** | **7. 底部 Todo 栏交互与双向状态联动** | **统一跳转 + 双向 `&&&` 模板块同步 + 撤销安全占位**：<br>- 点 `[▼]`/`[▲]` 切换折叠态（Tooltip：`collapse todo` / `expand todo`）；点 Todo 内容区任意列统一跳转 `Todo` 标签页并选中对应条目（正文悬停保留选区底色，不显示 Tooltip）；<br>- 首次绑定、无块新建 `&&&` 块、以及 `Todo` 面板改状态/合并入组时，以 Todo 状态为准自动对齐页内首个闭合 `&&&` 块；非撤销类的 Page `&&&` 状态变更（`Some(old) -> Some(new)`）同步更新 Todo 并落库；删除或聚合组解散后显示灰色失效占位以便 `Ctrl+Z` 恢复。 |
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
│   绑定：Editor `/addTodo` ──► SlashPanelKind::TodoChooser (绑定 / 换绑)                      │
│         Editor `/removeTodo` ──► SlashInsertion::RemoveTodo (解除当前页绑定)             │
│     ──► flush_prompt_todo_action(state)                                                  │
│           ├─ 清空 `/addTodo` / `/removeTodo` 命令行并保留当前空行                        │
│           ├─ 更新 PromptPage.todo_binding + 同步页内首个闭合 `&&&` 块状态                 │
│           └─ Saved 页发送 Effect::SetPromptPageTodoBinding 异步写库（同 repo_key 同步）  │
│   解析与渲染：                                                                           │
│     state.todo.resolve_bound_todo(binding) -> ResolvedTodoBinding::{Item, Group, Missing}│
│     prompt_body_split_with_todo(panel, recent_open, recent_count, bound_rows, collapsed) │
│       ├─ split.main（上）                                                                 │
│       ├─ split.recent_*（中下，若 recent_open）                                            │
│       └─ split.todo_*（最底：折叠 1 行分割线；展开含 1 行内底空行）                        │
│     event::mouse：点 `[▼]`/`[▲]` 折叠展开 / 点正文任一列跳 Todo 页 / 滚轮滚动           │
│     双向同步：Todo 状态变更/入组 ──► sync_all_bound_pages_from_todos（按 repo_key 去重） │
│               Page `&&&` 状态变更（非 Undo/Redo） ──► set_bound_status + Effect::SaveTodo│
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
   - 新增纯函数 `ordered_variant_keys(keys: impl IntoIterator<Item = String>) -> Vec<String>`（位于 `src/app/update/chat/thinking.rs`）：
     按 `(semantic_rank(key), key.to_ascii_lowercase(), key)` 排序：
     - `0`: `"none"` / `"off"`
     - `1`: `"minimal"`
     - `2`: `"low"`
     - `3`: `"medium"`
     - `4`: `"high"`
     - `5`: `"xhigh"`
     - `6`: `"max"`
     - `u8::MAX`: 其余自定义键按大小写无关字典序兜底（同小写序再按原字节序）。
   - `/model` 第二级面板 `variant_keys_for_pane` 也复用此排序函数；AI Web 在 `variant_keys_for_pane` 中直接按各站点定义顺序返回（如 DeepSeek 为 `["deepthink", "off"]`、Gemini 为 `["low", "medium", "high"]`），保证 `Ctrl+T` 与 `/model` 的档位顺序完全一致。
3. **触发守卫与状态解析**：
   - `apply_lx_input`（`src/app/update/pane.rs`）中，`task_page`、`approvals`、`ask`、`rewind`、`text_paste_panel`、`paste_panel`、`mention`、`refer`、`slash`、`panel` 均先于通用命令匹配；进入 `cycle_thinking_variant(state, pane_id)` 后同时守卫 `lx.rewind.panel.is_some() || lx.rewind.selected.is_some()` 等面板/选中态，因此打开任何子页面、浮层、输入面板或处于 Rewind 选中态时 `Ctrl+T` 不会穿透触发。
   - 检查 `pane.view == PaneView::Lx` 且 `pane.lx.entry` 仅为 `LxEntry::Native` 或 `LxEntry::AiWeb`（`Hybrid`/`Automation` 直接 `return false`）：
     - **AiWeb 分支**：`ai_web_current_selection` 提取当前站点模型与档位（DeepSeek 模型标识为 `text::AI_WEB_SITE_DEEPSEEK`），`Grok` 返回 `None` 静默 no-op；切换后通过 `finish_model_selection` 更新内存 `ai_web_config` 并调用 `refresh_lx_status` 刷新状态栏（DeepSeek `off` 时状态栏隐藏 variant）。
     - **Native 分支**：取 `effective_selection(&state.models)`，算得下一 `variant` 后调用 `finish_model_selection`，更新 `selection`、写入会话 DB 与 `ai.json` `defaultModel`、追加可折叠合并的 `ModelSwitchNoticeView` 并刷新状态栏。

#### 关键代码

```rust
// src/app/update/chat/thinking.rs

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
            .then_with(|| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()))
            .then_with(|| left.cmp(right))
    });
    list.dedup();
    list
}

/// 按 `Ctrl+T` 循环切换当前窗格模型的思考档位（Native 与 AI Web 通用）。
pub fn cycle_thinking_variant(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx {
        return false;
    }
    let lx = &target.lx;
    if lx.task.is_some()
        || !lx.approvals.is_empty()
        || lx.ask.is_some()
        || lx.rewind.panel.is_some()
        || lx.rewind.selected.is_some()
        || lx.paste_panel().is_some()
        || lx.text_paste_panel().is_some()
        || lx.refer_active()
        || lx.mention_open()
        || lx.mention_visible()
        || lx.slash.is_some()
        || lx.panel.is_some()
    {
        return false;
    }
    let selection = match target.lx.entry {
        LxEntry::AiWeb => ai_web_current_selection(&target.lx),
        LxEntry::Native => target.lx.chat.effective_selection(&state.models),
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
fn ai_web_current_selection(lx: &Lx) -> Option<ModelSelection> {
    let provider = text::ai_web_site_label(lx.ai_web_site).to_string();
    match lx.ai_web_site {
        AiWebSite::Gemini => Some(ModelSelection {
            provider,
            model: lx.ai_web_config.gemini_model.id().to_string(),
            variant: Some(lx.ai_web_config.gemini_thinking.id().to_string()),
        }),
        AiWebSite::Deepseek => Some(ModelSelection {
            provider,
            model: text::AI_WEB_SITE_DEEPSEEK.to_string(),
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
2. **`/addTodo` 选择器候选构建 `TodoPanel::bind_candidates(&self) -> Vec<TodoBindCandidate>`**：
   - 仅收集**今天（`today_date`）**的 Todo 条目与聚合组（当前查看日期恰好为今天时取 `self.items`，否则取 `other_dates[today_date]`）；
   - 组折叠规则：同一日期切片中连续共享 `Some(group_id)` 且 `len >= 2` 的块合并为一个 `TodoBindCandidate::Group`，携带全部成员文本、整组状态与组内最高优先级；单条为 `TodoBindCandidate::Item`。
3. **底部栏跳转与双向状态同步（`TodoPanel` & `update::prompt::todo_bind`）**：
   - `TodoPanel::jump_to_bound(&mut self, binding: &PromptTodoBinding) -> Option<String>`：解析目标所在 `date` 与首个成员 `id`；若 `date != self.selected_date` 则先 `switch_date(&date)`，再定位 `id` 下标并 `select(index)`，开启 `follow_selected = true`；
   - `TodoPanel::set_bound_status(&mut self, binding: &PromptTodoBinding, status: TodoStatus) -> Vec<TodoRecord>`：在 `self.items` 或 `other_dates[date]` 中将单条或整组更新为指定状态并同步 `completed_date`；
   - **Todo ↔ Page 双向同步**：
     - 首次绑定（`set_current_page_todo_binding`）、无块 Page 新建闭合 `&&&` 块（`None -> Some(_)`）、`Todo` 面板改状态或合并入组（`sync_all_bound_pages_from_todos`）时，均以 Todo 当前状态对齐页内首个闭合 `&&&` 块（系统自动对齐不往 `Prompt` 撤销栈压入多余中间快照，且多 worktree 按 `repo_key` 去重写入）；
     - 编辑器中发生真实状态变更（`Some(old) -> Some(new)`，排除 `Undo`/`Redo`）或点击顶部页名状态时，同步调用 `set_bound_status` 更新 Todo 并发送 `Effect::SaveTodo`。

#### 关键点 3：`/addTodo` / `/removeTodo` 斜杠命令与 `TodoChooser` 树形对齐选择器
1. **`SlashCommand` 与上下文扩展（`src/app/markdown/slash.rs`）**：
   - 新增 `CommandSource::Todo`（标签引用 `text::SLASH_TAG_TODO`）、`SlashItem::todo()`（`/addTodo`）、`SlashItem::remove_todo()`（`/removeTodo`，仅 `context.page_todo_bound == true` 时在 `/` 候选中出现）；
   - 在 `slash_filter` 中：**`BlockContext::Normal` 与 `BlockContext::Template | BlockContext::Supple` 均纳入 `/addTodo`（及条件可见的 `/removeTodo`）**；
   - 新增 `SlashInsertion::{TodoChooser, TodoBind(TodoChooserEntry), RemoveTodo}` 与 `SlashPanelKind::TodoChooser`。
2. **输入过滤与树形同款对齐面板（`Prompt` + `update::prompt::todo_bind` + `ui/widgets/command_panel/items.rs`）**：
   - 当确认 `/addTodo` 时，回显 `/addTodo ` 并开启 `TodoChooser`，`flush_prompt_todo_action` 填充今天全部候选（已绑定项设置 `bound: true`，渲染 `❯ ` 前缀）；仅当查询词实际变化时刷新候选，避免左右移光标误重置高亮；
   - `TodoChooser` 复用 `CommandItem::TreeRow`（`src/ui/widgets/command_panel/items.rs`）实现树形同款对齐：保留彩色 `[ ]`/`[~]`/`[x]` 与 `P0`~`P3` 徽标（无日期、无 `[todo]` 标签）；单条无框线、最多 2 行软折行并对齐正文首列；聚合组以 `┌─`/`└─` 展示成员，≥3 条时末行末尾附 muted `(+N)`；无数据或无匹配时居中显示 `No todos for today` / `No matching todos`；
   - 确认选中条目或 `/removeTodo` 时，仅清空当前命令行文本并保留空行（单步撤销），更新页绑定（`Effect::SetPromptPageTodoBinding` 同步更新同 `repo_key` 工作区）并置 `prompt_resize_pending = true`。

#### 关键点 4：底部固定 Todo 栏几何分割、渲染与鼠标交互
1. **几何分割（`src/app/prompt/geometry.rs`）**：
   - `PromptBodySplit` 扩展 `todo_divider` / `todo_text` / `todo_scrollbar` / `todo_visible_rows`；
   - `prompt_body_split_with_todo(panel, recent_open, recent_count, bound_todo_rows, todo_collapsed)`：
     1. 折叠态（`todo_collapsed == true` 且 `body.height >= 3`）：在最底部分配 1 行 `todo_divider`（`todo_text = None`）；
     2. 展开态（`!todo_collapsed` 且 `body.height >= 4`）：理想总高 `desired = bound_todo_rows + 2`（1 行分割线 + 内容行 + 1 行内底呼吸空行），钳制到 `max_todo = (body.height / 2).min(body.height.saturating_sub(2))`；`todo_height >= 3` 时 `content_height = todo_height - 2` 保证内底留出 1 行空行，极矮屏 `todo_height == 2` 时退化为 `1` 行内容；
     3. 剩余顶部空间继续按原有规则分配 `recent` 抽屉与 `main`（`pane_content_inner` 与 `move_prompt_recent` 共用同一口径）。
2. **渲染模块（`src/ui/right_panel/prompt/todo_bar.rs`）**：
   - 仅在 `PromptMode::Editor` 渲染；分割线左侧左对齐 `todo`（`style::border_title()`），右侧右对齐 `[▼]`/`[▲]`（先清 cell 再以 `style::accent()` 绘制，避免继承 `DIM`）；
   - 内容区使用 `bound_todo_layout` 统一计算行高，文本通过 `buf.set_stringn` 绘制以正确处理双宽 CJK 字符；悬停时使用 `style::selection().patch(...)` 保留 `InProgress` 青色前景与树连接符颜色，不再渲染 Tooltip。
3. **事件层接入（`src/event/mouse/` & `src/app/update/prompt/todo_bind.rs`）**：
   - `press.rs`：命中 `prompt_todo_collapse_at`（`[▼]`/`[▲]`）切换 `todo_collapsed`；命中 `prompt_todo_body_at`（含状态框列）统一调用 `jump_to_current_page_bound_todo` 切到 `Todo` 标签页并选中对应条目；命中 `prompt_todo_scrollbar` 跳转或开启拖拽；
   - `wheel.rs`：仅当展开态（`prompt_todo_metrics` 要求 `todo_visible_rows > 0`）滚动 `todo_scroll`；折叠态分割线上滚轮保持吞掉不穿透；
   - `hover.rs`：仅 `[▼]`/`[▲]` 注册 `TooltipTarget::PromptTodoCollapse`（`collapse todo` / `expand todo`），正文悬停铺轻量高亮但不显示 Tooltip；离开区域、进入命令面板或弹窗/折叠时及时清零 `prompt_todo_hover`。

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

## 5. `src/ui/text/workspace.rs` 新增与修改文案清单（全英文）

1. **Prompt 底部 Todo 栏**：
   - `PROMPT_TODO_SECTION_LABEL = "todo"`
   - `PROMPT_TODO_MISSING = "Bound todo no longer exists"`
   - `PROMPT_TODO_COLLAPSE_TOOLTIP = "collapse todo"`
   - `PROMPT_TODO_EXPAND_TOOLTIP = "expand todo"`（正文点击跳转，无悬停 Tooltip）
2. **`/addTodo`、`/removeTodo` 斜杠命令与二级选择器**：
   - `SLASH_TAG_TODO = "todo"`
   - `SLASH_TODO_LABEL = "/addTodo"`
   - `SLASH_TODO_PREVIEW = "Bind todo item or group"`
   - `SLASH_REMOVE_TODO_LABEL = "/removeTodo"`
   - `SLASH_REMOVE_TODO_PREVIEW = "Remove bound todo from this page"`
   - `TODO_PANEL_TITLE = "Todo"`
   - `SLASH_TODO_EMPTY = "No todos for today"`
   - `SLASH_TODO_NO_MATCH = "No matching todos"`

---

## 6. 风险与边界处理清单

1. **数据库迁移安全**：v36 只做 `ALTER TABLE workspace_prompt_page ADD COLUMN ...` 增量加列，禁止整表重建或删列；v36 迁移与 CRUD 测试位于 `src/db/prompt_todo/tests.rs` 与 `src/db/service/tests/prompt_todo.rs`。
2. **文件行数与测试组织控制**：
   - 生产代码单文件严格控制在 1000 行以内（按职责拆出 `src/ui/right_panel/prompt/todo_bar.rs`、`src/app/update/prompt/todo_bind.rs`、`src/app/update/chat/thinking.rs`、`src/ui/widgets/command_panel/items.rs`、`src/ui/text/tooltip.rs` 等）；
   - Feature 3 测试统一归档于 `src/app/update/chat/tests/detail_history.rs`，单测试文件控制在 1500 行以内。
3. **`Lx::clear` 与浏览游标复位**：
   - `Lx::clear` 当前只清空文本、不自动调用 `end_history_browse()`，因此在提交成功、粘贴（`handle_lx_paste`）、剪切（`cut_lx_selection`）、`composer::clear` 及 `@` 面板可见态编辑时须显式调用 `end_history_browse()`；`apply_history_text` 对 `no_shell` 编辑器保留 `!` 字面量。
4. **`DetailComposer` 多行文本光标与历史边界**：
   - 多行输入时，`↑` 在非首行继续向上移动光标，只有当 `cursor == 0` 时才上翻历史；`↓` 只有当处于浏览态且 `cursor == input.len()` 时才下翻历史，否则向下移动光标，与主输入框行为一致。
5. **Prompt `Editor` 视图切换、多 worktree 同步与 `Ctrl+Z` 边界**：
   - 切换 Prompt Page、创建新页或通过 `recent` 跳转时，归零 `prompt_panel.todo_scroll`、同步 `page_todo_bound` 标记并置 `prompt_resize_pending = true`；
   - `sync_all_bound_pages_from_todos` 与 `SetPromptPageTodoBinding` 按 `repo_key` 去重写入并同步同仓库工作区；系统自动对齐 `&&&` 块不单独写入 `undo` 栈，`Undo`/`Redo` 不反向篡改 Todo 状态。

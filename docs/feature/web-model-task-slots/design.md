# Web 设置页任务模型配置与 Default Model 统一回退设计

## 1. 目标

1. 在 Web 设置页 `Model` 视图（`assets/web.html` `#view-model`）中，补齐后台总结类 LLM 调用的模型配置槽位：在现有 `Default model`、`Title model`、`Recap model` 基础上，新增 **`Compact model`** 与 **`Report model`** 两个独立槽位。
2. 统一 `Title`、`Recap`、`Compact`、`Report` 四个任务槽位的模型解析回退顺序为：
   **`单独配置的槽位模型` → `Default model` → `当前会话/窗格模型`**（仅当专用槽位与 `Default model` 均未配置或不可用时才兜底会话模型；Prompt 模板 `/title` 无会话模型，保持 `Title model -> Default model`）。
3. 在前端下拉框中，将这四个槽位的空值（持久化为 `null`）由静态 `(none)` 改为**动态显示当前选中的 Default model**（如 `Default model (openai / gpt-5.4)` 或 `Default model (not set)`），并在切换 `Default model` 时实时联动刷新文案，确保所见即所得。

---

## 2. 决策（已通过 Grill Me 确认）

| ID | 决策项 | 确认结论 | 理由 |
| :--- | :--- | :--- | :--- |
| D1 | `Model` 页配置槽位范围 | 保留 `Default`、`Title`、`Recap`，新增 **`Compact`** 与 **`Report`**；`BTW` 继续跟随父会话或 `@subagent` 模型；`Subagent` 与 `LLM Hooks` 维持各自独立设置页 | Compact / Report 是独立后台总结任务，适合配置高性价比专用模型；BTW 属上下文即时追问，跟随对话模型更符合预期 |
| D2 | 未配置槽位的运行时回退链 | 统一为 **`专用槽位` → `Default model` → `当前会话/窗格模型`** | 避免用户临时 `/model` 切对话模型后意外用昂贵模型跑 title/recap/compact/report，且与设置页“默认使用 Default model”展示语义一致 |
| D3 | Compact 模型生效范围 | 覆盖 **TUI 主会话 `/compact`**、**TUI 详情会话 `/compact`**、**CLI `session compact`**（显式 `--model` 参数仍最高优先）；**子代理运行时自动压缩**（`auto_compact.rs`）保持复用子代理自身 `stream_one` 客户端 | 子代理已由 `subagents.json` 独立选定角色模型，复用自身客户端不破坏 `run_agent_turn` 单客户端抽象 |
| D4 | 前端默认项展示与持久化语义 | 四个任务槽位未配置时 JSON 仍持久化为 `null`；前端空选项动态显示 `Default model (<provider> / <model>)` 或 `Default model (not set)`（含简体中文翻译），切换 `Default model` 时实时刷新；`Default model` 自身空选项保留 `(none)` | 底层存 `null` 保证修改 `Default model` 自动跟随，动态文案让用户无需上下对照即可确认实际生效模型 |
| D5 | `ai.json` / API 字段命名 | 新增 `compactSummary`（Rust `compact_summary`）与 `reportSummary`（Rust `report_summary`），类型均为 `Option<ModelSelection>`，缺省 `None` 且 `skip_serializing_if = "Option::is_none"` | 与现有 `titleSummary` / `recapSummary` 命名风格完全一致，100% 向后兼容旧 `ai.json` |

---

## 3. 架构与核心数据流

### 3.1 配置与 API 流向

```text
assets/web.html (#view-model)
  ├── #default-model-host   ──► modelsDraft.defaultModel   ──┐
  ├── #title-model-host     ──► modelsDraft.titleSummary   ──┤
  ├── #recap-model-host     ──► modelsDraft.recapSummary   ──┼─► PUT /api/models/settings
  ├── #compact-model-host   ──► modelsDraft.compactSummary ──┤      │
  └── #report-model-host    ──► modelsDraft.reportSummary  ──┘      ▼
                                                    src/settings/service/models/mod.rs
                                                      ├─ revision_value() (含 5 个槽位哈希)
                                                      ├─ merge_settings() + parse_model_selection_field()
                                                      ├─ AiSettings::validate_with_connect()
                                                      ├─ save_ai() -> ~/.lx-t[-dev]/config/ai.json
                                                      └─ SettingsEvent::ModelsChanged -> TUI AppState.models
```

### 3.2 运行时模型解析流向

```text
1. Session Title:  titleSummary   ──► defaultModel ──► pane/session effective_selection
2. Prompt Title:   titleSummary   ──► defaultModel
3. Recap:          recapSummary   ──► defaultModel ──► pane/session effective_selection
4. Main Compact:   compactSummary ──► defaultModel ──► pane effective_selection
5. Detail Compact: compactSummary ──► defaultModel ──► child_session_model ──► parent pane effective_selection
6. CLI Compact:    --model flag   ──► compactSummary ──► defaultModel ──► session_model ──► first_available
7. Detail Report:  reportSummary  ──► defaultModel ──► child_session_model ──► parent pane effective_selection
8. AI Web Report:  reportSummary  ──► defaultModel ──► pane effective_selection
```

---

## 4. 详细设计与关键代码

### 4.1 配置模型层：`src/config/ai/mod.rs` & `src/config/ai/connect.rs`

#### 4.1.1 `AiSettings` 新增字段（`src/config/ai/mod.rs:333-419`）

在 `AiSettings` 中紧随 `recap_summary` 新增两个可选字段，并在 `AiSettings::empty()` 中初始化为 `None`：

```rust
    /// 上下文压缩模型选择（`compactSummary`；None 表示回退默认模型/当前会话模型）。
    #[serde(
        default,
        rename = "compactSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub compact_summary: Option<ModelSelection>,
    /// 详情/AI Web 报告模型选择（`reportSummary`；None 表示回退默认模型/当前会话模型）。
    #[serde(
        default,
        rename = "reportSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub report_summary: Option<ModelSelection>,
```

#### 4.1.2 悬空引用清理与校验（`src/config/ai/mod.rs:434-458, 568-596`）

1. `sanitize_optional_selections_with_connect()`：追加清理 `compact_summary`（role `"compact model"`）与 `report_summary`（role `"report model"`）。
2. `validate_inner()`：追加校验 `compact_summary` 与 `report_summary`：

```rust
        if let Some(selection) = &self.compact_summary {
            validate_selection_with_connect(
                "compact model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
        if let Some(selection) = &self.report_summary {
            validate_selection_with_connect(
                "report model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
```

#### 4.1.3 Quick Connect 合并与断开清理（`src/config/ai/connect.rs:400-495`）

- `merge_runtime_ai_settings_with_env()`（约 L405）：悬空预设清理循环中补充 `&mut settings.compact_summary` 与 `&mut settings.report_summary`。
- `disconnect_preset_on_disk_with_env()`（L469-491）：记录 `before_compact` / `before_report`，在循环数组与脏判断条件中补充 `compact_summary` 与 `report_summary`，断开预设时自动清理并写回 `ai.json`。

#### 4.1.4 CLI 删除/禁用供应商与模型时同步清理（`src/cli/model/exec.rs:341, 371, 491`）

`provider_set`（禁用供应商）、`provider_rm`、`model_rm` 当前仅清理 `default_model` 与 `title_summary`。需将悬空清理抽成小辅助函数或对 `recap_summary`、`compact_summary`、`report_summary` 一并执行清理，避免 CLI 删模型后 `save_ai` 触发校验失败。

---

### 4.2 Web 设置后端 API：`src/settings/service/models/mod.rs` & `connect.rs`

#### 4.2.1 Revision 哈希（`src/settings/service/models/mod.rs:69-90`）

`revision_value()` 必须包含新字段，确保修改 `compactSummary` / `reportSummary` 会更新 `revision`：

```rust
    let mut value = json!({
        "defaultModel": &settings.default_model,
        "titleSummary": &settings.title_summary,
        "recapEnabled": settings.recap_enabled,
        "recapSummary": &settings.recap_summary,
        "compactSummary": &settings.compact_summary,
        "reportSummary": &settings.report_summary,
        "titleLanguage": settings.effective_title_language().as_str(),
        "enabledProviders": &settings.enabled_providers,
        "providers": &settings.providers,
        "streamIdleTimeoutMs": settings.stream_idle_timeout_ms,
    });
```

#### 4.2.2 `GET /api/models/settings`（`src/settings/service/models/mod.rs:133-178`）

抽取 `selection_json(selection: Option<&ModelSelection>) -> Value` 消除重复序列化代码，并在响应 JSON 中增加：

```rust
        "compactSummary": selection_json(settings.compact_summary.as_ref()),
        "reportSummary": selection_json(settings.report_summary.as_ref()),
```

#### 4.2.3 `PUT /api/models/settings`（`src/settings/service/models/mod.rs:360-368`）

在 `merge_settings()` 中解析新字段（未传或传 `null` 均为 `None`）：

```rust
    settings.compact_summary = parse_model_selection_field(body, "compactSummary")?;
    settings.report_summary = parse_model_selection_field(body, "reportSummary")?;
```

#### 4.2.4 Quick Connect 写回同步（`src/settings/service/models/connect.rs:396-405, 560-569`）

当快捷连接预设禁用或断开导致 `runtime` 清理了失效选择时，同步写回 `custom.compact_summary` 与 `custom.report_summary` 并落盘 `ai.json`。

---

### 4.3 模型解析层：`src/app/state/lx/chat.rs` 及各调用方

#### 4.3.1 `ModelsSnapshot` 新增槽位读取与统一解析方法（`src/app/state/lx/chat.rs:60-203`）

新增 `compact_selection()`、`report_selection()` 以及内部通用回退辅助 `resolve_task_model()`，消除重复代码并确保 4 个任务严格遵循 `slot -> defaultModel -> session fallback`：

```rust
    /// 是否存在可发送的有效 compact 模型（provider 启用、模型存在、有 Key）。
    pub fn compact_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.compact_summary.as_ref())
    }

    /// 是否存在可发送的有效 report 模型（provider 启用、模型存在、有 Key）。
    pub fn report_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.report_summary.as_ref())
    }

    /// 后台任务模型统一解析链：专用槽位 → `defaultModel` → 会话/窗格兜底选择。
    fn resolve_task_model(
        &self,
        dedicated: Option<ModelSelection>,
        session_fallback: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        for candidate in [
            dedicated,
            self.default_selection(),
            self.validated_selection(session_fallback),
        ] {
            if let Some(selection) = candidate {
                let normalized = self.normalize_selection(selection);
                if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                    return Some(frozen);
                }
            }
        }
        None
    }

    /// 为 Prompt 模板块 `/title` 解析有效模型：优先 `titleSummary`，回退 `defaultModel`。
    pub fn resolve_prompt_title_model(&self) -> Option<FrozenModel> {
        self.resolve_task_model(self.title_selection(), None)
    }

    /// 为 `lx` 新会话自动标题解析有效模型：优先 `titleSummary`，回退 `defaultModel`，再回退会话当前选择。
    pub fn resolve_session_title_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.title_selection(), fallback_selection)
    }

    /// 为 recap 解析有效模型：优先 `recapSummary`，回退 `defaultModel`，再回退会话当前选择。
    pub fn resolve_recap_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.recap_selection(), fallback_selection)
    }

    /// 为 `/compact` 解析有效模型：优先 `compactSummary`，回退 `defaultModel`，再回退会话/窗格选择。
    pub fn resolve_compact_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.compact_selection(), fallback_selection)
    }

    /// 为 `/report` 解析有效模型：优先 `reportSummary`，回退 `defaultModel`，再回退会话/窗格选择。
    pub fn resolve_report_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        self.resolve_task_model(self.report_selection(), fallback_selection)
    }
```

#### 4.3.2 各调用方改造清单

1. **TUI 主会话 `/compact`**（`src/app/update/chat/compact.rs:68-76`）：
   - 现状：直接取 `target.lx.chat.effective_selection(&state.models)`。
   - 改为：
     ```rust
     let session_fallback = target.lx.chat.effective_selection(&state.models);
     let Some(frozen) = state.models.resolve_compact_model(session_fallback.as_ref()) else {
         show_lx_hint(state, pane, InputHintLevel::Error, text::LX_CHAT_NO_MODEL);
         return true;
     };
     ```
2. **TUI 详情会话 `/compact`**（`src/event/chat/detail_compact.rs:105-134`）：
   - 现状：`child_session_model` → `parent pane effective_selection` → `default_selection`。
   - 改为先算 `session_fallback`（`child_session_model` 经 `validated_selection` 回退 `parent pane effective_selection`），再调用 `state.models.resolve_compact_model(session_fallback.as_ref())`：
     - 实际顺序：`compactSummary` → `defaultModel` → `child_session_model` → `parent pane effective_selection`。
3. **TUI 详情面板 `/report`**（`src/event/chat/detail_report.rs:125-152`）：
   - 与详情 `/compact` 同结构，调用 `state.models.resolve_report_model(session_fallback.as_ref())`：
     - 实际顺序：`reportSummary` → `defaultModel` → `child_session_model` → `parent pane effective_selection`。
4. **AI Web `/report`**（`src/event/chat/web/report.rs:44-55`）：
   - 现状：窗格 `effective_selection` → `default_selection`。
   - 改为：
     ```rust
     let session_fallback = state
         .pane_anywhere(pane)
         .and_then(|target| target.lx.chat.effective_selection(&state.models));
     let Some(frozen) = state.models.resolve_report_model(session_fallback.as_ref()) else {
         ...
     };
     ```
5. **CLI `session compact`**（`src/cli/session/ops.rs:398-409`）：
   - 现状：`resolve_model_target(&settings, model_override, session_model_ref)`（顺序为 `--model` → `session_model` → `default_model` → `first_available`）。
   - 改为：若 `model_override.is_some()` 保持最高优先级；否则优先尝试 `settings.compact_summary` → `settings.default_model` → `session_model_ref` → `first_available`（在 `src/cli/session/ops.rs` 或 `resolve_model_target` 旁新增小辅助函数 `resolve_compact_model_target`，避免影响普通 `exec` 会话的 `session_model > default_model` 行为）。
6. **不改动**：
   - `src/chat/agent_loop/auto_compact.rs`（子代理自动压缩，继续复用 `&context.request.model`）。
   - `src/event/chat/btw.rs`（BTW 继续沿用父窗格 / `@subagent` 模型）。

---

### 4.4 Web 前端层：`assets/web.html`、`assets/settings_models.js`、`assets/settings_models_card.js`、`assets/settings_connect.js`、`assets/i18n_dict.js`

#### 4.4.1 `assets/web.html`（L871-908）

在 `#view-model` 的 `Recap` `<fieldset>` 后新增 `Compact` 与 `Report` 两个 `<fieldset>`，保持与现有结构完全一致：

```html
          <fieldset data-i18n-legend>
            <legend>Compact</legend>
            <div class="field-grid">
              <div class="field-wide">
                <label data-i18n>Compact model</label>
                <div id="compact-model-host" class="select-host"></div>
              </div>
            </div>
          </fieldset>
          <fieldset data-i18n-legend>
            <legend>Report</legend>
            <div class="field-grid">
              <div class="field-wide">
                <label data-i18n>Report model</label>
                <div id="report-model-host" class="select-host"></div>
              </div>
            </div>
          </fieldset>
```

> 规范检查（`docs/standards/html-assets.md`）：
> - 不新增内联 `<style>` / `<script>`；
> - 静态文案一律英文并加 `data-i18n` / `data-i18n-legend`；
> - `tests/web_assets.rs` 会自动校验所有 `getElementById('...')` 均存在于 `web.html`。

#### 4.4.2 `assets/settings_models.js` 槽位抽象与动态默认项文案

用配置表驱动 4 个任务槽位，避免在 `renderDefaultModel` / `initModelsView` / `deleteProvider` 等处把相同代码复制 4 遍：

```javascript
const TASK_MODEL_SLOTS = [
  {
    draftKey: 'titleSummary',
    selectKey: 'titleModel',
    hostId: 'title-model-host',
    label: 'Title model',
    clearedText: 'Title model cleared',
    renamedText: 'Title model cleared (its model was renamed or removed)',
    disabledText: 'Title model cleared (its provider was turned off)'
  },
  {
    draftKey: 'recapSummary',
    selectKey: 'recapModel',
    hostId: 'recap-model-host',
    label: 'Recap model',
    clearedText: 'Recap model cleared',
    renamedText: 'Recap model cleared (its model was renamed or removed)',
    disabledText: 'Recap model cleared (its provider was turned off)'
  },
  {
    draftKey: 'compactSummary',
    selectKey: 'compactModel',
    hostId: 'compact-model-host',
    label: 'Compact model',
    clearedText: 'Compact model cleared',
    renamedText: 'Compact model cleared (its model was renamed or removed)',
    disabledText: 'Compact model cleared (its provider was turned off)'
  },
  {
    draftKey: 'reportSummary',
    selectKey: 'reportModel',
    hostId: 'report-model-host',
    label: 'Report model',
    clearedText: 'Report model cleared',
    renamedText: 'Report model cleared (its model was renamed or removed)',
    disabledText: 'Report model cleared (its provider was turned off)'
  }
];
```

动态默认项文案生成函数：

```javascript
function taskDefaultOptionLabel(modelOptions) {
  const selection = modelsDraft && modelsDraft.defaultModel;
  if (!selection) {
    return t('Default model (not set)');
  }
  const key = selection.provider + '\u0000' + selection.model;
  const matched = modelOptions.find((option) => option.value === key);
  const display = matched ? matched.label : (selection.provider + ' / ' + selection.model);
  return tf('Default model ({model})', {model: display});
}
```

关键联动点：
1. `renderDefaultModel()`：
   - 先构造 `modelOptions = defaultModelOptions()`；
   - `defaultOptions = [{value: '', label: t('(none)')}].concat(modelOptions)` 喂给 `modelSelects.defaultModel`（并先校验/清理失效的 `modelsDraft.defaultModel`）；
   - 再根据（校验后的）`modelsDraft.defaultModel` 计算 `taskOptions = [{value: '', label: taskDefaultOptionLabel(modelOptions)}].concat(modelOptions)`；
   - 遍历 `TASK_MODEL_SLOTS`，逐个校验、清理失效选择，并调用 `modelSelects[slot.selectKey].setOptions(taskOptions, slotValue)`。
2. `modelSelects.defaultModel` 的 `onChange`：
   - 更新 `modelsDraft.defaultModel` 后，**立即调用 `renderDefaultModel()`**（再 `markModelsDirty()`），让四个任务槽位下拉框中显示的 `Default model (...)` 文案实时更新！
3. `isModelSettingsDirty()`、`snapshotToDraft()`、`buildPayload()`、`deleteProvider()`、`initModelsView()`：
   - 全部纳入 `compactSummary` 与 `reportSummary`。
   - 语言切换时（`i18n.js` 触发重新渲染）：确认切换 EN/ZH 后 `renderDefaultModel()` 会刷新动态文案（需检查 `i18n.js` 的语言切换钩子）。

#### 4.4.3 `assets/settings_models_card.js` & `assets/settings_connect.js`

- `assets/settings_models_card.js` `removeModel()`（L180-198）：遍历 `TASK_MODEL_SLOTS` 清理指向已删模型的槽位并弹对应 toast。
- `assets/settings_connect.js`：
  - L84：数组扩展为 `['defaultModel', 'titleSummary', 'recapSummary', 'compactSummary', 'reportSummary']`。
  - L635-650（禁用自定义供应商）：遍历 `TASK_MODEL_SLOTS` 清理指向已停用供应商的槽位并弹对应 toast。

#### 4.4.4 `assets/i18n_dict.js`

补齐新增文案的简体中文翻译：
- `'Compact': '压缩'`
- `'Compact model': '压缩模型'`
- `'Report': '报告'`
- `'Report model': '报告模型'`
- `'Default model (not set)': '默认模型（未设置）'`
- `'Default model ({model})': '默认模型（{model}）'`
- `'Compact model cleared': '已清除压缩模型'`
- `'Report model cleared': '已清除报告模型'`
- `'Compact model cleared (its model was renamed or removed)': '已清除压缩模型（原模型已重命名或移除）'`
- `'Report model cleared (its model was renamed or removed)': '已清除报告模型（原模型已重命名或移除）'`
- `'Compact model cleared (its provider was turned off)': '已清除压缩模型（所属供应商已停用）'`
- `'Report model cleared (its provider was turned off)': '已清除报告模型（所属供应商已停用）'`

---

## 5. 边界条件与风险控制

1. **兼容旧 `ai.json` 与旧测试**：
   - `compact_summary` / `report_summary` 带 `#[serde(default, skip_serializing_if = "Option::is_none")]`，旧配置反序列化零破坏。
   - 检查全库直接构造 `AiSettings { ... }` 的测试文件（`src/chat/agent/exec/tests/cli_tests.rs:565`、`src/app/update/prompt/tests/remote_persistence.rs:103`、`src/app/update/chat/title/tests.rs:71`），补齐新字段。
2. **已有测试行为变更**：
   - 需检查 `resolve_session_title_model` / `resolve_recap_model` / `compact` / `detail_compact` / `detail_report` 现有单元测试：凡原先断言“未配专用模型时优先会话模型而非 defaultModel”的用例，需按新优先级（`dedicated -> default -> session`）更新并补充回归断言。
3. **Quick Connect 预设断开/停用**：
   - 后端 `connect.rs`（`config/ai/connect.rs` 与 `settings/service/models/connect.rs`）和前端 `settings_connect.js` 三处同步清理 `compactSummary` / `reportSummary`，避免后续保存 422。
4. **前端全局脚本校验**：
   - `TASK_MODEL_SLOTS` 定义在 `settings_models.js`，`settings_models_card.js` 位于其前加载但只在运行期 `removeModel()` 回调中访问，无初始化顺序冲突；`tests/web_assets.rs` 会用 `node --check` 校验全局合并语法与 DOM ID 完整性。

---

## 6. 验证计划

1. **后端与解析单测**：
   - `cargo test config::ai`（`compactSummary` / `reportSummary` 序列化、校验、悬空清理、Quick Connect 断开清理）
   - `cargo test settings::service::models`（`GET`/`PUT /api/models/settings`、`revision` 变更、422 校验）
   - `cargo test resolve_session_title_model resolve_recap_model resolve_compact_model resolve_report_model`（验证 `专用 -> default -> session` 优先级与缺省兜底）
   - `cargo test detail_compact detail_report web::report`（验证各调用方接入）
2. **Web 资源完整性测试**：
   - `cargo test --test web_assets`（验证 `web.html`、JS 语法合并、`getElementById` 存在性）
3. **静态检查与格式化**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
4. **人工交互验证（用户自测）**：
   - 启动 `cargo run`，打开 Web 设置页 `Model` Tab，确认 `Default` / `Title` / `Recap` / `Compact` / `Report` 下拉展示、切换 `Default model` 时四个槽位默认项文案实时更新、保存刷新与中英文切换正常。

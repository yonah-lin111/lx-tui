# Task: Web 设置页任务模型配置与 Default Model 统一回退

> 关联设计文档：`docs/feature/web-model-task-slots/design.md`

## 任务清单

### 1. 配置模型与持久化（`config::ai` & CLI）
- [x] `src/config/ai/mod.rs`：`AiSettings` 新增 `compact_summary`（`compactSummary`）与 `report_summary`（`reportSummary`），更新 `empty()`、`sanitize_optional_selections_with_connect()`、`validate_inner()`。
- [x] `src/config/ai/connect.rs`：`merge_runtime_ai_settings_with_env()` 与 `disconnect_preset_on_disk_with_env()` 补充 `compact_summary` 与 `report_summary` 的悬空清理与落盘同步。
- [x] `src/cli/model/exec.rs`：`provider_set`（禁用）、`provider_rm`、`model_rm` 同步清理 `recap_summary`、`compact_summary`、`report_summary` 悬空引用。
- [x] 更新直接构造 `AiSettings` 字面量的测试文件（`src/chat/agent/exec/tests/cli_tests.rs`、`src/app/update/prompt/tests/remote_persistence.rs`、`src/app/update/chat/title/tests.rs`）。

### 2. Web 设置后端 API（`settings::service::models`）
- [x] `src/settings/service/models/mod.rs`：
  - `revision_value()` 加入 `compactSummary`、`reportSummary`。
  - `get_settings()` 抽取 `selection_json()` 并输出 `compactSummary`、`reportSummary`。
  - `merge_settings()` 解析 `compactSummary`、`reportSummary`。
- [x] `src/settings/service/models/connect.rs`：预设变更/断开写回 `ai.json` 时同步 `compact_summary`、`report_summary`。

### 3. 运行时模型解析与调用方接入
- [x] `src/app/state/lx/chat.rs`：
  - 新增 `compact_selection()`、`report_selection()`、`resolve_task_model()`、`resolve_compact_model()`、`resolve_report_model()`。
  - 将 `resolve_session_title_model()`、`resolve_recap_model()` 回退顺序调整为 `dedicated -> defaultModel -> session fallback`。
- [x] `src/app/update/chat/compact.rs`：主会话 `/compact` 改用 `state.models.resolve_compact_model(session_fallback.as_ref())`。
- [x] `src/event/chat/detail_compact.rs`：详情会话 `/compact` 改用 `state.models.resolve_compact_model(session_fallback.as_ref())`。
- [x] `src/event/chat/detail_report.rs`：详情面板 `/report` 改用 `state.models.resolve_report_model(session_fallback.as_ref())`。
- [x] `src/event/chat/web/report.rs`：AI Web `/report` 改用 `state.models.resolve_report_model(session_fallback.as_ref())`。
- [x] `src/cli/session/ops.rs`：CLI `session compact` 在未传 `--model` 时按 `compactSummary -> defaultModel -> session_model -> first_available` 解析。

### 4. Web 前端（`assets/`）
- [x] `assets/web.html`：在 `#view-model` 新增 `Compact`（`#compact-model-host`）与 `Report`（`#report-model-host`）两个 `<fieldset>`。
- [x] `assets/settings_models.js`：
  - 抽取 `TASK_MODEL_SLOTS` 与 `taskDefaultOptionLabel()`。
  - 更新 `isModelSettingsDirty()`、`snapshotToDraft()`、`deleteProvider()`、`renderDefaultModel()`、`buildPayload()`、`initModelsView()`。
  - `defaultModel` `onChange` 时触发 `renderDefaultModel()` 实时刷新 4 个任务槽位的 `Default model (...)` 文案。
  - 确认语言切换后也会刷新动态默认项文案。
- [x] `assets/settings_models_card.js`：`removeModel()` 清理 `compactSummary`、`reportSummary`。
- [x] `assets/settings_connect.js`：Quick Connect 刷新与禁用自定义供应商时清理 `compactSummary`、`reportSummary`。
- [x] `assets/i18n_dict.js`：补充 `Compact`、`Report` 及 `Default model (...)` / 清理 toast 的简体中文翻译。

### 5. 测试与校验
- [x] 补充/更新 `src/config/ai/tests.rs`、`src/settings/service/models/tests.rs`、`src/settings/service/tests/page.rs`、`src/app/state/lx/chat/tests.rs`、`src/chat/agent/exec/tests/cli_tests.rs`，覆盖新槽位与 `dedicated -> default -> session` 回退顺序。
- [x] 运行 `cargo test --test web_assets` 验证 `web.html` 与 JS 全局脚本及 DOM ID。
- [x] 运行受影响模块的 `cargo test`。
- [x] 运行 `cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`。

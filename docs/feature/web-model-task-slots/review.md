# Review: Web 设置页任务模型配置与 Default Model 统一回退

## 审查范围

对分支 `feat/web-model-task-slots` 相对 `dev` 的全部 27 个变更文件进行逐项审查：
- 配置与持久化：`src/config/ai/mod.rs`、`src/config/ai/connect.rs`、`src/cli/model/exec.rs`
- Web 设置后端 API：`src/settings/service/models/mod.rs`、`src/settings/service/models/connect.rs`
- 运行时解析与调用方：`src/app/state/lx/chat.rs`、`src/app/update/chat/compact.rs`、`src/event/chat/detail_compact.rs`、`src/event/chat/detail_report.rs`、`src/event/chat/web/report.rs`、`src/chat/agent/exec/cli.rs`、`src/cli/session/ops.rs`
- Web 前端：`assets/web.html`、`assets/settings_models.js`、`assets/settings_models_card.js`、`assets/settings_connect.js`、`assets/i18n_dict.js`
- 单元测试与资源测试：`src/config/ai/tests.rs`、`src/settings/service/models/tests.rs`、`src/settings/service/tests/page.rs`、`src/app/state/lx/chat/tests.rs`、`src/chat/agent/exec/tests/cli_tests.rs`

## 检查结论

1. **无阻塞/功能缺陷**：
   - 生产代码无新增 `unwrap()` / `expect()`；
   - `compactSummary` / `reportSummary` 均使用 `#[serde(default, skip_serializing_if = "Option::is_none")]`，完全向后兼容旧 `ai.json`；
   - `revision_value()`、`sanitize_optional_selections_with_connect()`、`validate_inner()`、Quick Connect 断开写回与 CLI `provider-rm` / `model-rm` 均已同步覆盖 5 个槽位，无悬空 422 风险；
   - `assets/web.js` `createSelect` 的 `renderLabel()` 优先展示 `value === ''` 对应选项的 `label`，切换 `Default model` 时触发 `renderDefaultModel()` 可实时刷新四个任务槽位的 `Default model (...)` 文案；
   - `assets/i18n_dict.js` 无重复 key，`tests/web_assets.rs` 校验全部 DOM ID 与全局 JS 合并语法通过；
   - `detail_compact.rs` 与 `detail_report.rs` 对 DB 中 `child_session` 模型改用 `validated_selection`，当子会话原供应商已停用时可安全降级到父窗格模型而非直接失败。
2. **修复记录**：
   - 修复 `src/app/state/lx/chat.rs` `resolve_task_model()` 中 clippy `manual_flatten` 提示（改为 `.into_iter().flatten()`）；
   - 更新 `src/settings/service/tests/page.rs` 中 `searchable: true` 计数断言以匹配 `TASK_MODEL_SLOTS` 循环抽象，并补充校验 4 个槽位注册。
3. **验证结论**：
   - `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块单元测试与 `web_assets` 集成测试全部通过。

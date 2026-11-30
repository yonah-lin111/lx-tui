# AI Web 提示词注入功能 — 执行任务清单 (`task.md`)

- **关联设计文档**：[`design.md`](design.md)
- **当前状态**：已合并进 `dev`，临时 worktree 与功能分支已清理（详见 [`review.md`](review.md)）
- **执行原则**：
  - 严格按阶段推进，单文件控制在 1000 行以内，生产代码严禁 `unwrap()` / `expect()`；
  - 遵循 `app/`（纯状态更新）与 `ui/`（纯渲染）边界；TUI 与浏览器默认文案一律英文；
  - 每次修改后仅对受影响模块跑精确验证，全部完成后执行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings` 与完整关联测试。

---

## 阶段 1：配置模型与 XML 包装/剥离核心

### 1.1 新增 `src/config/web.rs` 与 `src/config/web/tests.rs`

- [x] 在 `src/config/mod.rs` 注册 `pub mod web;`。
- [x] 在 `src/config/web.rs` 实现：
  - `AI_WEB_PROMPT_MAX_CHARS = 32_768`、`AiWebSitePromptConfig`（`enabled` 默认 `true`、`prompt` 默认 `""`）、`AiWebPromptsConfig`（`deepseek` / `gemini` / `grok`）。
  - `site()`、`site_mut()`、`has_prompt()`、`active_prompt()`、`normalize()`、`validate()`（拒绝 `</system_prompt>` 大小写不敏感、非 `\n/\r/\t` 控制字符、超长文本）。
  - `ai_web_config_io_lock()`、`ai_web_config_path()`（`~/.lx-t[-dev]/config/web.json`）。
  - `load_ai_web_prompts()`、`load_ai_web_prompts_from(path)`、`load_ai_web_prompts_or_default(path)`、`save_ai_web_prompts(cfg)`、`save_ai_web_prompts_to(path, cfg)`（复用 `openclaw::write_private_file_atomic` 实现 0600 原子写盘）。
  - `update_ai_web_prompt_enabled_at(path, site, enabled)`（持锁 RMW 只改单站点 `enabled`，不覆盖其它字段）。
- [x] 在 `src/config/web/tests.rs` 补充单元测试：默认三站点 `enabled == true`、JSON 缺省字段兼容、校验拒绝用例、原子读写与单站点 RMW 不丢正文。

### 1.2 扩展 `src/chat/prepare/web.rs`

- [x] 新增常量 `AI_WEB_SYSTEM_PROMPT_OPEN_TAG`（`<system_prompt source="lx-web">`）与 `AI_WEB_SYSTEM_PROMPT_CLOSE_TAG`（`</system_prompt>`）。
- [x] 实现纯函数 `wrap_ai_web_prompt(injected_prompt: &str, user_prompt: &str) -> String`。
- [x] 实现纯函数 `strip_ai_web_injected_prompt(raw: &str) -> (String, bool)`。
- [x] 在 `src/chat/prepare/tests.rs` 补充单元测试：正常首轮包装、仅附件空文本、`\r\n` 归一化、`/resume` 剥离（含多行缩进保留、单/双换行兼容）与普通 `<system_prompt>` 防误伤。

- [x] **阶段 1 校验**：`rtk cargo test config::web` 与 `rtk cargo test chat::prepare`。

---

## 阶段 2：App 状态、Effect 与对话状态机

### 2.1 状态与 Effect 定义

- [x] `src/app/state.rs`：`AppState` 新增 `pub ai_web_prompts: crate::config::web::AiWebPromptsConfig`（默认 `Default::default()`），重导出 `AiWebPromptIndicator` 与 `resolve_ai_web_prompt_indicator`。
- [x] `src/app/state/lx.rs`：
  - `Lx` 新增 `pub ai_web_session_prompt_injected: Option<bool>`（初始 `None`）。
  - 新增 `Lx::is_web_home_toggleable(&self) -> bool`（要求 `entry == AiWeb`、`messages.is_empty()`、`notices.is_empty()`、非加载/非 busy/无 `web_report`/无 `task`/`approvals`/`ask`；允许非空草稿与 `/rewind` 第 1 轮回首页态）。
- [x] `src/app/state/lx/web.rs`：
  - 新增 `AiWebPromptIndicator { Active, Off, Unconfigured }` 与 `resolve_ai_web_prompt_indicator(lx, prompts)`。
  - `Effect::is_ai_web` 纳入 `Effect::SaveAiWebPromptEnabled { .. }`。
- [x] `src/app/effects.rs`：新增 `Effect::SaveAiWebPromptEnabled { site: AiWebSite, enabled: bool }`。

### 2.2 对话发送、`/rewind`、`/resume`、状态复位与 `Shift+Tab`

- [x] `src/app/update/chat/web.rs`：
  - `try_send_ai_web`：在空输入检查之后判断 `is_first_turn = target.lx.chat.messages.is_empty()`；若首轮且 `state.ai_web_prompts.active_prompt(site)` 非空，调用 `wrap_ai_web_prompt` 生成 `wire_prompt` 传给 `Effect::StartAiWebStream`；`ChatMessageView` 保持写入原始 `draft`；首轮锁定 `target.lx.ai_web_session_prompt_injected = Some(injected_prompt.is_some())`。
  - `rewind_ai_web`：当截断后 `target.lx.chat.messages.is_empty()` 时，同步复位 `target.lx.ai_web_session_prompt_injected = None`；多轮截断保持原锁定态。
  - `on_ai_web_session_loaded`：对每条 `role == "user"` 的消息调用 `strip_ai_web_injected_prompt(&item.text)` 剥离注入 XML 再拼装 `@[refer-*]` 附件标记，并将首条用户消息的命中结果写入 `target.lx.ai_web_session_prompt_injected`。
  - 新增 `pub fn toggle_ai_web_prompt_injection(state: &mut AppState, pane: PaneId) -> bool`：未配置时弹窗格内 Warning Toast（`text::lx_ai_web_prompt_not_configured(site)`）且不改开关；已配置时翻转 `state.ai_web_prompts.site_mut(site).enabled` 并入队 `Effect::SaveAiWebPromptEnabled`。
- [x] `src/app/update/chat/mod.rs`：导出 `toggle_ai_web_prompt_injection`。
- [x] `src/app/update/chat/session.rs`：`new_session` 与 `on_session_deleted` 复位 `ai_web_session_prompt_injected = None`。
- [x] `src/app/update/pane/entry.rs`：`set_lx_entry`（跨入口）与 `set_ai_web_site` 复位 `ai_web_session_prompt_injected = None`。
- [x] `src/app/update/pane.rs`：`apply_lx_input` 新增 `LxInput::PrevStep` 分支（条件 `lx.is_web_home_toggleable()` 且无 shell/mention/refer/slash/panel/paste 浮层），调用 `super::chat::toggle_ai_web_prompt_injection(state, pane_id)`。
- [x] 核对 `src/app/update/chat/web_report.rs`：确认 `/report` 不经由 `try_send_ai_web` 注入用户 XML 提示词，补充回归断言。

### 2.3 事件层持久化与磁盘热重载

- [x] `src/event/chat/web.rs`：`dispatch` 处理 `Effect::SaveAiWebPromptEnabled { site, enabled }`，调用 `update_ai_web_prompt_enabled_at`。
- [x] `src/event/config_reload/mod.rs`：
  - `ConfigPaths` / `DiskConfigWatcher` / `ReloadReport` 纳入 `ai_web`（`config/web.json`）。
  - 实现 `reload_ai_web()` 与 `pub(crate) fn has_save_ai_web_prompt_enabled(state: &AppState) -> bool`。
- [x] `src/event/inventory.rs`：`drain_settings_events` 处理 `SettingsEvent::AiWebPromptsChanged`。
- [x] `src/event/mod.rs` & `src/event/standalone.rs`：启动时加载 `state.ai_web_prompts`；在效应消费前检测 `has_save_ai_web_prompt_enabled(state)` 并在写盘后调用 `disk_config.mark_synced(state)`。

- [x] **阶段 2 校验**：`rtk cargo test app::update::chat::web`、`rtk cargo test home_nav`、`rtk cargo test event::config_reload`。

---

## 阶段 3：TUI 文案、样式与渲染（独立 `lx` + 右侧 `Web` Tab）

### 3.1 文案与语义样式

- [x] `src/ui/text.rs` 新增：
  - `LX_AI_WEB_PROMPT_BADGE_ON = "Prompt: On"`
  - `LX_AI_WEB_PROMPT_BADGE_ON_SHORT = "Prompt"`
  - `LX_AI_WEB_PROMPT_BADGE_OFF = "Prompt: Off"`
  - `LX_AI_WEB_PROMPT_BADGE_NONE = "Prompt: None"`
  - `LX_AI_WEB_PROMPT_HOME_ON = "Prompt injection: On"`
  - `LX_AI_WEB_PROMPT_HOME_OFF = "Prompt injection: Off"`
  - `LX_AI_WEB_PROMPT_HOME_TOGGLE_HINT = "Shift+Tab to toggle"`
  - `LX_AI_WEB_PROMPT_HOME_NONE = "No prompt configured"`
  - `pub fn lx_ai_web_prompt_not_configured(site: AiWebSite) -> String`
- [x] `src/ui/style.rs` 新增 `ai_web_prompt_on_border(indicator)` 与 `ai_web_prompt_home(indicator)`。

### 3.2 输入框右上角标识与首页站点行下方说明

- [x] `src/ui/main_content/lx/input.rs`：新增 `draw_ai_web_prompt_label(grid, rect, indicator)`（右对齐、最右保留 1 列 `─`、无外侧空格、窄宽降级 `Prompt: On` → `Prompt` → 隐藏）。
- [x] `src/ui/main_content/lx/page_layout.rs`：
  - `Layout` 新增 `pub web_prompt_hint: Option<Rect>`；
  - `desired_below` 为 `lx.web_only` 预留 2 行（1 行呼吸空行 + 1 行提示），为 `!lx.web_only && lx.entry == LxEntry::AiWeb` 预留 5 行（1 行空行 + 站点行 + 下划线行 + 1 行呼吸空行 + 1 行提示），保持 `web_row` / `inventory` 高度不变，空间不足时优雅省略 `web_prompt_hint`。
- [x] `src/ui/main_content/lx/brand.rs`：新增 `draw_ai_web_prompt_hint(grid, rect, indicator)`（居中绘制，窄宽优先省去 `· Shift+Tab to toggle` 再截断）。
- [x] `src/ui/main_content/lx.rs`：
  - 新增 `pub struct LxRenderContext<'a>` 与 `pub fn render_with_context(...)`（保留既有 `render_with_paste_items` 等封装作为兼容层）；
  - 首页（`build_with_context`）绘制 `web_prompt_hint` 与输入框右上角 `draw_ai_web_prompt_label`；
  - 聊天态（`build_chat`）绘制输入框右上角 `draw_ai_web_prompt_label`。
- [x] `src/ui/standalone.rs` 与 `src/ui/right_panel/web.rs`：改调 `render_with_context` 并传入 `&state.ai_web_prompts`。

### 3.3 TUI 渲染与交互测试

- [x] 在 `src/ui/main_content/lx/` 与 `src/ui/right_panel/web/tests.rs` 补充测试：
  - 首页三态渲染（Active / Off / Unconfigured）在独立 `lx` 与 `web_only` 下同时覆盖下方说明与右上角标识；
  - 对话态隐藏首页说明、保留右上角锁定态；
  - 窄宽与低高度降级不崩溃、`ai_web_site_hit` 点击命中坐标无漂移；
  - `Shift+Tab` 在首页有草稿时可切换、未配置时弹窗格内 Toast、进入对话后忽略、`right_web` 同步生效。

- [x] **阶段 3 校验**：`rtk cargo test ui::main_content::lx`、`rtk cargo test ui::right_panel::web`、`rtk cargo test event::tests::right_web`。

---

## 阶段 4：Web 控制台后端 API 与前端 `AI Web` 折叠分组

### 4.1 后端接口（`src/settings/service/`）

- [x] `src/settings/service.rs`：新增 `SettingsEvent::AiWebPromptsChanged(Box<AiWebPromptsConfig>)` 与 `ServiceState::ai_web_path(&self) -> PathBuf`（遵循 `user_root` 测试隔离）。
- [x] 新增 `src/settings/service/ai_web.rs`：
  - `GET /api/ai-web`：读取 `state.ai_web_path()`，返回 `{ deepseek, gemini, grok, maxChars, warning }`；
  - `PUT /api/ai-web`：持 `config_write_lock` 与 `ai_web_config_io_lock`，解析、归一化、校验（失败回 `400`）、原子写盘、广播 `SettingsEvent::AiWebPromptsChanged`，返回更新后 payload。
- [x] `src/settings/service/handlers.rs`：在 `route` 分发表注册 `/api/ai-web` → `ai_web::route`。
- [x] `src/settings/service/page.rs`：在 `asset()` 白名单登记 `"/settings_ai_web.js"`。
- [x] 新增 `src/settings/service/tests/ai_web.rs`（或在 `tests/api.rs` 按大小分模块）：覆盖 `GET`/`PUT` 往返、默认值、校验拒绝（`</system_prompt>` / 超长 / 控制字符）、token 鉴权与 `SettingsEvent` 广播。

### 4.2 前端页面、脚本、样式与 i18n（`assets/`）

- [x] `assets/web.html`：
  - Settings `nav.side` 新增 `AI Web` 可折叠分组（`tab-group-ai-web` / `side-group-ai-web-children`）与 3 个子 Tab（`tab-deepseek` / `tab-gemini` / `tab-grok`）；
  - `main.settings-main` 新增 3 个独立 `<section>`（`view-deepseek` / `view-gemini` / `view-grok`），含 `.view-head`、`#actions-{site}`、Reload 工具栏、默认开启复选框、多行 `<textarea>`、字数统计与内联错误提示；
  - 底部脚本区在 `/settings_openclaw.js` 后插入 `<script src="/settings_ai_web.js"></script>`。
- [x] `assets/settings.js`：
  - `SIDE_GROUPS` 新增 `'ai-web': {tabs: ['deepseek', 'gemini', 'grok']}`；
  - `TAB_KEYS` 追加 `'deepseek', 'gemini', 'grok'`；
  - `showTab` 为三子 Tab 触发懒加载 `loadAiWeb(false)`；
  - `initSettingsView` 调用 `syncSideGroupState('ai-web')`。
- [x] 新增 `assets/settings_ai_web.js`：
  - `loadAiWeb(force)`、`aiWebSiteDirty(site)`、`resetAiWebSite(site)`、`saveAiWebPrompts()`；
  - 实时字数更新与 `</system_prompt>` / 超长前端校验；
  - 注册 `actionBars.deepseek` / `actionBars.gemini` / `actionBars.grok`（单站点脏点与重置、共用 `saveAiWebPrompts` 批量去重保存）；
  - 订阅 `onWebLangChange` 刷新提示与状态文案且保留未保存草稿；
  - 零 `.innerHTML`、零外部 URL、零顶层命名冲突。
- [x] `assets/settings.css`：
  - 新增独立规则 `#view-deepseek, #view-gemini, #view-grok { overflow-y: auto; }`（绝不改动既有 `#view-general, #view-model, #view-sandbox` 断言行）；
  - 新增 `.ai-web-prompt-head`、`.ai-web-prompt-input` 样式（**零新增 `border-radius`**）。
- [x] `assets/i18n_dict.js`：补齐 `AI Web`、`DeepSeek`、`Gemini`、`Grok`、`Prompt Injection` 及所有新增 `data-i18n*` / `t()` / `tf()` 键的简体中文翻译。

### 4.3 前端契约测试与规范文档更新

- [x] `tests/web_assets.rs`：
  - `SCRIPTS` 数组同步新增 `"/settings_ai_web.js"`；
  - 新增 `settings_ai_web_group_and_tabs_contract` 测试，校验分组 ID、3 子 Tab、`aria-controls`/`aria-expanded`、`hidden`、无 `.innerHTML`/外链与 `actionBars` 绑定。
- [x] `src/settings/service/tests/page.rs`：补充 `tab-group-ai-web` / `tab-deepseek` / `tab-gemini` / `tab-grok` 与 `/settings_ai_web.js` 响应校验。
- [x] 更新项目规范文档：
  - `docs/standards/html-assets.md`（资源表与脚本加载顺序）
  - `docs/standards/project-directory-structure.md`（`src/config/web.rs`、`src/settings/service/ai_web.rs`、`assets/settings_ai_web.js`）
  - `docs/standards/tui-design-requirements.md`（Web 首页下方注入说明、输入框右上角标识与 `Shift+Tab` 切换规范）

- [x] **阶段 4 校验**：`rtk cargo test settings::service`、`rtk cargo test --test web_assets`、`rtk cargo test --test web_i18n`。

---

## 阶段 5：最终验证与交付

- [x] 运行 `rtk cargo fmt --check`
- [x] 运行 `rtk cargo clippy --all-targets -- -D warnings`
- [x] 运行全部受影响测试集（config / chat::prepare / app::update::chat::web / home_nav / ui::main_content::lx / ui::right_panel::web / settings::service / web_assets / web_i18n）
- [x] 汇报变更摘要、风险项，请用户运行 `cargo run` 在 TUI（独立 `lx` Web 与右侧 `Web` Tab）及浏览器 Web 控制台（Default + Glass 主题、EN + 中文）确认交互与外观。

---

## 阶段 6：Code Review 问题修复（详见 `review.md`）

- [x] **P1-1**：`try_send_ai_web` 在首轮失败/取消（未绑定云端会话且无已完成回复）后重发仍注入 XML，并补充回归测试 `failed_first_turn_still_injects_xml_prompt_on_retry`。
- [x] **P1-2**：`assets/settings_ai_web.js` 补全 C1 控制字符校验（`\x7f-\x9f`），并在 `src/config/web/tests.rs` 与 `tests/web_i18n.rs` 补充 `\u{0085}` 用例。
- [x] **P2-1**：`src/event/chat/web.rs` 在 `SaveAiWebPromptEnabled` 写盘失败时回滚内存开关并在当前/Web 窗格弹出 Danger Toast。
- [x] **P2-2 / P2-3**：`PUT /api/ai-web` 改为 `AiWebPromptsPatch` 锁内合并、`MAX_BODY_BYTES` 提升至 `512 * 1024`，前端 `saveAiWebPrompts()` 仅提交脏站点，补充局部合并与超大载荷测试。
- [x] **P2-4**：`assets/settings_ai_web.js` 的 `loadAiWeb(true)` 增加未保存修改确认；初始加载失败时禁用表单输入并在重载成功后恢复。
- [x] **P2-5 / P2-6**：`draw_ai_web_prompt_hint` 改用 `text::agent::STEP_MARK_DOT_*` 且仅在 `can_toggle` 为真时展示 `Shift+Tab to toggle`；`draw_ai_web_prompt_label` 为 `Off` / `Unconfigured` 增加短文案降级。
- [x] **P2-7**：将新增样式与文案分别迁入 `src/ui/style/lx.rs`、`src/ui/text/web.rs`，并将 `Lx::is_web_home_toggleable` 迁入 `src/app/state/lx/web.rs`，使 `style.rs` 与 `text.rs` 回到 1000 行以内。
- [x] **P3-1 ~ P3-5**：`resume_session` 清理编辑残留态、`hint_y` 改用 `web_row.bottom() + 1`、复用 `AI_WEB_SYSTEM_PROMPT_CLOSE_TAG` 并移除死代码 `save_ai_web_prompts`、更新过时文档注释、补齐 `data-i18n` 与 Node/TUI 回归测试。

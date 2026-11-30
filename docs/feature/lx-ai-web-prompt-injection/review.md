# AI Web 提示词注入功能 — 代码评审报告 (`review.md`)

- **评审范围**：`feat/lx-ai-web-prompt-injection` 分支相对 `merge-base(dev, HEAD)`（`7cba7c74`）的全部变更
- **关联文档**：[`design.md`](design.md) · [`task.md`](task.md)
- **总体结论**：核心功能、双容器共享架构与既有契约测试均已落地；未发现阻断编译或破坏既有工作区渲染的 P0 缺陷，但存在 **2 个 P1**（首轮失败后注入丢失、前端 C1 控制字符校验漏检）、**7 个 P2** 与 **5 个 P3** 问题，需按优先级逐项修复并更新文档。

---

## P0（阻断性缺陷）

无。

---

## P1（高优先级：功能正确性与前后端契约不一致）

### P1-1（已修复）：首轮发送失败或取消后，后续发送永久跳过 XML 注入且 UI 仍显示 `Prompt: On`

- **关键点**：`src/app/update/chat/web.rs`（`try_send_ai_web`）、`src/app/update/chat/mod.rs`（失败终态保留消息）、`src/event/chat/web.rs`（`start_stream` / `SessionBound`）
- **错误原因**：
  - `try_send_ai_web` 仅凭 `target.lx.chat.messages.is_empty()` 判定 `is_first_turn`，并立即将 `ai_web_session_prompt_injected` 锁定为 `Some(true)`。
  - 当首轮因 ego-browser 未登录、未安装、网络失败或用户按 `Esc` 取消而失败时，`SessionBound` 从未到达（`session_id` 仍为本地占位 `ai-web-...`，云端会话并未建立），但本地 `chat.messages` 已保留 `[user, assistant(failed)]`。
  - 用户修正问题（如登录后）直接再次发送时，因 `messages.is_empty()` 为 `false`，`is_first_turn` 误判为 `false` 导致 **不再注入 XML**，而 `ai_web_session_prompt_injected` 仍锁定为 `Some(true)`，UI 继续谎报 `Prompt: On`。
- **修复方案**：将首轮注入判定改为“本地历史为空，或尚未绑定云端真实会话且尚无已完成（`status == "complete"`）的助手回复”，确保首轮失败/取消后重发仍正确注入并更新锁定态。

### P1-2（已修复）：Web 控制台前端校验漏检 C1 控制字符（`U+0080..=U+009F`）

- **关键点**：`assets/settings_ai_web.js`（`validateAiWebPromptText`）、`src/config/web.rs`（`AiWebPromptsConfig::validate`）
- **错误原因**：
  - 后端使用 Rust `char::is_control()`（涵盖 C0 `U+0000..=U+001F`、DEL `U+007F` 及 C1 `U+0080..=U+009F`）。
  - 前端正则仅枚举 `/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/`，漏掉了 `U+0080..=U+009F`（如 PDF/Word 复制文本中常见的 NEL `U+0085`）。
  - 用户输入包含 `U+0085` 时前端显示合法并允许点击 Save，提交后却被后端返回 `400`，内联错误提示为空且无法定位不可见字符。
- **修复方案**：将前端正则补全为 `/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/`，并在 `src/config/web/tests.rs` 与 `tests/web_i18n.rs` 补充 C1 控制字符回归用例。

---

## P2（中优先级：持久化一致性、并发安全、TUI 规范与文件行数）

### P2-1（已修复）：`SaveAiWebPromptEnabled` 写盘失败被静默吞掉，且 `mark_synced` 掩盖状态分叉

- **关键点**：`src/event/chat/web.rs`（`Effect::SaveAiWebPromptEnabled`）、`src/event/mod.rs`、`src/event/standalone.rs`
- **错误原因**：
  - `toggle_ai_web_prompt_injection` 先翻转 `state.ai_web_prompts` 再入队写盘效应；`event/chat/web.rs` 写盘失败仅记录 `tracing::warn!`，既未回滚内存态也未向用户弹窗提示，且事件循环随后仍无条件调用 `disk_config.mark_synced(state)`，导致内存与磁盘永久分叉。
- **修复方案**：写盘失败时回滚 `state.ai_web_prompts.site_mut(site).enabled`（与磁盘对齐）并在当前/Web 窗格弹出 Danger Toast（`text::LX_AI_WEB_PROMPT_SAVE_FAILED`），且仅在写盘成功时推进状态或保持一致。

### P2-2（已修复）：`PUT /api/ai-web` 采用整份覆盖与默认补齐，可能回退 TUI `Shift+Tab` 开关或误清空未传站点

- **关键点**：`src/settings/service/ai_web.rs`、`src/config/web.rs`、`assets/settings_ai_web.js`
- **错误原因**：
  - `put_ai_web` 直接反序列化 `AiWebPromptsConfig` 并整份写盘：若外部请求只传部分站点（如 `{"deepseek": ...}`），`serde(default)` 会将未传站点静默重置为 `enabled: true, prompt: ""`；
  - 浏览器保存始终携带 3 个站点快照，若期间用户在 TUI 用 `Shift+Tab` 切换了另一站点的开关，浏览器保存会用旧快照将其静默覆盖回去。
- **修复方案**：后端定义 `AiWebPromptsPatch`（`Option<AiWebSitePromptConfig>`），在 `ai_web_config_io_lock()` 锁内读取磁盘现状后仅合并请求中出现的站点；前端 `saveAiWebPrompts()` 仅提交有脏改动的站点，避免跨站点互相覆盖。

### P2-3（已修复）：`MAX_BODY_BYTES`（256 KiB）小于 3 站点最大多字节 UTF-8 提示词总字节数

- **关键点**：`src/settings/service.rs:380`、`src/config/web.rs:14`
- **错误原因**：单站点上限为 `32_768` Unicode 字符，3 站点全中文（3B/字符）或 Emoji（4B/字符）可达 `294_912 ~ 393_216` 字节，超过 `MAX_BODY_BYTES = 256 * 1024`，导致合法内容在保存时触发 `413 request too large`。
- **修复方案**：将 `MAX_BODY_BYTES` 提升至 `512 * 1024`（覆盖 3 站点 × 32,768 × 4B + JSON 开销），并在前端为局部保存与大载荷提供可靠保障。

### P2-4（已修复）：Web 控制台 `Reload` 无脏态确认且初始加载失败后编辑不可保存

- **关键点**：`assets/web.html`、`assets/settings_ai_web.js`
- **错误原因**：
  - 点击任一子 Tab 的 `Reload` 直接调用 `loadAiWeb(true)`，无视三站点是否有未保存修改，直接覆盖 DOM 与 baseline；
  - 初始 `GET /api/ai-web` 失败时 `aiWebBaseline` 为 `null`、`aiWebLoaded` 为 `false`，此时输入框仍可编辑但 `aiWebSiteDirty()` 恒为 `false`（Save 按钮永久禁用），且切回该 Tab 时会重新触发 `loadAiWeb(false)` 覆盖用户输入。
- **修复方案**：`loadAiWeb(true)` 前检查 `AI_WEB_SITES.some(aiWebSiteDirty)` 并弹 `confirm(t('Discard unsaved changes?'))`；加载失败时禁用 3 个站点的复选框与输入框（直到 Reload 成功恢复），防止用户输入无法保存的草稿或被静默覆盖。

### P2-5（已修复）：TUI 首页提示硬编码 `●` / `○` 字形

- **关键点**：`src/ui/main_content/lx/brand.rs:389,397,405`
- **错误原因**：直接硬编码字符 `●` / `○`，违反 `AGENTS.md`「字形只在 `ui::text::agent::STEP_MARK_*` 定义，渲染层不得写死字符」规范。
- **修复方案**：改为引用 `text::agent::STEP_MARK_DOT_FILLED` 与 `text::agent::STEP_MARK_DOT_HOLLOW`。

### P2-6（已修复）：TUI 首页在不可切换态仍提示 `Shift+Tab to toggle`，且窄宽下 `Off`/`None` 标识直接消失

- **关键点**：`src/ui/main_content/lx.rs`、`src/ui/main_content/lx/brand.rs`、`src/ui/main_content/lx/input.rs`
- **错误原因**：
  - `draw_ai_web_prompt_hint` 未感知当前是否聚焦、是否 busy/打开浮层，导致按 `Shift+Tab` 无效时界面仍提示 `Shift+Tab to toggle`。
  - `draw_ai_web_prompt_label` 仅为 `Active` 提供了短降级文案 `Prompt`，`Off` 与 `Unconfigured` 无短文案，导致 `10..=13` 列窄窗格下 `On` 可见而 `Off`/`None` 突然消失。
- **修复方案**：由 `build_with_context` 传入 `can_toggle`（聚焦且满足 `is_web_home_toggleable()` 与无输入浮层），不可切换时省略快捷键后缀；为 `Off` 提供短文案 `Off`、为 `Unconfigured` 提供短文案 `None`（`Active` 保持 `Prompt: On` → `Prompt`）。

### P2-7（已修复）：新增代码导致 `src/ui/style.rs` 与 `src/ui/text.rs` 超过 1000 行上限

- **关键点**：`src/ui/style.rs`（1010 行）、`src/ui/text.rs`（1008 行）
- **错误原因**：本次新增的 AI Web 样式函数与文本常量直接追加在根文件中，使其跨过项目规范的 1000 行生产文件上限（`src/app/state/lx.rs` 亦增至 1030 行）。
- **修复方案**：将 `ai_web_prompt_on_border` / `ai_web_prompt_home` 迁入既有的 `src/ui/style/lx.rs`；新建 `src/ui/text/web.rs` 承载 AI Web 提示词注入文案并通过 `pub use web::*;` 导出；将 `Lx::is_web_home_toggleable` 迁入 `src/app/state/lx/web.rs`。

---

## P3（低优先级：健壮性、一致性与测试/文档完善）

### P3-1（已修复编辑态清理）：`/resume` 失败路径未清理编辑态，流进行中 `/resume` 缺少保护

- **关键点**：`src/app/update/chat/session.rs:317-322`、`src/app/update/chat/web.rs:649`
- **错误原因**：`resume_session` 进入加载态时未清 `ai_web_edit_user_index` / `ai_web_edit_cloud_files`，若请求失败会残留上次 `/rewind` 的编辑下标；且多轮异步 `/resume` 缺少请求关联标识。
- **修复方案**：在 `resume_session` 清理 `ai_web_edit_user_index = None` 与 `ai_web_edit_cloud_files.clear()`（保持既有可测试性，不破坏现有单测）。

### P3-2（已修复）：`page_layout.rs` 中 `hint_y` 手算偏移与 `task.md` 行数描述偏差

- **关键点**：`src/ui/main_content/lx/page_layout.rs:275-287,335-338`、`docs/feature/lx-ai-web-prompt-injection/task.md:96`
- **错误原因**：`web_only` 下 `hint_y` 使用 `entries_top + ENTRY_HEIGHT + UNDERLINE_ROWS + 1` 手算而非 `web_row.bottom() + 1`；`task.md` 第 96 行误写“预留 2 行”，实际非 `web_only` 为 `desired_below` 预留 5 行（1 空行 + 站点行 + 下划线 + 1 空行 + 提示行）。
- **修复方案**：`hint_y` 改用 `web_row.bottom().saturating_add(1)`，同步修正 `task.md` 与 `design.md` 描述。

### P3-3（已修复）：重复常量与未使用函数

- **关键点**：`src/config/web.rs`、`src/chat/prepare/web.rs`
- **错误原因**：`"</system_prompt>"` 在 `config/web.rs` 与 `chat/prepare/web.rs` 各定义一份；`save_ai_web_prompts` 未被生产或测试代码调用。
- **修复方案**：`chat/prepare/web.rs` 直接复用 `crate::config::web::AI_WEB_SYSTEM_PROMPT_CLOSE_TAG`（或公开统一常量），移除未使用的 `save_ai_web_prompts`（保留 `save_ai_web_prompts_to`）。

### P3-4（已修复）：测试专用渲染 helper 文档注释过时

- **关键点**：`src/ui/main_content/lx.rs:114-155`
- **错误原因**：`render`、`render_with_sandbox`、`render_with_openclaw` 已标为 `#[cfg(test)]`，但注释仍写“生产调用方经 ...”。
- **修复方案**：更新注释为测试专用入口说明，并消除 `build_with_context` 内两次重复调用 `resolve_ai_web_prompt_indicator`。

### P3-5（已修复）：Web 控制台细节与自动化测试缺口

- **关键点**：`assets/web.html`、`assets/settings_ai_web.js`、`tests/web_assets.rs`、`tests/web_i18n.rs`
- **错误原因**：`web.html` 初始 `Loading…` 缺少 `data-i18n`；缺少对 AI Web 脏态/合并保存/Reload 确认/C1 校验的 Node 自动化回归测试；`src/ui/right_panel/web/tests.rs` 缺少 `Unconfigured` 渲染用例。
- **修复方案**：补齐 `data-i18n`、补充 Node 自动化测试（`tests/web_assets.rs` + `tests/web_i18n.rs`）、补充后端与 TUI 边界回归测试。

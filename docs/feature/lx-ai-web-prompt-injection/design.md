# AI Web 提示词注入功能 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/lx-ai-web-prompt-injection/`
- **关联任务清单**：[`task.md`](task.md)
- **覆盖范围**：
  - 独立 `lx` Web 模式（`src/ui/main_content/lx/`）
  - 右侧面板 `Web` Tab（`src/ui/right_panel/web.rs`，`Lx::web_only()`）
  - 统一 Web 控制台设置页（`assets/web.html` + `assets/settings_ai_web.js` + `src/settings/service/ai_web.rs`）
  - 持久化配置与热同步（`src/config/web.rs` + `src/event/config_reload/`）
- **当前状态**：已完成实现与评审修复（待用户运行 `cargo run` 验收及确认合并）

---

## 1. Grill Me 已确认需求与边界决策

以下 7 项核心边界均已通过 Grill Me 逐轮确认，作为实现与测试的唯一真相：

| 编号 | 决策维度 | 确认结论 |
| --- | --- | --- |
| **D1** | **注入时机** | 仅在新对话**首轮**注入一次；首轮发送进入对话后锁定本次会话的注入状态，第 2 轮及以后不再重复附加。使用 `/rewind` 撤回并重新编辑第 1 条用户消息（`messages` 归空且 `edit_user_index == Some(0)`）时，回到首页态并重新按当前开关生效。 |
| **D2** | **XML 标签与隐藏规则** | 发送给网页端（DeepSeek / Gemini / Grok）的文本使用 `<system_prompt source="lx-web">\n{prompt}\n</system_prompt>\n\n{user_prompt}`（若仅发文件/图片、正文为空，则仅发送标签块）。TUI 当前会话的用户消息只展示用户原始输入 `draft`；`/resume` 从云端拉回历史会话时自动识别并剥离用户消息开头的 `<system_prompt source="lx-web">...</system_prompt>`（不修改云端数据，不误删无 `source="lx-web"` 的普通用户文本）。 |
| **D3** | **3 份独立粒度** | 按 `AiWebSite` 三站点独立维护，共 3 份：`DeepSeek` 1 份、`Gemini` 1 份、`Grok` 1 份。同一站点内切换模型档位或思考等级（如 Gemini `3.8 Flash` / `3.1 Pro`、DeepSeek `deepthink` / `off`）共用该站点的提示词。 |
| **D4** | **TUI 两处视觉标记分工** | ① **Web 首页站点行正下方**（`DeepSeek · Gemini · Grok` 下方，与 Native/Hybrid 的 `AGENTS.md · mcp · skills` 层级对称，进入对话后随首页收起）：展示当前站点的提示词注入说明与 `Shift+Tab` 切换提示；② **lx 输入框右上角**（顶分割线 `rect.y` 右端、最右保留 1 列 `─`，与 Native/Hybrid 沙箱权限标签同位）：首页与对话中常驻显示当前注入态（`Prompt: On` / `Prompt: Off` / `Prompt: None`）；③ 底部状态行保持干净（仅显示模型与思考等级）。 |
| **D5** | **默认开关、空提示词与持久化** | 3 个站点各自独立记录开关状态，**默认均为开启（`enabled = true`）**。配置持久化到 `~/.lx-t[-dev]/config/web.json`；TUI 首页按 `Shift+Tab` 切换时同步写盘并热同步，浏览器设置页保存后热同步到运行中的 TUI（不影响已开始对话的锁定态）。提示词内容 trim 后为空的站点不注入 XML：首页下方显示 muted `No prompt configured`，输入框右上角显示 muted `Prompt: None`，按 `Shift+Tab` 不切为 `On`，在当前窗格内弹 Warning Toast `No prompt configured for <Site>`。 |
| **D6** | **Web 控制台设置页入口** | 在 `assets/web.html` 的 Settings 左侧栏新增可折叠分组 **`AI Web`**（复用 `Right Panel` 的 `.side-group-toggle` + `.side-group-children` + `.side-sub-tab` 模式），点击展开 3 个子 Tab：**`DeepSeek`**、**`Gemini`**、**`Grok`**。每个子 Tab 独立包含启用开关、多行提示词编辑器、字数统计、实时校验、脏点追踪与统一 Action Bar（Save / Reset）。 |
| **D7** | **`Shift+Tab` 触发边界与 `/report`** | 在 Web 首页（含 `/rewind` 撤回第 1 条消息回到空历史页），只要未打开输入浮层面板（`@` / `/` / refer / md / paste）且非 busy，**无论输入框是否已有草稿文本**，按 `Shift+Tab` 均可直接切换当前站点的提示词注入开关。独立 `lx` Web 模式与右侧栏 `Web` Tab 行为完全一致。进入对话后锁定，不再响应 `Shift+Tab`。`/report` 生成总结时跳过用户的 XML 注入提示词。 |

---

## 2. 现状核实与代码库约束（CodeGraph + Codebase Memory）

### 2.1 两种 Web 模式的共享架构

| 维度 | 独立 `lx` Web 模式 | 右侧面板 `Web` Tab |
| --- | --- | --- |
| 入口状态 | `pane.lx`（`entry == LxEntry::AiWeb`, `web_only == false`） | `state.right_web.lx`（`entry == LxEntry::AiWeb`, `web_only == true`） |
| 渲染入口 | `src/ui/standalone.rs:61` | `src/ui/right_panel/web.rs:26` |
| 底层渲染器 | `ui::main_content::lx::render_with_context`（原 `render_with_paste_items`） | 同左（完全共用） |
| 键盘派发 | `app::update::pane::apply_lx_input` | 同左（`active_lx_pane_id()` 返回 `right_web_id`） |
| 发送链路 | `app::update::chat::web::try_send_ai_web` → `Effect::StartAiWebStream` | 同左 |
| 首页站点槽 | `Layout::inventory`（高 `1 + UNDERLINE_ROWS = 2`） | `Layout::web_row`（高 `1 + UNDERLINE_ROWS = 2`） |

### 2.2 必须遵守的硬约束与测试红线

1. **边界纪律**：`app/`（纯状态与更新）与 `ui/`（纯渲染，禁止修改状态与 IO）严格隔离；所有 TUI 可见文案必须为英文，集中在 `src/ui/text.rs`；所有 TUI 颜色必须经 `src/ui/style.rs` 语义函数取用，不得硬编码颜色。
2. **Toast 归属**：Web 窗格内的提示必须走 `app::update::show_lx_toast(state, pane, ...)` 落在 `pane.lx.toast`，禁止使用全局 `AppState.toast`。
3. **`assets/` 契约红线**（来自 `tests/web_assets.rs`、`tests/web_i18n.rs`、`src/settings/service/tests/page.rs`）：
   - `assets/web.html` 脚本清单与 `tests/web_assets.rs::SCRIPTS` 顺序与数量必须完全一致。
   - 严禁在 `assets/*.js` 使用 `.innerHTML` 或外部 `http://` / `https://` URL；动态 DOM 一律用 `domEl` / `textContent`。
   - `assets/settings.css` 中 `border-radius` 出现次数被断言严格等于 `3`（且全部为 `50%`）——新增样式**禁止新增任何 `border-radius`**。
   - `assets/settings.css` 中 `#view-general, #view-model, #view-sandbox { overflow-y: auto; }` 被逐字断言——新增滚动规则必须另起一行 `#view-deepseek, #view-gemini, #view-grok { overflow-y: auto; }`。
   - `assets/web.html` 中 `<h1` 必须保持 `1` 个、`media="not all"` 必须保持 `4` 个；`data-i18n` 元素内禁止包含子 HTML 标签（分组头必须写成 `<span data-i18n>AI Web</span>`）。
   - `assets/i18n_dict.js` 必须为所有新增的 `data-i18n*` 文本与 JS 中 `t('...')` / `tf('...')` 字面量提供非空简体中文翻译，占位符 `{x}` 集合完全一致，无重复键。
   - Glass 主题 `.seg-pill` 依赖 `nav.side` 的 `offsetTop` 与子容器 `hidden` 属性——折叠分组必须使用 `hidden`，禁止给 `.side-group-children` 添加 `position` 或 `transform`。
   - 同步更新 `docs/standards/html-assets.md`、`docs/standards/project-directory-structure.md`、`docs/standards/tui-design-requirements.md`。

---

## 3. 架构与数据流总览

```text
                       ┌──────────────────────────────────────┐
                       │ ~/.lx-t[-dev]/config/web.json (0600) │
                       │  { deepseek, gemini, grok }          │
                       └──────────▲───────────────▲───────────┘
                                  │               │
      浏览器 Settings → AI Web     │               │  TUI 首页 Shift+Tab
      GET / PUT /api/ai-web       │               │  Effect::SaveAiWebPromptEnabled
    ┌─────────────────────────────┴────┐     ┌────┴──────────────────────────────┐
    │ src/settings/service/ai_web.rs   │     │ src/event/chat/web.rs (dispatch)  │
    │ + SettingsEvent::AiWebPromptsChanged   │ + ai_web_config_io_lock() RMW     │
    └─────────────────┬────────────────┘     │ + DiskConfigWatcher::mark_synced  │
                      │                      └────▲──────────────────────────────┘
                      ▼                           │
    ┌─────────────────────────────────────────────┴──────────────────────────────┐
    │ AppState.ai_web_prompts: AiWebPromptsConfig   (+ DiskConfigWatcher 热重载)  │
    └──────────────┬─────────────────────────────────────────┬───────────────────┘
                   │ (纯只读渲染)                             │ (首轮发送判定)
                   ▼                                         ▼
    ┌──────────────────────────────────┐      ┌──────────────────────────────────┐
    │ ui::main_content::lx             │      │ app::update::chat::web.rs        │
    │ - brand::draw_ai_web_prompt_hint │      │ - try_send_ai_web():             │
    │   (Web 首页站点行正下方)           │      │   1) messages 存干净 draft       │
    │ - input::draw_ai_web_prompt_label│      │   2) 首轮且启用+非空则            │
    │   (输入框顶边右上角常驻)           │      │      wrap_ai_web_prompt()        │
    │                                  │      │   3) 锁定 session_prompt_injected│
    │ (独立 lx 与右侧 Web Tab 共用)     │      │ - on_ai_web_session_loaded():    │
    └──────────────────────────────────┘      │   strip_ai_web_injected_prompt() │
                                              │   剥离 XML 并还原会话锁定态        │
                                              └──────────────────────────────────┘
```

---

## 4. 模块变更清单

| 文件 | 操作 | 职责说明 |
| --- | --- | --- |
| `src/config/web.rs` | **[新增]** | `AiWebSitePromptConfig`、`AiWebPromptsConfig`、校验/归一化、`config/web.json` 原子读写、`ai_web_config_io_lock()`、单站点开关 RMW 更新。 |
| `src/config/web/tests.rs` | **[新增]** | 配置序列化、默认值、校验（闭合标签/控制字符/超长）、原子读写与 RMW 并发保护测试。 |
| `src/config/mod.rs` | **[修改]** | 声明 `pub mod web;`。 |
| `src/chat/prepare/web.rs` | **[修改]** | 新增 `wrap_ai_web_prompt` 与 `strip_ai_web_injected_prompt` 纯函数及常量。 |
| `src/chat/prepare/tests.rs` | **[修改]** | 补充 XML 包裹、仅附件空文本、换行归一、`/resume` 剥离与防误伤单元测试。 |
| `src/app/state.rs` | **[修改]** | `AppState` 新增 `pub ai_web_prompts: AiWebPromptsConfig`，重导出 `AiWebPromptIndicator`。 |
| `src/app/state/lx.rs` | **[修改]** | `Lx` 新增 `pub ai_web_session_prompt_injected: Option<bool>`。 |
| `src/app/state/lx/web.rs` | **[修改]** | 新增 `AiWebPromptIndicator`、`resolve_ai_web_prompt_indicator()`、`Lx::is_web_home_toggleable()`；`Effect::is_ai_web` 纳入 `SaveAiWebPromptEnabled`。 |
| `src/app/effects.rs` | **[修改]** | 新增 `Effect::SaveAiWebPromptEnabled { site: AiWebSite, enabled: bool }`。 |
| `src/app/update/chat/web.rs` | **[修改]** | 首轮发送注入 XML（消息保留原 `draft`）、锁定 `ai_web_session_prompt_injected`、`/rewind` 归空复位、`/resume` 剥离 XML 并还原锁定态、新增 `toggle_ai_web_prompt_injection()`。 |
| `src/app/update/chat/mod.rs` | **[修改]** | 导出 `toggle_ai_web_prompt_injection`。 |
| `src/app/update/chat/session.rs` | **[修改]** | `new_session`、`on_session_deleted` 等复位 `ai_web_session_prompt_injected = None`。 |
| `src/app/update/pane/entry.rs` | **[修改]** | `set_lx_entry`、`set_ai_web_site` 复位 `ai_web_session_prompt_injected = None`。 |
| `src/app/update/pane.rs` | **[修改]** | `apply_lx_input` 增加 Web 首页 `LxInput::PrevStep`（`Shift+Tab`）分支。 |
| `src/event/chat/web.rs` | **[修改]** | `dispatch` 处理 `Effect::SaveAiWebPromptEnabled`（持锁 RMW 写回 `config/web.json`）。 |
| `src/event/config_reload/mod.rs` | **[修改]** | `ConfigPaths` / `DiskConfigWatcher` / `ReloadReport` 纳入 `config/web.json`；新增 `has_save_ai_web_prompt_enabled()`。 |
| `src/event/inventory.rs` | **[修改]** | `drain_settings_events` 处理 `SettingsEvent::AiWebPromptsChanged`。 |
| `src/event/mod.rs` & `src/event/standalone.rs` | **[修改]** | 启动加载 `state.ai_web_prompts`；`SaveAiWebPromptEnabled` 后 `mark_synced`。 |
| `src/ui/text/web.rs` | **[新增]** | 新增提示词注入英文常量（含窄宽短文案、保存失败提示）与 `lx_ai_web_prompt_not_configured(site)`（经 `src/ui/text.rs` 重导出）。 |
| `src/ui/style/lx.rs` | **[修改]** | 新增 `ai_web_prompt_on_border`、`ai_web_prompt_home` 语义样式函数（经 `src/ui/style.rs` 重导出）。 |
| `src/ui/main_content/lx/input.rs` | **[修改]** | 新增 `draw_ai_web_prompt_label()` 在输入框顶边右上角绘制注入状态标识。 |
| `src/ui/main_content/lx/page_layout.rs` | **[修改]** | `Layout` 新增 `web_prompt_hint: Option<Rect>`，同时适配独立 `lx` Web 与 `web_only` 右侧面板。 |
| `src/ui/main_content/lx/brand.rs` | **[修改]** | 新增 `draw_ai_web_prompt_hint()` 绘制 Web 站点行下方的提示词注入说明标记。 |
| `src/ui/main_content/lx.rs` | **[修改]** | 新增 `LxRenderContext` 与 `render_with_context()`，在首页与聊天态绘制右上角标识，在首页绘制下方说明。 |
| `src/ui/standalone.rs` & `src/ui/right_panel/web.rs` | **[修改]** | 改调 `render_with_context` 传入 `&state.ai_web_prompts`。 |
| `src/settings/service/ai_web.rs` | **[新增]** | `GET /api/ai-web` 与 `PUT /api/ai-web` 处理器（支持 `AiWebPromptsPatch` 按站点合并写盘，鉴权/同源由上层 `route` 统一保障）。 |
| `src/settings/service.rs` | **[修改]** | 新增 `SettingsEvent::AiWebPromptsChanged`、`ServiceState::ai_web_path()`，并将 `MAX_BODY_BYTES` 提升至 `512 * 1024`。 |
| `src/settings/service/handlers.rs` | **[修改]** | 注册 `/api/ai-web` 路由。 |
| `src/settings/service/page.rs` | **[修改]** | 静态资源白名单登记 `/settings_ai_web.js`。 |
| `assets/web.html` | **[修改]** | Settings 侧栏新增可折叠分组 `AI Web`（子 Tab `DeepSeek` / `Gemini` / `Grok`）、3 个 `<section>` 视图与 `<script src="/settings_ai_web.js">`。 |
| `assets/settings.js` | **[修改]** | `SIDE_GROUPS` 新增 `'ai-web'`，`TAB_KEYS` 新增三子 Tab，`showTab` 懒加载，`initSettingsView` 同步分组态。 |
| `assets/settings_ai_web.js` | **[新增]** | 3 站点表单读写、实时字数/闭合标签校验、脏点追踪、统一保存、单站点重置、`i18n` 重绘保留草稿。 |
| `assets/settings.css` | **[修改]** | 新增 3 视图纵向滚动规则与字数/错误行微调样式（不增加 `border-radius`）。 |
| `assets/i18n_dict.js` | **[修改]** | 补齐所有新增英文键的简体中文翻译。 |
| `tests/web_assets.rs` & `src/settings/service/tests/` | **[修改]** | 更新 `SCRIPTS` 清单，新增 `AI Web` 侧栏分组、DOM 契约与 `/api/ai-web` 接口测试。 |
| `docs/standards/{html-assets,project-directory-structure,tui-design-requirements}.md` | **[修改]** | 同步新资源文件、目录结构与 TUI Web 提示词注入交互规范。 |

---

## 5. 核心模块详细设计与关键代码

### 5.1 持久化配置模型：`src/config/web.rs`

配置文件路径：`~/.lx-t/config/web.json`（开发模式 `~/.lx-t-dev/config/web.json`），与 `config/todo.json`、`config/openclaw.json` 同目录规范。

**JSON Schema 示例：**
```json
{
  "deepseek": {
    "enabled": true,
    "prompt": "Answer concisely with key takeaways first."
  },
  "gemini": {
    "enabled": true,
    "prompt": ""
  },
  "grok": {
    "enabled": false,
    "prompt": "Summarize recent developments in chronological order."
  }
}
```

**关键数据结构与方法：**
```rust
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::app::state::AiWebSite;

use super::{ConfigError, user_data_root};

/// 单份 Web 注入提示词的字符上限（防止误贴超大文本卡死浏览器输入框）。
pub const AI_WEB_PROMPT_MAX_CHARS: usize = 32_768;

/// 闭合 XML 标记（大小写不敏感校验，禁止出现在提示词正文中以确保 `/resume` 剥离无歧义）。
const FORBIDDEN_CLOSE_TAG: &str = "</system_prompt>";

fn default_true() -> bool {
    true
}

/// 单个 AI Web 站点的提示词注入配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiWebSitePromptConfig {
    /// 是否默认开启提示词注入（三个站点默认均为 true）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 注入提示词正文（为空或仅空白时视为未配置，不注入 XML）。
    #[serde(default)]
    pub prompt: String,
}

impl Default for AiWebSitePromptConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prompt: String::new(),
        }
    }
}

/// 三个 AI Web 站点的独立提示词注入配置（持久化至 `config/web.json`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiWebPromptsConfig {
    #[serde(default)]
    pub deepseek: AiWebSitePromptConfig,
    #[serde(default)]
    pub gemini: AiWebSitePromptConfig,
    #[serde(default)]
    pub grok: AiWebSitePromptConfig,
}

impl AiWebPromptsConfig {
    /// 按站点读取只读配置。
    pub fn site(&self, site: AiWebSite) -> &AiWebSitePromptConfig {
        match site {
            AiWebSite::Deepseek => &self.deepseek,
            AiWebSite::Gemini => &self.gemini,
            AiWebSite::Grok => &self.grok,
        }
    }

    /// 按站点读取可变配置。
    pub fn site_mut(&mut self, site: AiWebSite) -> &mut AiWebSitePromptConfig {
        match site {
            AiWebSite::Deepseek => &mut self.deepseek,
            AiWebSite::Gemini => &mut self.gemini,
            AiWebSite::Grok => &mut self.grok,
        }
    }

    /// 指定站点是否配置了非空提示词。
    pub fn has_prompt(&self, site: AiWebSite) -> bool {
        !self.site(site).prompt.trim().is_empty()
    }

    /// 若指定站点已配置非空提示词且开关开启，返回去除首尾空白后的注入正文；否则返回 None。
    pub fn active_prompt(&self, site: AiWebSite) -> Option<&str> {
        let cfg = self.site(site);
        if !cfg.enabled {
            return None;
        }
        let trimmed = cfg.prompt.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    /// 归一化换行符（`\r\n` / `\r` → `\n`）。
    pub fn normalize(&mut self) {
        for site in AiWebSite::ALL {
            let prompt = &mut self.site_mut(site).prompt;
            if prompt.contains('\r') {
                *prompt = prompt.replace("\r\n", "\n").replace('\r', "\n");
            }
        }
    }

    /// 校验所有站点的提示词：禁止闭合标签、非法控制字符与超长文本。
    pub fn validate(&self) -> Result<(), ConfigError> {
        for site in AiWebSite::ALL {
            let name = match site {
                AiWebSite::Deepseek => "deepseek",
                AiWebSite::Gemini => "gemini",
                AiWebSite::Grok => "grok",
            };
            let prompt = &self.site(site).prompt;
            if prompt.chars().count() > AI_WEB_PROMPT_MAX_CHARS {
                return Err(ConfigError::Invalid(format!(
                    "{name}.prompt exceeds max length of {AI_WEB_PROMPT_MAX_CHARS} characters"
                )));
            }
            if prompt
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            {
                return Err(ConfigError::Invalid(format!(
                    "{name}.prompt contains unsupported control characters"
                )));
            }
            if prompt.to_ascii_lowercase().contains(FORBIDDEN_CLOSE_TAG) {
                return Err(ConfigError::Invalid(format!(
                    "{name}.prompt must not contain {FORBIDDEN_CLOSE_TAG}"
                )));
            }
        }
        Ok(())
    }
}

/// 进程内 `config/web.json` 读写锁（避免 Web 服务与 TUI `Shift+Tab` 并发写盘互相覆盖）。
pub fn ai_web_config_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// `config/web.json` 默认路径。
pub fn ai_web_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("web.json"))
}

/// 仅更新单个站点的 `enabled` 开关（持锁 RMW，保留其它站点及最新磁盘提示词文本）。
pub fn update_ai_web_prompt_enabled_at(
    path: &Path,
    site: AiWebSite,
    enabled: bool,
) -> Result<AiWebPromptsConfig, ConfigError> {
    let _guard = ai_web_config_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_ai_web_prompts_or_default(path)?;
    cfg.site_mut(site).enabled = enabled;
    save_ai_web_prompts_to(path, &cfg)?;
    Ok(cfg)
}
```

**原子写入说明**：
- `save_ai_web_prompts_to(path, config)` 先 `clone` → `normalize()` → `validate()`，序列化为 pretty JSON + 尾换行，复用 `super::openclaw::write_private_file_atomic(path, &body)`（先建 0600 同目录临时文件再 `rename`），保证异常断电不留半截 JSON。
- `load_ai_web_prompts_or_default(path)`：文件不存在返回 `Ok(AiWebPromptsConfig::default())`（三站点默认 `enabled: true, prompt: ""`）；文件存在但 JSON 非法或校验失败返回 `Err`，由调用方保留上次有效内存态并告警。

---

### 5.2 XML 包装与 `/resume` 剥离：`src/chat/prepare/web.rs`

**核心约束**：
- 发送端：只有在 `is_first_turn == true` 且 `active_prompt(site)` 返回 `Some(prompt)` 时包裹 XML。
- 剥离端：对云端返回的空白归一化（`\r\n`、前导空白、单/双换行）具备容错性；**绝不**误伤不带 `source="lx-web"` 的 `<system_prompt>` 文本。

**关键代码：**
```rust
/// AI Web 注入提示词的 XML 起始标签（带 `source="lx-web"` 以与用户手写标签区分）。
pub const AI_WEB_SYSTEM_PROMPT_OPEN_TAG: &str = "<system_prompt source=\"lx-web\">";
/// AI Web 注入提示词的 XML 闭合标签。
pub const AI_WEB_SYSTEM_PROMPT_CLOSE_TAG: &str = "</system_prompt>";

/// 将站点提示词以 XML 标签前置拼接到首轮发往网页端的消息正文。
///
/// - `injected_prompt` trim 后为空时原样返回 `user_prompt`；
/// - `user_prompt` trim 后为空（例如仅上传文件/图片）时仅返回 XML 标签块，不附加多余空行。
pub fn wrap_ai_web_prompt(injected_prompt: &str, user_prompt: &str) -> String {
    let normalized = injected_prompt
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let injected = normalized.trim();
    if injected.is_empty() {
        return user_prompt.to_string();
    }
    let block = format!(
        "{AI_WEB_SYSTEM_PROMPT_OPEN_TAG}\n{injected}\n{AI_WEB_SYSTEM_PROMPT_CLOSE_TAG}"
    );
    if user_prompt.trim().is_empty() {
        block
    } else {
        format!("{block}\n\n{user_prompt}")
    }
}

/// 剥离用户消息开头的 `<system_prompt source="lx-web">...</system_prompt>` 块。
///
/// 返回 `(剥离后的正文, 是否命中并剥离)`。
/// 仅当消息开头（忽略前导空白）完整匹配起始与闭合标签时剥离；未匹配时原样返回且标记为 `false`。
pub fn strip_ai_web_injected_prompt(raw: &str) -> (String, bool) {
    let trimmed = raw.trim_start();
    let Some(after_open) = trimmed.strip_prefix(AI_WEB_SYSTEM_PROMPT_OPEN_TAG) else {
        return (raw.to_string(), false);
    };
    // 起始标签后必须紧跟换行或直接闭合（防止匹配 `<system_prompt source="lx-web">extra` 伪造前缀）
    if !after_open.is_empty()
        && !after_open.starts_with('\n')
        && !after_open.starts_with("\r\n")
        && !after_open.starts_with(AI_WEB_SYSTEM_PROMPT_CLOSE_TAG)
    {
        return (raw.to_string(), false);
    }
    let Some(close_idx) = after_open.find(AI_WEB_SYSTEM_PROMPT_CLOSE_TAG) else {
        return (raw.to_string(), false);
    };
    let rest = &after_open[close_idx + AI_WEB_SYSTEM_PROMPT_CLOSE_TAG.len()..];
    let cleaned = rest.trim_start_matches(['\r', '\n']);
    (cleaned.to_string(), true)
}
```

**边界用例矩阵：**

| 输入场景 | `wrap_ai_web_prompt` 输出 | `strip_ai_web_injected_prompt` 还原 |
| --- | --- | --- |
| 普通首轮文本 + 启用非空提示词 | `<system_prompt source="lx-web">\n...\n</system_prompt>\n\n帮我写SQL` | `("帮我写SQL", true)` |
| 仅上传图片（`user_prompt == ""`）+ 启用非空提示词 | `<system_prompt source="lx-web">\n...\n</system_prompt>` | `("", true)` |
| 提示词关闭或为空 | 原 `user_prompt` | `(raw, false)` |
| 用户正文包含多行代码与缩进 | 标签后 `\n\n` 保留正文首行缩进（`trim_start_matches(['\r', '\n'])` 不吞空格/Tab） | 完整保留正文缩进 |
| 用户手写 `<system_prompt>hello</system_prompt>` | 无 `source="lx-web"` | 原样保留，返回 `(raw, false)` |
| 云端把 `\n\n` 折成 `\r\n` 或单个 `\n` | 任意数量 `\r`/`\n` 均安全剥离 | 干净还原正文 |

---

### 5.3 状态机、发送、`/rewind`、`/resume` 与 `Shift+Tab`

#### 5.3.1 状态字段与枚举（`src/app/state/lx.rs` & `src/app/state/lx/web.rs`）

```rust
/// AI Web 提示词注入的 UI 展示三态（纯派生，供首页下方说明与输入框右上角标识共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiWebPromptIndicator {
    /// 首页已配置且开启，或当前会话首轮已注入。
    Active,
    /// 首页已配置但手动关闭，或当前会话首轮未注入。
    Off,
    /// 首页当前站点未配置提示词（trim 后为空）。
    Unconfigured,
}

/// 计算当前 AI Web 窗格应显示的提示词注入状态。
///
/// - 对话中（`ai_web_session_prompt_injected == Some(b)`）：锁定展示本次对话首轮的真实注入结果；
/// - 首页态（`None`）：实时读取全局 `AiWebPromptsConfig` 中当前站点的配置与开关状态。
pub fn resolve_ai_web_prompt_indicator(
    lx: &Lx,
    prompts: &crate::config::web::AiWebPromptsConfig,
) -> AiWebPromptIndicator {
    if let Some(injected) = lx.ai_web_session_prompt_injected {
        return if injected {
            AiWebPromptIndicator::Active
        } else {
            AiWebPromptIndicator::Off
        };
    }
    if !prompts.has_prompt(lx.ai_web_site) {
        AiWebPromptIndicator::Unconfigured
    } else if prompts.site(lx.ai_web_site).enabled {
        AiWebPromptIndicator::Active
    } else {
        AiWebPromptIndicator::Off
    }
}
```

在 `Lx`（`src/app/state/lx.rs`）上新增：
```rust
/// 当前 AI Web 会话首轮是否已注入提示词；首页未开始对话时为 `None`（随全局开关实时联动），
/// 首轮发送或 `/resume` 加载云端历史后锁定为 `Some(bool)`。
pub ai_web_session_prompt_injected: Option<bool>,
```
以及：
```rust
/// 当前是否允许在 Web 首页用 `Shift+Tab` 切换提示词注入开关。
///
/// 相比 `is_home()`：
/// 1. 允许输入框非空（用户已打草稿仍可一键切换）；
/// 2. 允许 `/rewind` 撤回第 1 轮后 `messages.is_empty()` 且保留 `session_id` 的首页态。
pub fn is_web_home_toggleable(&self) -> bool {
    self.entry == LxEntry::AiWeb
        && self.chat.messages.is_empty()
        && self.chat.notices.is_empty()
        && !self.chat.loading_session
        && !self.chat.request.is_busy()
        && self.web_report.is_none()
        && self.task.is_none()
        && self.approvals.is_empty()
        && self.ask.is_none()
}
```

**必须同步复位 `ai_web_session_prompt_injected = None` 的全部位置：**
1. `Lx::build()`（构造初始值）
2. `app::update::chat::session::new_session()`（`/new` 或 `/clear`）
3. `app::update::chat::session::on_session_deleted()`（删除当前会话）
4. `app::update::pane::entry::set_lx_entry()`（跨入口切换）
5. `app::update::pane::entry::set_ai_web_site()`（切换 DeepSeek / Gemini / Grok）
6. `app::update::chat::web::rewind_ai_web()`（当截断后 `target.lx.chat.messages.is_empty()` 时复位为 `None`；若仍有多轮历史则保留原锁定态）

#### 5.3.2 首轮发送与 `/resume` 剥离（`src/app/update/chat/web.rs`）

1. **`try_send_ai_web` 关键片段**：
```rust
// 先做空消息校验（避免空输入误发送裸 <system_prompt>）
if prepared.web_prompt.is_empty() && prepared.files.is_empty() && prepared.keep_files.is_empty() {
    return false;
}
state.prompt_history.record(&draft);

// 读取站点与首轮注入判定（必须在写入 messages 之前判断）
let (site, is_first_turn) = match state.pane_anywhere(pane) {
    Some(target) => (target.lx.ai_web_site, target.lx.chat.messages.is_empty()),
    None => return false,
};
let injected_prompt = is_first_turn
    .then(|| state.ai_web_prompts.active_prompt(site).map(str::to_string))
    .flatten();
let wire_prompt = match injected_prompt.as_deref() {
    Some(sys) => crate::chat::prepare::web::wrap_ai_web_prompt(sys, &prepared.web_prompt),
    None => prepared.web_prompt,
};

let Some(target) = state.pane_mut_anywhere(pane) else {
    return false;
};
if is_first_turn {
    target.lx.ai_web_session_prompt_injected = Some(injected_prompt.is_some());
}
// ChatMessageView 写入原样 `draft`（完全不包含 XML 注入内容）
// Effect::StartAiWebStream 写入 `prompt: wire_prompt`
```

2. **`on_ai_web_session_loaded`（`/resume` 恢复云端历史）关键片段**：
```rust
let mut first_user_injected: Option<bool> = None;
for (idx, item) in messages.into_iter().enumerate() {
    if item.role == "user" {
        let (stripped_text, was_injected) =
            crate::chat::prepare::web::strip_ai_web_injected_prompt(&item.text);
        if first_user_injected.is_none() {
            first_user_injected = Some(was_injected);
        }
        let mut raw_content = if stripped_text.trim().is_empty() {
            String::new()
        } else {
            stripped_text.trim_end().to_string()
        };
        // ... 后接既有 @[refer-*] 附件标记拼装逻辑不变 ...
    }
    // ...
}
target.lx.ai_web_session_prompt_injected = first_user_injected;
```

3. **`toggle_ai_web_prompt_injection`（`Shift+Tab` 响应函数）**：
```rust
/// Web 首页按 `Shift+Tab` 切换当前站点的提示词注入开关。
///
/// - 当前站点未配置提示词时：不切为 On，并在当前窗格内弹 Warning Toast；
/// - 已配置提示词时：翻转该站点 `enabled` 开关并入队 `Effect::SaveAiWebPromptEnabled` 持久化。
pub fn toggle_ai_web_prompt_injection(state: &mut AppState, pane: PaneId) -> bool {
    let Some(site) = state
        .pane_anywhere(pane)
        .filter(|target| target.lx.is_web_home_toggleable())
        .map(|target| target.lx.ai_web_site)
    else {
        return false;
    };
    if !state.ai_web_prompts.has_prompt(site) {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                text::lx_ai_web_prompt_not_configured(site),
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return true;
    }
    let next_enabled = !state.ai_web_prompts.site(site).enabled;
    state.ai_web_prompts.site_mut(site).enabled = next_enabled;
    state.effects.push(Effect::SaveAiWebPromptEnabled {
        site,
        enabled: next_enabled,
    });
    true
}
```

4. **`src/app/update/pane.rs` 的 `Shift+Tab` 键盘路由**：
紧跟 `Automation` 的 `LxInput::PrevStep` 分支（第 664 行后）：
```rust
// AI Web 首页下 Shift+Tab（`PrevStep`）在无输入面板打开时切换当前站点的提示词注入开关；
// 允许输入框内已有草稿文本，`@` 提及、refer、`/` 与粘贴面板打开时不穿透。
LxInput::PrevStep
    if lx.is_web_home_toggleable()
        && !lx.shell_mode()
        && !lx.mention_visible()
        && !lx.refer_active()
        && lx.slash.is_none()
        && lx.panel.is_none()
        && lx.paste_panel().is_none()
        && lx.text_paste_panel().is_none() =>
{
    super::chat::toggle_ai_web_prompt_injection(state, pane_id);
}
```

---

### 5.4 TUI 视觉与布局设计

#### 5.4.1 视觉效果图（独立 `lx` Web 与右侧 `Web` Tab）

**独立 `lx` Web 首页（已配置且开启）：**
```text
                        [LX Logo]
       Tip: Chat with DeepSeek / Gemini / Grok in browser
           Native · Hybrid · Automation · Web
                                          ───
                  DeepSeek · Gemini · Grok
         ● Prompt injection: On · Shift+Tab to toggle

──────────────────────────────────────────────Prompt: On─
> Ask anything...
─────────────────────────────────────────────────────────
DeepSeek · deepthink
```

**右侧面板 `Web` Tab 首页（`web_only`，已配置但关闭）：**
```text
                       [LX Web]
       Tip: Chat with DeepSeek / Gemini / Grok in browser
                  DeepSeek · Gemini · Grok
                  ────────
        ○ Prompt injection: Off · Shift+Tab to toggle

─────────────────────────────────────────────Prompt: Off─
> Ask anything...
─────────────────────────────────────────────────────────
DeepSeek · deepthink
```

**对话进行中 / 历史聊天态（首页收起，输入框右上角常驻锁定态）：**
```text
  You
  帮我分析这段日志
                                      (不显示任何 XML 注入内容)
  DeepSeek
  ● 根因分析如下...

──────────────────────────────────────────────Prompt: On─
> 继续追问...
─────────────────────────────────────────────────────────
DeepSeek · deepthink
```

#### 5.4.2 渲染上下文重构：`LxRenderContext`（`src/ui/main_content/lx.rs`）

为避免 `render_with_paste_items` 参数膨胀超过 clippy 上限，新增轻量借用上下文结构体：
```rust
/// lx 页渲染只读上下文（生产调用方经 `render_with_context` 传入，不修改任何状态）。
pub struct LxRenderContext<'a> {
    pub sandbox_mode: crate::config::sandbox::SandboxMode,
    pub openclaw: Option<OpenClawUiContext<'a>>,
    pub custom_paste_items: &'a [crate::config::paste::CustomPasteItem],
    pub ai_web_prompts: &'a crate::config::web::AiWebPromptsConfig,
}
```
- 仅 `src/ui/standalone.rs` 与 `src/ui/right_panel/web.rs` 两处生产调用方改调 `render_with_context`；
- 既有 `render_with_paste_items` / `render_with_openclaw` / `render_with_sandbox` / `render` 保持为默认空 `AiWebPromptsConfig` 的薄包装，零破坏既有测试。

#### 5.4.3 首页布局预留（`src/ui/main_content/lx/page_layout.rs`）

- `Layout` 新增字段：`pub web_prompt_hint: Option<Rect>`（默认 `None`）。
- `desired_below` 扩展：
  - `lx.web_only`：`1 + 1 = 2` 行（1 行呼吸空行 + 1 行注入说明）；
  - `!lx.web_only && lx.entry == LxEntry::AiWeb`：`1 + 1 + brand::UNDERLINE_ROWS + 2`（在原站点行 2 行基础上再预留 1 行呼吸空行 + 1 行注入说明）。
- `web_prompt_hint` 落位规则：
  - `lx.web_only`：`hint_y = entries_top + ENTRY_HEIGHT + brand::UNDERLINE_ROWS + 1`；若 `hint_y < top_limit` 则 `Some(Rect::new(content_x, hint_y, content_w, 1))`；
  - `!lx.web_only && lx.entry == LxEntry::AiWeb`：在 `out.inventory` 存在时，`hint_y = inv.y + inv.height + 1`（若 `inv.height == 1 + UNDERLINE_ROWS`）；若 `hint_y < top_limit` 则 `Some(Rect::new(content_x, hint_y, content_w, 1))`；
  - **关键保护**：不修改 `out.web_row` 与 `out.inventory` 的高度计算，确保 `brand::place_ai_web_sites` 与 `ai_web_site_hit` 几何与鼠标命中完全零漂移！窄高终端下若 `hint_y >= top_limit`，优雅省略提示行，保证站点选择行与输入框完整可用。

#### 5.4.4 输入框右上角标识（`src/ui/main_content/lx/input.rs`）

与 `draw_top_rule_labels` 完全对齐（无外侧空格、无背景色、最右保留 1 列 `─`、左侧至少保留 `INPUT_PREFIX` 列 `─`）：
```rust
/// 在 AI Web 输入框顶边框（`rect.y`）右上角绘制提示词注入状态标签
/// （无外侧空格、无背景色、最右侧保留 1 列 `─`；窄宽自动降级或隐藏）。
pub(super) fn draw_ai_web_prompt_label(
    grid: &mut Grid,
    rect: ratatui::layout::Rect,
    indicator: crate::app::state::AiWebPromptIndicator,
) {
    if rect.width == 0 || rect.height < 3 {
        return;
    }
    let candidates: &[&str] = match indicator {
        crate::app::state::AiWebPromptIndicator::Active => &[
            text::LX_AI_WEB_PROMPT_BADGE_ON,
            text::LX_AI_WEB_PROMPT_BADGE_ON_SHORT,
        ],
        crate::app::state::AiWebPromptIndicator::Off => &[text::LX_AI_WEB_PROMPT_BADGE_OFF],
        crate::app::state::AiWebPromptIndicator::Unconfigured => {
            &[text::LX_AI_WEB_PROMPT_BADGE_NONE]
        }
    };
    let label_style = style::ai_web_prompt_on_border(indicator);
    for label in candidates {
        let label_w = u16::try_from(display_width(label)).unwrap_or(u16::MAX);
        if rect.width > label_w.saturating_add(INPUT_PREFIX) {
            let x = rect.right().saturating_sub(label_w).saturating_sub(1);
            grid.put(x, rect.y, label, label_style);
            break;
        }
    }
}
```
在 `src/ui/main_content/lx.rs` 的**首页渲染分支（`build_with_context`）**与**聊天渲染分支（`build_chat`）**两处统一调用：
```rust
if lx.entry.uses_local_chat() {
    // 既有 sandbox + cwd 标签
} else if lx.entry == LxEntry::AiWeb {
    let indicator = crate::app::state::resolve_ai_web_prompt_indicator(lx, ctx.ai_web_prompts);
    input::draw_ai_web_prompt_label(&mut grid, input, indicator);
}
```

#### 5.4.5 首页站点下方说明行（`src/ui/main_content/lx/brand.rs`）

```rust
/// 绘制 AI Web 首页站点行正下方的提示词注入状态说明（居中，窄宽先省略快捷键提示再截断）。
pub(super) fn draw_ai_web_prompt_hint(
    grid: &mut Grid,
    rect: Rect,
    indicator: crate::app::state::AiWebPromptIndicator,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let primary_style = style::ai_web_prompt_home(indicator);
    let (primary, suffix) = match indicator {
        AiWebPromptIndicator::Active => (
            format!("● {}", text::LX_AI_WEB_PROMPT_HOME_ON),
            Some(format!(
                " {} {}",
                text::LX_ENTRY_SEPARATOR,
                text::LX_AI_WEB_PROMPT_HOME_TOGGLE_HINT
            )),
        ),
        AiWebPromptIndicator::Off => (
            format!("○ {}", text::LX_AI_WEB_PROMPT_HOME_OFF),
            Some(format!(
                " {} {}",
                text::LX_ENTRY_SEPARATOR,
                text::LX_AI_WEB_PROMPT_HOME_TOGGLE_HINT
            )),
        ),
        AiWebPromptIndicator::Unconfigured => (
            format!("○ {}", text::LX_AI_WEB_PROMPT_HOME_NONE),
            None,
        ),
    };
    let primary_w = primary.width();
    let suffix_w = suffix.as_ref().map_or(0, |s| s.width());
    let show_suffix = suffix.is_some() && primary_w + suffix_w <= usize::from(rect.width);
    if show_suffix {
        let total_w = u16::try_from(primary_w + suffix_w).unwrap_or(rect.width);
        let x = rect.x + rect.width.saturating_sub(total_w) / 2;
        grid.put(x, rect.y, &primary, primary_style);
        if let Some(suf) = suffix.as_deref() {
            grid.put(
                x.saturating_add(u16::try_from(primary_w).unwrap_or(0)),
                rect.y,
                suf,
                style::muted(),
            );
        }
    } else {
        let clipped = text::truncate_to_width(&primary, usize::from(rect.width));
        let clipped_w = u16::try_from(clipped.width()).unwrap_or(rect.width);
        let x = rect.x + rect.width.saturating_sub(clipped_w) / 2;
        grid.put(x, rect.y, &clipped, primary_style);
    }
}
```

#### 5.4.6 样式定义（`src/ui/style.rs`）

```rust
/// AI Web 输入框顶边框提示词注入状态色（显式去掉 DIM/BOLD、无背景色，与 `sandbox_mode_on_border` 一致）：
/// `Active` 亮绿、`Off` / `Unconfigured` 边框次要灰。
pub fn ai_web_prompt_on_border(indicator: crate::app::state::AiWebPromptIndicator) -> Style {
    match indicator {
        crate::app::state::AiWebPromptIndicator::Active => Style::default()
            .fg(Color::Green)
            .remove_modifier(Modifier::DIM)
            .remove_modifier(Modifier::BOLD),
        crate::app::state::AiWebPromptIndicator::Off
        | crate::app::state::AiWebPromptIndicator::Unconfigured => muted_on_border(),
    }
}

/// AI Web 首页站点下方提示词注入说明主文案色：`Active` 亮绿、其余 `muted`。
pub fn ai_web_prompt_home(indicator: crate::app::state::AiWebPromptIndicator) -> Style {
    match indicator {
        crate::app::state::AiWebPromptIndicator::Active => {
            Style::default().fg(Color::Green).remove_modifier(Modifier::DIM)
        }
        crate::app::state::AiWebPromptIndicator::Off
        | crate::app::state::AiWebPromptIndicator::Unconfigured => muted(),
    }
}
```

---

### 5.5 事件层同步与热重载

1. **`src/event/chat/web.rs`**：
   - `dispatch` 新增分支：
     ```rust
     Effect::SaveAiWebPromptEnabled { site, enabled } => {
         match crate::config::web::ai_web_config_path() {
             Ok(path) => {
                 if let Err(error) =
                     crate::config::web::update_ai_web_prompt_enabled_at(&path, site, enabled)
                 {
                     tracing::warn!(%error, ?site, "saving ai web prompt toggle failed");
                 }
             }
             Err(error) => tracing::warn!(%error, "ai web config path unavailable"),
         }
         false
     }
     ```
2. **`src/event/config_reload/mod.rs`**：
   - `ConfigPaths` 新增 `ai_web: Option<PathBuf>`（来自 `crate::config::web::ai_web_config_path().ok()`）。
   - `DiskConfigWatcher` 新增 `ai_web: Option<FileStamp>`。
   - `ReloadReport` 新增 `pub ai_web: bool`（更新 `any()`）。
   - `reload_ai_web(path, state)`：加载 `config/web.json` 成功且与 `state.ai_web_prompts` 不同时更新并返回 `true`；出错仅 `tracing::warn!` 并保留旧值。
   - `pub(crate) fn has_save_ai_web_prompt_enabled(state: &AppState) -> bool`：在 `event/mod.rs` 与 `event/standalone.rs` 的 effect 泵之前检测，写盘完成后调用 `disk_config.mark_synced(state)` 避免回环重载。
3. **`src/event/inventory.rs`**：
   - `drain_settings_events` 处理 `SettingsEvent::AiWebPromptsChanged(updated)`：`state.ai_web_prompts = *updated; dirty = true;`。
4. **`src/event/mod.rs` & `src/event/standalone.rs`**：
   - 启动时初始化 `state.ai_web_prompts`（调用 `crate::config::web::load_ai_web_prompts()`，失败告警回退 `Default`）。

---

### 5.6 浏览器 Web 控制台（后端 API + 前端页面）

#### 5.6.1 后端 API：`src/settings/service/ai_web.rs`

- 路由：`GET /api/ai-web`、`PUT /api/ai-web`（经 `handlers::route` 统一校验 capability token 与同源写保护）。
- `GET /api/ai-web` 响应：
  ```json
  {
    "deepseek": { "enabled": true, "prompt": "..." },
    "gemini": { "enabled": true, "prompt": "" },
    "grok": { "enabled": false, "prompt": "..." },
    "maxChars": 32768,
    "warning": null
  }
  ```
  （若磁盘 JSON 损坏，回退默认配置并在 `warning` 返回错误原因，与 `sandbox.rs` / `openclaw.rs` 一致。）
- `PUT /api/ai-web` 请求体：
  ```json
  {
    "deepseek": { "enabled": true, "prompt": "..." },
    "gemini": { "enabled": true, "prompt": "" },
    "grok": { "enabled": false, "prompt": "..." }
  }
  ```
  - 持 `state.config_write_lock().lock().await` + `ai_web_config_io_lock()`；
  - 解析 `AiWebPromptsConfig` → `normalize()` → `validate()`（校验失败返回 `400 Bad Request` + `{"error":"..."}`）；
  - `save_ai_web_prompts_to(&state.ai_web_path(), &next)`；
  - 发送 `SettingsEvent::AiWebPromptsChanged(Box::new(next.clone()))`；
  - 返回 `200 OK` + 最新 payload。

#### 5.6.2 前端 HTML 结构：`assets/web.html`

在 `nav.side` 内紧跟 `OpenClaw` 按钮（`tab-openclaw`）之后新增 `AI Web` 可折叠分组（与 `Right Panel` 结构完全一致，确保 Glass 主题竖向 `.seg-pill`、`hidden` 过滤与字重规则开箱即用）：
```html
        <button id="tab-group-ai-web" type="button" class="side-group-toggle" aria-expanded="false" aria-controls="side-group-ai-web-children" onclick="toggleSideGroup('ai-web')">
          <span data-i18n>AI Web</span>
          <svg class="side-group-chevron" viewBox="0 0 12 12" aria-hidden="true" focusable="false"><path d="M4.5 2.5 8 6l-3.5 3.5"/></svg>
        </button>
        <div id="side-group-ai-web-children" class="side-group-children" hidden>
          <button id="tab-deepseek" type="button" class="side-sub-tab" onclick="showTab('deepseek')" data-i18n>DeepSeek</button>
          <button id="tab-gemini" type="button" class="side-sub-tab" onclick="showTab('gemini')" data-i18n>Gemini</button>
          <button id="tab-grok" type="button" class="side-sub-tab" onclick="showTab('grok')" data-i18n>Grok</button>
        </div>
```

三个独立视图节（以 `deepseek` 为例，`gemini` / `grok` 结构对称，分别对应 `view-deepseek` / `view-gemini` / `view-grok`）：
```html
        <section id="view-deepseek" class="view hidden">
          <div class="view-head">
            <h2 data-i18n>DeepSeek</h2>
            <div id="actions-deepseek" class="view-actions"></div>
          </div>
          <div class="models-toolbar">
            <button class="ghost" type="button" onclick="loadAiWeb(true)" data-i18n>Reload</button>
            <span class="status" id="ai-web-deepseek-status">Loading…</span>
          </div>
          <fieldset>
            <legend data-i18n>Prompt Injection</legend>
            <p class="field-hint" data-i18n>Prepended on the first turn wrapped in an XML tag (&lt;system_prompt source="lx-web"&gt;) and hidden from TUI user messages. Toggle on the Web home screen with Shift+Tab.</p>
            <div class="field-grid">
              <div class="field-wide">
                <label class="check-item">
                  <input id="ai-web-deepseek-enabled" type="checkbox" checked>
                  <span data-i18n>Enable prompt injection by default</span>
                </label>
              </div>
              <div class="field-wide">
                <div class="ai-web-prompt-head">
                  <label for="ai-web-deepseek-prompt" data-i18n>Injected prompt</label>
                  <span id="ai-web-deepseek-count" class="status">0 / 32768</span>
                </div>
                <textarea id="ai-web-deepseek-prompt" class="ai-web-prompt-input" rows="12" placeholder="Enter system instructions injected on the first turn for DeepSeek…" data-i18n-placeholder></textarea>
                <p id="ai-web-deepseek-error" class="status error" role="alert" hidden></p>
              </div>
            </div>
          </fieldset>
        </section>
```

#### 5.6.3 前端脚本：`assets/settings.js` 与 `assets/settings_ai_web.js`

- `assets/settings.js`：
  - `SIDE_GROUPS` 新增 `'ai-web': {tabs: ['deepseek', 'gemini', 'grok']}`（保留 `'prompt', 'todo'` 字面量不变）；
  - `TAB_KEYS` 追加 `'deepseek', 'gemini', 'grok'`；
  - `showTab(name)` 新增：
    ```js
    if ((name === 'deepseek' || name === 'gemini' || name === 'grok')
        && typeof loadAiWeb === 'function' && !aiWebLoaded) {
      loadAiWeb(false);
    }
    ```
  - `initSettingsView()` 补充 `syncSideGroupState('ai-web')`。
- `assets/settings_ai_web.js`（位于 `assets/web.html` 脚本清单 `/settings_openclaw.js` 之后）：
  - 维护 `aiWebBaseline`（3 站点服务端基线）、`aiWebLoaded`、`aiWebMaxChars`（默认 `32768`）、`aiWebWarning`；
  - 每站点独立注册 `actionBars.deepseek` / `actionBars.gemini` / `actionBars.grok`：
    - `isDirty: () => aiWebSiteDirty(site)`（仅修改过的站点亮脏点；折叠 `AI Web` 分组时自动汇总到分组头）；
    - `reset: () => resetAiWebSite(site)`（只复位当前站点）；
    - `save: saveAiWebPrompts`（三者共用同一函数引用，`saveAllDirty()` 自动去重，单次原子 `PUT /api/ai-web` 保存全部已改站点）；
  - 实时校验：检测 `</system_prompt>`（不区分大小写）与超长字符数，在内联 `#ai-web-{site}-error` 提示并阻止无效保存；
  - 订阅 `onWebLangChange(() => renderAiWebMeta())`，切换中英文仅刷新状态文案与字数，不清空用户未保存草稿。

---

## 6. 风险与应对

| 风险 | 影响 | 应对措施 |
| --- | --- | --- |
| TUI `Shift+Tab` 与浏览器同时保存 `config/web.json` 互相覆盖 | 提示词正文被覆盖或开关回弹 | 引入进程内 `ai_web_config_io_lock()`；TUI `Shift+Tab` 只发 `SaveAiWebPromptEnabled { site, enabled }` 做持锁 RMW 更新单字段，不覆盖正文。 |
| 提示词正文含 `</system_prompt>` 破坏 XML 边界 | `/resume` 剥离截断正文或残留半个标签 | 校验层（Rust + JS）双向拒绝 `</system_prompt>`（大小写不敏感）。 |
| 空输入框按回车发送裸 XML 块 | 往网页发送无意义空消息 | 保留 `prepared.web_prompt.is_empty() && files.is_empty() && keep_files.is_empty()` 判空守卫在 XML 包裹**之前**执行。 |
| `/rewind` 撤回第 1 轮后状态不同步 | 首页无法按 `Shift+Tab` 或重发未按新开关生效 | 截断后 `messages.is_empty()` 时同步清空 `ai_web_session_prompt_injected = None`，且 `is_web_home_toggleable()` 以 `messages.is_empty()` 而非 `session_id.is_none()` 判定。 |
| `settings.css` / `web.html` 破坏既有契约测试 | `web_assets` / `web_i18n` / `page` 测试失败 | 严格遵守：不新增 `border-radius`、不改既有 `#view-general, #view-model, #view-sandbox` 规则、同步 `SCRIPTS` 数组与 `I18N_ZH` 字典、`data-i18n` 不含子标签。 |
| 窄屏/低高度下首页提示行挤压站点行 | 站点点击命中漂移或界面重叠 | `web_prompt_hint` 独立于 `web_row` / `inventory`，空间不足直接返回 `None` 省略，站点行高度与 `ai_web_site_hit` 零变更。 |

---

## 7. 验证计划

1. **后端与纯逻辑单元测试**：
   - `cargo test config::web`：默认值（三站点 `enabled = true`）、序列化/反序列化、闭合标签/控制字符/超长校验、原子写入与单站点 RMW。
   - `cargo test chat::prepare`：XML 包装、仅附件空文本、`/resume` 剥离、多行缩进保留、普通 `<system_prompt>` 防误伤。
   - `cargo test app::update::chat::web` & `home_nav`：首轮注入隐藏用户原文、第 2 轮不重复注入、`/rewind` 第 1 轮复位与第 2 轮锁定、`/resume` 剥离与锁定还原、`Shift+Tab`（空/非空输入、未配置 Toast、对话中忽略、独立 `lx` 与右侧 `Web` 一致）、`/report` 不注入。
2. **TUI 渲染单测**：
   - `cargo test ui::main_content::lx` & `ui::right_panel::web`：首页下方说明（On / Off / None、窄宽降级）、输入框右上角标识（首页 + 对话中、独立 `lx` + `web_only`、窄宽降级）、`ai_web_site_hit` 零回归。
3. **Web 控制台与前端契约测试**：
   - `cargo test settings::service`：`GET/PUT /api/ai-web`、校验拒绝、token/同源守卫、事件广播。
   - `cargo test --test web_assets --test web_i18n`：脚本清单、`node --check`、`getElementById` 静态检查、`AI Web` 分组与 3 子 Tab 契约、Glass 竖向 pill 运行时、完整中英文 i18n 字典检查。
4. **最终代码质量门禁**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 受影响模块回归测试 & 用户运行 `cargo run` 进行 TUI 与浏览器交互目测确认。

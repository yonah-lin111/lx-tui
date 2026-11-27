# Web 控制台多语言、lx 大折叠优化与 Prompt-Agent 双向联动：详细设计

> 状态：**已合并至 `dev`（P0–P3 评审修复全部收口）**
> 日期：2026-11-27
> 任务目录：`docs/feature/web-i18n-lx-fold-and-prompt-agent-sync/`（含 `design.md`、`task.md`、`review.md`）
> 数据库变更：**无**（不修改 SQLite schema，不递增 `SCHEMA_VERSION`；仅 `settings.json` 新增 `web_language` 字段，缺失自动回退 `"en"`）
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`、`docs/feature/lx-tool-summary-collapse/design.md`

---

## 1. 背景与需求总览

本次包含 4 项独立但均聚焦于可用性与交互一致性的改进：

1. **需求 1（Web 控制台 EN/ZH 中英文切换）**：为 `assets/web.html` 及其承载的 4 个 Web 视图（`Home`、`Settings`、`Usage`、`Todo`）增加中英文切换设置，默认英文，支持即时切换且持久化到 `settings.json` + 服务端首屏注入。
2. **需求 2（lx 消息列表大折叠逻辑优化 + 左侧箭头 loading 效果）**：修复 `src/ui/main_content/lx/` 中工具调用后出现 `Thinking` / 不可见空白正文块时先在折叠行下方跳出再被吸入、导致滚动条反复忽大忽小的问题；同时为大折叠左侧箭头 `» ` / `« ` 增加运行中脉冲呼吸 loading 动效。
3. **需求 3（Prompt 编辑区右键菜单新增绑定 Agent 操作 + 1:1 绑定约束）**：在 `src/ui/right_panel/prompt/` 编辑区右键菜单中新增「打开绑定 Agent（`Open agent`）」与「取消绑定（`Unbind agent`）」两个菜单项，并把左侧 Agent ↔ Prompt 页的绑定关系收口为工作区内严格 1 对 1。
4. **需求 4（左侧 Agents 列表同步右侧 Prompt 标题 + 300ms 防抖）**：打破原有“仅绑定瞬间快照、后续改名不跟随”的静态快照限制，支持右侧 Prompt 编辑区更新标题（含手动输入、`Rename page`、粘贴/撤销、AI `/title`、外部重载）后经 300ms 防抖自动同步到左侧绑定的 Agent 标题并持久化到工作区布局。

---

## 2. 已确认的产品边界决策（Grill Me 收口）

以下 7 项边界决策均已与用户逐项确认：

| # | 模块 | 决策项 | 已确认行为 |
| --- | --- | --- | --- |
| Q1 | 需求 1 | 翻译覆盖范围 | **全量覆盖**：覆盖 `web.html` 静态文案 + 全部 4 个视图（Home / Settings / Usage / Todo）的 JS 动态文案（按钮、状态栏、空态、toast、select 选项、表格表头、图表 tooltip）；仅保留专有名词（`lx-tui`、`MCP`、`OpenClaw`、`Sandbox` 规则关键字、模型/供应商原始 ID 等）与用户输入数据原样展示。 |
| Q2 | 需求 1 | 入口位置与持久化 | **顶栏最右侧紧邻 `Theme` 下拉框**（自绘 `createSelect`，不用原生 `<select>`），持久化写入 `settings.json` 的 `web_language`（`"en"` \| `"zh"`，默认 `"en"`），经 `PUT /api/config` 保存，并由服务端首屏注入 `<html lang="..." data-theme="..." data-lang="...">`（与 `web_theme` 完全同构）。 |
| Q3 | 需求 2 | 大折叠吸收边界 | **一旦进入大折叠，紧跟在工具后的未手动展开 `Thinking` / `Thought`（无论流式生成中还是已完成）以及渲染占 0 行的纯空白 `PartKind::Text` 一律直接留在当前大折叠内**，直到真正出现可见正文、`edit`/`write`、`ask`、`update_plan`、子 Agent / `hybrid_agent` 工具或用户手动展开的 `Reasoning` 才打断。未出现过可折叠工具的独立思考仍保持原 `● Thinking` / `● Thought`（1 行 → 1 行，同样不引起滚动条跳动）。 |
| Q4 | 需求 2 | 大折叠左侧箭头 loading 效果 | **纯颜色闪烁呼吸（复用 `STEP_BREATH_TICKS` 节拍，不切换字形）**：当 `stats.any_running() && source.animating` 时，字形恒为 `» `（折叠态）/ `« `（展开态），仅在亮粗（`style::chat_step_mark_running_body()`）与压暗（`style::muted()`）间交替闪烁；执行完成或动画冻结时停在静态压暗 `» ` / `« `。 |
| Q5 | 需求 3 | 菜单显示条件与取消绑定语义 | **仅在当前 Prompt 页已绑定 Agent 时才显示 `Open agent` 与 `Unbind agent`**（未绑定时隐藏，保持与 Agent 菜单 / Todo 菜单一致）；`Unbind agent` 走菜单行内二次确认（`Confirm unbind`），确认后与左侧 `Unbind recent` 完全对称——**解除绑定并清空该 Agent 的侧栏标题**（恢复 `(no title)`）。 |
| Q6 | 需求 3 | 多绑定处理策略 | **改为工作区内强制 1 对 1 绑定**：当在左侧把 Agent B 绑定到某页 Prompt 时，自动解绑同一工作区内之前绑定了该页的 Agent A（清空其侧栏标题覆盖与退出占位态，并标脏布局）。历史上已落盘的异常多绑定在 `Unbind agent` 时防御性全部清理。 |
| Q7 | 需求 4 | 标题同步防抖与回退口径 | **独立 `300ms` 尾沿防抖**（不复用 800ms 自动保存）：编辑已绑定页停止输入 300ms 后自动将 `page_display_title` 同步到左侧对应 Agent 并标脏工作区布局；切页 / 切 Prompt / 手动保存 / 退出时立即 flush，不漏更；AI `/title` 回填与 `apply_prompt_tree` 重载时同步触发；删空 `{title:}` 时按 `page_display_title` 口径（块标题 → 模板命令名 → 页名 → `Page N`）回退，与 Prompt `Recent` 抽屉完全一致。 |

---

## 3. 文件变更清单与 1000 行红线控制

严格遵守 `AGENTS.md`：生产代码单文件 ≤ 1000 行，测试文件 ≤ 1500 行。以下列出所有触及文件的当前行数与预期增量：

| 模块 | 文件路径 | 变更类型 | 实际行数 | 红线状态 / 说明 |
| --- | --- | --- | ---: | --- |
| 需求 1 | `src/config/mod.rs` / `src/config/tests.rs` | 修改 | 431 / 252 | 安全（`web_language` 默认 `"en"` + 校验） |
| 需求 1 | `src/settings/service/page.rs` / `handlers.rs` | 修改 | 141 / 864 | 安全（`html_for_page` + `/i18n_dict.js` + `/i18n.js`） |
| 需求 1 | `assets/web.html` | 修改 | 1338 | HTML 静态资源（按 `html-assets.md` 单文档约定） |
| 需求 1 | `assets/web.css` / `assets/theme.css` | 修改 | 331 / 676 | 安全（顶栏双主题 + 窄屏 64px） |
| 需求 1 | `assets/i18n_dict.js` / `assets/i18n.js` | **新增** | 884 / 175 | 安全（847 键全量映射、零重复、100% 占位符一致） |
| 需求 1 | `assets/web.js` | 修改 | 755 | 安全（接入 `initWebLang()` 与 `refreshWebShellLabels()`） |
| 需求 1 | `assets/home.js` / `home_charts.js` | 修改 | 475 / 223 | 安全（含骨架与错误态动态标签刷新） |
| 需求 1 | `assets/settings.js` + `assets/settings_*.js`（共 11 个） | 修改 | 173–986 | 全部 ≤ 1000（`settings_openclaw.js` 986 行，`settings.js` 970 行） |
| 需求 1 | `assets/usage.js` / `usage_charts.js` | 修改 | 968 / 825 | 安全 |
| 需求 1 | `assets/todo.js` / `todo_charts.js` | 修改 | 808 / 658 | 安全 |
| 需求 1 | `docs/standards/{html-assets,code-writing-standards}.md` | 修改 | — | 同步资源清单与 Web 多语言口径 |
| 需求 1 | `tests/web_assets.rs` / `tests/web_i18n.rs`（新增） | 修改 / 新增 | 1497 / 427 | ≤ 1500（契约与 VM 回归拆入 `tests/web_i18n.rs`） |
| 需求 1 | `src/settings/service/tests/page.rs` / `logs/tests.rs` | 修改 | 1058 / 323 | ≤ 1500 安全 |
| 需求 2 | `src/app/state/lx/chat/queries.rs` / `queries/tests.rs` | 修改 | 420 / 515 | 安全（吸收尾随思考与空白文本 + 清理孤儿 `summary` 槽位） |
| 需求 2 | `src/app/update/chat/loading.rs` / `loading/tests.rs`（新增） | 修改 / 新增 | 263 / 103 | 安全（纳入 `external_agents.running_count() > 0`） |
| 需求 2 | `src/ui/main_content/lx/history/tool_summary.rs` / `tests.rs` | 修改 | 418 / 941 | 安全（恒定 `» `/`« ` 字形纯颜色闪烁，零改动 `ui/text/agent.rs`） |
| 需求 2 | `src/ui/main_content/lx/history/tests/tool_summary/{mod,streaming}.rs` | **拆分** | 844 / 815 | 从原 1449 行单体拆为双模块，均 ≤ 1000 |
| 需求 2 | `src/event/tests/lx_tool_summary.rs` | 修改 | 1419 | ≤ 1500 安全（含 v11 流式尾随思考 E2E） |
| 需求 3/4 | `src/app/overlay.rs` / `overlay/tests.rs` | 修改 | 982 / 499 | ≤ 1000 安全 |
| 需求 3 | `src/ui/overlay/menu.rs` / `src/ui/text/workspace.rs` | 修改 | 364 / 756 | 安全 |
| 需求 3 | `src/app/update/menu.rs` / `src/app/update/menu/paste.rs` | 修改 | 990 / 486 | ≤ 1000 安全（`menu.rs` 薄分派；`paste.rs` 芯片操作触发防抖） |
| 需求 3 | `src/app/update/prompt/pages_view.rs` / `tests.rs` | 修改 | 487 / 1113 | 生产 ≤ 1000，测试 ≤ 1500 |
| 需求 3/4 | `src/app/update/agent_title.rs` | 修改 | 705 | 1:1 绑定、双向动作、跨同 `repo_key` 300ms 防抖与占位抑制 |
| 需求 3/4 | `src/app/update/agent_title/{binding_tests,sync_tests}.rs` | **新增拆分** | 490 / 861 | 按绑定与同步职责拆分为双单测文件，均 ≤ 1000 |
| 需求 4 | `src/app/state/interaction.rs` / `src/app/state.rs` / `pane.rs` | 修改 | 181 / 998 / 298 | 严格守住 `state.rs` ≤ 1000 红线 |
| 需求 4 | `src/app/update/interaction.rs` | 修改 | 510 | 接入 `tick_agent_title_sync` 与 `next_deadline`（含粘贴提案门控） |
| 需求 4 | `src/app/update/editor.rs` / `src/event/input.rs` | 修改 | 966 / — | 统一 `PromptEditSnapshot` 实时编辑与剪切，`PastePanel` `Esc` 不误延防抖 |
| 需求 4 | `src/app/update/prompt/{save,mod,pages,items}.rs` | 修改 | 254 / 409 / 770 / 523 | 提交前 flush、持久化回执同步、重载全刷、删页/条目清防抖 |
| 需求 4 | `src/app/update/chat/title.rs` | 修改 | 468 | `/title` 前后台回填立即同步 |
| 需求 4 | `src/app/update/{workspace,workspace_list,worktree}.rs` & `workspace_history/{mod,delete}.rs` | 修改 | 737 / — | `close_workspace` 先提交再快照 + 全量维护 `agent_title_sync.workspace` 索引 |

---

## 4. 模块一详细设计：Web 控制台 EN/ZH 中英文切换

### 4.1 后端配置持久化与 SSR 首屏注入

与 `web_theme` 保持 100% 同构，确保零闪烁、跨标签页同步、部分更新不覆盖。

#### 4.1.1 `src/config/mod.rs`
- `Config` 新增字段：
  ```rust
  /// Web 控制台界面语言：`en`（英文，默认）或 `zh`（简体中文）。
  pub web_language: String,
  ```
- `Config::default()`：`web_language: "en".into()`。
- `Config::validate()`：
  ```rust
  if !matches!(self.web_language.as_str(), "en" | "zh") {
      return Err(ConfigError::Invalid(format!(
          "invalid web_language {:?}: expected \"en\" or \"zh\"",
          self.web_language
      )));
  }
  ```
- `Config::to_json()`：紧跟 `web_theme` 输出 `"web_language": {},`。
- `Config::from_json()`：紧跟 `"web_theme"` 分支处理：
  ```rust
  "web_language" => match value {
      serde_json::Value::String(text) => {
          config.web_language = text.trim().to_ascii_lowercase();
      }
      serde_json::Value::Null => {}
      _ => return Err(ConfigError::Invalid("web_language must be a string".into())),
  },
  ```

#### 4.1.2 `src/settings/service/page.rs` & `handlers.rs`
- `assets/web.html` 第 2 行改为：
  ```html
  <html lang="en" data-theme="default" data-lang="en">
  ```
- `src/settings/service/page.rs` 升级首屏注入函数并登记静态资源：
  ```rust
  /// 页面按持久化主题与语言注入 `<html lang data-theme data-lang>`，避免首屏闪烁。
  ///
  /// 仅接受白名单值，其它值分别回退 `default` / `en`。
  pub fn html_for_page(theme: &str, lang: &str) -> String {
      let theme = if theme == "glass" { "glass" } else { "default" };
      let (html_lang, data_lang) = if lang == "zh" {
          ("zh-CN", "zh")
      } else {
          ("en", "en")
      };
      html().replace(
          "lang=\"en\" data-theme=\"default\" data-lang=\"en\"",
          &format!("lang=\"{html_lang}\" data-theme=\"{theme}\" data-lang=\"{data_lang}\""),
      )
  }
  ```
  并在 `page::asset(path)` 新增两条静态路由（放在 `/web.js` 之后）：
  ```rust
  "/i18n_dict.js" => Some((
      "text/javascript; charset=utf-8",
      include_str!("../../../assets/i18n_dict.js"),
  )),
  "/i18n.js" => Some((
      "text/javascript; charset=utf-8",
      include_str!("../../../assets/i18n.js"),
  )),
  ```
- `src/settings/service/handlers.rs`：
  1. `route()` 的 `GET / | /settings | /usage | /todo` 读取 `config.web_theme` 与 `config.web_language`（失败回退 `("default", "en")`），返回 `page::html_for_page(&theme, &lang)`。
  2. `config_from_serde_map()` 新增 `"web_language"` 分支（String → `trim().to_ascii_lowercase()`，Null 忽略，其它报错）。
  3. `config_json()` 新增 `"web_language":{}` 输出，保证 `GET /api/state` 带回当前语言供前端兜底同步。

### 4.2 顶栏控件与双主题样式隔离

#### 4.2.1 `assets/web.html` 顶栏与脚本顺序
- 顶栏右侧用 `.web-topbar-right` 包裹语言与主题两个自绘 `select`（绝不使用原生 `<select>`，遵守 `logging_page_uses_custom_select_and_open_endpoint_enforces_auth` 断言）：
  ```html
  <header class="web-topbar">
    <div class="web-topbar-left">
      ...
    </div>
    <div class="web-topbar-right">
      <div id="web-lang-select" class="web-lang-select"></div>
      <div id="web-theme-select" class="web-theme-select"></div>
    </div>
  </header>
  ```
- 脚本加载顺序（遵循 `html-assets.md`：`web.js` 必须最先加载；`bootWeb` 在 `DOMContentLoaded` 执行时 `i18n_dict.js` 与 `i18n.js` 均已就绪）：
  ```html
  <script src="/web.js"></script>
  <script src="/i18n_dict.js"></script>
  <script src="/i18n.js"></script>
  <script src="/settings_paste.js"></script>
  ...
  ```
  > 同步更新 `tests/web_assets.rs` 中的 `SCRIPTS` 常量，顺序完全一致。

#### 4.2.2 `assets/web.css` & `assets/theme.css`
- `assets/web.css`：
  - 新增 `.web-topbar-right { display: flex; align-items: center; gap: 10px; flex: 0 0 auto; }`。
  - 新增 `.web-lang-select { flex: 0 0 auto; width: 88px; }`，与 `.web-theme-select` 共用一套自包含按钮样式（因为 Home 视图下 `settings.css`/`usage.css`/`todo.css` 均 `media="not all"` 挂起）。
  - **保留**原有 `html:not([data-theme="glass"]) .web-theme-menu .select-option.selected` 与 `.selected.active` 精确选择器（确保 `src/settings/service/tests/page.rs:429-436` 断言零破坏），同时为 `.web-lang-menu` 补充完全一致的菜单与选项规则。
  - 窄屏 `@media (max-width: 680px)`：`.web-lang-select` 使用 `width: 64px` 完整容纳 `EN` / `中文`，避免截断为 `中…` 且不挤压 4 个导航 Tab。
- `assets/theme.css`：
  - 在 `html[data-theme="glass"] .web-theme-select .select-button` 旁补充 `, html[data-theme="glass"] .web-lang-select .select-button`（以及 `:hover` 规则），让语言切换按钮在 Glass 主题下与 Theme 按钮完全同款液态玻璃胶囊外观；下拉菜单 `.select-menu` 规则已是通用选择器，自动生效。

### 4.3 前端 i18n 运行时架构（零重载即时切换）

#### 4.3.1 设计核心：`assets/i18n_dict.js` + `assets/i18n.js`
为什么选择 **“以英文原文为键 + `data-i18n` 声明式标记 + `t()`/`tf()` 函数 + 视图重绘注册表”** 方案？
1. **`web.html` 保持英文原文不变**：满足 `tests/web_assets.rs` 与 `service/tests/page.rs` 所有 HTML 英文文本断言，同时保证默认语言 `"en"` 零闪屏、零初始重排。
2. **动态 JS 文案零侵入低行数**：只需把英文字符串包一层 `t('...')` 或 `tf('Saved {count} items', { count })`，极少增加代码行数（守住 `settings_openclaw.js` 995 行红线）。
3. **无刷新即时切换**：切换语言不触发 `location.reload()`，用户正在 Settings 里填写的未保存草稿、当前滚动位置、Usage/Todo 筛选条件与图表状态全部保留！
4. **严格 XSS 安全**：所有翻译输出只写入 `textContent` / `placeholder` / `aria-label` / `title`，**严禁任何 `innerHTML`**（遵守 `html-assets.md` 与 `tests/web_assets.rs` 安全约束）。

#### 4.3.2 关键代码：`assets/i18n.js`
```javascript
// ===== Web 控制台多语言运行时（EN / ZH，默认 EN，持久化到 settings.json） =====

const WEB_LANG_OPTIONS = [
  {value: 'en', label: 'EN'},
  {value: 'zh', label: '中文'}
];

let webLangSelect = null;
let webLangCurrent = document.documentElement.dataset.lang === 'zh' ? 'zh' : 'en';
let webLangTouched = false;
let webLangPersisted = webLangCurrent;
let webLangSaveSeq = 0;
let webLangSaveChain = Promise.resolve();
const webLangListeners = new Set();

function getWebLang() {
  return webLangCurrent;
}

// 精确文案翻译：英文原样返回，中文查 I18N_ZH（缺失时回退英文，绝不输出 undefined）。
function t(en) {
  if (en === null || en === undefined) { return ''; }
  const text = String(en);
  if (webLangCurrent !== 'zh') { return text; }
  if (typeof I18N_ZH === 'object' && I18N_ZH && Object.prototype.hasOwnProperty.call(I18N_ZH, text)) {
    return I18N_ZH[text];
  }
  return text;
}

// 带占位符模板翻译：tf('Updated {time}', {time: '12:00:00'})
function tf(template, vars) {
  let out = t(template);
  if (!vars) { return out; }
  for (const key of Object.keys(vars)) {
    const val = vars[key] === null || vars[key] === undefined ? '' : String(vars[key]);
    out = out.split('{' + key + '}').join(val);
  }
  return out;
}

// 注册视图语言刷新钩子（返回取消注册函数）。
function onWebLangChange(fn) {
  if (typeof fn === 'function') { webLangListeners.add(fn); }
  return () => webLangListeners.delete(fn);
}

// 翻译静态 DOM：首次访问把节点原始英文缓存在 dataset，切回 EN 时无损还原。
// 注意：仅替换纯文本节点或带 data-i18n 的独立 span，不破坏内嵌 <input>/<svg>/<code> 子节点！
function translateStaticDom(root) {
  const scope = root || document;
  scope.querySelectorAll('[data-i18n]').forEach((node) => {
    if (node.dataset.i18nEn === undefined) {
      node.dataset.i18nEn = node.textContent;
    }
    const key = node.getAttribute('data-i18n') || node.dataset.i18nEn;
    node.textContent = webLangCurrent === 'zh' ? t(key) : node.dataset.i18nEn;
  });
  scope.querySelectorAll('[data-i18n-placeholder]').forEach((node) => {
    if (node.dataset.i18nPlaceholderEn === undefined) {
      node.dataset.i18nPlaceholderEn = node.getAttribute('placeholder') || '';
    }
    const key = node.getAttribute('data-i18n-placeholder') || node.dataset.i18nPlaceholderEn;
    node.setAttribute('placeholder', webLangCurrent === 'zh' ? t(key) : node.dataset.i18nPlaceholderEn);
  });
  scope.querySelectorAll('[data-i18n-aria]').forEach((node) => {
    if (node.dataset.i18nAriaEn === undefined) {
      node.dataset.i18nAriaEn = node.getAttribute('aria-label') || '';
    }
    const key = node.getAttribute('data-i18n-aria') || node.dataset.i18nAriaEn;
    node.setAttribute('aria-label', webLangCurrent === 'zh' ? t(key) : node.dataset.i18nAriaEn);
  });
  scope.querySelectorAll('[data-i18n-legend]').forEach((node) => {
    if (node.dataset.i18nLegendEn === undefined) {
      node.dataset.i18nLegendEn = node.textContent;
    }
    const key = node.getAttribute('data-i18n-legend') || node.dataset.i18nLegendEn;
    node.textContent = webLangCurrent === 'zh' ? t(key) : node.dataset.i18nLegendEn;
  });
  scope.querySelectorAll('[data-i18n-title]').forEach((node) => {
    if (node.dataset.i18nTitleEn === undefined) {
      node.dataset.i18nTitleEn = node.getAttribute('title') || '';
    }
    const key = node.getAttribute('data-i18n-title') || node.dataset.i18nTitleEn;
    node.setAttribute('title', webLangCurrent === 'zh' ? t(key) : node.dataset.i18nTitleEn);
  });
}

function applyWebLanguage(lang) {
  const next = lang === 'zh' ? 'zh' : 'en';
  webLangCurrent = next;
  document.documentElement.dataset.lang = next;
  document.documentElement.lang = next === 'zh' ? 'zh-CN' : 'en';
  if (webLangSelect) { webLangSelect.setValue(next); }
  translateStaticDom(document);
  if (typeof refreshWebShellLabels === 'function') { refreshWebShellLabels(); }
  webLangListeners.forEach((fn) => {
    try { fn(next); } catch (_err) { /* 单视图刷新失败不阻断其它视图 */ }
  });
  // 中英文标签宽度不同，立即把 Glass 分段胶囊重新对齐到当前选中项。
  if (typeof syncSegmentPills === 'function') { syncSegmentPills(true); }
}
```

#### 4.3.3 静态 HTML 混合节点处理细节（关键防坑点）
`assets/web.html` 中有少量“文本 + 子元素”混合结构，**绝不能**直接给父元素加 `data-i18n`（否则 `textContent = ...` 会把子 `<input>` / `<svg>` / `<code>` 删掉！）：
- 例 1：`<label class="check-item"><input id="sandbox-network" type="checkbox"> Allow network ...</label>` → 改为 `<label class="check-item"><input id="sandbox-network" type="checkbox"> <span data-i18n>Allow network ...</span></label>`。
- 例 2：`<button id="tab-group-right-panel">Right Panel <svg .../></button>` → 改为 `<span data-i18n>Right Panel</span><svg .../>`。
- 例 3：`<p class="home-brand-sub">Local Agent Console · <span id="home-today-date"></span></p>` → `<span data-i18n>Local Agent Console</span> · <span id="home-today-date"></span>`。
- 例 4：含 `<code>` 的说明段（如 `rules/*.rules are Starlark files...`）→ 把说明片段分别用 `<span data-i18n>` 包裹，保留 `<code>` 节点原样。

#### 4.3.4 4 个视图的动态重绘挂钩清单
每个已初始化视图通过 `onWebLangChange(...)` 注册轻量级本地重绘（**不重新发 HTTP 请求**，直接用已有内存数据重渲 DOM + SVG 图表 + 自绘 Select 选项）：
1. **外壳 `web.js`**：`refreshWebShellLabels()` 重建 `#web-theme-select` 选项（`Theme: Default` / `主题：默认`，`Theme: Glass` / `主题：液态玻璃`）、刷新 `#web-lang-select` / `#web-theme-select` 的 `aria-label`、更新 `document.title`（`VIEW_TITLES` 走 `t()`）和 `#page-loading-label`。
2. **`home.js` + `home_charts.js`**：若 `homeState.data` 已加载，重调 `homeRenderDashboard(homeState.data)` 重绘 Hero 健康状态、KPI 副文案、热力图与 Focus Todos 相对日期/空态；未加载或加载失败态同步刷新 `#home-usage-tokens-label`、`#home-todo-completion-label`、`#home-heatmap-note`；悬停 tooltip 实时调用 `t()`。
3. **`settings.js` 及 10 个子视图脚本（共 11 个）**：
   - 更新静态下拉框（`sandbox-mode`、`sandbox-escalation`、`cmd-filter`、`cmd-scope`、`cmd-kind`、`cmd-md-scope`、`cmd-block-type`、`title-language`、`openclaw-import-scheme` 等）的选项文案（调用 `selectInstance.setOptions(localizedOptions, selectInstance.value())`），并刷新 `log-level` 等纯技术值下拉框的 `aria-label`；
   - 调用 `refreshActionBars()` 更新顶部操作条（`Save` / `Reset` / `Saved` / `Unsaved changes`）；
   - 重绘已加载的动态列表卡片（Paste 芯片、Todo 类型芯片、Prompt 命令列表、Model/Provider 卡片、Quick Connect 卡片、MCP 服务器卡片、Skills 卡片、Subagents 角色卡片、OpenClaw 主机卡片与 Quick Import 提示/结果横幅），且在 MCP / Skills 编辑器打开时绝不回写 `<input>` / `<textarea>` 的原始未完成草稿，在 Models / Connect / OpenClaw 保持已显露密码框的可见态；
   - **严控 `assets/settings_openclaw.js` ≤ 1000 行**（实际 986 行）。
4. **`usage.js` + `usage_charts.js`**：更新筛选下拉项（`All providers` / `全部供应商` 等）、汇总卡、表头、分页文案并重绘 SVG 图表（基于内存 `usageState.overview` / `logPage`，并区分横幅错误与仅分页 toast 错误）。
5. **`todo.js` + `todo_charts.js`**：更新范围/状态/优先级标签（Todo 状态 `Done` 统一译为 `已完成`，OpenClaw 按钮经 `data-i18n="Done (action)"` 译为 `完成`）、汇总卡、空态、分页文案并重绘 SVG 图表（基于 `todoState.overview` / `itemPage`）。

#### 4.3.5 持久化并发与失败回滚
完全复用 `web_theme` 经验证的串行化模式：
- `webLangSaveChain` 串行执行 `PUT /api/config`（body: `{ config: { web_language: next } }`）；
- 启动时 `loadWebLanguage()` 从 `/api/state` 兜底同步，若用户已手动切换（`webLangTouched === true`）则忽略迟到响应；仅当磁盘语言与当前 SSR 语言不一致（`lang !== webLangCurrent`）时才调用 `applyWebLanguage(lang)`，避免首屏重复全量重绘；
- 保存失败时仅当 `seq === webLangSaveSeq` 才回滚到 `webLangPersisted` 并 `showToast(tf('Failed to save language: {msg}', { msg: error.message }), 'error')`。

---

## 5. 模块二详细设计：lx 消息列表大折叠逻辑优化与左侧箭头 Loading 效果

### 5.1 根因分析（为何滚动条忽大忽小）

回顾 `src/app/state/lx/chat/queries.rs` 的原有扫描逻辑：
1. **尾随 `Reasoning` 被刻意排除**：`scan_summary_group_in` 只在遇到可折叠 `Tool` 时更新 `last_tool_end = cursor + 1`，遇到 `PartKind::Reasoning` 时只推进 `cursor` 却不推进 `last_tool_end`，最终返回 `end: last_tool_end`。
   - 后果：每次工具完成 → 模型进入下一轮思考时，渲染出 `» Thought..., ran N ...`（1 行）+ 空行（1 行）+ `● Thinking`（1 行）= **+2 行**；紧接着下一个工具一到，`Reasoning` 又被吸回组内 = **-2 行**。在 18 次工具调用的轮次中，历史总行数来回增减 30+ 次，滚动条剧烈抖动。
2. **工具间不可见空白 `PartKind::Text` 意外断组**：某些模型在两次工具调用之间会输出只含换行/空格的 `PartKind::Text`（`part.content.trim().is_empty()`）。`snapshot/steps.rs:307` 会因 `block.rows == 0` 跳过它，但 `scan_summary_group_in` 遇到任意 `PartKind::Text` 直接 `break`，把原本连续的一段大折叠硬生生撕成两段甚至多段。

### 5.2 扫描与收起算法升级（`src/app/state/lx/chat/queries.rs`）

#### 5.2.1 不可见空白文本判定（与 `snapshot.rs` 0 行渲染严格同口径）
```rust
/// 仅含空白字符的助手正文块（`markdown_render` 渲染占 0 行）：
/// 这类不可见步骤既不展示也不应打断摘要折叠组。
fn is_invisible_text_step(step: &AssistantStepView) -> bool {
    matches!(
        step,
        AssistantStepView::Part { part, .. }
            if part.kind == PartKind::Text && part.content.trim().is_empty()
    )
}
```

#### 5.2.2 `scan_summary_group_in` 新状态机
1. **起点判定（`steps[start]`）**：
   - 可折叠工具 → `first_tool_index = start`。
   - `PartKind::Reasoning` → 向后前瞻跳过连续的 `Reasoning` 以及中间夹杂的 `is_invisible_text_step`，若紧随其后的是可折叠工具则 `first_tool_index = probe`，否则返回 `None`（保持独立 `● Thinking` / `● Thought`，1 行不变）。
   - 其它步骤（含可见正文、不可折叠工具、或位于组外的独立空白文本）→ 返回 `None`。
2. **前导手动展开检查**：若 `!expanded` 且 `(start..first_tool_index)` 中存在任一 `Reasoning` 满足 `self.reasoning_expanded(message_index, idx)`，返回 `None`（不抢走用户正在展开阅读的前导思考）。
3. **向右贪心吸收（核心修复）**：
   ```rust
   let mut last_absorbed_end = first_tool_index + 1;
   let mut cursor = last_absorbed_end;
   while let Some(step) = steps.get(cursor) {
       match step {
           AssistantStepView::Tool { call, .. }
               if is_summary_collapsible_tool_name(&call.name) =>
           {
               last_absorbed_end = cursor + 1;
               cursor += 1;
           }
           AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
               if !expanded && self.reasoning_expanded(message_index, cursor) {
                   break;
               }
               // 关键修复：一旦进入大折叠，后续未手动展开的思考（流式中或已完成）
               // 立即纳入 `last_absorbed_end`，不再在折叠行下方冒出导致滚动条跳动。
               last_absorbed_end = cursor + 1;
               cursor += 1;
           }
           _ if is_invisible_text_step(step) => {
               // 仅透传桥接，不把末尾孤立空白文本强行算进组尾。
               cursor += 1;
           }
           _ => break,
       }
   }

   Some(SummaryGroupSpan {
       start,
       end: last_absorbed_end,
       anchor_step: first_tool_index,
       anchor_call_id,
       expanded,
   })
   ```
4. **同步更新 `toggle_summary_group`（收起时的实时区间清理）**：
   - 向左扩展 `start`：跳过紧邻的 `Reasoning` 与中间桥接的 `is_invisible_text_step`（仅当左侧确实有 `Reasoning` 时推进 `start`）。
   - 向右扩展 `last_absorbed_end`：遇到可折叠工具**或** `PartKind::Reasoning` 均推进 `last_absorbed_end = cursor + 1`；遇到 `is_invisible_text_step` 透传 `cursor += 1`；其它 `break`。
   - 对 `self.thinking_toggled` 执行 `retain(|(m, s, _)| !(*m == message_index && *s >= start && *s < last_absorbed_end))`。
   - 效果：用户在展开态里点开尾随 `Thought` 后再点 `« ` 收起整组时，该尾随 `Thought` 的显式展开位被彻底清除，整组干净合拢回 1 行。

#### 5.2.3 关键边界验证
- **场景 1：`[Tool1(done), Thinking(streaming)]`**：
  - 扫描结果 `start=0, end=2`，`collect_stats` 计入 `thought_count=1, thought_running=true, shell_count=1` → `any_running() == true`。
  - 渲染 1 行：`» Thinking, ran 1 shell command…`（左箭头脉冲呼吸！），**0 额外行，滚动条零跳动**。
- **场景 2：`[Tool1(done), Thought(500ms), Text("完成")]`**：
  - 扫描结果 `start=0, end=2`；`Text("完成")` 在 `step_index=2` 作为正常正文渲染。
  - 渲染：`» Thought for 500ms, ran 1 shell command` + 空行 + `● 完成`，全程不吐出独立 `Thought`。
- **场景 3：`[Tool1(done), Text("\n  "), Tool2(running)]`**：
  - 扫描结果 `start=0, end=3`，透明桥接空白 `Text`，稳定合并为 1 行 `» Running 2 shell commands…`。
- **场景 4：用户先手动展开尾随思考（如历史上展开态遗留或场景切换），折叠态下 `[Tool1, Reasoning(manual_expanded)]`**：
  - `!expanded && self.reasoning_expanded(message_index, 1)` 命中 `break`，保持用户正在阅读的思考块可见，不粗暴合上。
- **场景 5：仅思考无工具 `[Thinking(streaming)]` → 随后 `[Thought, Text]`**：
  - 无可折叠工具，返回 `None`，维持独立 `● Thinking`（1 行）→ `● Thought` + 正文。若随后出现可折叠工具，1 行 `● Thinking` 原地变为 1 行 `» Thought..., running 1...`，**行数 1 → 1，依然零跳动**。

### 5.3 左侧箭头 Loading 颜色闪烁动效

#### 5.3.1 字形常量（复用 `src/ui/text/agent.rs` 既有定义）
遵循 `AGENTS.md`（字形只在 `ui::text::agent` 定义，渲染层不得写死字符），直接复用既有双尖括号常量，**不新增单尖括号变体**：
```rust
/// 折叠态摘要行的行首指示符（与 `● ` / `■ ` 同宽 2 列，点击该行文字区域展开，绘制时压暗）。
pub const SUMMARY_COLLAPSED_PREFIX: &str = "» ";
/// 展开态摘要行的行首指示符（与 `» ` 镜像配对、与 `● ` / `■ ` 同宽 2 列，点击该行文字区域收起，绘制时压暗）。
pub const SUMMARY_EXPANDED_PREFIX: &str = "« ";
```

#### 5.3.2 渲染逻辑（`src/ui/main_content/lx/history/tool_summary.rs`）
```rust
/// 计算大折叠左侧箭头前缀与样式：
/// - 字形恒定为 `» `（折叠态）或 `« `（展开态），永不切换为单尖括号；
/// - 静态 / 完成 / 动画冻结：压暗 `style::muted()`；
/// - 运行中且动画推进中：复用 `STEP_BREATH_TICKS` 节拍，仅在亮粗与压暗间颜色闪烁。
fn summary_prefix(
    expanded: bool,
    running: bool,
    loading_frame: usize,
    animating: bool,
) -> (&'static str, Style) {
    let glyph = if expanded {
        text::agent::SUMMARY_EXPANDED_PREFIX
    } else {
        text::agent::SUMMARY_COLLAPSED_PREFIX
    };
    let style = if running
        && animating
        && (loading_frame / text::agent::STEP_BREATH_TICKS).is_multiple_of(2)
    {
        style::chat_step_mark_running_body()
    } else {
        style::muted()
    };
    (glyph, style)
}
```
- `build_segments(source, message_index, first_step, count, expanded, animated: bool)`：
  - `header_cols`（快照构建期计算点击命中宽度）传 `animated = false`；
  - `draw_header`（逐帧绘制期）传 `animated = true`，读取 `source.chat.loading_frame` 与 `source.animating`。
- **缓存零抖动不变量**：
  - `tool_summary_header_signature`（`src/ui/main_content/lx/history/cache/signature.rs`）**保持不含 `loading_frame`**！
  - 因为 `BlockSource::ToolSummaryHeader` 使用 `BlockPaint::Legacy`，每帧绘制都通过 `paint/legacy.rs` 直接调用 `tool_summary::draw_header`，所以箭头动画在快照缓存 100% 命中的前提下平滑闪烁，零额外重排。
  - 同时，当尾随 `Reasoning` 加入组内时，`count` 和组内步骤列表自动改变 `tool_summary_header_signature`（以及 `list_signature`），快照自动失效并更新文案（如 `Thought for ...` ↔ `Thinking`）。
- **动画门控与帧推进一致性**：
  - `source.animating` 已在 `HistorySource` 中统一覆盖主对话（含 `ask` 等待输入时自动冻结）、Subagent 详情、BTW 与 External Agent 视图；冻结时 `animating == false`，箭头立刻回到静态压暗 `» ` / `« `。
  - `src/app/update/chat/loading.rs::advance_lx_loading` 同步纳入 `external_agents.running_count() > 0`，确保主聊天空闲仅外部 ACP Agent 运行时 `TaskTab::External` 详情页的大折叠箭头与步骤方块同样正常推进，避免 10Hz 空转。
  - `toggle_summary_group` 展开/收起计算覆盖区间时，同步清理区间内除当前 `anchor_call_id` 以外其它可折叠工具的孤儿 `summary:<other_key>` 槽位。

---

## 6. 模块三详细设计：Prompt 编辑区右键菜单新增绑定 Agent 操作 + 1:1 绑定约束

### 6.1 强制 1 对 1 绑定不变量（工作区内）

规则：在同一工作区（`workspace: usize`）内，每个已保存的 Prompt 页 `AgentPromptRef { item_id, page_id }` 至多绑定 **1 个** Agent 窗格。

#### 6.1.1 核心查询与维护函数（`src/app/update/agent_title.rs`）
```rust
/// 定位指定工作区内绑定到某 Prompt 页的 Agent（按标签与窗格树序返回首个命中）。
pub fn find_agent_bound_to_prompt(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
) -> Option<(usize, PaneId, AgentKind)> {
    let ws = state.workspaces.get(workspace)?;
    for (tab_index, tab) in ws.tabs.iter().enumerate() {
        for pane_id in tab.layout.pane_ids() {
            let Some(pane) = tab.pane(pane_id) else {
                continue;
            };
            if let Some((kind, ov)) = pane.terminal_agent_title.as_ref()
                && ov.prompt == Some(prompt)
            {
                return Some((tab_index, pane_id, *kind));
            }
        }
    }
    None
}

/// 清除工作区内除 `except_pane` 外所有绑定到 `prompt` 的 Agent 标题覆盖（维护 1:1 绑定）。
fn unbind_other_agents_for_prompt(
    state: &mut AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    except_pane: Option<PaneId>,
) -> bool {
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    let mut changed = false;
    for tab in &mut ws.tabs {
        for pane_id in tab.layout.pane_ids() {
            if except_pane == Some(pane_id) {
                continue;
            }
            let Some(pane) = tab.pane_mut(pane_id) else {
                continue;
            };
            let matched = pane
                .terminal_agent_title
                .as_ref()
                .and_then(|(kind, ov)| (ov.prompt == Some(prompt)).then_some(*kind));
            if let Some(kind) = matched {
                pane.set_agent_title_override(kind, None);
                if pane.agent.is_none() && pane.terminal_agent_exited {
                    pane.terminal_agent_exited = false;
                    pane.terminal_agent_command = None;
                }
                changed = true;
            }
        }
    }
    if changed {
        super::workspace::mark_workspace_layout_dirty(state, workspace);
    }
    changed
}
```
- 在 `commit_agent_title`（`src/app/update/agent_title.rs:185-225`）中：当 `binding` 为 `Some(prompt_ref)` 且写入新标题覆盖后，立刻调用 `unbind_other_agents_for_prompt(state, workspace, prompt_ref, Some(pane))`，自动解绑旧 Agent，保证工作区内严格 1:1！

### 6.2 Prompt 编辑区右键菜单新增两项

#### 6.2.1 枚举与文案
- `src/app/overlay.rs`（当前 977 行）：
  - `MenuCommand` 新增两个变体：
    ```rust
    /// Prompt 编辑区：跳转并聚焦当前页绑定的 Agent 窗格。
    OpenBoundAgent,
    /// Prompt 编辑区：解除当前页与 Agent 的绑定并清空该 Agent 侧栏标题。
    UnbindBoundAgent,
    ```
  - `MenuCommand::requires_confirm` 追加 `| Self::UnbindBoundAgent`。
- `src/ui/text/workspace.rs`（当前 754 行）：
  ```rust
  pub const MENU_PAGE_OPEN_AGENT: &str = "Open agent";
  pub const MENU_PAGE_UNBIND_AGENT: &str = "Unbind agent";
  ```
- `src/ui/overlay/menu.rs`（当前 356 行）：
  ```rust
  MenuCommand::OpenBoundAgent => text::MENU_PAGE_OPEN_AGENT,
  MenuCommand::UnbindBoundAgent => {
      if confirming {
          text::MENU_CONFIRM_UNBIND
      } else {
          text::MENU_PAGE_UNBIND_AGENT
      }
  }
  ```

#### 6.2.2 菜单组装（`src/app/update/prompt/pages_view.rs::open_prompt_editor_menu`）
```rust
let bound_agent = match owner {
    PromptEditing::Item(item_id) if page.saved().is_some() => {
        super::super::agent_title::find_agent_bound_to_prompt(
            state,
            workspace,
            crate::app::state::AgentPromptRef {
                item_id,
                page_id: page,
            },
        )
        .is_some()
    }
    _ => false,
};
let mut commands = vec![
    MenuCommand::SelectAll,
    MenuCommand::CopyPageContent,
    MenuCommand::RenamePage,
    MenuCommand::NewPage,
    MenuCommand::ForkPage,
];
if bound_agent {
    commands.push(MenuCommand::OpenBoundAgent);
    commands.push(MenuCommand::UnbindBoundAgent);
}
if page_count > 1 {
    commands.push(MenuCommand::DeletePage);
}
```
> 排序考量：
> 1. 前 5 项索引 `0..=4`（`SelectAll`、`CopyPageContent`、`RenamePage`、`NewPage`、`ForkPage`）完全不变，未绑定页面零变化，100% 兼容现有 `pages_view/tests.rs`；
> 2. 危险删除项 `DeletePage` 始终保持在菜单最底部，与 `open_agent_menu`（`OpenPrompt / Unbind` 在 `CloseAgent` 之前）和 `open_todo_item_menu`（`OpenPrompt / UnbindTodoPrompt` 在 `DeleteTodo` 之前）完全统一。

#### 6.2.3 执行动作（`src/app/update/agent_title.rs` + `src/app/update/menu.rs`）
1. **`open_bound_agent_for_prompt(state, workspace, owner, page) -> bool`**：
   ```rust
   pub fn open_bound_agent_for_prompt(
       state: &mut AppState,
       workspace: usize,
       owner: PromptEditing,
       page: PromptPageId,
   ) -> bool {
       let PromptEditing::Item(item_id) = owner else {
           return false;
       };
       if page.saved().is_none() {
           return false;
       }
       let prompt = AgentPromptRef {
           item_id,
           page_id: page,
       };
       let Some((_, pane_id, _)) = find_agent_bound_to_prompt(state, workspace, prompt) else {
           return false;
       };
       // 若右侧 Prompt 钉在非当前激活工作区，先切回该工作区，否则 `focus_agent_pane` 会拒绝跨区窗格。
       if state.active_workspace != workspace {
           super::workspace::switch_workspace(state, workspace);
       }
       // 桌面态 prompt 在左且主区折叠时先展开主区，保证跳过去后窗格真正可见。
       if state.panes_collapsed {
           state.panes_collapsed = false;
       }
       super::pane::focus_agent_pane(state, pane_id)
   }
   ```
   - 紧凑模式下 `focus_agent_pane` → `focus_pane` → `set_focus(FocusedContainer::Panes)` 会自动把紧凑全屏切回 Chat 主区；
   - 桌面模式下切到对应 Tab、聚焦对应 Pane、清空选区、标记布局脏。
2. **`unbind_agent_for_prompt(state, workspace, owner, page) -> bool`**：
   ```rust
   pub fn unbind_agent_for_prompt(
       state: &mut AppState,
       workspace: usize,
       owner: PromptEditing,
       page: PromptPageId,
   ) -> bool {
       let PromptEditing::Item(item_id) = owner else {
           return false;
       };
       if page.saved().is_none() {
           return false;
       }
       let prompt = AgentPromptRef {
           item_id,
           page_id: page,
       };
       // 防御性清理工作区内所有指向该页的绑定（正常 1:1 仅命中 1 个，历史脏数据也能清干净）。
       let cleared = unbind_other_agents_for_prompt(state, workspace, prompt, None);
       // 若正有该页的 300ms 标题同步防抖挂起，一并撤销，避免空跑。
       if state
           .agent_title_sync
           .is_some_and(|pending| pending.workspace == workspace && pending.prompt == prompt)
       {
           state.agent_title_sync = None;
       }
       cleared
   }
   ```
3. **`src/app/update/menu.rs::activate_menu`** 新增两段薄匹配（合计 ~16 行，严守 1000 行上限）：
   ```rust
   (
       Some(MenuCommand::OpenBoundAgent),
       OverlayTarget::PromptPage {
           workspace,
           owner,
           page,
       },
   ) => {
       open_bound_agent_for_prompt(state, workspace, owner, page);
   }
   (
       Some(MenuCommand::UnbindBoundAgent),
       OverlayTarget::PromptPage {
           workspace,
           owner,
           page,
       },
   ) => {
       unbind_agent_for_prompt(state, workspace, owner, page);
       focus_prompt_when_editor(state);
   }
   ```
   > 注意：`OpenBoundAgent` 故意不调用 `focus_prompt_when_editor`，保持焦点落在刚打开的 Agent 窗格上；`UnbindBoundAgent` 保留焦点在 Prompt 编辑器。

---

## 7. 模块四详细设计：左侧 Agents 同步右侧 Prompt 标题（300ms 防抖）

### 7.1 瞬态防抖状态与零轮询唤醒

1. **`src/app/state/interaction.rs`** 新增纯值结构体：
   ```rust
   /// 右侧 Prompt 标题编辑同步到左侧绑定 Agents 的防抖计划。
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub struct AgentTitleSyncPending {
       pub workspace: usize,
       pub prompt: super::AgentPromptRef,
       pub due_at: Instant,
   }
   ```
2. **`src/app/state.rs`**（当前 996 行）：
   - 在 `AppState` 新增 1 行：`pub agent_title_sync: Option<AgentTitleSyncPending>,`
   - 在 `AppState::demo()` 新增 1 行：`agent_title_sync: None,`
   - 总行数 `996 + 2 = 998`（严格 ≤ 1000）。
3. **`src/app/update/interaction.rs`**：
   - `tick(state, now)` 新增：`let title_synced = super::agent_title::tick_agent_title_sync(state, now);` 并并入返回值（返回 `true` 立即触发 UI 重绘）。
   - `next_deadline(state)` 在 `!state.prompt.paste_proposal_open()` 条件下把 `state.agent_title_sync.map(|pending| pending.due_at)` 并入 `.min()` 集合——**完全事件驱动，零空转轮询且粘贴提案打开超 300ms 时绝不忙转**。
   - 防抖常量 `AGENT_TITLE_SYNC_DELAY = Duration::from_millis(300)` 唯一定义于 `src/app/update/agent_title.rs`。

### 7.2 同步核心算法（`src/app/update/agent_title.rs`）

#### 7.2.1 计算某页的权威显示标题（与 Recent 100% 同源）
```rust
/// 计算工作区内某已保存 Prompt 页的权威显示标题（与 Prompt `Recent` 抽屉同口径）：
/// 若该页正是当前编辑器打开的实时页，则读 `state.prompt.text()`，否则读 `page.content`。
/// 回退顺序与 `page_display_title` 一致：块标题 → 模板命令名 → 页名 → `Page N`。
fn resolve_bound_prompt_title(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    live_override: Option<&str>,
) -> Option<String> {
    let panel = &state.workspaces.get(workspace)?.prompt_panel;
    let item = panel.tree.item(prompt.item_id)?;
    let (index, page) = item
        .pages
        .iter()
        .enumerate()
        .find(|(_, candidate)| candidate.id == prompt.page_id)?;
    let content = match live_override {
        Some(text) => text,
        None => {
            let is_live = state.prompt_workspace() == workspace
                && panel.mode != crate::app::prompt::PromptMode::Tree
                && panel.editing == Some(PromptEditing::Item(prompt.item_id))
                && item.active_page == prompt.page_id;
            if is_live {
                state.prompt.text()
            } else {
                page.content.as_str()
            }
        }
    };
    Some(crate::app::prompt::page_display_title(page, index, content))
}
```

#### 7.2.2 防抖调度、到期执行与立即 Flush
```rust
/// 防抖时长：右侧 Prompt 标题编辑停止 300ms 后同步到左侧绑定 Agent。
pub const AGENT_TITLE_SYNC_DELAY: Duration = Duration::from_millis(300);

/// 实时编辑右侧 Prompt 后调度 300ms 尾沿防抖。
///
/// 仅在当前正编辑的已保存页确实存在绑定 Agent 时才置位定时器，避免无绑定页产生任何唤醒。
pub fn schedule_agent_title_sync(state: &mut AppState, now: Instant) {
    if state.prompt.paste_proposal_open() {
        return;
    }
    let workspace = state.prompt_workspace();
    let Some((item_id, page_id)) = state.workspaces.get(workspace).and_then(|ws| {
        let PromptEditing::Item(item_id) = ws.prompt_panel.editing? else {
            return None;
        };
        let active = ws.prompt_panel.tree.item(item_id)?.active_page;
        active.saved()?;
        Some((item_id, active))
    }) else {
        state.agent_title_sync = None;
        return;
    };
    let prompt = AgentPromptRef { item_id, page_id };
    if find_agent_bound_to_prompt(state, workspace, prompt).is_none() {
        if state
            .agent_title_sync
            .is_some_and(|pending| pending.workspace == workspace && pending.prompt == prompt)
        {
            state.agent_title_sync = None;
        }
        return;
    }
    state.agent_title_sync = Some(AgentTitleSyncPending {
        workspace,
        prompt,
        due_at: now + AGENT_TITLE_SYNC_DELAY,
    });
}

/// 定时轮询：到期且无未收束粘贴提案时，把最新标题同步到左侧绑定 Agent；返回是否发生变更。
pub fn tick_agent_title_sync(state: &mut AppState, now: Instant) -> bool {
    let Some(pending) = state.agent_title_sync else {
        return false;
    };
    if now < pending.due_at || state.prompt.paste_proposal_open() {
        return false;
    }
    state.agent_title_sync = None;
    sync_agent_title_for_prompt(state, pending.workspace, pending.prompt, None)
}

/// 将指定 Prompt 页的最新显示标题同步到该工作区绑定的 Agent（内容未变时为纯 no-op）。
pub fn sync_agent_title_for_prompt(
    state: &mut AppState,
    workspace: usize,
    prompt: AgentPromptRef,
    live_override: Option<&str>,
) -> bool {
    let Some(next_title) = resolve_bound_prompt_title(state, workspace, prompt, live_override)
    else {
        return false;
    };
    let next_trimmed = next_title.trim();
    if next_trimmed.is_empty() {
        return false;
    }
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    let mut changed = false;
    for tab in &mut ws.tabs {
        for pane_id in tab.layout.pane_ids() {
            let Some(pane) = tab.pane_mut(pane_id) else {
                continue;
            };
            if let Some((_, ov)) = pane.terminal_agent_title.as_mut()
                && ov.prompt == Some(prompt)
                && ov.text != next_trimmed
            {
                ov.text = next_trimmed.to_string();
                changed = true;
            }
        }
    }
    if changed {
        super::workspace::mark_workspace_layout_dirty(state, workspace);
    }
    changed
}

/// 工作区 Prompt 树整体重载后，刷新该工作区内所有已绑定 Agent 的标题。
pub fn sync_all_bound_agent_titles(state: &mut AppState, workspace: usize) -> bool {
    let Some(ws) = state.workspaces.get(workspace) else {
        return false;
    };
    let bindings: Vec<AgentPromptRef> = ws
        .tabs
        .iter()
        .flat_map(|tab| tab.layout.pane_ids().into_iter().filter_map(|pid| tab.pane(pid)))
        .filter_map(|pane| pane.terminal_agent_title.as_ref()?.1.prompt)
        .collect();
    let mut changed = false;
    for prompt in bindings {
        changed |= sync_agent_title_for_prompt(state, workspace, prompt, None);
    }
    changed
}
```

### 7.3 全路径接入点（确保不漏更、不误更）

| 触发场景 | 接入位置 | 行为 |
| --- | --- | --- |
| 实时打字、退格、粘贴确认、选区替换、剪切、芯片操作、撤销/重做、模板块操作 | `src/app/update/editor.rs`（`PromptEditSnapshot` + `finish_prompt_live_edit` + `cut_prompt_selection`）、`src/event/input.rs`、`src/app/update/menu/paste.rs` | 仅真实编辑触发 `schedule_agent_title_sync`（300ms 尾沿防抖）；`PastePanel` 按 `Esc` 取消回滚不计作有效编辑 |
| 防抖到期 | `src/app/update/interaction.rs::tick` + `next_deadline` | `tick_agent_title_sync(state, now)`，同步当前工作区及同 `repo_key` 对等工作区绑定 Agent，仅标题实际变化时标脏布局并重绘；跳过 `/title` 生成中的 `Generating title...` 占位文案 |
| 切页 / 切 Prompt / 切工作区 / 钉住切换 / 手动保存 / 关闭工作区 / 退出 / 自动保存 | `src/app/update/prompt/save.rs::commit_prompt_buffer`（早退分支前）与 `mark_prompt_page_persisted`；`src/app/update/workspace.rs::close_workspace`（布局快照前提交缓冲） | 清除挂起防抖并立刻同步当前及同 `repo_key` 对等工作区，确保关闭工作区前新标题先落入 `workspace_layout` 快照 |
| `/title` AI 自动标题生成回填 | `src/app/update/chat/title.rs::on_prompt_block_title_generated` | 无论前台显示页还是后台停泊页，回填完成后立即 `sync_agent_title_for_prompt` |
| 外部/DB 重载 Prompt 树 | `src/app/update/prompt/mod.rs::apply_prompt_tree` | 调用 `sync_all_bound_agent_titles(state, workspace)`，同时保留前台未保存编辑优先权 |
| 解绑 / 删除页或条目 / 关闭窗格或工作区 / 工作区顺序变动 | `agent_title.rs`（`clear_pending_agent_title_sync*`）、`prompt/{pages,items}.rs`、`workspace.rs`、`workspace_list.rs`、`worktree.rs`、`workspace_history/{mod,delete}.rs` | 主动清理失效防抖计划并同步迁移 `agent_title_sync.workspace` 下标 |

### 7.4 不变量与防坑点
1. **绝不修改 `pane.agent.title`（OSC 快照），绝不产生额外 `Effect`**：仅更新 `pane.terminal_agent_title.text` 并调用 `mark_workspace_layout_dirty`，保持现有测试 `terminal_agent_edit_title_commits_without_effects_or_snapshot_changes` 100% 通过。
2. **编辑正文未动标题时零重绘、零写盘**：`ov.text != next_trimmed` 守卫保证修改正文段落不会把 `layout_dirty` 置位，也不产生无意义重绘。
3. **粘贴提案与 `/title` 生成中均不同步占位符**：`state.prompt.paste_proposal_open()` 为真时不调度、不到期触发；`next_trimmed == PROMPT_TITLE_GENERATING` 且 `pending_prompt_titles` 存在同作用域在途请求时跳过占位同步。
4. **同仓库共享 Prompt 树隔离与联动**：同 `Some(repo_key)` 的主仓库与 linked worktree 联动同步；`cwd == None`（`repo_key() == None`）工作区严格隔离。
5. **文档注释同步更新**：已同步更新 `src/app/state/pane.rs` 与 `src/app/update/agent_title.rs` 注释，消除旧“静态快照”描述。

---

## 8. 测试与验证策略

### 8.1 需求 1（Web i18n）
- `src/config/tests.rs`：`web_language_round_trips_and_rejects_unknown_values`（默认 `"en"`、`"zh"` 往返、大小写/空格规范化、`null` 回退、非法值报错）。
- `src/settings/service/logs/tests.rs`：`web_language_persists_and_is_injected_into_the_page`（默认 `lang="en" data-lang="en"`、非法值 422 不落盘、`PUT {"web_language":"zh"}` 200 + 磁盘落盘 + `ConfigChanged` 事件 + 服务端注入 `lang="zh-CN" data-lang="zh"` + 局部更新不覆盖语言）。
- `src/settings/service/tests/page.rs`：校验 `web.html` 含 `id="web-lang-select"`、`/i18n_dict.js`、`/i18n.js` 静态路由放行、无外部 URL 扫描涵盖新脚本、保留全部既有 `.web-theme-*` 与无原生 `<select>` 断言。
- `tests/web_assets.rs`：更新 `SCRIPTS` 顺序（Node `--check` 逐文件+拼接语法校验、无重复顶层声明、无 `.innerHTML`、无 `element(`、全部 `getElementById` 存在、且校验 `web.html` 所有 `data-i18n*` 静态文案在 `I18N_ZH` 中有映射）。
- `tests/web_i18n.rs`（新增）：校验 `I18N_ZH` 零重复键、100% JS 字面量覆盖、100% `{placeholder}` 一致，以及 Node VM 运行时回归（`loadWebLanguage` 去重、MCP/Skills 多行未完成输入保留、Home 骨架/错误态标签、Sandbox `Rules: unavailable`、OpenClaw 导入横幅与密码显隐保持）。

### 8.2 需求 2（lx 大折叠优化 + 箭头颜色闪烁）
- `src/app/update/chat/loading/tests.rs`（新增）：主聊天空闲仅外部 ACP Agent 运行（含 `ask` 挂起）时 `advance_lx_loading` 正常推进 `loading_frame`。
- `src/app/state/lx/chat/queries/tests.rs`：工具后流式 `Thinking` 直接入组、工具间空白 `PartKind::Text` 透明桥接、手动展开的尾随 `Reasoning` 阻断、`toggle_summary_group` 清理尾随 `thinking_toggled` 与吞并区间内孤儿 `summary:<other>` 槽位。
- `src/ui/main_content/lx/history/tool_summary/tests.rs`：运行中且 `animating == true` 时字形恒为 `» `/`« ` 并按 `STEP_BREATH_TICKS` 在亮粗与压暗间闪烁、完成或 `animating == false` 时静止在压暗 `» `/`« `。
- `src/ui/main_content/lx/history/tests/tool_summary/{mod,streaming}.rs`（由单体拆分）：验证 `Tool1 → Thinking(streaming) → Tool2 → Thinking(streaming) → Text` 全过程行数无回弹、`[Tool1(Done), Text("\n "), Reasoning(streaming)]` 展开态无多余空行与 `CardRegion` 命中宽刷新。
- `src/event/tests/lx_tool_summary.rs`：更新 `v08` 并新增 `v11`（仅尾随流式思考时颜色闪烁、`ask` 冻结与点击展开/收起 E2E）。

### 8.3 需求 3 & 4（Prompt 菜单 + 1:1 绑定 + 300ms 防抖同步）
- `src/app/overlay/tests.rs`：`UnbindBoundAgent` 纳入 `requires_confirm`、`OpenBoundAgent` 纳入免确认集。
- `src/app/update/prompt/pages_view/tests.rs`：未绑定隐藏 / 已绑定显示两项、`OpenBoundAgent` 跨 Tab/跨工作区跳转、`UnbindBoundAgent` 二次确认。
- `src/app/update/agent_title/binding_tests.rs`（拆分子模块）：1:1 绑定驱逐旧 Agent、打开/解绑 Agent 与退出态清理。
- `src/app/update/agent_title/sync_tests.rs`（拆分子模块）：300ms 尾沿防抖、`next_deadline`、正文无改动不标脏、删空回退、切页/保存/关闭工作区先提交再快照、`repo_key` 同仓库对等工作区同步、`/title` 占位抑制与完成回填、`apply_prompt_tree` 重载、粘贴提案与 `Esc` 取消不误延、删页/关窗格清理挂起计划。

### 8.4 最终校验命令
- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --test web_assets --test web_i18n`
- 针对受影响模块运行全部 `cargo test` 套件（全部通过）
- TUI 视觉与 Web 控制台交互效果由用户运行 `cargo run` 在终端与浏览器中最终确认。

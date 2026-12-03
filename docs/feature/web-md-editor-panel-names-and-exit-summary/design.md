# Web 长文本 Markdown 编辑器、TUI 快捷面板改名与退出终端统计卡片：详细设计

> 状态：**已完成实现与自动化验证（在 `.worktrees/web-md-editor-panel-names-and-exit-summary` 分支待用户确认合并）**
> 日期：2026-12-03
> 任务目录：`docs/feature/web-md-editor-panel-names-and-exit-summary/`（含 `design.md`、`task.md`）
> 数据库变更：**无**（不修改 SQLite schema，不递增 `SCHEMA_VERSION`；仅在退出前对现有 `usage_log` / `agent_session` / `agent_message` / `agent_tool_call` 表执行一次只读聚合查询）
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`

---

## 1. 背景与需求总览

本次任务包含 3 项清晰解耦但共同面向交互一致性与终端体验打磨的能力建设：

1. **模块一：Web 设置页长文本输入框对齐 TUI `Prompt` 编辑器（`assets/web.html`）**
   - 为设置页中全部 **8 个 Markdown / 提示词类长文本 `<textarea>`** 引入原位语法高亮渲染（对齐 `src/ui/markdown.rs` + `src/ui/right_panel/prompt/mod.rs`）、光标锚定的 Markdown 快捷输入菜单（对齐 `src/app/markdown.rs::BlockPanel`），以及 2 空格缩进与列表续写/回退规则（对齐 `src/app/prompt/{list,navigation,wrap}.rs`）。
   - 严格遵守 `docs/standards/html-assets.md`：原生 HTML/CSS/JS、零构建链、零外链、零 `innerHTML`、兼容 Default 与 Glass 双主题与 EN/中文多语言。
2. **模块二：TUI `Prompt` / `Docs` / `Todo` / `lx` 快捷输入面板去 `Command` 化改名**
   - 移除所有面向用户的输入浮层面板标题中的 `Command` / `Commands` 字样，统一替换为语义直观的英文单词（`Markdown` / `Mention` / `Insert` / `Actions` / `Types`），与全站既有面板（`Paste` / `References` / `Worktrees` / `Todo` / `Model` / `Resume`）命名风格保持一致。
3. **模块三：应用完全退出后的终端品牌与操作统计卡片**
   - 在 `tui.restore()?` 完全恢复终端之后，向终端打印带 20×7 半块像素 `LX` 彩标、本次运行时长、本次新增操作统计（`lx-tui` 模式）与 `lx` 使用统计（双模式，独立 `lx` 模式附带 `Resume` 恢复命令）及底部单行暗灰资源释放脚注的精致无底色圆角卡片。
   - 具备 4 档终端列宽响应式降级（`W >= 72` / `44..72` / `26..44` / `< 26`）与非 TTY / `NO_COLOR` 纯文本降级，打印时严格保证零错位、零折行变形。

---

## 2. 已确认的产品边界决策（Grill Me 收口）

以下 8 项边界决策均已与用户逐项盘问并确认：

| # | 模块 | 决策项 | 已确认方案 |
| --- | --- | --- | --- |
| Q1 | 模块一 | Web 长文本输入框覆盖范围 | **A 类全部 8 个提示词/Markdown 框启用**：`#cmd-body`（唯一开启 `&&&`/`+++` 模板块高亮与左侧 `▎` 竖条）、`#docs-cmd-body`、`#skill-body`、`#subagent-prompt`、`#ai-web-deepseek-prompt`、`#ai-web-gemini-prompt`、`#ai-web-grok-prompt`、`#hook-llm-prompt`（其余 7 处走纯 Markdown 高亮）。B 类 9 个纯结构化配置框（Sandbox / OpenClaw paste / MCP / Hooks command & JSON）保持原生 `<textarea>`。 |
| Q2 | 模块一 | 渲染形式与实现方案 | **方案 A（单栏原位高亮 + 透明 `<textarea>` 叠同步高亮底层）**：不设分栏预览窗格（守住 `page.rs` `!contains("cmd-preview")` 断言）；完整保留原生中文 IME、撤销/重做、选区复制粘贴与 `.value` 绑定；零 `innerHTML`；长列表自动软折行不强做单行悬挂缩进，按键缩进规则 100% 对齐 TUI。 |
| Q3 | 模块一 | Markdown 快捷输入菜单 | **方案 A（100% 对齐 TUI `BlockPanel`）**：仅由 6 类行首 Markdown 块前缀（`#`..`######`、`-`/`*`/`+`、`1.`/`1)`、`>`、```` ``` ````/`~~~`、`|`）在代码块外且光标位于行尾（且上行非同类续写）时触发；不额外给 `/` 或 `@` 挂菜单。菜单标题为 `Markdown`（支持 EN/中文），支持 `↑`/`↓`/`Enter`/`Tab`/`Esc`/鼠标点击，自动避让视口翻转。 |
| Q4 | 模块一 | 缩进与换行规则 | **方案 A（TUI 6 项规则全对齐 + 多行框选批量缩进）**：统一 `INDENT_UNIT = 2`（`\t` 净化为 `"  "`）；单光标 `Tab` 在普通行行首插 2 空格、在围栏代码块内光标处插 2 空格；框选多行时 `Tab`/`Shift+Tab` 批量缩进/反缩进并保持选区；`Enter` 列表自动续写与空项降级/退出；`Shift/Ctrl/Cmd+Enter` 行尾继承缩进换行；`Backspace` 列表标记三态删除；多行粘贴续行自动补基缩进。 |
| Q5 | 模块二 | TUI 快捷输入面板新标题 | **方案 A**：`BLOCK_PANEL_TITLE`: `"Commands"` → `"Markdown"`（与 `LX_BLOCK_PANEL_TITLE`、Web 菜单三端同名）；`MENTION_PANEL_TITLE`: `"@Command"` → `"Mention"`；`SLASH_PANEL_TITLE`: `"/Command"` → `"Insert"`；新增 `TODO_TYPE_PANEL_TITLE`: `"Types"`（供 Todo 类型面板）；`LX_SLASH_PANEL_TITLE`: `"/Command"` → `"Actions"`。 |
| Q6 | 模块三 | 退出卡片触发范围与旧摘要 | **方案 A**：`lx-tui` 完整模式与 `lx` 独立模式双模式均显示并按模式裁剪统计项；替换原有纯文本 `released resources` 列表，将非零释放项浓缩为卡片底部的 1 行暗灰 `Released` 脚注；`startup_trust` 拒绝与异常 panic 不显示；非 TTY 或 `NO_COLOR` 自动去色降级。 |
| Q7 | 模块三 | 统计维度与数据口径 | **方案 A（混合精准口径）**：运行时长由 `AppState.run_stats` 精确计时；`Activity`（Prompts / Pages / Folders / Docs / Todos 新增与完成 / Tabs / Panes，仅 `lx-tui` 模式）由主进程 `RunStats` 精准计数；`lx usage`（Sessions / Turns / Tool calls / Tokens `in · out · cache` / Est. Cost / Top 2 Models）在退出收尾提交 DB 后、关闭前查 SQLite 时间窗口 `created_at_ms >= started_at_ms`（独立 `lx` 模式叠加 `session_id IN touched_sessions` 白名单，并附带 `Resume · lx chat --session <id>`）。零值项自动省略。 |
| Q8 | 模块三 | 终端打印布局与窄屏降级 | **方案 A（4 档响应式无底色圆角卡片）**：复用 `brand::ICON_LX` 20×7 半块像素彩标（透明底、ANSI 256 粉→蓝品牌色），最大宽 74 列，按退出瞬间终端实测列宽 `W` 分 4 档（`W >= 72` 双栏、`44..72` 上下堆叠、`26..44` 无像素标紧凑卡片、`< 26` 无边框极简行），每行严格保证 `visible_width <= W`。 |

---

## 3. 文件变更清单与行数红线控制

严格遵守 `AGENTS.md`：生产代码单文件 ≤ 1000 行（拆分后控制在 ~500 行），单测试文件 ≤ 1500 行。

| 模块 | 文件路径 | 变更类型 | 现行数 / 预估行数 | 红线与职责说明 |
| --- | --- | --- | ---: | --- |
| 模块一 | `assets/settings_md_lex.js` | **新增** | ~320 | 纯函数模块：Markdown + `&&&`/`+++` 词法扫描、`block_trigger` / `block_commands` / `block_insertion`、列表解析/续写/三态删除、多行粘贴基缩进（无 DOM 依赖，可直接在 Node VM 单测） |
| 模块一 | `assets/settings_md_editor.js` | **新增** | ~440 | DOM 增强器：8 个 `<textarea>` 包装为 `.md-editor`、同步高亮底层（零 `innerHTML`）、属性劫持同步 programmatic `.value`、键盘缩进与换行、光标像素坐标测量与 `Markdown` 快捷浮层菜单 |
| 模块一 | `assets/web.html` | 修改 | 1753 → 1755 | 仅追加 2 行 `<script src="/settings_md_lex.js">` 与 `<script src="/settings_md_editor.js">`（不改动任何已有 `<textarea>` ID 与属性，守住 `#skill-body rows="22"` 等全部断言） |
| 模块一 | `assets/settings.css` | 修改 | ~550 → ~700 | 新增 `.md-editor` 叠层布局、Prompt 对齐语义配色 CSS 变量（`:root` 令牌）、`&&&`/`+++` 左侧 `▎` 竖条与 `▂` 顶线、`.md-quick-menu` Default 主题浮层样式 |
| 模块一 | `assets/theme.css` | 修改 | ~680 → ~740 | `html[data-theme="glass"]` 下的 `.md-editor` 圆角/聚焦描边与 `.md-quick-menu` 液态玻璃浮层样式 |
| 模块一 | `assets/settings.js` | 修改 | ~970 → ~980 | 在 `initSettingsView()` 中调用 `initMarkdownEditors()`，在 `showTab()` 切换后调用 `syncVisibleMarkdownEditors()`，在 `refreshSettingsI18n()` 中刷新打开中的快捷菜单文案 |
| 模块一 | `assets/i18n_dict.js` | 修改 | ~890 → ~910 | 补全快捷菜单 EN→ZH 字典项（`Markdown`、`Heading 1`..`Heading 6`、`Bullet List`、`Task List`、`Numbered List`、`Quote`、`Code Block`、`Table`、`↑↓ select · ↵ insert · esc close`） |
| 模块一 | `src/settings/service/page.rs` | 修改 | 164 → 174 | `asset()` 白名单登记 `/settings_md_lex.js` 与 `/settings_md_editor.js` |
| 模块一 | `docs/standards/html-assets.md` | 修改 | 136 → 142 | 同步脚本清单与加载顺序说明 |
| 模块一 | `tests/web_assets/main.rs` + `tests/web_assets/md_editor.rs` | 修改 / **新增** | ~450（新增） | 同步 `SCRIPTS` 清单；新增 `md_editor.rs`（Node VM 全量覆盖词法/模板块/`block_trigger`/列表续写/三态 Backspace/多行缩进/粘贴缩进 + DOM/CSS/i18n/无 `innerHTML` 契约） |
| 模块二 | `src/ui/text/workspace.rs` | 修改 | ~760 | `BLOCK_PANEL_TITLE = "Markdown"`、`MENTION_PANEL_TITLE = "Mention"`、`SLASH_PANEL_TITLE = "Insert"`，新增 `TODO_TYPE_PANEL_TITLE = "Types"` |
| 模块二 | `src/ui/text.rs` | 修改 | ~750 | `LX_SLASH_PANEL_TITLE = "Actions"`，重导出 `TODO_TYPE_PANEL_TITLE` |
| 模块二 | `src/ui/right_panel/todo/type_panel.rs` | 修改 | ~220 | 将 `title: Some(text::SLASH_PANEL_TITLE)` 改为 `title: Some(text::TODO_TYPE_PANEL_TITLE)` |
| 模块二 | `src/ui/text/tests.rs` & 关联 UI 面板测试 | 修改 | 视原文件 | 补入 `TODO_TYPE_PANEL_TITLE` 英文单宽校验，更新 `todo/tests/type_panel.rs` 及任何硬编码 `"Commands"` / `"/Command"` / `"@Command"` 的断言 |
| 模块三 | `src/app/state/run_stats.rs` | **新增** | ~180 | `RunStats`（进程级计时、操作新增计数器、独立模式 `touched_sessions` 与 `last_session_id`）、`RunUsageSnapshot`、`RunModelUsage`、`ExitSummaryData` |
| 模块三 | `src/app/state.rs` | 修改 | 957 → 964 | `AppState` 挂载 1 个字段 `pub run_stats: RunStats`（严格守住 ≤ 1000 红线） |
| 模块三 | `src/db/usage/exit_stats.rs` + `tests.rs` | **新增** | ~200 / ~220 | `Database::run_exit_usage_snapshot(started_at_ms, session_filter)`：一次查询汇聚 `usage_log` + `agent_session` + `agent_message` + `agent_tool_call` 与 Top 2 模型 |
| 模块三 | `src/db/service.rs` & `docs.rs` & `workspace.rs` & `chat.rs` | 修改 | 各 +4~12 行 | 在 Prompt / Page / Folder / Doc / DocFolder / Todo 落库成功与 Chat 会话触达点递增 `state.run_stats` |
| 模块三 | `src/app/update/workspace.rs` & `menu/mod.rs` & `todo.rs` & `todo/group.rs` | 修改 | 各 +2~6 行 | 在新建 Tab、分屏 Pane、新增 Todo、将 Todo 切换为 `Done` 时递增 `state.run_stats` |
| 模块三 | `src/ui/exit_summary.rs` + `tests.rs` | **新增** | ~380 / ~300 | 纯函数终端退出卡片渲染器：复用 `brand::ICON_LX` & `style::logo_pixel`、4 档宽度响应式排版、ANSI 256 / 无色双模式、`unicode_width` 精确对齐 |
| 模块三 | `src/event/cleanup.rs` & `src/event/tests/cleanup.rs` | 修改 | ~520 / ~620 | `ExitCleanupReport::format_compact_footer()` + `shutdown_for_exit` 在 `persistence.shutdown(state)` 后查询 DB 组装 `ExitSummaryData` 并调用 `ui::exit_summary::format_exit_summary` 写入 `state.exit_cleanup_summary` |

---

## 4. 模块一详细设计：Web 长文本 Markdown 编辑器

### 4.1 架构与 DOM 结构（透明 `<textarea>` + 同步高亮底层）

为了在不破坏现有 6 个设置脚本（`settings_commands.js` / `settings_docs.js` / `settings_skills.js` / `settings_subagents.js` / `settings_ai_web.js` / `settings_hooks.js`）任何 `#id` 与 `.value` 读写的前提下实现原位语法高亮，`enhanceMarkdownEditor(textarea, opts)` 在初始化时将目标 `<textarea>` 原地包裹为如下 DOM 结构（纯 `document.createElement`，**绝对禁止 `innerHTML`**）：

```html
<!-- 运行时由 settings_md_editor.js 包裹生成，静态 web.html 保持原样 -->
<div class="md-editor" data-md-templates="true|false">
  <div class="md-editor-backdrop" aria-hidden="true">
    <div class="md-editor-content">
      <!-- 每条逻辑行一个 .md-line（块内行附加 .md-in-block / .md-block-template / .md-block-supple / .md-block-start） -->
      <!-- 行内为纯 textContent 的 <span class="md-tok-..."> 节点 -->
    </div>
  </div>
  <textarea id="cmd-body" class="md-editor-input" spellcheck="false"></textarea>
</div>
```

#### 关键布局不变量（确保文字与光标像素级严丝合缝）

叠层高亮最容易踩的坑是**底层与顶层文字换行位置错位（1px 偏移累积导致光标漂移）**。设计上强制以下 6 条几何不变量：

1. **排版属性完全同源**：`.md-editor-backdrop` 与 `.md-editor-input` 共享**完全相同**的 `font-family`（强制等宽 `ui-monospace, SFMono-Regular, Menlo, monospace`，即使在 Glass 主题下编辑器区也必须保持等宽字体，防止中英文与 Markdown 符号不等宽偏移）、`font-size: 13px`、`line-height: 1.55`、`letter-spacing: 0`、`tab-size: 2`、`white-space: pre-wrap`、`overflow-wrap: break-word`、`word-break: normal`、`box-sizing: border-box`、`border: 1px solid transparent`、`padding: 8px 10px`（在 `#cmd-body` 启用模板块时统一预留 `padding-left: 16px` 给左侧 `▎` 竖条定位，绝不随某行在块内/块外动态改变左右 padding，从而确保 `<textarea>` 与底层行宽永远逐像素相等！）。
2. **禁止改变字形的装饰**：任何 token 样式**禁止**更改 `font-size`、`letter-spacing`、左右 `padding`、`margin`、`border`；允许 `color`、`font-weight: 600`（等宽字体下 bold 不改字符宽；在 Glass/系统字体下额外声明 `font-synthesis-weight: none` 或实测 Menlo/SFMono 等宽 bold 同宽）、`font-style: italic`、`text-decoration: underline / line-through`、`opacity`。
3. **滚动条宽度同步**：`.md-editor-input` 固定 `overflow-y: auto; scrollbar-gutter: stable;`（或由 JS 在 `syncLayout()` 中按 `textarea.clientWidth` 动态同步 `backdrop.style.width = textarea.clientWidth + 'px'`），彻底消除“出现纵向滚动条后 `<textarea>` 可用宽度变窄 8px 导致折行错位”的经典 bug！
4. **滚动偏移同步**：监听 `textarea` 的 `scroll` 事件，以 `backdrop.scrollTop = textarea.scrollTop; backdrop.scrollLeft = textarea.scrollLeft;`（或 `content.style.transform = translate3d(-scrollLeft, -scrollTop, 0)`）实时同步，零延迟。
5. **尾行空行哨兵**：当正文以 `\n` 结尾或为空行时，底层该行必须写入零宽/换行占位（`'\u200b'` 或末尾追加 `'\n'`），否则浏览器会折叠空 `<div>` 高度导致光标在文末空行错位。
6. **程序赋值自动同步**：`enhanceMarkdownEditor()` 通过 `Object.defineProperty(textarea, 'value', ...)` 包装该元素实例的 `value` getter/setter（委托给 `HTMLTextAreaElement.prototype` 原生描述符），每当 `settings_commands.js` / `settings_skills.js` 等脚本执行 `el.value = '...'` 时自动触发重绘；同时用 `ResizeObserver` 监听尺寸变化（处理 `view-settings` 子 tab 从 `display: none` 切换为可见时的宽度重算）。

#### 8 个目标输入框与高度/容器兼容策略

| 目标 ID | 所在视图 | `templates` | 原布局样式 | 包裹后的高度继承策略 |
| --- | --- | :---: | --- | --- |
| `#cmd-body` | Right Panel → Prompt | `true` | `.editor-markdown` 内 `flex: 1 1 auto; min-height: 260px` | `.md-editor` 继承 `flex: 1 1 auto; min-height: 260px`，内部 `<textarea>` 填满 `100%` |
| `#docs-cmd-body` | Right Panel → Docs | `false` | `.editor-markdown` 内 `flex: 1 1 auto; min-height: 260px` | 同上 |
| `#skill-body` | Skills | `false` | `min-height: 420px; rows="22"` | `.md-editor` 设 `.md-editor-tall`（`min-height: 420px`） |
| `#subagent-prompt` | Subagents | `false` | `min-height: 260px; rows="18"` | `.md-editor` 设 `.md-editor-subagent`（`min-height: 340px`） |
| `#ai-web-deepseek-prompt` | AI Web → DeepSeek | `false` | `.ai-web-prompt-input`（`min-height: 240px; resize: vertical`） | `.md-editor` 设 `.md-editor-resizable`（`min-height: 240px; resize: vertical; overflow: hidden`） |
| `#ai-web-gemini-prompt` | AI Web → Gemini | `false` | 同上 | 同上 |
| `#ai-web-grok-prompt` | AI Web → Grok | `false` | 同上 | 同上 |
| `#hook-llm-prompt` | Hooks → LLM Evaluator | `false` | `rows="5"` | `.md-editor` 设 `.md-editor-compact`（`min-height: 120px; resize: vertical`） |

> 注意：`assets/web.html` 中 `#skill-body` 仍保持原始 `<textarea id="skill-body" rows="22"></textarea>`，满足 `src/settings/service/tests/page.rs:66` 的精确字符串断言。

---

### 4.2 词法扫描与着色规则（`assets/settings_md_lex.js` — 精确对齐 `src/ui/markdown.rs`）

#### 4.2.1 块结构扫描 `scanBlocks(lines)`（仅 `templates: true` 时启用）
完全移植 `src/app/markdown/blocks.rs::block_scan`：
- 围栏代码块（≤3 前导空格 + ≥3 个 `` ` `` 或 `~`）内不识别 `&&&`/`+++`。
- 每份文本至多识别第一个 `&&& ... --start` 块（`templateSeen` 守卫），可闭合于 `&&& ... --end`（含可选状态 `todo` / `in_progress` / `done`）；`+++ ... --start` / `+++ ... --end` 支持多个补充块。
- 输出每行元信息：`null | { kind: 'template' | 'supple', role: 'start' | 'middle' | 'end', separator: boolean }`。
- 渲染映射：
  - `role === 'start'`：行顶部叠加 `::before` 伪元素绘制 `▂` 等效细横线（颜色跟随 `template` 品牌粉 / `supple` 品红）；
  - 块内所有行在左槽绘制 2px `▎` 竖条（`--md-block-template` / `--md-block-supple`）；
  - 块内空结构分隔行（`separator === true`）右侧渲染暗灰分割线视觉。

#### 4.2.2 逻辑行与行内词法 `scanMarkdown(text, templates)`
精确对齐 `src/ui/markdown.rs::scan` / `scan_plain` / `scan_line` / `scan_inline`：

1. **代码围栏**：开闭围栏整行标 `marker`，围栏内整行标 `code-block`（不解析内部任何语法）。
2. **模板块结构行**（`templates === true` 且命中 `blockInfo`）：
   - `&&&` 起止行：`&&&` / `--start` / `--end` / 状态标 `template-marker`，命令名（如 `addTemplate` / `bugTemplate` / 自定义名）标 `template-cmd`，`{title: …}` 标 `template-title`。
   - `+++` 起止行：`+++` / `--start` / `--end` 标 `supple-marker`，命令名标 `supple-cmd`，`{title: …}` 标 `template-title`。
   - 块内 `Middle` 行：独立 `{title: …}` 标 `template-title`；`{wt:…}` 标 `template-marker`；`- <PresetField>:`（8 个预设字段：`Reference`、`Location`、`Description`、`Reproduction`、`Requirements`、`Expectations`、`Goal`、`Notes`，支持英文 `:` 与中文 `：`）拆为 `field-marker-<key>` + `field-<key>` + `field-marker-<key>`，冒号后继续 `scanInline()`。
3. **标题**：行首无前导空格、1–6 个 `#` + 空白或行尾 → `#` 段 `heading-marker`，正文 `heading`。
4. **水平分割线**：`>= 3` 个同种 `-` / `*` / `_` 及空白组成 → 整行 `marker`。
5. **引用**：允许前导空格 + 重复 `>` 链 → 前缀 `marker`，剩余整行 `quote`（与 Rust 一致，引用内不再二次解析行内语法）。
6. **列表与任务列表**：
   - 无序：前导空格 + `-` / `*` / `+` + 空白 → `list-bullet`；若紧跟 `[ ] ` → `task-open`，`[x] ` / `[X] ` → `task-done`。
   - 有序：前导空格 + 数字 + `.` / `)` + 空白 → `list-ordered`。
   - 前缀之后调用 `scanInline()`。
7. **行内语法 `scanInline()`（严格按 Rust 优先级）**：
   1. `` `code` `` → `marker` + `inline-code` + `marker`（内部不递归解析）
   2. `@ref/<non-ws>` → `short-ref`
   3. `@[refer-file|refer-folder|refer-image|refer-skill|refer-mcp|refer-subagent|refer-external](...)` → `refer-file` / `refer-folder` / `refer-image`
   4. `@path`（位于行首、空白或 `[` 之后）→ `file-mention`
   5. `**bold**` → `marker` + `strong` + `marker`（**刻意不支持 `__...__`**，避免误染代码标识符）
   6. `~~strike~~` → `marker` + `strike` + `marker`
   7. `*em*` → `marker` + `em` + `marker`（**刻意不支持 `_..._`**，避免误染蛇形命名）
   8. `[text](url)` → `marker` + `link-text` + `marker` + `url` + `marker`
   9. 裸 `http://` / `https://` → `url`

#### 4.2.3 配色令牌映射（`assets/settings.css` `:root` — 对齐 `src/ui/style.rs` ANSI 调色板）

所有颜色严格定义为 CSS 变量，禁止在组件规则中硬编码色值，同时兼顾暗底可读性与 Default/Glass 双主题视觉协调：

```css
:root {
  --md-marker: #6e7681;
  --md-heading-marker: rgba(234, 179, 8, 0.58);
  --md-heading: #facc15;
  --md-strong: #facc15;
  --md-em: #fde047;
  --md-strike: #f87171;
  --md-inline-code: #fca5a5;
  --md-code-block: #d4d4d8;
  --md-quote: #e879f9;
  --md-link-text: #7dd3fc;
  --md-url: #38bdf8;
  --md-list: #facc15;
  --md-task-open: #facc15;
  --md-task-done: #4ade80;
  --md-mention: #facc15;
  --md-refer-file: #86efac;
  --md-refer-folder: #fb923c;
  --md-refer-image: #f0abfc;
  --md-short-ref: #c084fc;
  --md-template-title: #38bdf8;
  --md-template-cmd: #ffafd7;
  --md-supple-cmd: #f0abfc;
  --md-block-template: #ffafd7;
  --md-block-supple: #e879f9;
  /* 8 个模板预设字段色（严格对应 src/ui/style.rs Indexed 116/215/111/203/114/222/175/183） */
  --md-field-reference: #87d7d7;
  --md-field-location: #ffaf5f;
  --md-field-description: #87afff;
  --md-field-reproduction: #ff5f5f;
  --md-field-requirements: #87d787;
  --md-field-expectations: #ffd787;
  --md-field-goal: #d787af;
  --md-field-notes: #d7afff;
}
```

---

### 4.3 Markdown 快捷输入菜单（100% 对齐 `src/app/markdown.rs::BlockPanel`）

#### 4.3.1 触发与候选项计算（`assets/settings_md_lex.js`）

```javascript
// 精确对应 src/app/markdown.rs::block_trigger / block_commands / block_insertion
function matchMdBlockTrigger(text, cursor) {
  const start = mdLineStart(text, cursor);
  const end = mdLineEnd(text, cursor);
  if (cursor !== end) { return null; }
  const line = text.slice(start, end);
  const matched = mdMatchMarker(line);
  if (!matched) { return null; }
  if (mdOpenFence(text.slice(0, start)) !== null) { return null; }
  if (mdContinuesPrevious(text, start, matched.kind)) { return null; }
  return { from: start + matched.indent, to: cursor, kind: matched.kind };
}

const MD_BLOCK_COMMANDS = {
  heading: [
    { id: 'h1', label: 'Heading 1', preview: '#', text: '# ', cursor: 2 },
    { id: 'h2', label: 'Heading 2', preview: '##', text: '## ', cursor: 3 },
    { id: 'h3', label: 'Heading 3', preview: '###', text: '### ', cursor: 4 },
    { id: 'h4', label: 'Heading 4', preview: '####', text: '#### ', cursor: 5 },
    { id: 'h5', label: 'Heading 5', preview: '#####', text: '##### ', cursor: 6 },
    { id: 'h6', label: 'Heading 6', preview: '######', text: '###### ', cursor: 7 },
  ],
  unordered: [
    { id: 'bullet', label: 'Bullet List', preview: '-', text: '- ', cursor: 2 },
    { id: 'task', label: 'Task List', preview: '- [ ]', text: '- [ ] ', cursor: 6 },
  ],
  ordered: [
    { id: 'ordered', label: 'Numbered List', preview: '1.', text: '1. ', cursor: 3 },
  ],
  quote: [
    { id: 'quote', label: 'Quote', preview: '>', text: '> ', cursor: 2 },
  ],
  code: [
    { id: 'code', label: 'Code Block', preview: '```', text: '```\n```', cursor: 4 },
  ],
  table: [
    { id: 'table', label: 'Table', preview: '| |', text: '|  |  |\n| --- | --- |\n|  |  |', cursor: 2 },
  ],
};
```

#### 4.3.2 浮层定位与交互细节（`assets/settings_md_editor.js`）
- **单实例挂 `document.body`**（`.md-quick-menu`，`position: fixed; z-index: var(--z-menu)`），彻底避免被 `.editor-card { overflow: hidden }` 或 `<fieldset>` 裁剪。
- **光标精确锚定**：通过同步镜像测量 `backdrop` 中当前光标位置或轻量 offscreen mirror 计算光标视口坐标 `(caretLeft, caretBottom, caretTop)`：
  - 默认紧贴光标下一行左对齐弹出（`top = caretBottom + 4`）；
  - 当视口下方剩余高度不足菜单高度时自动翻转到光标上方（`top = caretTop - menuHeight - 4`）；
  - 横向夹紧在 `[8, window.innerWidth - menuWidth - 8]`，防止贴右边界溢出。
- **菜单结构（对齐 TUI `command_panel` 与 Web `select-menu` 美学）**：
  - 顶栏标题：`Markdown`（经 `t('Markdown')` 翻译）
  - 候选列表：左侧 `t(item.label)`，右侧暗灰等宽 `item.preview`（如 `#`、`- [ ]`、` ``` `、`| |`），激活项铺 `var(--option-selected)` / Glass 胶囊高光。
  - 底栏提示：`t('↑↓ select · ↵ insert · esc close')`
- **交互状态机**：
  - 仅在 `selectionStart === selectionEnd` 且非 IME 组合态（`!isComposing`）的文本编辑后刷新；
  - `ArrowDown` / `ArrowUp` 循环切换激活项并 `preventDefault()`；
  - `Enter` / `Tab` 采纳当前激活项：用 `applyTextEdit(textarea, trigger.from, trigger.to, item.text, trigger.from + item.cursor)` 替换（优先使用 `document.execCommand('insertText')` 保留原生撤销栈，并在不支持环境回退 `setRangeText` + 派发 `input` 事件触发 `refreshActionBars()`），关闭菜单并置 `suppressed = true`；
  - `Escape` 关闭菜单并置 `suppressed = true`（光标移动不解除抑制，直到下一次文本变更才重新评估，与 TUI `panel_suppressed` 完全一致）；
  - 鼠标 `mousedown` 调 `e.preventDefault()` 防止 `<textarea>` 失焦，点击即采纳；`blur` 或窗口滚动/切 Tab 时立即收起。

---

### 4.4 缩进与列表编辑规则（100% 对齐 `src/app/prompt/`）

核心纯编辑计算全部放在 `assets/settings_md_lex.js`（方便 Node VM 单元测试直接断言输入/输出文本与光标位置）：

```javascript
const MD_INDENT_UNIT = 2;
const MD_TAB_STOP = '  ';

// 1. Tab / Shift+Tab（支持单光标与多行框选）
function computeTabEdit(text, selStart, selEnd, outdent) {
  // 多行框选（或选区跨行）：批量对涉及的每一逻辑行行首增/减 2 空格
  if (selStart !== selEnd && text.slice(selStart, selEnd).includes('\n')) {
    const blockStart = mdLineStart(text, selStart);
    const effectiveEnd = selEnd > blockStart && text[selEnd - 1] === '\n' ? selEnd - 1 : selEnd;
    const blockEnd = mdLineEnd(text, effectiveEnd);
    const lines = text.slice(blockStart, blockEnd).split('\n');
    let firstDelta = 0;
    let totalDelta = 0;
    const nextLines = lines.map((line, idx) => {
      if (!outdent) {
        if (idx === 0) { firstDelta = MD_INDENT_UNIT; }
        totalDelta += MD_INDENT_UNIT;
        return MD_TAB_STOP + line;
      }
      const remove = Math.min(MD_INDENT_UNIT, mdLeadingSpaces(line));
      if (idx === 0) { firstDelta = -remove; }
      totalDelta -= remove;
      return line.slice(remove);
    });
    return {
      from: blockStart,
      to: blockEnd,
      insert: nextLines.join('\n'),
      nextStart: Math.max(blockStart, selStart + firstDelta),
      nextEnd: Math.max(blockStart, selEnd + totalDelta),
    };
  }
  // 单光标（或单行选区）
  const start = mdLineStart(text, selStart);
  if (outdent) {
    const line = text.slice(start, mdLineEnd(text, selStart));
    const remove = Math.min(MD_INDENT_UNIT, mdLeadingSpaces(line));
    if (remove === 0) { return null; }
    return {
      from: start,
      to: start + remove,
      insert: '',
      nextStart: start + Math.max(0, (selStart - start) - remove),
      nextEnd: start + Math.max(0, (selEnd - start) - remove),
    };
  }
  // 围栏代码块内：在当前光标处插 2 空格
  if (mdOpenFence(text.slice(0, start)) !== null) {
    return {
      from: selStart,
      to: selEnd,
      insert: MD_TAB_STOP,
      nextStart: selStart + MD_INDENT_UNIT,
      nextEnd: selStart + MD_INDENT_UNIT,
    };
  }
  // 普通行：在逻辑行首插 2 空格（光标同步 +2，对齐 navigation.rs:214）
  return {
    from: start,
    to: start,
    insert: MD_TAB_STOP,
    nextStart: selStart + MD_INDENT_UNIT,
    nextEnd: selEnd + MD_INDENT_UNIT,
  };
}
```

其余 4 项规则同样逐行对齐 Rust 源码：
- **`computeEnterEdit(text, cursor)`**：对齐 `src/app/prompt/list.rs::list_continuation`：
  - 若在未闭合代码围栏内 → 返回 `null`（交给默认 `\n`）；
  - 解析当前行 `parseMdListItem(line)`；光标在 `markerEnd` 之前 → 返回 `null`；
  - 若 `line.slice(item.markerEnd).trim() === ''`（空列表项）：
    - `item.indent === 0` → 替换整行 `start..end` 为 `''`（退出列表）；
    - `item.indent > 0` → `outerMdListPrefix(text, start, item.indent)` 向上找最近 `prev.indent < item.indent` 的父列表项并降级为其续写前缀（找不到则清空）；
  - 非空列表项 → 在 `cursor` 处插入 `'\n' + ' '.repeat(item.indent) + continuation(item)`（无序保原符号、有序 `number + 1`、任务统一续写 `marker + ' [ ] '`）。
- **`computeNewlineBelowEdit(text, cursor)`**（`Shift+Enter` / `Ctrl+Enter` / `Cmd+Enter`）：对齐 `src/app/prompt.rs::newline_below`：跳至当前逻辑行尾 `end`，插入 `'\n' + ' '.repeat(leadingSpaces)`，不续写列表标记。
- **`computeBackspaceListEdit(text, cursor)`**：对齐 `src/app/prompt/list.rs::delete_list_markup`：
  - 非围栏、无选区、当前行为列表项；
  - 若 `offset > item.sepEnd` 且 `line.slice(item.sepEnd, offset)` 全为空格 → 删多余空格回退至 `sepEnd`；
  - 若 `offset === item.sepEnd` → 按 `mdListContext(text, start, item)` 三态分支：
    - `'sibling'` → 替换 `indent..sepEnd` 为等宽空格（保持正文列对齐）；
    - `'nested'` → 删除 `indent..sepEnd`（保留缩进）；
    - `'topLevel'` → 删除 `0..sepEnd`（连同缩进清空）。
- **`computePasteEdit(text, selStart, selEnd, rawClip)`**：对齐 `src/app/prompt/wrap.rs::paste_continuation_indent` & `indent_pasted_lines`：
  - 先净化粘贴文本：`\r\n` / `\r` → `\n`，`\t` → `"  "`；
  - 若含 `\n` 且插入点不在代码围栏内，取当前逻辑行基缩进 `baseIndent = listItem ? Math.min(item.markerEnd, col) : Math.min(leadingSpaces, col)`，为第 2 行起的非空行前置 `' '.repeat(baseIndent)`。

> **重要兼容性保证**：`applyTextEdit()` 更改内容后必须派发标准 `new Event('input', { bubbles: true })`，确保 `assets/settings.js:240` 的全局 `document.addEventListener('input', refreshActionBars)`、`settings_ai_web.js` 的实时字符计数与校验、`settings_commands.js` / `settings_docs.js` 的脏点状态 100% 自动同步！

---

## 5. 模块二详细设计：TUI 快捷输入面板改名

### 5.1 常量替换清单

严格遵循 `docs/standards/code-writing-standards.md`（全部文案集中在 `src/ui/text`，英文单宽，零硬编码）：

| 文件 | 常量名 | 旧值 | 新值 | 影响范围 |
| --- | --- | --- | --- | --- |
| `src/ui/text/workspace.rs:613` | `BLOCK_PANEL_TITLE` | `"Commands"` | **`"Markdown"`** | Prompt / Docs Markdown 块命令面板（与 `LX_BLOCK_PANEL_TITLE` & Web 快捷菜单三端统一） |
| `src/ui/text/workspace.rs:614` | `MENTION_PANEL_TITLE` | `"@Command"` | **`"Mention"`** | Prompt / Docs / lx `@` 提及面板（含取根器与无 Tab 标题回退） |
| `src/ui/text/workspace.rs:628` | `SLASH_PANEL_TITLE` | `"/Command"` | **`"Insert"`** | Prompt / Docs `/` 模板与快捷插入面板 |
| `src/ui/text/workspace.rs`（新增） | `TODO_TYPE_PANEL_TITLE` | *（原借用 `SLASH_PANEL_TITLE`）* | **`"Types"`** | Todo 行内编辑 `/` 类型选择面板（`src/ui/right_panel/todo/type_panel.rs:167`） |
| `src/ui/text.rs:371` | `LX_SLASH_PANEL_TITLE` | `"/Command"` | **`"Actions"`** | `lx` 输入框 `/` 动作面板（`/model`、`/resume`、`/compact`、`/exit` 等） |

### 5.2 关联调用点与测试更新

1. `src/ui/text.rs`：从 `workspace` 重导出 `TODO_TYPE_PANEL_TITLE`。
2. `src/ui/right_panel/todo/type_panel.rs:167`：`title: Some(text::TODO_TYPE_PANEL_TITLE)`。
3. `src/ui/text/tests.rs`：在全英文单宽校验数组中加入 `BLOCK_PANEL_TITLE`、`TODO_TYPE_PANEL_TITLE`、`LX_SLASH_PANEL_TITLE`。
4. `src/ui/right_panel/todo/tests/type_panel.rs:166, 467`：断言常量由 `text::SLASH_PANEL_TITLE` 改为 `text::TODO_TYPE_PANEL_TITLE`。
5. 全仓库 `grep` 检查是否有任何单测硬编码旧字面量 `"Commands"` / `"/Command"` / `"@Command"`，确保全部同步更新并验证零遗漏。

---

## 6. 模块三详细设计：应用完全退出后的终端品牌与统计卡片

### 6.1 数据模型与生命周期（`src/app/state/run_stats.rs`）

为严格守住 `src/app/state.rs` ≤ 1000 行红线（当前 957 行），所有运行统计数据结构独立放在 `src/app/state/run_stats.rs`：

```rust
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// 当前进程运行周期内的操作与会话统计（纯内存，不落库）。
#[derive(Debug, Clone)]
pub struct RunStats {
    /// 进程启动单调时钟（计算精确运行时长）。
    pub started_at: Instant,
    /// 进程启动 Unix 毫秒时间戳（供退出前查询 SQLite 时间窗口用）。
    pub started_at_ms: i64,
    // ===== lx-tui 工作区操作新增统计 =====
    pub prompts_created: usize,
    pub prompt_pages_created: usize,
    pub prompt_folders_created: usize,
    pub docs_created: usize,
    pub doc_folders_created: usize,
    pub todos_created: usize,
    pub todos_completed: usize,
    pub tabs_created: usize,
    pub panes_split: usize,
    // ===== 独立 lx 会话追踪（用于防多开串数据与 Resume 提示）=====
    pub touched_sessions: BTreeSet<String>,
    pub last_session_id: Option<String>,
}

/// 退出前从 SQLite 汇总的 lx 使用量快照。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunUsageSnapshot {
    pub sessions: usize,
    pub turns: usize,
    pub tool_calls: usize,
    pub requests: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_cost_usd: Option<f64>,
    /// 按成本降序（无成本按请求数降序）的 Top 模型列表（最多取前 2 个用于展示）。
    pub top_models: Vec<RunModelUsage>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunModelUsage {
    pub model: String,
    pub requests: usize,
    pub total_cost_usd: Option<f64>,
}

/// 传递给 `ui::exit_summary::format_exit_summary` 的只读展示快照。
#[derive(Debug, Clone)]
pub struct ExitSummaryData {
    pub standalone: bool,
    pub version: &'static str,
    pub duration: Duration,
    pub activity: RunActivitySummary,
    pub usage: RunUsageSnapshot,
    /// 独立 lx 模式下的最近活跃会话 ID（用于生成 `Resume · lx chat --session <id>`）。
    pub resume_session_id: Option<String>,
    /// 折叠自 `ExitCleanupReport` 的紧凑释放项（如 `["2 PTY", "web", "db flushed"]`）。
    pub released_items: Vec<String>,
}
```

#### `RunStats` 精确采集点（仅在成功路径递增）

| 指标 | 采集点 | 说明 |
| --- | --- | --- |
| `prompts_created` | `src/db/service.rs`: `Effect::CreatePrompt` / `Effect::SaveDraft` 写库成功 | 涵盖树新建与临时草稿转正 |
| `prompt_pages_created` | `src/db/service.rs`: `Effect::CreatePage` 写库成功（`SaveDraft` 多页时额外计 `pages.len().saturating_sub(1)`） | 避免与新建 Prompt 的默认首面重复计数 |
| `prompt_folders_created` | `src/db/service.rs`: `Effect::CreateFolder` 写库成功 | 精确计数 |
| `docs_created` | `src/db/service/docs.rs`: `DocsEffect::CreateDoc` 写库成功 | 精确计数 |
| `doc_folders_created` | `src/db/service/docs.rs`: `DocsEffect::CreateFolder` 写库成功 | 精确计数 |
| `todos_created` | `src/app/update/todo.rs` 提交新建 Todo 处（仅新建分支，不含编辑） | 精确计数 |
| `todos_completed` | `src/app/update/todo/group.rs` & `todo.rs` 状态由非 `Done` 变为 `Done` 时 | 避免重复切状态虚增，只在 `prev != Done && next == Done` 递增 |
| `tabs_created` | `src/app/update/workspace.rs::create_tab` & `create_terminal_in_workspace` | 统计用户主动创建的新标签 |
| `panes_split` | `src/app/update/menu/mod.rs::split_pane` | 统计分屏新增的窗格 |
| `touched_sessions` / `last_session_id` | `src/db/service/chat.rs`: `BeginChatTurn` / `LoadChatSession` / `ForkChatSession` 成功落库或加载，以及 `run_standalone_lx` 启动指定 `--session` 时 | 独立 `lx` 模式白名单精准过滤 + 生成 `Resume` 提示 |

### 6.2 SQLite 退出只读聚合查询（`src/db/usage/exit_stats.rs`）

在 `src/event/cleanup.rs::shutdown_for_exit` 中，严格位于 `persistence.shutdown(state)`（确保草稿与终态全部刷入 DB）**之后**、`Persistence` 析构关闭连接**之前**，调用 `Database::run_exit_usage_snapshot(started_at_ms, session_filter)`：

- **过滤规则**：
  - `lx-tui` 模式：`session_filter = None`，所有表按 `created_at_ms >= ?1`（`agent_tool_call` 按 `started_at_ms >= ?1`）过滤，自然覆盖在终端窗格中运行的所有子进程 `lx` 与右侧 `Web` 标签产生的用量。
  - 独立 `lx` 模式：`session_filter = Some(&sessions)`：
    - 若 `sessions.is_empty()`（用户打开独立 `lx` 后未发任何消息也未恢复会话就直接退出），直接返回 `Ok(RunUsageSnapshot::default())`，零 SQL 开销且绝不串入别的并行 `lx` 实例数据！
    - 若非空，构建参数化 `session_id IN (?2, ?3, ...)`（与 `created_at_ms >= ?1` 叠加，同时在 `usage_log` / `agent_message` / `agent_tool_call` 中通过 `session_id IN (...) OR session_id IN (SELECT child_session_id FROM agent_subagent WHERE parent_session_id IN (...))` 自动把本会话派生的子 Agent 用量也计入！）。
- **四条轻量聚合 SQL（毫秒级，已有索引覆盖）**：
  1. `usage_log`：汇总 `COUNT(*)`、`SUM(input_tokens)`、`SUM(output_tokens)`、`SUM(cache_read_tokens)`、`SUM(cache_write_tokens)`、`COUNT(total_cost_usd)`、`SUM(total_cost_usd)`。
  2. `usage_log GROUP BY model`：取 Top 2 模型（按 `SUM(total_cost_usd) IS NULL ASC, SUM(total_cost_usd) DESC, COUNT(*) DESC, model ASC`）。
  3. `agent_message`：统计本次窗口内 `role = 'user'` 的消息数作为 `turns`，以及 `COUNT(DISTINCT session_id)` 作为活跃 `sessions` 数。
  4. `agent_tool_call`：统计本次窗口内工具调用总数 `COUNT(*)`。
- **容错**：DB 不可用或查询失败时仅 `tracing::warn!` 并回退 `RunUsageSnapshot::default()`，绝不阻塞或干扰退出流程。

### 6.3 终端退出卡片渲染与 4 档响应式排版（`src/ui/exit_summary.rs`）

#### 6.3.1 零复制复用品牌 Logo（ANSI 256 半块字符编码）
直接引用 `crate::ui::main_content::lx::brand::{ICON_LX, LOGO_WIDTH, LOGO_ROWS}` 与 `crate::ui::style::{logo_pixel, lx_entry_label_style}`：
- 按每 2 像素行 `(top_row, bot_row)` 合并为 1 终端行（与 `brand::pixel_glyph` 同构）：
  - `(Some(t), Some(b))` 且 `t == b` → `\x1b[38;5;{t}m█`（不设背景色）
  - `(Some(t), Some(b))` → `\x1b[38;5;{t};48;5;{b}m▀`（仅在半块像素本身使用上下双色，随后立刻 `\x1b[0m`，绝不给透明空白格铺底色！）
  - `(Some(t), None)` → `\x1b[38;5;{t}m▀`
  - `(None, Some(b))` → `\x1b[38;5;{b}m▄`
  - `(None, None)` → `' '`（保持终端原生透明底）
- `color == false`（非 TTY 或 `NO_COLOR`）时：双像素画 `█`、上半 `▀`、下半 `▄`、透明 `' '`，零 ANSI 转义符。
- 严格校验：每一行像素 Logo 的可见显示列宽恒为 `LOGO_WIDTH`（20 列）。

#### 6.3.2 4 档终端列宽自适应排版规范

退出瞬间通过 `crossterm::terminal::size().map(|(w, _)| w).unwrap_or(80)` 获取终端列宽 `W`（并接受单元测试显式传入任意 `cols: u16`）：

| 档位 | 条件 | 布局结构 | 严格宽度不变量 |
| --- | --- | --- | --- |
| **Tier 1（标准双栏卡片）** | `W >= 72` | 外框 `╭─...─╮` / `╰─...─╯`，总宽 `card_w = W.min(74)`。左栏固定 22 列（`1 pad + 20 Logo + 1 pad`），垂直居中 `ICON_LX`（7 行）；中间暗灰竖线 `│`；右栏宽 `right_w = card_w - 25`（47..49 列），内嵌 1 列左右内边距，内容宽 `right_w - 2`。 | 每行可见宽 **恒等于** `card_w <= W` |
| **Tier 2（中窄屏上下堆叠）** | `44 <= W < 72` | 外框总宽 `card_w = W`。上区：7 行 `ICON_LX` 水平居中于 `card_w - 2`；中隔：`├────────┤`；下区：指标区每行按 `card_w - 4` 自动折行/截断并右补空格至 `card_w - 2`。 | 每行可见宽 **恒等于** `W` |
| **Tier 3（小窄屏无 Logo 紧凑框）** | `26 <= W < 44` | 隐藏 20×7 像素标以防拥挤。外框总宽 `card_w = W`，首行直接渐变标题 `lx-tui v0.1.0` + 紧跟时长，随后暗灰横线与压缩指标行（按 `card_w - 4` 严格截断）。 | 每行可见宽 **恒等于** `W` |
| **Tier 4（极窄分屏纯文字降级）** | `W < 26` | 去掉全部外框与像素标，输出 2~4 行无边框极简摘要，每行 `truncate_to_width(line, W)`。 | 每行可见宽 `<= W` |

#### 6.3.3 右栏 / 指标内容编排规则（全英文，对齐 `AGENTS.md`）

1. **标题行**：
   - 左端：粉→蓝渐变加粗 `lx-tui`（或独立模式 `lx`） + 暗灰 `v0.1.0`（取 `env!("CARGO_PKG_VERSION")`）
   - 右端右对齐：暗灰时长（如 `42m 18s` / `1h 05m` / `18s` / `<1s`）
2. **暗灰细分割线**：`─` 重复填满内容宽。
3. **`Activity` 分区（仅 `lx-tui` 模式展示）**：
   - 左侧固定 9 列暗灰标签 `Activity`，右侧自动组装非零项并按内容宽智能折行（续行左对齐至第 10 列）：
     - `+N prompt(s)` / `+N page(s)` / `+N folder(s)`
     - `+N doc(s)` / `+N doc folder(s)`
     - `+N todo(s)` / `N done`
     - `+N tab(s)` / `+N pane(s)`
   - 若全部为 0，单行暗灰 `No workspace changes`。
4. **`lx usage` 分区（双模式均展示）**：
   - 若 `sessions == 0 && turns == 0 && requests == 0 && tool_calls == 0`：单行暗灰 `No lx activity this session`。
   - 否则按需展示 2~3 紧凑行（左侧固定 9 列标签 `lx usage`，续行缩进 10 列对齐）：
     - 行 1（互动量）：`1 session · 6 turns · 14 tool calls`（某项为 0 自动省去；仅有后台请求无 turn 时显示 `N requests`）
     - 行 2（Token 与费用）：`120.4k tok (82k in · 14k out · 24k cache)` + 若有 `total_cost_usd` 则追加 ` · $0.184`（若单行放不下则将费用与模型落至行 3）
     - 行 3（模型，非空时显示）：`Models: claude-sonnet-4, gpt-5.2`（超宽按 `truncate_to_width` 优雅截断）
5. **底部分割线与脚注**：
   - 若为独立 `lx` 模式且 `resume_session_id` 存在：
     - `Resume    lx chat --session <id>`（青色高亮命令，方便用户直接复制继续上次对话）
   - 若 `released_items` 非空：
     - 暗灰单行 `Released  2 PTY · web · db flushed`（超宽自动截断加 `…`）

#### 6.3.4 终端恢复与打印时序安全守卫（红线核查）

严格遵守 `AGENTS.md` 终端退出恢复顺序不变量：
```text
event::run / run_standalone_with_session 退出主循环
  → cleanup::shutdown_for_exit(...)
      1. 取消流 / 回收 ACP / 关闭 PTY / 停止后台进程 / 执行 Hooks / 关闭 MCP / 停 Web & OpenClaw
      2. persistence.shutdown(state)          // 提交全部草稿与布局
      3. persistence.with_db(run_exit_usage_snapshot) // 汇总本次 lx 用量
      4. state.exit_cleanup_summary = Some(ui::exit_summary::format_exit_summary(...))
  → 返回 main.rs
  → tui.restore()?                            // 严格按：关鼠标 → raw 下 drain → 关增强/恢复光标 → 离备用屏 → disable_raw_mode
  → if let Some(summary) = state.exit_cleanup_summary.as_deref() { println!("{summary}"); }
```
- `src/tui/mod.rs` 的恢复顺序**零改动**，`tui::tests` 顺序回归测试继续 100% 守护；
- `println!("{summary}")` 仅在完全退出备用屏且回到 cooked mode 后执行一次，绝不绕过 ratatui 写 stdout；
- `startup_trust` 拒绝与主线程 panic 路径均不触发 `shutdown_for_exit`，不输出卡片。

---

## 7. 边界条件与风险防控

1. **Web 叠层编辑器光标偏移风险**：
   - *风险*：滚动条出现前后 `<textarea>` 内部宽度变化 8px，或 Glass 主题切换为无衬线 SF Pro 字体导致高亮底层与顶层字宽不齐。
   - *防控*：`.md-editor-input` 与 `.md-editor-backdrop` 强制共用等宽字体栈（`Theme` 切换为 Glass 时也不覆盖 `.md-editor` 字体）；JS `syncBackdropWidth()` 将 `backdrop.style.width` 锁定为 `textarea.clientWidth + 'px'`，并通过 `ResizeObserver` + `input` + `showTab` 触发重算。
2. **Web 中文输入法（IME）与快捷菜单冲突**：
   - *风险*：中文拼音组合期间按 `Enter` / `Backspace` 误触发列表续写或快捷菜单采纳。
   - *防控*：监听 `compositionstart` / `compositionend` 并检查 `e.isComposing || e.keyCode === 229`，组合态下所有自定义 `keydown` / `input` 快捷逻辑一律放行。
3. **Web 零 `innerHTML` 与现有测试断言守卫**：
   - *风险*：`tests/web_assets/` 对全部脚本做静态 `!contains(".innerHTML")`、`node --check` 与 `SCRIPTS` 顺序校验；`src/settings/service/tests/page.rs` 对 `web.html` 做精确字符串断言。
   - *防控*：所有高亮行与快捷菜单节点全部用 `document.createElement` + `textContent` 构建；`assets/web.html` 不改写已有 `<textarea>` 标签文本，仅在底部按序追加 2 个 `<script>`；同步更新 `page::asset` 与 `tests/web_assets/main.rs::SCRIPTS`。
4. **独立 `lx` 模式多开并发不串统计**：
   - *风险*：同时开两个终端各自运行 `lx`，仅按时间戳查 `usage_log` 会混入另一个窗口的 Token。
   - *防控*：独立 `lx` 模式在 `RunStats.touched_sessions` 精确登记本进程新建/加载/分叉/启动参数绑定的 `session_id`，退出查 DB 时叠加 `session_id IN (...)`（含对应 `agent_subagent` 子会话）白名单过滤；未触达任何会话时直接返回零快照。
5. **终端 ANSI 转义码宽度的错误计算**：
   - *风险*：把 `\x1b[38;5;218m` 算进字符串显示宽度会导致卡片右侧 `│` 严重错位。
   - *防控*：`ui::exit_summary` 全部基于结构化 `StyledSpan { text, style }` 布局计算宽度（仅对纯 `text` 调用 `unicode_width::UnicodeWidthStr::width`），先完成精确列宽截断/折行/补齐，最后一步才统一序列化为 ANSI 字符串；并在单元测试中剥离 ANSI CSI 序列断言每一行可见宽度严格满足 `visible_width == card_w && visible_width <= term_cols`（覆盖 `W = 20, 25, 26, 36, 43, 44, 60, 71, 72, 74, 80, 120`）。

---

## 8. 验证方案

实施完成后按受影响范围执行以下精准验证，最后提交前补跑全量质量门禁：

1. **Web 资源与编辑器逻辑验证**：
   - `cargo test --test web_assets`（含新增 `md_editor.rs`：Node.js 语法检查 + 拼接检查 + VM 单测验证词法/`&&&` 模板块/`block_trigger`/缩进/列表续写/三态 `Backspace`/多行粘贴缩进 + DOM/CSS/i18n/无 `innerHTML` 契约）
   - `cargo test --lib settings::service::tests::page`（校验静态资源路由 `/settings_md_lex.js`、`/settings_md_editor.js` 与页面响应）
2. **TUI 快捷面板改名验证**：
   - `cargo test --lib ui::text::tests`
   - `cargo test --lib ui::right_panel::prompt`
   - `cargo test --lib ui::right_panel::todo`
   - `cargo test --lib ui::main_content::lx::tests`
3. **退出统计查询与卡片排版验证**：
   - `cargo test --lib db::usage::exit_stats`（单测覆盖时间窗口过滤、独立模式会话白名单+子 Agent 归集、空会话零开销、无成本模型排序）
   - `cargo test --lib ui::exit_summary`（覆盖 4 档列宽 `20..120` 严格可见宽对齐、ANSI/无色模式、`lx-tui` 与独立 `lx` 两种模式、全零态、超长模型名与长路径截断）
   - `cargo test --lib event::tests::cleanup`（覆盖 `shutdown_for_exit` 端到端产出新卡片与 `format_compact_footer`）
   - `cargo test --lib tui::tests`（守卫终端恢复顺序回归）
4. **全量质量门禁**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`
5. **人工交互确认（由用户执行 `cargo run`）**：
   - 浏览器打开 `[WEB]` → Settings 中分别检查 Prompt / Docs / Skills / Subagents / AI Web / Hooks LLM 8 个输入框的高亮、Default/Glass 主题切换、EN/中文切换、Markdown 快捷菜单与缩进手感；
   - TUI 检查 Prompt / Docs / Todo / lx 各快捷面板新标题；
   - 在宽屏与窄屏终端下分别退出 `lx-tui` 与 `lx` 确认退出卡片视觉与统计准确性。

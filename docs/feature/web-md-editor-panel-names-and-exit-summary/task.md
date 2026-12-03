# 任务清单：Web 长文本 Markdown 编辑器、TUI 快捷面板改名与退出终端统计卡片

> 关联设计：`docs/feature/web-md-editor-panel-names-and-exit-summary/design.md`
> 状态：**全部任务已完成、Review 缺陷已全部修复并合入 `dev`**

---

## Phase 1：TUI 快捷输入面板去 `Command` 化改名（模块二）

- [x] **T1.1 更新面板标题常量定义**
  - `src/ui/text/workspace.rs`：
    - `BLOCK_PANEL_TITLE`：`"Commands"` → `"Markdown"`
    - `MENTION_PANEL_TITLE`：`"@Command"` → `"Mention"`
    - `SLASH_PANEL_TITLE`： `"/Command"` → `"Insert"`
    - 新增 `pub const TODO_TYPE_PANEL_TITLE: &str = "Types";`
  - `src/ui/text.rs`：
    - `LX_SLASH_PANEL_TITLE`：`"/Command"` → `"Actions"`
    - 重导出 `TODO_TYPE_PANEL_TITLE`
  - `src/ui/right_panel/todo/type_panel.rs`：
    - 将 `title: Some(text::SLASH_PANEL_TITLE)` 切换为 `title: Some(text::TODO_TYPE_PANEL_TITLE)`
- [x] **T1.2 更新关联注释与单元测试**
  - `src/ui/text/tests.rs`：补充 `BLOCK_PANEL_TITLE`、`TODO_TYPE_PANEL_TITLE`、`LX_SLASH_PANEL_TITLE` 到全英文单宽文案断言表
  - `src/ui/right_panel/todo/tests/type_panel.rs`：将 `text::SLASH_PANEL_TITLE` 断言切换为 `text::TODO_TYPE_PANEL_TITLE`
  - 全仓排查并更新任何硬编码旧标题字面量（`"Commands"` / `"/Command"` / `"@Command"`）的注释与单测
  - 验证：`cargo test --lib ui::text::tests`、`cargo test --lib ui::right_panel::prompt`、`cargo test --lib ui::right_panel::todo`、`cargo test --lib ui::main_content::lx::tests`

---

## Phase 2：Web 设置页长文本 Markdown 编辑器（模块一）

- [x] **T2.1 编写纯函数词法与缩进引擎 `assets/settings_md_lex.js`**
  - 实现围栏检测 `mdFenceDelimiter` / `mdOpenFence`
  - 实现 `&&&` / `+++` 模板块扫描 `mdScanBlocks(lines)`（含单页单 `&&&` 规则、`--start`/`--end`、空行分隔判定）
  - 实现全文词法扫描 `mdScanMarkdown(text, templates)`，覆盖全部语义类：
    - 围栏与代码块、模板/补充起止行、`{title:}`、`{wt:}`、8 个预设字段（`- Reference:`..`- Notes:`，支持 `:` 与 `：`）
    - 标题 `#`..`######`、水平线、引用 `>`、无序/有序/任务列表
    - 行内语法：`` `code` ``、`@ref/…`、`@[refer-*](...)`、`@path`、`**bold**`（禁 `__`）、`~~strike~~`、`*em*`（禁 `_`）、`[text](url)`、裸 URL
  - 实现快捷输入菜单纯判定：`mdMatchBlockTrigger(text, cursor)`、`MD_BLOCK_COMMANDS`（100% 对齐 `src/app/markdown.rs`）
  - 实现缩进与列表编辑纯函数：`mdComputeTabEdit`（单光标 + 围栏内 + 多行框选批量）、`mdComputeEnterEdit`（列表续写 + 空项退出/降级）、`mdComputeNewlineBelowEdit`、`mdComputeBackspaceListEdit`（三态删除）、`mdComputePasteEdit`（净化 + 多行续行基缩进）
  - 严禁出现 `innerHTML` 及顶层变量名冲突，行数控制在 350 行内
- [x] **T2.2 编写 DOM 叠层渲染与快捷浮层菜单 `assets/settings_md_editor.js`**
  - 实现 `enhanceMarkdownEditor(textarea, { templates, sizeClass })`：
    - 原地包裹 `.md-editor` + `.md-editor-backdrop` + `.md-editor-content`，纯 DOM `createElement`/`textContent` 构建高亮行，零 `innerHTML`
    - 包装实例 `value` 属性描述符，确保 6 个 `settings_*.js` 直接写入 `.value` 时零改动自动同步高亮
    - 监听 `scroll`、`input`、`compositionstart`/`compositionend`、`ResizeObserver`，按 `textarea.clientWidth` 锁定底层宽度避免滚动条偏移
  - 实现键盘事件接入：
    - 组合输入态（`isComposing`）一律透传不干预
    - 快捷菜单打开时：`ArrowDown`/`ArrowUp`/`Enter`/`Tab`/`Escape` 路由；关闭后设置 `suppressed` 直到下次文本变更
    - 快捷菜单关闭时：`Tab`/`Shift+Tab`、`Enter`、`Shift/Ctrl/Cmd+Enter`、`Backspace`、`paste` 分别调用 `settings_md_lex.js` 纯计算函数并经 `applyMdTextEdit` 写入（保原生撤销栈 + 派发 `input` 事件驱动 `refreshActionBars`）
  - 实现全局单例 `.md-quick-menu`（挂 `document.body`，`position: fixed`）：
    - 光标坐标测量与上下自动翻转避让、横向视口夹紧
    - 标题 `t('Markdown')` + 候选行（名称 + 右侧等宽预览）+ 底部提示 `t('↑↓ select · ↵ insert · esc close')`
    - 鼠标悬停高亮、`mousedown` 防失焦点击采纳、`blur`/滚动/切 Tab 自动关闭
  - 导出 `initMarkdownEditors()`（挂载 A 类全部 8 个目标 ID：`#cmd-body` `templates: true`，其余 7 个 `templates: false`）、`syncVisibleMarkdownEditors()`、`refreshMarkdownMenuI18n()`
  - 行数控制在 500 行内
- [x] **T2.3 样式、多语言与资源注册**
  - `assets/settings.css`：新增 `:root` Markdown 语义配色变量、`.md-editor` 叠层等宽排版规则、`&&&`/`+++` 左竖条 `▎` 与块顶细线样式、`.md-quick-menu` Default 主题样式、8 个目标框高度/resize 变体类
  - `assets/theme.css`：在 `html[data-theme="glass"]` 下补充 `.md-editor` 玻璃边框/圆角/聚焦态与 `.md-quick-menu` 液态玻璃浮层样式（强制保留编辑器等宽字体不漂移）
  - `assets/i18n_dict.js`：补充快捷菜单英文键的简体中文翻译
  - `assets/web.html`：在 `settings.js` 之前按序引入 `<script src="/settings_md_lex.js">` 与 `<script src="/settings_md_editor.js">`（保持原 `<textarea>` DOM 不变）
  - `assets/settings.js`：在 `initSettingsView()` 调用 `initMarkdownEditors()`，在 `showTab()` 调用 `syncVisibleMarkdownEditors()`，在 `refreshSettingsI18n()` 调用 `refreshMarkdownMenuI18n()`
  - `src/settings/service/page.rs`：`asset()` 注册 `/settings_md_lex.js` 与 `/settings_md_editor.js`
  - `docs/standards/html-assets.md`：更新脚本目录与加载顺序清单
- [x] **T2.4 补齐 Web 编辑器自动化测试**
  - `tests/web_assets/main.rs`：更新 `SCRIPTS` 数组并引入 `mod md_editor;`
  - `tests/web_assets/md_editor.rs`（新增）：
    - Node.js VM 单元测试：验证词法高亮（标题/代码围栏/列表/任务/粗斜体不误染 `_` 与 `__`/`@ref`/`&&&` 模板块与 8 预设字段）、`mdMatchBlockTrigger`（6 类触发、代码围栏内抑制、连续列表抑制）、`mdComputeTabEdit`（单光标/代码围栏内/多行框选/反缩进）、`mdComputeEnterEdit`（无序/有序递增/任务重置/空项退出与降级）、`mdComputeNewlineBelowEdit`、`mdComputeBackspaceListEdit`（Sibling/Nested/TopLevel 三态）、`mdComputePasteEdit`（多行基缩进与 `\t` 净化）
    - 静态契约断言：确认 8 个目标 ID 全部挂接且 B 类 9 个配置框未被挂接、零 `innerHTML`、Glass 样式均带 `html[data-theme="glass"]` 前缀、i18n 词典键齐全
  - `src/settings/service/tests/page.rs`：补充 `/settings_md_lex.js` 与 `/settings_md_editor.js` 路由 200 & `Content-Type` 断言
  - 验证：`cargo test --test web_assets`、`cargo test --lib settings::service::tests::page`

---

## Phase 3：运行操作统计、SQLite 退出查询与终端卡片渲染（模块三）

- [x] **T3.1 新建进程运行统计状态 `src/app/state/run_stats.rs` 并接入采集点**
  - 新增 `src/app/state/run_stats.rs`：`RunStats`、`RunActivitySummary`、`RunUsageSnapshot`、`RunModelUsage`、`ExitSummaryData` 及辅助方法（`record_touched_session`、`to_activity_summary`、`elapsed`）
  - `src/app/state.rs`：在 `AppState` 新增 `pub run_stats: RunStats` 字段（控制总行数 ≤ 970）
  - 接入精准内存采集点：
    - `src/db/service.rs`：`CreateFolder`、`CreatePrompt`、`SaveDraft`、`CreatePage` 写库成功递增
    - `src/db/service/docs.rs`：`CreateFolder`、`CreateDoc` 写库成功递增
    - `src/app/update/todo.rs` & `src/app/update/todo/group.rs`：新建 Todo 递增 `todos_created`，状态首次变为 `Done` 递增 `todos_completed`
    - `src/app/update/workspace.rs` & `src/app/update/menu/mod.rs`：新建 Tab 递增 `tabs_created`，分屏 Pane 递增 `panes_split`
    - `src/db/service/chat.rs` & `src/event/standalone.rs`：`BeginChatTurn` / `LoadChatSession` / `ForkChatSession` 及独立模式初始 `--session` 登记 `touched_sessions` 与 `last_session_id`
- [x] **T3.2 新增 SQLite 退出只读聚合查询 `src/db/usage/exit_stats.rs`**
  - 在 `src/db/usage/mod.rs` 引入 `mod exit_stats;`
  - 实现 `Database::run_exit_usage_snapshot(&self, started_at_ms: i64, session_filter: Option<&[String]>) -> Result<RunUsageSnapshot>`：
    - 独立 `lx` 模式空会话过滤短路返回默认零快照
    - 参数化会话白名单并自动归集 `agent_subagent` 派生子会话
    - 聚合 `usage_log`（请求数、4 维 Token、成本、Top 2 模型）、`agent_message`（活跃会话数与用户轮次 `turns`）、`agent_tool_call`（工具调用总数）
  - 新增 `src/db/usage/exit_stats/tests.rs`：覆盖时间窗截断、多实例独立模式白名单隔离、子 Agent 费用归集、空会话零结果、无定价模型排序
- [x] **T3.3 实现 4 档响应式终端退出卡片渲染器 `src/ui/exit_summary.rs`**
  - 在 `src/ui/mod.rs` 导出 `pub mod exit_summary;`
  - 复用 `crate::ui::main_content::lx::brand::{ICON_LX, LOGO_WIDTH, LOGO_ROWS}` 与 `crate::ui::style::{logo_pixel, lx_entry_label_style}` 编码 ANSI 256 / 无色半块像素 Logo（零透明格底色）
  - 实现基于 `StyledSpan` 的纯宽度测量、折行、截断与 4 档响应式排版：
    - `W >= 72`：双栏圆角卡片（最大宽 74 列，左 22 列 Logo + `│` + 右指标区）
    - `44 <= W < 72`：上下堆叠圆角卡片（居中 Logo + `├─...─┤` + 指标区）
    - `26 <= W < 44`：无像素标紧凑圆角卡片
    - `W < 26`：无边框极简纯文本行
  - 实现英文指标格式化（时长格式化 `1h 05m` / `42m 18s` / `18s` / `<1s`、紧凑数字 `120.4k`、`Activity` 零项省略、`lx usage` 零态收敛、`Resume` 命令提示、单行暗灰 `Released` 脚注）
  - 新增 `src/ui/exit_summary/tests.rs`：
    - 剥离 ANSI 转义序列验证 `W = 20, 25, 26, 36, 43, 44, 60, 71, 72, 74, 80, 120` 全部宽度下每行严格满足 `visible_width <= W` 且框内各行宽度一致
    - 覆盖 `lx-tui` 模式、独立 `lx` 模式、全零空态、非 TTY / 无色模式、超长模型名与长会话 ID 截断
- [x] **T3.4 接入 `src/event/cleanup.rs` 与端到端测试**
  - `ExitCleanupReport` 新增 `format_compact_footer_items(&self) -> Vec<String>`（保留原有紧凑语义，不再拼装旧版多行列表）
  - `shutdown_for_exit` 在 `persistence.shutdown(state)` 之后：
    - 查询 `persistence.with_db(|db| db.run_exit_usage_snapshot(...))`
    - 读取退出时终端列宽 `crossterm::terminal::size().map(|(w, _)| w).unwrap_or(80)` 与色板能力 `std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()`
    - 组装 `ExitSummaryData` 并调用 `ui::exit_summary::format_exit_summary` 写入 `state.exit_cleanup_summary`
  - 更新 `src/event/tests/cleanup.rs` 中退出摘要相关测试，补充端到端 DB + `RunStats` + `shutdown_for_exit` 断言
  - 验证：`cargo test --lib db::usage::exit_stats`、`cargo test --lib ui::exit_summary`、`cargo test --lib event::tests::cleanup`、`cargo test --lib tui::tests`

---

## Phase 4：全量验证与规范收口

- [x] **T4.1 运行完整代码质量门禁**
  - `cargo fmt`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
- [x] **T4.2 文件行数与规范自检**
  - 确认所有修改/新增生产代码单文件 ≤ 1000 行，测试文件 ≤ 1500 行
  - 确认生产代码零 `unwrap()` / `expect()`，TUI 文案全英文，Web 零 `innerHTML` / 零外链
  - 确认 `src/tui/mod.rs` 终端恢复顺序未受任何破坏
- [x] **T4.3 交付汇总与人工验收指引**
  - 汇总变更文件、验证结果、潜在风险与用户本地 `cargo run` 验收要点

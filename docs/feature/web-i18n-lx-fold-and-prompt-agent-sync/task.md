# Web 控制台多语言、lx 大折叠优化与 Prompt-Agent 双向联动：任务拆解与执行清单

> 状态：**已合并至 `dev`（全部任务及 Review P0–P3 修复已完成并通过校验）**
> 对应设计：`docs/feature/web-i18n-lx-fold-and-prompt-agent-sync/design.md`
> 对应评审：`docs/feature/web-i18n-lx-fold-and-prompt-agent-sync/review.md`
> 执行原则：按模块并行/分批推进，委派 subagent 最大并行不超过 3 个；每完成一个模块立即针对受影响范围运行精准测试，全部完成后跑 `cargo fmt` + `cargo clippy --all-targets -- -D warnings` + 相关测试套件。

---

## 执行阶段总览

4 个需求模块之间代码重叠极小，天然适合按以下阶段推进：

- **Phase 1（并行 3 路：需求 2 + 需求 3/4 + 需求 1 后端与底座）**
  - Track A：需求 2（lx 消息列表大折叠吸收优化 + 左侧箭头 loading 脉冲动效）
  - Track B：需求 3 + 需求 4（Prompt 编辑区右键菜单 + 1:1 绑定 + 左侧 Agents 300ms 防抖同步）
  - Track C：需求 1 Part 1（`Config.web_language`、SSR 注入、`web.html` 顶栏控件与 `data-i18n` 标记、`web.css`/`theme.css`、`assets/i18n.js` 引擎骨架）
- **Phase 2（需求 1 Part 2：全量 4 视图 JS 动态文案翻译与 `assets/i18n_dict.js` 字典补齐）**
  - 按视图分 3 路并行收口：`Home + Web 外壳` / `Settings（11 个脚本）` / `Usage + Todo`
- **Phase 3（集成校验、测试补齐与文档更新）**
  - 更新 `docs/standards/html-assets.md`（若需微调规范同步说明）
  - 跑 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test --test web_assets` 与受影响模块 `cargo test`
  - 逐项核对生产代码 ≤ 1000 行、测试文件 ≤ 1500 行红线

---

## Task 1：需求 2 — lx 消息列表大折叠吸收优化与左侧箭头 Loading 颜色闪烁 [已完成]

### T1.1 升级摘要组扫描与收起区间清理
- **目标文件**：`src/app/state/lx/chat/queries.rs`
- **具体内容**：
  1. 新增 `is_invisible_text_step(step: &AssistantStepView) -> bool`（`PartKind::Text && part.content.trim().is_empty()`）。
  2. 修改 `scan_summary_group_in`：
     - 前导 `Reasoning` 探测时允许跳过中间的 `is_invisible_text_step`；
     - 向右扩张时，遇到未手动展开的 `Reasoning`（或展开态下任意 `Reasoning`）立即更新 `last_absorbed_end = cursor + 1`；遇到 `is_invisible_text_step` 透传 `cursor += 1`；返回 `end: last_absorbed_end`。
  3. 修改 `toggle_summary_group`：展开/收起统一计算完整连续区间 `[start..last_absorbed_end)`，清理区间内除当前 `anchor_call_id` 以外其它可折叠工具残留的 `summary:<other_key>` 槽位，并在收起时连同尾随 `Reasoning` 一并清理 `thinking_toggled`。
- **验收标准**：
  - `[Tool1(done), Thinking(streaming)]` 被扫描为一个完整组（`0..2`）；
  - `[Tool1(done), Text("\n  "), Tool2(running)]` 保持单一组不分裂；
  - `[Tool1(done), Reasoning(manual_expanded)]` 在折叠态下仍不抢夺用户手动展开的思考；
  - 展开后点开尾随思考再点 `« ` 收起，整组合回 1 行，且相邻组被吞并时不残留孤儿 `summary:*` 槽位。

### T1.2 添加大折叠左侧箭头纯颜色闪烁动效与外部 Agent 帧推进
- **目标文件**：
  - `src/ui/main_content/lx/history/tool_summary.rs`（直接复用 `src/ui/text/agent.rs` 既有的 `SUMMARY_COLLAPSED_PREFIX` / `SUMMARY_EXPANDED_PREFIX`，不新增单箭头字形）
  - `src/app/update/chat/loading.rs`
- **具体内容**：
  1. 在 `src/ui/main_content/lx/history/tool_summary.rs` 新增 `summary_prefix(expanded, running, loading_frame, animating)`：
     - 字形恒定保持 `» `（折叠态）/ `« `（展开态），永不切换为单尖括号；
     - `!running || !animating` → 静态压暗 `style::muted()`；
     - `running && animating` → 按 `(loading_frame / STEP_BREATH_TICKS).is_multiple_of(2)` 在亮粗（`style::chat_step_mark_running_body()`）与压暗（`style::muted()`）间颜色闪烁。
  2. 为 `build_segments` 增加 `animated: bool` 参数：`header_cols` 传 `false`，`draw_header` 传 `true`。
  3. 确认 `tool_summary_header_signature` 绝不纳入 `loading_frame`（保持快照缓存 100% 命中）。
  4. 在 `src/app/update/chat/loading.rs::advance_lx_loading` 纳入 `external_agents.running_count() > 0`，确保 `TaskTab::External` 仅外部 ACP Agent 运行时箭头与步骤标记同样推进。
- **验收标准**：
  - 运行中且 `animating == true` 时，每 `STEP_BREATH_TICKS` 帧在亮粗与压暗间闪烁且字形恒定为 `» ` / `« `；
  - 任意帧的显示列宽与点击热区恒定不变；
  - 完成后或 `animating == false`（含 `ask` 弹窗挂起）时稳定停在压暗 `» ` / `« `。

### T1.3 更新与新增需求 2 回归测试
- **目标文件**：
  - `src/app/state/lx/chat/queries/tests.rs`
  - `src/app/update/chat/loading/tests.rs`（新增）
  - `src/ui/main_content/lx/history/tool_summary/tests.rs`
  - `src/ui/main_content/lx/history/tests/tool_summary/{mod,streaming}.rs`（由原 1449 行单体拆分为双子模块）
  - `src/event/tests/lx_tool_summary.rs`
- **验证命令**：
  - `cargo test queries::tests`
  - `cargo test loading::tests`
  - `cargo test tool_summary`
  - `cargo test lx_tool_summary`

---

## Task 2：需求 3 — Prompt 编辑区右键菜单新增「打开绑定 Agent」「取消绑定」与 1:1 绑定 [已完成]

### T2.1 强制 1:1 绑定与反查/跳转/解绑能力
- **目标文件**：`src/app/update/agent_title.rs`
- **具体内容**：
  1. 实现 `find_agent_bound_to_prompt(state, workspace, prompt) -> Option<(usize, PaneId, AgentKind)>`。
  2. 实现 `unbind_other_agents_for_prompt(state, workspace, prompt, except_pane)`，并在 `commit_agent_title` 提交 `Some(prompt_ref)` 绑定时调用，自动清除同工作区内旧 Agent 的标题覆盖与退出保留态并标脏布局。
  3. 实现 `open_bound_agent_for_prompt(state, workspace, owner, page) -> bool`：跨工作区时先 `switch_workspace(state, workspace)`；桌面 `panes_collapsed` 时先展开；调用 `focus_agent_pane(state, pane_id)` 切 Tab 并聚焦窗格。
  4. 实现 `unbind_agent_for_prompt(state, workspace, owner, page) -> bool`：清空绑定 Agent 的侧栏标题覆盖（与 `remove_agent_title` 完全对称），并撤销该页挂起的 `agent_title_sync`。

### T2.2 接入 Prompt 编辑区右键菜单命令与文案
- **目标文件**：
  - `src/app/overlay.rs`（注意 977 行红线，严控 ≤ 990）
  - `src/ui/text/workspace.rs`
  - `src/ui/overlay/menu.rs`
  - `src/app/update/prompt/pages_view.rs`
  - `src/app/update/menu.rs`（注意 974 行红线，仅加薄分派，严控 ≤ 995）
- **具体内容**：
  1. `MenuCommand` 新增 `OpenBoundAgent`、`UnbindBoundAgent`；`requires_confirm` 包含 `UnbindBoundAgent`。
  2. `workspace.rs` 新增 `MENU_PAGE_OPEN_AGENT = "Open agent"`、`MENU_PAGE_UNBIND_AGENT = "Unbind agent"`。
  3. `menu_labels` 映射 `OpenBoundAgent` 与 `UnbindBoundAgent`（确认态复用 `MENU_CONFIRM_UNBIND`）。
  4. `open_prompt_editor_menu` 在 `ForkPage` 之后、`DeletePage` 之前，仅当 `find_agent_bound_to_prompt` 命中时追加这两项。
  5. `activate_menu` 分派两项：`OpenBoundAgent` 不抢回 Prompt 焦点；`UnbindBoundAgent` 执行后 `focus_prompt_when_editor(state)`。

### T2.3 需求 3 单元测试与回归
- **目标文件**：
  - `src/app/overlay/tests.rs`
  - `src/app/update/prompt/pages_view/tests.rs`
  - `src/app/update/agent_title/binding_tests.rs`（独立拆分单测文件，保持 ≤ 1000 行）
- **验证命令**：
  - `cargo test overlay::tests`
  - `cargo test pages_view::tests`
  - `cargo test agent_title`
  - `cargo test update::menu::tests`

---

## Task 3：需求 4 — 左侧 Agents 同步右侧 Prompt 标题（300ms 独立防抖） [已完成]

### T3.1 防抖状态与事件循环唤醒接入
- **目标文件**：
  - `src/app/state/interaction.rs`
  - `src/app/state.rs`（998 行，严格控制在 ≤ 1000 行）
  - `src/app/state/pane.rs`（更新注释）
  - `src/app/update/interaction.rs`
- **具体内容**：
  1. `state/interaction.rs` 新增 `AgentTitleSyncPending { workspace, prompt, due_at }` 并从 `state.rs` 重导出。
  2. `AppState` 新增 `pub agent_title_sync: Option<AgentTitleSyncPending>`（默认 `None`）。
  3. `interaction::tick` 调用 `agent_title::tick_agent_title_sync(state, now)` 并并入重绘返回值；`interaction::next_deadline` 在 `!state.prompt.paste_proposal_open()` 条件下纳入 `state.agent_title_sync.map(|p| p.due_at)`。

### T3.2 标题同步逻辑与全路径触发点
- **目标文件**：
  - `src/app/update/agent_title.rs`
  - `src/app/update/editor.rs`、`src/event/input.rs`、`src/app/update/menu/paste.rs`
  - `src/app/update/prompt/{save,mod,pages,items}.rs`
  - `src/app/update/chat/title.rs`
  - `src/app/update/{workspace,workspace_list,worktree}.rs`、`src/app/update/workspace_history/{mod,delete}.rs`
- **具体内容**：
  1. 在 `agent_title.rs` 实现 `AGENT_TITLE_SYNC_DELAY (300ms)`、`resolve_bound_prompt_title`、`schedule_agent_title_sync`、`tick_agent_title_sync`、`sync_agent_title_for_prompt`（含同 `repo_key` 对等工作区联动与 `/title` 生成中占位文案抑制）、`sync_all_bound_agent_titles` 与 `clear_pending_agent_title_sync*`。
  2. 在 `editor.rs`（统一 `PromptEditSnapshot` 实时编辑与剪切，`PastePanel` `Esc` 取消回滚不计作有效编辑）、`event/input.rs` 与 `menu/paste.rs` 接入防抖调度。
  3. 在 `save.rs::commit_prompt_buffer` 早退分支前与 `mark_prompt_page_persisted` 立即刷新标题同步；在 `workspace.rs::close_workspace` 先 `commit_prompt_buffer` 再生成 `SaveWorkspaceLayoutSnapshot`。
  4. 在 `chat/title.rs::on_prompt_block_title_generated` 前台与后台页回填成功后立即 `sync_agent_title_for_prompt`。
  5. 在 `prompt/mod.rs::apply_prompt_tree` 树替换后调用 `sync_all_bound_agent_titles(state, workspace)`；在删页/删条目/关窗格与工作区列表变更处清理或重映射 `agent_title_sync`。

### T3.3 需求 4 单元测试（落入 `src/app/update/agent_title/sync_tests.rs`）
- 覆盖：300ms 前不更新 + `next_deadline` 命中、连续编辑重置倒计时、到期更新并标脏布局、删空 `{title:}` 按 `page_display_title` 回退、300ms 内切页/保存/关闭工作区先提交再快照、共享 `repo_key` 对等工作区同步、`/title` 生成中占位抑制与完成同步、`apply_prompt_tree` 重载同步、正文改动未变标题不误标脏、粘贴提案与 `Esc` 取消不误延、删页/关窗格清理防抖。
- **验证命令**：
  - `cargo test agent_title`
  - `cargo test interaction`
  - `cargo test update::prompt::tests`
  - `cargo test workspace::tests`

---

## Task 4：需求 1 — Web 控制台 EN/ZH 中英文切换（全量 4 视图 + 持久化） [已完成]

### T4.1 后端配置、API 与 SSR 注入
- **目标文件**：
  - `src/config/mod.rs`
  - `src/settings/service/page.rs`
  - `src/settings/service/handlers.rs`
- **具体内容**：
  1. `Config` 新增 `web_language: String`（默认 `"en"`），补齐 `validate` / `to_json` / `from_json`。
  2. `page.rs` 新增 `html_for_page(theme, lang)` 并在 `page::asset` 登记 `/i18n_dict.js` 与 `/i18n.js`。
  3. `handlers.rs` 更新 `route()` 首屏注入、`config_from_serde_map` 解析与 `config_json` 输出。

### T4.2 顶栏语言选择器、`web.html` 静态标记与双主题 CSS
- **目标文件**：
  - `assets/web.html`
  - `assets/web.css`
  - `assets/theme.css`
  - `assets/i18n.js`（新增）
  - `assets/web.js`
- **具体内容**：
  1. `assets/web.html` 第 2 行加 `data-lang="en"`；顶栏右侧用 `.web-topbar-right` 包裹 `#web-lang-select` 与 `#web-theme-select`；脚本区在 `/web.js` 后依次引入 `/i18n_dict.js`、`/i18n.js`；为全部静态文案补充 `data-i18n` / `data-i18n-legend` / `data-i18n-placeholder` / `data-i18n-aria` / `data-i18n-title`（含子元素的 `<label>`/`<button>`/`<p>` 内独立 `<span data-i18n>` 包裹，保留原英文内容与子元素完整；OpenClaw 关闭按钮用 `data-i18n="Done (action)"` 与 Todo 状态 `Done` 消歧）。
  2. `assets/web.css` & `assets/theme.css` 补齐 `.web-topbar-right`、`.web-lang-select`（88px / 窄屏 64px）、`.web-lang-menu` 规则（Default + Glass + 窄屏），不破坏既有 `.web-theme-*` 精确选择器断言。
  3. 编写 `assets/i18n.js`：`getWebLang`、`t`、`tf`、`onWebLangChange`、`translateStaticDom`、`applyWebLanguage`、`loadWebLanguage`（仅语种不同才重绘）、`saveWebLanguage`、`initWebLang`（复用 `createSelect` + 串行保存链 + 失败回滚）。
  4. `assets/web.js`：`bootWeb()` 中先调 `initWebLang()` 再 `initWebTheme()`；暴露 `refreshWebShellLabels()` 动态翻译 `VIEW_TITLES`、`WEB_THEME_OPTIONS`、选择器 `aria-label`、加载提示与错误 toast。

### T4.3 全量 4 视图 JS 动态文案接入与 `assets/i18n_dict.js` 字典补全
- **目标文件**：
  - `assets/i18n_dict.js`（新增，847 条零重复、100% 占位符一致的 `I18N_ZH` 映射）
  - 视图 1：`assets/home.js`、`assets/home_charts.js`（含骨架与加载失败态动态标签刷新）
  - 视图 2：`assets/settings.js`、`assets/settings_paste.js`、`assets/settings_todo_types.js`、`assets/settings_models_card.js`、`assets/settings_models.js`、`assets/settings_connect.js`、`assets/settings_mcp.js`、`assets/settings_skills.js`、`assets/settings_subagents.js`、`assets/settings_sandbox.js`、`assets/settings_openclaw.js`（**986 行，严格 ≤ 1000 行**）
  - 视图 3：`assets/usage.js`、`assets/usage_charts.js`
  - 视图 4：`assets/todo.js`、`assets/todo_charts.js`
- **具体内容**：
  - 将各 JS 中所有用户可见动态文案、状态文案、空态、错误 toast、按钮标签、自绘 select 选项与图表 tooltip 接入 `t(...)` / `tf(...)`；
  - 各视图通过 `onWebLangChange(...)` 注册无请求本地重绘，保留 MCP/Skills 未完成表单草稿、保留 Models/Connect/OpenClaw 密码显露态、结构化重绘 OpenClaw Quick Import 横幅、不泄漏 `.select-menu` 节点。

### T4.4 需求 1 测试、规范文档与契约验证
- **目标文件**：
  - `src/config/tests.rs`
  - `src/settings/service/logs/tests.rs`
  - `src/settings/service/tests/page.rs`
  - `tests/web_assets.rs`
  - `tests/web_i18n.rs`（新增：字典无重复、全字面量覆盖、`{var}` 占位符一致及 Node VM 运行时/草稿保留回归）
  - `docs/standards/html-assets.md`、`docs/standards/code-writing-standards.md`
- **验证命令**：
  - `cargo test --test web_assets --test web_i18n`
  - `cargo test settings::service`
  - `cargo test config::tests`

---

## Task 5：Review（P0–P3 审计与修复）及最终校验 [已完成]

1. 撰写 `docs/feature/web-i18n-lx-fold-and-prompt-agent-sync/review.md`，按 P0–P3 记录 16 项评审发现与根因。
2. 按 P1–P3 顺序完成 15 项代码与文档修复（1 项 P3-5 既有边界留档不改），同步拆分 `agent_title/tests.rs` 与 `history/tests/tool_summary.rs`。
3. 核查所有改动生产文件 `wc -l` 均 ≤ 1000，测试文件均 ≤ 1500。
4. 通过 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --test web_assets --test web_i18n` 及全部受影响模块 `cargo test` 套件。
5. 输出结果摘要、残余风险与用户手工验证清单（TUI + 浏览器 `cargo run`）。

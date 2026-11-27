# Web 控制台多语言、lx 大折叠优化与 Prompt-Agent 双向联动：代码评审报告（Review）

> 评审范围：`dev..HEAD`（原分支 `feat/web-i18n-lx-fold-and-prompt-agent-sync`，基线提交 `90c6f973..4a00a026`，修复提交 `7d913dc2`，**已合并至 `dev`**）
> 评审日期：2026-11-27
> 对应文档：`design.md`、`task.md`
> 评审方法：按模块分 3 路对抗式只读静态审计（Rust 核心逻辑 + 前端 VM/正则覆盖校验 + 规范与文档一致性核对）

---

## 1. 评审总览

| 级别 | 数量 | 说明 |
| --- | ---: | --- |
| **P0** | 0 | 无崩溃、无安全/XSS、无 SQLite schema 破坏、无事件循环忙转死循环 |
| **P1** | 3 | 1 项数据草稿静默丢失、1 项中文首屏/错误态多处英文泄漏、1 项外部 Agent 详情页动画冻结与 10Hz 空转 |
| **P2** | 8 | 关闭工作区丢标题落盘、同仓库 worktree 未实时同步、`/title` 占位误同步、手动展开思考阻断组脏槽位残留、OpenClaw/Prompt/Sandbox 语言切换状态 bug、首屏重复重绘与窄屏截断、测试文件逼近 1500 行红线与回归覆盖缺口 |
| **P3** | 5 | 取消路径粘贴误延防抖、删除/关闭未主动清防抖槽位、Skills/Todo/Usage/Models 轻微 i18n 一致性打磨、`design.md`/`task.md`/规范文档漂移、既有展开态同工具组空白桥接说明 |

**已验证通过的基线质量项**：
- 全部生产代码无 `unwrap()` / `expect()`，全部改动生产文件 ≤ 1000 行；
- `assets/*.{html,css,js}` 零 `.innerHTML`、零 `element(`、零外链 URL、20 个脚本顺序拼接无顶层重名、语言切换无 `.select-menu` 节点泄漏；
- `assets/web.html` 所有 `data-i18n*` 标注与 `I18N_ZH`（846 项）100% 匹配，无嵌套子标签被误覆盖，全部 `{placeholder}` 一致；
- 工作区内 1:1 绑定约束完整，`next_deadline`/`tick` 零忙转，5 处 `workspaces` 列表变更全部对齐 `agent_title_sync.workspace`。

---

## 2. 问题清单（按 P0 → P3 排序）

### P0（阻塞 / 崩溃 / 安全 / 数据损坏）

> 无。

---

### P1（核心功能缺陷 / 草稿丢数据 / 严重体验异常）

#### [P1-1] Web Console：`Settings -> MCP` 切换语言时静默丢弃未完成输入的环境变量与多行草稿
- **关键点**：`assets/settings_mcp.js:158, 381-397, 444-465, 483-499, 738-757`
- **错误原因**：
  `onWebLangChange` 触发 `renderMcpList()` → `syncMcpEditorToDraft()` → `buildMcpConfig()`，随后将结构化结果经 `applyMcpRecordToEditor()` 回写到 DOM 输入框。`buildMcpConfig()` 中的 `parseMap()` 会直接丢弃尚未输入 `=value` 的行（如 `PARTIAL_KEY`），`parseLines()` 会裁剪空行与首尾空白，导致用户正在输入中的 `#mcp-env`、`#mcp-headers`、`#mcp-env-headers`、`#mcp-args` 在点击顶栏语言切换后被静默截断。
- **修复方案**：
  语言切换时仅刷新列表展示与本地化控件（`#mcp-legend`、`#mcp-scope-host`/`#mcp-transport-host`/`#mcp-auth-host` 选项及 `ariaLabel`、密钥 placeholder、`#mcp-tools` 空态），绝不经 `buildMcpConfig()` 回写 `<input>`/`<textarea>` 的 `.value`。

#### [P1-2] Web Console：`Home` 视图在中文首屏加载中及加载失败态残留 3 处未翻译英文标签
- **关键点**：`assets/web.html:99, 117, 142`；`assets/home.js:78-92, 357-381, 447-454`
- **错误原因**：
  `#home-usage-tokens-label`（`Tokens (7d)`）、`#home-todo-completion-label`（`Todo Completion (7d)`）与 `#home-heatmap-note`（`Click any active day to inspect in Usage`）未标 `data-i18n`，仅在 `/api/home` 成功渲染时由 JS 覆写；`homeRenderSkeleton()`、`homeRenderLoadError()` 及 `onWebLangChange` 的 `!homeState.data` 分支均未更新这三个节点，导致中文首屏加载中或接口失败时出现中英混杂。
- **修复方案**：
  抽出 `homeRefreshStaticDynamicLabels()` 辅助函数，在 `homeRenderSkeleton()`、`homeRenderLoadError()` 与 `onWebLangChange`（`!homeState.data` 分支）中统一按 `t()`/`tf()` 刷新这三个标签。

#### [P1-3] `lx` 外部 Agent 详情页（`TaskTab::External`）在主聊天空闲时 `loading_frame` 永久冻结且事件循环 10Hz 空转
- **关键点**：`src/app/state.rs:884`、`src/app/update/chat/loading.rs:165-190, 229-240`、`src/app/update/chat/viewport.rs:278`、`src/ui/main_content/lx/history/source.rs:143`
- **错误原因**：
  `AppState::has_streaming_lx` 已包含 `target.lx.external_agents.running_count() > 0`，`HistorySource::from_external` 置 `animating = true` 且 `resolve_task_external_visible` 复用 `target.lx.chat.loading_frame`。但 `advance_lx_loading` 遗漏了 `external_agents.running_count() > 0` 检查：当主聊天空闲、仅外部 ACP Agent 运行时，事件循环每 100ms 被唤醒却直接 `continue` 返回 `false`，导致大折叠左侧 `»`/`«` 与运行中步骤方块停止闪烁，同时产生 10Hz 空转唤醒。
- **修复方案**：
  在 `advance_lx_loading` 增加 `let external_running = target.lx.external_agents.running_count() > 0;`，纳入早退条件与帧推进条件，并补充单元测试验证。

---

### P2（重要边界缺陷 / 数据同步漏口 / 交互不一致）

#### [P2-1] `close_workspace` 先快照工作区布局再提交 Prompt 缓冲，300ms 内关闭工作区丢失新标题落盘
- **关键点**：`src/app/update/workspace.rs:504-525`
- **错误原因**：
  `close_workspace` 在 `511-519` 行先调用 `state.workspaces[target].to_persisted_layout()` 生成 `Effect::SaveWorkspaceLayoutSnapshot`，到 `522-524` 行才调用 `commit_prompt_buffer(state, target)`。用户在 300ms 防抖窗口内修改 `{title:...}` 并立即关闭该工作区时，旧标题被持久化进 `workspace_layout`，而新标题已落盘进 `prompt_pages`，下次重新打开该工作区时 Agent 标题短暂回退为旧值。
- **修复方案**：
  将 `if display_removed { commit_prompt_buffer(state, target); }` 提前到 `SaveWorkspaceLayoutSnapshot` 构造之前，并补充回归测试。

#### [P2-2] 同仓库共享 Prompt 树（主仓库与 linked worktree）在 300ms 防抖与立即提交路径未同步对等工作区 Agent
- **关键点**：`src/app/update/agent_title.rs:499-535`、`src/app/update/prompt/save.rs:63-77`
- **错误原因**：
  `mark_prompt_page_persisted`（DB 保存回执）遍历同仓库对等工作区同步标题，但 300ms 到期的 `tick_agent_title_sync` 与 `commit_prompt_buffer` 只调用单工作区 `sync_agent_title_for_prompt(state, workspace, ...)`。当主仓库与 linked worktree 共享同一 `repo_key`、用户在另一工作区钉住右侧面板编辑共享页时，屏幕上正在展示的对等工作区 Agent 标题无法在 300ms 内同步（无 DB 时永不同步）。
- **修复方案**：
  `sync_agent_title_for_prompt` 解析出非空 `next_trimmed` 后，对当前工作区以及所有共享同一 `Some(repo_key)` 的对等工作区一并更新绑定该 `prompt` 的 Agent 标题并置位 `layout_dirty`，补充回归测试。

#### [P2-3] `/title` 生成中占位文本 `{title: Generating title...}` 在 300ms 后误同步到左侧 Agent 标题并标脏布局
- **关键点**：`src/app/prompt/panel.rs:575-584`、`src/app/update/editor.rs:80-83`、`src/app/update/agent_title.rs:421-535`
- **错误原因**：
  触发 `/title` 后编辑器立刻写入 `{title: Generating title...}` 并递增 `revision`，触发 `schedule_agent_title_sync`。当模型响应超过 300ms 时，占位文案被同步到左侧 Agent 标题并标记 `layout_dirty = true`，若期间退出甚至会将 `"Generating title..."` 持久化到布局。
- **修复方案**：
  在 `agent_title.rs` 判断：若 `next_trimmed == PROMPT_TITLE_GENERATING` 且 `state.pending_prompt_titles` 存在目标页的在途生成请求，则跳过占位覆写，待 `on_prompt_block_title_generated` 完成后一次性同步正式标题；补充回归测试。

#### [P2-4] `lx` 被手动展开思考块阻断的相邻摘要组在展开/收起时残留孤立 `summary:<key>` 状态
- **关键点**：`src/app/state/lx/chat/queries.rs:153-157, 169-177, 200-251`
- **错误原因**：
  当消息含 `[Tool_0("c0"), Reasoning_1(manual_expanded = true), Tool_2("c2")]` 且用户先展开 `c2`（写入 `summary:c2 = true`）再展开 `c0` 时，`c0` 在展开态跨过 `Reasoning_1` 吞并 `c2`，导致 `detail_expanded` 中永久残留无人管理的 `summary:c2 = true` 脏槽位。
- **修复方案**：
  在 `toggle_summary_group` 展开或收起计算完整覆盖区间 `[start..last_absorbed_end)` 时，同步清理区间内除当前 `anchor_call_id` 以外其它可折叠工具残留的 `summary:<other_key>` 槽位，并补充回归测试。

#### [P2-5] Web Console：`OpenClaw` Quick Import 提示/结果横幅不随语言切换重绘，且切语言强制重新掩码密码框
- **关键点**：`assets/settings_openclaw.js:490-493, 792-812, 874-925, 973-986`；`assets/settings_models.js:252-255`；`assets/settings_connect.js:269-272`
- **错误原因**：
  1. `settings_openclaw.js` 未记录 `#openclaw-import-paste-hint` 与 `#openclaw-import-result`（及 `pending` 请求 ID）的结构化状态，切换语言后横幅保留旧语言。
  2. `settings_openclaw.js`、`settings_models.js` 与 `settings_connect.js` 重绘时硬性把明文态密码框重置回 `type="password"`（与 `settings.js` 保留显露态的行为不一致）。
- **修复方案**：
  在 `settings_openclaw.js` 记录结构化导入提示/结果状态并在 `onWebLangChange` 重绘（同时严控总行数 ≤ 1000）；三处语言切换重绘时保留现有 `input.type`，仅同步刷新显隐按钮 `aria-label`。

#### [P2-6] Web Console：`Settings -> Prompt` 与 `Sandbox` 在加载失败态切换语言时样式/文案损坏
- **关键点**：`assets/settings.js:540-553, 860-886`；`assets/settings_sandbox.js:126-127, 143-147, 185-194`
- **错误原因**：
  1. `settings.js` 的 `refreshSettingsI18n()` 在 `state === null` 时仍调用 `renderCommands()`，把 `#commands-status` 的 `className` 强重置为 `'status'`（抹除 `.error` 红字样式）并将 `#editor-empty-text` 改为 `No custom commands yet.`。
  2. `settings_sandbox.js` 在 `loadSandbox()` `catch` 与失败态 `onWebLangChange` 均未把 `#sandbox-rules` 从 `Loading…` 更新为 `Rules: unavailable`。
- **修复方案**：
  `renderCommands()` 在 `!state` 时直接返回；`settings_sandbox.js` 在 `catch` 与失败态 `onWebLangChange` 同步将 `#sandbox-rules` 设为 `t('Rules: unavailable')`。

#### [P2-7] Web Console：`loadWebLanguage()` 首屏重复重绘 + 窄屏（`<= 680px`）`.web-lang-select` 过窄易截断 `"中文"`
- **关键点**：`assets/i18n.js:107-126`；`assets/web.css:317-321`
- **错误原因**：
  1. SSR 与 `initWebLang()` 已应用持久化语言，`loadWebLanguage()` 收到 `/api/state` 回包后未校验 `lang !== webLangCurrent` 即再次触发 `applyWebLanguage(lang)`，造成首屏无意义的二次全量 DOM/SVG 重绘。
  2. `@media (max-width: 680px)` 下 `.web-lang-select` 宽仅 `52px`，扣除边框、内边距与尖角图标后文字区仅余约 `27px`，`"中文"` 在部分 CJK 字体下易被截断为 `中…`。
- **修复方案**：
  `loadWebLanguage()` 仅在 `lang !== webLangCurrent` 时调用 `applyWebLanguage(lang)`；`assets/web.css` 窄屏 `.web-lang-select` 宽度放宽至 `64px`。

#### [P2-8] 测试文件逼近 1500 行硬上限且存在高价值回归测试缺口
- **关键点**：`src/ui/main_content/lx/history/tests/tool_summary.rs`（1449 行）、`src/app/update/agent_title/tests.rs`（1083 行）、`tests/web_assets.rs`（1497 行）
- **错误原因**：
  新增测试集中追加进已有单体测试文件，使 `history/tests/tool_summary.rs` 与 `tests/web_assets.rs` 距离 1500 行红线仅余 51 行 / 3 行；同时缺失仅尾随流式思考的 E2E 点击与颜色闪烁、`close_workspace` 标题落盘顺序、共享 `repo_key` 对等同步、`/title` 占位抑制、外部 Agent `advance_lx_loading` 等关键回归用例。
- **修复方案**：
  按场景拆分 `src/app/update/agent_title/tests.rs` 为 `binding_tests.rs` + `sync_tests.rs`，拆分 `src/ui/main_content/lx/history/tests/tool_summary.rs` 为 `tool_summary/mod.rs` + `tool_summary/streaming.rs`（均 ≤ 1000 行），并补齐全部 P1/P2 修复对应的回归单测。

---

### P3（轻微体验打磨 / 防御性清理 / 文档同步）

#### [P3-1] 取消路径粘贴提案（`PastePanel` + `Esc`）误判 `edited = true` 并顺延防抖
- **关键点**：`src/app/update/editor.rs:78-84, 268-285`
- **错误原因**：`paste_stage` 已将 `revision` 递增，`paste_cancel()` 将其回滚导致 `revision != snap.before_revision`，误把取消粘贴识别为有效编辑并顺延 300ms 防抖。
- **修复方案**：在 `route_paste_panel` 的 `Esc` 取消分支避免把取消回滚算作有效编辑。

#### [P3-2] 关闭绑定窗格/Tab 或删除绑定 Prompt 页/条目/文件夹时未主动清除 `state.agent_title_sync`
- **关键点**：`src/app/update/workspace.rs:629-732`、`src/app/update/prompt/{pages,items}.rs`
- **错误原因**：虽不会出错或忙等，但会残留至 300ms 后多唤醒一次空转 tick。
- **修复方案**：在删除页/条目/文件夹与关闭窗格/Tab 路径顺带清理命中的 `state.agent_title_sync`。

#### [P3-3] Web Console 轻微 i18n 一致性打磨（Skills 保留输入框光标、Todo `"Done"` 语义消歧、Usage/Models 二次失败态与 HTML 遗漏静态标注）
- **关键点**：`assets/settings_skills.js:290-305, 530-536`、`assets/todo.js:360, 474, 511, 655`、`assets/todo_charts.js:455`、`assets/i18n_dict.js:72`、`assets/usage.js:264`、`assets/settings_models.js:150-157, 628`、`assets/web.html:537`
- **错误原因**：
  1. `settings_skills.js` 切语言调用 `applySkillRecordToEditor` 重写 `.value` 会丢输入焦点/选区并裁剪新建名空格；
  2. Todo 状态 `"Done"` 与 OpenClaw 按钮 `"Done"` 共用键 `'Done': '完成'`，与同页 `'done': '已完成'` 不统一；
  3. `assets/web.html:537` `#editor-empty-text` 未标 `data-i18n`，`github-copilot` 占位符 `"company.ghe.com or https://company.ghe.com"` 含英文 `or`；
  4. `usage.js` 仅分页失败（有 toast 无横幅）与 `settings_models.js` 二次 `Reload` 失败后切语言状态略有不一致。
- **修复方案**：Skills 语言切换仅刷新列表、标题与 scope 下拉框而不重写输入框 `.value`；Todo 状态标签统一使用明确键或一致译名；补齐 `#editor-empty-text` 的 `data-i18n` 与占位符译文；修复 Usage/Models 二次失败态切语言状态一致性。

#### [P3-4] `design.md`、`task.md` 与 `docs/standards/code-writing-standards.md` 文档漂移
- **关键点**：`docs/feature/web-i18n-lx-fold-and-prompt-agent-sync/{design,task}.md`、`docs/standards/code-writing-standards.md:10, 17`
- **错误原因**：
  - `design.md` 与 `task.md` 仍停留在实施前状态，且 Task 1 取消 `› `/`‹ ` 字形切换后 §5.3、§8.2、T1.2 未同步更新；
  - 文件清单漏列 `tests/web_i18n.rs` 与 `menu/paste.rs`/`event/input.rs`/`workspace*.rs`/`worktree.rs` 等实际改动文件且预估行数过时；
  - §4 漏记 `data-i18n-legend`、错列 `recap-language`、CSS 宽度与实际不一致；
  - `docs/standards/code-writing-standards.md` 仍保留“浏览器设置页用户可见文案一律英文”的旧口径，与 `docs/standards/html-assets.md` 冲突。
- **修复方案**：全量同步更新 `design.md`、`task.md` 与 `docs/standards/code-writing-standards.md`。

#### [P3-5] 同名工具间夹杂空白 `PartKind::Text` 时，折叠态合并而展开态未合并为 `· N calls` 卡片（记录不改）
- **关键点**：`src/ui/main_content/lx/history/snapshot/steps.rs:378-403`（`tool_group_range`）
- **说明**：展开态渲染为两张独立卡片（跳过 0 行空白、隔 1 空行），无丢步、无重复步、无孤立空行；属于既有同工具合并规则范围，保持最小改动原则，本次不做侵入性修改。

---

## 3. 修复跟踪表与验证结果

| 编号 | 级别 | 模块 | 状态 | 验证方式 |
| --- | :---: | --- | :---: | --- |
| P1-1 | P1 | Web / MCP | **已修复** | `tests/web_i18n.rs` Node VM 回归（多行未完成 `#mcp-env`/`#mcp-args` 原样保留 + 零菜单泄漏） |
| P1-2 | P1 | Web / Home | **已修复** | `tests/web_i18n.rs` Node VM 回归（骨架/错误态 3 处标签同步翻译） |
| P1-3 | P1 | lx / External | **已修复** | `cargo test --lib loading::tests`（主聊天空闲仅外部 Agent 运行与 `ask` 挂起帧推进） |
| P2-1 | P2 | Workspace / Sync | **已修复** | `cargo test --lib agent_title`（300ms 内 `close_workspace` 先提交后落盘快照） |
| P2-2 | P2 | Agents / Sync | **已修复** | `cargo test --lib agent_title`（同 `repo_key` 对等工作区 300ms 与立即提交联动同步） |
| P2-3 | P2 | Agents / Sync | **已修复** | `cargo test --lib agent_title`（`/title` 在途 `Generating title...` 跳过同步，回填后立即更新） |
| P2-4 | P2 | lx / Queries | **已修复** | `cargo test --lib queries::tests`（跨手动展开思考吞并时清理孤儿 `summary:*` 槽位） |
| P2-5 | P2 | Web / OpenClaw+Models+Connect | **已修复** | `tests/web_i18n.rs` & `tests/web_assets.rs`（结构化重绘 Quick Import 横幅；切语言保密码显露态；`settings_openclaw.js` 986 行） |
| P2-6 | P2 | Web / Prompt+Sandbox | **已修复** | `tests/web_i18n.rs`（`!state` 保留 `.error`；Sandbox 失败态更新 `#sandbox-rules` 为 `Rules: unavailable`） |
| P2-7 | P2 | Web / i18n+CSS | **已修复** | `tests/web_i18n.rs`（`loadWebLanguage()` 同语种去重重绘）+ `assets/web.css` 窄屏 `64px` |
| P2-8 | P2 | Tests | **已修复** | 拆分 `agent_title/{binding_tests,sync_tests}.rs`（490/861 行）与 `history/tests/tool_summary/{mod,streaming}.rs`（844/815 行），补齐 `v11` 等回归用例 |
| P3-1 | P3 | Editor / Sync | **已修复** | `cargo test --lib agent_title`（`PastePanel` 按 `Esc` 取消不误判 `edited` 或顺延防抖） |
| P3-2 | P3 | Prompt+Workspace / Sync | **已修复** | `cargo test --lib agent_title`（删页/删条目/关窗格主动清理 `agent_title_sync`） |
| P3-3 | P3 | Web / i18n | **已修复** | `tests/web_i18n.rs` & `tests/web_assets.rs`（Skills 保输入、Todo `Done` 译名统一、`#editor-empty-text` 标注、Usage/Models 失败态一致） |
| P3-4 | P3 | Docs | **已修复** | 同步更新 `design.md`、`task.md`、`review.md` 与 `docs/standards/code-writing-standards.md` |
| P3-5 | P3 | lx / History | 留档不改 | 既有同工具合并边界，无丢步/重复步/异常空行 |

**最终校验汇总**：
- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：0 errors
- `cargo test --test web_assets`（10 passed）、`cargo test --test web_i18n`（3 passed）
- 受影响模块单测与集成测试全部通过：`config::tests`（17）、`settings::service::logs::tests`（5）、`settings::service::tests`（31）、`loading::tests`（2）、`queries::tests`（11）、`tool_summary`（45）、`lx_tool_summary`（11）、`agent_title`（47）、`pages_view::tests`（29）、`overlay::tests`（59）、`update::menu::tests`（36）、`interaction`（13）、`chat::title::tests`（18）、`workspace::tests`（6）、`update::prompt::tests`（96）、`workspace_history::tests`（18）、`ui::text::agent::tests`（11）、`history::tests::transcript`（4）、`history::tests::tool_geometry`（10）

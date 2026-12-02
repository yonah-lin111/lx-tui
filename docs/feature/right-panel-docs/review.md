# Code Review：右侧容器新增 `Docs` Tab（全局笔记与文档管理器）

> **审查分支**：`feat/right-panel-docs`（已合入 `dev` 最新变更 `sidebar-remote-workspace`）
> **审查范围**：SQLite v48 持久化 / App 状态与状态机 / Prompt 内核复用 / Input 键盘路由 / UI 渲染 / 鼠标与事件循环 / Settings 存储与 HTTP API / Web 控制台与文档规范
> **结论分级**：P0 × 0、P1 × 17（已全部修复，含合入 `dev` 的远程工作区兼容项 `P1-17`）、P2 × 20（已全部修复）、P3 × 9（已修复或核实保留契约）

---

## P0（严重崩溃/数据损毁缺陷）

无（未发现直接 panic、`unwrap()`/`expect()` 泄漏或 XSS 注入）。

---

## P1（高优先级正确性/交互/架构缺陷）

### P1-1：`saveDocsCommands()` 批量保存不更新 `docsCmdBaselines` 且失败不重载，可导致静默覆盖他人命令或状态卡死
- **关键点**：
  - `assets/settings_docs.js:248-315`
  - `src/settings/service/docs_commands.rs:142`
- **错误原因**：
  1. 批量保存循环将已有命令 `a` 重命名为 `b` 后仅删除 `docsCmdDrafts.delete('a')`，未同步更新 `docsCmdBaselines`；紧接着同一轮若新建同名 `b`，`docsCmdBaselines.has('b')` 仍为 `false`，`PUT /api/docs-commands/b`（`overwrite: true`）直接静默覆盖刚改名过来的 `b.md`。
  2. 改名成功但后续 `PUT` 或同批另一命令失败时，`catch` 分支未执行 `await reloadDocsCommands(false)`，`docsCmdSelectedName` 与 `docsCmdBaselines` 失同步，导致编辑器同步失效或再次保存反复对不存在的旧文件发 `/rename`。
- **修复状态**：已修复。

### P1-2：合法命令名 `"rename"` 被路由无条件当作 `/rename` 动作后缀剥离，导致创建/编辑/删除全部 404
- **关键点**：
  - `src/settings/service/docs_commands.rs:58-73`
  - `src/settings/docs_commands.rs:24-42`
- **错误原因**：`DOCS_RESERVED_NAMES` 未包含 `"rename"`，故 `"rename"` 是合法命令名；但路由解析不区分 HTTP 方法与段数，无条件弹出末尾等于 `"rename"` 的段。`PUT`/`DELETE /api/docs-commands/rename` 弹出后 `segments` 变为空返回 404；而若把其它命令重命名为 `rename`，磁盘已落盘 `rename.md` 却无法再在 Web UI 编辑或删除。
- **修复状态**：已修复。

### P1-3：`description` 含换行符直接拼接进 Frontmatter 导致格式损坏，返回 `200 OK` 后命令静默消失
- **关键点**：
  - `src/settings/docs_commands.rs:105-116, 130-141`
  - `src/settings/service/docs_commands.rs:108-113, 128`
- **错误原因**：`put_docs_command` 未校验/拒绝 `description` 中的 `\r`/`\n`，`serialize_docs_command` 直接拼接多行文本，写盘后导致后续行缺少 `:` 或提前出现 `---` 定界符，重载时 `parse_docs_command` 解析失败且调用方丢弃 `_errors`，使命令在保存成功提示后立刻消失。
- **修复状态**：已修复。

### P1-4：`GET /api/docs-commands` 与 `GET /api/state` 只读内存快照不读盘，CLI/standalone 恒为空且 `Reload` 看不到外部变更
- **关键点**：
  - `src/settings/service.rs:452`
  - `src/settings/service/docs_commands.rs:38-51`
  - `src/settings/service/handlers.rs:347`
  - 关联入口：`src/cli/settings.rs:348-384`、`src/event/standalone.rs:211-216`
- **错误原因**：`Docs` 自定义命令完全位于用户级全局目录 `command/docsMD`（无 project 作用域），却照搬了依赖主 TUI 推送的内存快照模式。通过 `lx-tui settings open` 或 standalone `lx` 启动设置服务时从不推送快照，页面恒显示 `0 command(s)`（再新建同名文件还会静默覆盖）；主 TUI 下点击 `Reload` 也读不到外部磁盘修改。
- **修复状态**：已修复。

### P1-5：`#docs-editor` 与 `#docs-cmd-body` 缺失 Flex 滚动布局规则，矮视口下表单被裁剪且正文区不撑满
- **关键点**：
  - `assets/settings.css:74-89`
  - `assets/web.html:789-822`
- **错误原因**：`.editor-card` 带有 `overflow: hidden` 与 Flex 列约束，同级 `#editor` 与 `#cmd-body` 均配置了 `display: flex; flex: 1 1 auto; min-height: 0; flex-direction: column;`，但新增的 `#docs-editor` 与 `#docs-cmd-body` 未加入该选择器列表，导致正文输入框卡死在 `min-height: 260px` 且矮屏底部按钮/字段被裁剪不可滚动。
- **修复状态**：已修复。

### P1-6：新建命令草稿态点击 `Reload` 未关闭编辑器，DOM 输入值立刻复活且脏点残留
- **关键点**：
  - `assets/settings_docs.js:21-51`
  - `assets/web.html:776`
- **错误原因**：`applyDocsCommandsData(commands, true)` 清空 `docsCmdNewDraft` 后未关闭 `docsCmdDraftMode` 与 `#docs-editor`，紧接调用的 `renderDocsCommands()` 触发 `syncDocsCommandEditorToDraft()` 把 DOM 残留文字重新写回草稿。
- **修复状态**：已修复。

### P1-7：生产脚本 `assets/settings.js` 达到 1006 行，突破单文件 `< 1000` 行红线
- **关键点**：`assets/settings.js:1-1006`
- **错误原因**：追加 Docs resizer 与接线后 `settings.js` 超过 1000 行上限，违反 `AGENTS.md` 与 `docs/standards/html-assets.md:53`。需将 Prompt Custom Commands 业务拆分为独立模块 `assets/settings_commands.js`。
- **修复状态**：已修复。

### P1-8：`src/settings/docs_commands.rs` 反向导入 `crate::app`，违反模块依赖方向规范
- **关键点**：
  - `src/settings/docs_commands.rs:5`
  - `docs/standards/project-directory-structure.md:293`
- **错误原因**：`settings` 层直接 `use crate::app::markdown::DOCS_RESERVED_NAMES;`，违反 `settings` 不依赖 `app` 的单向依赖边界（应像 `settings::commands::RESERVED_NAMES` 一样由 `settings::docs_commands` 独立定义常量）。
- **修复状态**：已修复。

### P1-9：`Prompt::set_custom_commands()` 无条件重算并弹出 `/` 面板，破坏 `panel_suppressed`、视图隔离与面板互斥
- **关键点**：`src/app/prompt.rs:762-769`
- **错误原因**：写入 `self.custom` 后直接清旧面板并无条件调用 `refresh_slash_panel()`，未检查当前是否正处于 `SlashPanelKind::Commands` 打开态，导致配置热重载时在 `Tree` 模式、失焦态、`Esc`/粘贴压制态或其他面板打开时强行弹出 `/` 面板，并可能误关 `WorktreeChooser` / `TodoChooser`。
- **修复状态**：已修复。

### P1-10：`save_docs_now()` 提前调用 `mark_saved()`，叠加 `SaveContent` 失败路径返回 `false`，导致保存失败后脏点消失且自动重试失效
- **关键点**：
  - `src/app/update/docs/save.rs:43-49`
  - `src/db/service/docs.rs:143-168`
  - 同类：`src/db/service/workspace.rs:80, 106`
- **错误原因**：`save_docs_now` 在 DB 真正落库前就置 `is_saved = true`，若 `update_doc_content` 失败，`reset_docs_autosave` 不恢复 `is_saved = false`，界面在弹出错误 Toast 后反而熄灭未保存红点且 `autosave_due` 永远不再重试；同时 `execute_docs_effect` 在 `SaveContent` 失败修改 `state.toast`/`state.docs` 后返回 `false`，可能导致事件循环漏刷该帧。
- **修复状态**：已修复。

### P1-11：`can_return_to_docs_editor()` 与 `restore_or_edit_selected_doc()` 判定口径分裂，导致启用的 `[/]` 与 `Ctrl/Cmd+L` 无响应
- **关键点**：
  - `src/app/update/docs/mod.rs:45-55, 100-117`
  - `src/app/update/docs/tree_view.rs:51-58`
- **错误原因**：`tree_return == None` 且 `tree_selection_touched == false` 时，若当前默认选中第 0 行为文档，`can_return_to_docs_editor` 返回 `true`（工具栏 `[/]` 亮起），但点击第 0 行因 `selected == row` 早退不会置 `tree_selection_touched = true`，按下 `[/]` 或 `Ctrl/Cmd+L` 时 `restore_or_edit_selected_doc` 只读 `tree_restore_target()`（`None`）而直接返回 `false`。
- **修复状态**：已修复。

### P1-12：Docs 树拖拽在边缘自动滚动区与滚动条列丢失落点并取消拖拽
- **关键点**：
  - `src/event/mouse/docs.rs:25-33, 104, 207, 259`
  - `src/event/mouse/autoscroll.rs:420`
  - `src/ui/right_panel/docs/tree.rs:138-144`
- **错误原因**：`docs_drag_hit` 未像 `prompt_drag_hit` 那样在 `view.right_panel.x..view.right_panel.right()` 范围内把坐标钳位到树列表有效区域，指针移到上下边缘自动滚动区或滚动条列时直接返回 `DocsDropHit::Outside`，导致自动滚动期间落点反显消失且松手静默取消。
- **修复状态**：已修复。

### P1-13：Docs 树搜索框下方分割线右端 `┤` 画进滚动条槽列，未衔接右外框
- **关键点**：
  - `src/ui/right_panel/docs/tree.rs:175-192`
  - 对照：`src/ui/right_panel/prompt/tree.rs:137-157`
- **错误原因**：`tree::render` 的 `area` 已扣除右缘 1 列滚动条槽，但 `paint_divider` 在 `x == area.right()` 处画 `┤`，导致显示为 `┤│` 错位（真正右外框在 `area.right() + 1`），且左端未判断 `left_join < area.x`。
- **修复状态**：已修复。

### P1-14：Docs 选区拖拽未校验 `selection.is_dragging()` 与 `state.overlay.is_some()`，在非拖拽态或菜单打开时误移光标并启动自动滚动
- **关键点**：
  - `src/event/mouse/docs.rs:159-190`
  - `src/event/mouse/press/docs.rs:109-115, 160`
- **错误原因**：`handle_docs_selection_drag` 仅判断选区归属 `state.docs.id()`，未检查 `selection.is_dragging()` 与 `state.overlay.is_none()`，在编辑区保留选区松手后从标题行/工具栏/虚拟空位/弹出右键菜单后拖动，仍会改写光标并触发自动滚动。
- **修复状态**：已修复。

### P1-15：右键按下未取消进行中的 Docs 树/滚动条/搜索框拖拽状态
- **关键点**：`src/event/mouse/press/right_click.rs:33-40`
- **错误原因**：右键按下清理列表遗漏 `state.docs_drag`、`state.docs_scroll_drag` 与 `state.docs_search_drag`，拖拽中途按右键（尤其落在非主区时）会遗留卡死的拖拽状态。
- **修复状态**：已修复。

### P1-16：`sync_docs_mentions` 在事件循环主线程同步执行磁盘 Skills 扫描
- **关键点**：
  - `src/event/inventory.rs:700-721`
  - `src/event/mod.rs:165, 323`
- **错误原因**：切换激活工作区或启动时直接同步调用 `job.run()` 遍历磁盘技能目录，未像 `spawn_skills_preload` 那样走 `tokio::task::spawn_blocking` + `AppEvent::SkillsLoaded` 异步回投，阻塞主线程渲染与输入。
- **修复状态**：已修复。

### P1-17：与 `dev`（`sidebar-remote-workspace`）的远程工作区集成边界缺口
- **关键点**：
  - `src/app/state.rs:788-798`（`AppState::referenced_key`）
  - `src/app/state/docs.rs:26-37`（`docs_mention_root`、`docs_referenced_key`）
  - `src/db/service/workspace.rs:388-409`（`ensure_referenced_loaded`）
- **错误原因**：
  1. 当前工作区终端若处于远端连接中/已连接（`pane.is_remote_connected() || pane.is_remote_connecting()`），`docs_mention_root()` 未显式排除远端窗格 `cwd`；
  2. `dev` 已合入 `sidebar-remote-workspace`（`Workspace::is_remote()` 对远程工作区返回合成键 `remote://<host_id>`）。本分支合入 `dev` 时，`referenced_key()` / `docs_referenced_key()` / `docs_mention_root()` 必须过滤 `!workspace.is_remote()`，且 `ensure_referenced_loaded` 需统一跟随 `state.referenced_key()` 判空，避免把 `remote://...` 写入 `referenced_folder` 或在切工作区时错清空 Docs `refDir`。
- **修复状态**：已修复（已合入 `dev` 并在 `AppState::referenced_key()`、`docs_referenced_key()`、`docs_mention_root()`、`ensure_referenced_loaded()` 补全 `!workspace.is_remote()` 过滤，同时在激活远程工作区时隐藏 Docs 工具栏 `[refDir]` 按钮与 tooltip）。

---

## P2（中优先级边界/一致性/文档问题）

### P2-1：Docs 命令面板打开时 Tooltip 抑制不完整，且悬停面板非条目区未拦截
- **关键点**：`src/ui/tooltip.rs:51-55`、`src/event/mouse/docs.rs:350-412`
- **错误原因**：`tooltip.rs` 遗漏 `slash_panel()`、`paste_panel()`、`text_paste_panel()` 与 `mention_active()` 抑制；`handle_docs_hover` 未先用 `docs_command_panel_contains` 拦截边框/Tab/空态区。
- **修复状态**：已修复。

### P2-2：点击 Docs 命令面板条目/Tab 未聚焦 Docs，且点击/悬停顺序与渲染/滚轮顺序不一致
- **关键点**：`src/event/mouse/press/docs.rs:24-67`、`src/event/mouse/docs.rs:350-412`
- **错误原因**：点选条目/Tab 后直接 `return` 未调用 `update::focus_docs(state)`；点击与悬停按 `Paste → Refer → Slash → Mention → Block` 顺序，与渲染/滚轮（`Paste → Mention → Refer → Slash → Block`）不一致。
- **修复状态**：已修复。

### P2-3：Docs 搜索框拖拽选区移出文字起止边界即停止更新
- **关键点**：`src/event/mouse/docs.rs:119-140`、`src/ui/right_panel/docs/tree.rs:155-173`
- **错误原因**：`search_char_at` 在 `column < text_x` 或 `column >= area.right()` 返回 `None`，未像 `prompt_search_drag` 一样钳位到字符 `0` 或行末。
- **修复状态**：已修复。

### P2-4：Docs 展开粘贴芯片的预览选区拖拽会被鼠标上报终端窗格劫持
- **关键点**：`src/event/mouse/drag.rs:483-497, 600-602`
- **错误原因**：终端鼠标上报转发分支早于 `handle_docs_selection_drag` 且未排除 `state.docs.is_preview_dragging()`。
- **修复状态**：已修复。

### P2-5：Docs 编辑区硬件光标未防御 `text_area` 零宽/零高
- **关键点**：`src/ui/right_panel/docs/mod.rs:67-73`
- **错误原因**：极窄/极矮窗口下 `text_area.width == 0 || text_area.height == 0` 时 `cursor_cell()` 仍返回 `Some((0, 0))`，把硬件光标绘制到分割线或底边框上。
- **修复状态**：已修复。

### P2-6：`stop_active_selection_drags()` 漏清理 Docs 预览拖选、`docs_search_drag` 与树搜索框空选区锚点
- **关键点**：`src/app/update/selection/mod.rs:217-287`
- **错误原因**：漏掉 `docs_search_drag`、`docs.finish_preview_selection()` 与 `docs_panel.search` 空选区重置，导致 `Esc` 或紧凑布局切换时预览拖拽状态残留。
- **修复状态**：已修复。

### P2-7：编辑后立刻切回树视图再返回同一文档出现假性未保存红点（`editor_stash` 未同步已落库态）
- **关键点**：`src/app/update/docs/mod.rs:62-66`、`src/app/update/docs/save.rs:72-74`、`src/app/update/docs/items.rs:23-28`
- **错误原因**：暂存时落库回执尚未到达（`is_saved == false`），落库完成后因 `editing == None` 未同步清理 `editor_stash` 的脏状态，再次恢复后误亮红点。
- **修复状态**：已修复。

### P2-8：`DeleteDoc` / `DeleteFolder` / `apply_docs_tree` 缺失文档时的残留状态清理不完整
- **关键点**：`src/app/update/docs/items.rs:133-185`、`src/app/update/docs/mod.rs:150-163`
- **错误原因**：删除或外部失效解绑当前编辑文档时未清理 `state.selection`（归属 `state.docs.id()`）、未重置 `prompt_resize_pending`、未清理已删除文档的 `editor_stash` 与子树 `pending_saves`，且 `removed_with_folder` 重复实现了无环守卫的遍历。
- **修复状态**：已修复。

### P2-9：`mark_doc_persisted()` 未按 `revision` 门控就覆盖 `item.content` 并清除 `pending_saves`
- **关键点**：`src/app/update/docs/save.rs:57-76`
- **错误原因**：正在编辑同一文档且存在更新修订时，旧版 `SaveContent` 回执仍无条件回写 `item.content` 并清掉 `pending`，可能造成短暂的旧正文闪烁与保护丢失。
- **修复状态**：已修复。

### P2-10：`slash_confirm()` 写入 `SlashInsertion::Raw(body)` 未经 `sanitize()`
- **关键点**：`src/app/prompt/panel.rs:440-455`、`src/app/markdown/slash.rs:271`
- **错误原因**：自定义命令文本若含 `\r\n` 或 `\t` 未经过 `super::text::sanitize`，会破坏编辑器单行/制表符展开不变量。
- **修复状态**：已修复。

### P2-11：`split_pane()` 移交焦点至主区时漏调 `state.docs.clear_panel()`
- **关键点**：`src/app/update/menu/mod.rs:883-885`
- **错误原因**：仅调用 `state.prompt.clear_panel()`，在 Docs 处于补全面板或粘贴提案状态时分屏会遗留悬空面板。
- **修复状态**：已修复。

### P2-12：Frontmatter 未转义首尾引号且 `save_docs_command` 存储层未校验空正文
- **关键点**：`src/settings/docs_commands.rs:114, 130-158`
- **错误原因**：`trim_matches('"')` 在保存时原样输出会导致首尾引号往返剥离；`save_docs_command` 未拦截空白正文。
- **修复状态**：已修复。

### P2-13：大小写不敏感文件系统（macOS APFS）下改大小写报错、新建异大小写同名命令静默覆盖
- **关键点**：`src/settings/docs_commands.rs:171-175`、`src/settings/service/docs_commands.rs:142`、`assets/settings_docs.js:259, 293`
- **错误原因**：`rename_docs_command` 使用 `target.exists()` 直接拒绝仅改大小写的重命名；前后端重名检查区分大小写，使新建 `Standup` 在 APFS 上直接覆盖已有 `standup.md`。
- **修复状态**：已修复。

### P2-14：`command/docsMD` 中非法 `.md` 文件解析错误被静默吞没
- **关键点**：`src/settings/service/docs_commands.rs:109`、`src/event/commands.rs:47`
- **错误原因**：所有调用方均丢弃 `list_docs_commands` 返回的 `errors`，既未 `tracing::warn!` 也未向前端反馈。
- **修复状态**：已修复。

### P2-15：`/api/docs-commands` 路由方法码、前缀剥离与保留名错误细节不一致
- **关键点**：`src/settings/service/docs_commands.rs:55-73`
- **错误原因**：对集合路径发 `PUT`/`POST` 返回 `404` 而非 `405`，使用 `trim_start_matches` 而非 `strip_prefix`，且丢弃 `validate_docs_command_name` 的具体拒绝理由。
- **修复状态**：已修复。

### P2-16：`renderDocsCommands()` 缺少 `if (!state)` 守卫，首屏加载完成前闪现 `"0 command(s)"`
- **关键点**：`assets/settings_docs.js:105-123`、`assets/settings.js:1004-1005`
- **错误原因**：`initSettingsView()` 先执行 `refreshSettingsI18n()` 时 `state` 尚为 `null`，直接渲染出空列表与 `0 command(s)` 替换掉了 `Loading…`。
- **修复状态**：已修复。

### P2-17：`deleteDocsCommand()` 在 `await reloadDocsCommands(false)` 之后才隐藏编辑器，存在并发点击覆盖竞态
- **关键点**：`assets/settings_docs.js:318-332`
- **错误原因**：异步刷新期间若用户立刻点击其他命令或 `+ New command`，刷新完成后的无条件 `classList.add('hidden')` 会把刚打开的编辑器强行关闭。
- **修复状态**：已修复。

### P2-18：URL 查询参数书签 `?tab=docs`（位于 `location.search`）不生效
- **关键点**：`assets/web.js:611-617, 686-689, 742-745`、`assets/settings.js:72-73`
- **错误原因**：`settingsTabFromHash()` 只读取 `location.hash` 里的 `?tab=`，未回退读取 `location.search` 的 `tab` 参数。
- **修复状态**：已修复。

### P2-19：`docs/feature/right-panel-docs/{design.md, task.md}` 与实际实现存在全面漂移
- **关键点**：`docs/feature/right-panel-docs/design.md`、`docs/feature/right-panel-docs/task.md`
- **错误原因**：后续追加了 3 层文件夹、`/a/b/c/xxx` 标题路径、Docs `/` 纯 Markdown 命令与 Web 设置页 `Right Panel -> Docs`，但未回写功能文档。
- **修复状态**：已修复（已同步更新 `design.md` 与 `task.md`）。

### P2-20：`docs/standards/project-directory-structure.md` 存在局部漂移
- **关键点**：`docs/standards/project-directory-structure.md:103, 218-226, 230-245`
- **错误原因**：`right_panel/docs/` 仍写 2 层、漏列 `settings/docs_commands.rs`、`service/docs_commands.rs` 与 `assets/settings_docs.js`（以及拆出的 `settings_commands.js`）。
- **修复状态**：已修复。

---

## P3（低优先级防御加固、细节与测试缺口）

1. **P3-1**（已修复）：`folder_subtree_height_tx`（`src/db/docs.rs`）递归增加 `depth_guard > 16` 深度守卫，DB 异常成环返回 `DbError::DepthExceeded`。
2. **P3-2**（已修复）：`DocsTree::doc_path`（`src/app/docs/tree.rs`）`hops > 16` 时返回 `None`，与 `folder_depth` 口径一致。
3. **P3-3**（已修复）：`reload_referenced` 无数据库分支（`src/db/service/workspace.rs`）补同步 `state.docs.sync_referenced_folders(&[])`。
4. **P3-4**（部分修复）：已修复 `paste_cancel()`（`src/app/prompt/paste.rs`）直接回滚快照与清理其余面板；`settle_panels(false)` 保留既有光标移动重算契约（`src/app/prompt/tests.rs` 有明确单测依赖）。
5. **P3-5**（已修复）：Docs 编辑区 `handle_docs_wheel` 在 `Editor` 模式下先拦截 `docs_command_panel_contains`，横向滚轮不再清空选区。
6. **P3-6**（已修复）：`assets/settings_docs.js` 与 `assets/settings.js` 已修复 `saveNew` 失败切回新建表单、不抢占选中态、`reloadDocsCommands` 错误传播不弹假成功 Toast 及 `loadState()` 尾部调用 `refreshActionBars()`。
7. **P3-7**（部分修复）：`DELETE /api/docs-commands/<name>` 已区分 `CommandsError::NotFound`（404）与 IO 错误（500）；`handlers.rs` 路径全局先 `percent_decode` 为全路由既有行为（保留）。
8. **P3-8**（已修复）：`DocsToolbarButton::Save` 列位对齐至 `bar.right() - 1`、`handle_paste_event` 简化为 `if state.docs_focused()`，各文件遗留过时注释已清理。
9. **P3-9**（已修复）：已补齐 `tests/web_assets/glass.rs`、`src/settings/service/tests/page.rs`、`tests/web_i18n.rs`、`src/settings/docs_commands/tests.rs`、`src/settings/service/tests/docs_commands.rs` 与 `src/event/tests/docs.rs` 回归测试。

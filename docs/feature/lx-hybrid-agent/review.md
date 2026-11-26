# lx Hybrid Agent — 代码评审与缺陷清单 (`review.md`)

- **评审范围**：`.worktrees/lx-hybrid-agent` 工作区当前全部新增与修改功能（T7.4 主卡片/External 只读与摘要折叠、T7.5 首页 `Tab` 切模式与 `/resume` 双标签 + DB v40 `entry_mode`、Phase 8 ACP `elicitation/create` Form+URL 与原生权限审批增强及 `TaskTab::External` 就地弹出）。
- **评审维度**：协议与安全边界、运行时并发/防孤儿/生命周期、App 状态机与键鼠/粘贴路由、UI 几何与渲染一致性、文档与规范合规。
- **修复口径**：按 `P0 → P1 → P2 → P3` 顺序逐项修复并补充回归单测；所有生产文件保持 ≤ 1000 行、测试文件 ≤ 1500 行、零 `unwrap()`/`expect()`、全英文 UI 文案。

---

## 总览

| 优先级 | 编号 | 关键点摘要 | 影响范围 | 状态 |
| :---: | :---: | :--- | :--- | :---: |
| **P0** | P0-1 | `ExternalApprovalKind::Url` 按 `y` 吞掉弹窗并永久挂起外部 Agent；外部权限 `y`/`a`/`A` 快捷键旁路原生选项语义 | `src/app/update/chat/approval.rs` | 已修复 |
| **P1** | P1-1 | `TaskTab::External` 弹出 `ask`/`approval` 时，粘贴、`Cmd+C`/`Ctrl+C`/`Cmd+X`、`PageUp`/`PageDown`、`Esc` 清选区优先命中后台列表 | `src/event/input.rs`, `src/app/update/selection/mod.rs` | 已修复 |
| **P1** | P1-2 | URL 校验存在安全盲区：允许 `@` userinfo 欺骗、未验证 IPv6 字面量、未校验 `u16` 端口范围 | `src/chat/hybrid/acp/elicitation.rs` | 已修复 |
| **P1** | P1-3 | `elicitation/create` 表单解析不支持 JSON Schema `type` 数组（如 `["string", "null"]`），未尊重 `required` 可选字段，且空 `properties` 兜底题会强制输入后丢弃 | `src/chat/hybrid/acp/elicitation.rs`, `src/app/state/lx/ask.rs`, `src/app/update/chat/ask.rs`, `src/event/chat/hybrid/elicitation.rs` | 已修复 |
| **P1** | P1-4 | `interrupt` 后在途残余 `PermissionAsked`/`ElicitationAsked` 会生成短暂幽灵卡片并误报后台 Toast | `src/event/chat/hybrid/permission.rs`, `src/event/chat/hybrid/elicitation.rs` | 已修复 |
| **P1** | P1-5 | `TaskPage::is_at_bottom` 用过滤后下标直接索引 `runs`，导致搜索/筛选时「回到底部」控件失准 | `src/app/state/lx/task.rs` | 已修复 |
| **P1** | P1-6 | `TaskTab::External` 详情流缺失代码块 `[❐]` 复制按钮点击命中 | `src/ui/main_content/lx/history_hit.rs` | 已修复 |
| **P1** | P1-7 | 极矮窗格（height ≤ 4）下 `ask` 同时存在 `AskChrome` 与 `tabs` 时选项区高度归零或与底栏重叠 | `src/ui/main_content/lx/ask.rs` | 已修复 |
| **P1** | P1-8 | `CommandItem::Inline` 在窄窗格遇双标签（`[Hybrid] [5m ago]`）时擦空 `label` 甚至整行空白 | `src/ui/widgets/command_panel/items.rs` | 已修复 |
| **P2** | P2-1 | 0 选项自由文本 `AskState` 在空 `Enter`、首行 `Up` 及原生 `Esc` 时退出 `editing` 态，导致光标与粘贴失效 | `src/app/state/lx/ask.rs`, `src/app/update/chat/ask.rs` | 已修复 |
| **P2** | P2-2 | 窗格 resize 时未同步 `lx.ask_queue` 中排队提问的编辑器宽度 | `src/app/update/pane.rs` | 已修复 |
| **P2** | P2-3 | lx 首页 `@` 面板无匹配/扫描中（`mention_visible() && !mention_open()`）或 `Committing` 期间按 `Tab` 会意外切换 `LxEntry` | `src/app/update/pane.rs` | 已修复 |
| **P2** | P2-4 | `/new`、`/resume`、`on_session_deleted`、`new_openclaw_session` 未同步清理 `ask_queue`；`/resume` 重复派发 `Effect::LoadExternalAgents` | `src/app/update/chat/session.rs`, `src/app/update/chat/openclaw/session.rs` | 已修复 |
| **P2** | P2-5 | 主对话或 `TaskTab::External` 上 `approval` 与 `ask` 并存时，`ask` 编辑光标仍在闪烁 | `src/ui/main_content/lx.rs` | 已修复 |
| **P2** | P2-6 | `AskChrome` 来源头过长时无宽度预算让位，右侧排队计数 `1/N` 被静默吞掉 | `src/ui/main_content/lx/ask/render.rs` | 已修复 |
| **P2** | P2-7 | `approval` 上下文行未净化控制字符/换行，且高度略紧时一次性清空所有非强调行（提前丢弃 `URL:`） | `src/ui/main_content/lx/approval.rs` | 已修复 |
| **P2** | P2-8 | `elicitation` 重名 `label` 静默丢弃选项；`handle_cancel_external_agents` 清理 `pending_spawns`/`pending_resumes` 未按 `pane` 过滤；`elicitation/complete` 未清理残余 `url_elicitations` | `src/chat/hybrid/acp/elicitation.rs`, `src/event/chat/hybrid/{mod.rs,stream.rs,lifecycle.rs,spawn_resume.rs,elicitation.rs}` | 已修复 |
| **P3** | P3-1 | `TaskTab::External` 弹出 `approval` 时，底部列表区域未屏蔽鼠标滚轮 | `src/event/mouse/wheel.rs` | 已修复 |
| **P3** | P3-2 | `wait.rs` 中 `wait_any_pause_change` 在接收端 `Err` 移除后未立即返回外层重算 `is_paused` | `src/event/chat/hybrid/wait.rs` | 已修复 |
| **P3** | P3-3 | `chat_bar.rs` 内联硬编码英文外部状态短语；`effects.rs` 注释残留旧键位 `按 x` | `src/ui/main_content/lx/chat_bar.rs`, `src/ui/text/hybrid.rs`, `src/app/effects.rs` | 已修复 |
| **P3** | P3-4 | `design.md` 与 `task.md` 存在多处文档漂移（缺 T7.5 与 DB v40、`[x]` vs `[^d]`、`-32602`、`set_model` 等） | `docs/feature/lx-hybrid-agent/{design.md,task.md}` | 已修复 |

---

## 详细评审发现（按 P0–P3 排序）

### P0 — 严重缺陷（状态悬挂 / 流程阻断）

#### P0-1：`ExternalApprovalKind::Url` 按 `y` 吞掉弹窗并永久挂起外部 Agent；外部权限 `y`/`a`/`A` 快捷键旁路原生选项语义
- **位置**：`src/app/update/chat/approval.rs:51-65, 140-208`、`src/event/chat/hybrid/elicitation.rs:160-178`、`src/event/chat/hybrid/permission.rs:127-136`
- **错误原因**：
  1. `ExternalApprovalKind::Url` 构造时复用 `SandboxApprovalRequest { kind: Escalation, .. }`，但 `approval.rs` 处理 `LxInput::Char('y')` 时仅检查 `matches!(front.request.kind, Escalation | Rule)`，未检查 `front.external.is_none()`。用户在 URL 确认卡片按 `y` 会把条目从 `lx.approvals` 弹出并推入 `Effect::AnswerApproval { call_id: "exturl:...", decision: Once }`；事件层 `try_answer_external_approval` 只查 `streams.hybrid.approvals`（不查 `url_elicitations`），导致决策被静默丢弃、浏览器不打开、`PendingExternalUrl.reply` 永久悬挂、外部 Agent 与 `wait` 卡死。
  2. `ExternalApprovalKind::Permission` 固定填入 `prefix_rule: Some(vec![normalized_kind])`，导致 `can_approve_for_session()` 恒为 `true`。即使外部 Agent 未提供 `allow_always`（甚至无任何 `allow_*` 选项，`allow_all_shortcut == false`），按 `a` 仍会强制写入 `session_allowed_kinds`，按 `y` / `A` 仍会 drain 队列并退化回传 `Cancelled`；且队列为 `[Url, Permission]` 时在 URL 弹窗按 `A` 会把背后的 `Permission` 静默放行并开启 `sandbox_allow_all`。
- **修复方案**：
  - `approval.rs` 对 `Char('y' | 'r' | 'a')` 增加 `front.external.is_none()` 守卫（外部卡片底栏仅提示 `↑↓ select · ↵ confirm · esc decline`）；
  - `Char('A')` 仅在 `front.external` 为 `None` 或 `Some(ExternalApprovalKind::Permission { allow_all_shortcut: true, .. })` 时生效；
  - `commit_allow_all` 过滤队列时保留 `ExternalApprovalKind::Url` 与 `ExternalApprovalKind::Permission { allow_all_shortcut: false, .. }`。

---

### P1 — 高优缺陷（功能错误 / 安全盲区 / 交互与布局损坏）

#### P1-1：`TaskTab::External` 就地弹出 `ask`/`approval` 时，粘贴、剪贴板、`PageUp`/`PageDown` 与 `Esc` 清选区优先命中后台列表
- **位置**：`src/event/input.rs:335-359, 466-491, 555-586, 650-671`、`src/app/update/selection/mod.rs:423-436`
- **错误原因**：
  - `handle_paste_event`、`copy_lx_selection`、`cut_lx_selection`、`has_visible_selection` 均将 `pane.lx.task.is_some()` 排在 `approvals`/`ask` 分支之前。因此在 `TaskTab::External` 弹出 `ask`/`approval` 时，粘贴落入被遮挡的 `page.external_search`，`Cmd+C`/`Cmd+X` 不读 `AskEditor` 选区，`Ctrl+C` 因复制返回 `false` 误清整段 `AskEditor` 输入，选中文本按 `Esc` 不先清选区；`handle_key_event` 的 `PageUp`/`PageDown` 也直接滚后台详情区而非 `ask` 列表。
- **修复方案**：
  - 在 `handle_paste_event`、`copy_lx_selection`、`cut_lx_selection`、`has_visible_selection` 中，当 `task.is_none() || is_external_tab()` 时优先路由 `approvals`/`ask`；
  - `input.rs` 中 `TaskTab::External` 的 `PageUp`/`PageDown` 仅在 `pane.lx.approvals.is_empty() && pane.lx.ask.is_none()` 时走详情翻页。

#### P1-2：URL 校验存在安全盲区（`@` userinfo 欺骗、未解析 IPv6 字面量、未校验端口范围）
- **位置**：`src/chat/hybrid/acp/elicitation.rs:312-354`
- **错误原因**：
  - `validate_and_extract_host` 允许 `https://accounts.google.com@evil.com/oauth`、`https://@evil.com`、`https://a@b@evil.com` 通过并交给 `open_browser`；对 `[...]` 仅检查非空未用 `std::net::Ipv6Addr` 校验（`https://[evil.com]/` 可过）；端口仅检查纯数字未校验 `u16` 范围 `1..=65535`（`:0`、`:99999999` 可过）。
- **修复方案**：
  - 严格拒绝包含 `@` userinfo 的 URL（返回 `-32602`）；
  - `[...]` 强制 `ipv6.parse::<std::net::Ipv6Addr>().is_ok()`；
  - 端口强制 `port.parse::<u16>().is_ok_and(|p| p > 0)`。

#### P1-3：`elicitation/create` 表单不支持 JSON Schema `type` 数组、忽略 `required` 可选字段、空 `properties` 兜底题丢弃输入
- **位置**：`src/chat/hybrid/acp/elicitation.rs:96-98, 369-521`、`src/app/state/lx/ask.rs:352-360`、`src/app/update/chat/ask.rs:230-250`、`src/event/chat/hybrid/elicitation.rs:108-120`
- **错误原因**：
  1. `parse_property_kind`/`is_choice_property`/`is_optional_custom_string` 只认 `type` 为字符串，遇到可空类型如 `["boolean", "null"]`、`["array", "null"]`、`["string", "null"]` 时退化为普通 `FreeText` 且无法吸收 `<key>_custom`；
  2. `requestedSchema.required` 未传递到 `AskState`，`all_answered()` 强制所有题目非空，用户无法跳过 Schema 中的可选字段；
  3. 空 `properties` 生成 `property_key: None` 的兜底题却要求非空输入，提交时又直接忽略该输入回传 `{}`。
- **修复方案**：
  - 增加 `schema_primary_type(prop: &Value) -> Option<&str>` 兼容字符串与非 `"null"` 数组类型；
  - 在 `ParsedElicitationForm` 与 `AskState` 增加 `required: Vec<bool>`（原生 `ask_user` 默认全 `true`，不改动 `AskQuestion` 契约）；`all_answered()` 与 `submit_or_warn` 仅强制校验 `is_required(idx)` 的题目；空 `properties` 兜底题置 `required = vec![false]`，允许直接回车空确认回传 `{}`。

#### P1-4：`interrupt` 后在途残余 `PermissionAsked`/`ElicitationAsked` 生成幽灵卡片与误报后台 Toast
- **位置**：`src/event/chat/hybrid/permission.rs:51-59`、`src/event/chat/hybrid/elicitation.rs:61-75`
- **错误原因**：
  - `lifecycle::interrupt` 将 `handle.status` 置 `Idle` 并清空已有弹窗，但不会排空 `event_rx` 中在途的权限/提问事件；随后到达的 `PermissionAsked`/`ElicitationAsked` 未检查 `handle.status == Running`，先推入 UI 与弹出非 `External` 页 Toast，再被下一拍 `sweep_orphans` 摘除。
- **修复方案**：
  - 在 `handle_permission_asked` 与 `handle_elicitation_asked` 入口校验 `handle.status == ExternalAgentStatus::Running`，否则直接回复 `Cancelled` / `Cancel` 并返回 `false`。

#### P1-5：`TaskPage::is_at_bottom` 用过滤后下标直接索引 `runs`，筛选/搜索时「回到底部」控件失准
- **位置**：`src/app/state/lx/task.rs:316-322`
- **错误原因**：`external_window.active` 是过滤视图索引，直接传给 `lx.external_agents.runs.get(...)` 会读错实例。
- **修复方案**：改为 `self.detail_external_index(&lx.external_agents).and_then(|i| lx.external_agents.runs.get(i))`。

#### P1-6：`TaskTab::External` 详情流缺失代码块 `[❐]` 复制按钮命中
- **位置**：`src/ui/main_content/lx/history_hit.rs:371-407`
- **错误原因**：`task_detail_code_copy_at` 仅匹配 `Agents` 与 `Btw`，`External` 落入 `_ => return None`。
- **修复方案**：补齐 `TaskTab::External` 分支，复用 `task::external::selected_run(lx)` 与 `HistorySource::from_external(run)`。

#### P1-7：极矮窗格下 `ask` 同时存在 `AskChrome` 与 `tabs` 时选项区归零或与底栏重叠
- **位置**：`src/ui/main_content/lx/ask.rs:148-178`
- **错误原因**：放置 `header` 与 `tabs` 前未保证为 `options` 至少留出 1 行，且 `place_tabs` 未在 `y < footer_y` 守卫下执行，height ≤ 4 时选项区归零或 `tabs` 覆盖底栏。
- **修复方案**：仅在 `footer_y.saturating_sub(y)` 足够同时容纳 `header` +（若需）`tabs` + 至少 1 行 `options` 时放置 `header`；放置 `tabs` 前校验 `y + 1 < footer_y`（否则先降级省略 `header`/`tabs` 保选项可见）。

#### P1-8：`CommandItem::Inline` 窄窗格遇双标签（`[Hybrid] [5m ago]`）时擦空 `label` 甚至整行空白
- **位置**：`src/ui/widgets/command_panel/items.rs:194-247`
- **错误原因**：`Inline` 扣除 `tag_width + 1` 时未给 `label` 预留最小列宽，`available <= 20` 时 `label` 截为空串、同时 `tag` 也放不下，整行仅余 `❯`。
- **修复方案**：参照 `Stacked` 为 `Inline` 预留最小 `label` 宽度（如 4 列），空间不足时优先放弃绘制 `tag`，将全宽留给 `label`。

---

### P2 — 中优缺陷（边界态 / 状态一致性 / 渲染细节）

#### P2-1：0 选项自由文本 `AskState` 在空 `Enter`、首行 `Up` 及原生 `Esc` 时退出 `editing` 态
- **位置**：`src/app/state/lx/ask.rs:307-333`、`src/app/update/chat/ask.rs:309-355, 418-444`
- **错误原因**：0 选项题本无普通选项行，但空文本回车、首行按 `Up` 或原生单题按 `Esc` 均会把 `editing` 置为 `false`，导致光标消失、点击与粘贴失效。
- **修复方案**：对 `options.is_empty()` 题目：必填题空回车保持 `editing = true` 并弹 `ASK_TOAST_ANSWER_REQUIRED`（可选题直接提交/进下一题）；首行 `Up` 不退出编辑态；单题自由文本 `Esc` 统一走 `cancel_or_escape`。

#### P2-2：窗格 resize 时未同步 `lx.ask_queue` 中排队提问的编辑器宽度
- **位置**：`src/app/update/pane.rs:909-912, 967-970`
- **错误原因**：只对当前 `pane.lx.ask` 调用了 `resize_editor`，未更新 `pane.lx.ask_queue`，提升后仍按旧宽折行。
- **修复方案**：在 `resize_standalone_lx` 与 `resize_panes` 同步遍历 `&mut pane.lx.ask_queue` 调用 `resize_editor`。

#### P2-3：lx 首页 `@` 面板无匹配/扫描中或 `Committing` 期间按 `Tab` 意外切换 `LxEntry`
- **位置**：`src/app/update/pane.rs:313-373, 635-645`
- **错误原因**：`mention_visible() && !mention_open()` 时 `Tab` 未被消费而落入首页模式切换；`Lx::is_home()` 也未排除 `chat.request.is_busy()`。
- **修复方案**：首页 `Tab` 守卫增加 `!target.lx.mention_visible() && !target.lx.chat.request.is_busy()`，并在 `mention_visible()` 时消费 `Tab` 不穿透。

#### P2-4：会话重置/切换/删除未同步清理 `ask_queue`；`/resume` 重复派发 `Effect::LoadExternalAgents`
- **位置**：`src/app/update/chat/session.rs:95-119, 373-401, 470-483, 577-592`、`src/app/update/chat/openclaw/session.rs:298-300`
- **错误原因**：`new_session` / `on_session_loaded_full` / `on_session_deleted` / `new_openclaw_session` 未调用 `clear_all_asks()`；`on_session_loaded_full` 无条件推 `LoadExternalAgents`，与 `chat_load.rs:175-180` 重复。
- **修复方案**：四处统一调用 `target.lx.clear_all_asks()`，并移除 `on_session_loaded_full` 的冗余 `LoadExternalAgents` 入队（统一由 `chat_load.rs` 按 `target_entry.is_hybrid()` 派发）。

#### P2-5：`approval` 与 `ask` 并存时，`ask` 编辑光标仍在闪烁
- **位置**：`src/ui/main_content/lx.rs:423-425, 537-539`
- **错误原因**：`approval::visible(lx)` 为 `true` 时未屏蔽传给 `ask::draw` 的 `focused`。
- **修复方案**：两处改为 `focused && !approval::visible(lx)`。

#### P2-6：`AskChrome` 来源头过长时吞掉右侧 `1/N` 排队计数
- **位置**：`src/ui/main_content/lx/ask/render.rs:64-85`
- **错误原因**：先用全宽绘制 `source`，剩余宽度不足时放弃绘制 `1/N`。
- **修复方案**：`chrome.total > 1` 时先扣 `counter.width() + 1` 再截断 `source`，保证排队计数始终显示。

#### P2-7：`approval` 上下文行未净化控制字符/换行，且高度略紧时一次性清空所有非强调行
- **位置**：`src/ui/main_content/lx/approval.rs:175-188, 220-238, 299-312`
- **错误原因**：多行文本或 `\t`/控制字符直接进入单行 `PanelContextLine`；`above < min_with_context` 时直接清掉全部非强调行，导致 `ExternalUrl` 仅缺 1 行空间就丢掉 `URL:`。
- **修复方案**：增加单行净化辅助函数（压缩 `\r`/`\n`/`\t`/控制字符为空格）；高度紧张时按可用行数从尾部逐行移除低优先级非强调行（先弃 `cwd`，再弃 `Message`/`Description`，最后弃 `URL`，保留 `Host`）。

#### P2-8：`elicitation` 重名 `label` 静默丢弃选项；`pending_spawns`/`pending_resumes` 清理未按 `pane` 过滤；`elicitation/complete` 未清残余 URL 确认
- **位置**：`src/chat/hybrid/acp/elicitation.rs:528-578`、`src/event/chat/hybrid/{mod.rs,stream.rs,lifecycle.rs,spawn_resume.rs,elicitation.rs}`
- **错误原因**：
  1. `extract_choice_options` 对重名 `label` 直接 `continue` 丢弃；
  2. `pending_spawns`/`pending_resumes` 未记录 `PaneId`，按 `pane` 取消时会跨窗格误清同会话请求；
  3. `handle_elicitation_completed` 只追加 transcript notice，未清理同 `elicitation_id` 残余挂起项。
- **修复方案**：
  1. 重名 `label` 附加去重后缀（如 `label (2)`）保留全部选项；
  2. `pending_spawns`/`pending_resumes` 存储 `(PaneId, String)` 并在 `handle_cancel_external_agents` 按 `pane` 过滤；
  3. `handle_elicitation_completed` 同步移除同 `elicitation_id` 的残余 `url_elicitations` 与 `pane.lx.approvals` 项并刷新 `waiting_interaction`。

---

### P3 — 低优健壮性与文档同步

#### P3-1：`TaskTab::External` 弹出 `approval` 时底部列表未屏蔽鼠标滚轮
- **位置**：`src/event/mouse/wheel.rs:764`
- **修复方案**：过滤条件改为 `!ui::main_content::lx::external_popup_active(&target.lx)`。

#### P3-2：`wait.rs` 中 `wait_any_pause_change` 在接收端 `Err` 移除后未立即返回外层重算 `is_paused`
- **位置**：`src/event/chat/hybrid/wait.rs:454-456`
- **修复方案**：`paused_rxs.swap_remove(idx)` 后立即 `return true`。

#### P3-3：`chat_bar.rs` 硬编码外部状态短语与 `effects.rs` 过期键位注释
- **位置**：`src/ui/main_content/lx/chat_bar.rs:253-262`、`src/ui/text/hybrid.rs`、`src/app/effects.rs:318`
- **修复方案**：提取英文短语常量到 `src/ui/text/hybrid.rs` 并更新 `effects.rs` 注释 `按 x` → `按 ^d`。

#### P3-4：`design.md` 与 `task.md` 文档漂移同步
- **位置**：`docs/feature/lx-hybrid-agent/design.md`、`docs/feature/lx-hybrid-agent/task.md`
- **修复方案**：补齐 T7.5（首页 `Tab` 切 4 模式、`/resume` `[Native]/[Hybrid]` 双标签、DB v40 `agent_session.entry_mode`）、修正 `SCHEMA_VERSION = 40`、`[^d stop]`、8 动作 `set_model`、无效 URL 返回 `-32602`、`waiting_interaction` 展示范围及 Phase 8 实际文件/效应清单。

---

## 修复验证记录

- **代码格式与静态检查**：`cargo fmt --check` 通过，`cargo clippy --all-targets -- -D warnings` 0 errors，`git diff --check` 零空白告警。
- **针对性回归单测全绿**（15 个套件，共 282 passed）：
  - `chat::hybrid::acp`（15 passed，含 URL `@`/IPv6/端口安全校验、可空 `type` 数组、`required`、重名选项去重）
  - `event::chat::hybrid`（20 passed，含非运行态在途请求拦截、`elicitation/complete` 清理残余 URL、窗格隔离取消、原生 `allow_always` 与 `wait` 超时暂停）
  - `app::state::lx::ask`（23 passed）、`app::update::chat::tests::approval`（26 passed，含 P0-1 外部权限与 URL 快捷键守卫）、`app::update::chat::tests::ask`（47 passed，含可选字段与 0 选项自由文本交互）
  - `app::update::chat::tests::hybrid`（16 passed，含 `is_at_bottom` 过滤下标、`ask_queue` resize 同步、首页 `Tab` 守卫）、`app::update::chat::tests::session`（8 passed，含 `ask_queue` 清理与 `LoadExternalAgents` 去重）、`app::update::selection`（14 passed）
  - `event::tests::focus_and_paste`（27 passed，含 `TaskTab::External` 弹窗粘贴/复制/剪切/翻页/`Esc` 优先级）
  - `external_popup`（13 passed，含极矮 `ask` 布局、双弹窗光标屏蔽、长来源头 `1/N`、审批控制字符净化与尾部渐进裁剪）、`external_list`（16 passed）、`ui::main_content::lx::history_hit`（12 passed，含 External 代码块 `[❐]` 复制命中）、`ui::widgets::command_panel`（32 passed，含窄窗格 `Inline` 双标签名称保底）、`resume_tests`（12 passed）
  - `real_opencode_acp_smoke`（1 passed, 3.28s）
- **规范核查**：全部 102 个变更 `.rs` 文件中，生产文件 > 1000 行 **0** 个（最高 998 行），测试文件 > 1500 行 **0** 个；修改的生产代码零 `unwrap()`/`expect()`，全英文 UI 文案。

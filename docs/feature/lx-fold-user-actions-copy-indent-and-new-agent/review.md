# 代码审查报告（Review）

> 分支：`lx-fold-user-actions-copy-indent-and-new-agent`（基线 `dev` @ `a38c37e8`）
> 审查范围：T1–T6 全部提交（`d8ac7836`、`41816835`、`43039dcb`、`af030965`、`1c51359b`、`e77d9547`、`344d1c8a`）及工作区未提交的 MCP `1 <server> call` / `N <server> calls` 变更
> 审查方式：3 路并行 `explore` 只读静态审查（T1/T2+文档、T3 大折叠、T4/T5 复制与用户消息操作）
> 优先级定义：
> - **P0**：阻塞测试全绿、或导致用户数据/草稿丢失
> - **P1**：核心交互失效、渲染/复制丢字、内置指南误导、设计文档严重漂移
> - **P2**：缓存失效隐患、边界行为错误、规范文档自相矛盾、死代码残留
> - **P3**：局部一致性、极窄屏噪声、过期注释清理

---

## P0（必须立即修复）

### P0-1：`ToolSummary` 重构破坏 3 处模块外回归测试，阻塞全量测试通过
- **关键点**：`344d1c8a` 将 `change_directory` 纳入大折叠并将摘要文案改为 `opencode-v2` 风格单调计数，但只更新了 `tool_summary` 与 `queries` 自身测试，遗漏了 3 处跨模块测试断言。
- **位置与错误原因**：
  1. `src/ui/main_content/lx/history/tool/tests/cwd_cards.rs:313`：仍断言 `assert!(!is_summary_collapsible_tool_name("change_directory"))`，与 B1 规则冲突。
  2. `src/ui/main_content/lx/tests/hook_events.rs:483, 485, 594, 600`：仍断言旧文案 `"» Read 1 file · 1 hook"`、`"» Read 1 file, ran 1 shell command · 4 hooks"`。
  3. `src/ui/main_content/lx/task/tests/external_list.rs:187, 191, 245, 804, 900`：仍断言旧文案 `"» Thought for 1.1s, ran 1 shell command"`、`"» Read 1 file"`、`"» Thought for 1.1s, ran 3 shell commands"`。
- **修复方向**：同步更新上述 3 处测试断言与 B1 / 新计数口径对齐。

### P0-2：Automation 会话 `Fork from here` 缺少忙碌拦截，且在 RPC 完成前破坏性清空用户草稿
- **关键点**：`fork_from_message` 在 `is_automation` 分支直接转交 `fork_openclaw_session`，既绕过了忙碌/运行中 shell 拦截，又在 RPC 返回前提前清空输入框，RPC 失败时导致用户草稿永久丢失。
- **位置与错误原因**：
  - `src/app/update/chat/fork.rs:140-151`：原生路径在 `fork.rs:169-183` 检查 `request.is_busy() || has_running_shell()`，Automation 分支提前 return 跳过了该检查。
  - `src/app/update/chat/openclaw/session.rs:715-719`：在派发 `Effect::OpenClawForkSession` 前即调用 `target.lx.clear()`。
  - `src/app/update/chat/openclaw/rpc_results.rs:811-812`：RPC 失败仅清除 `pending_fork_refill`，未恢复被清空的草稿。
- **修复方向**：在 `fork_openclaw_session` 入口补齐忙碌/运行中 shell 检查；保留原草稿直到 `sessions.fork` 成功回执（`rpc_results.rs` 成功路径）再执行 `clear()` 与 refill。

---

## P1（高优先级功能与文档缺陷）

### P1-1：窄屏下用户消息首行（`content_width == 7`）双宽字符（CJK）静默丢失
- **关键点**：用户消息首行给 `[c]` 按钮预留 4 列后，在 `content_width == 7` 时正文仅剩 1 列可用宽度，导致双宽 CJK 字符被折进首行却在绘制时被 `put_clipped` 整字截断丢弃（渲染空白且复制丢失）。
- **位置与错误原因**：
  - `src/ui/main_content/lx/history/rows.rs:128-154`：`user_first_line_layout(7)` 返回 `(first_avail = 1, btn_col = Some(4))`。
  - `src/ui/main_content/lx/history/paint.rs:671-676, 739-745` & `grid.rs:274-276`：`cx + 2 > right` 触发 `break` 丢弃字符。
- **修复方向**：`user_first_line_layout` 要求首行正文至少保留 2 列（即 `avail >= reserve + 2`，`content_width >= 8`）才展示 `[c]`，否则自动隐藏按钮（仍可通过右键/点击打开菜单复制）。

### P1-2：左键单击用户消息立即弹出菜单，导致双击选词 / 三击选行在用户消息正文上失效
- **关键点**：`press/lx.rs:522-545` 特意为 `CardTarget::UserAction` 保留了 `clicks >= 2` 的双击选词/三击选行路径，但第 1 次点击松开时 `drag.rs:969-986` 立即打开 `Overlay::Menu`，第 2 次点击被浮层截获关闭或误点菜单项，双击/三击永远无法触发。
- **位置与错误原因**：
  - `src/event/mouse/press/lx.rs:521-548`
  - `src/event/mouse/drag.rs:969-986`
- **修复方向**：评估最小无副作用方案——在 `Overlay::Menu` 为 `OverlayTarget::LxUserMessage` 且双击间隔内同一坐标再次按下时，或调整双击检测与菜单触发策略，确保双击选词/三击选行可用，或将菜单入口收敛为右键 + 显式交互（见修复实现与测试验证）。

### P1-3：内置 `lx-guide` 系统技能文档仍记载已删除的 `Ctrl+O` 与 `Alt+↑/↓`
- **关键点**：该文档通过编译嵌入二进制，直接给模型和用户提供错误的操作指引。
- **位置与错误原因**：
  - `src/skills/assets/lx-guide/references/commands-and-mentions.md:114`：仍写有 `Ctrl+O opens the background task panel... Alt+↑ / Alt+↓ select adjacent tool cards.`。
- **修复方向**：更新该行说明，明确卡片与摘要组由鼠标点击折展、后台任务面板由末行按 `↓` 或点击运行卡片进入、Automation 模式下 `Alt+↑` 用于拉回排队消息。

### P1-4：Feature 目录 `design.md` 与 `task.md` 严重落后于最终实现
- **关键点**：两份文档仍停留在 `Plan Mode` 草案，未反映 `344d1c8a` 对 T3 的重大演进（移除动态 Hint、改为 `opencode-v2` 单调计数、MCP 采用 `1 <server> call` / `N <server> calls`、B1 折叠范围扩展）及 T5 的 `[c]` 按钮与真实符号名。
- **位置**：
  - `docs/feature/lx-fold-user-actions-copy-indent-and-new-agent/design.md`
  - `docs/feature/lx-fold-user-actions-copy-indent-and-new-agent/task.md`
- **修复方向**：同步更新 `design.md` 与 `task.md` 至当前已实现口径，标注各任务状态与演进决策。

---

## P2（中优先级：缓存、边界行为、规范与死代码）

### P2-1：`tool_summary_header_signature` 漏哈希 `is_attached_tool_hook`，且保留已废弃的思考时间戳哈希
- **关键点**：
  1. `collect_stats` 按 `message.is_attached_tool_hook(event)` 过滤内联 Hook，但 `tool_summary_header_signature` 未哈希该布尔值；若后续在 `end` 之后追加了匹配的 `Tool`，Hook 从独立变为附着，摘要行高可能收缩而缓存 `BlockPaint::Legacy.rows` 未失效。
  2. `344d1c8a` 移除思考时长展示后，`part.started_at_ms` / `part.ended_at_ms` 不再影响大折叠标题，但签名仍对二者求哈希导致无意义缓存失效。
- **位置**：`src/ui/main_content/lx/history/cache/signature.rs:530-533, 553-559`、`src/ui/main_content/lx/history/tests/tool_summary/streaming.rs:567-580`。
- **修复方向**：在 `Hook` 分支加入 `u8::from(message.is_attached_tool_hook(event))`；移除已完成思考的起止时间戳哈希并同步对应测试。

### P2-2：嵌套 `lx` 的 `OSC 777;lx-rc` 多矩形透传区未剔除顶部置顶行，且解析端无上限保护
- **关键点**：
  1. `visible_user_message_rects` 未排除被 `view.sticky` / `view.sticky_summary` 覆盖的顶部行，导致嵌套 `lx` 中右键置顶行被透传进子 `lx` 后被静默吞掉，而不是落到外层窗格菜单。
  2. `terminal/mod.rs:100-112` 解析 `OSC 777;lx-rc` 时未对矩形数量设上限，异常子进程可造成无界分配与线性扫描退化。
- **位置**：`src/ui/main_content/lx/history_hit.rs:526-568`、`src/terminal/mod.rs:100-112`。
- **修复方向**：在 `visible_user_message_rects` 裁剪掉置顶覆盖行；在 `terminal/mod.rs` 为多矩形列表设置上限（如 `MAX_LX_RIGHT_CLICK_ZONES = 64`）。

### P2-3：MCP 资源工具省略 `server` 时输出不自然的 `"1 all servers call"`
- **关键点**：`McpToolDetailView::from_arguments` 在未传 `server` 时填入 `"all servers"`，`summary_mcp_count_label` 拼出 `"1 all servers call"` / `"2 all servers calls"`。
- **位置**：`src/ui/main_content/lx/history/tool_summary.rs:75-89`、`src/ui/text/agent.rs:289-292`。
- **修复方向**：在 `mcp_server_name` 中将 `"all servers"` 归一化为 `"mcp"`，统一呈现为 `1 mcp call` / `2 mcp calls` / `Calling mcp…`。

### P2-4：`copy_text` 中 `started_at_content_min` 在宽字符对齐前判断，导致双宽字符右半格起选跳过软换行合并
- **关键点**：从软换行续行首字符（双宽 CJK）右半格起选时，`align_wide_char_cols` 会向左扩到 `content_min_col` 包含完整字符，但 `started_at_content_min` 仍为 `false`，导致未拼接到上一行。
- **位置**：`src/ui/main_content/lx/selection.rs:660-677`。
- **修复方向**：改用对齐后的 `clamped_col0 == meta.content_min_col`。

### P2-5：`tool_summary::draw_header` 对全部续行写死 `SoftWrapJoin::Space`
- **关键点**：长无空格词（长服务名/工具名/CJK）硬折行到第 2/3 行时，复制会多插一个空格。
- **位置**：`src/ui/main_content/lx/history/tool_summary.rs:881-891`、`wrap_summary`。
- **修复方向**：在 `SummaryLine` 增加 `soft_wrap: SoftWrapJoin` 字段，在 `wrap_summary` 区分词边界折行（`Space`）与硬切折行（`Direct`）。

### P2-6：规范文档残留已移除的 `Ctrl+O` / `^o` 口径，与新规范自相矛盾
- **位置**：
  - `docs/standards/tui-design-requirements.md:127`（仍写 `` `^o` / 光标在正文末尾按 `↓` ``，与第 129 行矛盾）
  - `docs/standards/lx-message-block-display.md:159, 567`（仍残留 `Ctrl+O` / `^o` 语义描述）
- **修复方向**：清理上述三处过期描述，统一为鼠标点击折展 + 末行 `↓`/点击打开任务面板。

### P2-7：无生产调用方的死代码未彻底删除
- **位置**：
  - `src/app/state/lx/chat/queries.rs:318-350`：`#[cfg(test)] pub fn tool_hidden_by_collapsed_summary`（仅被自身单测调用）
  - `src/ui/text/agent.rs:319-332`：`pub fn capitalize_ascii_sentence`（`344d1c8a` 后无生产调用方，仅被自身单测调用）
- **修复方向**：删除这两个死函数及其专属无用测试，贯彻最小代码原则。

---

## P3（低优先级：一致性、极窄屏打磨与注释清理）

### P3-1：`draw_assistant_ref_lines` 漏写 `GridRowMeta`
- **位置**：`src/ui/main_content/lx/history/paint.rs:885-961`
- **根因**：`draw_ref_lines` 已设置 `content_min_col = conn_cols`，但 `draw_assistant_ref_lines` 漏设，复制助手生成图片附件行仍带出树前缀。
- **修复方向**：补充 `grid.set_row_content_min(row_y, conn_cols)`。

### P3-2：`New agent` 弹窗 `display_command` 空串与 `remain == 2` 极窄噪声
- **位置**：`src/ui/overlay/new_agent.rs:263-268, 321-331`
- **根因**：空白 `command` 仍追加空格 Span；`remain == 2` 时渲染无意义的 `" …"`。
- **修复方向**：`display_command` 过滤 `trim().is_empty()`；仅当 `remain >= 3`（或完整 `raw_cmd` 宽 == 1）时渲染右侧命令。

### P3-3：`user_copy_at_source` 与 `edit_user_message_in_input` 防御一致性
- **位置**：`src/ui/main_content/lx/history_hit.rs:451-454`、`src/app/update/chat/user_actions.rs:11-39, 69-116`
- **根因**：`user_copy_at_source` 未显式校验 `m.role == "user"`；`Edit in input` 未过滤非普通聊天类用户消息（如 `build_approved` / `async_answer`）。
- **修复方向**：补充 `m.role == "user"` 校验，对非普通聊天消息在菜单中裁剪 `Edit in input`。

### P3-4：源码与测试中残留过期注释
- **位置**：
  - `[❐]` 残留：`src/ui/main_content/lx/history/rows.rs:121,125,127,142`、`src/ui/main_content/lx/history_hit.rs:415`
  - `selected_tool` / `^o` 残留：`src/app/state/lx/chat.rs:549`、`src/app/update/chat/viewport.rs:362`、`src/ui/main_content/lx/history/tool.rs:119`、`src/input/tests/process_keys.rs:1,3-4`、`src/app/update/chat/tests/compact.rs:789`、`src/ui/main_content/lx/tests/open_entry.rs:5`
  - 大折叠旧注释残留：`src/ui/main_content/lx/history/tool_summary.rs:35,42-43`、`src/ui/main_content/lx/history/cache/signature.rs:507`、`src/ui/text/agent.rs:232`
- **修复方向**：随修复提交一并清理。

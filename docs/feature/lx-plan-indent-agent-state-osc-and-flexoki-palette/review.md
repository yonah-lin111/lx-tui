# Code Review — `lx-plan-indent-agent-state-osc-and-flexoki-palette`

> 审查范围：`dev...HEAD`（共 10 个提交），由 3 路并行只读 `explore` 审查（Domain 1 `Plan` 缩进与文档规范、Domain 2 `OSC 777;lx-state` 与状态机、Domain 3 `H1-Soft` 色板与 Markdown 渲染）逐行核验后按严重度汇总。
> 排序规则：严格按 `P0 → P1 → P2 → P3` 排序，先修状态卡死/渲染缺陷与规范矛盾，再修边界遗漏、行数红线与测试覆盖，最后清理命名与注释一致度。
> **修复状态：P0–P3 全部 13 项（0 P0、6 P1、4 P2、3 P3）已全部修复并验证清零，且已随合并提交 `66994de1` 合入 `dev`**（`cargo fmt --check` 0 diff、`cargo clippy --all-targets -- -D warnings` 0 errors、受影响单元测试 2,542 passed / 0 failed、两套 PTY E2E 5/5 + 8/8 passed、44 个改动生产文件均 ≤ 1000 行、两套 E2E 文件均 ≤ 1500 行）。

---

## P0 — 严重缺陷（崩溃 / 数据损坏 / 跨会话误杀）

- **无 P0 项**：本次全部改动不涉及数据库迁移、跨进程恢复锁或写盘逻辑；全部生产文件零新增 `unwrap()`/`expect()`。

---

## P1 — 功能缺口、状态卡死、渲染缺陷与规范自相矛盾

### P1-1：`should_poll_inactive_pane` 遗漏 `Blocked` 及已识别存活窗格，后台标签页阻塞或退出回 shell 后状态永久卡死

- **位置**：`src/event/session.rs:208-215`
- **关键点**：
  - `should_poll_inactive_pane` 仅在 `restoring_agent.is_some()`、`pane.agent.state == Working` 或 `pane.terminal.lx_agent_state() == Some(Working)` 时轮询非激活标签页。
  - 若后台标签页上的 Agent 处于 `AgentState::Blocked`（例如 `lx` 挂起 `ask` / 审批，或外部 CLI 等待确认）后在后台退出回 shell 或解除阻塞，`poll_active_agents_with_tracker` 会跳过该窗格，左侧 `Agents` 列表会永久停留在黄点 `Blocked` 直到切回该标签页。
- **错误原因**：
  - 筛选条件只覆盖 `Working`，未包含 `Blocked` 与存活已识别 Agent 窗格（`pane.agent.is_some()`）及 `lx_agent_state() == Some(Blocked)`。
- **修复方案**：
  - 将 `should_poll_inactive_pane` 扩展为保留所有 `pane.restoring_agent.is_some() || pane.agent.is_some() || pane.terminal.lx_agent_state().is_some()`（使后台任意存活/阻塞/工作态窗格退出回 shell 时都能及时清理），并补充 `src/event/session/tests.rs` 回归测试。

### P1-2：`feed_pane` 忽略 `OSC 777;lx-state;none` 且 `Terminal::feed` 同帧退出备用屏会抹掉清除事件

- **位置**：
  - `src/app/update/pane/runtime.rs:40-48`
  - `src/terminal/mod.rs:415-430`
  - `src/event/standalone.rs:530` & `src/main.rs:156`
- **关键点**：
  - 嵌套 `lx` 退出时，`standalone.rs` 发送 `\x1b]777;lx-state;none\x07`，紧接着 `tui.restore()` 发送 `\x1b[?1049l` 离开备用屏，两条序列常合并在同一 PTY 字节块中到达。
  - `Terminal::feed` 在 `!ALT_SCREEN` 时将 `self.lx_agent_state_update` 直接抹为 `None`，且 `feed_pane` 仅匹配 `Some(Some(next_state))`、直接丢弃 `Some(None)`，导致 `pane.agent.state` 无法立即从 `Working`/`Blocked` 回退。
- **错误原因**：
  - `Terminal::feed` 未在清零 `lx_agent_state` 时保留清除通知；`feed_pane` 缺少 `Some(None)` 回退仲裁分支。
- **修复方案**：
  - 在 `Terminal::feed` 中，当 `!ALT_SCREEN` 触发清零且此前存在 `lx_agent_state`（或本轮已收到 `lx-state` 更新）时，置 `self.lx_agent_state_update = Some(None)`；
  - 在 `feed_pane` 中显式处理 `Some(None)`：对 `is_running_lx` 窗格立即回退至 `arbitrate_state(AgentKind::Lx, &pane.terminal.tail_lines(STATE_TAIL_LINES))`（并在从 `Working` 离开时刷新 `agent_last_working_at`）；补充同 chunk `lx-state;none + CSI ?1049l` 单测。

### P1-3：`Lx::agent_state()` 遗漏 `web_report`、子 Agent 详情 `/compact` 与同步 `hooks`

- **位置**：
  - `src/app/state/lx.rs:583-611`
  - 对照 `src/app/state/compact.rs:108-129`（`has_streaming_lx`）与 `src/app/state/lx/detail.rs:85-87`（`any_detail_compacting`）
- **关键点**：
  - AI Web `/report` 生成报告期间（`web_report.is_some()`）、空闲子 Agent 详情页执行 `/compact` 期间（`any_detail_compacting()`）以及 `RequestState::Idle` 期间运行可见同步 Hook（`hooks.has_visible_live_runs()`）时，`has_streaming_lx` 判定为活跃，而 `Lx::agent_state()` 误报 `Idle`。
- **错误原因**：
  - `Lx::agent_state()` 仅检查了主会话 `compact` 与 `btw.has_active_work()`，未对齐 `has_streaming_lx` 的完整活跃源集合。
- **修复方案**：
  - 将 `Lx::agent_state()` 抽离至独立子模块 `src/app/state/lx/status.rs`（同步解救 `lx.rs` 997 行逼近红线问题），在 `Working` 分支补入 `self.web_report.is_some() || self.any_detail_compacting() || self.hooks.has_visible_live_runs()`，并补全单测。

### P1-4：`push_nested_spans` 用粗体前景色覆写嵌套超链接蓝，并在引用块内进一步退化为引用灰

- **位置**：`src/ui/markdown_render/inline.rs:410-419`（联动 `:121-132`）
- **关键点**：
  - `**[link](https://example.com)**`、`***[link](https://example.com)***` 渲染时，链接文字丢失 `#60a5fa` 链接蓝变成 `#f5f8fc` 粗体白；
  - 在引用块 `> **bold [link](https://example.com)**` 中，因链接 `fg` 已被改成 `strong_fg`，随后 `build_spans_and_links` 命中 `span.style.fg == strong_fg`，进一步把链接覆盖为引用灰 `#9aa6ba`。
- **错误原因**：
  - `push_nested_spans` 仅判断 `outer_style.fg == body.fg`，当 `outer_style` 为粗体（`#f5f8fc != #dce2ec`）时直接对带链接蓝的 `child.style` 执行 `child.style.patch(outer_style)`，覆写了子段语义前景色。
- **修复方案**：
  - 在 `push_nested_spans` 中改为：仅当 `child.style.fg == body.fg` 时用 `child.style.patch(outer_style)` 覆写前景色，其余已携带语义前景色的子段（链接、URL 等）仅执行 `child.style.add_modifier(outer_style.add_modifier)`，并补全单测与 E2E 校验。

### P1-5：项目规范 `tui-design-requirements.md` 与 `lx-message-block-display.md` 内部新旧配色自相矛盾

- **位置**：
  - `docs/standards/tui-design-requirements.md:127, 141, 145, 149`
  - `docs/standards/lx-message-block-display.md:615`
- **关键点**：
  - `tui-design-requirements.md` 第 55–57 行已更新为 `H1-Soft`（`crisp_slate` + 柔化步骤色），但下方第 127/141/145/149 行仍残留 `Indexed 182/218`、`Indexed 42/208`、`终端默认前景`、`style::accent()` 等旧文案；
  - `lx-message-block-display.md` 第 615 行仍写思考块为 `182/218`，与第 43 行冲突。
- **错误原因**：
  - 多次配色迭代时仅更新了顶部总则，未同步搜索清理文末章节的重复描述。
- **修复方案**：
  - 统一修订上述行至终版 `H1-Soft` 口径，并在 `tui-design-requirements.md` 补充 `Plan` 卡片 4 列悬挂缩进规则简述。

### P1-6：特性文档 `design.md` / `task.md` / `verification.md` 主体仍停留在 Flexoki V2 / S1，与终版 `H1-Soft` 不一致

- **位置**：
  - `docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/design.md`
  - `docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/task.md`
  - `docs/feature/lx-plan-indent-agent-state-osc-and-flexoki-palette/verification.md`
- **关键点**：
  - 三份文档正文（标题、决策表、代码示例、Token 表、V4/V7 期望色值）仍写 `Flexoki Dark V2` / `#cecdc3` / `mod flexoki_dark` / `Indexed(42)` / `Indexed(208)`，仅在末尾追加 §4.3.5 / Phase 6 / V10；同时存在函数名（`wrap_step_lines`）、调用链、改动文件数（19 vs 33+）、行数统计与提交列表滞后问题。
- **错误原因**：
  - 配色历经 `Flexoki V2 → S1 → H1 → H5 → H1-Soft` 多次迭代，只采用文末追加方式未回写前文口径。
- **修复方案**：
  - 将三份文档主体全面回写统一为终版 `H1-Soft`，保留演进决策记录，校准全部函数名、文件路径、实测 `wc -l`、改动文件数与完整提交列表。

---

## P2 — 边界缺陷、遗漏迁移、行数红线与测试覆盖缺口

### P2-1：`Plan` `wrap_step_text` 缺少中文避头点（Kinsoku）保护与零宽/ZWJ 组合符顺延

- **位置**：`src/ui/main_content/lx/history/tool/plan.rs:41-114`
- **关键点**：
  - 中文句读与右括号（`、` / `，` / `。` / `；` / `：` / `？` / `！` / `）` / `】` / `》` / `」` / `』`）恰好超出 `max_width` 时会孤立落于续行行首（如 `["更新文档", "、代码"]`）；
  - 宽字符后若紧跟零宽组合符（`\u{200D}` ZWJ、`\u{FE0F}`、`\u{0301}`），`last_break` 落在基字符与组合符之间可能拆断字素簇。
- **错误原因**：
  - `is_cjk_break_after` 对任意宽字符后立即登记断点，未检查下一字符是否为中文避头标点，也未在 `w == 0` 时顺延紧邻断点。
- **修复方案**：
  - 在 `wrap_step_text` 识别 `is_cjk_closing_punct(ch)`（避免在该字符前于前导汉字处切分，回退至更早合法断点或保留完整边界）并在 `w == 0` 时顺延紧贴的 `last_break`，同步补齐单元回归测试。

### P2-2：`lx` 消息块内多处遗漏 `style::text()` / `Style::default()` 未迁至 `style::md_read_body()`

- **位置**：
  - `src/ui/main_content/lx/history/tool/file_diff.rs:422, 453, 655, 683`（上下文代码行与文件头间距）
  - `src/ui/main_content/lx/history/tool/ask.rs:59-60`（`A1: <answers>`）
  - `src/ui/main_content/lx/history/report.rs:219, 225`（汇报头身份与标题）
  - `src/ui/main_content/lx/notice.rs:184`（`└─ <reason>`）
  - `src/ui/main_content/lx/history/paint.rs:766, 779, 787, 827, 832`（用户/助手附件引用树连接符与文件名）
  - `src/ui/main_content/lx/history/hook_event.rs:194, 211`（`◆ Hooks` 分组内完成条目事件名）
  - `src/ui/main_content/lx/history/tool/{mcp,subagent,hybrid,file_summary,command,cwd,web_search}.rs`（工具目标/身份/错误文本）
- **关键点**：
  - 这些位置仍输出无 `fg` 的终端默认纯白，与周围 `#dce2ec` Crisp Slate 正文及柔化步骤色产生明显刺眼白块。
- **错误原因**：
  - Phase 3 仅迁移了 `markdown_render`、`paint` 用户正文、`sticky` 与 `plan`，未逐一清扫全部工具卡片与通知子块正文。
- **修复方案**：
  - 将上述消息/卡片主体正文统一迁至 `style::md_read_body()`（附件树连接符 `├─`/`└─` 迁至 `style::chat_notice_connector()`），同步更新对应单元测试断言。

### P2-3：测试与生产文件行数红线告警

- **位置**：
  - `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`：**1505 行**（超过单测试文件 1500 行硬上限）
  - `src/app/state/lx.rs`：**997 行**（距 1000 行生产文件硬上限仅余 3 行）
  - `src/ui/left_panel/tests/mod.rs`：**1307 行**（根测试文件持续膨胀，建议下沉至子模块）
- **错误原因**：
  - 多轮迭代叠加导致上述 3 个文件突破或紧贴规范红线。
- **修复方案**：
  - 精简 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs` 至 `<= 1495` 行；
  - 将 `Lx::agent_state` 及只读查询抽离至 `src/app/state/lx/status.rs`（使 `lx.rs` 降至 ~940 行）；
  - 将 `lx_working_with_task_panel_open_keeps_sidebar_green_dot_via_osc` 从 `left_panel/tests/mod.rs` 迁入 `left_panel/tests/agents_lifecycle.rs`。

### P2-4：PTY E2E 验证套件存在边界覆盖缺口

- **位置**：`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`（`v7` `:1083-1334`、`v4` `:886-893`）
- **关键点**：
  - `v7` 未覆盖 `**[link](https://example.com)**`、`> **bold [link](https://example.com)**`、`~~strike~~`、`***bold italic***` 及思考块富文本压暗；
  - `v4` 缩窄至 `12×30` 时仅检查底线无 `\u{fffd}`，未验证 `Plan` 卡片自身可见行正常渲染。
- **错误原因**：
  - 初始用例侧重基础 Token 矩阵，遗漏嵌套强调+链接组合（直接导致 P1-4 漏网）与窄屏内容断言。
- **修复方案**：
  - 在 `v7` 与 `v4` 补齐上述断言，同时精简冗余辅助保证文件保持 `<= 1495` 行。

---

## P3 — 一致性、边界体验与命名注释打磨

### P3-1：`standalone_osc.rs` 嵌套判定源不统一

- **位置**：`src/event/standalone_osc.rs:58, 78, 115` vs `:165, 177, 227, 238`
- **错误原因**：`sync_cwd_osc` / `sync_state_osc` 使用缓存字段 `state.nested_in_tui`，而 `sync_right_click_zone` / `sync_session_osc` 仍每次调用 `is_nested_lx_pane()` 重复读环境变量。
- **修复方案**：统一所有 4 组 OSC 同步与重置函数一律使用 `state.nested_in_tui`（`is_nested_lx_pane()` 仅用于启动初始化）。

### P3-2：`feed_pane` 在 `Working -> Idle` 跃迁时未刷新 `agent_last_working_at`

- **位置**：`src/app/update/pane/runtime.rs:40-48, 111-113`
- **错误原因**：仅在 `next_state == Working` 时更新 `agent_last_working_at`，长静默命令超过 10s 后瞬间完成并切回 `Idle` 时可能错过 `RECENT_WORKING_WINDOW` worktree 归属窗口。
- **修复方案**：在 `feed_pane` 与 `update_pane_agent` 中，凡观测到处于 `Working` 或从 `Working` 离开时均刷新 `state.agent_last_working_at`。

### P3-3：残留旧色板命名/注释与测试矩阵微瑕

- **位置**：
  - `src/ui/main_content/lx/history/tests/sticky.rs:557`（`sticky_prompt_plain_text_uses_flexoki_body_fg`）、`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs` 内 `flexoki`/`Flexoki` 注释与测试名；
  - `src/ui/style/lx.rs:437`、`src/ui/main_content/lx/input.rs:3`、`history.rs:193`、`sticky.rs:302`、`usage.rs:6`、`report.rs:480`、`user_shell.rs:529,533`、`markdown_render/tests.rs:578`、`tool/tests/background_cards.rs:598-630`、`style/tests.rs:529`；
  - `src/ui/style/tests.rs:629-688` 隔离数组缺列 `markdown_heading_marker`/`markdown_bullet`/`markdown_ordered`/`markdown_task_*`/`markdown_code_block` 与 `code_*`；
  - `plan.rs`、`command_cards.rs`、`tool_grouping.rs` 宽度矩阵缺 `1..=7`、`11`、`13`。
- **修复方案**：统一清理陈旧命名与注释为 Crisp Slate / H1-Soft，补全隔离测试数组与 `Plan` 完整宽度矩阵。

# 代码 Review 报告：输入框高亮、Todo 跨日更新与 New Agent 模糊匹配

> 审查分支：`feat/input-highlight-todo-rollover-and-agent-fuzzy`（基线 `6a1073e7`）
> 关联文档：[design.md](design.md) | [task.md](task.md)
> 审查方式：3 路并行 `explore` 只读深度审查（覆盖 45 个改动文件、全量关联调用链与仓库开发规范）
> 状态：**全部 P0–P3 问题已完成修复并合并至 `dev`（通过 `cargo fmt`、`cargo clippy --all-targets -- -D warnings` 与合并后 537 项关联单测验证）**

---

## 总览

| 级别 | 数量 | 核心影响范围 |
|---|---:|---|
| **P0** | 1 | 发送前附件/图片解析与输入框高亮割裂（含空格 `@` 提及发送时静默丢附件） |
| **P1** | 8 | 路径粘贴尾随空格与邻接覆盖、`Lx::paste_open` 忽略选区、`Reference` 右边界误删、跨日 `/addTodo` 面板陈旧、`NewAgentDialog` 双击跳行与跨平台/非贪心模糊匹配、`event/paste.rs` 测试分离规范、文档与代码漂移 |
| **P2** | 6 | 跨日 Todo 右键菜单错位、折叠芯片内围栏误判、`/* ... */` 注释误判为路径、Agents 追问框粘贴路由缺失、词法括号半截截断与 `"@ "` 校验、代码围栏/反引号 `Marker` 保护 |
| **P3** | 3 | `ScopeList` 拖拽误清与 `apply_todo_list` 顺序、`NewAgentDialog` 尾斜杠/脏视口/tie-breaker、`Prompt` 折叠选区吸附与空路径防御 |

> 已核验通过项：全部改动生产文件均 ≤ 1000 行、零生产 `unwrap()`/`expect()`、零中文 UI 文案、`localtime_r` 本地零点计算在 DST 与亚秒截断下无忙等（busy-loop）、`Prompt.text` 与 `Lx.input` 所有编辑/撤销/清空路径均已收敛到 `splice_text`/`splice_input`。

---

## P0（阻塞主链路 / 数据静默丢失）

### [P0-1] 发送前附件/图片解析未支持含空格与特殊符号 `@` 提及，导致高亮正常但发送时静默丢附件
- **关键位置**：`src/chat/prepare.rs:298-354, 541-572`、`src/chat/prepare/web.rs:225-267`、`src/app/update/chat/mod.rs:343`、`src/app/update/chat/steer.rs:98`、`src/app/update/chat/web.rs:161`
- **错误原因**：
  1. `prepare_user_message` 与 `prepare_ai_web_message` 仍使用私有函数 `markdown_mention_token_ranges`，遇到任何空白或 `@` 即中断（`ch.is_whitespace() || ch == '@'`），未复用已升级的 `app::markdown::file_mention_body_len`；
  2. 发送链路未把编辑器里通过 `@` 选入或 `@`+粘贴登记的 `TrackedSpans`（`TrackedSpanKind::FileMention`）区间传入 `prepare_*`。
- **后果/复现**：输入 `@docs/my file.md`、`@assets/my pic.png` 或 `@`+粘贴 `"C:\Users\Lenovo\Desktop\eol config"` 时输入框全段高亮，但按 `Enter` 发送后被截断成 `@docs/my`，`std::fs::metadata` 判定不存在，附件/图片静默丢失；`@node_modules/@types/node/index.d.ts` 也在第二个 `@` 处截断。
- **修复方案**：
  1. 将 `prepare.rs` / `prepare/web.rs` 内的 `markdown_mention_token_ranges` 改为复用 `crate::app::markdown::file_mention_body_len`；
  2. 新增 `prepare_user_message_with_spans`、`prepare_user_message_with_fallback_and_spans` 与 `prepare_ai_web_message_with_spans`（保留原函数签名向后兼容），在 `Lx` 上新增 `tracked_mention_ranges_for_trimmed(&self)`，于 `update/chat/{mod,steer,web}.rs` 发送前传入精确区间，优先消费 `FileMention` 追踪区间。

---

## P1（高优先级逻辑、交互与规范缺陷）

### [P1-1] `unquoted_single_unix_path` 保留尾随空格，且 `paste_verbatim_path` 紧贴已有区间右边界粘贴会抹除前一条高亮
- **关键位置**：`src/event/paste.rs:56-60, 187-191, 229-238, 296-300`、`src/app/prompt/paste.rs:263-285`、`src/app/state/lx/panels.rs:752-787`、`src/app/markdown/spans.rs:95-115`
- **错误原因**：
  1. `unquoted_single_unix_path` 未识别尾随未转义空格，拖拽/复制 `"/opt/my app/a.conf "` 时尾随空格被纳入 `PastedPath` 区间（空格本身亮黄，且光标停在末尾空格后无法一键 `Backspace` 整块删除）；
  2. `paste_verbatim_path` 紧邻前一条无尾随空格的 `TrackedSpan`（如 `@docs/my file.md`）末尾写入不含空白的 Unix 路径时，`apply_edit` 分支 2 先把前一条区间向右延伸吞并新路径，随后 `spans.insert` 因重叠把前一条区间整条删除。
- **修复方案**：
  1. `paste_verbatim_path` 计算 `span_len` 时剥离未转义尾随空格/Tab（文本原文保留，高亮区间仅覆盖 `start..start + trimmed_len`），既不破坏既有原文测试，又让尾随空格不亮黄且支持一键退格删除；
  2. 在 `TrackedSpans` 新增 `apply_edit_without_right_extend`（或参数 `extend_right_edge: bool`），`paste_verbatim_path` 插入前不让前邻区间吞并本次新粘贴，双区间独立共存。

### [P1-2] `Lx::paste_open` 忽略文本选区且未对齐折叠芯片边界
- **关键位置**：`src/app/state/lx/panels.rs:641-644`
- **错误原因**：`paste_open` 直接在 `self.cursor` 处做 `splice_input(start..start, &insertion)`，既未消费 `self.text_selection_range()`（选中文字未被替换），也未调用 `clamp_cursor` 对齐折叠粘贴芯片边界，与同文件 `paste_path_like` / `paste_verbatim_path` 及 `Prompt::paste_stage` 不一致。
- **修复方案**：在 `Lx::paste_open` 中对齐 `paste_path_like`：优先按 `text_selection_range()` 经 `snap_pasted_range` 替换选区，无选区则 `clamp_cursor`，按 `start` 计算 `paste_insertion_at(start, ...)` 并通过 `splice_input(start..end, &insertion)` 写入。

### [P1-3] `TrackedSpans::apply_edit` 在 `Reference` 区间右边界插入非空白字符会误删整条引用追踪
- **关键位置**：`src/app/markdown/spans.rs:100-113, 134-142, 274-275`
- **错误原因**：`Reference`（`@[refer-*](...)`）已在右括号 `)` 处闭合，但分支 2 与分支 5 对所有 `TrackedSpanKind` 尝试向右延伸 `e + added`，导致 `validate_span` 检查 `parsed.range.end == new_end` 失败并整条丢弃，在 `# ` 标题行或 `> ` 引用行中引用高亮会直接消失。
- **修复方案**：对 `TrackedSpanKind::Reference(_)` 禁止右边界自动延伸（保持 `new_end = e`），仅对 `FileMention` / `PastedPath` 允许右边界非空白延伸。

### [P1-4] 跨日同步后，Prompt 中已打开的 `/addTodo` 选择器（`TodoChooser`）仍展示昨日候选与空态
- **关键位置**：`src/app/update/todo.rs:394-413`、`src/app/update/prompt/todo_bind.rs:80-120`、`src/app/state/todo/binding.rs:243-273`
- **错误原因**：`TodoChooser` 仅在打开/输入过滤词/切 Tab 时按 `today_date` 生成快照；`sync_todo_today_date_to` 推进 `today_date` 后未刷新已打开的选择器。
- **修复方案**：在 `src/app/update/prompt/todo_bind.rs` 暴露 `refresh_open_todo_chooser(state)`，`sync_todo_today_date_to` 日期更新后若 `state.prompt.todo_chooser_open()` 为真则即时重建候选与 `workspace_empty`。

### [P1-5] `NewAgentDialog::select` 清空 `viewport` 导致矮屏滚动后双击跳行失效
- **关键位置**：`src/app/overlay/new_agent.rs:90-98`（对比 `bind_session.rs:126-134`、`move_todo.rs:139-147`）
- **错误原因**：鼠标点选行时执行 `self.viewport = None;`，导致滚动后的列表在第一击重绘时立刻跳回自动跟随位置，第二击落到错误行而双击失效。
- **修复方案**：移除 `NewAgentDialog::select` 中的 `self.viewport = None;`，保留鼠标滚动视口，与同级单选弹窗保持一致。

### [P1-6] `NewAgentDialog` 的 `command_match_target` 跨平台路径/引号/扩展名处理不足，且手写贪心子序列未支持多词查询与最优匹配
- **关键位置**：`src/app/overlay/new_agent.rs:39, 130-229`
- **错误原因**：
  1. `Path::new(first).file_name()` 在 Unix 上不识别 Windows 反斜杠 `\`，且 `split_once('\'')` 在 shell 转义单引号 `'\''` 处提前截断；未剥离 `.exe`/`.cmd`/`.bat`/`.ps1` 导致查询 `exe`/`cd` 误命中；
  2. `subsequence_metrics` 单趟贪心首匹配会错失更紧凑或更高词边界匹配（仓库已有回溯最优的 `app::markdown::fuzzy::fuzzy_score`）；
  3. 含空格多词查询（如 `"open code"`、`"lx tui"`、`"claude code"`）因尝试匹配字面空格全部零命中。
- **修复方案**：
  1. 改造 `command_match_target`：支持 shell 单双引号转义解码（`'\''` / `\"`）、按 `/` 与 `\` 跨平台取末段（拒绝尾斜杠/根路径返回 `""`），并剥离 `.exe`/`.cmd`/`.bat`/`.ps1`；
  2. 模糊打分底层复用 `crate::app::markdown::fuzzy::fuzzy_score`（并保留精确 > 前缀 > 子串 > 回溯最优子序列分层档位），同时支持按空白拆词的多词查询（所有词均命中并累加平均得分）；主别名 tie-breaker 高于次级别名与普通命令。

### [P1-7] `src/event/paste.rs` 违背单元测试与实现分离规范
- **关键位置**：`src/event/paste.rs:391-760`（规范：`docs/standards/code-writing-standards.md:76`）
- **错误原因**：生产文件内保留了 370 行内联 `#[cfg(test)] mod tests { ... }`，且本分支继续追加了 3 个测试。
- **修复方案**：将内联测试完整迁入 `src/event/paste/tests.rs`，`src/event/paste.rs` 仅保留 `#[cfg(test)] mod tests;` 声明。

### [P1-8] `design.md`、`task.md` 及 `project-directory-structure.md` 与实际代码存在漂移
- **关键位置**：`docs/feature/input-highlight-todo-rollover-and-agent-fuzzy/{design.md,task.md}`、`docs/standards/project-directory-structure.md:44`
- **错误原因**：
  1. 需求二已改为 `todo::todo_day_rollover_deadline` + `event/mod.rs` 接入并回退了 `right_panel.rs::select_right_tab` 的隐式墙钟调用，但文档仍描述旧方案；
  2. 需求一文档遗漏 `file_mention_body_len` 真实签名、`at_mention_paste_boundary`、`paste_verbatim_path`、`unquoted_single_unix_path` 以及本次 Review 修复的 `chat::prepare` 联动与测试路径；
  3. `docs/standards/project-directory-structure.md` 尚未登记 `overlay/new_agent.rs`、`markdown/spans.rs` 等新增模块。
- **修复方案**：在完成全部代码修复后同步修订 `design.md`、`task.md`、`review.md` 与 `docs/standards/project-directory-structure.md`。

---

## P2（边界场景与一致性问题）

### [P2-1] 跨日瞬间打开 Todo 右键菜单或 `MoveTodo` 弹窗时，后台切日导致菜单动作静默失效或落错日
- **关键位置**：`src/app/update/todo.rs:400-404`、`src/app/update/menu/mod.rs:776-816`
- **错误原因**：`sync_todo_today_date_to` 仅暂缓 `is_editing() || todo_drag.is_some()`；若打开了 `Overlay::Menu(TodoItem / TodoBlank)` 或 `Overlay::MoveTodo`，跨日自动 `select_date` 会把昨日条目移入 `other_dates`，导致菜单点击按当前 `items` 查不到目标而静默失败。
- **修复方案**：将 Todo 相关浮层（`Overlay::MoveTodo(_)` 及目标为 `OverlayTarget::TodoItem` / `TodoBlank` 的 `Overlay::Menu`）纳入暂缓条件，关闭后下一帧 `tick` 立即补同步。

### [P2-2] `at_mention_paste_boundary` 未遮蔽折叠粘贴芯片，芯片内未闭合围栏会阻断 `@` 后粘贴合并
- **关键位置**：`src/app/markdown/spans.rs:295`
- **错误原因**：直接对原文调用 `super::open_fence(&text[..at])`，未像 `MentionState`/`LxMention` 那样先经 `crate::app::paste::mask_pasted_text` 遮蔽 `<pasted-text>` 内容。
- **修复方案**：在调用 `open_fence` 前先 `mask_pasted_text(&text[..at])`（对全文遮蔽后切 `[..at]`，保证 `mask` 等长对齐字节偏移）。

### [P2-3] `is_path_like` 将单行块注释 `/* TODO: fix */` 误识别为 Unix 绝对路径
- **关键位置**：`src/platform/paste_path.rs:367-370`
- **错误原因**：`s.strip_prefix('/')` 仅排除 `//` 开头且检查 `rest.contains('/')`，`/* ... */` 恰好满足该条件而被误判为路径高亮。
- **修复方案**：排除 `rest.starts_with('*')`（过滤 `/* ... */` 块注释）。

### [P2-4] Agents 追问框粘贴未路由到 `handle_lx_paste_for`
- **关键位置**：`src/event/input.rs:515-549`
- **错误原因**：`handle_lx_paste_for` 已放行 `agents_editing()`，但 `input.rs` 仅对 `btw_editing()` 走 `handle_lx_paste_for`，`agents_editing()` 仍落入 `apply_task_paste` 直接调 `insert_str`，导致 `@` 后粘贴路径与跨平台路径粘贴在 Agents 追问框不生效。
- **修复方案**：在 `src/event/input.rs:517` 将判断扩展为 `pane.lx.btw_editing() || pane.lx.agents_editing()`。

### [P2-5] `file_mention_body_len` 括号内含 `,`/`:` 时产出未闭合半截提及；`validate_span` 放行 `"@ "`
- **关键位置**：`src/app/markdown.rs:735-775`、`src/app/markdown/spans.rs:272`
- **错误原因**：
  1. `has_matching_delimiter` 未校验括号内部是否全为合法提及字符，遇到 `@file(1,2).txt` 在 `,` 处中断产出 `@file(1`；
  2. `validate_span` 对 `FileMention` 只判 `slice.starts_with('@') && slice.len() > 1`，允许 `"@ "` 残留为有效高亮区间。
- **修复方案**：
  1. `file_mention_body_len` 对 `(`/`[` 的闭合校验要求括号对之间无中断标点（或在括号段整体合法时才吞入）；
  2. `validate_span` 对 `FileMention` 额外校验 `!slice[1..].trim().is_empty()` 且 `!slice[1..].starts_with(char::is_whitespace)`。

### [P2-6] 渲染层未保护围栏头尾与行内反引号的 `TokenKind::Marker`
- **关键位置**：`src/ui/right_panel/prompt/mod.rs:693-695`、`src/ui/main_content/lx/input.rs:390-392`
- **错误原因**：围栏头尾（`` ``` `` / `~~~`）与行内反引号（`` ` ``）产出 `TokenKind::Marker`，当前仅放行 `CodeBlock | InlineCode`。
- **修复方案**：当 `lex_token` 为 `CodeBlock | InlineCode`，或为 `Marker` 且当前字符属于 `` ` `` / `~` 时优先使用词法样式，避免反引号或围栏边界被 `TrackedSpans` 抢色。

---

## P3（低优先级健壮性与一致性改进）

### [P3-1] `sync_todo_today_date_to` 误清 `ScopeList` 搜索框拖拽，且 `apply_todo_list` 同步顺序倒挂
- **关键位置**：`src/app/update/todo.rs:405-429`
- **错误原因**：`todo_input_drag` 同时用于 `ScopeList` 搜索框；且 `apply_todo_list` 先调受编辑/拖拽门控的 `sync_todo_today_date` 再由 `replace` 清空编辑/拖拽态。
- **修复方案**：仅在 `view_mode == TodoViewMode::Items` 时清理 `todo_input_drag`；`apply_todo_list` 先清 `todo_drag = None` 并在 `replace` 前按当前日期无条件对齐 `today_date`。

### [P3-2] `NewAgentDialog` 尾斜杠/根路径提取、非溢出 `scroll_viewport` 写脏视口与主别名 tie-breaker
- **关键位置**：`src/app/overlay/new_agent.rs:101-110, 142-170`
- **错误原因**：`/usr/bin/` 返回 `bin`、`/` 返回 `/`；非溢出滚动写入 `Some(0)`；主别名与普通命令同为 `+1` 导致 tie-breaker 冲突。
- **修复方案**：尾斜杠/根路径返回 `""`；`max_start == 0` 时不写 `Some(0)`；主别名 `+2`、实际命令名 `+1`、其余别名 `+0`。

### [P3-3] `Prompt` 路径粘贴对齐折叠芯片选区边界，`Lx::paste_path_after_at` 补空路径防御
- **关键位置**：`src/app/prompt/paste.rs:140, 239, 268`、`src/app/state/lx/panels.rs:791`
- **错误原因**：`Prompt` 路径粘贴未对选区调用 `snap_pasted_range` 与 `expanded_pastes.remove_and_shift`；`Lx::paste_path_after_at` 未拒含空字符串的 `paths`。
- **修复方案**：在 `Prompt` 路径粘贴入口对齐 `snap_pasted_range`（有选区时）；`Lx::paste_path_after_at` 与 `paste_path_like` 均增加 `paths.iter().any(String::is_empty)` 守卫。

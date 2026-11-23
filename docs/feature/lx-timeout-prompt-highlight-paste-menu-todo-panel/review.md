# 代码审查报告（Review）：LX 超时重试对齐 Codex、模板字段高亮、右键 Fold 菜单、Todo `@` 面板与列表排版优化

> 审查对象：worktree `.worktrees/lx-timeout-prompt-highlight-paste-menu-todo-panel`（分支 `feat/lx-timeout-prompt-highlight-paste-menu-todo-panel`，审查基线 `dev..1da5d331`，整改提交 `01e93376`，覆盖 Track A–E 共 85 个变更文件（含本特性文档））
>
> 审查状态：**全部 P0–P3 审查项已完成修复与回归验证**（19 项落地修复 + 1 项 `P2-6` 经既有块导航契约复核后保留既有设计）
>
> 合并状态：**已快进合入 `dev`（`39365485..01e93376`，2026-11-23），工作树与分支已移除；合并后 `cargo fmt` / `cargo clippy` / 1943 条受影响单测复验通过**。
>
> 关联文档：
> - 设计文档：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/design.md`
> - 任务清单：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/task.md`
>
> 审查维度：正确性与数据一致性、边界条件、并发/取消安全、坐标与命中一致性、项目开发规范（生产单文件 ≤ 1000 行、零 `unwrap()`/`expect()`、全英文 UI 文案、`app/` 与 `ui/` 读写边界、测试模块镜像拆分）。

---

## 审查总览

| 优先级 | 数量 | 覆盖模块 | 处理状态 |
|---|---:|---|---|
| **P0**（阻塞级：核心导航卡死 / 用户文本静默损坏） | 2 | Track C、Track E | **2/2 已修复并验证** |
| **P1**（高优功能缺陷 / 状态错乱 / 契约违背） | 8 | Track A、Track C、Track D、Track E | **8/8 已修复并验证** |
| **P2**（中优边界缺陷 / 弱网与窄屏体验 / 防御加固） | 6 | Track A、Track C、Track D、Track E | **5/6 已修复，1 项（P2-6）复核保留既有契约** |
| **P3**（低优一致性 / 规范对齐 / 测试与文档同步） | 4 | Track A、Track B、Track D、Track E | **4/4 已修复并验证** |

---

## P0（阻塞级缺陷）

### P0-1 · Track E：ASCII 词折短行上 `Up`/`Down`/`select_up`/`select_down` 跳过整行或无法上移 `[已修复]`

- **位置**：
  - `src/app/prompt/navigation.rs`（`Prompt::move_up`、`Prompt::move_down`）
  - `src/app/state/lx/edit.rs`（`Lx::move_up`、`Lx::move_down`）
  - `src/app/state/lx/selection.rs`（`Lx::select_up`、`Lx::select_down`）
  - 关联判定：`src/app/prompt/viewport.rs`、`src/app/state/lx/folded.rs`
- **关键点**：ASCII 词边界软折会让中间视觉行实际宽度明显短于 `avail`；上下移动时若目标列大于等于目标软折行长度，`offset_at_col` 返回 `target.end`，恰与下一视觉行 `next.start` 相等。
- **错误原因**：
  - `cursor_visual_in` 约定当 `disp_cursor == row.end && next.start == row.end`（软折续接边界）时，光标归属下一行 `next` 行首。
  - 例如宽 16 下的 3 行列表项：Row 0 `"- alpha beta "`（宽 13，`0..13`）、Row 1 `"g_1234567 "`（宽 10，`13..23`，`hang=2`）、Row 2 `"zeta123456789"`（宽 13，`23..36`，`hang=2`）：
    1. 在 Row 0 第 12 列按 `Down`，目标行 Row 1 的 `offset_at_col` 返回 `10`，得 `disp = 23 = row[1].end`，被 `cursor_visual_in` 直接归到 `(2, 2)`，**单次 `Down` 整行跳过 Row 1**。
    2. 在 Row 2 末尾按 `Up`，目标行 Row 1 的 `offset_at_col` 同样返回 `disp = 23 = row[2].start`，`cursor_visual_in` 仍判为 `(2, 2)`，导致 **`Up`/`select_up` 水平退回 Row 2 行首而非进入 Row 1**（同理在 Ask 自定义输入框 2 行软折末尾需按 3 次 `Up` 才能离开编辑框）。
- **修复结果**：在 `Prompt::move_up`/`move_down`、`Lx::move_up`/`move_down`/`select_up`/`select_down` 中，当目标视觉行直接续折到下一视觉行且 `disp >= target.end` 时，回退到 `prev_boundary(proj.text(), target.end).max(target.start)`；同步更新受历史 bug 影响的 `move_up_down_cross_wrapped_rows` 与 `ask::down_moves_cursor_across_wrapped_custom_rows` 并补全 3 行词折导航回归测试。

### P0-2 · Track C：`wrap_range_as_pasted` 裁剪 `content` 首尾空白却替换未裁剪的 `range`，永久吞掉外侧空格与换行 `[已修复]`

- **位置**：
  - `src/app/prompt/folded.rs`（`Prompt::can_wrap_range`、`Prompt::wrap_range_as_pasted`）
  - `src/app/state/lx/folded.rs`（`Lx::can_wrap_range`、`Lx::wrap_range_as_pasted`）
- **关键点**：构造 `<pasted-*>` 正文时对选中文本执行了 `.trim()`，但写入缓冲区时仍替换未收窄的 `range.start..range.end`。
- **错误原因**：
  - 选中 `"hello foo bar"` 中的 `" foo "`（`5..10`）执行 `Fold as text`，会变成 `"hello<pasted-text ...>foo</pasted-text>bar"`，前后空格被永久删除、单词粘连。
  - 选中带尾随换行的行区（如拖选至下一行第 0 列，包含 `\n`），折叠会吞掉 `\n` 直接把两行合并；即便后续执行 `Remove tag` 解包也无法恢复丢失的空格与换行。
- **修复结果**：在 `src/app/prompt/wrap.rs` 新增共享纯函数 `trimmed_subrange(text, range)`；`Prompt` 与 `Lx` 的 `can_wrap_range` / `wrap_range_as_pasted` 统一按 `trimmed_subrange` 收窄待替换区间并仅替换 `wrap_range`，完整保留外侧空格与尾随换行符，补全双端回归测试。

---

## P1（高优功能缺陷）

### P1-1 · Track A：工具请求下 HTTP `409` 被 `is_tools_unsupported_status` 劫持致重试失效，`501` 在无工具请求下被误重试 `[已修复]`

- **位置**：
  - `src/chat/transport/tools/mod.rs`、`src/chat/transport/tools/tests.rs`
  - `src/chat/client/retry.rs`、`src/chat/client/tests/retry.rs`
- **关键点**：`retry.rs` 将 `409 Conflict` 纳入临时故障可重试状态码，但所有携带工具的请求会先经过 `is_tools_unsupported_status(status)`。
- **错误原因**：
  - `is_tools_unsupported_status` 包含了 `409`，将并发冲突改写为 `"tool calls not supported by endpoint · http 409 · ..."`，`is_transient_code` 无法匹配 `http ` 前缀而静默放弃重试并误报不支持工具。
  - 永久性 `501 Not Implemented` 在无工具请求（如 `/compact`）下因落在 `500..=599` 被白白重试 5 次。
- **修复结果**：从 `is_tools_unsupported_status` 移除 `409`；`is_transient_code` 排除 `501`（改为 `408 | 409 | 429 | 500 | 502..=599`）；补全带工具 `409` 重试与无工具 `CompactSummary` `501` 零重试的 mock HTTP 测试。

### P1-2 · Track A：混合失败序列（`503` 与 `timeout` 交替）导致 `ChatDelta::Retrying` 计数倒退且虚报剩余重试额度 `[已修复]`

- **位置**：
  - `src/chat/client/mod.rs`、`src/chat/client/retry.rs`、`src/chat/client/tests/retry.rs`
- **关键点**：全局重试上限 `MAX_RETRIES = 5` 与超时子类上限 `MAX_TIMEOUT_RETRIES = 3` 共存，但 `ChatDelta::Retrying` 遇到 `"timeout"` 时把分子分母硬切为 `(timeout_retries, 3)`。
- **错误原因**：`503 -> timeout` 会从 `1/5` 倒退为 `1/3`；`4×503 -> timeout` 会在最后一次重试发出 `1/3`（虚报还有 2 次超时重试机会），随后因 `attempt (5) >= MAX_RETRIES (5)` 立即失败终止。
- **修复结果**：新增 `effective_max_attempts(code, attempt, timeout_retries)`，`ChatDelta::Retrying` 始终输出单调递增的全局 `attempt` 与有效上限（纯超时 `1/3..3/3`、`503 -> 3×timeout -> 503` 输出 `1/5 -> 2/4 -> 3/4 -> 4/4 -> 5/5`、`4×503 -> timeout` 输出 `4/5 -> 5/5`），补全单元测试。

### P1-3 · Track A：`compact.rs` 用 `tokio::time::timeout` 直接 drop 流 Future 致取消信号失效并跳过用量/payload 收尾，`cli session compact` 缺总超时兜底 `[已修复]`

- **位置**：
  - `src/event/chat/compact.rs`、`src/cli/session/ops.rs`
- **关键点**：`tokio::time::timeout` 返回 `Err(_)` 时已将 `run_stream_with_log` Future 直接 drop，随后的 `cancel_sender.send(true)` 成为死代码。
- **错误原因**：直接 drop 跳过了 `PayloadCapture::finish`（无 `Drop` 实现，payload JSONL 丢失）、`"agent request finished"` 日志与 `usage_recorder::record_stream_finish`；且 CLI `session compact` 无总超时上限。
- **修复结果**：在 `compact.rs` 与 `cli/session/ops.rs` 统一改为 `tokio::pin!(stream_fut)` + `tokio::select!` 监听 `sleep(total_timeout)`，触发时先发 `cancel_sender.send(true)` 并给予最多 2s 宽限等待 `run_stream_with_log` 正常落盘收尾。

### P1-4 · Track A：`has_produced_output` 将纯 `ChatDelta::Usage` 判作已产出内容，导致 Anthropic 早期断流无法重试且 UI 可能卡在 `Reconnecting...` `[已修复]`

- **位置**：
  - `src/chat/client/retry.rs`、`src/chat/client/mod.rs`
  - `src/app/update/chat/mod.rs`、`src/app/update/chat/subagent.rs`
- **关键点**：Anthropic 首帧 `message_start` 在产出任何文本或工具前即下发 `ChatDelta::Usage(input_tokens)`。
- **错误原因**：
  - 旧 `has_produced_output` 反向排除 `Finished | Retrying`，把纯 `Usage` 误判为已产出正文，导致 Anthropic 首帧后零输出断流/超时永久失去重试机会。
  - 同时主对话与子 Agent/BTW 收到 `ChatDelta::Usage` 时未清 `retry`，若新连接收到 `message_start` 后长思考，加载行会卡在 `Reconnecting... k/N`。
- **修复结果**：`has_produced_output` 改为正向匹配真实产出（非空 `Part`、`ReasoningEnded`、`ToolInput*`、`ResponseFinished`）；每次尝试采用独立 `attempt_deltas` 避免失败尝试的 `Usage` 泄漏；主对话与子 Agent/BTW 的 `ChatDelta::Usage` 分支显式调用 `clear_retry()`；补全单测。

### P1-5 · Track C：`wrap_range_as_pasted` 未向后平移 `ExpandedPastes` 出现序号，导致已有同内容展开芯片状态错位 `[已修复]`

- **位置**：
  - `src/app/paste/folded.rs`、`src/app/prompt/folded.rs`、`src/app/state/lx/folded.rs`
- **关键点**：`ExpandedPastes` 通过 `(token_id, occurrence)` 记录展开态；在已有展开芯片之前折叠/插入同内容新芯片会使其 `occurrence` 后移。
- **错误原因**：未平移 `occurrence` 会让刚折叠的新芯片（`occurrence = 0`）立刻误展，而原本展开的旧芯片（变为 `occurrence = 1`）被意外收起。
- **修复结果**：为 `ExpandedPastes` 新增 `insert_and_shift(id, occurrence)`，在 `Prompt` 与 `Lx` 的 `wrap_range_as_pasted` 及 `text_paste_confirm` 中维护被替换区间内的展开撤销与新插入芯片的序号后移，补全双端单测。

### P1-6 · Track C：`can_wrap_range` 仅检查 `range.start` 围栏状态，跨代码围栏选区可破坏全文围栏奇偶性 `[已修复]`

- **位置**：
  - `src/app/prompt/wrap.rs`、`src/app/prompt/folded.rs`、`src/app/state/lx/folded.rs`
- **关键点**：`list::in_fence(&masked, range.start)` 只看起始行之前是否在围栏内，不检查起始行本身或区间内覆盖的开/闭围栏行。
- **错误原因**：选中 `"hello\n```rust\nlet x = 1;"` 并折叠会把开围栏藏入芯片掩码，遗留的闭合 ```` ``` ```` 反过来将后续整篇正文吞入代码块。
- **修复结果**：在 `src/app/prompt/wrap.rs` 新增 `range_touches_fence(masked_text, range)`（基于 `markdown::fence_delimiter` 支持 ```` ``` ```` 与 `~~~`），`Prompt` 与 `Lx` 的 `can_wrap_range` 统一检查整个裁剪区间是否触碰任何围栏行，补全单测。

### P1-7 · Track C & E：`Lx::selection_contains_cell` 在软折行尾空白误判选中下一行；`Prompt` 拖选落入 `hang`/`gutter` 左侧边距错吞第 0 个字符 `[已修复]`

- **位置**：
  - `src/app/state/lx/folded.rs`、`src/app/prompt/viewport.rs`
- **关键点**：
  1. `Lx::selection_contains_cell` 在行尾空白列未区分硬换行 `\n` 与软折行边界。
  2. `Prompt::display_content_offset_at` 与 `selection_text_with` 对 `col < indent` 做 `saturating_sub` 归零后推进到第 0 个正文字符之后。
- **错误原因**：
  - `lx` 中仅选中软折第 1 行文字时，右键点击第 0 行右侧未反显空白仍弹出 `Fold` 菜单。
  - `Prompt` 中仅拖选续行左侧 `hang` 留白（如 `(1, 0)..=(1, 1)`）会错把未反显的第 0 个字符算入选区。
- **修复结果**：`Lx::selection_contains_cell` 对软折行尾空白直接返回 `false`；`Prompt::display_content_offset_at` 与 `selection_text_with` 对 `col < indent` 直接返回 `visual.start`/`row.start`，补全双端回归测试。

### P1-8 · Track D：Todo `@` 面板 `below_chrome` 预判错误，下方空间仅 3..=6 行时退化丢失顶栏 Tab 而不翻转到上方 `[已修复]`

- **位置**：`src/ui/right_panel/todo/type_panel.rs`、`src/ui/right_panel/todo/tests/type_panel.rs`
- **关键点**：旧逻辑 `below_chrome = if below >= 7 { 6 } else { 2 }` 用“下方装不下完整框体”倒推“下方只需要 2 行框体”。
- **错误原因**：上方有充裕空间（如 13 行）而下方只有 3..=6 行时，`desired_below` 被拉低到 `<= below`，面板强行贴在下方退化丢失 `@Command` 标题、3 个分类 Tab 与底栏快捷键提示。
- **修复结果**：改为基于双侧最大可用空间 `full_available = below.max(above).min(max_height)` 统一决定 `chrome`（`>= 7` 时为 `6`，否则 `2`），下方不足完整框体且上方空间更大时自动向上翻转并完整渲染顶/底栏，补全回归测试。

---

## P2（中优边界缺陷与体验加固）

### P2-1 · Track A：过期 HTTP-date 或 `Retry-After: 0` 触发 0ms 零延迟重试风暴 `[已修复]`

- **位置**：`src/chat/client/retry.rs`、`src/chat/client/tests/retry.rs`
- **关键点**：`parse_retry_after` 将过去日期饱和为 `Some(Duration::ZERO)`，此前 `compute_retry_delay` 直接返回 `0ms`。
- **错误原因**：服务端时钟偏慢或下发 `Retry-After: 0` 时连续 5 次重试会在 1ms 内打爆故障端点。
- **修复结果**：`compute_retry_delay` 仅在 `server > Duration::ZERO` 时采用服务端等待时长，`Duration::ZERO` 回落本地抖动指数退避；同步补全测试。

### P2-2 · Track A：`is_terminal_error` 子串匹配过宽，5xx 错误体存在误杀重试风险 `[已修复]`

- **位置**：`src/chat/client/retry.rs`、`src/chat/client/tests/retry.rs`
- **关键点**：裸子串 `"model"+"does not exist"` 与 `"content policy"` 会在普通 5xx JSON（含 `"model"` 字段或策略服务暂时不可用）中误触发终态终止。
- **错误原因**：过度宽松的子串匹配会误杀可自愈的 500/503 重试，且缺少 Anthropic/Gemini 常见超窗表述。
- **修复结果**：收窄为 `"model_not_found"` / `"model does not exist"` / `"the model "..." does not exist"` / `"model `..." does not exist"` 与 `"content_policy_violation"` / `"violates|rejected by|blocked by content policy"`，并补充 `"prompt is too long"` 与 `"exceeds the maximum number of tokens"`；补全正负例单测。

### P2-3 · Track A：窄窗格下 `detect::lx_working` 无法识别截断的重连文案；上滚态下长重连文案与 `↓ jump to bottom` 覆写残影 `[已修复]`

- **位置**：`src/detect/mod.rs`、`src/detect/tests.rs`、`src/ui/main_content/lx/chat_bar.rs`、`src/ui/main_content/lx/chat_bar/tests/label.rs`
- **关键点**：38 列长的 `"Server is busy, reconnecting 2/5 (30s)"` 在窄分屏下被截断，且在 `follow_bottom == false` 时与 `↓ jump to bottom` 重叠留残字。
- **错误原因**：
  1. `detect::lx_working` 匹配 28 字符全串，截断后误判 `Idle`。
  2. `chat_bar::draw` 先画 `jump_rect` 再画 loading 文案，loading 宽度侵入 `jump_rect` 时残留 `"ottom"`。
- **修复结果**：`detect::lx_working` 改用抗截断前缀 `"reconnecting"` 与 `"server is busy,"`；`chat_bar::draw` 改为先绘 `draw_loading`/`draw_task_loading` 并返回占用右边界，仅在 `loading_end < button.x` 时绘制 `↓ jump to bottom`，彻底消除覆写残影；补全 44 列与 52 列回归测试。

### P2-4 · Track C：`standalone` 下 `sync_right_click_zone` 早于 `resolve_task_*_visible` 同步、已退出窗格未清 `lx_right_click_zone`、`LX_TUI_PANE` 判定不一致 `[已修复]`

- **位置**：`src/event/standalone.rs`、`src/event/mouse/press/lx.rs`、`src/app/update/pane/runtime.rs`、`src/terminal/mod.rs`
- **关键点**：`DetailComposer` 宽度在 `resolve_task_*_visible` 才完成 resize；子进程退出后残留的 `lx_right_click_zone` 会吞掉外层右键 `Close` 菜单；`LX_TUI_PANE` 未过滤空串与 `"0"`。
- **修复结果**：将 `sync_right_click_zone` 移至 `resolve_task_*_visible` 之后；在 `Terminal` 新增 `clear_lx_right_click_zone()` 由 `mark_pane_exited` 调用，并在 `forward_nested_lx_right_click` 增加 `!target.exited` 守卫；抽取 `is_nested_lx_pane()` 与 `main.rs` 统一校验；补全单测。

### P2-5 · Track D：Todo `@` 面板 `max_height = (list.height / 2).max(9)` 在矮列表下超过 `list.height` `[已修复]`

- **位置**：`src/ui/right_panel/todo/type_panel.rs`、`src/ui/right_panel/todo/tests/type_panel.rs`
- **关键点**：硬编码 `.max(9)` 在 `list.height == 8` 时产生 `max_height = 9 > list.height`。
- **修复结果**：改为 `(list.height / 2).max(8).min(list.height.saturating_sub(1).max(3))`，大高度严格遵守半高上限，中等高度维持 `roomy` 顶/底栏，矮列表绝不超过 `list.height - 1`；补全短列表回归测试。

### P2-6 · Track E：`Prompt::move_up`/`move_down` 跨 `&&&`/`+++` 块边界移动未计入 `line_gutter` `[复核后保留既有契约]`

- **位置**：`src/app/prompt/navigation.rs`、`src/app/prompt/block/tests.rs:524-546`
- **关键点**：初审认为跨块边界移动应计入 `block_gutter`。
- **复核结论**：运行全量回归测试时，`app::prompt::block::tests::block_top_border_row_is_skipped_by_navigation_and_kept_in_view_when_scrolling_up` 明确约束了 Prompt 的既有交互契约——跨块边界上下移动保持**正文文本列偏移**（块外第 3 列下移到块内正文第 3 列，屏幕单元格为 `3 + gutter(1) = 4`），而列表悬挂缩进 `hang` 才做屏幕列对齐。经复核确认此项为合理既有设计，保持 `navigation.rs` 仅按 `hang` 对齐，不破坏既有块导航行为。

---

## P3（低优一致性、规范与文档同步）

### P3-1 · Track B & E：围栏代码块识别统一复用 `markdown::fence_delimiter` `[已修复]`

- **位置**：`src/ui/markdown.rs`、`src/app/prompt/wrap.rs`、`src/ui/markdown/tests.rs`、`src/app/prompt/wrap/tests.rs`
- **关键点**：`ui/markdown.rs` 与 `wrap::fence_lines` 原仅用 `is_fence` 识别 ```` ``` ````，与 `blocks.rs` 的 `fence_delimiter` 不一致。
- **修复结果**：两者统一复用 `crate::app::markdown::fence_delimiter` 跟踪 `(marker, length)`，完整兼容 `~~~` 与 4 反引号嵌套围栏；补全测试。

### P3-2 · Track B：`ui::style::tests` 模板字段色板防撞色守护集合不完整 `[已修复]`

- **位置**：`src/ui/style/tests.rs`
- **关键点**：`style.rs` 注释声明避开 8 类既有语义色，测试 `reserved` 数组原仅校验 3 项。
- **修复结果**：在保持用户已确认的 8 个 256 色色相不变的前提下，将 `reserved` 扩展为全部 9 项保留色（`Yellow`、`Cyan`、`LightRed`、`LightGreen`、`LightBlue`、`LightMagenta`、`Indexed(208)`、`Indexed(218)`、`Indexed(141)`）。

### P3-3 · Track D：Todo `@` 面板在隐藏态按键未滚回编辑行；`CommandItem::Stacked` 未处理 `placeholder/disabled` 置灰 `[已修复]`

- **位置**：`src/app/update/todo/key.rs`、`src/ui/widgets/command_panel/items.rs`、`src/app/update/todo/tests/type_panel.rs`、`src/ui/widgets/command_panel/tests.rs`
- **修复结果**：`apply_type_panel_key` 命中非 `Esc` 且未提交退出的面板操作时顺带调用 `state.todo.scroll_to_edit()`；`CommandItem::Stacked` 在 `placeholder == true` 时同步以 `style::muted()` 置灰图标与标签；补全测试。

### P3-4 · Track A & E：测试模块组织与覆盖补全 + Feature 文档同步 `[已修复]`

- **位置**：
  - `src/app/prompt/wrap.rs` → `src/app/prompt/wrap/tests.rs`
  - `src/app/update/chat/tests/retry.rs`
  - `docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/{design.md,task.md,review.md}`
- **修复结果**：
  - 将 `wrap.rs` 内联测试迁出至独立 `src/app/prompt/wrap/tests.rs`（主文件 199 行）；
  - 在 `src/app/update/chat/tests/retry.rs` 补全 BTW `on_btw_delta`/`on_btw_finished` 与 `chat_bar` `task_loading` 重连渲染断言；
  - 全面同步更新 `design.md`、`task.md` 与本 `review.md`。

---

## 修复后验证汇总

- **规范核查**：
  - 生产代码变更零 `unwrap()` / `expect()` / `println!` / `eprintln!`；
  - 所有修改的生产代码文件均 `<= 996` 行（严格满足 `<= 1000` 上限）；所有修改的测试文件均 `<= 1068` 行（严格满足 `<= 1500` 上限）；
  - 用户可见 UI 文案全英文。
- **静态检查与测试**：
  - `cargo fmt --check`：通过；
  - `cargo clippy --all-targets -- -D warnings`：通过（0 errors）；
  - 全受影响模块测试（覆盖 `chat::transport::tools`、`chat::client`、`chat::events`、`event::chat::tests::compact`、`cli::session`、`app::update::chat`、`detect::tests`、`ui::main_content::lx::chat_bar`、`ui::markdown`、`ui::style`、`ui::right_panel::todo`、`app::update::todo`、`ui::widgets::command_panel`、`app::paste::folded`、`app::prompt`、`app::state::lx`、`event::standalone`、`event::tests::paste_menu`、`event::mouse::tests::type_panel`、`ui::right_panel::prompt`、`ui::main_content::lx::input`、`terminal::tests`）：**1943 passed, 0 failed**。

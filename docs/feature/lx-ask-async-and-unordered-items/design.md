# `ask` 移除展示编号前缀 + 异步提问（`ask_async`）技术设计文档

> **状态**：已实现并完成 P0–P3 审查修复
> **归属目录**：`docs/feature/lx-ask-async-and-unordered-items/`
> **关联文档**：`docs/feature/lx-ask-async-and-unordered-items/task.md`、`docs/feature/lx-ask-async-and-unordered-items/review.md`
> **依据**：`lx-grill` 三轮盘问已确认的全部边界；本地 codegraph / codebase-memory 检索结果；最新 Codex `request_user_input_async`（PR [#42178](https://github.com/openai/codex/pull/42178)）与本地 `codex-main` 实现。
> **涉及模块**：`src/chat/tools/ask.rs`、`src/chat/tools/schema.rs`、`src/chat/tools/types.rs`、`src/chat/tools/output.rs`、`src/chat/prompt.rs`、`src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/executor.rs`、`src/event/chat/{ask,host,mod,steer,background_reports}.rs`、`src/app/state/lx/{ask,ask/queue,chat}.rs`、`src/app/update/chat/{ask,mod,view}.rs`、`src/app/state/lx/chat/tool_view.rs`、`src/ui/main_content/lx/{ask.rs,ask/render.rs,history/tool/ask.rs,input.rs}`、`src/ui/text/agent.rs`、`src/ui/tab_bar.rs`。

---

## 1. 背景、代码事实与目标

### 1.1 任务一：移除 ask 面板 item 与顶部 tab 的显式编号前缀

经 codegraph / codebase-memory 全链路核查（`Turing` 检索结论，已人工复核）：

- `ask` 面板的选项列表与顶部 tab **当前不存在任何排序代码**，全部严格保持模型传入 `Vec<AskQuestion>` / `Vec<AskOption>` 的原始顺序：
  - 解析：`src/chat/tools/ask.rs:123-146` 按数组原序构造 `Vec<AskQuestion>`；`parse_options` 按原序写入 `Vec<AskOption>`。
  - 状态：`src/app/state/lx/ask.rs:89-115` `AskState::new` 原样保存 `questions`，`selected` 按勾选顺序保存。
  - 布局：`src/ui/main_content/lx/ask.rs:623-712` `place_tabs` 按 `0..tab_len()` 顺序摆放；`rows_model`（`715-766`）直接 `enumerate()` 选项并追加末尾 `OtherDivider` + `Other`。
  - 渲染：`src/ui/main_content/lx/ask/render.rs:116-163` `draw_tabs` 按 `lay.tabs` 顺序绘制；`191-210` `draw_rows` 按行模型原序绘制。
  - 历史卡片：`src/app/state/lx/chat/tool_view.rs:264-304` 与 `src/ui/main_content/lx/history/tool/ask.rs:30-65` 均按输入数组顺序生成 `Q1/A1...`。
  - 唯一有序容器：`AskAnswers = BTreeMap<String, Vec<String>>`（`src/chat/tools/ask.rs:69`）仅作 `id -> answers` 映射，`answered_result`（`:402-415`）仍按原始 `questions` 切片顺序组装，不参与展示顺序。
- 用户看到的“有序排序”来源是**显式编号前缀**，而非排序算法：
  1. 顶部 tab：`tab_label` 生成 `" {icon} {index + 1} {short} "`（`src/ui/main_content/lx/ask.rs:605-619`），含 `index + 1` 编号；末尾 `Submit` tab 无编号。
  2. 选项行：`draw_option_label` 绘制 `" {index + 1}. "` 序号前缀（`src/ui/main_content/lx/ask/render.rs:254-261`），当前前缀列为 `ROW_PREFIX_OPTION = 9`（游标 2 + 编号 3 + 标记 3 + 空格 1）。
  3. `Submit` 汇总页：`draw_review_header` 与 `draw_review_question` 使用 `" {n}. {header}"` 与 5 列缩进（`render.rs:604-661`），同样带有编号。
  4. 历史卡片：`nodes()` 生成 `Q{n}:` / `A{n}:` 前缀（`src/ui/main_content/lx/history/tool/ask.rs:29-65`、`src/ui/text/agent.rs:729-737`），属于历史问答序号，不在本次弹窗排序范围。
- 外部 ACP elicitation：`parse_elicitation_form`（`src/chat/hybrid/acp/elicitation.rs:356-456`）遍历 `serde_json::Map`。当前 `serde_json = "1.0"` 未启用 `preserve_order`（`Cargo.toml:24`、`Cargo.lock:4235-4245`），`Map` 内部为 `BTreeMap`，因此外部 MCP 题目的 `properties` 会按 key 字母序重排；这是**上游 schema 有序问题**，与本次“移除显式编号”不是同一诉求，本次不引入 `indexmap`（见 §2 风险与不变量）。

**本次交付范围（任务一）**：

1. 移除顶部 tab 的序号前缀：`tab_label` 由 `" {icon} {n} {short} "` 改为 `" {icon} {short} "`；`a::ASK_TAB_SUBMIT` 保持不变；单题单选无 tab 逻辑不变；超宽滑窗 `place_tabs` 逻辑不变，宽度按新文案重新计算。
2. 移除选项行序号：`draw_option_label` 不再绘制 `"{n}. "`，首行前缀压缩为游标 `❯ ` + 单选/多选标记 + 空格；同步收紧 `ROW_PREFIX_OPTION` 常量与相关列宽计算（`src/ui/main_content/lx/ask.rs:52-53`、`render.rs:235-269`、`wrap` / `option_text_width` / `rows_model` / 命中矩形必须同源）。
3. `Submit` 汇总页移除编号：`draw_review_header` 的 `" {n}. {header}"` 改为 `" {header}"`；题干/答案缩进从 5 列收紧（或保持统一缩进常量），对应 `review_answer_lines` 宽度同步。
4. 所有既有行为（键盘 `1..9` 数字快捷键、`AskHit::Option(index)`、`↑/↓` 高亮、预览区、历史卡片 `Q1/A1`）语义不变，只改展示，不改数据结构与顺序。
5. 更新受影响测试与 `docs/standards/tui-design-requirements.md` 中 ask 面板文案/前缀描述（如存在编号描述）。

> 决策记录：用户已确认选择「移除显式编号前缀」；不引入 `indexmap` / `serde_json preserve_order`；面板顺序仍严格跟随模型传入顺序。

### 1.2 任务二：异步提问 `ask_async`（参考最新 Codex）

#### 1.2.1 Codex 事实与启发

- 最新 Codex（PR [#42178](https://github.com/openai/codex/pull/42178)）合入 `request_user_input_async`，与阻塞式 `message_user.request_user_input` 构成双轨：
  - `request_user_input_async` 参数为 `{ questions: [{ title, options? }] }`；handler 校验后构造 `TurnItem::AgentMessage { delivery: Some(AgentMessageDelivery::Async), questions }`，**立即返回 `{"accepted":true}`**，主 turn 继续执行（本地证据：`codex-main/codex-rs/core/src/tools/handlers/request_user_input_async.rs:22-154`）。
  - 仅 root thread 可用（子 agent 不注册）；Plan 模式等强依赖决策仍使用阻塞通道，避免 Codex issue [#67354](https://github.com/openai/codex/issues/67354) 的误用。
  - 答案路径：TUI `bottom_pane/async_questions` 不抢焦点（`mod.rs:2` "arrival never steals focus"），以通知展示，快捷键展开内联编辑器；提交走 `<send_user_message_question_reply>` 包裹（`AnsweredQuestion::render`，`context-fragments/src/answered_question.rs:41-57`），队列/流式状态走 `queue_user_message(UserMessageSource::QuestionAnswer)` 或直接 `submit_user_message`，**仅在投递被接受后 `accept_answer()` 移除当前题**（`chatwidget/questions.rs:170-195`）。
  - `QuestionState` 维护 `pending`、`seen_ids`、`answered_ids`（`async_questions/mod.rs:53-59`）防止历史重放复活已答题；未展开时 30s 倒计时，展开即 `snooze_auto_resolution()` 暂停；live turn 结束时 `take_pending_drafts()` 回收未发送草稿并 `clear_pending()`（`state.rs:68-92, 218-228`）；稳定题号 `["request_user_input_async", message_id, index]`。
- 对 lx-tui 的启发：
  - 保留同步 `ask`（强依赖决策、Plan/grill 场景）不破坏；新增 `ask_async` 工具，只在主 agent 工具面注册；
  - 异步题挂起状态与主阻塞 `ask` 分离，不占用 `lx.ask` 主槽位；
  - 答案以结构化问答卡片回投（不污染用户输入历史），复用现有 `pending_steers` / step 边界注入与 DB 工具调用落库；
  - 通知不抢焦点，展开复用现有 `AskLayout` / `AskState` 状态机，关闭后回到原输入框草稿。

#### 1.2.2 已锁定的边界（Grill-Me 三轮确认）

| 编号 | 决策主题 | 已确认方案 |
| :--- | :--- | :--- |
| **G1** | 排序诉求 | 移除选项行与顶部 tab 的显式编号前缀；不引入排序库；面板仍严格保持模型传入 Vec 顺序 |
| **G2** | 异步工具形态 | **双轨**：同步 `ask` 保留阻塞语义；新增 `ask_async`，仅主 agent（Main / ExecMain）注册，子 agent / Explorer / Executor 不暴露 |
| **G3** | 答案回投 | 复用合成用户消息 / `pending_steers` step 边界注入；忙时在当前轮 step 边界注入，空闲时开启新 turn；投递成功后才消解 pending 题 |
| **G4** | 交互形态 | 异步题到达不抢焦点：窗格底部/通知条提示 `● N pending question(s)` + 标签页 `?` 标记；`Enter` 或点击展开现有 ask 面板，`Esc` 收起；原输入草稿不动 |
| **G5** | 生命周期 | 跨 turn 保留，不自动提交、不自动倒计时清理；用户可随时作答或独立取消 |
| **G6** | 取消语义 | 异步题独立取消并标记 `dismissed`，**绝不打断主 agent 轮次**；主轮停止仍走原双击 Esc/Stop 路径 |
| **G7** | 历史与归类 | 答案在历史区渲染为结构化问答卡片，不进入 `prompt_history` 输入历史；模型拿到结构化 `{"answers":{"<id>":{"answers":[...]}}}` 呈现 |
| **G8** | 存储模型 | 挂 `PaneLx`：复用 `AskState` 增加 `async_mode: bool`（及稳定题 ID/call_id），新增 `async_asks` 队列/槽位与现有 `ask`/`ask_queue` 分离；不新增 DB 表/列，崩溃恢复由现有工具 `interrupted` 逻辑兜底 |
| **G9** | 并发上限 | 同一窗格最多 4 道待答异步题（与 `MAX_ASK_QUESTIONS = 4` 一致）；超限 `ask_async` 直接返回 `Failed { code: "too many pending async asks" }`，不排队不静默丢题 |
| **G10** | 上下文提醒 | 通知条常驻不闪烁；主 agent 下一个 step 边界若仍有未答异步题，注入 system/user context `N pending question(s)` 提醒（不阻塞，不重复刷屏） |

---

## 2. 架构原则与不变量

1. **app 纯状态 / ui 纯渲染**：异步题状态迁移只在 `src/app/state/lx/ask.rs` 与 `src/app/update/chat/ask.rs`，只登记 `Effect`；`ui/` 只读绘制。
2. **同步 ask 零回归**：`ask` 的阻塞语义、`ChatStreams.asks` 单挂起契约、Esc 双击取消整轮、`Effect::AnswerAsk` 等行为完全保留；`ask_async` 使用独立通道与独立状态，互不占用。
3. **顺序唯一来源**：`questions` / `options` 均按模型传入 `Vec` 顺序展示与回投；不得新增排序或 `BTreeMap` 展示消费；`AskAnswers` 仅作为 `id -> answers` 映射。
4. **不伪造答案**：未作答/取消/超限绝不返回空答案数组；`ask_async` 立即返回的 `{"accepted":true}` 不得被解释为已回答。
5. **投递后再消解**：只有系统成功把答案注入对话（`pending_steers` 被消费 / 新 turn 创建成功）后才从 `async_asks` 移除该题；失败保留 pending 并向窗格 toast 告警。
6. **不破坏草稿**：展开/收起异步面板全程不改 `Lx.input` / `Lx.cursor` / 撤销栈；编辑缓冲仍用 `AskEditor`。
7. **有界**：复用既有 `MAX_ASK_*` 上限；pending 数量上限 4；单次注入文本有现有工具结果 64 KiB 回放上限约束。
8. **仅主 agent 暴露**：`TOOL_NAMES` 可含 `ask_async`，但 `filter_tools_*` / 角色工具面过滤必须确保子 agent 与 Plan 强决策模板不注册 `ask_async`。

---

## 3. 详细技术设计

### 3.1 任务一：移除展示编号前缀（精确落点与关键代码）

#### 3.1.1 顶部 tab 标签

`src/ui/main_content/lx/ask.rs:605-619` 当前：

```rust
fn tab_label(ask: &AskState, index: usize) -> String {
    match ask.questions.get(index) {
        Some(question) => {
            let icon = if ask.is_question_answered(index) {
                a::ASK_TAB_DONE
            } else {
                a::ASK_TAB_TODO
            };
            let short = truncate_to_width(question.header.trim(), MAX_TAB_HEADER_COLS);
            format!(" {icon} {} {short} ", index + 1)
        }
        None => a::ASK_TAB_SUBMIT.to_string(),
    }
}
```

改为：

```rust
fn tab_label(ask: &AskState, index: usize) -> String {
    match ask.questions.get(index) {
        Some(question) => {
            let icon = if ask.is_question_answered(index) {
                a::ASK_TAB_DONE
            } else {
                a::ASK_TAB_TODO
            };
            let short = truncate_to_width(question.header.trim(), MAX_TAB_HEADER_COLS);
            format!(" {icon} {short} ")
        }
        None => a::ASK_TAB_SUBMIT.to_string(),
    }
}
```

- `place_tabs`（`623-712`）完全基于 `tab_label(ask, i).width()` 计算宽度与滑窗，无需改算法，自动适配文案缩短后的总宽与命中矩形。
- `draw_tabs`（`render.rs:116-163`）沿用按 `lay.tabs` 顺序绘制，`is_question_answered` / `active` 判定不变。
- `MAX_TAB_HEADER_COLS = 18` 不变；因去掉 `n ` 两列，可显示 header 有效列数自然增加。
- 同步 `src/ui/main_content/lx/ask/tests.rs:140-166` 的期望（去掉编号）及 `:169-236` 滑窗断言的宽度边界。

#### 3.1.2 选项行与列宽常量

当前 `src/ui/main_content/lx/ask.rs:52-55`：

```rust
/// 预设选项行前缀列数：`❯ 1. (•) ` = 游标 2 + 编号 3 + 标记 3 + 空格 1。
const ROW_PREFIX_OPTION: u16 = 9;
/// `Other...` 行前缀列数：`❯ ( ) ` = 游标 2 + 标记 3 + 空格 1（与 `LX_ASK_EDITOR_INSET` 同源）。
const ROW_PREFIX_OTHER: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
```

改为：

```rust
/// 预设选项行前缀列数：`❯ (•) ` = 游标 2 + 标记 3 + 空格 1；
/// 与 `Other...` 行（`❯ ( ) `）共用同一 6 列前缀，不再为编号预留 3 列。
const ROW_PREFIX_OPTION: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
/// `Other...` 行前缀列数：`❯ ( ) ` = 游标 2 + 标记 3 + 空格 1（与 `LX_ASK_EDITOR_INSET` 同源）。
const ROW_PREFIX_OTHER: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
```

> 注：需先核对 `LX_ASK_EDITOR_INSET` 的实际值是否为 6（`src/tiling.rs`）；若不是 6，则显式定义 `const ROW_PREFIX_OPTION: u16 = 6;` 并在调用处对齐 `render.rs`。文档实施阶段须以实际常量为准，禁止两处漂移。

`src/ui/main_content/lx/ask/render.rs:222-274` 当前首行绘制游标 + `"{index}. "` + 标记：

```rust
if line == 0 {
    if pointed {
        grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
    }
    let meta_style = if selected || pointed { style::accent() } else { style::muted() };
    let number = format!("{}. ", index + 1);
    grid.put_clipped(rect.x.saturating_add(2), rect.y, &number, meta_style, rect.width.saturating_sub(2));
    let multi = ask.question().is_some_and(|question| question.multi_select);
    grid.put_clipped(rect.x.saturating_add(5), rect.y, option_marker(multi, selected), meta_style, rect.width.saturating_sub(5));
}
```

改为（去掉编号，标记直接位于游标后 2 列）：

```rust
if line == 0 {
    if pointed {
        grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
    }
    let meta_style = if selected || pointed { style::accent() } else { style::muted() };
    let multi = ask.question().is_some_and(|question| question.multi_select);
    grid.put_clipped(
        rect.x.saturating_add(2),
        rect.y,
        option_marker(multi, selected),
        meta_style,
        rect.width.saturating_sub(2),
    );
}
```

- `body_x = rect.x + ROW_PREFIX_OPTION`、`body_w = rect.width.saturating_sub(ROW_PREFIX_OPTION)`、`option_text_width(width)`（`ask.rs:780-782`）与 `rows_model` 的 `OptionLabel` 折行 `wrap(option.label.trim(), opt_w)` 自动共用新常量，视觉前缀和续行缩进、鼠标命中（`line.rect`）保持同源。
- 文档注释头 `src/ui/main_content/lx/ask.rs:6-25` 中的示意图与 `ROW_PREFIX_OPTION` 说明同步更新。
- 数字快捷键 `1..9`（`src/app/update/chat/ask.rs:155-169`）**保留**，仅 UI 不显示 `1.` 编号；用户按数字仍可直选第 N 项（不破坏现有键位契约），底栏提示 `1-N` 保留。

#### 3.1.3 `Submit` 汇总页去编号

`src/ui/main_content/lx/ask/render.rs:604-661`：

- `draw_review_header` 当前 `let title = format!(" {}. {}", index + 1, question.header.trim());` → 改为 `format!(" {}", question.header.trim())`；图标 `{icon}` 仍在 `rect.x + 2`，标题移到 `x + 2`（或保持 `title_x = x + 1` 与前缀一致），避免无编号后出现悬空缩进。
- `draw_review_question` / `draw_review_answer` 的 5 列缩进（`x + 5`、`w = rect.width - 5`）与 `review_answer_lines`（`ask.rs:768-777`，调用处 `ans_w = width - 5`）统一改为新常量（例如 `REVIEW_INDENT = 2` 或与 header 对齐），确保 `rows_model(is_confirm)` 的折行宽度与 `draw` 同源，无越界/错位。
- 无编号后 `Submit` 汇总中仍按 `index + 1` 的 `questions` 原序排列，仅视觉去掉序号。

#### 3.1.4 `ask` 面板历史卡片不在此次改动

`history/tool/ask.rs` 的 `Q1:` / `A1:` 属于历史问答标记，且用户明确“弹出面板的 item + 顶部 tab”，本次不改；若后续需要，可单独移除 `a::ask_question_prefix` 序号。

---

### 3.2 任务二：异步提问 `ask_async`

#### 3.2.1 工具 Schema 与校验

- `src/chat/tools/ask.rs`：
  - 新增稳定工具名常量 `pub const ASK_ASYNC_TOOL: &str = "ask_async";`。
  - 复用 `AskQuestion` / `AskOption` / `AskAnswers` / `parse_arguments` 校验内核；新增 `parse_async_arguments(arguments_json)`：接受与 `ask` 相同的 `{ questions: [...] }` 结构（`id` 可选自动补 `q1..qN`，`header`/`question` 必填，`options` 0..=4，`multi_select`、`preview` 同规则），上限全部复用 `MAX_ASK_*`（`MAX_ASK_QUESTIONS = 4` 同时作为单次题目上限和窗格 pending 上限）。
  - 增加 `async_answered_result` 或复用 `answered_result` 的模型可见/落库结构（见 §3.2.6）。
- `src/chat/tools/schema.rs`：
  - `TOOLS` 中新增 `ToolSpec::new(ASK_ASYNC_TOOL, "...", ask_askync_parameters)`（研发阶段定名）；描述为英文，明确：
    - 提交 1-4 道问题给用户，**立即返回 `{"accepted":true}`** 并不阻塞当前轮；主 agent 应继续独立工作，不要轮询或用普通文本重复提问。
    - 用户答案到达后以结构化结果注入后续上下文；不要用它询问阻塞性权限（权限用现有审批通道）；强依赖决策优先使用同步 `ask`。
    - 选项 0-4、推荐放首位、UI 自动提供自由输入；`preview` 规则与 `ask` 相同。
  - 参数 schema 与 `ask` 共享 builder 或抽出 `ask_questions_parameters()`，避免重复漂移。
- `src/chat/tools/types.rs`：`TOOL_NAMES` 增加 `ASK_ASYNC_TOOL`；`ToolExecutionResult` 可新增 `AskAsyncAccepted` 或复用新的 variant（见 §3.2.6），保证 `format_for_model` 能输出 `{"accepted":true}`。

#### 3.2.2 工具面（仅主 agent）

- `src/chat/agent/mod.rs` 的工具面过滤（Main / ExecMain / Explorer / Executor）中，将 `ask_async` 仅加入 Main 与 ExecMain（若 ExecMain 具备主会话能力）；Explorer / Executor 子代理工具列表剔除 `ask_async`。
- `src/chat/agent_loop/executor.rs` 对 `ask_async` 返回不可由通用执行器执行（与 `ask` 同路径，由 `agent_loop` 内联处理）。
- Plan 模式工具过滤（`filter_tools_for_work_mode`）：`ask_async` 不替代阻塞决策工具；Plan 强决策保持不变，是否在 Plan 下隐藏 `ask_async` 由提示词约束并在校验层拒绝子 agent 即可（实现时按现有工具面测试锁定）。

#### 3.2.3 `agent_loop` 非阻塞处理

在 `src/chat/agent_loop/mod.rs` 的 `ASK_TOOL` 分支之后新增 `call.name == ASK_ASYNC_TOOL` 分支（当前精确位置约 `:1033-1062`）：

```rust
} else if call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL {
    match crate::chat::tools::ask::parse_async_arguments(&call.arguments_json) {
        Err(failure) => failure.into_result(Vec::new()),
        Ok(questions) => {
            // 交给事件层登记 pending 异步题；不 await 用户答案。
            match host.ask_user_async(call.call_id.clone(), questions.clone()).await {
                Ok(()) => crate::chat::tools::ask::async_accepted_result(&questions, &call.call_id),
                Err(HostError::Cancelled) => {
                    let _ = host.finish_tool(ticket, ToolOutcome::Cancelled, None).await;
                    cancel_unstarted(&mut host, remaining.map(|item| item.call)).await;
                    return interrupted_turn(usage, billing, throughput);
                }
                Err(HostError::Failed { code }) => {
                    // 上限/同窗格冲突：作为普通工具失败回给模型，本轮继续。
                    ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())
                }
            }
        }
    }
}
```

- `AgentHost` trait 新增 `ask_user_async(&mut self, call_id: String, questions: Vec<AskQuestion>) -> Result<(), HostError>`；通过 `AgentHostRequest::AskUserAsync`（带 `reply: oneshot::Sender<Result<(), HostError>>`）拿到 **登记结果**（不是答案）；事件层成功把题挂到 `PaneLx.async_asks` 后立刻回 `Ok(())`，loop 立即 `finish_tool(Executed(accepted))` 并继续下一步采样。
- `finish_tool` 落库：`ToolExecutionResult::AskAsyncAccepted { questions }` 的 `to_result_json` 应自包含待答问题（含 `call_id`、`id`、`header`、`question`、`options`/`preview` 可选）以便重载和历史卡片渲染为 pending/answered 两态；`format_for_model` 只输出 `{"accepted":true}`（对齐 Codex），**不**在这里输出答案。
- 答案到达后，不再走原 `finish_tool` 的 oneshot 回执（原工具调用已经 `completed` 并返回 `accepted`）；答案通过新的 synthesis 注入（见 §3.2.5）。

#### 3.2.4 状态模型（PaneLx，不新增 DB 表）

`src/app/state/lx.rs` 当前字段（约 `:291-293`）：

```rust
pub ask: Option<AskState>,
pub ask_queue: VecDeque<AskState>,
```

新增分离槽位：

```rust
/// 异步提问待答队列（不占主 `ask` 槽位、不阻塞输入）。
pub async_asks: VecDeque<AskState>,
/// 正在展开作答的异步题（源槽弹出后暂存于此，收起/取消时回放）。
pub async_ask_active: Option<AskState>,
```

> 实现取舍：为复用现有 `ui/main_content/lx/ask.rs` 渲染与 `app/update/chat/ask.rs` 按键路由，展开的异步题可直接放入 `lx.ask` 作为当前活动面板，并设 `AskState.async_mode = true`；收起/取消时把该题放回 `async_asks` 队首（或保持独立槽位），从而不复制一套渲染/输入状态机。推荐：
> - `PaneLx.async_asks: VecDeque<AskState>` 为唯一持久待答源（最多 4）；
> - 展开时 `lx.ask = Some(async_asks.pop_front())` 且 `ask.async_mode = true`；
> - `ask` 完成/取消时：`async_mode` 分流到异步提交路径（不发 `Effect::AnswerAsk` 给同步 `ChatStreams.asks`，改发 `Effect::AnswerAsyncAsk` 并回投），不触发主轮 `Esc` 双击取消；
> - `lx.ask` 为空且 `async_asks` 非空时，通知条显示 `● N pending question`；
> - 同步题与异步题共存：若同步 `ask` 正在显示，异步题到达也只进 `async_asks` 排队，绝不覆盖同步面板。

`AskState` 增加字段（`src/app/state/lx/ask.rs:35` 附近）：

```rust
/// 是否为异步提问（由 `ask_async` 工具或外部异步入口创建）。
pub async_mode: bool,
/// 异步题在窗格内的稳定标识（`call_id` + 题序号，防止历史重放重复展示）。
pub question_ref: Option<String>,
```

- `AskState::new` 保持默认 `async_mode: false`、`question_ref: None`；新增构造器 `AskState::new_async(key, call_id, questions)` 或 `with_async(call_id)` 设置 `async_mode=true`。
- `Lx::push_ask` / `push_async_ask` / `pop_active_ask` / `promote_next_ask` / `clear_all_asks` 同步处理 `async_asks`：
  - 新增 `push_async_ask(ask) -> Result<(), AskAsyncPushError>`（超过 `MAX_PENDING_ASYNC_ASKS = 4` 返回 `TooMany`）；
  - 会话切换 / `/new` / 窗格删除时清空 `async_asks`（不唤醒主轮，异步题无阻塞 sender）；
  - `clear_all_asks` 一并清理 `async_asks`。

#### 3.2.5 事件层登记、答案注入与消解

1. 登记（`src/event/chat/ask.rs` 新增或扩展）：
   - `request_async(state, key, call_id, questions, reply)`：
     - 校验 `pane.lx.chat` 归属；超上限或同 `call_id` 重复 → `reply.send(Err(Failed{code: "too many pending async asks"}))`；
     - 构造 `AskState::new_async(...)`，按现有输入框宽度初始化 `resize_editor`；
     - `pane.lx.push_async_ask(ask)?`；`reply.send(Ok(()))`；不写 `ChatStreams.asks`（独立于同步 ask）。
2. 答案提交（`app/update/chat/ask.rs::submit_all` 分流）：
   - 当 `ask.async_mode == true`，提交仍走同一答案组装逻辑（`BTreeMap` 由原序 `questions.iter().enumerate()` 生成），但推入新 `Effect::AnswerAsyncAsk { pane, key, call_id, answers }`；**不补偿** `compensate_turn_clock`（异步等待不计入主轮），不调用 `cancel_or_escape` 的同步 `escape_stop`。
   - 收起而非提交（Esc / 关闭面板）：保留各题草稿与选择，放回 `async_asks` 队首，不产生答案；仅当显式取消该异步题时才 `dismiss`。
3. 注入与消解（`src/event/chat/mod.rs` 效应泵 + 新 `src/event/chat/ask_async.rs`）：
   - 找到该题 `AskState`（由 `Effect` 携带的 `call_id` 匹配 `pane.lx.async_asks` 或重新从 state 中取出 `question_ref`），组装与同步 `ask` 一致的 `answered_result(&questions, &answers)` 结果 JSON（模型可见 `{"answers":{...}}`）。
   - 构造合成的用户侧注入消息（结构化问答卡片，不污染输入历史），例如 `<user_answer call_id="...">{"answers":{...}}</user_answer>`，并写入 `AppState` 的待注入队列；投递策略复用现有后台汇报/steer 机制：
     - 若主会话当前忙碌（`RequestState != Idle` 或存在运行中工具循环）：推入 `pane.lx.chat.pending_steers` 或新增 `pending_async_answers: VecDeque<PendingAsyncAnswer>`，在下一 step 边界由 `host.has_pending_steers()`/`RuntimeStateUpdates` 注入；
     - 若主会话空闲：触发一次新的合成 turn（复用现有 background_reports 的空闲唤醒路径，注意不覆盖用户正在输入的 `Lx.input` 草稿）。
   - **投递成功后才移除**：在 `pending_*` 被消费、且新合成消息/DB 记录写入成功后，从 `async_asks` 移除该题；若投递失败（如窗格已关闭/会话已删除），保留题在当前窗格并 toast 提示，不强删。
   - 记录 `answered_ids` / `seen_ids`（内存态即可，或复用 DB `agent_tool_call` 的 `result_json` 落答案），防止重启重载时已答题再次复活成 pending。
4. 主轮取消/停止：`ChatStreams.cancel` **不触碰** `async_asks`（异步题不该被主轮取消）；仅窗格关闭/会话结束清理所属窗格异步题。显式取消某道异步题：弹出后直接从 `async_asks` 移除，写 `dismissed` 状态（可由 `Effect::DismissAsyncAsk` 落到工具卡片/DB 标记，或仅内存标记 + 卡片文案）。

#### 3.2.6 历史与卡片呈现

- `src/app/state/lx/chat/tool_view.rs`：新增 `AskAsyncDetailView` 或扩展 `AskDetailView` 带 `accepted: bool` / `answered: bool`；`from_result_json` 能从 `ask_async` 的 `result_json` 解出：
  - 刚调用时：`{"tool":"ask_async","accepted":true,"questions":[{id,header,question,answers:[]}]}`；
  - 用户作答并注入后：更新同一工具卡片的 detail 为 `answered=true` + 答案数组，或新增一张 `◆ User answered` 系统事件/问答卡片（与用户已确认的「结构化问答卡片，不入输入历史」一致）。
- `src/ui/main_content/lx/history/tool/ask.rs`：在 `ToolCallView` 中识别 `ask_async`，运行/待答态显示 `■ Ask · pending`（或 `waiting for your answer`），已答后复用现有 `Qn/An` 节点；不展示 `preview`。
- 系统事件/卡片渲染入口复用现有 `system_event_cards` / `notice` 机制，确保 `prompt_history` 不含答案文本。

#### 3.2.7 TUI 通知条与展开/收起

- 通知条位置：在 `lx` 窗格内容区底部（`ui/main_content/lx.rs` 布局中 `input` 上方或 `chat_bar` 同水平区域），仅在 `async_asks` 非空且当前未展开面板时显示：
  - 文案常量放 `src/ui/text/agent.rs`：`ASK_ASYNC_NOTICE` / `ask_async_notice(count, header)` → `snippet` 如 `● 1 pending question · Enter to answer`，右侧可带 `esc dismiss` 提示；样式 `style::accent()` 圆点 + `muted` 文本或复用 `chat_bar` 既有键位提示风格。
  - 不抢焦点、不闪动、不覆盖原输入框内容。
- 交互：
  - 全局键盘路由：当 `storage.async_asks` 非空且当前没有模态/输入上下文冲突时，`Enter` 在**空输入且焦点在 lx 窗格**？需避免与输入框发送冲突：用户已确认「通知条 + Enter/点击展开」，实现上可将 Enter 限定为：焦点在通知条/无文本输入时，或在 lx 窗格按专用组合键（如 `Ctrl+Q` / `Alt+Enter`）展开，**不能抢占正常输入框 Enter 发送**。本设计推荐：点击通知条任意处、或在 lx 窗格 **输入框为空时按 `Enter`** 展开；有草稿文本时 `Enter` 仍发送消息，避免误触。同时保留点击标签页 `?` 或通知条作为主要入口。
  - 展开：把 `async_asks.pop_front()` 放进 `pane.lx.ask`（`async_mode=true`），现有 `AskLayout` / `draw` / 按键/鼠标路由直接工作；隐藏通知条。
  - 收起（`Esc` 一次，非编辑态）：把当前题放回 `async_asks` 队首，`pane.lx.ask = None`，恢复原输入框（`Lx.input` 从未动过）；编辑态 `Esc` 仍只退出编辑（沿用现有规则）。
  - 取消该题（`Ctrl+C` / 通知条右键/双击 Esc 待命？）：按 G6「异步题独立取消，不打断主轮」，在展开面板中用独立键位（推荐 `Ctrl+D` 或 `Esc` 双击待命期间仅 dismiss 本题）取消；同步 `ask` 的 Esc 双击仍取消整轮。
- 标签页 `?` 标记：`has_pending_ask()` 将同时检查 `lx.ask.is_some() || !lx.async_asks.is_empty()`（`src/ui/tab_bar.rs:32-40, 210-224`），异步题未答时标签也显示 `?`。

#### 3.2.8 系统提示与步边界提醒

- `src/chat/prompt.rs`：
  - 工具清单加入 `ask_async`；新增英文段落：
    - `ask` blocks the turn until the user answers; use it when the next step truly depends on the answer.
    - `ask_async` returns `{"accepted":true}` immediately and does NOT block the turn; ask only questions whose answers can arrive later (preferences, background confirmations). Continue independent work after calling it; do not poll, do not repeat the question as plain text, and do not wait for the answer in the same turn.
    - Both tools share question shape; prefer one question, options recommended first, no "Other" option.
  - **`PROMPT_VERSION` 递增**（具体值实现时按当前版本 +1，并在测试中锁定）。
  - 同步提示预算测试（系统提示 ≤12 KiB、完整 ≤16 KiB、单条 system ≤2000 UTF-16 单位；见 `docs/standards/code-writing-standards.md:24-26`）。
- 步边界提醒（G10）：在 `agent_loop` / `host.has_pending_steers` 或 `RuntimeStateUpdates` 注入路径中，若当前 `pane.lx.async_asks` 非空，向当前上下文附加一条简短英文 system/user 提醒：`Pending async questions: N (user will answer later). Continue working; do not repeat them.`；下一 step 若仍非空可刷新计数但不重复堆叠，避免 token 浪费。

---

## 4. 关键文件改动一览

| 文件 | 改动 |
| :--- | :--- |
| `src/chat/tools/ask.rs` | 新增 `ASK_ASYNC_TOOL`、`parse_async_arguments`、`async_accepted_result`（复用 `AskQuestion` / 上限与校验） |
| `src/chat/tools/schema.rs` | 注册 `ask_async` `ToolSpec`（英文描述与参数 schema），抽出共用 questions schema builder |
| `src/chat/tools/types.rs` | `TOOL_NAMES` 加入 `ask_async`；`ToolExecutionResult` 新增 `AskAsyncAccepted` |
| `src/chat/tools/output.rs` | `format_for_model` 对 `AskAsyncAccepted` 输出 `{"accepted":true}`；`to_result_json` 中自包含待答题目与 call_id |
| `src/chat/prompt.rs` | 工具清单 + `ask_async` 英文规则段；递增 `PROMPT_VERSION` |
| `src/chat/agent_loop/mod.rs` | `AgentHost::ask_user_async`、`AgentHostRequest::AskUserAsync`、`run_agent_turn` 的 `ASK_ASYNC_TOOL` 立即返回分支 |
| `src/chat/agent/mod.rs` / 工具面过滤 | `ask_async` 仅主 agent（Main / ExecMain）可见，子 agent 剔除 |
| `src/event/chat/ask.rs`（或新 `ask_async.rs`） | 异步题登记、上限校验、`PendingAsyncAnswer` 注入与消解、失败保留 |
| `src/event/chat/host.rs` | `AgentHostEvent::AskUserAsync` 映射与事件回投 |
| `src/event/chat/mod.rs` | 效应泵处理 `AnswerAsyncAsk` / `DismissAsyncAsk`；step 边界 pending 提醒与答案注入；主取消不触碰异步题 |
| `src/app/effects.rs` | 新增 `AnswerAsyncAsk` / `DismissAsyncAsk`（或合并为 async 效应） |
| `src/app/state/lx.rs` | 新增 `async_asks: VecDeque<AskState>` / 辅助字段 |
| `src/app/state/lx/ask.rs` / `queue.rs` | `AskState.async_mode`、`question_ref`、`new_async`；`push_async_ask`（上限 4）、`pop_async_ask`、清空逻辑 |
| `src/app/update/chat/ask.rs` | `submit_all` 分流异步提交（不补偿时钟、不取消主轮）、展开/收起异步面板、独立取消与 `Ctrl+C` 等键位 |
| `src/ui/main_content/lx/ask.rs` / `ask/render.rs` | 去编号前缀（tab、选项、Submit 汇总）与列宽常量收紧 |
| `src/ui/main_content/lx/history/tool/ask.rs` | 异步卡片的 pending/answered 状态与 `Qn/An` 节点（复用现有渲染） |
| `src/ui/main_content/lx.rs` / `input.rs` | 异步通知条几何与绘制、点击/Enter 展开、隐藏逻辑 |
| `src/ui/tab_bar.rs` | `has_pending_ask()` 纳入 `async_asks` |
| `src/ui/text/agent.rs` | 新增 `ASK_ASYNC_*` 文案与通知条 helper（全英文） |
| `docs/standards/tui-design-requirements.md` | 同步 ask 面板无编号前缀与 `ask_async` 通知/展开语义（按需） |
| 测试文件（外部 `tests.rs` / `tests/`） | 见 §6 |

---

## 5. 状态机与边界场景

```text
ask_async 工具调用（主 agent）
  ├─> 参数非法 -> Failed{invalid_arguments}（不挂题，模型可重试）
  └─> 参数合法 -> 事件层登记
        ├─> 同窗格 pending >= 4 -> Failed{"too many pending async asks"}（主轮继续）
        └─> Ok -> 返回 {"accepted":true}，主轮继续
              │
              ▼
        PaneLx.async_asks（跨 turn、不阻塞主轮）
              ├─> Enter/点击展开 -> pane.lx.ask（async_mode=true）
              │       ├─> 提交 -> 组装 answers -> 注入（忙: step 边界 / 闲: 新 turn）
              │       │       └─> 投递成功后移除；失败保留并 toast
              │       ├─> Esc 收起 -> 回 async_asks 队首，不丢草稿
              │       └─> 显式取消 -> 移除并标记 dismissed（不打断主轮）
              └─> 主轮取消/停止 -> 异步题保持 pending（不受影响）
```

| 场景 | 行为 |
| :--- | :--- |
| `ask_async` 参数非法 | 不进 pending，返回 `InvalidArguments`，主轮继续 |
| 同窗格已有 4 道 pending | 第 5 道返回 `Failed{"too many pending async asks"}`，不排队不丢旧题 |
| 子 agent 调用 `ask_async` | 工具面未注册，模型无法调用；若外部注入则按无效工具拒绝 |
| 主 agent 流式/工具循环中用户作答 | 答案进 `pending_async_answers`，下一 step 边界注入；不打断当前请求 |
| 主 agent 空闲时用户作答 | 触发合成 turn 注入答案，不覆盖用户 `Lx.input` 草稿 |
| 主 agent 取消整轮（双击 Esc / Stop） | 只取消同步 `ask`/主轮，异步 pending 保留 |
| 异步题展开时按 Esc | 仅收起面板回原输入框，原 `Lx.input` 不变；不取消该题、不取消主轮 |
| 异步题显式取消 | 标记 dismissed，不打断主轮，不伪造空答案 |
| 窗格关闭 / 会话切换 / `/new` | 清空该窗格 `async_asks`（与现有 `clear_all_asks` 一致），无悬挂通道 |
| 崩溃重启 | 工具调用 DB 行由现有恢复逻辑显示 `interrupted`；异步 pending 不复活（无阻塞 sender） |
| 答案投递失败（窗格关闭等） | 保留 pending / 提示窗格 toast，绝不静默丢答案 |
| 重复点击 Submit / 双击 | `async_asks` 弹出后即离开，天然幂等；重放由 `seen_ids`/`answered_ids` 防重 |

---

## 6. 测试计划（外部测试文件，禁止内联 `#[test]`）

1. **工具层**（`src/chat/tools/ask/tests.rs`）：
   - `parse_async_arguments` 合法/非法（沿用 `ask` 全部拒绝规则 + 空题/未知字段）。
   - `async_accepted_result` 的 `format_for_model` 输出精确为 `{"accepted":true}`；`to_result_json` 自包含问题且不含 preview。
   - `TOOL_NAMES` 包含 `ask_async`；工具面过滤测试：Main 含、Explorer/Executor 不含。
2. **状态层**（`src/app/state/lx/ask/tests.rs`）：
   - `AskState::new_async` 标记 `async_mode=true`、默认同步为 false。
   - `push_async_ask` 上限 4，第 5 道拒绝；`clear_all_asks` 同步清空 `async_asks`；展开/收起不丢草稿且顺序保持原 Vec 顺序。
   - 移除编号后 `tab_len` / 行数常量 / 选项折行宽度回归测试。
3. **事件/loop 层**（`src/event/chat/tests/ask.rs`、`src/app/update/chat/tests/ask.rs`）：
   - `RecordingHost` / fake host：`AskUserAsync` 立即返回、loop 不等待答案且继续下一 step；`ask_async` 结果先落库后继续。
   - 用户提交异步答案：忙时进队列并在 step 边界注入；闲时开启新 turn；投递成功移除，投递失败保留。
   - 主轮取消不清异步题；窗格关闭清空；`Esc` 收起回队列。
   - 超出 4 道上限返回 `Failed` 且主轮继续。
4. **渲染/几何层**（`src/ui/main_content/lx/ask/tests.rs`、`src/ui/main_content/lx/tests/`）：
   - `tab_label` 不再含 `index + 1` 数字；选项标签行不再绘制 `1. `（首个非空白字符为游标/标记）；`Submit` 汇总无编号且缩进对齐；滑窗/命中不漂移。
   - 通知条：`async_asks` 非空显示 `● N pending question · Enter to answer`、点击/Enter 展开、无可答时消失；标签页 `?` 覆盖异步题。
   - 原输入框草稿在展开/收起/提交全路径不变。
5. **验收命令**：
   ```bash
   cargo fmt
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
   （按影响面至少跑：`cargo test ask`、`cargo test tools`、`cargo test event::chat`、`cargo test ui::main_content::lx`、`cargo test prompt`。）
   UI 交互与外观由用户 `cargo run` 实机确认（Agent 无法交互验证 TUI）。

---

## 7. 风险与未决项

| 风险 | 影响 | 缓解 |
| :--- | :--- | :--- |
| `ROW_PREFIX_OPTION` 与 `LX_ASK_EDITOR_INSET` 实际值不一致 | 列宽与折行错位 | 实施前核对 `src/tiling.rs` 常量，统一单一来源并用几何测试锁定 |
| 异步答案注入复用 `pending_steers` 与用户手动 steer 交错 | 顺序/丢失 | 独立 `pending_async_answers` 队列，与 `pending_steers` 按消费点顺序合并，测试 busy/idle 两路径 |
| 空闲注入开启新 turn 覆盖用户草稿 | 草稿丢失 | 注入不走 `Lx.input`，新 turn 单独构造消息（参考 `background_reports` 的合成 turn）；回归测试草稿不变量 |
| 同步/异步两套面板复用 `lx.ask` 槽位 | 状态串台 | `AskState.async_mode` 分流提交/取消/计时，同步 `ChatStreams.asks` 不登记异步题 |
| 主 agent 忘记有 pending 异步题 | 答案长期滞留 | 通知条常驻 + 步边界上下文提醒（G10） |
| 外部 ACP `serde_json::Map` 顺序（本次未解） | 外部题仍按 key 字母序 | 非本次范围；如需可另开任务启用 `preserve_order` / 解析原始 JSON 顺序 |
| 提示词预算 | 系统提示超 12 KiB | 文案简洁并跑提示预算测试 |

---

## 8. 实施期增补与最终对齐（Daemon / UI / Compact / Rewind）

以下为实施与实机验证阶段基于真实场景确认并落地的演进：

1. **Daemon 全链路同步与虚拟窗格保活**：
   - 新增 REST 路由：`POST /api/sessions/:id/ask-async/:call_id/{answer,dismiss,requeue}`；SSE 事件：`AsyncAskAdded` / `AsyncAskResolved`；`/snapshot` 携带 `pending_async_asks` 并做全量对账（移除过期项 + 补齐缺失项）。
   - `cleanup_idle_virtual_panes` 与 `has_active_background_work` 纳入 `coordinator.has_pending_async_asks(sid)`、`p.lx.async_ask_count() > 0` 与 `pending_async_answers`，防止主轮完成后提前回收虚拟窗格导致提交 404；同时 `EngineCommand::AnswerAsyncAsk` 支持惰性重建/按 `revision` 重载虚拟窗格，以及按 `has_pending_async_ask` 幂等去重。
2. **忙期快速连答落库成独立段**：
   - `steer::deliver_with_stats` 在步边界消费 `pending_async_answers` 时改为走 `deliver_async_answer_steer`（`persistence.begin_steer_report_turn_with_stats`），封口旧 assistant、落库 `<user_answer ...>` + 新 assistant 占位并切换 `assistant_id`，确保本端时间线、DB 回放与 Daemon `TurnSegmentStarted` 完整展示每一条 `◆ Async answer`。
3. **UI 与交互最终口径**：
   - 历史异步回答注入渲染为 `◆ Async answer · N question(s)` 系统事件卡片（`src/ui/main_content/lx/history/async_answer.rs`），不铺用户底色、不置顶、不进 `prompt_history`/`/fork`/`/recap`。
   - 异步区分标签统一由 `pending` 替换为 `async`（`■ Ask · async`、`Ask · async`）。
   - 输入框上方通知条固定单行：`? n question(s) · shift + →`；多条异步提问展开后顶栏右侧显示可点击的 `‹ cur/total ›` 切换器，支持 `Shift+←`/`Shift+→` 与鼠标双向循环切换，`Esc` 收起。
4. **`/compact` 与 `/rewind` 协同**：
   - 手动 `/compact` 启动瞬间即移除待答异步提问并暂存，压缩失败/空增量自动还原；压缩成功后挂到新检查点 ID，`/rewind` 撤销该 `/compact` 时按检查点 ID 精确恢复并通知 Daemon `RequeueAsyncAsk`。轮内 `auto_compact` 落库成功后清空未答异步提问（保留已提交的 `pending_async_answers`）。
   - `/rewind` 撤销 `◆ Async answer`（删对话）时不回填原始 XML 到草稿，从剩余有效上下文中的 `ask_async` 工具调用 `arguments_json` 重建原题放回队列并同步 Daemon；Rewind 面板与 `◆ Rewind` 卡片均展示异步回答专属文案（`load_notices` 通过 `agent_rewind_operation.user_text` 投影，保持零迁移且符合 SQLite `CHECK` 约束）。
   - `/rewind` 撤销含未答 `ask_async` 的轮次（删对话/删空会话）时同步清理本地与 Daemon 待答队列；仅回滚代码（`RevertOnly`）不动队列。

### 7.1 明确不做

- 不引入排序库 / `indexmap` / `serde_json preserve_order`；
- 不改变同步 `ask` 的阻塞语义与 `ChatStreams.asks` 单挂起契约；
- 不新增数据库表/列或 `SCHEMA_VERSION` 迁移；
- 不做异步题自动倒计时/自动默认答案；
- 不触碰外部 MCP elicitation 题目排序；
- 不将答案写入 `prompt_history` 输入历史。

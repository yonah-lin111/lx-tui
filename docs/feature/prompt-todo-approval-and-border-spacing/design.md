# Prompt Todo 布局重构、`lx` 会话级内存全放行审批与全 App 边框文字间距统一 — 设计

> 状态：**已完成全部 4 阶段及实机验收 4 项精调编码、测试与规范同步（位于 worktree `.worktrees/prompt-todo-approval-and-border-spacing` 分支 `feature/prompt-todo-approval-and-border-spacing`，待用户确认是否合并）**
> 关联文档：[task.md](task.md)
> 分支基线：`dev`

---

## 1. 背景、目标与已确认边界

本次需求包含三个独立但同属 TUI 交互与视觉收口的改动，所有关键边界均已通过逐项盘问确认：

1. **Prompt 底部 Todo 栏与 `/addTodo` 选择面板重构**
   - **底部固定 Todo 栏（`src/ui/right_panel/prompt/todo_bar.rs` + `src/app/prompt/geometry.rs`）**：将 `[ ]` 状态与 `P(n)` 优先级直接移至底部分割线 `todo` 标题的右侧，以 ` · ` 分隔（`├─ todo · [ ] · P1 ───[▼]┤`）；展开态与折叠态均展示，绑定失效（`Missing`）时仅显示 `todo`；窄宽下按 `todo` → `[ ]` → `P(n)` 顺序降级，不与 `[▼]/[▲]` 重叠。下方正文不再绘制状态和优先级，单条与聚合组（`┌─ / ├─ / └─`）全部贴左对齐占满行宽。
   - **`/addTodo` Todo 选择面板（`src/ui/right_panel/prompt/panels.rs` + `src/ui/widgets/command_panel*`）**：面板最大高度与 `@Command` 保持完全一致（`area.height / 2`）；内部条目重构为「上行 `[ ] · P(n)` 元信息 + 下行 `• ` 正文」纵向卡片（单条正文最多 2 行折行、聚合组最多 2 条成员 + 末尾弱化 ` (+N)`，条目间不额外插空行，整块参与选中/悬停底色）。
   - **明确不动**：右侧独立 `Todo` 标签页（`src/ui/right_panel/todo/`）保持现状。

2. **`lx` 申请权限面板增加内存态「放行当前所有申请」**
   - 在 `src/ui/main_content/lx/approval.rs` 渲染的三种审批面板（`Escalation` / `Retry` / `Rule`）的 `Deny` / `Keep blocked` 之前，新增选项 `Allow all for this session`（弱化预览 `memory only`，快捷键 `A` / `Shift+A`）。
   - 选中后：
     1. 立即放行当前 `pane.lx.approvals` 队列中所有属于当前会话（含子 Agent）的待决申请并关闭面板；
     2. 在内存态设置 `Lx.sandbox_allow_all = true`，此后该会话及其子 Agent 触发的 `Escalation` / `Retry` / `Rule` 审批均在事件层自动静默放行，**绝不写入 SQLite DB 或 `default.rules`**；
     3. 硬底线不变：`exec_policy` 的 `Forbidden` 与 `EscalationPolicy::Never` 仍不绕过；
     4. 自动失效：`/new`、`/clear`、`/reset`、`/resume` 切会话、关闭/删除会话、重启 `lx`、入口切换、rewind 删空会话或手动 `/permission` 切档时自动清零；
     5. 界面反馈：在当前 `lx` 窗格内弹一次轻量 Toast（`Auto-approving all requests for this session (in-memory)`），并在 `lx` 输入框顶边框右侧权限标签旁显示 `· Auto-approve`（窄宽自动降级隐藏后缀）。

3. **全 App 边框与分割线内嵌文字左右间距统一**
   - 统一采用 **方案 A（`─ 文字 ─` 规则）**：
     - 左侧文字：拐角/边缘后先保留 **1 格横线 `─`**，再留 **1 格空格**，文字结束后留 **1 格空格**再接 `─`；
     - 右侧文字：左侧留 **1 格空格**，文字结束后留 **1 格空格**，再保留 **1 格横线 `─`** 接右拐角/边缘。
   - 抽取共享纯绘制/几何辅助模块 `src/ui/widgets/border_text.rs`，覆盖全 App 所有顶边框、底边框以及 `Agents` / `recent` / `todo` / `paged · Page 1` / Todo 日期 / `lx` 输入框上下规则行 / Agents 标题弹窗 `recent` 分割线。
   - **明确不动**：边框上的方括号按钮（`[+]`、`[≡]`、`[WEB]`、`[pin]`、`[▶]`、`[▼]`、`[x]`）保持现状不加空格；模态弹窗与命令面板内框首行标题（位于 `┌───┐` 下方内容行）保持现状不动。

---

## 2. 模块一设计：Prompt Todo 栏与 `/addTodo` 选择面板重构

### 2.1 底部固定 Todo 栏（`app/prompt/geometry.rs` + `ui/right_panel/prompt/todo_bar.rs`）

#### 关键点

1. **视觉布局对比**
   - 改前：
     ```text
     ├ todo ──────────────────[▼]┤
     │ [~] P0 ┌─ First step      │
     │        └─ Second step     │
     ```
   - 改后（叠加模块三边框标准 A）：
     ```text
     ├─ todo · [~] · P0 ──────[▼]┤
     │ ┌─ First step             │
     │ └─ Second step            │
     ```
   - 折叠态仍展示状态与优先级：
     ```text
     ├─ todo · [~] · P0 ──────[▲]┤
     ```
   - 绑定失效（`ResolvedTodoBinding::Missing`）：
     ```text
     ├─ todo ─────────────────[▼]┤
     │  Bound todo no longer exists
     ```

2. **分割线窄宽降级与 `[▼]/[▲]` 碰撞保护**
   - `divider` 的 `x = panel.x + 1`（`├` 的右侧首格，保留为第 1 格 `─`），因此内嵌标签从 `label_x = divider.x + 1` 起绘（即 `panel.x + 2`）。
   - `collapse_rect(divider)` 的重叠底线以最小必需标签 `" todo "` 计算：
     ```rust
     let min_label_right = divider
         .x
         .saturating_add(1) // 左侧 1 格 `─`
         .saturating_add(text::PROMPT_TODO_SECTION_LABEL.width() as u16);
     (x > min_label_right).then_some(Rect::new(x, divider.y, width, 1))
     ```
     这样面板较窄时，优先隐藏 `· P(n)` 与 `· [ ]`，始终保住 `[▼]/[▲]` 可点击。
   - 分割线可用右边界：`limit_x = collapse_rect(divider).map_or(divider.right(), |btn| btn.x)`（标签末格必须 `< limit_x`，确保与右侧按钮或右边框之间至少隔 1 格 `─`）。
   - 按宽度顺序尝试 3 档候选（取第一个满足 `label_x + w < limit_x` 的档位）：
     1. **完整档**（有有效绑定）：`" todo · [ ] · P1 "`（宽 17 列）
     2. **中档**（去优先级）：`" todo · [ ] "`（宽 12 列）
     3. **基础档**（仅标题，或 `Missing` 态）：`" todo "`（宽 6 列）
     4. 极窄放不下基础档：不绘制标题文字，仅保留横线。
   - 各段样式：
     - `" "` + `"todo"` + 尾 `" "`：`style::border_title()`
     - `" · "`：`style::muted_on_border()`
     - `"[ ]"` / `"[~]"` / `"[x]"`：`status_style(status)`
     - `"P0"`..`"P3"`：`paint_priority_badge`（`style::todo_priority_badge(priority, status)`，非 `Done` 态 `cell.reset()` 保持徽标配色完整）

3. **聚合组元信息取值规则**
   - 单条 `ResolvedTodoBinding::Item { record, .. }` → `Some((record.status, record.priority))`。
   - 聚合组 `ResolvedTodoBinding::Group { records, .. }` → `anchor = records.len().saturating_sub(1) / 2`，取 `records.get(anchor)` 的 `status`（组内成员状态同源，复用原锚点口径）与 `records.iter().map(|r| r.priority).min().unwrap_or_default()`（最高优先级）。
   - `ResolvedTodoBinding::Missing` → `None`。

4. **正文行几何释放（`src/app/prompt/geometry.rs`）**
   - 精简 `BoundTodoRow::Item`：删除 `priority`、`show_status`、`show_priority` 三个已迁至分割线的字段；保留 `text`、`status`、`grouped`、`branch`。
   - 替换旧列偏移常量，正文向右多释放 7 列可用宽度：
     - `PROMPT_TODO_TEXT_OFFSET: u16 = 1`（单条正文 & 组连接符起点）
     - `PROMPT_TODO_GROUP_BRANCH_WIDTH: u16 = 3`（`"┌─ "` / `"├─ "` / `"└─ "` / `"│  "` / `"   "`）
     - `PROMPT_TODO_GROUP_TEXT_OFFSET: u16 = 4`（组正文起点）
   - `PROMPT_TODO_MAX_ITEM_ROWS = 3`、`prompt_body_split_with_todo` 高度预留逻辑、滚动条、悬停整行高亮均自动适配，无需改动事件层滚轮代码。

#### 关键代码（模块一 · 底部 Todo 栏）

**`src/app/prompt/geometry.rs`**：

```rust
/// 底部固定 Todo 栏单条目最多占用的视觉行数（与右侧 Todo 面板一致）。
pub const PROMPT_TODO_MAX_ITEM_ROWS: usize = 3;
/// 底部固定 Todo 栏正文（单条）与树形连接符（聚合组）起始列偏移（相对内容区左缘 `area.x`）。
pub const PROMPT_TODO_TEXT_OFFSET: u16 = 1;
/// 底部固定 Todo 栏树形连线槽宽（`"┌─ "` / `"├─ "` / `"└─ "` / `"│  "` / `"   "`）。
pub const PROMPT_TODO_GROUP_BRANCH_WIDTH: u16 = 3;
/// 底部固定 Todo 栏聚合组正文起始列偏移（`text_offset + branch_width`）。
pub const PROMPT_TODO_GROUP_TEXT_OFFSET: u16 =
    PROMPT_TODO_TEXT_OFFSET + PROMPT_TODO_GROUP_BRANCH_WIDTH;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundTodoRow {
    Missing,
    Item {
        text: String,
        status: TodoStatus,
        grouped: bool,
        branch: &'static str,
    },
}

pub fn bound_todo_layout(resolved: &ResolvedTodoBinding, content_width: u16) -> BoundTodoLayout {
    let width = usize::from(content_width);
    let mut rows = Vec::new();
    match resolved {
        ResolvedTodoBinding::Missing => {
            rows.push(BoundTodoRow::Missing);
        }
        ResolvedTodoBinding::Item { record, .. } => {
            let text_w = width
                .saturating_sub(usize::from(PROMPT_TODO_TEXT_OFFSET))
                .max(1);
            let lines =
                wrap_clamped_indented(&record.text, text_w, text_w, PROMPT_TODO_MAX_ITEM_ROWS);
            for text in lines {
                rows.push(BoundTodoRow::Item {
                    text,
                    status: record.status,
                    grouped: false,
                    branch: "",
                });
            }
        }
        ResolvedTodoBinding::Group { records, .. } => {
            let count = records.len();
            let text_w = width
                .saturating_sub(usize::from(PROMPT_TODO_GROUP_TEXT_OFFSET))
                .max(1);
            for (member_idx, record) in records.iter().enumerate() {
                let lines =
                    wrap_clamped_indented(&record.text, text_w, text_w, PROMPT_TODO_MAX_ITEM_ROWS);
                for (line_idx, text) in lines.into_iter().enumerate() {
                    let branch = group_branch_glyph(member_idx, count, line_idx);
                    rows.push(BoundTodoRow::Item {
                        text,
                        status: record.status,
                        grouped: true,
                        branch,
                    });
                }
            }
        }
    }
    BoundTodoLayout { rows }
}
```

**`src/ui/right_panel/prompt/todo_bar.rs`**：

```rust
/// 从已解析的 Todo 绑定中提取分割线元信息（状态 + 最高优先级）。
fn binding_meta(resolved: &ResolvedTodoBinding) -> Option<(TodoStatus, TodoPriority)> {
    match resolved {
        ResolvedTodoBinding::Missing => None,
        ResolvedTodoBinding::Item { record, .. } => Some((record.status, record.priority)),
        ResolvedTodoBinding::Group { records, .. } => {
            let anchor = records.len().saturating_sub(1) / 2;
            let status = records.get(anchor)?.status;
            let priority = records.iter().map(|r| r.priority).min().unwrap_or_default();
            Some((status, priority))
        }
    }
}

/// 在 `├─ … ─┤` 分割线上绘制 ` todo · [ ] · P1 `（按宽度降级：完整 → 去优先级 → 仅 ` todo `）。
fn render_divider_title(
    buf: &mut Buffer,
    divider: Rect,
    limit_x: u16,
    meta: Option<(TodoStatus, TodoPriority)>,
) {
    let start_x = divider.x.saturating_add(1); // 保留左侧 1 格 `─`
    let avail = usize::from(limit_x.saturating_sub(start_x));
    let base_w = text::PROMPT_TODO_SECTION_LABEL.width();
    if avail <= base_w {
        // 需要至少留 1 格 `─` 在标签和 limit_x 之间，故要求 strict `< limit_x`（即 avail > width）
        return;
    }
    let sep = text::IDENTITY_SEPARATOR; // " · "
    let title_core = text::PROMPT_TODO_SECTION_LABEL.trim(); // "todo"
    let (show_status, show_priority) = match meta {
        Some((status, priority)) => {
            let s_lbl = status_label(status);
            let p_lbl = priority.as_str();
            let full_w = 1 + title_core.width() + sep.width() + s_lbl.width()
                + sep.width() + p_lbl.width() + 1;
            let mid_w = 1 + title_core.width() + sep.width() + s_lbl.width() + 1;
            if full_w < avail {
                (true, true)
            } else if mid_w < avail {
                (true, false)
            } else {
                (false, false)
            }
        }
        None => (false, false),
    };
    let mut x = start_x;
    x = paint_segment(buf, x, divider.y, " ", style::border_title(), limit_x);
    x = paint_segment(buf, x, divider.y, title_core, style::border_title(), limit_x);
    if let Some((status, priority)) = meta {
        if show_status {
            x = paint_segment(buf, x, divider.y, sep, style::muted_on_border(), limit_x);
            x = paint_segment(
                buf,
                x,
                divider.y,
                status_label(status),
                status_style(status),
                limit_x,
            );
        }
        if show_priority {
            x = paint_segment(buf, x, divider.y, sep, style::muted_on_border(), limit_x);
            paint_priority_badge(buf, divider, x, divider.y, priority, status);
            x = x.saturating_add(u16::try_from(priority.as_str().width()).unwrap_or(0));
        }
    }
    paint_segment(buf, x, divider.y, " ", style::border_title(), limit_x);
}
```

---

### 2.2 `/addTodo` Todo 选择面板重构与高度上限

#### 关键点

1. **最大高度与 `@Command` 完全一致**
   - `SlashPanelData` 增加 `is_todo_chooser: bool`（由 `matches!(panel.kind(), SlashPanelKind::TodoChooser)` 得出）。
   - `slash_view` 增加 `max_height: Option<u16>` 参数：
     - `panels.rs::render`、`slash_layout`、`slash_item_at` 统一传入 `data.is_todo_chooser.then_some(area.height / 2)`。
     - 与 `mention_view(&items, &data, area.height / 2)` 保持完全一致的半高公式；常规 `/` 命令列表与 `/gitWorkTree` 选择器继续为 `None`。

2. **窄矮窗口下 3 行条目的退化保护（防面板消失 Bug）**
   - 现状隐患：`command_panel::layout`（`src/ui/widgets/command_panel.rs:182`）用 `let roomy = available_rows >= 7;` 判断是否启用 6 行框体（顶 3 行 + 底 3 行）。当 `area.height = 16`、`max_height = Some(8)` 时，`available_rows` 可能为 14（`roomy = true`），导致 `height = 8`、`budget = 8 - 6 = 2`；如果 Todo 条目占 3 行，`visible_count` 返回 0，整个面板会被 `if visible == 0 { return None; }` 直接吞掉！
   - 修复方案：在 `command_panel::layout` 中按实际受 `max_height` 约束后的高度判断 `roomy`：
     ```rust
     let effective_rows = match view.max_height {
         Some(cap) => available_rows.min(cap),
         None => available_rows,
     };
     let min_item_rows = view.items.iter().map(item_height).min().unwrap_or(1);
     let roomy = effective_rows >= 6u16.saturating_add(min_item_rows).max(7);
     ```
     - 单行条目（`@Command`、`Slash`）：`6 + 1 = 7`，与原有 `>= 7` 完全等价，零回归；
     - 3 行 Todo 卡片：`6 + 3 = 9`，当 `cap = 8` 时自动降级为紧凑边框（`frame_rows = 2`，`budget = 6`，可完整展示 2 条 3 行卡片），绝不会凭空消失！

3. **条目纵向卡片布局（`CommandItem::TreeRow` 重构）**
   - 目前全仓只有 `/addTodo` 使用 `CommandItem::TreeRow`。将结构语义重构为清晰的元信息行 + 最多两行正文：
     ```rust
     // src/ui/widgets/command_panel.rs
     TreeRow {
         status: &'a str,
         status_style: Style,
         badge: &'a str,
         badge_style: Style,
         prefix1: &'a str,       // 单条/组第一行均为 "• "
         line1: &'a str,
         prefix2: &'a str,       // 单条第二行折行 "  "，组第二成员 "• "，无第二行 ""
         line2: &'a str,
         suffix2: &'a str,       // 组超 2 条时 " (+N)"
         prefix_style: Style,
         text_style: Style,
         suffix_style: Style,
     }
     ```
   - 渲染效果（`src/ui/widgets/command_panel/items.rs`）：
     - **行 1（元信息行，恒存在）**：`[lead][marker_or_pad][status]` + `" · "`（`style::muted()`）+ `[badge]`
     - **行 2（正文 1，非空时绘）**：`[lead + marker]` + `[prefix1]` + `[line1]`
     - **行 3（正文 2，非空时绘）**：`[lead + marker]` + `[prefix2]` + `[line2]` + `[suffix2]`
     - 整块 2–3 行统一经 `Paragraph::new(lines).style(row_style).render(inner, buf)` 绘制，确保悬停/选中时整个卡片块统一铺 `overlay_selection()` 底色。
   - 行高 `item_height`：
     ```rust
     CommandItem::TreeRow {
         prefix1, line1, prefix2, line2, ..
     } => {
         1 + u16::from(!prefix1.is_empty() || !line1.is_empty())
           + u16::from(!prefix2.is_empty() || !line2.is_empty())
     }
     ```
   - 宽度预算（`src/ui/right_panel/prompt/panels.rs`）：
     - 正文可用宽度 `body_w = content_avail.saturating_sub(TODO_CHOOSER_BULLET.width()).max(1)`（`TODO_CHOOSER_BULLET = "• "`，宽 2 列，比旧版扣 7–10 列多释放 5–8 列宽度！）。
     - 单条：`wrap_clamped_lines_indented(raw, body_w, body_w, 2)` → `prefix1 = "• "`，若有第 2 行则 `prefix2 = "  "`（2 空格对齐正文首字），否则 `prefix2 = ""`。
     - 聚合组：`prefix1 = "• "` + `truncate_to_width(&lines[0], body_w)`；若有 ≥ 3 成员则 `prefix2 = "• "` + `truncate_to_width(&lines[1], body_w - suffix.width())` + `suffix2 = " (+N)"`；若 2 成员则 `prefix2 = "• "` + `truncate_to_width(&lines[1], body_w)`。
   - `tree_row_width`：
     ```rust
     let w_meta = status.width() + text::IDENTITY_SEPARATOR.width() + badge.width();
     let w1 = prefix1.width() + line1.width();
     let w2 = prefix2.width() + line2.width() + suffix2.width();
     Some(w_meta.max(w1).max(w2))
     ```

---

## 3. 模块二设计：`lx` 审批面板内存态「放行当前所有申请」

### 3.1 架构与数据流总览

```text
用户按 Shift+A / 选 "Allow all for this session" + Enter / 鼠标点击
  │
  ▼
app/update/chat/approval.rs::commit_action(ApprovalAction::AllowAllForSession)
  ├─ 1. 置当前窗格（及同 session_id 的其他 lx 窗格）lx.sandbox_allow_all = true
  ├─ 2. 清空 target.lx.approvals 全部排队项（主会话 + 子 Agent）：
  │     每项发射 Effect::AnswerApproval { key, call_id, decision: Once }
  ├─ 3. 调用 show_lx_toast 弹一次窗格内 Toast
  └─ 4. 返回 dirty = true（输入框顶边框立即显示 `· Auto-approve`）

后续任意同会话 / 同根会话子 Agent 触发 exec_command 审批：
  │
  ▼
chat/agent_loop/sandbox_decision.rs (仍先过 exec_policy Forbidden & EscalationPolicy::Never 硬底线)
  │  未命中硬底线 → 发送 AgentHostRequest::ApproveSandbox
  ▼
event/chat/approval.rs::request()
  ├─ 校验 main_live 或 subagent_meta（严格校验 pane_session == handle.root_session）
  ├─ 命中 pane.lx.sandbox_allow_all == true：
  │     直接 reply.send(Ok(SandboxApprovalDecision::Once))，不入队、不写 DB、不写 default.rules
  │     记录 tracing::info! 审计日志，返回 false（无 UI 弹窗变化）
  └─ 否则走原排队弹窗流程

会话结束 / 切换 / 重置 / 切权限档位：
  ├─ Lx::reset_session_sandbox_state() → self.sandbox_allow_all = false
  ├─ permission_switch.rs::sync_session_sandbox_mode(clear_rules=true) → false
  ├─ permission_switch.rs::apply_permission_selection(mode_changed=true) → false
  └─ 进程退出重启 → 纯内存字段，天然重置为 false
```

### 3.2 关键点与防坑设计

1. **为什么不修改 `SandboxApprovalDecision` 枚举**
   - `SandboxApprovalDecision`（`Once` / `ForSession` / `Denied`）贯穿 `chat/sandbox.rs`、JSON 序列化、DB 规则记录与 `sandbox_decision.rs` 多处 `match`。
   - 实测核验 `src/chat/agent_loop/sandbox_decision.rs:165-236, 332-349`：对于 `Escalation`、`Rule`、`Retry` 三种类型，回复 `SandboxApprovalDecision::Once` 都会完整放行当前执行（`Unsandboxed` / `Additional` / 重试裸跑），同时将 `for_session` 保持为 `false`——天然不触发 `default.rules` 追加与 SQLite `agent_session_sandbox_rule` 写入！
   - 因此在 UI/State 层（`src/app/state/lx/approval.rs`）引入薄枚举 `ApprovalAction`：
     ```rust
     #[derive(Debug, Clone, Copy, PartialEq, Eq)]
     pub enum ApprovalAction {
         Decision(SandboxApprovalDecision),
         AllowAllForSession,
     }
     ```
     把“内存态会话全放行”隔离在 UI/State/Event 三层，对 `chat/` 沙箱持久化零侵入。

2. **为什么必须在事件层 `approval::request()` 短路，而不能只靠 `SandboxPlan`**
   - `SandboxPlan` 在 turn 起点冻结（`event/chat/stream_start.rs:385-400`、`subagent/launch.rs:313`）。用户在 turn 中途点击“放行当前所有申请”后，**当轮后续工具调用与已在途的子 Agent** 仍沿用已冻结的 `SandboxPlan`。
   - 在 `event/chat/approval.rs::request()` 短路回复 `Once`，既让**当轮剩余工具调用和在途子 Agent** 立即免弹窗，也让后续轮次持续免弹窗，且与 `Forbidden` / `EscalationPolicy::Never` 硬底线完全兼容（硬底线在发 `ApproveSandbox` 之前就已拒绝）。

3. **严格会话归属校验，杜绝跨会话串台**
   - `event/chat/approval.rs::request()` 中：
     - 主会话分支：`main_live` 通过 `active_assistant_id(state, &key)` 严格核对 `(pane, session, generation)` 与未取消状态；
     - 子 Agent 分支：`subagent_meta` 严格核对 `handle.parent.pane == key.pane && handle.parent.generation == key.generation && handle.status == STATUS_RUNNING && !*handle.cancel.borrow() && pane_session == Some(handle.root_session.as_str())`。
   - 只有在 `!main_live && subagent_meta.is_none()` 拦截通过之后，才检查 `pane.lx.sandbox_allow_all`，保证旧会话残留的子 Agent 绝不会误吃新会话的全放行开关。
   - 队列清空时，`pane.lx.approvals` 中只存在已通过上述活性校验入队的项（且会话切换会立即 `reset_session_sandbox_state()` 清空队列），因此 `drain` 所有队列项并逐条发射 `Effect::AnswerApproval { key, call_id, decision: Once }` 不会误批其他会话。

4. **多窗格同会话同步与全路径复位**
   - 若用户拆窗格同时打开同一个 `session_id`，启用 `AllowAllForSession` 时仿照 `sync_session_sandbox_mode` 同步更新同 `session_id` 的所有 `lx` 窗格的 `sandbox_allow_all = true`（若当前尚未分配 `session_id` 则仅更新触发窗格）。
   - 复位入口全覆盖：
     - `Lx::reset_session_sandbox_state()`：`self.sandbox_allow_all = false;`（自动覆盖 `/new`、`/clear`、`/reset`、`/resume`、删会话、切入口、rewind 删空会话）
     - `permission_switch.rs::sync_session_sandbox_mode`：`if clear_rules && target.lx.sandbox_allow_all { target.lx.sandbox_allow_all = false; changed = true; }`
     - `permission_switch.rs::apply_permission_selection`：`if mode_changed { target.lx.sandbox_allow_all = false; ... }`（含同会话其他窗格联动或通过 `sync_session_sandbox_mode` 同步）

5. **矮窗格选项裁剪预算更新（`src/ui/main_content/lx/approval.rs:190-198`）**
   - 新增 1 个选项后，最多同时出现 4 个选项（原为 3 个）。
   - 将原固定 `+ 6` 升级为动态预算：
     ```rust
     // 顶部规则+标题(2) + 上下文空行(1) + 选项数 + 底部提示(2) = options.len() + 5，再保底 1 行余量
     let base_rows = u16::try_from(options.len()).unwrap_or(u16::MAX).saturating_add(4);
     let min_with_context = u16::try_from(context_lines.len())
         .unwrap_or(u16::MAX)
         .saturating_add(base_rows);
     if above < min_with_context {
         if above >= base_rows.saturating_add(1) && subagent_source.is_some() {
             context_lines.truncate(1);
         } else {
             context_lines.clear();
         }
     }
     ```
     确保 4 个选项在矮窗格下永远不会被裁掉或顶出视野。

6. **文案与快捷键规范（全英文，遵循 `AGENTS.md`）**
   - `src/ui/text/sandbox.rs` 新增常量：
     - `pub const LX_APPROVAL_OPT_ALLOW_ALL: &str = "Allow all for this session";`
     - `pub const LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW: &str = "memory only";`
     - `pub const LX_APPROVAL_ALLOW_ALL_TOAST: &str = "Auto-approving all requests for this session (in-memory)";`
     - `pub const LX_APPROVAL_ALLOW_ALL_BADGE: &str = "Auto-approve";`
   - 更新底栏快捷键提示：
     - `LX_APPROVAL_FOOTER_ESCALATION = "↑↓ select · ↵ confirm · y/a/A/n · esc deny"`
     - `LX_APPROVAL_FOOTER_ONCE = "↑↓ select · ↵ confirm · y/A/n · esc deny"`
     - `LX_APPROVAL_FOOTER_RETRY = "↑↓ select · ↵ confirm · r/a/A/n · esc deny"`
   - 输入框顶边框权限标签（`src/ui/main_content/lx/input.rs::draw_permission_label`）：
     - 增加 `allow_all: bool` 参数；
     - `allow_all == true` 时优先绘制 `format!(" {} · {} ", mode.short_label(), text::LX_APPROVAL_ALLOW_ALL_BADGE)`；宽度不足时自动降级回 `format!(" {} ", mode.short_label())`，绝不挤压输入框宽度或高度。

#### 关键代码（模块二）

**`src/app/state/lx/approval.rs`**：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalAction {
    Decision(SandboxApprovalDecision),
    AllowAllForSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOption {
    pub label: &'static str,
    pub preview: String,
    pub action: ApprovalAction,
}

// 在 options() 中，三种 kind 统一在 Deny / Keep blocked 之前插入：
out.push(ApprovalOption {
    label: text::LX_APPROVAL_OPT_ALLOW_ALL,
    preview: text::LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW.to_string(),
    action: ApprovalAction::AllowAllForSession,
});
```

**`src/app/update/chat/approval.rs`**：

```rust
// apply_input 中追加大写 'A' 快捷键（Shift+A）：
LxInput::Char('A') => commit_action(state, pane, ApprovalAction::AllowAllForSession),

fn commit_action(state: &mut AppState, pane: PaneId, action: ApprovalAction) -> bool {
    match action {
        ApprovalAction::Decision(decision) => commit_decision(state, pane, decision),
        ApprovalAction::AllowAllForSession => commit_allow_all(state, pane),
    }
}

fn commit_allow_all(state: &mut AppState, pane: PaneId) -> bool {
    let session_id = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if target.lx.approvals.is_empty() {
            return false;
        }
        target.lx.sandbox_allow_all = true;
        let drained: Vec<_> = target.lx.approvals.drain(..).collect();
        let sid = target.lx.chat.session_id.clone();
        for item in drained {
            state.effects.push(Effect::AnswerApproval {
                key: item.key,
                call_id: item.call_id,
                decision: SandboxApprovalDecision::Once,
            });
        }
        sid
    };
    // 同会话多窗格同步内存开关并清空其队列（如有）
    if let Some(sid) = session_id.as_deref() {
        for other_id in state.all_pane_ids() {
            if other_id == pane {
                continue;
            }
            if let Some(other) = state.pane_mut_anywhere(other_id)
                && other.lx.chat.session_id.as_deref() == Some(sid)
            {
                other.lx.sandbox_allow_all = true;
            }
        }
    }
    super::super::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            crate::ui::text::LX_APPROVAL_ALLOW_ALL_TOAST,
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}
```

**`src/event/chat/approval.rs::request`**：

```rust
    let Some(pane) = state.pane_mut_anywhere(key.pane) else {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    };
    if pane.lx.sandbox_allow_all {
        tracing::info!(
            target: "lx::agent::approval",
            pane = ?key.pane,
            session = %key.session,
            call_id = %call_id,
            kind = kind_str(request.kind),
            command = %crate::chat::sandbox::command_preview(&request.command),
            subagent = subagent_meta.is_some(),
            "sandbox approval auto-approved (session memory allow-all)"
        );
        let _ = reply.send(Ok(SandboxApprovalDecision::Once));
        return false;
    }
```

---

## 4. 模块三设计：全 App 边框与分割线文字间距统一（方案 A：`─ 文字 ─`）

### 4.1 统一规范与共享原语（`src/ui/widgets/border_text.rs`）

#### 标准规则（方案 A）

对于任意嵌入水平边框行（`┌─…─┐` / `└─…─┘`）或水平分割线（`├─…─┤` / `│─…─│` / `───`）的文字段：

- **拐角/边缘留线**：`EDGE_DASHES = 1`（左右拐角/边缘内侧各至少保留 1 格 `─`）
- **文字外侧留白**：`TEXT_PAD = 1`（文字段左侧 1 格空格、右侧 1 格空格）
- **视觉公式**：
  - 左侧内嵌文字：`corner` + `─` + `" "` + `content` + `" "` + `─…`（即文字首字符落在 `outer_x + 3`，空格起点在 `outer_x + 2`）
  - 右侧内嵌文字：`…─` + `" "` + `content` + `" "` + `─` + `corner`（即尾空格落在 `outer_right - 3`，`outer_right - 2` 为 `─`，`outer_right - 1` 为拐角）
  - 无拐角规则行（如 `lx` 输入框上下 `───`）：首/末列保留 1 格 `─`，文字自带前后各 1 空格（`─ text ─`）

#### 新增无状态共享模块：`src/ui/widgets/border_text.rs`

放在 `src/ui/widgets/` 下（纯几何 + `Buffer` 绘制，零 `app` 依赖，遵循 `project-directory-structure.md`）：

```rust
//! 边框/分割线内嵌文字统一绘制与宽度几何辅助（方案 A：`─ 文字 ─`）。
//!
//! 规则：左右拐角/边缘内侧恒保留 `EDGE_DASHES = 1` 列横线 `─`，文字段左右各留 `TEXT_PAD = 1` 列空格。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 边框文字与左右拐角/边缘之间保留的横线列数（1 列 `─`）。
pub const EDGE_DASHES: u16 = 1;
/// 边框文字左右两侧各自的包裹空格数（1 列 `' '`）。
pub const TEXT_PAD: u16 = 1;

/// 左侧内嵌文字包裹区起点：`outer_x + 1(角) + 1(─) = outer_x + 2`。
/// 传入仅含内容区（不含角）的 `inner_x` 时，为 `inner_x + 1(─)`。
pub const fn left_padded_start(outer_x: u16) -> u16 {
    outer_x.saturating_add(1 + EDGE_DASHES)
}

/// 左侧内嵌文字在含双角外框宽度下的最大纯文显示列数：
/// 扣除左角(1) + 左 `─`(1) + 左空格(1) + 右空格(1) + 右 `─`(1) + 右角(1) = 6。
pub const fn max_left_content_width(outer_width: u16) -> usize {
    outer_width.saturating_sub(2 + 2 * EDGE_DASHES + 2 * TEXT_PAD) as usize
}

/// 在带左右边框角的水平线 `y` 上，自左向右绘制 ` <spans> `（左右各 1 空格），
/// 严格限制不超过 `limit_x`（调用方传入右角前 1 列或右侧按钮左缘）；
/// 返回实际占用的总显示宽度（含两侧空格），空间不足返回 0。
pub fn paint_left_spans(
    buf: &mut Buffer,
    start_x: u16,
    y: u16,
    limit_x: u16,
    spans: &[(&str, Style)],
    pad_style: Style,
) -> u16 {
    let content_w: u16 = spans
        .iter()
        .map(|(s, _)| u16::try_from(s.width()).unwrap_or(u16::MAX))
        .fold(0u16, u16::saturating_add);
    let total_w = content_w.saturating_add(TEXT_PAD * 2);
    if content_w == 0 || start_x.saturating_add(total_w) > limit_x {
        return 0;
    }
    let mut x = paint_str(buf, start_x, y, " ", pad_style, limit_x);
    for (text, st) in spans {
        x = paint_str(buf, x, y, text, *st, limit_x);
    }
    paint_str(buf, x, y, " ", pad_style, limit_x);
    total_w
}

/// 在水平线 `y` 上右对齐绘制 ` <spans> `，尾空格紧贴 `end_x` 左侧（即落在 `end_x - 1`）；
/// 若左端会越过 `min_x`（防撞左侧标题）则跳过并返回 0。
pub fn paint_right_spans(
    buf: &mut Buffer,
    min_x: u16,
    end_x: u16,
    y: u16,
    spans: &[(&str, Style)],
    pad_style: Style,
) -> u16 {
    let content_w: u16 = spans
        .iter()
        .map(|(s, _)| u16::try_from(s.width()).unwrap_or(u16::MAX))
        .fold(0u16, u16::saturating_add);
    let total_w = content_w.saturating_add(TEXT_PAD * 2);
    let Some(start_x) = end_x.checked_sub(total_w) else {
        return 0;
    };
    if content_w == 0 || start_x < min_x {
        return 0;
    }
    let mut x = paint_str(buf, start_x, y, " ", pad_style, end_x);
    for (text, st) in spans {
        x = paint_str(buf, x, y, text, *st, end_x);
    }
    paint_str(buf, x, y, " ", pad_style, end_x);
    total_w
}

fn paint_str(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    content: &str,
    cell_style: Style,
    limit_x: u16,
) -> u16 {
    for ch in content.chars() {
        let w = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        if w == 0 {
            continue;
        }
        if x.saturating_add(w) > limit_x {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(cell_style);
            cell.set_diff_option(CellDiffOption::None);
        }
        for offset in 1..w {
            if let Some(cell) = buf.cell_mut((x.saturating_add(offset), y)) {
                cell.reset();
                cell.set_char(' ');
                cell.set_style(cell_style);
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        x = x.saturating_add(w);
    }
    x
}
```

### 4.2 全仓改动点逐项矩阵（已全量审计核对）

| 编号 | 文件与函数 | 现状 | 改造后（方案 A） | 同步耦合点 |
|---|---|---|---|---|
| **1** | `src/ui/left_panel/mod.rs:37-44` `render` | `Block::bordered().title(" Workspaces ")` → `┌ Workspaces ───[+]─[≡]┐` | 改用 `Block::bordered()`（无 `.title`）后调用 `border_text::paint_left_spans` → `┌─ Workspaces ───[+]─[≡]┐` | `add_button_area`（`:367-372`）的 `min_x` 从 `+1 + len + 2` 同步改为 `+2 + len + 2`（即 `left_padded_start(sidebar.x) + len + 2`），防止 `[+]` 压住标题 |
| **2** | `src/ui/left_panel/mod.rs:546-576` `render_agents_header` | `" Agents "` 画在 `row.x` → `│ Agents ───[▼]│` | 从 `row.x + 1` 起调用 `border_text::paint_left_spans` → `│─ Agents ───[▼]│`（`A` 与上方 `Workspaces` 的 `W` 继续严格同列：`area.x + 3`） | `label_area` 起点改 `row.x + 1`，窄宽保护改 `label_width + 1 >= row.width`；更新 `src/ui/tests.rs:262-296` 断言 |
| **3** | `src/ui/main_content/panes.rs:40-58` `render_panes` + `max_title_width` | `Block::bordered().title(" {clipped} ")` → `┌ Title ───` | 改用 `Block::bordered()` 后调用 `border_text::paint_left_spans` → `┌─ Title ───` | `max_title_width(rect)` 改为 `border_text::max_left_content_width(rect.width)`（比旧值少 2 列，确保右侧至少留 ` ─┐`）；`render_border_right_label` 避让起点更新 |
| **4** | `src/ui/main_content/panes.rs:86-169` `render_pane_agent_label` / `render_border_right_label` | `… agent:claude─┐`（左 1 空格、右 0 空格） | 改用 `border_text::paint_right_spans`（`end_x = rect.right() - 2`，`min_x = rect.x + 2 + displayed_title_total + 1`）→ `…─ agent:claude ─┐` | 去掉 `spans` 里手写的前导 `" "`；同步更新 `panes.rs` 单测与 `src/ui/tests.rs:2025-2111` |
| **5** | `src/ui/right_panel/mod.rs:152-189` `render_bottom` | `└─lx-tui · b:dev───[pin]─[▶]┘`（左右均无空格） | `start = border_text::left_padded_start(area.x)`，可用宽度扣前后各 1 空格（`avail = (end - start).saturating_sub(2)`），通过 `border_text::paint_left_spans` 绘制 → `└─ lx-tui · b:dev ───[pin]─[▶]┘`（compact 态 `end = area.right() - 2`，同样 `└─ lx-tui · b:dev ───┘`） | 更新 `src/ui/tests.rs:1648` 等 `"─lx-tui"` 断言与 `right_panel/tests.rs:441-470` 宽度预算测试 |
| **6** | `src/ui/right_panel/prompt/recent.rs:29-62` `close_rect` + `render` | `├ recent ───[x]┤`（`label_x = divider.x`） | `label_x = divider.x + 1`，经 `border_text::paint_left_spans`（limit 为 `close_rect.x` 或 `divider.right() - 1`）→ `├─ recent ───[x]┤` | `close_rect` 的 `label_right` 加 1（与 `divider.x + 1` 同步） |
| **7** | `src/ui/right_panel/prompt/todo_bar.rs:35-70` `collapse_rect` + `render` | `├ todo ───[▼]┤`（`label_x = divider.x`） | 结合模块一：`start_x = divider.x + 1` → `├─ todo · [ ] · P1 ───[▼]┤` | `collapse_rect` 的 `min_label_right` 加 1；更新 `todo_bar/tests.rs` |
| **8** | `src/ui/overlay/agent_title.rs:147-161` `render_recent_rule` | `inner.x + 2`（留了 **2 格** `─`：`│── recent ─│`） | 改为 `inner.x + 1`（留 **1 格** `─`：`│─ recent ───│`），与 `recent.rs` 完全统一 | 检查 `agent_title/tests.rs` 断言 |
| **9** | `src/ui/main_content/lx/input.rs:83-106` `draw`（底分割线右端） | `──────────2 queued─` / `──────Shell mode─`（左右 0 空格） | 改为 `format!(" {label} ")`，`x = rect.right() - width - 1`，宽守卫 `rect.width > width + INPUT_PREFIX + 1`（与顶边 `draw_permission_label` 一致）→ `────────── 2 queued ─` / `────── Shell mode ─` | 检查 `input/tests.rs` 中队列/Shell mode 位置断言 |

#### 已核验**天然合规、无需改动**的边框文字站点

- `src/ui/right_panel/mod.rs:39-60, 125-139`：`┌─ Prompt ─ Todo ───┐`（已合规）
- `src/ui/right_panel/prompt/header.rs:39-48, 129-173`：`├─ paged · Page 1 ─┤`（已合规）
- `src/ui/right_panel/todo/schedule.rs:161-193`：`├─ 2026/11/19 ─── 11-17 ─┤`（已合规）
- `src/ui/main_content/lx/input.rs:24-40`：`─ Read Only ─` / `─ Workspace Write · Auto-approve ─`（已合规）
- `src/ui/main_content/lx/task/btw.rs:164-251`：`─ BTW ─` / `─ QA 2 · title ─`（已合规）
- `src/ui/main_content/lx/task/agents.rs:247-306`：`─ Subagent ─` / `─ Turing [explorer] · private ─`（已合规）

#### 明确排除（按确认边界不动）

- 边框方括号按钮：`[+]`、`[≡]`、`[WEB]`、`[pin]`、`[▶]`、`[◀]`、`[▼]`、`[▲]`、`[x]`
- 居中模态弹窗与命令面板内框首行标题（`│ Title │`）

---

## 5. 文档同步清单

实现完成后需同步更新项目规范文档（遵循 `AGENTS.md`）：

- `docs/standards/tui-design-requirements.md`：
  - 更新 Prompt 底部 Todo 栏分割线展示 `todo · [ ] · P(n)` 与正文全宽对齐说明；
  - 更新 `/addTodo` 选择面板纵向卡片布局与最大高度 `area.height / 2` 说明；
  - 更新 `lx` 审批面板 `Allow all for this session`（纯内存态、快捷键 `A`、队列全放行、输入框顶边 `Auto-approve` 标识与窗格内 Toast）说明；
  - 新增全 App 边框/分割线内嵌文字统一间距规则（`─ 文字 ─`，拐角/边缘留 1 格 `─` + 文字左右各 1 空格）。
- `docs/standards/project-directory-structure.md`：
  - 在 `src/ui/widgets/` 条目下登记 `border_text.rs`。

---

## 6. 风险与回归防护

1. **文件行数上限（生产 ≤ 1000 行，测试 ≤ 1500 行）**：
   - `src/ui/right_panel/prompt/panels.rs` 当前 968 行，本次改造为原位重构（净增行数极少），动完前需核查不超 1000 行；若接近上限可将 Todo 选择器行构建抽到 `panels/todo.rs`。
   - 新增 `src/ui/widgets/border_text.rs` 控制在 ~150 行内。
2. **宽字符（CJK / Emoji）渲染与 diff**：
   - `border_text.rs` 与 `todo_bar.rs` 对多列字符续格一律显式设置 `CellDiffOption::Skip`，杜绝残影。
3. **既有测试精确列位断言**：
   - 本次会预期影响旧列位/旧文本快照测试（`src/ui/tests.rs`、`panes.rs`、`right_panel/tests.rs`、`todo_bar/tests.rs`、`geometry/tests.rs`、`panels/tests.rs`、`command_panel/tests.rs`、`input/tests.rs`、`approval.rs` 等），需在 `task.md` 中逐一更新并补齐新行为的回归测试。
4. **验证策略**：
   - 按模块分阶段执行精确 `cargo test <module>`，全部完成后执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 及全量 `cargo test --all-targets`。
   - 视觉与交互最终由用户运行 `cargo run` 实机验收。

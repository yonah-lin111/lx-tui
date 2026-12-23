# `lx` 工具大折叠增强、用户消息操作、消息复制去缩进与 `New agent` 显示修复：设计文档

> 状态：**已合并入 `dev`（含 3 路并行 Review 与 P0–P3 修复，见同目录 `review.md`）**
> 日期：2026-12-23
> 目标模块：`src/ui/main_content/lx/`、`src/ui/markdown_render/`、`src/ui/overlay/new_agent.rs`、`src/app/`、`src/input/`、`src/event/`、`src/terminal/`、`src/ui/text/`
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`
> 参考实现：`/Users/yonah/projects/agent/opencode-v2`、`/Users/yonah/projects/agent/codex-main`、`/Users/yonah/projects/agent/openclaude-main` 及最新 Codex / OpenCode / Claude Code 设计
> 数据库变更：**无**（不修改 SQLite schema，不递增 `SCHEMA_VERSION`）

---

## 1. 背景与本次改动范围

本次任务统一解决四个与 `lx` 聊天体验及侧栏 Agent 创建相关的核心问题：

1. **工具大折叠（`ToolSummary`）稳定显示重构与消息列表折展快捷键清理**：
   - 参考 `opencode-v2` 的 `grouping.rs:activity_summary` 稳定性设计，将大折叠重构为**单调稳定短名词计数**（不拼动态路径/参数 Hint 防止标题宽度抖动，不使用 `(N)` 后缀，MCP 统一为 `1 <server> call` / `N <server> calls`），并按 B1 口径将 `change_directory`、`inspect_command`、子 Agent 辅助控制工具（`list_agents`/`close_agent`/`interrupt_agent`/`cancel_agent_input`）及历史未暴露工具（`wait_agent`/`preview`）纳入大折叠；同时彻底移除消息列表中的展开/折叠键盘快捷键（`Ctrl+O` 与 `Alt+↑/↓` 选卡），交互统一收口为鼠标点击。
2. **用户消息操作增强（`[c]` 一键复制 + 点击/右键操作菜单）**：
   - 参考 OpenCode v2 的 `Message Actions` 与 Codex / Claude Code 的编辑重发，为用户消息增加首行右端 `[c]` 一键复制按钮（复用 `text::TEMPLATE_BUTTON_COPY`）与点击/右键弹出操作菜单（`Copy` / `Edit in input` / `Fork from here`），覆盖主聊天、Subagent、BTW 与 AI Web 四类视图并按视图能力自动裁剪。
3. **消息列表多行选区复制去缩进与软换行合并（参考 `opencode-v2`）**：
   - 解决当前多行拖动复制把左侧 `STEP_GUTTER`（2 列）、`> ` 前缀、树形连接符（`├─ `/`└─ `/`│  `）全部带入剪贴板的问题；参考 `opencode-v2`（OpenTUI 内容框隔离）在 `Grid` 引入逐行 `GridRowMeta`（内容列区间 + 软换行连接语义），使选区反显高亮与复制 1:1 对齐，同时无损保留代码块与嵌套列表等正文内部缩进。
4. **`New agent` 弹窗中内置 `lx` 显示异常修复**：
   - 修复 `New agent` 弹窗首项显示为 `❯ …/Users/yonah/projects/agent/lx-tui/target/d` 的截断越界 bug，使其正常显示为干净的 `lx`，并加固 `render_row` 的通用宽度分配逻辑。

---

## 2. 已确认的产品与工程边界（`lx-grill` 收口结论）

以下边界已与用户逐轮确认，作为实现与测试的硬约束：

| # | 决策域 | 已确认方案与不变量 |
| --- | --- | --- |
| D1 | 大折叠方向与范围（A1 + C2 + B1） | **稳定单调计数 + 辅助工具折叠**：保留 `edit` / `apply_patch` / `write`、`ask` / `ask_async`、`update_plan`、`enter_plan` / `request_build`、`spawn_agent` / `send_input` / `resume_agent` / `hybrid_agent` 及含异常 Hook 的工具独立展示；将只读探索、命令（含 `inspect_command`）、MCP、`change_directory`、子 Agent 辅助控制工具（`list_agents`/`close_agent`/`interrupt_agent`/`cancel_agent_input`）、历史未暴露工具（`wait_agent`/`preview`）及未知工具全部纳入大折叠。标题参考 `opencode-v2` 采用**单调稳定短名词计数**（仅统计已落定项，无动态路径/参数 Hint、无 `(N)` 后缀，全部桶统一 `<count> <noun>`，MCP 为 `1 <server> call` / `N <server> calls`；尚无落定项时显示首个运行项固定短状态词如 `Thinking…` / `Reading…` / `Running command…` / `Calling <server>…`）；折叠/展开前缀保持 `» ` / `« `，最多 3 行、2 列悬挂缩进、尾部异常计数保底。 |
| D2 | 消息列表折叠快捷键 | **不新增**任何全局大折叠快捷键，且**彻底移除**消息列表中现有的 `Ctrl+O`（含卡片/Compact 折展及 `Ctrl+O` 打开后台任务面板）与 `Alt+↑/↓` 选卡逻辑；同步清理死状态 `selected_tool` / `selected_compact`。后台任务面板仍通过「光标在输入框末行按 `↓`」或「点击运行中命令卡片」打开；Automation 模式下的 `Alt+↑` 排队消息拉回保留（`LxInput::RecallQueued`）。 |
| D3 | 用户消息交互入口 | **一键 `[c]` 复制 + 点击/右键操作菜单**：用户消息首行右端绘制 `[c]`（复用 `text::TEMPLATE_BUTTON_COPY`，与代码块 `[c]` 同款风格，不参与选区/复制），点击即复制解码后的纯文本正文并弹窗格内 `Clipboard` Toast；左键单击用户消息正文（无拖动、非芯片/展开行/`[c]`）或右键用户消息弹出操作菜单。 |
| D4 | 用户消息操作清单与细节 | 固定核心操作：`Copy`（经 `app::paste::expand_pasted_text` 解码 `<pasted-...>` 芯片还原纯文本正文）、`Edit in input`（经 `replace_input` 保留芯片与 `@` 引用原文回填当前输入框，**覆盖**现有草稿且单步可 `^z` 撤销）、`Fork from here`（复用 `fork::fork_from_message` 从该消息前分叉新会话）。全视图覆盖（主聊天 / Subagent / BTW / AI Web），按视图能力裁剪（仅主聊天本地/Automation 会话且满足 `can_fork_message` 时显示 `Fork from here`；无输入框的只读视图仅显示 `Copy`）。嵌套 `lx` 中右键仅在命中用户消息（排除置顶覆盖行）或既有输入芯片/选区、浮层时透传给 `lx`，历史空白区仍由外层弹出窗格菜单。 |
| D5 | 消息复制去缩进与软换行 | **跳过左侧装饰槽（高亮 + 复制一致）且合并软换行**：`Grid` 登记逐行 `content_min_col` / `content_max_col` / `soft_wrap` / `selectable`；拖选高亮、双击选词、三击选行与 `copy_text` 全部遵守同一列边界（排除 `● `/`■ `/`> `/树连接符/`▎`/`[c]`）；保留正文内部真实缩进；软换行续行在跨行选区复制时自动还原逻辑行（词边界换行补空格，硬切/CJK 无缝拼接）。 |
| D6 | `New agent` 弹窗 `lx` 显示 | 内置 `lx` 条目**纯显示 `lx`**（与 `opencode` / `codex` / `claude` / `agy` 对齐，不显示宿主绝对路径）；同时修复 `render_row` 宽度预算，优先保证左侧 `label` 完整，右侧外部别名命令（如 `opencode2`）仅在剩余空间内截断展示。 |

---

## 3. 外部标杆对比摘要

| 维度 | OpenCode (`opencode-v2`) | Codex CLI (`codex-main`) | Claude Code (`openclaude-main` + 官方) | 本次 `lx-tui` 采纳点 |
| --- | --- | --- | --- | --- |
| 工具折叠范围 | `grouping.rs`: `low` 全折叠 / `medium` 折探索+思考 / `high` 展开；`question` 与待审批弹出 | `exec_cell/model.rs`: 仅合并连续只读 `Read\|ListFiles\|Search` | `collapseReadSearch.ts`: 折 read/search/list/MCP/bash，keep edit/write/ask | 维持 `lx` 平衡口径（保留 edit/write/ask/plan/subagent/cwd 独立），优化摘要归类与可读性 |
| 运行态展示 | 防抖状态词 `Running <noun>…` + spinner | `• Exploring` + 子项列表 | `CollapsedReadSearchContent.tsx`: 进行时 + 最新文件/pattern **实时 Hint** | 引入运行态实时 Hint（显示当前活跃工具的目标路径/pattern/命令/MCP 方法） |
| 用户消息操作 | `messages/user.rs` + `dialogs/message.rs`: 点击弹 `Message Actions`（`Copy` / `Revert` / `Fork` / `Jump to`） | 双 `Esc` 回溯并回填输入框编辑重发 | `MessageActionsBar`: `enter edit · c copy` + 双 `Esc` Rewind | 融合两者：首行 `[c]` 一键复制 + 点击/右键菜单（`Copy` / `Edit in input` / `Fork from here`） |
| 多行复制去缩进 | OpenTUI 组件模型：`Text` 渲染节点有独立内容盒，外层 `padding`/`border` 不进 `selected_text()` | 终端原生选区 | 终端原生选区 | 在 `lx` 的 `Grid` 层引入逐行 `GridRowMeta`（内容列边界 + 软换行语义），精准复刻内容盒隔离 |

---

## 4. 详细设计

### 4.1 模块一：`lx` 工具大折叠调整与折展快捷键清理

#### 4.1.1 目标视觉与摘要文案规范（最终稳定版，对齐 `opencode-v2`）

折叠与展开的视觉层级保持轻量压暗单行/多行风格（不引入方块/圆点，沿用 2 列 `» ` / `« ` 槽位，最多 3 行、2 列悬挂缩进、尾部异常状态绝对保底）：

```text
尚无已完成项（仅首个运行项固定短状态词，无动态参数/路径 Hint）：
  » Thinking…
  » Reading…
  » Running command…
  » Calling codegraph…

已有已完成项（单调递增短名词计数，全部桶统一 `<count> <noun>`、不使用 `(N)`）：
  » 1 read, 2 commands…
  » 2 thoughts, 3 reads, 1 search, 2 commands, 2 codegraph calls, 1 change_directory
  » 1 read, 3 commands · 2 hooks · 1 failed

展开态（点击摘要头原地展开，下方铺 chat_summary_expanded_bg 淡灰底）：
  « 2 thoughts, 3 reads, 1 search, 2 commands
    ● Thought · 4.0s
    ■ Read · 3 calls
      ├─ src/ui/main_content/lx/selection.rs (L525-719)
      ...
```

**核心设计决策（演进自 `opencode-v2` `grouping.rs:activity_summary`）**：

1. **移除动态参数/路径 Hint，改为单调稳定计数（A1 + C2）**：
   - 仅统计已落定（非运行中）步骤，按固定顺序以 `, ` 拼接：`N thought(s)`、`N read(s)`、`N search(es)`（`search`/`glob`）、`N web search(es)`、`N command(s)`（`exec_command`/`write_stdin`/`inspect_command`）、`N time check(s)`（`curr_time`）、`N <server> call(s)`（MCP 与资源工具，无 server 或 `"all servers"` 归一化为 `mcp`）、`N <tool_name>`（非 MCP 辅助/自定义工具，如 `1 change_directory`、`2 list_agents`）；
   - 尚无落定项时回落首个运行项固定短状态词（`Thinking…` / `Reading…` / `Searching…` / `Searching web…` / `Running command…` / `Checking time…` / `Calling <server>…` / `Running <tool_name>…`）；
   - 彻底取消 `(N)` 计数后缀与思考耗时展示，消除流式过程中的标题宽度抖动。
2. **折叠范围按 B1 扩展（`src/app/state/lx/chat/queries.rs::is_summary_collapsible_tool_name`）**：
   - 独立外露：`edit`/`apply_patch`/`write`、`ask`/`ask_async`、`update_plan`、`enter_plan`/`request_build`、`spawn_agent`/`send_input`/`resume_agent`/`hybrid_agent` 及含异常 Hook 的工具；
   - 纳入大折叠：只读探索、命令（含 `inspect_command`）、MCP、`change_directory`、子 Agent 辅助控制（`list_agents`/`close_agent`/`interrupt_agent`/`cancel_agent_input`）、历史未暴露工具（`wait_agent`/`preview`）及未知工具。
3. **行数与保底规则**：最多 3 行（`MAX_SUMMARY_LINES = 3`），2 列悬挂缩进；末尾 ` · N failed` / ` · N interrupted` / ` · N cancelled` 绝对保底不丢；续行按实际折行方式记录 `SoftWrapJoin`（词边界 `Space`、硬切 `Direct`）。

#### 4.1.2 彻底移除消息列表展开/折叠快捷键（`Ctrl+O` 与 `Alt+↑/↓` 选卡）

根据已确认的边界 D2，必须做**干净减法**，不留死状态和悬空路由：

1. **输入路由层（`src/input/mod.rs` & `src/app/actions.rs`）**：
   - 删除 `LxInput::ToggleToolDetail` 与 `LxInput::SelectNextTool`；
   - 原 `LxInput::SelectPrevTool`（`Alt+↑`）仅保留给 Automation 队列拉回，重命名为语义精确的 `LxInput::RecallQueued`（`(false, true, KeyCode::Up) => Some(LxInput::RecallQueued)`），在非 Automation / 空队列时无副作用（no-op）；
   - `Ctrl+O`（`'o' | 'O'` in `route_lx_input`）彻底移除，不再映射到任何 `LxInput`（在 `lx` 页面被未映射键吞掉）；
   - `(false, true, KeyCode::Down)` 不再映射到选卡动作。
2. **状态层（`src/app/state/lx/chat.rs` & `queries.rs`）**：
   - 移除 `LxChat::selected_tool: Option<(String, String)>` 与 `LxChat::selected_compact: Option<String>` 字段及所有重置代码；
   - 移除不再被任何路径调用的 `LxChat::tool_hidden_by_collapsed_summary`（先用 `search` 确认无外部调用方再删除，保持优雅精简）。
3. **更新层（`src/app/update/pane.rs` & `src/app/update/chat/process.rs`）**：
   - 删除 `open_task_for_selected_tool`、`select_adjacent_tool`、`expandable_cards`、`latest_expandable`、`latest_compact_checkpoint` 等仅服务于 `Ctrl+O` / `Alt+↑/↓` 的函数；
   - **严格保留**：
     - 鼠标点击展开/收起全部卡片与 `ToolSummary`（`toggle_lx_card` / `toggle_summary_group` / `collapse_sticky_summary` / `compact::toggle_checkpoint`）；
     - 后台任务面板的其他进入入口：输入框光标在末行按 `↓` 打开后台任务面板、点击运行中命令卡片的 `open task panel · live output` 打开并定位到该进程（`open_task_page_at` 完整保留！）；
     - 历史区与任务面板的 `Esc`、`PageUp`/`PageDown` 等导航不受影响。
4. **文档与 UI 文案清理**：
   - 检查 `src/ui/text/` 中是否残留 `^o` / `Alt+↑/↓` 提示文案并清理；
   - 更新 `docs/standards/tui-design-requirements.md` 中关于 `Ctrl+O` 和 `Alt+↑/↓` 的旧描述。

---

### 4.2 模块二：`lx` 用户消息操作增强

#### 4.2.1 视觉布局与几何契约

用户消息首行右端展示轻量 `[c]` 复制按钮（与代码块头部 `[c]` 共用 `text::TEMPLATE_BUTTON_COPY` 常量与同款风格），右侧不留多余尾随空白：

```text
正常宽度（>= 10 列）：
┌────────────────────────────────────────────────────────┐
│ > Fix the copy indentation bug in lx history       [c] │
│   and check the New agent modal display                │
└────────────────────────────────────────────────────────┘

窄宽度（< 8 列，无法同时容纳 "> " + 1 列文本 + " " + "[c]"）：
  自动隐藏 [c]（但点击/右键用户消息正文仍可打开操作菜单执行 Copy）。

左键单击正文 / 右键用户消息打开操作菜单（锚定点击坐标，复用 ui/widgets/menu.rs）：
┌──────────────────┐
│ Copy             │
│ Edit in input    │
│ Fork from here   │
└──────────────────┘
```

**几何与折行不变量**：
- 按钮常量复用 `COPY_BTN = text::TEMPLATE_BUTTON_COPY`（`"[c]"`，宽 3 列），左侧预留 1 列间隔空白（`COPY_BTN_GAP = 1`，共占用首行右端 `4` 列）。
- **首行正文可用宽度**：当 `rect.width >= USER_INDENT + 1 + COPY_BTN_GAP + COPY_BTN_W`（即 `width >= 7`）时，**仅首行（`offset == 0`）**的正文右边界收缩为 `first_line_max_w = avail_w.saturating_sub(COPY_BTN_GAP + COPY_BTN_W)`，后续行保持完整 `avail_w`！
  - 这样长首行正文会自动在 `[c]` 左侧提前软换行，绝不与 `[c]` 重叠覆盖，且 `wrap_user_projection` 在首行就知晓精确宽度，保证 `snapshot` 行数、绘制与命中 100% 同源！
- **按钮样式**：`style::muted().patch(bg)`（与代码块 `[c]` 一致，铺用户消息同款 `bg`，避免割裂底色；无 Tooltip）。
- **选区隔离**：首行在 `Grid` 登记 `content_max_col = Some(btn_x)`（或 `btn_x.saturating_sub(COPY_BTN_GAP)`），确保拖选用户消息时绝不会把 `[c]` 选进高亮或复制到剪贴板！
- **置顶用户消息行（`sticky.rs`）**：置顶行仍保持点击跳回原消息的语义，不画 `[c]`，避免与单行跳转交互混淆。

#### 4.2.2 命中优先级与交互状态机

在 `src/ui/main_content/lx/history/cards.rs` 中扩展 `CardKind` 与 `CardTarget`：

```rust
// src/ui/main_content/lx/history/cards.rs
pub(crate) enum CardKind {
    // ... 既有变体
    /// 用户消息首行右端 `[c]` 一键复制按钮。
    UserCopy {
        message_id: String,
    },
    /// 用户消息正文操作热区（单击未拖动或右键打开操作菜单）。
    UserAction {
        message_id: String,
    },
}

// src/app/state/lx/chat/cards.rs
pub enum CardTarget {
    // ... 既有变体
    /// 点击用户消息 `[c]` 一键复制解码后的纯文本正文。
    UserCopy {
        message_id: String,
    },
    /// 单击或右键用户消息正文打开操作菜单（携带屏幕锚点坐标）。
    UserAction {
        message_id: String,
        anchor: (u16, u16),
    },
}
```

**同一坐标命中优先级（由高到低，避免任何冲突）**：
1. `CardKind::UserCopy`（首行 `[c]` 精确 3 列区间）→ 立即执行复制并弹当前 `lx` 窗格内 `Clipboard` Toast，**保留已有选区**（与代码块 `[c]` 完全一致）；
2. `CardKind::UserPaste`（折叠/展开的粘贴芯片）→ 保持原有展开/收起芯片逻辑；
3. `CardKind::UserMessage`（长消息末行 `… N more lines` 提示行）→ 保持原有展开/收起长消息逻辑；
4. `CardKind::UserAction`（覆盖用户消息全部 `text_lines` 行，不含附件树行，首行扣除 `[c]` 列）：
   - **左键按下 → 松开**：走 `lx` 既有点击判据（仅当未发生拖动且不是双击/三击选词选行，即 `click_count == 1 && anchor == cursor` 时触发），清除空选区并在松开坐标打开 `Message Actions` 菜单；如果用户拖选了文本，松开保留选区、**绝不**弹菜单（对齐 `opencode-v2` `user.rs:59`）！
   - **右键按下**：直接命中 `UserAction` 区域并在右键坐标打开 `Message Actions` 菜单。

#### 4.2.3 视图能力矩阵与三个核心动作实现

新增纯数据上下文枚举 `UserMessageSurface`（复用 `HistorySurface` / `TaskTab` 推导）：

| 动作 | 英文标签（`src/ui/text.rs`） | 主聊天（Native/Hybrid/Automation） | 主聊天（AI Web） | Subagent 详情 | BTW 面板 | External 详情 |
| --- | --- | --- | --- | --- | --- | --- |
| `Copy` | `Copy` | ✅ | ✅ | ✅ | ✅ | ✅ |
| `Edit in input` | `Edit in input` | ✅ | ✅ | ✅（填入子 Agent composer） | ✅（填入 BTW composer） | ❌（无输入框，隐藏） |
| `Fork from here` | `Fork from here` | ✅（需满足 `/fork` 条件） | ❌（隐藏） | ❌（隐藏） | ❌（隐藏） | ❌（隐藏） |

**`Fork from here` 显示与可用条件（与 `src/app/update/chat/fork.rs:25-36` 同源）**：
- 仅在主聊天、非 AI Web、非 Shell 模式、有有效 `session_id`、且目标消息为普通用户消息（`role == "user" && kind == "chat" && reports.is_empty() && !is_build_approved() && !is_async_answer()`）时显示菜单项；
- 点击执行时，若会话正在流式生成/加载中/运行本地命令，复用 `LX_FORK_BUSY` 在当前 `lx` 窗格内弹 Warning Toast；否则直接复用 `fork::fork_at_message(state, pane, Some(message_id))` 发起分叉效应（不再二次弹 `/fork` 节点列表！）。

**三个动作的精确语义**：

1. **`Copy`（芯片解码还原纯文本）**：
   - 从目标视图的 `ChatMessageView` 取出原始消息文本 `raw = message.text()`；
   - 经 `crate::app::paste::decode_folded_pastes(&raw)`（若现有 `app::paste` 已有解码/展开辅助则直接复用，否则在 `src/app/paste/` 抽一个纯函数 `expand_pasted_tags(raw: &str) -> String`，把所有合法 `<pasted-... lines="N">escaped_body</pasted-...>` 替换为反转义后的原始正文，普通文本与 `@` 引用原样保留）；
   - 空串不写剪贴板；非空串写入系统剪贴板（复用既有 `platform::copy_to_clipboard`），并在当前 `lx` 窗格内弹 `Clipboard` Toast（`Copied N chars` / `Copied 1 char`）。

2. **`Edit in input`（可撤销覆盖草稿）**：
   - 将目标消息的**原始文本**（保留 `<pasted-...>` 语义标签与 `@` 引用，使芯片在输入框内依然以芯片形态可编辑）写入当前视图的活跃输入框（主聊天 `lx.input` / Subagent 详情 composer / BTW composer）；
   - 通过编辑器的**可撤销替换方法**（如 `replace_text_undoable(&mut self, text)`：先向 undo 栈压入当前草稿快照并递增 `revision`，再覆写正文并将光标移至文末、清除选区与瞬时面板、同步退出 Shell 模式若原处于 Shell 模式）；
   - 用户如反悔只需按一次 `Ctrl+Z` / `Cmd+Z` 即可完整恢复原草稿！
   - 若原草稿非空或已填入，聚焦输入框并无需额外阻断弹窗（或给轻量信息提示，不打断编辑）。

3. **`Fork from here`**：
   - 在 `src/app/update/chat/fork.rs` 中抽取可复用的 `pub fn fork_from_message(state: &mut AppState, pane: PaneId, message_id: String) -> bool`，复用现有的 session loading / busy 检查和 `Effect::ForkSession { pane, session_id, before_message_id: Some(message_id) }` 派发逻辑，确保与 `/fork` 命令 100% 同源、零重复代码。

#### 4.2.4 菜单载体与嵌套 `lx` 右键透传（`OSC 777;lx-rc` 多矩形扩展）

1. **菜单载体**：复用现有全局 `Overlay::Menu(ContextMenu)` 与 `ui/widgets/menu.rs`（直角强调色边框、无标题栏、无透明底问题、支持 `↑/↓/Enter/Esc` + 悬停高亮 + 点击外关闭），新增三种 `MenuAction`：
   ```rust
   // src/app/overlay/mod.rs
   pub enum MenuAction {
       // ... 既有变体
       LxUserCopy { pane: PaneId, surface: HistorySurface, message_id: String },
       LxUserEditInInput { pane: PaneId, surface: HistorySurface, message_id: String },
       LxUserForkFromHere { pane: PaneId, message_id: String },
   }
   ```
   - 独立 `lx` 进程与右侧 `Web` Tab 均运行在 `AppState` + `Overlay::Menu` 架构上，一套菜单代码同时覆盖两者！
2. **嵌套 `lx` 右键透传（`OSC 777;lx-rc` 向后兼容升级）**：
   - 现状问题：`src/event/standalone_osc.rs:28-72` 仅发送单个 `Rect`（如 `lx-rc;x,y,w,h`）。
   - 升级协议：允许分号分隔多个矩形：`\x1b]777;lx-rc;x1,y1,w1,h1;x2,y2,w2,h2\x07`（空集合仍发 `none`；单矩形格式完全兼容旧解析）。
   - `src/terminal/mod.rs`：将 `lx_right_click_zone: Option<Rect>` 升级为 `lx_right_click_zones: Vec<Rect>`，提供 `contains_lx_right_click(col, row) -> bool`（遍历 `zones` 判命中）。
   - `src/event/standalone_osc.rs`：`desired_right_click_zones(state, screen, cache) -> Vec<Rect>` 收集：
     - 若 `state.overlay.is_some()` → `[screen]`；
     - 否则收集：当前历史视口内所有可见用户消息的屏幕矩形（来自 `history_hit::visible_user_message_rects`） + 原有输入框芯片/选区条件满足时的输入框矩形。
   - **效果**：在嵌套 `lx` 窗格内，右键用户消息精准透传给 `lx` 弹出 `Copy / Edit in input / Fork from here`；右键历史空白区、工具卡或助手正文时仍由外层 `lx-tui` 弹窗格菜单（`Split right / Split down / Close`），互不抢占！

---

### 4.3 模块三：消息列表多行选区复制去缩进与软换行合并（参考 `opencode-v2`）

#### 4.3.1 根因复盘与架构思路

当前 `lx-tui` 复制多行产生多余缩进的根因（已逐行核实）：
- `src/ui/main_content/lx/selection.rs:649-652` 对非表格、非代码块正文行一律使用 `min_col = 0`；
- `row_col_bounds`（`selection.rs:758`）在多行选区中，首行从 `start.1` 开始，但第 2 行起一律从 `col 0` 开始；
- 而 `lx` 历史每一行在 `col 0..min_col` 都绘制了视觉布局槽位：
  - 助手正文 / 思考块：`STEP_GUTTER = 2`（首行 `● `、续行 `"  "`）；
  - 用户消息：`USER_INDENT = 2`（首行 `> `、续行 `"  "`）；
  - 单工具卡 / 命令卡 / 系统事件卡：`  ├─ ` / `  └─ ` / `  │  `（5 列）；
  - 合并工具组内层条目：树体再缩进 3 列（共 8 列）；
  - 列表/引用软换行续行：`STEP_GUTTER + hang`（悬挂对齐空白）。
- `opencode-v2`（OpenTUI）之所以不复制多余缩进，是因为每个 `Text` 节点都持有独立的内容区边界与原始逻辑文本，布局 padding/border 不在文本节点内。

在 `lx-tui` 的 `Grid` 架构中，最优雅、零侵入且高性能的等价方案是**把现有零散的 `code_rows` 扩展为统一的逐行选区元数据 `GridRowMeta`**——每个绘制函数写入行内容时顺手登记该行的真实正文列范围与软换行标记，选区渲染与复制完全消费同一份元数据！

#### 4.3.2 核心数据结构（`src/ui/main_content/lx/grid.rs` & `src/ui/markdown_render.rs`）

```rust
// src/ui/markdown_render.rs
/// 视觉行与上一视觉行之间的软换行连接语义（供选区复制还原逻辑行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoftWrapJoin {
    /// 逻辑行首行（硬换行或块起点），复制时前置 `\n`。
    #[default]
    None,
    /// 在宽字符/长单词边界硬切产生的软换行续行，复制时直接无缝拼接（不插 `\n`、不插空格）。
    Direct,
    /// 在空白字符处断行并消费了断行空格的软换行续行，复制时补回单个空格 `' '` 拼接。
    Space,
}

// MdLine 新增两个字段：
pub struct MdLine {
    pub indent: u16,
    pub hang: u16,
    pub cont_prefix: Option<(String, Style)>,
    pub spans: Vec<(String, Style)>,
    pub links: Vec<MdLinkSpan>,
    pub table: Option<TableLineRef>,
    pub code: Option<CodeLineKind>,
    /// 该视觉行在 `STEP_GUTTER` 之后额外属于纯排版悬挂对齐（非正文语义缩进）的列数。
    /// 例：嵌套列表首行 `  • foo` 中 `indent = 2` 属于正文缩进，`hang_pad = 0`；
    ///     其软换行续行 `    bar` 中 `indent = 4`，`hang_pad = 4`（跳过对齐空白，拼接后为 `  • foo bar`）。
    pub hang_pad: u16,
    /// 本视觉行相对上一视觉行的软换行连接方式。
    pub soft_wrap: SoftWrapJoin,
}
```

```rust
// src/ui/main_content/lx/grid.rs
/// 网格中单行的选区与复制边界元数据（所有列偏移均相对 `Grid.area.x`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GridRowMeta {
    /// 可选正文起始列（包含）：跳过左侧装饰槽（`● `、`> `、`├─ `、`│  `、`▎`、悬挂空白等）。
    pub(crate) content_min_col: u16,
    /// 可选正文结束列（不包含）；`None` 表示延伸至网格右缘（如用户消息首行设为 `[c]` 左缘）。
    pub(crate) content_max_col: Option<u16>,
    /// 是否允许被选中与复制；`false` 表示纯装饰行（如代码块顶边/头部、纯 `  │  ` 组分隔行）。
    pub(crate) selectable: bool,
    /// 本行与上一行的软换行连接方式。
    pub(crate) soft_wrap: crate::ui::markdown_render::SoftWrapJoin,
}

impl Default for GridRowMeta {
    fn default() -> Self {
        Self {
            content_min_col: 0,
            content_max_col: None,
            selectable: true,
            soft_wrap: crate::ui::markdown_render::SoftWrapJoin::None,
        }
    }
}
```

`Grid` 上新增 `row_meta: Vec<GridRowMeta>` 及辅助方法：
- `set_row_meta(&mut self, y: u16, meta: GridRowMeta)`
- `row_meta_at(&self, dy: u16) -> GridRowMeta`（越界返回 `Default`）
- 保留 `GridCodeRow`（或由 `set_code_row` 同步填充 `row_meta`：`Chrome` → `selectable = false`；`Body { bar_col }` → `content_min_col = bar_col + 1, soft_wrap = SoftWrapJoin::None`，保持最小改动与零遗漏！）。

#### 4.3.3 全部绘制路径的 `GridRowMeta` 登记口径表

| 渲染块类型 | 所在文件 | `content_min_col` | `content_max_col` | `selectable` | `soft_wrap` |
| --- | --- | --- | --- | --- | --- |
| 助手 Markdown 普通行（段落/标题/列表首行/引用首行） | `history/paint.rs:draw_markdown` | `STEP_GUTTER` (2) | `None` | `true` | `SoftWrapJoin::None`（保留 `line.indent` 语义缩进！） |
| 助手 Markdown 软换行续行 | `history/paint.rs:draw_markdown` | `STEP_GUTTER + line.hang_pad` | `None` | `true` | `line.soft_wrap`（`Space` / `Direct`） |
| 助手 Markdown 代码块顶边/头部 | `history/paint.rs:draw_markdown` | — | — | `false` | `None` |
| 助手 Markdown 代码块正文行 | `history/paint.rs:draw_markdown` | `bar_col + 1` | `None` | `true` | `None`（保留全部代码缩进与原始换行） |
| 助手 Markdown 表格行 | `history/paint.rs:draw_markdown` | 走现有 `GridTableRow` 专属路径（不变） | — | — | — |
| 用户消息首行（有 `[c]` 时） | `history/paint.rs:draw_user_text` | `USER_INDENT` (2) | `Some(btn_x - 1)` | `true` | `None` |
| 用户消息首行（窄屏隐藏 `[c]` 时） | `history/paint.rs:draw_user_text` | `USER_INDENT` (2) | `None` | `true` | `None` |
| 用户消息后续行 | `history/paint.rs:draw_user_text` | `USER_INDENT` (2) | `None` | `true` | `line.soft_wrap`（由 `wrap_user_projection` 产出） |
| 用户消息 `… N more lines` 提示行 | `history/paint.rs:draw_user_text` | `USER_INDENT` (2) | `None` | `true` | `None` |
| 用户/助手附件树行（`├─ File: ...`） | `history/paint.rs:draw_ref_lines` | `TREE_PREFIX_COLS`（树前缀后） | `None` | `true` | `None` |
| 思考块标题行（`● Thought · 2s`） | `history/paint.rs` | `STEP_GUTTER` (2) | `None` | `true` | `None` |
| 思考块展开正文行 | `history/paint.rs` | `STEP_GUTTER + line.hang_pad`（或树前缀后） | `None` | `true` | `line.soft_wrap` |
| 大折叠摘要头（`» ...` / `« ...`） | `history/tool_summary.rs` | `CONTINUATION_INDENT` (2) | `None` | `true` | 第 1 行 `None`；第 2/3 续行 `Space`（词折行）/`Direct` |
| 工具卡 / 命令卡 / 系统事件卡 / 子 Agent 汇报标题行 | `history/tool/`、`user_shell.rs`、`system_card.rs` | `STEP_GUTTER` (2) | `None` | `true` | `None` |
| 工具卡树体行（单卡 `  ├─ ` / `  └─ ` / `  │  `；合并组内层 +3 列） | `history/tool/`、`user_shell.rs`、`system_card.rs` | 树前缀结束列（如 5 或 8，`+ line.hang_pad`） | `None` | `true`（纯空白分隔行 `  │  ` 为 `false`） | 来自对应 `wrap` / `MdLine` |
| Diff 卡片内容行 | `history/tool/file_diff.rs` | 树前缀结束列（保留 `+`/`-` 与代码缩进，或行号后） | `None` | `true` | `None`（续行可标 `Direct`） |
| 后台任务日志输出（`Processes`） | `task/` | `0` | `None` | `true` | `None` |

#### 4.3.4 `wrap_md_line` 与 `wrap_user_projection` 的软换行标记规则

在 `src/ui/markdown_render/wrap.rs` 的 `wrap_md_line` 中，原本就已经区分了「按空白词边界折行（并跳过行首空白）」与「超长词/宽字符强制折行」：
- 第 1 条产出的视觉行：`hang_pad = 0`，`soft_wrap = SoftWrapJoin::None`；
- 后续视觉行：
  - 若是因为遇到空白符断行并吞掉了断行处的空格：`soft_wrap = SoftWrapJoin::Space`；
  - 若是因为单个不可断词/中文字符超宽强制折行（未吞掉空格）：`soft_wrap = SoftWrapJoin::Direct`；
  - `hang_pad = cont_indent`（即 `indent + hang`，或在有 `cont_prefix` 时为 `indent + cont_prefix_width`），使续行拷贝时跳过悬挂对齐空格！
- 同理，在 `src/ui/main_content/lx/history/rows.rs` 的 `wrap_user_projection` 中给 `UserTextLine` 新增 `pub(crate) soft_wrap: SoftWrapJoin`：
  - 遇原始 `\n` 硬换行 → 下一行 `SoftWrapJoin::None`；
  - 同逻辑行因列宽折行：词边界吞空白 → `SoftWrapJoin::Space`，硬切 → `SoftWrapJoin::Direct`；
  - 折叠芯片独立成段/展开预览行按原始 `\n` 保持 `None`，软折行按同规则标记。

#### 4.3.5 `paint_selection`、`unit_cell_range_opt` 与 `copy_text` 统一消费算法

1. **`effective_row_bounds` 共享纯函数（`src/ui/main_content/lx/selection.rs`）**：

```rust
/// 计算单行在选区与 `GridRowMeta` 约束下的有效列区间 `(col0, col1)`（闭区间）。
/// 不可选行或选区完全落在装饰槽内时返回 `None`。
fn effective_row_bounds(
    row: usize,
    start: (i32, u16),
    end: (i32, u16),
    width: u16,
    meta: GridRowMeta,
) -> Option<(u16, u16)> {
    if !meta.selectable {
        return None;
    }
    let (raw_col0, raw_col1) = row_col_bounds(row, start, end, width)?;
    let max_allowed = meta
        .content_max_col
        .map(|limit| limit.min(width))
        .unwrap_or(width);
    if max_allowed == 0 || meta.content_min_col >= max_allowed {
        return None;
    }
    let col0 = raw_col0.max(meta.content_min_col);
    let col1 = raw_col1.min(max_allowed - 1);
    (col0 <= col1).then_some((col0, col1))
}
```

2. **`paint_selection`**：
   - 非表格行统一调用 `effective_row_bounds(row, start, end, geom.rect.width, grid.row_meta_at(y))`；
   - 结果：拖选时左侧 `● `、`> `、`  `、`├─ `、`└─ `、`│  `、`▎` 及右侧 `[c]` 均**不被反显**，视觉所见即剪贴板所得！
3. **`unit_cell_range_opt`（双击选词 / 三击选行）**：
   - 使用 `meta = grid.row_meta_at(0)`：若 `!meta.selectable` 返回 `None`；
   - `Line` 粒度返回 `[meta.content_min_col, max_allowed - 1]`（三击选行绝不把 `● `、`> ` 或 `[c]` 选进去！）；
   - `Word` 粒度在 `[meta.content_min_col, max_allowed)` 内分词，光标落在装饰槽上自动夹取或忽略。
4. **`copy_text`（去缩进 + 软换行还原核心循环）**：

```rust
struct ExtractedRow {
    text: String,
    soft_wrap: SoftWrapJoin,
    /// 上一行是否被完整选到其正文尾部（供下一软换行行决定是否拼接）。
    reached_row_end: bool,
    /// 本行是否从正文起点（`content_min_col`）开始选中。
    started_at_content_min: bool,
}
```

拼接规则（逐行处理）：
- 当提取到当前行 `cur` 时：
  - 若结果中已有前一行 `prev` 且满足全部三个条件：
    1. `cur.soft_wrap != SoftWrapJoin::None`
    2. `prev.reached_row_end == true`（上一行在跨行选区中未在中途截断，即 `row_i32 < end.0`）
    3. `cur.started_at_content_min == true`（本行从 `content_min_col` 起选）
    则将 `cur.text` 拼接到上一行末尾：
    - `SoftWrapJoin::Space` → 若上一行不以空白结尾且本行不以空白开头，追加 `' '` 再追加 `cur.text`；
    - `SoftWrapJoin::Direct` → 直接追加 `cur.text`；
  - 否则作为新的一行 `push` 进输出 `Vec<String>`！
- **关键边界校验**：
  - 空行（如段落间空行、代码块内空行）：`selectable == true` 且全空，仍保留为一个 `""` 项，从而保留段落间空行；仅尾随无意义空行在结尾 `pop`（现有逻辑 `selection.rs:677-679`）。
  - 嵌套列表：
    ```text
      ● First item
          - nested item wrapped
            onto next line
    ```
    - 第 1 行：`content_min_col = 2`，`text = "First item"`；
    - 第 2 行：`content_min_col = 2`（保留 `line.indent = 4`？注意 Markdown 嵌套列表相对根为 2 空格，即 `    - nested` 去掉 `STEP_GUTTER=2` 后为 `"  - nested item wrapped"`！）；
    - 第 3 行：`content_min_col = 2 + hang_pad(=4)` = 6，`soft_wrap = Space`，`text = "onto next line"`；
    - 拼接结果：
      ```text
      First item
        - nested item wrapped onto next line
      ```
    - 完美容纳语义缩进，零多余槽位空格，零伪换行！
  - 跨块选区（例如从用户消息拖到助手消息）：新块首行恒为 `SoftWrapJoin::None`，绝不会错误粘连不同消息或不同块。
  - 跨 `COPY_CHUNK_ROWS`（256 行分块）边界：`prev_reached_end` 状态在 `while chunk_start <= last_row` 循环外维护，即使 300 行的超长软折段落跨分块也能正确拼接！

---

### 4.4 模块四：`New agent` 弹窗中 `lx` 显示异常修复

#### 4.4.1 根因定位（已验证）

1. `src/detect/mod.rs:92-114`：`installed_agents_with_builtin_lx` 构造内置 `lx` 时，写入 `InstalledAgent { kind: AgentKind::Lx, command: "'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat" }`；
2. `src/ui/overlay/new_agent.rs:286-315`：`render_row` 判定 `let command = (agent.command != label).then_some(agent.command.as_str());`，由于 `agent.command` 是长绝对路径，`command_width`（约 58 列）大于弹窗内宽（`NEW_AGENT_WIDTH - 4 = 44` 列），导致：
   - `label_width = width.saturating_sub(marker.width()).saturating_sub(command_width)...max(1)` → 计算得 `1`；
   - `ellipsize_width("lx", 1)` → 变成 `"…"`；
   - 右侧未截断的 `command` 紧跟在 `"…"` 后被 `Rect` 硬裁切，呈现为 `❯ …/Users/yonah/projects/agent/lx-tui/target/d`。

#### 4.4.2 根治方案与关键代码

1. **`src/ui/overlay/new_agent.rs` — `display_command` + `render_row` 宽度优先级反转**：
   - 新增辅助函数 `display_command(agent: &InstalledAgent, label: &str) -> Option<&str>`：
     - 当 `agent.kind == AgentKind::Lx` 时恒返回 `None`（内置 `lx` 只显示干净的 `lx`，不向用户泄露宿主二进制绝对路径与内部 `chat` 子命令）；
     - 其余外部 Agent（如 `opencode2`）仅当 `agent.command != label` 时返回 `Some(agent.command.as_str())`。
   - 重写 `render_row` 宽度分配（**左侧 `label` 永远拥有第一优先级**）：

```rust
fn display_command<'a>(agent: &'a crate::detect::InstalledAgent, label: &str) -> Option<&'a str> {
    if agent.kind == crate::detect::AgentKind::Lx {
        return None;
    }
    (agent.command != label).then_some(agent.command.as_str())
}

fn render_row(
    frame: &mut Frame<'_>,
    area: Rect,
    y: u16,
    agent: &crate::detect::InstalledAgent,
    selected: bool,
) {
    if area.width == 0 {
        return;
    }
    let highlight = if selected {
        style::overlay_selection()
    } else {
        Style::default()
    };
    if selected {
        frame
            .buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 1), highlight);
    }
    let width = usize::from(area.width);
    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let marker_w = marker.width();
    let content_budget = width.saturating_sub(marker_w);
    if content_budget == 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                text::truncate_to_width(&marker, width),
                style::strong().patch(highlight),
            ))),
            Rect::new(area.x, y, area.width, 1),
        );
        return;
    }

    let raw_label = text::agent_label(agent.kind);
    let label = text::ellipsize_width(raw_label, content_budget);
    let label_w = label.width();

    let mut spans = vec![
        Span::styled(marker, style::strong().patch(highlight)),
        Span::styled(label, style::strong().patch(highlight)),
    ];

    if let Some(raw_cmd) = display_command(agent, raw_label) {
        // 至少保留 1 列间隔 + 1 列命令内容才展示右侧命令；超宽按剩余空间截断，绝不挤压左侧 label。
        let remain = content_budget.saturating_sub(label_w);
        if remain >= 2 {
            let cmd_budget = remain - 1;
            let cmd = text::ellipsize_width(raw_cmd, cmd_budget);
            let cmd_w = cmd.width();
            let padding = remain.saturating_sub(cmd_w).max(1);
            spans.push(Span::styled(" ".repeat(padding), highlight));
            spans.push(Span::styled(cmd, style::muted().patch(highlight)));
        }
    }

    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(area.x, y, area.width, 1),
    );
}
```

2. **核查 `src/app/overlay/new_agent.rs` 的搜索打分**：
   - `command_match_target` 已经剥离了路径与引号，仅取 basename stem（如 `lx-tui`），因此搜索 `target`、`debug` 或 `Users` 不会误命中 `lx`，搜索 `lx` / `lxc` 精确命中首位 `lx`；无需额外破坏现有测试，仅在单测中补一条断言验证搜索 `debug` / `target` 不命中内置 `lx`。

---

## 5. 架构合规性与风险分析

### 5.1 依赖方向与编码规范守门

- `app/` 不依赖 `ui/`（`CardTarget`、`UserMessageSurface`、`MenuAction` 均在 `app/` 定义；`fork_from_message` 与 `replace_text_undoable` 均在 `app/` 纯函数完成）。
- `ui/` 只读 `&AppState`，渲染路径无状态修改、无 IO。
- 所有用户可见英文文案（如 `Copy`、`Edit in input`、`Fork from here`、新大折叠模板词）统一集中在 `src/ui/text.rs` / `src/ui/text/agent.rs`。
- 生产代码零 `unwrap()` / `expect()`。
- 所有新增单元测试全部放在外部 `tests.rs` 或 `tests/` 目录，绝不内联在生产文件中。

### 5.2 潜在风险与缓解策略

| 风险点 | 影响 | 缓解方案 |
| --- | --- | --- |
| 移除 `Ctrl+O` / `Alt+↑/↓` 影响存量测试 | `src/input/tests/process_keys.rs`、`src/app/update/chat/tests/{process_cards,compact,task_page}.rs`、`src/event/tests/lx_tool_summary.rs`、`src/ui/main_content/lx/history/tool/tests/cwd_cards.rs` 等会因符号删除或行为变化报错 | 逐一核查全部引用点，将旧的快捷键测试更新为「验证 `Ctrl+O` / `Alt+↓` 为无操作、Automation `Alt+↑` 保留、任务面板由末行 `↓`/点击打开、卡片折展由鼠标点击驱动」 |
| 用户消息首行增加 `[c]` 改变首行折行宽度 | 若 `snapshot` 与 `paint` 对首行宽度口径不一致，会导致行数错位、选区错行或滚底偏差 | 将 `user_first_line_width(width)` 抽为唯一纯函数，`snapshot`、`rows::wrap_user_projection`、`paint::draw_user_text` 与 `history_hit` 共享同一宽度常量与计算逻辑 |
| 左键单击用户消息与拖选/多击冲突 | 拖选释放或双击选词误弹 `Message Actions` 菜单 | 严格复用 `lx` 现有 `click_count == 1 && anchor == cursor` 判定；双击/三击及任意列拖动均不触发 `UserAction` |
| 软换行合并误拼接有意义的硬换行（如列表/代码/诗行） | 代码缩进或列表项被误粘成一行 | `SoftWrapJoin` 默认 `None`（硬换行），**仅**在 `wrap_md_line` / `wrap_user_projection` / `tool_summary` 真正发生列宽折行的续行设为 `Space` / `Direct`；代码块行永远为 `None`；跨块/跨消息首行永远为 `None` |
| `OSC 777;lx-rc` 多矩形列表高频刷写 stdout | 滚动历史时每帧产生大量 OSC 序列 | 在 `standalone_osc.rs` 保持 `last: Option<Vec<Rect>>` 去重缓存，仅矩形集合变化时发射；单条 OSC 序列设矩形数量上限（视口内可见用户消息至多十余条），并做解析健壮性测试 |

---

## 6. 验证策略

1. **Bug 复现先行**：
   - 为 `New agent` 内置 `lx` 长路径显示异常先补复现单测；
   - 为多行选区复制带入 `STEP_GUTTER` / `> ` / 树前缀与软换行断行先补复现单测。
2. **精确分模块单测 + 集成回归**：
   - `cargo test ui::overlay::new_agent` & `cargo test app::overlay::new_agent`
   - `cargo test ui::main_content::lx::history::tool_summary`
   - `cargo test ui::main_content::lx::selection` & `cargo test ui::main_content::lx::tests::selection_copy`
   - `cargo test ui::markdown_render`
   - `cargo test input::tests` & `cargo test app::update::chat` & `cargo test event::standalone_osc` & `cargo test terminal::tests`
3. **格式化与静态检查**：
   - `cargo fmt --check`（或 `cargo fmt`）
   - `cargo clippy --all-targets -- -D warnings`
4. **人工确认项**：
   - TUI 真实终端视觉观感（`[c]` 对齐、菜单定位、大折叠 Hint 呼吸与折行、跨屏拖选高亮与剪贴板粘贴结果、`New agent` 弹窗观感）由用户运行 `cargo run` 最终确认。

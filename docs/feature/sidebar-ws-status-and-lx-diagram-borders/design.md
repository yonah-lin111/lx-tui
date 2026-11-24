# 左侧栏 WS Agent 状态、Worktree 连接符固定色与 `lx` 字符图表边框优化设计

> 本设计已通过 `codegraph` / `codebase-memory-mcp` 代码核查、真实会话 `sess-18ead8f4dab974f8-0` 数据复盘以及 8 轮 Grill Me 边界确认。**仅文档定稿，待用户审核确认后方可实施代码变更。**

---

## 0. 背景与现状核查

### 0.1 代码库事实核查

| 需求域 | 当前代码实现 | 关键问题 / 缺口 |
|---|---|---|
| **WS Agent 状态标识** | `src/app/state/compact.rs:24-48` 已有 `AppState::agent_entries_for_workspace(idx)`，返回 `SidebarAgentEntry { state: AgentState, exited: bool, .. }`；`src/ui/left_panel/mod.rs:122-272` 的 `workspace_items` 目前只渲染 `❯ ` + 图标/箭头/树连接符 + 名字 + 去重序号 + `*`。 | 1. WS 行缺少 agent 运行状态视觉标识。<br>2. **`src/event/session.rs:183-198` 的 `poll_active_agents_at` 仅轮询当前激活工作区**（`active_pane_ids()`）及 `restoring_agent.is_some()` 的窗格，非激活工作区的 agent 状态切走后不再刷新。<br>3. `Workspace` 缺少进程内「后台完成后未查看（`agent_done_unread`）」瞬态标记。<br>4. `TooltipTarget` 尚无 WS 状态图标悬停目标。 |
| **Git Worktree `├─`/`└─` 颜色** | `src/ui/left_panel/mod.rs:161-178`（Active 列表）将 `Open { child: true }` 的 `prefix_style` 设为 `worktree_style`（青色）；`src/ui/left_panel/history.rs:179-198`（History 列表）将 `row.child` 的 `prefix_style` 设为 `item_style`（存在为青色、失效为红色）。 | 树形骨架连接符 `├─` / `└─` 随条目状态变红/变青，造成同一棵树内上半截红、下半截青的视觉断层（对应参考图 1）。 |
| **`lx` 字符图表去围栏 & 边框闭合** | `src/chat/prompt.rs:110-135` 已有纯文本流程图与布局草图规范（`PROMPT_VERSION = "lx-19"`）；`src/ui/markdown_render/diagram.rs:1-65` 仅做了无围栏单行框线豁免（`is_diagram_line` / `is_box_frame_line`），未处理模型误包 ```` ``` ```` 围栏，也未对框图每行做显示列宽对齐与右边框闭合。 | 真实会话 `sess-18ead8f4dab974f8-0`（`cbcn/deepseek-v4.1-flash`）复盘证实：<br>1. 模型在 Turn 5 思考链中明确意识到了禁止围栏规则，正文仍将全部 5 张布局草图包裹在裸 ```` ``` ```` 中，触发了代码块 `▂`/`▎ text [❐]`/`▎` 装饰。<br>2. Turn 5 Layout A 共 14 行，12 行为 58 列，但第 6 行（`[Search email ] ... [⟳] │`）与第 13 行（`1–20 of 348 ... [▶] │`）仅 57 列（少 1 个空格），导致右侧 `│` 向内缩进 1 格无法闭合（对应参考图 2）。 |

### 0.2 工具提取可行性评估（字符布局图 & `->` 逻辑链路）

| 候选能力 | 是否提取为 Agent 工具 | 核心工程依据 |
|---|---|---|
| **`->` 逻辑链路** | **不提取（强烈反对）** | 1. `->` 链路（单行 `A -> B -> C` 或 2 空格主干 `│`/`▼`/`├─>`/`└─>`）**不存在右边框列宽对齐/闭合问题**，模型天然能写对。<br>2. 常为 1–4 行穿插在解释正文中间；强制走工具调用会增加完整一轮 LLM 往返延迟与上下文重发成本，割裂正文流畅度，并膨胀当前已达 18 个的工具 schema。<br>3. 唯一痛点（误套 ```` ``` ```` 围栏）由渲染层自动拆壳即可零延迟根治。 |
| **字符布局图表** | **不提取（优先渲染层兜底）** | 1. 即使新增声明式布局工具（JSON 描述嵌套分栏/表格/按钮），仍引入额外一轮模型调用延迟、每轮对话常驻 schema token 开销；且若工具返回 ASCII 文本给模型转述，模型仍有概率重包 ```` ``` ```` 或二次改坏空格。<br>2. 在 `markdown_render` 渲染层实现「图表围栏自动拆壳 + `unicode_width` 精确边框闭合对齐 + 边框弱化灰描边」叠加提示词强化，**零额外延迟、零 schema 膨胀、跨所有模型生效，且能直接修复 `sess-18ead8f4dab974f8-0` 等存量历史会话的显示**。 |

### 0.3 文件行数红线与拆分评估

严格遵循 `docs/standards/code-writing-standards.md`（生产单文件 ≤ 1000 行，测试单文件建议 ≤ 1000 行、上限 ≤ 1500 行）：

| 文件 | 现状行数 | 变更后预估 | 拆分策略 |
|---|---:|---:|---|
| `src/ui/markdown_render.rs` | 986 | ~995 | **严防破 1000**：所有图表围栏识别、框图块收集、边框闭合对齐与描边分色全部放进 `src/ui/markdown_render/diagram.rs`（现状仅 65 行），主文件仅加 ~10 行调用钩子。 |
| `src/ui/markdown_render/diagram.rs` | 65 | ~420 | 承载图表围栏检测、两阶段边框闭合算法与边框着色逻辑；测试放独立文件 `src/ui/markdown_render/diagram/tests.rs`（或先迁为 `diagram/mod.rs` + `diagram/tests.rs`）。 |
| `src/ui/left_panel/mod.rs` | 902 | ~965 | 状态聚合纯逻辑放 `src/app/state/compact.rs`（现状 51 行），`left_panel/mod.rs` 仅新增状态渲染片段与 tooltip 锚点几何（约 +60 行，稳守 < 1000 行）。 |
| `src/ui/left_panel/tests/mod.rs` | 1189 | 1190 | **不继续往根测试文件堆代码**：新增独立场景测试文件 `src/ui/left_panel/tests/workspace_status.rs` 并在 `tests/mod.rs` 声明 `mod workspace_status;`。 |
| `src/ui/markdown_render/code_block/tests.rs` | 940 | ~948 | 仅同步更新 `box_drawing_frame_preserves_inline_markdown_delimiters_verbatim` 断言，新增图表围栏拆壳与闭合测试放 `diagram/tests.rs`。 |

---

## 1. Grill Me 确认的边界决策（D1–D8）

| 编号 | 决策主题 | 已确认结论 |
|---|---|---|
| **D1** | 图表/链路是否提取为工具 | **两者均不提取为工具**；采用「提示词强化 + 渲染层图表围栏自动拆壳 + 渲染层边框自动闭合对齐」。 |
| **D2** | 字符布局图围栏拆壳与边框着色 | 仅自动剥离无语言/纯文本图表围栏（`""`/`text`/`plaintext`/`txt`/`ascii`/`diagram`/`box`/`wireframe`/`layout`/`flowchart`/`flow`/`art`），绝不动 ```` ```rust ```` 等真实编程语言代码块；框图边框字符（`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼` 等）使用与 Markdown 表格一致的弱化灰 `style::md_read_rule()`（`#7d8590`），框内文字保持正文默认色 `style::text()` 且不做行内 Markdown 折叠。 |
| **D3** | 后台工作区状态轮询 | `poll_active_agents_at` 扩展到所有已激活 PTY 的工作区（`state.all_active_pty_pane_ids()`），保证非激活工作区状态实时刷新；不触发未访问工作区（`pty_active == false`）的懒启动 PTY。 |
| **D4** | 纯 Shell 工作区显示规则 | 无存活 agent 的工作区（纯 shell 或仅含已退出残留条目）**不显示状态标识**（右侧留白，标题可铺满整行）；未打开的灰色 git worktree 与 History 历史列表均不显示。 |
| **D5** | 四态优先级、符号与悬停 Tooltip | 有存活 agent 的工作区按优先级展示 4 态：**① `Blocked` 黄实心 `●` (`Agent blocked`) > ② `Working` 绿实心 `●` (`Agent working`) > ③ `DoneUnread` 绿 `✓` (`Agent done`) > ④ `Idle` 灰空心 `○` (`Agent idle`)**。非激活工作区有 agent 从 `Working` 转为 `Idle` 时置 `agent_done_unread = true`；用户切入该工作区或该工作区已无存活 agent 时自动清除。鼠标悬停状态图标 400ms 后弹出英文 Tooltip。 |
| **D6** | 状态标识排版位置 | 放在工作区条目**最右侧右对齐**，与标题/标记之间留至少 1 列空白；窄宽截断优先保留前缀、去重序号、`*` 初始标记与右侧状态图标，优先截断工作区名。 |
| **D7** | Git Worktree `├─`/`└─` 颜色 | **Active 列表与 History 历史列表两处统一**将 `├─` / `└─` 固定为弱化暗灰 `style::muted_on_border()`（悬停/拖拽仅叠加 `selection()` 背景，不改前景）；仅标题按状态变色（已打开/存在为青色、历史失效为红色、未打开为暗灰）。 |
| **D8** | 折叠 Git 父项状态聚合 | Git 仓库父项**展开态（`▾`）**各自独立显示自身状态；**折叠态（`▸`）**按同一 4 态优先级聚合「父项自身 + 所有被折叠隐藏的已打开子 worktree」的最高优先级状态（当前激活且仍可见的子项不重复并入父项）。 |

---

## 2. 架构与数据流全景

严格保持 `app/`（纯状态与更新）← `event/`（IO/轮询/路由）与 `ui/`（纯只读渲染）的单向边界：

```text
src/
  app/
    state/
      workspace.rs            Workspace 新增 `pub agent_done_unread: bool`（纯内存瞬态，不落库）
      compact.rs              新增 `WorkspaceAgentStatus` 枚举（Ord 排序）与状态查询/折叠聚合方法
      mod.rs / state.rs       重导出 `WorkspaceAgentStatus`，新增 `workspace_index_for_pane(PaneId)`
    tooltip.rs                `TooltipTarget` 新增 `WorkspaceAgentStatus(usize)`
    update/
      pane/runtime.rs         `update_pane_agent` 检测非激活工作区 `Working -> Idle` 置未读、无存活清空
      workspace.rs            `switch_workspace` / `close_workspace` / 激活路径清除目标工作区 `agent_done_unread`
      worktree.rs             打开/切回已有 worktree 激活时清除 `agent_done_unread`
      workspace_history/mod.rs 从历史切回已打开工作区激活时清除 `agent_done_unread`
  event/
    session.rs                `poll_active_agents_at` 扩展轮询至 `all_active_pty_pane_ids()`
  chat/
    prompt.rs                 `PROMPT_VERSION: "lx-19" -> "lx-20"`；强化禁止图表代码围栏与矩形闭合/安全 ASCII 标记指令
  ui/
    style.rs                  新增 `workspace_agent_status(WorkspaceAgentStatus)`；更新 `workspace_worktree()` 文档注释
    text/
      workspace.rs            新增 `WORKSPACE_AGENT_DONE_ICON = "✓"` 与 `workspace_agent_status_icon`
      tooltip.rs              `tooltip_hint` 增加 `TooltipTarget::WorkspaceAgentStatus` 英文文案
    tooltip.rs                `targets()` 接入 `left_panel::workspace_status_targets(view, state)`
    left_panel/
      mod.rs                  1) `├─`/`└─` 固定 `muted_on_border()`；2) 最右侧右对齐渲染状态标识；3) `workspace_status_targets` 锚点几何
      history.rs              `row.child` 的 `├─`/`└─` 固定 `muted_on_border()`（不随 `exists` 变青/变红）
      tests/
        workspace_status.rs   [新增] WS 四态渲染、折叠聚合、右对齐 CJK 截断、Tooltip 命中与文案单测
        git_worktrees.rs      同步验证 `├─`/`└─` 固定暗灰，仅标题为青色
        history.rs            同步验证存在/失效 worktree 的 `├─`/`└─` 均为暗灰，仅标题变青/变红
    markdown_render.rs        `PrevBlock::Diagram`；围栏拆壳钩子；裸框图整块收集交 `diagram` 渲染
    markdown_render/
      code_block.rs           `extract_code_block` 复用同一图表围栏跳过逻辑，保证 `[❐]` 序号 100% 同步
      incremental.rs          `safe_line_count` 延后固化候选图表围栏与未闭合裸框图块，保证流式增量等价
      diagram/
        mod.rs                [重构自 diagram.rs] 围栏检测、两阶段框图闭合对齐、ASCII `|` 修正、边框弱化灰分段着色
        tests.rs              [新增] 涵盖 `sess-18ead8f4dab974f8-0` 完整回归、嵌套子框、CJK、流式等价与真实代码防误伤
```

---

## 3. 模块一设计：左侧栏 WS Agent 状态标识、后台轮询与悬停 Tooltip

### 3.1 数据模型与优先级（`src/app/state/compact.rs` & `workspace.rs`）

1. **`Workspace` 字段扩展（`src/app/state/workspace.rs`）**：
   - 新增 `pub agent_done_unread: bool`，在 `Workspace::new` / `Workspace::single_terminal` / `AppState::demo` 等构造处统一初始化为 `false`。
   - 该标记属于运行期瞬态提醒（类似未读角标），重启 TUI 后没有「上次切走前正在跑」的上下文，因此**无需改动数据库 Schema**。

2. **状态枚举与纯查询方法（`src/app/state/compact.rs`）**：

```rust
/// 工作区条目右侧展示的聚合 Agent 状态（枚举序即展示优先级，越靠后优先级越高）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorkspaceAgentStatus {
    /// 至少有一个存活 Agent，且全部处于空闲/未知态。
    Idle,
    /// 非激活期间有 Agent 从 Working 完成进入 Idle，当前无阻塞/工作中 Agent，尚未切入查看。
    DoneUnread,
    /// 至少有一个存活 Agent 正在工作中。
    Working,
    /// 至少有一个存活 Agent 处于阻塞态（等待审批 / ask 回答）。
    Blocked,
}

impl AppState {
    /// 计算单个工作区自身的 Agent 聚合状态；无存活 Agent（纯 Shell 或仅残留已退出条目）返回 None。
    pub fn workspace_own_agent_status(&self, workspace_index: usize) -> Option<WorkspaceAgentStatus> {
        let workspace = self.workspaces.get(workspace_index)?;
        let mut has_live = false;
        let mut has_working = false;
        let mut has_blocked = false;
        for entry in self.agent_entries_for_workspace(workspace_index) {
            if entry.exited {
                continue;
            }
            has_live = true;
            match entry.state {
                AgentState::Blocked => has_blocked = true,
                AgentState::Working => has_working = true,
                AgentState::Idle | AgentState::Unknown => {}
            }
        }
        if !has_live {
            return None;
        }
        if has_blocked {
            Some(WorkspaceAgentStatus::Blocked)
        } else if has_working {
            Some(WorkspaceAgentStatus::Working)
        } else if workspace.agent_done_unread {
            Some(WorkspaceAgentStatus::DoneUnread)
        } else {
            Some(WorkspaceAgentStatus::Idle)
        }
    }

    /// 计算侧栏工作区行实际展示的状态：
    /// - 普通项 / 子项 / 展开态父项：仅取自身状态；
    /// - 折叠态 git 父项（`collapsed_parent_repo == Some(repo_root)`）：
    ///   按优先级聚合「父项自身 + 所有被折叠隐藏的已打开子 worktree」。
    pub fn workspace_row_agent_status(
        &self,
        workspace_index: usize,
        collapsed_parent_repo: Option<&Path>,
    ) -> Option<WorkspaceAgentStatus> {
        let mut status = self.workspace_own_agent_status(workspace_index);
        let Some(repo_root) = collapsed_parent_repo else {
            return status;
        };
        for (idx, ws) in self.workspaces.iter().enumerate() {
            // 跳过父项自身；跳过当前激活子项（workspace_rows 折叠时仍会单独展示当前激活子项，不重复聚合）。
            if idx == workspace_index || idx == self.active_workspace {
                continue;
            }
            let same_repo = ws
                .git
                .as_ref()
                .is_some_and(|git| git.is_linked && git.repo_root.as_path() == repo_root);
            if same_repo {
                status = status.max(self.workspace_own_agent_status(idx));
            }
        }
        status
    }

    /// 按工作区索引查询当前侧栏展示态（供 Tooltip 文案查询复用，与渲染口径一致）。
    pub fn workspace_display_agent_status(
        &self,
        workspace_index: usize,
    ) -> Option<WorkspaceAgentStatus> {
        let rows = self.workspace_rows();
        let row = rows
            .iter()
            .find(|row| row.open_index() == Some(workspace_index))?;
        let collapsed_repo = match &row.kind {
            WorkspaceRowKind::Open {
                parent: true,
                collapsed: true,
                ..
            } => row.repo_root(self),
            _ => None,
        };
        self.workspace_row_agent_status(workspace_index, collapsed_repo)
    }
}
```

### 3.2 状态流转钩子（`src/app/update/`）

1. **`update_pane_agent`（`src/app/update/pane/runtime.rs`）**：
   - 在修改 `pane.agent` 前记录：
     - `prev_state = pane.agent.as_ref().map(|snap| snap.state)`
     - `owner_ws = state.workspace_index_for_pane(id)`
   - 修改 `pane.agent` 后执行未读完成态维护：

```rust
if let Some(ws_index) = owner_ws {
    let next_state = state
        .pane_anywhere(id)
        .and_then(|pane| pane.agent.as_ref().map(|snap| snap.state));
    let has_live_agent = state
        .agent_entries_for_workspace(ws_index)
        .iter()
        .any(|entry| !entry.exited);
    if !has_live_agent || ws_index == state.active_workspace {
        if let Some(ws) = state.workspaces.get_mut(ws_index) {
            ws.agent_done_unread = false;
        }
    } else if prev_state == Some(AgentState::Working) && next_state == Some(AgentState::Idle) {
        if let Some(ws) = state.workspaces.get_mut(ws_index) {
            ws.agent_done_unread = true;
        }
    }
}
```

   - **边界保障**：
     - 如果后台工作区有 2 个 agent，A 先 `Working -> Idle` 会将 `agent_done_unread = true`，但此时 B 仍 `Working`，因此渲染层因 `Working > DoneUnread` 优先级仍显示绿 `●`；待 B 也 `Working -> Idle` 后，立刻自然呈现绿 `✓`！
     - 如果用户中途切回该工作区，所有激活入口清零 `agent_done_unread = false`。
     - 如果后台所有存活 agent 退出（`!has_live_agent`），自动清零 `agent_done_unread = false`，避免以后新开空闲 agent 误亮旧的 `✓`。

2. **切入工作区清除未读标记**：
   - 在 `src/app/update/workspace.rs` 提供 `pub(super) fn clear_workspace_done_unread(state: &mut AppState, index: usize)`，并在所有改变 `state.active_workspace` 的位置统一调用：
     - `switch_workspace(state, index)`
     - `close_workspace`（切换至剩余工作区时）
     - `create_workspace_at` / `open_worktree_checkout` / `workspace_history`（命中已打开工作区切过去时）

### 3.3 后台 PTY Agent 轮询扩展（`src/event/session.rs`）

修改 `poll_active_agents_at`（`src/event/session.rs:183-199`）：

```rust
let mut ids = state.active_pane_ids();
for id in state.all_active_pty_pane_ids() {
    if !ids.contains(&id) {
        ids.push(id);
    }
}
```

- **性能与懒启动安全**：
  - `all_active_pty_pane_ids()` 仅包含 `workspace.pty_active == true` 的工作区，启动恢复但未访问的后台工作区（`pty_active == false`）完全不会被触碰或拉起 PTY。
  - `poll_active_agents` 按 `AGENT_CHECK_DELAY`（300ms）节流执行，且每次只对 `sessions.get(&id)` 中真实存活的 PTY 做轻量前台进程名 + 尾行状态判定，开销极低。

### 3.4 渲染布局、截断策略与 Tooltip 集成

1. **样式与文案 Token**：
   - `src/ui/style.rs`：
     ```rust
     /// 侧栏工作区条目的聚合 Agent 状态标识色：
     /// Blocked 黄、Working 绿、DoneUnread 绿、Idle 次要灰。
     pub fn workspace_agent_status(status: crate::app::state::WorkspaceAgentStatus) -> Style {
         use crate::app::state::WorkspaceAgentStatus;
         match status {
             WorkspaceAgentStatus::Blocked => agent_status(AgentState::Blocked),
             WorkspaceAgentStatus::Working => agent_status(AgentState::Working),
             WorkspaceAgentStatus::DoneUnread => agent_ok(),
             WorkspaceAgentStatus::Idle => agent_status(AgentState::Idle),
         }
     }
     ```
   - `src/ui/text/workspace.rs`：
     ```rust
     /// 工作区后台 Agent 已完成待查看标记（绿色勾号）。
     pub const WORKSPACE_AGENT_DONE_ICON: &str = "✓";

     /// 工作区条目右侧 Agent 状态图标。
     pub const fn workspace_agent_status_icon(
         status: crate::app::state::WorkspaceAgentStatus,
     ) -> &'static str {
         use crate::app::state::WorkspaceAgentStatus;
         match status {
             WorkspaceAgentStatus::Blocked | WorkspaceAgentStatus::Working => AGENT_STATUS_DOT,
             WorkspaceAgentStatus::DoneUnread => WORKSPACE_AGENT_DONE_ICON,
             WorkspaceAgentStatus::Idle => AGENT_STATUS_RING,
         }
     }
     ```
   - `src/ui/text/tooltip.rs`（全部英文文案）：
     ```rust
     TooltipTarget::WorkspaceAgentStatus(workspace) => {
         match state.workspace_display_agent_status(workspace) {
             Some(WorkspaceAgentStatus::Blocked) => "Agent blocked",
             Some(WorkspaceAgentStatus::Working) => "Agent working",
             Some(WorkspaceAgentStatus::DoneUnread) => "Agent done",
             Some(WorkspaceAgentStatus::Idle) | None => "Agent idle",
         }
     }
     ```

2. **工作区行右对齐与 CJK 显示宽度计算（`src/ui/left_panel/mod.rs`）**：
   - 设可用行宽 `width`（已排除滚动条列）：
     - 前缀宽度 `prefix_w = prefix.width()`（使用 `UnicodeWidthStr::width` 而非 `.chars().count()`）。
     - 尾部固定保留：去重序号 `index_w = index_text.width()` + 初始标记 `initial_w = if workspace.is_initial { text::INITIAL_WORKSPACE_MARKER.width() } else { 0 }`。
     - 状态图标保留：若 `status.is_some()` 且 `width >= prefix_w + index_w + initial_w + 2`（至少留 1 格间距 + 1 格图标；极端超窄连 2 格都不够时隐藏状态图标避免越界）：
       - `status_reserve = 2`（1 列间距 + 1 列图标）
       - `name_width = width.saturating_sub(prefix_w + index_w + initial_w + status_reserve)`
       - `display_name = text::ellipsize_width(&label, name_width)`
       - `used = prefix_w + display_name.width() + index_w + initial_w`
       - `pad = width.saturating_sub(used + 1)`（恒 ≥ 1）
       - 追加 `Span::styled(" ".repeat(pad), Style::default().patch(highlight))` 与 `Span::styled(icon, highlight.patch(style::workspace_agent_status(ws_status)))`。
     - 若 `status.is_none()`：不预留，工作区名字可使用全部剩余宽度。

3. **Tooltip 锚点几何（`src/ui/left_panel/mod.rs` + `src/ui/tooltip.rs`）**：
   - 在 `src/ui/left_panel/mod.rs` 新增 `pub(crate) fn workspace_status_targets(view: &layout::ViewLayout, state: &AppState) -> Vec<(usize, Rect)>`：
     - 仅在 `WorkspaceMode::Active` 下生效，取 `content = workspace_list_content(view, state)?`。
     - 遍历当前视口可见行 `rows.iter().enumerate().skip(state.workspace_scroll).take(usize::from(content.height))`：
       - 对 `WorkspaceRowKind::Open { index, parent, collapsed, .. }`，以与 `workspace_items` **完全相同的宽度阈值和状态函数**判定该行是否渲染了状态图标。
       - 若渲染了图标，产出 `(*index, Rect::new(content.right().saturating_sub(1), content.y + vis_row as u16, 1, 1))`。
   - 在 `src/ui/tooltip.rs` 的 `targets()` 中追加：
     ```rust
     for (workspace, area) in left_panel::workspace_status_targets(view, state) {
         targets.push((TooltipTarget::WorkspaceAgentStatus(workspace), area));
     }
     ```
   - `src/event/mouse/hover.rs` 已统一调用 `ui::tooltip::target_at`，拖拽/Toast/紧凑模式下自动屏蔽，悬停 400ms 后自动弹出 Tooltip，离开立即清除；状态动态变更（如 `Working -> DoneUnread`）时文案自动同步，纯 Shell 后锚点消失自动隐藏。

---

## 4. 模块二设计：Git Worktree `├─`/`└─` 连接符固定色

### 4.1 修改点

1. **Active 工作区列表（`src/ui/left_panel/mod.rs:166-178`）**：
   ```rust
   let prefix_style = if *parent {
       if *git_worktrees_shown {
           highlight.patch(style::accent())
       } else {
           item_style
       }
   } else if *child {
       highlight.patch(style::muted_on_border())
   } else if flat_item && !active {
       highlight.patch(style::muted_on_border())
   } else {
       item_style
   };
   ```
   - `content_style` 保持 `if *child { worktree_style } else { item_style }`（已打开 worktree 标题仍为非加粗青色）。
   - `WorkspaceRowKind::UnopenedWorktree` 原本即为 `unopened_style = highlight.patch(style::muted_on_border())`，天然保持一致。

2. **History 历史工作区列表（`src/ui/left_panel/history.rs:191-198`）**：
   ```rust
   let flat_item = !row.parent && !row.child;
   let prefix_style = if row.child {
       highlight.patch(style::muted_on_border())
   } else if row.parent && entry.exists {
       highlight.patch(style::accent())
   } else if flat_item && entry.exists {
       highlight.patch(style::muted_on_border())
   } else {
       item_style
   };
   ```
   - `item_style` 保持不变：路径存在且 `row.child` 为青色 `workspace_worktree()`；路径不存在为红色 `style::error()`。
   - `├─` / `└─` 在存在、失效、悬停、拖拽任意状态下前景均保持暗灰（`Color::Reset + DIM`），悬停/拖拽仅叠加 `Indexed(240)` 背景色。

3. **样式注释同步（`src/ui/style.rs:43-47`）**：
   - 更新 `workspace_worktree()` 文档注释，明确只用于 worktree 分支/标题，不再含 `├─`/`└─` 连接符。

---

## 5. 模块三设计：`lx` 字符图表去围栏、边框自动闭合对齐、弱化灰描边与提示词强化

### 5.1 系统提示词强化（`src/chat/prompt.rs`）

1. **`PROMPT_VERSION` 递增**：`"lx-19"` → `"lx-20"`。
2. **强化 `### Logic chains and flow diagrams` 与 `### Layout sketches`（保持英文、极简，严格遵守 12 KiB / 首段 ≤ 2000 UTF-16 预算）**：
   - 在 `### Logic chains and flow diagrams` 中强化禁止围栏表述：
     `Output multi-line flows and sketches directly as bare plain text—NEVER wrap them in Markdown code fences (not even \`\`\` or \`\`\`text).`
   - 在 `### Layout sketches` 中增加明确闭合与安全字符约束：
     `Emit layout sketches directly as bare plain text (NEVER wrap in \`\`\` fences). Close every row cleanly with light box-drawing chars (\`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼\`) to the exact same column width; never mix ASCII \`|\` with \`│\`, and avoid ambiguous-width symbols (\`⟳\`, \`⌄\`, \`◉\`, \`☐\`) inside aligned boxes (use ASCII tokens like \`[+]\`, \`[v]\`, \`[x]\`, \`[ ]\`, \`[R]\`). Keep box interiors plain text (no backticks/\`*\`/\`_\`), width \`<= 78\` cols, brief bullets only for non-obvious behavior.`

### 5.2 图表围栏自动拆壳（三路扫描器单一事实来源）

为确保**渲染行**、**代码块复制序号 `[❐]`**、**流式增量渲染**三者永远 100% 一致，所有围栏判定集中在 `src/ui/markdown_render/diagram/mod.rs`：

1. **候选围栏语言白名单**：
   ```rust
   /// 判断围栏语言标记是否允许触发字符图表自动拆壳。
   /// 仅对无语言或纯文本/图表类标签生效，绝不误伤 `rust`、`ts`、`json` 等真实代码块。
   pub(super) fn is_diagram_fence_lang(lang: &str) -> bool {
       let trimmed = lang.trim();
       trimmed.is_empty()
           || matches!(
               trimmed.to_ascii_lowercase().as_str(),
               "text"
                   | "plaintext"
                   | "plain"
                   | "txt"
                   | "ascii"
                   | "diagram"
                   | "box"
                   | "wireframe"
                   | "layout"
                   | "flowchart"
                   | "flow"
                   | "art"
           )
   }
   ```

2. **图表正文判定 `is_diagram_block(body: &[&str]) -> bool`**：
   - 收集所有非空行 `non_empty`（至少需 2 行）。
   - 统计：
     - `box_lines`：满足框线特征的行数（以 `┌`/`╭`/`╔`/`└`/`╰`/`╚`/`├`/`╠`/`│`/`║` 开头，或纯 `─`/`═` 分隔线且行内含框线角符）。
     - `flow_connectors`：含纵向流向/分支连接符的行数（以 `│`/`▼`/`▲`/`├─>`/`└─>` 开头，或包含 `├─>` / `└─>`）。
     - `diagram_lines`：满足 `is_box_frame_line_relaxed(l)` 或 `is_diagram_line(l)` 或包含 `->` / `─>` 的行数。
   - 判定条件：
     - **框图块**：`box_lines >= 2 && box_lines * 2 >= non_empty.len()`（例如 `sess-18ead8f4dab974f8-0` 中 5 张布局图均为 100% 框线行）；
     - **流图块**：`flow_connectors >= 1 && diagram_lines >= 2 && diagram_lines * 2 >= non_empty.len()`。
   - **防误伤保证**：
     - 普通日志/报错/纯文本列表放进 ```` ``` ```` 或 ```` ```text ````：`box_lines == 0 && flow_connectors == 0` → 保持正常代码块（带 `[❐]` 复制按钮）。
     - 真实编程语言（如 ```` ```rust ```` 内含 `"┌─┐\n│x│\n└─┘"`）：`is_diagram_fence_lang("rust") == false` → 保持正常 Rust 代码块。

3. **统一扫描函数 `try_unwrap_fenced_diagram`**：
   ```rust
   pub(super) struct UnwrappedFence {
       pub(super) body_start: usize,
       pub(super) body_end: usize,
       pub(super) next_index: usize,
       pub(super) closed: bool,
   }

   /// 若 `source_lines[open_index]` 开启的是候选语言围栏，且其内容确认为字符图表，
   /// 返回正文切片范围与跳过闭合围栏后的下一行下标。
   pub(super) fn try_unwrap_fenced_diagram(
       source_lines: &[&str],
       open_index: usize,
       open_ticks: usize,
       lang: &str,
   ) -> Option<UnwrappedFence> {
       if !is_diagram_fence_lang(lang) {
           return None;
       }
       let body_start = open_index + 1;
       let mut close_index = None;
       for (offset, line) in source_lines[body_start..].iter().enumerate() {
           if super::fence_ticks(line).is_some_and(|ticks| ticks >= open_ticks) {
               close_index = Some(body_start + offset);
               break;
           }
       }
       let (body_end, next_index, closed) = match close_index {
           Some(end) => (end, end + 1, true),
           None => (source_lines.len(), source_lines.len(), false),
       };
       if is_diagram_block(&source_lines[body_start..body_end]) {
           Some(UnwrappedFence {
               body_start,
               body_end,
               next_index,
               closed,
           })
       } else {
           None
       }
   }
   ```

4. **三处调用点精确对齐**：
   - **`render_blocks_stateful`（`src/ui/markdown_render.rs`）**：
     - 命中 `fence_ticks(line)` 时先调用 `diagram::try_unwrap_fenced_diagram`：
       - 若命中：调用 `clear_list_context(state)`、`transition_block(state, PrevBlock::Diagram, code_chrome, &mut lines)`（`PrevBlock::Diagram` 与 `Table` 相同，与前后顶层块之间恒隔 1 行空行），调用 `diagram::render_unwrapped_diagram(&source_lines[body_start..body_end], &mut lines)`，**不递增 `state.next_code_block_index`**，`index = next_index; continue;`。
       - 未命中：走原有代码块逻辑不变。
     - 裸文本（无围栏）分支：当遇到 `diagram::is_box_frame_line_relaxed(body)` 且后续可构成连续框图块（≥ 2 行）时，批量收集连续框图行，统一交 `diagram::render_box_frame_block(&block_lines, line_indent, &mut lines)` 做边框闭合与弱化灰描边。
   - **`extract_code_block`（`src/ui/markdown_render/code_block.rs`）**：
     - 命中 `fence_ticks(line)` 时调用同一个 `diagram::try_unwrap_fenced_diagram`：若命中则跳过至 `next_index` 且**不递增 `current_block`**，确保后续真实代码块的 `[❐]` 按钮序号与复制文本严格一一对应。
   - **`safe_line_count`（`src/ui/markdown_render/incremental.rs`）**：
     - 候选语言围栏未闭合时：
       - 若围栏内尚未出现足够证据（`non_empty < 4`）或已出现任一框线/流图特征行 → `return index`（暂留活跃尾部，避免流式过程中先画成代码块、闭合后再闪烁跳成纯图表）；
       - 若 `non_empty >= 4` 且 0 行含框线/流图特征（例如长日志粘贴在裸 ```` ``` ```` 中）→ 确认非图表，立刻按正常围栏流式逐行固化，不拖慢长文本流式渲染！
     - 候选语言围栏已闭合时：调用 `try_unwrap_fenced_diagram`，命中则 `local_state.prev_block = Some(PrevBlock::Diagram); index = next_index; continue;`。
     - 裸文本连续框图块：类似 Markdown 表格（`incremental.rs:202-214`），若连续框图一直延伸到 `lines.len()`（尚未结束），`return index` 留在尾部；一旦下一行是非框图行，整块原子固化，保证与全量渲染逐行相等。

### 5.3 两阶段字符框图闭合对齐与弱化灰描边算法（`src/ui/markdown_render/diagram/mod.rs`）

针对 `sess-18ead8f4dab974f8-0` 参考图 2 暴露的全部根因，实现确定性、纯函数、零 panic 的修复管线：

```text
原始框图行切片
  │
  ▼
Step 1: 规范化行尾与缺失右边框
  ├─ 去行尾 `\r` 与尾随多余空格（剥离公共左缩进 `common_indent`）
  ├─ 框内容行（以 `│` / `║` 开头）末尾若误写 ASCII `|` → 归一为对应 `│` / `║`
  └─ 若整块具备闭合顶/底边（`┌...┐` / `└...┘`）而中间某内容行漏写右侧 `│` → 自动补齐闭合 `│`
  │
  ▼
Step 2: Pass 1 — 内嵌子框优先闭合（如 Layout A 内的用户表格子框）
  ├─ 识别被外层 `│ ... │` 包裹的连续内嵌子框区间（含内层 `┌...┐` → `│...│` → `└...┘`）
  ├─ 按 `unicode_width` 计算内嵌子框最大显示宽度 `inner_target`
  ├─ 短于 `inner_target` 的内层边线在右角前补 `─`，内层内容行在内层右 `│` 前补空格
  └─ 同步调整内层右边框到外层右 `│` 之间的右侧空格，保持外层结构完整
  │
  ▼
Step 3: Pass 2 — 外框列宽闭合对齐
  ├─ 计算全块每行真实显示宽度 `w = display_width(line)`，取最大值 `target = max(w)`
  ├─ 对每行 `diff = target - w > 0`：
  │   ├─ 水平框线行（顶 `┌...┐` / 底 `└...┘` / 分隔 `├...┤`，含带标题顶边 `┌Panel──┐`）：
  │   │   在最右侧闭合角符（`┐`/`┘`/`┤`/`╮`/`╯`/`╗`/`╝`/`╣`）之前插入 `diff` 个填充符（`─` 或 `═`）
  │   └─ 内容行（`│...│` / `║...║`）：
  │       在最右侧闭合竖线（`│`/`║`）之前插入 `diff` 个空格 `' '`
  └─ 结果保证：整块每一行显示宽度严格等于 `target`，外框与内嵌子框四边 100% 闭合
  │
  ▼
Step 4: 边框弱化灰 + 正文默认色分段着色（D2）
  ├─ 逐字符切分连续 span：
  │   ├─ 框线字符（`┌┐└┘├┤┬┴┼─│╭╮╰╯╔╗╚╝╠╣╦╩╬═`）→ `style::md_read_rule()`（`#7d8590`）
  │   └─ 框内普通文本字符（含 `` ` ``/`*`/`_`/`~~` 原样保留不折叠）→ `style::text()`
  └─ 输出 `MdLine::spans(line_indent, spans)`
```

**对 `sess-18ead8f4dab974f8-0` Turn 5 Layout A 的精确演算**：
- 输入（外包 ```` ``` ````）：第 1–5、7–12、14 行为 58 列，第 6 行（`[Search email ] ... [⟳] │`）与第 13 行（`1–20 of 348 ... [▶] │`）为 57 列。
- 经 `try_unwrap_fenced_diagram`：自动拆壳，不再显示 `▂` / `▎ text [❐]` / `▎`。
- 经 Step 3：计算 `target = 58`，第 6 行与第 13 行 `diff = 1`，自动在最右 `│` 前各补 1 个空格 → 全部 14 行严格 58 列，右侧外框严丝合缝闭合成完整矩形！
- 经 Step 4：全部外框/分隔线/内嵌表格框线渲染为 `#7d8590` 弱化灰，内部文案（`lx Admin`、`Users`、`[Export]`、`Ada / Admin` 等）保持清晰正文色。

**边界与保护规则**：
1. **单行不成框不误改**：孤立单行如 `┌─┐` 或非连续行不触发多行对齐，但单行闭合框线仍保持免行内 Markdown 折叠与边框着色。
2. **绝不截断正文**：宽度对齐只做**向右延展（补 `─` 或 `' '`）**，绝不裁剪任何字符内容。
3. **不破坏已有无围栏流图**：纯 `│` / `▼` / `├─>` / `└─>` 流程图（如 `code_block/tests.rs:331`）不进入框图闭合器，仅保持原缩进直出。
4. **选区复制兼容性**：`MdLine::text()` 拼接全部 span 文本（`code: None`），框图拆壳后整张闭合后的对齐框图可直接拖选复制，不会混入 `▎` 代码块栏。

---

## 6. 现有测试影响与新增测试矩阵

### 6.1 需要同步更新的既有测试
1. `src/ui/left_panel/tests/git_worktrees.rs` & `src/ui/left_panel/tests/history.rs`：
   - 此前断言 `├─`/`└─` 为 `Color::Cyan` 或 `Color::Red` 的用例，更新为断言连接符为 `Color::Reset + Modifier::DIM`（悬停叠加 `Indexed(240)` 底色不变前景），并保留对标题为青色/红色的断言。
2. `src/ui/markdown_render/code_block/tests.rs`：
   - `box_drawing_frame_preserves_inline_markdown_delimiters_verbatim`（`L859`）：更新断言——顶/底边自动闭合补齐至内容行宽（31 列），且内容行按「左 `│`（`md_read_rule`）+ 框内原始文本（`text`，反引号/星号/下划线/删除线原样未折叠）+ 右 `│`（`md_read_rule`）」3 个 span 输出。
3. `src/chat/prompt/tests.rs`：
   - 若有断言 `PROMPT_VERSION` 或检查系统提示词预算（12 KiB / 首段 ≤ 2000 UTF-16）与章节约束的测试，同步验证通过。

### 6.2 新增测试覆盖
1. **WS 状态模型与后台轮询**：
   - `src/app/state/compact/tests.rs`：4 态优先级（`Blocked > Working > DoneUnread > Idle`）、纯 Shell/已退出残留返回 `None`、折叠态父项仅聚合隐藏子 worktree（不重复聚合激活可见子项）、展开态各自独立。
   - `src/app/update/pane/runtime_tests.rs`：非激活工作区 `Working -> Idle` 置 `agent_done_unread = true`；激活工作区不置位；`Idle -> Idle` 不误置；全部 agent 退出自动清零；`switch_workspace` / `close_workspace` 切入后自动清零。
   - `src/event/tests/layout_persistence.rs`（或同目录单测）：验证 `poll_active_agents_at` 覆盖非激活但 `pty_active == true` 的工作区，且不触碰 `pty_active == false` 的懒启动工作区。
2. **左侧栏渲染与 Tooltip**：
   - `src/ui/left_panel/tests/workspace_status.rs` [新增]：
     - 4 种状态的符号与样式色（绿 `●`、黄 `●`、绿 `✓`、灰 `○`）及纯 Shell / 未打开 worktree 无标识；
     - 右对齐列位与窄宽/CJK 工作区名截断优先级（保障 `*`、去重序号、状态图标不被裁掉）；
     - 悬停行叠 `selection()` 底色时状态图标保留自身状态前景色；
     - 折叠父项聚合状态渲染与展开恢复；
     - `ui::tooltip::target_at` 命中状态图标列并返回正确英文文案（`Agent blocked` / `Agent working` / `Agent done` / `Agent idle`），离开图标列或纯 Shell 行不命中。
3. **图表围栏拆壳与边框闭合**：
   - `src/ui/markdown_render/diagram/tests.rs` [新增]：
     - `sess-18ead8f4dab974f8-0` Turn 5 Layout A/B/C 真实报文回归：裸 ```` ``` ```` 自动拆壳无 code chrome、14 行严格闭合为 58 列、边框 `md_read_rule()` 且正文 `text()`；
     - 含 ```` ```text ```` / ```` ```ascii ```` / ```` ```diagram ```` 拆壳 + 含 ```` ```rust ```` / ```` ``` ```` 普通日志防误伤；
     - 图表围栏之后紧跟真实 ```` ```rust ```` 代码块时，`extract_code_block(src, 0)` 精准提取 Rust 代码（序号零漂移）；
     - 缺失右侧 `│`、误写 ASCII `|`、内嵌子框短 2 列、含 CJK 宽字符行、超宽内容行拉长顶/底横线；
     - `IncrementalMarkdownState` 逐字符流式输入与全量 `render_wrapped_code_blocks` 逐行等价（含未闭合图表围栏与裸框图）。

---

## 7. 规范文档同步与验收标准

- 同步更新 `docs/standards/tui-design-requirements.md`（侧栏 WS 状态标识 + Tooltip、`├─`/`└─` 固定暗灰、以及 `lx` 字符图表拆壳与闭合边框渲染规则）。
- 精确验证命令：
  1. `cargo fmt --check`
  2. `cargo clippy --all-targets -- -D warnings`
  3. `cargo test`（先跑受影响模块精确单测，最终全量验证）
- 人工视觉验收（由用户运行 `cargo run`）：
  1. 侧栏 Workspaces 列表切换工作区观察后台运行中（绿 `●`）→ 阻塞（黄 `●`）→ 后台完成（绿 `✓` + 悬停 Tooltip）→ 切入恢复空闲（灰 `○`）；纯 Shell 留白；折叠 git 组聚合子 worktree 状态。
  2. Active 与 History 工作区列表中 git worktree 的 `├─` / `└─` 始终暗灰，仅右侧标题变青/变红/变灰。
  3. 打开历史会话 `sess-18ead8f4dab974f8-0`，确认 Turn 3 与 Turn 5 的布局草图均无代码块外框，且右侧外框与内嵌表格框完全闭合、边框呈弱化灰。

---

## 8. 补充需求变更设计（Phase 5–7）

用户在实机体验后追加了三项明确调整：

### 8.1 Phase 5：移除工作区条目运行状态标识（保留 Worktree 连接符固定色）
- **变更范围**：
  - 完整回滚 Phase 1 与 Phase 2 中与工作区（WS）条目运行状态相关的全部代码、测试与文档：
    - 移除 `Workspace.agent_done_unread`、`WorkspaceAgentStatus`、`workspace_own_agent_status`、`workspace_row_agent_status`、`workspace_display_agent_status`、`workspace_index_for_pane`（若无其他引用）；
    - 移除 `update_pane_agent` 未读完成态跟踪与切入清零钩子；
    - 恢复 `poll_active_agents_at` 仅轮询激活工作区与 `restoring_agent` 窗格；
    - 移除 `TooltipTarget::WorkspaceAgentStatus`、`style::workspace_agent_status`、`WORKSPACE_AGENT_DONE_ICON`、`workspace_agent_status_icon`、`workspace_status_targets` 及 `src/ui/left_panel/tests/workspace_status.rs`。
  - **明确保留**：Active（`src/ui/left_panel/mod.rs`）与 History（`src/ui/left_panel/history.rs`）两处的 git worktree `├─`/`└─` 连接符固定暗灰 `style::muted_on_border()`（仅标题变色）及其单测。

### 8.2 Phase 6：`ask` 工具字符布局图对齐 `lx` 消息列表规则
- **现状问题**：`src/ui/main_content/lx/ask.rs:640` 的 `draw_preview_line` 目前直接 `grid.put_clipped(..., style::text())`，未处理模型误包 ```` ``` ```` 围栏、框图右边框不齐、ASCII `|` 混用以及边框弱化灰着色；`src/chat/tools/schema.rs` 中 `ask` 的 `preview` 参数描述也未对齐 `lx` 系统提示词的框图闭合规范。
- **实现方案**：
  1. 在 `src/ui/markdown_render/diagram/mod.rs` 暴露共享入口 `pub fn render_preview_diagram(source: &str) -> Vec<MdLine>`：
     - 先将 `\t` 按 4 列展开（保证对齐按真实显示宽度计算）；
     - 若整段（或其中分段）被候选语言代码围栏（`""`/`text`/`ascii`/`diagram` 等）误包裹，复用 `try_unwrap_fenced_diagram` 自动拆壳；
     - 复用 `render_unwrapped_diagram` 与两阶段 `unicode_width` 闭合对齐算法，对框图行补齐内嵌子框与外框、归一末尾 ASCII `|`，框线字符着 `style::md_read_rule()`（`#7d8590`），框内正文保持 `style::text()`；纯非框图预览保持原样与缩进。
  2. `src/ui/main_content/lx/ask.rs`（当前 985 行，**严守 ≤ 1000 行**）：
     - `rows_model` 与 `draw_preview_line` 共用 `diagram::render_preview_diagram(content)`：行数严格等于返回 `MdLine` 数量，绘制时按 `line.indent` 偏移并逐 span `put_clipped` 写入网格。
  3. `src/chat/tools/schema.rs`：同步更新 `ask` 工具说明与 `preview` schema 英文描述（要求无围栏纯文本、轻量制表符严格闭合、禁混用 ASCII `|`、框内禁用宽窄不确定的符号而优先 ASCII 令牌、`<= 78` 列）。

### 8.3 Phase 7：修复 `sess-18eadd7380ad75a8-0` 的 `malformed tool arguments` 整轮崩溃（加固版方案 A）
- **根因复盘**（`~/.lx-t-dev/db/worktrees/sidebar-ws-status-and-lx-diagram-borders-2c87d372/lx.db` + `lx-tui.log.2026-11-24`）：
  - `req-146d2761`（`openai-compatible` / `cbcn/deepseek-v4.1-flash`）流式输出 183 个 delta 后，在 755 字节末帧（`finish_reason="tool_calls"`）触发 `validate_arguments` 失败，整轮直接 `◆ Failed └─ tool arguments invalid: malformed tool arguments`。
  - 结合 OpenCode（`repairToolCallJson` + 合成错误回传）、Codex（`FunctionCallError::RespondToModel`）与 Claude Code（解析失败重试引导）的业界实践与已知生产坑，实施两层根治：
  1. **传输层无损归一（`src/chat/transport/tools/mod.rs` + 四协议解码器）**：
     - `ToolCallBuffer::push_delta`：识别兼容网关在末帧重复回传完全相同的合法 JSON 对象（忽略重发）或回传完整累计前缀 JSON 对象（覆盖替代），避免拼成 `{...}{...}`。
     - 统一 `pub(crate) fn normalize_tool_arguments(raw: &str) -> Result<String, String>`：去除首尾空白/BOM、剥离 ```` ```json ```` / ```` ``` ```` 围栏、解包双重序列化 JSON 对象（`"{...}"` → `{...}`）、去重串联的完全相同 JSON 对象（`{...}{...}` → `{...}`）；必须为 JSON 对象。
     - 四协议解码器（`openai` / `anthropic` / `responses` / `google`）在协议正常闭合调用（`finish_reason="tool_calls"` / `content_block_stop` / `arguments.done` / `functionCall`）时：
       - `Ok(normalized)` → 发 `ToolInputEnded { call_id, arguments_json: normalized }`；
       - `Err(parse_err)` → 记录 `tracing::warn!`（含 `call_id`、`args_bytes`、`parse_error`，不泄露敏感内容），**不再从 `decode_frame` 返回致命流错误**，而是继续发出 `ToolInputEnded { call_id, arguments_json }` 交由 `agent_loop` 结算为工具级失败！
       - `openai` 遇到 `finish_reason="length"` 且存在未闭合调用时，以明确截断标记结束而非协议崩溃，使模型获知超长截断并可拆分重试；真正 EOF 断流（未收到任何协议闭合事件）仍按 `tool input truncated` 终止本轮。
  2. **Agent Loop 工具级错误自纠 + 四大防坑（`src/chat/agent_loop/mod.rs` + `src/app/state/lx/chat/stream.rs`）**：
     - 内部 `StepCall { call: ReadyToolCall, malformed_error: Option<String> }`：
       - **规避 Codex 历史毒化坑（#56850/#20688）**：畸形参数调用的 `ReadyToolCall.arguments_json` 统一规范化为安全空对象 `"{}"`，落库与 `ModelItem::AssistantToolCall.input` 永不存畸形原串，跨轮回放与 `/resume` 兼容全协议。
       - **规避 OpenCode 控制符回显坑（#37297）**：回传模型的 `ToolFailure(InvalidArguments)` 仅包含简洁 `serde_json` 报错（如 `Malformed JSON in tool arguments for <name>: <parse_err>. Resend a valid JSON object matching the tool schema.`），**绝不回显原始畸形文本**。
       - **规避 OpenCode 悬空工具坑（#36421）**：畸形调用走完整 `BeginTool -> FinishTool(Executed(ToolFailure))` 结算（**绝不进入 `ToolExecutor` / 沙箱 / 文件 IO**），同一步其他合法调用正常执行；`stream.rs::settle_tool_result` 允许对早期 `end_tool_input` 标为 `Failed` 且 `result_json.is_none()` 的卡片补齐落库 `result_json` 与详细 `error`。
       - **规避死循环坑（#18108）**：连续 `MAX_CONSECUTIVE_MALFORMED_TOOL_STEPS = 3` 步全部为畸形参数时，结算后以 `TurnSummary::failed(TOOL_ARGUMENTS_INVALID_CODE, usage)` 熔断终止本轮。


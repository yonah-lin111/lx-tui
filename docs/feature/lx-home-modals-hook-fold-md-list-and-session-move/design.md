# `lx` 首页资源弹窗、Hook 大折叠挂载、类飞书列表编辑与 `/move` 会话迁移设计文档

> 状态：**已实施完成并合并至 `dev`（含审查报告 [review.md](review.md) 与全部 P1/P2 修复）**
> 关联任务清单：[task.md](task.md) · 审查报告：[review.md](review.md)
> 目标目录：`docs/feature/lx-home-modals-hook-fold-md-list-and-session-move/`
> 取证基线：当前 `dev` 分支源码（`codegraph` + `codebase-memory-mcp` + 3 路 `explore` subagent 并行直读核验）

---

## 1. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属需求 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | 需求 4（`/move`） | **迁移核心语义与命令名** | **选 A**（命令 `/move`，别名 `/mv`）：`agent_session.workspace_id` 迁至目标工作区归属键（git 仓库/worktree 统一取 `repo_root`，非 git 取目标目录），**同时**切换会话 `cwd` 与 `@` 面板根目录；同 git 仓库不同 worktree 间迁移保持 `workspace_id = repo_root` 仅切 `cwd`；迁移后追加底部 `◆` 系统提示卡并向下一轮注入 `<system-update>` 告知 Agent 迁移来源与目标 | 流式/运行中与 0 消息草稿态拦截提示；所有模型注入文本与 UI 文案全英文；不改数据库 `SCHEMA_VERSION`（复用已有 `agent_session` / `agent_cwd_switch` 表） |
| Q2 | 需求 4（`/move`） | **外层左侧工作区联动方式** | **选 A**：迁移前若目标工作区未信任，先在 `lx` 内弹出 `Overlay::TrustWorkspace` 信任弹窗，确认信任并落库后再继续迁移；迁移成功后独立 `lx` 经 `OSC 777;lx-open-workspace;<path>` 通知外层 `lx-tui` 在左侧 Workspaces 后台打开该工作区 item（若为 linked worktree 且主仓库未开按现有规则补开主仓库），**不切换当前激活工作区与当前 `lx` 窗格焦点** | 外层收到 OSC 时因 `lx` 已落库信任直接信任打开；在外部终端独立运行 `lx` 时优雅忽略 OSC、不影响迁移本身 |
| Q3 | 需求 4（`/move`） | **二级面板 Tab 2 候选与 git 规则** | **选 B 修正版**：双 Tab 二级面板（`Switched` \| `Workspaces`，交互对齐 `@` 面板 `←`/`→` 与鼠标切 Tab）；Tab 2 **只显示 git 主工作区**（绝不展开主仓库下所有磁盘 worktree），按 **Active（左侧已打开）** 与 **History（历史工作区列表）** 分层展示，参考 `/resume` 过滤与按 `repo_key` 去重避免重复，**过滤所有 Remote 工作区** | `Switched` Tab 展示当前 Agent 切换过的工作区（`/cd` 与 `change_directory` 历史，同样按规范路径去重）；支持输入关键字实时模糊过滤 |
| Q4 | 需求 2（Hook 折叠） | **工具 Hook 挂载形态与大折叠异常策略** | **形态 3（标题行徽标式）+ 异常态选 A**：工具 Hook（带 `tool_call_id`）正常态在工具标题行末尾挂弱化徽标 `· N hooks`（**0 额外行高**），点击徽标独立展开工具底部的 hook 子树；异常态（`Blocked`/`Failed`/`Stopped`）不进大折叠并默认露出 1 行告警摘要；正常 `Completed` 的工具 Hook 与非工具内联 Hook 全部纳入大折叠并在摘要行追加 `· N hooks` | 遵守「各可折叠块独立展开」「`├─` 续行留 `│`、`└─` 续行留白」「`■` 仅用于工具、`◆` 用于系统/独立 Hook」规范 |
| Q5 | 需求 3（列表编辑） | **类飞书列表缩进/删除与 `/` `@` 回归修复** | **选 A**：统一 `lx` 输入框与右侧 `Prompt`/`Docs`：① `Backspace` 在列表正文起点，有缩进退一级（`-2` 空格）、顶层直接删掉列表标记（不再替换为等宽空格）；② `Tab`/`Shift+Tab` 在列表行（无面板拦截时）增/减 2 空格缩进；③ 有序列表在缩进/反缩进/删项时自动重编号当前项及相邻同级后续项（单步可撤销）；④ 修复移除列表后该行无法触发 `/` 命令的 Bug，并同步排查 `lx` 与 `@` 触发 | 仅在连续列表块内重编号；围栏代码块内不触发列表语义；保持 Prompt 的模板块 `Shift+Tab` 状态循环优先级高于反缩进 |
| Q6 | 需求 1（首页弹窗） | **首页资源弹窗形态、定位与来源标注** | **选 B 修正版**：首页 `AGENTS.md`、`mcp`、`skills` 三项各自打开**独立居中全局模态弹窗**（`mcp` 也使用居中模态弹窗且与 `/mcp` 面板共享对齐单行布局：名称 + 工具数 + 绿/红连接状态、隐藏地址/指令），`AGENTS.md`/`Skills` 使用 `└─ <path>` 双行展示（含空全局 `~/.lx-t[-dev]/AGENTS.md` 展示与热重载监听）；交互移除弹窗 `Ctrl + 点击`，改为 `AGENTS.md`/`Skills` 用 `Shift+Enter` 定位、`Ctrl+C` 复制路径，`MCP` 用 `Enter`/`Space` 开关、`Ctrl+C` 复制路径（无 `Shift+Enter`）；多窗格时标题注明 `[Tn Pm]` | 遵循模态弹窗清底（`ui/widgets/clear.rs`）、无面板背景色与 `show_toast_at` 规则（弹窗未关闭时 Toast 走全局 `anchor: None`） |

---

## 2. 模块影响面与 1000 行红线预算

经 `wc -l` 实测，多个涉及文件已接近 1000 行上限，因此本次设计严格采用**子模块拆出**策略，确保所有生产文件 ≤ 1000 行：

| 文件路径 | 当前行数 | 预计变动 | 职责与红线管控 |
|---|---:|---:|---|
| `src/ui/main_content/lx/brand.rs` | 751 | +65 | 抽出 `place_inventory` 计算 `AGENTS.md`/`mcp`/`skills` 三段命中矩形并供 `draw_inventory` 复用（~816 行） |
| `src/ui/main_content/lx.rs` | 939 | +12 | 导出 `inventory_hit` 委托给 `brand::place_inventory`（~951 行） |
| `src/app/overlay/mod.rs` | 800 | +25 | `Overlay` 与 `OverlayKind` 新增 `LxInventory(LxInventoryOverlay)` 及构造辅助（~825 行） |
| `src/app/overlay/lx_inventory.rs` *(新增)* | 0 | +180 | 定义 `LxInventoryKind`、`LxInventoryItem`、`LxInventoryOverlay`、窗格标签 `[Tn Pm]` 计算与导航状态 |
| `src/ui/overlay/lx_inventory.rs` *(新增)* | 0 | +240 | 居中模态弹窗渲染（标题含可选 `[Tn Pm]`、列表行、滚动条、底部快捷键提示）与行命中计算 |
| `src/ui/overlay.rs` | 180 | +12 | 分派 `Overlay::LxInventory` 到 `ui/overlay/lx_inventory.rs`（~192 行） |
| `src/event/overlay/inventory.rs` *(新增)* | 0 | +140 | 处理 `Overlay::LxInventory` 的键鼠事件（`↑`/`↓`/`Esc`/`Ctrl+左键` 含 macOS `Ctrl+右键`、`o` 定位文件） |
| `src/event/overlay/mod.rs` | 941 | +18 | 仅增加 `Overlay::LxInventory` 分派入口与公共 `is_ctrl_click` 调用（~959 行） |
| `src/event/mouse/press/lx.rs` | 739 | +35 | 首页点击 `inventory_hit` 打开对应弹窗；抽取公共 `is_ctrl_primary_click` 供历史卡片与弹窗共用（~774 行） |
| `src/app/state.rs` & `src/event/inventory.rs` | - | +60 | `AppState` 缓存 `agents_md_sources: BTreeMap<Option<PathBuf>, Vec<AgentsMdEntry>>`；`McpCatalogEntry` 补充 `scope` 与 `config_path: PathBuf` |
| `src/app/state/lx/chat/queries.rs` | 425 | +55 | 大折叠 `scan_summary_group_in` 允许含正常 Hook 的工具与非工具正常 Hook 入组，仅异常态 Hook 阻断/外露（~480 行） |
| `src/ui/main_content/lx/history/tool_summary.rs` | 936 | +40 | `SummaryStats` 新增 `hook_count`、`collect_stats` 计入工具挂载与独立正常 Hook、摘要行追加 `· N hooks`（~976 行） |
| `src/ui/main_content/lx/history/tool/hooks.rs` *(新增)* | 0 | +220 | 形态 3 核心：工具标题行 `· N hooks` 徽标段、异常态 1 行外露、点击徽标展开的 hook 子树渲染与命中区域 |
| `src/ui/main_content/lx/history/tool.rs` | 936 | +25 | 在 `rows_with_group` / `draw_animated` 接入 `tool/hooks.rs`（~961 行） |
| `src/ui/main_content/lx/history/snapshot/steps.rs` | 568 | +45 | 过滤已挂载到同消息工具的 `tool_call_id` Hook，避免再作为独立卡片重复渲染；同步处理大折叠内的 hook 计数与展开（~613 行） |
| `src/app/prompt/list.rs` | 297 | +220 | 统一类飞书列表核心算法（纯函数：`feishu_list_backspace`、`feishu_list_indent`、`feishu_list_outdent` + 连续有序列表自动重编号），供 `Prompt` 与 `Lx` 共用（~517 行） |
| `src/app/prompt/navigation.rs` | 246 | +25 | `Prompt::indent` / `outdent` 接入类飞书列表缩进与重编号（~271 行） |
| `src/app/state/lx/edit.rs` | 563 | +65 | `Lx::backspace` 接入 `feishu_list_backspace`，新增 `Lx::indent_list` / `outdent_list`（~628 行） |
| `src/app/update/pane.rs` | 991 | +8 | `LxInput::Tab`/`PrevStep` 与 `SlashPanel::Move` 分派抽到子模块，严格控制在 ≤ 999 行 |
| `src/app/update/pane/list_edit.rs` *(新增)* | 0 | +70 | `Lx` 输入框 `Tab`/`Shift+Tab` 在列表行（无面板拦截时）的缩进/反缩进路由 |
| `src/app/markdown/slash.rs` & `src/app/state/lx/slash/parse.rs` | - | +25 | 修复移除列表后 `/` 命令与 `@` 触发异常（支持前导空格/Tab、列表删除后立即刷新面板、修复 `Lx` 前导空白阻断 `/`） |
| `src/app/state/lx/slash/move_ws.rs` *(新增)* | 0 | +240 | `MoveTab`（`Switched` \| `Workspaces`）、`MoveCandidate`、`MovePanel` 状态、分组分层与模糊过滤 |
| `src/app/state/lx/slash.rs` | 941 | +20 | 注册 `SlashCommand::Move`（别名 `mv`）与 `SlashPanel::Move(Box<MovePanel>)`（~961 行） |
| `src/app/update/chat/slash_move.rs` *(新增)* | 0 | +505 | `/move` 面板打开、候选加载、信任检查挂起（`PendingSessionMove`）、执行 `PrepareMoveSessionWorkspace` / `CommitMoveSessionWorkspace`、结果回写与 `◆` 提示卡 |
| `src/ui/main_content/lx/slash_move.rs` *(新增)* | 0 | +180 | `/move` 双 Tab 二级面板渲染（复用 `command_panel` 的 Tab 栏与双行候选样式，展示 `Active` / `History` 分组头） |
| `src/db/session_move.rs` *(新增)* | 0 | +140 | `Database::move_session_workspace` 原子事务（更新 `agent_session.workspace_id`、`agent_session.cwd`、写入 `agent_cwd_switch` 迁移记录与 `<system-update>`） |
| `src/event/standalone_osc.rs` & `src/terminal/mod.rs` | 245 / 736 | +45 / +35 | 新增 `OSC 777;lx-open-workspace;<path>` 发送与解析，外层 `lx-tui` 后台打开对应工作区 item |

---

## 3. 详细技术设计

### 3.1 需求一：`lx` 首页资源模态弹窗与公共资源管理器定位

#### 3.1.1 现状与缺口
1. **命中测试缺失**：`src/ui/main_content/lx/brand.rs:188` 的 `draw_inventory` 仅绘制 `1 AGENTS.md · 4 mcp · 3 skills`，未暴露三段各自的可点击 `Rect`。
2. **路径数据源缺口**：
   - `AGENTS.md`：`src/event/inventory.rs:799` 调用 `load_instructions(...)` 返回的 `LoadedInstructions` 本身包含 `global_source: Option<PathBuf>` 与 `project_sources: Vec<PathBuf>`，但当前被丢弃、仅在 `AppState.agents_md_inventory` 存了 `usize`。
   - `mcp`：`McpCatalogEntry`（`src/app/state/lx/mcp.rs:28`）只存了 `name / summary / config_enabled / runtime`，未保存 `scope: McpScope` 与配置文件路径（`user_mcp_path()` / `project_mcp_path(project_root)`）。
   - `skills`：`LxMention::skills()` 已持有完整的 `Vec<SkillEntry>`，每条已含规范 `path: PathBuf`（`SKILL.md`）、`scope`、`source`、`enabled`、`shadowed_by`。
3. **文件管理器定位与 `Ctrl + 左键`**：
   - 底层 OS 定位已统一收敛在 `src/platform/reveal.rs::reveal_in_file_manager(&Path)` 与 `Effect::RevealInFileManager { path }`，无需重复造轮子。
   - 但 `Ctrl + 左键`（含 macOS 终端把 `Ctrl + 左键` 映射为 `MouseButton::Right + CONTROL` 的兼容）目前散落在 `src/event/mouse/press/lx.rs:491,529`，需抽成公共判定函数供历史卡片与模态弹窗复用。

#### 3.1.2 核心数据结构与关键代码

```rust
// src/app/overlay/lx_inventory.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LxInventoryKind {
    AgentsMd,
    Mcp,
    Skills,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LxInventoryItem {
    /// 主标题（文件名 / MCP server 名 / Skill 名）。
    pub name: String,
    /// 来源/作用域标签（"global" / "project" / "user" / "builtin" 等）。
    pub scope: String,
    /// 状态摘要（如 "ready" / "disabled" / "error: ..." / "shadowed"）。
    pub status: Option<String>,
    /// 状态是否异常（用于着色）。
    pub is_error: bool,
    /// 副行路径或描述（展示给用户）。
    pub detail: String,
    /// `Ctrl + 左键` / `o` 定位到资源管理器的目标文件路径（存在时可定位）。
    pub reveal_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct LxInventoryOverlay {
    pub kind: LxInventoryKind,
    /// 打开该弹窗的源窗格（用于关闭后 Toast 归属；未关闭时走全局 Toast）。
    pub source_pane: PaneId,
    /// 多窗格时显示 `[T1 P2]`，单窗格/独立 lx 窗口为 `None`。
    pub pane_badge: Option<String>,
    pub items: Vec<LxInventoryItem>,
    pub selected: usize,
    pub scroll: usize,
}
```

**多窗格 `[Tn Pm]` 来源标注复用逻辑**：
参考 `src/app/state/sidebar_agents.rs` 中 `[Tn Pm]` 的计算方式（1-based Tab 位置 + 1-based BSP 窗格树序）：
- 遍历当前激活 `Workspace` 的所有 `tabs` 统计总窗格数；
- 仅当当前工作区存在 **> 1 个窗格**（或非独立 `lx` 单窗格模式且存在多标签/多窗格）时，计算 `pane_badge = Some(format!("[T{} P{}]", tab_index + 1, pane_index + 1))`；
- 弹窗标题栏渲染为：`AGENTS.md [T1 P2]` / `MCP Servers [T1 P2]` / `Skills [T1 P2]`（单窗格时省略 `[T1 P2]`）。

**首页三段命中矩形同源计算**（`src/ui/main_content/lx/brand.rs`）：
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InventoryHit {
    pub kind: LxInventoryKind,
    pub rect: Rect,
}

/// 同源计算 `AGENTS.md · mcp · skills` 渲染段与命中矩形，确保绘制与点击完全一致。
pub(super) fn layout_inventory(
    rect: Rect,
    counts: StartupCounts,
) -> (Vec<(String, Style, Option<LxInventoryKind>)>, Vec<InventoryHit>) {
    // 1. 构造 agents_md / sep / mcp / sep / skills，保留每段所属的 Option<LxInventoryKind>；
    // 2. 宽度不足时先丢弃 agents_md + sep（保持现有降级策略）；
    // 3. 居中排版并记录每个 kind 的连续起止 x 区间作为 InventoryHit { kind, rect }。
}
```

**公共 `Ctrl + 左键` 判定抽取**（`src/event/mouse/press/mod.rs` 或 `src/event/mouse/mod.rs`）：
```rust
/// 判断鼠标按下事件是否为「Ctrl + 主键点击」（兼容 macOS 终端将 Ctrl+左键映射为 Ctrl+右键）。
pub(crate) fn is_ctrl_primary_click(mouse: &MouseEvent) -> bool {
    mouse.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(
            mouse.kind,
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
        )
}
```
在 `event/mouse/press.rs` 处理 `state.overlay.is_some()` 分支时，传入点击坐标即可（已移除弹窗内 `Ctrl + 点击` 交互）：
- 普通左键点击列表行：选中高亮该行；
- 键盘：`↑`/`↓`/`j`/`k` 移动选中、`PageUp`/`PageDown` 翻页、`Esc` 关闭弹窗；
- `AGENTS.md` / `Skills` 弹窗：`Shift+Enter` 在文件管理器定位当前选中项，`Ctrl+C` 复制路径；底部提示 `[↑↓ select] [⇧↵ open] [^c copy] [esc close]`；
- `MCP` 弹窗（与 `/mcp` 共享对齐单行布局，仅展示名称 / 工具数 / 绿红状态）：`Enter`/`Space` 原地切换当前窗格禁用态，`Ctrl+C` 复制配置路径（无 `Shift+Enter`）；底部提示 `[↑↓ select] [↵/space toggle] [^c copy] [esc close]`；
- 全局 `~/.lx-t[-dev]/AGENTS.md`：即使为空文件也在 `AGENTS.md` 弹窗展示（标注 `empty`），同时通过 `DiskConfigWatcher` 监听其变更并热刷新弹窗与数据源（模型提示词注入仍仅限非空文件）。

---

### 3.2 需求二：消息内 Hook 进入大折叠与工具 Hook 标题行徽标方案（形态 3）

#### 3.2.1 现状问题与核心设计目标
1. **现状痛点**：
   - `ChatMessageView::display_step_indices` 将 `PreToolUse`/`PermissionRequest` 排在工具前、`PostToolUse` 排在工具后，每条 Hook 独立渲染一张 3+ 行的 `◆` 卡片，极大拉长消息高度；
   - `LxChat::scan_summary_group_in`（`src/app/state/lx/chat/queries.rs:116,138,169`）显式排除了 `message.has_visible_tool_hooks(&call.call_id)` 的工具，且遇到任何 `visible == true` 的 `AssistantStepView::Hook` 即 `break` 打断大折叠。
2. **形态 3 + 异常态选 A 规则**：
   - **异常态判定**：定义 `HookEventView::is_anomalous(&self) -> bool`：
     ```rust
     pub fn is_anomalous(&self) -> bool {
         !matches!(self.status, HookRunStatus::Completed)
     }
     ```
     （即 `Blocked` / `Failed` / `Stopped` 为异常态，`Completed` 为正常态。）
   - **工具挂载（`tool_call_id: Some(id)` 且对应工具在当前消息中）**：
     - 不再在时间线中作为独立 `◆` 卡片渲染；
     - 在对应工具卡片的标题行末尾追加弱化徽标：
       - 全部正常：` · 1 hook` / ` · N hooks`（`style::muted()`）；
       - 含异常：` · 1 hook blocked` / ` · N hooks (1 failed)`（`style::agent_warn()` 或 `style::agent_fail()`）；
     - **0 额外行高**：全部正常且未点击展开时，工具主体不增加任何行；
     - **异常默认外露**：存在异常 hook 且未手动折叠时，在工具主体末尾默认露出 1 行紧凑异常提示（`└─ hook blocked · PreToolUse · <summary>`）；
     - **点击徽标独立展开**：点击标题行的 `· N hooks` 区域（或异常外露行），独立切换该工具的 hook 展开态（键存于 `lx.hooks.expanded`，如 `tool_hooks:<call_id>`），展开后在工具主体末尾绘制独立子树：
       ```text
       ■ Read src/main.rs · 2 hooks
         ├─ 120 lines
         └─ hooks · 2 calls (20ms)
            • PreToolUse · 12ms (project, command): checked path ok
            • PostToolUse · 8ms (project, command): lint passed
       ```
       若工具主体原本最后一条是 `└─`，追加 hook 子树时自动切换为 `├─`（`├─` 续行留 `│`，`└─` 续行留白，完全符合 `tui-design-requirements.md` 工具树规范）。
   - **大折叠（`scan_summary_group_in` & `tool_summary.rs`）**：
     - 新增 `ChatMessageView::has_anomalous_tool_hooks(&self, call_id: &str) -> bool` 与 `tool_hooks_for(&self, call_id: &str) -> Vec<&HookEventView>`；
     - `scan_summary_group_in` 的工具准入条件从 `!message.has_visible_tool_hooks(&call.call_id)` 放宽为 **`!message.has_anomalous_tool_hooks(&call.call_id)`**：
       - 带正常工具 Hook 的可折叠工具 → **进入大折叠**；
       - 带异常工具 Hook 的工具 → **不进大折叠，直接外露**；
     - 消息内非工具可见 Hook（`tool_call_id == None` 或目标工具不在本消息）：
       - 正常 `Completed` → **可作为前导/中间/尾部被吸收进大折叠**（规则与未展开的 `Reasoning` 一致：若前后存在可折叠工具，则一同折叠；若整条消息只有孤立非工具 Hook 且无任何可折叠工具，则保留独立 `◆` 卡避免误吞）；
       - 异常 `Blocked`/`Failed`/`Stopped` → **打断大折叠并独立外露**；
     - `SummaryStats` 新增 `hook_count: usize`：统计组内所有被吸收的正常非工具 Hook + 组内工具挂载的正常工具 Hook 总数；摘要行追加 `· 1 hook` / `· N hooks`。

#### 3.2.2 关键代码设计

```rust
// src/app/state/lx/chat/steps.rs

impl ChatMessageView {
    /// 返回挂载在指定 `tool_call_id` 上的所有可见工具 Hook（按 PreToolUse -> PermissionRequest -> PostToolUse 及 position 排序）。
    pub fn visible_tool_hooks(&self, call_id: &str) -> Vec<&HookEventView> {
        let mut hooks: Vec<(u8, i64, &HookEventView)> = self
            .steps
            .iter()
            .filter_map(|step| match step {
                AssistantStepView::Hook { position, event }
                    if event.visible && event.tool_call_id.as_deref() == Some(call_id) =>
                {
                    let phase = match event.event_name {
                        HookEventName::PreToolUse => 0,
                        HookEventName::PermissionRequest => 1,
                        HookEventName::PostToolUse => 2,
                        _ => 3,
                    };
                    Some((phase, *position, event))
                }
                _ => None,
            })
            .collect();
        hooks.sort_by_key(|(phase, pos, _)| (*phase, *pos));
        hooks.into_iter().map(|(_, _, e)| e).collect()
    }

    /// 该工具是否挂载了异常态（Blocked / Failed / Stopped）可见 Hook。
    pub fn has_anomalous_tool_hooks(&self, call_id: &str) -> bool {
        self.visible_tool_hooks(call_id)
            .iter()
            .any(|event| event.is_anomalous())
    }
}
```

```rust
// src/app/state/lx/chat/queries.rs (scan_summary_group_in 核心变更)

let is_collapsible_step_tool = |call: &ToolCallView| {
    is_summary_collapsible_tool_name(&call.name)
        && !message.has_anomalous_tool_hooks(&call.call_id)
};

let is_absorbable_hook = |event: &HookEventView| -> bool {
    if !event.visible {
        return true; // 不可见 hook 透传桥接
    }
    if event.is_anomalous() {
        return false; // 异常态 hook 绝不进入大折叠
    }
    // 正常工具 hook 已挂到对应工具内部，直接桥接；正常非工具 hook 同样吸收进大折叠。
    true
};
```

**卡片点击命中**（`CardKind` / `CardTarget`）：
- 新增 `CardTarget::ToolHooks { call_id: String }`，仅绑定在工具标题行的 `· N hooks` 徽标列范围（以及异常默认外露行），与工具卡片其它可折叠块（如输出 `└─`）完全隔离，点击徽标只切换 `lx.hooks.toggle_tool_hooks(&call_id)`，不展开工具输出。
- `block_signature`（`src/ui/main_content/lx/history/cache/block_signature.rs`）将挂载在该工具上的 `visible_tool_hooks` 与 `tool_hooks_expanded` 纳入签名哈希，确保 hook 到达或点击展开时渲染缓存立即失效刷新。

---

### 3.3 需求三：类飞书 Markdown 列表缩进/删除逻辑与 `/` `@` 触发 Bug 修复

#### 3.3.1 现状与 Bug 根因取证
1. **右侧 Prompt/Docs 现有列表删除（CodeMirror 风格）的问题**（`src/app/prompt/list.rs:247-289`）：
   - `ListContext::Sibling` 时把 `- ` 替换为等宽空格 `"  "`（`list.rs:274`），既不符合飞书直觉，也留下前导空格；
   - `ListContext::Nested` 时直接删掉标记留下缩进空白，而非退回上一级列表；
   - `Prompt::indent` / `outdent` 只机械增删 2 空格，不重排有序列表编号。
2. **`lx` 输入框现状**（`src/app/state/lx/edit.rs` + `src/app/update/pane.rs`）：
   - 仅有 `Enter`（`Shift/Ctrl+Enter`）调用了 `list_continuation`，`Backspace` 完全未接列表删除，`Tab`/`Shift+Tab` 完全未接列表缩进/反缩进。
3. **移除列表后 `/` 命令失效的根因排查**：
   - **Prompt/Docs**：
     1. 旧 `delete_list_markup` 在 `Sibling` 场景留下等宽空格（如 `"  "`），虽 `markdown::slash_trigger` 允许 `' '` 前导，但若存在 `\t` 缩进（`line.trim_start_matches(' ')` 未含 `'\t'`）则失效；
     2. 若用户已有文本如 `- /cmd` 或 `- /`，光标在 `- ` 之后直接按 `Backspace` 移除标记后，光标位于 `/` 之前（`cursor != line_end`），且 `Prompt::backspace()` 之后紧跟的输入/状态未在 `cursor` 位于 `/` 后正确重算；更常见的是若列表行先触发了 `BlockPanel`（输入 `-` 弹出 Markdown 块面板）或移除了列表后行内残留不可见/空白字符，需确保列表删除后 `settle()` 同步清理 `block_panel` 并按最新光标刷新 `slash` 与 `mention`；
   - **`lx` 输入框（确认受影响！）**：
     - `src/app/state/lx/slash/parse.rs:62`：`if !line_prefix.starts_with('/') || line_prefix.contains(char::is_whitespace)` —— **只要行首有任何空格或 Tab（例如嵌套列表退级或删掉标记后留有空格 `"  /model"`），`lx` 的 `/` 命令就完全无法触发！**
   - **`@` 提及触发排查**（`src/app/markdown/mention.rs`）：
     - `@` 触发条件为「行首、空白或 `[` 之后」，移除列表后光标在行首或空白后输入 `@` 本身满足条件；但若行中原本是 `- @foo`、光标在 `@` 前按 `Backspace` 移除 `- `，需确保 `settle()` / `refresh_mention_panel()` 不会因旧 trigger 偏移错位而卡死（统一在 `delete_list_markup` 后刷新 `mention` 与 `slash`）。

#### 3.3.2 类飞书列表统一规则与自动重编号算法（A）

在 `src/app/prompt/list.rs` 中抽取**编辑器无关的纯函数编辑原语**，返回 `Option<ListEdit { range: Range<usize>, replacement: String, cursor: usize }>`，由 `Prompt`（含 `Docs`）和 `Lx`（含 `DetailComposer`）共同调用：

1. **`feishu_list_backspace(text: &str, cursor: usize) -> Option<ListEdit>`**：
   - 围栏代码块内返回 `None`。
   - 解析当前行 `item = parse_list_item(line)?`。
   - 仅当 `cursor` 位于 `[line_start + item.sep_end ..= line_start + item.marker_end]`（标记后分隔空格处或仅含多余空格）时生效：
     - 若 `offset > item.sep_end`（标记后有多余空格）：先删多余空格回到 `sep_end`；
     - 若 `offset == item.sep_end`：
       - **Case 1（`item.indent > 0`）**：**退一级缩进**（减少 `min(INDENT_UNIT, item.indent)` 个前导空格），若是 `Ordered` 列表，先重算当前行在目标缩进层级的编号，并重排目标层级与原层级受影响的相邻后续有序项；光标随行首变化同步左移（保持紧贴新标记之后）。
       - **Case 2（`item.indent == 0`）**：**直接删除列表标记**（`""` 替换 `line_start..line_start + item.sep_end`，**绝不留空格**）；若是 `Ordered` 列表，重排下方相邻同级有序项（从当前被移除项的编号接续重排，例如删掉 `2. ` 标记后原 `3. ` 变为 `1. ` 或若上文断层则从 `1. ` 起算）；光标移至 `line_start`。
2. **`feishu_list_indent(text: &str, cursor: usize) -> Option<ListEdit>`**（`Tab`）：
   - 仅当光标所在行是列表项（非围栏内）时触发列表缩进逻辑：
   - 行首增加 `INDENT_UNIT`（2）个空格；
   - 若为 `Ordered`：
     - 向上扫描最近同新缩进层级的相邻有序兄弟（遇更小缩进或非列表行停止），若找到则编号 = 兄弟编号 + 1，否则重置为 `1`；
     - 同时对原缩进层级中紧随其后的相邻有序兄弟递减重编号，对新缩进层级中紧随其后的相邻有序兄弟递增重编号；
   - 光标随当前行前缀长度差值精确偏移，停留在原正文字符位置。
3. **`feishu_list_outdent(text: &str, cursor: usize) -> Option<ListEdit>`**（`Shift+Tab`）：
   - 仅当光标所在行是列表项（非围栏内）时触发：
   - 若 `item.indent == 0`：保持不变（`None` / no-op，避免误删顶层标记，顶层取消交给 `Backspace`）；
   - 若 `item.indent > 0`：行首减少 `min(INDENT_UNIT, item.indent)` 个空格，按与 `feishu_list_backspace` 相同的有序列表重编号规则更新当前行及相邻同级后续项。

```rust
// src/app/prompt/list.rs 核心重编号模型

/// 对包含 `target_line` 的连续列表块执行有序列表重编号（仅改写与 `changed_indents` 匹配的有序项数字）。
///
/// 规则（对齐飞书 Markdown）：
/// - 向上/向下扩展至空行或非列表行为止，形成连续列表块；
/// - 维护 `stack: Vec<(usize /* indent */, char /* delimiter */, u64 /* next_num */)>`：
///   - 遇到缩进严格小于栈顶时弹出更深层级（子列表重新从 1 开始）；
///   - 遇到无序/任务列表时，清空同缩进及更深层级的有序计数（不同族不串号）；
///   - 遇到有序列表时，若栈顶同缩进同分隔符则取 `next_num` 并自增，否则压入 `(indent, delim, 2)` 并写 `1`；
/// - 返回覆盖受影响行范围的单个 `ListEdit`，确保 `Prompt` 与 `Lx` 均可**单步 Ctrl+Z 撤销**。
pub(crate) fn renumber_ordered_list_block(
    lines: &[String],
    target_idx: usize,
    cursor_in_target: usize,
) -> (Vec<String>, usize) { ... }
```

**按键优先级约定**：
- **右侧 `Prompt` / `Docs`**：
  - `Tab`：面板打开时先走面板采纳；无面板时若当前行是列表项走 `feishu_list_indent`，否则保留原有行首插入 2 空格行为；
  - `Shift+Tab`：先保留 `cycle_template_status()`（仅 `&&&` 模板首行命中），未命中时若当前行是列表项走 `feishu_list_outdent`，否则保留原有行首去 2 空格行为；
  - `Backspace`：paste token / mention 整块删除之后，走 `feishu_list_backspace`。
- **`lx` 输入框（含 `DetailComposer`）**：
  - `Tab`：命令面板 / `@` 面板 / md 块面板 / 粘贴面板打开时走面板采纳；无面板且非 `Shell` 模式、非 `plain` 模式、非首页切换场景且**当前行是列表项**时走 `lx.indent_list()`；其余保持原有行为；
  - `Shift+Tab`（`LxInput::PrevStep`）：AI Web 首页提示词注入切换仅在 AI Web 首页生效；其余场景当非 `Shell`/非 `plain` 且**当前行是列表项**时走 `lx.outdent_list()`；
  - `Backspace`：在 `Lx::backspace()` 中，紧随 paste token / tracked span / `@mention` 整块删除之后、单字符删除之前接入 `feishu_list_backspace`（非 `plain`、非 `Shell`、非围栏代码块）。

**`/` 与 `@` 触发修复清单**：
1. `src/app/state/lx/slash/parse.rs:60-66`：
   ```rust
   let trimmed_prefix = line_prefix.trim_start_matches([' ', '\t']);
   if !trimmed_prefix.starts_with('/') || trimmed_prefix.contains(char::is_whitespace) {
       return None;
   }
   Some(trimmed_prefix.to_string())
   ```
   并同步检查 `src/app/update/chat/slash.rs` 采纳命令时替换范围使用 `line_start + indent..cursor`（或整行），避免残留前导空格。
2. `src/app/markdown/slash.rs:82`：`trim_start_matches(' ')` 改为 `trim_start_matches([' ', '\t'])`，且补充单元测试覆盖「列表项按 Backspace 移除后立即输入 `/` 与 `@`」「列表项内已有 `/` 移除列表标记后移动/输入触发 `/`」「缩进后输入 `/`」全部场景。
3. `Prompt::backspace` / `Lx::backspace` 执行完 `feishu_list_backspace` 后显式走完 `settle()`（Prompt）与 `refresh_slash_panel` + `refresh_mention_panel`（Lx），保证面板状态零滞后。

---

### 3.4 需求四：`lx` `/move`（别名 `/mv`）会话迁移命令

#### 3.4.1 命令注册与前置守卫
- **命令定义**（`src/app/state/lx/slash.rs`）：
  - `SlashCommand::Move`，名称 `"move"`，别名 `&["mv"]`，描述 `"Move current session to another workspace"`，作用域为本地会话（`Native` / `Hybrid`，在 `SlashCommand::ALL` 中注册；`AiWeb` / `RightWeb` / `Automation` 不暴露）。
  - 选中 `/move` 后打开二级面板 `SlashPanel::Move(Box<MovePanel>)`（不要求必须敲空格，且输入 `/move ` 后继续输入过滤词可直接过滤当前 Tab 候选）。
- **前置守卫**：
  1. 若 `block_if_session_loading` 为真：拦截；
  2. 若当前没有持久化 `session_id`（0 消息草稿页）：在输入框上方显示 Warning 提示 `"No active session to move"`；
  3. 若当前会话正在流式输出 / 压缩中 / Daemon 运行中（`is_cd_session_busy`）：显示 Warning 提示 `"Wait for the current turn to finish before moving"`。

#### 3.4.2 二级面板双 Tab 与候选生成规则（对齐 `@` 面板）

```rust
// src/app/state/lx/slash/move_ws.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveTab {
    /// Tab 1：当前 Agent 切换过的工作区（`/cd` 与 `change_directory` 历史）。
    Switched,
    /// Tab 2：左侧工作区（Active + History 分层，仅 git 主工作区，过滤 Remote，去重）。
    Workspaces,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveSection {
    Switched,
    ActiveWorkspaces,
    HistoryWorkspaces,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveCandidate {
    /// 展示名（工作区名或目录末段）。
    pub name: String,
    /// 目标生效路径（Switched Tab 为实际切换目录；Workspaces Tab 为 git 主工作区路径或非 git 目录）。
    pub target_path: PathBuf,
    /// 归属的 DB `workspace_id` 路径键（git 仓库统一为 `repo_root`，非 git 为 `target_path`）。
    pub repo_key: PathBuf,
    /// 可选 git 分支标签（用于副行展示，如 `git: dev`）。
    pub git_branch: Option<String>,
    pub section: MoveSection,
    /// 是否已是当前会话所在目标（归属与 cwd 均一致时标 `(current)`）。
    pub is_current: bool,
}
```

**候选加载与去重逻辑**（后台 `Effect::LoadMoveCandidates { pane }`，复用 SQLite + `git::query_worktrees`）：
1. **Tab 1 — `Switched`**：
   - 来源：`pane.lx.cwd_switch.visited_history_newest_first()`（包含当前 `active_cwd`、`switches`、`draft_history`、`mention_cwd`），过滤掉磁盘上已不存在的目录；
   - 按规范路径（`canonicalize` 失败回退归一化路径）保序去重；
   - 对每个路径异步探测 git 归属以填充 `repo_key` 与 `git_branch`（若某路径是 linked worktree，其 `target_path` 保留该 worktree 路径、`repo_key` 为 `repo_root`）。
2. **Tab 2 — `Workspaces`（严格遵循已确认规则）**：
   - **过滤 Remote**：严格排除 `record.kind == "remote"` 或 `path.starts_with("remote://")`；
   - **只显示 git 主工作区**：对每条记录探测其 `repo_root`（若是 linked worktree，归一映射到其 git 主工作区 `repo_root`，绝不展开磁盘上的所有 linked worktree）；
   - **两层分组 + 参考 `/resume` 去重**：
     - 第一层 **`Active`**（`MoveSection::ActiveWorkspaces`）：按 `workspace_open` 表的 `position` 顺序读取左侧当前已打开的本地工作区，映射为 git 主工作区后按 `repo_key` 写入 `seen: HashSet<PathBuf>` 去重；
     - 第二层 **`History`**（`MoveSection::HistoryWorkspaces`）：读取 `list_workspace_history_entries`（或 `list_workspaces` 排除 `workspace_hidden`）中的本地工作区，同样映射为 git 主工作区，**跳过已在 `seen` 中出现过的 `repo_key`**（保证 Active 与 History 之间以及同仓库多个 worktree 之间绝不重复）；
   - 渲染时参考 `/resume` 与 `@` 面板：
     - 顶边蓝色 `─` 内嵌 `Switched` / `Workspaces` 双 Tab（`←`/`→` 与鼠标点击切换，行为与 `@` 面板完全一致）；
     - 列表中按分层插入不可选中的弱化分组头行（`Active`、`History`），`↑`/`↓` 自动跳过分组头；
     - 搜索过滤词变化时，按名称与路径做大小写不敏感模糊打分过滤（空组自动隐藏其分组头）。

#### 3.4.3 信任检查挂起、DB 迁移、`◆` 提示卡与外层 OSC 联动

**完整迁移状态机**：
```text
用户选中候选 T (target_path, repo_key) 并回车
  │
  ▼
Effect::PrepareMoveSessionWorkspace { pane, session_id, target_path, repo_key }
  │ (后台核验目录存在性 + 解析规范路径 + 检查 persistence.is_trusted(&repo_key))
  ├── 未信任 ──► 挂起 state.pending_session_move = Some(PendingSessionMove { ... })
  │              弹出 Overlay::TrustWorkspace { path: repo_key, ... }
  │              ├── 用户拒绝 ──► 清空 pending_session_move，回到 lx 窗格弹 Toast
  │              └── 用户信任 ──► persistence.trust_workspace(&repo_key) 落库，
  │                               立即派发 Effect::CommitMoveSessionWorkspace
  └── 已信任 ──► 直接派发 Effect::CommitMoveSessionWorkspace
```

**原子数据库迁移**（`src/db/session_move.rs`）：
```rust
/// 将指定会话迁移到目标工作区：
/// 1. 确保目标 `repo_key` 在 `workspace` 表中有记录（`ensure_workspace`，已信任）；
/// 2. 读取旧 `workspace_id` 与旧 `effective_cwd`（`session.cwd` 或旧 workspace 路径）；
/// 3. 同一事务内：
///    - 更新 `agent_session SET workspace_id = ?1, cwd = ?2, updated_at = ?3 WHERE external_id = ?4`；
///    - 若 `from_cwd != to_cwd` 或 `from_ws != to_ws`，写入一条 `agent_cwd_switch` 记录
///      （`source = 'move'`，并生成英文 `<system-update>` 注入文案说明会话与工作区已从 A 迁移至 B）；
/// 4. 返回 `SessionMoveResult { session_id, old_workspace, new_workspace, from_cwd, to_cwd, switch_record }`。
pub fn move_session_workspace(
    &self,
    session_id: &str,
    target_workspace_path: &Path,
    target_cwd: &Path,
) -> Result<SessionMoveResult> { ... }
```

**Agent 提示词注入与底部 `◆` 提示卡**：
- 复用现有 `CwdSwitchNoticeView` / `SystemCard` 体系（`src/ui/main_content/lx/history/cwd_switch.rs`）：
  - 当 `source == "move"`（或 `CwdSwitchSource::Move`）时，标题行渲染为 `◆ Session moved · HH:MM`（而非 `Working directory · HH:MM`）；
  - 元信息行展示 `<from_path> → <to_path>`；
  - 注入给模型的英文 `<system-update>`（通过 `agent_cwd_switch.injected_prompt` 持久化并在下一轮 `build_turn_input` 自动注入）：
    ```text
    <system-update>
    The user moved this session to another workspace.
    Previous workspace: /path/to/old-ws
    Current workspace: /path/to/new-ws
    Previous working directory: /path/to/old-cwd
    Current working directory: /path/to/new-cwd
    Use the current workspace and working directory for all subsequent file operations, searches, and commands.
    </system-update>
    ```
- **Daemon 同步**：若该会话当前挂在 `DaemonCoordinator` 的 `LiveState` 中，同步更新其 `workspace` 键（或在迁移前已确认空闲 `Idle`，更新内存映射确保后续 `/rename` / `/resume` 与状态查询一致）。
- **内存状态同步**：
  - 更新当前窗格 `pane.lx.cwd_switch`（`active_cwd = Some(to_cwd)`、`mention_cwd = Some(to_cwd)`、追加 `switch_record` 到 `switches`）；
  - 若当前为独立 `lx` 模式，同步更新 `workspace.cwd` / `workspace.git`（或通过 `session_workspace_override` 保持 `/resume` 列表与新工作区对齐）并刷新 `AGENTS.md` / `MCP` / `Skills` 与 `@` 面板根目录；
  - 发出 `OSC 777;lx-cwd;<to_cwd>` 与新协议 **`OSC 777;lx-open-workspace;<target_workspace_path>`**。

**外层 `lx-tui` 接收 `OSC 777;lx-open-workspace;<path>`**：
- `src/terminal/mod.rs` 解析 `[b"777", b"lx-open-workspace", payload]`（同 `lx-cwd` 的绝对路径安全校验：非空、无控制字符、绝对路径、≤ 4096 字节），存入 `Terminal::lx_open_workspace_update: Option<PathBuf>`；
- `src/app/update/pane/runtime.rs` 在 `feed_pane` 取出 `lx_open_workspace_update` 后，触发 `Effect::OpenWorkspaceInBackground { path }`：
  - 若左侧 `state.workspaces` 中已存在同路径工作区 → 静默 no-op；
  - 否则在后台查询 git 元数据后，调用现有工作区打开逻辑在左侧 Workspaces 列表追加该工作区（若为 linked worktree 且主仓库未开，按现有规则补开主仓库），**保持 `state.active_workspace` 与当前焦点窗格不变**。

---

## 4. 风险与边界清单

1. **大折叠与工具 Hook 展开态缓存一致性**：点击标题行 `· N hooks` 徽标必须触发 `block_signature` 变更并局部重排该工具块，不能残留旧行高导致滚屏偏移。
2. **有序列表自动重编号的撤销原子性**：一次 `Tab` / `Shift+Tab` / `Backspace` 可能修改连续多行序号，必须合并为单个 `ListEdit` 范围写入 `EditKind::Other` / `EditKind::Delete`，确保一次 `Ctrl+Z` 完整还原。
3. **跨进程信任与工作区打开时序**：`lx` 内确认信任写库后立即发 `OSC 777;lx-open-workspace`，外层 `lx-tui` 与 `lx` 共享同一 SQLite（WAL 模式），外层读取 `is_trusted` 应直接命中已信任状态，不二次弹窗。
4. **单文件 1000 行红线**：`pane.rs`（991 行）、`slash.rs`（941 行）、`overlay/mod.rs`（941 行）、`tool.rs`（936 行）、`tool_summary.rs`（936 行）均需严格通过新增子模块分担新增代码，实施结束后用 `wc -l` 逐一复核。

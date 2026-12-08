# 任务执行清单：`lx` 首页资源弹窗、Hook 大折叠挂载、类飞书列表编辑与 `/move` 会话迁移

> 状态：**待用户审核确认（已通过 `grill-me` 确认全部边界，审核通过后按 Phase 1–5 依次执行）**
> 关联设计文档：[design.md](design.md)
> 纪律：
> - **生产代码单文件严格 ≤ 1000 行**（重点盯紧 `pane.rs` 991、`slash.rs` 941、`event/overlay/mod.rs` 941、`lx.rs` 939、`tool.rs` 936、`tool_summary.rs` 936）；
> - 测试文件严格跟随被测模块目录层级拆分，单测试文件建议 ≤ 1000 行、上限 ≤ 1500 行；
> - 生产代码禁止 `unwrap()` / `expect()`；错误使用 `Result` 与 `?` 传播；
> - TUI 用户可见文案、快捷键说明与注入模型的 `<system-update>` 文本**一律英文**；中文仅用于代码注释与日志；
> - 不修改数据库 `SCHEMA_VERSION`；
> - `ui/` 渲染层严格只读 `app::state`，绝不在渲染路径执行 IO 或修改状态；
> - 模态弹窗触发 Toast 严格走 `app::update::show_toast_at`（弹窗未关闭时走全局 `anchor: None`）。

---

## Phase 1：需求一 —— `lx` 首页资源模态弹窗与公共资源管理器定位

### 1.1 补全 `AGENTS.md` 与 `MCP` 文件路径数据源
- [x] 修改 `src/app/state.rs` 与 `src/event/inventory.rs`：
  - 新增 `AgentsMdSourceEntry { path: PathBuf, is_global: bool }`，在 `AppState` 新增 `agents_md_sources: BTreeMap<Option<PathBuf>, Vec<AgentsMdSourceEntry>>`，`refresh_agents_md` 保留 `LoadedInstructions` 中的 `global_source` 与 `project_sources` 路径而不再丢弃；
- [x] 修改 `src/app/state/lx/mcp.rs` 与 `src/event/inventory.rs`：
  - `McpCatalogEntry` 新增 `pub scope: McpScope` 与 `pub config_path: PathBuf`；
  - `sync_mcp_catalog_for_root` 根据 `EffectiveServer::scope` 填入 `user_mcp_path()` 或 `project_mcp_path(project_root)`。

### 1.2 首页命中矩形与公共 `Ctrl + 左键` 判定抽取
- [x] 修改 `src/ui/main_content/lx/brand.rs` 与 `src/ui/main_content/lx.rs`：
  - 新增 `InventoryHit { kind: LxInventoryKind, rect: Rect }` 与 `layout_inventory(...)`，让 `draw_inventory` 与新增的 `inventory_hit(...)` 严格同源；
- [x] 修改 `src/event/mouse/press/mod.rs`（或 `src/event/mouse/mod.rs`）与 `src/event/mouse/press/lx.rs`：
  - 抽取公共 `pub(crate) fn is_ctrl_primary_click(mouse: &MouseEvent) -> bool`（统一兼容 `MouseButton::Left + CONTROL` 与 macOS `MouseButton::Right + CONTROL`）；
  - 历史卡片 `CardTarget` 立即打开逻辑复用 `is_ctrl_primary_click`；
  - `lx` 首页左键点击命中 `inventory_hit` 时构造并打开对应的 `Overlay::LxInventory`。

### 1.3 独立居中模态弹窗（状态、渲染与交互）
- [x] 新增 `src/app/overlay/lx_inventory.rs` 并接入 `src/app/overlay/mod.rs`：
  - 定义 `LxInventoryKind`（`AgentsMd` / `Mcp` / `Skills`）、`LxInventoryItem`、`LxInventoryOverlay`；
  - 实现 `pane_badge_for(state, pane) -> Option<String>`（多窗格时计算 `[Tn Pm]`，复用左侧 `Agents` 列表的 1-based Tab 与 BSP 窗格序；单窗格/独立 `lx` 省略）；
  - 实现从 `AppState` + `pane` 构造三类列表项的纯函数 `build_lx_inventory_items`。
- [x] 新增 `src/ui/overlay/lx_inventory.rs` 并接入 `src/ui/overlay.rs`：
  - 居中模态弹窗清底统一走 `ui/widgets/clear.rs`、透明底；
  - 标题行显示资源名 + 可选 `[Tn Pm]`，内容区双行展示条目（名称 + 作用域/状态 + 路径/详情）配独立滚动条，底部展示英文快捷键栏 `[↑↓ select] [ctrl+click / o reveal] [esc close]`；
  - 提供 `row_at(screen, overlay, col, row) -> Option<usize>` 纯函数命中计算。
- [x] 新增 `src/event/overlay/inventory.rs` 并接入 `src/event/overlay/mod.rs`、`src/event/mouse/press.rs`：
  - 支持 `↑`/`↓`/`j`/`k`、`PageUp`/`PageDown`、`Esc`、`o`/`Enter`（定位当前选中项）、滚轮滚动、普通左键选中、`Ctrl + 左键`（含 macOS `Ctrl + 右键`）派发 `Effect::RevealInFileManager { path }`；
  - 路径缺失时经 `show_toast_at` 弹出全局 Warning Toast（弹窗不关闭）。

### 1.4 Phase 1 测试与验证
- [x] 新增单元测试：
  - `src/ui/main_content/lx/brand.rs`（子测试）：验证宽/窄宽度下 `layout_inventory` 三段命中坐标与截断一致；
  - `src/app/overlay/lx_inventory/tests.rs`：验证 `AgentsMd` / `Mcp` / `Skills` 列表构造、路径提取与单/多窗格 `[Tn Pm]` 徽标；
  - `src/event/overlay/inventory/tests.rs`：验证普通点击选中、`Ctrl+左键` 与 macOS `Ctrl+右键` 派发 `Effect::RevealInFileManager`、`Esc` 关闭。
- [x] 定向校验：`cargo test --lib -- lx_inventory brand overlay`

---

## Phase 2：需求二 —— 消息内 Hook 进入大折叠与工具 Hook 标题行徽标（形态 3）

### 2.1 状态层：工具 Hook 关联查询与异常态判定
- [ ] 修改 `src/app/state/lx/hooks.rs`：
  - 新增 `HookEventView::is_anomalous(&self) -> bool`（`!matches!(self.status, HookRunStatus::Completed)`）；
  - 新增 `LxHooksState::tool_hooks_expanded(&self, call_id: &str) -> bool` 与 `toggle_tool_hooks(&mut self, call_id: &str) -> bool`（复用 `expanded: BTreeSet<String>`，键格式 `"tool_hooks:<call_id>"`）。
- [ ] 修改 `src/app/state/lx/chat/steps.rs`：
  - 新增 `ChatMessageView::visible_tool_hooks(&self, call_id: &str) -> Vec<&HookEventView>`（按 `PreToolUse -> PermissionRequest -> PostToolUse` 与 `position` 排序）；
  - 新增 `ChatMessageView::has_anomalous_tool_hooks(&self, call_id: &str) -> bool`。

### 2.2 大折叠准入规则与摘要计数
- [ ] 修改 `src/app/state/lx/chat/queries.rs`：
  - `scan_summary_group_in` 将工具准入条件从 `!message.has_visible_tool_hooks(&call.call_id)` 放宽为 `!message.has_anomalous_tool_hooks(&call.call_id)`；
  - 正常 `Completed` 的消息内联 Hook（含工具 Hook 与非工具 Hook）在相邻存在可折叠工具时纳入大折叠（不打断组），异常态 Hook 立即阻断并外露；
  - 同步更新 `toggle_summary_group` 清理范围边界与 `scan_summary_group_in` 保持完全一致。
- [ ] 修改 `src/ui/main_content/lx/history/tool_summary.rs`：
  - `SummaryStats` 新增 `hook_count: usize`；
  - `collect_stats` 累加组内所有正常非工具 Hook 与组内工具挂载的正常工具 Hook；
  - 摘要文案拼接追加 `· 1 hook` / `· N hooks`（常量定义在 `src/ui/text.rs`）。

### 2.3 工具卡片形态 3 渲染、点击展开与缓存签名
- [ ] 新增 `src/ui/main_content/lx/history/tool/hooks.rs` 并接入 `src/ui/main_content/lx/history/tool.rs`、`src/ui/main_content/lx/history/snapshot/steps.rs`：
  - 在 `snapshot/steps.rs` 中，凡 `tool_call_id` 对应工具存在于当前消息的可见 Hook，不再作为独立 `◆` 卡片发射（改由对应工具卡片承接）；
  - 工具标题行尾部追加 `· 1 hook` / `· N hooks`（全正常用 `muted`；含异常用 `agent_warn` / `agent_fail` 标注 `blocked`/`failed`）；
  - 默认折叠态正常 hook **0 额外行**；含异常 hook 且未手动收起时在工具主体底部默认露出 1 行紧凑异常提示；
  - 展开态在工具主体底部追加 `└─ hooks · N calls (<dur>)` 子树，按行展示每个 hook 的事件名、耗时、来源与摘要（严格遵守 `├─` 续行留 `│`、`└─` 续行留白）；
  - 新增 `CardTarget::ToolHooks { call_id: String }` 仅绑定在标题行徽标列及异常外露行，在 `src/app/update/chat/viewport.rs` 处理点击切换 `toggle_tool_hooks`；
  - 更新 `src/ui/main_content/lx/history/cache/block_signature.rs`，将 `visible_tool_hooks` 与展开态纳入工具块签名。

### 2.4 Phase 2 测试与验证
- [ ] 新增/更新单元测试：
  - `src/app/state/lx/chat/tests/`：验证带正常 Hook 的可折叠工具进大折叠、带异常 Hook 的工具外露、正常非工具 Hook 被吸收、异常非工具 Hook 阻断大折叠；
  - `src/ui/main_content/lx/history/tool/tests/`：验证形态 3 正常态 0 额外行高、标题行徽标、异常态默认外露 1 行、点击徽标独立展开不展开工具输出、`├─`/`└─` 续行对齐；
  - `src/ui/main_content/lx/history/tool_summary` 测试：验证摘要行正确显示 `· N hooks`。
- [ ] 定向校验：`cargo test --lib -- history::tool history::tool_summary history::snapshot chat::queries`

---

## Phase 3：需求三 —— 类飞书 Markdown 列表缩进/删除与 `/` `@` 触发修复

### 3.1 统一类飞书列表核心纯函数（含连续块自动重编号）
- [ ] 修改 `src/app/prompt/list.rs`：
  - 实现纯函数 `feishu_list_backspace(text, cursor) -> Option<ListEdit>`：
    - 标记后多余空格先删至 `sep_end`；
    - `indent > 0` 退一级缩进（减 2 空格）；
    - `indent == 0` 直接删掉列表标记（不留等宽空格）；
    - 有序列表触发 `renumber_ordered_list_block` 自动重编号；
  - 实现纯函数 `feishu_list_indent(text, cursor) -> Option<ListEdit>`（`Tab` 加 2 空格 + 有序列表连续块重编号）；
  - 实现纯函数 `feishu_list_outdent(text, cursor) -> Option<ListEdit>`（`Shift+Tab` 有缩进减 2 空格 + 重编号，顶层 no-op）；
  - 实现 `renumber_ordered_list_block`，单次编辑封装为单个 `ListEdit` 保证单步可撤销。

### 3.2 接入右侧 `Prompt`/`Docs` 与 `lx` 输入框
- [ ] 修改 `src/app/prompt/list.rs`、`src/app/prompt/navigation.rs`：
  - `Prompt::delete_list_markup` 改用 `feishu_list_backspace`；
  - `Prompt::indent` / `outdent` 在非围栏代码块且当前行为列表项时优先走 `feishu_list_indent` / `feishu_list_outdent`（其余非列表行维持原 2 空格缩进）。
- [ ] 修改 `src/app/state/lx/edit.rs`、新增 `src/app/update/pane/list_edit.rs` 并接入 `src/app/update/pane.rs`：
  - `Lx::backspace` 在 paste token / tracked span / `@mention` 整块删除之后、单字符删除之前接入 `feishu_list_backspace`（排除 `plain`、`Shell` 模式与围栏代码块）；
  - `Lx` 新增 `indent_list(&mut self) -> bool` 与 `outdent_list(&mut self) -> bool`；
  - `pane/list_edit.rs` 在无面板拦截时将 `LxInput::Tab` / `LxInput::PrevStep`（非 AI Web 首页）路由至列表缩进/反缩进。

### 3.3 修复移除列表后 `/` 与 `@` 触发 Bug
- [ ] 修改 `src/app/markdown/slash.rs`：
  - `slash_trigger` 前导空白兼容 `[' ', '\t']`；
- [ ] 修改 `src/app/state/lx/slash/parse.rs` 与 `src/app/update/chat/slash.rs`：
  - `lx::slash::parse::slash_trigger` 允许前导 `[' ', '\t']` 后紧跟 `/`；
  - 确认命令采纳时的替换起点从 `line_start`（或去前导空白处）一致处理；
- [ ] 核查 `Prompt::backspace` 与 `Lx::backspace` 删除列表标记后 `settle()` / `refresh_slash_panel` / `refresh_mention_panel` 的完整刷新链路，确保移除列表标记后立即输入 `/` 或 `@`（以及行内已有 `/cmd` 或 `@path` 时移除前缀）均正常触发面板。

### 3.4 Phase 3 测试与验证
- [ ] 新增/更新单元测试（`src/app/prompt/tests/` 与 `src/app/state/lx/`）：
  - 无序列表（`- `, `* `, `+ `）、任务列表（`- [ ] `）、有序列表（`1. `, `2. `）的 `Backspace` 逐级退缩进与顶层直接删标记（无残留空格）；
  - `Tab` / `Shift+Tab` 缩进反缩进及有序列表连续块自动重编号（含 `1, 2, 3` 缩进 `2` → `1 /   1 / 2`，退级恢复连续，单步 `Ctrl+Z` 还原）；
  - **回归测试**：Prompt 与 `lx` 输入框移除列表后在同一行输入 `/` 与 `@` 正常弹出命令/提及面板。
- [ ] 定向校验：`cargo test --lib -- prompt::list prompt::tests state::lx::edit slash::parse`

---

## Phase 4：需求四 —— `lx` `/move`（别名 `/mv`）会话迁移命令

### 4.1 命令注册、双 Tab 二级面板状态与 UI 渲染
- [ ] 新增 `src/app/state/lx/slash/move_ws.rs` 并接入 `src/app/state/lx/slash.rs`：
  - 注册 `SlashCommand::Move`（`name = "move"`，`aliases = &["mv"]`）；
  - 定义 `MoveTab`（`Switched` \| `Workspaces`）、`MoveSection`、`MoveCandidate`、`MovePanel`（含 Tab 切换、模糊过滤、`↑`/`↓` 跳过分组头、滚轮与视口管理）。
- [ ] 新增 `src/ui/main_content/lx/slash_move.rs` 并接入 `src/ui/main_content/lx/slash.rs`、`src/ui/main_content/lx.rs`：
  - 复用 `command_panel` 的顶部双 Tab 栏（`Switched` \| `Workspaces`）与鼠标 Tab 点击命中；
  - 渲染 `Active` / `History` 弱化分组头与双行候选（名称 + `(current)` / `git: <branch>` + 中间省略路径）。
- [ ] 在 `src/app/update/pane.rs`（薄转发）与 `src/app/update/chat/slash_move.rs` 中接入 `←`/`→` 切 Tab、`↑`/`↓` 移动、`Enter`/`Tab` 确认、`Esc` 关闭、鼠标点击 Tab 与候选行。

### 4.2 候选加载、信任挂起与 DB 原子迁移
- [ ] 新增 `src/db/session_move.rs` 并接入 `src/db/mod.rs`：
  - 实现 `Database::move_session_workspace`（确保目标 `workspace` 记录、更新 `agent_session.workspace_id` 与 `agent_session.cwd`、写入 `agent_cwd_switch` `source = 'move'` 与英文 `<system-update>` 注入文案）。
- [ ] 新增 `src/app/effects.rs` 效应：
  - `Effect::LoadMoveCandidates { pane }`（后台读取 `workspace_open` + `workspace` history，过滤 `remote`，git worktree 统一归一为主工作区并去重，同时丰富 `Switched` Tab 的 git 信息）；
  - `Effect::PrepareMoveSessionWorkspace { pane, session_id, target_path, repo_key }`（校验目录与信任状态）；
  - `Effect::CommitMoveSessionWorkspace { pane, session_id, target_path, repo_key }`（执行 DB 迁移 + Daemon `LiveState` 同步）。
- [ ] 新增 `src/app/update/chat/slash_move.rs` 与接入 `src/event/chat/`、`src/event/overlay/mod.rs`：
  - `AppState` 新增 `pending_session_move: Option<PendingSessionMove>`；
  - 未信任工作区弹出 `Overlay::TrustWorkspace`，用户确认信任后落库并自动续发 `Effect::CommitMoveSessionWorkspace`，拒绝则清空挂起状态并回源窗格提示；
  - 迁移成功后更新窗格 `lx.cwd_switch`（追加 `switch_record`）、刷新 `@` 面板根与资源计数、刷新外层 `OSC 777;lx-cwd`；
  - `src/ui/main_content/lx/history/cwd_switch.rs` 兼容 `source == "move"`，渲染底部 `◆ Session moved · HH:MM` 卡片展示 `<from> → <to>` 与折叠的 `<system-update>`。

### 4.3 独立 `lx` ↔ 外层 `lx-tui` 工作区自动打开联动
- [ ] 修改 `src/event/standalone_osc.rs`：
  - 新增 `OSC 777;lx-open-workspace;<path>` 发送函数并在迁移成功后触发；
- [ ] 修改 `src/terminal/mod.rs` 与 `src/app/update/pane/runtime.rs`：
  - 解析 `OSC 777;lx-open-workspace;<path>`（严格校验绝对路径、无控制字符、≤ 4096 字节）；
  - 外层 `lx-tui` 收到后触发 `Effect::OpenWorkspaceInBackground { path }`：若左侧未打开则后台追加该工作区 item（git worktree 按现有规则补开主仓库），**不切换当前激活工作区与焦点**。

### 4.4 Phase 4 测试与验证
- [ ] 新增单元测试：
  - `src/app/state/lx/slash/move_ws/tests.rs`：验证双 Tab 切换、Active/History 分层展示、git 主工作区归一去重、Remote 过滤与模糊搜索；
  - `src/db/session_move/tests.rs`：验证跨工作区迁移、同 git 仓库主工作区 ↔ worktree 迁移、`agent_cwd_switch` 与 `<system-update>` 落库；
  - `src/terminal/tests.rs` & `src/event/standalone_osc/tests.rs`：验证 `OSC 777;lx-open-workspace` 编码、解析与非法路径拦截；
  - `src/app/update/chat/tests/`：验证未信任挂起 → 信任后自动续迁、忙碌/草稿态拦截、`◆ Session moved` 卡片渲染。
- [ ] 定向校验：`cargo test --lib -- move_ws session_move standalone_osc terminal`

---

## Phase 5：全局规范审查与最终回归验证

- [ ] 用 `wc -l` 复核所有修改与新增的生产文件，确认**零文件超过 1000 行**，所有新增测试文件 ≤ 1500 行且严格位于对应子模块；
- [ ] 检查所有新增 TUI 文案与模型注入文本均为英文，无中文泄漏到界面或 prompt；检查无 `unwrap()`/`expect()` 与 `println!`/`eprintln!`；
- [ ] 执行全量静态与测试验证：
  ```bash
  cargo fmt
  cargo clippy --all-targets -- -D warnings
  cargo test
  ```
- [ ] 汇报变更摘要、风险点与用户侧 `cargo run` 交互验收清单。

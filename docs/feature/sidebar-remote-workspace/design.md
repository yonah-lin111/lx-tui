# 侧栏 Remote Workspace（远程工作区）与持久化设计文档

> **状态：已实现（含 P0–P3 审查修复与自定义名称/OS 扩展）**
> **任务目录**：`docs/feature/sidebar-remote-workspace/`
> **关联任务清单**：`docs/feature/sidebar-remote-workspace/task.md`

---

## 0. 背景、需求与已确认边界决策

### 0.1 原始需求摘要

- **位置**：`src/ui/left_panel/` 及关联的 `app/`、`db/`、`ui/`、`input/`、`event/` 全链路。
- **核心目标**：在左侧栏 Workspaces（WS）中支持新建 Remote workspace，并实现数据库持久化、列表差异化展示、快捷打开、右侧 Prompt/Todo 联动以及左侧 Agents 默认空态。

### 0.2 Grill Me 已确认的 6 项核心决策（D1–D6）

| 编号 | 决策主题 | 最终结论 |
|---|---|---|
| **D1** | **领域模型与 1:1 主机绑定** | 1 个 `RemoteHostConfig`（`config/remote.json` 中的 `host_id`）唯一对应 1 个 Remote workspace（不额外绑定远端目录）；工作区内所有终端窗格（初始根窗格、新建 Tab、Split 分屏）自动 SSH 连接到该主机；后台未激活的 Remote workspace 采用懒连接策略（首次切入时才发起 SSH）；在新建弹窗重选已打开主机时直接切换激活、不重复创建。 |
| **D2** | **持久化与默认展示生命周期** | 复用现有 `workspace`（`"type" = 'remote'`）+ `workspace_open` 持久化模型；通过新建弹窗添加后写入 `workspace` 与 `workspace_open`，重启 `lx-tui`（无论从何目录启动）自动恢复并默认显示在左侧 Active 列表（跳过本地 `is_dir()` 与磁盘信任门）；Active 右键 `Close` 仅从当前列表收起并关闭 SSH 会话，永久保留于数据库与 History（`[≡]`）供快捷重开，彻底清理走 History 右键 `Delete`（级联删除）。 |
| **D3** | **新建模态弹窗交互** | `Overlay::NewWorkspace` 改造为**单弹窗双 Tab（`Local` \| `Remote`）**，默认打开在 `Local` Tab；支持点击 Tab、`Tab`/`Shift+Tab` 键、或输入为空时 `←`/`→` 切换。`Local` Tab 保持现有本地路径输入与弹窗内二次确认不变；`Remote` Tab 复用 `RemoteConnectDialog` 的搜索过滤、分割线、双行主机列表、滚动条、单击选中/双击或回车创建交互，已打开主机右对齐标注 `(opened)`，底部按钮为 ` ↵ create `（已打开项显示 ` ↵ open `）/ ` ^c clear ` / ` esc cancel `。 |
| **D4** | **右侧 Prompt 与 Todo 归属** | 数据保存在**本机 SQLite**，按 Remote workspace 稳定作用域键 `remote://<host_id>` 独立隔离。切到某台 Remote workspace 时，右侧 **Prompt**（文件夹树、正文草稿、Recent 页）与右侧 **Todo**（`FollowWorkspace` 模式、作用域列表、MoveTodo 弹窗）自动切到该 Remote 内容；依赖本地磁盘的功能干净降级——右栏底边框显示 `remote: <display_target>`（或重命名后 `<alias> · remote: <display_target>`），跳过本地 `@` 文件扫描、隐藏 `[refDir]` 按钮与本地 git 刷新。 |
| **D5** | **左侧样式、命名与排序** | Active 与 History 列表中的 Remote item 统一使用严格 1 列图标 `◈`（对齐 `•` 与 `▾`/`▸`）+ 专属语义色 `style::workspace_remote()`（非加粗洋红 `Color::Magenta`）；悬停/拖拽仅叠加 `style::selection()` 底色并保留前景；对应主机从 `config/remote.json` 删除后以 `style::error()`（红色）展示失效态。默认名取 `host.display_target()`（优先自定义 `name`，为空时回退 `target_addr()` 即 `user@ip[:port]`），支持右键 `Rename` 自定义别名，与普通本地工作区同级支持上下拖拽排序。 |
| **D6** | **安全断连、Agents 空态与菜单精简** | Remote workspace 内的终端窗格在 SSH 握手失败、网络断开或远端 `exit` 退出后**严禁静默回落本机 shell**，保持在远程断开态（保留最后输出、顶边框标红 `SSH <target> (disconnected)` + Toast），仅允许通过窗格右键 `Reconnect` / `Remote terminal` 重连或关闭窗格。激活工作区为 Remote 时，左侧 `Agents` 分区强制返回空态（显示 `no agents running`）并禁用空白右键 `New agent`；工作区与窗格右键菜单隐藏所有不适用于远端的本地目录操作。 |

---

## 1. 架构全景、模块拆分与行数红线核查

严格遵守 `docs/standards/project-directory-structure.md` 的单向依赖边界（`app/` 无 IO/无 UI、`ui/` 纯只读、`db/` 唯一持 `rusqlite`、`event/` 唯一调度 IO）与 `docs/standards/code-writing-standards.md` 的行数上限（生产单文件 ≤ 1000 行，测试单文件 ≤ 1500 行）。

### 1.1 文件改动与拆分规划矩阵

| 模块层 | 文件路径 | 变更类型 | 职责说明 |
|---|---|---|---|
| **Config** | `src/config/remote.rs` | 修改 | 新增 `RemoteOs`（`Linux` / `Mac` / `Windows`，含大小写/别名兼容与 `.label()`）、`RemoteHostConfig` 扩展可选 `name` 与 `os`、`target_addr()`（`user@ip[:port]`）与 `display_target()`（优先自定义 `name`，否则回退 `target_addr()`） |
| **Web Settings** | `src/settings/service/remote.rs` + `assets/{web.html,settings_remote.js,i18n_dict.js}` | 修改 | 设置页 Remote 主机表单新增自定义 `Name` 输入与 `OS` 下拉选择器（`None` / `Linux` / `macOS` / `Windows`），`GET`/`PUT /api/remote` 透传 `name` 与 `os` 并保留既有 TOFU 指纹 |
| **App 状态** | `src/app/state/workspace.rs` | 修改 | 新增 `REMOTE_WORKSPACE_KEY_PREFIX`、`remote_workspace_key`、`parse_remote_workspace_key`、`is_remote_workspace_key`、`WorkspaceRemote`、`Workspace::single_remote`、`is_remote`、`persistence_key`；扩展 `repo_key`、`identity`、`to_persisted_active_workspaces` |
| **App 状态** | `src/app/state/workspace_history.rs` | 修改 | `WorkspaceHistoryEntry` 新增 `remote_host_id: Option<String>`、`is_remote()`、`refresh_remote_availability(&RemoteSettings)`；`refresh_existence` 区分本地/远程 |
| **App 状态** | `src/app/state/pane.rs` | 修改 | `PaneRemoteStatus` 新增 `Disconnected { reason: Option<String> }`；新增 `Pane::is_remote_disconnected()`、`Pane::has_remote_state()`、`Pane::remote_header_target()` |
| **App 状态** | `src/app/state.rs` + `src/app/state/tests.rs` | 修改 | 新增只读辅助 `pane_belongs_to_remote_workspace(PaneId)`、`remote_workspace_host_for_pane(PaneId)`、`find_remote_workspace_index(&str)`、`opened_remote_host_ids()`；`referenced_key` 过滤远程工作区 |
| **App 状态** | `src/app/state/compact.rs` + `sidebar_agents.rs` | 修改 | `agent_entries_for_workspace` 与 `agent_entry_count` 对 Remote workspace 直接返回空 / 0 |
| **App 浮层** | `src/app/overlay/new_workspace.rs` | **新增** | 抽离 `NewWorkspaceTab`、`NewWorkspaceRemoteRow`（含 `os` 与 `display_target`）、`NewWorkspace` 完整状态机与过滤/选中/滚动原语（防止 `overlay/mod.rs` 超 1000 行） |
| **App 浮层** | `src/app/overlay/remote_connect.rs` | 修改 | `RemoteHostRow` 新增 `os: Option<RemoteOs>`，搜索过滤支持自定义 `name`、`os`、`user@ip` 与端口 |
| **App 浮层** | `src/app/overlay/mod.rs` | 修改 | 声明 `mod new_workspace;` 并重导出；更新 `Overlay::input` / `input_mut` / `clear_selection` 按 `NewWorkspace.tab` 分流；`MenuCommand` 新增 `ReconnectRemote`、`CopyRemoteTarget` |
| **App 更新** | `src/app/update/new_workspace.rs` | **新增** | `open_new_workspace_dialog`、双 Tab 切换、Remote 搜索/选中/双击/滚动/提交、`sync_new_workspace_remote_hosts` |
| **App 更新** | `src/app/update/remote_workspace.rs` | **新增** | `create_remote_workspace`、`open_remote_workspace_from_history`、`sync_remote_workspaces_with_config`（同步已开工作区、历史条目、各窗格 `PaneRemoteState.display_target`、打开中弹窗与持久化名称） |
| **App 更新** | `src/app/update/dialog.rs` | 修改 | `apply_overlay_key`、`apply_overlay_paste`、`cut_overlay_selected_text` 将 `NewWorkspace` 委派至 `new_workspace` 子模块；重命名 `RenameTarget::Workspace` / `WorkspaceHistory` 统一走 `persistence_key()` |
| **App 更新** | `src/app/update/workspace.rs` + `new_agent.rs` | 修改 | 适配 `open_prompt_for_workspace`、`close_workspace`（布局抢救走 `persistence_key()`，MCP 根目录排除远程）、`switch_workspace`（Remote 不触发本地 git）；拦截远程工作区的 Agent 创建入口 |
| **App 更新** | `src/app/update/workspace_history/{mod.rs,delete.rs}` | 修改 | 历史列表支持 Remote 条目打开（跳过 `is_dir` & `CheckTrust`）、`target_addr` 非手动名守卫、重命名、排序同步、`delete_missing` 仅清理真正缺失配置的 Remote 条目 |
| **App 更新** | `src/app/update/menu/{mod.rs,agent.rs}` | 修改 | Remote 工作区菜单（隐藏 Worktree & 本地 `CopyPath`、新增 `CopyRemoteTarget` 复制 `target_addr()`）；Remote 窗格菜单（隐藏本地路径项、断开态提供 `ReconnectRemote`）；`open_agents_blank_menu` 对 Remote 早退 |
| **App 更新** | `src/app/update/todo/{scope.rs,move_dialog.rs}` | 修改 | `TodoScopeRow` / `MoveTodoTarget` 标记 `is_remote`；`todo_scope_label` 对孤儿 `remote://<host_id>` 优先回显配置中的 `display_target` |
| **输入层** | `src/input/mod.rs` | 修改 | `OverlayKind::NewWorkspace` 补齐 `Tab`/`BackTab` → `OverlayKey::Tab`、`Up`/`Down` → `OverlayKey::Up`/`Down` |
| **DB 持久层** | `src/db/workspace.rs` + `src/db/workspace/tests.rs` | 修改 / **拆分** | `WorkspaceRecord` 新增 `is_remote: bool`；统一写 `'remote'`/`'filesystem'` 且 remote 默认 `is_trusted = 1`；对 remote key 跳过 `canonicalize`、`is_dir` 与 git；测试拆至 `src/db/workspace/tests.rs` |
| **DB 持久层** | `src/db/workspace_active.rs` | 修改 | `PersistedOpenWorkspace` 新增 `is_remote: bool`；`load_active_workspaces` 增加 `w."type"` 列；`ensure_workspace_id_in_tx` 支持 `'remote'` 写入与 `is_trusted = 1` |
| **DB 服务层** | `src/db/service/active_workspaces.rs` | 修改 | `restore_active_workspaces` 对 remote 条目跳过 `is_dir` 与信任门，结合 `state.remote_config` 与 `target_addr` 守卫构造 `Workspace::single_remote`（`pty_active = false`）并按 `host_id` 去重 |
| **DB 服务层** | `src/db/service/layout.rs` + `workspace.rs` | 修改 | `cwd` 切为 `persistence_key()`；Remote 布局恢复跳过 `workspace_agent`；`DeleteWorkspaceHistory` 对 remote 跳过 `.git` hide 检查且保持唯一打开工作区不误复活 |
| **UI 样式与文案** | `src/ui/style.rs` + `src/ui/text/{workspace.rs,remote.rs,mod.rs}` | 修改 | 新增 `style::workspace_remote()`（非加粗 `Color::Magenta`）、`WORKSPACE_REMOTE_ICON = "◈"`、`NEW_WORKSPACE_TAB_LOCAL/REMOTE`、`REMOTE_OPENED_TAG`、`BUTTON_OPEN`、`MENU_RECONNECT_REMOTE`、`MENU_COPY_REMOTE_TARGET`、`PANE_REMOTE_CONNECTING_SUFFIX`、`PANE_REMOTE_DISCONNECTED_SUFFIX`、`PROMPT_REMOTE_PREFIX` |
| **UI 浮层** | `src/ui/overlay/new_workspace.rs` + `remote_connect.rs` | **新增** / 修改 | 双 Tab `NewWorkspace` 模态几何（`+ 9` 夹取 `11..=19`）、Tab 条、Local/Remote 视图（副标题支持 `<OS> · SSH · port <N>`）、按钮命中与渲染；`remote_connect.rs` 同步渲染 `OS` 副标题与自定义 `display_target` |
| **UI 浮层** | `src/ui/overlay.rs` + `src/ui/overlay/dialog.rs` | 修改 | 从 `dialog.rs` 迁出 `NewWorkspace` 相关代码至 `overlay/new_workspace.rs` 并从 `overlay.rs` 重导出 |
| **UI 侧栏** | `src/ui/left_panel/mod.rs` + `history.rs` | 修改 | Active & History 列表对 Remote item 渲染 `◈ ` + `style::workspace_remote()`（失效标 `style::error()`） |
| **UI 右栏与主区** | `src/ui/right_panel/mod.rs` + `prompt/{frame,header,geometry,mod}.rs` + `src/ui/tooltip.rs` + `main_content/panes.rs` | 修改 | 底边框 `remote: <display_target>`；Remote 时隐藏 Prompt `[refDir]` 渲染、点击与 tooltip；窗格顶边框区分 `Connected`（`accent`）/ `Connecting`（`agent_warn`）/ `Disconnected`（`agent_fail`） |
| **事件层** | `src/event/overlay/new_workspace.rs` | **新增** | `NewWorkspace` 双 Tab 点击、主机行单击/双击、按钮点击路由（避免 `event/overlay/mod.rs` 超 1000 行） |
| **事件层** | `src/event/overlay/mod.rs` + `mouse/{press.rs,press/overlay_scrollbar.rs,drag/overlay.rs,wheel/overlay.rs,hover.rs}` | 修改 | 接入 `NewWorkspace` Tab 悬停、Remote 列表滚动条按下/拖拽/释放、滚轮滚动、`overlay_input_rect` 偏移修正、Agents 空白右键对 Remote 早退 |
| **事件层** | `src/event/session.rs` + `src/event/remote.rs` + `src/event/chat/mcp.rs` + `src/event/mod.rs` | 修改 | `reconcile_sessions_with_host` 拦截 Remote 窗格绝不 spawn 本地 PTY；`remote.rs` 早退取消旧在途连接、回退 `WorkspaceRemote.display_target`、建连成功取最新 `display_target`、TOFU 回写同步工作区；`mcp.rs` 过滤远程工作区；`event/mod.rs` 启动去重加载 `remote.json` |
| **事件层** | `src/event/inventory.rs` + `src/event/config_reload/{mod.rs,tests_remote.rs}` | 修改 / **拆分** | `remote.json` 变更热刷新打开中的弹窗与全部已开/历史 Remote workspace；内容未变化时保留弹窗拖拽/双击现场；远程重载测试拆至 `src/event/config_reload/tests_remote.rs` |

---

## 2. 模块一设计：Remote Workspace 核心模型与键分离原则

### 2.1 核心架构决策：`cwd = None` + `remote: Option<WorkspaceRemote>`

**关键洞察**：全仓库有数十处代码直接读取 `Workspace.cwd` 执行本地文件系统行为（PTY `cwd`、`git -C`、`files::scan` `@` 提及扫描、`web_reference_root_for_pane`、`SwitchToWorkspaceCwd`、`CopyPath`）。如果把 `remote://<host_id>` 塞进 `Workspace.cwd`，任何一个遗漏点都会拿伪路径去操作本机磁盘。

因此必须实行**严格的物理路径与逻辑作用域键分离**：
- **本地工作区**：`cwd = Some(PathBuf::from("/abs/path"))`, `remote = None`。
- **远程工作区**：`cwd = None`, `git = None`, `remote = Some(WorkspaceRemote { ... })`。

通过两个显式方法提供不同层级的键：
- `workspace.persistence_key() -> Option<&Path>`：**工作区级唯一键**（本地取 `cwd`，远程取 `remote.scope_key`），用于 `workspace_open`、布局快照、历史列表映射、重命名落库。
- `workspace.repo_key() -> Option<&Path>`：**仓库/作用域级键**（远程取 `remote.scope_key`，本地 Git 取 `git.repo_root`，本地非 Git 取 `cwd`），贯通 Prompt 树、Todo 作用域、Prompt↔Todo 绑定。

### 2.2 关键代码定义（`src/app/state/workspace.rs`）

```rust
/// 远程工作区在数据库 `workspace.path` 与 `todo.workspace_key` 中使用的逻辑前缀。
/// 不会与任何规范化本地绝对路径冲突，且在所有平台作为不透明字符串键读写（永不传给文件系统 API）。
pub const REMOTE_WORKSPACE_KEY_PREFIX: &str = "remote://";

/// 由远程主机 ID 构造稳定的逻辑作用域键（如 `remote://remote-1`）。
pub fn remote_workspace_key(host_id: &str) -> PathBuf {
    PathBuf::from(format!("{REMOTE_WORKSPACE_KEY_PREFIX}{host_id}"))
}

/// 若路径为远程工作区逻辑键，提取其中的 `host_id`；否则返回 `None`。
pub fn parse_remote_workspace_key(path: &Path) -> Option<&str> {
    path.to_str()?
        .strip_prefix(REMOTE_WORKSPACE_KEY_PREFIX)
        .filter(|id| !id.is_empty())
}

/// 判断持久化键是否代表远程工作区。
pub fn is_remote_workspace_key(path: &Path) -> bool {
    parse_remote_workspace_key(path).is_some()
}

/// 远程工作区绑定元数据（与 `config/remote.json` 中单台主机 1:1 对应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRemote {
    /// 对应 `RemoteHostConfig::id`（唯一稳定标识）。
    pub host_id: String,
    /// 最近一次已知展示目标（`user@ip` 或 `user@ip:port`）；配置变更时同步更新。
    pub display_target: String,
    /// 持久化逻辑键（恒为 `remote_workspace_key(&host_id)`），供 `repo_key()` 零分配返回 `&Path`。
    pub scope_key: PathBuf,
    /// 当前 `AppState.remote_config` 中该主机配置是否仍存在；false 时列表标红展示失效态。
    pub host_available: bool,
}
```

`Workspace` 结构体新增字段与方法：

```rust
pub struct Workspace {
    // ... 现有字段保持不变 ...
    /// 远程工作区绑定信息；Some 时 `cwd` 与 `git` 恒为 None。
    pub remote: Option<WorkspaceRemote>,
}

impl Workspace {
    /// 单窗格远程终端工作区；初始自动命名取 `remote.display_target`。
    pub(crate) fn single_remote(name: String, remote: WorkspaceRemote) -> Self {
        Self {
            name,
            tabs: vec![Tab::single_terminal()],
            active_tab: 0,
            name_is_manual: false,
            cwd: None,
            is_initial: false,
            git: None,
            prompt: Some(PromptDraft::new()),
            prompt_panel: PromptPanel::new(),
            lx_model: None,
            layout_dirty: false,
            git_pending: false,
            pty_active: true,
            remote: Some(remote),
        }
    }

    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    pub fn remote_host_id(&self) -> Option<&str> {
        self.remote.as_ref().map(|r| r.host_id.as_str())
    }

    pub fn is_remote_available(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.host_available)
    }

    /// 工作区级持久化键：远程工作区取 `remote.scope_key`，本地工作区取 `cwd`。
    pub fn persistence_key(&self) -> Option<&Path> {
        self.remote
            .as_ref()
            .map(|r| r.scope_key.as_path())
            .or(self.cwd.as_deref())
    }

    /// 仓库/作用域级持久化键：Prompt、Todo 均以此为归属键。
    pub fn repo_key(&self) -> Option<&Path> {
        if let Some(remote) = self.remote.as_ref() {
            return Some(remote.scope_key.as_path());
        }
        self.git
            .as_ref()
            .map(|git| git.repo_root.as_path())
            .or(self.cwd.as_deref())
    }
}
```

`WorkspaceIdentity` 扩展：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceIdentity {
    pub project: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    /// 远程工作区目标（`user@ip` 或 `user@ip:port`）；本地工作区恒为 None。
    pub remote: Option<String>,
}
```

在 `Workspace::identity(&self)` 中：
- 若 `let Some(remote) = self.remote.as_ref()`：返回 `WorkspaceIdentity { project: self.name.clone(), branch: None, worktree: None, remote: Some(remote.display_target.clone()) }`。
- 本地分支保持原逻辑，`remote: None`（不破坏任何既有测试）。

`AppState::to_persisted_active_workspaces(&self)`（`src/app/state/workspace.rs:736-778`）：
- 将 `let path = ws.cwd.as_ref()?.clone();` 替换为 `let path = ws.persistence_key()?.to_path_buf();`，并在 `PersistedOpenWorkspace` 填充 `is_remote: ws.is_remote()`。

### 2.3 自定义主机名称与操作系统（`src/config/remote.rs` & Web Settings）

- `RemoteHostConfig` 扩展两个可选字段：
  - `name: String`（`#[serde(default, skip_serializing_if = "String::is_empty")]`，最大 128 字符，禁止控制字符）；
  - `os: Option<RemoteOs>`（`Linux` / `Mac` / `Windows`，序列化小写 `"linux"` / `"mac"` / `"windows"`，反序列化兼容 `"macos"` / `"darwin"` 及大小写，展示标签 `.label()` 为 `"Linux"` / `"macOS"` / `"Windows"`）。
- 展示目标与连接地址明确分离：
  - `host.target_addr()`：始终返回规范化的 `user@ip`（默认 22 端口）或 `user@ip:port`（用于底层连接展示与 `CopyRemoteTarget` 剪贴板复制）；
  - `host.display_target()`：若 `name.trim()` 非空则返回自定义 `name`，否则回退 `target_addr()`（用于侧栏工作区/历史默认名、弹窗主标题、窗格顶边框 `SSH <target>` 与右栏底边框 `remote: <target>`，配置了自定义 `name` 时界面隐藏 `@ip`）。
- Web Settings（`src/settings/service/remote.rs`、`assets/{web.html,settings_remote.js,i18n_dict.js}`）在 Remote 主机编辑表单提供 `Name` 输入框与 `OS` 下拉选择器；`PUT /api/remote` 保存修改时严格保留既有 `host_key_fingerprint`。

---

## 3. 模块二设计：SQLite 持久层与启动恢复（零破坏性迁移）

### 3.1 Schema 策略：复用已有 `"type"` 列，无需重建表

`workspace` 表自 v0 即存在 `"type" TEXT NOT NULL DEFAULT 'filesystem'` 列（`src/db/migration/schema/legacy.rs:9`），且目前仅有写入 `'filesystem'`、从未读取。

- 本地工作区：`"type" = 'filesystem'`, `path = '/abs/canonical/path'`
- 远程工作区：`"type" = 'remote'`, `path = 'remote://<host_id>'`, `is_trusted = 1`
- 所有下游外键表（`workspace_open`、`workspace_layout_state`、`workspace_tab`、`workspace_pane`、`workspace_folder`、`workspace_prompt`、`workspace_prompt_page`、`workspace_referenced_folder`）全部按 `workspace.external_id` 关联，`todo` 按 `workspace_key = 'remote://<host_id>'` 关联，**无需改动表结构、不推进 `SCHEMA_VERSION`（保持 47）、零回滚风险、完全向后兼容存量库与旧版测试夹具**。

### 3.2 `src/db/workspace.rs` 关键改造

1. **`WorkspaceRecord` 增加 `is_remote: bool`**：
   - `list_workspaces` 查询语句升级为 `SELECT name, path, position, is_trusted, "type" FROM workspace WHERE path IS NOT NULL AND path != '' ORDER BY position ASC, id ASC`。
   - `is_remote = row_type == "remote" || is_remote_workspace_key(&path)`。
2. **`workspace_row_path(&self, path: &Path)`**：
   - 精确匹配 `SELECT path FROM workspace WHERE path = ?1` 后，若 `is_remote_workspace_key(path)` 为真则直接返回 `Ok(None)`，**不进入 `std::fs::canonicalize` 和全表扫描**。
3. **统一 INSERT 辅助**：
   - 抽取 `workspace_row_type(path: &Path) -> &'static str`（`if is_remote_workspace_key(path) { "remote" } else { "filesystem" }`）及默认信任位（remote 恒为 `1`，local 按调用方意图 `0/1`）。
   - 替换 `trust_workspace`、`ensure_workspace`、`record_workspace_open`、`rename_workspace`、`save_workspace_order` 与 `workspace_active.rs::ensure_workspace_id_in_tx` 中的硬编码 `'filesystem'`。
   - `ensure_workspace` 中若 `parse_remote_workspace_key(path)` 命中，回退名取 `host_id`（而非依赖平台相关的 `Path::file_name()`）。
4. **`list_workspace_history_entries(&self)`**：
   - 遍历 `records` 时，若 `record.is_remote`：
     - 跳过 `is_dir()` 与 `git::list_worktrees()`，直接产出 `WorkspaceHistoryEntry { name: record.name, path: record.path, exists: true, name_is_manual: false, position: record.position, trusted: true, git: None, remote_host_id: parse_remote_workspace_key(&record.path).map(str::to_string) }`。
     - `exists` 与 `name_is_manual` 随后在 `app` 层 `apply_workspace_history` 中结合 `state.remote_config` 精确刷新（配置存在则 `exists = true`，`name_is_manual = name != host.display_target()`；配置不存在则 `exists = false` 标红）。
5. **`delete_workspace(&self, path: &Path)`**：
   - 若 `is_remote_workspace_key(path)`，直接精确 `DELETE FROM workspace WHERE path = ?1`，跳过 `canonicalize` 全表遍历。

### 3.3 启动恢复与活跃列表同步（`src/db/workspace_active.rs` & `src/db/service/active_workspaces.rs`）

`PersistedOpenWorkspace` 扩展为：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedOpenWorkspace {
    pub path: PathBuf,
    pub name: String,
    pub is_active: bool,
    pub is_remote: bool,
}
```

`load_active_workspaces` SQL 增加 `w."type"` 列，映射 `is_remote: ws_type == "remote" || is_remote_workspace_key(&path)`。

`Persistence::restore_active_workspaces(&mut self, state: &mut AppState)` 关键逻辑：

```rust
let mut seen_remote_hosts: HashSet<String> = HashSet::new();

for entry in &persisted.open {
    if entry.is_remote || is_remote_workspace_key(&entry.path) {
        let Some(host_id) = parse_remote_workspace_key(&entry.path) else {
            continue;
        };
        // D1：每台远程主机至多恢复 1 条活跃工作区。
        if !seen_remote_hosts.insert(host_id.to_string()) {
            continue;
        }
        let host_cfg = state.remote_config.host(host_id);
        let host_available = host_cfg.is_some();
        let display_target = host_cfg
            .map(RemoteHostConfig::display_target)
            .unwrap_or_else(|| {
                let trimmed = entry.name.trim();
                if trimmed.is_empty() { host_id.to_string() } else { trimmed.to_string() }
            });
        let history_match = state
            .workspace_history
            .entries
            .iter()
            .find(|hist| hist.remote_host_id.as_deref() == Some(host_id));
        let target_addr = host_cfg.map(RemoteHostConfig::target_addr);
        let saved_manual = history_match
            .filter(|hist| hist.name_is_manual && !hist.name.trim().is_empty())
            .map(|hist| hist.name.clone())
            .or_else(|| {
                let trimmed = entry.name.trim();
                (!trimmed.is_empty()
                    && trimmed != display_target
                    && target_addr.as_deref() != Some(trimmed))
                .then(|| trimmed.to_string())
            });
        let name = saved_manual.clone().unwrap_or_else(|| display_target.clone());
        let mut ws = Workspace::single_remote(
            name,
            WorkspaceRemote {
                host_id: host_id.to_string(),
                display_target,
                scope_key: entry.path.clone(),
                host_available,
            },
        );
        ws.name_is_manual = saved_manual.is_some();
        ws.pty_active = false; // D1：启动懒连接，首次切入或被选为激活项时再置 true。
        restored.push(ws);
        if entry.is_active && saved_active_idx.is_none() {
            saved_active_idx = Some(restored.len() - 1);
        }
        continue;
    }

    // 原本地工作区恢复路径（is_dir + is_trusted_or_repo_trusted）完全不变
    ...
}
```

> 补充说明（`target_addr` 守卫与 DB 回写）：当主机早期未配置自定义 `name` 而写入过 `user@ip`（`target_addr`）时，`active_workspaces.rs` 与 `apply_workspace_history` 均排除 `trimmed == target_addr`，避免误判为手动别名并锁死自定义 `name` 同步；配置变更更新默认展示名时同步回写数据库。

**启动顺序核查（`src/event/mod.rs` / `src/main.rs`）**：
- `main.rs` 在调用 `persistence.load_workspace_history(&mut state)` 与 `persistence.restore_active_workspaces(&mut state)` 之前加载 `state.remote_config = config::remote::load_remote().unwrap_or_else(...)`；
- 进入 `event/mod.rs` 后仅静默检查 `if let Ok(latest) = load_remote() && latest != state.remote_config`，有变化时更新并调用 `sync_remote_workspaces_with_config(state)`，避免坏配置重复打印 warn 日志。

### 3.4 布局持久化与 `DeleteWorkspaceHistory` / `DeleteMissing` 防护

1. **`src/db/service/layout.rs`**：
   - `restore_workspace_layout` 与 `sync_layouts_filtered`、`restore_workspace_layout_for_path` 统一使用 `ws.persistence_key()` 替代 `ws.cwd`。
   - 恢复 Remote workspace 布局时，跳过恢复 `workspace_agent` 与 `worktree_path` 字段（D6：Remote 无本地 Agent）。
2. **`src/db/service/workspace.rs`**：
   - `workspace_index(state, path)` 改为匹配 `ws.persistence_key() == Some(path)`。
   - `DeleteWorkspaceHistory`（L184-261）：
     - `open_name` 查找匹配 `workspace.persistence_key() == Some(path.as_path())`。
     - L225 隐藏判断增加 `!is_remote_workspace_key(&path)` 守卫，绝不对 remote key 调 `path.join(".git").is_file()`。
     - L241 若为最后一条仍打开的 remote workspace，只重登记 trusted 行、不写 `workspace_hidden`。
     - 删除 remote workspace 时，可选：同现有本地工作区保持一致（不隐式删除 Todo 历史，Todo 仍在作用域列表显示为 `(closed)` 并允许在 Todo 面板手动移至 Global 或清空）。
3. **`src/app/update/workspace_history/delete.rs`（高危防误删！）**：
   - 原 `L51`：`.filter(|entry| !entry.exists && !entry.path.is_dir())` 会把所有有效 Remote 条目误杀！
   - 修正为：
     ```rust
     .filter(|entry| {
         if entry.is_remote() {
             !entry.exists
         } else {
             !entry.exists && !entry.path.is_dir()
         }
     })
     ```
   - 仅当某个 Remote 条目对应的主机确实已从 `config/remote.json` 删除（`!entry.exists`）时，`Delete missing` 才会包含它；有效 Remote 条目绝对安全。

---

## 4. 模块三设计：新建工作区双 Tab 模态弹窗（`NewWorkspace`）

### 4.1 视觉布局与几何（`src/ui/overlay/new_workspace.rs`）

常规高度（`shell.area.height >= 6`）复用 `widgets::modal::render` 绘制粗体标题与顶栏 Tab 条（风格完全对齐 `OpenClawTasksDialog` 与 `right_panel::paint_tabs`：`style::right_tab_active()` / `style::right_tab_hover()` / `style::muted()`，中间 `│` 分隔）；极短屏（`< 6` 行）自动降级为 `widgets::modal::render_plain` 跳过标题行。

#### Local Tab（宽度 56，高度 8）

```text
┌──────────────────────────────────────────────────────┐  y+0 边框
│ New workspace                                        │  y+1 粗体标题
│  Local │ Remote                                      │  y+2 Tab 条（Local 激活蓝底白字）
│                                                      │  y+3 呼吸空行
│ > /path/to/workspace                                 │  y+4 输入框（style::modal_input 底条）
│                                                      │  y+5 呼吸空行
│         ↵ create     ^c clear     esc cancel         │  y+6 胶囊按钮（二次确认态为 ↵ confirm）
└──────────────────────────────────────────────────────┘  y+7 边框
```

#### Remote Tab（宽度 56，高度动态 `entries.clamp(1, 5) * 2 + 9`，夹取 `11..=19`）

```text
┌──────────────────────────────────────────────────────┐  y+0 边框
│ New workspace                                        │  y+1 粗体标题
│  Local │ Remote                                      │  y+2 Tab 条（Remote 激活蓝底白字）
│                                                      │  y+3 呼吸空行
│ > search remote hosts                                │  y+4 搜索框（style::modal_input 底条）
│ ── remote hosts ──────────────────────────────────── │  y+5 分割线（muted_on_border）
│ ❯ win-box                                  (opened) ▐│  y+6 主机 1 第 1 行（display_target）
│   Windows · SSH · port 22                           ▐│  y+7 主机 1 第 2 行（可选 OS 前缀）
│   deploy@10.0.0.8:2222                              ▐│  y+8 主机 2 第 1 行
│   SSH · port 2222                                    │  y+9 主机 2 第 2 行
│                                                      │  y+10 底边留白（1 行呼吸区）
│         ↵ create     ^c clear     esc cancel         │  y+11 按钮行（选中已打开项显示 ↵ open）
└──────────────────────────────────────────────────────┘  y+12 底边框
```

> 窄高终端降级保护：与 `remote_connect.rs` 相同，按 `inner.height` 分级降级——高度不足 2 行不画按钮、不足 3 行不画分割线和列表，永不重叠输入框或 panic。

### 4.2 状态模型（`src/app/overlay/new_workspace.rs`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NewWorkspaceTab {
    #[default]
    Local,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkspaceRemoteRow {
    pub id: String,
    pub display_target: String,
    pub ip: String,
    pub port: u16,
    pub username: String,
    /// 当前 Active WS 列表中是否已存在该主机对应的远程工作区。
    pub opened: bool,
}

#[derive(Debug)]
pub struct NewWorkspace {
    pub tab: NewWorkspaceTab,
    pub tab_hover: Option<NewWorkspaceTab>,
    pub input: TextInput,
    pub remote_query: TextInput,
    pub remote_rows: Vec<NewWorkspaceRemoteRow>,
    /// 当前高亮在 `filtered_remote_indices()` 中的下标（0 基）。
    pub remote_selected: usize,
    pub remote_viewport: Option<usize>,
    pub remote_scroll_drag: Option<u16>,
    pub remote_last_click: Option<(usize, Instant)>,
}
```

关键方法：
- `NewWorkspace::new(settings: &RemoteSettings, opened_host_ids: &HashSet<String>) -> Self`：默认 `tab = NewWorkspaceTab::Local`，构建 `remote_rows`。
- `NewWorkspace::local_only() -> Self`（测试/无远程配置兜底便捷构造）。
- `refresh_remote_hosts(&mut self, settings: &RemoteSettings, opened_host_ids: &HashSet<String>)`：配置热重载时原地刷新，保留 `remote_query`、钳制 `remote_selected` 与 `remote_viewport`、清空拖拽与双击现场。
- `filtered_remote_indices(&self) -> Vec<usize>`：大小写不敏感匹配 `display_target` / `ip` / `username` / `port`（与 `RemoteConnectDialog::filtered_indices` 完全一致）。
- `selected_remote_host(&self) -> Option<&NewWorkspaceRemoteRow>`。
- `move_remote_selection(&mut self, delta: isize) -> bool`（循环移动并清空显式 `viewport`）。
- `select_remote(&mut self, filtered_index: usize) -> bool`、`scroll_remote_viewport`、`set_remote_viewport`、`clear_remote_query`。
- `switch_tab(&mut self, next: NewWorkspaceTab) -> bool`：切换 Tab 时清空当前输入框选区、拖拽与双击现场；**调用方同步复位 `state.workspace_history.new_workspace_confirming = false`**。

### 4.3 键盘与鼠标路由

1. **键盘路由（`src/input/mod.rs:495-504`）**：
   - 将 `OverlayKind::NewWorkspace` 从共享分支中独立出来：
     ```rust
     OverlayKind::NewWorkspace => match key.code {
         KeyCode::Esc => Some(OverlayKey::Esc),
         KeyCode::Enter => Some(OverlayKey::Enter),
         KeyCode::Tab | KeyCode::BackTab => Some(OverlayKey::Tab),
         KeyCode::Up => Some(OverlayKey::Up),
         KeyCode::Down => Some(OverlayKey::Down),
         _ => overlay_text_edit_key(key),
     },
     ```
2. **按键分派（`src/app/update/new_workspace.rs::apply_new_workspace_key`）**：
   - `OverlayKey::Esc` → 关闭浮层（若输入框有选区先清选区，沿用 `dialog.rs` 顶部规则）。
   - `OverlayKey::Tab` → 切换 `Local ↔ Remote`，并复位 `new_workspace_confirming = false`。
   - `OverlayKey::Left` / `OverlayKey::Right`：
     - 若当前活动输入框文本为空（`active_input.text().is_empty()`），`Left` 切 `Local`、`Right` 切 `Remote`；
     - 否则按正常单行文本光标左移/右移处理（绝不吞掉编辑导航）。
   - **`Local` Tab 下**：
     - `Enter` → `commit_new_local_workspace(state)`（原 `commit_new_workspace` 逻辑零改动）；
     - `Up` / `Down` → 忽略；
     - 其他编辑键（含 `Clear`）→ 复位 `new_workspace_confirming = false` 并作用于 `dialog.input`。
   - **`Remote` Tab 下**：
     - `Up` / `Down` → `move_remote_selection(-1 / 1)`；
     - `Enter` → `commit_new_remote_workspace(state)`：
       - 若 `selected_remote_host()` 为 `None` → 保持弹窗不动作；
       - 若当前在 History 模式（`workspace_history_mode(state)`）：若已在 Active 打开则切换并退出 History，否则在 Active 中创建并打开（直接满足"快捷打开"并同步记录进数据库与 History）——或者若用户是在 Active 列表点 `[+]`，直接调用 `create_remote_workspace(state, host_id)` 并关闭弹窗；
       - 若 `host_id` 已在 `state.workspaces` 中打开（D1）：直接 `switch_workspace(state, existing_idx)`、退出 History、关闭弹窗（不重复创建）！
     - `Clear` → `dialog.clear_remote_query()`；
     - 其他编辑键 → 作用于 `dialog.remote_query`，文本变化时 `normalize_remote_selection()`。
3. **粘贴与剪切（`src/app/update/dialog.rs`）**：
   - `Overlay::input()` / `input_mut()` 按 `dialog.tab` 返回 `input` 或 `remote_query`。
   - `apply_overlay_paste` 中 `path_dialog` 仅当 `Overlay::NewWorkspace(d) if d.tab == NewWorkspaceTab::Local` 时启用路径引号/转义规范化；`Remote` Tab 粘贴纯文本进搜索框并在变化后重置选中到 0。
4. **鼠标路由**：
   - `src/event/overlay/new_workspace.rs`：命中顺序 = 点外关闭 → Tab 点击（`new_workspace_tab_at`）→ Remote 列表行点击（单击选中，双击立即 `Enter` 创建/打开）→ 底部按钮点击（`Create`/`Clear`/`Cancel`）。
   - `src/event/overlay/mod.rs::overlay_input_rect`：`NewWorkspace` 返回对应新几何中的输入行矩形（位于 Tab 条 + 呼吸行之后）。
   - `src/event/mouse/press.rs`：按下清空 `Overlay::NewWorkspace(d) => d.remote_scroll_drag = None`。
   - `src/event/mouse/press/overlay_scrollbar.rs`、`drag/overlay.rs`、`wheel/overlay.rs`：在 `Remote` Tab 下接入滚动条点击/拖拽/释放与滚轮滚动（镜像 `RemoteConnect`）。
   - `src/event/mouse/hover.rs`：在浮层悬停分支内更新 `NewWorkspace.tab_hover`。

---

## 5. 模块四设计：左侧栏 WS 列表样式、菜单与排序

### 5.1 样式与文案常量

- `src/ui/style.rs`：
  ```rust
  /// 侧栏远程工作区（Remote workspace）图标与名称样式：
  /// 非加粗洋红，视觉上明确区别于本地白字工作区、青色 Git worktree 与红色失效项。
  pub fn workspace_remote() -> Style {
      Style::default().fg(Color::Magenta)
  }
  ```
- `src/ui/text/workspace.rs`（纳入 `src/ui/text/tests.rs` 单列宽断言）：
  ```rust
  /// 侧栏远程工作区图标（严格占 1 列宽，与 `•` 和 `▾`/`▸` 同列对齐）。
  pub const WORKSPACE_REMOTE_ICON: &str = "◈";
  /// 新建工作区弹窗 Tab 文案。
  pub const NEW_WORKSPACE_TAB_LOCAL: &str = "Local";
  pub const NEW_WORKSPACE_TAB_REMOTE: &str = "Remote";
  /// 远程工作区右侧底边框前缀（对应本地 `b:` / `wt:`）。
  pub const PROMPT_REMOTE_PREFIX: &str = "remote:";
  ```
- `src/ui/text/remote.rs`：
  ```rust
  pub const REMOTE_OPENED_TAG: &str = "(opened)";
  pub const BUTTON_OPEN: &str = " ↵ open ";
  pub const MENU_RECONNECT_REMOTE: &str = "Reconnect";
  pub const MENU_COPY_REMOTE_TARGET: &str = "Copy target";
  pub const PANE_REMOTE_CONNECTING_SUFFIX: &str = " (connecting…)";
  pub const PANE_REMOTE_DISCONNECTED_SUFFIX: &str = " (disconnected)";
  ```

### 5.2 Active 列表渲染（`src/ui/left_panel/mod.rs::workspace_items`）

在 `WorkspaceRowKind::Open { index, child, parent, .. }` 分支内：

```rust
let is_remote = workspace.is_remote();
let remote_style = if workspace.is_remote_available() {
    highlight.patch(style::workspace_remote())
} else {
    highlight.patch(style::error())
};
let content_style = if is_remote {
    remote_style
} else if *child {
    worktree_style
} else {
    item_style
};
let prefix_style = if is_remote {
    remote_style
} else if *parent {
    // ... 原逻辑 ...
} else if *child || (flat_item && !active) {
    highlight.patch(style::muted_on_border())
} else {
    item_style
};
let group_prefix = if is_remote {
    format!("{} ", text::WORKSPACE_REMOTE_ICON)
} else if *parent {
    // ... 原逻辑 ...
} else if *child {
    // ... 原逻辑 ...
} else {
    format!("{} ", text::WORKSPACE_ITEM_ICON)
};
```

- 激活态显示：`❯ ◈ root@192.168.1.10`（`❯ ` 用 `item_style`，`◈ root@192.168.1.10` 用洋红，失效态用红）。
- 悬停/拖拽：`highlight = style::selection()`，通过 `highlight.patch(style::workspace_remote())` 只叠深灰底色、保留洋红/红前景。
- 排序：因为 `workspace.git == None`，`workspace_rows()` 自动按普通顶层平铺行输出，`workspace_block(index)` 返回 `vec![index]`，自由拖拽排序和持久化 `SaveWorkspaceOrder` 天然生效！

### 5.3 History 列表渲染（`src/ui/left_panel/history.rs::paint_rows`）

- 当 `entry.is_remote()`：
  - 图标渲染 `◈ `（替代 `• `）；
  - 样式：`entry.exists` → `highlight.patch(style::workspace_remote())`，`!entry.exists` → `highlight.patch(style::error())`；
  - `prefix_style` 与 `item_style` 均取该远程样式，与 Active 列表观感 100% 一致。

### 5.4 工作区右键菜单（`src/app/update/menu/mod.rs::open_workspace_menu`）

- 对 Remote workspace：
  1. `MenuCommand::NewTerminal`（追加自动连该主机的远程标签）
  2. `MenuCommand::OpenPrompt`（展开并聚焦右侧 Prompt，不设置本地 `prompt_root`）
  3. `MenuCommand::CopyRemoteTarget`（优先从 `state.remote_config` 复制 `host.target_addr()` 即 `user@ip[:port]`，主机已删时回退 `remote.display_target`）
  4. `MenuCommand::RenameWorkspace`（重命名别名，写入 DB 并同步 Active + History）
  5. `MenuCommand::CloseWorkspace`（仅 `workspaces.len() > 1` 时显示，行内二次确认）
- 隐藏 `ShowGitWorktrees` / `HideGitWorktrees` / 本地 `CopyPath`；不调用 `request_git_refresh`。

---

## 6. 模块五设计：右侧栏 Prompt 与 Todo 的 Remote 作用域适配

### 6.1 Prompt 面板联动

1. **自动数据隔离（零新 SQL）**：
   - `workspace.repo_key()` 返回 `Some(Path("remote://<host_id>"))`。
   - 切换工作区时 `swap_display_prompt` 切换草稿与 `PromptPanel`，`Persistence::ensure_tree_loaded` 用 `repo_key()` 从 SQLite 加载该 Remote 专属的 `workspace_folder`、`workspace_prompt`、`workspace_prompt_page`。
   - 新建/重命名/移动/删除/自动保存 Prompt、分页、Recent 抽屉、Prompt↔Todo 绑定全部经 `prompt_key_for` 落到该 Remote workspace 的 `external_id`，与本地工作区完全隔离。
2. **本地磁盘专属功能干净降级**：
   - `workspace.cwd == None` → `sync_mention_root` 写入 `None` → 编辑器输入 `@` 不扫描本机目录；`open_prompt_for_workspace` 设 `state.prompt_root = None`。
   - **隐藏 `[refDir]` 工具栏按钮**：
     - `src/ui/right_panel/prompt/{frame,header,geometry,mod}.rs`、`src/ui/tooltip.rs` 与 `src/event/mouse/press.rs` 按 `show_ref_dir = !state.prompt_owner().is_remote()` 控制 `[refDir]` 渲染、悬停提示与点击命中（`prompt_toolbar_button_rect_with_options` 保持既有测试签名兼容）。
     - 当 `prompt_owner().is_remote()` 时，不绘制、不命中 `[refDir]`，且 `ensure_referenced_loaded` 对 remote 直接跳过。
3. **右栏底边框身份（`src/ui/right_panel/mod.rs` & `src/ui/text/workspace.rs`）**：
   - `workspace_identity_spans(identity, available)` 增加 `identity.remote` 分支：
     - 若 `identity.remote == Some(target)`：
       - 若 `identity.project == target`（未重命名）：显示 `remote:`（`border_label_prefix()` 淡青）+ ` ` + `target`（`border_label_value()` 暗灰），避免重复 `root@ip · remote: root@ip`；
       - 若 `identity.project != target`（用户改名为如 `lab-server`）：显示 `lab-server · remote: root@ip`，宽度不足先截断/降级为 `remote: root@ip` 或 `lab-server`。

### 6.2 Todo 面板联动

1. **自动切换作用域**：
   - `desired_workspace_scope(state)` 读取 `prompt_owner().repo_key()` → `TodoScope::Workspace(PathBuf::from("remote://<host_id>"))`。
   - `FollowWorkspace` 模式下点击左侧 Remote workspace，右侧 Todo 立即切到该远程主机的待办清单（含 7 日周带、顺延横幅、聚合组、优先级排序、持久化）。
2. **Todo 作用域列表（`ScopeList`）与移动弹窗（`MoveTodoDialog`）**：
   - `TodoScopeRow` 与 `MoveTodoTarget` 新增 `pub is_remote: bool`（通过 `scope.workspace_path().is_some_and(is_remote_workspace_key)` 自动派生）。
   - `workspace_scope_label(workspace)` 对 Remote 返回 `workspace.name`（自定义名或 `display_target`）。
   - `todo_scope_label(state, scope)` 对已关闭且已删历史的孤儿 `remote://<host_id>` 优先查 `state.remote_config.host(host_id).map(|h| h.display_target())`，找不到再回退 `host_id`（绝不展示丑陋的 `remote://...` 原始串）。
   - `src/ui/right_panel/todo/scope_list.rs` 与 `src/ui/overlay/move_todo.rs` 对 `is_remote == true` 的行以 `◈` + `style::workspace_remote()` 轻量区分。

---

## 7. 模块六设计：左侧 Agents 强制空态 + 主区安全 SSH 生命周期

### 7.1 左侧 Agents 强制空态（D6）

1. `src/app/state/compact.rs::agent_entries_for_workspace`：
   ```rust
   let Some(workspace) = self.workspaces.get(workspace_index) else {
       return Vec::new();
   };
   if workspace.is_remote() {
       return Vec::new();
   }
   ```
2. `src/app/state/sidebar_agents.rs::agent_entry_count`：若 `self.active_workspace().is_remote()` 直接返回 `0`。
3. `src/app/update/menu/agent.rs::open_agents_blank_menu` 与 `src/event/overlay/mod.rs`（L765）：若目标工作区是 Remote，直接早退不弹 `New agent` 菜单。
4. `src/event/session.rs`：`poll_process_cwds`、`poll_active_agents_with_tracker`、`flush_pending_agent_launches_at` 对 `state.pane_belongs_to_remote_workspace(id)` 显式跳过，避免未连上期间误报 `TOAST_AGENT_LAUNCH_FAILED`。

### 7.2 窗格远程状态机与绝不回落本机 shell（D1 + D6）

#### 状态定义（`src/app/state/pane.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneRemoteStatus {
    Connecting { connect_id: u64 },
    Connected,
    /// 远程工作区窗格的断开/失败终态：停留在远程壳中等待重连，绝不回落本机 shell。
    Disconnected { reason: Option<String> },
}
```

#### 状态转换全矩阵（Remote Workspace Pane vs Local Workspace Pane）

| 触发事件 | 本地工作区窗格（保持原逻辑） | 远程工作区窗格（新增保护逻辑） |
|---|---|---|
| **窗格新建 / 懒激活 (`reconcile_sessions_with_host`)** | 启动 `PtySession::spawn_with_host`（本机 shell） | **拦截不 spawn 本地 PTY**；若 `pane.remote.is_none()` 则推入 `Effect::ConnectRemoteHost { pane, host_id }`；若已是 `Connecting`/`Disconnected` 则跳过（防死循环） |
| **主机配置缺失 (`start_remote_connect`)** | Toast 警告，保留原本地终端 | 置 `pane.remote = Some(Disconnected { reason: Some(REMOTE_HOST_NOT_FOUND) })` + Warning Toast（不重试、不落本机） |
| **地址解析失败 (`start_remote_connect`)** | Danger Toast，保留原本地终端 | 置 `pane.remote = Some(Disconnected { reason: Some(reason) })` + Danger Toast |
| **SSH 握手失败 (`handle_remote_connect_failed`)** | 清 `Connecting` 为 `None`，保留原本地终端 + Danger Toast | 若未连其他主机，置 `pane.remote = Some(Disconnected { reason: Some(reason) })` + Danger Toast（绝不清为 `None`） |
| **TOFU 指纹冲突 (`handle_remote_connected`)** | kill 新会话、清 `Connecting` 为 `None` + Danger Toast | kill 新会话，若无旧连会话则置 `Disconnected { reason: Some(...) }` + Danger Toast |
| **SSH 会话成功 (`handle_remote_connected`)** | 替换旧会话，置 `Connected` + Toast | 替换旧会话，重建终端并同步实时尺寸，置 `Connected` + Toast |
| **远端 `exit` / 断网 (`handle_remote_session_exit`)** | `reset_pane_to_local_shell_state` + `reconcile`（回落本机 shell） | kill 会话，**保留终端最后屏幕内容**，置 `pane.remote.status = Disconnected { reason: None }` + Disconnected Toast，**绝不调 `reconcile`** |
| **右键 `Disconnect remote` (`disconnect_remote_pane`)** | 取消/kill，回落本机 shell（返回 `true` 触发 reconcile） | 取消/kill，置 `pane.remote.status = Disconnected { reason: None }` + Toast，**返回 `false`（不触发 reconcile）** |
| **右键 `Reconnect` (`MenuCommand::ReconnectRemote`)** | — | 推入 `Effect::ConnectRemoteHost { pane, host_id }`，由 `Disconnected` → `Connecting` → `Connected` |
| **`RestartPanePty`** | kill + 清 `remote` + reconcile 起本机 shell | kill + 清 `remote = None` + reconcile 自动重新发起 `ConnectRemoteHost` |

#### 窗格顶边框标题渲染（`src/ui/main_content/panes.rs`）

- `Connected`：`SSH <display_target>[ · <osc>]` — `SSH ` 用 `style::accent()`（青粗），其余用 `style::border_title()`。
- `Connecting`：`SSH <display_target> (connecting…)` — `SSH ` 用 `style::agent_warn()`（黄），其余用 `style::muted_on_border()`。
- `Disconnected`：`SSH <display_target> (disconnected)` — `SSH ` 用 `style::agent_fail()`（红），其余用 `style::muted_on_border()`。
- 三种远程状态下均隐藏右上角本地 Agent 路径标签（`display_cwd = None`）。

#### 远程工作区窗格右键菜单（`src/app/update/menu/mod.rs::open_pane_menu`）

当 `state.pane_belongs_to_remote_workspace(pane)` 为真：
- `SplitRight`
- `SplitDown`
- `OpenPrompt`
- 若 `pane.is_remote_disconnected()` 或 `pane.remote.is_none()`：`MenuCommand::ReconnectRemote`（`Reconnect`）
- `MenuCommand::RemoteTerminal`（允许切换到另一台主机）
- 若 `pane.is_remote_connected() || pane.is_remote_connecting()`：`MenuCommand::DisconnectRemote`（行内二次确认）
- `ClosePane`（仅多窗格时）
- **完全隐藏**：`SwitchToWorkspaceCwd`、`SyncWorkspaceToTerminalCwd`、`CopyPath`。

---

## 8. 边界条件、配置热重载与回归风险清单

### 8.1 `config/remote.json` 热重载联动

在 `src/event/inventory.rs`（`SettingsEvent::RemoteChanged`）与 `src/event/config_reload/mod.rs`（`reload_remote`）两条路径中统一补充：
1. 调用 `update::sync_remote_workspaces_with_config(state)`：
   - 更新全部已打开 Remote workspace 的 `remote.host_available` 与 `remote.display_target`（若 `!ws.name_is_manual` 且主机仍存在，同步更新 `ws.name = display_target`）；
   - 更新 `state.workspace_history.entries` 中全部 Remote 条目的 `exists`（存在为 true、已删为 false）与默认展示名。
2. 若当前打开着 `Overlay::NewWorkspace(dialog)`，调用 `dialog.refresh_remote_hosts(&state.remote_config, &opened_host_ids)`，列表实时刷新。

### 8.2 关键边界与不变量

1. **防重创建（D1）**：无论从 `NewWorkspace` Remote Tab 还是 History 列表打开，若 `state.find_remote_workspace_index(host_id)` 已有打开项，一律直接切换激活而不新建第二条。
2. **最后一个工作区关闭保护**：若整个应用只剩 1 个 Remote workspace，`CloseWorkspace` 菜单项隐藏（与本地工作区规则一致）；如果它被从 History 删除，`DeleteWorkspaceHistory` 保留库中记录而不让 `state.workspaces` 变空。
3. **启动 CWD 与 Remote 列表并存**：用户从本地目录 `/proj/a` 启动，上次 `workspace_open` 里有 `[local:/proj/a, remote://h1(active)]` → 启动后两条都默认展示在左侧 Active 列表，`/proj/a` 标 `*`，`remote://h1` 激活并自动连 SSH（若用户从新目录 `/proj/b` 启动，按现有逻辑追加并激活 `/proj/b`，`remote://h1` 仍默认显示在列表中且处于 `pty_active = false` 懒连接态，点一下秒连）。
4. **单次点击不误触发重复 SSH 握手**：`reconcile_sessions_with_host` 严格只在 `pane.remote.is_none()` 时推 `ConnectRemoteHost`，`start_remote_connect` 同步写入 `Connecting` / `Disconnected`，杜绝事件循环每帧重复发起 SSH。
5. **既有测试影响评估**：
   - `src/ui/overlay/dialog/tests.rs` 与 `src/ui/overlay/tests.rs` 中针对 `NewWorkspace` 固定 7 行几何的断言需要同步迁至 `src/ui/overlay/new_workspace/tests.rs` 并适配新 8 行（含 Tab 条）布局；
   - `src/ui/right_panel/tests.rs` 与 `src/ui/tests.rs` 中 `WorkspaceIdentity` 构造需补 `remote: None` 字段；
   - `src/db/workspace_active/tests.rs` 与 `src/db/service/active_workspaces/tests.rs` 中 `PersistedOpenWorkspace` 构造需补 `is_remote: false` 字段。

---

## 9. 验证与验收标准

1. **静态与格式校验**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 所有受影响生产文件 ≤ 1000 行，测试文件 ≤ 1500 行。
2. **自动化测试覆盖**（详见 `task.md`）：
   - DB 持久层：remote workspace CRUD、`workspace_open` 往返、启动恢复（存在主机/缺失主机/懒连接/去重）、布局往返（跳过 agent）、`DeleteMissing` 不误删有效 remote。
   - App/Input/Overlay 层：双 Tab 键盘与鼠标切换、`Local` 确认回归、`Remote` 搜索/选中/双击/滚动/防重切换、`remote_config` 热重载同步、Remote Prompt/Todo 作用域隔离、Left Agents 强制空态、菜单命令裁剪。
   - Event/SSH 安全层：`reconcile_sessions_with_host` 永不为 Remote 窗格 spawn 本地 PTY、首次激活自动推 `ConnectRemoteHost`、握手失败/TOFU 冲突/远端退出/手动断开全部落 `Disconnected` 绝不回落本机 shell、`Reconnect` 成功恢复。
   - UI 渲染层：Active/History `◈` + 非加粗洋红 + 失效标红、双 Tab 弹窗渲染、右栏底边框 `remote:`、隐藏 `[refDir]`、窗格顶边框 `Connected`/`Connecting`/`Disconnected` 三态渲染。
3. **人工实机确认清单（`cargo run`）**：
   - 点击 `[+]` 切到 `Remote` Tab，搜索并选中主机创建 Remote workspace；
   - 确认左侧以洋红 `◈` 显示，切换进出自动懒连 SSH、新建 Tab / Split 均连同主机；
   - 在右侧写 Prompt 与 Todo，切回本地工作区验证完全隔离、切回 Remote 立即还原；
   - 确认左侧 `Agents` 显示 `no agents running` 且右键不弹 `New agent`；
   - 远端敲 `exit` 或断网，确认不回落本机 shell、顶边框标红 `(disconnected)`、右键 `Reconnect` 可重连；
   - 退出并重启 `lx-tui`，确认已添加的 Remote workspace 默认恢复显示在左侧 WS 列表中，点击即可快捷打开。

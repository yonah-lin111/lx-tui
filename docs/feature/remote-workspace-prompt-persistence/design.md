# Remote Workspace 右侧 Prompt 持久化与记录修复设计

- 状态：**已完成（已合并至 `dev`）**
- 关联任务：`docs/feature/remote-workspace-prompt-persistence/task.md`
- 日期：2026-12-07
- 影响范围：
  - `src/app/update/prompt/{mod.rs,save.rs,draft.rs,menu.rs,items.rs,pages.rs,drag.rs,recent.rs,todo_bind.rs}`
  - `src/app/state/interaction.rs`
  - `src/app/update/chat/title.rs`、`src/app/update/agent_title.rs`
  - `src/db/{prompt_todo.rs,external_agents.rs}`、`src/db/service/active_workspaces.rs`（Review 补强：远程键保护与单工作区恢复返回值）
  - `src/app/update/prompt/tests.rs`、`src/app/update/prompt/tests/remote_persistence.rs`（新增单元测试子模块）
  - `src/db/service/tests/prompt_todo.rs`（补充真实更新路径端到端测试）
  - `tests/remote_windows_prompt_live.rs`（新增 `#[ignore]` Windows 远程主机实机联调测试）
  - 测试构造适配：`src/event/tests/cleanup.rs`、`src/app/update/agent_worktree/tests.rs`

---

## 0. 背景、现象与代码事实核验

### 0.1 问题现象

在左侧工作区列表（`ws`，无论从 `Active` 列表、`History` 列表还是 `[+]` → `Remote` Tab）打开远程工作区（Remote item）后，右侧 Prompt 面板（`src/ui/right_panel/prompt/`）出现以下异常：

1. **无法保存临时草稿（Temp prompt）**：在编辑器输入内容后，点击保存状态点或按 `Ctrl/Cmd+S` 打开 `Save prompt to folder` 选择器，输入名称并按 Enter / 点击 `[save]` **完全无响应**，浮层既不关闭也不入库。
2. **无法在树视图新建/管理 Prompt 与文件夹**：右键 `New prompt` / `New folder` / `Rename` / `Delete` 或拖拽移动节点后，确认弹窗关闭但**没有任何内容落库**，列表不变或仅在内存中假变更、切走重载即丢失。
3. **无法保存已入库 Prompt 正文与记录内容**：即使数据库中该远程工作区已有 Prompt 条目，在编辑器修改正文并触发 800ms 自动保存、手动点击保存圆点（`Ctrl/Cmd+S`）或切页/切工作区提交时，内容**直接丢失**，且 `Recent`（`[rec]`）记录不更新、多页操作（新建页 / Fork / 切页记忆 / 删页）、Prompt↔Todo 绑定落库及 `/title` 后台标题回写全部静默失效。

### 0.2 代码事实核验（基于 `codegraph`、`codebase-memory-mcp` 与三路只读检索）

1. **远程工作区的数据模型（`src/app/state/workspace.rs:329-389`）**：
   - `Workspace::single_remote(name, remote)` 明确设置 `cwd: None`、`git: None`、`remote: Some(WorkspaceRemote { host_id, display_target, scope_key: PathBuf::from("remote://<host_id>"), host_available })`。
   - `Workspace::persistence_key(&self) -> Option<&Path>`（`:364-369`）已统一抽象持久化键：远程返回 `remote.scope_key`，本地返回 `cwd`。
   - `Workspace::repo_key(&self) -> Option<&Path>`（`:381-389`）已统一抽象仓库/树作用域键：远程返回 `remote.scope_key`，本地 Git 返回 `git.repo_root`，本地非 Git 返回 `cwd`。
2. **DB 层与 `Persistence` 服务层均已原生支持 `remote://<host_id>`**：
   - `src/db/workspace.rs:27-77, 121-146`：`workspace_row_path` 对 `is_remote_workspace_key(path)` 短路跳过 `std::fs::canonicalize`，`ensure_workspace` 自动插入 `"type" = 'remote'`、`is_trusted = 1` 的工作区行，满足 `workspace_folder` 与 `workspace_prompt` 的外键约束。
   - `src/db/service/workspace.rs:323-385, 513-527`：`ensure_tree_loaded` / `reload_tree` 使用 `workspace.repo_key()`；`workspace_index` 使用 `workspace.persistence_key()`；`prompt_key_for` 经 `workspace_index` 再取 `repo_key()`。
   - `src/db/service.rs:347-601`：所有 Prompt 相关 `Effect` 执行器均通过 `prompt_key_for` 和 `workspace_index` 调度，已完整支持 `remote://<host_id>`。
3. **根因位于 `app::update` 层误读 `workspace.cwd`**：
   - `src/app/update/prompt/mod.rs:394-404` 定义的 `displayed_workspace_cwd` 与 `workspace_cwd` 直接读取 `workspace.cwd.clone()`；同时多个文件内还有直接的 `ws.cwd.clone()` 读取。
   - 远程工作区 `workspace.cwd` 恒为 `None`，导致 `src/app/update/prompt/`、`src/app/update/chat/title.rs`、`src/app/update/agent_title.rs` 共 **14 处**入口在发出 `Effect` 前直接早退（`None`）。
   - 更具迷惑性的是 `save_prompt_now`（`src/app/update/prompt/save.rs:252`）先调用 `state.prompt.mark_saved()` 再调用 `commit_editing_prompt(state)`：在远程工作区上点击保存圆点后，界面绿点亮起看似“已保存”，实则 `commit_prompt_buffer` 在 `:78-84` 处因 `cwd == None` 直接返回，既未更新内存 `page.content` 也未推送 `Effect::SavePromptContent`。
4. **为什么既有测试未能捕获该 Bug**：
   - `src/db/service/tests/prompt_todo.rs:423-487`（`remote_workspace_prompt_tree_and_draft_are_isolated_from_local_workspace`）是直接向 `state.effects` 手工 `push(Effect::SaveDraft { workspace: remote_key, ... })`，绕过了 `app::update::prompt` 层的 `save_draft` / `commit_prompt_buffer` 等入口。

---

## 1. Grill Me 已确认决策

| 编号 | 决策主题 | 确认结论 |
| --- | --- | --- |
| Q1 | 修复范围与存储位置 | 统一修复右侧 `Prompt` 面板在远程工作区下的**全部 14 处**持久化入口，将 `workspace.cwd` 切换为 `workspace.persistence_key()`（涵盖草稿保存、正文手动/自动保存与 `Recent` 记录更新、文件夹/条目 CRUD、多页增删/Fork/切页记忆、拖拽移动、Prompt↔Todo 绑定与状态回写、`/title` 后台标题回写）；数据继续存本机 SQLite，按 `remote://<host_id>` 隔离；`Docs` 与 `Todo` 不受影响、不写远端主机磁盘 |
| Q2 | 失效远程主机读写策略 | 当远程工作区对应的主机已从 `config/remote.json` 删除（`host_available == false`，从 History 重新打开、终端 `Disconnected`、侧栏标红）时，右侧 `Prompt` **保持可读写**（只要 `persistence_key()` 存在即允许编辑、保存、清理本机 SQLite 记录），与同面板 `Todo` 行为一致 |
| Q3 | Windows 远程主机实测与隔离策略 | 采用**方案 A**：除无网络可跑的单元测试与 DB 集成测试外，新增 `#[ignore]` 实机联调测试，运行时读取本机 `~/.lx-t-dev/config/remote.json` 中的 `windows-box`（`win-box`）配置，执行真实 SSH 建连 + 远程工作区创建 + Prompt 全量保存/编辑/分页/Recent/重启重载闭环，数据库严格使用独立临时 SQLite 文件并在测试结束清理，绝不写入 `~/.lx-t-dev/db/lx.db`，绝不将 IP/密码/指纹硬编码入库 |

---

## 2. 目标与非目标

### 2.1 目标

1. 在左侧 `ws` 打开任意远程工作区（新建、Active 切换、History 重开、含 `host_available == false` 失效态）后，右侧 `Prompt` 面板的全部编辑与持久化能力与本地工作区完全对齐：
   - 临时草稿通过 `SaveDraft` 正常升格为正式 Prompt 并入库；
   - 树视图新建文件夹、新建 Prompt、重命名、级联删除、拖拽移动容器均正常落库并刷新；
   - 正式条目正文的 800ms 自动保存、手动点击保存圆点、`Ctrl/Cmd+S`、切换页/树/工作区/退出提交均正常落库，并实时更新 `Recent`（`[rec]`）时间线；
   - 多页新建、Fork、切页记忆（`SetActivePage`）、删除页、启动/重载失效页修复均正常落库；
   - Prompt 页与 Todo 的绑定持久化（`SetPromptPageTodoBinding`）及 Todo 状态变更反向写回停泊/后台 Prompt 页均正常落库；
   - `/title` 后台生成模板块标题可准确追踪远程工作区（即使发生工作区拖拽重排）并落库回写。
2. 保持所有既有语义零回归：
   - 本地普通工作区、本地 Git 主仓与 linked worktree 共享树与回调工作区定位行为不变；
   - 无路径本地工作区（`cwd: None && remote: None`）仍返回 `None`、静默跳过持久化；
   - 不同远程主机（`remote://<host_a>` vs `remote://<host_b>`）及本地工作区之间 Prompt 树、草稿与 Recent 完全隔离。
3. 使用本机配置的 Windows 远程主机（`windows-box`）完成真实 SSH + 隔离 SQLite 端到端实测验证。

### 2.2 非目标

- **不做数据库 Schema 迁移**：沿用当前 `SCHEMA_VERSION = 48`，`workspace` / `workspace_folder` / `workspace_prompt` / `workspace_prompt_page` 均已兼容 `remote://<host_id>`。
- **不改动 UI 渲染与布局**：`src/ui/right_panel/prompt/` 无需改动（`[refDir]` 隐藏、底栏 `remote: <display_target>`、工具栏与抽屉渲染均已就绪）。
- **不向远端主机磁盘读写任何 Prompt 文件**：所有 Prompt 数据只存本机 SQLite。
- **不改动远程工作区对本地能力的既有屏蔽**：`[refDir]`、项目级本地 `/` 自定义命令、`/gitWorkTree` 保持禁用；用户级 `/` 命令与远端 SSH `@` 提及保持现状。
- **不改动 `Docs` 与 `Todo` 持久化实现**：两者均无此 Bug。

---

## 3. 根因深度分析与核心不变量

### 3.1 `Workspace` 三种键语义对比

`src/app/state/workspace.rs` 中 `Workspace` 暴露了三个路径相关读取方法，含义严格区分：

| 工作区形态 | `ws.cwd` | `ws.persistence_key()` | `ws.repo_key()` |
| --- | --- | --- | --- |
| 本地非 Git 目录 `/ws/a` | `Some("/ws/a")` | `Some("/ws/a")` | `Some("/ws/a")` |
| 本地 Git 主仓 `/repo` | `Some("/repo")` | `Some("/repo")` | `Some("/repo")` |
| 本地 Git linked worktree `/repo-wt`（主仓 `/repo`） | `Some("/repo-wt")` | `Some("/repo-wt")` | `Some("/repo")` |
| 远程工作区（在线，`windows-box`） | **`None`** | `Some("remote://windows-box")` | `Some("remote://windows-box")` |
| 远程工作区（失效，`host_available == false`） | **`None`** | `Some("remote://deleted-host")` | `Some("remote://deleted-host")` |
| 无路径占位工作区（测试/无目录） | `None` | `None` | `None` |

### 3.2 核心关键点：为什么 `Effect::*::workspace` 必须传 `persistence_key()` 而非 `repo_key()`

这是本次修复最关键的架构不变量。观察 `src/db/service/workspace.rs:513-527` 与 `src/db/service.rs:347-601` 的双步查找契约：

```rust
// src/db/service/workspace.rs:513-527
pub(super) fn workspace_index(state: &AppState, path: &Path) -> Option<usize> {
    state
        .workspaces
        .iter()
        .position(|workspace| workspace.persistence_key() == Some(path))
}

pub(super) fn prompt_key_for(state: &AppState, workspace: &Path) -> PathBuf {
    workspace_index(state, workspace)
        .and_then(|index| state.workspaces[index].repo_key())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workspace.to_path_buf())
}
```

- **写库与整树重载**使用 `key = prompt_key_for(state, &workspace)`：将 linked worktree 映射到 `repo_root`，让同一 Git 仓库的主仓与 worktree 共用同一棵 Prompt 树；对远程工作区直接映射到 `remote://<host_id>`。
- **操作后定位发起方工作区**使用 `workspace_index(state, &workspace)`：
  - `Effect::CreateFolder` → `update::select_prompt_folder(state, index, id)`
  - `Effect::CreatePrompt` → `update::select_prompt_item(state, index, id)`
  - `Effect::SaveDraft` → `update::finish_draft_save(state, index)` + `update::open_saved_draft(state, index, id, active)`
  - `Effect::CreatePage` → `update::open_created_page(state, index, id, page_id, &name)`
  - `Effect::DeletePage` → `update::rebind_after_page_delete(state, index, id)`

> **关键结论**：如果 `Effect::*::workspace` 错误地传入 `repo_key()`，在“主仓与 linked worktree 同时打开，用户在 worktree 中保存草稿或新建页”的场景下，`workspace_index` 会错误命中主仓索引，导致 `finish_draft_save` / `open_saved_draft` / `open_created_page` 作用在错误的工作区上！
> 传入 `persistence_key()` 则对全部六种工作区形态同时满足：
> - 本地（含 linked worktree）与改前**逐字节等价**；
> - 远程工作区得到 `remote://<host_id>`，精确命中 `workspace_index` 与 `prompt_key_for`；
> - 无路径工作区仍为 `None`。

### 3.3 全链路 14 处故障点清单

| # | 文件与位置 | 函数 | 当前错误读取 | 故障后果 |
| --- | --- | --- | --- | --- |
| 1 | `src/app/update/prompt/mod.rs:394-404` | `displayed_workspace_cwd` / `workspace_cwd` | `workspace.cwd.clone()` | 下游全部公共调用方拿到 `None` |
| 2 | `src/app/update/prompt/mod.rs:206-218` | `apply_prompt_tree` | `workspace.cwd.clone()` | 树重载时失效 `active_page_id` 的 DB 修复效应被丢弃 |
| 3 | `src/app/update/prompt/save.rs:78-84` | `commit_prompt_buffer` | `workspace.cwd.clone()` | 自动保存/手动保存/切页/切工作区/退出均直接 `return`，内存页与 DB 均不更新，`Recent` 不刷新；配合 `save_prompt_now` 提前 `mark_saved()` 造成“绿点假保存” |
| 4 | `src/app/update/prompt/draft.rs:135-137` | `commit_new_node` | `displayed_workspace_cwd(state)` | 弹窗已关闭但 `CreateFolder` / `CreatePrompt` 未发出 |
| 5 | `src/app/update/prompt/draft.rs:257-259` | `save_draft` | `workspace_cwd(state, workspace)` | `SaveDraft` 弹窗点 `[save]` / Enter 无反应、弹窗不关闭、草稿不入库 |
| 6 | `src/app/update/prompt/menu.rs:145-147` | `commit_prompt_rename` | `displayed_workspace_cwd(state)` | 重命名文件夹/条目直接早退，内存与 DB 均未改名 |
| 7 | `src/app/update/prompt/items.rs:52-62` | `edit_prompt_item` | `workspace.cwd.clone()` | 打开条目发现 `active_page` 越界修复时跳过 `SetActivePage` |
| 8 | `src/app/update/prompt/items.rs:155-165` | `open_prompt_item_page` | `workspace.cwd.clone()` | 跨模块跳转指定页（如 Todo → Open prompt）不持久化 `active_page_id` |
| 9 | `src/app/update/prompt/items.rs:390, 423` | `delete_prompt_item` / `delete_prompt_folder` | `workspace_cwd(state, workspace)` | 删除确认后静默早退，条目/文件夹无法删除 |
| 10 | `src/app/update/prompt/pages.rs:60, 184, 549, 681` | `select_prompt_page` / `open_new_page_with_content_and_binding` / `open_saved_draft` / `perform_delete_page` | `workspace_cwd` / `workspace.cwd.clone()` | 切页不记库；新建页/Fork 页返回 `false`；草稿升格后切多页不记库；删页**只删内存不删库**（重载复活） |
| 11 | `src/app/update/prompt/drag.rs:269-271` | `queue_move` | `workspace_cwd(state, workspace)` | 树拖拽移动条目/文件夹松手后静默取消 |
| 12 | `src/app/update/prompt/recent.rs:191, 204-210` | `open_prompt_page` | `workspace_state.cwd.clone()` | 从 `[rec]` 抽屉打开页后不持久化 `SetActivePage` |
| 13 | `src/app/update/prompt/todo_bind.rs:150, 420, 582` | `set_current_page_todo_binding` / `sync_all_bound_pages_from_todos` | `workspace_cwd` / `ws.cwd.clone()` | Prompt↔Todo 绑定只在内存生效不落库；Todo 改状态回写停泊/后台 Prompt 页只改内存不落库 |
| 14 | `src/app/state/interaction.rs:200` + `src/app/update/chat/title.rs:167-170, 345-358, 444-455` + `src/app/update/agent_title.rs:653-664` | `PendingPromptTitle` / `flush_prompt_title_action` / `resolve_target_workspace` / `update_background_page_title` / `is_pending_generated_placeholder` | `ws.cwd.clone()` / `ws.cwd.as_ref()` | `/title` 后台生成标题在远程工作区无法跨重排追踪目标，且后台回填只改内存不发 `SavePromptContent` |

### 3.4 修复后的完整数据流

```text
左侧 ws 打开 Remote Item（NewWorkspace Remote / Active 切换 / History 重开）
  └─> Workspace::single_remote { cwd: None, remote: Some(WorkspaceRemote { scope_key: "remote://<host_id>", .. }) }
        │
        ├─> Persistence::ensure_tree_loaded(state)
        │     └─> workspace.repo_key() == Some("remote://<host_id>")
        │     └─> db.list_folders / db.list_prompts("remote://<host_id>")
        │     └─> update::apply_prompt_tree(...)  [写入 PromptPanel.tree]
        │
        └─> 右侧 Prompt 任意写操作（SaveDraft / SavePromptContent / CreateFolder / CreatePrompt /
            Rename* / Delete* / Move* / CreatePage / DeletePage / SetActivePage /
            SetPromptPageTodoBinding / `/title` 后台回写）
              └─> workspace_persistence_key(state, ws) == Some("remote://<host_id>")
              └─> state.effects.push(Effect::* { workspace: "remote://<host_id>", .. })
                    └─> Persistence::pump(state)
                          ├─> key = prompt_key_for(state, "remote://<host_id>") -> "remote://<host_id>"
                          ├─> db.ensure_workspace("remote://<host_id>")  ["type"='remote', is_trusted=1]
                          ├─> 执行 SQLite 写入（workspace_folder / workspace_prompt / workspace_prompt_page）
                          ├─> reload_tree(state, "remote://<host_id>") 或 mark_prompt_page_persisted(...)
                          └─> workspace_index(state, "remote://<host_id>") -> 精确定位远程工作区执行 UI 回调
```

---

## 4. 详细改动设计与关键代码

### 4.1 统一工作区持久化键辅助函数（`src/app/update/prompt/mod.rs`）

1. 将 `displayed_workspace_cwd` / `workspace_cwd` 更名为语义准确的 `displayed_workspace_key` / `workspace_persistence_key`，内部改调 `workspace.persistence_key().map(Path::to_path_buf)`。
2. 同步将 `apply_prompt_tree`（`:206-218`）中直接读 `workspace.cwd.clone()` 改为 `workspace_persistence_key(state, workspace)`。

**关键代码（`src/app/update/prompt/mod.rs`）：**

```rust
// L206-218: apply_prompt_tree 中失效 active_page_id 修复
if let Some(workspace_key) = workspace_persistence_key(state, workspace) {
    for (id, page_id) in repairs {
        state.effects.push(Effect::SetActivePage {
            workspace: workspace_key.clone(),
            id,
            page_id,
        });
    }
}

// L393-404: 统一持久化键读取（本地取 cwd，远程取 remote://<host_id>，无路径为 None）
/// 显示中工作区的持久化键（本地为 cwd，远程为 `remote://<host_id>`）。
pub(super) fn displayed_workspace_key(state: &AppState) -> Option<std::path::PathBuf> {
    workspace_persistence_key(state, state.prompt_workspace())
}

/// 指定工作区的持久化键（本地为 cwd，远程为 `remote://<host_id>`）。
pub(super) fn workspace_persistence_key(
    state: &AppState,
    workspace: usize,
) -> Option<std::path::PathBuf> {
    state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.persistence_key().map(Path::to_path_buf))
}
```

### 4.2 正文提交与保存（`src/app/update/prompt/save.rs`）

`commit_prompt_buffer`（`:78-84`）由 `workspace.cwd.clone()` 改为 `super::workspace_persistence_key(state, workspace)`。

**关键代码（`src/app/update/prompt/save.rs:78-129`）：**

```rust
let Some(workspace_key) = super::workspace_persistence_key(state, workspace) else {
    return;
};
// ... 正常更新 page.content、page.touch(now)、刷新 recent 选中与高度、mark_page_pending ...
state.effects.push(Effect::SavePromptContent {
    workspace: workspace_key,
    id,
    page_id,
    content,
    prompt,
    revision,
});
```

> 说明：`save_prompt_now`（`:243-255`）保持现有乐观 `mark_saved()` 契约不变，避免破坏既有单测 `save_prompt_now_saves_item_and_opens_picker_for_temp`；对远程工作区而言 `workspace_key` 为 `Some("remote://<host_id>")`，`Effect::SavePromptContent` 必发并在落库后经 `mark_prompt_page_persisted` 确认或失败时弹 Danger Toast 并复位观察。

### 4.3 草稿升格与新建节点（`src/app/update/prompt/draft.rs`）

将导入与两处调用替换：
- `commit_new_node`（`:135`）：`let Some(workspace_key) = displayed_workspace_key(state) else { return; };` → 传入 `Effect::CreateFolder` / `Effect::CreatePrompt`。
- `save_draft`（`:257`）：`let Some(workspace_key) = workspace_persistence_key(state, workspace) else { return; };` → 传入 `Effect::SaveDraft`，随后正常执行 `state.overlay = None; clear_search_for(state, workspace);`。

**关键代码（`src/app/update/prompt/draft.rs:135-156, 256-292`）：**

```rust
// commit_new_node
let Some(workspace_key) = displayed_workspace_key(state) else {
    return;
};
match kind {
    NewNodeKind::Folder { parent_id } => {
        state.effects.push(Effect::CreateFolder {
            workspace: workspace_key,
            parent_id,
            name,
        });
    }
    NewNodeKind::Prompt { folder_id } => {
        clear_search_for(state, state.prompt_workspace());
        state.effects.push(Effect::CreatePrompt {
            workspace: workspace_key,
            folder_id,
            name,
        });
    }
    NewNodeKind::DocsFolder { .. } | NewNodeKind::DocsItem { .. } => {}
}

// save_draft
fn save_draft(state: &mut AppState, workspace: usize, folder_id: Option<i64>, name: String) {
    let Some(workspace_key) = workspace_persistence_key(state, workspace) else {
        return;
    };
    // ... 收集 TempPrompt pages ...
    state.effects.push(Effect::SaveDraft {
        workspace: workspace_key,
        folder_id,
        name,
        pages,
        active,
    });
    state.overlay = None;
    clear_search_for(state, workspace);
}
```

### 4.4 树节点重命名与删除（`src/app/update/prompt/menu.rs`、`items.rs`）

- `menu.rs:145`（`commit_prompt_rename`）：改用 `displayed_workspace_key(state)`，发出 `Effect::RenameFolder` / `Effect::RenamePrompt`。
- `items.rs:52-62`（`edit_prompt_item`）：改用 `workspace_persistence_key(state, workspace)` 发出越界修复 `Effect::SetActivePage`。
- `items.rs:155-165`（`open_prompt_item_page`）：改用 `workspace_persistence_key(state, workspace)` 发出切页 `Effect::SetActivePage`。
- `items.rs:390`（`delete_prompt_item`）与 `:423`（`delete_prompt_folder`）：改用 `workspace_persistence_key(state, workspace)` 发出 `Effect::DeletePrompt` / `Effect::DeleteFolder`。

### 4.5 多页增删/切页、Recent 抽屉与拖拽移动（`pages.rs`、`recent.rs`、`drag.rs`）

- `pages.rs:60`（`select_prompt_page`）：`workspace_persistence_key(state, workspace)` → `Effect::SetActivePage`。
- `pages.rs:184`（`open_new_page_with_content_and_binding`，同时承接 `New Page` 与 `Fork Page`）：`workspace_persistence_key(state, workspace)` → `Effect::CreatePage`。
- `pages.rs:542-573`（`open_saved_draft`）：直接取 `workspace.persistence_key().map(Path::to_path_buf)` → `Effect::SetActivePage`。
- `pages.rs:681`（`perform_delete_page`）：`workspace_persistence_key(state, workspace)` → `Effect::DeletePage`。
- `recent.rs:191, 204-210`（`open_prompt_page`）：`workspace_state.persistence_key().map(Path::to_path_buf)` → `Effect::SetActivePage`。
- `drag.rs:269`（`queue_move`）：`super::workspace_persistence_key(state, workspace)` → `Effect::MovePrompt` / `Effect::MoveFolder`。

### 4.6 Prompt↔Todo 绑定与状态双向回写（`src/app/update/prompt/todo_bind.rs`）

1. `set_current_page_todo_binding`（`:150, 176`）：将 `workspace_cwd(state, workspace)` 改为 `workspace_persistence_key(state, workspace)`，保证 `Effect::SetPromptPageTodoBinding` 正常发出。
2. `sync_all_bound_pages_from_todos`（`:420, 521` 停泊工作区活跃页、`:582, 651` 后台未打开页）：将两处 `ws.cwd.clone()` 改为 `ws.persistence_key().map(PathBuf::from)`，保证 Todo 状态变更同步回远程工作区 Prompt 页后立即落库。

**关键代码（`src/app/update/prompt/todo_bind.rs:416-423, 578-585`）：**

```rust
// 停泊/显示工作区扫描
(
    ws.prompt_panel.editing,
    active_page,
    ws.prompt_panel.mode,
    ws.persistence_key().map(PathBuf::from),
    ws.repo_key().map(PathBuf::from),
)

// 后台页扫描
let (scope, workspace_key, repo_key) = {
    let ws = &state.workspaces[w];
    (
        tree_scope(state, w),
        ws.persistence_key().map(PathBuf::from),
        ws.repo_key().map(PathBuf::from),
    )
};
```

### 4.7 `/title` 后台标题生成追踪与回写

1. `src/app/state/interaction.rs:198-207`：将 `PendingPromptTitle.workspace_cwd` 更名为 `workspace_key: Option<PathBuf>`，注释明确其为持久化键（本地 `cwd` 或远程 `remote://<host_id>`）。
2. `src/app/update/chat/title.rs`：
   - `flush_prompt_title_action`（`:167-170`）：读取 `ws.persistence_key().map(Path::to_path_buf)` 存入 `PendingPromptTitle.workspace_key`；
   - `resolve_target_workspace`（`:339-361`）：优先使用重映射后的 `pending.workspace_index`，并以 `ws.persistence_key() == Some(expected_key.as_path())` 匹配目标工作区；
   - `update_background_page_title`（`:385-470`）：当目标工作区处于停泊态时优先取停泊编辑器的 `(parked.editor.id(), parked.editor.revision())`，并读取 `ws.persistence_key().map(Path::to_path_buf)` 发出 `Effect::SavePromptContent`。
3. `src/app/update/agent_title.rs:653-667`（`is_pending_generated_placeholder`）：以 `pending.workspace_key.as_ref()` 对比 `ws.persistence_key() == Some(expected_key.as_path())`。
4. 同步更新两处既有测试的结构体字面量字段名：
   - `src/event/tests/cleanup.rs:221, 233`
   - `src/app/update/agent_worktree/tests.rs:798`

**关键代码（`src/app/update/chat/title.rs:339-361, 444-470`）：**

```rust
fn resolve_target_workspace(
    state: &AppState,
    workspace_index: usize,
    pending: Option<&PendingPromptTitle>,
) -> Option<usize> {
    let target_index = pending.map_or(workspace_index, |p| p.workspace_index);
    if let Some(pending) = pending
        && let Some(expected_key) = pending.workspace_key.as_ref()
    {
        if state
            .workspaces
            .get(target_index)
            .is_some_and(|ws| ws.persistence_key() == Some(expected_key.as_path()))
        {
            return Some(target_index);
        }
        return state
            .workspaces
            .iter()
            .position(|ws| ws.persistence_key() == Some(expected_key.as_path()));
    }
    (target_index < state.workspaces.len()).then_some(target_index)
}

// update_background_page_title
let Some(workspace_key) = state
    .workspaces
    .get(workspace_index)
    .and_then(|ws| ws.persistence_key().map(std::path::Path::to_path_buf))
else {
    return true;
};
if let Some(ws) = state.workspaces.get_mut(workspace_index) {
    ws.prompt_panel.mark_page_pending(id, saved_page_id);
}
state.effects.push(Effect::SavePromptContent {
    workspace: workspace_key,
    id,
    page_id: saved_page_id,
    content: updated_content,
    prompt: prompt_pane,
    revision,
});
```

---

## 5. 边界条件、失败模式与风险矩阵

| 场景 | 预期行为 | 保障机制 |
| --- | --- | --- |
| 在线远程工作区（`NewWorkspace` / `Active` / `History`） | 所有 Prompt CRUD、正文保存、分页、Recent、拖拽、Todo 绑定、`/title` 回写全部持久化到本机 SQLite `remote://<host_id>` | 14 处统一改用 `persistence_key()` + `Persistence` 既有远程支持 |
| 失效远程工作区（`host_available == false`） | 保持可读写，正常编辑/保存/删除本机 SQLite 中的旧 Prompt（已确认 Q2） | `WorkspaceRemote.scope_key` 仍为 `remote://<host_id>`，`persistence_key()` 返回 `Some(...)` |
| 无路径本地工作区（`cwd: None && remote: None`） | 仍静默跳过持久化，不污染 DB | `persistence_key()` 返回 `None`，与改前一致 |
| Git 主仓 + linked worktree 同时打开 | 在 linked worktree 中保存草稿/建页/删页，DB 落在主仓 `repo_root`，UI 回调仍精确命中该 worktree | `Effect::*::workspace` 传 `persistence_key()`（worktree `cwd`），而非 `repo_key()` |
| Prompt `[pin]` 钉住远程工作区后切到本地工作区 | 编辑与保存继续归属被钉住的远程工作区，绝不串写到本地工作区 | `displayed_workspace_key` 与 `state.prompt_workspace()` 读取 `prompt_pinned` |
| 远程工作区关闭后再从 History 重新打开 / 应用重启 | 原保存的文件夹、Prompt 条目、多页正文、`active_page_id`、`Recent` 顺序与 Todo 绑定完整恢复 | `restore_active_workspaces` / `open_remote_workspace_from_history` + `ensure_tree_loaded` 按 `remote://<host_id>` 重载 |
| DB 不可用或写入失败 | 走既有降级逻辑：`SavePromptContent` 弹 `Danger` Toast + `reset_prompt_autosave` 等待重试；`Move*` 弹 Toast 并以 DB 真值重载；不 panic | `Persistence::with_db` / `db_result` 保持不变 |
| 本地工作区向远端写入风险 | 绝不触碰远端磁盘 | 全部写入仅经本地 `rusqlite` `Database`，不调用任何 SSH 写命令 |

---

## 6. 测试与验证策略

严格遵循 `docs/standards/code-writing-standards.md` 的 TDD 要求（**先补复现测试看失败，再改生产代码**）与测试文件拆分规范（`src/app/update/prompt/tests.rs` 已有 2942 行，严禁继续往根文件堆积）：

### 6.1 单元测试子模块（无网络、确定性）

新建 **`src/app/update/prompt/tests/remote_persistence.rs`**（在 `src/app/update/prompt/tests.rs` 中添加 `mod remote_persistence;`），覆盖：

1. `remote_workspace_save_draft_and_create_nodes_emit_remote_key_effects`：验证 `save_draft`（关闭浮层 + 发出 `Effect::SaveDraft { workspace: "remote://windows-box", .. }`）、`commit_new_node`（Folder & Prompt）。
2. `remote_workspace_commit_prompt_buffer_and_autosave_emit_save_content_and_touch_recent`：验证 `commit_prompt_buffer` / `save_prompt_now` / 800ms autosave 更新内存正文、`page.updated_at`（驱动 `Recent`）、`pending_saves` 与 `Effect::SavePromptContent`。
3. `remote_workspace_rename_delete_move_and_page_mutations_emit_effects`：验证 `commit_prompt_rename`、`delete_prompt_item`、`delete_prompt_folder`、`open_new_page_with_content_and_binding`（含 Fork）、`select_prompt_page`、`perform_delete_page`、`open_prompt_page`（Recent）、`queue_move`（条目 `MovePrompt` 与文件夹 `MoveFolder` 拖拽移动）、`apply_prompt_tree` 失效页修复。
4. `remote_workspace_todo_binding_and_background_sync_emit_effects`：验证 `set_current_page_todo_binding` 发出 `Effect::SetPromptPageTodoBinding`，且 `sync_all_bound_pages_from_todos` 在停泊/后台远程工作区发出 `Effect::SavePromptContent`。
5. `remote_workspace_background_title_generation_tracks_reorder_and_persists`：验证远程工作区 `/title` 后台生成后即使工作区发生位置移动，仍能经 `workspace_key` 定位目标并发出 `Effect::SavePromptContent`。
6. `remote_workspace_parked_background_title_uses_parked_editor_and_handles_failure`：验证后台停泊态 `/title` 失败回退恢复原标题、携带停泊编辑器 `id`/`revision` 发出 `SavePromptContent`，并在 `mark_prompt_page_persisted` 后正确确认保存。
7. `unavailable_remote_workspace_remains_writable_and_pathless_local_remains_noop`：验证 `host_available == false` 的远程工作区仍正常发出持久化 `Effect`（Q2），而 `cwd: None && remote: None` 的本地占位工作区仍静默不发 `Effect`。

### 6.2 DB 持久化端到端集成测试（无网络、内存/临时 SQLite）

在 **`src/db/service/tests/prompt_todo.rs`** 新增真实更新路径端到端测试（不手工构造 `Effect`，全部驱动真实 `app::update::*` + `Persistence::pump`）：

1. `remote_workspace_full_prompt_lifecycle_via_update_layer_persists_and_reloads`：
   - 经 `update::create_remote_workspace` 打开远程工作区 → `Persistence::pump`；
   - 在 Temp 编辑器输入正文 → `save_prompt_now` 打开 `SaveDraft` → 改名确认 `commit_save_draft` → `pump` → 确认草稿升格入库、Temp 移除、编辑器绑定新条目；
   - 继续编辑正文 → 触发 `save_prompt_now` / `commit_editing_prompt` → `pump` → 校验 DB 与 `recent_page_rows`；
   - 新建页（`open_new_page`）、切页（`select_prompt_page`）、新建文件夹 + 拖拽移动（`MovePrompt`）、重命名、Todo 绑定（`set_current_page_todo_binding`）、删页（`perform_delete_page`）全部经 `pump` 落库；
   - 重建全新 `AppState` 模拟重启（`open_remote_workspace_from_history` / `restore_active_workspaces` + `pump`），断言文件夹、条目、多页正文、当前激活页、Recent 顺序、Todo 绑定与本地工作区完全隔离且 100% 恢复。
2. `unavailable_remote_workspace_from_history_can_edit_and_persist_prompts`：
   - 模拟主机从 `remote_config` 移除后从 History 重开（`host_available == false`），验证仍能保存、编辑、删除 Prompt 并在重载后持久生效。

### 6.3 Windows 远程主机实机联调测试（`#[ignore]` + 临时隔离 SQLite）

新建 **`tests/remote_windows_prompt_live.rs`**，标记 `#[ignore = "requires local ~/.lx-t-dev/config/remote.json windows-box host"]`，执行方式：

```bash
cargo test --test remote_windows_prompt_live -- --ignored --nocapture
```

**关键设计要点**：
- 运行时从 `~/.lx-t-dev/config/remote.json`（或 `LX_TUI_LIVE_REMOTE_CONFIG` 覆盖）读取 `id == "windows-box"` 的主机配置；仓库代码中**零硬编码 IP、用户名、密码或主机指纹**。
- 使用 `std::env::temp_dir()` 下唯一命名的临时 SQLite 文件（测试结束通过 RAII guard 自动删除，绝不接触 `~/.lx-t-dev/db/lx.db`）。
- 步骤：
  1. 解析 `windows-box` 地址并调用真实 `lx_tui::remote::connect_ssh(target, 1, |_event| {})` 建立 SSH 2.0 连接，验证认证、TOFU 指纹匹配与 Windows shell/exec 通道连通（校验 `session.exec_handle().is_some()` 并调用 6 参 `scan_remote_dir(&exec_handle, host.os, outcome.session.windows_shell(), None, "", 1)` 验证 `!scan.entries.is_empty()`，随后调用 `outcome.session.kill()` 关闭会话）；
  2. 将该 `RemoteSettings` 注入 `AppState`，经 `update::create_remote_workspace(&mut state, "windows-box")` 与 `Persistence::with_database_at(Database::open(temp_db.path())?, temp_db.path().to_path_buf())` 完整执行：
     - Temp 编写内容 → `SaveDraft` 保存为正式 Prompt；
     - 修改正文 → 手动保存（`save_prompt_now`）→ 验证 `recent_page_rows`；
     - 新建页（`open_new_page`）→ 编辑提交（`commit_editing_prompt`）→ 重命名（`commit_prompt_rename`）；
     - 模拟进程重启（重新打开同一临时 SQLite 文件 + `restore_active_workspaces` + `switch_workspace` + `pump`），逐字段断言全部 Prompt 与记录内容完好恢复。

---

## 7. 验收标准与回滚方案

### 7.1 验收标准

1. **离线自动化回归全绿**：
   - `cargo fmt --check` 通过；
   - `cargo clippy --all-targets -- -D warnings` 零警告；
   - `cargo test` 全量通过（含新增的 `remote_persistence` 单元测试与 `prompt_todo` 真实更新路径端到端测试）。
2. **Windows 远程主机实机联调通过**：
   - `cargo test --test remote_windows_prompt_live -- --ignored --nocapture` 真实连接 `windows-box` 并通过全部断言，临时 SQLite 自动清理，`~/.lx-t-dev/db/lx.db` 未被改动。
3. **人工 TUI 验收（由用户执行 `cargo run`）**：
   - 左侧打开配置好的 Windows 远程工作区（`id == "windows-box"`，如显示名 `win-box`）后，右侧 `Prompt` 新建草稿保存、编辑自动保存、查看 `[rec]` 最近记录、建文件夹/分页/拖拽/重启恢复均正常工作。

### 7.2 回滚方案

- 本次改动不涉及数据库 Schema 迁移、不改动配置文件格式、不引入新依赖，纯 `app/update` 与测试层改动。
- 若发现异常，直接回退对应提交即可零损恢复，无需任何数据库迁移回滚操作。

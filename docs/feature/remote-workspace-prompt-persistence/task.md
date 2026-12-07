# Remote Workspace 右侧 Prompt 持久化与记录修复实施任务

- 状态：**已完成（已合并至 `dev`）**
- 关联设计：`docs/feature/remote-workspace-prompt-persistence/design.md`
- 日期：2026-12-07

---

## 1. 需求与边界确认（Grill Me 已完成）

- [x] **问题 1（修复范围与存储位置）**：统一将右侧 `Prompt` 全部 14 处误读 `workspace.cwd` 的持久化入口切换为 `workspace.persistence_key()`（涵盖草稿保存、正文自动/手动保存与 `Recent` 记录更新、文件夹/条目 CRUD、多页增删/Fork/切页记忆、树拖拽移动、Prompt↔Todo 绑定与状态回写、`/title` 后台标题回写）；数据继续存本机 SQLite 按 `remote://<host_id>` 隔离，不写远端磁盘，`Docs`/`Todo` 保持不变。
- [x] **问题 2（失效远程主机读写策略）**：主机配置已从 `config/remote.json` 删除（`host_available == false`）的历史远程工作区重新打开后，右侧 `Prompt` 保持可读写（只要 `persistence_key()` 为 `Some` 即允许编辑、保存、删除本机 SQLite 记录），与 `Todo` 一致。
- [x] **问题 3（Windows 远程主机实测方案）**：方案 A —— 离线单测 + DB 集成测试覆盖全部 14 处链路，并新增 `#[ignore]` 实机联调集成测试 `tests/remote_windows_prompt_live.rs`，运行时读取本机 `~/.lx-t-dev/config/remote.json` 中的 `windows-box` 执行真实 SSH 建连 + 独立临时 SQLite 完整 Prompt 保存/重载/重启闭环，自动清理临时库，绝不污染 `~/.lx-t-dev/db/lx.db` 且不硬编码任何凭据。

---

## 2. 实施步骤拆解

> 严格执行 TDD：**先完成 Task 0 补齐复现测试并确认红灯**，再执行 Task 1~5 修复生产代码，最后执行 Task 6~7 验证。

### Task 0：先补复现测试（TDD 红灯）

**文件：**
- `src/app/update/prompt/tests.rs`（新增 `mod remote_persistence;` 声明）
- `src/app/update/prompt/tests/remote_persistence.rs`（新建独立测试子模块，控制在 1000 行规范上限内）

- [x] **0.1** 新建辅助函数 `remote_demo_state(host_id: &str, host_available: bool) -> (AppState, PathBuf)`，基于 `Workspace::single_remote` 构造远程工作区（确保 `cwd == None`、`persistence_key() == Some("remote://<host_id>")`）并挂载到 `AppState`。
- [x] **0.2** 编写以下复现用例并运行 `cargo test remote_persistence` 验证在修复前**确定失败**：
  1. `remote_workspace_save_draft_and_create_nodes_emit_remote_key_effects`
     - 验证 `save_prompt_now` → `commit_save_draft` 关闭 `Overlay::SaveDraft` 并发出 `Effect::SaveDraft { workspace: "remote://windows-box", .. }`；
     - 验证 `commit_new_node` 对 `NewNodeKind::Folder` 与 `NewNodeKind::Prompt` 发出对应 `Effect::CreateFolder` / `Effect::CreatePrompt`。
  2. `remote_workspace_commit_prompt_buffer_and_autosave_emit_save_content_and_touch_recent`
     - 载入已保存条目后修改正文，分别验证 `commit_editing_prompt`、`save_prompt_now` 与 800ms autosave（`tick`）更新 `page.content`、`page.updated_at`（驱动 `recent_page_rows`）、`pending_saves` 并推送 `Effect::SavePromptContent { workspace: "remote://windows-box", .. }`。
  3. `remote_workspace_rename_delete_move_and_page_mutations_emit_effects`
     - 验证 `commit_prompt_rename`（Folder + Item）发出 `Effect::RenameFolder` / `Effect::RenamePrompt`；
     - 验证 `delete_prompt_item` / `delete_prompt_folder` 发出 `Effect::DeletePrompt` / `Effect::DeleteFolder`；
     - 验证 `open_new_page_with_content_and_binding`（含 Fork）、`select_prompt_page`、`open_saved_draft`、`perform_delete_page`、`open_prompt_page`（Recent 抽屉）、`open_prompt_item_page`、`edit_prompt_item`（越界页修复）、`apply_prompt_tree`（越界页修复）均发出携带 `remote://windows-box` 的对应 `Effect`；
     - 验证 `queue_move`（经拖拽状态机落点释放）发出 `Effect::MovePrompt` / `Effect::MoveFolder`。
  4. `remote_workspace_todo_binding_and_background_sync_emit_effects`
     - 验证 `set_current_page_todo_binding` 发出 `Effect::SetPromptPageTodoBinding { workspace: "remote://windows-box", .. }`；
     - 验证 Todo 状态变更调用 `sync_all_bound_pages_from_todos` 时，处于停泊与后台态的远程工作区均发出 `Effect::SavePromptContent { workspace: "remote://windows-box", .. }`。
  5. `remote_workspace_background_title_generation_tracks_reorder_and_persists`
     - 在远程工作区触发 `/title` 生成占位符后将本地工作区插入 index 0 模拟工作区索引重排，再回调 `on_prompt_block_title_generated`，断言能准确命中并推送 `Effect::SavePromptContent { workspace: "remote://windows-box", .. }`。
  6. `remote_workspace_parked_background_title_uses_parked_editor_and_handles_failure`（Review P1-1/P2-3 补强）
     - 验证远程工作区切入停泊态后 `/title` 失败回退恢复原标题、携带停泊编辑器 `id`/`revision` 发出 `SavePromptContent`，并在 `mark_prompt_page_persisted` 后正确确认保存。
  7. `unavailable_remote_workspace_remains_writable_and_pathless_local_remains_noop`
     - 断言 `host_available == false` 的远程工作区仍能正常发出 `SaveDraft` / `SavePromptContent`；
     - 断言本地无路径工作区（`cwd: None, remote: None`）仍静默不发任何持久化 `Effect`。

---

### Task 1：统一 Prompt 更新层工作区持久化键辅助函数

**文件：** `src/app/update/prompt/mod.rs`

- [x] **1.1** 将 `displayed_workspace_cwd` / `workspace_cwd`（L394-404）重命名并改写为 `displayed_workspace_key` / `workspace_persistence_key`，底层调用 `workspace.persistence_key().map(Path::to_path_buf)`。
- [x] **1.2** 修改 `apply_prompt_tree`（L206-218），将直接读取 `workspace.cwd.clone()` 改为 `workspace_persistence_key(state, workspace)`。

**关键代码：**

```rust
// src/app/update/prompt/mod.rs
if let Some(workspace_key) = workspace_persistence_key(state, workspace) {
    for (id, page_id) in repairs {
        state.effects.push(Effect::SetActivePage {
            workspace: workspace_key.clone(),
            id,
            page_id,
        });
    }
}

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

---

### Task 2：修复正文保存、草稿升格、新建与重命名入口

**文件：**
- `src/app/update/prompt/save.rs`
- `src/app/update/prompt/draft.rs`
- `src/app/update/prompt/menu.rs`

- [x] **2.1** `src/app/update/prompt/save.rs:78-84, 121-128`：
  - 将 `commit_prompt_buffer` 中的 `state.workspaces.get(workspace).and_then(|workspace| workspace.cwd.clone())` 改为 `super::workspace_persistence_key(state, workspace)`，传给 `Effect::SavePromptContent.workspace`。
- [x] **2.2** `src/app/update/prompt/draft.rs:10, 135-156, 256-292`：
  - 更新导入 `displayed_workspace_key, workspace_persistence_key`；
  - `commit_new_node` 改用 `displayed_workspace_key(state)`；
  - `save_draft` 改用 `workspace_persistence_key(state, workspace)`。
- [x] **2.3** `src/app/update/prompt/menu.rs:9, 145-178`：
  - 更新导入 `displayed_workspace_key`；
  - `commit_prompt_rename` 改用 `displayed_workspace_key(state)`。

**关键代码：**

```rust
// src/app/update/prompt/save.rs
let Some(workspace_key) = super::workspace_persistence_key(state, workspace) else {
    return;
};
// ...
state.effects.push(Effect::SavePromptContent {
    workspace: workspace_key,
    id,
    page_id,
    content,
    prompt,
    revision,
});
```

---

### Task 3：修复条目/文件夹删除、分页、Recent 抽屉与拖拽移动入口

**文件：**
- `src/app/update/prompt/items.rs`
- `src/app/update/prompt/pages.rs`
- `src/app/update/prompt/recent.rs`
- `src/app/update/prompt/drag.rs`

- [x] **3.1** `src/app/update/prompt/items.rs`：
  - 导入改用 `workspace_persistence_key`；
  - `edit_prompt_item`（L52-62）改用 `workspace_persistence_key(state, workspace)`；
  - `open_prompt_item_page`（L155-165）改用 `workspace_persistence_key(state, workspace)`；
  - `delete_prompt_item`（L390）与 `delete_prompt_folder`（L423）改用 `workspace_persistence_key(state, workspace)`。
- [x] **3.2** `src/app/update/prompt/pages.rs`：
  - 导入改用 `workspace_persistence_key`；
  - `select_prompt_page`（L60）、`open_new_page_with_content_and_binding`（L184）、`perform_delete_page`（L681）改用 `workspace_persistence_key(state, workspace)`；
  - `open_saved_draft`（L542-573）将 `workspace.cwd.clone()` 改为 `workspace.persistence_key().map(std::path::Path::to_path_buf)`。
- [x] **3.3** `src/app/update/prompt/recent.rs`：
  - `open_prompt_page`（L191, L204-210）将 `workspace_state.cwd.clone()` 改为 `workspace_state.persistence_key().map(std::path::Path::to_path_buf)`。
- [x] **3.4** `src/app/update/prompt/drag.rs`：
  - `queue_move`（L269-284）将 `super::workspace_cwd(state, workspace)` 改为 `super::workspace_persistence_key(state, workspace)`。

**关键代码：**

```rust
// src/app/update/prompt/pages.rs:542-556 (open_saved_draft)
let Some((page, workspace_key)) = state
    .workspaces
    .get(workspace)
    .and_then(|workspace| {
        workspace.prompt_panel.tree.item(item_id).map(|item| {
            (
                item.pages.get(active).map(|page| page.id),
                workspace.persistence_key().map(std::path::Path::to_path_buf),
            )
        })
    })
    .and_then(|(page, workspace_key)| page.map(|page| (page, workspace_key)))
else {
    return false;
};

// src/app/update/prompt/recent.rs:191 (open_prompt_page)
let workspace_key = workspace_state
    .persistence_key()
    .map(std::path::Path::to_path_buf);
```

---

### Task 4：修复 Prompt↔Todo 绑定持久化与双向同步回写

**文件：** `src/app/update/prompt/todo_bind.rs`

- [x] **4.1** 更新导入 `workspace_persistence_key`（L23）。
- [x] **4.2** `set_current_page_todo_binding`（L150, L176）：`let workspace_key = workspace_persistence_key(state, workspace);` 并传给 `Effect::SetPromptPageTodoBinding.workspace`。
- [x] **4.3** `sync_all_bound_pages_from_todos`（L420, L521 停泊工作区；L582, L651 后台未打开页）：将两处 `ws.cwd.clone()` 替换为 `ws.persistence_key().map(PathBuf::from)`。

**关键代码：**

```rust
// src/app/update/prompt/todo_bind.rs:149-185
let workspace = state.prompt_workspace();
let workspace_key = workspace_persistence_key(state, workspace);
// ...
if let PromptPageId::Saved(page_id) = page.id
    && let Some(workspace_path) = workspace_key
{
    saved_binding = Some((prompt_id, page_id));
    state.effects.push(Effect::SetPromptPageTodoBinding {
        workspace: workspace_path,
        prompt_id,
        page_id,
        binding: binding.clone(),
    });
}
```

---

### Task 5：修复 `/title` 后台标题生成追踪与回写

**文件：**
- `src/app/state/interaction.rs`
- `src/app/update/chat/title.rs`
- `src/app/update/agent_title.rs`
- `src/event/tests/cleanup.rs`（字段名适配）
- `src/app/update/agent_worktree/tests.rs`（字段名适配）

- [x] **5.1** `src/app/state/interaction.rs:198-206`：将 `PendingPromptTitle.workspace_cwd` 改为 `pub workspace_key: Option<PathBuf>`，更新注释说明其为持久化键（本地 `cwd` 或远程 `remote://<host_id>`）。
- [x] **5.2** `src/app/update/chat/title.rs`：
  - `flush_prompt_title_action`（L167-170, L196, L217）：读取 `ws.persistence_key().map(std::path::Path::to_path_buf)`；
  - `resolve_target_workspace`（L345-358）：按 `ws.persistence_key() == Some(expected_key.as_path())` 匹配；
  - `update_background_page_title`（L444-461）：读取 `ws.persistence_key().map(std::path::Path::to_path_buf)` 推送 `Effect::SavePromptContent`。
- [x] **5.3** `src/app/update/agent_title.rs:653-667`：`is_pending_generated_placeholder` 改用 `pending.workspace_key.as_ref()` 对比 `ws.persistence_key() == Some(expected_key.as_path())`。
- [x] **5.4** 适配两处测试文件结构体字面量：`src/event/tests/cleanup.rs:221, 233` 与 `src/app/update/agent_worktree/tests.rs:798`。

---

### Task 6：补充 DB 真实路径端到端测试 & Windows 远程主机实机联调测试

**文件：**
- `src/db/service/tests/prompt_todo.rs`
- `tests/remote_windows_prompt_live.rs`（新建 `#[ignore]` 集成测试）

- [x] **6.1** 在 `src/db/service/tests/prompt_todo.rs` 新增 2 个端到端集成测试（带 RAII `TempDbDirGuard` 清理临时目录及 WAL/SHM）：
  - `remote_workspace_full_prompt_lifecycle_via_update_layer_persists_and_reloads`：全程通过 `update::create_remote_workspace`、`save_prompt_now`、`commit_save_draft`、`commit_editing_prompt`、`open_new_page`、`select_prompt_page`、`commit_new_node`、`commit_prompt_rename`、`queue_move`、`set_current_page_todo_binding`、`perform_delete_page` 与 `Persistence::pump` 完成真实落库，并在重建 `AppState` + `restore_active_workspaces` + `load_todos` + `switch_workspace` + `pump` 后校验全部数据（含 `recent_page_rows`、多页正文、active page、Todo 绑定与本地隔离）完整恢复。
  - `unavailable_remote_workspace_from_history_can_edit_and_persist_prompts`：验证 `host_available == false` 远程工作区可读写并持久化。
- [x] **6.2** 新建 `tests/remote_windows_prompt_live.rs`（标记 `#[ignore]`）：
  - 运行时从 `~/.lx-t-dev/config/remote.json` 读取 `windows-box` 配置（不硬编码凭据）；
  - 真实调用 `lx_tui::remote::connect_ssh` 建立到 Windows 主机的 SSH 连接、校验 `exec_handle` 与 `scan_remote_dir` 连通性并调用 `kill()` 关闭；
  - 使用独立临时 SQLite 文件（RAII `TempDbGuard` 测完清理，绝不碰 `~/.lx-t-dev/db/lx.db`）运行真实 `create_remote_workspace("windows-box")` + 右侧 Prompt 草稿保存、正文编辑落库、分页、重命名、Recent、重启重载全链路断言。

**关键代码骨架（`tests/remote_windows_prompt_live.rs`）：**

```rust
#[tokio::test]
#[ignore = "requires local ~/.lx-t-dev/config/remote.json windows-box host"]
async fn windows_remote_ssh_connect_and_prompt_persistence_roundtrip() {
    // 1. 读取本机 ~/.lx-t-dev/config/remote.json（不硬编码任何凭据）
    let config_path = resolve_live_remote_config_path();
    let settings = lx_tui::config::remote::load_remote_from(&config_path)
        .expect("load remote.json")
        .expect("remote.json must exist");
    let host = settings.host("windows-box").expect("windows-box host must be configured").clone();
    let addr = lx_tui::config::remote::parse_remote_ip(&host.ip).expect("valid windows-box ip");

    // 2. 真实 SSH 连接验证（含 Windows exec/目录扫描通路）与关闭
    let target = lx_tui::remote::RemoteConnectTarget {
        addr,
        username: host.username.clone(),
        password: host.password.clone(),
        expected_fingerprint: host.host_key_fingerprint.clone(),
        os: host.os,
        cols: 120,
        rows: 36,
    };
    let mut outcome = lx_tui::remote::connect_ssh(target, 1, |_event| {})
        .await
        .expect("real SSH connection to windows-box must succeed");
    let exec_handle = outcome.session.exec_handle().expect("ssh exec handle");
    let scan = lx_tui::remote::scan_remote_dir(
        &exec_handle,
        host.os,
        outcome.session.windows_shell(),
        None,
        "",
        1,
    )
    .await
    .expect("remote directory scan on windows-box must succeed");
    assert!(!scan.entries.is_empty());
    outcome.session.kill();

    // 3. 独立临时 SQLite（RAII 自动清理，绝不触碰 ~/.lx-t-dev/db/lx.db）驱动完整 Prompt 持久化与重启恢复
    let temp_db = TempDbGuard::new("windows_remote_prompt_live");
    // ... create_remote_workspace("windows-box") -> SaveDraft -> SavePromptContent -> CreatePage
    //     -> Rename -> Recent -> 重新打开同一 temp_db 验证重启恢复 ...
}
```

---

### Task 7：精确验证、实机测试与全量校验

- [x] **7.1** 针对受影响测试模块精确验证：
  - `cargo test --lib remote_persistence`（7/7 通过）
  - `cargo test --lib db::service::tests::prompt_todo`（12/12 通过）
  - `cargo test --lib db::service::active_workspaces::tests`（7/7 通过）
  - `cargo test --lib app::update::prompt`（173/173 通过）
  - `cargo test --lib app::update::chat::title`（3/3 通过）
  - `cargo test --lib app::update::agent_title`（26/26 通过）
  - `cargo test --lib app::update::agent_worktree`（14/14 通过）
  - `cargo test --lib event::tests::cleanup`（14/14 通过）
  - `cargo test --test prompt_management --test prompt_editor`（16/16 通过）
- [x] **7.2** 运行 Windows 远程主机实机联调测试：
  - `cargo test --test remote_windows_prompt_live -- --ignored --nocapture`（1/1 通过，1.22s）
- [x] **7.3** 格式化与静态检查校验：
  - `cargo fmt --check` 通过
  - `cargo clippy --all-targets -- -D warnings` 0 errors
- [x] **7.4** 确认无残留临时文件、真实开发库 `~/.lx-t-dev/db/lx.db` 未被修改，将结果汇报用户并交由用户运行 `cargo run` 交互确认。

---

### Task 8：3 路并行 Review 与 P1–P3 缺陷修复闭环

- [x] **8.1** 启动 3 路只读 `explore` subagent 完成生产代码/边界、DB 集成/测试质量、特性文档一致性审查，形成按 `P0–P3` 分级的 `docs/feature/remote-workspace-prompt-persistence/review.md`。
- [x] **8.2** 修复 P1-1~P1-4：`title.rs` 后台停泊编辑器 `id`/`revision` 与重映射 `pending.workspace_index`、`active_workspaces.rs` 单工作区恢复返回值、强化端到端/实机测试断言、同步修正文档实机测试 API 与覆盖范围。
- [x] **8.3** 修复 P2-1~P2-5 & P3-1：`list_all_prompt_todo_bindings` 与 `normalize_fs_path` 增加 `is_remote_workspace_key` 保护、补齐 `MoveFolder` 与停泊态 `/title` 回归测试、引入 `TempDbDirGuard` RAII 清理、校准 `design.md` 与 `task.md` 全部漂移项并复验全绿。

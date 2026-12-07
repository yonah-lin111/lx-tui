# Code Review：远程工作区右侧 Prompt 持久化修复

> **审查分支**：`remote-workspace-prompt-persistence`（已合并至 `dev`，原对比 merge-base `d62a9974c82d8257962305d50610d25a6fe03df3..536021cf`）
> **审查范围**：`app::update::prompt` / `app::update::chat::title` / `app::update::agent_title` / `app::state::interaction` / `db` 与 `db::service` / 单元测试、DB 端到端测试与 Windows 实机联调测试 / 特性文档 `design.md` 与 `task.md`
> **审查方式**：3 路并行只读 `explore` subagent（生产代码与边界排查、DB 集成与测试质量、特性文档一致性审计）+ 源码逐行核验
> **结论分级**：P0 × 0、P1 × 4（已修复）、P2 × 5（已修复）、P3 × 2（P3-1 已修复、P3-2 既有技术债延后）

---

## P0（严重正确性缺陷）

无。

经 3 路审查核实：
- 右侧 Prompt 与 `/title` 的全部 14 处 `workspace.cwd` 持久化写入口均已切换为 `Workspace::persistence_key()`，无遗漏写路径；
- 切换工作区、关闭工作区与应用退出时的脏缓冲落盘路径均已走通远程逻辑键；
- `host_available == false` 失效远程工作区可正常读写本地 SQLite；
- 修改后的 12 个生产文件无新增 `unwrap()`/`expect()`、无中文 UI 文案泄漏、单文件均低于 1000 行上限，且不涉及数据库 Schema 变更（仍为 v48）。

---

## P1（高优先级功能与测试断言缺陷）

### P1-1：后台 `/title` 写回 `update_background_page_title` 错用当前展示区编辑器 `id`/`revision`，导致停泊工作区编辑器无法确认保存且同仓同步错位
- **关键点**：
  - `src/app/update/chat/title.rs:285-307`（`on_prompt_block_title_generated` 后台分支）
  - `src/app/update/chat/title.rs:392-393, 454-461`（`update_background_page_title`）
  - `src/app/update/prompt/save.rs:133-219`（`mark_prompt_page_persisted`）
- **错误原因**：
  1. 用户在远程/本地工作区触发 `/title` 后切走，目标工作区的编辑器停泊在 `ws.prompt: Some(parked)`；后台标题返回时第 295-297 行调用 `parked.editor.set_block_title(...)`，递增了 `parked.editor.revision()` 并标脏。
  2. 但紧接着 `update_background_page_title` 第 392-393 行直接读取当前展示区的 `state.prompt.id()` 与 `state.prompt.revision()` 拼入 `Effect::SavePromptContent`。
  3. SQLite 写库完成后回调 `mark_prompt_page_persisted` 时，`draft.editor.id() == prompt` 无法命中停泊工作区的 `parked.editor`，导致 `parked.editor.confirm_saved(revision)` 永远不会被调用（切回该工作区后仍显示未保存红点并触发重复自动保存），且 `source_key` 错指向当前展示工作区。
- **修复方案**：在 `update_background_page_title` 中优先读取目标工作区停泊缓冲 `ws.prompt` 的 `(parked.editor.id(), parked.editor.revision())`，仅当目标工作区无停泊缓冲时回退 `(state.prompt.id(), state.prompt.revision())`。
- **修复状态**：已修复。

### P1-2：`resolve_target_workspace` 忽略已被重映射的 `pending.workspace_index`，改用过期参数 `workspace_index`
- **关键点**：
  - `src/app/update/chat/title.rs:339-360`（`resolve_target_workspace`）
  - `src/app/update/workspace.rs:541-547`（`remap_workspace_indices`）
- **错误原因**：在 `/title` 请求在途期间关闭或重排工作区时，`remap_workspace_indices` 会同步更新 `PendingPromptTitle.workspace_index`，但异步回投的 `Effect::GeneratePromptBlockTitle` 仍携带旧的 `workspace_index`。`resolve_target_workspace` 第 349、352、359 行直接使用过期的形参 `workspace_index` 而非 `pending.workspace_index`：
  - 对无路径本地工作区（`workspace_key == None`）会落到错误工作区或因越界丢失；
  - 对同目录重复本地工作区，若前项关闭导致兄弟副本滑入旧槽位，会误匹配 `expected_key` 到错误副本。
- **修复方案**：在 `resolve_target_workspace` 入口计算 `let target_index = pending.map_or(workspace_index, |p| p.workspace_index);`，并用 `target_index` 替代函数内对旧 `workspace_index` 的索引访问。
- **修复状态**：已修复。

### P1-3：端到端与实机测试中存在 `let _ =` 掩盖返回值及未断言 `pump` 生效（含 `restore_active_workspaces` 单工作区返回值缺陷）
- **关键点**：
  - `src/db/service/active_workspaces.rs:280-293`（`restore_active_workspaces`）
  - `src/db/service/tests/prompt_todo.rs:709, 723`
  - `tests/remote_windows_prompt_live.rs:195, 200`
- **错误原因**：
  1. `restore_active_workspaces` 末尾仅返回 `layout_changed || state.workspaces.len() > 1`。当无路径占位启动态仅恢复 1 个无已保存布局的远程工作区时，虽然 `state.workspaces` 已被替换为 `[remote_ws]`，仍错误返回 `false`，迫使 `remote_windows_prompt_live.rs:195` 用 `let _ =` 吞掉返回值。
  2. `prompt_todo.rs:709` 在 `set_current_page_todo_binding` 后以 `let _ = service.pump(&mut state);` 忽略返回值，未断言队列已清空或 DB 已真实写入 `todo_binding`。
  3. `prompt_todo.rs:723` 与 `remote_windows_prompt_live.rs:200` 在重启后裸调 `restarted_service.pump(&mut restarted_state);`，未断言首次 `pump` 确实触发了 `ensure_tree_loaded` 并返回 `true`。
- **修复方案**：
  - 在 `restore_active_workspaces` 替换 `state.workspaces` 前比对长度与逐项 `persistence_key()`，存在变化即返回 `true`；
  - 两处重启 `pump` 改为 `assert!(restarted_service.pump(&mut restarted_state))`，实机测试恢复调用改为 `assert!(restarted_service.restore_active_workspaces(&mut restarted_state))`；
  - `prompt_todo.rs:709` 显式断言 `assert!(!service.pump(&mut state))`、`assert!(state.effects.is_empty())`，并直查 SQLite 验证 `todo_binding` 已落盘。
- **修复状态**：已修复。

### P1-4：`design.md` 与 `task.md` 中实机测试代码骨架 API 签名与覆盖范围描述同实际实现不一致
- **关键点**：
  - `docs/feature/remote-workspace-prompt-persistence/design.md:450, 454`
  - `docs/feature/remote-workspace-prompt-persistence/task.md:248, 264-278`
  - 对照实现：`tests/remote_windows_prompt_live.rs:70-110, 125-223`
- **错误原因**：
  1. 文档中手写实机骨架保留了 5 处无法编译的旧签名：`load_remote(&config_path)`（实为 `load_remote_from(&config_path)`）、`connect_ssh(PaneId(1), target, tx)`（实为 `connect_ssh(target, 1, |_event| {})`）、4 参 `scan_remote_dir`（实为 6 参，末尾多 `"", 1`）、`scan.root.is_some()`（字段名为 `resolved_root`，实际断言 `!scan.entries.is_empty()`）、`outcome.session.close()`（实为 `outcome.session.kill()`）。
  2. `design.md:454` 声称实机测试覆盖 `Fork / 切页 / 建文件夹 / 删页`，但 `tests/remote_windows_prompt_live.rs` 实际覆盖的是 `SaveDraft / save_prompt_now / Recent / open_new_page / commit_editing_prompt / commit_prompt_rename / 重启恢复`。
- **修复方案**：将 `design.md` 与 `task.md` 的实机测试代码骨架、方法名与步骤描述全部对齐到 `tests/remote_windows_prompt_live.rs` 的真实实现。
- **修复状态**：已修复。

---

## P2（中优先级防御性缺陷、测试覆盖与资源清理）

### P2-1：`list_all_prompt_todo_bindings` 缺少 `is_remote_workspace_key` 守卫，直接调用 `std::fs::canonicalize`
- **关键点**：`src/db/prompt_todo.rs:245-246`
- **错误原因**：其余 DB 路径规范化处均已跳过 `is_remote_workspace_key`，仅此处无条件调用 `std::fs::canonicalize(&raw).unwrap_or(raw)`。若进程当前工作目录下恰存在相对路径 `./remote:/<host_id>`，会将 `remote://<host_id>` 改写为本地绝对路径，导致启动加载 `saved_prompt_bindings` 与 `Workspace::repo_key()` 失配。
- **修复方案**：增加 `if crate::app::state::is_remote_workspace_key(&raw) { raw } else { std::fs::canonicalize(&raw).unwrap_or(raw) }`。
- **修复状态**：已修复。

### P2-2：`normalize_fs_path` 未跳过 `remote://<host_id>`，Windows 下会改写分隔符并小写化
- **关键点**：`src/db/external_agents.rs:33-58`（调用点：`src/event/agent_session.rs:178-180`）
- **错误原因**：`session_group_norm_cwd` 在 `AgentKind::Lx` 路径下会传入 `Workspace::repo_key()`；在 `#[cfg(windows)]` 分支中 `normalize_fs_path` 会把 `remote://Host-A` 改写为 `remote:\\host-a`，破坏不透明逻辑键格式并对大小写敏感的 `host_id` 发生折叠。
- **修复方案**：在 `normalize_fs_path` 入口增加 `if crate::app::state::is_remote_workspace_key(path) { return path.to_string_lossy().into_owned(); }`。
- **修复状态**：已修复。

### P2-3：关键边界场景测试覆盖不足（`MoveFolder`、`/title` 后台停泊编辑态与失败回退、后台远程工作区切区懒加载 + `load_todos`）
- **关键点**：
  - `src/app/update/prompt/tests/remote_persistence.rs:429-461, 527-600`
  - `src/db/service/tests/prompt_todo.rs:711-756`
- **错误原因**：
  1. 拖拽测试仅验证了 `Effect::MovePrompt`，未覆盖 `Effect::MoveFolder`；
  2. `/title` 测试未覆盖“停泊编辑器 `ws.prompt` 收到标题后经 `SavePromptContent` + `mark_prompt_page_persisted` 确认保存（回归 P1-1）”及“生成失败（`None`）恢复原标题写回”；
  3. 重启 E2E 测试中重启前激活区已是远程工作区，`switch_workspace` 实际为空切，未覆盖“本地激活 + 远程后台停泊启动 → 切到远程工作区后 `pump` 懒加载树 + `load_todos` 恢复绑定”。
- **修复方案**：在 `remote_persistence.rs` 补齐 `MoveFolder` 拖拽与 `/title` 后台停泊编辑态成功/失败回归测试，在 `prompt_todo.rs` 补齐后台远程工作区重启切区懒加载与 `load_todos` 端到端验证。
- **修复状态**：已修复。

### P2-4：`src/db/service/tests/prompt_todo.rs` 新增远程测试仅删除 `.db` 文件，残留临时目录与 WAL/SHM 侧车文件
- **关键点**：`src/db/service/tests/prompt_todo.rs:797, 854`
- **错误原因**：SQLite WAL 模式会产生 `lx.db-wal` / `lx.db-shm`，仅调用 `std::fs::remove_file(&db_path)` 会残留父目录与 WAL/SHM 文件，且断言失败 panic 时不会执行末尾清理。
- **修复方案**：在 `prompt_todo.rs` 中为新增远程测试引入 RAII `TempDbDirGuard`，在 `Drop` 中删除父目录 `remove_dir_all`。
- **修复状态**：已修复。

### P2-5：`design.md` 与 `task.md` 存在测试名、辅助函数签名、`cleanup.rs` 行号与 Guard 命名漂移
- **关键点**：
  - `docs/feature/remote-workspace-prompt-persistence/design.md:343, 419`
  - `docs/feature/remote-workspace-prompt-persistence/task.md:27, 233, 238`
- **错误原因**：
  - `design.md:343` 误列 `cleanup.rs:450, 492`（实际为未修改的 `ReleasedPane.workspace_cwd`）；
  - `design.md:419` 测试名错写为 `..._save_now_...`（实际为 `..._autosave_...`）；
  - `task.md:27` `remote_demo_state` 返回值漏写 `(AppState, PathBuf)`；
  - `task.md:233` 误将第一个 E2E 测试重启路径写为 `open_remote_workspace_from_history`（实际使用 `restore_active_workspaces`）；
  - `task.md:238` 将 `TempDbGuard` 错写为 `TempFileGuard`。
- **修复方案**：逐项修正 `design.md` 与 `task.md`。
- **修复状态**：已修复。

---

## P3（低优先级文档细节与既有技术债）

### P3-1：`design.md` 与 `task.md` 中部分修改后行号、行数预估及影响文件清单轻微过时
- **关键点**：
  - `design.md:6-13`（影响范围表漏列 `src/app/update/prompt/tests.rs`）、`design.md:52, 470`（`windows-box` / `win-box` 标识统一说明）、Section 4 行号偏移、`design.md:451` 伪代码简写；
  - `task.md:25`（预估 `~350 行`，实际 632 行）、`task.md:43`（拖拽模拟措辞）、Task 1–5 行号偏移。
- **修复方案**：在同步更新 `design.md` 与 `task.md` 时一并校准。
- **修复状态**：已修复。

### P3-2：既有测试文件 `src/app/update/prompt/tests.rs` 行数超上限（非本次引入）
- **关键点**：`src/app/update/prompt/tests.rs`（2943 行，上限 1500 行；本分支仅新增 1 行 `mod remote_persistence;` 并将新测试拆分至 632 行的 `tests/remote_persistence.rs`）。
- **说明**：属于基线 `dev` 既有技术债，本分支未向该文件堆积新测试；建议在后续独立重构任务中按场景拆分子测试文件，本次不扩大 diff 范围。
- **修复状态**：延后处理（既有技术债，记录备忘）。

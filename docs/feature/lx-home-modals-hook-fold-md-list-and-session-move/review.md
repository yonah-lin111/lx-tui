# 代码审查报告（Review）：`lx` 首页资源弹窗、Hook 大折叠挂载、类飞书列表编辑与 `/move` 会话迁移

> 审查范围：分支 `feat/lx-home-modals-hook-fold-md-list-and-session-move` 相对 `dev` 的全部改动（146 个文件，3 路 `explore` subagent 并行只读审查）  
> 关联文档：[design.md](design.md) · [task.md](task.md)  
> 修复状态：**P1-1 ~ P1-2 与 P2-1 ~ P2-8（文档部分）已全部修复并验证通过**

---

## 1. 总体结论

- **P0（阻塞/数据损坏/崩溃）**：0 项
- **P1（核心功能缺陷/状态不一致）**：2 项
- **P2（边界缺陷/代码清洁度/文档漂移）**：8 项
- **工程红线核查**：
  - 生产 `.rs` 文件全部 ≤ 1000 行（最高为 `src/ui/main_content/lx/slash.rs` 999 行、`src/app/state.rs` 995 行、`src/ui/text.rs` 995 行）；
  - 修改的生产代码中 `unwrap()` / `expect()` 零命中；
  - 新增/修改的用户可见文案与模型 `<system-update>` 注入文本均为英文，无中文泄漏。

---

## 2. 问题清单（按 P0 → P2 排序）

### [P1-1] `/move` 信任挂起状态 `pending_session_move` 在关闭浮层、关窗格、切会话时未清理
- **位置**：
  - `src/app/update/chat/slash_move.rs:330`（写入 `state.pending_session_move`）
  - `src/app/update/trust.rs:61,109`（仅在确认/拒绝信任分支清理）
  - 缺失路径：`src/app/update/menu/mod.rs`（`close_overlay`）、`src/app/update/workspace.rs`（`close_pane`）、`src/app/update/chat/session.rs`（`new_session` / `resume_session`）
- **错误原因**：`begin_move_session_trust_prompt` 写入了 `state.pending_session_move = Some(...)`，而实际恢复执行依赖的是 `Overlay::TrustWorkspace` 内部携带的 `TrustTrigger::MoveSessionWorkspace`。当信任弹窗被外部关闭（`close_overlay`）、或弹窗期间源窗格被关闭、或发起新会话/恢复会话时，`pending_session_move` 会残留过期状态。
- **修复方向**：在 `close_overlay`、关闭窗格及会话切换路径中清理指向已关闭弹窗/源窗格的 `state.pending_session_move`。

### [P1-2] 非独立模式下 `/move` 未刷新目标工作区 MCP 目录，且 `sync_lx_inventory` 未优先使用 `session_workspace_override`
- **位置**：
  - `src/event/chat/session_move.rs:494-499`（`on_commit_ready`）
  - `src/app/state.rs:732-774`（`AppState::sync_lx_inventory`）
- **错误原因**：
  1. `on_commit_ready` 仅调用了 `refresh_agents_md`、`refresh_subagent_mentions`、`spawn_skills_preload` 与 `state.sync_lx_inventory()`，遗漏了对 `&result.new_workspace` 的 MCP 目录刷新（`refresh_mcp`）。若目标工作区此前未打开过，其 MCP 列表与连接状态不会就绪。
  2. `AppState::sync_lx_inventory` 仅按 `workspace.repo_key()` 计算各窗格的 `agents_md` / `mcp` / `skills` 计数，未读取 `pane.lx.session_workspace_override`。在非 `standalone_lx` 模式下，`/move` 仅更新 `session_workspace_override` 而不切换左侧激活工作区，导致窗格首页底部资源计数与弹窗数据源仍停留在旧工作区。
- **修复方向**：在 `on_commit_ready` 中同步为 `&result.new_workspace` 触发 `refresh_mcp`；在 `AppState::sync_lx_inventory` 中对 `pane.lx.session_workspace_override` 优先生效。

---

### [P2-1] `standalone_lx` 迁移到非 git 子目录时 `ws.cwd` 与 `new_workspace` 可能不一致
- **位置**：`src/app/update/chat/slash_move.rs:361-365`
- **错误原因**：`standalone_lx` 模式下直接将 `ws.cwd` 赋值为 `new_cwd`。当目标不是 git 仓库（或 `resolved_git == None`）且 `new_cwd != new_workspace` 时，`ws.repo_key()` 会回退返回 `ws.cwd`（即 `new_cwd`），从而与 DB 中 `agent_session.workspace_id`（`new_workspace`）出现分歧。
- **修复方向**：在 `standalone_lx` 模式下，`ws.cwd` 应与 `new_workspace` 对齐（或非 git 时以 `new_workspace` 为工作区根、保持 `pane.lx.cwd = new_cwd`）。

### [P2-2] `Overlay::LxInventory` 中 `^c` 复制在 `reveal_path == None` 时回退复制非路径 `detail` 文本
- **位置**：`src/app/update/lx_inventory.rs:186-212`
- **错误原因**：`copy_lx_inventory_selected_path` 在 `item.reveal_path` 为 `None` 或空时，通过 `.or_else(|| (!item.detail.trim().is_empty()).then(|| item.detail.clone()))` 回退复制 `item.detail`。但对于 MCP 条目，`item.detail` 是工具数（如 `"3 tools"` / `"-"`）；对于无路径 Skill，`item.detail` 是描述文本。按 `^c` 会错误复制非路径文本而非提示 `"Path not found"`。
- **修复方向**：移除对 `item.detail` 的回退，仅在 `item.reveal_path` 非空时复制路径，否则触发全局 Warning Toast `LX_INVENTORY_PATH_NOT_FOUND`。

### [P2-3] `emit_steps` 在将连续 Hook 合并为 `emit_hook_group` 前未过滤 `!event.visible` 的不可见 Hook
- **位置**：`src/ui/main_content/lx/history/snapshot/steps.rs:24-33, 90-115`
- **错误原因**：`order` 阶段仅过滤了已挂载到同消息工具的 `is_attached_tool_hook(event)`，保留了 `!event.visible` 的独立 Hook；随后在 `90-115` 行直接用 `matches!(message.steps.get(step_index), Some(AssistantStepView::Hook { .. }))` 统计连续 Hook 数量并判定 `end - cursor >= 2`，可能将 1 条不可见 Hook + 1 条可见 Hook 误判为多条 Hook 分组进入 `emit_hook_group`。
- **修复方向**：在 `order` 阶段直接跳过 `!event.visible` 的 Hook（或仅保留 `event.visible` 的独立 Hook），与 `emit_step_range` 保持一致。

### [P2-4] 首页弹窗移除 `Ctrl + 点击` 后遗留冗余 `&MouseEvent` 参数与 `handle_overlay_click` 包装函数
- **位置**：
  - `src/event/mouse/press.rs:127`
  - `src/event/overlay/mod.rs:27-51, 561`
  - `src/event/overlay/inventory.rs:18-41`
- **错误原因**：`handle_overlay_mouse_down` 与 `handle_inventory_click` 原先接收 `mouse: &MouseEvent` 是为了判断 `Ctrl + click`；在移除该交互后，`mouse.modifiers` 已不再使用，且 `handle_overlay_click` 仅剩 `#[cfg_attr(not(test), allow(dead_code))]` 测试包装。
- **修复方向**：收拢 `handle_overlay_click` 直接处理 `(state, col, row, screen)`（删除冗余的 `handle_overlay_mouse_down` 包装与未使用的 `mouse` 参数）。

### [P2-5] `Prompt` / `Docs` 在 `@` 或 `/` 浮层面板打开时未拦截 `Shift+Tab`（`EditorCommand::Outdent`）
- **位置**：
  - `src/app/update/editor.rs:213-233, 311-383`
  - `src/app/update/docs/editor.rs:138-158, 226-266`
- **错误原因**：`Lx` 主输入框与 `DetailComposer` 在面板打开时通过 `can_edit_list` 统一拦截了 `Tab` 与 `Shift+Tab`；而 `Prompt` 与 `Docs` 的 `route_panel` / `route_docs_panel` 仅拦截了 `EditorCommand::Indent`（`Tab`），未拦截 `EditorCommand::Outdent`（`Shift+Tab`），导致面板打开时按 `Shift+Tab` 会穿透触发 `cycle_template_status()` / `outdent()`。
- **修复方向**：在 `route_panel` 与 `route_docs_panel` 中同步拦截 `EditorCommand::Outdent`。

### [P2-6] `Lx` 的 `slash_trigger` 缺少光标越界与 UTF-8 字符边界防御性校验
- **位置**：`src/app/state/lx/slash/parse.rs:52-53`
- **错误原因**：`markdown::slash_trigger` 在切片前校验了 `cursor <= text.len() && text.is_char_boundary(cursor)`；而 `lx::slash::parse::slash_trigger` 为 `pub` 函数，直接执行 `&input[..cursor]`，若外部传入越界或非字符边界光标会触发 panic。
- **修复方向**：在 `lx::slash::parse::slash_trigger` 入口补齐 `if cursor > input.len() || !input.is_char_boundary(cursor) { return None; }`。

### [P2-7] `btw/input.rs` 在 `@` 面板仅显示状态行（`mention_visible() && !mention_open()`）时未吞掉 `Enter`
- **位置**：`src/app/update/chat/btw/input.rs:376-385`
- **错误原因**：当 `@xyz` 无匹配或正在扫描时，`mention_visible() == true` 且 `mention_open() == false`，`btw/input.rs` 未拦截 `LxInput::Enter`，按键落回外层直接发送消息；与 `task_page.rs:365-370` 不一致。
- **修复方向**：在 `btw/input.rs` 补充当 `mention_visible()` 时吞掉 `LxInput::Enter | LxInput::Tab | LxInput::PrevStep`。

### [P2-8] `design.md` / `task.md` 文档漂移与既有大测试文件超限
- **位置**：
  - `docs/feature/lx-home-modals-hook-fold-md-list-and-session-move/design.md`、`task.md`
  - `src/app/prompt/tests.rs`（3110 行，原有即超限）、`src/app/update/chat/tests.rs`（1536 行，原有即超限）
- **错误原因**：
  1. 后续补充修改（MCP 统一单行对齐 layout + 红/绿状态、移除 MCP `Shift+Enter`、移除弹窗 `Ctrl+左键` 改用 `Shift+Enter` / `Ctrl+C`、`DiskConfigWatcher` 监听全局 `AGENTS.md`、空全局 `AGENTS.md` 展示、`PrepareMoveSessionWorkspace`/`CommitMoveSessionWorkspace` 命名等）尚未回写 `design.md` 与 `task.md`；
  2. `src/app/prompt/tests.rs` 与 `src/app/update/chat/tests.rs` 为既有超限测试文件（本次已将新测试拆入 `tests/feishu_list.rs` 与 `tests/move_session.rs`、`tests/hooks.rs`）。
- **修复方向**：同步更新 `design.md` 与 `task.md` 至最终实现一致。

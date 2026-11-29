# lx 会话工作目录切换（`change_directory` 工具与 `/cd` 命令）：设计文档

> 状态：**已合入 `dev`（合并提交 `59ff6171`；worktree `.worktrees/lx-change-directory`、分支 `feat/lx-change-directory` 与隔离库已清理）**
> 日期：2026-11-28（Review、Bug 修复、合并与收尾同步：2026-11-29）
> 参考实现：`/Users/yonah/projects/agent/opencode-v2`（`opencode_session_move` / `SessionMove` / TUI `/cd` / `location-switched` / `FileAccess` 边界）
> 目标模块：`src/db/`、`src/chat/`、`src/event/chat/`、`src/app/`、`src/ui/main_content/lx/`、`src/ui/text/`、`src/ui/style/`
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/lx-message-block-display.md`
> 数据库变更：**是**（`SCHEMA_VERSION`: `42 → 43`，因合入前 `dev` 已占用 `v42`，目录切换迁移顺延为 `v43`，新增 `agent_session.cwd` 列与 `agent_cwd_switch` 表，向后兼容 `v42` 及更早旧库无损升级）

---

## 1. 背景、痛点与参考对比

### 1.1 现状痛点

当前 `lx-tui` 中 `lx` 会话的工作目录 `cwd` 存在以下限制：

1. **会话无独立工作目录**：`agent_session` 表没有 `cwd` 列，每轮发送都从外层 `Workspace.cwd`（即启动目录）冻结 `ModelContext.cwd` 与 `SandboxPlan`。
2. **默认沙箱下无法跨目录修改**：默认 `workspace-write` 模式下，`read` / `search` 允许读取工作区外的绝对路径（例如参考 `@[refer-folder]`），但 `write` / `edit` 受 `sandbox_gate::ensure_writable` 严格限制在 `[cwd, /tmp, writable_roots]` 内。当用户希望 Agent 修改另一个仓库或新建的 git worktree 内的文件时，直接修改会被沙箱拒绝，且 Agent 与用户都没有在当前 `lx` 会话内切换工作目录的能力。
3. **缺少可视化与持久化闭环**：即使在工作区模式下切换了目录，对话历史里没有目录切换记录，输入框也看不到当前生效路径，`/resume`、`/fork`、`/rewind` 均无法还原目录状态。

### 1.2 参考标杆（`opencode-v2`）与 `lx-tui` 适配对比

| 维度 | `opencode-v2` 机制 | 本次 `lx-tui` 设计方案 |
| --- | --- | --- |
| Agent 工具 | `opencode_session_move`（`{ sessionID?, directory }`） | `change_directory`（`{ directory, reason? }`），遵循 `lx-tui` 命名与去品牌规范 |
| 手动入口 | TUI `/cd <dir>` 命令 | `/cd [path]` 斜杠命令，采纳回显 `/cd ` + 幽灵提示 `[path]`（对齐 `/rename` 交互） |
| 作用域与归属 | 会话级 `session.location.directory` 持久化 | 会话级 `agent_session.cwd` 持久化；DB 归属 `workspace_id` 保留在启动工作区，`/resume` 仍可在原目录找回 |
| 可写边界（搬家语义） | 移出原项目后新目录成内部、旧项目成外部 | 单焦点搬家：新目录替换 `SandboxPlan` 的 `cwd` 可写根，旧目录立刻失去默认写权限；`read`/`search` 仍允许跨目录只读 |
| 外部目录审批 | 项目与同仓库 worktree 内免批，外部走 `external_directory` 审批 | 内部/同仓库 worktree/本会话已批/全局 `writable_roots`/`danger-full-access` 免批；其余外部目录弹出 `lx` 内联审批面板 |
| 生效时机 | 下一 step boundary 生效（切 Location 服务栈） | 串行工具调用，通过后**本轮立刻**更新 `ModelContext.cwd` 与 `SandboxPlan`，同轮后续 `write`/`edit`/`exec_command` 立即可写新目录 |
| 模型通知 | 插入 `location-switched` user 消息 + Location 环境指令 | 工具返回新旧路径 + 复用 `<turn_context>` 增量 `<environment_context>`（及 `/cd` 的 `<system-update>`），保住 prompt 前缀缓存 |
| 历史与界面展示 | 底部位置标签 + 时间线 `↳ Moved to ...` | 输入框顶部横线左侧常驻显示当前路径（切离启动目录高亮）+ Agent 工具卡（非折叠）+ 手动 `/cd` 系统切换卡片（对齐 `/permission`） |
| 目录失效恢复 | `location-missing` 恢复页 | `/resume` 时校验磁盘目录，缺失则自动回退启动目录 + 窗格内黄色 Warning Toast |

---

## 2. 已确认的产品决策（Grill Me 收口）

以下 9 项核心边界决策均已与用户逐一确认：

| # | 决策项 | 已确认结论 |
| --- | --- | --- |
| D1 | 作用域与归属 | **Session 级切换 + 原工作区保留归属**：每个会话持久化自己的生效 `cwd`；`/new` 回到启动目录；`/resume` 仍在原工作区列表可见并恢复上次切过的 `cwd`；`@` 提及根与 `!` 本地 shell 随会话当前 `cwd` 同步。 |
| D2 | 可写范围语义 | **单焦点搬家（全可写模式生效）**：切换至目录 B 后，本会话可写根替换为 B（保留 `/tmp` 与设置页全局 `writable_roots`），原目录 A 立刻失去默认写权限；即使在 `danger-full-access`（`Full Access`）模式下，`write`/`edit` 同样禁止直接写入当前 `cwd` 以外的其它目录，必须先调用 `change_directory` 切换过去（再改 A 必须切回 A）。`read`/`search` 保持跨目录只读；尊重 `/permission` 档位（`read-only` 切后仍不可写）。 |
| D3 | 安全审批边界 | **分层免批 + 外部内联审批**：启动工作区子树、同 Git 仓库其它 worktree、本会话已批准目录、全局 `writable_roots`、`danger-full-access` 或 `sandbox_allow_all` 免审批；其余外部目录在 `lx` 输入框上方弹内联审批面板（显示 `From` / `To` / `Reason`，选 `Approve (this session)` / `Allow all for this session` / `Deny`）。无交互模式（`lx exec` / `escalation = never`）拒绝外部切换。 |
| D4 | 触发入口与 `/cd` 交互 | **Agent 工具 `change_directory` + 手动 `/cd` 命令**：用户手动 `/cd` 无需审批；选 `/cd` 后回显 `"/cd "` 并在后方显示压暗参数提示 `[path]`（严格参考 `/rename` 的 `echo_prefix` + `argument_hint` + `active_argument_hint_for` 逻辑）；空参数回车时若已切离启动目录则一键重置回启动目录，若已在启动目录则保持 `"/cd "` 提示并弹 Warning Toast。 |
| D5 | 工具面与子 Agent | 仅主会话工具面开放（`Main`、`HybridMain`、`ExecMain`）；子 Agent（`Explorer`/`Executor`/`ExecutorCoordinator`/`Monitor`）与 `/btw` 不开放。主会话切路径后，新 `spawn_agent` 的子 Agent 继承新路径，已在运行的子 Agent 保持原路径。 |
| D6 | 生效时机与上下文 | `change_directory` 为**串行工具**，批准/校验通过后**本轮立刻**更新 `ModelContext.cwd` 与 `SandboxPlan`，同轮后续 `write`/`edit`/`exec_command` 立即可用。通过工具返回值 + `<turn_context>` 增量 `<environment_context>`（及 `/cd` `<system-update>`）通知模型；MCP 服务器、skills 与静态系统提示头（`AGENTS.md`）保持稳定不重启，保护 prompt 缓存。 |
| D7 | UI 呈现 | ① 主对话输入框**顶部横线左侧**常驻显示当前路径（`~` 缩写、超宽中间省略、窄屏优先让位右侧权限标签）：等于启动目录时用 `muted`，切离启动目录时用强调色高亮；② Agent 调用显示直接展开、不折叠的树形工具卡片（标题 `■ Change directory`，首行优先显示浅黄 `├─ reason: ...`，其后 `├─ from:` / `└─ to:` 压暗展示）；③ 手动 `/cd` 在时间线插入可落库系统提示条（对齐 `/permission`：`◆ Working directory`）+ 窗格内 `lx` Toast。 |
| D8 | `/resume` 目录失效恢复 | `/resume` 恢复会话时校验持久化的 `cwd` 是否仍为有效目录；若已被删除（如已清理的 git worktree），自动回退到启动工作区目录，同步更新 UI 路径并在 `lx` 窗格内弹出 Warning Toast 提醒。 |
| D9 | `/rewind` 与 `/fork` 一致性 | 严格对齐 `/permission`：① `/rewind` 按时间线将 `agent_session.cwd` 回滚到撤回点当时的目录，删除撤回点之后的 `agent_cwd_switch` 记录，并清空内存里的会话外部批准列表；② `/fork` 按分叉边界推算生效 `cwd` 并复制分叉点前的 `agent_cwd_switch` 记录。 |

---

## 3. 总体架构与端到端数据流

### 3.1 路径概念分层（不变量）

为避免 `workspace_id`（DB 归属键）、启动工作区（信任/配置根）与会话当前执行目录混用，明确区分以下四个查询口径：

| 查询方法 | 位置 | 含义 | 消费者 |
| --- | --- | --- | --- |
| `state.workspace_cwd_for_pane(pane)` | `src/app/state.rs` | 启动工作区根（**固定不变**） | D3 内部子树判定、D8 失效回退基准、`/cd` 重置目标、D7 是否切离判断 |
| `state.chat_session_key_for_pane(pane)` | `src/app/state.rs` | 仓库级 DB 归属键 `repo_key`（**固定不变**） | `agent_session.workspace_id`、`/resume` 列表、MCP、skills、Prompt 树 |
| `state.session_cwd_for_pane(pane)` (**新增**) | `src/app/state.rs` | `pane.lx.cwd_switch.active_cwd.or(workspace_cwd)` | turn 启动 `ModelContext.cwd`、`SandboxPlan`、子 Agent `spawn`、`/btw`、`!` shell、`@` 提及根、输入框顶边展示 |
| `pane.lx.chat.project_root` | `src/app/state/lx/chat.rs` | 工具卡片路径收短基准 | 切路径后更新为 `session_cwd`，卡片内路径相对当前目录展示 |

### 3.2 两条切换路径全链路图

```text
路径 A：Agent 调用 change_directory 工具（运行中 / 本轮即时生效）
═══════════════════════════════════════════════════════════════════════════
Model 返回 tool_call("change_directory", { directory, reason? })
  │
  ▼ (串行执行，不进 PARALLEL_SAFE_TOOL_NAMES)
agent_loop/mod.rs → agent_loop/cwd_switch.rs
  ├─ 1. 解析参数 ChangeDirectoryArgs（directory 非空、校验 additionalProperties）
  ├─ 2. host.begin_tool(call) → DB pending/running + UI ToolCallView
  ├─ 3. host.change_directory(call_id, raw_dir, reason)
  │       │
  │       ▼ EventHost → AppEvent::AgentHost(AgentHostEvent::ChangeDirectory)
  │       ▼ event/chat/cwd_switch.rs::handle(...)
  │           ├─ a. resolve_target_directory(current_cwd, raw_dir) → canonical PathBuf
  │           ├─ b. 若 target == current_cwd → 立即返回 NoOp（不写切换表、不弹窗）
  │           ├─ c. classify_cwd_target(...)（D3 七项免批规则）
  │           │      ├─ 内部/已批/FullAccess → 直接通过
  │           │      └─ 外部目录：
  │           │           ├─ escalation == Never → 立即拒绝 SandboxDenied
  │           │           └─ 交互式 → 复用 ApprovalState 入队 pane.lx.approvals
  │           │                用户 Approve → 记录 target 进 session approved_external_dirs
  │           │                用户 Deny / Esc → 返回 Denied
  │           ├─ d. 落库 persistence.record_cwd_switch(workspace, session_id, from, to, source="tool", injected_prompt="")
  │           ├─ e. 更新 AppState：pane.lx.cwd_switch.active_cwd = Some(to)
  │           │      sync_lx_mention_root / chat.set_project_root / refresh_lx_status
  │           └─ f. 按有效沙箱设置重建新 SandboxPlan::for_turn(&effective, &to) + 保留会话命令规则
  │                 回执 ChangeDirectoryOutcome::Moved { from, to, sandbox_plan }
  ├─ 4. agent_loop 收到 Moved：
  │       ├─ context.set_cwd(to.clone())              ← 本轮后续工具相对路径基准立刻切换
  │       └─ executor.update_sandbox_plan(sandbox_plan) ← 本轮后续 write/edit/exec_command 沙箱立刻切换
  └─ 5. commit_result → ToolExecutionResult::ChangeDirectory { from, to, changed, reason }
        → format_for_model + to_result_json + ToolDetailView::Cwd → UI 渲染非折叠工具卡片

路径 B：用户手动输入 /cd [path]（空闲态即时生效）
═══════════════════════════════════════════════════════════════════════════
用户在 lx 输入框选择 /cd（回显 "/cd " + 压暗提示 "[path]"）并输入路径按 Enter
  │
  ▼ app/update/chat/mod.rs::try_send（早于模型/发消息，位于 /rename 之后）
  ▼ app/update/chat/slash.rs::try_submit_cd_command
  ├─ 1. 解析 parse_cd_command(&input)
  ├─ 2. 忙碌检查：Streaming / Committing / Finishing / Compacting / session_busy
  │      → 阻止切换，弹 Warning Toast："Cannot change directory while a response is running"
  ├─ 3. 空参数处理：
  │      ├─ 当前已切离启动目录 → 目标设为 startup_cwd（重置）
  │      └─ 当前已在启动目录 → 保持 "/cd " + 弹 Warning Toast 提示输入路径
  ├─ 4. 派发 Effect::ChangeSessionCwd { pane, session_id, workspace, current_cwd, startup_cwd, raw_path }
  ▼ event/chat/cwd_switch.rs::handle_manual_cd(...)（后台/非阻塞校验 + 落库）
  ├─ 1. resolve_target_directory(current_cwd, raw_path) → 失败弹 Danger Toast，保留原目录
  ├─ 2. 若 target == current_cwd → 弹 Warning Toast "Already in <short_path>"
  ├─ 3. 清空输入框；更新 pane.lx.cwd_switch.active_cwd = Some(to)（若回到 startup 则置 None）
  │      + 加入 approved_external_dirs（用户手动切过去视作已批准）
  │      + sync_lx_mention_root + set_project_root
  ├─ 4. 若已有 session_id：
  │      ├─ 构造英文 <system-update> 注入文本（render_cwd_switch_update）
  │      ├─ 落库 persistence.record_cwd_switch(..., source="user", injected_prompt)
  │      └─ 同步同 session 全部窗格的 cwd_switch.switches → 时间线展示 ◆ Working directory
  └─ 5. 弹 lx 窗格内 Default Toast："Working directory: <short_to>"
```

> 注：如果用户处于**无消息草稿态**（`session_id == None`）执行 `/cd ../opencode-v2`，步骤 3 直接更新内存态 `pane.lx.cwd_switch.active_cwd = Some(to)` 并记录进 `approved_external_dirs`，输入框顶边与 `@` 提及根立刻生效；随后用户发送首条消息创建会话时（`event/chat/stream_start.rs` / `begin_turn`），自动把 `active_cwd` 写入新建的 `agent_session.cwd`。

---

## 4. 数据库 Schema 与持久化设计（v42）

### 4.1 Schema 变更（`SCHEMA_VERSION: 41 → 42`）

严格遵循 `src/db/migration.rs` 的增量幂等规范，不触碰外键关闭与整表重建：

1. `src/db/mod.rs:37`：`pub const SCHEMA_VERSION: i64 = 42;`
2. `src/db/migration/schema/recent.rs` 新增常量：

```rust
/// v42：会话工作目录切换记录表（与消息/notice/compact/model_switch/permission_switch 共用 sequence）。
pub(in crate::db::migration) const SCHEMA_V42_CWD_SWITCH: &str = r#"
CREATE TABLE IF NOT EXISTS agent_cwd_switch (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    from_cwd TEXT NOT NULL,
    to_cwd TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('user', 'tool')),
    injected_prompt TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);
CREATE INDEX IF NOT EXISTS idx_agent_cwd_switch_session_seq
    ON agent_cwd_switch(session_id, sequence);
"#;
```

3. `src/db/migration.rs` 在 `migrate()` 末尾追加：

```rust
if version < 42 {
    self.migrate_v42_cwd_switch()?;
}
```

```rust
/// v42：新增 `agent_session.cwd`（会话生效目录覆盖，NULL = 跟随启动工作区）
/// 与 `agent_cwd_switch` 目录切换时间线表。
fn migrate_v42_cwd_switch(&mut self) -> Result<()> {
    let transaction = self.write_transaction()?;
    if !column_exists(&transaction, "agent_session", "cwd")? {
        transaction.execute_batch("ALTER TABLE agent_session ADD COLUMN cwd TEXT;")?;
    }
    transaction.execute_batch(SCHEMA_V42_CWD_SWITCH)?;
    ensure_no_foreign_key_violation(&transaction)?;
    transaction.pragma_update(None, "user_version", 42)?;
    transaction.commit()?;
    Ok(())
}
```

4. `src/db/chat/mod.rs::next_session_sequence` 加入 `agent_cwd_switch`：

```rust
const SQL: &str = "SELECT COALESCE(MAX(sequence) + 1, 0) FROM (\
    SELECT sequence FROM agent_message WHERE session_id = ?1 UNION ALL \
    SELECT sequence FROM agent_session_notice WHERE session_id = ?1 UNION ALL \
    SELECT sequence FROM agent_compact_checkpoint WHERE session_id = ?1 UNION ALL \
    SELECT sequence FROM agent_model_switch WHERE session_id = ?1 UNION ALL \
    SELECT sequence FROM agent_permission_switch WHERE session_id = ?1 UNION ALL \
    SELECT sequence FROM agent_cwd_switch WHERE session_id = ?1)";
```

### 4.2 新增 `src/db/cwd_switch.rs`（核心数据结构与 CRUD）

为避免 `src/db/chat/rewind.rs`（992 行）和 `src/db/chat/fork.rs`（995 行）突破 1000 行上限，把所有 cwd 读写、rewind 事务内回滚、fork 边界推算与复制全部收敛到独立模块 `src/db/cwd_switch.rs`：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CwdSwitchSource {
    /// 用户手动 `/cd`。
    User,
    /// Agent 调用 `change_directory` 工具。
    Tool,
}

impl CwdSwitchSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Tool => "tool",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "user" => Some(Self::User),
            "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdSwitchRecord {
    pub id: String,
    pub sequence: i64,
    pub from_cwd: String,
    pub to_cwd: String,
    pub source: CwdSwitchSource,
    pub injected_prompt: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdSwitchCommit {
    pub session_id: String,
    pub from_cwd: String,
    pub to_cwd: String,
    pub source: CwdSwitchSource,
    pub injected_prompt: String,
}
```

关键方法与事务不变量：
- `session_cwd(&self, workspace: &Path, session_id: &str) -> Result<Option<PathBuf>>`
- `set_session_cwd(&self, workspace: &Path, session_id: &str, cwd: Option<&Path>) -> Result<()>`
- `cwd_switches(&self, workspace: &Path, session_id: &str) -> Result<Vec<CwdSwitchRecord>>`
- `record_cwd_switch(&self, workspace: &Path, commit: &CwdSwitchCommit) -> Result<Option<CwdSwitchRecord>>`：
  - 使用 `self.write_transaction()`（避免 `sandbox.rs` 的 `unchecked_transaction` 隐患）；
  - 校验会话归属 `(external_id, workspace_id)`；
  - 更新 `agent_session.cwd = commit.to_cwd`；
  - 若 `from_cwd == to_cwd` 或会话消息数为 0 且 `source == User`：不插时间线行，直接提交并返回 `Ok(None)`；
  - 否则分配 `sequence = next_session_sequence(&tx, &commit.session_id)?`、生成 `id = new_external_id("csw")`、插入 `agent_cwd_switch` 并提交返回 `Ok(Some(record))`。
  - **关键细节**：`source == Tool` 时在工具执行中已经存在当前轮的 user/assistant 消息（`message_count >= 1`），必写时间线行，确保 `/rewind` 与 `/fork` 能精确还原工具触发的目录变化；同时 `injected_prompt` 置空（避免和工具输出重复注入模型）。

### 4.3 `/rewind` 回滚与 `/fork` 分叉（D9）

1. **`rollback_cwd_switch_in_tx`**（供 `src/db/chat/rewind.rs::commit_rewind` 在同一事务中调用）：
   - 删除前先查被删区间的首条切换 `from_cwd`：`SELECT from_cwd FROM agent_cwd_switch WHERE session_id = ?1 AND sequence >= ?2 ORDER BY sequence ASC, id ASC LIMIT 1`；
   - 执行 `DELETE FROM agent_cwd_switch WHERE session_id = ?1 AND sequence >= ?2`；
   - 会话存活时查剩余最新一条切换 `to_cwd`：`SELECT to_cwd FROM agent_cwd_switch WHERE session_id = ?1 ORDER BY sequence DESC, id DESC LIMIT 1`；
   - 若 `surviving_to.or(deleted_first_from)` 有值：回写 `UPDATE agent_session SET cwd = ?1 WHERE external_id = ?2`（注：若回滚回启动目录也可保留路径字符串，运行时按 canonical 与 `startup_cwd` 比较即识别为未切离）；
   - 事件层 `src/event/chat/rewind.rs` 在加载 `RewindView`（新增 `cwd: Option<PathBuf>` 与 `cwd_switches: Vec<CwdSwitchRecord>` 字段）后，调用 `update::sync_session_cwd_after_rewind(...)`，同步更新同会话全部窗格的 `active_cwd`、`switches`、**并清空 `approved_external_dirs`**，刷新 `@` 提及根与 `project_root`。

2. **`resolve_effective_cwd_for_fork` 与 `copy_cwd_switches_for_fork`**（供 `src/db/chat/fork.rs::copy_fork_rows` 调用）：
   - 拉取源会话快照时顺带读 `cwd` 列；
   - 若 `boundary < i64::MAX`：优先取 `sequence < boundary` 最后一条 `to_cwd`，其次取 `sequence >= boundary` 首条 `from_cwd`，均无则沿用源会话 `cwd`；若 `boundary == i64::MAX` 直接沿用源会话 `cwd`；
   - 新会话 `INSERT INTO agent_session(..., cwd, ...)` 写入推算出的 `effective_cwd`；
   - 复制 `[0, boundary)` 区间内的 `agent_cwd_switch` 记录到新会话（重新生成 `new_external_id("csw")`，保留原 `sequence`、`from_cwd`、`to_cwd`、`source`、`injected_prompt`、`created_at_ms`）。

### 4.4 `/resume` 加载与失效回退（D8）

在 `src/db/service/chat_load.rs::load_chat_session_into_pane` 中：

```rust
let persisted_cwd = self
    .with_db(|db| db.session_cwd(workspace, session_id))
    .flatten();
let cwd_switches = self
    .with_db(|db| db.cwd_switches(workspace, session_id))
    .unwrap_or_default();
let startup_cwd = state.workspace_cwd_for_pane(pane);

// D8：校验已保存目录是否仍然存在；不存在则回退到启动目录并弹 Warning Toast。
let (effective_cwd, missing_saved_cwd) = match persisted_cwd {
    Some(saved) if saved.is_dir() => {
        let canonical = std::fs::canonicalize(&saved).unwrap_or(saved);
        if startup_cwd
            .as_deref()
            .is_some_and(|start| paths_same(&canonical, start))
        {
            (None, None)
        } else {
            (Some(canonical), None)
        }
    }
    Some(missing) => (None, Some(missing)),
    None => (None, None),
};
```

- 若 `missing_saved_cwd` 为 `Some(missing)`：
  - 将 `pane.lx.cwd_switch.active_cwd` 置 `None`（即回退到启动目录）；
  - 同步把 `agent_session.cwd` 在 DB 清为 `NULL`（或保留下次切回时覆盖——建议不静默改写旧历史，只在内存中回退并在下次发消息/切换时自然生效，或更新 `agent_session.cwd = NULL` 避免每次重新打开重复报错；**推荐更新 `agent_session.cwd = NULL`**，防止重复告警）；
  - 在当前 `lx` 窗格内弹出 Warning Toast：`text::cwd::saved_dir_missing_toast(&missing, startup_cwd.as_deref())`（如 `"Saved directory missing; reverted to ~/projects/lx-tui"`）。
- 同步调用 `update::sync_lx_mention_root(state, pane)` 与 `pane.lx.chat.set_project_root(state.session_cwd_for_pane(pane).or_else(|| state.project_root_for_pane(pane)))`。
- 恢复内存态已批准列表：把 `effective_cwd`（若为 `Some`）及历史 `cwd_switches` 中已发生过且仍存在的 `to_cwd` 恢复为当前会话有效目录（仅把当前 `effective_cwd` 视作当前可写根，历史旧外部目录切回去仍需确认或仅当前 `effective_cwd` 加入 `approved_external_dirs`——**仅把当前 `effective_cwd` 放进 `approved_external_dirs`**，符合最小权限原则）。

---

## 5. Agent 工具、沙箱权限与同轮热更新设计

### 5.1 工具规格与工具面（D4 / D5）

1. **`src/chat/tools/schema.rs`**：`TOOLS: [ToolSpec; 20]` 新增 `change_directory`（紧跟 `write` / `exec_command` 区域，或置于 `curr_time` 后）：

```rust
ToolSpec::new(
    "change_directory",
    "Move the current session's working directory to another existing directory. \
     In workspace-write mode, file modifications (write, edit) and sandboxed shell writes \
     are only permitted inside the active working directory; call this tool before modifying \
     files in another repository, subdirectory, or git worktree. Moving replaces the active \
     writable root with the destination directory (the previous directory loses default write \
     access until you move back). Switching outside the startup workspace or sibling git \
     worktrees requires user approval. Takes effect immediately for subsequent tool calls in \
     the same turn.",
    change_directory_parameters,
),
```

```rust
fn change_directory_parameters() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "directory": {
                "type": "string",
                "minLength": 1,
                "description": "Target directory path, relative to the current working directory, absolute, or prefixed with ~."
            },
            "reason": {
                "type": "string",
                "description": "Optional brief explanation of why the working directory needs to change (shown if approval is required)."
            }
        },
        "required": ["directory"],
        "additionalProperties": false
    })
}
```

2. **`src/chat/agent/mod.rs`**（D5）：
   - `MAIN_TOOLS`: 18 → **19**（加入 `"change_directory"`）
   - `HYBRID_MAIN_TOOLS`: 19 → **20**（加入 `"change_directory"`）
   - `EXEC_MAIN_TOOLS`: 17 → **18**（加入 `"change_directory"`）
   - `EXPLORER_TOOLS`(3) / `EXECUTOR_TOOLS`(7) / `EXECUTOR_COORDINATOR_TOOLS`(15) / `MONITOR_TOOLS`(4) / `BTW_TOOLS`(3)：**保持不变**，不含 `change_directory`。
   - `PARALLEL_SAFE_TOOL_NAMES`（`src/chat/tools/types.rs:29`）：**不加入** `change_directory`，保证它恒为串行执行！

3. **系统提示词更新（`src/chat/prompt.rs`）**：
   - `PROMPT_VERSION`: `"lx-21"` → `"lx-22"`；
   - `# Tools` 段工具清单加入 `` `change_directory` ``，并加一句英文规则：
     `- Relative paths resolve against the current session working directory; absolute paths are used verbatim. In workspace-write mode, call \`change_directory\` before modifying files in another directory (moving replaces the active writable root).`
   - 确认 `LX_SYSTEM_PROMPT.len() < 13_312` 与 `system_prompt().len() < 16_384` 及首段 UTF-16 ≤ 2000 约束全部保持通过。

4. **沙箱写拒绝报错引导（`src/chat/tools/sandbox_gate.rs`）**：
   - 在 `WorkspaceWrite` 模式下拒绝写入外部路径时，提示模型可先调用 `change_directory`：
   ```rust
   fn outside(path: &Path) -> ToolFailure {
       ToolFailure::new(
           ToolErrorCode::SandboxDenied,
           format!(
               "path \"{}\" is outside the writable roots of the current sandbox mode. \
                Call change_directory to switch the working directory before modifying files there.",
               path.display()
           ),
       )
   }
   ```

### 5.2 路径解析与 D3 分层授权算法

新增公共模块 `src/chat/tools/cwd.rs`（约 180 行，零 UI 依赖，纯函数易单测）：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDirectoryArgs {
    pub directory: String,
    pub reason: Option<String>,
}

/// 解析参数 JSON（严格校验必填非空 `directory` 与禁止未知字段）。
pub fn parse_change_directory_args(arguments_json: &str) -> Result<ChangeDirectoryArgs, ToolFailure> { ... }

/// 把原始目录字符串（支持 `~`、相对路径、绝对路径）解析并规范化为真实存在的目录路径。
pub fn resolve_target_directory(current_cwd: &Path, raw: &str) -> Result<PathBuf, ToolFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ToolFailure::new(
            ToolErrorCode::InvalidArguments,
            "directory path cannot be empty",
        ));
    }
    let expanded = expand_tilde(trimmed)?; // 复用/对齐 config::sandbox 的 ~ 展开，不硬编码 HOME
    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        current_cwd.join(expanded)
    };
    let metadata = std::fs::metadata(&candidate).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => ToolFailure::new(
            ToolErrorCode::NotFound,
            format!("directory does not exist: {}", candidate.display()),
        ),
        std::io::ErrorKind::PermissionDenied => ToolFailure::new(
            ToolErrorCode::PermissionDenied,
            format!("directory is not accessible: {}", candidate.display()),
        ),
        _ => ToolFailure::new(
            ToolErrorCode::Io,
            format!("failed to inspect directory {}: {err}", candidate.display()),
        ),
    })?;
    if !metadata.is_dir() {
        return Err(ToolFailure::new(
            ToolErrorCode::InvalidArguments,
            format!("path is not a directory: {}", candidate.display()),
        ));
    }
    std::fs::canonicalize(&candidate).map_err(|err| {
        ToolFailure::new(
            ToolErrorCode::Io,
            format!("failed to resolve directory {}: {err}", candidate.display()),
        )
    })
}
```

**D3 分层免批判定函数**（纯函数，可在 `event` 层和 `exec` 层共享）：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CwdAuthorization {
    /// 与当前目录相同，无需切换。
    Unchanged,
    /// 命中内部/白名单/已批准条件，免审批直接放行。
    AutoAllowed,
    /// 外部目录，需要用户审批。
    RequiresApproval,
}

pub struct CwdAuthContext<'a> {
    pub current_cwd: &'a Path,
    pub startup_cwd: Option<&'a Path>,
    pub sibling_worktrees: &'a [PathBuf],
    pub session_approved_dirs: &'a [PathBuf],
    pub extra_writable_roots: &'a [PathBuf],
    pub sandbox_mode: SandboxMode,
    pub sandbox_allow_all: bool,
}

pub fn classify_cwd_target(target: &Path, ctx: &CwdAuthContext<'_>) -> CwdAuthorization {
    let target = canonical_or_self(target);
    let current = canonical_or_self(ctx.current_cwd);
    if target == current {
        return CwdAuthorization::Unchanged;
    }
    if ctx.sandbox_mode == SandboxMode::DangerFullAccess || ctx.sandbox_allow_all {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .startup_cwd
        .is_some_and(|root| target.starts_with(canonical_or_self(root)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .sibling_worktrees
        .iter()
        .any(|wt| target.starts_with(canonical_or_self(wt)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .session_approved_dirs
        .iter()
        .any(|dir| target.starts_with(canonical_or_self(dir)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .extra_writable_roots
        .iter()
        .any(|root| target.starts_with(canonical_or_self(root)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    CwdAuthorization::RequiresApproval
}
```

> 同仓库 worktree 获取：复用现有 `crate::git` 模块的 `git worktree list --porcelain`（在 `tokio::task::spawn_blocking` 中查询，不阻塞 TUI 事件循环）。注意若非 git 仓库返回空列表，不影响判定。

### 5.3 同轮热更新机制（D6：`ModelContext.cwd` + `AgentTools` `SandboxPlan`）

1. **`src/chat/agent_loop/context.rs`**：

```rust
/// 切换当前轮的生效工作目录（由 `change_directory` 工具在校验/审批通过后调用）。
pub(super) fn set_cwd(&mut self, cwd: PathBuf) {
    self.cwd = cwd;
}
```

2. **`src/chat/agent_loop/executor.rs` & `src/chat/agent_loop/tool_executor.rs`**：
   - 将 `AgentTools.sandbox` 从 `SandboxPlan` 改为 `Arc<std::sync::RwLock<SandboxPlan>>`：
     - `sandbox_plan(&self) -> Option<SandboxPlan>`：短锁读取并 `.clone()`（不跨 `.await`）；
     - 新增 `fn update_sandbox_plan(&self, _plan: SandboxPlan) {}` 到 `ToolExecutor` trait，在 `AgentTools` 中短写锁替换 `*guard = plan`。
     - `execute_file` 与 `execute_process` 每次取 `self.sandbox_snapshot().policy_view()` / `self.sandbox_snapshot()`，立刻拿到新目录的 `SandboxPlan`！
   - 注意：`sandbox_decision.rs` 中 `let Some(plan) = executor.sandbox_plan()` 拿到的是值 `SandboxPlan`（原本是 `&SandboxPlan`），仅需把内部引用签名调整为 `&plan`，改动极小且零生命周期复杂度。

3. **`AgentHostRequest::ChangeDirectory`**（`src/chat/agent_loop/mod.rs` & `src/event/chat/host.rs`）：

```rust
/// 主会话切换工作目录请求（由 `change_directory` 工具触发）。
ChangeDirectory {
    call_id: String,
    current_cwd: PathBuf,
    directory: String,
    reason: Option<String>,
    reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
},
```

```rust
#[derive(Debug, Clone)]
pub enum ChangeDirectoryHostOutcome {
    /// 目标与当前目录相同（无操作）。
    Unchanged { directory: PathBuf },
    /// 已校验/批准并落库，携带本轮新 `SandboxPlan` 供立即热替换。
    Moved {
        from: PathBuf,
        to: PathBuf,
        sandbox_plan: crate::chat::sandbox::SandboxPlan,
    },
    /// 工具业务级失败（路径不存在、非目录、用户拒绝审批、非交互拒绝等）。
    Rejected(crate::chat::tools::ToolFailure),
}
```

4. **串行执行流程（新增 `src/chat/agent_loop/cwd_switch.rs`）**：
   - 在 `agent_loop/mod.rs` 串行分派中拦截 `call.name == "change_directory"`：
     1. 先调 `parse_change_directory_args(&call.arguments_json)`；失败直接产 `ToolExecutionResult::Failed`；
     2. 调用 `host.change_directory(call.call_id, context.cwd().to_path_buf(), args.directory, args.reason).await`；
     3. 匹配结果：
        - `Ok(Moved { from, to, sandbox_plan })` → 立刻执行 `context.set_cwd(to.clone())` 与 `executor.update_sandbox_plan(sandbox_plan)`，构造 `ToolExecutionResult::ChangeDirectory { from, to, changed: true, reason: args.reason }`；
        - `Ok(Unchanged { directory })` → 构造 `ToolExecutionResult::ChangeDirectory { from: directory.clone(), to: directory, changed: false, reason: args.reason }`；
        - `Ok(Rejected(failure))` → `failure.into_result(Vec::new())`；
        - `Err(HostError::Cancelled)` → 按取消结算（返回 `TurnSummary::interrupted`）；
        - `Err(HostError::Failed { code })` → 构造 `ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new())`。
   - **`ExecHost`（`src/chat/agent/exec/runner.rs`）处理**：
     - 同样调用 `resolve_target_directory` + `classify_cwd_target`；
     - `Unchanged` → `Unchanged`；
     - `AutoAllowed` → 更新 DB `record_cwd_switch(source = Tool)` + 重建 `exec_sandbox_plan(..., &to)` + 返回 `Moved`；
     - `RequiresApproval` → 返回 `Rejected(ToolFailure::new(ToolErrorCode::SandboxDenied, "changing working directory to external path requires interactive approval"))`（严格符合 D3/D5）。

5. **工具结果序列化与模型文本（`src/chat/tools/types.rs` & `output.rs`）**：
   - `ToolExecutionResult` 新增变体：
     ```rust
     ChangeDirectory {
         from: PathBuf,
         to: PathBuf,
         changed: bool,
         reason: Option<String>,
     },
     ```
   - `format_for_model`：
     - `changed == true`：`"Changed working directory from {from} to {to}. Relative paths and workspace-write permissions now apply to {to}; the previous directory is no longer writable unless you switch back."`
     - `changed == false`：`"Working directory is already {to}."`
   - `to_result_json`：`{"from": "...", "to": "...", "changed": true|false, "reason": "..."}`
   - `to_summary`：`ToolSummary { path: Some(to.display().to_string()), ..Default::default() }`

6. **跨轮上下文注入（`src/chat/context/switches.rs` & `src/chat/agent/cwd_switch.rs`）**：
   - `AssemblyInput` 新增 `pub cwd_switches: &'a [crate::db::chat::CwdSwitchRecord]`；
   - `collect_retained_updates` 增加对 `cwd_switches` 的合并（`order = 2`，仅包含 `!injected_prompt.trim().is_empty()` 的记录，即手动 `/cd` 产生的 `<system-update>`）；
   - `stream_start.rs` 在装配本轮 `<environment_context>` 时：
     - `<workspace_root>` 保持启动工作区或当前 cwd？**明确**：`<workspace_root>` 填启动工作区 `startup_cwd`，`<cwd>` 填当前生效 `session_cwd`，`push_sandbox_xml` 的锚点使用 `session_cwd`！这样模型既清楚原始项目根，也清楚当前 `<cwd>` 和最新的 `<writable_root>`，且 `build_turn_context_delta` 会在目录变化时自动注入新的 `<turn_context>`！
   - `src/chat/agent/cwd_switch.rs` 新增 `render_cwd_switch_update(from, to, sandbox, startup_workspace) -> String`（纯英文，对齐 `permission_switch.rs`）：
     ```text
     The user changed the session working directory from "{from}" to "{to}".
     Relative paths now resolve against "{to}". In workspace-write mode, file writes are permitted in "{to}" and no longer permitted in "{from}" unless switched back.
     <sandbox ...>...</sandbox>
     ```

---

## 6. 外部目录审批流设计（复用 `ApprovalState`）

为了零额外弹窗样式、保持全 TUI 交互一致，完全复用 `lx` 现有的底部内联审批面板：

1. **`src/chat/sandbox.rs`**：
   - `SandboxApprovalKind` 新增变体：
     ```rust
     /// 模型请求将工作目录切换到外部目录（D3）。
     ChangeDirectory,
     ```
   - `SandboxApprovalKind::as_str`: `Self::ChangeDirectory => "change_directory"`
   - `SandboxApprovalRequest` 新增可选字段（或复用既有字段）：
     - 为避免语义混淆，新增 `pub from_cwd: Option<String>`（仅 `ChangeDirectory` 填充原目录，`cwd` 字段放目标目录 `to_cwd`，`justification` 字段放模型的 `reason`）。
   - `SandboxApprovalRequest::can_approve_for_session`: `ChangeDirectory` 返回 `false`（因为 `Approve` 本身就已经是本会话内生效的外部目录批准，不需要分 “once” 和 “for session” 两个令人困惑的按钮）。

2. **`src/app/state/lx/approval.rs`**：
   - `sandbox_options()` 针对 `SandboxApprovalKind::ChangeDirectory` 返回 3 项：
     1. `Approve & move`（preview: `"this session"`，action: `Decision(SandboxApprovalDecision::Once)`）
     2. `Allow all for this session`（preview: `"memory only"`，action: `AllowAllForSession`）
     3. `Deny`（preview: `""`，action: `Decision(SandboxApprovalDecision::Denied)`）
   - 键盘快捷键：复用 `y`（Approve）、`A`（Allow all）、`n` / `Esc`（Deny）、`↑/↓` + `Enter`/`Tab`。

3. **`src/ui/main_content/lx/approval.rs` & `src/ui/text/sandbox.rs`**：
   - 标题：`LX_APPROVAL_CHANGE_DIR = "Directory switch approval"`
   - 上下文行（`change_directory_context`）：
     - `From:` `<from_cwd>`
     - `To:` `<to_cwd>`（`emphasized` — 高度受限时永不裁剪）
     - `Reason:` `<justification>`（非空时显示）
   - 底栏：`LX_APPROVAL_FOOTER_ONCE`（`"↑↓ select · ↵ confirm · y/A/n · esc deny"`）。

4. **异步等待与回执（`src/event/chat/cwd_switch.rs` + `src/event/chat/approval.rs`）**：
   - 审批面板挂起时，`event/chat/cwd_switch.rs` 把一个内部 `oneshot::Receiver<Result<SandboxApprovalDecision, HostError>>` 交由 `approval::request(...)` 登记到 `streams.approvals` 与 `pane.lx.approvals`；
   - 后台任务 `await` 审批结果后，再通过内部事件（如 `AppEvent::AgentHost(AgentHostEvent::FinishChangeDirectory { .. })`）回到事件循环主线程完成：
     - 若 `Once | ForSession`：把 `target` 加入 `pane.lx.cwd_switch.approved_external_dirs`，执行落库 + 状态更新 + 重建 `SandboxPlan` → 回执 `Moved`；
     - 若 `Denied`：回执 `Rejected(ToolFailure::new(ToolErrorCode::SandboxDenied, "the user denied changing the working directory."))`；
     - 若 `Err(Cancelled)`（用户停止/切会话/关窗格）：回执 `Err(HostError::Cancelled)`。
   - **并发与取消安全**：如果用户在审批期间停止会话或切换会话，`streams.approvals` 被 `wake_approval` / `cancel` 触发 `Err(Cancelled)`，不会留下孤儿任务，也不会改写新会话的 `cwd`！

---

## 7. 手动 `/cd` 斜杠命令设计（对齐 `/rename` 交互）

用户明确要求：**使用 `/cd` 后，需要在 `cd` 后面添加提示，参考 `/rename` 的交互逻辑**。

### 7.1 命令注册与解析（`src/app/state/lx/slash.rs` & `parse.rs`）

1. `SlashCommand` 新增变体 `Cd`：
   - 加入 `SlashCommand::ALL`（Native / Hybrid 可用；AI Web / Automation 不暴露，因为它们不操作本地沙箱目录）；
   - `name()` → `"cd"`
   - `aliases()` → `&["dir", "cwd"]`
   - `text()` → `"/cd"`
   - `description()` → `text::LX_CD_COMMAND_DESC`（`"Change the session working directory"`）
   - `echo_prefix()` → `Some("/cd ")`（与 `Rename => Some("/rename ")` 完全同构！）
   - `argument_hint()` → `Some(text::LX_CD_ARG_HINT)`（`"[path]"`，与 `Rename => Some("[name]")` 完全同构！）

2. **`active_argument_hint_for`（`src/app/state/lx/slash/parse.rs:83`）**：
   - 将 `[SlashCommand::Rename, SlashCommand::Btw]` 扩展为 `[SlashCommand::Rename, SlashCommand::Btw, SlashCommand::Cd]`！
   - 效果：输入框为 `"/cd "`（或 `"/dir "` / `"/cwd "` + 空格且无参数）时，`src/ui/main_content/lx/input.rs:218-249` 自动在光标后渲染压暗的 `[path]` 幽灵提示！

3. **`parse_cd_command(input: &str) -> Option<&str>`（`src/app/state/lx/slash/parse.rs`）**：
   - 完全镜像 `parse_rename_command`：拒绝多行，匹配 `cd` / `dir` / `cwd` 关键词 + 空尾或空白分隔，返回 `Some(rest.trim())`。

4. **面板采纳（`src/app/update/chat/slash.rs:632-662`）**：
   - 因为 `SlashCommand::Cd.echo_prefix()` 返回 `Some("/cd ")`，现有通用 `echo_prefix` 逻辑自动生效：
     - 独立行上按 `Enter` / `Tab` / 鼠标点击 `/cd` → `target.lx.replace_input("/cd ")` 并关闭面板，输入框立刻显示 `> /cd [path]`；
     - 非独立行上触发 → 弹 Warning Toast `text::LX_CD_STANDALONE_FAILED`（`"Run /cd on its own line"`）。

### 7.2 提交与执行（`try_submit_cd_command`）

在 `src/app/update/chat/mod.rs::try_send` 中紧跟 `try_submit_rename_command` 之后调用 `slash::try_submit_cd_command(state, pane)`：

1. 检查 `pane.view == PaneView::Lx && !pane.lx.shell_mode()` 且 `parse_cd_command(&input)` 返回 `Some(raw_path)`；
2. **忙碌检查**（保护运行中的工具批次不被中途抽走目录）：
   - 若 `!pane.lx.chat.request.can_send() || pane.lx.compact.is_running() || session_busy`：
     - 弹 Warning Toast `text::LX_CD_BUSY`（`"Cannot change directory while a response is running"`），保留输入不破坏草稿，返回 `true`。
3. **空参数分支**：
   - 若 `raw_path.is_empty()`：
     - 如果当前已切离启动目录（`pane.lx.cwd_switch.active_cwd.is_some()`）→ 目标路径取 `startup_cwd`（一键重置回启动目录）；
     - 否则（已在启动目录）→ 像 `/rename` 空参数一样保持 `"/cd "` 与 `[path]` 幽灵提示，并弹 Warning Toast `text::LX_CD_EMPTY_AT_STARTUP`（`"Already in startup directory; enter a path to switch"`），返回 `true`。
4. **正常提交**：
   - 派发 `Effect::ChangeSessionCwd { pane, session_id, workspace, startup_cwd, current_cwd, raw_path, draft_revision }`（携带 `target.lx.revision()`），由事件层在后台解析路径/落库/回填 UI 与 Toast（不阻塞事件循环，路径错误时不清空输入，校验通过且 `target_pane.lx.revision() == draft_revision` 时清空输入框并同步显示新路径，避免异步返回误清用户并发编辑的草稿或 `!` Shell 输入）。
   - 优化体验：路径无效（如目录不存在）时**保留用户的 `/cd <bad_path>` 输入**方便直接修改拼写，并弹 Danger Toast 显示具体错误原因；切换成功时清空输入框并弹 Default Toast！

---

## 8. `src/ui/main_content/lx/` UI 呈现与交互细节（D7）

### 8.1 输入框顶部横线左侧常驻路径显示（`src/ui/main_content/lx/input.rs`）

当前主对话输入框顶部横线（`rect.y`）布局：
```text
未切离启动目录（muted 压暗）：
─~/projects/agent/lx-tui───────────────────────Workspace Write─

切离启动目录后（accent 青色高亮）：
─~/projects/agent/opencode-v2──────────────────Workspace Write─
```

布局算法与碰撞保护（`input::draw_top_rule_labels`）：
1. 先按现有逻辑计算并绘制右侧权限标签（`Workspace Write` 或 `Workspace Write · Auto-approve`），拿到它占用的精确左边界 `right_label_x`（若宽度不足未绘制，则 `right_label_x = rect.right()`）；
2. 计算左侧路径可用预算：
   - 左侧起止：`start_x = rect.x + 1`（保留 1 列引导 `─`，严格遵守 `tui-design-requirements.md` §配色与样式的规则行外端保留 1 格 `─` 规范）；
   - 右侧保留至少 `2` 列 `─` 间隔：`max_w = right_label_x.saturating_sub(start_x).saturating_sub(2)`；
   - 若 `max_w < 4`：直接隐藏路径标签，绝不与右侧权限标签重叠！
3. 格式化路径：`abbreviate_home(cwd)`（将 `$HOME` 前缀替换为 `~`），超出 `max_w` 时使用 `truncate_middle_to_width(&display, max_w)`（保留路径首尾，如 `~/…/opencode-v2`）；
4. 样式：`is_switched == true` 用 `style::lx_cwd_switched()`（`style::accent()`），`is_switched == false` 用 `style::muted()`；
5. 作用域保护：仅在主对话局部入口（`lx.entry.uses_local_chat()`）绘制，不影响 `BTW` / `Subagent` 子面板的 `─BTW─` / `─Subagent─` 左标签。

### 8.2 Agent `change_directory` 工具卡片（直接展示，不纳入折叠组）

1. **禁止纳入折叠摘要组**：在 `src/app/state/lx/chat/queries.rs::is_summary_collapsible_tool_name` 中把 `"change_directory"` 加入排除列表（与 `edit` / `write` / `ask` / `update_plan` 同级），确保用户一眼看见目录边界变更。
2. **禁止与其它工具合并分组**：在 `src/ui/main_content/lx/history/tool/group.rs::is_groupable` 中排除 `"change_directory"`（每次目录切换独立成卡）。
3. **卡片数据结构（`src/app/state/lx/chat/tool_view.rs`）**：
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct CwdToolDetailView {
       pub from: String,
       pub to: String,
       pub changed: bool,
       pub reason: Option<String>,
   }
   ```
   加入 `ToolDetailView::Cwd(CwdToolDetailView)`，由 `event/chat/tool_calls.rs::detail_of` 优先从落库 `result_json` 解码（必要时回退内存枚举字段，实时与历史重载同口径）。
4. **卡片渲染（新增 `src/ui/main_content/lx/history/tool/cwd.rs`）**：
   - 标题行：走通用 `header_with_verb`，只保留方块、动词与可选状态（`■ Change directory` / `■ Change directory · already in directory` / `□ Change directory · running` / `■ Change directory · failed`），不把长路径直接拼接在 `■ Change directory` 旁边；
   - 树体（直接完整展示，无隐藏折叠区，`card_regions` 返回空且 `^o` 为 no-op）：
     ```text
     ■ Change directory
       ├─ reason: Verify change_directory tool works
       ├─ from: ~/projects/agent/lx-tui/.worktrees/lx-change-directory
       └─ to: ~/projects/agent/lx-tui/.worktrees/lx-change-directory/.verify-d8-temp
     ```
     - 若 `reason` 非空，固定在工具名称下方第 1 行展示 `├─ reason: <reason>`，且**仅 `reason` 行使用浅黄参数色 `style::chat_tool_param()`**；
     - 随后 `├─ from: <abbreviated_from>` 与 `└─ to: <abbreviated_to>` 使用压暗灰 `style::muted()`（运行中未结算时提前显示 `reason` 与 `to`；无 `reason` 时仅展示 `from:` 与 `to:`）；
   - `verb_label("change_directory")` → `text::agent::VERB_CHANGE_DIR`（`"Change directory"`）。

### 8.3 手动 `/cd` 系统事件卡片（对齐 `/permission`）

1. **状态结构体（新增 `src/app/state/lx/cwd_switch.rs`）**：
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct CwdSwitchNoticeView {
       pub id: String,
       pub sequence: i64,
       pub from_cwd: String,
       pub to_cwd: String,
       pub source: crate::db::chat::CwdSwitchSource,
       pub injected_prompt: String,
       pub created_at_ms: i64,
   }

   #[derive(Debug, Clone, Default, PartialEq, Eq)]
   pub struct LxCwdSwitch {
       /// 当前会话生效目录覆盖；`None` 表示与启动工作区一致。
       pub active_cwd: Option<std::path::PathBuf>,
       /// 本会话内已获用户批准的外部目录（规范化路径，内存态，`/rewind` 与切会话清空）。
       pub approved_external_dirs: Vec<std::path::PathBuf>,
       /// 持久化的目录切换时间线记录（`User` 项在 UI 渲染系统提示卡，`Tool` 项仅用于回放/回滚）。
       pub switches: Vec<CwdSwitchNoticeView>,
       /// 展开的系统提示卡 ID 列表。
       pub expanded: Vec<String>,
   }
   ```
   - `Lx`（`src/app/state/lx.rs`）仅新增一个字段 `pub cwd_switch: LxCwdSwitch`（严控 `lx.rs` 在 1000 行以内）。
2. **时间线合并与渲染**：
   - `HistorySource` 新增 `pub cwd_switches: &'a [CwdSwitchNoticeView]` 与 `pub cwd_switch: &'a LxCwdSwitch`；
   - `history/timeline.rs` 在合并时间线时，**仅将 `source == CwdSwitchSource::User` 的项加入 `TimelineEntry::CwdSwitch { first, last, count }`**（连续多次 `/cd` 自动合并为 `xN`，与 `PermissionSwitch` 完全同构；`source == Tool` 的项跳过，避免与 `■ Change directory` 工具卡重复）；
   - 新增 `src/ui/main_content/lx/history/cwd_switch.rs`（约 80 行），使用 `SystemCard` 渲染：
     - 标题：`◆ Working directory`（多次合并显示 `◆ Working directory · xN`）
     - 元信息行 1：`cwd: ~/projects/opencode-v2 · 14:25`
     - 元信息行 2：`switched ~/projects/lx-tui → ~/projects/opencode-v2`
     - 折叠正文（点击可展开）：压暗 markdown 渲染的 `injected_prompt`。
   - 同步接入 `CardKind::CwdSwitch`、`BlockSource::CwdSwitch`、`cache/signature.rs` 指纹与点击切换逻辑。

---

## 9. 模块归属与文件行数预算

严格遵循 `docs/standards/code-writing-standards.md`（生产文件 ≤ 1000 行、测试文件镜像子模块且 ≤ 1500 行）：

| 层级 | 文件 | 变更类型 | 预计行数 | 说明 |
| --- | --- | --- | --- | --- |
| DB | `src/db/mod.rs` | 修改 | ~970 | `SCHEMA_VERSION = 42`，注册 `mod cwd_switch;` |
| DB | `src/db/migration.rs` | 修改 | ~922 | 新增 `migrate_v42_cwd_switch` |
| DB | `src/db/migration/schema/recent.rs` | 修改 | ~572 | 新增 `SCHEMA_V42_CWD_SWITCH` |
| DB | `src/db/cwd_switch.rs` + `cwd_switch/tests.rs` | **新增** | ~280 / ~420 | CRUD、rewind 事务回滚、fork 推算与复制 + 完整单测 |
| DB | `src/db/chat/mod.rs` / `rewind.rs` / `fork.rs` | 修改 | ~994 / ~996 / ~999 | 极简 2–4 行委托调用，绝不超 1000 行 |
| DB Service | `src/db/service.rs` / `chat.rs` / `chat_load.rs` | 修改 | ~815 / ~940 / ~270 | `RewindView` 增字段、`/resume` 校验回退与持久化 |
| Chat Tools | `src/chat/tools/cwd.rs` + `cwd/tests.rs` | **新增** | ~220 / ~300 | 参数解析、路径规范化、D3 分层授权算法 + 单测 |
| Chat Tools | `src/chat/tools/schema.rs` / `types.rs` / `output.rs` / `sandbox_gate.rs` | 修改 | ~755 / ~605 / ~855 / ~106 | 注册第 20 号工具、序列化、沙箱拒绝提示 |
| Chat Agent | `src/chat/agent/mod.rs` / `cwd_switch.rs`（**新增**） / `prompt.rs` | 修改/新增 | ~935 / ~55 / ~645 | `ToolSurface` 开放范围、`<system-update>` 文案、`lx-22` |
| Chat Loop | `src/chat/agent_loop/cwd_switch.rs`（**新增**） / `mod.rs` / `context.rs` / `executor.rs` / `tool_executor.rs` / `sandbox_decision.rs` | 修改/新增 | ~160 / ~980 / ~290 / ~675 / ~120 / ~385 | `AgentHostRequest::ChangeDirectory`、串行执行、`RwLock<SandboxPlan>` 热替换 |
| Chat Context | `src/chat/context/mod.rs` / `switches.rs` | 修改 | ~995 / ~105 | `cwd_switches` 纳入 `retained_updates` |
| Exec CLI | `src/chat/agent/exec/runner.rs` | 修改 | ~925 | `ExecHost` 处理 `ChangeDirectory`（内部放行、外部拒绝） |
| Event | `src/event/chat/cwd_switch.rs`（**新增**） / `host.rs` / `mod.rs` / `stream_start.rs` / `tool_calls.rs` / `approval.rs` / `rewind.rs` / `subagent/runner.rs` / `btw/run.rs` / `user_shell.rs` | 修改/新增 | ~340 / ~255 / ≤1000* / ~555 / ~645 / ~525 / ~515 / ~1005 / ~245 | 事件处理、异步审批闭环、子 Agent/BTW/shell cwd 同步（*顺手把 `event/chat/mod.rs` 超出的少量辅助抽至子模块或保持净降） |
| App State | `src/app/state/lx/cwd_switch.rs`（**新增**） / `lx.rs` / `slash.rs` / `slash/parse.rs` / `approval.rs` / `chat/tool_view.rs` / `chat/queries.rs` / `state.rs` / `effects.rs` | 修改/新增 | ~190 / ~982 / ~790 / ~175 / ~380 / ~665 / ~370 / ~945 / ~980 | 状态容器、`/cd` 命令定义与解析、`session_cwd_for_pane`、`Effect::ChangeSessionCwd` |
| App Update | `src/app/update/chat/cwd_switch.rs`（**新增**） / `slash.rs` / `mod.rs` / `approval.rs` / `pane/popups.rs` | 修改/新增 | ~160 / ~810 / ~900 / ~295 / ~355 | `/cd` 提交逻辑、状态同步、`@` 提及根跟随 |
| UI | `src/ui/main_content/lx/input.rs` / `approval.rs` / `lx.rs` / `history/cwd_switch.rs`（**新增**） / `history/tool/cwd.rs`（**新增**） / `history/snapshot/switches.rs` / `history/snapshot.rs` / `history/timeline.rs` / `history/source.rs` / `history/tool.rs` / `history/tool/header.rs` / `history/tool/group.rs` / `history/cache/signature.rs` / `ui/text/` / `ui/style/lx.rs` | 修改/新增 | 全部 < 960 | 顶边路径标签、工具卡、系统事件卡、审批面板上下文、英文文案常量 |

> **实际拆分与 Review 补强说明**：实施过程中为严控单文件 ≤ 1000 行并修复 Review 发现，额外拆出 `src/db/chat/fork/rows.rs`、`src/chat/agent_loop/summary.rs`、`src/chat/agent/exec/cwd_switch.rs`、`src/event/chat/subagent/tree.rs`；同时将 `streams.runtime_for` 统一修正为传入 DB 工作区键（修复切目录后 `agent_process` 落库失败）、在 `SubagentHandle` 冻结子 Agent `cwd` 并校验根会话归属（落实 D5 与跨 `/new` 隔离）、为 `ExecSubagentPool` 补齐 `startup_cwd` 区分角色/指令根与执行目录、在 `stream_start` / `user_shell` / `commit_tool_move` 中补充活跃态 `is_dir()` 失效校验与自动回退、将 `permission_switch` `<writable_root>` 切为 `session_cwd_for_pane`、更新 `schema.rs` / `subagent.rs` 工具描述为当前会话目录，并同步 `docs/standards/{tui-design-requirements,lx-message-block-display}.md`（详见 `review.md` 与 `verification.md`）。

---

## 10. 风险、边界条件与回归测试矩阵

### 10.1 关键边界条件清单

1. **符号链接与 macOS `/var` ↔ `/private/var` 别名**：所有目录比对（`target == current`、`starts_with(startup_cwd)`、审批去重）统一经 `fs::canonicalize`，防止软链/别名导致误判外部或绕过 `starts_with`。
2. **相对路径连续切换**：如先 `change_directory("sub")` 再 `change_directory("../other")`，相对路径必须以**最新生效的 `current_cwd`** 为基准，而非启动目录。
3. **同一轮多步调用 `[change_directory("/b"), write("x.txt")]`**：
   - `change_directory` 串行先执行并热更新 `ModelContext.cwd` 与 `SandboxPlan`，紧接着的 `write("x.txt")` 写入 `/b/x.txt` 并通过沙箱校验；
   - 若用户拒绝 `change_directory("/b")` 审批，`cwd` 与 `SandboxPlan` 保持在 `/a`，紧接着对 `/b/x.txt` 的 `write` 会被沙箱明确拦截。
4. **单焦点搬家验证（D2）**：从 `/a` 切到 `/b` 后，对 `/b/new.txt` 的 `write` 成功，但对 `/a/old.txt` 的 `write` 立即返回 `SandboxDenied`（且错误消息提示需 `change_directory`）；`read("/a/old.txt")` 仍然成功。
5. **`read-only` 档位下切换路径**：切到 `/b` 成功（相对路径基准更新），但随后 `write("/b/x.txt")` 依然返回 `read-only` 拒绝错误。
6. **审批期间用户取消 / 切换会话 / 关闭窗格**：`PendingApproval` 的 oneshot drop 或回执 `Cancelled` → 不修改新会话状态、不写 DB、原轮干净中断。
7. **无消息草稿态 `/cd`**：首页未创建会话时输入 `/cd ../b` → 顶边高亮显示 `/b`、`@` 扫描 `/b`；随后发送首条消息时，新创建的 `agent_session.cwd` 即为 `/b`，并可直接修改 `/b`。
8. **`/cd` 忙碌保护**：流式回复或压缩运行期间输入 `/cd` → 拦截并弹 Warning Toast，不打断在途工具执行。
9. **`/resume` 遇到已删除目录（D8）**：回退到启动目录、清理失效 `agent_session.cwd`、顶边恢复 muted 启动路径、弹 Warning Toast。
10. **`/rewind` 与 `/fork`（D9）**：撤回到切换前自动回退 `cwd`、删除未来切换行并清空内存 `approved_external_dirs`；在切换后分叉，新分支继承切换后的 `cwd`。
11. **窄屏顶边布局防碰撞**：窗口宽度收缩到 24–40 列时，左侧路径标签先中间省略、再隐藏，绝不覆盖右侧 `Workspace Write`。
12. **中文/宽字符路径显示宽度**：输入框顶边路径、审批面板 `From`/`To`、工具卡与系统事件卡统一使用 `UnicodeWidthStr` 计算列宽与截断，严禁按字节切分 UTF-8。

### 10.2 自动化验证计划

| 测试套件 | 覆盖内容 |
| --- | --- |
| `src/db/cwd_switch/tests.rs` | v41→v42 迁移幂等、`record_cwd_switch`、共用 `sequence`、`commit_rewind` 回滚（含撤回到首次切换前 / 撤回到两次切换中间 / 无切换保持）、`fork` 边界推算与复制 |
| `src/chat/tools/cwd/tests.rs` | 参数解析、`~`/相对/绝对路径解析、不存在/非目录报错、D3 七条免批规则与外部目录拦截（含符号链接与 sibling worktree） |
| `src/chat/agent_loop/tests/` | 同轮 `[change_directory, write]` 热更新生效、旧目录立刻失去写权限、`read` 跨目录仍成功、外部审批拒绝后 `write` 被拦、`read-only` 切后仍禁写 |
| `src/chat/tools/schema/tests.rs` & `src/chat/prompt/tests.rs` | 工具数与 `ToolSurface`（`Main=19`/`HybridMain=20`/`ExecMain=18`/子 Agent & Btw 不含）、`PROMPT_VERSION="lx-22"` 与体积预算 |
| `src/app/state/lx/slash/tests.rs` & `src/app/update/chat/tests/` | `/cd` 命令搜索、采纳回显 `"/cd "`、幽灵提示 `[path]`、空参数重置 vs 启动目录提醒、忙碌态拦截、草稿态 `/cd` |
| `src/ui/main_content/lx/` 测试 | 顶边路径 muted/高亮切换与窄屏让位、`change_directory` 非折叠工具卡片、手动 `/cd` `◆ Working directory` 系统卡片及合并 `xN`、`Directory switch approval` 面板渲染 |
| 全量门禁 | `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、精确及全量 `cargo test` |

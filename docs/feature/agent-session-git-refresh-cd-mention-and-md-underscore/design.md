# 左侧 Agents 会话隔离与退出态收敛、lx `/cd` 与 `@` 面板解耦、统一 Git 自动刷新与编辑区下划线去斜体：设计文档

> 状态：**已合并至 `dev`（对应 worktree 与特性分支 `feat/agent-session-git-refresh-cd-mention-and-md-underscore` 已清理）**
> 日期：2026-12-01
> 目标模块：`src/agent_session/`、`src/chat/`、`src/event/`、`src/app/`、`src/db/service/`、`src/ui/`
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`
> 数据库变更：**否**（`SCHEMA_VERSION` 保持不变，零迁移；`/cd` 与 Agent 切目录的区分直接复用既有 `agent_cwd_switch.source` 列）

---

## 1. 背景与本次涵盖的六项需求

本次任务收敛四项初始需求与两项补充退出态修复：

1. **修复 Bug（左侧 `Agents` 新建会话串号）**：在左侧 `Agents` 面板新建 `lx`（或其他 CLI Agent）窗格后，新条目（处于空闲/欢迎态）会错误复用同工作区已有运行中会话的标题与 `session_id`。需要从根因彻底杜绝 `lx` 与其他外部 CLI Agent（`opencode` / `codex` / `claude` / `agy`）的会话串号。
2. **行为调整（`lx` 中 Agent 自己切目录不影响 `@` 面板）**：在 `src/ui/main_content/lx/` 及对应状态/事件链路中，Agent 自身调用 `change_directory`（含写前自动切换）改变工作目录时，不得改变输入框 `@` 命令面板的扫描目录与候选内容；**只有用户手动使用 `/cd`** 时才切换 `@` 面板内容（及发送时 `@` 引用解析基准；当 `mention_root != active_cwd` 时，发给模型的 `<user_references>` 展开为绝对路径，确保模型在 `active_cwd` 下准确读取）。
3. **修复 Bug + 架构抽取（左侧 Workspaces Git 自动刷新与全量 Git 刷新统一）**：目前左侧 Workspaces 的 git worktree 列表与分支名在空闲时不会自动刷新，必须右键点击 workspace item 才会触发刷新；同时全项目内 4 处 git 展示/消费逻辑分散在不同调度链路里。需要抽取为**一套统一的 `GitRefreshMonitor` + `apply_git_refresh` 广播管线**，覆盖 Workspaces、Prompt 底栏、Prompt `/gitWorkTree` 与 `{wt:}` 绑定、以及 Agents `wt:` 绑定。
4. **修复体验（编辑区 Markdown 移除 `_…_` 与 `__…__` 格式）**：在 `lx` 输入框与右侧 `prompt` 编辑区中，形如 `file_version in read_versions` 或 `__init__` 的下划线标识符会被误渲染为斜体/粗体，需要在编辑区词法高亮 `src/ui/markdown.rs` 中移除 `_…_` 斜体和 `__…__` 粗体，仅保留 `*…*` 与 `**…**`。
5. **补充修复（Agent 退出回到 shell 时清空会话绑定与残留标题）**：当运行中的 Agent 退出回到 shell 时，自动清空 `terminal_agent_session` 与 `terminal.lx_session_id()`；无手动标题/Prompt 或 worktree 绑定时整条从左侧 `Agents` 移除，避免留下带旧会话标题的灰色幽灵项。
6. **补充修复（退出保留态身份脱敏与菜单收敛）**：手动设置了标题/Prompt/worktree 的 Agent 退出后，不再记录之前打开的 Agent 名称与启动命令——第一行压暗显示 `exited`（含右键菜单与 `Bind worktree` 弹窗标题），右键菜单隐藏 `Restart` 与 `Bind session`，重启持久化不合成旧命令，且手动 `worktree` 绑定在后续新启动任意 Agent 时保留迁移。

---

## 2. 已确认的边界决策（Grill Me 收口）

以下 6 项核心边界决策已与用户逐一确认：

| # | 议题 | 已确认结论 |
| --- | --- | --- |
| D1 | Agents 会话自动绑定边界 | **`lx` 完全关闭启发式匹配**：仅认实时 `OSC 777;lx-session`（与启动参数 `--session` Level 1），绝不走 Level 2 OSC 标题或 Level 3 时间增量猜测；**其他 CLI Agent（`opencode`/`codex`/`claude`/`agy`）收紧 Level 3**：已占用集合覆盖同工作区全部存活/恢复中/待启动/退出保留窗格的已绑定会话，且 Level 3 时间增量兜底**绝不绑定到空闲新窗格**（仅当候选窗格处于 `Working` 或本同步周期内观测到 `Working` 时才允许归属）。 |
| D2 | `lx` `@` 面板目录与发送引用解析 | 拆分为双目录状态：`active_cwd`（Agent 执行目录、沙箱边界、输入框顶边路径展示）与 `mention_cwd`（`@` 面板目录，仅由用户 `/cd` 更新；`/resume` 与 `/rewind` 从既有 `agent_cwd_switch` 中取最近一次 `source = user` 恢复，零 DB 迁移；`/new` 复位）。发送消息（含普通发送与 `steer`）时，`prepare_user_message` 按 **`@` 面板目录（`mention_cwd` 回退启动目录）** 解析相对 `@path` 文件/图片引用，保证所见即所得；Agent 执行目录与沙箱仍维持 `active_cwd`。 |
| D3 | 统一 Git 自动刷新策略 | 抽取单一 `GitRefreshMonitor` + 统一 `apply_git_refresh` 广播管线，取代分散的 `AgentWorktreeMonitor` git 定时器和 `commands::pump_prompt_worktree` 独立查询。采用 **「5s 低频定时轮询 + 1s 去抖高敏事件即时触发」**：已识别的 git 仓库按仓库根去重、单飞行每 5s 自动刷新；Agent `Working → Idle`、终端 `FocusGained`、切换工作区、展开 worktree、右键菜单、打开 `/gitWorkTree` 时立即刷新（1s 去抖）；非 git 工作区仅在焦点返回/切工作区/右键时轻量复查以发现 `git init`。单次刷新同步更新同仓库**全部**已打开工作区（主仓库 + 所有 linked worktree）、Prompt 底栏、Prompt `/gitWorkTree` 候选与 Agents `wt:` 绑定。 |
| D4 | 编辑区下划线 Markdown 格式 | 在共享编辑区词法器 `src/ui/markdown.rs` 中**同时移除 `_…_` 斜体和 `__…__` 粗体**，只保留 `*…*`（斜体）和 `**…**`（粗体）；块级水平线 `___` 不变；面向阅读的聊天消息渲染器 `src/ui/markdown_render/inline.rs` 保持不变。 |
| D5 | Agent 退出后左侧条目与标题清理 | 运行中 Agent 退出回到 shell 时（`update_pane_agent(..., None)`）自动清空 `terminal_agent_session`、`terminal.lx_session_id()` 与 `terminal_agent_command`：无手动标题/Prompt 绑定或 worktree 绑定时整条从左侧 `Agents` 移除；有手动标题或 worktree 绑定时保留灰色退出占位态，但不再显示旧会话标题（仅 worktree 时显示 `(no title)`）。应用退出时 `shutdown_for_exit` 先落库运行态布局，重启恢复运行中 Agent 的会话续接不受影响。 |
| D6 | 退出保留态身份脱敏与菜单收敛 | 手动设置了标题/Prompt/worktree 的 Agent 退出回到 shell 后，不再记录/展示之前打开的 Agent 身份或命令：第一行统一压暗显示 `exited`（`text::AGENT_EXITED_LABEL`），右键菜单隐藏 `Restart` 与 `Bind session`（并在动作分派层加运行态守卫）；后续在该窗格启动新 Agent 时自动切换为新 Agent 名并继承手动标题。 |

---

## 3. 详细技术方案与关键代码

### 3.1 需求一：修复左侧 `Agents` 新建会话串号（`lx` 与其他 CLI Agent）

#### 3.1.1 根因定位（已代码核实）

1. **`lx` 复现截图的直接根因（`src/event/agent_session.rs:188`）**：
   - `T1 P1` 是已绑定会话 `S1`（标题“分析项目中的agent”）且正在 `Working` 的 `lx-native`。
   - `src/event/agent_session.rs:188` 写着：
     ```rust
     if snap.kind == AgentKind::Lx && pane.bound_session(AgentKind::Lx).is_some() {
         continue;
     }
     ```
     导致 `T1` 被直接跳过，既没进入 `grouped`，它的 `S1` 也**没有进入 `match_workspace_sessions` 的 `claimed_sessions` 已占用集合**。
   - 此时用户通过 `New agent` 新建 `T2 P1`（刚启动在欢迎页，`bound_session(Lx) == None`）。`T2` 进入 `grouped`，形成 `panes = [T2]`（`panes.len() == 1`）。
   - `T1` 持续 `Working`，不断刷新数据库里 `S1` 的 `updated_at_ms`，使 `max_ts > prev_ts`。
   - `match_workspace_sessions` 的 Level 3 看到 `S1` 不在 `claimed_sessions` 中，且 `panes.len() == 1 && pool.len() == 1`，直接把 `S1` 强行绑定给了空白的 `T2`！

2. **其他 CLI Agent（`opencode` / `codex` / `claude` / `agy`）存在的同类串号隐患（`src/agent_session/matcher.rs:270-362`）**：
   - **隐患 1（`unassigned` 池抢占正在 `Working` 的旧窗格）**：`matcher.rs:317-326` 先筛选 `unassigned = unresolved.filter(|p| p.current_session_id.is_none())`，只要 `unassigned` 非空就把 `pool` 缩成 `unassigned`——如果 `T1` 已绑定旧会话并在内部切了新会话正在 `Working`，而 `T2` 是刚打开、聚焦但空闲的新窗格，`T1` 会被直接踢出 `pool`，随后 fallback 命中 `focused = [T2]`，把 `T1` 的新会话抢走！
   - **隐患 2（空闲新窗格靠 `focused` / `panes.len() == 1` 吸走外部或旧会话）**：当工作区里只有一个刚新建的空闲 `codex`/`opencode` 窗格，或旧窗格刚从 `Working` 切回 `Idle`、用户立刻聚焦到新建的空闲窗格 `T2`，只要同目录的本地会话库有时间戳递增（哪怕是外部终端或刚结束的 `T1`），Level 3 就会通过 `panes.len() == 1` 或 `focused` 兜底误绑到空闲新窗格。
   - **隐患 3（部分窗格未纳入 `claimed_sessions`）**：处于 `restoring_agent`、`pending_launch` 或**已退出保留态（`terminal_agent_exited`）**的窗格若绑定了会话，当前不会被收集进 `grouped`，因而它们的 `session_id` 未进入 `claimed_sessions`，新建同种类窗格可能重复抢占同一 `session_id`。

#### 3.1.2 核心设计

1. **引入全局预占用集合 `pre_claimed_sessions: HashSet<String>`**（按 `(norm_cwd, kind)` 分组）：
   - 在 `src/event/agent_session.rs::maybe_schedule_sync` 中，**先遍历全部工作区的所有窗格**（包括运行中、`restoring_agent`、`pending_launch`、**已退出保留态**的窗格），只要窗格持有 `terminal_agent_session == Some((kind, binding))`，就将其 `binding.session_id` 加入对应 `(norm_cwd, kind)` 的 `pre_claimed` 集合。
   - 对 `AgentKind::Lx` 额外按仓库根归位（复用 `workspace.repo_key()` 归一路径），避免同一 git 仓库的主 checkout 与 linked worktree 跨目录共享同一 `lx` 会话库时漏掉占用。
2. **`AgentKind::Lx` 彻底禁用 Level 2 / Level 3 启发式匹配**：
   - `lx` 的实时会话由嵌套 `lx` 发出的 `OSC 777;lx-session;<id>` / `OSC 777;lx-session;none` 在 `app::update::pane::runtime::feed_pane` 中精准驱动。
   - 在 `match_workspace_sessions` 中：
     - **Level 1**：保留 `parse_session_from_argv(AgentKind::Lx, &pane.argv)` 一次性启动参数锚定（例如命令行带 `--session <id>` 尚未收到首帧 OSC 时兜底）。
     - **Level 2（OSC 标题匹配）**：显式跳过 `pane.kind == AgentKind::Lx`（`if pane.kind == AgentKind::Lx { continue; }`）。
     - **Level 3（时间增量归属）**：若该组 `kind == AgentKind::Lx`，直接 `return updates;`（不参与启发式时间戳猜测，也不污染 `last_seen_ts`）。
   - 同时在 `maybe_schedule_sync` 中，对于 `AgentKind::Lx` 仅当 `pane.bound_session(AgentKind::Lx).is_none()` 且 `parse_session_from_argv(AgentKind::Lx, &argv).is_some()` 时才需要派发同步（纯新建无 `--session` 参数的 `lx` 甚至不会无谓扫 DB！）。
3. **收紧外部 CLI Agent 的 Level 3 归属算法（杜绝空闲新窗格偷绑）**：
   - 在 `AgentSessionTracker` 中新增 `recently_working: HashSet<PaneId>`：
     - 每当主循环观察到某个运行中窗格处于 `AgentState::Working`（在 `poll_active_agents_with_tracker` 与 `maybe_schedule_sync` 扫描时），记录 `tracker.mark_working(pane_id)`。
     - 当该窗格对应的后台同步任务发起时，将 `was_working_since_sync: bool` 写入 `PaneProbeInput`，并在发起同步快照后清空已调度窗格的 `recently_working` 标记（若窗格仍处于 `Working`，下一拍会继续置位；若刚在 1.5s 轮询间隙完成了短轮次 `Working → Idle`，本轮同步依然能精准识别出“正是这个窗格刚干完活”，而**刚新建从未 `Working` 过的空闲窗格 `is_working == false && was_working_since_sync == false`** 绝不会被误选！）。
   - 调整 `PaneProbeInput` 与 `match_workspace_sessions`：
     - 传入 `pre_claimed: &HashSet<String>`，初始化 `claimed_sessions = pre_claimed.clone()`。
     - Level 3 候选池彻底**移除“空闲 focused / 单窗格盲绑”兜底**，且**不再用空闲 `unassigned` 覆盖活跃 `Working` 窗格**：
       - 仅从 `unresolved`（未在 Level 1/2 命中且 `!pane.manual`）中筛选活跃窗格：
         - `working_now`: `p.is_working`
         - `active_recent`: `p.is_working || p.was_working_since_sync`
       - 仲裁规则：
         1. 若 `working_now.len() > 1`：多路并发 `Working` 存在歧义，保持不动且**不消费 `last_seen_activity_ts`**（等后续标题/PID 区分或单路收尾）。
         2. 若 `working_now.len() == 1`：唯一正在工作的窗格直接作为 `target = Some(working_now[0])`。
         3. 若 `working_now.is_empty()`：检查 `active_recent`（本周期内刚结束短轮次的窗格）：
            - 若 `active_recent.len() == 1`：`target = Some(active_recent[0])`。
            - 若 `active_recent.len() > 1`：多个窗格都在刚过去 1.5s 内工作过，存在歧义，`target = None`（推进 `last_seen_activity_ts`）。
            - 若 `active_recent.is_empty()`：**全部窗格均一直处于空闲态**（典型场景：刚新建的空白 Agent 窗格 + 外部终端活动，或刚退出旧会话后新开窗格），**严禁绑定**，`target = None` 并推进 `last_seen_activity_ts = Some(max_ts)`。
     - 额外保护：`newest` 候选会话必须满足 `!claimed_sessions.contains(&s.id)`（除非唯一目标窗格当前已绑定它且仅刷新标题），彻底杜绝把已绑定给其他窗格的会话复制过来。

#### 3.1.3 关键代码骨架

**`src/agent_session/matcher.rs`**：

```rust
#[derive(Debug, Clone)]
pub struct PaneProbeInput {
    pub pane_id: PaneId,
    pub kind: AgentKind,
    pub pid: Option<u32>,
    pub argv: Vec<String>,
    pub osc_title: Option<String>,
    pub is_focused: bool,
    pub is_working: bool,
    /// 自上次后台会话同步以来，是否曾观测到该窗格进入过 `Working` 态（捕获 <1.5s 短轮次，同时屏蔽从未工作过的空闲新窗格）。
    pub was_working_since_sync: bool,
    pub current_session_id: Option<String>,
    pub current_title: Option<String>,
    pub manual: bool,
    pub consumed_argv_session: Option<(u32, String)>,
}

pub fn match_workspace_sessions(
    panes: &[PaneProbeInput],
    sessions: &[AgentSessionSummary],
    claude_pid_sessions: &HashMap<u32, String>,
    pre_claimed: &HashSet<String>,
    last_seen_activity_ts: &mut Option<i64>,
) -> Vec<SessionBindingUpdate> {
    if panes.is_empty() {
        return Vec::new();
    }
    let mut updates = Vec::new();
    let mut resolved_panes: HashSet<PaneId> = HashSet::new();
    let mut claimed_sessions: HashSet<String> = pre_claimed.clone();

    // Level 1: Claude PID 精确映射 & 一次性 argv 锚定（含 Lx `--session`）。
    // ... 保持现有 Level 1 逻辑 ...

    // Level 2: OSC 标题匹配 —— Lx 由实时 OSC 777;lx-session 驱动，严禁走标题启发式。
    for pane in panes {
        if resolved_panes.contains(&pane.pane_id) || pane.kind == AgentKind::Lx {
            continue;
        }
        // ... 保持现有 OSC 标题匹配逻辑，优先未在 claimed_sessions 中的会话 ...
    }

    // Lx 永不走 Level 3 时间增量猜测。
    if panes.iter().all(|p| p.kind == AgentKind::Lx) {
        return updates;
    }

    // 将本组已绑定会话并入 claimed_sessions。
    for pane in panes {
        if !resolved_panes.contains(&pane.pane_id)
            && let Some(id) = pane.current_session_id.as_ref()
        {
            claimed_sessions.insert(id.clone());
        }
    }

    // Level 3: 活跃时间增量追踪（仅允许归属到真正在工作或本轮刚结束工作的活跃窗格，绝不盲绑空闲新窗格）。
    let max_ts = sessions
        .iter()
        .map(AgentSessionSummary::activity_ts_ms)
        .max()
        .unwrap_or(0);
    let Some(prev_ts) = *last_seen_activity_ts else {
        *last_seen_activity_ts = Some(max_ts);
        return updates;
    };
    if max_ts <= prev_ts {
        return updates;
    }

    let unresolved: Vec<&PaneProbeInput> = panes
        .iter()
        .filter(|p| p.kind != AgentKind::Lx && !resolved_panes.contains(&p.pane_id) && !p.manual)
        .collect();
    if unresolved.is_empty() {
        *last_seen_activity_ts = Some(max_ts);
        return updates;
    }

    let working_now: Vec<&PaneProbeInput> = unresolved
        .iter()
        .copied()
        .filter(|p| p.is_working)
        .collect();
    let target = if working_now.len() > 1 {
        // 多路并发 Working 存在歧义：不绑定且不吞掉时间戳。
        return updates;
    } else if working_now.len() == 1 {
        Some(working_now[0])
    } else {
        let active_recent: Vec<&PaneProbeInput> = unresolved
            .iter()
            .copied()
            .filter(|p| p.was_working_since_sync)
            .collect();
        match active_recent.as_slice() {
            [only] => Some(*only),
            _ => None, // 0 个（全部空闲）或 >1 个（短轮次并发歧义）：严禁绑定！
        }
    };

    *last_seen_activity_ts = Some(max_ts);

    let Some(pane) = target else {
        return updates;
    };
    let Some(newest) = sessions
        .iter()
        .filter(|s| s.activity_ts_ms() > prev_ts)
        .filter(|s| {
            !claimed_sessions.contains(&s.id)
                || pane.current_session_id.as_deref() == Some(s.id.as_str())
        })
        .max_by_key(|s| s.activity_ts_ms())
    else {
        return updates;
    };

    if pane.current_session_id.as_deref() != Some(newest.id.as_str())
        || (newest.title.is_some() && newest.title != pane.current_title)
    {
        updates.push(SessionBindingUpdate {
            pane_id: pane.pane_id,
            kind: pane.kind,
            session_id: newest.id.clone(),
            title: newest.title.clone(),
            expected_pid: pane.pid,
            mark_argv_consumed: None,
        });
    }
    updates
}
```

**`src/event/agent_session.rs`**（预占用收集 + `Lx` 过滤 + `recently_working` 追踪）：

```rust
// AgentSessionTracker 新增字段：
/// 自上次后台同步快照以来曾处于 `Working` 态的窗格集合（用于 Level 3 识别刚完成短轮次的活跃窗格）。
recently_working: HashSet<PaneId>,

// 预收集所有工作区中全部窗格（含运行中、restoring、pending_launch 与已退出保留态）已绑定的 session_id：
let mut pre_claimed: HashMap<(String, AgentKind), HashSet<String>> = HashMap::new();
for ws in &state.workspaces {
    for tab in &ws.tabs {
        for pane_id in tab.layout.pane_ids() {
            let Some(pane) = tab.pane(pane_id) else { continue; };
            let Some((kind, binding)) = pane.terminal_agent_session.as_ref() else { continue; };
            let Some(ws_cwd) = pane.cwd.as_deref().or(ws.cwd.as_deref()) else { continue; };
            let norm_cwd = crate::db::external_agents::normalize_fs_path(ws_cwd);
            pre_claimed
                .entry((norm_cwd, *kind))
                .or_default()
                .insert(binding.session_id.clone());
        }
    }
}

// 遍历运行中窗格构建 grouped 时：
// 1. Lx：仅在未绑定且 argv 显式带 `--session` 且未消费时才入组（不因新建空白 lx 触发 DB 扫描或启发式）。
if snap.kind == AgentKind::Lx {
    if pane.bound_session(AgentKind::Lx).is_some() {
        continue;
    }
    let has_unconsumed_argv = pane.terminal_agent_pid.is_some_and(|pid| {
        parse_session_from_argv(AgentKind::Lx, &argv).is_some_and(|sid| {
            tracker.consumed_argv.get(&pane_id) != Some(&(pid, sid))
        })
    });
    if !has_unconsumed_argv {
        continue;
    }
}
// 2. 外部 Agent 若处于 Working，登记 recently_working，发起同步时传入 was_working_since_sync 并清理已消费标记。
```

---

### 3.2 需求二：`lx` 中 Agent 自己切目录不改变 `@` 面板，仅 `/cd` 切换 `@` 面板

#### 3.2.1 根因定位（已代码核实）

- `LxCwdSwitch`（`src/app/state/lx/cwd_switch.rs`）当前仅有单一字段 `active_cwd: Option<PathBuf>`。
- Agent 工具 `change_directory`（`src/event/chat/cwd_switch.rs::commit_tool_move`）与用户手动 `/cd`（`finish_manual_cd`）共同调用 `apply_session_cwd_switched`，都会覆盖 `active_cwd` 并触发 `sync_lx_mention_root`。
- `lx_mention_root_for_pane`（`src/app/update/pane/popups.rs:13`）直接读取 `pane.lx.cwd_switch.active_cwd`，导致 Agent 自己切目录后输入框 `@` 面板立刻跟着变。
- 同时，`try_send`（`src/app/update/chat/mod.rs:338`）与 `steer::try_submit`（`src/app/update/chat/steer.rs:73`）用 `session_cwd_for_pane(pane)` 解析用户消息中的 `@file` 引用；若解耦 `@` 面板后不改这里，就会出现“面板看到 A 目录文件、发送却按 B 目录解析”的错位。
- 隐藏边界问题：
  1. `draw_local_input_top_labels`（`src/ui/main_content/lx.rs:807`）当前写 `lx.cwd_switch.active_cwd.as_deref().or_else(|| lx.mention().root())`。若用户先 `/cd /B`（`mention_cwd = Some(/B)`），后 Agent 自己 `change_directory(/A)` 回到启动目录（`active_cwd = None`），按原写法会错误回退成 `mention().root()`（`/B`）而不是启动目录 `/A`！
  2. `finish_manual_cd`（`src/event/chat/cwd_switch.rs:543`）原本只在 `paths_same(&target, &actual_current)` 时判为 `"Already in ..."` 并直接返回。如果 Agent 已经自己切到了 `/B`（`active_cwd = Some(/B)`），此时用户手动输入 `/cd /B` 想把 `@` 面板也切到 `/B`，原逻辑会误判为已在 `/B` 而不更新 `mention_cwd`！
  3. `try_submit_cd_command`（`src/app/update/chat/slash.rs:548`）空参数 `/cd` 重置回启动目录，原本只判断 `active_cwd.is_some()`；分离后若 `active_cwd` 已在启动目录但 `mention_cwd` 仍在 `/B`，空 `/cd` 也应允许把 `mention_cwd` 重置回启动目录。

#### 3.2.2 路径概念分层更新（不变量）

| 路径字段 / 方法 | 含义 | 触发变更的来源 | 消费者 |
| --- | --- | --- | --- |
| `state.workspace_cwd_for_pane(pane)` | 启动工作区根（**固定不变**） | 无 | 外部审批基准、失效回退基准、`/cd` 重置目标、顶边路径未切离回退 |
| `pane.lx.cwd_switch.active_cwd` / `state.session_cwd_for_pane(pane)` | **Agent 会话执行目录** | Agent `change_directory` + 用户 `/cd` + `/resume` + `/rewind` + `/new` | `ModelContext.cwd`、`SandboxPlan`、子 Agent `spawn`、`!` 本地 shell、`/btw` 执行 cwd、输入框顶边左侧路径、外层 `OSC 777;lx-cwd`、工具卡 `project_root` |
| `pane.lx.cwd_switch.mention_cwd` (**新增**) / `lx_mention_root_for_pane(state, pane)` | **`@` 命令面板与用户 `@` 引用目录** | **仅用户 `/cd`** + `/resume`（从 `agent_cwd_switch` 取最新 `User` 记录）+ `/rewind`（同上）+ `/new`（复位） | `@` 提及面板扫描与过滤（主输入 + BTW composer）、`try_send` & `steer::try_submit` 的 `prepare_user_message(&reference_root, ...)` |
| `pane.lx.cwd_switch.startup_cwd` (**新增纯镜像**) | 启动目录只读镜像（由 `sync_lx_mention_root` 同步） | 工作区/窗格 cwd 同步 | `draw_local_input_top_labels` 在 `active_cwd == None` 时精准展示启动目录，绝不误用 `mention_cwd` |

#### 3.2.3 关键代码变更

1. **`src/app/state/lx/cwd_switch.rs`**：

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxCwdSwitch {
    /// 当前会话 Agent 生效的工作目录覆盖（`None` = 跟随工作区启动目录）。
    pub active_cwd: Option<PathBuf>,
    /// 用户通过 `/cd` 设置的 `@` 命令面板根目录覆盖（`None` = 跟随工作区启动目录）。
    /// Agent 自身调用 `change_directory` 不修改此字段。
    pub mention_cwd: Option<PathBuf>,
    /// 窗格启动目录镜像（由状态同步填充，供纯渲染层在 `active_cwd == None` 时显示真实启动路径）。
    pub startup_cwd: Option<PathBuf>,
    pub approved_external_dirs: Vec<PathBuf>,
    pub switches: Vec<CwdSwitchNoticeView>,
    pub expanded: Vec<String>,
}

impl LxCwdSwitch {
    pub const EMPTY: Self = Self {
        active_cwd: None,
        mention_cwd: None,
        startup_cwd: None,
        approved_external_dirs: Vec::new(),
        switches: Vec::new(),
        expanded: Vec::new(),
    };

    /// 从持久化切换记录中提取最近一次用户手动 `/cd`（`CwdSwitchSource::User`）的目标目录。
    pub fn latest_user_switch_cwd(records: &[CwdSwitchRecord]) -> Option<PathBuf> {
        records
            .iter()
            .rev()
            .find(|r| r.source == CwdSwitchSource::User)
            .map(|r| PathBuf::from(&r.to_cwd))
    }

    pub fn reset(&mut self) {
        self.active_cwd = None;
        self.mention_cwd = None;
        self.approved_external_dirs.clear();
        self.switches.clear();
        self.expanded.clear();
    }
}
```

2. **`src/app/update/pane/popups.rs`**：

```rust
/// 单一窗格的有效 `@` 扫描根：
/// - `PaneView::Lx` 仅优先取用户 `/cd` 设置的 `pane.lx.cwd_switch.mention_cwd`（Agent 自切目录不改变此值）；
/// - 否则 `pane.cwd` 优先，回退所属工作区 cwd；皆无时 None。
pub fn lx_mention_root_for_pane(state: &AppState, id: PaneId) -> Option<PathBuf> {
    if let Some(pane) = state.pane_anywhere(id)
        && pane.view == crate::app::state::PaneView::Lx
        && let Some(mention_cwd) = pane.lx.cwd_switch.mention_cwd.clone()
    {
        return Some(mention_cwd);
    }
    state.web_reference_root_for_pane(id)
}

pub fn sync_lx_mention_root(state: &mut AppState, id: PaneId) -> bool {
    let root = lx_mention_root_for_pane(state, id);
    let startup = state.web_reference_root_for_pane(id);
    let project = state.chat_project_root_for_pane(id);
    let referenced = state.referenced.folders.clone();
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        let startup_changed = pane.lx.cwd_switch.startup_cwd != startup;
        pane.lx.cwd_switch.startup_cwd = startup;
        let ref_changed = pane.lx.sync_referenced_folders(&referenced);
        let mention = pane.lx.set_mention_root(root.clone());
        let project_changed = pane.lx.set_project_root(project.clone());
        let composer = pane.lx.sync_btw_composer_context(root, project);
        let agent_composer = pane.lx.sync_agent_composer_context();
        startup_changed || ref_changed || mention || project_changed || composer || agent_composer
    })
}
```

3. **`src/app/update/chat/cwd_switch.rs`**：

```rust
/// 将一次工作目录切换结果同步到目标窗格（及同会话全部绑定窗格）：
/// - `update_mention = true`（用户 `/cd`）：同步更新 `active_cwd` 与 `mention_cwd`；
/// - `update_mention = false`（Agent `change_directory` / 写前自动切换）：只更新 `active_cwd`，保持 `mention_cwd` 不变。
#[allow(clippy::too_many_arguments)]
pub fn apply_session_cwd_switched(
    state: &mut AppState,
    pane: PaneId,
    session_id: Option<&str>,
    new_cwd: &Path,
    records: Option<&[CwdSwitchRecord]>,
    approve: bool,
    update_mention: bool,
) -> bool {
    // ...
    if let Some(target) = state.pane_mut_anywhere(target_pane) {
        if target.lx.cwd_switch.active_cwd != next_active {
            target.lx.cwd_switch.active_cwd = next_active.clone();
            changed = true;
        }
        if update_mention && target.lx.cwd_switch.mention_cwd != next_active {
            target.lx.cwd_switch.mention_cwd = next_active.clone();
            changed = true;
        }
        // ...
    }
    // ...
}

/// `/rewind` 成功后把持久化的会话工作目录、最近一次用户 `/cd` 目录与切换记录同步到所有绑定该会话的窗格。
/// `persisted_mention_cwd` 由调用方（事件层/服务层）校验 `is_dir()` 后传入，`app/` 保持纯内存无 IO。
pub fn sync_session_cwd_after_rewind(
    state: &mut AppState,
    session_id: &str,
    persisted_cwd: Option<&Path>,
    persisted_mention_cwd: Option<&Path>,
    records: &[CwdSwitchRecord],
) -> bool {
    // 分别归一 next_active 与 next_mention（与 startup_cwd 相同时归一为 None）并写回 `active_cwd` 与 `mention_cwd`。
}
```

4. **消息发送与 `steer` 引用解析根目录（D2-A）**：
   - `src/app/update/chat/mod.rs::try_send`：
     ```rust
     let reference_root = crate::app::update::lx_mention_root_for_pane(state, pane)
         .unwrap_or_else(|| workspace.clone());
     let prepared = match crate::chat::prepare_user_message(&reference_root, &draft, &[]) { ... };
     ```
   - `src/app/update/chat/steer.rs::try_submit`：
     ```rust
     let reference_root = crate::app::update::lx_mention_root_for_pane(state, pane)
         .or_else(|| state.chat_session_key_for_pane(pane));
     ```
5. **手动 `/cd` 边界修正（`src/app/update/chat/slash.rs` & `src/event/chat/cwd_switch.rs`）**：
   - `try_submit_cd_command`：`has_switched_cwd = target.lx.cwd_switch.active_cwd.is_some() || target.lx.cwd_switch.mention_cwd.is_some()`（空 `/cd` 同时复位 `active_cwd` 与 `mention_cwd`）。
   - `finish_manual_cd`：
     ```rust
     let actual_current = state.session_cwd_for_pane(pane).unwrap_or(current_cwd);
     let actual_mention = update::lx_mention_root_for_pane(state, pane)
         .unwrap_or_else(|| actual_current.clone());
     if paths_same(&target, &actual_current) && paths_same(&target, &actual_mention) {
         // 两者都已在目标目录，才提示 Already in <short_path>
         ...
     }
     ```
     当 `actual_current` 已在 `/B`（Agent 此前切过）但 `actual_mention` 仍在 `/A` 时，允许继续执行：更新 `mention_cwd` 为 `/B`，并在有 `session_id` 时记入一条 `User` 切换记录（注意 `db::cwd_switch::record_cwd_switch` 内对 `from_cwd == to_cwd` 的幂等检查——需核查 `src/db/cwd_switch.rs` 若 `from_cwd == to_cwd` 时是否跳过写行！若跳过，则 `from_cwd` 传 `actual_mention` 或在 `db::cwd_switch` 中针对 `source == User` 允许写或保证 `latest_user_switch_cwd` 生效。我们在实现 Phase 2 时会先读 `src/db/cwd_switch.rs::record_cwd_switch` 确认并精准处理！）。
6. **`/resume` 与发前校验（`src/db/service/chat_load.rs` & `src/event/chat/stream_start.rs`）**：
   - `chat_load.rs::load_chat_session_into_pane`：从 `cwd_switches` 调 `LxCwdSwitch::latest_user_switch_cwd(&cwd_switches)`，校验 `.is_dir()` 后规范化，与 `startup_cwd` 相同则置 `None`，写入 `target.lx.cwd_switch.mention_cwd`。
   - `stream_start.rs::validate_pane_active_cwd`：若 `active_cwd` 目录失效，只重置 `active_cwd`（传 `update_mention = false`），不破坏仍有效的 `mention_cwd`；并独立检查 `mention_cwd` 若已失效则同步清空 `mention_cwd = None`。
7. **顶边目录展示修复（`src/ui/main_content/lx.rs`）**：
   ```rust
   let (current_cwd, is_switched) = if show_input_cwd {
       (
           lx.cwd_switch
               .active_cwd
               .as_deref()
               .or(lx.cwd_switch.startup_cwd.as_deref())
               .or_else(|| lx.mention().root()),
           lx.cwd_switch.active_cwd.is_some(),
       )
   } else {
       (None, false)
   };
   ```

---

### 3.3 需求三：左侧 Workspaces Git 自动刷新 & 全项目 Git 刷新统一管线

#### 3.3.1 现状盘点（4 处 git 消费点）

| 消费点 | 位置 | 现状问题 | 统一后的衔接方式 |
| --- | --- | --- | --- |
| 1. 左侧 Workspaces 树 & worktree 灰项 & 分支名 | `ui/left_panel/mod.rs`、`app/update/worktree.rs` | 空闲时永不刷新（只能右键触发）；`apply_git_refresh` 只更新 `ws.cwd == Some(cwd)` 的单个工作区，同仓库其他已打开 linked worktree 的 `branch`/`main_branch` 不会联动更新 | 统一由 `GitRefreshMonitor` 5s 自动刷新 + 事件 1s 去抖触发；`apply_git_refresh` 按 `repo_root` 广播更新同仓库**全部**已打开工作区 |
| 2. 右侧 Prompt 底边框 `b:分支 wt:名` | `ui/right_panel/mod.rs`（读 `prompt_owner().git`） | 依赖 `workspace.git`，切分支后不自动更新 | 随 `apply_git_refresh` 全仓库更新自动实时刷新 |
| 3. 右侧 Prompt `/gitWorkTree` 选择器与 `{wt:}` 绑定 | `event/commands.rs::pump_prompt_worktree`、`AppEvent::PromptWorktreeListed` | 独立起了一套 `git::list_worktrees` + `git_inflight`，不共享 `state.repo_worktrees`，平时不自动刷新 | 废除独立查询与 `PromptWorktreeListed`；直接复用 `state.repo_worktrees` 缓存 + 走 `request_git_refresh` → `apply_git_refresh` 自动回推 `state.prompt` |
| 4. 左侧 Agents `wt:` 自动绑定 & `Bind worktree` 弹窗 | `event/agent_worktree.rs`、`app/update/agent_worktree.rs` | 已挂在 `apply_git_refresh`，但调度器 `AgentWorktreeMonitor::maybe_schedule_git_refresh` 仅在有 `Working` Agent 时运行 | git 刷新调度整体迁入 `GitRefreshMonitor`；`AgentWorktreeMonitor` 专注 `session_cwd_sync`（职责更纯粹） |

> 注：`workspace_history`（左侧历史列表）由数据库与打开历史视图时一次性刷新驱动，属于只读历史面板，不纳入主视图 5s 轮询，避免无谓的数据库写读开销；MCP / Skills / AGENTS.md 根检测已在 `event/mod.rs` 中订阅 `workspace.git` 变化，天然受益于统一刷新。

#### 3.3.2 统一架构：`GitRefreshMonitor` + 广播式 `apply_git_refresh`

```text
触发源（全部收敛到 GitRefreshMonitor / state.git_requests）
  ├─ 1. 启动 seed_git_requests / 工作区增删改 / 右键菜单 / Show/Hide git worktrees / Bind worktree / 失败退避重试
  ├─ 2. Prompt `/gitWorkTree` 打开或块绑定未解析（先读 state.repo_worktrees 缓存，再入队 request_git_refresh）
  ├─ 3. 定时低频轮询：所有已识别 git 仓库（按 repo_root 去重）每 5s 自动刷新
  └─ 4. 高敏事件即时刷新（1s 去抖不丢事件）：
        ├─ Agent Working → Idle 跃迁
        ├─ 终端窗口 FocusGained（git 仓库立即刷新 + 非 git 工作区轻量复查一次以探测 git init）
        └─ 切换激活工作区（目标工作区立即刷新，含非 git 复查）
                │
                ▼
  GitRefreshMonitor::pump(state, sender, now)   [src/event/git.rs]
  ├─ 按 repo_root（未知则按 cwd）去重 + 单飞行 `inflight: HashSet<PathBuf>` 防堆积
  ├─ 异常安全 Drop 守卫 `GitRefreshGuard`（panic unwind 时也能回收 inflight，绝不卡死）
  └─ tokio::task::spawn_blocking → git::query_worktrees(&cwd) → AppEvent::GitRefreshed
                │
                ▼
  handle_app_event(AppEvent::GitRefreshed)
  ├─ git_refresh_monitor.finish(&key, &result)   // 释放 inflight，记录完成时刻
  └─ update::apply_git_refresh(state, &cwd, result)   [src/app/update/worktree.rs]
        ├─ 1. 更新 state.repo_worktrees[repo_root]（清理无 linked worktree 的展开/折叠态）
        ├─ 2. 更新同仓库全部已打开工作区的 workspace.git（主 checkout + 所有 linked worktree，按最长前缀匹配 checkout）
        ├─ 3. 若有首次识别为 linked 的工作区 → ensure_main_workspace
        ├─ 4. 同步右侧 Prompt worktree 候选（当 prompt_owner 属于该 repo_root 时，直接调用 prompt.apply_worktree_entries）
        ├─ 5. 同步左侧 Agents wt: 绑定（sync_agent_worktrees_on_git_refresh）+ 刷新 Bind worktree 弹窗
        └─ 6. 同步 Todo scope & MoveTodo 目标
```

#### 3.3.3 关键代码骨架

**1. `src/event/git.rs`（统一的 `GitRefreshMonitor`）**：

```rust
/// 空闲/常规状态下已识别 git 仓库的自动刷新周期（按 repo_root 去重）。
pub(crate) const GIT_AUTO_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// 高敏事件（Working -> Idle / FocusGained / 切工作区）触发刷新后的最小去抖间隔。
pub(crate) const GIT_EVENT_DEBOUNCE: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(crate) struct GitRefreshMonitor {
    /// 正在后台执行的查询键（已知仓库用 canonical repo_root，未知用 cwd），严格单飞行。
    inflight: HashSet<PathBuf>,
    /// 每个查询键上次发起刷新的时刻。
    last_refresh_at: HashMap<PathBuf, Instant>,
    /// 被 1s 去抖拦截的高敏事件待补发截止时刻（key -> (due_at, refresh_cwd)）。
    pending_urgent: HashMap<PathBuf, (Instant, PathBuf)>,
    /// 上次观察到各窗格 Agent 是否处于 `Working` 态（检测 Working -> Idle）。
    was_working: HashMap<PaneId, bool>,
    /// 上一次观察到的激活工作区索引（检测切换工作区）。
    last_active_workspace: Option<usize>,
}

impl GitRefreshMonitor {
    /// 标记终端重新获得焦点：所有已打开 git 仓库走 1s 去抖即时刷新；
    /// 非 git 工作区补发一次查询（发现外部 `git init`）。
    pub(crate) fn on_focus_gained(&mut self, state: &mut AppState, now: Instant) {
        let mut seen_repos = HashSet::new();
        let targets: Vec<(PathBuf, PathBuf)> = state
            .workspaces
            .iter()
            .filter_map(|ws| {
                let cwd = ws.cwd.as_ref()?;
                let key = ws
                    .git
                    .as_ref()
                    .map(|g| g.repo_root.clone())
                    .unwrap_or_else(|| cwd.clone());
                seen_repos.insert(key.clone()).then_some((key, cwd.clone()))
            })
            .collect();
        for (key, cwd) in targets {
            self.schedule_urgent(state, key, cwd, now);
        }
    }

    /// 返回下一次自动调度的唤醒截止时刻（5s 周期与 1s 去抖补发取最早）。
    pub(crate) fn next_deadline(&self, state: &AppState) -> Option<Instant> {
        let mut next = self
            .pending_urgent
            .values()
            .map(|(at, _)| *at)
            .min();
        let mut seen = HashSet::new();
        for ws in &state.workspaces {
            let Some(git) = ws.git.as_ref() else { continue; };
            if !seen.insert(&git.repo_root) || self.inflight.contains(&git.repo_root) {
                continue;
            }
            let due = self
                .last_refresh_at
                .get(&git.repo_root)
                .map_or_else(Instant::now, |at| *at + GIT_AUTO_REFRESH_INTERVAL);
            next = Some(next.map_or(due, |cur| cur.min(due)));
        }
        next
    }

    /// 统一调度周期刷新、Working -> Idle 跃迁、工作区切换与去抖补发，并泵送全部 `state.git_requests`。
    pub(crate) fn tick_and_pump(
        &mut self,
        state: &mut AppState,
        sender: &mpsc::UnboundedSender<AppEvent>,
        now: Instant,
    ) {
        self.schedule_periodic_and_transitions(state, now);
        self.pump_requests(state, sender, now);
    }

    /// 后台结果回投时释放单飞行占用（仅释放本任务对应的 `query_key`，避免误删并发的 `repo_root` 锁；同时同步 `last_refresh_at`）。
    pub(crate) fn finish_refresh(&mut self, query_key: &Path, result: &update::GitRefresh, now: Instant) {
        self.inflight.remove(query_key);
        if let update::GitRefresh::Resolved(resolved) = result
            && let Some(repo_root) = resolved.repo_root.as_deref()
        {
            self.last_refresh_at.insert(repo_root.to_path_buf(), now);
        }
    }
}
```

> **重要细节（关于 `AppEvent::GitRefreshed` 的 `key` 与 `cwd`）**：
> `AppEvent::GitRefreshed` 携带 `query_key: PathBuf`（单飞行释放键）、`cwd: PathBuf`（发起查询的目录）与 `result: update::GitRefresh`，配合 `GitRefreshGuard` Drop 守卫在后台任务意外 panic 时自动回投 `GitRefresh::Failed` 释放 `inflight`，确保不会永久卡死单飞行标记。

**2. `src/app/update/worktree.rs`（`apply_git_refresh` 全仓库广播 + Prompt 候选联动）**：

```rust
// 解析出的 WorktreeList 用于匹配同仓库所有已打开工作区的最新 checkout 元数据：
let resolved_list = resolved.repo_root.as_ref().map(|root| git::WorktreeList {
    repo_root: root.clone(),
    entries: resolved.worktrees.clone(),
});

let mut first_linked = Vec::new();
for (index, workspace) in state.workspaces.iter_mut().enumerate() {
    let Some(ws_cwd) = workspace.cwd.as_deref() else {
        continue;
    };
    let exact_match = ws_cwd == cwd;
    let same_repo = resolved_list.as_ref().is_some_and(|list| {
        workspace
            .git
            .as_ref()
            .is_some_and(|g| same_checkout_path(&g.repo_root, &list.repo_root))
            || git::checkout(list, &canonical_or_original(ws_cwd)).is_some()
    });
    if !exact_match && !same_repo {
        continue;
    }
    let next_git = if exact_match {
        resolved.checkout.clone()
    } else if let Some(list) = resolved_list.as_ref() {
        let canon = canonical_or_original(ws_cwd);
        git::checkout(list, &canon).map(|co| WorkspaceGit {
            repo_root: co.repo_root,
            checkout_path: co.checkout_path,
            is_linked: co.is_linked,
            branch: co.branch,
            main_branch: co.main_branch,
        })
    } else {
        None
    };
    let first_metadata = workspace.git.is_none();
    workspace.git_pending = false;
    workspace.git = next_git;
    if first_metadata && workspace.git.as_ref().is_some_and(|g| g.is_linked) {
        first_linked.push(index);
    }
}
```

以及在 `apply_git_refresh` 中对右侧 Prompt 的联动（替代原 `PromptWorktreeListed`）：

```rust
if let Some((repo_root, prev_entries, next_entries)) = refreshed_repo {
    super::agent_worktree::sync_agent_worktrees_on_git_refresh(
        state,
        &repo_root,
        &prev_entries,
        &next_entries,
    );
    super::agent_worktree::refresh_bind_worktree_dialog(state, &repo_root);
    // 统一同步右侧 Prompt 的 worktree 候选（仅在 Prompt 面板可交互时更新，避免 Todo 期间唤醒面板）。
    if super::prompt_panel_active(state)
        && state
            .prompt_owner()
            .git
            .as_ref()
            .is_some_and(|g| same_checkout_path(&g.repo_root, &repo_root))
    {
        let candidates = worktree_candidates(next_entries);
        if state.prompt.apply_worktree_entries(candidates) {
            state.prompt.rebuild_worktree_entries();
        }
    }
}
```

以及 `src/event/commands.rs::pump_prompt_worktree` 简化为纯缓存命中 + 入队统一刷新：

```rust
pub(crate) fn pump_prompt_worktree(state: &mut AppState) {
    if !update::prompt_panel_active(state) {
        return;
    }
    let chooser = state.prompt.worktree_chooser_open();
    let repo = if chooser {
        state.prompt.take_worktree_refresh()
    } else {
        state.prompt.take_worktree_request()
    };
    let Some(repo) = repo else {
        return;
    };
    // 优先用已缓存的 repo_worktrees 立即填充，消除打开选择器的白屏/加载闪烁；
    // 同时向统一 GitRefreshMonitor 登记一次即时刷新获取磁盘最新态。
    if let Some(entries) = state.repo_worktrees.get(&repo).cloned() {
        let candidates = update::worktree_candidates(entries);
        if state.prompt.apply_worktree_entries(candidates) {
            state.prompt.rebuild_worktree_entries();
        }
    }
    update::request_git_refresh(state, &repo);
}
```

> 注意：当 `GitRefresh::Failed` 到达时，若当前 `prompt_owner().git.repo_root == cwd` 且 `prompt.worktree_loading()`，也顺便调用 `state.prompt.worktree_failed()`，保证与原失败降级语义完全一致！
> 另外，对于 `state.workspaces` 里某个原本在仓库里的工作区，如果它的 linked worktree 目录已被删除但工作区标签还开着，`git::checkout(list, &canon)` 返回 `None` 时注意保留原 `workspace.git` 还是置 `None`？**重要边界**：若目录已在磁盘被删除，`canonical_or_original` 失败，直接置 `None` 会导致它从分组树里突然跳出；因此对于非 `exact_match` 的兄弟工作区，仅当 `git::checkout(list, &canon)` 命中 `Some(co)` 时才更新其 `workspace.git`（若未命中说明该 linked worktree 已被 git 移除，将其保留或由它自己的 `exact_match` 刷新决定——如果它在 `prev_entries` 中存在而在 `next_entries` 中已不存在，说明确已被 `git worktree remove`，可由 `exact_match` 刷新处理，避免误伤路径大小写/软链差异！）。更精准做法：匹配 `list.entries` 时使用 `same_checkout_path(&entry.path, &ws_git.checkout_path)` 精确对齐该工作区对应的 entry！这样既能实时更新每个兄弟工作区的 `branch` 和 `main_branch`，又绝对安全！

**3. 清理 `src/event/agent_worktree.rs`**：
- 删除 `AgentWorktreeMonitor` 中的 `last_git_refresh_at`、`pending_transition_at`、`was_working` 与 `maybe_schedule_git_refresh`（已完整迁入 `GitRefreshMonitor`）。
- `AgentWorktreeMonitor` 仅保留 `session_cwd_sync`（1500ms 补采 CLI 会话源 `cwd`）及其 `next_deadline` / `maybe_schedule_session_cwd_sync` / `finish_sync`。
- 同步迁移原 `transition_debounce_schedules_pending_retry_without_dropping_refresh` 单元测试到 `src/event/git/tests.rs`（或 `src/event/git.rs` 对应测试模块）。

---

### 3.4 需求四：在 `lx` 输入框与 `prompt` 编辑区移除 `_…_` 与 `__…__`

#### 3.4.1 根因与影响面确认

- `src/ui/markdown.rs::scan` 共有 3 处生产调用方：
  1. `src/ui/main_content/lx/input.rs::draw_with_paste_items`（`lx` 主输入框、BTW composer、Agents 追问 composer 共用）；
  2. `src/ui/right_panel/prompt/mod.rs::render_with_paste_items`（右侧 `prompt` 编辑区）；
  3. `src/ui/main_content/lx/history/tool/file_diff.rs::markdown_spans`（`.md` 文件 diff 高亮，跟随编辑区词法器）。
- 聊天消息阅读渲染器 `src/ui/markdown_render/inline.rs` 是独立模块，已有 CommonMark 词内下划线保护，**不做修改**。
- `src/ui/markdown.rs::is_rule` 识别块级水平线 `---` / `***` / `___`，属于块级规则而非行内斜体，**不做修改**。

#### 3.4.2 关键代码变更（`src/ui/markdown.rs`）

```rust
/// 粗体分隔符：仅支持 `**`（不将 `__…__` 解析为粗体，避免误高亮 `__init__` 等代码标识符）。
fn strong_delimiter(rest: &str) -> Option<&str> {
    rest.starts_with("**").then_some("**")
}

/// 斜体分隔符：仅支持单个 `*`（排除 `**`；不将 `_…_` 解析为斜体，避免误高亮 `file_version` 等蛇形命名）。
fn emphasis_delimiter(rest: &str) -> Option<char> {
    let mut chars = rest.chars();
    let ch = chars.next()?;
    if ch != '*' {
        return None;
    }
    (chars.next() != Some('*')).then_some('*')
}
```

---

### 3.5 补充需求五 & 六：Agent 退出清理、退出保留态身份脱敏与菜单收敛（D5 / D6）

1. **退出回到 shell 时的状态清理（`src/app/update/pane/runtime.rs`）**：
   - `update_pane_agent(..., None)` 统一清空 `pane.terminal_agent_session = None`、`pane.terminal.clear_lx_session_id()`、`pane.terminal_agent_command = None`。
   - 仅当窗格仍持有用户手动标题/Prompt 绑定（`terminal_agent_title`）或 worktree 绑定（`terminal_agent_worktree`）时，保留为已退出占位态（`terminal_agent_exited = pane.has_retained_agent_metadata(Some(retained_kind))`）；无手动绑定时整条从左侧 `Agents` 移除。
   - 后续在该窗格启动新/同类 Agent 时（`update_pane_agent(..., Some(next))`）：迁移 `terminal_agent_title` 与 `wt_binding.manual == true` 的手动 worktree 绑定（自动探测 worktree 绑定清空）；若 `next.kind == AgentKind::Lx`，保留新进程提前到达的 `terminal.lx_session_id` 供立即绑定（`feed_pane` 在未探测到 `Lx` 前仅由 `terminal.lx_session_id` 缓冲，不提前写入 `terminal_agent_session`）。
2. **退出保留态身份脱敏与菜单/弹窗收敛**：
   - 侧栏第一行（`src/ui/left_panel/agents.rs`）、右键菜单标题（`src/ui/overlay/menu.rs`）与 `Bind worktree` 弹窗标题（`src/ui/overlay/bind_worktree.rs`）对已退出保留态统一显示 `text::AGENT_EXITED_LABEL`（`"exited"`），不再显示原 Agent 名。
   - 右键菜单（`src/app/update/menu/agent.rs`）对 `entry.exited` 隐藏 `Restart` 与 `Bind session`，并在 `activate_agent_menu` 中加运行态守卫。
   - 持久化与恢复（`src/app/state/workspace_layout.rs`、`src/db/service/layout.rs`）：退出保留项落库 `terminal_command: None`，恢复 `terminal_agent_exited` 时统一清空旧 `terminal_agent_session` 与 `terminal_agent_command`，不触发点击隐式 resume。

---

## 4. 文件变更矩阵与规范核对

| 文件路径 | 变更性质 | 对应需求 | 行数约束核查 |
| --- | --- | --- | --- |
| `src/agent_session/matcher.rs` | 修改：`PaneProbeInput` 加 `was_working_since_sync`、`match_workspace_sessions` 接收 `pre_claimed`、禁用 `Lx` Level 2/3、精确 ID 标题刷新、收紧外部 Agent Level 3 并发仲裁 | 需求一 / Review | ≤1000 |
| `src/agent_session/tests.rs` | 修改：补充 `Lx` 屏蔽、外部 Agent 空闲新窗格不串号、并发消歧与空闲标题刷新测试 | 需求一 / Review | ≤1500 |
| `src/event/agent_session.rs` | 修改：按 `AgentKind` 预收集全窗格 `pre_claimed`、`Lx --session` 消费标记登记、`recently_working` 追踪 | 需求一 / Review | ≤1000 |
| `src/event/session.rs` | 修改：`poll_active_agents_with_tracker` 记录 `Working` 及 `Working → Idle` 跃迁、处理同种类快重启 `pid_changed` | 需求一 / Review | ≤1000 |
| `src/app/state/lx/cwd_switch.rs` | 修改：新增 `mention_cwd`、`startup_cwd`、`latest_user_switch_cwd`、`persisted_mention_cwd` | 需求二 / Review | ≤1000 |
| `src/app/update/pane/popups.rs` | 修改：`lx_mention_root_for_pane` 改读 `mention_cwd`；`sync_lx_mention_root` 同步 `startup_cwd`（与 `workspace_cwd_for_pane` 对齐） | 需求二 / Review | ≤1000 |
| `src/app/update/chat/cwd_switch.rs` | 修改：`apply_session_cwd_switched` 增加 `update_mention` 参数；`sync_session_cwd_after_rewind` 恢复 `mention_cwd` | 需求二 | ≤1000 |
| `src/app/update/chat/mod.rs` & `steer.rs` & `slash.rs` | 修改：`prepare_user_message` 使用 `lx_mention_root_for_pane`（支持失效回退）；空 `/cd` 复位检查 `mention_cwd` | 需求二 / Review | ≤1000 |
| `src/chat/prepare.rs` & `src/chat/btw.rs` | 修改：`mention_root != active_cwd` 时 `<user_references>` 相对路径展开为绝对路径；`/btw` 同步重定位 `@` 引用 | Review (P0-1/P2-3) | ≤1000 |
| `src/event/chat/cwd_switch.rs` & `stream_start.rs` & `steer.rs` & `rewind.rs` & `btw.rs` & `src/db/service/chat_load.rs` | 修改：工具/手动 `/cd` 分流、`/resume`/`/rewind` 恢复（含草稿 `/cd`）、发送与 steer 展开引用路径 | 需求二 / Review | ≤1000 |
| `src/ui/main_content/lx.rs` | 修改：`draw_local_input_top_labels` 优先回退 `startup_cwd` | 需求二 | ≤1000 |
| `src/event/git.rs`（+ `tests.rs`） | 重构/扩展：统一 `GitRefreshMonitor`、单飞行守卫、5s 定时（避让退避）+ 1s 去抖、稳定工作区切换检测 | 需求三 / Review | ≤1000 |
| `src/event/agent_worktree.rs` & `commands.rs` & `mod.rs` & `dispatch.rs` & `standalone.rs` | 修改：接入 `GitRefreshMonitor`，传入 `query_key`，空缓存保护，移除 `PromptWorktreeListed` 与 `git_inflight` | 需求三 / Review | ≤1000 |
| `src/app/update/worktree.rs` & `menu/mod.rs` & `src/app/prompt/mention.rs` | 修改：`apply_git_refresh` 全仓库广播（含 `ws.git == None` 兄弟初始化与按 `query_key` 失败回退）、展开 worktree 与非 git 右键刷新 | 需求三 / Review | ≤1000 |
| `src/ui/markdown.rs` & `src/ui/markdown/tests.rs` | 修改：移除 `_…_` 与 `__…__` 匹配并更新/补充单测 | 需求四 | ≤1000 |
| `src/app/update/pane/runtime.rs` & `menu/agent.rs` & `src/ui/left_panel/agents.rs` & `src/ui/text/workspace.rs` & `src/ui/overlay/{menu,bind_worktree}.rs` & `src/app/state/workspace_layout.rs` & `src/db/service/layout.rs` | 修改：Agent 退出清理会话与命令、手动 worktree 保留、OSC 抢跑保护、`exited` 脱敏、右键菜单收敛与持久化对齐 | 需求五 & 六 / Review | ≤1000 |

**规范红线复核**：
- `app/` 保持纯内存、零 IO（`mention_cwd` 磁盘 `is_dir()` 校验全部放在 `db/service` 与 `event/` 完成）。
- `ui/` 保持纯渲染、只读状态。
- 生产代码禁用 `unwrap()` / `expect()`，日志仅走 `tracing`。
- `src/event/mod.rs` 当前约 964 行，删除 `git_inflight` 后接入 `GitRefreshMonitor` 须保证不超 1000 行（必要时将辅助调度封装进 `src/event/git.rs`）。
- 所有涉及的规范文档（如 `docs/standards/tui-design-requirements.md` 中描述 git 刷新与 `@` 提及根跟随规则的段落）在收尾同步更新。

---

## 5. 风险与回滚考量

1. **风险 1（外部 CLI Agent 极快无 Working 观测的会话切换）**：
   - 若某外部 Agent 仅靠终端输入切了历史会话且未触发 `Working` 状态，Level 2（OSC 标题匹配）与 Level 1（Claude PID / `argv`）仍正常工作；只有“无 PID、无标题变化、且从未 `Working`”的空闲窗格才会被 Level 3 拦截，这正是消除新建串号的必要约束。
2. **风险 2（5s 周期性 `git worktree list` 的性能与大仓库开销）**：
   - 单仓库 `git worktree list --porcelain` 仅读 `.git/worktrees/*/HEAD` 元数据，不扫描工作树文件，典型耗时 3–8ms；同时 `GitRefreshMonitor` 按 `repo_root` 去重且严格单飞行（慢磁盘未返回前绝不重入），不会堆积线程。
3. **风险 3（`/cd` 切换到 Agent 当前已在的目录时的 DB 落库幂等）**：
   - 需在实施时检查 `src/db/cwd_switch.rs::record_cwd_switch` 对 `from_cwd == to_cwd` 的处理，确保当 `active_cwd == /B` 且 `mention_cwd == /A` 时，用户手动 `/cd /B` 能正确落库一条 `User` 记录，保证 `/resume` 后 `@` 面板仍停留在 `/B`。
4. **风险 4（既有单测更新）**：
   - 既有测试中明确断言“Agent `change_directory` 更新 `@` 提及根”、“`_i_` / `text_with_underscores` 被识别为斜体”、“`PromptWorktreeListed` 事件”的用例需同步更新为新契约，其余回归测试必须全绿。

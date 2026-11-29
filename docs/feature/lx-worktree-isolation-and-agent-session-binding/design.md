# 内部 `lx` 跨工作区隔离与侧栏 Agents 会话绑定：设计文档

> 状态：**已合并至 `dev` 主分支，并已清理 `.worktrees/lx-worktree-isolation-and-agent-session-binding` 与特性分支**
> 日期：2026-11-28。
> 需求来源：
> 1. **Bug 修复**：在 `@src/ui/main_content/lx/`（内部 `lx` 独立窗口链路）中，其他 git 工作区修改内部 `lx` 会导致主工作区的内部 `lx` 无法打开；期望主工作区与其他 git 工作区正常打开、互不影响。
> 2. **功能增强**：在 `@src/ui/left_panel/` 的 `Agents` 分区中，为每个 Agent 条目绑定对应的 Agent session，支持运行中切会话自动跟随改绑、重启/点击已退出项直接打开对应对话，以及右键手动 `Bind session` / `Unbind session`；`AgentKind` 精简为保留 `lx`、`opencode`、`codex`、`claude`、`agy`（`Antigravity`），移除 `gemini`、`cursor`、`pi`、`kimi`。
>
> 目标模块：`scripts/lx`、`src/main.rs`、`src/cli/`、`src/pty/`、`src/db/`、`src/platform/`、`src/terminal/`、`src/detect/`、`src/agent_session/`（新增）、`src/app/`、`src/event/`、`src/ui/`。
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`。
> 数据库变更：**`SCHEMA_VERSION` 41 → 42**（`workspace_agent` 表增量 `ALTER TABLE ADD COLUMN terminal_session_id TEXT` 与 `terminal_session_title TEXT`，幂等迁移，无整表重建）。

---

## 1. 已确认的边界决策（Grill Me 收口）

以下 7 项核心边界均已逐项向用户确认并达成一致：

| # | 决策主题 | 已确认行为 |
|---|---|---|
| Q1 | Bug 1 隔离范围 | 同时覆盖**二进制/启动源隔离**与**数据库/共享配置防串扰兜底**，确保其他 git 工作区修改内部 `lx` 代码、构建失败或改动表结构时，主工作区内部 `lx` 始终可正常打开、互不影响。 |
| Q2 | 窗格内 `lx` 二进制与 DB 归属 | 在 `lx-tui` 窗格内（`LX_TUI_PANE=1`）启动内部 `lx` 时，默认直接复用**外层运行中 `lx-tui` 的二进制与数据库作用域**（不再被窗格 cwd 切到的其他 worktree 触发重编）；开发构建的 DB 隔离优先按**编译来源仓库（`CARGO_MANIFEST_DIR`）**判定 linked worktree，其次回退 `cwd`，确保其他 worktree 编译出的二进制无论在何目录运行都绝不污染主库 `~/.lx-t-dev/db/lx.db`；单独调试某 worktree 的 `lx` 可走 `cargo run --bin lx -- chat`、`LX_TUI_REBUILD=1 lx` 或外部独立终端。 |
| Q3 | `AgentKind` 保留与移除清单 | 保留 **5 种**：内置 `Lx` + 外部 `OpenCode`、`Codex`、`Claude`、`Antigravity`（`agy`）；彻底移除 **4 种**：`Gemini`、`Cursor`、`Pi`、`Kimi`。 |
| Q4 | 点击与重启恢复语义 | 运行中条目左键点击聚焦窗格；**已退出/休眠且绑定了 `session_id` 的条目，左键点击自动切到该窗格并执行对应 resume 命令打开原对话**；右键 `Restart` 默认续接已绑定的 `session_id`；重启 `lx-tui` / 重开工作区时，上次运行中的 Agent 自动带 `session_id` 恢复原对话，上次已退出保留的保持休眠、点击再拉起；**用户在 `opencode` 等 Agent 内切换会话时，侧栏条目必须自动同步切换绑定会话**。 |
| Q5 | 会话追踪与手动兜底 | **自动追踪同步为主 + 右键菜单 `Bind session` / `Unbind session` 手动兜底**。自动追踪按「进程参数 / 专属协议（`lx` OSC、`claude` PID 文件） → 终端 OSC 标题匹配 → 本地存储活跃时间增量匹配（同工作区防串号去重）」分级同步；右键 `Bind session` 可从该 Agent 当前工作区的历史会话列表中手选绑定。 |
| Q6 | 退出保留规则与侧栏展示 | 只要条目**有自定义标题/Prompt 绑定 OR 已绑定有效 `session_id`**，进程退出后均保留在左侧栏（休眠态）；已退出态第一行显示**灰色原 Agent 名**（如 `○ opencode`、`○ claude`，不再笼统显示 `exited`）；第二行优先级为「自定义标题/Prompt 绑定（保留原 `&&&` 状态色）> 绑定 session 标题（`muted` 灰字）> `(no title)`」。 |
| Q7 | 手动 `Bind session` / `Unbind session` 生效动作 | 弹窗选中确认后：若窗格已退出，立刻聚焦并拉起新 session；若窗格正在运行且选了不同 session，直接原地重启并切入新 session；若选的是当前正在运行的同一 session，不重启、仅聚焦。`Unbind session`（行内二次确认）只清绑定、不杀运行中进程；若已退出且无标题/Prompt 绑定，则从侧栏移除。 |

---

## 2. 问题根因分析（Bug 1：内部 `lx` 跨 git 工作区互相影响）

### 2.1 现有启动与数据链路中的耦合点

通过核查 `scripts/lx`、`src/main.rs`、`src/pty/mod.rs`、`src/detect/mod.rs`、`src/db/mod.rs` 与 `src/db/service.rs`，确认存在三条跨工作区耦合链路：

1. **启动命令耦合（`scripts/lx` + `PtySession::spawn`）**：
   - 本机 `~/.local/bin/lx` 指向 `<主仓库>/scripts/lx`。
   - `scripts/lx:15-26` 根据调用时 `pwd` 判定 `git -C "$current" rev-parse --git-common-dir`；只要 `pwd` 落在同一仓库的任何 linked worktree，就切换 `root=$current_root` 并现场执行 `(cd "$root" && cargo build --bin lx --quiet)`。
   - `PtySession::spawn`（`src/pty/mod.rs:48-53`）只注入 `LX_TUI_PANE=1`，未传递外层 `lx-tui` 的二进制路径或数据库路径。
   - `detect::installed_agents_with_builtin_lx`（`src/detect/mod.rs:86-109`）只要 `PATH` 命中 `lx` 就跳过 `current_exe()` 兜底，写入裸命令 `lx`。
   - **后果**：在主工作区运行的 `lx-tui` 内（包括在 worktree 窗格里或当其他 worktree 正在修改/占用编译产物、修改 `scripts/lx` 时）执行 `lx`，会触发外部 `cargo build` 或构建失败，导致内部 `lx` 无法打开；即使编译成功，也会拖慢启动并跑成与外层 `lx-tui` 版本不一致的二进制。

2. **开发库隔离仅看运行时 `cwd`，不看编译来源仓库（`src/main.rs:140-145`）**：
   - 当前实现：
     ```rust
     fn database_worktree() -> Option<PathBuf> {
         if !is_dev_environment() {
             return None;
         }
         git::linked_worktree_root(Path::new("."))
     }
     ```
   - **致命漏洞**：当其他 linked worktree（如 `.worktrees/feat-a`）推进了 `SCHEMA_VERSION`（例如 v41 → v42），如果该 worktree 编译出的二进制在主工作区、其他项目仓库或 `$HOME` 下运行（`cwd` 不是 linked worktree），`git::linked_worktree_root(".")` 返回 `None`，它会直接打开并升级主库 `~/.lx-t-dev/db/lx.db`！随后主工作区（仍停在旧版 `SCHEMA_VERSION`）再打开内部 `lx` 时，触发 `DbError::UnsupportedSchema`，持久化失效甚至异常。
   - 同样的问题也存在于 `src/cli/context.rs:51,58,108`、`src/settings/service.rs:192-194`、`src/chat/usage_recorder.rs:266-279` 与 `src/chat/agent/exec/mod.rs:367-376`。

3. **共享配置与损坏/高版本字段容错**：
   - `~/.lx-t-dev/settings.json` 与 `~/.lx-t-dev/config/*.json` 由各工作区共享。需核查所有反序列化结构均不使用 `#[serde(deny_unknown_fields)]`，确保其他 worktree 新增配置字段后主工作区内部 `lx` 仍能正常解析并启动。

### 2.2 隔离修复方案（四层防线）

```text
外层 lx-tui (主工作区 / 任意 worktree 启动)
  │  解析 dev DB 路径：优先 CARGO_MANIFEST_DIR 的 linked_worktree_root → 回退 cwd
  │  拿到 host_exe (同目录 sibling `lx` 优先，回退 current_exe) + host_db (Persistence::database_path)
  ▼
PtySession::spawn (src/pty/mod.rs)
  │  注入环境变量：
  │    LX_TUI_PANE=1
  │    LX_TUI_HOST_EXE=<host_exe>
  │    LX_TUI_HOST_DB=<host_db>      (仅非空时注入)
  ▼
窗格内敲 `lx` 或 New agent → `lx`
  │
  ├─ scripts/lx: 若 LX_TUI_PANE 非空非 0 且 LX_TUI_REBUILD != 1 且 -x "$LX_TUI_HOST_EXE"
  │     ──► 直接 exec "$LX_TUI_HOST_EXE" "$@"  (0 编译、秒开、完全不受其他 worktree 源码改动影响)
  │
  └─ 独立终端 / LX_TUI_REBUILD=1 / cargo run --bin lx
        ──► unset LX_TUI_HOST_DB 并构建当前仓库执行；
            且 Rust 侧校验 LX_TUI_HOST_MANIFEST_DIR == CARGO_MANIFEST_DIR 与未覆写 LX_TUI_ENV 才继承宿主库，
            保证异源 worktree 二进制绝对锁定自身 worktree DB、绝不污染宿主库 lx.db
```

#### 关键代码设计 1：`src/git/mod.rs` 与 `src/db/mod.rs` 统一开发库解析

在 `src/db/mod.rs` 新增环境常量与统一解析入口（同时保留 `#[cfg(test)]` 隔离不被 `LX_TUI_HOST_DB` 干扰）：

```rust
// src/pty/mod.rs
pub const LX_TUI_PANE_ENV: &str = "LX_TUI_PANE";
/// 外层 lx-tui 注入的同源可执行文件路径：窗格内执行 `lx` 直接复用，避免被其他 worktree 源码触发重编。
pub const LX_TUI_HOST_EXE_ENV: &str = "LX_TUI_HOST_EXE";
/// 外层 lx-tui 注入的数据库路径：仅在嵌套窗格（`LX_TUI_PANE=1`）、未显式设置 `LX_TUI_DB_PATH`/`LX_TUI_ENV`
/// 且二进制与宿主同源（`LX_TUI_HOST_MANIFEST_DIR` 匹配 `CARGO_MANIFEST_DIR`）时生效。
pub const LX_TUI_HOST_DB_ENV: &str = "LX_TUI_HOST_DB";
/// 外层 lx-tui 编译期 `CARGO_MANIFEST_DIR`：防止窗格内 `cargo run` / `LX_TUI_REBUILD=1` 跨 worktree 误继承宿主库。
pub const LX_TUI_HOST_MANIFEST_ENV: &str = "LX_TUI_HOST_MANIFEST_DIR";
```

```rust
// src/db/paths.rs（从 src/db/mod.rs 拆出，保持主文件 < 920 行）
/// 嵌套窗格继承的宿主数据库路径：需满足 `LX_TUI_PANE` 激活、未覆写 `LX_TUI_ENV`/`LX_ENV`、
/// 存在非空 `LX_TUI_HOST_DB`，且（`LX_TUI_HOST_MANIFEST_DIR` 缺省或等于当前编译来源目录）。
pub(crate) fn inherited_host_db_path() -> Option<PathBuf> { ... }

/// 默认数据库路径优先级：
/// 1. `#[cfg(test)]` 测试覆盖 (`test_db_override`)
/// 2. 显式 `LX_TUI_DB_PATH`
/// 3. 嵌套窗格同源继承的 `LX_TUI_HOST_DB`（`inherited_host_db_path()`）
/// 4. 环境 + linked worktree 推导（`database_path`）
pub fn default_db_path(linked_worktree: Option<&Path>) -> Result<PathBuf> { ... }
```

> **重要细节**：`src/platform/lock.rs::lock_root()` 与 `db::default_db_path` 保持同一套数据库作用域映射——标准默认主 dev 库（`~/.lx-t-dev/db/lx.db`）落 `~/.lx-t-dev/locks`，标准 prod 库（`~/.lx-t/db/lx.db`）落 `~/.lx-t/locks`，而任何 worktree 隔离库或显式 `LX_TUI_DB_PATH`（及宿主继承的隔离库）均按真实 DB 路径哈希落到同一 `db-<hash>` 锁目录（`Database::open_default` 登记已打开路径缓存），确保宿主 `lx-tui`、嵌套 `lx` 与 CLI 使用完全一致的锁目录；而在 `#[cfg(test)]` 下 `test_home_override` / `test_db_override` 优先，避免在窗格内跑 `cargo test` 时被宿主环境干扰。

#### 关键代码设计 2：编译来源优先的 linked worktree 探测（`src/git/mod.rs`）

```rust
// src/git/mod.rs
/// 解析当前进程开发期数据库隔离根：
/// 1. 优先检查编译来源目录（`CARGO_MANIFEST_DIR`）：若当前二进制是从 linked worktree 编译出来的，
///    无论在何目录启动都锁定该 worktree 的隔离库，绝不写入主 checkout 的 `~/.lx-t-dev/db/lx.db`。
/// 2. 若二进制来自主 checkout（或源码目录已不存在），再回退按运行目录 `cwd` 判定。
pub fn dev_database_worktree(cwd: &Path) -> Option<PathBuf> {
    dev_database_worktree_with(Some(Path::new(env!("CARGO_MANIFEST_DIR"))), cwd)
}

pub(crate) fn dev_database_worktree_with(
    manifest_dir: Option<&Path>,
    cwd: &Path,
) -> Option<PathBuf> {
    if let Some(dir) = manifest_dir
        && dir.is_dir()
        && let Some(worktree) = linked_worktree_root(dir)
    {
        return Some(worktree);
    }
    linked_worktree_root(cwd)
}
```

同步替换 `src/main.rs::database_worktree()`、`src/cli/context.rs`、`src/settings/service.rs`、`src/chat/usage_recorder.rs` 与 `src/chat/agent/exec/mod.rs` 中的裸 `linked_worktree_root` 调用（`src/config/subagents/discover.rs` 用于项目角色目录扫描，语义不同，不替换）。

#### 关键代码设计 3：宿主可执行文件解析与 `PtySession::spawn` 注入（`src/pty/mod.rs`）

```rust
// src/pty/mod.rs
/// 窗格 PTY 继承的宿主隔离上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PtyHostContext {
    pub host_exe: Option<PathBuf>,
    pub host_db: Option<PathBuf>,
    pub host_manifest_dir: Option<PathBuf>,
}

/// 推导宿主内部 `lx` 可执行文件：若当前可执行文件同目录下存在可执行 `lx`（Windows 为 `lx.exe`）
/// 且修改时间不早于 `current_exe`（避免 `cargo run` 命中残留旧 `lx`），优先使用它以保持进程 `comm = lx`；
/// 否则回退 `current_exe()`（`detect` 同时识别 `lx` 与 `lx-tui`）。
pub fn resolve_host_lx_exe(current_exe: Option<PathBuf>) -> Option<PathBuf> { ... }
```

`PtySession::spawn_with_host(id, cols, rows, cwd, host, on_event)` 在 `CommandBuilder` 上写入或清理（为 `None` 时 `env_remove`，避免继承外部残留环境）：
- `command.env(LX_TUI_PANE_ENV, "1");`
- `LX_TUI_HOST_EXE` / `LX_TUI_HOST_DB` / `LX_TUI_HOST_MANIFEST_DIR`（有值 `env`，无值 `env_remove`）。

原有 `PtySession::spawn(...)` 保留为兼容包装（调用 `spawn_with_host(..., PtyHostContext::default(), ...)`），避免大规模改坏测试调用点。`src/event/session.rs::reconcile_sessions` 传入 `persistence.database_path()` 构造的 `PtyHostContext`。

#### 关键代码设计 4：`scripts/lx` 嵌套窗格零编译直通

```sh
#!/bin/sh
set -eu

# 运行在 lx-tui 窗格终端内时，默认直接复用外层正在运行的同源二进制：
# 避免窗格切到其他 git worktree（或其正在修改/编译失败）时影响内部 lx 启动。
# 若需在窗格内显式按当前 worktree 重编调试，可传 `LX_TUI_REBUILD=1 lx`。
if [ "${LX_TUI_PANE:-}" != "" ] && [ "${LX_TUI_PANE:-}" != "0" ] \
    && [ "${LX_TUI_REBUILD:-0}" != "1" ] \
    && [ "${LX_TUI_HOST_EXE:-}" != "" ] && [ -x "${LX_TUI_HOST_EXE}" ]; then
    exec "$LX_TUI_HOST_EXE" "$@"
fi
```

#### 关键代码设计 5：`src/detect/mod.rs` 内置 `lx` 兜底对齐
`with_builtin_lx` 使用 `crate::pty::resolve_host_lx_exe(exe)`：当 `PATH` 不含 `lx` 时，优先指向同目录 `lx` 二进制并拼 `chat`；当 `PATH` 命中 `lx`（`scripts/lx`）时，保持简洁命令 `lx`（运行期经 `LX_TUI_HOST_EXE` 秒开且无绝对路径硬编码残留）。

---

## 3. `AgentKind` 精简设计（保留 5 种，移除 4 种）

### 3.1 保留与移除清单

```rust
// src/detect/mod.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
    /// lx 自身：工作区窗格终端里启动的独立 `lx` 对话窗口。
    Lx,
    OpenCode,
    Codex,
    Claude,
    Antigravity,
}

pub const ALL_AGENT_KINDS: [AgentKind; 5] = [
    AgentKind::Lx,
    AgentKind::OpenCode,
    AgentKind::Codex,
    AgentKind::Claude,
    AgentKind::Antigravity,
];
```

| `AgentKind` | DB 串 (`agent_kind_to_str`) | UI 标签 (`agent_label`) | 启动/识别别名 (`launch_names`) | Resume 命令格式 |
|---|---|---|---|---|
| `Lx` | `"lx"` | `"lx"` | `&["lx", "lx-tui"]` | `<base> chat --session <id>`（若 `<base>` 为 `lx` 或以 `chat` 结尾则去重处理） |
| `OpenCode` | `"opencode"` | `"opencode"` | `&["opencode", "opencode2", "open-code"]` | `<base> -s <id>` |
| `Codex` | `"codex"` | `"codex"` | `&["codex"]` | `<base> resume <id>` |
| `Claude` | `"claude"` | `"claude"` | `&["claude", "claude-code"]` | `<base> --resume <id>` |
| `Antigravity` | `"antigravity"` | `"agy"` | `&["agy", "antigravity", "antigravity-cli"]` | `<base> --conversation <id>` |

### 3.2 移除范围与历史兼容
- 从 `src/detect/mod.rs` 移除 `Gemini`、`Cursor`、`Pi`、`Kimi` 及其 `Tail::blocked` / `Tail::working` / `moon_line` / `is_moon` 死代码（`is_spinner` 保留 Claude 半圆与盲文点阵）。
- 从 `src/app/state/workspace_layout.rs::agent_kind_to_str`、`src/ui/text/workspace.rs::agent_label` 移除这 4 个分支。
- 历史 DB 兼容性：`workspace_agent.terminal_agent_kind` 是无 `CHECK` 的 `TEXT` 列；旧库中残留的 `"gemini"` / `"cursor"` / `"pi"` / `"kimi"` 行经 `agent_kind_from_str` 返回 `None` 后在 `src/db/service/layout.rs:118-120` 静默跳过，不会报错。
- `src/chat/hybrid/adapters.rs` 仅引用 `AgentKind::OpenCode` 与 `launch_names`，完全不受影响。

---

## 4. 侧栏 Agents 会话绑定、动态切换追踪与点击重开设计

### 4.1 总体架构与模块边界（严格遵守 1000 行单文件上限）

由于现有多个文件已接近或超过 900–1000 行（`src/platform/mod.rs` 1009 行、`src/app/update/menu.rs` 990 行、`src/app/overlay.rs` 982 行、`src/event/overlay.rs` 909 行、`src/ui/left_panel/mod.rs` 900 行），本次按职责拆出独立子模块，保证所有生产文件 ≤ 1000 行：

```text
src/
  platform/
    mod.rs                      抽出进程探测到 process.rs（降回 ~760 行）
    process.rs                  新增：ForegroundProcess { pid, name, argv } 与 foreground_process_info（macOS/Linux）
  agent_session/                新增：Agent 会话命令构建、本地会话发现与动态追踪纯算法（不依赖 ui/event）
    mod.rs                      类型定义、strip_resume_args、build_resume_command、parse_session_from_argv
    discovery.rs                只读发现 5 种 Agent 当前工作区历史会话（lx/opencode/codex/claude/agy）
    matcher.rs                  纯匹配与防串号去重逻辑（OSC 标题匹配、活跃时间增量匹配、切会话判定）
    tests.rs                    单元测试
  terminal/
    mod.rs                      ClearWatcher 新增 OSC 777;lx-session;<id|none> 解析与 take_lx_session_update
  cli/
    mod.rs                      ChatCli 新增 `-s, --session <ID>`；parse_chat 解析；help.rs 更新帮助
  db/
    mod.rs                      SCHEMA_VERSION = 42
    paths.rs                    新增（从 mod.rs 拆出）：inherited_host_db_path()、default_db_path()、已打开 DB 路径缓存
    external_agents.rs          新增：lx / opencode / agy 本地 SQLite 会话只读查询（READ_ONLY + 200ms busy_timeout）
    migration.rs                migrate_v42_agent_session_binding：workspace_agent 增列 terminal_session_id / terminal_session_title
    workspace_layout.rs         PersistedAgent 增 terminal_session_id / terminal_session_title 读写
    service/layout.rs           恢复绑定会话、构建 resume 启动命令、支持无标题但绑 session 的退出保留
  app/
    state/pane.rs               AgentSessionBinding、Pane.terminal_agent_session / terminal_agent_pid / terminal_in_shell、retained_terminal_agent 扩展
    state/workspace_layout.rs   快照抽取与基础命令去参归一化
    state/compact.rs            SidebarAgentEntry 增加 has_session: bool（维持 Copy）
    overlay/
      mod.rs                    （原 overlay.rs 拆分）核心枚举、Menu、通用输入
      bind_session.rs           新增：BindSessionDialog 状态与过滤/滚动方法
      move_todo.rs              （从 overlay.rs 拆出）MoveTodoDialog 状态
    effects.rs                  新增 Effect::ListAgentSessions
    update/
      bind_session.rs           新增：BindSession 弹窗交互、确认绑定/切会话、解绑、点击激活/重开
      pane/runtime.rs           退出保留、换 Agent/新进程清旧绑定、Restart 带 session 重启、OSC session & 标题同步
      menu/
        mod.rs                  （原 menu.rs 拆分）通用右键菜单分派
        agent.rs                新增（从 menu.rs 拆出）：Agents 右键菜单（Bind/Unbind session）与关闭逻辑
      dialog.rs                 接入 BindSession 按键路由
      agent_title.rs            close_agent_overlays_for_pane 覆盖 Overlay::BindSession 并清理手势
  event/
    standalone.rs               启动同步解析 git 仓根并加载 `--session <id>`；仅本地模式 emit `OSC 777;lx-session;<id|none>`
    agent_session.rs            新增：后台 spawn_blocking 轮询（带 sync_generation / expected_pid 防并发覆盖）与 BindSession 列表加载
    session.rs                  poll_active_agents_with_tracker 改调 foreground_process_info、同步 pid/argv/terminal_in_shell
    overlay/
      mod.rs                    （原 event/overlay.rs 拆分）浮层通用点击路由
      bind_session.rs           新增：BindSession 弹窗点击/双击/按钮路由
    mouse/
      hit.rs                    handle_sidebar_press 点击 Agent 改为调用 update::activate_agent_item
      press/overlay_scrollbar.rs（从 press.rs 拆出）含 BindSession 滚动条按下
      drag/overlay.rs           接入 BindSession 滚动条拖拽
      wheel.rs                  接入 BindSession 滚轮滚动
    mod.rs                      新增 AppEvent::AgentSessionsListed / AgentSessionSynced 与非阻塞轮询节拍
  ui/
    left_panel/agents.rs        已退出态第一行显示灰色原 Agent 名、第二行回退绑定 session 标题（保留 `[⇄]` 配对同步图标）
    overlay/bind_session.rs     新增：BindSession 居中模态渲染与命中几何（复用 modal / scrollbar / dialog）
    overlay.rs & overlay/menu.rs 接入 BindSession 渲染与菜单项文案
    text/workspace.rs           新增全英文文案常量（菜单、弹窗、空态、按钮；同步移除 `AGENT_EXITED_LABEL`）
```

### 4.2 状态与持久化模型

#### `src/app/state/pane.rs`
```rust
/// 绑定到侧栏 Agent 条目的会话信息（随工作区布局落库）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionBinding {
    /// 对应 Agent 的原生会话标识（如 `ses_...` / UUID / `sess-...`）。
    pub session_id: String,
    /// 会话标题快照：无自定义标题/Prompt 绑定时作为侧栏第二行展示文本。
    pub title: Option<String>,
    /// 是否由用户通过 `Bind session` 手动指定（仅用于防止低置信度启发式立刻覆盖；
    /// 当检测到进程明确切换会话——如 OSC 变化或新会话活跃写入——仍会自动更新）。
    pub manual: bool,
}
```

在 `Pane` 上新增字段：
```rust
/// 终端 CLI Agent（含独立 `lx`）当前绑定的会话；与 Agent 种类成对存放，跨种类切换时自动失效。
pub terminal_agent_session: Option<(AgentKind, AgentSessionBinding)>,
/// 最近一次探测到的前台 Agent 进程 PID（纯内存、不落库；供 `claude` PID 映射与进程重启检测）。
pub terminal_agent_pid: Option<u32>,
```

退出保留判定（`Pane::retained_terminal_agent`）：
```rust
pub fn retained_terminal_agent(&self) -> Option<(AgentKind, crate::detect::AgentState)> {
    if let Some(snapshot) = self.agent.as_ref() {
        return Some((snapshot.kind, snapshot.state));
    }
    if self.terminal_agent_exited {
        if let Some((kind, _)) = self.terminal_agent_title.as_ref() {
            return Some((*kind, crate::detect::AgentState::Idle));
        }
        if let Some((kind, _)) = self.terminal_agent_session.as_ref() {
            return Some((*kind, crate::detect::AgentState::Idle));
        }
    }
    None
}
```

#### DB 迁移 v41 → v42（`src/db/migration.rs`）
```rust
fn migrate_to_v42(&mut self) -> Result<()> {
    let transaction = self.write_transaction()?;
    if !column_exists(&transaction, "workspace_agent", "terminal_session_id")? {
        transaction.execute_batch(
            "ALTER TABLE workspace_agent ADD COLUMN terminal_session_id TEXT;",
        )?;
    }
    if !column_exists(&transaction, "workspace_agent", "terminal_session_title")? {
        transaction.execute_batch(
            "ALTER TABLE workspace_agent ADD COLUMN terminal_session_title TEXT;",
        )?;
    }
    ensure_no_foreign_key_violation(&transaction)?;
    transaction.pragma_update(None, "user_version", 42)?;
    transaction.commit()?;
    Ok(())
}
```
> 注：同时在 `SCHEMA_V35_WORKSPACE_LAYOUT` 或 v42 增量步骤确保新库从 v4 迁移到 v42 后拥有这两列，并补充 `v41_to_v42` 迁移单测与 `SCHEMA_VERSION == 42` 断言更新。

### 4.3 内部 `lx` 会话恢复 CLI 与实时 OSC 协议

#### 1) `lx chat --session <ID>`（`src/cli/mod.rs` + `src/main.rs` + `src/event/standalone.rs`）
- `ChatCli` 新增 `pub session: Option<String>`，`parse_chat` 支持 `-s` / `--session <ID>`（非空校验）。
- `run_standalone_lx` 收到 `session: Option<&str>` 后，传给 `event::run_standalone_with_session`（或在 `AppState::standalone_lx()` 上记录初始恢复目标），在 `standalone::run_loop` 启动初始化阶段通过 `persistence.load_chat_session` + `update::on_session_loaded_full` 直接恢复对应历史会话（若会话不存在或库不可用，优雅降级为欢迎页并在 lx 窗格内弹 Warning Toast，不阻断打开）。

#### 2) `OSC 777;lx-session;<payload>` 实时同步
- **发送端（`src/event/standalone.rs`）**：仿 `sync_right_click_zone`，仅当 `is_nested_lx_pane()` 时生效：
  - 跟踪 `last_session: Option<Option<String>>`。
  - 每帧检查 `pane.lx.chat.session_id`：
    - 当 `Some(id)` 变化时写入 `\x1b]777;lx-session;{id}\x07`（如首轮消息落库、`/resume` 切会话、`/fork` 派生会话）。
    - 当从 `Some(_)` 变为 `None`（用户执行 `/new` 开空白新对话）时写入 `\x1b]777;lx-session;none\x07`。
  - **进程退出时不发送 `none`**，确保外层窗格保留退出前最后一次绑定的 `session_id`，方便点击重开！
- **接收端（`src/terminal/mod.rs`）**：
  - `ClearWatcher` 新增 `lx_session_update: Option<Option<String>>`。
  - `osc_dispatch` 匹配 `[b"777", b"lx-session", payload]`：
    - `b"none"` → `Some(None)`
    - 非空可打印 UTF-8（禁止控制字符、长度 ≤ 128）→ `Some(Some(id))`
  - `Terminal` 新增 `lx_session_id: Option<String>` 与 `lx_session_update: Option<Option<String>>`（**不随 alt-screen 退出清空**）。
  - `update::feed_pane`（`src/app/update/pane/runtime.rs`）喂入字节后，若 `pane.terminal.take_lx_session_update()` 为 `Some(update)`，立即同步 `pane.terminal_agent_session`（标题从 `terminal.title()` 解析 `lx-* · <title>` 后半段）并标脏布局！

### 4.4 外部 4 种 Agent（`opencode` / `codex` / `claude` / `agy`）的本地会话发现与动态切会话追踪

#### 4.4.1 各 Agent 本地存储与 Resume 命令对照表（已在本机实测验证）

| Agent | 本地数据源（全部只读打开，绝不写外部库） | 工作区归属匹配口径 | Resume 命令模板 |
|---|---|---|---|
| **Lx** | 当前 `lx.db` 的 `agent_session`（`Database::list_chat_sessions(&repo_key)`） | 仓库根 `repo_key`（与 `/resume` 一致） | `<base> chat --session <id>`（`<base>` 已含 `chat` 则直接追加 `--session <id>`） |
| **OpenCode** | `~/.local/share/opencode/opencode.db`（只读 SQLite）：优先 `session_v2` 表（字段 `id, directory, title, time_updated, time_viewed, parent_id, time_archived`），无该表则回退 `session` 表 | 规范化 `directory` 等于当前窗格/工作区 cwd（或其所属 git worktree） | `<base> -s <id>` |
| **Codex** | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`（读首行 `session_meta.payload.{session_id, cwd}` + 首个用户消息摘要 + 文件 mtime）与 `~/.codex/history.jsonl` 尾部 | 规范化 `payload.cwd` 匹配当前工作区 cwd | `<base> resume <id>` |
| **Claude** | 1) 活跃 PID 精确表：`~/.claude/sessions/<pid>.json`（`sessionId`）<br>2) 历史列表：`~/.claude/projects/<encoded-cwd>/*.jsonl` 与 `~/.claude/history.jsonl`（`project`, `sessionId`, `display`, `timestamp`） | 规范化 `project` 匹配当前工作区 cwd（目录编码规则：`/`、`.` 等非字母数字替换为 `-`） | `<base> --resume <id>` |
| **Antigravity (`agy`)** | `~/.gemini/antigravity-cli/conversation_summaries.db`（只读 SQLite：`conversation_summaries` 表 `conversation_id, title, workspace_uris, last_modified_time, parent_conversation_id`）与 `~/.gemini/antigravity-cli/history.jsonl` 尾部（`conversationId`, `workspace`, `timestamp`） | 解析 `workspace_uris` JSON 数组中的 `file://<path>` 并与规范化 cwd 比对 | `<base> --conversation <id>` |

> **安全与性能约束**：
> - 所有外部 SQLite 连接一律使用 `OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX` 与极短 `busy_timeout(Duration::from_millis(200))`，绝不阻塞外部 Agent 写入，也绝不创建/修改外部文件。
> - 全部磁盘/SQLite 读取都在 `tokio::task::spawn_blocking` 中执行，绝不阻塞主事件循环；单次列表最多返回最近 **100** 条会话。
> - `session_id` 在拼入 shell 命令前做严格校验与安全转义（仅允许安全字符集或经 `platform::shell_quote_arg` 单引号转义，杜绝命令注入）。

#### 4.4.2 命令行参数剥离与拼接（`src/agent_session/mod.rs`）

防止多次 Restart / 绑定切换后命令不断堆叠参数（如 `opencode -s a -s b`）：

```rust
/// 从已保存的终端命令中剥离旧的 session resume 参数，还原干净基础命令（如 `opencode`、`claude`）。
pub fn strip_resume_args(kind: AgentKind, command: &str) -> String { ... }

/// 从运行中进程 `argv` 解析显式传入的 resume session_id（如用户手敲 `claude --resume <id>`）。
pub fn parse_session_from_argv(kind: AgentKind, argv: &[String]) -> Option<String> { ... }

/// 按 Agent 种类拼接带 session_id 的安全恢复命令。
pub fn build_resume_command(
    kind: AgentKind,
    base_command: &str,
    session_id: Option<&str>,
) -> String {
    let base = strip_resume_args(kind, base_command);
    let Some(id) = session_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return base;
    };
    let quoted = shell_quote_arg(id);
    match kind {
        AgentKind::Lx => {
            if command_has_lx_chat_subcommand(&base) {
                format!("{base} --session {quoted}")
            } else {
                format!("{base} chat --session {quoted}")
            }
        }
        AgentKind::OpenCode => format!("{base} -s {quoted}"),
        AgentKind::Codex => format!("{base} resume {quoted}"),
        AgentKind::Claude => format!("{base} --resume {quoted}"),
        AgentKind::Antigravity => format!("{base} --conversation {quoted}"),
    }
}
```

#### 4.4.3 运行中「切换会话自动跟随改绑」核心匹配算法（`src/agent_session/matcher.rs`）

用户在 `opencode` / `codex` / `claude` / `agy` 内部执行 `/session`、`/resume`、`/new` 或切换对话时，外层如何准确发现并更新对应窗格的绑定，同时保证**同一工作区开两个同类型 Agent 不串号**？

采用 **4 级置信度 + 同工作区去重 + 状态防抖** 的纯函数匹配器：

```rust
pub struct PaneProbeInput {
    pub pane_id: PaneId,
    pub kind: AgentKind,
    pub pid: Option<u32>,
    pub argv: Vec<String>,
    pub osc_title: Option<String>,
    pub is_focused: bool,
    pub is_working: bool,
    pub current_session_id: Option<String>,
    pub current_title: Option<String>,
    /// 当前绑定是否来自用户手动指定（保护其不被低置信度 Level 3 启发式覆盖）。
    pub manual: bool,
    /// 本进程上次已消费过的 argv session_id（避免用户在同进程内切走会话后，旧 argv 把绑定拉回旧 session！）
    pub consumed_argv_session: Option<(u32, String)>,
}
```

匹配优先级（逐级执行）：

1. **Level 1 — 协议 / PID 精确源（最高优先级，允许覆盖一切）**：
   - `Lx`：已由 `OSC 777;lx-session` 在 `feed_pane` 实时同步（`matcher` 仅在无 OSC 时回退）。
   - `Claude`：读取 `~/.claude/sessions/<pid>.json`，若存在非空 `sessionId`，**无条件以此为准**（Claude 切会话会更新该文件，天然支持同目录多开）。
   - **启动 `argv` 一次性锚定**：若检测到 `parse_session_from_argv(kind, &argv)` 返回 `Some(id)`，且 `(pid, id)` **尚未作为本 PID 消费过**：绑定该 `id` 并记录 `consumed_argv_session = Some((pid, id))`。**关键设计**：一旦记录消费过，后续同一 PID 内用户在 Agent 里切到别的会话时，不会再被一成不变的进程启动 `argv` 拉回旧会话！

2. **Level 2 — 终端 OSC 标题精确匹配（`opencode` 切换会话的主力精确路径）**：
   - 归一化窗格 `osc_title`（去除已知前缀，例如 `OC | `、`OpenCode - `、`opencode · `、`Claude Code - `、`Codex - `、`agy - `）。
   - 在当前工作区该 Agent 的候选会话列表中查找 `normalize(session.title) == normalized_osc_title`（或前缀截断匹配，因为部分终端会截断超长 OSC 标题）：
     - 若唯一命中，或有多个同标题时取**未被同工作区其他活窗格占用的最近 `viewed_at/updated_at` 那条**：
     - 如果命中的 `session_id != current_binding.session_id` → **立刻切绑到新会话**（同步更新 `title`）！
     - 如果命中的正是当前 `session_id` → 仅刷新 `title` 快照。

3. **Level 3 — 活跃时间增量追踪（兜底不发标题或新建无标题会话的 Agent，如 `codex` / `agy` / 无 PID 文件的 `claude` / 新建无标题 `opencode`）**：
   - `event/agent_session.rs` 维护按 `(workspace_cwd, kind)` 的上次观测表 `last_seen_ts: HashMap<String, i64>`。
   - 扫描本次最新会话列表，找出 **`activity_ts` 严格递增（新创建、新发消息、或 `opencode` 的 `time_viewed` 刚刷新）** 且**未被其他正在运行的同类型窗格按 Level 1/2 占用**的会话：
     - 若工作区该类型只有 1 个运行窗格 → 直接切绑到这条最新活跃会话！
     - 若工作区有多个同类型运行窗格 → 优先归属给「当前 `is_working == true` 的唯一窗格」，否则归属给「当前 `is_focused == true` 且近期有键盘输入的窗格」；若仍有歧义（多个窗格同时都在 working 且无标题区分），保持原绑定不动、绝不乱抢号（此时用户可通过右键 `Bind session` 兜底）。

4. **Level 4 — 首次冷启动绑定**：
   - 若窗格刚启动且尚无绑定、Level 1–3 都未命中，不盲目把旧历史第一条硬绑上去（避免新开一个空 `opencode` 还没发消息就误绑成昨天的旧会话！）；等用户发第一条消息、或切到某条历史会话（触发 `time_viewed` / OSC title / 新建会话）时，Level 2/3 自动捕获并绑定。

> **为什么 Level 4 不盲绑旧会话？**
> 想象你在 `New agent` 新开了一个空白 `opencode`，还没打字就关掉或还没开始聊；如果启动瞬间就盲目绑成昨天最后一条会话，下次点击反而会打开昨天的旧对话，造成串号。只有当它通过 `argv` 恢复、OSC 标题命中、PID 文件命中、或真正产生新会话/切会话活跃事件时才绑定，准确率最高。

### 4.5 左侧栏交互与视觉细节

#### 1) 左键点击（`src/event/mouse/hit.rs` → `src/app/update/bind_session.rs::activate_agent_item`）
```rust
/// 左键点击左侧栏 Agents 条目：
/// - 运行中：切换 Tab 并聚焦窗格；
/// - 已退出且绑定了 session_id：切换 Tab、聚焦窗格并自动以 resume 命令重新拉起对应对话；
/// - 已退出但未绑定 session_id：仅切换 Tab 并聚焦窗格。
pub fn activate_agent_item(state: &mut AppState, pane_id: PaneId) -> bool
```

实现细节（已退出重开路径）：
- 若窗格 PTY 自身已退出（`pane.exited == true`）或前台存在非 shell 交互程序（`!pane.terminal_in_shell`），走 `restart_terminal_agent`（重建 PTY + 延迟写入 resume 命令 + 5s `restoring_agent` 宽限期），避免把命令误注入 `vim`/`ssh` 等交互进程。
- 若窗格 PTY 处于空闲存活 shell（`!pane.exited && pane.terminal_in_shell && pane.agent.is_none() && pane.terminal_agent_exited`）：
  - 直接设置 `pane.terminal_agent_exited = false`、`pane.agent = Some(PaneAgentSnapshot { kind, state: AgentState::Idle, title: None })`、`pane.pending_launch = Some(PendingAgentLaunch { command: resume_cmd, at: Instant::now() })`、`pane.restoring_agent = Some((kind, now + RESTART_AGENT_RESTORE_GRACE))`，无需杀掉已有 shell 就能在原窗格拉起对应对话（同时跳过启动宽限期内的 `maybe_schedule_sync` 与清理陈旧 OSC 标题缓存，防止旧标题反咬）。

#### 2) 左侧栏渲染（`src/ui/left_panel/agents.rs`）
- **第一行**：
  - 原代码：
    ```rust
    let label = if item.exited { text::AGENT_EXITED_LABEL } else { item.label };
    ```
  - 调整为：
    ```rust
    let label = item.label; // 运行态粗体正常色，已退出态 muted 压暗显示原 Agent 名（如 `○ opencode`）
    ```
  - 状态圆点仍复用 `text::agent_status_dot(item.state)`（退出态为 `AgentState::Idle` → 压暗空心 `○`），右端 `[Tn Pm]` 不变。
- **第二行标题优先级**：
  1. `pane.agent_display_title(entry.kind)`（自定义标题或 Prompt Recent 绑定，样式保持 `style::template_page_title(item.status)`，保留 `&&&` 亮白/黄/绿状态色）。
  2. `pane.bound_session(entry.kind).and_then(|s| s.title.as_deref()).filter(|t| !t.trim().is_empty())`（绑定会话标题，样式为 `style::muted()`）。
  3. 回退 `text::AGENT_NO_TITLE`（`"(no title)"`，`style::muted()`）。

#### 3) 右键菜单与 `Bind session` 弹窗
- 右键菜单顺序（`src/app/update/menu.rs::open_agent_menu`）：
  1. `New agent`
  2. `Restart`（行内二次确认，重启时自动带已绑定的 `session_id`）
  3. `Bind session`（打开居中模态 `Overlay::BindSession(BindSessionDialog)`）
  4. `Unbind session`（仅已绑定 `session_id` 时显示，行内二次确认 `Confirm unbind session`）
  5. `Edit title`
  6. `Open prompt`（仅绑定有效 Prompt 页时显示）
  7. `Unbind recent` / `Remove title`（仅有标题覆盖时显示，行内二次确认）
  8. `Close`（恒为末项，行内二次确认）

- `BindSessionDialog`（`src/app/overlay/bind_session.rs` + `src/ui/overlay/bind_session.rs`）：
  - 居中模态，宽度 `56`，最大可见会话条数 `7`（每条 2 行，与 `AgentTitleDialog` / `NewAgentDialog` 视觉完全一致）：
    - 顶边框内首行标题：`Bind session · <agent_label>`
    - 1 行呼吸空白（沿用 `ModalShell` 规范）
    - 单行暗底搜索框（`> search sessions`，按标题与 session ID 大小写不敏感子串过滤，支持选区/复制/清空）
    - `─` 分隔线
    - 会话列表区（右缘溢出显示 `▐` 滚动条，支持滚轮、滚动条拖拽、`↑/↓` 循环/钳制、单击选中、双击确认）：
      - 第 1 行：`❯ ` 或 `  ` + 会话标题（截断）+ 右对齐相对时间（如 `2m ago` / `3h ago` / `11-24`）
      - 第 2 行：`  ` + muted 短 session ID（超宽中间省略）+ 当前已绑定项显示强调色 `(bound)` 标记
      - 加载态：`Loading sessions…`；空态：`No sessions found`；无匹配：`No matching sessions`
    - 呼吸空行 + 底部实心胶囊按钮：` ↵ bind `（无可选条目时置灰禁用）/ ` esc cancel `
  - **异步加载防串台**：`BindSessionDialog` 持有 `request_id: u64`（自增序号），后台回投 `AppEvent::AgentSessionsListed` 时核对 `request_id`、`pane` 与 `kind`，丢弃过期结果。
  - **确认绑定后的行为**（按 Q7 确认）：
    - 写入 `pane.terminal_agent_session = Some((kind, AgentSessionBinding { session_id, title, manual: true }))` 并标脏布局。
    - 关闭弹窗。
    - 若原窗格已退出 → `activate_agent_item` 聚焦并立即拉起该 session。
    - 若原窗格运行中且 `session_id != previous_session_id` → `restart_terminal_agent` 原地重启并带新 `session_id` 打开。
    - 若原窗格运行中且 `session_id == previous_session_id` → 仅 `focus_agent_pane`，不重启。

---

## 5. 架构边界与不变量核查

1. **依赖方向守恒**：
   - `app/` 保持纯数据无 IO：会话列表查询通过 `Effect::ListAgentSessions` 出箱，结果经 `AppEvent::AgentSessionsListed` 回投；动态追踪结果经 `AppEvent::AgentSessionSynced` 回投。
   - `ui/` 纯只读渲染：不读库、不扫文件、不改状态。
   - `src/platform/process.rs` 封装所有 OS 专属进程查询（macOS `libproc` / `sysctl`、Linux `/proc`、Windows 降级 `None`），核心模块零 `cfg(target_os)`。
   - `src/agent_session/` 不依赖 `app` / `ui` / `event`（仅依赖 `detect::AgentKind`、`db` 只读接口与标准库/rusqlite/serde_json）。
2. **文件行数红线**：
   - 拆分 `src/platform/process.rs` 使 `src/platform/mod.rs` 从 1009 行降回 ~750 行。
   - 拆分 `src/app/overlay/`（或 `src/app/overlay/bind_session.rs`）与 `src/event/overlay/` 确保主文件均低于 950 行。
   - 抽离 `src/app/update/bind_session.rs`、`src/ui/overlay/bind_session.rs`、`src/event/agent_session.rs`，控制所有新增文件在 250–500 行左右。
3. **无 `unwrap()` / `expect()` 与全英文 UI 文案**：
   - 所有生产路径使用 `Result` / `Option` 与 `?` / 安全回退。
   - 新增菜单项、弹窗标题、占位符、状态行、按钮、Toast 全部集中定义在 `src/ui/text/workspace.rs`，严格全英文。
4. **Toast 归属规范**：
   - 若 `lx chat --session <missing>` 在独立 `lx` 窗口加载失败，写入 `pane.lx.toast`（绝不走全局 toast）。
   - `Bind session` 弹窗确认关闭全部模态（`state.overlay == None`）后若触发 toast，经 `app::update::show_toast_at` 落回源容器；弹窗未关闭期间如有报错 toast，走全局 `anchor: None`。

---

## 6. 测试与验证计划

1. **Bug 1（内部 `lx` 跨工作区隔离）**：
   - `src/git/tests.rs`：`dev_database_worktree_with` 验证 linked worktree 编译来源优先于主 checkout `cwd`，主 checkout 编译来源在 linked worktree `cwd` 下仍正常隔离。
   - `src/db/tests.rs`：`default_db_path` 优先级测试（`test_db_override` > `LX_TUI_DB_PATH` > 嵌套窗格 `LX_TUI_HOST_DB` > `database_path`）；非嵌套时忽略 `LX_TUI_HOST_DB`。
   - `src/pty/tests.rs`：`resolve_host_lx_exe` 优先同目录 `lx`、回退 `current_exe`。
   - `scripts/lx` 行为集成验证：设置 `LX_TUI_PANE=1` + `LX_TUI_HOST_EXE=<mock>` 时直接 `exec` 不调用 `cargo build`；设置 `LX_TUI_REBUILD=1` 时放行构建。
2. **`AgentKind` 精简**：
   - `src/detect/tests.rs`：`ALL_AGENT_KINDS.len() == 5`，仅包含 `Lx / OpenCode / Codex / Claude / Antigravity`，`identify_agent("gemini" | "cursor" | "pi" | "kimi") == None`。
   - `src/db/service/layout/tests.rs`：旧库包含 `"gemini"` / `"kimi"` 行时静默跳过、不阻断其他条目恢复。
   - 同步更新使用已删变体作夹具的既有测试文件。
3. **会话绑定、动态切会话、点击重开与 `Bind session` 弹窗**：
   - `src/cli/tests/`：`lx chat -s <id>` / `--session <id>` 参数解析与非法空值校验。
   - `src/terminal/tests.rs`：`OSC 777;lx-session;<id>`、`none`、控制字符拦截、退出 alt-screen 不清空 session。
   - `src/agent_session/tests.rs`：
     - 5 种 Agent 的 `strip_resume_args` / `build_resume_command` / `parse_session_from_argv`（含防重复叠加、特殊字符安全转义）。
     - 4 种外部 Agent 临时目录/临时 SQLite 的 `discovery` 解析单测（`opencode.db` `session_v2` & `session` 回退、`codex` rollout jsonl、`claude` PID 文件 & projects jsonl、`agy` `conversation_summaries.db` `workspace_uris`）。
     - `matcher` 切会话测试：同 PID 切会话不被旧 argv 拉回、同工作区双开 `opencode` 通过 OSC 标题各自独立切绑不串号、冷启动不盲绑旧会话。
   - `src/db/migration/tests.rs` & `src/db/workspace_layout/tests.rs` & `src/db/service/layout/tests.rs`：v41 → v42 迁移、round-trip 读写、重启自动拼 resume 命令、无标题但绑 session 的退出保留。
   - `src/app/update/` & `src/ui/left_panel/tests/` & `src/ui/overlay/` & `src/event/tests/`：
     - 退出态第一行渲染原 Agent 名、第二行渲染优先级（自定义/Prompt > session 标题 > `(no title)`）。
     - 点击已退出绑 session 条目自动下发 resume 命令；运行中点击仅聚焦；Restart 自动带 session。
     - `Bind session` 弹窗搜索/键盘/鼠标/双击/确认切换（已退出拉起、运行中换会话重启、同会话仅聚焦）与 `Unbind session` 行内二次确认。
4. **最终门禁**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test --lib` 与 `env -u LX_TUI_PANE cargo test --test '*'`
   - 核查所有修改/新增生产文件 ≤ 1000 行、测试文件 ≤ 1500 行、无 `unwrap()`/`expect()`、无中文 UI 文案。

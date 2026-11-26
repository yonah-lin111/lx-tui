# lx Hybrid Agent（外部 Agent 编排与生命周期闭环）— 详细设计 (`design.md`)

- **特性目录**：`docs/feature/lx-hybrid-agent/`
- **关联任务**：[`task.md`](task.md)
- **目标范围**：
  - `src/platform/`（跨平台进程组隔离与强杀门控）
  - `src/chat/hybrid/`（新建：领域契约、`hybrid_agent` Schema/解析、ACP JSON-RPC 2.0 客户端、适配器注册表与首期 `opencode` 适配）
  - `src/chat/agent/mod.rs`、`src/chat/tools/`、`src/chat/events.rs`、`src/chat/agent_loop/`、`src/chat/prepare.rs`、`src/chat/prepare/web.rs`
  - `src/db/mod.rs`、`src/db/migration.rs`、`src/db/migration/schema/v39_hybrid_external.rs`、`src/db/chat/hybrid.rs`、`src/db/service/`
  - `src/app/markdown/`、`src/app/prompt/mention.rs`、`src/app/effects.rs`、`src/app/state/lx/`、`src/app/update/`
  - `src/event/chat/hybrid/`（新建：外部 Agent 编排、等待、权限桥接、引用注入与全路径回收）、`src/event/chat/`、`src/event/mod.rs`、`src/event/standalone.rs`、`src/event/input.rs`、`src/event/mouse/`
  - `src/ui/text/hybrid.rs`（新建）、`src/ui/mention.rs`、`src/ui/markdown.rs`、`src/ui/main_content/lx/`（`mention.rs`、`history/tool/hybrid.rs`、`task/external.rs`、`chat_bar.rs`、`slash.rs` 等）
- **当前状态**：**已实现并合并至 `dev`**（Phase 1–8 与 P0–P3 评审修复全部完成；合并提交 `332bbb24`，`cargo fmt`/`clippy`/全量 `cargo test` 通过，临时工作区与特性分支已清理）。详见 [`review.md`](review.md) 与 [`verification.md`](verification.md)。

---

## 0. 业界类似项目调研与技术路线论证

在制定本方案前，系统调研了当前（2025–2026）业界将外部 Coding Agent 作为子代理/后端编排的代表性项目与协议：

| 代表项目 / 生态 | 通信架构 | 生命周期完整度 | 跨 Agent 扩展性 | 核心优缺点与对 `lx-tui` 的启示 |
| :--- | :--- | :--- | :--- | :--- |
| **Zed / JetBrains ACP 生态**<br>(`agent-client-protocol` v1.0) | **ACP**（JSON-RPC 2.0 NDJSON over `stdio`） | **完整**：`initialize` → `session/new` / `session/load` → `session/prompt` → 流式 `session/update` → `session/request_permission` → `session/cancel` → `session/close` | **极高**：OpenCode 原生 `opencode acp`；Claude Code (`claude-agent-acp`)、Codex (`codex-acp`)、Gemini (`gemini --acp`)、Cursor (`cursor-agent acp`)、Pi (`pi-acp`)、OpenClaw (`openclaw acp`) 全部有官方/社区 ACP 入口 | **最佳匹配**：零端口占用、进程生命周期绑定 `stdin` EOF、原生双向通信支持权限回调与中途打断。 |
| **OpenClaw `acp-agents` / `acpx` & Rust `acp-cli`** | ACP 运行时 + 适配器别名表 | **完整**：支持 spawn / prompt / cancel / resume / 权限模式与超时重试 | **极高**：同一套客户端驱动 10+ 种外部 Coding Agent | 验证了“**独立 ACP 运行时 + 薄适配器注册表 + 与原生 subagent 分离**”在工程上的高可维护性。 |
| **`opencode run --format json` / `claude -p` / `codex exec`** | 一次性 CLI 子进程单向读取 stdout | **残缺**：每轮冷启动，无双向权限交互，中途打断依赖信号，无统一协议 | **低**：每个 CLI 的 JSONL 事件结构互不兼容，需为每个 Agent 重写解析器 | 不适合多轮热驻留与实时审批；仅可作为未来无 ACP 协议工具的降级备选，不作为主干。 |
| **`opencode serve` + HTTP/SSE** | 本地 HTTP Server + OpenAPI + SSE | 较完整，但存在后台进程残留、端口冲突、鉴权密码管理及 retry 卡死风险 | **仅限 OpenCode**：无法复用到 Claude / Codex / Gemini | 运维复杂度高，违背单二进制 TUI 的简洁可控原则。 |
| **MCP Bridge 类** (`claude-codex` / `openai-codex-mcp` / `BigBrain`) | 把单个 CLI 包装成外部 MCP Server | 依赖外置 Node/Python 进程，工具卡片无流式进度、权限与取消体验差 | 中等，但增加了额外的 MCP 进程跳转层 | `lx-tui` 本身是 Rust 宿主，直接内置 ACP 客户端封装为 Hybrid 专有工具比外挂 MCP 桥更轻量、可控、零额外安装依赖。 |

### 本机实测 `opencode v2.2.7` ACP 线协议核验

已在开发机实测 `/Users/yonah/.nvm/versions/node/v24.22.3/bin/opencode`（`v2.2.7`）执行 `opencode acp` 完整握手流程（`initialize` → `session/new` → `session/close` → 关闭 `stdin`）：

1. **`initialize` 实测响应**：
   ```json
   {
     "jsonrpc": "2.0",
     "id": 1,
     "result": {
       "protocolVersion": 1,
       "agentCapabilities": {
         "loadSession": true,
         "mcpCapabilities": { "http": true, "sse": false },
         "promptCapabilities": { "embeddedContext": true, "image": true },
         "sessionCapabilities": {
           "additionalDirectories": {},
           "close": {},
           "delete": {},
           "fork": {},
           "list": {},
           "resume": {}
         },
         "_meta": { "opencode/child-session-updates": true }
       },
       "authMethods": [
         {
           "description": "Run `opencode auth login` in the terminal",
           "name": "Login with opencode",
           "id": "opencode-login"
         }
       ],
       "_meta": { "steering": { "supported": true } },
       "agentInfo": { "name": "OpenCode", "version": "2.2.7" }
     }
   }
   ```
2. **`session/new` 实测响应**：返回 `sessionId`（如 `ses_...`）与 `configOptions`（含 `id: "model"` 的可选模型列表），随后异步推送 `session/update`（如 `available_commands_update`）。
3. **`session/close` + 关闭 `stdin`**：立即返回 `{"jsonrpc":"2.0","id":3,"result":{}}`，子进程以 `EXIT_CODE: 0` 干净退出，无端口监听、无僵尸进程。
4. **已知避坑点（来自社区 Issue #31964 与自动化实践）**：
   - OpenCode 在同一 ACP 进程中跨 `cwd` 执行 `session/load` 时存在权限误判风险 → **采用“一实例一 ACP 子进程”隔离**，启动时即固定子进程 `cwd`，彻底规避；
   - OpenCode 遇 429/网络错误进入无限 `retry` 状态时不会自行放弃 → 在客户端增加**空闲/超时检测与强制 `interrupt`/`close` 回收**，必要时直接强杀对应独立进程组而不影响其他实例。

---

## 1. Grill Me 已确认决策汇总（D1–D7）

| 编号 | 决策维度 | 用户已确认结论 |
| :--- | :--- | :--- |
| **D1** | **Hybrid 入口定位与 Native 边界** | **`Hybrid` = `Native` 的超集**。主大脑仍为 `lx` 自身（复用 Native 的模型选择、`Ctrl+T` Thinking 切换、`/compact`、`/rewind`、`/btw`、`/subagents`、`/model`、`/permission`、沙箱、Skills、MCP、本地 `!` Shell 与原生 18 工具），额外启用 Hybrid 外部 Agent 工具与 `@` 新 Tab。`Native` 模式保持纯净，零污染。 |
| **D2** | **外部 Agent 底层协议** | **统一走 ACP（JSON-RPC 2.0 NDJSON over `stdio`）**，零新增重型外部 crate（复用现有 `tokio::process` + `serde_json`）。首期内置 `opencode` 适配器（`opencode acp`），架构采用适配器注册表以便后续快速扩展 Claude Code / Codex / Gemini / Cursor / Pi 等。 |
| **D3** | **Hybrid 专有工具封装形态** | 封装为**单个 Hybrid 专有全生命周期工具 `hybrid_agent`**（仅在 `ToolSurface::HybridMain` 暴露，`Native` 保持 18 工具不变）。通过 `action` 参数覆盖完整 8 动作闭环：`spawn` / `send` / `wait` / `interrupt` / `resume` / `close` / `list` / `set_model`。 |
| **D4** | **权限审批与沙箱桥接** | ACP `session/request_permission` **跟随当前 `lx` 窗格沙箱模式桥接**：`DangerFullAccess` 或 `sandbox_allow_all` 自动批准；`ReadOnly` 自动放行只读、自动拒绝写/执行；`WorkspaceWrite` 复用 `pane.lx.approvals` 底部 FIFO 审批条（标注外部 Agent 来源 `provider · title`，原样呈现 ACP 原生选项并在拒绝项前附加 `Allow all for session`，`escalation = never` 时自动拒绝）。 |
| **D5** | **`@` 命令新 Tab 与引用语义** | 仅在 `LxEntry::Hybrid` 新增第 6 个 Tab **`External`**（位于 `Subagents` 之后：`Files \| refDir \| Skills \| MCP \| Subagents \| External`）。存活外部实例置顶，已注册外部 Agent 排下方（首期 `opencode` 带 PATH 就绪状态）；支持在 `@ External` 展开二级模型面板切换活跃实例模型或插入 `provider:model` 预设引用；发送后由主 `lx` 自动注入英文 `<external_agent_reference>` 提示并经 `hybrid_agent` 编排。 |
| **D6** | **UI 可观测性与手动停止** | 主聊天区渲染与 `subagent` 对齐的 `hybrid_agent` 专有可折叠工具卡片（静态状态方块 + 折叠汇报压暗 markdown）；接入底部状态栏运行计数与 `Esc` 停止面板（新增 External 停止项）；`TaskPage` 在 `Hybrid` 模式下新增第 4 个 **`External`** 只读 Tab，复刻主历史渲染与单行摘要折叠，支持就地弹出审批/提问面板，按 `^d` 一键停止。 |
| **D7** | **进程隔离、回收与 DB 持久化** | **一实例一 ACP 子进程隔离**（独立 `cwd` 与进程组，单会话并发上限 `4`）；`close` / 关窗格 / `/new` / 切换入口 / 删除会话 / 应用退出 / Drop 时按序执行 `session/cancel` → `session/close` → 关 `stdin` → 1.5s 优雅等待 → 强杀进程组（零孤儿进程）。SQLite 升级至 **`SCHEMA_VERSION = 40`**（v39 新增独立表 `agent_external_run` 持久化元数据、`acp_session_id` 与汇报摘要，支持跨重启 `/resume` 后通过 `hybrid_agent(action="resume")` 走 ACP `session/load` 接续上下文；v40 新增 `agent_session.entry_mode` 区分 Native/Hybrid 并自动回填与切模式）。 |

---

## 2. 代码库现状核验与文件行数红线治理

经 `codegraph` 与 `codebase-memory-mcp` 核验，以下核心文件已接近或达到生产代码 1000 行红线，本次设计严格采用**独立新子模块**策略，严禁向临界文件堆积逻辑：

| 现有文件 | 当前行数 | 红线策略 |
| :--- | :---: | :--- |
| `src/app/update/chat/mod.rs` | 996 | 仅改 1 处入口判断为 `!entry.uses_local_chat()`；所有 Hybrid 更新逻辑放新建 `src/app/update/chat/hybrid.rs` |
| `src/ui/text.rs` | 997 | 仅加 2 行 `pub mod hybrid; pub use hybrid::*;`；所有新英文文案放新建 `src/ui/text/hybrid.rs` |
| `src/ui/main_content/lx/task.rs` | 997 | 仅增 `TaskTab::External` 路由分派，并将绘制细节放新建 `src/ui/main_content/lx/task/external.rs`（必要时抽离 30 行辅助函数以保 `task.rs < 990`） |
| `src/ui/main_content/lx/history/tool/subagent.rs` | 1005 | **完全不修改**；新建独立 `src/ui/main_content/lx/history/tool/hybrid.rs` 渲染 `hybrid_agent` 卡片 |
| `src/app/state/lx/mention.rs` | 928 | 抽离外部 Agent 候选过滤逻辑到 `src/app/state/lx/mention/external.rs`（保持 `mention.rs < 970`） |
| `src/app/prompt/mention.rs` | 947 | 仅扩展 `MentionTab::External` 与 `HYBRID_ALL` 常量（+25 行，保持 `< 980`） |
| `src/chat/agent/mod.rs` | 902 | 仅新增 `ToolSurface::HybridMain` 与 `HYBRID_MAIN_TOOLS`（+25 行）；Hybrid 领域全部独立在 `src/chat/hybrid/` |
| `src/chat/agent_loop/mod.rs` | 920 | 仅新增 `AgentHostRequest::HybridAgent` 分派分支（+25 行） |
| `src/event/chat/mod.rs` | 868 | 仅挂载 `pub(crate) hybrid: hybrid::HybridRuntimeStore` 字段与路由调用；全部逻辑放新建 `src/event/chat/hybrid/` |
| `src/db/mod.rs` / `src/db/migration.rs` | 970 / 829 | `SCHEMA_VERSION` 38→39→40；v39 DDL 独立放 `src/db/migration/schema/v39_hybrid_external.rs`，DAO 独立放 `src/db/chat/hybrid.rs`，v40 以无损 `ALTER TABLE` 增 `agent_session.entry_mode` |

---

## 3. 模块架构与数据流全景

```text
用户输入 (@ External Tab → @[refer-external](opencode) ...)
  │
  ▼  [app/update/chat/mod.rs]  LxEntry::Hybrid.uses_local_chat() == true
Effect::BeginChatTurn { pane, ... }
  │
  ▼  [event/chat/stream_start.rs]
  ├─ 判断 pane.lx.entry == LxEntry::Hybrid
  │    → RequestPurpose::HybridChat → ToolSurface::HybridMain (18 native + hybrid_agent)
  │    → enrich_hybrid_tool_decl() 注入本机已安装外部 Agent（首期 opencode）
  │    → snapshot::external_reference_blocks() 提取 @[refer-external](...) 注入当轮英文指引
  │    → snapshot::known_external_lines() 注入当前会话存活/历史外部实例摘要到 <turn_context>
  │
  ▼  [chat/agent_loop/mod.rs]  主 lx 模型决定调用 hybrid_agent(action=...)
  ├─ BeginTool → DB 落库 tool_call(running) + 主聊天区渲染 hybrid_agent 工具卡
  ├─ parse_hybrid_op(&arguments) 严格校验参数
  ├─ host.hybrid_agent(call_id, op) → AppEvent::AgentHost(AgentHostEvent::HybridAgent { ... })
  │
  ▼  [event/chat/hybrid/]  HybridRuntimeManager（事件循环独占状态 + 异步子任务）
  ├─ spawn / resume → 拉起独立子进程 `opencode acp`（独立进程组 + cwd）
  │     → ACP `initialize` → `session/new` (或 `session/load`) → 写 SQLite `agent_external_run`
  │     → 后台发 `session/prompt`（非阻塞返回 spawned/resumed 结果，类似 spawn_agent）
  ├─ send           → 向空闲/存活实例发 `session/prompt`（若运行中返回 busy 或排队）
  ├─ wait           → 等待 targets 完成/超时（支持 all/any + auto_continue + parent_cancel）
  ├─ interrupt      → 发 ACP `session/cancel` 通知，保留半程输出进入 `idle`
  ├─ close          → `session/cancel` → `session/close` → 关 stdin → 1.5s 等退出 → 强杀进程组
  ├─ list           → 汇总内存运行态 + DB 历史态
  │
  ├──(异步实时回推)──► AppEvent::HybridAcp(HybridAcpEvent)
  │     ├─ ThoughtChunk / TextChunk / ToolCallStart / ToolCallUpdate
  │     │    → 更新 ExternalAgentRunView.transcript & live_activity
  │     │    → 标记 cards_dirty 刷新主聊天区 hybrid_agent 卡片摘要 + TaskPage External 详情流
  │     ├─ PermissionAsked { req_id, tool_title, kind, options, reply }
  │     │    → [event/chat/hybrid/permission.rs] 按当前窗格 SandboxMode 自动裁决
  │     │       或入队 pane.lx.approvals（底部审批条）→ 用户决策后回传 JSON-RPC Response
  │     └─ TurnFinished / ProcessExited
  │          → 结算最终报告、更新 SQLite `agent_external_run`、唤醒 `wait` 挂起器
  │
  └──(全路径防孤儿清理)──► /new | close_pane | 切入口 | 删会话 | Esc停止 | 应用退出 | Drop
```

---

## 4. 分层详细设计与关键代码

### 4.1 跨平台进程组隔离原语 (`src/platform/`)

为保证 `opencode acp` 及其衍生子进程（如 OpenCode 启动的 bash/MCP 子进程）在被 `close` 或退出时能够被整组清理、绝不残留孤儿进程，所有 OS 专属系统调用严格收口在 `src/platform/process_group.rs`（通过 `#[cfg(unix)]` / `#[cfg(not(unix))]` 门控）：

```rust
// src/platform/process_group.rs

use tokio::process::{Child, Command};

/// 为异步子进程配置独立进程组（Unix `setpgid(0, 0)`；非 Unix 为空操作）。
pub fn configure_isolated_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        // SAFETY: `setpgid(0, 0)` 是 POSIX 规定的 async-signal-safe 系统调用，
        // 仅作用于刚 fork 出的子进程自身，不触碰任何 Rust 堆状态或锁。
        unsafe {
            cmd.pre_exec(|| {
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// 向子进程所在进程组发送 SIGTERM（Unix）或终止子进程（非 Unix）。
pub fn terminate_process_group(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(pgid) = i32::try_from(pid)
            && pgid > 0
        {
            // SAFETY: 仅向已隔离的独立子进程组发送 SIGTERM，绝不传 0 或 -1。
            unsafe {
                let _ = libc::kill(-pgid, libc::SIGTERM);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

/// 强制击杀子进程所在进程组（Unix `SIGKILL`）；同时兜底 `Child::start_kill`。
pub fn force_kill_process_group(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id()
            && let Ok(pgid) = i32::try_from(pid)
            && pgid > 0
        {
            // SAFETY: 向独立进程组发送 SIGKILL 回收全部后代子进程。
            unsafe {
                let _ = libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.start_kill();
}
```

---

### 4.2 Hybrid 领域层与专有工具 `hybrid_agent` (`src/chat/hybrid/`)

纯数据与协议层，不依赖 `app/`、`ui/`、`event/`、`db/`。

#### 4.2.1 核心常量与状态模型 (`src/chat/hybrid/mod.rs`)

```rust
pub mod acp;
pub mod adapters;
pub mod parse;
pub mod schema;

/// Hybrid 专有外部 Agent 编排工具名（稳定契约）。
pub const HYBRID_TOOL_NAME: &str = "hybrid_agent";

/// 单会话同时运行中的外部 Agent 实例上限（一实例一 ACP 进程隔离）。
pub const MAX_CONCURRENT_EXTERNAL_AGENTS: usize = 4;

/// `wait` 默认与最大超时（对齐原生 `wait_agent`）。
pub const DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS: u64 = 30_000;
pub const MAX_EXTERNAL_WAIT_TIMEOUT_MS: u64 = 300_000;
pub const MAX_EXTERNAL_WAIT_TARGETS: usize = 16;

/// `title` 与 `task` 长度上限。
pub const MAX_EXTERNAL_TITLE_CHARS: usize = 120;
pub const MAX_EXTERNAL_TASK_CHARS: usize = 64_000;

/// 最终汇报正文回传给主模型的字符上限（防撑爆主上下文）。
pub const MAX_EXTERNAL_REPORT_CHARS: usize = 24_000;

/// 稳定错误码（英文，供模型与测试断言）。
pub const ERR_UNAVAILABLE: &str = "external_agent_unavailable";
pub const ERR_UNKNOWN_PROVIDER: &str = "unknown_external_agent";
pub const ERR_NOT_INSTALLED: &str = "external_agent_not_installed";
pub const ERR_LIMIT_REACHED: &str = "external_agent_limit_reached";
pub const ERR_NOT_FOUND: &str = "external_agent_not_found";
pub const ERR_NOT_ACTIVE: &str = "external_agent_not_active";
pub const ERR_BUSY: &str = "external_agent_busy";
pub const ERR_ACP_PROTOCOL: &str = "external_agent_protocol_error";
pub const ERR_UNKNOWN_MODEL: &str = "unknown_external_agent_model";

/// 外部 Agent 生命周期状态（与原生 `AgentStatus` 语义对齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalAgentStatus {
    Running,
    Idle,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}

impl ExternalAgentStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Idle => "idle",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "running" => Some(Self::Running),
            "idle" => Some(Self::Idle),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Idle)
    }

    pub const fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// `hybrid_agent` 动作请求（解析与参数校验后进入宿主事件循环）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HybridOp {
    Spawn {
        provider: String,
        title: String,
        task: String,
        model: Option<String>,
        cwd: Option<String>,
    },
    Send {
        target: String,
        message: String,
    },
    Wait {
        targets: Vec<String>,
        mode: crate::chat::agent::WaitMode,
        timeout_ms: u64,
    },
    Interrupt {
        target: String,
    },
    Resume {
        target: String,
    },
    Close {
        target: String,
    },
    List,
    SetModel {
        target: String,
        model: String,
    },
}

/// 外部 Agent 执行步骤快照（用于 `TaskPage::External` 详情流与 DB 持久化）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExternalTranscriptItem {
    User { text: String },
    Thought { text: String },
    Text { text: String },
    ToolCall {
        tool_call_id: String,
        title: String,
        kind: Option<String>,
        status: String,
        output: Option<String>,
    },
    Notice { text: String },
}
```

#### 4.2.2 外部 Agent 适配器注册表 (`src/chat/hybrid/adapters.rs`)

首期注册 `opencode`，后续新增 Claude Code / Codex / Gemini 仅需在 `ADAPTERS` 数组追加一项描述即可：

```rust
// src/chat/hybrid/adapters.rs

use std::path::PathBuf;
use crate::detect::AgentKind;

/// 外部 ACP Agent 静态规格。
#[derive(Debug, Clone, Copy)]
pub struct ExternalAgentSpec {
    /// 稳定 ID（工具参数、DB `provider`、引用语法 `@[refer-external](<id>)` 共用）。
    pub id: &'static str,
    /// 面向用户的英文展示名。
    pub display_name: &'static str,
    /// 一句话英文能力说明（用于 `@` 面板副行与工具描述）。
    pub description: &'static str,
    /// 对应 `detect::AgentKind`，复用 PATH 可执行文件候选表。
    pub detect_kind: AgentKind,
    /// 启动 ACP 服务器的固定参数。
    pub acp_args: &'static [&'static str],
    /// 是否原生支持 ACP `session/load` 恢复历史会话。
    pub supports_load_session: bool,
}

/// 已注册的外部 ACP Agent 列表（按展示顺序；首期仅启用 OpenCode）。
pub const EXTERNAL_AGENT_SPECS: &[ExternalAgentSpec] = &[
    ExternalAgentSpec {
        id: "opencode",
        display_name: "OpenCode",
        description: "OpenCode coding agent via ACP (full file/shell/multi-turn lifecycle)",
        detect_kind: AgentKind::OpenCode,
        acp_args: &["acp"],
        supports_load_session: true,
    },
    // 后续扩展位：claude / codex / gemini / cursor / pi
];

/// 本机探测后的外部 Agent 目录条目（纯数据，供 `LxMention` 与工具描述共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub installed: bool,
    pub command: Option<String>,
    pub binary_path: Option<PathBuf>,
}

/// 按 ID（大小写不敏感）查找静态规格。
pub fn find_spec(id: &str) -> Option<&'static ExternalAgentSpec> {
    let key = id.trim();
    EXTERNAL_AGENT_SPECS
        .iter()
        .find(|spec| spec.id.eq_ignore_ascii_case(key))
}

/// 探测当前环境中已注册外部 Agent 的可用性。
pub fn discover_catalog() -> Vec<ExternalAgentCatalogEntry> {
    discover_catalog_with(crate::platform::find_executable)
}

/// 纯函数探测骨架（便于单测注入 mock PATH）。
pub fn discover_catalog_with(
    mut find: impl FnMut(&[&str]) -> Option<(String, PathBuf)>,
) -> Vec<ExternalAgentCatalogEntry> {
    EXTERNAL_AGENT_SPECS
        .iter()
        .map(|spec| {
            let found = find(crate::detect::launch_names(spec.detect_kind));
            ExternalAgentCatalogEntry {
                id: spec.id.to_string(),
                display_name: spec.display_name.to_string(),
                description: spec.description.to_string(),
                installed: found.is_some(),
                command: found.as_ref().map(|(cmd, _)| cmd.clone()),
                binary_path: found.map(|(_, path)| path),
            }
        })
        .collect()
}
```

#### 4.2.3 `hybrid_agent` 严格 JSON Schema 与参数校验 (`src/chat/hybrid/schema.rs` & `parse.rs`)

严格遵守 `additionalProperties: false` 与全英文模型可见文案规范：

```rust
// src/chat/hybrid/schema.rs

pub fn hybrid_agent_spec() -> ToolSpec {
    ToolSpec::new(
        HYBRID_TOOL_NAME,
        "Manage external coding agents (such as `opencode`) as managed subagents over ACP \
         with a complete lifecycle. Available actions: \
         `spawn` (launch a new isolated external agent instance with `agent`, `title`, `task`, \
         and optional `model`/`cwd`; returns `agent_id` immediately while running in background), \
         `send` (send a follow-up `message` to an `idle` or resumed instance via `target`), \
         `wait` (wait for one or more external agents via `targets` or all active external agents \
         when omitted, with `wait_for` = `all`|`any` and optional `timeout_ms`; returns status and \
         final report), \
         `interrupt` (cancel an active turn via `target`, preserving partial output and leaving it `idle`), \
         `resume` (reattach a completed, failed, cancelled, or persisted instance via `target` \
         using ACP `session/load` so follow-up `send` continues its conversation), \
         `close` (stop and terminate an instance process cleanly via `target`), \
         `list` (list all external agent instances in this conversation).",
        hybrid_agent_parameters,
    )
}

fn hybrid_agent_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["spawn", "send", "wait", "interrupt", "resume", "close", "list", "set_model"],
                "description": "Lifecycle action to perform on external agents."
            },
            "agent": {
                "type": "string",
                "description": "External agent provider ID for `spawn` (e.g. `opencode`)."
            },
            "target": {
                "type": "string",
                "description": "Target external `agent_id` (or short label) for `send`, `interrupt`, `resume`, or `close`."
            },
            "targets": {
                "type": "array",
                "items": { "type": "string" },
                "maxItems": MAX_EXTERNAL_WAIT_TARGETS,
                "description": "Target external `agent_id` list for `wait`; omit or pass empty array to wait for all active external agents."
            },
            "title": {
                "type": "string",
                "maxLength": MAX_EXTERNAL_TITLE_CHARS,
                "description": "Short human-readable task title (required for `spawn`)."
            },
            "task": {
                "type": "string",
                "maxLength": MAX_EXTERNAL_TASK_CHARS,
                "description": "Task prompt for `spawn`."
            },
            "message": {
                "type": "string",
                "maxLength": MAX_EXTERNAL_TASK_CHARS,
                "description": "Follow-up prompt for `send`."
            },
            "model": {
                "type": "string",
                "description": "Optional external agent model override for `spawn` (e.g. `provider/model`)."
            },
            "cwd": {
                "type": "string",
                "description": "Optional working directory relative to workspace or absolute path for `spawn` (defaults to current workspace cwd)."
            },
            "wait_for": {
                "type": "string",
                "enum": ["all", "any"],
                "description": "Completion condition for `wait` (default `all`)."
            },
            "timeout_ms": {
                "type": "integer",
                "minimum": 1000,
                "maximum": MAX_EXTERNAL_WAIT_TIMEOUT_MS,
                "description": "Recheck/wait timeout in milliseconds for `wait` (default 30000)."
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}
```

- **动态描述增强 `enrich_hybrid_tool_decl(decl, catalog)`**：在 `Hybrid` 轮次冻结工具声明时，向 `hybrid_agent` 的 `description` 尾部追加当前探测到的可用外部 Agent 列表（例如 `Installed external agents: opencode (ready).`），使主模型清晰知道当前可 `spawn` 哪些外部 Agent，且如果未安装任何外部 Agent 也能明确告知用户原因。
- **`parse.rs` 强校验规则**：
  - `spawn`：必须提供非空 `agent`、`title`、`task`；禁止同时传 `target`/`targets`/`message`；
  - `send`：必须提供非空 `target`、`message`（兼容模型误把内容写在 `task` 时明确报错提示用 `message`）；
  - `wait`：校验 `targets.len() <= MAX_EXTERNAL_WAIT_TARGETS`、`timeout_ms` 夹在 `[1000, MAX_EXTERNAL_WAIT_TIMEOUT_MS]`；
  - `interrupt` / `resume` / `close`：必须提供非空 `target`；
  - `list`：不接受多余业务参数。

#### 4.2.4 工具面与请求目的扩展 (`src/chat/agent/mod.rs`, `src/chat/tools/schema.rs`, `src/chat/events.rs`)

1. `src/chat/agent/mod.rs`：
   - `ToolSurface` 新增变体 **`HybridMain`**；
   - 新增 `const HYBRID_MAIN_TOOLS: [&str; 19]` = `MAIN_TOOLS` 18 项 + `"hybrid_agent"`（**`MAIN_TOOLS` 保持 18 项完全不变**，原生测试零破坏！）。
2. `src/chat/tools/schema.rs`：
   - `TOOLS` 从 `[ToolSpec; 18]` 扩为 `[ToolSpec; 19]`，末尾加入 `crate::chat::hybrid::schema::hybrid_agent_spec()`；
   - `tools_for(ToolSurface::Main)` 仍精确返回 18 项，`tools_for(ToolSurface::HybridMain)` 返回 19 项；
   - 新增 `turn_tools_with_hybrid(surface, mcp, subagents, external_catalog)` 供 `Hybrid` 轮次调用。
3. `src/chat/events.rs`：
   - `RequestPurpose` 新增 **`HybridChat`**，其 `tools_surface()` 返回 `ToolSurface::HybridMain`。
4. `src/chat/tools/types.rs`：
   - `ToolExecutionResult` 新增 **`Hybrid(Box<crate::chat::hybrid::HybridOutcome>)`**；
   - `src/chat/tools/output.rs` 对 `ToolExecutionResult::Hybrid` 提供 `format_for_model` / `to_summary` / `to_result_json`。
5. `src/chat/agent_loop/mod.rs`：
   - `AgentHostRequest` 新增 **`HybridAgent { call_id: String, op: HybridOp, reply: oneshot::Sender<Result<HybridOutcome, HostError>> }`**；
   - 串行工具分派中识别 `call.name == HYBRID_TOOL_NAME` → 校验 `surface` 包含 `hybrid_agent` → `parse_hybrid_op` → `host.hybrid_agent(call_id, op).await` → `ToolExecutionResult::Hybrid(...)`。

---

### 4.3 ACP JSON-RPC 2.0 双向客户端引擎 (`src/chat/hybrid/acp/`)

#### 4.3.1 协议消息模型 (`src/chat/hybrid/acp/protocol.rs`)

基于本机 `opencode v2.2.7` 实测线协议与 ACP v1 规范设计：

- **双向 JSON-RPC 2.0 NDJSON 帧**（每条消息以 `\n` 结尾，stdout 仅承载 JSON-RPC，stderr 转发到 `tracing::debug!(target: "lx::hybrid::stderr", ...)`，绝不污染 TUI stdout）：
  - Client → Agent Request（`id: u64`, `method`, `params`）：
    - `initialize`: `{ protocolVersion: 1, clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false, elicitation: { form: {}, url: {} } }, clientInfo: { name: "lx-tui", version: env!("CARGO_PKG_VERSION") } }`
    - `session/new`: `{ cwd, mcpServers: [] }`
    - `session/load`: `{ sessionId, cwd, mcpServers: [] }`
    - `session/set_config_option`: `{ sessionId, configId: "model", value: model }`（当 `spawn` 指定 `model` 或运行中 `set_model` 时调用）
    - `session/prompt`: `{ sessionId, prompt: [{ type: "text", text }] }`
    - `session/close`: `{ sessionId }`
  - Client → Agent Notification（无 `id`）：
    - `session/cancel`: `{ sessionId }`
  - Agent → Client Notification（`method: "session/update"` / `"elicitation/complete"`）：
    - `session/update` 解析 `params.update.sessionUpdate`：
      - `"agent_thought_chunk"` → 提取 `content.text` → `AcpEvent::ThoughtChunk`
      - `"agent_message_chunk"` → 提取 `content.text` → `AcpEvent::TextChunk`
      - `"tool_call"` → 提取 `toolCallId`、`title`、`kind`、`status` → `AcpEvent::ToolCallStart`
      - `"tool_call_update"` → 提取 `toolCallId`、`status`、`title`、`content` → `AcpEvent::ToolCallUpdate`
      - `"config_option_update"` → 解析模型配置变更 → `AcpEvent::ModelConfigUpdated`
      - `"session_info_update"` → 检测 `_meta["opencode/retry"]` 记录重试告警状态 → `AcpEvent::RetryNotice`
      - 其余未知 `sessionUpdate`（如 `available_commands_update`）静默忽略，确保向前兼容。
    - `elicitation/complete`（及兼容别名 `session/complete_elicitation`）→ 解析 `elicitationId` → `AcpEvent::ElicitationCompleted`。
  - Agent → Client Request（有 `id` 且有 `method`）：
    - `method == "session/request_permission"`：兼容 ACP v1（`params.toolCall` 含 `diff` 提取）与 v2（`title`/`description`/`subject`）与 `params.options` → 发送 `AcpEvent::PermissionAsked { request, reply }`。
    - `method == "elicitation/create"`（及兼容别名 `session/create_elicitation`）：解析 `form`/`url` 两种模式（未知 mode 或非法/不安全 URL 立即回传 `-32602`）→ 发送 `AcpEvent::ElicitationAsked { request, reply }`。
    - 收到宿主裁决后由客户端写回 JSON-RPC Response：
      ```json
      {"jsonrpc":"2.0","id":<rpc_id>,"result":{"outcome":{"outcome":"selected","optionId":"<chosen_option_id>"}}}
      ```
      或取消/拒绝：
      ```json
      {"jsonrpc":"2.0","id":<rpc_id>,"result":{"outcome":{"outcome":"cancelled"}}}
      ```
    - 其他未知服务端反向请求立即回传标准 JSON-RPC `-32601 Method not found` 错误，避免对端死等。

#### 4.3.2 进程托管与完整回收状态机 (`src/chat/hybrid/acp/client.rs` & `client/io.rs`)

实现按职责拆为 `client.rs`（`AcpClient` 公共 API、`AcpChildGuard` 与 5 步防孤儿 `shutdown()`）与 `client/io.rs`（读写异步任务、反向请求分发、shutdown 自动回 `cancelled`/`cancel`）：

```rust
pub struct AcpClient {
    /// 子进程唯一运行句柄（持有独立 PID/PGID，Drop 时保底强杀）。
    child: Arc<tokio::sync::Mutex<Option<Child>>>,
    /// 出站 JSON-RPC 行写入通道（关闭即触发子进程 stdin EOF）。
    write_tx: mpsc::UnboundedSender<String>,
    /// 待匹配的 Client→Agent 请求回执表（rpc_id → oneshot，同步短锁）。
    pending: Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    /// 下一个单调递增的 JSON-RPC 请求 ID。
    next_id: AtomicU64,
    /// 后台读写与 stderr 收集任务句柄。
    tasks: Vec<tokio::task::JoinHandle<()>>,
    /// 协商后的 ACP 能力（含 `load_session`）。
    capabilities: AcpCapabilities,
}
```

**生命周期防孤儿回收协议（5 步硬保证）**：
1. **正常 `close` / 取消 / 切换会话 / 退出**：
   - Step 1：若当前有在途 `session/prompt`，发 `session/cancel` 通知，并唤醒所有挂起的 `PermissionAsked`（回传 `cancelled`）与 `ElicitationAsked`（回传 `cancel`）；
   - Step 2：在 800ms 超时内尝试发送 `session/close` 请求（若支持）；
   - Step 3：关闭 `write_tx`（writer 任务立即 drop `ChildStdin` 触发 EOF）；
   - Step 4：等待子进程优雅退出（超时 `1500ms`）；
   - Step 5：若仍未退出 → `platform::terminate_process_group(pid)` 等 300ms → `platform::force_kill_process_group(&mut child)` + `wait().await` 彻底收割，防止僵尸进程与 PID 泄漏。
2. **异常 `Drop` 兜底**：`AcpChildGuard` 包装 `Option<u32>`（PID），若对象未经 `shutdown()` 即被析构（如任务 panic 或异常提前退出），`Drop` 同步调用 `platform::terminate_process_group(pid)` + `SIGKILL` 兜底，彻底杜绝孤儿 `opencode acp` 进程。
3. **卡死 / 无限 Retry 熔断**：如果 `session/update` 连续收到同一错误的 `opencode/retry` 超过 3 次（或超出单次重试等待阈值），发出告警日志与 `Notice`，并允许主模型通过 `interrupt`/`close` 或用户通过 `Esc`/`^d` 随时终止。

---

### 4.4 权限桥接设计 (`src/event/chat/hybrid/permission.rs`)

严格兑现 **D4**，并且解决审计中发现的关键架构风险——**绝不把外部 Agent 权限塞进单槽位的 `ChatStreams.approvals`（原生每 key 限 1 个）**：

1. 在 `HybridRuntimeStore`（`streams.hybrid`）上维护独立映射，彻底与原生单槽位 `ChatStreams.approvals` 隔离：
   ```rust
   /// 挂起的外部 Agent ACP 权限请求回执表：`(pane, approval_call_id) -> PendingExternalApproval`。
   pub(crate) approvals: HashMap<(PaneId, String), PendingExternalApproval>,
   ```
   其中 `approval_call_id` 格式为 `"extperm:<agent_id>:<rpc_id>"`，`url_elicitations` 格式为 `"exturl:<agent_id>:<rpc_id>"`，`elicitations` 格式为 `"extask:<agent_id>:<rpc_id>"`，保证与原生工具 `call_id` 永不冲突。
2. 当 `AcpEvent::PermissionAsked` 到达事件循环时：
   - 先校验目标句柄存在、归属该 `pane` 且处于 `ExternalAgentStatus::Running`（拦截 `interrupt` 后在途残余请求，直接回 `Cancelled`）；
   - 读取当前窗格的有效 `SandboxMode`、`escalation` 与 `sandbox_allow_all`；
   - **分支 1（全放行）**：`sandbox_allow_all == true` 或 `mode == SandboxMode::DangerFullAccess`
     → 自动选取首个 `allow_always`（回退 `allow_once`）立即回传，零打断；
   - **分支 2（只读模式）**：`mode == SandboxMode::ReadOnly`
     → 判断请求 `tool_kind` 是否为只读（`"read"` / `"search"` / `"fetch"` / `"think"`）；若是则选 `allow_once`，否则自动选 `reject_once`（并在 `ExternalTranscriptItem::Notice` 记录 `Blocked by ReadOnly sandbox mode`）；
   - **分支 3（工作区写模式 `WorkspaceWrite`）**：
     - 若本会话已对该外部实例记录同类 `session_allowed_kinds` 放行规则 → 自动选 `allow_always` / `allow_once`；
     - 若 `escalation == EscalationPolicy::Never` → 自动选 `reject_once`；
     - 否则构造 `ApprovalState::new_external_permission(...)`（来源头为 `provider · title`，携带原生 ACP `options`、`description`、`diff_preview`）推入 `pane.lx.approvals` FIFO 队列，并把 `reply` 存入 `streams.hybrid.approvals`！
3. 当用户在底部审批条做出选择时：
   - 选中原生 ACP 选项（`Effect::AnswerExternalApproval`）→ `try_answer_external_approval_option` 原样回传 `optionId`，若 `kind == "allow_always"` 同步记录 `session_allowed_kinds`；
   - 选中 `Allow all for session`（仅对标准权限开放）→ 开启 `sandbox_allow_all` 并排空当前窗格的 `extperm:` 队列（绝不自动放行 `exturl:` 外链确认项或无 `allow_*` 选项的权限项）；
   - 按 `Esc` / 拒绝 → 优先回传首个 `reject_once`/`reject_always` 原生选项，否则回 `cancelled`；外部卡片屏蔽原生单字母快捷键 `y`/`r`/`a`。
4. 当外部实例被 `interrupt` / `close` / 用户停止 / 窗格关闭时：清理 `pane.lx.approvals` 与 `pane.lx.ask`/`ask_queue` 中对应条目并向 `reply` 回传 `cancelled` / `cancel`，防止孤儿弹窗。

---

### 4.5 SQLite Schema v38 → v39 → v40 持久化设计 (`src/db/`)

严格遵守项目合并与迁移规范（`src/db/mod.rs`、`src/db/migration.rs`）：

1. **`src/db/mod.rs`**：`pub const SCHEMA_VERSION: i64 = 40;`（v39 建外部运行表，v40 补会话入口模式列）
2. **新建 `src/db/migration/schema/v39_hybrid_external.rs`**：
   ```sql
   CREATE TABLE IF NOT EXISTS agent_external_run (
       agent_id          TEXT PRIMARY KEY,
       workspace_id      TEXT NOT NULL,
       parent_session_id TEXT NOT NULL,
       provider          TEXT NOT NULL,
       acp_session_id    TEXT NOT NULL,
       title             TEXT NOT NULL,
       cwd               TEXT NOT NULL,
       model             TEXT,
       status            TEXT NOT NULL,
       last_report       TEXT,
       error_message     TEXT,
       transcript_json   TEXT NOT NULL DEFAULT '[]',
       created_at_ms     INTEGER NOT NULL,
       updated_at_ms     INTEGER NOT NULL,
       completed_at_ms   INTEGER,
       FOREIGN KEY (workspace_id) REFERENCES workspace(external_id) ON DELETE CASCADE,
       FOREIGN KEY (parent_session_id) REFERENCES agent_session(external_id) ON DELETE CASCADE
   );

   CREATE INDEX IF NOT EXISTS idx_agent_external_run_parent
       ON agent_external_run (workspace_id, parent_session_id, created_at_ms ASC);
   ```
3. **`src/db/migration.rs`**：
   - 在 `if version < 38` 后追加 `if version < 39 { self.migrate_v39_hybrid_external()?; }`；
   - `migrate_v39_hybrid_external` 在事务内执行 `SCHEMA_V39_HYBRID_EXTERNAL`、`ensure_no_foreign_key_violation`、`pragma_update(user_version, 39)` 并提交（纯新增独立表，不触碰任何旧表，旧库升级零风险）；
   - `migrate_v40_session_entry_mode` 在事务内以无损 `ALTER TABLE agent_session ADD COLUMN entry_mode TEXT NOT NULL DEFAULT 'native'` 新增入口模式列，并将已在 `agent_external_run` 中有记录的旧会话回填为 `'hybrid'`，写 `user_version = 40`（`BeginChatTurn`、`begin_user_shell`、`fork_chat_session` 均持久化并继承 `entry_mode`）。
4. **新建 `src/db/chat/hybrid.rs`**：
   - `ExternalRunRecord` 结构体及方法：
     - `upsert_external_run(&self, workspace: &Path, record: &ExternalRunRecord) -> Result<()>`
     - `update_external_run_state(&self, workspace: &Path, agent_id: &str, status: &str, last_report: Option<&str>, error_message: Option<&str>, transcript_json: Option<&str>, completed_at_ms: Option<i64>) -> Result<()>`
     - `list_external_runs(&self, workspace: &Path, parent_session_id: &str) -> Result<Vec<ExternalRunRecord>>`
     - `get_external_run(&self, workspace: &Path, parent_session_id: &str, agent_id_or_prefix: &str) -> Result<Option<ExternalRunRecord>>`
     - `recover_stale_external_runs(&self, workspace: &Path, parent_session_id: &str) -> Result<usize>`（启动或 `/resume` 加载会话时，将上次崩溃遗留的 `status = 'running'` 修正为 `interrupted`，保证 UI 不会显示虚假的运行态）。
5. **跨重启 `resume` 闭环**：
   - 加载会话时触发 `Effect::LoadExternalAgents { pane, session_id }`，把历史 `agent_external_run` 投影进 `pane.lx.external_agents.runs`；
   - 主模型调用 `hybrid_agent(action="resume", target=<agent_id>)` 时：
     - 若内存中已有存活 ACP 进程且状态为 `idle`，幂等返回；
     - 若内存无进程（跨重启或之前已 `close`/`completed`），读取 DB 记录中的 `provider`、`acp_session_id`、`cwd`、`model`，拉起新 `opencode acp` 子进程 → `initialize` → `session/load(sessionId=acp_session_id, cwd=cwd, mcpServers=[])` → 重新绑定到 `HybridRuntimeStore`，状态转 `idle` 并回传 `resumed`；随后 `send` 即可无缝续聊！

---

### 4.6 `LxEntry::Hybrid` 启用与现有能力复用 (`src/app/state/lx.rs`, `src/app/update/chat/`)

1. 在 `src/app/state/lx.rs` 为 `LxEntry` 新增语义方法：
   ```rust
   impl LxEntry {
       /// 是否使用本地 `lx` 对话与工具管线（`Native` 与 `Hybrid`）。
       pub const fn uses_local_chat(self) -> bool {
           matches!(self, Self::Native | Self::Hybrid)
       }

       /// 是否启用 Hybrid 外部 Agent 编排能力（专有工具、`@` External Tab、`TaskPage` External Tab）。
       pub const fn is_hybrid(self) -> bool {
           matches!(self, Self::Hybrid)
       }
   }
   ```
2. 将所有 `LxEntry::Native` 门控逐一升级为 `uses_local_chat()`：
   - `src/app/update/chat/mod.rs`（`try_send`）
   - `src/app/update/chat/steer.rs`（流中 steer）
   - `src/app/update/chat/btw/mod.rs`（`/btw`）
   - `src/app/update/chat/recap.rs`（自动/手动 recap）
   - `src/app/update/chat/thinking.rs`（`Ctrl+T` 思考档位）
   - `src/app/update/chat/rewind.rs`（`/rewind` 与 `Esc` 撤销）
   - `src/app/update/chat/session.rs`（会话懒加载）
   - `src/app/update/chat/slash_model.rs`（`/model` 面板与热更新）
   - `src/ui/main_content/lx.rs`（输入框底边沙箱权限标签渲染）
3. `src/event/chat/stream_start.rs`：
   - 根据 `pane.lx.entry.is_hybrid()` 选择 `RequestPurpose::HybridChat`（→ `ToolSurface::HybridMain`，含 `hybrid_agent`）或 `RequestPurpose::Chat`（→ `ToolSurface::Main`，维持 18 工具）；
   - Hybrid 模式下在 `skill_blocks` 中追加 `hybrid::snapshot::external_reference_blocks(&draft_text, ...)`，并在 `runtime_summary` 中追加 `hybrid::snapshot::known_external_lines(...)` 与简短英文编排指引（保持系统提示首段 < 2000 UTF-16 码元，绝不触发代理截断）。

---

### 4.7 `@` 命令新增 `External` Tab 与 `@[refer-external]` 生态

严格对称现有 `Subagents` Tab（参见 `docs/feature/lx-mention-subagents-tab/design.md`）：

1. **结构化引用语法 (`src/app/markdown/refer.rs`, `refer_shortcut.rs`, `src/ui/markdown.rs`, `src/chat/prepare.rs`, `src/chat/prepare/web.rs`)**：
   - `ReferKind` 新增变体 `External`（`as_str() => "external"`, `parse("external") => Some(Self::External)`）；
   - `ReferTag::label` 新增 `Self::Refer(ReferKind::External) => "refer-external"`；
   - `src/ui/markdown.rs::refer_token` 将 `ReferKind::External` 映射到 `TokenKind::ReferFile`（亮绿下划线，自动支持编辑器高亮与尾随空格处一次 `Backspace` 整块原子删除）；
   - `src/chat/prepare.rs`：归入 `ReferKind::Mcp | ReferKind::Subagent | ReferKind::External => {}`（正文语法糖，零附件污染）；
   - `src/chat/prepare/web.rs`：归入 `LocalReferenceUnsupported` 拦截。
2. **`MentionTab` 扩展 (`src/app/prompt/mention.rs`, `src/app/state/lx/panels.rs`)**：
   - `MentionTab` 新增 `External`；
   - 新增常量：
     ```rust
     pub const HYBRID_ALL: [Self; 6] = [
         Self::Files,
         Self::RefDir,
         Self::Skills,
         Self::Mcp,
         Self::Subagents,
         Self::External,
     ];
     ```
   - `ALL`（5 项，Native）与 `PROMPT_ALL`（4 项，右侧 Prompt）保持不变；
   - `Lx::mention_tabs(&self)`：
     - `AiWeb` → `&[MentionTab::Files]`
     - `mention_minimal || Automation` → `&MentionTab::PROMPT_ALL`
     - `Hybrid` → `&MentionTab::HYBRID_ALL`（6 项）
     - `Native` → `&MentionTab::ALL`（5 项）
   - 切出 `Hybrid` 时（`set_lx_entry`），若当前 `mention.tab() == MentionTab::External`，自动重置为 `MentionTab::Files`。
3. **候选排序与双行展示 (`src/app/state/lx/mention/external.rs`, `src/ui/mention.rs`, `src/ui/main_content/lx/mention.rs`)**：
   - **排序**：当前会话存活外部实例置顶（`running` / `idle`，按创建时间倒序） → 已注册外部 Agent（首期 `opencode`，已安装排未安装前）；
   - **双行格式**（全英文，使用 `ui::text::hybrid::*` 常量）：
     - 存活实例：`◆ <short_id> [<provider>]` + `Active · <status> · <title>`
     - 已安装外部 Agent：`◆ <display_name> (<id>)` + `Ready · <description>`
     - 未安装外部 Agent：`◆ <display_name> (<id>)` + `Not installed · install '<id>' in PATH`
   - **确认插入行为**：
     - 选中存活实例 → 插入 `@[refer-external](<agent_id>:<provider>) `；
     - 选中已安装外部 Agent → 插入 `@[refer-external](<provider>) `；
     - 选中未安装外部 Agent → 不插入、关闭或保持面板并在 `lx` 窗格内弹 Warning Toast（`OpenCode CLI not found in PATH`）。
   - **当轮提示注入 (`src/event/chat/hybrid/snapshot.rs`)**：
     - 提取正文里的 `@[refer-external](<spec>)`，生成英文 `<external_agent_reference>` 块：
       - 若为 provider（如 `opencode`）：提示主模型优先使用 `hybrid_agent(action="spawn", agent="opencode", ...)` 委派任务并 `wait`；
       - 若为存活实例（如 `ext_01:opencode`）：提示主模型优先使用 `hybrid_agent(action="send", target="ext_01", ...)` 继续向该实例发指令（若已结束则先 `resume`）。

---

### 4.8 主聊天区 `hybrid_agent` 工具卡片与 `TaskPage::External` & 停止面板

#### 4.8.1 `hybrid_agent` 专有工具卡片 (`src/app/state/lx/chat/hybrid_view.rs`, `src/ui/main_content/lx/history/tool/hybrid.rs`)

- **数据模型**：在 `ToolDetailView` 新增 `Hybrid(HybridToolDetailView)`，字段包括：`action`、`provider`、`agent_id`、`title`、`model`、`status`、`wait_for`、`targets`、`timed_out`、`agents`（list/wait 摘要列表）、`report`（最终 markdown 汇报）、`error`。
- **卡片标题与视觉规范**（严格对齐 `subagent.rs` 与 `StepMark::glyph` 规则，详见 §4.11）：
  - 工具调用一律用静态方块 `■`（不呼吸，不暴露长 `ext-...` ID 或 `Thinking...` 实时内部活动）；
  - 动词覆盖 `Spawn external` / `Send external` / `Wait external` / `Interrupt external` / `Resume external` / `Close external` / `List external` / `Set external model`；
  - `├─` 展开续行保留 `│`，`└─` 展开续行用等宽空白不补 `│`；
  - 汇报正文默认折叠，点击展开后以 `Report:` + 压暗 markdown 渲染（`markdown_render::render_wrapped` + `span_style.patch(style::muted())`），各块独立切换；点击目标行直接跳转 `TaskTab::External` 对应实例。
- **实时回填**：与原生 `subagent_cards::refresh_messages_with_runs` 对称，在 `ExternalAgentsState.cards_dirty` 置位时每帧最多对账一次，将外部实例最新状态同步到主聊天区 `hybrid_agent` 工具卡片。

#### 4.8.2 `TaskPage` 新增 `External` Tab (`src/app/state/lx/task.rs`, `src/ui/main_content/lx/task/external.rs`)

- `TaskTab` 新增 `External` 变体，提供 `TaskTab::tabs_for(entry: LxEntry) -> &'static [TaskTab]`：
  - `LxEntry::Hybrid` → `&[TaskTab::Processes, TaskTab::Agents, TaskTab::External, TaskTab::Btw]`（4 个 Tab）
  - 非 `Hybrid` → `&[TaskTab::Processes, TaskTab::Agents, TaskTab::Btw]`（保持原有 3 个 Tab 不变）
- **`TaskPage::External` 界面布局**（完全只读对齐 `TaskPage::Agents` 上下双区结构，详见 §4.11）：
  - **上半区（选中外部实例的实时执行流）**：将 `ExternalAgentRunView.chat` 交由主历史渲染器 `HistorySource::from_external` 绘制，支持滚轮/方向键滚动、文本选区、摘要与工具块点击折叠，以及代码块 `[❐]` 复制按钮命中；
  - **下半区（本会话外部 Agent 列表）**：保留搜索行、`all · active · done` 筛选胶囊与固定列（`❯` 焦点指示、静态 `StepMark` 方块：`Running` 黄、`Idle`/`Completed` 绿、`Failed` 红、`waiting_interaction` 黄色 `waiting`、身份、状态、时长、标题）；底部提示行 `[↑↓ select]  [tab filter]  [^d stop]  [←→ tabs]  [esc close]`；
  - 按 `^d` 触发 `Effect::StopExternalAgents { pane, session_id, agent_id: Some(id) }`，立即取消并关闭所选外部实例。

#### 4.8.3 底部状态栏与 `Esc` 停止面板 (`src/app/state/lx/stop.rs`, `src/app/update/chat/stop.rs`, `src/ui/main_content/lx/chat_bar.rs`)

- `StopAction` 新增 `ExternalAgents`（文案 `Stop external agents`）；
- `StopAvailability` 新增 `pub external_agents: usize`（取 `lx.external_agents.running_count()`），纳入 `any()` 与 `enabled()`；
- `StopAction::All` 一并下发 `Effect::StopExternalAgents { pane, session_id, agent_id: None }`；
- 底部 `chat_bar` 与侧栏 `Lx::agent_state()` 同步计入 `lx.external_agents.running_count() > 0` → `AgentState::Working`（若正在等待外部权限审批，因审批在 `pane.lx.approvals`，自动触发 `AgentState::Blocked`）。

---

### 4.9 完整生命周期清理矩阵（防孤儿进程验收基线）

| 触发路径 | 涉及位置 | 清理动作 | 结果保证 |
| :--- | :--- | :--- | :--- |
| 模型调用 `hybrid_agent(action="close")` | `event/chat/hybrid/lifecycle.rs` | `cancel` → `close` → EOF → 1.5s 等退出 → 强杀进程组；DB 标记 `cancelled`；清理挂起审批 | 进程归零，DB 留档可查 |
| 用户在 `Esc` 停止面板或 `TaskPage::External` 按 `^d` | `app/update/chat/stop.rs` & `task_page.rs` → `Effect::StopExternalAgents` | 同上，DB 标记 `interrupted` / `cancelled`；唤醒挂起 `wait` | 立即响应，无残留进程 |
| 执行 `/new` 新建会话 | `src/app/update/chat/session.rs::new_session` | 下发 `Effect::CancelExternalAgents { pane, session_id: old_session, agent_id: None }` + `target.lx.clear_external_agents()` | 旧会话外部进程全部回收 |
| 关闭窗格 / 关闭 Tab / 关闭工作区 | `src/app/update/workspace.rs::close_pane` / `close_tab` / `close_workspace` | 下发 `Effect::CancelExternalAgents` 回收该窗格会话所有外部进程 | 无孤儿进程 |
| 在首页/空态切换 `LxEntry` 离开 `Hybrid` | `src/app/update/pane/entry.rs::set_lx_entry` | 若 `mention.tab == External` 复位为 `Files`；若 `task.tab == External` 复位为 `Processes` | UI 状态自洽无越界 |
| 删除历史会话 / 删除工作区 | `src/db/service/chat.rs` / `workspace.rs` / `workspace_history/delete.rs` | 同步下发 `Effect::CancelExternalAgents`（SQLite `ON DELETE CASCADE` 自动清理 `agent_external_run` 行）并清理 `ask_queue` | 进程、提问与库行同步清空 |
| 正常退出 TUI / 独立 `lx` 窗口 (`Ctrl+Q` / `/exit` / `Ctrl+D`) | `src/event/mod.rs` & `src/event/standalone.rs` | 并行调用 `hybrid::shutdown_all_for_exit(streams)`（总超时上限 2.5s，超时即全员强杀进程组） | 退出不卡顿，零僵尸进程 |
| 意外 Panic / 异步任务 Drop | `AcpChildGuard::drop` | 同步向独立进程组发 `SIGTERM` + `SIGKILL` | 极端崩溃亦不留孤儿 |

---

### 4.10 验收增补：External 详情对齐与运行时模型切换

#### 4.10.1 详情流对齐

原实现的 `TaskTab::External` 上半区使用独立渲染器，存在三类与主历史/Agents 详情不一致的问题：

1. `build_detail_lines` 每帧插入固定元信息头 `short_id [provider] · status · title · cwd`，占用消息流首行；
2. 助手正文 `Text` 没有 `●/○` 步骤标记且正文从 0 列起，思考/工具输出树使用 3 列 `└─ `，而主历史使用 `STEP_GUTTER = 2` 与 5 列 `  └─ `；
3. 详情视口没有 follow-bottom，流式输出不会自动滚到底，切换实例还会重置阅读位置。

修复口径：

- 删除固定元信息头，空 transcript 直接显示错误 / 最终汇报 / `Waiting for output...`；
- 正文复用 `StepMark` + `STEP_GUTTER`，思考/工具输出复用 `thinking_tree` / `thinking_body_indent` 的 5 列树体；
- `TaskPage` 新增 `external_follow`，`external::detail_top` 统一计算绘制/滚动条/选区顶部；上翻退出跟随、触底恢复、切换实例回到最新；
- 下半区实例列表改为固定列（状态标记、身份、provider、标题、右对齐 age），窄窗格从右往左整列丢弃。

#### 4.10.2 运行时模型切换

ACP v1 通过 Session Config Options 暴露模型：

- `session/new` / `session/load` 返回 `configOptions`，其中 `category: "model"`（或 `id: "model"`）的 `select` 项包含 `currentValue` 与 `options`；
- 客户端调用 `session/set_config_option`（`configId: "model"`）切换，响应返回完整配置；Agent 也可通过 `session/update` 的 `config_option_update` 主动更新。

实现：

- `AcpModelOption` / `AcpModelConfig` + `parse_model_config` 解析扁平/分组 options；
- `AcpClient::session_new_with_config` / `session_load_with_config` / `session_set_model` 返回模型配置；
- `hybrid_agent` 新增 `set_model` 动作（`target` + `model`），未知模型在发 ACP 前以 `ERR_UNKNOWN_MODEL` 拒绝；
- `Event::SetExternalAgentModel` 走后台 tokio 任务，`SetModelReady` 回事件循环更新句柄、`agent_external_run.model` 与 UI；
- 模型切换入口放在 `@` 命令的 `External` Tab（后台面板不再提供 `m`）：选中存活实例后弹出二级模型面板（与 `/model` 同款 command panel），顶部过滤、圆点标记当前模型、↑/↓/PgUp/PgDn/点击选择、Enter 应用、Esc 返回；
- 活跃实例确认模型后立即经 `SetExternalAgentModel` 切换，并插入普通 `@[refer-external](agent:provider)`；目录条目确认模型后插入 `@[refer-external](provider:model)`，供后续 `spawn` 使用；
- `External` 引用解析改为优先匹配 `provider:model` 的 provider 前缀，并在注入的 `<external_agent_reference>` 中写入 `model` 与 `spawn` 的 `model` 参数指引。

#### 4.11 验收复核：External 列表 / 详情 / 工具卡片对齐 Agents 与主历史

- **`TaskTab::External` 列表只读对齐 `Agents`**：保留搜索行、`all · active · done` 筛选胶囊、`Tab` 切筛选、`Esc` 清搜索、`^d` 停止、`←→` 切 Tab；列固定为状态标记、身份（`short_id [provider]`）、状态文字、时长、标题，窄窗格从右往左整列丢弃；列表标记保持静态。移除 `⇧↵` / 双击追问编辑态与 `SendExternalAgentPrompt`，底部提示行为 `[↑↓ select]  [tab filter]  [^d stop]  [←→ tabs]  [esc close]`。
- **详情流复用主历史渲染与单行摘要折叠**：
  - `ExternalTranscriptItem::Thought` 新增可选 `started_at_ms` / `ended_at_ms`（`serde(default)` 兼容旧库），流式事件自动记录思考耗时；
  - `external_tool_call` 将 ACP 工具的 `(kind, title)` 归一化为主历史摘要工具名：`edit`/`write` 留在摘要组外单独展示，其余探索/搜索/命令/抓取/工具统一纳入 `» Thought for 1.1s, ran 3 shell commands` 折叠摘要，点击摘要行展开/收起，展开后各工具卡仍可独立点击折叠输出。
- **主 agent 的 `hybrid_agent` 卡片完全对齐 `subagent.rs`**：
  - 不再渲染长 `ext-...` ID 与 `Thinking...` 等实时内部活动；
  - `spawn` 标题为 `■ Spawn external · <status>`（运行/空闲/完成均绿实心，与 `spawn_agent` 一致），目标行为 `provider · title [· model]`；
  - `wait` 标题为 `■ Wait external · <wait_condition>`（不呼吸），目标行为 `■ provider · title`（静态绿/黄/红状态方块）；
  - 汇报正文默认折叠，点击展开后以 `Report:` + 压暗 markdown 显示；点击目标行打开 `TaskTab::External` 并定位实例。
- **首页 `Tab` 切 4 模式与 `/resume` 双标签 + 自动切模式（T7.5，DB v40）**：
  - lx 首页（`Lx::is_home()` 且非 `!` Shell、非 `@` 可见态 `!mention_visible()`、非 `chat.request.is_busy()`）按 `Tab` 依次循环切换 4 种入口：`Native → Hybrid → Automation → AiWeb → Native`，进入对话后不再切换；
  - SQLite v40 为 `agent_session` 新增 `entry_mode` 列（默认 `'native'`，自动将存在 `agent_external_run` 记录的旧会话回填为 `'hybrid'`）；`BeginChatTurn`、`begin_user_shell`、`fork_chat_session` 均持久化并继承 `entry_mode`；
  - `/resume` 列表右端通过 `command_panel` 双括号标签渲染为 `[Hybrid] [5m ago]` / `[Native] [5m ago]`（支持按 `hybrid`/`native` 过滤，远端 AI Web / Automation 保持单标签 `[5m ago]`；`CommandItem::Inline` 在窄窗格下保底至少 4 列标题，空间不足优先隐藏右侧标签避免空白行）；
  - 通过 `/resume` 打开会话时按记录的 `entry_mode` 自动切换 `LxEntry::Hybrid` / `LxEntry::Native`，切入 Hybrid 时仅由 `chat_load.rs` 派发一次 `Effect::LoadExternalAgents`，切离旧 Hybrid 会话时回收旧外部进程并清空 `ask_queue`。

---

### 4.12 外部 Agent 提问（ACP Elicitation）与原生权限审批增强

> **背景**：实测会话 `sess-18eb47c163678ae8-0` 中，`opencode acp` 调用 `question` 工具时因客户端未在 `initialize` 声明 `clientCapabilities.elicitation.form` 被直接自动取消；同时现有 `session/request_permission` 硬映射为 lx 固定 4 项沙箱按钮、未展示外部原生选项与 `diff`、在 `TaskTab::External` 页被隐藏，且人工等待审批/回答期间 `hybrid_agent(action="wait")` 的超时仍在倒计时。

#### 4.12.1 协议层（`src/chat/hybrid/acp/`）

1. **能力声明**：`initialize_params()` 显式声明：
   ```json
   "elicitation": { "form": {}, "url": {} }
   ```
2. **`elicitation/create` 反向请求与 `elicitation/complete` 通知**：
   - `mode: "form"`：解析 `sessionId`、`toolCallId`、`message` 与受限 JSON Schema `requestedSchema`（兼容单字符串与 `["T", "null"]` 可空 `type` 数组），映射为 lx 的 `Vec<AskQuestion>` + `required: Vec<bool>`：
     - 单选 `enum` / `oneOf` / `anyOf`（`const` + `title` + `description`）→ 单选题（重名 `label` 追加 `(2)` 后缀去重，绝不丢弃选项）；
     - 多选 `type: "array"`（`items.enum` / `items.oneOf` / `items.anyOf`）→ 多选题；
     - `type: "boolean"` → `Yes` / `No` 单选题；
     - 纯自由文本 `type: "string"` / `number` / `integer`（无枚举）→ 0 选项题（面板默认进入 `Other...` 编辑态，必填空回车提示必填且保持编辑态，可选字段允许直接留空提交/跳过）；
     - 空 `properties` 兜底生成 1 道 `required = false` 的自由文本题，允许直接回车确认回传 `{}`；
     - 兼容 OpenCode 约定的 `<key>_custom` 可选字符串字段（含 `["string", "null"]`）：合并为对应题目的 `Other...` 手写入口，提交时按原字段名拆回 `{ "<key>": ..., "<key>_custom": ... }`；
     - 提交回传 `{ "action": "accept", "content": { ... } }`，取消/断开/停实例回传 `{ "action": "cancel" }`。
   - `mode: "url"`：严格校验 URL 仅允许 `http://` / `https://`、禁止 `@` userinfo 欺骗、对 `[...]` 强制 `Ipv6Addr` 解析、校验端口 `1..=65535`（非法或非安全 URL 与未知 `mode` 统一按 ACP 规范回传 JSON-RPC **`-32602` Invalid params**）；提取目标 `host` 与完整 URL，提交给用户确认后调用 `Effect::OpenBrowser { url }` 并回传 `{ "action": "accept" }`；显式拒绝回 `{ "action": "decline" }`，`Esc`/停实例回 `{ "action": "cancel" }`。
   - 收到 `elicitation/complete` 通知时，在对应外部实例 transcript 记录完成提示，并同步清理同 `elicitation_id` 残余挂起的 `url_elicitations` 与 UI 卡片。
3. **原生权限请求增强（`session/request_permission`）**：
   - 兼容 ACP v1（`toolCall` 含 `diff` 提取）与 v2（`title` / `description` / `subject`）格式，提取精炼命令、`cwd` 与文件 `diff` 预览；渲染前统一将上下文字段净化为单行并清除控制字符。

#### 4.12.2 权限策略与交互规则

1. **宿主沙箱总闸门不变**：遵循 ACP 规范（外部 Agent 不得绕过宿主限制）：
   - 入口校验句柄归属且处于 `ExternalAgentStatus::Running`，拦截 `interrupt` 后在途残余请求；
   - `DangerFullAccess` 或本会话内存 `sandbox_allow_all` → 自动批准；
   - `ReadOnly` → 仅自动放行只读工具种类，其余自动拒绝并记入外部 transcript；
   - `WorkspaceWrite` → 命中 `handle.session_allowed_kinds` 自动放行；`EscalationPolicy::Never` 自动拒绝；其余入队 `pane.lx.approvals` 弹窗。
2. **弹窗渲染 ACP 原生选项**：
   - 来源头统一为 `provider · title`（不再暴露 hex 短 ID）；
   - 选项列表直接渲染外部 Agent 提供的 `options`（`name` 展示，`optionId` 原样回传）；对标准权限请求（含 `allow_*` 选项，`allow_all_shortcut == true`）在拒绝项之前追加 lx 的 `Allow all for session` 快捷项；
   - 外部卡片屏蔽原生单字母快捷键 `y`/`r`/`a`（防止绕过 ACP 选项或静默吞掉 `Url` 确认）；`A` 仅在本地沙箱或 `allow_all_shortcut == true` 时生效，`commit_allow_all` 仅放行具备放行项的权限，保留排队中的 `Url` 与 `allow_all_shortcut == false` 项；
   - 用户选中 `kind == "allow_always"` 的原生选项时，同步把归一化工具类写入 `handle.session_allowed_kinds`；
   - `mode: "url"` 确认项共用 `pane.lx.approvals` FIFO 队列，头部显式展示来源 `provider · title`、`Message`、强调 `Host` 与完整 `URL`，提供 `Open in browser` / `Decline` / `Cancel` 三项；高度紧张时按尾部优先级逐行裁剪（先弃 `cwd`，尽量保留 `Host` 与 `URL`）。
3. **Ask FIFO 队列**：
   - `AskState` 新增 `source: Option<String>`（外部实例为 `Some("provider · title")`，主 Agent 为 `None`）与 `required: Vec<bool>`（原生 `ask_user` 默认全 `true`）；
   - `Lx` 新增 `ask_queue: VecDeque<AskState>`（`src/app/state/lx/ask/queue.rs`），主 Agent 与多个外部 Agent 并发提问时按 FIFO 排队，当前回答或取消后自动弹出下一条，窗格缩放时同步更新排队项编辑器宽度；队列长度 > 1 时头部为 `1/N` 预留右侧宽度避免被长来源头挤掉；极矮窗格下 `AskLayout::compute` 优先省略头部/标签以保底至少 1 行选项区；外部提问按 `Esc` 推 `Effect::CancelExternalAsk` 仅取消该外部 elicitation，不打断主 Agent 轮次。

#### 4.12.3 后台页可见性与 `wait` 超时冻结

1. **主对话页与 `TaskTab::External` 页就地弹出**：
   - 在主对话页（`lx.task.is_none()`）底部直接弹出审批 / 提问面板（优先级保持 `approvals > ask`，两者并存时 `ask` 不渲染硬件光标）；
   - 当用户停留在 `TaskTab::External` 观看外部详情时，审批 / 提问面板同样在底部就地接管渲染与全部键鼠/粘贴/剪贴板/`PageUp`/`PageDown`/`Esc` 选区清理路由（弹出 `approval` 时同步屏蔽底部列表滚轮），上方继续保留外部详情流与滚动上下文，作答完成后自动恢复 External 列表；
   - 当用户停留在 `Processes` / `Agents` / `Btw` 等其它后台页签时，不抢占焦点与输入，仅发窗格内英文 toast 提醒（如 `opencode needs approval — press Esc or switch to External`）。
2. **`wait` 超时暂停与状态标记**：
   - 外部实例有挂起审批或提问时，在 `ExternalAgentRunView.waiting_interaction` 标记等待态（External 列表状态列显示黄色 `waiting` + 静态警告方块）；
   - `PendingExternalWait` 监听 `interaction_paused: watch::Receiver<bool>`：只要被等待的任一外部实例处于等待人工审批/回答态，即暂停消耗 `timeout_ms` 倒计时预算，结算或发送端关闭后立即重算继续计时；
   - 实例被 `^d` / `close` / `/new` / `/resume` / 切会话 / 关窗格中止时，立即对其所有挂起审批回复 `Cancelled`、所有挂起 elicitation 回复 `cancel` 并从 UI 队列（含 `ask_queue`）摘除，`pending_spawns`/`pending_resumes` 按 `(PaneId, session_id)` 隔离清理，绝不留孤儿弹窗。

---

## 5. 测试与验证策略

严格遵循 `docs/standards/code-writing-standards.md` 的测试分层与文件行数规范（单测试文件 ≤ 1500 行，严格镜像生产模块目录）：

1. **协议与工具单测（无外部二进制依赖，全内存/假子进程）**：
   - `src/chat/hybrid/tests.rs`：`hybrid_agent` Schema 严格性（`additionalProperties: false`、`required`、全英文描述）、`parse_hybrid_op` 全 8 个 action 正反用例、适配器探测 `discover_catalog_with` 注入 mock PATH、`ToolSurface::Main` 仍精确保持 18 工具而 `ToolSurface::HybridMain` 为 19 工具；
   - `src/chat/hybrid/acp/tests.rs` & `tests/elicitation.rs`：用跨平台轻量 mock stdio 脚本验证 `initialize`（含 `elicitation: { form, url }`）→ `session/new` → `session/prompt` 流式 `session/update` → `session/request_permission`（v1/v2）→ `elicitation/create`（Form 可空类型/可选字段/重名标签/`<key>_custom`、URL 安全校验含拒绝 `@` userinfo/非法 IPv6/越界端口）→ `elicitation/complete` → `session/cancel` → `session/close` → 异常卡死强杀进程组清理。
2. **DB 迁移与持久化单测**：
   - `src/db/chat/hybrid/tests.rs` & `src/db/service/resume_tests.rs`：`SCHEMA_VERSION == 40`、v38→v39→v40 升级幂等性与旧库回填、`agent_external_run` CRUD、`recover_stale_external_runs` 崩溃恢复、删除父会话 `ON DELETE CASCADE` 联级清理、`/resume` `entry_mode` 持久化/继承与自动切换。
3. **状态机与事件循环集成单测**：
   - `src/app/state/lx/ask/tests.rs`、`src/app/update/chat/tests/{approval,ask,hybrid,session}.rs`、`src/app/update/selection/tests.rs`、`src/event/tests/focus_and_paste/lx_copy.rs`：外部权限/URL 快捷键守卫、Ask FIFO 队列与可选字段/0 选项自由文本、首页 `Tab` 守卫、`TaskPage::is_at_bottom` 过滤下标、`TaskTab::External` 粘贴/剪贴板/翻页/`Esc` 优先级、会话切换清理 `ask_queue`；
   - `src/event/chat/hybrid/tests/`（`permissions.rs`、`elicitation.rs`、`model.rs`、`lifecycle.rs`）：权限三档模式与原生选项回传、非运行态在途请求拦截、Form/URL Elicitation 全链路、`elicitation/complete` 清理、窗格隔离取消、`wait` 超时冻结与跨重启 `resume`。
4. **UI 渲染单测**：
   - `src/ui/main_content/lx/history/tool/hybrid/tests.rs`、`src/ui/main_content/lx/task/tests/external_list.rs`、`src/ui/main_content/lx/tests/external_popup.rs`、`src/ui/main_content/lx/history_hit/tests.rs`、`src/ui/widgets/command_panel/tests.rs`：`hybrid_agent` 卡片对齐 `subagent`、`TaskTab::External` 列表 `waiting` 态与 `^d` 停止、代码块 `[❐]` 复制命中、External 就地弹窗渲染/极矮高度/长来源头 `1/N`/控制字符净化与尾部裁剪、窄窗格 `Inline` 双标签让位。
5. **真实 OpenCode ACP 端到端冒烟验证**：
   - 运行 `#[ignore]` 真实集成测试 `real_opencode_acp_smoke` 驱动本机 `opencode acp` 执行 `initialize`（含 `elicitation: { form, url }`）→ `session/new` → `session/close` 与退出码 0 / 零残留进程校验；
   - 门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响测试套件与最终合并前全量 `cargo test`。

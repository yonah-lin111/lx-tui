# lx Agent 运行时 Hook 系统详细设计

> 参考实现：`/Users/yonah/projects/agent/codex-main`（`codex-rs/hooks/`、`codex-rs/core/src/hook_runtime.rs`、`codex-rs/tui/src/history_cell/hook_cell.rs`、`codex-rs/tui/src/bottom_pane/hooks_browser*.rs`、`codex-rs/tui/src/startup_hooks_review.rs`）。
> 目标代码库：`lx-tui`（主落点涵盖 `src/config/hooks/`、`src/chat/hooks/`、`src/chat/agent_loop/`、`src/db/`、`src/app/`、`src/ui/main_content/lx/`、`src/event/`、`src/chat/agent/exec/`、`src/settings/service/`、`assets/`）。
> 依赖约束：全部复用 `Cargo.toml` 既有依赖（`tokio`、`futures`、`serde`、`serde_json`、`regex`、`sha2`、`rusqlite`、`rmcp`、`libc`/`windows-sys`），**零新增第三方 crate**。

---

## 1. 目标、范围与已确认决策

经过 10 轮需求边界确认，以下 10 项核心决策已锁定：

| # | 决策维度 | 已确认方案 |
|---|---|---|
| 1 | 生命周期事件集 | **全量 14 个事件**：`SessionStart`、`SessionEnd`、`UserPromptSubmit`、`PreToolUse`、`PostToolUse`、`PermissionRequest`、`PreCompact`、`PostCompact`、`SubagentStart`、`SubagentStop`、`Stop`、`Interrupt`、`PreModelRequest`、`PostModelRequest` |
| 2 | Handler 类型与模式 | **全量 4 种**：`command`（同步 + `async: true`）、`mcp_tool`（同步 + `async: true`）、`prompt`（单次无工具 LLM 判别）、`agent`（只读子审查员） |
| 3 | `prompt` / `agent` 边界 | 默认复用当前会话模型（支持单条配 `model: "provider/model"` 覆盖）；`prompt` 无工具结构化 JSON 返回 `{"ok": bool, "reason": "..."}`；`agent` 固定只读 `ToolSurface::Explorer`（`read`/`search`/`curr_time`）、默认上限 **10 步 / 60s**；**严禁递归触发 Hook（递归深度 = 0）** |
| 4 | 配置文件层级 | 三层叠加（低→高全部收集）：① 用户全局 `~/.lx-t[-dev]/config/hooks.json`；② 项目本机 `~/.lx-t[-dev]/config/hooks/projects/<scope>.json`；③ 仓库共享 `<repo>/.lx/hooks.json`（linked worktree 归位到仓库主 checkout 根）。每条 Hook 的启停与信任哈希独立存于 `~/.lx-t[-dev]/config/hooks_state.json`，不污染仓库 |
| 5 | 安全信任与沙箱边界 | 用户级与项目本机级默认信任；仓库 `<repo>/.lx/hooks.json` 逐条计算规范化内容 SHA-256 哈希，首次出现（`Untrusted`）或变更（`Modified`）时默认拒绝执行，必须经用户审查批准写入 `hooks_state.json` 后生效；已信任 Hook 在**宿主环境执行（不套 Agent 沙箱）** |
| 6 | 运行入口覆盖 | **主 `lx` TUI（含独立 `--lx` 窗口）+ 子 Agent（`spawn_agent`）+ 无头 `lx-tui exec`** 全接入；明确跳过 `/btw` 与 AI Web（DeepSeek/Gemini/Grok） |
| 7 | TUI 展示与持久化 | 底部 `chat_bar` 显示 `statusMessage`；防闪烁降噪（`<300ms` 静默成功不显示、`>=300ms` 显示呼吸态 `◇`、静默成功最短保留 600ms 后退场不留卡）；出现 `Blocked`/`Stopped`/`Failed`/非空 `systemMessage`/反馈时以 `SystemCard`（`◆`）留在时间线并**写入 SQLite 持久化（新增迁移 v42：`agent_hook_event`）**；`additionalContext` 与 `Stop` 续写指令同表落库以支持 `/resume` 精确上下文回放 |
| 8 | 管理与热重载入口 | TUI `/hooks` 命令面板 + 仓库未信任 Hook 居中审查弹窗（`Overlay::HookReview`）+ Web 设置页 `Hooks` 标签页（`assets/settings_hooks.js` + `/api/hooks*`）+ 接入 `DiskConfigWatcher` 热重载；暂不做无头 CLI `lx-tui hook` 子命令 |
| 9 | 工具名 Matcher 与改写 | payload 的 `tool_name` 始终使用 `lx-tui` 真实工具名（19 个内置工具 + `mcp__*`）；matcher 兼容 Claude/Codex 别名（`Bash`→`exec_command`、`Edit`→`edit`、`Write`→`write`、`Read`→`read`、`Grep`→`search`、`Agent`→`spawn_agent`）；`PreToolUse` 支持 `permissionDecision: "allow"` + `updatedInput` 改写参数，改写后强制重走参数白名单 + 读后版本 + 沙箱校验链 |
| 10 | 容错与防死循环护栏 | 默认 `onFailure: "continue"`（fail-open），支持单条同步 Hook 显式配置 `onFailure: "block"`（fail-closed）；`Stop`/`SubagentStop` 传入 `stop_hook_active: bool` 并设单轮**连续拦截续写硬上限 5 次**；`PreModelRequest` 支持 `continue: false` 拦截模型采样与 `systemMessage`，`PostModelRequest` 为观测统计与 `systemMessage`（不引入 Codex 私有计费字段） |

### 本次明确不做

- 不自动扫描或导入 `.codex/hooks.json`、`.claude/settings.json` 或 `~/.lx`（遵循 `AGENTS.md` 数据根隔离规范）。
- 不新增 `lx-tui hook` 无头 CLI 子命令。
- 不为 `/btw` 和 AI Web 会话触发 Hook。
- 不在 `ui/` 渲染层执行任何 IO 或状态变更。
- 不在生产代码中使用 `unwrap()` / `expect()`，不在核心模块使用裸 `#[cfg(target_os)]`。

---

## 2. 总体架构与模块依赖

严格遵守 `docs/standards/project-directory-structure.md` 的依赖方向与单文件 ≤ 1000 行（拆分后 ~500 行）上限：

```text
src/
  platform/
    hook_process.rs              # OS 专属：子进程进程组创建 / Windows JobObject / 整树强杀（#[cfg] 门控）
  config/
    hooks/
      mod.rs                     # 公共导出、事件名常量、文件路径解析（user / project_local / repo / state）
      schema.rs                  # hooks.json & hooks_state.json Serde 模型、校验与规范化哈希（SHA-256）
      discovery.rs               # 三层配置发现、去重、信任判定、HookListEntry & ConfiguredHook 生成
      tests.rs                   # 单元测试（发现优先级、哈希稳定性、非法配置容错、worktree 归位）
  db/
    migration.rs                 # 新增 v42：建表 agent_hook_event（SCHEMA_VERSION: 41 -> 42）
    migration/schema/recent.rs   # SCHEMA_V42_HOOK_EVENT 常量
    chat/
      mod.rs                     # next_session_sequence() 并入 agent_hook_event
      hooks.rs                   # HookEventRecord CRUD：insert / load_for_session / delete_from_sequence
      rewind.rs                  # commit_rewind() 同步清理 sequence >= target 的 agent_hook_event
    service/
      chat.rs                    # Persistence::record_hook_event / load_hook_events
      chat_load.rs               # load_chat_session_into_pane() 加载 hook_events 并回投
  chat/
    hooks/
      mod.rs                     # HooksEngine、HookRunSummary、HookRunStatus、HookOutputEntry、HookContextPayload
      matcher.rs                 # HookMatcher（All / Exact / Regex）+ tool_aliases（lx 原生名 + Codex/Claude 别名）
      protocol.rs                # 14 事件 stdin 输入结构 + stdout 输出 wire 结构（deny_unknown_fields）
      output_parser.rs           # 退出码（0/2/other）+ JSON / 纯文本解析 + 校验语义
      output_spill.rs            # 超 2500 token 落盘到临时目录 + head/tail 截断预览
      dispatcher.rs              # 并发同步调度（FuturesUnordered）+ 有界异步池（Semaphore(8)+JoinSet）+ 取消
      command_runner.rs          # shell 命令执行（并行 stdin 写入 + stdout/stderr drain + 超时 + 进程树清理）
      mcp_runner.rs              # `${a.b}` 模板展开 + McpManager::call_tool 适配
      llm_runner.rs              # `prompt` 单次结构化判别 + `agent` 只读 Explorer（≤10 步/60s，recursion=0）
      events/
        mod.rs                   # 公共 helper（run_id、on_failure、spill 折算）
        session.rs               # SessionStart / SubagentStart / SessionEnd
        user_prompt.rs           # UserPromptSubmit
        tool.rs                  # PreToolUse / PostToolUse / PermissionRequest
        compact.rs               # PreCompact / PostCompact
        stop.rs                  # Stop / SubagentStop / Interrupt
        model_request.rs         # PreModelRequest / PostModelRequest
      tests/                     # 按场景拆分的引擎单测（matcher/parser/command/mcp/llm/events/spill）
    agent_loop/
      mod.rs                     # 接入 PreModelRequest/PostModelRequest/PreToolUse/PostToolUse/Stop/Interrupt
      sandbox_decision.rs        # 审批弹窗前先走 PermissionRequest Hook
      auto_compact.rs            # 子 Agent 自动压缩前后接入 PreCompact/PostCompact
    context/
      mod.rs                     # AssemblyInput 纳入 hook_contexts（按 sequence 注入 <hook-context>）
    agent/exec/
      events.rs                  # 新增 ThreadEvent::HookStarted / HookCompleted（JSONL）
      processor.rs               # ExecEventProcessor 新增 on_hook_started / on_hook_completed
      runner.rs                  # 无头模式构建 HooksEngine 并驱动全部事件与生命周期
  app/
    state/lx/
      hooks.rs                   # LxHooksState（运行中实时状态机 + 持久化 HookEventView + 折叠集合）
      slash.rs                   # 新增 SlashCommand::Hooks 与 SlashPanel::Hooks(Box<HooksPanel>)
      chat/cards.rs              # 新增 CardTarget::HookEvent { event_id: String }
    overlay.rs                   # 新增 OverlayKind::HookReview / Overlay::HookReview(HookReviewDialog)
    actions.rs / effects.rs      # 新增 Hook 相关 Effect（ReloadHooks / SaveHookState / TrustRepoHooks 等）
    update/chat/
      hooks.rs                   # Hook 实时状态机（300ms reveal / 600ms linger）、/hooks 面板交互、信任审批
  ui/
    text.rs                      # 全部英文文案常量（LX_HOOK_*）
    main_content/lx/
      history/
        hook_event.rs            # 复用 SystemCard 排版 Hook 运行中/终态卡片（◇ / ◆ + 可折叠树体）
        timeline.rs / source.rs  # TimelineEntry::HookEvent 与 HistorySource.hook_events 接入六路归并
        cards.rs / snapshot.rs   # CardKind::HookEvent + 缓存块绘制
      history_hit.rs             # CardKind::HookEvent -> CardTarget::HookEvent 映射
      chat_bar.rs                # 优先展示同步 Hook 的 statusMessage
      slash.rs                   # SlashPanel::Hooks（事件列表 / Handler 明细两页切换渲染）
    overlay/hook_review.rs       # 仓库未信任/已修改 Hook 居中审查弹窗渲染（复用 modal 组件）
  event/
    config_reload/mod.rs         # DiskConfigWatcher 监控 hooks.json / hooks/projects/<scope>.json / .lx/hooks.json / hooks_state.json
    chat/
      hooks.rs                   # EventHooksRuntime：持有每工作区 HooksEngine、异步结果 drain、驱动各事件与回投 AppEvent
      mod.rs / host.rs / stream_start.rs / compact.rs / approval.rs / subagent/
                                 # 在真实事件节点接线（会话启动/关闭、提交前、审批前、压缩前后、子 Agent 启停、轮次中断）
  settings/
    service.rs                   # 新增 SettingsEvent::HooksChanged
    service/hooks.rs             # GET/PUT /api/hooks、POST /api/hooks/trust、POST /api/hooks/toggle、POST /api/hooks/validate
    service/handlers.rs / page.rs# 注册 /api/hooks 路由与 /settings_hooks.js 静态资源
assets/
  web.html                       # 侧栏新增 Hooks tab + <section id="view-hooks"> + <script src="/settings_hooks.js">
  settings.js                    # TAB_KEYS 加 'hooks' + showTab 懒加载 + dirty dot
  settings_hooks.js              # Hooks 视图完整逻辑（三层分组、表单编辑、信任审批、启停、正则即时校验）
  i18n_dict.js                   # Hooks 视图中文翻译字典
```

### 依赖方向核查（无环、零越界）

```text
platform (仅 OS API)
   ▲
config::hooks (std + serde + sha2 + platform)
   ▲
db::chat::hooks (rusqlite + std)
   ▲
chat::hooks (config::hooks + db 记录类型 + chat::client + chat::agent_loop(仅 Explorer 只读执行器) + mcp::McpManager + platform + regex + tokio + futures)
   ▲
app (config::hooks + db 记录类型 + chat::hooks 纯数据摘要类型；绝不碰 ui/event/IO)
   ▲
ui (只读 &AppState；绝不碰 IO/状态修改)
   ▲
event (装配 HooksEngine、管理异步通道、调用 Persistence、更新 AppState)
settings::service::hooks (仅依赖 config::hooks + SettingsEvent)
```

> **防循环依赖关键点**：`chat::hooks::llm_runner` 执行 `agent` 型 Hook 时，不能与 `chat::agent_loop` 产生互相调用循环。通过定义一个轻量的 `HookLlmRunner` trait（位于 `src/chat/hooks/llm_runner.rs`），由 `event/chat/hooks.rs` 与 `chat/agent/exec/runner.rs` 在装配 `HooksEngine` 时注入具体实现（内部复用 `chat::client::run_stream_with_log` 与 `run_agent_turn` 且固定传入 `hooks: None`、`ToolSurface::Explorer`、`max_steps = 10`）。这样 `chat::hooks` 与 `chat::agent_loop` 之间是单向清晰依赖，测试中也可以直接注入 Mock `HookLlmRunner` 零网络单测！

---

## 3. 配置模型、发现层级与哈希信任机制

### 3.1 配置文件路径（`src/config/hooks/mod.rs`）

与 `src/config/mcp.rs`（`user_mcp_path` / `project_mcp_path`）完全一致的数据根规范：

| 层级（`HookSource`） | 文件路径 | 默认信任 | 可写入口 |
|---|---|---|---|
| `User` | `<user_data_root>/config/hooks.json`（即 `~/.lx-t[-dev]/config/hooks.json`） | `Trusted` | Web 设置页 / 手动编辑 |
| `ProjectLocal` | `<user_data_root>/config/hooks/projects/<scope>.json`（`scope_dir_name(repo_root)`） | `Trusted` | Web 设置页 / 手动编辑 |
| `Repo` | `<repo_root>/.lx/hooks.json`（worktree 通过 `git` 解析到主 checkout 根） | **需逐条哈希审查**（`Untrusted` / `Modified`） | 仓库源码管理（Web 设置页仅只读展示 + 审批/启停，不修改仓库文件） |
| 状态存储 | `<user_data_root>/config/hooks_state.json`（原子写，0600 权限） | — | TUI `/hooks`、审查弹窗、Web 设置页 |

### 3.2 `hooks.json` Schema（完全兼容 Codex / Claude 结构）

```json
{
  "description": "Project quality & security guardrails",
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash|exec_command",
        "hooks": [
          {
            "type": "command",
            "command": "python3 .lx/scripts/guard_cmd.py",
            "commandWindows": "py -3 .lx\\scripts\\guard_cmd.py",
            "timeout": 15,
            "async": false,
            "statusMessage": "Checking command safety...",
            "onFailure": "block",
            "additionalContextLimit": 2500
          }
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          {
            "type": "agent",
            "prompt": "Verify tests were run and no debug code remains. Reply JSON {\"ok\": bool, \"reason\": string}.",
            "model": "openai/gpt-4.1-mini",
            "timeout": 60,
            "maxSteps": 10,
            "statusMessage": "Reviewing changes before finishing..."
          },
          {
            "type": "mcp_tool",
            "server": "feishu",
            "tool": "send_message",
            "input": { "text": "Task finished in ${cwd}: ${last_assistant_message}" },
            "async": true,
            "timeout": 20
          }
        ]
      }
    ],
    "UserPromptSubmit": [
      {
        "hooks": [
          {
            "type": "prompt",
            "prompt": "Check whether the prompt accidentally leaks secrets or asks for destructive production commands. Return JSON {\"ok\": bool, \"reason\": string}.",
            "timeout": 15
          }
        ]
      }
    ]
  }
}
```

### 3.3 核心 Rust 配置类型（`src/config/hooks/schema.rs`）

```rust
use std::collections::BTreeMap;
use std::path::PathBuf;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 全部 14 个 Hook 生命周期事件（PascalCase 对应 hooks.json 键名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HookEventName {
    SessionStart,
    SessionEnd,
    UserPromptSubmit,
    PreToolUse,
    PermissionRequest,
    PostToolUse,
    PreCompact,
    PostCompact,
    SubagentStart,
    SubagentStop,
    Stop,
    Interrupt,
    PreModelRequest,
    PostModelRequest,
}

impl HookEventName {
    pub const ALL: [Self; 14] = [
        Self::SessionStart,
        Self::SessionEnd,
        Self::UserPromptSubmit,
        Self::PreToolUse,
        Self::PermissionRequest,
        Self::PostToolUse,
        Self::PreCompact,
        Self::PostCompact,
        Self::SubagentStart,
        Self::SubagentStop,
        Self::Stop,
        Self::Interrupt,
        Self::PreModelRequest,
        Self::PostModelRequest,
    ];

    /// 9 个支持 matcher 的事件（其余 5 个忽略 matcher 并产生发现期警告）。
    pub fn supports_matcher(self) -> bool {
        matches!(
            self,
            Self::PreToolUse
                | Self::PermissionRequest
                | Self::PostToolUse
                | Self::PreCompact
                | Self::PostCompact
                | Self::SessionStart
                | Self::SessionEnd
                | Self::SubagentStart
                | Self::SubagentStop
        )
    }

    /// 持久化 key 与日志用的稳定 snake_case 标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::SessionEnd => "session_end",
            Self::UserPromptSubmit => "user_prompt_submit",
            Self::PreToolUse => "pre_tool_use",
            Self::PermissionRequest => "permission_request",
            Self::PostToolUse => "post_tool_use",
            Self::PreCompact => "pre_compact",
            Self::PostCompact => "post_compact",
            Self::SubagentStart => "subagent_start",
            Self::SubagentStop => "subagent_stop",
            Self::Stop => "stop",
            Self::Interrupt => "interrupt",
            Self::PreModelRequest => "pre_model_request",
            Self::PostModelRequest => "post_model_request",
        }
    }

    /// JSON/UI 展示用的 PascalCase 名称。
    pub fn pascal_name(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::SessionEnd => "SessionEnd",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PermissionRequest => "PermissionRequest",
            Self::PostToolUse => "PostToolUse",
            Self::PreCompact => "PreCompact",
            Self::PostCompact => "PostCompact",
            Self::SubagentStart => "SubagentStart",
            Self::SubagentStop => "SubagentStop",
            Self::Stop => "Stop",
            Self::Interrupt => "Interrupt",
            Self::PreModelRequest => "PreModelRequest",
            Self::PostModelRequest => "PostModelRequest",
        }
    }
}

/// hooks.json 顶层结构（严格拒绝未知字段，与 Codex HooksFile 一致）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<PathBuf>,
    #[serde(default)]
    pub hooks: HookEventsConfig,
}

/// 14 个事件的 MatcherGroup 列表。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct HookEventsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_start: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_end: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_prompt_submit: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_tool_use: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_request: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_tool_use: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_compact: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_compact: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagent_start: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagent_stop: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interrupt: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_model_request: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_model_request: Vec<MatcherGroup>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatcherGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(default)]
    pub hooks: Vec<HookHandlerConfig>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookFailurePolicy {
    #[default]
    Continue,
    Block,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookHandlerConfig {
    Command {
        command: String,
        #[serde(default, rename = "commandWindows", alias = "command_windows", skip_serializing_if = "Option::is_none")]
        command_windows: Option<String>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "async")]
        is_async: bool,
        #[serde(default, rename = "statusMessage", skip_serializing_if = "Option::is_none")]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
        #[serde(default, rename = "additionalContextLimit", skip_serializing_if = "Option::is_none")]
        additional_context_limit: Option<usize>,
    },
    McpTool {
        server: String,
        tool: String,
        #[serde(default)]
        input: Map<String, Value>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "async")]
        is_async: bool,
        #[serde(default, rename = "statusMessage", skip_serializing_if = "Option::is_none")]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
        #[serde(default, rename = "additionalContextLimit", skip_serializing_if = "Option::is_none")]
        additional_context_limit: Option<usize>,
    },
    Prompt {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "statusMessage", skip_serializing_if = "Option::is_none")]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
    },
    Agent {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "maxSteps", skip_serializing_if = "Option::is_none")]
        max_steps: Option<usize>,
        #[serde(default, rename = "statusMessage", skip_serializing_if = "Option::is_none")]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
    },
}

/// 持久化在 `~/.lx-t[-dev]/config/hooks_state.json` 的用户启停与信任记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksStateFile {
    #[serde(default)]
    pub hooks: BTreeMap<String, HookEntryState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEntryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// 仓库级 Hook 的规范化内容 SHA-256 十六进制哈希。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_hash: Option<String>,
}
```

### 3.4 持久化 Key、规范化哈希与校验规则（`src/config/hooks/discovery.rs`）

1. **Hook 唯一持久化 Key**：
   - `user:<event_label>:<group_idx>:<handler_idx>`
   - `project:<scope>:<event_label>:<group_idx>:<handler_idx>`
   - `repo:<canonical_repo_root>:<event_label>:<group_idx>:<handler_idx>`
2. **规范化内容哈希（SHA-256，复用 `sha2::Sha256`）**：
   - 对 `NormalizedHookIdentity { event_label, matcher, handler_normalized }` 进行确定性 JSON 序列化（`BTreeMap` 键序保证跨运行一致）后取 SHA-256 hex。
   - **信任状态机（`HookTrustStatus`）**：
     - `HookSource::User | HookSource::ProjectLocal` → 恒为 `Trusted`（无需审查）。
     - `HookSource::Repo`：
       - `state.trusted_hash == Some(current_hash)` → `Trusted`；
       - `state.trusted_hash == Some(old_hash)` 且 `old_hash != current_hash` → `Modified`（拒绝执行，需重审）；
       - `state.trusted_hash == None` → `Untrusted`（拒绝执行，需首审）。
   - **运行态准入公式**：`runnable = enabled && trust_status == HookTrustStatus::Trusted`。
3. **发现期校验与降级规则（对齐 Codex）**：
   - **超时默认与上限**：
     - `SessionEnd` / `Interrupt`：默认 **1s**，clamp 到 `1..=3`（避免拖慢退出/中断）。
     - `Prompt`：默认 **30s**，clamp 到 `1..=120`。
     - `Agent`：默认 **60s**，clamp 到 `1..=300`；`max_steps` 默认 **10**，clamp 到 `1..=25`。
     - 其余事件的 `command` / `mcp_tool`：默认 **600s**，`max(1)`。
   - **`async` 规则**：`SessionEnd` / `Interrupt` 强制同步（配置 `async: true` 时记警告并转同步）；`Prompt` / `Agent` 不支持 `async`。
   - **`onFailure: "block"` 合法性**：对 `SessionEnd`、`PostModelRequest` 或 `async: true` 的 handler 配置 `onFailure: "block"` 时记录加载错误并跳过该条（`"onFailure:block requires a synchronous hook that supports blocking"`）。
   - **空字段拒绝**：空 `command`、空 `server`/`tool`、空 `prompt` 一律记加载错误并跳过，不中断其余合法 Hook 加载。
   - **非法正则**：`matcher` 编译 `Regex::new` 失败时记告警并跳过该 `MatcherGroup`。
   - **`additionalContextLimit`**：默认 **2500** tokens（`0` 表示关闭落盘），仅对支持 `additionalContext` 的事件生效（`SessionStart`/`SubagentStart`/`UserPromptSubmit`/`PreToolUse`/`PostToolUse`）；MCP 工具上限 clamp 到 `1..=10_000`。
   - **坏文件容错**：某一层 `hooks.json` 语法损坏时，不清空其它层、不阻断会话启动，将错误信息收入 `DiscoveryReport.warnings` 并在 `/hooks` 与 Web 设置页高亮告警。

---

## 4. 14 个事件的完整协议与触发点

### 4.1 公共 Stdin JSON 字段（所有事件共享，snake_case）

```json
{
  "session_id": "sess_01...",
  "turn_id": "turn_01...",
  "hook_event_name": "PreToolUse",
  "cwd": "/abs/path/to/checkout",
  "workspace_root": "/abs/path/to/repo",
  "model": "claude-sonnet-4-5",
  "provider": "anthropic",
  "permission_mode": "default",
  "agent_id": "sub_01...",
  "agent_type": "explorer"
}
```

- `agent_id`、`agent_type` 仅在子 Agent 上下文中出现（`#[serde(skip_serializing_if = "Option::is_none")]`）。
- `permission_mode` 由 `lx-tui` 当前 `SandboxMode` 映射：
  - `ReadOnly` → `"readOnly"`
  - `WorkspaceWrite` → `"default"`
  - `FullAccess` / `sandbox_allow_all == true` → `"bypassPermissions"`

### 4.2 14 事件全表：触发点、独有字段、Matcher 目标与输出控制语义

| # | 事件名 | `lx-tui` 精确触发点 | Stdin 独有字段 | Matcher 匹配对象 | 支持的控制输出 |
|---|---|---|---|---|---|
| 1 | `SessionStart` | `event/chat/stream_start.rs` 首次采样前（消费 `pending_session_start_source`）及 `exec/runner.rs` 会话启动后；来源含 `startup \| resume \| clear \| compact \| fork` | `source` | `source` | `continue: false` + `stopReason`、`additionalContext`、纯文本 stdout 当 `additionalContext`、`systemMessage` |
| 2 | `SessionEnd` | 切会话 / 关闭窗格 / `/new` / `/delete` / 应用退出 / `exec` 退出时（仅主会话，timeout 1..=3s） | `reason`（`"new"\|"switch"\|"delete"\|"close"\|"exit"\|"other"`） | `reason` | 仅观测 + `systemMessage`（不阻塞退出） |
| 3 | `UserPromptSubmit` | `event/chat/stream_start.rs`（用户输入入库后、首次模型请求前）与 `exec/mod.rs` | `prompt`（用户纯文本） | 无（忽略） | `decision: "block"` / `continue: false` / exit 2 → 拦截本轮执行并显示原因；`additionalContext` / 纯文本 stdout 注入本轮上下文 |
| 4 | `PreToolUse` | `chat/agent_loop/mod.rs` `begin_tool` 之后、沙箱/工具实际执行之前（含并行批次的每个调用前） | `tool_name`, `tool_input`, `tool_use_id` | `tool_name` + 别名 | `hookSpecificOutput.permissionDecision: "deny"` / legacy `decision: "block"` / exit 2 → 拦截工具执行（返回明确阻塞结果给模型）；`permissionDecision: "allow"` + `updatedInput` → 改写参数（重走校验链）；`additionalContext`；`systemMessage` |
| 5 | `PermissionRequest` | `chat/agent_loop/sandbox_decision.rs` 在 `approve()` 发 `ApproveSandbox` 弹窗**之前** | `tool_name`, `tool_input` | `tool_name` + 别名 | `hookSpecificOutput.decision.behavior: "allow"` → 自动放行（无需弹窗）；`"deny"` + `message` / exit 2 → 直接拒绝；无决定或非法输出 → fail-closed 退回正常用户审批弹窗 |
| 6 | `PostToolUse` | `chat/agent_loop/mod.rs` / `tool_batch.rs` 工具执行成功后、`commit_result` 写回模型前 | `tool_name`, `tool_input`, `tool_response`, `tool_use_id` | `tool_name` + 别名 | `decision: "block"` + `reason` / exit 2 → 以 `PostToolUseFeedback` 反馈给模型要求修正；`continue: false` → 中止本轮；`additionalContext` 注入下一采样步；`systemMessage` |
| 7 | `PreCompact` | `event/chat/compact.rs`（手动 `/compact`）与 `chat/agent_loop/auto_compact.rs`（子 Agent 自动压缩）前 | `trigger`（`"manual"\|"auto"`） | `trigger` | `continue: false` + `stopReason` → 取消本次压缩；`systemMessage` |
| 8 | `PostCompact` | `event/chat/compact.rs` 与 `auto_compact.rs` 检查点提交成功后 | `trigger`, `summary_chars` | `trigger` | 观测 + `systemMessage`（不回滚已提交检查点） |
| 9 | `SubagentStart` | `event/chat/subagent/launch.rs` 与 `exec/subagent/turn.rs` 子 Agent 首次启动前 | `agent_id`, `agent_type`, `task` | `agent_type` | `additionalContext`（注入子 Agent 上下文）、纯文本 stdout 当 `additionalContext`、`systemMessage`（忽略 `continue: false`） |
| 10 | `SubagentStop` | `chat/agent_loop/mod.rs` 子 Agent 无后续工具且准备 `Complete` 时 | `agent_id`, `agent_type`, `stop_hook_active`, `last_assistant_message` | `agent_type` | `decision: "block"` + `reason` / exit 2 → 注入续写提示并继续子 Agent 循环（受连续 5 次硬上限保护）；`continue: false` → 立即结束 |
| 11 | `Stop` | `chat/agent_loop/mod.rs` 主 Agent 无后续工具且无 pending steer、准备返回 `Complete` 时 | `stop_hook_active`, `last_assistant_message` | 无（忽略） | `decision: "block"` + `reason` / exit 2 → 注入续写提示并继续主循环（`stop_hook_active = true`，最多连续 5 次）；`continue: false` → 立即停止 |
| 12 | `Interrupt` | 用户按 Esc / 停止按钮 / `Ctrl+C` 取消在途轮次时（timeout 1..=3s，仅主会话） | 无额外字段 | 无（忽略） | 仅观测 + `systemMessage`（严格 JSON，非 JSON stdout 记 `Failed`） |
| 13 | `PreModelRequest` | `chat/agent_loop/mod.rs` 每次 `stream_one` 采样尝试前 & `compact.rs` 摘要请求前 | `request_id`, `attempt_number`, `kind`（`"sampling"\|"compaction"`） | 无（忽略） | `continue: false` + `stopReason` → 拦截本次模型请求并以 `Stopped` 结束本轮；`systemMessage` |
| 14 | `PostModelRequest` | 每次 `stream_one` 采样完成/失败/取消后（独立异步/同步收尾，被取消时以 `status: "cancelled"` 触发） | `request_id`, `attempt_number`, `kind`, `status`（`"completed"\|"failed"\|"cancelled"`）, `error`, `usage` | 无（忽略） | 纯观测统计 + `systemMessage`（不拦截已完成的模型响应） |

### 4.3 通用输出解析与退出码语义（`src/chat/hooks/output_parser.rs`）

完全对齐 `codex-main/codex-rs/hooks/src/engine/output_parser.rs`：

1. **退出码 `0`**：
   - `stdout.trim()` 为空 → `Completed`，无输出条目。
   - `stdout.trim()` 以 `{` 或 `[` 开头（`looks_like_json`）：
     - 必须是 JSON Object，且通过对应事件的 `#[serde(rename_all = "camelCase", deny_unknown_fields)]` 反序列化；
     - 解析失败或出现事件不支持的字段（如 `PreToolUse` 里带 `continue: false` / `permissionDecision: "ask"` / 无 `updatedInput` 的 `allow` / 空 `reason` 的 `block`）→ `HookRunStatus::Failed`，生成 `Error` 条目；若 `on_failure == Block`，则按该事件阻断语义降级拦截，否则 fail-open 放行。
   - 非 JSON 纯文本：
     - `SessionStart` / `SubagentStart` / `UserPromptSubmit` → trim 后作为 `additionalContext` 注入；
     - `Interrupt` → 记 `Failed`（`"Interrupt hook returned non-JSON stdout"`）；
     - 其余事件 → 忽略并记 `Completed`。
2. **退出码 `2`（仅同步 handler 生效）**：
   - 支持阻断的事件（`PreToolUse` / `PostToolUse` / `UserPromptSubmit` / `PermissionRequest` / `Stop` / `SubagentStop`）：
     - `stderr.trim()` 非空 → `HookRunStatus::Blocked`，`stderr` 作为 `block_reason` / `stop_reason` / `deny_message` / `continuation_prompt`；
     - `stderr.trim()` 为空 → `HookRunStatus::Failed`（`"hook exited with code 2 but did not write a reason to stderr"`）。
   - 其余事件 → 走非零失败分支。
3. **其它非零退出码 / 无退出码（信号终止） / 超时 / spawn 失败**：
   - 记 `HookRunStatus::Failed`，错误信息取 `stderr.trim()` 或 `"hook exited with code {code}"` / `"hook timed out after {sec}s"`；
   - 若该同步 handler 配置了 `onFailure: "block"`，触发事件级阻断（`should_block = true` 或 `should_stop = true`）。
4. **多 Hook 结果折叠顺序**：
   - 同事件内所有同步 handler 通过 `FuturesUnordered` **并发执行**，展示结果按 `configured_order` 稳定排序，控制结果按以下规则折叠：
     - `PreToolUse`：任一 `Blocked` 则拦截（取配置序首个 reason）；未拦截时 `updatedInput` 取**最后完成者**（`completion_order`）胜出；所有 `additionalContext` 按配置序合并；
     - `PermissionRequest`：**任意 `Deny` 立即胜出**；无 `Deny` 时取最后一个 `Allow`；
     - `Stop` / `SubagentStop`：任一 `should_stop` (`continue: false`) 立即停止；否则若任一 `Blocked`，收集全部 `continuation_fragments` 用 `\n\n` 拼接注入模型并继续循环；
     - `PostToolUse`：所有 `additionalContext` 合并，所有 `feedback_message` 拼接。

---

## 5. 四种 Handler 执行器与防死循环设计

### 5.1 工具名别名匹配器（`src/chat/hooks/matcher.rs`）

```rust
pub enum HookMatcher {
    All,
    Exact(Vec<String>),
    Regex(regex::Regex),
}

/// lx 原生工具名 → 兼容的 Claude/Codex 别名列表。
pub fn tool_matcher_candidates(canonical_name: &str) -> Vec<&str> {
    let mut names = vec![canonical_name];
    match canonical_name {
        "exec_command" => names.extend(["Bash", "shell"]),
        "edit" => names.extend(["Edit", "apply_patch"]),
        "write" => names.extend(["Write", "apply_patch"]),
        "read" => names.push("Read"),
        "search" => names.extend(["Grep", "Glob"]),
        "web_search" => names.push("WebSearch"),
        "spawn_agent" => names.push("Agent"),
        "update_plan" => names.push("TodoWrite"),
        _ => {}
    }
    names
}
```

- `matcher` 为 `None`、`""` 或 `"*"` → `HookMatcher::All`。
- 仅包含 `[A-Za-z0-9_|]` → `HookMatcher::Exact`（按 `|` 切分精确匹配，避免 `Write|Edit` 误伤前缀）。
- 含其它字符 → `HookMatcher::Regex`。
- 同一 handler 即使命中多个候选别名，**单次事件只执行一次**。

### 5.2 `command` 执行器（`src/chat/hooks/command_runner.rs` + `src/platform/hook_process.rs`）

- **Shell 解析**：Unix 取 `$SHELL`（回退 `/bin/sh`）+ `-lc <command>`；Windows 优先 `commandWindows` 否则 `command`，走 `%COMSPEC% /C` 或 PowerShell（封装在 `src/platform/hook_process.rs`，保持核心模块零 `#[cfg(target_os)]`）。
- **并发防死锁管道**：在同一个 `tokio::time::timeout(timeout_sec)` 预算内，通过 `tokio::try_join!` **并发执行** `stdin.write_all(input_json)`（容忍 `ErrorKind::BrokenPipe`）与 `stdout`/`stderr` 读取（单流上限 1 MiB 防 OOM）。
- **进程树清理（`HookProcessGuard`）**：Unix 以独立进程组/会话启动（`setsid` / `setpgid`），Drop 时调 `platform::terminate_process_group(pid, true)`；Windows 绑定 Job Object，Drop 时 `TerminateJobObject`；超时或轮次取消时彻底清理孙子进程，绝不留僵尸。
- **异步池**：`Semaphore::new(8)` + `JoinSet`（`MAX_CONCURRENT_ASYNC_HOOKS = 8`）；async hook 完成后只保留 `Context` / `Error` / `Warning`（丢弃 `Stop` / `Feedback`），投递至 `mpsc::UnboundedSender<AsyncHookCompletion>`，在下一个 turn/step 边界 drain 进历史与上下文；会话关闭时 `shutdown()` 关闭信号量并 `abort_all()`。

### 5.3 `mcp_tool` 执行器（`src/chat/hooks/mcp_runner.rs`）

- **模板替换**：递归遍历 `input: Map<String, Value>` 中的字符串：
  - 整串为 `"${a.b}"` → 保留 JSON 原始类型（如 object/number/bool）；
  - 嵌在文本中 `"File ${tool_input.path} changed"` → 字符串插值；
  - 缺失路径直接返回 `Failed("hook input placeholder `${...}` was not found")`。
- **调用复用**：通过 `crate::mcp::global_manager().call_tool(&snapshot, session_id, &qualified, Value::Object(resolved), cancel)`（qualified = `mcp__<server>__<tool>`）在 `timeout` 内执行。
- **结果映射**：提取所有 `text` content 拼接为 `stdout`；若 `McpCallOutcome::Failure` 或 `is_error == true` → 记 `Failed`。

### 5.4 `prompt` & `agent` 执行器（`src/chat/hooks/llm_runner.rs`）

```rust
/// prompt / agent Hook 统一返回的结构化判定契约（英文提示词固定约束模型输出）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmHookVerdict {
    pub ok: bool,
    #[serde(default)]
    pub reason: Option<String>,
}
```

- **模型解析**：若 handler 指定 `model: "provider/model"`（可选 `@variant`），通过 `ModelsSnapshot::resolve` 解析；否则复用当前会话的 `FrozenModel`。若模型不可用，返回 `Failed("hook model not found")` 并按 `onFailure` 处理。
- **`prompt` 执行器**：
  - 组装无工具的 `ChatRequest`（系统提示英文：说明正在作为 `lx` 生命周期 Hook 评审员，严格输出单行 JSON `{"ok": true}` 或 `{"ok": false, "reason": "..."}`，不输出 Markdown 围栏；用户消息附带用户配置的 `prompt` + 序列化后的事件 stdin JSON）。
  - 直接调用 `chat::client::run_stream_with_log`（不落库、不进主会话历史），套用 `timeout_sec`（默认 30s）与轮次取消信号。
- **`agent` 执行器**：
  - 复用 `chat::agent_loop::run_agent_turn`，强制注入：
    - `ToolSurface::Explorer`（仅 `read`、`search`、`curr_time`，零写入/零 shell/零子代理）；
    - 无落库内存 `NoopHookAgentHost`；
    - 硬限制：`max_steps`（默认 10，最大 25）+ `timeout_sec`（默认 60s，最大 300s）；
    - **`hooks: None`（防递归深度 = 0）**：内部工具调用与模型采样**绝对不再触发任何 Hook**。
  - 取最后一条 assistant 文本解析 `LlmHookVerdict`（容忍首尾空白或单一 ```json 围栏剥离）。
- **判定到事件语义映射**：
  - `ok == true` → `Completed`（若 `reason` 非空则记录 `Warning`/`systemMessage`）；
  - `ok == false` → 对支持拦截的事件（`PreToolUse`/`PostToolUse`/`UserPromptSubmit`/`PermissionRequest`/`Stop`/`SubagentStop`/`PreCompact`/`PreModelRequest`）等价于 `Blocked` / `Stopped`（`reason` 缺省兜底 `"Blocked by LLM hook"`）；其余事件记 `Warning`。

### 5.5 超长输出落盘（`src/chat/hooks/output_spill.rs`）

- 阈值：`additionalContextLimit`（默认 `2500` tokens ≈ `10_000` chars；`0` 关闭）。
- 超限时将完整文本原子写入 `<temp_dir>/lx-hook-outputs/<session_id>/<uuid>.txt`，回传给模型的正文替换为 head/tail 截断预览 + `"\n\nFull hook output saved to: <path>"`。
- 应用于 `additionalContext`、`PostToolUse.feedback_message`、`Stop.continuation_fragments`。

---

## 6. 数据库持久化设计（Migration v42）

基于实际代码核查：`SCHEMA_VERSION` 当前为 **41**，系统卡片全部采用独立表并共享 `next_session_sequence()`（`src/db/chat/mod.rs:976-986`），**不修改/不重建 `agent_message`**。

### 6.1 `SCHEMA_V42_HOOK_EVENT`（`src/db/migration/schema/recent.rs`）

```sql
CREATE TABLE IF NOT EXISTS agent_hook_event (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id       TEXT NOT NULL UNIQUE,
    session_id        TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence          INTEGER NOT NULL CHECK (sequence >= 0),
    event_name        TEXT NOT NULL,
    handler_type      TEXT NOT NULL CHECK (handler_type IN ('command','mcp_tool','prompt','agent')),
    source            TEXT NOT NULL CHECK (source IN ('user','project_local','repo')),
    source_label      TEXT NOT NULL,
    status            TEXT NOT NULL CHECK (status IN ('completed','failed','blocked','stopped')),
    status_message    TEXT,
    summary_text      TEXT NOT NULL DEFAULT '',
    entries_json      TEXT NOT NULL DEFAULT '[]',
    injected_context  TEXT,
    visible           INTEGER NOT NULL DEFAULT 1 CHECK (visible IN (0, 1)),
    duration_ms       INTEGER NOT NULL DEFAULT 0 CHECK (duration_ms >= 0),
    created_at_ms     INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);

CREATE INDEX IF NOT EXISTS idx_agent_hook_event_session_seq
    ON agent_hook_event(session_id, sequence);
```

### 6.2 关键落库与联动点

1. **迁移升级（`src/db/migration.rs`）**：
   - `SCHEMA_VERSION` 由 `41` 递增为 **`42`**。
   - 在 `migrate()` 尾部追加 `if version < 42 { self.migrate_v42_hook_event()?; }`，事务内执行 `SCHEMA_V42_HOOK_EVENT` 并推进 `PRAGMA user_version = 42`（严禁整表重建，纯增量建表零数据风险）。
2. **统一时间线编号（`src/db/chat/mod.rs:976`）**：
   - `next_session_sequence()` 的 `UNION ALL` 并入 `SELECT MAX(sequence) FROM agent_hook_event WHERE session_id = ?1`。
3. **落库时机（降噪规则与上下文持久化合一）**：
   - 静默成功且无 `injected_context` → **不写库**（零磁盘噪音）；
   - 满足展示留卡条件（`status != Completed` 或存在非 `Context` 条目如 `Warning`/`Error`/`Feedback`/`Stop`）→ 写库且 `visible = 1`；
   - 静默成功但产出 `additionalContext`（如 `SessionStart`/`UserPromptSubmit`/`PreToolUse`/`PostToolUse`）→ 写库且 `visible = 0`, `injected_context = Some(...)`，保证 `/resume` 重载上下文时模型仍能看到已注入背景而不污染 UI 历史区。
4. **Rewind 同步清理（`src/db/chat/rewind.rs`）**：
   - `commit_rewind()` 同事务增加 `DELETE FROM agent_hook_event WHERE session_id = ?1 AND sequence >= ?2`，回滚时自动撤销后续 Hook 卡片与上下文注入。
5. **上下文装配（`src/chat/context/mod.rs`）**：
   - `AssemblyInput` 新增 `hook_contexts: Vec<HookContextRecord>`（由 `visible` 无关、凡 `injected_context.is_some()` 者按 `sequence` 提供）。
   - 与 `switches.rs`（`model_switches`/`permission_switches`）走同一 `sequence` 插入机制：用 `<hook-context event="...">...</hook-context>`（XML 元字符转义）作为 `ModelItem::UserText` 注入对应轮次之前，并计入 token 预算。
6. **会话加载（`src/db/service/chat_load.rs`）**：
   - `load_chat_session_into_pane()` 在同一次 `with_db` 内批量调用 `db.load_hook_events(&workspace, &session_id)`，通过 `update::set_hook_events(state, pane, records)` 回投到 `pane.lx.hooks`。

---

## 7. Agent Loop、Event 与 `lx-tui exec` 集成

### 7.1 `AgentHostRequest` 扩展（`src/chat/agent_loop/mod.rs`）

为保持 `agent_loop` 纯净且主 TUI、子 Agent、`lx-tui exec` 三者共用同一套 Hook 触发点，在 `AgentHost` trait 上新增轻量钩子回调（默认 no-op，确保 `/btw`、现有测试零破坏）：

```rust
pub enum AgentHostRequest {
    // ... 既有变体 ...
    /// 触发同步/异步 Hook 事件并等待控制结果（`None` 表示无 Hook 引擎或跳过）。
    RunHook {
        request: crate::chat::hooks::HookDispatchRequest,
        reply: oneshot::Sender<crate::chat::hooks::HookDispatchResponse>,
    },
    /// 在采样/步边界拉取已完成的异步 Hook 上下文（非阻塞）。
    DrainAsyncHooks {
        reply: oneshot::Sender<Vec<crate::chat::hooks::HookContextPayload>>,
    },
}
```

### 7.2 `run_agent_turn` 精确插桩流（`src/chat/agent_loop/mod.rs`）

```text
run_agent_turn 启动
  │
  ├── [loop 顶部]
  │   ├── 1. 取消检查 -> 若取消：若主会话触发 Interrupt Hook -> 返回 Interrupted
  │   ├── 2. drain_async_hooks() -> 将异步 Hook 的 additionalContext 推入 context
  │   ├── 3. user_shell_updates()
  │   ├── 4. maybe_auto_compact() -> 压缩前 PreCompact（Stopped 则跳过），压缩后 PostCompact
  │   ├── 5. steer 注入
  │   ├── 6. PreModelRequest Hook -> 若 should_stop：返回 TurnSummary::interrupted/stopped
  │   ├── 7. stream_one(request, cancel)
  │   └── 8. PostModelRequest Hook（传 status / error / usage；若取消则异步/短超时触发）
  │
  ├── [无工具调用且无 pending steer]
  │   ├── 9. 触发 Stop（主）或 SubagentStop（子）Hook（带 stop_hook_active & last_assistant_message）
  │   │   ├── should_stop -> 直接返回 Complete
  │   │   ├── should_block && consecutive_stop_blocks < 5:
  │   │   │     consecutive_stop_blocks += 1;
  │   │   │     stop_hook_active = true;
  │   │   │     将 continuation_fragments 推入 context -> continue loop!
  │   │   └── should_block && consecutive_stop_blocks >= 5:
  │   │         发 Warning 卡片（"Stop hook continuation limit (5) reached; stopping."）-> 返回 Complete
  │   └── 否则返回 Complete
  │
  └── [有工具调用（串行 & 并行批次）]
      ├── 10. begin_tool(call) 后：触发 PreToolUse Hook
      │   ├── Blocked -> 不执行工具，直接构造 ToolExecutionResult::hook_blocked(reason) -> commit_result
      │   ├── updated_input: Some(new_json) -> 用新 JSON 覆盖 call.arguments_json，重新走 args 校验 + 读版本 + 沙箱检查
      │   └── additional_contexts -> 暂存并随本步完成后注入 context
      ├── 11. 沙箱需审批时（sandbox_decision.rs）：在弹 ApproveSandbox 前触发 PermissionRequest Hook
      │   ├── Allow -> 直接返回 SandboxApprovalDecision::Once（免弹窗）
      │   ├── Deny(msg) -> 返回 SandboxDenied(msg)
      │   └── None -> 继续原有 ApproveSandbox 弹窗流程
      ├── 12. 工具执行成功后、commit_result 前：触发 PostToolUse Hook
      │   ├── additional_contexts -> 注入 context
      │   ├── should_block / feedback_message -> 附加/包裹模型可见反馈
      │   └── should_stop -> 本工具落库后以 Stopped 结束本轮
      └── 13. commit_result(...)
```

### 7.3 主会话与外部边界触发点（`src/event/chat/`）

- **`SessionStart`**：在 `stream_start::start_stream` 首次采样前检查 `pane.lx.hooks.pending_session_start`（新建 `/new`→`startup`、`/resume`→`resume`、`/fork`→`fork`、`/compact` 后→`compact`），先消费并执行 `SessionStart` Hook；若 `should_stop`，取消本次发送并显示原因；若有 `additionalContext`，写入 `agent_hook_event(visible=0)` 并加入本次装配上下文。
- **`UserPromptSubmit`**：在 `stream_start::start_stream` 装配上下文前对用户输入文本执行 `UserPromptSubmit` Hook；若 `should_stop`/`Blocked`，将本轮标为 `interrupted`/`stopped`、落库 `Blocked by hook · UserPromptSubmit` 卡片且不发模型请求。
- **`PreCompact` / `PostCompact`**：在 `event/chat/compact.rs::execute_compact` 发起摘要请求前执行 `PreCompact(trigger="manual")`，`Stopped` 则中止并展示原因；提交检查点成功后执行 `PostCompact(trigger="manual")` 并标记 `pending_session_start = Some(Compact)`。
- **`SubagentStart` / `SubagentStop`**：`event/chat/subagent/launch.rs` 启动子 Agent 首次轮次前执行 `SubagentStart`（将 `additionalContext` 注入子上下文）；子 Agent `run_agent_turn` 结束前由 `SubagentStop` 驱动（与主 `Stop` 共享连续 5 次上限）。
- **`SessionEnd`**：在 `event/chat/mod.rs` 的切会话、`/new`、删除会话、关闭窗格及主循环优雅退出时，对绑定过会话的 `HooksEngine` 触发 `SessionEnd`（1..=3s 强超时，不阻塞退出超过上限）。
- **热重载与自写盘防抖（`src/event/config_reload/mod.rs`）**：
  - `ConfigPaths` 与 `DiskConfigWatcher` 增加监控：`user_hooks`（`config/hooks.json`）、`hooks_state`（`config/hooks_state.json`）、以及各打开工作区的 `project_local_hooks`（`config/hooks/projects/<scope>.json`）和 `repo_hooks`（`<repo>/.lx/hooks.json`）。
  - 变更时重载对应工作区的 `HooksDiscoverySnapshot`，若出现新的 `Untrusted` 或 `Modified` 仓库 Hook，更新 `pane.lx.hooks.pending_review_count` 并在活跃 `lx` 窗格提示审查。
  - 所有 TUI `/hooks`、审查弹窗、Web 设置页写盘后立即调用 `watcher.mark_synced(state)` 避免重复重载。

### 7.4 无头 `lx-tui exec` 集成（`src/chat/agent/exec/`）

- `exec/mod.rs::run_main` 加载三层 Hook 配置与 `hooks_state.json`（无头模式下未信任的仓库 Hook 同样**严格跳过不执行**并输出 `warning`，绝不静默信任）。
- `ExecEventProcessor` 新增：
  - `fn on_hook_started(&mut self, summary: &HookRunSummary)`
  - `fn on_hook_completed(&mut self, summary: &HookRunSummary)`
- `JsonlOutputProcessor`（`events.rs`）新增两个强类型事件：
  - `{"type": "hook.started", "run": { ... }}`
  - `{"type": "hook.completed", "run": { ... }}`
- `HumanOutputProcessor` 仅在 Hook 为 `Failed` / `Blocked` / `Stopped` 或有非空 `Warning` 时向 `stderr` 打印简洁一行摘要，静默成功不刷屏。

---

## 8. `src/ui/main_content/lx/` 与 TUI 交互设计

严格遵守 `AGENTS.md` 与 `docs/standards/tui-design-requirements.md`：
- **所有 TUI 用户可见文案一律英文**，集中定义在 `src/ui/text.rs`。
- **标记字形规范**：Hook 属于系统运行时事件，统一使用菱形 `StepKind::System`（呼吸态 `◇` / 终态 `◆`），绝不冒用工具调用的方块 `■`/`□`。
- **Toast 归属规范**：`lx` 窗格内反馈一律走 `show_lx_toast`；模态弹窗 `Overlay::HookReview` 内操作若弹窗仍打开走全局 Toast，关闭全部弹窗后经 `show_toast_at(state, source_anchor, toast)` 落回源 `lx` 窗格。

### 8.1 运行态防闪烁状态机（`src/app/state/lx/hooks.rs`）

完全复用 Codex `hook_cell.rs` 的视觉降噪节奏：

```rust
pub const HOOK_REVEAL_DELAY_MS: u64 = 300;
pub const QUIET_HOOK_MIN_VISIBLE_MS: u64 = 600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveHookPhase {
    /// 启动不足 300ms：不在历史区占行，仅驱动底部 chat_bar 的 statusMessage。
    PendingReveal { started_at_ms: u64 },
    /// 已运行 >= 300ms：历史区尾部显示呼吸态 `◇ Hook running · <Event>`。
    VisibleRunning { revealed_at_ms: u64 },
    /// 静默完成但展示不足 600ms：短暂停留防闪现，到期自动移除不留卡片。
    QuietLinger { remove_at_ms: u64 },
}

#[derive(Debug, Clone)]
pub struct LiveHookRun {
    pub run_id: String,
    pub event_name: HookEventName,
    pub handler_type: HookHandlerType,
    pub source_label: String,
    pub status_message: Option<String>,
    pub phase: LiveHookPhase,
}

#[derive(Debug, Clone, Default)]
pub struct LxHooksState {
    /// 内存中正在运行或处于 QuietLinger 的同步 Hook。
    pub live_runs: Vec<LiveHookRun>,
    /// 已持久化的可见 Hook 卡片（按 sequence 排序）。
    pub events: Vec<HookEventView>,
    /// 展开的卡片 external_id 集合（默认折叠前 2 行）。
    pub expanded: BTreeSet<String>,
    /// 当前会话待消费的 SessionStart 来源（新建/恢复/压缩后设置）。
    pub pending_session_start: Option<SessionStartSource>,
    /// 当前工作区未信任/已修改的仓库 Hook 数量（用于状态提示与审查提醒）。
    pub pending_review_count: usize,
}
```

### 8.2 `chat_bar.rs` 状态行联动

- 在 `chat_bar::activity_label()` 优先级链中，若 `lx.hooks.active_status_message()` 为 `Some(msg)`（取最早启动的同步 `live_runs` 的 `status_message`，缺省为 `format!("Running {} hook...", event.pascal_name())`），将其作为当前活动标签显示，同时保留耗时与 token 统计布局不被挤掉。

### 8.3 历史时间线卡片（`src/ui/main_content/lx/history/hook_event.rs`）

复用 `SystemCard`（`src/ui/main_content/lx/history/system_event.rs`），`rows()` / `click_span()` / `draw()` 共享唯一布局：

```text
运行中（>300ms，呼吸态菱形 ◇，样式 StepKind::System 运行色）：
◇ Hook running · Stop
  └─ Running cargo test... (1.4s)

拦截留卡（终态红/黄菱形 ◆，可点击正文区展开/折叠，默认预览 2 行）：
◆ Blocked by hook · PreToolUse
  ├─ source: repo · command · 42ms
  └─ Command blocked: refusing to modify .env directly.
     … 3 more lines

失败留卡（终态红菱形 ◆）：
◆ Hook failed · PostToolUse
  ├─ source: user · command · 15.0s
  └─ hook timed out after 15s

提示留卡（终态青菱形 ◆，来自 systemMessage / Warning）：
◆ Hook · SessionStart
  ├─ source: repo · mcp_tool · 180ms
  └─ Loaded sprint context from issue tracker
```

- 严格遵守 `AGENTS.md` 工具树折叠规则：`└─` 续行不补 `│`，内容采用压暗 markdown（`markdown_render::render_wrapped` + `muted()`），仅超出 `CONTENT_PREVIEW_ROWS = 2` 时注册 `ClickSpan`（标题与元信息行不可点）。
- 同步注册：`CardKind::HookEvent { event_id, expanded }`（`history/cards.rs`）、`CardTarget::HookEvent { event_id }`（`app/state/lx/chat/cards.rs`）、`history_hit::target_of` 映射，点击触发 `toggle_lx_card` 切换 `lx.hooks.expanded`。

### 8.4 `/hooks` 命令面板（`SlashPanel::Hooks`）

参照 Codex `hooks_browser_view.rs` 与 `lx-tui` 现有 `SlashPanel::Mcp`：

- 在 `SlashCommand` 增加 `SlashCommand::Hooks`（名称 `/hooks`，英文说明 `"View and manage agent runtime hooks"`）。
- 两级页面状态（`HooksPanelStage`）：
  1. **`Events` 页**：列出 14 个事件（已配置 Hook 的事件置顶并带计数与状态徽章，如 `PreToolUse  2 active · 1 review needed`，无配置的事件排在下方 muted 显示 `0`）；支持 `↑/↓` 移动、`Enter` 进入该事件、`r` 手动重载磁盘配置、`Esc` 关闭。
  2. **`Handlers(HookEventName)` 页**：列出该事件下全部已发现 Hook（标记 `[x]` 启用 / `[ ]` 禁用 / `[!]` 待审查，后缀 `user` / `project` / `repo · new` / `repo · modified`，次行显示 `matcher` + 命令/MCP/prompt 摘要 + `timeout`/`onFailure`）；支持：
     - `Space`：切换启用/禁用（持久化到 `hooks_state.json`）；
     - `t`：批准或撤销仓库 Hook 信任（写入/清除 `trusted_hash`）；
     - `Backspace` / `←`：返回 `Events` 页；
     - `Esc`：关闭面板。
- 顶部/底部按需显示发现期告警计数（如 `1 config warning`）。

### 8.5 仓库 Hook 信任审查弹窗（`Overlay::HookReview`）

- **触发时机**：打开或切换至包含 `Untrusted` / `Modified` 仓库 Hook（`<repo>/.lx/hooks.json`）的工作区，首次进入该 `lx` 窗格准备交互时（每个 `(repo_root, aggregate_hash)` 在会话内仅主动弹出一次，避免反复打扰；用户也可随时通过 `/hooks` 或底部提醒重新打开）。
- **样式**：严格复用 `ui/widgets/modal.rs` + `clear::render`（无背景底色、直角边框、`DIM` 压暗底层、无 `├───┤` 分割线与 `[✕]`），展示：
  - 标题：`Review repository hooks`
  - 警示文案：`N hooks in .lx/hooks.json are new or modified. Hooks run outside the agent sandbox after you trust them.`
  - 滚动清单：逐条列出 `Event · status(new/modified) · type · command/target`（支持 `↑/↓` 滚动查看完整命令，防超长命令藏毒）
  - 底部实心胶囊按钮：` ↵ review in /hooks `、` trust all `（二次确认防误点）、` esc skip untrusted `。

---

## 9. Web 设置页 `Hooks` 标签页设计

严格遵守 `docs/standards/html-assets.md`（原生 HTML/CSS/JS、零构建、零外部资源、无 `innerHTML` 拼接不可信数据、复用 `api()` + `createActionBar` + `i18n_dict.js`）。

### 9.1 REST API 契约（`src/settings/service/hooks.rs`）

| 方法与路径 | 说明 |
|---|---|
| `GET /api/hooks?project=<root>` | 返回三层完整视图：`{ user: HooksFile, projectLocal: HooksFile, repo: Option<RepoHooksView>, entries: Vec<HookResolvedEntry>, warnings: Vec<String>, projects: Vec<ProjectOption> }` |
| `PUT /api/hooks/user` | 校验并原子保存 `~/.lx-t[-dev]/config/hooks.json`，发出 `SettingsEvent::HooksChanged` |
| `PUT /api/hooks/project?project=<root>` | 校验信任工作区并原子保存 `~/.lx-t[-dev]/config/hooks/projects/<scope>.json`，发出 `SettingsEvent::HooksChanged` |
| `POST /api/hooks/toggle` | `{ key, enabled }` → 更新 `hooks_state.json` 并热通知 |
| `POST /api/hooks/trust` | `{ key, trusted_hash }`（`null` 表示撤销信任）→ 更新 `hooks_state.json` 并热通知 |
| `POST /api/hooks/validate` | 纯校验接口（检查 JSON schema、正则 matcher、超时范围、`onFailure` 合法性），供表单实时校验 |

> 安全约束：Web API **只读** `<repo>/.lx/hooks.json`，不提供写仓库文件的接口（避免浏览器回环页改脏用户 git 工作区）；仓库 Hook 在 Web 页仅支持查看完整内容、启停与批准/撤销信任。

### 9.2 前端接入清单

1. `src/settings/service/page.rs`：登记 `"/settings_hooks.js"`。
2. `assets/web.html`：侧栏增加 `<button id="tab-hooks" onclick="showTab('hooks')" data-i18n>Hooks</button>`；主内容增加 `<section id="view-hooks" class="view hidden">`（含范围切换 `User / Project Local / Repo`、按 14 事件分组列表、新增/编辑 Drawer 表单、仓库 Hook 信任审批区、告警横幅与 `#actions-hooks` 动作条）；脚本标签插在 `settings_sandbox.js` 之后。
3. `assets/settings.js`：`TAB_KEYS` 加 `'hooks'`，`showTab` 增加懒加载 `loadHooks()`，`refreshActionBars` 增加 `updateHooksDirtyDots()`。
4. `assets/settings_hooks.js`：纯 DOM 构建（全部动态文本走 `textContent`），支持 4 种 handler 类型动态切换字段（`command` 显示 `command`/`commandWindows`/`async`、`mcp_tool` 显示 `server`/`tool`/`input JSON`/`async`、`prompt` 显示 `prompt`/`model`、`agent` 显示 `prompt`/`model`/`maxSteps`），对接 `createActionBar('actions-hooks', ...)` 与 `onWebLangChange`。
5. `assets/i18n_dict.js`：补充所有英文原文到简体中文的翻译映射。
6. `tests/web_assets.rs`：验证脚本加载顺序、`node --check` 语法与 DOM id 契约。

---

## 10. 关键风险与验证策略

| 风险点 | 缓解设计 | 必须覆盖的测试 |
|---|---|---|
| 仓库 `.lx/hooks.json` 供应链攻击（`git pull` 篡改） | 规范化内容 SHA-256 哈希，任何字段改动立即变 `Modified` 拒绝执行；`lx-tui exec` 同样拒绝未信任仓库 Hook | `config::hooks::tests`（修改命令/matcher/timeout 后哈希必变、`Untrusted`/`Modified` 均不入可执行集合） |
| `prompt`/`agent` Hook 递归死循环 | `HookLlmRunner` 内部固定 `hooks: None`（recursion = 0）+ `ToolSurface::Explorer` + 10 步/60s 硬上限 | `chat::hooks::tests::llm`（模拟嵌套场景零递归、超步数/超时收敛） |
| `Stop` Hook 忽略 `stop_hook_active` 无限续写 | 硬上限 `MAX_CONSECUTIVE_STOP_BLOCKS = 5`，超限强制放行并产出 Warning 卡片 | `chat::agent_loop::tests`（连续返回 block 6 次时第 6 次强制结束） |
| 子进程阻塞/僵尸进程泄漏 | `try_join!` 并发写 stdin 与读 stdout/stderr；OS 进程组/Job Object Drop 强杀；`BrokenPipe` 容忍 | `chat::hooks::tests::command`（忽略 stdin 立即退出、死循环超时强杀并核对子孙进程已退出） |
| `PreToolUse.updatedInput` 绕过安全防线 | 改写参数后强制重新过参数白名单 + 读后版本检查 + 沙箱决策链 | `chat::agent_loop::tests`（改写为非法参数或越权路径被拦截） |
| DB 迁移 v42 与多分支冲突 / Rewind 残留 | 增量建表不改旧表；`next_session_sequence` 并入 `agent_hook_event`；`commit_rewind` 同事务清理 | `db::migration::tests`（v41→v42 升级 + `integrity_check`）+ `db::chat::hooks::tests`（sequence 唯一、rewind 清理、reload 还原） |
| TUI 卡片闪烁与点击错位 | 300ms reveal / 600ms linger 纯状态机测试；`SystemCard` 单一排版源驱动 `rows`/`click_span`/`draw` | `app::update::chat::tests::hooks` + `ui::main_content::lx::tests::hook_events` |
| Web 静态资源契约与 XSS | 禁 `innerHTML`，全部 `textContent`，`web_assets.rs` 校验语法与 id | `cargo test --test web_assets` + `settings::service::tests` |

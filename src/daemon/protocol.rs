//! Daemon HTTP + SSE 协议 DTO 与事件定义（纯数据结构，零 IO）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::ai::ModelSelection;

/// 当前 Daemon 协议版本；不兼容变更时递增，用于版本漂移检查。
pub const DAEMON_PROTOCOL_VERSION: u32 = 4;
/// 零客户端连接且零活跃任务/后台进程时的空闲自动退出时长（秒）。
pub const DAEMON_IDLE_TIMEOUT_SECS: u64 = 120;
/// SSE 心跳注释帧间隔（秒），与 `opencode-v2` 保持一致。
pub const SSE_HEARTBEAT_INTERVAL_SECS: u64 = 15;
/// 客户端 SSE 空闲看门狗超时（秒，3 倍心跳窗口）。
pub const SSE_CLIENT_IDLE_TIMEOUT_SECS: u64 = 45;
/// 单个 SSE 订阅者队列上限；慢客户端溢出后断开并触发重连水合。
pub const SSE_SUBSCRIBER_CAPACITY: usize = 4_096;

/// `service.json` 服务发现记录（按 `db_path` 哈希隔离）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub pid: u32,
    pub port: u16,
    /// 随机 32 字节 CSPRNG 十六进制令牌，所有 HTTP/SSE 请求必须携带 `Authorization: Bearer <token>`。
    pub token: String,
    pub db_path: String,
    /// 可执行文件指纹：`<pkg_version>-<len>-<mtime_ns>`。
    pub binary_fingerprint: String,
    pub protocol_version: u32,
    pub started_at_ms: i64,
}

/// `GET /health` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub pid: u32,
    pub protocol_version: u32,
    pub binary_fingerprint: String,
    pub db_path: String,
    pub active_turns: usize,
    pub active_processes: usize,
    pub active_subagents: usize,
    pub connected_clients: usize,
    pub draining: bool,
    pub current_seq: u64,
}

/// 客户端在发起轮次/命令时显式传递的环境上下文（防止 Codex `#64518` 式 Daemon env 污染）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTurnEnv {
    pub workspace: PathBuf,
    pub cwd: PathBuf,
    pub entry_mode: String,
    pub sandbox_mode: String,
    pub sandbox_allow_all: bool,
    /// 客户端请求时的会话工作模式（`build` / `plan`，默认 `build`）。
    #[serde(default)]
    pub work_mode: crate::chat::work_mode::WorkMode,
    /// 过滤掉终端私有变量（如 `TMUX_PANE`、`TERM_SESSION_ID`、`LX_TUI_PANE`）后的有效环境快照。
    pub env_vars: BTreeMap<String, String>,
}

/// 剥离终端绑定私有环境变量后采集当前进程环境，避免跨终端污染。
pub fn capture_sanitized_client_env() -> BTreeMap<String, String> {
    const STRIPPED_KEYS: &[&str] = &[
        "TMUX",
        "TMUX_PANE",
        "TERM_SESSION_ID",
        "WEZTERM_PANE",
        "WEZTERM_UNIX_SOCKET",
        "KITTY_WINDOW_ID",
        "KITTY_LISTEN_ON",
        "ITERM_SESSION_ID",
        "WINDOWID",
        "LX_TUI_PANE",
        "LX_TUI_HOST_DB",
    ];
    std::env::vars()
        .filter(|(k, _)| !STRIPPED_KEYS.iter().any(|s| s.eq_ignore_ascii_case(k)))
        .collect()
}

/// 会话实时运行态（决定 `/resume` 左侧状态槽优先级：`NeedsApproval > NeedsInput > Running`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRunStatus {
    Running,
    NeedsApproval,
    NeedsInput,
}

impl SessionRunStatus {
    /// 优先级排序值（越大越优先展示）。
    pub const fn priority(self) -> u8 {
        match self {
            Self::Running => 1,
            Self::NeedsInput => 2,
            Self::NeedsApproval => 3,
        }
    }
}

/// 单条运行中/等待中会话的全局摘要（供 `GET /api/sessions/active` 与 `/resume` 列表使用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionActivitySummary {
    pub session_id: String,
    pub workspace: String,
    pub title: String,
    pub status: SessionRunStatus,
    pub generation: u64,
    pub started_at_ms: i64,
    pub phase_label: String,
}

/// `GET /api/sessions/active` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSessionsResponse {
    pub seq: u64,
    pub sessions: Vec<SessionActivitySummary>,
}

/// 阻塞等待人工介入的交互请求（沙箱审批或 `ask` 提问）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttentionPrompt {
    SandboxApproval {
        command_preview: String,
        reason: String,
        cwd: String,
    },
    AskUser {
        /// 完整多题结构（含 `id`、`header`、`multi_select`、选项说明与预览）。
        #[serde(default)]
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
        /// 每题是否必填（与 `questions` 等长；缺省全 `true`）。
        #[serde(default)]
        required: Vec<bool>,
        /// 外部 ACP 提问来源头（主 Agent 提问为 `None`）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// 兼容旧单题摘要字段。
        #[serde(default)]
        question: String,
        #[serde(default)]
        options: Vec<String>,
        #[serde(default)]
        allow_custom: bool,
    },
}

/// 客户端提交的对等审批/提问回执。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttentionReply {
    SandboxApproval {
        /// `allow_once` | `allow_session` | `deny`
        decision: String,
    },
    AskUser {
        /// 按题目 `id` 映射的完整作答数组（支持多题与多选）。
        #[serde(default)]
        answers: BTreeMap<String, Vec<String>>,
        /// 兼容旧单题答案字段。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        /// 每题可选备注（按题目 id）。
        #[serde(default)]
        notes: BTreeMap<String, String>,
        /// 本轮可选总备注。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overall_note: Option<String>,
        #[serde(default)]
        cancelled: bool,
    },
}

/// 内存中尚未 `finish()` 落库的内容块快照（正文 / 思考）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LivePartSnapshot {
    pub position: i64,
    /// `text` | `reasoning`
    pub kind: String,
    pub content: String,
    pub started_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub completed_at_ms: Option<i64>,
}

/// 内存中正在流式/执行的工具调用快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveToolSnapshot {
    pub call_id: String,
    pub name: String,
    pub position: i64,
    pub arguments_json: String,
    /// `input_streaming` | `pending` | `running` | `completed` | `failed` | `interrupted`
    pub status: String,
    pub summary_json: Option<String>,
    pub error: Option<String>,
    pub result_json: Option<String>,
}

/// 内存中已落盘的轮中工具边界上下文注入快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveContextInjectionSnapshot {
    pub id: String,
    pub position: i64,
    pub content: String,
}

/// 正在运行的轮次实时内存投影（供中途挂载终端无丢失还原进度）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTurnSnapshot {
    pub session_id: String,
    pub workspace: String,
    pub generation: u64,
    pub assistant_message_id: String,
    pub assistant_sequence: i64,
    pub user_message_id: String,
    pub user_text: String,
    #[serde(default)]
    pub user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
    #[serde(default)]
    pub subagent_report_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_switch: Option<crate::db::chat::ModelSwitchRecord>,
    #[serde(default)]
    pub is_steered: bool,
    #[serde(default)]
    pub title: String,
    pub model: Option<ModelSelection>,
    pub started_at_ms: i64,
    pub phase_label: String,
    pub output_tokens: u64,
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<crate::db::chat::ContextUsageView>,
    pub parts: Vec<LivePartSnapshot>,
    pub tools: Vec<LiveToolSnapshot>,
    #[serde(default)]
    pub context_injections: Vec<LiveContextInjectionSnapshot>,
    pub pending_attentions: BTreeMap<String, AttentionPrompt>,
    #[serde(default)]
    pub work_mode: crate::chat::work_mode::WorkMode,
    #[serde(default)]
    pub work_mode_epoch: u64,
    #[serde(default)]
    pub plan_bound_docs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
    /// 本执行期已提交的锚定 `Context trimmed` 卡片（按当前执行期限制，重连水合按 ID 去重）。
    #[serde(default)]
    pub trim_notices: Vec<crate::app::state::CompactNoticeView>,
}

/// `GET /api/sessions/:id/snapshot` 响应体：带 `snapshot_seq` 防止 SSE 竞态丢/重帧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSnapshotResponse {
    pub snapshot_seq: u64,
    pub session_id: String,
    pub live: Option<LiveTurnSnapshot>,
    /// 该会话在 Daemon 中仍未作答/未取消的异步提问队列（跨轮保留，供重连/切会话水合）。
    #[serde(default)]
    pub pending_async_asks: Vec<PendingAsyncAskSnapshot>,
}

/// 单条挂起中的异步提问快照（供 SSE 推送与 `/snapshot` 水合）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAsyncAskSnapshot {
    pub call_id: String,
    pub generation: u64,
    pub questions: Vec<crate::chat::tools::ask::AskQuestion>,
}

/// `POST /api/sessions/:id/ask-async/:call_id/answer` 请求体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsyncAskAnswerRequest {
    pub questions: Vec<crate::chat::tools::ask::AskQuestion>,
    pub answers: crate::chat::tools::ask::AskAnswers,
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overall_note: Option<String>,
}

/// `POST /api/sessions/:id/ask-async/:call_id/requeue` 请求体（`/rewind` 撤销回答注入后恢复待答）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsyncAskRequeueRequest {
    pub questions: Vec<crate::chat::tools::ask::AskQuestion>,
}

/// `POST /api/sessions/:id/turns` 请求体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTurnRequest {
    pub prompt: String,
    pub model: Option<ModelSelection>,
    pub env: ClientTurnEnv,
    /// 客户端已准备好的消息附件（如 `@file`/`@external`/`@subagent`/图片），避免带附件轮次退回本地进程造成进程分裂。
    #[serde(default)]
    pub attachments: Vec<crate::db::chat::MessageAttachmentInput>,
    /// 可选结构化汇报卡片 JSON（复用 `subagent_report_json` 渲染与落库）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_report_json: Option<String>,
    /// 若本轮在 Plan 模式下自动作废了未决 Build Approval 提案，透传旧提案标题供 Daemon 注入 `<plan_review_superseded>`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_build_review_title: Option<String>,
    /// 是否为真实独立用户提示词（v4 必填语义；缺失时服务端拒绝，绝不默认 `true`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_prompt_turn: Option<bool>,
    /// 新建会话时的精确 `/cd` 项目起点（已有会话由服务端以 DB 为准）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cd_project_cwd: Option<String>,
}

fn default_record_history() -> bool {
    true
}

/// `POST /api/sessions/:id/turns` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTurnResponse {
    pub session_id: String,
    pub generation: u64,
    pub assistant_message_id: String,
    #[serde(default)]
    pub assistant_sequence: i64,
    #[serde(default)]
    pub user_message_id: String,
    #[serde(default)]
    pub user_text: String,
    #[serde(default)]
    pub user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
    #[serde(default)]
    pub title: String,
    pub seq: u64,
    /// 该轮是否允许客户端写入全局 `prompt_history`；合成汇报/唤醒轮为 false。
    #[serde(default = "default_record_history")]
    pub record_history: bool,
    /// 本轮冻结的用户消息增量上下文（`<turn_context>`），供客户端开轮立即渲染提示词注入卡。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_context: Option<String>,
    /// 本轮原子生成的锚定模型更新投影（HTTP 回执与 SSE 广播同源）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_switch: Option<crate::db::chat::ModelSwitchRecord>,
}

/// `POST /api/sessions/:id/steer` 请求体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerRequest {
    pub text: String,
    /// 可选客户端生成 ID（用于 `DELETE /api/sessions/:id/steer/:steer_id` 精确撤回尚未消费的 steer）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer_id: Option<String>,
}

/// `GET /api/sessions/:id/processes` 单条后台进程快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonProcessEntry {
    pub session_id: u64,
    pub command: String,
    pub cwd: String,
    pub tty: bool,
    pub started_at_ms: i64,
}

/// `GET /api/sessions/:id/processes` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProcessesResponse {
    pub session_id: String,
    pub processes: Vec<DaemonProcessEntry>,
    #[serde(default)]
    pub output_lines: Vec<String>,
}

/// `POST /api/sessions/:id/background/control` 请求体：跨进程转发后台任务控制（停止外部代理/子代理/进程、Ctrl+B 后台化）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BackgroundControlRequest {
    StopExternal { agent_id: Option<String> },
    CancelExternal { agent_id: Option<String> },
    StopSubagents { agent_id: Option<String> },
    StopProcess { process_session_id: u64 },
    StopAllProcesses,
    BackgroundRunningShell,
}

/// `POST /api/sessions/:id/favorite` 请求体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteRequest {
    pub workspace: String,
    /// `None` 表示原地取反；`Some(bool)` 表示显式设定。
    pub is_favorite: Option<bool>,
}

/// `POST /api/sessions/:id/favorite` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteResponse {
    pub session_id: String,
    pub is_favorite: bool,
    pub favorited_at_ms: Option<i64>,
    pub seq: u64,
}

/// `POST /api/sessions/:id/rename` 请求体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameRequest {
    pub workspace: String,
    pub title: String,
}

/// `POST /api/daemon/shutdown` 请求体。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShutdownRequest {
    /// 为真时仅当零活跃任务与零存活后台进程才关闭；否则返回 `409 Conflict`。
    pub only_if_idle: bool,
}

/// SSE 推送的事件封包，携带 Daemon 进程内严格单调递增序号。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub event: DaemonEvent,
}

/// 全局 SSE 广播事件（全客户端共享，按 `session_id` 扇出到已挂载窗格与 `/resume` 列表）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonEvent {
    ServerConnected {
        daemon_pid: u32,
        binary_fingerprint: String,
        current_seq: u64,
    },
    SessionExecutionStarted {
        session_id: String,
        workspace: String,
        title: String,
        generation: u64,
        user_message_id: String,
        user_text: String,
        #[serde(default)]
        user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
        #[serde(default)]
        subagent_report_json: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_context: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_switch: Option<Box<crate::db::chat::ModelSwitchRecord>>,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
        started_at_ms: i64,
    },
    /// 空闲或轮末独立上下文注入落盘/合并（通知客户端立即展示或更新末尾 `◆ Context injected` 卡片）。
    StandaloneContextInjectionUpserted {
        session_id: String,
        id: String,
        sequence: i64,
        content: String,
    },
    /// 轮中工具边界上下文注入（如主 Agent 运行中用户手动停止 Subagent/External）。
    ContextInjectionAppended {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        id: String,
        position: i64,
        content: String,
    },
    /// 流中 steer 或忙碌期后台汇报触发的轮次内分段：封口旧助手片段、插入新用户/汇报消息并切换活跃助手片段。
    TurnSegmentStarted {
        session_id: String,
        generation: u64,
        sealed_assistant_id: String,
        user_message_id: String,
        user_text: String,
        #[serde(default)]
        user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
        #[serde(default)]
        subagent_report_json: Option<String>,
        #[serde(default)]
        is_steered: bool,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
        #[serde(default)]
        consumed_steers: usize,
        #[serde(default)]
        consumed_steer_ids: Vec<String>,
        #[serde(default)]
        sealed_input_tokens: Option<i64>,
        #[serde(default)]
        sealed_output_tokens: Option<i64>,
        #[serde(default)]
        sealed_cache_read_tokens: Option<i64>,
        #[serde(default)]
        sealed_turn_output_tokens: Option<i64>,
        #[serde(default)]
        sealed_decode_ms: Option<i64>,
    },
    PartDelta {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        position: i64,
        /// `text` | `reasoning`
        kind: String,
        delta: String,
        completed_at_ms: Option<i64>,
    },
    ToolUpdated {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        tool: LiveToolSnapshot,
    },
    LoadingPhaseUpdated {
        session_id: String,
        generation: u64,
        phase_label: String,
        output_tokens: u64,
    },
    ContextUsageUpdated {
        session_id: String,
        generation: u64,
        context_tokens: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_usage: Option<crate::db::chat::ContextUsageView>,
    },
    /// 某会话族的 `usage_log` 已落库：通知客户端按绝对快照刷新底栏金额与来源构成（不传浮点增量、不改聊天 revision）。
    SessionCostChanged { session_id: String },
    AttentionRaised {
        session_id: String,
        workspace: String,
        title: String,
        request_id: String,
        prompt: AttentionPrompt,
    },
    AttentionResolved {
        session_id: String,
        request_id: String,
    },
    /// `ask_async` 新登记一条待答异步提问（非阻塞，不改写会话活跃阻塞状态，跨终端广播）。
    AsyncAskAdded {
        session_id: String,
        generation: u64,
        call_id: String,
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
    },
    /// 一条异步提问已被作答投递或用户显式取消（跨终端同步消解并回填历史卡片）。
    AsyncAskResolved {
        session_id: String,
        call_id: String,
        /// `Some(answers)` 表示已作答，`None` 表示已显式取消（dismissed）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<crate::chat::tools::ask::AskAnswers>,
        /// 每题可选备注（按题目 id）。
        #[serde(default)]
        notes: BTreeMap<String, String>,
        /// 本轮可选总备注。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overall_note: Option<String>,
    },
    /// 自动压缩 / 轻量工具清理产生新的时间线卡片（跨终端实时同步卡片、revision 与上下文占用重置）。
    CompactNoticeUpdated {
        session_id: String,
        notice: crate::app::state::CompactNoticeView,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
        #[serde(default)]
        clear_context_tokens: bool,
    },
    SteerAccepted {
        session_id: String,
        generation: u64,
        text: String,
    },
    SessionExecutionSettled {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        /// `complete` | `interrupted` | `failed`
        status: String,
        stop_reason: Option<String>,
        error_code: Option<String>,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        #[serde(default)]
        cache_read_tokens: Option<i64>,
        #[serde(default)]
        duration_ms: Option<i64>,
        cost_usd: Option<f64>,
        revision: i64,
    },
    SessionMetadataChanged {
        session_id: String,
        workspace: String,
        title: Option<String>,
        is_favorite: Option<bool>,
        favorited_at_ms: Option<Option<i64>>,
        updated_at_ms: Option<i64>,
    },
    SessionDeleted {
        session_id: String,
        workspace: String,
    },
    SubagentUpdated {
        parent_session_id: String,
        child_session_id: String,
    },
    ExternalAgentUpdated {
        parent_session_id: String,
        agent_id: String,
    },
    /// 会话后台运行中 Shell 进程数变化（同步 TUI 底部 `N processes` 与打开的进程页）。
    SessionProcessesUpdated {
        session_id: String,
        running_count: usize,
    },
    /// 会话工作模式（Plan / Build）、绑定文档或待审 Build 提案变更（实时推送到所有挂载窗格）。
    WorkModeUpdated {
        session_id: String,
        work_mode: crate::chat::work_mode::WorkMode,
        work_mode_epoch: u64,
        #[serde(default)]
        bound_docs: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
        /// 是否由 `request_build` 刚刚提交提案，需要客户端立即弹出 `Build Approval` 面板。
        #[serde(default)]
        open_review_panel: bool,
        /// 是否来自 SQLite 权威重读（`sync_work_mode_from_db` 或 DB 对账）：
        /// 为 `true` 时客户端允许覆盖同 epoch 的模式冲突，避免无限同步回环。
        #[serde(default)]
        authoritative: bool,
    },
}

//! Daemon 会话协调器：按 `session_id` 独占管理运行中轮次、对等原子仲裁与数据库同步。
//!
//! 关键不变量：
//! - 同一 `session_id` 同时最多只有一轮活跃执行；
//! - 多终端同时提交 `ask` / 沙箱审批回执时按 `request_id` 原子 `remove()`，先到者胜出；
//! - `active_sessions()` 与 `session_snapshot()` 均携带当前单调 `event_seq`，供客户端无竞态水合；
//! - `set_favorite` 与 `rename_session` 均不刷新 `updated_at_ms`。

pub mod engine;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{mpsc, oneshot, watch};

use crate::config::ai::ModelSelection;
use crate::db::Database;

use super::bus::EventFeed;
use super::discovery::binary_fingerprint;
use super::live_state::{LiveTurnBuffer, LiveWorkModeSnapshot};
use super::protocol::{
    ActiveSessionsResponse, AsyncAskAnswerRequest, AttentionPrompt, AttentionReply, ClientTurnEnv,
    DAEMON_PROTOCOL_VERSION, DaemonEvent, FavoriteResponse, HealthResponse, LiveToolSnapshot,
    PendingAsyncAskSnapshot, SessionActivitySummary, SessionSnapshotResponse, StartTurnRequest,
    StartTurnResponse,
};

/// 协调器错误分类（直接映射为 HTTP 状态码）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordinatorError {
    /// `409 Conflict`：会话忙碌或资源冲突。
    Busy(String),
    /// `404 Not Found`：工作区或会话不存在。
    NotFound(String),
    /// `400 Bad Request`：请求参数非法。
    BadRequest(String),
    /// `500 Internal Server Error`：数据库或内部运行时故障。
    Internal(String),
}

impl CoordinatorError {
    pub fn status_code(&self) -> u16 {
        match self {
            Self::Busy(_) => 409,
            Self::NotFound(_) => 404,
            Self::BadRequest(_) => 400,
            Self::Internal(_) => 500,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Busy(m) | Self::NotFound(m) | Self::BadRequest(m) | Self::Internal(m) => m,
        }
    }
}

/// 被 steer 切段封口的旧 assistant 段用量与吞吐统计（透传给在线 SSE 客户端，避免重载前统计行空白）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SealedSegmentStats {
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub turn_output_tokens: Option<i64>,
    pub decode_ms: Option<i64>,
}

/// 对等审批 / 提问提交结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveAttentionResult {
    /// 当前客户端胜出，已唤醒挂起任务并广播 `AttentionResolved`。
    Applied,
    /// 该 `request_id` 已被另一终端处理（幂等成功）。
    AlreadyResolved,
    /// 目标会话当前未运行。
    SessionNotRunning,
}

/// 流中 steer 通道指令：推送新 steer 或按 `steer_id` 撤销尚未被 `agent_loop` 消费的 steer。
pub enum SteerCommand {
    Push {
        steer_id: Option<String>,
        text: String,
    },
    Cancel {
        steer_id: String,
        reply: oneshot::Sender<bool>,
    },
}

/// 单个正在运行的会话在协调器内的句柄。
struct ActiveSessionRun {
    live: LiveTurnBuffer,
    cancel_tx: watch::Sender<bool>,
    attention_senders: HashMap<String, oneshot::Sender<AttentionReply>>,
    steer_tx: mpsc::UnboundedSender<SteerCommand>,
    _env: ClientTurnEnv,
    _session_guard: Option<crate::platform::FileGuard>,
}

#[derive(Default)]
struct CoordinatorState {
    active: HashMap<String, ActiveSessionRun>,
    /// 各会话挂起中的异步提问（独立于 `active`，跨轮保留，供重连与多终端水合）。
    pending_async_asks: HashMap<String, Vec<PendingAsyncAskSnapshot>>,
    active_processes: usize,
    active_subagents: usize,
}

struct CoordinatorInner {
    db_path: PathBuf,
    bus: EventFeed,
    binary_fingerprint: String,
    draining: AtomicBool,
    next_generation: AtomicU64,
    state: Mutex<CoordinatorState>,
    engine_tx: Mutex<Option<mpsc::UnboundedSender<engine::EngineCommand>>>,
    steer_notify: Arc<tokio::sync::Notify>,
}

/// 线程安全的 Daemon 会话协调器。
#[derive(Clone)]
pub struct SessionCoordinator {
    inner: Arc<CoordinatorInner>,
}

impl SessionCoordinator {
    /// 构造协调器（不自动拉起无头执行引擎；服务端启动时调用 [`Self::attach_engine`]）。
    pub fn new(db_path: PathBuf, bus: EventFeed) -> Self {
        Self {
            inner: Arc::new(CoordinatorInner {
                db_path,
                bus,
                binary_fingerprint: binary_fingerprint(),
                draining: AtomicBool::new(false),
                next_generation: AtomicU64::new(1),
                state: Mutex::new(CoordinatorState::default()),
                engine_tx: Mutex::new(None),
                steer_notify: Arc::new(tokio::sync::Notify::new()),
            }),
        }
    }

    /// 供引擎事件循环立即响应 `SteerCommand` 的唤醒信号（消除 50ms tick 竞态窗口）。
    pub fn steer_notify(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.inner.steer_notify)
    }

    /// 绑定无头 Native/Hybrid 执行引擎通道。
    pub fn attach_engine(&self, tx: mpsc::UnboundedSender<engine::EngineCommand>) {
        if let Ok(mut guard) = self.inner.engine_tx.lock() {
            *guard = Some(tx);
        }
    }

    pub fn bus(&self) -> &EventFeed {
        &self.inner.bus
    }

    pub fn db_path(&self) -> &Path {
        &self.inner.db_path
    }

    pub fn binary_fingerprint(&self) -> &str {
        &self.inner.binary_fingerprint
    }

    /// 标记降载模式（版本漂移时收到 `/api/daemon/drain`，待活跃任务归零立即退出）。
    pub fn mark_draining(&self) {
        self.inner.draining.store(true, Ordering::SeqCst);
    }

    pub fn is_draining(&self) -> bool {
        self.inner.draining.load(Ordering::SeqCst)
    }

    /// 活跃轮次计数。
    pub fn active_turn_count(&self) -> usize {
        self.inner
            .state
            .lock()
            .map(|st| st.active.len())
            .unwrap_or(0)
    }

    /// 检查指定会话当前是否已有登记在册的活跃轮次。
    pub fn has_active_run(&self, session_id: &str) -> bool {
        self.inner
            .state
            .lock()
            .map(|st| st.active.contains_key(session_id))
            .unwrap_or(false)
    }

    /// 是否零活跃任务/后台进程/子 Agent（不含 SSE 连接数）。
    pub fn is_work_idle(&self) -> bool {
        self.inner
            .state
            .lock()
            .map(|st| st.active.is_empty() && st.active_processes == 0 && st.active_subagents == 0)
            .unwrap_or(true)
    }

    /// 更新活跃进程与子 Agent 计数（供无头引擎周期同步给空闲监管）。
    pub fn update_background_counts(&self, processes: usize, subagents: usize) {
        if let Ok(mut st) = self.inner.state.lock() {
            st.active_processes = processes;
            st.active_subagents = subagents;
        }
    }

    /// 生成 `/health` 响应。
    pub fn health(&self) -> HealthResponse {
        let (active_turns, active_processes, active_subagents) = self
            .inner
            .state
            .lock()
            .map(|st| (st.active.len(), st.active_processes, st.active_subagents))
            .unwrap_or((0, 0, 0));
        HealthResponse {
            ok: true,
            pid: std::process::id(),
            protocol_version: DAEMON_PROTOCOL_VERSION,
            binary_fingerprint: self.inner.binary_fingerprint.clone(),
            db_path: self.inner.db_path.to_string_lossy().into_owned(),
            active_turns,
            active_processes,
            active_subagents,
            connected_clients: self.inner.bus.subscriber_count(),
            draining: self.is_draining(),
            current_seq: self.inner.bus.current_seq(),
        }
    }

    /// 生成 `GET /api/sessions/active` 原子快照（含单调 `seq`）。
    pub fn active_sessions(&self) -> ActiveSessionsResponse {
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let seq = self.inner.bus.current_seq();
        let sessions: Vec<SessionActivitySummary> = st
            .active
            .values()
            .map(|run| run.live.to_activity_summary())
            .collect();
        ActiveSessionsResponse { seq, sessions }
    }

    /// 生成 `GET /api/sessions/:id/snapshot` 原子水合包（含 `snapshot_seq`）。
    pub fn session_snapshot(&self, session_id: &str) -> SessionSnapshotResponse {
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let snapshot_seq = self.inner.bus.current_seq();
        let live = st.active.get(session_id).map(|run| run.live.to_snapshot());
        let pending_async_asks = st
            .pending_async_asks
            .get(session_id)
            .cloned()
            .unwrap_or_default();
        SessionSnapshotResponse {
            snapshot_seq,
            session_id: session_id.to_string(),
            live,
            pending_async_asks,
        }
    }

    /// 向无头执行引擎提交一轮真实 Native/Hybrid 对话。
    pub async fn dispatch_start_turn(
        &self,
        session_id: Option<String>,
        req: StartTurnRequest,
    ) -> Result<StartTurnResponse, CoordinatorError> {
        let tx = self
            .inner
            .engine_tx
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| CoordinatorError::Internal("daemon engine not attached".into()))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(engine::EngineCommand::StartTurn {
            session_id,
            req: Box::new(req),
            reply: reply_tx,
        })
        .map_err(|_| CoordinatorError::Internal("daemon engine stopped".into()))?;
        reply_rx
            .await
            .map_err(|_| CoordinatorError::Internal("daemon engine dropped reply".into()))?
    }

    /// 登记一轮新的活跃执行，返回 `(StartTurnResponse, cancel_rx, steer_rx)`。
    #[allow(clippy::too_many_arguments)]
    pub fn begin_run(
        &self,
        session_id: String,
        workspace: String,
        title: String,
        user_message_id: String,
        user_text: String,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
        started_at_ms: i64,
        env: ClientTurnEnv,
        acquire_file_lock: bool,
    ) -> Result<
        (
            StartTurnResponse,
            watch::Receiver<bool>,
            mpsc::UnboundedReceiver<SteerCommand>,
        ),
        CoordinatorError,
    > {
        let initial_work_mode = LiveWorkModeSnapshot {
            work_mode: env.work_mode,
            ..Default::default()
        };
        self.begin_run_with_reports(
            session_id,
            workspace,
            title,
            user_message_id,
            user_text,
            Vec::new(),
            None,
            None,
            None,
            assistant_message_id,
            assistant_sequence,
            model,
            started_at_ms,
            env,
            initial_work_mode,
            acquire_file_lock,
        )
    }

    /// 登记一轮新的活跃执行（可选携带 `user_attachments`、`subagent_report_json`、`turn_context`
    /// 与初始工作模式快照，在发布启动事件之前完成 `live` 初始化）。
    #[allow(clippy::too_many_arguments)]
    pub fn begin_run_with_reports(
        &self,
        session_id: String,
        workspace: String,
        title: String,
        user_message_id: String,
        user_text: String,
        user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
        subagent_report_json: Option<String>,
        turn_context: Option<String>,
        model_switch: Option<crate::db::chat::ModelSwitchRecord>,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
        started_at_ms: i64,
        env: ClientTurnEnv,
        initial_work_mode: LiveWorkModeSnapshot,
        acquire_file_lock: bool,
    ) -> Result<
        (
            StartTurnResponse,
            watch::Receiver<bool>,
            mpsc::UnboundedReceiver<SteerCommand>,
        ),
        CoordinatorError,
    > {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if st.active.contains_key(&session_id) {
            return Err(CoordinatorError::Busy("Session busy".into()));
        }
        let guard = if acquire_file_lock {
            match crate::platform::try_lock_session(&session_id) {
                Ok(Some(g)) => Some(g),
                Ok(None) => return Err(CoordinatorError::Busy("Session busy".into())),
                Err(err) => {
                    tracing::warn!(%err, session = %session_id, "session file lock unavailable");
                    None
                }
            }
        } else {
            None
        };
        let generation = self.inner.next_generation.fetch_add(1, Ordering::SeqCst);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (steer_tx, steer_rx) = mpsc::unbounded_channel();
        let mut live = LiveTurnBuffer::new(
            session_id.clone(),
            workspace.clone(),
            title.clone(),
            generation,
            user_message_id.clone(),
            user_text.clone(),
            assistant_message_id.clone(),
            assistant_sequence,
            model.clone(),
            started_at_ms,
        );
        live.user_attachments = user_attachments.clone();
        live.subagent_report_json = subagent_report_json.clone();
        live.turn_context = turn_context.clone();
        live.model_switch = model_switch.clone();
        live.work_mode = initial_work_mode.work_mode;
        live.work_mode_epoch = initial_work_mode.work_mode_epoch;
        live.plan_bound_docs = initial_work_mode.plan_bound_docs;
        live.pending_build_review = initial_work_mode.pending_build_review;
        st.active.insert(
            session_id.clone(),
            ActiveSessionRun {
                live,
                cancel_tx,
                attention_senders: HashMap::new(),
                steer_tx,
                _env: env,
                _session_guard: guard,
            },
        );
        let record_history = subagent_report_json.is_none()
            && !crate::app::state::is_synthetic_report_history_text(&user_text);
        let seq = self
            .inner
            .bus
            .publish(DaemonEvent::SessionExecutionStarted {
                session_id: session_id.clone(),
                workspace,
                title: title.clone(),
                generation,
                user_message_id: user_message_id.clone(),
                user_text: user_text.clone(),
                user_attachments: user_attachments.clone(),
                subagent_report_json,
                turn_context: turn_context.clone(),
                model_switch: model_switch.clone().map(Box::new),
                assistant_message_id: assistant_message_id.clone(),
                assistant_sequence,
                model,
                started_at_ms,
            });
        Ok((
            StartTurnResponse {
                session_id,
                generation,
                assistant_message_id,
                assistant_sequence,
                user_message_id,
                user_text,
                user_attachments,
                title,
                seq,
                record_history,
                turn_context,
                model_switch,
            },
            cancel_rx,
            steer_rx,
        ))
    }

    /// 返回活跃会话当前投影中的 `assistant_message_id`（用于检测流中 steer/汇报分段切换）。
    pub fn active_assistant_id(&self, session_id: &str) -> Option<String> {
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        st.active
            .get(session_id)
            .map(|r| r.live.assistant_message_id.clone())
    }

    /// 流中 steer / 忙碌期后台汇报分段切换：轮转内存投影并广播 `TurnSegmentStarted`。
    #[allow(clippy::too_many_arguments)]
    pub fn begin_turn_segment(
        &self,
        session_id: &str,
        sealed_assistant_id: String,
        user_message_id: String,
        user_text: String,
        user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
        subagent_report_json: Option<String>,
        is_steered: bool,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
        consumed_steers: usize,
        consumed_steer_ids: Vec<String>,
        sealed_stats: SealedSegmentStats,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        let generation = run.live.generation;
        let effective_model = model.or_else(|| run.live.model.clone());
        run.live.rotate_segment(
            user_message_id.clone(),
            user_text.clone(),
            user_attachments.clone(),
            subagent_report_json.clone(),
            is_steered,
            assistant_message_id.clone(),
            assistant_sequence,
            effective_model.clone(),
        );
        self.inner.bus.publish(DaemonEvent::TurnSegmentStarted {
            session_id: session_id.to_string(),
            generation,
            sealed_assistant_id,
            user_message_id,
            user_text,
            user_attachments,
            subagent_report_json,
            is_steered,
            assistant_message_id,
            assistant_sequence,
            model: effective_model,
            consumed_steers,
            consumed_steer_ids,
            sealed_input_tokens: sealed_stats.input_tokens,
            sealed_output_tokens: sealed_stats.output_tokens,
            sealed_cache_read_tokens: sealed_stats.cache_read_tokens,
            sealed_turn_output_tokens: sealed_stats.turn_output_tokens,
            sealed_decode_ms: sealed_stats.decode_ms,
        });
    }

    /// 推送一段流式正文/思考增量并同步写入内存投影与 SSE 总线。
    pub fn apply_part_delta(
        &self,
        session_id: &str,
        position: i64,
        kind: &str,
        delta: String,
        completed_at_ms: Option<i64>,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        let now = crate::db::now_ms();
        run.live
            .apply_part_delta(position, kind, &delta, now, completed_at_ms);
        self.inner.bus.publish(DaemonEvent::PartDelta {
            session_id: session_id.to_string(),
            generation: run.live.generation,
            assistant_message_id: run.live.assistant_message_id.clone(),
            position,
            kind: kind.to_string(),
            delta,
            completed_at_ms,
        });
    }

    /// 广播空闲/轮末独立上下文注入卡片落盘或合并，客户端立即在消息列表末尾展示。
    pub fn emit_standalone_context_injection(
        &self,
        session_id: &str,
        id: String,
        sequence: i64,
        content: String,
    ) {
        self.inner
            .bus
            .publish(DaemonEvent::StandaloneContextInjectionUpserted {
                session_id: session_id.to_string(),
                id,
                sequence,
                content,
            });
    }

    /// 推送轮中工具边界上下文注入并同步写入内存投影与 SSE 总线。
    pub fn apply_context_injection(
        &self,
        session_id: &str,
        id: String,
        position: i64,
        content: String,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        run.live
            .apply_context_injection(super::protocol::LiveContextInjectionSnapshot {
                id: id.clone(),
                position,
                content: content.clone(),
            });
        self.inner
            .bus
            .publish(DaemonEvent::ContextInjectionAppended {
                session_id: session_id.to_string(),
                generation: run.live.generation,
                assistant_message_id: run.live.assistant_message_id.clone(),
                id,
                position,
                content,
            });
    }

    /// 推送工具状态变更并同步写入内存投影与 SSE 总线。
    pub fn apply_tool_update(&self, session_id: &str, tool: LiveToolSnapshot) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        run.live.upsert_tool(tool.clone());
        self.inner.bus.publish(DaemonEvent::ToolUpdated {
            session_id: session_id.to_string(),
            generation: run.live.generation,
            assistant_message_id: run.live.assistant_message_id.clone(),
            tool,
        });
    }

    /// 更新阶段文案与输出 token 统计。
    pub fn apply_phase(&self, session_id: &str, phase_label: String, output_tokens: u64) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        run.live.set_phase(phase_label.clone(), output_tokens);
        self.inner.bus.publish(DaemonEvent::LoadingPhaseUpdated {
            session_id: session_id.to_string(),
            generation: run.live.generation,
            phase_label,
            output_tokens,
        });
    }

    /// 更新并广播当前轮次最新一步的上下文 token 占用与分项估算（总数与内容均未变化时跳过广播）。
    pub fn emit_context_usage(
        &self,
        session_id: &str,
        context_tokens: u64,
        context_usage: Option<crate::db::chat::ContextUsageView>,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        if !run.live.set_context_usage(context_tokens, context_usage) {
            return;
        }
        self.inner.bus.publish(DaemonEvent::ContextUsageUpdated {
            session_id: session_id.to_string(),
            generation: run.live.generation,
            context_tokens,
            context_usage,
        });
    }

    /// 广播会话族费用已入账（不依赖 run 仍处于活跃表，支持末笔取消/子代理/BTW 异步补齐）。
    pub fn emit_session_cost_changed(&self, session_id: &str) {
        self.inner.bus.publish(DaemonEvent::SessionCostChanged {
            session_id: session_id.to_string(),
        });
    }

    /// 广播子 Agent 状态或消息增量更新（供客户端刷新 `Agents` 面板与子会话视图）。
    pub fn emit_subagent_updated(&self, parent_session_id: &str, child_session_id: &str) {
        self.inner.bus.publish(DaemonEvent::SubagentUpdated {
            parent_session_id: parent_session_id.to_string(),
            child_session_id: child_session_id.to_string(),
        });
    }

    /// 广播外部 ACP Agent 状态或实时 transcript 更新（供客户端实时刷新 `External` 面板与卡片）。
    pub fn emit_external_agent_updated(&self, parent_session_id: &str, agent_id: &str) {
        self.inner.bus.publish(DaemonEvent::ExternalAgentUpdated {
            parent_session_id: parent_session_id.to_string(),
            agent_id: agent_id.to_string(),
        });
    }

    /// 仅更新内存实时投影中的工作模式快照（不广播 SSE，供轮次初始化对齐）。
    pub fn sync_live_work_mode(
        &self,
        session_id: &str,
        work_mode: crate::chat::work_mode::WorkMode,
        work_mode_epoch: u64,
        bound_docs: Vec<String>,
        pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(run) = st.active.get_mut(session_id) {
            run.live.work_mode = work_mode;
            run.live.work_mode_epoch = work_mode_epoch;
            run.live.plan_bound_docs = bound_docs;
            run.live.pending_build_review = pending_build_review;
        }
    }

    /// 后台自动标题落库成功后同步活跃 run 的内存标题并广播 `SessionMetadataChanged`（不刷新 `updated_at_ms`）。
    ///
    /// 持 `self.inner.state` 锁复核 DB 当前标题并串行发布事件，防止与并发 REST `rename_session`
    /// 产生 TOCTOU 竞态导致旧自动标题反向覆盖用户手动重命名。
    pub fn notify_session_title_updated(&self, workspace: &Path, session_id: &str, title: &str) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Ok(db) = Database::open(&self.inner.db_path)
            && let Ok(Some(current_title)) = db.chat_session_title(workspace, session_id)
            && current_title.trim() != trimmed
        {
            return;
        }
        if let Some(run) = st.active.get_mut(session_id) {
            run.live.title = trimmed.to_string();
        }
        let _ = self.inner.bus.publish(DaemonEvent::SessionMetadataChanged {
            session_id: session_id.to_string(),
            workspace: workspace.to_string_lossy().into_owned(),
            title: Some(trimmed.to_string()),
            is_favorite: None,
            favorited_at_ms: None,
            updated_at_ms: None,
        });
    }

    /// 广播自动压缩或轻量工具清理卡片更新，供已附着 TUI 实时展示并同步 revision / 上下文占用。
    pub fn emit_compact_notice_updated(
        &self,
        session_id: &str,
        notice: crate::app::state::CompactNoticeView,
        revision: Option<u64>,
        clear_context_tokens: bool,
    ) {
        if clear_context_tokens || notice.trim_anchor.is_some() {
            let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(run) = st.active.get_mut(session_id) {
                if clear_context_tokens {
                    run.live.context_tokens = None;
                    run.live.context_usage = None;
                }
                if notice.trim_anchor.is_some() {
                    run.live.upsert_trim_notice(notice.clone());
                }
            }
        }
        self.inner.bus.publish(DaemonEvent::CompactNoticeUpdated {
            session_id: session_id.to_string(),
            notice,
            revision,
            clear_context_tokens,
        });
    }

    /// 广播会话工作模式（Plan / Build）与待审提案变化，并同步写入内存实时投影。
    ///
    /// 同一会话活跃轮内拒绝更小 epoch；同 epoch 下若模式冲突或出现不同待审请求竞争，
    /// 以 SQLite 权威快照为准而非到达顺序。
    pub fn emit_work_mode_updated(
        &self,
        session_id: &str,
        work_mode: crate::chat::work_mode::WorkMode,
        work_mode_epoch: u64,
        bound_docs: Vec<String>,
        pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
        open_review_panel: bool,
    ) {
        self.emit_work_mode_updated_inner(
            session_id,
            work_mode,
            work_mode_epoch,
            bound_docs,
            pending_build_review,
            open_review_panel,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_work_mode_updated_inner(
        &self,
        session_id: &str,
        mut work_mode: crate::chat::work_mode::WorkMode,
        mut work_mode_epoch: u64,
        mut bound_docs: Vec<String>,
        mut pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
        mut open_review_panel: bool,
        mut authoritative: bool,
    ) {
        let needs_db_reconcile = {
            let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(run) = st.active.get_mut(session_id) {
                if work_mode_epoch < run.live.work_mode_epoch {
                    return;
                }
                let same_epoch_mode_conflict =
                    work_mode_epoch == run.live.work_mode_epoch && run.live.work_mode != work_mode;
                let same_epoch_review_conflict = work_mode_epoch == run.live.work_mode_epoch
                    && match (
                        run.live.pending_build_review.as_ref(),
                        pending_build_review.as_ref(),
                    ) {
                        (Some(existing), Some(incoming)) => {
                            existing.request_id != incoming.request_id
                        }
                        _ => false,
                    };
                if same_epoch_mode_conflict || same_epoch_review_conflict {
                    true
                } else {
                    run.live.work_mode = work_mode;
                    run.live.work_mode_epoch = work_mode_epoch;
                    run.live.plan_bound_docs = bound_docs.clone();
                    run.live.pending_build_review = pending_build_review.clone();
                    false
                }
            } else {
                false
            }
        };
        if needs_db_reconcile {
            if let Ok(db) = Database::open(&self.inner.db_path)
                && let Ok(wm) = db.session_work_mode(session_id)
            {
                let incoming_id = pending_build_review.as_ref().map(|r| r.request_id.as_str());
                let db_id = wm.pending_review.as_ref().map(|r| r.request_id.as_str());
                open_review_panel = open_review_panel && incoming_id == db_id && db_id.is_some();
                work_mode = wm.mode;
                work_mode_epoch = wm.epoch;
                bound_docs = wm.bound_docs;
                pending_build_review = wm.pending_review;
                authoritative = true;
                let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(run) = st.active.get_mut(session_id) {
                    if work_mode_epoch < run.live.work_mode_epoch {
                        return;
                    }
                    run.live.work_mode = work_mode;
                    run.live.work_mode_epoch = work_mode_epoch;
                    run.live.plan_bound_docs = bound_docs.clone();
                    run.live.pending_build_review = pending_build_review.clone();
                }
            } else {
                return;
            }
        }
        self.inner.bus.publish(DaemonEvent::WorkModeUpdated {
            session_id: session_id.to_string(),
            work_mode,
            work_mode_epoch,
            bound_docs,
            pending_build_review,
            open_review_panel,
            authoritative,
        });
    }

    /// 从 SQLite 读取会话权威工作模式并广播给所有已连接客户端（用于 TUI 侧 `/plan`、审批裁决与 `/rewind` 同步）。
    pub fn sync_work_mode_from_db(&self, session_id: &str) -> Result<(), CoordinatorError> {
        let db = Database::open(&self.inner.db_path)
            .map_err(|e| CoordinatorError::Internal(format!("open db failed: {e}")))?;
        let wm = db
            .session_work_mode(session_id)
            .map_err(|e| CoordinatorError::Internal(format!("load work_mode failed: {e}")))?;
        self.emit_work_mode_updated_inner(
            session_id,
            wm.mode,
            wm.epoch,
            wm.bound_docs,
            wm.pending_review,
            false,
            true,
        );
        Ok(())
    }

    /// 挂起一条人工介入请求（沙箱审批 / `ask` 提问），返回等待回执的 `oneshot::Receiver`。
    pub fn raise_attention(
        &self,
        session_id: &str,
        request_id: String,
        prompt: AttentionPrompt,
    ) -> Option<oneshot::Receiver<AttentionReply>> {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let run = st.active.get_mut(session_id)?;
        let (tx, rx) = oneshot::channel();
        run.live.raise_attention(request_id.clone(), prompt.clone());
        run.attention_senders.insert(request_id.clone(), tx);
        self.inner.bus.publish(DaemonEvent::AttentionRaised {
            session_id: session_id.to_string(),
            workspace: run.live.workspace.clone(),
            title: run.live.title.clone(),
            request_id,
            prompt,
        });
        Some(rx)
    }

    /// 全对等原子仲裁：仅第一个到达的客户端生效，后续重复提交幂等返回 `AlreadyResolved`。
    pub fn resolve_attention(
        &self,
        session_id: &str,
        request_id: &str,
        reply: AttentionReply,
    ) -> ResolveAttentionResult {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return ResolveAttentionResult::SessionNotRunning;
        };
        let Some(tx) = run.attention_senders.remove(request_id) else {
            return ResolveAttentionResult::AlreadyResolved;
        };
        run.live.resolve_attention(request_id);
        let _ = tx.send(reply);
        self.inner.bus.publish(DaemonEvent::AttentionResolved {
            session_id: session_id.to_string(),
            request_id: request_id.to_string(),
        });
        ResolveAttentionResult::Applied
    }

    /// 登记一条异步提问并经 SSE 广播到所有挂载终端（幂等去重，跨轮保留）。
    pub fn record_async_ask(
        &self,
        session_id: &str,
        generation: u64,
        call_id: String,
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let entry = st
            .pending_async_asks
            .entry(session_id.to_string())
            .or_default();
        if entry.iter().any(|item| item.call_id == call_id) {
            return;
        }
        entry.push(PendingAsyncAskSnapshot {
            call_id: call_id.clone(),
            generation,
            questions: questions.clone(),
        });
        drop(st);
        self.inner.bus.publish(DaemonEvent::AsyncAskAdded {
            session_id: session_id.to_string(),
            generation,
            call_id,
            questions,
        });
    }

    /// 消解一条异步提问并广播 `AsyncAskResolved`（`answers == None` 表示显式取消）。
    pub fn resolve_async_ask_state(
        &self,
        session_id: &str,
        call_id: &str,
        submission: Option<crate::chat::tools::ask::AskSubmission>,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let removed = if let Some(list) = st.pending_async_asks.get_mut(session_id) {
            let before = list.len();
            list.retain(|item| item.call_id != call_id);
            let removed = list.len() != before;
            if list.is_empty() {
                st.pending_async_asks.remove(session_id);
            }
            removed
        } else {
            false
        };
        drop(st);
        if removed {
            let (answers, notes, overall_note) = match submission {
                Some(submission) => (
                    Some(submission.answers),
                    submission.notes,
                    submission.overall_note,
                ),
                None => (None, std::collections::BTreeMap::new(), None),
            };
            self.inner.bus.publish(DaemonEvent::AsyncAskResolved {
                session_id: session_id.to_string(),
                call_id: call_id.to_string(),
                answers,
                notes,
                overall_note,
            });
        }
    }

    /// 查询某会话是否仍有未消解的异步提问（用于无头虚拟窗格保活，避免轮次结束后提前回收导致提交 404）。
    pub fn has_pending_async_asks(&self, session_id: &str) -> bool {
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        st.pending_async_asks
            .get(session_id)
            .is_some_and(|list| !list.is_empty())
    }

    /// 查询某会话的指定 `call_id` 是否仍在待答异步提问队列中（用于多终端并发提交幂等去重）。
    pub fn has_pending_async_ask(&self, session_id: &str, call_id: &str) -> bool {
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        st.pending_async_asks
            .get(session_id)
            .is_some_and(|list| list.iter().any(|item| item.call_id == call_id))
    }

    /// 压缩后清空某会话的全部未答异步提问并逐条广播 `AsyncAskResolved(None)`。
    pub fn clear_async_asks(&self, session_id: &str) {
        let removed = {
            let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            st.pending_async_asks.remove(session_id).unwrap_or_default()
        };
        for item in removed {
            self.inner.bus.publish(DaemonEvent::AsyncAskResolved {
                session_id: session_id.to_string(),
                call_id: item.call_id,
                answers: None,
                notes: std::collections::BTreeMap::new(),
                overall_note: None,
            });
        }
    }

    /// `/rewind` 撤销回答注入后，重新把原异步提问登记回待答队列并广播 `AsyncAskAdded`。
    pub fn requeue_async_ask(
        &self,
        session_id: &str,
        call_id: String,
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
    ) {
        self.record_async_ask(session_id, 0, call_id, questions);
    }

    /// 将客户端提交的异步提问答案转发给无头执行引擎（忙时步边界注入，闲时起合成轮）。
    pub async fn answer_async_ask(
        &self,
        session_id: &str,
        call_id: &str,
        req: AsyncAskAnswerRequest,
    ) -> Result<(), CoordinatorError> {
        let tx = self
            .inner
            .engine_tx
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| CoordinatorError::Internal("daemon engine not attached".into()))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(engine::EngineCommand::AnswerAsyncAsk {
            session_id: session_id.to_string(),
            call_id: call_id.to_string(),
            questions: req.questions,
            submission: crate::chat::tools::AskSubmission {
                answers: req.answers,
                notes: req.notes,
                overall_note: req.overall_note,
            },
            reply: reply_tx,
        })
        .map_err(|_| CoordinatorError::Internal("daemon engine stopped".into()))?;
        reply_rx
            .await
            .map_err(|_| CoordinatorError::Internal("daemon engine dropped reply".into()))?
    }

    /// 将客户端显式取消的异步提问转发给无头执行引擎并广播消解。
    pub async fn dismiss_async_ask(
        &self,
        session_id: &str,
        call_id: &str,
    ) -> Result<(), CoordinatorError> {
        let tx = self
            .inner
            .engine_tx
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| CoordinatorError::Internal("daemon engine not attached".into()))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(engine::EngineCommand::DismissAsyncAsk {
            session_id: session_id.to_string(),
            call_id: call_id.to_string(),
            reply: reply_tx,
        })
        .map_err(|_| CoordinatorError::Internal("daemon engine stopped".into()))?;
        reply_rx
            .await
            .map_err(|_| CoordinatorError::Internal("daemon engine dropped reply".into()))?
    }

    /// 向运行中会话注入引导/排队消息。
    pub fn submit_steer(
        &self,
        session_id: &str,
        steer_id: Option<String>,
        text: String,
    ) -> Result<u64, CoordinatorError> {
        if text.trim().is_empty() {
            return Err(CoordinatorError::BadRequest("steer text is empty".into()));
        }
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get(session_id) else {
            return Err(CoordinatorError::NotFound("session is not running".into()));
        };
        let _ = run.steer_tx.send(SteerCommand::Push {
            steer_id,
            text: text.clone(),
        });
        self.inner.steer_notify.notify_one();
        let seq = self.inner.bus.publish(DaemonEvent::SteerAccepted {
            session_id: session_id.to_string(),
            generation: run.live.generation,
            text,
        });
        Ok(seq)
    }

    /// 撤销尚未被 `agent_loop` 消费的 steer：返回 `Ok(true)` 表示已撤销，`Ok(false)` 表示已送达无法撤回。
    pub async fn cancel_steer(
        &self,
        session_id: &str,
        steer_id: String,
    ) -> Result<bool, CoordinatorError> {
        let tx = {
            let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            st.active.get(session_id).map(|run| run.steer_tx.clone())
        };
        let Some(tx) = tx else {
            return Ok(false);
        };
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        if tx
            .send(SteerCommand::Cancel {
                steer_id,
                reply: reply_tx,
            })
            .is_err()
        {
            return Ok(false);
        }
        self.inner.steer_notify.notify_one();
        Ok(reply_rx.await.unwrap_or(false))
    }

    /// 显式取消指定会话的活跃轮次（幂等；同时唤醒所有挂起审批/提问防止死锁）。
    /// 查询某会话在 Daemon 侧运行中的后台 Shell 进程快照与输出尾部。
    pub async fn list_session_processes(
        &self,
        session_id: &str,
        active_process_id: Option<u64>,
    ) -> Result<super::protocol::SessionProcessesResponse, CoordinatorError> {
        let engine_tx = self
            .inner
            .engine_tx
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| CoordinatorError::Internal("daemon engine not running".into()))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        engine_tx
            .send(engine::EngineCommand::ListProcesses {
                session_id: session_id.to_string(),
                active_process_id,
                reply: reply_tx,
            })
            .map_err(|_| CoordinatorError::Internal("daemon engine disconnected".into()))?;
        reply_rx
            .await
            .map_err(|_| CoordinatorError::Internal("daemon engine dropped process reply".into()))
    }

    /// 广播某会话后台运行中 Shell 进程数变化。
    pub fn emit_session_processes_updated(&self, session_id: &str, running_count: usize) {
        self.inner
            .bus
            .publish(DaemonEvent::SessionProcessesUpdated {
                session_id: session_id.to_string(),
                running_count,
            });
    }

    /// 转发后台任务控制指令（停止外部代理/子代理/后台进程、`Ctrl+B` 后台化前台命令）到无头执行引擎。
    pub fn control_background(
        &self,
        session_id: &str,
        req: super::protocol::BackgroundControlRequest,
    ) -> bool {
        if let Ok(guard) = self.inner.engine_tx.lock()
            && let Some(engine_tx) = guard.as_ref()
        {
            return engine_tx
                .send(engine::EngineCommand::BackgroundControl {
                    session_id: session_id.to_string(),
                    req,
                })
                .is_ok();
        }
        false
    }

    pub fn cancel_session(&self, session_id: &str) -> bool {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return false;
        };
        let _ = run.cancel_tx.send(true);
        let drained: Vec<(String, oneshot::Sender<AttentionReply>)> =
            run.attention_senders.drain().collect();
        for (req_id, tx) in drained {
            let prompt = run.live.pending_attentions.remove(&req_id);
            let reply = match prompt {
                Some(AttentionPrompt::SandboxApproval { .. }) => AttentionReply::SandboxApproval {
                    decision: "deny".into(),
                },
                _ => AttentionReply::AskUser {
                    answers: std::collections::BTreeMap::new(),
                    answer: None,
                    notes: std::collections::BTreeMap::new(),
                    overall_note: None,
                    cancelled: true,
                },
            };
            let _ = tx.send(reply);
            self.inner.bus.publish(DaemonEvent::AttentionResolved {
                session_id: session_id.to_string(),
                request_id: req_id,
            });
        }
        if let Ok(guard) = self.inner.engine_tx.lock()
            && let Some(engine_tx) = guard.as_ref()
        {
            let _ = engine_tx.send(engine::EngineCommand::Cancel {
                session_id: session_id.to_string(),
                expected_assistant_message_id: None,
            });
        }
        true
    }

    /// 受保护的定向取消（供未答快速撤回专用）：
    /// 在同一把状态锁内校验 `generation`、`assistant_message_id`、无待决交互、无非空正文且无工具，
    /// 任一不符返回 `false` 且绝不取消当前轮次。
    pub fn cancel_session_if_matches(
        &self,
        session_id: &str,
        expected_generation: u64,
        expected_assistant_message_id: &str,
    ) -> bool {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return false;
        };
        let answered = run
            .live
            .parts
            .iter()
            .any(|p| p.kind == "text" && !p.content.trim().is_empty())
            || !run.live.tools.is_empty();
        if run.live.generation != expected_generation
            || run.live.assistant_message_id != expected_assistant_message_id
            || run.live.is_steered
            || !run.live.pending_attentions.is_empty()
            || answered
        {
            return false;
        }
        let _ = run.cancel_tx.send(true);
        if let Ok(guard) = self.inner.engine_tx.lock()
            && let Some(engine_tx) = guard.as_ref()
        {
            let _ = engine_tx.send(engine::EngineCommand::Cancel {
                session_id: session_id.to_string(),
                expected_assistant_message_id: Some(expected_assistant_message_id.to_string()),
            });
        }
        true
    }

    /// 结算并释放活跃轮次（释放内存投影与跨进程锁，广播 `SessionExecutionSettled`）。
    #[allow(clippy::too_many_arguments)]
    pub fn settle_run(
        &self,
        session_id: &str,
        status: String,
        stop_reason: Option<String>,
        error_code: Option<String>,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        cost_usd: Option<f64>,
        revision: i64,
    ) {
        self.settle_run_with_stats(
            session_id,
            status,
            stop_reason,
            error_code,
            input_tokens,
            output_tokens,
            None,
            None,
            cost_usd,
            revision,
        );
    }

    /// 结算并释放活跃轮次（附加 `cache_read_tokens` 与 `duration_ms` 避免统计条闪跳或缺失）。
    #[allow(clippy::too_many_arguments)]
    pub fn settle_run_with_stats(
        &self,
        session_id: &str,
        status: String,
        stop_reason: Option<String>,
        error_code: Option<String>,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        cache_read_tokens: Option<i64>,
        duration_ms: Option<i64>,
        cost_usd: Option<f64>,
        revision: i64,
    ) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.remove(session_id) else {
            return;
        };
        self.inner
            .bus
            .publish(DaemonEvent::SessionExecutionSettled {
                session_id: session_id.to_string(),
                generation: run.live.generation,
                assistant_message_id: run.live.assistant_message_id,
                status,
                stop_reason,
                error_code,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                duration_ms,
                cost_usd,
                revision,
            });
    }

    /// 切换或设置会话收藏（写 SQLite v49，不改 `updated_at_ms`，广播 `SessionMetadataChanged`）。
    pub fn set_favorite(
        &self,
        workspace: &Path,
        session_id: &str,
        target: Option<bool>,
    ) -> Result<FavoriteResponse, CoordinatorError> {
        let db = Database::open(&self.inner.db_path)
            .map_err(|e| CoordinatorError::Internal(format!("open db failed: {e}")))?;
        let state = db
            .set_session_favorite(workspace, session_id, target)
            .map_err(|e| CoordinatorError::Internal(format!("set favorite failed: {e}")))?
            .ok_or_else(|| CoordinatorError::NotFound("session not found".into()))?;
        let seq = self.inner.bus.publish(DaemonEvent::SessionMetadataChanged {
            session_id: session_id.to_string(),
            workspace: workspace.to_string_lossy().into_owned(),
            title: None,
            is_favorite: Some(state.is_favorite),
            favorited_at_ms: Some(state.favorited_at_ms),
            updated_at_ms: None,
        });
        Ok(FavoriteResponse {
            session_id: session_id.to_string(),
            is_favorite: state.is_favorite,
            favorited_at_ms: state.favorited_at_ms,
            seq,
        })
    }

    /// 重命名会话（不改 `updated_at_ms`，若会话正在运行同步更新内存标题并广播）。
    pub fn rename_session(
        &self,
        workspace: &Path,
        session_id: &str,
        title: &str,
    ) -> Result<u64, CoordinatorError> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(CoordinatorError::BadRequest("title cannot be empty".into()));
        }
        let db = Database::open(&self.inner.db_path)
            .map_err(|e| CoordinatorError::Internal(format!("open db failed: {e}")))?;
        db.rename_chat_session(workspace, session_id, trimmed)
            .map_err(|e| match e {
                crate::db::DbError::SessionMissing | crate::db::DbError::WorkspaceMissing => {
                    CoordinatorError::NotFound("session not found".into())
                }
                other => CoordinatorError::Internal(format!("rename failed: {other}")),
            })?;
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(run) = st.active.get_mut(session_id) {
            run.live.title = trimmed.to_string();
        }
        let seq = self.inner.bus.publish(DaemonEvent::SessionMetadataChanged {
            session_id: session_id.to_string(),
            workspace: workspace.to_string_lossy().into_owned(),
            title: Some(trimmed.to_string()),
            is_favorite: None,
            favorited_at_ms: None,
            updated_at_ms: None,
        });
        Ok(seq)
    }

    /// 删除会话：若会话正在运行则拒绝返回 `409 Session busy`，否则删库并广播 `SessionDeleted`。
    pub fn delete_session(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<u64, CoordinatorError> {
        {
            let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.active.contains_key(session_id) {
                return Err(CoordinatorError::Busy("Session busy".into()));
            }
        }
        let db = Database::open(&self.inner.db_path)
            .map_err(|e| CoordinatorError::Internal(format!("open db failed: {e}")))?;
        db.delete_chat_session(workspace, session_id)
            .map_err(|e| match e {
                crate::db::DbError::SessionMissing | crate::db::DbError::WorkspaceMissing => {
                    CoordinatorError::NotFound("session not found".into())
                }
                other => CoordinatorError::Internal(format!("delete failed: {other}")),
            })?;
        if let Ok(mut st) = self.inner.state.lock() {
            st.pending_async_asks.remove(session_id);
        }
        let seq = self.inner.bus.publish(DaemonEvent::SessionDeleted {
            session_id: session_id.to_string(),
            workspace: workspace.to_string_lossy().into_owned(),
        });
        Ok(seq)
    }
}

#[cfg(test)]
mod tests;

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
use super::live_state::LiveTurnBuffer;
use super::protocol::{
    ActiveSessionsResponse, AttentionPrompt, AttentionReply, ClientTurnEnv,
    DAEMON_PROTOCOL_VERSION, DaemonEvent, FavoriteResponse, HealthResponse, LiveToolSnapshot,
    SessionActivitySummary, SessionSnapshotResponse, StartTurnRequest, StartTurnResponse,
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
            }),
        }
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
        SessionSnapshotResponse {
            snapshot_seq,
            session_id: session_id.to_string(),
            live,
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
        self.begin_run_with_reports(
            session_id,
            workspace,
            title,
            user_message_id,
            user_text,
            Vec::new(),
            None,
            None,
            assistant_message_id,
            assistant_sequence,
            model,
            started_at_ms,
            env,
            acquire_file_lock,
        )
    }

    /// 登记一轮新的活跃执行（可选携带 `user_attachments`、`subagent_report_json` 与 `turn_context` 供 TUI 立即渲染）。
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
        let record_history = subagent_report_json.is_none();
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

    /// 更新并广播当前轮次最新一步的上下文 token 占用（值未变化时跳过广播）。
    pub fn emit_context_usage(&self, session_id: &str, context_tokens: u64) {
        let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get_mut(session_id) else {
            return;
        };
        if !run.live.set_context_tokens(context_tokens) {
            return;
        }
        self.inner.bus.publish(DaemonEvent::ContextUsageUpdated {
            session_id: session_id.to_string(),
            generation: run.live.generation,
            context_tokens,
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

    /// 非阻塞广播 Preview 发布事件：只推送到 SSE 总线通知客户端，不挂起 `pending_attentions`，
    /// 避免运行中会话误报 `NeedsInput` 或在轮次结算后产生 404 回执路径。
    pub fn publish_preview_event(
        &self,
        session_id: &str,
        request_id: String,
        prompt: AttentionPrompt,
    ) {
        let st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(run) = st.active.get(session_id) else {
            return;
        };
        let workspace = run.live.workspace.clone();
        let title = run.live.title.clone();
        drop(st);
        self.inner.bus.publish(DaemonEvent::AttentionRaised {
            session_id: session_id.to_string(),
            workspace,
            title,
            request_id,
            prompt,
        });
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
                Some(AttentionPrompt::Preview { .. }) => AttentionReply::Preview {
                    submission_json: None,
                    cancelled: true,
                },
                _ => AttentionReply::AskUser {
                    answer: None,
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
        if let Ok(mut st) = self.inner.state.lock()
            && let Some(run) = st.active.get_mut(session_id)
        {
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
        let seq = self.inner.bus.publish(DaemonEvent::SessionDeleted {
            session_id: session_id.to_string(),
            workspace: workspace.to_string_lossy().into_owned(),
        });
        Ok(seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::bus::decode_sse_data;
    use crate::db::chat::ModelSnapshot;

    fn temp_db_path(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lx-daemon-coord-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir.join("lx.db")
    }

    #[tokio::test]
    async fn concurrent_attention_reply_is_atomic_first_wins() {
        let db_path = temp_db_path("attention");
        let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
        let (_resp, _cancel, _steer) = coord
            .begin_run(
                "s1".into(),
                "/ws".into(),
                "Work".into(),
                "u1".into(),
                "hi".into(),
                "a1".into(),
                1,
                None,
                1000,
                ClientTurnEnv::default(),
                false,
            )
            .expect("begin");

        let rx = coord
            .raise_attention(
                "s1",
                "req-1".into(),
                AttentionPrompt::SandboxApproval {
                    command_preview: "cargo test".into(),
                    reason: "write".into(),
                    cwd: "/ws".into(),
                },
            )
            .expect("rx");

        let first = coord.resolve_attention(
            "s1",
            "req-1",
            AttentionReply::SandboxApproval {
                decision: "allow_once".into(),
            },
        );
        let second = coord.resolve_attention(
            "s1",
            "req-1",
            AttentionReply::SandboxApproval {
                decision: "deny".into(),
            },
        );
        assert_eq!(first, ResolveAttentionResult::Applied);
        assert_eq!(second, ResolveAttentionResult::AlreadyResolved);
        assert_eq!(
            rx.await.expect("reply"),
            AttentionReply::SandboxApproval {
                decision: "allow_once".into(),
            }
        );
        let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
    }

    #[tokio::test]
    async fn begin_run_rejects_duplicate_and_delete_rejects_busy() {
        let db_path = temp_db_path("busy");
        let ws = Path::new("/tmp/ws-coord");
        {
            let db = Database::open(&db_path).expect("db");
            db.ensure_workspace(ws).expect("ws");
            db.begin_turn(
                ws,
                None,
                "hello",
                &ModelSnapshot {
                    provider: "p".into(),
                    model: "m".into(),
                    variant: None,
                },
            )
            .expect("seed");
        }
        let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
        let (_r1, mut cancel_rx, _steer) = coord
            .begin_run(
                "s-busy".into(),
                ws.to_string_lossy().into_owned(),
                "Title".into(),
                "u1".into(),
                "hi".into(),
                "a1".into(),
                1,
                None,
                1000,
                ClientTurnEnv::default(),
                false,
            )
            .expect("begin 1");

        let dup = coord.begin_run(
            "s-busy".into(),
            ws.to_string_lossy().into_owned(),
            "Title".into(),
            "u2".into(),
            "hi2".into(),
            "a2".into(),
            2,
            None,
            1001,
            ClientTurnEnv::default(),
            false,
        );
        assert!(matches!(dup, Err(CoordinatorError::Busy(_))));

        assert!(matches!(
            coord.delete_session(ws, "s-busy"),
            Err(CoordinatorError::Busy(_))
        ));

        let rx = coord
            .raise_attention(
                "s-busy",
                "ask-1".into(),
                AttentionPrompt::AskUser {
                    question: "ok?".into(),
                    options: vec![],
                    allow_custom: true,
                },
            )
            .expect("rx");
        assert!(coord.cancel_session("s-busy"));
        assert!(*cancel_rx.borrow_and_update());
        assert_eq!(
            rx.await.expect("woken"),
            AttentionReply::AskUser {
                answer: None,
                cancelled: true,
            }
        );

        coord.settle_run(
            "s-busy",
            "interrupted".into(),
            Some("cancelled".into()),
            None,
            None,
            None,
            None,
            1,
        );
        assert!(coord.is_work_idle());
        let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
    }

    #[tokio::test]
    async fn favorite_and_rename_persist_and_publish_metadata_events() {
        let db_path = temp_db_path("meta");
        let ws = Path::new("/tmp/ws-meta");
        let sid = {
            let db = Database::open(&db_path).expect("db");
            db.ensure_workspace(ws).expect("ws");
            db.begin_turn(
                ws,
                None,
                "initial",
                &ModelSnapshot {
                    provider: "p".into(),
                    model: "m".into(),
                    variant: None,
                },
            )
            .expect("seed")
            .session_id
        };

        let coord = SessionCoordinator::new(db_path.clone(), EventFeed::default());
        let (mut sub, _) = coord.bus().subscribe(1, "fp");

        let fav = coord.set_favorite(ws, &sid, Some(true)).expect("fav");
        assert!(fav.is_favorite);
        let frame1 = sub.recv().await.expect("frame1");
        let env1 = decode_sse_data(frame1.trim()).expect("env1");
        assert!(matches!(
            env1.event,
            DaemonEvent::SessionMetadataChanged {
                is_favorite: Some(true),
                ..
            }
        ));

        coord.rename_session(ws, &sid, "Renamed").expect("rename");
        let frame2 = sub.recv().await.expect("frame2");
        let env2 = decode_sse_data(frame2.trim()).expect("env2");
        assert!(matches!(
            env2.event,
            DaemonEvent::SessionMetadataChanged {
                title: Some(ref t),
                ..
            } if t == "Renamed"
        ));

        let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
    }
}

//! Hybrid 外部 ACP Agent 事件层编排入口：状态存储、异步事件、生命周期与退出回收。
//!
//! 本模块维护独立于原生 `subagents` 与 `ChatStreams.approvals` 的运行时句柄池
//! （[`HybridRuntimeStore`]），确保：
//! - 外部子进程启动/恢复在后台任务完成，绝不阻塞主事件循环；
//! - 审批请求按当前窗格 `SandboxMode` 桥接至 `pane.lx.approvals`；
//! - 所有关闭与退出路径在有界超时内并行收割，绝不遗留孤儿进程。

pub(crate) mod elicitation;
pub(crate) mod lifecycle;
pub(crate) mod model;
pub(crate) mod permission;
pub(crate) mod pool;
pub(crate) mod settle;
pub(crate) mod snapshot;
pub(crate) mod spawn_resume;
pub(crate) mod stream;
pub(crate) mod sync;
pub(crate) mod wait;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot, watch};

use crate::app::state::{AppState, ExternalAgentRunView, ExternalWaitingKind, RequestKey};
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::acp::AcpElicitationDecision;
use crate::chat::hybrid::{
    AcpClient, AcpEvent, AcpModelConfig, AcpModelOption, ExternalAgentCatalogEntry,
    ExternalAgentItemView, ExternalAgentStatus, ExternalTranscriptItem, HybridOp, HybridOutcome,
    discover_catalog,
};
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use self::elicitation::{PendingExternalElicitation, PendingExternalUrl};
use self::permission::PendingExternalApproval;
use self::wait::PendingExternalWait;
use super::ChatStreams;

/// 应用退出时并行关闭所有外部 ACP 子进程的总超时预算（毫秒）。
const EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(2_500);

/// 后台 `spawn` / `resume` 握手就绪后的客户端包装（规避 `AcpClient` 无 `Debug` 实现）。
pub struct PreparedAcpClient {
    pub(crate) client: Arc<AcpClient>,
    pub(crate) acp_session_id: String,
    /// `session/new` / `session/load`（及显式 `set_config_option`）返回的模型配置。
    pub(crate) model_config: Option<AcpModelConfig>,
    /// 若请求了预设/恢复模型，远端 `session_set_model` 是否执行成功（未请求时为 `true`）。
    pub(crate) model_applied: bool,
    pub(crate) event_rx: mpsc::UnboundedReceiver<AcpEvent>,
}

impl fmt::Debug for PreparedAcpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedAcpClient")
            .field("acp_session_id", &self.acp_session_id)
            .field("pid", &self.client.pid())
            .field(
                "model_options",
                &self.model_config.as_ref().map(|c| c.options.len()),
            )
            .field("model_applied", &self.model_applied)
            .finish()
    }
}

/// 后台异步 `spawn` 就绪回投载荷。
#[derive(Debug)]
pub struct SpawnReadyPayload {
    pub(crate) pane: PaneId,
    pub(crate) parent_session: String,
    pub(crate) workspace: PathBuf,
    pub(crate) agent_id: String,
    pub(crate) provider: String,
    pub(crate) title: String,
    pub(crate) task: String,
    pub(crate) cwd: String,
    pub(crate) model: Option<String>,
    pub(crate) created_at_ms: i64,
    pub(crate) outcome: Result<PreparedAcpClient, String>,
    pub(crate) reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
}

/// 后台异步 `resume` 就绪回投载荷。
#[derive(Debug)]
pub struct ResumeReadyPayload {
    pub(crate) pane: PaneId,
    pub(crate) parent_session: String,
    pub(crate) workspace: PathBuf,
    pub(crate) record: crate::db::chat::ExternalRunRecord,
    /// 实际用于进程池 `acquire` 的工作目录（回退 `base_cwd` 时与 `record.cwd` 可能不同）。
    pub(crate) pool_cwd: PathBuf,
    pub(crate) outcome: Result<PreparedAcpClient, String>,
    pub(crate) reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
}

/// 经 [`crate::event::AppEvent::HybridAcp`] 投递回主事件循环的外部 Agent 异步事件。
#[derive(Debug)]
pub enum HybridAcpEvent {
    /// 来自 ACP 子进程 stdout 的实时流式事件与退出通知。
    StreamEvent {
        pane: PaneId,
        parent_session: String,
        agent_id: String,
        event: AcpEvent,
    },
    /// 单个 `session/prompt` 轮次结束（返回 `stopReason` 或协议错误）。
    TurnFinished {
        pane: PaneId,
        parent_session: String,
        agent_id: String,
        turn_id: u64,
        result: Result<String, String>,
    },
    /// `hybrid_agent(action="wait")` 后台等待就绪。
    WaitReady { wait_id: u64 },
    /// 后台 `AcpClient::spawn + session/new` 完成。
    SpawnReady(Box<SpawnReadyPayload>),
    /// 后台 `AcpClient::spawn + session/load` 完成。
    ResumeReady(Box<ResumeReadyPayload>),
    /// 后台 `AcpClient::session_set_model` 完成（`hybrid_agent(action="set_model")` 与模型选择器共用）。
    SetModelReady {
        pane: PaneId,
        parent_session: String,
        agent_id: String,
        model: String,
        result: Result<Option<AcpModelConfig>, String>,
        reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
    },
    /// 后台只读探测外部 provider 可选模型与默认模型完成（如 `opencode models`）。
    CatalogProbed(crate::chat::hybrid::ExternalProviderProbe),
}

/// 单个活跃外部 ACP Agent 实例的运行时句柄（仅事件循环独占读写）。
pub(crate) struct ExternalRunHandle {
    pub(crate) parent_pane: PaneId,
    pub(crate) parent_session: String,
    pub(crate) workspace: PathBuf,
    pub(crate) agent_id: String,
    pub(crate) provider: String,
    pub(crate) acp_session_id: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) model: Option<String>,
    pub(crate) status: ExternalAgentStatus,
    pub(crate) started_at_ms: i64,
    pub(crate) completed_at_ms: Option<i64>,
    pub(crate) turn_id: u64,
    pub(crate) client: Arc<AcpClient>,
    pub(crate) turn_flush_tx: mpsc::UnboundedSender<(u64, Result<String, String>)>,
    pub(crate) done: watch::Sender<bool>,
    pub(crate) transcript: Vec<ExternalTranscriptItem>,
    pub(crate) current_turn_text: String,
    pub(crate) live_activity: Option<String>,
    pub(crate) last_report: Option<String>,
    pub(crate) error_message: Option<String>,
    /// 外部 Agent 上报的可选模型列表（模型选择器数据源，空表示未上报）。
    pub(crate) available_models: Vec<AcpModelOption>,
    pub(crate) retry_count: u32,
    pub(crate) session_allowed_kinds: HashSet<String>,
    pub(crate) interrupted_by_user: bool,
    /// 当前挂起的人工交互类型（有值时暂停 `wait` 超时并在列表显示 `waiting`）。
    pub(crate) waiting_interaction: Option<ExternalWaitingKind>,
    /// 是否因等待用户审批/提问而暂停 `wait` 倒计时。
    pub(crate) interaction_paused: watch::Sender<bool>,
    /// 进入 `Idle` 状态的时间点（用于 15 分钟空闲自动关闭）。
    pub(crate) idle_since: Option<Instant>,
    /// 进入 `Idle` 时的单调递增序号（与 `idle_since` 共同构成无碰撞 LRU 顺序）。
    pub(crate) idle_seq: u64,
    /// 实际入池使用的工作目录（`resume` 回退 `base_cwd` 时保证释放与入池键一致）。
    pub(crate) pool_cwd: PathBuf,
    /// 最后一次活跃/轮次结束时间戳（毫秒；用于空闲自动关闭或退出回收时冻结 `completed_at_ms`）。
    pub(crate) last_active_at_ms: i64,
    /// 本轮输出/结果是否已被 `hybrid_agent(action="wait")` 交付给主代理。
    /// `spawn`/`send` 置 `false`，`resume` 恢复到 `Idle` 置 `true`，`wait` 结算返回后置 `true`。
    pub(crate) wait_result_delivered: bool,
    /// 运行中收到的排队追问消息（`send` 默认 `delivery="queue"` 时入队，当前轮结束后按 FIFO 自动续跑）。
    pub(crate) queued_messages: std::collections::VecDeque<String>,
    /// 运行中收到的工具边界 steer 消息（`send` + `delivery="steer"`）：
    /// 有在途工具时暂存，待所有在途工具进入终态瞬间立即 `session/cancel` + 续发 `session/prompt`。
    pub(crate) pending_steers: std::collections::VecDeque<String>,
    /// 当前轮正在执行、尚未进入终态的 ACP `tool_call_id` 集合（用于判定安全软切换边界）。
    pub(crate) active_tool_calls: HashSet<String>,
    /// 两阶段串行切换挂起槽：已发出 `session/cancel`，等待旧 `session/prompt` 返回到
    /// `handle_turn_finished` 释放 ACP 单 prompt 锁后再发起的新提示词（彻底杜绝 `-32603`）。
    pub(crate) pending_cancel_replacement: Option<(String, bool)>,
}

impl ExternalRunHandle {
    /// 投影为 App 层展示视图（`TaskPage::External` 与 `@` 列表共用）。
    pub(crate) fn to_run_view(&self) -> ExternalAgentRunView {
        ExternalAgentRunView {
            agent_id: self.agent_id.clone(),
            provider: self.provider.clone(),
            acp_session_id: self.acp_session_id.clone(),
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            model: self.model.clone(),
            status: self.status,
            started_at_ms: self.started_at_ms,
            last_active_at_ms: Some(self.last_active_at_ms),
            completed_at_ms: self.completed_at_ms,
            live_activity: self.live_activity.clone(),
            last_report: self.last_report.clone(),
            error_message: self.error_message.clone(),
            chat: crate::app::state::external_chat(&self.agent_id, &self.transcript, self.status),
            available_models: self.available_models.clone(),
            waiting_interaction: self.waiting_interaction,
            wait_pending_delivery: self.status == ExternalAgentStatus::Running
                || !self.wait_result_delivered,
        }
    }

    /// 投影为工具结果条目视图（`list` / `wait` 输出共用；`stopped_by_user` 必须来自 `user_stopped` 集合）。
    pub(crate) fn to_item_view(&self, stopped_by_user: bool) -> ExternalAgentItemView {
        ExternalAgentItemView {
            agent_id: self.agent_id.clone(),
            provider: self.provider.clone(),
            title: self.title.clone(),
            status: if stopped_by_user {
                "stopped".to_string()
            } else {
                self.status.as_str().to_string()
            },
            acp_session_id: Some(self.acp_session_id.clone()),
            cwd: self.cwd.clone(),
            model: self.model.clone(),
            live_activity: self.live_activity.clone(),
            report: self.last_report.clone(),
            error: self.error_message.clone(),
            stopped_by_user,
        }
    }
}

/// Hybrid 外部 Agent 运行时集中存储（挂载于 [`ChatStreams`]，完全隔离于原生子 agent）。
#[derive(Default)]
pub(crate) struct HybridRuntimeStore {
    /// 存活中的外部 ACP 实例句柄（以 `agent_id` 为键）。
    pub(crate) runs: HashMap<String, ExternalRunHandle>,
    /// 用户主动停止过的外部实例 ID（同原生 `streams.user_stopped`：对模型投影为 `status=stopped` + `stopped_by_user=true`）。
    pub(crate) user_stopped: std::collections::HashSet<String>,
    /// 本进程内已脱离 `runs`（如 `Failed`/`Interrupted`/未交付即空闲回收的 `Completed`）但结果尚未被 `wait` 交付一次的实例（`agent_id -> parent_session`）。
    pub(crate) undelivered_terminal_runs: HashMap<String, String>,
    /// 挂起中的 `wait` 等待任务（以 `wait_id` 为键）。
    pub(crate) pending_waits: HashMap<u64, PendingExternalWait>,
    /// 挂起中的外部权限审批（以 `(PaneId, call_id)` 为键，与 `ChatStreams.approvals` 完全独立）。
    pub(crate) approvals: HashMap<(PaneId, String), PendingExternalApproval>,
    /// 挂起中的外部 ACP `mode: "form"` 提问（以 `(PaneId, call_id)` 为键）。
    pub(crate) elicitations: HashMap<(PaneId, String), PendingExternalElicitation>,
    /// 挂起中的外部 ACP `mode: "url"` 确认（以 `(PaneId, call_id)` 为键）。
    pub(crate) url_elicitations: HashMap<(PaneId, String), PendingExternalUrl>,
    /// 正在后台异步 `spawn` 的占位记录（`agent_id -> (PaneId, parent_session)`），用于并发额度检查与按窗格取消拦截。
    pub(crate) pending_spawns: HashMap<String, (PaneId, String)>,
    /// 正在后台异步 `resume` 的占位记录（`agent_id -> (PaneId, parent_session)`）。
    pub(crate) pending_resumes: HashMap<String, (PaneId, String)>,
    /// 单调递增序列号（用于 `wait_id` 等）。
    pub(crate) next_seq: u64,
    /// 测试注入的 Mock 目录（`None` 时走 `adapters::discover_catalog()`）。
    pub(crate) catalog_override: Option<Vec<ExternalAgentCatalogEntry>>,
    /// 后台探测缓存的各外部 provider 可选模型列表（键为小写 provider ID）。
    pub(crate) probed_models: HashMap<String, Vec<AcpModelOption>>,
    /// 后台/本地探测缓存的各外部 provider 模型思考等级表（`provider -> (model_id -> variants)`）。
    pub(crate) probed_variants: HashMap<String, std::collections::BTreeMap<String, Vec<String>>>,
    /// 后台/本地探测到的外部 Agent 自身配置默认模型（如 `opencode.json` / `model.json`）。
    pub(crate) detected_defaults: HashMap<String, String>,
    /// lx 侧 `hybrid.json` 覆盖的外部默认模型缓存（`None` 表示尚未加载）。
    pub(crate) configured_defaults: Option<HashMap<String, String>>,
    /// 是否已发起过后台目录模型探测（避免每帧重复 spawn 子进程）。
    pub(crate) catalog_probe_started: bool,
    /// 同 `(provider, canonical_cwd)` 共享 ACP 子进程池。
    pub(crate) client_pool: pool::AcpClientPool,
    /// 外部代理进入 `Failed` 终态时的广播通道（供 `WaitMode::All` 提前唤醒）。
    pub(crate) failed_tx: Option<tokio::sync::broadcast::Sender<String>>,
    /// 各运行中外部代理最近一次将流式 `transcript_json` 落库的时间戳（400ms 节流，供 Daemon 推送给 TUI 客户端）。
    pub(crate) last_transcript_flush: HashMap<String, Instant>,
}

impl HybridRuntimeStore {
    /// 订阅外部代理失败广播（惰性创建通道）。
    pub(crate) fn subscribe_failed(&mut self) -> tokio::sync::broadcast::Receiver<String> {
        self.failed_tx
            .get_or_insert_with(|| tokio::sync::broadcast::channel(32).0)
            .subscribe()
    }

    /// 广播某个外部代理已进入 `Failed` 终态。
    pub(crate) fn notify_failed(&self, agent_id: &str) {
        if let Some(tx) = &self.failed_tx {
            let _ = tx.send(agent_id.to_string());
        }
    }

    /// 分配下一个单调递增的内部序列号（至少从 1 开始）。
    pub(crate) fn alloc_seq(&mut self) -> u64 {
        self.next_seq = self.next_seq.saturating_add(1).max(1);
        self.next_seq
    }
}

/// 处理来自 `AgentLoop` 的 `hybrid_agent` 控制工具请求；返回 `AppState` 是否有变更。
pub(crate) fn handle_hybrid_op_with_call(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: &str,
    op: HybridOp,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    lifecycle::handle_op(state, streams, persistence, key, call_id, op, reply)
}

/// 处理由后台 ACP 客户端/等待器回投的 [`HybridAcpEvent`]；返回 `AppState` 是否有变更。
pub(crate) fn handle_acp_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    event: HybridAcpEvent,
) -> bool {
    match event {
        HybridAcpEvent::StreamEvent {
            pane,
            parent_session,
            agent_id,
            event,
        } => lifecycle::handle_stream_event(
            state,
            streams,
            persistence,
            pane,
            &parent_session,
            &agent_id,
            event,
        ),
        HybridAcpEvent::TurnFinished {
            pane,
            parent_session,
            agent_id,
            turn_id,
            result,
        } => lifecycle::handle_turn_finished(
            state,
            streams,
            persistence,
            pane,
            &parent_session,
            &agent_id,
            turn_id,
            result,
        ),
        HybridAcpEvent::WaitReady { wait_id } => {
            wait::handle_wait_ready(state, streams, persistence, wait_id)
        }
        HybridAcpEvent::SpawnReady(payload) => {
            lifecycle::handle_spawn_ready(state, streams, persistence, *payload)
        }
        HybridAcpEvent::ResumeReady(payload) => {
            lifecycle::handle_resume_ready(state, streams, persistence, *payload)
        }
        HybridAcpEvent::SetModelReady {
            pane,
            parent_session,
            agent_id,
            model,
            result,
            reply,
        } => model::handle_set_model_ready(
            state,
            streams,
            persistence,
            pane,
            &parent_session,
            &agent_id,
            &model,
            result,
            reply,
        ),
        HybridAcpEvent::CatalogProbed(probe) => handle_catalog_probed(state, streams, probe),
    }
}

/// 模型选择器入口：切换指定外部实例的 ACP 会话模型（`Effect::SetExternalAgentModel`）。
pub(crate) use model::handle_set_external_agent_model;

/// 更新并持久化外部 provider 在 lx 侧的默认模型，同时同步到全部窗格的 `@` 目录。
pub(crate) fn handle_set_external_default_model(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    provider: &str,
    model: &str,
) -> bool {
    let key = provider.trim().to_ascii_lowercase();
    let value = model.trim().to_string();
    if key.is_empty() || value.is_empty() {
        return false;
    }
    match crate::config::hybrid::set_default_model(&key, &value) {
        Ok(settings) => {
            let map: HashMap<String, String> = settings.default_models.into_iter().collect();
            streams.hybrid.configured_defaults = Some(map);
            let catalog = build_enriched_catalog(Some(&streams.hybrid));
            apply_catalog_to_state(state, catalog);
            true
        }
        Err(error) => {
            tracing::warn!(target: "lx::hybrid", %error, provider = %key, "save hybrid default model failed");
            crate::app::update::show_lx_toast(
                state,
                pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Warning,
                    format!("Failed to save default model for {provider}: {error}"),
                    Some(pane),
                    std::time::Instant::now(),
                ),
            );
            let catalog = build_enriched_catalog(Some(&streams.hybrid));
            apply_catalog_to_state(state, catalog);
            true
        }
    }
}

/// 清空 `hybrid.json` 默认模型缓存并重新同步外部 Agent 目录到所有窗格（配置热重载时调用）。
pub(crate) fn reload_configured_defaults(state: &mut AppState, streams: &mut ChatStreams) {
    streams.hybrid.configured_defaults = None;
    let catalog = build_enriched_catalog(Some(&streams.hybrid));
    apply_catalog_to_state(state, catalog);
}

/// 后台目录模型探测回投：写入运行时缓存并广播到所有窗格的 `LxMention`。
fn handle_catalog_probed(
    state: &mut AppState,
    streams: &mut ChatStreams,
    probe: crate::chat::hybrid::ExternalProviderProbe,
) -> bool {
    let key = probe.provider.trim().to_ascii_lowercase();
    if key.is_empty() {
        return false;
    }
    if let Some(default_model) = probe.detected_default_model {
        streams
            .hybrid
            .detected_defaults
            .insert(key.clone(), default_model);
    } else {
        streams.hybrid.detected_defaults.remove(&key);
    }
    if !probe.available_models.is_empty() {
        streams
            .hybrid
            .probed_models
            .insert(key.clone(), probe.available_models);
    } else {
        streams.hybrid.probed_models.remove(&key);
    }
    if !probe.model_variants.is_empty() {
        streams
            .hybrid
            .probed_variants
            .insert(key, probe.model_variants);
    } else {
        streams.hybrid.probed_variants.remove(&key);
    }
    let catalog = build_enriched_catalog(Some(&streams.hybrid));
    apply_catalog_to_state(state, catalog);
    true
}

/// 首次事件循环泵送时在后台非阻塞探测已安装外部 Agent 的模型列表与默认模型。
pub(crate) fn ensure_catalog_probed(
    streams: &mut ChatStreams,
    sender: &mpsc::UnboundedSender<crate::event::AppEvent>,
) {
    if streams.hybrid.catalog_probe_started || streams.hybrid.catalog_override.is_some() {
        return;
    }
    // 同步单测等无 Tokio 运行时的场景直接跳过：不标记已启动，等真实事件循环首轮再探测。
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    streams.hybrid.catalog_probe_started = true;
    for entry in discover_catalog() {
        if !entry.installed {
            continue;
        }
        let Some(binary_path) = entry.binary_path else {
            continue;
        };
        let provider = entry.id;
        let tx = sender.clone();
        runtime.spawn(async move {
            let probe =
                crate::chat::hybrid::probe_provider_models_async(provider, binary_path, None).await;
            let _ = tx.send(crate::event::AppEvent::HybridAcp(
                HybridAcpEvent::CatalogProbed(probe),
            ));
        });
    }
}

/// 加载并合并某会话的外部 ACP Agent 记录（数据库持久化态 + 内存存活态）到窗格状态。
pub(crate) fn handle_load_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    lifecycle::handle_load_external_agents(state, streams, persistence, pane, session_id)
}

/// 用户主动停止指定或全部运行中的外部 ACP Agent。
pub(crate) fn handle_stop_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    lifecycle::handle_stop_external_agents(state, streams, persistence, pane, session_id, agent_id)
}

/// 会话/窗格生命周期清理：取消并关闭指定会话下所有外部 ACP Agent 进程。
pub(crate) fn handle_cancel_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: Option<PaneId>,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    lifecycle::handle_cancel_external_agents(
        state,
        streams,
        persistence,
        pane,
        session_id,
        agent_id,
    )
}

/// 外部 ACP 实例连续空闲自动关闭阈值（15 分钟）。
pub(crate) const EXTERNAL_IDLE_TTL: Duration = Duration::from_secs(15 * 60);
/// 全局最多同时保留的 `Idle` 外部 ACP 实例数（超出时按 LRU 淘汰最久未用实例并落库 `completed`）。
pub(crate) const MAX_IDLE_EXTERNAL_AGENTS: usize = 4;

/// 计算下一次需要唤醒事件循环回收空闲外部实例的截止时刻。
pub(crate) fn next_idle_reap_deadline(streams: &ChatStreams) -> Option<Instant> {
    streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.status == ExternalAgentStatus::Idle && h.waiting_interaction.is_none())
        .filter_map(|h| h.idle_since)
        .map(|since| since + EXTERNAL_IDLE_TTL)
        .min()
}

/// 回收连续空闲超过 [`EXTERNAL_IDLE_TTL`] 的外部 ACP 实例（优雅关闭进程并落库 `completed`）。
pub(crate) fn reap_idle_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    now: Instant,
) -> bool {
    stream::reap_idle_external_agents_with_ttl(state, streams, persistence, now, EXTERNAL_IDLE_TTL)
}

/// 应用退出前并行收割所有存活外部 ACP 子进程（总超时 2.5s，超时即强制击杀进程组），
/// 同步将活跃句柄终态回写数据库（`idle` → `completed`，`running` → `interrupted`），返回释放的实例数。
pub(crate) async fn shutdown_all_for_exit(
    streams: &mut ChatStreams,
    persistence: Option<&Persistence>,
) -> usize {
    streams.hybrid.pending_spawns.clear();
    streams.hybrid.pending_resumes.clear();
    streams.hybrid.last_transcript_flush.clear();

    for (_, pending) in streams.hybrid.approvals.drain() {
        let _ = pending
            .reply
            .send(crate::chat::hybrid::AcpPermissionDecision::Cancelled);
    }
    for (_, pending) in streams.hybrid.elicitations.drain() {
        let _ = pending.reply.send(AcpElicitationDecision::Cancel);
    }
    for (_, pending) in streams.hybrid.url_elicitations.drain() {
        let _ = pending.reply.send(AcpElicitationDecision::Cancel);
    }
    for (_, wait_entry) in streams.hybrid.pending_waits.drain() {
        let _ = wait_entry.reply.send(Err(HostError::Cancelled));
    }

    let mut handles: Vec<ExternalRunHandle> = streams.hybrid.runs.drain().map(|(_, h)| h).collect();
    let pool_clients = streams.hybrid.client_pool.drain_all_clients();
    let count = handles.len();
    if count == 0 && pool_clients.is_empty() {
        return 0;
    }

    if let Some(database) = persistence.and_then(Persistence::database) {
        let exit_now = crate::db::now_ms();
        for handle in &mut handles {
            let (final_status, completed_at) = match handle.status {
                ExternalAgentStatus::Idle => (
                    ExternalAgentStatus::Completed,
                    handle.last_active_at_ms.max(handle.started_at_ms),
                ),
                ExternalAgentStatus::Running => {
                    stream::close_trailing_thought(&mut handle.transcript, exit_now);
                    if !handle.current_turn_text.trim().is_empty() {
                        handle.last_report = Some(crate::chat::hybrid::truncate_report(
                            &handle.current_turn_text,
                        ));
                    }
                    (
                        ExternalAgentStatus::Interrupted,
                        exit_now.max(handle.started_at_ms),
                    )
                }
                _ => continue,
            };
            let transcript_json =
                serde_json::to_string(&handle.transcript).unwrap_or_else(|_| "[]".to_string());
            if let Err(err) = database.update_external_run_state(
                &handle.workspace,
                &handle.agent_id,
                final_status.as_str(),
                handle.last_report.as_deref(),
                handle.error_message.as_deref(),
                Some(&transcript_json),
                Some(completed_at),
            ) {
                tracing::warn!(
                    target: "lx::hybrid",
                    agent_id = %handle.agent_id,
                    error = %err,
                    "failed to persist external agent terminal state on exit"
                );
            }
        }
    }

    // 按 Arc 指针去重底层共享 ACP 客户端：先取消该客户端上所有活跃会话，再并行关闭每个唯一子进程。
    let mut sessions_by_client: HashMap<usize, (Arc<AcpClient>, Vec<String>)> = HashMap::new();
    for handle in handles {
        let _ = handle.interaction_paused.send_replace(false);
        let _ = handle.done.send_replace(true);
        let ptr = Arc::as_ptr(&handle.client) as usize;
        sessions_by_client
            .entry(ptr)
            .or_insert_with(|| (Arc::clone(&handle.client), Vec::new()))
            .1
            .push(handle.acp_session_id);
    }
    for client in pool_clients {
        let ptr = Arc::as_ptr(&client) as usize;
        sessions_by_client
            .entry(ptr)
            .or_insert_with(|| (client, Vec::new()));
    }

    let unique_client_count = sessions_by_client.len();
    let mut set = tokio::task::JoinSet::new();
    let tracked: Vec<Arc<AcpClient>> = sessions_by_client
        .values()
        .map(|(c, _)| Arc::clone(c))
        .collect();
    for (_, (client, sids)) in sessions_by_client {
        set.spawn(async move {
            if sids.len() == 1 {
                client.shutdown(Some(&sids[0])).await;
            } else {
                for sid in &sids {
                    let _ = client.session_cancel(sid);
                }
                if !sids.is_empty() {
                    let close_all = async {
                        let mut closes = tokio::task::JoinSet::new();
                        for sid in sids {
                            let c = Arc::clone(&client);
                            closes.spawn(async move {
                                let _ = c.session_close(&sid).await;
                            });
                        }
                        while closes.join_next().await.is_some() {}
                    };
                    let _ = tokio::time::timeout(Duration::from_millis(800), close_all).await;
                }
                client.shutdown(None).await;
            }
        });
    }

    if tokio::time::timeout(EXIT_SHUTDOWN_TIMEOUT, async {
        while set.join_next().await.is_some() {}
    })
    .await
    .is_err()
    {
        tracing::warn!(
            target: "lx::hybrid",
            remaining = tracked.iter().filter(|c| c.pid().is_some()).count(),
            "external ACP shutdown exceeded 2.5s budget; force-killing remaining process groups"
        );
        set.abort_all();
        for client in tracked {
            if let Some(pid) = client.pid() {
                crate::platform::force_kill_process_group_pid(pid);
            }
        }
    }
    count.max(unique_client_count)
}

/// 首次 `session/new` 返回可用模型列表时自动回填运行时缓存并广播目录（供 `codex-acp` / `claude-agent-acp` 等补齐列表）。
///
/// 仅当 `record_default` 为真（未显式传单次覆盖模型）时才补写 `detected_defaults`，避免单次委派污染全局默认模型。
pub(super) fn record_live_model_options(
    state: &mut AppState,
    streams: &mut ChatStreams,
    provider: &str,
    config: &crate::chat::hybrid::AcpModelConfig,
    record_default: bool,
) {
    let key = provider.trim().to_ascii_lowercase();
    if key.is_empty() || config.options.is_empty() {
        return;
    }
    streams
        .hybrid
        .probed_models
        .insert(key.clone(), config.options.clone());
    if record_default
        && let Some(current) = config
            .current
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        streams
            .hybrid
            .detected_defaults
            .entry(key)
            .or_insert_with(|| current.to_string());
    }
    let catalog = build_enriched_catalog(Some(&streams.hybrid));
    apply_catalog_to_state(state, catalog);
}

/// 外部 Agent 或适配器安装/更新后热刷新目录并重新触发后台模型探测（无需重启 TUI）。
pub(crate) fn refresh_external_catalog(
    state: &mut AppState,
    streams: &mut ChatStreams,
    sender: &mpsc::UnboundedSender<crate::event::AppEvent>,
) {
    streams.hybrid.catalog_probe_started = false;
    streams.hybrid.probed_models.clear();
    streams.hybrid.probed_variants.clear();
    streams.hybrid.detected_defaults.clear();
    let catalog = build_enriched_catalog(Some(&streams.hybrid));
    apply_catalog_to_state(state, catalog);
    ensure_catalog_probed(streams, sender);
}

/// 探测本机外部 Agent 目录并同步写入所有窗格的 `LxMention`（启动与布局恢复时调用）。
pub(crate) fn sync_catalog_to_state(state: &mut AppState) {
    let catalog = build_enriched_catalog(None);
    apply_catalog_to_state(state, catalog);
}

/// 将已构造的外部目录同步写入所有窗格的 `LxMention`。
fn apply_catalog_to_state(state: &mut AppState, catalog: Vec<ExternalAgentCatalogEntry>) {
    for pane_id in state.all_pane_ids() {
        if let Some(pane) = state.pane_mut_anywhere(pane_id) {
            pane.lx.set_mention_external_catalog(catalog.clone());
        }
    }
}

/// 组装带默认模型与探测模型缓存的外部目录。
///
/// 默认模型优先级：`config/hybrid.json`（lx 侧用户覆盖） > 运行时探测缓存 > 外部自身配置只读探测。
fn build_enriched_catalog(store: Option<&HybridRuntimeStore>) -> Vec<ExternalAgentCatalogEntry> {
    let mut catalog = match store.and_then(|s| s.catalog_override.as_ref()) {
        Some(entries) => entries.clone(),
        None => discover_catalog(),
    };
    let configured_from_disk = if store.and_then(|s| s.configured_defaults.as_ref()).is_none() {
        crate::config::hybrid::load_hybrid().ok()
    } else {
        None
    };
    let has_override = store.is_some_and(|s| s.catalog_override.is_some());
    for entry in &mut catalog {
        if !entry.installed {
            continue;
        }
        let key = entry.id.to_ascii_lowercase();
        let configured = store
            .and_then(|s| s.configured_defaults.as_ref())
            .and_then(|map| map.get(&key).cloned())
            .or_else(|| {
                configured_from_disk
                    .as_ref()
                    .and_then(|cfg| cfg.default_model(&key).map(str::to_string))
            });
        let detected = store
            .and_then(|s| s.detected_defaults.get(&key).cloned())
            .or_else(|| {
                (!has_override)
                    .then(|| crate::chat::hybrid::detect_provider_default_model(&entry.id, None))
                    .flatten()
            });
        entry.has_configured_default = configured.is_some();
        entry.default_model = configured
            .or(detected)
            .or_else(|| entry.default_model.clone());
        if let Some(models) = store.and_then(|s| s.probed_models.get(&key))
            && !models.is_empty()
        {
            entry.available_models = models.clone();
        } else if entry.available_models.is_empty() && !has_override {
            entry.available_models =
                crate::chat::hybrid::detect_provider_models_sync(&entry.id, None);
        }
        let variants = store
            .and_then(|s| s.probed_variants.get(&key).cloned())
            .filter(|map| !map.is_empty())
            .unwrap_or_else(|| {
                if has_override {
                    Default::default()
                } else {
                    crate::chat::hybrid::detect_provider_model_variants(&entry.id, None)
                }
            });
        if !variants.is_empty() {
            entry.model_variants = variants;
        }
    }
    catalog
}

/// 获取生效外部 Agent 目录（测试优先读 `catalog_override`，否则实时探测 PATH）。
pub(crate) fn resolve_catalog(streams: &ChatStreams) -> Vec<ExternalAgentCatalogEntry> {
    match streams.hybrid.catalog_override.as_ref() {
        Some(entries) => entries.clone(),
        None => discover_catalog(),
    }
}

/// 解析窗格所属的 DB 工作区键（优先主会话键，其次工作区 cwd）。
pub(crate) fn resolve_db_workspace(
    state: &AppState,
    streams: &ChatStreams,
    key: &RequestKey,
) -> Option<PathBuf> {
    streams
        .db_workspaces
        .get(key)
        .cloned()
        .or_else(|| state.chat_session_key_for_pane(key.pane))
        .or_else(|| state.workspace_cwd_for_pane(key.pane))
}

/// 解析外部 Agent 工具轮次的基础执行 cwd（优先窗格真实 cwd，回退 DB 工作区键）。
pub(crate) fn resolve_base_cwd(
    state: &AppState,
    streams: &ChatStreams,
    key: &RequestKey,
) -> Option<PathBuf> {
    state
        .session_cwd_for_pane(key.pane)
        .or_else(|| resolve_db_workspace(state, streams, key))
}

/// 格式化人类可读来源标签：`provider · title`（标题为空时仅返回 `provider`，不暴露 hex `agent_id`）。
pub(crate) fn format_external_source(provider: &str, title: &str) -> String {
    let provider = provider.trim();
    let title = title.trim();
    if title.is_empty() {
        provider.to_string()
    } else if provider.is_empty() {
        title.to_string()
    } else {
        format!(
            "{provider}{}{title}",
            crate::ui::text::LX_EXTERNAL_SOURCE_SEPARATOR
        )
    }
}

/// 将 JSON-RPC `id` 编码为稳定后缀字符串（用于构造 `call_id`）。
pub(crate) fn rpc_id_suffix(rpc_id: &serde_json::Value) -> String {
    match rpc_id {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// 同步指定外部实例的 `waiting_interaction` 状态与 `interaction_paused` 信号；若变化则回投 UI。
pub(crate) fn sync_waiting_interaction(
    state: &mut AppState,
    streams: &mut ChatStreams,
    _pane: PaneId,
    agent_id: &str,
) -> bool {
    let has_permission = streams
        .hybrid
        .approvals
        .values()
        .any(|pending| pending.agent_id == agent_id);
    let has_question = streams
        .hybrid
        .elicitations
        .values()
        .any(|pending| pending.agent_id == agent_id)
        || streams
            .hybrid
            .url_elicitations
            .values()
            .any(|pending| pending.agent_id == agent_id);

    let next = if has_permission {
        Some(ExternalWaitingKind::Permission)
    } else if has_question {
        Some(ExternalWaitingKind::Question)
    } else {
        None
    };

    let Some(handle) = streams.hybrid.runs.get_mut(agent_id) else {
        return false;
    };
    let changed = handle.waiting_interaction != next;
    handle.waiting_interaction = next;
    let _ = handle.interaction_paused.send_replace(next.is_some());
    if !changed {
        return false;
    }

    let target_pane = handle.parent_pane;
    let target_session = handle.parent_session.clone();
    let view = handle.to_run_view();
    crate::app::update::apply_external_run_update(state, target_pane, &target_session, view);
    crate::app::update::request_external_cards_refresh(state, target_pane);
    true
}

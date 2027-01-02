//! lx 聊天轮次编排：取走网络效应、装配上下文、启动 agent turn 任务并回投结果。
//!
//! 统一负责“DB 落库 → 状态 → 回执”顺序；delta 与终态按 `(pane, session, generation)` 过滤。

pub mod approval;
pub mod ask;
pub(crate) mod ask_async;
pub(crate) mod background_reports;
pub mod btw;
pub mod compact;
pub mod connect;
mod context_summary;
pub(crate) mod cwd_switch;
pub(crate) mod detail_compact;
pub(crate) mod detail_report;
pub(crate) mod detail_rewind;
mod file_snapshots;
pub(crate) mod hooks;
mod host;
pub(crate) mod hybrid;
pub mod mcp;
pub(crate) mod openclaw;
mod process_events;
mod process_page;
pub mod recap;
pub mod rewind;
mod runtime;
pub(crate) mod session_move;
pub(crate) mod skills;
pub(crate) mod steer;
mod stream_start;
pub(crate) mod subagent;
mod timeline;
pub mod title;
mod tool_calls;
pub(crate) use tool_calls::db_result_of_with_context;
pub mod usage;
pub mod user_shell;
pub mod web;
pub(crate) mod work_mode;

use crate::chat::ModelItem;
pub use host::handle_agent_host_event;
pub use process_events::{handle_process_event, persist_terminal_snapshots};
pub use process_page::{
    apply_process_effects, refresh_open_task_pages, stop_turn_processes,
    sync_background_task_counts, tick_task_pages,
};
pub use recap::apply_recap_effects;
pub use usage::apply_usage_effects;
pub use user_shell::pump_user_shells;
// 工具握手与时间线辅助的实现在子模块；本模块保留唯一入口。
pub use timeline::DRAFT_EXCEEDS_CONTEXT_CODE;
#[cfg(test)]
pub(crate) use timeline::{assemble_turn_request, latest_user_draft_for_test};
pub(crate) use timeline::{prepare_turn, schedule_checkpoint};
#[cfg(test)]
pub(crate) use tool_calls::view_summary;
pub(crate) use tool_calls::{begin_tool, finish_tool, flush_pending_tool_begins};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use compact::apply_compact_effects;
pub use compact::{
    apply_compact_effects_with_hooks, handle_compact_finished, handle_compact_reverted,
};
pub use host::{
    AgentHostEvent, BEGIN_TOOL_FAILED_CODE, FINISH_TOOL_FAILED_CODE, RUNNING_TOOL_FAILED_CODE,
};
pub use rewind::{RewindOutcome, apply_rewind_effects, handle_rewind_finished};
use stream_start::start_stream;

#[cfg(test)]
pub(crate) use subagent::finish_subagent;
pub(crate) use subagent::{
    apply_subagent_effects, finish_subagent_with_billing, handle_subagent_auto_compact,
    handle_subagent_net_event, handle_subagent_wait_ready,
};
pub use title::{
    TitleGeneratedEvent, apply_title_effects, handle_session_title_generated_persisted,
    handle_title_generated,
};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::app::effects::Effect;
use crate::app::state::{AppState, RequestKey, RequestState};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::chat::agent_loop::{
    AgentTools, HostError, ModelContext, ReadyToolCall, ToolOutcome, TurnSummary,
};
use crate::chat::context::{self, AssemblyInput};
use crate::chat::events::{ChatDelta, ChatRequest, StopReason};
use crate::chat::process::ProcessUiEvent;
use crate::chat::tools::ToolExecutionResult;
use crate::db::chat::{ToolCallResult, ToolCallTicket, ToolTerminalStatus, Usage};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;
use crate::ui::text;
use context_summary::{background_tasks, runtime_context_summary};

/// checkpoint 落盘间隔与累计字节阈值（设计 5.3）。
const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(500);
const CHECKPOINT_BYTES: usize = 4 * 1024;

/// 后台化 Agent `exec_command` 进程退出后的待投汇报条目。
pub(crate) use process_events::PendingShellReport;

/// 在途轮次的取消句柄与 pending ack 门槛（按 request key 存放）。
#[derive(Default)]
pub struct ChatStreams {
    /// 取消信号发送端。
    cancels: HashMap<RequestKey, watch::Sender<bool>>,
    /// AI Web 在途流对应的 `(site, stop_guard_slot)`：同步取消时立即占位，消除 `child.kill().await` 前竞态空窗。
    pub(super) web_stop_slots:
        HashMap<RequestKey, (crate::app::state::AiWebSite, web::WebStopSlot)>,
    /// checkpoint 合并状态：最近一次落盘时刻 + 累计字节。
    checkpoints: HashMap<RequestKey, (std::time::Instant, usize)>,
    /// 会话的 **DB 工作区键**（`/resume` 共享键，通常是仓库主 checkout），不是工具执行
    /// cwd：linked worktree 里执行时仍用共享键落库，用执行 cwd 会报 `workspace missing`。
    db_workspaces: HashMap<RequestKey, PathBuf>,
    /// 本轮 mutation 归属的当前 user message id；steer 生效时原地更新。
    mutation_users: HashMap<RequestKey, std::sync::Arc<std::sync::RwLock<String>>>,
    /// 本轮持有的跨进程 session guard；直到终态才释放。
    guards: HashMap<RequestKey, crate::platform::FileGuard>,
    /// `BeginChatTurn` 之前就取得的 guard：续轮必须在 DB 事务之前锁住会话。
    /// 以 `(pane, generation)` 暂存，`start_stream` 取走；轮次失败时由清理函数释放。
    pending_guards: HashMap<(PaneId, u64), crate::platform::FileGuard>,
    /// 已提交 pending 但**尚未**回执 ticket 的调用：等该帧绘制后推进 running。
    pending_begins: Vec<PendingBegin>,
    /// 上一帧几何中可见的窗格；不可见窗格无需等待渲染即可回执。
    visible_panes: Vec<PaneId>,
    /// 会话进程运行实例（跨轮保留；切会话/关窗格/退出时清理）。
    pub(crate) runtimes: runtime::ProcessRuntimes,
    /// 进程 UI 事件通道（由事件循环在启动时注入）。
    process_sender: Option<mpsc::UnboundedSender<ProcessUiEvent>>,
    /// 应用事件通道（子 agent 的异步等待与终态回投用）。
    event_sender: Option<mpsc::UnboundedSender<AppEvent>>,
    /// 每进程上次输出快照落库时刻（限流合并）。
    process_snapshot_at: HashMap<u64, std::time::Instant>,
    /// 在途本地命令（DB 预登记后、真实进程退出前）。
    pub(crate) user_shell: user_shell::UserShellJobs,
    /// 每轮模型请求的命令注入记忆（按 RequestKey）。
    pub(crate) user_shell_injected: HashMap<RequestKey, user_shell::ShellInjectionState>,
    /// 每轮最多一个挂起的 `ask` 提问（loop 串行）；回执通道的唯一持有者。
    pub(crate) asks: HashMap<RequestKey, PendingAsk>,
    /// 每轮最多一个挂起的沙箱审批；回执通道的唯一持有者。
    pub(crate) approvals: HashMap<RequestKey, PendingApproval>,
    /// 子 agent 句柄：`child_session_id -> handle`。
    pub(crate) subagents: HashMap<String, subagent::SubagentHandle>,
    /// 旁路问答（`/btw`）的独立运行状态与队列。
    pub(crate) btw: btw::BtwStreams,
    /// Hybrid 外部 ACP Agent 运行时句柄、等待器与审批桥接。
    pub(crate) hybrid: hybrid::HybridRuntimeStore,
    /// 后台化 Agent `exec_command` 进程退出后的待投汇报队列（按父 `session_id` 分组）。
    pub(crate) pending_shell_reports: HashMap<String, Vec<PendingShellReport>>,
    /// 已显式恢复（或刚 spawn 处于活动生命周期）的子 agent ID 集合（`agent_id`）。
    pub(crate) resumed_subagents: std::collections::HashSet<String>,
    /// 处于续跑轮次（`send_input` / `resume_agent`，非初始 `spawn`）且完成时应绕过分批屏障立即唤醒父会话的 `agent_id` 集合。
    pub(crate) follow_up_subagents: std::collections::HashSet<String>,
    /// 因 `send_input(interrupt=true)` 正在中断当前轮、封口后需立即消费新输入的 `agent_id` 集合。
    pub(crate) interrupted_subagents: std::collections::HashSet<String>,
    /// 因 `interrupt_agent` 正在中断当前轮、封口后保持 `idle` 且暂停自动消费队列的 `agent_id` 集合。
    pub(crate) paused_by_interrupt: std::collections::HashSet<String>,
    /// 被用户从面板主动停止、尚待显式恢复的 `agent_id`（仅内存）。
    pub(crate) user_stopped: std::collections::HashSet<String>,
    /// 用户主动停止的广播：正在 `wait_agent` 等待该目标的父轮据此中断，
    /// 而不是被等待结果唤醒后继续执行（惰性创建，容量只需覆盖瞬间积压）。
    user_stop_tx: OnceLock<broadcast::Sender<String>>,
    /// spawn 时冻结的模型（父会话与子会话各登记一份）。
    pub(crate) frozen: HashMap<String, crate::app::state::FrozenModel>,
    /// 显式覆写或角色绑定了专属模型的子会话（`child_session_id -> FrozenModel`）。
    pub(crate) pinned_subagent_models: HashMap<String, crate::app::state::FrozenModel>,
    /// spawn 时冻结的单轮 Token 预算覆写（`agent_id -> max_tokens`），
    /// 供后续排队/恢复轮次沿用，避免多轮累计预算退回默认值。
    pub(crate) subagent_budgets: HashMap<String, Option<u64>>,
    /// Explorer 子代理三档探索深度（`agent_id -> thoroughness`），供排队/恢复轮次沿用。
    pub(crate) subagent_thoroughness: HashMap<String, crate::chat::agent::ExplorerThoroughness>,
    /// OpenClaw Gateway 后台桥接句柄（由事件循环在启动时注入）。
    openclaw: Option<openclaw::OpenClawBridge>,
    /// 本地设置页 `#/settings` 基础 URL（由工作区/独立窗口事件循环按需注入）。
    settings_url: Option<String>,
    /// 运行时 Hook 引擎缓存、会话绑定与异步完成投递队列。
    pub(crate) hooks: hooks::EventHooksRuntime,
    /// 主 Agent 运行中时，用户手动停止 Subagent/External 产生的待注入轮中状态更新（按 `session_id` 分组）。
    pub(crate) pending_mid_turn_injections: HashMap<String, Vec<MidTurnStateUpdate>>,
}

/// 将一组用户侧状态更新格式化为 `<turn_context><runtime_context>` XML 块。
pub(crate) fn format_mid_turn_updates_xml(updates: &[MidTurnStateUpdate]) -> Option<String> {
    if updates.is_empty() {
        return None;
    }
    let mut subagents = Vec::new();
    let mut externals = Vec::new();
    for update in updates {
        match update {
            MidTurnStateUpdate::SubagentStopped(line) => subagents.push(line.as_str()),
            MidTurnStateUpdate::ExternalStopped(line) => externals.push(line.as_str()),
        }
    }
    let mut blocks = Vec::new();
    if !subagents.is_empty() {
        blocks.push(format!(
            "<subagents>\n{}\n</subagents>",
            subagents.join("\n")
        ));
    }
    if !externals.is_empty() {
        blocks.push(format!(
            "<external_agents>\n{}\n</external_agents>",
            externals.join("\n")
        ));
    }
    if blocks.is_empty() {
        return None;
    }
    Some(format!(
        "<turn_context>\n<runtime_context>\n{}\n</runtime_context>\n</turn_context>",
        blocks.join("\n")
    ))
}

/// 持久化并投影一条独立时间线上下文注入卡片（空闲或轮末立即落盘，连续操作自动合并到末尾同一张卡）。
pub(crate) fn persist_standalone_context_injection(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    xml: &str,
) -> Option<crate::db::chat::StandaloneContextInjectionRecord> {
    if session_id.trim().is_empty() || xml.trim().is_empty() {
        return None;
    }
    let workspace = state.chat_session_key_for_pane(pane)?;
    let db = persistence.database()?;
    let record = db
        .upsert_standalone_context_injection(&workspace, session_id, xml)
        .ok()?;
    if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(session_id)
    {
        target.lx.chat.upsert_standalone_context_injection(
            crate::app::state::lx::chat::StandaloneContextInjectionView::from(&record),
        );
    }
    Some(record)
}

/// 记录一条用户侧状态更新（Subagent/External 手动停止、Preview 取消）：
/// - 若主 Agent 当前会话正在运行（streaming），排入轮中队列等下一工具边界注入（无工具则在轮末落卡）；
/// - 若主 Agent 当前空闲，立刻合并落盘为独立时间线卡片并展示（不唤醒模型）。
pub(crate) fn record_or_queue_user_state_update(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    update: MidTurnStateUpdate,
) -> Option<crate::db::chat::StandaloneContextInjectionRecord> {
    if session_id.trim().is_empty() {
        return None;
    }
    let main_running = streams
        .cancels
        .keys()
        .any(|key| key.session == session_id && !streams.subagents.contains_key(&key.session));
    if main_running {
        streams.queue_mid_turn_state_update(session_id, update);
        return None;
    }
    let xml = format_mid_turn_updates_xml(&[update])?;
    persist_standalone_context_injection(state, persistence, pane, session_id, &xml)
}

/// 主轮封口瞬间刷出未消费的轮中状态更新，落为消息列表末尾独立卡片。
pub(crate) fn flush_post_turn_standalone_injection(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> Option<crate::db::chat::StandaloneContextInjectionRecord> {
    if streams.subagents.contains_key(session_id) {
        return None;
    }
    let xml = streams.drain_mid_turn_state_update_xml(session_id)?;
    persist_standalone_context_injection(state, persistence, pane, session_id, &xml)
}

/// 一条待在下一工具边界注入主 Agent 当前轮的用户侧状态更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MidTurnStateUpdate {
    SubagentStopped(String),
    ExternalStopped(String),
}

/// 一次等待裁决的沙箱审批。
pub(crate) struct PendingApproval {
    pub call_id: String,
    pub request: crate::chat::sandbox::SandboxApprovalRequest,
    pub reply: oneshot::Sender<Result<crate::chat::sandbox::SandboxApprovalDecision, HostError>>,
    pub requested_at: std::time::Instant,
}

/// 一次等待作答的提问：回执通道 + 归属用的 `call_id`。
pub(crate) struct PendingAsk {
    pub call_id: String,
    /// 回执通道由本结构独占；轮次结束/取消时取走并回 `Cancelled`。
    pub reply: oneshot::Sender<Result<crate::chat::tools::AskSubmission, HostError>>,
}

/// 一次待回执的 BeginTool：DB pending 已提交，UI 已转 Pending。
pub(crate) struct PendingBegin {
    key: RequestKey,
    ticket: ToolCallTicket,
    /// 回执通道；`None` 表示已被丢弃（窗格关闭，不得再执行）。
    reply: Option<oneshot::Sender<Result<ToolCallTicket, HostError>>>,
}

impl ChatStreams {
    /// 主 Agent 当前会话正在运行（streaming）时，排队一条轮中工具边界状态更新；
    /// 若主 Agent 当前空闲则不排队（留给下一轮开轮 `<turn_context>` 统一注入）。
    pub(crate) fn queue_mid_turn_state_update(
        &mut self,
        session_id: &str,
        update: MidTurnStateUpdate,
    ) {
        if session_id.trim().is_empty() {
            return;
        }
        let main_running = self
            .cancels
            .keys()
            .any(|key| key.session == session_id && !self.subagents.contains_key(&key.session));
        if !main_running {
            return;
        }
        let queue = self
            .pending_mid_turn_injections
            .entry(session_id.to_string())
            .or_default();
        if !queue.contains(&update) {
            queue.push(update);
        }
    }

    /// 取出并格式化本轮工具边界待注入的状态更新 `<turn_context>` XML 块。
    pub(crate) fn drain_mid_turn_state_update_xml(&mut self, session_id: &str) -> Option<String> {
        let updates = self.pending_mid_turn_injections.remove(session_id)?;
        format_mid_turn_updates_xml(&updates)
    }

    /// 记录本帧可见窗格（由事件循环在几何计算后写入）。
    pub fn set_visible_panes(&mut self, rects: &[(PaneId, ratatui::layout::Rect)]) {
        self.visible_panes = rects.iter().map(|(pane, _)| *pane).collect();
    }

    /// 该窗格本帧是否可见（不可见时 loading 无需等渲染）。
    fn pane_visible(&self, pane: PaneId) -> bool {
        self.visible_panes.contains(&pane)
    }

    /// 注入进程 UI 事件通道（由事件循环在启动时调用一次）。
    pub fn set_process_sender(&mut self, sender: mpsc::UnboundedSender<ProcessUiEvent>) {
        self.process_sender = Some(sender);
    }

    /// 注入应用事件通道（子 agent 的异步等待与终态回投用）。
    pub fn set_event_sender(&mut self, sender: mpsc::UnboundedSender<AppEvent>) {
        self.event_sender = Some(sender);
    }

    /// 获取已注入的应用事件发送端。
    pub(crate) fn event_sender(&self) -> Option<&mpsc::UnboundedSender<AppEvent>> {
        self.event_sender.as_ref()
    }

    /// 注入 OpenClaw Gateway 后台桥接句柄（由事件循环在启动时调用一次）。
    pub fn set_openclaw_bridge(&mut self, bridge: openclaw::OpenClawBridge) {
        self.openclaw = Some(bridge);
    }

    /// 注入本地设置页 `#/settings` 基础 URL。
    pub fn set_settings_url(&mut self, url: String) {
        self.settings_url = Some(url);
    }

    /// 热更新 OpenClaw Gateway 配置并触发后台 WS 重连。
    pub fn reconfigure_openclaw(&self, settings: crate::config::openclaw::OpenClawSettings) {
        if let Some(bridge) = self.openclaw.as_ref() {
            bridge.reconfigure(settings);
        }
    }

    /// 订阅用户主动停止通知（`wait_agent` 在等待期间据此中断父轮）。
    pub(crate) fn subscribe_user_stop(&self) -> broadcast::Receiver<String> {
        self.user_stop_sender().subscribe()
    }

    /// 广播一次用户主动停止；没有等待者时静默丢弃。
    pub(crate) fn notify_user_stop(&self, agent_id: &str) {
        let _ = self.user_stop_sender().send(agent_id.to_string());
    }

    fn user_stop_sender(&self) -> &broadcast::Sender<String> {
        self.user_stop_tx.get_or_init(|| broadcast::channel(64).0)
    }

    /// 清除单个后台进程的限流快照时间戳（进程退出或运行实例回收时调用）。
    pub(crate) fn clear_process_snapshot(&mut self, session_id: u64) {
        self.process_snapshot_at.remove(&session_id);
    }

    /// 列出全部在途轮次取消键（供退出全量清理使用）。
    pub(crate) fn cancel_keys(&self) -> Vec<RequestKey> {
        self.cancels.keys().cloned().collect()
    }

    /// 是否仍有在途 AI Web 子进程槽位（供退出等待决定预算）。
    pub(crate) fn has_active_web_runs(&self) -> bool {
        !self.web_stop_slots.is_empty()
    }

    /// 取消一条指定轮次流（供事件层清理模块调用）。
    pub(crate) fn cancel_stream(&mut self, key: &RequestKey) -> bool {
        self.cancel(key)
    }

    #[cfg(test)]
    pub(crate) fn insert_test_cancel(&mut self, key: RequestKey, tx: watch::Sender<bool>) {
        self.cancels.insert(key, tx);
    }

    /// 该进程本次输出快照是否到落库时间（每进程最多一个待合并快照）。
    pub(crate) fn process_snapshot_due(&mut self, session_id: u64, interval: Duration) -> bool {
        let now = std::time::Instant::now();
        match self.process_snapshot_at.get(&session_id) {
            Some(last) if now.saturating_duration_since(*last) < interval => false,
            _ => {
                self.process_snapshot_at.insert(session_id, now);
                true
            }
        }
    }

    /// 按进程会话 ID 找到持有它的运行实例（旧代次/已清理返回 None）。
    pub(crate) fn runtime_by_session_id(
        &self,
        session_id: u64,
    ) -> Option<&runtime::SessionRuntime> {
        self.runtimes
            .sessions()
            .into_iter()
            .filter_map(|session| self.runtimes.get(&session))
            .find(|runtime| runtime.manager.snapshot(session_id).is_some())
    }

    /// 取（必要时新建）某会话的运行实例。
    fn runtime_for(
        &mut self,
        workspace: PathBuf,
        session_id: &str,
    ) -> Option<&mut runtime::SessionRuntime> {
        let sender = self.process_sender.clone()?;
        Some(self.runtimes.get_or_create(workspace, session_id, sender))
    }

    /// 请求取消一轮（Esc / 窗格关闭 / 会话切换）。返回是否确有在途轮次。
    ///
    /// 只发出取消信号：已提交 pending 的调用由 loop 在下一检查点结算为 `cancelled`
    /// （**不执行**文件 IO）；挂起的 `ask` 在这里唤醒为 `Err(Cancelled)`，否则永久阻塞。
    fn cancel(&mut self, key: &RequestKey) -> bool {
        // Esc 只停主轮；子 agent 不级联取消（用户可在 Agents 面板按选中项停止）。
        let woke = self.wake_ask(key);
        let Some(cancel) = self.cancels.get(key) else {
            return woke;
        };
        // `watch::Sender::send` 在没有接收者时**不写入值**却仍返回 `Err`。早先
        // `let _ =` 吞掉它后依然 `return true`，调用方会误以为取消已生效，
        // 而 loop 其实早就不在了（任务 panic 等），界面就永久卡在 streaming。
        if cancel.send(true).is_err() {
            self.cancels.remove(key);
            self.web_stop_slots.remove(key);
            return woke;
        }
        if let Some((site, slot)) = self.web_stop_slots.remove(key)
            && let Ok(mut guard_slot) = slot.lock()
            && guard_slot.is_none()
        {
            *guard_slot = Some(web::reserve_site_op(site));
        }
        tracing::debug!(
            target: "lx::agent",
            pane = key.pane.raw(),
            session = %key.session,
            generation = key.generation,
            "agent turn cancel requested"
        );
        true
    }

    /// 取走挂起的审批并回 `Cancelled`；无挂起项返回 `false`。
    pub(crate) fn wake_approval(&mut self, key: &RequestKey) -> bool {
        let Some(pending) = self.approvals.remove(key) else {
            return false;
        };
        let wait_ms = pending.requested_at.elapsed().as_millis() as u64;
        tracing::info!(
            target: "lx::agent::approval",
            pane = key.pane.raw(),
            session = %key.session,
            call_id = %pending.call_id,
            kind = pending.request.kind.as_str(),
            source = pending.request.source.as_deref().unwrap_or("main"),
            wait_ms,
            "sandbox approval woken on turn end"
        );
        let _ = pending.reply.send(Err(HostError::Cancelled));
        true
    }

    pub(crate) fn wake_ask(&mut self, key: &RequestKey) -> bool {
        let Some(pending) = self.asks.remove(key) else {
            return false;
        };
        let _ = pending.reply.send(Err(HostError::Cancelled));
        true
    }

    /// 轮次结束：清除该 key 的取消句柄、checkpoint、冻结工作区与未回执的 pending。
    ///
    /// **不清理进程**：正常结束一轮模型回答时，所属服务继续运行（下一轮复用同一实例）。
    pub(crate) fn finish(&mut self, key: &RequestKey) {
        // 轮次结束不应还有提问/审批在等；有就是没人再来回执了，一律按取消唤醒。
        self.wake_ask(key);
        self.wake_approval(key);
        hybrid::wait::cancel_waits_for_key(self, key);
        self.cancels.remove(key);
        self.web_stop_slots.remove(key);
        self.checkpoints.remove(key);
        self.db_workspaces.remove(key);
        self.mutation_users.remove(key);
        self.guards.remove(key);
        self.user_shell_injected.remove(key);
        self.pending_begins.retain(|pending| &pending.key != key);
        // 子轮结束：句柄与冻结模型一起移除；主轮 key 不受影响（session 不同）。
        self.subagents.remove(&key.session);
        self.frozen.remove(&key.session);
        // 只丢弃该轮执行上下文；进程留给会话（正常结束一轮不清理服务）。
        self.runtimes
            .finish_turn(&key.session, &key.generation.to_string());
        self.hooks.finish_turn(key);
    }

    /// 抽取某 key 尚未回执的 BeginTool（窗格关闭 / 会话切换 / `/new` 时）。
    ///
    /// **不能直接丢掉**：`begin_tool` 已把 `agent_tool_call` 写成 `pending` 并提交，丢条目会让
    /// `reply` 被 drop、loop 拿 `Err(RecvError)` 返回，`finish_tool` 永不再调用，库里那一行
    /// **永久停在 `pending`**。所以交给调用方，由 [`settle_begin`] 走「无归属 → `cancel_pending`」
    /// 那条唯一合法的 pending→cancelled 落库路径。
    fn take_pending(&mut self, key: &RequestKey) -> Vec<PendingBegin> {
        let (taken, kept) = std::mem::take(&mut self.pending_begins)
            .into_iter()
            .partition(|pending| &pending.key == key);
        self.pending_begins = kept;
        taken
    }
}

/// 网络回投事件。
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum ChatNetEvent {
    /// 一批流增量（可合并；避免逐 token 无界堆积）。
    Delta {
        key: RequestKey,
        deltas: Vec<ChatDelta>,
    },
    /// 主对话 / Hybrid 单步模型请求发包前的结构化输入估算（不可被增量合批越过）。
    StepStarted {
        key: RequestKey,
        step: u64,
        estimate: crate::db::chat::ContextInputEstimate,
    },
    /// 整轮结束（含终态原因、最后一次响应 usage、整轮 billing 与吞吐）。
    Finished {
        key: RequestKey,
        reason: StopReason,
        /// 是否因多步累计 Token 预算耗尽而熔断（仅子 agent 会置真）。
        budget_exceeded: bool,
        /// 中断细分原因（如 `user_cancelled` / `hook_stopped` / `token_budget` / `step_limit`）。
        interrupt_reason: Option<String>,
        /// 最后一次模型响应：上下文占用与消息统计口径。
        usage: Usage,
        /// 整轮累计：会话账单与 CLI 统计口径。
        billing: Usage,
        /// 整轮累计吞吐：消息页脚 tok/s 口径。
        throughput: crate::chat::agent_loop::TurnThroughput,
    },
    /// 后台一次性请求（compact / report / title / recap）的单步费用增量。
    SessionCost { session_id: String, cost_usd: f64 },
    /// 单次模型请求 usage 已成功写入 `usage_log`（携带已入账会话 ID，驱动按会话族绝对快照刷新）。
    UsageCommitted { session_id: String },
}

/// 构造账本落库成功后的轻量通知回调：将 `UsageCommitted` 投回主事件循环。
pub(crate) fn usage_committed_notifier(
    tx: &tokio::sync::mpsc::UnboundedSender<AppEvent>,
) -> crate::chat::client::UsageCommittedNotifier {
    let sender = tx.clone();
    crate::chat::client::UsageCommittedNotifier::new(move |session_id: &str| {
        let _ = sender.send(AppEvent::ChatNet(ChatNetEvent::UsageCommitted {
            session_id: session_id.to_string(),
        }));
    })
}

/// 是否由 `pump_chat_streams` 取走执行（AI Web / OpenClaw / 本地流 / 外部 Agent / 目录切换 / 文件定位）。
fn is_chat_stream_effect(state: &AppState, handle_openclaw: bool, effect: &Effect) -> bool {
    web::is_ai_web_effect(state, effect)
        || (handle_openclaw && openclaw::is_openclaw_effect(effect))
        || matches!(
            effect,
            Effect::StartChatStream { .. }
                | Effect::CancelChatStream { .. }
                | Effect::TakeBackUnansweredTurn { .. }
                | Effect::BackgroundRunningShell { .. }
                | Effect::AnswerAsk { .. }
                | Effect::AnswerAsyncAsk { .. }
                | Effect::DismissAsyncAsk { .. }
                | Effect::RequeueAsyncAsk { .. }
                | Effect::AnswerApproval { .. }
                | Effect::PersistWorkMode { .. }
                | Effect::OpenBuildReviewPanel { .. }
                | Effect::BuildFromPlanContext { .. }
                | Effect::SwitchToBuildOnly { .. }
                | Effect::ResolveBuildReview { .. }
                | Effect::CompactAndBuildFromPlanContext { .. }
                | Effect::AnswerExternalApproval { .. }
                | Effect::AnswerExternalUrl { .. }
                | Effect::CancelExternalAsk { .. }
                | Effect::Btw(_)
                | Effect::OpenOpenClawSettings
                | Effect::RevealInFileManager { .. }
                | Effect::LoadExternalAgents { .. }
                | Effect::StopExternalAgents { .. }
                | Effect::CancelExternalAgents { .. }
                | Effect::SetExternalAgentModel { .. }
                | Effect::SetExternalDefaultModel { .. }
                | Effect::ChangeSessionCwd { .. }
                | Effect::DiscoverCdWorktrees { .. }
                | Effect::LoadMoveCandidates { .. }
                | Effect::PrepareMoveSessionWorkspace { .. }
                | Effect::CommitMoveSessionWorkspace { .. }
                | Effect::OpenWorkspaceInBackground { .. }
        )
}

/// 提前消费 `PersistWorkMode` / `ResolveBuildReview` / `CompactAndBuildFromPlanContext`：
/// 在 `DaemonBridge` 与 `Persistence::pump` 之前执行，保证批准/切换 Build 时新产生的 `BeginChatTurn`
/// 在同一事件循环周期立即提交给 Daemon（零延迟且不被持久化泵吞掉）。
pub fn pump_work_mode_effects(state: &mut AppState, persistence: &Persistence) -> bool {
    let mut work_mode_effects = Vec::new();
    let mut remaining = Vec::with_capacity(state.effects.len());
    for effect in std::mem::take(&mut state.effects) {
        if matches!(
            effect,
            Effect::PersistWorkMode { .. }
                | Effect::OpenBuildReviewPanel { .. }
                | Effect::BuildFromPlanContext { .. }
                | Effect::SwitchToBuildOnly { .. }
                | Effect::ResolveBuildReview { .. }
                | Effect::CompactAndBuildFromPlanContext { .. }
        ) {
            work_mode_effects.push(effect);
        } else {
            remaining.push(effect);
        }
    }
    state.effects = remaining;
    let mut changed = false;
    for effect in work_mode_effects {
        match effect {
            Effect::PersistWorkMode {
                pane,
                session_id,
                mode,
                bound_docs,
                record_switch,
            } => {
                changed |= work_mode::persist_work_mode(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    mode,
                    bound_docs.as_deref(),
                    record_switch,
                );
            }
            Effect::OpenBuildReviewPanel {
                pane,
                session_id,
                expected_epoch,
                open_id,
            } => {
                changed |= work_mode::handle_open_build_review_panel(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    expected_epoch,
                    open_id,
                );
            }
            Effect::BuildFromPlanContext {
                pane,
                session_id,
                epoch,
                bound_docs,
                custom_message,
                post_consume_revision,
            } => {
                changed |= work_mode::finalize_direct_build_from_plan(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    epoch,
                    &bound_docs,
                    custom_message,
                    post_consume_revision,
                    false,
                );
            }
            Effect::SwitchToBuildOnly {
                pane,
                session_id,
                epoch,
                expected_pending_request_id,
            } => {
                changed |= work_mode::handle_switch_to_build_only(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    epoch,
                    expected_pending_request_id.as_deref(),
                );
            }
            Effect::ResolveBuildReview {
                pane,
                session_id,
                request_id,
                epoch,
                content_version,
                operation_id,
                decision,
            } => {
                changed |= work_mode::resolve_build_review(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    &request_id,
                    epoch,
                    &content_version,
                    &operation_id,
                    decision,
                );
            }
            Effect::CompactAndBuildFromPlanContext {
                pane,
                session_id,
                epoch,
                bound_docs,
                custom_message,
            } => {
                changed |= work_mode::start_compact_and_build_from_plan_context(
                    state,
                    pane,
                    &session_id,
                    epoch,
                    bound_docs,
                    custom_message,
                );
            }
            _ => {}
        }
    }
    changed
}

/// 取走网络效应并启动后台 agent turn 任务；返回是否有变化。
///
/// `sender` 把结果投回唯一事件循环；本函数只做装配、取消与 spawn。
pub fn pump_chat_streams(
    state: &mut AppState,
    streams: &mut ChatStreams,
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
) -> bool {
    // 会话切换、`/new`、窗格关闭：在途轮次不再归属于任何可见请求 → 取消。
    let mut changed = reap_stale_streams(state, streams, persistence);
    // 非阻塞拉取异步 Hook 后台完成结果，并对已离开窗格的会话触发 SessionEnd。
    changed |= streams.hooks.drain_async_completions(state, persistence);
    if let Some(ev_sender) = streams.event_sender.clone() {
        streams.hooks.reconcile_sessions(state, &ev_sender);
    }
    // 旁路问答：补启动释放出的并发槽（批内并行、批间串行）。
    changed |= btw::pump(state, streams, persistence, sender);
    // 已不再被任何窗格绑定的会话运行实例：停止其全部进程、释放句柄，并把终态回投落库。
    changed |= process_page::reap_orphan_runtimes(state, streams, sender);
    // Hybrid 外部目录模型后台探测（仅触发一次，非阻塞）。
    hybrid::ensure_catalog_probed(streams, sender);
    let handle_openclaw = streams.openclaw.is_some();
    let mut effects = Vec::new();
    let mut remaining = Vec::with_capacity(state.effects.len());
    for effect in std::mem::take(&mut state.effects) {
        if is_chat_stream_effect(state, handle_openclaw, &effect) {
            effects.push(effect);
        } else {
            remaining.push(effect);
        }
    }
    state.effects = remaining;
    if effects.is_empty() {
        // 没有网络效应要取，但运行实例回收本身可能就是本帧唯一的变化。
        return changed;
    }
    for effect in effects {
        match effect {
            Effect::StartChatStream {
                key,
                assistant_id,
                is_new_session,
            } => {
                changed |= start_stream(
                    state,
                    streams,
                    sender,
                    persistence,
                    key,
                    assistant_id,
                    is_new_session,
                );
            }
            Effect::CancelChatStream { key } => {
                // loop 在下一个检查点停止未开始的工具与后续采样。
                changed |= streams.cancel(&key);
                changed |= ask::cancel(state, streams, &key);
                changed |= approval::cancel(state, streams, &key);
                hybrid::wait::cancel_waits_for_key(streams, &key);
                // D9：同时停止本轮新建的进程与当前正在等待/交互的进程
                // （此前启动、本轮未操作的旧服务保持运行）。
                stop_turn_processes(streams, &key);
            }
            Effect::TakeBackUnansweredTurn {
                pane,
                session_id,
                user_message_id,
                assistant_message_id,
                expected_revision,
                frozen_draft,
                frozen_spans,
            } => {
                changed |= rewind::handle_take_back_unanswered_turn(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    &user_message_id,
                    &assistant_message_id,
                    expected_revision,
                    &frozen_draft,
                    &frozen_spans,
                );
            }
            Effect::AnswerAsk {
                key,
                call_id,
                submission,
            } => {
                if call_id.starts_with(hybrid::elicitation::EXTERNAL_ASK_PREFIX) {
                    changed |= hybrid::elicitation::try_answer_external_ask(
                        state,
                        streams,
                        key.pane,
                        &call_id,
                        &submission.answers,
                    );
                } else {
                    changed |= ask::answer(state, streams, &key, &call_id, submission);
                }
            }
            Effect::AnswerAsyncAsk {
                pane,
                call_id,
                questions,
                submission,
            } => {
                if ask_async::answer(
                    state,
                    streams,
                    persistence,
                    pane,
                    &call_id,
                    &questions,
                    &submission,
                ) {
                    changed = true;
                    // 空闲态投递会同步推入 `Effect::StartChatStream`：同拍立刻启动，避免悬空等待下一事件。
                    let mut start_effects = Vec::new();
                    let mut rest = Vec::with_capacity(state.effects.len());
                    for eff in std::mem::take(&mut state.effects) {
                        if matches!(eff, Effect::StartChatStream { .. }) {
                            start_effects.push(eff);
                        } else {
                            rest.push(eff);
                        }
                    }
                    state.effects = rest;
                    for eff in start_effects {
                        if let Effect::StartChatStream {
                            key,
                            assistant_id,
                            is_new_session,
                        } = eff
                        {
                            changed |= start_stream(
                                state,
                                streams,
                                sender,
                                persistence,
                                key,
                                assistant_id,
                                is_new_session,
                            );
                        }
                    }
                }
            }
            Effect::DismissAsyncAsk { pane, call_id, .. } => {
                changed |= ask_async::dismiss(state, pane, &call_id);
            }
            Effect::RequeueAsyncAsk { .. } => {}
            Effect::AnswerApproval {
                key,
                call_id,
                decision,
            } => {
                changed |= approval::answer(state, streams, persistence, &key, &call_id, decision);
            }
            Effect::PersistWorkMode {
                pane,
                session_id,
                mode,
                bound_docs,
                record_switch,
            } => {
                changed |= work_mode::persist_work_mode(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    mode,
                    bound_docs.as_deref(),
                    record_switch,
                );
            }
            Effect::OpenBuildReviewPanel {
                pane,
                session_id,
                expected_epoch,
                open_id,
            } => {
                changed |= work_mode::handle_open_build_review_panel(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    expected_epoch,
                    open_id,
                );
            }
            Effect::BuildFromPlanContext {
                pane,
                session_id,
                epoch,
                bound_docs,
                custom_message,
                post_consume_revision,
            } => {
                changed |= work_mode::finalize_direct_build_from_plan(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    epoch,
                    &bound_docs,
                    custom_message,
                    post_consume_revision,
                    false,
                );
            }
            Effect::SwitchToBuildOnly {
                pane,
                session_id,
                epoch,
                expected_pending_request_id,
            } => {
                changed |= work_mode::handle_switch_to_build_only(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    epoch,
                    expected_pending_request_id.as_deref(),
                );
            }
            Effect::ResolveBuildReview {
                pane,
                session_id,
                request_id,
                epoch,
                content_version,
                operation_id,
                decision,
            } => {
                changed |= work_mode::resolve_build_review(
                    state,
                    persistence,
                    pane,
                    &session_id,
                    &request_id,
                    epoch,
                    &content_version,
                    &operation_id,
                    decision,
                );
            }
            Effect::CompactAndBuildFromPlanContext {
                pane,
                session_id,
                epoch,
                bound_docs,
                custom_message,
            } => {
                changed |= work_mode::start_compact_and_build_from_plan_context(
                    state,
                    pane,
                    &session_id,
                    epoch,
                    bound_docs,
                    custom_message,
                );
            }
            Effect::AnswerExternalApproval {
                key,
                call_id,
                option_id,
                kind,
            } => {
                changed |= hybrid::permission::try_answer_external_approval_option(
                    state, streams, key.pane, &call_id, &option_id, &kind,
                );
            }
            Effect::AnswerExternalUrl {
                key,
                call_id,
                decision,
            } => {
                changed |= hybrid::elicitation::try_answer_external_url(
                    state, streams, key.pane, &call_id, decision,
                );
            }
            Effect::CancelExternalAsk { key, call_id } => {
                changed |= hybrid::elicitation::try_cancel_external_ask(
                    state, streams, key.pane, &call_id,
                );
            }
            Effect::Btw(effect) => {
                changed |= btw::apply_effect(state, streams, persistence, sender, effect);
            }
            Effect::LoadExternalAgents { pane, session_id } => {
                changed |= hybrid::handle_load_external_agents(
                    state,
                    streams,
                    persistence,
                    pane,
                    &session_id,
                );
            }
            Effect::StopExternalAgents {
                pane,
                session_id,
                agent_id,
            } => {
                changed |= hybrid::handle_stop_external_agents(
                    state,
                    streams,
                    persistence,
                    pane,
                    &session_id,
                    agent_id.as_deref(),
                );
            }
            Effect::CancelExternalAgents {
                pane,
                session_id,
                agent_id,
            } => {
                changed |= hybrid::handle_cancel_external_agents(
                    state,
                    streams,
                    persistence,
                    pane,
                    &session_id,
                    agent_id.as_deref(),
                );
            }
            Effect::SetExternalAgentModel {
                pane,
                session_id,
                agent_id,
                model,
            } => {
                changed |= hybrid::handle_set_external_agent_model(
                    state,
                    streams,
                    persistence,
                    pane,
                    &session_id,
                    &agent_id,
                    &model,
                );
            }
            Effect::SetExternalDefaultModel {
                pane,
                provider,
                model,
            } => {
                changed |= hybrid::handle_set_external_default_model(
                    state, streams, pane, &provider, &model,
                );
            }
            Effect::OpenOpenClawSettings => {
                changed |= openclaw::open_openclaw_settings_browser(
                    state,
                    streams.settings_url.as_deref(),
                );
            }
            effect @ Effect::ChangeSessionCwd { .. } => {
                changed |= cwd_switch::handle_manual_cd_effect(sender, effect);
            }
            effect @ Effect::DiscoverCdWorktrees { .. } => {
                changed |= cwd_switch::handle_discover_cd_worktrees_effect(sender, effect);
            }
            effect @ (Effect::LoadMoveCandidates { .. }
            | Effect::PrepareMoveSessionWorkspace { .. }
            | Effect::CommitMoveSessionWorkspace { .. }
            | Effect::OpenWorkspaceInBackground { .. }) => {
                changed |= session_move::handle_effect(state, sender, persistence, effect);
            }
            Effect::BackgroundRunningShell { pane } => {
                changed |= process_events::background_running_shell(state, streams, pane);
            }
            Effect::RevealInFileManager { path } => {
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = crate::platform::reveal_in_file_manager(&path) {
                        tracing::warn!(%error, path = %path.display(), "revealing file in file manager failed");
                    }
                });
                changed = true;
            }
            other if openclaw::is_openclaw_effect(&other) => {
                if let Some(bridge) = streams.openclaw.as_ref() {
                    bridge.dispatch(state, &other);
                }
            }
            other => {
                changed |= web::apply_effect(state, streams, sender, other);
            }
        }
    }
    changed
}

/// 在 `BeginChatTurn` 落库之前取得/复核 session guard。
///
/// 续轮的 guard 必须早于 `begin_turn` 事务：否则另一实例可在事务提交与流启动之间插入同一
/// 会话，revision 只能事后发现。取不到或存在未完成撤销时移除效应、回到 Idle 并提示原因。
pub fn guard_begin_turns(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
) -> bool {
    let dead_panes: Vec<(PaneId, u64)> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::BeginChatTurn {
                pane, generation, ..
            } if state.pane_anywhere(*pane).is_none() => Some((*pane, *generation)),
            _ => None,
        })
        .collect();
    if !dead_panes.is_empty() {
        for (pane, generation) in &dead_panes {
            streams.pending_guards.remove(&(*pane, *generation));
            tracing::debug!(
                pane = pane.raw(),
                generation = *generation,
                "dropped BeginChatTurn for closed pane"
            );
        }
        state.effects.retain(|effect| {
            !matches!(
                effect,
                Effect::BeginChatTurn { pane, generation, .. }
                    if dead_panes.contains(&(*pane, *generation))
            )
        });
    }
    let targets: Vec<(PaneId, u64, String)> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::BeginChatTurn {
                pane,
                generation,
                session_id: Some(session_id),
                ..
            } => Some((*pane, *generation, session_id.clone())),
            _ => None,
        })
        .collect();
    let mut changed = false;
    for (pane, generation, session_id) in targets {
        if streams.pending_guards.contains_key(&(pane, generation)) {
            continue;
        }
        let mut reason = persistence
            .unfinished_rewind(&session_id)
            .ok()
            .flatten()
            .map(|operation| format!("{} ({})", text::LX_REWIND_RECOVERY_BLOCKED, operation.phase));
        if reason.is_none() {
            // 统一加锁顺序：先持 session 锁再核对 compact 锁，消除先检后用 TOCTOU 竞态。
            match crate::platform::try_lock_session(&session_id) {
                Ok(Some(guard)) => match crate::platform::try_lock_compact(&session_id) {
                    Ok(Some(_compact_free)) => {
                        streams.pending_guards.insert((pane, generation), guard);
                        continue;
                    }
                    Ok(None) => {
                        drop(guard);
                        reason = Some(text::LX_CHAT_SESSION_BUSY.to_string());
                    }
                    Err(error) => {
                        drop(guard);
                        tracing::warn!(%error, "compact guard unavailable");
                        reason = Some(text::LX_CHAT_SESSION_BUSY.to_string());
                    }
                },
                Ok(None) => reason = Some(text::LX_CHAT_SESSION_BUSY.to_string()),
                Err(error) => {
                    tracing::warn!(%error, "session guard unavailable");
                    reason = Some(text::LX_CHAT_SESSION_BUSY.to_string());
                }
            }
        }
        state.effects.retain(|effect| {
            !matches!(
                effect,
                Effect::BeginChatTurn { pane: p, generation: g, .. }
                    if *p == pane && *g == generation
            )
        });
        update::on_turn_failed(state, pane, generation);
        // lx 页的反馈落在该窗格自己的 toast 槽（不占用全局覆盖层）。
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                reason.unwrap_or_default(),
                Some(pane),
                Instant::now(),
            ),
        );
        changed = true;
    }
    changed
}

/// 释放没有对应在途请求的暂存 guard（`begin_turn` 失败、效应被移除等）。
pub fn prune_pending_guards(state: &AppState, streams: &mut ChatStreams) -> bool {
    let stale: Vec<(PaneId, u64)> = streams
        .pending_guards
        .keys()
        .copied()
        .filter(|(pane, generation)| {
            !state
                .pane_anywhere(*pane)
                .is_some_and(|target| match &target.lx.chat.request {
                    RequestState::Committing {
                        generation: active, ..
                    } => active == generation,
                    RequestState::Streaming { key, .. } => key.generation == *generation,
                    _ => false,
                })
        })
        .collect();
    for key in &stale {
        streams.pending_guards.remove(key);
    }
    !stale.is_empty()
}

/// 取消已不再属于任何在途请求的轮次（窗格删除、会话切换、generation 前进）。
fn reap_stale_streams(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
) -> bool {
    let stale: Vec<RequestKey> = streams
        .cancels
        .keys()
        // 子 agent 的 key 没有对应的主窗格请求，但它有自己的句柄与生命周期；
        // 不能被「窗格里没有这个在途 assistant」这条规则误杀。
        .filter(|key| !streams.subagents.contains_key(&key.session))
        .filter(|key| !streams.btw.runs.contains_key(*key))
        .filter(|key| !state.daemon.active_sessions.contains_key(&key.session))
        .filter(|key| active_assistant_id(state, key).is_none())
        .cloned()
        .collect();
    let mut changed = false;
    for key in stale {
        // 取消通道与挂起提问/审批一并唤醒（`cancel` 内部会取走回执并回 Cancelled）。
        streams.cancel(&key);
        hybrid::wait::cancel_waits_for_key(streams, &key);
        // 归属已失效：面板也必须跟着消失，否则用户会对一个已无人接收的提问/审批作答。
        changed |= ask::clear(state, &key);
        changed |= approval::cancel(state, streams, &key);
        // 已提交 pending 的调用必须落成 cancelled，否则库里永久停在 `pending`。
        for pending in streams.take_pending(&key) {
            changed |= tool_calls::settle_begin(state, streams, persistence, pending);
        }
        // 窗格关闭/会话切换：取消已不足以表达“清理进程”，这里按本轮范围停止。
        stop_turn_processes(streams, &key);
    }
    changed | ask::sweep_orphans(state, streams) | approval::sweep_orphans(state, streams)
}

/// 该 request key 仍是窗格的在途流时，返回本轮 assistant 消息 id。
///
/// 只有通过这一检查的调用才允许写库与执行文件工具：旧 generation、其它窗格、
/// 会话切换后的迟到请求都在这里被拒绝。
pub(crate) fn active_assistant_id(state: &AppState, key: &RequestKey) -> Option<String> {
    let pane = state.pane_anywhere(key.pane)?;
    match &pane.lx.chat.request {
        RequestState::Streaming {
            key: active,
            assistant_id,
        } if active == key => Some(assistant_id.clone()),
        _ => None,
    }
}

/// 启动前失败：直接回投整轮失败终态。
fn fail_turn(sender: &mpsc::UnboundedSender<AppEvent>, key: RequestKey, code: &str) {
    tracing::warn!(
        target: "lx::agent",
        pane = key.pane.raw(),
        session = %key.session,
        generation = key.generation,
        code,
        "agent turn failed before stream"
    );
    let _ = sender.send(AppEvent::ChatNet(ChatNetEvent::Finished {
        key,
        reason: StopReason::Failed {
            code: code.to_string(),
        },
        budget_exceeded: false,
        interrupt_reason: None,
        usage: Usage::default(),
        billing: Usage::default(),
        throughput: Default::default(),
    }));
}

/// 整轮结束回投：只补一个终态（增量已随网络分块逐批投递）。
fn report_turn(
    sender: mpsc::UnboundedSender<AppEvent>,
    key: RequestKey,
    summary: TurnSummary,
    turn_index: Option<i64>,
) {
    let reason = summary.stop_reason();
    if matches!(reason, StopReason::Failed { .. }) {
        tracing::warn!(
            target: "lx::agent",
            pane = key.pane.raw(),
            session = %key.session,
            generation = key.generation,
            turn = ?turn_index,
            reason = reason.as_str(),
            usage_input = summary.usage.input,
            usage_output = summary.usage.output,
            "agent turn failed"
        );
    } else {
        tracing::info!(
            target: "lx::agent",
            pane = key.pane.raw(),
            session = %key.session,
            generation = key.generation,
            turn = ?turn_index,
            reason = reason.as_str(),
            usage_input = summary.usage.input,
            usage_output = summary.usage.output,
            "agent turn finished"
        );
    }
    let _ = sender.send(AppEvent::ChatNet(ChatNetEvent::Finished {
        key,
        reason: summary.stop_reason(),
        budget_exceeded: summary.budget_exceeded,
        interrupt_reason: summary.partial_reason,
        usage: summary.usage,
        billing: summary.billing,
        throughput: summary.throughput,
    }));
}

/// 网络事件回投处理：按 key 过滤后转 update。
pub fn handle_net_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    event: ChatNetEvent,
) -> bool {
    // 旁路问答：独立 child session；未知/已结束的 BTW 事件直接丢弃，绝不进入主对话。
    if let ChatNetEvent::Delta { key, .. } | ChatNetEvent::Finished { key, .. } = &event
        && (streams.btw.runs.contains_key(key) || streams.btw.sessions.contains(&key.session))
    {
        return btw::handle_net_event(state, streams, persistence, event);
    }
    // 子 agent 增量走独立分流：绝不进入主对话。
    if let ChatNetEvent::Delta { key, .. } | ChatNetEvent::Finished { key, .. } = &event
        && streams.subagents.contains_key(&key.session)
    {
        return handle_subagent_net_event(state, streams, event);
    }
    match event {
        ChatNetEvent::SessionCost { .. } => false,
        ChatNetEvent::StepStarted { key, estimate, .. } => {
            // 仅校验当前活跃流归属后登记 pending 估算，不改当前展示。
            if active_assistant_id(state, &key).is_some()
                && let Some(target) = state.pane_mut_anywhere(key.pane)
            {
                target.lx.chat.begin_step(estimate);
            }
            false
        }
        ChatNetEvent::UsageCommitted { session_id } => {
            let affected = persistence
                .database()
                .and_then(|db| db.affected_root_sessions_for_usage(&session_id).ok())
                .unwrap_or_else(|| vec![session_id]);
            let mut changed = false;
            for root_sid in affected {
                let bound = state.all_pane_ids().into_iter().any(|pane| {
                    state
                        .pane_anywhere(pane)
                        .is_some_and(|t| t.lx.chat.session_id.as_deref() == Some(root_sid.as_str()))
                });
                if bound
                    && let Some(breakdown) = persistence
                        .database()
                        .and_then(|db| db.session_family_cost_breakdown(&root_sid).ok())
                {
                    changed |=
                        update::set_session_cost_breakdown_for_session(state, &root_sid, breakdown);
                }
            }
            changed
        }
        ChatNetEvent::Delta { key, deltas } => {
            // AI Web 是纯内存会话：不写 checkpoint，也不触发任何 DB 快照调度。
            if !web::is_ai_web_session(&key.session) {
                // 累计字节：超过间隔或阈值时入队一次 checkpoint（合并写盘）。
                let bytes: usize = deltas.iter().map(ChatDelta::payload_bytes).sum();
                let entry = streams
                    .checkpoints
                    .entry(key.clone())
                    .or_insert_with(|| (std::time::Instant::now(), 0));
                entry.1 += bytes;
                let due = entry.1 >= CHECKPOINT_BYTES || entry.0.elapsed() >= CHECKPOINT_INTERVAL;
                if due {
                    *entry = (std::time::Instant::now(), 0);
                    schedule_checkpoint(state, &key);
                }
            }
            update::on_stream_delta(state, &key, &deltas)
        }
        ChatNetEvent::Finished {
            key,
            reason,
            budget_exceeded: _,
            interrupt_reason,
            usage,
            billing,
            throughput,
        } => {
            // 取出整轮暂存的 Stop Hook，待助手消息终态结算后再统一落库展示。
            let pending_stops = streams.hooks.take_stop_hooks(&key);
            // 登录 / 驱动错误在 lx 窗格内立即可见（AI Web 没有 DB 历史可回溯）。
            web::notify_failure(state, &key, &reason);
            // 清除在途取消句柄、checkpoint 与冻结工作区。
            streams.finish(&key);
            // 防御 sweep：流程走完时不应还剩面板；留下就是悬挂 sender。
            let cleared =
                ask::cancel(state, streams, &key) | approval::cancel(state, streams, &key);
            let mut settled = update::on_stream_finished_with_interrupt_reason(
                state,
                &key,
                &reason,
                interrupt_reason,
                usage,
                billing,
                throughput,
            );
            // 本轮若无后续工具边界（例如正在输出最终正文时用户手动停掉 Subagent/External 或取消 Preview），
            // 在本轮封口瞬间把未消费的状态更新落到消息列表末尾，用户立即可见且下一轮自动带给模型。
            if flush_post_turn_standalone_injection(
                state,
                streams,
                persistence,
                key.pane,
                &key.session,
            )
            .is_some()
            {
                settled = true;
            }
            if matches!(reason, crate::chat::events::StopReason::Complete)
                && ask_async::drain_if_idle(state, persistence, key.pane)
            {
                settled = true;
            }
            for stop_item in pending_stops {
                if let Some(record) = hooks::persist_hook_summary_at(
                    persistence,
                    &stop_item.workspace,
                    &stop_item.session_id,
                    &stop_item.summary,
                    &stop_item.contexts,
                    None,
                    None,
                ) {
                    settled |=
                        update::on_hook_persisted(state, key.pane, &stop_item.session_id, &record);
                }
            }
            settled | cleared
        }
    }
}

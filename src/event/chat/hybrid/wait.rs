//! `hybrid_agent(action="wait")` 的异步等待、父轮取消响应与结果结算。
//!
//! 监听各运行中外部实例的 `done` 通道以及父轮 `cancel` 信号，
//! 支持 `targets` 为空（等待会话全部活跃外部实例）、精确或唯一前缀寻址、
//! `WaitMode::All` / `WaitMode::Any` 与 `timeout_ms` 超时返回。

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::{oneshot, watch};

use crate::app::state::{AppState, RequestKey};
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    ERR_NOT_FOUND, ERR_UNAVAILABLE, ExternalAgentItemView, ExternalAgentStatus, HybridOutcome,
    MAX_EXTERNAL_WAIT_TARGETS, MAX_EXTERNAL_WAIT_TIMEOUT_MS,
};
use crate::db::chat::ExternalRunRecord;
use crate::db::service::Persistence;
use crate::event::AppEvent;

use super::super::ChatStreams;
use super::{HybridAcpEvent, resolve_db_workspace, stream};

/// 登记在 [`super::HybridRuntimeStore::pending_waits`] 中的挂起等待条目。
pub(crate) struct PendingExternalWait {
    pub(crate) key: RequestKey,
    pub(crate) workspace: Option<std::path::PathBuf>,
    pub(crate) targets: Vec<String>,
    pub(crate) all: bool,
    pub(crate) mode: WaitMode,
    pub(crate) timed_out_flag: Arc<AtomicBool>,
    pub(crate) parent_cancelled_flag: Arc<AtomicBool>,
    pub(crate) reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
}

/// 启动 `hybrid_agent(action="wait")`：立即结算或登记后台异步等待器。
#[allow(clippy::too_many_arguments)]
pub(crate) fn wait(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    requested: Vec<String>,
    mode: WaitMode,
    timeout_ms: u64,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let Some(sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return false;
    };
    let workspace = resolve_db_workspace(state, streams, &key);
    let db_records = load_session_records(persistence, workspace.as_deref(), &key.session);
    let all = requested.is_empty();

    let targets = if all {
        collect_all_session_targets(streams, &key.session, &db_records)
    } else {
        match resolve_explicit_targets(streams, &key.session, &db_records, &requested) {
            Ok(resolved) => resolved,
            Err(code) => {
                let _ = reply.send(Err(HostError::Failed { code }));
                return false;
            }
        }
    };

    if !all && targets.len() > MAX_EXTERNAL_WAIT_TARGETS {
        let _ = reply.send(Err(HostError::Failed {
            code: "too many external wait targets".to_string(),
        }));
        return false;
    }

    if targets.is_empty() {
        let _ = reply.send(Ok(HybridOutcome::Waited {
            timed_out: false,
            all,
            mode,
            agents: Vec::new(),
        }));
        return false;
    }

    // `WaitMode::Any` 下只要已有目标不处于 `running`，立即返回现状。
    if mode == WaitMode::Any && targets.iter().any(|id| !is_handle_running(streams, id)) {
        let agents = collect_agent_items(
            streams,
            persistence,
            workspace.as_deref(),
            &key.session,
            &targets,
        );
        let changed = mark_wait_delivered(state, streams, &key.session, &targets);
        let _ = reply.send(Ok(HybridOutcome::Waited {
            timed_out: false,
            all,
            mode,
            agents,
        }));
        return changed;
    }

    // `WaitMode::All` 下只要已有目标进入 `failed` 终态，立即提前唤醒，不阻塞等待其余兄弟。
    if mode == WaitMode::All
        && targets
            .iter()
            .any(|id| is_target_failed(streams, &db_records, id))
    {
        let agents = collect_agent_items(
            streams,
            persistence,
            workspace.as_deref(),
            &key.session,
            &targets,
        );
        let changed = mark_wait_delivered(state, streams, &key.session, &targets);
        let _ = reply.send(Ok(HybridOutcome::Waited {
            timed_out: false,
            all,
            mode,
            agents,
        }));
        return changed;
    }

    let mut receivers: Vec<(String, watch::Receiver<bool>)> = Vec::new();
    let mut paused_rxs: Vec<watch::Receiver<bool>> = Vec::new();
    for id in &targets {
        if let Some(handle) = streams.hybrid.runs.get(id)
            && handle.parent_session == key.session
            && handle.status == ExternalAgentStatus::Running
        {
            receivers.push((id.clone(), handle.done.subscribe()));
            paused_rxs.push(handle.interaction_paused.subscribe());
        }
    }

    if receivers.is_empty() {
        let agents = collect_agent_items(
            streams,
            persistence,
            workspace.as_deref(),
            &key.session,
            &targets,
        );
        let changed = mark_wait_delivered(state, streams, &key.session, &targets);
        let _ = reply.send(Ok(HybridOutcome::Waited {
            timed_out: false,
            all,
            mode,
            agents,
        }));
        return changed;
    }

    let wait_id = streams.hybrid.alloc_seq();
    let timed_out_flag = Arc::new(AtomicBool::new(false));
    let parent_cancelled_flag = Arc::new(AtomicBool::new(false));
    let timed_out_bg = Arc::clone(&timed_out_flag);
    let cancelled_bg = Arc::clone(&parent_cancelled_flag);
    let mut parent_cancel = streams.cancels.get(&key).map(|tx| tx.subscribe());
    let mut failed_rx = streams.hybrid.subscribe_failed();
    let mut user_stops = streams.subscribe_user_stop();
    let watched_targets: HashSet<String> = targets.iter().cloned().collect();

    streams.hybrid.pending_waits.insert(
        wait_id,
        PendingExternalWait {
            key,
            workspace,
            targets,
            all,
            mode,
            timed_out_flag,
            parent_cancelled_flag,
            reply,
        },
    );

    let timeout = Duration::from_millis(timeout_ms.min(MAX_EXTERNAL_WAIT_TIMEOUT_MS));
    tokio::spawn(async move {
        let mut active: HashSet<String> = receivers.iter().map(|(id, _)| id.clone()).collect();
        let mut watchers = tokio::task::JoinSet::new();
        for (target, mut receiver) in receivers {
            watchers.spawn(async move {
                loop {
                    if *receiver.borrow_and_update() {
                        return target;
                    }
                    if receiver.changed().await.is_err() {
                        return target;
                    }
                }
            });
        }

        let sleep = sleep_with_pause(timeout, paused_rxs);
        tokio::pin!(sleep);
        let mut failed_open = mode == WaitMode::All;
        let mut user_stops_open = true;
        loop {
            tokio::select! {
                biased;
                _ = wait_parent_cancel(&mut parent_cancel) => {
                    cancelled_bg.store(true, Ordering::Release);
                    let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                    return;
                }
                _ = &mut sleep => {
                    timed_out_bg.store(true, Ordering::Release);
                    let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                    return;
                }
                res = failed_rx.recv(), if failed_open => {
                    match res {
                        Ok(failed_id) => {
                            if watched_targets.contains(&failed_id) {
                                let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                                return;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // 滞后可能已错过某目标失败事件，唤醒主循环重检当前状态。
                            let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                            return;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            failed_open = false;
                        }
                    }
                }
                res = user_stops.recv(), if user_stops_open => {
                    match res {
                        Ok(stopped_id) => {
                            if active.remove(&stopped_id) && (mode == WaitMode::Any || active.is_empty()) {
                                let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                                return;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                            return;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            user_stops_open = false;
                        }
                    }
                }
                joined = watchers.join_next() => {
                    match joined {
                        None | Some(Err(_)) => break,
                        Some(Ok(target)) => {
                            if !active.remove(&target) {
                                continue;
                            }
                            if mode == WaitMode::Any || active.is_empty() {
                                let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
                                return;
                            }
                        }
                    }
                }
            }
        }
        let _ = sender.send(AppEvent::HybridAcp(HybridAcpEvent::WaitReady { wait_id }));
    });
    false
}

/// 判断目标当前是否已经处于 `Failed` 终态（且未被用户主动停止）。
fn is_target_failed(
    streams: &ChatStreams,
    db_records: &[crate::db::chat::ExternalRunRecord],
    agent_id: &str,
) -> bool {
    if streams.hybrid.user_stopped.contains(agent_id) {
        return false;
    }
    if let Some(handle) = streams.hybrid.runs.get(agent_id) {
        return handle.status == ExternalAgentStatus::Failed;
    }
    db_records
        .iter()
        .find(|rec| rec.agent_id == agent_id)
        .is_some_and(|rec| {
            ExternalAgentStatus::parse(&rec.status) == Some(ExternalAgentStatus::Failed)
        })
}

/// 处理 `HybridAcpEvent::WaitReady`：检查是否被父轮取消，否则汇总目标状态与报告回执。
pub(crate) fn handle_wait_ready(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    wait_id: u64,
) -> bool {
    let Some(wait_entry) = streams.hybrid.pending_waits.remove(&wait_id) else {
        return false;
    };
    if wait_entry.reply.is_closed() {
        return false;
    }

    let cancelled = wait_entry.parent_cancelled_flag.load(Ordering::Acquire)
        || streams
            .cancels
            .get(&wait_entry.key)
            .is_some_and(|tx| *tx.borrow());
    if cancelled {
        let _ = wait_entry.reply.send(Err(HostError::Cancelled));
        return false;
    }

    let still_running = wait_entry
        .targets
        .iter()
        .any(|id| is_handle_running(streams, id));
    let timed_out = wait_entry.timed_out_flag.load(Ordering::Acquire) && still_running;

    let agents = collect_agent_items(
        streams,
        persistence,
        wait_entry.workspace.as_deref(),
        &wait_entry.key.session,
        &wait_entry.targets,
    );
    let changed = mark_wait_delivered(state, streams, &wait_entry.key.session, &wait_entry.targets);
    let _ = wait_entry.reply.send(Ok(HybridOutcome::Waited {
        timed_out,
        all: wait_entry.all,
        mode: wait_entry.mode,
        agents,
    }));
    changed
}

/// 取消指定主轮 `RequestKey` 上所有挂起的外部 `wait`。
pub(crate) fn cancel_waits_for_key(streams: &mut ChatStreams, key: &RequestKey) {
    let wait_ids: Vec<u64> = streams
        .hybrid
        .pending_waits
        .iter()
        .filter(|(_, entry)| &entry.key == key)
        .map(|(id, _)| *id)
        .collect();
    for id in wait_ids {
        if let Some(entry) = streams.hybrid.pending_waits.remove(&id) {
            let _ = entry.reply.send(Err(HostError::Cancelled));
        }
    }
}

fn load_session_records(
    persistence: &Persistence,
    workspace: Option<&Path>,
    session_id: &str,
) -> Vec<ExternalRunRecord> {
    let Some((db, ws)) = persistence.database().zip(workspace) else {
        return Vec::new();
    };
    db.list_external_runs(ws, session_id).unwrap_or_default()
}

fn collect_all_session_targets(
    streams: &ChatStreams,
    parent_session: &str,
    db_records: &[ExternalRunRecord],
) -> Vec<String> {
    let mut live: Vec<(i64, String)> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == parent_session
                && (h.status == ExternalAgentStatus::Running || !h.wait_result_delivered)
        })
        .map(|h| (h.started_at_ms, h.agent_id.clone()))
        .collect();
    live.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut targets: Vec<String> = live.into_iter().map(|(_, id)| id).collect();

    // 补充本进程内已脱离 `runs` 但终态结果尚未被 `wait` 交付一次的外部实例（排除 Cancelled）。
    for record in db_records {
        if streams
            .hybrid
            .undelivered_terminal_runs
            .contains_key(&record.agent_id)
            && ExternalAgentStatus::parse(&record.status) != Some(ExternalAgentStatus::Cancelled)
            && !targets.contains(&record.agent_id)
        {
            targets.push(record.agent_id.clone());
        }
    }
    targets
}

/// 将本轮 `wait` 结算返回的非 `Running` 目标标记为已交付，并同步清除 UI 视图的 `wait_pending_delivery`。
///
/// 仍在 `Running` 的目标（如超时或 `WaitMode::Any` 提前返回时未完成者）保持未交付。
fn mark_wait_delivered(
    state: &mut AppState,
    streams: &mut ChatStreams,
    parent_session: &str,
    targets: &[String],
) -> bool {
    let mut changed = false;
    let mut cleared_ids: Vec<String> = Vec::new();

    for id in targets {
        if is_handle_running(streams, id) {
            continue;
        }
        let mut updated_handle = None;
        if let Some(handle) = streams.hybrid.runs.get_mut(id)
            && handle.parent_session == parent_session
            && !handle.wait_result_delivered
        {
            handle.wait_result_delivered = true;
            updated_handle = Some((handle.parent_pane, handle.to_run_view()));
        }
        if let Some((pane, view)) = updated_handle {
            stream::broadcast_external_run_update(state, pane, parent_session, view);
            changed = true;
        }
        if streams
            .hybrid
            .undelivered_terminal_runs
            .remove(id)
            .is_some()
        {
            cleared_ids.push(id.clone());
        }
    }

    if !cleared_ids.is_empty() {
        for pane_id in state.all_pane_ids() {
            if let Some(pane) = state.pane_mut_anywhere(pane_id)
                && pane.lx.chat.session_id.as_deref() == Some(parent_session)
            {
                let mut pane_dirty = false;
                for id in &cleared_ids {
                    if let Some(run) = pane.lx.external_agents.by_agent_mut(id)
                        && run.wait_pending_delivery
                    {
                        run.wait_pending_delivery = false;
                        pane_dirty = true;
                    }
                }
                if pane_dirty {
                    pane.lx.external_agents.cards_dirty = true;
                    changed = true;
                }
            }
        }
    }
    changed
}

fn resolve_explicit_targets(
    streams: &ChatStreams,
    parent_session: &str,
    db_records: &[ExternalRunRecord],
    requested: &[String],
) -> Result<Vec<String>, String> {
    let mut resolved = Vec::with_capacity(requested.len());
    for raw in requested {
        let trimmed = raw.trim();
        let canonical = resolve_single_target(streams, parent_session, db_records, trimmed)
            .ok_or_else(|| ERR_NOT_FOUND.to_string())?;
        if !resolved.contains(&canonical) {
            resolved.push(canonical);
        }
    }
    Ok(resolved)
}

fn resolve_single_target(
    streams: &ChatStreams,
    parent_session: &str,
    db_records: &[ExternalRunRecord],
    target: &str,
) -> Option<String> {
    if target.is_empty() {
        return None;
    }
    if let Some(handle) = streams
        .hybrid
        .runs
        .get(target)
        .filter(|h| h.parent_session == parent_session)
    {
        return Some(handle.agent_id.clone());
    }
    let mut live_prefix = streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.parent_session == parent_session && h.agent_id.starts_with(target));
    if let Some(first) = live_prefix.next() {
        return live_prefix.next().is_none().then(|| first.agent_id.clone());
    }

    if let Some(exact) = db_records.iter().find(|r| r.agent_id == target) {
        return Some(exact.agent_id.clone());
    }
    let mut db_prefix = db_records.iter().filter(|r| r.agent_id.starts_with(target));
    let first = db_prefix.next()?;
    db_prefix.next().is_none().then(|| first.agent_id.clone())
}

fn is_handle_running(streams: &ChatStreams, agent_id: &str) -> bool {
    streams
        .hybrid
        .runs
        .get(agent_id)
        .is_some_and(|h| h.status == ExternalAgentStatus::Running)
}

fn collect_agent_items(
    streams: &ChatStreams,
    persistence: &Persistence,
    workspace: Option<&Path>,
    parent_session: &str,
    targets: &[String],
) -> Vec<ExternalAgentItemView> {
    let db_records = load_session_records(persistence, workspace, parent_session);
    let mut items = Vec::with_capacity(targets.len());
    for id in targets {
        let user_stopped = streams.hybrid.user_stopped.contains(id);
        if let Some(handle) = streams.hybrid.runs.get(id) {
            items.push(handle.to_item_view(user_stopped));
        } else if let Some(record) = db_records.iter().find(|r| &r.agent_id == id) {
            let status = normalized_db_fallback_status(streams, record);
            items.push(item_view_from_record_with_status(
                record,
                user_stopped,
                Some(status),
            ));
        }
    }
    items
}

/// 对内存中无活跃/在途句柄的 DB 回退记录规范化陈旧状态（`running` → `interrupted`，`idle` → `completed`）。
pub(super) fn normalized_db_fallback_status(
    streams: &ChatStreams,
    record: &ExternalRunRecord,
) -> String {
    let is_live_or_pending = streams.hybrid.runs.contains_key(&record.agent_id)
        || streams.hybrid.pending_spawns.contains_key(&record.agent_id)
        || streams
            .hybrid
            .pending_resumes
            .contains_key(&record.agent_id);
    if is_live_or_pending {
        return record.status.clone();
    }
    match ExternalAgentStatus::parse(&record.status) {
        Some(ExternalAgentStatus::Running) => ExternalAgentStatus::Interrupted.as_str().to_string(),
        Some(ExternalAgentStatus::Idle) => ExternalAgentStatus::Completed.as_str().to_string(),
        _ => record.status.clone(),
    }
}

pub(crate) fn item_view_from_record_with_status(
    record: &ExternalRunRecord,
    stopped_by_user: bool,
    status_override: Option<String>,
) -> ExternalAgentItemView {
    ExternalAgentItemView {
        agent_id: record.agent_id.clone(),
        provider: record.provider.clone(),
        title: record.title.clone(),
        status: if stopped_by_user {
            "stopped".to_string()
        } else {
            status_override.unwrap_or_else(|| record.status.clone())
        },
        acp_session_id: Some(record.acp_session_id.clone()),
        cwd: record.cwd.clone(),
        model: record.model.clone(),
        live_activity: None,
        report: record.last_report.clone(),
        error: record.error_message.clone(),
        stopped_by_user,
    }
}

async fn wait_parent_cancel(cancel: &mut Option<watch::Receiver<bool>>) {
    match cancel {
        Some(receiver) => loop {
            if *receiver.borrow_and_update() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        },
        None => std::future::pending::<()>().await,
    }
}

/// 可暂停的 `wait` 超时等待：被等待实例处于挂起审批/提问态时冻结倒计时预算，无忙轮询。
async fn sleep_with_pause(mut remaining: Duration, mut paused_rxs: Vec<watch::Receiver<bool>>) {
    while remaining > Duration::ZERO {
        if paused_rxs.is_empty() {
            tokio::time::sleep(remaining).await;
            return;
        }
        let mut is_paused = false;
        for rx in &mut paused_rxs {
            if *rx.borrow_and_update() {
                is_paused = true;
            }
        }
        if is_paused {
            let _ = wait_any_pause_change(&mut paused_rxs).await;
            continue;
        }
        let start = tokio::time::Instant::now();
        tokio::select! {
            biased;
            _ = tokio::time::sleep(remaining) => return,
            changed = wait_any_pause_change(&mut paused_rxs) => {
                remaining = remaining.saturating_sub(start.elapsed());
                if !changed && paused_rxs.is_empty() {
                    tokio::time::sleep(remaining).await;
                    return;
                }
            }
        }
    }
}

async fn wait_any_pause_change(paused_rxs: &mut Vec<watch::Receiver<bool>>) -> bool {
    if paused_rxs.is_empty() {
        return false;
    }
    let futures: Vec<_> = paused_rxs
        .iter_mut()
        .map(|rx| Box::pin(rx.changed()))
        .collect();
    let (res, idx, _) = futures::future::select_all(futures).await;
    if res.is_err() {
        paused_rxs.swap_remove(idx);
    }
    true
}

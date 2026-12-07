//! `wait_agent` 的等待/续等/结算：从生命周期模块拆出，保持单文件职责与行数上限。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use tokio::sync::oneshot;

use super::*;
use crate::chat::agent::{
    AgentStatusView, MAX_WAIT_TARGETS, NOT_FOUND_CODE, SubagentOutcome, WaitMode,
};

/// wait：等目标结束或超时；结果由事件层读库结算。
///
/// `targets` 为空且 `all` 为真时表示“本会话所有子 agent”。`wait_for=all` 下
/// `timeout_ms` 作为真实截止时间：到期仍未结束返回 `timed_out: true`；若任一目标
/// 提前进入 `failed` 终态则立刻唤醒调用方，不再傻等仍在运行的兄弟目标。
// 等待参数包含目标、模式、超时、续等开关与回执；拆成一个结构只会增加搬运层。
#[allow(clippy::too_many_arguments)]
pub(super) fn wait(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    requested: Vec<String>,
    all: bool,
    mode: WaitMode,
    timeout_ms: u64,
    auto_continue: bool,
    reply: oneshot::Sender<Result<SubagentOutcome, HostError>>,
) {
    let Some(sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: "subagent event channel unavailable".into(),
        }));
        return;
    };
    let parent = key.session.clone();
    let tree = persistence
        .database()
        .and_then(|database| {
            streams
                .db_workspaces
                .get(&key)
                .map(|workspace| super::runner::load_subagent_tree(database, workspace, &parent))
        })
        .unwrap_or_else(|| super::runner::SubagentTree {
            root_session: parent.clone(),
            caller_depth: 0,
            caller_path: crate::chat::agent::ROOT_AGENT_PATH.to_string(),
            records: Vec::new(),
        });
    let root_session = tree.root_session.clone();
    let records = tree.records.clone();
    let unique: Vec<String> = if all && requested.is_empty() {
        collect_wait_all_targets(streams, persistence, &key, &tree)
    } else {
        let mut unique = Vec::new();
        for target in requested {
            let trimmed = target.trim();
            let resolved = super::runner::resolve_tree_target(&tree, trimmed);
            if let Some(record) = resolved
                && (record.child_session_id == key.session
                    || record.agent_path.eq_ignore_ascii_case(&tree.caller_path))
            {
                let _ = reply.send(Err(invalid_target(&format!(
                    "subagent target `{target}` cannot wait on itself"
                ))));
                return;
            }
            let resolved = resolved
                .map(|record| record.agent_id.clone())
                .or_else(|| {
                    streams
                        .subagents
                        .values()
                        .find(|handle| {
                            handle.root_session == root_session
                                && crate::chat::agent::matches_agent_target(
                                    &handle.agent_id,
                                    handle.nickname.as_deref(),
                                    Some(&handle.agent_path),
                                    &tree.caller_path,
                                    trimmed,
                                )
                        })
                        .map(|handle| handle.agent_id.clone())
                })
                .unwrap_or(target);
            if !unique.contains(&resolved) {
                unique.push(resolved);
            }
        }
        unique
    };
    if !all && unique.len() > MAX_WAIT_TARGETS {
        let _ = reply.send(Err(HostError::Failed {
            code: "invalid wait targets".into(),
        }));
        return;
    }
    if !all {
        // 显式目标必须属于本根会话树（在册句柄或 DB 记录）。
        let known =
            |agent_id: &str| {
                streams.subagents.values().any(|handle| {
                    handle.agent_id == agent_id && handle.root_session == root_session
                }) || records.iter().any(|record| record.agent_id == agent_id)
            };
        if unique.iter().any(|target| !known(target)) {
            let _ = reply.send(Err(HostError::Failed {
                code: NOT_FOUND_CODE.to_string(),
            }));
            return;
        }
    }
    // any：调用时已经有一个目标到达终态（结束或已被用户停止），立即结算；
    // 不能再等其它 running 目标。
    if mode == WaitMode::Any
        && unique.iter().any(|target| {
            if streams.user_stopped.contains(target) {
                return true;
            }
            let handle_running = streams
                .subagents
                .values()
                .any(|handle| handle.agent_id == *target && handle.status == STATUS_RUNNING);
            let record_running = records
                .iter()
                .find(|record| &record.agent_id == target)
                .is_some_and(|record| record.status == STATUS_RUNNING);
            !handle_running && !record_running
        })
    {
        let outcome = settle_wait_with_state(
            Some(state),
            streams,
            persistence,
            &key,
            &unique,
            false,
            all,
            mode,
        );
        let _ = reply.send(outcome);
        return;
    }
    if mode == WaitMode::All && any_target_failed(streams, persistence, &key, &unique) {
        let outcome = settle_wait_with_state(
            Some(state),
            streams,
            persistence,
            &key,
            &unique,
            false,
            all,
            mode,
        );
        let _ = reply.send(outcome);
        return;
    }
    // 收集运行中句柄的完成接收端；全部已结束或已被用户停止则立刻结算。
    // 停止是终态：等待绝不能停在已被用户停掉的目标上。
    let mut receivers: Vec<(String, watch::Receiver<bool>)> = Vec::new();
    for agent_id in &unique {
        if streams.user_stopped.contains(agent_id) {
            continue;
        }
        if let Some(handle) = streams
            .subagents
            .values()
            .find(|handle| handle.agent_id == *agent_id && handle.status == STATUS_RUNNING)
        {
            receivers.push((agent_id.clone(), handle.done.subscribe()));
        }
    }
    if receivers.is_empty() {
        let outcome = settle_wait_with_state(
            Some(state),
            streams,
            persistence,
            &key,
            &unique,
            false,
            all,
            mode,
        );
        let _ = reply.send(outcome);
        return;
    }
    let effective_timeout_ms = timeout_ms.min(crate::chat::agent::MAX_WAIT_TIMEOUT_MS);
    let timeout = Duration::from_millis(effective_timeout_ms);
    // 主轮 Esc 只取消等待本身，不取消被等待的子 agent：子 agent 继续跑，
    // 结果留在 Agents 面板；用户可在面板 `^d` 精确停止选中的那个。
    let mut parent_cancel = streams.cancels.get(&key).map(|sender| sender.subscribe());
    // 用户主动停止目标时把目标从等待集合剔除并**立即结算**：停止是终态，
    // 不能让主轮永远停在一个已经不会结束的目标上。订阅必须在 spawn 之前完成，
    // 避免停止事件落在订阅窗口之外。
    let mut user_stops = streams.subscribe_user_stop();
    let watched = unique.clone();
    tokio::spawn(async move {
        let started = tokio::time::Instant::now();
        // 仍参与等待的目标（有运行句柄、且未被用户停止）。
        let mut active: std::collections::HashSet<String> =
            receivers.iter().map(|(target, _)| target.clone()).collect();
        let mut watchers = tokio::task::JoinSet::new();
        for (target, mut receiver) in receivers {
            watchers.spawn(async move {
                loop {
                    if *receiver.borrow() {
                        return target;
                    }
                    if receiver.changed().await.is_err() {
                        return target;
                    }
                }
            });
        }
        let sleep = tokio::time::sleep(timeout);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                biased;
                agent_id = next_user_stop(&mut user_stops, &watched) => {
                    // 停止即终态：Any 立即结算；All 继续等剩余目标，
                    // 剩余目标全部停止时同样立即结算，绝不挂起主轮。
                    if !active.remove(&agent_id) {
                        continue;
                    }
                    if mode == WaitMode::Any || active.is_empty() {
                        let _ = sender.send(AppEvent::SubagentWaitReady {
                            key,
                            targets: watched.clone(),
                            timed_out: false,
                            all,
                            mode,
                            timeout_ms: effective_timeout_ms,
                            auto_continue,
                            reply,
                        });
                        return;
                    }
                }
                _ = wait_parent_cancel(&mut parent_cancel) => {
                    let _ = reply.send(Err(HostError::Cancelled));
                    return;
                }
                _ = &mut sleep => {
                    // 超时：返回 timed_out = true（除非测试路径显式传 auto_continue）。
                    let _ = sender.send(AppEvent::SubagentWaitReady {
                        key,
                        targets: watched.clone(),
                        timed_out: true,
                        all,
                        mode,
                        timeout_ms: effective_timeout_ms,
                        auto_continue,
                        reply,
                    });
                    return;
                }
                joined = watchers.join_next() => {
                    let Some(Ok(target)) = joined else { continue; };
                    // 已被用户停止的目标：完成事件不参与结算，继续等其它目标。
                    if !active.remove(&target) {
                        continue;
                    }
                    // Any 或全部完成立即结算；All 仍有兄弟在跑时回投事件循环检查是否 failed，
                    // 若未 failed 则按剩余超时预算继续等待。
                    let wake_immediately = mode == WaitMode::Any || active.is_empty();
                    let remaining_ms = effective_timeout_ms
                        .saturating_sub(started.elapsed().as_millis() as u64);
                    let _ = sender.send(AppEvent::SubagentWaitReady {
                        key,
                        targets: watched.clone(),
                        timed_out: !wake_immediately && remaining_ms == 0,
                        all,
                        mode,
                        timeout_ms: if wake_immediately {
                            effective_timeout_ms
                        } else {
                            remaining_ms
                        },
                        auto_continue,
                        reply,
                    });
                    return;
                }
            }
        }
    });
}

/// 等待父轮取消信号（Esc / 关窗格 / 切换会话）。
async fn wait_parent_cancel(cancel: &mut Option<watch::Receiver<bool>>) {
    match cancel {
        Some(receiver) => loop {
            if *receiver.borrow() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        },
        None => std::future::pending::<()>().await,
    }
}

/// 取下一条命中等待目标的用户停止通知；无关通知与滞后直接跳过。
async fn next_user_stop(
    receiver: &mut tokio::sync::broadcast::Receiver<String>,
    watched: &[String],
) -> String {
    loop {
        match receiver.recv().await {
            Ok(agent_id) if watched.contains(&agent_id) => return agent_id,
            Ok(_) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// 等待目标本身（调用者自己）不是合法目标：稳定错误、且不进入等待。
fn invalid_target(message: &str) -> HostError {
    HostError::Failed {
        code: message.to_string(),
    }
}

/// 空 `targets` `wait_agent` 的严格后代筛选：
/// 只纳入正在运行、有排队输入或存在尚未投递给当前父会话报告的后代；
/// 已完成且报告已交付、或仅 `resume_agent` 停在 `idle` 尚未 `send_input` 的旧 agent 一律过滤。
fn collect_wait_all_targets(
    streams: &ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    tree: &super::runner::SubagentTree,
) -> Vec<String> {
    let (queue_states, pending_agent_ids): (
        HashMap<String, crate::db::chat::SubagentQueueState>,
        HashSet<String>,
    ) = persistence
        .database()
        .zip(streams.db_workspaces.get(key))
        .map(|(database, workspace)| {
            let queues = super::runner::tree_queue_states(database, workspace, tree);
            let pending = database
                .pending_reports(workspace, &key.session)
                .unwrap_or_default()
                .into_iter()
                .map(|report| report.agent_id)
                .collect();
            (queues, pending)
        })
        .unwrap_or_default();
    let mut unique: Vec<String> = tree
        .records
        .iter()
        .filter(|record| {
            is_wait_all_candidate(
                streams,
                &key.session,
                &tree.caller_path,
                record,
                &queue_states,
                &pending_agent_ids,
            )
        })
        .map(|record| record.agent_id.clone())
        .collect();
    // 防竞态：补充仅在内存运行但尚未反映到 DB 记录里的严格后代。
    for handle in streams.subagents.values() {
        if handle.root_session == tree.root_session
            && handle.status == STATUS_RUNNING
            && !handle.closed_without_report
            && !streams.user_stopped.contains(&handle.agent_id)
            && handle.child_session_id != key.session
            && crate::chat::agent::is_strict_descendant_path(&tree.caller_path, &handle.agent_path)
            && !unique.contains(&handle.agent_id)
        {
            unique.push(handle.agent_id.clone());
        }
    }
    unique
}

/// 判定一个严格后代是否应被空 `targets` 的 `wait_agent` 纳入：
/// 1. 正在运行中（内存句柄 `STATUS_RUNNING` 且未被用户停止，或 DB 记录 `STATUS_RUNNING`）；
/// 2. 存在待执行的排队输入（`queued_count > 0`）；
/// 3. 存在尚未投递给当前调用者父会话的报告（`record.parent_session_id == caller_session` 且在 `pending_agent_ids` 中）。
fn is_wait_all_candidate(
    streams: &ChatStreams,
    caller_session: &str,
    caller_path: &str,
    record: &crate::db::chat::SubagentRecord,
    queue_states: &HashMap<String, crate::db::chat::SubagentQueueState>,
    pending_agent_ids: &HashSet<String>,
) -> bool {
    if record.child_session_id == caller_session
        || !crate::chat::agent::is_strict_descendant_path(caller_path, &record.agent_path)
    {
        return false;
    }
    let user_stopped = streams.user_stopped.contains(&record.agent_id);
    let handle_running = !user_stopped
        && streams.subagents.values().any(|handle| {
            handle.agent_id == record.agent_id
                && handle.status == STATUS_RUNNING
                && !handle.closed_without_report
        });
    let record_running = !user_stopped && record.status == STATUS_RUNNING;
    let has_queued = queue_states
        .get(&record.agent_id)
        .is_some_and(|queue| queue.queued_count > 0);
    // 仅检查归属当前调用者的直接子报告：祖辈绝不把孙 agent 尚未被父级领取的报告当成自己的待交付项。
    let has_pending_report = !user_stopped
        && record.parent_session_id == caller_session
        && pending_agent_ids.contains(&record.agent_id);
    handle_running || record_running || has_queued || has_pending_report
}

/// 等待到期后的结算：读 DB 状态与未投递报告，领取正文（恰好一次）。
#[cfg(test)]
pub(crate) fn settle_wait(
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    targets: &[String],
    timed_out: bool,
    all: bool,
    mode: WaitMode,
) -> Result<SubagentOutcome, HostError> {
    settle_wait_with_state(
        None,
        streams,
        persistence,
        key,
        targets,
        timed_out,
        all,
        mode,
    )
}

/// 等待到期后的结算：读 DB 状态与未投递报告，领取正文（恰好一次）并同步清除 UI 的未交付报告标记。
#[allow(clippy::too_many_arguments)]
fn settle_wait_with_state(
    mut state: Option<&mut AppState>,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    targets: &[String],
    timed_out: bool,
    all: bool,
    mode: WaitMode,
) -> Result<SubagentOutcome, HostError> {
    let Some(database) = persistence.database() else {
        return Err(HostError::Failed {
            code: "subagent persistence unavailable".into(),
        });
    };
    let Some(workspace) = streams.db_workspaces.get(key) else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let tree = super::runner::load_subagent_tree(database, workspace, &key.session);
    let queue_states = super::runner::tree_queue_states(database, workspace, &tree);
    let records = tree.records;
    let mut agents = Vec::new();
    for target in targets {
        let Some(record) = records.iter().find(|record| &record.agent_id == target) else {
            continue;
        };
        let is_running = streams
            .subagents
            .values()
            .any(|h| h.agent_id == *target && h.status == STATUS_RUNNING);
        let mut report_bodies = Vec::new();
        // 只领取调用者自己的直接子报告：祖辈 `wait_agent` 不能把孙 agent 的报告
        // 从它的 depth-1 父 Executor 手里截走（否则父级再也收不到逐轮报告）。
        // 用户主动停止的目标不领报告：停止是终态，设计承诺 `report=null`，
        // 旧轮次遗留的未投递报告留给以后非停止的等待。
        if !is_running
            && !streams.user_stopped.contains(target)
            && record.parent_session_id == key.session
        {
            let pending = database
                .pending_reports(workspace, &record.parent_session_id)
                .unwrap_or_default();
            let mut claimed_report_ids = Vec::new();
            for item in pending.iter().filter(|r| &r.agent_id == target) {
                if let Some(view) =
                    crate::app::state::SubagentReportView::from_json(&item.report_json)
                {
                    report_bodies.push(view.body_with_changed_paths());
                    claimed_report_ids.push(item.report_id.clone());
                }
            }
            if !claimed_report_ids.is_empty() {
                let _ = database.mark_reports_delivered_in_batch(
                    workspace,
                    &record.parent_session_id,
                    &claimed_report_ids,
                );
                if let Some(app_state) = state.as_deref_mut()
                    && let Some(target_pane) = app_state.pane_mut_anywhere(key.pane)
                    && let Some(run) = target_pane.lx.agents.by_agent_mut(target)
                {
                    run.has_undelivered_report = false;
                }
            }
        }
        let report = if report_bodies.is_empty() {
            None
        } else {
            Some(report_bodies.join("\n\n"))
        };
        let status = super::projected_agent_status(streams, record, queue_states.get(target));
        agents.push(AgentStatusView {
            agent_id: record.agent_id.clone(),
            nickname: record.nickname.clone(),
            agent_path: Some(record.agent_path.clone()),
            title: record.title.clone(),
            role: record.role,
            status,
            stopped_by_user: streams.user_stopped.contains(target),
            report,
            progress: None,
        });
    }
    let running_progress = collect_running_progress(streams, targets, crate::db::now_ms());
    if !running_progress.is_empty()
        && (timed_out || agents.iter().any(|a| a.status == STATUS_FAILED))
    {
        for progress in &running_progress {
            tracing::info!(
                target: "lx::agent::subagent",
                agent_id = %progress.agent_id,
                tool_steps = progress.tool_steps,
                last_tool = progress.last_tool.as_deref().unwrap_or("-"),
                elapsed_ms = progress.elapsed_ms,
                timed_out,
                "wait_agent settled with running subagent progress"
            );
            if let Some(view) = agents.iter_mut().find(|a| a.agent_id == progress.agent_id) {
                view.progress = Some(crate::chat::agent::RunningAgentProgress {
                    tool_steps: progress.tool_steps,
                    last_tool: progress.last_tool.clone(),
                    elapsed_ms: progress.elapsed_ms,
                });
            }
        }
    }
    Ok(SubagentOutcome::Waited {
        timed_out,
        agents,
        all,
        mode,
    })
}

/// 运行中子代理的实时进度摘要（已执行工具步数、最近工具名与已运行耗时）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RunningTargetProgress {
    pub agent_id: String,
    pub tool_steps: usize,
    pub last_tool: Option<String>,
    pub elapsed_ms: i64,
}

pub(super) fn collect_running_progress(
    streams: &ChatStreams,
    targets: &[String],
    now_ms: i64,
) -> Vec<RunningTargetProgress> {
    let mut progress = Vec::new();
    for target in targets {
        if streams.user_stopped.contains(target) {
            continue;
        }
        let Some(handle) = streams
            .subagents
            .values()
            .find(|h| h.agent_id == *target && h.status == STATUS_RUNNING)
        else {
            continue;
        };
        let mut tool_steps = 0usize;
        let mut last_tool = None;
        let start = handle
            .turn_user_message_ids
            .first()
            .map(String::as_str)
            .unwrap_or(handle.child_user_message_id.as_str());
        let slice = handle
            .chat
            .messages
            .iter()
            .position(|msg| msg.id == start)
            .map(|idx| &handle.chat.messages[idx..])
            .unwrap_or(&[]);
        for msg in slice {
            if msg.role != "assistant" {
                continue;
            }
            for step in &msg.steps {
                if let crate::app::state::AssistantStepView::Tool { call, .. } = step {
                    tool_steps += 1;
                    last_tool = Some(call.name.clone());
                }
            }
        }
        progress.push(RunningTargetProgress {
            agent_id: handle.agent_id.clone(),
            tool_steps,
            last_tool,
            elapsed_ms: now_ms.saturating_sub(handle.started_at_ms).max(0),
        });
    }
    progress
}

/// 检查等待目标中是否已有任意一个进入 `failed` 终态（供 `wait_for=all` 早唤醒）。
fn any_target_failed(
    streams: &ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    targets: &[String],
) -> bool {
    let Some((database, workspace)) = persistence.database().zip(streams.db_workspaces.get(key))
    else {
        return false;
    };
    let tree = super::runner::load_subagent_tree(database, workspace, &key.session);
    let queue_states = super::runner::tree_queue_states(database, workspace, &tree);
    targets.iter().any(|target| {
        if streams.user_stopped.contains(target)
            || streams
                .subagents
                .values()
                .any(|h| h.agent_id == *target && h.status == STATUS_RUNNING)
        {
            return false;
        }
        tree.records
            .iter()
            .find(|record| &record.agent_id == target)
            .is_some_and(|record| {
                super::projected_agent_status(streams, record, queue_states.get(target))
                    == STATUS_FAILED
            })
    })
}

/// 等待到期事件：在事件循环内读库结算并回执。
///
/// 当 `auto_continue` 为 false（默认策略）时，`timeout_ms` 作为真实截止时间返回
/// `timed_out: true`；`WaitMode::All` 下任一目标 `failed` 时立即提前结算唤醒父轮。
// 与 wait 共用同一组等待参数；拆结构只会让事件字段与函数参数来回搬运。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_subagent_wait_ready(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    targets: Vec<String>,
    timed_out: bool,
    all: bool,
    mode: WaitMode,
    timeout_ms: u64,
    auto_continue: bool,
    reply: oneshot::Sender<Result<SubagentOutcome, HostError>>,
) -> bool {
    let parent = key.session.clone();
    let root_session = persistence
        .database()
        .zip(streams.db_workspaces.get(&key))
        .and_then(|(database, workspace)| {
            database
                .resolve_session_tree_root(workspace, &parent)
                .ok()
                .map(|(root, _, _)| root)
        })
        .unwrap_or(parent);
    // 已停止的目标不再算“仍在跑”：停止是终态，续等/结算都必须跳过它。
    let still_running = streams.subagents.values().any(|handle| {
        handle.status == STATUS_RUNNING
            && targets.contains(&handle.agent_id)
            && !streams.user_stopped.contains(&handle.agent_id)
    });
    let any_target_finished = !targets.is_empty()
        && targets.iter().any(|target| {
            streams.user_stopped.contains(target)
                || !streams.subagents.values().any(|handle| {
                    handle.root_session == root_session
                        && handle.agent_id == *target
                        && handle.status == STATUS_RUNNING
                })
        });
    let any_failed =
        mode == WaitMode::All && any_target_failed(streams, persistence, &key, &targets);
    let continue_waiting = (auto_continue && still_running)
        || (!timed_out
            && timeout_ms > 0
            && still_running
            && ((mode == WaitMode::Any && !any_target_finished)
                || (mode == WaitMode::All && !any_failed)));
    if !reply.is_closed() && continue_waiting {
        let next_timeout = if auto_continue {
            timeout_ms.max(500)
        } else {
            timeout_ms
        };
        wait(
            state,
            streams,
            persistence,
            key,
            targets,
            all,
            mode,
            next_timeout,
            auto_continue,
            reply,
        );
        return false;
    }
    if reply.is_closed() {
        return false;
    }
    // 所有目标恰好在超时后结束，或因失败提前唤醒：不把 timed_out 交给模型。
    let timed_out = timed_out && still_running && !any_failed;
    let outcome = settle_wait_with_state(
        Some(state),
        streams,
        persistence,
        &key,
        &targets,
        timed_out,
        all,
        mode,
    );
    let _ = reply.send(outcome);
    false
}

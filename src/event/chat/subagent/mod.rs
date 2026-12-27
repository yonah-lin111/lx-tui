//! 子 agent 生命周期控制入口：spawn / send_input / resume / wait / close / list / cancel_input、
//! 增量分流、面板效应与运行状态投影。
//!
//! 子轮启动、跨轮历史装配、图片归档校验、终态结算与报告投递位于 [`runner`] 子模块；
//! 等待逻辑位于 [`wait`] 子模块；子轮工具握手位于 [`tools`] 子模块。

use std::path::PathBuf;
use std::time::Instant;

use tokio::sync::{oneshot, watch};

use super::*;

mod context;
mod launch;
mod lifecycle;
mod model_resolve;
mod panel;
mod runner;
mod settle;
pub(crate) mod snapshot;
mod steer_input;
#[cfg(test)]
mod tests;
mod tools;
mod tree;
mod wait;

#[cfg(test)]
pub(crate) use context::{
    ChildPromptContext, ChildTurnLimits, assemble_child_context, capture_child_prompt_inputs,
    child_tool_names,
};
use launch::wake_subagent_approvals;
pub(crate) use launch::{
    effective_sandbox_for_session, stop_all_subagents_for_pane, stop_all_subagents_for_session,
    sweep_session_subagent_state,
};
#[cfg(test)]
pub(crate) use lifecycle::cancel_for_session;
pub(crate) use lifecycle::projected_agent_status;
#[cfg(test)]
pub(crate) use lifecycle::stop_subagents_by_user;
#[cfg(test)]
pub(crate) use settle::drain_reports;
#[cfg(test)]
pub(crate) use settle::finish_subagent;
pub(crate) use settle::{finish_subagent_with_billing, handle_subagent_auto_compact};
#[allow(unused_imports)]
pub(crate) use snapshot::{
    MAX_SNAPSHOT_SUBAGENT_BYTES, MAX_SNAPSHOT_SUBAGENTS, known_subagent_lines,
    running_subagent_lines,
};
pub(crate) use tools::{begin_child_tool, finish_child_tool};
pub(crate) use wait::handle_subagent_wait_ready;
#[cfg(test)]
pub(crate) use wait::settle_wait;

use crate::app::state::RequestKey;
use crate::chat::agent::{
    AgentListItemView, AgentRole, INPUT_NOT_FOUND_CODE, NOT_FOUND_CODE, SubagentInputItem,
    SubagentOp, SubagentOutcome, is_strict_descendant_path, path_matches_caller_prefix,
};
use crate::db::chat::{SubagentQueueState, SubagentRecord};
use crate::event::AppEvent;
use crate::tiling::PaneId;

/// 运行中状态值。
pub const STATUS_RUNNING: &str = "running";
/// 已恢复空闲等待输入状态值。
pub const STATUS_IDLE: &str = "idle";
/// 完成状态值。
pub const STATUS_COMPLETED: &str = "completed";
/// 失败状态值。
pub const STATUS_FAILED: &str = "failed";
/// 取消状态值。
pub const STATUS_CANCELLED: &str = "cancelled";
/// 中断状态值（崩溃恢复或插队中断）。
pub const STATUS_INTERRUPTED: &str = "interrupted";

/// 一个在跑的子 agent 句柄（只存在于事件循环）。
pub(crate) struct SubagentHandle {
    /// 父请求键：报告投递路由与 UI 归属。
    pub parent: RequestKey,
    /// 稳定 agent id。
    pub agent_id: String,
    /// 可选唯一昵称。
    pub nickname: Option<String>,
    /// 规范层级路径（如 `/root/turing`、`/root/turing/curie`）。
    pub agent_path: String,
    /// 所属根会话 id（整树并发计数与整树等待共用）。
    pub root_session: String,
    /// 当前层级深度（主 agent 派发为 1）。
    #[allow(dead_code)]
    pub depth: usize,
    /// 子会话 external id。
    pub child_session_id: String,
    /// 当前子轮落库的 assistant 行（子 turn 工具归属校验的锚点）。
    pub child_assistant_id: String,
    /// 当前子轮 user 消息 id（文件 mutation 归属；steer 会切到新片段）。
    pub child_user_message_id: String,
    /// 本轮从 claim 到结算包含的所有 user 消息（含轮内 steer）；报告与文件统计按整轮聚合。
    pub turn_user_message_ids: Vec<String>,
    /// 角色。
    pub role: AgentRole,
    /// 面向用户的短标题。
    pub title: String,
    /// 任务原文。
    pub task: String,
    /// 取消通道；close / interrupt / 会话删除 / 退出时发送。
    pub cancel: watch::Sender<bool>,
    /// 完成通知：`wait_agent` 用。
    pub done: watch::Sender<bool>,
    /// running / completed / failed / cancelled。
    pub status: &'static str,
    /// 启动时刻（UTC 毫秒）。
    pub started_at_ms: i64,
    /// 本轮 Token 预算（spawn 覆写或全局默认）；None 表示不限。
    pub max_tokens: Option<u64>,
    /// `close_agent` / 窗格或应用关闭：结算时不生成半程汇报。
    pub closed_without_report: bool,
    pub stopped_by_user: bool,
    pub notify_parent: bool,
    pub pending_parent_steers: usize,
    /// 当前轮文件 mutation 归属的 user 消息 id；轮内 steer 会切换到新 user 消息。
    pub mutation_user_id: std::sync::Arc<std::sync::RwLock<String>>,
    /// 子会话消息模型（持久化来源；窗格关闭后仍存在）。
    pub chat: crate::app::state::LxChat,
    /// 子会话 DB 工作区键。
    pub workspace: PathBuf,
    /// 子会话冻结的工作目录。
    pub cwd: PathBuf,
}

/// 处理控制工具请求（测试兼容无 `call_id` 入口）。
#[cfg(test)]
pub(crate) fn handle_subagent_op(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    op: SubagentOp,
    reply: oneshot::Sender<Result<SubagentOutcome, HostError>>,
) -> bool {
    handle_subagent_op_with_call(state, streams, persistence, key, None, op, reply)
}

/// 处理控制工具请求（携带工具 `call_id` 构造幂等去重键）；返回是否产生状态变化。
pub(crate) fn handle_subagent_op_with_call(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: Option<&str>,
    op: SubagentOp,
    reply: oneshot::Sender<Result<SubagentOutcome, HostError>>,
) -> bool {
    match op {
        SubagentOp::Spawn {
            role,
            title,
            task_name,
            task,
            items,
            fork_context,
            fork_turns,
            max_tokens,
            model,
            reasoning_effort,
            thoroughness,
        } => {
            let effective_items = if items.is_empty() {
                vec![SubagentInputItem::Text { text: task.clone() }]
            } else {
                items
            };
            let result = runner::spawn(
                state,
                streams,
                persistence,
                &key,
                call_id,
                role,
                &title,
                task_name.as_deref(),
                &task,
                &effective_items,
                fork_context,
                fork_turns,
                max_tokens,
                model.as_deref(),
                reasoning_effort.as_deref(),
                thoroughness,
            );
            match result {
                Ok(outcome) => {
                    let _ = reply.send(Ok(outcome));
                }
                Err(code) => {
                    let _ = reply.send(Err(HostError::Failed { code }));
                }
            }
            true
        }
        SubagentOp::SendInput {
            target,
            items,
            interrupt,
            trigger_turn,
        } => {
            let result = runner::send_input(
                state,
                streams,
                persistence,
                &key,
                call_id,
                &target,
                &items,
                interrupt,
                trigger_turn,
                true,
            );
            let changed = result.is_ok();
            match result {
                Ok(outcome) => {
                    let _ = reply.send(Ok(outcome));
                }
                Err(code) => {
                    let _ = reply.send(Err(HostError::Failed { code }));
                }
            }
            changed
        }
        SubagentOp::SteerInput { target, items } => {
            let result = steer_input::steer_input(
                state,
                streams,
                persistence,
                &key,
                call_id,
                &target,
                &items,
            );
            let changed = result.is_ok();
            match result {
                Ok(outcome) => {
                    let _ = reply.send(Ok(outcome));
                }
                Err(code) => {
                    let _ = reply.send(Err(HostError::Failed { code }));
                }
            }
            changed
        }
        SubagentOp::Interrupt { target } => {
            let result = interrupt(state, streams, persistence, &key, &target);
            let changed = result.is_ok();
            let _ = reply.send(result);
            changed
        }
        SubagentOp::Resume { id } => {
            let result = runner::resume(state, streams, persistence, &key, &id);
            let changed = result.is_ok();
            match result {
                Ok(outcome) => {
                    let _ = reply.send(Ok(outcome));
                }
                Err(code) => {
                    let _ = reply.send(Err(HostError::Failed { code }));
                }
            }
            changed
        }
        SubagentOp::Close { target } => {
            let result = close(state, streams, persistence, &key, &target);
            let changed = result.is_ok();
            let _ = reply.send(result);
            changed
        }
        SubagentOp::List {
            path_prefix,
            include_private,
        } => {
            let result = list_agents(
                streams,
                persistence,
                &key,
                path_prefix.as_deref(),
                include_private,
            );
            let _ = reply.send(result);
            false
        }
        SubagentOp::CancelInput { submission_id } => {
            let result = cancel_input(state, streams, persistence, &key, &submission_id);
            let changed = result.is_ok();
            let _ = reply.send(result);
            changed
        }
        SubagentOp::Wait {
            targets,
            mode,
            timeout_ms,
        } => {
            let all = targets.is_empty();
            let auto_continue = false;
            wait::wait(
                state,
                streams,
                persistence,
                key,
                targets,
                all,
                mode,
                timeout_ms,
                auto_continue,
                reply,
            );
            false
        }
    }
}

/// `interrupt_agent`：中止目标及其正在运行的后代，保留已生成内容与半程汇报，维持 `idle`。
fn interrupt(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
) -> Result<SubagentOutcome, HostError> {
    let Some(database) = persistence.database() else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let Some(workspace) = streams.db_workspaces.get(key).cloned() else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let tree = runner::load_subagent_tree(database, &workspace, &key.session);
    let Some(record) = runner::resolve_tree_target(&tree, target).cloned() else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let canonical_id = record.agent_id.clone();
    let queued_count = database
        .subagent_queue_states(&workspace, &record.parent_session_id)
        .ok()
        .and_then(|map| map.get(&canonical_id).map(|q| q.queued_count))
        .unwrap_or(0);
    let subtree = runner::subtree_paths(&tree.records, &record.agent_path);
    // 活动性检查必须早于任何取消信号：目标自身在跑、处于已恢复 idle、或有仍在跑的
    // 严格后代，三者皆无时返回 NOT_ACTIVE 且不产生副作用（否则会 cancel 掉无关句柄
    // 后再报“未活动”）。
    let target_running = streams
        .subagents
        .values()
        .any(|handle| handle.agent_id == canonical_id && handle.status == STATUS_RUNNING);
    let target_resumed = streams.resumed_subagents.contains(&canonical_id);
    let descendant_running = streams.subagents.values().any(|handle| {
        handle.root_session == tree.root_session
            && handle.status == STATUS_RUNNING
            && is_strict_descendant_path(&record.agent_path, &handle.agent_path)
    });
    if !target_running && !target_resumed && !descendant_running {
        return Err(HostError::Failed {
            code: crate::chat::agent::NOT_ACTIVE_CODE.to_string(),
        });
    }

    let mut previous_status = None;
    let mut cancelled_keys = Vec::new();
    for handle in streams.subagents.values_mut() {
        if handle.root_session != tree.root_session
            || handle.status != STATUS_RUNNING
            || !subtree.contains(&handle.agent_path)
        {
            continue;
        }
        streams.paused_by_interrupt.insert(handle.agent_id.clone());
        streams.resumed_subagents.insert(handle.agent_id.clone());
        streams.interrupted_subagents.remove(&handle.agent_id);
        if handle.agent_id == canonical_id {
            previous_status = Some(STATUS_RUNNING.to_string());
        }
        cancelled_keys.push(RequestKey {
            pane: handle.parent.pane,
            session: handle.child_session_id.clone(),
            generation: handle.parent.generation,
        });
        let _ = handle.cancel.send(true);
    }
    wake_subagent_approvals(state, streams, cancelled_keys);
    if let Some(previous) = previous_status {
        return Ok(SubagentOutcome::Interrupted {
            agent_id: canonical_id,
            nickname: record.nickname,
            previous_status: previous,
            queued_count,
        });
    }

    if streams.resumed_subagents.contains(&canonical_id) {
        streams.paused_by_interrupt.insert(canonical_id.clone());
        return Ok(SubagentOutcome::Interrupted {
            agent_id: canonical_id,
            nickname: record.nickname,
            previous_status: STATUS_IDLE.to_string(),
            queued_count,
        });
    }

    // 只有后代在跑：目标自身保持 idle，但子树取消已完成。
    Ok(SubagentOutcome::Interrupted {
        agent_id: canonical_id,
        nickname: record.nickname,
        previous_status: STATUS_IDLE.to_string(),
        queued_count,
    })
}

/// close：关闭目标及其整棵子树（不产生半程汇报），保留子会话、队列和历史（后续可 `resume_agent`）。
fn close(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
) -> Result<SubagentOutcome, HostError> {
    let Some(database) = persistence.database() else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let Some(workspace) = streams.db_workspaces.get(key).cloned() else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let tree = runner::load_subagent_tree(database, &workspace, &key.session);
    let Some(record) = runner::resolve_tree_target(&tree, target).cloned() else {
        return Err(HostError::Failed {
            code: NOT_FOUND_CODE.to_string(),
        });
    };
    let canonical_id = record.agent_id.clone();
    let subtree = runner::subtree_paths(&tree.records, &record.agent_path);
    let handle_status = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == canonical_id)
        .map(|handle| handle.status);
    let idle = streams.resumed_subagents.contains(&canonical_id);
    // 目标句柄可能已结算，但严格后代仍在跑或处于可恢复闲置态：仍要级联关闭，不能直接早退。
    let active_descendants = streams.subagents.values().any(|handle| {
        handle.root_session == tree.root_session
            && is_strict_descendant_path(&record.agent_path, &handle.agent_path)
    }) || tree.records.iter().any(|candidate| {
        is_strict_descendant_path(&record.agent_path, &candidate.agent_path)
            && (streams.resumed_subagents.contains(&candidate.agent_id)
                || matches!(candidate.status.as_str(), STATUS_RUNNING | STATUS_IDLE))
    });
    if handle_status.is_none() && !idle && !active_descendants {
        // 幂等关闭：子代理及其后代均已自然结束/已关闭时直接返回成功结果，避免无意义红字报错。
        return Ok(SubagentOutcome::Closed {
            agent_id: canonical_id,
            previous_status: record.status.clone(),
        });
    }
    let previous_status = handle_status.unwrap_or(STATUS_IDLE).to_string();

    // 级联：目标自身及其所有存活后代都标记「关闭不产报告」并取消在途轮次。
    let mut cancelled_keys = Vec::new();
    for handle in streams.subagents.values_mut() {
        if handle.root_session != tree.root_session
            || (!subtree.contains(&handle.agent_path)
                && !is_strict_descendant_path(&record.agent_path, &handle.agent_path))
        {
            continue;
        }
        streams.resumed_subagents.remove(&handle.agent_id);
        streams.interrupted_subagents.remove(&handle.agent_id);
        streams.paused_by_interrupt.remove(&handle.agent_id);
        handle.closed_without_report = true;
        cancelled_keys.push(RequestKey {
            pane: handle.parent.pane,
            session: handle.child_session_id.clone(),
            generation: handle.parent.generation,
        });
        let _ = handle.cancel.send(true);
    }
    let targets: Vec<SubagentRecord> = tree
        .records
        .iter()
        .filter(|candidate| subtree.contains(&candidate.agent_path))
        .cloned()
        .collect();
    // 立即终止被关闭子树内所有子代理的在途后台进程，让阻塞中的 `write_stdin` 毫秒级解除阻塞并清理孤儿进程。
    let mut shutdown_sessions: Vec<String> = cancelled_keys
        .iter()
        .map(|child_key| child_key.session.clone())
        .collect();
    for agent in &targets {
        if !shutdown_sessions.contains(&agent.child_session_id) {
            shutdown_sessions.push(agent.child_session_id.clone());
        }
    }
    wake_subagent_approvals(state, streams, cancelled_keys);
    lifecycle::shutdown_child_processes(streams, &shutdown_sessions);
    for agent in &targets {
        let _ = database.close_idle_subagent(&workspace, &agent.parent_session_id, &agent.agent_id);
        streams.resumed_subagents.remove(&agent.agent_id);
        streams.follow_up_subagents.remove(&agent.agent_id);
        streams.interrupted_subagents.remove(&agent.agent_id);
        streams.paused_by_interrupt.remove(&agent.agent_id);
        streams.subagent_budgets.remove(&agent.agent_id);
        streams
            .pinned_subagent_models
            .remove(&agent.child_session_id);
        if let Some(pane) = state.pane_mut_anywhere(key.pane)
            && let Some(run) = pane.lx.agents.by_agent_mut(&agent.agent_id)
        {
            if matches!(run.status.as_str(), STATUS_IDLE | STATUS_RUNNING) {
                run.status = STATUS_CANCELLED.to_string();
            }
            run.has_undelivered_report = false;
        }
    }
    if let Some(pane) = state.pane_mut_anywhere(key.pane) {
        pane.lx.sync_mention_subagent_runs();
    }
    let _ = crate::event::chat::background_reports::drain_if_idle(
        state,
        streams,
        persistence,
        key.pane,
    );
    Ok(SubagentOutcome::Closed {
        agent_id: canonical_id,
        previous_status,
    })
}

/// `list_agents`：列出根会话树下的子 agent 概览，可按 `path_prefix` 过滤。
fn list_agents(
    streams: &ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    path_prefix: Option<&str>,
    include_private: bool,
) -> Result<SubagentOutcome, HostError> {
    let Some(database) = persistence.database() else {
        return Err(HostError::Failed {
            code: "subagent persistence unavailable".into(),
        });
    };
    let Some(workspace) = streams.db_workspaces.get(key) else {
        return Err(HostError::Failed {
            code: "subagent workspace unavailable".into(),
        });
    };
    let tree = runner::load_subagent_tree(database, workspace, &key.session);
    let queue_states = runner::tree_queue_states(database, workspace, &tree);
    let agents = tree
        .records
        .iter()
        .filter(|record| {
            path_prefix.is_none_or(|prefix| {
                path_matches_caller_prefix(&record.agent_path, &tree.caller_path, prefix)
            })
        })
        .map(|record| {
            let q = queue_states.get(&record.agent_id);
            AgentListItemView {
                agent_id: record.agent_id.clone(),
                nickname: record.nickname.clone(),
                agent_path: Some(record.agent_path.clone()),
                role: record.role,
                title: record.title.clone(),
                status: projected_agent_status(streams, record, q),
                stopped_by_user: streams.user_stopped.contains(&record.agent_id),
                queued_count: q.map_or(0, |s| s.queued_count),
                private_tail: include_private
                    .then(|| {
                        match database.private_turn_tail(
                            workspace,
                            &record.parent_session_id,
                            &record.agent_id,
                        ) {
                            Ok(tail) => tail,
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    agent_id = %record.agent_id,
                                    "private subagent transcript unavailable"
                                );
                                None
                            }
                        }
                    })
                    .flatten(),
            }
        })
        .collect();
    Ok(SubagentOutcome::Listed { agents })
}

/// `cancel_agent_input`：仅将 `queued`（含 `blocked`）转为 `cancelled`；`running`/终态返回现状。
fn cancel_input(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    submission_id: &str,
) -> Result<SubagentOutcome, HostError> {
    let Some(database) = persistence.database() else {
        return Err(HostError::Failed {
            code: "subagent persistence unavailable".into(),
        });
    };
    let Some(workspace) = streams.db_workspaces.get(key).cloned() else {
        return Err(HostError::Failed {
            code: "subagent workspace unavailable".into(),
        });
    };
    // 输入行按目标的真实父会话归属：整树寻址时逐个候选父会话尝试。
    let tree = runner::load_subagent_tree(database, &workspace, &key.session);
    let mut parent_sessions = vec![key.session.clone()];
    for record in &tree.records {
        if !parent_sessions.contains(&record.parent_session_id) {
            parent_sessions.push(record.parent_session_id.clone());
        }
    }
    let mut cancelled = None;
    let mut owner_session = key.session.clone();
    for parent_session in parent_sessions {
        match database.cancel_input(&workspace, &parent_session, submission_id) {
            Ok(Some(result)) => {
                owner_session = parent_session;
                cancelled = Some(result);
                break;
            }
            Ok(None) => {}
            Err(error) => {
                return Err(HostError::Failed {
                    code: error.code().to_string(),
                });
            }
        }
    }
    let Some((agent_id, status, mut queued_count)) = cancelled else {
        return Err(HostError::Failed {
            code: INPUT_NOT_FOUND_CODE.to_string(),
        });
    };
    let owner_key = RequestKey {
        pane: key.pane,
        session: owner_session.clone(),
        generation: key.generation,
    };
    if status == STATUS_CANCELLED
        && !streams.paused_by_interrupt.contains(&agent_id)
        && streams.resumed_subagents.contains(&agent_id)
        && let Ok(Some(claimed)) = runner::schedule_next_queued_input(
            state,
            streams,
            persistence,
            &owner_key,
            &workspace,
            &agent_id,
        )
    {
        queued_count = claimed.queued_remaining;
    }
    snapshot::sync_agent_ui_queue(
        state,
        streams,
        persistence,
        key.pane,
        &workspace,
        &owner_session,
    );
    Ok(SubagentOutcome::InputCancelled {
        submission_id: submission_id.to_string(),
        agent_id,
        status,
        queued_count,
    })
}

/// 子 turn 的网络事件分流（`Delta` / `Finished`）。
pub(crate) fn handle_subagent_net_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    event: ChatNetEvent,
) -> bool {
    match event {
        ChatNetEvent::Delta { key, deltas } => {
            let bytes: usize = deltas.iter().map(ChatDelta::payload_bytes).sum();
            let entry = streams
                .checkpoints
                .entry(key.clone())
                .or_insert_with(|| (Instant::now(), 0));
            entry.1 += bytes;
            let due = entry.1 >= CHECKPOINT_BYTES || entry.0.elapsed() >= CHECKPOINT_INTERVAL;
            let mut changed = false;
            if let Some(handle) = streams.subagents.get_mut(&key.session) {
                changed |= update::apply_subagent_deltas(&mut handle.chat, &deltas);
                if due {
                    *entry = (Instant::now(), 0);
                    if let Some(parts) =
                        settle::assistant_parts(&handle.chat, &handle.child_assistant_id)
                    {
                        state.effects.push(Effect::CheckpointChatTurn {
                            workspace: handle.workspace.clone(),
                            assistant_id: handle.child_assistant_id.clone(),
                            parts,
                        });
                    }
                }
            }
            changed |= update::on_subagent_delta(state, &key.session, &deltas);
            changed
        }
        ChatNetEvent::Finished {
            key,
            reason,
            budget_exceeded,
            interrupt_reason,
            usage,
            billing,
            throughput,
        } => {
            if let Some(sender) = streams.event_sender.clone() {
                let _ = sender.send(AppEvent::SubagentFinished {
                    key,
                    reason,
                    budget_exceeded,
                    partial_reason: interrupt_reason,
                    usage,
                    billing,
                    throughput,
                });
            }
            false
        }
        ChatNetEvent::SessionCost {
            session_id,
            cost_usd,
        } => update::add_session_cost_usd_for_session(state, &session_id, cost_usd),
        ChatNetEvent::UsageCommitted { .. } => false,
    }
}

/// 应用子 agent 效应（列表、懒加载、停止、报告投递）。
pub fn apply_subagent_effects(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
) -> bool {
    let effects: Vec<Effect> = state
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::ListSubagents { .. }
                    | Effect::LoadSubagentSession { .. }
                    | Effect::CancelSubagents { .. }
                    | Effect::StopSubagentsByUser { .. }
                    | Effect::DrainSubagentReports { .. }
                    | Effect::SendSubagentUserInput { .. }
                    | Effect::SteerSubagent { .. }
                    | Effect::LaunchReview { .. }
            )
        })
        .cloned()
        .collect();
    if effects.is_empty() {
        return false;
    }
    state.effects.retain(|effect| {
        !matches!(
            effect,
            Effect::ListSubagents { .. }
                | Effect::LoadSubagentSession { .. }
                | Effect::CancelSubagents { .. }
                | Effect::StopSubagentsByUser { .. }
                | Effect::DrainSubagentReports { .. }
                | Effect::SendSubagentUserInput { .. }
                | Effect::SteerSubagent { .. }
                | Effect::LaunchReview { .. }
        )
    });
    let mut changed = false;
    for effect in effects {
        match effect {
            Effect::ListSubagents {
                pane,
                parent_session,
            } => {
                let Some(database) = persistence.database() else {
                    continue;
                };
                let Some(workspace) = workspace_for_pane(state, pane) else {
                    continue;
                };
                let tree = runner::load_subagent_tree(database, &workspace, &parent_session);
                let queue_states = runner::tree_queue_states(database, &workspace, &tree);
                let pending_agent_ids: std::collections::HashSet<String> = database
                    .pending_reports(&workspace, &parent_session)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|report| report.agent_id)
                    .collect();
                let mut records = tree.records;
                for record in &mut records {
                    record.status =
                        projected_agent_status(streams, record, queue_states.get(&record.agent_id));
                }
                changed |= update::set_subagent_list(state, pane, &parent_session, &records);
                // 整树队列（含孙 agent）都要回写到面板 run：只同步直接子 agent 会漏掉
                // 更深层级的 queued_count。
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    for (agent_id, queue) in &queue_states {
                        if let Some(run) = target.lx.agents.by_agent_mut(agent_id)
                            && run.queued_count != queue.queued_count
                        {
                            run.queued_count = queue.queued_count;
                            changed = true;
                        }
                    }
                    // 用户停止状态只在内存 streams 里；列表刷新必须回写，避免被 DB
                    // 的 `cancelled` 覆盖回普通取消。
                    for run in &mut target.lx.agents.runs {
                        let stopped = streams.user_stopped.contains(&run.agent_id);
                        if run.stopped_by_user != stopped {
                            run.stopped_by_user = stopped;
                            changed = true;
                        }
                        if stopped {
                            if run.has_undelivered_report {
                                run.has_undelivered_report = false;
                                changed = true;
                            }
                        } else if run.parent_session_id == parent_session {
                            let pending = pending_agent_ids.contains(&run.agent_id);
                            if run.has_undelivered_report != pending {
                                run.has_undelivered_report = pending;
                                changed = true;
                            }
                        }
                    }
                }
                if snapshot::sync_agent_ui_queue(
                    state,
                    streams,
                    persistence,
                    pane,
                    &workspace,
                    &parent_session,
                ) {
                    changed = true;
                }
                if changed {
                    update::request_subagent_cards_refresh(state, pane);
                }
            }
            Effect::LoadSubagentSession {
                pane,
                agent_id,
                child_session,
            } => {
                let Some(database) = persistence.database() else {
                    continue;
                };
                let Some(workspace) = workspace_for_pane(state, pane) else {
                    continue;
                };
                match database.load_chat_session(&workspace, &child_session) {
                    Ok(Some(messages)) => {
                        let checkpoints: Vec<crate::app::state::CompactNoticeView> = database
                            .compact_checkpoints(&workspace, &child_session)
                            .unwrap_or_default()
                            .iter()
                            .map(crate::app::state::CompactNoticeView::from_record)
                            .collect();
                        let private_ids = database
                            .private_input_user_message_ids(&workspace, &child_session)
                            .unwrap_or_default();
                        changed |= update::on_subagent_loaded(state, pane, &agent_id, &messages);
                        if let Some(target) = state.pane_mut_anywhere(pane)
                            && let Some(run) = target.lx.agents.by_agent_mut(&agent_id)
                        {
                            run.chat
                                .rebuild_private_user_messages(&messages, &private_ids);
                            if !checkpoints.is_empty() {
                                run.compact.replace(checkpoints);
                            }
                            run.rows_dirty = true;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(%error, "loading subagent session failed");
                    }
                }
            }
            Effect::CancelSubagents {
                session_id,
                agent_id,
            } => {
                changed |= lifecycle::apply_cancel_subagents(
                    state,
                    streams,
                    persistence,
                    &session_id,
                    agent_id.as_deref(),
                );
            }
            Effect::StopSubagentsByUser {
                session_id,
                agent_id,
            } => {
                changed |= lifecycle::apply_stop_subagents_by_user(
                    state,
                    streams,
                    persistence,
                    &session_id,
                    agent_id.as_deref(),
                );
            }
            Effect::DrainSubagentReports { pane } => {
                changed |= crate::event::chat::background_reports::drain_if_idle(
                    state,
                    streams,
                    persistence,
                    pane,
                );
            }
            Effect::SendSubagentUserInput {
                pane,
                session_id,
                agent_id,
                text,
                notify_parent,
            } => {
                changed |= panel::send_from_panel(
                    state,
                    streams,
                    persistence,
                    pane,
                    &session_id,
                    &agent_id,
                    &text,
                    notify_parent,
                );
            }
            Effect::SteerSubagent {
                pane,
                agent_id,
                text,
                notify_parent,
            } => {
                changed |= panel::steer_from_panel(
                    state,
                    streams,
                    persistence,
                    pane,
                    &agent_id,
                    &text,
                    notify_parent,
                );
            }
            Effect::LaunchReview { pane, target } => {
                changed |= launch_review_subagent(state, streams, persistence, pane, &target);
            }
            _ => {}
        }
    }
    changed
}

/// 响应 `/review`：启动独立只读 `Explorer` 后台子代理执行代码评审，完成后通过现有子代理回传管线展示报告。
fn launch_review_subagent(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    review_target: &crate::chat::agent::ReviewTarget,
) -> bool {
    let title = crate::chat::agent::review_title(review_target);
    let task = crate::chat::agent::build_review_prompt(review_target);
    let Some(workspace) = workspace_for_pane(state, pane) else {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Danger,
                "Workspace unavailable for code review",
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return true;
    };
    let existing_session = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.session_id.clone());
    let entry_mode = state
        .pane_anywhere(pane)
        .map_or("native", |target| match target.lx.entry {
            crate::app::state::LxEntry::Hybrid => "hybrid",
            _ => "native",
        });
    let frozen_preview = model_resolve::resolve_frozen_for_pane(state, pane);
    let session_id = match existing_session {
        Some(id) => id,
        None => {
            let Some(database) = persistence.database() else {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    crate::app::toast::Toast::new(
                        crate::app::toast::ToastKind::Danger,
                        "Database unavailable for code review",
                        Some(pane),
                        std::time::Instant::now(),
                    ),
                );
                return true;
            };
            let model_snap = frozen_preview
                .as_ref()
                .map(|f| crate::db::chat::ModelSnapshot {
                    provider: f.provider.clone(),
                    model: f.model.clone(),
                    variant: f.variant.clone(),
                });
            match database.create_empty_chat_session(
                &workspace,
                entry_mode,
                &title,
                model_snap.as_ref(),
            ) {
                Ok(id) => {
                    if let Some(target) = state.pane_mut_anywhere(pane) {
                        target.lx.chat.session_id = Some(id.clone());
                    }
                    id
                }
                Err(error) => {
                    tracing::warn!(%error, "failed to create session for /review");
                    crate::app::update::show_lx_toast(
                        state,
                        pane,
                        crate::app::toast::Toast::new(
                            crate::app::toast::ToastKind::Danger,
                            "Failed to create session for code review",
                            Some(pane),
                            std::time::Instant::now(),
                        ),
                    );
                    return true;
                }
            }
        }
    };
    let generation = state
        .pane_anywhere(pane)
        .map_or(0, |target| target.lx.chat.generation_counter);
    let key = RequestKey {
        pane,
        session: session_id.clone(),
        generation,
    };
    streams.db_workspaces.insert(key.clone(), workspace);
    if let Some(frozen) = frozen_preview {
        streams.frozen.entry(session_id).or_insert(frozen);
    }
    let items = vec![SubagentInputItem::Text { text: task.clone() }];
    match runner::spawn(
        state,
        streams,
        persistence,
        &key,
        None,
        crate::chat::agent::AgentRole::Reviewer,
        &title,
        Some("reviewer"),
        &task,
        &items,
        false,
        None,
        None,
        None,
        None,
        None,
    ) {
        Ok(outcome) => {
            let (agent_id, reviewer_name, model_attr) = match &outcome {
                crate::chat::agent::SubagentOutcome::Spawned {
                    agent_id,
                    nickname,
                    model,
                    reasoning_effort,
                    ..
                } => {
                    let model_token = model
                        .as_deref()
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .map(|m| {
                            match reasoning_effort
                                .as_deref()
                                .map(str::trim)
                                .filter(|e| !e.is_empty())
                            {
                                Some(effort) => format!(" model={m}#{effort}"),
                                None => format!(" model={m}"),
                            }
                        });
                    (
                        agent_id.as_str(),
                        nickname.as_deref().unwrap_or("reviewer"),
                        model_token.unwrap_or_default(),
                    )
                }
                _ => ("reviewer", "reviewer", String::new()),
            };
            let safe_reviewer = reviewer_name
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("_");
            let safe_title = title
                .replace('"', "'")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let review_xml = format!(
                "<turn_context>\n<runtime_context>\n<reviews>\n- id={agent_id} reviewer={safe_reviewer} role=reviewer status=running{model_attr} title=\"{safe_title}\"\n</reviews>\n</runtime_context>\n</turn_context>"
            );
            if crate::event::chat::persist_standalone_context_injection(
                state,
                persistence,
                pane,
                &key.session,
                &review_xml,
            )
            .is_none()
            {
                tracing::warn!(
                    session = %key.session,
                    agent_id,
                    "failed to persist standalone <reviews> context injection card"
                );
            }
            crate::app::update::show_lx_toast(
                state,
                pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Default,
                    crate::ui::text::chat::LX_REVIEW_STARTED_TOAST,
                    Some(pane),
                    std::time::Instant::now(),
                ),
            );
        }
        Err(code) => {
            crate::app::update::show_lx_toast(
                state,
                pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Danger,
                    format!("Code review failed to start: {code}"),
                    Some(pane),
                    std::time::Instant::now(),
                ),
            );
        }
    }
    true
}

/// 窗格的会话 DB 工作区键（面板打开时没有在途轮次，不能读 `db_workspaces`）。
pub(super) fn workspace_for_pane(state: &AppState, pane: PaneId) -> Option<PathBuf> {
    state
        .chat_session_key_for_pane(pane)
        .or_else(|| state.workspace_cwd_for_pane(pane))
}

/// 记录子 agent 持久层错误并收敛为稳定错误码（日志保留底层 SQLite 明细，工具结果只回传稳定错误码）。
pub(super) fn db_err(
    op: &str,
    session: &str,
    agent_id: Option<&str>,
    call_id: Option<&str>,
    error: &crate::db::DbError,
) -> String {
    tracing::warn!(
        target: "lx::agent::subagent",
        op,
        session,
        agent_id = agent_id.unwrap_or("-"),
        call_id = call_id.unwrap_or("-"),
        code = error.code(),
        %error,
        "subagent database operation failed"
    );
    error.code().to_string()
}

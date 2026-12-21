//! 子 agent 生命周期：对外状态投影、级联取消与用户主动停止。

use super::*;

/// 投影子 agent 对外可见状态（工具结果与 UI 列表同源）。
pub(crate) fn projected_agent_status(
    streams: &ChatStreams,
    record: &SubagentRecord,
    queue: Option<&SubagentQueueState>,
) -> String {
    // 用户主动停止是独立终态：优先于尚在结算中的 running 句柄与
    // “cancelled + interrupted” 崩溃恢复投影，避免界面显示成 interrupted。
    if streams.user_stopped.contains(&record.agent_id) {
        return "stopped".to_string();
    }
    let running = streams.subagents.values().any(|handle| {
        handle.agent_id == record.agent_id
            && handle.status == STATUS_RUNNING
            && !handle.closed_without_report
    });
    let resumed_or_paused = streams.resumed_subagents.contains(&record.agent_id)
        || streams.paused_by_interrupt.contains(&record.agent_id)
        || (record.status != STATUS_FAILED
            && queue.is_some_and(|q| q.queued_count > 0 && q.head_error_code.is_none()));
    let has_blocked_head = queue.and_then(|q| q.head_error_code.as_ref()).is_some();
    let projected = crate::chat::agent::projected_agent_status(
        running,
        resumed_or_paused,
        has_blocked_head,
        &record.status,
    );
    // 崩溃恢复/插队中断留下的 `cancelled + interrupted` 组合投影为中断态。
    if projected == crate::chat::agent::AgentStatus::Cancelled
        && queue.and_then(|q| q.last_input_status.as_deref()) == Some(STATUS_INTERRUPTED)
    {
        return STATUS_INTERRUPTED.to_string();
    }
    projected.as_str().to_string()
}

/// 执行取消子代理效应：单个目标定位路径后级联取消，全部停止则优先按窗格树取消。
pub(super) fn apply_cancel_subagents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    match agent_id {
        Some(id) => {
            let target_path = state
                .all_pane_ids()
                .into_iter()
                .find(|pane| {
                    state
                        .pane_anywhere(*pane)
                        .and_then(|target| target.lx.chat.session_id.as_deref())
                        == Some(session_id)
                })
                .and_then(|pane| workspace_for_pane(state, pane))
                .zip(persistence.database())
                .and_then(|(workspace, database)| {
                    let tree = runner::load_subagent_tree(database, &workspace, session_id);
                    runner::resolve_tree_target(&tree, id).map(|record| record.agent_path.clone())
                });
            cancel_for_session_with_state(
                state,
                streams,
                persistence,
                session_id,
                Some(id),
                target_path.as_deref(),
            )
        }
        None => {
            let pane = state.all_pane_ids().into_iter().find(|pane| {
                state
                    .pane_anywhere(*pane)
                    .and_then(|target| target.lx.chat.session_id.as_deref())
                    == Some(session_id)
            });
            match pane {
                Some(pane) => stop_all_subagents_for_pane(state, streams, persistence, pane) > 0,
                None => cancel_for_session_with_state(
                    state,
                    streams,
                    persistence,
                    session_id,
                    None,
                    None,
                ),
            }
        }
    }
}

/// 会话被删除或用户手动停止：取消该根会话树下所有在册子 turn（级联后代，不产报告），
/// 遇到已退出的死句柄时同步落库终态 `cancelled`。
pub(super) fn cancel_for_session_with_state(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    session_id: &str,
    agent_id: Option<&str>,
    agent_path: Option<&str>,
) -> bool {
    cancel_for_session_inner(
        Some(state),
        streams,
        Some(persistence),
        session_id,
        agent_id,
        agent_path,
    )
}

/// 测试兼容入口：仅取消内存句柄并唤醒审批，不写库。
#[cfg(test)]
pub(crate) fn cancel_for_session(
    streams: &mut ChatStreams,
    session_id: &str,
    agent_id: Option<&str>,
    agent_path: Option<&str>,
) -> bool {
    cancel_for_session_inner(None, streams, None, session_id, agent_id, agent_path)
}

fn cancel_for_session_inner(
    state: Option<&mut AppState>,
    streams: &mut ChatStreams,
    persistence: Option<&Persistence>,
    session_id: &str,
    agent_id: Option<&str>,
    agent_path: Option<&str>,
) -> bool {
    // 种子：显式 agent 自身，或该会话直接相关的句柄；再沿 `agent_path` 级联后代。
    // `agent_path` 来自 DB 记录：目标句柄已结算时仍能按路径找到在跑的后代。
    let seeds: Vec<(String, String)> = streams
        .subagents
        .values()
        .filter(|handle| match agent_id {
            Some(id) => handle.agent_id == id,
            None => {
                handle.root_session == session_id
                    || handle.parent.session == session_id
                    || handle.child_session_id == session_id
            }
        })
        .map(|handle| (handle.root_session.clone(), handle.agent_path.clone()))
        .collect();
    let target_root = seeds
        .first()
        .map(|(root, _)| root.as_str())
        .unwrap_or(session_id);
    let selected = |root: &str, path: &str| {
        agent_path.is_some_and(|target| {
            root == target_root
                && (path.eq_ignore_ascii_case(target) || is_strict_descendant_path(target, path))
        }) || seeds.iter().any(|(seed_root, seed_path)| {
            root == seed_root
                && (path.eq_ignore_ascii_case(seed_path)
                    || is_strict_descendant_path(seed_path, path))
        })
    };

    let mut cancelled = false;
    let mut cleared_agents = Vec::new();
    let mut dead = Vec::new();
    let mut cancelled_keys = Vec::new();
    for (child, handle) in &mut streams.subagents {
        if !selected(&handle.root_session, &handle.agent_path) {
            continue;
        }
        cleared_agents.push(handle.agent_id.clone());
        // 用户手动停止 / 会话删除 / 退出：不生成半程汇报。
        handle.closed_without_report = true;
        let child_key = RequestKey {
            pane: handle.parent.pane,
            session: child.clone(),
            generation: handle.parent.generation,
        };
        cancelled_keys.push(child_key.clone());
        if handle.cancel.send(true).is_ok() {
            cancelled = true;
        } else {
            dead.push(child_key);
        }
    }
    let child_sessions: Vec<String> = cancelled_keys
        .iter()
        .map(|child_key| child_key.session.clone())
        .collect();
    for child_key in cancelled_keys {
        streams.wake_approval(&child_key);
    }
    shutdown_child_processes(streams, &child_sessions);
    for id in cleared_agents {
        streams.resumed_subagents.remove(&id);
        streams.follow_up_subagents.remove(&id);
        streams.interrupted_subagents.remove(&id);
        streams.paused_by_interrupt.remove(&id);
        // 关闭/删除后不再需要“用户停止”闸门：目标已不可唤醒，避免集合随会话增长。
        streams.user_stopped.remove(&id);
    }
    if let Some(target) = agent_id {
        streams.resumed_subagents.remove(target);
        streams.follow_up_subagents.remove(target);
        streams.interrupted_subagents.remove(target);
        streams.paused_by_interrupt.remove(target);
        streams.user_stopped.remove(target);
    }
    if let (Some(state), Some(persistence)) = (state, persistence) {
        for dead_key in dead {
            // 子 loop 已退出而通道残留未结算句柄：同步落库终态 `cancelled`，避免 DB 卡死在 running。
            if super::finish_subagent_with_billing(
                state,
                streams,
                persistence,
                dead_key.clone(),
                crate::chat::events::StopReason::Cancelled,
                false,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
            ) {
                cancelled = true;
            } else {
                streams.subagents.remove(&dead_key.session);
                streams.frozen.remove(&dead_key.session);
            }
        }
    } else {
        for dead_key in dead {
            streams.subagents.remove(&dead_key.session);
            streams.frozen.remove(&dead_key.session);
        }
    }
    cancelled
}

/// 立即在后台关闭被终止子代理的全部在途子进程（避免 `write_stdin`/`exec_command` 延迟收敛与孤儿进程残留）。
pub(super) fn shutdown_child_processes<I, S>(streams: &ChatStreams, child_sessions: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let managers: Vec<_> = child_sessions
        .into_iter()
        .filter_map(|session| streams.runtimes.get(session.as_ref()))
        .map(|runtime| runtime.manager().clone())
        .collect();
    if managers.is_empty() {
        return;
    }
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        for manager in managers {
            rt.spawn(async move {
                manager.shutdown().await;
            });
        }
    }
}

/// 唤醒成功后同步 UI 投影：列表/卡片立即不再显示 `stopped`。
pub(super) fn clear_user_stopped_ui(state: &mut AppState, pane: PaneId, agent_id: &str) {
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(run) = target.lx.agents.by_agent_mut(agent_id)
        && run.stopped_by_user
    {
        run.stopped_by_user = false;
        run.rows_dirty = true;
    }
}

/// 唤醒失败：恢复用户停止终态（标记 + 句柄）。
pub(super) fn restore_user_stopped(streams: &mut ChatStreams, agent_id: &str) {
    streams.user_stopped.insert(agent_id.to_string());
    if let Some(handle) = streams
        .subagents
        .values_mut()
        .find(|handle| handle.agent_id == agent_id)
    {
        handle.stopped_by_user = true;
    }
}

/// 用户主动停止：标记目标子树 `stopped_by_user`、取消在途轮次与排队输入。
///
/// 与 [`cancel_for_session`] 的区别：
/// - 只停目标（`Some`）或整棵当前会话树（`None`），不涉及会话删除；
/// - 不设置 `closed_without_report`，结算时按 `stopped_by_user` 抑制报告；
/// - 队列输入全部取消，恢复后只执行新输入；
/// - 标记保留在 `ChatStreams.user_stopped`，直到用户显式恢复。
///
/// 返回被标记的 agent 数（用于 Toast）。
pub(crate) fn stop_subagents_by_user(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    agent_id: Option<&str>,
) -> usize {
    let Some(workspace) = workspace_for_pane(state, pane) else {
        return 0;
    };
    let Some(database) = persistence.database() else {
        return 0;
    };
    let tree = runner::load_subagent_tree(database, &workspace, session_id);
    let selected_paths: Vec<String> = match agent_id {
        Some(target) => match runner::resolve_tree_target(&tree, target) {
            Some(record) => runner::subtree_paths(&tree.records, &record.agent_path),
            None => return 0,
        },
        None => tree
            .records
            .iter()
            .map(|record| record.agent_path.clone())
            .collect(),
    };
    let selected = |path: &str| {
        selected_paths
            .iter()
            .any(|target| path.eq_ignore_ascii_case(target))
    };
    // 只标记真正可停止的记录：已完成/失败/已取消的 agent 不因“Stop all”被改写为 stopped。
    let queue_states = runner::tree_queue_states(database, &workspace, &tree);
    let running_ids: std::collections::HashSet<&str> = streams
        .subagents
        .values()
        .filter(|handle| handle.status == STATUS_RUNNING)
        .map(|handle| handle.agent_id.as_str())
        .collect();
    let selected_records: Vec<&SubagentRecord> = tree
        .records
        .iter()
        .filter(|record| {
            selected(&record.agent_path)
                && (record.status == STATUS_RUNNING
                    || running_ids.contains(record.agent_id.as_str())
                    || queue_states
                        .get(&record.agent_id)
                        .is_some_and(|queue| queue.queued_count > 0))
        })
        .collect();
    if selected_records.is_empty() {
        return 0;
    }

    // 1. 先写内存标记：即使 handle 在本帧结算，后续状态投影也不会丢失用户意图。
    let mut stopped = 0usize;
    for record in &selected_records {
        streams.user_stopped.insert(record.agent_id.clone());
        // 通知在途 `wait_agent` 把该目标从等待集合剔除：主轮保持运行，
        // 但不会再因为“被停止的目标结束了”而结算或继续派活。
        streams.notify_user_stop(&record.agent_id);
        let nickname = record.nickname.as_deref().unwrap_or(&record.agent_id);
        let _ = super::super::record_or_queue_user_state_update(
            state,
            streams,
            persistence,
            pane,
            session_id,
            super::super::MidTurnStateUpdate::SubagentStopped(format!(
                "- path={} id={} nickname={} role={} status=stopped stopped_by_user=true note=\"stopped by user; do not resume or send input unless the user asks\"",
                record.agent_path,
                record.agent_id,
                nickname,
                record.role.as_str(),
            )),
        );
        stopped += 1;
        // 2. 取消该 agent 自己的排队输入（孙 agent 各自有独立父会话）。
        if let Err(error) = database.cancel_queued_inputs_for_agent(
            &workspace,
            &record.parent_session_id,
            &record.agent_id,
        ) {
            tracing::warn!(
                %error,
                agent_id = %record.agent_id,
                "cancelling queued subagent inputs failed"
            );
        }
    }

    // 3. 取消在途 handle，并清掉“自动恢复”标记。
    let selected_agent_ids: std::collections::HashSet<&str> = selected_records
        .iter()
        .map(|record| record.agent_id.as_str())
        .collect();
    let mut dead = Vec::new();
    for (child, handle) in &mut streams.subagents {
        if !selected_agent_ids.contains(handle.agent_id.as_str()) && !selected(&handle.agent_path) {
            continue;
        }
        handle.stopped_by_user = true;
        if handle.cancel.send(true).is_err() {
            // 子 loop 已退出但 Finished 事件可能仍在队列里：不能直接删句柄，
            // 否则迟到的结算找不到 handle，DB 会永久停在 running。
            dead.push(crate::app::state::RequestKey {
                pane: handle.parent.pane,
                session: child.clone(),
                generation: handle.parent.generation,
            });
        }
    }
    for id in selected_agent_ids {
        streams.resumed_subagents.remove(id);
        streams.follow_up_subagents.remove(id);
        streams.interrupted_subagents.remove(id);
        streams.paused_by_interrupt.remove(id);
    }
    for key in dead {
        // 直接按取消结算（已有 stopped_by_user，不产报告），并唤醒等待者。
        super::finish_subagent_with_billing(
            state,
            streams,
            persistence,
            key,
            crate::chat::events::StopReason::Cancelled,
            false,
            None,
            crate::db::chat::Usage::default(),
            crate::db::chat::Usage::default(),
            Default::default(),
        );
    }

    // 4. 立刻把 UI 标成 stopped、队列清零；结算回执随后只更新正文与终态。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        for record in &selected_records {
            if let Some(run) = target.lx.agents.by_agent_mut(&record.agent_id) {
                run.stopped_by_user = true;
                run.queued_count = 0;
                run.has_undelivered_report = false;
                run.completed_at_ms.get_or_insert_with(crate::db::now_ms);
                run.rows_dirty = true;
            }
        }
        target.lx.sync_mention_subagent_runs();
    }
    update::request_subagent_cards_refresh(state, pane);
    let _ =
        crate::event::chat::background_reports::drain_if_idle(state, streams, persistence, pane);
    stopped
}

/// 执行用户主动停止效应：定位会话所属窗格、标记并取消目标，给出结果反馈。
pub(super) fn apply_stop_subagents_by_user(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    let Some(pane) = state.all_pane_ids().into_iter().find(|pane| {
        state
            .pane_anywhere(*pane)
            .and_then(|target| target.lx.chat.session_id.as_deref())
            == Some(session_id)
    }) else {
        return false;
    };
    let stopped = stop_subagents_by_user(state, streams, persistence, pane, session_id, agent_id);
    let (kind, message) = if stopped == 0 {
        (
            crate::app::toast::ToastKind::Warning,
            crate::ui::text::LX_NOTHING_TO_STOP.to_string(),
        )
    } else {
        (
            crate::app::toast::ToastKind::Default,
            crate::ui::text::stopped_subagents(stopped),
        )
    };
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(kind, message, Some(pane), Instant::now()),
    );
    true
}

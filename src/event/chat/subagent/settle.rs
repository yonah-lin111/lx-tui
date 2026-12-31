//! 子 agent 终态结算、自动压缩检查点落库与父会话报告批次投递。

use tokio::sync::oneshot;

use super::runner::schedule_next_queued_input_with_done;
use super::snapshot::sync_agent_ui_queue;
use super::*;
#[cfg(test)]
use crate::app::state::RequestState;
use crate::app::state::{RequestKey, SubagentReportView};
#[cfg(test)]
use crate::chat::agent::{format_report_envelope, reports_to_json};
use crate::chat::agent_loop::HostError;
use crate::chat::compact::AutoCompactNotice;
use crate::chat::events::StopReason;
#[cfg(test)]
use crate::db::chat::ModelSnapshot;
use crate::db::chat::{CompactCommit, ReportPayload};
use crate::db::new_external_id;
use crate::tiling::PaneId;

/// 子 turn 终态：落库、逐轮报告、按状态机决定继续消费队列或释放恢复标记。
#[cfg(test)]
pub(crate) fn finish_subagent(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    reason: StopReason,
    usage: Usage,
) -> bool {
    finish_subagent_with_billing(
        state,
        streams,
        persistence,
        key,
        reason,
        false,
        None,
        usage,
        usage,
        Default::default(),
    )
}

/// 子 turn 终态（区分消息 usage 与会话 billing）。
// 终态结算横跨状态、流、持久层与三类统计，保持显式参数便于核对顺序。
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_subagent_with_billing(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    reason: StopReason,
    budget_exceeded: bool,
    partial_reason: Option<String>,
    usage: Usage,
    billing: Usage,
    throughput: crate::chat::agent_loop::TurnThroughput,
) -> bool {
    let Some(mut handle) = streams.subagents.remove(&key.session) else {
        return false;
    };
    super::super::approval::cancel(state, streams, &key);
    let was_follow_up = streams.follow_up_subagents.contains(&handle.agent_id);
    let was_interrupted_by_input = streams.interrupted_subagents.remove(&handle.agent_id);
    let was_paused_by_interrupt = streams.paused_by_interrupt.remove(&handle.agent_id);
    // `close_agent` / 用户主动停止 / 会话或应用关闭：即使本轮被取消也不生成报告。
    let was_closed = handle.closed_without_report;
    let was_stopped_by_user = handle.stopped_by_user;
    handle.status = if was_closed {
        STATUS_CANCELLED
    } else {
        match reason {
            StopReason::Complete => STATUS_COMPLETED,
            StopReason::Cancelled => STATUS_CANCELLED,
            StopReason::Failed { .. } => STATUS_FAILED,
        }
    };
    let reason_for_chat = if was_closed {
        StopReason::Cancelled
    } else {
        reason.clone()
    };
    handle.chat.close_stream(&reason_for_chat);
    let parts = assistant_parts(&handle.chat, &handle.child_assistant_id).unwrap_or_default();
    let outcome = if was_closed {
        crate::db::chat::TurnOutcome::Interrupted
    } else {
        match &reason {
            StopReason::Complete => crate::db::chat::TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            StopReason::Cancelled => crate::db::chat::TurnOutcome::Interrupted,
            StopReason::Failed { code } => crate::db::chat::TurnOutcome::Failed {
                error_code: code.clone(),
            },
        }
    };
    let duration_ms = Some((crate::db::now_ms() - handle.started_at_ms).max(0));
    let budget_hit = budget_exceeded || max_tokens_hit(&reason, handle.max_tokens, usage);
    let mut report_view = None;
    if let Some(database) = persistence.database() {
        let report = (!was_closed && !was_stopped_by_user && handle.notify_parent).then(|| {
            let turn_user_message_ids = if handle.turn_user_message_ids.is_empty() {
                vec![handle.child_user_message_id.clone()]
            } else {
                handle.turn_user_message_ids.clone()
            };
            let (files_changed, changed_paths) = database
                .list_changed_paths_for_turn(
                    &handle.workspace,
                    &key.session,
                    &turn_user_message_ids,
                )
                .unwrap_or_default();
            let mut body = report_body(&handle);
            // 非正常终态或 Explorer 触顶无工具总结（`partial_reason == Some("step_limit")`）
            // 一律补半程汇报头（已带前缀的除外），避免父 agent 把未查全的探索误认成完整结论。
            let is_step_limit_partial = partial_reason.as_deref() == Some("step_limit");
            if (handle.status != STATUS_COMPLETED || is_step_limit_partial)
                && !body.starts_with("[Partial report")
            {
                body = crate::chat::agent::synthesize_partial_report_body(
                    &body,
                    completed_tools(&handle),
                    &changed_paths,
                    partial_reason_label(
                        &reason,
                        handle.max_tokens,
                        usage,
                        budget_exceeded,
                        partial_reason.as_deref(),
                    ),
                );
            }
            ReportPayload {
                title: handle.title.clone(),
                body,
                files_changed,
                changed_paths,
                duration_ms,
            }
        });
        if let Err(error) = database.finish_subagent_turn(
            &handle.workspace,
            &handle.agent_id,
            &handle.child_assistant_id,
            &parts,
            &outcome,
            usage,
            billing,
            crate::db::chat::TurnStats {
                output_tokens: (throughput.output_tokens > 0).then_some(throughput.output_tokens),
                decode_ms: (throughput.decode_ms > 0).then_some(throughput.decode_ms),
                duration_ms,
            },
            report.as_ref(),
        ) {
            tracing::warn!(%error, agent_id = %handle.agent_id, "subagent finish failed");
        }
        report_view = report.map(|payload| SubagentReportView {
            agent_id: handle.agent_id.clone(),
            nickname: handle.nickname.clone(),
            title: handle.title.clone(),
            role: handle.role,
            status: handle.status.to_string(),
            files_changed: payload.files_changed,
            changed_paths: payload.changed_paths,
            duration_ms: payload.duration_ms,
            body: payload.body,
            output_truncated: false,
            delivered_at_ms: crate::db::now_ms(),
        });
    }

    if matches!(reason, StopReason::Failed { .. }) {
        tracing::warn!(
            target: "lx::agent",
            pane = key.pane.raw(),
            session = %key.session,
            parent_session = %handle.parent.session,
            agent_id = %handle.agent_id,
            role = handle.role.as_str(),
            reason = reason.as_str(),
            usage_input = usage.input,
            usage_output = usage.output,
            "subagent turn failed"
        );
    } else {
        tracing::info!(
            target: "lx::agent",
            pane = key.pane.raw(),
            session = %key.session,
            parent_session = %handle.parent.session,
            agent_id = %handle.agent_id,
            role = handle.role.as_str(),
            reason = reason.as_str(),
            usage_input = usage.input,
            usage_output = usage.output,
            "subagent turn finished"
        );
    }
    if report_view
        .as_ref()
        .is_some_and(|report| report.files_changed > 0)
    {
        update::mark_mention_caches_dirty(state);
    }
    let _ = update::on_subagent_finished(
        state,
        &key.session,
        handle.status,
        report_view,
        usage,
        throughput,
        duration_ms,
    );
    // 竞态：steer 尚未被 loop 取走、轮次就结束时，避免用户文本丢失。
    let undelivered: Vec<String> = state
        .pane_mut_anywhere(handle.parent.pane)
        .and_then(|target| target.lx.agents.by_agent_mut(&handle.agent_id))
        .map(|run| {
            run.chat
                .pending_steers
                .drain(..)
                .map(|steer| steer.text)
                .collect()
        })
        .unwrap_or_default();
    // 只有正常完成且父会话不在 Plan 模式才自动起新一轮；
    // 停止/中断/预算/失败或父会话已切入 Plan 时走草稿还原，禁止借未送达 steer 续开新轮（design §5.2 / A3）。
    let parent_in_plan = state
        .pane_anywhere(handle.parent.pane)
        .filter(|t| t.lx.chat.session_id.as_deref() == Some(handle.parent.session.as_str()))
        .is_some_and(|t| t.lx.work_mode == crate::chat::work_mode::WorkMode::Plan)
        || match persistence.database() {
            Some(db) => match db.session_work_mode(&handle.parent.session) {
                Ok(wm) => wm.mode == crate::chat::work_mode::WorkMode::Plan,
                // 读库失败按 fail-closed 不续开新轮，走草稿还原。
                Err(_) => true,
            },
            None => false,
        };
    let safe_to_restart = matches!(&reason, StopReason::Complete)
        && !was_closed
        && !was_stopped_by_user
        && !was_paused_by_interrupt
        && !budget_hit
        && !parent_in_plan;
    if safe_to_restart {
        let mut parent_steers_left = handle.pending_parent_steers;
        for text in undelivered {
            let notify_parent = if parent_steers_left > 0 {
                parent_steers_left -= 1;
                true
            } else {
                false
            };
            state
                .effects
                .push(crate::app::effects::Effect::SendSubagentUserInput {
                    pane: handle.parent.pane,
                    session_id: handle.parent.session.clone(),
                    agent_id: handle.agent_id.clone(),
                    text,
                    notify_parent,
                });
        }
    } else if !undelivered.is_empty() {
        restore_steer_draft(
            state,
            handle.parent.pane,
            &handle.parent.session,
            &handle.agent_id,
            &undelivered,
        );
    }
    let cancel_key = RequestKey {
        pane: handle.parent.pane,
        session: handle.child_session_id.clone(),
        generation: handle.parent.generation,
    };
    // 清理本轮流状态；关闭不产报告时不再保留子会话模型快照，否则保留供后续轮次复用。
    let saved_frozen = (!was_closed)
        .then(|| streams.frozen.get(&handle.child_session_id).cloned())
        .flatten();
    streams.finish(&cancel_key);
    if let Some(frozen) = saved_frozen {
        streams
            .frozen
            .insert(handle.child_session_id.clone(), frozen);
    }

    // 状态机流转（design.md §5.2 item 4）：
    // - Complete：若有 queued 输入则保持恢复标记并继续消费；若队列空则释放恢复标记进入终态。
    // - Failed：清除恢复标记并暂停整个 agent 的后续队列，保留未处理输入等显式 resume。
    // - Cancelled：若是 send_input(interrupt=true) 触发的取消，封口后立即启动队首新输入；
    //   否则（close_agent / 用户停止）清除恢复标记。
    let mut continued = false;
    match &reason {
        StopReason::Complete => {
            if was_closed {
                streams.resumed_subagents.remove(&handle.agent_id);
            } else if was_paused_by_interrupt {
                // interrupt 与自然完成竞争：保持 idle 并继续暂停队列，等显式 resume/send_input。
                streams.paused_by_interrupt.insert(handle.agent_id.clone());
                streams.resumed_subagents.insert(handle.agent_id.clone());
                if let Some(pane) = state.pane_mut_anywhere(handle.parent.pane)
                    && let Some(run) = pane.lx.agents.by_agent_mut(&handle.agent_id)
                {
                    run.status = STATUS_IDLE.to_string();
                }
            } else if streams.resumed_subagents.contains(&handle.agent_id) {
                let has_triggerable = persistence
                    .database()
                    .and_then(|db| {
                        db.has_triggerable_queued_input(
                            &handle.workspace,
                            &handle.parent.session,
                            &handle.agent_id,
                        )
                        .ok()
                    })
                    .unwrap_or(false);
                if has_triggerable {
                    match schedule_next_queued_input_with_done(
                        state,
                        streams,
                        persistence,
                        &handle.parent,
                        &handle.workspace,
                        &handle.agent_id,
                        Some(handle.done.clone()),
                    ) {
                        Ok(Some(_)) => {
                            continued = true;
                        }
                        Ok(None) => {
                            streams.resumed_subagents.remove(&handle.agent_id);
                        }
                        Err(_) => {
                            // 队首输入 blocked（如 image_missing）：保留队列，停止继续消费。
                        }
                    }
                } else {
                    let has_queued = persistence
                        .database()
                        .and_then(|db| {
                            db.next_queued_input(
                                &handle.workspace,
                                &handle.parent.session,
                                &handle.agent_id,
                            )
                            .ok()
                            .flatten()
                        })
                        .is_some();
                    if has_queued {
                        // 仅含 `trigger_turn = false`（`msg:`）入队消息：保持 idle 等待显式唤醒。
                        streams.resumed_subagents.insert(handle.agent_id.clone());
                        if let Some(pane) = state.pane_mut_anywhere(handle.parent.pane)
                            && let Some(run) = pane.lx.agents.by_agent_mut(&handle.agent_id)
                        {
                            run.status = STATUS_IDLE.to_string();
                        }
                    } else {
                        streams.resumed_subagents.remove(&handle.agent_id);
                    }
                }
            }
        }
        StopReason::Failed { .. } => {
            streams.resumed_subagents.remove(&handle.agent_id);
        }
        StopReason::Cancelled => {
            if was_closed || was_stopped_by_user {
                // 关闭不产报告或用户主动停止：不自动恢复、不消费队列、不触发预算熔断复活。
                streams.resumed_subagents.remove(&handle.agent_id);
            } else if was_interrupted_by_input {
                streams.resumed_subagents.insert(handle.agent_id.clone());
                if let Ok(Some(_)) = schedule_next_queued_input_with_done(
                    state,
                    streams,
                    persistence,
                    &handle.parent,
                    &handle.workspace,
                    &handle.agent_id,
                    Some(handle.done.clone()),
                ) {
                    continued = true;
                }
            } else if was_paused_by_interrupt || budget_hit {
                // `interrupt_agent` / 预算熔断：保持 `idle` 活动态，暂停自动消费后续排队队列。
                streams.paused_by_interrupt.insert(handle.agent_id.clone());
                streams.resumed_subagents.insert(handle.agent_id.clone());
                if let Some(pane) = state.pane_mut_anywhere(handle.parent.pane)
                    && let Some(run) = pane.lx.agents.by_agent_mut(&handle.agent_id)
                {
                    run.status = STATUS_IDLE.to_string();
                }
            } else {
                streams.resumed_subagents.remove(&handle.agent_id);
                if was_stopped_by_user {
                    streams.follow_up_subagents.remove(&handle.agent_id);
                }
            }
        }
    }
    if was_closed {
        streams.resumed_subagents.remove(&handle.agent_id);
        streams.follow_up_subagents.remove(&handle.agent_id);
        streams.interrupted_subagents.remove(&handle.agent_id);
        streams.paused_by_interrupt.remove(&handle.agent_id);
        streams.subagent_budgets.remove(&handle.agent_id);
        streams
            .pinned_subagent_models
            .remove(&handle.child_session_id);
        streams.user_stopped.remove(&handle.agent_id);
    } else if !continued && !streams.resumed_subagents.contains(&handle.agent_id) {
        streams.subagent_budgets.remove(&handle.agent_id);
    }

    sync_agent_ui_queue(
        state,
        streams,
        persistence,
        handle.parent.pane,
        &handle.workspace,
        &handle.parent.session,
    );
    if let Some(target) = state.pane_mut_anywhere(handle.parent.pane) {
        target.lx.sync_mention_subagent_runs();
    }
    update::request_subagent_cards_refresh(state, handle.parent.pane);
    if !continued {
        let _ = handle.done.send(true);
        let force_wake = !was_closed
            && !was_stopped_by_user
            && (was_follow_up
                || handle.role.base() == crate::chat::agent::BaseRole::Monitor
                || handle.status != STATUS_COMPLETED);
        let _ = crate::event::chat::background_reports::drain_if_idle_with_trigger(
            state,
            streams,
            persistence,
            handle.parent.pane,
            force_wake,
        );
    }
    true
}

/// 子 agent 自动压缩完成：先把检查点写入 `agent_compact_checkpoint`，再更新 UI 并回执。
/// 自动压缩事件处理结果：显式区分“写库成功”、“窗格已刷新”和“是否应清空当前轮异步提问”。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AutoCompactHandleOutcome {
    pub persisted: bool,
    pub ui_changed: bool,
    pub should_clear_async_asks: bool,
}

pub(crate) fn handle_subagent_auto_compact(
    state: &mut AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    notice: &AutoCompactNotice,
    reply: Option<oneshot::Sender<Result<(), HostError>>>,
) -> AutoCompactHandleOutcome {
    let workspace = streams
        .db_workspaces
        .get(key)
        .cloned()
        .or_else(|| super::workspace_for_pane(state, key.pane));
    let is_subagent = streams.subagents.contains_key(&key.session);
    let mut persisted_formal = None;
    let mut updated_revision = None;
    let mut persisted_db = false;
    let is_completed_prefix = matches!(
        notice.scope,
        crate::chat::compact::AutoCompactScope::CompletedPrefix { .. }
    );

    if !is_subagent
        && let crate::chat::compact::AutoCompactScope::CompletedPrefix {
            ref assistant_id, ..
        } = notice.scope
    {
        // 核验活跃 RequestKey 存活性与取消状态：拒绝过期 generation 或已切换 assistant 的正式提交。
        let stream_alive = streams
            .cancels
            .get(key)
            .is_some_and(|cancel| !*cancel.borrow());
        let pane_mismatch = state.all_pane_ids().into_iter().any(|pane_id| {
            state.pane_anywhere(pane_id).is_some_and(|target| {
                target.lx.chat.session_id.as_deref() == Some(key.session.as_str())
                    && matches!(
                        &target.lx.chat.request,
                        crate::app::state::RequestState::Streaming {
                            key: active_key,
                            assistant_id: active_assistant,
                        } if active_key != key || active_assistant != assistant_id
                    )
            })
        });
        if !stream_alive || pane_mismatch {
            if let Some(reply) = reply {
                let err = if streams
                    .cancels
                    .get(key)
                    .is_some_and(|cancel| *cancel.borrow())
                {
                    HostError::Cancelled
                } else {
                    HostError::Failed {
                        code: "stale_request".to_string(),
                    }
                };
                let _ = reply.send(Err(err));
            }
            return AutoCompactHandleOutcome::default();
        }
    }

    if let (Some(database), Some(ws)) = (persistence.database(), workspace.as_ref()) {
        if is_subagent {
            let messages = database
                .load_chat_session(ws, &key.session)
                .ok()
                .flatten()
                .unwrap_or_default();
            let end_sequence = messages.iter().map(|m| m.sequence).max().unwrap_or(0);
            let base_checkpoint_id = database
                .active_checkpoint(ws, &key.session)
                .ok()
                .flatten()
                .map(|cp| cp.id);
            let expected_revision = database.session_revision(&key.session).unwrap_or(0);
            let commit = CompactCommit {
                session_id: key.session.clone(),
                expected_revision,
                base_checkpoint_id,
                start_sequence: 0,
                end_sequence,
                summary_text: notice.summary.clone(),
                model_label: notice.model_label.clone(),
                operation_id: new_external_id("autocompact"),
            };
            if let Err(err) = database.commit_compact(ws, &commit) {
                if let Some(reply) = reply {
                    let _ = reply.send(Err(HostError::Failed {
                        code: err.code().to_string(),
                    }));
                }
                return AutoCompactHandleOutcome::default();
            }
            persisted_db = true;
        } else {
            match &notice.scope {
                crate::chat::compact::AutoCompactScope::CompletedPrefix {
                    assistant_id,
                    end_assistant_id,
                    base_checkpoint_id,
                    expected_revision,
                    start_sequence,
                    end_sequence,
                    operation_id,
                } => {
                    let commit = crate::db::chat::CompletedPrefixCompactCommit {
                        session_id: key.session.clone(),
                        active_assistant_id: assistant_id.clone(),
                        end_assistant_id: end_assistant_id.clone(),
                        base_checkpoint_id: base_checkpoint_id.clone(),
                        expected_revision: *expected_revision,
                        start_sequence: *start_sequence,
                        end_sequence: *end_sequence,
                        summary_text: notice.summary.clone(),
                        model_label: notice.model_label.clone(),
                        operation_id: operation_id.clone(),
                    };
                    match database.commit_completed_prefix_auto_compact(ws, &commit) {
                        Ok(committed) => {
                            persisted_formal = Some(committed.checkpoint);
                            updated_revision = database.session_revision(&key.session).ok();
                            persisted_db = true;
                        }
                        Err(err) => {
                            if let Some(reply) = reply {
                                let _ = reply.send(Err(HostError::Failed {
                                    code: err.code().to_string(),
                                }));
                            }
                            return AutoCompactHandleOutcome::default();
                        }
                    }
                }
                crate::chat::compact::AutoCompactScope::InTurn => {
                    // 轮内临时压缩：严格按已完成轮推进正式检查点，活跃流式段仅写临时游标，
                    // 绝不把尚未结束的 assistant 整条标为已压缩。
                    match database.persist_auto_compact_boundary(
                        ws,
                        &key.session,
                        &notice.summary,
                        &notice.model_label,
                    ) {
                        Ok(persisted) => {
                            persisted_formal = persisted.formal_checkpoint;
                            updated_revision = database.session_revision(&key.session).ok();
                            persisted_db = true;
                        }
                        Err(err) => {
                            if let Some(reply) = reply {
                                let _ = reply.send(Err(HostError::Failed {
                                    code: err.code().to_string(),
                                }));
                            }
                            return AutoCompactHandleOutcome::default();
                        }
                    }
                }
            }
        }
    } else if !is_subagent && is_completed_prefix {
        // 正式跨轮前缀提交缺少 DB 或 workspace 时必须显式失败，禁止返回假成功。
        if let Some(reply) = reply {
            let _ = reply.send(Err(HostError::Failed {
                code: "persistence_unavailable".to_string(),
            }));
        }
        return AutoCompactHandleOutcome::default();
    }
    let ui_changed = if is_subagent {
        update::on_subagent_auto_compact(state, &key.session, notice)
    } else {
        // 主会话自动压缩：清掉旧窗口占用百分比、单调推进 revision、按 id 去重追加正式检查点并刷新底栏。
        let mut refreshed_panes = Vec::new();
        for pane_id in state.all_pane_ids() {
            if let Some(target) = state.pane_mut_anywhere(pane_id)
                && target.lx.chat.session_id.as_deref() == Some(key.session.as_str())
            {
                target.lx.chat.context_tokens = None;
                // 正式前缀压缩仅覆盖过去已完成轮，绝不清空当前活跃轮待答 `ask_async`；
                // 轮内压缩仅在 DB 成功落库时与 coordinator 同步清理，避免无 DB 降级时状态分裂。
                if !is_completed_prefix && persisted_db {
                    let _ = crate::event::chat::ask_async::clear_for_compact_in_pane(target);
                }
                let mut revision_ok = true;
                if let Some(rev_u64) = updated_revision.and_then(|rev| u64::try_from(rev).ok()) {
                    revision_ok = rev_u64 >= target.lx.chat.revision;
                    target.lx.chat.revision = target.lx.chat.revision.max(rev_u64);
                }
                if let Some(cp) = persisted_formal.as_ref() {
                    if revision_ok {
                        target
                            .lx
                            .compact
                            .upsert_in_order(crate::app::state::CompactNoticeView::from_record(cp));
                    }
                } else if !is_completed_prefix {
                    let seq = target
                        .lx
                        .chat
                        .streaming_message()
                        .or_else(|| target.lx.chat.messages.last())
                        .map_or(0, |m| m.sequence);
                    let now_ms = crate::db::now_ms();
                    let id = format!("inturn-{seq}-{now_ms}");
                    target.lx.compact.upsert_in_order(
                        crate::app::state::CompactNoticeView::from_in_turn(
                            id,
                            seq,
                            notice.model_label.clone(),
                            notice.summary.clone(),
                            notice.estimated_tokens,
                            notice.context_limit,
                            now_ms,
                        ),
                    );
                }
                refreshed_panes.push(pane_id);
            }
        }
        for pane_id in &refreshed_panes {
            update::mark_pane_layout_dirty(state, *pane_id);
            update::refresh_lx_status(state, *pane_id);
        }
        !refreshed_panes.is_empty()
    };
    if let Some(reply) = reply {
        let _ = reply.send(Ok(()));
    }
    AutoCompactHandleOutcome {
        persisted: persisted_db,
        ui_changed,
        should_clear_async_asks: !is_subagent && !is_completed_prefix && persisted_db,
    }
}

/// 父窗格是否空闲且没有排队提交/运行中 shell/待生效队列/steer（自动投递的唯一前置条件）。
#[cfg(test)]
fn parent_idle(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.chat.request, RequestState::Idle)
            && target.lx.chat.queue.is_empty()
            && !target.lx.chat.has_running_shell()
            && target.lx.pending_actions.is_empty()
            && target.lx.chat.pending_steers.is_empty()
    })
}

/// 把当前所有未投递的逐轮报告合并成一条报告消息 + 一个自动 assistant 回合（单事务标记 delivered）。
#[cfg(test)]
pub(crate) fn drain_reports(state: &mut AppState, persistence: &Persistence, pane: PaneId) -> bool {
    drain_reports_with_streams(state, None, persistence, pane)
}

/// 同 [`drain_reports`]，若事件循环提供 `streams` 则结合内存句柄排除刚关闭/停止的兄弟子代理。
#[cfg(test)]
pub(super) fn drain_reports_with_streams(
    state: &mut AppState,
    streams: Option<&ChatStreams>,
    persistence: &Persistence,
    pane: PaneId,
) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.main_stopped)
    {
        return false;
    }
    if !parent_idle(state, pane) {
        return false;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        return false;
    };
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    let Some(selection) = target
        .lx
        .chat
        .effective_selection(&state.models)
        .or_else(|| state.models.default_selection())
    else {
        return false;
    };
    let Some(database) = persistence.database() else {
        return false;
    };
    let pending = match database.pending_reports(&workspace, &session_id) {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(%error, "pending subagent reports unavailable");
            return false;
        }
    };
    let mut agent_ids = Vec::with_capacity(pending.len());
    let mut report_ids = Vec::with_capacity(pending.len());
    let mut reports = Vec::with_capacity(pending.len());
    for record in pending {
        let Some(report) = SubagentReportView::from_json(&record.report_json) else {
            tracing::warn!(agent_id = %record.agent_id, report_id = %record.report_id, "subagent report JSON invalid");
            let _ = database.mark_reports_delivered_in_batch(
                &workspace,
                &session_id,
                std::slice::from_ref(&record.report_id),
            );
            continue;
        };
        if !agent_ids.contains(&record.agent_id) {
            agent_ids.push(record.agent_id);
        }
        report_ids.push(record.report_id);
        reports.push(report);
    }
    if reports.is_empty() {
        return false;
    }
    let mut envelope = format!(
        "[local runtime] subagent reports:\n{}",
        reports
            .iter()
            .map(format_report_envelope)
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let still_running =
        collect_still_running_siblings(state, streams, database, pane, &workspace, &session_id);
    if !still_running.is_empty() {
        envelope.push_str("\n\nBackground subagents still running:\n");
        envelope.push_str(&still_running.join("\n"));
        envelope.push_str(
            "\n\nNote: If any subagent above failed and needs retry, use `resume_agent`/`send_input` or `spawn_agent`. \
             If you are waiting for the remaining running subagents above, do NOT call `wait_agent` — \
             briefly note your status and end your response to stay paused; \
             you will be woken automatically when they finish.",
        );
    }
    let reports_json = reports_to_json(&reports);
    let model = ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    let committed = match database.begin_report_batch_with_ids(
        &workspace,
        &session_id,
        &envelope,
        &reports_json,
        &agent_ids,
        &report_ids,
        &model,
    ) {
        Ok(committed) => committed,
        Err(error) => {
            tracing::warn!(%error, "subagent report batch not started");
            return false;
        }
    };
    update::on_report_batch_committed(state, pane, &committed, envelope, reports)
}

/// 收集同一父会话下仍在运行或排队待跑的兄弟子代理清单（排除已关闭或用户主动停止的目标）。
#[cfg(test)]
fn collect_still_running_siblings(
    state: &AppState,
    streams: Option<&ChatStreams>,
    database: &crate::db::Database,
    pane: PaneId,
    workspace: &std::path::Path,
    session_id: &str,
) -> Vec<String> {
    let records = database
        .list_subagents(workspace, session_id)
        .unwrap_or_default();
    let queue_states = database
        .subagent_queue_states(workspace, session_id)
        .unwrap_or_default();
    let ui_runs = state
        .pane_anywhere(pane)
        .map(|target| target.lx.agents.runs.as_slice())
        .unwrap_or(&[]);

    let mut seen = std::collections::HashSet::new();
    let mut lines = Vec::new();
    for record in &records {
        let ui_closed_or_stopped = ui_runs.iter().any(|run| {
            run.agent_id == record.agent_id
                && (run.stopped_by_user || run.status == STATUS_CANCELLED)
        });
        let stream_closed_or_stopped = streams.is_some_and(|s| {
            s.user_stopped.contains(&record.agent_id)
                || s.subagents.values().any(|h| {
                    h.agent_id == record.agent_id && (h.closed_without_report || h.stopped_by_user)
                })
        });
        if ui_closed_or_stopped || stream_closed_or_stopped {
            continue;
        }
        let running_in_streams = streams.is_some_and(|s| {
            s.subagents.values().any(|h| {
                h.agent_id == record.agent_id
                    && h.status == STATUS_RUNNING
                    && !h.closed_without_report
                    && !h.stopped_by_user
            })
        });
        let is_running =
            running_in_streams || matches!(record.status.as_str(), STATUS_RUNNING | "pending");
        let has_active_queue = record.status != STATUS_FAILED
            && record.status != STATUS_CANCELLED
            && queue_states
                .get(&record.agent_id)
                .is_some_and(|q| q.queued_count > 0 && q.head_error_code.is_none());
        if !is_running && !has_active_queue {
            continue;
        }
        seen.insert(record.agent_id.clone());
        let status_label = if is_running { STATUS_RUNNING } else { "queued" };
        lines.push(format_still_running_line(
            record.nickname.as_deref(),
            &record.agent_id,
            record.role,
            status_label,
            &record.title,
        ));
    }
    if let Some(s) = streams {
        for handle in s.subagents.values() {
            if handle.parent.session != session_id
                || handle.status != STATUS_RUNNING
                || handle.closed_without_report
                || handle.stopped_by_user
                || s.user_stopped.contains(&handle.agent_id)
                || seen.contains(&handle.agent_id)
            {
                continue;
            }
            seen.insert(handle.agent_id.clone());
            lines.push(format_still_running_line(
                handle.nickname.as_deref(),
                &handle.agent_id,
                handle.role,
                STATUS_RUNNING,
                &handle.title,
            ));
        }
        lines.extend(
            crate::event::chat::hybrid::settle::collect_running_external_siblings(s, session_id),
        );
    }
    lines
}

#[cfg(test)]
fn format_still_running_line(
    nickname: Option<&str>,
    agent_id: &str,
    role: crate::chat::agent::AgentRole,
    status: &str,
    title: &str,
) -> String {
    let display_name = nickname
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(agent_id);
    let clean_name = single_line_plain(display_name);
    let clean_title = single_line_plain(title);
    format!(
        "- {clean_name} (agent_id=\"{agent_id}\", role=\"{}\", status=\"{status}\"): {clean_title}",
        role.as_str()
    )
}

#[cfg(test)]
fn single_line_plain(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 轮次异常结束或父会话已切入 Plan 时把未投递的 steer 退回原实例空 composer，
/// 严格校验父会话归属且绝不覆盖用户已输入的新稿。
fn restore_steer_draft(
    state: &mut AppState,
    pane: PaneId,
    parent_session: &str,
    agent_id: &str,
    texts: &[String],
) -> bool {
    let restored = if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(parent_session)
        && target.lx.agents.by_agent(agent_id).is_some()
    {
        let composer = target.lx.agents.ensure_composer(agent_id);
        if composer.is_empty() {
            composer.editor_mut().insert_str(&texts.join("\n"));
            true
        } else {
            false
        }
    } else {
        tracing::warn!(
            pane = pane.raw(),
            parent_session,
            agent_id,
            "steer draft skipped: pane unbound or session changed"
        );
        false
    };
    if restored {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                crate::ui::text::LX_STEER_RESTORED.to_string(),
                Some(pane),
                std::time::Instant::now(),
            ),
        );
    }
    restored
}

/// 本轮消息切片：从 claim 的 user 消息（或轮内第一条 steer）到当前。
///
/// 找不到锚点时返回空切片并告警：回退整段 chat 会把之前的私聊正文一起塞进
/// 报告发给父 agent。
fn turn_messages(handle: &SubagentHandle) -> &[crate::app::state::ChatMessageView] {
    let start = handle
        .turn_user_message_ids
        .first()
        .map(String::as_str)
        .unwrap_or(handle.child_user_message_id.as_str());
    let Some(index) = handle
        .chat
        .messages
        .iter()
        .position(|message| message.id == start)
    else {
        tracing::warn!(anchor = %start, "subagent report anchor missing");
        return &[];
    };
    &handle.chat.messages[index..]
}

/// 报告正文：本轮各 assistant 片段末尾非空正文段（保留轮内 steer 多段，去掉同消息工具调用前的独白），超限截断。
fn report_body(handle: &SubagentHandle) -> String {
    let mut texts = Vec::new();
    for message in turn_messages(handle) {
        if message.role != "assistant" {
            continue;
        }
        if let Some(segment) = last_text_segment(message) {
            texts.push(segment);
        }
    }
    crate::chat::agent::truncate_report_body(&texts.join("\n\n"))
}

/// 取单条 assistant 消息最后一次工具调用之后的全部非空 `Text` part 拼接
/// （跳过中间穿插的 `Reasoning`，仅在 `Tool` 边界截断；若结尾全是工具则回退最近工具段之前的文本）。
/// 跨 `Reasoning` 拼接时若边界两侧均无空白则补 `\n\n` 防粘连；相邻 `Text`（如签名拆分）直连。
pub(super) fn last_text_segment(message: &crate::app::state::ChatMessageView) -> Option<String> {
    let mut chunks: Vec<(&str, bool)> = Vec::new();
    let mut found = false;
    let mut saw_reasoning_after = false;
    for step in message.steps.iter().rev() {
        match step {
            crate::app::state::AssistantStepView::Part { part, .. }
                if part.kind == crate::chat::events::PartKind::Text =>
            {
                if part.content.trim().is_empty() {
                    if found && !saw_reasoning_after {
                        chunks.push((part.content.as_str(), false));
                    }
                    continue;
                }
                chunks.push((part.content.as_str(), saw_reasoning_after));
                found = true;
                saw_reasoning_after = false;
            }
            crate::app::state::AssistantStepView::Part { part, .. }
                if part.kind == crate::chat::events::PartKind::Reasoning && found =>
            {
                saw_reasoning_after = true;
            }
            crate::app::state::AssistantStepView::Tool { .. } if found => break,
            _ => {}
        }
    }
    if !found {
        return None;
    }
    chunks.reverse();
    let mut joined = String::new();
    for (idx, (chunk, separated_after)) in chunks.iter().enumerate() {
        joined.push_str(chunk);
        if *separated_after
            && let Some((next_chunk, _)) = chunks.get(idx + 1)
            && !joined.chars().last().is_some_and(char::is_whitespace)
            && !next_chunk.chars().next().is_some_and(char::is_whitespace)
        {
            joined.push_str("\n\n");
        }
    }
    (!joined.trim().is_empty()).then_some(joined)
}

/// 本轮已结算的工具调用数（跨 steer 片段；半程汇报正文用）。
fn completed_tools(handle: &SubagentHandle) -> usize {
    turn_messages(handle)
        .iter()
        .filter(|message| message.role == "assistant")
        .flat_map(|message| message.steps.iter())
        .filter(|step| matches!(step, crate::app::state::AssistantStepView::Tool { .. }))
        .count()
}

/// 交互式事件层拿不到 `TurnSummary.budget_exceeded` 的历史路径：用「被取消 + 本步用量已达预算」兜底。
fn max_tokens_hit(reason: &StopReason, max_tokens: Option<u64>, usage: Usage) -> bool {
    matches!(reason, StopReason::Cancelled)
        && max_tokens
            .is_some_and(|limit| usage.context_tokens().is_some_and(|tokens| tokens >= limit))
}

/// 半程汇报的停止原因标签（英文稳定值，写进正文）。
fn partial_reason_label(
    reason: &StopReason,
    max_tokens: Option<u64>,
    usage: Usage,
    budget_exceeded: bool,
    partial_reason: Option<&str>,
) -> &'static str {
    if partial_reason == Some("step_limit") {
        return "step_limit";
    }
    if budget_exceeded || max_tokens_hit(reason, max_tokens, usage) {
        return "budget_exceeded";
    }
    match reason {
        StopReason::Cancelled => "interrupted",
        StopReason::Failed { code } if code == crate::chat::agent::BUDGET_EXCEEDED_CODE => {
            "budget_exceeded"
        }
        StopReason::Failed { .. } => "failed",
        StopReason::Complete => "complete",
    }
}

/// 从子会话消息模型取 assistant 的 parts（位置来自同一时间线）。
pub(super) fn assistant_parts(
    chat: &crate::app::state::LxChat,
    assistant_id: &str,
) -> Option<Vec<crate::db::chat::ChatPart>> {
    chat.messages
        .iter()
        .find(|message| message.id == assistant_id)
        .map(crate::db::chat::chat_message_part_views)
}

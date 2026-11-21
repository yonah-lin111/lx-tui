//! OpenClaw Gateway 下行事件投影（流式正文/思考/工具/Plan/审批/提问/RPC 回执）。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, InputHintLevel, LxEntry,
    PlanSnapshotView, PlanStepView, RequestKey, RequestState, ToolStatus, ToolSummary,
    format_openclaw_session_id,
};
use crate::app::toast::ToastKind;
use crate::chat::events::{PartKind, StopReason};
use crate::openclaw::{
    ChatTerminalOutcome, OpenClawConnStatus, OpenClawEvent, OpenClawUsage, ToolPhase,
};
use crate::tiling::PaneId;
use crate::ui::text;

use super::rpc_results::{
    on_approval_requested, on_approval_resolved, on_question_requested, on_question_resolved,
    on_rpc_result,
};
use super::{
    clamp_openclaw_title, format_openclaw_model_label, resolved_agent_id, send_to_bound_session,
    show_openclaw_toast, sync_openclaw_mention_for_pane,
};

/// 将事件层投递的 `OpenClawEvent` 投影到 `AppState` 与各 `Automation` 窗格。
pub fn handle_openclaw_event(state: &mut AppState, event: OpenClawEvent) -> bool {
    match event {
        OpenClawEvent::ConnectionChanged {
            status,
            server_version,
            policy,
        } => {
            state.openclaw.status = status.clone();
            if server_version.is_some() {
                state.openclaw.server_version = server_version;
            } else if !matches!(status, OpenClawConnStatus::Connected) {
                state.openclaw.server_version = None;
            }
            state.openclaw.policy = policy;
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawEvent::CatalogLoaded {
            agents,
            models,
            sessions,
            tasks,
            cron_jobs,
        } => {
            state.openclaw.agents = agents;
            state.openclaw.models = models;
            state.openclaw.sessions = sessions;
            state.openclaw.tasks = tasks;
            state.openclaw.cron_jobs = cron_jobs;

            let default_agent = state.openclaw.default_agent_id(&state.openclaw_config);
            for pane in state.all_pane_ids() {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.entry == LxEntry::Automation
                    && target.lx.openclaw.selected_agent.trim().is_empty()
                {
                    target.lx.openclaw.selected_agent = default_agent.clone();
                }
            }
            crate::app::update::chat::openclaw_tasks::clamp_open_tasks_panels(state);
            sync_all_automation_mentions(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawEvent::SkillsLoaded { agent_id, skills } => {
            if agent_id.is_empty() {
                state.openclaw.skills_by_agent.insert(agent_id, skills);
            } else {
                if !skills.is_empty() {
                    state
                        .openclaw
                        .skills_by_agent
                        .entry(String::new())
                        .or_insert_with(|| skills.clone());
                }
                state.openclaw.skills_by_agent.insert(agent_id, skills);
            }
            sync_all_automation_mentions(state);
            true
        }
        OpenClawEvent::McpServersLoaded {
            agent_id,
            from_config,
            servers,
        } => {
            if from_config {
                state.openclaw.config_mcp_servers = servers;
            } else {
                let key = agent_id.unwrap_or_default();
                if !key.is_empty() && !servers.is_empty() {
                    state
                        .openclaw
                        .catalog_mcp_by_agent
                        .entry(String::new())
                        .or_insert_with(|| servers.clone());
                }
                state.openclaw.catalog_mcp_by_agent.insert(key, servers);
            }
            sync_all_automation_mentions(state);
            true
        }
        OpenClawEvent::ChatDelta {
            session_key,
            run_id,
            seq,
            delta_text,
            replace,
            phase_status,
        } => on_chat_delta(
            state,
            &session_key,
            &run_id,
            seq,
            &delta_text,
            replace,
            phase_status,
        ),
        OpenClawEvent::ThinkingDelta {
            session_key,
            run_id,
            delta,
            snapshot,
        } => on_thinking_delta(state, &session_key, &run_id, &delta, snapshot.as_deref()),
        OpenClawEvent::ToolEvent {
            session_key,
            run_id,
            call_id,
            name,
            phase,
            args,
            result_text,
            is_error,
            duration_ms,
        } => on_tool_event(
            state,
            &session_key,
            &run_id,
            &call_id,
            &name,
            phase,
            args,
            result_text,
            is_error,
            duration_ms,
        ),
        OpenClawEvent::PlanUpdated {
            session_key,
            run_id,
            explanation,
            steps,
        } => on_plan_updated(state, &session_key, &run_id, explanation, steps),
        OpenClawEvent::UsageUpdated {
            session_key,
            run_id: _,
            usage,
        } => on_usage_updated(state, &session_key, usage),
        OpenClawEvent::ChatTerminal {
            session_key,
            run_id,
            outcome,
            usage,
            final_text,
        } => on_chat_terminal(state, &session_key, &run_id, outcome, usage, final_text),
        OpenClawEvent::SessionChanged {
            session_key,
            reason: _,
            row,
            deleted,
        } => on_session_changed(state, &session_key, row, deleted),
        OpenClawEvent::SessionOperation {
            session_key,
            operation,
            phase,
        } => on_session_operation(state, &session_key, &operation, &phase),
        OpenClawEvent::SessionMessage {
            session_key,
            agent_id,
            role,
            preview_text,
            message_id: _,
            sender_is_owner,
        } => crate::app::update::chat::openclaw_tasks::on_openclaw_session_message(
            state,
            &session_key,
            agent_id.as_deref(),
            &role,
            &preview_text,
            sender_is_owner,
        ),
        OpenClawEvent::CronEvent {
            job_id,
            action,
            status,
            summary,
            job_name,
            session_key,
            next_run_at_ms,
        } => {
            if let Some(job) = state.openclaw.cron_jobs.iter_mut().find(|j| j.id == job_id) {
                if next_run_at_ms.is_some() {
                    job.next_run_at_ms = next_run_at_ms;
                }
                if status.is_some() {
                    job.last_status = status.clone();
                }
                if summary.is_some() {
                    job.last_summary = summary.clone();
                }
            }
            crate::app::update::chat::openclaw_tasks::clamp_open_tasks_panels(state);
            crate::app::update::chat::openclaw_tasks::on_openclaw_cron_event(
                state,
                &job_id,
                &action,
                status.as_deref(),
                summary.as_deref(),
                job_name.as_deref(),
                session_key.as_deref(),
            )
        }
        OpenClawEvent::TaskEvent {
            action,
            task,
            task_id,
        } => {
            if action == "deleted" {
                if let Some(id) = task_id.as_deref().or(task.as_ref().map(|t| t.id.as_str())) {
                    state.openclaw.tasks.retain(|t| t.id != id);
                }
            } else if let Some(row) = task {
                let prev_status = state
                    .openclaw
                    .tasks
                    .iter()
                    .find(|t| t.id == row.id)
                    .map(|t| t.status.trim().to_ascii_lowercase());
                let next_status = row.status.trim().to_ascii_lowercase();
                let entered_terminal = matches!(
                    next_status.as_str(),
                    "completed" | "done" | "failed" | "error"
                ) && prev_status.as_deref() != Some(next_status.as_str());
                if let Some(existing) = state.openclaw.tasks.iter_mut().find(|t| t.id == row.id) {
                    *existing = row.clone();
                } else {
                    state.openclaw.tasks.insert(0, row.clone());
                }
                if entered_terminal {
                    crate::app::update::chat::openclaw_tasks::on_openclaw_task_event(
                        state,
                        &action,
                        Some(&row),
                    );
                }
            }
            crate::app::update::chat::openclaw_tasks::clamp_open_tasks_panels(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawEvent::ApprovalRequested(req) => on_approval_requested(state, req),
        OpenClawEvent::ApprovalResolved { id } => on_approval_resolved(state, &id),
        OpenClawEvent::QuestionRequested(req) => on_question_requested(state, req),
        OpenClawEvent::QuestionResolved { id } => on_question_resolved(state, &id),
        OpenClawEvent::RpcResult(res) => on_rpc_result(state, res),
        OpenClawEvent::DeviceTokenIssued { .. } => false,
    }
}

pub(super) fn panes_for_session(state: &AppState, session_key: &str) -> Vec<PaneId> {
    let target_id = format_openclaw_session_id(session_key);
    state
        .all_pane_ids()
        .into_iter()
        .filter(|pane| {
            state.pane_anywhere(*pane).is_some_and(|p| {
                p.lx.entry == LxEntry::Automation
                    && p.lx.chat.session_id.as_deref() == Some(target_id.as_str())
            })
        })
        .collect()
}

fn ensure_streaming_assistant(
    state: &mut AppState,
    pane: PaneId,
    session_key: &str,
    run_id: &str,
) -> bool {
    let session_id = format_openclaw_session_id(session_key);
    let agent_id = state
        .pane_anywhere(pane)
        .map(|p| resolved_agent_id(state, &p.lx))
        .unwrap_or_else(|| "main".to_string());
    let active_model = state.pane_anywhere(pane).and_then(|target| {
        target.lx.openclaw.model_override.clone().or_else(|| {
            state
                .openclaw
                .agents
                .iter()
                .find(|a| a.id == agent_id)
                .and_then(|a| a.model.clone())
        })
    });
    let model_label = format_openclaw_model_label(state, &agent_id, None, active_model.as_deref());
    let generation = super::super::loading::next_generation(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if !run_id.is_empty() {
        target.lx.openclaw.active_run_id = Some(run_id.to_string());
    }
    if target.lx.chat.streaming_message().is_some()
        && matches!(target.lx.chat.request, RequestState::Streaming { .. })
    {
        return false;
    }

    let base_seq = target.lx.chat.messages.last().map_or(0, |m| m.sequence);
    let turn_index = target
        .lx
        .chat
        .messages
        .last()
        .map_or(0, |m| m.turn_index.saturating_add(1));
    let assistant_id = format!("{session_id}-a-{generation}");
    let now_ms = crate::db::now_ms();
    target.lx.chat.generation_counter = generation;
    if target.lx.chat.turn_started_at_ms.is_none() {
        target.lx.chat.turn_started_at_ms = Some(now_ms);
    }
    target.lx.chat.messages.push(ChatMessageView {
        sequence: base_seq + 1,
        id: assistant_id.clone(),
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index,
        shell: None,
        steps: Vec::new(),
        model_label,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.set_message_time(&assistant_id, now_ms);
    target.lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: session_id,
            generation,
        },
        assistant_id,
    };
    target.lx.chat.status.streaming = true;
    true
}

fn on_chat_delta(
    state: &mut AppState,
    session_key: &str,
    run_id: &str,
    seq: u64,
    delta_text: &str,
    replace: bool,
    phase_status: Option<String>,
) -> bool {
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    let mut changed = false;
    for pane in panes {
        changed |= ensure_streaming_assistant(state, pane, session_key, run_id);
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if seq > 0 {
            target.lx.openclaw.last_seq = seq;
        }
        if let Some(status) = phase_status.as_ref() {
            target.lx.openclaw.phase_status = Some(status.clone());
            changed = true;
        }
        if replace {
            let _ = target.lx.chat.close_open_reasoning();
            if let Some(msg) = target.lx.chat.streaming_message_mut() {
                if let Some(AssistantStepView::Part { part, .. }) = msg
                    .steps
                    .iter_mut()
                    .rev()
                    .find(|step| matches!(step, AssistantStepView::Part { part, .. } if part.kind == PartKind::Text))
                {
                    part.content = delta_text.to_string();
                    part.ended_at_ms = Some(crate::db::now_ms());
                } else if !delta_text.is_empty() {
                    let now = crate::db::now_ms();
                    msg.push_part(ChatPartView {
                        kind: PartKind::Text,
                        content: delta_text.to_string(),
                        provider_metadata_json: None,
                        started_at_ms: Some(now),
                        ended_at_ms: Some(now),
                        completed_at_ms: None,
                    });
                }
                changed = true;
            }
        } else if !delta_text.is_empty() {
            changed |= target
                .lx
                .chat
                .append_stream_delta(PartKind::Text, delta_text, None);
        }
        crate::app::update::chat::refresh_lx_status(state, pane);
    }
    changed
}

fn on_thinking_delta(
    state: &mut AppState,
    session_key: &str,
    run_id: &str,
    delta: &str,
    snapshot: Option<&str>,
) -> bool {
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    let mut changed = false;
    for pane in panes {
        changed |= ensure_streaming_assistant(state, pane, session_key, run_id);
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if let Some(full) = snapshot
            && delta.is_empty()
        {
            if let Some(part) = target
                .lx
                .chat
                .streaming_message_mut()
                .and_then(|m| m.open_reasoning_mut())
            {
                part.content = full.to_string();
                part.ended_at_ms = Some(crate::db::now_ms());
                changed = true;
            } else if !full.is_empty() {
                changed |= target
                    .lx
                    .chat
                    .append_stream_delta(PartKind::Reasoning, full, None);
            }
        } else if !delta.is_empty() {
            changed |= target
                .lx
                .chat
                .append_stream_delta(PartKind::Reasoning, delta, None);
        }
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn on_tool_event(
    state: &mut AppState,
    session_key: &str,
    run_id: &str,
    call_id: &str,
    name: &str,
    phase: ToolPhase,
    args: Option<serde_json::Value>,
    result_text: Option<String>,
    is_error: bool,
    _duration_ms: Option<u64>,
) -> bool {
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    let args_json = args
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "{}".to_string());
    let arg_path = args.as_ref().and_then(|v| {
        v.get("path")
            .or_else(|| v.get("file_path"))
            .or_else(|| v.get("command"))
            .or_else(|| v.get("query"))
            .and_then(|x| x.as_str())
            .map(str::to_string)
    });

    let mut changed = false;
    for pane in panes {
        changed |= ensure_streaming_assistant(state, pane, session_key, run_id);
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        let exists = target
            .lx
            .chat
            .streaming_message()
            .is_some_and(|m| m.tool(call_id).is_some());
        if !exists {
            changed |= target.lx.chat.start_tool_input(call_id, name, 0);
            changed |= target.lx.chat.end_tool_input(call_id, &args_json);
            if let Some(path) = arg_path.as_ref()
                && let Some(call) = target
                    .lx
                    .chat
                    .streaming_message_mut()
                    .and_then(|m| m.tool_mut(call_id))
            {
                let summary = call.summary.get_or_insert_with(Default::default);
                if summary.path.is_none() {
                    summary.path = Some(path.clone());
                }
            }
            changed |= target.lx.chat.mark_tool_running(call_id);
        }

        match phase {
            ToolPhase::Start | ToolPhase::Update => {
                if let Some(text) = result_text.clone() {
                    target.lx.chat.set_tool_model_output(call_id, Some(text));
                    changed = true;
                }
            }
            ToolPhase::Result | ToolPhase::Error => {
                let failed = is_error || phase == ToolPhase::Error;
                let status = if failed {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Completed
                };
                let error = failed.then(|| {
                    result_text
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Tool execution failed".to_string())
                });
                let summary = arg_path.as_ref().map(|p| ToolSummary {
                    path: Some(p.clone()),
                    ..Default::default()
                });
                changed |= target.lx.chat.settle_tool_result(
                    call_id,
                    status,
                    summary,
                    result_text.clone(),
                    error,
                );
                if result_text.is_some() {
                    target
                        .lx
                        .chat
                        .set_tool_model_output(call_id, result_text.clone());
                }
            }
        }
    }
    changed
}

fn on_plan_updated(
    state: &mut AppState,
    session_key: &str,
    run_id: &str,
    explanation: Option<String>,
    steps: Vec<(String, String)>,
) -> bool {
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    let mapped: Vec<(String, PlanStepView)> = steps
        .into_iter()
        .map(|(label, status)| {
            let view = match status.trim().to_ascii_lowercase().as_str() {
                "completed" | "done" => PlanStepView::Completed,
                "in_progress" | "running" | "active" => PlanStepView::InProgress,
                _ => PlanStepView::Pending,
            };
            (label, view)
        })
        .collect();
    let mut changed = false;
    for pane in panes {
        let _ = ensure_streaming_assistant(state, pane, session_key, run_id);
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        let rev = target
            .lx
            .chat
            .plan
            .as_ref()
            .map_or(1, |p| p.revision.saturating_add(1));
        target.lx.chat.plan = Some(PlanSnapshotView {
            revision: rev,
            explanation: explanation.clone(),
            steps: mapped.clone(),
        });
        changed = true;
    }
    changed
}

fn on_usage_updated(state: &mut AppState, session_key: &str, usage: OpenClawUsage) -> bool {
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    let db_usage = to_db_usage(usage);
    let mut changed = false;
    for pane in panes {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        target.lx.chat.absorb_usage_delta(&db_usage);
        if let Some(ctx) = db_usage.context_tokens() {
            target.lx.openclaw.context_tokens = Some(ctx);
        }
        crate::app::update::chat::refresh_lx_status(state, pane);
        changed = true;
    }
    changed
}

fn on_chat_terminal(
    state: &mut AppState,
    session_key: &str,
    run_id: &str,
    outcome: ChatTerminalOutcome,
    usage: Option<OpenClawUsage>,
    final_text: Option<String>,
) -> bool {
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    let stop_reason = match &outcome {
        ChatTerminalOutcome::Final => StopReason::Complete,
        ChatTerminalOutcome::Aborted => StopReason::Cancelled,
        ChatTerminalOutcome::Error { message, kind } => StopReason::Failed {
            code: kind.clone().unwrap_or_else(|| message.clone()),
        },
    };
    let db_usage = usage.map(to_db_usage);
    let final_payload_text = matches!(outcome, ChatTerminalOutcome::Final)
        .then_some(final_text.as_deref())
        .flatten()
        .filter(|text| !text.is_empty());
    let mut changed = false;

    for pane in panes {
        if !run_id.is_empty()
            && state.pane_anywhere(pane).is_some_and(|target| {
                target
                    .lx
                    .openclaw
                    .active_run_id
                    .as_deref()
                    .is_some_and(|active| !active.is_empty() && active != run_id)
            })
        {
            continue;
        }
        if final_payload_text.is_some()
            && state
                .pane_anywhere(pane)
                .is_some_and(|target| target.lx.chat.streaming_message().is_none())
        {
            ensure_streaming_assistant(state, pane, session_key, run_id);
        }
        let next_queued = {
            let Some(target) = state.pane_mut_anywhere(pane) else {
                continue;
            };
            if let Some(text) = final_payload_text
                && let Some(msg) = target.lx.chat.streaming_message_mut()
            {
                let has_text = msg.steps.iter().any(|step| {
                    matches!(
                        step,
                        AssistantStepView::Part { part, .. }
                            if part.kind == PartKind::Text && !part.content.is_empty()
                    )
                });
                if !has_text {
                    let now_ms = crate::db::now_ms();
                    if let Some(AssistantStepView::Part { part, .. }) =
                        msg.steps.iter_mut().rev().find(|step| {
                            matches!(
                                step,
                                AssistantStepView::Part { part, .. } if part.kind == PartKind::Text
                            )
                        })
                    {
                        part.content = text.to_string();
                        part.started_at_ms.get_or_insert(now_ms);
                        part.ended_at_ms = Some(now_ms);
                        part.completed_at_ms = Some(now_ms);
                    } else {
                        msg.push_part(ChatPartView {
                            kind: PartKind::Text,
                            content: text.to_string(),
                            provider_metadata_json: None,
                            started_at_ms: Some(now_ms),
                            ended_at_ms: Some(now_ms),
                            completed_at_ms: Some(now_ms),
                        });
                    }
                }
            }
            let assistant_id = target.lx.chat.streaming_message().map(|m| m.id.clone());
            let effective_usage = db_usage.or_else(|| {
                let s = target.lx.chat.step_usage;
                (s.input.is_some() || s.output.is_some() || s.cache_read.is_some()).then_some(s)
            });
            target.lx.chat.close_stream(&stop_reason);
            let duration_ms = target
                .lx
                .chat
                .turn_started_at_ms
                .take()
                .map(|started| crate::db::now_ms().saturating_sub(started).max(0));
            target.lx.chat.turn_elapsed_ms = None;
            if let Some(aid) = assistant_id
                && let Some(msg) = target.lx.chat.messages.iter_mut().find(|m| m.id == aid)
            {
                msg.status = match &outcome {
                    ChatTerminalOutcome::Final => "complete".into(),
                    ChatTerminalOutcome::Aborted => "interrupted".into(),
                    ChatTerminalOutcome::Error { .. } => "failed".into(),
                };
                msg.error_code = match &outcome {
                    ChatTerminalOutcome::Error { message, kind } => {
                        Some(kind.clone().unwrap_or_else(|| message.clone()))
                    }
                    _ => None,
                };
                msg.duration_ms = duration_ms;
                if let Some(u) = effective_usage.as_ref() {
                    msg.input_tokens = u.input;
                    msg.output_tokens = u.output;
                    msg.cache_read_tokens = u.cache_read;
                    msg.turn_output_tokens = u.output;
                }
            }
            if let Some(u) = effective_usage.as_ref()
                && let Some(ctx) = u.context_tokens()
            {
                target.lx.openclaw.context_tokens = Some(ctx);
                target.lx.chat.context_tokens = Some(ctx);
            }
            target.lx.chat.request = RequestState::Idle;
            target.lx.chat.status.streaming = false;
            target.lx.chat.stop_armed_at = None;
            target.lx.openclaw.active_run_id = None;
            target.lx.openclaw.phase_status = None;
            if matches!(
                outcome,
                ChatTerminalOutcome::Aborted | ChatTerminalOutcome::Error { .. }
            ) {
                let bound_sid = target.lx.chat.session_id.clone();
                target
                    .lx
                    .approvals
                    .retain(|a| bound_sid.as_deref() != Some(a.key.session.as_str()));
                target
                    .lx
                    .openclaw
                    .pending_approval_map
                    .retain(|call_id, _| target.lx.approvals.iter().any(|a| &a.call_id == call_id));
                if target
                    .lx
                    .ask
                    .as_ref()
                    .is_some_and(|ask| bound_sid.as_deref() == Some(ask.key.session.as_str()))
                {
                    target.lx.ask = None;
                    target.lx.openclaw.pending_question_id = None;
                }
            }

            if matches!(outcome, ChatTerminalOutcome::Final) {
                target.lx.openclaw.queued.pop_front()
            } else {
                None
            }
        };

        if let ChatTerminalOutcome::Error { message, .. } = &outcome {
            super::super::session::show_lx_hint(
                state,
                pane,
                InputHintLevel::Error,
                message.clone(),
            );
        }

        if let Some(queued_msg) = next_queued {
            let agent_id = state
                .pane_anywhere(pane)
                .map(|p| resolved_agent_id(state, &p.lx))
                .unwrap_or_else(|| "main".to_string());
            let generation = super::super::loading::next_generation(state, pane);
            send_to_bound_session(
                state,
                pane,
                session_key.to_string(),
                agent_id,
                queued_msg.text,
                queued_msg.attachments,
                None,
                generation,
                false,
            );
        } else if matches!(outcome, ChatTerminalOutcome::Final) {
            let agent_id = state
                .pane_anywhere(pane)
                .map(|p| resolved_agent_id(state, &p.lx))
                .unwrap_or_else(|| "main".to_string());
            state.effects.push(Effect::OpenClawLoadHistory {
                pane,
                session_key: session_key.to_string(),
                agent_id: Some(agent_id),
                silent: true,
            });
        } else if !matches!(outcome, ChatTerminalOutcome::Final)
            && state
                .pane_anywhere(pane)
                .is_some_and(|p| !p.lx.openclaw.queued.is_empty())
        {
            show_openclaw_toast(
                state,
                pane,
                ToastKind::Warning,
                text::OPENCLAW_QUEUE_PAUSED_ERROR,
            );
        }

        crate::app::update::chat::refresh_lx_status(state, pane);
        changed = true;
    }
    changed
}

fn on_session_changed(
    state: &mut AppState,
    session_key: &str,
    row: Option<crate::openclaw::OpenClawSessionRow>,
    deleted: bool,
) -> bool {
    if deleted {
        state.openclaw.sessions.retain(|s| s.key != session_key);
        state.openclaw.unread_sessions.remove(session_key);
        for pane in panes_for_session(state, session_key) {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.chat.reset_session_view();
                target.lx.openclaw.reset_session();
                target.lx.chat.request = RequestState::Idle;
                target.lx.chat.status.streaming = false;
                target.lx.ask = None;
                target.lx.approvals.clear();
                target.lx.compact.reset();
                target.lx.clear_rewind();
            }
            crate::app::update::chat::refresh_lx_status(state, pane);
        }
        return true;
    }
    if let Some(new_row) = row {
        let explicit_label = new_row
            .label
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string);
        let fallback_title = new_row
            .derived_title
            .as_deref()
            .and_then(clamp_openclaw_title);
        if let Some(existing) = state
            .openclaw
            .sessions
            .iter_mut()
            .find(|s| s.key == session_key)
        {
            *existing = new_row;
        } else {
            state.openclaw.sessions.insert(0, new_row);
        }
        for pane in panes_for_session(state, session_key) {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                if let Some(ref label) = explicit_label {
                    target.lx.chat.set_session_title(Some(label.clone()));
                } else if target.lx.chat.session_title.is_none()
                    && let Some(ref title) = fallback_title
                {
                    target.lx.chat.set_session_title(Some(title.clone()));
                }
            }
        }
    }
    refresh_all_automation_statuses(state);
    true
}

fn on_session_operation(
    state: &mut AppState,
    session_key: &str,
    operation: &str,
    phase: &str,
) -> bool {
    if operation != "compact" {
        return false;
    }
    let panes = panes_for_session(state, session_key);
    if panes.is_empty() {
        return false;
    }
    for pane in panes {
        let agent_id = state
            .pane_anywhere(pane)
            .map(|p| resolved_agent_id(state, &p.lx));
        if let Some(target) = state.pane_mut_anywhere(pane) {
            if phase == "start" {
                target
                    .lx
                    .compact
                    .start(format!("oc-compact-{session_key}"), crate::db::now_ms());
            } else {
                target.lx.compact.finish();
                state.effects.push(Effect::OpenClawLoadHistory {
                    pane,
                    session_key: session_key.to_string(),
                    agent_id,
                    silent: false,
                });
            }
        }
    }
    true
}

fn to_db_usage(u: OpenClawUsage) -> crate::db::chat::Usage {
    crate::db::chat::Usage {
        input: (u.input_tokens > 0).then_some(i64::try_from(u.input_tokens).unwrap_or(i64::MAX)),
        output: (u.output_tokens > 0).then_some(i64::try_from(u.output_tokens).unwrap_or(i64::MAX)),
        cache_read: (u.cache_read_tokens > 0)
            .then_some(i64::try_from(u.cache_read_tokens).unwrap_or(i64::MAX)),
        cache_write: None,
        reasoning: None,
    }
}

pub(super) fn refresh_all_automation_statuses(state: &mut AppState) {
    for pane in state.all_pane_ids() {
        if state
            .pane_anywhere(pane)
            .is_some_and(|p| p.lx.entry == LxEntry::Automation)
        {
            crate::app::update::chat::refresh_lx_status(state, pane);
        }
    }
}

fn sync_all_automation_mentions(state: &mut AppState) {
    for pane in state.all_pane_ids() {
        if state
            .pane_anywhere(pane)
            .is_some_and(|p| p.lx.entry == LxEntry::Automation)
        {
            sync_openclaw_mention_for_pane(state, pane);
        }
    }
}

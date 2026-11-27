//! OpenClaw 会话历史分页投影、`inFlightRun` 恢复与静默 `entry_id` 回填（从 `session.rs` 拆分）。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, LxEntry, OpenClawMsgRef,
    PlanSnapshotView, PlanStepView, RequestKey, RequestState, ToolCallView, ToolStatus,
    format_openclaw_session_id,
};
use crate::chat::events::PartKind;
use crate::db::chat::{MessageAttachmentKind, MessageAttachmentMeta};
use crate::openclaw::OpenClawHistoryPage;
use crate::tiling::PaneId;

use super::session::extract_agent_id_from_session_key;
use super::{
    clamp_openclaw_title, format_openclaw_model_label, parse_openclaw_session_in_state,
    resolved_agent_id,
};

/// 将 Gateway `chat.history` 分页投影为 `LxChat.messages` 与 `message_meta`，并恢复 `inFlightRun`。
///
/// `silent = true` 时仅后台回填已有消息的 Gateway `entry_id` 与上下文用量，不重置消息视图或滚动位置。
pub fn on_openclaw_history_loaded(
    state: &mut AppState,
    gateway_id: &str,
    pane: PaneId,
    page: &OpenClawHistoryPage,
    silent: bool,
) -> bool {
    let session_id = format_openclaw_session_id(gateway_id, &page.session_key);
    if silent {
        let matches_bound = state.pane_anywhere(pane).is_some_and(|p| {
            p.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                || p.lx
                    .chat
                    .session_id
                    .as_deref()
                    .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                    .is_some_and(|(gw, key)| gw == gateway_id && key == page.session_key)
        });
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if target.lx.entry != LxEntry::Automation
            || target.lx.chat.request.is_busy()
            || !matches_bound
        {
            return false;
        }
        target.lx.openclaw.history_has_more = page.has_more;
        if let Some(tokens) = page.context_tokens {
            target.lx.openclaw.context_tokens = Some(tokens);
            target.lx.chat.context_tokens = Some(tokens);
        }
        if let Some(window) = page.context_window {
            target.lx.openclaw.context_window = Some(window);
        }
        hydrate_silent_message_meta(&mut target.lx, page);
        super::super::loading::refresh_lx_status(state, pane);
        return true;
    }

    let gw_rt = state.openclaw.gateway(gateway_id);
    let session_row = gw_rt.and_then(|gw| gw.sessions.iter().find(|s| s.key == page.session_key));
    let session_agent_id = session_row
        .and_then(|s| {
            s.agent_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        })
        .or_else(|| extract_agent_id_from_session_key(&page.session_key));
    let pending_agent_id = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.openclaw.pending_load_agent_id.clone());
    let resolved_target_agent = session_agent_id.or(pending_agent_id);
    let session_title = session_row
        .and_then(|s| {
            s.label
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            page.messages
                .iter()
                .find(|m| m.role == "user")
                .and_then(|m| clamp_openclaw_title(&m.text))
        })
        .or_else(|| {
            session_row.and_then(|s| s.derived_title.as_deref().and_then(clamp_openclaw_title))
        });

    let pane_agent_id = resolved_target_agent.clone().unwrap_or_else(|| {
        state
            .pane_anywhere(pane)
            .filter(|p| super::resolved_gateway_id(state, &p.lx) == gateway_id)
            .map(|p| resolved_agent_id(state, &p.lx))
            .unwrap_or_else(|| {
                state
                    .openclaw
                    .default_agent_id_for(gateway_id, &state.openclaw_config)
            })
    });
    let agent_model = gw_rt
        .and_then(|gw| gw.agents.iter().find(|a| a.id == pane_agent_id))
        .and_then(|a| a.model.clone());
    let prev_session_id = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone());
    let switching_session = prev_session_id.as_deref() != Some(session_id.as_str())
        && prev_session_id
            .as_deref()
            .and_then(|sid| parse_openclaw_session_in_state(state, sid))
            != Some((gateway_id.to_string(), page.session_key.as_str()));
    let pane_model_override = page.model.clone().or_else(|| {
        (!switching_session)
            .then(|| {
                state
                    .pane_anywhere(pane)
                    .and_then(|p| p.lx.openclaw.model_override.clone())
            })
            .flatten()
    });
    let fallback_model = pane_model_override.or(agent_model);
    let inferred_agent = crate::openclaw::infer_agent_from_session_key(&page.session_key);
    let msg_model_labels: Vec<Option<String>> = page
        .messages
        .iter()
        .map(|item| {
            if item.role == "user" {
                return None;
            }
            let msg_agent = item
                .agent_id
                .as_deref()
                .or(inferred_agent.as_deref())
                .unwrap_or(&pane_agent_id);
            let msg_model = item.model.as_deref().or(fallback_model.as_deref());
            format_openclaw_model_label(
                state,
                gateway_id,
                msg_agent,
                item.provider.as_deref(),
                msg_model,
            )
        })
        .collect();
    let in_flight_agent = inferred_agent.as_deref().unwrap_or(&pane_agent_id);
    let in_flight_model_label = format_openclaw_model_label(
        state,
        gateway_id,
        in_flight_agent,
        None,
        fallback_model.as_deref(),
    );

    let mut target_changed = false;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.openclaw.pending_load_gateway_id = None;
    target.lx.openclaw.pending_load_session_key = None;
    target.lx.openclaw.pending_load_agent_id = None;
    target.lx.openclaw.pending_load_fallback_create = false;
    target.lx.openclaw.history_has_more = page.has_more;
    if target.lx.openclaw.selected_gateway != gateway_id {
        target.lx.openclaw.selected_gateway = gateway_id.to_string();
        target_changed = true;
    }
    if let Some(agent_id) = resolved_target_agent
        && target.lx.openclaw.selected_agent != agent_id
    {
        target.lx.openclaw.selected_agent = agent_id;
        target_changed = true;
    }
    target.lx.chat.loading_session = false;
    target.lx.chat.session_id = Some(session_id.clone());
    if switching_session {
        target.lx.chat.session_title = None;
        target.lx.chat.session_title_palette = 0;
        target.lx.openclaw.model_override = page.model.clone();
        target.lx.openclaw.queued.clear();
        target.lx.chat.pending_steers.clear();
        target.lx.openclaw.pending_approval_map.clear();
        target.lx.openclaw.pending_question_id = None;
        target.lx.approvals.clear();
        target.lx.ask = None;
        target.lx.compact.reset();
        target.lx.clear_rewind();
        target.lx.openclaw.active_run_id = None;
        target.lx.openclaw.pending_create_session = false;
        target.lx.openclaw.pending_create_attempt_id = None;
        target.lx.openclaw.pending_create_prompt = None;
        target.lx.openclaw.pending_rewind_refill = None;
        target.lx.openclaw.pending_delete_refill = None;
        target.lx.openclaw.pending_fork_refill = None;
        target.lx.openclaw.last_seq = 0;
        target.lx.openclaw.phase_status = None;
        target.lx.chat.turn_started_at_ms = None;
        target.lx.chat.turn_elapsed_ms = None;
        target.lx.chat.reset_loading_display();
        target.lx.chat.stop_armed_at = None;
        target.lx.chat.main_stopped = false;
    } else if let Some(ref m) = page.model {
        target.lx.openclaw.model_override = Some(m.clone());
    }
    if let Some(title) = session_title {
        target.lx.chat.set_session_title(Some(title));
    }
    target.lx.openclaw.message_meta.clear();
    target.lx.chat.messages.clear();
    target.lx.chat.message_times.clear();
    target.lx.chat.plan = None;
    target.lx.openclaw.context_tokens = page.context_tokens;
    target.lx.openclaw.context_window = page.context_window;
    target.lx.chat.context_tokens = page.context_tokens;

    let mut turn_index: i64 = 0;

    for (idx, item) in page.messages.iter().enumerate() {
        let sequence = i64::try_from(idx + 1).unwrap_or(1);
        if item.role == "user" && idx > 0 {
            turn_index = turn_index.saturating_add(1);
        }
        let msg_id = if item.id.is_empty() {
            format!("{session_id}-m-{}", idx + 1)
        } else {
            item.id.clone()
        };
        if let Some(entry_id) = item.entry_id.clone() {
            target.lx.openclaw.message_meta.insert(
                msg_id.clone(),
                OpenClawMsgRef {
                    entry_id,
                    seq: item.seq,
                },
            );
        }
        if let Some(ts) = item.timestamp_ms {
            target.lx.chat.set_message_time(&msg_id, ts);
        }

        let mut steps = Vec::new();
        if let Some(thinking) = item.thinking.as_deref()
            && !thinking.is_empty()
        {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            steps.push(AssistantStepView::Part {
                position: pos,
                part: ChatPartView {
                    kind: PartKind::Reasoning,
                    content: thinking.to_string(),
                    provider_metadata_json: None,
                    // 重载历史不含起止耗时，置空以避免拼出假 `0ms`
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: Some(item.timestamp_ms.unwrap_or(1)),
                },
            });
        }
        for tool in &item.tools {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            let args_json = tool.args_json.clone().unwrap_or_else(|| "{}".to_string());
            let mut call = ToolCallView::new(&tool.call_id, &tool.name, pos);
            let _ = call.accept_arguments(args_json);
            let status = if tool.is_error {
                ToolStatus::Failed
            } else {
                ToolStatus::Completed
            };
            call.settle(
                status,
                tool.is_error.then(|| {
                    tool.result_text
                        .clone()
                        .unwrap_or_else(|| "Tool failed".into())
                }),
            );
            call.result_json = tool.result_text.clone();
            call.model_output = tool.result_text.clone();
            steps.push(AssistantStepView::Tool {
                position: pos,
                call,
            });
        }
        if !item.text.is_empty() || steps.is_empty() {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            steps.push(AssistantStepView::Part {
                position: pos,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: item.text.clone(),
                    provider_metadata_json: None,
                    started_at_ms: item.timestamp_ms,
                    ended_at_ms: item.timestamp_ms,
                    completed_at_ms: Some(item.timestamp_ms.unwrap_or(1)),
                },
            });
        }

        let attachments = item
            .attachments
            .iter()
            .enumerate()
            .map(|(att_idx, att)| {
                let kind = if att.kind == "image" {
                    MessageAttachmentKind::Image
                } else {
                    MessageAttachmentKind::File
                };
                MessageAttachmentMeta {
                    id: format!("{msg_id}-att-{att_idx}"),
                    position: i64::try_from(att_idx).unwrap_or(0),
                    kind,
                    label: att.file_name.clone().unwrap_or_else(|| att.url.clone()),
                    marker_start: None,
                    marker_end: None,
                    source_path: Some(att.url.clone()),
                    mime: att.mime_type.clone(),
                    width: None,
                    height: None,
                }
            })
            .collect();

        let (input_tokens, output_tokens, cache_read_tokens, turn_output_tokens) = if item.role
            != "user"
            && let Some(u) = item.usage
        {
            let inp = i64::try_from(u.input_tokens).ok().filter(|&n| n > 0);
            let out = i64::try_from(u.output_tokens).ok().filter(|&n| n > 0);
            let cache = i64::try_from(u.cache_read_tokens).ok().filter(|&n| n > 0);
            (inp, out, cache, out)
        } else {
            (None, None, None, None)
        };
        let duration_ms = (item.role != "user")
            .then_some(item.duration_ms.filter(|&ms| ms > 0))
            .flatten();

        target.lx.chat.messages.push(ChatMessageView {
            sequence,
            id: msg_id,
            kind: "chat".into(),
            role: item.role.clone(),
            status: "complete".into(),
            turn_index,
            shell: None,
            steps,
            model_label: msg_model_labels.get(idx).cloned().flatten(),
            error_code: None,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            turn_output_tokens,
            decode_ms: None,
            duration_ms,
            reports: Vec::new(),
            attachments,
            turn_context: None,
        });
    }

    if let Some(in_flight) = &page.in_flight_run {
        let generation = target.lx.chat.generation_counter.wrapping_add(1).max(1);
        target.lx.chat.generation_counter = generation;
        let next_seq = target.lx.chat.messages.last().map_or(1, |m| m.sequence + 1);
        let assistant_id = format!("{session_id}-a-{generation}");
        let now_ms = crate::db::now_ms();
        let mut steps = Vec::new();
        if let Some(thinking) = in_flight.thinking.as_deref()
            && !thinking.is_empty()
        {
            steps.push(AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Reasoning,
                    content: thinking.to_string(),
                    provider_metadata_json: None,
                    started_at_ms: Some(now_ms),
                    ended_at_ms: Some(now_ms),
                    completed_at_ms: None,
                },
            });
        }
        if !in_flight.text.is_empty() {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            steps.push(AssistantStepView::Part {
                position: pos,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: in_flight.text.clone(),
                    provider_metadata_json: None,
                    started_at_ms: Some(now_ms),
                    ended_at_ms: Some(now_ms),
                    completed_at_ms: None,
                },
            });
        }
        target.lx.chat.messages.push(ChatMessageView {
            sequence: next_seq,
            id: assistant_id.clone(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: turn_index.saturating_add(1),
            shell: None,
            steps,
            model_label: in_flight_model_label,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
        target.lx.openclaw.active_run_id = Some(in_flight.run_id.clone());
        target.lx.openclaw.phase_status = in_flight.status.clone();
        if !in_flight.plan_steps.is_empty() {
            target.lx.chat.plan = Some(PlanSnapshotView {
                revision: 1,
                explanation: in_flight.plan_explanation.clone(),
                steps: in_flight
                    .plan_steps
                    .iter()
                    .map(|(s, st)| {
                        let view = match st.trim().to_ascii_lowercase().as_str() {
                            "completed" | "done" => PlanStepView::Completed,
                            "in_progress" | "running" | "active" => PlanStepView::InProgress,
                            _ => PlanStepView::Pending,
                        };
                        (s.clone(), view)
                    })
                    .collect(),
            });
        }
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: session_id,
                generation,
            },
            assistant_id,
        };
        target.lx.chat.status.streaming = true;
    } else {
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.status.streaming = false;
        target.lx.chat.clear_turn_loading_state();
        target.lx.openclaw.active_run_id = None;
        target.lx.openclaw.phase_status = None;
    }

    target.lx.chat.follow_bottom = true;
    if let Some(gw) = state.openclaw.gateway_mut(gateway_id) {
        gw.unread_sessions.remove(&page.session_key);
    }
    if target_changed {
        super::sync_openclaw_mention_for_pane(state, pane);
        if state.openclaw.is_connected_for(gateway_id) {
            let new_agent = state
                .pane_anywhere(pane)
                .map(|p| p.lx.openclaw.selected_agent.clone())
                .filter(|s| !s.is_empty());
            if new_agent.is_some() {
                state.effects.push(Effect::OpenClawRefreshMentionCatalog {
                    gateway_id: gateway_id.to_string(),
                    agent_id: new_agent,
                });
            }
        }
    }
    crate::app::update::clear_lx_selection_for(state, pane);
    super::super::loading::refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// 静默回填：将 Gateway 历史消息的 `entry_id` / `seq` 映射到本地实时消息上，不触碰消息视图与滚动位置。
fn hydrate_silent_message_meta(lx: &mut crate::app::state::Lx, page: &OpenClawHistoryPage) {
    let mut remote_matched = vec![false; page.messages.len()];
    let mut local_matched = vec![false; lx.chat.messages.len()];

    for (l_idx, msg) in lx.chat.messages.iter().enumerate() {
        if msg.is_user_shell() {
            continue;
        }
        if let Some((r_idx, item)) = page
            .messages
            .iter()
            .enumerate()
            .find(|(_, item)| !item.id.is_empty() && item.id == msg.id)
        {
            remote_matched[r_idx] = true;
            local_matched[l_idx] = true;
            if let Some(entry_id) = item.entry_id.clone() {
                lx.openclaw.message_meta.insert(
                    msg.id.clone(),
                    OpenClawMsgRef {
                        entry_id,
                        seq: item.seq,
                    },
                );
            }
        }
    }

    let mut r_cursor = page.messages.len();
    for l_idx in (0..lx.chat.messages.len()).rev() {
        if local_matched[l_idx] {
            continue;
        }
        let msg = &lx.chat.messages[l_idx];
        if msg.is_user_shell() || (msg.role != "user" && msg.role != "assistant") {
            continue;
        }
        let mut found = None;
        for r_idx in (0..r_cursor).rev() {
            if !remote_matched[r_idx] && page.messages[r_idx].role == msg.role {
                found = Some(r_idx);
                break;
            }
        }
        if let Some(r_idx) = found {
            remote_matched[r_idx] = true;
            r_cursor = r_idx;
            if let Some(entry_id) = page.messages[r_idx].entry_id.clone() {
                lx.openclaw.message_meta.insert(
                    msg.id.clone(),
                    OpenClawMsgRef {
                        entry_id,
                        seq: page.messages[r_idx].seq,
                    },
                );
            }
        }
    }
}

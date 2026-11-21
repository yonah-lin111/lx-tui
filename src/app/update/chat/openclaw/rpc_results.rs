//! OpenClaw Gateway RPC 回执处理（多主机按 `gateway_id` 路由与聚合）。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, HistoryEntry, LxEntry, PanelWindow, RequestState, SlashPanel,
    format_openclaw_session_id,
};
use crate::app::toast::ToastKind;
use crate::openclaw::OpenClawRpcResult;
use crate::tiling::PaneId;
use crate::ui::text;

use super::events::{panes_for_session, refresh_all_automation_statuses};
use super::history::on_openclaw_history_loaded;
use super::{
    clamp_openclaw_title, format_openclaw_history_title, parse_openclaw_session_in_state,
    resolved_agent_id, resolved_gateway_id, send_to_bound_session, show_openclaw_toast,
    sync_openclaw_mention_for_pane,
};

pub(super) fn on_rpc_result(
    state: &mut AppState,
    gateway_id: &str,
    result: OpenClawRpcResult,
) -> bool {
    match result {
        OpenClawRpcResult::SessionCreated { pane, key, session } => {
            if let Some(row) = session.clone() {
                let gw = state.openclaw.ensure_gateway(gateway_id);
                gw.sessions.retain(|s| s.key != row.key);
                gw.sessions.insert(0, row);
            }
            let target_pane = match pane {
                Some(p) => state
                    .pane_anywhere(p)
                    .is_some_and(|t| {
                        t.lx.entry == LxEntry::Automation
                            && t.lx.openclaw.pending_create_session
                            && resolved_gateway_id(state, &t.lx) == gateway_id
                    })
                    .then_some(p),
                None => state.all_pane_ids().into_iter().find(|p| {
                    state.pane_anywhere(*p).is_some_and(|t| {
                        t.lx.entry == LxEntry::Automation
                            && resolved_gateway_id(state, &t.lx) == gateway_id
                            && (t.lx.openclaw.pending_create_prompt.is_some()
                                || t.lx.openclaw.pending_create_session)
                    })
                }),
            };
            let Some(pane) = target_pane else {
                return session.is_some();
            };
            let title = session.as_ref().and_then(|s| {
                s.label
                    .as_deref()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .or_else(|| s.derived_title.as_deref().and_then(clamp_openclaw_title))
            });
            let agent_id = state
                .pane_anywhere(pane)
                .map(|p| resolved_agent_id(state, &p.lx))
                .unwrap_or_else(|| {
                    state
                        .openclaw
                        .default_agent_id_for(gateway_id, &state.openclaw_config)
                });
            let pending_prompt = state.pane_mut_anywhere(pane).and_then(|target| {
                target.lx.openclaw.pending_create_session = false;
                target.lx.openclaw.selected_gateway = gateway_id.to_string();
                target.lx.chat.loading_session = false;
                target.lx.chat.session_id = Some(format_openclaw_session_id(gateway_id, &key));
                if let Some(t) = title {
                    target.lx.chat.set_session_title(Some(t));
                }
                target.lx.openclaw.pending_create_prompt.take()
            });
            if let Some((draft, attachment_paths)) = pending_prompt {
                let should_clear = state
                    .pane_anywhere(pane)
                    .is_some_and(|p| p.lx.input.trim() == draft.trim());
                let generation = super::super::loading::next_generation(state, pane);
                send_to_bound_session(
                    state,
                    pane,
                    gateway_id.to_string(),
                    key,
                    agent_id,
                    draft,
                    attachment_paths,
                    None,
                    generation,
                    should_clear,
                );
            } else {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                }
                crate::app::update::chat::refresh_lx_status(state, pane);
            }
            true
        }
        OpenClawRpcResult::SessionsListed { pane, sessions } => {
            state.openclaw.ensure_gateway(gateway_id).sessions = sessions.clone();
            let default_agent = state
                .openclaw
                .default_agent_id_for(gateway_id, &state.openclaw_config);
            let new_entries: Vec<HistoryEntry> = sessions
                .iter()
                .map(|row| {
                    let agent_id = row
                        .agent_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| super::session::extract_agent_id_from_session_key(&row.key))
                        .unwrap_or_else(|| default_agent.clone());
                    let raw_title = row
                        .label
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| row.derived_title.as_deref().and_then(clamp_openclaw_title))
                        .or_else(|| row.last_message.as_deref().and_then(clamp_openclaw_title))
                        .unwrap_or_else(|| row.key.clone());
                    let title =
                        format_openclaw_history_title(state, gateway_id, &agent_id, &raw_title);
                    HistoryEntry {
                        session_id: format_openclaw_session_id(gateway_id, &row.key),
                        title,
                        status: if row.has_active_run {
                            "active".to_string()
                        } else {
                            "idle".to_string()
                        },
                        updated_at_ms: row.updated_at_ms.unwrap_or(0),
                    }
                })
                .collect();

            if let Some(origin) = pane {
                if state
                    .pane_anywhere(origin)
                    .is_some_and(|p| p.lx.entry == LxEntry::Automation)
                {
                    merge_history_listed(state, origin, gateway_id, &new_entries);
                }
                for other in state.all_pane_ids() {
                    if other == origin {
                        continue;
                    }
                    if state.pane_anywhere(other).is_some_and(|p| {
                        p.lx.entry == LxEntry::Automation
                            && matches!(p.lx.slash, Some(SlashPanel::History(_)))
                    }) {
                        merge_history_listed(state, other, gateway_id, &new_entries);
                    }
                }
            } else {
                for other in state.all_pane_ids() {
                    if state.pane_anywhere(other).is_some_and(|p| {
                        p.lx.entry == LxEntry::Automation
                            && matches!(p.lx.slash, Some(SlashPanel::History(_)))
                    }) {
                        merge_history_listed(state, other, gateway_id, &new_entries);
                    }
                }
            }
            true
        }
        OpenClawRpcResult::HistoryLoaded { pane, silent, page } => {
            let expected = format_openclaw_session_id(gateway_id, &page.session_key);
            let mut changed = false;
            if let Some(origin) = pane {
                let origin_matches = state.pane_anywhere(origin).is_some_and(|p| {
                    if p.lx.entry != LxEntry::Automation {
                        return false;
                    }
                    let same_session = p.lx.chat.session_id.as_deref() == Some(expected.as_str())
                        || p.lx
                            .chat
                            .session_id
                            .as_deref()
                            .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                            == Some((gateway_id.to_string(), page.session_key.as_str()));
                    if silent {
                        same_session && p.lx.openclaw.pending_load_session_key.is_none()
                    } else {
                        let pending_gw_ok =
                            p.lx.openclaw
                                .pending_load_gateway_id
                                .as_deref()
                                .is_none_or(|gw| gw == gateway_id);
                        (pending_gw_ok
                            && p.lx.openclaw.pending_load_session_key.as_deref()
                                == Some(page.session_key.as_str()))
                            || (p.lx.openclaw.pending_load_session_key.is_none()
                                && ((p.lx.chat.loading_session
                                    && resolved_gateway_id(state, &p.lx) == gateway_id)
                                    || same_session))
                    }
                });
                if origin_matches {
                    changed |= on_openclaw_history_loaded(state, gateway_id, origin, &page, silent);
                }
                for other in state.all_pane_ids() {
                    if other == origin {
                        continue;
                    }
                    let same_session = state.pane_anywhere(other).is_some_and(|p| {
                        p.lx.entry == LxEntry::Automation
                            && (p.lx.chat.session_id.as_deref() == Some(expected.as_str())
                                || p.lx
                                    .chat
                                    .session_id
                                    .as_deref()
                                    .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                                    == Some((gateway_id.to_string(), page.session_key.as_str())))
                            && !p.lx.chat.loading_session
                            && p.lx.openclaw.pending_load_session_key.is_none()
                    });
                    if same_session {
                        changed |=
                            on_openclaw_history_loaded(state, gateway_id, other, &page, silent);
                    }
                }
            } else {
                for other in state.all_pane_ids() {
                    let matches = state.pane_anywhere(other).is_some_and(|p| {
                        if p.lx.entry != LxEntry::Automation {
                            return false;
                        }
                        let same_session = p.lx.chat.session_id.as_deref()
                            == Some(expected.as_str())
                            || p.lx
                                .chat
                                .session_id
                                .as_deref()
                                .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                                == Some((gateway_id.to_string(), page.session_key.as_str()));
                        if silent {
                            same_session && p.lx.openclaw.pending_load_session_key.is_none()
                        } else {
                            let pending_gw_ok =
                                p.lx.openclaw
                                    .pending_load_gateway_id
                                    .as_deref()
                                    .is_none_or(|gw| gw == gateway_id);
                            (pending_gw_ok
                                && p.lx.openclaw.pending_load_session_key.as_deref()
                                    == Some(page.session_key.as_str()))
                                || (p.lx.openclaw.pending_load_session_key.is_none()
                                    && same_session)
                        }
                    });
                    if matches {
                        changed |=
                            on_openclaw_history_loaded(state, gateway_id, other, &page, silent);
                    }
                }
            }
            changed
        }
        OpenClawRpcResult::SessionPatched { key, label, model } => {
            if let Some(row) = state
                .openclaw
                .ensure_gateway(gateway_id)
                .sessions
                .iter_mut()
                .find(|s| s.key == key)
            {
                if let Some(ref l) = label {
                    row.label = Some(l.clone());
                }
                if let Some(ref m) = model {
                    row.model = Some(m.clone());
                }
            }
            let session_id = format_openclaw_session_id(gateway_id, &key);
            for pane in state.all_pane_ids() {
                if let Some(ref l) = label {
                    crate::app::update::on_session_renamed(state, pane, &session_id, l);
                }
                if let Some(ref m) = model
                    && let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                {
                    target.lx.openclaw.model_override = Some(m.clone());
                }
                crate::app::update::chat::refresh_lx_status(state, pane);
            }
            true
        }
        OpenClawRpcResult::SessionDeleted { key } => {
            let gw = state.openclaw.ensure_gateway(gateway_id);
            gw.sessions.retain(|s| s.key != key);
            gw.unread_sessions.remove(&key);
            let session_id = format_openclaw_session_id(gateway_id, &key);
            for pane in state.all_pane_ids() {
                crate::app::update::on_session_removed(state, pane, &session_id);
                let is_bound = state.pane_anywhere(pane).is_some_and(|p| {
                    p.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                        || p.lx
                            .chat
                            .session_id
                            .as_deref()
                            .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                            == Some((gateway_id.to_string(), key.as_str()))
                });
                let rewound = if is_bound && let Some(target) = state.pane_mut_anywhere(pane) {
                    let refill = target
                        .lx
                        .openclaw
                        .pending_delete_refill
                        .take()
                        .filter(|(k, _)| k == &key)
                        .map(|(_, text)| text);
                    target.lx.chat.reset_session_view();
                    target.lx.openclaw.reset_session();
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                    target.lx.ask = None;
                    target.lx.approvals.clear();
                    target.lx.compact.reset();
                    target.lx.clear_rewind();
                    if let Some(refill_text) = refill {
                        target.lx.replace_input(&refill_text);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if rewound {
                    show_openclaw_toast(
                        state,
                        pane,
                        ToastKind::Default,
                        text::OPENCLAW_SESSION_REWOUND,
                    );
                }
                crate::app::update::chat::refresh_lx_status(state, pane);
            }
            true
        }
        OpenClawRpcResult::SessionReset { key } => {
            for pane in panes_for_session(state, gateway_id, &key) {
                let agent_id = state
                    .pane_anywhere(pane)
                    .map(|p| resolved_agent_id(state, &p.lx));
                let mut rewound = false;
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.messages.clear();
                    target.lx.chat.message_times.clear();
                    target.lx.chat.plan = None;
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                    target.lx.chat.context_tokens = None;
                    target.lx.chat.stop_armed_at = None;
                    target.lx.chat.turn_started_at_ms = None;
                    target.lx.chat.turn_elapsed_ms = None;
                    target.lx.chat.loading_session = true;
                    target.lx.openclaw.active_run_id = None;
                    target.lx.openclaw.phase_status = None;
                    target.lx.openclaw.message_meta.clear();
                    target.lx.openclaw.history_has_more = false;
                    target.lx.openclaw.context_tokens = None;
                    target.lx.openclaw.queued.clear();
                    target.lx.openclaw.pending_approval_map.clear();
                    target.lx.openclaw.pending_question_id = None;
                    target.lx.approvals.clear();
                    target.lx.ask = None;
                    target.lx.compact.reset();
                    target.lx.clear_rewind();
                    if target
                        .lx
                        .openclaw
                        .pending_rewind_refill
                        .as_ref()
                        .is_some_and(|(k, _)| k == &key)
                        && let Some((_, refill)) = target.lx.openclaw.pending_rewind_refill.take()
                    {
                        target.lx.replace_input(&refill);
                        rewound = true;
                    }
                }
                show_openclaw_toast(
                    state,
                    pane,
                    ToastKind::Default,
                    if rewound {
                        text::OPENCLAW_SESSION_REWOUND
                    } else {
                        text::OPENCLAW_SESSION_RESET
                    },
                );
                crate::app::update::chat::refresh_lx_status(state, pane);
                state.effects.push(Effect::OpenClawLoadHistory {
                    gateway_id: gateway_id.to_string(),
                    pane,
                    session_key: key.clone(),
                    agent_id,
                    silent: false,
                    fallback_new_session_on_missing: false,
                });
            }
            true
        }
        OpenClawRpcResult::SessionCompacted { key } => {
            for pane in panes_for_session(state, gateway_id, &key) {
                let agent_id = state
                    .pane_anywhere(pane)
                    .map(|p| resolved_agent_id(state, &p.lx));
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.compact.finish();
                    target.lx.chat.loading_session = true;
                }
                show_openclaw_toast(state, pane, ToastKind::Default, text::OPENCLAW_COMPACT_DONE);
                state.effects.push(Effect::OpenClawLoadHistory {
                    gateway_id: gateway_id.to_string(),
                    pane,
                    session_key: key.clone(),
                    agent_id,
                    silent: false,
                    fallback_new_session_on_missing: false,
                });
            }
            true
        }
        OpenClawRpcResult::SessionRewound { key, entry_id: _ } => {
            for pane in panes_for_session(state, gateway_id, &key) {
                let agent_id = state
                    .pane_anywhere(pane)
                    .map(|p| resolved_agent_id(state, &p.lx));
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.clear_rewind();
                    target.lx.slash = None;
                    target.lx.chat.loading_session = true;
                    if let Some((_, refill)) = target.lx.openclaw.pending_rewind_refill.take() {
                        target.lx.replace_input(&refill);
                    }
                }
                show_openclaw_toast(
                    state,
                    pane,
                    ToastKind::Default,
                    text::OPENCLAW_SESSION_REWOUND,
                );
                state.effects.push(Effect::OpenClawLoadHistory {
                    gateway_id: gateway_id.to_string(),
                    pane,
                    session_key: key.clone(),
                    agent_id,
                    silent: false,
                    fallback_new_session_on_missing: false,
                });
            }
            true
        }
        OpenClawRpcResult::SessionForked {
            pane,
            source_key,
            new_key,
        } => {
            let target_pane = pane
                .filter(|p| {
                    state.pane_anywhere(*p).is_some_and(|t| {
                        t.lx.entry == LxEntry::Automation
                            && resolved_gateway_id(state, &t.lx) == gateway_id
                    })
                })
                .or_else(|| {
                    state.all_pane_ids().into_iter().find(|p| {
                        state.pane_anywhere(*p).is_some_and(|t| {
                            t.lx.entry == LxEntry::Automation
                                && resolved_gateway_id(state, &t.lx) == gateway_id
                                && t.lx
                                    .openclaw
                                    .pending_fork_refill
                                    .as_ref()
                                    .is_some_and(|(src, _)| src == &source_key)
                        })
                    })
                })
                .or_else(|| {
                    panes_for_session(state, gateway_id, &source_key)
                        .into_iter()
                        .next()
                });
            let Some(pane) = target_pane else {
                return false;
            };
            let agent_id = state
                .pane_anywhere(pane)
                .map(|p| resolved_agent_id(state, &p.lx));
            if let Some(target) = state.pane_mut_anywhere(pane) {
                let refill = target
                    .lx
                    .openclaw
                    .pending_fork_refill
                    .take()
                    .and_then(|(_, text)| text);
                target.lx.chat.reset_session_view();
                target.lx.openclaw.reset_session();
                target.lx.chat.request = RequestState::Idle;
                target.lx.chat.status.streaming = false;
                target.lx.chat.session_id = Some(format_openclaw_session_id(gateway_id, &new_key));
                target.lx.chat.loading_session = true;
                if let Some(refill_text) = refill
                    && !refill_text.is_empty()
                {
                    target.lx.replace_input(&refill_text);
                }
            }
            show_openclaw_toast(
                state,
                pane,
                ToastKind::Default,
                text::OPENCLAW_SESSION_FORKED,
            );
            state.effects.push(Effect::OpenClawLoadHistory {
                gateway_id: gateway_id.to_string(),
                pane,
                session_key: new_key,
                agent_id,
                silent: false,
                fallback_new_session_on_missing: false,
            });
            true
        }
        OpenClawRpcResult::SendAccepted {
            session_key,
            run_id,
        } => {
            if let Some(rid) = run_id {
                for pane in panes_for_session(state, gateway_id, &session_key) {
                    if let Some(target) = state.pane_mut_anywhere(pane) {
                        target.lx.openclaw.active_run_id = Some(rid.clone());
                    }
                }
            }
            true
        }
        OpenClawRpcResult::Aborted {
            session_key,
            run_id: _,
        } => {
            for pane in panes_for_session(state, gateway_id, &session_key) {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && matches!(target.lx.chat.request, RequestState::Committing { .. })
                {
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                }
            }
            true
        }
        OpenClawRpcResult::TasksLoaded { tasks } => {
            state.openclaw.ensure_gateway(gateway_id).tasks = tasks;
            super::super::openclaw_tasks::clamp_open_tasks_panels(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawRpcResult::CronJobsLoaded { jobs } => {
            state.openclaw.ensure_gateway(gateway_id).cron_jobs = jobs;
            super::super::openclaw_tasks::clamp_open_tasks_panels(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawRpcResult::CronRunsLoaded { job_id, runs } => {
            state
                .openclaw
                .ensure_gateway(gateway_id)
                .cron_runs
                .insert(job_id, runs);
            true
        }
        OpenClawRpcResult::TaskMutated { .. } | OpenClawRpcResult::CronMutated { .. } => {
            state.effects.push(Effect::OpenClawRefreshTasksAndCron {
                gateway_id: gateway_id.to_string(),
            });
            true
        }
        OpenClawRpcResult::ApprovalResolved { .. } | OpenClawRpcResult::QuestionResolved { .. } => {
            true
        }
        OpenClawRpcResult::RpcFailed {
            pane,
            op,
            session_key,
            message,
        } => on_rpc_failed(state, gateway_id, pane, &op, session_key, message),
    }
}

fn merge_history_listed(
    state: &mut AppState,
    pane: PaneId,
    gateway_id: &str,
    new_entries: &[HistoryEntry],
) {
    let other_entries: Vec<HistoryEntry> = state
        .pane_anywhere(pane)
        .and_then(|p| match p.lx.slash.as_ref() {
            Some(SlashPanel::History(panel)) => Some(
                panel
                    .entries
                    .iter()
                    .filter(|entry| {
                        parse_openclaw_session_in_state(state, &entry.session_id)
                            .is_some_and(|(gw, _)| gw != gateway_id)
                    })
                    .cloned()
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();

    let mut merged = other_entries;
    if merged.is_empty() {
        merged = new_entries.to_vec();
    } else {
        merged.extend(new_entries.iter().cloned());
        merged.sort_by(|left, right| right.updated_at_ms.cmp(&left.updated_at_ms));
    }

    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    target
        .lx
        .openclaw
        .pending_resume_gateways
        .remove(gateway_id);
    let still_loading = !target.lx.openclaw.pending_resume_gateways.is_empty();
    let bound = target.lx.chat.session_id.clone();
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() else {
        return;
    };
    panel.loading = still_loading;
    panel.entries = merged;
    panel.current = bound.as_deref().and_then(|session_id| {
        panel
            .entries
            .iter()
            .position(|entry| entry.session_id == session_id)
    });
    panel.now_ms = crate::db::now_ms();
    let query = panel.filter.clone();
    panel.refilter(&query);
    let active = panel
        .current
        .and_then(|index| panel.filtered.iter().position(|item| *item == index))
        .unwrap_or(0);
    panel.window = PanelWindow::new(active);
}

fn on_rpc_failed(
    state: &mut AppState,
    gateway_id: &str,
    pane: Option<PaneId>,
    op: &str,
    session_key: Option<String>,
    message: String,
) -> bool {
    let targets = if let Some(origin) = pane {
        vec![origin]
    } else if let Some(sk) = session_key.as_deref() {
        let mut matched = panes_for_session(state, gateway_id, sk);
        for candidate in state.all_pane_ids() {
            if !matched.contains(&candidate)
                && state.pane_anywhere(candidate).is_some_and(|p| {
                    p.lx.entry == LxEntry::Automation
                        && p.lx
                            .openclaw
                            .pending_load_gateway_id
                            .as_deref()
                            .is_none_or(|gw| gw == gateway_id)
                        && p.lx.openclaw.pending_load_session_key.as_deref() == Some(sk)
                })
            {
                matched.push(candidate);
            }
        }
        matched
    } else {
        let active = state.active_tab().layout.focus();
        state
            .pane_anywhere(active)
            .filter(|p| {
                p.view == crate::app::state::PaneView::Lx
                    && p.lx.entry == LxEntry::Automation
                    && resolved_gateway_id(state, &p.lx) == gateway_id
            })
            .map(|_| vec![active])
            .unwrap_or_default()
    };

    for pane in targets {
        let is_automation = state
            .pane_anywhere(pane)
            .is_some_and(|p| p.lx.entry == LxEntry::Automation);
        let fallback_agent = if op == "chat.history"
            && is_missing_session_error(&message)
            && state.pane_anywhere(pane).is_some_and(|p| {
                p.lx.openclaw.pending_load_fallback_create
                    && p.lx
                        .openclaw
                        .pending_load_gateway_id
                        .as_deref()
                        .is_none_or(|gw| gw == gateway_id)
            }) {
            Some(
                state
                    .pane_anywhere(pane)
                    .and_then(|p| p.lx.openclaw.pending_load_agent_id.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        state
                            .openclaw
                            .default_agent_id_for(gateway_id, &state.openclaw_config)
                    }),
            )
        } else {
            None
        };

        if let Some(agent_id) = fallback_agent {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.chat.reset_session_view();
                target.lx.openclaw.reset_session();
                target.lx.openclaw.selected_gateway = gateway_id.to_string();
                target.lx.openclaw.selected_agent = agent_id.clone();
                target.lx.chat.loading_session = false;
                target.lx.chat.request = RequestState::Idle;
                target.lx.chat.status.streaming = false;
                target.lx.openclaw.pending_create_session = true;
            }
            sync_openclaw_mention_for_pane(state, pane);
            state.effects.push(Effect::OpenClawCreateSession {
                gateway_id: gateway_id.to_string(),
                pane,
                agent_id,
            });
            show_openclaw_toast(
                state,
                pane,
                ToastKind::Warning,
                text::OPENCLAW_MISSING_SESSION_NEW,
            );
            crate::app::update::chat::refresh_lx_status(state, pane);
            crate::app::update::mark_pane_layout_dirty(state, pane);
            continue;
        }

        if let Some(target) = state.pane_mut_anywhere(pane) {
            if op == "sessions.create" {
                target.lx.openclaw.pending_create_session = false;
                if let Some((draft, _)) = target.lx.openclaw.pending_create_prompt.take()
                    && target.lx.input.trim().is_empty()
                {
                    target.lx.replace_input(&draft);
                }
                target.lx.chat.request = RequestState::Idle;
                target.lx.chat.status.streaming = false;
            } else if op == "chat.send" {
                if let Some(aid) = target.lx.chat.streaming_message().map(|m| m.id.clone())
                    && let Some(msg) = target.lx.chat.messages.iter_mut().find(|m| m.id == aid)
                {
                    msg.status = "failed".into();
                    msg.error_code = Some(message.clone());
                }
                target.lx.chat.request = RequestState::Idle;
                target.lx.chat.status.streaming = false;
            } else if op == "sessions.compact" {
                target.lx.compact.finish();
            } else if op == "sessions.rewind" {
                target.lx.rewind.clear();
                target.lx.openclaw.pending_rewind_refill = None;
            } else if op == "sessions.delete" {
                target.lx.rewind.clear();
                target.lx.openclaw.pending_delete_refill = None;
            } else if op == "sessions.reset" {
                target.lx.rewind.clear();
                target.lx.openclaw.pending_rewind_refill = None;
            } else if op == "sessions.fork" {
                target.lx.openclaw.pending_fork_refill = None;
            } else if op == "chat.history" {
                target.lx.chat.loading_session = false;
                target.lx.openclaw.pending_load_gateway_id = None;
                target.lx.openclaw.pending_load_session_key = None;
                target.lx.openclaw.pending_load_agent_id = None;
                target.lx.openclaw.pending_load_fallback_create = false;
            } else if op == "sessions.list" {
                target
                    .lx
                    .openclaw
                    .pending_resume_gateways
                    .remove(gateway_id);
                if let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() {
                    panel.loading = !target.lx.openclaw.pending_resume_gateways.is_empty();
                }
            }
        }
        if is_automation {
            show_openclaw_toast(state, pane, ToastKind::Danger, message.clone());
        }
        crate::app::update::chat::refresh_lx_status(state, pane);
    }
    true
}

fn is_missing_session_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("not found")
        || lower.contains("unknown session")
        || lower.contains("no such session")
        || lower.contains("does not exist")
        || lower.contains("missing session")
        || lower.contains("session_not_found")
        || lower.contains("enoent")
}

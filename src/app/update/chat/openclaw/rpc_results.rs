//! OpenClaw Gateway RPC 回执与审批/提问事件处理（从 `events.rs` 拆分）。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, ApprovalState, AskState, LxEntry, RequestKey, RequestState, SlashPanel,
    format_openclaw_session_id,
};
use crate::app::toast::ToastKind;
use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
use crate::chat::tools::ask::{AskOption, AskQuestion};
use crate::openclaw::{OpenClawApprovalRequest, OpenClawQuestionRequest, OpenClawRpcResult};
use crate::ui::text;

use super::events::{panes_for_session, refresh_all_automation_statuses};
use super::history::on_openclaw_history_loaded;
use super::{clamp_openclaw_title, resolved_agent_id, send_to_bound_session, show_openclaw_toast};

fn resolve_request_pane(
    state: &AppState,
    session_key: Option<&str>,
) -> Option<crate::tiling::PaneId> {
    if let Some(sk) = session_key.map(str::trim).filter(|s| !s.is_empty()) {
        return panes_for_session(state, sk).into_iter().next();
    }
    let active = state.active_tab().layout.focus();
    state
        .pane_anywhere(active)
        .filter(|p| p.view == crate::app::state::PaneView::Lx && p.lx.entry == LxEntry::Automation)
        .map(|_| active)
}

pub(super) fn on_approval_requested(state: &mut AppState, req: OpenClawApprovalRequest) -> bool {
    let target_pane = resolve_request_pane(state, req.session_key.as_deref());
    let Some(pane) = target_pane else {
        return false;
    };
    let generation = super::super::loading::next_generation(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let session_id = req
        .session_key
        .as_deref()
        .map(format_openclaw_session_id)
        .or_else(|| target.lx.chat.session_id.clone())
        .unwrap_or_else(|| format_openclaw_session_id("main"));
    let call_id = format!("oc-approval-{}", req.id);
    target
        .lx
        .openclaw
        .pending_approval_map
        .insert(call_id.clone(), req.id);
    let approval = ApprovalState::new(
        RequestKey {
            pane,
            session: session_id,
            generation,
        },
        call_id,
        SandboxApprovalRequest {
            kind: SandboxApprovalKind::Rule,
            command: req.command,
            cwd: req.cwd.unwrap_or_default(),
            justification: req.reason.unwrap_or_default(),
            prefix_rule: None,
            additional: None,
            denial_excerpt: None,
            source: req.agent_id,
        },
    );
    target.lx.approvals.push_back(approval);
    true
}

pub(super) fn on_approval_resolved(state: &mut AppState, openclaw_id: &str) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        let matching_keys: Vec<String> = target
            .lx
            .openclaw
            .pending_approval_map
            .iter()
            .filter(|(_, v)| v.as_str() == openclaw_id)
            .map(|(k, _)| k.clone())
            .collect();
        if !matching_keys.is_empty() {
            for k in &matching_keys {
                target.lx.openclaw.pending_approval_map.remove(k);
            }
            target
                .lx
                .approvals
                .retain(|item| !matching_keys.contains(&item.call_id));
            changed = true;
        }
    }
    changed
}

pub(super) fn on_question_requested(state: &mut AppState, req: OpenClawQuestionRequest) -> bool {
    let target_pane = resolve_request_pane(state, req.session_key.as_deref());
    let Some(pane) = target_pane else {
        return false;
    };
    let generation = super::super::loading::next_generation(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let session_id = req
        .session_key
        .as_deref()
        .map(format_openclaw_session_id)
        .or_else(|| target.lx.chat.session_id.clone())
        .unwrap_or_else(|| format_openclaw_session_id("main"));
    let questions: Vec<AskQuestion> = req
        .questions
        .into_iter()
        .map(|item| AskQuestion {
            id: item.id,
            header: item.header,
            question: item.question,
            multi_select: item.multi_select,
            options: item
                .options
                .into_iter()
                .map(|o| AskOption {
                    label: o.label,
                    description: o.description,
                    preview: None,
                })
                .collect(),
        })
        .collect();
    if questions.is_empty() {
        return false;
    }
    target.lx.openclaw.pending_question_id = Some(req.id.clone());
    target.lx.ask = Some(AskState::new(
        RequestKey {
            pane,
            session: session_id,
            generation,
        },
        req.id,
        questions,
    ));
    true
}

pub(super) fn on_question_resolved(state: &mut AppState, openclaw_id: &str) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if target.lx.openclaw.pending_question_id.as_deref() == Some(openclaw_id) {
            target.lx.openclaw.pending_question_id = None;
            if target
                .lx
                .ask
                .as_ref()
                .is_some_and(|ask| ask.call_id == openclaw_id)
            {
                target.lx.ask = None;
            }
            changed = true;
        }
    }
    changed
}

pub(super) fn on_rpc_result(state: &mut AppState, result: OpenClawRpcResult) -> bool {
    match result {
        OpenClawRpcResult::SessionCreated { pane, key, session } => {
            if let Some(row) = session.clone() {
                state.openclaw.sessions.retain(|s| s.key != row.key);
                state.openclaw.sessions.insert(0, row);
            }
            let target_pane = match pane {
                Some(p) => state
                    .pane_anywhere(p)
                    .is_some_and(|t| {
                        t.lx.entry == LxEntry::Automation && t.lx.openclaw.pending_create_session
                    })
                    .then_some(p),
                None => state.all_pane_ids().into_iter().find(|p| {
                    state.pane_anywhere(*p).is_some_and(|t| {
                        t.lx.entry == LxEntry::Automation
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
                .unwrap_or_else(|| "main".to_string());
            let pending_prompt = state.pane_mut_anywhere(pane).and_then(|target| {
                target.lx.openclaw.pending_create_session = false;
                target.lx.chat.session_id = Some(format_openclaw_session_id(&key));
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
            state.openclaw.sessions = sessions.clone();
            let default_agent = state.openclaw.default_agent_id(&state.openclaw_config);
            let entries: Vec<crate::app::state::HistoryEntry> = sessions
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
                    let prefix = format!("{agent_id}:");
                    let title = if raw_title
                        .get(..prefix.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
                    {
                        raw_title
                    } else {
                        format!("{agent_id}: {raw_title}")
                    };
                    crate::app::state::HistoryEntry {
                        session_id: format_openclaw_session_id(&row.key),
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
                    super::super::session::on_history_listed(state, origin, entries.clone());
                }
                for other in state.all_pane_ids() {
                    if other == origin {
                        continue;
                    }
                    if state.pane_anywhere(other).is_some_and(|p| {
                        p.lx.entry == LxEntry::Automation
                            && matches!(p.lx.slash, Some(SlashPanel::History(_)))
                    }) {
                        super::super::session::on_history_listed(state, other, entries.clone());
                    }
                }
            } else {
                for other in state.all_pane_ids() {
                    if state.pane_anywhere(other).is_some_and(|p| {
                        p.lx.entry == LxEntry::Automation
                            && matches!(p.lx.slash, Some(SlashPanel::History(_)))
                    }) {
                        super::super::session::on_history_listed(state, other, entries.clone());
                    }
                }
            }
            true
        }
        OpenClawRpcResult::HistoryLoaded { pane, silent, page } => {
            let expected = format_openclaw_session_id(&page.session_key);
            let mut changed = false;
            if let Some(origin) = pane {
                let origin_matches = state.pane_anywhere(origin).is_some_and(|p| {
                    if p.lx.entry != LxEntry::Automation {
                        return false;
                    }
                    if silent {
                        p.lx.chat.session_id.as_deref() == Some(expected.as_str())
                            && p.lx.openclaw.pending_load_session_key.is_none()
                    } else {
                        p.lx.openclaw.pending_load_session_key.as_deref()
                            == Some(page.session_key.as_str())
                            || (p.lx.openclaw.pending_load_session_key.is_none()
                                && (p.lx.chat.loading_session
                                    || p.lx.chat.session_id.as_deref() == Some(expected.as_str())))
                    }
                });
                if origin_matches {
                    changed |= on_openclaw_history_loaded(state, origin, &page, silent);
                }
                for other in state.all_pane_ids() {
                    if other == origin {
                        continue;
                    }
                    let same_session = state.pane_anywhere(other).is_some_and(|p| {
                        p.lx.entry == LxEntry::Automation
                            && p.lx.chat.session_id.as_deref() == Some(expected.as_str())
                            && !p.lx.chat.loading_session
                            && p.lx.openclaw.pending_load_session_key.is_none()
                    });
                    if same_session {
                        changed |= on_openclaw_history_loaded(state, other, &page, silent);
                    }
                }
            } else {
                for other in state.all_pane_ids() {
                    let matches = state.pane_anywhere(other).is_some_and(|p| {
                        if p.lx.entry != LxEntry::Automation {
                            return false;
                        }
                        if silent {
                            p.lx.chat.session_id.as_deref() == Some(expected.as_str())
                                && p.lx.openclaw.pending_load_session_key.is_none()
                        } else {
                            p.lx.openclaw.pending_load_session_key.as_deref()
                                == Some(page.session_key.as_str())
                                || (p.lx.openclaw.pending_load_session_key.is_none()
                                    && p.lx.chat.session_id.as_deref() == Some(expected.as_str()))
                        }
                    });
                    if matches {
                        changed |= on_openclaw_history_loaded(state, other, &page, silent);
                    }
                }
            }
            changed
        }
        OpenClawRpcResult::SessionPatched { key, label, model } => {
            if let Some(row) = state.openclaw.sessions.iter_mut().find(|s| s.key == key) {
                if let Some(ref l) = label {
                    row.label = Some(l.clone());
                }
                if let Some(ref m) = model {
                    row.model = Some(m.clone());
                }
            }
            let session_id = format_openclaw_session_id(&key);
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
            state.openclaw.sessions.retain(|s| s.key != key);
            state.openclaw.unread_sessions.remove(&key);
            let session_id = format_openclaw_session_id(&key);
            for pane in state.all_pane_ids() {
                crate::app::update::on_session_removed(state, pane, &session_id);
                let rewound = if let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                {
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
            for pane in panes_for_session(state, &key) {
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
                    pane,
                    session_key: key.clone(),
                    agent_id,
                    silent: false,
                });
            }
            true
        }
        OpenClawRpcResult::SessionCompacted { key } => {
            for pane in panes_for_session(state, &key) {
                let agent_id = state
                    .pane_anywhere(pane)
                    .map(|p| resolved_agent_id(state, &p.lx));
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.compact.finish();
                    target.lx.chat.loading_session = true;
                }
                show_openclaw_toast(state, pane, ToastKind::Default, text::OPENCLAW_COMPACT_DONE);
                state.effects.push(Effect::OpenClawLoadHistory {
                    pane,
                    session_key: key.clone(),
                    agent_id,
                    silent: false,
                });
            }
            true
        }
        OpenClawRpcResult::SessionRewound { key, entry_id: _ } => {
            for pane in panes_for_session(state, &key) {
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
                    pane,
                    session_key: key.clone(),
                    agent_id,
                    silent: false,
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
                    state
                        .pane_anywhere(*p)
                        .is_some_and(|t| t.lx.entry == LxEntry::Automation)
                })
                .or_else(|| {
                    state.all_pane_ids().into_iter().find(|p| {
                        state.pane_anywhere(*p).is_some_and(|t| {
                            t.lx.entry == LxEntry::Automation
                                && t.lx
                                    .openclaw
                                    .pending_fork_refill
                                    .as_ref()
                                    .is_some_and(|(src, _)| src == &source_key)
                        })
                    })
                })
                .or_else(|| panes_for_session(state, &source_key).into_iter().next());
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
                target.lx.chat.session_id = Some(format_openclaw_session_id(&new_key));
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
                pane,
                session_key: new_key,
                agent_id,
                silent: false,
            });
            true
        }
        OpenClawRpcResult::SendAccepted {
            session_key,
            run_id,
        } => {
            if let Some(rid) = run_id {
                for pane in panes_for_session(state, &session_key) {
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
            for pane in panes_for_session(state, &session_key) {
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
            state.openclaw.tasks = tasks;
            super::super::openclaw_tasks::clamp_open_tasks_panels(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawRpcResult::CronJobsLoaded { jobs } => {
            state.openclaw.cron_jobs = jobs;
            super::super::openclaw_tasks::clamp_open_tasks_panels(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawRpcResult::CronRunsLoaded { job_id, runs } => {
            state.openclaw.cron_runs.insert(job_id, runs);
            true
        }
        OpenClawRpcResult::TaskMutated { .. } | OpenClawRpcResult::CronMutated { .. } => {
            state.effects.push(Effect::OpenClawRefreshTasksAndCron);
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
        } => {
            let targets = if let Some(origin) = pane {
                vec![origin]
            } else if let Some(sk) = session_key.as_deref() {
                let mut matched = panes_for_session(state, sk);
                for candidate in state.all_pane_ids() {
                    if !matched.contains(&candidate)
                        && state.pane_anywhere(candidate).is_some_and(|p| {
                            p.lx.entry == LxEntry::Automation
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
                    })
                    .map(|_| vec![active])
                    .unwrap_or_default()
            };
            for pane in targets {
                let is_automation = state
                    .pane_anywhere(pane)
                    .is_some_and(|p| p.lx.entry == LxEntry::Automation);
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
                            && let Some(msg) =
                                target.lx.chat.messages.iter_mut().find(|m| m.id == aid)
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
                        target.lx.openclaw.pending_load_session_key = None;
                        target.lx.openclaw.pending_load_agent_id = None;
                    } else if op == "sessions.list"
                        && let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
                    {
                        panel.loading = false;
                    }
                }
                if is_automation {
                    show_openclaw_toast(state, pane, ToastKind::Danger, message.clone());
                }
                crate::app::update::chat::refresh_lx_status(state, pane);
            }
            true
        }
    }
}

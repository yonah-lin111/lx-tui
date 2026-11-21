//! OpenClaw Gateway 下行事件路由（按 `gateway_id` 分流连接态、目录、设备令牌、会话与任务事件）。

use crate::app::effects::Effect;
use crate::app::state::{AppState, LxEntry, RequestState, SlashPanel, format_openclaw_session_id};
use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::openclaw::{
    GatewayOpenClawEvent, OpenClawConnStatus, OpenClawDisconnectReason, OpenClawEvent,
};
use crate::tiling::PaneId;
use crate::ui::text;

use super::interactions::{
    on_approval_requested, on_approval_resolved, on_question_requested, on_question_resolved,
};
use super::rpc_results::on_rpc_result;
use super::stream::{
    on_chat_delta, on_chat_terminal, on_plan_updated, on_thinking_delta, on_tool_event,
    on_usage_updated,
};
use super::{
    clamp_openclaw_title, parse_openclaw_session_in_state, resolved_agent_id, resolved_gateway_id,
    sync_openclaw_mention_for_pane,
};

/// 将事件层投递的 `GatewayOpenClawEvent` 按来源 `gateway_id` 投影到 `AppState` 与对应 `Automation` 窗格。
pub fn handle_openclaw_event(state: &mut AppState, gw_event: GatewayOpenClawEvent) -> bool {
    let GatewayOpenClawEvent { gateway_id, event } = gw_event;
    let gateway_id = if gateway_id.trim().is_empty() {
        LOCAL_GATEWAY_ID.to_string()
    } else {
        gateway_id
    };

    // 已从配置删除的主机可能仍有在途事件：直接忽略，绝不通过 `ensure_gateway` 复活运行态。
    if !state
        .openclaw_config
        .effective_gateways()
        .iter()
        .any(|profile| profile.id == gateway_id)
    {
        tracing::debug!(
            gateway_id,
            "ignoring OpenClaw event for gateway removed from config"
        );
        return false;
    }

    match event {
        OpenClawEvent::ConnectionChanged {
            status,
            server_version,
            policy,
        } => {
            let gw = state.openclaw.ensure_gateway(&gateway_id);
            gw.status = status.clone();
            if server_version.is_some() {
                gw.server_version = server_version;
            } else if !matches!(status, OpenClawConnStatus::Connected) {
                gw.server_version = None;
            }
            if matches!(
                status,
                OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled)
            ) {
                gw.clear_catalog_snapshots();
            }
            gw.policy = policy;
            refresh_all_automation_statuses(state);
            refresh_resume_host_panels(state, &gateway_id);
            true
        }
        OpenClawEvent::DeviceTokenIssued { device_token } => {
            let token = device_token.trim();
            if token.is_empty() {
                // 远端借助共享 `auth_token` 回退成功且未重新颁发令牌：清空失效缓存与磁盘持久化。
                let had_token = state
                    .openclaw_config
                    .gateway(&gateway_id)
                    .is_some_and(|profile| !profile.device_token.is_empty());
                if let Some(profile) = state.openclaw_config.gateway_mut(&gateway_id) {
                    profile.device_token.clear();
                }
                if had_token {
                    state.effects.push(Effect::PersistOpenClawDeviceToken {
                        gateway_id,
                        device_token: String::new(),
                    });
                }
                return had_token;
            }
            let needs_persist = state
                .openclaw_config
                .gateway(&gateway_id)
                .is_none_or(|profile| profile.device_token != token);
            if let Some(profile) = state.openclaw_config.gateway_mut(&gateway_id) {
                profile.device_token = token.to_string();
            }
            if needs_persist {
                state.effects.push(Effect::PersistOpenClawDeviceToken {
                    gateway_id,
                    device_token: token.to_string(),
                });
            }
            needs_persist
        }
        OpenClawEvent::CatalogLoaded {
            agents,
            models,
            sessions,
            tasks,
            cron_jobs,
        } => {
            {
                let gw = state.openclaw.ensure_gateway(&gateway_id);
                gw.agents = agents;
                gw.models = models;
                gw.sessions = sessions;
                gw.tasks = tasks;
                gw.cron_jobs = cron_jobs;
            }

            let default_agent = state
                .openclaw
                .default_agent_id_for(&gateway_id, &state.openclaw_config);
            for pane in state.all_pane_ids() {
                let matches_gw = state.pane_anywhere(pane).is_some_and(|target| {
                    target.lx.entry == LxEntry::Automation
                        && resolved_gateway_id(state, &target.lx) == gateway_id
                        && target.lx.openclaw.selected_agent.trim().is_empty()
                });
                if matches_gw && let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.openclaw.selected_agent = default_agent.clone();
                }
            }
            crate::app::update::chat::openclaw_tasks::clamp_open_tasks_panels(state);
            sync_all_automation_mentions(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawEvent::SkillsLoaded { agent_id, skills } => {
            let gw = state.openclaw.ensure_gateway(&gateway_id);
            if agent_id.is_empty() {
                gw.skills_by_agent.insert(agent_id, skills);
            } else {
                if !skills.is_empty() {
                    gw.skills_by_agent
                        .entry(String::new())
                        .or_insert_with(|| skills.clone());
                }
                gw.skills_by_agent.insert(agent_id, skills);
            }
            sync_all_automation_mentions(state);
            true
        }
        OpenClawEvent::McpServersLoaded {
            agent_id,
            from_config,
            servers,
        } => {
            let gw = state.openclaw.ensure_gateway(&gateway_id);
            if from_config {
                gw.config_mcp_servers = servers;
            } else {
                let key = agent_id.unwrap_or_default();
                if !key.is_empty() && !servers.is_empty() {
                    gw.catalog_mcp_by_agent
                        .entry(String::new())
                        .or_insert_with(|| servers.clone());
                }
                gw.catalog_mcp_by_agent.insert(key, servers);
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
            &gateway_id,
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
        } => on_thinking_delta(
            state,
            &gateway_id,
            &session_key,
            &run_id,
            &delta,
            snapshot.as_deref(),
        ),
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
            &gateway_id,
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
        } => on_plan_updated(
            state,
            &gateway_id,
            &session_key,
            &run_id,
            explanation,
            steps,
        ),
        OpenClawEvent::UsageUpdated {
            session_key,
            run_id: _,
            usage,
        } => on_usage_updated(state, &gateway_id, &session_key, usage),
        OpenClawEvent::ChatTerminal {
            session_key,
            run_id,
            outcome,
            usage,
            final_text,
        } => on_chat_terminal(
            state,
            &gateway_id,
            &session_key,
            &run_id,
            outcome,
            usage,
            final_text,
        ),
        OpenClawEvent::SessionChanged {
            session_key,
            reason: _,
            row,
            deleted,
        } => on_session_changed(state, &gateway_id, &session_key, row, deleted),
        OpenClawEvent::SessionOperation {
            session_key,
            operation,
            phase,
        } => on_session_operation(state, &gateway_id, &session_key, &operation, &phase),
        OpenClawEvent::SessionMessage {
            session_key,
            agent_id,
            role,
            preview_text,
            message_id: _,
            sender_is_owner,
        } => crate::app::update::chat::openclaw_tasks::on_openclaw_session_message(
            state,
            &gateway_id,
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
            let gw = state.openclaw.ensure_gateway(&gateway_id);
            if let Some(job) = gw.cron_jobs.iter_mut().find(|j| j.id == job_id) {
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
                &gateway_id,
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
            let gw = state.openclaw.ensure_gateway(&gateway_id);
            if action == "deleted" {
                if let Some(id) = task_id.as_deref().or(task.as_ref().map(|t| t.id.as_str())) {
                    gw.tasks.retain(|t| t.id != id);
                }
            } else if let Some(row) = task {
                let prev_status = gw
                    .tasks
                    .iter()
                    .find(|t| t.id == row.id)
                    .map(|t| t.status.trim().to_ascii_lowercase());
                let next_status = row.status.trim().to_ascii_lowercase();
                let entered_terminal = matches!(
                    next_status.as_str(),
                    "completed" | "done" | "failed" | "error"
                ) && prev_status.as_deref() != Some(next_status.as_str());
                if let Some(existing) = gw.tasks.iter_mut().find(|t| t.id == row.id) {
                    *existing = row.clone();
                } else {
                    gw.tasks.insert(0, row.clone());
                }
                if entered_terminal {
                    crate::app::update::chat::openclaw_tasks::on_openclaw_task_event(
                        state,
                        &gateway_id,
                        &action,
                        Some(&row),
                    );
                }
            }
            crate::app::update::chat::openclaw_tasks::clamp_open_tasks_panels(state);
            refresh_all_automation_statuses(state);
            true
        }
        OpenClawEvent::ApprovalRequested(req) => on_approval_requested(state, &gateway_id, req),
        OpenClawEvent::ApprovalResolved { id } => on_approval_resolved(state, &gateway_id, &id),
        OpenClawEvent::QuestionRequested(req) => on_question_requested(state, &gateway_id, req),
        OpenClawEvent::QuestionResolved { id } => on_question_resolved(state, &gateway_id, &id),
        OpenClawEvent::RpcResult(res) => on_rpc_result(state, &gateway_id, res),
    }
}

/// 严格按 `(gateway_id, session_key)` 双键匹配绑定了同一主机同一会话的 `Automation` 窗格。
pub(super) fn panes_for_session(
    state: &AppState,
    gateway_id: &str,
    session_key: &str,
) -> Vec<PaneId> {
    let target_id = format_openclaw_session_id(gateway_id, session_key);
    state
        .all_pane_ids()
        .into_iter()
        .filter(|pane| {
            state.pane_anywhere(*pane).is_some_and(|p| {
                p.lx.entry == LxEntry::Automation
                    && (p.lx.chat.session_id.as_deref() == Some(target_id.as_str())
                        || p.lx
                            .chat
                            .session_id
                            .as_deref()
                            .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                            .is_some_and(|(gw, key)| gw == gateway_id && key == session_key))
            })
        })
        .collect()
}

fn on_session_changed(
    state: &mut AppState,
    gateway_id: &str,
    session_key: &str,
    row: Option<crate::openclaw::OpenClawSessionRow>,
    deleted: bool,
) -> bool {
    if deleted {
        let gw = state.openclaw.ensure_gateway(gateway_id);
        gw.sessions.retain(|s| s.key != session_key);
        gw.unread_sessions.remove(session_key);
        for pane in panes_for_session(state, gateway_id, session_key) {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                clear_deleted_openclaw_session_on_pane(target, gateway_id, session_key);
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
        let gw = state.openclaw.ensure_gateway(gateway_id);
        if let Some(existing) = gw.sessions.iter_mut().find(|s| s.key == session_key) {
            *existing = new_row;
        } else {
            gw.sessions.insert(0, new_row);
        }
        for pane in panes_for_session(state, gateway_id, session_key) {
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
    gateway_id: &str,
    session_key: &str,
    operation: &str,
    phase: &str,
) -> bool {
    if operation != "compact" {
        return false;
    }
    let panes = panes_for_session(state, gateway_id, session_key);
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
                    gateway_id: gateway_id.to_string(),
                    pane,
                    session_key: session_key.to_string(),
                    agent_id,
                    silent: false,
                    fallback_new_session_on_missing: false,
                });
            }
        }
    }
    true
}

/// 配置删除主机后复位仍绑定该主机的 Automation 窗格：切回默认 `(gateway, agent)` 并清空失效会话视图。
pub fn reconcile_removed_openclaw_gateways(state: &mut AppState) {
    let profiles = state.openclaw_config.effective_gateways();
    let configured: Vec<&str> = profiles.iter().map(|p| p.id.as_str()).collect();
    let default_gw = state.openclaw.default_gateway_id(&state.openclaw_config);
    let default_agent = state
        .openclaw
        .default_agent_id_for(&default_gw, &state.openclaw_config);
    let panes: Vec<PaneId> = state
        .all_pane_ids()
        .into_iter()
        .filter(|pane| {
            state
                .pane_anywhere(*pane)
                .is_some_and(|p| p.lx.entry == LxEntry::Automation)
        })
        .collect();
    for pane in panes {
        let Some(target) = state.pane_anywhere(pane) else {
            continue;
        };
        let selected = target.lx.openclaw.selected_gateway.trim();
        let selected_removed = !selected.is_empty() && !configured.contains(&selected);
        let pending_removed = target
            .lx
            .openclaw
            .pending_load_gateway_id
            .as_deref()
            .map(str::trim)
            .filter(|gw| !gw.is_empty())
            .is_some_and(|gw| !configured.contains(&gw));
        let bound_removed = target
            .lx
            .chat
            .session_id
            .as_deref()
            .is_some_and(|sid| bound_gateway_removed(sid, &configured));
        if !selected_removed && !pending_removed && !bound_removed {
            continue;
        }
        if state
            .pane_anywhere(pane)
            .is_some_and(|p| p.lx.chat.request.is_busy())
        {
            let _ = super::super::stop_stream(state, pane);
        }
        crate::app::update::set_openclaw_target(state, pane, &default_gw, &default_agent);
        // 即使目标已是默认主机，也要清空仍绑定已删除主机的旧会话视图。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.chat.reset_session_view();
            target.lx.openclaw.reset_session();
            target.lx.chat.request = RequestState::Idle;
            target.lx.chat.status.streaming = false;
            target.lx.chat.loading_session = false;
            target.lx.ask = None;
            target.lx.approvals.clear();
            target.lx.compact.reset();
            target.lx.clear_rewind();
        }
        crate::app::update::chat::refresh_lx_status(state, pane);
        crate::app::update::mark_pane_layout_dirty(state, pane);
    }
}

/// 判断会话 ID 是否显式绑定了配置中已不存在的主机（旧两段格式 `openclaw:agent:<...>` 视为本机会话）。
fn bound_gateway_removed(session_id: &str, configured: &[&str]) -> bool {
    let Some(rest) = session_id.strip_prefix(crate::app::state::OPENCLAW_SESSION_PREFIX) else {
        return false;
    };
    let Some((first, tail)) = rest.split_once(':') else {
        return false;
    };
    if tail.is_empty() || first == LOCAL_GATEWAY_ID || first == "agent" {
        return false;
    }
    !configured.contains(&first)
}

/// 会话被删除后的统一窗格清理：取出匹配的 `pending_delete_refill`、重置会话视图，
/// 并在输入框为空时回填草稿。`session.changed { deleted }` 与 `SessionDeleted` 回执共用，
/// 避免两条路径竞争时先到的一方吞掉回填文本。
pub(super) fn clear_deleted_openclaw_session_on_pane(
    pane: &mut crate::app::state::Pane,
    _gateway_id: &str,
    session_key: &str,
) -> bool {
    let refill = pane
        .lx
        .openclaw
        .pending_delete_refill
        .take()
        .filter(|(key, _)| key == session_key)
        .map(|(_, text)| text);
    pane.lx.chat.reset_session_view();
    pane.lx.openclaw.reset_session();
    pane.lx.chat.request = RequestState::Idle;
    pane.lx.chat.status.streaming = false;
    pane.lx.ask = None;
    pane.lx.approvals.clear();
    pane.lx.compact.reset();
    pane.lx.clear_rewind();
    let had_refill = refill.is_some();
    if let Some(refill_text) = refill
        && pane.lx.input.trim().is_empty()
    {
        pane.lx.replace_input(&refill_text);
    }
    had_refill
}

/// 连接态变化时刷新所有已打开的 `/resume` 一级主机面板，避免沿用过期快照拒绝回车。
fn refresh_resume_host_panels(state: &mut AppState, gateway_id: &str) {
    let connected = state.openclaw.is_connected_for(gateway_id);
    let status_tag = host_status_tag(state.openclaw.status_for(gateway_id));
    for pane in state.all_pane_ids() {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(SlashPanel::OpenClawResumeHost(panel)) = target.lx.slash.as_mut()
            && let Some(entry) = panel
                .entries
                .iter_mut()
                .find(|entry| entry.gateway_id == gateway_id)
        {
            entry.connected = connected;
            entry.status_tag = status_tag;
        }
    }
}

fn host_status_tag(status: &OpenClawConnStatus) -> &'static str {
    match status {
        OpenClawConnStatus::Connected => text::OPENCLAW_HOST_STATUS_CONNECTED,
        OpenClawConnStatus::Connecting => text::OPENCLAW_HOST_STATUS_CONNECTING,
        OpenClawConnStatus::Reconnecting { .. } => text::OPENCLAW_HOST_STATUS_RECONNECTING,
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::PairingRequired { .. }) => {
            text::OPENCLAW_HOST_STATUS_PAIRING
        }
        OpenClawConnStatus::Disconnected(_) => text::OPENCLAW_HOST_STATUS_OFFLINE,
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

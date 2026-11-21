//! OpenClaw 3 标签 `/tasks` 面板、多主机作用域聚合与焦点感知通知路由。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::overlay::openclaw_notice::OpenClawNoticeHit;
use crate::app::state::openclaw::is_active_task_status;
use crate::app::state::{
    AppState, FocusedContainer, LxEntry, MAX_OPENCLAW_NOTICES, OpenClawNotice, OpenClawNoticeKind,
    OpenClawTaskPanel, OpenClawTaskTab, PaneView, SlashPanel, format_openclaw_session_id,
};
use crate::openclaw::{OpenClawAgentInfo, OpenClawCronJob, OpenClawTaskRow};
use crate::tiling::PaneId;
use crate::ui::text;

use super::openclaw::{parse_openclaw_session_in_state, resolved_agent_id, resolved_gateway_id};

/// 打开 3 标签 `/tasks` 面板（向全部已连接主机并发刷新任务与定时列表）。
pub fn open_tasks_panel(
    state: &mut AppState,
    pane: PaneId,
    initial_tab: Option<OpenClawTaskTab>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let panel = OpenClawTaskPanel {
        active_tab: initial_tab.unwrap_or_default(),
        ..Default::default()
    };
    target.lx.slash = Some(SlashPanel::OpenClawTask(Box::new(panel)));
    let connected_gws: Vec<String> = state
        .openclaw
        .ordered_gateway_ids(&state.openclaw_config)
        .into_iter()
        .filter(|gw| state.openclaw.is_connected_for(gw))
        .collect();
    for gateway_id in connected_gws {
        state
            .effects
            .push(Effect::OpenClawRefreshTasksAndCron { gateway_id });
    }
    true
}

/// 鼠标点击切换 `/tasks` 面板标签页。
pub fn select_openclaw_task_tab(state: &mut AppState, pane: PaneId, tab: OpenClawTaskTab) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    if panel.active_tab != tab {
        panel.active_tab = tab;
        panel.selected = 0;
        panel.window = Default::default();
        panel.expanded_cron_job_id = None;
    }
    panel.confirm_delete_cron_id = None;
    true
}

/// 鼠标点击切换 `/tasks` 面板过滤作用域（当前主机+Agent / 全部主机）。
pub fn toggle_openclaw_task_scope(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    panel.scope = panel.scope.toggle();
    panel.selected = 0;
    panel.window = Default::default();
    panel.confirm_delete_cron_id = None;
    panel.expanded_cron_job_id = None;
    true
}

/// 鼠标点击 `/tasks` 面板条目行：未选中则选中该行；若已选中则按 Enter 激活该条目。
pub fn click_openclaw_task_row(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let Some(panel_snapshot) = state.pane_anywhere(pane).and_then(|p| {
        let SlashPanel::OpenClawTask(panel) = p.lx.slash.as_ref()? else {
            return None;
        };
        Some((**panel).clone())
    }) else {
        return false;
    };
    let len = tab_item_count(state, pane, &panel_snapshot);
    if index >= len {
        return false;
    }
    if panel_snapshot.selected == index {
        return activate_selected_item(state, pane, &panel_snapshot);
    }
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
    {
        panel.selected = index;
        panel.window.set_active(index);
        panel.confirm_delete_cron_id = None;
    }
    true
}

fn pane_target(state: &AppState, pane: PaneId) -> (String, String) {
    state
        .pane_anywhere(pane)
        .map(|p| {
            (
                resolved_gateway_id(state, &p.lx),
                resolved_agent_id(state, &p.lx),
            )
        })
        .unwrap_or_else(|| {
            let gw = state.openclaw.default_gateway_id(&state.openclaw_config);
            let agent = state
                .openclaw
                .default_agent_id_for(&gw, &state.openclaw_config);
            (gw, agent)
        })
}

/// 当前面板状态下 `Tasks` 标签可见的 `(gateway_id, task)` 切片。
pub fn visible_tasks<'a>(
    state: &'a AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> Vec<(&'a str, &'a OpenClawTaskRow)> {
    let (gw, agent) = pane_target(state, pane);
    state
        .openclaw
        .scoped_tasks(&state.openclaw_config, panel.scope, &gw, &agent)
}

/// 当前面板状态下 `Schedule` 标签可见的 `(gateway_id, cron_job)` 切片。
pub fn visible_cron_jobs<'a>(
    state: &'a AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> Vec<(&'a str, &'a OpenClawCronJob)> {
    let (gw, agent) = pane_target(state, pane);
    state
        .openclaw
        .scoped_cron_jobs(&state.openclaw_config, panel.scope, &gw, &agent)
}

/// 当前面板状态下 `Agents` 标签可见的 `(gateway_id, agent)` 列表。
pub fn visible_agents<'a>(
    state: &'a AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> Vec<(&'a str, &'a OpenClawAgentInfo)> {
    let (gw, agent) = pane_target(state, pane);
    state
        .openclaw
        .scoped_agents(&state.openclaw_config, panel.scope, &gw, &agent)
}

fn tab_item_count(state: &AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> usize {
    match panel.active_tab {
        OpenClawTaskTab::Tasks => visible_tasks(state, pane, panel).len(),
        OpenClawTaskTab::Schedule => visible_cron_jobs(state, pane, panel).len(),
        OpenClawTaskTab::Agents => visible_agents(state, pane, panel).len(),
    }
}

/// 当后台任务或 Cron 列表更新后，钳制所有已打开 `/tasks` 面板的选中索引与滚动窗口。
pub fn clamp_open_tasks_panels(state: &mut AppState) {
    for pane in state.all_pane_ids() {
        let Some(panel_snapshot) = state.pane_anywhere(pane).and_then(|p| {
            if p.lx.entry != LxEntry::Automation {
                return None;
            }
            let SlashPanel::OpenClawTask(panel) = p.lx.slash.as_ref()? else {
                return None;
            };
            Some((**panel).clone())
        }) else {
            continue;
        };
        let len = tab_item_count(state, pane, &panel_snapshot);
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
        {
            panel.clamp(len);
        }
    }
}

/// 处理 `/tasks` 面板内全部键盘交互；返回是否消费该按键。
pub fn apply_task_panel_input(state: &mut AppState, pane: PaneId, command: LxInput) -> bool {
    let Some(panel_snapshot) = state.pane_anywhere(pane).and_then(|p| {
        let SlashPanel::OpenClawTask(panel) = p.lx.slash.as_ref()? else {
            return None;
        };
        Some((**panel).clone())
    }) else {
        return false;
    };

    let len = tab_item_count(state, pane, &panel_snapshot);
    match command {
        LxInput::Tab | LxInput::Right => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
            {
                panel.active_tab = panel.active_tab.next();
                panel.selected = 0;
                panel.window = Default::default();
                panel.confirm_delete_cron_id = None;
                panel.expanded_cron_job_id = None;
            }
            true
        }
        LxInput::PrevStep | LxInput::Left => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
            {
                panel.active_tab = panel.active_tab.prev();
                panel.selected = 0;
                panel.window = Default::default();
                panel.confirm_delete_cron_id = None;
                panel.expanded_cron_job_id = None;
            }
            true
        }
        LxInput::Up => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
            {
                panel.move_selected(-1, len);
                panel.confirm_delete_cron_id = None;
            }
            true
        }
        LxInput::Down => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
            {
                panel.move_selected(1, len);
                panel.confirm_delete_cron_id = None;
            }
            true
        }
        LxInput::Char('a') => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
            {
                panel.scope = panel.scope.toggle();
                panel.selected = 0;
                panel.window = Default::default();
                panel.confirm_delete_cron_id = None;
                panel.expanded_cron_job_id = None;
            }
            true
        }
        LxInput::Enter => activate_selected_item(state, pane, &panel_snapshot),
        LxInput::Char('c') => cancel_selected_item(state, pane, &panel_snapshot),
        LxInput::Char('r') => retry_selected_task(state, pane, &panel_snapshot),
        LxInput::Char('d') => dismiss_or_delete_selected(state, pane, &panel_snapshot),
        LxInput::Char(' ') => toggle_selected_cron(state, pane, &panel_snapshot),
        LxInput::Char('h') => toggle_cron_history(state, pane, &panel_snapshot),
        LxInput::Escape => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(panel)) = target.lx.slash.as_mut()
            {
                if panel.confirm_delete_cron_id.take().is_some() {
                    return true;
                }
                if panel.expanded_cron_job_id.take().is_some() {
                    return true;
                }
                target.lx.slash = None;
            }
            true
        }
        _ => true,
    }
}

fn activate_selected_item(state: &mut AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> bool {
    match panel.active_tab {
        OpenClawTaskTab::Tasks => {
            let tasks = visible_tasks(state, pane, panel);
            let Some(&(gw_id, task)) = tasks.get(panel.selected) else {
                return true;
            };
            let Some(sk) = task.session_key.clone() else {
                return true;
            };
            let gw_id = gw_id.to_string();
            let agent_id = task.agent_id.clone();
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            open_session_in_automation_pane(state, pane, &gw_id, &sk, agent_id.as_deref(), false);
            true
        }
        OpenClawTaskTab::Schedule => {
            let jobs = visible_cron_jobs(state, pane, panel);
            let Some(&(gw_id, job)) = jobs.get(panel.selected) else {
                return true;
            };
            state.effects.push(Effect::OpenClawRunCronNow {
                gateway_id: gw_id.to_string(),
                job_id: job.id.clone(),
            });
            true
        }
        OpenClawTaskTab::Agents => {
            let agents = visible_agents(state, pane, panel);
            let Some(&(gw_id, agent)) = agents.get(panel.selected) else {
                return true;
            };
            let gw_id = gw_id.to_string();
            let agent_id = agent.id.clone();
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            crate::app::update::set_openclaw_target(state, pane, &gw_id, &agent_id);
            true
        }
    }
}

fn cancel_selected_item(state: &mut AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> bool {
    match panel.active_tab {
        OpenClawTaskTab::Tasks => {
            let tasks = visible_tasks(state, pane, panel);
            let Some(&(gw_id, task)) = tasks.get(panel.selected) else {
                return true;
            };
            if task.can_cancel || is_active_task_status(&task.status) {
                state.effects.push(Effect::OpenClawCancelTask {
                    gateway_id: gw_id.to_string(),
                    task_id: task.id.clone(),
                });
            }
            true
        }
        OpenClawTaskTab::Agents => {
            let agents = visible_agents(state, pane, panel);
            let Some(&(gw_id, agent)) = agents.get(panel.selected) else {
                return true;
            };
            if let Some(session) = state.openclaw.gateway(gw_id).and_then(|gw| {
                gw.sessions
                    .iter()
                    .find(|s| s.agent_id.as_deref() == Some(agent.id.as_str()) && s.has_active_run)
            }) {
                state.effects.push(Effect::OpenClawAbort {
                    gateway_id: gw_id.to_string(),
                    pane,
                    session_key: session.key.clone(),
                    run_id: session.active_run_ids.first().cloned(),
                });
            }
            true
        }
        OpenClawTaskTab::Schedule => true,
    }
}

fn retry_selected_task(state: &mut AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> bool {
    if panel.active_tab != OpenClawTaskTab::Tasks {
        return true;
    }
    let tasks = visible_tasks(state, pane, panel);
    let Some(&(gw_id, task)) = tasks.get(panel.selected) else {
        return true;
    };
    if task.can_retry {
        state.effects.push(Effect::OpenClawRetryTask {
            gateway_id: gw_id.to_string(),
            task_id: task.id.clone(),
        });
    }
    true
}

fn dismiss_or_delete_selected(
    state: &mut AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> bool {
    match panel.active_tab {
        OpenClawTaskTab::Tasks => {
            let tasks = visible_tasks(state, pane, panel);
            let Some(&(gw_id, task)) = tasks.get(panel.selected) else {
                return true;
            };
            state.effects.push(Effect::OpenClawDismissTask {
                gateway_id: gw_id.to_string(),
                task_id: task.id.clone(),
            });
            true
        }
        OpenClawTaskTab::Schedule => {
            let jobs = visible_cron_jobs(state, pane, panel);
            let Some(&(gw_id, job)) = jobs.get(panel.selected) else {
                return true;
            };
            let gw_id = gw_id.to_string();
            let job_id = job.id.clone();
            let confirmed = panel.confirm_delete_cron_id.as_deref() == Some(job_id.as_str());
            if confirmed {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && let Some(SlashPanel::OpenClawTask(p)) = target.lx.slash.as_mut()
                {
                    p.confirm_delete_cron_id = None;
                }
                state.effects.push(Effect::OpenClawRemoveCron {
                    gateway_id: gw_id,
                    job_id,
                });
            } else if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::OpenClawTask(p)) = target.lx.slash.as_mut()
            {
                p.confirm_delete_cron_id = Some(job_id);
            }
            true
        }
        OpenClawTaskTab::Agents => true,
    }
}

fn toggle_selected_cron(state: &mut AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> bool {
    if panel.active_tab != OpenClawTaskTab::Schedule {
        return true;
    }
    let jobs = visible_cron_jobs(state, pane, panel);
    let Some(&(gw_id, job)) = jobs.get(panel.selected) else {
        return true;
    };
    state.effects.push(Effect::OpenClawToggleCron {
        gateway_id: gw_id.to_string(),
        job_id: job.id.clone(),
        enabled: !job.enabled,
    });
    true
}

fn toggle_cron_history(state: &mut AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> bool {
    if panel.active_tab != OpenClawTaskTab::Schedule {
        return true;
    }
    let jobs = visible_cron_jobs(state, pane, panel);
    let Some(&(gw_id, job)) = jobs.get(panel.selected) else {
        return true;
    };
    let gw_id = gw_id.to_string();
    let job_id = job.id.clone();
    let already_expanded = panel.expanded_cron_job_id.as_deref() == Some(job_id.as_str());
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(SlashPanel::OpenClawTask(p)) = target.lx.slash.as_mut()
    {
        p.expanded_cron_job_id = if already_expanded {
            None
        } else {
            Some(job_id.clone())
        };
    }
    if !already_expanded {
        state.effects.push(Effect::OpenClawLoadCronRuns {
            gateway_id: gw_id,
            job_id,
        });
    }
    true
}

/// 焦点感知：`cron` 事件到达（仅在 `action == "finished"` 且带 `summary` 时触发通知）。
#[allow(clippy::too_many_arguments)]
pub fn on_openclaw_cron_event(
    state: &mut AppState,
    gateway_id: &str,
    job_id: &str,
    action: &str,
    status: Option<&str>,
    summary: Option<&str>,
    job_name: Option<&str>,
    session_key: Option<&str>,
) -> bool {
    if action != "finished" {
        return true;
    }
    let Some(raw_summary) = summary.filter(|s| !s.trim().is_empty()) else {
        return true;
    };
    let is_failed = status.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "error" | "failed" | "timeout"
        )
    });
    let kind = if is_failed {
        OpenClawNoticeKind::CronFailed
    } else {
        OpenClawNoticeKind::CronFinished
    };
    let job = state
        .openclaw
        .gateway(gateway_id)
        .and_then(|gw| gw.cron_jobs.iter().find(|j| j.id == job_id))
        .cloned();
    let resolved_session = session_key
        .map(str::to_string)
        .or_else(|| job.as_ref().and_then(|j| j.session_key.clone()));
    let resolved_agent = job.as_ref().and_then(|j| j.agent_id.clone());
    let title = job_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| job.map(|j| j.name))
        .unwrap_or_else(|| text::OPENCLAW_ALERT_PREFIX.to_string());

    route_notification(
        state,
        gateway_id,
        kind,
        title,
        raw_summary.to_string(),
        resolved_agent,
        resolved_session,
    )
}

/// 焦点感知：`task` 事件到达（仅终态任务触发后台通知）。
pub fn on_openclaw_task_event(
    state: &mut AppState,
    gateway_id: &str,
    action: &str,
    task: Option<&OpenClawTaskRow>,
) -> bool {
    if action == "deleted" {
        return false;
    }
    let Some(task) = task else {
        return false;
    };
    let status = task.status.trim().to_ascii_lowercase();
    if !matches!(status.as_str(), "completed" | "done" | "failed" | "error") {
        return false;
    }
    let kind = if matches!(status.as_str(), "failed" | "error") {
        OpenClawNoticeKind::TaskFailed
    } else {
        OpenClawNoticeKind::TaskCompleted
    };
    let title = if task.title.trim().is_empty() {
        text::OPENCLAW_ALERT_PREFIX.to_string()
    } else {
        format!("{} · {}", text::OPENCLAW_ALERT_PREFIX, task.title.trim())
    };
    let body = task
        .summary
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| task.status.trim().to_string());

    route_notification(
        state,
        gateway_id,
        kind,
        title,
        body,
        task.agent_id.clone(),
        task.session_key.clone(),
    )
}

/// 焦点感知：`session.message` 事件到达（普通聊天回复不触发 Notice 通知或桌面通知）。
pub fn on_openclaw_session_message(
    _state: &mut AppState,
    _gateway_id: &str,
    _session_key: &str,
    _agent_id: Option<&str>,
    _role: &str,
    _preview_text: &str,
    _sender_is_owner: bool,
) -> bool {
    false
}

fn route_notification(
    state: &mut AppState,
    gateway_id: &str,
    kind: OpenClawNoticeKind,
    title: String,
    body: String,
    agent_id: Option<String>,
    session_key: Option<String>,
) -> bool {
    let normalized_session = session_key
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let normalized_agent = agent_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if state.app_focused
        && let Some(sk) = normalized_session.as_deref()
        && is_actively_viewing_session(state, gateway_id, sk)
    {
        // 当前在焦且正停在目标主机同一会话：静默同步历史，不入 Notice 队列。
        let pane = state.active_tab().layout.focus();
        if !state
            .active_pane()
            .is_some_and(|p| p.lx.chat.request.is_busy())
        {
            state.effects.push(Effect::OpenClawLoadHistory {
                gateway_id: gateway_id.to_string(),
                pane,
                session_key: sk.to_string(),
                agent_id: normalized_agent,
                silent: false,
                fallback_new_session_on_missing: false,
            });
        }
        return true;
    }

    if let Some(sk) = normalized_session.as_ref() {
        let gw = state.openclaw.ensure_gateway(gateway_id);
        let count = gw.unread_sessions.entry(sk.clone()).or_insert(0);
        *count = count.saturating_add(1);
    }

    if !state.app_focused && state.openclaw_config.desktop_notifications {
        state.effects.push(Effect::SendDesktopNotification {
            title: title.clone(),
            body: body.clone(),
        });
    }

    if state.openclaw_config.in_app_alerts {
        let gateway_name = state
            .openclaw_config
            .gateway(gateway_id)
            .map(|g| g.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                state
                    .openclaw
                    .gateway_name_for(gateway_id, &state.openclaw_config)
            });
        let id = state.alloc_openclaw_notice_id();
        let has_target_session = normalized_session.is_some();
        let notice = OpenClawNotice {
            id,
            gateway_id: gateway_id.to_string(),
            gateway_name,
            kind,
            title,
            body,
            agent_id: normalized_agent,
            session_key: normalized_session,
            has_target_session,
            created_at_ms: crate::db::now_ms(),
        };
        let was_empty = state.openclaw_notices.is_empty();
        state.openclaw_notices.insert(0, notice);
        state.openclaw_notices.truncate(MAX_OPENCLAW_NOTICES);
        let len = state.openclaw_notices.len();
        if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() {
            if !was_empty {
                dialog.selected = dialog.selected.saturating_add(1);
                if let Some(row) = dialog.hovered_row.as_mut() {
                    *row = row.saturating_add(1);
                }
                dialog.hovered_action = match dialog.hovered_action {
                    Some(OpenClawNoticeHit::InlineOpen(i)) => {
                        Some(OpenClawNoticeHit::InlineOpen(i.saturating_add(1)))
                    }
                    Some(OpenClawNoticeHit::InlineDismiss(i)) => {
                        Some(OpenClawNoticeHit::InlineDismiss(i.saturating_add(1)))
                    }
                    other => other,
                };
            }
            dialog.clamp(len);
        }
    }
    true
}

fn is_actively_viewing_session(state: &AppState, gateway_id: &str, session_key: &str) -> bool {
    let focused_panes = state.standalone_lx || state.focused == FocusedContainer::Panes;
    if !focused_panes {
        return false;
    }
    let expected = format_openclaw_session_id(gateway_id, session_key);
    state.active_pane().is_some_and(|pane| {
        pane.view == PaneView::Lx
            && pane.lx.entry == LxEntry::Automation
            && (pane.lx.chat.session_id.as_deref() == Some(expected.as_str())
                || pane
                    .lx
                    .chat
                    .session_id
                    .as_deref()
                    .and_then(|sid| parse_openclaw_session_in_state(state, sid))
                    == Some((gateway_id.to_string(), session_key)))
    })
}

pub(crate) fn open_session_in_automation_pane(
    state: &mut AppState,
    pane: PaneId,
    gateway_id: &str,
    session_key: &str,
    agent_id: Option<&str>,
    fallback_new_session_on_missing: bool,
) {
    if let Some(gw) = state.openclaw.gateway_mut(gateway_id) {
        gw.unread_sessions.remove(session_key);
    }
    if state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.request.is_busy())
    {
        super::openclaw::stop_openclaw_run(state, pane);
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.request = crate::app::state::RequestState::Idle;
            target.lx.chat.status.streaming = false;
            target.lx.openclaw.active_run_id = None;
        }
    }
    let resolved_agent = agent_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            state
                .openclaw
                .gateway(gateway_id)
                .and_then(|gw| gw.sessions.iter().find(|s| s.key == session_key))
                .and_then(|s| s.agent_id.clone())
        })
        .or_else(|| super::openclaw::session::extract_agent_id_from_session_key(session_key));
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.chat.loading_session = true;
        target.lx.openclaw.pending_load_gateway_id = Some(gateway_id.to_string());
        target.lx.openclaw.pending_load_session_key = Some(session_key.to_string());
        target.lx.openclaw.pending_load_agent_id = resolved_agent.clone();
        target.lx.openclaw.pending_load_fallback_create = fallback_new_session_on_missing;
    }
    state.effects.push(Effect::OpenClawLoadHistory {
        gateway_id: gateway_id.to_string(),
        pane,
        session_key: session_key.to_string(),
        agent_id: resolved_agent,
        silent: false,
        fallback_new_session_on_missing,
    });
    crate::app::update::chat::refresh_lx_status(state, pane);
}

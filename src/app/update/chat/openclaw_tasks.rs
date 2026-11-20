//! OpenClaw 3 标签 `/tasks` 面板、焦点感知提醒通知路由与顶部横幅一键跳转。

use std::time::{Duration, Instant};

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::openclaw::is_active_task_status;
use crate::app::state::{
    AppState, FocusedContainer, LxEntry, OpenClawAlert, OpenClawTaskPanel, OpenClawTaskScope,
    OpenClawTaskTab, PaneView, SlashPanel, format_openclaw_session_id,
};
use crate::app::toast::{Toast, ToastKind};
use crate::openclaw::{OpenClawAgentInfo, OpenClawCronJob, OpenClawTaskRow};
use crate::tiling::PaneId;
use crate::ui::text;

use super::openclaw::resolved_agent_id;

const ALERT_TTL: Duration = Duration::from_secs(12);

/// 打开 3 标签 `/tasks` 面板（或从底栏心跳指示器点击打开）。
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
    if state.openclaw.is_connected() {
        state.effects.push(Effect::OpenClawRefreshTasksAndCron);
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

/// 鼠标点击切换 `/tasks` 面板过滤作用域（当前 Agent / 全部）。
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

/// 当前面板状态下 `Tasks` 标签可见的任务切片。
pub fn visible_tasks<'a>(
    state: &'a AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> Vec<&'a OpenClawTaskRow> {
    let agent = state
        .pane_anywhere(pane)
        .map(|p| resolved_agent_id(state, &p.lx))
        .unwrap_or_else(|| "main".to_string());
    state
        .openclaw
        .tasks
        .iter()
        .filter(|task| {
            panel.scope == OpenClawTaskScope::All
                || task.agent_id.as_deref() == Some(agent.as_str())
        })
        .collect()
}

/// 当前面板状态下 `Schedule` 标签可见的 Cron 任务切片。
pub fn visible_cron_jobs<'a>(
    state: &'a AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> Vec<&'a OpenClawCronJob> {
    let agent = state
        .pane_anywhere(pane)
        .map(|p| resolved_agent_id(state, &p.lx))
        .unwrap_or_else(|| "main".to_string());
    state
        .openclaw
        .cron_jobs
        .iter()
        .filter(|job| {
            panel.scope == OpenClawTaskScope::All || job.agent_id.as_deref() == Some(agent.as_str())
        })
        .collect()
}

/// 当前面板状态下 `Agents` 标签可见的 Agent 列表。
pub fn visible_agents<'a>(
    state: &'a AppState,
    pane: PaneId,
    panel: &OpenClawTaskPanel,
) -> Vec<&'a OpenClawAgentInfo> {
    let agent_id = state
        .pane_anywhere(pane)
        .map(|p| resolved_agent_id(state, &p.lx))
        .unwrap_or_else(|| "main".to_string());
    state
        .openclaw
        .agents
        .iter()
        .filter(|a| panel.scope == OpenClawTaskScope::All || a.id == agent_id)
        .collect()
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
            let Some(task) = tasks.get(panel.selected) else {
                return true;
            };
            let Some(sk) = task.session_key.clone() else {
                return true;
            };
            let agent_id = task.agent_id.clone();
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            open_session_in_automation_pane(state, pane, &sk, agent_id.as_deref());
            true
        }
        OpenClawTaskTab::Schedule => {
            let jobs = visible_cron_jobs(state, pane, panel);
            let Some(job) = jobs.get(panel.selected) else {
                return true;
            };
            state.effects.push(Effect::OpenClawRunCronNow {
                job_id: job.id.clone(),
            });
            true
        }
        OpenClawTaskTab::Agents => {
            let agents = visible_agents(state, pane, panel);
            let Some(agent) = agents.get(panel.selected) else {
                return true;
            };
            let agent_id = agent.id.clone();
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            crate::app::update::set_openclaw_agent(state, pane, agent_id);
            true
        }
    }
}

fn cancel_selected_item(state: &mut AppState, pane: PaneId, panel: &OpenClawTaskPanel) -> bool {
    match panel.active_tab {
        OpenClawTaskTab::Tasks => {
            let tasks = visible_tasks(state, pane, panel);
            let Some(task) = tasks.get(panel.selected) else {
                return true;
            };
            if task.can_cancel || is_active_task_status(&task.status) {
                state.effects.push(Effect::OpenClawCancelTask {
                    task_id: task.id.clone(),
                });
            }
            true
        }
        OpenClawTaskTab::Agents => {
            let agents = visible_agents(state, pane, panel);
            let Some(agent) = agents.get(panel.selected) else {
                return true;
            };
            if let Some(session) = state
                .openclaw
                .sessions
                .iter()
                .find(|s| s.agent_id.as_deref() == Some(agent.id.as_str()) && s.has_active_run)
            {
                state.effects.push(Effect::OpenClawAbort {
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
    let Some(task) = tasks.get(panel.selected) else {
        return true;
    };
    if task.can_retry {
        state.effects.push(Effect::OpenClawRetryTask {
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
            let Some(task) = tasks.get(panel.selected) else {
                return true;
            };
            state.effects.push(Effect::OpenClawDismissTask {
                task_id: task.id.clone(),
            });
            true
        }
        OpenClawTaskTab::Schedule => {
            let jobs = visible_cron_jobs(state, pane, panel);
            let Some(job_id) = jobs.get(panel.selected).map(|j| j.id.clone()) else {
                return true;
            };
            let confirmed = panel.confirm_delete_cron_id.as_deref() == Some(job_id.as_str());
            if confirmed {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && let Some(SlashPanel::OpenClawTask(p)) = target.lx.slash.as_mut()
                {
                    p.confirm_delete_cron_id = None;
                }
                state.effects.push(Effect::OpenClawRemoveCron { job_id });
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
    let Some(job) = jobs.get(panel.selected) else {
        return true;
    };
    state.effects.push(Effect::OpenClawToggleCron {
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
    let Some(job_id) = jobs.get(panel.selected).map(|j| j.id.clone()) else {
        return true;
    };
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
        state.effects.push(Effect::OpenClawLoadCronRuns { job_id });
    }
    true
}

/// 焦点感知：`cron` 事件到达（仅在 `action == "finished"` 且带 `summary` 时触发提醒）。
pub fn on_openclaw_cron_event(
    state: &mut AppState,
    job_id: &str,
    action: &str,
    _status: Option<&str>,
    summary: Option<&str>,
    job_name: Option<&str>,
    session_key: Option<&str>,
) -> bool {
    if action != "finished" {
        return true;
    }
    let Some(body) = summary.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let job = state
        .openclaw
        .cron_jobs
        .iter()
        .find(|j| j.id == job_id)
        .cloned();
    let resolved_session = session_key
        .map(str::to_string)
        .or_else(|| job.as_ref().and_then(|j| j.session_key.clone()));
    let resolved_agent = job.as_ref().and_then(|j| j.agent_id.clone());
    let title = job_name
        .map(str::to_string)
        .or_else(|| job.map(|j| j.name))
        .unwrap_or_else(|| text::OPENCLAW_ALERT_PREFIX.to_string());

    route_notification(
        state,
        title,
        body.to_string(),
        resolved_session,
        resolved_agent,
    )
}

/// 焦点感知：`task` 事件到达（仅终态任务触发后台提醒）。
pub fn on_openclaw_task_event(
    state: &mut AppState,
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
    let title = if task.title.trim().is_empty() {
        text::OPENCLAW_ALERT_PREFIX.to_string()
    } else {
        format!("{} · {}", text::OPENCLAW_ALERT_PREFIX, task.title.trim())
    };
    let body = task
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| task.status.trim())
        .to_string();

    route_notification(
        state,
        title,
        body,
        task.session_key.clone(),
        task.agent_id.clone(),
    )
}

/// 焦点感知：`session.message` 事件到达（普通聊天回复不触发应用内横幅或桌面通知）。
pub fn on_openclaw_session_message(
    _state: &mut AppState,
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
    title: String,
    body: String,
    session_key: Option<String>,
    agent_id: Option<String>,
) -> bool {
    if state.app_focused
        && let Some(sk) = session_key.as_deref()
        && is_actively_viewing_session(state, sk)
    {
        // 当前在焦且正停在目标会话：静默同步历史，不弹打扰横幅。
        let pane = state.active_tab().layout.focus();
        if !state
            .active_pane()
            .is_some_and(|p| p.lx.chat.request.is_busy())
        {
            state.effects.push(Effect::OpenClawLoadHistory {
                pane,
                session_key: sk.to_string(),
                agent_id,
                silent: false,
            });
        }
        return true;
    }

    if let Some(sk) = session_key.as_ref() {
        let count = state
            .openclaw
            .unread_sessions
            .entry(sk.clone())
            .or_insert(0);
        *count = count.saturating_add(1);
    }

    if state.app_focused {
        // 仅在独立单窗口 lx 模式下允许显示顶部横幅；外层多窗格工作区宿主禁止跨窗格弹出。
        if state.standalone_lx && state.openclaw_config.in_app_alerts {
            let now = Instant::now();
            let id = state.openclaw.alloc_alert_id();
            state.openclaw_alert = Some(OpenClawAlert {
                id,
                title,
                body,
                session_key,
                agent_id,
                created_at: now,
                expires_at: now + ALERT_TTL,
                hovered: false,
            });
        }
    } else if state.openclaw_config.desktop_notifications {
        state
            .effects
            .push(Effect::SendDesktopNotification { title, body });
    }
    true
}

fn is_actively_viewing_session(state: &AppState, session_key: &str) -> bool {
    let focused_panes = state.standalone_lx || state.focused == FocusedContainer::Panes;
    if !focused_panes {
        return false;
    }
    let expected = format_openclaw_session_id(session_key);
    state.active_pane().is_some_and(|pane| {
        pane.view == PaneView::Lx
            && pane.lx.entry == LxEntry::Automation
            && pane.lx.chat.session_id.as_deref() == Some(expected.as_str())
    })
}

/// 顶部应用内提醒横幅一键跳转：切到 `Automation` 并加载目标会话。
pub fn jump_to_openclaw_alert(state: &mut AppState) -> bool {
    let Some(alert) = state.openclaw_alert.take() else {
        return false;
    };
    let target_pane = find_target_lx_pane(state);
    let Some(pane) = target_pane else {
        crate::app::update::show_toast(
            state,
            Toast::new(
                ToastKind::Warning,
                text::OPENCLAW_ALERT_NO_LX_PANE,
                None,
                Instant::now(),
            ),
        );
        return true;
    };

    crate::app::update::set_lx_entry(state, pane, LxEntry::Automation);
    state.set_focus(FocusedContainer::Panes);
    if let Some(sk) = alert.session_key {
        open_session_in_automation_pane(state, pane, &sk, alert.agent_id.as_deref());
    } else if let Some(agent) = alert.agent_id {
        crate::app::update::set_openclaw_agent(state, pane, agent);
    }
    true
}

/// 关闭顶部提醒横幅。
pub fn dismiss_openclaw_alert(state: &mut AppState) -> bool {
    state.openclaw_alert.take().is_some()
}

/// 节拍推进顶部提醒横幅自动过期（hover 时暂停倒计时）。
pub fn tick_openclaw_alert(state: &mut AppState, now: Instant) -> bool {
    if state
        .openclaw_alert
        .as_ref()
        .is_some_and(|alert| !alert.hovered && now >= alert.expires_at)
    {
        state.openclaw_alert = None;
        return true;
    }
    false
}

fn find_target_lx_pane(state: &AppState) -> Option<PaneId> {
    let active_id = state.active_tab().layout.focus();
    if state.is_lx_pane(active_id) {
        return Some(active_id);
    }
    for id in state.active_tab().layout.pane_ids() {
        if state.is_lx_pane(id) {
            return Some(id);
        }
    }
    state
        .all_pane_ids()
        .into_iter()
        .find(|id| state.is_lx_pane(*id))
}

fn open_session_in_automation_pane(
    state: &mut AppState,
    pane: PaneId,
    session_key: &str,
    agent_id: Option<&str>,
) {
    state.openclaw.unread_sessions.remove(session_key);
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
                .sessions
                .iter()
                .find(|s| s.key == session_key)
                .and_then(|s| s.agent_id.clone())
        })
        .or_else(|| super::openclaw::session::extract_agent_id_from_session_key(session_key));
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.chat.loading_session = true;
        target.lx.openclaw.pending_load_session_key = Some(session_key.to_string());
        target.lx.openclaw.pending_load_agent_id = resolved_agent.clone();
    }
    state.effects.push(Effect::OpenClawLoadHistory {
        pane,
        session_key: session_key.to_string(),
        agent_id: resolved_agent,
        silent: false,
    });
    crate::app::update::chat::refresh_lx_status(state, pane);
}

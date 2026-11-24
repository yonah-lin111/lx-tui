//! Hybrid 外部 ACP Agent 状态更新：列表加载、增量投影、工具卡片回填与手动停止。
//!
//! 保持纯状态转换：只写 `Lx.external_agents` / `ToolDetailView::Hybrid` 并入队 `Effect`，
//! 不直接触碰进程或 SQLite。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ExternalAgentRunView, Lx, TaskTab, ToolDetailView, ToolStatus,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::hybrid::ExternalAgentItemView;
use crate::tiling::PaneId;
use crate::ui::text;

/// 标记本窗格 `hybrid_agent` 工具卡片待按最新外部运行态回填。
pub fn request_external_cards_refresh(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    target.lx.external_agents.cards_dirty = true;
}

/// 每帧绘制前对账一次：把所有置脏窗格的外部 Agent 实时活动/终态同步到对应工具卡片。
pub fn flush_external_cards(state: &mut AppState) -> bool {
    let panes: Vec<PaneId> = state
        .all_pane_ids()
        .into_iter()
        .filter(|pane| {
            state
                .pane_anywhere(*pane)
                .is_some_and(|target| target.lx.external_agents.cards_dirty)
        })
        .collect();
    let mut changed = false;
    for pane in panes {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            changed |= refresh_external_cards(&mut target.lx);
        }
    }
    changed
}

/// 若 `external_agents.cards_dirty` 置位，将内存中的外部实例状态/实时摘要/汇报回填到
/// 主聊天历史对应的 `ToolDetailView::Hybrid` 卡片。
pub fn refresh_external_cards(lx: &mut Lx) -> bool {
    if !lx.external_agents.cards_dirty {
        return false;
    }
    lx.external_agents.cards_dirty = false;
    let runs = &lx.external_agents.runs;
    let mut changed = false;

    for message in &mut lx.chat.messages {
        for step in &mut message.steps {
            let AssistantStepView::Tool { call, .. } = step else {
                continue;
            };
            let Some(ToolDetailView::Hybrid(view)) = call.detail.as_deref_mut() else {
                continue;
            };
            if matches!(
                view.action.as_str(),
                "spawn" | "send" | "resume" | "interrupt" | "close"
            ) && let Some(target_id) = view.agent_id.as_deref()
                && let Some(run) = runs
                    .iter()
                    .find(|run| run.agent_id == target_id || run.short_id() == target_id)
            {
                let next_status = run.status.as_str();
                if view.status.as_deref() != Some(next_status) {
                    view.status = Some(next_status.to_string());
                    changed = true;
                }
                if view.live_activity != run.live_activity {
                    view.live_activity = run.live_activity.clone();
                    changed = true;
                }
                if view.title.as_deref().unwrap_or("").is_empty() && !run.title.is_empty() {
                    view.title = Some(run.title.clone());
                    changed = true;
                }
                if run.last_report.is_some() && view.report != run.last_report {
                    view.report = run.last_report.clone();
                    changed = true;
                }
                if run.error_message.is_some() && view.error != run.error_message {
                    view.error = run.error_message.clone();
                    changed = true;
                }
            }

            if view.action == "wait"
                && matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
            {
                if view.agents.is_empty() && !view.targets.is_empty() {
                    let mut items = Vec::new();
                    for target_id in &view.targets {
                        if let Some(run) = runs
                            .iter()
                            .find(|run| run.agent_id == *target_id || run.short_id() == *target_id)
                        {
                            items.push(item_view_from_run(run));
                        }
                    }
                    if !items.is_empty() {
                        view.agents = items;
                        changed = true;
                    }
                } else {
                    for item in &mut view.agents {
                        if let Some(run) = runs.iter().find(|run| run.agent_id == item.agent_id) {
                            let next = item_view_from_run(run);
                            if *item != next {
                                *item = next;
                                changed = true;
                            }
                        }
                    }
                }
                if view.agents.len() == 1 {
                    if view.agents[0].report.is_some() && view.report != view.agents[0].report {
                        view.report = view.agents[0].report.clone();
                        changed = true;
                    }
                    if view.agents[0].error.is_some() && view.error != view.agents[0].error {
                        view.error = view.agents[0].error.clone();
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

fn item_view_from_run(run: &ExternalAgentRunView) -> ExternalAgentItemView {
    ExternalAgentItemView {
        agent_id: run.agent_id.clone(),
        provider: run.provider.clone(),
        title: run.title.clone(),
        status: run.status.as_str().to_string(),
        acp_session_id: Some(run.acp_session_id.clone()),
        cwd: run.cwd.clone(),
        model: run.model.clone(),
        live_activity: run.live_activity.clone(),
        report: run.last_report.clone(),
        error: run.error_message.clone(),
    }
}

/// 批量回填当前会话的外部 ACP Agent 列表（会话加载 / 打开 `TaskTab::External` 回投）。
pub fn apply_external_runs_loaded(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    runs: Vec<ExternalAgentRunView>,
) -> bool {
    {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if target.lx.chat.session_id.as_deref() != Some(session_id) {
            return false;
        }
        target.lx.external_agents.runs = runs;
        target.lx.external_agents.cards_dirty = true;
        let selected_valid = target
            .lx
            .external_agents
            .selected_id
            .as_deref()
            .is_some_and(|id| target.lx.external_agents.by_agent(id).is_some());
        if !selected_valid {
            target.lx.external_agents.selected_id = target
                .lx
                .external_agents
                .runs
                .first()
                .map(|run| run.agent_id.clone());
        }
        let external_snapshot = target.lx.external_agents.clone();
        if let Some(page) = target.lx.task.as_mut() {
            page.sync_external_window(&external_snapshot);
            if let Some(focus_id) = page.external_focus.take()
                && target.lx.external_agents.by_agent(&focus_id).is_some()
            {
                target.lx.external_agents.selected_id = Some(focus_id);
                let external_snapshot = target.lx.external_agents.clone();
                page.sync_external_window(&external_snapshot);
            }
        }
        target.lx.sync_mention_external_runs();
    }
    super::refresh_lx_status(state, pane);
    true
}

/// 插入或更新单条外部 ACP Agent 运行视图（ACP 流式更新 / 状态转换 / 结束回投）。
pub fn apply_external_run_update(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    run: ExternalAgentRunView,
) -> bool {
    {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if target.lx.chat.session_id.as_deref() != Some(session_id) {
            return false;
        }
        let agent_id = run.agent_id.clone();
        target.lx.external_agents.upsert_run(run);
        if target.lx.external_agents.selected_id.is_none() {
            target.lx.external_agents.selected_id = Some(agent_id);
        }
        let external_snapshot = target.lx.external_agents.clone();
        if let Some(page) = target.lx.task.as_mut() {
            page.sync_external_window(&external_snapshot);
        }
        target.lx.sync_mention_external_runs();
    }
    super::refresh_lx_status(state, pane);
    true
}

/// `TaskTab::External` 停止当前高亮外部实例（按 `x`）。
pub fn stop_selected_external_agent(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_ref() else {
        return false;
    };
    if page.tab != TaskTab::External {
        return false;
    }
    let Some(run) = page
        .selected_external(&target.lx.external_agents)
        .or_else(|| {
            target
                .lx
                .external_agents
                .selected_id
                .as_deref()
                .and_then(|id| target.lx.external_agents.by_agent(id))
        })
    else {
        return false;
    };
    if !run.is_active() {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                text::LX_TASK_SELECTED_EXTERNAL_NOT_RUNNING,
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return false;
    }
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        return false;
    };
    let agent_id = run.agent_id.clone();
    let label = if run.title.trim().is_empty() {
        run.short_id().to_string()
    } else {
        run.title.clone()
    };
    state.effects.push(Effect::StopExternalAgents {
        pane,
        session_id,
        agent_id: Some(agent_id),
    });
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Default,
            text::stopping_external_agent(&label),
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}

/// 打开/切到 `TaskTab::External` 时若列表为空则请求加载外部实例。
pub(crate) fn ensure_external_loaded(state: &mut AppState, pane: PaneId) {
    let Some((is_external, empty, session_id)) = state.pane_anywhere(pane).map(|target| {
        (
            target.lx.is_external_tab(),
            target.lx.external_agents.is_empty(),
            target.lx.chat.session_id.clone(),
        )
    }) else {
        return;
    };
    if !is_external {
        return;
    }
    ensure_external_selection(state, pane);
    if empty && let Some(session_id) = session_id {
        state
            .effects
            .push(Effect::LoadExternalAgents { pane, session_id });
    }
}

/// 保证 `TaskTab::External` 稳定选中落到有效项上。
pub(crate) fn ensure_external_selection(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    if !target.lx.is_external_tab() {
        return;
    }
    let stale = target
        .lx
        .external_agents
        .selected_id
        .as_deref()
        .is_some_and(|id| target.lx.external_agents.by_agent(id).is_none());
    if target.lx.external_agents.selected_id.is_none() || stale {
        target.lx.external_agents.selected_id = target
            .lx
            .external_agents
            .runs
            .first()
            .map(|run| run.agent_id.clone());
    }
    let external_snapshot = target.lx.external_agents.clone();
    if let Some(page) = target.lx.task.as_mut() {
        page.sync_external_window(&external_snapshot);
    }
}

/// 选中 `TaskTab::External` 指定下标的外部实例。
pub fn select_task_external(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(run) = target.lx.external_agents.runs.get(index) else {
        return false;
    };
    let agent_id = run.agent_id.clone();
    let changed = target.lx.external_agents.selected_id.as_deref() != Some(agent_id.as_str());
    target.lx.external_agents.selected_id = Some(agent_id);
    let external_snapshot = target.lx.external_agents.clone();
    if let Some(page) = target.lx.task.as_mut() {
        page.sync_external_window(&external_snapshot);
        page.external_scroll = 0;
    }
    changed
}

/// 滚动 `TaskTab::External` 上半区详情视口。
pub fn scroll_external_detail(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    let Some(page) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
    else {
        return false;
    };
    if page.tab != TaskTab::External {
        return false;
    }
    let next = (page.external_scroll as isize).saturating_add(delta).max(0) as usize;
    if next == page.external_scroll {
        return false;
    }
    page.external_scroll = next;
    true
}

/// `TaskTab::External` 键盘路由：上下选实例、左右切 Tab、PgUp/PgDn 滚动详情、`x` 停止选中实例、`Esc` 返回。
pub(crate) fn apply_external_list_input(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) {
    use crate::app::actions::LxInput;
    match command {
        LxInput::PageUp => {
            scroll_external_detail(state, pane, -10);
        }
        LxInput::PageDown => {
            scroll_external_detail(state, pane, 10);
        }
        LxInput::Escape => {
            super::close_task_page(state, pane);
        }
        LxInput::Up | LxInput::Down => {
            let delta = if command == LxInput::Up { -1 } else { 1 };
            let len = state
                .pane_anywhere(pane)
                .map_or(0, |target| target.lx.external_agents.runs.len());
            let moved = state.pane_mut_anywhere(pane).is_some_and(|target| {
                let moved = target
                    .lx
                    .task
                    .as_mut()
                    .is_some_and(|page| page.move_active_len(len, delta));
                if moved && let Some(page) = target.lx.task.as_mut() {
                    page.external_scroll = 0;
                    if let Some(run) = page.selected_external(&target.lx.external_agents) {
                        target.lx.external_agents.selected_id = Some(run.agent_id.clone());
                    }
                }
                moved
            });
            if moved {
                crate::app::update::clear_lx_selection_for(state, pane);
            }
        }
        LxInput::Left => {
            crate::app::update::pane::cycle_task_tab(state, pane, -1);
        }
        LxInput::Right => {
            crate::app::update::pane::cycle_task_tab(state, pane, 1);
        }
        LxInput::Char('x') | LxInput::Char('X') | LxInput::StopProcess => {
            stop_selected_external_agent(state, pane);
        }
        _ => {}
    }
}

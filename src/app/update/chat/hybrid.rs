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
            target.lx.external_agents.selected_id = Some(agent_id.clone());
        }
        let external_snapshot = target.lx.external_agents.clone();
        let updated_run = target.lx.external_agents.by_agent(&agent_id).cloned();
        if let Some(page) = target.lx.task.as_mut() {
            page.sync_external_window(&external_snapshot);
            if let (Some(picker), Some(updated)) = (page.external_models.as_mut(), updated_run)
                && picker.agent_id == updated.agent_id
            {
                picker.current = updated.model.clone();
                if !updated.available_models.is_empty() {
                    picker.options = updated.available_models;
                }
                let len = picker.filtered_indices().len();
                picker.window.clamp(len);
            }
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
        page.external_follow = true;
    }
    changed
}

/// 直接设置 `TaskTab::External` 详情视口顶部偏移；触底时恢复跟随。
pub fn set_external_detail_scroll(
    state: &mut AppState,
    pane: PaneId,
    offset: usize,
    max: usize,
) -> bool {
    let Some(page) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
    else {
        return false;
    };
    if page.tab != TaskTab::External {
        return false;
    }
    page.set_external_detail_scroll(offset, max)
}

/// 按行增量滚动 `TaskTab::External` 详情视口。
///
/// 不知道内容总行数时无法判断是否触底：向上滚动直接退出跟随，向下滚动保持
/// 现有跟随状态；触底恢复由 [`set_external_detail_scroll`] 负责。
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
    let follow = if delta < 0 {
        false
    } else {
        page.external_follow
    };
    let changed = next != page.external_scroll || follow != page.external_follow;
    page.external_scroll = next;
    page.external_follow = follow;
    changed
}

/// 打开选中外部实例的模型选择器。
pub fn open_external_model_picker(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if !target.lx.is_external_tab() {
        return false;
    }
    let Some(run) = target
        .lx
        .task
        .as_ref()
        .and_then(|page| page.selected_external(&target.lx.external_agents))
        .cloned()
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
    if run.available_models.is_empty() {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                text::LX_TASK_EXTERNAL_MODELS_UNAVAILABLE_HINT,
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return false;
    }
    let opened = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
        .is_some_and(|page| page.open_external_models(&run));
    if opened {
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    opened
}

/// 关闭外部实例模型选择器。
pub fn close_external_model_picker(state: &mut AppState, pane: PaneId) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
        .is_some_and(|page| page.close_external_models())
}

/// 移动模型选择器高亮（不循环）。
pub fn move_external_model_selection(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
        .is_some_and(|page| page.move_external_model(delta))
}

/// 滚动模型选择器视口。
pub fn scroll_external_model_list(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
        .is_some_and(|page| {
            page.scroll_external_models(delta, crate::ui::main_content::lx::task::LIST_MAX_SEARCH)
        })
}

/// 直接设置模型选择器视口起点（滚动条拖拽/轨道点击）。
pub fn set_external_model_scroll(state: &mut AppState, pane: PaneId, offset: usize) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
        .is_some_and(|page| {
            page.set_external_models_scroll(
                offset,
                crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
            )
        })
}

/// 过滤输入编辑；返回文本是否变化。
fn edit_external_model_filter(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) -> bool {
    use crate::app::actions::LxInput;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    let Some(picker) = page.external_models.as_mut() else {
        return false;
    };
    let before = (
        picker.filter.text().to_string(),
        picker.filter.cursor(),
        picker.filter.selection(),
    );
    match command {
        LxInput::Char(ch) => picker.filter.insert_char(ch),
        LxInput::Backspace => picker.filter.backspace(),
        LxInput::Delete => picker.filter.delete(),
        LxInput::Left => picker.filter.move_left(),
        LxInput::Right => picker.filter.move_right(),
        LxInput::Home | LxInput::LineStart => picker.filter.move_home(),
        LxInput::End | LxInput::LineEnd => picker.filter.move_end(),
        LxInput::WordLeft => picker.filter.move_word_left(),
        LxInput::WordRight => picker.filter.move_word_right(),
        LxInput::DeleteToLineStart => picker.filter.delete_to_line_start(),
        LxInput::DeleteToLineEnd => picker.filter.delete_to_line_end(),
        LxInput::DeleteWordBackward => picker.filter.delete_word_backward(),
        LxInput::DeleteWordForward => picker.filter.delete_word_forward(),
        LxInput::SelectAll => picker.filter.select_all(),
        LxInput::Undo => {
            picker.filter.undo();
        }
        LxInput::Redo => {
            picker.filter.redo();
        }
        _ => {}
    }
    let changed = before
        != (
            picker.filter.text().to_string(),
            picker.filter.cursor(),
            picker.filter.selection(),
        );
    if changed {
        picker.reset_window();
    }
    changed
}

/// 应用模型选择器当前高亮项（`Enter`）。
pub fn apply_selected_external_model(state: &mut AppState, pane: PaneId) -> bool {
    let position = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.task.as_ref())
        .and_then(|page| page.external_models.as_ref())
        .map(|picker| picker.window.active);
    position.is_some_and(|position| apply_external_model_at(state, pane, position))
}

/// 应用模型选择器过滤后指定位置的模型（鼠标点击）。
pub fn apply_external_model_at(state: &mut AppState, pane: PaneId, position: usize) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        return false;
    };
    let Some(page) = target.lx.task.as_ref() else {
        return false;
    };
    let Some(picker) = page.external_models.as_ref() else {
        return false;
    };
    let Some(option) = picker
        .filtered_indices()
        .get(position)
        .and_then(|index| picker.options.get(*index))
        .cloned()
    else {
        return false;
    };
    let agent_id = picker.agent_id.clone();
    let model = option.value;
    state.effects.push(Effect::SetExternalAgentModel {
        pane,
        session_id,
        agent_id,
        model: model.clone(),
    });
    let _ = close_external_model_picker(state, pane);
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Default,
            format!("Switching model to {model}"),
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}

/// `TaskTab::External` 模型选择器键盘路由。
pub(crate) fn apply_external_model_input(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) {
    use crate::app::actions::LxInput;
    let filter_command = matches!(
        command,
        LxInput::Char(_)
            | LxInput::Backspace
            | LxInput::Delete
            | LxInput::Left
            | LxInput::Right
            | LxInput::Home
            | LxInput::End
            | LxInput::LineStart
            | LxInput::LineEnd
            | LxInput::WordLeft
            | LxInput::WordRight
            | LxInput::DeleteToLineStart
            | LxInput::DeleteToLineEnd
            | LxInput::DeleteWordBackward
            | LxInput::DeleteWordForward
            | LxInput::SelectAll
            | LxInput::Undo
            | LxInput::Redo
    );
    if filter_command {
        if edit_external_model_filter(state, pane, command) {
            crate::app::update::clear_lx_selection_for(state, pane);
        }
        return;
    }
    match command {
        LxInput::Up | LxInput::Down => {
            let delta = if command == LxInput::Up { -1 } else { 1 };
            if move_external_model_selection(state, pane, delta) {
                crate::app::update::clear_lx_selection_for(state, pane);
            }
        }
        LxInput::PageUp => {
            scroll_external_model_list(state, pane, -10);
        }
        LxInput::PageDown => {
            scroll_external_model_list(state, pane, 10);
        }
        LxInput::Enter | LxInput::EnterFolder => {
            apply_selected_external_model(state, pane);
        }
        LxInput::Escape => {
            close_external_model_picker(state, pane);
        }
        _ => {}
    }
}

/// `TaskTab::External` 键盘路由：上下选实例、左右切 Tab、PgUp/PgDn 滚动详情、`x` 停止选中实例、`Esc` 返回。
pub(crate) fn apply_external_list_input(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) {
    use crate::app::actions::LxInput;
    if state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.task.as_ref())
        .is_some_and(|page| page.external_models.is_some())
    {
        apply_external_model_input(state, pane, command);
        return;
    }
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
                    page.external_follow = true;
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
        LxInput::Char('m') | LxInput::Char('M') => {
            open_external_model_picker(state, pane);
        }
        LxInput::Char('x') | LxInput::Char('X') | LxInput::StopProcess => {
            stop_selected_external_agent(state, pane);
        }
        _ => {}
    }
}

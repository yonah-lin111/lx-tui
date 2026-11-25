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

pub use super::hybrid_page::{
    open_external_page, select_task_external_filter, toggle_external_card,
};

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

/// External 列表搜索框编辑；文本变化后按稳定 ID 恢复高亮。
fn edit_external_search(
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
    if page.tab != TaskTab::External {
        return false;
    }
    let before = (
        page.external_search.text().to_string(),
        page.external_search.cursor(),
        page.external_search.selection(),
    );
    match command {
        LxInput::Char(ch) => {
            page.external_search.insert_char(ch);
        }
        LxInput::Backspace => {
            page.external_search.backspace();
        }
        LxInput::Delete => {
            page.external_search.delete();
        }
        LxInput::Left => {
            page.external_search.move_left();
        }
        LxInput::Right => {
            page.external_search.move_right();
        }
        LxInput::Home | LxInput::LineStart => {
            page.external_search.move_home();
        }
        LxInput::End | LxInput::LineEnd => {
            page.external_search.move_end();
        }
        LxInput::WordLeft => {
            page.external_search.move_word_left();
        }
        LxInput::WordRight => {
            page.external_search.move_word_right();
        }
        LxInput::DeleteToLineStart => {
            page.external_search.delete_to_line_start();
        }
        LxInput::DeleteToLineEnd => {
            page.external_search.delete_to_line_end();
        }
        LxInput::DeleteWordBackward => {
            page.external_search.delete_word_backward();
        }
        LxInput::DeleteWordForward => {
            page.external_search.delete_word_forward();
        }
        LxInput::SelectAll => {
            page.external_search.select_all();
        }
        LxInput::Undo => {
            page.external_search.undo();
        }
        LxInput::Redo => {
            page.external_search.redo();
        }
        _ => {}
    }
    let changed = before
        != (
            page.external_search.text().to_string(),
            page.external_search.cursor(),
            page.external_search.selection(),
        );
    if changed {
        sync_external_window_active(state, pane);
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    changed
}

/// 按筛选 + 搜索后的可见序列，把 `selected_id` 映射回稳定高亮位置。
fn sync_external_window_active(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return;
    };
    if page.tab != TaskTab::External {
        return;
    }
    let visible = page.filtered_external_indices(&target.lx.external_agents);
    let position = target
        .lx
        .external_agents
        .selected_id
        .as_deref()
        .and_then(|selected| {
            visible.iter().position(|index| {
                target
                    .lx
                    .external_agents
                    .runs
                    .get(*index)
                    .is_some_and(|run| run.agent_id == selected)
            })
        })
        .unwrap_or(0);
    page.external_window.active = position;
    page.external_window.anchor = position;
    page.external_window.viewport = None;
    if let Some(real) = visible.get(position)
        && let Some(run) = target.lx.external_agents.runs.get(*real)
    {
        target.lx.external_agents.selected_id = Some(run.agent_id.clone());
    }
}

/// 搜索文本被非编辑路径改写后，同步 External 高亮并清掉旧详情选区。
pub fn sync_external_search_selection(state: &mut AppState, pane: PaneId) {
    sync_external_window_active(state, pane);
    crate::app::update::clear_lx_selection_for(state, pane);
}

/// 轮转 External 状态筛选（all → active → done）。
fn cycle_external_filter(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    if page.tab != TaskTab::External {
        return false;
    }
    page.external_filter = page.external_filter.next();
    page.external_window = crate::app::state::lx::slash::PanelWindow::new(0);
    state.task_list_scroll_drag = None;
    sync_external_window_active(state, pane);
    true
}

/// 进入 External 追问编辑态；仅活跃实例可发送。
pub fn enter_external_edit(state: &mut AppState, pane: PaneId) -> bool {
    let agent_id = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let Some(run) = target
            .lx
            .task
            .as_ref()
            .and_then(|page| page.selected_external(&target.lx.external_agents))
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
        run.agent_id.clone()
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.external_agents.selected_id = Some(agent_id.clone());
    if target.lx.external_composer.is_none()
        || target.lx.external_composer_agent.as_deref() != Some(agent_id.as_str())
    {
        target.lx.external_composer = Some(crate::app::state::lx::DetailComposer::new_agent());
        target.lx.external_composer_agent = Some(agent_id.clone());
    }
    if let Some(page) = target.lx.task.as_mut() {
        page.external_edit = Some(agent_id);
    }
    crate::app::update::clear_lx_selection_for(state, pane);
    true
}

/// 退出 External 追问编辑态。
pub fn leave_external_edit(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let left = target
        .lx
        .task
        .as_mut()
        .is_some_and(|page| page.external_edit.take().is_some());
    if left && let Some(composer) = target.lx.external_composer.as_mut() {
        composer.editor_mut().slash = None;
    }
    left
}

/// 提交 External 追问：成功后清空草稿但留在编辑态。
pub fn submit_external_edit(state: &mut AppState, pane: PaneId) -> bool {
    let (agent_id, text, running, active, session_id) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let Some(page) = target.lx.task.as_ref() else {
            return false;
        };
        let Some(agent_id) = page.external_edit.clone() else {
            return false;
        };
        let text = target
            .lx
            .external_composer
            .as_ref()
            .map(|composer| composer.text().trim().to_string())
            .unwrap_or_default();
        let active = target
            .lx
            .external_agents
            .by_agent(&agent_id)
            .is_some_and(|run| run.is_active());
        let running = target
            .lx
            .external_agents
            .by_agent(&agent_id)
            .is_some_and(|run| run.is_running());
        (
            agent_id,
            text,
            running,
            active,
            target.lx.chat.session_id.clone(),
        )
    };
    if text.is_empty() {
        return true;
    }
    if !active {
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
        return true;
    }
    if running {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                text::LX_TASK_EXTERNAL_BUSY,
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return true;
    }
    let Some(session_id) = session_id else {
        return false;
    };
    state.effects.push(Effect::SendExternalAgentPrompt {
        pane,
        session_id,
        agent_id: agent_id.clone(),
        text,
    });
    if let Some(target) = state.pane_mut_anywhere(pane) {
        if let Some(composer) = target.lx.external_composer.as_mut() {
            composer.clear();
        }
        if let Some(page) = target.lx.task.as_mut() {
            page.external_follow = true;
            page.external_scroll = 0;
        }
    }
    true
}

/// External composer 的 `@` 面板路由（与 Agents 追问同款）。
fn apply_external_mention_input(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) -> bool {
    use crate::app::actions::LxInput;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(composer) = target.lx.external_composer.as_mut() else {
        return false;
    };
    let editor = composer.editor_mut();
    if editor.mention_visible() {
        match command {
            LxInput::Left => {
                editor.mention_switch_tab(-1);
                return true;
            }
            LxInput::Right => {
                editor.mention_switch_tab(1);
                return true;
            }
            LxInput::Escape => {
                editor.mention_escape();
                return true;
            }
            LxInput::EnterFolder => {
                let before = editor.revision();
                if !editor.mention_enter_folder() {
                    super::super::pane::apply_editor_edit(editor, command);
                }
                if editor.revision() != before {
                    editor.end_history_browse();
                }
                return true;
            }
            _ => {}
        }
    }
    if editor.mention_open() {
        match command {
            LxInput::Up => {
                editor.mention_move(-1);
                return true;
            }
            LxInput::Down => {
                editor.mention_move(1);
                return true;
            }
            LxInput::Tab | LxInput::Enter => {
                if editor.mention_confirm() {
                    editor.end_history_browse();
                }
                return true;
            }
            _ => {}
        }
    }
    if editor.mention_visible() {
        match command {
            LxInput::Enter | LxInput::Tab => return true,
            _ => {
                let before = editor.revision();
                if super::super::pane::apply_editor_edit(editor, command) {
                    if editor.revision() != before {
                        editor.end_history_browse();
                    }
                    return true;
                }
                return false;
            }
        }
    }
    false
}

/// `TaskTab::External` 编辑态键盘路由：`/` 面板优先，Enter 发送，Esc 返回列表。
fn apply_external_edit_input(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) -> bool {
    use crate::app::actions::LxInput;
    if super::super::chat::composer::apply_slash_input(state, pane, command) {
        return true;
    }
    if apply_external_mention_input(state, pane, command) {
        return true;
    }
    match command {
        LxInput::Escape => {
            leave_external_edit(state, pane);
            true
        }
        LxInput::Enter => submit_external_edit(state, pane),
        _ => {
            let changed = {
                let Some(target) = state.pane_mut_anywhere(pane) else {
                    return false;
                };
                let Some(composer) = target.lx.external_composer.as_mut() else {
                    return false;
                };
                let editor = composer.editor_mut();
                let before = editor.revision();
                let handled = super::super::pane::apply_editor_edit(editor, command);
                if editor.revision() != before {
                    editor.end_history_browse();
                }
                handled
            };
            if changed {
                super::super::chat::refresh_slash_panel(state, pane);
            }
            changed
        }
    }
}

/// `TaskTab::External` 键盘路由：搜索优先、`Tab` 切筛选、`⇧↵` 进入追问、`^d` 停止、`Esc` 清搜索/返回。
pub(crate) fn apply_external_list_input(
    state: &mut AppState,
    pane: PaneId,
    command: crate::app::actions::LxInput,
) {
    use crate::app::actions::LxInput;
    let editing = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.external_editing());
    if editing {
        apply_external_edit_input(state, pane, command);
        return;
    }
    match command {
        LxInput::Char(_)
        | LxInput::Backspace
        | LxInput::Delete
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
        | LxInput::Redo => {
            edit_external_search(state, pane, command);
        }
        LxInput::Left | LxInput::Right => {
            let empty = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.task.as_ref())
                .is_some_and(|page| page.external_search.text().is_empty());
            if empty {
                let delta = if command == LxInput::Left { -1 } else { 1 };
                crate::app::update::pane::cycle_task_tab(state, pane, delta);
            } else {
                edit_external_search(state, pane, command);
            }
        }
        LxInput::Up | LxInput::Down => {
            let delta = if command == LxInput::Up { -1 } else { 1 };
            let len = state.pane_anywhere(pane).map_or(0, |target| {
                target.lx.task.as_ref().map_or(0, |page| {
                    page.filtered_external_indices(&target.lx.external_agents)
                        .len()
                })
            });
            let moved = state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.task.as_mut())
                .is_some_and(|page| page.move_active_len(len, delta));
            if moved {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if let Some(run) = target
                        .lx
                        .task
                        .as_ref()
                        .and_then(|page| page.selected_external(&target.lx.external_agents))
                    {
                        target.lx.external_agents.selected_id = Some(run.agent_id.clone());
                    }
                    if let Some(page) = target.lx.task.as_mut() {
                        page.external_scroll = 0;
                        page.external_follow = true;
                    }
                }
                crate::app::update::clear_lx_selection_for(state, pane);
            }
        }
        LxInput::EnterFolder => {
            enter_external_edit(state, pane);
        }
        LxInput::Enter => {}
        LxInput::Tab => {
            cycle_external_filter(state, pane);
        }
        LxInput::PageUp => {
            scroll_external_detail(state, pane, -10);
        }
        LxInput::PageDown => {
            scroll_external_detail(state, pane, 10);
        }
        LxInput::StopProcess => {
            stop_selected_external_agent(state, pane);
        }
        LxInput::Escape => {
            let cleared = state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.task.as_mut())
                .is_some_and(|page| {
                    if page.external_search.text().is_empty() {
                        false
                    } else {
                        page.external_search.clear();
                        true
                    }
                });
            if cleared {
                sync_external_window_active(state, pane);
            } else {
                super::close_task_page(state, pane);
            }
        }
        _ => {}
    }
}

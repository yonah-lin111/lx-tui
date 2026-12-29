//! External 页面打开与详情折叠交互（从 `hybrid.rs` 拆分）。

use crate::app::effects::Effect;
use crate::app::state::{AgentFilter, AppState, TaskTab};
use crate::tiling::PaneId;

/// 从工具卡片打开 `TaskTab::External` 并定位到指定外部实例。
pub fn open_external_page(state: &mut AppState, pane: PaneId, agent_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(session) = target.lx.chat.session_id.clone() else {
        return false;
    };
    let lx = &mut target.lx;
    let freshly_opened = lx.task.is_none();
    let page = lx
        .task
        .get_or_insert_with(crate::app::state::TaskPage::default);
    if freshly_opened {
        lx.chat.viewport_top = None;
        lx.chat.suppressed_prompt_header = None;
    }
    page.select_tab(TaskTab::External);
    page.external_search.clear();
    page.external_filter = crate::app::state::AgentFilter::All;
    target.lx.external_agents.selected_id = Some(agent_id.to_string());
    let snapshot = target.lx.external_agents.clone();
    if let Some(page) = target.lx.task.as_mut() {
        page.external_rows_dirty = true;
        page.sync_external_window(&snapshot);
        page.external_focus = Some(agent_id.to_string());
    }
    state.effects.push(Effect::LoadExternalAgents {
        pane,
        session_id: session,
    });
    crate::app::update::clear_lx_selection_for(state, pane);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear_text_selection();
        target.lx.clear_preview_selection();
    }
    true
}

/// 切换 External 详情区的可折叠块（工具 / 思考 / 用户消息）。
pub fn toggle_external_card(
    state: &mut AppState,
    pane: PaneId,
    target: crate::app::state::CardTarget,
) -> bool {
    if let crate::app::state::CardTarget::OpenExternalAgent { agent_id } = &target {
        let agent_id = agent_id.clone();
        return open_external_page(state, pane, &agent_id);
    }
    if let crate::app::state::CardTarget::OpenUrl { url } = target {
        if !url.is_empty() {
            state.effects.push(Effect::OpenBrowser { url });
        }
        crate::app::update::clear_lx_selection_for(state, pane);
        return true;
    }
    let Some(target_pane) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target_pane.lx.task.as_mut() else {
        return false;
    };
    if page.tab != TaskTab::External {
        return false;
    }
    let Some(index) = page.detail_external_index(&target_pane.lx.external_agents) else {
        return false;
    };
    let Some(run) = target_pane.lx.external_agents.runs.get_mut(index) else {
        return false;
    };
    let changed = match target {
        crate::app::state::CardTarget::Tool {
            message_id,
            call_id,
            section,
        } => {
            if !run
                .chat
                .messages
                .iter()
                .any(|message| message.id == message_id && message.tool(&call_id).is_some())
            {
                return false;
            }
            run.chat.toggle_section(&message_id, &call_id, section);
            true
        }
        crate::app::state::CardTarget::ToolMore {
            message_id,
            call_id,
            section,
            expected_shown,
        } => run
            .chat
            .expand_tool_more(&message_id, &call_id, section, expected_shown),
        crate::app::state::CardTarget::Thinking {
            message_index,
            step_index,
        } => {
            let is_reasoning = run
                .chat
                .messages
                .get(message_index)
                .and_then(|message| message.steps.get(step_index))
                .is_some_and(|step| {
                    matches!(
                        step,
                        crate::app::state::AssistantStepView::Part { part, .. }
                            if part.kind == crate::chat::events::PartKind::Reasoning
                    )
                });
            if !is_reasoning {
                return false;
            }
            run.chat.toggle_reasoning(message_index, step_index);
            true
        }
        crate::app::state::CardTarget::Shell {
            message_id,
            section,
        } => run
            .chat
            .toggle_section(&message_id, crate::app::state::SHELL_SLOT, section),
        crate::app::state::CardTarget::Report {
            message_id,
            agent_id,
            more,
        } => {
            let slot = format!("report:{agent_id}");
            if more {
                run.chat.expand_report_more(&message_id, &slot);
            } else if !run.chat.toggle_detail(&message_id, &slot) {
                run.chat.clear_report_expand(&message_id, &slot);
            }
            true
        }
        crate::app::state::CardTarget::UserMessage { message_id } => {
            run.chat.toggle_user_message_expanded(&message_id)
        }
        crate::app::state::CardTarget::UserPaste {
            message_id,
            paste_id,
            occurrence,
        } => {
            run.chat
                .toggle_user_paste(&message_id, paste_id, occurrence);
            true
        }
        crate::app::state::CardTarget::ToolSummary {
            message_id,
            anchor_call_id,
        } => run.chat.toggle_summary_group(&message_id, &anchor_call_id),
        _ => false,
    };
    if changed {
        page.external_rows_dirty = true;
        if page.external_follow && page.external_total_rows > 0 && page.external_visible > 0 {
            page.external_scroll = page
                .external_total_rows
                .saturating_sub(page.external_visible);
            page.external_follow = false;
        }
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    changed
}

/// 点击 External 筛选胶囊：设置筛选并重置高亮。
pub fn select_task_external_filter(
    state: &mut AppState,
    pane: PaneId,
    filter: AgentFilter,
) -> bool {
    let changed = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let Some(page) = target.lx.task.as_mut() else {
            return false;
        };
        if page.tab != TaskTab::External || page.external_filter == filter {
            return false;
        }
        page.external_filter = filter;
        page.external_window = crate::app::state::lx::slash::PanelWindow::new(0);
        true
    };
    if changed {
        super::hybrid::sync_external_search_selection(state, pane);
        state.task_list_scroll_drag = None;
    }
    changed
}

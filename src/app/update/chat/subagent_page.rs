//! Agents 面板交互更新：打开面板、切选子 agent、懒加载、折叠卡片、详情滚动与停止。

use crate::app::state::{AppState, CardTarget};
use crate::tiling::PaneId;

/// 打开 Agents 面板并定位到指定 agent；列表尚未回投时留下一次性定位请求。
pub fn open_agent_page(state: &mut AppState, pane: PaneId, agent_id: &str) -> bool {
    let (opened, session) = {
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
        page.select_tab(crate::app::state::TaskTab::Agents);
        // 同 tab 打开链接时 `select_tab` 会提前返回：必须显式退出旧 composer
        // 并清空搜索，否则详情已切到子 agent，发送/停止仍落在旧 agent 上。
        page.agent_edit = None;
        page.agents_search.clear();
        page.agents_loading = lx.agents.runs.is_empty();
        page.sync_agent_window(&lx.agents);
        page.agents_focus = Some(agent_id.to_string());
        lx.btw.editing = false;
        lx.btw.search.clear();
        let focused = consume_agent_focus(lx);
        (focused || lx.task.is_some(), session)
    };
    // Agents 列表按需从 DB 回投；请求是幂等的。
    state
        .effects
        .push(crate::app::effects::Effect::ListSubagents {
            pane,
            parent_session: session,
        });
    crate::app::update::clear_lx_selection_for(state, pane);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear_text_selection();
        target.lx.clear_preview_selection();
    }
    opened
}

/// 消费 `TaskPage.agents_focus`：找到对应 run 就切高亮并贴尾。
pub(super) fn consume_agent_focus(lx: &mut crate::app::state::Lx) -> bool {
    let Some(agent_id) = lx.task.as_ref().and_then(|page| page.agents_focus.clone()) else {
        return false;
    };
    let Some(index) = lx.agents.runs.iter().position(|run| {
        crate::chat::agent::matches_agent_target(
            &run.agent_id,
            run.nickname.as_deref(),
            Some(run.agent_path.as_str()),
            crate::chat::agent::ROOT_AGENT_PATH,
            &agent_id,
        )
    }) else {
        return false;
    };
    let Some(page) = lx.task.as_ref() else {
        return false;
    };
    // 目标被当前筛选隐藏时回退到 all，保证定位后真的可见。
    let mut filter = page.agent_filter;
    let mut position = lx
        .agents
        .visible_indices(filter, page.agents_search.text())
        .iter()
        .position(|real| *real == index);
    if position.is_none() && filter != crate::app::state::AgentFilter::All {
        filter = crate::app::state::AgentFilter::All;
        position = lx
            .agents
            .visible_indices(filter, page.agents_search.text())
            .iter()
            .position(|real| *real == index);
    }
    let Some(position) = position else {
        return false;
    };
    let agent_id = lx.agents.runs[index].agent_id.clone();
    let Some(page) = lx.task.as_mut() else {
        return false;
    };
    page.agents_focus = None;
    page.agent_filter = filter;
    lx.agents.selected_id = Some(agent_id.clone());
    page.agents_window.active = position;
    page.agents_window.anchor = position;
    page.agents_window.viewport = None;
    if let Some(run) = lx.agents.runs.get_mut(index) {
        run.follow = true;
        run.scroll = usize::MAX;
        run.touch_access();
    }
    lx.agents.evict_excess_idle_chats(Some(&agent_id));
    true
}

/// 点击 Agents 列表某一行：切换高亮并把详情贴回最新消息。
///
/// `index` 是 `agents.runs` 的真实下标；筛选视图下先映射到可见位置。
pub fn select_task_agent(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let position = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let Some(page) = target.lx.task.as_ref() else {
            return false;
        };
        if page.tab != crate::app::state::TaskTab::Agents {
            return false;
        }
        let Some(position) = target
            .lx
            .agents
            .visible_indices(page.agent_filter, page.agents_search.text())
            .iter()
            .position(|real| *real == index)
        else {
            return false;
        };
        position
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let clicked_agent_id = target.lx.agents.runs.get(index).map(|r| r.agent_id.clone());
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    if let Some(agent_id) = clicked_agent_id {
        target.lx.agents.selected_id = Some(agent_id);
    }
    page.agents_window.active = position;
    page.agents_window.anchor = position;
    page.agents_focus = None;
    if let Some(run) = target.lx.agents.runs.get_mut(index) {
        run.follow = true;
        run.scroll = usize::MAX;
    }
    ensure_agent_loaded(state, pane, index);
    crate::app::update::clear_lx_selection_for(state, pane);
    true
}

/// 选中 run 后的驻留维护：已加载则刷新访问序，未加载则请求从 DB 懒加载。
fn ensure_agent_loaded(state: &mut AppState, pane: PaneId, index: usize) {
    let pending = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return;
        };
        let Some(run) = target.lx.agents.runs.get_mut(index) else {
            return;
        };
        let agent_id = run.agent_id.clone();
        let child_session = run.child_session_id.clone();
        let loaded = run.loaded;
        if loaded {
            run.touch_access();
        }
        target.lx.agents.evict_excess_idle_chats(Some(&agent_id));
        (!loaded).then_some((agent_id, child_session))
    };
    if let Some((agent_id, child_session)) = pending {
        state
            .effects
            .push(crate::app::effects::Effect::LoadSubagentSession {
                pane,
                agent_id,
                child_session,
            });
    }
}

/// 切换 Agents 详情区某个可折叠块（工具 / 思考 / compact / 汇报）。
///
/// 展开/折叠会改变行数：贴底跟随时先按上一帧的 `total_rows - visible` 钉住视口
/// 并退出跟随，下一轮 `resolve_task_agents_visible` 再按块级锚点补偿；否则展开
/// 视口内的卡片会把底部内容顶出视野。
pub fn toggle_agent_card(state: &mut AppState, pane: PaneId, target: CardTarget) -> bool {
    let Some(target_pane) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target_pane.lx.task.as_ref() else {
        return false;
    };
    if page.tab != crate::app::state::TaskTab::Agents {
        return false;
    }
    if let CardTarget::OpenAgent { agent_id } = &target {
        let agent_id = agent_id.clone();
        return open_agent_page(state, pane, &agent_id);
    }
    if let CardTarget::OpenExternalAgent { agent_id } = &target {
        let agent_id = agent_id.clone();
        return super::hybrid::open_external_page(state, pane, &agent_id);
    }
    if let CardTarget::OpenUrl { url } = target {
        if !url.is_empty() {
            state
                .effects
                .push(crate::app::effects::Effect::OpenBrowser { url });
        }
        crate::app::update::clear_lx_selection_for(state, pane);
        return true;
    }
    let Some(active) = page.detail_agent_index(&target_pane.lx.agents) else {
        return false;
    };
    let Some(run) = target_pane.lx.agents.runs.get_mut(active) else {
        return false;
    };
    let changed = match target {
        CardTarget::Tool {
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
        CardTarget::ToolMore {
            message_id,
            call_id,
            section,
            expected_shown,
        } => run
            .chat
            .expand_tool_more(&message_id, &call_id, section, expected_shown),
        CardTarget::Thinking {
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
        CardTarget::Shell {
            message_id,
            section,
        } => run
            .chat
            .toggle_section(&message_id, crate::app::state::SHELL_SLOT, section),
        CardTarget::Compact { checkpoint_id } => run.compact.toggle(&checkpoint_id),
        CardTarget::ModelSwitch { .. }
        | CardTarget::PermissionSwitch { .. }
        | CardTarget::CwdSwitch { .. }
        | CardTarget::HookEvent { .. }
        | CardTarget::ToolHooks { .. } => false,
        CardTarget::Attachment { .. } | CardTarget::DownloadOriginalImage { .. } => false,
        CardTarget::Recap { message_id } => {
            run.chat
                .toggle_section(&message_id, "recap", crate::app::state::CardSection::Body)
        }
        CardTarget::Usage { message_id } => {
            run.chat
                .toggle_section(&message_id, "usage", crate::app::state::CardSection::Body)
        }
        CardTarget::ContextInjection { message_id } => run.chat.toggle_section(
            &message_id,
            "context_injection",
            crate::app::state::CardSection::Body,
        ),
        CardTarget::BuildApproved { message_id } => run.chat.toggle_section(
            &message_id,
            "build_approved",
            crate::app::state::CardSection::Body,
        ),
        CardTarget::Report {
            message_id,
            agent_id,
            more,
        } => {
            let slot = format!("report:{agent_id}");
            if more {
                run.chat.expand_report_more(&message_id, &slot);
                true
            } else {
                let expanded = run.chat.toggle_detail(&message_id, &slot);
                if !expanded {
                    run.chat.clear_report_expand(&message_id, &slot);
                }
                true
            }
        }
        // 已在函数入口处理；此处只为穷尽匹配。
        CardTarget::OpenAgent { .. }
        | CardTarget::OpenExternalAgent { .. }
        | CardTarget::OpenUrl { .. }
        | CardTarget::UserAction { .. } => false,
        CardTarget::UserMessage { message_id } => {
            run.chat.toggle_user_message_expanded(&message_id)
        }
        CardTarget::UserPaste {
            message_id,
            paste_id,
            occurrence,
        } => {
            run.chat
                .toggle_user_paste(&message_id, paste_id, occurrence);
            true
        }
        CardTarget::ToolSummary {
            message_id,
            anchor_call_id,
        } => run.chat.toggle_summary_group(&message_id, &anchor_call_id),
    };
    if changed {
        // 贴底展开：先钉住上一帧的顶部行，下一轮按锚点补偿；否则底部会被顶走。
        if run.follow && run.visible > 0 && run.total_rows > 0 {
            run.scroll = run.total_rows.saturating_sub(run.visible);
            run.follow = false;
        }
        run.rows_dirty = true;
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    changed
}

/// 详情区滚动（滚轮/PageUp/PageDown），follow 语义对齐主历史。
pub fn scroll_agents_detail(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    if page.tab != crate::app::state::TaskTab::Agents {
        return false;
    }
    let Some(active) = page.detail_agent_index(&target.lx.agents) else {
        return false;
    };
    let Some(run) = target.lx.agents.runs.get_mut(active) else {
        return false;
    };
    let visible = run.visible.max(1);
    let max = run.total_rows.saturating_sub(visible);
    let current = if run.follow { max } else { run.scroll.min(max) };
    let mut next = (current as isize)
        .saturating_add(delta)
        .clamp(0, max as isize) as usize;
    if delta > 0 && next.saturating_add(1) >= max {
        next = max;
    }
    let next_follow = next >= max;
    let moved = next != current || run.follow != next_follow;
    if !moved {
        return false;
    }
    run.scroll = next;
    run.follow = next_follow;
    true
}

/// 直接设置 Agents 详情区顶部行（滚动条点击/拖拽）；语义与
/// [`super::set_lx_history_scroll`] 一致：上限由**滚动条自身几何**给出
/// （`total`/`visible` 来自同一份 `ScrollbarLayout`），不读可能滞后一帧的
/// `run.total_rows` / `run.visible`，否则首次拖拽会被旧上限钳回底部。
pub fn set_task_agents_scroll(
    state: &mut AppState,
    pane: PaneId,
    offset: usize,
    total: usize,
    visible: usize,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    if page.tab != crate::app::state::TaskTab::Agents {
        return false;
    }
    let Some(active) = page.detail_agent_index(&target.lx.agents) else {
        return false;
    };
    let Some(run) = target.lx.agents.runs.get_mut(active) else {
        return false;
    };
    let max = total.saturating_sub(visible.max(1));
    let clamped = offset.min(max);
    let before = run.scroll;
    let was_following = run.follow;
    run.scroll = clamped;
    run.follow = clamped >= max;
    before != clamped || was_following != run.follow
}

/// Agents 面板 `^d`：停止当前高亮的 running 子 agent（事件层沿 `agent_path` 级联停止后代）。
///
/// Esc 只停主轮与正在等待的 wait 回执，所有 running 子 agent 继续跑；
/// 这里按选中项单独停止，partial transcript 留在 Agents 面板，不自动重跑、不起报告轮。
pub fn stop_selected_subagent(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_ref() else {
        return false;
    };
    let Some(run) = page.selected_agent(&target.lx.agents) else {
        return false;
    };
    // 选中的父 run 已结束但仍有后代在跑时，停止操作要沿路径级联下去；
    // 空闲但仍有排队输入同样可停（取消队列后保持 stopped）。
    let has_running_descendant = target.lx.agents.runs.iter().any(|other| {
        other.is_running()
            && crate::chat::agent::is_strict_descendant_path(&run.agent_path, &other.agent_path)
    });
    if !run.is_running() && run.queued_count == 0 && !has_running_descendant {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Default,
                crate::ui::text::LX_TASK_SELECTED_AGENT_NOT_RUNNING,
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return false;
    }
    let agent_id = run.agent_id.clone();
    let name = run.display_identity();
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        return false;
    };
    state
        .effects
        .push(crate::app::effects::Effect::StopSubagentsByUser {
            session_id,
            agent_id: Some(agent_id),
        });
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            crate::ui::text::stopping_agent(&name),
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}

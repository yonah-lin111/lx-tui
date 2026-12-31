//! lx 状态行刷新、会话模型同步、视口锚定与加载动画帧推进。

use crate::app::state::AppState;
use crate::tiling::PaneId;

use super::{STOP_ARM_WINDOW, web};

/// 当窗格既无主轮流式/本地命令、也无后台子 agent / 外部 ACP agent 在跑时，
/// 立即清空残留的 `loading_display`（单窗格进入空闲后事件循环不再触发 `advance_lx_loading`）。
fn clear_idle_loading_display(lx: &mut crate::app::state::Lx) {
    let streaming =
        lx.chat.status.streaming || lx.chat.request.is_busy() || lx.chat.has_running_shell();
    let agents_running = lx.agents.runs.iter().any(|run| run.is_running());
    let external_running = lx.external_agents.running_count() > 0;
    if !streaming && !agents_running && !external_running && lx.chat.loading_display.is_active() {
        lx.chat.reset_loading_display();
    }
}

/// 刷新单窗格状态行展示数据（设置页保存、选择变更、usage 到达后调用）。
pub fn refresh_lx_status(state: &mut AppState, pane: PaneId) {
    let is_automation = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == crate::app::state::LxEntry::Automation);
    if is_automation {
        let openclaw = state.openclaw.clone();
        let config = state.openclaw_config.clone();
        if let Some(target) = state.pane_mut_anywhere(pane) {
            super::openclaw::apply_openclaw_status(&openclaw, &config, &mut target.lx);
            clear_idle_loading_display(&mut target.lx);
        }
        super::clear_pane_context_tooltip(state, pane);
        return;
    }
    let models = state.models.clone();
    let mut context_hidden = false;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.refresh_status(&models);
        if target.lx.entry == crate::app::state::LxEntry::AiWeb
            || target
                .lx
                .chat
                .session_id
                .as_deref()
                .is_some_and(web::is_ai_web_session)
        {
            web::apply_ai_web_status(&mut target.lx);
        }
        context_hidden = target.lx.chat.status.input_tokens.is_none();
        clear_idle_loading_display(&mut target.lx);
    }
    if context_hidden {
        super::clear_pane_context_tooltip(state, pane);
    }
}

/// 启动/配置加载后刷新所有窗格状态行。
pub fn refresh_all_lx_status(state: &mut AppState) {
    for pane in state.all_lx_pane_ids() {
        refresh_lx_status(state, pane);
    }
}

/// 记录某窗格所属工作区最近使用的模型；新建 lx 窗格/标签继承。
pub fn remember_workspace_model(
    state: &mut AppState,
    pane: PaneId,
    selection: &crate::config::ai::ModelSelection,
) {
    let Some(index) = state
        .workspaces
        .iter()
        .position(|workspace| workspace.tabs.iter().any(|tab| tab.pane(pane).is_some()))
    else {
        return;
    };
    let workspace = &mut state.workspaces[index];
    if workspace.lx_model.as_ref() != Some(selection) {
        workspace.lx_model = Some(selection.clone());
    }
}

/// 同一会话被多个窗格打开时，把模型选择同步到其它窗格并刷新状态行。
///
/// 只改绑定同一 `session_id` 的窗格；源窗格已由调用方更新。
pub fn sync_session_selection(
    state: &mut AppState,
    source: PaneId,
    session_id: &str,
    selection: &crate::config::ai::ModelSelection,
) {
    let panes = state.all_lx_pane_ids();
    for pane in panes {
        if pane == source {
            continue;
        }
        let needs = state.pane_anywhere(pane).is_some_and(|target| {
            target.lx.chat.session_id.as_deref() == Some(session_id)
                && target.lx.chat.selection.as_ref() != Some(selection)
        });
        if !needs {
            continue;
        }
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.selection = Some(selection.clone());
        }
        remember_workspace_model(state, pane, selection);
        refresh_lx_status(state, pane);
        crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    }
}

/// 刷新当前工作区**当前标签**的 lx 状态行（切/建工作区、切标签后调用）。
///
/// 不遍历后台标签，避免把尚未展示的一次性 `omitted_turns_notice` 刷新掉。
pub fn refresh_active_tab_lx_status(state: &mut AppState) {
    let panes = state.active_tab().layout.pane_ids();
    for pane in panes {
        refresh_lx_status(state, pane);
    }
}

/// 模型偏好（default/recent）变化后，刷新依赖全局兜底的空白 lx 窗格。
///
/// 只刷无消息窗格：它们不可能持有一次性省略提示；有历史的窗格等下一次自身事件刷新。
pub fn refresh_fallback_lx_status(state: &mut AppState) {
    let panes = state.all_lx_pane_ids();
    for pane in panes {
        let needs = state.pane_anywhere(pane).is_some_and(|target| {
            target.view == crate::app::state::PaneView::Lx
                && target.lx.chat.selection.is_none()
                && target.lx.chat.messages.is_empty()
        });
        if needs {
            refresh_lx_status(state, pane);
        }
    }
}

/// 窗格内下一个 generation（单调递增；从窗格计数器取）。
pub(super) fn next_generation(state: &AppState, pane: PaneId) -> u64 {
    state
        .pane_anywhere(pane)
        .map(|target| target.lx.chat.generation_counter)
        .map(|counter| counter.wrapping_add(1))
        .unwrap_or(1)
        .max(1)
}

/// 退出「跟随底部」前把**当前视口顶部行**固化进状态（锚定视口）。
///
/// `follow_bottom = true` 时 `history_scroll` 是过期值（顶部行由 `total - height` 现算）；
/// 切换展开状态前必须用 [`crate::app::state::LxChat::viewport_top`]（上次实际绘制行号）
/// 锚定，否则下一帧按 0 渲染会跳回历史顶部。已在阅读态时无需锚定。
pub fn pin_lx_viewport(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if !target.lx.chat.follow_bottom {
        return false;
    }
    let Some(scroll) = target.lx.chat.viewport_top else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.history_scroll = scroll;
    target.lx.chat.follow_bottom = false;
    true
}

/// 推进侧栏工作区 loading 转轮帧；仅当工作区列表可见且存在 `Working` 徽标时返回 `true`。
pub fn advance_sidebar_loading(state: &mut AppState) -> bool {
    if !state.is_workspace_list_visible() || !state.has_working_workspace_badge() {
        return false;
    }
    state.sidebar_loading_frame = state.sidebar_loading_frame.wrapping_add(1);
    true
}

/// 推进流中窗格的 loading 转轮帧、刷新压缩耗时；返回是否需要重绘。
///
/// 流中/本地命令在跑推进扫描帧与本轮耗时；`/compact` 摘要无流式输出，同样按帧刷新 `elapsed_ms`。
pub fn advance_lx_loading(state: &mut AppState) -> bool {
    let mut changed = false;
    for pane in state.all_lx_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if target.view != crate::app::state::PaneView::Lx {
            continue;
        }
        let streaming = target.lx.chat.status.streaming
            || target.lx.chat.request.is_busy()
            || target.lx.chat.has_running_shell();
        let compacting = target.lx.compact.is_running();
        let web_reporting = target.lx.web_report.is_some();
        let recapping = target.lx.recap.pending.is_some();
        // 仍有子 agent 在跑：推进同一套 loading 帧（Agents 详情动画与等待行）。
        let agents_running = target.lx.agents.runs.iter().any(|run| run.is_running());
        // 仍有外部 ACP agent 在跑：推进同一套 loading 帧（主等待行与 External 详情动画）。
        let external_running = target.lx.external_agents.running_count() > 0;
        // 详情会话（子 agent / BTW 线程）的手动压缩同样没有流式输出，不能依赖
        // 子 agent 自身在跑；否则压缩期间整段界面冻结。
        let detail_animating = target.lx.any_detail_compacting();
        // 超过 300ms 露出的同步 Hook 呼吸态菱形。
        let hooks_animating = target.lx.hooks.has_visible_live_runs();
        // BTW 面板可见时，生成中或线程历史加载中都需要推进帧；关掉面板不空转重绘。
        let btw_running = target.lx.is_btw_tab()
            && target
                .lx
                .btw
                .active_thread()
                .is_some_and(|thread| thread.is_loading() || !thread.loaded);
        // `/resume` 面板打开且存在运行中会话时推进 Braille 旋转帧（关闭或空闲时不空转）。
        let history_running = matches!(
            target.lx.slash.as_ref(),
            Some(crate::app::state::SlashPanel::History(panel))
                if panel.entries.iter().any(|entry| {
                    entry.live_status == Some(crate::daemon::SessionRunStatus::Running)
                })
        );
        if !streaming
            && !compacting
            && !web_reporting
            && !recapping
            && !agents_running
            && !external_running
            && !btw_running
            && !detail_animating
            && !hooks_animating
            && !history_running
        {
            if target.lx.chat.loading_display.is_active() {
                target.lx.chat.reset_loading_display();
            }
            continue;
        }
        // 仅主会话自身挂起等待（主 ask 或主会话沙箱审批）时冻结本轮耗时与 loading 采样，
        // 与回答/审批后的 `compensate_turn_clock` 保持严格对称；外部 ACP 实例的 ask/审批不冻结主轮。
        let main_ask_paused = target
            .lx
            .ask
            .as_ref()
            .is_some_and(|ask| ask.source.is_none());
        let main_approval_paused = target.lx.approvals.iter().any(|approval| {
            approval.external.is_none()
                && approval.request.source.is_none()
                && target.lx.chat.session_id.as_deref() == Some(approval.key.session.as_str())
        });
        let paused = main_ask_paused || main_approval_paused;
        let finishing = matches!(
            target.lx.chat.request,
            crate::app::state::RequestState::Finishing { .. }
        );
        let now_ms = crate::db::now_ms();
        let mut advanced = false;
        // 压缩耗时：摘要请求没有任何流式输出，这一行只有计时能证明它还在跑。
        if compacting {
            target.lx.compact.elapsed_ms = target
                .lx
                .compact
                .started_at_ms
                .map(|started| now_ms.saturating_sub(started).max(0));
            advanced = true;
        }
        if let Some(report) = target.lx.web_report.as_mut() {
            report.elapsed_ms = Some(now_ms.saturating_sub(report.started_at_ms).max(0));
            advanced = true;
        }
        if detail_animating {
            target.lx.tick_detail_compacting(now_ms);
            advanced = true;
        }
        if streaming {
            // 待命超时：提示消失（重新回到普通 `Working`）。
            if target
                .lx
                .chat
                .stop_armed_at
                .is_some_and(|at| at.elapsed() > STOP_ARM_WINDOW)
            {
                target.lx.chat.stop_armed_at = None;
                advanced = true;
            }
            if !paused && !finishing {
                // 本轮耗时：时钟只在这里读（渲染层纯只读），随同一帧刷新。
                target.lx.chat.turn_elapsed_ms = target
                    .lx
                    .chat
                    .turn_started_at_ms
                    .map(|started| now_ms.saturating_sub(started).max(0));
                advanced = true;
            }
        }
        if !paused && ((!finishing && streaming) || agents_running || external_running) {
            let external_count = target.lx.external_agents.running_count();
            let sample_tokens = !finishing && target.lx.chat.status.streaming;
            if target.lx.chat.tick_loading_display(
                now_ms,
                agents_running,
                external_count,
                sample_tokens,
            ) {
                advanced = true;
            }
        }
        // 扫描帧两种场景共用；ask 暂停期间只有压缩、Web 报告、总结、子 agent 或外部 ACP agent 在跑才继续推进。
        if !paused || compacting || web_reporting || recapping || agents_running || external_running
        {
            target.lx.chat.loading_frame = target.lx.chat.loading_frame.wrapping_add(1);
            if agents_running {
                let frame = target.lx.chat.loading_frame;
                for run in &mut target.lx.agents.runs {
                    if run.is_running() {
                        run.chat.loading_frame = frame;
                        run.chat.tick_loading_display(now_ms, false, 0, false);
                    }
                }
            }
            if external_running {
                let frame = target.lx.chat.loading_frame;
                for run in &mut target.lx.external_agents.runs {
                    if run.is_running() {
                        run.chat.loading_frame = frame;
                    }
                }
            }
            advanced = true;
        }
        // BTW 的帧独立推进：主轮次空闲时工具卡片/loading 扫描仍要动。
        if btw_running {
            target.lx.btw.advance_loading_frames();
            if let Some(thread) = target.lx.btw.active_thread_mut()
                && thread.is_loading()
            {
                thread.chat.tick_loading_display(now_ms, false, 0, false);
            }
            advanced = true;
        }
        changed |= advanced;
    }
    changed
}

#[cfg(test)]
mod tests;

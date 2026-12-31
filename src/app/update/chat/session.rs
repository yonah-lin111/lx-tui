//! 会话生命周期：`/new`、`/resume`、重命名与删除。
//!
//! 只改纯状态、只入队效应；DB/HTTP 由事件层执行。展示历史一律由
//! [`super::view::view_message_of`] 把 DB 的 parts 与 tools 按 position 合并成唯一步骤时间线。

use std::time::Instant;

use crate::app::state::lx::slash::SlashPanel;
use crate::app::state::{AppState, ChatMessageView, InputHintLevel};
use crate::app::toast::{Toast, ToastKind};
use crate::config::ai::ModelSelection;
use crate::db::chat::ChatMessage;
use crate::tiling::PaneId;
use crate::ui::text;

use super::{refresh_lx_status, stop_stream, view_message_of};

#[cfg(test)]
pub(crate) use super::slash::finish_model_selection;

/// 若窗格处于待懒加载或正在加载持久化会话态，立即触发按需加载（如有未发 `pending_lazy_load`）
/// 并返回 `true`，阻止在历史加载完成前以空消息列表发送请求或执行会话命令。
pub(crate) fn block_if_session_loading(state: &mut AppState, pane: PaneId, warn: bool) -> bool {
    let Some((pending, loading, session_id)) = state.pane_anywhere(pane).map(|target| {
        (
            target.lx.entry.uses_local_chat() && target.lx.chat.pending_lazy_load,
            target.lx.chat.loading_session,
            target.lx.chat.session_id.clone(),
        )
    }) else {
        return false;
    };
    if !pending && !loading {
        return false;
    }
    if pending && !loading {
        if let Some(session_id) = session_id {
            let wait_git = state
                .workspace_for_pane(pane)
                .is_some_and(|ws| ws.git.is_none() && ws.git_pending);
            if !wait_git {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.pending_lazy_load = false;
                    target.lx.chat.loading_session = true;
                }
                state
                    .effects
                    .push(crate::app::effects::Effect::LoadChatSession {
                        pane,
                        session_id,
                        intent: crate::app::effects::LoadChatIntent::Open,
                    });
            }
        } else if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.pending_lazy_load = false;
        }
    }
    if warn {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_CHAT_SESSION_BUSY,
        );
    }
    true
}

/// `/new`（别名 `/clear`）：解绑当前窗格会话并回到空白草稿；
/// Native / Hybrid 会话由 Daemon 后台继续运行，绝不发送取消信号（仅 `Esc` 中断可停止）。
pub fn new_session(state: &mut AppState, pane: PaneId) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == crate::app::state::LxEntry::Automation)
    {
        return super::openclaw::new_openclaw_session(state, pane);
    }
    // 未生效 steer 不搬进新会话：先提示并清空。
    super::steer::discard_for_session_change(state, pane);
    let Some((reset_ai_web, is_busy)) = state.pane_anywhere(pane).map(|target| {
        let reset_ai_web = target.lx.entry == crate::app::state::LxEntry::AiWeb
            || target
                .lx
                .chat
                .session_id
                .as_deref()
                .is_some_and(super::web::is_ai_web_session);
        (reset_ai_web, target.lx.chat.request.is_busy())
    }) else {
        return false;
    };
    // 仅 AI Web（纯前端内存会话）在 `/new` 时取消在途请求；
    // Native / Hybrid 仅解绑视图，保持后台 Daemon 轮次继续运行直到完成或用户显式按 `Esc` 中断。
    if reset_ai_web && is_busy {
        stop_stream(state, pane);
    }
    super::clear_pane_status_tooltips(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let old_session_id = target.lx.chat.session_id.clone();
    let ai_web_site = target.lx.ai_web_site;
    target.lx.web_report = None;
    target.lx.ai_web_site_focus = false;
    target.lx.ai_web_edit_user_index = None;
    target.lx.ai_web_edit_cloud_files.clear();
    target.lx.ai_web_session_prompt_injected = None;
    target.lx.chat.reset_session_view();
    // 解绑后立即把本窗格请求态归位 `Idle`，以便新会话可直接发起对话且不再把旧流视为本窗格忙碌态。
    target.lx.chat.request = crate::app::state::RequestState::Idle;
    target.lx.chat.status.streaming = false;
    target.lx.pending_actions.clear();
    // 对齐 Codex `/new`：清空旧会话钉住的模型选择，让新会话立即采用磁盘最新的 defaultModel。
    target.lx.chat.selection = None;
    target.lx.reset_session_sandbox_state();
    target.lx.work_mode = crate::chat::work_mode::WorkMode::Build;
    target.lx.work_mode_epoch = 0;
    target.lx.plan_bound_docs.clear();
    target.lx.pending_build_review = None;
    target.lx.plan_doc_review_started = false;
    target.lx.pending_build_panel_open_id = None;
    target.lx.pending_build_after_compact = None;
    target.lx.superseded_build_review_title = None;
    target.lx.btw.clear();
    target.lx.clear_agents();
    target.lx.clear_external_agents();
    if let Some(page) = target.lx.task.as_mut() {
        page.clear_processes();
    }
    target.lx.clear_all_asks();
    target.lx.compact.reset();
    target.lx.model_switch.reset();
    target.lx.cwd_switch.reset();
    target.lx.session_workspace_override = None;
    target.lx.recap.reset();
    target.lx.usage_cards.reset();
    target.lx.hooks.reset_session();
    target.lx.clear_rewind();
    target.lx.strip_report_chips();
    target.lx.text_paste_cancel();
    target.lx.clear_expanded_pastes();
    if state
        .pending_session_move
        .as_ref()
        .is_some_and(|pending| pending.pane == pane)
    {
        state.pending_session_move = None;
    }
    if let Some(old_session) = old_session_id {
        state
            .effects
            .push(crate::app::effects::Effect::CancelExternalAgents {
                pane: Some(pane),
                session_id: old_session,
                agent_id: None,
            });
    }
    crate::app::update::clear_lx_selection_for(state, pane);
    crate::app::update::sync_lx_mention_root(state, pane);
    if reset_ai_web {
        state
            .effects
            .push(crate::app::effects::Effect::ResetAiWebSession { site: ai_web_site });
    } else {
        state
            .effects
            .push(crate::app::effects::Effect::ReloadDiskConfig { pane });
    }
    refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// `/subagents`（别名 `/agents`）：打开后台任务页并直接落在 `Agents` 页签。
///
/// 与 [`open_agent_page`](super::open_agent_page) 同一数据流：先建页面骨架，
/// 再请求事件层回投本会话的子 agent 列表（历史会话也能看到）。
pub fn open_subagents_page(state: &mut AppState, pane: PaneId) -> bool {
    if !super::open_task_page(state, pane) {
        return false;
    }
    let session = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if let Some(page) = target.lx.task.as_mut() {
            page.select_tab(crate::app::state::TaskTab::Agents);
            // 同 tab 调用 `/subagents` 时也要回到列表态，不能让旧 composer/搜索
            // 继续截获输入。
            page.agent_edit = None;
            page.agents_search.clear();
            page.agents_loading = target.lx.agents.runs.is_empty();
            page.sync_agent_window(&target.lx.agents);
        }
        target.lx.btw.editing = false;
        target.lx.btw.search.clear();
        target.lx.chat.session_id.clone()
    };
    if let Some(parent_session) = session {
        state
            .effects
            .push(crate::app::effects::Effect::ListSubagents {
                pane,
                parent_session,
            });
    }
    crate::app::update::clear_lx_selection_for(state, pane);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear_text_selection();
        target.lx.clear_preview_selection();
    }
    true
}

/// 历史列表回投：填充 `/resume` 面板。
///
/// 当前窗格已绑定的会话打上 `❯` 标记，并作为高亮与窗口定位目标
/// （`PanelWindow::new(active)` 的最小滚动语义：它在视口外时会被拉进视口）。
pub fn on_history_listed(
    state: &mut AppState,
    pane: PaneId,
    entries: Vec<crate::app::state::lx::slash::HistoryEntry>,
) -> bool {
    let local_busy = collect_local_busy_sessions(state);
    let daemon_active = state.daemon.active_sessions.clone();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let bound = target.lx.chat.session_id.clone();
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    panel.loading = false;
    panel.entries = entries;
    panel.sync_live_statuses(&daemon_active, &local_busy);
    panel.partition_favorites_stably();
    panel.current = bound.as_deref().and_then(|session_id| {
        panel
            .entries
            .iter()
            .position(|entry| entry.session_id == session_id)
    });
    panel.now_ms = crate::db::now_ms();
    // 列表回投保留当前过滤词重算视图索引（打开时过滤词为空即恒等全量视图）。
    let query = panel.filter.clone();
    panel.refilter(&query);
    let active = panel
        .current
        .and_then(|index| panel.filtered.iter().position(|item| *item == index))
        .unwrap_or(0);
    panel.window = crate::app::state::lx::slash::PanelWindow::new(active);
    true
}

/// 收集当前进程内正在流式生成的全部 `session_id`（与 Daemon 活跃态合并驱动 `/resume` 状态槽）。
pub(crate) fn collect_local_busy_sessions(state: &AppState) -> std::collections::HashSet<String> {
    state
        .all_lx_pane_ids()
        .into_iter()
        .filter_map(|id| {
            let pane = state.pane_anywhere(id)?;
            pane.lx
                .chat
                .request
                .is_busy()
                .then(|| pane.lx.chat.session_id.clone())
                .flatten()
        })
        .collect()
}

/// 恢复会话：绑定当前窗格并重建展示历史（DB 行转视图）。
///
/// 本地 Native / Hybrid 会话由共享 Daemon / 后台会话协调托管：
/// - `/resume` 切换会话永不停止当前进行中的对话；
/// - 允许多个窗格与多个终端同时打开同一运行中会话并协同挂载实时进度。
pub fn resume_session(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    let is_openclaw = crate::app::state::is_openclaw_session(session_id)
        || state
            .pane_anywhere(pane)
            .is_some_and(|p| p.lx.entry == crate::app::state::LxEntry::Automation);
    let is_ai_web = super::web::is_ai_web_session(session_id)
        || state
            .pane_anywhere(pane)
            .is_some_and(|p| p.lx.entry == crate::app::state::LxEntry::AiWeb);

    // 非 Daemon 托管入口（AiWeb / OpenClaw）保留原跨窗格互斥语义。
    if is_openclaw || is_ai_web {
        let occupied = state
            .all_lx_pane_ids()
            .into_iter()
            .filter(|other| *other != pane)
            .any(|other| {
                state.pane_anywhere(other).is_some_and(|p| {
                    p.lx.chat.session_id.as_deref() == Some(session_id)
                        && p.lx.chat.request.is_busy()
                })
            });
        if occupied {
            show_lx_hint(
                state,
                pane,
                InputHintLevel::Error,
                text::LX_CHAT_SESSION_BUSY,
            );
            return true;
        }
    }
    if is_openclaw {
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
        let (gateway_id, session_key) =
            super::openclaw::parse_openclaw_session_in_state(state, session_id)
                .map(|(gw, key)| (gw, key.to_string()))
                .unwrap_or_else(|| {
                    let gw = state
                        .pane_anywhere(pane)
                        .map(|p| super::openclaw::resolved_gateway_id(state, &p.lx))
                        .unwrap_or_else(|| {
                            state.openclaw.default_gateway_id(&state.openclaw_config)
                        });
                    (gw, session_id.to_string())
                });
        let current_agent_id = state
            .pane_anywhere(pane)
            .filter(|p| super::openclaw::resolved_gateway_id(state, &p.lx) == gateway_id)
            .map(|p| super::openclaw::resolved_agent_id(state, &p.lx));
        let target_agent_id = state
            .openclaw
            .gateway(&gateway_id)
            .and_then(|gw| gw.sessions.iter().find(|row| row.key == session_key))
            .and_then(|row| {
                row.agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| super::openclaw::session::extract_agent_id_from_session_key(&session_key))
            .or(current_agent_id)
            .unwrap_or_else(|| {
                state
                    .openclaw
                    .default_agent_id_for(&gateway_id, &state.openclaw_config)
            });
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.chat.loading_session = true;
            target.lx.openclaw.pending_load_gateway_id = Some(gateway_id.clone());
            target.lx.openclaw.pending_load_session_key = Some(session_key.clone());
            target.lx.openclaw.pending_load_agent_id = Some(target_agent_id.clone());
            target.lx.openclaw.pending_load_fallback_create = false;
        }
        state
            .effects
            .push(crate::app::effects::Effect::OpenClawLoadHistory {
                gateway_id,
                pane,
                session_key,
                agent_id: Some(target_agent_id),
                silent: false,
                fallback_new_session_on_missing: false,
            });
        return true;
    }
    // 若目标正是本窗格当前正在运行中的同一会话，仅关闭 `/resume` 面板并按需拉取一次快照，
    // 绝不把 `loading_session` 置 `true` 后又被 `on_session_loaded_full` 提前返回卡死。
    if !is_ai_web
        && state.pane_anywhere(pane).is_some_and(|p| {
            p.lx.chat.session_id.as_deref() == Some(session_id) && p.lx.chat.request.is_busy()
        })
    {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        if state.daemon.active_sessions.contains_key(session_id) {
            state
                .effects
                .push(crate::app::effects::Effect::RequestDaemonSessionSnapshot {
                    pane: Some(pane),
                    session_id: session_id.to_string(),
                });
        }
        return true;
    }

    state
        .effects
        .push(crate::app::effects::Effect::LoadChatSession {
            pane,
            session_id: session_id.to_string(),
            intent: crate::app::effects::LoadChatIntent::Open,
        });
    // 面板先行关闭并解绑当前窗格的本地挂载视图（不停止 Daemon 后台轮次）。
    detach_pane_view_for_switch(state, pane, session_id);
    true
}

/// 切换会话前仅清理本窗格的本地展示与挂载态，绝不发送 `CancelChatStream`。
fn detach_pane_view_for_switch(state: &mut AppState, pane: PaneId, next_session_id: &str) {
    let session_changed = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.session_id.as_deref() != Some(next_session_id));
    if session_changed {
        super::steer::discard_for_session_change(state, pane);
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.web_report = None;
        target.lx.ai_web_site_focus = false;
        target.lx.ai_web_edit_user_index = None;
        target.lx.ai_web_edit_cloud_files.clear();
        target.lx.chat.loading_session = true;
        if session_changed {
            target.lx.approvals.clear();
            target.lx.clear_all_asks();
            target.lx.pending_build_after_compact = None;
            target.lx.chat.request = crate::app::state::RequestState::Idle;
            target.lx.chat.status.streaming = false;
        }
    }
}

/// 会话加载回投：重建消息视图与模型选择。
///
/// 同时恢复**上下文占用**：按 codex 口径取最近一次带用量的 assistant 轮次
/// （其输入 + 输出 token 近似下一轮请求的输入），因此重开历史会话不再显示空上下文。
pub fn on_session_loaded(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    messages: &[ChatMessage],
    selection: Option<ModelSelection>,
) -> bool {
    on_session_loaded_full(state, pane, session_id, messages, &[], 0, selection)
}

/// 带独立撤销提示与会话 revision 的会话加载（显式打开，生产与测试兼容入口）。
pub fn on_session_loaded_full(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    messages: &[ChatMessage],
    notices: &[crate::db::chat::NoticeRecord],
    revision: i64,
    selection: Option<ModelSelection>,
) -> bool {
    on_session_loaded_with_intent(
        state,
        pane,
        session_id,
        messages,
        notices,
        revision,
        selection,
        &crate::app::effects::LoadChatIntent::Open,
    )
}

/// 按意图加载会话：`Open` 重置窗格并跟底；`Reconcile` 校验绑定/代次/修订后静默合并，保留阅读位置与在途态。
#[allow(clippy::too_many_arguments)]
pub fn on_session_loaded_with_intent(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    messages: &[ChatMessage],
    notices: &[crate::db::chat::NoticeRecord],
    revision: i64,
    selection: Option<ModelSelection>,
    intent: &crate::app::effects::LoadChatIntent,
) -> bool {
    let is_reconcile = matches!(
        intent,
        crate::app::effects::LoadChatIntent::Reconcile { .. }
    );
    let next_revision = u64::try_from(revision).unwrap_or(0);
    if let crate::app::effects::LoadChatIntent::Reconcile {
        expected_generation,
        min_revision,
    } = intent
    {
        let valid = state.pane_anywhere(pane).is_some_and(|target| {
            target.lx.chat.session_id.as_deref() == Some(session_id)
                && target.lx.chat.generation_counter == *expected_generation
                && !target.lx.chat.request.is_busy()
                && next_revision >= target.lx.chat.revision
                && min_revision.is_none_or(|min| next_revision >= min)
        });
        if !valid {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.chat.loading_session = false;
                target.lx.chat.pending_lazy_load = false;
            }
            return false;
        }
    }
    let models = state.models.clone();
    let project_root = state.chat_project_root_for_pane(pane);
    let session_changed = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.session_id.as_deref() != Some(session_id));
    if session_changed {
        // 未生效 steer 不搬进新会话：先提示并清空；同时清掉旧会话的费用 hover tooltip。
        super::steer::discard_for_session_change(state, pane);
        super::clear_pane_status_tooltips(state, pane);
    }
    if !session_changed
        && state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.chat.request.is_busy())
    {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.loading_session = false;
            target.lx.chat.pending_lazy_load = false;
        }
        return false;
    }
    // 同会话内存全放行（`sandbox_allow_all`）按 `session_id` 在进程内跨窗格共享：
    // 若其他存活窗格已对该会话开启全放行，新加载窗格在复位后立即继承，避免多窗格状态撕裂。
    let inherited_allow_all = session_changed
        && state
            .all_lx_pane_ids()
            .into_iter()
            .filter(|other| *other != pane)
            .any(|other| {
                state.pane_anywhere(other).is_some_and(|p| {
                    p.lx.chat.session_id.as_deref() == Some(session_id) && p.lx.sandbox_allow_all
                })
            });
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.loading_session = false;
    target.lx.chat.pending_lazy_load = false;
    if !is_reconcile {
        // 显式打开递进本地代次：使此前排队的同会话静默对账（含 `/new` 后重开同 ID）自动作废。
        target.lx.chat.generation_counter = target.lx.chat.generation_counter.wrapping_add(1);
    }
    if session_changed {
        // Agents 面板属于会话：不清理会把上一会话的 run、计数和 ^d 目标带过来。
        target.lx.reset_session_sandbox_state();
        target.lx.work_mode = crate::chat::work_mode::WorkMode::Build;
        target.lx.work_mode_epoch = 0;
        target.lx.plan_bound_docs.clear();
        target.lx.pending_build_review = None;
        target.lx.pending_build_after_compact = None;
        target.lx.superseded_build_review_title = None;
        target.lx.cwd_switch.reset();
        target.lx.sandbox_allow_all = inherited_allow_all;
        target.lx.btw.clear();
        target.lx.clear_agents();
        target.lx.clear_external_agents();
        target.lx.clear_all_asks();
        target.lx.chat.main_stopped = false;
        target.lx.chat.stop_armed_at = None;
        target.lx.chat.clear_take_back_tracking();
        target.lx.chat.session_title = None;
        target.lx.chat.session_title_palette = 0;
        if let Some(page) = target.lx.task.as_mut() {
            page.clear_processes();
            page.agents_window = Default::default();
            page.agents_focus = None;
        }
    }
    target.lx.chat.session_id = Some(session_id.to_string());
    // 切会话时清空全部 compact；同会话重载保留内存态 `AutoInTurn` 卡片（由 `set_checkpoints_with_trims` 合并）。
    if session_changed {
        target.lx.compact.reset();
    }
    if !target.lx.compact.is_running()
        && let Some(pending) = target.lx.pending_build_after_compact.take()
        && !session_changed
    {
        pending.restore_draft_if_unchanged(&mut target.lx);
    }
    if !is_reconcile {
        target.lx.pending_actions.clear();
        target.lx.model_switch.reset();
        target.lx.permission_switch.reset();
        target.lx.recap.reset();
        target.lx.usage_cards.reset();
        target.lx.hooks.reset_session();
        target.lx.clear_rewind();
        target.lx.web_report = None;
        target.lx.ai_web_site_focus = false;
        target.lx.strip_report_chips();
        target.lx.text_paste_cancel();
        target.lx.clear_expanded_pastes();
        // 切换会话：未执行的命令与排队项不得漂移到新会话。
        target.lx.chat.pending_shells.clear();
        target.lx.chat.queue.clear();
    }
    if let Some(selection) = selection.as_ref() {
        target.lx.chat.selection = Some(selection.clone());
    } else if session_changed {
        // `/resume` 到一个没有模型列的会话（如纯本地命令会话）：必须清掉上一会话残留的
        // 选择，否则状态行显示的模型与历史实际对应的模型脱节。同会话重载保留现有选择。
        target.lx.chat.selection = None;
    }
    let new_messages: Vec<ChatMessageView> = messages
        .iter()
        .map(|message| view_message_of(message, &models))
        .collect();
    // 静默对账：按稳定身份 `(message_id, step.position(), part_kind)` 重映射 `thinking_toggled`，
    // 并检查已有消息前缀是否发生位移/变更以决定是否清理选区。
    let (remapped_thinking, selection_invalidated) = if is_reconcile {
        let old_messages = &target.lx.chat.messages;
        let remapped = remap_thinking_toggled(
            old_messages,
            &new_messages,
            &target.lx.chat.thinking_toggled,
        );
        let prefix_intact = old_messages.len() <= new_messages.len()
            && old_messages
                .iter()
                .zip(new_messages.iter())
                .all(|(old, new)| {
                    old.id == new.id
                        && old.steps.len() == new.steps.len()
                        && old.text() == new.text()
                });
        (Some(remapped), !prefix_intact)
    } else {
        (None, true)
    };
    target.lx.chat.messages = new_messages;
    target.lx.chat.message_times = messages
        .iter()
        .map(|message| (message.external_id.clone(), message.created_at_ms))
        .collect();
    let live_streaming_estimate = target.lx.chat.stream_assistant.as_ref().and_then(|id| {
        target
            .lx
            .chat
            .message_context_estimates
            .get(id)
            .map(|est| (id.clone(), *est))
    });
    target.lx.chat.message_context_estimates = messages
        .iter()
        .filter_map(|message| {
            message
                .context_input_estimate
                .map(|est| (message.external_id.clone(), est))
        })
        .collect();
    if let Some((assistant_id, est)) = live_streaming_estimate {
        target
            .lx
            .chat
            .message_context_estimates
            .entry(assistant_id)
            .or_insert(est);
    }
    target.lx.chat.rebuild_steered_user_messages(messages);
    target.lx.set_project_root(project_root);
    target.lx.chat.notices = notices
        .iter()
        .map(crate::app::state::RewindNoticeView::from_record)
        .collect();
    target.lx.chat.standalone_context_injections.clear();
    target.lx.chat.revision = next_revision;
    // 上下文占用：最近一条带用量的 assistant 轮次（同模型键由 refresh 校验）。
    let recent = messages.iter().rev().find(|message| {
        message.role == "assistant"
            && (message.input_tokens.is_some() || message.output_tokens.is_some())
    });
    target.lx.chat.last_tokens_model = recent.and_then(|message| {
        message
            .model_provider
            .as_deref()
            .zip(message.model_id.as_deref())
            .map(|(provider, model)| format!("{provider}/{model}"))
    });
    // 压缩边界由随后的 `set_checkpoints` 回填后再次重算。
    target.lx.chat.recompute_context_tokens(&target.lx.compact);
    if is_reconcile {
        if let Some(remapped) = remapped_thinking {
            target.lx.chat.thinking_toggled = remapped;
        }
        let valid_ids: std::collections::HashSet<&str> = target
            .lx
            .chat
            .messages
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        target
            .lx
            .chat
            .detail_expanded
            .retain(|(msg_id, _, _, _)| valid_ids.contains(msg_id.as_str()));
        target
            .lx
            .chat
            .report_expand_steps
            .retain(|(msg_id, _, _)| valid_ids.contains(msg_id.as_str()));
    } else {
        target.lx.chat.follow_bottom = true;
        target.lx.chat.committing_spans.clear();
        target.lx.chat.thinking_toggled.clear();
        target.lx.chat.turn_started_at_ms = None;
        target.lx.chat.turn_elapsed_ms = None;
        target.lx.chat.reset_loading_display();
        target.lx.chat.clear_retry();
        // 展开状态按稳定 ID 定位；切会话后默认折叠。
        target.lx.chat.detail_expanded.clear();
        target.lx.chat.report_expand_steps.clear();
    }
    target.lx.chat.plan = None;
    // 计划：从本会话最后一条**成功**的 update_todo 结果恢复（失败/中断不覆盖）。
    // 先克隆视图，避免在可变借用期间再借 `state`。
    let restored_messages = target.lx.chat.messages.clone();
    if session_changed {
        // 菜单/标题弹窗打开期间切到另一条会话：旧目标已失效，必须关闭，
        // 否则 Close / 提交标题会落到新会话。
        crate::app::update::close_agent_overlays_for_pane(state, pane);
    }
    refresh_lx_status(state, pane);
    // `/resume` 绑定会话模型即视为一次实际使用：只记 recentModels，不改 defaultModel。
    // 先按可发送口径过滤：供应商停用/无 Key/variant 失效的旧会话不得污染 recent。
    if !is_reconcile && let Some(selection) = state.models.validated_selection(selection.as_ref()) {
        super::remember_workspace_model(state, pane, &selection);
        super::remember_model_used(state, &selection);
        super::sync_session_selection(state, pane, session_id, &selection);
    }
    super::restore_plan(state, pane, &restored_messages);
    // 历史会话：spawn 卡片的状态可从已加载的汇报行回填；置位后由事件循环对账。
    super::subagent::request_subagent_cards_refresh(state, pane);
    // 切回会话时 Agents 列表已被清空，但事件层的子 agent 句柄仍在跑：
    // 不回投列表会让停止面板看不到它们（双击 Esc 退化到 /rewind）。
    if session_changed && !is_reconcile {
        state
            .effects
            .push(crate::app::effects::Effect::ListSubagents {
                pane,
                parent_session: session_id.to_string(),
            });
    }
    if !is_reconcile
        && state.daemon.connected
        && state.daemon.active_sessions.contains_key(session_id)
        && !super::web::is_ai_web_session(session_id)
        && !crate::app::state::is_openclaw_session(session_id)
    {
        state
            .effects
            .push(crate::app::effects::Effect::RequestDaemonSessionSnapshot {
                pane: Some(pane),
                session_id: session_id.to_string(),
            });
    }
    if selection_invalidated {
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// 将旧 `thinking_toggled` 的 `(msg_idx, step_idx, expanded)` 按 `(message_id, step.position(), part_kind)`
/// 重映射到新消息列表；找不到唯一匹配时丢弃该项，避免展开态错挂到其他消息或步骤。
fn remap_thinking_toggled(
    old_messages: &[ChatMessageView],
    new_messages: &[ChatMessageView],
    toggled: &[(usize, usize, bool)],
) -> Vec<(usize, usize, bool)> {
    use crate::app::state::AssistantStepView;

    let mut out = Vec::with_capacity(toggled.len());
    for &(old_msg_idx, old_step_idx, expanded) in toggled {
        let Some(old_msg) = old_messages.get(old_msg_idx) else {
            continue;
        };
        let Some(old_step) = old_msg.steps.get(old_step_idx) else {
            continue;
        };
        let AssistantStepView::Part {
            position: target_pos,
            part: old_part,
        } = old_step
        else {
            continue;
        };
        let target_pos = *target_pos;
        let target_kind = old_part.kind;

        let mut matched_msg: Option<(usize, &ChatMessageView)> = None;
        let mut msg_ambiguous = false;
        for (idx, msg) in new_messages.iter().enumerate() {
            if msg.id == old_msg.id {
                if matched_msg.is_some() {
                    msg_ambiguous = true;
                    break;
                }
                matched_msg = Some((idx, msg));
            }
        }
        let Some((new_msg_idx, new_msg)) = matched_msg.filter(|_| !msg_ambiguous) else {
            continue;
        };

        let mut matched_step: Option<usize> = None;
        let mut step_ambiguous = false;
        for (step_idx, step) in new_msg.steps.iter().enumerate() {
            if matches!(
                step,
                AssistantStepView::Part { position, part }
                    if *position == target_pos && part.kind == target_kind
            ) {
                if matched_step.is_some() {
                    step_ambiguous = true;
                    break;
                }
                matched_step = Some(step_idx);
            }
        }
        if let Some(new_step_idx) = matched_step.filter(|_| !step_ambiguous) {
            out.push((new_msg_idx, new_step_idx, expanded));
        }
    }
    out
}

/// 重命名会话。
pub fn rename_session(state: &mut AppState, pane: PaneId, session_id: &str, title: &str) -> bool {
    if crate::app::state::is_openclaw_session(session_id) {
        return super::openclaw::rename_openclaw_session(state, pane, session_id, title);
    }
    super::title::cancel_session_title(state, session_id);
    if super::web::is_ai_web_session(session_id) {
        let workspace = state.chat_session_key_for_pane(pane).unwrap_or_default();
        state
            .effects
            .push(crate::app::effects::Effect::RenameChatSession {
                workspace,
                session_id: session_id.to_string(),
                title: title.to_string(),
            });
        let panes = state.all_lx_pane_ids();
        for p in panes {
            crate::app::update::on_session_renamed(state, p, session_id, title);
        }
        return true;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    state
        .effects
        .push(crate::app::effects::Effect::RenameChatSession {
            workspace,
            session_id: session_id.to_string(),
            title: title.to_string(),
        });
    true
}

/// 删除会话（有确认；先取消在途请求，等最终写入后事务级删除）。
pub fn delete_session(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    if crate::app::state::is_openclaw_session(session_id) {
        return super::openclaw::delete_openclaw_session(state, pane, session_id);
    }
    super::title::cancel_session_title(state, session_id);
    // 在途请求先取消（事件层等 finish 后再删除）。
    if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(session_id)
    {
        stop_stream(state, pane);
        // 本地命令不占用 RequestState，必须单独停止；删除后迟到回执不得写回。
        super::user_shell::cancel_user_shells(state, pane);
    }
    let workspace = if super::web::is_ai_web_session(session_id) {
        state.chat_session_key_for_pane(pane).unwrap_or_default()
    } else {
        let Some(workspace) = state.chat_session_key_for_pane(pane) else {
            return false;
        };
        workspace
    };
    state.effects.push(crate::app::effects::Effect::Btw(
        crate::app::effects::BtwEffect::CancelOwner {
            parent_session_id: session_id.to_string(),
        },
    ));
    state
        .effects
        .push(crate::app::effects::Effect::CancelExternalAgents {
            pane: None,
            session_id: session_id.to_string(),
            agent_id: None,
        });
    state
        .effects
        .push(crate::app::effects::Effect::DeleteChatSession {
            workspace,
            session_id: session_id.to_string(),
        });
    true
}

/// 删除完成：解绑当前窗格（若正是该会话）。
pub fn on_session_deleted(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    let was_current = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id));
    if was_current {
        super::steer::discard_for_session_change(state, pane);
        super::clear_pane_status_tooltips(state, pane);
    }
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() == Some(session_id) {
        target.lx.chat.reset_session_view();
        target.lx.pending_actions.clear();
        target.lx.reset_session_sandbox_state();
        target.lx.work_mode = crate::chat::work_mode::WorkMode::Build;
        target.lx.work_mode_epoch = 0;
        target.lx.plan_bound_docs.clear();
        target.lx.pending_build_review = None;
        target.lx.pending_build_after_compact = None;
        target.lx.superseded_build_review_title = None;
        target.lx.btw.clear();
        target.lx.clear_agents();
        target.lx.clear_external_agents();
        target.lx.clear_all_asks();
        target.lx.compact.reset();
        target.lx.model_switch.reset();
        target.lx.cwd_switch.reset();
        target.lx.recap.reset();
        target.lx.usage_cards.reset();
        target.lx.clear_rewind();
        target.lx.web_report = None;
        target.lx.ai_web_site_focus = false;
        target.lx.ai_web_edit_user_index = None;
        target.lx.ai_web_edit_cloud_files.clear();
        target.lx.ai_web_session_prompt_injected = None;
        crate::app::update::clear_lx_selection_for(state, pane);
        crate::app::update::sync_lx_mention_root(state, pane);
        crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
        return true;
    }
    false
}

/// 在**指定窗格**内展示一条 lx 反馈（错误红 / 警告黄）。
///
/// lx 页的所有反馈都走这里，落在**该窗格自己的 toast 槽**里，2 秒后自动消失。
///
/// 用户要求「lx 页的 toast 都要在 lx 中显示，不要用全局的」：全局 toast 只有一个槽，
/// 锚点容器放不下时还会降级到屏幕顶部居中、横跨整个窗口；lx 的反馈只属于某个 lx 窗格，
/// 越界就失去指代（也会被别的页的提示互相覆盖）。
pub(crate) fn show_lx_hint(
    state: &mut AppState,
    pane: PaneId,
    level: InputHintLevel,
    message: impl Into<String>,
) {
    let kind = match level {
        InputHintLevel::Error => ToastKind::Danger,
        InputHintLevel::Warning => ToastKind::Warning,
    };
    let toast = Toast::new(kind, message, Some(pane), Instant::now());
    crate::app::update::show_lx_toast(state, pane, toast);
}

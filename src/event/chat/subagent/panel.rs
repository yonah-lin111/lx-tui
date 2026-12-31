//! Agents 面板追问：私聊/汇报投递与运行中子轮的轮内 steer。

use std::time::Instant;

use super::snapshot;
use super::*;

/// 校验父会话归属与权威工作模式：Plan 模式下禁止从详情页恢复或投递追问（design §5.2）。
fn reject_if_parent_in_plan_or_unbound(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    expected_session_id: Option<&str>,
    agent_id: &str,
    text: &str,
) -> bool {
    let Some((bound_session, pane_mode)) = state
        .pane_anywhere(pane)
        .map(|t| (t.lx.chat.session_id.clone(), t.lx.work_mode))
    else {
        return true;
    };
    if let Some(expected) = expected_session_id
        && bound_session.as_deref() != Some(expected)
    {
        // 窗格已切换会话：静默丢弃迟到追问，绝不向当前会话编辑器回填文本。
        return true;
    }
    let db_blocks_or_plan = match (bound_session.as_deref(), persistence.database()) {
        (Some(sid), Some(db)) => match db.session_work_mode(sid) {
            Ok(wm) => wm.mode == crate::chat::work_mode::WorkMode::Plan,
            // 持久会话读库失败按保守 fail-closed 拦截，绝不放行。
            Err(_) => true,
        },
        _ => false,
    };
    if pane_mode != crate::chat::work_mode::WorkMode::Plan && !db_blocks_or_plan {
        return false;
    }
    // 父会话已处于 Plan 模式：拒绝恢复/入队，仅在原实例编辑器为空时回填文本，绝不覆盖新稿。
    if !text.trim().is_empty()
        && let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.agents.by_agent(agent_id).is_some()
    {
        let composer = target.lx.agents.ensure_composer(agent_id);
        if composer.is_empty() {
            composer.editor_mut().insert_str(text);
        }
    }
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Warning,
            crate::ui::text::work_mode::LX_WORK_MODE_SUBAGENT_FOLLOWUP_DISABLED,
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

/// 面板普通追问：私聊只留在子会话，汇报沿用逐轮报告。
pub(super) fn send_from_panel(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    agent_id: &str,
    text: &str,
    notify_parent: bool,
) -> bool {
    if reject_if_parent_in_plan_or_unbound(
        state,
        persistence,
        pane,
        Some(session_id),
        agent_id,
        text,
    ) {
        return true;
    }
    snapshot::send_user_input_from_panel(
        state,
        streams,
        persistence,
        pane,
        session_id,
        agent_id,
        text,
        notify_parent,
    )
}

/// 面板 steer：目标仍在运行时挂到该子轮；已结束时回退为普通追问。
pub(super) fn steer_from_panel(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    agent_id: &str,
    text: &str,
    notify_parent: bool,
) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    if reject_if_parent_in_plan_or_unbound(state, persistence, pane, None, agent_id, text) {
        return true;
    }
    if text.len() > crate::db::chat::MAX_MESSAGE_BYTES {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                crate::ui::text::LX_STEER_TEXT_LIMIT.to_string(),
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }
    let live = streams
        .subagents
        .values()
        .any(|handle| handle.agent_id == agent_id && handle.status == STATUS_RUNNING);
    if !live {
        return follow_up_or_fail(
            state,
            streams,
            persistence,
            pane,
            agent_id,
            text,
            notify_parent,
        );
    }
    // 当前窗格没有该 run（同一会话在另一窗格）时退化为排队追问，不能静默丢弃。
    let has_run = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.agents.by_agent(agent_id))
        .is_some();
    if !has_run {
        return follow_up_or_fail(
            state,
            streams,
            persistence,
            pane,
            agent_id,
            text,
            notify_parent,
        );
    }
    let Some(selection) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.agents.by_agent(agent_id))
        .and_then(|run| run.chat.effective_selection(&state.models))
        .or_else(|| state.models.default_selection())
    else {
        return follow_up_or_fail(
            state,
            streams,
            persistence,
            pane,
            agent_id,
            text,
            notify_parent,
        );
    };
    // steer 实际由事件层使用冻结模型注入；这里只为 pending 记录回退快照，
    // 不要求当前 provider 配置仍然可解析。
    let model = crate::db::chat::ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    let full = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let Some(run) = target.lx.agents.by_agent_mut(agent_id) else {
            return false;
        };
        if run.chat.pending_steers.len() >= crate::app::state::lx::chat::steer::MAX_PENDING_STEERS {
            true
        } else {
            run.chat
                .pending_steers
                .push(crate::app::state::lx::chat::steer::PendingSteer {
                    text: text.to_string(),
                    attachments: Vec::new(),
                    model_images: Vec::new(),
                    model,
                });
            false
        }
    };
    if full {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                crate::ui::text::LX_TASK_STEER_LIMIT.to_string(),
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }
    let label = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.agents.by_agent(agent_id))
        .map(|run| run.display_identity())
        .unwrap_or_else(|| agent_id.to_string());
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            format!("Steering {label}"),
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

/// 非 live / 无 run / 无模型时退化为排队追问；失败也要给用户可见反馈。
#[allow(clippy::too_many_arguments)]
fn follow_up_or_fail(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    agent_id: &str,
    text: &str,
    notify_parent: bool,
) -> bool {
    let Some(session_id) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.session_id.clone())
    else {
        show_steer_failed(state, pane);
        return true;
    };
    if !send_from_panel(
        state,
        streams,
        persistence,
        pane,
        &session_id,
        agent_id,
        text,
        notify_parent,
    ) {
        show_steer_failed(state, pane);
    }
    true
}

fn show_steer_failed(state: &mut AppState, pane: PaneId) {
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Danger,
            crate::ui::text::LX_STEER_FAILED.to_string(),
            Some(pane),
            Instant::now(),
        ),
    );
}

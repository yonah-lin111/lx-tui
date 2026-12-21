//! 事件层 WorkMode（Plan / Build）持久化、主机安全点校验与独立 Build Approval 事务处理。

use std::time::Instant;

use tokio::sync::oneshot;

use crate::app::state::{AppState, RequestKey};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::chat::agent::AgentRole;
use crate::chat::agent_loop::{EnterPlanOutcome, HostError, RequestBuildOutcome};
use crate::chat::work_mode::{
    BuildReviewDecision, BuildReviewRequest, EnterPlanArgs, ModeSnapshot, RequestBuildArgs,
    ReviewBody, WorkMode, verify_bound_documents,
};
use crate::db::service::Persistence;
use crate::db::work_mode::ApproveReviewOutcome;
use crate::tiling::PaneId;
use crate::ui::text::work_mode as txt;

use super::ChatStreams;

/// 持久化手动 `/plan` 或空 Plan 退出的模式切换，并同步所有同会话窗格。
pub(super) fn persist_work_mode(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    mode: WorkMode,
    bound_docs: Option<&[String]>,
    record_switch: bool,
) -> bool {
    let Some(db) = persistence.database() else {
        return false;
    };
    match db.set_session_work_mode(session_id, mode, bound_docs, record_switch) {
        Ok(snapshot) => {
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                snapshot,
                bound_docs.map(<[String]>::to_vec),
                None,
            );
            state
                .effects
                .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                    session_id: session_id.to_string(),
                });
            true
        }
        Err(err) => {
            tracing::warn!(%err, session_id, ?mode, "persist_work_mode failed");
            // 落库失败必须按 DB 权威状态回滚乐观内存修改，避免 UI 显示与真实模式分裂。
            if let Ok(authoritative) = db.session_work_mode(session_id) {
                update::work_mode::sync_work_mode_across_panes(
                    state,
                    session_id,
                    ModeSnapshot {
                        mode: authoritative.mode,
                        epoch: authoritative.epoch,
                    },
                    Some(authoritative.bound_docs),
                    authoritative.pending_review,
                );
            }
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    format!("Failed to persist work mode: {err}"),
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
    }
}

/// 执行用户在独立 Build Approval 面板中的类型化裁决（批准 / 要求修订）。
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_build_review(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    request_id: &str,
    epoch: u64,
    content_version: &str,
    operation_id: &str,
    decision: BuildReviewDecision,
) -> bool {
    let Some(db) = persistence.database() else {
        return false;
    };
    match decision {
        BuildReviewDecision::RequestChanges { feedback } => {
            match db.reject_build_review(session_id, request_id, epoch) {
                Ok(true) => {
                    let mut dirty_panes = Vec::new();
                    for pane_id in state.all_pane_ids() {
                        if let Some(target) = state.pane_mut_anywhere(pane_id)
                            && target.lx.chat.session_id.as_deref() == Some(session_id)
                        {
                            target.lx.pending_build_review = None;
                            dirty_panes.push(pane_id);
                        }
                    }
                    for pane_id in dirty_panes {
                        update::mark_pane_layout_dirty(state, pane_id);
                    }
                    state
                        .effects
                        .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                            session_id: session_id.to_string(),
                        });
                    if !feedback.trim().is_empty()
                        && let Some(target) = state.pane_mut_anywhere(pane)
                        && target.lx.chat.session_id.as_deref() == Some(session_id)
                        && !target.lx.chat.request.is_busy()
                    {
                        target.lx.replace_input(&feedback);
                        update::try_send(state, pane);
                    }
                    true
                }
                Ok(false) => {
                    // 并发裁决下另一端已批准/消费该提案：回读 DB 权威模式，绝不把计划修订误发为 Build 轮次。
                    if let Ok(authoritative) = db.session_work_mode(session_id) {
                        update::work_mode::sync_work_mode_across_panes(
                            state,
                            session_id,
                            ModeSnapshot {
                                mode: authoritative.mode,
                                epoch: authoritative.epoch,
                            },
                            Some(authoritative.bound_docs),
                            authoritative.pending_review,
                        );
                    }
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Warning,
                            txt::LX_WORK_MODE_REVIEW_STALE,
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    true
                }
                Err(err) => {
                    tracing::warn!(%err, session_id, request_id, "reject_build_review failed");
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Danger,
                            format!("Failed to reject build review: {err}"),
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    true
                }
            }
        }
        BuildReviewDecision::ApproveAndBuild
        | BuildReviewDecision::ApproveAndBuildWithMessage { .. } => {
            let custom_message = match &decision {
                BuildReviewDecision::ApproveAndBuildWithMessage { message } => {
                    let trimmed = message.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                }
                _ => None,
            };
            // 批准前重新核验绑定文档内容指纹：查询失败或文档型提案缺少 cwd 时必须 Fail-Closed。
            let pending = match db.load_pending_build_review(session_id, epoch) {
                Ok(pending) => pending,
                Err(err) => {
                    tracing::warn!(%err, session_id, request_id, "load_pending_build_review failed");
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Danger,
                            format!("Build approval verification failed: {err}"),
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    return true;
                }
            };
            if let Some(pending) = pending
                && pending.request_id == request_id
                && let ReviewBody::Documents { files } = &pending.body
            {
                let Some(root) = state
                    .session_cwd_for_pane(pane)
                    .or_else(|| state.chat_session_key_for_pane(pane))
                else {
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Warning,
                            "Cannot verify bound plan documents without an active workspace directory",
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    return true;
                };
                let rels: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                let current_version = verify_bound_documents(&root, &rels)
                    .ok()
                    .map(|verified| ReviewBody::Documents { files: verified }.content_version());
                if current_version.as_deref() != Some(content_version) {
                    let _ = db.invalidate_pending_build_reviews(session_id);
                    for pane_id in state.all_pane_ids() {
                        if let Some(target) = state.pane_mut_anywhere(pane_id)
                            && target.lx.chat.session_id.as_deref() == Some(session_id)
                        {
                            target.lx.pending_build_review = None;
                        }
                    }
                    state
                        .effects
                        .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                            session_id: session_id.to_string(),
                        });
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Warning,
                            txt::LX_WORK_MODE_REVIEW_STALE,
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    return true;
                }
            }

            match db.approve_build_review(
                session_id,
                request_id,
                epoch,
                content_version,
                operation_id,
            ) {
                Ok(ApproveReviewOutcome::Approved { snapshot }) => {
                    update::work_mode::sync_work_mode_across_panes(
                        state,
                        session_id,
                        snapshot,
                        Some(Vec::new()),
                        None,
                    );
                    state
                        .effects
                        .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                            session_id: session_id.to_string(),
                        });
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Default,
                            txt::LX_WORK_MODE_APPROVED_BUILD,
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    // 批准后仅在目标窗格仍绑定同一会话且空闲时提交一次新的 Build 实施轮次：
                    // - 草稿拦截批准（ApproveAndBuildWithMessage）：发送冻结草稿并清空输入框；
                    // - 常规批准（ApproveAndBuild）：发送默认批准指令，同时保留用户可能尚未发出的无关草稿。
                    if let Some(target) = state.pane_mut_anywhere(pane)
                        && target.lx.chat.session_id.as_deref() == Some(session_id)
                        && !target.lx.chat.request.is_busy()
                    {
                        if let Some(msg) = custom_message {
                            target.lx.replace_input(&msg);
                            update::try_send(state, pane);
                        } else {
                            let saved_draft =
                                (!target.lx.input.is_empty()).then(|| target.lx.serialized_input());
                            target.lx.replace_input(
                                "Approved. Proceed with implementing the reviewed plan in Build mode.",
                            );
                            update::try_send(state, pane);
                            if let Some(draft) = saved_draft
                                && let Some(target) = state.pane_mut_anywhere(pane)
                            {
                                target.lx.import_full_text(&draft);
                            }
                        }
                    }
                    true
                }
                Ok(ApproveReviewOutcome::AlreadyConsumed) => {
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Default,
                            txt::LX_WORK_MODE_REVIEW_ALREADY_CONSUMED,
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    true
                }
                Ok(ApproveReviewOutcome::Stale) => {
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Warning,
                            txt::LX_WORK_MODE_REVIEW_STALE,
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    true
                }
                Err(err) => {
                    tracing::warn!(%err, session_id, request_id, "approve_build_review failed");
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Danger,
                            format!("Build approval failed: {err}"),
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                    true
                }
            }
        }
        BuildReviewDecision::CompactAndBuild
        | BuildReviewDecision::CompactAndBuildWithMessage { .. }
        | BuildReviewDecision::StayInPlan
        | BuildReviewDecision::ReturnToBuildEmpty => false,
    }
}

/// 处理模型 `enter_plan` 工具请求：排除当前主轮本身，但拒绝存在其他活跃写者时的进入。
pub(super) fn handle_enter_plan(
    state: &mut AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    args: EnterPlanArgs,
    reply: oneshot::Sender<Result<EnterPlanOutcome, HostError>>,
) -> bool {
    if streams.subagents.contains_key(&key.session) {
        let _ = reply.send(Ok(EnterPlanOutcome::Blocked {
            reason: "Subagents cannot switch the session into Plan mode.".into(),
        }));
        return false;
    }
    if let Some(blocker) = other_writers_blocker(state, &key) {
        let _ = reply.send(Ok(EnterPlanOutcome::Blocked {
            reason: blocker.to_string(),
        }));
        return false;
    }
    let snapshot = if let Some(db) = persistence.database() {
        match db.set_session_work_mode(&key.session, WorkMode::Plan, Some(&args.bound_docs), true) {
            Ok(snap) => snap,
            Err(err) => {
                let _ = reply.send(Err(HostError::Failed {
                    code: format!("enter_plan_persist_failed: {err}"),
                }));
                return false;
            }
        }
    } else {
        let next_epoch = state
            .pane_anywhere(key.pane)
            .map_or(1, |p| p.lx.work_mode_epoch.saturating_add(1));
        ModeSnapshot {
            mode: WorkMode::Plan,
            epoch: next_epoch,
        }
    };
    update::work_mode::sync_work_mode_across_panes(
        state,
        &key.session,
        snapshot,
        Some(args.bound_docs.clone()),
        None,
    );
    update::show_lx_toast(
        state,
        key.pane,
        Toast::new(
            ToastKind::Default,
            txt::LX_WORK_MODE_ENTERED_PLAN,
            Some(key.pane),
            Instant::now(),
        ),
    );
    let _ = reply.send(Ok(EnterPlanOutcome::Entered {
        snapshot,
        bound_docs: args.bound_docs,
    }));
    true
}

/// 处理模型 `request_build` 工具请求：核验 Plan 模式与绑定文档非空真实版本，持久化并打开审批面板。
pub(super) fn handle_request_build(
    state: &mut AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: String,
    args: RequestBuildArgs,
    reply: oneshot::Sender<Result<RequestBuildOutcome, HostError>>,
) -> bool {
    if streams.subagents.contains_key(&key.session) {
        let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
            reason: "Subagents cannot submit build approval requests.".into(),
        }));
        return false;
    }
    let Some(pane_state) = state.pane_anywhere(key.pane) else {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    };
    if pane_state.lx.work_mode != WorkMode::Plan {
        let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
            reason: "request_build can only be called while the session is in Plan mode.".into(),
        }));
        return false;
    }
    let current_epoch = pane_state.lx.work_mode_epoch;
    let bound_docs = pane_state.lx.plan_bound_docs.clone();
    let root = state
        .session_cwd_for_pane(key.pane)
        .or_else(|| state.chat_session_key_for_pane(key.pane));

    let body = if !bound_docs.is_empty() || !args.files.is_empty() {
        let target_files = if !bound_docs.is_empty() {
            bound_docs.clone()
        } else {
            args.files.clone()
        };
        let Some(root_dir) = root else {
            let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
                reason: "Workspace directory unavailable to verify plan documents.".into(),
            }));
            return false;
        };
        match verify_bound_documents(&root_dir, &target_files) {
            Ok(files) => ReviewBody::Documents { files },
            Err(reason) => {
                let _ = reply.send(Ok(RequestBuildOutcome::Rejected { reason }));
                return false;
            }
        }
    } else if let Some(text) = args.proposal {
        ReviewBody::Proposal { text }
    } else {
        let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
            reason: "Proposal text or verified bound plan documents are required.".into(),
        }));
        return false;
    };

    let request_id = if call_id.is_empty() {
        crate::db::new_external_id("build-rev")
    } else {
        call_id
    };
    let req = BuildReviewRequest::new(
        key.session.clone(),
        request_id.clone(),
        current_epoch,
        args.title.clone(),
        body,
    );
    if let Some(db) = persistence.database()
        && let Err(err) = db.create_build_review(&req)
    {
        let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
            reason: format!("Failed to persist build review request: {err}"),
        }));
        return false;
    }
    update::work_mode::open_build_review_panel(state, key.pane, req.clone());
    let summary = format!(
        "Build approval request '{}' submitted (version {}). Wait for explicit user approval in the Build Approval panel; do not modify code until the host switches to Build mode.",
        req.title,
        &req.content_version[..req.content_version.len().min(8)]
    );
    let _ = reply.send(Ok(RequestBuildOutcome::Submitted {
        request_id,
        content_version: req.content_version,
        summary,
    }));
    true
}

/// 检查模型主动调用 `enter_plan` 时是否存在除当前主轮以外的活跃写者。
fn other_writers_blocker(state: &AppState, key: &RequestKey) -> Option<&'static str> {
    let target = state.pane_anywhere(key.pane)?;
    if target.lx.chat.has_running_shell() || target.lx.chat.has_running_exec_command() {
        return Some(txt::LX_WORK_MODE_BUSY_SHELL);
    }
    if target.lx.agents.runs.iter().any(|run| {
        (run.is_running() || run.queued_count > 0 || run.status == "blocked")
            && run.role != AgentRole::Explorer
    }) {
        return Some(txt::LX_WORK_MODE_BUSY_SUBAGENT);
    }
    if target
        .lx
        .external_agents
        .runs
        .iter()
        .any(|run| run.status.is_active())
    {
        return Some(txt::LX_WORK_MODE_BUSY_EXTERNAL);
    }
    if target.lx.compact.is_running() {
        return Some(txt::LX_WORK_MODE_BUSY_COMPACT);
    }
    if !target.lx.chat.queue.is_empty()
        || !target.lx.chat.pending_steers.is_empty()
        || !target.lx.pending_actions.is_empty()
    {
        return Some(txt::LX_WORK_MODE_BUSY_QUEUE);
    }
    None
}

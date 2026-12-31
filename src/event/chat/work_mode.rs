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
    ReviewBody, VerifyBoundDocsError, WorkMode, build_approved_execution_prompt,
    build_plan_context_execution_prompt, normalize_plan_doc_relative, verify_bound_documents,
    verify_bound_documents_detailed,
};
use crate::db::service::Persistence;
use crate::db::work_mode::{
    ApproveReviewOutcome, CreateBuildReviewOutcome, PlanBuildEligibility, SwitchToBuildOutcome,
};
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
            // 落库失败必须按 DB 权威状态回滚乐观内存修改，避免 UI 显示与真实模式分裂；
            // 若同 tick 已为乐观切换入队 BeginChatTurn（如 BuildFromPlanContext），一并撤回并复位 Committing。
            let mut rolled_back_different = true;
            if let Ok(authoritative) = db.session_work_mode(session_id) {
                rolled_back_different = authoritative.mode != mode;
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
            if rolled_back_different {
                state.effects.retain(|eff| {
                    !matches!(
                        eff,
                        crate::app::effects::Effect::BeginChatTurn {
                            pane: p,
                            session_id: Some(sid),
                            ..
                        } if *p == pane && sid == session_id
                    )
                });
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.chat.session_id.as_deref() == Some(session_id)
                    && matches!(
                        target.lx.chat.request,
                        crate::app::state::RequestState::Committing { .. }
                    )
                {
                    target.lx.chat.request = crate::app::state::RequestState::Idle;
                }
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

/// 已有会话手动打开 Build 面板时的权威 DB 资格核验：按 `(pane, session_id, open_id)` 防过期回执，
/// 读库失败或数据矛盾时关闭乐观面板并提示错误，绝不降级放行按讨论执行。
pub(super) fn handle_open_build_review_panel(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    expected_epoch: u64,
    open_id: u64,
) -> bool {
    let still_waiting = state.pane_anywhere(pane).is_some_and(|t| {
        t.lx.chat.session_id.as_deref() == Some(session_id)
            && t.lx.pending_build_panel_open_id == Some(open_id)
    });
    if !still_waiting {
        return false;
    }
    if let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.pending_build_panel_open_id = None;
    }
    let Some(db) = persistence.database() else {
        if let Some(t) = state.pane_mut_anywhere(pane)
            && matches!(
                t.lx.slash,
                Some(crate::app::state::SlashPanel::BuildReview(_))
            )
        {
            t.lx.slash = None;
        }
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                "Failed to load Build approval state: database unavailable",
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    };
    let has_messages = state
        .pane_anywhere(pane)
        .is_some_and(|t| !t.lx.chat.messages.is_empty());
    let used_percent = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.chat.context_used_percent());
    match db.plan_build_eligibility(session_id, has_messages) {
        Ok(PlanBuildEligibility::NotInPlan { snapshot }) => {
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                ModeSnapshot {
                    mode: snapshot.mode,
                    epoch: snapshot.epoch,
                },
                Some(snapshot.bound_docs),
                snapshot.pending_review,
            );
            update::work_mode::sync_plan_doc_review_started_across_panes(
                state,
                session_id,
                snapshot.plan_doc_review_started,
            );
            if let Some(t) = state.pane_mut_anywhere(pane)
                && matches!(
                    t.lx.slash,
                    Some(crate::app::state::SlashPanel::BuildReview(_))
                )
            {
                t.lx.slash = None;
            }
            true
        }
        Ok(PlanBuildEligibility::FormalReview { snapshot, request }) => {
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                ModeSnapshot {
                    mode: snapshot.mode,
                    epoch: snapshot.epoch,
                },
                Some(snapshot.bound_docs),
                Some(request.clone()),
            );
            update::work_mode::sync_plan_doc_review_started_across_panes(
                state,
                session_id,
                snapshot.plan_doc_review_started,
            );
            if snapshot.epoch != expected_epoch || state.pane_anywhere(pane).is_none_or(|t| {
                !matches!(
                    &t.lx.slash,
                    Some(crate::app::state::SlashPanel::BuildReview(p))
                        if p.request.as_ref().map(|r| &r.request_id) == Some(&request.request_id)
                )
            }) {
                update::work_mode::open_build_review_panel(state, pane, request);
            } else if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.dismissed_build_review_id = None;
            }
            true
        }
        Ok(PlanBuildEligibility::NeedsReview { snapshot }) => {
            let docs = snapshot.bound_docs.clone();
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                ModeSnapshot {
                    mode: snapshot.mode,
                    epoch: snapshot.epoch,
                },
                Some(snapshot.bound_docs),
                None,
            );
            update::work_mode::sync_plan_doc_review_started_across_panes(state, session_id, true);
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.slash = Some(crate::app::state::SlashPanel::BuildReview(Box::new(
                    crate::app::state::lx::work_mode::BuildReviewPanel::for_needs_review(&docs),
                )));
            }
            update::mark_pane_layout_dirty(state, pane);
            true
        }
        Ok(PlanBuildEligibility::PlanContext { snapshot }) => {
            let docs = snapshot.bound_docs.clone();
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                ModeSnapshot {
                    mode: snapshot.mode,
                    epoch: snapshot.epoch,
                },
                Some(snapshot.bound_docs),
                None,
            );
            update::work_mode::sync_plan_doc_review_started_across_panes(state, session_id, false);
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.slash = Some(crate::app::state::SlashPanel::BuildReview(Box::new(
                    crate::app::state::lx::work_mode::BuildReviewPanel::for_plan_context_with_usage(
                        &docs,
                        used_percent,
                    ),
                )));
            }
            update::mark_pane_layout_dirty(state, pane);
            true
        }
        Ok(PlanBuildEligibility::EmptyPlan { snapshot }) => {
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                ModeSnapshot {
                    mode: snapshot.mode,
                    epoch: snapshot.epoch,
                },
                Some(snapshot.bound_docs),
                None,
            );
            update::work_mode::sync_plan_doc_review_started_across_panes(state, session_id, false);
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.slash = Some(crate::app::state::SlashPanel::BuildReview(Box::new(
                    crate::app::state::lx::work_mode::BuildReviewPanel::for_empty_plan(),
                )));
            }
            update::mark_pane_layout_dirty(state, pane);
            true
        }
        Err(err) => {
            tracing::warn!(%err, session_id, "plan_build_eligibility failed");
            if let Some(t) = state.pane_mut_anywhere(pane)
                && matches!(
                    t.lx.slash,
                    Some(crate::app::state::SlashPanel::BuildReview(_))
                )
            {
                t.lx.slash = None;
            }
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    format!("Failed to load Build approval state: {err}"),
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
    }
}

/// 受条件保护的“仅切回 Build（不发新轮、保留草稿）”事务处理。
pub(super) fn handle_switch_to_build_only(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    epoch: u64,
    expected_pending_request_id: Option<&str>,
) -> bool {
    let Some(db) = persistence.database() else {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                "Cannot switch mode: database unavailable",
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    };
    match db.switch_to_build_only(session_id, epoch, expected_pending_request_id) {
        Ok(SwitchToBuildOutcome::Switched(snapshot)) => {
            update::work_mode::sync_work_mode_across_panes(
                state,
                session_id,
                snapshot,
                Some(Vec::new()),
                None,
            );
            update::work_mode::sync_plan_doc_review_started_across_panes(state, session_id, false);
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
                    txt::LX_WORK_MODE_RETURNED_BUILD_EMPTY,
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
        Ok(SwitchToBuildOutcome::Stale) => {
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
                update::work_mode::sync_plan_doc_review_started_across_panes(
                    state,
                    session_id,
                    authoritative.plan_doc_review_started,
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
            tracing::warn!(%err, session_id, "switch_to_build_only failed");
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    format!("Failed to switch to Build mode: {err}"),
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
        if let BuildReviewDecision::ApproveAndBuildWithMessage { message } = decision {
            restore_frozen_custom_message_if_empty(state, pane, session_id, Some(&message), None);
        }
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
                            if let Some(pending) = target.lx.pending_build_after_compact.take() {
                                pending.restore_draft_if_unchanged(&mut target.lx);
                            }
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
                    // 并发裁决下另一端已批准/消费该提案：回读 DB 权威模式，并撤回同 tick 已入队的
                    // BeginChatTurn，绝不把 Plan 跟进消息误发为 Build 轮次。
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
                        if authoritative.mode != crate::chat::work_mode::WorkMode::Plan {
                            state.effects.retain(|eff| {
                                !matches!(
                                    eff,
                                    crate::app::effects::Effect::BeginChatTurn {
                                        pane: p,
                                        session_id: sid,
                                        ..
                                    } if *p == pane && sid.as_deref() == Some(session_id)
                                )
                            });
                            if let Some(target) = state.pane_mut_anywhere(pane)
                                && target.lx.chat.session_id.as_deref() == Some(session_id)
                            {
                                target.lx.superseded_build_review_title = None;
                                if matches!(
                                    target.lx.chat.request,
                                    crate::app::state::RequestState::Committing { .. }
                                ) {
                                    target.lx.chat.request = crate::app::state::RequestState::Idle;
                                }
                            }
                        }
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
            finalize_approve_and_build(
                state,
                persistence,
                pane,
                session_id,
                request_id,
                epoch,
                content_version,
                operation_id,
                None,
                custom_message,
                None,
                false,
            )
        }
        BuildReviewDecision::CompactAndBuild
        | BuildReviewDecision::CompactAndBuildWithMessage { .. } => {
            let custom_message = match &decision {
                BuildReviewDecision::CompactAndBuildWithMessage { message } => {
                    let trimmed = message.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                }
                _ => None,
            };
            // Step 1（Fail-Closed 前置核验）：压缩前先校验待审单与文档 SHA-256，过期直接拦截，不浪费压缩 token。
            let Some(pending) = verify_pending_review_for_approval(
                state,
                db,
                pane,
                session_id,
                request_id,
                epoch,
                content_version,
            ) else {
                return true;
            };

            // Step 2：仍在 Plan 模式下触发既有 `/compact` 管线；压缩成功（或 Empty 无损降级）后再批准切 Build。
            let prev_compact_op = state
                .pane_anywhere(pane)
                .and_then(|t| t.lx.compact.running.clone());
            update::compact_command(state, pane);
            let compact_op_id = state
                .pane_anywhere(pane)
                .and_then(|t| t.lx.compact.running.clone())
                .filter(|op| prev_compact_op.as_deref() != Some(op.as_str()));
            let Some(compact_operation_id) = compact_op_id else {
                // `compact_command` 已因缺模型/忙/已有压缩在跑/无工作区弹出窗格内提示：留在 Plan 且保留待审单。
                return true;
            };
            if let Some(target) = state.pane_mut_anywhere(pane) {
                let post_consume_revision = if custom_message.is_some() {
                    // 带草稿变体：冻结草稿进延续态并清空输入框，记录消费后的修订号基准。
                    target.lx.clear();
                    Some(target.lx.revision())
                } else {
                    None
                };
                target.lx.pending_build_after_compact =
                    Some(crate::app::state::lx::work_mode::PendingBuildAfterCompact {
                        compact_operation_id,
                        session_id: session_id.to_string(),
                        epoch,
                        source: crate::app::state::lx::work_mode::PendingBuildSource::Reviewed {
                            request_id: request_id.to_string(),
                            content_version: content_version.to_string(),
                            approval_operation_id: operation_id.to_string(),
                            review_title: pending.title,
                            review_body: pending.body,
                        },
                        custom_message,
                        post_consume_revision,
                    });
            }
            true
        }
        BuildReviewDecision::StayInPlan | BuildReviewDecision::ReturnToBuildEmpty => false,
    }
}

/// 无正式 `request_build` 提案时（多轮 Plan Q&A / 未提交绑定文档）：先在 Plan 模式下启动 `/compact`，
/// 压缩完成后由 `compact.rs` 调用 `finalize_direct_build_from_plan` 自动切 Build 并派发实施轮次。
pub(super) fn start_compact_and_build_from_plan_context(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    epoch: u64,
    bound_docs: Vec<String>,
    custom_message: Option<String>,
) -> bool {
    let prev_compact_op = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.compact.running.clone());
    update::compact_command(state, pane);
    let compact_op_id = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.compact.running.clone())
        .filter(|op| prev_compact_op.as_deref() != Some(op.as_str()));
    let Some(compact_operation_id) = compact_op_id else {
        return true;
    };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        let post_consume_revision = if custom_message.is_some() {
            target.lx.clear();
            Some(target.lx.revision())
        } else {
            None
        };
        target.lx.pending_build_after_compact =
            Some(crate::app::state::lx::work_mode::PendingBuildAfterCompact {
                compact_operation_id,
                session_id: session_id.to_string(),
                epoch,
                source: crate::app::state::lx::work_mode::PendingBuildSource::DirectPlanContext {
                    bound_docs,
                },
                custom_message,
                post_consume_revision,
            });
    }
    true
}

/// 即时或压缩完成后（无正式 `request_build` 提案路径）：在单一 DB 写事务内核验 Plan、epoch、
/// 无 pending、无文档重审要求与绑定快照 -> 切回 Build -> 仅本次提交成功者派发实施首轮。
#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_direct_build_from_plan(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    epoch: u64,
    bound_docs: &[String],
    custom_message: Option<String>,
    post_consume_revision: Option<u64>,
    from_compact: bool,
) -> bool {
    let still_valid = state.pane_anywhere(pane).is_some_and(|t| {
        t.lx.chat.session_id.as_deref() == Some(session_id)
            && t.lx.work_mode == WorkMode::Plan
            && t.lx.work_mode_epoch == epoch
    });
    if !still_valid {
        restore_frozen_custom_message_if_empty(
            state,
            pane,
            session_id,
            custom_message.as_deref(),
            post_consume_revision,
        );
        return false;
    }
    if update::work_mode::is_session_busy_for_build(state, pane) {
        restore_frozen_custom_message_if_empty(
            state,
            pane,
            session_id,
            custom_message.as_deref(),
            post_consume_revision,
        );
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                txt::LX_WORK_MODE_BUSY_BUILD,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }

    let Some(db) = persistence.database() else {
        // 持久会话 DB 不可用时禁止内存成功兜底（design §4.3.1 / S5）。
        restore_frozen_custom_message_if_empty(
            state,
            pane,
            session_id,
            custom_message.as_deref(),
            post_consume_revision,
        );
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                "Cannot switch to Build mode: database unavailable",
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    };

    let snapshot = match db.switch_plan_context_to_build(session_id, epoch, bound_docs) {
        Ok(SwitchToBuildOutcome::Switched(snapshot)) => snapshot,
        Ok(SwitchToBuildOutcome::Stale) => {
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
                update::work_mode::sync_plan_doc_review_started_across_panes(
                    state,
                    session_id,
                    authoritative.plan_doc_review_started,
                );
            }
            restore_frozen_custom_message_if_empty(
                state,
                pane,
                session_id,
                custom_message.as_deref(),
                post_consume_revision,
            );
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
        Err(err) => {
            tracing::warn!(%err, session_id, "switch_plan_context_to_build failed");
            restore_frozen_custom_message_if_empty(
                state,
                pane,
                session_id,
                custom_message.as_deref(),
                post_consume_revision,
            );
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    format!("Failed to switch to Build mode: {err}"),
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    };

    update::work_mode::sync_work_mode_across_panes(
        state,
        session_id,
        snapshot,
        Some(Vec::new()),
        None,
    );
    update::work_mode::sync_plan_doc_review_started_across_panes(state, session_id, false);
    state
        .effects
        .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
            session_id: session_id.to_string(),
        });

    let prompt =
        build_plan_context_execution_prompt(bound_docs, custom_message.as_deref(), from_compact);
    let (saved_draft, unchanged_since_consume) = state
        .pane_mut_anywhere(pane)
        .map(|target| {
            let unchanged = post_consume_revision.is_none_or(|rev| target.lx.revision() == rev);
            let draft = (!target.lx.input.is_empty()).then(|| target.lx.serialized_input());
            target.lx.clear();
            target.lx.import_full_text(&prompt);
            (draft, unchanged)
        })
        .unwrap_or((None, false));
    let turns_before = state
        .effects
        .iter()
        .filter(|e| matches!(e, crate::app::effects::Effect::BeginChatTurn { .. }))
        .count();
    let sent_ok = update::try_send_synthetic(state, pane);
    let turns_after = state
        .effects
        .iter()
        .filter(|e| matches!(e, crate::app::effects::Effect::BeginChatTurn { .. }))
        .count();
    let dispatched = sent_ok && turns_after > turns_before;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        if !dispatched {
            target.lx.clear();
            if let Some(draft) = saved_draft.as_deref().filter(|d| !d.trim().is_empty()) {
                target.lx.import_full_text(draft);
            } else if unchanged_since_consume
                && let Some(msg) = custom_message.as_deref().filter(|m| !m.trim().is_empty())
            {
                target.lx.import_full_text(msg);
            }
        } else if let Some(draft) = saved_draft
            && !draft.trim().is_empty()
        {
            target.lx.import_full_text(&draft);
        }
    }
    if dispatched {
        let toast_text = if from_compact {
            txt::LX_WORK_MODE_COMPACT_SWITCHED_BUILD
        } else {
            txt::LX_WORK_MODE_SWITCHED_BUILD_FROM_PLAN
        };
        update::show_lx_toast(
            state,
            pane,
            Toast::new(ToastKind::Default, toast_text, Some(pane), Instant::now()),
        );
    } else {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                "Switched to Build mode, but could not start turn",
                Some(pane),
                Instant::now(),
            ),
        );
    }
    true
}

/// 若窗格仍绑定目标会话、输入框为空且编辑器修订号未被后续编辑推进，将冻结的 `custom_message` 还原到输入框。
pub(super) fn restore_frozen_custom_message_if_empty(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    custom_message: Option<&str>,
    post_consume_revision: Option<u64>,
) {
    let Some(draft) = custom_message.filter(|s| !s.trim().is_empty()) else {
        return;
    };
    if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(session_id)
        && target.lx.input.trim().is_empty()
        && post_consume_revision.is_none_or(|rev| target.lx.revision() == rev)
    {
        target.lx.import_full_text(draft);
    }
}

/// 批准前/压缩前 Fail-Closed 核验待审单及绑定文档 SHA-256；返回 `None` 表示核验失败并已弹 toast。
fn verify_pending_review_for_approval(
    state: &mut AppState,
    db: &crate::db::Database,
    pane: PaneId,
    session_id: &str,
    request_id: &str,
    epoch: u64,
    content_version: &str,
) -> Option<BuildReviewRequest> {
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
            return None;
        }
    };
    let Some(pending_req) = pending.filter(|p| p.request_id == request_id) else {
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
        return None;
    };
    if let ReviewBody::Documents { files } = &pending_req.body {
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
            return None;
        };
        let rels: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        let current_version = match verify_bound_documents_detailed(&root, &rels) {
            Ok(verified) => ReviewBody::Documents { files: verified }.content_version(),
            Err(VerifyBoundDocsError::Unavailable(reason)) => {
                // 暂时性读取故障（根目录不可用/权限/IO 异常）：拒绝本次执行并允许重试，绝不作废待审单。
                update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Warning,
                        format!("Could not verify plan documents; try again ({reason})"),
                        Some(pane),
                        Instant::now(),
                    ),
                );
                return None;
            }
            Err(VerifyBoundDocsError::DocumentInvalid(_)) => String::new(),
        };
        if current_version != content_version {
            match db.invalidate_build_review_if_matches(
                session_id,
                request_id,
                epoch,
                content_version,
            ) {
                Ok(true) => {
                    for pane_id in state.all_pane_ids() {
                        if let Some(target) = state.pane_mut_anywhere(pane_id)
                            && target.lx.chat.session_id.as_deref() == Some(session_id)
                        {
                            if target
                                .lx
                                .pending_build_review
                                .as_ref()
                                .is_some_and(|r| r.request_id == request_id)
                            {
                                target.lx.pending_build_review = None;
                            }
                            if matches!(
                                &target.lx.slash,
                                Some(crate::app::state::SlashPanel::BuildReview(p))
                                    if p.request.as_ref().map(|r| r.request_id.as_str()) == Some(request_id)
                            ) {
                                target.lx.slash = None;
                            }
                            target.lx.plan_doc_review_started = true;
                            target.lx.pending_build_after_compact = None;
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
                }
                Ok(false) => {
                    // 影响 0 行（例如已有更新的 v2 提案提交）：重读 DB 最新权威状态，绝不覆盖新单。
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
                        update::work_mode::sync_plan_doc_review_started_across_panes(
                            state,
                            session_id,
                            authoritative.plan_doc_review_started,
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
                }
                Err(err) => {
                    tracing::warn!(%err, session_id, request_id, "conditional review invalidation failed");
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Danger,
                            format!("Failed to update stale review state: {err}"),
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                }
            }
            return None;
        }
    }
    Some(pending_req)
}

/// 事务化批准切入 Build 模式并发起带显式计划交接提示词的实施轮（即时批准与压缩后回调共用）。
#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_approve_and_build(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    request_id: &str,
    epoch: u64,
    content_version: &str,
    operation_id: &str,
    review_snapshot: Option<(String, ReviewBody)>,
    custom_message: Option<String>,
    post_consume_revision: Option<u64>,
    compacted: bool,
) -> bool {
    let from_compact = review_snapshot.is_some() || compacted;
    let Some(db) = persistence.database() else {
        restore_frozen_custom_message_if_empty(
            state,
            pane,
            session_id,
            custom_message.as_deref(),
            post_consume_revision,
        );
        return false;
    };
    let Some(verified_pending) = verify_pending_review_for_approval(
        state,
        db,
        pane,
        session_id,
        request_id,
        epoch,
        content_version,
    ) else {
        restore_frozen_custom_message_if_empty(
            state,
            pane,
            session_id,
            custom_message.as_deref(),
            post_consume_revision,
        );
        return true;
    };
    if update::work_mode::is_session_busy_for_build(state, pane) {
        restore_frozen_custom_message_if_empty(
            state,
            pane,
            session_id,
            custom_message.as_deref(),
            post_consume_revision,
        );
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                txt::LX_WORK_MODE_BUSY_BUILD,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }
    let plan_meta = Some((verified_pending.title, verified_pending.body)).or(review_snapshot);

    match db.approve_build_review(session_id, request_id, epoch, content_version, operation_id) {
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
            let mut dispatched = false;
            if let Some(target) = state.pane_mut_anywhere(pane)
                && target.lx.chat.session_id.as_deref() == Some(session_id)
                && !target.lx.chat.request.is_busy()
            {
                let has_custom = custom_message.is_some();
                let handoff_prompt = match &plan_meta {
                    Some((title, body)) => build_approved_execution_prompt(
                        title,
                        body,
                        content_version,
                        custom_message.as_deref(),
                        compacted,
                    ),
                    None => build_approved_execution_prompt(
                        "",
                        &ReviewBody::Proposal {
                            text: String::new(),
                        },
                        content_version,
                        custom_message.as_deref(),
                        compacted,
                    ),
                };
                let unchanged_since_consume =
                    post_consume_revision.is_none_or(|rev| target.lx.revision() == rev);
                // 仅当即时批准并显式带当前输入框草稿（`!from_compact && has_custom`）时消费输入框；
                // 其余路径（无草稿，或压缩后批准——旧草稿在压缩开始时已清空，输入框中若有内容是用户压缩期间新输入的）
                // 均先暂存并还原当前输入框，绝不覆写用户在压缩期间的新输入。
                let preserve_current_input = from_compact || !has_custom;
                let saved_draft = (preserve_current_input && !target.lx.input.is_empty())
                    .then(|| target.lx.serialized_input());
                target.lx.replace_input(&handoff_prompt);
                let turns_before = state
                    .effects
                    .iter()
                    .filter(|e| matches!(e, crate::app::effects::Effect::BeginChatTurn { .. }))
                    .count();
                let sent_ok = update::try_send_synthetic(state, pane);
                let turns_after = state
                    .effects
                    .iter()
                    .filter(|e| matches!(e, crate::app::effects::Effect::BeginChatTurn { .. }))
                    .count();
                dispatched = sent_ok && turns_after > turns_before;
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if !dispatched {
                        // 派发失败时必须先清除内部 `<build_approved>` XML，绝不留在用户编辑器里。
                        target.lx.clear();
                        if let Some(draft) = saved_draft.as_deref().filter(|d| !d.trim().is_empty())
                        {
                            target.lx.import_full_text(draft);
                        } else if unchanged_since_consume
                            && let Some(msg) =
                                custom_message.as_deref().filter(|m| !m.trim().is_empty())
                        {
                            target.lx.import_full_text(msg);
                        }
                    } else if let Some(draft) = saved_draft.as_deref() {
                        target.lx.import_full_text(draft);
                    }
                }
            } else {
                restore_frozen_custom_message_if_empty(
                    state,
                    pane,
                    session_id,
                    custom_message.as_deref(),
                    post_consume_revision,
                );
            }
            if dispatched {
                update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        if compacted {
                            txt::LX_WORK_MODE_COMPACT_APPROVED_BUILD
                        } else {
                            txt::LX_WORK_MODE_APPROVED_BUILD
                        },
                        Some(pane),
                        Instant::now(),
                    ),
                );
            } else {
                update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Warning,
                        "Switched to Build mode, but could not start turn.",
                        Some(pane),
                        Instant::now(),
                    ),
                );
            }
            true
        }
        Ok(ApproveReviewOutcome::AlreadyConsumed) => {
            restore_frozen_custom_message_if_empty(
                state,
                pane,
                session_id,
                custom_message.as_deref(),
                post_consume_revision,
            );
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
            restore_frozen_custom_message_if_empty(
                state,
                pane,
                session_id,
                custom_message.as_deref(),
                post_consume_revision,
            );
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
            restore_frozen_custom_message_if_empty(
                state,
                pane,
                session_id,
                custom_message.as_deref(),
                post_consume_revision,
            );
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

/// 处理模型 `enter_plan` 工具请求：排除当前主轮本身，但拒绝存在其他活跃写者时的进入；
/// 若会话已处于 Plan 模式，则合并补充 `bound_docs` 并通过 `set_plan_bound_docs` 持久化。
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
    let (already_in_plan, existing_docs) = if let Some(db) = persistence.database() {
        match db.session_work_mode(&key.session) {
            Ok(wm) => (wm.mode == WorkMode::Plan, wm.bound_docs),
            Err(err) => {
                let _ = reply.send(Err(HostError::Failed {
                    code: format!("enter_plan_read_failed: {err}"),
                }));
                return false;
            }
        }
    } else {
        state
            .pane_anywhere(key.pane)
            .map(|p| {
                (
                    p.lx.work_mode == WorkMode::Plan,
                    p.lx.plan_bound_docs.clone(),
                )
            })
            .unwrap_or((false, Vec::new()))
    };
    if !already_in_plan && let Some(blocker) = other_writers_blocker(state, &key) {
        let _ = reply.send(Ok(EnterPlanOutcome::Blocked {
            reason: blocker.to_string(),
        }));
        return false;
    }
    let effective_docs = if already_in_plan {
        match crate::chat::work_mode::merge_bound_docs(&existing_docs, &args.bound_docs) {
            Ok(merged) => merged,
            Err(reason) => {
                let _ = reply.send(Ok(EnterPlanOutcome::Blocked { reason }));
                return false;
            }
        }
    } else {
        args.bound_docs
    };
    if already_in_plan && effective_docs == existing_docs {
        // 已在 Plan 模式且未新增绑定文档：幂等返回当前快照，不递增 epoch 也不作废现有待审提案。
        let current_epoch = state
            .pane_anywhere(key.pane)
            .map_or(1, |p| p.lx.work_mode_epoch);
        let _ = reply.send(Ok(EnterPlanOutcome::Entered {
            snapshot: ModeSnapshot {
                mode: WorkMode::Plan,
                epoch: current_epoch,
            },
            bound_docs: effective_docs,
        }));
        return false;
    }
    let snapshot = if let Some(db) = persistence.database() {
        let result = if already_in_plan {
            db.set_plan_bound_docs(&key.session, &effective_docs)
        } else {
            db.set_session_work_mode(&key.session, WorkMode::Plan, Some(&effective_docs), true)
        };
        match result {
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
        Some(effective_docs.clone()),
        None,
    );
    if !already_in_plan {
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
    }
    let _ = reply.send(Ok(EnterPlanOutcome::Entered {
        snapshot,
        bound_docs: effective_docs,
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
            if !args.files.is_empty() {
                let mut norm_bound = Vec::with_capacity(bound_docs.len());
                for raw in &bound_docs {
                    if let Ok(n) = normalize_plan_doc_relative(raw)
                        && !norm_bound.contains(&n)
                    {
                        norm_bound.push(n);
                    }
                }
                norm_bound.sort();
                let mut norm_args = Vec::with_capacity(args.files.len());
                for raw in &args.files {
                    match normalize_plan_doc_relative(raw) {
                        Ok(n) => {
                            if !norm_args.contains(&n) {
                                norm_args.push(n);
                            }
                        }
                        Err(reason) => {
                            let _ = reply.send(Ok(RequestBuildOutcome::Rejected { reason }));
                            return false;
                        }
                    }
                }
                norm_args.sort();
                if norm_bound != norm_args {
                    let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
                        reason: "Submitted files do not match the session's bound plan documents. Update bindings with bind_plan_docs before requesting review.".into(),
                    }));
                    return false;
                }
            }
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
    let (effective_req, reused) = if let Some(db) = persistence.database() {
        match db.create_or_reuse_build_review(&req) {
            Ok(CreateBuildReviewOutcome::Created(created)) => (created, false),
            Ok(CreateBuildReviewOutcome::Reused(existing)) => (existing, true),
            Err(crate::db::DbError::InvalidToolTransition) => {
                let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
                    reason: "Plan documents require a new document review; submit updated files instead of a text proposal.".into(),
                }));
                return false;
            }
            Err(err) => {
                let _ = reply.send(Ok(RequestBuildOutcome::Rejected {
                    reason: format!("Failed to persist build review request: {err}"),
                }));
                return false;
            }
        }
    } else {
        (req, false)
    };
    if matches!(effective_req.body, ReviewBody::Documents { .. }) {
        update::work_mode::sync_plan_doc_review_started_across_panes(state, &key.session, true);
    }
    if reused {
        if let Some(t) = state.pane_mut_anywhere(key.pane) {
            t.lx.pending_build_review = Some(effective_req.clone());
        }
    } else {
        update::work_mode::open_build_review_panel(state, key.pane, effective_req.clone());
    }
    // 本地多窗格同会话下，同步其它挂载窗格的 `pending_build_review`（不抢占其当前面板）。
    for other_pane in state.all_pane_ids() {
        if other_pane != key.pane
            && let Some(t) = state.pane_mut_anywhere(other_pane)
            && t.lx.chat.session_id.as_deref() == Some(key.session.as_str())
        {
            t.lx.pending_build_review = Some(effective_req.clone());
        }
    }
    let (resolved_files, resolved_proposal) = match &effective_req.body {
        ReviewBody::Documents { files } => (files.iter().map(|f| f.path.clone()).collect(), None),
        ReviewBody::Proposal { text } => (Vec::new(), Some(text.clone())),
    };
    let short_ver = &effective_req.content_version[..effective_req.content_version.len().min(8)];
    let summary = if reused {
        format!(
            "Plan documents are unchanged; existing build approval request '{}' (version {short_ver}) remains open for user review.",
            effective_req.title,
        )
    } else if !resolved_files.is_empty() {
        format!(
            "Build approval request '{}' submitted for {} document(s) (version {short_ver}). Wait for explicit user approval in the Build Approval panel; do not modify code until the host switches to Build mode.",
            effective_req.title,
            resolved_files.len(),
        )
    } else {
        format!(
            "Build approval request '{}' submitted (version {short_ver}). Wait for explicit user approval in the Build Approval panel; do not modify code until the host switches to Build mode.",
            effective_req.title,
        )
    };
    let _ = reply.send(Ok(RequestBuildOutcome::Submitted {
        request_id: effective_req.request_id,
        content_version: effective_req.content_version,
        summary,
        title: effective_req.title,
        files: resolved_files,
        proposal: resolved_proposal,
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

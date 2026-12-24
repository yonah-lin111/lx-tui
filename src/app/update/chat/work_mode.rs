//! 会话工作模式（`/plan`、`/build` 与独立 Build Approval 面板）的纯状态更新。
//!
//! 契约：
//! - 手动 `/plan` 在主任务、shell/命令、可写子代理、外部代理、排队/steer 或压缩活跃时必须拒绝，
//!   保留草稿与原模式，不排队、不强杀在途任务；
//! - `/plan [task]` 在空白新会话上立即切换 `work_mode = Plan`，确保首个请求即受限；
//! - `/build` 与 `request_build` 共享同一 `SlashPanel::BuildReview` 独立审批入口，
//!   只有用户显式确认 `Approve and build` 才发射 `Effect::ResolveBuildReview`；
//! - 反馈 toast 一律落 lx 窗格内（`show_lx_toast`）。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::lx::work_mode::{BuildReviewOptionKind, BuildReviewPanel};
use crate::app::state::{AppState, LxEntry, SlashPanel};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::agent::AgentRole;
use crate::chat::work_mode::{BuildReviewDecision, BuildReviewRequest, ModeSnapshot, WorkMode};
use crate::tiling::PaneId;
use crate::ui::text::work_mode as txt;

/// 检查手动切入 Plan 模式是否存在活跃写者或繁忙任务；有则返回具体英文阻塞说明。
pub fn busy_plan_entry_blocker(state: &AppState, pane: PaneId) -> Option<&'static str> {
    let target = state.pane_anywhere(pane)?;
    if target.lx.compact.is_running() {
        return Some(txt::LX_WORK_MODE_BUSY_COMPACT);
    }
    if target.lx.chat.request.is_busy() || target.lx.chat.status.streaming {
        return Some(txt::LX_WORK_MODE_BUSY_MAIN);
    }
    if let Some(sid) = target.lx.chat.session_id.as_deref()
        && state.daemon.status_for(sid).is_some()
    {
        return Some(txt::LX_WORK_MODE_BUSY_MAIN);
    }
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
    if !target.lx.chat.queue.is_empty()
        || !target.lx.chat.pending_steers.is_empty()
        || !target.lx.pending_actions.is_empty()
    {
        return Some(txt::LX_WORK_MODE_BUSY_QUEUE);
    }
    None
}

/// 拦截直接敲入的 `/plan [task]` 或 `/build`（在排队/steer 之前执行，确保忙时拒绝而不被误发）。
pub fn try_submit_work_mode_command(state: &mut AppState, pane: PaneId) -> bool {
    let raw = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        if !state.is_lx_pane(pane) || !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid)
        {
            return false;
        }
        target.lx.input.trim().to_string()
    };
    if raw == "/plan" {
        return apply_plan_command(state, pane, None);
    }
    if let Some(rest) = raw.strip_prefix("/plan ") {
        let task = rest.trim();
        let opt = (!task.is_empty()).then_some(task);
        return apply_plan_command(state, pane, opt);
    }
    if raw == "/build" {
        return apply_build_command(state, pane);
    }
    false
}

/// 执行 `/plan [task]`：空闲切换 Plan 并落库，可选附带立即发送的任务；忙时拒绝且保留草稿。
pub fn apply_plan_command(state: &mut AppState, pane: PaneId, task: Option<&str>) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid) {
        return false;
    }
    let already_plan = target.lx.work_mode == WorkMode::Plan;
    let session_id = target.lx.chat.session_id.clone();

    if !already_plan {
        if let Some(blocker) = busy_plan_entry_blocker(state, pane) {
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.slash = None;
            }
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(ToastKind::Warning, blocker, Some(pane), Instant::now()),
            );
            return true;
        }
        let next_epoch = {
            let Some(t) = state.pane_mut_anywhere(pane) else {
                return false;
            };
            t.lx.work_mode = WorkMode::Plan;
            t.lx.work_mode_epoch = t.lx.work_mode_epoch.saturating_add(1);
            t.lx.pending_build_review = None;
            t.lx.slash = None;
            t.lx.work_mode_epoch
        };
        if let Some(sid) = session_id {
            sync_work_mode_across_panes(
                state,
                &sid,
                ModeSnapshot {
                    mode: WorkMode::Plan,
                    epoch: next_epoch,
                },
                None,
                None,
            );
            state.effects.push(Effect::PersistWorkMode {
                pane,
                session_id: sid,
                mode: WorkMode::Plan,
                bound_docs: None,
                record_switch: true,
            });
        }
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                txt::LX_WORK_MODE_ENTERED_PLAN,
                Some(pane),
                Instant::now(),
            ),
        );
    } else if task.is_none() {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.slash = None;
            t.lx.clear();
        }
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                txt::LX_WORK_MODE_ALREADY_PLAN,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }

    if let Some(prompt) = task {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.slash = None;
            t.lx.replace_input(prompt);
        }
        return super::try_send(state, pane);
    }
    if let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.clear();
    }
    true
}

/// 执行 `/build`：复用独立审批面板，绝不直接改枚举放行。
pub fn apply_build_command(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid) {
        return false;
    }
    if target.lx.work_mode == WorkMode::Build {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.slash = None;
            t.lx.clear();
        }
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                txt::LX_WORK_MODE_ALREADY_BUILD,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }

    let pending = target.lx.pending_build_review.clone();
    let has_bound_docs = !target.lx.plan_bound_docs.is_empty();
    if let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.clear();
    }
    if let Some(req) = pending {
        open_build_review_panel(state, pane, req);
        return true;
    }
    if !has_bound_docs {
        // 空白 Plan（无提案且从未绑定文档）：允许显式确认退出空 Plan，不自动发新轮。
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.slash = Some(SlashPanel::BuildReview(Box::new(
                BuildReviewPanel::for_empty_plan(),
            )));
        }
        return true;
    }
    if let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.slash = None;
    }
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Warning,
            txt::LX_WORK_MODE_REVIEW_MISSING_DOCS,
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

/// 在指定窗格打开独立 Build Approval 面板（供 `/build` 与 `request_build` 工具共用）。
pub fn open_build_review_panel(state: &mut AppState, pane: PaneId, req: BuildReviewRequest) {
    if let Some(t) = state.pane_mut_anywhere(pane) {
        let used_percent = t.lx.chat.context_used_percent();
        t.lx.pending_build_review = Some(req.clone());
        t.lx.dismissed_build_review_id = None;
        t.lx.slash = Some(SlashPanel::BuildReview(Box::new(
            BuildReviewPanel::for_review_with_usage(req, used_percent),
        )));
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
}

/// 待审态用户关闭面板后手动发消息时，弹出保留草稿的审批面板（批准切 Build / 压缩并切 Build / 继续追问 / 修订文档）。
pub fn open_build_review_with_draft(state: &mut AppState, pane: PaneId, req: BuildReviewRequest) {
    if let Some(t) = state.pane_mut_anywhere(pane) {
        let used_percent = t.lx.chat.context_used_percent();
        let intent = t.lx.plan_review_draft_intent.take();
        t.lx.pending_build_review = Some(req.clone());
        t.lx.dismissed_build_review_id = None;
        t.lx.slash = Some(SlashPanel::BuildReview(Box::new(
            BuildReviewPanel::for_review_with_draft_and_intent(req, used_percent, intent),
        )));
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
}

/// 临时绕过 `pending_build_review` 拦截发送 Plan 追问消息，发送完成后恢复待审提案供多轮继续审批。
pub fn send_lx_bypass_build_review(state: &mut AppState, pane: PaneId) -> bool {
    let saved = state
        .pane_mut_anywhere(pane)
        .and_then(|t| t.lx.pending_build_review.take());
    let sent = super::try_send(state, pane);
    if let Some(req) = saved
        && let Some(t) = state.pane_mut_anywhere(pane)
        && t.lx.work_mode == WorkMode::Plan
        && t.lx.pending_build_review.is_none()
    {
        t.lx.pending_build_review = Some(req);
    }
    sent
}

/// 确认独立 Build Approval 面板当前高亮选项。
pub fn apply_build_review_enter(state: &mut AppState, pane: PaneId) -> bool {
    let (panel, session_id) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let Some(SlashPanel::BuildReview(panel)) = target.lx.slash.as_ref() else {
            return false;
        };
        (panel.clone(), target.lx.chat.session_id.clone())
    };
    let Some(opt_kind) = panel.active_option().map(|opt| opt.kind.clone()) else {
        return true;
    };
    if let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.slash = None;
    }
    match opt_kind {
        BuildReviewOptionKind::StayInPlan => {
            // 仅关闭面板，保持 Plan 与待审提案（可随时 `/build` 重开），并记住已关闭 ID 防重连反复弹窗。
            if let Some(req) = panel.request.as_ref()
                && let Some(t) = state.pane_mut_anywhere(pane)
            {
                t.lx.dismissed_build_review_id = Some(req.request_id.clone());
            }
            true
        }
        BuildReviewOptionKind::ReturnToBuildEmpty => {
            let next_epoch = {
                let Some(t) = state.pane_mut_anywhere(pane) else {
                    return false;
                };
                t.lx.work_mode = WorkMode::Build;
                t.lx.work_mode_epoch = t.lx.work_mode_epoch.saturating_add(1);
                t.lx.plan_bound_docs.clear();
                t.lx.pending_build_review = None;
                t.lx.work_mode_epoch
            };
            if let Some(sid) = session_id {
                sync_work_mode_across_panes(
                    state,
                    &sid,
                    ModeSnapshot {
                        mode: WorkMode::Build,
                        epoch: next_epoch,
                    },
                    Some(Vec::new()),
                    None,
                );
                state.effects.push(Effect::PersistWorkMode {
                    pane,
                    session_id: sid,
                    mode: WorkMode::Build,
                    bound_docs: Some(Vec::new()),
                    record_switch: true,
                });
            }
            crate::app::update::show_lx_toast(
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
        BuildReviewOptionKind::ApproveAndBuild => {
            let Some(req) = panel.request else {
                return true;
            };
            let operation_id = crate::db::new_external_id("approve-build");
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: req.session_id.clone(),
                request_id: req.request_id.clone(),
                epoch: req.epoch,
                content_version: req.content_version.clone(),
                operation_id,
                decision: BuildReviewDecision::ApproveAndBuild,
            });
            true
        }
        BuildReviewOptionKind::ApproveAndBuildWithDraft => {
            let Some(req) = panel.request else {
                return true;
            };
            let draft = state
                .pane_anywhere(pane)
                .map(|t| t.lx.input.trim().to_string())
                .unwrap_or_default();
            let operation_id = crate::db::new_external_id("approve-build");
            let decision = if draft.is_empty() {
                BuildReviewDecision::ApproveAndBuild
            } else {
                BuildReviewDecision::ApproveAndBuildWithMessage { message: draft }
            };
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: req.session_id.clone(),
                request_id: req.request_id.clone(),
                epoch: req.epoch,
                content_version: req.content_version.clone(),
                operation_id,
                decision,
            });
            true
        }
        BuildReviewOptionKind::CompactAndBuild
        | BuildReviewOptionKind::CompactAndBuildWithDraft => {
            let Some(req) = panel.request else {
                return true;
            };
            let busy = state.pane_anywhere(pane).is_some_and(|t| {
                t.lx.chat.request.is_busy()
                    || t.lx.compact.is_running()
                    || t.lx.chat.has_running_shell()
                    || !t.lx.pending_actions.is_empty()
            });
            if busy {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Warning,
                        crate::ui::text::LX_COMPACT_BUSY,
                        Some(pane),
                        Instant::now(),
                    ),
                );
                return true;
            }
            let decision = if matches!(opt_kind, BuildReviewOptionKind::CompactAndBuildWithDraft) {
                let draft = state
                    .pane_anywhere(pane)
                    .map(|t| t.lx.input.trim().to_string())
                    .unwrap_or_default();
                if draft.is_empty() {
                    BuildReviewDecision::CompactAndBuild
                } else {
                    BuildReviewDecision::CompactAndBuildWithMessage { message: draft }
                }
            } else {
                BuildReviewDecision::CompactAndBuild
            };
            let operation_id = crate::db::new_external_id("approve-build");
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: req.session_id.clone(),
                request_id: req.request_id.clone(),
                epoch: req.epoch,
                content_version: req.content_version.clone(),
                operation_id,
                decision,
            });
            true
        }
        BuildReviewOptionKind::AskFollowUpInPlan => {
            let Some(req) = panel.request else {
                return true;
            };
            let draft = state
                .pane_anywhere(pane)
                .map(|t| t.lx.input.trim().to_string())
                .unwrap_or_default();
            if draft.is_empty() {
                // 无草稿态：关闭面板、保留待审提案与绑定文档，记住追问意图以便下次输入回车自动高亮。
                if let Some(t) = state.pane_mut_anywhere(pane) {
                    t.lx.dismissed_build_review_id = Some(req.request_id.clone());
                    t.lx.plan_review_draft_intent =
                        Some(crate::app::state::lx::work_mode::PlanReviewDraftIntent::AskFollowUp);
                }
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        txt::LX_WORK_MODE_FOLLOW_UP_PROMPT,
                        Some(pane),
                        Instant::now(),
                    ),
                );
                return true;
            }
            let Some(sid) = session_id else {
                return true;
            };
            // 带草稿态：保留 pending_build_review 与 plan_bound_docs，发出追问并在回复完成后自动重弹审批面板。
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.clear_for_command();
                t.lx.dismissed_build_review_id = Some(req.request_id.clone());
                t.lx.plan_review_draft_intent = None;
                t.lx.reopen_build_review_after_turn = true;
            }
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: sid,
                request_id: req.request_id,
                epoch: req.epoch,
                content_version: req.content_version,
                operation_id: crate::db::new_external_id("follow-up-plan"),
                decision: BuildReviewDecision::AskFollowUp { question: draft },
            });
            true
        }
        BuildReviewOptionKind::RevisePlanDocs => {
            let Some(req) = panel.request else {
                return true;
            };
            let draft = state
                .pane_anywhere(pane)
                .map(|t| t.lx.input.trim().to_string())
                .unwrap_or_default();
            if draft.is_empty() {
                // 无草稿态：关闭面板、保持 Plan 模式与绑定文档，记住修订意图以便下次输入回车自动高亮。
                if let Some(t) = state.pane_mut_anywhere(pane) {
                    t.lx.dismissed_build_review_id = Some(req.request_id.clone());
                    t.lx.plan_review_draft_intent =
                        Some(crate::app::state::lx::work_mode::PlanReviewDraftIntent::ReviseDocs);
                }
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        txt::LX_WORK_MODE_REVISE_DOCS_PROMPT,
                        Some(pane),
                        Instant::now(),
                    ),
                );
                return true;
            }
            let Some(sid) = session_id else {
                return true;
            };
            // 带草稿态：作废旧版本提案（但保留 plan_bound_docs），让模型修改绑定 .md 后再次 request_build。
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.clear_for_command();
                t.lx.pending_build_review = None;
                t.lx.dismissed_build_review_id = None;
                t.lx.plan_review_draft_intent = None;
                t.lx.reopen_build_review_after_turn = false;
            }
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: sid,
                request_id: req.request_id,
                epoch: req.epoch,
                content_version: req.content_version,
                operation_id: crate::db::new_external_id("revise-plan-docs"),
                decision: BuildReviewDecision::RevisePlanDocs { feedback: draft },
            });
            true
        }
        BuildReviewOptionKind::RequestChanges => {
            let Some(req) = panel.request else {
                return true;
            };
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.pending_build_review = None;
            }
            let operation_id = crate::db::new_external_id("reject-build");
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: req.session_id.clone(),
                request_id: req.request_id.clone(),
                epoch: req.epoch,
                content_version: req.content_version.clone(),
                operation_id,
                decision: BuildReviewDecision::RequestChanges {
                    feedback: String::new(),
                },
            });
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Default,
                    txt::LX_WORK_MODE_REVIEW_REJECTED,
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
        BuildReviewOptionKind::SendAsPlanFeedback => {
            let Some(req) = panel.request else {
                return true;
            };
            let draft = state
                .pane_anywhere(pane)
                .map(|t| t.lx.input.trim().to_string())
                .unwrap_or_default();
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.pending_build_review = None;
            }
            let operation_id = crate::db::new_external_id("reject-build");
            state.effects.push(Effect::ResolveBuildReview {
                pane,
                session_id: req.session_id.clone(),
                request_id: req.request_id.clone(),
                epoch: req.epoch,
                content_version: req.content_version.clone(),
                operation_id,
                decision: BuildReviewDecision::RequestChanges { feedback: draft },
            });
            true
        }
    }
}

/// 将主机权威模式状态同步到绑定同一 `session_id` 的所有窗格。
pub fn sync_work_mode_across_panes(
    state: &mut AppState,
    session_id: &str,
    snapshot: ModeSnapshot,
    bound_docs: Option<Vec<String>>,
    pending_review: Option<BuildReviewRequest>,
) {
    let mut updated = Vec::new();
    for pane_id in state.all_pane_ids() {
        if let Some(target) = state.pane_mut_anywhere(pane_id)
            && target.lx.chat.session_id.as_deref() == Some(session_id)
        {
            target.lx.work_mode = snapshot.mode;
            target.lx.work_mode_epoch = snapshot.epoch;
            if let Some(docs) = bound_docs.as_ref() {
                target.lx.plan_bound_docs = docs.clone();
            } else if snapshot.mode == WorkMode::Build {
                target.lx.plan_bound_docs.clear();
            }
            target.lx.pending_build_review = pending_review.clone();
            if snapshot.mode == WorkMode::Build {
                target.lx.pending_build_after_compact = None;
                if matches!(target.lx.slash, Some(SlashPanel::BuildReview(_))) {
                    target.lx.slash = None;
                }
            }
            updated.push(pane_id);
        }
    }
    for pane_id in updated {
        crate::app::update::mark_pane_layout_dirty(state, pane_id);
    }
}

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

/// 检查从 Plan 切回/启动 Build 时本窗格或同会话其他窗格是否繁忙（含主轮、压缩、命令、子代理、队列）。
pub(super) fn is_session_busy_for_build(state: &AppState, pane: PaneId) -> bool {
    if busy_plan_entry_blocker(state, pane).is_some() {
        return true;
    }
    let session_id = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.chat.session_id.as_deref());
    let Some(sid) = session_id else {
        return false;
    };
    state.all_pane_ids().into_iter().any(|other_id| {
        other_id != pane
            && state.pane_anywhere(other_id).is_some_and(|t| {
                t.lx.chat.session_id.as_deref() == Some(sid)
                    && (t.lx.chat.request.is_busy()
                        || t.lx.chat.status.streaming
                        || t.lx.compact.is_running()
                        || t.lx.chat.has_running_shell()
                        || t.lx.chat.has_running_exec_command()
                        || !t.lx.pending_actions.is_empty())
            })
    })
}

/// 拦截直接敲入的 `/plan [task]` 或 `/build [note]`（首行首词触发，支持多行正文；在排队/steer 之前执行，确保忙时拒绝而不被误发）。
pub fn try_submit_work_mode_command(state: &mut AppState, pane: PaneId) -> bool {
    let raw = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        if !state.is_lx_pane(pane) || !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid)
        {
            return false;
        }
        target.lx.input.clone()
    };
    if let Some(task) = crate::app::state::lx::slash::parse_plan_command(&raw) {
        return apply_plan_command(state, pane, task);
    }
    if let Some(note) = crate::app::state::lx::slash::parse_build_command(&raw) {
        return apply_build_command_with_note(state, pane, note);
    }
    false
}

/// 执行 `/plan [task]`：空闲切换 Plan 并落库，可选附带立即发送的任务；忙时拒绝且保留草稿。
/// 快捷键 `Shift+Tab` 切换 Plan / Build：
/// - `WorkMode::Build` -> 直接切入 Plan（保留输入框草稿，忙时警告）；
/// - `WorkMode::Plan` -> 打开 Build 选择面板（保留输入框草稿供后续附言透传）。
pub fn toggle_work_mode_shortcut(state: &mut AppState, pane: PaneId) -> bool {
    let Some(mode) = state
        .pane_anywhere(pane)
        .filter(|t| matches!(t.lx.entry, LxEntry::Native | LxEntry::Hybrid))
        .map(|t| t.lx.work_mode)
    else {
        return false;
    };
    match mode {
        WorkMode::Build => apply_plan_command_inner(state, pane, None, true),
        WorkMode::Plan => open_build_panel_for_plan(state, pane),
    }
}

pub fn apply_plan_command(state: &mut AppState, pane: PaneId, task: Option<&str>) -> bool {
    apply_plan_command_inner(state, pane, task, false)
}

fn apply_plan_command_inner(
    state: &mut AppState,
    pane: PaneId,
    task: Option<&str>,
    preserve_input: bool,
) -> bool {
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
            if !preserve_input {
                t.lx.clear();
            }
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
        return super::try_send_from_plan_command(state, pane);
    }
    if !preserve_input && let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.clear();
    }
    true
}

/// 执行裸 `/build`：复用独立审批面板，绝不直接改枚举放行。
pub fn apply_build_command(state: &mut AppState, pane: PaneId) -> bool {
    apply_build_command_with_note(state, pane, None)
}

/// 执行 `/build [note]`：若携带单行或多行附言，剥离 `/build` 命令头并将附言保留在输入框中，
/// 供审批面板确认时自动作为 `custom_message` 透传（取消或仅切回 Build 时同样不丢稿）。
pub fn apply_build_command_with_note(
    state: &mut AppState,
    pane: PaneId,
    note: Option<&str>,
) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid) {
        return false;
    }
    if target.lx.work_mode == WorkMode::Build {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.slash = None;
            if let Some(text) = note {
                t.lx.replace_input(text);
            } else {
                t.lx.clear();
            }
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

    if let Some(t) = state.pane_mut_anywhere(pane) {
        if let Some(text) = note {
            t.lx.replace_input(text);
        } else {
            t.lx.clear();
        }
    }
    open_build_panel_for_plan(state, pane)
}

/// 在 Plan 模式下按当前会话内容打开对应 Build 选择面板（保留输入框草稿）：
/// - 存在 `pending_build_review` -> 4 项正式提案审批面板；
/// - 无正式提案但存在对话消息或已绑定文档（如多轮 Q&A / 追问清除了旧提案）-> 4 项 Plan 上下文切 Build 面板；
/// - 真正空 Plan（0 消息且无绑定文档）-> 2 项退出空 Plan 面板。
fn open_build_panel_for_plan(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let pending = target.lx.pending_build_review.clone();
    if let Some(req) = pending {
        open_build_review_panel(state, pane, req);
        return true;
    }
    let has_context = !target.lx.chat.messages.is_empty() || !target.lx.plan_bound_docs.is_empty();
    let bound_docs = target.lx.plan_bound_docs.clone();
    let used_percent = target.lx.chat.context_used_percent();
    if let Some(t) = state.pane_mut_anywhere(pane) {
        let panel = if has_context {
            BuildReviewPanel::for_plan_context_with_usage(&bound_docs, used_percent)
        } else {
            BuildReviewPanel::for_empty_plan()
        };
        t.lx.slash = Some(SlashPanel::BuildReview(Box::new(panel)));
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// 在指定窗格打开独立 Build Approval 面板（供 `/build` 与 `request_build` 工具共用）。
pub fn open_build_review_panel(state: &mut AppState, pane: PaneId, req: BuildReviewRequest) {
    if let Some(t) = state.pane_mut_anywhere(pane) {
        let used_percent = t.lx.chat.context_used_percent();
        t.lx.pending_build_review = Some(req.clone());
        t.lx.dismissed_build_review_id = None;
        t.lx.superseded_build_review_title = None;
        t.lx.slash = Some(SlashPanel::BuildReview(Box::new(
            BuildReviewPanel::for_review_with_usage(req, used_percent),
        )));
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
}

/// 确认独立 Build Approval 面板当前高亮选项。
pub fn apply_build_review_enter(state: &mut AppState, pane: PaneId) -> bool {
    let (panel, session_id, work_mode_epoch, bound_docs, custom_message) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let Some(SlashPanel::BuildReview(panel)) = target.lx.slash.as_ref() else {
            return false;
        };
        let custom_message = if let Some(note) =
            crate::app::state::lx::slash::parse_build_command(&target.lx.input)
        {
            note.map(str::to_string)
        } else {
            let draft = target.lx.input.trim();
            (!draft.is_empty()).then(|| draft.to_string())
        };
        (
            panel.clone(),
            target.lx.chat.session_id.clone(),
            target.lx.work_mode_epoch,
            target.lx.plan_bound_docs.clone(),
            custom_message,
        )
    };
    let Some(opt_kind) = panel.active_option().map(|opt| opt.kind.clone()) else {
        return true;
    };
    if let Some(t) = state.pane_mut_anywhere(pane) {
        t.lx.slash = None;
    }
    match opt_kind {
        BuildReviewOptionKind::StayInPlan => {
            // 仅关闭面板，保持 Plan、草稿与待审提案（可随时 `/build` 或 `Shift+Tab` 重开）。
            if let Some(req) = panel.request.as_ref()
                && let Some(t) = state.pane_mut_anywhere(pane)
            {
                t.lx.dismissed_build_review_id = Some(req.request_id.clone());
            }
            true
        }
        BuildReviewOptionKind::ReturnToBuildEmpty => {
            if is_session_busy_for_build(state, pane) {
                crate::app::update::show_lx_toast(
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
            let next_epoch = {
                let Some(t) = state.pane_mut_anywhere(pane) else {
                    return false;
                };
                t.lx.work_mode = WorkMode::Build;
                t.lx.work_mode_epoch = t.lx.work_mode_epoch.saturating_add(1);
                t.lx.plan_bound_docs.clear();
                t.lx.pending_build_review = None;
                t.lx.dismissed_build_review_id = None;
                t.lx.superseded_build_review_title = None;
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
            let decision = if let Some(message) = custom_message {
                if let Some(t) = state.pane_mut_anywhere(pane) {
                    t.lx.clear();
                }
                BuildReviewDecision::ApproveAndBuildWithMessage { message }
            } else {
                BuildReviewDecision::ApproveAndBuild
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
        BuildReviewOptionKind::CompactAndBuild => {
            let Some(req) = panel.request else {
                return true;
            };
            if is_session_busy_for_build(state, pane) {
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
            let operation_id = crate::db::new_external_id("approve-build");
            let decision = match custom_message {
                Some(message) => BuildReviewDecision::CompactAndBuildWithMessage { message },
                None => BuildReviewDecision::CompactAndBuild,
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
        BuildReviewOptionKind::BuildFromPlanContext => {
            if is_session_busy_for_build(state, pane) {
                crate::app::update::show_lx_toast(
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
            let next_epoch = {
                let Some(t) = state.pane_mut_anywhere(pane) else {
                    return false;
                };
                t.lx.work_mode = WorkMode::Build;
                t.lx.work_mode_epoch = t.lx.work_mode_epoch.saturating_add(1);
                t.lx.plan_bound_docs.clear();
                t.lx.pending_build_review = None;
                t.lx.dismissed_build_review_id = None;
                t.lx.superseded_build_review_title = None;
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
            let prompt = crate::chat::work_mode::build_plan_context_execution_prompt(
                &bound_docs,
                custom_message.as_deref(),
                false,
            );
            if let Some(t) = state.pane_mut_anywhere(pane) {
                t.lx.clear();
                t.lx.import_full_text(&prompt);
            }
            let dispatched = super::try_send_synthetic(state, pane);
            if dispatched {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        txt::LX_WORK_MODE_SWITCHED_BUILD_FROM_PLAN,
                        Some(pane),
                        Instant::now(),
                    ),
                );
            } else {
                if let Some(t) = state.pane_mut_anywhere(pane) {
                    t.lx.clear();
                    if let Some(draft) = custom_message {
                        t.lx.import_full_text(&draft);
                    }
                }
                crate::app::update::show_lx_toast(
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
        BuildReviewOptionKind::CompactAndBuildFromPlanContext => {
            if is_session_busy_for_build(state, pane) {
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
            let Some(sid) = session_id else {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Warning,
                        crate::ui::text::LX_COMPACT_NO_SESSION,
                        Some(pane),
                        Instant::now(),
                    ),
                );
                return true;
            };
            state.effects.push(Effect::CompactAndBuildFromPlanContext {
                pane,
                session_id: sid,
                epoch: work_mode_epoch,
                bound_docs,
                custom_message,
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
                if let Some(pending) = target.lx.pending_build_after_compact.take()
                    && let Some(draft) = pending.custom_message
                    && !draft.trim().is_empty()
                    && target.lx.input.trim().is_empty()
                {
                    target.lx.import_full_text(&draft);
                }
                target.lx.superseded_build_review_title = None;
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

/// 在主输入框直接提交路径上保守识别「明确批准并执行当前待审方案」的受限命令子集。
///
/// 仅用于识别（绝不改写原稿），要求：
/// - 整条消息无控制符、代码围栏、XML/HTML 标签、引用块、问号；
/// - 要么整条为单条白名单执行句，要么为 `## Supplementary Requirements` 模板且所有条目均为
///   「恰一条执行句 + 零或多条白名单执行方式约束」；任何未知/否定/条件/先改方案条目整条拒绝；
/// - 涉及「这两个 md」或 `design.md`/`task.md` 指代时，严格核对待审 `ReviewBody::Documents` 的文件数与扩展名/文件名。
pub(crate) fn is_explicit_build_execution_command(
    raw: &str,
    body: &crate::chat::work_mode::ReviewBody,
) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("```")
        || trimmed.contains('<')
        || trimmed.contains('>')
        || trimmed.contains('?')
        || trimmed.contains('？')
        || trimmed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return false;
    }

    // 1. 单行直接命令（不含换行）。
    if !trimmed.contains('\n') {
        if trimmed.starts_with('#') || trimmed.starts_with('>') {
            return false;
        }
        return is_explicit_execution_sentence(trimmed, body);
    }

    // 2. 受限 `## Supplementary Requirements` 模板。
    let mut lines = trimmed.lines().peekable();
    let mut in_template = false;
    if let Some(first) = lines.peek() {
        let norm_first = normalize_phrase(first);
        if norm_first == "## supplementary requirements" {
            in_template = true;
            lines.next();
        }
    }
    if !in_template {
        return false;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Field {
        None,
        Requirements,
        Notes,
        Reference,
    }
    let mut field = Field::None;
    let mut exec_count = 0usize;
    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') || line.starts_with('>') {
            return false;
        }
        let norm_header = normalize_phrase(line);
        if norm_header == "- requirements:" {
            field = Field::Requirements;
            continue;
        }
        if norm_header == "- notes:" {
            field = Field::Notes;
            continue;
        }
        if norm_header == "- reference:" {
            field = Field::Reference;
            continue;
        }
        if field == Field::None || field == Field::Reference {
            // 模板字段外内容或非空 Reference 一律不自动批准。
            return false;
        }
        let Some(item) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .map(str::trim)
        else {
            return false;
        };
        if item.is_empty() {
            return false;
        }
        if is_explicit_execution_sentence(item, body) {
            exec_count += 1;
            if exec_count > 1 {
                return false;
            }
        } else if !is_whitelisted_execution_constraint(item) {
            return false;
        }
    }
    exec_count == 1
}

fn normalize_phrase(s: &str) -> String {
    let collapsed = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    collapsed
        .trim_end_matches(['.', '。', '!', '！'])
        .trim()
        .to_string()
}

fn compact_cjk_phrase(s: &str) -> String {
    normalize_phrase(s)
        .replace('（', "(")
        .replace('）', ")")
        .replace('，', ",")
        .replace('、', ",")
        .replace(" ", "")
}

fn is_explicit_execution_sentence(
    raw: &str,
    body: &crate::chat::work_mode::ReviewBody,
) -> bool {
    let norm = normalize_phrase(raw);
    let compact = compact_cjk_phrase(raw);
    // 通用明确执行句（纯文本提案与文档提案均适用）。
    let general = matches!(
        norm.as_str(),
        "approve and build"
            | "approve & build"
            | "implement the current plan"
            | "execute the current plan"
            | "build the current plan"
    ) || matches!(
        compact.as_str(),
        "批准并执行"
            | "批准并开始执行"
            | "确认批准并执行"
            | "按当前方案执行"
            | "按方案执行"
            | "按当前计划执行"
            | "执行当前方案"
            | "执行当前计划"
    );
    if general {
        return true;
    }

    // 「这两个 md」指代：仅当当前待审提案恰好绑定 2 份 `.md` 文档时才命中。
    let refers_two_md = matches!(
        compact.as_str(),
        "根据这两个md执行任务"
            | "按这两个md执行任务"
            | "根据这两个md执行"
            | "按这两个md执行"
            | "根据这两份md执行任务"
            | "按这两份md执行任务"
            | "根据这两个文档执行任务"
            | "按这两个文档执行任务"
    );
    if refers_two_md {
        return match body {
            crate::chat::work_mode::ReviewBody::Documents { files } => {
                files.len() == 2
                    && files
                        .iter()
                        .all(|f| f.path.to_ascii_lowercase().ends_with(".md"))
            }
            crate::chat::work_mode::ReviewBody::Proposal { .. } => false,
        };
    }

    // 显式成对 `design.md` / `task.md` 指代：核对当前已绑定文档集合确为该两份文件。
    let refers_design_task = matches!(
        compact.as_str(),
        "根据design.md和task.md执行任务"
            | "按design.md和task.md执行任务"
            | "根据design.md和task.md执行"
            | "按design.md和task.md执行"
            | "implementdesign.mdandtask.md"
    );
    if refers_design_task {
        return match body {
            crate::chat::work_mode::ReviewBody::Documents { files } => {
                if files.len() != 2 {
                    return false;
                }
                let mut names: Vec<String> = files
                    .iter()
                    .filter_map(|f| {
                        std::path::Path::new(&f.path)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.to_ascii_lowercase())
                    })
                    .collect();
                names.sort();
                names == vec!["design.md".to_string(), "task.md".to_string()]
            }
            crate::chat::work_mode::ReviewBody::Proposal { .. } => false,
        };
    }
    false
}

fn is_whitelisted_execution_constraint(raw: &str) -> bool {
    let compact = compact_cjk_phrase(raw);
    matches!(
        compact.as_str(),
        "必须使用代码检索mcp(codegraph,codebasememory)"
            | "必须使用代码检索mcp"
            | "使用代码检索mcp(codegraph,codebasememory)"
            | "使用代码检索mcp"
            | "usecodegraphandcodebasememorymcp"
            | "编写代码需要在.worktrees新建git工作区执行,在工作区执行任务,任务执行完成后询问用户是否合并"
            | "使用独立worktree"
            | "在.worktrees新建git工作区执行"
            | "agent完成一个task就提交一次"
            | "按task逐项提交"
            | "agent执行完成后必须编写测试代码进行测试"
            | "补充自动化测试"
            | "完成后编写测试代码并测试"
            | "需要大量搜索时,可以委派explore,最大并行3个,不要委派其他类型的subagent"
            | "仅委派explore子代理"
    )
}

/// 复用正式审批事务路径提交直接执行句（不先发 `RequestChanges`、不提前改 `work_mode`）。
pub(super) fn submit_direct_build_approval(
    state: &mut AppState,
    pane: PaneId,
    req: BuildReviewRequest,
    raw_draft: String,
) -> bool {
    if let Some(target) = state.pane_mut_anywhere(pane) {
        if matches!(target.lx.slash, Some(SlashPanel::BuildReview(_))) {
            target.lx.slash = None;
        }
        if target.lx.input.trim() == raw_draft.trim() {
            target.lx.clear();
        }
    }
    state.effects.push(Effect::ResolveBuildReview {
        pane,
        session_id: req.session_id,
        request_id: req.request_id,
        epoch: req.epoch,
        content_version: req.content_version,
        operation_id: crate::db::new_external_id("build-approve"),
        decision: crate::chat::work_mode::BuildReviewDecision::ApproveAndBuildWithMessage {
            message: raw_draft,
        },
    });
    true
}

//! 最新轮次撤销的事件层入口：同步预检、后台执行与成功后的视图重载。
//!
//! 撤销文件 IO 与最终 DB 事务在 `spawn_blocking` 的独立连接上执行；事件循环不做
//! 文件读写，也不乐观删除消息——只有 `RewindFinished` 回投后才重载视图并回填。

mod recovery;
mod restore;

pub use recovery::recover_startup;
pub(super) use restore::handle_take_back_unanswered_turn;

use crate::app::effects::Effect;
use crate::app::state::{AppState, RewindAction};
use crate::db::chat::FileAvailability;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;

/// 一次撤销的最终结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewindOutcome {
    Succeeded {
        action: RewindAction,
        restored_files: usize,
        already_restored: bool,
        user_text: String,
        deleted: bool,
        /// 删空对话后会话已被整体移除（UI 需解绑并回到空白草稿）。
        session_deleted: bool,
    },
    Failed {
        message: String,
    },
}

/// 供无头 CLI 与事件层共用的同步撤销执行入口（在给定数据库连接上执行预检、文件恢复与事务提交）。
pub fn execute_rewind(
    database: &crate::db::Database,
    workspace: &std::path::Path,
    request: &crate::app::effects::RewindRequest,
) -> RewindOutcome {
    restore::run(database, workspace, request)
}

/// 取走并执行撤销类效应；返回是否发生变化。
pub fn apply_rewind_effects(
    state: &mut AppState,
    sender: &tokio::sync::mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
) -> bool {
    let effects: Vec<Effect> = state
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::PrepareRewind { .. }
                    | Effect::ExecuteRewind(_)
                    | Effect::PrepareDetailRewind { .. }
                    | Effect::ExecuteDetailRewind(_)
                    | Effect::RevertModelSwitch(_)
                    | Effect::DeleteRecap(_)
                    | Effect::DeleteUsageCard(_)
                    | Effect::DeleteUserShell(_)
            )
        })
        .cloned()
        .collect();
    if effects.is_empty() {
        return false;
    }
    state.effects.retain(|effect| {
        !matches!(
            effect,
            Effect::PrepareRewind { .. }
                | Effect::ExecuteRewind(_)
                | Effect::PrepareDetailRewind { .. }
                | Effect::ExecuteDetailRewind(_)
                | Effect::RevertModelSwitch(_)
                | Effect::DeleteRecap(_)
                | Effect::DeleteUsageCard(_)
                | Effect::DeleteUserShell(_)
        )
    });
    for effect in effects {
        match effect {
            Effect::PrepareRewind {
                pane,
                session_id,
                user_message_id,
            } => prepare(state, pane, &session_id, &user_message_id, persistence),
            Effect::ExecuteRewind(request) => execute(sender, persistence, request),
            Effect::PrepareDetailRewind {
                pane,
                target,
                input_at_open,
            } => {
                super::detail_rewind::prepare(state, persistence, pane, target, input_at_open);
            }
            Effect::ExecuteDetailRewind(request) => {
                super::detail_rewind::execute(sender, persistence, request)
            }
            Effect::RevertModelSwitch(request) => revert_model_switch(state, persistence, request),
            Effect::DeleteRecap(request) => delete_recap(state, persistence, request),
            Effect::DeleteUsageCard(request) => delete_usage_card(state, persistence, request),
            Effect::DeleteUserShell(request) => delete_user_shell(state, persistence, request),
            _ => {}
        }
    }
    true
}

/// 模型切换撤销：同步 DB 事务后重载切换列表并把会话选择回滚到切换前。
fn revert_model_switch(
    state: &mut AppState,
    persistence: &Persistence,
    request: crate::app::effects::ModelSwitchRevertRequest,
) {
    let expected_revision = i64::try_from(request.expected_revision).unwrap_or(-1);
    let result = persistence.revert_model_switch(
        &request.workspace,
        &request.session_id,
        &request.switch_id,
        expected_revision,
        &request.operation_id,
    );
    match result {
        Ok(previous) => {
            let models = state.models.clone();
            let loaded = persistence.load_rewind_view(&request.workspace, &request.session_id);
            let selection = previous.map(|snapshot| {
                models.normalize_selection(crate::config::ai::ModelSelection {
                    provider: snapshot.provider,
                    model: snapshot.model,
                    variant: snapshot.variant,
                })
            });
            // 同一会话可能被多个 pane 绑定：模型与切换列表必须一起回滚。
            for pane in state.all_pane_ids() {
                if !state.pane_anywhere(pane).is_some_and(|target| {
                    target.lx.chat.session_id.as_deref() == Some(request.session_id.as_str())
                }) {
                    continue;
                }
                match &loaded {
                    Ok(view) => {
                        crate::app::update::set_model_switches(state, pane, &view.switches);
                        crate::app::update::set_permission_switches(
                            state,
                            pane,
                            &view.permission_switches,
                        );
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target.lx.chat.revision = u64::try_from(view.revision).unwrap_or(0);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "model switch reverted but reload failed");
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target
                                .lx
                                .model_switch
                                .switches
                                .retain(|switch| switch.id != request.switch_id);
                        }
                    }
                }
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.selection = selection.clone();
                    target.lx.clear_rewind();
                    if matches!(
                        target.lx.slash,
                        Some(crate::app::state::SlashPanel::Rewind(_))
                    ) {
                        target.lx.slash = None;
                    }
                }
                crate::app::update::refresh_lx_status(state, pane);
            }
            crate::app::update::show_lx_hint(
                state,
                request.pane,
                crate::app::state::InputHintLevel::Warning,
                crate::ui::text::LX_MODEL_SWITCH_REWOUND,
            );
        }
        Err(error) => {
            crate::app::update::on_rewind_failed(state, request.pane, error.code());
        }
    }
}

/// recap 删除：同步 DB 事务后重载回顾列表。
fn delete_recap(
    state: &mut AppState,
    persistence: &Persistence,
    request: crate::app::effects::RecapDeleteRequest,
) {
    let expected_revision = i64::try_from(request.expected_revision).unwrap_or(-1);
    let result = persistence.delete_recap(
        &request.workspace,
        &request.session_id,
        &request.message_id,
        expected_revision,
        &request.operation_id,
    );
    match result {
        Ok(()) => {
            let loaded = persistence.load_rewind_view(&request.workspace, &request.session_id);
            // 同一会话可能被多个 pane 绑定：recap 列表必须一起刷新。
            for pane in state.all_pane_ids() {
                if !state.pane_anywhere(pane).is_some_and(|target| {
                    target.lx.chat.session_id.as_deref() == Some(request.session_id.as_str())
                }) {
                    continue;
                }
                match &loaded {
                    Ok(view) => {
                        crate::app::update::set_message_recaps(state, pane, &view.recaps);
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target.lx.chat.revision = u64::try_from(view.revision).unwrap_or(0);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "recap deleted but reload failed");
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target.lx.recap.entries.remove(&request.message_id);
                        }
                    }
                }
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.clear_rewind();
                    if matches!(
                        target.lx.slash,
                        Some(crate::app::state::SlashPanel::Rewind(_))
                    ) {
                        target.lx.slash = None;
                    }
                }
                crate::app::update::refresh_lx_status(state, pane);
            }
            crate::app::update::show_lx_hint(
                state,
                request.pane,
                crate::app::state::InputHintLevel::Warning,
                crate::ui::text::LX_RECAP_REWOUND,
            );
        }
        Err(error) => {
            crate::app::update::on_rewind_failed(state, request.pane, error.code());
        }
    }
}

/// `/usage` 卡片删除：同步 DB 事务后重载卡片列表并同步同会话窗格。
fn delete_usage_card(
    state: &mut AppState,
    persistence: &Persistence,
    request: crate::app::effects::UsageDeleteRequest,
) {
    let expected_revision = i64::try_from(request.expected_revision).unwrap_or(-1);
    let result = persistence.delete_usage_card(
        &request.workspace,
        &request.session_id,
        &request.message_id,
        expected_revision,
        &request.operation_id,
    );
    match result {
        Ok(()) => {
            let loaded = persistence.load_rewind_view(&request.workspace, &request.session_id);
            for pane in state.all_pane_ids() {
                if !state.pane_anywhere(pane).is_some_and(|target| {
                    target.lx.chat.session_id.as_deref() == Some(request.session_id.as_str())
                }) {
                    continue;
                }
                match &loaded {
                    Ok(view) => {
                        crate::app::update::set_message_usage_cards(state, pane, &view.usage_cards);
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target.lx.chat.revision = u64::try_from(view.revision).unwrap_or(0);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "usage card deleted but reload failed");
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target.lx.usage_cards.entries.remove(&request.message_id);
                        }
                    }
                }
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.clear_rewind();
                    if matches!(
                        target.lx.slash,
                        Some(crate::app::state::SlashPanel::Rewind(_))
                    ) {
                        target.lx.slash = None;
                    }
                }
                crate::app::update::refresh_lx_status(state, pane);
            }
            crate::app::update::show_lx_toast(
                state,
                request.pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Default,
                    crate::ui::text::LX_USAGE_REWOUND,
                    Some(request.pane),
                    std::time::Instant::now(),
                ),
            );
        }
        Err(error) => {
            crate::app::update::on_rewind_failed(state, request.pane, error.code());
        }
    }
}

/// `You run command` 撤销：同步 DB 删除该条 `user_shell` 记录后移除内存消息并推进 revision。
fn delete_user_shell(
    state: &mut AppState,
    persistence: &Persistence,
    request: crate::app::effects::UserShellDeleteRequest,
) {
    let expected_revision = i64::try_from(request.expected_revision).unwrap_or(-1);
    let result = persistence.delete_user_shell_message(
        &request.workspace,
        &request.session_id,
        &request.message_id,
        expected_revision,
        &request.operation_id,
    );
    match result {
        Ok(()) => {
            let loaded = persistence.load_rewind_view(&request.workspace, &request.session_id);
            for pane in state.all_pane_ids() {
                if !state.pane_anywhere(pane).is_some_and(|target| {
                    target.lx.chat.session_id.as_deref() == Some(request.session_id.as_str())
                }) {
                    continue;
                }
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target
                        .lx
                        .chat
                        .messages
                        .retain(|message| message.id != request.message_id);
                    if let Ok(view) = &loaded {
                        target.lx.chat.revision = u64::try_from(view.revision).unwrap_or(0);
                    } else {
                        target.lx.chat.revision = target.lx.chat.revision.saturating_add(1);
                    }
                    target.lx.clear_rewind();
                    if matches!(
                        target.lx.slash,
                        Some(crate::app::state::SlashPanel::Rewind(_))
                    ) {
                        target.lx.slash = None;
                    }
                }
                crate::app::update::refresh_lx_status(state, pane);
            }
            crate::app::update::show_lx_toast(
                state,
                request.pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Default,
                    crate::ui::text::LX_USER_SHELL_REWOUND,
                    Some(request.pane),
                    std::time::Instant::now(),
                ),
            );
        }
        Err(error) => {
            crate::app::update::on_rewind_failed(state, request.pane, error.code());
        }
    }
}

/// 同步预检：只读 DB，更新面板可用性；失败按 unavailable 处理。
fn prepare(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    user_message_id: &str,
    persistence: &Persistence,
) {
    let Some(workspace) = state
        .chat_session_key_for_pane(pane)
        .or_else(|| state.pane_anywhere(pane).and_then(|pane| pane.cwd.clone()))
    else {
        return;
    };
    // 只做元数据预检：这条路径在事件主循环里同步执行，不能把快照 BLOB 读进内存。
    let result = persistence.rewind_availability(&workspace, session_id, user_message_id);
    let (availability, revision, user_text) = match result {
        Ok(value) => value,
        Err(_) => {
            // 目标过期或库不可用：面板保留但禁用文件动作。
            // 预检失败时不要用 0 覆盖冻结 revision：一次瞬时读失败会让 delete_only
            // 在最终提交时恒报“最新轮次已变化”。
            let selected = state
                .pane_anywhere(pane)
                .and_then(|pane| pane.lx.rewind.selected.as_ref())
                .cloned();
            let revision = persistence
                .latest_user_turn(&workspace, session_id)
                .ok()
                .flatten()
                .map(|turn| turn.revision)
                .or_else(|| {
                    selected
                        .as_ref()
                        .map(|target| i64::try_from(target.expected_revision).unwrap_or(0))
                })
                .unwrap_or(0);
            let user_text = selected.map(|target| target.user_text).unwrap_or_default();
            (FileAvailability::Unavailable, revision, user_text)
        }
    };
    crate::app::update::on_rewind_prepared(
        state,
        pane,
        session_id,
        user_message_id,
        &availability,
        revision,
        &user_text,
    );
}

/// 后台执行：独立 SQLite 连接 + 文件 IO，结果回投事件循环。
fn execute(
    sender: &tokio::sync::mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
    request: crate::app::effects::RewindRequest,
) {
    let workspace = request.workspace.clone();
    let operation_id = request.operation_id.clone();
    let Some(path) = persistence.database_path() else {
        let _ = sender.send(AppEvent::RewindFinished {
            pane: request.pane,
            session_id: request.session_id.clone(),
            workspace,
            operation_id,
            outcome: RewindOutcome::Failed {
                message: "rewind requires persistent storage".to_string(),
            },
        });
        return;
    };
    let sender = sender.clone();
    let pane = request.pane;
    let session_id = request.session_id.clone();
    tokio::task::spawn_blocking(move || {
        let outcome = restore::execute(&path, &workspace, &request);
        let _ = sender.send(AppEvent::RewindFinished {
            pane,
            session_id,
            workspace,
            operation_id,
            outcome,
        });
    });
}

/// 执行回执：成功时重载全部绑定该会话的窗格，只有发起 pane 回填原文。
pub fn handle_rewind_finished(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    workspace: &std::path::Path,
    operation_id: &str,
    outcome: RewindOutcome,
) -> bool {
    // 详情 composer 的撤销：按 pending operation id 分流，不触碰主聊天。
    if state.pane_anywhere(pane).is_some_and(|target| {
        target
            .lx
            .detail_rewind
            .executing
            .as_ref()
            .is_some_and(|exec| exec.operation_id == operation_id)
    }) {
        return super::detail_rewind::handle_finished(
            state,
            persistence,
            pane,
            workspace,
            operation_id,
            outcome,
        );
    }
    // 详情撤销的 operation id 命名空间固定；执行态可能已随会话切换清掉，
    // 这时也只能忽略，绝不能落进主聊天处理器。
    if operation_id.starts_with("detail-rewind-") {
        return false;
    }
    // 迟到回执：当前正在执行的是更晚的一次撤销，旧结果不得清掉它的 executing。
    if let Some(executing) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.rewind.executing.as_ref())
        && executing.operation_id != operation_id
    {
        return false;
    }
    match outcome {
        RewindOutcome::Failed { message } => {
            crate::app::update::on_rewind_failed(state, pane, &message);
            true
        }
        RewindOutcome::Succeeded {
            action,
            restored_files: _,
            already_restored: _,
            user_text,
            deleted,
            session_deleted,
        } => {
            // 删空会话：先回填发起 pane，再解绑所有绑定该会话的 pane（保留草稿）。
            if session_deleted {
                crate::app::update::on_rewind_succeeded(state, pane, action, &user_text);
                let panes = state.all_pane_ids();
                for target_pane in panes {
                    if state.pane_anywhere(target_pane).is_some_and(|target| {
                        target.lx.chat.session_id.as_deref() == Some(session_id)
                    }) && let Some(target) = state.pane_mut_anywhere(target_pane)
                    {
                        target.lx.chat.reset_session_view();
                        target.lx.pending_actions.clear();
                        target.lx.clear_agents();
                        target.lx.compact.reset();
                        target.lx.work_mode = crate::chat::work_mode::WorkMode::Build;
                        target.lx.work_mode_epoch = 0;
                        target.lx.plan_bound_docs.clear();
                        target.lx.pending_build_review = None;
                        target.lx.plan_doc_review_started = false;
                        target.lx.pending_build_panel_open_id = None;
                        target.lx.dismissed_build_review_id = None;
                        target.lx.pending_build_after_compact = None;
                        target.lx.superseded_build_review_title = None;
                        target.lx.model_switch.reset();
                        target.lx.permission_switch.reset();
                        target.lx.cwd_switch.reset();
                        target.lx.recap.reset();
                        target.lx.usage_cards.reset();
                        let cleared_asks = target.lx.clear_async_asks();
                        target.lx.compact_pending_cleared_asks.clear();
                        target.lx.compact_cleared_asks_by_checkpoint.clear();
                        target.lx.clear_rewind();
                        target.lx.reset_session_sandbox_state();
                        crate::app::update::sync_lx_mention_root(state, target_pane);
                        crate::app::update::refresh_lx_status(state, target_pane);
                        for call_id in cleared_asks {
                            state.effects.push(Effect::DismissAsyncAsk {
                                pane: target_pane,
                                session_id: Some(session_id.to_string()),
                                call_id,
                            });
                        }
                    }
                }
                return true;
            }
            // 先重载数据库真相，再回填；其他绑定 pane 保留各自草稿。
            // workspace 必须用请求里的冻结值：执行期间切换工作区不能让已成功的撤销误报失败。
            let loaded = persistence.load_rewind_view(workspace, session_id);
            // 删除对话后 `agent_session` 的模型列与沙箱状态已回滚到剩余历史：把窗格选择同步回来，
            // 否则状态行仍显示被删轮次的模型与权限。
            let restored_selection = if deleted {
                persistence
                    .with_db(|db| db.chat_session_model(workspace, session_id))
                    .flatten()
                    .map(|snapshot| crate::config::ai::ModelSelection {
                        provider: snapshot.provider,
                        model: snapshot.model,
                        variant: snapshot.variant,
                    })
                    .map(|selection| state.models.normalize_selection(selection))
            } else {
                None
            };
            let restored_sandbox = if deleted {
                persistence.with_db(|db| {
                    let mode = db
                        .session_sandbox_mode(workspace, session_id)?
                        .and_then(|text| crate::config::sandbox::SandboxMode::parse(&text));
                    let rules = db.sandbox_rules(workspace, session_id)?;
                    Ok((mode, rules))
                })
            } else {
                None
            };
            match loaded {
                Ok(view) => {
                    if let Some((mode, _)) = &restored_sandbox {
                        crate::app::update::sync_session_sandbox_mode(
                            state, session_id, *mode, true,
                        );
                    }
                    let panes = state.all_pane_ids();
                    for other in panes {
                        if state.pane_anywhere(other).is_some_and(|target| {
                            target.lx.chat.session_id.as_deref() == Some(session_id)
                        }) {
                            crate::app::update::on_rewind_session_reloaded(
                                state,
                                other,
                                session_id,
                                &view.messages,
                                &view.notices,
                                view.revision,
                            );
                            // 撤销轮次后按剩余消息重算轻量清理卡并同步检查点，避免孤儿卡片残留。
                            let trimmed =
                                crate::app::state::derive_context_trimmed_views(&view.messages);
                            crate::app::update::set_compact_checkpoints_with_trims(
                                state,
                                other,
                                &view.checkpoints,
                                trimmed,
                            );
                            crate::app::update::set_model_switches(state, other, &view.switches);
                            crate::app::update::set_permission_switches(
                                state,
                                other,
                                &view.permission_switches,
                            );
                            crate::app::update::set_hook_events(state, other, &view.hook_events);
                            if let Some(target) = state.pane_mut_anywhere(other) {
                                target.lx.chat.standalone_context_injections = view
                                    .standalone_context_injections
                                    .iter()
                                    .map(crate::app::state::lx::chat::StandaloneContextInjectionView::from)
                                    .collect();
                            }
                            if let Some((_, rules)) = &restored_sandbox {
                                crate::app::update::set_sandbox_rules(state, other, rules);
                            }
                            crate::app::update::set_message_recaps(state, other, &view.recaps);
                            crate::app::update::set_message_usage_cards(
                                state,
                                other,
                                &view.usage_cards,
                            );
                            if let Some(selection) = &restored_selection
                                && let Some(target) = state.pane_mut_anywhere(other)
                            {
                                target.lx.chat.selection = Some(selection.clone());
                            }
                        }
                    }
                    if let Some(breakdown) = persistence
                        .database()
                        .and_then(|db| db.session_family_cost_breakdown(session_id).ok())
                    {
                        crate::app::update::set_session_cost_breakdown_for_session(
                            state, session_id, breakdown,
                        );
                    }
                    crate::chat::cache_diag::record_expected_rebuild(
                        session_id,
                        crate::chat::cache_diag::ExpectedRebuildReason::Rewind,
                    );
                    if deleted {
                        reconcile_async_asks_after_rewind(
                            state, pane, session_id, &user_text, &view,
                        );
                        let persisted_mention_cwd =
                            crate::app::state::LxCwdSwitch::persisted_mention_cwd(
                                &view.cwd_switches,
                                view.cwd.as_deref(),
                            )
                            .filter(|dir| dir.is_dir());
                        crate::app::update::sync_session_cwd_after_rewind(
                            state,
                            session_id,
                            view.cwd.as_deref(),
                            persisted_mention_cwd.as_deref(),
                            &view.cwd_switches,
                        );
                        // 截断对话后从 DB 重读权威工作模式/epoch/绑定/pending 与 `plan_doc_review_started`，
                        // 同步所有同会话窗格、关闭过期审批面板、清理挂起压缩回调并通知 Daemon（design §4.6 / S7）。
                        if let Some(wm) = persistence.with_db(|db| db.session_work_mode(session_id))
                        {
                            crate::app::update::work_mode::sync_work_mode_across_panes(
                                state,
                                session_id,
                                crate::chat::work_mode::ModeSnapshot {
                                    mode: wm.mode,
                                    epoch: wm.epoch,
                                },
                                Some(wm.bound_docs),
                                wm.pending_review,
                            );
                            crate::app::update::work_mode::sync_plan_doc_review_started_across_panes(
                                state,
                                session_id,
                                wm.plan_doc_review_started,
                            );
                            for other in state.all_pane_ids() {
                                if let Some(target) = state.pane_mut_anywhere(other)
                                    && target.lx.chat.session_id.as_deref() == Some(session_id)
                                {
                                    target.lx.pending_build_after_compact = None;
                                    target.lx.pending_build_panel_open_id = None;
                                    if matches!(
                                        target.lx.slash,
                                        Some(crate::app::state::SlashPanel::BuildReview(_))
                                    ) {
                                        target.lx.slash = None;
                                    }
                                }
                            }
                            state.effects.push(
                                crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                                    session_id: session_id.to_string(),
                                },
                            );
                        }
                    }
                    crate::app::update::on_rewind_succeeded(state, pane, action, &user_text);
                }
                Err(error) => {
                    crate::app::update::on_rewind_failed(
                        state,
                        pane,
                        &format!("rewind committed but reload failed: {}", error.code()),
                    );
                }
            }
            true
        }
    }
}

/// 撤销删对话后对账异步提问队列：
/// 1. 撤销异步等待：被删轮次里尚未作答的 `ask_async` 从本地队列/展开面板与 Daemon 同步移除；
/// 2. 撤销回答注入：若被删的是 `◆ Async answer`（`<user_answer ...>`），且原 `ask_async` 仍在
///    当前生效上下文（未被更晚的生效 `/compact` 覆盖），从 `arguments_json` 重建原题放回待答队列并通知 Daemon。
fn reconcile_async_asks_after_rewind(
    state: &mut AppState,
    origin_pane: PaneId,
    session_id: &str,
    rewound_user_text: &str,
    view: &crate::db::service::RewindView,
) {
    let active_compact_end_seq = view
        .checkpoints
        .iter()
        .filter(|cp| {
            cp.state == crate::db::chat::COMPACT_ACTIVE
                && cp.kind == crate::db::chat::CompactKind::Compact
        })
        .map(|cp| cp.end_sequence)
        .max();

    let mut surviving_calls: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for msg in &view.messages {
        if active_compact_end_seq.is_some_and(|end| msg.sequence <= end) {
            continue;
        }
        for call in &msg.tools {
            if call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL && call.status == "completed" {
                surviving_calls.insert(call.call_id.clone(), call.arguments_json.clone());
            }
        }
    }

    // 1. 移除已不在剩余有效上下文中的待答异步提问（撤销异步等待）。
    let mut dismissed_ids: Vec<String> = Vec::new();
    for target_pane in state.all_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(target_pane) else {
            continue;
        };
        if target.lx.chat.session_id.as_deref() != Some(session_id) {
            continue;
        }
        let mut stale_ids = Vec::new();
        if let Some(active) = target.lx.ask.as_ref()
            && active.async_mode
            && !surviving_calls.contains_key(&active.call_id)
        {
            stale_ids.push(active.call_id.clone());
        }
        for queued in &target.lx.async_asks {
            if !surviving_calls.contains_key(&queued.call_id)
                && !stale_ids.iter().any(|id| id == &queued.call_id)
            {
                stale_ids.push(queued.call_id.clone());
            }
        }
        for cid in stale_ids {
            let _ = target.lx.remove_async_ask(&cid);
            if !dismissed_ids.iter().any(|id| id == &cid) {
                dismissed_ids.push(cid);
            }
        }
        crate::app::update::mark_pane_layout_dirty(state, target_pane);
    }
    for call_id in dismissed_ids {
        state.effects.push(Effect::DismissAsyncAsk {
            pane: origin_pane,
            session_id: Some(session_id.to_string()),
            call_id,
        });
    }

    // 2. 若撤销的是 `◆ Async answer`，将仍在有效上下文中的原 `ask_async` 重建并放回待答队列。
    if crate::ui::main_content::lx::history::async_answer::is_async_answer_envelope(
        rewound_user_text,
    ) {
        let call_ids =
            crate::ui::main_content::lx::history::async_answer::extract_call_ids(rewound_user_text);
        for call_id in call_ids {
            let Some(args_json) = surviving_calls.get(&call_id) else {
                continue;
            };
            let Ok(questions) = crate::chat::tools::ask::parse_async_arguments(args_json) else {
                continue;
            };
            let mut requeued_any = false;
            for target_pane in state.all_pane_ids() {
                let Some(target) = state.pane_mut_anywhere(target_pane) else {
                    continue;
                };
                if target.lx.chat.session_id.as_deref() != Some(session_id) {
                    continue;
                }
                let already_present = target
                    .lx
                    .ask
                    .as_ref()
                    .is_some_and(|a| a.async_mode && a.call_id == call_id)
                    || target.lx.async_asks.iter().any(|a| a.call_id == call_id);
                let mut should_mark_pending = already_present;
                if !already_present {
                    let mut ask = crate::app::state::AskState::new_async(
                        crate::app::state::RequestKey {
                            pane: target_pane,
                            session: session_id.to_string(),
                            generation: 0,
                        },
                        call_id.clone(),
                        questions.clone(),
                    );
                    let width = target
                        .lx
                        .input_width()
                        .saturating_add(crate::tiling::LX_INPUT_PREFIX)
                        .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
                        .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
                        .max(1);
                    ask.resize_editor(width, crate::tiling::LX_ASK_EDITOR_ROWS);
                    if target.lx.push_async_ask(ask).is_ok() {
                        requeued_any = true;
                        should_mark_pending = true;
                    }
                }
                // 仅在确实入队或已在队列时，才将对应历史 `■ Ask` 卡片置为 `async` 待答态。
                if should_mark_pending {
                    for message in &mut target.lx.chat.messages {
                        for step in &mut message.steps {
                            if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                                && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                                && call.call_id == call_id
                                && let Some(detail) = call.detail.as_deref_mut()
                                && let crate::app::state::ToolDetailView::Ask(view) = detail
                            {
                                view.pending = true;
                            }
                        }
                    }
                }
                crate::app::update::mark_pane_layout_dirty(state, target_pane);
                crate::app::update::refresh_lx_status(state, target_pane);
            }
            if requeued_any {
                state.effects.push(Effect::RequeueAsyncAsk {
                    pane: origin_pane,
                    session_id: session_id.to_string(),
                    call_id,
                    questions,
                });
            }
        }
    }

    // 3. 对账历史 `ask_async` 卡片：重载 DB 后 `from_value` 默认把 `ask_async` 置为 `pending = true`，
    //    把不在当前待答队列中的历史卡片（已答、已取消或被生效压缩覆盖）统一置回 `pending = false`。
    for target_pane in state.all_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(target_pane) else {
            continue;
        };
        if target.lx.chat.session_id.as_deref() != Some(session_id) {
            continue;
        }
        let mut active_ids: std::collections::HashSet<String> = target
            .lx
            .async_asks
            .iter()
            .map(|a| a.call_id.clone())
            .collect();
        if let Some(active) = target.lx.ask.as_ref()
            && active.async_mode
        {
            active_ids.insert(active.call_id.clone());
        }
        for message in &mut target.lx.chat.messages {
            for step in &mut message.steps {
                if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                    && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                    && !active_ids.contains(&call.call_id)
                    && let Some(detail) = call.detail.as_deref_mut()
                    && let crate::app::state::ToolDetailView::Ask(view) = detail
                    && view.pending
                {
                    view.pending = false;
                }
            }
        }
    }
}

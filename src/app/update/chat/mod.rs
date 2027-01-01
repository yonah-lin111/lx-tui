//! lx 聊天状态机更新：发送、流事件收敛、终态与 `/` 命令。
//!
//! 只产生效应/更新纯状态；IO（DB/HTTP）由事件层执行，结果经 `AppEvent` 回投。
//! 按 `(pane, session, generation)` 过滤过期结果；`Finishing` 期间不允许新一轮。

use std::path::Path;
use std::time::Instant;

use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, FrozenModel, InputHintLevel,
    RequestKey, RequestState,
};
use crate::chat::events::{ChatDelta, PartKind, StopReason};
use crate::db::chat::{ModelSnapshot, TurnOutcome, Usage};
use crate::tiling::PaneId;
use crate::ui::text;

pub mod approval;
pub mod ask;
pub mod background;
pub mod btw;
pub mod compact;
pub(crate) mod composer;
mod connect;
pub mod cwd_switch;
pub mod daemon;
mod detail_compact;
mod detail_report;
mod detail_rewind;
mod fork;
pub mod hooks;
pub mod hybrid;
mod hybrid_page;
mod loading;
pub mod mcp;
pub mod model_switch;
pub mod openclaw;
pub mod openclaw_notice;
pub mod openclaw_tasks;
pub(crate) mod pending_actions;
pub mod permission_switch;
mod process;
pub mod recap;
pub mod report_fill;
pub mod review;
pub mod rewind;
mod rewind_system;
mod session;
mod slash;
mod slash_cd;
mod slash_model;
pub(crate) mod slash_move;
mod steer;
mod sticky;
mod stop;
pub(crate) mod subagent;
mod subagent_cards;
mod subagent_page;
mod task_page;
mod thinking;
pub mod title;
pub mod usage;
pub mod user_actions;
pub mod user_shell;
mod view;
mod viewport;
mod viewport_task;
pub mod web;
pub mod web_report;
pub mod work_mode;

pub use approval::{
    apply_input as apply_approval_input, hover_approval as hover_lx_approval,
    select_approval as select_lx_approval,
};
pub use ask::{
    apply_ask_click, apply_ask_paste, apply_ask_wheel, apply_input as apply_ask_input,
    collapse_async_ask, expand_async_ask, submit_all,
};
pub use btw::{
    AcceptedBtw, BtwToolSettlement, BtwToolUpdate, apply_btw_buffer_deltas,
    apply_input as apply_btw_input, btw_message_parts as btw_parts, enter_btw_edit, leave_btw_edit,
    new_assistant_message as new_btw_assistant_message, on_accepted as on_btw_accepted,
    on_delta as on_btw_delta, on_failed as on_btw_failed, on_finished as on_btw_finished,
    on_qa_list_loaded, on_recipient_failed as on_btw_recipient_failed,
    on_recipient_started as on_btw_recipient_started, on_thread_deleted as on_btw_thread_deleted,
    on_thread_loaded as on_btw_thread_loaded, on_tool_state as on_btw_tool_state, open_btw_tab,
    scroll_btw_detail, select_btw_qa, set_task_btw_scroll, submit_current as submit_btw,
    sync_search_selection as sync_btw_search_selection, toggle_btw_card, try_submit_btw_command,
};
pub use compact::{
    compact_command, on_compact_empty, on_compact_failed, on_compact_finished,
    on_compact_revert_failed, on_compact_reverted, set_checkpoints as set_compact_checkpoints,
    set_checkpoints_with_trims as set_compact_checkpoints_with_trims, toggle_checkpoint,
};
pub use connect::{
    apply_connect_overlay_key, hover_connect, on_connect_failed, on_models_refresh_failed,
    on_models_refreshed, on_preset_connected, on_preset_disconnected, on_preset_oauth_failed,
    on_preset_oauth_prompt, open_connect_panel, scroll_connect, set_connect_selection,
    set_connect_viewport,
};
pub use cwd_switch::{
    apply_session_cwd_switched, set_cwd_switches, sync_session_cwd_after_rewind, toggle_cwd_switch,
};
pub use daemon::{attach_live_turn_snapshot, on_daemon_client_event};
pub use detail_compact::{
    DetailCompactResult, handle_finished as on_detail_compact_finished,
    on_report_started as on_detail_report_started, on_started as on_detail_compact_started,
};
pub use detail_report::finish_generated;
pub use detail_rewind::{
    on_failed as on_detail_rewind_failed, on_prepared as on_detail_rewind_prepared,
    on_reload_failed as on_detail_rewind_reload_failed, on_succeeded as on_detail_rewind_succeeded,
};
pub use fork::{
    can_fork_message, fork_from_message, on_fork_completed, on_fork_failed, open_fork_panel,
};
pub use hooks::{
    apply_hook_review_button, apply_hook_review_key, apply_hooks_panel_enter, back_hooks_panel,
    hooks_root_for_pane, hover_hook_review, maybe_open_hook_review_for_focused_pane,
    next_hooks_deadline, on_hook_completed, on_hook_completed_at, on_hook_persisted,
    on_hook_started, on_hook_started_at, open_hooks_panel, refresh_pane_hooks_panel,
    reload_hooks_panel, scroll_hook_review, set_hook_events, sync_hooks_catalog_for_root,
    sync_hooks_review_count, tick_hooks, toggle_hook_event, toggle_hooks_panel_enabled,
    toggle_hooks_panel_trust, toggle_tool_hooks,
};
pub use hybrid::*;
pub use mcp::{
    build_panel_entries as build_mcp_panel_entries, mcp_root_for_pane, open_mcp_panel,
    refresh_all_open_mcp_panels, refresh_pane_mcp_panel, toggle_mcp_entry,
};
pub use model_switch::{set_switches as set_model_switches, toggle_model_switch};
pub use openclaw::{
    auto_detect_openclaw, extract_openclaw_attachment_paths, handle_openclaw_event,
    on_openclaw_remote_attachment_note, on_openclaw_remote_attachment_rejected, open_agent_picker,
    open_queue_panel, recall_last_queued_message, reconcile_removed_openclaw_gateways,
    try_send_openclaw,
};
pub use openclaw_notice::{
    apply_openclaw_notice_hit, apply_openclaw_notice_key, clear_all_notices, dismiss_notice_by_id,
    hover_openclaw_notice, open_notice_by_id, open_openclaw_notice_modal, scroll_openclaw_notice,
    select_openclaw_notice_row, set_openclaw_notice_scroll,
};
pub use openclaw_tasks::{
    apply_openclaw_tasks_hit, apply_openclaw_tasks_key, hover_openclaw_tasks,
    on_openclaw_cron_event, on_openclaw_session_message, on_openclaw_task_event, open_tasks_panel,
    scroll_openclaw_tasks, set_openclaw_tasks_scroll,
};
pub use permission_switch::{
    apply_sandbox_changed, set_sandbox_rules, set_switches as set_permission_switches,
    sync_session_sandbox_mode, toggle_permission_switch,
};
pub use process::{
    activate_tool_card, apply_interaction_exit, apply_process_exit, apply_process_output,
    apply_process_snapshot, commit_plan, reconcile_process_records, restore_plan,
    settle_tool_detail, toggle_tool_detail,
};
pub use recap::{
    apply_recap, cancel_pending_recap, on_terminal_focus_gained, on_terminal_focus_lost,
    recap_command, recap_failed, set_message_recaps, take_pending_recap, tick_recap,
};
pub use report_fill::{
    GeneratedReportReady, fill_main_input, format_report_body, on_generated_report_ready,
};
pub use review::{apply_review_panel_enter, open_review_panel, try_submit_review_command};
pub use rewind::{
    apply_enter as apply_rewind_enter, apply_input as apply_rewind_input,
    cancel_on_scroll as cancel_rewind_on_scroll, clear_expired_arms,
    close_panel as close_rewind_panel, move_active as move_rewind_active,
    on_failed as on_rewind_failed, on_prepared as on_rewind_prepared,
    on_session_reloaded as on_rewind_session_reloaded, on_succeeded as on_rewind_succeeded,
    open_from_command as open_rewind_from_command, set_active as set_rewind_active,
};
pub(crate) use session::show_lx_hint;
pub use session::{
    delete_session, new_session, on_history_listed, on_session_deleted, on_session_loaded,
    on_session_loaded_full, on_session_loaded_with_intent, rename_session, resume_session,
};
#[cfg(test)]
pub(crate) use slash::finish_model_selection;
use slash::unknown_slash_command;
pub use slash::{
    accept_slash_command, apply_models_changed, apply_slash_command, apply_slash_enter,
    open_history, open_model_picker, persist_default_model, remember_model_used,
    toggle_model_picker_favorite, toggle_model_picker_favorite_at,
};
pub(crate) use slash::{apply_slash_tab, refresh_slash_panel};
pub use slash_cd::apply_cd_discovery_result;
pub use slash_move::{
    apply_move_candidates, apply_session_moved, begin_move_session_trust_prompt, open_move_panel,
    open_workspace_in_background, select_move_tab, switch_move_tab,
};
pub use steer::on_finish_ack;
pub use sticky::{collapse_sticky_summary, jump_sticky_prompt};
pub use stop::{STOP_ARM_WINDOW, escape_stop, stop_stream};
pub use subagent::{
    apply_deltas as apply_subagent_deltas, flush_subagent_cards, on_async_answer_committed,
    on_report_batch_committed, on_subagent_auto_compact, on_subagent_delta, on_subagent_finished,
    on_subagent_loaded, on_subagent_started, on_subagent_tool_pending, on_subagent_tool_running,
    on_subagent_tool_settled, open_agent_page, refresh_subagent_cards,
    request_subagent_cards_refresh, restore_selected_task_agent, scroll_agents_detail,
    select_task_agent, set_subagent_list, set_task_agents_scroll, stop_selected_subagent,
    toggle_agent_card,
};
pub use task_page::{
    close_task_page, on_process_listed, on_process_listed_for, on_task_output, on_task_output_for,
    open_task_page, open_task_page_at, open_task_page_on_tab, scroll_task_list, scroll_task_output,
    select_task_tab, set_task_list_scroll, set_task_output_scroll, stop_selected_process,
};
pub use thinking::cycle_thinking_variant;
pub use title::{
    apply_generated_session_title, cancel_session_title, flush_prompt_title_action,
    has_pending_prompt_title_on_displayed_page, maybe_schedule_session_title,
    on_prompt_block_title_generated, take_pending_session_title,
};
pub use usage::{apply_usage_card, set_message_usage_cards, usage_command};
pub use user_actions::{
    copy_user_message, edit_user_message_in_input, open_user_message_menu,
    user_message_menu_commands, user_message_raw_text,
};
pub use user_shell::{
    apply_user_shell_snapshot, cancel_user_shells, on_user_shell_begun, on_user_shell_cancelled,
    on_user_shell_rejected, on_user_shell_spawn_failed, on_user_shell_spawned,
    on_user_shell_terminal, queue_chat_while_shell_runs, queue_shell, try_submit_user_shell,
};
pub(crate) use view::view_message_of;
pub use viewport::{
    hover_lx_chat, hover_lx_jump_bottom, jump_lx_history_bottom, jump_lx_history_to_prompt,
    scroll_lx_history, set_lx_history_scroll, toggle_lx_card, toggle_thinking_at,
};
pub(crate) use viewport::{resolve_lx_history, resolve_lx_rewind_center};
pub(crate) use viewport_task::{
    invalidate_task_agent_rows, resolve_task_agents_visible, resolve_task_btw_visible,
    resolve_task_external_visible,
};
pub use viewport_task::{resolve_ask_list_window, resolve_task_output_visible};
pub use web::{
    AI_WEB_DEEPSEEK_SESSION_PREFIX, AI_WEB_GEMINI_SESSION_PREFIX, AI_WEB_GROK_SESSION_PREFIX,
    ai_web_remote_session, ai_web_remote_session_id, is_ai_web_session, on_ai_web_image_generated,
    on_ai_web_original_image_download_failed, on_ai_web_original_image_downloaded,
    on_ai_web_session_bound, on_ai_web_session_loaded, rewind_ai_web,
    toggle_ai_web_prompt_injection, trigger_ai_web_original_image_download, try_send_ai_web,
};
pub use web_report::on_web_report_finished;

/// 聊天提交来源：用于区分真实主输入框直接发送与内部/队列/合成触发（供 T4 未答撤回与 T6 直接授权）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendOrigin {
    DirectComposer,
    PlanCommand,
    Queued,
    DaemonPrebuilt,
    Synthetic,
}

impl SendOrigin {
    /// 是否属于真实独立用户提示词提交（design §5.2）。
    const fn is_user_prompt(self) -> bool {
        matches!(
            self,
            Self::DirectComposer | Self::PlanCommand | Self::Queued | Self::DaemonPrebuilt
        )
    }
}

/// 尝试发送：校验 Native 入口、非空草稿、请求空闲与有效模型后冻结快照并入队效应。
///
/// 返回是否产生状态变化。DB ack 成功后才清草稿；失败保留草稿可重试。
pub fn try_send(state: &mut AppState, pane: PaneId) -> bool {
    try_send_internal(state, pane, None, true, true, SendOrigin::DirectComposer)
}

/// 供 `/plan [task]` 内部转发使用：记入历史并跟底，但不视为直接主输入框提交。
pub(super) fn try_send_from_plan_command(state: &mut AppState, pane: PaneId) -> bool {
    try_send_internal(state, pane, None, true, true, SendOrigin::PlanCommand)
}

/// 供排队出队（`user_shell::drain_queue`）使用：后台自动发送下一条聊天，不抢走用户阅读视口。
pub(super) fn try_send_queued(state: &mut AppState, pane: PaneId) -> bool {
    try_send_internal(state, pane, None, true, false, SendOrigin::Queued)
}

/// 供共享 Daemon 无头引擎使用：携带客户端已准备好的附件列表提交本轮对话，
/// 允许「空文本 + 非空附件」直接发送且复用客户端附件。
pub(crate) fn try_send_with_prebuilt_attachments(
    state: &mut AppState,
    pane: PaneId,
    prebuilt: Vec<crate::db::chat::MessageAttachmentInput>,
) -> bool {
    try_send_internal(
        state,
        pane,
        (!prebuilt.is_empty()).then_some(prebuilt),
        true,
        false,
        SendOrigin::DaemonPrebuilt,
    )
}

/// 供合成唤醒/汇报轮使用（如 Preview 提交结果）：提交轮次但不写入全局 `prompt_history`。
pub(crate) fn try_send_synthetic(state: &mut AppState, pane: PaneId) -> bool {
    try_send_internal(state, pane, None, false, false, SendOrigin::Synthetic)
}

/// 供合成唤醒/汇报轮使用（携带预构建附件）：提交轮次但不写入全局 `prompt_history`。
pub(crate) fn try_send_synthetic_with_prebuilt_attachments(
    state: &mut AppState,
    pane: PaneId,
    prebuilt: Vec<crate::db::chat::MessageAttachmentInput>,
) -> bool {
    try_send_internal(
        state,
        pane,
        (!prebuilt.is_empty()).then_some(prebuilt),
        false,
        false,
        SendOrigin::Synthetic,
    )
}

fn try_send_internal(
    state: &mut AppState,
    pane: PaneId,
    prebuilt_attachments: Option<Vec<crate::db::chat::MessageAttachmentInput>>,
    record_history: bool,
    user_initiated: bool,
    origin: SendOrigin,
) -> bool {
    // shell 分派必须早于入口/模型/busy 检查：本地命令不需要模型，模型忙时照常执行。
    if user_shell::try_submit_user_shell(state, pane) {
        return true;
    }
    // `/rename` 是纯元数据更新，同样早于入口/模型/busy 检查。
    if slash::try_submit_rename_command(state, pane) {
        return true;
    }
    // `/cd` 是会话目录切换命令：允许在空闲草稿态执行，但响应运行期间拦截。
    if slash::try_submit_cd_command(state, pane) {
        return true;
    }
    // `/move`（别名 `/mv`）是跨工作区会话迁移命令：拦截直接回车并走前置守卫与面板。
    if slash_move::try_submit_move_command(state, pane) {
        return true;
    }
    // `/plan [task]` 与 `/build` 在排队/steer 之前拦截：忙时拒绝并保留草稿。
    if work_mode::try_submit_work_mode_command(state, pane) {
        return true;
    }
    // `/review [instructions]`：无参打开交互目标面板，带参直接启动后台只读评审子代理。
    if review::try_submit_review_command(state, pane) {
        return true;
    }
    let has_non_empty_lx_draft = state
        .pane_anywhere(pane)
        .is_some_and(|target| state.is_lx_pane(pane) && !target.lx.input.trim().is_empty());
    if has_non_empty_lx_draft && session::block_if_session_loading(state, pane, true) {
        return true;
    }
    if state.pane_anywhere(pane).is_some_and(|target| {
        state.is_lx_pane(pane) && target.lx.entry == crate::app::state::LxEntry::Automation
    }) {
        return openclaw::try_send_openclaw(state, pane);
    }
    // `/btw` 在排队/steer 之前拦截：生成期间也必须进入旁路，不注入主任务。
    if btw::try_submit_btw_command(state, pane) {
        return true;
    }
    // 仅本地命令在跑：普通聊天冻结入队，等结果落库后再发送。
    if user_shell::queue_chat_while_shell_runs(state, pane) {
        return true;
    }
    // 模型正在生成：Enter 作为 steer 进入待注入队列，不打断当前请求。
    if steer::try_submit(state, pane) {
        return true;
    }
    // 先收集纯数据（避免长持窗格可变借用）。
    let context = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        if !state.is_lx_pane(pane) {
            return false;
        }
        let entry = target.lx.entry;
        let draft = target.lx.input.trim().to_string();
        let mention_ranges = crate::chat::prepare::tracked_mention_ranges_for_trimmed(
            &target.lx.input,
            target.lx.tracked_spans(),
        );
        // 压缩进行中不能发送；同会话其它 pane 在压缩/跑轮次时，本 pane 发送会推进
        // revision，让那次压缩在 commit 阶段失败。
        let session_busy = target.lx.chat.session_id.as_deref().is_some_and(|session| {
            state.all_pane_ids().into_iter().any(|other| {
                other != pane
                    && state.pane_anywhere(other).is_some_and(|pane_state| {
                        pane_state.lx.chat.session_id.as_deref() == Some(session)
                            && (pane_state.lx.compact.is_running()
                                || pane_state.lx.chat.request.is_busy())
                    })
            })
        });
        let busy =
            !target.lx.chat.request.can_send() || target.lx.compact.is_running() || session_busy;
        let selection = target.lx.chat.effective_selection(&state.models);
        let session_id = target.lx.chat.session_id.clone();
        let generation = next_generation(state, pane);
        let draft_bundle = (draft, mention_ranges);
        (entry, draft_bundle, busy, selection, session_id, generation)
    };
    let (entry, (draft, mention_ranges), busy, selection, session_id, generation) = context;
    // AI Web 走纯内存网页会话：不校验本地模型/工作区，不写 SQLite。
    if entry == crate::app::state::LxEntry::AiWeb {
        return web::try_send_ai_web(state, pane, draft, busy, generation);
    }
    // 只有本地 chat 入口（Native / Hybrid）允许走本管线发送；其余显示不可用提示。
    if !entry.uses_local_chat() {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_ENTRY_UNAVAILABLE,
        );
        return true;
    }
    let has_prebuilt_attachments = prebuilt_attachments.is_some();
    if (draft.is_empty() && !has_prebuilt_attachments) || busy {
        // 流中 Enter 不入队、不造消息。
        return false;
    }
    // 以 `/` 开头的草稿若不是任何内置命令，不作为普通消息发给模型，保留草稿并黄色提示。
    if let Some(command) = unknown_slash_command(&draft) {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::chat::unknown_command(&command),
        );
        return true;
    }
    // 解析有效模型（窗格选择或配置默认）。
    let Some(selection) = selection else {
        show_lx_hint(state, pane, InputHintLevel::Error, text::LX_CHAT_NO_MODEL);
        return true;
    };
    let Some(frozen) = FrozenModel::resolve(&state.models, &selection) else {
        show_lx_hint(state, pane, InputHintLevel::Error, text::LX_CHAT_NO_MODEL);
        return true;
    };
    // 冻结草稿并进入 Committing：清空输入由 DB ack 成功后执行。
    // 会话落库用仓库键（worktree 与主 checkout 共用列表），执行 cwd 另行解析。
    let workspace = state
        .chat_session_key_for_pane(pane)
        .or_else(|| state.active_workspace().repo_key().map(Path::to_path_buf));
    let Some(workspace) = workspace else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let Some(attachments) = daemon::resolve_turn_attachments(
        state,
        pane,
        &workspace,
        &draft,
        &mention_ranges,
        &frozen,
        prebuilt_attachments,
    ) else {
        return true;
    };

    // 发送已通过全部校验：若 Plan 模式存在同会话同 epoch 的未决 Build Approval 提案，
    // 按提案正文类型分流（design §4.2）：
    // - `ReviewBody::Documents`：继续讨论，保留 pending 与收起态，不撤单、不注入 superseded；
    // - `ReviewBody::Proposal`：自动作废旧纯文本提案，并通过 `<turn_context>` 告知模型。
    if record_history
        && !has_prebuilt_attachments
        && let Some(req) = state.pane_anywhere(pane).and_then(|target| {
            let in_plan = target.lx.work_mode == crate::chat::work_mode::WorkMode::Plan;
            let req = target.lx.pending_build_review.as_ref()?;
            let same_session =
                target.lx.chat.session_id.as_deref() == Some(req.session_id.as_str());
            let same_epoch = req.epoch == target.lx.work_mode_epoch;
            (in_plan && !draft.is_empty() && same_session && same_epoch).then(|| req.clone())
        })
    {
        match &req.body {
            crate::chat::work_mode::ReviewBody::Documents { .. } => {
                // 文档型待审提案：普通讨论保留审批资格，不作废也不重弹。
            }
            crate::chat::work_mode::ReviewBody::Proposal { .. } => {
                for pane_id in state.all_pane_ids() {
                    if let Some(target) = state.pane_mut_anywhere(pane_id)
                        && target.lx.chat.session_id.as_deref() == Some(req.session_id.as_str())
                    {
                        target.lx.pending_build_review = None;
                        target.lx.dismissed_build_review_id = None;
                    }
                }
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.superseded_build_review_title = Some(req.title.clone());
                }
                state
                    .effects
                    .push(crate::app::effects::Effect::ResolveBuildReview {
                        pane,
                        session_id: req.session_id,
                        request_id: req.request_id,
                        epoch: req.epoch,
                        content_version: req.content_version,
                        operation_id: crate::db::new_external_id("supersede-build-review"),
                        decision: crate::chat::work_mode::BuildReviewDecision::RequestChanges {
                            feedback: String::new(),
                        },
                    });
            }
        }
    }
    // 发送已通过全部校验：取消同会话在途 recap，避免旧回顾挂到推进后的时间线上。
    let _ = recap::cancel_pending_recap(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.clear_rewind();
    // 钉住本轮实际使用的模型（包括窗格选择失效后的回退结果）：流启动会按
    // `effective_selection` 重新解析，若这里不覆盖失效选择，实际发送模型可能与
    // DB 中冻结的模型不一致。
    target.lx.chat.selection = Some(selection.clone());
    target.lx.chat.generation_counter = generation;
    target.lx.chat.main_stopped = false;
    target.lx.chat.clear_retry();
    target.lx.chat.clear_turn_loading_state();
    target.lx.chat.committing_spans = crate::app::state::PromptHistoryEntry::normalized(
        &target.lx.input,
        target.lx.tracked_spans(),
    )
    .map(|entry| entry.spans)
    .unwrap_or_default();
    target.lx.chat.pending_take_back = None;
    if origin == SendOrigin::DirectComposer
        && matches!(
            target.lx.entry,
            crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
        )
    {
        target.lx.chat.direct_turn_candidate =
            Some(crate::app::state::lx::chat::DirectTurnCandidate {
                local_generation: generation,
                frozen_draft: draft.clone(),
                frozen_spans: target.lx.chat.committing_spans.clone(),
                session_id: session_id.clone(),
                user_message_id: None,
                assistant_message_id: None,
                daemon_generation: None,
            });
    } else {
        target.lx.chat.direct_turn_candidate = None;
    }
    if user_initiated {
        target.lx.chat.snap_follow_bottom();
    }
    target.lx.chat.request = RequestState::Committing {
        generation,
        draft: draft.clone(),
        record_history,
    };
    state
        .effects
        .push(crate::app::effects::Effect::BeginChatTurn {
            pane,
            generation,
            workspace,
            session_id,
            draft,
            attachments,
            model: ModelSnapshot {
                provider: frozen.provider.clone(),
                model: frozen.model.clone(),
                variant: frozen.variant.clone(),
            },
            is_prompt_turn: origin.is_user_prompt(),
        });
    // 实际发送过的模型记入全局最近使用（只改 recentModels，不改 defaultModel）。
    remember_workspace_model(state, pane, &selection);
    remember_model_used(state, &selection);
    // 立即进入流中态：loading 行（转轮 + Esc 待命提示）从按下 Enter 起就可见，
    // 不必等首个 delta。
    refresh_lx_status(state, pane);
    true
}

/// 是否包含无法由纯文本草稿还原的非内联附件（仅剪贴板直接粘贴的图片，无正文标记区间）。
pub fn has_non_inline_attachment(attachments: &[crate::db::chat::MessageAttachmentMeta]) -> bool {
    attachments.iter().any(|att| {
        att.kind == crate::db::chat::MessageAttachmentKind::Image && att.marker_start.is_none()
    })
}

/// DB begin_turn 成功回执：绑定 session/message、清冻结草稿、启动网络流。
/// 若期间用户继续编辑，新草稿不被清掉（只清与冻结草稿相同的输入）。
pub fn on_turn_committed(
    state: &mut AppState,
    pane: PaneId,
    generation: u64,
    committed: &crate::db::chat::TurnCommitted,
) -> bool {
    let models = state.models.clone();
    // 先只读取出冻结草稿与提升条数：历史记录要在拿窗格可变借用之前完成，
    // 避免同时借用 `state` 两处。
    let (frozen_draft, frozen_spans, promoting_steers, record_history) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        match &target.lx.chat.request {
            RequestState::Committing {
                generation: g,
                draft,
                record_history,
            } if *g == generation => (
                draft.clone(),
                target.lx.chat.committing_spans.clone(),
                target.lx.chat.promoting_steers,
                *record_history,
            ),
            _ => return false,
        }
    };
    // 新轮开始：取消在途 recap（用户已继续对话，旧回顾不再贴当前上下文）。
    // 必须放在 generation 校验之后：迟到的旧回执不能取消新一次 recap。
    let _ = recap::cancel_pending_recap(state, pane);
    // 记录到全局 prompt 历史：DB ack 已确认这一轮真正入库，才值得留在历史里。
    // 合成唤醒/汇报轮（`record_history == false`）与包含非内联粘贴图片的轮次跳过记录。
    if record_history && !has_non_inline_attachment(&committed.attachments) {
        crate::app::update::pane::record_main_history(state, &frozen_draft, &frozen_spans);
    }
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.committing_spans.clear();
    let is_first_turn = target.lx.chat.session_id.is_none() && committed.turn_index == 0;
    let draft_for_title = frozen_draft.clone();
    if promoting_steers > 0 {
        // pending steer 提升为普通下一轮：消费已提交的队首批次，但不清输入框
        //（input 里可能是用户在收尾期间新写的草稿）。
        let take = promoting_steers.min(target.lx.chat.pending_steers.len());
        target.lx.chat.pending_steers.drain(..take);
        let id_take = take.min(target.lx.chat.daemon_steer_ids.len());
        target.lx.chat.daemon_steer_ids.drain(..id_take);
        target.lx.chat.daemon_accepted_steers = target
            .lx
            .chat
            .daemon_accepted_steers
            .saturating_sub(take)
            .min(target.lx.chat.pending_steers.len());
        target.lx.chat.promoting_steers = 0;
    } else if target.lx.input.trim() == frozen_draft.trim() {
        // 只清仍与冻结草稿相同的输入（期间用户编辑则保留新草稿）。
        target.lx.clear();
    }
    // 发送成功：退出历史浏览态，否则下一次 `↑` 会从旧游标继续而非最新一条。
    target.lx.end_history_browse();
    // 展示：user 消息 + streaming assistant 占位。
    target.lx.chat.session_id = Some(committed.session_id.clone());
    target.lx.chat.pending_lazy_load = false;
    target.lx.chat.turn_started_at_ms = Some(committed.created_at_ms);
    target.lx.chat.turn_elapsed_ms = None;
    target.lx.chat.reset_loading_display();
    target.lx.chat.main_stopped = false;
    target.lx.chat.clear_retry();
    // 本轮原子提交生成的锚定模型更新卡：在 StartChatStream 之前入列，保证首请求与 UI 同步可见。
    if let Some(switch) = committed.model_switch.as_ref()
        && !target
            .lx
            .model_switch
            .switches
            .iter()
            .any(|existing| existing.id == switch.id)
    {
        target.lx.model_switch.switches.push(
            crate::app::state::ModelSwitchNoticeView::from_record(switch),
        );
        target
            .lx
            .model_switch
            .switches
            .sort_by_key(|item| item.sequence);
    }
    // 本轮模型展示名：发送时冻结的选择（设置页缺失时回退 provider/model）。
    let model_label = target
        .lx
        .chat
        .effective_selection(&models)
        .map(|selection| models.model_display_name(&selection.provider, &selection.model));
    target.lx.chat.revision = u64::try_from(committed.revision).unwrap_or(0);
    if let Some(candidate) = target.lx.chat.direct_turn_candidate.as_mut()
        && candidate.local_generation == generation
    {
        candidate.session_id = Some(committed.session_id.clone());
        candidate.user_message_id = Some(committed.user_message_id.clone());
        candidate.assistant_message_id = Some(committed.assistant_message_id.clone());
    }
    let mut take_back_during_commit = false;
    if let Some(tb) = target.lx.chat.pending_take_back.as_mut()
        && tb.local_generation == generation
    {
        tb.session_id = Some(committed.session_id.clone());
        tb.user_message_id = Some(committed.user_message_id.clone());
        tb.assistant_message_id = Some(committed.assistant_message_id.clone());
        tb.expected_revision = Some(target.lx.chat.revision);
        take_back_during_commit = true;
    }
    if take_back_during_commit {
        target.lx.chat.main_stopped = true;
    }
    target.lx.chat.messages.push(ChatMessageView {
        sequence: committed.user_sequence,
        id: committed.user_message_id.clone(),
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: committed.turn_index,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: frozen_draft,
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: committed.attachments.clone(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.messages.push(ChatMessageView {
        sequence: committed.assistant_sequence,
        id: committed.assistant_message_id.clone(),
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index: committed.turn_index,
        shell: None,
        steps: Vec::new(),
        model_label,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target
        .lx
        .chat
        .set_message_time(&committed.user_message_id, committed.created_at_ms);
    target
        .lx
        .chat
        .set_message_time(&committed.assistant_message_id, committed.created_at_ms);
    // 主动发送已在提交时贴底一次；若用户在等待 DB ACK 期间上翻，ACK 不得抢回视口。
    // 新轮从空聚合槽开始：上一轮终态若被丢弃，不能把旧 usage 带进第一次采样。
    target.lx.chat.reset_step_usage();
    let key = RequestKey {
        pane,
        session: committed.session_id.clone(),
        generation,
    };
    if take_back_during_commit {
        if let Some(last) = target.lx.chat.messages.last_mut() {
            last.status = "interrupted".into();
        }
        target.lx.chat.request = RequestState::Finishing {
            key: key.clone(),
            reason: StopReason::Cancelled,
        };
        // Committing 期间用户已双击 Esc 触发未答撤回：禁止发起网络请求，直接以 Interrupted 封口，
        // 交由 `on_finish_ack` 结算后自动派发受保护 DB 撤回。
        state
            .effects
            .push(crate::app::effects::Effect::FinishChatTurn {
                key,
                assistant_id: committed.assistant_message_id.clone(),
                parts: Vec::new(),
                outcome: crate::db::chat::TurnOutcome::Interrupted,
                usage: crate::db::chat::Usage::default(),
                billing: crate::db::chat::Usage::default(),
                stats: crate::db::chat::TurnStats::default(),
                interrupt_reason: None,
                context_input_estimate: None,
            });
        crate::app::update::mark_pane_layout_dirty(state, pane);
        return true;
    }
    target.lx.chat.request = RequestState::Streaming {
        key: key.clone(),
        assistant_id: committed.assistant_message_id.clone(),
    };
    // 启动网络流：由事件层按 key 执行；先入队效应。
    state
        .effects
        .push(crate::app::effects::Effect::StartChatStream {
            key,
            assistant_id: committed.assistant_message_id.clone(),
            is_new_session: is_first_turn,
        });
    if is_first_turn {
        title::maybe_schedule_session_title(state, pane, committed, &draft_for_title);
    }
    // 同一会话可能同时开在多个窗格：发送成功后把实际使用的模型同步给其它窗格，
    // 避免 A 已换模型、B 仍显示旧模型。
    if let Some(selection) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.selection.clone())
        && let Some(selection) = state.models.validated_selection(Some(&selection))
    {
        sync_session_selection(state, pane, &committed.session_id, &selection);
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// DB begin_turn 失败：回 Idle 保留草稿并提示可重试。
pub fn on_turn_failed(state: &mut AppState, pane: PaneId, generation: u64) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if !matches!(
        &target.lx.chat.request,
        RequestState::Committing { generation: g, .. } if *g == generation
    ) {
        return false;
    }
    let promoting_steers = target.lx.chat.promoting_steers;
    target.lx.chat.request = RequestState::Idle;
    target.lx.chat.committing_spans.clear();
    target.lx.chat.promoting_steers = 0;
    target.lx.chat.clear_retry();
    target.lx.chat.clear_turn_loading_state();
    target.lx.chat.clear_take_back_tracking();
    target.lx.chat.main_stopped = false;
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Error,
        text::LX_CHAT_COMMIT_FAILED,
    );
    if promoting_steers > 0 {
        // 提升失败不自动重试：pending 退回输入框，避免停在 Idle + pending 的悬空状态。
        steer::restore_pending_to_input(state, pane);
    }
    pending_actions::flush_pending_actions(state, pane);
    refresh_lx_status(state, pane);
    true
}

/// 流 delta 回投：只更新匹配 `(pane, session, generation)` 的视图。
/// 整轮终态由 `on_stream_finished` 处理；旧 generation / 其它窗格事件在此丢弃。
pub fn on_stream_delta(state: &mut AppState, key: &RequestKey, deltas: &[ChatDelta]) -> bool {
    let project_root = state.chat_project_root_for_pane(key.pane);
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if project_root.is_some() {
        target.lx.chat.project_root.clone_from(&project_root);
    }
    let assistant_id = match &target.lx.chat.request {
        RequestState::Streaming {
            key: active,
            assistant_id,
        } if active == key => assistant_id.clone(),
        _ => return false,
    };
    let mut changed = false;
    for delta in deltas {
        match delta {
            ChatDelta::Part(part) => {
                let trim_boundary = target.lx.compact.latest_trim_boundary(&assistant_id);
                changed |= target.lx.chat.append_stream_delta_with_boundary(
                    part.kind,
                    &part.text,
                    part.metadata.clone(),
                    trim_boundary,
                );
            }
            ChatDelta::Usage(usage) => {
                // 上下文占用只认单步 input + output：同一次响应内分帧到达的字段先在
                // step_usage 里合并，绝不跨工具步累加 input（多步循环不再撑爆 100%）。
                target.lx.chat.clear_retry();
                target.lx.chat.absorb_usage_delta(usage);
                changed = true;
            }
            ChatDelta::StepCost(_) => {
                // 费用刷新统一由 `UsageCommitted` 提交后快照驱动，避免写库前或写库失败产生幻影增量。
            }
            ChatDelta::ReasoningEnded { item_id } => {
                changed |= target.lx.chat.reasoning_ended(item_id.as_deref());
            }
            ChatDelta::ToolInputStarted {
                call_id,
                name,
                ordinal,
            } => {
                changed |= target.lx.chat.start_tool_input(call_id, name, *ordinal);
            }
            ChatDelta::ToolInputDelta { call_id, chunk } => {
                changed |= target.lx.chat.append_tool_input(call_id, chunk);
            }
            ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                ..
            } => {
                changed |= target.lx.chat.end_tool_input(call_id, arguments_json);
            }
            ChatDelta::ResponseFinished { stop } => {
                // 一次模型响应结束（可能是工具阶段）：不结束消息、不产生工具结果。
                changed |= target.lx.chat.finish_response(*stop);
            }
            ChatDelta::Retrying {
                attempt,
                max_attempts,
                code,
                delay_ms,
            } => {
                target.lx.chat.on_retry_attempt();
                changed |= target
                    .lx
                    .chat
                    .set_retrying(*attempt, *max_attempts, code, *delay_ms);
            }
            ChatDelta::Finished { .. } => {
                // 终态事件由 on_stream_finished 处理；此处先清空重试状态并标记。
                target.lx.chat.clear_retry();
                changed = true;
            }
        }
    }
    if changed {
        refresh_lx_status(state, key.pane);
        subagent::request_subagent_cards_refresh(state, key.pane);
    }
    changed
}

/// 清理指定窗格的右下角费用 hover tooltip（仅用于费用归零隐藏；不得误关上下文 tooltip）。
pub(super) fn clear_pane_cost_tooltip(state: &mut AppState, pane: PaneId) {
    if state
        .tooltip
        .as_ref()
        .is_some_and(|tip| tip.target == crate::app::tooltip::TooltipTarget::LxSessionCost(pane))
    {
        state.tooltip = None;
    }
}

/// 清理指定窗格的上下文 hover tooltip（上下文读数隐藏或切模型/压缩清空时调用）。
pub(super) fn clear_pane_context_tooltip(state: &mut AppState, pane: PaneId) {
    if state
        .tooltip
        .as_ref()
        .is_some_and(|tip| tip.target == crate::app::tooltip::TooltipTarget::LxContext(pane))
    {
        state.tooltip = None;
    }
}

/// 清理指定窗格底栏全部 hover tooltip（会话切换、视图重置时调用）。
pub(super) fn clear_pane_status_tooltips(state: &mut AppState, pane: PaneId) {
    clear_pane_cost_tooltip(state, pane);
    clear_pane_context_tooltip(state, pane);
}

/// 按会话 ID（主会话、子 Agent 或 BTW 子会话）向所有打开同一根会话的窗格累加单步费用。
pub fn add_session_cost_usd_for_session(
    state: &mut AppState,
    session_id: &str,
    delta_usd: f64,
) -> bool {
    if !delta_usd.is_finite() || delta_usd <= 0.0 {
        return false;
    }
    // 若传入的是子 Agent / BTW 子会话 ID，先反查其所属根会话 ID，确保多窗格同步。
    let mut root_session_id = None;
    for pane in state.all_pane_ids() {
        let Some(target) = state.pane_anywhere(pane) else {
            continue;
        };
        if target.lx.chat.session_id.as_deref() == Some(session_id)
            || target.lx.agents.by_session(session_id).is_some()
            || target.lx.btw.thread_by_child_session(session_id).is_some()
        {
            root_session_id = target.lx.chat.session_id.clone();
            break;
        }
    }
    let target_session = root_session_id.as_deref().unwrap_or(session_id);
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let matches = state.pane_anywhere(pane).is_some_and(|target| {
            target.lx.chat.session_id.as_deref() == Some(target_session)
                || target.lx.agents.by_session(session_id).is_some()
                || target.lx.btw.thread_by_child_session(session_id).is_some()
        });
        if matches && let Some(target) = state.pane_mut_anywhere(pane) {
            changed |= target.lx.chat.add_session_cost_usd(delta_usd);
        }
    }
    changed
}

/// 按主会话 ID 向所有打开该会话的窗格覆写会话族按来源拆分的累计费用与覆盖率快照。
pub fn set_session_cost_breakdown_for_session(
    state: &mut AppState,
    session_id: &str,
    breakdown: crate::db::chat::SessionCostBreakdown,
) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let matches = state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id));
        if matches && let Some(target) = state.pane_mut_anywhere(pane) {
            let pane_changed = target.lx.chat.set_session_cost_breakdown(breakdown);
            let cost_hidden = target.lx.chat.status.session_cost_micro_usd == 0;
            changed |= pane_changed;
            if cost_hidden {
                clear_pane_cost_tooltip(state, pane);
            }
        }
    }
    changed
}

/// 按主会话 ID 向所有打开该会话的窗格校准会话族累计总费用与定价覆盖率。
pub fn set_session_cost_coverage_for_session(
    state: &mut AppState,
    session_id: &str,
    coverage: crate::db::chat::SessionFamilyCostCoverage,
) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let matches = state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id));
        if matches && let Some(target) = state.pane_mut_anywhere(pane) {
            changed |= target.lx.chat.set_session_cost_coverage(coverage);
        }
    }
    changed
}

/// 按主会话 ID 向所有打开该会话的窗格校准会话族累计总费用。
pub fn set_session_cost_usd_for_session(
    state: &mut AppState,
    session_id: &str,
    total_usd: f64,
) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let matches = state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id));
        if matches && let Some(target) = state.pane_mut_anywhere(pane) {
            changed |= target.lx.chat.set_session_cost_usd(total_usd);
        }
    }
    changed
}

/// 流终态回投（完整 deltas 先经 on_stream_delta 消费；本函数只处理结束）。
/// 取消/失败/完成均先转 Finishing，再入队最终 DB 写入。
pub fn on_stream_finished(
    state: &mut AppState,
    key: &RequestKey,
    reason: &StopReason,
    usage: Usage,
    billing: Usage,
    throughput: crate::chat::agent_loop::TurnThroughput,
) -> bool {
    on_stream_finished_with_interrupt_reason(state, key, reason, None, usage, billing, throughput)
}

/// 同 [`on_stream_finished`]，附带可选中断细分原因（如 `user_cancelled` / `hook_stopped` / `token_budget`）。
pub fn on_stream_finished_with_interrupt_reason(
    state: &mut AppState,
    key: &RequestKey,
    reason: &StopReason,
    interrupt_reason: Option<String>,
    usage: Usage,
    billing: Usage,
    throughput: crate::chat::agent_loop::TurnThroughput,
) -> bool {
    // 失焦期间完成的轮次把自动 recap 计时起点推到本轮结束（对齐 codex 30min）。
    let recap_unfocused = state.recap_due_at.is_some();
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    let assistant_id = match &target.lx.chat.request {
        RequestState::Streaming {
            key: active,
            assistant_id,
        } if active == key => assistant_id.clone(),
        _ => return false,
    };
    // 先按终态收尾步骤时间线：关闭仍开放的思考块、未结算工具标取消/中断（不伪造结果），
    // 再从时间线快照 parts（position 用真实分配值，不能按 enumerate 重新压平）。
    target.lx.chat.close_stream(reason);
    let parts: Vec<crate::db::chat::ChatPart> = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|message| message.id == assistant_id)
        .map(crate::db::chat::chat_message_part_views)
        .unwrap_or_default();
    // 视图先行进入终态（DB ack 后确认；失败时保留内存 partial）。
    target.lx.chat.stop_armed_at = None;
    let duration_ms = target
        .lx
        .chat
        .turn_started_at_ms
        .map(|started| crate::db::now_ms().saturating_sub(started).max(0));
    target.lx.chat.clear_turn_loading_state();
    let completed_turn_index = target
        .lx
        .chat
        .messages
        .iter()
        .find(|message| message.id == assistant_id)
        .map(|message| message.turn_index);
    if let Some(message) = target
        .lx
        .chat
        .messages
        .iter_mut()
        .find(|message| message.id == assistant_id)
    {
        message.status = match reason {
            StopReason::Complete => "complete".into(),
            StopReason::Cancelled => "interrupted".into(),
            StopReason::Failed { .. } => "failed".into(),
        };
        // 失败/中断原因（脱敏码）随消息保留，供历史行与提示分类展示。
        message.error_code = match reason {
            StopReason::Failed { code } => Some(code.clone()),
            StopReason::Cancelled => interrupt_reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            StopReason::Complete => None,
        };
        // 本轮统计：供应商用量 + 耗时（tok/s 由渲染层按输出/耗时派生）。
        message.input_tokens = usage.input;
        message.output_tokens = usage.output;
        message.cache_read_tokens = usage.cache_read;
        message.turn_output_tokens =
            (throughput.output_tokens > 0).then_some(throughput.output_tokens);
        message.decode_ms = (throughput.decode_ms > 0).then_some(throughput.decode_ms);
        message.duration_ms = duration_ms;
    }
    // 终态 usage 是最后一次响应的权威单步值：同步上下文占用（未知时保留流中已知值）。
    let usage_updated = usage.context_tokens().is_some();
    if let Some(context) = usage.context_tokens() {
        target.lx.chat.context_tokens = Some(context);
    }
    if matches!(reason, StopReason::Cancelled) {
        target.lx.chat.main_stopped = true;
    }
    if matches!(reason, StopReason::Complete)
        && !web::is_ai_web_session(&key.session)
        && let Some(turn_index) = completed_turn_index
    {
        target.lx.recap.on_turn_completed(turn_index);
    }
    // AI Web 是纯内存会话：消息已在上面结算，直接回 Idle，不入队 DB 终态写入。
    if web::is_ai_web_session(&key.session) {
        target.lx.chat.request = RequestState::Idle;
        pending_actions::flush_pending_actions(state, key.pane);
        refresh_lx_status(state, key.pane);
        return true;
    }
    target.lx.chat.request = RequestState::Finishing {
        key: key.clone(),
        reason: reason.clone(),
    };
    if recap_unfocused {
        state.recap_due_at = Some(Instant::now() + super::recap::RECAP_IDLE);
    }
    let outcome = match reason {
        StopReason::Complete => TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        StopReason::Cancelled => TurnOutcome::Interrupted,
        StopReason::Failed { code } => TurnOutcome::Failed {
            error_code: code.clone(),
        },
    };
    let context_input_estimate = state.pane_anywhere(key.pane).and_then(|p| {
        p.lx.chat
            .message_context_estimates
            .get(&assistant_id)
            .copied()
    });
    state
        .effects
        .push(crate::app::effects::Effect::FinishChatTurn {
            key: key.clone(),
            assistant_id,
            parts,
            outcome,
            usage,
            billing,
            stats: crate::db::chat::TurnStats {
                output_tokens: (throughput.output_tokens > 0).then_some(throughput.output_tokens),
                decode_ms: (throughput.decode_ms > 0).then_some(throughput.decode_ms),
                duration_ms,
            },
            interrupt_reason: matches!(reason, StopReason::Cancelled)
                .then_some(interrupt_reason)
                .flatten(),
            context_input_estimate,
        });
    if usage_updated {
        refresh_lx_status(state, key.pane);
    }
    true
}

/// 空闲且没有用户排队提交时，请求后台报告 drain。
///
/// 同一窗格只挂一个 effect；用户输入优先的判定与事件层 `parent_idle` 保持一致。
pub(crate) fn request_report_drain_if_idle(state: &mut AppState, pane: PaneId) -> bool {
    let ready = state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.chat.request, RequestState::Idle)
            && target.lx.chat.queue.is_empty()
            && !target.lx.chat.has_running_shell()
            && target.lx.pending_actions.is_empty()
            && target.lx.chat.pending_steers.is_empty()
    });
    if !ready
        || state.effects.iter().any(|effect| {
            matches!(
                effect,
                crate::app::effects::Effect::DrainSubagentReports { pane: queued }
                    if *queued == pane
            )
        })
    {
        return false;
    }
    state
        .effects
        .push(crate::app::effects::Effect::DrainSubagentReports { pane });
    true
}

mod tool_ack;
pub use tool_ack::{
    on_auto_tool_pending, on_tool_pending, on_tool_running, on_tool_settled, sync_tool_position,
};

use loading::next_generation;
pub use loading::{
    advance_lx_loading, advance_sidebar_loading, pin_lx_viewport, refresh_active_tab_lx_status,
    refresh_all_lx_status, refresh_fallback_lx_status, refresh_lx_status, remember_workspace_model,
    sync_session_selection,
};

/// 测试钩子：直接完成模型选择（绕过两级面板交互）。
#[cfg(test)]
pub(crate) mod test_hooks {
    use crate::app::state::AppState;
    use crate::config::ai::ModelSelection;
    use crate::tiling::PaneId;

    pub(crate) fn finish_model_selection(
        state: &mut AppState,
        pane: PaneId,
        selection: ModelSelection,
    ) {
        super::slash::finish_model_selection(state, pane, selection)
    }
}

#[cfg(test)]
mod tests;

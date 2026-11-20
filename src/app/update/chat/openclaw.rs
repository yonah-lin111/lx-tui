//! `LxEntry::Automation`（OpenClaw Gateway）纯状态更新：发送、排队、撤回、审批与提问。

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::markdown::{ReferKind, parse_references};
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, InputHintLevel, Lx, LxEntry,
    OpenClawQueuePanel, OpenClawSendMode, QueuedOpenClawMessage, RequestKey, RequestState,
    SlashPanel, format_openclaw_session_id, openclaw_session_key,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::events::PartKind;
use crate::chat::sandbox::SandboxApprovalDecision;
use crate::tiling::PaneId;
use crate::ui::text;

pub mod events;
mod rpc_results;
pub mod session;

#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod tasks_tests;
#[cfg(test)]
mod tests;

pub use events::handle_openclaw_event;
pub use session::{
    compact_openclaw_session, confirm_openclaw_rewind, delete_openclaw_session,
    finish_openclaw_model_selection, fork_openclaw_session, new_openclaw_session,
    on_openclaw_history_loaded, open_agent_picker, open_openclaw_history,
    open_openclaw_model_picker, open_openclaw_rewind, rename_openclaw_session,
    reset_openclaw_session,
};

/// 同步 Automation 窗格底部状态栏（`Agent · Model · Context`）。
pub fn apply_openclaw_status(
    openclaw: &crate::app::state::OpenClawRuntimeState,
    config: &crate::config::openclaw::OpenClawSettings,
    lx: &mut Lx,
) {
    let selected = lx.openclaw.selected_agent.trim();
    let agent_id = if !selected.is_empty() {
        selected.to_string()
    } else {
        openclaw.default_agent_id(config)
    };
    let model = lx.openclaw.model_override.clone().or_else(|| {
        openclaw
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .and_then(|a| a.model.clone())
    });
    lx.chat.status.provider_name = Some(agent_id);
    lx.chat.status.model_name = model;
    lx.chat.status.variant = None;
    lx.chat.status.context_limit = lx.openclaw.context_window;
    lx.chat.status.input_tokens = lx.openclaw.context_tokens;
    lx.chat.status.cache_hit_percent = None;
    lx.chat.status.streaming = lx.chat.request.is_busy() || lx.chat.status.streaming;
}

/// 解析窗格当前生效的 OpenClaw Agent ID。
pub(crate) fn resolved_agent_id(state: &AppState, lx: &Lx) -> String {
    let selected = lx.openclaw.selected_agent.trim();
    if !selected.is_empty() {
        return selected.to_string();
    }
    state.openclaw.default_agent_id(&state.openclaw_config)
}

/// 将 OpenClaw 会话标题归一化为单行并截断至最多 24 个显示列。
pub(crate) fn clamp_openclaw_title(raw: &str) -> Option<String> {
    let mut collapsed = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if !collapsed.is_empty() && !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(text::truncate_to_width(trimmed, 24))
}

/// 组合 OpenClaw assistant 消息底部模型标签（`<AgentName> · <provider/model>`）。
pub(super) fn format_openclaw_model_label(
    state: &AppState,
    agent_id: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> Option<String> {
    let agent_name = state
        .openclaw
        .agents
        .iter()
        .find(|a| a.id == agent_id)
        .map(|a| a.name.trim())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| agent_id.trim());

    let model_part = model.map(str::trim).filter(|m| !m.is_empty()).map(|m| {
        if m.contains('/') {
            m.to_string()
        } else if let Some(p) = provider.map(str::trim).filter(|p| !p.is_empty()) {
            format!("{p}/{m}")
        } else {
            m.to_string()
        }
    });

    match (agent_name.is_empty(), model_part) {
        (false, Some(m)) => Some(format!("{agent_name}{}{m}", text::LX_CHAT_STATS_SEP)),
        (false, None) => Some(agent_name.to_string()),
        (true, Some(m)) => Some(m),
        (true, None) => None,
    }
}

/// Automation 入口发送主入口（回车提交）。
pub fn try_send_openclaw(state: &mut AppState, pane: PaneId) -> bool {
    let Some(draft) = state
        .pane_anywhere(pane)
        .filter(|target| state.is_lx_pane(pane) && target.lx.entry == LxEntry::Automation)
        .map(|target| target.lx.input.trim().to_string())
    else {
        return false;
    };
    if draft.is_empty() {
        return false;
    }
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }

    // 单行 TUI 原生交互命令优先分派；其余 `/xxx` 一律透传给 OpenClaw。
    if !draft.contains('\n')
        && draft.starts_with('/')
        && try_dispatch_automation_tui_command(state, pane, &draft)
    {
        return true;
    }

    let root = reference_root_for_pane(state, pane);
    let attachment_paths = extract_openclaw_attachment_paths(&root, &draft);
    dispatch_openclaw_message(state, pane, draft, attachment_paths, true)
}

/// 直接发送一条不经过输入框草稿的 OpenClaw 文本消息（例如无参动态 `/` 命令）。
pub fn send_openclaw_text(state: &mut AppState, pane: PaneId, text: String) -> bool {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return false;
    }
    let root = reference_root_for_pane(state, pane);
    let attachment_paths = extract_openclaw_attachment_paths(&root, &trimmed);
    dispatch_openclaw_message(state, pane, trimmed, attachment_paths, false)
}

/// 解析输入中的本地 TUI 交互命令；未知命令返回 `false` 以便透传 Gateway。
fn try_dispatch_automation_tui_command(state: &mut AppState, pane: PaneId, draft: &str) -> bool {
    let after_slash = draft.trim().trim_start_matches('/');
    let first_word = after_slash.split_whitespace().next().unwrap_or("");
    let has_args = after_slash.split_whitespace().nth(1).is_some();
    if first_word.is_empty() || first_word.contains('/') || has_args {
        return false;
    }

    let cmd = first_word.to_ascii_lowercase();
    match cmd.as_str() {
        "agent" | "agents" => {
            super::slash::clear_lx_input(state, pane);
            open_agent_picker(state, pane)
        }
        "model" | "models" => {
            super::slash::clear_lx_input(state, pane);
            open_openclaw_model_picker(state, pane)
        }
        "new" | "clear" => {
            super::slash::clear_lx_input(state, pane);
            new_openclaw_session(state, pane)
        }
        "resume" | "session" => {
            super::slash::clear_lx_input(state, pane);
            open_openclaw_history(state, pane)
        }
        "rewind" | "undo" => {
            super::slash::clear_lx_input(state, pane);
            open_openclaw_rewind(state, pane)
        }
        "fork" => {
            super::slash::clear_lx_input(state, pane);
            super::fork::open_fork_panel(state, pane)
        }
        "compact" => {
            super::slash::clear_lx_input(state, pane);
            compact_openclaw_session(state, pane)
        }
        "reset" => {
            super::slash::clear_lx_input(state, pane);
            reset_openclaw_session(state, pane)
        }
        "stop" => {
            super::slash::clear_lx_input(state, pane);
            stop_openclaw_run(state, pane)
        }
        "tasks" | "cron" => {
            super::slash::clear_lx_input(state, pane);
            super::openclaw_tasks::open_tasks_panel(state, pane, None)
        }
        "exit" | "quit" => {
            super::slash::clear_lx_input(state, pane);
            if state.standalone_lx {
                state.should_quit = true;
            }
            true
        }
        _ => false,
    }
}

/// 统一发送管线：离线保草稿提示、运行中按 Steer/Queue/Interrupt 分流、空闲时建连发送。
fn dispatch_openclaw_message(
    state: &mut AppState,
    pane: PaneId,
    draft: String,
    attachment_paths: Vec<PathBuf>,
    clear_input: bool,
) -> bool {
    if !state.openclaw.is_connected() {
        super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::OPENCLAW_OFFLINE_DRAFT_KEPT,
        );
        return true;
    }

    let Some((busy, send_mode, session_key, agent_id, generation)) =
        state.pane_anywhere(pane).map(|target| {
            let busy = target.lx.chat.request.is_busy();
            let send_mode = target.lx.openclaw.send_mode;
            let session_key = target
                .lx
                .chat
                .session_id
                .as_deref()
                .and_then(openclaw_session_key)
                .map(str::to_string);
            let agent_id = resolved_agent_id(state, &target.lx);
            let generation = super::loading::next_generation(state, pane);
            (busy, send_mode, session_key, agent_id, generation)
        })
    else {
        return false;
    };

    if busy {
        match send_mode {
            OpenClawSendMode::Queue => {
                if attachment_paths.is_empty() {
                    state.prompt_history.record(&draft);
                }
                let Some(target) = state.pane_mut_anywhere(pane) else {
                    return false;
                };
                let id = target.lx.openclaw.alloc_queue_id();
                target.lx.openclaw.queued.push_back(QueuedOpenClawMessage {
                    id,
                    text: draft,
                    attachments: attachment_paths,
                    created_at_ms: crate::db::now_ms(),
                });
                if clear_input {
                    target.lx.clear();
                }
                super::refresh_lx_status(state, pane);
                return true;
            }
            OpenClawSendMode::Steer | OpenClawSendMode::Interrupt => {
                let Some(sk) = session_key else {
                    // 会话尚在创建中时回退排队，等首轮绑定后自动发送。
                    let Some(target) = state.pane_mut_anywhere(pane) else {
                        return false;
                    };
                    let id = target.lx.openclaw.alloc_queue_id();
                    target.lx.openclaw.queued.push_back(QueuedOpenClawMessage {
                        id,
                        text: draft,
                        attachments: attachment_paths,
                        created_at_ms: crate::db::now_ms(),
                    });
                    if clear_input {
                        target.lx.clear();
                    }
                    super::refresh_lx_status(state, pane);
                    return true;
                };
                if attachment_paths.is_empty() {
                    state.prompt_history.record(&draft);
                }
                return send_to_bound_session(
                    state,
                    pane,
                    sk,
                    agent_id,
                    draft,
                    attachment_paths,
                    Some(send_mode.rpc_queue_mode().to_string()),
                    generation,
                    clear_input,
                );
            }
        }
    }

    if attachment_paths.is_empty() {
        state.prompt_history.record(&draft);
    }

    if let Some(sk) = session_key {
        return send_to_bound_session(
            state,
            pane,
            sk,
            agent_id,
            draft,
            attachment_paths,
            None,
            generation,
            clear_input,
        );
    }

    // 空白页首次发送：先建会话，SessionCreated 回执后自动续发。
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.clear_rewind();
    target.lx.chat.generation_counter = generation;
    target.lx.chat.main_stopped = false;
    target.lx.chat.turn_started_at_ms = Some(crate::db::now_ms());
    target.lx.chat.status.streaming = true;
    target.lx.chat.request = RequestState::Committing {
        generation,
        draft: draft.clone(),
    };
    target.lx.openclaw.pending_create_prompt = Some((draft, attachment_paths));
    target.lx.openclaw.pending_create_session = true;
    state
        .effects
        .push(Effect::OpenClawCreateSession { pane, agent_id });
    super::refresh_lx_status(state, pane);
    true
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_to_bound_session(
    state: &mut AppState,
    pane: PaneId,
    session_key: String,
    agent_id: String,
    draft: String,
    attachment_paths: Vec<PathBuf>,
    queue_mode: Option<String>,
    generation: u64,
    clear_input: bool,
) -> bool {
    let session_id = format_openclaw_session_id(&session_key);
    let active_model = state.pane_anywhere(pane).and_then(|target| {
        target.lx.openclaw.model_override.clone().or_else(|| {
            state
                .openclaw
                .agents
                .iter()
                .find(|a| a.id == agent_id)
                .and_then(|a| a.model.clone())
        })
    });
    let model_label = format_openclaw_model_label(state, &agent_id, None, active_model.as_deref());
    let outgoing_message =
        rewrite_openclaw_outgoing_mentions(&draft, state.openclaw.skills_for_agent(&agent_id));

    let has_session_label = state
        .openclaw
        .sessions
        .iter()
        .find(|s| s.key == session_key)
        .and_then(|s| s.label.as_deref())
        .is_some_and(|l| !l.trim().is_empty());
    let needs_auto_label = !has_session_label
        && state.pane_anywhere(pane).is_some_and(|target| {
            target.lx.chat.session_title.is_none()
                || !target.lx.chat.messages.iter().any(|m| m.role == "user")
        });
    let auto_label = if needs_auto_label {
        clamp_openclaw_title(&draft)
    } else {
        None
    };
    if let Some(ref short) = auto_label
        && let Some(row) = state
            .openclaw
            .sessions
            .iter_mut()
            .find(|s| s.key == session_key)
    {
        row.label = Some(short.clone());
    }

    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if let Some(ref short) = auto_label {
        target.lx.chat.set_session_title(Some(short.clone()));
    }
    if clear_input {
        target.lx.clear();
    }
    target.lx.end_history_browse();
    target.lx.clear_rewind();
    target.lx.chat.session_id = Some(session_id.clone());
    target.lx.chat.generation_counter = generation;
    target.lx.chat.stop_armed_at = None;
    target.lx.chat.main_stopped = false;
    target.lx.chat.turn_started_at_ms = Some(crate::db::now_ms());
    target.lx.chat.follow_bottom = true;
    target.lx.chat.reset_step_usage();

    let is_steer = queue_mode.as_deref() == Some("steer");
    let base_seq = target.lx.chat.messages.last().map_or(0, |m| m.sequence);
    let turn_index = target
        .lx
        .chat
        .messages
        .last()
        .map_or(0, |m| m.turn_index.saturating_add(1));
    let user_id = format!("{session_id}-u-{generation}");
    let now_ms = crate::db::now_ms();
    target.lx.chat.messages.push(ChatMessageView {
        sequence: base_seq + 1,
        id: user_id.clone(),
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: draft.clone(),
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
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.set_message_time(&user_id, now_ms);
    if is_steer {
        target.lx.chat.steered_user_messages.insert(user_id);
    }

    let assistant_id = if is_steer
        && let Some(existing_id) = target.lx.chat.streaming_message().map(|msg| msg.id.clone())
    {
        existing_id
    } else {
        let id = format!("{session_id}-a-{generation}");
        target.lx.chat.messages.push(ChatMessageView {
            sequence: base_seq + 2,
            id: id.clone(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index,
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
        target.lx.chat.set_message_time(&id, now_ms);
        id
    };

    let key = RequestKey {
        pane,
        session: session_id,
        generation,
    };
    target.lx.chat.request = RequestState::Streaming { key, assistant_id };
    target.lx.chat.status.streaming = true;

    let idempotency_key = format!("lx-oc-{}-{generation}", pane.raw());
    if let Some(short) = auto_label {
        state.effects.push(Effect::OpenClawPatchSession {
            pane,
            session_key: session_key.clone(),
            label: Some(short),
            model: None,
        });
    }
    state.effects.push(Effect::OpenClawSend {
        pane,
        session_key,
        agent_id,
        message: outgoing_message,
        attachment_paths,
        queue_mode,
        idempotency_key,
    });
    super::refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// 从队尾弹出最近一条排队消息回填输入框以便重新编辑（`↑` 空输入 或 `Alt+↑`）。
pub fn recall_last_queued_message(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.entry != LxEntry::Automation {
        return false;
    }
    let Some(msg) = target.lx.openclaw.queued.pop_back() else {
        return false;
    };
    target.lx.replace_input(&msg.text);
    if let Some(SlashPanel::OpenClawQueue(panel)) = target.lx.slash.as_mut() {
        panel.items = target.lx.openclaw.queued.iter().cloned().collect();
        panel.window.clamp(panel.items.len());
        panel.selected = panel.window.active;
    }
    super::refresh_lx_status(state, pane);
    true
}

/// 展开排队列表浮层（点击输入框上方排队条）。
pub fn open_queue_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.entry != LxEntry::Automation || target.lx.openclaw.queued.is_empty() {
        return false;
    }
    let items: Vec<QueuedOpenClawMessage> = target.lx.openclaw.queued.iter().cloned().collect();
    target.lx.slash = Some(SlashPanel::OpenClawQueue(Box::new(
        OpenClawQueuePanel::new(items),
    )));
    true
}

/// 从排队浮层选中指定项拉回输入框重编并关闭浮层。
pub fn recall_queued_at(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if index >= target.lx.openclaw.queued.len() {
        return false;
    }
    let Some(msg) = target.lx.openclaw.queued.remove(index) else {
        return false;
    };
    target.lx.slash = None;
    target.lx.replace_input(&msg.text);
    super::refresh_lx_status(state, pane);
    true
}

/// 从排队浮层移除指定排队项（`Delete` / `Backspace`）。
pub fn remove_queued_at(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if index >= target.lx.openclaw.queued.len() {
        return false;
    }
    let _ = target.lx.openclaw.queued.remove(index);
    if target.lx.openclaw.queued.is_empty() {
        target.lx.slash = None;
    } else if let Some(SlashPanel::OpenClawQueue(panel)) = target.lx.slash.as_mut() {
        panel.items = target.lx.openclaw.queued.iter().cloned().collect();
        panel.window.clamp(panel.items.len());
        panel.selected = panel.window.active;
    }
    super::refresh_lx_status(state, pane);
    true
}

/// 中止当前 OpenClaw 运行（`/stop` 或切换入口）。
pub fn stop_openclaw_run(state: &mut AppState, pane: PaneId) -> bool {
    let Some((session_key, run_id, is_committing, pending_draft)) =
        state.pane_anywhere(pane).map(|target| {
            let sk = target
                .lx
                .chat
                .session_id
                .as_deref()
                .and_then(openclaw_session_key)
                .map(str::to_string);
            let run_id = target.lx.openclaw.active_run_id.clone();
            let committing = matches!(target.lx.chat.request, RequestState::Committing { .. });
            let pending = target
                .lx
                .openclaw
                .pending_create_prompt
                .as_ref()
                .map(|(text, _)| text.clone());
            (sk, run_id, committing, pending)
        })
    else {
        return false;
    };

    if is_committing {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.request = RequestState::Idle;
            target.lx.chat.status.streaming = false;
            target.lx.chat.main_stopped = true;
            target.lx.openclaw.pending_create_prompt = None;
            target.lx.openclaw.pending_create_session = false;
            if let Some(draft) = pending_draft
                && target.lx.input.trim().is_empty()
            {
                target.lx.replace_input(&draft);
            }
        }
        super::refresh_lx_status(state, pane);
        return true;
    }

    let Some(sk) = session_key else {
        return false;
    };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.stop_armed_at = None;
        target.lx.chat.main_stopped = true;
    }
    state.effects.push(Effect::OpenClawAbort {
        pane,
        session_key: sk,
        run_id,
    });
    true
}

/// 触发从本机 `~/.openclaw/openclaw.json` 自动探测配置。
pub fn auto_detect_openclaw(state: &mut AppState, pane: PaneId) -> bool {
    state.effects.push(Effect::OpenClawAutoDetect { pane });
    true
}

/// 将审批裁决转发给 OpenClaw `exec.approval.resolve`。
pub(crate) fn resolve_openclaw_approval(
    state: &mut AppState,
    openclaw_id: String,
    decision: SandboxApprovalDecision,
) {
    let decision_str = match decision {
        SandboxApprovalDecision::Once => "allow-once",
        SandboxApprovalDecision::ForSession => "allow-always",
        SandboxApprovalDecision::Denied => "deny",
    };
    state.effects.push(Effect::OpenClawResolveApproval {
        id: openclaw_id,
        decision: decision_str.to_string(),
    });
}

/// 将交互提问答案转发给 OpenClaw `question.resolve`。
pub(crate) fn resolve_openclaw_question(
    state: &mut AppState,
    openclaw_id: String,
    answers: &crate::chat::tools::AskAnswers,
) {
    let payload = serde_json::to_value(answers).unwrap_or_else(|_| serde_json::json!({}));
    state.effects.push(Effect::OpenClawResolveQuestion {
        id: openclaw_id,
        answers: payload,
    });
}

pub(crate) fn show_openclaw_toast(
    state: &mut AppState,
    pane: PaneId,
    kind: ToastKind,
    message: impl Into<String>,
) {
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(kind, message, Some(pane), Instant::now()),
    );
}

fn reference_root_for_pane(state: &AppState, pane: PaneId) -> PathBuf {
    state
        .pane_anywhere(pane)
        .and_then(|p| p.cwd.clone())
        .or_else(|| state.workspace_cwd_for_pane(pane))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 从输入草稿提取 `@[refer-*](path)` 与有效的 `@相对路径` 引用，去重后返回绝对路径列表。
pub fn extract_openclaw_attachment_paths(root: &Path, draft: &str) -> Vec<PathBuf> {
    let masked = crate::app::paste::mask_pasted_text(draft);
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if !paths.iter().any(|existing| existing == &candidate) {
            paths.push(candidate);
        }
    };

    for reference in parse_references(&masked) {
        if matches!(
            reference.kind,
            ReferKind::Image | ReferKind::File | ReferKind::Folder
        ) {
            let resolved = resolve_attachment_path(root, &reference.path);
            push_unique(resolved);
        }
    }

    for (raw_path, _) in crate::app::markdown::extract_mention_paths(&masked) {
        let trimmed = raw_path.trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let resolved = resolve_attachment_path(root, trimmed);
        if resolved.exists() {
            push_unique(resolved);
        }
    }

    paths
}

fn resolve_attachment_path(root: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// 将 OpenClaw 运行态目录（Skills / MCP / Agents）同步到指定 `Automation` 窗格的隔离 `@` 槽位；
/// 非 `Automation` 入口时立即关闭隔离模式，保证原生槽位零污染。
pub fn sync_openclaw_mention_for_pane(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_anywhere(pane) else {
        return;
    };
    if target.lx.entry != LxEntry::Automation {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.set_openclaw_mention_active(false);
        }
        return;
    }

    let agent_id = resolved_agent_id(state, &target.lx);
    let skills: Vec<crate::skills::SkillEntry> = state
        .openclaw
        .skills_for_agent(&agent_id)
        .iter()
        .map(|skill| crate::skills::SkillEntry {
            name: skill.name.clone(),
            description: skill.description.clone(),
            path: PathBuf::from(
                skill
                    .file_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .unwrap_or(skill.name.as_str()),
            ),
            scope: crate::skills::SkillScope::User,
            source: crate::skills::SkillSource::Lx,
            enabled: skill.eligible && !skill.disabled,
            shadowed_by: None,
        })
        .collect();
    let mcp_servers: Vec<crate::app::prompt::McpMentionEntry> = state
        .openclaw
        .mcp_servers_for_agent(&agent_id)
        .into_iter()
        .map(|server| crate::app::prompt::McpMentionEntry::new(server.name, server.detail))
        .collect();
    let agents: Vec<crate::config::subagents::ResolvedRoleSpec> = state
        .openclaw
        .agents
        .iter()
        .map(|agent| crate::config::subagents::ResolvedRoleSpec {
            name: agent.id.clone(),
            base_role: crate::config::subagents::BaseRole::Explorer,
            is_builtin: false,
            is_project_scoped: false,
            description: format!(
                "{} · {}",
                agent.name,
                agent.model.as_deref().unwrap_or("OpenClaw agent")
            ),
            system_prompt_override: None,
            default_model: None,
            lock_model: false,
            capabilities: crate::config::subagents::RoleCapabilities::default(),
            nickname_candidates: Vec::new(),
        })
        .collect();

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.set_openclaw_mention_active(true);
        target
            .lx
            .set_openclaw_mention_catalog(skills, mcp_servers, agents);
    }
}

/// 将发送给 OpenClaw Gateway 的 `@[refer-skill|mcp|subagent](...)` 标记翻译为模型可读文本；
/// `@[refer-file|image|folder](...)` 保持原样，交由附件打包管线处理。
pub(crate) fn rewrite_openclaw_outgoing_mentions(
    raw: &str,
    skills: &[crate::openclaw::OpenClawSkillInfo],
) -> String {
    let refs = parse_references(raw);
    if refs.is_empty() {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    for reference in refs {
        let replacement = match reference.kind {
            ReferKind::Skill => Some(format_openclaw_skill_mention(&reference.path, skills)),
            ReferKind::Mcp => Some(format!("MCP server \"{}\"", reference.path)),
            ReferKind::Subagent => Some(format!("agent \"{}\"", reference.path)),
            ReferKind::File | ReferKind::Image | ReferKind::Folder => None,
        };
        if let Some(repl) = replacement {
            out.push_str(&raw[cursor..reference.range.start]);
            out.push_str(&repl);
            cursor = reference.range.end;
        }
    }
    out.push_str(&raw[cursor..]);
    out
}

fn format_openclaw_skill_mention(
    target: &str,
    skills: &[crate::openclaw::OpenClawSkillInfo],
) -> String {
    let matched_name = skills
        .iter()
        .find(|skill| skill.file_path.as_deref() == Some(target))
        .map(|skill| skill.name.as_str());
    let derived_name;
    let name = if let Some(found) = matched_name {
        found
    } else {
        let path = Path::new(target);
        let from_dir = path
            .file_name()
            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case("SKILL.md"))
            .then(|| path.parent().and_then(Path::file_name))
            .flatten()
            .and_then(|s| s.to_str());
        let from_stem = path.file_stem().and_then(|s| s.to_str());
        derived_name = from_dir.or(from_stem).unwrap_or(target).to_string();
        derived_name.as_str()
    };
    let has_path_sep = target.contains('/') || target.contains('\\');
    if !has_path_sep && target == name {
        format!("skill \"{name}\"")
    } else {
        format!("skill \"{name}\" ({target})")
    }
}

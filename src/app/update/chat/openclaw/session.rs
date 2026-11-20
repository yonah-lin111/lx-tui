//! OpenClaw 会话与消息生命周期管理（CRUD / Reset / Compact / Rewind / Fork / Model / Agent）。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, HistoryPanel, InputHintLevel,
    ModelCandidate, ModelPicker, ModelPickerStage, OpenClawAgentPanel, OpenClawMsgRef, PanelWindow,
    PlanSnapshotView, PlanStepView, RequestKey, RequestState, RewindAction, RewindPanel,
    RewindTarget, RewindTargetKind, SlashPanel, SnapshotState, ToolCallView, ToolStatus,
    format_openclaw_session_id, is_protected_main_session, openclaw_session_key,
};
use crate::app::toast::ToastKind;
use crate::chat::events::PartKind;
use crate::config::ai::ModelSelection;
use crate::db::chat::{MessageAttachmentKind, MessageAttachmentMeta};
use crate::openclaw::OpenClawHistoryPage;
use crate::tiling::PaneId;
use crate::ui::text;

use super::{
    clamp_openclaw_title, format_openclaw_model_label, resolved_agent_id, show_openclaw_toast,
    stop_openclaw_run,
};

/// `/agent`：打开 OpenClaw Agent 选择面板。
pub fn open_agent_picker(state: &mut AppState, pane: PaneId) -> bool {
    let entries = state.openclaw.agents.clone();
    let default_agent = state.openclaw.default_agent_id(&state.openclaw_config);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let current = if target.lx.openclaw.selected_agent.trim().is_empty() {
        default_agent
    } else {
        target.lx.openclaw.selected_agent.clone()
    };
    target.lx.slash = Some(SlashPanel::OpenClawAgent(Box::new(
        OpenClawAgentPanel::new(entries, &current),
    )));
    true
}

/// `/model`（Automation 模式）：打开 OpenClaw Gateway 配置模型列表。
pub fn open_openclaw_model_picker(state: &mut AppState, pane: PaneId) -> bool {
    let models = state.openclaw.models.clone();
    if models.is_empty() {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::OPENCLAW_MODEL_EMPTY,
        );
        return true;
    }
    let current_model_id = state.pane_anywhere(pane).and_then(|target| {
        let agent = resolved_agent_id(state, &target.lx);
        target.lx.openclaw.model_override.clone().or_else(|| {
            state
                .openclaw
                .agents
                .iter()
                .find(|a| a.id == agent)
                .and_then(|a| a.model.clone())
        })
    });
    let candidates: Vec<ModelCandidate> = models
        .into_iter()
        .map(|m| {
            let provider_name = m.provider.clone().unwrap_or_else(|| "OpenClaw".to_string());
            ModelCandidate {
                selection: ModelSelection {
                    provider: provider_name.clone(),
                    model: m.id.clone(),
                    variant: None,
                },
                provider_name,
                model_name: m.label,
            }
        })
        .collect();
    let current = current_model_id.as_deref().and_then(|id| {
        candidates
            .iter()
            .position(|candidate| candidate.selection.model == id)
    });
    let active = current.unwrap_or(0);
    let len = candidates.len();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = Some(SlashPanel::Model(Box::new(ModelPicker {
        stage: ModelPickerStage::Models,
        candidates,
        current,
        current_variant: None,
        window: PanelWindow::new(active),
        filter: String::new(),
        filtered: (0..len).collect(),
    })));
    true
}

/// Automation `/model` 选中提交：`sessions.patch { model }`，不写本地 `ai.json`。
pub fn finish_openclaw_model_selection(
    state: &mut AppState,
    pane: PaneId,
    selection: ModelSelection,
) -> bool {
    let session_key = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        target.lx.slash = None;
        target.lx.openclaw.model_override = Some(selection.model.clone());
        target
            .lx
            .chat
            .session_id
            .as_deref()
            .and_then(openclaw_session_key)
            .map(str::to_string)
    };
    if let Some(sk) = session_key {
        state.effects.push(Effect::OpenClawPatchSession {
            pane,
            session_key: sk,
            label: None,
            model: Some(selection.model),
        });
    }
    super::super::loading::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// `/resume`（Automation 模式）：打开全 Agent 会话列表面板并请求 `sessions.list`。
pub fn open_openclaw_history(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = Some(SlashPanel::History(Box::new(HistoryPanel {
        loading: true,
        ..Default::default()
    })));
    state.effects.push(Effect::OpenClawListSessions {
        pane,
        agent_id: None,
    });
    true
}

/// 从 OpenClaw session key（如 `agent:amy:dashboard:123` 或 `openclaw:agent:amy:...`）中提取 `<agent_id>`。
pub(crate) fn extract_agent_id_from_session_key(session_key: &str) -> Option<String> {
    let trimmed = session_key.trim();
    let key = trimmed
        .strip_prefix(crate::app::state::OPENCLAW_SESSION_PREFIX)
        .unwrap_or(trimmed);
    let rest = key.strip_prefix("agent:")?;
    let id = rest.split(':').next()?.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// `/new`（Automation 模式）：清空当前视图并请求 Gateway 创建新会话。
pub fn new_openclaw_session(state: &mut AppState, pane: PaneId) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.request.is_busy())
    {
        stop_openclaw_run(state, pane);
    }
    let agent_id = state
        .pane_anywhere(pane)
        .map(|p| resolved_agent_id(state, &p.lx))
        .unwrap_or_else(|| "main".to_string());
    let connected = state.openclaw.is_connected();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.reset_session_view();
    target.lx.openclaw.reset_session();
    target.lx.compact.reset();
    target.lx.clear_rewind();
    target.lx.ask = None;
    target.lx.approvals.clear();
    target.lx.slash = None;
    if connected {
        target.lx.openclaw.pending_create_session = true;
        state
            .effects
            .push(Effect::OpenClawCreateSession { pane, agent_id });
    }
    crate::app::update::clear_lx_selection_for(state, pane);
    super::super::loading::refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// `/rename`（Automation 模式）：`sessions.patch { key, label }`。
pub fn rename_openclaw_session(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    title: &str,
) -> bool {
    let key = openclaw_session_key(session_id)
        .unwrap_or(session_id)
        .to_string();
    state.effects.push(Effect::OpenClawPatchSession {
        pane,
        session_key: key,
        label: Some(title.to_string()),
        model: None,
    });
    for p in state.all_pane_ids() {
        crate::app::update::on_session_renamed(state, p, session_id, title);
    }
    true
}

/// 删除 OpenClaw 会话：严格保护 `main` / `*:main` 主会话并给出友好引导。
pub fn delete_openclaw_session(state: &mut AppState, pane: PaneId, session_id: &str) -> bool {
    let key = openclaw_session_key(session_id).unwrap_or(session_id);
    if is_protected_main_session(key) {
        show_openclaw_toast(
            state,
            pane,
            ToastKind::Warning,
            text::OPENCLAW_MAIN_SESSION_PROTECTED,
        );
        return true;
    }
    if state.pane_anywhere(pane).is_some_and(|p| {
        p.lx.chat.session_id.as_deref() == Some(session_id) && p.lx.chat.request.is_busy()
    }) {
        stop_openclaw_run(state, pane);
    }
    state.effects.push(Effect::OpenClawDeleteSession {
        pane,
        session_key: key.to_string(),
    });
    true
}

/// `/reset`：原地重置当前 OpenClaw 会话。
pub fn reset_openclaw_session(state: &mut AppState, pane: PaneId) -> bool {
    let Some((session_key, agent_id)) = state.pane_anywhere(pane).and_then(|target| {
        let sk = target
            .lx
            .chat
            .session_id
            .as_deref()
            .and_then(openclaw_session_key)
            .map(str::to_string)?;
        Some((sk, Some(resolved_agent_id(state, &target.lx))))
    }) else {
        show_openclaw_toast(state, pane, ToastKind::Warning, text::OPENCLAW_NO_SESSION);
        return true;
    };
    if state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.request.is_busy())
    {
        stop_openclaw_run(state, pane);
    }
    state.effects.push(Effect::OpenClawResetSession {
        pane,
        session_key,
        agent_id,
    });
    true
}

/// `/compact`：触发 OpenClaw `sessions.compact`。
pub fn compact_openclaw_session(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.request.is_busy() || target.lx.compact.is_running() {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_COMPACT_BUSY,
        );
        return true;
    }
    let Some(session_key) = target
        .lx
        .chat
        .session_id
        .as_deref()
        .and_then(openclaw_session_key)
        .map(str::to_string)
    else {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_COMPACT_NO_SESSION,
        );
        return true;
    };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target
            .lx
            .compact
            .start(format!("oc-compact-{session_key}"), crate::db::now_ms());
    }
    show_openclaw_toast(
        state,
        pane,
        ToastKind::Default,
        text::OPENCLAW_COMPACT_STARTED,
    );
    state
        .effects
        .push(Effect::OpenClawCompactSession { pane, session_key });
    true
}

/// `/rewind`（Automation 模式）：选中最后一条用户消息并打开 `RewindPanel`（仅对话回退）。
pub fn open_openclaw_rewind(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.request.is_busy() || target.lx.chat.loading_session {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_REWIND_SESSION_BUSY,
        );
        return true;
    }
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_REWIND_FAILED,
        );
        return true;
    };
    let Some(last_user) = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user" && !m.is_user_shell())
    else {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_REWIND_FAILED,
        );
        return true;
    };
    if !target.lx.openclaw.message_meta.contains_key(&last_user.id) {
        show_openclaw_toast(
            state,
            pane,
            ToastKind::Warning,
            text::OPENCLAW_REWIND_UNAVAILABLE,
        );
        return true;
    }
    let msg_id = last_user.id.clone();
    let user_text = last_user.text();
    let input_at_open = target.lx.input.clone();

    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let panel = RewindPanel::new(SnapshotState::KnownEmpty);
    target.lx.rewind.armed_at = None;
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id,
        user_message_id: msg_id.clone(),
        expected_revision: 0,
        pane,
        input_at_open,
        user_text,
        kind: RewindTargetKind::Turn,
    });
    target.lx.rewind.panel = Some(panel.clone());
    target.lx.rewind.center_target = Some(msg_id);
    target.lx.slash = Some(SlashPanel::Rewind(Box::new(panel)));
    true
}

/// 确认执行 Automation `/rewind`：调用 `sessions.rewind` 并记录回填草稿。
pub fn confirm_openclaw_rewind(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    if action == RewindAction::Cancel {
        return super::super::rewind::cancel_selection(state, pane);
    }
    let Some(session_key) = openclaw_session_key(&selected.session_id).map(str::to_string) else {
        return false;
    };
    let (entry_id, agent_id, is_earliest) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let first_user_id = target
            .lx
            .chat
            .messages
            .iter()
            .find(|m| m.role == "user" && !m.is_user_shell())
            .map(|m| m.id.as_str());
        let is_earliest = first_user_id == Some(selected.user_message_id.as_str());
        let entry_id = if is_earliest {
            String::new()
        } else {
            let Some(meta) = target
                .lx
                .openclaw
                .message_meta
                .get(&selected.user_message_id)
            else {
                show_openclaw_toast(
                    state,
                    pane,
                    ToastKind::Warning,
                    text::OPENCLAW_REWIND_UNAVAILABLE,
                );
                return true;
            };
            meta.entry_id.clone()
        };
        (
            entry_id,
            Some(resolved_agent_id(state, &target.lx)),
            is_earliest,
        )
    };

    if is_earliest {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.rewind.panel = None;
            target.lx.slash = None;
            if !is_protected_main_session(&session_key) {
                target.lx.openclaw.pending_delete_refill =
                    Some((session_key.clone(), selected.user_text.clone()));
            } else {
                target.lx.openclaw.pending_rewind_refill =
                    Some((session_key.clone(), selected.user_text.clone()));
            }
        }
        if !is_protected_main_session(&session_key) {
            state
                .effects
                .push(Effect::OpenClawDeleteSession { pane, session_key });
        } else {
            state.effects.push(Effect::OpenClawResetSession {
                pane,
                session_key,
                agent_id,
            });
        }
        return true;
    }

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.openclaw.pending_rewind_refill =
            Some((entry_id.clone(), selected.user_text.clone()));
        target.lx.rewind.panel = None;
        target.lx.slash = None;
    }
    state.effects.push(Effect::OpenClawRewindSession {
        pane,
        session_key,
        agent_id,
        entry_id,
        refill_text: selected.user_text.clone(),
    });
    true
}

/// 确认执行 Automation `/fork`：调用 `sessions.fork` 并在回执后切换新会话。
pub fn fork_openclaw_session(
    state: &mut AppState,
    pane: PaneId,
    before_message_id: Option<String>,
) -> bool {
    let Some((session_key, agent_id, entry_id, refill_text)) =
        state.pane_anywhere(pane).and_then(|target| {
            let sid = target.lx.chat.session_id.as_deref()?;
            let sk = openclaw_session_key(sid)?.to_string();
            let agent_id = Some(resolved_agent_id(state, &target.lx));
            let entry_id = match before_message_id.as_ref() {
                Some(mid) => target
                    .lx
                    .openclaw
                    .message_meta
                    .get(mid)
                    .map(|m| m.entry_id.clone())
                    .or_else(|| Some(mid.clone())),
                // OpenClaw 2026.9.3 `sessions.fork` 要求必填 `entryId`：全量分叉取最后一条消息节点。
                None => target.lx.chat.messages.iter().rev().find_map(|m| {
                    target
                        .lx
                        .openclaw
                        .message_meta
                        .get(&m.id)
                        .map(|meta| meta.entry_id.clone())
                        .or_else(|| (!m.id.is_empty()).then(|| m.id.clone()))
                }),
            };
            let refill = before_message_id.as_ref().and_then(|mid| {
                target
                    .lx
                    .chat
                    .messages
                    .iter()
                    .find(|m| &m.id == mid)
                    .map(|m| m.text())
            });
            Some((sk, agent_id, entry_id, refill))
        })
    else {
        return false;
    };

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.clear();
        target.lx.openclaw.pending_fork_refill = Some((session_key.clone(), refill_text.clone()));
    }
    state.effects.push(Effect::OpenClawForkSession {
        pane,
        session_key,
        agent_id,
        entry_id,
        refill_text,
    });
    true
}

/// 将 Gateway `chat.history` 分页投影为 `LxChat.messages` 与 `message_meta`，并恢复 `inFlightRun`。
pub fn on_openclaw_history_loaded(
    state: &mut AppState,
    pane: PaneId,
    page: &OpenClawHistoryPage,
) -> bool {
    let session_id = format_openclaw_session_id(&page.session_key);
    let session_row = state
        .openclaw
        .sessions
        .iter()
        .find(|s| s.key == page.session_key);
    let session_agent_id = session_row
        .and_then(|s| {
            s.agent_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        })
        .or_else(|| extract_agent_id_from_session_key(&page.session_key));
    let session_title = session_row
        .and_then(|s| {
            s.label
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            page.messages
                .iter()
                .find(|m| m.role == "user")
                .and_then(|m| clamp_openclaw_title(&m.text))
        })
        .or_else(|| {
            session_row.and_then(|s| s.derived_title.as_deref().and_then(clamp_openclaw_title))
        });

    let pane_agent_id = session_agent_id.clone().unwrap_or_else(|| {
        state
            .pane_anywhere(pane)
            .map(|p| resolved_agent_id(state, &p.lx))
            .unwrap_or_else(|| "main".to_string())
    });
    let agent_model = state
        .openclaw
        .agents
        .iter()
        .find(|a| a.id == pane_agent_id)
        .and_then(|a| a.model.clone());
    let pane_model_override = page.model.clone().or_else(|| {
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.openclaw.model_override.clone())
    });
    let fallback_model = pane_model_override.or(agent_model);
    let inferred_agent = crate::openclaw::infer_agent_from_session_key(&page.session_key);
    let msg_model_labels: Vec<Option<String>> = page
        .messages
        .iter()
        .map(|item| {
            if item.role == "user" {
                return None;
            }
            let msg_agent = item
                .agent_id
                .as_deref()
                .or(inferred_agent.as_deref())
                .unwrap_or(&pane_agent_id);
            let msg_model = item.model.as_deref().or(fallback_model.as_deref());
            format_openclaw_model_label(state, msg_agent, item.provider.as_deref(), msg_model)
        })
        .collect();
    let in_flight_agent = inferred_agent.as_deref().unwrap_or(&pane_agent_id);
    let in_flight_model_label =
        format_openclaw_model_label(state, in_flight_agent, None, fallback_model.as_deref());

    let mut agent_changed = false;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if let Some(agent_id) = session_agent_id
        && target.lx.openclaw.selected_agent != agent_id
    {
        target.lx.openclaw.selected_agent = agent_id;
        agent_changed = true;
    }
    target.lx.chat.loading_session = false;
    target.lx.chat.session_id = Some(session_id.clone());
    if let Some(title) = session_title {
        target.lx.chat.set_session_title(Some(title));
    }
    target.lx.openclaw.message_meta.clear();
    target.lx.chat.messages.clear();
    target.lx.chat.message_times.clear();
    target.lx.chat.plan = None;

    if let Some(ref m) = page.model {
        target.lx.openclaw.model_override = Some(m.clone());
    }
    target.lx.openclaw.context_tokens = page.context_tokens;
    target.lx.openclaw.context_window = page.context_window;
    target.lx.chat.context_tokens = page.context_tokens;

    let mut turn_index: i64 = 0;

    for (idx, item) in page.messages.iter().enumerate() {
        let sequence = i64::try_from(idx + 1).unwrap_or(1);
        if item.role == "user" && idx > 0 {
            turn_index = turn_index.saturating_add(1);
        }
        let msg_id = if item.id.is_empty() {
            format!("{session_id}-m-{}", idx + 1)
        } else {
            item.id.clone()
        };
        if let Some(entry_id) = item.entry_id.clone() {
            target.lx.openclaw.message_meta.insert(
                msg_id.clone(),
                OpenClawMsgRef {
                    entry_id,
                    seq: item.seq,
                },
            );
        }
        if let Some(ts) = item.timestamp_ms {
            target.lx.chat.set_message_time(&msg_id, ts);
        }

        let mut steps = Vec::new();
        if let Some(thinking) = item.thinking.as_deref()
            && !thinking.is_empty()
        {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            steps.push(AssistantStepView::Part {
                position: pos,
                part: ChatPartView {
                    kind: PartKind::Reasoning,
                    content: thinking.to_string(),
                    provider_metadata_json: None,
                    // 重载历史不含起止耗时，置空以避免拼出假 `0ms`
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: Some(item.timestamp_ms.unwrap_or(1)),
                },
            });
        }
        for tool in &item.tools {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            let args_json = tool.args_json.clone().unwrap_or_else(|| "{}".to_string());
            let mut call = ToolCallView::new(&tool.call_id, &tool.name, pos);
            let _ = call.accept_arguments(args_json);
            let status = if tool.is_error {
                ToolStatus::Failed
            } else {
                ToolStatus::Completed
            };
            call.settle(
                status,
                tool.is_error.then(|| {
                    tool.result_text
                        .clone()
                        .unwrap_or_else(|| "Tool failed".into())
                }),
            );
            call.result_json = tool.result_text.clone();
            call.model_output = tool.result_text.clone();
            steps.push(AssistantStepView::Tool {
                position: pos,
                call,
            });
        }
        if !item.text.is_empty() || steps.is_empty() {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            steps.push(AssistantStepView::Part {
                position: pos,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: item.text.clone(),
                    provider_metadata_json: None,
                    started_at_ms: item.timestamp_ms,
                    ended_at_ms: item.timestamp_ms,
                    completed_at_ms: Some(item.timestamp_ms.unwrap_or(1)),
                },
            });
        }

        let attachments = item
            .attachments
            .iter()
            .enumerate()
            .map(|(att_idx, att)| {
                let kind = if att.kind == "image" {
                    MessageAttachmentKind::Image
                } else {
                    MessageAttachmentKind::File
                };
                MessageAttachmentMeta {
                    id: format!("{msg_id}-att-{att_idx}"),
                    position: i64::try_from(att_idx).unwrap_or(0),
                    kind,
                    label: att.file_name.clone().unwrap_or_else(|| att.url.clone()),
                    marker_start: None,
                    marker_end: None,
                    source_path: Some(att.url.clone()),
                    mime: att.mime_type.clone(),
                    width: None,
                    height: None,
                }
            })
            .collect();

        let (input_tokens, output_tokens, cache_read_tokens, turn_output_tokens) = if item.role
            != "user"
            && let Some(u) = item.usage
        {
            let inp = i64::try_from(u.input_tokens).ok().filter(|&n| n > 0);
            let out = i64::try_from(u.output_tokens).ok().filter(|&n| n > 0);
            let cache = i64::try_from(u.cache_read_tokens).ok().filter(|&n| n > 0);
            (inp, out, cache, out)
        } else {
            (None, None, None, None)
        };
        let duration_ms = (item.role != "user")
            .then_some(item.duration_ms.filter(|&ms| ms > 0))
            .flatten();

        target.lx.chat.messages.push(ChatMessageView {
            sequence,
            id: msg_id,
            kind: "chat".into(),
            role: item.role.clone(),
            status: "complete".into(),
            turn_index,
            shell: None,
            steps,
            model_label: msg_model_labels.get(idx).cloned().flatten(),
            error_code: None,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            turn_output_tokens,
            decode_ms: None,
            duration_ms,
            reports: Vec::new(),
            attachments,
            turn_context: None,
        });
    }

    if let Some(in_flight) = &page.in_flight_run {
        let generation = target.lx.chat.generation_counter.wrapping_add(1).max(1);
        target.lx.chat.generation_counter = generation;
        let next_seq = target.lx.chat.messages.last().map_or(1, |m| m.sequence + 1);
        let assistant_id = format!("{session_id}-a-{generation}");
        let now_ms = crate::db::now_ms();
        let mut steps = Vec::new();
        if let Some(thinking) = in_flight.thinking.as_deref()
            && !thinking.is_empty()
        {
            steps.push(AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Reasoning,
                    content: thinking.to_string(),
                    provider_metadata_json: None,
                    started_at_ms: Some(now_ms),
                    ended_at_ms: Some(now_ms),
                    completed_at_ms: None,
                },
            });
        }
        if !in_flight.text.is_empty() {
            let pos = i64::try_from(steps.len()).unwrap_or(0);
            steps.push(AssistantStepView::Part {
                position: pos,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: in_flight.text.clone(),
                    provider_metadata_json: None,
                    started_at_ms: Some(now_ms),
                    ended_at_ms: Some(now_ms),
                    completed_at_ms: None,
                },
            });
        }
        target.lx.chat.messages.push(ChatMessageView {
            sequence: next_seq,
            id: assistant_id.clone(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: turn_index.saturating_add(1),
            shell: None,
            steps,
            model_label: in_flight_model_label,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
        target.lx.openclaw.active_run_id = Some(in_flight.run_id.clone());
        target.lx.openclaw.phase_status = in_flight.status.clone();
        if !in_flight.plan_steps.is_empty() {
            target.lx.chat.plan = Some(PlanSnapshotView {
                revision: 1,
                explanation: in_flight.plan_explanation.clone(),
                steps: in_flight
                    .plan_steps
                    .iter()
                    .map(|(s, st)| {
                        let view = match st.trim().to_ascii_lowercase().as_str() {
                            "completed" | "done" => PlanStepView::Completed,
                            "in_progress" | "running" | "active" => PlanStepView::InProgress,
                            _ => PlanStepView::Pending,
                        };
                        (s.clone(), view)
                    })
                    .collect(),
            });
        }
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: session_id,
                generation,
            },
            assistant_id,
        };
        target.lx.chat.status.streaming = true;
    } else {
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.status.streaming = false;
        target.lx.openclaw.active_run_id = None;
        target.lx.openclaw.phase_status = None;
    }

    target.lx.chat.follow_bottom = true;
    state.openclaw.unread_sessions.remove(&page.session_key);
    if agent_changed {
        super::sync_openclaw_mention_for_pane(state, pane);
    }
    crate::app::update::clear_lx_selection_for(state, pane);
    super::super::loading::refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

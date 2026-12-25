//! OpenClaw 会话与消息生命周期管理（CRUD / Reset / Compact / Rewind / Fork / Model / 分组 Agent）。

use std::collections::HashSet;

use crate::app::effects::Effect;
use crate::app::state::lx::OpenClawAgentPickerEntry;
use crate::app::state::{
    AppState, HistoryPanel, InputHintLevel, ModelCandidate, ModelPicker, ModelPickerStage,
    OpenClawAgentPanel, OpenClawResumeHostEntry, OpenClawResumeHostPanel, PanelWindow,
    RequestState, RewindAction, RewindPanel, RewindTarget, RewindTargetKind, SlashPanel,
    SnapshotState, is_protected_main_session, openclaw_session_key,
};
use crate::app::toast::ToastKind;
use crate::config::ai::ModelSelection;
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile};
use crate::openclaw::{OpenClawConnStatus, OpenClawDisconnectReason};
use crate::tiling::PaneId;
use crate::ui::text;

use super::{
    parse_openclaw_session_in_state, resolved_agent_id, resolved_gateway_id, show_openclaw_toast,
    stop_openclaw_run,
};

/// `/agent`：汇聚全部已连接主机的 Agent，按「本机优先，其次配置顺序」分组展示选择面板。
pub fn open_agent_picker(state: &mut AppState, pane: PaneId) -> bool {
    let ordered_gws = state.openclaw.ordered_gateway_ids(&state.openclaw_config);
    let profiles = state.openclaw_config.effective_gateways();
    let mut entries = Vec::new();
    for gw_id in ordered_gws {
        let Some(gw) = state.openclaw.gateway(&gw_id) else {
            continue;
        };
        if !gw.is_connected() || gw.agents.is_empty() {
            continue;
        }
        let profile = profiles.iter().find(|p| p.id == gw_id);
        let is_local =
            gw_id == LOCAL_GATEWAY_ID || profile.is_some_and(OpenClawGatewayProfile::is_loopback);
        let gateway_name = state
            .openclaw
            .gateway_name_for(&gw_id, &state.openclaw_config);
        for agent in &gw.agents {
            entries.push(OpenClawAgentPickerEntry {
                gateway_id: gw_id.clone(),
                gateway_name: gateway_name.clone(),
                is_local,
                agent: agent.clone(),
            });
        }
    }

    let Some(current_target) = state.pane_anywhere(pane).map(|target| {
        (
            resolved_gateway_id(state, &target.lx),
            resolved_agent_id(state, &target.lx),
        )
    }) else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = Some(SlashPanel::OpenClawAgent(Box::new(
        OpenClawAgentPanel::new(entries, Some(current_target)),
    )));
    true
}

/// `/model`（Automation 模式）：打开当前绑定主机的 OpenClaw Gateway 模型列表。
pub fn open_openclaw_model_picker(state: &mut AppState, pane: PaneId) -> bool {
    if super::super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let Some((gateway_id, agent, models, model_override)) =
        state.pane_anywhere(pane).map(|target| {
            let gw = resolved_gateway_id(state, &target.lx);
            let agent = resolved_agent_id(state, &target.lx);
            let models = state
                .openclaw
                .gateway(&gw)
                .map(|rt| rt.models.clone())
                .unwrap_or_default();
            (gw, agent, models, target.lx.openclaw.model_override.clone())
        })
    else {
        return false;
    };
    if models.is_empty() {
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::OPENCLAW_MODEL_EMPTY,
        );
        return true;
    }
    let current_model_id = model_override.or_else(|| {
        state
            .openclaw
            .gateway(&gateway_id)
            .and_then(|gw| gw.agents.iter().find(|a| a.id == agent))
            .and_then(|a| a.model.clone())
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
        favorites: Vec::new(),
        recent: Vec::new(),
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
    if super::super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let bound = state.pane_anywhere(pane).and_then(|target| {
        target
            .lx
            .chat
            .session_id
            .as_deref()
            .and_then(|sid| parse_openclaw_session_in_state(state, sid))
            .map(|(gw, sk)| (gw, sk.to_string()))
    });
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = None;
    target.lx.openclaw.model_override = Some(selection.model.clone());
    if let Some((gateway_id, session_key)) = bound {
        state.effects.push(Effect::OpenClawPatchSession {
            gateway_id,
            pane,
            session_key,
            label: None,
            model: Some(selection.model),
        });
    }
    super::super::loading::refresh_lx_status(state, pane);
    crate::app::update::workspace::mark_pane_layout_dirty(state, pane);
    true
}

/// `/resume`（Automation 模式）：先打开第一级 OpenClaw 主机选择面板（展示全部已启用主机与 IP:Port）。
pub fn open_openclaw_history(state: &mut AppState, pane: PaneId) -> bool {
    open_openclaw_resume_hosts(state, pane, None)
}

/// 打开 Automation `/resume` 第一级 OpenClaw 主机选择面板；
/// `highlight_gateway` 用于从第二级会话列表按 `Esc` 返回时恢复高亮到刚才查看的主机。
pub fn open_openclaw_resume_hosts(
    state: &mut AppState,
    pane: PaneId,
    highlight_gateway: Option<&str>,
) -> bool {
    let Some(current_gateway) = state
        .pane_anywhere(pane)
        .map(|p| resolved_gateway_id(state, &p.lx))
    else {
        return false;
    };
    let profiles = state.openclaw_config.effective_gateways();
    let ordered_gws = state.openclaw.ordered_gateway_ids(&state.openclaw_config);
    let mut entries = Vec::new();
    for gw_id in ordered_gws {
        let Some(profile) = profiles.iter().find(|p| p.id == gw_id && p.enabled) else {
            continue;
        };
        let name = state
            .openclaw
            .gateway_name_for(&profile.id, &state.openclaw_config);
        let address = profile.address_display();
        let (status_tag, connected) = match state.openclaw.status_for(&profile.id) {
            OpenClawConnStatus::Connected => (text::OPENCLAW_HOST_STATUS_CONNECTED, true),
            OpenClawConnStatus::Connecting => (text::OPENCLAW_HOST_STATUS_CONNECTING, false),
            OpenClawConnStatus::Reconnecting { .. } => {
                (text::OPENCLAW_HOST_STATUS_RECONNECTING, false)
            }
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::PairingRequired {
                ..
            }) => (text::OPENCLAW_HOST_STATUS_PAIRING, false),
            OpenClawConnStatus::Disconnected(_) => (text::OPENCLAW_HOST_STATUS_OFFLINE, false),
        };
        entries.push(OpenClawResumeHostEntry {
            gateway_id: profile.id.clone(),
            name,
            address,
            status_tag,
            connected,
        });
    }

    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.openclaw.pending_resume_gateways.clear();
    target.lx.slash = Some(SlashPanel::OpenClawResumeHost(Box::new(
        OpenClawResumeHostPanel::new(entries, Some(current_gateway), highlight_gateway),
    )));
    true
}

/// Automation `/resume` 第二级：按用户选中的单台 OpenClaw 主机拉取 `sessions.list` 并打开会话历史面板。
pub fn open_openclaw_history_for_gateway(
    state: &mut AppState,
    pane: PaneId,
    gateway_id: &str,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.openclaw.resume_gateway_id = Some(gateway_id.to_string());
    target.lx.openclaw.pending_resume_gateways = HashSet::from([gateway_id.to_string()]);
    target.lx.slash = Some(SlashPanel::History(Box::new(HistoryPanel {
        loading: true,
        ..Default::default()
    })));
    state.effects.push(Effect::OpenClawListSessions {
        gateway_id: gateway_id.to_string(),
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

/// `/new`（Automation 模式）：仅清空当前会话视图并保留当前绑定的 `(gateway, agent)`；
/// 不立即向 OpenClaw 创建远端对话，直到用户真正发送首条消息时再懒创建。
pub fn new_openclaw_session(state: &mut AppState, pane: PaneId) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.request.is_busy())
    {
        stop_openclaw_run(state, pane);
    }
    let Some(gateway_id) = state
        .pane_anywhere(pane)
        .map(|p| resolved_gateway_id(state, &p.lx))
    else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.reset_session_view();
    target.lx.openclaw.reset_session();
    target.lx.openclaw.selected_gateway = gateway_id;
    target.lx.chat.request = RequestState::Idle;
    target.lx.chat.status.streaming = false;
    target.lx.openclaw.active_run_id = None;
    target.lx.compact.reset();
    target.lx.clear_rewind();
    target.lx.clear_all_asks();
    target.lx.approvals.clear();
    target.lx.slash = None;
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
    let (gateway_id, key) = parse_openclaw_session_in_state(state, session_id)
        .map(|(gw, k)| (gw, k.to_string()))
        .unwrap_or_else(|| {
            let gw = state
                .pane_anywhere(pane)
                .map(|p| resolved_gateway_id(state, &p.lx))
                .unwrap_or_else(|| state.openclaw.default_gateway_id(&state.openclaw_config));
            (
                gw,
                openclaw_session_key(session_id)
                    .unwrap_or(session_id)
                    .to_string(),
            )
        });
    state.effects.push(Effect::OpenClawPatchSession {
        gateway_id,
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
    let (gateway_id, key) = parse_openclaw_session_in_state(state, session_id)
        .map(|(gw, k)| (gw, k.to_string()))
        .unwrap_or_else(|| {
            let gw = state
                .pane_anywhere(pane)
                .map(|p| resolved_gateway_id(state, &p.lx))
                .unwrap_or_else(|| state.openclaw.default_gateway_id(&state.openclaw_config));
            (
                gw,
                openclaw_session_key(session_id)
                    .unwrap_or(session_id)
                    .to_string(),
            )
        });
    if is_protected_main_session(&key) {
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
        gateway_id,
        pane,
        session_key: key,
    });
    true
}

/// `/reset`：原地重置当前 OpenClaw 会话。
pub fn reset_openclaw_session(state: &mut AppState, pane: PaneId) -> bool {
    if super::super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let Some((gateway_id, session_key, agent_id)) = state.pane_anywhere(pane).and_then(|target| {
        let sid = target.lx.chat.session_id.as_deref()?;
        let (gw, sk) = parse_openclaw_session_in_state(state, sid)?;
        Some((
            gw,
            sk.to_string(),
            Some(resolved_agent_id(state, &target.lx)),
        ))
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
        gateway_id,
        pane,
        session_key,
        agent_id,
    });
    true
}

/// `/compact`：触发 OpenClaw `sessions.compact`。
pub fn compact_openclaw_session(state: &mut AppState, pane: PaneId) -> bool {
    if super::super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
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
    let Some((gateway_id, session_key)) = target
        .lx
        .chat
        .session_id
        .as_deref()
        .and_then(|sid| parse_openclaw_session_in_state(state, sid))
        .map(|(gw, sk)| (gw, sk.to_string()))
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
    state.effects.push(Effect::OpenClawCompactSession {
        gateway_id,
        pane,
        session_key,
    });
    true
}

/// `/rewind`（Automation 模式）：选中最后一条用户消息并打开 `RewindPanel`（仅对话回退）。
pub fn open_openclaw_rewind(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.request.is_busy() || target.lx.chat.loading_session {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.rewind.armed_at = None;
        }
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_REWIND_SESSION_BUSY,
        );
        return false;
    }
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.rewind.armed_at = None;
        }
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_REWIND_FAILED,
        );
        return false;
    };
    let Some(last_user) = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user" && !m.is_user_shell())
    else {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.rewind.armed_at = None;
        }
        super::super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_REWIND_FAILED,
        );
        return false;
    };
    let first_user_id = target
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.role == "user" && !m.is_user_shell())
        .map(|m| m.id.as_str());
    let is_earliest_known =
        !target.lx.openclaw.history_has_more && first_user_id == Some(last_user.id.as_str());
    if !target.lx.openclaw.message_meta.contains_key(&last_user.id) && !is_earliest_known {
        if let Some(t) = state.pane_mut_anywhere(pane) {
            t.lx.rewind.armed_at = None;
        }
        show_openclaw_toast(
            state,
            pane,
            ToastKind::Warning,
            text::OPENCLAW_REWIND_UNAVAILABLE,
        );
        return false;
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
    let Some((gateway_id, session_key)) =
        parse_openclaw_session_in_state(state, &selected.session_id)
            .map(|(gw, sk)| (gw, sk.to_string()))
    else {
        return false;
    };
    let (entry_id, agent_id, is_earliest) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        let first_user_idx = target
            .lx
            .chat
            .messages
            .iter()
            .position(|m| m.role == "user" && !m.is_user_shell());
        let target_idx = target
            .lx
            .chat
            .messages
            .iter()
            .position(|m| m.id == selected.user_message_id);
        let is_earliest = !target.lx.openclaw.history_has_more
            && first_user_idx.is_some()
            && first_user_idx == target_idx;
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
            state.effects.push(Effect::OpenClawDeleteSession {
                gateway_id,
                pane,
                session_key,
            });
        } else {
            state.effects.push(Effect::OpenClawResetSession {
                gateway_id,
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
        gateway_id,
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
    if super::super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    let occupied = state.pane_anywhere(pane).is_some_and(|target| {
        target.lx.chat.request.is_busy() || target.lx.chat.has_running_shell()
    });
    if occupied {
        crate::app::update::chat::show_lx_hint(
            state,
            pane,
            crate::app::state::InputHintLevel::Warning,
            crate::ui::text::LX_FORK_BUSY,
        );
        return true;
    }
    let Some((gateway_id, session_key, agent_id, entry_id, refill_text)) =
        state.pane_anywhere(pane).and_then(|target| {
            let sid = target.lx.chat.session_id.as_deref()?;
            let (gw, sk) = parse_openclaw_session_in_state(state, sid)?;
            let sk = sk.to_string();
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
            Some((gw, sk, agent_id, entry_id, refill))
        })
    else {
        return false;
    };

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.openclaw.pending_fork_refill = Some((session_key.clone(), refill_text.clone()));
    }
    state.effects.push(Effect::OpenClawForkSession {
        gateway_id,
        pane,
        session_key,
        agent_id,
        entry_id,
        refill_text,
    });
    true
}

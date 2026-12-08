//! `lx` 页入口（Native / Hybrid / Automation / Web）、AI Web 站点与 OpenClaw 主机/Agent 切换。

use crate::app::state::AppState;
use crate::config::openclaw::LOCAL_GATEWAY_ID;
use crate::tiling::PaneId;

/// 切换 lx 页选中入口（仅鼠标点击触发）；跨任意入口切换均隔离旧模式会话并重置瞬态。
pub fn set_lx_entry(state: &mut AppState, id: PaneId, entry: crate::app::state::LxEntry) {
    if state.pane_anywhere(id).is_some_and(|pane| pane.lx.web_only)
        && entry != crate::app::state::LxEntry::AiWeb
    {
        return;
    }
    let crossing = state
        .pane_anywhere(id)
        .is_some_and(|pane| pane.lx.entry != entry);
    let was_hybrid = state
        .pane_anywhere(id)
        .is_some_and(|pane| pane.lx.entry.is_hybrid());
    let old_session = state
        .pane_anywhere(id)
        .and_then(|pane| pane.lx.chat.session_id.clone());
    let was_remote = state.pane_anywhere(id).is_some_and(|pane| {
        matches!(
            pane.lx.entry,
            crate::app::state::LxEntry::Automation | crate::app::state::LxEntry::AiWeb
        )
    });
    if crossing
        && state
            .pane_anywhere(id)
            .is_some_and(|pane| pane.lx.chat.request.is_busy())
    {
        let _ = super::super::chat::stop_stream(state, id);
    }

    let default_gw = state.openclaw.default_gateway_id(&state.openclaw_config);
    let configured_ids: Vec<String> = state
        .openclaw_config
        .effective_gateways()
        .into_iter()
        .map(|profile| profile.id)
        .collect();
    let target_gw = state
        .pane_anywhere(id)
        .map(|pane| {
            let gw = pane.lx.openclaw.selected_gateway.trim();
            if gw.is_empty()
                || !configured_ids.iter().any(|id| id.as_str() == gw)
                || (pane.lx.openclaw.selected_agent.trim().is_empty()
                    && pane.lx.chat.session_id.is_none()
                    && gw == LOCAL_GATEWAY_ID)
            {
                default_gw.clone()
            } else {
                gw.to_string()
            }
        })
        .unwrap_or_else(|| default_gw.clone());
    let default_agent = state
        .openclaw
        .default_agent_id_for(&target_gw, &state.openclaw_config);
    let openclaw_connected = state.openclaw.is_connected_for(&target_gw);
    let mut refresh_agent_catalog: Option<(String, String)> = None;

    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.lx.text_paste_cancel();
        pane.lx.paste_cancel();
        if crossing {
            pane.lx.slash = None;
            pane.lx.clear_all_asks();
            pane.lx.approvals.clear();
            pane.lx.chat.reset_session_view();
            pane.lx.pending_actions.clear();
            pane.lx.clear_agents();
            pane.lx.clear_external_agents();
            pane.lx.compact.reset();
            pane.lx.model_switch.reset();
            pane.lx.reset_session_sandbox_state();
            pane.lx.cwd_switch.reset();
            pane.lx.session_workspace_override = None;
            pane.lx.recap.reset();
            pane.lx.usage_cards.reset();
            pane.lx.clear_rewind();
            pane.lx.web_report = None;
            pane.lx.ai_web_edit_user_index = None;
            pane.lx.ai_web_edit_cloud_files.clear();
            pane.lx.ai_web_session_prompt_injected = None;
            pane.lx.openclaw.reset_session();
            pane.lx.chat.loading_session = false;
            if was_remote {
                pane.lx.chat.request = crate::app::state::RequestState::Idle;
                pane.lx.chat.status.streaming = false;
                pane.lx.openclaw.active_run_id = None;
            }
        }
        pane.lx.entry = entry;
        // 点击或切到任何一级入口（含重复点击 `Web`）均回到一级下划线态。
        pane.lx.ai_web_site_focus = false;
        if !entry.is_hybrid() {
            if pane.lx.mention_tab() == crate::app::prompt::MentionTab::External {
                pane.lx
                    .mention_force_tab(crate::app::prompt::MentionTab::Files);
            }
            if let Some(task) = pane.lx.task.as_mut()
                && task.tab == crate::app::state::TaskTab::External
            {
                task.select_tab(crate::app::state::TaskTab::Processes);
            }
        }
        match entry {
            crate::app::state::LxEntry::AiWeb => {
                pane.lx
                    .mention_force_tab(crate::app::prompt::MentionTab::Files);
                pane.lx.exit_shell_mode();
                pane.lx.refresh_refer_panel();
            }
            crate::app::state::LxEntry::Automation => {
                pane.lx.exit_shell_mode();
                pane.lx
                    .mention_force_tab(crate::app::prompt::MentionTab::Files);
                pane.lx.refresh_refer_panel();
                pane.lx.openclaw.selected_gateway = target_gw.clone();
                if pane.lx.openclaw.selected_agent.trim().is_empty() {
                    pane.lx.openclaw.selected_agent = default_agent;
                }
                if openclaw_connected {
                    refresh_agent_catalog =
                        Some((target_gw, pane.lx.openclaw.selected_agent.clone()));
                }
            }
            _ => {}
        }
    }
    if crossing
        && was_hybrid
        && let Some(session_id) = old_session
    {
        state
            .effects
            .push(crate::app::effects::Effect::CancelExternalAgents {
                pane: Some(id),
                session_id,
                agent_id: None,
            });
    }
    if entry == crate::app::state::LxEntry::Automation && state.openclaw_config.enabled {
        // 关闭 background_connect 时主机此前停在未初始化(NotConfigured)或休眠(Disabled)，
        // 切入 Automation 的首帧立即标记为 Connecting，避免在后台建连完成前闪现离线引导卡。
        let enabled_ids: Vec<String> = state
            .openclaw_config
            .effective_gateways()
            .into_iter()
            .filter(|p| p.enabled)
            .map(|p| p.id)
            .collect();
        for gw_id in enabled_ids {
            let parked = matches!(
                state.openclaw.status_for(&gw_id),
                crate::openclaw::OpenClawConnStatus::Disconnected(
                    crate::openclaw::OpenClawDisconnectReason::Disabled
                        | crate::openclaw::OpenClawDisconnectReason::NotConfigured
                )
            );
            if parked {
                state.openclaw.ensure_gateway(&gw_id).status =
                    crate::openclaw::OpenClawConnStatus::Connecting;
            }
        }
    }
    if let Some((gateway_id, agent_id)) = refresh_agent_catalog {
        state
            .effects
            .push(crate::app::effects::Effect::OpenClawRefreshMentionCatalog {
                gateway_id,
                agent_id: Some(agent_id),
            });
    }
    super::super::chat::openclaw::sync_openclaw_mention_for_pane(state, id);
    if crossing {
        super::super::selection::clear_lx_selection_for(state, id);
    }
    super::super::chat::refresh_lx_status(state, id);
    super::super::workspace::mark_pane_layout_dirty(state, id);
}

/// 原子切换 `Automation` 窗格绑定的 `(gateway_id, agent_id)`：安全停流、重置会话瞬态并刷新该主机目录。
pub fn set_openclaw_target(state: &mut AppState, pane: PaneId, gateway_id: &str, agent_id: &str) {
    let gw = gateway_id.trim();
    let gw = if gw.is_empty() {
        state.openclaw.default_gateway_id(&state.openclaw_config)
    } else {
        gw.to_string()
    };
    let agent = agent_id.trim().to_string();
    if agent.is_empty() {
        return;
    }
    let changed = state.pane_anywhere(pane).is_some_and(|p| {
        p.lx.openclaw.selected_gateway != gw || p.lx.openclaw.selected_agent != agent
    });
    if !changed {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        return;
    }
    if state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.request.is_busy())
    {
        let _ = super::super::chat::stop_stream(state, pane);
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.openclaw.selected_gateway = gw.clone();
        target.lx.openclaw.selected_agent = agent.clone();
        target.lx.slash = None;
        target.lx.chat.reset_session_view();
        target.lx.openclaw.reset_session();
        target.lx.chat.request = crate::app::state::RequestState::Idle;
        target.lx.chat.status.streaming = false;
        target.lx.openclaw.active_run_id = None;
        target.lx.compact.reset();
        target.lx.clear_rewind();
        target.lx.clear_all_asks();
        target.lx.approvals.clear();
    }
    if state.openclaw.is_connected_for(&gw) {
        state
            .effects
            .push(crate::app::effects::Effect::OpenClawRefreshMentionCatalog {
                gateway_id: gw,
                agent_id: Some(agent),
            });
    }
    super::super::chat::openclaw::sync_openclaw_mention_for_pane(state, pane);
    super::super::selection::clear_lx_selection_for(state, pane);
    super::super::chat::refresh_lx_status(state, pane);
    super::super::workspace::mark_pane_layout_dirty(state, pane);
}

/// 在当前绑定的主机内切换 `Automation` 选中的 OpenClaw Agent。
pub fn set_openclaw_agent(state: &mut AppState, pane: PaneId, agent_id: String) {
    let gw = state
        .pane_anywhere(pane)
        .map(|p| super::super::chat::openclaw::resolved_gateway_id(state, &p.lx))
        .unwrap_or_else(|| state.openclaw.default_gateway_id(&state.openclaw_config));
    set_openclaw_target(state, pane, &gw, &agent_id);
}

/// 切换 AI Web 目标站点；切换站点时停止在途流、清空跨站点残留会话与编辑态，并更新底部状态行。
pub fn set_ai_web_site(state: &mut AppState, id: PaneId, site: crate::app::state::AiWebSite) {
    let changed = state
        .pane_anywhere(id)
        .is_some_and(|pane| pane.lx.ai_web_site != site);
    if !changed {
        return;
    }
    if state
        .pane_anywhere(id)
        .is_some_and(|pane| pane.lx.chat.request.is_busy())
    {
        let _ = super::super::chat::stop_stream(state, id);
    }
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.lx.ai_web_site = site;
        pane.lx.chat.reset_session_view();
        pane.lx.pending_actions.clear();
        pane.lx.clear_agents();
        pane.lx.clear_external_agents();
        pane.lx.compact.reset();
        pane.lx.model_switch.reset();
        pane.lx.reset_session_sandbox_state();
        pane.lx.cwd_switch.reset();
        pane.lx.session_workspace_override = None;
        pane.lx.recap.reset();
        pane.lx.usage_cards.reset();
        pane.lx.clear_rewind();
        pane.lx.web_report = None;
        pane.lx.ai_web_edit_user_index = None;
        pane.lx.ai_web_edit_cloud_files.clear();
        pane.lx.ai_web_session_prompt_injected = None;
        pane.lx.chat.loading_session = false;
        pane.lx.slash = None;
    }
    super::super::selection::clear_lx_selection_for(state, id);
    super::super::chat::refresh_lx_status(state, id);
    super::super::workspace::mark_pane_layout_dirty(state, id);
}

/// 鼠标点击 Web 二级站点：始终收起残留 `/` 面板、切换目标站点，并仅在真首页态进入二级下划线焦点。
///
/// 首轮 `/rewind` 后处于“无消息但已绑定云端 session_id”的编辑态（`is_home() == false`），
/// 此时禁止进入二级焦点，避免键盘 `Tab`/`←`/`→` 无法切站而锁死焦点状态。
pub fn select_ai_web_site_from_click(
    state: &mut AppState,
    id: PaneId,
    site: crate::app::state::AiWebSite,
) {
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.lx.slash = None;
    }
    set_ai_web_site(state, id, site);
    if let Some(pane) = state.pane_mut_anywhere(id)
        && !pane.lx.web_only
        && pane.lx.entry == crate::app::state::LxEntry::AiWeb
        && pane.lx.is_home()
    {
        pane.lx.ai_web_site_focus = true;
    }
}

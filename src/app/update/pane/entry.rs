//! `lx` 页入口（Native / Hybrid / Automation / Web）、AI Web 站点与 OpenClaw Agent 切换。

use crate::app::state::AppState;
use crate::tiling::PaneId;

/// 切换 lx 页选中入口（仅鼠标点击触发）；跨任意入口切换均隔离旧模式会话并重置瞬态。
pub fn set_lx_entry(state: &mut AppState, id: PaneId, entry: crate::app::state::LxEntry) {
    let crossing = state
        .pane_anywhere(id)
        .is_some_and(|pane| pane.lx.entry != entry);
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
    let default_agent = state.openclaw.default_agent_id(&state.openclaw_config);
    let openclaw_connected = state.openclaw.is_connected();
    let mut refresh_agent_catalog: Option<String> = None;

    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.lx.text_paste_cancel();
        pane.lx.paste_cancel();
        if crossing {
            pane.lx.slash = None;
            pane.lx.ask = None;
            pane.lx.approvals.clear();
            pane.lx.chat.reset_session_view();
            pane.lx.clear_agents();
            pane.lx.compact.reset();
            pane.lx.model_switch.reset();
            pane.lx.reset_session_sandbox_state();
            pane.lx.recap.reset();
            pane.lx.clear_rewind();
            pane.lx.ai_web_edit_user_index = None;
            pane.lx.ai_web_edit_cloud_files.clear();
            pane.lx.openclaw.reset_session();
            pane.lx.chat.loading_session = false;
            if was_remote {
                pane.lx.chat.request = crate::app::state::RequestState::Idle;
                pane.lx.chat.status.streaming = false;
                pane.lx.openclaw.active_run_id = None;
            }
        }
        pane.lx.entry = entry;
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
                if pane.lx.openclaw.selected_agent.trim().is_empty() {
                    pane.lx.openclaw.selected_agent = default_agent;
                }
                if openclaw_connected {
                    refresh_agent_catalog = Some(pane.lx.openclaw.selected_agent.clone());
                }
            }
            _ => {}
        }
    }
    if let Some(agent_id) = refresh_agent_catalog {
        state
            .effects
            .push(crate::app::effects::Effect::OpenClawRefreshMentionCatalog {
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

/// 切换 `Automation` 模式下选中的 OpenClaw Agent，按需重置当前会话并刷新 `@` 引用目录。
pub fn set_openclaw_agent(state: &mut AppState, pane: PaneId, agent_id: String) {
    let trimmed = agent_id.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let changed = state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.openclaw.selected_agent != trimmed);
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
        target.lx.openclaw.selected_agent = trimmed.clone();
        target.lx.slash = None;
        target.lx.chat.reset_session_view();
        target.lx.openclaw.reset_session();
        target.lx.chat.request = crate::app::state::RequestState::Idle;
        target.lx.chat.status.streaming = false;
        target.lx.openclaw.active_run_id = None;
        target.lx.compact.reset();
        target.lx.clear_rewind();
        target.lx.ask = None;
        target.lx.approvals.clear();
    }
    if state.openclaw.is_connected() {
        state
            .effects
            .push(crate::app::effects::Effect::OpenClawRefreshMentionCatalog {
                agent_id: Some(trimmed),
            });
    }
    super::super::chat::openclaw::sync_openclaw_mention_for_pane(state, pane);
    super::super::selection::clear_lx_selection_for(state, pane);
    super::super::chat::refresh_lx_status(state, pane);
    super::super::workspace::mark_pane_layout_dirty(state, pane);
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
        pane.lx.clear_agents();
        pane.lx.compact.reset();
        pane.lx.model_switch.reset();
        pane.lx.reset_session_sandbox_state();
        pane.lx.recap.reset();
        pane.lx.clear_rewind();
        pane.lx.ai_web_edit_user_index = None;
        pane.lx.ai_web_edit_cloud_files.clear();
        pane.lx.chat.loading_session = false;
        pane.lx.slash = None;
    }
    super::super::selection::clear_lx_selection_for(state, id);
    super::super::chat::refresh_lx_status(state, id);
    super::super::workspace::mark_pane_layout_dirty(state, id);
}

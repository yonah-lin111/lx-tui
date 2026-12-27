//! `/fork` 应用层测试：节点顺序、过滤、忙拦截与效应边界。

use super::*;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, ForkPanel, SlashPanel,
};
use crate::app::update::chat::{apply_slash_enter, open_fork_panel};

fn user_message(id: &str, text: &str) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        sequence: 0,
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: text.into(),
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
    }
}

fn fork_panel(state: &AppState, pane: PaneId) -> &ForkPanel {
    match state.pane_anywhere(pane).and_then(|p| p.lx.slash.as_ref()) {
        Some(SlashPanel::Fork(panel)) => panel,
        other => panic!("fork panel missing: {other:?}"),
    }
}

#[test]
fn fork_panel_lists_full_session_then_user_messages_newest_first() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess".into());
        target.lx.chat.messages = vec![user_message("u1", "first"), user_message("u2", "second")];
        target.lx.chat.set_message_time("u1", 1_000);
        target.lx.chat.set_message_time("u2", 2_000);
    }
    assert!(open_fork_panel(&mut state, pane));
    let panel = fork_panel(&state, pane);
    assert!(panel.entries[0].is_full_session());
    assert_eq!(panel.entries[1].message_id.as_deref(), Some("u2"));
    assert_eq!(panel.entries[2].message_id.as_deref(), Some("u1"));
    assert_eq!(panel.entries[1].label, "second");
    assert_eq!(panel.entries[1].created_at_ms, Some(2_000));
    assert!(panel.now_ms > 0);
}

#[test]
fn fork_panel_excludes_subagent_report_messages() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess".into());
        let mut report_msg = user_message("u-report", "subagent report envelope");
        report_msg
            .reports
            .push(crate::chat::agent::SubagentReportView {
                agent_id: "agent-1".into(),
                nickname: None,
                title: "report".into(),
                role: crate::chat::agent::AgentRole::Explorer,
                status: "completed".into(),
                files_changed: 0,
                changed_paths: Vec::new(),
                duration_ms: None,
                body: "done".into(),
                output_truncated: false,
                delivered_at_ms: 1_000,
            });
        target.lx.chat.messages = vec![user_message("u1", "real message"), report_msg];
    }
    assert!(open_fork_panel(&mut state, pane));
    let panel = fork_panel(&state, pane);
    assert_eq!(panel.entries.len(), 2);
    assert!(panel.entries[0].is_full_session());
    assert_eq!(panel.entries[1].message_id.as_deref(), Some("u1"));
}

#[test]
fn fork_escape_closes_and_clears() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess".into());
        target.lx.chat.messages = vec![user_message("u1", "first")];
    }
    assert!(open_fork_panel(&mut state, pane));
    assert!(state.pane_anywhere(pane).unwrap().lx.slash.is_some());
    // 模拟按 Esc：关闭二级面板并整框清空
    crate::app::update::pane::apply_lx_input(&mut state, crate::app::actions::LxInput::Escape);
    let target = state.pane_anywhere(pane).unwrap();
    assert!(target.lx.slash.is_none(), "Esc 必须关闭 Fork 面板");
    assert!(target.lx.input.is_empty(), "Esc 必须清空输入框临时搜索词");
}

#[test]
fn fork_panel_filter_keeps_full_session() {
    let mut panel = ForkPanel {
        entries: vec![
            crate::app::state::ForkEntry {
                message_id: None,
                label: String::new(),
                created_at_ms: None,
            },
            crate::app::state::ForkEntry {
                message_id: Some("u2".into()),
                label: "deploy the release".into(),
                created_at_ms: Some(2_000),
            },
            crate::app::state::ForkEntry {
                message_id: Some("u1".into()),
                label: "write tests".into(),
                created_at_ms: Some(1_000),
            },
        ],
        window: Default::default(),
        filter: String::new(),
        filtered: vec![0, 1, 2],
        now_ms: 2_000 + 5 * 60_000,
    };
    panel.refilter("deploy");
    assert_eq!(panel.filtered, vec![0, 1], "Full session 恒在首位");
    assert_eq!(
        panel.active_entry().and_then(|e| e.message_id.clone()),
        Some("u2".into()),
        "有搜索词时默认高亮第一条匹配消息"
    );
    assert_eq!(panel.entries[1].time_label(panel.now_ms), "5m ago");
}

#[test]
fn fork_busy_blocks_panel_and_shows_hint() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess".into());
        target.lx.chat.messages = vec![user_message("u1", "first")];
        target.lx.chat.request = RequestState::Committing {
            generation: 1,
            draft: "in flight".into(),
            record_history: true,
        };
    }
    assert!(open_fork_panel(&mut state, pane));
    assert!(
        state.pane_anywhere(pane).unwrap().lx.slash.is_none(),
        "忙时不得打开面板"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.toast.as_ref())
            .map(|toast| toast.message.as_str()),
        Some(text::LX_FORK_BUSY)
    );
}

#[test]
fn fork_without_session_or_messages_blocks() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_fork_panel(&mut state, pane));
    assert!(state.pane_anywhere(pane).unwrap().lx.slash.is_none());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.toast.as_ref())
            .map(|toast| toast.message.as_str()),
        Some(text::LX_FORK_NOTHING)
    );

    state.pane_mut_anywhere(pane).unwrap().lx.toast = None;
    let target = state.pane_mut_anywhere(pane).unwrap();
    target.lx.chat.session_id = Some("sess".into());
    target.lx.chat.messages = vec![user_message("a1", "assistant only")];
    target.lx.chat.messages[0].role = "assistant".into();
    assert!(open_fork_panel(&mut state, pane));
    assert!(state.pane_anywhere(pane).unwrap().lx.slash.is_none());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.toast.as_ref())
            .map(|toast| toast.message.as_str()),
        Some(text::LX_FORK_NOTHING)
    );
}

#[test]
fn fork_enter_pushes_effect_with_boundary_and_clears_input() {
    let mut state = ready_state("/fork");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess".into());
        target.lx.chat.messages = vec![user_message("u1", "first"), user_message("u2", "second")];
    }
    assert!(open_fork_panel(&mut state, pane));
    if let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(SlashPanel::Fork(panel)) = target.lx.slash.as_mut()
    {
        panel.window.active = 1;
    }
    assert!(apply_slash_enter(&mut state, pane));
    let target = state.pane_anywhere(pane).unwrap();
    assert!(target.lx.input.is_empty());
    assert!(target.lx.slash.is_none());
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::ForkChatSession {
            before: Some(id),
            session_id,
            ..
        } if id == "u2" && session_id == "sess"
    )));
}

#[test]
fn fork_full_session_pushes_none_boundary() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess".into());
        target.lx.chat.messages = vec![user_message("u1", "first")];
    }
    assert!(open_fork_panel(&mut state, pane));
    assert!(apply_slash_enter(&mut state, pane));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::ForkChatSession { before: None, .. }
    )));
}

//! `drain_daemon_background_reports` 回归测试：确保直接由 `SubagentFinished` / `HybridAcp`
//! 触发 `drain_if_idle`（未经过 `Effect::DrainSubagentReports`）的自动续轮也会镜像到 `SessionCoordinator`。

use std::collections::HashMap;
use std::path::PathBuf;

use tokio::sync::mpsc;

use super::drain_daemon_background_reports;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, PaneView, RequestKey, RequestState,
};
use crate::chat::agent::{AgentRole, SubagentReportView};
use crate::chat::events::PartKind;
use crate::daemon::bus::EventFeed;
use crate::daemon::coordinator::SessionCoordinator;
use crate::db::service::Persistence;
use crate::event::chat::ChatStreams;

#[tokio::test]
async fn direct_drain_subagent_report_run_is_mirrored_to_coordinator_without_drain_effect() {
    let mut state = AppState::demo();
    let root_pane = state.active_tab().layout.focus();
    let sid = "sess-direct-subagent-report".to_string();

    if let Some(target) = state.pane_mut_anywhere(root_pane) {
        target.view = PaneView::Lx;
        target.lx.entry = crate::app::state::LxEntry::Hybrid;
        target.lx.sandbox_allow_all = true;
        target.lx.preview_enabled_override = Some(true);
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "anthropic".into(),
            model: "claude-sonnet".into(),
            variant: Some("high".into()),
        });
        target.lx.chat.session_id = Some(sid.clone());
        target.lx.chat.session_title = Some("Subagent Test".into());
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane: root_pane,
                session: sid.clone(),
                generation: 2,
            },
            assistant_id: "asst-2".into(),
        };
        target.lx.chat.messages.push(ChatMessageView {
            id: "user-report-1".into(),
            sequence: 2,
            kind: "chat".into(),
            role: "user".into(),
            status: "complete".into(),
            turn_index: 1,
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "<background-result kind=\"subagent\">ok</background-result>".into(),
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
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
            reports: vec![SubagentReportView {
                agent_id: "sub-1".into(),
                nickname: Some("Curie".into()),
                title: "Readonly check".into(),
                role: AgentRole::Explorer,
                status: "completed".into(),
                files_changed: 0,
                changed_paths: Vec::new(),
                duration_ms: Some(1200),
                body: "all good".into(),
                delivered_at_ms: 1000,
            }],
            attachments: Vec::new(),
        });
        target.lx.chat.messages.push(ChatMessageView {
            id: "asst-2".into(),
            sequence: 3,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: 1,
            shell: None,
            steps: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
            reports: Vec::new(),
            attachments: Vec::new(),
        });
    }
    // 关键前置条件：模拟 `finish_subagent_with_billing` / `handle_acp_event` 已直接调用
    // `drain_if_idle`，因此 `state.effects` 里没有 `Effect::DrainSubagentReports`。
    assert!(state.effects.is_empty());

    let bus = EventFeed::with_capacity(64);
    let (mut sub, _) = bus.subscribe(1, "test");
    let coordinator = SessionCoordinator::new(PathBuf::from("/tmp/lx-test.db"), bus);
    let mut streams = ChatStreams::default();
    let mut persistence = Persistence::without_database();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let mut session_panes = HashMap::from([(sid.clone(), root_pane)]);
    let mut steer_rxs = HashMap::new();

    drain_daemon_background_reports(
        &mut state,
        &mut streams,
        &mut persistence,
        &ev_tx,
        &coordinator,
        &mut session_panes,
        &mut steer_rxs,
        root_pane,
    );

    assert!(
        coordinator.has_active_run(&sid),
        "直接 drain_if_idle 触发的自动续轮必须登记进 SessionCoordinator"
    );
    assert!(steer_rxs.contains_key(&sid));

    let frame = tokio::time::timeout(std::time::Duration::from_millis(200), sub.recv())
        .await
        .expect("sse frame arrives")
        .expect("some frame");
    assert!(
        frame.contains(&sid) && frame.contains("asst-2") && frame.contains("Curie"),
        "必须向 SSE 客户端广播带 subagent_report_json 的 SessionExecutionStarted，实际帧：{frame}"
    );
    let snapshot = coordinator
        .session_snapshot(&sid)
        .live
        .expect("active session snapshot");
    assert_eq!(
        snapshot.model.as_ref().map(|m| m.model.as_str()),
        Some("claude-sonnet")
    );
}

//! 会话加载（`load_chat_session_into_pane`）严格静默回归测试。

use super::trusted_service;
use crate::app::effects::Effect;
use crate::chat::agent::AgentRole;
use crate::db::chat::{ChatPart, ModelSnapshot, ReportPayload, TurnOutcome, Usage};

#[test]
fn load_chat_session_into_pane_with_pending_reports_never_triggers_drain() {
    let (mut service, mut state, cwd, _) = trusted_service("silent-load-pending-reports");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };

    let parent_session = {
        let db = service.db.as_ref().expect("db");
        let parent = db
            .begin_turn(&cwd, None, "parent question", &model)
            .expect("begin parent");
        db.finish(
            &cwd,
            &parent.assistant_message_id,
            &[ChatPart {
                position: 0,
                kind: "text".into(),
                content: "parent answer".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish parent");

        let child = db
            .begin_subagent_turn(
                &cwd,
                &parent.session_id,
                AgentRole::Explorer,
                "explore",
                "inspect repo",
                &model,
                None,
            )
            .expect("begin subagent");
        let payload = ReportPayload {
            title: "explore".into(),
            body: "stale pending report".into(),
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: Some(250),
        };
        db.finish_subagent_turn(
            &cwd,
            &child.agent_id,
            &child.child_assistant_id,
            &[ChatPart {
                position: 0,
                kind: "text".into(),
                content: "child done".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
            Some(&payload),
        )
        .expect("finish subagent");

        assert_eq!(
            db.pending_reports(&cwd, &parent.session_id)
                .expect("pending")
                .len(),
            1
        );
        parent.session_id
    };

    let pane = state.active_tab().layout.focus();
    state.effects.clear();
    assert!(service.load_chat_session_into_pane(&mut state, pane, &cwd, &parent_session));
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DrainSubagentReports { .. })),
        "加载含未投递报告的历史会话必须严格静默，绝不入队 DrainSubagentReports: {:?}",
        state.effects
    );

    // 经由 `/resume` 效应泵路径加载同样不得入队 DrainSubagentReports。
    state.effects.clear();
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &parent_session
    ));
    service.pump(&mut state);
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DrainSubagentReports { .. })),
        "/resume 加载含未投递报告的历史会话同样不得入队 DrainSubagentReports: {:?}",
        state.effects
    );
}

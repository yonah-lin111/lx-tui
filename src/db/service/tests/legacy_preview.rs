//! D11 / T2.0 回归测试：移除 Preview Tab 与 `preview` 工具后，
//! 旧数据库中的 `agent_preview_item`（pending / submitted / cancelled）与历史对话记录
//! 仍可安全加载、回放、分叉与撤回，不弹页、不自动唤醒、不复制专属表、不授权实施。

use super::trusted_service;
use crate::app::state::RightTab;
use crate::db::chat::{
    ChatPart, ModelSnapshot, ToolCallResult, ToolTerminalStatus, TurnOutcome, Usage,
};

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    }
}

fn text_part(position: i64, content: &str) -> ChatPart {
    ChatPart {
        position,
        kind: "text".into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

#[test]
fn legacy_preview_rows_load_silently_without_wakeup_and_preserve_history() {
    let (service, mut state, cwd, db_path) = trusted_service("legacy-preview-load");
    let m = model();

    let (session_id, user2_id) = {
        let db = service.db.as_ref().expect("db");
        let t1 = db
            .begin_turn(&cwd, None, "design the feature", &m)
            .expect("turn 1");
        let ticket = db
            .begin_tool_call(
                &cwd,
                &t1.session_id,
                &t1.assistant_message_id,
                "call-legacy-prev-1",
                "preview",
                r#"{"format":"grill_me","title":"Scope","questions":[{"id":"Q1","title":"Scope","body":"B","recommended":"R"}]}"#,
            )
            .expect("legacy preview tool call");
        db.mark_tool_running(&cwd, &ticket).expect("mark running");
        db.finish_tool_call(
            &cwd,
            &ticket,
            &ToolCallResult {
                status: ToolTerminalStatus::Completed,
                result_json: Some(
                    r#"{"tool":"preview","format":"grill_me","round_index":1,"question_count":1}"#
                        .into(),
                ),
                error_text: None,
                model_output: Some("Preview round 1 published".into()),
            },
        )
        .expect("finish legacy preview tool");
        db.finish(
            &cwd,
            &t1.assistant_message_id,
            &[text_part(1, "Published round 1")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish turn 1");

        let t2 = db
            .begin_turn(
                &cwd,
                Some(&t1.session_id),
                "<preview-result round=\"1\">\n- Q1: R\n</preview-result>",
                &m,
            )
            .expect("turn 2");
        db.finish(
            &cwd,
            &t2.assistant_message_id,
            &[text_part(0, "Recorded Q1 answer")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish turn 2");
        (t1.session_id, t2.user_message_id)
    };

    // 通过原始 SQL 写入三种历史遗留状态（pending / submitted / cancelled）的 `agent_preview_item` 行，
    // 模拟从旧版本 lx 升级上来的真实数据库。
    {
        let conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
        for (idx, (call_id, status)) in [
            ("call-legacy-prev-1", "submitted"),
            ("call-legacy-prev-2", "pending"),
            ("call-legacy-prev-3", "cancelled"),
        ]
        .into_iter()
        .enumerate()
        {
            conn.execute(
                "INSERT INTO agent_preview_item \
                 (session_id, call_id, round_index, format, title, payload_json, status, created_at_ms) \
                 VALUES (?1, ?2, ?3, 'grill_me', 'Legacy', '{}', ?4, 1000)",
                rusqlite::params![session_id, call_id, (idx + 1) as i64, status],
            )
            .expect("insert legacy preview row");
        }
    }

    let pane = state.active_tab().layout.focus();
    state.right_tab = RightTab::Prompt;
    state.effects.clear();
    assert!(service.load_chat_session_into_pane(&mut state, pane, &cwd, &session_id));

    // 加载后：保留全部历史消息、不切右栏、不产生自动唤醒或执行效应。
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.messages.len(), 4);
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert!(
        !state.effects.iter().any(|e| matches!(
            e,
            crate::app::effects::Effect::BeginChatTurn { .. }
                | crate::app::effects::Effect::StartChatStream { .. }
                | crate::app::effects::Effect::DrainSubagentReports { .. }
        )),
        "旧 agent_preview_item 不得触发任何自动唤醒或发轮副作用: {:?}",
        state.effects
    );

    // Fork：在第二轮（旧答案）之前分叉，不应带入第二轮答案，且不复制 `agent_preview_item`。
    let db = service.db.as_ref().expect("db");
    let forked_before = db
        .fork_chat_session(&cwd, &session_id, Some(&user2_id))
        .expect("fork before answer");
    let before_msgs = db
        .load_chat_session(&cwd, &forked_before.session_id)
        .expect("load before msgs")
        .expect("before session exists");
    assert_eq!(
        before_msgs.len(),
        2,
        "before 答案分叉只应包含第一轮问答，不含第二轮旧答案"
    );

    // 全量 Fork：保留已有普通消息和工具历史，但绝不复制 `agent_preview_item`。
    let forked_full = db
        .fork_chat_session(&cwd, &session_id, None)
        .expect("fork full");
    let full_msgs = db
        .load_chat_session(&cwd, &forked_full.session_id)
        .expect("load full msgs")
        .expect("full session exists");
    assert_eq!(full_msgs.len(), 4);

    let conn = rusqlite::Connection::open(&db_path).expect("raw sqlite check");
    let copied_before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM agent_preview_item WHERE session_id = ?1",
            rusqlite::params![forked_before.session_id],
            |r| r.get(0),
        )
        .expect("count before");
    let copied_full: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM agent_preview_item WHERE session_id = ?1",
            rusqlite::params![forked_full.session_id],
            |r| r.get(0),
        )
        .expect("count full");
    assert_eq!(copied_before, 0, "分叉不得复制 agent_preview_item");
    assert_eq!(copied_full, 0, "全量分叉不得复制 agent_preview_item");
}

#[test]
fn legacy_preview_tool_is_removed_from_all_surfaces_and_lx_grill_uses_ask() {
    assert!(
        !crate::chat::tools::available_tools()
            .iter()
            .any(|spec| spec.name == "preview"),
        "preview tool must not be registered"
    );
    for surface in [
        crate::chat::agent::ToolSurface::Main,
        crate::chat::agent::ToolSurface::HybridMain,
        crate::chat::agent::ToolSurface::ExecMain,
        crate::chat::agent::ToolSurface::Explorer,
        crate::chat::agent::ToolSurface::Executor,
        crate::chat::agent::ToolSurface::ExecutorCoordinator,
        crate::chat::agent::ToolSurface::Monitor,
        crate::chat::agent::ToolSurface::Btw,
    ] {
        assert!(
            !surface.names().contains(&"preview"),
            "{surface:?} must not expose preview"
        );
    }
    let grill = crate::skills::builtin_skill_body("lx-grill").expect("lx-grill skill");
    assert!(grill.contains("ask"), "lx-grill must instruct using ask");
    assert!(
        !grill.contains("grill_me") && !grill.contains("Preview panel"),
        "lx-grill must not reference removed preview tool or Preview panel"
    );
    assert!(
        grill.contains("not as permission to implement")
            || grill.contains("scope answers as implementation approval"),
        "lx-grill must distinguish scope answers from implementation approval"
    );
}

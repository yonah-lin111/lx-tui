//! `ask_async` 答案注入与消解的事件层测试。

use super::*;
use crate::app::state::lx::chat::PendingAsyncAnswer;
use crate::chat::tools::ask::{AskAnswers, AskOption, AskQuestion, AskSubmission};
use crate::db::Database;

fn question(id: &str) -> AskQuestion {
    AskQuestion {
        id: id.into(),
        header: id.into(),
        question: format!("{id}?"),
        multi_select: false,
        options: vec![AskOption {
            label: "A".into(),
            description: "first".into(),
            preview: None,
        }],
    }
}

fn answers() -> AskSubmission {
    let mut answers = AskAnswers::new();
    answers.insert("layout".into(), vec!["A".into()]);
    AskSubmission::from_answers(answers)
}

fn models_with() -> crate::app::state::ModelsSnapshot {
    let mut settings = crate::config::ai::AiSettings::empty();
    settings.enabled_providers = vec!["p".into()];
    settings.providers.insert(
        "p".into(),
        crate::config::ai::ProviderConfig {
            id: "p".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "http://127.0.0.1:1/v1".into(),
            },
            models: std::iter::once((
                "m".into(),
                crate::config::ai::ModelConfig {
                    id: "m".into(),
                    name: "M".into(),
                    transport: None,
                    limit: None,
                    modalities: None,
                    variants: std::collections::BTreeMap::new(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    crate::app::state::ModelsSnapshot { settings }
}

fn busy_state() -> (AppState, PaneId) {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    state.models = models_with();
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.chat.session_id = Some("sess-async".into());
    target.lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: "sess-async".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    };
    (state, pane)
}

#[test]
fn answer_injection_wraps_structured_question_card() {
    let text = format_answer_injection("call-1", &[question("layout")], &answers());
    assert!(text.starts_with("<user_answer call_id=\"call-1\">"));
    assert!(text.ends_with("</user_answer>"));
    assert!(text.contains("\"tool\":\"ask\""));
    assert!(text.contains("\"layout\""));
}

#[test]
fn busy_answer_queues_pending_and_take_resolves_after_consumption() {
    let (mut state, pane) = busy_state();
    let mut streams = super::super::ChatStreams::default();
    let persistence = crate::db::service::Persistence::without_database();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                RequestKey {
                    pane,
                    session: "sess-async".into(),
                    generation: 1,
                },
                "call-async".into(),
                vec![question("layout")],
            ))
            .expect("push async");
    }
    assert!(answer(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        "call-async",
        &[question("layout")],
        &answers(),
    ));
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.chat.pending_async_answers.len(), 1);
        assert_eq!(target.lx.async_asks.len(), 1, "投递前保留待答");
    }
    let inputs = take_pending_for_loop(&mut state, pane);
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].text.contains("<user_answer"));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.chat.pending_async_answers.is_empty(),
        "消费后清空 pending"
    );
    assert!(target.lx.async_asks.is_empty(), "消费后才移除待答");
}

#[test]
fn idle_answer_opens_synthetic_turn_without_touching_input_draft() {
    let mut state = AppState::demo_lx();
    state.models = models_with();
    let dir = std::env::temp_dir().join(format!(
        "lx-ask-async-idle-{}-{}",
        std::process::id(),
        crate::db::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let db = Database::open(&dir.join("test.db")).expect("db");
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let committed = db.begin_turn(&dir, None, "hello", &model).expect("begin");
    db.finish(
        &dir,
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish");
    let persistence = crate::db::service::Persistence::with_database(db);
    state.workspaces[0].cwd = Some(dir.clone());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(committed.session_id.clone());
        target.lx.chat.request = RequestState::Idle;
        target.lx.input = "kept draft".into();
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        });
        target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                RequestKey {
                    pane,
                    session: committed.session_id.clone(),
                    generation: 1,
                },
                "call-async".into(),
                vec![question("layout")],
            ))
            .expect("push");
    }
    let mut streams = super::super::ChatStreams::default();
    assert!(answer(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        "call-async",
        &[question("layout")],
        &answers(),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, "kept draft", "不覆盖用户草稿");
    assert!(target.lx.async_asks.is_empty(), "投递成功后移除待答");
    assert!(
        target.lx.chat.messages.iter().any(|m| m.role == "user"
            && m.steps.iter().any(|s| matches!(
                s,
                crate::app::state::AssistantStepView::Part { part, .. }
                    if part.content.contains("<user_answer call_id=\"call-async\">")
            ))),
        "答案作为结构化 user 消息注入"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn failed_delivery_keeps_pending_question() {
    let (mut state, pane) = busy_state();
    let mut streams = super::super::ChatStreams::default();
    let persistence = crate::db::service::Persistence::without_database();
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.chat.session_id = None;
    target
        .lx
        .push_async_ask(crate::app::state::AskState::new_async(
            RequestKey {
                pane,
                session: "sess-async".into(),
                generation: 1,
            },
            "call-async".into(),
            vec![question("layout")],
        ))
        .expect("push");
    assert!(!answer(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        "call-async",
        &[question("layout")],
        &answers(),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.async_asks.len(), 1, "投递失败保留待答");
    assert!(target.lx.chat.pending_async_answers.is_empty());
    assert!(target.lx.toast.is_some(), "失败给出窗格内提示");
}

#[test]
fn dismiss_removes_async_question_and_marks_card_answered_state() {
    let (mut state, pane) = busy_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                RequestKey {
                    pane,
                    session: "sess-async".into(),
                    generation: 1,
                },
                "call-async".into(),
                vec![question("layout")],
            ))
            .expect("push");
    }
    assert!(dismiss(&mut state, pane, "call-async"));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .async_asks
            .is_empty()
    );
}

#[test]
fn pending_reminder_appears_only_when_async_questions_exist() {
    let (mut state, pane) = busy_state();
    assert!(pending_reminder(&state, pane).is_none());
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target
        .lx
        .push_async_ask(crate::app::state::AskState::new_async(
            RequestKey {
                pane,
                session: "sess-async".into(),
                generation: 1,
            },
            "call-async".into(),
            vec![question("layout")],
        ))
        .expect("push");
    let reminder = pending_reminder(&state, pane).expect("reminder");
    assert!(reminder.contains("Pending async question: 1"));
    assert!(reminder.contains("Continue working"));
    // PendingAsyncAnswer 类型可被消费（保证公共 API 可用）。
    let _ = PendingAsyncAnswer {
        call_id: "c".into(),
        text: "t".into(),
        submission: AskSubmission::default(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
    };
}

#[test]
fn rapid_second_async_answer_during_busy_turn_persists_as_separate_async_answer_message() {
    let dir = std::env::temp_dir().join(format!(
        "lx-ask-async-rapid-two-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db = crate::db::Database::open(&dir.join("lx.db")).expect("db");
    db.trust_workspace(&dir, "ws").expect("trust");
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(&dir, None, "hello", &model)
        .expect("begin turn");
    db.finish(
        &dir,
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish");
    let persistence = crate::db::service::Persistence::with_database(db);

    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(dir.clone());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(committed.session_id.clone());
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        });
        for cid in ["call-1", "call-2"] {
            target
                .lx
                .push_async_ask(crate::app::state::AskState::new_async(
                    RequestKey {
                        pane,
                        session: committed.session_id.clone(),
                        generation: 1,
                    },
                    cid.into(),
                    vec![question(cid)],
                ))
                .expect("push");
        }
    }
    let mut streams = super::super::ChatStreams::default();

    // 第 1 条在 Idle 提交：立即起新轮并落库第 1 条 `◆ Async answer`。
    assert!(answer(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        "call-1",
        &[question("call-1")],
        &answers(),
    ));
    let (active_key, first_asst_id) =
        match &state.pane_anywhere(pane).expect("pane").lx.chat.request {
            RequestState::Streaming { key, assistant_id } => (key.clone(), assistant_id.clone()),
            other => panic!("expected Streaming after first answer, got {other:?}"),
        };
    streams
        .db_workspaces
        .insert(active_key.clone(), dir.clone());
    streams.frozen.insert(
        committed.session_id.clone(),
        crate::app::state::FrozenModel {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
            transport: "openai".into(),
            base_url: "https://api.example.invalid".into(),
            api_key: "key".into(),
            context_limit: Some(10_000),
            output_limit: Some(1_000),
            variant_params: None,
            idle_timeout_ms: 1_000,
            supports_image_input: false,
        },
    );

    // 第 2 条紧接着在 Streaming 忙期提交：入队 pending_async_answers，在步边界经 steer 落库成独立段。
    assert!(answer(
        &mut state,
        &mut streams,
        &persistence,
        pane,
        "call-2",
        &[question("call-2")],
        &answers(),
    ));
    let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
    assert!(super::super::steer::deliver_with_stats(
        &mut state,
        &mut streams,
        &persistence,
        active_key,
        crate::db::chat::Usage::default(),
        crate::chat::agent_loop::TurnThroughput::default(),
        reply_tx,
    ));
    let delivered = reply_rx.try_recv().expect("reply").expect("ok inputs");
    assert_eq!(delivered.len(), 1);
    assert!(delivered[0].text.contains("call-2"));

    let target = state.pane_anywhere(pane).expect("pane");
    let async_answer_msgs: Vec<_> = target
        .lx
        .chat
        .messages
        .iter()
        .filter(|m| m.is_async_answer())
        .collect();
    assert_eq!(
        async_answer_msgs.len(),
        2,
        "连续快速回答两条异步问题，消息列表必须完整展示两条 ◆ Async answer"
    );
    assert!(async_answer_msgs[0].text().contains("call-1"));
    assert!(async_answer_msgs[1].text().contains("call-2"));
    let second_asst_id = match &target.lx.chat.request {
        RequestState::Streaming { assistant_id, .. } => assistant_id.clone(),
        other => panic!("expected Streaming with new assistant_id, got {other:?}"),
    };
    assert_ne!(
        second_asst_id, first_asst_id,
        "第二条异步答案必须切换到新的 assistant_id 以触发 Daemon TurnSegmentStarted 广播"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compact_clears_pending_async_asks_and_revert_restores_them() {
    let (mut state, pane) = busy_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                RequestKey {
                    pane,
                    session: "sess-async".into(),
                    generation: 1,
                },
                "call-c1".into(),
                vec![question("layout")],
            ))
            .expect("push 1");
        target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                RequestKey {
                    pane,
                    session: "sess-async".into(),
                    generation: 1,
                },
                "call-c2".into(),
                vec![question("theme")],
            ))
            .expect("push 2");
        assert!(target.lx.promote_next_async_ask());
    }

    let cp = crate::db::chat::CompactCheckpoint {
        id: "cp-1".into(),
        sequence: 10,
        operation_id: "op-cp-1".into(),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence: 9,
        summary_text: "summary".into(),
        model_label: "M".into(),
        state: crate::db::chat::COMPACT_ACTIVE.into(),
        kind: crate::db::chat::CompactKind::Compact,
        created_at_ms: 1_000,
    };
    assert!(crate::app::update::on_compact_finished(
        &mut state,
        pane,
        "sess-async",
        Some(vec![cp]),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.ask.is_none(), "压缩后清空已展开的异步面板");
    assert!(target.lx.async_asks.is_empty(), "压缩后清空待答异步队列");
    let dismissed: Vec<&str> = state
        .effects
        .iter()
        .filter_map(|eff| match eff {
            crate::app::effects::Effect::DismissAsyncAsk { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(dismissed, vec!["call-c1", "call-c2"]);

    // 撤销该压缩检查点后（模拟真实 DB 回填传 `reverted_checkpoint = None` + 新检查点列表），
    // 仍能按此前生效检查点 ID 恢复当初被清空的未答异步提问并通知 Daemon 重入队。
    state.effects.clear();
    let mut reverted_cp = crate::db::chat::CompactCheckpoint {
        id: "cp-1".into(),
        sequence: 10,
        operation_id: "op-cp-1".into(),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence: 9,
        summary_text: "summary".into(),
        model_label: "M".into(),
        state: crate::db::chat::COMPACT_REVERTED.into(),
        kind: crate::db::chat::CompactKind::Compact,
        created_at_ms: 1_000,
    };
    reverted_cp.state = crate::db::chat::COMPACT_REVERTED.into();
    assert!(crate::app::update::on_compact_reverted(
        &mut state,
        pane,
        "sess-async",
        None,
        Some(vec![reverted_cp]),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    let restored_ids: Vec<&str> = target
        .lx
        .async_asks
        .iter()
        .map(|a| a.call_id.as_str())
        .collect();
    assert_eq!(restored_ids, vec!["call-c1", "call-c2"]);
    let requeued: Vec<&str> = state
        .effects
        .iter()
        .filter_map(|eff| match eff {
            crate::app::effects::Effect::RequeueAsyncAsk { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(requeued, vec!["call-c1", "call-c2"]);
}

#[test]
fn rewind_async_answer_requeues_original_question_without_filling_input_and_rewind_ask_turn_dismisses_pending()
 {
    let dir = std::env::temp_dir().join(format!(
        "lx-ask-async-rewind-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db = crate::db::Database::open(&dir.join("lx.db")).expect("db");
    db.trust_workspace(&dir, "ws").expect("trust");
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };

    // Turn 1: 助手发出 `ask_async` 工具调用（call-rw-1）。
    let t1 = db.begin_turn(&dir, None, "start", &model).expect("t1");
    let args_json = serde_json::json!({
        "questions": [{
            "id": "layout",
            "header": "Layout",
            "question": "Choose layout?",
            "options": [
                { "label": "Two columns", "description": "left and right" },
                { "label": "Stacked", "description": "top down" }
            ]
        }]
    })
    .to_string();
    let result_json = crate::chat::tools::to_result_json(
        &crate::chat::tools::ask::async_accepted_result(&[question("layout")], "call-rw-1"),
    )
    .expect("result json");
    let ticket = db
        .begin_tool_call(
            &dir,
            &t1.session_id,
            &t1.assistant_message_id,
            "call-rw-1",
            crate::chat::tools::ask::ASK_ASYNC_TOOL,
            &args_json,
        )
        .expect("begin tool");
    db.mark_tool_running(&dir, &ticket).expect("mark running");
    db.finish_tool_call(
        &dir,
        &ticket,
        &crate::db::chat::ToolCallResult {
            status: crate::db::chat::ToolTerminalStatus::Completed,
            result_json: Some(result_json),
            error_text: None,
            model_output: None,
        },
    )
    .expect("finish tool");
    db.finish(
        &dir,
        &t1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish t1");

    let persistence = crate::db::service::Persistence::with_database(db);
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(dir.clone());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(t1.session_id.clone());
        target.lx.chat.request = RequestState::Idle;
        target.lx.input = "keep my draft".into();
        target.lx.rewind.executing = Some(crate::app::state::RewindExecution {
            operation_id: "op-1".into(),
            action: crate::app::state::RewindAction::DeleteOnly,
            target: crate::app::state::RewindTarget {
                session_id: t1.session_id.clone(),
                user_message_id: "msg-ans".into(),
                expected_revision: 1,
                pane,
                input_at_open: "keep my draft".into(),
                user_text: String::new(),
                kind: crate::app::state::RewindTargetKind::Turn,
            },
        });
    }

    // 1. 撤销 `◆ Async answer`（此时 DB 已删掉回答轮，只剩 Turn 1）：
    //    不得把 `<user_answer>` 回填进输入框，且必须重建原题放回待答队列并推 `RequeueAsyncAsk`。
    let answer_envelope = format_answer_injection("call-rw-1", &[question("layout")], &answers());
    crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &t1.session_id,
        &dir,
        "op-1",
        crate::event::chat::rewind::RewindOutcome::Succeeded {
            action: crate::app::state::RewindAction::DeleteOnly,
            restored_files: 0,
            already_restored: false,
            user_text: answer_envelope,
            deleted: true,
            session_deleted: false,
        },
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.input, "keep my draft",
        "撤销 ◆ Async answer 不得把原始 XML 回填进输入框"
    );
    assert_eq!(target.lx.async_asks.len(), 1, "原异步题应重新回到待答队列");
    assert_eq!(target.lx.async_asks[0].call_id, "call-rw-1");
    assert!(
        state.effects.iter().any(|eff| matches!(
            eff,
            crate::app::effects::Effect::RequeueAsyncAsk { call_id, .. } if call_id == "call-rw-1"
        )),
        "应通知 Daemon 重入队被撤销的异步提问"
    );

    // 2. 仅回滚代码（deleted=false）不得影响待答队列。
    state.effects.clear();
    crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &t1.session_id,
        &dir,
        "op-code-only",
        crate::event::chat::rewind::RewindOutcome::Succeeded {
            action: crate::app::state::RewindAction::RevertOnly,
            restored_files: 1,
            already_restored: false,
            user_text: "start".into(),
            deleted: false,
            session_deleted: false,
        },
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.async_asks.len(),
        1,
        "CodeOnly 不得清除待答异步提问"
    );

    // 3. 删空会话（撤销含 ask_async 的轮次）必须同步清空本地待答并通知 Daemon Dismiss。
    state.effects.clear();
    crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &t1.session_id,
        &dir,
        "op-del-session",
        crate::event::chat::rewind::RewindOutcome::Succeeded {
            action: crate::app::state::RewindAction::DeleteOnly,
            restored_files: 0,
            already_restored: false,
            user_text: "start".into(),
            deleted: true,
            session_deleted: true,
        },
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .async_asks
            .is_empty(),
        "撤销含 ask_async 的轮次必须清空待答队列"
    );
    assert!(
        state.effects.iter().any(|eff| matches!(
            eff,
            crate::app::effects::Effect::DismissAsyncAsk { call_id, .. } if call_id == "call-rw-1"
        )),
        "应通知 Daemon 移除被撤销轮次的异步等待"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compact_command_clears_async_asks_immediately_while_compacting() {
    let mut state = AppState::demo_lx();
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/tmp/lx-compact-start-clear"));
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-compact".into());
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        });
        target
            .lx
            .push_async_ask(crate::app::state::AskState::new_async(
                RequestKey {
                    pane,
                    session: "sess-compact".into(),
                    generation: 1,
                },
                "call-during-compact".into(),
                vec![question("layout")],
            ))
            .expect("push");
    }

    assert!(crate::app::update::compact_command(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.compact.is_running(), "压缩已进入进行态");
    assert!(
        target.lx.async_asks.is_empty(),
        "压缩过程中就必须立即移除待答异步提问"
    );
    assert!(
        state.effects.iter().any(|eff| matches!(
            eff,
            crate::app::effects::Effect::DismissAsyncAsk { call_id, .. }
                if call_id == "call-during-compact"
        )),
        "压缩启动时应立即通知 Daemon 移除待答异步提问"
    );
}

#[test]
fn async_answer_rewind_notice_and_panel_use_dedicated_descriptions() {
    let n_no_files = crate::ui::text::rewind_notice("async_answer_revert_and_delete", 0, false);
    assert_eq!(
        n_no_files,
        "Async answer undone; question reopened (no file changes)."
    );
    let n_files = crate::ui::text::rewind_notice("async_answer_revert_and_delete", 2, false);
    assert_eq!(
        n_files,
        "Async answer undone; question reopened and restored 2 files."
    );
    let n_del_only = crate::ui::text::rewind_notice("async_answer_delete_only", 0, false);
    assert_eq!(
        n_del_only,
        "Async answer undone; question reopened (files kept)."
    );
    let n_already = crate::ui::text::rewind_notice("async_answer_revert_and_delete", 0, true);
    assert_eq!(
        n_already,
        "Async answer undone; question reopened (files were restored earlier)."
    );
    let panel = crate::app::state::RewindPanel::for_async_answer(
        crate::app::state::SnapshotState::KnownEmpty,
    );
    assert!(panel.async_answer);
}

#[test]
fn execute_rewind_on_async_answer_turn_commits_in_sqlite_and_projects_async_notice_kind() {
    let dir = std::env::temp_dir().join(format!(
        "lx-ask-async-sqlite-rewind-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let db = crate::db::Database::open(&dir.join("lx.db")).expect("db");
    db.trust_workspace(&dir, "ws").expect("trust");
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };

    let t1 = db.begin_turn(&dir, None, "start", &model).expect("t1");
    db.finish(
        &dir,
        &t1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish t1");

    let answer_envelope = format_answer_injection("call-sq-1", &[question("layout")], &answers());
    let t2 = db
        .begin_report_batch_with_ids(
            &dir,
            &t1.session_id,
            &answer_envelope,
            "[]",
            &[],
            &[],
            &model,
        )
        .expect("t2");
    db.finish(
        &dir,
        &t2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish t2");
    let rev = db.session_revision(&t1.session_id).expect("rev");

    let req = crate::app::effects::RewindRequest {
        pane: PaneId::alloc(),
        workspace: dir.clone(),
        session_id: t1.session_id.clone(),
        target_user_message_id: t2.user_message_id.clone(),
        expected_revision: u64::try_from(rev).expect("u64"),
        action: crate::app::state::RewindAction::RevertAndDelete,
        operation_id: "op-sqlite-async-rewind".into(),
        input_at_open: String::new(),
        user_text: answer_envelope,
    };
    let outcome = crate::event::chat::rewind::execute_rewind(&db, &dir, &req);
    assert!(
        matches!(
            outcome,
            crate::event::chat::rewind::RewindOutcome::Succeeded { deleted: true, .. }
        ),
        "撤销 ◆ Async answer 必须成功落库，不得触发 SQLite CHECK 约束错误: {outcome:?}"
    );
    let notices = db.load_notices(&dir, &t1.session_id).expect("load notices");
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, "async_answer_revert_and_delete");
    assert_eq!(
        crate::ui::text::rewind_notice(
            &notices[0].kind,
            notices[0].restored_file_count as usize,
            notices[0].files_already_restored,
        ),
        "Async answer undone; question reopened (no file changes)."
    );

    let _ = std::fs::remove_dir_all(&dir);
}

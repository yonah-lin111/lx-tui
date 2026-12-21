//! `ask_async` 答案注入与消解的事件层测试。

use super::*;
use crate::app::state::lx::chat::PendingAsyncAnswer;
use crate::chat::tools::ask::{AskOption, AskQuestion};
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

fn answers() -> AskAnswers {
    let mut answers = AskAnswers::new();
    answers.insert("layout".into(), vec!["A".into()]);
    answers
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
        answers: AskAnswers::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
    };
}

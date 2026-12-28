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

#[test]
fn b01_reconcile_after_settled_preserves_reading_position_and_two_panes() {
    use crate::app::effects::LoadChatIntent;
    use crate::app::state::{CardSection, PaneView, RequestKey, RequestState};
    use crate::app::update::{on_daemon_client_event, resolve_lx_history};
    use crate::daemon::{DaemonClientEvent, DaemonEvent, EventEnvelope};
    use ratatui::layout::{Direction, Rect};

    let (mut service, mut state, cwd, _) = trusted_service("b01-reconcile-scroll");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };

    let (session_id, first_assistant_id, last_assistant_id, final_revision) = {
        let db = service.db.as_ref().expect("db");
        let mut sid = None;
        let mut first_a = String::new();
        let mut last_a = String::new();
        for idx in 0..4 {
            let committed = db
                .begin_turn(
                    &cwd,
                    sid.as_deref(),
                    &format!("Question {idx}\nline A\nline B\nline C"),
                    &model,
                )
                .expect("begin turn");
            sid = Some(committed.session_id.clone());
            if idx == 0 {
                first_a = committed.assistant_message_id.clone();
            }
            last_a = committed.assistant_message_id.clone();
            db.finish(
                &cwd,
                &committed.assistant_message_id,
                &[ChatPart {
                    position: 0,
                    kind: "text".into(),
                    content: format!(
                        "Answer {idx}\n{}\nend {idx}",
                        (0..8)
                            .map(|l| format!("body line {idx}-{l}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                }],
                &TurnOutcome::Complete {
                    stop_reason: Some("complete".into()),
                },
                Usage {
                    input: Some(1000),
                    output: Some(200),
                    ..Usage::default()
                },
            )
            .expect("finish turn");
        }
        let session_id = sid.expect("session");
        let rev = db.session_revision(&session_id).expect("rev");
        (session_id, first_a, last_a, rev)
    };

    // 两个窗格同时打开同一会话：pane_read 离底阅读，pane_follow 保持跟底（B-01 / B-02 / B-05）。
    let pane_read = state.active_tab().layout.focus();
    let pane_follow = state
        .active_tab_mut()
        .split_pane(pane_read, Direction::Horizontal)
        .expect("split pane");
    for pane in [pane_read, pane_follow] {
        state.pane_mut_anywhere(pane).expect("pane").view = PaneView::Lx;
        assert!(service.load_chat_session_into_pane(&mut state, pane, &cwd, &session_id));
    }

    let area = Rect::new(0, 0, 70, 14);
    let mut cache = crate::ui::RenderCache::default();
    let rects = vec![(pane_read, area), (pane_follow, area)];
    resolve_lx_history(&mut state, &rects, &mut cache);

    // pane_read 向上滚动离开底部，并展开一条工具卡片槽位；同时模拟正在接收最后一条流式消息。
    {
        let p = state.pane_mut_anywhere(pane_read).expect("pane_read");
        p.lx.chat.follow_bottom = false;
        p.lx.chat.history_scroll = 3;
        p.lx.chat.detail_expanded.push((
            first_assistant_id.clone(),
            "call-1".into(),
            CardSection::Body,
            true,
        ));
        p.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane: pane_read,
                session: session_id.clone(),
                generation: p.lx.chat.generation_counter,
            },
            assistant_id: last_assistant_id.clone(),
        };
    }
    {
        let p = state.pane_mut_anywhere(pane_follow).expect("pane_follow");
        p.lx.chat.follow_bottom = true;
        p.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane: pane_follow,
                session: session_id.clone(),
                generation: p.lx.chat.generation_counter,
            },
            assistant_id: last_assistant_id.clone(),
        };
    }
    resolve_lx_history(&mut state, &rects, &mut cache);
    let scroll_before = state
        .pane_anywhere(pane_read)
        .expect("pane_read")
        .lx
        .chat
        .history_scroll;

    state.effects.clear();
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 10,
            timestamp_ms: 5000,
            event: DaemonEvent::SessionExecutionSettled {
                session_id: session_id.clone(),
                generation: 1,
                assistant_message_id: last_assistant_id,
                status: "complete".into(),
                stop_reason: Some("complete".into()),
                error_code: None,
                input_tokens: Some(1000),
                output_tokens: Some(200),
                cache_read_tokens: None,
                duration_ms: Some(300),
                cost_usd: None,
                revision: final_revision,
            },
        }]),
    ));
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::LoadChatSession {
                pane,
                intent: LoadChatIntent::Reconcile { .. },
                ..
            } if *pane == pane_read
        )),
        "结算后应对离底窗格入队 Reconcile 意图加载"
    );

    // 真正消费 DB 加载效应并重建渲染快照。
    service.pump(&mut state);
    resolve_lx_history(&mut state, &rects, &mut cache);

    let read_chat = &state.pane_anywhere(pane_read).expect("pane_read").lx.chat;
    assert!(
        !read_chat.follow_bottom,
        "B-01: 离底窗格在完整对账后必须保持离底"
    );
    assert_eq!(
        read_chat.history_scroll, scroll_before,
        "B-01: 离底窗格的阅读行不得被对账跳到底部"
    );
    assert!(
        read_chat.detail_is_expanded(&first_assistant_id, "call-1"),
        "B-01/B-05: 静默对账不得清空已展开的卡片"
    );

    let follow_chat = &state
        .pane_anywhere(pane_follow)
        .expect("pane_follow")
        .lx
        .chat;
    assert!(
        follow_chat.follow_bottom,
        "B-02/B-05: 原本跟底的另一窗格必须继续跟底"
    );
}

#[test]
fn b12_stale_reconcile_never_overwrites_mode_sandbox_or_dispatches_effects() {
    use crate::app::effects::LoadChatIntent;
    use crate::app::state::QueuedSubmission;
    use crate::chat::work_mode::WorkMode;

    let (service, mut state, cwd, _) = trusted_service("b12-stale-reconcile");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let session_id = {
        let db = service.db.as_ref().expect("db");
        let t = db.begin_turn(&cwd, None, "hello", &model).expect("begin");
        db.finish(
            &cwd,
            &t.assistant_message_id,
            &[ChatPart {
                position: 0,
                kind: "text".into(),
                content: "world".into(),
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
        .expect("finish");
        t.session_id
    };

    let pane = state.active_tab().layout.focus();
    assert!(service.load_chat_session_into_pane(&mut state, pane, &cwd, &session_id));
    let old_gen = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .generation_counter;

    // 模拟期间用户开启了新代次并切换了工作模式/保留了草稿与队列。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.generation_counter = old_gen.wrapping_add(1);
        target.lx.work_mode = WorkMode::Plan;
        target.lx.input = "keep my draft".into();
        target.lx.chat.queue.push(QueuedSubmission::Chat {
            draft: "queued item".into(),
        });
    }
    state.effects.clear();

    // 过期代次的 Reconcile 必须立即返回 false，且不修改 work_mode、草稿、队列或派发效应。
    let applied = service.load_chat_session_into_pane_with_intent(
        &mut state,
        pane,
        &cwd,
        &session_id,
        &LoadChatIntent::Reconcile {
            expected_generation: old_gen,
            min_revision: None,
        },
    );
    assert!(!applied, "B-12: 过期代次的 Reconcile 必须被拒绝");
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Plan, "不得覆盖工作模式");
    assert_eq!(target.lx.input, "keep my draft", "不得清空草稿");
    assert_eq!(target.lx.chat.queue.len(), 1, "不得清空队列");
    assert!(
        state.effects.is_empty(),
        "B-12: 被拒绝的 Reconcile 不得派发任何派生效应: {:?}",
        state.effects
    );
}

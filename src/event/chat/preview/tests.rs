//! 单元测试；仅测试构建编译。
use tokio::sync::oneshot;

use crate::app::state::{AppState, PaneView, RequestKey};
use crate::chat::tools::preview::{
    FORMAT_GRILL_ME, GrillMeAnswer, GrillMeQuestion, GrillMeRoundPayload, PreviewPayload,
    PreviewSubmission,
};
use crate::db::preview::PreviewStatus;
use crate::db::service::Persistence;
use crate::event::chat::ChatStreams;

use super::*;

fn sample_payload() -> PreviewPayload {
    PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Round 1".to_string(),
        questions: vec![GrillMeQuestion {
            id: "Q1".to_string(),
            title: "Persist".to_string(),
            body: "SQLite?".to_string(),
            recommended: "Yes".to_string(),
            example: None,
            options: Vec::new(),
        }],
    })
}

#[test]
fn preview_request_returns_immediately_non_blocking_and_submit_locks_round() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    let key = RequestKey {
        pane: pane_id,
        session: "ses_1".to_string(),
        generation: 1,
    };
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_1".to_string());
        pane.lx.chat.request = crate::app::state::RequestState::Streaming {
            key: key.clone(),
            assistant_id: "asst_1".to_string(),
        };
    }
    let mut streams = ChatStreams::default();
    let persistence = Persistence::without_database();
    let (tx, mut rx) = oneshot::channel();

    assert!(request(
        &mut state,
        &mut streams,
        &persistence,
        key,
        "call-p1".to_string(),
        sample_payload(),
        tx,
    ));
    // 非阻塞：请求立刻收到 PreviewPublished 回执，主 Agent 无需阻塞等待。
    let published = rx.try_recv().expect("must return immediately").expect("ok");
    assert_eq!(published.round_index, 1);
    assert_eq!(published.question_count, 1);
    assert!(state.active_pane().unwrap().lx.preview.has_pending());

    let sub = PreviewSubmission {
        format: FORMAT_GRILL_ME.to_string(),
        round_index: 1,
        answers: vec![GrillMeAnswer {
            id: "Q1".to_string(),
            accepted_recommended: true,
            answer: "Yes".to_string(),
        }],
        notes: None,
    };
    // 忙态（Streaming）下提交必须拒绝且不锁库（P1-1）。
    assert!(submit(
        &mut state,
        &mut streams,
        &persistence,
        pane_id,
        "call-p1",
        sub.clone(),
    ));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].status,
        PreviewStatus::Pending
    );

    // 模型按非阻塞协议结束本轮（Idle）后，提交成功并永久锁定只读。
    state.active_pane_mut().unwrap().lx.chat.request = crate::app::state::RequestState::Idle;
    assert!(submit(
        &mut state,
        &mut streams,
        &persistence,
        pane_id,
        "call-p1",
        sub,
    ));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].status,
        PreviewStatus::Submitted
    );
}

#[test]
fn sync_active_pane_rehydrates_preview_rounds_when_reopening_session() {
    let db = crate::db::Database::open_in_memory().expect("in-memory db");
    let ws = std::path::Path::new("/tmp/lx-preview-sync-test");
    db.trust_workspace(ws, "preview-sync-ws")
        .expect("trust workspace");
    let model = crate::db::chat::ModelSnapshot {
        provider: "test".to_string(),
        model: "test-model".to_string(),
        variant: None,
    };
    let sid = db
        .begin_turn(ws, None, "reopen test", &model)
        .expect("begin turn")
        .session_id;
    let payload_json = serde_json::to_string(&sample_payload()).expect("json");
    db.insert_preview_pending(
        &sid,
        "call-reopen",
        FORMAT_GRILL_ME,
        "Round 1",
        &payload_json,
    )
    .expect("insert preview");
    let persistence = Persistence::with_database(db);

    // 模拟重启或重新打开该会话：pane 已绑定 session_id，但内存中 preview 尚未加载。
    let mut state = AppState::demo();
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some(sid.clone());
    }
    assert!(state.active_pane().unwrap().lx.preview.rounds.is_empty());

    // 即使右侧仍在默认 Prompt Tab，sync_active_pane 也必须立即从 SQLite 回填。
    assert!(sync_active_pane(&mut state, &persistence));
    let preview = &state.active_pane().unwrap().lx.preview;
    assert!(preview.loaded);
    assert_eq!(preview.rounds.len(), 1);
    assert!(preview.has_pending());

    // 幂等：再次调用不再重复加载。
    assert!(!sync_active_pane(&mut state, &persistence));

    // 切到未绑定会话的空 lx 窗格时，清空残留 Preview。
    state.active_pane_mut().unwrap().lx.chat.session_id = None;
    assert!(sync_active_pane(&mut state, &persistence));
    assert!(state.active_pane().unwrap().lx.preview.rounds.is_empty());
}

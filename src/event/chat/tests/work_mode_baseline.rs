//! T1.1 / T1.2 工作模式基线复现与首轮快照回归测试（R1、R2、S1、S2）。

use super::*;
use crate::app::actions::LxInput;
use crate::app::state::{LxEntry, RequestState};
use crate::chat::agent_loop::RequestBuildOutcome;
use crate::chat::work_mode::{RequestBuildArgs, WorkMode};
use crate::db::service::Persistence;

fn setup_fresh_lx_state(
    label: &str,
    entry: LxEntry,
) -> (Fixture, AppState, Persistence, crate::tiling::PaneId) {
    let fixture = Fixture::new(label);
    let db = fixture.database();
    let persistence = Persistence::with_database_at(db, fixture.db_path());
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = entry;
    (fixture, state, persistence, pane)
}

/// R1 / S1：新空会话经 Shift+Tab 或 `/plan` 首发进入 Plan 后，首轮 `start_stream` 写库返回的
/// `ModeSnapshot` 必须同步回窗格与 `ModelContext`，使首轮未调用 `enter_plan` 时直接 `request_build`
/// 不会因 epoch 0 vs DB epoch 1 失败。
#[tokio::test(flavor = "current_thread")]
async fn r1_s1_fresh_plan_first_turn_syncs_epoch_and_allows_direct_request_build() {
    for (entry, use_slash_plan) in [
        (LxEntry::Native, false),
        (LxEntry::Native, true),
        (LxEntry::Hybrid, false),
        (LxEntry::Hybrid, true),
    ] {
        let label = format!("r1-{entry:?}-{use_slash_plan}");
        let (fixture, mut state, mut persistence, pane) = setup_fresh_lx_state(&label, entry);
        let mut streams = ChatStreams::default();
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();

        if use_slash_plan {
            state
                .pane_mut_anywhere(pane)
                .expect("pane")
                .lx
                .replace_input("/plan analyze caching strategy");
            assert!(crate::app::update::try_send(&mut state, pane));
        } else {
            crate::app::update::apply_lx_input(&mut state, LxInput::PrevStep);
            state
                .pane_mut_anywhere(pane)
                .expect("pane")
                .lx
                .replace_input("analyze caching strategy");
            assert!(crate::app::update::try_send(&mut state, pane));
        }

        // 1. BeginChatTurn 落库并触发 on_turn_committed → StartChatStream。
        persistence.pump(&mut state);
        let (key, assistant_id) = {
            let p = state.pane_anywhere(pane).expect("pane");
            assert_eq!(p.lx.work_mode, WorkMode::Plan, "提交后窗格必须保持 Plan");
            match &p.lx.chat.request {
                RequestState::Streaming { key, assistant_id } => {
                    (key.clone(), assistant_id.clone())
                }
                other => panic!("expected Streaming, got {other:?}"),
            }
        };

        // 2. 启动首轮流：必须把首次写 Plan 递增后的 epoch 同步回窗格。
        let started = pump_chat_streams(&mut state, &mut streams, &ev_tx, &mut persistence);
        assert!(started, "start_stream 必须启动首轮流");
        let _ = streams.cancels.remove(&key);

        let db_wm = persistence
            .database()
            .expect("db")
            .session_work_mode(&key.session)
            .expect("db work_mode");
        let pane_after = state.pane_anywhere(pane).expect("pane");
        assert_eq!(db_wm.mode, WorkMode::Plan, "DB 首轮必须是 Plan");
        assert!(db_wm.epoch >= 1, "DB 首轮持久化 Plan 应递增 epoch");
        assert_eq!(pane_after.lx.work_mode, WorkMode::Plan, "窗格必须保持 Plan");
        assert_eq!(
            pane_after.lx.work_mode_epoch, db_wm.epoch,
            "S1: 首轮写库递增后的 epoch 必须同步回窗格，不能停留在 0"
        );
        assert!(!assistant_id.is_empty());

        // 3. 模型首轮直接调用 request_build(proposal=...)（中间无 enter_plan）：不得触发 RewindTargetChanged。
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        assert!(crate::event::chat::work_mode::handle_request_build(
            &mut state,
            &streams,
            &persistence,
            key.clone(),
            "call-r1".into(),
            RequestBuildArgs {
                title: "Caching plan".into(),
                proposal: Some("1. Add bounded LRU cache\n2. Add invalidation hooks".into()),
                files: Vec::new(),
            },
            reply_tx,
        ));
        let outcome = reply_rx.await.expect("reply").expect("host ok");
        assert!(
            matches!(outcome, RequestBuildOutcome::Submitted { .. }),
            "S1: 首轮直接 request_build 必须成功，实际: {outcome:?}"
        );
        let pending = persistence
            .database()
            .expect("db")
            .session_work_mode(&key.session)
            .expect("reload db wm")
            .pending_review;
        assert!(pending.is_some(), "DB 必须存在首轮创建的 pending_review");

        // 4. 结束首轮后重载会话，仍保持 Plan 与一致 epoch。
        state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .request = RequestState::Idle;
        assert!(persistence.load_chat_session_into_pane(
            &mut state,
            pane,
            fixture.workspace(),
            &key.session,
        ));
        let reloaded = state.pane_anywhere(pane).expect("pane");
        assert_eq!(reloaded.lx.work_mode, WorkMode::Plan);
        assert_eq!(reloaded.lx.work_mode_epoch, db_wm.epoch);
    }
}

/// S1（Daemon 风格初始 epoch=0 与发送前多次切换导致 epoch 漂移）：
/// 首轮 `start_stream` 写库后必须将返回的 `ModeSnapshot` 回写窗格，确保首轮直接提审不报 `RewindTargetChanged`。
#[tokio::test(flavor = "current_thread")]
async fn s1_fresh_plan_with_drifted_initial_epoch_syncs_before_request_build() {
    for initial_epoch in [0u64, 3u64] {
        let label = format!("s1-drift-{initial_epoch}");
        let (_fixture, mut state, mut persistence, pane) =
            setup_fresh_lx_state(&label, LxEntry::Native);
        let mut streams = ChatStreams::default();
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();

        {
            let target = state.pane_mut_anywhere(pane).expect("pane");
            target.lx.work_mode = WorkMode::Plan;
            target.lx.work_mode_epoch = initial_epoch;
            target.lx.replace_input("draft plan on turn 1");
        }
        assert!(crate::app::update::try_send(&mut state, pane));
        persistence.pump(&mut state);
        let key = match &state.pane_anywhere(pane).expect("pane").lx.chat.request {
            RequestState::Streaming { key, .. } => key.clone(),
            other => panic!("expected Streaming, got {other:?}"),
        };

        assert!(pump_chat_streams(
            &mut state,
            &mut streams,
            &ev_tx,
            &mut persistence
        ));
        let _ = streams.cancels.remove(&key);

        let db_wm = persistence
            .database()
            .expect("db")
            .session_work_mode(&key.session)
            .expect("db wm");
        assert_eq!(db_wm.mode, WorkMode::Plan);
        assert_eq!(db_wm.epoch, 1);
        assert_eq!(
            state.pane_anywhere(pane).expect("pane").lx.work_mode_epoch,
            db_wm.epoch,
            "首轮写库后窗格 epoch 必须对齐 DB epoch=1（初始内存 epoch={initial_epoch}）"
        );

        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        assert!(crate::event::chat::work_mode::handle_request_build(
            &mut state,
            &streams,
            &persistence,
            key.clone(),
            "call-s1".into(),
            RequestBuildArgs {
                title: "Turn 1 plan".into(),
                proposal: Some("Step 1: implement".into()),
                files: Vec::new(),
            },
            reply_tx,
        ));
        let outcome = reply_rx.await.expect("reply").expect("host ok");
        assert!(
            matches!(outcome, RequestBuildOutcome::Submitted { .. }),
            "S1: epoch 同步后首轮直接 request_build 必须成功，实际: {outcome:?}"
        );
    }
}

/// R2 / S2：既有会话在 Plan 下连续普通追问（含附件）保持 Plan 与绑定文档不丢失，
/// 且当 DB 已被另一端切到 Build 时，旧 Plan 窗格发起 `start_stream` 不得把 DB 覆写回 Plan。
#[tokio::test(flavor = "current_thread")]
async fn r2_s2_existing_session_plan_preserves_state_and_never_clobbers_db_build() {
    let (fixture, mut state, mut persistence, pane) =
        setup_fresh_lx_state("r2-s2", LxEntry::Native);
    let mut streams = ChatStreams::default();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();

    // 建立既有会话并显式切到 Plan，绑定文档。
    let doc_dir = fixture.workspace().join("docs");
    std::fs::create_dir_all(&doc_dir).expect("mkdir docs");
    std::fs::write(doc_dir.join("plan.md"), "# Plan\nInitial draft\n").expect("write doc");
    let db = persistence.database().expect("db");
    let committed = db
        .begin_turn(
            fixture.workspace(),
            None,
            "initial build question",
            &crate::db::chat::ModelSnapshot {
                provider: "openai".into(),
                model: "gpt-5".into(),
                variant: None,
            },
        )
        .expect("begin");
    db.finish(
        fixture.workspace(),
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish");
    let bound = vec!["docs/plan.md".to_string()];
    let snap = db
        .set_session_work_mode(&committed.session_id, WorkMode::Plan, Some(&bound), true)
        .expect("enter plan");
    assert!(persistence.load_chat_session_into_pane(
        &mut state,
        pane,
        fixture.workspace(),
        &committed.session_id,
    ));

    // 第 1 次 Plan 追问：epoch 不得被重复推进，绑定文档不丢失。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("why this architecture?");
    assert!(crate::app::update::try_send(&mut state, pane));
    persistence.pump(&mut state);
    assert!(pump_chat_streams(
        &mut state,
        &mut streams,
        &ev_tx,
        &mut persistence
    ));
    let db_after_q1 = persistence
        .database()
        .expect("db")
        .session_work_mode(&committed.session_id)
        .expect("wm");
    assert_eq!(db_after_q1.mode, WorkMode::Plan);
    assert_eq!(db_after_q1.epoch, snap.epoch, "普通追问不得重复递增 epoch");
    assert_eq!(db_after_q1.bound_docs, bound);

    // 模拟另一端把 DB 切回 Build（epoch 递增），但当前旧窗格内存仍是 Plan。
    let build_snap = persistence
        .database()
        .expect("db")
        .set_session_work_mode(&committed.session_id, WorkMode::Build, None, true)
        .expect("remote build");
    assert_eq!(build_snap.mode, WorkMode::Build);

    // 旧窗格结束上一轮后，以旧内存状态 Plan 强行启动下一轮流：绝不能把 DB 覆写回 Plan！
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.request = RequestState::Idle;
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = snap.epoch;
        target.lx.replace_input("stale plan follow-up");
    }
    streams.cancels.clear();
    assert!(crate::app::update::try_send(&mut state, pane));
    persistence.pump(&mut state);
    let _ = pump_chat_streams(&mut state, &mut streams, &ev_tx, &mut persistence);

    let db_after_stale = persistence
        .database()
        .expect("db")
        .session_work_mode(&committed.session_id)
        .expect("wm");
    assert_eq!(
        db_after_stale.mode,
        WorkMode::Build,
        "既有会话 DB 已是 Build 时，旧 Plan 窗格启动流绝不能把 DB 覆写回 Plan"
    );
    assert_eq!(db_after_stale.epoch, build_snap.epoch);
}

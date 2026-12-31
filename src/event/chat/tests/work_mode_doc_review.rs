//! T3.1–T3.4 文档版本审批、重审限制、受条件保护事务、切目录/撤销/分叉回归测试（D1–D12、K5、S5–S8、A8）。

use super::*;
use crate::app::effects::Effect;
use crate::app::state::lx::work_mode::{BuildReviewOptionKind, BuildReviewPanelKind};
use crate::app::state::{RequestKey, SlashPanel};
use crate::chat::agent_loop::RequestBuildOutcome;
use crate::chat::work_mode::{
    BuildReviewDecision, BuildReviewRequest, RequestBuildArgs, ReviewBody, WorkMode,
    verify_bound_documents,
};
use crate::db::cwd_switch::{CwdSwitchCommit, CwdSwitchSource};
use crate::db::service::Persistence;
use crate::db::work_mode::{PlanBuildEligibility, SwitchToBuildOutcome};

fn setup_doc_plan_session(
    label: &str,
) -> (
    Fixture,
    AppState,
    Persistence,
    crate::tiling::PaneId,
    String,
    PathBuf,
    u64,
) {
    let fixture = Fixture::new(label);
    let doc_dir = fixture.workspace().join("docs/feature/demo");
    std::fs::create_dir_all(&doc_dir).expect("mkdir");
    let design = doc_dir.join("design.md");
    std::fs::write(&design, "# Demo\nv1 content\n").expect("write");

    let db = fixture.database();
    let model = crate::db::chat::ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(fixture.workspace(), None, "plan demo", &model)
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
    let bound = vec!["docs/feature/demo/design.md".to_string()];
    let snap = db
        .set_session_work_mode(&committed.session_id, WorkMode::Plan, Some(&bound), true)
        .expect("enter plan");

    let persistence = Persistence::with_database_at(db, fixture.db_path());
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    let pane = state.active_tab().layout.focus();
    assert!(persistence.load_chat_session_into_pane(
        &mut state,
        pane,
        fixture.workspace(),
        &committed.session_id,
    ));
    (
        fixture,
        state,
        persistence,
        pane,
        committed.session_id,
        design,
        snap.epoch,
    )
}

/// D1 + D2 + D3 + A8：文档型待审讨论不撤单、同版复用不重弹、改版换新 ID、绑定与 files 冲突拒绝、
/// 且提交结果返回实际核验对象（不含被忽略的 proposal）。
#[tokio::test(flavor = "current_thread")]
async fn d1_d2_d3_a8_document_review_reuse_conflict_and_discussion_preservation() {
    let (_fixture, mut state, persistence, pane, sid, design_path, epoch) =
        setup_doc_plan_session("d1-d3-a8");
    let streams = ChatStreams::default();
    let key = RequestKey {
        pane,
        session: sid.clone(),
        generation: 1,
    };

    // A8: 已有绑定 docs/feature/demo/design.md，显式传不匹配的 files -> 拒绝并要求更新绑定。
    let (tx, rx) = tokio::sync::oneshot::channel();
    crate::event::chat::work_mode::handle_request_build(
        &mut state,
        &streams,
        &persistence,
        key.clone(),
        "call-conflict".into(),
        RequestBuildArgs {
            title: "Conflict".into(),
            proposal: None,
            files: vec!["docs/other.md".into()],
        },
        tx,
    );
    assert!(matches!(
        rx.await.unwrap().unwrap(),
        RequestBuildOutcome::Rejected { reason } if reason.contains("bind_plan_docs")
    ));

    // 首次提交文档型待审（同时传了冗余 proposal 文本：实际审批对象必须是文档，工具卡不带 proposal）。
    let (tx1, rx1) = tokio::sync::oneshot::channel();
    crate::event::chat::work_mode::handle_request_build(
        &mut state,
        &streams,
        &persistence,
        key.clone(),
        "rev-v1".into(),
        RequestBuildArgs {
            title: "Design v1".into(),
            proposal: Some("ignored inline proposal".into()),
            files: Vec::new(),
        },
        tx1,
    );
    let RequestBuildOutcome::Submitted {
        request_id: id1,
        content_version: ver1,
        files: files1,
        proposal: prop1,
        ..
    } = rx1.await.unwrap().unwrap()
    else {
        panic!("expected Submitted");
    };
    assert_eq!(id1, "rev-v1");
    assert_eq!(files1, vec!["docs/feature/demo/design.md".to_string()]);
    assert!(
        prop1.is_none(),
        "A8: 文档型提交不得在工具详情中携带被忽略的 proposal"
    );
    assert!(matches!(
        state.pane_anywhere(pane).unwrap().lx.slash,
        Some(SlashPanel::BuildReview(_))
    ));

    // D1: 用户收起面板并连续追问两次 -> 保留 pending v1，不发 RequestChanges，不重弹。
    {
        let t = state.pane_mut_anywhere(pane).unwrap();
        t.lx.slash = None;
        t.lx.dismissed_build_review_id = Some(id1.clone());
        t.lx.replace_input("why split this way?");
    }
    state.effects.clear();
    assert!(crate::app::update::try_send(&mut state, pane));
    assert!(!state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::RequestChanges { .. },
            ..
        }
    )));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .pending_build_review
            .as_ref()
            .map(|r| r.request_id.as_str()),
        Some("rev-v1")
    );

    // D3: 文件未变时换标题再次 request_build -> 复用原 ID，不重弹面板！
    let (tx_same, rx_same) = tokio::sync::oneshot::channel();
    crate::event::chat::work_mode::handle_request_build(
        &mut state,
        &streams,
        &persistence,
        key.clone(),
        "rev-v1-dup".into(),
        RequestBuildArgs {
            title: "Renamed title".into(),
            proposal: None,
            files: Vec::new(),
        },
        tx_same,
    );
    let RequestBuildOutcome::Submitted {
        request_id: id_reused,
        content_version: ver_reused,
        title: title_reused,
        ..
    } = rx_same.await.unwrap().unwrap()
    else {
        panic!("expected reused Submitted");
    };
    assert_eq!(id_reused, "rev-v1", "D3: 同版文档必须复用原 request_id");
    assert_eq!(ver_reused, ver1);
    assert_eq!(title_reused, "Design v1");
    assert!(
        state.pane_anywhere(pane).unwrap().lx.slash.is_none(),
        "D3: 同版复用不得重弹已收起的面板"
    );

    // D3: 修改文件内容后重提 -> 生成新 ID，打开新面板且默认选中 StayInPlan。
    std::fs::write(&design_path, "# Demo\nv2 updated content\n").expect("write v2");
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    crate::event::chat::work_mode::handle_request_build(
        &mut state,
        &streams,
        &persistence,
        key,
        "rev-v2".into(),
        RequestBuildArgs {
            title: "Design v2".into(),
            proposal: None,
            files: Vec::new(),
        },
        tx2,
    );
    let RequestBuildOutcome::Submitted {
        request_id: id2,
        content_version: ver2,
        ..
    } = rx2.await.unwrap().unwrap()
    else {
        panic!("expected v2 Submitted");
    };
    assert_eq!(id2, "rev-v2");
    assert_ne!(ver2, ver1);
    let Some(SlashPanel::BuildReview(panel)) = state.pane_anywhere(pane).unwrap().lx.slash.as_ref()
    else {
        panic!("D3: 新版本必须打开新面板");
    };
    assert_eq!(
        panel.active_option().map(|o| &o.kind),
        Some(&BuildReviewOptionKind::StayInPlan)
    );
    assert_eq!(epoch, state.pane_anywhere(pane).unwrap().lx.work_mode_epoch);
}

/// D4 + D5 + D6 + D9 + K5 + S5：文件修改后批准失效并进入需重审（不可按讨论执行）、
/// 迟到 v1 校验不覆盖 v2、只切换可退出且不发消息、异步打开取消后旧回执被丢弃、无 DB 不走内存兜底。
#[tokio::test(flavor = "current_thread")]
async fn d4_d5_d6_d9_k5_s5_needs_review_conditional_invalidation_and_transactional_gates() {
    let (_fixture, mut state, persistence, pane, sid, design_path, epoch) =
        setup_doc_plan_session("d4-d6-k5");
    let db = persistence.database().expect("db");
    let bound = vec!["docs/feature/demo/design.md".to_string()];
    let verified_v1 = verify_bound_documents(_fixture.workspace(), &bound).expect("v1");
    let req_v1 = BuildReviewRequest::new(
        sid.clone(),
        "rev-v1".into(),
        epoch,
        "V1".into(),
        ReviewBody::Documents { files: verified_v1 },
    );
    db.create_build_review(&req_v1).expect("create v1");
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .pending_build_review = Some(req_v1.clone());
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .plan_doc_review_started = true;

    // 外部修改文件：批准 v1 必须失败、将 v1 条件标 stale，且 D 保持 1。
    std::fs::write(&design_path, "# Demo\nmodified externally\n").expect("modify");
    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &sid,
        "rev-v1",
        epoch,
        &req_v1.content_version,
        "op-v1-stale",
        BuildReviewDecision::ApproveAndBuildWithMessage {
            message: "my note".into(),
        },
    ));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.work_mode,
        WorkMode::Plan
    );
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "my note",
        "D4: 校验失败后原附言应恢复"
    );

    // D5: 权威资格必须为 NeedsReview；尝试按讨论上下文执行必须被 DB 事务拒绝（Stale）。
    let elig = db.plan_build_eligibility(&sid, true).expect("elig");
    assert!(matches!(elig, PlanBuildEligibility::NeedsReview { .. }));
    assert_eq!(
        db.switch_plan_context_to_build(&sid, epoch, &bound)
            .expect("ctx"),
        SwitchToBuildOutcome::Stale,
        "D5: 需重审态绝不允许退回按讨论上下文执行"
    );

    // 手动 `/build` 打开面板 -> pump 后为 NeedsReview（仅 Switch to Build only 与 Stay）。
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .replace_input("/build");
    assert!(crate::app::update::try_send(&mut state, pane));
    assert!(pump_work_mode_effects(&mut state, &persistence));
    let Some(SlashPanel::BuildReview(panel)) = state.pane_anywhere(pane).unwrap().lx.slash.as_ref()
    else {
        panic!("expected NeedsReview panel");
    };
    assert_eq!(panel.kind, BuildReviewPanelKind::NeedsReview);
    assert_eq!(panel.options.len(), 2);

    // K5: 打开面板发出 OpenBuildReviewPanel 后用户立即 Esc -> 旧回执必须被丢弃、不重开面板。
    state.pane_mut_anywhere(pane).unwrap().lx.slash = None;
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .replace_input("/build");
    assert!(crate::app::update::try_send(&mut state, pane));
    // 立即 Esc 清除 pending_build_panel_open_id。
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::Escape);
    assert!(state.pane_anywhere(pane).unwrap().lx.slash.is_none());
    pump_work_mode_effects(&mut state, &persistence);
    assert!(
        state.pane_anywhere(pane).unwrap().lx.slash.is_none(),
        "K5: 取消后到达的 OpenBuildReviewPanel 回执不得重新打开面板"
    );

    // D6: 提交 v2 后，再对旧 v1 执行条件失效 -> 必须返回 false 且不覆盖 v2！
    let verified_v2 = verify_bound_documents(_fixture.workspace(), &bound).expect("v2");
    let req_v2 = BuildReviewRequest::new(
        sid.clone(),
        "rev-v2".into(),
        epoch,
        "V2".into(),
        ReviewBody::Documents { files: verified_v2 },
    );
    db.create_build_review(&req_v2).expect("create v2");
    assert!(
        !db.invalidate_build_review_if_matches(&sid, "rev-v1", epoch, &req_v1.content_version)
            .expect("cond invalidate"),
        "D6: 旧 v1 失效不得影响新 v2"
    );
    assert_eq!(
        db.session_work_mode(&sid)
            .unwrap()
            .pending_review
            .as_ref()
            .map(|r| r.request_id.as_str()),
        Some("rev-v2")
    );

    // S5: 持久会话在无 DB 时不得走内存成功兜底。
    let no_db = Persistence::without_database();
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .replace_input("keep draft");
    state.effects.clear();
    assert!(
        crate::event::chat::work_mode::finalize_direct_build_from_plan(
            &mut state,
            &no_db,
            pane,
            &sid,
            epoch,
            &bound,
            Some("frozen".into()),
            None,
            false,
        )
    );
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.work_mode,
        WorkMode::Plan
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. }))
    );

    // D9: 显式 Switch to Build only（带当前 pending v2）成功切 Build、保留草稿、清 D、不发新轮。
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .replace_input("keep my draft");
    state.effects.clear();
    assert!(crate::event::chat::work_mode::handle_switch_to_build_only(
        &mut state,
        &persistence,
        pane,
        &sid,
        epoch,
        Some("rev-v2"),
    ));
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert_eq!(target.lx.input, "keep my draft");
    assert!(!db.session_work_mode(&sid).unwrap().plan_doc_review_started);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. }))
    );
}

/// S6 + S7 + S8：切目录同事务失效/清绑定/单次递增 epoch 且保留 D；跨模式撤销重算目标段 D；
/// Fork 保留边界模式但清零 D 且不改源会话。
#[test]
fn s6_s7_s8_cwd_switch_rewind_and_fork_preserve_doc_review_invariants() {
    let fixture = Fixture::new("s6-s7-s8");
    let db = fixture.database();
    let ws = fixture.workspace();
    let model = crate::db::chat::ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };

    // S6: Plan + 已提审文档 -> record_cwd_switch 真实目录变化 -> 同事务失效 pending、清绑定、epoch +1、保留 D=1；
    // 同目录切换不改 epoch/pending。
    let t1 = db.begin_turn(ws, None, "turn 1", &model).unwrap();
    db.finish(
        ws,
        &t1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .unwrap();
    let sid = t1.session_id.clone();
    let p1 = db
        .set_session_work_mode(&sid, WorkMode::Plan, Some(&["docs/a.md".into()]), true)
        .unwrap();
    let doc_req = BuildReviewRequest::new(
        sid.clone(),
        "rev-cd".into(),
        p1.epoch,
        "CD Plan".into(),
        ReviewBody::Documents {
            files: vec![crate::chat::work_mode::ReviewedFile {
                path: "docs/a.md".into(),
                sha256: "abc".into(),
                bytes: 10,
            }],
        },
    );
    db.create_build_review(&doc_req).unwrap();

    // 同目录无变化 -> epoch/pending/bound_docs 不变。
    db.record_cwd_switch(
        ws,
        &CwdSwitchCommit {
            session_id: sid.clone(),
            from_cwd: "/a".into(),
            to_cwd: "/a".into(),
            source: CwdSwitchSource::User,
            injected_prompt: String::new(),
        },
    )
    .unwrap();
    let wm_same = db.session_work_mode(&sid).unwrap();
    assert_eq!(wm_same.epoch, p1.epoch);
    assert!(wm_same.pending_review.is_some());

    // 真实目录变化 -> epoch 仅 +1，清绑定与 pending，保留 D=1！
    db.record_cwd_switch(
        ws,
        &CwdSwitchCommit {
            session_id: sid.clone(),
            from_cwd: "/a".into(),
            to_cwd: "/b".into(),
            source: CwdSwitchSource::Tool,
            injected_prompt: "moved".into(),
        },
    )
    .unwrap();
    let wm_moved = db.session_work_mode(&sid).unwrap();
    assert_eq!(wm_moved.epoch, p1.epoch + 1);
    assert!(wm_moved.bound_docs.is_empty());
    assert!(wm_moved.pending_review.is_none());
    assert!(wm_moved.plan_doc_review_started, "S6: 切目录后必须保留 D=1");

    // S8: 从需重审的 Plan 会话 fork -> 新会话保留 Plan 但 D=0，源会话仍为 D=1。
    let forked = db.fork_chat_session(ws, &sid, None).unwrap();
    let fork_wm = db.session_work_mode(&forked.session_id).unwrap();
    assert_eq!(fork_wm.mode, WorkMode::Plan);
    assert!(
        !fork_wm.plan_doc_review_started,
        "S8: fork 新会话 D 必须为 0"
    );
    assert!(
        db.session_work_mode(&sid).unwrap().plan_doc_review_started,
        "S8: fork 不得修改源会话"
    );

    // S7: 在 Plan1 内追加一轮 t_plan1，再切 Build 跑 t2，再切 Plan2(纯讨论 D=0) 跑 t3：
    // - 撤回 t3（同段 Plan2）-> Plan, D=0；
    // - 撤回 t2（退回 Build）-> Build, D=0；
    // - 撤回 t_plan1（跨边界退回曾提审文档的 Plan1）-> Plan, D=1！
    let t_plan1 = db.begin_turn(ws, Some(&sid), "plan1 turn", &model).unwrap();
    db.finish(
        ws,
        &t_plan1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .unwrap();
    db.set_session_work_mode(&sid, WorkMode::Build, None, true)
        .unwrap();
    let t2 = db
        .begin_turn(ws, Some(&sid), "build turn 2", &model)
        .unwrap();
    db.finish(
        ws,
        &t2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .unwrap();
    db.set_session_work_mode(&sid, WorkMode::Plan, None, true)
        .unwrap();
    assert!(!db.session_work_mode(&sid).unwrap().plan_doc_review_started);
    let t3 = db
        .begin_turn(ws, Some(&sid), "plan2 turn 3", &model)
        .unwrap();
    db.finish(
        ws,
        &t3.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .unwrap();

    // 1) 撤销 t3（仍留在 Plan2 纯讨论段）-> Plan, D=0。
    let rev = db.session_revision(&sid).unwrap();
    db.begin_operation(
        ws,
        "rw-1",
        &sid,
        &t3.user_message_id,
        rev,
        "delete_only",
        "plan2 turn 3",
    )
    .unwrap();
    db.commit_rewind(
        ws,
        &crate::db::chat::RewindCommit {
            operation_id: "rw-1".into(),
            session_id: sid.clone(),
            target_user_message_id: t3.user_message_id.clone(),
            expected_revision: rev,
            kind: "delete_only".into(),
            delete_conversation: true,
            revert_files: false,
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .unwrap();
    let wm_after_rw1 = db.session_work_mode(&sid).unwrap();
    assert_eq!(wm_after_rw1.mode, WorkMode::Plan);
    assert!(!wm_after_rw1.plan_doc_review_started);

    // 2) 撤销 t2（退回 Build）-> Build, D=0。
    let rev2 = db.session_revision(&sid).unwrap();
    db.begin_operation(
        ws,
        "rw-2",
        &sid,
        &t2.user_message_id,
        rev2,
        "delete_only",
        "build turn 2",
    )
    .unwrap();
    db.commit_rewind(
        ws,
        &crate::db::chat::RewindCommit {
            operation_id: "rw-2".into(),
            session_id: sid.clone(),
            target_user_message_id: t2.user_message_id.clone(),
            expected_revision: rev2,
            kind: "delete_only".into(),
            delete_conversation: true,
            revert_files: false,
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .unwrap();
    let wm_after_rw2 = db.session_work_mode(&sid).unwrap();
    assert_eq!(wm_after_rw2.mode, WorkMode::Build);
    assert!(!wm_after_rw2.plan_doc_review_started);

    // 3) 撤销 t_plan1（跨过 plan->build 边界，回到最初曾提审文档的 Plan1 段）-> Plan, D=1！
    let rev3 = db.session_revision(&sid).unwrap();
    db.begin_operation(
        ws,
        "rw-3",
        &sid,
        &t_plan1.user_message_id,
        rev3,
        "delete_only",
        "plan1 turn",
    )
    .unwrap();
    db.commit_rewind(
        ws,
        &crate::db::chat::RewindCommit {
            operation_id: "rw-3".into(),
            session_id: sid.clone(),
            target_user_message_id: t_plan1.user_message_id.clone(),
            expected_revision: rev3,
            kind: "delete_only".into(),
            delete_conversation: true,
            revert_files: false,
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .unwrap();
    let wm_after_rw3 = db.session_work_mode(&sid).unwrap();
    assert_eq!(wm_after_rw3.mode, WorkMode::Plan);
    assert!(
        wm_after_rw3.plan_doc_review_started,
        "S7: 跨模式边界撤回到曾提审文档的 Plan1 段，必须重算 D=1"
    );
}

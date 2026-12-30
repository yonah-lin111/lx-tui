//! T5.3 端到端事件层单测：`Build Approval` 事务化压缩上下文并按计划执行（含 Fail-Closed 校验与回滚）。

use super::*;
use crate::app::effects::Effect;
use crate::chat::work_mode::{
    BuildReviewDecision, BuildReviewRequest, ReviewBody, WorkMode, verify_bound_documents,
};
use crate::db::service::Persistence;
use crate::event::chat::compact::{CompactOutcome, handle_compact_finished};

fn setup_plan_session_with_doc(
    label: &str,
) -> (
    Fixture,
    AppState,
    Persistence,
    crate::tiling::PaneId,
    String,
    BuildReviewRequest,
    PathBuf,
) {
    let fixture = Fixture::new(label);
    let doc_dir = fixture.workspace().join("docs/feature/demo");
    std::fs::create_dir_all(&doc_dir).expect("doc dir");
    let design_path = doc_dir.join("design.md");
    std::fs::write(&design_path, "# Demo Design\nInitial plan content.\n").expect("write design");

    let db = fixture.database();
    let model = crate::db::chat::ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(fixture.workspace(), None, "/plan design demo", &model)
        .expect("begin turn");
    db.finish(
        fixture.workspace(),
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish turn");

    let bound = vec!["docs/feature/demo/design.md".to_string()];
    let snap = db
        .set_session_work_mode(&committed.session_id, WorkMode::Plan, Some(&bound), true)
        .expect("enter plan");
    let verified = verify_bound_documents(fixture.workspace(), &bound).expect("verify doc");
    let body = ReviewBody::Documents { files: verified };
    let content_version = body.content_version();
    let req = BuildReviewRequest {
        request_id: crate::db::new_external_id("rev"),
        session_id: committed.session_id.clone(),
        epoch: snap.epoch,
        title: "Demo Plan".into(),
        body,
        content_version,
    };
    db.create_build_review(&req).expect("create review");

    let persistence = Persistence::with_database_at(db, fixture.db_path());
    let mut state = AppState::demo_lx();
    let mut settings = AiSettings::empty();
    settings.enabled_providers = vec!["openai".into()];
    settings.default_model = Some(ModelSelection {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    });
    settings.providers.insert(
        "openai".into(),
        ProviderConfig {
            id: "openai".into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "OpenAI".into(),
            options: ProviderOptions {
                api_key: Some("sk-test".into()),
                base_url: "http://127.0.0.1:1/v1".into(),
            },
            models: [(
                "gpt-5".into(),
                ModelConfig {
                    id: "gpt-5".into(),
                    name: "GPT-5".into(),
                    transport: None,
                    limit: Some(crate::config::ai::ModelLimit {
                        context: 200_000,
                        output: 16_384,
                    }),
                    modalities: None,
                    variants: std::collections::BTreeMap::new(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            )]
            .into_iter()
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    state.models = crate::app::state::ModelsSnapshot { settings };
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(committed.session_id.clone());
        target.lx.chat.revision = u64::try_from(committed.revision).unwrap_or(1);
        target.lx.chat.request = RequestState::Idle;
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = snap.epoch;
        target.lx.plan_bound_docs = bound;
        target.lx.pending_build_review = Some(req.clone());
    }
    (
        fixture,
        state,
        persistence,
        pane,
        committed.session_id,
        req,
        design_path,
    )
}

#[test]
fn compact_and_build_succeeds_switches_to_build_and_sends_explicit_plan_docs_prompt() {
    let (fixture, mut state, persistence, pane, session_id, req, _design_path) =
        setup_plan_session_with_doc("compact-build-ok");

    // 1. 触发 CompactAndBuild：仍留在 Plan，启动 /compact，保存 pending_build_after_compact。
    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &session_id,
        &req.request_id,
        req.epoch,
        &req.content_version,
        "op-approve-1",
        BuildReviewDecision::CompactAndBuild,
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.work_mode,
        WorkMode::Plan,
        "压缩完成前必须留在 Plan"
    );
    let compact_op_id = target
        .lx
        .compact
        .running
        .clone()
        .expect("compact must be started");
    assert!(target.lx.pending_build_after_compact.is_some());
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ExecuteCompact(_)))
    );

    // 2. 模拟 compact 成功落库并回调 handle_compact_finished。
    state.effects.clear();
    assert!(handle_compact_finished(
        &mut state,
        &persistence,
        pane,
        &session_id,
        fixture.workspace(),
        &compact_op_id,
        CompactOutcome::Committed,
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.work_mode,
        WorkMode::Build,
        "压缩成功后必须切入 Build"
    );
    assert!(target.lx.pending_build_review.is_none());
    assert!(target.lx.pending_build_after_compact.is_none());

    // 3. 验证发出的实施首轮提示词显式包含审定文档路径。
    let draft = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::BeginChatTurn { draft, .. } => Some(draft.clone()),
            _ => None,
        })
        .expect("BeginChatTurn must be emitted after compact approval");
    assert!(draft.contains("Approved after compacting context."));
    assert!(draft.contains("docs/feature/demo/design.md"));
}

#[test]
fn compact_and_build_empty_outcome_gracefully_proceeds_to_build() {
    let (fixture, mut state, persistence, pane, session_id, req, _design_path) =
        setup_plan_session_with_doc("compact-build-empty");

    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &session_id,
        &req.request_id,
        req.epoch,
        &req.content_version,
        "op-approve-empty",
        BuildReviewDecision::CompactAndBuild,
    ));
    let compact_op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running");
    state.effects.clear();

    assert!(handle_compact_finished(
        &mut state,
        &persistence,
        pane,
        &session_id,
        fixture.workspace(),
        &compact_op_id,
        CompactOutcome::Empty,
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.work_mode,
        WorkMode::Build,
        "CompactOutcome::Empty 必须无损降级为直接批准切 Build"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. }))
    );
}

#[test]
fn compact_and_build_failure_stays_in_plan_keeps_pending_review_and_restores_draft() {
    let (fixture, mut state, persistence, pane, session_id, req, _design_path) =
        setup_plan_session_with_doc("compact-build-fail");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("start with phase 1");

    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &session_id,
        &req.request_id,
        req.epoch,
        &req.content_version,
        "op-approve-fail",
        BuildReviewDecision::CompactAndBuildWithMessage {
            message: "start with phase 1".into(),
        },
    ));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.input.is_empty(),
        "压缩启动时冻结草稿应暂离输入框"
    );
    let compact_op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running");
    state.effects.clear();

    assert!(handle_compact_finished(
        &mut state,
        &persistence,
        pane,
        &session_id,
        fixture.workspace(),
        &compact_op_id,
        CompactOutcome::Failed {
            message: "http 502".into(),
        },
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Plan, "压缩失败必须留在 Plan");
    assert!(
        target.lx.pending_build_review.is_some(),
        "压缩失败不得丢弃待审提案"
    );
    assert!(target.lx.pending_build_after_compact.is_none());
    assert_eq!(
        target.lx.input, "start with phase 1",
        "压缩失败时若输入框为空必须还原冻结草稿"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. })),
        "压缩失败不得发起 Build 轮次"
    );
}

#[test]
fn compact_and_build_detects_doc_modified_during_compact_and_fails_closed() {
    let (fixture, mut state, persistence, pane, session_id, req, design_path) =
        setup_plan_session_with_doc("compact-build-modified-during");

    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &session_id,
        &req.request_id,
        req.epoch,
        &req.content_version,
        "op-approve-mod",
        BuildReviewDecision::CompactAndBuild,
    ));
    let compact_op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running");

    // 模拟压缩期间用户在磁盘修改了 design.md。
    std::fs::write(&design_path, "# Demo Design\nModified during compact!\n").expect("modify");
    state.effects.clear();

    assert!(handle_compact_finished(
        &mut state,
        &persistence,
        pane,
        &session_id,
        fixture.workspace(),
        &compact_op_id,
        CompactOutcome::Committed,
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.work_mode,
        WorkMode::Plan,
        "压缩期间文档被修改必须 Fail-Closed 留在 Plan"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. })),
        "文档过期不得进入 Build 执行"
    );
    assert!(target.lx.toast.is_some());
}

#[test]
fn compact_and_build_stale_doc_before_compact_skips_compact() {
    let (_fixture, mut state, persistence, pane, session_id, req, design_path) =
        setup_plan_session_with_doc("compact-build-stale-before");

    // 压缩前文档已变更：前置核验必须直接拦截，绝不启动 /compact 浪费 token。
    std::fs::write(&design_path, "# Demo Design\nModified before compact!\n").expect("modify");
    state.effects.clear();

    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &session_id,
        &req.request_id,
        req.epoch,
        &req.content_version,
        "op-approve-stale-before",
        BuildReviewDecision::CompactAndBuild,
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Plan);
    assert!(target.lx.compact.running.is_none(), "前置失败不得启动压缩");
    assert!(target.lx.pending_build_after_compact.is_none());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ExecuteCompact(_)))
    );
}

#[test]
fn enter_plan_while_already_in_plan_merges_and_persists_bound_docs() {
    let (_fixture, mut state, persistence, pane, session_id, _req, _design_path) =
        setup_plan_session_with_doc("enter-plan-in-plan-bind");
    let streams = crate::event::chat::ChatStreams::default();
    let key = crate::app::state::RequestKey {
        pane,
        session: session_id.clone(),
        generation: 1,
    };

    // 先把绑定文档清空，模拟手动 `/plan` 无绑定文档进入的场景。
    persistence
        .database()
        .expect("db")
        .set_plan_bound_docs(&session_id, &[])
        .expect("clear bound docs");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .plan_bound_docs
        .clear();

    // 第 1 次在 Plan 内调用 enter_plan 绑定 design.md。
    let (tx1, rx1) = tokio::sync::oneshot::channel();
    assert!(crate::event::chat::work_mode::handle_enter_plan(
        &mut state,
        &streams,
        &persistence,
        key.clone(),
        crate::chat::work_mode::EnterPlanArgs {
            reason: Some("bind design doc".into()),
            bound_docs: vec!["docs/feature/smoke-plan/design.md".into()],
        },
        tx1,
    ));
    let out1 = rx1.blocking_recv().expect("recv1").expect("ok1");
    match out1 {
        crate::chat::agent_loop::EnterPlanOutcome::Entered { bound_docs, .. } => {
            assert_eq!(bound_docs, vec!["docs/feature/smoke-plan/design.md"]);
        }
        other => panic!("expected Entered, got {other:?}"),
    }

    // 第 2 次继续追加 task.md，必须保留已绑定的 design.md 且落库。
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    assert!(crate::event::chat::work_mode::handle_enter_plan(
        &mut state,
        &streams,
        &persistence,
        key,
        crate::chat::work_mode::EnterPlanArgs {
            reason: None,
            bound_docs: vec!["docs/feature/smoke-plan/task.md".into()],
        },
        tx2,
    ));
    let out2 = rx2.blocking_recv().expect("recv2").expect("ok2");
    match out2 {
        crate::chat::agent_loop::EnterPlanOutcome::Entered { bound_docs, .. } => {
            assert_eq!(
                bound_docs,
                vec![
                    "docs/feature/smoke-plan/design.md",
                    "docs/feature/smoke-plan/task.md",
                ]
            );
        }
        other => panic!("expected Entered, got {other:?}"),
    }
    let persisted = persistence
        .database()
        .expect("db")
        .session_work_mode(&session_id)
        .expect("db state");
    assert_eq!(persisted.mode, WorkMode::Plan);
    assert_eq!(
        persisted.bound_docs,
        vec![
            "docs/feature/smoke-plan/design.md",
            "docs/feature/smoke-plan/task.md",
        ]
    );
}

#[test]
fn compact_and_build_with_message_preserves_new_typing_and_restores_frozen_draft_on_stale() {
    // 1) 压缩成功路径：压缩期间用户新敲入的内容不得被覆写。
    let (fixture, mut state, persistence, pane, session_id, req, _design_path) =
        setup_plan_session_with_doc("compact-build-preserve-new-input");
    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state,
        &persistence,
        pane,
        &session_id,
        &req.request_id,
        req.epoch,
        &req.content_version,
        "op-approve-preserve",
        BuildReviewDecision::CompactAndBuildWithMessage {
            message: "frozen draft".into(),
        },
    ));
    let compact_op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running");
    // 模拟用户在压缩等待期间往输入框里写了新草稿。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("new draft typed during compact");
    assert!(crate::event::chat::compact::handle_compact_finished(
        &mut state,
        &persistence,
        pane,
        &session_id,
        fixture.workspace(),
        &compact_op_id,
        CompactOutcome::Committed,
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert_eq!(
        target.lx.input, "new draft typed during compact",
        "压缩成功后必须保留用户在压缩期间新输入的内容"
    );

    // 2) 压缩后文档变更导致 Fail-Closed：冻结草稿必须还原到空输入框，不静默丢稿。
    let (fixture2, mut state2, persistence2, pane2, session_id2, req2, design_path2) =
        setup_plan_session_with_doc("compact-build-restore-on-stale");
    assert!(crate::event::chat::work_mode::resolve_build_review(
        &mut state2,
        &persistence2,
        pane2,
        &session_id2,
        &req2.request_id,
        req2.epoch,
        &req2.content_version,
        "op-approve-stale-restore",
        BuildReviewDecision::CompactAndBuildWithMessage {
            message: "do not lose me".into(),
        },
    ));
    let compact_op_id2 = state2
        .pane_anywhere(pane2)
        .expect("pane2")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running 2");
    std::fs::write(&design_path2, "# Modified during compact\n").expect("modify");
    assert!(crate::event::chat::compact::handle_compact_finished(
        &mut state2,
        &persistence2,
        pane2,
        &session_id2,
        fixture2.workspace(),
        &compact_op_id2,
        CompactOutcome::Committed,
    ));
    let target2 = state2.pane_anywhere(pane2).expect("pane2");
    assert_eq!(target2.lx.work_mode, WorkMode::Plan);
    assert_eq!(
        target2.lx.input, "do not lose me",
        "压缩后校验过期必须还原冻结草稿"
    );
}

#[test]
fn build_approved_message_is_treated_as_synthetic_report_turn() {
    let prompt = crate::chat::work_mode::build_approved_execution_prompt(
        "Demo",
        &crate::chat::work_mode::ReviewBody::Proposal {
            text: "Use @skill-demo".into(),
        },
        "12345678",
        None,
        false,
    );
    let msg = crate::app::state::ChatMessageView {
        id: "m-build".into(),
        sequence: 1,
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 1,
        shell: None,
        steps: vec![crate::app::state::AssistantStepView::Part {
            position: 0,
            part: crate::app::state::ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: prompt,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
                provider_metadata_json: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    };
    assert!(
        crate::event::chat::subagent::snapshot::is_synthetic_report_turn(std::slice::from_ref(
            &msg
        ))
    );
}

#[test]
fn compact_and_build_from_plan_context_commits_and_restores_on_failure() {
    // 1) 成功路径：仅绑定文档从未提审（无正式 request_build 提案，D=0）-> 先在 Plan 跑 compact -> Committed 后自动切 Build 并派发 <build_approved compacted="true">
    let (fixture, mut state, persistence, pane, session_id, _req, _design_path) =
        setup_plan_session_with_doc("direct-qa-compact-commit");
    persistence
        .database()
        .expect("db")
        .connection()
        .execute_batch(&format!(
            "DELETE FROM agent_build_review WHERE session_id = '{session_id}';
             UPDATE agent_session SET plan_doc_review_started = 0 WHERE external_id = '{session_id}';"
        ))
        .expect("clear review for unsubmitted bound docs fixture");
    {
        let t = state.pane_mut_anywhere(pane).expect("pane");
        t.lx.pending_build_review = None;
        t.lx.plan_doc_review_started = false;
        t.lx.replace_input("remember edge cases");
    }
    let epoch = state.pane_anywhere(pane).expect("pane").lx.work_mode_epoch;
    let bound_docs = vec!["docs/feature/demo/design.md".to_string()];
    assert!(
        crate::event::chat::work_mode::start_compact_and_build_from_plan_context(
            &mut state,
            pane,
            &session_id,
            epoch,
            bound_docs.clone(),
            Some("remember edge cases".into()),
        )
    );
    let compact_op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Plan
    );
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.input.is_empty(),
        "冻结草稿后清空输入框"
    );

    state.effects.clear();
    assert!(crate::event::chat::compact::handle_compact_finished(
        &mut state,
        &persistence,
        pane,
        &session_id,
        fixture.workspace(),
        &compact_op_id,
        CompactOutcome::Committed,
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert!(target.lx.pending_build_after_compact.is_none());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::BeginChatTurn { draft, .. }
            if draft.contains("<build_approved compacted=\"true\">")
                && draft.contains("docs/feature/demo/design.md")
                && draft.contains("remember edge cases")
    )));

    // 2) 失败路径：CompactOutcome::Failed 时留在 Plan 并还原冻结草稿
    let (fixture2, mut state2, persistence2, pane2, session_id2, _req2, _design_path2) =
        setup_plan_session_with_doc("direct-qa-compact-fail");
    {
        let t = state2.pane_mut_anywhere(pane2).expect("pane2");
        t.lx.pending_build_review = None;
        t.lx.replace_input("keep this note");
    }
    let epoch2 = state2
        .pane_anywhere(pane2)
        .expect("pane2")
        .lx
        .work_mode_epoch;
    assert!(
        crate::event::chat::work_mode::start_compact_and_build_from_plan_context(
            &mut state2,
            pane2,
            &session_id2,
            epoch2,
            bound_docs,
            Some("keep this note".into()),
        )
    );
    let compact_op_id2 = state2
        .pane_anywhere(pane2)
        .expect("pane2")
        .lx
        .compact
        .running
        .clone()
        .expect("compact running 2");
    assert!(crate::event::chat::compact::handle_compact_finished(
        &mut state2,
        &persistence2,
        pane2,
        &session_id2,
        fixture2.workspace(),
        &compact_op_id2,
        CompactOutcome::Failed {
            message: "compact error".into(),
        },
    ));
    let target2 = state2.pane_anywhere(pane2).expect("pane2");
    assert_eq!(target2.lx.work_mode, WorkMode::Plan);
    assert_eq!(target2.lx.input, "keep this note");
}

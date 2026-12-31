//! T2.1 工作模式（`/plan`、`/build`、忙时拒绝与独立 Build Approval 面板）纯状态测试。

use super::*;
use crate::app::effects::Effect;
use crate::app::state::lx::work_mode::BuildReviewOptionKind;
use crate::app::state::{LxEntry, RequestKey, RequestState, SlashCommand, SlashEntry, SlashPanel};
use crate::chat::work_mode::{BuildReviewDecision, BuildReviewRequest, ReviewBody, WorkMode};

#[test]
fn plan_and_build_slash_commands_are_visible_only_in_native_and_hybrid() {
    assert_eq!(SlashCommand::Plan.name(), "plan");
    assert_eq!(SlashCommand::Build.name(), "build");

    for entry in [LxEntry::Native, LxEntry::Hybrid] {
        let plan_hits = SlashPanel::command_entries_for(entry, "plan");
        assert!(plan_hits.contains(&SlashEntry::Command(SlashCommand::Plan)));
        let build_hits = SlashPanel::command_entries_for(entry, "build");
        assert!(build_hits.contains(&SlashEntry::Command(SlashCommand::Build)));
    }
    for entry in [LxEntry::AiWeb, LxEntry::Automation] {
        let plan_hits = SlashPanel::command_entries_for(entry, "plan");
        assert!(!plan_hits.contains(&SlashEntry::Command(SlashCommand::Plan)));
        let build_hits = SlashPanel::command_entries_for(entry, "build");
        assert!(!build_hits.contains(&SlashEntry::Command(SlashCommand::Build)));
    }
}

#[test]
fn manual_plan_rejects_when_busy_and_preserves_draft_and_build_mode() {
    let mut state = ready_state("work-mode-busy");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "sess-busy".into(),
                generation: 1,
            },
            assistant_id: "asst-1".into(),
        };
        target.lx.replace_input("/plan design auth");
    }

    assert!(try_send(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert_eq!(target.lx.input, "/plan design auth", "忙时拒绝必须保留草稿");
    assert!(
        target.lx.toast.is_some(),
        "忙时拒绝必须在 lx 窗格内给出原因"
    );
    assert!(state.toast.is_none(), "lx 反馈不得走全局 toast");
    assert!(
        !state.effects.iter().any(|e| matches!(
            e,
            Effect::PersistWorkMode { .. } | Effect::BeginChatTurn { .. }
        )),
        "忙时拒绝不得切模式或发起新轮"
    );
}

#[test]
fn plan_command_with_task_on_fresh_session_enters_plan_before_first_turn() {
    let mut state = ready_state("work-mode-fresh-plan");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("/plan design caching");

    assert!(try_send(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Plan);
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. })),
        "附带任务的 /plan 必须在切到 Plan 后才发起首轮"
    );
}

#[test]
fn empty_plan_build_command_exits_to_build_without_starting_any_turn() {
    let mut state = ready_state("work-mode-empty-exit");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-empty-plan".into());
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 1;
        target.lx.replace_input("/build");
    }

    assert!(try_send(&mut state, pane));
    let Some(SlashPanel::BuildReview(panel)) =
        state.pane_anywhere(pane).expect("pane").lx.slash.clone()
    else {
        panic!("expected empty plan build review panel");
    };
    assert!(panel.request.is_none());
    assert_eq!(
        panel.active_option().map(|o| &o.kind),
        Some(&BuildReviewOptionKind::ReturnToBuildEmpty)
    );

    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. })),
        "退出空 Plan 不得自动发新轮"
    );
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::PersistWorkMode {
                mode: WorkMode::Build,
                ..
            }
        )),
        "退出空 Plan 必须持久化切回 Build"
    );
}

#[test]
fn build_review_panel_emits_typed_approve_and_never_approves_on_stay_or_reject() {
    let mut state = ready_state("work-mode-review");
    let pane = focus_pane(&state);
    let req = BuildReviewRequest::new(
        "sess-rev".into(),
        "rev-1".into(),
        3,
        "Auth Plan".into(),
        ReviewBody::Proposal {
            text: "1. Add token check".into(),
        },
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-rev".into());
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 3;
        target.lx.pending_build_review = Some(req.clone());
        target.lx.replace_input("/build");
    }

    // 打开审批面板，选中 Stay in plan（index 3）-> 保持 Plan 且保留待审提案。
    assert!(try_send(&mut state, pane));
    if let Some(SlashPanel::BuildReview(panel)) = state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .slash
        .as_mut()
    {
        panel.window.set_active(3);
    }
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Plan
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_build_review
            .is_some()
    );

    // 重新打开 `/build`，点击 Approve and build -> 发射类型化 ResolveBuildReview（不直接改模式，等主机事务确认）。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("/build");
    assert!(try_send(&mut state, pane));
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Plan,
        "模式提升必须由主机事务提交后回写，UI 侧不得提前切 Build"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            session_id,
            request_id,
            epoch: 3,
            content_version,
            decision: BuildReviewDecision::ApproveAndBuild,
            ..
        } if session_id == "sess-rev"
            && request_id == "rev-1"
            && content_version == &req.content_version
    )));
}

#[test]
fn work_mode_tool_surface_filters_plan_and_build_tools_strictly() {
    let mcp = crate::mcp::McpToolSnapshot::default();
    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        None,
        None,
    );

    let build_tools =
        crate::chat::tools::filter_tools_for_work_mode(all.clone(), WorkMode::Build, false, &mcp);
    let build_names: Vec<&str> = build_tools.iter().map(|d| d.name.as_str()).collect();
    assert!(build_names.contains(&"enter_plan"));
    assert!(build_names.contains(&"update_todo"));
    assert!(!build_names.contains(&"request_build"));

    let plan_ro =
        crate::chat::tools::filter_tools_for_work_mode(all.clone(), WorkMode::Plan, false, &mcp);
    let plan_ro_names: Vec<&str> = plan_ro.iter().map(|d| d.name.as_str()).collect();
    assert!(plan_ro_names.contains(&"request_build"));
    assert!(plan_ro_names.contains(&"read"));
    assert!(plan_ro_names.contains(&"search"));
    assert!(plan_ro_names.contains(&"ask"));
    assert!(plan_ro_names.contains(&"ask_async"));
    assert!(!plan_ro_names.contains(&"edit"));
    assert!(!plan_ro_names.contains(&"write"));
    assert!(!plan_ro_names.contains(&"exec_command"));
    assert!(!plan_ro_names.contains(&"write_stdin"));
    assert!(!plan_ro_names.contains(&"update_todo"));
    assert!(!plan_ro_names.contains(&"change_directory"));
    assert!(
        plan_ro_names.contains(&"enter_plan"),
        "Plan 模式下必须保留 enter_plan 以便补充绑定 .md/.txt 计划文档: {plan_ro_names:?}"
    );

    // 从无绑定文档的 Plan 轮中调用 enter_plan(bound_docs) 后，补回写工具必须立即恢复 write + edit。
    let mut after_bind = plan_ro.clone();
    crate::chat::tools::ensure_plan_bound_write_tools(
        &mut after_bind,
        Some(("anthropic", "claude-sonnet-4")),
    );
    let after_bind =
        crate::chat::tools::filter_tools_for_work_mode(after_bind, WorkMode::Plan, true, &mcp);
    let after_bind_names: Vec<&str> = after_bind.iter().map(|d| d.name.as_str()).collect();
    assert!(after_bind_names.contains(&"write"));
    assert!(after_bind_names.contains(&"edit"));
    assert!(after_bind_names.contains(&"request_build"));
    assert!(after_bind_names.contains(&"enter_plan"));

    let plan_docs = crate::chat::tools::filter_tools_for_work_mode(all, WorkMode::Plan, true, &mcp);
    let plan_docs_names: Vec<&str> = plan_docs.iter().map(|d| d.name.as_str()).collect();
    assert!(plan_docs_names.contains(&"edit"));
    assert!(plan_docs_names.contains(&"write"));
    assert!(!plan_docs_names.contains(&"exec_command"));
    assert!(!plan_docs_names.contains(&"update_todo"));

    // 回归 sess-18f285dba644d4b0-23：Build 轮次初始已剔除 request_build，
    // 轮中经 enter_plan 切入 Plan 后，二次过滤必须重新补回 request_build。
    let mid_turn_plan =
        crate::chat::tools::filter_tools_for_work_mode(build_tools, WorkMode::Plan, true, &mcp);
    let mid_turn_names: Vec<&str> = mid_turn_plan.iter().map(|d| d.name.as_str()).collect();
    assert!(
        mid_turn_names.contains(&"request_build"),
        "Build -> enter_plan -> Plan 必须重新暴露 request_build: {mid_turn_names:?}"
    );
    assert!(mid_turn_names.contains(&"write"));
    assert!(!mid_turn_names.contains(&"exec_command"));
}

#[test]
fn plan_and_build_commands_echo_prefix_and_render_placeholder_hints() {
    assert_eq!(SlashCommand::Plan.echo_prefix(), Some("/plan "));
    assert_eq!(SlashCommand::Build.echo_prefix(), Some("/build "));
    assert_eq!(
        crate::app::state::lx::slash::active_argument_hint("/plan "),
        Some(crate::ui::text::work_mode::LX_PLAN_ARG_HINT)
    );
    assert_eq!(
        crate::app::state::lx::slash::active_argument_hint("/build "),
        Some(crate::ui::text::work_mode::LX_BUILD_ARG_HINT)
    );
    assert_eq!(
        crate::app::state::lx::slash::active_argument_hint("/plan design auth"),
        None
    );

    let mut native = crate::app::state::Lx::new();
    native.replace_input("/plan ");
    assert_eq!(
        native.active_argument_hint(),
        Some(crate::ui::text::work_mode::LX_PLAN_ARG_HINT)
    );
    native.replace_input("/build ");
    assert_eq!(
        native.active_argument_hint(),
        Some(crate::ui::text::work_mode::LX_BUILD_ARG_HINT)
    );

    let mut web = crate::app::state::Lx::web_only();
    web.replace_input("/plan ");
    assert_eq!(web.active_argument_hint(), None);
    web.replace_input("/build ");
    assert_eq!(web.active_argument_hint(), None);
}

#[test]
fn daemon_work_mode_updated_switches_badge_immediately_and_opens_build_review() {
    use crate::app::state::SlashPanel;
    use crate::app::update::chat::daemon::on_daemon_client_event;
    use crate::chat::work_mode::{BuildReviewRequest, ReviewBody, ReviewedFile};
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{DaemonEvent, EventEnvelope};

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-wm-live".into());
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Build
    );

    // 轮中 Agent 主动调用 enter_plan：收到 WorkModeUpdated 后输入框右上角模式必须立即切到 Plan。
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-wm-live".into(),
                work_mode: WorkMode::Plan,
                work_mode_epoch: 1,
                bound_docs: vec!["docs/design.md".into()],
                pending_build_review: None,
                open_review_panel: false,
            },
        }]),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.work_mode, WorkMode::Plan);
    assert_eq!(lx.work_mode_epoch, 1);
    assert_eq!(lx.plan_bound_docs, vec!["docs/design.md".to_string()]);
    assert!(lx.slash.is_none());

    // 轮中 Agent 调用 request_build：收到 WorkModeUpdated(open_review_panel=true) 后立即弹出 BuildReview 面板。
    let review = BuildReviewRequest::new(
        "sess-wm-live".into(),
        "req-1".into(),
        1,
        "Add --version".into(),
        ReviewBody::Documents {
            files: vec![ReviewedFile {
                path: "docs/design.md".into(),
                sha256: "abc".into(),
                bytes: 42,
            }],
        },
    );
    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 2_000,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-wm-live".into(),
                work_mode: WorkMode::Plan,
                work_mode_epoch: 1,
                bound_docs: vec!["docs/design.md".into()],
                pending_build_review: Some(review.clone()),
                open_review_panel: true,
            },
        }]),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.pending_build_review, Some(review));
    assert!(
        matches!(lx.slash, Some(SlashPanel::BuildReview(_))),
        "request_build 后 TUI 必须立即弹出 Build Approval 面板"
    );
}

#[test]
fn daemon_multi_question_ask_projects_all_questions_and_collects_both_answers() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;
    use crate::app::update::chat::daemon::on_daemon_client_event;
    use crate::chat::tools::ask::{AskOption, AskQuestion};
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{AttentionPrompt, DaemonEvent, EventEnvelope};

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-ask-multi".into());

    let questions = vec![
        AskQuestion {
            id: "version_source".into(),
            header: "Version".into(),
            question: "Where should version come from?".into(),
            multi_select: false,
            options: vec![
                AskOption {
                    label: "Const".into(),
                    description: "Hardcoded const".into(),
                    preview: Some("const VERSION = \"0.1.0\";".into()),
                },
                AskOption {
                    label: "Cargo".into(),
                    description: "From Cargo.toml".into(),
                    preview: None,
                },
            ],
        },
        AskQuestion {
            id: "cli_behavior".into(),
            header: "CLI".into(),
            question: "How to parse --version?".into(),
            multi_select: false,
            options: vec![
                AskOption {
                    label: "Any position".into(),
                    description: "Match anywhere".into(),
                    preview: None,
                },
                AskOption {
                    label: "First arg".into(),
                    description: "Only argv[1]".into(),
                    preview: None,
                },
            ],
        },
    ];

    assert!(on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 1_000,
            event: DaemonEvent::AttentionRaised {
                session_id: "sess-ask-multi".into(),
                workspace: "/ws".into(),
                title: "Ask test".into(),
                request_id: "call-ask-2q".into(),
                prompt: AttentionPrompt::AskUser {
                    questions: questions.clone(),
                    required: vec![true, true],
                    source: None,
                    question: questions[0].question.clone(),
                    options: vec!["Const".into(), "Cargo".into()],
                    allow_custom: true,
                },
            },
        }]),
    ));

    let ask = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .ask
        .as_ref()
        .expect("ask state");
    assert_eq!(ask.questions.len(), 2, "多题 ask 必须完整投影全部题目");
    assert_eq!(ask.questions[0].id, "version_source");
    assert_eq!(ask.questions[1].id, "cli_behavior");
    assert_eq!(ask.questions[0].options[0].description, "Hardcoded const");
    assert!(ask.questions[0].options[0].preview.is_some());

    // 回答第 1 题：只前进到第 2 题，绝不提前提交！
    state.effects.clear();
    assert!(crate::app::update::chat::ask::apply_input(
        &mut state,
        pane,
        LxInput::Enter
    ));
    assert!(
        state.effects.is_empty(),
        "回答第 1 题后不应提前提交 AnswerAsk"
    );
    let ask = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .ask
        .as_ref()
        .expect("still asking q2");
    assert_eq!(ask.current, 1);

    // 回答第 2 题：进入 Submit 汇总页，再按 Enter 提交全部两题答案。
    assert!(crate::app::update::chat::ask::apply_input(
        &mut state,
        pane,
        LxInput::Enter
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ask
            .as_ref()
            .expect("confirm tab")
            .is_confirm()
    );
    assert!(crate::app::update::chat::ask::apply_input(
        &mut state,
        pane,
        LxInput::Enter
    ));

    let answered = state.effects.iter().find_map(|eff| match eff {
        Effect::AnswerAsk { submission, .. } => Some(submission.answers.clone()),
        _ => None,
    });
    let answers = answered.expect("AnswerAsk effect");
    assert_eq!(
        answers.get("version_source"),
        Some(&vec!["Const".to_string()])
    );
    assert_eq!(
        answers.get("cli_behavior"),
        Some(&vec!["Any position".to_string()])
    );
}

#[test]
fn persistence_pump_defers_resolve_build_review_and_work_mode_pump_switches_to_build() {
    use crate::chat::work_mode::{BuildReviewDecision, BuildReviewRequest, ReviewBody};
    use crate::db::Database;
    use crate::db::service::Persistence;
    use crate::event::chat::pump_work_mode_effects;

    let dir = std::env::temp_dir().join(format!(
        "lx-wm-approve-pump-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let doc = dir.join("design.md");
    std::fs::write(&doc, "# Design\nReady\n").expect("write doc");
    let db_path = dir.join("lx.db");
    let db = Database::open(&db_path).expect("open db");
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn = db.begin_turn(&dir, None, "plan it", &model).expect("turn");
    let snap = db
        .set_session_work_mode(
            &turn.session_id,
            WorkMode::Plan,
            Some(&["design.md".into()]),
            true,
        )
        .expect("enter plan");
    let verified = crate::chat::work_mode::verify_bound_documents(&dir, &["design.md".into()])
        .expect("verify doc");
    let req = BuildReviewRequest::new(
        turn.session_id.clone(),
        "req-approve-1".into(),
        snap.epoch,
        "Add --version".into(),
        ReviewBody::Documents { files: verified },
    );
    db.create_build_review(&req).expect("create review");

    let mut persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.set_project_root(Some(dir.clone()));
        target.lx.cwd_switch.active_cwd = Some(dir.clone());
        target.lx.chat.session_id = Some(turn.session_id.clone());
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = snap.epoch;
        target.lx.plan_bound_docs = vec!["design.md".into()];
        target.lx.pending_build_review = Some(req.clone());
    }
    state.effects.clear();
    state.effects.push(Effect::ResolveBuildReview {
        pane,
        session_id: req.session_id.clone(),
        request_id: req.request_id.clone(),
        epoch: req.epoch,
        content_version: req.content_version.clone(),
        operation_id: "op-1".into(),
        decision: BuildReviewDecision::ApproveAndBuild,
    });

    // 回归 sess-18f299da6d3aaf60-0：persistence.pump 绝不能吞掉 ResolveBuildReview！
    let _ = persistence.pump(&mut state);
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ResolveBuildReview { .. })),
        "persistence.pump 必须保留 ResolveBuildReview 交由事件层执行"
    );

    assert!(pump_work_mode_effects(&mut state, &persistence));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.work_mode,
        WorkMode::Build,
        "批准后必须立刻切换到 Build 模式"
    );
    assert!(target.lx.pending_build_review.is_none());
    assert!(target.lx.plan_bound_docs.is_empty());

    let db = Database::open(&db_path).expect("reopen db");
    let persisted = db.session_work_mode(&turn.session_id).expect("read wm");
    assert_eq!(persisted.mode, WorkMode::Build);
    assert!(persisted.pending_review.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn build_review_panel_splits_short_header_meta_and_context_lines_and_supersedes_on_manual_send() {
    use crate::app::state::lx::work_mode::BuildReviewPanel;
    use crate::chat::work_mode::{
        BuildReviewDecision, BuildReviewRequest, ReviewBody, ReviewedFile,
    };

    let req = BuildReviewRequest::new(
        "sess-draft".into(),
        "req-draft-1".into(),
        1,
        "lx-verify 增加 --version 与 README".into(),
        ReviewBody::Documents {
            files: vec![
                ReviewedFile {
                    path: "lx-verify/docs/design.md".into(),
                    sha256: "aaa".into(),
                    bytes: 100,
                },
                ReviewedFile {
                    path: "lx-verify/docs/task.md".into(),
                    sha256: "bbb".into(),
                    bytes: 80,
                },
            ],
        },
    );
    let panel = BuildReviewPanel::for_review(req.clone());
    assert!(
        panel.header_meta.starts_with("2 docs · v:"),
        "标题右侧必须精简为文档数 + 短指纹：{}",
        panel.header_meta
    );
    assert_eq!(panel.context_lines.len(), 2);
    assert_eq!(panel.context_lines[0].0, "plan");
    assert_eq!(
        panel.context_lines[0].1,
        "lx-verify 增加 --version 与 README"
    );
    assert_eq!(panel.context_lines[1].0, "docs");

    let mut state = ready_state("work-mode-supersede-on-send");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-draft".into());
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 1;
        target.lx.plan_bound_docs = vec!["docs/feature/demo/design.md".into()];
        target.lx.pending_build_review = Some(req.clone());
        target.lx.replace_input("补充一下边界条件");
    }
    state.effects.clear();

    // Plan 待审态关闭面板后直接发普通消息：不再弹窗拦截，自动作废旧提案（保留绑定文档），
    // 并把纯净用户消息直接发往 Plan 模式，同时记录 superseded 标题供系统 `<turn_context>` 注入。
    assert!(crate::app::update::try_send(&mut state, pane));
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::ResolveBuildReview {
                decision: BuildReviewDecision::RequestChanges { feedback },
                ..
            } if feedback.is_empty()
        )),
        "发新消息应自动作废旧待审提案"
    );
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::BeginChatTurn { draft, .. } if draft == "补充一下边界条件"
        )),
        "用户消息必须保持纯净，不得拼接 XML 标签"
    );
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "发消息不得再弹出 BuildReview 选择面板");
    assert_eq!(lx.work_mode, WorkMode::Plan, "仍保持 Plan 模式");
    assert!(lx.pending_build_review.is_none(), "旧待审提案必须已清空");
    assert_eq!(
        lx.plan_bound_docs,
        vec!["docs/feature/demo/design.md".to_string()],
        "自动作废旧提案时必须保留 plan_bound_docs"
    );
    assert_eq!(
        lx.superseded_build_review_title.as_deref(),
        Some(req.title.as_str()),
        "应记录被取代的提案标题供 `<turn_context>` 系统注入"
    );
}

#[test]
fn build_review_panel_passes_context_usage_and_dispatches_compact_and_build_decisions() {
    let mut state = ready_state("work-mode-compact-dispatch");
    let pane = focus_pane(&state);
    let req = BuildReviewRequest {
        request_id: "rev-compact-1".into(),
        session_id: "sess-compact-1".into(),
        epoch: 1,
        title: "Compact plan".into(),
        body: ReviewBody::Proposal {
            text: "Implement compact build".into(),
        },
        content_version: "abcdef1234567890".into(),
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.clear();
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 1;
        target.lx.chat.session_id = Some("sess-compact-1".into());
        target.lx.chat.status.context_limit = Some(200_000);
        target.lx.chat.status.input_tokens = Some(156_000); // 78% >= 40%
    }

    // 78% 上下文占用：打开审批面板时压缩执行项自动置顶为第 1 项（默认高亮），共 3 项。
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req.clone());
    {
        let Some(SlashPanel::BuildReview(panel)) =
            state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
        else {
            panic!("BuildReview panel must open");
        };
        assert_eq!(panel.options.len(), 4);
        assert_eq!(
            panel.options[0].kind,
            BuildReviewOptionKind::CompactAndBuild
        );
        assert_eq!(
            panel.options[1].kind,
            BuildReviewOptionKind::ApproveAndBuild
        );
        assert_eq!(
            panel.options[2].kind,
            BuildReviewOptionKind::ReturnToBuildEmpty
        );
        assert_eq!(panel.options[3].kind, BuildReviewOptionKind::StayInPlan);
        assert!(panel.options[0].label.contains("78% used"));
    }

    // 直接回车：发出 BuildReviewDecision::CompactAndBuild。
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::CompactAndBuild,
            ..
        }
    )));

    // 输入框有附言时（如 `/build\n...` 留下的草稿），确认发出 CompactAndBuildWithMessage。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("focus core\nadd tests");
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req.clone());
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::CompactAndBuildWithMessage { message },
            ..
        } if message == "focus core\nadd tests"
    )));

    // 正在压缩时拒绝重复触发 CompactAndBuild 并弹窗格内 toast。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .start("op-busy".into(), 100);
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req);
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ResolveBuildReview { .. })),
        "压缩在途不得重复发射 CompactAndBuild"
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_some());
}

#[test]
fn build_review_stay_in_plan_then_send_does_not_reopen_panel() {
    let mut state = ready_state("work-mode-stay-and-send");
    let pane = focus_pane(&state);
    let req = BuildReviewRequest {
        request_id: "rev-stay-1".into(),
        session_id: "sess-stay-1".into(),
        epoch: 1,
        title: "Stay and continue plan".into(),
        body: ReviewBody::Proposal {
            text: "Plan text".into(),
        },
        content_version: "ver1234567890".into(),
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 1;
        target.lx.plan_bound_docs = vec!["docs/feature/demo/design.md".into()];
        target.lx.chat.session_id = Some("sess-stay-1".into());
        target.lx.clear_for_command();
    }

    // 打开面板并选 StayInPlan 关闭。
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req.clone());
    if let Some(SlashPanel::BuildReview(p)) = state
        .pane_mut_anywhere(pane)
        .and_then(|t| t.lx.slash.as_mut())
    {
        let idx = p
            .options
            .iter()
            .position(|o| o.kind == BuildReviewOptionKind::StayInPlan)
            .expect("StayInPlan option");
        p.window.active = idx;
    }
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_build_review
            .is_some(),
        "仅关闭面板时保留 pending_build_review，供 `/build` 重开"
    );

    // 随后直接输入消息并回车：自动作废旧提案并直接发送，不弹选择面板。
    state.effects.clear();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("为什么这里不用 trait？");
    assert!(crate::app::update::try_send(&mut state, pane));
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_build_review
            .is_none()
    );

    // 模拟本轮流式结束：不再自动重弹旧 Build Approval 面板。
    let key = crate::app::state::RequestKey {
        pane,
        session: "sess-stay-1".into(),
        generation: state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .generation_counter,
    };
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request =
        crate::app::state::RequestState::Streaming {
            key: key.clone(),
            assistant_id: "asst-plan-1".into(),
        };
    assert!(crate::app::update::chat::on_stream_finished(
        &mut state,
        &key,
        &crate::chat::StopReason::Complete,
        crate::db::chat::Usage::default(),
        crate::db::chat::Usage::default(),
        crate::chat::agent_loop::TurnThroughput::default(),
    ));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.slash.is_none(),
        "仅在模型重新调用 request_build 时才应再弹出 Build Approval 面板"
    );
}

#[test]
fn multiline_plan_and_build_commands_submit_and_preserve_notes() {
    let mut state = ready_state("work-mode-multiline-slash");
    let pane = focus_pane(&state);

    // 1. `/plan\n多行任务` 在 Build 下切入 Plan 并发送多行正文
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("/plan\nfirst line\nsecond line");
    assert!(crate::app::update::try_send(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Plan
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::BeginChatTurn { draft, .. } if draft == "first line\nsecond line"
    )));

    // 2. `line 1\n/plan` 与 `line 1\n/build` 按普通消息发送，不拦截为命令
    state.effects.clear();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("line 1\n/build");
    assert!(!crate::app::update::chat::work_mode::try_submit_work_mode_command(&mut state, pane));

    // 3. `/build\n多行附言` 在 Plan 下打开面板并剥离 `/build`、保留多行附言作草稿
    let req = BuildReviewRequest {
        request_id: "rev-ml-1".into(),
        session_id: "sess-ml-1".into(),
        epoch: 1,
        title: "Multiline build note".into(),
        body: ReviewBody::Proposal {
            text: "Plan".into(),
        },
        content_version: "verml1234567".into(),
    };
    {
        let t = state.pane_mut_anywhere(pane).expect("pane");
        t.lx.pending_build_review = Some(req);
        t.lx.replace_input("/build\nfocus core\nadd tests");
    }
    assert!(crate::app::update::chat::work_mode::try_submit_work_mode_command(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(matches!(target.lx.slash, Some(SlashPanel::BuildReview(_))));
    assert_eq!(target.lx.input, "focus core\nadd tests");
}

#[test]
fn shift_tab_switches_modes_opens_qa_four_option_panel_and_confirms_active_item() {
    use crate::app::actions::LxInput;
    use crate::app::state::ChatMessageView;
    use crate::app::update::apply_lx_input;

    let mut state = ready_state("work-mode-shift-tab-qa");
    let pane = focus_pane(&state);

    // 1. Build 模式下按 Shift+Tab 直接切入 Plan 并保留草稿
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("draft note");
    apply_lx_input(&mut state, LxInput::PrevStep);
    {
        let t = state.pane_anywhere(pane).expect("pane");
        assert_eq!(t.lx.work_mode, WorkMode::Plan);
        assert_eq!(t.lx.input, "draft note");
        assert!(t.lx.slash.is_none());
    }

    // 2. Plan 模式下讨论多轮 Q&A（无正式 request_build，甚至含未提交 bound_docs）后按 Shift+Tab 弹出 4 项选择面板
    {
        let t = state.pane_mut_anywhere(pane).expect("pane");
        t.lx.chat.messages.push(ChatMessageView {
            id: "m-qa-1".into(),
            sequence: 1,
            kind: "chat".into(),
            role: "user".into(),
            status: "complete".into(),
            turn_index: 1,
            shell: None,
            steps: Vec::new(),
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
        });
        t.lx.plan_bound_docs = vec!["docs/feature/qa/design.md".into()];
    }
    apply_lx_input(&mut state, LxInput::PrevStep);
    {
        let t = state.pane_anywhere(pane).expect("pane");
        let Some(SlashPanel::BuildReview(panel)) = t.lx.slash.as_ref() else {
            panic!("Shift+Tab in Plan with Q&A must open BuildReview panel");
        };
        assert!(!panel.is_empty_plan());
        assert_eq!(panel.options.len(), 4);
        assert_eq!(
            panel.options[0].kind,
            BuildReviewOptionKind::BuildFromPlanContext
        );
        assert_eq!(
            panel.options[1].kind,
            BuildReviewOptionKind::CompactAndBuildFromPlanContext
        );
        assert_eq!(
            panel.options[2].kind,
            BuildReviewOptionKind::ReturnToBuildEmpty
        );
        assert_eq!(panel.options[3].kind, BuildReviewOptionKind::StayInPlan);
        assert_eq!(t.lx.input, "draft note");
    }

    // 3. 面板已打开时再按 Shift+Tab 直接确认当前高亮项（BuildFromPlanContext），切 Build 并发送带附言的 <build_approved>
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::PrevStep);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert!(target.lx.slash.is_none());
    assert!(target.lx.plan_bound_docs.is_empty());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::BeginChatTurn { draft, .. }
            if draft.contains("<build_approved>")
                && draft.contains("docs/feature/qa/design.md")
                && draft.contains("draft note")
    )));
}

#[test]
fn plan_context_compact_and_switch_only_options_work_cleanly() {
    use crate::app::state::ChatMessageView;

    let mut state = ready_state("work-mode-qa-compact-switch-only");
    let pane = focus_pane(&state);
    {
        let t = state.pane_mut_anywhere(pane).expect("pane");
        t.lx.work_mode = WorkMode::Plan;
        t.lx.work_mode_epoch = 2;
        t.lx.chat.session_id = Some("sess-qa-compact".into());
        t.lx.chat.status.context_limit = Some(100_000);
        t.lx.chat.status.input_tokens = Some(52_000); // 52% >= 40%
        t.lx.chat.messages.push(ChatMessageView {
            id: "m-1".into(),
            sequence: 1,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 1,
            shell: None,
            steps: Vec::new(),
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
        });
        t.lx.replace_input("focus tests");
    }

    // >= 40% 时第 1 项为 CompactAndBuildFromPlanContext
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.work_mode,
        WorkMode::Plan,
        "压缩完成前仍停留在 Plan 模式"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::CompactAndBuildFromPlanContext {
            session_id,
            epoch: 2,
            custom_message: Some(msg),
            ..
        } if session_id == "sess-qa-compact" && msg == "focus tests"
    )));

    // 选第 3 项 Switch to Build only：不发新轮、保留草稿并切回 Build
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    if let Some(SlashPanel::BuildReview(panel)) = state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .slash
        .as_mut()
    {
        panel.window.active = 2;
    }
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Build);
    assert_eq!(target.lx.input, "focus tests");
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. }))
    );
}

#[test]
fn explicit_build_execution_recognizer_table() {
    use crate::app::update::chat::work_mode::is_explicit_build_execution_command;
    use crate::chat::work_mode::ReviewedFile;

    let two_md = ReviewBody::Documents {
        files: vec![
            ReviewedFile {
                path: "docs/feature/demo/design.md".into(),
                sha256: "aaa".into(),
                bytes: 100,
            },
            ReviewedFile {
                path: "docs/feature/demo/task.md".into(),
                sha256: "bbb".into(),
                bytes: 100,
            },
        ],
    };
    let one_md = ReviewBody::Documents {
        files: vec![ReviewedFile {
            path: "docs/feature/demo/design.md".into(),
            sha256: "aaa".into(),
            bytes: 100,
        }],
    };
    let proposal = ReviewBody::Proposal {
        text: "Step 1 -> Step 2".into(),
    };

    // 正例
    assert!(is_explicit_build_execution_command(
        "根据 这两个 md 执行任务",
        &two_md
    ));
    assert!(is_explicit_build_execution_command("批准并执行", &two_md));
    assert!(is_explicit_build_execution_command(
        "approve and build",
        &proposal
    ));
    assert!(is_explicit_build_execution_command(
        "根据 design.md 和 task.md 执行任务",
        &two_md
    ));
    let template = "\
## Supplementary Requirements

- Requirements:
  - 根据 这两个 md 执行任务
  - 必须使用代码检索mcp（codegraph、codebase memory）
  - 编写代码需要在 .worktrees 新建git工作区执行，在工作区执行任务，任务执行完成后询问用户是否合并
  - agent完成一个task就提交一次
  - agent执行完成后必须编写测试代码进行测试
  - 需要大量搜索时，可以委派explore，最大并行 3 个，不要委派其他类型的subagent
";
    assert!(is_explicit_build_execution_command(template, &two_md));

    // 反例：文档数不匹配
    assert!(!is_explicit_build_execution_command(
        "根据 这两个 md 执行任务",
        &one_md
    ));
    assert!(!is_explicit_build_execution_command(
        "根据 这两个 md 执行任务",
        &proposal
    ));

    // 反例：模糊、否定、问句、条件、引用、标题、未知约束、先改方案
    for rejected in [
        "好",
        "继续",
        "可以",
        "先不要执行",
        "如果我说批准并执行呢？",
        "先改设计再执行",
        "按方案执行，但先等我确认",
        "> 批准并执行",
        "# Execute Task",
        "```text\n批准并执行\n```",
        "## Supplementary Requirements\n\n- Requirements:\n  - 批准并执行\n  - 顺便把整个架构重写一下",
        "## Supplementary Requirements\n\n- Requirements:\n  - 批准并执行\n  - approve and build",
    ] {
        assert!(
            !is_explicit_build_execution_command(rejected, &two_md),
            "must reject: {rejected:?}"
        );
    }
}

#[test]
fn direct_composer_explicit_execution_emits_approve_and_rejects_non_direct_sources() {
    use crate::chat::work_mode::{BuildReviewDecision, ReviewedFile};

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let req = BuildReviewRequest {
        request_id: "rev-direct-1".into(),
        session_id: "sess-direct-1".into(),
        epoch: 3,
        title: "Two-doc plan".into(),
        body: ReviewBody::Documents {
            files: vec![
                ReviewedFile {
                    path: "docs/feature/x/design.md".into(),
                    sha256: "h1".into(),
                    bytes: 42,
                },
                ReviewedFile {
                    path: "docs/feature/x/task.md".into(),
                    sha256: "h2".into(),
                    bytes: 42,
                },
            ],
        },
        content_version: "ver-direct-1".into(),
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 3;
        target.lx.chat.session_id = Some("sess-direct-1".into());
        target.lx.pending_build_review = Some(req.clone());
        target.lx.replace_input("根据 这两个 md 执行任务");
    }
    state.effects.clear();

    // 1. 真实主输入框直接提交：只发一次 ApproveAndBuildWithMessage（原稿完整透传），绝不发 RequestChanges 或 BeginChatTurn。
    assert!(try_send(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            request_id,
            epoch: 3,
            content_version,
            decision: BuildReviewDecision::ApproveAndBuildWithMessage { message },
            ..
        } if request_id == "rev-direct-1"
            && content_version == "ver-direct-1"
            && message == "根据 这两个 md 执行任务"
    )));
    assert!(!state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::RequestChanges { .. },
            ..
        } | Effect::BeginChatTurn { .. }
    )));

    // 2. 合成轮（非直接主输入框提交）即使文本完全一致也不得自动批准。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.pending_build_review = Some(req);
        target.lx.replace_input("根据 这两个 md 执行任务");
    }
    state.effects.clear();
    assert!(crate::app::update::chat::try_send_synthetic(
        &mut state, pane
    ));
    assert!(!state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::ApproveAndBuildWithMessage { .. },
            ..
        }
    )));
}

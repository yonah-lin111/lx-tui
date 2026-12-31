//! T2.1 工作模式（`/plan`、`/build`、忙时拒绝与独立 Build Approval 面板）纯状态测试。

use super::*;
use crate::app::effects::Effect;
use crate::app::state::lx::work_mode::BuildReviewOptionKind;
use crate::app::state::{LxEntry, RequestKey, RequestState, SlashCommand, SlashEntry, SlashPanel};
use crate::chat::work_mode::{BuildReviewDecision, BuildReviewRequest, ReviewBody, WorkMode};

fn select_build_option(state: &mut AppState, pane: PaneId, kind: BuildReviewOptionKind) {
    let Some(SlashPanel::BuildReview(panel)) = state
        .pane_mut_anywhere(pane)
        .and_then(|t| t.lx.slash.as_mut())
    else {
        panic!("expected BuildReview panel to be open");
    };
    let idx = panel
        .options
        .iter()
        .position(|opt| opt.kind == kind)
        .unwrap_or_else(|| panic!("expected option {kind:?} in panel"));
    panel.window.set_active(idx);
}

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
    assert!(panel.is_empty_plan());
    assert_eq!(
        panel.active_option().map(|o| &o.kind),
        Some(&BuildReviewOptionKind::StayInPlan),
        "空 Plan 面板必须默认选中 Stay in plan"
    );

    select_build_option(&mut state, pane, BuildReviewOptionKind::ReturnToBuildEmpty);
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.work_mode,
        WorkMode::Plan,
        "已有会话不得乐观切 Build，须由事件层事务提交后回写"
    );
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
            Effect::SwitchToBuildOnly {
                session_id,
                epoch: 1,
                expected_pending_request_id: None,
                ..
            } if session_id == "sess-empty-plan"
        )),
        "退出空 Plan 必须发射受条件保护的 SwitchToBuildOnly 事务"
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

    // 打开审批面板，默认高亮 Stay in plan -> 直接 Enter 只收起，保持 Plan 且保留待审提案。
    assert!(try_send(&mut state, pane));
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

    // 重新打开 `/build`，显式选中 Approve and build -> 发射类型化 ResolveBuildReview（不直接改模式，等主机事务确认）。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("/build");
    assert!(try_send(&mut state, pane));
    select_build_option(&mut state, pane, BuildReviewOptionKind::ApproveAndBuild);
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
                authoritative: false,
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
                authoritative: false,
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
    assert_eq!(panel.context_lines.len(), 3);
    assert_eq!(panel.context_lines[0].0, "plan");
    assert_eq!(
        panel.context_lines[0].1,
        "lx-verify 增加 --version 与 README"
    );
    assert_eq!(panel.context_lines[1].0, "docs");
    assert_eq!(
        panel.context_lines[2].1,
        crate::ui::text::work_mode::LX_BUILD_REVIEW_DOC_SCOPE_NOTE
    );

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

    // Plan 文档型待审态关闭面板后直接发普通消息（T3.1 / C03 / D1）：
    // 保留 pending_build_review 与 plan_bound_docs，不发 RequestChanges，不写 superseded 标题，
    // 直接把纯净用户消息发往 Plan 模式。
    assert!(crate::app::update::try_send(&mut state, pane));
    assert!(
        !state.effects.iter().any(|e| matches!(
            e,
            Effect::ResolveBuildReview {
                decision: BuildReviewDecision::RequestChanges { .. },
                ..
            }
        )),
        "文档型提案的普通追问不得自动作废旧待审提案"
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
    assert!(
        lx.pending_build_review.is_some(),
        "文档型待审提案讨论后必须保留审批资格"
    );
    assert_eq!(
        lx.plan_bound_docs,
        vec!["docs/feature/demo/design.md".to_string()],
        "保留 plan_bound_docs"
    );
    assert!(
        lx.superseded_build_review_title.is_none(),
        "文档型提案保留时不得注入 superseded 标题"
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

    // 显式选择 CompactAndBuild 后回车：发出 BuildReviewDecision::CompactAndBuild。
    select_build_option(&mut state, pane, BuildReviewOptionKind::CompactAndBuild);
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::CompactAndBuild,
            ..
        }
    )));

    // 输入框有附言时（如 `/build\n...` 留下的草稿），显式选择后发出 CompactAndBuildWithMessage。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .replace_input("focus core\nadd tests");
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req.clone());
    select_build_option(&mut state, pane, BuildReviewOptionKind::CompactAndBuild);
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
    select_build_option(&mut state, pane, BuildReviewOptionKind::CompactAndBuild);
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

    // 3. 面板已打开时再按 Shift+Tab 只收起面板（保留草稿，保持 Plan），绝不确认执行！
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::PrevStep);
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.work_mode, WorkMode::Plan);
        assert!(target.lx.slash.is_none());
        assert_eq!(target.lx.input, "draft note");
        assert!(state.effects.is_empty());
    }

    // 4. 再次 Shift+Tab 打开面板，显式方向键选中 BuildFromPlanContext 后按 Enter 才切 Build 并发送带附言的 <build_approved>。
    apply_lx_input(&mut state, LxInput::PrevStep);
    select_build_option(
        &mut state,
        pane,
        BuildReviewOptionKind::BuildFromPlanContext,
    );
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Enter);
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

    // >= 40% 时第 1 项为 CompactAndBuildFromPlanContext，默认仍选中 StayInPlan。
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    select_build_option(
        &mut state,
        pane,
        BuildReviewOptionKind::CompactAndBuildFromPlanContext,
    );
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

    // 显式选中 Switch to Build only：不发新轮、保留草稿并发射受条件保护的 SwitchToBuildOnly 事务
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    select_build_option(&mut state, pane, BuildReviewOptionKind::ReturnToBuildEmpty);
    state.effects.clear();
    assert!(crate::app::update::chat::work_mode::apply_build_review_enter(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Plan);
    assert_eq!(target.lx.input, "focus tests");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SwitchToBuildOnly {
            session_id,
            epoch: 2,
            ..
        } if session_id == "sess-qa-compact"
    )));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { .. }))
    );
}

/// T2.1 / R3：自然语言直批已彻底拆除。任何执行措辞、双 MD 指代、模板或默认短句在 Plan 模式下
/// 直接发送都只作为普通 Plan 消息提交，绝不触发审批或切 Build。
#[test]
fn r3_natural_language_execution_phrases_never_approve_or_switch_to_build() {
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
    let proposal = ReviewBody::Proposal {
        text: "Step 1 -> Step 2".into(),
    };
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
    let samples = [
        "批准并执行",
        "按方案执行",
        "approve and build",
        "根据这两个md执行任务",
        "根据design.md和task.md执行任务",
        template,
        "Implement the plan.",
        "为什么拆成两个阶段？",
        "先不要执行",
        "```text\n/build\n```",
    ];

    for (body_label, body) in [("documents", two_md), ("proposal", proposal)] {
        for sample in samples {
            let mut state = ready_state("");
            let pane = focus_pane(&state);
            let req = BuildReviewRequest::new(
                "sess-r3".into(),
                "rev-r3".into(),
                3,
                "Demo Plan".into(),
                body.clone(),
            );
            {
                let target = state.pane_mut_anywhere(pane).expect("pane");
                target.lx.work_mode = WorkMode::Plan;
                target.lx.work_mode_epoch = 3;
                target.lx.chat.session_id = Some("sess-r3".into());
                target.lx.pending_build_review = Some(req);
                target.lx.replace_input(sample);
            }
            state.effects.clear();

            assert!(try_send(&mut state, pane));
            let target = state.pane_anywhere(pane).expect("pane");
            assert_eq!(
                target.lx.work_mode,
                WorkMode::Plan,
                "R3 ({body_label}): {sample:?} 不得切 Build"
            );
            let approved_count = state
                .effects
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        Effect::ResolveBuildReview {
                            decision: BuildReviewDecision::ApproveAndBuild
                                | BuildReviewDecision::ApproveAndBuildWithMessage { .. }
                                | BuildReviewDecision::CompactAndBuild
                                | BuildReviewDecision::CompactAndBuildWithMessage { .. },
                            ..
                        } | Effect::CompactAndBuildFromPlanContext { .. }
                    )
                })
                .count();
            assert_eq!(
                approved_count, 0,
                "R3 ({body_label}): {sample:?} 不得发射任何批准/执行效应"
            );
            assert!(
                !state.effects.iter().any(|e| matches!(
                    e,
                    Effect::PersistWorkMode {
                        mode: WorkMode::Build,
                        ..
                    }
                )),
                "R3 ({body_label}): {sample:?} 不得切 Build"
            );
            let turns: Vec<&str> = state
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::BeginChatTurn { draft, .. } => Some(draft.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                turns,
                vec![sample.trim()],
                "R3 ({body_label}): 普通发送必须按原稿进入单次 BeginChatTurn"
            );
        }
    }
}

/// R4 / K1 / K2 / K3 / K6 / K7 / K8：四种面板默认 Stay、键鼠防误批、编辑重置、命令头只剥一次与压缩草稿修订号还原。
#[test]
fn r4_k1_k2_k3_k6_k7_k8_build_review_panel_safety_and_draft_rules() {
    use crate::app::actions::LxInput;
    use crate::app::state::lx::work_mode::{
        BuildReviewPanel, PendingBuildAfterCompact, PendingBuildSource,
    };
    use crate::app::update::{apply_lx_input, hover_lx_slash, scroll_lx_slash, select_lx_slash};

    let req = BuildReviewRequest::new(
        "sess-k".into(),
        "rev-k1".into(),
        2,
        "Plan K".into(),
        ReviewBody::Proposal {
            text: "Plan body".into(),
        },
    );

    // K1: 四种构造路径（含不同上下文占比）全部默认选中 StayInPlan。
    for panel in [
        BuildReviewPanel::for_review_with_usage(req.clone(), None),
        BuildReviewPanel::for_review_with_usage(req.clone(), Some(39)),
        BuildReviewPanel::for_review_with_usage(req.clone(), Some(40)),
        BuildReviewPanel::for_plan_context_with_usage(&["docs/a.md".into()], Some(55)),
        BuildReviewPanel::for_empty_plan(),
        BuildReviewPanel::for_needs_review(&["docs/a.md".into()]),
    ] {
        assert_eq!(
            panel.active_option().map(|o| &o.kind),
            Some(&BuildReviewOptionKind::StayInPlan),
            "K1: 所有面板必须默认选中 StayInPlan"
        );
    }

    // K1 + K2: 打开面板后 Tab 只消费不确认；hover 执行项不改变选中项；Enter 仅收起；Esc / Shift+Tab 仅收起。
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.work_mode = WorkMode::Plan;
        target.lx.work_mode_epoch = 2;
        target.lx.chat.session_id = Some("sess-k".into());
        target.lx.replace_input("keep my draft");
    }
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req.clone());
    state.effects.clear();

    // Tab 消费但不关闭、不确认
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::BuildReview(_))
    ));
    assert!(state.effects.is_empty());

    // hover 第 0 项（执行项）：BuildReview 面板禁止 hover 修改选中项！
    assert!(!hover_lx_slash(&mut state, pane, 0));
    // 直接 Enter：执行 StayInPlan，仅收起并记录 dismissed_build_review_id，保留草稿。
    apply_lx_input(&mut state, LxInput::Enter);
    {
        let t = state.pane_anywhere(pane).expect("pane");
        assert!(t.lx.slash.is_none());
        assert_eq!(t.lx.work_mode, WorkMode::Plan);
        assert_eq!(t.lx.input, "keep my draft");
        assert_eq!(t.lx.dismissed_build_review_id.as_deref(), Some("rev-k1"));
        assert!(state.effects.is_empty());
    }

    // K3: 方向键选中执行项后，滚轮真正滚动面板 -> 撤销执行选择回到 StayInPlan，Enter 不执行。
    crate::app::update::chat::work_mode::open_build_review_panel(&mut state, pane, req.clone());
    select_build_option(&mut state, pane, BuildReviewOptionKind::ApproveAndBuild);
    assert!(scroll_lx_slash(&mut state, pane, 1, 0));
    {
        let Some(SlashPanel::BuildReview(p)) =
            state.pane_anywhere(pane).expect("pane").lx.slash.as_ref()
        else {
            panic!("panel should remain open");
        };
        assert_eq!(
            p.active_option().map(|o| &o.kind),
            Some(&BuildReviewOptionKind::StayInPlan),
            "K3: 滚动面板后必须撤销执行选择回到 StayInPlan"
        );
    }

    // K6: 选中执行项后编辑器内容变化 -> 自动重置为 StayInPlan；重新选择后确认带上最新草稿一次。
    select_build_option(&mut state, pane, BuildReviewOptionKind::ApproveAndBuild);
    apply_lx_input(&mut state, LxInput::Char('!'));
    {
        let t = state.pane_anywhere(pane).expect("pane");
        assert_eq!(t.lx.input, "keep my draft!");
        let Some(SlashPanel::BuildReview(p)) = t.lx.slash.as_ref() else {
            panic!("panel should stay open after editing draft");
        };
        assert_eq!(
            p.active_option().map(|o| &o.kind),
            Some(&BuildReviewOptionKind::StayInPlan),
            "K6: 编辑草稿后必须自动撤销之前的执行选择"
        );
    }
    // 点击有效执行行（index 0）只触发一次批准且携带最新草稿。
    state.effects.clear();
    assert!(select_lx_slash(&mut state, pane, 0));
    let approve_effects: Vec<_> = state
        .effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::ResolveBuildReview {
                    decision: BuildReviewDecision::ApproveAndBuildWithMessage { message },
                    ..
                } if message == "keep my draft!"
            )
        })
        .collect();
    assert_eq!(approve_effects.len(), 1);

    // K7: `/build /build is a command` 只剥第一层命令头，确认执行时不再二次剥离。
    {
        let t = state.pane_mut_anywhere(pane).expect("pane");
        t.lx.pending_build_review = Some(req.clone());
        t.lx.replace_input("/build /build is a command");
    }
    assert!(crate::app::update::chat::work_mode::try_submit_work_mode_command(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "/build is a command"
    );
    select_build_option(&mut state, pane, BuildReviewOptionKind::ApproveAndBuild);
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ResolveBuildReview {
            decision: BuildReviewDecision::ApproveAndBuildWithMessage { message },
            ..
        } if message == "/build is a command"
    )));

    // K8: 消费草稿后的修订号基准——未改动时还原；输入新稿后不覆盖；主动清空后不复活旧稿。
    {
        let t = state.pane_mut_anywhere(pane).expect("pane");
        t.lx.clear();
        let rev = t.lx.revision();
        let pending = PendingBuildAfterCompact {
            compact_operation_id: "c-1".into(),
            session_id: "sess-k".into(),
            epoch: 2,
            source: PendingBuildSource::DirectPlanContext {
                bound_docs: Vec::new(),
            },
            custom_message: Some("frozen note".into()),
            post_consume_revision: Some(rev),
        };
        // 情况 A：用户未编辑，允许还原。
        pending.restore_draft_if_unchanged(&mut t.lx);
        assert_eq!(t.lx.input, "frozen note");

        // 情况 B：重新清空基准后，用户输入新稿再主动清空 -> revision 推进，绝不复活旧稿！
        t.lx.clear();
        let rev2 = t.lx.revision();
        let pending2 = PendingBuildAfterCompact {
            post_consume_revision: Some(rev2),
            ..pending
        };
        t.lx.insert_char('x');
        t.lx.backspace();
        assert!(t.lx.input.is_empty());
        pending2.restore_draft_if_unchanged(&mut t.lx);
        assert!(
            t.lx.input.is_empty(),
            "K8: 用户主动清空输入框后绝不能复活旧附言"
        );
    }
}

/// 回归：未落库空窗格在首轮发送前反复切 Plan -> Build -> Plan 不得推进本地 `work_mode_epoch`，
/// 否则首轮 Daemon 建库 `epoch=1` 后广播 `WorkModeUpdated(epoch=1, open_review_panel=true)` 会被误判过期丢弃。
#[test]
fn empty_pane_repeated_plan_toggle_does_not_drop_first_turn_build_review_popup() {
    use crate::app::actions::LxInput;
    use crate::app::state::lx::work_mode::BuildReviewOptionKind;
    use crate::app::update::{apply_lx_input, on_daemon_client_event};
    use crate::daemon::{DaemonClientEvent, DaemonEvent, EventEnvelope};

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .session_id
            .is_none()
    );

    // Build -> Plan -> Build -> Plan（均在空会话发送前完成）
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.work_mode,
        WorkMode::Plan
    );
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.work_mode_epoch, 0);

    // 切回 Build（空 Plan 2 项面板选 ReturnToBuildEmpty）
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    select_build_option(&mut state, pane, BuildReviewOptionKind::ReturnToBuildEmpty);
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.work_mode,
        WorkMode::Build
    );
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.work_mode_epoch, 0);

    // 再次切到 Plan
    assert!(crate::app::update::chat::work_mode::toggle_work_mode_shortcut(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.work_mode,
        WorkMode::Plan
    );
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.work_mode_epoch, 0);

    // 模拟首轮绑定到新建的 Daemon 会话（DB 侧 epoch=1），随后收到 `request_build` 广播。
    state.pane_mut_anywhere(pane).unwrap().lx.chat.session_id = Some("sess-first-plan".into());
    let req = BuildReviewRequest::new(
        "sess-first-plan".into(),
        "call_first_review".into(),
        1,
        "Add --loud flag".into(),
        ReviewBody::Proposal {
            text: "Add --loud".into(),
        },
    );
    let handled = on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 10,
            timestamp_ms: 1_000,
            event: DaemonEvent::WorkModeUpdated {
                session_id: "sess-first-plan".into(),
                work_mode: WorkMode::Plan,
                work_mode_epoch: 1,
                bound_docs: Vec::new(),
                pending_build_review: Some(req.clone()),
                open_review_panel: true,
                authoritative: false,
            },
        }]),
    );
    assert!(handled);
    let t = state.pane_anywhere(pane).unwrap();
    assert_eq!(t.lx.work_mode, WorkMode::Plan);
    assert_eq!(t.lx.work_mode_epoch, 1);
    assert_eq!(
        t.lx.pending_build_review
            .as_ref()
            .map(|r| r.request_id.as_str()),
        Some("call_first_review")
    );
    assert!(
        matches!(t.lx.slash, Some(SlashPanel::BuildReview(_))),
        "首轮 request_build 必须正常弹出 BuildReviewPanel"
    );
}

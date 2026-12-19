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

    // 打开审批面板，选中 Stay in plan -> 保持 Plan 且保留待审提案。
    assert!(try_send(&mut state, pane));
    if let Some(SlashPanel::BuildReview(panel)) = state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .slash
        .as_mut()
    {
        panel.window.set_active(2);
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
    assert!(build_names.contains(&"update_plan"));
    assert!(!build_names.contains(&"request_build"));

    let plan_ro =
        crate::chat::tools::filter_tools_for_work_mode(all.clone(), WorkMode::Plan, false, &mcp);
    let plan_ro_names: Vec<&str> = plan_ro.iter().map(|d| d.name.as_str()).collect();
    assert!(plan_ro_names.contains(&"request_build"));
    assert!(plan_ro_names.contains(&"read"));
    assert!(plan_ro_names.contains(&"search"));
    assert!(plan_ro_names.contains(&"ask"));
    assert!(!plan_ro_names.contains(&"edit"));
    assert!(!plan_ro_names.contains(&"write"));
    assert!(!plan_ro_names.contains(&"exec_command"));
    assert!(!plan_ro_names.contains(&"write_stdin"));
    assert!(!plan_ro_names.contains(&"update_plan"));
    assert!(!plan_ro_names.contains(&"change_directory"));
    assert!(!plan_ro_names.contains(&"enter_plan"));

    let plan_docs = crate::chat::tools::filter_tools_for_work_mode(all, WorkMode::Plan, true, &mcp);
    let plan_docs_names: Vec<&str> = plan_docs.iter().map(|d| d.name.as_str()).collect();
    assert!(plan_docs_names.contains(&"edit"));
    assert!(plan_docs_names.contains(&"write"));
    assert!(!plan_docs_names.contains(&"exec_command"));
    assert!(!plan_docs_names.contains(&"update_plan"));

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
        Effect::AnswerAsk { answers, .. } => Some(answers.clone()),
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

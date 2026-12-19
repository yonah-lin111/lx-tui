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

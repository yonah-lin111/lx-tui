use super::*;
use crate::app::state::lx::AskState;
use crate::app::state::{ExternalAgentRunView, RequestKey, RequestState, external_chat};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::chat::tools::ask::{AskOption, AskQuestion};

fn external_run(agent_id: &str, status: ExternalAgentStatus) -> ExternalAgentRunView {
    ExternalAgentRunView {
        agent_id: agent_id.into(),
        provider: "claude".into(),
        acp_session_id: format!("acp-{agent_id}"),
        title: "explore".into(),
        cwd: "/tmp/work".into(),
        model: None,
        status,
        started_at_ms: 1_000,
        last_active_at_ms: None,
        completed_at_ms: (!status.is_active()).then_some(2_000),
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: external_chat(agent_id, &[], status),
        available_models: Vec::new(),
        waiting_interaction: None,
        wait_pending_delivery: status.is_running(),
    }
}

#[test]
fn advance_lx_loading_advances_when_only_external_agent_is_running() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        assert!(!target.lx.chat.status.streaming);
        assert!(matches!(target.lx.chat.request, RequestState::Idle));
        target
            .lx
            .external_agents
            .runs
            .push(external_run("ext-1", ExternalAgentStatus::Running));
        assert_eq!(target.lx.external_agents.running_count(), 1);
    }

    assert!(state.has_streaming_lx());
    assert!(advance_lx_loading(&mut state));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.loading_frame, 1);
    assert_eq!(target.lx.external_agents.runs[0].chat.loading_frame, 1);

    // 外部 ACP agent 完成后停止推进 loading 帧。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.external_agents.runs[0].status = ExternalAgentStatus::Completed;
    }
    assert!(!state.has_streaming_lx());
    assert!(!advance_lx_loading(&mut state));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .loading_frame,
        1
    );
}

#[test]
fn advance_lx_loading_keeps_external_agent_animating_while_asking() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .external_agents
            .runs
            .push(external_run("ext-1", ExternalAgentStatus::Running));
        target.lx.ask = Some(AskState::new(
            RequestKey {
                pane,
                session: "s1".into(),
                generation: 1,
            },
            "call-ask".into(),
            vec![AskQuestion {
                id: "q1".into(),
                header: "Choice".into(),
                question: "Pick one?".into(),
                multi_select: false,
                options: vec![AskOption {
                    label: "A".into(),
                    description: "Option A".into(),
                    preview: None,
                }],
            }],
        ));
    }

    assert!(advance_lx_loading(&mut state));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.loading_frame, 1);
    assert_eq!(target.lx.external_agents.runs[0].chat.loading_frame, 1);
}

#[test]
fn loading_phase_allows_immediate_entry_from_working_and_enforces_dwell() {
    use crate::app::state::lx::chat::{
        LOADING_LABEL_MIN_DWELL_MS, LoadingDisplayState, LoadingPhase,
    };

    let mut display = LoadingDisplayState::default();
    // 首次进入 Working。
    assert!(display.update_phase(LoadingPhase::Working, 1_000));
    assert_eq!(display.phase, Some(LoadingPhase::Working));

    // 开局从兜底 Working 进入具体阶段 Thinking 立即切换，避免开局卡 1.5s Working。
    assert!(display.update_phase(LoadingPhase::Thinking, 1_100));
    assert_eq!(display.phase, Some(LoadingPhase::Thinking));

    // 驻留 1.5s 内无论切工具还是闪回 Working，都稳定保持 Thinking。
    assert!(!display.update_phase(LoadingPhase::RunningTools, 1_400));
    assert_eq!(display.phase, Some(LoadingPhase::Thinking));
    assert!(!display.update_phase(LoadingPhase::Working, 1_800));
    assert_eq!(display.phase, Some(LoadingPhase::Thinking));
    assert!(!display.update_phase(
        LoadingPhase::RunningTools,
        1_100 + LOADING_LABEL_MIN_DWELL_MS - 1
    ));
    assert_eq!(display.phase, Some(LoadingPhase::Thinking));

    // 满 1.5s 后平滑切到当前瞬时阶段 RunningTools，并重新开启 1.5s 驻留。
    let switch_at = 1_100 + LOADING_LABEL_MIN_DWELL_MS;
    assert!(display.update_phase(LoadingPhase::RunningTools, switch_at));
    assert_eq!(display.phase, Some(LoadingPhase::RunningTools));

    // 刚切到 RunningTools 后短暂掉回 Working，不会立刻闪回。
    assert!(!display.update_phase(LoadingPhase::Working, switch_at + 500));
    assert_eq!(display.phase, Some(LoadingPhase::RunningTools));

    // 再满 1.5s 且仍为 Working 时，平滑回落 Working。
    assert!(display.update_phase(
        LoadingPhase::Working,
        switch_at + LOADING_LABEL_MIN_DWELL_MS
    ));
    assert_eq!(display.phase, Some(LoadingPhase::Working));
}

#[test]
fn loading_output_tokens_wait_first_interval_and_sample_periodically() {
    use crate::app::state::lx::chat::{LOADING_TOKEN_SAMPLE_INTERVAL_MS, LoadingDisplayState};

    let mut display = LoadingDisplayState::default();
    let start = 10_000;

    // 0 ~ 1.999s：不触发采样，保持 None（避免出现 ↓1 tok 卡 2s）。
    assert!(!display.update_output_tokens(true, Some(start), start + 500, || Some(12)));
    assert_eq!(display.sampled_output_tokens, None);
    assert!(!display.update_output_tokens(
        true,
        Some(start),
        start + LOADING_TOKEN_SAMPLE_INTERVAL_MS - 1,
        || Some(90)
    ));
    assert_eq!(display.sampled_output_tokens, None);

    // 满 2.0s：首次采样生效。
    let t1 = start + LOADING_TOKEN_SAMPLE_INTERVAL_MS;
    assert!(display.update_output_tokens(true, Some(start), t1, || Some(120)));
    assert_eq!(display.sampled_output_tokens, Some(120));

    // 2.0s ~ 3.999s：不刷新，保持 120。
    assert!(!display.update_output_tokens(
        true,
        Some(start),
        t1 + LOADING_TOKEN_SAMPLE_INTERVAL_MS - 1,
        || Some(230)
    ));
    assert_eq!(display.sampled_output_tokens, Some(120));

    // 满 4.0s：刷新为新采样值。
    let t2 = t1 + LOADING_TOKEN_SAMPLE_INTERVAL_MS;
    assert!(display.update_output_tokens(true, Some(start), t2, || Some(240)));
    assert_eq!(display.sampled_output_tokens, Some(240));

    // ask/审批补偿 5s 后：t2 + 1s + 5s 仍视为仅过去 1s，不提前采样。
    display.compensate_clock(5_000);
    assert!(
        !display.update_output_tokens(true, Some(start + 5_000), t2 + 5_000 + 1_000, || Some(999))
    );
    assert_eq!(display.sampled_output_tokens, Some(240));
    assert!(display.update_output_tokens(
        true,
        Some(start + 5_000),
        t2 + 5_000 + LOADING_TOKEN_SAMPLE_INTERVAL_MS,
        || Some(360)
    ));
    assert_eq!(display.sampled_output_tokens, Some(360));

    // 非流式状态清空采样缓存。
    assert!(display.update_output_tokens(false, None, t2 + 10_000, || Some(999)));
    assert_eq!(display.sampled_output_tokens, None);
    assert!(!display.is_active());
}

#[test]
fn chat_reset_and_ask_clock_compensation_sync_loading_display() {
    use crate::app::state::lx::chat::{LoadingPhase, LxChat};

    let mut chat = LxChat::new();
    chat.turn_started_at_ms = Some(1_000);
    chat.loading_display
        .update_phase(LoadingPhase::Thinking, 1_200);
    chat.loading_display
        .update_output_tokens(true, chat.turn_started_at_ms, 3_000, || Some(88));
    assert_eq!(chat.loading_display.sampled_output_tokens, Some(88));

    chat.compensate_turn_clock(4_000);
    assert_eq!(chat.turn_started_at_ms, Some(5_000));
    assert_eq!(chat.loading_display.phase_shown_at_ms, Some(5_200));
    assert_eq!(chat.loading_display.tokens_sampled_at_ms, Some(7_000));
    assert_eq!(chat.loading_display.tokens_anchor_ms, Some(5_000));

    chat.reset_session_view();
    assert!(!chat.loading_display.is_active());
}

#[test]
fn loading_phase_allows_immediate_count_updates_and_web_query_refinement() {
    use crate::app::state::lx::chat::{
        LOADING_LABEL_MIN_DWELL_MS, LoadingDisplayState, LoadingPhase,
    };

    let mut display = LoadingDisplayState::default();
    assert!(display.update_phase(LoadingPhase::RunningExternal(1), 1_000));
    assert_eq!(display.phase_shown_at_ms, Some(1_000));

    // 外部 agent 并发数变化立即刷新且不顺延原驻留起点。
    assert!(display.update_phase(LoadingPhase::RunningExternal(2), 1_100));
    assert_eq!(display.phase, Some(LoadingPhase::RunningExternal(2)));
    assert_eq!(display.phase_shown_at_ms, Some(1_000));
    // 满原起点 1.5s 后可直接切到其他阶段。
    assert!(display.update_phase(LoadingPhase::Thinking, 1_000 + LOADING_LABEL_MIN_DWELL_MS));
    assert_eq!(display.phase, Some(LoadingPhase::Thinking));

    // SearchingWeb(None) 补全出具体查询词时立即切入，并重新开始 1.5s 驻留。
    let mut web_display = LoadingDisplayState::default();
    assert!(web_display.update_phase(LoadingPhase::SearchingWeb(None), 2_000));
    let refined = LoadingPhase::SearchingWeb(Some(("rust async".into(), 1)));
    assert!(web_display.update_phase(refined.clone(), 2_100));
    assert_eq!(web_display.phase, Some(refined.clone()));
    assert_eq!(web_display.phase_shown_at_ms, Some(2_100));
    assert!(!web_display.update_phase(LoadingPhase::Working, 2_500));
    assert_eq!(web_display.phase, Some(refined));
}

#[test]
fn slow_ttft_shows_first_token_immediately_after_initial_two_seconds() {
    use crate::app::state::lx::chat::{LOADING_TOKEN_SAMPLE_INTERVAL_MS, LoadingDisplayState};

    let mut display = LoadingDisplayState::default();
    let start = 10_000;
    let t1 = start + LOADING_TOKEN_SAMPLE_INTERVAL_MS;

    // 满 2s 时模型尚未输出首字（返回 None）：不锁死采样时间戳。
    assert!(!display.update_output_tokens(true, Some(start), t1, || None));
    assert_eq!(display.sampled_output_tokens, None);
    assert_eq!(display.tokens_sampled_at_ms, None);

    // 2.1s 首字到达：立即展示，并从此开始计下一次 2s 周期。
    assert!(display.update_output_tokens(true, Some(start), t1 + 100, || Some(18)));
    assert_eq!(display.sampled_output_tokens, Some(18));
    assert_eq!(display.tokens_sampled_at_ms, Some(t1 + 100));

    // 之后在 2s 周期内不抖动，满 2s 再刷新。
    assert!(!display.update_output_tokens(true, Some(start), t1 + 1_500, || Some(90)));
    assert_eq!(display.sampled_output_tokens, Some(18));
    assert!(display.update_output_tokens(
        true,
        Some(start),
        t1 + 100 + LOADING_TOKEN_SAMPLE_INTERVAL_MS,
        || Some(120)
    ));
    assert_eq!(display.sampled_output_tokens, Some(120));
}

#[test]
fn advance_lx_loading_pauses_on_main_approval_only_and_not_external_ask() {
    use crate::app::state::lx::ApprovalState;
    use crate::app::state::lx::chat::LoadingPhase;
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};

    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let now = crate::db::now_ms();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("s-main".into());
        target.lx.chat.status.streaming = true;
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "s-main".into(),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
        target.lx.chat.turn_started_at_ms = Some(now - 5_000);
        target.lx.chat.turn_elapsed_ms = Some(1_000);
        target.lx.chat.loading_display.phase = Some(LoadingPhase::RunningTools);
        target.lx.chat.loading_display.phase_shown_at_ms = Some(now - 4_000);
        target.lx.chat.loading_display.tokens_anchor_ms = Some(now - 5_000);
        target.lx.chat.loading_display.tokens_sampled_at_ms = Some(now - 3_000);
        target.lx.approvals.push_back(ApprovalState::new(
            RequestKey {
                pane,
                session: "s-main".into(),
                generation: 1,
            },
            "call-1".into(),
            SandboxApprovalRequest {
                kind: SandboxApprovalKind::Retry,
                command: "cargo test".into(),
                from_cwd: None,
                cwd: "/tmp".into(),
                prefix_rule: None,
                additional: None,
                justification: "network".into(),
                denial_excerpt: None,
                source: None,
            },
        ));
    }

    // 主会话挂起审批期间：turn_elapsed_ms 与 loading_display 均冻结，避免事后补偿推向未来。
    assert!(!advance_lx_loading(&mut state));
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.chat.turn_elapsed_ms, Some(1_000));
        assert_eq!(
            target.lx.chat.loading_display.tokens_sampled_at_ms,
            Some(now - 3_000)
        );
    }

    // 清除主审批并改为外部 ACP 实例的 ask（source = Some(...)）：不得误冻主轮计时与 loading。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.approvals.clear();
        let mut ext_ask = AskState::new(
            RequestKey {
                pane,
                session: "s-main".into(),
                generation: 1,
            },
            "extask:e1:q1".into(),
            vec![AskQuestion {
                id: "q1".into(),
                header: "Ext".into(),
                question: "Continue?".into(),
                multi_select: false,
                options: vec![AskOption {
                    label: "Yes".into(),
                    description: "ok".into(),
                    preview: None,
                }],
            }],
        );
        ext_ask.source = Some("claude · explore".into());
        target.lx.ask = Some(ext_ask);
    }
    assert!(advance_lx_loading(&mut state));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.chat.turn_elapsed_ms.is_some_and(|ms| ms >= 4_500),
        "外部实例 ask 不得冻结主轮耗时"
    );
}

#[test]
fn refresh_lx_status_clears_stale_loading_display_on_single_pane_idle_and_finishing_does_not_revive()
 {
    use crate::app::state::lx::chat::LoadingPhase;
    use crate::chat::events::StopReason;

    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.loading_display.phase = Some(LoadingPhase::RunningExternal(1));
        target.lx.chat.loading_display.phase_shown_at_ms = Some(1_000);
        target.lx.chat.status.streaming = false;
        target.lx.chat.request = RequestState::Idle;
    }

    // 单窗格进入空闲时 refresh_lx_status 立即清掉残留 loading_display。
    refresh_lx_status(&mut state, pane);
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .loading_display
            .is_active()
    );

    // Finishing 阶段等待 DB ack 时，advance_lx_loading 不得复活 loading_display 或刷新旧耗时。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.status.streaming = true;
        target.lx.chat.turn_started_at_ms = Some(1_000);
        target.lx.chat.request = RequestState::Finishing {
            key: RequestKey {
                pane,
                session: "s-main".into(),
                generation: 1,
            },
            reason: StopReason::Complete,
        };
    }
    let _ = advance_lx_loading(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.chat.loading_display.is_active());
    assert_eq!(target.lx.chat.turn_elapsed_ms, None);
}

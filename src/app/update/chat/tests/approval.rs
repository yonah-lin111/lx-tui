//! 沙箱审批命令面板的键位路由：y/a/n、r/a/n、Ctrl+C、Esc、Enter 与草稿不变量。

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::ApprovalState;
use crate::chat::sandbox::{SandboxApprovalDecision, SandboxApprovalKind, SandboxApprovalRequest};

fn key_for(pane: PaneId) -> RequestKey {
    RequestKey {
        pane,
        session: "sess-approval".into(),
        generation: 1,
    }
}

fn approval(kind: SandboxApprovalKind, prefix_rule: Option<Vec<String>>) -> SandboxApprovalRequest {
    SandboxApprovalRequest {
        kind,
        command: "touch ~/x".into(),
        from_cwd: None,
        cwd: "/ws".into(),
        justification: "needs home write".into(),
        prefix_rule,
        additional: None,
        denial_excerpt: (kind == SandboxApprovalKind::Retry)
            .then(|| "Operation not permitted".to_string()),
        source: None,
    }
}

fn pending(
    kind: SandboxApprovalKind,
    prefix_rule: Option<Vec<String>>,
) -> (AppState, PaneId, RequestKey) {
    let mut state = ready_state("draft");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.approvals.push_back(ApprovalState::new(
        key.clone(),
        "call-1".into(),
        approval(kind, prefix_rule),
    ));
    (state, pane, key)
}

fn pressed(state: &mut AppState, command: LxInput) -> bool {
    let before = state.pane_anywhere(focus_pane(state)).and_then(|pane| {
        pane.lx
            .approvals
            .front()
            .map(|approval| approval.call_id.clone())
    });
    crate::app::update::apply_lx_input(state, command);
    let after = state.pane_anywhere(focus_pane(state)).and_then(|pane| {
        pane.lx
            .approvals
            .front()
            .map(|approval| approval.call_id.clone())
    });
    before != after
}

fn decision(state: &AppState) -> Option<SandboxApprovalDecision> {
    state.effects.iter().find_map(|effect| match effect {
        Effect::AnswerApproval { decision, .. } => Some(*decision),
        _ => None,
    })
}

#[test]
fn y_approves_once_and_clears_the_strip() {
    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    assert!(pressed(&mut state, LxInput::Char('y')));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Once));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
}

#[test]
fn a_is_only_available_with_a_prefix_rule() {
    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('a'));
    assert!(decision(&state).is_none());
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1
    );

    let (mut state, _, _) = pending(
        SandboxApprovalKind::Escalation,
        Some(vec!["cargo".into(), "publish".into()]),
    );
    assert!(pressed(&mut state, LxInput::Char('a')));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::ForSession));
}

#[test]
fn retry_uses_r_and_always_can_approve_for_session() {
    let (mut state, _, _) = pending(SandboxApprovalKind::Retry, None);
    assert!(pressed(&mut state, LxInput::Char('r')));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Once));

    let (mut state, _, _) = pending(SandboxApprovalKind::Retry, None);
    assert!(pressed(&mut state, LxInput::Char('a')));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::ForSession));
}

#[test]
fn arrows_navigate_and_enter_confirms_selected_option() {
    let (mut state, pane, _) = pending(
        SandboxApprovalKind::Escalation,
        Some(vec!["cargo".into(), "publish".into()]),
    );
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.approvals.front())
            .map(|item| item.window.active),
        Some(1)
    );
    assert!(pressed(&mut state, LxInput::Enter));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::ForSession));
}

#[test]
fn escape_denies_and_mouse_click_commits_selected_option() {
    let (mut state, mut pane, _) = pending(SandboxApprovalKind::Escalation, None);
    let draft = state.pane_anywhere(pane).expect("pane").lx.input.clone();
    // 无 prefix_rule 时选项顺序为 [Once(0), AllowAllForSession(1), Deny(2)]。
    assert!(crate::app::update::hover_lx_approval(&mut state, pane, 2));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        draft,
        "草稿不变"
    );
    assert!(crate::app::update::select_lx_approval(&mut state, pane, 2));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Denied));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );

    let (mut state2, pane2, _) = pending(SandboxApprovalKind::Escalation, None);
    pane = pane2;
    assert!(pressed(&mut state2, LxInput::Escape));
    assert_eq!(decision(&state2), Some(SandboxApprovalDecision::Denied));
    assert!(
        state2
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
}

#[test]
fn unrelated_keys_do_not_edit_the_draft_while_pending() {
    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('x'));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.approvals.len(), 1);
    assert_eq!(target.lx.input, "draft");
    assert!(decision(&state).is_none());
}

#[test]
fn rule_prompt_approves_once_with_y() {
    let (mut state, pane, _) = pending(SandboxApprovalKind::Rule, Some(vec!["make".into()]));
    assert!(pressed(&mut state, LxInput::Char('y')));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Once));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
}

#[test]
fn ctrl_c_denies_approval_and_stops_matching_main_stream() {
    let (mut state, pane, key) = pending(SandboxApprovalKind::Escalation, None);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a1".into(),
        };
    }
    assert!(pressed(&mut state, LxInput::Clear));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Denied));
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CancelChatStream { key: cancelled } if cancelled == &key)),
        "主轮在途审批被 Ctrl+C 拒绝时应同步取消对应流"
    );
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "draft");

    // 子 agent 审批（不同 RequestKey）：只拒绝审批，不得误停主轮流。
    let mut state_sub = ready_state("draft");
    let pane_sub = focus_pane(&state_sub);
    let main_key = key_for(pane_sub);
    let sub_key = RequestKey {
        pane: pane_sub,
        session: "sess-subagent".into(),
        generation: 2,
    };
    if let Some(target) = state_sub.pane_mut_anywhere(pane_sub) {
        target.lx.chat.request = RequestState::Streaming {
            key: main_key,
            assistant_id: "a1".into(),
        };
        target.lx.approvals.push_back(ApprovalState::new(
            sub_key,
            "call-sub".into(),
            approval(SandboxApprovalKind::Escalation, None),
        ));
    }
    assert!(pressed(&mut state_sub, LxInput::Clear));
    assert_eq!(decision(&state_sub), Some(SandboxApprovalDecision::Denied));
    assert!(
        !state_sub
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CancelChatStream { .. })),
        "子 agent 审批被 Ctrl+C 拒绝时不得取消主轮"
    );
}

#[test]
fn approval_takes_keyboard_priority_over_pending_ask() {
    use crate::app::state::AskState;
    use crate::chat::tools::ask::{AskOption, AskQuestion};

    let (mut state, pane, key) = pending(SandboxApprovalKind::Escalation, None);
    let question = AskQuestion {
        id: "q1".into(),
        header: "Choice".into(),
        question: "Pick one".into(),
        multi_select: false,
        options: vec![AskOption {
            label: "Opt A".into(),
            description: String::new(),
            preview: None,
        }],
    };
    state.pane_mut_anywhere(pane).expect("pane").lx.ask =
        Some(AskState::new(key, "call-ask".into(), vec![question]));

    assert!(pressed(&mut state, LxInput::Enter));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Once));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.approvals.is_empty());
    assert!(target.lx.ask.is_some(), "审批未消耗 ask 面板");
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AnswerAsk { .. })),
        "审批按键不得透传提交 ask"
    );
}

#[test]
fn pending_approval_marks_lx_agent_state_as_blocked() {
    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.agent_state(),
        crate::detect::AgentState::Blocked
    );
    assert!(pressed(&mut state, LxInput::Char('y')));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.agent_state(),
        crate::detect::AgentState::Idle
    );
}

#[test]
fn all_approval_kinds_include_allow_all_before_deny() {
    use crate::app::state::{ApprovalAction, ApprovalState};
    use crate::ui::text;

    for (kind, prefix) in [
        (SandboxApprovalKind::Escalation, None),
        (SandboxApprovalKind::Escalation, Some(vec!["cargo".into()])),
        (SandboxApprovalKind::Retry, None),
        (SandboxApprovalKind::Rule, None),
        (SandboxApprovalKind::Rule, Some(vec!["make".into()])),
        (SandboxApprovalKind::ChangeDirectory, None),
    ] {
        let (_, pane, key) = pending(kind, prefix.clone());
        let item = ApprovalState::new(key, "c1".into(), approval(kind, prefix));
        let opts = item.options();
        assert!(opts.len() >= 3, "pane {pane:?} kind {kind:?}: {opts:?}");
        let allow_all = &opts[opts.len() - 2];
        let deny = &opts[opts.len() - 1];
        assert_eq!(allow_all.label, text::LX_APPROVAL_OPT_ALLOW_ALL);
        assert_eq!(allow_all.preview, text::LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW);
        assert_eq!(allow_all.action, ApprovalAction::AllowAllForSession);
        assert_eq!(
            deny.action,
            ApprovalAction::Decision(SandboxApprovalDecision::Denied)
        );
    }
}

#[test]
fn allow_all_drains_entire_queue_with_once_sets_memory_flag_and_shows_lx_toast() {
    let (mut state, pane, key_main) = pending(
        SandboxApprovalKind::Escalation,
        Some(vec!["cargo".into(), "test".into()]),
    );
    let key_sub = RequestKey {
        pane,
        session: "sub-1".into(),
        generation: 1,
    };
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .push_back(ApprovalState::new(
            key_sub.clone(),
            "call-sub".into(),
            approval(SandboxApprovalKind::Rule, Some(vec!["make".into()])),
        ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        2
    );

    // 按 Shift+A 触发内存态全放行：清空队列并对主/子两条均以 Once 回执（不走 ForSession 持久化）。
    assert!(pressed(&mut state, LxInput::Char('A')));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.approvals.is_empty());
    assert!(target.lx.sandbox_allow_all);
    let toast = target.lx.toast.as_ref().expect("in-pane lx toast");
    assert_eq!(toast.message, crate::ui::text::LX_APPROVAL_ALLOW_ALL_TOAST);

    let answers: Vec<_> = state
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::AnswerApproval {
                key,
                call_id,
                decision,
            } => Some((key.clone(), call_id.clone(), *decision)),
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        vec![
            (key_main, "call-1".into(), SandboxApprovalDecision::Once),
            (key_sub, "call-sub".into(), SandboxApprovalDecision::Once),
        ]
    );

    // 切权限档位或重置会话状态必须自动清零 sandbox_allow_all。
    assert!(
        crate::app::update::chat::permission_switch::apply_permission_selection(
            &mut state,
            pane,
            crate::config::sandbox::SandboxMode::ReadOnly,
        )
    );
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .sandbox_allow_all
    );

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .sandbox_allow_all = true;
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .reset_session_sandbox_state();
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .sandbox_allow_all
    );
}

#[test]
fn allow_all_inherits_on_multi_pane_resume_and_clears_on_same_mode_reselect_or_sandbox_change() {
    use crate::app::update::chat::{permission_switch, session};
    use crate::config::sandbox::{EscalationPolicy, SandboxMode, SandboxSettings};

    let mut state = AppState::demo();
    let pane_a = state.active_tab().layout.focus();
    assert!(crate::app::update::split_pane(
        &mut state,
        0,
        0,
        pane_a,
        ratatui::layout::Direction::Horizontal,
    ));
    let pane_b = state.active_tab().layout.focus();
    assert_ne!(pane_a, pane_b);

    // P1-1: 窗格 A 已对会话 S1 开启内存全放行，窗格 B 加载同一会话 S1 时必须继承 sandbox_allow_all。
    {
        let a = state.pane_mut_anywhere(pane_a).expect("pane_a");
        a.lx.chat.session_id = Some("sess-shared".into());
        a.lx.sandbox_mode = Some(SandboxMode::WorkspaceWrite);
        a.lx.sandbox_allow_all = true;
        a.lx.sandbox_exact_rules
            .push(vec!["git".into(), "status".into()]);
    }
    assert!(session::on_session_loaded(
        &mut state,
        pane_b,
        "sess-shared",
        &[],
        None
    ));
    assert!(
        state
            .pane_anywhere(pane_b)
            .expect("pane_b")
            .lx
            .sandbox_allow_all,
        "同会话新加载窗格必须继承内存态 sandbox_allow_all"
    );

    // 加载不同会话 S2 时必须复位为 false。
    assert!(session::on_session_loaded(
        &mut state,
        pane_b,
        "sess-other",
        &[],
        None
    ));
    assert!(
        !state
            .pane_anywhere(pane_b)
            .expect("pane_b")
            .lx
            .sandbox_allow_all,
        "切换到其他会话不得继承原会话 sandbox_allow_all"
    );

    // 重新让 pane_b 绑定回 sess-shared（再次继承）后，测试 P2-1 + P3-3：
    // 在 pane_a 重新选择当前相同模式 WorkspaceWrite，应同步关闭两窗格的 sandbox_allow_all，
    // 保留已有规则、不产生权限切换历史条目，并弹出窗格内关闭提示。
    assert!(session::on_session_loaded(
        &mut state,
        pane_b,
        "sess-shared",
        &[],
        None
    ));
    assert!(
        state
            .pane_anywhere(pane_b)
            .expect("pane_b")
            .lx
            .sandbox_allow_all
    );
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane_a,
        SandboxMode::WorkspaceWrite,
    ));
    let a = state.pane_anywhere(pane_a).expect("pane_a");
    let b = state.pane_anywhere(pane_b).expect("pane_b");
    assert!(!a.lx.sandbox_allow_all);
    assert!(!b.lx.sandbox_allow_all, "同会话其他窗格应同步关闭");
    assert_eq!(
        a.lx.sandbox_exact_rules.len(),
        1,
        "同模式关闭 Auto-approve 不得清空已有规则"
    );
    assert!(
        a.lx.permission_switch.switches.is_empty(),
        "同模式关闭 Auto-approve 不得写入权限切换记录"
    );
    assert_eq!(
        a.lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_APPROVAL_ALLOW_ALL_DISABLED_TOAST)
    );

    // P2-2: Web 设置热更新：
    // pane_a 显式覆盖 WorkspaceWrite，pane_b 跟随全局默认（None），两者均开启 sandbox_allow_all。
    state.sandbox = SandboxSettings {
        mode: SandboxMode::WorkspaceWrite,
        escalation: EscalationPolicy::Ask,
        ..SandboxSettings::default()
    };
    state
        .pane_mut_anywhere(pane_a)
        .expect("pane_a")
        .lx
        .sandbox_mode = Some(SandboxMode::WorkspaceWrite);
    state
        .pane_mut_anywhere(pane_a)
        .expect("pane_a")
        .lx
        .sandbox_allow_all = true;
    state
        .pane_mut_anywhere(pane_b)
        .expect("pane_b")
        .lx
        .sandbox_mode = None;
    state
        .pane_mut_anywhere(pane_b)
        .expect("pane_b")
        .lx
        .sandbox_allow_all = true;

    // 场景 A：全局默认模式改为 ReadOnly → 跟随全局的 pane_b 清零，显式覆盖的 pane_a 保持。
    assert!(permission_switch::apply_sandbox_changed(
        &mut state,
        SandboxSettings {
            mode: SandboxMode::ReadOnly,
            escalation: EscalationPolicy::Ask,
            ..SandboxSettings::default()
        },
    ));
    assert!(
        state
            .pane_anywhere(pane_a)
            .expect("pane_a")
            .lx
            .sandbox_allow_all
    );
    assert!(
        !state
            .pane_anywhere(pane_b)
            .expect("pane_b")
            .lx
            .sandbox_allow_all
    );

    // 场景 B：全局升级策略切换为 Never → 即使显式覆盖的 pane_a 也必须清零。
    assert!(permission_switch::apply_sandbox_changed(
        &mut state,
        SandboxSettings {
            mode: SandboxMode::ReadOnly,
            escalation: EscalationPolicy::Never,
            ..SandboxSettings::default()
        },
    ));
    assert!(
        !state
            .pane_anywhere(pane_a)
            .expect("pane_a")
            .lx
            .sandbox_allow_all
    );
}

// ===== 外部 ACP 原生选项 / URL 确认 =====

use crate::app::state::{ExternalApprovalOption, ExternalUrlDecision};

fn external_options() -> Vec<ExternalApprovalOption> {
    vec![
        ExternalApprovalOption {
            option_id: "opt-allow-once".into(),
            name: "Allow once".into(),
            kind: "allow_once".into(),
        },
        ExternalApprovalOption {
            option_id: "opt-allow-always".into(),
            name: "Always allow".into(),
            kind: "allow_always".into(),
        },
        ExternalApprovalOption {
            option_id: "opt-reject-once".into(),
            name: "Reject".into(),
            kind: "reject_once".into(),
        },
    ]
}

fn pending_external(
    options: Vec<ExternalApprovalOption>,
    allow_all_shortcut: bool,
) -> (AppState, PaneId) {
    let mut state = ready_state("draft");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .push_back(ApprovalState::new_external_permission(
            key,
            "extperm:agent-1:7".into(),
            approval(SandboxApprovalKind::Escalation, None),
            options,
            allow_all_shortcut,
            Some("write file".into()),
            None,
        ));
    (state, pane)
}

fn pending_external_url() -> (AppState, PaneId) {
    let mut state = ready_state("draft");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .push_back(ApprovalState::new_external_url(
            key,
            "extelicit:agent-1:url".into(),
            approval(SandboxApprovalKind::Escalation, None),
            "elic-1".into(),
            "auth.example.com".into(),
            "https://auth.example.com/device".into(),
            "Sign in to continue".into(),
        ));
    (state, pane)
}

fn external_option_effect(state: &AppState) -> Option<(String, String)> {
    state.effects.iter().find_map(|effect| match effect {
        Effect::AnswerExternalApproval {
            option_id, kind, ..
        } => Some((option_id.clone(), kind.clone())),
        _ => None,
    })
}

fn external_url_effect(state: &AppState) -> Option<ExternalUrlDecision> {
    state.effects.iter().find_map(|effect| match effect {
        Effect::AnswerExternalUrl { decision, .. } => Some(*decision),
        _ => None,
    })
}

#[test]
fn external_permission_options_keep_native_ids_and_insert_allow_all_before_reject() {
    use crate::app::state::ApprovalAction;
    use crate::ui::text;

    let item = external_permission_state(external_options(), true);
    let opts = item.options();
    let labels: Vec<&str> = opts.iter().map(|opt| opt.label.as_ref()).collect();
    assert_eq!(
        labels,
        vec![
            "Allow once",
            "Always allow",
            text::LX_APPROVAL_OPT_ALLOW_ALL,
            "Reject",
        ],
        "原生选项顺序不变，Allow all 插在首个拒绝项之前"
    );
    assert_eq!(
        opts[0].action,
        ApprovalAction::ExternalOption {
            option_id: "opt-allow-once".into(),
            kind: "allow_once".into(),
        }
    );
    assert_eq!(opts[2].action, ApprovalAction::AllowAllForSession);
    assert_eq!(
        opts[3].action,
        ApprovalAction::ExternalOption {
            option_id: "opt-reject-once".into(),
            kind: "reject_once".into(),
        }
    );

    // 无拒绝项时 Allow all 落在末尾。
    let allow_only = external_permission_state(external_options()[..2].to_vec(), true);
    let opts = allow_only.options();
    assert_eq!(opts.len(), 3);
    assert_eq!(opts[2].action, ApprovalAction::AllowAllForSession);

    // 不开快捷项时只保留原生选项。
    let native_only = external_permission_state(external_options(), false);
    assert_eq!(native_only.options().len(), 3);
}

#[test]
fn external_url_options_are_open_decline_cancel() {
    use crate::app::state::ApprovalAction;
    use crate::ui::text;

    let (state, pane) = pending_external_url();
    let item = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.approvals.front())
        .expect("front");
    let opts = item.options();
    let labels: Vec<&str> = opts.iter().map(|opt| opt.label.as_ref()).collect();
    assert_eq!(
        labels,
        vec![
            text::LX_EXTERNAL_URL_OPT_OPEN,
            text::LX_EXTERNAL_URL_OPT_DECLINE,
            text::LX_EXTERNAL_URL_OPT_CANCEL,
        ]
    );
    assert_eq!(opts[0].preview, "auth.example.com");
    assert_eq!(
        opts[0].action,
        ApprovalAction::ExternalUrl(ExternalUrlDecision::Accept)
    );
    assert_eq!(
        opts[1].action,
        ApprovalAction::ExternalUrl(ExternalUrlDecision::Decline)
    );
    assert_eq!(
        opts[2].action,
        ApprovalAction::ExternalUrl(ExternalUrlDecision::Cancel)
    );
}

fn external_permission_state(
    options: Vec<ExternalApprovalOption>,
    allow_all_shortcut: bool,
) -> ApprovalState {
    let pane = PaneId::alloc();
    ApprovalState::new_external_permission(
        key_for(pane),
        "extperm:agent-1:7".into(),
        approval(SandboxApprovalKind::Escalation, None),
        options,
        allow_all_shortcut,
        None,
        None,
    )
}

#[test]
fn enter_commits_the_highlighted_native_option() {
    let (mut state, pane) = pending_external(external_options(), true);
    assert!(pressed(&mut state, LxInput::Enter));
    assert_eq!(
        external_option_effect(&state),
        Some(("opt-allow-once".into(), "allow_once".into()))
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
}

#[test]
fn escape_rejects_with_the_native_reject_option() {
    let (mut state, pane) = pending_external(external_options(), false);
    assert!(pressed(&mut state, LxInput::Escape));
    assert_eq!(
        external_option_effect(&state),
        Some(("opt-reject-once".into(), "reject_once".into())),
        "Esc 必须回传原生拒绝选项而非凭空造裁决"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );
}

#[test]
fn escape_without_reject_option_falls_back_to_denied() {
    let (mut state, _pane) = pending_external(external_options()[..2].to_vec(), false);
    assert!(pressed(&mut state, LxInput::Escape));
    assert!(external_option_effect(&state).is_none());
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Denied));
}

#[test]
fn escape_cancels_external_url_confirmation() {
    let (mut state, pane) = pending_external_url();
    assert!(pressed(&mut state, LxInput::Escape));
    assert_eq!(
        external_url_effect(&state),
        Some(ExternalUrlDecision::Cancel)
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );

    // 鼠标点第一项 = Open in browser。
    let (mut state, pane) = pending_external_url();
    assert!(crate::app::update::select_lx_approval(&mut state, pane, 0));
    assert_eq!(
        external_url_effect(&state),
        Some(ExternalUrlDecision::Accept)
    );
}

#[test]
fn external_tab_enter_answers_the_approval_before_the_list() {
    use crate::app::state::{TaskPage, TaskTab};

    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    state.pane_mut_anywhere(pane).expect("pane").lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    assert!(pressed(&mut state, LxInput::Enter));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Once));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .task
            .as_ref()
            .is_some_and(|page| page.tab == TaskTab::External),
        "裁决后仍停留在 External 页"
    );
}

#[test]
fn external_tab_esc_denies_without_closing_the_page() {
    use crate::app::state::{TaskPage, TaskTab};

    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    state.pane_mut_anywhere(pane).expect("pane").lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    assert!(pressed(&mut state, LxInput::Escape));
    assert_eq!(decision(&state), Some(SandboxApprovalDecision::Denied));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.task.is_some(),
        "Esc 只拒绝审批，不能关闭 External 页"
    );
}

#[test]
fn external_tab_routes_native_options_to_external_answer_effect() {
    use crate::app::state::{ApprovalState, ExternalApprovalOption, TaskPage, TaskTab};

    let mut state = ready_state("draft");
    let pane = focus_pane(&state);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });
    target
        .lx
        .approvals
        .push_back(ApprovalState::new_external_permission(
            key_for(pane),
            "extperm:call".into(),
            approval(SandboxApprovalKind::Escalation, None),
            vec![ExternalApprovalOption {
                option_id: "allow_later".into(),
                name: "Allow later".into(),
                kind: "allow_once".into(),
            }],
            false,
            None,
            None,
        ));

    assert!(pressed(&mut state, LxInput::Enter));
    let answered = state.effects.iter().find_map(|effect| match effect {
        Effect::AnswerExternalApproval {
            option_id, kind, ..
        } => Some((option_id.clone(), kind.clone())),
        _ => None,
    });
    assert_eq!(answered, Some(("allow_later".into(), "allow_once".into())));
}

#[test]
fn processes_tab_keeps_list_priority_and_does_not_answer_background_approvals() {
    use crate::app::state::{TaskPage, TaskTab};

    let (mut state, pane, _) = pending(SandboxApprovalKind::Escalation, None);
    state.pane_mut_anywhere(pane).expect("pane").lx.task = Some(TaskPage {
        tab: TaskTab::Processes,
        ..TaskPage::default()
    });

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(decision(&state).is_none(), "后台页不抢审批焦点");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.approvals.len(),
        1,
        "审批仍挂起，等待用户切回 External"
    );
}

#[test]
fn allow_all_preserves_pending_external_url_confirmations_in_queue() {
    use crate::app::state::ApprovalState;

    let mut state = ready_state("draft");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target
            .lx
            .approvals
            .push_back(external_permission_state(external_options(), true));
        target
            .lx
            .approvals
            .push_back(ApprovalState::new_external_url(
                key_for(pane),
                "exturl:1".into(),
                approval(SandboxApprovalKind::Escalation, None),
                "oauth-1".into(),
                "auth.example.com".into(),
                "https://auth.example.com/login".into(),
                "Authorize account".into(),
            ));
    }

    // 选中第 3 项（Allow all for session）并确认。
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    assert!(pressed(&mut state, LxInput::Enter));

    let remaining = &state.pane_anywhere(pane).expect("pane").lx.approvals;
    assert_eq!(remaining.len(), 1, "AllowAll 绝不能丢弃排队的 URL 确认项");
    assert_eq!(remaining[0].call_id, "exturl:1");
    assert!(
        external_url_effect(&state).is_none(),
        "AllowAll 不得自动批准外链确认"
    );
}

#[test]
fn url_confirmation_ignores_y_a_and_shift_a_shortcuts() {
    for key in [LxInput::Char('y'), LxInput::Char('a'), LxInput::Char('A')] {
        let (mut state, pane) = pending_external_url();
        assert!(
            !pressed(&mut state, key),
            "URL 确认卡按 {key:?} 不得弹出卡片"
        );
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.approvals.len(), 1);
        assert!(!target.lx.sandbox_allow_all);
        assert!(state.effects.is_empty(), "按 {key:?} 不得产生任何裁决效应");
    }
}

#[test]
fn external_permission_ignores_y_a_and_disallowed_shift_a_and_preserves_queue() {
    // 1. 外部权限项无视 y / a 快捷键，且 allow_all_shortcut == false 时无视 Shift+A。
    for (allow_all, keys) in [
        (true, vec![LxInput::Char('y'), LxInput::Char('a')]),
        (
            false,
            vec![LxInput::Char('y'), LxInput::Char('a'), LxInput::Char('A')],
        ),
    ] {
        for key in keys {
            let (mut state, pane) = pending_external(external_options(), allow_all);
            assert!(!pressed(&mut state, key), "{key:?} 不得绕过外部原生选项");
            let target = state.pane_anywhere(pane).expect("pane");
            assert_eq!(target.lx.approvals.len(), 1);
            assert!(!target.lx.sandbox_allow_all);
            assert!(state.effects.is_empty());
        }
    }

    // 2. 队列为 [Url, Permission(allow_all=true)] 时在前端 URL 弹窗按 Shift+A 不得放行后续权限。
    let (mut state, pane) = pending_external_url();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .approvals
        .push_back(external_permission_state(external_options(), true));
    assert!(!pressed(&mut state, LxInput::Char('A')));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.approvals.len(), 2);
    assert!(!target.lx.sandbox_allow_all);
    assert!(state.effects.is_empty());

    // 3. commit_allow_all 必须同时保留排队中的 Url 与 Permission(allow_all_shortcut=false)。
    let (mut state, pane) = pending_external(external_options(), true);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let mut restricted = external_permission_state(external_options(), false);
        restricted.call_id = "extperm:restricted".into();
        target.lx.approvals.push_back(restricted);
        target
            .lx
            .approvals
            .push_back(ApprovalState::new_external_url(
                key_for(pane),
                "exturl:queued".into(),
                approval(SandboxApprovalKind::Escalation, None),
                "oauth-2".into(),
                "auth.example.com".into(),
                "https://auth.example.com/login".into(),
                "Authorize account".into(),
            ));
    }
    assert!(pressed(&mut state, LxInput::Char('A')));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.sandbox_allow_all);
    let remaining_ids: Vec<&str> = target
        .lx
        .approvals
        .iter()
        .map(|item| item.call_id.as_str())
        .collect();
    assert_eq!(
        remaining_ids,
        vec!["extperm:restricted", "exturl:queued"],
        "allow_all_shortcut=false 的外部权限与 URL 确认都必须保留在队列中"
    );
    assert_eq!(
        external_option_effect(&state),
        Some(("opt-allow-once".into(), "allow_once".into()))
    );
    assert!(external_url_effect(&state).is_none());
}

#[test]
fn change_directory_approval_options_and_shortcuts_behave_as_once_with_allow_all() {
    use crate::app::state::{ApprovalAction, ApprovalState};
    use crate::ui::text;

    let (_, pane, key) = pending(SandboxApprovalKind::ChangeDirectory, None);
    let mut req = approval(SandboxApprovalKind::ChangeDirectory, None);
    req.from_cwd = Some("/ws/a".into());
    req.cwd = "/ws/b".into();
    assert!(
        !req.can_approve_for_session(),
        "ChangeDirectory 不单独拆出 ForSession 选项"
    );
    let item = ApprovalState::new(key, "call-cd".into(), req);
    let opts = item.options();
    assert_eq!(opts.len(), 3);
    assert_eq!(opts[0].label, text::LX_APPROVAL_OPT_APPROVE_MOVE);
    assert_eq!(opts[0].preview, text::LX_APPROVAL_OPT_SESSION_PREVIEW);
    assert_eq!(
        opts[0].action,
        ApprovalAction::Decision(SandboxApprovalDecision::Once)
    );
    assert_eq!(opts[1].label, text::LX_APPROVAL_OPT_ALLOW_ALL);
    assert_eq!(opts[1].preview, text::LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW);
    assert_eq!(opts[1].action, ApprovalAction::AllowAllForSession);
    assert_eq!(opts[2].label, text::LX_APPROVAL_OPT_DENY);
    assert_eq!(opts[2].preview, "");
    assert_eq!(
        opts[2].action,
        ApprovalAction::Decision(SandboxApprovalDecision::Denied)
    );

    // `'y'` 直接放行（Once）。
    let (mut state_y, pane_y, _) = pending(SandboxApprovalKind::ChangeDirectory, None);
    assert!(pressed(&mut state_y, LxInput::Char('y')));
    assert_eq!(decision(&state_y), Some(SandboxApprovalDecision::Once));
    assert!(
        state_y
            .pane_anywhere(pane_y)
            .expect("pane")
            .lx
            .approvals
            .is_empty()
    );

    // `'a'` 不生效（没有 ForSession 选项）。
    let (mut state_a, pane_a, _) = pending(SandboxApprovalKind::ChangeDirectory, None);
    crate::app::update::apply_lx_input(&mut state_a, LxInput::Char('a'));
    assert!(decision(&state_a).is_none());
    assert_eq!(
        state_a
            .pane_anywhere(pane_a)
            .expect("pane")
            .lx
            .approvals
            .len(),
        1
    );

    // `'A'` 开启内存全放行并返回 Once。
    let (mut state_all, pane_all, _) = pending(SandboxApprovalKind::ChangeDirectory, None);
    assert!(pressed(&mut state_all, LxInput::Char('A')));
    assert_eq!(decision(&state_all), Some(SandboxApprovalDecision::Once));
    assert!(
        state_all
            .pane_anywhere(pane_all)
            .expect("pane")
            .lx
            .sandbox_allow_all
    );

    // `Esc` / `'n'` 拒绝。
    let (mut state_n, _, _) = pending(SandboxApprovalKind::ChangeDirectory, None);
    assert!(pressed(&mut state_n, LxInput::Char('n')));
    assert_eq!(decision(&state_n), Some(SandboxApprovalDecision::Denied));
    let _ = pane;
}

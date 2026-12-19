//! T5.2 Explorer 三档采样预算（quick 5/8/9, medium 12/20/21, very_thorough 24/40/41）、
//! `spawn_agent` 的 `thoroughness` 参数解析与 Hybrid 过时 `wait` 引导修复单测。

use crate::chat::agent::{
    AgentRole, ExplorerStepAction, ExplorerStepBudget, ExplorerThoroughness, SubagentOp,
    parse_control,
};

#[test]
fn explorer_budget_tiers_match_exact_d10_thresholds_and_caps() {
    let cases = [
        (ExplorerThoroughness::Quick, 5u32, 8u32, 9u32),
        (ExplorerThoroughness::Medium, 12u32, 20u32, 21u32),
        (ExplorerThoroughness::VeryThorough, 24u32, 40u32, 41u32),
    ];
    for (tier, nudge, cap, max_total) in cases {
        assert_eq!(tier.nudge_at(), nudge);
        assert_eq!(tier.max_exploration_steps(), cap);
        assert_eq!(tier.max_total_steps(), max_total);

        let mut budget = ExplorerStepBudget::new(tier);
        let mut nudges = 0u32;
        for step in 1..cap {
            match budget.record_effective_step(true) {
                ExplorerStepAction::InjectNudge(_) => {
                    assert_eq!(step, nudge, "60% 提醒只在第 {nudge} 步触发一次");
                    nudges += 1;
                }
                ExplorerStepAction::Continue => {}
                other => panic!("unexpected action at step {step}: {other:?}"),
            }
        }
        assert_eq!(nudges, 1, "60% 提醒必须仅注入一次");
        assert!(!budget.hit_step_limit());

        // 第 cap 步仍发出工具调用 -> 结算本步后转无工具总结。
        assert!(matches!(
            budget.record_effective_step(true),
            ExplorerStepAction::EnterFinalSummaryOnly(_)
        ));
        assert!(budget.hit_step_limit());
        assert!(budget.is_summary_only());

        // 第 cap + 1 步（无工具总结）直接完成。
        assert_eq!(
            budget.record_effective_step(false),
            ExplorerStepAction::CompletedNormally
        );
        assert_eq!(budget.steps_taken(), max_total);
    }
}

#[test]
fn finishing_with_answer_on_cap_step_does_not_mark_partial() {
    let mut budget = ExplorerStepBudget::new(ExplorerThoroughness::Quick);
    for _ in 1..8 {
        let _ = budget.record_effective_step(true);
    }
    // 第 8 步直接产出最终回答（无工具调用）-> 正常完成，不误标 partial。
    assert_eq!(
        budget.record_effective_step(false),
        ExplorerStepAction::CompletedNormally
    );
    assert!(!budget.hit_step_limit());
}

#[test]
fn spawn_agent_parses_thoroughness_for_explorer_only() {
    let ok = parse_control(
        "spawn_agent",
        r#"{"role":"explorer","title":"Scan","task":"find foo","thoroughness":"quick"}"#,
    )
    .expect("spawn")
    .expect("valid");
    match ok {
        SubagentOp::Spawn {
            role, thoroughness, ..
        } => {
            assert_eq!(role, AgentRole::Explorer);
            assert_eq!(thoroughness, Some(ExplorerThoroughness::Quick));
        }
        other => panic!("unexpected op: {other:?}"),
    }

    // 省略 thoroughness 兼容旧调用（None 等价默认 medium）。
    let legacy = parse_control(
        "spawn_agent",
        r#"{"role":"explorer","title":"Scan","task":"find foo"}"#,
    )
    .expect("spawn")
    .expect("valid");
    match legacy {
        SubagentOp::Spawn { thoroughness, .. } => assert_eq!(thoroughness, None),
        other => panic!("unexpected op: {other:?}"),
    }

    // 非 explorer 角色传 thoroughness 必须拒绝。
    let err = parse_control(
        "spawn_agent",
        r#"{"role":"executor","title":"Edit","task":"edit","thoroughness":"quick"}"#,
    )
    .expect("spawn");
    assert!(err.is_err());

    // 非法档位必须拒绝。
    let bad = parse_control(
        "spawn_agent",
        r#"{"role":"explorer","title":"Scan","task":"find","thoroughness":"extreme"}"#,
    )
    .expect("spawn");
    assert!(bad.is_err());
}

#[test]
fn hybrid_outcome_no_longer_advises_banned_wait_action() {
    let spawned = crate::chat::hybrid::HybridOutcome::Spawned {
        agent_id: "ext-1".into(),
        provider: "claude".into(),
        title: "Review".into(),
        acp_session_id: "acp-1".into(),
        cwd: "/ws".into(),
        model: None,
    };
    let text = spawned.format_for_model();
    assert!(
        !text.contains("action=\"wait\""),
        "Spawned 回执不得再教模型调用已禁用的 action=\"wait\": {text}"
    );
    let sent = crate::chat::hybrid::HybridOutcome::InputSent {
        agent_id: "ext-1".into(),
        provider: "claude".into(),
        status: "running".into(),
    };
    assert!(!sent.format_for_model().contains("action=\"wait\""));
}

//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn unchanged_env_and_runtime_returns_none() {
    let env = "<environment_context version=\"lx-18\">\n<cwd>/w</cwd>\n</environment_context>";
    let turn1 = build_turn_context_delta(None, Some(env), None, None).expect("turn 1");
    assert!(turn1.starts_with("<turn_context>"));
    assert!(turn1.contains(env));

    let (prev_env, prev_rt) = latest_turn_context_baseline([turn1.as_str()]);
    assert_eq!(prev_env.as_deref(), Some(env));
    assert_eq!(prev_rt, None);
    assert!(build_turn_context_delta(prev_env.as_deref(), Some(env), None, None).is_none());
}

#[test]
fn runtime_clears_once_then_resets_baseline() {
    let env = "<environment_context><cwd>/w</cwd></environment_context>";
    let t1 = build_turn_context_delta(None, Some(env), None, Some("plan step 1")).expect("t1");
    let (p_env, p_rt) = latest_turn_context_baseline([t1.as_str()]);
    assert_eq!(p_env.as_deref(), Some(env));
    assert!(p_rt.as_deref().is_some_and(|s| s.contains("plan step 1")));

    // 运行时状态清空：只发 <runtime_context>none</runtime_context>，不重发不变的 env。
    let t2 = build_turn_context_delta(p_env.as_deref(), Some(env), p_rt.as_deref(), None)
        .expect("t2 clears runtime");
    assert!(!t2.contains("<environment_context"));
    assert!(t2.contains("<runtime_context>none</runtime_context>"));

    // 下一轮基线重置为 None，继续为 None 时不再发送。
    let (p_env2, p_rt2) = latest_turn_context_baseline([t1.as_str(), t2.as_str()]);
    assert_eq!(p_env2.as_deref(), Some(env));
    assert_eq!(p_rt2, None);
    assert!(
        build_turn_context_delta(p_env2.as_deref(), Some(env), p_rt2.as_deref(), None).is_none()
    );
}

#[test]
fn legacy_unwrapped_environment_context_is_recognized_as_baseline() {
    let env = "<environment_context><cwd>/legacy</cwd></environment_context>";
    let (prev_env, prev_rt) = latest_turn_context_baseline([env]);
    assert_eq!(prev_env.as_deref(), Some(env));
    assert_eq!(prev_rt, None);
    assert!(build_turn_context_delta(prev_env.as_deref(), Some(env), None, None).is_none());
}

#[test]
fn preview_and_subagent_runtime_delta_emits_only_on_change_with_latest_snapshot() {
    let env = "<environment_context><cwd>/w</cwd></environment_context>";
    let rt_pending = "<previews>\n- round=1 format=grill_me status=pending note=\"awaiting user submission\"\n</previews>";
    let t1 = build_turn_context_delta(None, Some(env), None, Some(rt_pending)).expect("t1");
    let (p_env, p_rt) = latest_turn_context_baseline([t1.as_str()]);
    // Unchanged state produces no delta.
    assert!(
        build_turn_context_delta(
            p_env.as_deref(),
            Some(env),
            p_rt.as_deref(),
            Some(rt_pending)
        )
        .is_none()
    );
    // State transition to cancelled emits one updated snapshot replacing old state.
    let rt_cancelled = "<previews>\n- round=1 format=grill_me status=cancelled note=\"cancelled; do not wait for submission\"\n</previews>";
    let t2 = build_turn_context_delta(
        p_env.as_deref(),
        Some(env),
        p_rt.as_deref(),
        Some(rt_cancelled),
    )
    .expect("t2");
    assert!(t2.contains("status=cancelled"));
    assert!(!t2.contains("status=pending"));
}

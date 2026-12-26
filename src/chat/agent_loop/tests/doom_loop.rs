use super::super::doom_loop::{
    DoomLoopDetector, IDENTICAL_BREAK_THRESHOLD, IDENTICAL_WARN_THRESHOLD, LoopAction,
    TOOL_CALL_LOOP_CODE,
};
use super::*;

#[test]
fn consecutive_identical_calls_warn_at_three_and_break_at_five() {
    let mut detector = DoomLoopDetector::new();
    let args = r#"{"path":"src/lib.rs","offset":1,"limit":50}"#;

    assert_eq!(detector.record_call("read", args), LoopAction::Continue);
    assert_eq!(detector.record_call("read", args), LoopAction::Continue);

    let warn = detector.record_call("read", args);
    assert!(
        matches!(warn, LoopAction::Warn(ref msg) if msg.contains("`read`") && msg.contains("3 times")),
        "expected Warn on 3rd call, got {warn:?}"
    );

    assert_eq!(detector.record_call("read", args), LoopAction::Continue);
    assert_eq!(
        detector.record_call("read", args),
        LoopAction::Break(TOOL_CALL_LOOP_CODE.to_string())
    );
}

#[test]
fn key_order_and_whitespace_canonicalize_to_same_fingerprint() {
    let mut detector = DoomLoopDetector::new();
    let a = r#"{"path": "a.rs", "nested": {"z": 2, "a": 1}, "offset": 10}"#;
    let b = r#"{"offset":10,"nested":{"a":1,"z":2},"path":"a.rs"}"#;
    let c = r#"{ "nested" : { "a" : 1 , "z" : 2 } , "offset" : 10 , "path" : "a.rs" }"#;

    assert_eq!(detector.record_call("read", a), LoopAction::Continue);
    assert_eq!(detector.record_call("read", b), LoopAction::Continue);
    assert!(matches!(
        detector.record_call("read", c),
        LoopAction::Warn(_)
    ));
}

#[test]
fn different_call_resets_identical_streak() {
    let mut detector = DoomLoopDetector::new();
    let same = r#"{"path":"a.rs"}"#;
    let other = r#"{"path":"b.rs"}"#;

    assert_eq!(detector.record_call("read", same), LoopAction::Continue);
    assert_eq!(detector.record_call("read", same), LoopAction::Continue);
    assert!(matches!(
        detector.record_call("read", same),
        LoopAction::Warn(_)
    ));
    // 切换参数后重新计数，再连调 3 次才会再次 Warn，不会直接 Break。
    assert_eq!(detector.record_call("read", other), LoopAction::Continue);
    assert_eq!(detector.record_call("read", same), LoopAction::Continue);
    assert_eq!(detector.record_call("read", same), LoopAction::Continue);
    assert!(matches!(
        detector.record_call("read", same),
        LoopAction::Warn(_)
    ));
}

#[test]
fn cyclic_loops_of_period_two_three_and_four_warn_then_break() {
    for period in 2..=4usize {
        let mut detector = DoomLoopDetector::new();
        let cycle: Vec<(String, String)> = (0..period)
            .map(|idx| ("read".to_string(), format!(r#"{{"path":"file_{idx}.rs"}}"#)))
            .collect();

        // 前两轮不触发
        for _ in 0..2 {
            for (name, args) in &cycle {
                assert_eq!(
                    detector.record_call(name, args),
                    LoopAction::Continue,
                    "period={period}"
                );
            }
        }
        // 第 3 轮末尾触发 Warn
        for (idx, (name, args)) in cycle.iter().enumerate() {
            let action = detector.record_call(name, args);
            if idx + 1 == period {
                assert!(
                    matches!(action, LoopAction::Warn(_)),
                    "period={period} expected Warn at end of 3rd cycle, got {action:?}"
                );
            } else {
                assert_eq!(action, LoopAction::Continue, "period={period}");
            }
        }
        // 第 4 轮中间步因移位后缀同样已满 3 轮只 Warn 不提前 Break，第 4 轮末尾触发 Break
        for (idx, (name, args)) in cycle.iter().enumerate() {
            let action = detector.record_call(name, args);
            if idx + 1 == period {
                assert_eq!(
                    action,
                    LoopAction::Break(TOOL_CALL_LOOP_CODE.to_string()),
                    "period={period} expected Break at end of 4th cycle"
                );
            } else {
                assert!(
                    matches!(action, LoopAction::Warn(_)),
                    "period={period} idx={idx} expected Warn before 4th cycle completes, got {action:?}"
                );
            }
        }
    }
}

#[test]
fn polling_wait_agent_and_empty_write_stdin_are_exempt() {
    let mut detector = DoomLoopDetector::new();

    for _ in 0..10 {
        assert_eq!(
            detector.record_call("wait_agent", r#"{"targets":["sub-1"],"timeout_ms":1000}"#),
            LoopAction::Continue
        );
        assert_eq!(
            detector.record_call("write_stdin", r#"{"session_id":7}"#),
            LoopAction::Continue
        );
        assert_eq!(
            detector.record_call("write_stdin", r#"{"session_id":7,"chars":""}"#),
            LoopAction::Continue
        );
    }

    // 非空 chars 的 write_stdin 不豁免（防止重复注入相同输入死循环）。
    let non_empty = r#"{"session_id":7,"chars":"ls\n"}"#;
    assert_eq!(
        detector.record_call("write_stdin", non_empty),
        LoopAction::Continue
    );
    assert_eq!(
        detector.record_call("write_stdin", non_empty),
        LoopAction::Continue
    );
    assert!(matches!(
        detector.record_call("write_stdin", non_empty),
        LoopAction::Warn(_)
    ));
}

#[tokio::test]
async fn run_agent_turn_warns_at_three_then_allows_recovery_or_breaks_at_five() {
    let fixture = Fixture::new("doom-loop-e2e");
    std::fs::write(fixture.path().join("a.txt"), "hello\n").expect("write a");
    std::fs::write(fixture.path().join("b.txt"), "world\n").expect("write b");
    let same_args = r#"{"path":"a.txt"}"#;
    let recovery_args = r#"{"path":"b.txt"}"#;

    // 场景 1：连调 3 次后收到 <system-update> 纠偏，第 4 步切换参数并正常完成。
    let recover_script = Script::new(
        vec![
            tool_calls(&[("c1", "read", same_args, 0)], None),
            tool_calls(&[("c2", "read", same_args, 0)], None),
            tool_calls(&[("c3", "read", same_args, 0)], None),
            tool_calls(&[("c4", "read", recovery_args, 0)], None),
            final_response("recovered after warning", None),
        ],
        StopReason::Complete,
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        recover_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let step4_items = recover_script.items_of(3);
    assert!(
        step4_items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text)
                if text.contains("<system-update>")
                    && text.contains("Loop detected:")
                    && text.contains("`read`")
        )),
        "expected doom_loop <system-update> warning before step 4: {step4_items:?}"
    );

    // 场景 2：忽略警告连续 5 次相同调用 -> 干净终止并报 tool call loop detected。
    let mut break_steps = Vec::new();
    for idx in 0..=IDENTICAL_BREAK_THRESHOLD {
        break_steps.push(tool_calls(
            &[(&format!("b{idx}"), "read", same_args, 0)],
            None,
        ));
    }
    break_steps.push(final_response("unreachable", None));
    let break_script = Script::new(break_steps, StopReason::Complete);
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        break_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: TOOL_CALL_LOOP_CODE.to_string(),
        }
    );
    assert_eq!(break_script.request_count(), IDENTICAL_BREAK_THRESHOLD);
    assert_eq!(IDENTICAL_WARN_THRESHOLD, 3);
}

#[test]
fn high_context_single_probe_streak_injects_soft_efficiency_nudge_once_without_breaking() {
    use crate::chat::agent_loop::doom_loop::{
        HIGH_CONTEXT_MICRO_LOOP_TOKENS, HIGH_CONTEXT_SINGLE_PROBE_THRESHOLD,
    };
    let fixture = Fixture::new("high-ctx-nudge");
    let mut ctx = context(fixture.path());
    // 构造 >50k tokens 的上下文（>200k 字符）。
    ctx.items_mut()
        .push(ModelItem::AssistantText("x".repeat(220_000)));
    assert!(ctx.predicted_next_tokens() >= HIGH_CONTEXT_MICRO_LOOP_TOKENS);

    let mut detector = DoomLoopDetector::new();
    let initial_len = ctx.items().len();
    for i in 0..HIGH_CONTEXT_SINGLE_PROBE_THRESHOLD {
        let call = ReadyToolCall {
            call_id: format!("c-{i}"),
            name: "exec_command".into(),
            arguments_json: format!(r#"{{"cmd":"echo step {i}"}}"#),
            ordinal: 0,
            provider_metadata_json: None,
        };
        assert_eq!(detector.observe_step(&[call], &mut ctx), None);
    }
    assert_eq!(
        ctx.items().len(),
        initial_len + 1,
        "must inject exactly one soft efficiency nudge at threshold"
    );
    let last_text = match ctx.items().last() {
        Some(ModelItem::UserText(t)) => t.as_str(),
        other => panic!("expected UserText nudge, got {other:?}"),
    };
    assert!(last_text.contains("High-context efficiency note"));

    // 再继续单发不会重复注入第二条，也不会熔断。
    let extra = ReadyToolCall {
        call_id: "c-extra".into(),
        name: "read".into(),
        arguments_json: r#"{"path":"z.rs"}"#.into(),
        ordinal: 0,
        provider_metadata_json: None,
    };
    assert_eq!(detector.observe_step(&[extra], &mut ctx), None);
    assert_eq!(ctx.items().len(), initial_len + 1);
}

#[test]
fn high_context_nudge_counts_glob_and_uses_readonly_wording_for_subagent() {
    let fixture = Fixture::new("high-ctx-subagent-glob");
    let mut ctx = context(fixture.path());
    ctx.request.purpose =
        crate::chat::events::RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer);
    ctx.items_mut()
        .push(ModelItem::AssistantText("x".repeat(220_000)));
    let mut detector = DoomLoopDetector::new();
    let initial_len = ctx.items().len();
    for i in 0..6 {
        let call = ReadyToolCall {
            call_id: format!("g-{i}"),
            name: "glob".into(),
            arguments_json: format!(r#"{{"pattern":"src/mod_{i}/*.rs"}}"#),
            ordinal: 0,
            provider_metadata_json: None,
        };
        assert_eq!(detector.observe_step(&[call], &mut ctx), None);
    }
    assert_eq!(ctx.items().len(), initial_len + 1);
    let last_text = match ctx.items().last() {
        Some(ModelItem::UserText(t)) => t.as_str(),
        other => panic!("expected UserText nudge, got {other:?}"),
    };
    assert!(last_text.contains("`read`/`search`/`glob`"));
    assert!(!last_text.contains("cargo test"));
}

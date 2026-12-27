use super::super::doom_loop::{
    DoomLoopDetector, IDENTICAL_BREAK_THRESHOLD, IDENTICAL_WARN_THRESHOLD, LoopAction,
    REPEATED_READ_PAUSE_REASON, ReadObservation, StepObservation, TOOL_CALL_LOOP_CODE,
    union_overlap_lines,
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
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, None),
            StepObservation::Continue
        );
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
    assert_eq!(
        detector.observe_step(&[extra], &mut ctx, None),
        StepObservation::Continue
    );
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
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, None),
            StepObservation::Continue
        );
    }
    assert_eq!(ctx.items().len(), initial_len + 1);
    let last_text = match ctx.items().last() {
        Some(ModelItem::UserText(t)) => t.as_str(),
        other => panic!("expected UserText nudge, got {other:?}"),
    };
    assert!(last_text.contains("`read`/`search`/`glob`"));
    assert!(!last_text.contains("cargo test"));
}

#[test]
fn repeated_read_union_overlap_deduplicates_prior_intervals() {
    // C1: 先读 1–60 与 41–80，再读 1–100 -> 并集为 80 行（80%），不重复计 41–60。
    assert_eq!(union_overlap_lines(&[(1, 60), (41, 80)], 1, 100), 80);
    // 1–79 对 1–100 为 79 行（79% < 80%）。
    assert_eq!(union_overlap_lines(&[(1, 79)], 1, 100), 79);
    // 非重叠相邻分页 -> 0。
    assert_eq!(union_overlap_lines(&[(1, 100)], 101, 200), 0);
}

#[test]
fn repeated_read_two_stage_warn_then_pause_and_reset_boundaries() {
    let fixture = Fixture::new("repeated-read-two-stage");
    let mut ctx = context(fixture.path());
    ctx.subagent_depth = 0; // 主会话
    ctx.request.purpose = crate::chat::events::RequestPurpose::Chat;
    ctx.work_mode = crate::chat::work_mode::WorkMode::Build;
    // > 50k tokens 高上下文区
    ctx.items_mut()
        .push(ModelItem::AssistantText("x".repeat(220_000)));

    let mut detector = DoomLoopDetector::new();
    let base_items = ctx.items().len();

    let feed_read = |detector: &mut DoomLoopDetector,
                     ctx: &mut ModelContext,
                     idx: usize,
                     file: &str,
                     ver: &str,
                     start: u64,
                     end: u64|
     -> StepObservation {
        let call_id = format!("r-{idx}");
        let call = ReadyToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            arguments_json: format!(
                r#"{{"path":"{file}","offset":{start},"limit":{}}}"#,
                end - start + 1
            ),
            ordinal: 0,
            provider_metadata_json: None,
        };
        ctx.record_step_read_observation(
            call_id,
            ReadObservation {
                path: fixture.path().join(file),
                version: ver.to_string(),
                start_line: start,
                end_line: end,
            },
        );
        detector.observe_step(&[call], ctx, None)
    };

    // C4: 先 6 次全新读取（0 重复），再 5 次滑窗重叠读取（11 次中 5 重复）-> 尚未满 12，不告警。
    for i in 0..6 {
        let file = format!("f{i}.rs");
        assert_eq!(
            feed_read(&mut detector, &mut ctx, i, &file, "v1", 1, 100),
            StepObservation::Continue
        );
    }
    for i in 0..5 {
        let file = format!("f{i}.rs");
        assert_eq!(
            feed_read(&mut detector, &mut ctx, 10 + i, &file, "v1", 2, 100),
            StepObservation::Continue
        );
    }
    // 第 12 次有效读命中第 6 次重叠 -> 注入一次收敛提示，不暂停。
    assert_eq!(
        feed_read(&mut detector, &mut ctx, 15, "f5.rs", "v1", 5, 100),
        StepObservation::Continue
    );
    let warn_text = ctx
        .items()
        .iter()
        .skip(base_items)
        .filter_map(|item| match item {
            ModelItem::UserText(t) => Some(t.as_str()),
            _ => None,
        })
        .find(|t| t.contains("substantially overlap earlier reads"))
        .expect("expected repeated-read warning");
    assert!(warn_text.contains("6 of your last 12 reads"), "{warn_text}");
    assert!(
        warn_text.contains("(most repeated: f0.rs, f1.rs)"),
        "expected top repeated file names in warning: {warn_text}"
    );

    // C5: 提示后再读 7 次（即使全重叠）不暂停；第 8 次累计 5/8 重叠 -> 暂停！
    for i in 0..7 {
        let file = format!("f{}.rs", i % 6);
        assert_eq!(
            feed_read(
                &mut detector,
                &mut ctx,
                30 + i,
                &file,
                "v1",
                3 + i as u64,
                100
            ),
            StepObservation::Continue
        );
    }
    assert_eq!(
        feed_read(&mut detector, &mut ctx, 37, "f0.rs", "v1", 4, 100),
        StepObservation::Pause(REPEATED_READ_PAUSE_REASON)
    );

    // C8: 发生 edit 后清窗口，重新读取不再立即暂停。
    let edit_call = ReadyToolCall {
        call_id: "e-1".into(),
        name: "edit".into(),
        arguments_json: r#"{"path":"f0.rs","old_string":"a","new_string":"b"}"#.into(),
        ordinal: 0,
        provider_metadata_json: None,
    };
    assert_eq!(
        detector.observe_step(&[edit_call], &mut ctx, None),
        StepObservation::Continue
    );
    assert_eq!(
        feed_read(&mut detector, &mut ctx, 40, "f0.rs", "v2", 1, 100),
        StepObservation::Continue
    );
}

#[test]
fn repeated_read_respects_scope_version_and_readonly_mcp() {
    let fixture = Fixture::new("repeated-read-scope");
    let mut ctx = context(fixture.path());
    ctx.subagent_depth = 0;
    ctx.request.purpose = crate::chat::events::RequestPurpose::Chat;
    ctx.work_mode = crate::chat::work_mode::WorkMode::Plan; // Plan 模式不启用新增保护
    ctx.items_mut()
        .push(ModelItem::AssistantText("x".repeat(220_000)));

    let mut detector = DoomLoopDetector::new();
    for i in 0..25 {
        let call_id = format!("p-{i}");
        let call = ReadyToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            arguments_json: format!(
                r#"{{"path":"a.rs","offset":{},"limit":{}}}"#,
                (i % 3) + 1,
                90 + i
            ),
            ordinal: 0,
            provider_metadata_json: None,
        };
        ctx.record_step_read_observation(
            call_id,
            ReadObservation {
                path: fixture.path().join("a.rs"),
                version: "v1".into(),
                start_line: (i % 3) as u64 + 1,
                end_line: 90,
            },
        );
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, None),
            StepObservation::Continue
        );
    }

    // C3: Build 主会话下，每次版本变化都不算重复读取。
    ctx.work_mode = crate::chat::work_mode::WorkMode::Build;
    for i in 0..25 {
        let call_id = format!("v-{i}");
        let call = ReadyToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            arguments_json: format!(r#"{{"path":"a.rs","offset":1,"limit":{}}}"#, 80 + i),
            ordinal: 0,
            provider_metadata_json: None,
        };
        ctx.record_step_read_observation(
            call_id,
            ReadObservation {
                path: fixture.path().join("a.rs"),
                version: format!("v-{i}"),
                start_line: 1,
                end_line: 80 + i as u64,
            },
        );
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, None),
            StepObservation::Continue
        );
    }
}

#[test]
fn high_context_nudge_counts_confirmed_readonly_mcp_calls() {
    use crate::mcp::{McpToolEntry, McpToolSnapshot};

    let fixture = Fixture::new("high-ctx-readonly-mcp");
    let mut ctx = context(fixture.path());
    ctx.subagent_depth = 0;
    ctx.request.purpose = crate::chat::events::RequestPurpose::Chat;
    ctx.items_mut()
        .push(ModelItem::AssistantText("x".repeat(220_000)));
    let snap = McpToolSnapshot::for_test(vec![McpToolEntry {
        server: "codegraph".into(),
        raw_name: "codegraph_explore".into(),
        qualified: "mcp__codegraph__codegraph_explore".into(),
        description: "explore".into(),
        parameters: serde_json::json!({"type": "object"}),
        read_only_hint: true,
        destructive_hint: false,
    }]);

    let mut detector = DoomLoopDetector::new();
    let initial_len = ctx.items().len();
    for i in 0..6 {
        let call = if i == 2 || i == 4 {
            ReadyToolCall {
                call_id: format!("m-{i}"),
                name: "mcp_call".into(),
                arguments_json: format!(
                    r#"{{"tool":"codegraph:codegraph_explore","arguments":{{"query":"sym_{i}"}}}}"#
                ),
                ordinal: 0,
                provider_metadata_json: None,
            }
        } else {
            ReadyToolCall {
                call_id: format!("s-{i}"),
                name: "search".into(),
                arguments_json: format!(r#"{{"pattern":"needle_{i}"}}"#),
                ordinal: 0,
                provider_metadata_json: None,
            }
        };
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, Some(&snap)),
            StepObservation::Continue
        );
    }
    assert_eq!(
        ctx.items().len(),
        initial_len + 1,
        "confirmed read-only MCP calls must not reset the 6-step single-probe streak"
    );
    let last_text = match ctx.items().last() {
        Some(ModelItem::UserText(t)) => t.as_str(),
        other => panic!("expected efficiency nudge, got {other:?}"),
    };
    assert!(
        last_text.contains("High-context efficiency note"),
        "{last_text}"
    );
}

#[test]
fn failed_edit_does_not_reset_repeated_read_window_and_dotdot_paths_normalize() {
    let fixture = Fixture::new("failed-edit-and-dotdot");
    let mut ctx = context(fixture.path());
    ctx.subagent_depth = 0;
    ctx.work_mode = crate::chat::work_mode::WorkMode::Build;
    ctx.request.purpose = crate::chat::events::RequestPurpose::Chat;
    ctx.items_mut()
        .push(ModelItem::AssistantText("x".repeat(220_000)));

    let mut detector = DoomLoopDetector::new();
    // 先读 6 次不同区间建立基线（前 6 条不重复）。
    for i in 0..6 {
        let call_id = format!("base-{i}");
        let call = ReadyToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            arguments_json: format!(
                r#"{{"path":"src/a.rs","offset":{},"limit":20}}"#,
                i * 25 + 1
            ),
            ordinal: 0,
            provider_metadata_json: None,
        };
        ctx.record_step_read_observation(
            call_id,
            ReadObservation {
                path: fixture.path().join("src/a.rs"),
                version: "v1".into(),
                start_line: (i * 25 + 1) as u64,
                end_line: (i * 25 + 20) as u64,
            },
        );
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, None),
            StepObservation::Continue
        );
    }

    // 中间穿插一次失败的 `edit`：工作状态未变，不得重置重复读取窗口。
    let failed_edit = ReadyToolCall {
        call_id: "edit-fail".into(),
        name: "edit".into(),
        arguments_json: r#"{"path":"src/a.rs","old_string":"x","new_string":"y"}"#.into(),
        ordinal: 0,
        provider_metadata_json: None,
    };
    ctx.record_step_failed_call("edit-fail".into());
    assert_eq!(
        detector.observe_step(&[failed_edit], &mut ctx, None),
        StepObservation::Continue
    );

    // 用带 `..` 的词法路径重复读取已有区间 6 次，应仍命中 6/12 警告。
    let before = ctx.items().len();
    for i in 0..6 {
        let call_id = format!("rep-{i}");
        let call = ReadyToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            arguments_json: format!(
                r#"{{"path":"src/../src/a.rs","offset":{},"limit":20}}"#,
                i * 25 + 1
            ),
            ordinal: 0,
            provider_metadata_json: None,
        };
        ctx.record_step_read_observation(
            call_id,
            ReadObservation {
                path: fixture.path().join("src/../src/a.rs"),
                version: "v1".into(),
                start_line: (i * 25 + 1) as u64,
                end_line: (i * 25 + 20) as u64,
            },
        );
        assert_eq!(
            detector.observe_step(&[call], &mut ctx, None),
            StepObservation::Continue
        );
    }
    assert!(
        ctx.items().len() > before,
        "failed edit must not clear window and `..` path must match prior reads"
    );
    let warn = ctx
        .items()
        .iter()
        .skip(before)
        .filter_map(|it| match it {
            ModelItem::UserText(t) => Some(t.as_str()),
            _ => None,
        })
        .find(|t| t.contains("substantially overlap earlier reads"))
        .expect("expected repeated-read warning");
    assert!(warn.contains("(most repeated: a.rs)"), "{warn}");
}

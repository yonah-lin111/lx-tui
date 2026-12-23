//! 限额、取消与单步 usage 的编排测试（与 `tests.rs` 共用同一套可控 host/executor）。

use super::*;
use crate::chat::events::RequestPurpose;

/// 步数不设上限：越过旧的 24 步硬上限后仍能正常收尾（对齐 codex）。
#[tokio::test]
async fn steps_are_not_capped_at_the_old_limit() {
    let fixture = Fixture::new("many-steps");
    let mut steps: Vec<Vec<ChatDelta>> = (0..30)
        .map(|index| {
            let read_args = format!(r#"{{"path":".","offset":{},"limit":1}}"#, index + 1);
            tool_calls(
                &[(format!("c{index}").as_str(), "read", &read_args, 0)],
                None,
            )
        })
        .collect();
    steps.push(final_response("done", None));
    let script = Script::new(steps, StopReason::Complete);
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(script.request_count(), 31);
}

/// 多步工具循环只保留**最后一次**响应的 usage；未知保持 None（不写 0 冒充真实值）。
#[tokio::test]
async fn usage_keeps_last_step_only_and_merges_split_frames() {
    let fixture = Fixture::new("usage");
    let read_args = r#"{"path":"."}"#.to_string();
    // 第二步在同一次响应内分帧上报：先 input、再 output，必须合并成一个快照。
    let split_final = vec![
        ChatDelta::Part(PartDelta {
            kind: PartKind::Text,
            text: "done".into(),
            metadata: None,
        }),
        ChatDelta::Usage(Usage {
            input: Some(5),
            ..Default::default()
        }),
        ChatDelta::Usage(Usage {
            output: Some(7),
            ..Default::default()
        }),
        ChatDelta::ResponseFinished {
            stop: ModelStepStop::Final,
        },
    ];
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "read", &read_args, 0)], Some((10, 2))),
            split_final,
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(summary.usage.input, Some(5), "只取最后一步的 input");
    assert_eq!(summary.usage.output, Some(7), "分帧 output 已合并");
    assert_eq!(summary.usage.cache_read, None, "未知保持 None");
}

/// 最后一步在产出 usage 前结束：保留上一步已完成的单步 usage，不写成 0。
#[tokio::test]
async fn usage_keeps_previous_step_when_last_step_reports_nothing() {
    let fixture = Fixture::new("usage-preserve");
    let read_args = r#"{"path":"."}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "read", &read_args, 0)], Some((10, 2))),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(summary.usage.input, Some(10));
    assert_eq!(summary.usage.output, Some(2));
}

/// usage 全部未知时整轮仍为 None（不写 0）。
#[tokio::test]
async fn usage_stays_none_when_provider_reports_nothing() {
    let fixture = Fixture::new("usage-none");
    let script = Script::new(vec![final_response("hi", None)], StopReason::Complete);
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.usage, Usage::default());
}

/// 取消：已执行的调用记录真实结果，未开始的调用不执行，且不再采样。
#[tokio::test]
async fn cancel_between_calls_settles_started_one_and_skips_the_rest() {
    let fixture = Fixture::new("cancel");
    let write_args = r#"{"path":"first.txt","content":"a"}"#.to_string();
    let read_args = r#"{"path":"first.txt"}"#.to_string();
    let script = Script::new(
        vec![tool_calls(
            &[
                ("c1", "write", &write_args, 0),
                ("c2", "read", &read_args, 1),
            ],
            None,
        )],
        StopReason::Complete,
    );
    let (cancel_sender, cancel) = watch::channel(false);
    let executor = RecordingExecutor::cancelling(cancel_sender);
    let executed = executor.executed.clone();
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        cancel,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    assert_eq!(
        executed.lock().expect("lock").as_slice(),
        &["c1".to_string()],
        "第二个调用从未执行"
    );
    // 已开始的那个必须有真实结果（不是谎报取消）；未开始的记为 cancelled 记录。
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c1".into()),
            HostTrace::Finish("c1".into(), false),
            HostTrace::Begin("c2".into()),
            HostTrace::Finish("c2".into(), true),
        ],
        "已执行的记录真实结果，未执行的结算为 cancelled"
    );
    assert_eq!(fixture.read("first.txt"), "a");
    assert_eq!(script.request_count(), 1, "取消后不再采样");
}

/// 取消发生在 begin ack 之后、执行之前：结算为 cancelled 且不执行为文件 IO。
#[tokio::test]
async fn cancel_after_begin_ack_settles_cancelled_without_execution() {
    let fixture = Fixture::new("cancel-after-ack");
    let write_args = r#"{"path":"never.txt","content":"x"}"#.to_string();
    let script = Script::new(
        vec![tool_calls(&[("c1", "write", &write_args, 0)], None)],
        StopReason::Complete,
    );
    // host 在回执 ticket 的同时发出取消：loop 必须走 cancelled 分支。
    #[derive(Clone)]
    struct CancellingHost {
        cancel: watch::Sender<bool>,
        trace: Arc<Mutex<Vec<String>>>,
    }
    impl AgentHost for CancellingHost {
        fn send(&mut self, request: AgentHostRequest) {
            match request {
                AgentHostRequest::ApproveSandbox { reply, .. } => {
                    let _ = reply.send(Err(HostError::Failed {
                        code: "approval not scripted".into(),
                    }));
                }
                AgentHostRequest::UserShellUpdates { reply }
                | AgentHostRequest::RuntimeStateUpdates { reply } => {
                    let _ = reply.send(Vec::new());
                }
                AgentHostRequest::Subagent { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::SteerInputs { reply, .. } => {
                    let _ = reply.send(Ok(Vec::new()));
                }
                AgentHostRequest::HasPendingSteers { reply } => {
                    let _ = reply.send(false);
                }
                AgentHostRequest::BeginTool { call, reply } => {
                    self.trace
                        .lock()
                        .expect("lock")
                        .push(format!("begin:{}", call.call_id));
                    let ticket = ToolCallTicket {
                        session_id: "s".into(),
                        message_id: "m".into(),
                        call_id: call.call_id,
                        position: 0,
                        started_at_ms: 0,
                    };
                    let _ = self.cancel.send(true);
                    let _ = reply.send(Ok(ticket));
                }
                AgentHostRequest::FinishTool { ticket, reply, .. } => {
                    self.trace
                        .lock()
                        .expect("lock")
                        .push(format!("finish:{}", ticket.call_id));
                    let _ = reply.send(Ok(()));
                }
                // 本文件的脚本从不发起 ask；若发生则按取消处理，绝不悬挂。
                AgentHostRequest::AskUser { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::AskUserAsync { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::EnterPlan { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::RequestBuild { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::HybridAgent { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::ChangeDirectory { reply, .. } => {
                    let _ = reply.send(Err(HostError::Cancelled));
                }
                AgentHostRequest::RunHook { reply, .. } => {
                    let _ = reply.send(crate::chat::hooks::HookDispatchResponse::default());
                }
                AgentHostRequest::DrainAsyncHooks { reply } => {
                    let _ = reply.send(Vec::new());
                }
            }
        }
    }
    let (cancel_sender, cancel) = watch::channel(false);
    let trace = Arc::new(Mutex::new(Vec::new()));
    let host = CancellingHost {
        cancel: cancel_sender,
        trace: trace.clone(),
    };
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        cancel,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    assert!(executed.lock().expect("lock").is_empty(), "不得执行文件 IO");
    assert!(!fixture.exists("never.txt"));
    assert_eq!(
        trace.lock().expect("lock").as_slice(),
        &["begin:c1".to_string(), "finish:c1".to_string()],
        "pending 已提交的调用要结算为 cancelled"
    );
}

/// 纯文本旧路径：一次采样无工具 → Complete。
#[tokio::test]
async fn plain_text_response_completes_in_one_step() {
    let fixture = Fixture::new("plain");
    let script = Script::new(
        vec![final_response("hi", Some((3, 1)))],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(summary.usage.input, Some(3));
    assert!(host.trace().is_empty(), "无工具时没有 pending 请求");
    assert_eq!(script.request_count(), 1);
}

/// 网络失败：直接失败，不执行任何工具（即使已经回投过工具输入）。
#[tokio::test]
async fn stream_failure_fails_turn_immediately() {
    let fixture = Fixture::new("stream-fail");
    let script = Script::new(
        vec![vec![
            ChatDelta::ToolInputStarted {
                call_id: "c1".into(),
                name: "read".into(),
                ordinal: 0,
            },
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::ToolCalls,
            },
        ]],
        StopReason::Failed {
            code: "http 503".into(),
        },
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "http 503".into()
        }
    );
    assert!(executed.lock().expect("lock").is_empty());
    assert!(host.trace().is_empty());
}

/// 半截流（已吐部分正文、零工具输入）因 timeout 中断：Agent Loop 自动重试 1 次并成功收尾。
#[tokio::test]
async fn partial_stream_timeout_without_tool_input_retries_once_and_completes() {
    let fixture = Fixture::new("partial-retry-ok");
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts_for_stream = Arc::clone(&attempts);
    let stream_one = move |_request: ChatRequest, _cancel: watch::Receiver<bool>| {
        let index = attempts_for_stream.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let outcome = if index == 0 {
            StreamOutcome {
                deltas: vec![
                    ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "I will now create design.md...".into(),
                        metadata: None,
                    }),
                    ChatDelta::Usage(Usage {
                        input: Some(100),
                        output: Some(10),
                        ..Default::default()
                    }),
                    ChatDelta::Finished {
                        reason: StopReason::Failed {
                            code: "timeout".into(),
                        },
                    },
                ],
                stop: StopReason::Failed {
                    code: "timeout".into(),
                },
                metrics: Default::default(),
            }
        } else {
            let mut deltas = final_response("done", Some((100, 20)));
            deltas.push(ChatDelta::Finished {
                reason: StopReason::Complete,
            });
            StreamOutcome {
                deltas,
                stop: StopReason::Complete,
                metrics: Default::default(),
            }
        };
        std::future::ready(outcome)
    };
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        stream_one,
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(summary.usage.output, Some(20));
    assert_eq!(summary.billing.output, Some(30));
}

/// 半截流若已出现工具输入，或零输出超时，均不在 Agent Loop 层重复重试。
#[tokio::test]
async fn partial_stream_retry_skips_tool_input_and_zero_output_and_caps_budget() {
    let fixture = Fixture::new("partial-retry-gates");
    // 1. 已出现工具输入：绝不重试（1 次即失败）。
    let tool_script = Script::new(
        vec![vec![
            ChatDelta::Part(PartDelta {
                kind: PartKind::Text,
                text: "calling tool".into(),
                metadata: None,
            }),
            ChatDelta::ToolInputStarted {
                call_id: "c1".into(),
                name: "write".into(),
                ordinal: 0,
            },
        ]],
        StopReason::Failed {
            code: "timeout".into(),
        },
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        tool_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "timeout".into()
        }
    );
    assert_eq!(tool_script.request_count(), 1);

    // 2. 零输出超时：传输层已重试过，Agent Loop 不二次重试（1 次即失败）。
    let empty_script = Script::new(
        vec![vec![]],
        StopReason::Failed {
            code: "timeout".into(),
        },
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        empty_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "timeout".into()
        }
    );
    assert_eq!(empty_script.request_count(), 1);

    // 3. 连续半截流超时：只重试 1 次（总计 2 次请求）后失败。
    let repeat_script = Script::new(
        vec![vec![ChatDelta::Part(PartDelta {
            kind: PartKind::Text,
            text: "partial".into(),
            metadata: None,
        })]],
        StopReason::Failed {
            code: "timeout".into(),
        },
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        repeat_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "timeout".into()
        }
    );
    assert_eq!(repeat_script.request_count(), 2);

    // 4. 预算已耗尽时不得再触发半截流重试（1 次即失败）。
    let budget_script = Script::new(
        vec![vec![
            ChatDelta::Part(PartDelta {
                kind: PartKind::Text,
                text: "partial".into(),
                metadata: None,
            }),
            ChatDelta::Usage(Usage {
                input: Some(1000),
                output: Some(10),
                ..Default::default()
            }),
        ]],
        StopReason::Failed {
            code: "request failed: unexpected eof".into(),
        },
    );
    let summary = run_agent_turn(
        context(fixture.path()).with_token_budget(Some(1000)),
        RecordingHost::new(),
        RecordingExecutor::new(),
        budget_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: "request failed: unexpected eof".into()
        }
    );
    assert_eq!(budget_script.request_count(), 1);
}

/// 同响应两工具不会并发：执行与 ack 严格交替。
#[tokio::test]
async fn multiple_calls_in_one_response_never_overlap() {
    let fixture = Fixture::new("serial");
    let first = r#"{"path":"a.txt","content":"1"}"#.to_string();
    let second = r#"{"path":"b.txt","content":"2"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(
                &[("c1", "write", &first, 0), ("c2", "write", &second, 1)],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        executed.lock().expect("lock").as_slice(),
        &["c1".to_string(), "c2".to_string()]
    );
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c1".into()),
            HostTrace::Finish("c1".into(), false),
            HostTrace::Begin("c2".into()),
            HostTrace::Finish("c2".into(), false),
        ],
        "begin/finish 严格交替 = 串行执行"
    );
    assert_eq!(fixture.read("a.txt"), "1");
    assert_eq!(fixture.read("b.txt"), "2");
}

/// 工具级失败不终止本轮：失败结果以 is_error 回传后继续采样。
#[tokio::test]
async fn tool_level_failure_continues_the_turn() {
    let fixture = Fixture::new("tool-fail");
    let read_args = r#"{"path":"missing.txt"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "read", &read_args, 0)], None),
            final_response("cannot read", None),
        ],
        StopReason::Complete,
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        script.items_of(1).iter().any(|item| matches!(
            item,
            ModelItem::ToolResult {
                call_id,
                is_error: true,
                ..
            } if call_id == "c1"
        )),
        "工具失败以 is_error=true 回传模型"
    );
}

/// 未知工具名由执行层返回结构化失败，但仍走完整 pending → running → 结果门槛。
#[tokio::test]
async fn unknown_tool_still_goes_through_pending_and_result_gate() {
    let fixture = Fixture::new("unknown-tool");
    let args = r#"{"x":1}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "shell", &args, 0)], None),
            final_response("no", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        host.trace().len(),
        2,
        "未知工具也是「已入库的一次调用」，必须有真实失败结果"
    );
    assert_eq!(ToolErrorCode::UnknownTool.as_str(), "unknown_tool");
}

/// 生产执行器 `FileTools` 走 `spawn_blocking` 并返回结构化结果。
#[tokio::test]
async fn file_tools_executor_writes_through_spawn_blocking() {
    let fixture = Fixture::new("spawn-blocking");
    let call = ReadyToolCall {
        call_id: "c1".into(),
        name: "write".into(),
        arguments_json: r#"{"path":"out.txt","content":"ok"}"#.into(),
        ordinal: 0,
        provider_metadata_json: None,
    };
    let result = FileTools.execute(fixture.path(), &call).await;
    assert!(!result.is_failure(), "{result:?}");
    assert_eq!(fixture.read("out.txt"), "ok");
}

/// 同一响应内工具数 > 1 时不会并发（用互斥计数器证明没有重叠区间）。
#[tokio::test]
async fn concurrent_overlap_is_impossible_by_construction() {
    let fixture = Fixture::new("exclusive");
    let args = r#"{"path":"c.txt","content":"v"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(
                &[("c1", "write", &args, 0), ("c2", "write", &args, 1)],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let fixture_path = fixture.path().to_path_buf();
    let state = Arc::new(Mutex::new((0_usize, 0_usize))); // (在途, 最大并发)
    #[derive(Clone)]
    struct OverlapExecutor {
        root: PathBuf,
        state: Arc<Mutex<(usize, usize)>>,
    }
    impl ToolExecutor for OverlapExecutor {
        async fn execute(&self, cwd: &Path, call: &ReadyToolCall) -> ToolExecutionResult {
            {
                let mut guard = self.state.lock().expect("lock");
                guard.0 += 1;
                guard.1 = guard.1.max(guard.0);
            }
            let context = ToolContext::new(cwd.to_path_buf());
            let result = tools::execute(&context, &call.name, &call.arguments_json);
            // 让出一次执行权：若实现并发，第二个调用会在此刻进入并推高最大并发。
            tokio::task::yield_now().await;
            self.state.lock().expect("lock").0 -= 1;
            let _ = &self.root;
            result
        }
    }
    let executor = OverlapExecutor {
        root: fixture_path,
        state: state.clone(),
    };
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(state.lock().expect("lock").1, 1, "最大并发必须为 1");
}

/// 子 agent 达到上下文阈值：先发一次无工具的摘要请求，再带着摘要继续。
#[tokio::test]
async fn subagent_auto_compacts_when_context_reaches_limit() {
    let fixture = Fixture::new("auto-compact");
    let read_args = r#"{"path":"."}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "read", &read_args, 0)], None),
            final_response("summary of the read", None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let mut request = ChatRequest {
        turns: Vec::new(),
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        system_prompt: Some("explorer prompt".into()),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    request
        .items
        .push(ModelItem::UserText("investigate".into()));
    let context = ModelContext::new(request, fixture.path()).with_context_limit(Some(1));
    let summary = run_agent_turn(
        context,
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(script.request_count(), 3, "工具步 + 摘要 + 收尾");
    let purposes: Vec<RequestPurpose> = script
        .requests
        .lock()
        .expect("lock")
        .iter()
        .map(|request| request.purpose)
        .collect();
    assert_eq!(
        purposes,
        vec![
            RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
            RequestPurpose::CompactSummary,
            RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        ]
    );
    let prompts = script.system_prompts();
    assert!(
        !prompts[2]
            .as_deref()
            .unwrap_or_default()
            .contains("<compact_summary>"),
        "压缩不得改写系统前缀：{prompts:?}"
    );
    let requests = script.requests.lock().expect("lock");
    assert!(
        matches!(
            requests[2].items.first(),
            Some(ModelItem::UserText(text)) if text.contains("<compact_summary>")
        ),
        "摘要必须作为历史首项回放：{:?}",
        requests[2].items
    );
}

/// 多轮子 agent 在第 2 轮触发自动压缩时，必须保留第 2 轮（当前轮）的用户消息，不得退回第 1 轮。
#[tokio::test]
async fn p0_multi_turn_subagent_auto_compact_preserves_current_turn_user_prompt() {
    let fixture = Fixture::new("auto-compact-multiturn");
    let read_args = r#"{"path":"."}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("c1", "read", &read_args, 0)], None),
            final_response("summary of turn 1 and read", None),
            final_response("turn 2 answer", None),
        ],
        StopReason::Complete,
    );
    let mut request = ChatRequest {
        turns: Vec::new(),
        items: vec![
            ModelItem::UserText("OLD_TURN_1_TASK".into()),
            ModelItem::AssistantText("turn 1 report".into()),
            ModelItem::UserText("CURRENT_TURN_2_FOLLOW_UP".into()),
        ],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        system_prompt: Some("explorer".into()),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    request.turns.push(crate::chat::events::ChatTurn {
        role: "user".into(),
        text: "CURRENT_TURN_2_FOLLOW_UP".into(),
        reasoning_metadata: None,
    });
    let ctx = ModelContext::new(request, fixture.path()).with_context_limit(Some(20));
    let summary = run_agent_turn(
        ctx,
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let requests = script.requests.lock().expect("lock");
    assert_eq!(requests.len(), 3);
    assert!(
        requests[2].items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text) if text == "CURRENT_TURN_2_FOLLOW_UP"
        )),
        "压缩后必须保留当前轮 send_input 的用户任务：{:?}",
        requests[2].items
    );
    assert!(
        matches!(
            requests[2].items.first(),
            Some(ModelItem::UserText(text)) if text.contains("<compact_summary>")
        ),
        "摘要必须作为历史首项：{:?}",
        requests[2].items
    );
}

/// 脚本化 stream 必须在超时内完成（防止测试悬挂）。
#[tokio::test]
async fn scripted_turn_returns_within_timeout() {
    let fixture = Fixture::new("timeout");
    let script = Script::new(vec![final_response("x", None)], StopReason::Complete);
    let summary = tokio::time::timeout(
        Duration::from_secs(5),
        run_agent_turn(
            context(fixture.path()),
            RecordingHost::new(),
            RecordingExecutor::new(),
            script.stream_one(),
            no_cancel(),
        ),
    )
    .await
    .expect("turn completes");
    assert_eq!(summary.outcome, TurnOutcome::Complete);
}

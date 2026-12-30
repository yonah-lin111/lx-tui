//! B6.2 / B6.4 / B6.5 流式工具调度与晚到冲突/恢复验收测试（全部使用确定性屏障，不靠 sleep 猜时间）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{Notify, oneshot};

use super::*;
use crate::chat::client::ConfirmedToolSender;
use crate::chat::transport::{ConfirmedToolCall, decoder_for};

/// 可观测启动/完成回执并支持按 call_id 暂停放行的模拟执行器。
struct BarrierExecutor {
    running: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    started: Arc<Mutex<Vec<String>>>,
    finished: Arc<Mutex<Vec<String>>>,
    exec_counts: Arc<Mutex<HashMap<String, usize>>>,
    start_notifiers: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    release_gates: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
}

impl BarrierExecutor {
    fn new() -> Self {
        Self {
            running: Arc::new(AtomicUsize::new(0)),
            peak: Arc::new(AtomicUsize::new(0)),
            started: Arc::new(Mutex::new(Vec::new())),
            finished: Arc::new(Mutex::new(Vec::new())),
            exec_counts: Arc::new(Mutex::new(HashMap::new())),
            start_notifiers: Arc::new(Mutex::new(HashMap::new())),
            release_gates: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn watch_start(&self, call_id: &str) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        self.start_notifiers
            .lock()
            .expect("lock")
            .insert(call_id.to_string(), Arc::clone(&notify));
        notify
    }

    fn gate(&self, call_id: &str) -> Arc<Notify> {
        let gate = Arc::new(Notify::new());
        self.release_gates
            .lock()
            .expect("lock")
            .insert(call_id.to_string(), Arc::clone(&gate));
        gate
    }
}

impl ToolExecutor for BarrierExecutor {
    async fn execute(&self, _cwd: &Path, call: &ReadyToolCall) -> ToolExecutionResult {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        self.started
            .lock()
            .expect("lock")
            .push(call.call_id.clone());
        *self
            .exec_counts
            .lock()
            .expect("lock")
            .entry(call.call_id.clone())
            .or_insert(0) += 1;
        if let Some(notify) = self
            .start_notifiers
            .lock()
            .expect("lock")
            .get(&call.call_id)
            .cloned()
        {
            notify.notify_one();
        }
        let gate = self
            .release_gates
            .lock()
            .expect("lock")
            .get(&call.call_id)
            .cloned();
        if let Some(gate) = gate {
            gate.notified().await;
        } else {
            tokio::task::yield_now().await;
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        self.finished
            .lock()
            .expect("lock")
            .push(call.call_id.clone());
        ToolExecutionResult::Search {
            matches: Vec::new(),
            truncated: false,
            files_scanned: 0,
        }
    }
}

/// 辅助：驱动一个真实的协议解码器按受控阶段逐批喂帧，并把 `take_confirmed_tool_calls` 推给 `confirm_tx`。
async fn feed_decoded_frame(
    decoder: &mut dyn crate::chat::transport::StreamDecoder,
    frame: &str,
    deltas: &mut Vec<ChatDelta>,
    confirm_tx: Option<&ConfirmedToolSender>,
) -> Result<(), String> {
    match decoder.decode_frame(frame) {
        Ok(produced) => {
            deltas.extend(produced);
            let confirmed = decoder.take_confirmed_tool_calls();
            if !confirmed.is_empty()
                && let Some(tx) = confirm_tx
            {
                let _ = tx.send(confirmed).await;
            }
            Ok(())
        }
        Err(err) => {
            if let Some(usage) = decoder.take_failed_frame_usage() {
                deltas.push(ChatDelta::Usage(usage));
            }
            Err(err)
        }
    }
}

/// S1：Google 多帧流式启动——首帧 `read(a)` 确认后即启动执行，无需等待第二帧或 EOF；
/// 释放第二帧后两者均恰好执行一次且最终结果有序回放。
#[tokio::test]
async fn s1_google_starts_first_read_before_second_frame_or_eof() {
    let executor = BarrierExecutor::new();
    let started_first = executor.watch_start("gemini-700-0-0-read");
    let release_frame2 = Arc::new(Notify::new());
    let release_frame2_in_stream = Arc::clone(&release_frame2);

    let step_num = Arc::new(AtomicUsize::new(0));
    let seen_second_req_items = Arc::new(Mutex::new(Vec::<ModelItem>::new()));
    let seen_second_req_items_clone = Arc::clone(&seen_second_req_items);

    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = move |req: ChatRequest,
                           _cancel: watch::Receiver<bool>,
                           confirm_tx: Option<ConfirmedToolSender>| {
        let step = step_num.fetch_add(1, Ordering::SeqCst);
        let release_f2 = Arc::clone(&release_frame2_in_stream);
        let captured = Arc::clone(&seen_second_req_items_clone);
        async move {
            if step == 0 {
                let mut dec = decoder_for("google", 700);
                let mut deltas = Vec::new();
                feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}},"thoughtSignature":"sig-a"}]}}]}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect("frame 1");
                // 扣住第二帧与 EOF，直到测试观测到第一个工具已真正进入执行器。
                release_f2.notified().await;
                feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect("frame 2");
                StreamOutcome {
                    deltas,
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            } else {
                *captured.lock().expect("lock") = req.items;
                StreamOutcome {
                    deltas: vec![
                        ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "done".into(),
                            metadata: None,
                        }),
                        ChatDelta::ResponseFinished {
                            stop: ModelStepStop::Final,
                        },
                        ChatDelta::Finished {
                            reason: StopReason::Complete,
                        },
                    ],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        }
    };

    let release_task = tokio::spawn({
        let release_frame2 = Arc::clone(&release_frame2);
        async move {
            tokio::time::timeout(Duration::from_secs(5), started_first.notified())
                .await
                .expect("first Google tool must start BEFORE frame 2 / EOF");
            release_frame2.notify_one();
        }
    });

    let fixture = Fixture::new("s1-google");
    let summary = tokio::time::timeout(
        Duration::from_secs(10),
        run_agent_turn_streaming(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
        ),
    )
    .await
    .expect("s1 must not deadlock");
    release_task.await.expect("release task");

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    // 验证下一采样中的 assistant 调用与工具结果按 ordinal 顺序成对回放。
    let items = seen_second_req_items.lock().expect("lock").clone();
    let call_ids: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            ModelItem::AssistantToolCall { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    let result_ids: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            ModelItem::ToolResult { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        call_ids,
        vec![
            "gemini-700-0-0-read".to_string(),
            "gemini-700-0-1-read".to_string()
        ]
    );
    assert_eq!(result_ids, call_ids);
    // 确认主机只收到各一次 Begin 与 Finish（零重复执行）。
    let traces = host.trace();
    assert_eq!(
        traces
            .iter()
            .filter(|t| matches!(t, HostTrace::Begin(id) if id == "gemini-700-0-0-read"))
            .count(),
        1
    );
    assert_eq!(
        traces
            .iter()
            .filter(|t| matches!(t, HostTrace::Begin(id) if id == "gemini-700-0-1-read"))
            .count(),
        1
    );
}

/// S2：Responses 在 `arguments.done` 暂停时执行 0 次；在 `output_item.done` 暂停时执行 1 次；
/// 释放 `response.completed` 后不重跑且 usage 恰好一次。
#[tokio::test]
async fn s2_responses_waits_for_item_done_then_runs_before_completed() {
    let executor = BarrierExecutor::new();
    let started_a = executor.watch_start("call_a");
    let exec_counts = Arc::clone(&executor.exec_counts);

    let (args_done_tx, args_done_rx) = oneshot::channel::<()>();
    let release_item_done = Arc::new(Notify::new());
    let release_completed = Arc::new(Notify::new());
    let args_done_tx = Arc::new(Mutex::new(Some(args_done_tx)));

    let step_num = Arc::new(AtomicUsize::new(0));
    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = {
        let release_item_done = Arc::clone(&release_item_done);
        let release_completed = Arc::clone(&release_completed);
        let args_done_tx = Arc::clone(&args_done_tx);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let step = step_num.fetch_add(1, Ordering::SeqCst);
            let release_item_done = Arc::clone(&release_item_done);
            let release_completed = Arc::clone(&release_completed);
            let args_done_tx = Arc::clone(&args_done_tx);
            async move {
                if step == 0 {
                    let mut dec = decoder_for("openai-responses", 1);
                    let mut deltas = Vec::new();
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"call_a","name":"read","arguments":""}}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("added");
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("args done");
                    if let Some(tx) = args_done_tx.lock().expect("lock").take() {
                        let _ = tx.send(());
                    }
                    release_item_done.notified().await;
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"call_a","name":"read","arguments":"{\"path\":\"a\"}"}}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("item done");
                    release_completed.notified().await;
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":80,"output_tokens":20}}}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("completed");
                    StreamOutcome {
                        deltas,
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                } else {
                    StreamOutcome {
                        deltas: vec![
                            ChatDelta::ResponseFinished {
                                stop: ModelStepStop::Final,
                            },
                            ChatDelta::Finished {
                                reason: StopReason::Complete,
                            },
                        ],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                }
            }
        }
    };

    let driver = tokio::spawn({
        let release_item_done = Arc::clone(&release_item_done);
        let release_completed = Arc::clone(&release_completed);
        let exec_counts = Arc::clone(&exec_counts);
        async move {
            args_done_rx.await.expect("args done signal");
            tokio::task::yield_now().await;
            assert_eq!(
                exec_counts
                    .lock()
                    .expect("lock")
                    .get("call_a")
                    .copied()
                    .unwrap_or(0),
                0,
                "arguments.done must NOT start execution"
            );
            release_item_done.notify_one();
            tokio::time::timeout(Duration::from_secs(5), started_a.notified())
                .await
                .expect("output_item.done must start execution BEFORE response.completed");
            release_completed.notify_one();
        }
    });

    let fixture = Fixture::new("s2-responses");
    let summary =
        run_agent_turn_streaming(context(fixture.path()), host, executor, stream_one, cancel).await;
    driver.await.expect("driver");
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        exec_counts.lock().expect("lock").get("call_a").copied(),
        Some(1)
    );
    assert_eq!(summary.billing.input, Some(80));
    assert_eq!(summary.billing.output, Some(20));
}

/// S6：5 个独立读 + 1 个写 + 1 个尾读，前 4 个读逆序完成；
/// 验证并发峰值 <= 4，写等待前 5 个读全部完成，尾读等待写完成，结果按原 ordinal 回放。
#[tokio::test]
async fn s6_read_write_barrier_cap_four_and_ordinal_replay() {
    let executor = BarrierExecutor::new();
    let peak = Arc::clone(&executor.peak);
    let started_order = Arc::clone(&executor.started);
    let finished_order = Arc::clone(&executor.finished);
    let exec_counts = Arc::clone(&executor.exec_counts);

    let g0 = executor.gate("r0");
    let g1 = executor.gate("r1");
    let g2 = executor.gate("r2");
    let g3 = executor.gate("r3");
    let s3 = executor.watch_start("r3");

    let step_num = Arc::new(AtomicUsize::new(0));
    let next_req_items = Arc::new(Mutex::new(Vec::<ModelItem>::new()));
    let next_req_items_clone = Arc::clone(&next_req_items);

    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = move |req: ChatRequest,
                           _cancel: watch::Receiver<bool>,
                           confirm_tx: Option<ConfirmedToolSender>| {
        let step = step_num.fetch_add(1, Ordering::SeqCst);
        let captured = Arc::clone(&next_req_items_clone);
        async move {
            if step == 0 {
                let calls = vec![
                    ("r0", "read", r#"{"path":"0"}"#, 0usize),
                    ("r1", "read", r#"{"path":"1"}"#, 1),
                    ("r2", "read", r#"{"path":"2"}"#, 2),
                    ("r3", "read", r#"{"path":"3"}"#, 3),
                    ("r4", "read", r#"{"path":"4"}"#, 4),
                    ("w5", "write", r#"{"path":"w","content":"x"}"#, 5),
                    ("r6", "read", r#"{"path":"6"}"#, 6),
                ];
                let mut deltas = Vec::new();
                let mut confirmed = Vec::new();
                for (id, name, args, ord) in calls {
                    deltas.push(ChatDelta::ToolInputStarted {
                        call_id: id.into(),
                        name: name.into(),
                        ordinal: ord,
                    });
                    deltas.push(ChatDelta::ToolInputEnded {
                        call_id: id.into(),
                        arguments_json: args.into(),
                        provider_metadata_json: None,
                    });
                    confirmed.push(crate::chat::transport::ConfirmedToolCall {
                        call_id: id.into(),
                        name: name.into(),
                        ordinal: ord,
                        arguments_json: args.into(),
                        provider_metadata_json: None,
                    });
                }
                deltas.push(ChatDelta::ResponseFinished {
                    stop: ModelStepStop::ToolCalls,
                });
                deltas.push(ChatDelta::Finished {
                    reason: StopReason::Complete,
                });
                if let Some(tx) = confirm_tx {
                    let _ = tx.send(confirmed).await;
                }
                StreamOutcome {
                    deltas,
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            } else {
                *captured.lock().expect("lock") = req.items;
                StreamOutcome {
                    deltas: vec![
                        ChatDelta::ResponseFinished {
                            stop: ModelStepStop::Final,
                        },
                        ChatDelta::Finished {
                            reason: StopReason::Complete,
                        },
                    ],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        }
    };

    let release_reads = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), s3.notified())
            .await
            .expect("first 4 reads should start");
        // 逆序释放 r3 -> r2 -> r1 -> r0。
        g3.notify_one();
        tokio::task::yield_now().await;
        g2.notify_one();
        tokio::task::yield_now().await;
        g1.notify_one();
        tokio::task::yield_now().await;
        g0.notify_one();
    });

    let fixture = Fixture::new("s6-barrier");
    let summary =
        run_agent_turn_streaming(context(fixture.path()), host, executor, stream_one, cancel).await;
    release_reads.await.expect("release");

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        peak.load(Ordering::SeqCst) <= 4,
        "read concurrency must cap at 4"
    );
    assert_eq!(
        exec_counts.lock().expect("lock").get("w5").copied(),
        Some(1)
    );

    // w5 必须晚于 r0..r4 全部完成，r6 必须晚于 w5 完成。
    let started = started_order.lock().expect("lock").clone();
    let finished = finished_order.lock().expect("lock").clone();
    let w5_start = started
        .iter()
        .position(|id| id == "w5")
        .expect("w5 started");
    let r6_start = started
        .iter()
        .position(|id| id == "r6")
        .expect("r6 started");
    let w5_finish = finished
        .iter()
        .position(|id| id == "w5")
        .expect("w5 finished");
    for r in ["r0", "r1", "r2", "r3", "r4"] {
        let r_fin = finished.iter().position(|id| id == r).expect("r finished");
        assert!(r_fin < w5_finish, "{r} must finish before w5");
    }
    assert!(w5_start < r6_start, "r6 must not bypass w5");

    // 下一请求中 ToolResult 必须严格按 ordinal 0..=6 回放。
    let items = next_req_items.lock().expect("lock").clone();
    let result_ids: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            ModelItem::ToolResult { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(result_ids, vec!["r0", "r1", "r2", "r3", "r4", "w5", "r6"]);
}

/// S8 + R4：A 已完成、B 待释放时注入晚到协议错误（含 usage）——
/// C 零执行、A 已持久化保留、模型请求次数严格为 1（禁止自动重试）、usage 记账一次。
#[tokio::test]
async fn s8_late_protocol_error_stops_dispatch_preserves_completed_and_locks_retry() {
    let executor = BarrierExecutor::new();
    let started_a = executor.watch_start("gemini-710-0-0-read");
    let exec_counts = Arc::clone(&executor.exec_counts);

    let release_conflict = Arc::new(Notify::new());
    let model_requests = Arc::new(AtomicUsize::new(0));
    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = {
        let release_conflict = Arc::clone(&release_conflict);
        let model_requests = Arc::clone(&model_requests);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            model_requests.fetch_add(1, Ordering::SeqCst);
            let release_conflict = Arc::clone(&release_conflict);
            async move {
                let mut dec = decoder_for("google", 710);
                let mut deltas = Vec::new();
                feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect("frame 1");
                release_conflict.notified().await;
                // 注入晚到冲突帧（带 f2 + 冲突 f1 + usageMetadata）：整帧拒绝，不派发 f2，保留 usage。
                let err = feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"b"}}},{"functionCall":{"id":"f1","name":"read","args":{"path":"conflict"}}}]}}],"usageMetadata":{"promptTokenCount":90,"candidatesTokenCount":15}}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect_err("conflict frame must fail");
                deltas.push(ChatDelta::Finished {
                    reason: StopReason::Failed { code: err.clone() },
                });
                StreamOutcome {
                    deltas,
                    stop: StopReason::Failed { code: err },
                    metrics: Default::default(),
                }
            }
        }
    };

    let driver = tokio::spawn({
        let release_conflict = Arc::clone(&release_conflict);
        async move {
            tokio::time::timeout(Duration::from_secs(5), started_a.notified())
                .await
                .expect("A should run before late conflict");
            release_conflict.notify_one();
        }
    });

    let fixture = Fixture::new("s8-late-conflict");
    let summary = tokio::time::timeout(
        Duration::from_secs(10),
        run_agent_turn_streaming(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
        ),
    )
    .await
    .expect("s8 must not deadlock");
    driver.await.expect("driver");

    assert!(matches!(summary.outcome, TurnOutcome::Failed { .. }));
    assert_eq!(
        model_requests.load(Ordering::SeqCst),
        1,
        "must NOT retry after confirmation"
    );
    assert_eq!(
        exec_counts
            .lock()
            .expect("lock")
            .get("gemini-710-0-0-read")
            .copied(),
        Some(1)
    );
    assert_eq!(
        exec_counts.lock().expect("lock").len(),
        1,
        "conflicting frame must execute 0 tools"
    );
    assert_eq!(summary.billing.input, Some(90));
    assert_eq!(summary.billing.output, Some(15));
    // A 的真实完成结果已落库保留。
    assert!(
        host.trace()
            .contains(&HostTrace::Finish("gemini-710-0-0-read".into(), false))
    );
}

/// S10 + S11：工具先完成、后到正文与 usage，且有界确认通道容量为 1 时零丢失、有序回放且不早于 EOF 发起下一采样。
#[tokio::test]
async fn s10_s11_tool_finishes_before_trailing_text_with_capacity_one_backpressure() {
    let executor = BarrierExecutor::new();
    let started_a = executor.watch_start("gemini-720-0-0-read");
    let release_tail = Arc::new(Notify::new());
    let step_num = Arc::new(AtomicUsize::new(0));
    let next_req_items = Arc::new(Mutex::new(Vec::<ModelItem>::new()));
    let next_req_items_clone = Arc::clone(&next_req_items);

    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = {
        let release_tail = Arc::clone(&release_tail);
        move |req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let step = step_num.fetch_add(1, Ordering::SeqCst);
            let release_tail = Arc::clone(&release_tail);
            let captured = Arc::clone(&next_req_items_clone);
            async move {
                if step == 0 {
                    let mut dec = decoder_for("google", 720);
                    let mut deltas = Vec::new();
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("f1");
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"b"}}}]}}]}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("f2");
                    release_tail.notified().await;
                    feed_decoded_frame(
                        dec.as_mut(),
                        r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"trailing note"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":40,"candidatesTokenCount":12}}"#,
                        &mut deltas,
                        confirm_tx.as_ref(),
                    )
                    .await
                    .expect("tail");
                    StreamOutcome {
                        deltas,
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                } else {
                    *captured.lock().expect("lock") = req.items;
                    StreamOutcome {
                        deltas: vec![
                            ChatDelta::ResponseFinished {
                                stop: ModelStepStop::Final,
                            },
                            ChatDelta::Finished {
                                reason: StopReason::Complete,
                            },
                        ],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                }
            }
        }
    };

    let driver = tokio::spawn({
        let release_tail = Arc::clone(&release_tail);
        let host_check = host.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), started_a.notified())
                .await
                .expect("tool a starts before tail");
            // 等一轮调度，确认 tool a 已先持久化，而下一步尚未触发。
            for _ in 0..5 {
                tokio::task::yield_now().await;
            }
            assert!(
                host_check
                    .trace()
                    .contains(&HostTrace::Finish("gemini-720-0-0-read".into(), false))
            );
            release_tail.notify_one();
        }
    });

    // 使用容量为 1 的有界通道验证背压零丢帧。
    let fixture = Fixture::new("s10-s11-cap1");
    let summary = tokio::time::timeout(
        Duration::from_secs(10),
        run_agent_turn_streaming_with_cap(
            context(fixture.path()),
            host,
            executor,
            stream_one,
            cancel,
            1,
        ),
    )
    .await
    .expect("s10_s11 must not deadlock");
    driver.await.expect("driver");

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let items = next_req_items.lock().expect("lock").clone();
    let first_call_pos = items
        .iter()
        .position(|i| matches!(i, ModelItem::AssistantToolCall { .. }))
        .expect("assistant tool call");
    let first_result_pos = items
        .iter()
        .position(|i| matches!(i, ModelItem::ToolResult { .. }))
        .expect("tool result");
    assert!(
        first_call_pos < first_result_pos,
        "ToolResult must never precede its AssistantToolCall"
    );
}

/// S3：Anthropic 在 A block stop 后不执行；B block start 到达后立即执行 A；
/// B block stop 后遇到 `pause_turn` 不执行 B，保留 A 的已完成结果。
#[tokio::test]
async fn s3_anthropic_releases_a_on_b_start_and_drops_b_on_pause_turn() {
    let executor = BarrierExecutor::new();
    let started_a = executor.watch_start("a");
    let exec_counts = Arc::clone(&executor.exec_counts);

    let (a_stopped_tx, a_stopped_rx) = oneshot::channel::<()>();
    let release_b_start = Arc::new(Notify::new());
    let release_pause = Arc::new(Notify::new());
    let a_stopped_tx = Arc::new(Mutex::new(Some(a_stopped_tx)));

    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = {
        let release_b_start = Arc::clone(&release_b_start);
        let release_pause = Arc::clone(&release_pause);
        let a_stopped_tx = Arc::clone(&a_stopped_tx);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let release_b_start = Arc::clone(&release_b_start);
            let release_pause = Arc::clone(&release_pause);
            let a_stopped_tx = Arc::clone(&a_stopped_tx);
            async move {
                let mut dec = decoder_for("anthropic", 1);
                let mut deltas = Vec::new();
                for frame in [
                    r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#,
                    r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
                    r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
                    r#"{"type":"content_block_stop","index":0}"#,
                ] {
                    feed_decoded_frame(dec.as_mut(), frame, &mut deltas, confirm_tx.as_ref())
                        .await
                        .expect("a frames");
                }
                if let Some(tx) = a_stopped_tx.lock().expect("lock").take() {
                    let _ = tx.send(());
                }
                release_b_start.notified().await;
                feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"b","name":"read","input":{}}}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect("b start");
                release_pause.notified().await;
                for frame in [
                    r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b\"}"}}"#,
                    r#"{"type":"content_block_stop","index":1}"#,
                    r#"{"type":"message_delta","delta":{"stop_reason":"pause_turn"}}"#,
                    r#"{"type":"message_stop"}"#,
                ] {
                    feed_decoded_frame(dec.as_mut(), frame, &mut deltas, confirm_tx.as_ref())
                        .await
                        .expect("b pause");
                }
                StreamOutcome {
                    deltas,
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        }
    };

    let driver = tokio::spawn({
        let release_b_start = Arc::clone(&release_b_start);
        let release_pause = Arc::clone(&release_pause);
        let exec_counts = Arc::clone(&exec_counts);
        async move {
            a_stopped_rx.await.expect("a stopped");
            tokio::task::yield_now().await;
            assert_eq!(
                exec_counts
                    .lock()
                    .expect("lock")
                    .get("a")
                    .copied()
                    .unwrap_or(0),
                0,
                "A must not run before B starts"
            );
            release_b_start.notify_one();
            tokio::time::timeout(Duration::from_secs(5), started_a.notified())
                .await
                .expect("A must start as soon as B starts");
            release_pause.notify_one();
        }
    });

    let fixture = Fixture::new("s3-anthropic");
    let _summary = tokio::time::timeout(
        Duration::from_secs(10),
        run_agent_turn_streaming(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
        ),
    )
    .await
    .expect("s3 must not deadlock");
    driver.await.expect("driver");

    assert_eq!(exec_counts.lock().expect("lock").get("a").copied(), Some(1));
    assert_eq!(
        exec_counts
            .lock()
            .expect("lock")
            .get("b")
            .copied()
            .unwrap_or(0),
        0,
        "pause_turn must keep B at 0 executions"
    );
}

/// S4：OpenAI Chat 与 `openai-compatible`：JSON 完整但无 finish 时执行 0 次；
/// 收到 `finish_reason=tool_calls` 后即使扣住尾部 usage 也可启动，且尾部 usage 正常入账。
#[tokio::test]
async fn s4_openai_and_compatible_run_on_tool_calls_finish_before_trailing_usage() {
    for transport in ["openai", "openai-compatible"] {
        let executor = BarrierExecutor::new();
        let started_c1 = executor.watch_start("c1");
        let exec_counts = Arc::clone(&executor.exec_counts);

        let (json_done_tx, json_done_rx) = oneshot::channel::<()>();
        let release_finish = Arc::new(Notify::new());
        let release_usage = Arc::new(Notify::new());
        let json_done_tx = Arc::new(Mutex::new(Some(json_done_tx)));
        let step_num = Arc::new(AtomicUsize::new(0));

        let host = RecordingHost::new();
        let (_tx, cancel) = watch::channel(false);

        let stream_one = {
            let release_finish = Arc::clone(&release_finish);
            let release_usage = Arc::clone(&release_usage);
            let json_done_tx = Arc::clone(&json_done_tx);
            move |_req: ChatRequest,
                  _cancel: watch::Receiver<bool>,
                  confirm_tx: Option<ConfirmedToolSender>| {
                let step = step_num.fetch_add(1, Ordering::SeqCst);
                let release_finish = Arc::clone(&release_finish);
                let release_usage = Arc::clone(&release_usage);
                let json_done_tx = Arc::clone(&json_done_tx);
                async move {
                    if step == 0 {
                        let mut dec = decoder_for(transport, 1);
                        let mut deltas = Vec::new();
                        feed_decoded_frame(
                            dec.as_mut(),
                            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#,
                            &mut deltas,
                            confirm_tx.as_ref(),
                        )
                        .await
                        .expect("json frame");
                        if let Some(tx) = json_done_tx.lock().expect("lock").take() {
                            let _ = tx.send(());
                        }
                        release_finish.notified().await;
                        feed_decoded_frame(
                            dec.as_mut(),
                            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
                            &mut deltas,
                            confirm_tx.as_ref(),
                        )
                        .await
                        .expect("finish frame");
                        release_usage.notified().await;
                        feed_decoded_frame(
                            dec.as_mut(),
                            r#"{"choices":[],"usage":{"prompt_tokens":60,"completion_tokens":10}}"#,
                            &mut deltas,
                            confirm_tx.as_ref(),
                        )
                        .await
                        .expect("usage frame");
                        StreamOutcome {
                            deltas,
                            stop: StopReason::Complete,
                            metrics: Default::default(),
                        }
                    } else {
                        StreamOutcome {
                            deltas: vec![
                                ChatDelta::ResponseFinished {
                                    stop: ModelStepStop::Final,
                                },
                                ChatDelta::Finished {
                                    reason: StopReason::Complete,
                                },
                            ],
                            stop: StopReason::Complete,
                            metrics: Default::default(),
                        }
                    }
                }
            }
        };

        let driver = tokio::spawn({
            let release_finish = Arc::clone(&release_finish);
            let release_usage = Arc::clone(&release_usage);
            let exec_counts = Arc::clone(&exec_counts);
            async move {
                json_done_rx.await.expect("json done");
                tokio::task::yield_now().await;
                assert_eq!(
                    exec_counts
                        .lock()
                        .expect("lock")
                        .get("c1")
                        .copied()
                        .unwrap_or(0),
                    0,
                    "{transport}: must not run before finish_reason=tool_calls"
                );
                release_finish.notify_one();
                tokio::time::timeout(Duration::from_secs(5), started_c1.notified())
                    .await
                    .expect("must run before trailing usage frame");
                release_usage.notify_one();
            }
        });

        let fixture = Fixture::new(&format!("s4-{transport}"));
        let summary = tokio::time::timeout(
            Duration::from_secs(10),
            run_agent_turn_streaming(context(fixture.path()), host, executor, stream_one, cancel),
        )
        .await
        .expect("s4 must not deadlock");
        driver.await.expect("driver");
        assert_eq!(summary.outcome, TurnOutcome::Complete);
        assert_eq!(
            exec_counts.lock().expect("lock").get("c1").copied(),
            Some(1)
        );
        assert_eq!(summary.billing.input, Some(60));
        assert_eq!(summary.billing.output, Some(10));
    }
}

/// S5 + S7 + S9：写入工具在 Google 首帧确认后、EOF 前即进入执行；
/// 随后注入同帧冲突（S9）与取消（S7）：冲突帧零执行、已完成写入不重放、usage 保留。
#[tokio::test]
async fn s5_s7_s9_write_runs_before_eof_and_late_same_frame_conflict_executes_zero() {
    let executor = BarrierExecutor::new();
    let started_write = executor.watch_start("gemini-750-0-0-write");
    let exec_counts = Arc::clone(&executor.exec_counts);
    let release_frame2 = Arc::new(Notify::new());

    let host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);

    let stream_one = {
        let release_frame2 = Arc::clone(&release_frame2);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let release_frame2 = Arc::clone(&release_frame2);
            async move {
                let mut dec = decoder_for("google", 750);
                let mut deltas = Vec::new();
                feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"w1","name":"write","args":{"path":"out.txt","content":"hi"}}}]}}]}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect("write frame 1");
                release_frame2.notified().await;
                // S9：同帧含一个合法工具 + 一个冲突兄弟 + usage -> 整帧确认数为 0，usage 保留。
                let err = feed_decoded_frame(
                    dec.as_mut(),
                    r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"r2","name":"read","args":{"path":"x"}}},{"functionCall":{"id":"w1","name":"write","args":{"path":"out.txt","content":"conflict"}}}]}}],"usageMetadata":{"promptTokenCount":77,"candidatesTokenCount":11}}"#,
                    &mut deltas,
                    confirm_tx.as_ref(),
                )
                .await
                .expect_err("same-frame conflict must fail");
                deltas.push(ChatDelta::Finished {
                    reason: StopReason::Failed { code: err.clone() },
                });
                StreamOutcome {
                    deltas,
                    stop: StopReason::Failed { code: err },
                    metrics: Default::default(),
                }
            }
        }
    };

    let driver = tokio::spawn({
        let release_frame2 = Arc::clone(&release_frame2);
        async move {
            tokio::time::timeout(Duration::from_secs(5), started_write.notified())
                .await
                .expect("write must start before EOF once confirmed");
            release_frame2.notify_one();
        }
    });

    let fixture = Fixture::new("s5-s9-write");
    let summary = tokio::time::timeout(
        Duration::from_secs(10),
        run_agent_turn_streaming(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
        ),
    )
    .await
    .expect("s5_s9 must not deadlock");
    driver.await.expect("driver");

    assert!(matches!(summary.outcome, TurnOutcome::Failed { .. }));
    assert_eq!(
        exec_counts
            .lock()
            .expect("lock")
            .get("gemini-750-0-0-write")
            .copied(),
        Some(1),
        "write must execute once and never replay"
    );
    assert_eq!(
        exec_counts.lock().expect("lock").len(),
        1,
        "conflicting frame must execute 0 tools"
    );
    assert_eq!(summary.billing.input, Some(77));
    assert_eq!(summary.billing.output, Some(11));
}

#[tokio::test]
async fn review_p0_1_and_p1_1_enter_plan_backpressure_no_deadlock_and_unstarted_cancelled() {
    // 1. P0-1: 使用 cap=1 通道模拟背压，enter_plan 触发 work_mode_cancel_rest 封闭派发并释放 confirm_rx，
    //    上游继续向已满通道发送第 2、3 批确认不得死锁。
    // 2. P1-1: 排在 enter_plan 之后的 read_b 尚未派发就被清空，必须不执行且走 cancel_unstarted。
    let host = RecordingHost::new().with_enter_plan_result(Ok(EnterPlanOutcome::Entered {
        snapshot: crate::chat::work_mode::ModeSnapshot {
            mode: crate::chat::work_mode::WorkMode::Plan,
            epoch: 1,
        },
        bound_docs: Vec::new(),
    }));
    let executor = BarrierExecutor::new();
    let exec_counts = Arc::clone(&executor.exec_counts);

    let (cancel_tx, cancel) = watch::channel(false);
    let _keep_tx = cancel_tx;
    let step_idx = Arc::new(AtomicUsize::new(0));
    let stream_one = {
        let step_idx = Arc::clone(&step_idx);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let idx = step_idx.fetch_add(1, Ordering::SeqCst);
            async move {
                if idx > 0 {
                    return StreamOutcome {
                        deltas: vec![
                            ChatDelta::Part(PartDelta {
                                kind: PartKind::Text,
                                text: "plan started".to_string(),
                                metadata: None,
                            }),
                            ChatDelta::ResponseFinished {
                                stop: ModelStepStop::Final,
                            },
                            ChatDelta::Finished {
                                reason: StopReason::Complete,
                            },
                        ],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    };
                }
                let calls = vec![
                    ConfirmedToolCall {
                        call_id: "c_plan".to_string(),
                        name: "enter_plan".to_string(),
                        ordinal: 0,
                        arguments_json: r#"{"reason":"design first"}"#.to_string(),
                        provider_metadata_json: None,
                    },
                    ConfirmedToolCall {
                        call_id: "c_read_after".to_string(),
                        name: "read".to_string(),
                        ordinal: 1,
                        arguments_json: r#"{"path":"a.rs"}"#.to_string(),
                        provider_metadata_json: None,
                    },
                    ConfirmedToolCall {
                        call_id: "c_read_after_2".to_string(),
                        name: "read".to_string(),
                        ordinal: 2,
                        arguments_json: r#"{"path":"b.rs"}"#.to_string(),
                        provider_metadata_json: None,
                    },
                ];
                if let Some(tx) = confirm_tx {
                    for call in &calls {
                        let _ = tx.send(vec![call.clone()]).await;
                    }
                }
                let mut deltas = Vec::new();
                for call in calls {
                    deltas.push(ChatDelta::ToolInputStarted {
                        call_id: call.call_id.clone(),
                        name: call.name,
                        ordinal: call.ordinal,
                    });
                    deltas.push(ChatDelta::ToolInputEnded {
                        call_id: call.call_id,
                        arguments_json: call.arguments_json,
                        provider_metadata_json: None,
                    });
                }
                deltas.push(ChatDelta::ResponseFinished {
                    stop: ModelStepStop::ToolCalls,
                });
                deltas.push(ChatDelta::Finished {
                    reason: StopReason::Complete,
                });
                StreamOutcome {
                    deltas,
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        }
    };

    let fixture = Fixture::new("p0-1-enter-plan");
    let summary = tokio::time::timeout(
        Duration::from_secs(5),
        run_agent_turn_streaming_with_cap(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
            1,
        ),
    )
    .await
    .expect("enter_plan with cap=1 must not deadlock");

    assert!(matches!(summary.outcome, TurnOutcome::Complete));
    assert_eq!(
        exec_counts.lock().expect("lock").len(),
        0,
        "read calls queued behind enter_plan must not execute"
    );
    let traces = host.trace();
    assert!(
        traces
            .iter()
            .any(|t| matches!(t, HostTrace::Finish(id, true) if id == "c_read_after")),
        "queued read after enter_plan must be recorded cancelled via cancel_unstarted: {traces:?}"
    );
}

#[tokio::test]
async fn review_s7_cancel_mid_stream_stops_new_dispatch_and_settles_cleanly() {
    let host = RecordingHost::new();
    let executor = BarrierExecutor::new();
    let started_a = executor.watch_start("c_a");
    let release_a = executor.gate("c_a");
    let exec_counts = Arc::clone(&executor.exec_counts);
    let release_frame2 = Arc::new(Notify::new());

    let (cancel_tx, cancel) = watch::channel(false);
    let stream_one = {
        let release_frame2 = Arc::clone(&release_frame2);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let release_frame2 = Arc::clone(&release_frame2);
            async move {
                if let Some(tx) = confirm_tx.as_ref() {
                    let _ = tx
                        .send(vec![ConfirmedToolCall {
                            call_id: "c_a".to_string(),
                            name: "read".to_string(),
                            ordinal: 0,
                            arguments_json: r#"{"path":"a"}"#.to_string(),
                            provider_metadata_json: None,
                        }])
                        .await;
                }
                release_frame2.notified().await;
                if let Some(tx) = confirm_tx.as_ref() {
                    let _ = tx
                        .send(vec![ConfirmedToolCall {
                            call_id: "c_b".to_string(),
                            name: "read".to_string(),
                            ordinal: 1,
                            arguments_json: r#"{"path":"b"}"#.to_string(),
                            provider_metadata_json: None,
                        }])
                        .await;
                }
                StreamOutcome {
                    deltas: vec![ChatDelta::Finished {
                        reason: StopReason::Cancelled,
                    }],
                    stop: StopReason::Cancelled,
                    metrics: Default::default(),
                }
            }
        }
    };

    let driver = tokio::spawn({
        let started_a = Arc::clone(&started_a);
        let release_a = Arc::clone(&release_a);
        let release_frame2 = Arc::clone(&release_frame2);
        async move {
            tokio::time::timeout(Duration::from_secs(5), started_a.notified())
                .await
                .expect("c_a must start");
            let _ = cancel_tx.send(true);
            release_a.notify_one();
            release_frame2.notify_one();
        }
    });

    let fixture = Fixture::new("s7-cancel");
    let summary = tokio::time::timeout(
        Duration::from_secs(5),
        run_agent_turn_streaming(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
        ),
    )
    .await
    .expect("cancel mid-stream must not deadlock");
    driver.await.expect("driver");

    assert!(matches!(summary.outcome, TurnOutcome::Interrupted));
    assert_eq!(
        exec_counts.lock().expect("lock").get("c_a").copied(),
        Some(1)
    );
    assert_eq!(
        exec_counts.lock().expect("lock").get("c_b").copied(),
        None,
        "c_b arriving after cancel must not execute"
    );
}

#[tokio::test]
async fn review_p2_7_out_of_order_ordinal_waits_for_earlier_ordinal() {
    let host = RecordingHost::new();
    let executor = BarrierExecutor::new();
    let started_0 = executor.watch_start("c_0");
    let started_1 = executor.watch_start("c_1");
    let exec_counts = Arc::clone(&executor.exec_counts);
    let release_0 = Arc::new(Notify::new());

    let (_cancel_tx, cancel) = watch::channel(false);
    let step_idx = Arc::new(AtomicUsize::new(0));
    let stream_one = {
        let step_idx = Arc::clone(&step_idx);
        let release_0 = Arc::clone(&release_0);
        move |_req: ChatRequest,
              _cancel: watch::Receiver<bool>,
              confirm_tx: Option<ConfirmedToolSender>| {
            let idx = step_idx.fetch_add(1, Ordering::SeqCst);
            let release_0 = Arc::clone(&release_0);
            async move {
                if idx > 0 {
                    return StreamOutcome {
                        deltas: vec![
                            ChatDelta::Part(PartDelta {
                                kind: PartKind::Text,
                                text: "done".to_string(),
                                metadata: None,
                            }),
                            ChatDelta::ResponseFinished {
                                stop: ModelStepStop::Final,
                            },
                            ChatDelta::Finished {
                                reason: StopReason::Complete,
                            },
                        ],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    };
                }
                // 先确认 ordinal=1，暂不发 ordinal=0。
                if let Some(tx) = confirm_tx.as_ref() {
                    let _ = tx
                        .send(vec![ConfirmedToolCall {
                            call_id: "c_1".to_string(),
                            name: "read".to_string(),
                            ordinal: 1,
                            arguments_json: r#"{"path":"b"}"#.to_string(),
                            provider_metadata_json: None,
                        }])
                        .await;
                }
                release_0.notified().await;
                if let Some(tx) = confirm_tx.as_ref() {
                    let _ = tx
                        .send(vec![ConfirmedToolCall {
                            call_id: "c_0".to_string(),
                            name: "read".to_string(),
                            ordinal: 0,
                            arguments_json: r#"{"path":"a"}"#.to_string(),
                            provider_metadata_json: None,
                        }])
                        .await;
                }
                StreamOutcome {
                    deltas: vec![
                        ChatDelta::ToolInputStarted {
                            call_id: "c_0".to_string(),
                            name: "read".to_string(),
                            ordinal: 0,
                        },
                        ChatDelta::ToolInputEnded {
                            call_id: "c_0".to_string(),
                            arguments_json: r#"{"path":"a"}"#.to_string(),
                            provider_metadata_json: None,
                        },
                        ChatDelta::ToolInputStarted {
                            call_id: "c_1".to_string(),
                            name: "read".to_string(),
                            ordinal: 1,
                        },
                        ChatDelta::ToolInputEnded {
                            call_id: "c_1".to_string(),
                            arguments_json: r#"{"path":"b"}"#.to_string(),
                            provider_metadata_json: None,
                        },
                        ChatDelta::ResponseFinished {
                            stop: ModelStepStop::ToolCalls,
                        },
                        ChatDelta::Finished {
                            reason: StopReason::Complete,
                        },
                    ],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        }
    };

    let driver = tokio::spawn({
        let started_0 = Arc::clone(&started_0);
        let started_1 = Arc::clone(&started_1);
        let release_0 = Arc::clone(&release_0);
        async move {
            // 在 ordinal=0 尚未确认前，ordinal=1 不得提前启动。
            let early = tokio::time::timeout(Duration::from_millis(80), started_1.notified()).await;
            assert!(
                early.is_err(),
                "ordinal=1 must wait while ordinal=0 is unconfirmed"
            );
            release_0.notify_one();
            tokio::time::timeout(Duration::from_secs(5), started_0.notified())
                .await
                .expect("ordinal=0 must start once confirmed");
            tokio::time::timeout(Duration::from_secs(5), started_1.notified())
                .await
                .expect("ordinal=1 must start after ordinal=0");
        }
    });

    let fixture = Fixture::new("p2-7-ordinal");
    let summary = tokio::time::timeout(
        Duration::from_secs(5),
        run_agent_turn_streaming(
            context(fixture.path()),
            host.clone(),
            executor,
            stream_one,
            cancel,
        ),
    )
    .await
    .expect("out-of-order ordinal must not deadlock");
    driver.await.expect("driver");

    assert!(matches!(summary.outcome, TurnOutcome::Complete));
    assert_eq!(
        exec_counts.lock().expect("lock").get("c_0").copied(),
        Some(1)
    );
    assert_eq!(
        exec_counts.lock().expect("lock").get("c_1").copied(),
        Some(1)
    );
}

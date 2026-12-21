use super::*;

#[test]
fn fast_submit_then_cancel_coalesces_locally_without_http() {
    let pane = PaneId::alloc();
    let mut pending = VecDeque::new();
    assert!(enqueue_and_coalesce_steer_op(
        &mut pending,
        SteerOp::Submit {
            pane,
            session_id: "s1".into(),
            steer_id: "steer-1".into(),
            text: "first".into(),
        }
    ));
    assert!(enqueue_and_coalesce_steer_op(
        &mut pending,
        SteerOp::Submit {
            pane,
            session_id: "s1".into(),
            steer_id: "steer-2".into(),
            text: "second".into(),
        }
    ));
    // 撤销尚未发出的 steer-2：直接本地消解，不排队发 Cancel。
    assert!(!enqueue_and_coalesce_steer_op(
        &mut pending,
        SteerOp::Cancel {
            pane,
            session_id: "s1".into(),
            steer_id: "steer-2".into(),
            recalled_text: "second".into(),
        }
    ));
    assert_eq!(pending.len(), 1);
    assert!(matches!(
        &pending[0],
        SteerOp::Submit { steer_id, .. } if steer_id == "steer-1"
    ));

    // 撤销不在待发队列中的 steer-0（已发出在途）：必须入队等待前序完成。
    assert!(enqueue_and_coalesce_steer_op(
        &mut pending,
        SteerOp::Cancel {
            pane,
            session_id: "s1".into(),
            steer_id: "steer-0".into(),
            recalled_text: "zero".into(),
        }
    ));
    assert_eq!(pending.len(), 2);
}

#[tokio::test]
async fn in_flight_submit_strictly_precedes_cancel_and_later_pair_coalesces() {
    let pane = PaneId::alloc();
    let queues = Arc::new(StdMutex::new(HashMap::new()));
    let queue = Arc::new(SessionSteerQueue::new());
    queues
        .lock()
        .expect("lock")
        .insert("s1".into(), Arc::clone(&queue));

    assert!(queue.push(SteerOp::Submit {
        pane,
        session_id: "s1".into(),
        steer_id: "steer-1".into(),
        text: "one".into(),
    }));

    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let started_tx = Arc::new(StdMutex::new(Some(started_tx)));
    let release_rx = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
    let trace = Arc::new(StdMutex::new(Vec::<String>::new()));

    let worker_trace = Arc::clone(&trace);
    let worker_queues = Arc::clone(&queues);
    let worker_queue = Arc::clone(&queue);
    let handle = tokio::spawn(async move {
        run_steer_worker(worker_queue, worker_queues, "s1".into(), move |op| {
            let trace = Arc::clone(&worker_trace);
            let started_tx = Arc::clone(&started_tx);
            let release_rx = Arc::clone(&release_rx);
            async move {
                match op {
                    SteerOp::Submit { steer_id, .. } => {
                        trace
                            .lock()
                            .expect("lock")
                            .push(format!("submit:{steer_id}:start"));
                        if steer_id == "steer-1" {
                            if let Some(tx) = started_tx.lock().expect("lock").take() {
                                let _ = tx.send(());
                            }
                            if let Some(rx) = release_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                        }
                        trace
                            .lock()
                            .expect("lock")
                            .push(format!("submit:{steer_id}:end"));
                    }
                    SteerOp::Cancel { steer_id, .. } => {
                        trace
                            .lock()
                            .expect("lock")
                            .push(format!("cancel:{steer_id}"));
                    }
                }
            }
        })
        .await;
    });

    // 等 steer-1 的 Submit 真正进入在途。
    started_rx.await.expect("submit-1 started");

    // 1. 撤销在途 steer-1：必须排队等待 submit-1 结束再执行 cancel-1。
    assert!(queue.push(SteerOp::Cancel {
        pane,
        session_id: "s1".into(),
        steer_id: "steer-1".into(),
        recalled_text: "one".into(),
    }));
    // 2. 在途期间快速 Submit(steer-2) -> Cancel(steer-2)：直接本地消解，绝不发 HTTP。
    assert!(queue.push(SteerOp::Submit {
        pane,
        session_id: "s1".into(),
        steer_id: "steer-2".into(),
        text: "two".into(),
    }));
    assert!(!queue.push(SteerOp::Cancel {
        pane,
        session_id: "s1".into(),
        steer_id: "steer-2".into(),
        recalled_text: "two".into(),
    }));
    queue.notify.notify_one();

    // 放行 submit-1，等 worker 自然排空退出。
    let _ = release_tx.send(());
    handle.await.expect("worker finished");

    assert_eq!(
        *trace.lock().expect("lock"),
        vec![
            "submit:steer-1:start".to_string(),
            "submit:steer-1:end".to_string(),
            "cancel:steer-1".to_string(),
        ]
    );
    assert!(
        queues.lock().expect("lock").is_empty(),
        "worker 排空后必须自动清理会话注册表"
    );
}

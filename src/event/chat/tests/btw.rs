//! BTW 多回答者：同一线程的多个目标必须共享 session guard 并全部真正启动。

use super::*;
use crate::app::effects::{BtwEffect, BtwSubmission, BtwTargetChoice};
use crate::db::chat::ModelSnapshot;

fn target(agent_id: &str, nickname: &str) -> BtwTargetChoice {
    BtwTargetChoice {
        agent_id: agent_id.to_string(),
        display_nickname: nickname.to_string(),
        role_name: "explorer".to_string(),
        source_child_session_id: format!("{agent_id}-session"),
    }
}

/// 同一 BTW 线程的第二个目标不能因为文件锁不可重入而永远停在 queued：
/// 两个目标都必须进入 running，否则重启恢复会把从未执行的回答者误标为 interrupted。
#[tokio::test]
async fn multi_target_btw_batch_starts_every_recipient() {
    let fixture = Fixture::new("btw-multi-target");
    let (mut state, key, persistence, session) = streaming_state(&fixture);
    let database = persistence.database().expect("db");
    let qa_id = database
        .qa_anchors(fixture.workspace(), &session)
        .expect("anchors")
        .into_iter()
        .next()
        .expect("qa anchor")
        .message_id;
    let (sender, receiver) = mpsc::unbounded_channel::<AppEvent>();
    std::mem::forget(receiver);
    let (process_sender, process_receiver) = mpsc::unbounded_channel();
    std::mem::forget(process_receiver);
    let mut streams = ChatStreams::default();
    streams.set_event_sender(sender.clone());
    streams.set_process_sender(process_sender);

    let submission = BtwSubmission {
        pane: key.pane,
        parent_session_id: session,
        qa_id,
        workspace: fixture.workspace().to_path_buf(),
        cwd: fixture.workspace().to_path_buf(),
        mention_root: None,
        submit_id: "btw-multi-1".into(),
        draft_revision: 0,
        text: "compare".into(),
        targets: vec![target("sub-a", "A"), target("sub-b", "B")],
        default_model: ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        default_variant_params: None,
        idle_timeout_ms: 30_000,
    };
    assert!(crate::event::chat::btw::apply_effect(
        &mut state,
        &mut streams,
        &persistence,
        &sender,
        BtwEffect::Submit(Box::new(submission)),
    ));
    assert_eq!(
        streams.btw.runs.len(),
        2,
        "同一线程的两个目标都必须启动，而不是第二个被 session guard 挡回 queued"
    );
    let thread_id = streams
        .btw
        .runs
        .values()
        .next()
        .map(|run| run.thread_id.clone())
        .expect("run");
    let view = database
        .load_btw_thread(fixture.workspace(), &thread_id)
        .expect("load")
        .expect("thread");
    let statuses: Vec<&str> = view.batches[0]
        .recipients
        .iter()
        .map(|recipient| recipient.status.as_str())
        .collect();
    assert_eq!(statuses, vec!["running", "running"]);
}

#[tokio::test]
async fn btw_uses_session_cwd_for_execution_and_sandbox_while_preserving_workspace_root() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let fixture = Fixture::new("btw-session-cwd");
    let ext_dir = fixture.root.join("ext-btw");
    std::fs::create_dir_all(&ext_dir).expect("ext_dir");
    std::fs::write(ext_dir.join("btw-rel.txt"), "secret from ext btw\n").expect("write rel");
    let canonical_ext = crate::chat::tools::cwd::canonical_or_self(&ext_dir);

    let tool_payload = serde_json::json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": "call-btw-read",
                    "function": {
                        "name": "read",
                        "arguments": "{\"path\":\"btw-rel.txt\"}"
                    }
                }]
            },
            "finish_reason": serde_json::Value::Null
        }]
    });
    let tool_stop = serde_json::json!({
        "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
    });
    let final_payload = serde_json::json!({
        "choices": [{ "delta": { "content": "done btw" }, "finish_reason": serde_json::Value::Null }]
    });
    let final_stop = serde_json::json!({
        "choices": [{ "delta": {}, "finish_reason": "stop" }]
    });
    let responses = vec![
        format!("data: {tool_payload}\n\ndata: {tool_stop}\n\ndata: [DONE]\n\n"),
        format!("data: {final_payload}\n\ndata: {final_stop}\n\ndata: [DONE]\n\n"),
    ];

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let captured_ref = std::sync::Arc::clone(&captured);
    tokio::spawn(async move {
        for body in responses {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 4096];
            while let Ok(read) = stream.read(&mut chunk).await {
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(header_end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
                    let len = header
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if buffer.len() >= header_end + 4 + len {
                        let req_body = &buffer[header_end + 4..header_end + 4 + len];
                        captured_ref
                            .lock()
                            .expect("lock")
                            .push(String::from_utf8_lossy(req_body).into_owned());
                        break;
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    let base_url = format!("http://127.0.0.1:{port}/v1");

    let (mut state, key, persistence, session) = streaming_state(&fixture);
    state.sandbox.mode = crate::config::sandbox::SandboxMode::WorkspaceWrite;
    if let Some(provider) = state.models.settings.providers.get_mut("p") {
        provider.options.base_url = base_url;
    }
    assert!(update::apply_session_cwd_switched(
        &mut state,
        key.pane,
        Some(&session),
        &canonical_ext,
        None,
        true,
        true,
    ));

    let database = persistence.database().expect("db");
    let qa_id = database
        .qa_anchors(fixture.workspace(), &session)
        .expect("anchors")
        .into_iter()
        .next()
        .expect("qa anchor")
        .message_id;
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    let (process_sender, process_receiver) = mpsc::unbounded_channel();
    std::mem::forget(process_receiver);
    let mut streams = ChatStreams::default();
    streams.set_event_sender(sender.clone());
    streams.set_process_sender(process_sender);
    streams.set_visible_panes(&[(key.pane, Rect::new(0, 0, 80, 24))]);

    let submission = BtwSubmission {
        pane: key.pane,
        parent_session_id: session,
        qa_id,
        workspace: fixture.workspace().to_path_buf(),
        // 刻意传入启动工作区 cwd，验证事件层 btw 仍会切换到窗格当前 session_cwd。
        cwd: fixture.workspace().to_path_buf(),
        mention_root: None,
        submit_id: "btw-cd-1".into(),
        draft_revision: 0,
        text: "read btw-rel.txt".into(),
        targets: Vec::new(),
        default_model: ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        default_variant_params: None,
        idle_timeout_ms: 30_000,
    };
    assert!(crate::event::chat::btw::apply_effect(
        &mut state,
        &mut streams,
        &persistence,
        &sender,
        BtwEffect::Submit(Box::new(submission)),
    ));
    assert_eq!(streams.btw.runs.len(), 1);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !streams.btw.runs.is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "btw run timed out");
        if let Some(event) = receiver.recv().await {
            match event {
                AppEvent::AgentHost(host_event) => {
                    let is_begin = matches!(&host_event, AgentHostEvent::BeginTool { .. });
                    handle_agent_host_event(&mut state, &mut streams, &persistence, host_event);
                    if is_begin {
                        flush_pending_tool_begins(&mut state, &mut streams, &persistence);
                    }
                }
                AppEvent::ChatNet(net_event) => {
                    handle_net_event(&mut state, &mut streams, &persistence, net_event);
                }
                AppEvent::Btw(btw_event) => {
                    crate::event::chat::btw::apply_event_to_state(&mut state, btw_event);
                }
                _ => {}
            }
        }
    }

    let reqs = captured.lock().expect("lock").clone();
    assert_eq!(reqs.len(), 2, "btw 应完成 read 工具与最终回答");
    assert!(
        reqs[0].contains(&format!(
            "<workspace_root>{}</workspace_root>",
            fixture.workspace().display()
        )),
        "btw <workspace_root> 必须保留启动工作区: {}",
        reqs[0]
    );
    assert!(
        reqs[0].contains(&format!("<cwd>{}</cwd>", canonical_ext.display())),
        "btw <cwd> 必须使用 session_cwd: {}",
        reqs[0]
    );
    assert!(
        reqs[1].contains("secret from ext btw"),
        "btw 相对路径 read 必须命中 session_cwd 中的文件: {}",
        reqs[1]
    );

    for session_key in streams.runtimes.sessions() {
        if let Some(rt) = streams.runtimes.take(&session_key) {
            rt.manager.shutdown().await;
        }
    }
}

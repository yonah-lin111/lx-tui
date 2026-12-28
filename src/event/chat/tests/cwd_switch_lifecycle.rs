//! `cwd_switch` 生命周期集成测试：
//! 草稿态 `/cd` 首轮持久化与 `stream_start` 装配、`/rewind` 目录回滚、子 agent 继承。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use super::*;
use crate::app::effects::RewindRequest;
use crate::app::state::RewindAction;
use crate::chat::agent::{AgentRole, SubagentInputItem, SubagentOp, SubagentOutcome};
use crate::chat::tools::cwd::canonical_or_self;
use crate::config::sandbox::SandboxMode;
use crate::db::chat::{CwdSwitchCommit, CwdSwitchSource};

/// 启动顺序回复的多轮 mock OpenAI SSE 服务，记录每轮收到的完整 HTTP 请求体。
async fn spawn_scripted_sse(responses: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_ref = Arc::clone(&captured);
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
                if let Some(header_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    let header = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
                    let content_length = header
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            if name.eq_ignore_ascii_case("content-length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if buffer.len() >= header_end + 4 + content_length {
                        let body_bytes = &buffer[header_end + 4..header_end + 4 + content_length];
                        captured_ref
                            .lock()
                            .expect("lock")
                            .push(String::from_utf8_lossy(body_bytes).into_owned());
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
    (format!("http://127.0.0.1:{port}/v1"), captured)
}

fn sse_tool_call(call_id: &str, name: &str, arguments_json: &str) -> String {
    let payload = serde_json::json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": call_id,
                    "function": {
                        "name": name,
                        "arguments": arguments_json
                    }
                }]
            },
            "finish_reason": serde_json::Value::Null
        }]
    });
    let stop = serde_json::json!({
        "choices": [{
            "delta": {},
            "finish_reason": "tool_calls"
        }]
    });
    format!("data: {payload}\n\ndata: {stop}\n\ndata: [DONE]\n\n")
}

fn sse_final_text(text: &str) -> String {
    let payload = serde_json::json!({
        "choices": [{
            "delta": { "content": text },
            "finish_reason": serde_json::Value::Null
        }]
    });
    let stop = serde_json::json!({
        "choices": [{
            "delta": {},
            "finish_reason": "stop"
        }]
    });
    format!("data: {payload}\n\ndata: {stop}\n\ndata: [DONE]\n\n")
}

async fn run_manual_cd(
    state: &mut AppState,
    streams: &mut ChatStreams,
    sender: &mpsc::UnboundedSender<AppEvent>,
    receiver: &mut mpsc::UnboundedReceiver<AppEvent>,
    persistence: &Persistence,
    pane: PaneId,
    dir: &Path,
) {
    let cmd = format!("/cd {}", dir.display());
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.replace_input(&cmd);
    }
    assert!(update::try_send(state, pane));
    pump_chat_streams(state, streams, sender, persistence);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let event = tokio::time::timeout(remaining, receiver.recv())
            .await
            .expect("cd timeout")
            .expect("cd event");
        if let AppEvent::AgentHost(host_event @ AgentHostEvent::FinishManualCd { .. }) = event {
            handle_agent_host_event(state, streams, persistence, host_event);
            break;
        }
    }
}

async fn run_turn_until_idle(
    state: &mut AppState,
    streams: &mut ChatStreams,
    sender: &mpsc::UnboundedSender<AppEvent>,
    receiver: &mut mpsc::UnboundedReceiver<AppEvent>,
    process_receiver: &mut mpsc::UnboundedReceiver<crate::chat::process::ProcessUiEvent>,
    persistence: &mut Persistence,
    pane: PaneId,
    prompt: &str,
) {
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.replace_input(prompt);
    }
    assert!(update::try_send(state, pane));
    let _ = guard_begin_turns(state, streams, persistence);
    persistence.pump(state);
    pump_chat_streams(state, streams, sender, persistence);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let idle = state
            .pane_anywhere(pane)
            .is_some_and(|target| matches!(target.lx.chat.request, RequestState::Idle));
        if idle && !streams.cancels.keys().any(|key| key.pane == pane) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "turn did not finish within timeout"
        );
        tokio::select! {
            event = receiver.recv() => {
                if let Some(event) = event {
                    match event {
                        AppEvent::AgentHost(host_event) => {
                            let is_begin = matches!(&host_event, AgentHostEvent::BeginTool { .. });
                            handle_agent_host_event(state, streams, persistence, host_event);
                            if is_begin {
                                flush_pending_tool_begins(state, streams, persistence);
                            }
                        }
                        AppEvent::ChatNet(net_event) => {
                            handle_net_event(state, streams, persistence, net_event);
                        }
                        _ => {}
                    }
                    persistence.pump(state);
                    pump_chat_streams(state, streams, sender, persistence);
                }
            }
            proc_event = process_receiver.recv() => {
                if let Some(ev) = proc_event {
                    handle_process_event(state, streams, persistence, ev);
                }
            }
            () = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
}

#[tokio::test]
async fn draft_cd_first_turn_stream_start_uses_session_cwd_and_preserves_workspace_root() {
    let fixture = Fixture::new("cd-stream-start");
    let dir_b = fixture.root.join("ext-b");
    let dir_c = fixture.root.join("ext-c");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&dir_c).expect("dir_c");
    let canonical_b = canonical_or_self(&dir_b);
    let canonical_c = canonical_or_self(&dir_c);

    let write_args = serde_json::json!({
        "path": "rel.txt",
        "content": "written from session cwd\n"
    })
    .to_string();
    let (base_url, captured) = spawn_scripted_sse(vec![
        sse_tool_call("call-w-1", "write", &write_args),
        sse_final_text("turn 1 done"),
        sse_final_text("turn 2 done"),
    ])
    .await;

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    state.models = models_with();
    if let Some(provider) = state.models.settings.providers.get_mut("p") {
        provider.options.base_url = base_url;
    }
    let pane = state.active_tab().layout.focus();
    let mut persistence = Persistence::with_database(fixture.database());
    let mut streams = ChatStreams::default();
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    let (process_sender, mut process_receiver) = mpsc::unbounded_channel();
    streams.set_event_sender(sender.clone());
    streams.set_process_sender(process_sender);
    streams.set_visible_panes(&[(pane, Rect::new(0, 0, 80, 24))]);

    // 1. 草稿态 `/cd` 到外部目录 B，然后发首轮消息。
    run_manual_cd(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &persistence,
        pane,
        &dir_b,
    )
    .await;
    run_turn_until_idle(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &mut process_receiver,
        &mut persistence,
        pane,
        "write rel.txt",
    )
    .await;

    let session_id = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("session created");
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        Some(canonical_b.clone()),
        "草稿态 /cd 必须在首轮提交时写入 agent_session.cwd"
    );
    assert_eq!(
        std::fs::read_to_string(dir_b.join("rel.txt")).expect("written in dir_b"),
        "written from session cwd\n",
        "start_stream 必须用 session_cwd 构造 prepare_turn 与 SandboxPlan"
    );
    assert!(!fixture.exists("rel.txt"), "不得写到启动工作区根目录");

    // 2. 第 2 轮前再 `/cd` 到目录 C，验证 cwd_switches <system-update> 与 <cwd> 注入。
    run_manual_cd(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &persistence,
        pane,
        &dir_c,
    )
    .await;
    run_turn_until_idle(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &mut process_receiver,
        &mut persistence,
        pane,
        "now in dir c",
    )
    .await;

    let requests = captured.lock().expect("lock").clone();
    assert_eq!(requests.len(), 3, "turn1(2 steps) + turn2(1 step)");
    let req1 = &requests[0];
    let ws_tag = format!(
        "<workspace_root>{}</workspace_root>",
        fixture.workspace().display()
    );
    let cwd_b_tag = format!("<cwd>{}</cwd>", canonical_b.display());
    let cwd_c_tag = format!("<cwd>{}</cwd>", canonical_c.display());
    assert!(
        req1.contains(&ws_tag),
        "turn 1 必须保留 <workspace_root>: {req1}"
    );
    assert!(
        req1.contains(&cwd_b_tag),
        "turn 1 <cwd> 必须为 dir_b: {req1}"
    );

    let req3 = &requests[2];
    assert!(
        req3.contains(&ws_tag),
        "turn 2 必须保留 <workspace_root>: {req3}"
    );
    assert!(
        req3.contains(&cwd_c_tag),
        "turn 2 <cwd> 必须更新为 dir_c: {req3}"
    );
    assert!(
        req3.contains("Working directory switched"),
        "turn 2 必须把 cwd_switches 作为 <system-update> 注入: {req3}"
    );

    for session in streams.runtimes.sessions() {
        if let Some(rt) = streams.runtimes.take(&session) {
            rt.manager.shutdown().await;
        }
    }
}

#[test]
fn rewind_restores_active_cwd_switches_and_clears_approved_external_dirs() {
    let fixture = Fixture::new("cd-rewind");
    let dir_b = fixture.root.join("ext-b");
    let dir_c = fixture.root.join("ext-c");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&dir_c).expect("dir_c");
    let canonical_ws = canonical_or_self(fixture.workspace());
    let canonical_b = canonical_or_self(&dir_b);
    let canonical_c = canonical_or_self(&dir_c);

    let db = fixture.database();
    let persistence = Persistence::with_database_at(fixture.reopen(), fixture.db_path());
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn1 = db
        .begin_turn(fixture.workspace(), None, "turn 1", &model)
        .expect("turn 1");
    db.finish(
        fixture.workspace(),
        &turn1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish 1");
    let sw_b = db
        .record_cwd_switch(
            fixture.workspace(),
            &CwdSwitchCommit {
                session_id: turn1.session_id.clone(),
                from_cwd: canonical_ws.to_string_lossy().into_owned(),
                to_cwd: canonical_b.to_string_lossy().into_owned(),
                source: CwdSwitchSource::User,
                injected_prompt: "Working directory switched to B".into(),
            },
        )
        .expect("switch to b")
        .expect("switch b recorded");
    let turn2 = db
        .begin_turn(
            fixture.workspace(),
            Some(&turn1.session_id),
            "turn 2",
            &model,
        )
        .expect("turn 2");
    db.finish(
        fixture.workspace(),
        &turn2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish 2");
    db.record_cwd_switch(
        fixture.workspace(),
        &CwdSwitchCommit {
            session_id: turn1.session_id.clone(),
            from_cwd: canonical_b.to_string_lossy().into_owned(),
            to_cwd: canonical_c.to_string_lossy().into_owned(),
            source: CwdSwitchSource::Tool,
            injected_prompt: String::new(),
        },
    )
    .expect("switch to c");

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.models = models_with();
    let pane1 = state.active_tab().layout.focus();
    let pane2 = state
        .active_tab_mut()
        .split_pane(pane1, crate::app::state::Direction::Horizontal)
        .expect("split");
    for pane in [pane1, pane2] {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.view = crate::app::state::PaneView::Lx;
    }
    state.effects.push(Effect::LoadChatSession {
        pane: pane1,
        session_id: turn1.session_id.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    state.effects.push(Effect::LoadChatSession {
        pane: pane2,
        session_id: turn1.session_id.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    let mut mut_persistence = Persistence::with_database(fixture.reopen());
    mut_persistence.pump(&mut state);
    for pane in [pane1, pane2] {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.lx.cwd_switch.approve_external_dir(canonical_c.clone());
    }

    // 1. 删除 turn 2 后触发 handle_rewind_finished：cwd 回滚到 B、清空 approved_external_dirs。
    let revision_before = db.session_revision(&turn1.session_id).expect("rev");
    let req2 = RewindRequest {
        pane: pane1,
        session_id: turn1.session_id.clone(),
        target_user_message_id: turn2.user_message_id.clone(),
        expected_revision: u64::try_from(revision_before).expect("rev u64"),
        action: RewindAction::RevertAndDelete,
        workspace: fixture.workspace().to_path_buf(),
        input_at_open: String::new(),
        user_text: "turn 2".into(),
        operation_id: "op-rewind-turn2".into(),
    };
    let outcome2 = crate::event::chat::rewind::execute_rewind(&db, fixture.workspace(), &req2);
    assert!(matches!(
        outcome2,
        crate::event::chat::rewind::RewindOutcome::Succeeded {
            deleted: true,
            session_deleted: false,
            ..
        }
    ));
    assert!(crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane1,
        &turn1.session_id,
        fixture.workspace(),
        "op-rewind-turn2",
        outcome2,
    ));

    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.cwd_switch.active_cwd,
            Some(canonical_b.clone()),
            "rewind 后 active_cwd 必须恢复到 surviving switch 的目标目录"
        );
        assert!(
            target.lx.cwd_switch.approved_external_dirs.is_empty(),
            "rewind 后必须清空内存态 approved_external_dirs"
        );
        assert_eq!(target.lx.cwd_switch.switches.len(), 1);
        assert_eq!(target.lx.cwd_switch.switches[0].id, sw_b.id);
        assert_eq!(
            update::lx_mention_root_for_pane(&state, pane),
            Some(canonical_b.clone())
        );
        assert_eq!(target.lx.chat.project_root, Some(canonical_b.clone()));
    }

    // 2. 删除最后剩余的 turn 1（session_deleted = true）：复位 cwd_switch 与 mention/project 根。
    let revision_after = db.session_revision(&turn1.session_id).expect("rev2");
    let req1 = RewindRequest {
        pane: pane1,
        session_id: turn1.session_id.clone(),
        target_user_message_id: turn1.user_message_id,
        expected_revision: u64::try_from(revision_after).expect("rev2 u64"),
        action: RewindAction::RevertAndDelete,
        workspace: fixture.workspace().to_path_buf(),
        input_at_open: String::new(),
        user_text: "turn 1".into(),
        operation_id: "op-rewind-turn1".into(),
    };
    let outcome1 = crate::event::chat::rewind::execute_rewind(&db, fixture.workspace(), &req1);
    assert!(matches!(
        outcome1,
        crate::event::chat::rewind::RewindOutcome::Succeeded {
            session_deleted: true,
            ..
        }
    ));
    assert!(crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane1,
        &turn1.session_id,
        fixture.workspace(),
        "op-rewind-turn1",
        outcome1,
    ));
    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.cwd_switch.active_cwd, None);
        assert!(target.lx.cwd_switch.switches.is_empty());
        assert!(target.lx.cwd_switch.approved_external_dirs.is_empty());
        assert_eq!(
            update::lx_mention_root_for_pane(&state, pane),
            Some(fixture.workspace().to_path_buf())
        );
    }
}

fn write_test_png(path: &Path) {
    let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_fn(2, 2, |_, _| image::Rgba([10, 20, 30, 255]));
    let mut bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Png,
    )
    .expect("encode png");
    std::fs::write(path, bytes).expect("write png");
}

#[tokio::test]
async fn subagent_spawn_and_send_input_use_session_cwd_while_preserving_workspace_root() {
    let fixture = Fixture::new("cd-subagent");
    let ext_dir = fixture.root.join("ext-sub");
    std::fs::create_dir_all(&ext_dir).expect("ext_dir");
    write_test_png(&ext_dir.join("sample.png"));
    let canonical_ext = canonical_or_self(&ext_dir);

    let (mut state, key, persistence, session_id) = streaming_state(&fixture);
    if let Some(model) = state
        .models
        .settings
        .providers
        .get_mut("p")
        .and_then(|provider| provider.models.get_mut("m"))
    {
        model.modalities = Some(serde_json::json!({ "input": ["text", "image"] }));
    }
    let mut frozen = crate::app::state::FrozenModel::resolve(
        &state.models,
        &crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
    )
    .expect("frozen");
    frozen.supports_image_input = true;

    assert!(update::apply_session_cwd_switched(
        &mut state,
        key.pane,
        Some(&session_id),
        &canonical_ext,
        None,
        true,
        true,
    ));

    let mut streams = ChatStreams::default();
    streams.frozen.insert(key.session.clone(), frozen);
    streams
        .db_workspaces
        .insert(key.clone(), fixture.workspace().to_path_buf());
    let (sender, receiver) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(sender);
    std::mem::forget(receiver);
    let (process_sender, process_receiver) = mpsc::unbounded_channel();
    streams.set_process_sender(process_sender);
    std::mem::forget(process_receiver);

    // 1. spawn 带相对路径图片 `sample.png`（只存在于 ext_dir 中，不在启动 workspace 中）。
    let (tx, rx) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("call-spawn-cd"),
        SubagentOp::Spawn {
            role: AgentRole::Explorer,
            title: "check ext".into(),
            task_name: None,
            task: "inspect sample".into(),
            items: vec![
                SubagentInputItem::Text {
                    text: "inspect sample".into(),
                },
                SubagentInputItem::LocalImage {
                    path: "sample.png".into(),
                },
            ],
            fork_context: false,
            fork_turns: None,
            max_tokens: None,
            model: None,
            reasoning_effort: None,
            thoroughness: None,
        },
        tx,
    );
    let SubagentOutcome::Spawned { agent_id, .. } = rx.await.expect("reply").expect("spawned")
    else {
        panic!("expected Spawned");
    };
    let child_session = streams
        .subagents
        .values()
        .find(|h| h.agent_id == agent_id)
        .expect("handle")
        .child_session_id
        .clone();

    let messages = persistence
        .database()
        .expect("db")
        .load_chat_session(fixture.workspace(), &child_session)
        .expect("load")
        .expect("messages");
    let turn_context = messages
        .iter()
        .find(|msg| msg.role == "user")
        .and_then(|msg| msg.turn_context.as_deref())
        .expect("child turn_context persisted");
    assert!(
        turn_context.contains(&format!(
            "<workspace_root>{}</workspace_root>",
            fixture.workspace().display()
        )),
        "子 agent <workspace_root> 必须保持启动工作区: {turn_context}"
    );
    assert!(
        turn_context.contains(&format!("<cwd>{}</cwd>", canonical_ext.display())),
        "子 agent <cwd> 必须继承 session_cwd: {turn_context}"
    );

    // 2. send_input 带相对路径图片同样按 session_cwd 解析。
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key,
        Some("call-send-cd"),
        SubagentOp::SendInput {
            target: agent_id,
            items: vec![
                SubagentInputItem::Text {
                    text: "another look".into(),
                },
                SubagentInputItem::LocalImage {
                    path: "sample.png".into(),
                },
            ],
            interrupt: false,
            trigger_turn: false,
        },
        tx2,
    );
    assert!(matches!(
        rx2.await.expect("reply").expect("input accepted"),
        SubagentOutcome::InputAccepted { .. }
    ));

    for session in streams.runtimes.sessions() {
        if let Some(rt) = streams.runtimes.take(&session) {
            rt.manager.shutdown().await;
        }
    }
}

#[tokio::test]
async fn runtime_for_receives_db_workspace_key_when_session_cwd_differs_from_workspace() {
    let fixture = Fixture::new("cd-runtime-db-key");
    let dir_b = fixture.root.join("ext-proc");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    let canonical_b = canonical_or_self(&dir_b);

    let exec_args = serde_json::json!({
        "cmd": "sleep 0.15 && pwd",
        "yield_time_ms": 20,
        "shell": "/bin/sh"
    })
    .to_string();
    let (base_url, _captured) = spawn_scripted_sse(vec![
        sse_tool_call("call-cmd-1", "exec_command", &exec_args),
        sse_final_text("done"),
    ])
    .await;

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    state.models = models_with();
    if let Some(provider) = state.models.settings.providers.get_mut("p") {
        provider.options.base_url = base_url;
    }
    let pane = state.active_tab().layout.focus();
    let mut persistence = Persistence::with_database(fixture.database());
    let mut streams = ChatStreams::default();
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    let (process_sender, mut process_receiver) = mpsc::unbounded_channel();
    streams.set_event_sender(sender.clone());
    streams.set_process_sender(process_sender);
    streams.set_visible_panes(&[(pane, Rect::new(0, 0, 80, 24))]);

    run_manual_cd(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &persistence,
        pane,
        &dir_b,
    )
    .await;
    run_turn_until_idle(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &mut process_receiver,
        &mut persistence,
        pane,
        "run pwd",
    )
    .await;

    let session_id = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("session created");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        while let Ok(ev) = process_receiver.try_recv() {
            handle_process_event(&mut state, &mut streams, &persistence, ev);
        }
        let done = fixture
            .reopen()
            .load_processes_for_session(fixture.workspace(), &session_id)
            .expect("load processes")
            .first()
            .is_some_and(|p| p.state == "exited");
        if done {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "process did not reach exited state in DB"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        streams
            .runtimes
            .get(&session_id)
            .expect("runtime")
            .manager
            .owner()
            .workspace,
        fixture.workspace(),
        "runtime_for 必须接收 DB workspace 键而不是 session_cwd"
    );
    let processes = fixture
        .reopen()
        .load_processes_for_session(fixture.workspace(), &session_id)
        .expect("load processes");
    assert_eq!(processes.len(), 1);
    assert_eq!(processes[0].state, "exited");
    assert_eq!(processes[0].exit_code, Some(0));
    assert!(processes[0].ended_at_ms.is_some());
    assert_eq!(canonical_or_self(Path::new(&processes[0].cwd)), canonical_b);

    for session in streams.runtimes.sessions() {
        if let Some(rt) = streams.runtimes.take(&session) {
            rt.manager.shutdown().await;
        }
    }
}

#[tokio::test]
async fn subagent_keeps_frozen_cwd_across_parent_cd_resume_and_switched_pane_continuation() {
    let fixture = Fixture::new("cd-subagent-freeze");
    let dir_b = fixture.root.join("ext-b");
    let dir_c = fixture.root.join("ext-c");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&dir_c).expect("dir_c");
    write_test_png(&dir_b.join("b_only.png"));
    let canonical_b = canonical_or_self(&dir_b);
    let canonical_c = canonical_or_self(&dir_c);

    let (mut state, key, persistence, session_id) = streaming_state(&fixture);
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    if let Some(provider) = state.models.settings.providers.get_mut("p") {
        if let Some(model) = provider.models.get_mut("m") {
            model.modalities = Some(serde_json::json!({ "input": ["text", "image"] }));
        }
        let base = provider.models.get("m").cloned().expect("model m");
        provider.models.insert(
            "m2".into(),
            crate::config::ai::ModelConfig {
                id: "m2".into(),
                name: "M2".into(),
                ..base
            },
        );
    }
    let mut frozen = crate::app::state::FrozenModel::resolve(
        &state.models,
        &crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
    )
    .expect("frozen");
    frozen.supports_image_input = true;

    assert!(update::apply_session_cwd_switched(
        &mut state,
        key.pane,
        Some(&session_id),
        &canonical_b,
        None,
        true,
        true,
    ));

    let mut streams = ChatStreams::default();
    streams.frozen.insert(key.session.clone(), frozen);
    streams
        .db_workspaces
        .insert(key.clone(), fixture.workspace().to_path_buf());
    let (sender, receiver) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(sender);
    std::mem::forget(receiver);
    let (process_sender, process_receiver) = mpsc::unbounded_channel();
    streams.set_process_sender(process_sender);
    std::mem::forget(process_receiver);

    // 1. 在 dir_b 派生子 agent：句柄与 DB 均冻结为 canonical_b，且 runtime 归属 DB workspace。
    let (tx1, rx1) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("call-spawn-b"),
        SubagentOp::Spawn {
            role: AgentRole::Explorer,
            title: "frozen cwd".into(),
            task_name: None,
            task: "turn 1".into(),
            items: vec![
                SubagentInputItem::Text {
                    text: "turn 1".into(),
                },
                SubagentInputItem::LocalImage {
                    path: "b_only.png".into(),
                },
            ],
            fork_context: false,
            fork_turns: None,
            max_tokens: None,
            model: None,
            reasoning_effort: None,
            thoroughness: None,
        },
        tx1,
    );
    let SubagentOutcome::Spawned { agent_id, .. } = rx1.await.expect("reply").expect("spawned")
    else {
        panic!("expected Spawned");
    };
    let child_session = streams
        .subagents
        .values()
        .find(|h| h.agent_id == agent_id)
        .expect("handle")
        .child_session_id
        .clone();
    assert_eq!(
        streams.subagents.get(&child_session).expect("handle").cwd,
        canonical_b
    );
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &child_session),
        Some(canonical_b.clone())
    );
    assert_eq!(
        streams
            .runtimes
            .get(&child_session)
            .expect("child runtime")
            .manager
            .owner()
            .workspace,
        fixture.workspace()
    );

    // 2. 主会话切换到 dir_c 后再向该子 agent 发送相对路径图片 `b_only.png`。
    assert!(update::apply_session_cwd_switched(
        &mut state,
        key.pane,
        Some(&session_id),
        &canonical_c,
        None,
        true,
        true,
    ));
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("call-send-b"),
        SubagentOp::SendInput {
            target: agent_id.clone(),
            items: vec![
                SubagentInputItem::Text {
                    text: "turn 2".into(),
                },
                SubagentInputItem::LocalImage {
                    path: "b_only.png".into(),
                },
            ],
            interrupt: false,
            trigger_turn: true,
        },
        tx2,
    );
    assert!(matches!(
        rx2.await.expect("reply").expect("accepted"),
        SubagentOutcome::InputAccepted { .. }
    ));

    // 3. Turn 1 结算后自动拉起 Turn 2：仍保持冻结的 canonical_b，不漂移到 canonical_c。
    let child_key = RequestKey {
        pane: key.pane,
        session: child_session.clone(),
        generation: key.generation,
    };
    assert!(crate::event::chat::subagent::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        child_key.clone(),
        crate::chat::events::StopReason::Complete,
        Usage::default(),
    ));
    assert_eq!(
        streams
            .subagents
            .get(&child_session)
            .expect("turn 2 handle")
            .cwd,
        canonical_b
    );

    // 4. 排队 Turn 3，随后把主窗格切走 `/new` 并换模型/权限/目录：续轮不得读取新窗格设置。
    let (tx3, rx3) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("call-send-b3"),
        SubagentOp::SendInput {
            target: agent_id.clone(),
            items: vec![SubagentInputItem::Text {
                text: "turn 3".into(),
            }],
            interrupt: false,
            trigger_turn: true,
        },
        tx3,
    );
    assert!(matches!(
        rx3.await.expect("reply").expect("accepted"),
        SubagentOutcome::InputAccepted { .. }
    ));
    assert!(update::new_session(&mut state, key.pane));
    {
        let pane = state.pane_mut_anywhere(key.pane).expect("pane");
        pane.lx.cwd_switch.active_cwd = Some(canonical_c.clone());
        pane.lx.sandbox_mode = Some(SandboxMode::DangerFullAccess);
        pane.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m2".into(),
            variant: None,
        });
    }
    assert!(crate::event::chat::subagent::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        child_key.clone(),
        crate::chat::events::StopReason::Complete,
        Usage::default(),
    ));
    assert_eq!(
        streams
            .subagents
            .get(&child_session)
            .expect("turn 3 handle")
            .cwd,
        canonical_b
    );
    assert_eq!(
        streams.frozen.get(&child_session).map(|f| f.model.as_str()),
        Some("m"),
        "窗格切到 /new 并换模型后，旧子 agent 续轮不得继承新窗格模型"
    );
    assert_eq!(
        persistence
            .database()
            .expect("db")
            .session_sandbox_mode(fixture.workspace(), &child_session)
            .ok()
            .flatten()
            .as_deref(),
        Some("workspace-write"),
        "窗格切到 /new 并切权限后，旧子 agent 续轮不得继承新窗格权限"
    );
    assert!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .agents
            .runs
            .is_empty(),
        "旧子 agent 续轮不得污染 /new 窗格的 Agents 列表"
    );

    // 5. Turn 3 完成后切回原会话（主会话在 dir_c），resume + send_input 仍用冻结的 canonical_b。
    assert!(crate::event::chat::subagent::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        child_key,
        crate::chat::events::StopReason::Complete,
        Usage::default(),
    ));
    {
        let pane = state.pane_mut_anywhere(key.pane).expect("pane");
        pane.lx.chat.session_id = Some(session_id.clone());
        pane.lx.cwd_switch.active_cwd = Some(canonical_c);
        pane.lx.sandbox_mode = None;
        pane.lx.chat.selection = None;
    }
    let (tx_res, rx_res) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("call-resume-b"),
        SubagentOp::Resume {
            id: agent_id.clone(),
        },
        tx_res,
    );
    assert!(matches!(
        rx_res.await.expect("reply").expect("resumed"),
        SubagentOutcome::Resumed { .. }
    ));
    let (tx4, rx4) = tokio::sync::oneshot::channel();
    crate::event::chat::subagent::handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key,
        Some("call-send-b4"),
        SubagentOp::SendInput {
            target: agent_id,
            items: vec![
                SubagentInputItem::Text {
                    text: "turn 4".into(),
                },
                SubagentInputItem::LocalImage {
                    path: "b_only.png".into(),
                },
            ],
            interrupt: false,
            trigger_turn: true,
        },
        tx4,
    );
    assert!(matches!(
        rx4.await.expect("reply").expect("accepted"),
        SubagentOutcome::InputAccepted { .. }
    ));
    assert_eq!(
        streams
            .subagents
            .get(&child_session)
            .expect("turn 4 handle")
            .cwd,
        canonical_b
    );

    let messages = persistence
        .database()
        .expect("db")
        .load_chat_session(fixture.workspace(), &child_session)
        .expect("load")
        .expect("messages");
    let first_ctx = messages
        .iter()
        .find(|msg| msg.role == "user")
        .and_then(|msg| msg.turn_context.as_deref())
        .expect("first turn_context");
    assert!(
        first_ctx.contains(&format!("<cwd>{}</cwd>", canonical_b.display())),
        "首轮子上下文应包含冻结的 canonical_b: {first_ctx}"
    );

    for session in streams.runtimes.sessions() {
        if let Some(rt) = streams.runtimes.take(&session) {
            rt.manager.shutdown().await;
        }
    }
}

#[tokio::test]
async fn start_stream_auto_reverts_deleted_active_cwd_and_shows_warning_toast() {
    let fixture = Fixture::new("cd-start-missing");
    let dir_b = fixture.root.join("vanishing-b");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    let canonical_b = canonical_or_self(&dir_b);

    let (base_url, captured) =
        spawn_scripted_sse(vec![sse_final_text("turn 1"), sse_final_text("turn 2")]).await;

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    state.models = models_with();
    if let Some(provider) = state.models.settings.providers.get_mut("p") {
        provider.options.base_url = base_url;
    }
    let pane = state.active_tab().layout.focus();
    let mut persistence = Persistence::with_database(fixture.database());
    let mut streams = ChatStreams::default();
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    let (process_sender, mut process_receiver) = mpsc::unbounded_channel();
    streams.set_event_sender(sender.clone());
    streams.set_process_sender(process_sender);
    streams.set_visible_panes(&[(pane, Rect::new(0, 0, 80, 24))]);

    run_turn_until_idle(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &mut process_receiver,
        &mut persistence,
        pane,
        "turn 1",
    )
    .await;
    run_manual_cd(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &persistence,
        pane,
        &dir_b,
    )
    .await;
    let session_id = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("session");
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        Some(canonical_b.clone())
    );

    std::fs::remove_dir_all(&dir_b).expect("remove dir_b");
    run_turn_until_idle(
        &mut state,
        &mut streams,
        &sender,
        &mut receiver,
        &mut process_receiver,
        &mut persistence,
        pane,
        "turn 2 after delete",
    )
    .await;

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, None);
    assert!(target.lx.cwd_switch.approved_external_dirs.is_empty());
    assert_eq!(
        persistence.session_cwd(fixture.workspace(), &session_id),
        None
    );
    let toast = target.lx.toast.as_ref().expect("warning toast");
    assert_eq!(toast.kind, crate::app::toast::ToastKind::Warning);
    assert_eq!(
        toast.message,
        crate::ui::text::cwd_missing_reverted_toast(
            &crate::chat::tools::cwd::abbreviate_home(&canonical_b),
            &crate::chat::tools::cwd::abbreviate_home(fixture.workspace()),
        )
    );
    let requests = captured.lock().expect("lock").clone();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].contains(&format!("<cwd>{}</cwd>", fixture.workspace().display())),
        "失效目录回退后请求应恢复启动目录 <cwd>: {}",
        requests[1]
    );

    for session in streams.runtimes.sessions() {
        if let Some(rt) = streams.runtimes.take(&session) {
            rt.manager.shutdown().await;
        }
    }
}

#[test]
fn rewind_revert_only_preserves_approved_external_dirs() {
    let fixture = Fixture::new("cd-rewind-revert-only");
    let dir_b = fixture.root.join("ext-b");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    let canonical_ws = canonical_or_self(fixture.workspace());
    let canonical_b = canonical_or_self(&dir_b);

    let db = fixture.database();
    let persistence = Persistence::with_database_at(fixture.reopen(), fixture.db_path());
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn1 = db
        .begin_turn(fixture.workspace(), None, "turn 1", &model)
        .expect("turn 1");
    db.finish(
        fixture.workspace(),
        &turn1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish 1");
    db.record_cwd_switch(
        fixture.workspace(),
        &CwdSwitchCommit {
            session_id: turn1.session_id.clone(),
            from_cwd: canonical_ws.to_string_lossy().into_owned(),
            to_cwd: canonical_b.to_string_lossy().into_owned(),
            source: CwdSwitchSource::Tool,
            injected_prompt: String::new(),
        },
    )
    .expect("switch b");
    let turn2 = db
        .begin_turn(
            fixture.workspace(),
            Some(&turn1.session_id),
            "turn 2",
            &model,
        )
        .expect("turn 2");
    db.finish(
        fixture.workspace(),
        &turn2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish 2");

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: turn1.session_id.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    let mut mut_persistence = Persistence::with_database(fixture.reopen());
    mut_persistence.pump(&mut state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .cwd_switch
        .approve_external_dir(canonical_b.clone());

    let rev = db.session_revision(&turn1.session_id).expect("rev");
    let req = RewindRequest {
        pane,
        session_id: turn1.session_id.clone(),
        target_user_message_id: turn2.user_message_id,
        expected_revision: u64::try_from(rev).expect("rev u64"),
        action: RewindAction::RevertOnly,
        workspace: fixture.workspace().to_path_buf(),
        input_at_open: String::new(),
        user_text: "turn 2".into(),
        operation_id: "op-revert-only".into(),
    };
    let outcome = crate::event::chat::rewind::execute_rewind(&db, fixture.workspace(), &req);
    assert!(matches!(
        outcome,
        crate::event::chat::rewind::RewindOutcome::Succeeded {
            deleted: false,
            session_deleted: false,
            ..
        }
    ));
    assert!(crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &turn1.session_id,
        fixture.workspace(),
        "op-revert-only",
        outcome,
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_b.clone()));
    assert_eq!(
        target.lx.cwd_switch.approved_external_dirs,
        vec![canonical_b]
    );
}

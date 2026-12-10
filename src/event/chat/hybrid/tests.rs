//! Hybrid 外部 ACP Agent 运行时端到端测试：共用夹具、快照注入与退出回收。

mod elicitation;
mod external_verify;
mod lifecycle;
mod model;
mod permissions;
mod pool_and_lru;
mod wait;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use super::snapshot::{external_reference_blocks, known_external_lines};
use super::*;
use crate::app::state::{AppState, LxEntry, RequestKey};
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    ExternalAgentCatalogEntry, ExternalAgentStatus, HybridOp, HybridOutcome,
};
use crate::db::Database;
use crate::db::chat::ModelSnapshot;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{ChatStreams, handle_agent_host_event};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) struct HybridFixture {
    root: PathBuf,
    workspace: PathBuf,
    pub(super) script_path: PathBuf,
    marker_path: PathBuf,
    remote_default_path: PathBuf,
}

impl HybridFixture {
    pub(super) fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "lx-hybrid-event-test-{}-{label}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let workspace = root.join("ws");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        let marker_path = root.join("marker.log");
        let remote_default_path = root.join("remote_default.txt");
        let py_path = root.join("mock_acp.py");
        let sh_path = root.join("mock_opencode.sh");

        let py_script = format!(
            r#"import json, os, select, signal, subprocess, sys, time

MARKER = {marker:?}
REMOTE_DEFAULT_FILE = {remote_default:?}

def record(line):
    with open(MARKER, "a") as f:
        f.write(line + "\n")

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def send_update(sid, update):
    send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": sid, "update": update}}}})

def model_config(current):
    return {{
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current,
        "options": [
            {{"value": "openai/gpt-5", "name": "GPT-5"}},
            {{"value": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4"}},
        ],
    }}

def effort_config(current):
    return {{
        "id": "effort",
        "name": "Thinking",
        "category": "thought_level",
        "type": "select",
        "currentValue": current,
        "options": [],
    }}

def read_remote_default():
    if os.path.exists(REMOTE_DEFAULT_FILE):
        with open(REMOTE_DEFAULT_FILE, "r") as f:
            return f.read().strip()
    return ""

def ask_permission(sid, rpc_id, tc_id, title, kind, raw_input=None):
    send({{
        "jsonrpc": "2.0",
        "id": rpc_id,
        "method": "session/request_permission",
        "params": {{
            "sessionId": sid,
            "toolCall": {{
                "toolCallId": tc_id,
                "title": title,
                "kind": kind,
                "rawInput": raw_input or {{}},
            }},
            "options": [
                {{"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"}},
                {{"optionId": "allow_always", "name": "Allow always", "kind": "allow_always"}},
                {{"optionId": "reject_once", "name": "Reject once", "kind": "reject_once"}},
            ],
        }},
    }})
    line = sys.stdin.readline()
    if not line:
        return "eof:none"
    resp = json.loads(line.strip())
    outcome = resp.get("result", {{}}).get("outcome", {{}})
    return f"{{outcome.get('outcome', 'none')}}:{{outcome.get('optionId', 'none')}}"

def ask_elicitation(sid, rpc_id, params):
    send({{
        "jsonrpc": "2.0",
        "id": rpc_id,
        "method": "elicitation/create",
        "params": params,
    }})
    line = sys.stdin.readline()
    if not line:
        return {{"action": "eof"}}
    resp = json.loads(line.strip())
    return resp.get("result", {{}})

loaded_session = None
session_counter = 0
current_model = ""
current_effort = "default"
held_prompts = {{}}

while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rpc_id = msg.get("id")
    params = msg.get("params") or {{}}

    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {{
                "protocolVersion": 1,
                "agentCapabilities": {{
                    "loadSession": True,
                    "sessionCapabilities": {{"close": {{}}}},
                }},
                "agentInfo": {{"name": "MockOpenCode", "version": "2.2.7"}},
            }},
        }})
    elif method == "session/new":
        session_counter += 1
        sid = f"ses_mock_{{session_counter}}"
        current_model = read_remote_default()
        current_effort = "default"
        record(f"new:{{sid}}")
        send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"sessionId": sid, "configOptions": [model_config(current_model)]}}}})
    elif method == "session/load":
        sid = params.get("sessionId", "")
        loaded_session = sid
        current_model = read_remote_default()
        current_effort = "default"
        record(f"load:{{sid}}")
        if current_model:
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"configOptions": [model_config(current_model)]}}}})
        else:
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{}}}})
    elif method == "session/set_config_option":
        cid = params.get("configId", "model")
        value = params.get("value", "")
        if cid == "model":
            if value == "reject/model" or chr(35) in value:
                send({{
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "error": {{"code": -32602, "message": f"Invalid params: model not found: {{value}}"}},
                }})
            else:
                current_model = value
                record(f"set_model:{{value}}")
                send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"configOptions": [model_config(current_model), effort_config(current_effort)]}}}})
        elif cid == "effort":
            current_effort = value
            record(f"set_effort:{{value}}")
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"configOptions": [model_config(current_model), effort_config(current_effort)]}}}})
        else:
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"configOptions": [model_config(current_model)]}}}})
    elif method == "session/prompt":
        sid = params.get("sessionId", "")
        text = params.get("prompt", [{{}}])[0].get("text", "")
        if text == "normal":
            send_update(sid, {{"sessionUpdate": "agent_thought_chunk", "content": {{"type": "text", "text": "analyzing task"}}}})
            send_update(sid, {{
                "sessionUpdate": "tool_call",
                "toolCallId": "tc_1",
                "title": "Read Cargo.toml",
                "kind": "read",
                "status": "in_progress",
            }})
            send_update(sid, {{
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc_1",
                "status": "completed",
                "content": [{{"type": "content", "content": {{"type": "text", "text": "package ok"}}}}],
            }})
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "report: task complete"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "config_update":
            send_update(sid, {{
                "sessionUpdate": "config_option_update",
                "configOptions": [model_config("anthropic/claude-sonnet-4")],
            }})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "config_update_effort":
            send_update(sid, {{
                "sessionUpdate": "config_option_update",
                "configOptions": [model_config("anthropic/claude-sonnet-4"), effort_config("high")],
            }})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text.startswith("followup:"):
            suffix = text[len("followup:"):]
            prefix = f"loaded={{loaded_session}}:" if loaded_session else ""
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"{{prefix}}ack={{suffix}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "hold":
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "partial before interrupt"}}}})
            held_prompts[sid] = rpc_id
        elif text.startswith("slow:"):
            delay_s = float(text.split(":", 1)[1])
            deadline = time.monotonic() + delay_s
            cancelled = False
            while time.monotonic() < deadline:
                rem = max(0.01, deadline - time.monotonic())
                ready, _, _ = select.select([sys.stdin], [], [], min(0.05, rem))
                if ready:
                    raw2 = sys.stdin.readline()
                    if not raw2:
                        cancelled = True
                        break
                    msg2 = json.loads(raw2.strip())
                    if msg2.get("method") == "session/cancel":
                        send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "cancelled"}}}})
                        cancelled = True
                        break
                    elif msg2.get("method") == "session/close":
                        send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "cancelled"}}}})
                        send({{"jsonrpc": "2.0", "id": msg2.get("id"), "result": {{}}}})
                        sys.exit(0)
            if not cancelled:
                send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "slow finished"}}}})
                send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "perm_write":
            res = ask_permission(sid, "perm_w1", "tc_w1", "Edit src/main.rs", "edit", {{"path": "src/main.rs"}})
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"perm_write={{res}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "perm_read":
            res = ask_permission(sid, "perm_r1", "tc_r1", "Read README.md", "read", {{"path": "README.md"}})
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"perm_read={{res}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "perm_two_writes":
            r1 = ask_permission(sid, "perm_tw1", "tc_tw1", "Edit a.rs", "edit", {{"path": "a.rs"}})
            r2 = ask_permission(sid, "perm_tw2", "tc_tw2", "Edit b.rs", "edit", {{"path": "b.rs"}})
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"perm1={{r1}};perm2={{r2}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "elicit_form":
            res = ask_elicitation(sid, "el_f1", {{
                "sessionId": sid,
                "mode": "form",
                "message": "Choose target environment",
                "requestedSchema": {{
                    "type": "object",
                    "properties": {{
                        "env": {{
                            "type": "string",
                            "title": "Environment",
                            "oneOf": [
                                {{"const": "staging", "title": "Staging"}},
                                {{"const": "prod", "title": "Production"}},
                            ],
                        }},
                        "env_custom": {{"type": "string"}},
                    }},
                }},
            }})
            action = res.get("action", "none")
            content = json.dumps(res.get("content", {{}}), sort_keys=True)
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"elicit_form={{action}}:{{content}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "elicit_url":
            res = ask_elicitation(sid, "el_u1", {{
                "sessionId": sid,
                "mode": "url",
                "elicitationId": "oauth-login-1",
                "url": "https://auth.example.com/authorize?code=123",
                "message": "Authorize external tool access",
            }})
            action = res.get("action", "none")
            if action == "accept":
                send({{"jsonrpc": "2.0", "method": "elicitation/complete", "params": {{"elicitationId": "oauth-login-1"}}}})
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"elicit_url={{action}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
        elif text == "stubborn":
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
            while True:
                time.sleep(1)
        else:
            send_update(sid, {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"echo:{{text}}"}}}})
            send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{"stopReason": "end_turn"}}}})
    elif method == "session/cancel":
        sid = params.get("sessionId", "")
        record("cancel")
        pending_id = held_prompts.pop(sid, None)
        if pending_id is not None:
            send({{"jsonrpc": "2.0", "id": pending_id, "result": {{"stopReason": "cancelled"}}}})
    elif method == "session/close":
        sid = params.get("sessionId", "")
        pending_id = held_prompts.pop(sid, None)
        if pending_id is not None:
            send({{"jsonrpc": "2.0", "id": pending_id, "result": {{"stopReason": "cancelled"}}}})
        record("close")
        send({{"jsonrpc": "2.0", "id": rpc_id, "result": {{}}}})
"#,
            marker = marker_path.to_string_lossy(),
            remote_default = remote_default_path.to_string_lossy()
        );
        std::fs::write(&py_path, py_script).expect("write mock_acp.py");

        let sh_script = format!(
            "#!/bin/sh\nexec python3 -u \"{}\" \"$@\"\n",
            py_path.to_string_lossy()
        );
        std::fs::write(&sh_path, sh_script).expect("write mock_opencode.sh");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sh_path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod script");
        }

        Self {
            root,
            workspace,
            script_path: sh_path,
            marker_path,
            remote_default_path,
        }
    }

    pub(super) fn set_remote_default_model(&self, model: &str) {
        std::fs::write(&self.remote_default_path, model).expect("write remote default");
    }

    pub(super) fn db_path(&self) -> PathBuf {
        self.root.join("lx.db")
    }

    pub(super) fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub(super) fn database(&self) -> Database {
        let db = Database::open(&self.db_path()).expect("open db");
        db.trust_workspace(&self.workspace, "ws").expect("trust");
        db
    }

    pub(super) fn reopen(&self) -> Database {
        Database::open(&self.db_path()).expect("reopen db")
    }

    pub(super) fn mock_catalog(&self) -> Vec<ExternalAgentCatalogEntry> {
        vec![ExternalAgentCatalogEntry {
            id: "opencode".to_string(),
            display_name: "OpenCode".to_string(),
            description: "Mock OpenCode ACP agent".to_string(),
            installed: true,
            cli_installed: true,
            requires_adapter: false,
            command: Some("opencode".to_string()),
            binary_path: Some(self.script_path.clone()),
            default_model: None,
            has_configured_default: false,
            available_models: Vec::new(),
            model_variants: std::collections::BTreeMap::new(),
        }]
    }

    pub(super) fn markers(&self) -> String {
        std::fs::read_to_string(&self.marker_path).unwrap_or_default()
    }
}

impl Drop for HybridFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(super) fn setup_harness(
    fixture: &HybridFixture,
) -> (
    AppState,
    RequestKey,
    Persistence,
    ChatStreams,
    mpsc::UnboundedSender<AppEvent>,
    mpsc::UnboundedReceiver<AppEvent>,
) {
    let db = fixture.database();
    let committed = db
        .begin_turn(
            fixture.workspace(),
            None,
            "hybrid parent turn",
            &ModelSnapshot {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
        )
        .expect("begin parent turn");

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.entry = LxEntry::Hybrid;
        target.lx.chat.session_id = Some(committed.session_id.clone());
    }

    let key = RequestKey {
        pane,
        session: committed.session_id,
        generation: 1,
    };

    let (tx, rx) = mpsc::unbounded_channel::<AppEvent>();
    let mut streams = ChatStreams::default();
    streams.set_event_sender(tx.clone());
    streams
        .db_workspaces
        .insert(key.clone(), fixture.workspace().to_path_buf());
    streams.hybrid.catalog_override = Some(fixture.mock_catalog());
    (state, key, Persistence::with_database(db), streams, tx, rx)
}

pub(super) async fn run_op(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    rx: &mut mpsc::UnboundedReceiver<AppEvent>,
    op: HybridOp,
) -> Result<HybridOutcome, HostError> {
    let (reply_tx, mut reply_rx) = oneshot::channel();
    handle_hybrid_op_with_call(
        state,
        streams,
        persistence,
        key.clone(),
        "call-test",
        op,
        reply_tx,
    );
    // 重负载（并行测试 / 其他 cargo 构建）下 mock Python 进程启动可能超过 5s，
    // 超时只用于兜底挂死，不参与语义断言。
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(res) = reply_rx.try_recv() {
                return res;
            }
            tokio::select! {
                res = &mut reply_rx => return res.expect("reply channel closed"),
                Some(ev) = rx.recv() => {
                    dispatch_test_event(state, streams, persistence, ev);
                }
            }
        }
    })
    .await
    .expect("hybrid op timed out")
}

pub(super) fn dispatch_test_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    ev: AppEvent,
) {
    match ev {
        AppEvent::HybridAcp(acp_ev) => {
            handle_acp_event(state, streams, persistence, acp_ev);
        }
        AppEvent::AgentHost(host_ev) => {
            handle_agent_host_event(state, streams, persistence, host_ev);
        }
        _ => {}
    }
}

pub(super) async fn drain_events_briefly(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    rx: &mut mpsc::UnboundedReceiver<AppEvent>,
    ms: u64,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            maybe = rx.recv() => match maybe {
                Some(ev) => dispatch_test_event(state, streams, persistence, ev),
                None => break,
            }
        }
    }
}

#[tokio::test]
async fn shutdown_all_for_exit_kills_stubborn_process_groups() {
    let fixture = HybridFixture::new("shutdown-stubborn");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Stubborn worker".into(),
            task: "stubborn".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn stubborn");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("unexpected {other:?}"),
    };

    drain_events_briefly(&mut state, &mut streams, &persistence, &mut rx, 100).await;
    let pid = streams
        .hybrid
        .runs
        .get(&agent_id)
        .and_then(|h| h.client.pid())
        .expect("stubborn pid");
    assert!(crate::platform::process_group_has_members(pid));

    tokio::time::timeout(
        Duration::from_secs(4),
        shutdown_all_for_exit(&mut streams, None),
    )
    .await
    .expect("shutdown_all_for_exit must honor bounded timeout");
    assert!(streams.hybrid.runs.is_empty());

    for _ in 0..30 {
        if !crate::platform::process_group_has_members(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pid),
        "stubborn process group {pid} must be completely killed"
    );
}

#[test]
fn snapshot_generates_external_reference_blocks_and_summary() {
    let catalog = vec![
        ExternalAgentCatalogEntry {
            id: "opencode".into(),
            display_name: "OpenCode".into(),
            description: "OpenCode ACP coding agent".into(),
            installed: true,
            cli_installed: true,
            requires_adapter: false,
            command: Some("opencode".into()),
            binary_path: Some(PathBuf::from("/usr/local/bin/opencode")),
            default_model: None,
            has_configured_default: false,
            available_models: Vec::new(),
            model_variants: std::collections::BTreeMap::new(),
        },
        ExternalAgentCatalogEntry {
            id: "missing".into(),
            display_name: "Missing".into(),
            description: "Missing CLI".into(),
            installed: false,
            cli_installed: false,
            requires_adapter: false,
            command: None,
            binary_path: None,
            default_model: None,
            has_configured_default: false,
            available_models: Vec::new(),
            model_variants: std::collections::BTreeMap::new(),
        },
    ];
    let runs = vec![
        ExternalAgentRunView {
            agent_id: "ext-live-1".into(),
            provider: "opencode".into(),
            acp_session_id: "ses_1".into(),
            title: "Refactor parser".into(),
            cwd: "/ws".into(),
            model: None,
            status: ExternalAgentStatus::Idle,
            started_at_ms: 100,
            last_active_at_ms: None,
            completed_at_ms: None,
            live_activity: None,
            last_report: Some("Done parsing".into()),
            error_message: None,
            chat: crate::app::state::LxChat::new(),
            available_models: Vec::new(),
            waiting_interaction: None,
            wait_pending_delivery: false,
        },
        ExternalAgentRunView {
            agent_id: "ext-done-2".into(),
            provider: "opencode".into(),
            acp_session_id: "ses_2".into(),
            title: "Closed task".into(),
            cwd: "/ws".into(),
            model: None,
            status: ExternalAgentStatus::Completed,
            started_at_ms: 200,
            last_active_at_ms: None,
            completed_at_ms: Some(300),
            live_activity: None,
            last_report: Some("Finished".into()),
            error_message: None,
            chat: crate::app::state::LxChat::new(),
            available_models: Vec::new(),
            waiting_interaction: None,
            wait_pending_delivery: false,
        },
    ];

    let draft = "Use @[refer-external](opencode) and follow up @[refer-external](ext-live-1:opencode) and @[refer-external](opencode:provider/model-a) and @[refer-external](missing)";
    let blocks = external_reference_blocks(draft, &catalog, &runs);
    assert_eq!(blocks.len(), 4);
    assert!(blocks[0].contains("<external_agent_reference>"));
    assert!(blocks[0].contains("kind: provider"));
    assert!(blocks[0].contains("action=\"spawn\""));
    assert!(blocks[1].contains("kind: active_instance"));
    assert!(blocks[1].contains("action=\"send\""));
    assert!(blocks[1].contains("target=\"ext-live-1\""));
    assert!(blocks[2].contains("kind: provider"));
    assert!(blocks[2].contains("model: provider/model-a"));
    assert!(blocks[2].contains("model=\"provider/model-a\""));
    assert!(blocks[3].contains("installed: false"));

    let fixture = HybridFixture::new("snapshot-summary");
    let (mut state, key, persistence, mut streams, _tx, _rx) = setup_harness(&fixture);
    let db = persistence.database().expect("db");
    db.upsert_external_run(
        fixture.workspace(),
        &crate::db::chat::ExternalRunRecord {
            agent_id: "ext-db-1".into(),
            workspace_id: String::new(),
            parent_session_id: key.session.clone(),
            provider: "opencode".into(),
            acp_session_id: "ses_db_1".into(),
            title: "Audit tests".into(),
            cwd: "/ws".into(),
            model: None,
            status: "idle".into(),
            last_report: Some("All green".into()),
            error_message: None,
            transcript_json: "[]".into(),
            created_at_ms: 100,
            updated_at_ms: 100,
            completed_at_ms: None,
        },
    )
    .expect("seed db run");

    let summary = known_external_lines(&streams, Some(db), Some(fixture.workspace()), &key.session)
        .expect("summary present");
    assert!(summary.contains("<external_agents>"));
    assert!(summary.contains("id=ext-db-1 provider=opencode status=completed"));
    assert!(summary.contains("Audit tests"));

    assert!(handle_load_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
    ));
    assert_eq!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .external_agents
            .runs
            .len(),
        1
    );
}

#[test]
fn set_external_default_model_rolls_back_optimistic_catalog_on_error_and_reloads() {
    let fixture = HybridFixture::new("p2-4-rollback-reload");
    let (mut state, key, _persistence, mut streams, _tx, _rx) = setup_harness(&fixture);

    let mut defaults = HashMap::new();
    defaults.insert("opencode".to_string(), "openai/gpt-5".to_string());
    streams.hybrid.configured_defaults = Some(defaults);

    // 模拟 UI 层已乐观把默认模型改成非法含控制字符的值。
    let mut optimistic = fixture.mock_catalog();
    optimistic[0].default_model = Some("bad\nmodel".to_string());
    optimistic[0].has_configured_default = true;
    state
        .pane_mut_anywhere(key.pane)
        .expect("pane")
        .lx
        .set_mention_external_catalog(optimistic);

    assert!(handle_set_external_default_model(
        &mut state,
        &mut streams,
        key.pane,
        "opencode",
        "bad\nmodel",
    ));

    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(
        pane.lx.mention_external_catalog()[0]
            .default_model
            .as_deref(),
        Some("openai/gpt-5"),
        "failed save must roll back optimistic catalog mutation"
    );
    assert!(pane.lx.toast.is_some());

    reload_configured_defaults(&mut state, &mut streams);
    assert!(streams.hybrid.configured_defaults.is_none());
}

#[tokio::test]
async fn shutdown_all_for_exit_persists_idle_completed_and_running_interrupted() {
    let fixture = HybridFixture::new("exit-persist-terminal");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. Spawn 并等待第一个实例进入 idle。
    let idle_spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Idle on exit".into(),
            task: "quick:done".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn idle");
    let HybridOutcome::Spawned {
        agent_id: idle_id, ..
    } = idle_spawned
    else {
        panic!("expected Spawned");
    };
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![idle_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait idle");

    let idle_last_active = streams
        .hybrid
        .runs
        .get(&idle_id)
        .expect("idle handle")
        .last_active_at_ms;
    assert!(
        streams
            .hybrid
            .runs
            .get(&idle_id)
            .expect("idle handle")
            .idle_since
            .is_some()
    );

    // 2. Spawn 第二个实例保持 running。
    let running_spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Running on exit".into(),
            task: "hold".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn running");
    let HybridOutcome::Spawned {
        agent_id: running_id,
        ..
    } = running_spawned
    else {
        panic!("expected Spawned");
    };
    assert_eq!(
        streams.hybrid.runs.get(&running_id).map(|h| h.status),
        Some(ExternalAgentStatus::Running)
    );

    // 3. 退出收割：DB 中 idle → completed（冻结在 last_active_at_ms），running → interrupted。
    let released = shutdown_all_for_exit(&mut streams, Some(&persistence)).await;
    assert_eq!(released, 2);
    assert!(streams.hybrid.runs.is_empty());

    let db = fixture.reopen();
    let idle_rec = db
        .get_external_run(fixture.workspace(), &key.session, &idle_id)
        .expect("db")
        .expect("idle record");
    assert_eq!(idle_rec.status, "completed");
    assert_eq!(idle_rec.completed_at_ms, Some(idle_last_active));

    let running_rec = db
        .get_external_run(fixture.workspace(), &key.session, &running_id)
        .expect("db")
        .expect("running record");
    assert_eq!(running_rec.status, "interrupted");
    assert!(running_rec.completed_at_ms.is_some());
}

#[tokio::test]
async fn load_external_agents_recovers_orphaned_idle_while_keeping_live_idle() {
    let fixture = HybridFixture::new("load-orphan-vs-live-idle");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. 在 DB 写入一条无活进程的遗留 idle 记录（模拟崩溃/旧版本遗留）。
    persistence
        .database()
        .expect("db")
        .upsert_external_run(
            fixture.workspace(),
            &crate::db::chat::ExternalRunRecord {
                agent_id: "ext-orphan-idle".into(),
                workspace_id: String::new(),
                parent_session_id: key.session.clone(),
                provider: "opencode".into(),
                acp_session_id: "ses_orphan".into(),
                title: "Orphan idle".into(),
                cwd: fixture.workspace().display().to_string(),
                model: None,
                status: "idle".into(),
                last_report: Some("Old done".into()),
                error_message: None,
                transcript_json: "[]".into(),
                created_at_ms: 1_000,
                updated_at_ms: 1_500,
                completed_at_ms: None,
            },
        )
        .expect("seed orphan idle");

    // 2. 同会话再起一个真实活进程并跑到 idle。
    let live_spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Live idle".into(),
            task: "quick:live".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn live");
    let HybridOutcome::Spawned {
        agent_id: live_id, ..
    } = live_spawned
    else {
        panic!("expected Spawned");
    };
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![live_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait live");

    // 3. 重新加载会话列表：遗留 idle 必须收口为 completed 并冻结在 1500；活 idle 保持 idle。
    assert!(handle_load_external_agents(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &key.session,
    ));

    let runs = &state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .external_agents
        .runs;
    let orphan = runs
        .iter()
        .find(|r| r.agent_id == "ext-orphan-idle")
        .expect("orphan view");
    assert_eq!(orphan.status, ExternalAgentStatus::Completed);
    assert_eq!(orphan.completed_at_ms, Some(1_500));

    let live = runs
        .iter()
        .find(|r| r.agent_id == live_id)
        .expect("live view");
    assert_eq!(live.status, ExternalAgentStatus::Idle);
    assert_eq!(live.completed_at_ms, None);

    // 验证 DB 中遗留记录也已同步落盘。
    let orphan_db = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, "ext-orphan-idle")
        .expect("db")
        .expect("orphan record");
    assert_eq!(orphan_db.status, "completed");
    assert_eq!(orphan_db.completed_at_ms, Some(1_500));

    shutdown_all_for_exit(&mut streams, Some(&persistence)).await;
}

#[tokio::test]
async fn idle_ttl_reaps_expired_external_agent_freezes_time_and_allows_resume() {
    let fixture = HybridFixture::new("idle-ttl-reap");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. Spawn 并等待进入 idle。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Idle TTL".into(),
            task: "quick:ttl".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn");
    let HybridOutcome::Spawned { agent_id, .. } = spawned else {
        panic!("expected Spawned");
    };
    let _ = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait");

    let (idle_since, last_active_at_ms, pid_before_reap) = {
        let handle = streams.hybrid.runs.get(&agent_id).expect("idle handle");
        (
            handle.idle_since.expect("idle_since set"),
            handle.last_active_at_ms,
            handle.client.pid().expect("child pid"),
        )
    };
    assert_eq!(
        next_idle_reap_deadline(&streams),
        Some(idle_since + EXTERNAL_IDLE_TTL)
    );

    // 未到阈值不回收。
    assert!(!stream::reap_idle_external_agents_with_ttl(
        &mut state,
        &mut streams,
        &persistence,
        idle_since + Duration::from_secs(60),
        EXTERNAL_IDLE_TTL,
    ));
    assert!(streams.hybrid.runs.contains_key(&agent_id));

    // 超过 15 分钟阈值后自动关闭：移除句柄、UI/DB 变 completed 并冻结在 last_active_at_ms、进程组退出。
    assert!(stream::reap_idle_external_agents_with_ttl(
        &mut state,
        &mut streams,
        &persistence,
        idle_since + EXTERNAL_IDLE_TTL,
        EXTERNAL_IDLE_TTL,
    ));
    assert!(!streams.hybrid.runs.contains_key(&agent_id));
    assert!(next_idle_reap_deadline(&streams).is_none());

    let ui_run = state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .external_agents
        .by_agent(&agent_id)
        .expect("ui run");
    assert_eq!(ui_run.status, ExternalAgentStatus::Completed);
    assert_eq!(ui_run.completed_at_ms, Some(last_active_at_ms));

    let db_run = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("db")
        .expect("record");
    assert_eq!(db_run.status, "completed");
    assert_eq!(db_run.completed_at_ms, Some(last_active_at_ms));

    for _ in 0..80 {
        if !crate::platform::process_group_has_members(pid_before_reap) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pid_before_reap),
        "reaped external ACP process group must exit"
    );

    // 2. 自动关闭后依然可以通过 resume 重新拉起恢复上下文。
    let resumed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Resume {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("resume after idle reap");
    assert!(matches!(
        resumed,
        HybridOutcome::Resumed { status, .. } if status == "idle"
    ));
    assert!(
        streams
            .hybrid
            .runs
            .get(&agent_id)
            .expect("resumed handle")
            .idle_since
            .is_some()
    );

    shutdown_all_for_exit(&mut streams, Some(&persistence)).await;
}

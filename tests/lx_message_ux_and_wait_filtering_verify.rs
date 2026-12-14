//! Real PTY E2E verification tests (V1–V8) for `lx` message UX, narrow jump-to-bottom,
//! Plan card cleanup, single-hop merged switch cards, `wait_agent` filtering,
//! streaming ordered pending actions (`Model`/`Permission`/`Usage`/`Shell`) in `steer_strip`,
//! LIFO `Esc` recall, and FIFO post-turn execution.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::index::{Column, Line};
use lx_tui::chat::agent::ModelIdentity;
use lx_tui::chat::plan::{PlanSnapshot, PlanStep, PlanStepStatus};
use lx_tui::db::Database;
use lx_tui::db::chat::{
    ChatPart, CwdSwitchCommit, CwdSwitchSource, ModelSnapshot, ModelSwitchCommit,
    PermissionSwitchCommit, ToolCallResult, TurnOutcome, Usage,
};
use lx_tui::terminal::Terminal;
use lx_tui::ui::text;
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(12);
const STRIPPED_ENV: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "LX_TUI_PANE",
    "LX_ENV",
];

struct IsolatedEnv {
    root: PathBuf,
    home: PathBuf,
    ws: PathBuf,
    db_path: PathBuf,
}

impl IsolatedEnv {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let raw_root = std::env::temp_dir().join(format!(
            "lx-ux-wait-e2e-{}-{label}-{nanos:x}-{seq:x}",
            std::process::id()
        ));
        std::fs::create_dir_all(&raw_root).expect("create temp root");
        let root = std::fs::canonicalize(&raw_root).expect("canonical temp root");
        let (home, ws, db_dir) = (root.join("home"), root.join("home/ws"), root.join("db"));
        std::fs::create_dir_all(&ws).expect("create workspace");
        std::fs::create_dir_all(&db_dir).expect("create db dir");
        let home = std::fs::canonicalize(&home).expect("canonical home");
        let ws = std::fs::canonicalize(&ws).expect("canonical ws");
        let db_path = std::fs::canonicalize(&db_dir)
            .expect("canonical db dir")
            .join("lx.db");

        let db = Database::open(&db_path).expect("open isolated db");
        db.trust_workspace(&ws, "ws").expect("trust workspace");
        drop(db);
        Self {
            root,
            home,
            ws,
            db_path,
        }
    }

    fn write_ai_config(&self, base_url: &str) {
        let dir = self.home.join(".lx-t-dev/config");
        std::fs::create_dir_all(&dir).expect("create ai config dir");
        let cfg = serde_json::to_string_pretty(&json!({
            "ai": {
                "enabled_providers": ["mock"],
                "providers": {
                    "mock": {
                        "id": "mock", "type": "openai-compatible", "name": "Mock",
                        "options": { "apiKey": "mock-key", "baseURL": format!("{base_url}/v1") },
                        "models": { "mock-1": { "id": "mock-1", "name": "mock-1" } }
                    }
                },
                "defaultModel": { "provider": "mock", "model": "mock-1" }
            }
        }))
        .expect("serialize ai.json");
        lx_tui::config::ai::parse_ai(&cfg).expect("valid ai.json");
        std::fs::write(dir.join("ai.json"), cfg).expect("write ai.json");
    }

    fn write_ai_config_with_variants(&self, base_url: &str) {
        let dir = self.home.join(".lx-t-dev/config");
        std::fs::create_dir_all(&dir).expect("create ai config dir");
        let cfg = serde_json::to_string_pretty(&json!({
            "ai": {
                "enabled_providers": ["mock"],
                "providers": {
                    "mock": {
                        "id": "mock", "type": "openai-compatible", "name": "Mock",
                        "options": { "apiKey": "mock-key", "baseURL": format!("{base_url}/v1") },
                        "models": {
                            "model-a": {
                                "id": "model-a",
                                "name": "Model Alpha",
                                "variants": {
                                    "low": { "reasoningEffort": "low" },
                                    "high": { "reasoningEffort": "high" }
                                },
                                "variant": "low"
                            }
                        }
                    }
                },
                "defaultModel": { "provider": "mock", "model": "model-a", "variant": "low" }
            }
        }))
        .expect("serialize ai.json");
        lx_tui::config::ai::parse_ai(&cfg).expect("valid ai.json");
        std::fs::write(dir.join("ai.json"), cfg).expect("write ai.json");
    }

    fn open_db(&self) -> Database {
        Database::open(&self.db_path).expect("open isolated db")
    }

    fn env_pairs(&self) -> [(&'static str, PathBuf); 10] {
        [
            ("TERM", PathBuf::from("xterm-256color")),
            ("HOME", self.home.clone()),
            ("XDG_CONFIG_HOME", self.home.join(".config")),
            ("XDG_DATA_HOME", self.home.join(".local/share")),
            ("XDG_CACHE_HOME", self.home.join(".cache")),
            ("XDG_STATE_HOME", self.home.join(".local/state")),
            ("PATH", PathBuf::from("/usr/bin:/bin")),
            ("LX_TUI_DB_PATH", self.db_path.clone()),
            ("LX_TUI_ENV", PathBuf::from("dev")),
            ("NO_PROXY", PathBuf::from("127.0.0.1,localhost")),
        ]
    }

    fn run_lx(&self, args: &[&str]) -> std::process::Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lx"));
        cmd.args(args).current_dir(&self.ws);
        for (k, v) in self.env_pairs() {
            cmd.env(k, v);
        }
        for var in STRIPPED_ENV {
            cmd.env_remove(var);
        }
        cmd.output().expect("spawn lx cli")
    }
}

impl Drop for IsolatedEnv {
    fn drop(&mut self) {
        for _ in 0..10 {
            if !self.root.exists() || std::fs::remove_dir_all(&self.root).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn text_part(position: i64, content: &str) -> ChatPart {
    ChatPart {
        position,
        kind: "text".into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn default_model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "mock".into(),
        model: "mock-1".into(),
        variant: None,
    }
}

fn finish_text_turn(
    env: &IsolatedEnv,
    user: &str,
    assistant: &str,
    model: &ModelSnapshot,
) -> String {
    let db = env.open_db();
    let turn = db
        .begin_turn(&env.ws, None, user, model)
        .expect("begin turn");
    db.finish(
        &env.ws,
        &turn.assistant_message_id,
        &[text_part(0, assistant)],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish turn");
    turn.session_id
}

struct PtyApp {
    child: Box<dyn Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    emulator: Arc<Mutex<Terminal>>,
}

impl PtyApp {
    fn spawn_session(env: &IsolatedEnv, session_id: &str, cols: u16, rows: u16) -> Self {
        Self::spawn_args(env, &["chat", "--session", session_id], cols, rows)
    }

    fn spawn_chat(env: &IsolatedEnv, cols: u16, rows: u16) -> Self {
        Self::spawn_args(env, &["chat"], cols, rows)
    }

    fn spawn_args(env: &IsolatedEnv, args: &[&str], cols: u16, rows: u16) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_lx"));
        command.args(args);
        command.cwd(&env.ws);
        for (k, v) in env.env_pairs() {
            command.env(k, v);
        }
        for var in STRIPPED_ENV {
            command.env_remove(var);
        }
        command.env("LX_TUI_PANE", "1");
        let child = pair.slave.spawn_command(command).expect("spawn lx chat");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().expect("pty writer")));
        let emulator = Arc::new(Mutex::new(Terminal::new(cols, rows)));

        let (sink, reply_writer) = (Arc::clone(&emulator), Arc::clone(&writer));
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                let responses = sink.lock().unwrap().feed(&buffer[..n]);
                if !responses.is_empty()
                    && let Ok(mut w) = reply_writer.lock()
                {
                    let _ = w.write_all(&responses);
                    let _ = w.flush();
                }
            }
        });
        Self {
            child,
            writer,
            emulator,
        }
    }

    fn send(&self, bytes: &[u8]) {
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(bytes).expect("write pty");
        writer.flush().expect("flush pty");
    }

    fn screen(&self) -> String {
        let terminal = self.emulator.lock().unwrap();
        let grid = terminal.grid();
        let (cols, rows) = (
            usize::from(terminal.size().cols),
            usize::from(terminal.size().rows),
        );
        let mut out = String::with_capacity(rows * (cols + 1));
        for row in 0..rows {
            for col in 0..cols {
                out.push(grid[Line(row as i32)][Column(col)].c);
            }
            out.push('\n');
        }
        out
    }

    fn find(&self, needle: &str) -> Option<(u16, u16)> {
        let width = needle.chars().count();
        for (row, line) in self.screen().lines().enumerate() {
            if let Some(byte_index) = line.find(needle) {
                let col = line[..byte_index].chars().count() + width / 2;
                return Some((col as u16, row as u16));
            }
        }
        None
    }

    fn click_pos(&self, col: u16, row: u16) {
        let (x, y) = (col + 1, row + 1);
        self.send(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes());
    }

    fn scroll_up(&self, col: u16, row: u16, steps: usize) {
        self.send(format!("\x1b[<64;{col};{row}M").repeat(steps).as_bytes());
    }

    fn must_until(&self, desc: &str, mut pred: impl FnMut(&str) -> bool) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if pred(&self.screen()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        panic!("timed out waiting for ({desc})\n{}", self.screen());
    }
    fn must_wait(&self, needle: &str) {
        self.must_until(needle, |s| s.contains(needle));
    }
    fn must_gone(&self, needle: &str) {
        self.must_until(needle, |s| !s.contains(needle));
    }
}

impl Drop for PtyApp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type ChatHandler = Arc<dyn Fn(&Value) -> String + Send + Sync>;

struct MockServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(handler: impl Fn(&Value) -> String + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base_url = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("addr").port()
        );
        let (stop, handler): (_, ChatHandler) =
            (Arc::new(AtomicBool::new(false)), Arc::new(handler));
        let stop_ref = Arc::clone(&stop);
        let accept_thread = std::thread::spawn(move || {
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        std::thread::spawn(move || handle_http_connection(stream, &handler));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url,
            stop,
            accept_thread: Some(accept_thread),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

fn handle_http_connection(mut stream: TcpStream, handler: &ChatHandler) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some((method, target, body)) = read_http_request(&mut stream) else {
        return;
    };
    let (status, ct, payload) = if method == "GET" && target.ends_with("/models") {
        ("200 OK", "application/json", r#"{"object":"list","data":[{"id":"mock-1","object":"model","created":0,"owned_by":"mock"}]}"#.to_string())
    } else if method == "POST" && target.ends_with("/chat/completions") {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let sse = if parsed.get("tools").is_none() {
            sse_text_response("cannot generate title")
        } else {
            handler(&parsed)
        };
        ("200 OK", "text/event-stream", sse)
    } else {
        ("404 Not Found", "text/plain", "not found".to_string())
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(payload.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let (mut buf, mut tmp) = (Vec::new(), [0u8; 4096]);
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    };
    let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_text.lines();
    let mut parts = lines.next()?.split_whitespace();
    let (method, target) = (parts.next()?.to_string(), parts.next()?.to_string());
    let content_length = lines
        .find_map(|line| {
            let (name, val) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| val.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    Some((
        method,
        target,
        buf[body_start..(body_start + content_length).min(buf.len())].to_vec(),
    ))
}

fn sse_text_response(content: &str) -> String {
    let c1 = json!({ "choices": [{ "delta": { "content": content } }] });
    let c2 = json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 10, "completion_tokens": 5 } });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
}

fn sse_tool_call_response(call_id: &str, name: &str, arguments_json: &str) -> String {
    let (p1, p2) = arguments_json.split_at(arguments_json.len() / 2);
    let c1 = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": call_id, "type": "function", "function": { "name": name, "arguments": p1 } }] }, "finish_reason": null }] });
    let c2 = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": p2 } }] }, "finish_reason": null }] });
    let c3 = json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] });
    let c4 = json!({ "choices": [], "usage": { "prompt_tokens": 12, "completion_tokens": 8 } });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: {c3}\n\ndata: {c4}\n\ndata: [DONE]\n\n")
}

fn char_col(line: &str, needle: &str) -> usize {
    let byte_idx = line
        .find(needle)
        .unwrap_or_else(|| panic!("line missing {needle:?}: {line:?}"));
    line[..byte_idx].chars().count()
}

fn first_non_space_col(line: &str) -> usize {
    line.chars()
        .position(|ch| ch != ' ')
        .unwrap_or_else(|| panic!("blank line: {line:?}"))
}

#[test]
fn v1_pty_tree_and_arrow_prefixes_wrap_with_stem_and_indent() {
    let env = IsolatedEnv::new("v1");
    let assistant_body = [
        "  ├─> [when valid] ALPHA_TOP_PART emits BETA_STEM_WRAP cleanly",
        "  └─> [when invalid] GAMMA_LAST_PART keeps DELTA_PAD_WRAP open",
        "  -> EPSILON_ARROW_START wraps cleanly into ZETA_ARROW_CONT",
        "  │ └─> ETA_NESTED_HEAD carries THETA_NESTED_CONT onward",
        "┌──────┐",
        "│ keep │",
        "└──────┘",
    ]
    .join("\n");
    let session_id = finish_text_turn(&env, "render flow tree", &assistant_body, &default_model());

    let app = PtyApp::spawn_session(&env, &session_id, 46, 28);
    app.must_wait("ALPHA_TOP_PART");
    app.must_wait("└──────┘");
    let screen = app.screen();
    let lines: Vec<&str> = screen.lines().collect();

    let tee_idx = lines
        .iter()
        .position(|l| l.contains("ALPHA_TOP_PART"))
        .expect("tee");
    let (tee_first, tee_cont) = (lines[tee_idx], lines[tee_idx + 1]);
    assert!(tee_cont.contains("BETA_STEM_WRAP"), "{screen}");
    assert_eq!(
        char_col(tee_cont, "│"),
        char_col(tee_first, "├"),
        "{screen}"
    );
    assert_eq!(
        char_col(tee_cont, "BETA_STEM_WRAP"),
        char_col(tee_first, "[when"),
        "{screen}"
    );

    let last_idx = lines
        .iter()
        .position(|l| l.contains("GAMMA_LAST_PART"))
        .expect("last");
    let (last_first, last_cont) = (lines[last_idx], lines[last_idx + 1]);
    assert!(last_cont.contains("DELTA_PAD_WRAP"), "{screen}");
    assert!(!last_cont.contains('│'), "{last_cont:?}");
    assert_eq!(
        first_non_space_col(last_cont),
        char_col(last_first, "[when"),
        "{screen}"
    );

    let arrow_idx = lines
        .iter()
        .position(|l| l.contains("EPSILON_ARROW_START"))
        .expect("arrow");
    let (arrow_first, arrow_cont) = (lines[arrow_idx], lines[arrow_idx + 1]);
    assert!(arrow_cont.contains("ZETA_ARROW_CONT"), "{screen}");
    assert!(!arrow_cont.contains('│'), "{arrow_cont:?}");
    assert_eq!(
        first_non_space_col(arrow_cont),
        char_col(arrow_first, "EPSILON_ARROW_START"),
        "{screen}"
    );

    let nested_idx = lines
        .iter()
        .position(|l| l.contains("ETA_NESTED_HEAD"))
        .expect("nested");
    let (nested_first, nested_cont) = (lines[nested_idx], lines[nested_idx + 1]);
    assert!(nested_cont.contains("THETA_NESTED_CONT"), "{screen}");
    assert_eq!(
        char_col(nested_cont, "│"),
        char_col(nested_first, "│"),
        "{screen}"
    );
    assert_eq!(
        char_col(nested_cont, "THETA_NESTED_CONT"),
        char_col(nested_first, "ETA_NESTED_HEAD"),
        "{screen}"
    );
    assert!(
        screen.contains("┌──────┐") && screen.contains("│ keep │") && screen.contains("└──────┘"),
        "closed box frame must remain intact:\n{screen}"
    );
}

#[test]
fn v2_pty_jump_to_bottom_stays_visible_at_narrow_widths_when_scrolled_up() {
    let env = IsolatedEnv::new("v2");
    let mut long_lines: Vec<String> = (1..=36).map(|i| format!("HIST_{i:02}")).collect();
    long_lines.push("TAIL_SENTINEL".into());
    let session_id = finish_text_turn(
        &env,
        "long scroll",
        &long_lines.join("\n\n"),
        &default_model(),
    );
    let full_jump = format!("{} {}", text::LX_JUMP_BOTTOM, text::LX_JUMP_BOTTOM_HINT);

    // 34x18: full `↓ jump to bottom` renders; clicking snaps back to bottom.
    let app_medium = PtyApp::spawn_session(&env, &session_id, 34, 18);
    app_medium.must_wait("TAIL_SENTINEL");
    app_medium.scroll_up(10, 6, 8);
    app_medium.must_wait(&full_jump);
    let (col, row) = app_medium.find(&full_jump).expect("full jump coords");
    app_medium.click_pos(col, row);
    app_medium.must_gone(&full_jump);
    app_medium.must_wait("TAIL_SENTINEL");
    drop(app_medium);

    // 16x18 (bar width < 17): degrades cleanly to compact `↓`, never hidden; clicking snaps back.
    let app_narrow = PtyApp::spawn_session(&env, &session_id, 16, 18);
    app_narrow.must_wait("TAIL_SENTINEL");
    app_narrow.scroll_up(6, 5, 8);
    app_narrow.must_until("compact jump arrow visible without hint", |s| {
        s.contains(text::LX_JUMP_BOTTOM) && !s.contains(text::LX_JUMP_BOTTOM_HINT)
    });
    let (col, row) = app_narrow
        .find(text::LX_JUMP_BOTTOM)
        .expect("compact ↓ coords");
    app_narrow.click_pos(col, row);
    app_narrow.must_gone(text::LX_JUMP_BOTTOM);
    app_narrow.must_wait("TAIL_SENTINEL");
}

#[test]
fn v3_pty_plan_card_omits_bottom_explanation_while_keeping_steps() {
    let env = IsolatedEnv::new("v3");
    let db = env.open_db();
    let turn = db
        .begin_turn(&env.ws, None, "track plan steps", &default_model())
        .expect("turn");
    let snapshot = PlanSnapshot {
        explanation: Some("HIDDEN_E2E_EXPLANATION_SHOULD_NOT_APPEAR".into()),
        steps: vec![
            PlanStep {
                step: "Step one completed item".into(),
                status: PlanStepStatus::Completed,
            },
            PlanStep {
                step: "Step two active item".into(),
                status: PlanStepStatus::InProgress,
            },
            PlanStep {
                step: "Step three pending item".into(),
                status: PlanStepStatus::Pending,
            },
        ],
        revision: 1,
    };
    let args = json!({
        "explanation": "HIDDEN_E2E_EXPLANATION_SHOULD_NOT_APPEAR",
        "plan": [
            { "step": "Step one completed item", "status": "completed" },
            { "step": "Step two active item", "status": "in_progress" },
            { "step": "Step three pending item", "status": "pending" }
        ]
    })
    .to_string();
    let ticket = db
        .begin_tool_call(
            &env.ws,
            &turn.session_id,
            &turn.assistant_message_id,
            "call_plan",
            "update_plan",
            &args,
        )
        .expect("begin plan");
    db.mark_tool_running(&env.ws, &ticket).expect("running");
    db.finish_tool_call(
        &env.ws,
        &ticket,
        &ToolCallResult::completed(Some(snapshot.to_json().to_string())),
    )
    .expect("finish plan");
    db.finish(
        &env.ws,
        &turn.assistant_message_id,
        &[text_part(1, "PLAN_CARD_DONE")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish");
    drop(db);

    let app = PtyApp::spawn_session(&env, &turn.session_id, 80, 24);
    app.must_wait("PLAN_CARD_DONE");
    app.must_wait("1/3 completed");
    let screen = app.screen();
    assert!(screen.contains(text::agent::VERB_UPDATE_PLAN), "{screen}");
    assert!(
        screen.contains("[x] Step one completed item")
            && screen.contains("[>] Step two active item")
            && screen.contains("[ ] Step three pending item"),
        "expected all three plan steps:\n{screen}"
    );
    assert!(
        !screen.contains("HIDDEN_E2E_EXPLANATION_SHOULD_NOT_APPEAR"),
        "Plan card must omit bottom explanation text:\n{screen}"
    );
}

#[test]
fn v4_pty_merged_switch_cards_show_single_hop_without_xn_count() {
    let env = IsolatedEnv::new("v4");
    let (sub1, sub2) = (env.ws.join("sub1"), env.ws.join("sub2"));
    for dir in [&sub1, &sub2] {
        std::fs::create_dir_all(dir).expect("create subdir");
    }

    let init = ModelSnapshot {
        provider: "mock".into(),
        model: "model-a".into(),
        variant: None,
    };
    let session_id = finish_text_turn(&env, "switch history", "SWITCH_BASELINE", &init);
    let db = env.open_db();

    for (from_label, to_id, to_label) in [
        ("Model A", "model-b", "Model B"),
        ("Model B", "model-c", "Model C"),
        ("Model C", "model-b", "Model B"),
        ("Model B", "model-d", "Model D"),
    ] {
        db.record_model_switch(
            &env.ws,
            &ModelSwitchCommit {
                session_id: session_id.clone(),
                model: ModelSnapshot {
                    provider: "mock".into(),
                    model: to_id.into(),
                    variant: None,
                },
                from_label: Some(from_label.into()),
                to_label: to_label.into(),
                updated_sources: vec!["core/model".into()],
                injected_prompt: format!("Switched to {to_label}"),
                cwd: None,
                to_identity: ModelIdentity {
                    display_name: to_label.into(),
                    provider_id: "mock".into(),
                    model_id: to_id.into(),
                    variant: None,
                    supports_image_input: false,
                },
            },
        )
        .expect("record model switch");
    }
    for (from_mode, to_mode) in [
        ("read-only", "workspace-write"),
        ("workspace-write", "read-only"),
        ("read-only", "danger-full-access"),
    ] {
        db.record_permission_switch(
            &env.ws,
            &PermissionSwitchCommit {
                session_id: session_id.clone(),
                from_mode: from_mode.into(),
                to_mode: to_mode.into(),
                injected_prompt: format!("Permission now {to_mode}"),
            },
        )
        .expect("record permission switch");
    }
    let (ws_s, s1, s2) = (
        env.ws.to_string_lossy().into_owned(),
        sub1.to_string_lossy().into_owned(),
        sub2.to_string_lossy().into_owned(),
    );
    for (from_cwd, to_cwd) in [(&ws_s, &s1), (&s1, &ws_s), (&ws_s, &s2)] {
        db.record_cwd_switch(
            &env.ws,
            &CwdSwitchCommit {
                session_id: session_id.clone(),
                from_cwd: from_cwd.clone(),
                to_cwd: to_cwd.clone(),
                source: CwdSwitchSource::User,
                injected_prompt: format!("Working directory now {to_cwd}"),
            },
        )
        .expect("record cwd switch");
    }
    drop(db);

    let app = PtyApp::spawn_session(&env, &session_id, 100, 34);
    app.must_wait(text::LX_MODEL_SWITCH_NOTICE_TITLE);
    app.must_wait(text::LX_PERMISSION_SWITCH_NOTICE_TITLE);
    app.must_wait(text::LX_CWD_SWITCH_NOTICE_TITLE);

    let screen = app.screen();
    assert!(
        !screen.contains("Model switched x")
            && !screen.contains("Permission switched x")
            && !screen.contains("Working directory x"),
        "{screen}"
    );
    assert!(screen.contains("Model A → Model D"), "{screen}");
    assert!(
        !screen.contains("Model B") && !screen.contains("Model C"),
        "{screen}"
    );
    assert!(screen.contains("Read Only → Full Access"), "{screen}");
    assert!(!screen.contains("Read Only → Workspace Write"), "{screen}");
    assert!(screen.contains("~/ws → ~/ws/sub2"), "{screen}");
    assert!(!screen.contains("sub1"), "{screen}");
}

#[test]
fn v5_pty_real_session_snapshot_with_wait_agent_and_external_wait_cards() {
    let env = IsolatedEnv::new("v5");
    let parent_step = Arc::new(AtomicUsize::new(0));
    let step_ref = Arc::clone(&parent_step);

    let mock = MockServer::start(move |body| {
        let messages = body["messages"].as_array().map_or(&[][..], Vec::as_slice);
        let has_text = |needle: &str| {
            messages.iter().any(|m| {
                m.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.contains(needle))
            })
        };
        if has_text("CHILD_TASK_ROUND_1") || has_text("CHILD_TASK_ROUND_2") {
            return sse_text_response(if has_text("CHILD_TASK_ROUND_2") {
                "CHILD_REPORT_ROUND_2"
            } else {
                "CHILD_REPORT_ROUND_1"
            });
        }
        match step_ref.fetch_add(1, Ordering::SeqCst) {
            0 => sse_tool_call_response(
                "call_spawn_1",
                "spawn_agent",
                &json!({ "role": "explorer", "title": "RoundOneWorker", "task_name": "round_one_worker", "task": "CHILD_TASK_ROUND_1" }).to_string(),
            ),
            1 => sse_tool_call_response("call_wait_1", "wait_agent", "{}"),
            2 => sse_tool_call_response("call_wait_2_empty", "wait_agent", "{}"),
            3 => sse_tool_call_response(
                "call_resume_1",
                "resume_agent",
                &json!({ "id": "/root/round_one_worker" }).to_string(),
            ),
            4 => sse_tool_call_response("call_wait_3_idle_empty", "wait_agent", "{}"),
            5 => sse_tool_call_response(
                "call_send_1",
                "send_input",
                &json!({ "target": "/root/round_one_worker", "message": "CHILD_TASK_ROUND_2" }).to_string(),
            ),
            6 => sse_tool_call_response("call_wait_4_rewoken", "wait_agent", "{}"),
            _ => sse_text_response("WAIT_FILTER_FLOW_COMPLETE"),
        }
    });
    env.write_ai_config(&mock.base_url);

    let exec_out = env.run_lx(&["exec", "run wait filtering flow"]);
    assert!(
        exec_out.status.success(),
        "lx exec failed: {}",
        String::from_utf8_lossy(&exec_out.stderr)
    );
    let show_out = env.run_lx(&["session", "show", "--last", "--tools", "--json"]);
    assert!(
        show_out.status.success(),
        "session show failed: {}",
        String::from_utf8_lossy(&show_out.stderr)
    );
    let payload: Value = serde_json::from_slice(&show_out.stdout).expect("parse session json");
    let session_id = payload["session_id"]
        .as_str()
        .expect("session_id")
        .to_string();

    let wait_results: Vec<(String, Vec<Value>)> = payload["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .flat_map(|m| m["tools"].as_array().into_iter().flatten())
        .filter(|t| t["name"].as_str() == Some("wait_agent"))
        .map(|t| {
            let parsed: Value =
                serde_json::from_str(t["result"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
            (
                t["call_id"].as_str().unwrap_or_default().to_string(),
                parsed["agents"].as_array().cloned().unwrap_or_default(),
            )
        })
        .collect();

    assert_eq!(
        wait_results.len(),
        4,
        "expected 4 wait_agent calls: {wait_results:?}"
    );
    assert_eq!(
        (wait_results[0].0.as_str(), wait_results[0].1.len()),
        ("call_wait_1", 1)
    );
    assert_eq!(wait_results[1].0, "call_wait_2_empty");
    assert!(
        wait_results[1].1.is_empty(),
        "second wait must be empty: {:?}",
        wait_results[1].1
    );
    assert_eq!(wait_results[2].0, "call_wait_3_idle_empty");
    assert!(
        wait_results[2].1.is_empty(),
        "wait after resume (idle) must be empty: {:?}",
        wait_results[2].1
    );
    assert_eq!(
        (wait_results[3].0.as_str(), wait_results[3].1.len()),
        ("call_wait_4_rewoken", 1)
    );
    assert!(
        wait_results[3].1[0]["report"]
            .as_str()
            .is_some_and(|r| r.contains("CHILD_REPORT_ROUND_2")),
        "{:?}",
        wait_results[3].1
    );

    let app = PtyApp::spawn_session(&env, &session_id, 100, 38);
    app.must_wait("WAIT_FILTER_FLOW_COMPLETE");
    app.must_wait(text::agent::VERB_TOOL_WAIT_AGENTS);
    let screen = app.screen();
    let worker_lines: Vec<&str> = screen
        .lines()
        .filter(|l| l.contains("RoundOneWorker"))
        .collect();
    assert!(
        screen.contains("All subagents") && !screen.contains("■ All") && worker_lines.len() <= 5,
        "unexpected worker lines:\n{screen}"
    );
}

#[test]
fn v6_pty_hybrid_external_wait_cards_render_filtered_empty_and_reused_states() {
    let env = IsolatedEnv::new("v6-hybrid");
    let db = env.open_db();
    let model = ModelSnapshot {
        provider: "mock".into(),
        model: "model-a".into(),
        variant: None,
    };
    let turn = db
        .begin_turn(&env.ws, None, "Verify external wait cards", &model)
        .expect("begin turn");
    let session_id = turn.session_id.clone();
    let assistant_id = turn.assistant_message_id.clone();

    let wait_1_args = json!({ "action": "wait", "targets": [] }).to_string();
    let wait_1_res = json!({
        "tool": "hybrid_agent",
        "action": "wait",
        "all": true,
        "mode": "all",
        "timed_out": false,
        "agents": [{
            "agent_id": "ext-alpha",
            "provider": "codex",
            "title": "ExternalAlpha",
            "status": "idle",
            "cwd": env.ws.display().to_string(),
            "report": "ALPHA_TURN_1_DONE",
            "stopped_by_user": false
        }]
    })
    .to_string();
    let wait_2_res = json!({
        "tool": "hybrid_agent",
        "action": "wait",
        "all": true,
        "mode": "all",
        "timed_out": false,
        "agents": []
    })
    .to_string();
    let wait_3_res = json!({
        "tool": "hybrid_agent",
        "action": "wait",
        "all": true,
        "mode": "all",
        "timed_out": false,
        "agents": [{
            "agent_id": "ext-alpha",
            "provider": "codex",
            "title": "ExternalAlpha",
            "status": "idle",
            "cwd": env.ws.display().to_string(),
            "report": "ALPHA_TURN_2_REUSED",
            "stopped_by_user": false
        }]
    })
    .to_string();
    for (call_id, res_json) in [
        ("call_ext_w1", wait_1_res),
        ("call_ext_w2", wait_2_res),
        ("call_ext_w3", wait_3_res),
    ] {
        let ticket = db
            .begin_tool_call(
                &env.ws,
                &session_id,
                &assistant_id,
                call_id,
                "hybrid_agent",
                &wait_1_args,
            )
            .expect("begin ext wait");
        db.mark_tool_running(&env.ws, &ticket)
            .expect("running ext wait");
        db.finish_tool_call(&env.ws, &ticket, &ToolCallResult::completed(Some(res_json)))
            .expect("finish ext wait");
    }

    db.finish(
        &env.ws,
        &assistant_id,
        &[text_part(3, "HYBRID_WAIT_CARDS_RENDERED")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish turn");
    drop(db);

    let app = PtyApp::spawn_session(&env, &session_id, 100, 34);
    app.must_wait("HYBRID_WAIT_CARDS_RENDERED");
    let screen = app.screen();
    assert!(
        screen.contains("All external agents") && !screen.contains("■ All"),
        "filtered empty external wait card must render All external agents placeholder:\n{screen}"
    );
    let alpha_rows = screen
        .lines()
        .filter(|l| l.contains("ExternalAlpha"))
        .count();
    assert_eq!(
        alpha_rows, 2,
        "ExternalAlpha must appear exactly twice (initial + reused), not in filtered wait:\n{screen}"
    );
}

/// Controlled streaming Mock OpenAI SSE server: flushes an initial SSE delta immediately
/// upon receiving a chat completion request, then blocks on `release` until the test
/// signals the stream to emit its tail chunk and `[DONE]`.
struct ControlledStreamServer {
    base_url: String,
    release_tx: Option<mpsc::Sender<()>>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl ControlledStreamServer {
    fn start(first_chunk: &'static str, final_chunk: &'static str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind controlled stream server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base_url = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("addr").port()
        );
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_ref = Arc::clone(&stop);
        let accept_thread = std::thread::spawn(move || {
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let rx_holder = Arc::clone(&release_rx);
                        std::thread::spawn(move || {
                            handle_controlled_stream_connection(
                                stream,
                                &rx_holder,
                                first_chunk,
                                final_chunk,
                            );
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url,
            release_tx: Some(release_tx),
            stop,
            accept_thread: Some(accept_thread),
        }
    }

    fn release(&mut self) {
        if let Some(tx) = self.release_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for ControlledStreamServer {
    fn drop(&mut self) {
        self.release();
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

fn handle_controlled_stream_connection(
    mut stream: TcpStream,
    release_rx: &Arc<Mutex<Option<mpsc::Receiver<()>>>>,
    first_chunk: &str,
    final_chunk: &str,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some((method, target, body)) = read_http_request(&mut stream) else {
        return;
    };
    if method == "GET" && target.ends_with("/models") {
        let payload = r#"{"object":"list","data":[{"id":"model-a","object":"model","created":0,"owned_by":"mock"}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    if method != "POST" || !target.ends_with("/chat/completions") {
        let resp = "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: 9\r\n\r\nnot found";
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if parsed.get("tools").is_none() {
        let sse = sse_text_response("cannot generate title");
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{sse}",
            sse.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    let rx = release_rx.lock().ok().and_then(|mut guard| guard.take());
    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    let c1 = json!({ "choices": [{ "delta": { "content": first_chunk } }] });
    let first_frame = format!("data: {c1}\n\n");
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(first_frame.as_bytes());
    let _ = stream.flush();

    if let Some(rx) = rx {
        let _ = rx.recv_timeout(Duration::from_secs(30));
    }

    let c2 = json!({ "choices": [{ "delta": { "content": final_chunk } }] });
    let c3 = json!({
        "choices": [{ "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 12, "completion_tokens": 8 }
    });
    let tail = format!("data: {c2}\n\ndata: {c3}\n\ndata: [DONE]\n\n");
    let _ = stream.write_all(tail.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

fn has_line_with(screen: &str, left: &str, right: &str) -> bool {
    screen
        .lines()
        .any(|line| line.contains(left) && line.contains(right))
}

#[test]
fn v7_pty_streaming_model_and_permission_switch_show_in_strip_then_settle() {
    let env = IsolatedEnv::new("v7-stream-switch");
    let mut server = ControlledStreamServer::start("STREAMING_ALPHA_BODY ", "STREAM_FINISHED_OK");
    env.write_ai_config_with_variants(&server.base_url);

    // Use a tall viewport (52 rows) so STREAM_FINISHED_OK plus all 4 settled cards
    // (Usage + Shell + Model switched + Permission switched) remain simultaneously visible.
    let app = PtyApp::spawn_chat(&env, 100, 52);
    app.must_wait("Model Alpha");
    app.must_wait("Workspace Write");

    // Start a real streaming turn and wait until the first SSE delta renders on screen.
    app.send(b"start streaming\r");
    app.must_wait("STREAMING_ALPHA_BODY");

    // 1. Ctrl+T -> Model queued (single item: unnumbered `Model`, no `1. Model`).
    let model_detail = "Model Alpha (low) -> Model Alpha (high)";
    let perm_detail = "Workspace Write -> Read Only";
    let numbered_model = format!("1. {}", text::LX_PENDING_MODEL_LABEL);
    let numbered_perm = format!("2. {}", text::LX_PENDING_PERMISSION_LABEL);
    let numbered_usage = format!("3. {}", text::LX_PENDING_USAGE_LABEL);
    let numbered_shell = format!("4. {}", text::LX_PENDING_SHELL_LABEL);

    app.send(b"\x14");
    app.must_until("single unnumbered Model row in steer_strip", |s| {
        has_line_with(s, text::LX_PENDING_MODEL_LABEL, model_detail) && !s.contains(&numbered_model)
    });

    // 2. `/permission` -> Read Only -> 2 queued items switch to `1. Model` and `2. Permission`.
    app.send(b"/permission");
    app.must_wait(text::LX_PERMISSION_COMMAND_DESC);
    app.send(b"\r");
    app.must_wait(text::LX_PERMISSION_READ_ONLY_DESC);
    app.send(b"\x1b[A");
    app.send(b"\r");
    app.must_until("numbered 1. Model and 2. Permission in steer_strip", |s| {
        has_line_with(s, &numbered_model, model_detail)
            && has_line_with(s, &numbered_perm, perm_detail)
    });

    // 3. `/usage\r` -> `3. Usage` with `Show after turn`.
    app.send(b"/usage");
    app.must_wait(text::LX_USAGE_COMMAND_DESC);
    app.send(b"\r");
    app.must_until("3. Usage row in steer_strip", |s| {
        has_line_with(s, &numbered_usage, text::LX_PENDING_USAGE_HINT)
    });

    // 4. `!echo QUEUED_SHELL_OK\r` -> `4. Shell` with `!echo QUEUED_SHELL_OK`.
    app.send(b"!echo QUEUED_SHELL_OK\r");
    app.must_until("4. Shell row in steer_strip", |s| {
        has_line_with(s, &numbered_shell, "!echo QUEUED_SHELL_OK")
    });

    let mid_stream = app.screen();
    assert!(
        !mid_stream.contains("◆ Model switched")
            && !mid_stream.contains("◆ Permission switched")
            && !mid_stream.contains("◆ Usage")
            && !mid_stream.contains("$ echo QUEUED_SHELL_OK"),
        "queued actions must NOT settle into history mid-turn:\n{mid_stream}"
    );
    assert!(
        !mid_stream
            .lines()
            .any(|line| line.contains("QUEUED_SHELL_OK") && !line.contains(&numbered_shell)),
        "QUEUED_SHELL_OK must only appear in the pending Shell row mid-turn:\n{mid_stream}"
    );

    // 5. Steer message queues alongside all 4 pending actions (5 distinct rows total).
    app.send(b"extra steer note\r");
    app.must_until(
        "4 numbered pending actions + Steering all visible together",
        |s| {
            has_line_with(s, &numbered_model, model_detail)
                && has_line_with(s, &numbered_perm, perm_detail)
                && has_line_with(s, &numbered_usage, text::LX_PENDING_USAGE_HINT)
                && has_line_with(s, &numbered_shell, "!echo QUEUED_SHELL_OK")
                && has_line_with(s, text::LX_STEER_LABEL, "extra steer note")
        },
    );

    // 6. Single Esc recalls only Steering to the input box; all 4 queued actions stay intact.
    app.send(b"\x1b");
    app.must_until(
        "Esc recalls Steering while preserving 1. Model .. 4. Shell",
        |s| {
            let steer_gone = !has_line_with(s, text::LX_STEER_LABEL, "extra steer note");
            let recalled_in_input = s.contains("extra steer note");
            steer_gone
                && recalled_in_input
                && has_line_with(s, &numbered_model, model_detail)
                && has_line_with(s, &numbered_perm, perm_detail)
                && has_line_with(s, &numbered_usage, text::LX_PENDING_USAGE_HINT)
                && has_line_with(s, &numbered_shell, "!echo QUEUED_SHELL_OK")
        },
    );
    // Clear recalled draft with Ctrl+U so the input box is clean before releasing the stream.
    app.send(b"\x15");
    app.must_gone("extra steer note");

    let after_esc = app.screen();
    assert!(
        !after_esc.contains("◆ Model switched")
            && !after_esc.contains("◆ Permission switched")
            && !after_esc.contains("◆ Usage"),
        "queued cards must still stay hidden before stream completes:\n{after_esc}"
    );

    // 7. Release SSE stream -> all 4 actions settle and steer_strip clears.
    server.release();
    app.must_wait("STREAM_FINISHED_OK");
    app.must_wait("◆ Model switched");
    app.must_wait("◆ Permission switched");
    app.must_wait("◆ Usage");
    app.must_until(
        "all 4 settled items rendered and pending strip cleared",
        |s| {
            let model_card = s.contains("◆ Model switched")
                && s.contains("Model Alpha (low) → Model Alpha (high)");
            let perm_card =
                s.contains("◆ Permission switched") && s.contains("Workspace Write → Read Only");
            let usage_card = s.contains("◆ Usage");
            let shell_cmd = s.contains("$ echo QUEUED_SHELL_OK");
            let shell_output = s
                .lines()
                .any(|line| line.contains("QUEUED_SHELL_OK") && !line.contains("$ echo"));
            let strip_cleared = !s.contains(&numbered_model)
                && !s.contains(&numbered_perm)
                && !s.contains(&numbered_usage)
                && !s.contains(&numbered_shell);
            model_card && perm_card && usage_card && shell_cmd && shell_output && strip_cleared
        },
    );
}

#[test]
fn v8_pty_streaming_ordered_queue_esc_lifo_recall_and_shell_fifo() {
    let env = IsolatedEnv::new("v8-esc-lifo");
    let mut server = ControlledStreamServer::start("STREAMING_LIFO_BODY ", "LIFO_FINISHED_OK");
    env.write_ai_config_with_variants(&server.base_url);

    let app = PtyApp::spawn_chat(&env, 100, 34);
    app.must_wait("Model Alpha");
    app.must_wait("Workspace Write");

    app.send(b"start lifo streaming\r");
    app.must_wait("STREAMING_LIFO_BODY");

    let model_detail = "Model Alpha (low) -> Model Alpha (high)";
    let numbered_model = format!("1. {}", text::LX_PENDING_MODEL_LABEL);
    let numbered_usage = format!("2. {}", text::LX_PENDING_USAGE_LABEL);
    let numbered_shell = format!("3. {}", text::LX_PENDING_SHELL_LABEL);

    // Queue 3 actions in order: Ctrl+T (Model) -> /usage (Usage) -> !echo RECALL_ME (Shell).
    app.send(b"\x14");
    app.must_until("1st action queued unnumbered", |s| {
        has_line_with(s, text::LX_PENDING_MODEL_LABEL, model_detail) && !s.contains(&numbered_model)
    });

    app.send(b"/usage");
    app.must_wait(text::LX_USAGE_COMMAND_DESC);
    app.send(b"\r");
    app.must_until("2 actions numbered (1. Model, 2. Usage)", |s| {
        has_line_with(s, &numbered_model, model_detail)
            && has_line_with(s, &numbered_usage, text::LX_PENDING_USAGE_HINT)
    });

    app.send(b"!echo RECALL_ME\r");
    app.must_until("3 actions numbered (1. Model, 2. Usage, 3. Shell)", |s| {
        has_line_with(s, &numbered_model, model_detail)
            && has_line_with(s, &numbered_usage, text::LX_PENDING_USAGE_HINT)
            && has_line_with(s, &numbered_shell, "!echo RECALL_ME")
    });

    // 1st Esc: LIFO recalls 3. Shell and echoes `!echo RECALL_ME` into the input box;
    // 1. Model and 2. Usage remain numbered.
    app.send(b"\x1b");
    app.must_until(
        "1st Esc recalls 3. Shell to input box while keeping 1. Model & 2. Usage",
        |s| {
            !s.contains(&numbered_shell)
                && s.contains("! echo RECALL_ME")
                && s.contains(text::LX_INPUT_SHELL_MODE)
                && has_line_with(s, &numbered_model, model_detail)
                && has_line_with(s, &numbered_usage, text::LX_PENDING_USAGE_HINT)
        },
    );

    // Clear recalled `!echo RECALL_ME` with Ctrl+C before continuing LIFO cancellation.
    app.send(b"\x03");
    app.must_gone("echo RECALL_ME");

    // 2nd Esc: cancels 2. Usage; remaining single Model drops numbering (`Model`, no `1. Model`).
    app.send(b"\x1b");
    app.must_until(
        "2nd Esc cancels 2. Usage and drops numbering on remaining Model",
        |s| {
            !s.contains(&numbered_usage)
                && !s.contains(&numbered_model)
                && has_line_with(s, text::LX_PENDING_MODEL_LABEL, model_detail)
        },
    );

    // 3rd Esc: cancels final Model; queue is completely empty.
    app.send(b"\x1b");
    app.must_until("3rd Esc clears remaining Model from steer_strip", |s| {
        !has_line_with(s, text::LX_PENDING_MODEL_LABEL, model_detail)
    });

    // Release stream and confirm zero cancelled cards or shell output settle after the turn.
    server.release();
    app.must_wait("LIFO_FINISHED_OK");
    // Give post-turn idle hooks a brief window to settle if any stray action existed.
    std::thread::sleep(Duration::from_millis(300));
    let final_screen = app.screen();
    assert!(
        !final_screen.contains("◆ Model switched")
            && !final_screen.contains("◆ Usage")
            && !final_screen.contains("RECALL_ME"),
        "cancelled queued actions must NOT settle after turn completes:\n{final_screen}"
    );
}

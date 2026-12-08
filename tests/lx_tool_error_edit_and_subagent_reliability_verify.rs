//! Real PTY & headless `lx` E2E verification tests (V6–V12) for tool error colors,
//! model-adaptive `edit` / `apply_patch`, doom-loop breaking, pause-and-wait async
//! subagent wakeup, `wait_agent` early-fail / timeout / `close_agent` cleanup,
//! multi-instance startup recovery locks, and silent session reopen.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::vte::ansi::{Color as VteColor, NamedColor, Rgb};
use lx_tui::chat::agent::AgentRole;
use lx_tui::db::Database;
use lx_tui::db::chat::{
    ChatPart, ModelSnapshot, ReportPayload, ToolCallResult, TurnOutcome, Usage,
};
use lx_tui::terminal::Terminal;
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(12);
const STRIPPED_ENV: [&str; 14] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "LX_TUI_PANE",
    "LX_ENV",
    "OPENAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "OPENROUTER_API_KEY",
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
            .map_or(0, |d| d.as_nanos());
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let raw_root = std::env::temp_dir().join(format!(
            "lx-rel-e2e-{}-{label}-{nanos:x}-{seq:x}",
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
        Self {
            root,
            home,
            ws,
            db_path,
        }
    }

    fn write_ai_config(&self, provider: &str, model: &str, base_url: &str) {
        let dir = self.home.join(".lx-t-dev/config");
        std::fs::create_dir_all(&dir).expect("create ai config dir");
        let cfg = json!({
            "ai": {
                "enabled_providers": [provider],
                "providers": {
                    provider: {
                        "id": provider,
                        "type": "openai-compatible",
                        "name": provider,
                        "options": { "apiKey": "mock-key", "baseURL": format!("{base_url}/v1") },
                        "models": { model: { "id": model, "name": model } }
                    }
                },
                "defaultModel": { "provider": provider, "model": model }
            }
        })
        .to_string();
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
                return Some((
                    (line[..byte_index].chars().count() + width / 2) as u16,
                    row as u16,
                ));
            }
        }
        None
    }

    fn click(&self, needle: &str) {
        let (col, row) = self
            .find(needle)
            .unwrap_or_else(|| panic!("screen missing {needle:?}\n{}", self.screen()));
        let (x, y) = (col + 1, row + 1);
        self.send(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes());
    }

    fn cell_fg(&self, col: u16, row: u16) -> VteColor {
        let terminal = self.emulator.lock().unwrap();
        terminal.grid()[Line(i32::from(row))][Column(usize::from(col))].fg
    }

    fn row_idx_matching(&self, pred: impl Fn(&str) -> bool) -> (u16, String) {
        self.screen()
            .lines()
            .enumerate()
            .find(|(_, line)| pred(line))
            .map(|(idx, line)| (idx as u16, line.to_string()))
            .unwrap_or_else(|| panic!("no matching row on screen:\n{}", self.screen()))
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

    fn must_exit(&mut self) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                Err(err) => panic!("try_wait failed: {err}"),
            }
        }
        panic!("timed out waiting for child exit\n{}", self.screen());
    }
}

impl Drop for PtyApp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

enum MockReply {
    Sse(String),
    HttpError { status: &'static str, body: String },
}

type MockHandler = Arc<dyn Fn(&Value) -> MockReply + Send + Sync>;

struct MockServer {
    base_url: String,
    recorded: Arc<Mutex<Vec<Value>>>,
    chat_requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(handler: impl Fn(&Value) -> MockReply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (recorded, chat_requests, stop) = (
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let handler: MockHandler = Arc::new(handler);
        let (rec_ref, cnt_ref, stop_ref) = (
            Arc::clone(&recorded),
            Arc::clone(&chat_requests),
            Arc::clone(&stop),
        );
        let accept_thread = std::thread::spawn(move || {
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (h, r, c) = (
                            Arc::clone(&handler),
                            Arc::clone(&rec_ref),
                            Arc::clone(&cnt_ref),
                        );
                        std::thread::spawn(move || handle_http_connection(stream, &h, &r, &c));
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
            recorded,
            chat_requests,
            stop,
            accept_thread: Some(accept_thread),
        }
    }

    fn recorded(&self) -> Vec<Value> {
        self.recorded.lock().unwrap().clone()
    }

    fn chat_count(&self) -> usize {
        self.chat_requests.load(Ordering::SeqCst)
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

fn handle_http_connection(
    mut stream: TcpStream,
    handler: &MockHandler,
    recorded: &Mutex<Vec<Value>>,
    chat_requests: &AtomicUsize,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some((method, target, body)) = read_http_request(&mut stream) else {
        return;
    };
    let (status, ct, payload) = if method == "GET" && target.ends_with("/models") {
        (
            "200 OK",
            "application/json",
            r#"{"object":"list","data":[{"id":"mock-1","object":"model","created":0,"owned_by":"mock"}]}"#.into(),
        )
    } else if method == "POST" && target.ends_with("/chat/completions") {
        chat_requests.fetch_add(1, Ordering::SeqCst);
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if parsed.get("tools").is_none() {
            ("200 OK", "text/event-stream", sse_text("Mock Title"))
        } else {
            recorded.lock().unwrap().push(parsed.clone());
            match handler(&parsed) {
                MockReply::Sse(sse) => ("200 OK", "text/event-stream", sse),
                MockReply::HttpError { status, body } => (status, "application/json", body),
            }
        }
    } else {
        ("404 Not Found", "text/plain", "not found".into())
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
    let len = lines
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let start = header_end + 4;
    while buf.len() < start + len {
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
        buf[start..(start + len).min(buf.len())].to_vec(),
    ))
}

fn sse_text(content: &str) -> String {
    let c1 = json!({ "choices": [{ "delta": { "content": content } }] });
    let c2 = json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 10, "completion_tokens": 5 } });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
}

fn sse_tool(call_id: &str, name: &str, args: &Value) -> String {
    let args_str = args.to_string();
    let (p1, p2) = args_str.split_at(args_str.len() / 2);
    let c1 = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": call_id, "type": "function", "function": { "name": name, "arguments": p1 } }] }, "finish_reason": null }] });
    let c2 = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": p2 } }] }, "finish_reason": null }] });
    let c3 = json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] });
    let c4 = json!({ "choices": [], "usage": { "prompt_tokens": 12, "completion_tokens": 8 } });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: {c3}\n\ndata: {c4}\n\ndata: [DONE]\n\n")
}

struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn new() -> Self {
        Self(Arc::new((Mutex::new(false), Condvar::new())))
    }
    fn wait(&self, timeout: Duration) {
        let (lock, cvar) = &*self.0;
        let _ = cvar.wait_timeout_while(lock.lock().unwrap(), timeout, |open| !*open);
    }
    fn open(&self) {
        let (lock, cvar) = &*self.0;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.open();
    }
}

fn default_model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "mock".into(),
        model: "mock-1".into(),
        variant: None,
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

fn read_ok_json(path: &str) -> String {
    json!({
        "tool": "read", "path": path, "kind": "file", "content": "fn ok() {}",
        "start_line": 1, "end_line": 1, "next_offset": null, "truncated": false, "total_lines": 1
    })
    .to_string()
}

fn flatten_content(msg: &Value) -> String {
    match msg.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn messages_text(body: &Value) -> String {
    body["messages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(flatten_content)
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_results(body: &Value) -> Vec<(String, String)> {
    body["messages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|m| {
            (
                m["tool_call_id"].as_str().unwrap_or_default().to_string(),
                flatten_content(m),
            )
        })
        .collect()
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect()
}

fn is_red(fg: VteColor) -> bool {
    matches!(
        fg,
        VteColor::Spec(Rgb {
            r: 0xf0,
            g: 0x6e,
            b: 0x65
        }) | VteColor::Named(NamedColor::Red | NamedColor::BrightRed)
            | VteColor::Indexed(1 | 9)
    )
}

fn is_yellow(fg: VteColor) -> bool {
    matches!(
        fg,
        VteColor::Spec(Rgb {
            r: 0xf0,
            g: 0xbf,
            b: 0x4c
        }) | VteColor::Named(NamedColor::Yellow | NamedColor::BrightYellow)
            | VteColor::Indexed(3 | 11)
    )
}

fn span_fgs(app: &PtyApp, row: u16, line: &str, needle: &str) -> Vec<VteColor> {
    let idx = line
        .find(needle)
        .unwrap_or_else(|| panic!("row {row} missing {needle:?}: {line:?}"));
    let start = line[..idx].chars().count() as u16;
    (start..start + needle.chars().count() as u16)
        .map(|col| app.cell_fg(col, row))
        .collect()
}

fn assert_connectors_neutral(app: &PtyApp, row: u16, line: &str) {
    for (col, ch) in line.chars().enumerate() {
        if matches!(ch, '├' | '└' | '─' | '│') {
            let fg = app.cell_fg(col as u16, row);
            assert!(
                !is_red(fg) && !is_yellow(fg),
                "connector {ch:?} ({col},{row}) not neutral: {fg:?} in {line:?}"
            );
        }
    }
}

fn assert_row_no_red_yellow(app: &PtyApp, row: u16, line: &str) {
    for col in 0..line.chars().count() as u16 {
        let fg = app.cell_fg(col, row);
        assert!(
            !is_red(fg) && !is_yellow(fg),
            "row {row} col {col} must not be Red/Yellow ({fg:?}): {line:?}"
        );
    }
}

fn assert_group_connectors_neutral(app: &PtyApp, hdr_row: u16, body_rows: u16) {
    let lines: Vec<String> = app.screen().lines().map(str::to_string).collect();
    for offset in 1..=body_rows {
        let row = hdr_row + offset;
        assert_connectors_neutral(app, row, &lines[usize::from(row)]);
    }
}

fn last_user_message(body: &Value) -> String {
    body["messages"]
        .as_array()
        .and_then(|msgs| {
            msgs.iter()
                .rev()
                .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        })
        .map(flatten_content)
        .unwrap_or_default()
}

fn assert_span_fg(app: &PtyApp, needle: &str, pred: fn(VteColor) -> bool, msg: &str) {
    let (row, line) = app.row_idx_matching(|l| l.contains(needle));
    assert!(
        span_fgs(app, row, &line, needle).into_iter().all(pred),
        "{msg}: {line:?}"
    );
}

#[test]
fn v6_pty_tool_error_colors_single_vs_merged_and_neutral_connectors() {
    let env = IsolatedEnv::new("v6-colors");
    let db = env.open_db();
    let turn = db
        .begin_turn(&env.ws, None, "inspect read results", &default_model())
        .expect("begin turn");
    let (sid, mid) = (&turn.session_id, &turn.assistant_message_id);

    let add_read = |pos: i64, cid: &str, path: &str, mode: Option<bool>| {
        let args = json!({ "path": path }).to_string();
        let ticket = db
            .begin_tool_call_at(&env.ws, sid, mid, cid, "read", &args, Some(pos))
            .expect("begin tool");
        db.mark_tool_running(&env.ws, &ticket)
            .expect("mark running");
        match mode {
            Some(true) => db
                .finish_tool_call(
                    &env.ws,
                    &ticket,
                    &ToolCallResult::completed(Some(read_ok_json(path))),
                )
                .expect("finish ok"),
            Some(false) => db
                .finish_tool_call(
                    &env.ws,
                    &ticket,
                    &ToolCallResult::failed(format!("file not found: {path}")),
                )
                .expect("finish fail"),
            None => {}
        }
    };

    add_read(0, "c_single", "single_missing.rs", Some(false));
    add_read(2, "c_b1", "ok_a.rs", Some(true));
    add_read(3, "c_b2", "group_missing.rs", Some(false));
    add_read(4, "c_b3", "ok_b.rs", Some(true));
    add_read(6, "c_c1", "ok_c.rs", Some(true));
    add_read(7, "c_c2", "group_interrupted.rs", None);

    db.finish(
        &env.ws,
        mid,
        &[
            text_part(1, "V6_SEP_ONE"),
            text_part(5, "V6_SEP_TWO"),
            text_part(8, "V6_DONE"),
        ],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish turn");
    drop(db);

    let conn = Connection::open(&env.db_path).expect("raw sqlite");
    conn.execute(
        "UPDATE agent_tool_call SET status = 'interrupted', error_text = ?1, completed_at_ms = 1000, duration_ms = 5 WHERE call_id = 'c_c2'",
        params!["interrupted: group_interrupted.rs"],
    )
    .expect("set interrupted status");
    drop(conn);

    let app = PtyApp::spawn_session(&env, sid, 100, 36);
    for needle in ["V6_DONE", "Read 1 file", "Read 3 files", "Read 2 files"] {
        app.must_wait(needle);
    }
    app.click("Read 1 file");
    app.must_wait("single_missing.rs");
    app.click("Read 3 files");
    app.must_wait("3 calls");
    app.click("Read 2 files");
    app.must_wait("2 calls");
    app.must_wait("group_interrupted.rs");

    // 1. Single failed `read`: `■ Read · failed` is ALL Red, `└─` connector is neutral,
    //    and body preserves `path — error`.
    let (single_title_row, single_title_line) =
        app.row_idx_matching(|l| l.contains("■ Read · failed") && !l.contains("calls"));
    assert!(
        span_fgs(
            &app,
            single_title_row,
            &single_title_line,
            "■ Read · failed"
        )
        .into_iter()
        .all(is_red),
        "{single_title_line:?}"
    );
    let (single_body_row, single_body_line) =
        app.row_idx_matching(|l| l.contains("single_missing.rs —"));
    assert!(single_body_line.contains("└─"), "{single_body_line:?}");
    assert_connectors_neutral(&app, single_body_row, &single_body_line);

    // 2. Merged 3-call `read` group: header has 0 Red/Yellow, connectors neutral,
    //    single-row items sit compactly without blank `│` spacers,
    //    `group_missing.rs` is Red, `ok_a.rs` and `ok_b.rs` are NOT Red.
    let (g3_hdr_row, g3_hdr_line) = app.row_idx_matching(|l| {
        l.contains("■ Read") && l.contains("3 calls") && l.contains("1 failed")
    });
    assert_row_no_red_yellow(&app, g3_hdr_row, &g3_hdr_line);
    assert_group_connectors_neutral(&app, g3_hdr_row, 3);
    let screen_v6 = app.screen();
    let v6_lines: Vec<&str> = screen_v6.lines().collect();
    let g3_idx = usize::from(g3_hdr_row);
    assert!(
        v6_lines
            .get(g3_idx + 1)
            .is_some_and(|l| l.contains("ok_a.rs"))
            && v6_lines
                .get(g3_idx + 2)
                .is_some_and(|l| l.contains("group_missing.rs"))
            && v6_lines
                .get(g3_idx + 3)
                .is_some_and(|l| l.contains("ok_b.rs")),
        "single-row read items must sit tightly without blank │ rows:\n{screen_v6}"
    );
    assert_span_fg(&app, "group_missing.rs", is_red, "failed item must be Red");
    assert_span_fg(&app, "ok_a.rs", |fg| !is_red(fg), "ok_a.rs must not be Red");
    assert_span_fg(&app, "ok_b.rs", |fg| !is_red(fg), "ok_b.rs must not be Red");

    // 3. Merged 2-call `read` group: header has 0 Red/Yellow, connectors neutral,
    //    compact single-row layout, `group_interrupted.rs` is Yellow.
    let (g2_hdr_row, g2_hdr_line) = app.row_idx_matching(|l| {
        l.contains("■ Read") && l.contains("2 calls") && l.contains("1 interrupted")
    });
    assert_row_no_red_yellow(&app, g2_hdr_row, &g2_hdr_line);
    assert_group_connectors_neutral(&app, g2_hdr_row, 2);
    assert_span_fg(
        &app,
        "group_interrupted.rs",
        is_yellow,
        "interrupted item must be Yellow",
    );
}

#[test]
fn v7_exec_model_adaptive_edit_and_apply_patch_e2e() {
    // Part A: Non-GPT model (`deepseek` / `deepseek-v4.1-flash`) -> `edit` with `closest match` & `replace_all`
    let env_a = IsolatedEnv::new("v7-part-a");
    let target_a = env_a.ws.join("target.txt");
    std::fs::write(
        &target_a,
        "fn alpha() {\n    let count = 10;\n    let label = \"tag\";\n}\nfn beta() {\n    let label = \"tag\";\n}\n",
    ).expect("seed target.txt");

    let step_a = Arc::new(AtomicUsize::new(0));
    let step_a_ref = Arc::clone(&step_a);
    let mock_a = MockServer::start(move |_| {
        let sse = match step_a_ref.fetch_add(1, Ordering::SeqCst) {
            0 => sse_tool("call_a0", "read", &json!({ "path": "target.txt" })),
            1 => sse_tool(
                "call_a1_mismatch",
                "edit",
                &json!({
                    "path": "target.txt",
                    "old_string": "fn alpha() {\n    let count = 999;\n    let label = \"tag\";\n}",
                    "new_string": "fn alpha() {\n    let count = 42;\n}"
                }),
            ),
            2 => sse_tool(
                "call_a2_exact",
                "edit",
                &json!({
                    "path": "target.txt", "old_string": "    let count = 10;", "new_string": "    let count = 42;"
                }),
            ),
            3 => sse_tool(
                "call_a3_all",
                "edit",
                &json!({
                    "path": "target.txt", "old_string": "let label = \"tag\";", "new_string": "let label = \"updated\";", "replace_all": true
                }),
            ),
            _ => sse_text("PART_A_DONE"),
        };
        MockReply::Sse(sse)
    });
    env_a.write_ai_config("deepseek", "deepseek-v4.1-flash", &mock_a.base_url);
    let out_a = env_a.run_lx(&["exec", "--json", "edit target.txt"]);
    assert!(
        out_a.status.success(),
        "Part A failed: {}",
        String::from_utf8_lossy(&out_a.stderr)
    );

    let reqs_a = mock_a.recorded();
    assert_eq!(reqs_a.len(), 5, "expected 5 steps in Part A");
    let names_a = tool_names(&reqs_a[0]);
    assert!(
        names_a.iter().any(|n| n == "edit") && !names_a.iter().any(|n| n == "apply_patch"),
        "{names_a:?}"
    );
    let props = &reqs_a[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "edit")
        .expect("edit spec")["function"]["parameters"]["properties"];
    assert!(
        props.get("old_string").is_some()
            && props.get("new_string").is_some()
            && props.get("replace_all").is_some(),
        "{props}"
    );
    let mismatch_res = tool_results(&reqs_a[2])
        .into_iter()
        .find(|(id, _)| id == "call_a1_mismatch")
        .expect("mismatch result")
        .1;
    assert!(
        mismatch_res.contains("closest match") && mismatch_res.contains("let count = 10;"),
        "{mismatch_res}"
    );
    assert_eq!(
        std::fs::read_to_string(&target_a).expect("read target.txt"),
        "fn alpha() {\n    let count = 42;\n    let label = \"updated\";\n}\nfn beta() {\n    let label = \"updated\";\n}\n"
    );

    // Part B: GPT-5/Codex model (`openai` / `gpt-5-codex`) -> `apply_patch` with `@@ -1,4 +1,4 @@`
    let env_b = IsolatedEnv::new("v7-part-b");
    let target_b = env_b.ws.join("multi.txt");
    let block = "// block\nlet val = \"OLD\";\nlet keep = 1;\n// end\n";
    let fillers: String = (1..=40).map(|i| format!("// pad {i:02}\n")).collect();
    std::fs::write(&target_b, format!("{block}{fillers}{block}")).expect("seed multi.txt");

    let step_b = Arc::new(AtomicUsize::new(0));
    let step_b_ref = Arc::clone(&step_b);
    let mock_b = MockServer::start(move |_| {
        let sse = match step_b_ref.fetch_add(1, Ordering::SeqCst) {
            0 => sse_tool("call_b0", "read", &json!({ "path": "multi.txt" })),
            1 => sse_tool(
                "call_b1_patch",
                "apply_patch",
                &json!({
                    "patch": "*** Begin Patch\n*** Update File: multi.txt\n@@ -1,4 +1,4 @@\n // block\n-let val = \"OLD\";\n+let val = \"NEW_FIRST\";\n let keep = 1;\n // end\n*** End Patch"
                }),
            ),
            _ => sse_text("PART_B_DONE"),
        };
        MockReply::Sse(sse)
    });
    env_b.write_ai_config("openai", "gpt-5-codex", &mock_b.base_url);
    let out_b = env_b.run_lx(&["exec", "--json", "patch multi.txt"]);
    assert!(
        out_b.status.success(),
        "Part B failed: {}",
        String::from_utf8_lossy(&out_b.stderr)
    );

    let reqs_b = mock_b.recorded();
    assert_eq!(reqs_b.len(), 3, "expected 3 steps in Part B");
    let names_b = tool_names(&reqs_b[0]);
    assert!(
        names_b.iter().any(|n| n == "apply_patch") && !names_b.iter().any(|n| n == "edit"),
        "{names_b:?}"
    );
    let updated_block = "// block\nlet val = \"NEW_FIRST\";\nlet keep = 1;\n// end\n";
    assert_eq!(
        std::fs::read_to_string(&target_b).expect("read multi.txt"),
        format!("{updated_block}{fillers}{block}")
    );
}

#[test]
fn v8_exec_doom_loop_warns_then_breaks_turn() {
    let env = IsolatedEnv::new("v8-doom-loop");
    std::fs::write(env.ws.join("loop_target.txt"), "alpha\nbeta\ngamma\n").expect("seed file");

    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = Arc::clone(&step);
    let mock = MockServer::start(move |_| {
        let idx = step_ref.fetch_add(1, Ordering::SeqCst);
        let sse = if idx < 10 {
            sse_tool(
                &format!("call_loop_{idx}"),
                "read",
                &json!({ "path": "loop_target.txt", "offset": 1, "limit": 10 }),
            )
        } else {
            sse_text("UNREACHABLE_AFTER_LOOP")
        };
        MockReply::Sse(sse)
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let out = env.run_lx(&["exec", "--json", "repeat reads forever"]);
    assert!(
        !out.status.success(),
        "doom loop turn must fail with non-zero exit"
    );

    let reqs = mock.recorded();
    assert_eq!(
        reqs.len(),
        5,
        "doom loop must warn at 3 and break at 5: got {}",
        reqs.len()
    );
    let req4_text = messages_text(&reqs[3]);
    assert!(
        req4_text.contains("<system-update>") && req4_text.contains("Loop detected:"),
        "{req4_text}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("tool call loop detected"), "{stdout}");
}

fn spawn_args_json(role: &str, title: &str, task_name: &str, task: &str) -> Value {
    json!({ "role": role, "title": title, "task_name": task_name, "task": task })
}

#[test]
fn v9_pty_pause_and_wait_async_wakeup_with_still_running_note() {
    let env = IsolatedEnv::new("v9-pause-wait");
    let slow_gate = Arc::new(Gate::new());
    let (slow_gate_ref, slow_entered) = (Arc::clone(&slow_gate), Arc::new(AtomicBool::new(false)));
    let slow_entered_ref = Arc::clone(&slow_entered);

    let mock = MockServer::start(move |body| {
        let combined = messages_text(body);
        if combined.contains("FAST_EXPLORE_TASK") {
            return MockReply::Sse(sse_text("FAST_REPORT_OK"));
        }
        if combined.contains("SLOW_EXPLORE_TASK") {
            slow_entered_ref.store(true, Ordering::SeqCst);
            slow_gate_ref.wait(Duration::from_secs(15));
            return MockReply::Sse(sse_text("SLOW_REPORT_OK"));
        }
        let report_batches = body["messages"].as_array().map_or(0, |msgs| {
            msgs.iter()
                .filter(|m| flatten_content(m).contains("[local runtime] subagent reports:"))
                .count()
        });
        let sse = match report_batches {
            0 => match tool_results(body).len() {
                0 => sse_tool(
                    "call_spawn_fast",
                    "spawn_agent",
                    &spawn_args_json("explorer", "FastExplorer", "fast_exp", "FAST_EXPLORE_TASK"),
                ),
                1 => sse_tool(
                    "call_spawn_slow",
                    "spawn_agent",
                    &spawn_args_json("explorer", "SlowExplorer", "slow_exp", "SLOW_EXPLORE_TASK"),
                ),
                _ => sse_text("PAUSED_WAITING_FOR_TWO"),
            },
            1 => sse_text("STILL_PAUSED_FOR_SLOW"),
            _ => sse_text("ALL_REPORTS_COMBINED"),
        };
        MockReply::Sse(sse)
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let app = PtyApp::spawn_chat(&env, 120, 36);
    app.must_wait("Ask anything");
    app.send(b"dispatch two explorers\r");
    app.must_wait("PAUSED_WAITING_FOR_TWO");
    app.must_wait("STILL_PAUSED_FOR_SLOW");

    let turn1_req = mock
        .recorded()
        .into_iter()
        .find(|req| last_user_message(req).contains("FAST_REPORT_OK"))
        .expect("Turn 1 automatic wakeup request");
    let turn1_msg = last_user_message(&turn1_req);
    assert!(
        turn1_msg.contains("Background subagents still running:")
            && turn1_msg.contains("do NOT call `wait_agent`")
            && turn1_msg.contains("SlowExplorer"),
        "Turn 1 wakeup payload must warn about still-running sibling:\n{turn1_msg}"
    );
    assert!(
        slow_entered.load(Ordering::SeqCst),
        "slow_exp must have reached mock gate before release"
    );

    slow_gate.open();
    app.must_wait("ALL_REPORTS_COMBINED");

    let turn2_req = mock
        .recorded()
        .into_iter()
        .find(|req| last_user_message(req).contains("SLOW_REPORT_OK"))
        .expect("Turn 2 automatic wakeup request");
    let turn2_msg = last_user_message(&turn2_req);
    assert!(
        !turn2_msg.contains("Background subagents still running:"),
        "Turn 2 wakeup payload must omit still-running siblings once all finished:\n{turn2_msg}"
    );
}

#[test]
fn v10_exec_wait_agent_timeout_early_fail_and_close_agent_cleanup() {
    let env = IsolatedEnv::new("v10-exec-wait-close");
    let slow_gate = Arc::new(Gate::new());
    let slow_gate_ref = Arc::clone(&slow_gate);
    let wait1_at = Arc::new(Mutex::new(None::<Instant>));
    let wait1_elapsed = Arc::new(Mutex::new(None::<Duration>));
    let wait2_at = Arc::new(Mutex::new(None::<Instant>));
    let wait2_elapsed = Arc::new(Mutex::new(None::<Duration>));
    let (w1_at, w1_el, w2_at, w2_el) = (
        Arc::clone(&wait1_at),
        Arc::clone(&wait1_elapsed),
        Arc::clone(&wait2_at),
        Arc::clone(&wait2_elapsed),
    );

    let mock = MockServer::start(move |body| {
        let combined = messages_text(body);
        if combined.contains("FAIL_SUB_TASK") {
            return MockReply::HttpError {
                status: "400 Bad Request",
                body: r#"{"error":{"message":"forced non-retryable 400","type":"invalid_request_error"}}"#.into(),
            };
        }
        if combined.contains("SLOW_SUB_TASK") {
            slow_gate_ref.wait(Duration::from_secs(15));
            return MockReply::Sse(sse_text("SLOW_LATE_OK"));
        }
        let sse = match tool_results(body).len() {
            0 => sse_tool(
                "c_spawn_fail",
                "spawn_agent",
                &spawn_args_json("explorer", "FailSub", "fail_sub", "FAIL_SUB_TASK"),
            ),
            1 => sse_tool(
                "c_spawn_slow",
                "spawn_agent",
                &spawn_args_json("explorer", "SlowSub", "slow_sub", "SLOW_SUB_TASK"),
            ),
            2 => {
                *w1_at.lock().unwrap() = Some(Instant::now());
                sse_tool(
                    "c_wait_early_fail",
                    "wait_agent",
                    &json!({ "targets": ["/root/fail_sub", "/root/slow_sub"], "wait_for": "all", "timeout_ms": 60000 }),
                )
            }
            3 => {
                *w1_el.lock().unwrap() = w1_at.lock().unwrap().take().map(|s| s.elapsed());
                *w2_at.lock().unwrap() = Some(Instant::now());
                sse_tool(
                    "c_wait_timeout",
                    "wait_agent",
                    &json!({ "targets": ["/root/slow_sub"], "wait_for": "all", "timeout_ms": 1000 }),
                )
            }
            4 => {
                *w2_el.lock().unwrap() = w2_at.lock().unwrap().take().map(|s| s.elapsed());
                sse_tool(
                    "c_close_slow",
                    "close_agent",
                    &json!({ "target": "/root/slow_sub" }),
                )
            }
            5 => sse_tool("c_list_after_close", "list_agents", &json!({})),
            _ => sse_text("V10_CLEANUP_DONE"),
        };
        MockReply::Sse(sse)
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let out = env.run_lx(&["exec", "--json", "test wait fail timeout close"]);
    assert!(
        out.status.success(),
        "V10 exec failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let w1 = wait1_elapsed.lock().unwrap().expect("wait1 elapsed");
    let w2 = wait2_elapsed.lock().unwrap().expect("wait2 elapsed");
    assert!(w1 < Duration::from_secs(5), "early-fail wait took {w1:?}");
    assert!(w2 < Duration::from_secs(4), "1s timeout wait took {w2:?}");

    let last_main = mock
        .recorded()
        .into_iter()
        .rfind(|r| tool_results(r).len() >= 6)
        .expect("6 tool results");
    let results = tool_results(&last_main);
    let res = |id: &str| {
        results
            .iter()
            .find(|(c, _)| c == id)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    let early = res("c_wait_early_fail");
    assert!(
        early.contains("timed_out: false")
            && early
                .lines()
                .any(|l| l.contains("/root/fail_sub") && l.contains("status=failed"))
            && early
                .lines()
                .any(|l| l.contains("/root/slow_sub") && l.contains("status=running")),
        "expected early-fail wait result:\n{early}"
    );
    let timed_out = res("c_wait_timeout");
    assert!(
        timed_out.contains("timed_out: true")
            && timed_out
                .lines()
                .any(|l| l.contains("/root/slow_sub") && l.contains("status=running")),
        "expected timed_out wait result:\n{timed_out}"
    );
    let listed = res("c_list_after_close");
    let slow_line = listed
        .lines()
        .find(|l| l.contains("/root/slow_sub"))
        .expect("slow_sub in list");
    assert!(
        slow_line.contains("status=cancelled") && !slow_line.contains("status=running"),
        "close_agent must immediately project cancelled:\n{listed}"
    );
}

struct EnvRestoreGuard {
    prev_home: Option<std::ffi::OsString>,
    prev_db: Option<std::ffi::OsString>,
}

impl EnvRestoreGuard {
    fn set(env: &IsolatedEnv) -> Self {
        let (prev_home, prev_db) = (std::env::var_os("HOME"), std::env::var_os("LX_TUI_DB_PATH"));
        // SAFETY: integration tests run serially (`--test-threads=1`) and restore on Drop.
        unsafe {
            std::env::set_var("HOME", &env.home);
            std::env::set_var("LX_TUI_DB_PATH", &env.db_path);
        }
        Self { prev_home, prev_db }
    }
}

impl Drop for EnvRestoreGuard {
    fn drop(&mut self) {
        // SAFETY: restores original process env on Drop when running serially.
        unsafe {
            match &self.prev_home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match &self.prev_db {
                Some(v) => std::env::set_var("LX_TUI_DB_PATH", v),
                None => std::env::remove_var("LX_TUI_DB_PATH"),
            }
        }
    }
}

fn seed_turn(db: &Database, ws: &std::path::Path, user: &str, outcome: TurnOutcome) -> String {
    let turn = db
        .begin_turn(ws, None, user, &default_model())
        .expect("begin turn");
    db.finish(
        ws,
        &turn.assistant_message_id,
        &[text_part(0, "ASSISTANT_PART")],
        &outcome,
        Usage::default(),
    )
    .expect("finish turn");
    turn.session_id
}

fn spawn_sub(
    db: &Database,
    ws: &std::path::Path,
    parent: &str,
    title: &str,
) -> lx_tui::db::chat::SubagentCommitted {
    db.begin_subagent_turn(
        ws,
        parent,
        AgentRole::Explorer,
        title,
        "subtask",
        &default_model(),
        None,
    )
    .expect("spawn subagent")
}

#[test]
fn v11_multi_instance_startup_recovery_preserves_locked_subagent() {
    let env = IsolatedEnv::new("v11-recovery-lock");
    let db = env.open_db();
    let parent_sid = seed_turn(
        &db,
        &env.ws,
        "parent turn",
        TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
    );
    let live_child = spawn_sub(&db, &env.ws, &parent_sid, "live child");
    let orphan_child = spawn_sub(&db, &env.ws, &parent_sid, "orphan child");
    drop(db);

    let _env_guard = EnvRestoreGuard::set(&env);
    let _live_lock = lx_tui::platform::try_lock_session(&live_child.child_session_id)
        .expect("lock live child")
        .expect("live child lock should be free");

    let mut app = PtyApp::spawn_chat(&env, 100, 32);
    app.must_wait("Ask anything");
    app.send(b"\x11");
    app.must_exit();
    drop(app);

    let db = env.open_db();
    let records = db
        .list_subagents(&env.ws, &parent_sid)
        .expect("list subagents");
    let live_rec = records
        .iter()
        .find(|r| r.agent_id == live_child.agent_id)
        .expect("live");
    let orphan_rec = records
        .iter()
        .find(|r| r.agent_id == orphan_child.agent_id)
        .expect("orphan");
    assert_eq!(live_rec.status, "running", "locked child must stay running");
    assert_eq!(
        orphan_rec.status, "cancelled",
        "unlocked orphan must recover to cancelled"
    );
    assert_eq!(
        db.load_chat_session(&env.ws, &live_child.child_session_id)
            .unwrap()
            .unwrap()[1]
            .status,
        "streaming"
    );
    assert_eq!(
        db.load_chat_session(&env.ws, &orphan_child.child_session_id)
            .unwrap()
            .unwrap()[1]
            .status,
        "interrupted"
    );
}

#[test]
fn v12_pty_reopen_session_with_undelivered_report_stays_strictly_silent() {
    let env = IsolatedEnv::new("v12-silent-reopen");
    let mock = MockServer::start(|_| MockReply::Sse(sse_text("SHOULD_NOT_BE_CALLED")));
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let db = env.open_db();
    let sid = seed_turn(
        &db,
        &env.ws,
        "V12_HISTORY_USER_PROMPT",
        TurnOutcome::Interrupted,
    );
    let child = spawn_sub(&db, &env.ws, &sid, "v12 child");
    let report = ReportPayload {
        title: "v12 child".into(),
        body: "V12_UNDELIVERED_REPORT_BODY".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(50),
    };
    db.finish_subagent_turn(
        &env.ws,
        &child.agent_id,
        &child.child_assistant_id,
        &[text_part(0, "V12_CHILD_DONE")],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
        Usage::default(),
        Default::default(),
        Some(&report),
    )
    .expect("finish subagent");
    assert!(
        !db.owned_subagent(&env.ws, &sid, &child.agent_id)
            .unwrap()
            .unwrap()
            .report_delivered
    );
    drop(db);

    let app = PtyApp::spawn_session(&env, &sid, 100, 34);
    app.must_wait("V12_HISTORY_USER_PROMPT");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        mock.chat_count(),
        0,
        "reopening session must send ZERO LLM requests"
    );
}

#[test]
fn v13_pty_frozen_spawn_color_and_refactored_cards() {
    let env = IsolatedEnv::new("v13-cards");
    let db = env.open_db();
    let turn = db
        .begin_turn(&env.ws, None, "verify phase 7 cards", &default_model())
        .expect("begin turn");
    let (sid, mid) = (&turn.session_id, &turn.assistant_message_id);

    let add_tool =
        |pos: i64, cid: &str, name: &str, args: serde_json::Value, res: serde_json::Value| {
            let ticket = db
                .begin_tool_call_at(&env.ws, sid, mid, cid, name, &args.to_string(), Some(pos))
                .expect("begin tool");
            db.mark_tool_running(&env.ws, &ticket).expect("running");
            db.finish_tool_call(
                &env.ws,
                &ticket,
                &ToolCallResult::completed(Some(res.to_string())),
            )
            .expect("finish tool");
        };

    // 1. Completed `spawn_agent` whose child later became `interrupted`:
    //    title color MUST stay frozen green (not yellow `■` + green verb!) and omit `· interrupted`.
    add_tool(
        0,
        "c_spawn",
        "spawn_agent",
        json!({ "role": "monitor", "title": "sleep 30", "task": "sleep 30", "reasoning_effort": "low" }),
        json!({
            "tool": "spawn_agent", "agent_id": "sub-euler", "nickname": "Euler",
            "role": "monitor", "title": "sleep 30", "status": "interrupted",
            "model": "provider-alq374/cbcn/deepseek-v4.1-flash", "reasoning_effort": "low"
        }),
    );
    // 2. `wait_agent` with `timeout_ms: 8000` -> shows `8s` (not `until done`), no inner `■`, explicit `(running)`.
    add_tool(
        1,
        "c_wait",
        "wait_agent",
        json!({ "targets": ["sub-euler"], "wait_for": "all", "timeout_ms": 8000 }),
        json!({
            "tool": "wait_agent", "all": false, "mode": "all", "timeout_ms": 8000, "timed_out": true,
            "agents": [{
                "agent_id": "sub-euler", "nickname": "Euler", "role": "monitor",
                "title": "sleep 30", "status": "running", "stopped_by_user": false
            }]
        }),
    );
    // 3. `close_agent` -> single line `(was running)`.
    add_tool(
        2,
        "c_close",
        "close_agent",
        json!({ "target": "Euler" }),
        json!({
            "tool": "close_agent", "agent_id": "sub-euler", "nickname": "Euler",
            "role": "monitor", "title": "sleep 30", "previous_status": "running"
        }),
    );
    // 4. `list_agents` -> no inner `■`, explicit `(cancelled)`.
    add_tool(
        3,
        "c_list",
        "list_agents",
        json!({}),
        json!({
            "tool": "list_agents",
            "agents": [{
                "agent_id": "sub-euler", "nickname": "Euler", "role": "monitor",
                "title": "sleep 30", "status": "cancelled", "stopped_by_user": false
            }]
        }),
    );
    db.finish(
        &env.ws,
        mid,
        &[text_part(4, "V13_CARDS_DONE")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish turn");
    drop(db);

    let app = PtyApp::spawn_session(&env, sid, 110, 36);
    app.must_wait("V13_CARDS_DONE");
    let screen = app.screen();

    // Verify `■ Spawn agent`: uniform green mark & verb, NO yellow/red, NO `· interrupted`.
    let (spawn_row, spawn_line) = app.row_idx_matching(|l| l.contains("■ Spawn agent"));
    assert!(!spawn_line.contains("interrupted"), "{spawn_line:?}");
    assert_row_no_red_yellow(&app, spawn_row, &spawn_line);
    let spawn_fgs = span_fgs(&app, spawn_row, &spawn_line, "■ Spawn agent");
    assert!(!spawn_fgs.is_empty(), "{spawn_line:?}");
    let mark_fg = spawn_fgs[0];
    assert!(
        spawn_fgs.iter().all(|&fg| fg == mark_fg),
        "■ and Spawn agent must share identical color: {spawn_fgs:?} in {spawn_line:?}"
    );
    assert!(
        screen.contains("Euler [monitor] — sleep 30 (deepseek-v4.1-flash#low)"),
        "spawn body must format model#effort without provider:\n{screen}"
    );
    assert!(
        !screen.contains("provider-alq374") && !screen.contains("effort:"),
        "must not leak provider or effort: prefix:\n{screen}"
    );

    // Verify `wait_agent`: shows `8s · timed out`, NOT `until done`, NO inner `■`, explicit `(running)`.
    let (_, wait_line) = app.row_idx_matching(|l| l.contains("■ Wait agents"));
    assert!(
        wait_line.contains("8s")
            && wait_line.contains("timed out")
            && !wait_line.contains("until done"),
        "{wait_line:?}"
    );
    assert!(
        screen.contains("└─ Euler [monitor] — sleep 30 (running)"),
        "wait target row must omit inner ■ and show (running):\n{screen}"
    );
    assert!(
        !screen.contains("└─ ■ Euler") && !screen.contains("├─ ■ Euler"),
        "inner colored ■ must be removed:\n{screen}"
    );

    // Verify `close_agent` single-line `(was running)` and `list_agents` explicit `(cancelled)`.
    assert!(
        screen.contains("└─ Euler (was running)"),
        "close_agent must be single line:\n{screen}"
    );
    assert!(
        screen.contains("└─ Euler [monitor] — sleep 30 (cancelled)"),
        "list_agents must show explicit (cancelled):\n{screen}"
    );
}

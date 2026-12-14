//! Real PTY E2E tests (V10–V15) for `lx chat` session working directory switching.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color as VteColor, NamedColor};
use lx_tui::terminal::Terminal;
use lx_tui::ui::text;
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use serde_json::{Value, json};

const COLS: u16 = 140;
const ROWS: u16 = 34;
const WAIT: Duration = Duration::from_secs(12);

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
            "lx-cwd-e2e-{}-{label}-{nanos:x}-{seq:x}",
            std::process::id()
        ));
        std::fs::create_dir_all(&raw_root).expect("create temp root");
        let root = std::fs::canonicalize(&raw_root).expect("canonical temp root");

        let home = root.join("home");
        let ws = home.join("ws");
        std::fs::create_dir_all(&ws).expect("create workspace");
        let home = std::fs::canonicalize(&home).expect("canonical home");
        let ws = std::fs::canonicalize(&ws).expect("canonical ws");

        let db_dir = root.join("db");
        std::fs::create_dir_all(&db_dir).expect("create db dir");
        let db_path = std::fs::canonicalize(&db_dir)
            .expect("canonical db dir")
            .join("lx.db");

        let db = lx_tui::db::Database::open(&db_path).expect("open isolated db");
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
        let config_dir = self.home.join(".lx-t-dev").join("config");
        std::fs::create_dir_all(&config_dir).expect("create ai config dir");
        let config_json = serde_json::to_string_pretty(&json!({
            "ai": {
                "enabled_providers": ["mock"],
                "providers": {
                    "mock": {
                        "id": "mock",
                        "type": "openai-compatible",
                        "name": "Mock",
                        "options": { "apiKey": "mock-key", "baseURL": format!("{base_url}/v1") },
                        "models": { "mock-1": { "id": "mock-1", "name": "mock-1" } }
                    }
                },
                "defaultModel": { "provider": "mock", "model": "mock-1" }
            }
        }))
        .expect("serialize ai.json");
        lx_tui::config::ai::parse_ai(&config_json).expect("valid ai.json");
        std::fs::write(config_dir.join("ai.json"), config_json).expect("write ai.json");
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

type ChatHandler = Arc<dyn Fn(&Value) -> String + Send + Sync>;

struct MockServer {
    base_url: String,
    recorded: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(handler: impl Fn(&Value) -> String + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock server");
        listener
            .set_nonblocking(true)
            .expect("set listener nonblocking");
        let port = listener.local_addr().expect("mock addr").port();
        let base_url = format!("http://127.0.0.1:{port}");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handler: ChatHandler = Arc::new(handler);
        let recorded_ref = Arc::clone(&recorded);
        let stop_ref = Arc::clone(&stop);

        let accept_thread = std::thread::spawn(move || {
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handler = Arc::clone(&handler);
                        let recorded = Arc::clone(&recorded_ref);
                        std::thread::spawn(move || {
                            handle_http_connection(stream, &handler, &recorded);
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url,
            recorded,
            stop,
            accept_thread: Some(accept_thread),
        }
    }

    fn recorded_requests(&self) -> Vec<Value> {
        self.recorded.lock().unwrap().clone()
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
    handler: &ChatHandler,
    recorded: &Mutex<Vec<Value>>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some((method, target, body)) = read_http_request(&mut stream) else {
        return;
    };
    if method == "GET" && target.ends_with("/models") {
        let payload = r#"{"object":"list","data":[{"id":"mock-1","object":"model","created":0,"owned_by":"mock"}]}"#;
        write_http_response(&mut stream, "200 OK", "application/json", payload);
    } else if method == "POST" && target.ends_with("/chat/completions") {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if parsed.get("tools").is_none() {
            let title_sse = sse_text_response("cannot generate title");
            write_http_response(&mut stream, "200 OK", "text/event-stream", &title_sse);
        } else {
            recorded.lock().unwrap().push(parsed.clone());
            let sse = handler(&parsed);
            write_http_response(&mut stream, "200 OK", "text/event-stream", &sse);
        }
    } else {
        write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    };
    let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_text.lines();
    let mut parts = lines.next()?.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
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
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let body_end = (body_start + content_length).min(buf.len());
    Some((method, target, buf[body_start..body_end].to_vec()))
}

fn write_http_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn sse_text_response(text: &str) -> String {
    let c1 = json!({ "choices": [{ "delta": { "content": text } }] });
    let c2 = json!({
        "choices": [{ "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
    });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
}

fn sse_tool_call_response(call_id: &str, name: &str, arguments_json: &str) -> String {
    let (p1, p2) = arguments_json.split_at(arguments_json.len() / 2);
    let c1 = json!({
        "choices": [{
            "delta": { "tool_calls": [{ "index": 0, "id": call_id, "type": "function", "function": { "name": name, "arguments": p1 } }] },
            "finish_reason": null
        }]
    });
    let c2 = json!({
        "choices": [{
            "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": p2 } }] },
            "finish_reason": null
        }]
    });
    let c3 = json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] });
    let c4 = json!({ "choices": [], "usage": { "prompt_tokens": 12, "completion_tokens": 8 } });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: {c3}\n\ndata: {c4}\n\ndata: [DONE]\n\n")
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

fn last_message_info(body: &Value) -> (String, String) {
    let Some(last) = body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
    else {
        return (String::new(), String::new());
    };
    let role = last
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    (role, flatten_content(last))
}

struct PtyApp {
    child: Box<dyn Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    emulator: Arc<Mutex<Terminal>>,
}

impl PtyApp {
    fn spawn(env: &IsolatedEnv) -> Self {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");

        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_lx"));
        command.arg("chat");
        command.cwd(&env.ws);
        command.env("TERM", "xterm-256color");
        command.env("HOME", &env.home);
        command.env("XDG_CONFIG_HOME", env.home.join(".config"));
        command.env("XDG_DATA_HOME", env.home.join(".local/share"));
        command.env("XDG_CACHE_HOME", env.home.join(".cache"));
        command.env("XDG_STATE_HOME", env.home.join(".local/state"));
        command.env("PATH", "/usr/bin:/bin");
        command.env("LX_TUI_DB_PATH", &env.db_path);
        command.env("LX_TUI_ENV", "dev");
        command.env("NO_PROXY", "127.0.0.1,localhost");
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "LX_ENV",
        ] {
            command.env_remove(var);
        }
        command.env("LX_TUI_PANE", "1");

        let child = pair.slave.spawn_command(command).expect("spawn lx chat");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().expect("pty writer")));
        let emulator = Arc::new(Mutex::new(Terminal::new(COLS, ROWS)));

        let sink = Arc::clone(&emulator);
        let reply_writer = Arc::clone(&writer);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let responses = sink.lock().unwrap().feed(&buffer[..n]);
                        if !responses.is_empty()
                            && let Ok(mut w) = reply_writer.lock()
                        {
                            let _ = w.write_all(&responses);
                            let _ = w.flush();
                        }
                    }
                }
            }
        });

        let app = Self {
            child,
            writer,
            emulator,
        };
        app.must_wait("Ask anything");
        app
    }

    fn send(&self, bytes: &[u8]) {
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(bytes).expect("write pty");
        writer.flush().expect("flush pty");
    }

    fn screen(&self) -> String {
        let terminal = self.emulator.lock().unwrap();
        let grid = terminal.grid();
        let cols = usize::from(terminal.size().cols);
        let rows = usize::from(terminal.size().rows);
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
        let terminal = self.emulator.lock().unwrap();
        let grid = terminal.grid();
        let cols = usize::from(terminal.size().cols);
        let rows = usize::from(terminal.size().rows);
        let width = needle.chars().count();
        for row in 0..rows {
            let mut line = String::new();
            for col in 0..cols {
                line.push(grid[Line(row as i32)][Column(col)].c);
            }
            if let Some(byte_index) = line.find(needle) {
                let col = line[..byte_index].chars().count() + width / 2;
                return Some((col as u16, row as u16));
            }
        }
        None
    }

    fn row_containing(&self, needle: &str) -> Option<(u16, String)> {
        self.screen()
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(needle))
            .map(|(idx, line)| (idx as u16, line.to_string()))
    }

    fn cell_style(&self, col: u16, row: u16) -> (VteColor, Flags) {
        let terminal = self.emulator.lock().unwrap();
        let cell = &terminal.grid()[Line(i32::from(row))][Column(usize::from(col))];
        (cell.fg, cell.flags)
    }

    fn click(&self, needle: &str) {
        let (col, row) = self
            .find(needle)
            .unwrap_or_else(|| panic!("screen missing {needle:?}\n{}", self.screen()));
        let (x, y) = (col + 1, row + 1);
        self.send(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes());
    }

    fn must_wait(&self, needle: &str) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if self.screen().contains(needle) {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        panic!("timed out waiting for {needle:?}\n{}", self.screen());
    }

    fn must_gone(&self, needle: &str) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if !self.screen().contains(needle) {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        panic!(
            "timed out waiting for {needle:?} to vanish\n{}",
            self.screen()
        );
    }

    fn must_until(&self, desc: &str, mut pred: impl FnMut(&str) -> bool) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            let screen = self.screen();
            if pred(&screen) {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        panic!(
            "timed out waiting for condition ({desc})\n{}",
            self.screen()
        );
    }

    fn must_idle(&self) {
        self.must_until("idle chat bar", |s| {
            !s.contains("Working...")
                && !s.contains("Running tools...")
                && !s.contains("Thinking...")
        });
    }

    fn must_top_rule(&self, needle: &str) {
        self.must_until(&format!("top rule contains {needle:?}"), |s| {
            s.lines()
                .any(|l| l.contains("Workspace Write") && l.contains(needle))
        });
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

fn find_col_in_row(line: &str, needle: &str) -> u16 {
    let byte_idx = line
        .find(needle)
        .unwrap_or_else(|| panic!("row missing {needle:?}: {line:?}"));
    line[..byte_idx].chars().count() as u16
}

#[test]
fn v10_slash_cd_autocomplete_hint_top_rule_and_empty_at_startup() {
    let env = IsolatedEnv::new("v10");
    let mock = MockServer::start(|_| sse_text_response("OK"));
    env.write_ai_config(&mock.base_url);
    let app = PtyApp::spawn(&env);

    app.must_top_rule("~/ws");
    app.send(b"/cd");
    app.must_wait(text::LX_CD_COMMAND_DESC);

    app.send(b"\t");
    let expected_hint = format!("/cd  {}", text::LX_CD_ARG_HINT);
    app.must_wait(&expected_hint);

    app.send(b"\r");
    app.must_wait(text::LX_CD_EMPTY_AT_STARTUP);
    assert!(
        app.screen().contains(&expected_hint),
        "/cd  [path] should remain in input:\n{}",
        app.screen()
    );
}

#[test]
fn v11_draft_cd_highlights_top_rule_updates_at_mention_and_empty_cd_resets() {
    let env = IsolatedEnv::new("v11");
    let subdir = env.ws.join("subdir");
    std::fs::create_dir_all(&subdir).expect("create subdir");
    std::fs::write(subdir.join("SUBDIR_PROBE.txt"), "probe").expect("create probe file");

    let mock = MockServer::start(|_| sse_text_response("OK"));
    env.write_ai_config(&mock.base_url);
    let app = PtyApp::spawn(&env);

    let (startup_row, startup_line) = app.row_containing("Workspace Write").expect("top rule");
    let startup_col = find_col_in_row(&startup_line, "~/ws") + 2;
    let (startup_fg, startup_flags) = app.cell_style(startup_col, startup_row);
    assert!(!startup_flags.contains(Flags::BOLD));

    app.send(b"/cd subdir\r");
    let toast_msg = text::cwd_switched_toast("~/ws/subdir");
    app.must_wait(&toast_msg);
    app.must_top_rule("~/ws/subdir");

    let (switched_row, switched_line) = app.row_containing("Workspace Write").expect("top rule");
    let subdir_col = find_col_in_row(&switched_line, "subdir");
    let (switched_fg, switched_flags) = app.cell_style(subdir_col, switched_row);
    assert_ne!(switched_fg, startup_fg);
    assert!(matches!(
        switched_fg,
        VteColor::Indexed(6) | VteColor::Named(NamedColor::Cyan | NamedColor::BrightCyan)
    ));
    assert!(switched_flags.contains(Flags::BOLD));

    app.must_gone(&toast_msg);
    app.send(b"@");
    app.must_wait(text::MENTION_PANEL_TITLE);
    app.must_wait("SUBDIR_PROBE.txt");

    app.send(b"\x1b");
    app.must_gone(text::MENTION_PANEL_TITLE);
    app.send(b"\x7f");

    app.send(b"/cd\r");
    app.must_wait("/cd  [path]");
    app.send(b"\r");
    app.must_wait(&text::cwd_switched_toast("~/ws"));
    app.must_until("top rule reverted to ~/ws", |s| {
        s.lines()
            .any(|l| l.contains("Workspace Write") && l.contains("~/ws") && !l.contains("subdir"))
    });
}

#[test]
fn v12_session_consecutive_manual_cd_coalesces_card_click_toggles_and_invalid_path_keeps_cwd() {
    let env = IsolatedEnv::new("v12");
    std::fs::create_dir_all(env.ws.join("dir_a")).expect("create dir_a");
    std::fs::create_dir_all(env.ws.join("dir_b")).expect("create dir_b");

    let mock = MockServer::start(|_| sse_text_response("MOCK_HELLO"));
    env.write_ai_config(&mock.base_url);
    let app = PtyApp::spawn(&env);

    app.send(b"hello\r");
    app.must_wait("MOCK_HELLO");
    app.must_idle();

    app.send(b"/cd dir_a\r");
    app.must_wait(&text::cwd_switched_toast("~/ws/dir_a"));
    app.must_top_rule("~/ws/dir_a");

    app.send(b"/cd ../dir_b\r");
    let toast_b = text::cwd_switched_toast("~/ws/dir_b");
    app.must_wait(&toast_b);
    app.must_gone(&toast_b);

    app.must_wait("◆ Working directory x2");
    assert!(
        app.screen().contains("cwd: ~/ws/dir_b")
            && app
                .screen()
                .contains("switched ~/ws -> ~/ws/dir_a -> ~/ws/dir_b"),
        "expected coalesced header & transition chain:\n{}",
        app.screen()
    );
    assert!(app.screen().contains("Working directory switched"));
    assert!(!app.screen().contains("<writable_root>"));

    app.click("Working directory switched");
    app.must_wait("<writable_root>");

    app.click("Working directory switched");
    app.must_gone("<writable_root>");

    app.send(b"/cd /nonexistent_verify_path_999\r");
    app.must_wait("Failed to change directory:");
    app.must_top_rule("~/ws/dir_b");
}

#[test]
fn v13_external_dir_approval_panel_deny_approve_and_allow_all_with_tool_card() {
    let env = IsolatedEnv::new("v13");
    let (ext1, ext2, ext3) = (
        env.home.join("ext1"),
        env.home.join("ext2"),
        env.home.join("ext3"),
    );
    for dir in [&ext1, &ext2, &ext3] {
        std::fs::create_dir_all(dir).expect("create external dir");
    }
    let canon = |p: &PathBuf| {
        std::fs::canonicalize(p)
            .expect("canon")
            .to_string_lossy()
            .into_owned()
    };
    let (ext1_str, ext2_str, ext3_str) = (canon(&ext1), canon(&ext2), canon(&ext3));

    let mock = MockServer::start(move |body| {
        let (role, content) = last_message_info(body);
        if role == "tool" {
            let messages = body["messages"].as_array().map_or(&[][..], Vec::as_slice);
            let prev_user = messages
                .iter()
                .rev()
                .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
                .map(flatten_content)
                .unwrap_or_default();
            if content.contains("denied") {
                return sse_text_response("DENIED_OK");
            }
            if prev_user.contains("try ext1 approve") {
                return sse_text_response("MOVED_EXT1_OK");
            }
            if prev_user.contains("try ext2 same approval") {
                return sse_text_response("MOVED_EXT2_OK");
            }
            return sse_text_response("MOVED_EXT3_OK");
        }
        let (id, dir, reason) = if content.contains("try ext1 deny") {
            ("call_cd_1", &ext1_str, "verify deny")
        } else if content.contains("try ext1 approve") {
            ("call_cd_2", &ext1_str, "verify approve")
        } else if content.contains("try ext2 same approval") {
            ("call_cd_3", &ext2_str, "verify allow all")
        } else {
            ("call_cd_4", &ext3_str, "auto approved")
        };
        let args = json!({ "directory": dir, "reason": reason }).to_string();
        sse_tool_call_response(id, "change_directory", &args)
    });
    env.write_ai_config(&mock.base_url);
    let app = PtyApp::spawn(&env);

    // Turn 1: Deny
    app.send(b"try ext1 deny\r");
    for expected in [
        text::LX_APPROVAL_CHANGE_DIR,
        text::LX_APPROVAL_FROM_LABEL,
        text::LX_APPROVAL_TO_LABEL,
        "verify deny",
        text::LX_APPROVAL_OPT_APPROVE_MOVE,
        text::LX_APPROVAL_OPT_ALLOW_ALL,
        text::LX_APPROVAL_OPT_DENY,
    ] {
        app.must_wait(expected);
    }
    app.send(b"n");
    app.must_wait("DENIED_OK");
    app.must_idle();
    app.must_top_rule("~/ws");
    assert!(mock.recorded_requests().iter().any(|req| {
        let (role, content) = last_message_info(req);
        role == "tool" && content.contains("denied")
    }));

    // Turn 2: Approve with `y`, verify tool card directly shows reason/from/to
    app.send(b"try ext1 approve\r");
    app.must_wait("Reason: verify approve");
    app.send(b"y");
    app.must_wait("MOVED_EXT1_OK");
    app.must_idle();
    app.must_wait("■ Change directory");
    app.must_wait("├─ reason: verify approve");
    assert!(
        app.screen().contains("├─ from: ~/ws") && app.screen().contains("└─ to: ~/ext1"),
        "expected direct reason/from/to tree:\n{}",
        app.screen()
    );
    app.must_top_rule("~/ext1");

    // Turn 3: Allow all for this session (`A`)
    app.send(b"try ext2 same approval\r");
    app.must_wait("Reason: verify allow all");
    app.send(b"A");
    app.must_wait(text::LX_APPROVAL_ALLOW_ALL_TOAST);
    app.must_wait("MOVED_EXT2_OK");
    app.must_idle();
    app.must_until("Auto-approve badge and ~/ext2", |s| {
        s.lines()
            .any(|l| l.contains(text::LX_APPROVAL_ALLOW_ALL_BADGE) && l.contains("~/ext2"))
    });

    // Turn 4: Subsequent external directory move succeeds without prompting
    app.send(b"try ext3 auto approved\r");
    app.must_wait("MOVED_EXT3_OK");
    app.must_idle();
    app.must_wait("└─ to: ~/ext3");
    app.must_top_rule("~/ext3");
}

#[test]
fn v14_tui_resume_missing_directory_reverts_with_warning_toast() {
    let env = IsolatedEnv::new("v14");
    let temp_wt = env.ws.join("temp_wt");
    std::fs::create_dir_all(&temp_wt).expect("create temp_wt");

    let mock = MockServer::start(|_| sse_text_response("MOCK_SEED"));
    env.write_ai_config(&mock.base_url);

    {
        let mut app = PtyApp::spawn(&env);
        app.send(b"resume seed\r");
        app.must_wait("MOCK_SEED");
        app.must_idle();

        app.send(b"/cd temp_wt\r");
        app.must_wait(&text::cwd_switched_toast("~/ws/temp_wt"));
        app.must_top_rule("~/ws/temp_wt");

        app.send(b"/exit\r");
        app.must_exit();
    }

    std::fs::remove_dir_all(&temp_wt).expect("delete temp_wt");

    let app2 = PtyApp::spawn(&env);
    app2.send(b"/resume\r");
    app2.must_wait(text::LX_HISTORY_PANEL_TITLE);
    app2.must_wait("resume seed");
    app2.send(b"\r");

    let expected_toast = text::cwd_missing_reverted_toast("~/ws/temp_wt", "~/ws");
    app2.must_wait(&expected_toast);
    app2.must_until("top rule reverted to ~/ws", |s| {
        s.lines()
            .any(|l| l.contains("Workspace Write") && l.contains("~/ws") && !l.contains("temp_wt"))
    });
}

#[test]
fn v15_tui_shell_mode_busy_cd_model_context_and_new_reset() {
    let env = IsolatedEnv::new("v15");
    let subdir = env.ws.join("subdir");
    std::fs::create_dir_all(&subdir).expect("create subdir");

    let mock = MockServer::start(|body| {
        let last_user = body["messages"]
            .as_array()
            .and_then(|arr| {
                arr.iter()
                    .rev()
                    .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
            })
            .map(flatten_content)
            .unwrap_or_default();
        if last_user.contains("slow check") {
            std::thread::sleep(Duration::from_millis(600));
            sse_text_response("SLOW_OK")
        } else {
            sse_text_response("FIRST_OK")
        }
    });
    env.write_ai_config(&mock.base_url);
    let app = PtyApp::spawn(&env);

    app.send(b"first\r");
    app.must_wait("FIRST_OK");
    app.must_idle();

    app.send(b"/cd subdir\r");
    app.must_wait(&text::cwd_switched_toast("~/ws/subdir"));
    app.must_top_rule("~/ws/subdir");

    app.send(b"!");
    app.must_wait(text::LX_INPUT_SHELL_MODE);
    app.send(b"pwd\r");
    app.must_until("shell pwd outputs ws/subdir", |s| {
        s.contains("ws/subdir") && !s.contains(text::LX_SHELL_RUNNING)
    });
    app.send(b"\x1b");
    app.must_wait("Ask anything");
    app.must_gone(text::LX_INPUT_SHELL_MODE);

    app.send(b"slow check\r");
    app.must_wait("Working...");
    app.send(b"/cd ..\r");
    app.must_wait(text::LX_CD_BUSY);
    app.must_wait("SLOW_OK");
    app.must_idle();

    let expected_cwd = format!("<cwd>{}</cwd>", subdir.display());
    assert!(
        mock.recorded_requests().iter().any(|req| {
            let messages = req["messages"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let combined = messages
                .iter()
                .map(flatten_content)
                .collect::<Vec<_>>()
                .join("\n");
            combined.contains(&expected_cwd)
                && combined.contains("<system-update>")
                && combined.contains("Working directory switched")
        }),
        "expected request with updated <cwd> ({expected_cwd}) and <system-update>:\n{:?}",
        mock.recorded_requests()
    );

    app.send(b"\x15");
    app.must_gone("/cd ..");
    app.must_wait("Ask anything");
    app.send(b"/new\r");
    app.must_until("top rule reverted to ~/ws", |s| {
        s.lines()
            .any(|l| l.contains("Workspace Write") && l.contains("~/ws") && !l.contains("subdir"))
    });
}

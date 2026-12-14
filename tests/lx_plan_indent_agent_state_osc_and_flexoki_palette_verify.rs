//! Real PTY & full-buffer E2E verification tests (V4–V8) for:
//! - V4: `update_plan` 4-col hanging indent, CJK/ASCII word-boundary wrapping, `GroupMode::Snapshot`
//!   merging, Crisp Slate / softened H1 colors, and narrow-width fallback + resize recovery;
//! - V5: Nested `lxc` (`LX_TUI_PANE=1`) `OSC 777;lx-state` staying `Working` when opening
//!   the background `TaskPage` (proving screen-scraping alone would drop to `Idle`);
//! - V6: `OSC 777;lx-state;blocked` on `ask` tool + transition to `idle`, plus legacy pane
//!   tail-scraping fallback and state clearing on `AgentKind::Claude` switch / pane exit;
//! - V7: Crisp Slate (H1-Soft) TrueColor cell inspection across all Markdown constructs, user bubble,
//!   assistant dot, emerald `Read` isolation, and ANSI Yellow editor highlight isolation;
//! - V8: Full `Lx::agent_state()` branch matrix fed via `OSC 777;lx-state` into an outer
//!   `AppState` and rendered end-to-end into `left_panel` via `TestBackend`.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color as VteColor, NamedColor, Rgb};
use lx_tui::app::state::{AppState, DetailRewindExecution, DetailTarget, Lx, SubagentRun};
use lx_tui::app::update::{create_agent_tab, feed_pane, mark_pane_exited, update_pane_agent};
use lx_tui::chat::agent::AgentRole;
use lx_tui::config::Config;
use lx_tui::db::Database;
use lx_tui::db::chat::SubagentRecord;
use lx_tui::detect::{
    AgentKind, AgentState, PaneAgentSnapshot, STATE_TAIL_LINES, arbitrate_state,
    pane_agent_snapshot,
};
use lx_tui::terminal::Terminal;
use lx_tui::tiling::PaneId;
use lx_tui::ui::left_panel::agent_items;
use lx_tui::ui::{layout, render};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(15);
const STRIPPED_ENV: &str = "HTTP_PROXY,HTTPS_PROXY,ALL_PROXY,http_proxy,https_proxy,all_proxy,LX_TUI_PANE,LX_ENV,OPENAI_API_KEY,DEEPSEEK_API_KEY,ANTHROPIC_API_KEY,GEMINI_API_KEY,GOOGLE_API_KEY,OPENROUTER_API_KEY";

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

const H1_BODY: Rgb = rgb(0xdc, 0xe2, 0xec);
const H1_STRONG: Rgb = rgb(0xf5, 0xf8, 0xfc);
const H1_QUOTE: Rgb = rgb(0x9a, 0xa6, 0xba);
const H1_COMMENT: Rgb = rgb(0x78, 0x84, 0x9a);
const H1_RULE: Rgb = rgb(0x5c, 0x66, 0x7a);
const H1_LINK: Rgb = rgb(0x60, 0xa5, 0xfa);
const H1_CONSTANT: Rgb = rgb(0x7c, 0xc4, 0xfa);
const H1_ENTITY: Rgb = rgb(0xc4, 0xb5, 0xfd);
const H1_KEYWORD: Rgb = rgb(0xf4, 0x72, 0x7c);
const H1_STRING: Rgb = rgb(0x7d, 0xd3, 0xc0);
const H1_TASK_DONE: Rgb = rgb(0x4a, 0xde, 0x80);
const H1_TASK_OPEN: Rgb = rgb(0xf5, 0xc5, 0x42);

// Softened H1 · Crisp Slate step & status tokens
const H1_GREEN: Rgb = rgb(0x56, 0xb8, 0x8e);
const H1_AMBER: Rgb = rgb(0xde, 0x8f, 0x54);
const H1_PARAM_YELLOW: Rgb = rgb(0xdf, 0xc1, 0x7a);
const H1_THINKING_EXPANDED: Rgb = rgb(0xd4, 0x8a, 0xa8);
const H1_THINKING_FOLDED: Rgb = rgb(0xa6, 0x74, 0x8a);
const H1_SYSTEM: Rgb = rgb(0x5c, 0xa8, 0xcc);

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
            "lx-h1soft-e2e-{}-{label}-{nanos:x}-{seq:x}",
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

    fn env_pairs(&self) -> [(&'static str, PathBuf); 11] {
        [
            ("TERM", PathBuf::from("xterm-256color")),
            ("COLORTERM", PathBuf::from("truecolor")),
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

    fn seed_exec_session(&self, prompt: &str) -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lx"));
        cmd.args(["exec", "--json", prompt]).current_dir(&self.ws);
        for (k, v) in self.env_pairs() {
            cmd.env(k, v);
        }
        for var in STRIPPED_ENV.split(',') {
            cmd.env_remove(var);
        }
        let out = cmd.output().expect("spawn lx exec");
        assert!(
            out.status.success(),
            "lx exec failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| {
                let v: Value = serde_json::from_str(line).ok()?;
                (v.get("type").and_then(Value::as_str) == Some("thread.started"))
                    .then(|| {
                        v.get("thread_id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .flatten()
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing thread.started in stdout:\n{}",
                    String::from_utf8_lossy(&out.stdout)
                )
            })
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

#[derive(Clone, Debug)]
struct CellInfo {
    col: u16,
    fg: VteColor,
    bg: VteColor,
    flags: Flags,
}

struct PtyApp {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    emulator: Arc<Mutex<Terminal>>,
    raw_bytes: Arc<Mutex<Vec<u8>>>,
}

impl PtyApp {
    fn spawn_session(env: &IsolatedEnv, session_id: &str, cols: u16, rows: u16) -> Self {
        Self::spawn_bin(
            env,
            env!("CARGO_BIN_EXE_lx"),
            &["chat", "--session", session_id],
            cols,
            rows,
            Some("1"),
            None,
        )
    }

    fn spawn_nested_with_outer(
        env: &IsolatedEnv,
        cols: u16,
        rows: u16,
    ) -> (Self, Arc<Mutex<AppState>>, PaneId) {
        let outer_state = Arc::new(Mutex::new(AppState::demo()));
        let outer_pane = {
            let mut st = outer_state.lock().expect("outer lock");
            let pane = st.active_tab().layout.focus();
            st.pane_mut_anywhere(pane)
                .expect("pane")
                .terminal
                .resize(cols, rows);
            update_pane_agent(&mut st, pane, snap(AgentKind::Lx, AgentState::Idle, None));
            pane
        };
        let app = Self::spawn_bin(
            env,
            env!("CARGO_BIN_EXE_lx-tui"),
            &["chat"],
            cols,
            rows,
            Some("1"),
            Some((Arc::clone(&outer_state), outer_pane)),
        );
        (app, outer_state, outer_pane)
    }

    fn spawn_bin(
        env: &IsolatedEnv,
        bin: &str,
        args: &[&str],
        cols: u16,
        rows: u16,
        lx_tui_pane: Option<&str>,
        outer: Option<(Arc<Mutex<AppState>>, PaneId)>,
    ) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut command = CommandBuilder::new(bin);
        command.args(args);
        command.cwd(&env.ws);
        for (k, v) in env.env_pairs() {
            command.env(k, v);
        }
        for var in STRIPPED_ENV.split(',') {
            command.env_remove(var);
        }
        if let Some(pane_flag) = lx_tui_pane {
            command.env("LX_TUI_PANE", pane_flag);
        }
        let child = pair.slave.spawn_command(command).expect("spawn child");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().expect("pty writer")));
        let emulator = Arc::new(Mutex::new(Terminal::new(cols, rows)));
        let raw_bytes = Arc::new(Mutex::new(Vec::new()));

        let sink = Arc::clone(&emulator);
        let reply_writer = Arc::clone(&writer);
        let raw_sink = Arc::clone(&raw_bytes);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                let chunk = &buffer[..n];
                let responses = sink.lock().expect("emu lock").feed(chunk);
                if let Some((ref outer_state, outer_pane)) = outer {
                    let mut st = outer_state.lock().expect("outer lock");
                    let _ = feed_pane(&mut st, outer_pane, chunk);
                }
                raw_sink.lock().expect("raw lock").extend_from_slice(chunk);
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
            master: pair.master,
            writer,
            emulator,
            raw_bytes,
        }
    }

    fn send(&self, bytes: &[u8]) {
        let mut writer = self.writer.lock().expect("writer lock");
        writer.write_all(bytes).expect("write pty");
        writer.flush().expect("flush pty");
    }

    fn resize(&self, cols: u16, rows: u16) {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("resize pty");
        self.emulator.lock().expect("emu lock").resize(cols, rows);
    }

    fn row_snapshot(&self, row: u16) -> (String, Vec<CellInfo>) {
        let terminal = self.emulator.lock().expect("emu lock");
        let grid = terminal.grid();
        let cols = usize::from(terminal.size().cols);
        let (mut text, mut cells) = (String::with_capacity(cols), Vec::with_capacity(cols));
        for col in 0..cols {
            let cell = &grid[Line(i32::from(row))][Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            text.push(if cell.c.is_control() { ' ' } else { cell.c });
            cells.push(CellInfo {
                col: col as u16,
                fg: cell.fg,
                bg: cell.bg,
                flags: cell.flags,
            });
        }
        (text, cells)
    }

    fn screen(&self) -> String {
        let rows = self.emulator.lock().expect("emu lock").size().rows;
        (0..rows)
            .map(|r| self.row_snapshot(r).0)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn row_idx_matching(&self, pred: impl Fn(&str) -> bool) -> (u16, String) {
        self.screen()
            .lines()
            .enumerate()
            .find(|(_, line)| pred(line))
            .map(|(idx, line)| (idx as u16, line.to_string()))
            .unwrap_or_else(|| panic!("no matching row on screen:\n{}", self.screen()))
    }

    fn span_cells_on_row(&self, row: u16, needle: &str) -> Vec<CellInfo> {
        let (text, cells) = self.row_snapshot(row);
        let byte_idx = text
            .find(needle)
            .unwrap_or_else(|| panic!("row {row} missing {needle:?}: {text:?}"));
        let char_start = text[..byte_idx].chars().count();
        cells[char_start..char_start + needle.chars().count()].to_vec()
    }

    fn span_cells(&self, needle: &str) -> (u16, String, Vec<CellInfo>) {
        let (row, line) = self.row_idx_matching(|l| l.contains(needle));
        let cells = self.span_cells_on_row(row, needle);
        (row, line, cells)
    }

    fn click(&self, needle: &str) {
        let (row, _, cells) = self.span_cells(needle);
        let col = cells[cells.len() / 2].col;
        let (x, y) = (col + 1, row + 1);
        self.send(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes());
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

    fn wait_raw_since(&self, desc: &str, start_offset: usize, needle: &[u8]) -> usize {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            {
                let raw = self.raw_bytes.lock().expect("raw lock");
                if raw.len() >= start_offset
                    && let Some(pos) = raw[start_offset..]
                        .windows(needle.len())
                        .position(|w| w == needle)
                {
                    return start_offset + pos + needle.len();
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let raw = self.raw_bytes.lock().expect("raw lock");
        let tail = String::from_utf8_lossy(&raw[raw.len().saturating_sub(512)..]).into_owned();
        panic!(
            "timed out waiting for raw PTY bytes ({desc}): {:?}\nraw tail: {tail:?}\nscreen:\n{}",
            String::from_utf8_lossy(needle),
            self.screen()
        );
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

struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn new() -> Self {
        Self(Arc::new((Mutex::new(false), Condvar::new())))
    }
    fn wait(&self, timeout: Duration) {
        let (lock, cvar) = &*self.0;
        let _ = cvar.wait_timeout_while(lock.lock().expect("gate lock"), timeout, |open| !*open);
    }
    fn open(&self) {
        let (lock, cvar) = &*self.0;
        *lock.lock().expect("gate lock") = true;
        cvar.notify_all();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.open();
    }
}

enum MockReply {
    Sse(String),
    SseStream {
        first_chunk: String,
        gate: Arc<Gate>,
        entered: Arc<AtomicBool>,
        final_chunk: String,
    },
}

type MockHandler = Arc<dyn Fn(&Value) -> MockReply + Send + Sync>;

struct MockServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(handler: impl Fn(&Value) -> MockReply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let stop = Arc::new(AtomicBool::new(false));
        let handler: MockHandler = Arc::new(handler);
        let stop_ref = Arc::clone(&stop);
        let accept_thread = std::thread::spawn(move || {
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let h = Arc::clone(&handler);
                        std::thread::spawn(move || handle_http_connection(stream, &h));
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

fn write_http_chunk(stream: &mut TcpStream, data: &str) {
    if !data.is_empty() {
        let _ = write!(stream, "{:x}\r\n{data}\r\n", data.len());
        let _ = stream.flush();
    }
}

fn handle_http_connection(mut stream: TcpStream, handler: &MockHandler) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some((method, target, body)) = read_http_request(&mut stream) else {
        return;
    };
    let reply = if method == "GET" && target.ends_with("/models") {
        (
            "200 OK",
            "application/json",
            MockReply::Sse(
                r#"{"object":"list","data":[{"id":"mock-1","object":"model","created":0,"owned_by":"mock"}]}"#
                    .into(),
            ),
        )
    } else if method == "POST" && target.ends_with("/chat/completions") {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if parsed.get("tools").is_none() {
            (
                "200 OK",
                "text/event-stream",
                MockReply::Sse(sse_text("Mock Title")),
            )
        } else {
            ("200 OK", "text/event-stream", handler(&parsed))
        }
    } else {
        (
            "404 Not Found",
            "text/plain",
            MockReply::Sse("not found".into()),
        )
    };

    match reply {
        (status, ct, MockReply::Sse(payload)) => {
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(payload.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Both);
        }
        (
            status,
            ct,
            MockReply::SseStream {
                first_chunk,
                gate,
                entered,
                final_chunk,
            },
        ) => {
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(header.as_bytes());
            write_http_chunk(&mut stream, &first_chunk);
            entered.store(true, Ordering::SeqCst);
            gate.wait(Duration::from_secs(20));
            write_http_chunk(&mut stream, &final_chunk);
            let _ = stream.write_all(b"0\r\n\r\n");
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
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

fn sse_delta(content: &str) -> String {
    format!(
        "data: {}\n\n",
        json!({ "choices": [{ "delta": { "content": content } }] })
    )
}

fn sse_stop() -> String {
    let c2 = json!({
        "choices": [{ "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
    });
    format!("data: {c2}\n\ndata: [DONE]\n\n")
}

fn sse_text(content: &str) -> String {
    format!("{}{}", sse_delta(content), sse_stop())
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

fn tool_results_count(body: &Value) -> usize {
    body["messages"].as_array().map_or(0, |msgs| {
        msgs.iter()
            .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .count()
    })
}

fn assert_all_fg(cells: &[CellInfo], expected: VteColor, label: &str) {
    assert!(!cells.is_empty(), "{label}: empty cell slice");
    for cell in cells {
        assert_eq!(cell.fg, expected, "{label}: col {}", cell.col);
    }
}

fn assert_fg_flags(
    cells: &[CellInfo],
    expected_fg: VteColor,
    required: Flags,
    forbidden: Flags,
    label: &str,
) {
    assert_all_fg(cells, expected_fg, label);
    for cell in cells {
        assert!(cell.flags.contains(required), "{label}: col {}", cell.col);
        assert!(
            !cell.flags.intersects(forbidden),
            "{label}: forbidden {:?} at col {}",
            cell.flags,
            cell.col
        );
    }
}

fn is_ansi_yellow(fg: VteColor) -> bool {
    matches!(
        fg,
        VteColor::Named(NamedColor::Yellow | NamedColor::BrightYellow) | VteColor::Indexed(3 | 11)
    )
}

fn wait_for<T>(desc: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Some(val) = f() {
            return val;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    panic!("timed out waiting for {desc}");
}

fn snap(kind: AgentKind, state: AgentState, title: Option<&str>) -> Option<PaneAgentSnapshot> {
    Some(PaneAgentSnapshot {
        kind,
        state,
        title: title.map(str::to_string),
    })
}

fn pane_lx_state(st: &AppState, pane: PaneId) -> Option<AgentState> {
    st.pane_anywhere(pane)
        .and_then(|p| p.terminal.lx_agent_state())
}

fn wait_outer_state(
    outer_state: &Arc<Mutex<AppState>>,
    outer_pane: PaneId,
    expected: AgentState,
    desc: &str,
) {
    wait_for(desc, || {
        let st = outer_state.lock().expect("outer lock");
        let pane_state = pane_lx_state(&st, outer_pane);
        let item_state = agent_items(&st)[0].state;
        (pane_state == Some(expected) && item_state == expected).then_some(())
    });
}

#[test]
fn external_terminal_rejects_lx_chat_and_allows_help() {
    for subcmd in ["chat", "agent"] {
        for pane_val in [None, Some(""), Some(" "), Some("0"), Some("false")] {
            let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_lx-tui"));
            cmd.arg(subcmd);
            match pane_val {
                Some(v) => {
                    cmd.env("LX_TUI_PANE", v);
                }
                None => {
                    cmd.env_remove("LX_TUI_PANE");
                }
            }
            let out = cmd.output().expect("run lx-tui chat/agent outside pane");
            assert!(
                !out.status.success(),
                "lx-tui {subcmd} must fail outside lx pane (LX_TUI_PANE={pane_val:?})"
            );
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("can only be launched inside an lx terminal pane"),
                "unexpected stderr for {subcmd}: {stderr:?}"
            );
        }
    }

    let help_out = std::process::Command::new(env!("CARGO_BIN_EXE_lx-tui"))
        .args(["chat", "--help"])
        .env_remove("LX_TUI_PANE")
        .output()
        .expect("run lx-tui chat --help");
    assert!(
        help_out.status.success(),
        "lx-tui chat --help must succeed outside lx pane: {help_out:?}"
    );
    let stdout = String::from_utf8_lossy(&help_out.stdout);
    assert!(
        stdout.contains("LX_TUI_PANE=1"),
        "help should document LX_TUI_PANE=1: {stdout:?}"
    );

    let daemon_help_out = std::process::Command::new(env!("CARGO_BIN_EXE_lx-tui"))
        .args(["daemon", "--help"])
        .env_remove("LX_TUI_PANE")
        .output()
        .expect("run lx-tui daemon --help");
    assert!(
        daemon_help_out.status.success(),
        "lx-tui daemon --help must remain available outside lx pane: {daemon_help_out:?}"
    );
}

#[test]
fn v4_pty_plan_hanging_indent_word_wrap_snapshot_and_narrow_fallback() {
    let env = IsolatedEnv::new("v4-plan-indent");
    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = Arc::clone(&step);
    let mock = MockServer::start(move |_| {
        let sse = match step_ref.fetch_add(1, Ordering::SeqCst) {
            0 => sse_tool(
                "call_plan_1",
                "update_plan",
                &json!({
                    "explanation": "initial pass",
                    "plan": [{ "step": "OBSOLETE_FIRST_SNAPSHOT_STEP", "status": "in_progress" }]
                }),
            ),
            1 => sse_tool(
                "call_plan_2",
                "update_plan",
                &json!({
                    "plan": [
                        { "step": "完成设计文档并锁定边界", "status": "completed" },
                        {
                            "step": "实施 PendingTurnAction 有序队列（Model/Permission/Usage/Shell）、轮末 FIFO 执行、Esc LIFO 依次撤销、steer_strip 序号展示与流中 HookGroup 暂缓，并补齐单元测试提交",
                            "status": "in_progress"
                        },
                        {
                            "step": "核对长链接 https://example.com/very/long/unbroken/path/for/plan/verification/end2end/check 折行不越界",
                            "status": "pending"
                        }
                    ]
                }),
            ),
            _ => sse_text("V4_PLAN_DONE"),
        };
        MockReply::Sse(sse)
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let sid = env.seed_exec_session("seed two consecutive update_plan calls");
    let app = PtyApp::spawn_session(&env, &sid, 90, 30);
    app.must_wait("Plan");
    app.must_wait("1/3 completed");
    app.must_wait("V4_PLAN_DONE");

    let screen = app.screen();
    assert!(!screen.contains("OBSOLETE_FIRST_SNAPSHOT_STEP"), "{screen}");
    assert!(!screen.contains('\u{fffd}'), "{screen}");

    let (_, hdr_line) = app.row_idx_matching(|l| l.contains("Plan") && l.contains("1/3 completed"));
    assert!(
        hdr_line.contains("2 updates") && hdr_line.contains("1/3 completed"),
        "merged header must show 2 updates and 1/3 completed: {hdr_line:?}"
    );

    let (in_prog_row, _) = app.row_idx_matching(|l| l.contains("[>] "));
    let (pending_row, _) = app.row_idx_matching(|l| l.contains("[ ] "));
    assert!(pending_row > in_prog_row + 1, "{screen}");

    let body_start_col = app.span_cells_on_row(in_prog_row, "实施")[0].col;
    let margin_cols = app.span_cells_on_row(in_prog_row, "[>]")[0].col - 5;
    assert_eq!(body_start_col - margin_cols, 9, "5 TREE_PAD + 4 [>] ");

    for row in (in_prog_row + 1)..pending_row {
        let (line, cells) = app.row_snapshot(row);
        assert!(
            line[usize::from(margin_cols)..].starts_with("         "),
            "[>] continuation row {row} must start with 9 spaces: {line:?}"
        );
        let first_non_ws = line
            .chars()
            .zip(cells.iter())
            .find(|(ch, c)| c.col >= margin_cols && !ch.is_whitespace())
            .map(|(_, c)| c.col)
            .expect("non-empty continuation");
        assert_eq!(first_non_ws, body_start_col, "{line:?}");
    }

    let amber = VteColor::Spec(H1_AMBER);
    let body = VteColor::Spec(H1_BODY);
    let check_col = |row: u16, needle: &str, fg: VteColor| {
        assert_all_fg(&app.span_cells_on_row(row, needle), fg, needle);
    };
    let (plan_hdr_row, _, _) = app.span_cells("■ Plan");
    check_col(plan_hdr_row, "■ Plan", VteColor::Spec(H1_GREEN));
    assert!(screen.contains("Esc LIFO"), "{screen}");
    let (esc_row, _, esc_cells) = app.span_cells("Esc");
    assert_all_fg(&esc_cells, amber, "Esc in [>] step");
    assert!(esc_row > in_prog_row && esc_row < pending_row);
    check_col(in_prog_row, "[>]", amber);
    check_col(in_prog_row, "实施", amber);
    assert_eq!(
        app.span_cells_on_row(pending_row, "核对长链接")[0].col,
        body_start_col
    );
    check_col(pending_row, "核对长链接", body);

    let (url_row, _) = app.row_idx_matching(|l| l.contains("https://example.com"));
    assert!(url_row > pending_row, "{screen}");
    let (end_url_row, _) = app.row_idx_matching(|l| l.contains("折行不越界"));
    for row in (pending_row + 1)..=end_url_row {
        let (line, _) = app.row_snapshot(row);
        assert!(
            line[usize::from(margin_cols)..].starts_with("         "),
            "[ ] URL continuation row {row} must keep 9-col hanging indent: {line:?}"
        );
    }
    check_col(url_row, "https://example.com", body);
    check_col(end_url_row, "折行不越界", body);

    // Narrow fallback resize: 12x30 -> margin=0 so `─` border starts at column 0 and Plan/step text remains visible!
    app.resize(12, 30);
    app.must_until("narrow 12x30 re-render", |s| {
        s.lines()
            .any(|l| l.starts_with('─') && l.chars().filter(|&c| c == '─').count() >= 6)
            && (s.contains("Plan") || (s.contains("[ ]") && s.contains('核') && s.contains('界')))
    });
    assert!(!app.screen().contains('\u{fffd}'), "{}", app.screen());

    // Resize back to 90x30 -> clean re-render.
    app.resize(90, 30);
    app.must_until("restored 90x30 re-render", |s| {
        s.contains("2 updates") && s.contains("1/3 completed") && s.contains("Esc LIFO")
    });
    assert!(!app.screen().contains('\u{fffd}'), "{}", app.screen());
}

#[test]
fn v5_pty_osc_lx_state_stays_working_when_background_task_panel_opens() {
    let env = IsolatedEnv::new("v5-osc-working");
    let gate = Arc::new(Gate::new());
    let entered = Arc::new(AtomicBool::new(false));
    let (gate_ref, entered_ref) = (Arc::clone(&gate), Arc::clone(&entered));

    let mock = MockServer::start(move |_| MockReply::SseStream {
        first_chunk: sse_delta("Working on long background task..."),
        gate: Arc::clone(&gate_ref),
        entered: Arc::clone(&entered_ref),
        final_chunk: sse_stop(),
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let (mut app, outer_state, outer_pane) = PtyApp::spawn_nested_with_outer(&env, 100, 30);
    app.must_wait("Ask anything");
    let mut raw_pos = app.wait_raw_since("initial idle osc", 0, b"\x1b]777;lx-state;idle\x07");
    assert_eq!(
        agent_items(&outer_state.lock().expect("outer"))
            .first()
            .map(|i| i.state),
        Some(AgentState::Idle)
    );

    app.send(b"start long work\r");
    raw_pos = app.wait_raw_since("working osc", raw_pos, b"\x1b]777;lx-state;working\x07");
    app.must_wait("Working on long background task...");
    wait_outer_state(
        &outer_state,
        outer_pane,
        AgentState::Working,
        "outer working",
    );
    assert!(entered.load(Ordering::SeqCst), "SSE gate must be held");

    // While SSE stream is STILL paused, press Down arrow to open background TaskPage.
    app.send(b"\x1b[B");
    app.must_until("task panel opens", |s| {
        s.contains("Processes") && s.contains("Agents")
    });
    let tail_lines = wait_for("Working... cleared from tail", || {
        let st = outer_state.lock().expect("outer lock");
        let tail = st
            .pane_anywhere(outer_pane)
            .expect("pane")
            .terminal
            .tail_lines(STATE_TAIL_LINES);
        let joined = tail.join("\n");
        (!joined.contains("Working...")
            && joined.contains("Processes")
            && joined.contains("Agents"))
        .then_some(tail)
    });

    // Legacy screen-scraping WOULD have lost working status; OSC 777;lx-state preserves Working!
    assert_eq!(
        arbitrate_state(AgentKind::Lx, &tail_lines),
        AgentState::Idle
    );
    {
        let st = outer_state.lock().expect("outer lock");
        assert_eq!(pane_lx_state(&st, outer_pane), Some(AgentState::Working));
        assert_eq!(agent_items(&st)[0].state, AgentState::Working);
    }

    gate.open();
    raw_pos = app.wait_raw_since("post-turn idle osc", raw_pos, b"\x1b]777;lx-state;idle\x07");
    wait_outer_state(&outer_state, outer_pane, AgentState::Idle, "outer idle");

    app.send(b"\x1b");
    app.must_until("task panel closed", |s| {
        !s.contains("Processes · Agents") && s.contains("Ask anything")
    });
    app.send(b"/exit\r");
    let _ = app.wait_raw_since("exit none osc", raw_pos, b"\x1b]777;lx-state;none\x07");
    app.must_exit();
    assert_eq!(
        pane_lx_state(&outer_state.lock().expect("outer"), outer_pane),
        None
    );
}

#[test]
fn v6_pty_osc_lx_state_blocked_on_ask_tool_and_legacy_fallback() {
    let env = IsolatedEnv::new("v6-osc-blocked");
    let mock = MockServer::start(|body| {
        if tool_results_count(body) == 0 {
            MockReply::Sse(sse_tool(
                "call_ask_1",
                "ask",
                &json!({
                    "questions": [{
                        "id": "pick_mode",
                        "header": "Choice",
                        "question": "Select build mode?",
                        "multi_select": false,
                        "options": [
                            { "label": "Alpha", "description": "Fast mode" },
                            { "label": "Beta", "description": "Safe mode" }
                        ]
                    }]
                }),
            ))
        } else {
            MockReply::Sse(sse_text("V6_ASK_DONE"))
        }
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let (mut app, outer_state, outer_pane) = PtyApp::spawn_nested_with_outer(&env, 100, 30);
    app.must_wait("Ask anything");
    let mut raw_pos = app.wait_raw_since("initial idle osc", 0, b"\x1b]777;lx-state;idle\x07");

    app.send(b"need interactive choice\r");
    app.must_wait("Select build mode?");
    app.must_wait("Alpha");
    raw_pos = app.wait_raw_since("blocked osc", raw_pos, b"\x1b]777;lx-state;blocked\x07");
    wait_outer_state(
        &outer_state,
        outer_pane,
        AgentState::Blocked,
        "outer blocked",
    );

    app.send(b"\r");
    app.must_wait("V6_ASK_DONE");
    raw_pos = app.wait_raw_since("post-ask idle osc", raw_pos, b"\x1b]777;lx-state;idle\x07");
    wait_outer_state(&outer_state, outer_pane, AgentState::Idle, "outer idle");

    app.send(b"/exit\r");
    let _ = app.wait_raw_since("exit none osc", raw_pos, b"\x1b]777;lx-state;none\x07");
    app.must_exit();

    // Legacy fallback (no OSC 777;lx-state) + AgentKind switch & mark_pane_exited clearing.
    let mut st = AppState::demo();
    let legacy_pane = create_agent_tab(&mut st, 0, "lx").expect("legacy tab");
    feed_pane(&mut st, legacy_pane, b"\x1b[?1049hWorking...\r\n");
    assert_eq!(pane_lx_state(&st, legacy_pane), None);
    let legacy_tail = st
        .pane_anywhere(legacy_pane)
        .unwrap()
        .terminal
        .tail_lines(STATE_TAIL_LINES);
    assert_eq!(
        arbitrate_state(AgentKind::Lx, &legacy_tail),
        AgentState::Working
    );
    update_pane_agent(
        &mut st,
        legacy_pane,
        pane_agent_snapshot("lx", &legacy_tail, None),
    );
    assert_eq!(
        agent_items(&st)
            .iter()
            .find(|item| item.pane_id == legacy_pane)
            .expect("legacy item")
            .state,
        AgentState::Working
    );

    for clear_via_exit in [false, true] {
        let pane = create_agent_tab(&mut st, 0, "lxc").expect("osc tab");
        update_pane_agent(&mut st, pane, snap(AgentKind::Lx, AgentState::Idle, None));
        feed_pane(&mut st, pane, b"\x1b[?1049h\x1b]777;lx-state;working\x07");
        assert_eq!(pane_lx_state(&st, pane), Some(AgentState::Working));
        if clear_via_exit {
            mark_pane_exited(&mut st, pane);
        } else {
            update_pane_agent(
                &mut st,
                pane,
                snap(AgentKind::Claude, AgentState::Idle, None),
            );
        }
        assert_eq!(pane_lx_state(&st, pane), None);
    }
}

#[test]
fn v7_pty_h1_soft_truecolor_cells_and_isolation() {
    let env = IsolatedEnv::new("v7-h1-soft");
    std::fs::write(env.ws.join("demo.txt"), "hello crisp slate\n").expect("seed demo.txt");
    std::fs::create_dir_all(env.ws.join("subdir")).expect("create subdir");

    let md_reply = concat!(
        "<think>thinkStepBody **thinkBold** `thinkCode`</think>",
        "# CrispSlateTitle\n\n",
        "plainBody **strongWord** *italWord* *outItal **innerBold*** `codeTok` [docLink](https://example.com)\n\n",
        "~~strikeWord~~ ***biWord*** **[boldLink](https://example.com)**\n\n",
        "- bulletItem\n",
        "- [x] doneTask\n",
        "- [ ] openTask\n\n",
        "> quoteBody **quoteBold** **bold [qLink](https://example.com)** `quoteCode`\n\n",
        "| ColA | ColB |\n",
        "|---|---|\n",
        "| cellVal | ok |\n\n",
        "```rust\n",
        "fn demo() -> String { let s = \"hi\"; let n = 42; // note\n",
        " s }\n",
        "```"
    );
    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = Arc::clone(&step);
    let reply_owned = md_reply.to_string();
    let mock = MockServer::start(move |_| {
        let sse = match step_ref.fetch_add(1, Ordering::SeqCst) {
            0 => sse_tool("call_read_1", "read", &json!({ "path": "demo.txt" })),
            _ => sse_text(&reply_owned),
        };
        MockReply::Sse(sse)
    });
    env.write_ai_config("mock", "mock-1", &mock.base_url);

    let sid = env.seed_exec_session("USER_PROMPT_TOKEN");
    let app = PtyApp::spawn_session(&env, &sid, 110, 52);
    for needle in [
        "USER_PROMPT_TOKEN",
        "read 1 file",
        "CrispSlateTitle",
        "cellVal",
        "// note",
    ] {
        app.must_wait(needle);
    }

    use Flags as F;

    let chk_slice = |cells: &[CellInfo], col: Rgb, req: Flags, forb: Flags, lbl: &str| {
        assert_fg_flags(cells, VteColor::Spec(col), req, forb, lbl);
    };
    let chk_thought = |cells: &[CellInfo], col: Rgb, lbl: &str| {
        chk_slice(&cells[..1], col, F::empty(), F::BOLD, lbl);
        chk_slice(&cells[2..], col, F::empty(), F::BOLD, lbl);
    };
    macro_rules! chk {
        ($r:expr, $n:expr, $c:expr, $req:expr, $forb:expr) => {
            chk_slice(&app.span_cells_on_row($r, $n), $c, $req, $forb, $n);
        };
        ($r:expr, $n:expr, $c:expr) => {
            assert_all_fg(&app.span_cells_on_row($r, $n), VteColor::Spec($c), $n);
        };
    }

    // Expand summary group to verify softened H1 Read (#56b88e), param (#dfc17a), and folded Thinking (#a6748a).
    app.click("read 1 file");
    app.must_wait("■ Read");
    app.must_wait("● Thought");
    assert_all_fg(
        &app.span_cells("■ Read").2,
        VteColor::Spec(H1_GREEN),
        "Read",
    );
    assert_all_fg(
        &app.span_cells("demo.txt").2,
        VteColor::Spec(H1_PARAM_YELLOW),
        "path",
    );
    let (thought_row, _, t_fold_cells) = app.span_cells("● Thought");
    chk_thought(&t_fold_cells, H1_THINKING_FOLDED, "folded Thought");

    // Click `● Thought` to expand and verify #d48aa8 + dimmed rich markdown inside <think>.
    app.click("● Thought");
    app.must_wait("thinkStepBody");
    let t_exp_cells = app.span_cells_on_row(thought_row, "● Thought");
    chk_thought(&t_exp_cells, H1_THINKING_EXPANDED, "expanded Thought");
    let (think_body_row, _, _) = app.span_cells("thinkStepBody");

    // User message `> ` prefix (#5ca8cc + BOLD) + plain text (#dce2ec) on Indexed(236).
    let (user_row, _, user_cells) = app.span_cells("USER_PROMPT_TOKEN");
    let user_prefix_cells = app.span_cells_on_row(user_row, "> ");
    chk_slice(
        &user_prefix_cells[..1],
        H1_SYSTEM,
        F::BOLD,
        F::empty(),
        "user >",
    );
    assert_eq!(user_prefix_cells[0].bg, VteColor::Indexed(236));
    assert_all_fg(&user_cells, VteColor::Spec(H1_BODY), "user prompt fg");
    for cell in &user_cells {
        assert_eq!(cell.bg, VteColor::Indexed(236), "col {}", cell.col);
    }

    let (heading_row, _, _) = app.span_cells("CrispSlateTitle");
    let (para_row, _, _) = app.span_cells("plainBody");
    let (para2_row, _, _) = app.span_cells("strikeWord");
    let (bullet_row, _, _) = app.span_cells("bulletItem");
    let (done_row, _, _) = app.span_cells("doneTask");
    let (open_row, _, _) = app.span_cells("openTask");
    let (quote_row, _, _) = app.span_cells("quoteBody");
    let (table_row, _, _) = app.span_cells("cellVal");
    let (top_row, _, _) = app.span_cells("┌");
    let (code_row, _, fn_cells) = app.span_cells("fn demo()");

    chk!(think_body_row, "thinkStepBody", H1_BODY, F::DIM, F::BOLD);
    chk!(
        think_body_row,
        "thinkBold",
        H1_STRONG,
        F::BOLD | F::DIM,
        F::ITALIC
    );
    chk!(think_body_row, "thinkCode", H1_CONSTANT, F::DIM, F::BOLD);
    chk!(
        heading_row,
        "CrispSlateTitle",
        H1_ENTITY,
        F::BOLD | F::UNDERLINE,
        F::ITALIC
    );
    chk!(para_row, "strongWord", H1_STRONG, F::BOLD, F::ITALIC);
    chk!(para_row, "italWord", H1_BODY, F::ITALIC, F::BOLD);
    chk!(para_row, "outItal", H1_BODY, F::ITALIC, F::BOLD);
    chk!(
        para_row,
        "innerBold",
        H1_STRONG,
        F::BOLD | F::ITALIC,
        F::empty()
    );
    chk!(para_row, "docLink", H1_LINK, F::UNDERLINE, F::empty());
    chk!(
        para2_row,
        "strikeWord",
        H1_BODY,
        F::STRIKEOUT,
        F::BOLD | F::ITALIC
    );
    chk!(
        para2_row,
        "biWord",
        H1_STRONG,
        F::BOLD | F::ITALIC,
        F::STRIKEOUT
    );
    chk!(
        para2_row,
        "boldLink",
        H1_LINK,
        F::BOLD | F::UNDERLINE,
        F::ITALIC
    );
    chk!(done_row, "doneTask", H1_BODY, F::empty(), F::STRIKEOUT);
    chk!(
        quote_row,
        "quoteBody",
        H1_QUOTE,
        F::empty(),
        F::ITALIC | F::BOLD
    );
    chk!(quote_row, "quoteBold", H1_QUOTE, F::BOLD, F::ITALIC);
    chk!(
        quote_row,
        "qLink",
        H1_LINK,
        F::BOLD | F::UNDERLINE,
        F::ITALIC
    );

    let code_tok = app.span_cells_on_row(para_row, "codeTok");
    assert_all_fg(&code_tok, VteColor::Spec(H1_CONSTANT), "codeTok");
    for cell in &code_tok {
        assert_eq!(cell.bg, VteColor::Named(NamedColor::Background));
    }

    assert_all_fg(&fn_cells[..2], VteColor::Spec(H1_KEYWORD), "rust fn");
    chk!(heading_row, "●", H1_BODY);
    chk!(para_row, "plainBody", H1_BODY);
    chk!(bullet_row, "bulletItem", H1_BODY);
    chk!(bullet_row, "•", H1_LINK);
    chk!(done_row, "[x]", H1_TASK_DONE);
    chk!(open_row, "openTask", H1_BODY);
    chk!(open_row, "[ ]", H1_TASK_OPEN);
    chk!(quote_row, "quoteCode", H1_CONSTANT);
    chk!(table_row, "cellVal", H1_BODY);
    chk!(top_row, "┌", H1_RULE);
    chk!(table_row, "│", H1_RULE);
    chk!(code_row, "▎", H1_RULE);
    chk!(code_row, "String", H1_ENTITY);
    chk!(code_row, "\"hi\"", H1_STRING);
    chk!(code_row, "42", H1_CONSTANT);
    chk!(code_row, "// note", H1_COMMENT);

    // System event `◆ Working directory` (#5ca8cc, BOLD) + `→` arrow (#5ca8cc, BOLD).
    app.send(b"/cd subdir\r");
    let cd_toast = lx_tui::ui::text::cwd_switched_toast("~/ws/subdir");
    app.must_wait(&cd_toast);
    app.must_wait("◆ Working directory");
    app.must_until("cd toast cleared", |s| !s.contains(&cd_toast));
    let (sys_row, _, sys_cells) = app.span_cells("◆ Working directory");
    chk_slice(&sys_cells, H1_SYSTEM, F::BOLD, F::DIM, "◆ Working dir");
    let (arrow_row, _, arrow_cells) = app.span_cells(" → ");
    assert!(arrow_row > sys_row);
    chk_slice(&arrow_cells, H1_SYSTEM, F::BOLD, F::DIM, "◆ arrow");

    // Editor markdown highlight isolation: `# EditorHead` uses ANSI Yellow, NOT Crisp Slate RGB.
    app.send(b"# EditorHead");
    app.must_wait("# EditorHead");
    let (ed_row, _, ed_hash) = app.span_cells("# EditorHead");
    for cell in &ed_hash[..1] {
        assert!(is_ansi_yellow(cell.fg) && !matches!(cell.fg, VteColor::Spec(..)));
        assert!(cell.flags.contains(Flags::DIM));
    }
    for cell in app.span_cells_on_row(ed_row, "EditorHead") {
        assert!(is_ansi_yellow(cell.fg) && !matches!(cell.fg, VteColor::Spec(..)));
        assert!(cell.flags.contains(Flags::BOLD));
    }
}

fn state_to_osc_bytes(agent_state: AgentState) -> &'static [u8] {
    match agent_state {
        AgentState::Working => b"\x1b]777;lx-state;working\x07",
        AgentState::Blocked => b"\x1b]777;lx-state;blocked\x07",
        AgentState::Idle | AgentState::Unknown => b"\x1b]777;lx-state;idle\x07",
    }
}

fn sample_running_subagent() -> SubagentRun {
    SubagentRun::from_record(&SubagentRecord {
        agent_id: "sub-matrix".into(),
        nickname: None,
        agent_path: "/root/sub".into(),
        child_session_id: "child-matrix".into(),
        parent_session_id: "ses-matrix".into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: "mock".into(),
        model_id: "mock-1".into(),
        model_variant: None,
        status: "running".into(),
        title: "matrix worker".into(),
        created_at_ms: 1,
        completed_at_ms: None,
        report_json: None,
        report_delivered: false,
    })
}

#[test]
fn v8_full_agent_state_matrix_and_left_panel_buffer_render() {
    let mut lx_bg = Lx::new();
    lx_bg.background_tasks = 1;
    assert_eq!(lx_bg.agent_state(), AgentState::Working);

    let mut lx_btw_load = Lx::new();
    lx_btw_load.btw.ensure_thread("qa-load").pending_recipients = 1;
    assert_eq!(lx_btw_load.agent_state(), AgentState::Working);

    let mut lx_btw_cmp = Lx::new();
    assert!(
        lx_btw_cmp
            .btw
            .ensure_thread("qa-cmp")
            .compact
            .start("cmp-1".into(), 10)
    );
    assert_eq!(lx_btw_cmp.agent_state(), AgentState::Working);

    let mut lx_det_rw = Lx::new();
    lx_det_rw.detail_rewind.executing = Some(DetailRewindExecution {
        operation_id: "op-1".into(),
        target: DetailTarget::Btw("th-1".into()),
    });
    assert_eq!(lx_det_rw.agent_state(), AgentState::Working);

    let mut lx_blocked = Lx::new();
    lx_blocked.background_tasks = 1;
    lx_blocked.chat.status.blocked_subagents = 1;
    assert_eq!(lx_blocked.agent_state(), AgentState::Blocked);

    let mut lx_main_stopped = Lx::new();
    lx_main_stopped.agents.runs.push(sample_running_subagent());
    assert_eq!(lx_main_stopped.agent_state(), AgentState::Working);
    lx_main_stopped.chat.main_stopped = true;
    assert_eq!(lx_main_stopped.agent_state(), AgentState::Idle);

    let branch_states = [
        ("bg-tasks", lx_bg.agent_state()),
        ("btw-load", lx_btw_load.agent_state()),
        ("btw-compact", lx_btw_cmp.agent_state()),
        ("detail-rewind", lx_det_rw.agent_state()),
        ("blocked-subagents", lx_blocked.agent_state()),
        ("main-stopped-subagent", lx_main_stopped.agent_state()),
    ];

    let mut outer_state = AppState::demo();
    let first_pane = outer_state.active_tab().layout.focus();
    let mut panes = vec![first_pane];
    for _ in 1..branch_states.len() {
        panes.push(create_agent_tab(&mut outer_state, 0, "lxc").expect("create tab"));
    }

    for (idx, (&pane_id, (label, agent_state))) in
        panes.iter().zip(branch_states.iter()).enumerate()
    {
        let title = format!("lx-native · {label}");
        update_pane_agent(
            &mut outer_state,
            pane_id,
            snap(AgentKind::Lx, AgentState::Idle, Some(&title)),
        );
        feed_pane(&mut outer_state, pane_id, b"\x1b[?1049h");
        feed_pane(&mut outer_state, pane_id, state_to_osc_bytes(*agent_state));
        assert_eq!(
            pane_lx_state(&outer_state, pane_id),
            Some(*agent_state),
            "pane {idx} ({label})"
        );
    }

    let config = Config::default();
    let area = Rect::new(0, 0, 180, 40);
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(area.width, area.height)).expect("backend");
    terminal
        .draw(|frame| render(frame, &outer_state, &config))
        .expect("draw full ui");
    let buf = terminal.backend().buffer();

    let s = &outer_state;
    let view = layout::compute(
        area,
        &config,
        s.sidebar_collapsed,
        s.sidebar_width,
        s.prompt_collapsed,
        s.prompt_width,
        s.prompt_left,
        s.panes_collapsed,
    );
    assert!(!view.compact, "180x40 must use desktop layout");
    let sections =
        layout::sidebar_sections(view.left_panel, outer_state.agents_collapsed).expect("sections");

    let items = agent_items(&outer_state);
    assert_eq!(items.len(), branch_states.len());
    for (idx, (item, (label, expected_state))) in items.iter().zip(branch_states.iter()).enumerate()
    {
        assert_eq!(item.state, *expected_state, "item {idx} ({label})");
        let cell = &buf[(sections.agents.x + 2, sections.agents.y + (idx as u16) * 2)];
        match expected_state {
            AgentState::Working => {
                assert_eq!(cell.symbol(), "●", "{label}");
                assert_eq!(cell.fg, Color::Green, "{label}");
                assert!(cell.modifier.contains(Modifier::BOLD), "{label}");
            }
            AgentState::Blocked => {
                assert_eq!(cell.symbol(), "●", "{label}");
                assert_eq!(cell.fg, Color::Yellow, "{label}");
                assert!(cell.modifier.contains(Modifier::BOLD), "{label}");
            }
            AgentState::Idle | AgentState::Unknown => {
                assert_eq!(cell.symbol(), "○", "{label}");
                assert_eq!(cell.fg, Color::Reset, "{label}");
                assert!(cell.modifier.contains(Modifier::DIM), "{label}");
            }
        }
    }
}

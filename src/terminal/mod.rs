//! 终端仿真：alacritty_terminal 的纯内存封装，字节进、画面出，不触碰 IO。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event as EmulatorEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection as TermSelection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{
    Config as EmulatorConfig, RenderableContent, Term, TermMode, viewport_to_point,
};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};
use alacritty_terminal::vte::{Params, Parser, Perform};
use ratatui::layout::Rect;

use crate::detect::AgentState;

/// 回滚缓冲行数。
const SCROLLBACK_LINES: usize = 10_000;

/// 终端网格尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

/// 收集仿真器回调事件；Term 持有其克隆，Terminal 读取同一队列。
#[derive(Debug, Clone, Default)]
struct Listener {
    events: Arc<Mutex<Vec<EmulatorEvent>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: EmulatorEvent) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

/// 滚轮去向：由终端当前模式决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelRouting {
    /// 应用启用了鼠标上报（1000/1002/1003）：滚轮编码后写入 PTY。
    MouseReport,
    /// 备用屏且启用 alternate scroll（DECSET 1007）：滚轮转成方向键写入 PTY。
    AlternateScroll,
    /// 默认：滚动本地回滚缓冲。
    HostScroll,
}

/// 旁观解析器：记录清屏（ED2）与嵌套 `lx` 右键透传区 / 会话绑定 / 工作目录 / 运行状态 OSC，供 `feed` 消费。
#[derive(Debug, Default)]
struct ClearWatcher {
    erase_display: bool,
    lx_rc_update: Option<Option<Rect>>,
    lx_session_update: Option<Option<String>>,
    lx_cwd_update: Option<Option<PathBuf>>,
    lx_agent_state_update: Option<Option<AgentState>>,
    lx_open_workspace_update: Option<PathBuf>,
    lx_open_preview_update: Option<(Option<u32>, Option<String>)>,
    osc_cwd_update: Option<String>,
}

impl Perform for ClearWatcher {
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        if action == 'J' && intermediates.is_empty() {
            let mode = params
                .iter()
                .next()
                .and_then(|param| param.first())
                .copied()
                .unwrap_or(0);
            if mode == 2 {
                self.erase_display = true;
            }
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        match params {
            [b"777", b"lx-rc", payload] => {
                if *payload == b"none" {
                    self.lx_rc_update = Some(None);
                } else if let Some(rect) = parse_lx_rc_rect(payload) {
                    self.lx_rc_update = Some(Some(rect));
                }
            }
            [b"777", b"lx-session", payload] => {
                if *payload == b"none" {
                    self.lx_session_update = Some(None);
                } else if let Some(session_id) = parse_lx_session_id(payload) {
                    self.lx_session_update = Some(Some(session_id));
                }
            }
            params if params.len() >= 3 && params[0] == b"777" && params[1] == b"lx-cwd" => {
                if params.len() == 3 && params[2] == b"none" {
                    self.lx_cwd_update = Some(None);
                } else {
                    let joined = join_osc_params(&params[2..]);
                    if let Some(path) = parse_lx_cwd(&joined) {
                        self.lx_cwd_update = Some(Some(path));
                    }
                }
            }
            [b"777", b"lx-state", payload] => {
                if *payload == b"none" {
                    self.lx_agent_state_update = Some(None);
                } else if let Some(state) = parse_lx_agent_state(payload) {
                    self.lx_agent_state_update = Some(Some(state));
                }
            }
            params
                if params.len() >= 3
                    && params[0] == b"777"
                    && params[1] == b"lx-open-workspace" =>
            {
                let joined = join_osc_params(&params[2..]);
                if let Some(path) = parse_lx_cwd(&joined) {
                    self.lx_open_workspace_update = Some(path);
                }
            }
            params
                if params.len() >= 3 && params[0] == b"777" && params[1] == b"lx-open-preview" =>
            {
                let joined = join_osc_params(&params[2..]);
                if let Some(target) = parse_lx_open_preview(&joined) {
                    self.lx_open_preview_update = Some(target);
                }
            }
            // `OSC 9;9;<path>`：Windows Terminal / PowerShell CWD 上报序列。
            params if params.len() >= 3 && params[0] == b"9" && params[1] == b"9" => {
                let joined = join_osc_params(&params[2..]);
                if let Some(cwd) = parse_osc_cwd_raw(&joined) {
                    self.osc_cwd_update = Some(cwd);
                }
            }
            // `OSC 7;file://<host>/<path>`：跨平台标准终端 CWD 上报序列。
            params if params.len() >= 2 && params[0] == b"7" => {
                let joined = join_osc_params(&params[1..]);
                if let Some(cwd) = parse_osc7_uri(&joined) {
                    self.osc_cwd_update = Some(cwd);
                }
            }
            _ => {}
        }
    }
}

/// 将被 VTE 按 `;` 切分的 OSC 参数切片重新拼回原始字节载荷。
fn join_osc_params(parts: &[&[u8]]) -> Vec<u8> {
    let total_len: usize =
        parts.iter().map(|part| part.len()).sum::<usize>() + parts.len().saturating_sub(1);
    let mut joined = Vec::with_capacity(total_len);
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            joined.push(b';');
        }
        joined.extend_from_slice(part);
    }
    joined
}

/// 解析 `OSC 9;9;<path>` 原始路径载荷并规范化。
fn parse_osc_cwd_raw(payload: &[u8]) -> Option<String> {
    if payload.is_empty() || payload.len() > 4096 {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    normalize_remote_cwd(text)
}

/// 解析 `OSC 7;file://[host]/<path>` URI 并规范化为统一 `/` 分隔路径。
fn parse_osc7_uri(payload: &[u8]) -> Option<String> {
    if payload.is_empty() || payload.len() > 4096 {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?.trim();
    let prefix = text.get(..7)?;
    if !prefix.eq_ignore_ascii_case("file://") {
        return None;
    }
    let after_scheme = &text[7..];
    let slash_idx = after_scheme.find('/')?;
    let raw_path = &after_scheme[slash_idx..];
    let decoded = percent_decode_utf8(raw_path)?;
    if decoded.is_empty() || decoded.len() > 4096 || decoded.chars().any(char::is_control) {
        return None;
    }
    let bytes = decoded.as_bytes();
    let trimmed = if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && matches!(bytes.get(3), None | Some(b'/'))
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    normalize_remote_cwd(trimmed)
}

/// 对 URI 路径段执行 RFC 3986 `%XX` 解码并校验 UTF-8 完整性。
fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let hi = hex_nibble(*bytes.get(idx + 1)?)?;
            let lo = hex_nibble(*bytes.get(idx + 2)?)?;
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 将 Windows / POSIX 远端目录规范化为统一 `/` 分隔格式：
/// - Windows 盘符根统一为 `D:/`（盘符大写）；普通目录去除尾 `/`（`D:/project`）；
/// - POSIX 根保留 `/`，普通目录去除尾 `/`（`/Users/foo`）；
/// - 拒绝相对路径与非法载荷。
pub fn normalize_remote_cwd(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.chars().any(char::is_control) {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes.len() > 2 && bytes[2] != b'/' {
            return None;
        }
        let drive = (bytes[0] as char).to_ascii_uppercase();
        let rest = normalized[2..].trim_end_matches('/');
        if rest.is_empty() {
            return Some(format!("{drive}:/"));
        }
        return Some(format!("{drive}:{rest}"));
    }
    if normalized.starts_with('/') {
        let is_unc = normalized.starts_with("//");
        let rest = normalized.trim_start_matches('/').trim_end_matches('/');
        if rest.is_empty() {
            return Some("/".to_string());
        }
        if is_unc {
            return Some(format!("//{rest}"));
        }
        return Some(format!("/{rest}"));
    }
    None
}

/// 解析 `OSC 777;lx-cwd;<path>` 载荷：仅接受非空、无控制字符、绝对路径且长度不超过 4096 字节的 UTF-8 路径。
fn parse_lx_cwd(payload: &[u8]) -> Option<PathBuf> {
    if payload.is_empty() || payload.len() > 4096 {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        return None;
    }
    Some(path.to_path_buf())
}

/// 解析 `OSC 777;lx-open-preview;<round>|<call_id>` 载荷：至少包含有效 `round_index` 或 `call_id`。
fn parse_lx_open_preview(raw: &[u8]) -> Option<(Option<u32>, Option<String>)> {
    let text = std::str::from_utf8(raw).ok()?.trim();
    if text.is_empty() || text.len() > 160 || text.chars().any(char::is_control) {
        return None;
    }
    let (round_part, call_part) = text.split_once('|').unwrap_or((text, ""));
    let round_index = if round_part.is_empty() {
        None
    } else {
        round_part.parse::<u32>().ok().filter(|&r| r >= 1)
    };
    let call_id = if call_part.is_empty() {
        None
    } else if call_part.len() <= 128
        && !call_part
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        Some(call_part.to_string())
    } else {
        return None;
    };
    if round_index.is_none() && call_id.is_none() {
        return None;
    }
    Some((round_index, call_id))
}

/// 解析 `OSC 777;lx-session;<id>` 载荷：仅接受非空、无控制/空白字符且长度不超过 128 字节的 UTF-8 标识。
fn parse_lx_session_id(payload: &[u8]) -> Option<String> {
    if payload.is_empty() || payload.len() > 128 {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?.trim();
    if text.is_empty() || text.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    Some(text.to_string())
}

/// 解析 `OSC 777;lx-state;<state>` 载荷；仅接受 `working` / `blocked` / `idle`。
fn parse_lx_agent_state(payload: &[u8]) -> Option<AgentState> {
    match payload {
        b"working" => Some(AgentState::Working),
        b"blocked" => Some(AgentState::Blocked),
        b"idle" => Some(AgentState::Idle),
        _ => None,
    }
}

/// 解析 `OSC 777;lx-rc;x,y,w,h` 矩形载荷；仅接受非空矩形。
fn parse_lx_rc_rect(payload: &[u8]) -> Option<Rect> {
    let text = std::str::from_utf8(payload).ok()?;
    let mut parts = text.split(',');
    let x = parts.next()?.parse::<u16>().ok()?;
    let y = parts.next()?.parse::<u16>().ok()?;
    let w = parts.next()?.parse::<u16>().ok()?;
    let h = parts.next()?.parse::<u16>().ok()?;
    if parts.next().is_some() || w == 0 || h == 0 {
        return None;
    }
    Some(Rect::new(x, y, w, h))
}

/// 单个窗格的终端仿真状态。
pub struct Terminal {
    term: Term<Listener>,
    parser: Processor,
    clear_parser: Parser,
    clear_watcher: ClearWatcher,
    events: Arc<Mutex<Vec<EmulatorEvent>>>,
    size: GridSize,
    title: Option<String>,
    lx_right_click_zone: Option<Rect>,
    /// 嵌套 `lx` 经 `OSC 777;lx-session` 上报的当前会话 ID（不随备用屏退出清空）。
    lx_session_id: Option<String>,
    /// 最近一次 `feed` 捕获到的 `lx-session` 变更，供应用层同步侧栏绑定。
    lx_session_update: Option<Option<String>>,
    /// 嵌套 `lx` 经 `OSC 777;lx-cwd` 上报的当前会话工作目录；仅备用屏有效。
    lx_cwd: Option<PathBuf>,
    /// 嵌套 `lx` 经 `OSC 777;lx-state` 上报的权威运行状态；仅备用屏有效。
    lx_agent_state: Option<AgentState>,
    /// 最近一次 `feed` 捕获到的 `lx-state` 变更，供应用层即时更新侧栏运行状态。
    lx_agent_state_update: Option<Option<AgentState>>,
    /// 最近一次 `feed` 捕获到的 `lx-open-workspace` 路径，供外层 `lx-tui` 静默补开工作区。
    lx_open_workspace_update: Option<PathBuf>,
    /// 最近一次 `feed` 捕获到的 `lx-open-preview` 目标，供外层 `lx-tui` 展开右侧 Preview 对应轮次。
    lx_open_preview_update: Option<(Option<u32>, Option<String>)>,
    /// 远端或本地 shell 经 `OSC 7` / `OSC 9;9` 上报的最新工作目录（统一 `/` 分隔，不随备用屏退出清空）。
    osc_cwd: Option<String>,
    /// 最近一次 `feed` 捕获到的 `osc_cwd` 变更，供应用层同步 `PaneRemoteState.remote_cwd`。
    osc_cwd_update: Option<String>,
}

impl Terminal {
    /// 创建指定尺寸的仿真终端。
    pub fn new(cols: u16, rows: u16) -> Self {
        let size = GridSize {
            cols: cols.max(1),
            rows: rows.max(1),
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let listener = Listener {
            events: Arc::clone(&events),
        };
        let term = Term::new(
            EmulatorConfig {
                scrolling_history: SCROLLBACK_LINES,
                kitty_keyboard: true,
                ..EmulatorConfig::default()
            },
            &size,
            listener,
        );
        Self {
            term,
            parser: Processor::new(),
            clear_parser: Parser::new(),
            clear_watcher: ClearWatcher::default(),
            events,
            size,
            title: None,
            lx_right_click_zone: None,
            lx_session_id: None,
            lx_session_update: None,
            lx_cwd: None,
            lx_agent_state: None,
            lx_agent_state_update: None,
            lx_open_workspace_update: None,
            lx_open_preview_update: None,
            osc_cwd: None,
            osc_cwd_update: None,
        }
    }

    /// 喂入 PTY 字节；返回需要写回 PTY 的响应（DSR/DA 等）。
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.clear_watcher.erase_display = false;
        self.clear_watcher.lx_rc_update = None;
        self.clear_watcher.lx_session_update = None;
        self.clear_watcher.lx_cwd_update = None;
        self.clear_watcher.lx_agent_state_update = None;
        self.clear_watcher.lx_open_workspace_update = None;
        self.clear_watcher.lx_open_preview_update = None;
        self.clear_watcher.osc_cwd_update = None;
        self.clear_parser.advance(&mut self.clear_watcher, bytes);
        let erase_display = self.clear_watcher.erase_display;
        let lx_rc_update = self.clear_watcher.lx_rc_update.take();
        let lx_session_update = self.clear_watcher.lx_session_update.take();
        let lx_cwd_update = self.clear_watcher.lx_cwd_update.take();
        let lx_agent_state_update = self.clear_watcher.lx_agent_state_update.take();
        let lx_open_workspace_update = self.clear_watcher.lx_open_workspace_update.take();
        let lx_open_preview_update = self.clear_watcher.lx_open_preview_update.take();
        let osc_cwd_update = self.clear_watcher.osc_cwd_update.take();

        self.parser.advance(&mut self.term, bytes);

        if let Some(zone) = lx_rc_update {
            self.lx_right_click_zone = zone;
        }
        if let Some(session_update) = lx_session_update {
            self.lx_session_id = session_update.clone();
            self.lx_session_update = Some(session_update);
        }
        if let Some(cwd_update) = lx_cwd_update {
            self.lx_cwd = cwd_update;
        }
        if let Some(open_ws) = lx_open_workspace_update {
            self.lx_open_workspace_update = Some(open_ws);
        }
        if let Some(open_preview) = lx_open_preview_update {
            self.lx_open_preview_update = Some(open_preview);
        }
        let had_lx_agent_state = self.lx_agent_state.is_some();
        let had_lx_agent_state_update = lx_agent_state_update.is_some();
        if let Some(state_update) = lx_agent_state_update {
            self.lx_agent_state = state_update;
            self.lx_agent_state_update = Some(state_update);
        }
        if let Some(next_cwd) = osc_cwd_update
            && self.osc_cwd.as_deref() != Some(next_cwd.as_str())
        {
            self.osc_cwd = Some(next_cwd.clone());
            self.osc_cwd_update = Some(next_cwd);
        }
        if !self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.lx_right_click_zone = None;
            self.lx_cwd = None;
            let had_pending_update = self.lx_agent_state_update.is_some();
            self.lx_agent_state = None;
            self.lx_agent_state_update =
                if had_lx_agent_state || had_lx_agent_state_update || had_pending_update {
                    Some(None)
                } else {
                    None
                };
        }

        // alacritty 的 ED2 会把屏上内容推进回滚缓冲（xterm 是原位擦除），使 clear 后
        // 仍能向上翻出旧画面；主屏上按“清屏即清空”丢弃回滚，备用屏不动主屏历史。
        if erase_display && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.term.grid_mut().clear_history();
        }

        let mut responses = Vec::new();
        let events = Arc::clone(&self.events);
        let mut events = events.lock().unwrap_or_else(PoisonError::into_inner);
        for event in events.drain(..) {
            match event {
                EmulatorEvent::PtyWrite(text) => responses.extend_from_slice(text.as_bytes()),
                EmulatorEvent::Title(title) => self.title = Some(title),
                EmulatorEvent::ResetTitle => self.title = None,
                _ => {}
            }
        }
        responses
    }

    /// 同步网格尺寸。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = GridSize {
            cols: cols.max(1),
            rows: rows.max(1),
        };
        if size != self.size {
            self.size = size;
            self.term.resize(size);
            self.term.selection = None;
        }
    }

    /// 当前网格尺寸。
    pub fn size(&self) -> GridSize {
        self.size
    }

    /// 终端模式位（按键编码与粘贴行为依赖它）。
    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// 程序通过 OSC 设置的标题。
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// 嵌套 `lx` 上报的右键透传区域（窗格内相对坐标）；仅备用屏有效。
    pub fn lx_right_click_zone(&self) -> Option<Rect> {
        self.lx_right_click_zone
    }

    /// 清空嵌套 `lx` 上报的右键透传区域（如子进程退出时防止陈旧区域阻塞外层窗格菜单）。
    pub fn clear_lx_right_click_zone(&mut self) {
        self.lx_right_click_zone = None;
    }

    /// 嵌套 `lx` 最近一次上报的会话 ID。
    pub fn lx_session_id(&self) -> Option<&str> {
        self.lx_session_id.as_deref()
    }

    /// 取出最近一次 `feed` 收到的 `lx-session` 变更（`Some(Some(id))` 绑定，`Some(None)` 清空）。
    pub fn take_lx_session_update(&mut self) -> Option<Option<String>> {
        self.lx_session_update.take()
    }

    /// 清除 `lx_session_id`（例如窗格切换为其他非 lx Agent 时）。
    pub fn clear_lx_session_id(&mut self) {
        self.lx_session_id = None;
        self.lx_session_update = None;
    }

    /// 嵌套 `lx` 上报的当前工作目录；仅备用屏有效。
    pub fn lx_cwd(&self) -> Option<&Path> {
        self.lx_cwd.as_deref()
    }

    /// 清空嵌套 `lx` 上报的当前工作目录（例如进程退出或窗格切换为其他 Agent 时）。
    pub fn clear_lx_cwd(&mut self) {
        self.lx_cwd = None;
    }

    /// 嵌套 `lx` 上报的权威运行状态；仅备用屏有效。
    pub fn lx_agent_state(&self) -> Option<AgentState> {
        self.lx_agent_state
    }

    /// 取出最近一次 `feed` 收到的 `lx-state` 变更（`Some(Some(state))` 更新，`Some(None)` 清空）。
    pub fn take_lx_agent_state_update(&mut self) -> Option<Option<AgentState>> {
        self.lx_agent_state_update.take()
    }

    /// 清空嵌套 `lx` 上报的运行状态（例如进程退出或窗格切换为其他 Agent 时）。
    pub fn clear_lx_agent_state(&mut self) {
        self.lx_agent_state = None;
        self.lx_agent_state_update = None;
    }

    /// 取出最近一次 `feed` 捕获到的 `OSC 777;lx-open-workspace` 路径。
    pub fn take_lx_open_workspace_update(&mut self) -> Option<PathBuf> {
        self.lx_open_workspace_update.take()
    }

    /// 清空尚未消费的 `lx-open-workspace` 挂起路径。
    pub fn clear_lx_open_workspace(&mut self) {
        self.lx_open_workspace_update = None;
    }

    /// 取出最近一次 `feed` 捕获到的 `OSC 777;lx-open-preview` 跳转目标。
    pub fn take_lx_open_preview_update(&mut self) -> Option<(Option<u32>, Option<String>)> {
        self.lx_open_preview_update.take()
    }

    /// 清空尚未消费的 `lx-open-preview` 挂起目标。
    pub fn clear_lx_open_preview(&mut self) {
        self.lx_open_preview_update = None;
    }

    /// 终端经 `OSC 7` / `OSC 9;9` 上报的最新工作目录（统一 `/` 分隔）。
    pub fn osc_cwd(&self) -> Option<&str> {
        self.osc_cwd.as_deref()
    }

    /// 取出最近一次 `feed` 捕获到的 `OSC 7` / `OSC 9;9` 目录变更。
    pub fn take_osc_cwd_update(&mut self) -> Option<String> {
        self.osc_cwd_update.take()
    }

    /// 清除残留 OSC 终端标题（例如复用存活 shell 重开新会话前）。
    pub fn clear_title(&mut self) {
        self.title = None;
    }

    /// 当前滚轮去向：鼠标上报优先，其次备用屏 alternate scroll，最后本地回滚。
    pub fn wheel_routing(&self) -> WheelRouting {
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            WheelRouting::MouseReport
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            WheelRouting::AlternateScroll
        } else {
            WheelRouting::HostScroll
        }
    }

    /// 滚轮滚动回滚视口；`delta` 为正查看更旧内容（视口上移），返回视口是否移动。
    pub fn scroll_display(&mut self, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let before = self.display_offset();
        self.term.scroll_display(Scroll::Delta(delta));
        self.display_offset() != before
    }

    /// 回滚视口回到底部（最新输出）；返回视口是否移动。
    pub fn scroll_to_bottom(&mut self) -> bool {
        let before = self.display_offset();
        self.term.scroll_display(Scroll::Bottom);
        self.display_offset() != before
    }

    /// 回滚缓冲行数（不含当前视口）。
    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    /// 回滚视口距底部的行数（0 表示位于底部）。
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// 把视口移动到距内容顶部 `offset` 行（0 为最旧一屏）；返回视口是否移动。
    pub fn scroll_to_content_offset(&mut self, offset: usize) -> bool {
        let history = self.history_size();
        let target = history.saturating_sub(offset.min(history));
        self.scroll_display(target as i32 - self.display_offset() as i32)
    }

    /// 渲染视图内容（只读）。
    pub fn renderable_content(&self) -> RenderableContent<'_> {
        self.term.renderable_content()
    }

    /// 网格只读访问，测试使用。
    pub fn grid(&self) -> &Grid<Cell> {
        self.term.grid()
    }

    /// 视口尾部文本行（至多 `max_lines` 行，自底向上截取）；宽字符占位跳过、控制字符空白化。
    ///
    /// 供 Agent 状态仲裁扫描屏幕尾部提示；只读，不改变终端状态。
    pub fn tail_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 || self.size.rows == 0 {
            return Vec::new();
        }
        let grid = self.term.grid();
        let rows = usize::from(self.size.rows);
        let start = rows.saturating_sub(max_lines);
        let mut lines = Vec::with_capacity(rows - start);
        for row in start..rows {
            let mut text = String::new();
            for col in 0..usize::from(self.size.cols) {
                let cell = &grid[Line(row as i32)][Column(col)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                text.push(if cell.c.is_control() { ' ' } else { cell.c });
            }
            lines.push(text.trim_end().to_string());
        }
        lines
    }

    /// 光标在视口中的位置（行、列）；隐藏或滚出视口时返回 None。
    pub fn cursor_viewport(&self) -> Option<(usize, usize)> {
        let content = self.term.renderable_content();
        if content.cursor.shape == CursorShape::Hidden {
            return None;
        }
        let row = content.cursor.point.line.0 + content.display_offset as i32;
        if row < 0 || row as usize >= usize::from(self.size.rows) {
            return None;
        }
        Some((row as usize, content.cursor.point.column.0))
    }

    /// 开始一次简单选区；入参为视口 0 基行列。
    ///
    /// 选区由仿真器按内容坐标持有：输出滚动时由其随内容旋转，滚回历史不改变锚点。
    pub fn start_selection(&mut self, row: u16, col: u16) {
        self.start_selection_with_clicks(row, col, 1);
    }

    /// 按连续点击次数（1=单字 `Simple`、2=按词 `Semantic`、3=按行 `Lines`）开始选区。
    pub fn start_selection_with_clicks(&mut self, row: u16, col: u16, clicks: u8) {
        let kind = match clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let point = self.viewport_point(row, col);
        let mut selection = TermSelection::new(kind, point, Side::Left);
        if clicks >= 2 {
            selection.include_all();
        }
        self.term.selection = Some(selection);
    }

    /// 更新选区终点（视口 0 基行列）；无选区时忽略。
    ///
    /// 终点与锚点的先后方向决定端点归属；`include_all` 保证两个端点单元格都入选，
    /// 与反向拖拽时"所见即所得"一致。
    pub fn update_selection(&mut self, row: u16, col: u16) {
        let point = self.viewport_point(row, col);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, Side::Right);
            selection.include_all();
        }
    }

    /// 当前是否存在非空渲染选区范围（与 `renderable_content().selection` 同源，不分配字符串）。
    ///
    /// 单击未拖动（`clicks == 1` 且未调用 `update_selection`）时 `to_range` 返回 `None`；
    /// 拖出高亮或双击/三击产生选区时返回 `true`（即使选区仅覆盖空白单元格）。
    pub fn has_selection(&self) -> bool {
        self.term
            .selection
            .as_ref()
            .and_then(|sel| sel.to_range(&self.term))
            .is_some()
    }

    /// 读取当前选区文本（保留选区高亮）；空选区或全空白选区返回 None。
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.trim().is_empty())
    }

    /// 提取并清空选区文本；宽字符与换行交给仿真器处理。
    pub fn take_selection_text(&mut self) -> Option<String> {
        let text = self.term.selection_to_string();
        self.term.selection = None;
        text
    }

    /// 清空选区。
    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// 视口 0 基行列转换为网格点（计入回滚偏移）。
    fn viewport_point(&self, row: u16, col: u16) -> Point {
        viewport_to_point(
            self.display_offset(),
            Point::new(usize::from(row), Column(usize::from(col))),
        )
    }
}

impl fmt::Debug for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal")
            .field("size", &self.size)
            .field("title", &self.title)
            .finish()
    }
}

#[cfg(test)]
mod tests;

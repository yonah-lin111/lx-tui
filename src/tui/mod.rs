//! 终端生命周期：原始模式、备用屏幕、鼠标上报与恢复。

mod cursor;

use std::io::{self, Stdout, Write};
use std::sync::Mutex;
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use crossterm::cursor::{MoveTo, Show};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use crossterm::terminal::{
    BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate, EnterAlternateScreen,
    LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::tui::cursor::QuietCursor;

/// 退出清空输入时的静默窗口与等待上限（覆盖禁用序列到达终端前的在途上报）。
const DRAIN_QUIET: Duration = Duration::from_millis(10);
const DRAIN_LIMIT: Duration = Duration::from_millis(100);

/// 关闭硬件光标闪烁（DEC 私有模式 12）：只改闪烁、不改终端配置的光标形状。
///
/// 高频重绘会重置部分终端（Ghostty 等）的闪烁相位，硬件光标闪烁无法在重绘下
/// 稳定维持，只能整体关掉；不支持的终端静默忽略。
const CURSOR_BLINK_OFF: &[u8] = b"\x1b[?12l";
/// 恢复硬件光标闪烁，退出时还原 TUI 进入前的常态。
const CURSOR_BLINK_ON: &[u8] = b"\x1b[?12h";

/// 持有终端句柄；Drop 时兜底恢复终端状态。
pub struct Tui {
    terminal: Terminal<QuietCursor<CrosstermBackend<Stdout>>>,
    restored: bool,
    /// 是否处于备用屏会话；行内会话（启动信任页）为 false。
    alternate: bool,
}

impl Tui {
    /// 进入原始模式与备用屏幕，并安装 panic 恢复钩子。
    pub fn init() -> io::Result<Self> {
        install_panic_hook();
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)?;
        crate::platform::enable_mouse_capture(&mut stdout)?;
        crate::platform::enable_focus_capture(&mut stdout)?;
        crate::platform::enable_keyboard_enhancement(&mut stdout)?;
        stdout.write_all(CURSOR_BLINK_OFF)?;
        stdout.flush()?;
        let terminal = Terminal::new(QuietCursor::new(CrosstermBackend::new(stdout)))?;
        set_active_tui(Some(ActiveTuiSession {
            owner: std::thread::current().id(),
            mode: ActiveTuiMode::Alternate,
        }));
        Ok(Self {
            terminal,
            restored: false,
            alternate: true,
        })
    }

    /// 行内会话：原始模式 + 鼠标上报，不进入备用屏、不改光标闪烁；
    /// 用于进入应用前的启动信任页（画面显示在当前终端屏幕上）。
    pub fn init_inline() -> io::Result<Self> {
        install_panic_hook();
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        crate::platform::enable_mouse_capture(&mut stdout)?;
        stdout.flush()?;
        let terminal = Terminal::new(QuietCursor::new(CrosstermBackend::new(stdout)))?;
        set_active_tui(Some(ActiveTuiSession {
            owner: std::thread::current().id(),
            mode: ActiveTuiMode::Inline,
        }));
        Ok(Self {
            terminal,
            restored: false,
            alternate: false,
        })
    }

    /// 终端句柄。
    pub(crate) fn terminal(&mut self) -> &mut Terminal<QuietCursor<CrosstermBackend<Stdout>>> {
        &mut self.terminal
    }

    /// 绘制一帧：整帧包在终端同步更新块内提交，支持该模式的终端整帧原子呈现，
    /// 避免选中背景切换时出现逐格涂抹；不支持的终端忽略私有模式、保持原绘制路径。
    pub(crate) fn draw<F>(&mut self, render: F) -> io::Result<()>
    where
        F: FnOnce(&mut ratatui::Frame<'_>),
    {
        let mut stdout = io::stdout();
        execute!(stdout, BeginSynchronizedUpdate)?;
        let result = self.terminal.draw(render).map(|_| ());
        let _ = execute!(io::stdout(), EndSynchronizedUpdate);
        result
    }

    /// 恢复终端；重复调用安全。
    pub fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        clear_active_tui_if_owner(std::thread::current().id());
        let _ = crate::platform::set_pointer_shape(crate::platform::PointerShape::Default);
        if self.alternate {
            restore_terminal(
                self.terminal.backend_mut(),
                &mut drain_pending_input,
                &mut disable_raw_mode,
            )?;
            self.terminal.show_cursor()
        } else {
            restore_inline(
                self.terminal.backend_mut(),
                &mut drain_pending_input,
                &mut disable_raw_mode,
            )
        }
    }
}

/// 退出恢复顺序：先关鼠标上报，仍在原始模式下丢弃在途上报，再弹出键盘增强并离开备用屏，
/// 最后恢复 cooked 模式。
///
/// 顺序不可交换：cooked 模式下未成行的残留上报会被终端回显并留在行缓冲，泄漏进后续 shell。
fn restore_terminal(
    writer: &mut impl Write,
    drain: &mut dyn FnMut(),
    restore_cooked: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<()> {
    crate::platform::disable_mouse_capture(writer)?;
    crate::platform::disable_focus_capture(writer)?;
    drain();
    crate::platform::disable_keyboard_enhancement(writer)?;
    writer.write_all(CURSOR_BLINK_ON)?;
    execute!(writer, LeaveAlternateScreen, DisableBracketedPaste, Show)?;
    restore_cooked()
}

/// 行内会话恢复：先关鼠标上报，仍在原始模式下 drain 在途上报，清屏归位并显示光标，
/// 最后恢复 cooked 模式；屏幕清空避免信任页残留在终端上（进入应用后为备用屏）。
fn restore_inline(
    writer: &mut impl Write,
    drain: &mut dyn FnMut(),
    restore_cooked: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<()> {
    crate::platform::disable_mouse_capture(writer)?;
    drain();
    execute!(writer, Clear(ClearType::All), MoveTo(0, 0), Show)?;
    writer.flush()?;
    restore_cooked()
}

impl Drop for Tui {
    fn drop(&mut self) {
        // 正常退出已恢复；Drop 只兜底，忽略错误。
        let _ = self.restore();
    }
}

static PANIC_HOOK_ONCE: std::sync::Once = std::sync::Once::new();
static ACTIVE_TUI: Mutex<Option<ActiveTuiSession>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveTuiMode {
    Alternate,
    Inline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveTuiSession {
    owner: ThreadId,
    mode: ActiveTuiMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanicDisposition {
    /// 持有终端的主 TUI 线程 panic：按对应会话模式恢复终端，再交回默认钩子。
    RestoreAndDefault(ActiveTuiMode),
    /// 后台线程 panic 且主 TUI 仍在运行：仅落盘日志，严禁触碰主线程终端状态或写 stderr。
    LogOnlyBackground,
    /// 当前无活跃 TUI 会话（无头 CLI 或已退出恢复）：落盘日志后交回默认钩子。
    DefaultOnly,
}

fn active_tui() -> Option<ActiveTuiSession> {
    *ACTIVE_TUI
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_active_tui(session: Option<ActiveTuiSession>) {
    *ACTIVE_TUI
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = session;
}

fn clear_active_tui_if_owner(thread_id: ThreadId) {
    let mut guard = ACTIVE_TUI
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_some_and(|session| session.owner == thread_id) {
        *guard = None;
    }
}

fn classify_panic(
    active: Option<ActiveTuiSession>,
    panicking_thread: ThreadId,
) -> PanicDisposition {
    match active {
        Some(session) if session.owner == panicking_thread => {
            PanicDisposition::RestoreAndDefault(session.mode)
        }
        Some(_) => PanicDisposition::LogOnlyBackground,
        None => PanicDisposition::DefaultOnly,
    }
}

/// panic 时先落盘日志，再按线程归属决定是否恢复终端并交回默认钩子
/// （幂等安装，避免 inline + 主界面重复包装；后台线程 panic 不撕毁主 TUI 终端状态）。
fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            let current_thread = std::thread::current();
            let disposition = classify_panic(active_tui(), current_thread.id());
            // 先落日志再恢复终端：恢复失败或后台线程静默捕获时 panic 原因仍可回溯。
            tracing::error!(
                target: "lx::panic",
                thread = current_thread.name().unwrap_or("<unnamed>"),
                disposition = ?disposition,
                panic = %panic_info,
                location = panic_info.location().map(|location| format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )).as_deref(),
                "panic caught"
            );
            match disposition {
                PanicDisposition::RestoreAndDefault(mode) => {
                    clear_active_tui_if_owner(current_thread.id());
                    let _ = match mode {
                        ActiveTuiMode::Alternate => restore_raw(),
                        ActiveTuiMode::Inline => restore_inline_raw(),
                    };
                    default_hook(panic_info);
                }
                PanicDisposition::LogOnlyBackground => {
                    // 主 TUI 线程仍存活：禁止从后台线程关闭 raw mode、退出备用屏或写 stderr。
                }
                PanicDisposition::DefaultOnly => {
                    default_hook(panic_info);
                }
            }
        }));
    });
}

fn restore_raw() -> io::Result<()> {
    let _ = crate::platform::set_pointer_shape(crate::platform::PointerShape::Default);
    restore_terminal(
        &mut io::stdout(),
        &mut drain_pending_input,
        &mut disable_raw_mode,
    )
}

fn restore_inline_raw() -> io::Result<()> {
    let _ = crate::platform::set_pointer_shape(crate::platform::PointerShape::Default);
    restore_inline(
        &mut io::stdout(),
        &mut drain_pending_input,
        &mut disable_raw_mode,
    )
}

/// 丢弃已排队的终端输入：先给在途鼠标上报留出到达窗口，静默一段后结束。
fn drain_pending_input() {
    let deadline = Instant::now() + DRAIN_LIMIT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match crossterm::event::poll(DRAIN_QUIET.min(remaining)) {
            Ok(true) => {
                if crossterm::event::read().is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests;

//! 平台能力：剪贴板写入、粘贴路径解析、鼠标捕获与默认 shell；OS 专属代码唯一落点。

use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;

mod atomic_write;
pub use atomic_write::{rename_over, write_file_atomic};

mod environment;
pub use environment::{
    EnvironmentFacts, current_unix_secs, current_utc_timestamp, format_relative_time,
    format_utc_timestamp_secs, local_datetime, local_time_label, network_available, os_name,
    seconds_until_next_local_midnight, timezone_name,
};

mod executable;
pub use executable::find_executable;

mod agent_install;
pub use agent_install::{
    AgentCommandSpec, AgentInstallTarget, InstallSource, infer_install_source,
    install_command_spec, update_command_spec,
};

mod hook_process;
pub use hook_process::{HookChildGuard, build_hook_shell_command, spawn_hook_command};

mod mcp_process;
pub use mcp_process::mcp_command;

mod process_group;
pub use process_group::{
    configure_background_pipe_command, configure_isolated_process_group, force_kill_process_group,
};
pub use process_group::{
    force_kill_process_group_pid, terminate_process_group as terminate_process_group_pid,
};

mod lock;
pub use lock::{
    FileGuard, PathGuards, lock_paths, try_lock_at_path, try_lock_compact, try_lock_named,
    try_lock_session,
};

mod process;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use process::linux;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use process::macos;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(crate) use process::resolve_process_name;
pub use process::{
    ForegroundProcess, foreground_process_info, foreground_process_name, is_process_alive,
    process_cwd, process_group_has_members, process_start_time, set_owner_only_permissions,
    spawn_detached_daemon, terminate_process_group,
};

mod clipboard_image;
pub use clipboard_image::{
    ArchivedSessionImage, IMAGE_RETENTION_SECS, ImagePrepareError, MAX_ATTACHED_IMAGES,
    MAX_IMAGE_DIMENSION, MAX_IMAGE_RAW_BYTES, MAX_TOTAL_IMAGE_RAW_BYTES, ProcessedImage,
    archive_processed_image, archive_processed_image_in, archive_session_image,
    archive_session_image_in, fork_selected_session_images_in, fork_session_images,
    fork_session_images_in, load_and_process_image_file, process_data_url_image,
    process_image_bytes, prune_default_session_images, prune_session_images_in,
    remove_session_images, session_image_dir, sessions_root_dir, touch_session_image_if_managed,
    verify_archived_image, verify_archived_image_in,
};

mod raw_image;

mod tool_output;
pub use tool_output::{
    DEFAULT_TOOL_OUTPUT_RETENTION, cleanup_stale_tool_outputs, remove_session_tool_outputs,
    tool_output_file_path, tool_output_root_dir, tool_output_session_dir,
};

pub mod sandbox;

pub use raw_image::{
    RawImage, RawKind, VERSION_PREFIX, exists as entry_exists, hard_link_count, read as read_raw,
    regular_from_bytes as raw_regular_from_bytes, remove_entry, version_token,
    version_token_from_parts, version_token_of, write_regular as write_raw_regular,
    write_symlink as write_raw_symlink,
};

mod reveal;
pub use reveal::{open_browser, open_dir_in_file_manager, reveal_in_file_manager};

pub mod notify;
pub use notify::{sanitize_notification_text, send_desktop_notification};

/// 是否开发环境（与 `db` 的数据库路径判定同一口径）。
///
/// 锁目录必须与数据库同环境，避免 dev 与生产实例互相看不见对方的锁。
pub fn dev_environment() -> bool {
    let explicit = std::env::var("LX_TUI_ENV")
        .or_else(|_| std::env::var("LX_ENV"))
        .ok();
    match explicit {
        Some(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "dev" | "development" | "local"
        ),
        None => cfg!(debug_assertions),
    }
}

#[cfg(test)]
std::thread_local! {
    static TEST_HOME_OVERRIDE: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
    static TEST_DB_OVERRIDE: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_test_env(home: Option<std::path::PathBuf>, db: Option<std::path::PathBuf>) {
    TEST_HOME_OVERRIDE.with(|slot| *slot.borrow_mut() = home);
    TEST_DB_OVERRIDE.with(|slot| *slot.borrow_mut() = db);
}

#[cfg(test)]
pub(crate) fn test_home_override() -> Option<std::path::PathBuf> {
    TEST_HOME_OVERRIDE.with(|slot| slot.borrow().clone())
}

#[cfg(test)]
pub(crate) fn test_db_override() -> Option<std::path::PathBuf> {
    TEST_DB_OVERRIDE.with(|slot| slot.borrow().clone())
}

mod paste_path;
pub(crate) use paste_path::{expand_tilde_path, home_dir};
pub use paste_path::{
    normalize_pasted_path_input, parse_path_like_text, parse_path_text, resolve_pasted_path,
    sniff_image_file,
};

pub mod log;
pub mod path_text;
pub use path_text::{decode_path, encode_path, path_anchor, verify_path_chain};

/// 用系统随机源填充缓冲区（Unix 读 `/dev/urandom`；Windows 等平台用时间/地址/计数器混合兜底）。
pub fn fill_random_bytes(buf: &mut [u8]) -> io::Result<()> {
    fill_random_bytes_impl(buf)
}

#[cfg(unix)]
fn fill_random_bytes_impl(buf: &mut [u8]) -> io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(buf)
}

#[cfg(not(unix))]
fn fill_random_bytes_impl(buf: &mut [u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let address = buf.as_ptr() as usize as u64;
    let mut seed = now
        ^ u64::from(std::process::id()).rotate_left(32)
        ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ address;
    for chunk in buf.chunks_mut(8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let raw = seed.to_le_bytes();
        let len = chunk.len();
        chunk.copy_from_slice(&raw[..len]);
    }
    Ok(())
}

/// 收紧文件权限到仅所有者可读写（Unix 0600；Windows no-op）。
///
/// 已有权限更严格时不放宽；失败返回错误由调用方决定是否致命。
pub fn restrict_file_permissions(path: &Path) -> io::Result<()> {
    restrict_file_permissions_impl(path)
}

/// 收紧目录权限到仅所有者可进入（Unix 0700；Windows no-op）。
pub fn restrict_dir_permissions(path: &Path) -> io::Result<()> {
    restrict_dir_permissions_impl(path)
}

/// 独占创建仅所有者可读写的新文件（Unix 以 0600 直接创建；Windows no-op 权限）。
pub fn create_private_file(path: &Path) -> io::Result<std::fs::File> {
    create_private_file_impl(path)
}

#[cfg(unix)]
fn create_private_file_impl(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private_file_impl(path: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(unix)]
fn restrict_file_permissions_impl(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = std::fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    // 清除 group/other 位（0600）；已是 0000 之类更严格值时保持不动。
    let mode = permissions.mode();
    if mode & 0o077 != 0 {
        permissions.set_mode(mode & 0o600);
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_dir_permissions_impl(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = std::fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    let mode = permissions.mode();
    if mode & 0o077 != 0 {
        permissions.set_mode(mode & 0o700);
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(windows)]
fn restrict_file_permissions_impl(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn restrict_dir_permissions_impl(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// 枚举本机可用磁盘驱动器（仅 Windows 返回 `["C:\\", ...]`；POSIX 返回空）。
pub fn list_local_drives() -> Vec<String> {
    #[cfg(windows)]
    {
        let mut drives = Vec::new();
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if Path::new(&root).exists() {
                drives.push(root);
            }
        }
        drives
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 文件元数据是否带 OS 隐藏属性（仅 Windows 检查 `FILE_ATTRIBUTE_HIDDEN`，POSIX 恒为 false）。
pub fn metadata_is_hidden(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

/// 原生复制命令的等待上限；超时终止，避免剪贴板被占用时无限阻塞。
const NATIVE_COPY_TIMEOUT: Duration = Duration::from_secs(2);

/// Unix 下关闭全部已知鼠标上报模式（含旧式模式，herdr `terminal_modes` 同款清理）。
#[cfg(not(windows))]
const DISABLE_MOUSE_REPORTING: &[u8] =
    b"\x1b[?1006l\x1b[?1016l\x1b[?1015l\x1b[?1005l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
/// Unix 下上报按键、释放、拖动与无按键移动（SGR 1000/1002/1003/1006）；
/// 移动上报用于右栏分割线的悬停指针形状与高亮。
#[cfg(not(windows))]
const ENABLE_MOUSE_BUTTON_REPORTING: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h";

/// 鼠标指针形状（OSC 22）；不支持的终端静默忽略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerShape {
    Default,
    EwResize,
    NsResize,
}

impl PointerShape {
    /// OSC 22 形状名；恢复默认必须显式发 `default`，空 payload 部分终端不认。
    fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::EwResize => "ew-resize",
            Self::NsResize => "ns-resize",
        }
    }
}

/// 设置鼠标指针形状；输出到 stdout，失败只影响形状提示。
pub fn set_pointer_shape(shape: PointerShape) -> io::Result<()> {
    let mut stdout = io::stdout();
    stdout.write_all(
        pointer_shape_sequence(
            shape,
            std::env::var_os("TMUX").is_some(),
            std::env::var_os("STY").is_some(),
        )
        .as_bytes(),
    )?;
    stdout.flush()
}

/// OSC 22 输出；tmux/screen 下按需加 passthrough 包装（与 OSC 52 同款）。
fn pointer_shape_sequence(shape: PointerShape, tmux: bool, screen: bool) -> String {
    let sequence = format!("\x1b]22;{}\x1b\\", shape.name());
    let passthrough = format!("\x1bPtmux;\x1b{sequence}\x1b\\");
    if tmux {
        format!("{sequence}{passthrough}")
    } else if screen {
        passthrough
    } else {
        sequence
    }
}

/// 写入系统剪贴板：OSC 52 立即写；原生工具放到后台线程并限时执行，绝不阻塞事件循环。
pub fn write_clipboard(text: &str) -> bool {
    let osc52 = write_osc52(text);
    let owned = text.to_string();
    let native = std::thread::Builder::new()
        .name("clipboard-write".to_string())
        .spawn(move || {
            if !native_copy(&owned) {
                tracing::debug!("native clipboard write failed");
            }
        })
        .is_ok();
    osc52 || native
}

/// 默认 shell：Unix 取 `$SHELL`，Windows 取 `%COMSPEC%`。
pub fn default_shell() -> String {
    #[cfg(windows)]
    let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
    #[cfg(not(windows))]
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    shell
}

/// 把「登录 shell + 执行命令」翻译成该平台的 shell 参数。
///
/// POSIX shell 用 `-l -c <cmd>`，Windows 的 `cmd.exe` 只认 `/C <cmd>`（没有 `-l`）。
/// 这条差异必须收在 platform 层：`chat/` 里硬编码 `-l`/`-c` 会让 Windows 上的
/// `exec_command` 100% 失败（shell 直接报参数错误），而 OS 专属分支只允许在这里。
pub fn shell_arguments(login: bool, cmd: &str) -> Vec<std::ffi::OsString> {
    #[cfg(windows)]
    {
        let _ = login; // cmd.exe 没有登录 shell 的概念。
        vec!["/C".into(), cmd.into()]
    }
    #[cfg(not(windows))]
    {
        let mut args: Vec<std::ffi::OsString> = Vec::with_capacity(3);
        if login {
            args.push("-l".into());
        }
        args.push("-c".into());
        args.push(cmd.into());
        args
    }
}

/// 是否支持「独立进程组」（`process_group(0)`）。Windows 走 `taskkill /T`，不需要。
pub const SUPPORTS_PROCESS_GROUP: bool = cfg!(unix);

/// Windows ConPTY（`portable-pty` 启用了 `PSEUDOCONSOLE_INHERIT_CURSOR`）启动后会向输出流发送 `\x1b[6n`
/// 查询光标位置并阻塞等待 `\x1b[1;1R` 应答；非 Windows 平台不需要。
pub const PTY_NEEDS_DSR_REPLY: bool = cfg!(windows);

/// 把可执行文件路径安全地拼进 shell 命令行。
///
/// POSIX 用单引号（内部单引号写成 `'\''`）；Windows 的 `cmd.exe` 不认单引号，
/// 必须用双引号，否则 `C:\tools\rtk.exe` 这类路径会让整条命令无法执行。
pub fn shell_quote_path(path: &Path) -> String {
    #[cfg(windows)]
    {
        // Windows 路径不允许 `"`，只需整体加引号并转义 `%` 以外的展开风险。
        format!("\"{}\"", path.to_string_lossy().replace('"', "\\\""))
    }
    #[cfg(not(windows))]
    {
        let raw = path.to_string_lossy();
        if !raw.is_empty()
            && raw
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-' | '+'))
        {
            return raw.into_owned();
        }
        format!("'{}'", raw.replace('\'', "'\\''"))
    }
}

/// 运行环境的一句话描述（进系统提示，让模型不再假设 Linux 工具齐备）。
///
/// 只报**可判定**的事实：OS 与默认 shell。不猜包管理器或其它命令是否存在——
/// 声明了就会被模型当成保证，而 `command -v` 才是唯一可信的探针。
pub fn environment_summary() -> String {
    let shell = default_shell();
    format!("{}, default shell `{shell}`", os_name())
}

/// 路径稳定比较键：Windows 去 `\\?\` 逐字前缀、统一反斜杠并小写，其余平台取原文本。
pub fn path_key(path: &Path) -> String {
    #[cfg(windows)]
    {
        sandbox::roots::normalize_path(path)
            .to_string_lossy()
            .replace('/', "\\")
            .to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().into_owned()
    }
}

/// 开启鼠标上报：Unix 用显式 VT 序列；Windows 走 crossterm 的 WinAPI 捕获。
pub fn enable_mouse_capture(writer: &mut impl Write) -> io::Result<()> {
    #[cfg(windows)]
    {
        crossterm::execute!(writer, crossterm::event::EnableMouseCapture)
    }
    #[cfg(not(windows))]
    {
        writer.write_all(ENABLE_MOUSE_BUTTON_REPORTING)?;
        writer.flush()
    }
}

/// 关闭鼠标上报；与开启路径一一对应。
pub fn disable_mouse_capture(writer: &mut impl Write) -> io::Result<()> {
    #[cfg(windows)]
    {
        crossterm::execute!(writer, crossterm::event::DisableMouseCapture)
    }
    #[cfg(not(windows))]
    {
        writer.write_all(DISABLE_MOUSE_REPORTING)?;
        writer.flush()
    }
}

/// 开启终端焦点上报（`CSI ? 1004 h`）：失焦/聚焦事件用于自动 recap。
pub fn enable_focus_capture(writer: &mut impl Write) -> io::Result<()> {
    #[cfg(windows)]
    {
        crossterm::execute!(writer, crossterm::event::EnableFocusChange)
    }
    #[cfg(not(windows))]
    {
        writer.write_all(b"\x1b[?1004h")?;
        writer.flush()
    }
}

/// 关闭终端焦点上报；必须在仍处于 raw 模式时调用并随后 drain。
pub fn disable_focus_capture(writer: &mut impl Write) -> io::Result<()> {
    #[cfg(windows)]
    {
        crossterm::execute!(writer, crossterm::event::DisableFocusChange)
    }
    #[cfg(not(windows))]
    {
        writer.write_all(b"\x1b[?1004l")?;
        writer.flush()
    }
}

/// 启用 kitty 键盘协议（DISAMBIGUATE_ESCAPE_CODES），让 Super/Cmd 组合可被收到；
/// 不支持的终端忽略该私有序列；Windows legacy 控制台无此协议，直接 no-op。
pub fn enable_keyboard_enhancement(writer: &mut impl Write) -> io::Result<()> {
    #[cfg(not(windows))]
    {
        crossterm::execute!(
            writer,
            crossterm::event::PushKeyboardEnhancementFlags(
                crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            )
        )?;
    }
    #[cfg(windows)]
    let _ = writer;
    Ok(())
}

/// 关闭 kitty 键盘协议；与开启路径一一对应。
pub fn disable_keyboard_enhancement(writer: &mut impl Write) -> io::Result<()> {
    #[cfg(not(windows))]
    {
        crossterm::execute!(writer, crossterm::event::PopKeyboardEnhancementFlags)?;
    }
    #[cfg(windows)]
    let _ = writer;
    Ok(())
}

/// OSC 52 输出：tmux/screen 下按需加 passthrough 包装（opencode 同款）。
fn osc52_output(text: &str, tmux: bool, screen: bool) -> String {
    let sequence = format!("\x1b]52;c;{}\x07", BASE64.encode(text.as_bytes()));
    let passthrough = format!("\x1bPtmux;\x1b{sequence}\x1b\\");
    if tmux {
        format!("{sequence}{passthrough}")
    } else if screen {
        passthrough
    } else {
        sequence
    }
}

fn write_osc52(text: &str) -> bool {
    let mut stdout = io::stdout();
    if !stdout.is_terminal() {
        return false;
    }
    let output = osc52_output(
        text,
        std::env::var_os("TMUX").is_some(),
        std::env::var_os("STY").is_some(),
    );
    stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
        .is_ok()
}

/// 各平台原生复制命令；无可用工具或执行失败返回 false。
fn native_copy(text: &str) -> bool {
    #[cfg(target_os = "macos")]
    let copied = run_with_stdin("pbcopy", &[], text);
    #[cfg(windows)]
    let copied = run_with_stdin(
        "powershell.exe",
        &[
            "-NonInteractive",
            "-NoProfile",
            "-Command",
            "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; \
             Set-Clipboard -Value ([Console]::In.ReadToEnd())",
        ],
        text,
    );
    #[cfg(target_os = "linux")]
    let copied = {
        let candidates: &[(&str, &[&str])] = &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ];
        candidates
            .iter()
            .any(|(program, args)| run_with_stdin(program, args, text))
    };
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    let copied = {
        let _ = text;
        false
    };
    copied
}

/// 以 stdin 传入文本执行复制命令；超时或失败返回 false。
fn run_with_stdin(program: &str, args: &[&str], text: &str) -> bool {
    use std::process::{Command, Stdio};

    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.wait();
        return false;
    };
    if stdin.write_all(text.as_bytes()).is_err() {
        let _ = child.wait();
        return false;
    }
    drop(stdin);

    let deadline = Instant::now() + NATIVE_COPY_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests;

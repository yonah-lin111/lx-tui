//! OS 原生桌面通知：macOS 经 `osascript`（argv 传参）、Linux 经 `notify-send`，其余平台 no-op。

const MAX_TITLE_CHARS: usize = 120;
const MAX_BODY_CHARS: usize = 300;
const FALLBACK_TITLE: &str = "lx";

#[cfg(any(target_os = "macos", test))]
const MACOS_NOTIFY_SCRIPT: &str =
    "on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run";

/// 清理通知文本：将换行/制表符转为空格、移除其余控制字符、折叠连续空白、去除首尾空白，
/// 并在超出 `max_chars` 时按 Unicode 字符边界安全截断（追加 `...`）。
pub fn sanitize_notification_text(text: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut last_space = true;

    for ch in text.chars() {
        if ch == '\n' || ch == '\r' || ch == '\t' || ch == ' ' {
            if !last_space {
                cleaned.push(' ');
                last_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                cleaned.push(' ');
                last_space = true;
            }
            continue;
        }
        cleaned.push(ch);
        last_space = false;
    }

    if cleaned.ends_with(' ') {
        cleaned.pop();
    }

    if max_chars == 0 {
        return String::new();
    }
    if cleaned.chars().count() <= max_chars {
        return cleaned;
    }
    if max_chars <= 3 {
        return cleaned.chars().take(max_chars).collect();
    }

    let keep = max_chars - 3;
    let prefix: String = cleaned.chars().take(keep).collect();
    format!("{}...", prefix.trim_end())
}

/// 清洗并校验通知标题与正文；正文清洗后为空时返回 `None`，避免发送空通知。
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn prepare_notification_fields(title: &str, body: &str) -> Option<(String, String)> {
    let body = sanitize_notification_text(body, MAX_BODY_CHARS);
    if body.is_empty() {
        return None;
    }
    let title = sanitize_notification_text(title, MAX_TITLE_CHARS);
    let title = if title.is_empty() {
        FALLBACK_TITLE.to_string()
    } else {
        title
    };
    Some((title, body))
}

/// 构造 macOS `osascript` 参数列表；通过 `--` 后的 `argv` 传参，避免脚本字符串注入。
#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_osascript_args(title: &str, body: &str) -> Vec<String> {
    vec![
        "-e".to_string(),
        MACOS_NOTIFY_SCRIPT.to_string(),
        "--".to_string(),
        title.to_string(),
        body.to_string(),
    ]
}

/// 构造 Linux `notify-send` 参数列表；通过 `--` 隔离选项解析。
#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_notify_send_args(title: &str, body: &str) -> Vec<String> {
    vec!["--".to_string(), title.to_string(), body.to_string()]
}

/// 发送 OS 原生桌面通知（非阻塞 spawn；正文清洗后为空则直接跳过）。
///
/// 标题与正文分别清洗并截断至 120 / 300 字符，标题为空时回退 `"lx"`；
/// 启动失败仅通过 `tracing::debug!` 记录，不阻塞或不中断主流程。
pub fn send_desktop_notification(title: &str, body: &str) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let Some((title, body)) = prepare_notification_fields(title, body) else {
        return;
    };

    #[cfg(target_os = "macos")]
    {
        let args = macos_osascript_args(&title, &body);
        spawn_notification_command("osascript", &args);
    }

    #[cfg(target_os = "linux")]
    {
        let args = linux_notify_send_args(&title, &body);
        spawn_notification_command("notify-send", &args);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (title, body);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn spawn_notification_command(program: &str, args: &[String]) {
    use std::process::{Command, Stdio};

    if let Err(error) = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        tracing::debug!(program, %error, "failed to spawn desktop notification command");
    }
}

#[cfg(test)]
mod tests;

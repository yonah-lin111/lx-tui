//! 桌面通知文本清洗、空正文守卫与跨平台命令参数构造测试（不真正弹出系统横幅）。

use super::*;

#[test]
fn sanitize_strips_controls_collapses_whitespace_and_trims() {
    assert_eq!(
        sanitize_notification_text("  hello\n\t\r  world \x00\x1b[31m!  ", 100),
        "hello world [31m!"
    );
    assert_eq!(sanitize_notification_text("\n\t\r\x00\x07   ", 100), "");
    assert_eq!(sanitize_notification_text("a\x00b", 100), "ab");
}

#[test]
fn sanitize_truncates_on_unicode_char_boundary() {
    let text = "你好世界，这是一条很长的通知消息";
    let truncated = sanitize_notification_text(text, 8);
    assert_eq!(truncated, "你好世界，...");
    assert!(truncated.chars().count() <= 8);

    // 混合 emoji（4 字节 UTF-8）与 ASCII 时不能在字节中间切开。
    let emoji = "🔔🔔🔔提醒时间到了";
    let truncated_emoji = sanitize_notification_text(emoji, 6);
    assert_eq!(truncated_emoji, "🔔🔔🔔...");
    assert_eq!(truncated_emoji.chars().count(), 6);

    // 未超长时不追加省略号。
    assert_eq!(sanitize_notification_text("  exact  ", 5), "exact");
    // 极短上限边界。
    assert_eq!(sanitize_notification_text("abcdef", 3), "abc");
    assert_eq!(sanitize_notification_text("abcdef", 0), "");
}

#[test]
fn sanitize_trims_space_before_ellipsis() {
    assert_eq!(sanitize_notification_text("hello world", 9), "hello...");
    assert_eq!(sanitize_notification_text("hello world", 8), "hello...");
}

#[test]
fn prepare_fields_guards_empty_body_and_falls_back_title() {
    assert_eq!(prepare_notification_fields("Title", "   \n\t\x00 "), None);
    assert_eq!(
        prepare_notification_fields("  \n\x1b ", "Reminder ready"),
        Some(("lx".to_string(), "Reminder ready".to_string()))
    );

    let long_title = "T".repeat(150);
    let long_body = "B".repeat(350);
    let (title, body) =
        prepare_notification_fields(&long_title, &long_body).expect("non-empty body");
    assert_eq!(title.chars().count(), 120);
    assert!(title.ends_with("..."));
    assert_eq!(body.chars().count(), 300);
    assert!(body.ends_with("..."));
}

#[test]
fn macos_osascript_args_isolates_quotes_backslashes_and_newlines() {
    let (title, body) = prepare_notification_fields(
        "Agent \"Lily\"\n\\Alert",
        "Line 1 \"quoted\" \\ path\nLine 2 'single'",
    )
    .expect("prepared fields");

    let args = macos_osascript_args(&title, &body);
    assert_eq!(args.len(), 5);
    assert_eq!(args[0], "-e");
    assert_eq!(
        args[1],
        "on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run"
    );
    assert_eq!(args[2], "--");
    assert_eq!(args[3], "Agent \"Lily\" \\Alert");
    assert_eq!(args[4], "Line 1 \"quoted\" \\ path Line 2 'single'");
    // 静态 AppleScript 模板不得内插任何用户输入。
    assert!(!args[1].contains("Lily"));
    assert!(!args[1].contains("quoted"));
}

#[test]
fn linux_notify_send_args_uses_end_of_options_separator() {
    let (title, body) =
        prepare_notification_fields("-u critical", "--icon=evil \"body\"\\n").expect("fields");
    let args = linux_notify_send_args(&title, &body);
    assert_eq!(args, vec!["--", "-u critical", "--icon=evil \"body\"\\n"]);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn spawn_notification_command_reaps_child_and_kills_on_timeout() {
    // 1) 调用方非阻塞触发，不 panic
    spawn_notification_command("true", &[]);

    // 2) 后台线程正确 wait 并回收快速退出的子进程
    let handle = spawn_notification_command_inner("true", &[], std::time::Duration::from_secs(5))
        .expect("notify thread spawned");
    let status = handle
        .join()
        .expect("notify thread joined")
        .expect("child exited");
    assert!(status.success());

    // 3) 超时子进程会被 kill + wait 回收，不会永久挂起
    let slow_args = vec!["5".to_string()];
    let start = std::time::Instant::now();
    let timeout_handle =
        spawn_notification_command_inner("sleep", &slow_args, std::time::Duration::from_millis(80))
            .expect("notify timeout thread spawned");
    let timeout_status = timeout_handle.join().expect("notify timeout thread joined");
    assert!(timeout_status.is_none());
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

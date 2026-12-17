//! 单元测试；仅测试构建编译。
use super::*;

fn decode_ps(cmd: &str) -> String {
    let b64 = cmd
        .rsplit("-EncodedCommand ")
        .next()
        .expect("encoded command");
    let bytes = BASE64.decode(b64).expect("base64");
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect();
    String::from_utf16(&units).expect("utf16")
}

#[test]
fn windows_browse_command_encodes_tricky_path_safely() {
    let tricky = "D:\\my dir\\$(whoami); 'x'";
    let cmd = build_windows_browse_command(WindowsShellKind::Pwsh, Some(tricky), 10_000);
    assert!(cmd.starts_with("pwsh -NoProfile -NonInteractive -EncodedCommand "));
    let script = decode_ps(&cmd);
    assert!(script.contains(&BASE64.encode(tricky.as_bytes())));
    assert!(!script.contains(tricky));
    assert!(script.contains("EnumerateFileSystemInfos()"));
    assert!(script.contains("$limit = 10001"));
}

#[test]
fn windows_drives_command_emits_root_drives() {
    let cmd = build_windows_drives_command(WindowsShellKind::WindowsPowerShell);
    let script = decode_ps(&cmd);
    assert!(script.contains("ROOT`tDRIVES"));
    assert!(script.contains("DriveInfo]::GetDrives()"));
}

#[test]
fn posix_browse_command_quotes_tricky_path_and_has_fallback() {
    let cmd = build_posix_browse_command(Some("/tmp/a'b/$(id)"), 10_000);
    assert!(cmd.contains("'/tmp/a'\\''b/$(id)'"));
    assert!(cmd.contains("python3"));
    assert!(cmd.contains("os.scandir"));
    assert!(cmd.contains("ls -1A"));
    assert!(cmd.contains("10001"));
}

#[test]
fn parse_remote_browse_line_handles_root_entries_and_escapes() {
    assert_eq!(
        parse_remote_browse_line("ROOT\t/Users/yonah"),
        Some(RemoteBrowseLine::Root("/Users/yonah".into()))
    );
    assert_eq!(
        parse_remote_browse_line("ROOT\tDRIVES\r"),
        Some(RemoteBrowseLine::Root("DRIVES".into()))
    );
    let entry = match parse_remote_browse_line("F\t2048\t1700000000\t1\t.env\\tlocal\\\\1") {
        Some(RemoteBrowseLine::Entry(e)) => e,
        other => panic!("expected entry, got {other:?}"),
    };
    assert_eq!(entry.kind, FileEntryKind::File);
    assert_eq!(entry.size, Some(2048));
    assert_eq!(entry.modified_secs, Some(1_700_000_000));
    assert!(entry.is_hidden);
    assert_eq!(entry.name, ".env\tlocal\\1");

    let drive = match parse_remote_browse_line("V\t-\t-\t0\tC:\\") {
        Some(RemoteBrowseLine::Entry(e)) => e,
        other => panic!("expected drive, got {other:?}"),
    };
    assert_eq!(drive.kind, FileEntryKind::Drive);
    assert_eq!(drive.name, "C:\\");
}

#[test]
fn windows_preview_reads_full_cap_and_maps_permission_errors() {
    let cmd = build_windows_preview_command(
        WindowsShellKind::WindowsPowerShell,
        "C:\\folder\\a.txt",
        65_536,
    );
    let script = decode_ps(&cmd);
    assert!(script.contains("while ($total -lt $buf.Length)"));
    assert!(script.contains("UnauthorizedAccessException"));
    assert!(script.contains("exit 13"));
}

#[test]
fn posix_recursive_search_follows_symlink_dirs_and_filters_hidden_fallback() {
    let cmd = build_posix_recursive_search_command("/tmp", 4, 2_000, false);
    assert!(cmd.contains("follow_symlinks=True"));
    assert!(cmd.contains("case \"$rel\" in .*|*/.*) hid=1"));
    assert!(cmd.contains("done | head -n \"$lim\""));
}

#[test]
fn remote_search_exit_error_surfaces_not_found_permission_and_generic_failure() {
    assert_eq!(
        remote_search_exit_error(Some(2), false, "/missing", ""),
        Some("Path not found: /missing".to_string())
    );
    assert_eq!(
        remote_search_exit_error(Some(13), false, "/root", ""),
        Some("Permission denied: /root".to_string())
    );
    assert_eq!(
        remote_search_exit_error(Some(1), false, "/x", "boom"),
        Some("boom".to_string())
    );
    assert_eq!(remote_search_exit_error(Some(1), true, "/x", "err"), None);
    assert_eq!(remote_search_exit_error(None, false, "/x", ""), None);
}

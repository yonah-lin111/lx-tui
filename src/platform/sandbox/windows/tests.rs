//! Windows 沙箱协议、参数编码与离线环境变量单元测试（跨平台执行）。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::platform::sandbox::{SandboxError, SandboxSpec};

use super::env::{DEAD_PROXY_URL, build_child_env, encode_utf16_env_block};
use super::spec::{
    LAUNCHER_ERROR_PREFIX, SPEC_B64_FLAG, SPEC_FILE_FLAG, WINDOWS_SANDBOX_SUBCOMMAND,
    build_command_line, build_request, decode_wrapper_args, encode_wrapper_args, quote_windows_arg,
    strip_verbatim_prefix,
};

fn base_spec<'a>(
    cwd: &'a Path,
    writable_roots: &'a [PathBuf],
    ephemeral_writable_roots: &'a [PathBuf],
    read_only_paths: &'a [PathBuf],
    ephemeral_read_only_paths: &'a [PathBuf],
    deny_paths: &'a [PathBuf],
    deny_globs: &'a [String],
    network_access: bool,
) -> SandboxSpec<'a> {
    SandboxSpec {
        cwd,
        writable_roots,
        ephemeral_writable_roots,
        read_only_paths,
        ephemeral_read_only_paths,
        deny_paths,
        deny_globs,
        glob_scan_max_depth: 4,
        network_access,
    }
}

#[test]
fn deny_paths_and_deny_globs_fail_closed() {
    let cwd = PathBuf::from(if cfg!(windows) { r"C:\ws" } else { "/ws" });
    let deny_paths = vec![cwd.join(".env")];
    let spec = base_spec(&cwd, &[], &[], &[], &[], &deny_paths, &[], false);
    let err = build_request(&spec, OsStr::new("cmd.exe"), &[]).expect_err("must fail closed");
    assert!(matches!(err, SandboxError::Unavailable(_)), "{err:?}");

    let deny_globs = vec!["**/.env".to_string()];
    let spec_glob = base_spec(&cwd, &[], &[], &[], &[], &[], &deny_globs, false);
    let err_glob =
        build_request(&spec_glob, OsStr::new("cmd.exe"), &[]).expect_err("must fail closed");
    assert!(
        matches!(err_glob, SandboxError::Unavailable(_)),
        "{err_glob:?}"
    );
}

#[test]
fn build_request_partitions_persistent_and_ephemeral_roots() {
    let cwd = PathBuf::from(if cfg!(windows) { r"C:\ws" } else { "/ws" });
    let extra = PathBuf::from(if cfg!(windows) { r"C:\extra" } else { "/extra" });
    let git = cwd.join(".git");
    let carveout = cwd.join("docs");

    let writable = vec![cwd.clone(), extra.clone()];
    let ephemeral_w = vec![extra.clone()];
    let ro = vec![git.clone(), carveout.clone()];
    let ephemeral_ro = vec![carveout.clone()];

    let spec = base_spec(
        &cwd,
        &writable,
        &ephemeral_w,
        &ro,
        &ephemeral_ro,
        &[],
        &[],
        false,
    );
    let req = build_request(
        &spec,
        OsStr::new("cmd.exe"),
        &[OsString::from("/C"), OsString::from("echo hi")],
    )
    .expect("valid request");

    assert_eq!(req.persistent_writable_roots, vec![cwd.clone()]);
    assert_eq!(req.ephemeral_writable_roots, vec![extra]);
    assert_eq!(req.persistent_read_only_paths, vec![git]);
    assert_eq!(req.ephemeral_read_only_paths, vec![carveout]);
    assert!(!req.network_access);
}

#[test]
fn wrapper_args_round_trip_inline_and_file_fallback() {
    let cwd = PathBuf::from(if cfg!(windows) { r"C:\ws" } else { "/ws" });
    let spec = base_spec(&cwd, &[], &[], &[], &[], &[], &[], true);
    let req = build_request(
        &spec,
        OsStr::new("cmd.exe"),
        &[OsString::from("/C"), OsString::from("dir")],
    )
    .expect("request");

    let encoded = encode_wrapper_args(&req).expect("encode inline");
    assert_eq!(encoded[0], OsString::from(WINDOWS_SANDBOX_SUBCOMMAND));
    assert_eq!(encoded[1], OsString::from(SPEC_B64_FLAG));
    let decoded = decode_wrapper_args(&encoded[1..]).expect("decode inline");
    assert_eq!(decoded, req);

    // 构造超过 16 KiB 阈值的超长命令，验证回退临时文件并在解码后自动删除。
    let big_arg = "x".repeat(20_000);
    let big_req = build_request(&spec, OsStr::new("cmd.exe"), &[OsString::from(big_arg)])
        .expect("big request");
    let big_encoded = encode_wrapper_args(&big_req).expect("encode file");
    assert_eq!(big_encoded[1], OsString::from(SPEC_FILE_FLAG));
    let spec_file = PathBuf::from(&big_encoded[2]);
    assert!(
        spec_file.exists(),
        "temp spec file should exist before decode"
    );
    let big_decoded = decode_wrapper_args(&big_encoded[1..]).expect("decode file");
    assert_eq!(big_decoded, big_req);
    assert!(
        !spec_file.exists(),
        "temp spec file must be deleted immediately after decode"
    );
}

#[test]
fn decode_wrapper_args_tags_errors_with_launcher_prefix() {
    let err = decode_wrapper_args(&[OsString::from("--bad"), OsString::from("x")])
        .expect_err("unknown flag");
    assert!(err.starts_with(LAUNCHER_ERROR_PREFIX), "{err}");
}

#[test]
fn strip_verbatim_prefix_handles_drive_and_unc() {
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\C:\Users\Lenovo\repo")),
        PathBuf::from(r"C:\Users\Lenovo\repo")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
        PathBuf::from(r"\\server\share\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"C:\Users\Lenovo")),
        PathBuf::from(r"C:\Users\Lenovo")
    );
}

#[test]
fn quote_and_build_command_line_handle_cmd_and_special_chars() {
    assert_eq!(quote_windows_arg("plain"), "plain");
    assert_eq!(quote_windows_arg("a b"), "\"a b\"");
    assert_eq!(quote_windows_arg(r#"a"b"#), r#""a\"b""#);
    assert_eq!(
        quote_windows_arg(r"C:\dir with space\"),
        r#""C:\dir with space\\""#
    );

    let cmd = build_command_line(
        r"C:\Windows\System32\cmd.exe",
        &["/C".into(), r#"echo "hello" > out.txt"#.into()],
    );
    assert_eq!(
        cmd,
        r#"C:\Windows\System32\cmd.exe /S /C "echo "hello" > out.txt""#
    );
}

#[test]
fn no_network_env_overrides_proxies_and_encodes_utf16_block() {
    let base = vec![
        ("PATH".to_string(), r"C:\Windows\System32".to_string()),
        (
            "http_proxy".to_string(),
            "http://corp.local:8080".to_string(),
        ),
        ("NULL_TARGET".to_string(), "/dev/null".to_string()),
    ];
    let offline = build_child_env(base.clone(), false);
    let find = |name: &str| {
        offline
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(find("HTTP_PROXY"), Some(DEAD_PROXY_URL));
    assert_eq!(find("HTTPS_PROXY"), Some(DEAD_PROXY_URL));
    assert_eq!(find("ALL_PROXY"), Some(DEAD_PROXY_URL));
    assert_eq!(find("CARGO_NET_OFFLINE"), Some("true"));
    assert_eq!(find("GIT_ALLOW_PROTOCOLS"), Some(""));
    assert_eq!(find("NULL_TARGET"), Some("NUL"));
    assert_eq!(find("GIT_PAGER"), Some("more.com"));

    let online = build_child_env(base, true);
    assert!(
        online
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("http_proxy") && v == "http://corp.local:8080"),
        "online mode should preserve existing proxy"
    );

    let block = encode_utf16_env_block(&[("A".into(), "1".into()), ("B".into(), "2".into())]);
    assert!(
        block.ends_with(&[0, 0]),
        "env block must be double-NUL terminated"
    );
}

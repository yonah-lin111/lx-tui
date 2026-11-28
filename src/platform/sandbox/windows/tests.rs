//! Windows 沙箱协议、参数编码与离线环境变量单元测试（跨平台执行）。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::platform::sandbox::{SandboxError, SandboxSpec};

use super::env::{DEAD_PROXY_URL, build_child_env, encode_utf16_env_block};
use super::sid::{
    CapSidStore, derive_deterministic_sid, generate_ephemeral_sid, is_valid_synthetic_sid,
};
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
    assert_eq!(encoded.args[0], OsString::from(WINDOWS_SANDBOX_SUBCOMMAND));
    assert_eq!(encoded.args[1], OsString::from(SPEC_B64_FLAG));
    assert!(encoded.spec_file.is_none());
    let decoded = decode_wrapper_args(&encoded.args[1..]).expect("decode inline");
    assert_eq!(decoded, req);

    // 构造超过 16 KiB 阈值的超长命令，验证回退写入私有目录（非 %TEMP%）并在解码后自动删除。
    let fake_home = std::env::temp_dir().join(format!("lx-win-spec-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake_home);
    std::fs::create_dir_all(&fake_home).expect("mkdir fake home");
    crate::platform::set_test_env(Some(fake_home.clone()), None);
    let big_arg = "x".repeat(20_000);
    let big_req = build_request(&spec, OsStr::new("cmd.exe"), &[OsString::from(big_arg)])
        .expect("big request");
    let big_encoded = encode_wrapper_args(&big_req).expect("encode file");
    assert_eq!(big_encoded.args[1], OsString::from(SPEC_FILE_FLAG));
    let spec_file = big_encoded.spec_file.expect("spec_file path");
    assert_eq!(PathBuf::from(&big_encoded.args[2]), spec_file);
    assert!(
        spec_file.starts_with(&fake_home),
        "spec file must reside in private user_data_root/sandbox/specs, not %TEMP%: {}",
        spec_file.display()
    );
    assert!(
        spec_file.exists(),
        "temp spec file should exist before decode"
    );
    let big_decoded = decode_wrapper_args(&big_encoded.args[1..]).expect("decode file");
    assert_eq!(big_decoded, big_req);
    assert!(
        !spec_file.exists(),
        "temp spec file must be deleted immediately after decode"
    );
    crate::platform::set_test_env(None, None);
    let _ = std::fs::remove_dir_all(&fake_home);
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
        strip_verbatim_prefix(Path::new(r"\\?\unc\server\share\dir")),
        PathBuf::from(r"\\server\share\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"C:\Users\Lenovo")),
        PathBuf::from(r"C:\Users\Lenovo")
    );
}

#[test]
fn path_identity_key_and_build_request_validate_slashes_nul_and_multiline() {
    assert_eq!(
        super::spec::path_identity_key(Path::new(r"C:/Ws/Sealed/")),
        super::spec::path_identity_key(Path::new(r"\\?\c:\ws\\sealed"))
    );
    assert_eq!(super::spec::path_identity_key(Path::new(r"C:\")), r"c:\");

    let cwd = PathBuf::from(if cfg!(windows) { r"C:\ws" } else { "/ws" });
    let eph = cwd.join("eph");
    let spec = base_spec(
        &cwd,
        std::slice::from_ref(&cwd),
        std::slice::from_ref(&eph),
        &[],
        &[],
        &[],
        &[],
        false,
    );
    let req = build_request(
        &spec,
        OsStr::new("cmd.exe"),
        &[OsString::from("/C"), OsString::from("echo ok")],
    )
    .expect("ephemeral root outside base list should still be retained");
    assert_eq!(req.ephemeral_writable_roots, vec![eph.clone()]);

    let nul_err = build_request(&spec, OsStr::new("cmd\0.exe"), &[]).expect_err("reject NUL");
    assert!(matches!(nul_err, SandboxError::Invalid(_)));

    let multiline_err = build_request(
        &spec,
        OsStr::new("cmd.exe"),
        &[OsString::from("/C"), OsString::from("echo a\necho b")],
    )
    .expect_err("reject multiline cmd.exe script");
    assert!(matches!(multiline_err, SandboxError::Invalid(_)));

    assert_eq!(
        crate::platform::sandbox::windows_shell_words(r#"C:\tools\app.exe --dir C:\ws\ -m """#),
        Some(vec![
            r"C:\tools\app.exe".to_string(),
            "--dir".to_string(),
            r"C:\ws\".to_string(),
            "-m".to_string(),
            "".to_string(),
        ])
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
    assert_eq!(find("NO_PROXY"), None);
    assert_eq!(find("CARGO_NET_OFFLINE"), Some("true"));
    assert_eq!(find("GOPROXY"), Some("off"));
    assert_eq!(find("GIT_ALLOW_PROTOCOLS"), Some(""));
    assert_eq!(find("NULL_TARGET"), Some("NUL"));
    assert_eq!(find("GIT_PAGER"), Some(""));
    assert_eq!(find("PAGER"), Some(""));
    assert_eq!(find("GIT_TERMINAL_PROMPT"), Some("0"));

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

#[test]
fn cap_sid_store_persists_deterministic_root_sids_and_ephemeral_sids_are_unique() {
    let dir = std::env::temp_dir().join(format!("lx-win-cap-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store_path = dir.join("win_caps.json");

    let mut store = CapSidStore::load_or_init(&store_path).expect("load_or_init");
    assert!(is_valid_synthetic_sid(&store.readonly));
    assert_eq!(store.readonly, derive_deterministic_sid(b"readonly"));

    let root = Path::new(r"C:\Users\Lenovo\Repo");
    let sid1 = store.sid_for_root(root);
    let sid2 = store.sid_for_root(Path::new(r"\\?\c:\users\lenovo\repo"));
    assert_eq!(sid1, sid2, "大小写与 verbatim 前缀应命中同一持久化 SID");
    assert!(is_valid_synthetic_sid(&sid1));

    store.save_if_dirty(&store_path).expect("save store");
    let reloaded = CapSidStore::load_or_init(&store_path).expect("reload store");
    assert_eq!(reloaded.readonly, store.readonly);
    assert_eq!(reloaded.roots, store.roots);

    let eph1 = generate_ephemeral_sid().expect("ephemeral 1");
    let eph2 = generate_ephemeral_sid().expect("ephemeral 2");
    assert!(is_valid_synthetic_sid(&eph1));
    assert_ne!(eph1, eph2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "windows")]
mod win_integration {
    use super::*;
    use crate::platform::sandbox::windows::spec;

    fn unique_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("lx-win-sbx-{label}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        spec::strip_verbatim_prefix(&std::fs::canonicalize(&dir).expect("canonicalize"))
    }

    fn run_sandboxed(spec: &SandboxSpec<'_>, script: &str) -> i32 {
        let request = spec::build_request(
            spec,
            OsStr::new("cmd.exe"),
            &[OsString::from("/C"), OsString::from(script)],
        )
        .expect("build request");
        let encoded = spec::encode_wrapper_args(&request).expect("encode");
        crate::platform::sandbox::windows::run_wrapper(&encoded.args[1..])
    }

    #[test]
    fn windows_probe_reports_restricted_token_available() {
        assert!(crate::platform::sandbox::windows::is_available());
        assert_eq!(
            crate::platform::sandbox::support(),
            crate::platform::sandbox::SandboxSupport::RestrictedToken
        );
    }

    #[test]
    fn read_only_mode_blocks_workspace_writes_but_allows_read_and_nul() {
        let root = unique_dir("ro");
        let seed = root.join("readme.txt");
        std::fs::write(&seed, "hello").expect("write seed");
        let target = root.join("blocked.txt");

        let spec = base_spec(&root, &[], &[], &[], &[], &[], &[], false);
        let read_code = run_sandboxed(&spec, "type readme.txt > NUL");
        assert_eq!(read_code, 0, "read-only 必须允许读文件并重定向到 NUL");

        let write_code = run_sandboxed(&spec, "echo bad > blocked.txt");
        assert_ne!(write_code, 0, "read-only 必须拒绝写入工作区");
        assert!(!target.exists(), "blocked.txt 不得被创建");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_write_allows_workspace_and_blocks_outside_and_git() {
        let ws = unique_dir("ws");
        let outside_dir = unique_dir("outside");
        let git_dir = ws.join(".git");
        std::fs::create_dir_all(&git_dir).expect("mkdir .git");
        let git_cfg = git_dir.join("config");
        std::fs::write(&git_cfg, "[core]\n").expect("write .git/config");

        let writable = vec![ws.clone()];
        let ro = vec![git_dir.clone()];
        let spec = base_spec(&ws, &writable, &[], &ro, &[], &[], &[], false);

        let inside_code = run_sandboxed(&spec, "echo ok > inside.txt");
        assert_eq!(inside_code, 0, "工作区内写入应成功");
        assert!(ws.join("inside.txt").exists());

        let outside_file = outside_dir.join("escape.txt");
        let outside_cmd = format!("echo bad > \"{}\"", outside_file.display());
        let outside_code = run_sandboxed(&spec, &outside_cmd);
        assert_ne!(outside_code, 0, "工作区外写入必须被受限令牌拒绝");
        assert!(!outside_file.exists());

        let git_cmd = format!("echo pwn > \"{}\"", git_cfg.display());
        let git_code = run_sandboxed(&spec, &git_cmd);
        assert_ne!(git_code, 0, ".git 保护目录必须禁止写入");
        assert_eq!(
            std::fs::read_to_string(&git_cfg).expect("read .git/config"),
            "[core]\n"
        );

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn ephemeral_writable_root_is_allowed_during_run_and_revoked_on_exit() {
        let ws = unique_dir("eph-ws");
        let extra = unique_dir("eph-extra");

        let writable = vec![ws.clone(), extra.clone()];
        let ephemeral = vec![extra.clone()];
        let spec = base_spec(&ws, &writable, &ephemeral, &[], &[], &[], &[], false);

        let target = extra.join("granted.txt");
        let cmd = format!("echo yes > \"{}\"", target.display());
        let code = run_sandboxed(&spec, &cmd);
        assert_eq!(code, 0, "临时附加写根在本次命令内应允许写入");
        assert!(target.exists());

        // 再次不带 extra 运行时，extra 不可写（证明临时 SID 不会持久化泄漏到普通运行）。
        let baseline_spec = base_spec(
            &ws,
            std::slice::from_ref(&ws),
            &[],
            &[],
            &[],
            &[],
            &[],
            false,
        );
        let second = extra.join("denied-after.txt");
        let cmd2 = format!("echo no > \"{}\"", second.display());
        let code2 = run_sandboxed(&baseline_spec, &cmd2);
        assert_ne!(code2, 0, "退出后临时写根不得保持可写");
        assert!(!second.exists());

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&extra);
    }

    #[test]
    fn offline_mode_injects_dead_proxy_env_into_child() {
        let ws = unique_dir("net");
        let writable = vec![ws.clone()];
        let spec = base_spec(&ws, &writable, &[], &[], &[], &[], &[], false);
        let out_file = ws.join("proxy.txt");
        let cmd = format!("echo %HTTP_PROXY% > \"{}\"", out_file.display());
        let code = run_sandboxed(&spec, &cmd);
        assert_eq!(code, 0);
        let recorded = std::fs::read_to_string(&out_file).expect("read proxy");
        assert_eq!(recorded.trim(), DEAD_PROXY_URL);

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn ephemeral_read_carveout_blocks_during_run_and_revokes_on_exit() {
        let ws = unique_dir("carveout");
        let sealed = ws.join("sealed");
        std::fs::create_dir_all(&sealed).expect("mkdir sealed");
        let data = sealed.join("data.txt");
        std::fs::write(&data, "orig").expect("write orig");

        let writable = vec![ws.clone()];
        let ro = vec![sealed.clone()];
        let eph_ro = vec![sealed.clone()];
        let spec = base_spec(&ws, &writable, &[], &ro, &eph_ro, &[], &[], false);

        // 只读 carveout 允许读、禁止写。
        let read_code = run_sandboxed(&spec, r"type sealed\data.txt > NUL");
        assert_eq!(read_code, 0, "read carveout 必须允许读取");
        let write_code = run_sandboxed(&spec, r"echo hacked > sealed\data.txt");
        assert_ne!(write_code, 0, "read carveout 必须拒绝写入");
        assert_eq!(std::fs::read_to_string(&data).expect("read orig"), "orig");

        // 退出后临时 carveout 的拒绝写 ACE 已回收，普通 workspace-write 恢复可写。
        let normal = base_spec(&ws, &writable, &[], &[], &[], &[], &[], false);
        let after_code = run_sandboxed(&normal, r"echo updated > sealed\data.txt");
        assert_eq!(after_code, 0, "临时 carveout 撤销后应恢复可写");

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn missing_git_placeholder_blocks_creation_and_leaves_no_residue() {
        let ws = unique_dir("missing-git");
        let missing_git = ws.join(".git");
        let writable = vec![ws.clone()];
        let ro = vec![missing_git.clone()];
        let spec = base_spec(&ws, &writable, &[], &ro, &[], &[], &[], false);

        let code = run_sandboxed(&spec, r"mkdir .git");
        assert_ne!(code, 0, "缺失的 .git 不得在沙箱内被创建");
        assert!(
            std::fs::symlink_metadata(&missing_git).is_err(),
            "沙箱退出后不得残留 .git 占位文件"
        );

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn forward_slash_carveout_and_junction_reparse_point_are_enforced() {
        let ws = unique_dir("slash-junc");
        let sealed = ws.join("sealed");
        std::fs::create_dir_all(&sealed).expect("mkdir sealed");
        let data = sealed.join("data.txt");
        std::fs::write(&data, "orig").expect("write orig");

        // 正斜杠 carveout 同样必须匹配写根并拒绝写入。
        let forward_sealed = PathBuf::from(sealed.to_string_lossy().replace('\\', "/"));
        let writable = vec![ws.clone()];
        let ro = vec![forward_sealed.clone()];
        let eph_ro = vec![forward_sealed];
        let spec = base_spec(&ws, &writable, &[], &ro, &eph_ro, &[], &[], false);
        let write_code = run_sandboxed(&spec, r"echo bad > sealed\data.txt");
        assert_ne!(write_code, 0, "正斜杠 carveout 不得被跳过");
        assert_eq!(std::fs::read_to_string(&data).expect("read orig"), "orig");

        // 指向工作区外部目录的 Junction 必须被重解析点检查拒绝（fail-closed）。
        let outside = unique_dir("junc-outside");
        let junction = ws.join("junc-git");
        let mklink = std::process::Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .status()
            .expect("mklink");
        if mklink.success() {
            let ro_junc = vec![junction.clone()];
            let junc_spec = base_spec(&ws, &writable, &[], &ro_junc, &[], &[], &[], false);
            let junc_code = run_sandboxed(&junc_spec, "echo ok");
            assert_ne!(junc_code, 0, "重解析点保护路径必须 fail-closed");
        }

        let _ = std::fs::remove_dir(&junction);
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&outside);
    }
}

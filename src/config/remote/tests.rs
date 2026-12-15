use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_config_path(label: &str) -> PathBuf {
    let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lx-tui-remote-cfg-{}-{}-{seq}",
        std::process::id(),
        label
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("config").join("remote.json")
}

fn sample_host(id: &str, ip: &str, username: &str, password: &str) -> RemoteHostConfig {
    RemoteHostConfig {
        id: id.into(),
        ip: ip.into(),
        username: username.into(),
        password: password.into(),
        ..Default::default()
    }
}

fn sample_key_host(
    id: &str,
    ip: &str,
    username: &str,
    private_key_path: &str,
    passphrase: &str,
) -> RemoteHostConfig {
    RemoteHostConfig {
        id: id.into(),
        ip: ip.into(),
        username: username.into(),
        auth_type: RemoteAuthType::Publickey,
        private_key_path: private_key_path.into(),
        passphrase: passphrase.into(),
        ..Default::default()
    }
}

#[test]
fn parse_remote_ip_accepts_ipv4_ipv6_and_optional_port() {
    assert_eq!(
        parse_remote_ip("192.168.1.10").expect("ipv4"),
        ParsedRemoteAddr {
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            port: 22,
        }
    );
    assert_eq!(
        parse_remote_ip("192.168.1.10:2222").expect("ipv4+port"),
        ParsedRemoteAddr {
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            port: 2222,
        }
    );
    assert_eq!(
        parse_remote_ip("::1").expect("ipv6"),
        ParsedRemoteAddr {
            ip: IpAddr::V6(Ipv6Addr::LOCALHOST),
            port: 22,
        }
    );
    assert_eq!(
        parse_remote_ip("[::1]:2200").expect("ipv6+port"),
        ParsedRemoteAddr {
            ip: IpAddr::V6(Ipv6Addr::LOCALHOST),
            port: 2200,
        }
    );
    assert_eq!(
        parse_remote_ip("fe80::1")
            .expect("ipv6 link local")
            .display_host(),
        "[fe80::1]"
    );
    assert_eq!(
        parse_remote_ip("10.0.0.5:22")
            .expect("default port")
            .display_target("ubuntu"),
        "ubuntu@10.0.0.5"
    );
    assert_eq!(
        parse_remote_ip("10.0.0.5:2222")
            .expect("custom port")
            .display_target("ubuntu"),
        "ubuntu@10.0.0.5:2222"
    );
}

#[test]
fn parse_remote_ip_rejects_hostnames_bad_ports_and_control_chars() {
    for bad in [
        "",
        "   ",
        "example.com",
        "example.com:22",
        "192.168.1.10:0",
        "192.168.1.10:70000",
        "192.168.1.10:abc",
        "192.168.1.10:",
        "192.168.1.10\n",
        "192.168.1.10 22",
        "[::1",
        "[::1]22",
        "[::1]:0",
    ] {
        assert!(parse_remote_ip(bad).is_err(), "expected error for {bad:?}");
    }
}

#[test]
fn validate_rejects_duplicates_empty_password_and_invalid_ids() {
    let dup_target = RemoteSettings {
        hosts: vec![
            sample_host("remote-1", "192.168.1.10", "root", "pw1"),
            sample_host("remote-2", "192.168.1.10:22", "root", "pw2"),
        ],
    };
    assert!(validate_remote_settings(&dup_target).is_err());

    let dup_id = RemoteSettings {
        hosts: vec![
            sample_host("remote-1", "192.168.1.10", "root", "pw1"),
            sample_host("remote-1", "192.168.1.11", "root", "pw2"),
        ],
    };
    assert!(validate_remote_settings(&dup_id).is_err());

    let empty_pw = RemoteSettings {
        hosts: vec![sample_host("remote-1", "192.168.1.10", "root", "")],
    };
    assert!(validate_remote_settings(&empty_pw).is_err());

    let bad_id = RemoteSettings {
        hosts: vec![sample_host("Bad ID", "192.168.1.10", "root", "secret")],
    };
    assert!(validate_remote_settings(&bad_id).is_err());

    let bad_fp = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            host_key_fingerprint: Some("MD5:abc".into()),
            ..sample_host("remote-1", "192.168.1.10", "root", "secret")
        }],
    };
    assert!(validate_remote_settings(&bad_fp).is_err());
}

#[test]
fn debug_implementation_redacts_password() {
    let host = sample_host("remote-1", "192.168.1.10", "admin", "SuperSecret123!");
    let rendered = format!("{host:?}");
    assert!(
        !rendered.contains("SuperSecret123!"),
        "password leaked in Debug output: {rendered}"
    );
    assert!(rendered.contains("[REDACTED]"));
}

#[test]
fn save_and_load_round_trip_with_0600_permissions() {
    let path = temp_config_path("roundtrip");
    let settings = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            host_key_fingerprint: Some("SHA256:abcdef123456".into()),
            ..sample_host("remote-1", "192.168.211.135", "admin", "pw-with-space ")
        }],
    };
    save_remote_to(&path, &settings).expect("save succeeds");
    let loaded = load_remote_or_default(&path).expect("load succeeds");
    assert_eq!(loaded, settings);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "remote.json must be 0600");
    }

    let _ = std::fs::remove_dir_all(path.parent().and_then(|p| p.parent()).expect("root"));
}

#[test]
fn save_learned_host_key_at_covers_ignored_saved_matched_and_conflict() {
    let path = temp_config_path("tofu");
    let settings = RemoteSettings {
        hosts: vec![sample_host("remote-1", "192.168.1.10", "ubuntu", "secret")],
    };
    save_remote_to(&path, &settings).expect("save initial");

    let addr = parse_remote_ip("192.168.1.10").expect("addr");
    let wrong_addr = parse_remote_ip("192.168.1.99").expect("wrong addr");

    // IP 不匹配 -> Ignored
    assert_eq!(
        save_learned_host_key_at(&path, "remote-1", wrong_addr, "SHA256:first")
            .expect("skip wrong addr"),
        SaveLearnedHostKeyOutcome::Ignored
    );
    // 未知 ID -> Ignored
    assert_eq!(
        save_learned_host_key_at(&path, "missing", addr, "SHA256:first").expect("skip missing"),
        SaveLearnedHostKeyOutcome::Ignored
    );
    // 首次成功写回 -> Saved
    let saved =
        save_learned_host_key_at(&path, "remote-1", addr, "SHA256:first").expect("persist tofu");
    match saved {
        SaveLearnedHostKeyOutcome::Saved(updated) => {
            assert_eq!(
                updated.hosts[0].host_key_fingerprint.as_deref(),
                Some("SHA256:first")
            );
        }
        other => panic!("expected Saved, got {other:?}"),
    }
    // 相同指纹再次写回 -> AlreadyMatched
    assert_eq!(
        save_learned_host_key_at(&path, "remote-1", addr, "SHA256:first").expect("same fp"),
        SaveLearnedHostKeyOutcome::AlreadyMatched
    );
    // 不同指纹并发冲突 -> Conflict，且不覆盖磁盘
    assert_eq!(
        save_learned_host_key_at(&path, "remote-1", addr, "SHA256:second").expect("conflict fp"),
        SaveLearnedHostKeyOutcome::Conflict {
            expected: "SHA256:first".into(),
            observed: "SHA256:second".into(),
        }
    );
    let on_disk = load_remote_or_default(&path).expect("reload");
    assert_eq!(
        on_disk.hosts[0].host_key_fingerprint.as_deref(),
        Some("SHA256:first")
    );

    let _ = std::fs::remove_dir_all(path.parent().and_then(|p| p.parent()).expect("root"));
}

#[test]
fn custom_name_and_os_round_trip_and_display_priority() {
    let path = temp_config_path("name-os");
    let mut named = sample_host("win-1", "192.168.210.61", "Lenovo", "secret");
    named.name = "  win-box  ".into();
    named.os = Some(RemoteOs::Windows);
    let mut mac = sample_host("mac-1", "192.168.210.179", "beyondpower", "secret");
    mac.name = "mac-deploy".into();
    mac.os = Some(RemoteOs::Mac);
    let unnamed = sample_host("plain-1", "10.0.0.5:2222", "root", "secret");

    let settings = RemoteSettings {
        hosts: vec![named, mac, unnamed],
    };
    save_remote_to(&path, &settings).expect("save with name and os");
    let loaded = load_remote_or_default(&path).expect("reload");

    assert_eq!(loaded.hosts[0].name, "win-box");
    assert_eq!(loaded.hosts[0].os, Some(RemoteOs::Windows));
    assert_eq!(loaded.hosts[0].display_target(), "win-box");
    assert_eq!(loaded.hosts[0].target_addr(), "Lenovo@192.168.210.61");

    assert_eq!(loaded.hosts[1].name, "mac-deploy");
    assert_eq!(loaded.hosts[1].os, Some(RemoteOs::Mac));
    assert_eq!(loaded.hosts[1].display_target(), "mac-deploy");

    assert_eq!(loaded.hosts[2].display_target(), "root@10.0.0.5:2222");

    for raw_bad in ["bad\nname", "box\n", "\tbox", "box\r"] {
        let bad_name = RemoteSettings {
            hosts: vec![RemoteHostConfig {
                name: raw_bad.into(),
                ..sample_host("bad-1", "10.0.0.9", "root", "secret")
            }],
        };
        assert!(
            validate_remote_settings(&bad_name).is_err(),
            "expected control-char error for {raw_bad:?}"
        );
    }

    let _ = std::fs::remove_dir_all(path.parent().and_then(|p| p.parent()).expect("root"));
}

#[test]
fn remote_os_deserializes_case_insensitively_and_empty_string_as_none() {
    let json = r#"{
        "hosts": [
            {"id": "h1", "os": "Linux", "ip": "10.0.0.1", "username": "root", "password": "pw"},
            {"id": "h2", "os": "macOS", "ip": "10.0.0.2", "username": "root", "password": "pw"},
            {"id": "h3", "os": "DARWIN", "ip": "10.0.0.3", "username": "root", "password": "pw"},
            {"id": "h4", "os": "Windows", "ip": "10.0.0.4", "username": "root", "password": "pw"},
            {"id": "h5", "os": "", "ip": "10.0.0.5", "username": "root", "password": "pw"},
            {"id": "h6", "os": "   ", "ip": "10.0.0.6", "username": "root", "password": "pw"}
        ]
    }"#;
    let parsed: RemoteSettings = serde_json::from_str(json).expect("case-insensitive os json");
    assert_eq!(parsed.hosts[0].os, Some(RemoteOs::Linux));
    assert_eq!(parsed.hosts[1].os, Some(RemoteOs::Mac));
    assert_eq!(parsed.hosts[2].os, Some(RemoteOs::Mac));
    assert_eq!(parsed.hosts[3].os, Some(RemoteOs::Windows));
    assert_eq!(parsed.hosts[4].os, None);
    assert_eq!(parsed.hosts[5].os, None);

    let bad_json =
        r#"{"hosts":[{"id":"h1","os":"Plan9","ip":"10.0.0.1","username":"root","password":"pw"}]}"#;
    assert!(serde_json::from_str::<RemoteSettings>(bad_json).is_err());
}

#[test]
fn legacy_json_without_auth_type_defaults_to_password() {
    let json = r#"{
        "hosts": [
            {"id": "legacy-1", "ip": "10.0.0.1", "username": "root", "password": "pw"}
        ]
    }"#;
    let parsed: RemoteSettings = serde_json::from_str(json).expect("legacy json");
    assert_eq!(parsed.hosts.len(), 1);
    assert_eq!(parsed.hosts[0].auth_type, RemoteAuthType::Password);
    assert!(parsed.hosts[0].private_key_path.is_empty());
    assert!(parsed.hosts[0].passphrase.is_empty());
    validate_remote_settings(&parsed).expect("legacy host valid");
}

#[test]
fn publickey_auth_validation_roundtrip_and_debug_redaction() {
    let valid = RemoteSettings {
        hosts: vec![
            sample_key_host("k1", "10.0.0.1", "ubuntu", "~/.ssh/id_ed25519", ""),
            sample_key_host(
                "k2",
                "10.0.0.2:2222",
                "admin",
                "/etc/ssh/custom_key",
                "my-passphrase ",
            ),
            sample_key_host(
                "k3",
                "10.0.0.3",
                "winuser",
                r"C:\Users\winuser\.ssh\id_ed25519",
                "",
            ),
        ],
    };
    validate_remote_settings(&valid).expect("valid publickey hosts");

    let rendered = format!("{:?}", valid.hosts[1]);
    assert!(
        !rendered.contains("my-passphrase"),
        "passphrase leaked in Debug output: {rendered}"
    );
    assert!(rendered.contains("/etc/ssh/custom_key"));
    assert!(rendered.contains("[REDACTED]"));

    let path = temp_config_path("publickey-roundtrip");
    save_remote_to(&path, &valid).expect("save publickey hosts");
    let loaded = load_remote_or_default(&path).expect("reload publickey hosts");
    assert_eq!(loaded, valid);
    let _ = std::fs::remove_dir_all(path.parent().and_then(|p| p.parent()).expect("root"));

    for bad_path in [
        "",
        "   ",
        "~",
        "~/",
        "~\\   ",
        "~/.ssh/",
        "~/.",
        "~/..",
        "~/ id_ed25519",
        "/",
        "C:\\",
        "C:/",
        "/etc/ssh/",
        "\\\\",
        "\\\\server\\share",
        "id_ed25519",
        ".ssh/id_ed25519",
        "/tmp/key\nnext",
        "/tmp/key\0null",
    ] {
        let bad = RemoteSettings {
            hosts: vec![sample_key_host("bad-k", "10.0.0.9", "root", bad_path, "")],
        };
        assert!(
            validate_remote_settings(&bad).is_err(),
            "expected error for private_key_path {bad_path:?}"
        );
    }

    // 互斥字段校验：手工编辑 remote.json 残留互斥凭据必须被拒收。
    let mut mixed_pw = sample_host("mix-1", "10.0.0.11", "root", "pw");
    mixed_pw.private_key_path = "~/.ssh/id_ed25519".into();
    assert!(
        validate_remote_settings(&RemoteSettings {
            hosts: vec![mixed_pw],
        })
        .is_err()
    );
    let mut mixed_key = sample_key_host("mix-2", "10.0.0.12", "root", "~/.ssh/id_ed25519", "");
    mixed_key.password = "stale-pw".into();
    assert!(
        validate_remote_settings(&RemoteSettings {
            hosts: vec![mixed_key],
        })
        .is_err()
    );

    let bad_passphrase = RemoteSettings {
        hosts: vec![sample_key_host(
            "bad-p",
            "10.0.0.10",
            "root",
            "~/.ssh/id_ed25519",
            "line1\nline2",
        )],
    };
    assert!(validate_remote_settings(&bad_passphrase).is_err());

    let bad_auth_json =
        r#"{"hosts":[{"id":"h1","ip":"10.0.0.1","username":"root","auth_type":"kerberos"}]}"#;
    assert!(serde_json::from_str::<RemoteSettings>(bad_auth_json).is_err());
}

#[test]
fn expand_private_key_path_handles_absolute_and_tilde() {
    let abs = expand_private_key_path(" /tmp/id_ed25519 ").expect("abs path");
    assert_eq!(abs, PathBuf::from("/tmp/id_ed25519"));
    if let Some(home) = crate::platform::home_dir() {
        let expanded = expand_private_key_path("~/.ssh/id_ed25519").expect("tilde path");
        assert_eq!(expanded, home.join(".ssh/id_ed25519"));
        let win_tilde = expand_private_key_path(r"~\.ssh\id_ed25519").expect("win tilde path");
        assert_eq!(win_tilde, home.join(".ssh/id_ed25519"));
    }
}

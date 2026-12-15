//! Windows 远程主机实机端到端验证（默认 `#[ignore]`，需局域网内 `~/.lx-t-dev/config/remote.json` 可达）：
//! 运行：`cargo test --test remote_windows_live -- --ignored --nocapture`

use std::path::PathBuf;
use std::time::Duration;

use lx_tui::config::remote::{RemoteOs, load_remote_or_default};
use lx_tui::pty::PtyEvent;
use lx_tui::remote::{RemoteConnectTarget, WindowsShellKind, connect_ssh, scan_remote_dir};
use lx_tui::terminal::Terminal;
use tokio::sync::mpsc;

#[tokio::test]
#[ignore = "requires reachable Windows host in ~/.lx-t-dev/config/remote.json"]
async fn windows_remote_powershell_cd_osc_cwd_and_multiplexed_scan_live() {
    let home = std::env::var_os("HOME").expect("HOME");
    let config_path = PathBuf::from(home).join(".lx-t-dev/config/remote.json");
    let settings = load_remote_or_default(&config_path).expect("load remote.json");
    let host = settings
        .hosts
        .into_iter()
        .find(|h| h.os == Some(RemoteOs::Windows))
        .expect("windows host in remote.json");
    let addr = host.parsed_addr().expect("valid addr");

    let (tx, mut rx) = mpsc::unbounded_channel::<PtyEvent>();
    let target = RemoteConnectTarget {
        addr,
        username: host.username.clone(),
        auth: lx_tui::remote::RemoteAuth::from_host(&host),
        expected_fingerprint: host.host_key_fingerprint.clone(),
        os: host.os,
        cols: 120,
        rows: 30,
    };

    let outcome = connect_ssh(target, 1, move |ev| {
        let _ = tx.send(ev);
    })
    .await
    .expect("connect_ssh succeeds");
    let mut session = outcome.session;
    assert!(
        matches!(
            session.windows_shell(),
            Some(WindowsShellKind::Pwsh | WindowsShellKind::WindowsPowerShell)
        ),
        "expected PowerShell upgrade, got {:?}",
        session.windows_shell()
    );
    session.start();

    let mut term = Terminal::new(120, 30);

    // 1. 等待初始 PowerShell prompt 上报 OSC 9;9 / OSC 7 初始目录。
    let initial_cwd = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(ev) = rx.recv().await {
            if let PtyEvent::Output(bytes) = ev {
                let responses = term.feed(&bytes);
                if !responses.is_empty() {
                    let _ = session.write(&responses);
                }
                if let Some(cwd) = term.osc_cwd() {
                    return cwd.to_string();
                }
            }
        }
        panic!("PTY exited before initial OSC cwd");
    })
    .await
    .expect("initial OSC cwd timeout");
    println!("initial remote_cwd = {initial_cwd}");
    assert!(
        initial_cwd.starts_with("C:/Users/"),
        "unexpected initial cwd: {initial_cwd}"
    );
    let _ = term.take_osc_cwd_update();

    // 2. 在交互终端执行跨盘 cd `cd D:\project`，验证切换成功并实时上报新路径。
    session.write(b"cd D:\\project\r").expect("write cd");
    let switched_cwd = tokio::time::timeout(Duration::from_secs(6), async {
        while let Some(ev) = rx.recv().await {
            if let PtyEvent::Output(bytes) = ev {
                let responses = term.feed(&bytes);
                if !responses.is_empty() {
                    let _ = session.write(&responses);
                }
                if let Some(next) = term.take_osc_cwd_update()
                    && next.eq_ignore_ascii_case("D:/project")
                {
                    return next;
                }
            }
        }
        panic!("PTY exited before switched OSC cwd");
    })
    .await
    .expect("switched OSC cwd timeout");
    println!("switched remote_cwd = {switched_cwd}");
    assert_eq!(switched_cwd, "D:/project");

    // 3. 复用同一条 SSH 连接多路复用 exec 通道扫描 D:/project、C:/Users/Lenovo 与 D:/。
    let handle = session.exec_handle().expect("live exec handle");
    let project_scan = scan_remote_dir(
        &handle,
        host.os,
        session.windows_shell(),
        Some("D:/project"),
        "",
        3,
    )
    .await
    .expect("scan D:/project");
    println!(
        "D:/project scan: root={}, entries={}",
        project_scan.resolved_root,
        project_scan.entries.len()
    );
    assert_eq!(project_scan.resolved_root, "D:/project");
    assert!(
        project_scan
            .entries
            .iter()
            .all(|e| !e.path.contains('\\') && !e.path.starts_with('/'))
    );

    let drive_scan = scan_remote_dir(
        &handle,
        host.os,
        session.windows_shell(),
        Some("D:/"),
        "D:/",
        1,
    )
    .await
    .expect("scan D:/");
    println!(
        "D:/ scan: root={}, entries={}",
        drive_scan.resolved_root,
        drive_scan.entries.len()
    );
    assert_eq!(drive_scan.resolved_root, "D:/");
    assert!(
        drive_scan
            .entries
            .iter()
            .any(|e| e.path == "D:/project" && e.is_directory),
        "D:/ must include D:/project directory"
    );

    let home_scan = scan_remote_dir(&handle, host.os, session.windows_shell(), None, "", 2)
        .await
        .expect("scan home");
    println!(
        "home scan: root={}, entries={}",
        home_scan.resolved_root,
        home_scan.entries.len()
    );
    assert!(home_scan.resolved_root.starts_with("C:/Users/"));
    assert!(!home_scan.entries.is_empty());

    session.shutdown().await;
}

#[tokio::test]
#[ignore = "requires reachable publickey Windows host in ~/.lx-t-dev/config/remote.json"]
async fn windows_remote_publickey_auth_live() {
    use lx_tui::config::remote::{RemoteAuthType, save_learned_host_key_at};

    let home = std::env::var_os("HOME").expect("HOME");
    let config_path = PathBuf::from(home).join(".lx-t-dev/config/remote.json");
    let settings = load_remote_or_default(&config_path).expect("load remote.json");
    let host = settings
        .hosts
        .into_iter()
        .find(|h| h.os == Some(RemoteOs::Windows) && h.auth_type == RemoteAuthType::Publickey)
        .expect("publickey windows host in remote.json");
    let addr = host.parsed_addr().expect("valid addr");

    let (tx, mut rx) = mpsc::unbounded_channel::<PtyEvent>();
    let target = RemoteConnectTarget {
        addr,
        username: host.username.clone(),
        auth: lx_tui::remote::RemoteAuth::from_host(&host),
        expected_fingerprint: host.host_key_fingerprint.clone(),
        os: host.os,
        cols: 120,
        rows: 30,
    };

    let outcome = connect_ssh(target, 2, move |ev| {
        let _ = tx.send(ev);
    })
    .await
    .expect("publickey connect_ssh succeeds");
    if let Some(fp) = outcome.learned_fingerprint.as_deref() {
        println!("learned TOFU fingerprint = {fp}");
        save_learned_host_key_at(&config_path, &host.id, addr, fp)
            .expect("persist learned TOFU fingerprint");
    }

    let mut session = outcome.session;
    assert!(
        matches!(
            session.windows_shell(),
            Some(WindowsShellKind::Pwsh | WindowsShellKind::WindowsPowerShell)
        ),
        "expected PowerShell upgrade, got {:?}",
        session.windows_shell()
    );
    session.start();

    let mut term = Terminal::new(120, 30);
    let initial_cwd = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(ev) = rx.recv().await {
            if let PtyEvent::Output(bytes) = ev {
                let responses = term.feed(&bytes);
                if !responses.is_empty() {
                    let _ = session.write(&responses);
                }
                if let Some(cwd) = term.osc_cwd() {
                    return cwd.to_string();
                }
            }
        }
        panic!("PTY exited before initial OSC cwd");
    })
    .await
    .expect("initial OSC cwd timeout");
    println!("publickey initial remote_cwd = {initial_cwd}");
    assert!(
        initial_cwd.starts_with("C:/Users/"),
        "unexpected initial cwd: {initial_cwd}"
    );

    let handle = session.exec_handle().expect("live exec handle");
    let home_scan = scan_remote_dir(&handle, host.os, session.windows_shell(), None, "", 2)
        .await
        .expect("scan home over publickey session");
    println!(
        "publickey home scan: root={}, entries={}",
        home_scan.resolved_root,
        home_scan.entries.len()
    );
    assert!(home_scan.resolved_root.starts_with("C:/Users/"));
    assert!(!home_scan.entries.is_empty());

    session.shutdown().await;
}

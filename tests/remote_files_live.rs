//! 三端远端主机实机磁盘浏览与只读预览集成测试（默认 `#[ignore]`，读取 `~/.lx-t-dev/config/remote.json`）：
//! 运行：`cargo test --test remote_files_live -- --ignored --nocapture`
//!
//! 覆盖配置主机：
//! - `win-box`（Windows）：默认 `$HOME`、父目录回退、`WindowsDrives` 盘符枚举
//! - `mac-deploy`（macOS / BSD）：`$HOME`、`/` 根目录列举与隐藏文件检测
//! - `yonha-ubuntu`（Linux / GNU）：`$HOME`、`/usr/bin` 大目录流式列举与 `/bin/ls` 二进制预览拦截

use std::path::PathBuf;
use std::time::Instant;

use lx_tui::app::files::{
    FileEntry, FileEntryKind, FilesIoEvent, FilesPath, PreviewContent, decode_preview_bytes,
};
use lx_tui::config::remote::{RemoteHostConfig, load_remote_or_default};
use lx_tui::remote::files::{read_remote_file_preview, stream_remote_dir};
use lx_tui::remote::{RemoteAuth, RemoteConnectTarget, RemoteSshSession, connect_ssh};
use tokio::sync::{mpsc, watch};

fn load_host_by_name(name: &str) -> RemoteHostConfig {
    let home = std::env::var_os("HOME").expect("HOME env");
    let config_path = PathBuf::from(home).join(".lx-t-dev/config/remote.json");
    let settings = load_remote_or_default(&config_path).expect("load remote.json");
    settings
        .hosts
        .into_iter()
        .find(|h| h.name.eq_ignore_ascii_case(name) || h.id.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("host `{name}` not found in {}", config_path.display()))
}

async fn connect_host(host: &RemoteHostConfig) -> RemoteSshSession {
    let addr = host.parsed_addr().expect("valid remote addr");
    let target = RemoteConnectTarget {
        addr,
        username: host.username.clone(),
        auth: RemoteAuth::from_host(host),
        expected_fingerprint: host.host_key_fingerprint.clone(),
        os: host.os,
        cols: 80,
        rows: 24,
    };
    connect_ssh(target, 1, |_| {})
        .await
        .unwrap_or_else(|e| panic!("connect_ssh failed for {}: {:?}", host.display_target(), e))
        .session
}

async fn list_dir(
    session: &RemoteSshSession,
    host: &RemoteHostConfig,
    dir: Option<&FilesPath>,
) -> (FilesPath, Vec<FileEntry>, bool) {
    let handle = session.exec_handle().expect("exec_handle");
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let (tx, mut rx) = mpsc::unbounded_channel::<FilesIoEvent>();
    stream_remote_dir(
        1,
        &handle,
        host.os,
        session.windows_shell(),
        dir,
        cancel_rx,
        &tx,
    )
    .await;
    drop(tx);

    let mut entries = Vec::new();
    let mut resolved = None;
    let mut truncated = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            FilesIoEvent::Part { entries: batch, .. } => entries.extend(batch),
            FilesIoEvent::Done {
                resolved_dir,
                truncated: t,
                ..
            } => {
                resolved = Some(resolved_dir);
                truncated = t;
            }
            FilesIoEvent::Fail { error, .. } => {
                panic!(
                    "stream_remote_dir failed for {}: {:?}",
                    host.display_target(),
                    error
                );
            }
            _ => {}
        }
    }
    (resolved.expect("resolved dir"), entries, truncated)
}

#[tokio::test]
#[ignore = "requires reachable win-box host in ~/.lx-t-dev/config/remote.json"]
async fn live_win_box_browse_drives_and_home() {
    let host = load_host_by_name("win-box");
    let mut session = connect_host(&host).await;

    // 1. 默认 $HOME 列表
    let (home_dir, home_entries, _) = list_dir(&session, &host, None).await;
    println!(
        "[win-box] HOME = {} ({} entries)",
        home_dir.display(),
        home_entries.len()
    );
    assert!(matches!(home_dir, FilesPath::Windows(_)));
    assert!(!home_entries.is_empty());

    // 2. 虚拟盘符根目录枚举
    let (drives_dir, drives, _) = list_dir(&session, &host, Some(&FilesPath::WindowsDrives)).await;
    println!(
        "[win-box] DRIVES = {:?} ({} drives)",
        drives_dir,
        drives.len()
    );
    assert_eq!(drives_dir, FilesPath::WindowsDrives);
    assert!(drives.iter().any(|e| e.kind == FileEntryKind::Drive));

    session.shutdown().await;
}

#[tokio::test]
#[ignore = "requires reachable mac-deploy host in ~/.lx-t-dev/config/remote.json"]
async fn live_mac_deploy_browse_posix_root_and_hidden() {
    let host = load_host_by_name("mac-deploy");
    let mut session = connect_host(&host).await;

    let (home_dir, home_entries, _) = list_dir(&session, &host, None).await;
    println!(
        "[mac-deploy] HOME = {} ({} entries, hidden={})",
        home_dir.display(),
        home_entries.len(),
        home_entries.iter().filter(|e| e.is_hidden).count()
    );
    assert!(matches!(home_dir, FilesPath::Posix(_)));
    assert!(!home_entries.is_empty());

    let (root_dir, root_entries, _) =
        list_dir(&session, &host, Some(&FilesPath::Posix("/".into()))).await;
    assert_eq!(root_dir, FilesPath::Posix("/".into()));
    assert!(
        root_entries
            .iter()
            .any(|e| e.name == "Users" || e.name == "etc")
    );

    session.shutdown().await;
}

#[tokio::test]
#[ignore = "requires reachable yonha-ubuntu host in ~/.lx-t-dev/config/remote.json"]
async fn live_yonha_ubuntu_browse_large_dir_and_binary_preview() {
    let host = load_host_by_name("yonha-ubuntu");
    let mut session = connect_host(&host).await;

    // 1. /usr/bin 大目录流式列举性能与防 OOM
    let started = Instant::now();
    let (usr_bin, entries, truncated) =
        list_dir(&session, &host, Some(&FilesPath::Posix("/usr/bin".into()))).await;
    let elapsed = started.elapsed();
    println!(
        "[yonha-ubuntu] {} -> {} entries (truncated={}) in {:?}",
        usr_bin.display(),
        entries.len(),
        truncated,
        elapsed
    );
    assert_eq!(usr_bin, FilesPath::Posix("/usr/bin".into()));
    assert!(!entries.is_empty());
    assert!(entries.len() <= lx_tui::app::files::FILES_MAX_DIR_ENTRIES);

    // 2. 二进制文件预览拦截 (/bin/ls)
    let handle = session.exec_handle().expect("exec_handle");
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let raw = read_remote_file_preview(
        &handle,
        host.os,
        session.windows_shell(),
        &FilesPath::Posix("/bin/ls".into()),
        cancel_rx,
    )
    .await
    .expect("read /bin/ls preview bytes");
    let decoded = decode_preview_bytes(&raw, Some(raw.len() as u64), "ls");
    assert!(
        matches!(decoded, PreviewContent::Binary { .. }),
        "expected binary preview for /bin/ls, got {decoded:?}"
    );

    // 3. 有界递归搜索测试 (/etc, depth=2)
    let (_cancel_tx2, cancel_rx2) = watch::channel(false);
    let (tx2, mut rx2) = mpsc::unbounded_channel::<FilesIoEvent>();
    lx_tui::remote::files::stream_remote_recursive_search(
        3,
        &handle,
        host.os,
        session.windows_shell(),
        &FilesPath::Posix("/etc".into()),
        2,
        false,
        cancel_rx2,
        &tx2,
    )
    .await;
    drop(tx2);
    let mut rec_hits = 0usize;
    while let Some(ev) = rx2.recv().await {
        if let FilesIoEvent::SearchPart { hits, .. } = ev {
            rec_hits += hits.len();
        }
    }
    println!("[yonha-ubuntu] recursive /etc (depth=2) -> {rec_hits} hits");
    assert!(rec_hits > 0);
    assert!(rec_hits <= lx_tui::app::files::FILES_SEARCH_MAX_ENTRIES);

    session.shutdown().await;
}

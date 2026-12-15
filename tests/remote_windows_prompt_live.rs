//! Windows 远程主机实机联调集成测试（显式 `--ignored` 运行）。
//!
//! 职责：
//! 1. 运行时从本机 `~/.lx-t-dev/config/remote.json`（或 `LX_TUI_LIVE_REMOTE_CONFIG` 环境变量）
//!    读取已配置的 `windows-box` 主机，不硬编码任何 IP、用户名、密码或 TOFU 指纹；
//! 2. 发起真实 SSH 2.0 建连、验证 Windows `exec` 通道与远端目录扫描连通性并优雅断开；
//! 3. 在系统临时目录创建独立隔离 SQLite 文件（RAII 自动清理，绝不触碰 `~/.lx-t-dev/db/lx.db`），
//!    驱动真实的 `app::update::*` + `Persistence::pump` 完成 Prompt 保存草稿、编辑正文、
//!    分页、Recent 抽屉记录与模拟重启恢复全链路验证。
//!
//! 运行命令：
//! ```bash
//! cargo test --test remote_windows_prompt_live -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lx_tui::app::overlay::{Overlay, RenameTarget, TextInput};
use lx_tui::app::prompt::{PromptEditing, PromptPageId, recent_page_rows};
use lx_tui::app::state::AppState;
use lx_tui::app::update;
use lx_tui::config::remote::{load_remote_from, parse_remote_ip, remote_config_path};
use lx_tui::db::Database;
use lx_tui::db::service::Persistence;
use lx_tui::remote::{RemoteConnectTarget, connect_ssh, scan_remote_dir};

struct TempDbGuard {
    path: PathBuf,
}

impl TempDbGuard {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lx-tui-{prefix}-{pid}-{nanos}.db"));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDbGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let wal = PathBuf::from(format!("{}-wal", self.path.display()));
        let shm = PathBuf::from(format!("{}-shm", self.path.display()));
        let _ = std::fs::remove_file(wal);
        let _ = std::fs::remove_file(shm);
    }
}

fn resolve_live_remote_config_path() -> PathBuf {
    if let Ok(custom) = std::env::var("LX_TUI_LIVE_REMOTE_CONFIG") {
        return PathBuf::from(custom);
    }
    remote_config_path().expect("resolve remote config path")
}

#[tokio::test]
#[ignore = "requires local ~/.lx-t-dev/config/remote.json windows-box host"]
async fn windows_remote_ssh_connect_and_prompt_persistence_roundtrip() {
    // 1. 运行时读取本机 remote.json 中的 windows-box 配置。
    let config_path = resolve_live_remote_config_path();
    let settings = load_remote_from(&config_path)
        .expect("load remote.json")
        .expect("remote.json must exist");
    let host = settings
        .host("windows-box")
        .expect("windows-box host must be configured in remote.json")
        .clone();
    let addr = parse_remote_ip(&host.ip).expect("valid windows-box ip");

    // 2. 真实 SSH 连接到 Windows 主机并验证 exec/目录扫描通路，完成后优雅关闭。
    let target = RemoteConnectTarget {
        addr,
        username: host.username.clone(),
        auth: lx_tui::remote::RemoteAuth::from_host(&host),
        expected_fingerprint: host.host_key_fingerprint.clone(),
        os: host.os,
        cols: 120,
        rows: 36,
    };
    let mut outcome = connect_ssh(target, 1, |_event| {})
        .await
        .expect("real SSH connection to windows-box must succeed");
    let exec_handle = outcome
        .session
        .exec_handle()
        .expect("connected SSH session must expose exec handle");
    let scan = scan_remote_dir(
        &exec_handle,
        host.os,
        outcome.session.windows_shell(),
        None,
        "",
        1,
    )
    .await
    .expect("remote directory scan on windows-box must succeed");
    assert!(
        !scan.entries.is_empty(),
        "windows-box home directory scan should return entries"
    );
    outcome.session.kill();

    // 3. 使用完全隔离的临时 SQLite 文件驱动真实 Remote Workspace + Prompt 全链路持久化。
    let temp_db = TempDbGuard::new("windows-remote-prompt-live");
    let db = Database::open(temp_db.path()).expect("open isolated temp db");
    let mut service = Persistence::with_database_at(db, temp_db.path().to_path_buf());

    let mut state = AppState::demo();
    state.remote_config = settings.clone();
    assert!(update::create_remote_workspace(&mut state, "windows-box"));
    let ws_idx = state.active_workspace;
    assert!(state.workspaces[ws_idx].is_remote());
    assert!(state.workspaces[ws_idx].cwd.is_none());
    assert!(service.pump(&mut state));

    // 3.1 Temp 草稿写入并经 SaveDraft 保存为正式条目。
    state.prompt.insert_str(
        "&&& add --start\n{title: Windows Check}\nverify prompt persistence\n&&& add --end",
    );
    update::save_prompt_now(&mut state);
    assert!(matches!(state.overlay, Some(Overlay::SaveDraft(_))));
    if let Some(Overlay::SaveDraft(dialog)) = state.overlay.as_mut() {
        dialog.name = TextInput::new("WinLivePrompt");
    }
    update::commit_save_draft(&mut state);
    assert!(state.overlay.is_none());
    assert!(service.pump(&mut state));

    let item_id = match state.workspaces[ws_idx].prompt_panel.editing {
        Some(PromptEditing::Item(id)) => id,
        other => panic!("SaveDraft must bind created item, got {other:?}"),
    };
    let page1_id = state.workspaces[ws_idx]
        .prompt_panel
        .tree
        .item(item_id)
        .and_then(|item| item.active_page.saved())
        .expect("saved page 1 id");

    // 3.2 修改正文并保存，校验 Recent 记录与 is_saved 状态。
    state.prompt.insert_str("\nsaved after live ssh check");
    update::save_prompt_now(&mut state);
    assert!(service.pump(&mut state));
    assert!(state.prompt.is_saved());
    let recent = recent_page_rows(
        &state.workspaces[ws_idx].prompt_panel,
        None,
        lx_tui::platform::current_unix_secs(),
    );
    assert!(
        recent
            .iter()
            .any(|row| row.item_id == item_id && row.page_id == PromptPageId::Saved(page1_id)),
        "saved remote prompt page must appear in recent drawer"
    );

    // 3.3 新建第二页、写入内容、重命名条目并保存。
    assert!(update::open_new_page(&mut state));
    assert!(service.pump(&mut state));
    let page2_id = state.workspaces[ws_idx]
        .prompt_panel
        .tree
        .item(item_id)
        .and_then(|item| item.active_page.saved())
        .expect("saved page 2 id");
    state.prompt.insert_str("windows page 2 notes");
    update::commit_editing_prompt(&mut state);
    update::commit_prompt_rename(
        &mut state,
        RenameTarget::PromptItem {
            workspace: ws_idx,
            item_id,
        },
        "WinLivePromptV2".into(),
    );
    assert!(service.pump(&mut state));

    // 4. 模拟重启：关闭服务、重新打开同一临时 SQLite，恢复远程工作区并校验全部记录内容完好。
    drop(service);
    let reopened = Database::open(temp_db.path()).expect("reopen isolated temp db");
    let mut restarted_service =
        Persistence::with_database_at(reopened, temp_db.path().to_path_buf());
    let mut restarted_state = AppState::demo();
    restarted_state.workspaces[0].cwd = None;
    restarted_state.remote_config = settings;
    assert!(restarted_service.restore_active_workspaces(&mut restarted_state));
    let restored_idx = restarted_state
        .find_remote_workspace_index("windows-box")
        .expect("windows-box workspace restored");
    update::switch_workspace(&mut restarted_state, restored_idx);
    assert!(restarted_service.pump(&mut restarted_state));
    let restored_item = restarted_state.workspaces[restored_idx]
        .prompt_panel
        .tree
        .item(item_id)
        .expect("prompt item restored from isolated db");
    assert_eq!(restored_item.name, "WinLivePromptV2");
    assert_eq!(restored_item.active_page, PromptPageId::Saved(page2_id));
    assert_eq!(restored_item.pages.len(), 2);
    assert!(
        restored_item
            .page(PromptPageId::Saved(page1_id))
            .expect("page 1")
            .content
            .ends_with("\nsaved after live ssh check")
    );
    assert_eq!(
        restored_item
            .page(PromptPageId::Saved(page2_id))
            .expect("page 2")
            .content,
        "windows page 2 notes"
    );

    drop(restarted_service);
    // temp_db Drop 自动清理临时 SQLite 及 wal/shm 文件。
}

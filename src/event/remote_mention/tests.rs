//! Remote `@` 事件层异步扫描管理与断连降级单测。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::app::actions::EditorCommand;
use crate::app::markdown::MentionEntry;
use crate::app::state::{
    AppState, PaneRemoteState, PaneRemoteStatus, Workspace, WorkspaceRemote, remote_workspace_key,
};
use crate::app::update;
use crate::config::remote::{RemoteHostConfig, RemoteOs, RemoteSettings};
use crate::event::{AppEvent, handle_app_event};

use super::RemoteMentionScanManager;

#[tokio::test]
async fn scan_manager_aborts_replaced_and_all_inflight_tasks() {
    let mut mgr = RemoteMentionScanManager::default();
    let p1 = crate::tiling::PaneId::alloc();
    let p2 = crate::tiling::PaneId::alloc();

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let dropped_old = Arc::new(AtomicBool::new(false));
    let flag_old = Arc::clone(&dropped_old);
    let ready_old = Arc::new(tokio::sync::Notify::new());
    let ready_old_tx = Arc::clone(&ready_old);
    let t_old = tokio::spawn(async move {
        let _guard = DropFlag(flag_old);
        ready_old_tx.notify_one();
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    ready_old.notified().await;
    mgr.spawn_or_replace(p1, 1, t_old);

    let dropped_new = Arc::new(AtomicBool::new(false));
    let flag_new = Arc::clone(&dropped_new);
    let ready_new = Arc::new(tokio::sync::Notify::new());
    let ready_new_tx = Arc::clone(&ready_new);
    let t_new = tokio::spawn(async move {
        let _guard = DropFlag(flag_new);
        ready_new_tx.notify_one();
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    ready_new.notified().await;
    mgr.spawn_or_replace(p1, 2, t_new);

    let dropped_p2 = Arc::new(AtomicBool::new(false));
    let flag_p2 = Arc::clone(&dropped_p2);
    let ready_p2 = Arc::new(tokio::sync::Notify::new());
    let ready_p2_tx = Arc::clone(&ready_p2);
    let t_p2 = tokio::spawn(async move {
        let _guard = DropFlag(flag_p2);
        ready_p2_tx.notify_one();
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    ready_p2.notified().await;
    mgr.spawn_or_replace(p2, 1, t_p2);

    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        dropped_old.load(Ordering::Acquire),
        "新扫描必须中止同 prompt 旧任务"
    );
    assert!(!dropped_new.load(Ordering::Acquire));

    mgr.abort_all();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(dropped_new.load(Ordering::Acquire));
    assert!(dropped_p2.load(Ordering::Acquire));
}

#[tokio::test]
async fn pump_mention_scan_without_live_session_fails_gracefully_and_dispatch_applies_results() {
    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "win-1".into(),
            name: "win-box".into(),
            os: Some(RemoteOs::Windows),
            ip: "192.168.210.61".into(),
            username: "Lenovo".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    let remote_ws = Workspace::single_remote(
        "win-box".into(),
        WorkspaceRemote {
            host_id: "win-1".into(),
            display_target: "win-box".into(),
            scope_key: remote_workspace_key("win-1"),
            host_available: true,
        },
    );
    state.workspaces.push(remote_ws);
    update::switch_workspace(&mut state, 1);

    let pane_id = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane_id).expect("pane").remote = Some(PaneRemoteState {
        host_id: "win-1".into(),
        display_target: "win-box".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: Some("D:/project".into()),
    });
    update::focus_prompt(&mut state);
    update::apply_editor(&mut state, EditorCommand::InsertChar('@'));

    // 1. 若 sessions 中尚无存活句柄，立即回投错误清除 pending，不卡在 Loading。
    let sessions = HashMap::new();
    let mut mgr = RemoteMentionScanManager::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    crate::event::commands::pump_mention_scan(&mut state, &sessions, &mut mgr, &tx);

    let event = rx
        .try_recv()
        .expect("immediate disconnected fallback event");
    let mut chat_streams = crate::event::chat::ChatStreams::default();
    let mut sessions_mut = HashMap::new();
    handle_app_event(
        event,
        &mut state,
        &mut sessions_mut,
        &mut chat_streams,
        &crate::db::service::Persistence::without_database(),
    );
    assert!(!state.prompt.mention_loading());
    assert!(state.prompt.remote_mention_error().is_some());

    // 2. 模拟一次正常回投：更新缓存并展示候选。
    state.prompt.mark_mention_cache_dirty();
    update::apply_editor(&mut state, EditorCommand::InsertChar('s'));
    let req = state.prompt.take_mention_scan_request().expect("scan req");
    let prompt_id = state.prompt.id();
    handle_app_event(
        AppEvent::RemoteMentionScanned {
            prompt: prompt_id,
            generation: req.generation(),
            mount_prefix: String::new(),
            resolved_root: Some("D:/project".into()),
            truncated: false,
            result: Ok(vec![MentionEntry {
                path: "src/main.rs".into(),
                is_directory: false,
            }]),
        },
        &mut state,
        &mut sessions_mut,
        &mut chat_streams,
        &crate::db::service::Persistence::without_database(),
    );
    assert_eq!(
        state.prompt.mention().expect("panel").items()[0].path,
        "src/main.rs"
    );
}

//! 右侧 `Files` 面板异步 I/O 调度器：管理在途目录流式任务、预览任务与远端连接池。

mod local;
mod preview;
pub(crate) mod remote;
mod search;

use std::collections::HashMap;

use tokio::sync::{mpsc, watch};

use crate::app::files::{FilesIoEvent, FilesScope};
use crate::app::state::AppState;
use crate::event::remote::PaneSession;
use crate::tiling::PaneId;

use remote::{FilesRemotePool, find_existing_pane_exec, spawn_remote_list};

struct ActiveTask {
    ticket: u64,
    cancel: watch::Sender<bool>,
    handle: tokio::task::JoinHandle<()>,
}

impl ActiveTask {
    fn cancel_and_abort(self) {
        let _ = self.cancel.send(true);
        self.handle.abort();
    }
}

/// 右侧 `Files` 面板事件循环级管理器（同一时刻至多 1 个目录任务 + 1 个预览任务）。
pub(crate) struct FilesBrowserManager {
    active_list: Option<ActiveTask>,
    active_preview: Option<ActiveTask>,
    active_search: Option<ActiveTask>,
    remote_pool: FilesRemotePool,
    tx: mpsc::UnboundedSender<FilesIoEvent>,
    rx: mpsc::UnboundedReceiver<FilesIoEvent>,
}

impl Default for FilesBrowserManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FilesBrowserManager {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            active_list: None,
            active_preview: None,
            active_search: None,
            remote_pool: FilesRemotePool::default(),
            tx,
            rx,
        }
    }

    /// 泵取 `state.files_panel` 中的待执行目录/预览请求，取消旧任务并启动新任务。
    pub(crate) fn pump(&mut self, state: &mut AppState, sessions: &HashMap<PaneId, PaneSession>) {
        if let Some(req) = state.files_panel.take_pending_list() {
            if let Some(prev) = self.active_list.take() {
                prev.cancel_and_abort();
            }
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let handle = match req.scope {
                FilesScope::Local => {
                    local::spawn_local_list(req.ticket, req.dir, cancel_rx, self.tx.clone())
                }
                FilesScope::Remote { host_id, os, .. } => {
                    let existing = find_existing_pane_exec(state, sessions, &host_id, os);
                    let host_cfg = state.remote_config.host(&host_id).cloned();
                    spawn_remote_list(
                        req.ticket,
                        host_cfg,
                        host_id,
                        existing,
                        self.remote_pool.clone(),
                        req.dir,
                        cancel_rx,
                        self.tx.clone(),
                    )
                }
            };
            self.active_list = Some(ActiveTask {
                ticket: req.ticket,
                cancel: cancel_tx,
                handle,
            });
        }

        if let Some(req) = state.files_panel.take_pending_preview() {
            if let Some(prev) = self.active_preview.take() {
                prev.cancel_and_abort();
            }
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let (host_cfg, existing) = match &req.scope {
                FilesScope::Local => (None, None),
                FilesScope::Remote { host_id, os, .. } => (
                    state.remote_config.host(host_id).cloned(),
                    find_existing_pane_exec(state, sessions, host_id, *os),
                ),
            };
            let handle = preview::spawn_file_preview(
                req.ticket,
                req.scope,
                req.path,
                host_cfg,
                existing,
                self.remote_pool.clone(),
                cancel_rx,
                self.tx.clone(),
            );
            self.active_preview = Some(ActiveTask {
                ticket: req.ticket,
                cancel: cancel_tx,
                handle,
            });
        }

        if let Some(req) = state.files_panel.take_pending_search() {
            if let Some(prev) = self.active_search.take() {
                prev.cancel_and_abort();
            }
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let (host_cfg, existing) = match &req.scope {
                FilesScope::Local => (None, None),
                FilesScope::Remote { host_id, os, .. } => (
                    state.remote_config.host(host_id).cloned(),
                    find_existing_pane_exec(state, sessions, host_id, *os),
                ),
            };
            let ticket = req.ticket;
            let handle = search::spawn_search(
                req,
                host_cfg,
                existing,
                self.remote_pool.clone(),
                cancel_rx,
                self.tx.clone(),
            );
            self.active_search = Some(ActiveTask {
                ticket,
                cancel: cancel_tx,
                handle,
            });
        }

        // 关闭预览、清空搜索或切换工作区会直接作废旧 ticket 而不产生新请求：及时取消无主在途任务。
        if self
            .active_list
            .as_ref()
            .is_some_and(|task| task.ticket != state.files_panel.active_list_ticket)
            && let Some(prev) = self.active_list.take()
        {
            prev.cancel_and_abort();
        }
        if self
            .active_preview
            .as_ref()
            .is_some_and(|task| task.ticket != state.files_panel.active_preview_ticket)
            && let Some(prev) = self.active_preview.take()
        {
            prev.cancel_and_abort();
        }
        if self
            .active_search
            .as_ref()
            .is_some_and(|task| task.ticket != state.files_panel.active_search_ticket)
            && let Some(prev) = self.active_search.take()
        {
            prev.cancel_and_abort();
        }

        // 收藏列表变更时原子持久化到 files_favorites.json
        if state.files_panel.favorites_dirty {
            state.files_panel.favorites_dirty = false;
            if let Err(err) =
                crate::config::files_favorites::save_favorites(&state.files_panel.favorites)
            {
                tracing::warn!(%err, "failed to save files_favorites.json");
            }
        }
    }

    /// 跨目录搜索防抖检查：到期时触发实际搜索请求。
    pub(crate) fn tick_debounce(&mut self, state: &mut AppState, now: std::time::Instant) {
        if let Some(due) = state.files_panel.search_debounce_at
            && now >= due
        {
            crate::app::update::files::fire_debounced_search(state);
        }
    }

    /// 异步等待下一条 `FilesIoEvent`（供主事件循环 `tokio::select!` 零轮询唤醒）。
    pub(crate) async fn recv(&mut self) -> Option<FilesIoEvent> {
        self.rx.recv().await
    }

    /// 非阻塞排空当前已到达的其余 `FilesIoEvent`。
    pub(crate) fn try_recv(&mut self) -> Option<FilesIoEvent> {
        self.rx.try_recv().ok()
    }

    /// 应用退出时中止在途任务并优雅关闭池中轻量 SSH 连接。
    pub(crate) async fn shutdown_all(&mut self) {
        if let Some(prev) = self.active_list.take() {
            prev.cancel_and_abort();
        }
        if let Some(prev) = self.active_preview.take() {
            prev.cancel_and_abort();
        }
        if let Some(prev) = self.active_search.take() {
            prev.cancel_and_abort();
        }
        self.remote_pool.shutdown_all().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::files::{FilesPath, FolderStage, PathStyle};
    use crate::app::update;

    #[tokio::test]
    async fn local_streaming_list_loads_temp_dir_and_preview() {
        let base = std::env::temp_dir().join(format!("lx-tui-files-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).expect("mkdir");
        std::fs::write(base.join("hello.rs"), "fn main() {}\n").expect("write");
        std::fs::write(base.join(".hidden"), "secret").expect("write hidden");

        let mut state = AppState::demo();
        let sessions = HashMap::new();
        let mut mgr = FilesBrowserManager::new();

        let style = if cfg!(windows) {
            PathStyle::Windows
        } else {
            PathStyle::Posix
        };
        let target = FilesPath::parse(&base.to_string_lossy(), style).expect("parse path");
        update::files::navigate_to(&mut state, target.clone());
        mgr.pump(&mut state, &sessions);

        while let Some(ev) = mgr.recv().await {
            let done = matches!(ev, FilesIoEvent::Done { .. });
            update::files::apply_io_event(&mut state, ev);
            if done {
                break;
            }
        }

        assert_eq!(
            state.files_panel.stage,
            FolderStage::Loaded { truncated: false }
        );
        let names: Vec<&str> = state
            .files_panel
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert!(names.contains(&"sub"));
        assert!(names.contains(&"hello.rs"));
        assert!(names.contains(&".hidden"));

        // 测试只读预览
        update::files::open_preview(
            &mut state,
            target.join("hello.rs"),
            "hello.rs".to_string(),
            Some(13),
        );
        mgr.pump(&mut state, &sessions);
        if let Some(ev) = mgr.recv().await {
            update::files::apply_io_event(&mut state, ev);
        }
        let preview = state.files_panel.preview.as_ref().expect("preview");
        assert!(matches!(
            preview.content,
            crate::app::files::PreviewContent::Text {
                truncated: false,
                ..
            }
        ));

        let _ = std::fs::remove_dir_all(&base);
    }
}

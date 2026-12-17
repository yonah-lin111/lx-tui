//! 远端文件浏览 SSH 句柄解析与轻量按需连接池。
//!
//! 策略（已确认）：
//! 1. 优先复用当前远端工作区中任意已连接 `PaneSession::Remote` 窗格的 `RemoteExecHandle`（零握手）；
//! 2. 无已连接窗格时，从按 `host_id` 缓存的 `FilesRemotePool` 取存活连接，或后台调用 `connect_ssh` 建立轻量控制连接并保活。

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use tokio::sync::{Mutex, mpsc, watch};

use crate::app::files::{FilesError, FilesIoEvent, FilesPath};
use crate::app::state::AppState;
use crate::config::remote::{RemoteHostConfig, RemoteOs};
use crate::event::remote::PaneSession;
use crate::remote::{
    RemoteAuth, RemoteConnectTarget, RemoteExecHandle, RemoteSshSession, WindowsShellKind,
    connect_ssh,
};
use crate::tiling::PaneId;

/// 已解析的远端执行句柄上下文。
#[derive(Clone)]
pub(crate) struct ResolvedRemoteExec {
    pub handle: Arc<RemoteExecHandle>,
    pub os: Option<RemoteOs>,
    pub windows_shell: Option<WindowsShellKind>,
}

/// 池中缓存的轻量远端 SSH 会话条目。
struct PooledRemoteEntry {
    fingerprint_sig: String,
    session: RemoteSshSession,
}

/// 按 `host_id` 保活的轻量文件浏览 SSH 连接池（跨后台任务共享）。
#[derive(Clone, Default)]
pub(crate) struct FilesRemotePool {
    inner: Arc<Mutex<HashMap<String, PooledRemoteEntry>>>,
    /// 串行化按需建连，避免列表/预览/搜索并发首次访问同一主机时互相覆盖并杀死对方连接。
    connect_lock: Arc<Mutex<()>>,
}

impl FilesRemotePool {
    /// 获取池中已存活且配置未变的连接句柄。
    pub(crate) async fn get_alive(&self, host: &RemoteHostConfig) -> Option<ResolvedRemoteExec> {
        let sig = host_config_signature(host);
        let mut guard = self.inner.lock().await;
        if let Some(entry) = guard.get(&host.id) {
            if entry.fingerprint_sig == sig
                && !entry.session.is_closed()
                && let Some(handle) = entry.session.exec_handle()
            {
                return Some(ResolvedRemoteExec {
                    handle,
                    os: host.os,
                    windows_shell: entry.session.windows_shell(),
                });
            }
            if let Some(mut stale) = guard.remove(&host.id) {
                stale.session.kill();
            }
        }
        None
    }

    /// 若池中无存活连接则按需建立一条轻量 SSH 连接并缓存。
    pub(crate) async fn get_or_connect(
        &self,
        host: &RemoteHostConfig,
    ) -> Result<ResolvedRemoteExec, FilesError> {
        if let Some(existing) = self.get_alive(host).await {
            return Ok(existing);
        }
        let _connect_guard = self.connect_lock.lock().await;
        if let Some(existing) = self.get_alive(host).await {
            return Ok(existing);
        }
        let addr = host
            .parsed_addr()
            .map_err(|e| FilesError::Other(format!("invalid remote address: {e}")))?;
        let target = RemoteConnectTarget {
            addr,
            username: host.username.clone(),
            auth: RemoteAuth::from_host(host),
            expected_fingerprint: host.host_key_fingerprint.clone(),
            os: host.os,
            cols: 80,
            rows: 24,
        };
        let outcome = connect_ssh(target, 0, |_| {})
            .await
            .map_err(|err| FilesError::RemoteDisconnected(err.short_reason()))?;
        let Some(handle) = outcome.session.exec_handle() else {
            return Err(FilesError::RemoteDisconnected(
                "ssh session closed immediately".to_string(),
            ));
        };
        let windows_shell = outcome.session.windows_shell();
        let sig = host_config_signature(host);
        {
            let mut guard = self.inner.lock().await;
            if let Some(mut old) = guard.insert(
                host.id.clone(),
                PooledRemoteEntry {
                    fingerprint_sig: sig,
                    session: outcome.session,
                },
            ) {
                old.session.kill();
            }
        }
        Ok(ResolvedRemoteExec {
            handle,
            os: host.os,
            windows_shell,
        })
    }

    /// 退出应用时释放全部池内连接。
    pub(crate) async fn shutdown_all(&self) {
        let drained: Vec<PooledRemoteEntry> = {
            let mut guard = self.inner.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut entry in drained {
            entry.session.shutdown().await;
        }
    }
}

fn host_config_signature(host: &RemoteHostConfig) -> String {
    let mut hasher = DefaultHasher::new();
    host.ip.hash(&mut hasher);
    host.username.hash(&mut hasher);
    format!("{:?}", host.auth_type).hash(&mut hasher);
    format!("{:?}", host.os).hash(&mut hasher);
    host.host_key_fingerprint.hash(&mut hasher);
    host.password.hash(&mut hasher);
    host.private_key_path.hash(&mut hasher);
    host.passphrase.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// 从当前已有窗格会话中查找匹配 `host_id` 的存活 `RemoteExecHandle`。
pub(crate) fn find_existing_pane_exec(
    state: &AppState,
    sessions: &HashMap<PaneId, PaneSession>,
    host_id: &str,
    os: Option<RemoteOs>,
) -> Option<ResolvedRemoteExec> {
    // 优先检查当前激活工作区窗格，再回退全局任意匹配窗格。
    let active_ws_panes: Vec<PaneId> = state
        .active_workspace()
        .tabs
        .iter()
        .flat_map(|t| t.layout.pane_ids())
        .collect();
    for pane_id in active_ws_panes.into_iter().chain(state.all_pane_ids()) {
        let matches_host = state
            .pane_anywhere(pane_id)
            .and_then(|p| p.remote.as_ref())
            .is_some_and(|r| r.host_id == host_id);
        if !matches_host {
            continue;
        }
        if let Some(PaneSession::Remote(remote_sess)) = sessions.get(&pane_id)
            && let Some(handle) = remote_sess.exec_handle()
        {
            return Some(ResolvedRemoteExec {
                handle,
                os,
                windows_shell: remote_sess.windows_shell(),
            });
        }
    }
    None
}

/// 启动远端目录流式列举后台任务（优先复用 `existing_exec`，否则由 `pool` 按需建连）。
pub(crate) fn spawn_remote_list(
    ticket: u64,
    host: Option<RemoteHostConfig>,
    host_id: String,
    existing_exec: Option<ResolvedRemoteExec>,
    pool: FilesRemotePool,
    dir: Option<FilesPath>,
    cancel: watch::Receiver<bool>,
    tx: mpsc::UnboundedSender<FilesIoEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let resolved = if let Some(exec) = existing_exec {
            exec
        } else {
            let Some(host_cfg) = host else {
                let _ = tx.send(FilesIoEvent::Fail {
                    ticket,
                    error: FilesError::HostUnavailable(host_id),
                });
                return;
            };
            match pool.get_or_connect(&host_cfg).await {
                Ok(exec) => exec,
                Err(error) => {
                    let _ = tx.send(FilesIoEvent::Fail { ticket, error });
                    return;
                }
            }
        };

        if *cancel.borrow() {
            return;
        }

        crate::remote::files::stream_remote_dir(
            ticket,
            &resolved.handle,
            resolved.os,
            resolved.windows_shell,
            dir.as_ref(),
            cancel,
            &tx,
        )
        .await;
    })
}

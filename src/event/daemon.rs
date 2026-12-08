//! 事件循环与本地共享 Daemon 的桥接层：管理后台 SSE 订阅与 Daemon RPC 效应泵送。

use std::path::PathBuf;

use tokio::sync::{mpsc, watch};

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::daemon::{DaemonClient, DaemonClientEvent, spawn_sse_subscriber};
use crate::db::service::Persistence;

use super::AppEvent;

/// TUI 进程持有的 Daemon 连接桥；Drop 时仅停止本客户端 SSE 订阅，绝不停止后台 Daemon。
pub(crate) struct DaemonBridge {
    client: Option<DaemonClient>,
    stop_tx: Option<watch::Sender<bool>>,
}

impl DaemonBridge {
    /// 按持久化服务实际打开的 `db_path` 启动后台 SSE 订阅（无盘测试模式降级为停用）。
    pub fn start(db_path: Option<PathBuf>, sender: mpsc::UnboundedSender<AppEvent>) -> Self {
        let Some(path) = db_path else {
            return Self {
                client: None,
                stop_tx: None,
            };
        };
        let Ok(client) = DaemonClient::new(path) else {
            return Self {
                client: None,
                stop_tx: None,
            };
        };
        let (sub_tx, mut sub_rx) = mpsc::unbounded_channel::<DaemonClientEvent>();
        let (stop_tx, stop_rx) = watch::channel(false);
        let _sse_handle = spawn_sse_subscriber(client.clone(), sub_tx, stop_rx);
        tokio::spawn(async move {
            while let Some(ev) = sub_rx.recv().await {
                if sender.send(AppEvent::Daemon(ev)).is_err() {
                    break;
                }
            }
        });
        Self {
            client: Some(client),
            stop_tx: Some(stop_tx),
        }
    }

    /// 泵送所有归属 Daemon 的效应（收藏切换、实时快照拉取）；返回是否同步修改了状态。
    pub fn pump_effects(
        &self,
        state: &mut AppState,
        persistence: &Persistence,
        sender: &mpsc::UnboundedSender<AppEvent>,
    ) -> bool {
        let mut daemon_effects = Vec::new();
        let mut remaining = Vec::with_capacity(state.effects.len());
        for eff in std::mem::take(&mut state.effects) {
            match eff {
                Effect::ToggleChatSessionFavorite { .. }
                | Effect::RequestDaemonSessionSnapshot { .. } => daemon_effects.push(eff),
                other => remaining.push(other),
            }
        }
        state.effects = remaining;
        if daemon_effects.is_empty() {
            return false;
        }
        let mut changed = false;
        for eff in daemon_effects {
            match eff {
                Effect::ToggleChatSessionFavorite {
                    pane,
                    session_id,
                    target,
                } => {
                    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
                        continue;
                    };
                    if let Some(client) = self.client.clone()
                        && state.daemon.connected
                    {
                        let ws = workspace.clone();
                        let sid = session_id.clone();
                        tokio::spawn(async move {
                            if let Err(err) = client.set_favorite(&ws, &sid, target).await {
                                tracing::warn!(%err, session = %sid, "daemon set_favorite failed");
                            }
                        });
                    } else if let Some(fav) =
                        persistence.set_chat_session_favorite(&workspace, &session_id, target)
                    {
                        // Daemon 尚未就绪或离线测试模式：直接落本地 DB 保持交互即时生效。
                        let _ = fav;
                        changed = true;
                    }
                }
                Effect::RequestDaemonSessionSnapshot { pane, session_id } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        if let Ok(snapshot) = client.session_snapshot(&session_id).await {
                            let _ = tx.send(AppEvent::Daemon(DaemonClientEvent::SessionSnapshot {
                                pane,
                                snapshot: Box::new(snapshot),
                            }));
                        }
                    });
                }
                _ => {}
            }
        }
        changed
    }
}

impl Drop for DaemonBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
        }
    }
}

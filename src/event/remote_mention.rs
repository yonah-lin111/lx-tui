//! 事件层 Remote `@` 异步扫描任务管理与存活 SSH 会话 `exec` 调度。

use std::collections::HashMap;

use tokio::sync::mpsc;

use crate::app::markdown::MentionEntry;
use crate::app::state::AppState;
use crate::app::update;
use crate::config::remote::RemoteOs;
use crate::remote::{RemoteScanError, scan_remote_dir};
use crate::tiling::PaneId;

use super::AppEvent;
use super::remote::PaneSession;

/// 在途远程 `@` 扫描任务管理器：每个 Prompt 至多保留 1 个在途扫描任务，
/// 新请求或退出时立即中止旧任务，杜绝并发堆积与迟到结果。
#[derive(Default)]
pub(crate) struct RemoteMentionScanManager {
    inflight: HashMap<PaneId, (u64, tokio::task::JoinHandle<()>)>,
}

impl RemoteMentionScanManager {
    pub(crate) fn spawn_or_replace(
        &mut self,
        prompt: PaneId,
        generation: u64,
        handle: tokio::task::JoinHandle<()>,
    ) {
        if let Some((_, prev)) = self.inflight.insert(prompt, (generation, handle)) {
            prev.abort();
        }
    }

    pub(crate) fn cancel(&mut self, prompt: PaneId) {
        if let Some((_, handle)) = self.inflight.remove(&prompt) {
            handle.abort();
        }
    }

    pub(crate) fn abort_all(&mut self) {
        for (_, (_, handle)) in self.inflight.drain() {
            handle.abort();
        }
    }
}

impl Drop for RemoteMentionScanManager {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// 定位 `prompt_owner()` 下存活的 SSH 会话并启动受限深度远端目录扫描。
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_remote_mention_scan(
    state: &AppState,
    sessions: &HashMap<PaneId, PaneSession>,
    mgr: &mut RemoteMentionScanManager,
    sender: &mpsc::UnboundedSender<AppEvent>,
    prompt: PaneId,
    generation: u64,
    os: Option<RemoteOs>,
    base_dir: Option<String>,
    mount_prefix: String,
    max_depth: u8,
) {
    let Some(pane_id) = update::resolve_remote_mention_pane(state) else {
        let _ = sender.send(AppEvent::RemoteMentionScanned {
            prompt,
            generation,
            mount_prefix,
            resolved_root: None,
            result: Err("remote terminal disconnected".to_string()),
        });
        return;
    };
    let Some(PaneSession::Remote(session)) = sessions.get(&pane_id) else {
        let _ = sender.send(AppEvent::RemoteMentionScanned {
            prompt,
            generation,
            mount_prefix,
            resolved_root: None,
            result: Err("remote session unavailable".to_string()),
        });
        return;
    };
    let Some(exec_handle) = session.exec_handle() else {
        let _ = sender.send(AppEvent::RemoteMentionScanned {
            prompt,
            generation,
            mount_prefix,
            resolved_root: None,
            result: Err("remote session closed".to_string()),
        });
        return;
    };
    let windows_shell = session.windows_shell();
    let tx = sender.clone();
    let task = tokio::spawn(async move {
        let scan_res = scan_remote_dir(
            &exec_handle,
            os,
            windows_shell,
            base_dir.as_deref(),
            &mount_prefix,
            max_depth,
        )
        .await;
        let (resolved_root, result) = match scan_res {
            Ok(res) => {
                let entries = res
                    .entries
                    .into_iter()
                    .map(|entry| MentionEntry {
                        path: entry.path,
                        is_directory: entry.is_directory,
                    })
                    .collect();
                (Some(res.resolved_root), Ok(entries))
            }
            Err(err) => (None, Err(format_scan_error(err))),
        };
        let _ = tx.send(AppEvent::RemoteMentionScanned {
            prompt,
            generation,
            mount_prefix,
            resolved_root,
            result,
        });
    });
    mgr.spawn_or_replace(prompt, generation, task);
}

fn format_scan_error(err: RemoteScanError) -> String {
    match err {
        RemoteScanError::Timeout => "remote scan timed out".to_string(),
        RemoteScanError::NotFound => "remote directory not found".to_string(),
        RemoteScanError::Disconnected => "remote terminal disconnected".to_string(),
        RemoteScanError::Failed(detail) => detail,
    }
}

#[cfg(test)]
mod tests;

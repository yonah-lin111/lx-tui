//! 本地与远端只读文件预览后台读取任务（严格 64 KiB + 1 字节硬上限）。

use std::path::PathBuf;

use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch};

use crate::app::files::{FILES_PREVIEW_MAX_BYTES, FilesIoEvent, FilesPath, FilesScope};
use crate::config::remote::RemoteHostConfig;

use super::remote::{FilesRemotePool, ResolvedRemoteExec};

/// 启动文件预览后台读取任务。
pub(crate) fn spawn_file_preview(
    ticket: u64,
    scope: FilesScope,
    path: FilesPath,
    host: Option<RemoteHostConfig>,
    existing_exec: Option<ResolvedRemoteExec>,
    pool: FilesRemotePool,
    cancel: watch::Receiver<bool>,
    tx: mpsc::UnboundedSender<FilesIoEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if *cancel.borrow() {
            return;
        }
        match scope {
            FilesScope::Local => {
                let Some(native) = path.as_native_str() else {
                    let _ = tx.send(FilesIoEvent::PreviewFail {
                        ticket,
                        error: "Cannot preview virtual root".to_string(),
                    });
                    return;
                };
                let p = PathBuf::from(&native);
                let size = tokio::fs::metadata(&p).await.ok().map(|m| m.len());
                let mut file = match tokio::fs::File::open(&p).await {
                    Ok(f) => f,
                    Err(err) => {
                        let _ = tx.send(FilesIoEvent::PreviewFail {
                            ticket,
                            error: err.to_string(),
                        });
                        return;
                    }
                };
                let mut buf = vec![0u8; FILES_PREVIEW_MAX_BYTES + 1];
                let mut total = 0usize;
                while total < buf.len() {
                    if *cancel.borrow() {
                        return;
                    }
                    match file.read(&mut buf[total..]).await {
                        Ok(0) => break,
                        Ok(n) => total += n,
                        Err(err) => {
                            let _ = tx.send(FilesIoEvent::PreviewFail {
                                ticket,
                                error: err.to_string(),
                            });
                            return;
                        }
                    }
                }
                buf.truncate(total);
                let _ = tx.send(FilesIoEvent::PreviewReady {
                    ticket,
                    bytes: buf,
                    size,
                });
            }
            FilesScope::Remote { host_id, .. } => {
                let resolved = if let Some(exec) = existing_exec {
                    exec
                } else {
                    let Some(host_cfg) = host else {
                        let _ = tx.send(FilesIoEvent::PreviewFail {
                            ticket,
                            error: format!("Remote host unavailable: {host_id}"),
                        });
                        return;
                    };
                    match pool.get_or_connect(&host_cfg).await {
                        Ok(exec) => exec,
                        Err(err) => {
                            let _ = tx.send(FilesIoEvent::PreviewFail {
                                ticket,
                                error: err.display_message(),
                            });
                            return;
                        }
                    }
                };
                match crate::remote::files::read_remote_file_preview(
                    &resolved.handle,
                    resolved.os,
                    resolved.windows_shell,
                    &path,
                    cancel,
                )
                .await
                {
                    Ok(bytes) => {
                        let _ = tx.send(FilesIoEvent::PreviewReady {
                            ticket,
                            bytes,
                            size: None,
                        });
                    }
                    Err(error) => {
                        let _ = tx.send(FilesIoEvent::PreviewFail { ticket, error });
                    }
                }
            }
        }
    })
}

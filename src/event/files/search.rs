//! 跨目录路径直达与有界子目录递归搜索后台执行器（本地 + 远端）。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use tokio::sync::{mpsc, watch};

use crate::app::files::{
    FILES_SEARCH_MAX_ENTRIES, FileEntryKind, FilesIoEvent, FilesPath, FilesScope,
    FilesSearchRequest, FilesSearchRequestMode, PathStyle, SearchHit,
};
use crate::config::remote::RemoteHostConfig;

use super::remote::{FilesRemotePool, ResolvedRemoteExec};

const SEARCH_CHUNK_SIZE: usize = 200;
const SEARCH_FLUSH_INTERVAL: Duration = Duration::from_millis(40);
const LOCAL_SEARCH_TIMEOUT: Duration = Duration::from_secs(3);

/// 启动跨目录搜索（路径直达或有界递归）。
pub(crate) fn spawn_search(
    req: FilesSearchRequest,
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
        match req.scope {
            FilesScope::Local => {
                run_local_search(req.ticket, req.mode, req.include_hidden, cancel, tx).await;
            }
            FilesScope::Remote { host_id, .. } => {
                let resolved = if let Some(exec) = existing_exec {
                    exec
                } else {
                    let Some(host_cfg) = host else {
                        let _ = tx.send(FilesIoEvent::SearchFail {
                            ticket: req.ticket,
                            error: format!("Remote host unavailable: {host_id}"),
                        });
                        return;
                    };
                    match pool.get_or_connect(&host_cfg).await {
                        Ok(exec) => exec,
                        Err(err) => {
                            let _ = tx.send(FilesIoEvent::SearchFail {
                                ticket: req.ticket,
                                error: err.display_message(),
                            });
                            return;
                        }
                    }
                };
                if *cancel.borrow() {
                    return;
                }
                match req.mode {
                    FilesSearchRequestMode::PathBrowse {
                        raw_dir,
                        resolved_dir,
                    } => {
                        let raw_opt = resolved_dir
                            .as_ref()
                            .and_then(FilesPath::as_native_str)
                            .unwrap_or(raw_dir);
                        crate::remote::files::stream_remote_path_search(
                            req.ticket,
                            &resolved.handle,
                            resolved.os,
                            resolved.windows_shell,
                            &raw_opt,
                            cancel,
                            &tx,
                        )
                        .await;
                    }
                    FilesSearchRequestMode::Recursive { root, max_depth } => {
                        crate::remote::files::stream_remote_recursive_search(
                            req.ticket,
                            &resolved.handle,
                            resolved.os,
                            resolved.windows_shell,
                            &root,
                            max_depth,
                            req.include_hidden,
                            cancel,
                            &tx,
                        )
                        .await;
                    }
                }
            }
        }
    })
}

async fn run_local_search(
    ticket: u64,
    mode: FilesSearchRequestMode,
    include_hidden: bool,
    cancel: watch::Receiver<bool>,
    tx: mpsc::UnboundedSender<FilesIoEvent>,
) {
    let style = if cfg!(windows) {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    };

    match mode {
        FilesSearchRequestMode::PathBrowse {
            raw_dir,
            resolved_dir,
        } => {
            let target = if let Some(d) = resolved_dir {
                d
            } else if let Some(Ok(expanded)) = crate::platform::expand_tilde_path(&raw_dir) {
                match FilesPath::parse(&expanded.to_string_lossy(), style) {
                    Some(p) => p,
                    None => {
                        let _ = tx.send(FilesIoEvent::SearchFail {
                            ticket,
                            error: format!("Invalid path: {raw_dir}"),
                        });
                        return;
                    }
                }
            } else {
                let _ = tx.send(FilesIoEvent::SearchFail {
                    ticket,
                    error: format!("Invalid path: {raw_dir}"),
                });
                return;
            };

            let Some(native) = target.as_native_str() else {
                let _ = tx.send(FilesIoEvent::SearchDone {
                    ticket,
                    resolved_dir: Some(target),
                    truncated: false,
                });
                return;
            };

            let mut rd = match tokio::fs::read_dir(&native).await {
                Ok(r) => r,
                Err(err) => {
                    let _ = tx.send(FilesIoEvent::SearchFail {
                        ticket,
                        error: err.to_string(),
                    });
                    return;
                }
            };
            let mut batch = Vec::with_capacity(SEARCH_CHUNK_SIZE);
            let mut count = 0usize;
            let mut truncated = false;
            let mut last_flush = Instant::now();
            let deadline = Instant::now() + LOCAL_SEARCH_TIMEOUT;
            while let Ok(Some(dent)) = rd.next_entry().await {
                if *cancel.borrow() {
                    return;
                }
                if Instant::now() >= deadline {
                    truncated = true;
                    break;
                }
                if count >= FILES_SEARCH_MAX_ENTRIES {
                    truncated = true;
                    break;
                }
                let name = dent.file_name().to_string_lossy().into_owned();
                let is_hidden = name.starts_with('.');
                let ft = dent.file_type().await.ok();
                let is_link = ft.as_ref().is_some_and(std::fs::FileType::is_symlink);
                let is_dir = if is_link {
                    tokio::fs::metadata(dent.path())
                        .await
                        .ok()
                        .is_some_and(|m| m.is_dir())
                } else {
                    ft.as_ref().is_some_and(std::fs::FileType::is_dir)
                };
                let kind = match (is_link, is_dir) {
                    (true, true) => FileEntryKind::SymlinkDir,
                    (true, false) => FileEntryKind::SymlinkFile,
                    (false, true) => FileEntryKind::Directory,
                    (false, false) => FileEntryKind::File,
                };
                let size = if is_dir {
                    None
                } else {
                    dent.metadata().await.ok().map(|m| m.len())
                };
                batch.push(SearchHit {
                    rel_path: name.clone(),
                    full_path: target.join(&name),
                    name,
                    kind,
                    size,
                    is_hidden,
                });
                count += 1;
                if batch.len() >= SEARCH_CHUNK_SIZE || last_flush.elapsed() >= SEARCH_FLUSH_INTERVAL
                {
                    let _ = tx.send(FilesIoEvent::SearchPart {
                        ticket,
                        hits: std::mem::take(&mut batch),
                    });
                    last_flush = Instant::now();
                }
            }
            if !batch.is_empty() {
                let _ = tx.send(FilesIoEvent::SearchPart {
                    ticket,
                    hits: batch,
                });
            }
            let _ = tx.send(FilesIoEvent::SearchDone {
                ticket,
                resolved_dir: Some(target),
                truncated,
            });
        }
        FilesSearchRequestMode::Recursive { root, max_depth } => {
            let Some(native) = root.as_native_str() else {
                let _ = tx.send(FilesIoEvent::SearchDone {
                    ticket,
                    resolved_dir: Some(root),
                    truncated: false,
                });
                return;
            };
            let root_buf = PathBuf::from(&native);
            if !tokio::fs::metadata(&root_buf)
                .await
                .is_ok_and(|meta| meta.is_dir())
            {
                let _ = tx.send(FilesIoEvent::SearchFail {
                    ticket,
                    error: format!("Path not found: {}", root.display()),
                });
                return;
            }
            let root_clone = root.clone();
            let tx_clone = tx.clone();
            let cancel_clone = cancel.clone();
            let walk_res = tokio::task::spawn_blocking(move || {
                let mut builder = WalkBuilder::new(&root_buf);
                builder
                    .hidden(!include_hidden)
                    .ignore(false)
                    .git_ignore(false)
                    .git_global(false)
                    .git_exclude(false)
                    .parents(false)
                    .follow_links(false)
                    .max_depth(Some(usize::from(max_depth.max(1))));

                let mut batch = Vec::with_capacity(SEARCH_CHUNK_SIZE);
                let mut count = 0usize;
                let mut truncated = false;
                let mut last_flush = Instant::now();
                let deadline = Instant::now() + LOCAL_SEARCH_TIMEOUT;

                for entry_res in builder.build() {
                    if *cancel_clone.borrow() {
                        return (false, true);
                    }
                    if Instant::now() >= deadline {
                        truncated = true;
                        break;
                    }
                    let Ok(ent) = entry_res else {
                        continue;
                    };
                    if ent.depth() == 0 {
                        continue;
                    }
                    if count >= FILES_SEARCH_MAX_ENTRIES {
                        truncated = true;
                        break;
                    }
                    let rel = match ent.path().strip_prefix(&root_buf) {
                        Ok(r) => r.to_string_lossy().replace('\\', "/"),
                        Err(_) => continue,
                    };
                    if rel.is_empty() {
                        continue;
                    }
                    let name = ent.file_name().to_string_lossy().into_owned();
                    let is_hidden = rel.split('/').any(|seg| seg.starts_with('.'));
                    let ft = ent.file_type();
                    let is_link = ft.as_ref().is_some_and(std::fs::FileType::is_symlink);
                    let is_dir = if is_link {
                        std::fs::metadata(ent.path()).is_ok_and(|m| m.is_dir())
                    } else {
                        ft.as_ref().is_some_and(std::fs::FileType::is_dir)
                    };
                    let kind = match (is_link, is_dir) {
                        (true, true) => FileEntryKind::SymlinkDir,
                        (true, false) => FileEntryKind::SymlinkFile,
                        (false, true) => FileEntryKind::Directory,
                        (false, false) => FileEntryKind::File,
                    };
                    let size = if is_dir {
                        None
                    } else {
                        ent.metadata().ok().map(|m| m.len())
                    };
                    let full_path = FilesPath::parse(&ent.path().to_string_lossy(), style)
                        .unwrap_or_else(|| root_clone.join(&rel));
                    batch.push(SearchHit {
                        rel_path: rel,
                        full_path,
                        name,
                        kind,
                        size,
                        is_hidden,
                    });
                    count += 1;
                    if batch.len() >= SEARCH_CHUNK_SIZE
                        || last_flush.elapsed() >= SEARCH_FLUSH_INTERVAL
                    {
                        if tx_clone
                            .send(FilesIoEvent::SearchPart {
                                ticket,
                                hits: std::mem::take(&mut batch),
                            })
                            .is_err()
                        {
                            return (false, true);
                        }
                        last_flush = Instant::now();
                    }
                }
                if !batch.is_empty() {
                    let _ = tx_clone.send(FilesIoEvent::SearchPart {
                        ticket,
                        hits: batch,
                    });
                }
                (truncated, false)
            })
            .await;

            match walk_res {
                Ok((truncated, false)) => {
                    let _ = tx.send(FilesIoEvent::SearchDone {
                        ticket,
                        resolved_dir: Some(root),
                        truncated,
                    });
                }
                Ok((_, true)) => {}
                Err(err) => {
                    let _ = tx.send(FilesIoEvent::SearchFail {
                        ticket,
                        error: err.to_string(),
                    });
                }
            }
        }
    }
}

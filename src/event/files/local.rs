//! 本机磁盘目录流式分批读取（Yazi 风格：`tokio::fs::read_dir` + 500 条/批 + 10,000 硬上限 + 即时取消）。

use std::path::PathBuf;
use std::time::{Duration, Instant, UNIX_EPOCH};

use tokio::sync::{mpsc, watch};

use crate::app::files::{
    FILES_CHUNK_SIZE, FILES_MAX_DIR_ENTRIES, FileEntry, FileEntryKind, FilesError, FilesIoEvent,
    FilesPath, PathStyle,
};

const STREAM_FLUSH_INTERVAL: Duration = Duration::from_millis(40);

async fn wait_cancelled(cancel: &mut watch::Receiver<bool>) {
    if *cancel.borrow() {
        return;
    }
    while cancel.changed().await.is_ok() {
        if *cancel.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

fn default_local_dir() -> FilesPath {
    let style = if cfg!(windows) {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    };
    if let Some(home) = crate::platform::home_dir()
        && let Some(parsed) = FilesPath::parse(&home.to_string_lossy(), style)
    {
        return parsed;
    }
    if let Ok(cwd) = std::env::current_dir()
        && let Some(parsed) = FilesPath::parse(&cwd.to_string_lossy(), style)
    {
        return parsed;
    }
    if cfg!(windows) {
        FilesPath::WindowsDrives
    } else {
        FilesPath::Posix("/".to_string())
    }
}

/// 启动本机目录流式读取后台任务。
pub(crate) fn spawn_local_list(
    ticket: u64,
    dir: Option<FilesPath>,
    mut cancel: watch::Receiver<bool>,
    tx: mpsc::UnboundedSender<FilesIoEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let target = dir.unwrap_or_else(default_local_dir);
        if target.is_windows_drives() {
            let entries: Vec<FileEntry> = crate::platform::list_local_drives()
                .into_iter()
                .map(|name| FileEntry {
                    name,
                    kind: FileEntryKind::Drive,
                    size: None,
                    modified_secs: None,
                    is_hidden: false,
                    is_dummy: false,
                })
                .collect();
            let _ = tx.send(FilesIoEvent::Resolved {
                ticket,
                dir: FilesPath::WindowsDrives,
            });
            if !entries.is_empty() {
                let _ = tx.send(FilesIoEvent::Part { ticket, entries });
            }
            let _ = tx.send(FilesIoEvent::Done {
                ticket,
                resolved_dir: FilesPath::WindowsDrives,
                truncated: false,
            });
            return;
        }

        let Some(native) = target.as_native_str() else {
            let _ = tx.send(FilesIoEvent::Fail {
                ticket,
                error: FilesError::NotFound(target.display()),
            });
            return;
        };
        let path_buf = PathBuf::from(&native);
        let mut rd = match tokio::fs::read_dir(&path_buf).await {
            Ok(rd) => rd,
            Err(err) => {
                let mapped = match err.kind() {
                    std::io::ErrorKind::NotFound => FilesError::NotFound(target.display()),
                    std::io::ErrorKind::PermissionDenied => {
                        FilesError::PermissionDenied(target.display())
                    }
                    _ => FilesError::Other(err.to_string()),
                };
                let _ = tx.send(FilesIoEvent::Fail {
                    ticket,
                    error: mapped,
                });
                return;
            }
        };

        let _ = tx.send(FilesIoEvent::Resolved {
            ticket,
            dir: target.clone(),
        });

        let mut batch: Vec<FileEntry> = Vec::with_capacity(FILES_CHUNK_SIZE);
        let mut total_emitted = 0usize;
        let mut truncated = false;
        let mut last_flush = Instant::now();

        loop {
            let next = tokio::select! {
                biased;
                _ = wait_cancelled(&mut cancel) => return,
                res = rd.next_entry() => res,
            };
            let entry = match next {
                Ok(Some(ent)) => ent,
                Ok(None) => break,
                Err(_) => continue,
            };
            if total_emitted >= FILES_MAX_DIR_ENTRIES {
                truncated = true;
                break;
            }
            let file_entry = read_local_entry(entry).await;
            batch.push(file_entry);
            total_emitted += 1;

            if batch.len() >= FILES_CHUNK_SIZE || last_flush.elapsed() >= STREAM_FLUSH_INTERVAL {
                let entries = std::mem::take(&mut batch);
                if tx.send(FilesIoEvent::Part { ticket, entries }).is_err() {
                    return;
                }
                last_flush = Instant::now();
            }
        }

        if !batch.is_empty()
            && tx
                .send(FilesIoEvent::Part {
                    ticket,
                    entries: batch,
                })
                .is_err()
        {
            return;
        }
        let _ = tx.send(FilesIoEvent::Done {
            ticket,
            resolved_dir: target,
            truncated,
        });
    })
}

async fn read_local_entry(dent: tokio::fs::DirEntry) -> FileEntry {
    let name = dent.file_name().to_string_lossy().into_owned();
    let mut is_hidden = name.starts_with('.');
    let ft = dent.file_type().await.ok();
    let is_symlink = ft.as_ref().is_some_and(std::fs::FileType::is_symlink);

    let (kind, size, modified_secs, is_dummy) = if is_symlink {
        let target_meta = tokio::fs::metadata(dent.path()).await.ok();
        if let Some(meta) = target_meta.as_ref() {
            is_hidden |= crate::platform::metadata_is_hidden(meta);
        }
        let is_dir = target_meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
        let kind = if is_dir {
            FileEntryKind::SymlinkDir
        } else {
            FileEntryKind::SymlinkFile
        };
        let (size, modified_secs) = match target_meta {
            Some(m) => (
                (!is_dir).then_some(m.len()),
                m.modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64),
            ),
            None => (None, None),
        };
        (kind, size, modified_secs, false)
    } else if let Some(ft) = ft {
        let is_dir = ft.is_dir();
        let kind = if is_dir {
            FileEntryKind::Directory
        } else {
            FileEntryKind::File
        };
        match dent.metadata().await {
            Ok(meta) => {
                is_hidden |= crate::platform::metadata_is_hidden(&meta);
                let size = (!is_dir).then_some(meta.len());
                let modified_secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                (kind, size, modified_secs, false)
            }
            Err(_) => (kind, None, None, true),
        }
    } else {
        (FileEntryKind::File, None, None, true)
    };

    FileEntry {
        name,
        kind,
        size,
        modified_secs,
        is_hidden,
        is_dummy,
    }
}

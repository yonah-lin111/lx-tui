//! 跨进程 advisory 锁：路径写锁与 session 执行权。
//!
//! 锁文件按稳定算法命名（路径/会话字符串的 FNV-1a 哈希），不使用带随机种子的
//! `HashMap` 哈希；锁的是**独立 sidecar 文件**，不是会被原子替换的目标 inode。
//! 碰撞只会造成额外串行，绝不会把两个目标当成同一个恢复对象。

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 路径锁等待上限：超过即放弃（调用方按冲突处理，不无限挂住事件循环）。
const PATH_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
/// 轮询间隔。
const POLL: Duration = Duration::from_millis(5);

/// 一把 held 的跨进程锁；关闭文件即释放（Drop）。
#[derive(Debug)]
pub struct FileGuard {
    file: File,
}

impl Drop for FileGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// 按稳定顺序取得一组路径锁；`Ok(None)` 表示超时。
#[derive(Debug)]
pub struct PathGuards {
    _guards: Vec<FileGuard>,
}

/// 取得路径锁组（按 canonical key 排序去重后逐个阻塞至超时）。
pub fn lock_paths(paths: &[PathBuf]) -> io::Result<Option<PathGuards>> {
    let mut keys: Vec<String> = paths.iter().map(|path| path_key(path)).collect();
    keys.sort();
    keys.dedup();
    let root = lock_root()?.join("paths");
    std::fs::create_dir_all(&root)?;
    let mut guards = Vec::with_capacity(keys.len());
    for key in keys {
        match lock_file(&root, &key, PATH_LOCK_TIMEOUT)? {
            Some(guard) => guards.push(guard),
            None => return Ok(None),
        }
    }
    Ok(Some(PathGuards { _guards: guards }))
}

/// 非阻塞取得某会话的跨进程执行权；拿不到返回 None。
///
/// 新轮次、撤销与删除共用同一把锁；锁文件放在 `locks/sessions/`。
pub fn try_lock_session(session_id: &str) -> io::Result<Option<FileGuard>> {
    try_lock_named("sessions", session_id)
}

/// 非阻塞取得某会话的手动 compact 跨进程屏障；拿不到返回 None。
///
/// 与普通会话执行权分门存放于 `locks/compact/`，用于阻止其他进程在主压缩期间插队写入
/// 模型切换、权限切换、后台汇报或新轮次，同时不误挡本进程合法的正常轮内短写。
pub fn try_lock_compact(session_id: &str) -> io::Result<Option<FileGuard>> {
    try_lock_named("compact", session_id)
}

/// 尝试在指定路径上非阻塞取得文件锁；已由其他进程持有时返回 `Ok(None)`。
pub fn try_lock_at_path(path: &Path) -> io::Result<Option<FileGuard>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(FileGuard { file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// 尝试取得普通命名锁（测试与内部复用）。
pub fn try_lock_named(group: &str, name: &str) -> io::Result<Option<FileGuard>> {
    let root = lock_root()?.join(group);
    std::fs::create_dir_all(&root)?;
    lock_file(&root, name, Duration::ZERO)
}

/// 锁根目录：与进程真实生效数据库对齐，确保宿主、嵌套 `lx` 与 CLI 落在同一锁目录。
pub fn lock_root() -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(home) = super::test_home_override() {
        return Ok(home.join(".lx-t-dev").join("locks"));
    }
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory unavailable"))?;
    let effective_db = crate::db::active_or_default_db_path().ok();
    Ok(lock_root_for_db(
        &home,
        crate::platform::dev_environment(),
        effective_db.as_deref(),
    ))
}

/// 根据目标数据库路径映射锁根目录：
/// - 标准默认主 dev 库 (`~/.lx-t-dev/db/lx.db`) → `~/.lx-t-dev/locks`
/// - 标准默认主 prod 库 (`~/.lx-t/db/lx.db`) → `~/.lx-t/locks`
/// - worktree 隔离库或显式 `LX_TUI_DB_PATH` → 按规范化路径哈希到 `~/.lx-t/locks/db-<hash>`，
///   保证不同 `LX_TUI_ENV`、宿主与嵌套进程打开同一库文件时始终使用同一个锁目录。
fn lock_root_for_db(home: &Path, is_dev: bool, db: Option<&Path>) -> PathBuf {
    let standard_dev = home.join(".lx-t-dev").join("db").join("lx.db");
    let standard_prod = home.join(".lx-t").join("db").join("lx.db");
    if let Some(db_path) = db {
        if db_path == standard_dev {
            return home.join(".lx-t-dev").join("locks");
        }
        if db_path == standard_prod {
            return home.join(".lx-t").join("locks");
        }
        return db_scoped_lock_root(home, db_path);
    }
    let root = if is_dev { ".lx-t-dev" } else { ".lx-t" };
    home.join(root).join("locks")
}

fn db_scoped_lock_root(home: &Path, db: &Path) -> PathBuf {
    let key = super::path_key(db);
    home.join(".lx-t")
        .join("locks")
        .join(format!("db-{:016x}", hash(key.as_bytes())))
}

/// 稳定路径键：优先 canonicalize；失败时用父目录规范化结果拼文件名。
pub fn path_key(path: &Path) -> String {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return super::path_key(&canonical);
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canonical) = std::fs::canonicalize(parent)
    {
        return super::path_key(&canonical.join(name));
    }
    super::path_key(path)
}

/// 打开并尝试锁定一个 sidecar；`timeout` 内重试。
fn lock_file(root: &Path, name: &str, timeout: Duration) -> io::Result<Option<FileGuard>> {
    let path = root.join(format!("{:016x}.lock", hash(name.as_bytes())));
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(FileGuard { file })),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(POLL);
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

/// FNV-1a 64 位：跨进程稳定，不依赖随机状态。
fn hash(bytes: &[u8]) -> u64 {
    let mut value: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0000_0100_0000_01b3);
    }
    value
}

#[cfg(test)]
mod tests;

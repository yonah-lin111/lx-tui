//! 数据库路径解析、开发期 linked worktree 隔离与嵌套窗格同源宿主数据库继承。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{DbError, Result};

/// 进程级最近一次通过 `open_default` 成功打开的数据库路径缓存（仅非测试模式用于 `lock_root` 对齐，
/// 避免高频文件锁重复调用 `git`）。
static ACTIVE_DB_PATH: OnceLock<PathBuf> = OnceLock::new();

/// 记录进程级默认数据库路径（仅供非测试环境文件锁作用域对齐）。
pub(super) fn record_active_db_path(path: &Path) {
    #[cfg(not(test))]
    let _ = ACTIVE_DB_PATH.set(path.to_path_buf());
    #[cfg(test)]
    let _ = path;
}

/// 数据库目录：生产 `~/.lx-t/db`，开发 `~/.lx-t-dev/db`。
pub fn database_dir(is_dev: bool) -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(home) = crate::platform::test_home_override() {
        let root = if is_dev { ".lx-t-dev" } else { ".lx-t" };
        return Ok(home.join(root).join("db"));
    }
    let home = crate::platform::home_dir().ok_or(DbError::HomeMissing)?;
    let root = if is_dev { ".lx-t-dev" } else { ".lx-t" };
    Ok(home.join(root).join("db"))
}

/// 数据库文件路径：`database_dir` 下的 `lx.db`。
///
/// 开发环境在 linked worktree 内按 worktree 再分一层（`worktrees/<名字>-<哈希>/lx.db`）：
/// 不同分支的构建可能各自推进 `SCHEMA_VERSION`，共用同一文件会让先启动的一方把库迁到
/// 新版本，其余 checkout 打开时被判为 `UnsupportedSchema` 而失去持久化。隔离根由入口
/// 传入，持久层不依赖 git；生产环境忽略该参数。
pub fn database_path(is_dev: bool, linked_worktree: Option<&Path>) -> Result<PathBuf> {
    let dir = database_dir(is_dev)?;
    if is_dev && let Some(scope) = linked_worktree.and_then(worktree_scope_for) {
        return Ok(dir.join("worktrees").join(scope).join("lx.db"));
    }
    Ok(dir.join("lx.db"))
}

/// 嵌套窗格继承的宿主数据库路径：
/// 1. `LX_TUI_PANE` 必须处于激活态（非空且非 `"0"`）；
/// 2. 未显式覆写 `LX_TUI_ENV` / `LX_ENV`（显式环境切换优先于宿主继承）；
/// 3. 若宿主注入了 `LX_TUI_HOST_MANIFEST_DIR`，必须与当前二进制编译来源 `CARGO_MANIFEST_DIR` 一致，
///    防止在窗格内通过 `LX_TUI_REBUILD=1` 或 `cargo run` 启动其他 worktree 二进制时反向污染宿主库。
pub(crate) fn inherited_host_db_path() -> Option<PathBuf> {
    let nested = std::env::var_os(crate::pty::LX_TUI_PANE_ENV)
        .is_some_and(|val| !val.is_empty() && val != "0");
    let explicit_env = std::env::var_os("LX_TUI_ENV").or_else(|| std::env::var_os("LX_ENV"));
    let host_manifest = std::env::var_os(crate::pty::LX_TUI_HOST_MANIFEST_ENV);
    let host_db = std::env::var_os(crate::pty::LX_TUI_HOST_DB_ENV);
    inherited_host_db_path_with(
        nested,
        explicit_env.as_deref(),
        host_manifest.as_deref(),
        OsStr::new(env!("CARGO_MANIFEST_DIR")),
        host_db.as_deref(),
    )
}

pub(crate) fn inherited_host_db_path_with(
    nested_pane: bool,
    explicit_env: Option<&OsStr>,
    host_manifest: Option<&OsStr>,
    current_manifest: &OsStr,
    host_db: Option<&OsStr>,
) -> Option<PathBuf> {
    if !nested_pane {
        return None;
    }
    if explicit_env.is_some_and(|val| !val.is_empty()) {
        return None;
    }
    if let Some(manifest) = host_manifest.filter(|val| !val.is_empty())
        && manifest != current_manifest
    {
        return None;
    }
    host_db.filter(|path| !path.is_empty()).map(PathBuf::from)
}

/// 默认数据库路径优先级：
/// 1. `#[cfg(test)]` 测试覆盖 (`test_db_override`)
/// 2. 显式 `LX_TUI_DB_PATH`
/// 3. 嵌套窗格同源继承的 `LX_TUI_HOST_DB`（`inherited_host_db_path`）
/// 4. 环境 + linked worktree 推导（`database_path`）
pub fn default_db_path(linked_worktree: Option<&Path>) -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(overridden) = crate::platform::test_db_override() {
        return Ok(overridden);
    }
    let explicit = std::env::var_os("LX_TUI_DB_PATH");
    let nested = std::env::var_os(crate::pty::LX_TUI_PANE_ENV)
        .is_some_and(|val| !val.is_empty() && val != "0");
    let explicit_env = std::env::var_os("LX_TUI_ENV").or_else(|| std::env::var_os("LX_ENV"));
    let host_manifest = std::env::var_os(crate::pty::LX_TUI_HOST_MANIFEST_ENV);
    let host_db = std::env::var_os(crate::pty::LX_TUI_HOST_DB_ENV);
    default_db_path_with(
        explicit.as_deref(),
        nested,
        explicit_env.as_deref(),
        host_manifest.as_deref(),
        OsStr::new(env!("CARGO_MANIFEST_DIR")),
        host_db.as_deref(),
        is_dev_environment(),
        linked_worktree,
    )
}

/// 解析当前进程锁根目录应绑定的有效数据库路径（不重复执行 git 探测已打开路径）。
pub fn active_or_default_db_path() -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(overridden) = crate::platform::test_db_override() {
        return Ok(overridden);
    }
    if let Some(overridden) = std::env::var_os("LX_TUI_DB_PATH").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(overridden));
    }
    if let Some(host_db) = inherited_host_db_path() {
        return Ok(host_db);
    }
    if let Some(active) = ACTIVE_DB_PATH.get() {
        return Ok(active.clone());
    }
    let linked_worktree = is_dev_environment()
        .then(|| crate::git::dev_database_worktree(Path::new(".")))
        .flatten();
    database_path(is_dev_environment(), linked_worktree.as_deref())
}

/// 纯环境变量注入版默认路径解析（便于单元测试覆盖优先级，不污染全局环境）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn default_db_path_with(
    explicit_db: Option<&OsStr>,
    nested_pane: bool,
    explicit_env: Option<&OsStr>,
    host_manifest: Option<&OsStr>,
    current_manifest: &OsStr,
    host_db: Option<&OsStr>,
    is_dev: bool,
    linked_worktree: Option<&Path>,
) -> Result<PathBuf> {
    if let Some(overridden) = explicit_db.filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(overridden));
    }
    if let Some(inherited) = inherited_host_db_path_with(
        nested_pane,
        explicit_env,
        host_manifest,
        current_manifest,
        host_db,
    ) {
        return Ok(inherited);
    }
    database_path(is_dev, linked_worktree)
}

/// 作用域目录名：与项目级 MCP / skill 目录共用同一实现。
pub(super) fn worktree_scope_for(root: &Path) -> Option<String> {
    crate::platform::path_text::scope_dir_name(root)
}

/// 环境判定：`LX_TUI_ENV` / `LX_ENV` 约定值优先，缺省回退 debug 门控。
pub fn is_dev_environment() -> bool {
    let explicit = std::env::var("LX_TUI_ENV")
        .or_else(|_| std::env::var("LX_ENV"))
        .ok();
    dev_environment(explicit.as_deref())
}

/// 纯环境判定：`dev` / `development` / `local` 视为开发；None 回退编译门控。
pub(super) fn dev_environment(explicit: Option<&str>) -> bool {
    match explicit {
        Some(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "dev" | "development" | "local"
        ),
        None => cfg!(debug_assertions),
    }
}

#[cfg(test)]
mod tests;

//! 数据库路径、环境门控与宿主继承优先级单元测试。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::*;

#[test]
fn dev_environment_detection_prioritizes_explicit_value() {
    assert!(dev_environment(Some("dev")));
    assert!(dev_environment(Some("DEV")));
    assert!(dev_environment(Some(" development ")));
    assert!(dev_environment(Some("local")));
    assert!(!dev_environment(Some("prod")));
    assert!(!dev_environment(Some("")));
    assert_eq!(dev_environment(None), cfg!(debug_assertions));
}

#[test]
fn database_dir_follows_environment_flag() {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(home) = home else {
        return;
    };
    let dev = database_dir(true).expect("dev dir");
    let prod = database_dir(false).expect("prod dir");
    assert_eq!(dev, home.join(".lx-t-dev").join("db"));
    assert_eq!(prod, home.join(".lx-t").join("db"));
    assert_eq!(
        database_path(false, None).expect("prod path"),
        prod.join("lx.db")
    );
    assert_eq!(
        database_path(true, None).expect("dev path"),
        dev.join("lx.db")
    );

    // 开发环境 linked worktree 使用独立文件；生产忽略 worktree 根。
    let worktree = Path::new("/repo/.worktrees/lx-rewind");
    let scoped = database_path(true, Some(worktree)).expect("scoped dev path");
    assert!(scoped.starts_with(dev.join("worktrees")));
    assert_eq!(
        scoped.file_name().and_then(|name| name.to_str()),
        Some("lx.db")
    );
    assert_eq!(
        database_path(false, Some(worktree)).expect("prod path"),
        prod.join("lx.db")
    );
}

#[test]
fn default_db_path_precedence_guards_cross_worktree_and_explicit_env() {
    let explicit = OsStr::new("/tmp/explicit/lx.db");
    let host_db = OsStr::new("/tmp/host/lx.db");
    let host_manifest = OsStr::new("/repo");
    let other_manifest = OsStr::new("/repo/.worktrees/feat-x");
    let wt = Path::new("/repo/.worktrees/feat-x");

    // 1. 显式 LX_TUI_DB_PATH 始终高于 LX_TUI_HOST_DB
    assert_eq!(
        default_db_path_with(
            Some(explicit),
            true,
            None,
            Some(host_manifest),
            host_manifest,
            Some(host_db),
            true,
            Some(wt),
        )
        .expect("explicit wins"),
        PathBuf::from(explicit)
    );
    // 2. 同源嵌套窗格无显式覆盖时继承宿主数据库
    assert_eq!(
        default_db_path_with(
            None,
            true,
            None,
            Some(host_manifest),
            host_manifest,
            Some(host_db),
            true,
            None,
        )
        .expect("same-origin host db inherited"),
        PathBuf::from(host_db)
    );
    // 3. 不同 worktree 编译来源的二进制（如窗格内 cargo run / LX_TUI_REBUILD=1）禁止继承宿主库
    let isolated = default_db_path_with(
        None,
        true,
        None,
        Some(host_manifest),
        other_manifest,
        Some(host_db),
        true,
        Some(wt),
    )
    .expect("cross-worktree isolated");
    assert_ne!(isolated, PathBuf::from(host_db));
    assert_eq!(isolated, database_path(true, Some(wt)).expect("wt path"));

    // 4. 显式设置 LX_TUI_ENV 时不继承宿主数据库
    let env_override = default_db_path_with(
        None,
        true,
        Some(OsStr::new("prod")),
        Some(host_manifest),
        host_manifest,
        Some(host_db),
        false,
        None,
    )
    .expect("explicit env bypasses host db");
    assert_ne!(env_override, PathBuf::from(host_db));
    assert_eq!(env_override, database_path(false, None).expect("prod path"));

    // 5. 非嵌套窗格时忽略 LX_TUI_HOST_DB
    let non_nested = default_db_path_with(
        None,
        false,
        None,
        Some(host_manifest),
        host_manifest,
        Some(host_db),
        true,
        None,
    )
    .expect("non nested path");
    assert_ne!(non_nested, PathBuf::from(host_db));
    assert_eq!(non_nested, database_path(true, None).expect("dev path"));
}

#[test]
fn worktree_scope_is_readable_and_path_specific() {
    let root = Path::new("/repo/.worktrees/lx-rewind");
    let scope = worktree_scope_for(root).expect("scope");
    assert!(scope.starts_with("lx-rewind-"));
    assert_eq!(scope, worktree_scope_for(root).expect("stable"));
    assert_ne!(
        worktree_scope_for(Path::new("/other/.worktrees/lx-rewind")).expect("other"),
        scope,
        "同名 worktree 目录不能共用作用域"
    );
}

#[test]
fn worktree_scope_sanitizes_directory_names() {
    assert_eq!(
        crate::platform::path_text::scope_name("feature/x y"),
        "feature-x-y"
    );
    assert_eq!(crate::platform::path_text::scope_name(".."), "worktree");
    assert!(crate::platform::path_text::scope_name("lx-rewind").starts_with("lx-rewind"));
}

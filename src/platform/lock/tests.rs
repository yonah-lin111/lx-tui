//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn hash_is_stable_and_distinguishes_paths() {
    assert_eq!(hash(b"/tmp/a"), hash(b"/tmp/a"));
    assert_ne!(hash(b"/tmp/a"), hash(b"/tmp/b"));
}

#[test]
fn same_path_blocks_second_lock_until_released() {
    let first = try_lock_named("tests-lock", "same")
        .expect("lock")
        .expect("free");
    let second = try_lock_named("tests-lock", "same").expect("lock");
    assert!(second.is_none(), "同一路径第二次取锁必须等待/失败");
    drop(first);
    let third = try_lock_named("tests-lock", "same").expect("lock");
    assert!(third.is_some(), "释放后可以重新取得");
}

#[test]
fn different_paths_can_lock_in_parallel() {
    let first = try_lock_named("tests-lock", "a").expect("lock");
    let second = try_lock_named("tests-lock", "b").expect("lock");
    assert!(first.is_some() && second.is_some());
}

#[test]
fn db_scoped_lock_root_isolates_distinct_database_paths() {
    let home = Path::new("/tmp/lx-home");
    let left = db_scoped_lock_root(home, Path::new("/tmp/a/lx.db"));
    let right = db_scoped_lock_root(home, Path::new("/tmp/b/lx.db"));
    assert_ne!(left, right);
    assert_eq!(left, db_scoped_lock_root(home, Path::new("/tmp/a/lx.db")));
}

#[test]
fn try_lock_at_path_enforces_exclusivity_and_process_liveness() {
    let dir = std::env::temp_dir().join(format!("lx-daemon-lock-test-{}", std::process::id()));
    let lock_path = dir.join("daemon.lock");
    let first = try_lock_at_path(&lock_path)
        .expect("lock")
        .expect("acquired");
    assert!(
        try_lock_at_path(&lock_path).expect("second").is_none(),
        "持锁期间第二次非阻塞加锁必须返回 None"
    );
    drop(first);
    assert!(
        try_lock_at_path(&lock_path).expect("third").is_some(),
        "释放后应能重新加锁"
    );
    assert!(crate::platform::is_process_alive(std::process::id()));
    assert!(!crate::platform::is_process_alive(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lock_root_for_db_aligns_standard_and_worktree_databases() {
    let home = Path::new("/tmp/lx-home");
    let std_dev = home.join(".lx-t-dev/db/lx.db");
    let std_prod = home.join(".lx-t/db/lx.db");
    let wt_dev = home.join(".lx-t-dev/db/worktrees/feat-x/lx.db");

    // 宿主与嵌套 lx 打开标准主 dev 库，必须落在同一个 ~/.lx-t-dev/locks
    assert_eq!(
        lock_root_for_db(home, true, Some(&std_dev)),
        home.join(".lx-t-dev/locks")
    );
    assert_eq!(
        lock_root_for_db(home, false, Some(&std_prod)),
        home.join(".lx-t/locks")
    );
    // worktree 隔离库无论是宿主直接打开还是嵌套继承，都落在同一哈希目录
    assert_eq!(
        lock_root_for_db(home, true, Some(&wt_dev)),
        db_scoped_lock_root(home, &wt_dev)
    );
}

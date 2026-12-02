//! Docs SQLite schema v48 迁移与 CRUD 测试。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::db::{Database, DbError, SCHEMA_VERSION};

fn temp_db_path(label: &str) -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("lx-tui-docs-db-{label}-{nanos:x}-{sequence:x}"))
        .join("lx.db")
}

fn schema_version(db: &Database) -> i64 {
    db.conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read user_version")
}

#[test]
fn fresh_open_creates_docs_tables_and_v47_upgrade_is_idempotent() {
    let db_path = temp_db_path("v48-upgrade");
    {
        let db = Database::open(&db_path).expect("open fresh");
        assert_eq!(schema_version(&db), SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 48);
        assert_eq!(
            db.query_count(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('docs_folder', 'docs_item')"
            )
            .expect("table count"),
            2
        );
        assert_eq!(
            db.query_count(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN ('idx_docs_folder_parent', 'idx_docs_item_folder')"
            )
            .expect("index count"),
            2
        );
    }

    // 模拟从 v47 升级到 v48。
    {
        let conn = Connection::open(&db_path).expect("open raw");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE IF EXISTS docs_item;
             DROP TABLE IF EXISTS docs_folder;
             PRAGMA user_version = 47;
             PRAGMA foreign_keys = ON;",
        )
        .expect("downgrade to v47");
    }

    let upgraded = Database::open(&db_path).expect("upgrade v47 -> v48");
    assert_eq!(schema_version(&upgraded), SCHEMA_VERSION);
    let integrity: String = upgraded
        .conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");

    // 重复打开幂等。
    drop(upgraded);
    let reopened = Database::open(&db_path).expect("reopen v48");
    assert_eq!(schema_version(&reopened), SCHEMA_VERSION);
    let _ = std::fs::remove_dir_all(db_path.parent().expect("parent"));
}

#[test]
fn docs_folder_and_item_crud_and_cascade_work() {
    let db = Database::open_in_memory().expect("in-memory db");

    let root = db.create_doc_folder(None, "Notes").expect("root folder");
    let sub = db.create_doc_folder(Some(root), "Sub").expect("sub folder");

    // 拒绝第 3 层文件夹。
    assert!(matches!(
        db.create_doc_folder(Some(sub), "TooDeep"),
        Err(DbError::DepthExceeded)
    ));
    assert!(matches!(
        db.create_doc_folder(Some(9999), "MissingParent"),
        Err(DbError::FolderMissing)
    ));

    // 重命名文件夹，缺失返回 FolderMissing。
    db.rename_doc_folder(sub, "Renamed Sub").expect("rename");
    assert!(matches!(
        db.rename_doc_folder(9999, "Nope"),
        Err(DbError::FolderMissing)
    ));

    // 文档 CRUD。
    let d_root = db
        .create_doc(None, "Root Note", "# Hello")
        .expect("root doc");
    let d_sub = db
        .create_doc(Some(sub), "Sub Note", "body")
        .expect("sub doc");
    assert!(matches!(
        db.create_doc(Some(9999), "Bad", ""),
        Err(DbError::FolderMissing)
    ));

    db.rename_doc(d_root, "Root Renamed").expect("rename doc");
    assert!(matches!(
        db.rename_doc(9999, "Nope"),
        Err(DbError::DocMissing)
    ));

    let ts = db
        .update_doc_content(d_root, "updated content")
        .expect("update content");
    assert!(ts >= 0);
    assert!(matches!(
        db.update_doc_content(9999, "nope"),
        Err(DbError::DocMissing)
    ));

    db.move_doc(d_root, Some(root)).expect("move doc");
    assert!(matches!(
        db.move_doc(d_root, Some(9999)),
        Err(DbError::FolderMissing)
    ));
    assert!(matches!(db.move_doc(9999, None), Err(DbError::DocMissing)));

    let folders = db.list_doc_folders().expect("list folders");
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[1].name, "Renamed Sub");
    let docs = db.list_docs().expect("list docs");
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].folder_id, Some(root));
    assert_eq!(docs[0].name, "Root Renamed");
    assert_eq!(docs[0].content, "updated content");

    // 单个文档删除。
    db.delete_doc(d_root).expect("delete doc");
    assert_eq!(db.list_docs().expect("after doc delete").len(), 1);

    // 删除根文件夹级联删除子文件夹与其中文档。
    db.delete_doc_folder(root).expect("delete root folder");
    assert!(db.list_doc_folders().expect("after cascade").is_empty());
    assert!(db.list_docs().expect("docs after cascade").is_empty());
    let _ = d_sub;
}

#[test]
fn move_doc_folder_enforces_two_level_and_children_constraints() {
    let db = Database::open_in_memory().expect("in-memory db");

    let f1 = db.create_doc_folder(None, "F1").expect("f1");
    let f2 = db.create_doc_folder(None, "F2").expect("f2");
    let f3 = db.create_doc_folder(None, "F3").expect("f3");
    let sub1 = db.create_doc_folder(Some(f1), "Sub1").expect("sub1");

    // 移入自身被拒。
    assert!(matches!(
        db.move_doc_folder(f1, Some(f1)),
        Err(DbError::DepthExceeded)
    ));

    // 含子文件夹不能整体移入另一文件夹。
    assert!(matches!(
        db.move_doc_folder(f1, Some(f2)),
        Err(DbError::FolderHasChildren)
    ));

    // 子文件夹不能直接移入另一根层文件夹，但可移回根层。
    assert!(matches!(
        db.move_doc_folder(sub1, Some(f2)),
        Err(DbError::DepthExceeded)
    ));
    db.move_doc_folder(sub1, None).expect("sub1 to root");

    // 根层无子文件夹的 F2 可移入 F3；再尝试将 F1 移入已成为子层的 F2 应被拒。
    db.move_doc_folder(f2, Some(f3)).expect("f2 into f3");
    assert!(matches!(
        db.move_doc_folder(f1, Some(f2)),
        Err(DbError::DepthExceeded)
    ));
    assert!(matches!(
        db.move_doc_folder(f1, Some(9999)),
        Err(DbError::FolderMissing)
    ));
    assert!(matches!(
        db.move_doc_folder(9999, None),
        Err(DbError::FolderMissing)
    ));
}

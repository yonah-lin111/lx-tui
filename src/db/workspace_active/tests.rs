use super::*;
use crate::db::SCHEMA_VERSION_FOR_TESTS;

#[test]
fn save_and_load_active_workspaces_roundtrip_and_cascade_deletes() {
    let db = Database::open_in_memory().expect("in memory db");
    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);

    let p1 = PathBuf::from("/tmp/ws-alpha");
    let p2 = PathBuf::from("/tmp/ws-beta");
    let p3 = PathBuf::from("/tmp/ws-unrecorded-home");
    db.trust_workspace(&p1, "alpha").expect("trust p1");
    db.trust_workspace(&p2, "beta").expect("trust p2");

    let snapshot = PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: p1.clone(),
                name: "alpha".to_string(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: p2.clone(),
                name: "beta".to_string(),
                is_active: true,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: p3.clone(),
                name: "~".to_string(),
                is_active: false,
                is_remote: false,
            },
        ],
        groups: vec![PersistedGitGroupState {
            repo_root: p1.clone(),
            shown_git_worktrees: true,
            collapsed: false,
        }],
    };
    db.save_active_workspaces(&snapshot).expect("save active");
    let loaded = db.load_active_workspaces().expect("load active");
    assert_eq!(loaded, snapshot);

    // Cascade delete from workspace table removes workspace_open row automatically.
    db.delete_workspace(&p1).expect("cascade delete p1");
    let after_delete = db.load_active_workspaces().expect("reload after delete");
    assert_eq!(after_delete.open.len(), 2);
    assert_eq!(after_delete.open[0].path, p2);
    assert_eq!(after_delete.open[1].path, p3);
}

#[test]
fn save_and_load_remote_active_workspace_roundtrip_and_cascade_delete() {
    let db = Database::open_in_memory().expect("in memory db");
    let local = PathBuf::from("/tmp/ws-local-mixed");
    let remote = PathBuf::from("remote://host-prod");
    db.trust_workspace(&local, "local").expect("trust local");

    let snapshot = PersistedActiveWorkspaces {
        open: vec![
            PersistedOpenWorkspace {
                path: local.clone(),
                name: "local".into(),
                is_active: false,
                is_remote: false,
            },
            PersistedOpenWorkspace {
                path: remote.clone(),
                name: "root@10.0.0.8".into(),
                is_active: true,
                is_remote: true,
            },
        ],
        groups: vec![],
    };
    db.save_active_workspaces(&snapshot).expect("save");
    let loaded = db.load_active_workspaces().expect("load");
    assert_eq!(loaded, snapshot);

    let records = db.list_workspaces().expect("list");
    let remote_rec = records
        .iter()
        .find(|rec| rec.path == remote)
        .expect("remote record");
    assert!(remote_rec.is_remote);
    assert!(remote_rec.trusted);

    db.delete_workspace(&remote).expect("delete remote");
    let after_delete = db.load_active_workspaces().expect("reload");
    assert_eq!(after_delete.open.len(), 1);
    assert_eq!(after_delete.open[0].path, local);
}

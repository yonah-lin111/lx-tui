//! 侧栏活跃工作区列表（顺序、激活项）与 Git 分组展示/折叠状态的 SQLite 持久化。

use std::path::PathBuf;

use rusqlite::params;

use super::{Database, DbError, Result, path_string};

/// 一条已打开工作区的持久化快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedOpenWorkspace {
    pub path: PathBuf,
    pub name: String,
    pub is_active: bool,
}

/// 一个 Git 仓库的分组展开/worktree 展示开关持久化快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedGitGroupState {
    pub repo_root: PathBuf,
    pub shown_git_worktrees: bool,
    pub collapsed: bool,
}

/// 侧栏 WS 区的完整活跃工作区列表与分组状态快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersistedActiveWorkspaces {
    pub open: Vec<PersistedOpenWorkspace>,
    pub groups: Vec<PersistedGitGroupState>,
}

impl Database {
    /// 单事务全量覆盖已打开工作区列表与 Git 分组开关状态。
    pub fn save_active_workspaces(&self, snapshot: &PersistedActiveWorkspaces) -> Result<()> {
        let mut resolved_open: Vec<(String, bool)> = Vec::with_capacity(snapshot.open.len());
        for entry in &snapshot.open {
            self.ensure_workspace(&entry.path)?;
            if let Some(workspace_id) = self.workspace_external_id(&entry.path)? {
                resolved_open.push((workspace_id, entry.is_active));
            }
        }

        let transaction = self.write_transaction()?;
        transaction.execute("DELETE FROM workspace_open", [])?;
        for (position, (workspace_id, is_active)) in resolved_open.iter().enumerate() {
            let pos = i64::try_from(position).unwrap_or(0);
            transaction.execute(
                "INSERT INTO workspace_open (position, workspace_id, is_active)
                 VALUES (?1, ?2, ?3)",
                params![pos, workspace_id, i64::from(*is_active)],
            )?;
        }

        transaction.execute("DELETE FROM workspace_git_group_state", [])?;
        for group in &snapshot.groups {
            if !group.shown_git_worktrees && !group.collapsed {
                continue;
            }
            transaction.execute(
                "INSERT INTO workspace_git_group_state (repo_root, shown_git_worktrees, collapsed)
                 VALUES (?1, ?2, ?3)",
                params![
                    path_string(&group.repo_root),
                    i64::from(group.shown_git_worktrees),
                    i64::from(group.collapsed),
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// 读取上次退出时保存的已打开工作区列表与 Git 分组开关状态。
    pub fn load_active_workspaces(&self) -> Result<PersistedActiveWorkspaces> {
        let mut open_stmt = self.conn.prepare(
            r#"SELECT w.path, w.name, o.is_active
               FROM workspace_open o
               JOIN workspace w ON w.external_id = o.workspace_id
               WHERE w.path IS NOT NULL AND w.path != ''
               ORDER BY o.position ASC"#,
        )?;
        let open_rows = open_stmt.query_map([], |row| {
            let raw_path: String = row.get(0)?;
            let name: String = row.get(1)?;
            let is_active: i64 = row.get(2)?;
            Ok(PersistedOpenWorkspace {
                path: PathBuf::from(raw_path),
                name,
                is_active: is_active != 0,
            })
        })?;
        let open = open_rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)?;

        let mut group_stmt = self.conn.prepare(
            r#"SELECT repo_root, shown_git_worktrees, collapsed
               FROM workspace_git_group_state
               ORDER BY repo_root ASC"#,
        )?;
        let group_rows = group_stmt.query_map([], |row| {
            let repo_root: String = row.get(0)?;
            let shown: i64 = row.get(1)?;
            let collapsed: i64 = row.get(2)?;
            Ok(PersistedGitGroupState {
                repo_root: PathBuf::from(repo_root),
                shown_git_worktrees: shown != 0,
                collapsed: collapsed != 0,
            })
        })?;
        let groups = group_rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)?;

        Ok(PersistedActiveWorkspaces { open, groups })
    }
}

#[cfg(test)]
mod tests {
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
        db.trust_workspace(&p1, "alpha").expect("trust p1");
        db.trust_workspace(&p2, "beta").expect("trust p2");

        let snapshot = PersistedActiveWorkspaces {
            open: vec![
                PersistedOpenWorkspace {
                    path: p1.clone(),
                    name: "alpha".to_string(),
                    is_active: false,
                },
                PersistedOpenWorkspace {
                    path: p2.clone(),
                    name: "beta".to_string(),
                    is_active: true,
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
        assert_eq!(after_delete.open.len(), 1);
        assert_eq!(after_delete.open[0].path, p2);
    }
}

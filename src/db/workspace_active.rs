//! 侧栏活跃工作区列表（顺序、激活项）与 Git 分组展示/折叠状态的 SQLite 持久化。

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::workspace::{workspace_default_trusted, workspace_row_type};
use super::{Database, DbError, Result, new_external_id, path_string};
use crate::app::state::{is_remote_workspace_key, parse_remote_workspace_key};

/// 一条已打开工作区的持久化快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedOpenWorkspace {
    pub path: PathBuf,
    pub name: String,
    pub is_active: bool,
    pub is_remote: bool,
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
        let transaction = self.write_transaction()?;
        let mut resolved_open: Vec<(String, bool)> = Vec::with_capacity(snapshot.open.len());
        for entry in &snapshot.open {
            let workspace_id = ensure_workspace_id_in_tx(&transaction, &entry.path, &entry.name)?;
            resolved_open.push((workspace_id, entry.is_active));
        }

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
            r#"SELECT w.path, w.name, o.is_active, w."type"
               FROM workspace_open o
               JOIN workspace w ON w.external_id = o.workspace_id
               WHERE w.path IS NOT NULL AND w.path != ''
               ORDER BY o.position ASC"#,
        )?;
        let open_rows = open_stmt.query_map([], |row| {
            let raw_path: String = row.get(0)?;
            let name: String = row.get(1)?;
            let is_active: i64 = row.get(2)?;
            let ws_type: String = row.get(3)?;
            let path = PathBuf::from(raw_path);
            let is_remote = ws_type == "remote" || is_remote_workspace_key(&path);
            Ok(PersistedOpenWorkspace {
                path,
                name,
                is_active: is_active != 0,
                is_remote,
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

/// 在写事务内解析或创建 `workspace` 记录，返回其 `external_id`；已存在时不改原名称与信任位。
pub(super) fn ensure_workspace_id_in_tx(
    transaction: &rusqlite::Transaction<'_>,
    path: &Path,
    preferred_name: &str,
) -> Result<String> {
    let exact = path_string(path);
    if let Some(existing) = transaction
        .query_row(
            "SELECT external_id FROM workspace WHERE path = ?1",
            params![&exact],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(existing);
    }
    if !is_remote_workspace_key(path)
        && let Ok(target) = std::fs::canonicalize(path)
    {
        let mut statement = transaction.prepare(
            r#"SELECT external_id, path FROM workspace WHERE path IS NOT NULL AND path != '' AND "type" != 'remote'"#,
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (external_id, saved_path) = row?;
            if !is_remote_workspace_key(Path::new(&saved_path))
                && std::fs::canonicalize(&saved_path).is_ok_and(|candidate| candidate == target)
            {
                return Ok(external_id);
            }
        }
    }
    let fallback_name = {
        let trimmed = preferred_name.trim();
        if !trimmed.is_empty() {
            trimmed.to_string()
        } else if let Some(host_id) = parse_remote_workspace_key(path) {
            host_id.to_string()
        } else {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| exact.clone())
        }
    };
    let external_id = new_external_id("ws");
    transaction.execute(
        r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, position, created_at, updated_at)
           VALUES (?1, ?2, ?3, ?4, ?5,
                   COALESCE((SELECT MAX(position) + 1 FROM workspace), 0),
                   datetime('now'), datetime('now'))"#,
        params![
            &external_id,
            &fallback_name,
            workspace_row_type(path),
            &exact,
            workspace_default_trusted(path)
        ],
    )?;
    Ok(external_id)
}

#[cfg(test)]
#[path = "workspace_active/tests.rs"]
mod tests;

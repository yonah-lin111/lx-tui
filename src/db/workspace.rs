//! 工作区表（`workspace`）读写：信任状态、历史记录、重命名与级联删除。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, path_string};
use crate::app::state::{
    WorkspaceGit, WorkspaceHistoryEntry, home_dir, is_remote_workspace_key,
    parse_remote_workspace_key, workspace_label,
};

/// 数据库中的工作区历史记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRecord {
    pub name: String,
    pub path: PathBuf,
    /// 全局展示顺序（活跃列表与历史列表共用）。
    pub position: i64,
    /// 路径或仓库根是否已信任（决定历史列表打开时是否仍需信任浮层）。
    pub trusted: bool,
    /// 是否为远程工作区（`"type" = 'remote'` 或 `remote://` 逻辑键）。
    pub is_remote: bool,
}

pub(super) fn workspace_row_type(path: &Path) -> &'static str {
    if is_remote_workspace_key(path) {
        "remote"
    } else {
        "filesystem"
    }
}

pub(super) fn workspace_default_trusted(path: &Path) -> i64 {
    i64::from(is_remote_workspace_key(path))
}

impl Database {
    /// 查找指向同一目录的已有工作区行，返回数据库中的原始 `path` 文本。
    ///
    /// 先精确匹配（常见路径零额外开销）；未命中时按文件系统 canonical 等价匹配，
    /// 兼容旧库/终端 cwd 留下的尾斜杠、`..` 与符号链接文本。目标不存在时无法 canonical 化，
    /// 只接受精确匹配（已删除的历史 worktree 仍能命中）。
    pub(super) fn workspace_row_path(&self, path: &Path) -> Result<Option<PathBuf>> {
        let exact = path_string(path);
        let found: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM workspace WHERE path = ?1",
                params![exact],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(found) = found {
            return Ok(Some(PathBuf::from(found)));
        }
        if is_remote_workspace_key(path) {
            return Ok(None);
        }
        let Ok(target) = std::fs::canonicalize(path) else {
            return Ok(None);
        };
        let mut statement = self.conn.prepare(
            r#"SELECT path FROM workspace WHERE path IS NOT NULL AND path != '' AND "type" != 'remote'"#,
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        for saved in rows {
            let saved = PathBuf::from(saved?);
            if !is_remote_workspace_key(&saved)
                && std::fs::canonicalize(&saved).is_ok_and(|candidate| candidate == target)
            {
                return Ok(Some(saved));
            }
        }
        Ok(None)
    }

    /// 路径是否已信任（`is_trusted = 1`）。
    pub fn is_trusted(&self, path: &Path) -> Result<bool> {
        let Some(row_path) = self.workspace_row_path(path)? else {
            return Ok(false);
        };
        let trusted: i64 = self
            .conn
            .query_row(
                "SELECT is_trusted FROM workspace WHERE path = ?1",
                params![path_string(&row_path)],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(trusted == 1)
    }

    /// 记录工作区信任：按 path upsert `is_trusted = 1`，已存在时保留原自定义名称与顺序。
    pub fn trust_workspace(&self, path: &Path, name: &str) -> Result<()> {
        if let Some(row_path) = self.workspace_row_path(path)? {
            self.conn.execute(
                "UPDATE workspace SET is_trusted = 1, updated_at = datetime('now') WHERE path = ?1",
                params![path_string(&row_path)],
            )?;
            return Ok(());
        }
        self.conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, position, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, 1,
                       COALESCE((SELECT MAX(position) + 1 FROM workspace), 0),
                       datetime('now'), datetime('now'))"#,
            params![
                new_external_id("ws"),
                name,
                workspace_row_type(path),
                path_string(path)
            ],
        )?;
        Ok(())
    }

    /// 确保工作区行存在（提示词/会话读写前置）；已存在时不覆盖名称、不修改信任位与打开时间。
    pub fn ensure_workspace(&self, path: &Path) -> Result<()> {
        if self.workspace_row_path(path)?.is_some() {
            return Ok(());
        }
        let name = if let Some(host_id) = parse_remote_workspace_key(path) {
            host_id.to_string()
        } else {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path_string(path))
        };
        self.conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, position, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5,
                       COALESCE((SELECT MAX(position) + 1 FROM workspace), 0),
                       datetime('now'), datetime('now'))"#,
            params![
                new_external_id("ws"),
                name,
                workspace_row_type(path),
                path_string(path),
                workspace_default_trusted(path)
            ],
        )?;
        Ok(())
    }

    /// 记录工作区显式创建/打开：新路径写入 `default_name`（本地路径不隐式授予信任，远程工作区默认信任）并追加到顺序末尾；
    /// 已有路径保留数据库中的名称、信任位与顺序并刷新 `updated_at`；
    /// 返回数据库中保存的名称（供打开时恢复自定义名称）。
    pub fn record_workspace_open(&self, path: &Path, default_name: &str) -> Result<String> {
        if let Some(row_path) = self.workspace_row_path(path)? {
            self.conn.execute(
                "UPDATE workspace SET updated_at = datetime('now') WHERE path = ?1",
                params![path_string(&row_path)],
            )?;
            let saved_name: String = self.conn.query_row(
                "SELECT name FROM workspace WHERE path = ?1",
                params![path_string(&row_path)],
                |row| row.get(0),
            )?;
            return Ok(saved_name);
        }
        self.conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, position, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5,
                       COALESCE((SELECT MAX(position) + 1 FROM workspace), 0),
                       datetime('now'), datetime('now'))"#,
            params![
                new_external_id("ws"),
                default_name,
                workspace_row_type(path),
                path_string(path),
                workspace_default_trusted(path)
            ],
        )?;
        Ok(default_name.to_string())
    }

    /// 显式重命名工作区：按 path upsert 新名称；新行追加到顺序末尾。
    pub fn rename_workspace(&self, path: &Path, name: &str) -> Result<()> {
        if let Some(row_path) = self.workspace_row_path(path)? {
            self.conn.execute(
                "UPDATE workspace SET name = ?1 WHERE path = ?2",
                params![name, path_string(&row_path)],
            )?;
            return Ok(());
        }
        self.conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, position, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5,
                       COALESCE((SELECT MAX(position) + 1 FROM workspace), 0),
                       datetime('now'), datetime('now'))"#,
            params![
                new_external_id("ws"),
                name,
                workspace_row_type(path),
                path_string(path),
                workspace_default_trusted(path)
            ],
        )?;
        Ok(())
    }

    /// 按全局展示顺序返回全部工作区历史记录。
    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>> {
        let mut statement = self.conn.prepare(
            r#"SELECT name, path, position, is_trusted, "type"
               FROM workspace
               WHERE path IS NOT NULL AND path != ''
               ORDER BY position ASC, id ASC"#,
        )?;
        let rows = statement.query_map([], |row| {
            let name: String = row.get(0)?;
            let raw_path: String = row.get(1)?;
            let position: i64 = row.get(2)?;
            let trusted: i64 = row.get(3)?;
            let ws_type: String = row.get(4)?;
            let path = PathBuf::from(raw_path);
            let is_remote = ws_type == "remote" || is_remote_workspace_key(&path);
            Ok(WorkspaceRecord {
                name,
                path,
                position,
                trusted: trusted == 1,
                is_remote,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 持久化工作区全局展示顺序：按给定顺序写回 `position = 0..n`。
    ///
    /// 历史列表会展示尚未入库的 Git worktree；拖拽排序时顺带补建这些行（`is_trusted = 0`，
    /// 保持后续打开仍需信任检查）。已存在行只更新顺序，不改名称、信任位与时间。
    pub fn save_workspace_order(&self, order: &[(PathBuf, String)]) -> Result<()> {
        if order.is_empty() {
            return Ok(());
        }
        let mut seen = HashSet::new();
        let mut rows: Vec<(PathBuf, String)> = Vec::with_capacity(order.len());
        for (path, name) in order {
            let key = self
                .workspace_row_path(path)?
                .unwrap_or_else(|| path.clone());
            if seen.insert(key.clone()) {
                rows.push((key, name.clone()));
            }
        }
        let transaction = self.write_transaction()?;
        for (position, (path, name)) in rows.iter().enumerate() {
            transaction.execute(
                r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, position, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'), datetime('now'))
                   ON CONFLICT(path) DO UPDATE SET position = excluded.position"#,
                params![
                    new_external_id("ws"),
                    name,
                    workspace_row_type(path),
                    path_string(path),
                    workspace_default_trusted(path),
                    position as i64
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// 组装工作区历史列表（含 Git 仓库主工作区归位、全部 `git worktree` 子节点合并与历史命名污染自愈）。
    pub fn list_workspace_history_entries(&self) -> Result<Vec<WorkspaceHistoryEntry>> {
        let records = self.list_workspaces()?;
        let hidden = self.hidden_workspace_paths()?;
        let is_hidden = |path: &Path| -> bool {
            hidden.contains(path)
                || (!is_remote_workspace_key(path)
                    && std::fs::canonicalize(path).is_ok_and(|canon| hidden.contains(&canon)))
        };
        let home = home_dir();
        let home_ref = home.as_deref();

        let mut db_names: HashMap<PathBuf, String> = HashMap::new();
        let mut record_positions: HashMap<PathBuf, i64> = HashMap::new();
        let mut record_trusted: HashMap<PathBuf, bool> = HashMap::new();
        for record in &records {
            db_names
                .entry(record.path.clone())
                .or_insert_with(|| record.name.clone());
            record_positions
                .entry(record.path.clone())
                .or_insert(record.position);
            record_trusted
                .entry(record.path.clone())
                .and_modify(|trusted| *trusted |= record.trusted)
                .or_insert(record.trusted);
            if !record.is_remote
                && let Ok(canon) = std::fs::canonicalize(&record.path)
            {
                db_names
                    .entry(canon.clone())
                    .or_insert_with(|| record.name.clone());
                record_positions
                    .entry(canon.clone())
                    .or_insert(record.position);
                record_trusted
                    .entry(canon)
                    .and_modify(|trusted| *trusted |= record.trusted)
                    .or_insert(record.trusted);
            }
        }

        let mut repo_lists: HashMap<PathBuf, crate::git::WorktreeList> = HashMap::new();
        let mut path_to_repo: HashMap<PathBuf, PathBuf> = HashMap::new();
        for record in &records {
            if record.is_remote || path_to_repo.contains_key(&record.path) || !record.path.is_dir()
            {
                continue;
            }
            if let Some(list) = crate::git::list_worktrees(&record.path) {
                let root = list.repo_root.clone();
                let record_canon =
                    std::fs::canonicalize(&record.path).unwrap_or_else(|_| record.path.clone());
                // 只有记录路径本身是主 checkout 或某个 worktree 根时才归入 Git 树；
                // 仓库子目录（如 `<repo>/src`）是独立工作区，不能当成 linked worktree 子项。
                let is_checkout = record_canon == root
                    || list.entries.iter().any(|wt| {
                        std::fs::canonicalize(&wt.path).unwrap_or_else(|_| wt.path.clone())
                            == record_canon
                    });
                if !is_checkout {
                    continue;
                }
                path_to_repo.insert(record.path.clone(), root.clone());
                path_to_repo.insert(root.clone(), root.clone());
                for wt in &list.entries {
                    path_to_repo.insert(wt.path.clone(), root.clone());
                }
                repo_lists.entry(root).or_insert(list);
            }
        }
        // 已删除/已 prune 的历史 worktree 路径：仅归入 Git 分组，普通仓库子目录保持顶层。
        let known_roots: Vec<PathBuf> = repo_lists.keys().cloned().collect();
        let historical_worktrees: HashSet<PathBuf> = known_roots
            .iter()
            .flat_map(|root| deleted_worktree_paths(root))
            .collect();
        for record in &records {
            if record.is_remote || path_to_repo.contains_key(&record.path) {
                continue;
            }
            let record_canon =
                std::fs::canonicalize(&record.path).unwrap_or_else(|_| record.path.clone());
            if let Some(root) = known_roots
                .iter()
                .filter(|root| {
                    if record_canon == **root || !record_canon.starts_with(root) {
                        return false;
                    }
                    let worktrees_dir = root.join(".worktrees");
                    historical_worktrees.contains(&record_canon)
                        || record_canon.parent() == Some(worktrees_dir.as_path())
                })
                .max_by_key(|root| root.as_os_str().len())
            {
                path_to_repo.insert(record.path.clone(), root.clone());
            }
        }

        let mut repo_trusted: HashMap<PathBuf, bool> = HashMap::new();
        for record in &records {
            if record.is_remote || !record.trusted {
                continue;
            }
            if let Some(root) = path_to_repo.get(&record.path) {
                let record_canon =
                    std::fs::canonicalize(&record.path).unwrap_or_else(|_| record.path.clone());
                if record_canon == *root {
                    repo_trusted.insert(root.clone(), true);
                }
            }
        }

        let mut seen_repos: HashSet<PathBuf> = HashSet::new();
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();
        let mut out = Vec::with_capacity(records.len());

        for record in &records {
            if is_hidden(&record.path) {
                continue;
            }
            if record.is_remote {
                if !seen_paths.insert(record.path.clone()) {
                    continue;
                }
                out.push(WorkspaceHistoryEntry {
                    name: record.name.clone(),
                    path: record.path.clone(),
                    exists: true,
                    name_is_manual: false,
                    position: record.position,
                    trusted: true,
                    git: None,
                    remote_host_id: parse_remote_workspace_key(&record.path).map(str::to_string),
                });
                continue;
            }
            if let Some(repo_root) = path_to_repo.get(&record.path).cloned() {
                if is_hidden(&repo_root) || !seen_repos.insert(repo_root.clone()) {
                    continue;
                }
                let Some(wt_list) = repo_lists.get(&repo_root) else {
                    continue;
                };
                let main_branch = wt_list
                    .entries
                    .first()
                    .and_then(|entry| entry.branch.clone());
                let default_repo_name = workspace_label(&repo_root, home_ref);
                let is_polluted = |saved: &str| -> bool {
                    // 仅匹配“与某个 live linked worktree 目录名相同”的旧版污染特征，
                    // 不再扫描仓库下任意历史记录，降低误伤合法手动改名的概率。
                    saved != default_repo_name
                        && wt_list
                            .entries
                            .iter()
                            .skip(1)
                            .any(|wt| workspace_label(&wt.path, home_ref) == saved)
                };
                let (repo_name, repo_manual) = match db_names.get(&repo_root) {
                    Some(saved) if is_polluted(saved) => {
                        let _ = self.rename_workspace(&repo_root, &default_repo_name);
                        (default_repo_name, false)
                    }
                    Some(saved) if !saved.trim().is_empty() => {
                        let manual = saved != &default_repo_name;
                        (saved.clone(), manual)
                    }
                    _ => (default_repo_name, false),
                };
                seen_paths.insert(repo_root.clone());
                out.push(WorkspaceHistoryEntry {
                    name: repo_name,
                    path: repo_root.clone(),
                    exists: repo_root.is_dir(),
                    name_is_manual: repo_manual,
                    position: record.position,
                    trusted: repo_trusted.get(&repo_root).copied().unwrap_or(false),
                    git: Some(WorkspaceGit {
                        repo_root: repo_root.clone(),
                        checkout_path: repo_root.clone(),
                        is_linked: false,
                        branch: main_branch.clone(),
                        main_branch: main_branch.clone(),
                    }),
                    remote_host_id: None,
                });

                // 组内子项：实时 worktree 与数据库历史记录合并后按 position 排序；
                // 尚未入库的 worktree 暂排组尾（首次拖拽排序时补建记录并写回位置）。
                let mut children: Vec<(i64, usize, WorkspaceHistoryEntry)> = Vec::new();
                for (live_index, wt) in wt_list.entries.iter().enumerate().skip(1) {
                    if wt.is_bare || wt.path == repo_root || is_hidden(&wt.path) {
                        continue;
                    }
                    seen_paths.insert(wt.path.clone());
                    let canon = std::fs::canonicalize(&wt.path).unwrap_or_else(|_| wt.path.clone());
                    let position = record_positions
                        .get(&wt.path)
                        .or_else(|| record_positions.get(&canon))
                        .copied()
                        .unwrap_or(i64::MAX);
                    let default_wt_name = workspace_label(&wt.path, home_ref);
                    let (wt_name, wt_manual) = match db_names
                        .get(&wt.path)
                        .filter(|saved| !saved.trim().is_empty())
                    {
                        Some(saved) => (saved.clone(), saved != &default_wt_name),
                        None => (default_wt_name, false),
                    };
                    children.push((
                        position,
                        live_index,
                        WorkspaceHistoryEntry {
                            name: wt_name,
                            path: wt.path.clone(),
                            exists: wt.path.is_dir(),
                            name_is_manual: wt_manual,
                            position,
                            trusted: repo_trusted.get(&repo_root).copied().unwrap_or(false)
                                || record_trusted.get(&wt.path).copied().unwrap_or(false)
                                || record_trusted.get(&canon).copied().unwrap_or(false),
                            git: Some(WorkspaceGit {
                                repo_root: repo_root.clone(),
                                checkout_path: wt.path.clone(),
                                is_linked: true,
                                branch: wt.branch.clone(),
                                main_branch: main_branch.clone(),
                            }),
                            remote_host_id: None,
                        },
                    ));
                }

                let historical_base = wt_list.entries.len();
                for (record_index, r) in records.iter().enumerate() {
                    if r.is_remote {
                        continue;
                    }
                    let canon_r = std::fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone());
                    if path_to_repo.get(&r.path) == Some(&repo_root)
                        && !is_hidden(&r.path)
                        && !seen_paths.contains(&r.path)
                        && !seen_paths.contains(&canon_r)
                    {
                        seen_paths.insert(r.path.clone());
                        let default_wt_name = workspace_label(&r.path, home_ref);
                        let wt_manual = r.name != default_wt_name && !r.name.trim().is_empty();
                        children.push((
                            r.position,
                            historical_base + record_index,
                            WorkspaceHistoryEntry {
                                name: r.name.clone(),
                                path: r.path.clone(),
                                exists: r.path.is_dir(),
                                name_is_manual: wt_manual,
                                position: r.position,
                                trusted: repo_trusted.get(&repo_root).copied().unwrap_or(false)
                                    || record_trusted.get(&r.path).copied().unwrap_or(false)
                                    || record_trusted.get(&canon_r).copied().unwrap_or(false),
                                git: Some(WorkspaceGit {
                                    repo_root: repo_root.clone(),
                                    checkout_path: r.path.clone(),
                                    is_linked: true,
                                    branch: None,
                                    main_branch: main_branch.clone(),
                                }),
                                remote_host_id: None,
                            },
                        ));
                    }
                }
                children.sort_by_key(|(position, seq, _)| (*position, *seq));
                out.extend(children.into_iter().map(|(_, _, entry)| entry));
            } else {
                let canon =
                    std::fs::canonicalize(&record.path).unwrap_or_else(|_| record.path.clone());
                if !seen_paths.insert(record.path.clone())
                    || (canon != record.path && !seen_paths.insert(canon))
                {
                    continue;
                }
                let default_name = workspace_label(&record.path, home_ref);
                let name_is_manual = record.name != default_name && !record.name.trim().is_empty();
                out.push(WorkspaceHistoryEntry {
                    name: record.name.clone(),
                    path: record.path.clone(),
                    exists: record.path.is_dir(),
                    name_is_manual,
                    position: record.position,
                    trusted: record.trusted,
                    git: None,
                    remote_host_id: None,
                });
            }
        }
        Ok(out)
    }

    /// 删除指定路径的工作区行；外键 `ON DELETE CASCADE` 自动级联删除该工作区下的
    /// 文件夹、提示词、分页、引用目录与全部聊天会话及子表数据。
    pub fn delete_workspace(&self, path: &Path) -> Result<()> {
        if is_remote_workspace_key(path) {
            self.conn.execute(
                "DELETE FROM workspace WHERE path = ?1",
                params![path_string(path)],
            )?;
            return Ok(());
        }
        // 旧库可能因尾斜杠/符号链接/`..` 留下同一目录的多行文本；按 canonical 等价全部清理，
        // 避免只删到其中一行、历史列表仍从另一行复活。
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut statement = self.conn.prepare(
            r#"SELECT path FROM workspace WHERE path IS NOT NULL AND path != '' AND "type" != 'remote'"#,
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut keys = Vec::new();
        for saved in rows {
            let saved = PathBuf::from(saved?);
            if saved == path
                || (!is_remote_workspace_key(&saved)
                    && std::fs::canonicalize(&saved).is_ok_and(|c| c == target))
            {
                keys.push(saved);
            }
        }
        drop(statement);
        if keys.is_empty() {
            return Ok(());
        }
        let transaction = self.write_transaction()?;
        for key in keys {
            transaction.execute(
                "DELETE FROM workspace WHERE path = ?1",
                params![path_string(&key)],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// 聚合删除确认弹窗的数据统计：计算目标工作区路径集合下的主会话、提示词与待办数量。
    pub fn workspace_delete_preview(
        &self,
        paths: &[PathBuf],
    ) -> Result<crate::app::overlay::WorkspaceDeletePreview> {
        let mut ws_ids = Vec::new();
        for path in paths {
            if let Some(ext_id) = self.workspace_external_id(path)?
                && !ws_ids.contains(&ext_id)
            {
                ws_ids.push(ext_id);
            }
        }
        let mut preview = crate::app::overlay::WorkspaceDeletePreview::default();
        for ws_id in &ws_ids {
            let sessions: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM agent_session WHERE workspace_id = ?1 AND source = 'native'",
                params![ws_id],
                |row| row.get(0),
            )?;
            let prompt_items: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM workspace_prompt WHERE workspace_id = ?1",
                params![ws_id],
                |row| row.get(0),
            )?;
            let prompt_folders: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM workspace_folder WHERE workspace_id = ?1",
                params![ws_id],
                |row| row.get(0),
            )?;
            let todos: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM todo WHERE workspace_id = ?1",
                params![ws_id],
                |row| row.get(0),
            )?;
            preview.sessions += usize::try_from(sessions).unwrap_or(0);
            preview.prompt_items += usize::try_from(prompt_items).unwrap_or(0);
            preview.prompt_folders += usize::try_from(prompt_folders).unwrap_or(0);
            preview.todos += usize::try_from(todos).unwrap_or(0);
        }
        Ok(preview)
    }

    /// 工作区外部标识；未登记时 None。
    pub(crate) fn workspace_external_id(&self, path: &Path) -> Result<Option<String>> {
        let Some(row_path) = self.workspace_row_path(path)? else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT external_id FROM workspace WHERE path = ?1",
                params![path_string(&row_path)],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// 持久化隐藏路径：删除仍存在于磁盘的 worktree 后，避免 Git 自动扫描在重启后复活。
    pub fn hide_workspace(&self, path: &Path) -> Result<()> {
        let key = self
            .workspace_row_path(path)?
            .unwrap_or_else(|| path.to_path_buf());
        self.conn.execute(
            r#"INSERT INTO workspace_hidden (path, hidden_at)
               VALUES (?1, datetime('now'))
               ON CONFLICT(path) DO UPDATE SET hidden_at = datetime('now')"#,
            params![path_string(&key)],
        )?;
        Ok(())
    }

    /// 解除隐藏：显式登记/打开该路径时调用；同时清理 canonical 等价文本。
    pub fn unhide_workspace(&self, path: &Path) -> Result<()> {
        for key in self.matching_hidden_paths(path)? {
            self.conn.execute(
                "DELETE FROM workspace_hidden WHERE path = ?1",
                params![path_string(&key)],
            )?;
        }
        Ok(())
    }

    /// 全部隐藏路径（原始文本）。
    pub fn hidden_workspace_paths(&self) -> Result<HashSet<PathBuf>> {
        let mut statement = self.conn.prepare("SELECT path FROM workspace_hidden")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for saved in rows {
            let path = PathBuf::from(saved?);
            if !is_remote_workspace_key(&path)
                && let Ok(canon) = std::fs::canonicalize(&path)
            {
                out.insert(canon);
            }
            out.insert(path);
        }
        Ok(out)
    }

    /// 与 `path` 指向同一目录的隐藏行（精确 + canonical 等价）。
    fn matching_hidden_paths(&self, path: &Path) -> Result<Vec<PathBuf>> {
        if is_remote_workspace_key(path) {
            return Ok(vec![path.to_path_buf()]);
        }
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut statement = self.conn.prepare("SELECT path FROM workspace_hidden")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for saved in rows {
            let saved = PathBuf::from(saved?);
            if saved == path
                || (!is_remote_workspace_key(&saved)
                    && std::fs::canonicalize(&saved).is_ok_and(|c| c == target))
            {
                out.push(saved);
            }
        }
        Ok(out)
    }
}

/// 扫描 `.git/worktrees/*/gitdir`，返回仍保留管理记录的 worktree 根路径。
///
/// 目录被删除但尚未 `git worktree prune` 时，`git worktree list` 仍会列出它；
/// 已 prune 的记录只能靠调用方保留的历史路径判断。普通仓库子目录不会出现在这里。
fn deleted_worktree_paths(repo_root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Ok(entries) = std::fs::read_dir(repo_root.join(".git").join("worktrees")) else {
        return paths;
    };
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join("gitdir")) else {
            continue;
        };
        let Some(parent) = Path::new(text.trim()).parent() else {
            continue;
        };
        paths.push(std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()));
    }
    paths
}

#[cfg(test)]
#[path = "workspace/tests.rs"]
mod tests;

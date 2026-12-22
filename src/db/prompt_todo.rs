//! Prompt 页与 Todo 条目/聚合组的绑定持久化辅助：编码/解码、建页写入与更新。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::{Database, DbError, FIRST_PAGE_NAME, Result, new_external_id};

/// Prompt 页绑定的 Todo 目标：独立条目或聚合组。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PromptTodoBinding {
    Item(String),
    Group(String),
}

impl PromptTodoBinding {
    /// 数据库 `todo_binding_kind` 稳定文本值。
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Item(_) => "item",
            Self::Group(_) => "group",
        }
    }

    /// 数据库 `todo_binding_id` 目标标识。
    pub fn target_id(&self) -> &str {
        match self {
            Self::Item(id) | Self::Group(id) => id.as_str(),
        }
    }
}

/// 从数据库列 `(todo_binding_kind, todo_binding_id)` 容错解码绑定目标。
pub(super) fn decode_prompt_todo_binding(
    kind: Option<String>,
    id: Option<String>,
) -> Option<PromptTodoBinding> {
    let id = id.filter(|value| !value.trim().is_empty())?;
    match kind.as_deref() {
        Some("item") => Some(PromptTodoBinding::Item(id)),
        Some("group") => Some(PromptTodoBinding::Group(id)),
        _ => None,
    }
}

/// 追加去重后的绑定目标。
fn push_unique_binding(targets: &mut Vec<PromptTodoBinding>, binding: PromptTodoBinding) {
    if !targets.contains(&binding) {
        targets.push(binding);
    }
}

/// 在给定连接/事务上按 `todo.group_id` 展开绑定目标的完整冲突等价类（含自身）。
fn conflict_targets_for_binding(
    conn: &rusqlite::Connection,
    binding: &PromptTodoBinding,
) -> Result<Vec<PromptTodoBinding>> {
    let mut targets = Vec::new();
    match binding {
        PromptTodoBinding::Group(group_id) => {
            push_unique_binding(&mut targets, PromptTodoBinding::Group(group_id.clone()));
            let mut statement = conn.prepare("SELECT id FROM todo WHERE group_id = ?1")?;
            let rows = statement.query_map(params![group_id], |row| row.get::<_, String>(0))?;
            for row in rows {
                push_unique_binding(&mut targets, PromptTodoBinding::Item(row?));
            }
        }
        PromptTodoBinding::Item(id) => {
            push_unique_binding(&mut targets, PromptTodoBinding::Item(id.clone()));
            let group_id = conn
                .query_row(
                    "SELECT group_id FROM todo WHERE id = ?1",
                    params![id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten()
                .filter(|group_id| !group_id.trim().is_empty());
            if let Some(group_id) = group_id {
                push_unique_binding(&mut targets, PromptTodoBinding::Group(group_id.clone()));
                let mut statement = conn.prepare("SELECT id FROM todo WHERE group_id = ?1")?;
                let rows = statement.query_map(params![group_id], |row| row.get::<_, String>(0))?;
                for row in rows {
                    push_unique_binding(&mut targets, PromptTodoBinding::Item(row?));
                }
            }
        }
    }
    Ok(targets)
}

/// 清除命中目标的其它页绑定（排除 `keep_page_id`），返回被清页 id。
fn clear_conflicting_pages(
    tx: &rusqlite::Transaction<'_>,
    targets: &[PromptTodoBinding],
    keep_page_id: Option<i64>,
) -> Result<Vec<i64>> {
    let mut cleared = Vec::new();
    let mut seen = HashSet::new();
    for target in targets {
        if !seen.insert((target.kind_str(), target.target_id())) {
            continue;
        }
        let mut statement = tx.prepare(
            "SELECT id FROM workspace_prompt_page
             WHERE todo_binding_kind = ?1 AND todo_binding_id = ?2
               AND (?3 IS NULL OR id != ?3)",
        )?;
        let rows = statement.query_map(
            params![target.kind_str(), target.target_id(), keep_page_id],
            |row| row.get::<_, i64>(0),
        )?;
        for row in rows {
            let page_id = row?;
            if !cleared.contains(&page_id) {
                cleared.push(page_id);
            }
        }
    }
    for page_id in &cleared {
        tx.execute(
            "UPDATE workspace_prompt_page
             SET todo_binding_kind = NULL, todo_binding_id = NULL,
                 updated_at = datetime('now')
             WHERE id = ?1",
            params![page_id],
        )?;
    }
    Ok(cleared)
}

/// 收敛扫描读取的原始绑定行。
struct RawPromptTodoBindingRow {
    workspace_path: String,
    prompt_id: i64,
    page_id: i64,
    kind: Option<String>,
    id: Option<String>,
    updated_at: i64,
}

/// 将工作区路径规范化为绑定快照口径（远程逻辑键原样保留）。
fn canonical_prompt_workspace_path(raw: PathBuf) -> PathBuf {
    if crate::app::state::is_remote_workspace_key(&raw) {
        raw
    } else {
        std::fs::canonicalize(&raw).unwrap_or(raw)
    }
}

/// 已保存 Prompt 页的 Todo 绑定元数据（跨工作区索引；`updated_at` 为 Unix 秒）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTodoPageBinding {
    /// Prompt 键（git 工作区为仓库主 checkout，其余为 cwd）。
    pub workspace_path: PathBuf,
    pub prompt_id: i64,
    pub page_id: i64,
    pub binding: PromptTodoBinding,
    pub updated_at: i64,
}

/// 批量建提示词时携带的单页输入（含可选 Todo 绑定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptPageInput {
    pub name: String,
    pub content: String,
    pub todo_binding: Option<PromptTodoBinding>,
}

impl Database {
    /// 新建提示词并一次性写入携带 Todo 绑定的全部页（TempPrompt 升格保存使用）。
    pub fn create_prompt_with_bindings(
        &self,
        workspace: &Path,
        folder_id: Option<i64>,
        name: &str,
        pages: &[PromptPageInput],
    ) -> Result<i64> {
        self.ensure_workspace(workspace)?;
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let folder_external: Option<String> = match folder_id {
            Some(id) => {
                let external: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT external_id FROM workspace_folder WHERE id = ?1 AND workspace_id = ?2",
                        params![id, workspace_external],
                        |row| row.get(0),
                    )
                    .optional()?;
                Some(external.ok_or(DbError::FolderMissing)?)
            }
            None => None,
        };
        let default_page = PromptPageInput {
            name: FIRST_PAGE_NAME.to_string(),
            content: String::new(),
            todo_binding: None,
        };
        let pages: Vec<&PromptPageInput> = if pages.is_empty() {
            vec![&default_page]
        } else {
            pages.iter().collect()
        };
        let transaction = self.write_transaction()?;
        transaction.execute(
            r#"INSERT INTO workspace_prompt (external_id, workspace_id, folder_id, name, content, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, datetime('now'), datetime('now'))"#,
            params![
                new_external_id("prompt"),
                workspace_external,
                folder_external,
                name,
                pages[0].content
            ],
        )?;
        let prompt_id = transaction.last_insert_rowid();
        let mut first_page_id = 0;
        for (position, page) in pages.iter().enumerate() {
            if let Some(binding) = page.todo_binding.as_ref() {
                let targets = conflict_targets_for_binding(&transaction, binding)?;
                clear_conflicting_pages(&transaction, &targets, None)?;
            }
            let binding_kind = page.todo_binding.as_ref().map(PromptTodoBinding::kind_str);
            let binding_id = page.todo_binding.as_ref().map(PromptTodoBinding::target_id);
            transaction.execute(
                r#"INSERT INTO workspace_prompt_page
                       (prompt_id, position, name, content, todo_binding_kind, todo_binding_id, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'), datetime('now'))"#,
                params![
                    prompt_id,
                    position as i64,
                    page.name,
                    page.content,
                    binding_kind,
                    binding_id
                ],
            )?;
            if position == 0 {
                first_page_id = transaction.last_insert_rowid();
            }
        }
        transaction.execute(
            "UPDATE workspace_prompt SET active_page_id = ?1 WHERE id = ?2",
            params![first_page_id, prompt_id],
        )?;
        transaction.commit()?;
        Ok(prompt_id)
    }

    /// 追加一页到末尾（可选携带 Todo 绑定）并设为当前页，返回新页 id。
    pub fn create_prompt_page_with_binding(
        &self,
        prompt_id: i64,
        name: &str,
        content: &str,
        todo_binding: Option<&PromptTodoBinding>,
    ) -> Result<i64> {
        let transaction = self.write_transaction()?;
        let exists: Option<i64> = transaction
            .query_row(
                "SELECT id FROM workspace_prompt WHERE id = ?1",
                params![prompt_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DbError::PromptMissing);
        }
        if let Some(binding) = todo_binding {
            let targets = conflict_targets_for_binding(&transaction, binding)?;
            clear_conflicting_pages(&transaction, &targets, None)?;
        }
        let position: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM workspace_prompt_page WHERE prompt_id = ?1",
            params![prompt_id],
            |row| row.get(0),
        )?;
        let binding_kind = todo_binding.map(PromptTodoBinding::kind_str);
        let binding_id = todo_binding.map(PromptTodoBinding::target_id);
        transaction.execute(
            r#"INSERT INTO workspace_prompt_page
                   (prompt_id, position, name, content, todo_binding_kind, todo_binding_id, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'), datetime('now'))"#,
            params![
                prompt_id,
                position,
                name,
                content,
                binding_kind,
                binding_id
            ],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.execute(
            "UPDATE workspace_prompt SET active_page_id = ?1, updated_at = datetime('now') WHERE id = ?2",
            params![id, prompt_id],
        )?;
        transaction.commit()?;
        Ok(id)
    }

    /// 更新一页的 Todo 绑定关系（传 `None` 表示解绑），并在同一事务内排他清除其它冲突页绑定。
    ///
    /// 返回被静默解绑的其它页 id；绑定自身页不包含在内。
    pub fn set_prompt_page_todo_binding(
        &self,
        page_id: i64,
        binding: Option<&PromptTodoBinding>,
    ) -> Result<Vec<i64>> {
        let transaction = self.write_transaction()?;
        let cleared = if let Some(binding) = binding {
            let targets = conflict_targets_for_binding(&transaction, binding)?;
            clear_conflicting_pages(&transaction, &targets, Some(page_id))?
        } else {
            Vec::new()
        };
        let kind = binding.map(PromptTodoBinding::kind_str);
        let target_id = binding.map(PromptTodoBinding::target_id);
        let updated = transaction.execute(
            "UPDATE workspace_prompt_page
             SET todo_binding_kind = ?1, todo_binding_id = ?2, updated_at = datetime('now')
             WHERE id = ?3",
            params![kind, target_id, page_id],
        )?;
        if updated == 0 {
            return Err(DbError::PageMissing);
        }
        transaction.commit()?;
        Ok(cleared)
    }

    /// 全部已绑定的 Prompt 页元数据（跨工作区，含未打开的工作区）。
    ///
    /// 只返回 `todo_binding_kind/todo_binding_id` 均非空的页；按 `updated_at DESC,
    /// page_id DESC` 排序，供 Todo 面板的 `Open prompt` 选择最新绑定页。
    pub fn list_all_prompt_todo_bindings(&self) -> Result<Vec<PromptTodoPageBinding>> {
        let mut statement = self.conn.prepare(
            r#"SELECT w.path, p.id, pg.id, pg.todo_binding_kind, pg.todo_binding_id,
                      COALESCE(CAST(strftime('%s', pg.updated_at) AS INTEGER), 0)
               FROM workspace_prompt_page pg
               JOIN workspace_prompt p ON p.id = pg.prompt_id
               JOIN workspace w ON w.external_id = p.workspace_id
               WHERE pg.todo_binding_kind IS NOT NULL
                 AND pg.todo_binding_id IS NOT NULL
                 AND w.path IS NOT NULL
               ORDER BY 6 DESC, pg.id DESC"#,
        )?;
        let rows = statement.query_map([], |row| {
            let binding_kind: Option<String> = row.get(3)?;
            let binding_id: Option<String> = row.get(4)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                binding_kind,
                binding_id,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut bindings = Vec::new();
        for row in rows {
            let (workspace_path, prompt_id, page_id, kind, id, updated_at) = row?;
            if let Some(binding) = decode_prompt_todo_binding(kind, id) {
                bindings.push(PromptTodoPageBinding {
                    workspace_path: canonical_prompt_workspace_path(PathBuf::from(workspace_path)),
                    prompt_id,
                    page_id,
                    binding,
                    updated_at,
                });
            }
        }
        Ok(bindings)
    }

    /// 全库绑定快照收敛：按 `updated_at DESC, page_id DESC` 每冲突等价类保留最新一页，
    /// 其余页置空 `todo_binding_*` 并落库；返回保留下来的绑定列表。
    pub fn converge_prompt_todo_bindings(&self) -> Result<Vec<PromptTodoPageBinding>> {
        let transaction = self.write_transaction()?;
        let rows: Vec<RawPromptTodoBindingRow> = {
            let mut statement = transaction.prepare(
                r#"SELECT w.path, p.id, pg.id, pg.todo_binding_kind, pg.todo_binding_id,
                          COALESCE(CAST(strftime('%s', pg.updated_at) AS INTEGER), 0)
                   FROM workspace_prompt_page pg
                   JOIN workspace_prompt p ON p.id = pg.prompt_id
                   JOIN workspace w ON w.external_id = p.workspace_id
                   WHERE pg.todo_binding_kind IS NOT NULL
                     AND pg.todo_binding_id IS NOT NULL
                     AND w.path IS NOT NULL
                   ORDER BY 6 DESC, pg.id DESC"#,
            )?;
            let mapped = statement.query_map([], |row| {
                Ok(RawPromptTodoBindingRow {
                    workspace_path: row.get(0)?,
                    prompt_id: row.get(1)?,
                    page_id: row.get(2)?,
                    kind: row.get(3)?,
                    id: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row?);
            }
            rows
        };
        let mut claimed = HashSet::new();
        let mut duplicates = Vec::new();
        let mut bindings = Vec::new();
        for RawPromptTodoBindingRow {
            workspace_path,
            prompt_id,
            page_id,
            kind,
            id,
            updated_at,
        } in rows
        {
            let Some(binding) = decode_prompt_todo_binding(kind, id) else {
                continue;
            };
            let targets = conflict_targets_for_binding(&transaction, &binding)?;
            if targets.iter().any(|target| claimed.contains(target)) {
                duplicates.push(page_id);
                continue;
            }
            for target in targets {
                claimed.insert(target);
            }
            bindings.push(PromptTodoPageBinding {
                workspace_path: canonical_prompt_workspace_path(PathBuf::from(workspace_path)),
                prompt_id,
                page_id,
                binding,
                updated_at,
            });
        }
        for page_id in duplicates {
            transaction.execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = NULL, todo_binding_id = NULL,
                     updated_at = datetime('now')
                 WHERE id = ?1",
                params![page_id],
            )?;
        }
        transaction.commit()?;
        Ok(bindings)
    }

    /// 清除所有匹配给定绑定目标的 Prompt 页 Todo 绑定（跨工作区批量解绑）。
    ///
    /// 调用方传入完整目标集合：聚合组解绑时同时传入 `Group(group_id)` 与本组成员
    /// 的 `Item(id)`，把组绑定与散落的成员绑定一并清掉。返回实际清除的页数。
    pub fn unbind_all_prompt_pages_for_todo(&self, targets: &[PromptTodoBinding]) -> Result<usize> {
        if targets.is_empty() {
            return Ok(0);
        }
        let transaction = self.write_transaction()?;
        let mut seen: HashSet<(&'static str, &str)> = HashSet::new();
        let mut cleared = 0usize;
        for target in targets {
            if !seen.insert((target.kind_str(), target.target_id())) {
                continue;
            }
            cleared += transaction.execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = NULL, todo_binding_id = NULL,
                     updated_at = datetime('now')
                 WHERE todo_binding_kind = ?1 AND todo_binding_id = ?2",
                params![target.kind_str(), target.target_id()],
            )?;
        }
        transaction.commit()?;
        Ok(cleared)
    }
}

#[cfg(test)]
mod tests;

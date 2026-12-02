//! 全局 Docs 文件夹与文档条目持久化 CRUD。

use rusqlite::{OptionalExtension, params};

use super::{Database, DbError, Result, now_ms};

/// 全局 Docs 文件夹记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocFolderRecord {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
}

/// 全局 Docs 文档条目记录（单正文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocRecord {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub name: String,
    pub content: String,
    pub updated_at: i64,
}

impl Database {
    /// 全局全部 Docs 文件夹（按 `id ASC`）。
    pub fn list_doc_folders(&self) -> Result<Vec<DocFolderRecord>> {
        let mut statement = self
            .conn
            .prepare("SELECT id, parent_id, name FROM docs_folder ORDER BY id ASC")?;
        let rows = statement.query_map([], |row| {
            Ok(DocFolderRecord {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                name: row.get(2)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 全局全部 Docs 文档条目（按 `id ASC`）。
    pub fn list_docs(&self) -> Result<Vec<DocRecord>> {
        let mut statement = self.conn.prepare(
            "SELECT id, folder_id, name, content, updated_at FROM docs_item ORDER BY id ASC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(DocRecord {
                id: row.get(0)?,
                folder_id: row.get(1)?,
                name: row.get(2)?,
                content: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 新建 Docs 文件夹；`parent_id` 必须为根层文件夹（嵌套最多 2 层）。
    pub fn create_doc_folder(&self, parent_id: Option<i64>, name: &str) -> Result<i64> {
        let transaction = self.write_transaction()?;
        if let Some(pid) = parent_id {
            let nested_parent: Option<Option<i64>> = transaction
                .query_row(
                    "SELECT parent_id FROM docs_folder WHERE id = ?1",
                    params![pid],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(nested_parent) = nested_parent else {
                return Err(DbError::FolderMissing);
            };
            if nested_parent.is_some() {
                return Err(DbError::DepthExceeded);
            }
        }
        let now = now_ms();
        transaction.execute(
            "INSERT INTO docs_folder (parent_id, name, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![parent_id, name, now, now],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.commit()?;
        Ok(id)
    }

    /// 重命名 Docs 文件夹；目标不存在返回 `DbError::FolderMissing`。
    pub fn rename_doc_folder(&self, id: i64, name: &str) -> Result<()> {
        let updated = self.conn.execute(
            "UPDATE docs_folder SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, now_ms(), id],
        )?;
        if updated == 0 {
            return Err(DbError::FolderMissing);
        }
        Ok(())
    }

    /// 删除 Docs 文件夹；子文件夹与下属文档按外键级联删除。
    pub fn delete_doc_folder(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM docs_folder WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// 移动 Docs 文件夹到指定父文件夹（None 回根层）。
    ///
    /// 2 层上限校验：被拖文件夹不能移入自身、不能含子文件夹、不能本身为子文件夹移入另一文件夹，
    /// 目标文件夹必须为根层。
    pub fn move_doc_folder(&self, id: i64, parent_id: Option<i64>) -> Result<()> {
        let transaction = self.write_transaction()?;
        let dragged_parent: Option<Option<i64>> = transaction
            .query_row(
                "SELECT parent_id FROM docs_folder WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(dragged_parent) = dragged_parent else {
            return Err(DbError::FolderMissing);
        };
        if let Some(target) = parent_id {
            if target == id {
                return Err(DbError::DepthExceeded);
            }
            let has_children: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM docs_folder WHERE parent_id = ?1)",
                params![id],
                |row| row.get(0),
            )?;
            if has_children {
                return Err(DbError::FolderHasChildren);
            }
            let target_parent: Option<Option<i64>> = transaction
                .query_row(
                    "SELECT parent_id FROM docs_folder WHERE id = ?1",
                    params![target],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(target_parent) = target_parent else {
                return Err(DbError::FolderMissing);
            };
            if target_parent.is_some() || dragged_parent.is_some() {
                return Err(DbError::DepthExceeded);
            }
        }
        transaction.execute(
            "UPDATE docs_folder SET parent_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![parent_id, now_ms(), id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 新建 Docs 文档；`folder_id` 非空时校验目标文件夹存在。
    pub fn create_doc(&self, folder_id: Option<i64>, name: &str, content: &str) -> Result<i64> {
        let transaction = self.write_transaction()?;
        if let Some(fid) = folder_id {
            let exists: Option<i64> = transaction
                .query_row(
                    "SELECT id FROM docs_folder WHERE id = ?1",
                    params![fid],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(DbError::FolderMissing);
            }
        }
        let now = now_ms();
        transaction.execute(
            "INSERT INTO docs_item (folder_id, name, content, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![folder_id, name, content, now, now],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.commit()?;
        Ok(id)
    }

    /// 重命名 Docs 文档；目标不存在返回 `DbError::DocMissing`。
    pub fn rename_doc(&self, id: i64, name: &str) -> Result<()> {
        let updated = self.conn.execute(
            "UPDATE docs_item SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, now_ms(), id],
        )?;
        if updated == 0 {
            return Err(DbError::DocMissing);
        }
        Ok(())
    }

    /// 更新 Docs 文档正文并返回新的 `updated_at`；目标不存在返回 `DbError::DocMissing`。
    pub fn update_doc_content(&self, id: i64, content: &str) -> Result<i64> {
        let updated_at = now_ms();
        let updated = self.conn.execute(
            "UPDATE docs_item SET content = ?1, updated_at = ?2 WHERE id = ?3",
            params![content, updated_at, id],
        )?;
        if updated == 0 {
            return Err(DbError::DocMissing);
        }
        Ok(updated_at)
    }

    /// 移动 Docs 文档到指定文件夹（None 回根层）；校验源文档与目标文件夹均存在。
    pub fn move_doc(&self, id: i64, folder_id: Option<i64>) -> Result<()> {
        let transaction = self.write_transaction()?;
        if let Some(fid) = folder_id {
            let exists: Option<i64> = transaction
                .query_row(
                    "SELECT id FROM docs_folder WHERE id = ?1",
                    params![fid],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(DbError::FolderMissing);
            }
        }
        let updated = transaction.execute(
            "UPDATE docs_item SET folder_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![folder_id, now_ms(), id],
        )?;
        if updated == 0 {
            return Err(DbError::DocMissing);
        }
        transaction.commit()?;
        Ok(())
    }

    /// 删除 Docs 文档。
    pub fn delete_doc(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM docs_item WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;

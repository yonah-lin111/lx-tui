//! Prompt 页与 Todo 条目/聚合组的绑定持久化辅助：编码/解码、建页写入与更新。

use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::{Database, DbError, FIRST_PAGE_NAME, Result, new_external_id};

/// Prompt 页绑定的 Todo 目标：独立条目或聚合组。
#[derive(Debug, Clone, PartialEq, Eq)]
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
            return Err(DbError::WorkspaceMissing);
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

    /// 更新一页的 Todo 绑定关系（传 `None` 表示解绑）。
    pub fn set_prompt_page_todo_binding(
        &self,
        page_id: i64,
        binding: Option<&PromptTodoBinding>,
    ) -> Result<()> {
        let kind = binding.map(PromptTodoBinding::kind_str);
        let target_id = binding.map(PromptTodoBinding::target_id);
        let updated = self.conn.execute(
            "UPDATE workspace_prompt_page
             SET todo_binding_kind = ?1, todo_binding_id = ?2, updated_at = datetime('now')
             WHERE id = ?3",
            params![kind, target_id, page_id],
        )?;
        if updated == 0 {
            return Err(DbError::PageMissing);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

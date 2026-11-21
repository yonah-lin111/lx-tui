//! Todo 跨作用域迁移与批量作用域清理操作。
//!
//! 复用 `super` 的 `RESTORE_OFFSET`、`renumber_scope_date` 与 `cleanup_singleton_groups`，
//! 确保所有跨作用域读写都不破坏 `UNIQUE(workspace_key, entry_date, position)` 与聚合组连续/非单成员不变量。

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use super::{GLOBAL_WORKSPACE_KEY, RESTORE_OFFSET, cleanup_singleton_groups, renumber_scope_date};
use crate::db::{Database, Result, now_ms};

impl Database {
    /// 将指定的一条或多条 Todo 移动到目标作用域，保留各自 `entry_date`
    /// 并追加到目标作用域该日期的列表末尾。
    ///
    /// - `detach_group = true`（单条移动）：将移动记录的 `group_id` 置 `NULL`；
    /// - `detach_group = false`（整组移动）：保留原 `group_id` 与相对顺序。
    ///
    /// 源与目标 `(workspace_key, entry_date)` 事务收尾均执行 `renumber_scope_date` + `cleanup_singleton_groups`。
    pub fn move_todos_to_scope(
        &self,
        ids: &[String],
        target_workspace_key: &str,
        detach_group: bool,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let now = now_ms();
        let tx = self.write_transaction()?;
        let mut touched: BTreeSet<(String, String)> = BTreeSet::new();
        for (offset, id) in ids.iter().enumerate() {
            let row: Option<(String, String)> = tx
                .query_row(
                    "SELECT workspace_key, entry_date FROM todo WHERE id = ?1",
                    params![id.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((src_key, entry_date)) = row else {
                continue;
            };
            if src_key == target_workspace_key {
                continue;
            }
            touched.insert((src_key, entry_date.clone()));
            touched.insert((target_workspace_key.to_string(), entry_date.clone()));
            // 先落入 RESTORE_OFFSET + offset，避开目标作用域现有 position 唯一约束，
            // 随后的 renumber_scope_date 将其按相对顺序追加到目标日期末尾并归拢 0..n。
            let temp_pos = RESTORE_OFFSET + offset as i64;
            if detach_group {
                tx.execute(
                    "UPDATE todo
                     SET workspace_key = ?1, group_id = NULL, position = ?2, updated_at_ms = ?3
                     WHERE id = ?4",
                    params![target_workspace_key, temp_pos, now, id.as_str()],
                )?;
            } else {
                tx.execute(
                    "UPDATE todo
                     SET workspace_key = ?1, position = ?2, updated_at_ms = ?3
                     WHERE id = ?4",
                    params![target_workspace_key, temp_pos, now, id.as_str()],
                )?;
            }
        }
        for (ws_key, date) in touched {
            renumber_scope_date(&tx, &ws_key, &date)?;
            cleanup_singleton_groups(&tx, &ws_key, &date)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 清理指定作用域下所有 `status = 'done'` 的 Todo，并重排受影响日期；返回删除条数。
    pub fn clear_scope_completed(&self, workspace_key: &str) -> Result<usize> {
        let tx = self.write_transaction()?;
        let dates: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT entry_date FROM todo
                 WHERE workspace_key = ?1 AND status = 'done'
                 ORDER BY entry_date ASC",
            )?;
            let mapped = stmt.query_map(params![workspace_key], |row| row.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let deleted = tx.execute(
            "DELETE FROM todo WHERE workspace_key = ?1 AND status = 'done'",
            params![workspace_key],
        )?;
        for date in &dates {
            renumber_scope_date(&tx, workspace_key, date)?;
            cleanup_singleton_groups(&tx, workspace_key, date)?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// 清空指定作用域下全部 Todo；返回删除条数。
    pub fn clear_scope_all(&self, workspace_key: &str) -> Result<usize> {
        let tx = self.write_transaction()?;
        let deleted = tx.execute(
            "DELETE FROM todo WHERE workspace_key = ?1",
            params![workspace_key],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    /// 将指定工作区下全部 Todo 按原 `entry_date` 追加移入 Global（`""`），保留各自组结构；返回移动条数。
    pub fn move_all_scope_todos_to_global(&self, source_workspace_key: &str) -> Result<usize> {
        if source_workspace_key.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let tx = self.write_transaction()?;
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, entry_date FROM todo
                 WHERE workspace_key = ?1
                 ORDER BY entry_date ASC, position ASC, id ASC",
            )?;
            let mapped = stmt.query_map(params![source_workspace_key], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let mut touched_dates: BTreeSet<String> = BTreeSet::new();
        let mut current_date: Option<&str> = None;
        let mut offset_within_date: i64 = 0;
        for (id, entry_date) in &rows {
            if current_date != Some(entry_date.as_str()) {
                current_date = Some(entry_date.as_str());
                offset_within_date = 0;
            }
            let temp_pos = RESTORE_OFFSET + offset_within_date;
            offset_within_date += 1;
            touched_dates.insert(entry_date.clone());
            tx.execute(
                "UPDATE todo
                 SET workspace_key = ?1, position = ?2, updated_at_ms = ?3
                 WHERE id = ?4",
                params![GLOBAL_WORKSPACE_KEY, temp_pos, now, id.as_str()],
            )?;
        }
        for date in &touched_dates {
            renumber_scope_date(&tx, GLOBAL_WORKSPACE_KEY, date)?;
            cleanup_singleton_groups(&tx, GLOBAL_WORKSPACE_KEY, date)?;
        }
        tx.commit()?;
        Ok(rows.len())
    }
}

#[cfg(test)]
mod tests;

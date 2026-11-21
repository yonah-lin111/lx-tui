//! Todo 跨作用域迁移与批量作用域清理操作。
//!
//! 复用 `super` 的 `RESTORE_OFFSET`、`renumber_scope_date` 与 `cleanup_singleton_groups`，
//! 确保所有跨作用域读写都不破坏 `UNIQUE(workspace_key, entry_date, position)` 与聚合组连续/非单成员不变量。

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{OptionalExtension, params};

use super::{
    GLOBAL_WORKSPACE_KEY, RESTORE_OFFSET, cleanup_singleton_groups, renumber_scope_date,
    resolve_collision_group_id,
};
use crate::db::{Database, Result, now_ms};

struct PendingScopeMove {
    id: String,
    src_key: String,
    entry_date: String,
    group_id: Option<String>,
}

/// 读取指定作用域下全部非空 `group_id`（跨全日期），用于跨作用域迁移碰撞检测。
fn collect_scope_group_ids(
    tx: &rusqlite::Transaction<'_>,
    workspace_key: &str,
) -> Result<BTreeSet<String>> {
    let mut stmt = tx.prepare(
        "SELECT DISTINCT group_id FROM todo
         WHERE workspace_key = ?1 AND group_id IS NOT NULL AND group_id != ''",
    )?;
    let mapped = stmt.query_map(params![workspace_key], |row| row.get::<_, String>(0))?;
    Ok(mapped.collect::<rusqlite::Result<BTreeSet<_>>>()?)
}

impl Database {
    /// 将指定的一条或多条 Todo 移动到目标作用域，保留各自 `entry_date`
    /// 并追加到目标作用域该日期的列表末尾。
    ///
    /// - `detach_group = true`（单条移动）：将移动记录的 `group_id` 置 `NULL`；
    /// - `detach_group = false`（整组移动）：保留批内同组归属与相对顺序；若目标作用域已存在
    ///   同 `group_id` 或源作用域仍有未迁出的同组成员（部分拆组），则将该批次的 `group_id`
    ///   确定性重映射为无冲突新 ID，避免跨组/跨日期/混合状态误合并。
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
        let mut seen_ids: HashSet<String> = HashSet::with_capacity(ids.len());
        let mut moves: Vec<PendingScopeMove> = Vec::with_capacity(ids.len());
        for id in ids {
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let row: Option<(String, String, Option<String>)> = tx
                .query_row(
                    "SELECT workspace_key, entry_date, group_id FROM todo WHERE id = ?1",
                    params![id.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((src_key, entry_date, group_id)) = row else {
                continue;
            };
            if src_key == target_workspace_key {
                continue;
            }
            moves.push(PendingScopeMove {
                id: id.clone(),
                src_key,
                entry_date,
                group_id: group_id.filter(|gid| !gid.is_empty()),
            });
        }
        if moves.is_empty() {
            return Ok(());
        }

        let resolved_groups: Vec<Option<String>> = if detach_group {
            vec![None; moves.len()]
        } else {
            let target_gids = collect_scope_group_ids(&tx, target_workspace_key)?;
            let mut occupied = target_gids.clone();
            let mut claimed_target_gids = target_gids;
            let moving_id_set: HashSet<&str> = moves.iter().map(|m| m.id.as_str()).collect();
            let src_keys: BTreeSet<&str> = moves.iter().map(|m| m.src_key.as_str()).collect();
            let mut remaining_src_gids: BTreeSet<(String, String)> = BTreeSet::new();
            for src_key in src_keys {
                let mut stmt = tx.prepare(
                    "SELECT id, group_id FROM todo
                     WHERE workspace_key = ?1 AND group_id IS NOT NULL AND group_id != ''",
                )?;
                let rows = stmt.query_map(params![src_key], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (row_id, gid) = row?;
                    occupied.insert(gid.clone());
                    if !moving_id_set.contains(row_id.as_str()) {
                        remaining_src_gids.insert((src_key.to_string(), gid));
                    }
                }
            }
            let mut remapped: HashMap<(String, String, String), String> = HashMap::new();
            let mut out = Vec::with_capacity(moves.len());
            for item in &moves {
                let Some(ref old_gid) = item.group_id else {
                    out.push(None);
                    continue;
                };
                let key = (
                    item.src_key.clone(),
                    item.entry_date.clone(),
                    old_gid.clone(),
                );
                let final_gid = if let Some(existing) = remapped.get(&key) {
                    existing.clone()
                } else {
                    let needs_remap = claimed_target_gids.contains(old_gid)
                        || remaining_src_gids.contains(&(item.src_key.clone(), old_gid.clone()));
                    let chosen = if needs_remap {
                        resolve_collision_group_id(old_gid, &mut occupied)
                    } else {
                        old_gid.clone()
                    };
                    claimed_target_gids.insert(chosen.clone());
                    remapped.insert(key, chosen.clone());
                    chosen
                };
                out.push(Some(final_gid));
            }
            out
        };

        let mut touched: BTreeSet<(String, String)> = BTreeSet::new();
        for (offset, (item, next_gid)) in moves.into_iter().zip(resolved_groups).enumerate() {
            touched.insert((item.src_key, item.entry_date.clone()));
            touched.insert((target_workspace_key.to_string(), item.entry_date));
            // 先落入 RESTORE_OFFSET + offset，避开目标作用域现有 position 唯一约束，
            // 随后的 renumber_scope_date 将其按相对顺序追加到目标日期末尾并归拢 0..n。
            let temp_pos = RESTORE_OFFSET + offset as i64;
            tx.execute(
                "UPDATE todo
                 SET workspace_key = ?1, group_id = ?2, position = ?3, updated_at_ms = ?4
                 WHERE id = ?5",
                params![
                    target_workspace_key,
                    next_gid.as_deref(),
                    temp_pos,
                    now,
                    item.id.as_str()
                ],
            )?;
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

    /// 将指定工作区下全部 Todo 按原 `entry_date` 追加移入 Global（`""`），保留各自组结构；
    /// 若 Global 已存在同名 `group_id`，则确定性重映射源组 ID 以避免跨组/跨日期/混合状态误合并。返回移动条数。
    pub fn move_all_scope_todos_to_global(&self, source_workspace_key: &str) -> Result<usize> {
        if source_workspace_key.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let tx = self.write_transaction()?;
        let rows: Vec<(String, String, Option<String>)> = {
            let mut stmt = tx.prepare(
                "SELECT id, entry_date, group_id FROM todo
                 WHERE workspace_key = ?1
                 ORDER BY entry_date ASC, position ASC, id ASC",
            )?;
            let mapped = stmt.query_map(params![source_workspace_key], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let global_gids = collect_scope_group_ids(&tx, GLOBAL_WORKSPACE_KEY)?;
        let mut occupied = global_gids.clone();
        for (_, _, gid_opt) in &rows {
            if let Some(gid) = gid_opt.as_deref().filter(|g| !g.is_empty()) {
                occupied.insert(gid.to_string());
            }
        }
        let mut claimed = global_gids;
        let mut remapped: HashMap<(String, String), String> = HashMap::new();

        let mut touched_dates: BTreeSet<String> = BTreeSet::new();
        let mut current_date: Option<String> = None;
        let mut offset_within_date: i64 = 0;
        for (id, entry_date, gid_opt) in &rows {
            if current_date.as_deref() != Some(entry_date.as_str()) {
                current_date = Some(entry_date.clone());
                offset_within_date = 0;
            }
            let temp_pos = RESTORE_OFFSET + offset_within_date;
            offset_within_date += 1;
            touched_dates.insert(entry_date.clone());
            let next_gid = gid_opt.as_deref().filter(|g| !g.is_empty()).map(|old_gid| {
                let key = (entry_date.clone(), old_gid.to_string());
                if let Some(existing) = remapped.get(&key) {
                    existing.clone()
                } else {
                    let chosen = if claimed.contains(old_gid) {
                        resolve_collision_group_id(old_gid, &mut occupied)
                    } else {
                        old_gid.to_string()
                    };
                    claimed.insert(chosen.clone());
                    remapped.insert(key, chosen.clone());
                    chosen
                }
            });
            tx.execute(
                "UPDATE todo
                 SET workspace_key = ?1, group_id = ?2, position = ?3, updated_at_ms = ?4
                 WHERE id = ?5",
                params![
                    GLOBAL_WORKSPACE_KEY,
                    next_gid.as_deref(),
                    temp_pos,
                    now,
                    id.as_str()
                ],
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

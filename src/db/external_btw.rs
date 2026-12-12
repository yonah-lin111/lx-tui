//! 右侧全局 BTW 外部 Agent / 工作区线程持久化（`external_btw_thread`）。
//!
//! 复用 `agent_session(source = 'btw')` 存储真实对话消息，避免重建既有 `agent_btw_thread`。

use rusqlite::{OptionalExtension, Row, params};

use super::{Database, Result, new_external_id, now_ms};

/// 全局 BTW 外部线程持久化记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalBtwThreadRecord {
    pub id: String,
    pub target_kind: String,
    pub target_session_id: String,
    pub workspace_key: String,
    pub child_session_id: String,
    pub context_origin: String,
    pub title: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn map_row(row: &Row<'_>) -> rusqlite::Result<ExternalBtwThreadRecord> {
    Ok(ExternalBtwThreadRecord {
        id: row.get(0)?,
        target_kind: row.get(1)?,
        target_session_id: row.get(2)?,
        workspace_key: row.get(3)?,
        child_session_id: row.get(4)?,
        context_origin: row.get(5)?,
        title: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

impl Database {
    /// 创建或更新一条外部 Agent / 工作区级全局 BTW 线程。
    pub fn upsert_external_btw_thread(
        &self,
        target_kind: &str,
        target_session_id: &str,
        workspace_key: &str,
        child_session_id: &str,
        context_origin: &str,
        title: &str,
    ) -> Result<ExternalBtwThreadRecord> {
        let tx = self.conn.unchecked_transaction()?;
        let ts = now_ms();
        if let Some(mut existing) = tx
            .query_row(
                "SELECT external_id, target_kind, target_session_id, workspace_key,
                        child_session_id, context_origin, title, created_at_ms, updated_at_ms
                 FROM external_btw_thread
                 WHERE child_session_id = ?1",
                params![child_session_id],
                map_row,
            )
            .optional()?
        {
            tx.execute(
                "UPDATE external_btw_thread
                 SET context_origin = ?1, title = ?2, updated_at_ms = ?3
                 WHERE external_id = ?4",
                params![context_origin, title, ts, existing.id],
            )?;
            tx.commit()?;
            existing.context_origin = context_origin.to_string();
            existing.title = title.to_string();
            existing.updated_at_ms = ts;
            return Ok(existing);
        }

        let id = new_external_id("ebtw");
        tx.execute(
            "INSERT INTO external_btw_thread
                (external_id, target_kind, target_session_id, workspace_key,
                 child_session_id, context_origin, title, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id,
                target_kind,
                target_session_id,
                workspace_key,
                child_session_id,
                context_origin,
                title,
                ts,
            ],
        )?;
        tx.commit()?;
        Ok(ExternalBtwThreadRecord {
            id,
            target_kind: target_kind.to_string(),
            target_session_id: target_session_id.to_string(),
            workspace_key: workspace_key.to_string(),
            child_session_id: child_session_id.to_string(),
            context_origin: context_origin.to_string(),
            title: title.to_string(),
            created_at_ms: ts,
            updated_at_ms: ts,
        })
    }

    /// 列出指定 `(target_kind, target_session_id)` 的外部 BTW 历史线程（最新优先）。
    pub fn list_external_btw_by_target(
        &self,
        target_kind: &str,
        target_session_id: &str,
        limit: usize,
    ) -> Result<Vec<ExternalBtwThreadRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT external_id, target_kind, target_session_id, workspace_key,
                    child_session_id, context_origin, title, created_at_ms, updated_at_ms
             FROM external_btw_thread
             WHERE target_kind = ?1 AND target_session_id = ?2
             ORDER BY updated_at_ms DESC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![target_kind, target_session_id, limit.max(1) as i64],
            map_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 列出指定工作区下的全部外部/全局 BTW 线程（供 `[List]` 视图展示）。
    pub fn list_external_btw_by_workspace(
        &self,
        workspace_key: &str,
        limit: usize,
    ) -> Result<Vec<ExternalBtwThreadRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT external_id, target_kind, target_session_id, workspace_key,
                    child_session_id, context_origin, title, created_at_ms, updated_at_ms
             FROM external_btw_thread
             WHERE workspace_key = ?1
             ORDER BY updated_at_ms DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![workspace_key, limit.max(1) as i64], map_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

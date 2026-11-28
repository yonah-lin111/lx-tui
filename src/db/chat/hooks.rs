//! Agent 运行时 Hook 事件与上下文注入持久化（`agent_hook_event`）。
//!
//! 约束：
//! - 全部查询以 `workspace + session_id` 双条件校验归属；
//! - `sequence` 由 [`super::next_session_sequence`] 统一取号，与消息/提示/compact/切换共用编号空间；
//! - 不递增 `agent_session.revision`，避免打断在途 `/rewind` / `/compact` 的 CAS。

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 一条已持久化的 Hook 事件记录（用于时间线卡片回放与详情恢复）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEventRecord {
    pub id: String,
    pub session_id: String,
    pub sequence: i64,
    pub event_name: String,
    pub handler_type: String,
    pub source: String,
    pub source_label: String,
    pub status: String,
    pub status_message: Option<String>,
    pub summary_text: String,
    pub entries_json: String,
    pub injected_context: Option<String>,
    pub visible: bool,
    pub duration_ms: u64,
    pub created_at_ms: i64,
}

/// 写入 `agent_hook_event` 的输入载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEventInsert {
    pub session_id: String,
    pub event_name: String,
    pub handler_type: String,
    pub source: String,
    pub source_label: String,
    pub status: String,
    pub status_message: Option<String>,
    pub summary_text: String,
    pub entries_json: String,
    pub injected_context: Option<String>,
    pub visible: bool,
    pub duration_ms: u64,
}

/// 供 `chat::context` 装配的 Hook 上下文记录（不区分 `visible`，仅看非空 `injected_context`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookContextRecord {
    pub sequence: i64,
    pub event_name: String,
    pub injected_context: String,
}

impl Database {
    /// 写入一条 Hook 事件并分配会话联合 `sequence`。
    pub fn insert_hook_event(
        &self,
        workspace: &Path,
        input: &HookEventInsert,
    ) -> Result<HookEventRecord> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![input.session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }

        let sequence = super::next_session_sequence(&transaction, &input.session_id)?;
        let external_id = new_external_id("hook");
        let created_at_ms = now_ms();
        let visible_int: i64 = if input.visible { 1 } else { 0 };
        let duration_i64 = i64::try_from(input.duration_ms).unwrap_or(i64::MAX);

        transaction.execute(
            r#"INSERT INTO agent_hook_event
                   (external_id, session_id, sequence, event_name, handler_type, source,
                    source_label, status, status_message, summary_text, entries_json,
                    injected_context, visible, duration_ms, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"#,
            params![
                external_id,
                input.session_id,
                sequence,
                input.event_name,
                input.handler_type,
                input.source,
                input.source_label,
                input.status,
                input.status_message,
                input.summary_text,
                input.entries_json,
                input.injected_context,
                visible_int,
                duration_i64,
                created_at_ms,
            ],
        )?;
        transaction.commit()?;

        Ok(HookEventRecord {
            id: external_id,
            session_id: input.session_id.clone(),
            sequence,
            event_name: input.event_name.clone(),
            handler_type: input.handler_type.clone(),
            source: input.source.clone(),
            source_label: input.source_label.clone(),
            status: input.status.clone(),
            status_message: input.status_message.clone(),
            summary_text: input.summary_text.clone(),
            entries_json: input.entries_json.clone(),
            injected_context: input.injected_context.clone(),
            visible: input.visible,
            duration_ms: input.duration_ms,
            created_at_ms,
        })
    }

    /// 按 `sequence` 升序加载会话的全部 Hook 事件（含 `visible = 0` 上下文）。
    pub fn load_hook_events(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Vec<HookEventRecord>> {
        if !self.session_owned_in_workspace(workspace, session_id)? {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, session_id, sequence, event_name, handler_type, source,
                      source_label, status, status_message, summary_text, entries_json,
                      injected_context, visible, duration_ms, created_at_ms
               FROM agent_hook_event
               WHERE session_id = ?1
               ORDER BY sequence ASC, id ASC"#,
        )?;
        let rows = statement.query_map(params![session_id], read_hook_event)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 按 `sequence` 升序加载会话的可见 Hook 卡片记录（`visible = 1`）。
    pub fn load_visible_hook_events(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Vec<HookEventRecord>> {
        if !self.session_owned_in_workspace(workspace, session_id)? {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, session_id, sequence, event_name, handler_type, source,
                      source_label, status, status_message, summary_text, entries_json,
                      injected_context, visible, duration_ms, created_at_ms
               FROM agent_hook_event
               WHERE session_id = ?1 AND visible = 1
               ORDER BY sequence ASC, id ASC"#,
        )?;
        let rows = statement.query_map(params![session_id], read_hook_event)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 加载会话中携带非空 `injected_context` 的记录（供 `/resume` 与模型上下文装配）。
    pub fn load_hook_contexts(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Vec<HookContextRecord>> {
        if !self.session_owned_in_workspace(workspace, session_id)? {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            r#"SELECT sequence, event_name, injected_context
               FROM agent_hook_event
               WHERE session_id = ?1
                 AND injected_context IS NOT NULL
                 AND TRIM(injected_context) <> ''
               ORDER BY sequence ASC, id ASC"#,
        )?;
        let rows = statement.query_map(params![session_id], |row| {
            Ok(HookContextRecord {
                sequence: row.get(0)?,
                event_name: row.get(1)?,
                injected_context: row.get(2)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    fn session_owned_in_workspace(&self, workspace: &Path, session_id: &str) -> Result<bool> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(false);
        };
        let owned: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        Ok(owned.is_some())
    }
}

/// 在 `/rewind` 事务中删除 `sequence >= min_sequence` 的 Hook 事件与上下文注入记录。
pub(super) fn delete_hook_events_from_sequence(
    transaction: &Connection,
    session_id: &str,
    min_sequence: i64,
) -> Result<()> {
    transaction.execute(
        "DELETE FROM agent_hook_event WHERE session_id = ?1 AND sequence >= ?2",
        params![session_id, min_sequence],
    )?;
    Ok(())
}

fn read_hook_event(row: &Row<'_>) -> rusqlite::Result<HookEventRecord> {
    let visible_int: i64 = row.get(12)?;
    let duration_raw: i64 = row.get(13)?;
    Ok(HookEventRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        sequence: row.get(2)?,
        event_name: row.get(3)?,
        handler_type: row.get(4)?,
        source: row.get(5)?,
        source_label: row.get(6)?,
        status: row.get(7)?,
        status_message: row.get(8)?,
        summary_text: row.get(9)?,
        entries_json: row.get(10)?,
        injected_context: row.get(11)?,
        visible: visible_int != 0,
        duration_ms: u64::try_from(duration_raw).unwrap_or(0),
        created_at_ms: row.get(14)?,
    })
}

#[cfg(test)]
mod tests;

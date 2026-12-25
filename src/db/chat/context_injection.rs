//! 上下文注入持久化（`agent_context_injection`）：
//!
//! 1. 轮中工具边界内联记录（`message_id = Some, position = Some, sequence = None`）：
//!    挂在正在执行的助手消息内部，与 `part`/`tool`/`hook` 共用 `position` 编号空间；
//! 2. 空闲/轮末独立时间线记录（`message_id = None, position = None, sequence = Some`）：
//!    用户空闲态或主轮刚封口时手动停止 Subagent/External 或取消 Preview，立即在消息列表末尾展示，
//!    并在下一条用户消息之前自动合并连续多次变更到同一张卡片。

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 一条已持久化的轮中上下文注入记录（内联在助手消息步骤中）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextInjectionRecord {
    pub id: String,
    pub message_id: String,
    pub position: i64,
    pub content: String,
    pub created_at_ms: i64,
}

/// 一条已持久化的独立时间线上下文注入记录（空闲或轮末立即落盘，按 `sequence` 排序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneContextInjectionRecord {
    pub id: String,
    pub sequence: i64,
    pub content: String,
    pub created_at_ms: i64,
}

impl Database {
    /// 在指定助手消息的下一个空闲 `position` 上落盘一条轮中上下文注入记录。
    pub fn append_context_injection(
        &self,
        workspace: &Path,
        session_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<ContextInjectionRecord> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(DbError::InvalidDraft);
        }
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<i64> = transaction
            .query_row(
                r#"SELECT m.id
                   FROM agent_message m
                   JOIN agent_session s ON s.external_id = m.session_id
                   WHERE m.external_id = ?1 AND m.session_id = ?2 AND s.workspace_id = ?3"#,
                params![message_id, session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        let position: i64 = transaction.query_row(
            r#"SELECT COALESCE(MAX(position) + 1, 0) FROM (
                   SELECT position FROM agent_message_part WHERE message_id = ?1
                   UNION ALL
                   SELECT position FROM agent_tool_call WHERE message_id = ?1
                   UNION ALL
                   SELECT step_position AS position FROM agent_hook_event
                   WHERE message_id = ?1 AND step_position IS NOT NULL
                   UNION ALL
                   SELECT position FROM agent_context_injection
                   WHERE message_id = ?1 AND position IS NOT NULL
               )"#,
            params![message_id],
            |row| row.get(0),
        )?;
        let id = new_external_id("ctxinj");
        let created_at_ms = now_ms();
        transaction.execute(
            r#"INSERT INTO agent_context_injection
                   (id, session_id, message_id, position, sequence, content, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)"#,
            params![id, session_id, message_id, position, trimmed, created_at_ms],
        )?;
        transaction.commit()?;
        Ok(ContextInjectionRecord {
            id,
            message_id: message_id.to_string(),
            position,
            content: trimmed.to_string(),
            created_at_ms,
        })
    }

    /// 空闲或轮末写入独立时间线上下文注入记录：
    /// 若末尾已有一条独立注入且其后尚未发出新的 `agent_message`，则原位合并到同一张卡片；
    /// 否则分配新的 `sequence` 追加一条。
    pub fn upsert_standalone_context_injection(
        &self,
        workspace: &Path,
        session_id: &str,
        new_xml: &str,
    ) -> Result<StandaloneContextInjectionRecord> {
        let trimmed = new_xml.trim();
        if trimmed.is_empty() {
            return Err(DbError::InvalidDraft);
        }
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        let latest_msg_seq: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(sequence), -1) FROM agent_message WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        let latest_standalone: Option<(String, i64, String)> = transaction
            .query_row(
                r#"SELECT id, sequence, content
                   FROM agent_context_injection
                   WHERE session_id = ?1 AND message_id IS NULL AND sequence IS NOT NULL
                   ORDER BY sequence DESC
                   LIMIT 1"#,
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        let now = now_ms();
        if let Some((existing_id, existing_seq, existing_content)) = latest_standalone
            && existing_seq > latest_msg_seq
            && is_reviews_only_xml(&existing_content) == is_reviews_only_xml(trimmed)
        {
            let merged = merge_context_injection_xml(&existing_content, trimmed);
            transaction.execute(
                "UPDATE agent_context_injection SET content = ?1, created_at_ms = ?2 WHERE id = ?3",
                params![merged, now, existing_id],
            )?;
            transaction.commit()?;
            return Ok(StandaloneContextInjectionRecord {
                id: existing_id,
                sequence: existing_seq,
                content: merged,
                created_at_ms: now,
            });
        }

        let sequence = super::next_session_sequence(&transaction, session_id)?;
        let id = new_external_id("ctxinj");
        transaction.execute(
            r#"INSERT INTO agent_context_injection
                   (id, session_id, message_id, position, sequence, content, created_at_ms)
               VALUES (?1, ?2, NULL, NULL, ?3, ?4, ?5)"#,
            params![id, session_id, sequence, trimmed, now],
        )?;
        transaction.commit()?;
        Ok(StandaloneContextInjectionRecord {
            id,
            sequence,
            content: trimmed.to_string(),
            created_at_ms: now,
        })
    }

    /// 读取指定会话全部独立时间线上下文注入记录（按 `sequence` 升序）。
    pub fn load_standalone_context_injections(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Vec<StandaloneContextInjectionRecord>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(Vec::new());
        };
        let owned: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            r#"SELECT id, sequence, content, created_at_ms
               FROM agent_context_injection
               WHERE session_id = ?1 AND message_id IS NULL AND sequence IS NOT NULL
               ORDER BY sequence"#,
        )?;
        let rows = statement.query_map(params![session_id], |row| {
            Ok(StandaloneContextInjectionRecord {
                id: row.get(0)?,
                sequence: row.get(1)?,
                content: row.get(2)?,
                created_at_ms: row.get(3)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }
}

/// 在 `/rewind` 事务中清理 `sequence >= min_sequence` 的独立时间线上下文注入记录。
pub(super) fn delete_context_injections_from_sequence(
    transaction: &Connection,
    session_id: &str,
    min_sequence: i64,
) -> Result<()> {
    transaction.execute(
        "DELETE FROM agent_context_injection WHERE session_id = ?1 AND message_id IS NULL AND sequence >= ?2",
        params![session_id, min_sequence],
    )?;
    Ok(())
}

/// 在 `/fork` 事务中复制边界内的轮中内联注入（按 `message_ids` 映射）与独立时间线注入（`start_seq <= sequence < boundary`）。
pub(super) fn copy_context_injections_for_fork(
    transaction: &Connection,
    new_session_id: &str,
    source_session: &str,
    message_ids: &HashMap<String, String>,
    start_seq: i64,
    boundary: i64,
) -> Result<()> {
    for (old_msg_id, new_msg_id) in message_ids {
        let mut stmt = transaction.prepare(
            r#"SELECT position, content, created_at_ms
               FROM agent_context_injection
               WHERE session_id = ?1 AND message_id = ?2 AND position IS NOT NULL
               ORDER BY position"#,
        )?;
        let rows: Vec<(i64, String, i64)> = stmt
            .query_map(params![source_session, old_msg_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (position, content, created_at_ms) in rows {
            transaction.execute(
                r#"INSERT INTO agent_context_injection
                       (id, session_id, message_id, position, sequence, content, created_at_ms)
                   VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)"#,
                params![
                    new_external_id("ctxinj"),
                    new_session_id,
                    new_msg_id,
                    position,
                    content,
                    created_at_ms,
                ],
            )?;
        }
    }
    let mut standalone_stmt = transaction.prepare(
        r#"SELECT sequence, content, created_at_ms
           FROM agent_context_injection
           WHERE session_id = ?1 AND message_id IS NULL
             AND sequence IS NOT NULL AND sequence >= ?2 AND sequence < ?3
           ORDER BY sequence"#,
    )?;
    let standalone_rows: Vec<(i64, String, i64)> = standalone_stmt
        .query_map(params![source_session, start_seq, boundary], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (sequence, content, created_at_ms) in standalone_rows {
        transaction.execute(
            r#"INSERT INTO agent_context_injection
                   (id, session_id, message_id, position, sequence, content, created_at_ms)
               VALUES (?1, ?2, NULL, NULL, ?3, ?4, ?5)"#,
            params![
                new_external_id("ctxinj"),
                new_session_id,
                sequence,
                content,
                created_at_ms,
            ],
        )?;
    }
    Ok(())
}

/// 按会话一次性批量读取全部轮中内联上下文注入记录并按 `message_id` 分组（按 `position` 升序）。
pub(super) fn load_context_injections_by_session(
    conn: &Connection,
    session_id: &str,
) -> Result<HashMap<String, Vec<ContextInjectionRecord>>> {
    let mut statement = conn.prepare(
        r#"SELECT id, message_id, position, content, created_at_ms
           FROM agent_context_injection
           WHERE session_id = ?1 AND message_id IS NOT NULL AND position IS NOT NULL
           ORDER BY message_id, position"#,
    )?;
    let mut by_message: HashMap<String, Vec<ContextInjectionRecord>> = HashMap::new();
    let rows = statement.query_map(params![session_id], |row| {
        Ok(ContextInjectionRecord {
            id: row.get(0)?,
            message_id: row.get(1)?,
            position: row.get(2)?,
            content: row.get(3)?,
            created_at_ms: row.get(4)?,
        })
    })?;
    for row in rows {
        let record = row?;
        by_message
            .entry(record.message_id.clone())
            .or_default()
            .push(record);
    }
    Ok(by_message)
}

/// 仅含 `<reviews>` 块的独立注入不与其他类型合并，确保始终以 `◆ Code review` 卡片常显且可点击跳转。
fn is_reviews_only_xml(xml: &str) -> bool {
    extract_inner_xml(xml, "reviews").is_some()
        && extract_inner_xml(xml, "previews").is_none()
        && extract_inner_xml(xml, "subagents").is_none()
        && extract_inner_xml(xml, "external_agents").is_none()
}

/// 合并两段 `<turn_context><runtime_context>` XML 块，按 `previews` / `subagents` / `external_agents` / `reviews`
/// 分组并逐行去重保序。
pub(crate) fn merge_context_injection_xml(existing: &str, incoming: &str) -> String {
    let mut blocks = Vec::new();
    for tag in ["previews", "subagents", "external_agents", "reviews"] {
        let mut lines: Vec<String> = Vec::new();
        for source in [existing, incoming] {
            if let Some(inner) = extract_inner_xml(source, tag) {
                for line in inner.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    if !lines.iter().any(|seen| seen == line) {
                        lines.push(line.to_string());
                    }
                }
            }
        }
        if !lines.is_empty() {
            blocks.push(format!("<{tag}>\n{}\n</{tag}>", lines.join("\n")));
        }
    }
    if blocks.is_empty() {
        return incoming.trim().to_string();
    }
    format!(
        "<turn_context>\n<runtime_context>\n{}\n</runtime_context>\n</turn_context>",
        blocks.join("\n")
    )
}

fn extract_inner_xml<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end_rel = text[start..].find(&close)?;
    Some(text[start..start + end_rel].trim())
}

#[cfg(test)]
mod tests;

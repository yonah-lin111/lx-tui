//! 轮中工具边界上下文注入持久化（`agent_context_injection`）。
//!
//! 职责：
//! - 当主 Agent 正在工作时，用户手动停止 Subagent/External 或取消 Preview 会在下一工具边界注入状态更新；
//! - 该记录按 `(message_id, position)` 与 `agent_message_part` / `agent_tool_call` / `agent_hook_event`
//!   共用消息内步进编号空间，确保直播、Daemon 重载与 `/resume` 均稳定显示在触发它的工具调用之后。

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 一条已持久化的轮中上下文注入记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextInjectionRecord {
    pub id: String,
    pub message_id: String,
    pub position: i64,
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
                   SELECT position FROM agent_context_injection WHERE message_id = ?1
               )"#,
            params![message_id],
            |row| row.get(0),
        )?;
        let id = new_external_id("ctxinj");
        let created_at_ms = now_ms();
        transaction.execute(
            r#"INSERT INTO agent_context_injection
                   (id, session_id, message_id, position, content, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)"#,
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
}

/// 按会话一次性批量读取全部轮中上下文注入记录并按 `message_id` 分组（按 `position` 升序）。
pub(super) fn load_context_injections_by_session(
    conn: &Connection,
    session_id: &str,
) -> Result<HashMap<String, Vec<ContextInjectionRecord>>> {
    let mut statement = conn.prepare(
        r#"SELECT id, message_id, position, content, created_at_ms
           FROM agent_context_injection
           WHERE session_id = ?1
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::chat::{ModelSnapshot, ToolCallRecord};

    #[test]
    fn append_and_reload_context_injection_respects_step_position_space() {
        let dir = std::env::temp_dir().join(format!(
            "lx-ctxinj-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let db_path = dir.join("lx.db");
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).expect("ws dir");
        let db = Database::open(&db_path).expect("open db");
        db.ensure_workspace(&ws).expect("ensure ws");

        let model = ModelSnapshot {
            provider: "openai".into(),
            model: "gpt-5".into(),
            variant: None,
        };
        let committed = db
            .begin_turn(&ws, None, "run tools", &model)
            .expect("begin turn");
        let _ticket = db
            .begin_tool_call(
                &ws,
                &committed.session_id,
                &committed.assistant_message_id,
                "call-1",
                "read",
                r#"{"path":"a.rs"}"#,
            )
            .expect("begin tool");

        let xml = "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";
        let rec = db
            .append_context_injection(
                &ws,
                &committed.session_id,
                &committed.assistant_message_id,
                xml,
            )
            .expect("append context injection");
        assert_eq!(
            rec.position, 1,
            "position 0 被 call-1 占用，注入应落在 position 1"
        );
        assert!(rec.id.starts_with("ctxinj-"));

        let messages = db
            .load_chat_session(&ws, &committed.session_id)
            .expect("load")
            .expect("session");
        let asst = messages
            .iter()
            .find(|m| m.external_id == committed.assistant_message_id)
            .expect("assistant");
        let tool_positions: Vec<i64> = asst
            .tools
            .iter()
            .map(|t: &ToolCallRecord| t.position)
            .collect();
        assert_eq!(tool_positions, vec![0]);
        assert_eq!(asst.context_injections.len(), 1);
        assert_eq!(asst.context_injections[0].id, rec.id);
        assert_eq!(asst.context_injections[0].position, 1);
        assert_eq!(asst.context_injections[0].content, xml);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

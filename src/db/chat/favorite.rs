//! 会话列表与收藏查询（从 `db/chat/mod.rs` 拆分，保持单文件 ≤ 1000 行）。

use std::path::Path;

use rusqlite::params;

use super::{Database, DbError, Result, SESSION_PAGE_SIZE, SessionSummary};

impl Database {
    /// 工作区下的会话列表（最近活动在前、同毫秒按 id 倒序）；分页读取。
    pub fn list_chat_sessions(
        &self,
        workspace: &Path,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<SessionSummary>> {
        let Some(external) = self.workspace_external_id(workspace)? else {
            return Ok(Vec::new());
        };
        let limit = limit.clamp(1, SESSION_PAGE_SIZE * 4) as i64;
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, title, first_user_message, model_provider, model_id, variant,
                      status, entry_mode, updated_at_ms, last_message_at_ms, total_input_tokens, total_output_tokens
               FROM agent_session
               WHERE workspace_id = ?1 AND source = 'native'
               ORDER BY updated_at_ms DESC, id DESC
               LIMIT ?2 OFFSET ?3"#,
        )?;
        let rows = statement.query_map(params![external, limit, offset as i64], |row| {
            Ok(SessionSummary {
                external_id: row.get(0)?,
                title: row.get(1)?,
                first_user_message: row.get(2)?,
                model_provider: row.get(3)?,
                model_id: row.get(4)?,
                variant: row.get(5)?,
                status: row.get(6)?,
                entry_mode: row.get(7)?,
                updated_at_ms: row.get(8)?,
                last_message_at_ms: row.get(9)?,
                total_input_tokens: row.get(10)?,
                total_output_tokens: row.get(11)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }
}

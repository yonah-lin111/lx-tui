//! 会话列表与收藏持久化（从 `db/chat/mod.rs` 拆分，保持单文件 ≤ 1000 行）。

use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::{Database, DbError, Result, SESSION_PAGE_SIZE, SessionSummary, now_ms};

/// 会话收藏切换后的持久化状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionFavoriteState {
    pub is_favorite: bool,
    pub favorited_at_ms: Option<i64>,
}

impl Database {
    /// 工作区下的会话列表（收藏置顶，组内最近活动在前、同毫秒按 id 倒序）；分页读取。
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
                      status, entry_mode, updated_at_ms, last_message_at_ms, total_input_tokens,
                      total_output_tokens, is_favorite, favorited_at_ms
               FROM agent_session
               WHERE workspace_id = ?1 AND source = 'native'
               ORDER BY is_favorite DESC, updated_at_ms DESC, id DESC
               LIMIT ?2 OFFSET ?3"#,
        )?;
        let rows = statement.query_map(params![external, limit, offset as i64], |row| {
            let fav: i64 = row.get(12)?;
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
                is_favorite: fav != 0,
                favorited_at_ms: row.get(13)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 切换（`target == None`）或显式设置本地会话的收藏状态；不刷新 `updated_at_ms`。
    ///
    /// 仅对同工作区且 `source = 'native'` 的主会话生效；不存在或跨工作区返回 `Ok(None)`。
    pub fn set_session_favorite(
        &self,
        workspace: &Path,
        session_id: &str,
        target: Option<bool>,
    ) -> Result<Option<SessionFavoriteState>> {
        let Some(ws_ext) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        let tx = self.write_transaction()?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT is_favorite FROM agent_session
                 WHERE external_id = ?1 AND workspace_id = ?2 AND source = 'native'",
                params![session_id, ws_ext],
                |row| row.get(0),
            )
            .optional()?;
        let Some(cur) = current else {
            return Ok(None);
        };
        let next = target.unwrap_or(cur == 0);
        let fav_at = next.then(now_ms);
        tx.execute(
            "UPDATE agent_session
             SET is_favorite = ?1, favorited_at_ms = ?2
             WHERE external_id = ?3 AND workspace_id = ?4",
            params![i64::from(next), fav_at, session_id, ws_ext],
        )?;
        tx.commit()?;
        Ok(Some(SessionFavoriteState {
            is_favorite: next,
            favorited_at_ms: fav_at,
        }))
    }
}

#[cfg(test)]
mod tests;

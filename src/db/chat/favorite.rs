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
mod tests {
    use std::path::Path;

    use super::*;
    use crate::db::chat::ModelSnapshot;

    fn model() -> ModelSnapshot {
        ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        }
    }

    #[test]
    fn toggle_favorite_preserves_updated_at_ms_and_sorts_favorites_first() {
        let db = Database::open_in_memory().expect("db");
        let ws = Path::new("/tmp/ws-fav");
        db.ensure_workspace(ws).expect("ws");

        let s1 = db
            .begin_turn(ws, None, "first session", &model())
            .expect("s1")
            .session_id;
        let s2 = db
            .begin_turn(ws, None, "second session", &model())
            .expect("s2")
            .session_id;
        // 显式拉大时间戳，保证未收藏时 s2 排在 s1 之前。
        db.conn
            .execute(
                "UPDATE agent_session SET updated_at_ms = 1000 WHERE external_id = ?1",
                params![s1],
            )
            .expect("ts1");
        db.conn
            .execute(
                "UPDATE agent_session SET updated_at_ms = 2000 WHERE external_id = ?1",
                params![s2],
            )
            .expect("ts2");

        let before = db.list_chat_sessions(ws, 0, 10).expect("list before");
        assert_eq!(before[0].external_id, s2);
        assert_eq!(before[1].external_id, s1);
        assert!(!before[1].is_favorite);

        // 收藏旧会话 s1：s1 应置顶且 updated_at_ms 保持 1000 不变。
        let toggled = db
            .set_session_favorite(ws, &s1, None)
            .expect("toggle on")
            .expect("found");
        assert!(toggled.is_favorite);
        assert!(toggled.favorited_at_ms.is_some());

        let after = db.list_chat_sessions(ws, 0, 10).expect("list after");
        assert_eq!(after[0].external_id, s1);
        assert!(after[0].is_favorite);
        assert_eq!(after[0].updated_at_ms, 1000, "收藏不得刷新 updated_at_ms");
        assert_eq!(after[1].external_id, s2);
        assert!(!after[1].is_favorite);

        // 再次切换取消收藏：恢复按 updated_at_ms 倒序。
        let untoggled = db
            .set_session_favorite(ws, &s1, None)
            .expect("toggle off")
            .expect("found");
        assert!(!untoggled.is_favorite);
        assert!(untoggled.favorited_at_ms.is_none());

        let restored = db.list_chat_sessions(ws, 0, 10).expect("list restored");
        assert_eq!(restored[0].external_id, s2);
        assert_eq!(restored[1].external_id, s1);
    }

    #[test]
    fn list_chat_sessions_returns_favorites_before_recent_within_page_limit() {
        let db = Database::open_in_memory().expect("db");
        let ws = Path::new("/tmp/ws-page");
        db.ensure_workspace(ws).expect("ws");

        let oldest = db
            .begin_turn(ws, None, "oldest fav", &model())
            .expect("oldest")
            .session_id;
        db.conn
            .execute(
                "UPDATE agent_session SET updated_at_ms = 100 WHERE external_id = ?1",
                params![oldest],
            )
            .expect("ts");
        for i in 1..=5 {
            let sid = db
                .begin_turn(ws, None, &format!("recent {i}"), &model())
                .expect("recent")
                .session_id;
            db.conn
                .execute(
                    "UPDATE agent_session SET updated_at_ms = ?1 WHERE external_id = ?2",
                    params![1000 + i * 10, sid],
                )
                .expect("ts");
        }
        db.set_session_favorite(ws, &oldest, Some(true))
            .expect("fav");

        // 即使分页大小只有 2，最老的收藏会话仍排在第一页首位。
        let page = db.list_chat_sessions(ws, 0, 2).expect("page");
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].external_id, oldest);
        assert!(page[0].is_favorite);
    }

    #[test]
    fn set_session_favorite_rejects_other_workspace_and_missing_session() {
        let db = Database::open_in_memory().expect("db");
        let ws_a = Path::new("/tmp/ws-a");
        let ws_b = Path::new("/tmp/ws-b");
        db.ensure_workspace(ws_a).expect("ws_a");
        db.ensure_workspace(ws_b).expect("ws_b");

        let sid = db
            .begin_turn(ws_a, None, "ws-a chat", &model())
            .expect("s")
            .session_id;
        assert_eq!(
            db.set_session_favorite(ws_b, &sid, Some(true))
                .expect("cross ws"),
            None
        );
        assert_eq!(
            db.set_session_favorite(ws_a, "missing-id", Some(true))
                .expect("missing"),
            None
        );
    }
}

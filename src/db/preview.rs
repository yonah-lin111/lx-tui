//! 右侧 Preview 面板项持久化（`agent_preview_item`）：按 `lx` `session_id` + `call_id` 绑定。
//!
//! 生命周期单向不可逆：`pending` → `submitted`（锁定只读）或 `cancelled`（只读）。

use rusqlite::{OptionalExtension, Row, params};

use super::{Database, DbError, Result, now_ms};

/// Preview 轮次状态（终态不可二次编辑）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewStatus {
    Pending,
    Submitted,
    Cancelled,
}

impl PreviewStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Submitted => "submitted",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "submitted" => Self::Submitted,
            "cancelled" => Self::Cancelled,
            _ => Self::Pending,
        }
    }

    pub const fn is_locked(self) -> bool {
        !matches!(self, Self::Pending)
    }
}

/// 单条落库的 Preview 轮次记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewItemRecord {
    pub id: i64,
    pub session_id: String,
    pub call_id: String,
    pub format: String,
    pub round_index: u32,
    pub title: String,
    pub payload_json: String,
    pub answers_json: Option<String>,
    pub status: PreviewStatus,
    pub created_at_ms: i64,
    pub submitted_at_ms: Option<i64>,
}

fn map_row(row: &Row<'_>) -> rusqlite::Result<PreviewItemRecord> {
    let round_raw: i64 = row.get(4)?;
    let status_raw: String = row.get(8)?;
    Ok(PreviewItemRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        call_id: row.get(2)?,
        format: row.get(3)?,
        round_index: u32::try_from(round_raw.max(1)).unwrap_or(1),
        title: row.get(5)?,
        payload_json: row.get(6)?,
        answers_json: row.get(7)?,
        status: PreviewStatus::from_db(&status_raw),
        created_at_ms: row.get(9)?,
        submitted_at_ms: row.get(10)?,
    })
}

/// 手动取消 Preview 轮次的哨兵 `submit_message_id`，防止后续普通消息 `/rewind` 误解锁手动取消项。
const MANUAL_CANCEL_SENTINEL: &str = "__manual_cancel__";

impl Database {
    /// 插入新的挂起 Preview 轮次；若同一 `call_id` 已存在则幂等返回原记录。
    pub fn insert_preview_pending(
        &self,
        session_id: &str,
        call_id: &str,
        format: &str,
        title: &str,
        payload_json: &str,
    ) -> Result<PreviewItemRecord> {
        let tx = self.write_transaction()?;
        if let Some(existing) = tx
            .query_row(
                "SELECT id, session_id, call_id, format, round_index, title, payload_json,
                        answers_json, status, created_at_ms, submitted_at_ms
                 FROM agent_preview_item
                 WHERE call_id = ?1",
                params![call_id],
                map_row,
            )
            .optional()?
        {
            tx.commit()?;
            return Ok(existing);
        }

        let created_at = now_ms();
        // 新轮次发布时，将同会话此前所有未作答的 `pending` 轮次原子作废为 `cancelled`。
        tx.execute(
            "UPDATE agent_preview_item
             SET status = 'cancelled', submitted_at_ms = COALESCE(submitted_at_ms, ?1)
             WHERE session_id = ?2 AND status = 'pending'",
            params![created_at, session_id],
        )?;
        let next_round: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(round_index), 0) + 1
                 FROM agent_preview_item
                 WHERE session_id = ?1",
                params![session_id],
                |row| row.get::<_, i64>(0),
            )?
            .max(1);
        tx.execute(
            "INSERT INTO agent_preview_item
                (session_id, call_id, format, round_index, title, payload_json, status, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
            params![
                session_id,
                call_id,
                format,
                next_round,
                title,
                payload_json,
                created_at
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(PreviewItemRecord {
            id,
            session_id: session_id.to_string(),
            call_id: call_id.to_string(),
            format: format.to_string(),
            round_index: u32::try_from(next_round).unwrap_or(1),
            title: title.to_string(),
            payload_json: payload_json.to_string(),
            answers_json: None,
            status: PreviewStatus::Pending,
            created_at_ms: created_at,
            submitted_at_ms: None,
        })
    }

    /// 原子提交并永久锁定只读（仅允许 `pending -> submitted`）；重复提交返回 `PreviewAlreadyLocked`。
    pub fn lock_preview_submitted(&self, call_id: &str, answers_json: &str) -> Result<i64> {
        let tx = self.write_transaction()?;
        let submitted_at = now_ms();
        let changed = tx.execute(
            "UPDATE agent_preview_item
             SET answers_json = ?1, status = 'submitted', submitted_at_ms = ?2
             WHERE call_id = ?3 AND status = 'pending'",
            params![answers_json, submitted_at, call_id],
        )?;
        if changed == 0 {
            return Err(DbError::PreviewAlreadyLocked);
        }
        tx.commit()?;
        Ok(submitted_at)
    }

    /// 将挂起中的 Preview 轮次标记为 `cancelled`（只读；标记哨兵值避免后续 `/rewind` 误解锁）。
    pub fn mark_preview_cancelled(&self, call_id: &str) -> Result<bool> {
        let tx = self.write_transaction()?;
        let changed = tx.execute(
            "UPDATE agent_preview_item
             SET status = 'cancelled',
                 submitted_at_ms = COALESCE(submitted_at_ms, ?1),
                 submit_message_id = ?2
             WHERE call_id = ?3 AND status = 'pending'",
            params![now_ms(), MANUAL_CANCEL_SENTINEL, call_id],
        )?;
        tx.commit()?;
        Ok(changed > 0)
    }

    /// 用户跳过挂起 Preview 直接发送普通消息时，将该会话所有 `pending` Preview 原子作废为 `cancelled`，
    /// 并绑定绕过消息的 `external_id` 到 `submit_message_id`（复用现有列、零 DB 迁移），
    /// 供 `/rewind` 撤回绕过消息时精确恢复回 `pending` 重新作答。
    pub fn cancel_pending_previews_by_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<usize> {
        let tx = self.write_transaction()?;
        let changed = tx.execute(
            "UPDATE agent_preview_item
             SET status = 'cancelled',
                 submitted_at_ms = COALESCE(submitted_at_ms, ?1),
                 submit_message_id = ?2
             WHERE session_id = ?3 AND status = 'pending'",
            params![now_ms(), message_id, session_id],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    /// 按创建时间顺序列出指定 `lx` 会话的全部 Preview 轮次。
    pub fn list_preview_items(&self, session_id: &str) -> Result<Vec<PreviewItemRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, call_id, format, round_index, title, payload_json,
                    answers_json, status, created_at_ms, submitted_at_ms
             FROM agent_preview_item
             WHERE session_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![session_id], map_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 启动恢复：把进程异常退出遗留的所有 `pending` Preview 批量转为 `cancelled`。
    pub fn recover_stale_preview_items(&self) -> Result<usize> {
        let tx = self.write_transaction()?;
        let changed = tx.execute(
            "UPDATE agent_preview_item
             SET status = 'cancelled', submitted_at_ms = COALESCE(submitted_at_ms, ?1)
             WHERE status = 'pending'",
            params![now_ms()],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    /// 为已提交的用户消息挂载结构化汇报卡片 JSON（用于 Preview 提交唤醒主会话）。
    pub fn attach_preview_report_to_message(
        &self,
        message_id: &str,
        report_json: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE agent_message SET subagent_report_json = ?1 WHERE external_id = ?2",
            params![report_json, message_id],
        )?;
        Ok(())
    }

    /// 将提交唤醒用户消息的 `external_id` 绑定到该会话最新一条未绑定的 `submitted` Preview，
    /// 供 `/rewind` 精确判断“仅提交轮次被撤回”并解锁回 `pending`。
    pub fn bind_preview_submit_message(&self, session_id: &str, message_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE agent_preview_item
             SET submit_message_id = ?1
             WHERE id = (
                 SELECT id FROM agent_preview_item
                 WHERE session_id = ?2 AND status = 'submitted' AND submit_message_id IS NULL
                 ORDER BY id DESC LIMIT 1
             )",
            params![message_id, session_id],
        )?;
        Ok(())
    }
}

/// 在 `/rewind` 事务中同步清理/解锁 `agent_preview_item`：
/// 1. 发布轮次对应的 `agent_tool_call` 已被级联删除 → 删除该 Preview 轮次；
/// 2. 发布轮次存活、但提交唤醒消息或跳过绕过消息已被删除 → 从 `submitted`/`cancelled` 解锁回 `pending`（保留 `answers_json` 供预填草稿）。
pub(crate) fn reconcile_preview_on_rewind(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
) -> Result<()> {
    tx.execute(
        "DELETE FROM agent_preview_item
         WHERE session_id = ?1
           AND NOT EXISTS (
               SELECT 1 FROM agent_tool_call tc
               WHERE tc.session_id = ?1 AND tc.call_id = agent_preview_item.call_id
           )",
        params![session_id],
    )?;
    tx.execute(
        "UPDATE agent_preview_item
         SET status = 'pending',
             submitted_at_ms = NULL,
             submit_message_id = NULL
         WHERE session_id = ?1
           AND status IN ('submitted', 'cancelled')
           AND (
               (submit_message_id IS NOT NULL
                   AND submit_message_id != ?2
                   AND NOT EXISTS (
                       SELECT 1 FROM agent_message m
                       WHERE m.session_id = ?1 AND m.external_id = agent_preview_item.submit_message_id
                   ))
               OR (submit_message_id IS NULL AND submitted_at_ms IS NOT NULL AND submitted_at_ms > COALESCE(
                   (SELECT MAX(created_at_ms) FROM agent_message WHERE session_id = ?1), 0
               ))
           )",
        params![session_id, MANUAL_CANCEL_SENTINEL],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;

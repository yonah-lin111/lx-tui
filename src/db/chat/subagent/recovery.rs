//! 子 agent 启动恢复：跨进程 session guard 隔离的子 turn 收敛与过期未投递报告静默清理。

use rusqlite::params;

use crate::db::{Database, DbError, Result, now_ms};

impl Database {
    /// 需要启动恢复的 `(parent_session_id, child_session_id)` 去重列表。
    ///
    /// 覆盖仍处于 `pending`/`running` 的子 agent、子会话仍留有 `streaming` 消息、
    /// 或输入队列仍留有 `running` 项的情况；调用方逐一取 `child_session_id` 跨进程锁后再收敛。
    pub fn subagent_sessions_needing_recovery(&self) -> Result<Vec<(String, String)>> {
        let mut statement = self.conn.prepare(
            r#"SELECT DISTINCT a.parent_session_id, a.child_session_id
               FROM agent_subagent a
               WHERE a.status IN ('pending', 'running')
                  OR EXISTS (
                      SELECT 1 FROM agent_message m
                      WHERE m.session_id = a.child_session_id AND m.status = 'streaming'
                  )
                  OR EXISTS (
                      SELECT 1 FROM agent_subagent_input i
                      WHERE i.agent_id = a.external_id AND i.status = 'running'
                  )
               ORDER BY a.parent_session_id, a.child_session_id"#,
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 按已取得跨进程锁的 `child_sessions` 列表收敛未完成子 agent：
    /// - `agent_subagent`: `pending`/`running` → `cancelled`
    /// - 子会话 `agent_message`: `streaming` → `interrupted`
    /// - `agent_subagent_input`: `running` → `interrupted`（保留 `queued` 输入不丢、不重跑）
    pub fn recover_running_subagents_for(&self, child_sessions: &[String]) -> Result<usize> {
        if child_sessions.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let mut updated = 0usize;
        for child_session in child_sessions {
            updated += transaction.execute(
                r#"UPDATE agent_subagent
                   SET status = 'cancelled', completed_at_ms = ?1, updated_at_ms = ?1
                   WHERE child_session_id = ?2 AND status IN ('pending', 'running')"#,
                params![now, child_session],
            )?;
            transaction.execute(
                r#"UPDATE agent_message
                   SET status = 'interrupted', completed_at_ms = ?1
                   WHERE status = 'streaming' AND session_id = ?2
                     AND session_id IN (SELECT child_session_id FROM agent_subagent)"#,
                params![now, child_session],
            )?;
            transaction.execute(
                r#"UPDATE agent_subagent_input
                   SET status = 'interrupted', completed_at_ms = ?1
                   WHERE status = 'running'
                     AND agent_id IN (
                         SELECT external_id FROM agent_subagent WHERE child_session_id = ?2
                     )"#,
                params![now, child_session],
            )?;
        }
        transaction.commit()?;
        Ok(updated)
    }

    /// 存在未投递子 agent 报告的父会话去重列表（含尚未同步到 `agent_subagent_report` 的旧记录）。
    pub fn parent_sessions_with_pending_reports(&self) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            r#"SELECT DISTINCT a.parent_session_id
               FROM agent_subagent a
               WHERE (a.report_delivered = 0 AND a.report_json IS NOT NULL AND a.report_json <> '')
                  OR EXISTS (
                      SELECT 1 FROM agent_subagent_report r
                      WHERE r.agent_id = a.external_id AND r.delivered_at_ms IS NULL
                  )
               ORDER BY a.parent_session_id"#,
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 为已取得跨进程父锁（且无存活子进程）的孤儿父会话静默完结历史未投递报告：
    /// 写入 `delivered_at_ms` 并同步 `agent_subagent.report_delivered = 1`，完整保留 `report_json` 供 UI 查阅。
    pub fn dismiss_stale_pending_reports_for_parents(
        &self,
        parent_sessions: &[String],
    ) -> Result<usize> {
        if parent_sessions.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let mut dismissed = 0usize;
        for parent_session in parent_sessions {
            let legacy_only = transaction.execute(
                r#"UPDATE agent_subagent
                   SET report_delivered = 1, updated_at_ms = ?1
                   WHERE parent_session_id = ?2
                     AND report_delivered = 0
                     AND report_json IS NOT NULL AND report_json <> ''
                     AND NOT EXISTS (
                         SELECT 1 FROM agent_subagent_report r
                         WHERE r.agent_id = agent_subagent.external_id
                     )"#,
                params![now, parent_session],
            )?;
            let dismissed_reports = transaction.execute(
                r#"UPDATE agent_subagent_report
                   SET delivered_at_ms = ?1
                   WHERE delivered_at_ms IS NULL
                     AND agent_id IN (
                         SELECT external_id FROM agent_subagent WHERE parent_session_id = ?2
                     )"#,
                params![now, parent_session],
            )?;
            if dismissed_reports > 0 {
                transaction.execute(
                    r#"UPDATE agent_subagent
                       SET report_delivered = 1, updated_at_ms = ?1
                       WHERE parent_session_id = ?2
                         AND report_delivered = 0
                         AND (
                             (report_json IS NOT NULL AND report_json <> '')
                             OR EXISTS (
                                 SELECT 1 FROM agent_subagent_report r
                                 WHERE r.agent_id = agent_subagent.external_id
                             )
                         )"#,
                    params![now, parent_session],
                )?;
            }
            dismissed += dismissed_reports + legacy_only;
        }
        transaction.commit()?;
        Ok(dismissed)
    }

    /// 启动恢复全库版本（供无需多实例锁的 DB 单元测试直接调用）。
    pub fn recover_running_subagents(&self) -> Result<usize> {
        let pairs = self.subagent_sessions_needing_recovery()?;
        let child_sessions: Vec<String> = pairs.into_iter().map(|(_, child)| child).collect();
        self.recover_running_subagents_for(&child_sessions)
    }
}

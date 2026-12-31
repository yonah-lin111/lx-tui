//! v60 迁移：为 `agent_session` 增量增加 `plan_doc_review_started`（0/1），
//! 显式持久化当前 Plan 段是否已进入文档审批流程。
//!
//! 增量单列升级，不重建表、不关闭外键、不改写 `agent_message` / `agent_build_review`；
//! 仅在旧库升级至 v60 时执行一次历史回填，正常重启受 `user_version` 门控不会重复覆盖。

use super::{Database, DbError, Result, column_exists, ensure_no_foreign_key_violation};

/// 校验既有 `agent_session.plan_doc_review_started` 列定义与取值是否与 v60 语义兼容。
fn validate_existing_plan_doc_review_column(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let mut stmt = tx.prepare("PRAGMA table_info(agent_session)")?;
    let mut found: Option<(String, i64, Option<String>)> = None;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == "plan_doc_review_started" {
            found = Some((
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ));
            break;
        }
    }
    drop(rows);
    drop(stmt);

    let Some((col_type, notnull, dflt_value)) = found else {
        return Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "missing plan_doc_review_started column after existence check",
        )));
    };
    let upper = col_type.trim().to_ascii_uppercase();
    if !(upper == "INTEGER" || upper == "INT") {
        return Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("incompatible plan_doc_review_started column type: {col_type}"),
        )));
    }
    if notnull != 1 {
        return Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "incompatible plan_doc_review_started column: must be NOT NULL",
        )));
    }
    if dflt_value.as_deref().map(str::trim) != Some("0") {
        return Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "incompatible plan_doc_review_started column default: {:?}",
                dflt_value
            ),
        )));
    }
    let table_sql: String = tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'agent_session'",
        [],
        |row| row.get(0),
    )?;
    let normalized_sql: String = table_sql
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if !normalized_sql.contains("check(plan_doc_review_startedin(0,1))") {
        return Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "incompatible plan_doc_review_started column: missing CHECK (plan_doc_review_started IN (0, 1))",
        )));
    }
    let invalid_rows: i64 = tx.query_row(
        "SELECT COUNT(*) FROM agent_session \
         WHERE plan_doc_review_started IS NULL \
            OR typeof(plan_doc_review_started) != 'integer' \
            OR plan_doc_review_started NOT IN (0, 1)",
        [],
        |row| row.get(0),
    )?;
    if invalid_rows > 0 {
        return Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid plan_doc_review_started values in {invalid_rows} session rows"),
        )));
    }
    Ok(())
}

impl Database {
    /// v60：为 `agent_session` 幂等增加 `plan_doc_review_started` 并执行一次性旧库初始化。
    pub(super) fn migrate_v60_plan_doc_review(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if column_exists(&transaction, "agent_session", "plan_doc_review_started")? {
            validate_existing_plan_doc_review_column(&transaction)?;
        } else {
            transaction.execute_batch(
                "ALTER TABLE agent_session ADD COLUMN plan_doc_review_started \
                 INTEGER NOT NULL DEFAULT 0 CHECK (plan_doc_review_started IN (0, 1));",
            )?;
        }
        // 一次性旧库初始化（详见 design §4.5）：
        // - Build 会话 / 仅绑定未提审 / 同 epoch 纯文字 pending -> 保持 0；
        // - Plan 同 epoch 文档 pending -> 置 1；
        // - Plan 无当前 pending，本段（或边界缺失无法归段时）存在文档审批记录 -> 置 1；
        // - 历史文档记录均早于最近一次可证实进入 Plan 的 epoch -> 保持 0。
        transaction.execute_batch(
            "UPDATE agent_session
             SET plan_doc_review_started = 1
             WHERE work_mode = 'plan'
               AND plan_doc_review_started = 0
               AND (
                 EXISTS (
                   SELECT 1
                   FROM agent_build_review AS r
                   WHERE r.session_id = agent_session.external_id
                     AND r.status = 'pending'
                     AND r.epoch = agent_session.work_mode_epoch
                     AND r.body_kind = 'documents'
                 )
                 OR (
                   NOT EXISTS (
                     SELECT 1
                     FROM agent_build_review AS r
                     WHERE r.session_id = agent_session.external_id
                       AND r.status = 'pending'
                       AND r.epoch = agent_session.work_mode_epoch
                       AND r.body_kind = 'proposal'
                   )
                   AND EXISTS (
                     SELECT 1
                     FROM agent_build_review AS r
                     WHERE r.session_id = agent_session.external_id
                       AND r.body_kind = 'documents'
                       AND r.epoch BETWEEN COALESCE((
                         SELECT MAX(w.epoch)
                         FROM agent_work_mode_switch AS w
                         WHERE w.session_id = agent_session.external_id
                           AND w.to_mode = 'plan'
                           AND w.epoch <= agent_session.work_mode_epoch
                       ), 0) AND agent_session.work_mode_epoch
                   )
                 )
               );",
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 60)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;

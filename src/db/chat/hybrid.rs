//! Hybrid 外部 Agent 运行实例持久化（`agent_external_run`）。
//!
//! 职责边界：
//! - 只负责 SQLite 读写与工作区/父会话归属校验，不感知 ACP 进程或事件循环；
//! - 支持跨重启 `/resume` 时按 `agent_id`（精确或唯一前缀）查找并恢复 `acp_session_id`；
//! - 会话加载/启动恢复时通过 `recover_stale_external_runs` 将遗留 `running` 修正为 `interrupted`、`idle` 收口为 `completed`。

use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::subagent::ensure_session_owned;
use crate::db::{Database, DbError, Result, now_ms};

/// 一条 Hybrid 外部 Agent 运行实例的持久化记录（对应 `agent_external_run`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalRunRecord {
    pub agent_id: String,
    pub workspace_id: String,
    pub parent_session_id: String,
    pub provider: String,
    pub acp_session_id: String,
    pub title: String,
    pub cwd: String,
    pub model: Option<String>,
    pub status: String,
    pub last_report: Option<String>,
    pub error_message: Option<String>,
    pub transcript_json: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub completed_at_ms: Option<i64>,
}

const SELECT_EXTERNAL_RUN_COLUMNS: &str =
    "agent_id, workspace_id, parent_session_id, provider, acp_session_id,
    title, cwd, model, status, last_report, error_message, transcript_json,
    created_at_ms, updated_at_ms, completed_at_ms";

fn read_external_run_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExternalRunRecord> {
    Ok(ExternalRunRecord {
        agent_id: row.get(0)?,
        workspace_id: row.get(1)?,
        parent_session_id: row.get(2)?,
        provider: row.get(3)?,
        acp_session_id: row.get(4)?,
        title: row.get(5)?,
        cwd: row.get(6)?,
        model: row.get(7)?,
        status: row.get(8)?,
        last_report: row.get(9)?,
        error_message: row.get(10)?,
        transcript_json: row.get(11)?,
        created_at_ms: row.get(12)?,
        updated_at_ms: row.get(13)?,
        completed_at_ms: row.get(14)?,
    })
}

impl Database {
    /// 写入或更新一条外部 Agent 运行记录；先校验工作区与父会话归属。
    pub fn upsert_external_run(&self, workspace: &Path, record: &ExternalRunRecord) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        ensure_session_owned(&transaction, &record.parent_session_id, &workspace_external)?;
        let transcript_json = if record.transcript_json.trim().is_empty() {
            "[]"
        } else {
            record.transcript_json.as_str()
        };
        transaction.execute(
            r#"INSERT INTO agent_external_run (
                   agent_id, workspace_id, parent_session_id, provider, acp_session_id,
                   title, cwd, model, status, last_report, error_message, transcript_json,
                   created_at_ms, updated_at_ms, completed_at_ms
               )
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
               ON CONFLICT(agent_id) DO UPDATE SET
                   acp_session_id  = excluded.acp_session_id,
                   title           = excluded.title,
                   cwd             = excluded.cwd,
                   model           = excluded.model,
                   status          = excluded.status,
                   last_report     = excluded.last_report,
                   error_message   = excluded.error_message,
                   transcript_json = excluded.transcript_json,
                   updated_at_ms   = excluded.updated_at_ms,
                   completed_at_ms = excluded.completed_at_ms
               WHERE agent_external_run.workspace_id = excluded.workspace_id
                 AND agent_external_run.parent_session_id = excluded.parent_session_id"#,
            params![
                record.agent_id,
                workspace_external,
                record.parent_session_id,
                record.provider,
                record.acp_session_id,
                record.title,
                record.cwd,
                record.model,
                record.status,
                record.last_report,
                record.error_message,
                transcript_json,
                record.created_at_ms,
                record.updated_at_ms,
                record.completed_at_ms,
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 更新指定外部 Agent 的运行状态、汇报、错误、记录流与完成时间戳。
    ///
    /// `last_report` / `transcript_json` 传 `None` 时保留库内原值；
    /// `error_message` 与 `completed_at_ms` 直接按入参覆盖，以便恢复运行态时清空旧错误/完成时间。
    #[allow(clippy::too_many_arguments)]
    pub fn update_external_run_state(
        &self,
        workspace: &Path,
        agent_id: &str,
        status: &str,
        last_report: Option<&str>,
        error_message: Option<&str>,
        transcript_json: Option<&str>,
        completed_at_ms: Option<i64>,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let updated = transaction.execute(
            r#"UPDATE agent_external_run
               SET status          = ?1,
                   last_report     = COALESCE(?2, last_report),
                   error_message   = ?3,
                   transcript_json = COALESCE(?4, transcript_json),
                   updated_at_ms   = ?5,
                   completed_at_ms = ?6
               WHERE agent_id = ?7 AND workspace_id = ?8"#,
            params![
                status,
                last_report,
                error_message,
                transcript_json,
                now,
                completed_at_ms,
                agent_id,
                workspace_external,
            ],
        )?;
        if updated == 0 {
            return Err(DbError::SessionMissing);
        }
        transaction.commit()?;
        Ok(())
    }

    /// 更新指定外部 Agent 的当前模型与更新时间（模型热切换后回写）。
    pub fn update_external_run_model(
        &self,
        workspace: &Path,
        agent_id: &str,
        model: &str,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let updated = transaction.execute(
            r#"UPDATE agent_external_run
               SET model = ?1,
                   updated_at_ms = ?2
               WHERE agent_id = ?3 AND workspace_id = ?4"#,
            params![model, now, agent_id, workspace_external],
        )?;
        if updated == 0 {
            return Err(DbError::SessionMissing);
        }
        transaction.commit()?;
        Ok(())
    }

    /// 列出父会话下的全部外部 Agent 运行记录（按创建时间升序）。
    pub fn list_external_runs(
        &self,
        workspace: &Path,
        parent_session_id: &str,
    ) -> Result<Vec<ExternalRunRecord>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(Vec::new());
        };
        let sql = format!(
            "SELECT {SELECT_EXTERNAL_RUN_COLUMNS}
             FROM agent_external_run
             WHERE workspace_id = ?1 AND parent_session_id = ?2
             ORDER BY created_at_ms ASC, agent_id ASC"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(
            params![workspace_external, parent_session_id],
            read_external_run_row,
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 按精确 `agent_id` 优先、其次唯一前缀查找父会话下的外部 Agent 记录。
    pub fn get_external_run(
        &self,
        workspace: &Path,
        parent_session_id: &str,
        agent_id_or_prefix: &str,
    ) -> Result<Option<ExternalRunRecord>> {
        let key = agent_id_or_prefix.trim();
        if key.is_empty() {
            return Ok(None);
        }
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        let sql = format!(
            "SELECT {SELECT_EXTERNAL_RUN_COLUMNS}
             FROM agent_external_run
             WHERE workspace_id = ?1 AND parent_session_id = ?2 AND agent_id = ?3"
        );
        if let Some(exact) = self
            .conn
            .query_row(
                &sql,
                params![workspace_external, parent_session_id, key],
                read_external_run_row,
            )
            .optional()?
        {
            return Ok(Some(exact));
        }

        // 前缀匹配在 Rust 侧完成，避免 SQL LIKE 通配符（`%` / `_`）歧义。
        let mut matches = self
            .list_external_runs(workspace, parent_session_id)?
            .into_iter()
            .filter(|record| record.agent_id.starts_with(key));
        let first = matches.next();
        if matches.next().is_some() {
            return Ok(None);
        }
        Ok(first)
    }

    /// 崩溃/重启恢复：将父会话下遗留的 `running` 修正为 `interrupted`、无活进程的 `idle` 收口为 `completed`，
    /// 并优先按最后活跃时间戳 `updated_at_ms` 冻结 `completed_at_ms`。
    pub fn recover_stale_external_runs(
        &self,
        workspace: &Path,
        parent_session_id: &str,
    ) -> Result<usize> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(0);
        };
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let running_updated = transaction.execute(
            r#"UPDATE agent_external_run
               SET status = 'interrupted',
                   completed_at_ms = CASE
                       WHEN updated_at_ms >= created_at_ms THEN updated_at_ms
                       ELSE ?1
                   END,
                   updated_at_ms = ?1
               WHERE workspace_id = ?2
                 AND parent_session_id = ?3
                 AND status = 'running'"#,
            params![now, workspace_external, parent_session_id],
        )?;
        let idle_updated = transaction.execute(
            r#"UPDATE agent_external_run
               SET status = 'completed',
                   completed_at_ms = CASE
                       WHEN updated_at_ms >= created_at_ms THEN updated_at_ms
                       ELSE ?1
                   END,
                   updated_at_ms = ?1
               WHERE workspace_id = ?2
                 AND parent_session_id = ?3
                 AND status = 'idle'"#,
            params![now, workspace_external, parent_session_id],
        )?;
        transaction.commit()?;
        Ok(running_updated.saturating_add(idle_updated))
    }

    /// 全库启动恢复（供 Daemon 启动时调用）：将全部遗留的 `running` 修正为 `interrupted`、
    /// `idle` 收口为 `completed`，确保 Daemon 异常退出后不会永久残留活跃记录。
    pub fn recover_all_stale_external_runs(&self) -> Result<usize> {
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let running_updated = transaction.execute(
            r#"UPDATE agent_external_run
               SET status = 'interrupted',
                   completed_at_ms = CASE
                       WHEN updated_at_ms >= created_at_ms THEN updated_at_ms
                       ELSE ?1
                   END,
                   updated_at_ms = ?1
               WHERE status = 'running'"#,
            params![now],
        )?;
        let idle_updated = transaction.execute(
            r#"UPDATE agent_external_run
               SET status = 'completed',
                   completed_at_ms = CASE
                       WHEN updated_at_ms >= created_at_ms THEN updated_at_ms
                       ELSE ?1
                   END,
                   updated_at_ms = ?1
               WHERE status = 'idle'"#,
            params![now],
        )?;
        transaction.commit()?;
        Ok(running_updated.saturating_add(idle_updated))
    }

    /// 读取会话的入口模式（`native` / `hybrid`）；跨工作区或不存在返回 None。
    pub fn chat_session_entry_mode(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Option<String>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        let mode: Option<String> = self
            .conn
            .query_row(
                "SELECT entry_mode FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        Ok(mode)
    }
}

#[cfg(test)]
mod tests;

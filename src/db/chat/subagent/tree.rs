//! 子代理会话树检索、改动路径统计与 idle 关闭。

use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::{SubagentRecord, ensure_session_owned, read_subagent_row};
use crate::chat::agent::AgentRole;
use crate::db::{Database, DbError, Result, now_ms};

impl Database {
    /// 列出父会话直属子 agent（按创建时间升序）。
    pub fn list_subagents(
        &self,
        workspace: &Path,
        parent_session: &str,
    ) -> Result<Vec<SubagentRecord>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.conn.prepare(
            r#"SELECT a.external_id, a.child_session_id, a.parent_session_id, a.spawn_message_id,
                      a.role, a.status, a.title, a.created_at_ms, a.completed_at_ms,
                      a.report_json, a.report_delivered, a.nickname, a.agent_path,
                      a.model_provider, a.model_id, a.variant
               FROM agent_subagent a
               JOIN agent_session s ON s.external_id = a.child_session_id
               JOIN agent_session p ON p.external_id = a.parent_session_id
               WHERE a.parent_session_id = ?1 AND p.workspace_id = ?2
               ORDER BY a.created_at_ms, a.id"#,
        )?;
        let rows = statement.query_map(
            params![parent_session, workspace_external],
            read_subagent_row,
        )?;
        let mut records = Vec::new();
        for row in rows {
            let (record, role) = row?;
            if role.as_deref().and_then(AgentRole::parse).is_some() {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// 向上追溯会话所属根会话：返回 `(root_session_id, caller_depth, caller_agent_path)`。
    ///
    /// 根会话返回 `(session_id, 0, "/root")`；子会话返回其父/祖父链的根、深度与自身规范路径。
    /// 最多向上追溯 8 跳防环。
    pub fn resolve_session_tree_root(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<(String, usize, String)> {
        let root_path = crate::chat::agent::ROOT_AGENT_PATH.to_string();
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok((session_id.to_string(), 0, root_path));
        };
        let mut current = session_id.to_string();
        let mut depth = 0usize;
        let mut current_path = root_path;
        for _ in 0..8 {
            let row: Option<(String, Option<String>, Option<String>)> = self
                .conn
                .query_row(
                    r#"SELECT a.parent_session_id, a.agent_path, a.nickname
                       FROM agent_subagent a
                       JOIN agent_session p ON p.external_id = a.parent_session_id
                       WHERE a.child_session_id = ?1 AND p.workspace_id = ?2"#,
                    params![current, workspace_external],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((parent_id, stored_path, nickname)) = row else {
                break;
            };
            if depth == 0 {
                let (_, decoded_path) =
                    crate::chat::agent::decode_stored_role_and_path(stored_path.as_deref());
                current_path = decoded_path.unwrap_or_else(|| {
                    format!(
                        "{}/{}",
                        crate::chat::agent::ROOT_AGENT_PATH,
                        crate::chat::agent::slugify_segment(
                            nickname.as_deref().unwrap_or(current.as_str())
                        )
                    )
                });
            }
            current = parent_id;
            depth = depth.saturating_add(1);
        }
        Ok((current, depth, current_path))
    }

    /// 列出同一根会话树下的全部子孙 `SubagentRecord`（按创建时间升序）。
    pub fn list_subagent_tree(
        &self,
        workspace: &Path,
        root_session: &str,
    ) -> Result<Vec<SubagentRecord>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(Vec::new());
        };
        let mut statement = self.conn.prepare(
            r#"WITH RECURSIVE tree(
                   external_id, child_session_id, parent_session_id, spawn_message_id,
                   role, status, title, created_at_ms, completed_at_ms, report_json,
                   report_delivered, nickname, agent_path, model_provider, model_id, variant,
                   depth
               ) AS (
                   SELECT a.external_id, a.child_session_id, a.parent_session_id, a.spawn_message_id,
                          a.role, a.status, a.title, a.created_at_ms, a.completed_at_ms,
                          a.report_json, a.report_delivered, a.nickname, a.agent_path,
                          a.model_provider, a.model_id, a.variant, 1
                   FROM agent_subagent a
                   JOIN agent_session p ON p.external_id = a.parent_session_id
                   WHERE a.parent_session_id = ?1 AND p.workspace_id = ?2
                   UNION ALL
                   SELECT c.external_id, c.child_session_id, c.parent_session_id, c.spawn_message_id,
                          c.role, c.status, c.title, c.created_at_ms, c.completed_at_ms,
                          c.report_json, c.report_delivered, c.nickname, c.agent_path,
                          c.model_provider, c.model_id, c.variant, t.depth + 1
                   FROM agent_subagent c
                   JOIN tree t ON c.parent_session_id = t.child_session_id
                   WHERE t.depth < 8
               )
               SELECT external_id, child_session_id, parent_session_id, spawn_message_id,
                      role, status, title, created_at_ms, completed_at_ms, report_json,
                      report_delivered, nickname, agent_path, model_provider, model_id, variant
               FROM tree
               ORDER BY created_at_ms ASC, external_id ASC"#,
        )?;
        let rows =
            statement.query_map(params![root_session, workspace_external], read_subagent_row)?;
        let mut records = Vec::new();
        for row in rows {
            let (record, role) = row?;
            if role.as_deref().and_then(AgentRole::parse).is_some() {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// 子轮已提交的变更文件路径：返回 `(去重总数, 最多 32 条相对 workspace 的路径)`。
    ///
    /// 按首次触碰顺序取 `target_path`，能用 `workspace` 前缀剥离时输出相对路径。
    pub fn list_changed_paths(
        &self,
        workspace: &Path,
        child_session: &str,
        child_user_message_id: &str,
    ) -> Result<(usize, Vec<String>)> {
        self.list_changed_paths_for_turn(
            workspace,
            child_session,
            std::slice::from_ref(&child_user_message_id.to_string()),
        )
    }

    /// 子会话本轮**已提交**的改动路径数（去重；报告尾巴用）。
    pub fn count_changed_paths(
        &self,
        workspace: &Path,
        session_id: &str,
        user_message_id: &str,
    ) -> Result<usize> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(0);
        };
        let count: i64 = self.conn.query_row(
            r#"SELECT COUNT(DISTINCT target_path) FROM agent_file_mutation m
               WHERE m.session_id = ?1 AND m.user_message_id = ?2
                 AND m.state = 'committed' AND m.success = 1
                 AND m.session_id IN (
                     SELECT external_id FROM agent_session WHERE workspace_id = ?3
                 )"#,
            params![session_id, user_message_id, workspace_external],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or_default())
    }

    /// 关闭 idle/被终止子 agent：`agent_subagent` 置 `cancelled` 且标结汇报，
    /// 其全部 `queued`/`interrupted`/`running` 输入同事务置 `cancelled`，未投递的逐轮报告同事务标为已完结
    /// （保留 `report_json` 供历史面板查阅，但不再进入 `pending_reports()` 唤醒父轮）。
    pub fn close_idle_subagent(
        &self,
        workspace: &Path,
        parent_session_id: &str,
        agent_id: &str,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let now = now_ms();
        let transaction = self.write_transaction()?;
        ensure_session_owned(&transaction, parent_session_id, &workspace_external)?;
        let updated = transaction.execute(
            r#"UPDATE agent_subagent
               SET status = 'cancelled', completed_at_ms = ?1, updated_at_ms = ?1,
                   report_delivered = 1
               WHERE external_id = ?2 AND parent_session_id = ?3"#,
            params![now, agent_id, parent_session_id],
        )?;
        if updated == 0 {
            return Err(DbError::SessionMissing);
        }
        transaction.execute(
            r#"UPDATE agent_subagent_input
               SET status = 'cancelled', completed_at_ms = ?1, error_code = NULL
               WHERE agent_id = ?2 AND status IN ('queued', 'interrupted', 'running')"#,
            params![now, agent_id],
        )?;
        transaction.execute(
            r#"UPDATE agent_subagent_report
               SET delivered_at_ms = ?1
               WHERE agent_id = ?2 AND delivered_at_ms IS NULL"#,
            params![now, agent_id],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

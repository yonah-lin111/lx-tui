//! 会话工作目录切换（`change_directory` / `/cd`）持久化：生效目录读写、切换时间线与 rewind/fork 事务辅助。
//!
//! 分层约束：
//! - 只接触 rusqlite，不做文件系统探测或网络请求；
//! - 写事务统一走 [`Database::write_transaction`]（`BEGIN IMMEDIATE`）；
//! - `sequence` 与 `agent_message`、`agent_session_notice`、`agent_compact_checkpoint`、
//!   `agent_model_switch`、`agent_permission_switch` 共用编号空间
//!   （由 [`super::chat::next_session_sequence`] 统一取号）；
//! - 不递增 `agent_session.revision`，避免打断在途 `/rewind` 或 `/compact` 的 CAS。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms, path_string};

/// 目录切换来源：`user` 为用户手动 `/cd`，`tool` 为 Agent 调用 `change_directory` 工具，`move` 为 `/move` 会话迁移。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CwdSwitchSource {
    /// 用户手动执行 `/cd`。
    User,
    /// 模型调用 `change_directory` 工具。
    Tool,
    /// 用户执行 `/move` 跨工作区或跨 worktree 迁移会话。
    Move,
}

impl CwdSwitchSource {
    /// 稳定存储值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Tool => "tool",
            Self::Move => "move",
        }
    }

    /// 解析存储值。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "user" => Some(Self::User),
            "tool" => Some(Self::Tool),
            "move" => Some(Self::Move),
            _ => None,
        }
    }
}

/// 一条已持久化的会话工作目录切换时间线记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdSwitchRecord {
    pub id: String,
    pub sequence: i64,
    pub from_cwd: String,
    pub to_cwd: String,
    pub source: CwdSwitchSource,
    pub injected_prompt: String,
    pub created_at_ms: i64,
}

/// 一次工作目录切换的写入请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdSwitchCommit {
    pub session_id: String,
    pub from_cwd: String,
    pub to_cwd: String,
    pub source: CwdSwitchSource,
    pub injected_prompt: String,
}

impl Database {
    /// 读取会话当前生效的工作目录覆盖；工作区未登记、会话不存在或未设置（含空串）返回 None。
    pub fn session_cwd(&self, workspace: &Path, session_id: &str) -> Result<Option<PathBuf>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        let cwd: Option<String> = self
            .conn
            .query_row(
                "SELECT cwd FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(cwd.filter(|value| !value.is_empty()).map(PathBuf::from))
    }

    /// 更新会话当前工作目录覆盖（`None` = 跟随启动工作区）；会话不存在或跨工作区返回 `SessionMissing`。
    pub fn set_session_cwd(
        &self,
        workspace: &Path,
        session_id: &str,
        cwd: Option<&Path>,
    ) -> Result<()> {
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
        let cwd_text = cwd.map(path_string);
        transaction.execute(
            "UPDATE agent_session SET cwd = ?1 WHERE external_id = ?2 AND workspace_id = ?3",
            params![cwd_text, session_id, workspace_external],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 读取会话的 `/cd` 固定项目起点（`agent_session.cd_project_cwd`）；未设置或空串返回 `None`。
    pub fn session_cd_project_cwd(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Option<PathBuf>> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let raw: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT cd_project_cwd FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        let Some(value) = raw else {
            return Err(DbError::SessionMissing);
        };
        Ok(value.filter(|s| !s.trim().is_empty()).map(PathBuf::from))
    }

    /// 仅当 `agent_session.cd_project_cwd` 尚未写入时补齐精确项目起点（不覆盖已有值）。
    pub fn set_session_cd_project_cwd_if_missing(
        &self,
        workspace: &Path,
        session_id: &str,
        project_cwd: &Path,
    ) -> Result<()> {
        if project_cwd.as_os_str().is_empty() {
            return Ok(());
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
        let project_text = path_string(project_cwd);
        transaction.execute(
            "UPDATE agent_session SET cd_project_cwd = ?1 \
             WHERE external_id = ?2 AND workspace_id = ?3 \
               AND (cd_project_cwd IS NULL OR TRIM(cd_project_cwd) = '')",
            params![project_text, session_id, workspace_external],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 按 `(sequence ASC, id ASC)` 加载会话的全部目录切换记录（双条件校验工作区归属）。
    pub fn cwd_switches(&self, workspace: &Path, session_id: &str) -> Result<Vec<CwdSwitchRecord>> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let owned: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms
               FROM agent_cwd_switch
               WHERE session_id = ?1
               ORDER BY sequence ASC, id ASC"#,
        )?;
        let rows = statement.query_map(params![session_id], |row| {
            let source_raw: String = row.get(4)?;
            let source = CwdSwitchSource::parse(&source_raw).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    format!("invalid cwd switch source: {source_raw}").into(),
                )
            })?;
            Ok(CwdSwitchRecord {
                id: row.get(0)?,
                sequence: row.get(1)?,
                from_cwd: row.get(2)?,
                to_cwd: row.get(3)?,
                source,
                injected_prompt: row.get(5)?,
                created_at_ms: row.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 同事务写入 `agent_session.cwd`，并在目录真实变化且满足记录条件时追加一条
    /// `agent_cwd_switch` 时间线记录（零消息时的用户手动 `/cd` 只更新会话列、不插时间线行）。
    pub fn record_cwd_switch(
        &self,
        workspace: &Path,
        commit: &CwdSwitchCommit,
    ) -> Result<Option<CwdSwitchRecord>> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<(i64, String, Option<String>)> = transaction
            .query_row(
                "SELECT id, work_mode, cwd FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![commit.session_id, workspace_external],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((_id, work_mode, current_db_cwd)) = owned else {
            return Err(DbError::SessionMissing);
        };
        transaction.execute(
            "UPDATE agent_session SET cwd = ?1 WHERE external_id = ?2 AND workspace_id = ?3",
            params![commit.to_cwd, commit.session_id, workspace_external],
        )?;
        let changed = commit.from_cwd != commit.to_cwd;
        // 仅当会话实际活动工作目录（DB `cwd`）真实变化时，才触发 Plan 待审失效与绑定清空；
        // 用户手动 `/cd` 对齐 mention root 但活动 cwd 本已等于目标路径时不误伤绑定文档。
        let active_cwd_changed = current_db_cwd
            .as_deref()
            .map_or(changed, |cur| cur != commit.to_cwd);
        if active_cwd_changed && work_mode == "plan" {
            // Plan 模式下切换真实工作目录：同事务失效旧待审提案、清空旧根相对路径绑定、
            // 推进一次 epoch，并保留原 `plan_doc_review_started`（design §4.6）。
            transaction.execute(
                "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
                 WHERE session_id = ?2 AND status = 'pending'",
                params![now_ms(), commit.session_id],
            )?;
            transaction.execute(
                "UPDATE agent_session \
                 SET work_mode_epoch = work_mode_epoch + 1, plan_bound_docs_json = NULL \
                 WHERE external_id = ?1 AND workspace_id = ?2",
                params![commit.session_id, workspace_external],
            )?;
        }
        let message_count: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM agent_message WHERE session_id = ?1",
            params![commit.session_id],
            |row| row.get(0),
        )?;
        if !changed || (message_count == 0 && commit.source == CwdSwitchSource::User) {
            transaction.commit()?;
            return Ok(None);
        }
        let sequence = super::chat::next_session_sequence(&transaction, &commit.session_id)?;
        let id = new_external_id("csw");
        let created_at_ms = now_ms();
        transaction.execute(
            r#"INSERT INTO agent_cwd_switch
                   (external_id, session_id, sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"#,
            params![
                id,
                commit.session_id,
                sequence,
                commit.from_cwd,
                commit.to_cwd,
                commit.source.as_str(),
                commit.injected_prompt,
                created_at_ms,
            ],
        )?;
        transaction.commit()?;
        Ok(Some(CwdSwitchRecord {
            id,
            sequence,
            from_cwd: commit.from_cwd.clone(),
            to_cwd: commit.to_cwd.clone(),
            source: commit.source,
            injected_prompt: commit.injected_prompt.clone(),
            created_at_ms,
        }))
    }
}

/// 在 `/rewind` 写事务内回滚目录切换记录并恢复 `agent_session.cwd`。
///
/// 当 `delete_conversation == false`（仅恢复文件）时不作改动；否则删除
/// `sequence >= target_sequence` 的记录，并在会话仍存活时把 `cwd` 恢复为
/// 剩余最后一条切换的 `to_cwd`（若全部切换均被删则回退为被删首条切换的 `from_cwd`）。
pub(super) fn rollback_cwd_switch_in_tx(
    transaction: &Connection,
    session_id: &str,
    target_sequence: i64,
    delete_conversation: bool,
) -> Result<()> {
    if !delete_conversation {
        return Ok(());
    }
    let deleted_first_from: Option<String> = transaction
        .query_row(
            r#"SELECT from_cwd
               FROM agent_cwd_switch
               WHERE session_id = ?1 AND sequence >= ?2
               ORDER BY sequence ASC, id ASC
               LIMIT 1"#,
            params![session_id, target_sequence],
            |row| row.get(0),
        )
        .optional()?;
    transaction.execute(
        "DELETE FROM agent_cwd_switch WHERE session_id = ?1 AND sequence >= ?2",
        params![session_id, target_sequence],
    )?;
    let session_exists: Option<i64> = transaction
        .query_row(
            "SELECT 1 FROM agent_session WHERE external_id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?;
    if session_exists.is_none() {
        return Ok(());
    }
    let surviving_to: Option<String> = transaction
        .query_row(
            r#"SELECT to_cwd
               FROM agent_cwd_switch
               WHERE session_id = ?1
               ORDER BY sequence DESC, id DESC
               LIMIT 1"#,
            params![session_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(cwd) = surviving_to.or(deleted_first_from) {
        transaction.execute(
            "UPDATE agent_session SET cwd = ?1 WHERE external_id = ?2",
            params![cwd, session_id],
        )?;
    }
    Ok(())
}

/// 分叉会话时按边界推算该节点生效的 `cwd`：
/// `boundary == i64::MAX` 时沿用源会话当前 `source_cwd`；否则优先取边界前最后一条切换的
/// `to_cwd`，其次取边界及之后首条切换的 `from_cwd`，均无记录再沿用 `source_cwd`。
pub(super) fn resolve_effective_cwd_for_fork(
    conn: &Connection,
    source_session: &str,
    source_cwd: Option<String>,
    boundary: i64,
) -> Result<Option<String>> {
    if boundary == i64::MAX {
        return Ok(source_cwd);
    }
    let prior_to: Option<String> = conn
        .query_row(
            r#"SELECT to_cwd
               FROM agent_cwd_switch
               WHERE session_id = ?1 AND sequence < ?2
               ORDER BY sequence DESC, id DESC
               LIMIT 1"#,
            params![source_session, boundary],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(cwd) = prior_to {
        return Ok(Some(cwd));
    }
    let next_from: Option<String> = conn
        .query_row(
            r#"SELECT from_cwd
               FROM agent_cwd_switch
               WHERE session_id = ?1 AND sequence >= ?2
               ORDER BY sequence ASC, id ASC
               LIMIT 1"#,
            params![source_session, boundary],
            |row| row.get(0),
        )
        .optional()?;
    Ok(next_from.or(source_cwd))
}

/// 分叉会话时复制 `[start_seq, boundary)` 区间内的目录切换记录（重新生成 `csw-...` 外部 ID）。
pub(super) fn copy_cwd_switches_for_fork(
    transaction: &Connection,
    source_session: &str,
    new_session_id: &str,
    start_seq: i64,
    boundary: i64,
) -> Result<()> {
    let mut statement = transaction.prepare(
        r#"SELECT sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms
           FROM agent_cwd_switch
           WHERE session_id = ?1 AND sequence >= ?2 AND sequence < ?3
           ORDER BY sequence ASC, id ASC"#,
    )?;
    let rows = statement
        .query_map(params![source_session, start_seq, boundary], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms) in rows {
        transaction.execute(
            r#"INSERT INTO agent_cwd_switch
                   (external_id, session_id, sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"#,
            params![
                new_external_id("csw"),
                new_session_id,
                sequence,
                from_cwd,
                to_cwd,
                source,
                injected_prompt,
                created_at_ms,
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

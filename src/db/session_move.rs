//! `/move` 会话工作区迁移持久化：原子变更 `agent_session.workspace_id` / `cwd` 并写入 `move` 切换记录。

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::cwd_switch::{CwdSwitchRecord, CwdSwitchSource};
use super::{Database, DbError, Result, new_external_id, now_ms, path_string};
use crate::chat::agent::render_session_move_update;
use crate::chat::tools::cwd::paths_same;

/// `/move` 会话迁移事务的提交结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMoveResult {
    pub session_id: String,
    pub old_workspace: PathBuf,
    pub new_workspace: PathBuf,
    pub from_cwd: PathBuf,
    pub to_cwd: PathBuf,
    pub switch_record: Option<CwdSwitchRecord>,
}

const SCHEMA_CWD_SWITCH_ALLOW_MOVE: &str = r#"
DROP TABLE IF EXISTS agent_cwd_switch_v49_move;

CREATE TABLE agent_cwd_switch_v49_move (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    from_cwd TEXT NOT NULL,
    to_cwd TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('user', 'tool', 'move')),
    injected_prompt TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);

INSERT INTO agent_cwd_switch_v49_move
    (id, external_id, session_id, sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms)
SELECT id, external_id, session_id, sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms
FROM agent_cwd_switch
ORDER BY id;

DROP TABLE agent_cwd_switch;

ALTER TABLE agent_cwd_switch_v49_move RENAME TO agent_cwd_switch;

CREATE INDEX IF NOT EXISTS idx_agent_cwd_switch_session_seq
    ON agent_cwd_switch(session_id, sequence);
"#;

impl Database {
    /// 不推进 `SCHEMA_VERSION` 幂等放行 `agent_cwd_switch.source = 'move'`（兼容已有 v43..v49 库）。
    pub(super) fn ensure_cwd_switch_allows_move(&mut self) -> Result<()> {
        let ddl: Option<String> = self
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'agent_cwd_switch'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let Some(sql) = ddl else {
            return Ok(());
        };
        if sql.contains("'move'") {
            return Ok(());
        }
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            let before: i64 =
                transaction.query_row("SELECT COUNT(*) FROM agent_cwd_switch", [], |row| {
                    row.get(0)
                })?;
            transaction.execute_batch(SCHEMA_CWD_SWITCH_ALLOW_MOVE)?;
            let after: i64 =
                transaction.query_row("SELECT COUNT(*) FROM agent_cwd_switch", [], |row| {
                    row.get(0)
                })?;
            if before != after {
                return Err(DbError::ForeignKeyViolation);
            }
            let violations: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM pragma_foreign_key_check",
                [],
                |row| row.get(0),
            )?;
            if violations != 0 {
                return Err(DbError::ForeignKeyViolation);
            }
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }

    /// 原子迁移指定会话（及下属子会话 / BTW 子线程）到目标工作区与目标 cwd：
    /// 1. 读取旧 `workspace_id` 与旧生效 `cwd`；会话不存在返回 `DbError::SessionMissing`；
    /// 2. 确保目标 `repo_key`（`target_workspace_path`）在 `workspace` 表中有记录；
    /// 3. 单事务内更新 `agent_session.workspace_id`、`cwd`、`updated_at_ms`，
    ///    同步更新下属 `subagent`/`btw` 子会话的 `workspace_id` 避免旧工作区级联误删；
    /// 4. 若工作区或目录发生变化，写入一条 `agent_cwd_switch`（`source = 'move'`）
    ///    与英文 `<system-update>` 注入正文。
    pub fn move_session_workspace(
        &self,
        session_id: &str,
        target_workspace_path: &Path,
        target_cwd: &Path,
    ) -> Result<SessionMoveResult> {
        let existing: Option<(String, String, Option<String>)> = self
            .conn
            .query_row(
                r#"SELECT s.workspace_id, w.path, s.cwd
                   FROM agent_session s
                   JOIN workspace w ON w.external_id = s.workspace_id
                   WHERE s.external_id = ?1"#,
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if existing.is_none() {
            return Err(DbError::SessionMissing);
        }

        self.ensure_workspace(target_workspace_path)?;
        let new_workspace = self
            .workspace_row_path(target_workspace_path)?
            .unwrap_or_else(|| target_workspace_path.to_path_buf());
        let target_ws_id = self
            .workspace_external_id(&new_workspace)?
            .ok_or(DbError::WorkspaceMissing)?;

        let transaction = self.write_transaction()?;
        let (old_ws_id, old_ws_path, old_cwd_col): (String, String, Option<String>) = transaction
            .query_row(
                r#"SELECT s.workspace_id, w.path, s.cwd
                   FROM agent_session s
                   JOIN workspace w ON w.external_id = s.workspace_id
                   WHERE s.external_id = ?1"#,
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(DbError::SessionMissing)?;

        let old_workspace = PathBuf::from(&old_ws_path);
        let from_cwd = old_cwd_col
            .filter(|c| !c.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| old_workspace.clone());
        let to_cwd = target_cwd.to_path_buf();
        let to_cwd_str = path_string(&to_cwd);
        let now = now_ms();

        transaction.execute(
            "UPDATE agent_session
             SET workspace_id = ?1, cwd = ?2, cd_project_cwd = ?2, updated_at_ms = ?3
             WHERE external_id = ?4",
            params![target_ws_id, to_cwd_str, now, session_id],
        )?;
        // 同步迁移该主会话名下的整棵子 agent 树与 BTW 子线程归属，防止后续删除旧工作区时外键级联误删。
        transaction.execute(
            "WITH RECURSIVE family(sid) AS (
                 SELECT ?2
                 UNION
                 SELECT a.child_session_id
                 FROM agent_subagent a
                 JOIN family f ON a.parent_session_id = f.sid
                 UNION
                 SELECT b.child_session_id
                 FROM agent_btw_thread b
                 JOIN family f ON b.parent_session_id = f.sid
             )
             UPDATE agent_session
             SET workspace_id = ?1
             WHERE external_id IN (SELECT sid FROM family)
               AND external_id != ?2",
            params![target_ws_id, session_id],
        )?;

        let ws_changed = old_ws_id != target_ws_id || !paths_same(&old_workspace, &new_workspace);
        let cwd_changed = !paths_same(&from_cwd, &to_cwd);
        let switch_record = if ws_changed || cwd_changed {
            let sequence = super::chat::next_session_sequence(&transaction, session_id)?;
            let id = new_external_id("csw");
            let injected_prompt =
                render_session_move_update(&old_workspace, &new_workspace, &from_cwd, &to_cwd);
            let from_str = path_string(&from_cwd);
            transaction.execute(
                r#"INSERT INTO agent_cwd_switch
                       (external_id, session_id, sequence, from_cwd, to_cwd, source, injected_prompt, created_at_ms)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"#,
                params![
                    id,
                    session_id,
                    sequence,
                    from_str,
                    to_cwd_str,
                    CwdSwitchSource::Move.as_str(),
                    injected_prompt,
                    now,
                ],
            )?;
            Some(CwdSwitchRecord {
                id,
                sequence,
                from_cwd: from_str,
                to_cwd: to_cwd_str,
                source: CwdSwitchSource::Move,
                injected_prompt,
                created_at_ms: now,
            })
        } else {
            None
        };

        transaction.commit()?;
        Ok(SessionMoveResult {
            session_id: session_id.to_string(),
            old_workspace,
            new_workspace,
            from_cwd,
            to_cwd,
            switch_record,
        })
    }
}

#[cfg(test)]
mod tests;

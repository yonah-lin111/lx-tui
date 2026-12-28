//! 上下文压缩（`/compact`）的持久化：检查点、生效指针与撤销。
//!
//! 分层约束（对应 design §3.1 与 §6）：
//! - 只接触 rusqlite，不发起网络请求、不读文件；
//! - 检查点与撤销共用 `agent_session.revision`：提交时比对期望 revision，变化即
//!   `RewindTargetChanged`（零写入）；
//! - 原始消息只追加、不删除：撤销物理删除检查点行并推进 revision，前一条 active 自动恢复；
//! - `sequence` 与消息、撤销提示共用编号空间（时间线合并的前提），只在同一事务内取号。
//!
//! 「active 指针」不是新表：它就是 `state='active'` 的最新检查点。装配上下文取
//! 最新 active 检查点的 `end_sequence` 作为起点，因此撤销后自然回退到上一个 active。
//! 旧库遗留的 `state='reverted'` 行由 v25 迁移清理，查询也不再加载。

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 检查点状态：生效 / 已撤销。
pub const COMPACT_ACTIVE: &str = "active";
pub const COMPACT_REVERTED: &str = "reverted";

/// 检查点用途：上下文压缩或面板 `/report` 总结。
///
/// 两者共用时间线与 `/rewind` 删除语义；只有 [`CompactKind::Compact`] 参与
/// 上下文装配（`active_checkpoint`），报告只是可撤销的时间线条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompactKind {
    #[default]
    Compact,
    Report,
}

impl CompactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Report => "report",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "compact" => Some(Self::Compact),
            "report" => Some(Self::Report),
            _ => None,
        }
    }

    pub fn is_report(self) -> bool {
        self == Self::Report
    }
}

/// 一次压缩/报告的完整记录（装配上下文、时间线与撤销都读它）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactCheckpoint {
    pub id: String,
    pub sequence: i64,
    /// 幂等键：同一次压缩/报告的重复完成回执只写一次。
    pub operation_id: String,
    /// 增量摘要的上一个生效检查点（首个检查点为 None）。
    pub base_checkpoint_id: Option<String>,
    /// 摘要覆盖的原始消息 range（含两端）。
    pub start_sequence: i64,
    pub end_sequence: i64,
    pub summary_text: String,
    /// 实际摘要模型的显示名（必须来自真实模型快照，不能是占位）。
    pub model_label: String,
    /// 用途：上下文压缩或报告总结。
    pub kind: CompactKind,
    pub state: String,
    pub created_at_ms: i64,
}

impl CompactCheckpoint {
    /// 是否仍生效（装配上下文只使用 active）。
    pub fn is_active(&self) -> bool {
        self.state == COMPACT_ACTIVE
    }

    /// 是否由 Agent 自动压缩产生。
    ///
    /// 自动压缩与手动 `/compact` 共用检查点表；它的 `operation_id` 前缀是唯一的
    /// 区分依据（`autocompact-...`）。自动检查点不能作为 `/rewind` 目标。
    pub fn is_auto(&self) -> bool {
        self.operation_id
            .strip_prefix("autocompact")
            .is_some_and(|rest| rest.starts_with('-'))
    }
}

/// 一次成功压缩的提交参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactCommit {
    pub session_id: String,
    /// 发起压缩时冻结的会话 revision。
    pub expected_revision: i64,
    /// 增量摘要的上一个生效检查点。
    pub base_checkpoint_id: Option<String>,
    pub start_sequence: i64,
    pub end_sequence: i64,
    pub summary_text: String,
    pub model_label: String,
    /// 幂等键：同一 id 重复提交只返回既有检查点，不重复取号/写入。
    pub operation_id: String,
}

/// 完整历史轮自动压缩的原子提交参数（仅覆盖已封口历史轮，不触碰活跃流式轮）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedPrefixCompactCommit {
    pub session_id: String,
    pub active_assistant_id: String,
    pub end_assistant_id: String,
    pub base_checkpoint_id: Option<String>,
    pub expected_revision: i64,
    pub start_sequence: i64,
    pub end_sequence: i64,
    pub summary_text: String,
    pub model_label: String,
    pub operation_id: String,
}

/// 提交结果（幂等重放时 `created = false`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactCommitted {
    pub checkpoint: CompactCheckpoint,
    pub created: bool,
}

/// 一次 compact 撤销：按检查点 id + 期望 revision 冻结。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactRevert {
    pub operation_id: String,
    pub session_id: String,
    pub checkpoint_id: String,
    pub expected_revision: i64,
}

impl Database {
    /// 会话内仍生效的最新检查点（装配上下文与增量范围都用它）。
    pub fn active_checkpoint(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Option<CompactCheckpoint>> {
        if self.owned_session(workspace, session_id)?.is_none() {
            return Ok(None);
        }
        self.conn
            .query_row(
                r#"SELECT external_id, sequence, operation_id, base_checkpoint_id, start_sequence,
                          end_sequence, summary_text, model_label, kind, state, created_at_ms
                   FROM agent_compact_checkpoint
                   WHERE session_id = ?1 AND state = 'active' AND kind = 'compact'
                   ORDER BY sequence DESC LIMIT 1"#,
                params![session_id],
                read_checkpoint,
            )
            .optional()
            .map_err(DbError::from)
    }

    /// 会话内全部生效检查点（按 sequence 升序；撤销会删除记录，不再保留已撤销条目）。
    pub fn compact_checkpoints(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Vec<CompactCheckpoint>> {
        if self.owned_session(workspace, session_id)?.is_none() {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, sequence, operation_id, base_checkpoint_id, start_sequence,
                      end_sequence, summary_text, model_label, kind, state, created_at_ms
               FROM agent_compact_checkpoint
               WHERE session_id = ?1 AND state = 'active'
               ORDER BY sequence"#,
        )?;
        let rows = statement.query_map(params![session_id], read_checkpoint)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 提交一次压缩：检查点写入 + revision 推进，同一事务完成。
    ///
    /// 幂等：同 `operation_id` 已存在时直接返回既有检查点（`created = false`）。
    /// 期望 revision 不符、目标范围非法或摘要为空时零写入。
    pub fn commit_compact(
        &self,
        workspace: &Path,
        commit: &CompactCommit,
    ) -> Result<CompactCommitted> {
        self.commit_checkpoint(workspace, commit, CompactKind::Compact)
    }

    /// 提交一次面板 `/report` 总结：检查点 kind = `report`，不参与上下文装配。
    pub fn commit_report(
        &self,
        workspace: &Path,
        commit: &CompactCommit,
    ) -> Result<CompactCommitted> {
        self.commit_checkpoint(workspace, commit, CompactKind::Report)
    }

    fn commit_checkpoint(
        &self,
        workspace: &Path,
        commit: &CompactCommit,
        kind: CompactKind,
    ) -> Result<CompactCommitted> {
        if commit.summary_text.trim().is_empty() {
            return Err(DbError::InvalidDraft);
        }
        if commit.end_sequence < commit.start_sequence {
            return Err(DbError::PositionConflict);
        }
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![commit.session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        // 幂等重放：同一 operation_id 仅在会话、类型、状态、基准、范围与摘要均一致时视为同一次压缩。
        if let Some((existing_session, existing)) =
            checkpoint_by_operation(&transaction, &commit.operation_id)?
        {
            let matches = existing_session == commit.session_id
                && existing.kind == kind
                && existing.is_active()
                && existing.base_checkpoint_id == commit.base_checkpoint_id
                && existing.start_sequence == commit.start_sequence
                && existing.end_sequence == commit.end_sequence
                && existing.summary_text == commit.summary_text;
            if !matches {
                return Err(DbError::PositionConflict);
            }
            transaction.commit()?;
            return Ok(CompactCommitted {
                checkpoint: existing,
                created: false,
            });
        }
        let revision: i64 = transaction.query_row(
            "SELECT revision FROM agent_session WHERE external_id = ?1",
            params![commit.session_id],
            |row| row.get(0),
        )?;
        if revision != commit.expected_revision {
            return Err(DbError::RewindTargetChanged);
        }
        // 报告必须覆盖到会话末尾：总结进行期间新落库的消息会让报告落后于时间线，
        // 不能在更新的问答之后插入旧报告卡片（BTW 写入不推进 revision，需单独校验）。
        if kind.is_report() {
            let newer: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_message WHERE session_id = ?1 AND sequence > ?2)",
                params![commit.session_id, commit.end_sequence],
                |row| row.get(0),
            )?;
            if newer {
                return Err(DbError::RewindTargetChanged);
            }
        }
        // 取号：与消息、撤销提示、模型切换共用同一空间。
        let sequence = super::next_session_sequence(&transaction, &commit.session_id)?;
        let now = now_ms();
        let id = new_external_id(if kind.is_report() {
            "report"
        } else {
            "compact"
        });
        transaction.execute(
            r#"INSERT INTO agent_compact_checkpoint
                   (external_id, session_id, sequence, operation_id, base_checkpoint_id,
                    start_sequence, end_sequence, summary_text, model_label, kind, state,
                    reverted_by_operation_id, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', NULL, ?11)"#,
            params![
                id,
                commit.session_id,
                sequence,
                commit.operation_id,
                commit.base_checkpoint_id,
                commit.start_sequence,
                commit.end_sequence,
                commit.summary_text,
                commit.model_label,
                kind.as_str(),
                now,
            ],
        )?;
        transaction.execute(
            "UPDATE agent_session SET revision = revision + 1, updated_at_ms = ?1 WHERE external_id = ?2",
            params![now, commit.session_id],
        )?;
        // 正式 compact 检查点推进后，旧活跃轮临时压缩游标已被覆盖，立即清理避免残留。
        if !kind.is_report() {
            transaction.execute(
                "DELETE FROM agent_turn_compact_cursor WHERE session_id = ?1",
                params![commit.session_id],
            )?;
        }
        let checkpoint = CompactCheckpoint {
            id,
            sequence,
            operation_id: commit.operation_id.clone(),
            base_checkpoint_id: commit.base_checkpoint_id.clone(),
            start_sequence: commit.start_sequence,
            end_sequence: commit.end_sequence,
            summary_text: commit.summary_text.clone(),
            model_label: commit.model_label.clone(),
            kind,
            state: COMPACT_ACTIVE.to_string(),
            created_at_ms: now,
        };
        transaction.commit()?;
        Ok(CompactCommitted {
            checkpoint,
            created: true,
        })
    }

    /// 在单一写事务内提交已完结历史轮的自动压缩正式检查点。
    ///
    /// 同时核验：
    /// - `operation_id` 以 `autocompact-` 开头；重复提交先按完整身份核对，匹配则幂等返回、不二次增版；
    /// - 会话归属、`expected_revision`、基准 active 检查点一致；
    /// - `active_assistant_id` 仍为当前流式段且位于 `end_sequence` 之后；
    /// - `end_assistant_id` 处于可回放终态且 `sequence == end_sequence`；
    /// - `(base_end_sequence, end_sequence]` 内无任何 `streaming` 消息或 `pending/running` 工具；
    /// - 写入正式检查点、推进 revision 并清理该会话旧 `agent_turn_compact_cursor`。
    pub fn commit_completed_prefix_auto_compact(
        &self,
        workspace: &Path,
        commit: &CompletedPrefixCompactCommit,
    ) -> Result<CompactCommitted> {
        if commit.summary_text.trim().is_empty()
            || !commit.operation_id.starts_with("autocompact-")
            || commit.active_assistant_id == commit.end_assistant_id
        {
            return Err(DbError::InvalidDraft);
        }
        if commit.end_sequence < commit.start_sequence {
            return Err(DbError::PositionConflict);
        }
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![commit.session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        // 幂等重放优先于 revision 检查，避免同次提交重试被自身推进后的 revision 误拒。
        if let Some((existing_session, existing)) =
            checkpoint_by_operation(&transaction, &commit.operation_id)?
        {
            let matches = existing_session == commit.session_id
                && existing.kind == CompactKind::Compact
                && existing.is_active()
                && existing.base_checkpoint_id == commit.base_checkpoint_id
                && existing.start_sequence == commit.start_sequence
                && existing.end_sequence == commit.end_sequence
                && existing.summary_text == commit.summary_text
                && existing.model_label == commit.model_label;
            if !matches {
                return Err(DbError::PositionConflict);
            }
            transaction.commit()?;
            return Ok(CompactCommitted {
                checkpoint: existing,
                created: false,
            });
        }
        let revision: i64 = transaction.query_row(
            "SELECT revision FROM agent_session WHERE external_id = ?1",
            params![commit.session_id],
            |row| row.get(0),
        )?;
        if revision != commit.expected_revision {
            return Err(DbError::RewindTargetChanged);
        }
        // 核验当前生效的非 report 正式检查点与基准一致。
        let active_cp: Option<(String, i64)> = transaction
            .query_row(
                r#"SELECT external_id, end_sequence
                   FROM agent_compact_checkpoint
                   WHERE session_id = ?1 AND state = 'active' AND kind = 'compact'
                   ORDER BY sequence DESC, id DESC
                   LIMIT 1"#,
                params![commit.session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let base_end_seq = match (&commit.base_checkpoint_id, &active_cp) {
            (None, None) => i64::MIN,
            (Some(expected), Some((actual, end_seq))) if expected == actual => *end_seq,
            _ => return Err(DbError::RewindTargetChanged),
        };
        if commit.start_sequence <= base_end_seq || commit.end_sequence <= base_end_seq {
            return Err(DbError::PositionConflict);
        }
        // 核验当前活跃段仍处于 streaming 且严格晚于待覆盖终点。
        let active_asst: Option<(i64, String, String)> = transaction
            .query_row(
                "SELECT sequence, role, status FROM agent_message WHERE session_id = ?1 AND external_id = ?2",
                params![commit.session_id, commit.active_assistant_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((active_seq, active_role, active_status)) = active_asst else {
            return Err(DbError::RewindTargetChanged);
        };
        if active_role != "assistant"
            || active_status != "streaming"
            || active_seq <= commit.end_sequence
        {
            return Err(DbError::RewindTargetChanged);
        }
        // 核验待覆盖终点为已封口的可回放 assistant。
        let end_asst: Option<(i64, String, String)> = transaction
            .query_row(
                "SELECT sequence, role, status FROM agent_message WHERE session_id = ?1 AND external_id = ?2",
                params![commit.session_id, commit.end_assistant_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((end_seq, end_role, end_status)) = end_asst else {
            return Err(DbError::RewindTargetChanged);
        };
        if end_role != "assistant"
            || end_seq != commit.end_sequence
            || !matches!(
                end_status.as_str(),
                "complete" | "interrupted" | "failed" | "cancelled"
            )
        {
            return Err(DbError::RewindTargetChanged);
        }
        // 核验待覆盖区间内无未封口消息或未闭合工具调用。
        let has_streaming_in_range: bool = transaction.query_row(
            r#"SELECT EXISTS(
                   SELECT 1 FROM agent_message
                   WHERE session_id = ?1 AND sequence > ?2 AND sequence <= ?3 AND status = 'streaming'
               )"#,
            params![commit.session_id, base_end_seq, commit.end_sequence],
            |row| row.get(0),
        )?;
        if has_streaming_in_range {
            return Err(DbError::RewindTargetChanged);
        }
        let has_unclosed_tool: bool = transaction.query_row(
            r#"SELECT EXISTS(
                   SELECT 1
                   FROM agent_tool_call t
                   JOIN agent_message m
                     ON m.external_id = t.message_id AND m.session_id = t.session_id
                   WHERE t.session_id = ?1
                     AND m.sequence > ?2 AND m.sequence <= ?3
                     AND t.status IN ('pending', 'running')
               )"#,
            params![commit.session_id, base_end_seq, commit.end_sequence],
            |row| row.get(0),
        )?;
        if has_unclosed_tool {
            return Err(DbError::RewindTargetChanged);
        }

        let sequence = super::next_session_sequence(&transaction, &commit.session_id)?;
        let now = now_ms();
        let id = new_external_id("compact");
        transaction.execute(
            r#"INSERT INTO agent_compact_checkpoint
                   (external_id, session_id, sequence, operation_id, base_checkpoint_id,
                    start_sequence, end_sequence, summary_text, model_label, kind, state,
                    reverted_by_operation_id, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'compact', 'active', NULL, ?10)"#,
            params![
                id,
                commit.session_id,
                sequence,
                commit.operation_id,
                commit.base_checkpoint_id,
                commit.start_sequence,
                commit.end_sequence,
                commit.summary_text,
                commit.model_label,
                now,
            ],
        )?;
        transaction.execute(
            "UPDATE agent_session SET revision = revision + 1, updated_at_ms = ?1 WHERE external_id = ?2",
            params![now, commit.session_id],
        )?;
        transaction.execute(
            "DELETE FROM agent_turn_compact_cursor WHERE session_id = ?1",
            params![commit.session_id],
        )?;
        let checkpoint = CompactCheckpoint {
            id,
            sequence,
            operation_id: commit.operation_id.clone(),
            base_checkpoint_id: commit.base_checkpoint_id.clone(),
            start_sequence: commit.start_sequence,
            end_sequence: commit.end_sequence,
            summary_text: commit.summary_text.clone(),
            model_label: commit.model_label.clone(),
            kind: CompactKind::Compact,
            state: COMPACT_ACTIVE.to_string(),
            created_at_ms: now,
        };
        transaction.commit()?;
        Ok(CompactCommitted {
            checkpoint,
            created: true,
        })
    }

    /// 按 `operation_id` 查证同会话下已提交且仍生效的正式 compact 检查点（用于 ACK 中断核对）。
    pub fn find_active_compact_by_operation(
        &self,
        workspace: &Path,
        session_id: &str,
        operation_id: &str,
    ) -> Result<Option<CompactCheckpoint>> {
        if self.owned_session(workspace, session_id)?.is_none() {
            return Err(DbError::SessionMissing);
        }
        let found = checkpoint_by_operation(&self.conn, operation_id)?;
        Ok(found.and_then(|(row_session, cp)| {
            (row_session == session_id && cp.kind == CompactKind::Compact && cp.is_active())
                .then_some(cp)
        }))
    }

    /// 撤销一次 compact：删除目标检查点并推进 revision，**不触碰任何消息或文件**。
    ///
    /// 撤销记录复用既有 `agent_rewind_operation`（`action = 'restore_compact'`），
    /// 不建立平行撤销系统：本函数在同一事务内写 operation 行并直接推进到 committed。
    /// 幂等：同 `operation_id` 重放时直接返回已撤销快照。
    pub fn revert_compact(
        &self,
        workspace: &Path,
        revert: &CompactRevert,
    ) -> Result<CompactCheckpoint> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        let owned: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![revert.session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        // 幂等重放只认同一次操作：已提交的同 operation_id 直接返回，其它 operation 报目标已变。
        let committed_op: Option<(String, String)> = transaction
            .query_row(
                r#"SELECT target_user_message_id, phase
                   FROM agent_rewind_operation
                   WHERE operation_id = ?1 AND session_id = ?2 AND action = 'restore_compact'"#,
                params![revert.operation_id, revert.session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((target_id, phase)) = committed_op
            && phase == "committed"
            && target_id == revert.checkpoint_id
        {
            transaction.commit()?;
            return Ok(CompactCheckpoint {
                id: target_id,
                sequence: 0,
                operation_id: revert.operation_id.clone(),
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: 0,
                summary_text: String::new(),
                model_label: String::new(),
                kind: CompactKind::Compact,
                state: COMPACT_REVERTED.to_string(),
                created_at_ms: 0,
            });
        }
        let existing: Option<String> = transaction
            .query_row(
                r#"SELECT external_id
                   FROM agent_compact_checkpoint
                   WHERE external_id = ?1 AND session_id = ?2"#,
                params![revert.checkpoint_id, revert.session_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = existing else {
            return Err(DbError::RewindTargetChanged);
        };
        let mut checkpoint =
            checkpoint_by_id(&transaction, &id)?.ok_or(DbError::RewindTargetChanged)?;
        let revision: i64 = transaction.query_row(
            "SELECT revision FROM agent_session WHERE external_id = ?1",
            params![revert.session_id],
            |row| row.get(0),
        )?;
        if revision != revert.expected_revision {
            return Err(DbError::RewindTargetChanged);
        }
        // 时间线里已经有更晚的用户轮：检查点不再是最新事件，恢复会让上下文
        // 指针回退到该轮之前。与 `commit_rewind` 的 latest 防护同口径。
        let later_turn: Option<String> = transaction
            .query_row(
                r#"SELECT external_id FROM agent_message
                   WHERE session_id = ?1 AND role = 'user' AND kind <> 'user_shell'
                     AND sequence > ?2
                   ORDER BY sequence DESC LIMIT 1"#,
                params![revert.session_id, checkpoint.sequence],
                |row| row.get(0),
            )
            .optional()?;
        if later_turn.is_some() {
            return Err(DbError::RewindTargetChanged);
        }
        // 只能撤销时间线上最新的一条生效检查点：更晚的 active 检查点存在时目标已过期。
        let later: Option<String> = transaction
            .query_row(
                r#"SELECT external_id FROM agent_compact_checkpoint
                   WHERE session_id = ?1 AND sequence > ?2 AND state = 'active'
                   ORDER BY sequence DESC LIMIT 1"#,
                params![revert.session_id, checkpoint.sequence],
                |row| row.get(0),
            )
            .optional()?;
        if later.is_some() {
            return Err(DbError::RewindTargetChanged);
        }
        let now = now_ms();
        // 撤销审计写入既有 operation 表（与普通轮次同一套 kind/phase 约束）。
        transaction.execute(
            r#"INSERT INTO agent_rewind_operation
                   (external_id, operation_id, session_id, action, target_user_message_id,
                    expected_revision, phase, user_text, created_at_ms, updated_at_ms)
               VALUES (?1, ?2, ?3, 'restore_compact', ?4, ?5, 'committed', '', ?6, ?6)
               ON CONFLICT(operation_id) DO UPDATE SET
                   phase = 'committed', updated_at_ms = excluded.updated_at_ms"#,
            params![
                new_external_id("op"),
                revert.operation_id,
                revert.session_id,
                id,
                revert.expected_revision,
                now,
            ],
        )?;
        transaction.execute(
            "DELETE FROM agent_compact_checkpoint WHERE external_id = ?1 AND session_id = ?2",
            params![id, revert.session_id],
        )?;
        // 删除最新检查点后，前一条仍生效的检查点（若存在）恢复为 active，作为新的上下文起点。
        transaction.execute(
            r#"UPDATE agent_compact_checkpoint
               SET state = 'active', reverted_by_operation_id = NULL
               WHERE id = (
                   SELECT id FROM agent_compact_checkpoint
                   WHERE session_id = ?1 AND state = 'active' AND kind = 'compact'
                   ORDER BY sequence DESC, id DESC
                   LIMIT 1
               )"#,
            params![revert.session_id],
        )?;
        transaction.execute(
            "UPDATE agent_session SET revision = revision + 1, updated_at_ms = ?1 WHERE external_id = ?2",
            params![now, revert.session_id],
        )?;
        checkpoint.state = COMPACT_REVERTED.to_string();
        transaction.commit()?;
        Ok(checkpoint)
    }

    /// 写入或推进活跃 assistant 段的临时轮内压缩游标（绝不冒充完整消息检查点）。
    pub fn upsert_turn_compact_cursor(&self, cursor: &TurnCompactCursor) -> Result<()> {
        if cursor.summary_text.trim().is_empty() {
            return Err(DbError::InvalidDraft);
        }
        let tx = self.write_transaction()?;
        tx.execute(
            r#"INSERT INTO agent_turn_compact_cursor
               (id, session_id, assistant_message_id, covered_position, base_checkpoint_id,
                operation_id, summary_text, model_label, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
               ON CONFLICT(session_id, assistant_message_id) DO UPDATE SET
                   id = excluded.id,
                   covered_position = excluded.covered_position,
                   base_checkpoint_id = excluded.base_checkpoint_id,
                   operation_id = excluded.operation_id,
                   summary_text = excluded.summary_text,
                   model_label = excluded.model_label,
                   created_at_ms = excluded.created_at_ms"#,
            params![
                cursor.id,
                cursor.session_id,
                cursor.assistant_message_id,
                cursor.covered_position,
                cursor.base_checkpoint_id,
                cursor.operation_id,
                cursor.summary_text,
                cursor.model_label,
                cursor.created_at_ms,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 读取指定活跃 assistant 段的临时轮内压缩游标。
    pub fn load_turn_compact_cursor(
        &self,
        session_id: &str,
        assistant_message_id: &str,
    ) -> Result<Option<TurnCompactCursor>> {
        Ok(self
            .conn
            .query_row(
                r#"SELECT id, session_id, assistant_message_id, covered_position, base_checkpoint_id,
                          operation_id, summary_text, model_label, created_at_ms
                   FROM agent_turn_compact_cursor
                   WHERE session_id = ?1 AND assistant_message_id = ?2"#,
                params![session_id, assistant_message_id],
                |row| {
                    Ok(TurnCompactCursor {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        assistant_message_id: row.get(2)?,
                        covered_position: row.get(3)?,
                        base_checkpoint_id: row.get(4)?,
                        operation_id: row.get(5)?,
                        summary_text: row.get(6)?,
                        model_label: row.get(7)?,
                        created_at_ms: row.get(8)?,
                    })
                },
            )
            .optional()?)
    }

    /// 清理会话的全部临时轮内压缩游标（段结束合并、手动 `/compact`、rewind 时调用）。
    pub fn delete_turn_compact_cursors(&self, session_id: &str) -> Result<usize> {
        let tx = self.write_transaction()?;
        let deleted = tx.execute(
            "DELETE FROM agent_turn_compact_cursor WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    /// 主轮自动压缩安全边界持久化（T3.2）：
    /// - 当活跃流式轮已有已落库的工具或正文进度时，`summary_text` 已包含当前流式轮内容，
    ///   **只写入独立临时游标 `agent_turn_compact_cursor`**，绝不把含活跃轮内容的摘要写入旧轮的正式
    ///   `agent_compact_checkpoint`（避免重启/Fork 时重复回放当前轮前缀）；
    /// - 仅当无活跃流式轮（或活跃轮尚无任何工具/正文产出，摘要只覆盖严格早于当前轮的已完成轮）时，
    ///   才推进正式 `agent_compact_checkpoint`。
    pub fn persist_auto_compact_boundary(
        &self,
        workspace: &Path,
        session_id: &str,
        summary_text: &str,
        model_label: &str,
    ) -> Result<AutoCompactPersisted> {
        let messages = self
            .load_chat_session(workspace, session_id)?
            .unwrap_or_default();
        let active_streaming = messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant" && m.status == "streaming");
        let active_cp = self.active_checkpoint(workspace, session_id)?;
        let prev_upto = active_cp.as_ref().map(|c| c.end_sequence);

        // 活跃流式轮内自动压缩：摘要覆盖了当前未完结流式段，仅写入独立临时游标
        // `agent_turn_compact_cursor`，绝不污染旧完成轮的正式 `agent_compact_checkpoint`。
        if let Some(streaming) = active_streaming {
            let covered_position = streaming
                .tools
                .iter()
                .filter(|t| t.status != "pending" && t.status != "running")
                .map(|t| t.position)
                .max()
                .unwrap_or(0);
            let cur = TurnCompactCursor {
                id: new_external_id("turn-compact"),
                session_id: session_id.to_string(),
                assistant_message_id: streaming.external_id.clone(),
                covered_position,
                base_checkpoint_id: active_cp.as_ref().map(|c| c.id.clone()),
                operation_id: new_external_id("turn-compact-op"),
                summary_text: summary_text.to_string(),
                model_label: model_label.to_string(),
                created_at_ms: now_ms(),
            };
            self.upsert_turn_compact_cursor(&cur)?;
            return Ok(AutoCompactPersisted {
                formal_checkpoint: None,
                cursor: Some(cur),
            });
        }

        // 无活跃流式轮：所有历史轮次均已完结，安全推进正式检查点。
        let completed_end_seq = messages
            .iter()
            .filter(|m| m.status != "streaming")
            .map(|m| m.sequence)
            .max();

        let formal_checkpoint = if let Some(end_seq) = completed_end_seq
            && prev_upto.is_none_or(|upto| end_seq > upto)
        {
            let expected_revision = self.session_revision(session_id)?;
            let committed = self.commit_compact(
                workspace,
                &CompactCommit {
                    session_id: session_id.to_string(),
                    expected_revision,
                    base_checkpoint_id: active_cp.as_ref().map(|c| c.id.clone()),
                    start_sequence: 0,
                    end_sequence: end_seq,
                    summary_text: summary_text.to_string(),
                    model_label: model_label.to_string(),
                    operation_id: new_external_id("autocompact"),
                },
            )?;
            Some(committed.checkpoint)
        } else {
            None
        };

        Ok(AutoCompactPersisted {
            formal_checkpoint,
            cursor: None,
        })
    }

    /// 会话归属校验：返回 internal id 或 None。
    fn owned_session(&self, workspace: &Path, session_id: &str) -> Result<Option<i64>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?)
    }
}

/// 活跃长轮次的临时轮内压缩游标（与正式 `agent_compact_checkpoint` 严格隔离）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCompactCursor {
    pub id: String,
    pub session_id: String,
    pub assistant_message_id: String,
    pub covered_position: i64,
    pub base_checkpoint_id: Option<String>,
    pub operation_id: String,
    pub summary_text: String,
    pub model_label: String,
    pub created_at_ms: i64,
}

/// 一次自动压缩持久化后的边界结果：区分已完结轮正式检查点与活跃段临时游标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoCompactPersisted {
    pub formal_checkpoint: Option<CompactCheckpoint>,
    pub cursor: Option<TurnCompactCursor>,
}

/// 读一行检查点。
fn read_checkpoint(row: &rusqlite::Row<'_>) -> rusqlite::Result<CompactCheckpoint> {
    Ok(CompactCheckpoint {
        id: row.get(0)?,
        sequence: row.get(1)?,
        operation_id: row.get(2)?,
        base_checkpoint_id: row.get(3)?,
        start_sequence: row.get(4)?,
        end_sequence: row.get(5)?,
        summary_text: row.get(6)?,
        model_label: row.get(7)?,
        kind: row
            .get::<_, String>(8)
            .ok()
            .and_then(|value| CompactKind::parse(&value))
            .unwrap_or(CompactKind::Compact),
        state: row.get(9)?,
        created_at_ms: row.get(10)?,
    })
}

/// 按检查点 id 读取。
fn checkpoint_by_id(connection: &Connection, id: &str) -> Result<Option<CompactCheckpoint>> {
    Ok(connection
        .query_row(
            r#"SELECT external_id, sequence, operation_id, base_checkpoint_id, start_sequence,
                      end_sequence, summary_text, model_label, kind, state, created_at_ms
               FROM agent_compact_checkpoint WHERE external_id = ?1"#,
            params![id],
            read_checkpoint,
        )
        .optional()?)
}

/// 按幂等键（`operation_id` 唯一）读取既有检查点及其归属 `session_id`。
fn checkpoint_by_operation(
    connection: &Connection,
    operation_id: &str,
) -> Result<Option<(String, CompactCheckpoint)>> {
    Ok(connection
        .query_row(
            r#"SELECT session_id, external_id, sequence, operation_id, base_checkpoint_id,
                      start_sequence, end_sequence, summary_text, model_label, kind, state,
                      created_at_ms
               FROM agent_compact_checkpoint WHERE operation_id = ?1"#,
            params![operation_id],
            |row| {
                let session_id: String = row.get(0)?;
                let checkpoint = CompactCheckpoint {
                    id: row.get(1)?,
                    sequence: row.get(2)?,
                    operation_id: row.get(3)?,
                    base_checkpoint_id: row.get(4)?,
                    start_sequence: row.get(5)?,
                    end_sequence: row.get(6)?,
                    summary_text: row.get(7)?,
                    model_label: row.get(8)?,
                    kind: row
                        .get::<_, String>(9)
                        .ok()
                        .and_then(|value| CompactKind::parse(&value))
                        .unwrap_or(CompactKind::Compact),
                    state: row.get(10)?,
                    created_at_ms: row.get(11)?,
                };
                Ok((session_id, checkpoint))
            },
        )
        .optional()?)
}

#[cfg(test)]
mod tests;

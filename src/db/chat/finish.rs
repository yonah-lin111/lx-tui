//! 聊天轮次终态与 v34 整轮吞吐/上下文写入。

use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::{
    ChatPart, Database, DbError, Result, TurnOutcome, TurnStats, Usage, now_ms, replace_parts,
    rewind,
};

impl Database {
    /// 冻结本用户轮的环境/运行时增量上下文（`None` 或空串清空）。
    ///
    /// 上下文在请求装配完成后才可知，因此在 `begin_turn` 之后单独写入；只允许写
    /// 属于该工作区、该会话的用户消息，否则返回 `SessionMissing`。
    pub fn set_user_message_turn_context(
        &self,
        workspace: &Path,
        user_message_id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let updated = self.conn.execute(
            r#"UPDATE agent_message
               SET turn_context = ?1
               WHERE external_id = ?2 AND role = 'user'
                 AND session_id IN (
                     SELECT external_id FROM agent_session WHERE workspace_id = ?3
                 )"#,
            params![
                context.filter(|text| !text.is_empty()),
                user_message_id,
                workspace_external
            ],
        )?;
        if updated == 0 {
            return Err(DbError::SessionMissing);
        }
        Ok(())
    }

    /// 终态提交：写最后 parts、状态、usage 与 session 时间；重复 finish 幂等。
    /// `usage` 同时作为消息级与会话级口径；需要区分账单时用 [`Self::finish_with_billing`]。
    pub fn finish(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: &[ChatPart],
        outcome: &TurnOutcome,
        usage: Usage,
    ) -> Result<()> {
        self.finish_with_billing(
            workspace,
            assistant_message_id,
            parts,
            outcome,
            usage,
            usage,
        )
    }

    /// 终态提交：消息行写最后一次响应的 `usage`，会话账单累计整轮 `billing`。
    /// 只累计实际返回的 provider 值；保留 position/完成时刻，不动已落库工具行。
    pub fn finish_with_billing(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: &[ChatPart],
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
    ) -> Result<()> {
        self.finish_with_optional_parts(
            workspace,
            assistant_message_id,
            Some(parts),
            outcome,
            usage,
            billing,
        )
    }

    /// 终态提交（带整轮吞吐快照）；口径与 [`Self::finish_with_billing`] 一致。
    pub fn finish_with_billing_and_stats(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
    ) -> Result<()> {
        self.finish_with_billing_stats_and_reason(
            workspace,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            stats,
            None,
        )
    }

    /// 终态提交（带整轮吞吐快照与可选细分中断原因）。
    #[allow(clippy::too_many_arguments)]
    pub fn finish_with_billing_stats_and_reason(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
        interrupt_reason: Option<&str>,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        self.finish_in_tx_with_reason(
            &transaction,
            &workspace_external,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            stats,
            interrupt_reason,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 终态提交；`parts: None` 表示不覆盖已落库的 parts。
    ///
    /// 旁路问答在面板关闭后仍可能完成：内存里没有该消息的投影时，绝不能拿空数组
    /// 覆盖最后一次 checkpoint 写下的正文。
    pub fn finish_with_optional_parts(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
    ) -> Result<()> {
        self.finish_with_optional_parts_and_stats(
            workspace,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            TurnStats::default(),
        )
    }

    /// 终态提交（事务外 + 整轮吞吐快照）。
    #[allow(clippy::too_many_arguments)]
    pub fn finish_with_optional_parts_and_stats(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        self.finish_with_optional_parts_and_stats_in_tx(
            &transaction,
            &workspace_external,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            stats,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 终态提交的事务内版本（带整轮吞吐快照）；调用方负责把回答者/批次更新放进同一事务。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_with_optional_parts_and_stats_in_tx(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        workspace_external: &str,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
    ) -> Result<()> {
        self.finish_in_tx_with_reason(
            transaction,
            workspace_external,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            stats,
            None,
        )
    }

    /// 终态提交（含账单、整轮吞吐、中断原因与最后有效步的输入构成估算）。
    #[allow(clippy::too_many_arguments)]
    pub fn finish_with_billing_stats_reason_and_estimate(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
        interrupt_reason: Option<&str>,
        context_input_estimate: Option<super::ContextInputEstimate>,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        self.finish_in_tx_with_reason_and_estimate(
            &transaction,
            &workspace_external,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            stats,
            interrupt_reason,
            context_input_estimate,
        )?;
        transaction.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_in_tx_with_reason(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        workspace_external: &str,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
        interrupt_reason: Option<&str>,
    ) -> Result<()> {
        self.finish_in_tx_with_reason_and_estimate(
            transaction,
            workspace_external,
            assistant_message_id,
            parts,
            outcome,
            usage,
            billing,
            stats,
            interrupt_reason,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_in_tx_with_reason_and_estimate(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        workspace_external: &str,
        assistant_message_id: &str,
        parts: Option<&[ChatPart]>,
        outcome: &TurnOutcome,
        usage: Usage,
        billing: Usage,
        stats: TurnStats,
        interrupt_reason: Option<&str>,
        context_input_estimate: Option<super::ContextInputEstimate>,
    ) -> Result<()> {
        let now = now_ms();
        // 已终态：同结果幂等返回，不重复累计 usage。
        let existing: Option<String> = transaction
            .query_row(
                r#"SELECT m.status FROM agent_message m
                   JOIN agent_session s ON s.external_id = m.session_id
                   WHERE m.external_id = ?1 AND s.workspace_id = ?2"#,
                params![assistant_message_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        match existing.as_deref() {
            None => return Err(DbError::SessionMissing),
            Some("streaming") => {}
            Some(_) => return Ok(()),
        }
        let session_id: String = transaction.query_row(
            "SELECT session_id FROM agent_message WHERE external_id = ?1",
            params![assistant_message_id],
            |row| row.get(0),
        )?;
        if let Some(parts) = parts {
            replace_parts(transaction, assistant_message_id, parts, now)?;
        }
        let (status, stop_reason, error_code) = match outcome {
            TurnOutcome::Complete { stop_reason } => ("complete", stop_reason.clone(), None),
            TurnOutcome::Interrupted => (
                "interrupted",
                None,
                interrupt_reason
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            ),
            TurnOutcome::Failed { error_code } => ("failed", None, Some(error_code.clone())),
        };
        let estimate_json = if usage.context_tokens().is_some() {
            context_input_estimate.and_then(|est| est.to_json())
        } else {
            None
        };
        transaction.execute(
            r#"UPDATE agent_message
               SET status = ?1, stop_reason = ?2, error_code = ?3,
                   input_tokens = ?4, output_tokens = ?5,
                   cache_read_tokens = ?6, cache_write_tokens = ?7,
                   completed_at_ms = ?8,
                   turn_output_tokens = COALESCE(?9, turn_output_tokens),
                   decode_ms = COALESCE(?10, decode_ms),
                   turn_duration_ms = COALESCE(?11, turn_duration_ms),
                   context_input_estimate_json = ?13
               WHERE external_id = ?12 AND status = 'streaming'"#,
            params![
                status,
                stop_reason,
                error_code,
                usage.input,
                usage.output,
                usage.cache_read,
                usage.cache_write,
                now,
                stats.output_tokens,
                stats.decode_ms,
                stats.duration_ms,
                assistant_message_id,
                estimate_json,
            ],
        )?;
        // session 聚合只计实际返回的 usage；None 不贡献假 0。账单口径用整轮 billing。
        if let (Some(input), Some(output)) = (billing.input, billing.output) {
            transaction.execute(
                r#"UPDATE agent_session
                   SET total_input_tokens = total_input_tokens + ?1,
                       total_output_tokens = total_output_tokens + ?2
                   WHERE external_id = ?3"#,
                params![input, output, session_id],
            )?;
        }
        transaction.execute(
            "UPDATE agent_session SET updated_at_ms = ?1, last_message_at_ms = ?1 WHERE external_id = ?2",
            params![now, session_id],
        )?;
        // 终态即封口本轮文件 scope：全部 mutation ACK 已在 finish_tool 前结算；
        // 仍有 prepared 记录时保持 capturing，恢复时按“证据不足”拒绝文件动作。
        rewind::seal_turn_scope(transaction, &session_id, assistant_message_id)?;
        // 活跃助手段结束时清理对应的轮内临时压缩游标，避免已完结段留下孤儿游标。
        transaction.execute(
            "DELETE FROM agent_turn_compact_cursor WHERE session_id = ?1 AND assistant_message_id = ?2",
            params![session_id, assistant_message_id],
        )?;
        Ok(())
    }
}

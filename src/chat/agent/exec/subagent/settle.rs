//! 子轮终态结算与自动压缩。
//!
//! 池控制入口（[`super::ExecSubagentPool`]）在子轮结束或自动压缩时把事件交回本模块，
//! 结算与报告落盘直接写 Database。

use std::time::Duration;

use crate::chat::agent::synthesize_partial_report_body;
use crate::chat::agent_loop::TurnOutcome as LoopOutcome;
use crate::db::chat::{CompactCommit, ReportPayload, TurnStats};
use crate::db::{Database, new_external_id, now_ms};

use super::*;

impl ExecSubagentPool {
    /// 取消并收割全部在途子 agent，提交 `interrupted` 终态。
    pub(crate) async fn shutdown_all(&mut self, db: &Database) {
        let handles: Vec<ChildHandle> = self.running.drain().map(|(_, handle)| handle).collect();
        for handle in &handles {
            let _ = handle.cancel_tx.send(true);
        }
        for mut handle in handles {
            if let Some(join) = handle.join_handle.take() {
                let _ = tokio::time::timeout(Duration::from_secs(5), join).await;
            }
            close_open_part(&mut handle.parts, &mut handle.open_part_index);
            if let Err(error) = db.finish_subagent_turn(
                &self.workspace,
                &handle.agent_id,
                &handle.child_assistant_id,
                &handle.parts,
                &TurnOutcome::Interrupted,
                Usage::default(),
                Usage::default(),
                Default::default(),
                None,
            ) {
                tracing::warn!(target: "lx::exec", code = error.code(), "subagent shutdown finish failed");
            }
            handle.processes.shutdown().await;
            crate::chat::tools::drop_reads(&handle.child_session_id);
        }
        self.resumed.clear();
        self.interrupted.clear();
        self.paused_by_interrupt.clear();
        self.closed.clear();
    }

    pub(super) fn finish(
        &mut self,
        db: &Database,
        agent_id: &str,
        child_session_id: &str,
        child_assistant_id: &str,
        child_user_message_id: &str,
        summary: TurnSummary,
    ) {
        let Some(mut handle) = self.running.remove(agent_id) else {
            return;
        };
        let was_interrupted_by_input = self.interrupted.remove(agent_id);
        let was_paused_by_interrupt = self.paused_by_interrupt.remove(agent_id);
        let was_closed = self.closed.remove(agent_id) || handle.closed_without_report;
        close_open_part(&mut handle.parts, &mut handle.open_part_index);
        let reason = summary.stop_reason();
        if matches!(reason, crate::chat::events::StopReason::Failed { .. }) {
            tracing::warn!(
                target: "lx::agent",
                session = %child_session_id,
                parent_session = %handle.parent_session_id,
                agent_id,
                role = handle.role.as_str(),
                child_user_message_id = %handle.child_user_message_id,
                reason = reason.as_str(),
                usage_input = summary.usage.input,
                usage_output = summary.usage.output,
                "subagent turn failed"
            );
        } else {
            tracing::info!(
                target: "lx::agent",
                session = %child_session_id,
                parent_session = %handle.parent_session_id,
                agent_id,
                role = handle.role.as_str(),
                child_user_message_id = %handle.child_user_message_id,
                reason = reason.as_str(),
                usage_input = summary.usage.input,
                usage_output = summary.usage.output,
                "subagent turn finished"
            );
        }
        let outcome = if was_closed {
            TurnOutcome::Interrupted
        } else {
            db_outcome(&summary.outcome)
        };
        // 沿用 claim 时冻结的策略：TUI 私聊轮即使被 exec resume 也不自动汇报。
        let report = if was_closed || !handle.notify_parent {
            None
        } else {
            let (files_changed, changed_paths) = db
                .list_changed_paths(&self.workspace, child_session_id, child_user_message_id)
                .unwrap_or_default();
            let mut body = last_text_body(&handle.parts, &handle.tool_positions);
            // 非正常收尾或 Explorer 触顶无工具总结（`partial_reason == Some("step_limit")`）：
            // 即使已有正文也补上半程汇报头，让父 agent 明确这是截断/未查全结果。
            let is_step_limit_partial = summary.partial_reason.as_deref() == Some("step_limit");
            if (!matches!(summary.outcome, LoopOutcome::Complete) || is_step_limit_partial)
                && !body.starts_with("[Partial report")
            {
                body = synthesize_partial_report_body(
                    &body,
                    completed_tools(db, &self.workspace, child_session_id, child_assistant_id),
                    &changed_paths,
                    partial_reason_label(&summary),
                );
            }
            Some(ReportPayload {
                title: handle.title.clone(),
                body,
                files_changed,
                changed_paths,
                duration_ms: Some(now_ms().saturating_sub(handle.started_at_ms).max(0)),
            })
        };
        if let Err(error) = db.finish_subagent_turn(
            &self.workspace,
            agent_id,
            child_assistant_id,
            &handle.parts,
            &outcome,
            summary.usage,
            summary.billing,
            TurnStats {
                output_tokens: (summary.throughput.output_tokens > 0)
                    .then_some(summary.throughput.output_tokens),
                decode_ms: (summary.throughput.decode_ms > 0)
                    .then_some(summary.throughput.decode_ms),
                duration_ms: Some(now_ms().saturating_sub(handle.started_at_ms).max(0)),
            },
            report.as_ref(),
        ) {
            tracing::warn!(target: "lx::exec", code = error.code(), "subagent finish failed");
        }
        let mut continued = false;
        if was_closed {
            self.resumed.remove(agent_id);
        } else {
            match &summary.outcome {
                LoopOutcome::Complete => {
                    if was_paused_by_interrupt {
                        // interrupt 与自然完成竞争：保持 idle，队列仍暂停等显式 resume/send_input。
                        self.paused_by_interrupt.insert(agent_id.to_string());
                        self.resumed.insert(agent_id.to_string());
                    } else if self.resumed.contains(agent_id) {
                        let has_triggerable = db
                            .has_triggerable_queued_input(
                                &self.workspace,
                                &handle.parent_session_id,
                                agent_id,
                            )
                            .unwrap_or(false);
                        if has_triggerable {
                            match self.launch_next_queued(
                                db,
                                &handle.parent_session_id,
                                agent_id,
                                Some(handle.done_tx.clone()),
                            ) {
                                Ok(true) => continued = true,
                                Ok(false) => {
                                    self.resumed.remove(agent_id);
                                }
                                // 队首输入 blocked（如 image_missing）：保留队列，停止继续消费。
                                Err(_) => {}
                            }
                        } else {
                            let has_queued = db
                                .next_queued_input(
                                    &self.workspace,
                                    &handle.parent_session_id,
                                    agent_id,
                                )
                                .ok()
                                .flatten()
                                .is_some();
                            if has_queued {
                                self.resumed.insert(agent_id.to_string());
                            } else {
                                self.resumed.remove(agent_id);
                            }
                        }
                    }
                }
                LoopOutcome::Interrupted => {
                    if was_interrupted_by_input {
                        self.resumed.insert(agent_id.to_string());
                        match self.launch_next_queued(
                            db,
                            &handle.parent_session_id,
                            agent_id,
                            Some(handle.done_tx.clone()),
                        ) {
                            Ok(true) => continued = true,
                            Ok(false) => {
                                self.resumed.remove(agent_id);
                            }
                            Err(_) => {}
                        }
                    } else if was_paused_by_interrupt || summary.budget_exceeded {
                        // 保留暂停标记：`cancel_input` 不得越过 interrupt / 预算熔断自动续跑队列。
                        self.paused_by_interrupt.insert(agent_id.to_string());
                        self.resumed.insert(agent_id.to_string());
                    } else {
                        self.resumed.remove(agent_id);
                        let _ = db.close_idle_subagent(
                            &self.workspace,
                            &handle.parent_session_id,
                            agent_id,
                        );
                    }
                }
                LoopOutcome::Failed { .. } => {
                    self.resumed.remove(agent_id);
                }
            }
        }
        let processes = Arc::clone(&handle.processes);
        let session_id = handle.child_session_id.clone();
        tokio::spawn(async move {
            processes.shutdown().await;
            crate::chat::tools::drop_reads(&session_id);
        });
        if !continued {
            let _ = handle.done_tx.send(true);
        }
    }

    /// 自动压缩：把摘要写成子会话检查点后回执（失败不吞错）。
    pub(super) fn commit_compact(
        &self,
        db: &Database,
        child_session_id: &str,
        notice: &AutoCompactNotice,
    ) -> Result<(), HostError> {
        let messages = db
            .load_chat_session(&self.workspace, child_session_id)
            .map_err(db_failed)?
            .unwrap_or_default();
        let end_sequence = messages
            .iter()
            .map(|message| message.sequence)
            .max()
            .unwrap_or(0);
        let base_checkpoint_id = db
            .active_checkpoint(&self.workspace, child_session_id)
            .map_err(db_failed)?
            .map(|checkpoint| checkpoint.id);
        let expected_revision = db.session_revision(child_session_id).map_err(db_failed)?;
        db.commit_compact(
            &self.workspace,
            &CompactCommit {
                session_id: child_session_id.to_string(),
                expected_revision,
                base_checkpoint_id,
                start_sequence: 0,
                end_sequence,
                summary_text: notice.summary.clone(),
                model_label: notice.model_label.clone(),
                operation_id: new_external_id("autocompact"),
            },
        )
        .map_err(db_failed)?;
        Ok(())
    }
}

fn db_outcome(outcome: &LoopOutcome) -> TurnOutcome {
    match outcome {
        LoopOutcome::Complete => TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        LoopOutcome::Interrupted => TurnOutcome::Interrupted,
        LoopOutcome::Failed { code } => TurnOutcome::Failed {
            error_code: code.clone(),
        },
    }
}

/// 取本轮最后一次工具调用之后的全部非空 `text` part 拼接
/// （跳过中间穿插的 `reasoning`，仅在工具边界截断；若结尾全是工具则回退最近工具段之前的文本）。
/// 跨 `reasoning` 拼接时若边界两侧均无空白则补 `\n\n` 防粘连；相邻 `text`（如签名拆分）直连。
/// 调用方保证 `parts` 与 `tool_positions` 的 `position` 互不冲突（DB 事务保证唯一）。
pub(crate) fn last_text_body(parts: &[ChatPart], tool_positions: &[i64]) -> String {
    enum Entry<'a> {
        Part(&'a ChatPart),
        Tool,
    }
    let mut timeline: Vec<(i64, Entry<'_>)> = parts
        .iter()
        .map(|part| (part.position, Entry::Part(part)))
        .chain(tool_positions.iter().map(|&pos| (pos, Entry::Tool)))
        .collect();
    timeline.sort_by_key(|(pos, _)| *pos);

    let mut chunks: Vec<(&str, bool)> = Vec::new();
    let mut found = false;
    let mut saw_reasoning_after = false;
    for (_, entry) in timeline.into_iter().rev() {
        match entry {
            Entry::Part(part) if part.kind == "text" => {
                if part.content.trim().is_empty() {
                    if found && !saw_reasoning_after {
                        chunks.push((part.content.as_str(), false));
                    }
                    continue;
                }
                chunks.push((part.content.as_str(), saw_reasoning_after));
                found = true;
                saw_reasoning_after = false;
            }
            Entry::Part(part) if part.kind == "reasoning" && found => {
                saw_reasoning_after = true;
            }
            Entry::Tool if found => break,
            _ => {}
        }
    }
    if !found {
        return String::new();
    }
    chunks.reverse();
    let mut joined = String::new();
    for (idx, (chunk, separated_after)) in chunks.iter().enumerate() {
        joined.push_str(chunk);
        if *separated_after
            && let Some((next_chunk, _)) = chunks.get(idx + 1)
            && !joined.chars().last().is_some_and(char::is_whitespace)
            && !next_chunk.chars().next().is_some_and(char::is_whitespace)
        {
            joined.push_str("\n\n");
        }
    }
    if joined.trim().is_empty() {
        String::new()
    } else {
        joined
    }
}

/// 本轮已结算的工具调用数（半程汇报正文用）。
fn completed_tools(
    db: &Database,
    workspace: &std::path::Path,
    child_session: &str,
    child_assistant_id: &str,
) -> usize {
    db.load_chat_session(workspace, child_session)
        .ok()
        .flatten()
        .and_then(|messages| {
            messages
                .into_iter()
                .find(|message| message.external_id == child_assistant_id)
        })
        .map(|message| message.tools.len())
        .unwrap_or_default()
}

/// 半程汇报的停止原因标签（英文稳定值，写进正文）。
fn partial_reason_label(summary: &TurnSummary) -> &'static str {
    if summary.partial_reason.as_deref() == Some("step_limit") {
        return "step_limit";
    }
    if summary.budget_exceeded {
        return "budget_exceeded";
    }
    match summary.outcome {
        LoopOutcome::Interrupted => "interrupted",
        LoopOutcome::Failed { .. } => "failed",
        LoopOutcome::Complete => "complete",
    }
}

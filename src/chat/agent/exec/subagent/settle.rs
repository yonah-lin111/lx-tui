//! 子轮等待、自动续等与终态结算。
//!
//! 池控制入口（[`super::ExecSubagentPool`]）在超时或子轮结束时把事件交回本模块：
//! 等待只读池内状态，结算与报告领取直接写 Database。

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::{oneshot, watch};

use crate::chat::agent::{
    AgentStatusView, MAX_WAIT_TARGETS, SubagentReportView, synthesize_partial_report_body,
};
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
        for (_, pending) in self.waits.drain() {
            let _ = pending.reply.send(Err(HostError::Cancelled));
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
            if matches!(summary.outcome, LoopOutcome::Failed { .. }) {
                self.wake_all_waits_on_failure(db, agent_id);
            }
        }
    }

    /// `wait_for=all` 等待期间若有任一目标进入 `failed`，立刻提前唤醒等待者，不再等到全部结束或超时。
    fn wake_all_waits_on_failure(&mut self, db: &Database, failed_agent_id: &str) {
        let wake_ids: Vec<u64> = self
            .waits
            .iter()
            .filter(|(_, pending)| {
                pending.mode == WaitMode::All
                    && pending
                        .targets
                        .iter()
                        .any(|target| target == failed_agent_id)
            })
            .map(|(&wait_id, _)| wait_id)
            .collect();
        for wait_id in wake_ids {
            let Some(pending) = self.waits.remove(&wait_id) else {
                continue;
            };
            if pending.cancelled.load(Ordering::Relaxed) || *pending.parent_cancel.borrow() {
                let _ = pending.reply.send(Err(HostError::Cancelled));
                continue;
            }
            let outcome = self.settle_wait(
                db,
                &pending.targets,
                false,
                pending.all,
                pending.mode,
                &pending.caller_session,
            );
            let _ = pending.reply.send(outcome);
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

    pub(super) fn wait(
        &mut self,
        db: &Database,
        requested: Vec<String>,
        mode: WaitMode,
        timeout_ms: u64,
        parent_cancel: &watch::Receiver<bool>,
        reply: oneshot::Sender<Result<SubagentOutcome, HostError>>,
    ) {
        let all = requested.is_empty();
        let (root_session, _, caller_path) = db
            .resolve_session_tree_root(&self.workspace, &self.parent_session_id)
            .unwrap_or_else(|_| {
                (
                    self.parent_session_id.clone(),
                    0,
                    crate::chat::agent::ROOT_AGENT_PATH.to_string(),
                )
            });
        let records = db
            .list_subagent_tree(&self.workspace, &root_session)
            .unwrap_or_else(|_| {
                db.list_subagents(&self.workspace, &self.parent_session_id)
                    .unwrap_or_default()
            });
        let mut unique: Vec<String> = if all {
            // 空 targets 等「我的后代」：只看严格后代，绝不等待调用者自己
            // （嵌套 executor 会因此等自己的 done 信号而永久死锁）；
            // 同时过滤已完成且报告已交付、或仅 resume 停在 idle 尚未发新任务的旧 agent。
            let queues = self.tree_queue_states(db, &records);
            let pending_agent_ids: HashSet<String> = db
                .pending_reports(&self.workspace, &self.parent_session_id)
                .unwrap_or_default()
                .into_iter()
                .map(|report| report.agent_id)
                .collect();
            let mut selected: Vec<String> = records
                .iter()
                .filter(|record| {
                    if record.child_session_id == self.parent_session_id
                        || !crate::chat::agent::is_strict_descendant_path(
                            &caller_path,
                            &record.agent_path,
                        )
                    {
                        return false;
                    }
                    let is_running = self
                        .running
                        .get(&record.agent_id)
                        .is_some_and(|handle| !handle.closed_without_report)
                        || record.status == STATUS_RUNNING;
                    let has_queued = queues
                        .get(&record.agent_id)
                        .is_some_and(|queue| queue.queued_count > 0);
                    // 仅计归属当前调用者父会话的未交付报告，不把孙 agent 报告误算到祖辈上。
                    let has_pending_report = record.parent_session_id == self.parent_session_id
                        && pending_agent_ids.contains(&record.agent_id);
                    is_running || has_queued || has_pending_report
                })
                .map(|record| record.agent_id.clone())
                .collect();
            // 防竞态：补充仅在内存运行但尚未出现在 DB 列表里的严格后代。
            for handle in self.running.values() {
                if !handle.closed_without_report
                    && handle.child_session_id != self.parent_session_id
                    && crate::chat::agent::is_strict_descendant_path(
                        &caller_path,
                        &handle.agent_path,
                    )
                    && !selected.contains(&handle.agent_id)
                {
                    selected.push(handle.agent_id.clone());
                }
            }
            selected
        } else {
            let mut resolved = Vec::with_capacity(requested.len());
            for target in requested {
                let trimmed = target.trim();
                let record = records.iter().find(|r| {
                    crate::chat::agent::matches_agent_target(
                        &r.agent_id,
                        r.nickname.as_deref(),
                        Some(&r.agent_path),
                        &caller_path,
                        trimmed,
                    )
                });
                if record.is_some_and(|r| {
                    r.child_session_id == self.parent_session_id
                        || r.agent_path.eq_ignore_ascii_case(&caller_path)
                }) {
                    let _ = reply.send(Err(failed("subagent cannot wait on itself")));
                    return;
                }
                resolved.push(record.map_or_else(|| target.clone(), |r| r.agent_id.clone()));
            }
            resolved
        };
        if !all {
            let mut seen = HashSet::new();
            unique.retain(|target| seen.insert(target.clone()));
        }
        if !all && unique.len() > MAX_WAIT_TARGETS {
            let _ = reply.send(Err(failed("invalid wait targets")));
            return;
        }
        if !all
            && unique.iter().any(|target| {
                !records.iter().any(|record| &record.agent_id == target)
                    && !self.running.contains_key(target)
            })
        {
            let _ = reply.send(Err(failed(NOT_FOUND_CODE)));
            return;
        }
        let any_done = unique
            .iter()
            .any(|target| !self.running.contains_key(target));
        let none_running = unique
            .iter()
            .all(|target| !self.running.contains_key(target));
        let any_failed = mode == WaitMode::All
            && unique.iter().any(|target| {
                !self.running.contains_key(target)
                    && !self.resumed.contains(target)
                    && records.iter().any(|record| {
                        &record.agent_id == target
                            && record.status == crate::chat::agent::AgentStatus::Failed.as_str()
                    })
            });
        if (mode == WaitMode::Any && any_done) || none_running || any_failed {
            let outcome = self.settle_wait(db, &unique, false, all, mode, &self.parent_session_id);
            let _ = reply.send(outcome);
            return;
        }
        let receivers: Vec<watch::Receiver<bool>> = unique
            .iter()
            .filter_map(|target| {
                self.running
                    .get(target)
                    .map(|handle| handle.done_tx.subscribe())
            })
            .collect();
        if receivers.is_empty() {
            let outcome = self.settle_wait(db, &unique, false, all, mode, &self.parent_session_id);
            let _ = reply.send(outcome);
            return;
        }
        if *parent_cancel.borrow() {
            let _ = reply.send(Err(HostError::Cancelled));
            return;
        }
        let timeout_ms = timeout_ms.min(crate::chat::agent::MAX_WAIT_TIMEOUT_MS);
        // `timeout_ms` 为真实截止时间，不再对 `wait_for=all` 无限自动续等。
        let auto_continue = false;
        self.enqueue_wait(
            unique,
            all,
            mode,
            timeout_ms,
            auto_continue,
            self.parent_session_id.clone(),
            parent_cancel.clone(),
            receivers,
            reply,
        );
    }

    /// 登记一次等待并派生 watcher；超时/取消经事件循环回到 [`Self::handle_wait_ready`]。
    #[allow(clippy::too_many_arguments)]
    fn enqueue_wait(
        &mut self,
        targets: Vec<String>,
        all: bool,
        mode: WaitMode,
        timeout_ms: u64,
        auto_continue: bool,
        caller_session: String,
        parent_cancel: watch::Receiver<bool>,
        receivers: Vec<watch::Receiver<bool>>,
        reply: oneshot::Sender<Result<SubagentOutcome, HostError>>,
    ) {
        let wait_id = self.next_wait_id;
        self.next_wait_id = self.next_wait_id.saturating_add(1);
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.waits.insert(
            wait_id,
            PendingWait {
                targets,
                all,
                mode,
                timeout_ms,
                auto_continue,
                caller_session,
                parent_cancel: parent_cancel.clone(),
                reply,
                cancelled: Arc::clone(&cancelled),
            },
        );
        let sender = self.sender.clone();
        tokio::spawn(async move {
            let cancelled_task = async {
                let mut parent_cancel = parent_cancel;
                loop {
                    if *parent_cancel.borrow() {
                        return;
                    }
                    if parent_cancel.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            };
            tokio::select! {
                _ = cancelled_task => {
                    cancelled.store(true, Ordering::Relaxed);
                    let _ = sender.send(ExecLoopEvent::Subagent(ExecSubagentEvent::WaitReady { wait_id, timed_out: true }));
                }
                timed_out = wait_until(mode, receivers, Duration::from_millis(timeout_ms)) => {
                    let _ = sender.send(ExecLoopEvent::Subagent(ExecSubagentEvent::WaitReady { wait_id, timed_out }));
                }
            }
        });
    }

    pub(super) fn handle_wait_ready(&mut self, db: &Database, wait_id: u64, timed_out: bool) {
        let Some(pending) = self.waits.remove(&wait_id) else {
            return;
        };
        if pending.cancelled.load(Ordering::Relaxed) {
            let _ = pending.reply.send(Err(HostError::Cancelled));
            return;
        }
        if *pending.parent_cancel.borrow() {
            let _ = pending.reply.send(Err(HostError::Cancelled));
            return;
        }
        // `wait_for=all` 把 timeout 当作内部重检周期：仍有目标在跑就续等。
        if timed_out && pending.auto_continue {
            let receivers: Vec<watch::Receiver<bool>> = pending
                .targets
                .iter()
                .filter_map(|target| {
                    self.running
                        .get(target)
                        .map(|handle| handle.done_tx.subscribe())
                })
                .collect();
            if !receivers.is_empty() {
                let timeout_ms = pending.timeout_ms.max(500);
                self.enqueue_wait(
                    pending.targets,
                    pending.all,
                    pending.mode,
                    timeout_ms,
                    true,
                    pending.caller_session,
                    pending.parent_cancel,
                    receivers,
                    pending.reply,
                );
                return;
            }
        }
        // 所有目标恰好在超时后结束：不把 timed_out 交给模型。
        let still_running = pending
            .targets
            .iter()
            .any(|target| self.running.contains_key(target));
        let timed_out = timed_out && still_running;
        let outcome = self.settle_wait(
            db,
            &pending.targets,
            timed_out,
            pending.all,
            pending.mode,
            &pending.caller_session,
        );
        let _ = pending.reply.send(outcome);
    }

    fn settle_wait(
        &self,
        db: &Database,
        targets: &[String],
        timed_out: bool,
        all: bool,
        mode: WaitMode,
        caller_session: &str,
    ) -> Result<SubagentOutcome, HostError> {
        let (root_session, _, _) = db
            .resolve_session_tree_root(&self.workspace, &self.parent_session_id)
            .unwrap_or_else(|_| {
                (
                    self.parent_session_id.clone(),
                    0,
                    crate::chat::agent::ROOT_AGENT_PATH.to_string(),
                )
            });
        let records = db
            .list_subagent_tree(&self.workspace, &root_session)
            .unwrap_or_default();
        let queues = self.tree_queue_states(db, &records);
        let mut agents = Vec::new();
        for target in targets {
            let Some(record) = records.iter().find(|record| &record.agent_id == target) else {
                continue;
            };
            let mut bodies = Vec::new();
            // 报告只归真实父会话所有：根等待不得偷走孙 agent 交给中间 agent 的报告。
            if !self.running.contains_key(target) && record.parent_session_id == caller_session {
                let pending = db
                    .pending_reports(&self.workspace, &record.parent_session_id)
                    .unwrap_or_default();
                let mut claimed = Vec::new();
                for item in pending.iter().filter(|item| &item.agent_id == target) {
                    if let Some(view) = SubagentReportView::from_json(&item.report_json) {
                        bodies.push(view.body_with_changed_paths());
                        claimed.push(item.report_id.clone());
                    }
                }
                if !claimed.is_empty() {
                    let _ = db.mark_reports_delivered_in_batch(
                        &self.workspace,
                        &record.parent_session_id,
                        &claimed,
                    );
                }
            }
            agents.push(AgentStatusView {
                agent_id: record.agent_id.clone(),
                nickname: record.nickname.clone(),
                agent_path: Some(record.agent_path.clone()),
                title: record.title.clone(),
                role: record.role,
                status: self.projected_status(record, queues.get(target)),
                stopped_by_user: false,
                report: (!bodies.is_empty()).then(|| bodies.join("\n\n")),
                progress: None,
            });
        }
        let has_failed = agents
            .iter()
            .any(|a| a.status == crate::chat::agent::AgentStatus::Failed.as_str());
        if timed_out || (mode == WaitMode::All && has_failed) {
            for progress in self.collect_running_progress(db, targets, now_ms()) {
                tracing::info!(
                    target: "lx::exec::subagent",
                    agent_id = %progress.agent_id,
                    tool_steps = progress.tool_steps,
                    last_tool = progress.last_tool.as_deref().unwrap_or("-"),
                    elapsed_ms = progress.elapsed_ms,
                    timed_out,
                    "exec wait_agent settled with running subagent progress"
                );
                if let Some(view) = agents.iter_mut().find(|a| a.agent_id == progress.agent_id) {
                    view.progress = Some(crate::chat::agent::RunningAgentProgress {
                        tool_steps: progress.tool_steps,
                        last_tool: progress.last_tool,
                        elapsed_ms: progress.elapsed_ms,
                    });
                }
            }
        }
        Ok(SubagentOutcome::Waited {
            timed_out,
            agents,
            all,
            mode,
        })
    }

    /// 采集运行中子代理的实时进度摘要（已执行工具步数、最近工具名、已运行时长）。
    pub(super) fn collect_running_progress(
        &self,
        db: &Database,
        targets: &[String],
        now_ms_val: i64,
    ) -> Vec<ExecRunningProgress> {
        let mut progress = Vec::new();
        for target in targets {
            let Some(handle) = self.running.get(target) else {
                continue;
            };
            let (tool_steps, last_tool) = running_tool_stats(
                db,
                &self.workspace,
                &handle.child_session_id,
                &handle.child_assistant_id,
            );
            progress.push(ExecRunningProgress {
                agent_id: handle.agent_id.clone(),
                tool_steps,
                last_tool,
                elapsed_ms: now_ms_val.saturating_sub(handle.started_at_ms).max(0),
            });
        }
        progress
    }
}

/// 无头 exec 模式运行中子代理的进度快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExecRunningProgress {
    pub agent_id: String,
    pub tool_steps: usize,
    pub last_tool: Option<String>,
    pub elapsed_ms: i64,
}

fn running_tool_stats(
    db: &Database,
    workspace: &std::path::Path,
    child_session: &str,
    child_assistant_id: &str,
) -> (usize, Option<String>) {
    let tools = db
        .load_chat_session(workspace, child_session)
        .ok()
        .flatten()
        .and_then(|messages| {
            messages
                .into_iter()
                .find(|message| message.external_id == child_assistant_id)
        })
        .map(|message| message.tools)
        .unwrap_or_default();
    let count = tools.len();
    let last = tools.last().map(|tool| tool.name.clone());
    (count, last)
}

/// 等任一 / 全部完成；超时返回 true。
async fn wait_until(
    mode: WaitMode,
    receivers: Vec<watch::Receiver<bool>>,
    timeout: Duration,
) -> bool {
    let mut set = tokio::task::JoinSet::new();
    for mut receiver in receivers {
        set.spawn(async move {
            loop {
                if *receiver.borrow() {
                    return;
                }
                if receiver.changed().await.is_err() {
                    return;
                }
            }
        });
    }
    let timed_out = match mode {
        WaitMode::Any => tokio::time::timeout(timeout, async {
            let _ = set.join_next().await;
        })
        .await
        .is_err(),
        WaitMode::All => {
            tokio::time::timeout(timeout, async { while set.join_next().await.is_some() {} })
                .await
                .is_err()
        }
    };
    set.abort_all();
    timed_out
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
            Entry::Part(part) if part.kind == "reasoning" => {
                if found {
                    saw_reasoning_after = true;
                }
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

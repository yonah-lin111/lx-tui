//! 统一后台任务汇报协调器（subagent / external / 后台 shell）。
//!
//! 对齐 `opencode-v2` 的后台完成通知机制：
//! - 三类后台任务（subagent、external ACP agent、后台 `exec_command`）合并在同一批中收集；
//! - 模型侧输入统一渲染为 `<background-result kind="subagent|external|shell" ...>` XML；
//! - TUI 历史与 DB 持久化向后兼容复用 `SubagentReportView` 与 `subagent_report_json`；
//! - 父会话空闲时立即开启自动回合投递（`drain_if_idle`）；
//! - 父会话忙碌时由 `HasPendingSteers` + `steer::deliver` 在下一 step 边界以 synthetic steer 批量注入。

use crate::app::state::{AppState, RequestState};
use crate::app::update;
use crate::chat::agent::{AgentRole, SubagentReportView, reports_to_json};
use crate::chat::background_result::{
    BackgroundResultEntry, BackgroundResultKind, StillRunningItem, format_duration_attr,
    render_background_results,
};
use crate::chat::hybrid::ExternalAgentStatus;
use crate::db::chat::ModelSnapshot;
use crate::db::now_ms;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::ChatStreams;

/// 单次收集并合并后的后台汇报批次（覆盖 subagent + external + shell）。
pub(crate) struct CollectedBackgroundBatch {
    pub envelope_xml: String,
    pub reports: Vec<SubagentReportView>,
    pub reports_json: String,
    pub subagent_agent_ids: Vec<String>,
    pub subagent_report_ids: Vec<String>,
    pub external_agent_ids: Vec<String>,
    pub shell_process_ids: Vec<u64>,
}

/// 父窗格是否空闲且没有排队提交、前台运行中 `!cmd`、主会话 compact、待生效动作或用户 pending steer。
pub(crate) fn parent_idle(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.chat.request, RequestState::Idle)
            && !target.lx.compact.is_running()
            && target.lx.pending_build_after_compact.is_none()
            && crate::app::update::compact_owner_pane(state, pane).is_none()
            && target.lx.chat.queue.is_empty()
            && !target.lx.chat.has_running_shell()
            && target.lx.pending_actions.is_empty()
            && target.lx.chat.pending_steers.is_empty()
    })
}

/// 指定父会话是否存在满足分批屏障、可立即投递的后台完成汇报（subagent / external / shell）。
///
/// 忙碌态步边界（`AgentHostEvent::HasPendingSteers` / synthetic steer）与空闲态唤醒共用同一分批屏障，
/// 避免同批次并行子代理尚未全齐时提前切段注入引发多余“等待其余子代理”空转。
pub(crate) fn has_pending_for_session(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    has_ready_batch_for_idle_drain(state, streams, persistence, pane, session_id)
}

/// 收集指定父会话当前所有已就绪的后台汇报，合并为单批 `<background-result>` XML + 汇报卡视图。
pub(crate) fn collect_pending(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> Option<CollectedBackgroundBatch> {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.main_stopped)
    {
        return None;
    }
    let workspace = state.chat_session_key_for_pane(pane)?;
    let now = now_ms();

    let mut entries = Vec::new();
    let mut reports = Vec::new();
    let mut subagent_agent_ids = Vec::new();
    let mut subagent_report_ids = Vec::new();
    let mut external_agent_ids = Vec::new();
    let mut shell_process_ids = Vec::new();

    // 1. Subagent 待投汇报（来自 DB `agent_subagent_report`）。
    if let Some(database) = persistence.database()
        && let Ok(pending) = database.pending_reports(&workspace, session_id)
    {
        for record in pending {
            let Some(report) = SubagentReportView::from_json(&record.report_json) else {
                tracing::warn!(
                    agent_id = %record.agent_id,
                    report_id = %record.report_id,
                    "subagent report JSON invalid"
                );
                let _ = database.mark_reports_delivered_in_batch(
                    &workspace,
                    session_id,
                    std::slice::from_ref(&record.report_id),
                );
                continue;
            };
            if !subagent_agent_ids.contains(&record.agent_id) {
                subagent_agent_ids.push(record.agent_id);
            }
            subagent_report_ids.push(record.report_id);
            let mut meta = vec![("role".to_string(), report.role.as_str().to_string())];
            if let Some(nick) = report.nickname.as_deref().filter(|s| !s.is_empty()) {
                meta.push(("nickname".to_string(), nick.to_string()));
            }
            if let Some(ms) = report.duration_ms {
                meta.push(("duration".to_string(), format_duration_attr(ms)));
            }
            entries.push(BackgroundResultEntry {
                kind: BackgroundResultKind::Subagent,
                id: report.agent_id.clone(),
                state: report.status.clone(),
                description: report.title.clone(),
                meta,
                body: report.body_with_changed_paths(),
            });
            reports.push(report);
        }
    }

    // 2. External ACP Agent 待投汇报。
    let pending_external = super::hybrid::settle::collect_undelivered_reports_for_session(
        streams,
        persistence.database(),
        &workspace,
        session_id,
    );
    for item in pending_external {
        external_agent_ids.push(item.agent_id.clone());
        let state_str = match item.status {
            ExternalAgentStatus::Failed => "failed",
            ExternalAgentStatus::Cancelled => "cancelled",
            ExternalAgentStatus::Interrupted => "interrupted",
            _ => "completed",
        };
        let mut meta = vec![("provider".to_string(), item.provider.clone())];
        if let Some(ms) = item.duration_ms {
            meta.push(("duration".to_string(), format_duration_attr(ms)));
        }
        entries.push(BackgroundResultEntry {
            kind: BackgroundResultKind::External,
            id: item.agent_id.clone(),
            state: state_str.to_string(),
            description: item.title.clone(),
            meta,
            body: item.body.clone(),
        });
        reports.push(SubagentReportView {
            agent_id: item.agent_id,
            nickname: Some(item.provider),
            title: item.title,
            role: AgentRole::Executor,
            status: match item.status {
                ExternalAgentStatus::Failed => "failed".to_string(),
                ExternalAgentStatus::Cancelled => "cancelled".to_string(),
                _ => "completed".to_string(),
            },
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: item.duration_ms,
            body: item.body,
            output_truncated: false,
            delivered_at_ms: now,
        });
    }

    // 3. 后台 Shell (`exec_command`) 待投汇报。
    if let Some(shell_items) = streams.pending_shell_reports.get(session_id) {
        for item in shell_items {
            shell_process_ids.push(item.process_id);
            let mut meta = Vec::new();
            if let Some(code) = item.exit_code {
                meta.push(("exit_code".to_string(), code.to_string()));
            }
            if let Some(ms) = item.duration_ms {
                meta.push(("duration".to_string(), format_duration_attr(ms)));
            }
            let output_truncated =
                item.output_truncated || item.output_start > 0 || item.dropped_bytes > 0;
            let model_state = match item.state.as_str() {
                "error" | "timed_out" | "interrupted" | "cancelled" | "failed" => {
                    item.state.as_str()
                }
                "completed" | "exited" if item.exit_code == Some(0) => "completed",
                _ => "failed",
            };
            let model_body = match crate::chat::tools::summarize_shell_verification(
                model_state,
                item.exit_code,
                &item.output,
                output_truncated,
            ) {
                Some(summary) => format!("[verification_summary: {summary}]\n{}", item.output),
                None => item.output.clone(),
            };
            entries.push(BackgroundResultEntry {
                kind: BackgroundResultKind::Shell,
                id: format!("sh_{}", item.process_id),
                state: model_state.to_string(),
                description: item.command.clone(),
                meta,
                body: model_body,
            });
            let card_title = match item.exit_code {
                Some(code) => format!("{} (exit {code})", item.command),
                None => item.command.clone(),
            };
            let card_status = model_state;
            reports.push(
                SubagentReportView::shell_report(
                    item.process_id,
                    card_title,
                    card_status.to_string(),
                    item.duration_ms,
                    item.output.clone(),
                    item.completed_at_ms,
                )
                .with_output_truncated(output_truncated),
            );
        }
    }

    if entries.is_empty() {
        return None;
    }

    let still_running = collect_still_running_all(streams, session_id);
    let envelope_xml = render_background_results(&entries, &still_running);
    let reports_json = reports_to_json(&reports);

    Some(CollectedBackgroundBatch {
        envelope_xml,
        reports,
        reports_json,
        subagent_agent_ids,
        subagent_report_ids,
        external_agent_ids,
        shell_process_ids,
    })
}

/// 收集仍在后台运行中的 subagent / external / shell 清单（供 `<background-result>` 尾部附注）。
fn collect_still_running_all(streams: &ChatStreams, session_id: &str) -> Vec<StillRunningItem> {
    let mut items = Vec::new();

    // 1. Subagents
    let mut sub_lines: Vec<(String, String)> = streams
        .subagents
        .values()
        .filter(|h| {
            h.parent.session == session_id
                && h.status == super::subagent::STATUS_RUNNING
                && !h.closed_without_report
                && !h.stopped_by_user
                && !streams.user_stopped.contains(&h.agent_id)
        })
        .map(|h| {
            let name = h
                .nickname
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&h.agent_id);
            (
                h.agent_id.clone(),
                format!(
                    "{name} (id={}, role={}): {}",
                    h.agent_id,
                    h.role.as_str(),
                    h.title
                ),
            )
        })
        .collect();
    sub_lines.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, summary) in sub_lines {
        items.push(StillRunningItem {
            kind: BackgroundResultKind::Subagent,
            summary,
        });
    }

    // 2. External ACP agents
    for summary in super::hybrid::settle::collect_running_external_summaries(streams, session_id) {
        items.push(StillRunningItem {
            kind: BackgroundResultKind::External,
            summary,
        });
    }

    // 3. Backgrounded running shells
    if let Some(runtime) = streams.runtimes.get(session_id) {
        for snap in runtime.manager().snapshots() {
            if !snap.state.is_terminal() && runtime.manager().is_backgrounded(snap.session_id) {
                items.push(StillRunningItem {
                    kind: BackgroundResultKind::Shell,
                    summary: format!("sh_{}: {}", snap.session_id, snap.command),
                });
            }
        }
    }

    items
}

/// 在 DB 落库成功后，标记内存侧（external + shell）汇报已投递，避免重复唤醒。
pub(crate) fn mark_non_db_delivered(
    state: &mut AppState,
    streams: &mut ChatStreams,
    session_id: &str,
    batch: &CollectedBackgroundBatch,
) {
    super::hybrid::settle::mark_external_reports_delivered(
        state,
        streams,
        session_id,
        &batch.external_agent_ids,
    );
    if !batch.shell_process_ids.is_empty()
        && let Some(queue) = streams.pending_shell_reports.get_mut(session_id)
    {
        queue.retain(|item| !batch.shell_process_ids.contains(&item.process_id));
        if queue.is_empty() {
            streams.pending_shell_reports.remove(session_id);
        }
    }
    for agent_id in &batch.subagent_agent_ids {
        streams.follow_up_subagents.remove(agent_id);
    }
}

/// 空闲态分批屏障判据：判断当前父会话是否存在至少一个“已满足唤醒条件”的后台汇报批次。
///
/// 满足以下任一条件即返回 `true`（唤醒时会经 `collect_pending` 一次性捎带所有已就绪汇报）：
/// 1. 存在后台 shell 汇报或外部 ACP 汇报；
/// 2. 存在非 `completed` 终态（失败/中断/取消）的待投子代理汇报；
/// 3. 存在 `monitor` 角色、无 `spawn_message_id` 或续跑（`resumed_subagents`）子代理的待投汇报；
/// 4. 按 `spawn_message_id` 分组后，至少存在一个批次已无任何运行中/待启动的非 `monitor` 兄弟子代理。
pub(crate) fn has_ready_batch_for_idle_drain(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.main_stopped)
    {
        return false;
    }
    if streams
        .pending_shell_reports
        .get(session_id)
        .is_some_and(|items| !items.is_empty())
    {
        return true;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    if !super::hybrid::settle::collect_undelivered_reports_for_session(
        streams,
        persistence.database(),
        &workspace,
        session_id,
    )
    .is_empty()
    {
        return true;
    }
    let Some(database) = persistence.database() else {
        return false;
    };
    let Ok(pending) = database.pending_reports(&workspace, session_id) else {
        return false;
    };
    if pending.is_empty() {
        return false;
    }
    let subagents = database
        .list_subagents(&workspace, session_id)
        .unwrap_or_default();
    let by_id: std::collections::HashMap<&str, &crate::db::chat::SubagentRecord> = subagents
        .iter()
        .map(|record| (record.agent_id.as_str(), record))
        .collect();
    let running_live: std::collections::HashSet<&str> = streams
        .subagents
        .values()
        .filter(|handle| {
            handle.parent.session == session_id
                && handle.status == "running"
                && !handle.stopped_by_user
                && !handle.closed_without_report
        })
        .map(|handle| handle.agent_id.as_str())
        .collect();
    let is_running_non_monitor = |record: &crate::db::chat::SubagentRecord| -> bool {
        record.role.base() != crate::chat::agent::BaseRole::Monitor
            && !streams.user_stopped.contains(&record.agent_id)
            && !streams.follow_up_subagents.contains(&record.agent_id)
            && (matches!(record.status.as_str(), "running" | "pending")
                || running_live.contains(record.agent_id.as_str()))
    };

    for report in &pending {
        // 非成功终态（failed / cancelled / interrupted）不等待其余兄弟，立即唤醒父会话介入。
        if report.status != "completed" {
            return true;
        }
        let Some(agent) = by_id.get(report.agent_id.as_str()).copied() else {
            return true;
        };
        if agent.role.base() == crate::chat::agent::BaseRole::Monitor
            || streams.follow_up_subagents.contains(&agent.agent_id)
        {
            return true;
        }
        let Some(batch_id) = agent
            .spawn_message_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        else {
            return true;
        };
        let has_running_sibling = subagents.iter().any(|sib| {
            sib.agent_id != agent.agent_id
                && sib.spawn_message_id.as_deref() == Some(batch_id)
                && is_running_non_monitor(sib)
        });
        if !has_running_sibling {
            return true;
        }
    }
    false
}

/// 空闲态统一投递入口：按分批屏障检查后合并三类待投汇报并开启新自动回合。
pub(crate) fn drain_if_idle(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
) -> bool {
    drain_if_idle_with_trigger(state, streams, persistence, pane, false)
}

/// 空闲态统一投递入口（支持异常 / monitor / 续跑触发绕过分批屏障立即唤醒）。
pub(crate) fn drain_if_idle_with_trigger(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    force_wake: bool,
) -> bool {
    if !parent_idle(state, pane) {
        return false;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.main_stopped {
        return false;
    }
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        return false;
    };
    if !force_wake
        && !has_ready_batch_for_idle_drain(state, streams, persistence, pane, &session_id)
    {
        return false;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    let Some(selection) = target
        .lx
        .chat
        .effective_selection(&state.models)
        .or_else(|| state.models.default_selection())
    else {
        return false;
    };
    let Some(database) = persistence.database() else {
        return false;
    };
    let Some(batch) = collect_pending(state, streams, persistence, pane, &session_id) else {
        return false;
    };
    let model = ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    let committed = match database.begin_report_batch_with_ids(
        &workspace,
        &session_id,
        &batch.envelope_xml,
        &batch.reports_json,
        &batch.subagent_agent_ids,
        &batch.subagent_report_ids,
        &model,
    ) {
        Ok(committed) => committed,
        Err(error) => {
            tracing::warn!(%error, "unified background report batch not started");
            return false;
        }
    };
    mark_non_db_delivered(state, streams, &session_id, &batch);
    update::on_report_batch_committed(state, pane, &committed, batch.envelope_xml, batch.reports)
}

#[cfg(test)]
mod tests;

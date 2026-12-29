//! `/compact` 的事件层执行：增量范围 → 独立摘要请求 → 事务写检查点 → 视图重载。
//!
//! 边界（对应 design §4.2 与 §6）：
//! - 摘要请求**不是**普通聊天轮次：不追加 user/assistant 消息、不落库、不执行工具；
//! - 网络请求失败/超限/取消一律走失败分支：不写检查点、不更新 active 指针、
//!   不改变原始消息与折叠状态；
//! - 成功只在**一个** DB 事务内完成：检查点写入、时间线取号与 revision 推进；
//! - 事件循环只做状态回填，网络在 Tokio 任务里执行。

use std::path::PathBuf;

use tokio::sync::mpsc;

use crate::app::effects::{CompactRequest, CompactRevertRequest, Effect};
use crate::app::state::AppState;
use crate::chat::compact::{self, CompactInput};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;

/// 一次压缩的最终结果（回投到唯一事件循环）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactOutcome {
    /// 成功写入检查点。
    Committed,
    /// 没有可压缩的增量（不写检查点，不算失败）。
    Empty,
    /// 失败原因（稳定、可展示；不写检查点）。
    Failed { message: String },
}

/// 取走并执行压缩类效应；返回是否发生变化。
#[cfg(test)]
pub fn apply_compact_effects(
    state: &mut AppState,
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
) -> bool {
    apply_compact_effects_with_hooks(state, None, sender, persistence)
}

/// 带 Hook 运行时的压缩效应执行入口（生产主循环/独立窗口使用）。
pub fn apply_compact_effects_with_hooks(
    state: &mut AppState,
    streams: Option<&mut super::ChatStreams>,
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
) -> bool {
    let effects: Vec<Effect> = state
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::ExecuteCompact(_)
                    | Effect::RevertCompact(_)
                    | Effect::CompactDetail { .. }
                    | Effect::SendSubagentReport { .. }
            )
        })
        .cloned()
        .collect();
    if effects.is_empty() {
        return false;
    }
    state.effects.retain(|effect| {
        !matches!(
            effect,
            Effect::ExecuteCompact(_)
                | Effect::RevertCompact(_)
                | Effect::CompactDetail { .. }
                | Effect::SendSubagentReport { .. }
        )
    });
    let mut streams = streams;
    for effect in effects {
        match effect {
            Effect::ExecuteCompact(request) => {
                let hook_bundle = streams.as_deref_mut().and_then(|s| {
                    if request.kind.is_report() {
                        return None;
                    }
                    let repo_root = crate::config::hooks::resolve_repo_root(&request.workspace);
                    let engine = s.hooks.engine_for_repo(Some(&repo_root));
                    if engine.is_empty() {
                        return None;
                    }
                    let common = crate::chat::hooks::HookContextCommon {
                        session_id: request.session_id.clone(),
                        turn_id: None,
                        cwd: request.workspace.clone(),
                        workspace_root: repo_root,
                        model: request.model.model.clone(),
                        provider: request.model.provider.clone(),
                        permission_mode: "default".to_string(),
                        agent_id: None,
                        agent_type: None,
                    };
                    Some((engine, common))
                });
                execute_compact_with_hooks(sender, persistence, request, hook_bundle);
            }
            Effect::CompactDetail { pane, target } => {
                super::detail_compact::prepare(state, sender, persistence, pane, target);
            }
            Effect::SendSubagentReport {
                pane,
                session_id,
                agent_id,
                note,
            } => {
                let current = state
                    .pane_anywhere(pane)
                    .and_then(|target| target.lx.chat.session_id.as_deref());
                if current == Some(session_id.as_str()) {
                    super::detail_report::prepare(
                        state,
                        sender,
                        persistence,
                        pane,
                        crate::app::state::DetailTarget::Agent(agent_id),
                        &note,
                    );
                }
            }
            Effect::RevertCompact(request) => execute_revert(sender, persistence, request),
            _ => {}
        }
    }
    true
}

/// 启动一次压缩：装载增量 → 装配摘要请求 → 后台流式执行。
pub(super) fn execute_compact(
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
    request: CompactRequest,
) {
    execute_compact_with_hooks(sender, persistence, request, None);
}

fn execute_compact_with_hooks(
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
    request: CompactRequest,
    hook_bundle: Option<(
        crate::chat::hooks::HooksEngine,
        crate::chat::hooks::HookContextCommon,
    )>,
) {
    let Some(db) = persistence.database() else {
        reply_failed(sender, &request, "compact requires persistent storage");
        return;
    };
    let _session_guard = if !request.kind.is_report() {
        match crate::platform::try_lock_session(&request.session_id) {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                reply_failed(sender, &request, "session is busy");
                return;
            }
            Err(error) => {
                reply_failed(sender, &request, &format!("session lock failed: {error}"));
                return;
            }
        }
    } else {
        None
    };
    let compact_guard = if !request.kind.is_report() {
        match crate::platform::try_lock_compact(&request.session_id) {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                reply_failed(sender, &request, "session is already compacting");
                return;
            }
            Err(error) => {
                reply_failed(sender, &request, &format!("compact lock failed: {error}"));
                return;
            }
        }
    } else {
        None
    };
    // 读取增量：上一个 active 检查点之后的可回放完整轮次。
    let messages = match db.load_chat_session(&request.workspace, &request.session_id) {
        Ok(Some(messages)) => messages,
        Ok(None) => {
            reply_failed(sender, &request, "session not found");
            return;
        }
        Err(error) => {
            reply_failed(sender, &request, &format!("load failed: {}", error.code()));
            return;
        }
    };
    let report = request.kind.is_report();
    let start_after = match request.base_checkpoint_id.as_deref().filter(|_| !report) {
        Some(id) => match db
            .compact_checkpoints(&request.workspace, &request.session_id)
            .map(|checkpoints| {
                checkpoints
                    .into_iter()
                    .find(|checkpoint| checkpoint.id == id)
                    .map(|checkpoint| checkpoint.end_sequence)
            }) {
            Ok(value) => value,
            Err(error) => {
                reply_failed(sender, &request, &format!("load failed: {}", error.code()));
                return;
            }
        },
        None => None,
    };
    let playable = crate::chat::compact::playable_messages(&messages);
    let input = compact::incremental(&playable, start_after);
    if input.is_empty() {
        let _ = sender.send(AppEvent::CompactFinished {
            pane: request.pane,
            session_id: request.session_id.clone(),
            workspace: request.workspace.clone(),
            operation_id: request.operation_id.clone(),
            outcome: CompactOutcome::Empty,
        });
        return;
    }
    let chat_request = if report {
        compact::report_request_from_transcript(
            &input.transcript,
            input.start_sequence,
            input.end_sequence,
            input.messages.len(),
            input.omitted_turns,
            &request.note,
            &request.model,
            request.variant_params.clone(),
        )
    } else {
        compact::summary_request(&input, &request.model, request.variant_params.clone())
    };
    let sender = sender.clone();
    let persistence_path = persistence.database_path();
    let summary_chars = input.transcript.chars().count();
    tokio::spawn(async move {
        if let Some((engine, common)) = &hook_bundle {
            let ctx = engine.dispatch_context(common, None, None);
            let (_tx, cancel) = tokio::sync::watch::channel(false);
            let mut on_started = |summary: &crate::chat::hooks::HookRunSummary| {
                let _ = sender.send(AppEvent::HookStarted {
                    pane: request.pane,
                    session_id: request.session_id.clone(),
                    summary: summary.clone(),
                });
            };
            let mut on_completed = |summary: &crate::chat::hooks::HookRunSummary| {
                let _ = sender.send(AppEvent::HookCompleted {
                    pane: request.pane,
                    workspace: request.workspace.clone(),
                    session_id: request.session_id.clone(),
                    summary: summary.clone(),
                    contexts: Vec::new(),
                    persist: summary.should_show_card(),
                });
            };
            let pre = crate::chat::hooks::events::compact::run_pre_compact(
                &ctx,
                engine.handlers(),
                common,
                "manual",
                crate::chat::hooks::HookRunCallbacks {
                    on_started: Some(&mut on_started),
                    on_completed: Some(&mut on_completed),
                },
                cancel,
            )
            .await;
            if pre.should_stop {
                let _ = sender.send(AppEvent::CompactFinished {
                    pane: request.pane,
                    session_id: request.session_id.clone(),
                    workspace: request.workspace.clone(),
                    operation_id: request.operation_id.clone(),
                    outcome: CompactOutcome::Failed {
                        message: pre
                            .stop_reason
                            .unwrap_or_else(|| "compaction cancelled by PreCompact hook".into()),
                    },
                });
                return;
            }
        }
        let outcome = run_compact(
            persistence_path,
            request.clone(),
            input,
            chat_request,
            Some(&sender),
        )
        .await;
        if matches!(outcome, CompactOutcome::Committed)
            && let Some((engine, common)) = &hook_bundle
        {
            let ctx = engine.dispatch_context(common, None, None);
            let (_tx, cancel) = tokio::sync::watch::channel(false);
            let mut on_started = |summary: &crate::chat::hooks::HookRunSummary| {
                let _ = sender.send(AppEvent::HookStarted {
                    pane: request.pane,
                    session_id: request.session_id.clone(),
                    summary: summary.clone(),
                });
            };
            let mut on_completed = |summary: &crate::chat::hooks::HookRunSummary| {
                let _ = sender.send(AppEvent::HookCompleted {
                    pane: request.pane,
                    workspace: request.workspace.clone(),
                    session_id: request.session_id.clone(),
                    summary: summary.clone(),
                    contexts: Vec::new(),
                    persist: summary.should_show_card(),
                });
            };
            let _ = crate::chat::hooks::events::compact::run_post_compact(
                &ctx,
                engine.handlers(),
                common,
                "manual",
                summary_chars,
                crate::chat::hooks::HookRunCallbacks {
                    on_started: Some(&mut on_started),
                    on_completed: Some(&mut on_completed),
                },
                cancel,
            )
            .await;
        }
        drop(compact_guard);
        let _ = sender.send(AppEvent::CompactFinished {
            pane: request.pane,
            session_id: request.session_id.clone(),
            workspace: request.workspace.clone(),
            operation_id: request.operation_id.clone(),
            outcome,
        });
    });
}

/// 共享一次性文本总结/报告流（不依赖 SQLite）：供 `/compact`、详情 `/report` 与 Web `/report` 共用。
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_one_shot_text_stream(
    transport: &str,
    base_url: &str,
    api_key: Option<&str>,
    idle_timeout_ms: u64,
    chat_request: crate::chat::events::ChatRequest,
    stream_log: &crate::chat::client::StreamLog,
    is_report: bool,
    cost_sender: Option<&mpsc::UnboundedSender<AppEvent>>,
) -> Result<String, String> {
    // 摘要/报告请求必须完整成功：任何增量丢弃、工具调用或非 Complete 都是失败。
    //
    // 这里没有 Esc 取消入口，因此用「不可取消」通道。**必须同时持有 sender**：只留 receiver
    // 会让 `watch::Receiver::changed()` 立刻返回，请求在发出前就被当成用户取消。
    let (cancel_sender, cancel) = crate::chat::client::uncancellable();
    let idle_timeout = std::time::Duration::from_millis(idle_timeout_ms);
    let total_timeout = idle_timeout
        .max(std::time::Duration::from_secs(300))
        .saturating_mul(2);
    let what = if is_report { "report" } else { "summary" };
    let session_for_cost = stream_log.session_id.clone();
    let stream_fut = crate::chat::client::run_stream_with_log(
        transport,
        base_url,
        api_key,
        idle_timeout,
        chat_request,
        stream_log,
        cancel,
        |deltas| {
            let Some(tx) = cost_sender else {
                return;
            };
            let Some(session_id) = session_for_cost.as_ref() else {
                return;
            };
            for delta in deltas {
                if let crate::chat::events::ChatDelta::StepCost(cost_usd) = delta {
                    let _ = tx.send(AppEvent::ChatNet(super::ChatNetEvent::SessionCost {
                        session_id: session_id.clone(),
                        cost_usd: *cost_usd,
                    }));
                }
            }
        },
    );
    tokio::pin!(stream_fut);
    let outcome = tokio::select! {
        biased;
        outcome = &mut stream_fut => outcome,
        _ = tokio::time::sleep(total_timeout) => {
            let _ = cancel_sender.send(true);
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), &mut stream_fut).await;
            tracing::warn!(
                target: "lx::agent::request",
                session = stream_log.session_id.as_deref().unwrap_or(""),
                kind = stream_log.kind,
                timeout_ms = total_timeout.as_millis() as u64,
                "one-shot stream exceeded total timeout budget"
            );
            return Err(format!("{what} request failed: timeout"));
        }
    };
    if outcome.stop != crate::chat::events::StopReason::Complete {
        return Err(format!("{what} request failed: {}", outcome.stop.as_str()));
    }
    // 只接受纯文本：出现工具调用说明请求形状被误读，直接失败（不执行任何调用）。
    let mut text = String::new();
    for delta in &outcome.deltas {
        match delta {
            crate::chat::events::ChatDelta::Part(part)
                if part.kind == crate::chat::events::PartKind::Text =>
            {
                text.push_str(&part.text);
            }
            crate::chat::events::ChatDelta::Part(_) => {}
            crate::chat::events::ChatDelta::ToolInputStarted { .. }
            | crate::chat::events::ChatDelta::ToolInputDelta { .. }
            | crate::chat::events::ChatDelta::ToolInputEnded { .. } => {
                return Err(format!("{what} request returned tool calls"));
            }
            _ => {}
        }
    }
    if is_report {
        compact::validate_report(&text).map_err(str::to_string)
    } else {
        compact::validate_summary(&text).map_err(str::to_string)
    }
}

/// 报告正文定型：拼装来源头 + 变更文件，再执行控制字符净化与 8 KiB 截断。
pub(super) fn finalize_report_body(
    header: &str,
    summary: &str,
    changed_paths: &[String],
    changed_total: usize,
) -> String {
    let body =
        crate::app::update::format_report_body(header, summary, changed_paths, changed_total);
    let body = crate::chat::agent::sanitize_report_text(&body);
    crate::chat::agent::truncate_report_body(&body)
}

/// 后台：执行摘要请求并提交检查点。
async fn run_compact(
    persistence_path: Option<PathBuf>,
    request: CompactRequest,
    input: CompactInput,
    chat_request: crate::chat::events::ChatRequest,
    cost_sender: Option<&mpsc::UnboundedSender<AppEvent>>,
) -> CompactOutcome {
    let stream_log = crate::chat::client::StreamLog {
        kind: if request.kind.is_report() {
            "report"
        } else {
            "compact"
        },
        pane: Some(request.pane.raw()),
        session_id: Some(request.session_id.clone()),
        on_usage_committed: cost_sender.map(super::usage_committed_notifier),
        ..crate::chat::client::StreamLog::default()
    };
    let summary = match run_one_shot_text_stream(
        &request.transport,
        &request.base_url,
        Some(request.api_key.as_str()),
        request.idle_timeout_ms,
        chat_request,
        &stream_log,
        request.kind.is_report(),
        cost_sender,
    )
    .await
    {
        Ok(summary) => summary,
        Err(message) => return CompactOutcome::Failed { message },
    };
    // 报告正文在提交前定型：来源头与变更文件写进检查点，卡片、芯片与 Resend
    // 读取同一份文本；同时剥离控制字符并执行报告专用 8 KiB 上限。
    let summary = if request.kind.is_report() {
        finalize_report_body(
            request.report_header.as_deref().unwrap_or_default(),
            &summary,
            &request.report_changed_paths,
            request.report_changed_total,
        )
    } else {
        summary
    };
    let Some(path) = persistence_path else {
        return CompactOutcome::Failed {
            message: "compact requires persistent storage".to_string(),
        };
    };
    // 最终事务在独立连接上执行（不与事件循环共享连接）。
    let commit = crate::db::chat::CompactCommit {
        session_id: request.session_id.clone(),
        expected_revision: i64::try_from(request.expected_revision).unwrap_or(-1),
        base_checkpoint_id: request.base_checkpoint_id.clone(),
        start_sequence: input.start_sequence,
        end_sequence: input.end_sequence,
        summary_text: summary,
        model_label: request.model_label.clone(),
        operation_id: request.operation_id.clone(),
    };
    match tokio::task::spawn_blocking(move || {
        let database = crate::db::Database::open(&path)?;
        if request.kind.is_report() {
            database.commit_report(&request.workspace, &commit)
        } else {
            database.commit_compact(&request.workspace, &commit)
        }
    })
    .await
    {
        Ok(Ok(_)) => CompactOutcome::Committed,
        Ok(Err(error)) => CompactOutcome::Failed {
            message: format!("checkpoint commit failed: {}", error.code()),
        },
        Err(error) => CompactOutcome::Failed {
            message: format!("checkpoint commit aborted: {error}"),
        },
    }
}

/// 启动一次 compact 撤销：只切检查点状态与 revision。
fn execute_revert(
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
    request: CompactRevertRequest,
) {
    let Some(path) = persistence.database_path() else {
        let _ = sender.send(AppEvent::CompactReverted {
            pane: request.pane,
            session_id: request.session_id.clone(),
            workspace: request.workspace.clone(),
            operation_id: request.operation_id.clone(),
            outcome: Err("compact rewind requires persistent storage".to_string()),
        });
        return;
    };
    let sender = sender.clone();
    let revert = crate::db::chat::CompactRevert {
        operation_id: request.operation_id.clone(),
        session_id: request.session_id.clone(),
        checkpoint_id: request.checkpoint_id.clone(),
        expected_revision: i64::try_from(request.expected_revision).unwrap_or(-1),
    };
    let workspace = request.workspace.clone();
    let operation_id = request.operation_id.clone();
    let pane = request.pane;
    let session_id = request.session_id.clone();
    tokio::task::spawn_blocking(move || {
        let outcome = match crate::db::Database::open(&path) {
            Ok(database) => database
                .revert_compact(&workspace, &revert)
                .map(|_| ())
                .map_err(|error| error.code().to_string()),
            Err(error) => Err(error.code().to_string()),
        };
        let _ = sender.send(AppEvent::CompactReverted {
            pane,
            session_id,
            workspace,
            operation_id,
            outcome,
        });
    });
}

/// 失败回投（装配阶段，没有进入网络）。
fn reply_failed(sender: &mpsc::UnboundedSender<AppEvent>, request: &CompactRequest, message: &str) {
    let _ = sender.send(AppEvent::CompactFinished {
        pane: request.pane,
        session_id: request.session_id.clone(),
        workspace: request.workspace.clone(),
        operation_id: request.operation_id.clone(),
        outcome: CompactOutcome::Failed {
            message: message.to_string(),
        },
    });
}

/// 压缩完成回执：按结果回填或提示。
///
/// 迟到回执（`operation_id` 对不上当前执行，或窗格已切走）一律不落地。
pub fn handle_compact_finished(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    workspace: &std::path::Path,
    operation_id: &str,
    outcome: CompactOutcome,
) -> bool {
    // 详情会话（子 agent / BTW）先用 child session 认领回执。
    if super::detail_compact::handle_finished(
        state,
        persistence,
        pane,
        session_id,
        workspace,
        operation_id,
        &outcome,
    ) {
        return true;
    }
    let running = state.pane_anywhere(pane).is_some_and(|target| {
        target.lx.chat.session_id.as_deref() == Some(session_id)
            && target.lx.compact.running.as_deref() == Some(operation_id)
    });
    // 取出等待本次 compact 完成的 `CompactAndBuild` 延续态（迟到/切会话回执也一并清理防残留；
    // 若因同会话重载导致 `running == false` 但会话未变，先还原冻结草稿避免丢稿）。
    let pending_build = state.pane_mut_anywhere(pane).and_then(|target| {
        let matches = target
            .lx
            .pending_build_after_compact
            .as_ref()
            .is_some_and(|p| p.compact_operation_id == operation_id);
        if matches {
            let pending = target.lx.pending_build_after_compact.take()?;
            if running && pending.session_id == session_id {
                Some(pending)
            } else {
                if target.lx.chat.session_id.as_deref() == Some(pending.session_id.as_str())
                    && target.lx.input.trim().is_empty()
                    && let Some(draft) = pending.custom_message
                {
                    target.lx.import_full_text(&draft);
                }
                None
            }
        } else {
            None
        }
    });
    let outcome_for_build = outcome.clone();
    let mut committed_readback_ok = true;
    let mut changed = match outcome {
        CompactOutcome::Failed { message } => {
            if !running {
                return false;
            }
            crate::app::update::on_compact_failed(state, pane, &message)
        }
        CompactOutcome::Empty => {
            if !running {
                return false;
            }
            crate::app::update::on_compact_empty(state, pane, session_id)
        }
        CompactOutcome::Committed => {
            // 提交已成功；回填读失败时保留现有视图与 revision，绝不用空列表/0 覆盖。
            let readback = persistence.database().and_then(|db| {
                let checkpoints = db.compact_checkpoints(workspace, session_id).ok()?;
                let revision = db.session_revision(session_id).ok()?;
                Some((checkpoints, revision))
            });
            if let Some((checkpoints, revision)) = readback {
                let changed = if running {
                    crate::app::update::on_compact_finished(
                        state,
                        pane,
                        session_id,
                        Some(checkpoints.clone()),
                    )
                } else if state
                    .pane_anywhere(pane)
                    .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id))
                {
                    // 窗格已切回同一会话但没在跑这一次压缩：只刷新列表与 revision。
                    crate::app::update::set_compact_checkpoints(state, pane, &checkpoints)
                } else {
                    false
                };
                sync_revision(state, pane, session_id, revision);
                // 其他绑定同一会话的窗格同样需要刷新（多窗格共享会话）。
                let panes = state.all_pane_ids();
                for other in panes {
                    if other != pane
                        && state.pane_anywhere(other).is_some_and(|target| {
                            target.lx.chat.session_id.as_deref() == Some(session_id)
                        })
                    {
                        crate::app::update::set_compact_checkpoints(state, other, &checkpoints);
                        sync_revision(state, other, session_id, revision);
                    }
                }
                changed
            } else {
                committed_readback_ok = false;
                running && crate::app::update::on_compact_finished(state, pane, session_id, None)
            }
        }
    };
    // 本次运行态已解除且检查点/revision 已同步：按 FIFO 推进压缩期间排队的动作。
    if running {
        changed |= crate::app::update::flush_pending_actions(state, pane);
        for other in state.all_lx_pane_ids() {
            if other != pane
                && state
                    .pane_anywhere(other)
                    .is_some_and(|t| t.lx.chat.session_id.as_deref() == Some(session_id))
            {
                changed |= crate::app::update::flush_pending_actions(state, other);
            }
        }
    }
    if let Some(pending) = pending_build {
        match outcome_for_build {
            CompactOutcome::Committed if !committed_readback_ok => {
                if let Some(draft) = pending.custom_message
                    && let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.input.trim().is_empty()
                {
                    target.lx.import_full_text(&draft);
                }
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    crate::app::toast::Toast::new(
                        crate::app::toast::ToastKind::Warning,
                        crate::ui::text::work_mode::LX_WORK_MODE_COMPACT_FAILED_STAY_PLAN,
                        Some(pane),
                        std::time::Instant::now(),
                    ),
                );
                changed = true;
            }
            CompactOutcome::Committed | CompactOutcome::Empty => {
                let compacted = matches!(outcome_for_build, CompactOutcome::Committed);
                if !persist_queued_session_writes_before_build(state, persistence, pane, session_id)
                {
                    if let Some(draft) = pending.custom_message
                        && let Some(target) = state.pane_mut_anywhere(pane)
                        && target.lx.input.trim().is_empty()
                    {
                        target.lx.import_full_text(&draft);
                    }
                    changed = true;
                } else if state
                    .pane_anywhere(pane)
                    .is_some_and(|t| t.lx.chat.has_running_shell())
                {
                    if let Some(target) = state.pane_mut_anywhere(pane) {
                        target.lx.pending_build_after_compact = Some(pending);
                    }
                } else {
                    changed |= finalize_pending_build(state, persistence, pane, pending, compacted);
                }
            }
            CompactOutcome::Failed { .. } => {
                // 压缩失败：保持 Plan 模式与待审单不丢；若输入框仍空则还原冻结草稿并弹窗格内警告。
                if let Some(draft) = pending.custom_message
                    && let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.input.trim().is_empty()
                {
                    target.lx.import_full_text(&draft);
                }
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    crate::app::toast::Toast::new(
                        crate::app::toast::ToastKind::Warning,
                        crate::ui::text::work_mode::LX_WORK_MODE_COMPACT_FAILED_STAY_PLAN,
                        Some(pane),
                        std::time::Instant::now(),
                    ),
                );
                changed = true;
            }
        }
    }
    // 压缩终态后若会话已空闲，唤醒压缩期间延迟的后台汇报与异步答案，避免饿死。
    if running {
        changed |= super::ask_async::drain_if_idle(state, persistence, pane);
        changed |= crate::app::update::request_report_drain_if_idle(state, pane);
    }
    changed
}

/// 排队中的用户 `!cmd` Shell 结束后，若存在挂起的 `CompactAndBuild` 延续且会话已空闲，恢复切 Build。
pub(crate) fn resume_pending_build_after_shell(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
) -> bool {
    let can_resume = state.pane_anywhere(pane).is_some_and(|t| {
        t.lx.pending_build_after_compact.is_some()
            && !t.lx.compact.is_running()
            && !t.lx.chat.has_running_shell()
            && matches!(t.lx.chat.request, crate::app::state::RequestState::Idle)
            && t.lx.pending_actions.is_empty()
    });
    if !can_resume {
        return false;
    }
    let Some(pending) = state
        .pane_mut_anywhere(pane)
        .and_then(|t| t.lx.pending_build_after_compact.take())
    else {
        return false;
    };
    let Some(session_id) = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.chat.session_id.clone())
    else {
        return false;
    };
    if !persist_queued_session_writes_before_build(state, persistence, pane, &session_id) {
        if let Some(draft) = pending.custom_message
            && let Some(target) = state.pane_mut_anywhere(pane)
            && target.lx.input.trim().is_empty()
        {
            target.lx.import_full_text(&draft);
        }
        return true;
    }
    finalize_pending_build(state, persistence, pane, pending, true)
}

/// 在 `CompactAndBuild` 延续切 Build 前，先把本批排空产生的同会话模型/权限写入真实落库并校验结果。
/// 任一持久化失败时返回 `false`，阻止以错误模型或权限启动 Build。
fn persist_queued_session_writes_before_build(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    let Some(db) = persistence.database() else {
        return true;
    };
    let mut deferred = Vec::new();
    let mut remaining = Vec::with_capacity(state.effects.len());
    for effect in state.effects.drain(..) {
        let matches_session = match &effect {
            Effect::SetChatSessionModel {
                session_id: sid, ..
            }
            | Effect::PersistSandboxMode {
                session_id: sid, ..
            } => sid == session_id,
            _ => false,
        };
        if matches_session {
            deferred.push(effect);
        } else {
            remaining.push(effect);
        }
    }
    state.effects = remaining;
    for effect in deferred {
        match effect {
            Effect::SetChatSessionModel {
                workspace,
                session_id: sid,
                model,
                commit,
            } => {
                if let Err(err) = db.set_chat_session_model(&workspace, &sid, &model) {
                    tracing::warn!(%err, session = %sid, "persist model before build failed");
                    crate::app::update::show_lx_toast(
                        state,
                        pane,
                        crate::app::toast::Toast::new(
                            crate::app::toast::ToastKind::Warning,
                            "Failed to save model change; staying in Plan mode",
                            Some(pane),
                            std::time::Instant::now(),
                        ),
                    );
                    return false;
                }
                if let Some(commit) = commit
                    && let Err(err) = db.record_model_switch(&workspace, &commit)
                {
                    tracing::warn!(%err, session = %sid, "record model switch before build failed");
                    crate::app::update::show_lx_toast(
                        state,
                        pane,
                        crate::app::toast::Toast::new(
                            crate::app::toast::ToastKind::Warning,
                            "Failed to record model switch; staying in Plan mode",
                            Some(pane),
                            std::time::Instant::now(),
                        ),
                    );
                    return false;
                }
            }
            Effect::PersistSandboxMode {
                workspace,
                session_id: sid,
                mode,
                switch_commit,
            } => {
                if let Err(err) =
                    db.set_session_sandbox_mode(&workspace, &sid, mode.map(|m| m.as_str()))
                {
                    tracing::warn!(%err, session = %sid, "persist sandbox mode before build failed");
                    crate::app::update::show_lx_toast(
                        state,
                        pane,
                        crate::app::toast::Toast::new(
                            crate::app::toast::ToastKind::Warning,
                            "Failed to save permission change; staying in Plan mode",
                            Some(pane),
                            std::time::Instant::now(),
                        ),
                    );
                    return false;
                }
                if let Some(commit) = switch_commit
                    && let Err(err) = db.record_permission_switch(&workspace, &commit)
                {
                    tracing::warn!(%err, session = %sid, "record permission switch before build failed");
                    crate::app::update::show_lx_toast(
                        state,
                        pane,
                        crate::app::toast::Toast::new(
                            crate::app::toast::ToastKind::Warning,
                            "Failed to record permission switch; staying in Plan mode",
                            Some(pane),
                            std::time::Instant::now(),
                        ),
                    );
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn finalize_pending_build(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    pending: crate::app::state::lx::work_mode::PendingBuildAfterCompact,
    from_compact: bool,
) -> bool {
    match pending.source {
        crate::app::state::lx::work_mode::PendingBuildSource::Reviewed {
            request_id,
            content_version,
            approval_operation_id,
            review_title,
            review_body,
        } => super::work_mode::finalize_approve_and_build(
            state,
            persistence,
            pane,
            &pending.session_id,
            &request_id,
            pending.epoch,
            &content_version,
            &approval_operation_id,
            Some((review_title, review_body)),
            pending.custom_message,
            from_compact,
        ),
        crate::app::state::lx::work_mode::PendingBuildSource::DirectPlanContext { bound_docs } => {
            super::work_mode::finalize_direct_build_from_plan(
                state,
                persistence,
                pane,
                &pending.session_id,
                pending.epoch,
                &bound_docs,
                pending.custom_message,
                from_compact,
            )
        }
    }
}

/// compact 撤销回执：成功回填检查点与 revision，失败保留原状并提示。
///
/// 回执只认发起时冻结的 `workspace` 与 `operation_id`：切工作区/重复执行都不会串。
pub fn handle_compact_reverted(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    workspace: &std::path::Path,
    operation_id: &str,
    outcome: Result<(), String>,
) -> bool {
    // 迟到回执：窗格的执行中操作已换人或已清空时丢弃。
    let current = state.pane_anywhere(pane).and_then(|target| {
        target
            .lx
            .rewind
            .executing
            .as_ref()
            .map(|execution| execution.operation_id.clone())
    });
    if current.as_deref() != Some(operation_id) {
        return false;
    }
    match outcome {
        Ok(()) => {
            let readback = persistence.database().and_then(|db| {
                let checkpoints = db.compact_checkpoints(workspace, session_id).ok()?;
                let revision = db.session_revision(session_id).ok()?;
                Some((checkpoints, revision))
            });
            let Some((checkpoints, revision)) = readback else {
                // 撤销已提交但回填失败：本地把目标标成已撤销，上下文指针立刻回退；
                // revision 保持不变，下一次重载以 DB 为准。
                let checkpoint_id = state
                    .pane_anywhere(pane)
                    .and_then(|target| {
                        target
                            .lx
                            .rewind
                            .executing
                            .as_ref()
                            .map(|execution| execution.target.user_message_id.clone())
                    })
                    .unwrap_or_default();
                return crate::app::update::on_compact_reverted(
                    state,
                    pane,
                    session_id,
                    Some(&checkpoint_id),
                    None,
                );
            };
            let reverted_id = state.pane_anywhere(pane).and_then(|target| {
                target
                    .lx
                    .rewind
                    .executing
                    .as_ref()
                    .map(|execution| execution.target.user_message_id.clone())
            });
            let changed = crate::app::update::on_compact_reverted(
                state,
                pane,
                session_id,
                reverted_id.as_deref(),
                Some(checkpoints.clone()),
            );
            sync_revision(state, pane, session_id, revision);
            let panes = state.all_pane_ids();
            for other in panes {
                if other != pane
                    && state.pane_anywhere(other).is_some_and(|target| {
                        target.lx.chat.session_id.as_deref() == Some(session_id)
                    })
                {
                    crate::app::update::set_compact_checkpoints(state, other, &checkpoints);
                    sync_revision(state, other, session_id, revision);
                }
            }
            changed
        }
        Err(code) => {
            // 失败：保留会话与检查点原状，清掉执行态并提示“撤销失败”。
            crate::app::update::on_compact_revert_failed(state, pane, &code)
        }
    }
}

/// 只在该窗格仍绑定同一会话时同步 revision，且绝不把 revision 降回去。
fn sync_revision(state: &mut AppState, pane: PaneId, session_id: &str, revision: i64) {
    let Ok(revision) = u64::try_from(revision) else {
        return;
    };
    if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(session_id)
    {
        target.lx.chat.revision = target.lx.chat.revision.max(revision);
    }
}

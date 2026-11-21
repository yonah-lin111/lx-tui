//! OpenClaw Gateway 多主机 `Effect` 分派与本地/远程附件打包调度。

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::ToastKind;
use crate::config::openclaw::{LOCAL_GATEWAY_ID, is_loopback_gateway_url};
use crate::event::AppEvent;
use crate::openclaw::attachments::{pack_attachments, pack_remote_attachments};
use crate::openclaw::{GatewayOpenClawEvent, OpenClawCommand, OpenClawEvent, OpenClawRpcResult};
use crate::ui::text;

use super::{OpenClawBridge, persist_device_token_to_disk, sync_cached_device_token};

impl OpenClawBridge {
    /// 向指定主机回投“客户端缺失/通道已关闭”的 RPC 失败，避免窗格永久卡在加载或提交态。
    fn emit_rpc_failed(
        &self,
        gateway_id: &str,
        pane: crate::tiling::PaneId,
        op: &str,
        session_key: Option<String>,
        attempt_id: Option<u64>,
    ) {
        self.emit_rpc_failed_opt(gateway_id, Some(pane), op, session_key, attempt_id);
    }

    fn emit_rpc_failed_opt(
        &self,
        gateway_id: &str,
        pane: Option<crate::tiling::PaneId>,
        op: &str,
        session_key: Option<String>,
        attempt_id: Option<u64>,
    ) {
        let _ = send_missing_client_failure(
            &self.event_tx,
            gateway_id,
            pane,
            op,
            session_key,
            attempt_id,
        );
    }

    /// 将 OpenClaw `Effect` 分派到对应主机的后台 Gateway 客户端或阻塞工作线程。
    pub fn dispatch(&self, state: &AppState, effect: &Effect) {
        match effect {
            Effect::OpenClawSend {
                gateway_id,
                pane,
                session_key,
                agent_id,
                message,
                attachment_paths,
                queue_mode,
                idempotency_key,
            } => {
                let resolved_agent = non_empty_string(agent_id);
                if attachment_paths.is_empty() {
                    let sent = self.send_command(
                        gateway_id,
                        OpenClawCommand::SendChat {
                            session_key: session_key.clone(),
                            agent_id: resolved_agent,
                            message: message.clone(),
                            attachments: Vec::new(),
                            queue_mode: queue_mode.clone(),
                            idempotency_key: Some(idempotency_key.clone()),
                        },
                    );
                    if !sent {
                        self.emit_rpc_failed(
                            gateway_id,
                            *pane,
                            "chat.send",
                            Some(session_key.clone()),
                            None,
                        );
                    }
                    return;
                }

                let Some(client) = self.client_for(gateway_id) else {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "chat.send",
                        Some(session_key.clone()),
                        None,
                    );
                    return;
                };
                let is_local = is_gateway_local(state, gateway_id);
                let raw_draft = state
                    .pane_anywhere(*pane)
                    .and_then(|target| {
                        target
                            .lx
                            .chat
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.role == "user")
                            .map(|m| m.text())
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| message.clone());
                let event_tx = self.event_tx.clone();
                let policy = state.openclaw.policy_for(gateway_id);
                let pane = *pane;
                let session_key_for_failure = session_key.clone();
                let gateway_id = gateway_id.clone();
                let session_key = session_key.clone();
                let message = message.clone();
                let attachment_paths = attachment_paths.clone();
                let queue_mode = queue_mode.clone();
                let idempotency_key = idempotency_key.clone();

                tokio::task::spawn_blocking(move || {
                    if is_local {
                        let prepared = pack_attachments(message, &attachment_paths, &policy);
                        if !prepared.degraded_paths.is_empty() {
                            let count = prepared.degraded_paths.len();
                            let notice = if count == 1 {
                                "1 file sent as local path reference (size/read limit)".to_string()
                            } else {
                                format!(
                                    "{count} files sent as local path references (size/read limit)"
                                )
                            };
                            let _ = event_tx.send(AppEvent::OpenClawToast {
                                pane,
                                kind: ToastKind::Warning,
                                message: notice,
                            });
                        }
                        if !client.send(OpenClawCommand::SendChat {
                            session_key,
                            agent_id: resolved_agent,
                            message: prepared.message,
                            attachments: prepared.attachments,
                            queue_mode,
                            idempotency_key: Some(idempotency_key),
                        }) {
                            let _ = send_missing_client_failure(
                                &event_tx,
                                &gateway_id,
                                Some(pane),
                                "chat.send",
                                Some(session_key_for_failure),
                                None,
                            );
                        }
                    } else {
                        match pack_remote_attachments(message, &attachment_paths, &policy) {
                            Ok(prepared) => {
                                let compressed = prepared.compressed_images.len();
                                let bundled = prepared.bundled_folders.len();
                                if compressed > 0 || bundled > 0 {
                                    let note =
                                        text::openclaw_remote_attachment_note(compressed, bundled);
                                    if !note.is_empty() {
                                        let _ =
                                            event_tx.send(AppEvent::OpenClawRemoteAttachmentNote {
                                                pane,
                                                message: note,
                                            });
                                    }
                                }
                                if !client.send(OpenClawCommand::SendChat {
                                    session_key,
                                    agent_id: resolved_agent,
                                    message: prepared.message,
                                    attachments: prepared.attachments,
                                    queue_mode,
                                    idempotency_key: Some(idempotency_key),
                                }) {
                                    let _ = send_missing_client_failure(
                                        &event_tx,
                                        &gateway_id,
                                        Some(pane),
                                        "chat.send",
                                        Some(session_key_for_failure),
                                        None,
                                    );
                                }
                            }
                            Err(failures) => {
                                let reason = failures
                                    .iter()
                                    .map(|f| f.reason.as_str())
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                let _ = event_tx.send(AppEvent::OpenClawRemoteAttachmentRejected {
                                    pane,
                                    draft: raw_draft,
                                    reason,
                                });
                            }
                        }
                    }
                });
            }
            Effect::OpenClawCreateSession {
                gateway_id,
                pane,
                agent_id,
                attempt_id,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::CreateSession {
                        pane: Some(*pane),
                        agent_id: non_empty_string(agent_id),
                        attempt_id: *attempt_id,
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "sessions.create",
                        None,
                        Some(*attempt_id),
                    );
                }
            }
            Effect::OpenClawAbort {
                gateway_id,
                pane: _,
                session_key,
                run_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::AbortChat {
                        session_key: session_key.clone(),
                        run_id: run_id.clone(),
                    },
                );
            }
            Effect::OpenClawListSessions {
                gateway_id,
                pane,
                agent_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::ListSessions {
                        pane: Some(*pane),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                    },
                );
            }
            Effect::OpenClawLoadHistory {
                gateway_id,
                pane,
                session_key,
                agent_id,
                silent,
                fallback_new_session_on_missing: _,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::LoadHistory {
                        pane: Some(*pane),
                        session_key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                        limit: None,
                        silent: *silent,
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "chat.history",
                        Some(session_key.clone()),
                        None,
                    );
                }
            }
            Effect::OpenClawPatchSession {
                gateway_id,
                pane,
                session_key,
                label,
                model,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::PatchSession {
                        pane: Some(*pane),
                        key: session_key.clone(),
                        label: label.clone(),
                        model: model.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "sessions.patch",
                        Some(session_key.clone()),
                        None,
                    );
                }
            }
            Effect::OpenClawDeleteSession {
                gateway_id,
                pane,
                session_key,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::DeleteSession {
                        pane: Some(*pane),
                        key: session_key.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "sessions.delete",
                        Some(session_key.clone()),
                        None,
                    );
                }
            }
            Effect::OpenClawResetSession {
                gateway_id,
                pane,
                session_key,
                agent_id,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::ResetSession {
                        key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "sessions.reset",
                        Some(session_key.clone()),
                        None,
                    );
                }
            }
            Effect::OpenClawCompactSession {
                gateway_id,
                pane,
                session_key,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::CompactSession {
                        key: session_key.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "sessions.compact",
                        Some(session_key.clone()),
                        None,
                    );
                }
            }
            Effect::OpenClawRewindSession {
                gateway_id,
                pane: _,
                session_key,
                agent_id,
                entry_id,
                refill_text: _,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::RewindSession {
                        key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                        entry_id: entry_id.clone(),
                    },
                );
            }
            Effect::OpenClawForkSession {
                gateway_id,
                pane,
                session_key,
                agent_id,
                entry_id,
                refill_text: _,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::ForkSession {
                        pane: Some(*pane),
                        key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                        entry_id: entry_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed(
                        gateway_id,
                        *pane,
                        "sessions.fork",
                        Some(session_key.clone()),
                        None,
                    );
                }
            }
            Effect::OpenClawRefreshMentionCatalog {
                gateway_id,
                agent_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::RefreshMentionCatalog {
                        agent_id: agent_id.clone(),
                    },
                );
            }
            Effect::OpenClawRefreshTasksAndCron { gateway_id } => {
                self.send_command(gateway_id, OpenClawCommand::RefreshTasksAndCron);
            }
            Effect::OpenClawLoadCronRuns { gateway_id, job_id } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::LoadCronRuns {
                        job_id: job_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "cron.runs",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawCancelTask {
                gateway_id,
                task_id,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::CancelTask {
                        task_id: task_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "tasks.cancel",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawRetryTask {
                gateway_id,
                task_id,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::RetryTask {
                        task_id: task_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "tasks.retry",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawDismissTask {
                gateway_id,
                task_id,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::DismissTask {
                        task_id: task_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "tasks.dismiss",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawRunCronNow { gateway_id, job_id } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::RunCronNow {
                        job_id: job_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "cron.run",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawToggleCron {
                gateway_id,
                job_id,
                enabled,
            } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::ToggleCron {
                        job_id: job_id.clone(),
                        enabled: *enabled,
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "cron.update",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawRemoveCron { gateway_id, job_id } => {
                let sent = self.send_command(
                    gateway_id,
                    OpenClawCommand::RemoveCron {
                        job_id: job_id.clone(),
                    },
                );
                if !sent {
                    self.emit_rpc_failed_opt(
                        gateway_id,
                        feedback_pane(state),
                        "cron.remove",
                        None,
                        None,
                    );
                }
            }
            Effect::OpenClawResolveApproval {
                gateway_id,
                id,
                decision,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::ResolveApproval {
                        id: id.clone(),
                        decision: decision.clone(),
                    },
                );
            }
            Effect::OpenClawResolveQuestion {
                gateway_id,
                id,
                answers,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::ResolveQuestion {
                        id: id.clone(),
                        answers: answers.clone(),
                    },
                );
            }
            Effect::OpenClawAutoDetect {
                gateway_id: _,
                pane,
            } => {
                let pane = *pane;
                let event_tx = self.event_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let detection = crate::config::openclaw::detect_local_openclaw();
                    let _ = event_tx.send(AppEvent::OpenClawAutoDetected { pane, detection });
                });
            }
            Effect::OpenClawReconnect { gateway_id } => {
                self.send_command(gateway_id, OpenClawCommand::ReconnectNow);
            }
            Effect::PersistOpenClawDeviceToken {
                gateway_id,
                device_token,
            } => {
                sync_cached_device_token(&self.inner, gateway_id, device_token);
                let gid = gateway_id.clone();
                let token = device_token.clone();
                if tokio::runtime::Handle::try_current().is_ok() {
                    tokio::task::spawn_blocking(move || {
                        persist_device_token_to_disk(&gid, &token);
                    });
                }
            }
            Effect::SendDesktopNotification { title, body } => {
                let title = title.clone();
                let body = body.clone();
                tokio::task::spawn_blocking(move || {
                    crate::platform::notify::send_desktop_notification(&title, &body);
                });
            }
            Effect::OpenOpenClawSettings => {
                tracing::debug!("open openclaw settings effect reached bridge directly");
            }
            _ => {}
        }
    }
}

fn send_missing_client_failure(
    event_tx: &tokio::sync::mpsc::UnboundedSender<AppEvent>,
    gateway_id: &str,
    pane: Option<crate::tiling::PaneId>,
    op: &str,
    session_key: Option<String>,
    attempt_id: Option<u64>,
) -> Result<(), ()> {
    event_tx
        .send(AppEvent::OpenClaw(GatewayOpenClawEvent {
            gateway_id: gateway_id.to_string(),
            event: OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                pane,
                op: op.to_string(),
                session_key,
                attempt_id,
                message: "Gateway is not connected".to_string(),
            }),
        }))
        .map_err(|_| ())
}

/// 任务/定时 RPC 没有绑定窗格：优先用 Tasks 模态的源窗格，其次当前聚焦的 Automation 窗格。
fn feedback_pane(state: &AppState) -> Option<crate::tiling::PaneId> {
    if let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref()
        && state.pane_anywhere(dialog.source_pane).is_some()
    {
        return Some(dialog.source_pane);
    }
    let active = state.active_tab().layout.focus();
    state
        .pane_anywhere(active)
        .filter(|pane| pane.lx.entry == crate::app::state::LxEntry::Automation)
        .map(|_| active)
}

fn is_gateway_local(state: &AppState, gateway_id: &str) -> bool {
    state
        .openclaw_config
        .effective_gateways()
        .into_iter()
        .find(|g| g.id == gateway_id)
        .map_or(gateway_id == LOCAL_GATEWAY_ID, |g| {
            is_loopback_gateway_url(&g.gateway_url)
        })
}

/// 判定该 `Effect` 是否属于 OpenClaw / Automation（不进入 SQLite 持久化与原生聊天泵）。
pub fn is_openclaw_effect(effect: &Effect) -> bool {
    effect.is_openclaw()
}

fn non_empty_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn non_empty_opt(value: Option<&str>) -> Option<String> {
    value.and_then(non_empty_string)
}

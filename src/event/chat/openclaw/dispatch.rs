//! OpenClaw Gateway 多主机 `Effect` 分派与本地/远程附件打包调度。

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::ToastKind;
use crate::config::openclaw::{LOCAL_GATEWAY_ID, is_loopback_gateway_url};
use crate::event::AppEvent;
use crate::openclaw::OpenClawCommand;
use crate::openclaw::attachments::{pack_attachments, pack_remote_attachments};
use crate::ui::text;

use super::{OpenClawBridge, persist_device_token_to_disk, sync_cached_device_token};

impl OpenClawBridge {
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
                    self.send_command(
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
                    return;
                }

                let Some(client) = self.client_for(gateway_id) else {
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
                        client.send(OpenClawCommand::SendChat {
                            session_key,
                            agent_id: resolved_agent,
                            message: prepared.message,
                            attachments: prepared.attachments,
                            queue_mode,
                            idempotency_key: Some(idempotency_key),
                        });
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
                                client.send(OpenClawCommand::SendChat {
                                    session_key,
                                    agent_id: resolved_agent,
                                    message: prepared.message,
                                    attachments: prepared.attachments,
                                    queue_mode,
                                    idempotency_key: Some(idempotency_key),
                                });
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
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::CreateSession {
                        pane: Some(*pane),
                        agent_id: non_empty_string(agent_id),
                    },
                );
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
                self.send_command(
                    gateway_id,
                    OpenClawCommand::LoadHistory {
                        pane: Some(*pane),
                        session_key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                        limit: None,
                        silent: *silent,
                    },
                );
            }
            Effect::OpenClawPatchSession {
                gateway_id,
                pane: _,
                session_key,
                label,
                model,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::PatchSession {
                        key: session_key.clone(),
                        label: label.clone(),
                        model: model.clone(),
                    },
                );
            }
            Effect::OpenClawDeleteSession {
                gateway_id,
                pane: _,
                session_key,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::DeleteSession {
                        key: session_key.clone(),
                    },
                );
            }
            Effect::OpenClawResetSession {
                gateway_id,
                pane: _,
                session_key,
                agent_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::ResetSession {
                        key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                    },
                );
            }
            Effect::OpenClawCompactSession {
                gateway_id,
                pane: _,
                session_key,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::CompactSession {
                        key: session_key.clone(),
                    },
                );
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
                self.send_command(
                    gateway_id,
                    OpenClawCommand::ForkSession {
                        pane: Some(*pane),
                        key: session_key.clone(),
                        agent_id: non_empty_opt(agent_id.as_deref()),
                        entry_id: entry_id.clone(),
                    },
                );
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
                self.send_command(
                    gateway_id,
                    OpenClawCommand::LoadCronRuns {
                        job_id: job_id.clone(),
                    },
                );
            }
            Effect::OpenClawCancelTask {
                gateway_id,
                task_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::CancelTask {
                        task_id: task_id.clone(),
                    },
                );
            }
            Effect::OpenClawRetryTask {
                gateway_id,
                task_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::RetryTask {
                        task_id: task_id.clone(),
                    },
                );
            }
            Effect::OpenClawDismissTask {
                gateway_id,
                task_id,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::DismissTask {
                        task_id: task_id.clone(),
                    },
                );
            }
            Effect::OpenClawRunCronNow { gateway_id, job_id } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::RunCronNow {
                        job_id: job_id.clone(),
                    },
                );
            }
            Effect::OpenClawToggleCron {
                gateway_id,
                job_id,
                enabled,
            } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::ToggleCron {
                        job_id: job_id.clone(),
                        enabled: *enabled,
                    },
                );
            }
            Effect::OpenClawRemoveCron { gateway_id, job_id } => {
                self.send_command(
                    gateway_id,
                    OpenClawCommand::RemoveCron {
                        job_id: job_id.clone(),
                    },
                );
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

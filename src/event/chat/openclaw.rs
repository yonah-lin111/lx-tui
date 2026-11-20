//! OpenClaw Gateway 事件桥接：将应用层 `Effect` 分派到后台 WS 客户端，并回投领域事件。

use std::time::Instant;

use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::config::openclaw::{
    LocalOpenClawDetection, OpenClawSettings, detect_local_openclaw, effective_connection_params,
    save_openclaw, validate,
};
use crate::openclaw::attachments::pack_attachments;
use crate::openclaw::{
    OpenClawClient, OpenClawCommand, OpenClawConnStatus, OpenClawDisconnectReason,
};
use crate::settings::service::OpenClawRuntimeSummary;
use crate::tiling::PaneId;
use crate::ui::text;

use super::ChatStreams;
use crate::event::AppEvent;

/// OpenClaw Gateway 后台客户端桥接句柄：负责转发 RPC 指令、阻塞打包附件与触发系统通知。
#[derive(Debug, Clone)]
pub struct OpenClawBridge {
    client: OpenClawClient,
    event_tx: mpsc::UnboundedSender<AppEvent>,
}

impl OpenClawBridge {
    /// 启动后台 `OpenClawClient` 并建立 `OpenClawEvent -> AppEvent::OpenClaw` 转发任务。
    pub fn spawn(initial: OpenClawSettings, event_tx: mpsc::UnboundedSender<AppEvent>) -> Self {
        let (oc_tx, mut oc_rx) = mpsc::unbounded_channel();
        let client = OpenClawClient::spawn(initial, oc_tx);
        let forward_tx = event_tx.clone();
        tokio::spawn(async move {
            while let Some(event) = oc_rx.recv().await {
                if forward_tx.send(AppEvent::OpenClaw(event)).is_err() {
                    break;
                }
            }
        });
        Self { client, event_tx }
    }

    /// 热更新 OpenClaw 配置并通知后台 WS 客户端重连。
    pub fn reconfigure(&self, settings: OpenClawSettings) {
        self.client.send(OpenClawCommand::Reconfigure(settings));
    }

    /// 将 OpenClaw `Effect` 分派到后台 Gateway 客户端或阻塞工作线程。
    pub fn dispatch(&self, state: &AppState, effect: &Effect) {
        match effect {
            Effect::OpenClawSend {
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
                    self.client.send(OpenClawCommand::SendChat {
                        session_key: session_key.clone(),
                        agent_id: resolved_agent,
                        message: message.clone(),
                        attachments: Vec::new(),
                        queue_mode: queue_mode.clone(),
                        idempotency_key: Some(idempotency_key.clone()),
                    });
                    return;
                }

                let client = self.client.clone();
                let event_tx = self.event_tx.clone();
                let policy = state.openclaw.policy.clone();
                let pane = *pane;
                let session_key = session_key.clone();
                let message = message.clone();
                let attachment_paths = attachment_paths.clone();
                let queue_mode = queue_mode.clone();
                let idempotency_key = idempotency_key.clone();

                tokio::task::spawn_blocking(move || {
                    let prepared = pack_attachments(message, &attachment_paths, &policy);
                    if !prepared.degraded_paths.is_empty() {
                        let count = prepared.degraded_paths.len();
                        let notice = if count == 1 {
                            "1 file sent as local path reference (size/read limit)".to_string()
                        } else {
                            format!("{count} files sent as local path references (size/read limit)")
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
                });
            }
            Effect::OpenClawCreateSession { pane: _, agent_id } => {
                self.client.send(OpenClawCommand::CreateSession {
                    agent_id: non_empty_string(agent_id),
                });
            }
            Effect::OpenClawAbort {
                pane: _,
                session_key,
                run_id,
            } => {
                self.client.send(OpenClawCommand::AbortChat {
                    session_key: session_key.clone(),
                    run_id: run_id.clone(),
                });
            }
            Effect::OpenClawListSessions { pane: _, agent_id } => {
                self.client.send(OpenClawCommand::ListSessions {
                    agent_id: non_empty_opt(agent_id.as_deref()),
                });
            }
            Effect::OpenClawLoadHistory {
                pane: _,
                session_key,
                agent_id,
            } => {
                self.client.send(OpenClawCommand::LoadHistory {
                    session_key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                    limit: None,
                });
            }
            Effect::OpenClawPatchSession {
                pane: _,
                session_key,
                label,
                model,
            } => {
                self.client.send(OpenClawCommand::PatchSession {
                    key: session_key.clone(),
                    label: label.clone(),
                    model: model.clone(),
                });
            }
            Effect::OpenClawDeleteSession {
                pane: _,
                session_key,
            } => {
                self.client.send(OpenClawCommand::DeleteSession {
                    key: session_key.clone(),
                });
            }
            Effect::OpenClawResetSession {
                pane: _,
                session_key,
                agent_id,
            } => {
                self.client.send(OpenClawCommand::ResetSession {
                    key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                });
            }
            Effect::OpenClawCompactSession {
                pane: _,
                session_key,
            } => {
                self.client.send(OpenClawCommand::CompactSession {
                    key: session_key.clone(),
                });
            }
            Effect::OpenClawRewindSession {
                pane: _,
                session_key,
                agent_id,
                entry_id,
                refill_text: _,
            } => {
                self.client.send(OpenClawCommand::RewindSession {
                    key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                    entry_id: entry_id.clone(),
                });
            }
            Effect::OpenClawForkSession {
                pane: _,
                session_key,
                agent_id,
                entry_id,
                refill_text: _,
            } => {
                self.client.send(OpenClawCommand::ForkSession {
                    key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                    entry_id: entry_id.clone(),
                });
            }
            Effect::OpenClawRefreshCommands {
                agent_id,
                session_key,
            } => {
                self.client.send(OpenClawCommand::RefreshCommands {
                    agent_id: agent_id.clone(),
                    session_key: session_key.clone(),
                });
            }
            Effect::OpenClawRefreshMentionCatalog { agent_id } => {
                self.client.send(OpenClawCommand::RefreshMentionCatalog {
                    agent_id: agent_id.clone(),
                });
            }
            Effect::OpenClawRefreshTasksAndCron => {
                self.client.send(OpenClawCommand::RefreshTasksAndCron);
            }
            Effect::OpenClawLoadCronRuns { job_id } => {
                self.client.send(OpenClawCommand::LoadCronRuns {
                    job_id: job_id.clone(),
                });
            }
            Effect::OpenClawCancelTask { task_id } => {
                self.client.send(OpenClawCommand::CancelTask {
                    task_id: task_id.clone(),
                });
            }
            Effect::OpenClawRetryTask { task_id } => {
                self.client.send(OpenClawCommand::RetryTask {
                    task_id: task_id.clone(),
                });
            }
            Effect::OpenClawDismissTask { task_id } => {
                self.client.send(OpenClawCommand::DismissTask {
                    task_id: task_id.clone(),
                });
            }
            Effect::OpenClawRunCronNow { job_id } => {
                self.client.send(OpenClawCommand::RunCronNow {
                    job_id: job_id.clone(),
                });
            }
            Effect::OpenClawToggleCron { job_id, enabled } => {
                self.client.send(OpenClawCommand::ToggleCron {
                    job_id: job_id.clone(),
                    enabled: *enabled,
                });
            }
            Effect::OpenClawRemoveCron { job_id } => {
                self.client.send(OpenClawCommand::RemoveCron {
                    job_id: job_id.clone(),
                });
            }
            Effect::OpenClawResolveApproval { id, decision } => {
                self.client.send(OpenClawCommand::ResolveApproval {
                    id: id.clone(),
                    decision: decision.clone(),
                });
            }
            Effect::OpenClawResolveQuestion { id, answers } => {
                self.client.send(OpenClawCommand::ResolveQuestion {
                    id: id.clone(),
                    answers: answers.clone(),
                });
            }
            Effect::OpenClawAutoDetect { pane } => {
                let pane = *pane;
                let event_tx = self.event_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let detection = detect_local_openclaw();
                    let _ = event_tx.send(AppEvent::OpenClawAutoDetected { pane, detection });
                });
            }
            Effect::OpenClawReconnect => {
                self.client.send(OpenClawCommand::ReconnectNow);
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

    /// 停止后台 Gateway WS 客户端。
    pub fn shutdown(&self) {
        self.client.send(OpenClawCommand::Shutdown);
    }
}

/// 判定该 `Effect` 是否属于 OpenClaw / Automation（不进入 SQLite 持久化与原生聊天泵）。
pub fn is_openclaw_effect(effect: &Effect) -> bool {
    effect.is_openclaw()
}

/// 构造推送给设置页的 OpenClaw 实时运行态摘要。
pub fn build_runtime_summary(state: &AppState) -> OpenClawRuntimeSummary {
    let connected = state.openclaw.is_connected();
    let (status_label, detail) = match &state.openclaw.status {
        OpenClawConnStatus::Connected => ("Connected".to_string(), None),
        OpenClawConnStatus::Connecting => ("Connecting".to_string(), None),
        OpenClawConnStatus::Reconnecting { attempt, reason } => (
            "Reconnecting".to_string(),
            Some(if reason.trim().is_empty() {
                format!("Attempt {attempt}")
            } else {
                format!("Attempt {attempt}: {reason}")
            }),
        ),
        OpenClawConnStatus::Disconnected(reason) => match reason {
            OpenClawDisconnectReason::Disabled => ("Disabled".to_string(), None),
            OpenClawDisconnectReason::NotConfigured => ("Not configured".to_string(), None),
            OpenClawDisconnectReason::GatewayUnreachable { url, detail } => (
                "Gateway unreachable".to_string(),
                Some(if detail.trim().is_empty() {
                    url.clone()
                } else {
                    format!("{url}: {detail}")
                }),
            ),
            OpenClawDisconnectReason::AuthFailed { code, message } => (
                "Authentication failed".to_string(),
                Some(if code.trim().is_empty() {
                    message.clone()
                } else {
                    format!("{code}: {message}")
                }),
            ),
            OpenClawDisconnectReason::ProtocolMismatch { expected } => (
                "Protocol mismatch".to_string(),
                Some(format!("Expected protocol v{expected}")),
            ),
            OpenClawDisconnectReason::NetworkError { detail } => (
                "Disconnected".to_string(),
                (!detail.trim().is_empty()).then(|| detail.clone()),
            ),
        },
    };

    let default_agent = state.openclaw.default_agent_id(&state.openclaw_config);
    let default_model = state
        .openclaw
        .agents
        .iter()
        .find(|agent| agent.id == default_agent)
        .and_then(|agent| agent.model.clone())
        .or_else(|| state.openclaw.models.first().map(|model| model.id.clone()));

    OpenClawRuntimeSummary {
        connected,
        status_label,
        detail,
        version: state.openclaw.server_version.clone(),
        agents: state
            .openclaw
            .agents
            .iter()
            .map(|agent| agent.id.clone())
            .collect(),
        default_model,
        max_image_bytes: state.openclaw.policy.max_image_bytes,
        max_attachment_bytes: state.openclaw.policy.max_attachment_bytes,
    }
}

/// 应用后台本机探测结果：命中则更新并保存配置、触发重连与成功提示，未命中则弹引导提示。
pub(crate) fn apply_auto_detect(
    state: &mut AppState,
    streams: &ChatStreams,
    pane: PaneId,
    detection: Option<LocalOpenClawDetection>,
) {
    let Some(local) = detection.filter(|info| info.installed) else {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::OPENCLAW_AUTO_DETECT_NOT_FOUND,
                Some(pane),
                Instant::now(),
            ),
        );
        return;
    };

    let mut next = state.openclaw_config.clone();
    next.enabled = true;
    next.gateway_url = local.gateway_url;
    if let Some(token) = local.auth_token
        && !token.trim().is_empty()
    {
        next.auth_token = token;
    }
    if next.default_agent.trim().is_empty()
        && let Some(agent) = local.default_agent
        && !agent.trim().is_empty()
    {
        next.default_agent = agent;
    }

    if let Err(error) = validate(&next) {
        tracing::warn!(%error, "detected local openclaw config failed validation");
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                error.to_string(),
                Some(pane),
                Instant::now(),
            ),
        );
        return;
    }

    state.openclaw_config = next.clone();
    let (_, _, used_auto_detect) = effective_connection_params(&state.openclaw_config);
    state.openclaw.used_auto_detect =
        used_auto_detect || !state.openclaw_config.auth_token.is_empty();
    streams.reconfigure_openclaw(state.openclaw_config.clone());

    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::spawn_blocking(move || {
            if let Err(error) = save_openclaw(&next) {
                tracing::warn!(%error, "saving auto-detected openclaw config failed");
            }
        });
    }

    update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Default,
            text::OPENCLAW_AUTO_DETECT_APPLIED,
            Some(pane),
            Instant::now(),
        ),
    );
}

/// 在系统浏览器打开本地设置页 `OpenClaw` 标签（`#/settings?tab=openclaw`）。
pub(crate) fn open_openclaw_settings_browser(
    state: &mut AppState,
    settings_url: Option<&str>,
) -> bool {
    let Some(base) = settings_url else {
        tracing::warn!("settings web console service is unavailable for openclaw settings");
        let toast = Toast::new(
            ToastKind::Danger,
            text::TOAST_WEB_UNAVAILABLE,
            None,
            Instant::now(),
        );
        let focus = state.active_tab().layout.focus();
        if state.is_lx_pane(focus) {
            update::show_lx_toast(state, focus, toast);
        } else {
            update::show_toast(state, toast);
        }
        return true;
    };

    let target_url = format!("{base}?tab=openclaw");
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::spawn_blocking(move || {
            if let Err(error) = crate::platform::open_browser(&target_url) {
                tracing::warn!(%error, "opening openclaw settings page failed");
            }
        });
    } else if let Err(error) = crate::platform::open_browser(&target_url) {
        tracing::warn!(%error, "opening openclaw settings page failed");
    }
    false
}

fn non_empty_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn non_empty_opt(value: Option<&str>) -> Option<String> {
    value.and_then(non_empty_string)
}

#[cfg(test)]
mod tests;

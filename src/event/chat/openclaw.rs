//! OpenClaw Gateway 事件桥接：将应用层 `Effect` 分派到后台 WS 客户端，并回投领域事件。

use std::sync::{Arc, Mutex};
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
    GatewayPolicy, OpenClawClient, OpenClawCommand, OpenClawConnStatus, OpenClawDisconnectReason,
    OpenClawEvent,
};
use crate::settings::service::OpenClawRuntimeSummary;
use crate::tiling::PaneId;
use crate::ui::text;

use super::ChatStreams;
use crate::event::AppEvent;

#[derive(Debug)]
struct BridgeActivation {
    client: Option<OpenClawClient>,
    last_settings: OpenClawSettings,
    last_effective_enabled: bool,
    last_effective: Option<OpenClawSettings>,
    last_has_automation_pane: bool,
}

/// OpenClaw Gateway 后台客户端桥接句柄：负责按激活策略启停、转发 RPC 指令、阻塞打包附件与触发系统通知。
#[derive(Debug, Clone)]
pub struct OpenClawBridge {
    inner: Arc<Mutex<BridgeActivation>>,
    event_tx: mpsc::UnboundedSender<AppEvent>,
}

impl OpenClawBridge {
    fn spawn_client(
        initial: OpenClawSettings,
        event_tx: mpsc::UnboundedSender<AppEvent>,
    ) -> OpenClawClient {
        let (oc_tx, mut oc_rx) = mpsc::unbounded_channel();
        let client = OpenClawClient::spawn(initial, oc_tx);
        tokio::spawn(async move {
            while let Some(event) = oc_rx.recv().await {
                if event_tx.send(AppEvent::OpenClaw(event)).is_err() {
                    break;
                }
            }
        });
        client
    }

    /// 携带当前工作区/单窗口是否存在 Automation 窗格的状态启动桥接。
    pub fn spawn_with_activation(
        initial: OpenClawSettings,
        has_automation_pane: bool,
        event_tx: mpsc::UnboundedSender<AppEvent>,
    ) -> Self {
        let mut bridge = Self {
            inner: Arc::new(Mutex::new(BridgeActivation {
                client: None,
                last_settings: initial.clone(),
                last_effective_enabled: false,
                last_effective: None,
                last_has_automation_pane: has_automation_pane,
            })),
            event_tx,
        };
        bridge.sync_activation(&initial, has_automation_pane);
        bridge
    }

    /// 按 `enabled && (background_connect || has_automation_pane)` 动态启停后台 WS 连接；
    /// 等效配置未变化时为 O(1) 空操作，离开 Automation 且关闭后台常驻时立即断连释放资源。
    pub fn sync_activation(&mut self, settings: &OpenClawSettings, has_automation_pane: bool) {
        self.apply_activation(settings, has_automation_pane);
    }

    /// 热更新 OpenClaw 配置并按当前激活策略决定重连或保持休眠。
    pub fn reconfigure(&self, settings: OpenClawSettings) {
        let has_automation_pane = {
            let inner = match self.inner.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            inner.last_has_automation_pane
        };
        self.apply_activation(&settings, has_automation_pane);
    }

    fn apply_activation(&self, settings: &OpenClawSettings, has_automation_pane: bool) {
        let should_connect =
            settings.enabled && (settings.background_connect || has_automation_pane);
        let effective = OpenClawSettings {
            enabled: should_connect,
            ..settings.clone()
        };
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let raw_enabled_changed = inner.last_settings.enabled != settings.enabled;
        let first_sync = inner.last_effective.is_none();
        inner.last_settings = settings.clone();
        inner.last_has_automation_pane = has_automation_pane;
        if inner.last_effective.as_ref() == Some(&effective) {
            if !settings.enabled && raw_enabled_changed && inner.client.is_none() {
                let _ = self
                    .event_tx
                    .send(AppEvent::OpenClaw(OpenClawEvent::ConnectionChanged {
                        status: OpenClawConnStatus::Disconnected(
                            OpenClawDisconnectReason::Disabled,
                        ),
                        server_version: None,
                        policy: GatewayPolicy::default(),
                    }));
            }
            return;
        }
        inner.last_effective = Some(effective.clone());
        inner.last_effective_enabled = should_connect;
        if should_connect {
            if let Some(client) = inner.client.as_ref() {
                client.send(OpenClawCommand::Reconfigure(effective));
            } else {
                inner.client = Some(Self::spawn_client(effective, self.event_tx.clone()));
            }
        } else if let Some(client) = inner.client.as_ref() {
            client.send(OpenClawCommand::Reconfigure(effective));
        } else if !settings.enabled && (first_sync || raw_enabled_changed) {
            let _ = self
                .event_tx
                .send(AppEvent::OpenClaw(OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled),
                    server_version: None,
                    policy: GatewayPolicy::default(),
                }));
        }
    }

    fn client(&self) -> Option<OpenClawClient> {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.client.clone()
    }

    fn send_command(&self, command: OpenClawCommand) {
        if let Some(client) = self.client() {
            client.send(command);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_client_spawned(&self) -> bool {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.client.is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_effective_enabled(&self) -> bool {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.last_effective_enabled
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
                    self.send_command(OpenClawCommand::SendChat {
                        session_key: session_key.clone(),
                        agent_id: resolved_agent,
                        message: message.clone(),
                        attachments: Vec::new(),
                        queue_mode: queue_mode.clone(),
                        idempotency_key: Some(idempotency_key.clone()),
                    });
                    return;
                }

                let Some(client) = self.client() else {
                    return;
                };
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
            Effect::OpenClawCreateSession { pane, agent_id } => {
                self.send_command(OpenClawCommand::CreateSession {
                    pane: Some(*pane),
                    agent_id: non_empty_string(agent_id),
                });
            }
            Effect::OpenClawAbort {
                pane: _,
                session_key,
                run_id,
            } => {
                self.send_command(OpenClawCommand::AbortChat {
                    session_key: session_key.clone(),
                    run_id: run_id.clone(),
                });
            }
            Effect::OpenClawListSessions { pane, agent_id } => {
                self.send_command(OpenClawCommand::ListSessions {
                    pane: Some(*pane),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                });
            }
            Effect::OpenClawLoadHistory {
                pane,
                session_key,
                agent_id,
                silent,
            } => {
                self.send_command(OpenClawCommand::LoadHistory {
                    pane: Some(*pane),
                    session_key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                    limit: None,
                    silent: *silent,
                });
            }
            Effect::OpenClawPatchSession {
                pane: _,
                session_key,
                label,
                model,
            } => {
                self.send_command(OpenClawCommand::PatchSession {
                    key: session_key.clone(),
                    label: label.clone(),
                    model: model.clone(),
                });
            }
            Effect::OpenClawDeleteSession {
                pane: _,
                session_key,
            } => {
                self.send_command(OpenClawCommand::DeleteSession {
                    key: session_key.clone(),
                });
            }
            Effect::OpenClawResetSession {
                pane: _,
                session_key,
                agent_id,
            } => {
                self.send_command(OpenClawCommand::ResetSession {
                    key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                });
            }
            Effect::OpenClawCompactSession {
                pane: _,
                session_key,
            } => {
                self.send_command(OpenClawCommand::CompactSession {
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
                self.send_command(OpenClawCommand::RewindSession {
                    key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                    entry_id: entry_id.clone(),
                });
            }
            Effect::OpenClawForkSession {
                pane,
                session_key,
                agent_id,
                entry_id,
                refill_text: _,
            } => {
                self.send_command(OpenClawCommand::ForkSession {
                    pane: Some(*pane),
                    key: session_key.clone(),
                    agent_id: non_empty_opt(agent_id.as_deref()),
                    entry_id: entry_id.clone(),
                });
            }
            Effect::OpenClawRefreshMentionCatalog { agent_id } => {
                self.send_command(OpenClawCommand::RefreshMentionCatalog {
                    agent_id: agent_id.clone(),
                });
            }
            Effect::OpenClawRefreshTasksAndCron => {
                self.send_command(OpenClawCommand::RefreshTasksAndCron);
            }
            Effect::OpenClawLoadCronRuns { job_id } => {
                self.send_command(OpenClawCommand::LoadCronRuns {
                    job_id: job_id.clone(),
                });
            }
            Effect::OpenClawCancelTask { task_id } => {
                self.send_command(OpenClawCommand::CancelTask {
                    task_id: task_id.clone(),
                });
            }
            Effect::OpenClawRetryTask { task_id } => {
                self.send_command(OpenClawCommand::RetryTask {
                    task_id: task_id.clone(),
                });
            }
            Effect::OpenClawDismissTask { task_id } => {
                self.send_command(OpenClawCommand::DismissTask {
                    task_id: task_id.clone(),
                });
            }
            Effect::OpenClawRunCronNow { job_id } => {
                self.send_command(OpenClawCommand::RunCronNow {
                    job_id: job_id.clone(),
                });
            }
            Effect::OpenClawToggleCron { job_id, enabled } => {
                self.send_command(OpenClawCommand::ToggleCron {
                    job_id: job_id.clone(),
                    enabled: *enabled,
                });
            }
            Effect::OpenClawRemoveCron { job_id } => {
                self.send_command(OpenClawCommand::RemoveCron {
                    job_id: job_id.clone(),
                });
            }
            Effect::OpenClawResolveApproval { id, decision } => {
                self.send_command(OpenClawCommand::ResolveApproval {
                    id: id.clone(),
                    decision: decision.clone(),
                });
            }
            Effect::OpenClawResolveQuestion { id, answers } => {
                self.send_command(OpenClawCommand::ResolveQuestion {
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
                self.send_command(OpenClawCommand::ReconnectNow);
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
        self.send_command(OpenClawCommand::Shutdown);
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
            OpenClawDisconnectReason::PairingRequired {
                request_id,
                device_id,
                message,
            } => (
                "Pairing required".to_string(),
                Some(if let Some(req) = request_id {
                    format!("Approve request {req} (device {device_id})")
                } else if !message.trim().is_empty() {
                    message.clone()
                } else {
                    format!("Approve device {device_id}")
                }),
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

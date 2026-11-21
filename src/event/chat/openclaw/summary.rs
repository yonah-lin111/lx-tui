//! OpenClaw 多主机运行态摘要构造、本机自动探测应用与设置页跳转。

use std::time::Instant;

use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::config::openclaw::{
    LOCAL_GATEWAY_ID, LocalOpenClawDetection, effective_connection_params, save_openclaw, validate,
};
use crate::openclaw::{GatewayPolicy, OpenClawConnStatus, OpenClawDisconnectReason};
use crate::settings::service::{OpenClawGatewayRuntimeSummary, OpenClawRuntimeSummary};
use crate::tiling::PaneId;
use crate::ui::text;

use super::super::ChatStreams;

fn summarize_status(status: &OpenClawConnStatus) -> (String, Option<String>) {
    match status {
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
    }
}

/// 构造推送给设置页的 OpenClaw 多主机实时运行态摘要。
pub fn build_runtime_summary(state: &AppState) -> OpenClawRuntimeSummary {
    let profiles = state.openclaw_config.effective_gateways();
    let default_id = state.openclaw.default_gateway_id(&state.openclaw_config);

    let mut gateways = Vec::with_capacity(profiles.len());
    for profile in &profiles {
        let rt_opt = state.openclaw.gateway(&profile.id);
        let fallback_status = if !state.openclaw_config.enabled || !profile.enabled {
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled)
        } else {
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured)
        };
        let status = rt_opt.map_or(&fallback_status, |rt| &rt.status);
        let connected = rt_opt.is_some_and(|rt| rt.is_connected());
        // 未开启后台常驻时，启用中的主机在 Automation 关闭期间处于按需待命而非禁用。
        let parked_idle = state.openclaw_config.enabled
            && profile.enabled
            && !state.openclaw_config.background_connect
            && matches!(
                status,
                OpenClawConnStatus::Disconnected(
                    OpenClawDisconnectReason::Disabled | OpenClawDisconnectReason::NotConfigured
                )
            );
        let (status_label, detail) = if parked_idle {
            (
                "idle".to_string(),
                Some("Idle (connects when Automation opens)".to_string()),
            )
        } else {
            summarize_status(status)
        };
        let (pairing_required, pairing_request_id, pairing_device_id) = match status {
            OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::PairingRequired {
                request_id,
                device_id,
                ..
            }) => (true, request_id.clone(), Some(device_id.clone())),
            _ => (false, None, None),
        };
        let device_id = pairing_device_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| rt_opt.and_then(|rt| rt.device_id.clone()))
            .or_else(|| state.openclaw.device_id.clone());
        let approve_command = pairing_required.then(|| {
            match pairing_request_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(req) => format!("openclaw devices approve {req}"),
                None => "openclaw devices list".to_string(),
            }
        });

        let default_agent = state
            .openclaw
            .default_agent_id_for(&profile.id, &state.openclaw_config);
        let default_model = rt_opt.and_then(|rt| {
            rt.agents
                .iter()
                .find(|agent| agent.id == default_agent)
                .and_then(|agent| agent.model.clone())
                .or_else(|| rt.models.first().map(|model| model.id.clone()))
        });
        let policy = rt_opt.map(|rt| rt.policy.clone()).unwrap_or_default();

        gateways.push(OpenClawGatewayRuntimeSummary {
            gateway_id: profile.id.clone(),
            name: profile.name.clone(),
            gateway_url: profile.gateway_url.clone(),
            enabled: state.openclaw_config.enabled && profile.enabled,
            connected,
            status_label,
            detail,
            pairing_required,
            pairing_request_id,
            device_id,
            approve_command,
            version: rt_opt.and_then(|rt| rt.server_version.clone()),
            agents: rt_opt
                .map(|rt| rt.agents.iter().map(|a| a.id.clone()).collect())
                .unwrap_or_default(),
            default_model,
            max_image_bytes: policy.max_image_bytes,
            max_attachment_bytes: policy.max_attachment_bytes,
        });
    }

    let primary = gateways
        .iter()
        .find(|g| g.gateway_id == default_id && g.connected)
        .or_else(|| gateways.iter().find(|g| g.connected))
        .or_else(|| gateways.iter().find(|g| g.gateway_id == default_id))
        .or_else(|| gateways.first());
    let (
        connected,
        status_label,
        detail,
        version,
        agents,
        default_model,
        max_image_bytes,
        max_attachment_bytes,
    ) = match primary {
        Some(gw) => (
            gw.connected,
            gw.status_label.clone(),
            gw.detail.clone(),
            gw.version.clone(),
            gw.agents.clone(),
            gw.default_model.clone(),
            gw.max_image_bytes,
            gw.max_attachment_bytes,
        ),
        None => {
            let policy = GatewayPolicy::default();
            (
                false,
                "Not configured".to_string(),
                None,
                None,
                Vec::new(),
                None,
                policy.max_image_bytes,
                policy.max_attachment_bytes,
            )
        }
    };

    OpenClawRuntimeSummary {
        connected,
        status_label,
        detail,
        version,
        agents,
        default_model,
        max_image_bytes,
        max_attachment_bytes,
        gateways,
    }
}

/// 应用后台本机探测结果：命中则更新 `local` 主机配置、触发重连与成功提示，未命中则弹引导提示。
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

    let mut next = state.openclaw_config.clone().normalize();
    next.enabled = true;
    if let Some(local_gw) = next.gateway_mut(LOCAL_GATEWAY_ID) {
        local_gw.enabled = true;
        local_gw.gateway_url = local.gateway_url;
        if let Some(token) = local.auth_token
            && !token.trim().is_empty()
        {
            local_gw.auth_token = token;
        }
        if local_gw.default_agent.trim().is_empty()
            && let Some(agent) = local.default_agent
            && !agent.trim().is_empty()
        {
            local_gw.default_agent = agent;
        }
    }
    next.sync_legacy_from_default();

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

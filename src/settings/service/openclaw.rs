//! OpenClaw Gateway 设置页 API：多主机配置读写、只读本机探测、短连接测试与局域网一键导入探测。

use serde::Deserialize;
use serde_json::{Value, json};

use super::handlers::{Request, Response};
use super::{ServiceState, SettingsEvent};
use crate::config::ConfigError;
use crate::config::openclaw::{
    DEFAULT_GATEWAY_URL, LOCAL_GATEWAY_ID, LocalOpenClawDetection, OpenClawDeviceIdentity,
    OpenClawGatewayProfile, OpenClawSettings, detect_local_openclaw, detect_local_openclaw_from,
    is_loopback_gateway_url, is_valid_gateway_id, load_openclaw_from,
    load_or_create_device_identity_in, openclaw_config_io_lock, save_openclaw_to, strip_ws_scheme,
    token_preview, validate, validate_gateway_profile,
};
use crate::openclaw::probe::{OpenClawProbeOutcome, probe_gateway};

const NOT_INSTALLED_HINT: &str = "Local ~/.openclaw/openclaw.json was not found. Install OpenClaw and run `openclaw onboard` first.";
const DEFAULT_GATEWAY_PORT: u16 = 18789;

#[derive(Default, Deserialize)]
#[serde(default)]
struct PutGatewayProfileRequest {
    id: String,
    name: Option<String>,
    enabled: Option<bool>,
    gateway_url: String,
    auth_token: String,
    clear_token: bool,
    default_agent: String,
    allow_empty_token: Option<bool>,
}

#[derive(Deserialize)]
#[serde(default)]
struct PutOpenClawRequest {
    enabled: bool,
    default_gateway: String,
    gateways: Option<Vec<PutGatewayProfileRequest>>,
    gateway_url: String,
    auth_token: String,
    clear_token: bool,
    default_agent: String,
    allow_empty_token: Option<bool>,
    desktop_notifications: bool,
    in_app_alerts: bool,
    background_connect: bool,
}

impl Default for PutOpenClawRequest {
    fn default() -> Self {
        let defaults = OpenClawSettings::default();
        Self {
            enabled: defaults.enabled,
            default_gateway: defaults.default_gateway,
            gateways: None,
            gateway_url: defaults.gateway_url,
            auth_token: String::new(),
            clear_token: false,
            default_agent: defaults.default_agent,
            allow_empty_token: None,
            desktop_notifications: defaults.desktop_notifications,
            in_app_alerts: defaults.in_app_alerts,
            background_connect: defaults.background_connect,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TestConnectionRequest {
    gateway_id: String,
    gateway_url: String,
    auth_token: String,
    allow_empty_token: Option<bool>,
}

#[derive(Deserialize)]
#[serde(default)]
struct ImportProbeRequest {
    host: String,
    #[serde(default = "default_import_port")]
    port: u16,
    #[serde(default = "default_import_scheme")]
    scheme: String,
    auth_token: String,
    allow_empty_token: bool,
    name: String,
    auto_save: bool,
}

impl Default for ImportProbeRequest {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: default_import_port(),
            scheme: default_import_scheme(),
            auth_token: String::new(),
            allow_empty_token: false,
            name: String::new(),
            auto_save: false,
        }
    }
}

fn default_import_port() -> u16 {
    DEFAULT_GATEWAY_PORT
}

fn default_import_scheme() -> String {
    "ws".to_string()
}

/// `/api/openclaw*` 入口（由 `handlers::route` 完成 token 与同源校验）。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/openclaw") => get_openclaw(state),
        ("PUT", "/api/openclaw") => {
            let _guard = state.config_write_lock().lock().await;
            put_openclaw(request, state)
        }
        ("POST", "/api/openclaw/detect") => post_detect(state),
        ("POST", "/api/openclaw/test") => post_test(request, state).await,
        ("POST", "/api/openclaw/import-probe") => post_import_probe(request, state).await,
        _ => Response::error(404, "not found"),
    }
}

fn detect_local_for_state(state: &ServiceState) -> Option<LocalOpenClawDetection> {
    if let Some(root) = state.user_root() {
        return detect_local_openclaw_from(&root.join(".openclaw").join("openclaw.json"));
    }
    detect_local_openclaw()
}

fn resolve_device_identity(state: &ServiceState) -> Option<OpenClawDeviceIdentity> {
    let path = state.openclaw_device_path();
    match load_or_create_device_identity_in(&path) {
        Ok(identity) => Some(identity),
        Err(error) => {
            tracing::warn!(
                target: "lx::settings",
                %error,
                path = %path.display(),
                "failed to load or create OpenClaw device identity"
            );
            None
        }
    }
}

fn load_existing_for_write(path: &std::path::Path) -> Result<OpenClawSettings, Response> {
    match load_openclaw_from(path) {
        Ok(existing) => Ok(existing),
        Err(ConfigError::Invalid(_)) => Ok(OpenClawSettings::default()),
        Err(error @ (ConfigError::Io(_) | ConfigError::HomeMissing)) => {
            Err(Response::error(500, &error.to_string()))
        }
    }
}

fn redacted_detection(detected: Option<LocalOpenClawDetection>) -> Value {
    match detected {
        Some(local) => json!({
            "installed": local.installed,
            "config_path": local.config_path.display().to_string(),
            "gateway_url": local.gateway_url,
            "auth_mode": local.auth_mode,
            "has_token": local.auth_token.as_deref().is_some_and(|t| !t.is_empty()),
            "default_agent": local.default_agent,
            "configured_agents": local.configured_agents,
        }),
        None => json!({
            "installed": false, "config_path": null, "gateway_url": null,
            "auth_mode": null, "has_token": false, "default_agent": null, "configured_agents": [],
        }),
    }
}

fn config_error_response(error: ConfigError) -> Response {
    match error {
        ConfigError::Invalid(_) => Response::error(400, &error.to_string()),
        ConfigError::Io(_) | ConfigError::HomeMissing => Response::error(500, &error.to_string()),
    }
}

/// 进程级 `openclaw.json` 读改写互斥锁；中毒锁恢复内层数据继续使用。
fn lock_config_io() -> std::sync::MutexGuard<'static, ()> {
    openclaw_config_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn build_state_payload(
    state: &ServiceState,
    path: &std::path::Path,
    settings: &OpenClawSettings,
    warning: Option<&str>,
    include_ok: bool,
) -> Value {
    let normalized = settings.clone().normalize();
    let mut config = serde_json::to_value(&normalized).unwrap_or_else(|_| json!({}));
    let primary = normalized.primary_profile();
    if let Some(object) = config.as_object_mut() {
        // 绝不向浏览器明文回传已保存的 Gateway Auth Token 或 Device Token。
        object.insert("gateway_url".to_string(), json!(primary.gateway_url));
        object.insert("default_agent".to_string(), json!(primary.default_agent));
        object.insert("auth_token".to_string(), json!(""));
        object.insert(
            "has_token".to_string(),
            json!(!primary.auth_token.trim().is_empty()),
        );
        object.insert(
            "token_preview".to_string(),
            json!(token_preview(&primary.auth_token)),
        );
        object.insert(
            "has_device_token".to_string(),
            json!(!primary.device_token.trim().is_empty()),
        );
        if let Some(gateways) = object.get_mut("gateways").and_then(Value::as_array_mut) {
            for (idx, item) in gateways.iter_mut().enumerate() {
                if let Some(gw_obj) = item.as_object_mut() {
                    let profile = normalized.gateways.get(idx);
                    let raw_tok = profile.map(|g| g.auth_token.as_str()).unwrap_or("");
                    let raw_dev_tok = profile.map(|g| g.device_token.as_str()).unwrap_or("");
                    gw_obj.insert("auth_token".to_string(), json!(""));
                    gw_obj.insert("device_token".to_string(), json!(""));
                    gw_obj.insert("has_token".to_string(), json!(!raw_tok.trim().is_empty()));
                    gw_obj.insert("token_preview".to_string(), json!(token_preview(raw_tok)));
                    gw_obj.insert(
                        "has_device_token".to_string(),
                        json!(!raw_dev_tok.trim().is_empty()),
                    );
                    gw_obj.insert(
                        "is_loopback".to_string(),
                        json!(profile.is_some_and(OpenClawGatewayProfile::is_loopback)),
                    );
                }
            }
        }
    }

    let runtime_summary = state.openclaw_status();
    let runtime_gateways = runtime_summary
        .as_ref()
        .and_then(|s| serde_json::to_value(&s.gateways).ok())
        .unwrap_or_else(|| json!([]));
    let runtime_status = runtime_summary
        .as_ref()
        .and_then(|s| serde_json::to_value(s).ok())
        .unwrap_or(Value::Null);

    let mut payload = json!({
        "config": config,
        "detected": redacted_detection(detect_local_for_state(state)),
        "device_id": resolve_device_identity(state).map(|id| id.device_id),
        "runtime_status": runtime_status,
        "runtime_gateways": runtime_gateways,
        "path": path.display().to_string(),
    });
    if let Some(object) = payload.as_object_mut() {
        if include_ok {
            object.insert("ok".to_string(), json!(true));
        }
        if let Some(warning) = warning {
            object.insert("warning".to_string(), json!(warning));
        }
    }
    payload
}

fn get_openclaw(state: &ServiceState) -> Response {
    let path = state.openclaw_path();
    let (settings, warning) = match load_openclaw_from(&path) {
        Ok(settings) => (settings, None),
        Err(ConfigError::Invalid(detail)) => {
            tracing::warn!(
                error = %detail,
                path = %path.display(),
                "invalid openclaw config; falling back to defaults"
            );
            (OpenClawSettings::default(), Some(detail))
        }
        Err(error @ (ConfigError::Io(_) | ConfigError::HomeMissing)) => {
            return Response::error(500, &error.to_string());
        }
    };
    let payload = build_state_payload(state, &path, &settings, warning.as_deref(), false);
    Response::json(200, payload.to_string())
}

fn resolve_put_tokens(
    prev: Option<&OpenClawGatewayProfile>,
    raw_token: String,
    clear_token: bool,
    gateway_url: &str,
) -> (String, String) {
    // 网关地址变更后旧 auth_token 属于另一台主机，绝不跨主机继承。
    let url_changed = prev.is_some_and(|g| g.gateway_url != gateway_url);
    let auth_token = if raw_token.is_empty() {
        if clear_token || url_changed {
            String::new()
        } else {
            prev.map(|g| g.auth_token.clone()).unwrap_or_default()
        }
    } else {
        raw_token
    };
    // 仅当网关 URL 未变时保留既有 device_token；URL 变更则强制重新配对。
    let device_token = match prev {
        Some(prev_gw) if prev_gw.gateway_url == gateway_url => prev_gw.device_token.clone(),
        _ => String::new(),
    };
    (auth_token, device_token)
}

fn merge_put_gateways(req: PutOpenClawRequest, existing: &OpenClawSettings) -> OpenClawSettings {
    let enabled = req.enabled;
    let desktop_notifications = req.desktop_notifications;
    let in_app_alerts = req.in_app_alerts;
    let background_connect = req.background_connect;
    let req_default_raw = req.default_gateway;
    let req_default = req_default_raw.trim();

    let (gateways, default_gateway) = match req.gateways {
        Some(items) if !items.is_empty() => {
            let mut next = Vec::with_capacity(items.len());
            for item in items {
                let id = item.id.trim().to_string();
                let prev = existing.gateway(&id);
                let name = match item.name {
                    Some(name) => name.trim().to_string(),
                    None => prev.map(|g| g.name.clone()).unwrap_or_else(|| {
                        if id == LOCAL_GATEWAY_ID {
                            "Local".to_string()
                        } else {
                            String::new()
                        }
                    }),
                };
                let gateway_url = item.gateway_url.trim().to_string();
                let (auth_token, device_token) =
                    resolve_put_tokens(prev, item.auth_token, item.clear_token, &gateway_url);
                next.push(OpenClawGatewayProfile {
                    id,
                    name,
                    enabled: item
                        .enabled
                        .unwrap_or_else(|| prev.is_none_or(|g| g.enabled)),
                    gateway_url,
                    auth_token,
                    device_token,
                    default_agent: item.default_agent.trim().to_string(),
                    allow_empty_token: item
                        .allow_empty_token
                        .unwrap_or_else(|| prev.is_some_and(|g| g.allow_empty_token)),
                });
            }
            let default_gw = if !req_default.is_empty() {
                req_default.to_string()
            } else if next.iter().any(|g| g.id == existing.default_gateway) {
                existing.default_gateway.clone()
            } else {
                next[0].id.clone()
            };
            (next, default_gw)
        }
        _ => {
            // 兼容旧版单机载荷：只更新 `local` 主机项，保留既有远程主机列表。
            let mut next = existing.gateways.clone();
            let local_idx = next.iter().position(|g| g.id == LOCAL_GATEWAY_ID);
            let prev_local = local_idx.and_then(|idx| next.get(idx)).cloned();
            let gateway_url = req.gateway_url;
            let (auth_token, device_token) = resolve_put_tokens(
                prev_local.as_ref(),
                req.auth_token,
                req.clear_token,
                &gateway_url,
            );
            let updated_local = OpenClawGatewayProfile {
                id: LOCAL_GATEWAY_ID.to_string(),
                name: prev_local
                    .as_ref()
                    .map(|g| g.name.clone())
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| "Local".to_string()),
                enabled: prev_local.as_ref().is_none_or(|g| g.enabled),
                gateway_url,
                auth_token,
                device_token,
                default_agent: req.default_agent.trim().to_string(),
                allow_empty_token: req
                    .allow_empty_token
                    .unwrap_or_else(|| prev_local.as_ref().is_some_and(|g| g.allow_empty_token)),
            };
            if let Some(idx) = local_idx {
                next[idx] = updated_local;
            } else {
                next.insert(0, updated_local);
            }
            let default_gw = if !req_default.is_empty() {
                req_default.to_string()
            } else if next.iter().any(|g| g.id == existing.default_gateway) {
                existing.default_gateway.clone()
            } else {
                LOCAL_GATEWAY_ID.to_string()
            };
            (next, default_gw)
        }
    };

    let mut settings = OpenClawSettings {
        enabled,
        default_gateway,
        gateways,
        desktop_notifications,
        in_app_alerts,
        background_connect,
        ..OpenClawSettings::default()
    };
    settings.sync_legacy_from_default();
    settings
}

fn put_openclaw(request: &Request, state: &ServiceState) -> Response {
    let req: PutOpenClawRequest = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    let _io_guard = lock_config_io();
    let path = state.openclaw_path();
    let existing = match load_existing_for_write(&path) {
        Ok(existing) => existing,
        Err(response) => return response,
    };

    let settings = merge_put_gateways(req, &existing);
    if let Err(error) = validate(&settings) {
        return config_error_response(error);
    }
    if let Err(error) = save_openclaw_to(&path, &settings) {
        return config_error_response(error);
    }
    let normalized = settings.normalize();
    let _ = state
        .sender()
        .send(SettingsEvent::OpenClawChanged(Box::new(normalized.clone())));
    let payload = build_state_payload(state, &path, &normalized, None, true);
    Response::json(200, payload.to_string())
}

fn post_detect(state: &ServiceState) -> Response {
    let payload = match detect_local_for_state(state) {
        Some(local) => json!({
            "installed": true,
            "config_path": local.config_path.display().to_string(),
            "gateway_url": local.gateway_url,
            "auth_mode": local.auth_mode,
            "auth_token": local.auth_token,
            "default_agent": local.default_agent,
            "configured_agents": local.configured_agents,
        }),
        None => json!({ "installed": false, "hint": NOT_INSTALLED_HINT }),
    };
    Response::json(200, payload.to_string())
}

async fn post_test(request: &Request, state: &ServiceState) -> Response {
    let payload: TestConnectionRequest = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };

    let req_id = payload.gateway_id.trim();
    let req_url = payload.gateway_url.trim();
    let saved = load_openclaw_from(&state.openclaw_path()).ok();
    let saved_gw = saved.as_ref().and_then(|cfg| {
        if !req_id.is_empty() {
            cfg.gateway(req_id)
        } else {
            cfg.gateways
                .iter()
                .find(|g| g.gateway_url == req_url)
                .or_else(|| {
                    (req_url == DEFAULT_GATEWAY_URL)
                        .then(|| cfg.gateway(LOCAL_GATEWAY_ID))
                        .flatten()
                })
        }
    });

    let effective_url = if req_url.is_empty() {
        saved_gw.map(|g| g.gateway_url.as_str()).unwrap_or("")
    } else {
        req_url
    };

    let (auth_token, device_token, allow_empty_token) = if !payload.auth_token.trim().is_empty() {
        (
            payload.auth_token.trim().to_string(),
            String::new(),
            payload.allow_empty_token.unwrap_or(false),
        )
    } else {
        resolve_empty_test_auth(state, effective_url, saved_gw, payload.allow_empty_token)
    };

    let identity = resolve_device_identity(state);
    let outcome = probe_gateway(
        effective_url,
        &auth_token,
        &device_token,
        allow_empty_token,
        identity.as_ref(),
    )
    .await;

    // 已保存主机在 Test/Re-check 拿到新 device_token 时同步落盘并触发重连。
    if let OpenClawProbeOutcome::Paired {
        issued_device_token: Some(ref issued),
        ..
    } = outcome
        && !issued.trim().is_empty()
        && !req_id.is_empty()
        && saved_gw
            .is_some_and(|g| g.gateway_url == effective_url && g.device_token != issued.trim())
    {
        persist_tested_device_token(state, req_id, effective_url, issued.trim()).await;
    }

    Response::json(200, probe_outcome_to_test_json(&outcome).to_string())
}

fn resolve_empty_test_auth(
    state: &ServiceState,
    effective_url: &str,
    saved_gw: Option<&OpenClawGatewayProfile>,
    allow_empty_override: Option<bool>,
) -> (String, String, bool) {
    let mut auth_token = saved_gw
        .filter(|g| g.gateway_url == effective_url)
        .map(|g| g.auth_token.trim().to_string())
        .unwrap_or_default();
    let device_token = saved_gw
        .filter(|g| g.gateway_url == effective_url)
        .map(|g| g.device_token.trim().to_string())
        .unwrap_or_default();
    let mut allow_empty =
        allow_empty_override.unwrap_or_else(|| saved_gw.is_some_and(|g| g.allow_empty_token));

    // 仅当目标地址为本机回环且未配置已保存令牌时，才允许只读回退 ~/.openclaw/openclaw.json。
    if auth_token.is_empty()
        && device_token.is_empty()
        && is_loopback_gateway_url(effective_url)
        && let Some(local) = detect_local_for_state(state)
        && (effective_url == local.gateway_url || effective_url == DEFAULT_GATEWAY_URL)
    {
        if local.auth_mode.as_deref() == Some("none") {
            allow_empty = true;
        }
        if let Some(tok) = local.auth_token {
            auth_token = tok;
        }
    }

    (auth_token, device_token, allow_empty)
}

async fn persist_tested_device_token(
    state: &ServiceState,
    gateway_id: &str,
    gateway_url: &str,
    issued_device_token: &str,
) {
    let _guard = state.config_write_lock().lock().await;
    let _io_guard = lock_config_io();
    let path = state.openclaw_path();
    let Ok(mut settings) = load_openclaw_from(&path) else {
        return;
    };
    let Some(profile) = settings.gateway_mut(gateway_id) else {
        return;
    };
    if profile.gateway_url != gateway_url || profile.device_token == issued_device_token {
        return;
    }
    profile.device_token = issued_device_token.to_string();
    settings.sync_legacy_from_default();
    if save_openclaw_to(&path, &settings).is_ok() {
        let normalized = settings.normalize();
        let _ = state
            .sender()
            .send(SettingsEvent::OpenClawChanged(Box::new(normalized)));
    }
}

fn probe_outcome_to_test_json(outcome: &OpenClawProbeOutcome) -> Value {
    match outcome {
        OpenClawProbeOutcome::Paired {
            gateway_url,
            server_version,
            device_id,
            issued_device_token: _,
            default_agent,
            agents,
            models_count,
            latency_ms,
        } => json!({
            "ok": true, "status": "paired", "gateway_url": gateway_url,
            "version": server_version, "server_version": server_version, "device_id": device_id,
            "default_agent": default_agent, "agents": agents, "models_count": models_count,
            "latency_ms": latency_ms, "error_kind": null, "error": null, "hint": null, "message": null,
        }),
        OpenClawProbeOutcome::PairingRequired {
            gateway_url,
            device_id,
            request_id,
            approve_command,
            message,
        } => json!({
            "ok": false, "status": "pairing_required", "gateway_url": gateway_url,
            "device_id": device_id, "request_id": request_id, "approve_command": approve_command,
            "default_agent": null, "agents": [], "models_count": 0, "latency_ms": null,
            "message": message, "error_kind": "pairing_required",
            "error": format!("{message} (device {device_id})"),
            "hint": format!("Approve this device on the Gateway host: {approve_command}"),
        }),
        OpenClawProbeOutcome::AuthFailed {
            gateway_url,
            message,
        } => {
            let hint = if is_loopback_gateway_url(gateway_url) {
                "Token mismatch. Click Auto-detect to refresh from ~/.openclaw/openclaw.json."
            } else {
                "Token mismatch. Verify the Gateway Auth Token on the remote host."
            };
            json!({
                "ok": false, "status": "auth_failed", "gateway_url": gateway_url,
                "device_id": null, "request_id": null, "approve_command": null,
                "default_agent": null, "agents": [], "models_count": 0, "latency_ms": null,
                "message": message, "error_kind": "auth_failed", "error": message, "hint": hint,
            })
        }
        OpenClawProbeOutcome::Unreachable {
            gateway_url,
            message,
        } => {
            let hint = if is_loopback_gateway_url(gateway_url) {
                "Make sure the local gateway is running: openclaw gateway start"
            } else {
                "Check host, port, and firewall rules, and make sure the remote gateway is listening on LAN."
            };
            json!({
                "ok": false, "status": "unreachable", "gateway_url": gateway_url,
                "device_id": null, "request_id": null, "approve_command": null,
                "default_agent": null, "agents": [], "models_count": 0, "latency_ms": null,
                "message": message, "error_kind": "gateway_unreachable", "error": message, "hint": hint,
            })
        }
    }
}

async fn post_import_probe(request: &Request, state: &ServiceState) -> Response {
    let req: ImportProbeRequest = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };

    let (gateway_url, display_host) = match normalize_import_gateway_url(&req) {
        Ok(pair) => pair,
        Err(error) => return config_error_response(error),
    };

    let auth_token = req.auth_token.trim().to_string();
    let candidate_name = if req.name.trim().is_empty() {
        display_host
    } else {
        req.name.trim().to_string()
    };
    let candidate = OpenClawGatewayProfile {
        id: "import-probe".to_string(),
        name: candidate_name.clone(),
        enabled: true,
        gateway_url: gateway_url.clone(),
        auth_token: auth_token.clone(),
        device_token: String::new(),
        default_agent: String::new(),
        allow_empty_token: req.allow_empty_token,
    };
    if let Err(error) = validate_gateway_profile(&candidate) {
        return config_error_response(error);
    }

    let identity = resolve_device_identity(state);
    let outcome = probe_gateway(
        &gateway_url,
        &auth_token,
        "",
        req.allow_empty_token,
        identity.as_ref(),
    )
    .await;

    match outcome {
        OpenClawProbeOutcome::Paired {
            gateway_url,
            server_version,
            device_id,
            issued_device_token,
            default_agent,
            agents,
            models_count,
            latency_ms,
        } => {
            let (saved, gateway_id, gateway_name, state_payload) = if req.auto_save {
                match persist_imported_gateway(
                    state,
                    &req,
                    &candidate_name,
                    &gateway_url,
                    auth_token,
                    issued_device_token.as_deref(),
                    default_agent.as_deref(),
                )
                .await
                {
                    Ok((id, name, state_val)) => (true, Some(id), name, Some(state_val)),
                    Err(resp) => return resp,
                }
            } else {
                (false, None, candidate_name, None)
            };

            let mut body = json!({
                "ok": true, "status": "paired", "saved": saved,
                "gateway_id": gateway_id, "gateway_name": gateway_name, "gateway_url": gateway_url,
                "server_version": server_version, "device_id": device_id,
                "default_agent": default_agent, "agents": agents,
                "models_count": models_count, "latency_ms": latency_ms,
            });
            if let Some(state_val) = state_payload
                && let Some(obj) = body.as_object_mut()
            {
                obj.insert("state".to_string(), state_val);
            }
            Response::json(200, body.to_string())
        }
        OpenClawProbeOutcome::PairingRequired {
            gateway_url,
            device_id,
            request_id,
            approve_command,
            message,
        } => Response::json(
            200,
            json!({
                "ok": false, "status": "pairing_required", "saved": false,
                "gateway_url": gateway_url, "device_id": device_id,
                "request_id": request_id, "approve_command": approve_command, "message": message,
            })
            .to_string(),
        ),
        OpenClawProbeOutcome::AuthFailed {
            gateway_url,
            message,
        } => Response::json(
            200,
            json!({
                "ok": false, "status": "auth_failed", "saved": false,
                "gateway_url": gateway_url, "message": message,
            })
            .to_string(),
        ),
        OpenClawProbeOutcome::Unreachable {
            gateway_url,
            message,
        } => Response::json(
            200,
            json!({
                "ok": false, "status": "unreachable", "saved": false,
                "gateway_url": gateway_url, "message": message,
            })
            .to_string(),
        ),
    }
}

async fn persist_imported_gateway(
    state: &ServiceState,
    req: &ImportProbeRequest,
    candidate_name: &str,
    gateway_url: &str,
    auth_token: String,
    issued_device_token: Option<&str>,
    default_agent: Option<&str>,
) -> Result<(String, String, Value), Response> {
    let _guard = state.config_write_lock().lock().await;
    let _io_guard = lock_config_io();
    let path = state.openclaw_path();
    let mut settings = load_existing_for_write(&path)?;
    let issued_dt = issued_device_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let detected_agent = default_agent
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let (gateway_id, gateway_name) = if let Some(idx) = settings
        .gateways
        .iter()
        .position(|g| g.id != LOCAL_GATEWAY_ID && g.gateway_url == gateway_url)
    {
        let profile = &mut settings.gateways[idx];
        profile.enabled = true;
        if !req.name.trim().is_empty() {
            profile.name = req.name.trim().to_string();
        }
        if !auth_token.is_empty() {
            profile.auth_token = auth_token;
        }
        if let Some(dt) = issued_dt {
            profile.device_token = dt;
        }
        if let Some(agent) = detected_agent {
            profile.default_agent = agent;
        }
        profile.allow_empty_token = req.allow_empty_token;
        (profile.id.clone(), profile.name.clone())
    } else {
        let id = allocate_gateway_slug(candidate_name, &settings.gateways);
        settings.gateways.push(OpenClawGatewayProfile {
            id: id.clone(),
            name: candidate_name.to_string(),
            enabled: true,
            gateway_url: gateway_url.to_string(),
            auth_token,
            device_token: issued_dt.unwrap_or_default(),
            default_agent: detected_agent.unwrap_or_default(),
            allow_empty_token: req.allow_empty_token,
        });
        (id, candidate_name.to_string())
    };

    settings.sync_legacy_from_default();
    save_openclaw_to(&path, &settings).map_err(config_error_response)?;
    let normalized = settings.normalize();
    let _ = state
        .sender()
        .send(SettingsEvent::OpenClawChanged(Box::new(normalized.clone())));
    let state_payload = build_state_payload(state, &path, &normalized, None, false);
    Ok((gateway_id, gateway_name, state_payload))
}

fn normalize_import_gateway_url(req: &ImportProbeRequest) -> Result<(String, String), ConfigError> {
    let raw_host = req.host.trim();
    if raw_host.is_empty() {
        return Err(ConfigError::Invalid("host must not be empty".into()));
    }
    if raw_host
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(ConfigError::Invalid(
            "host must not contain whitespace or control characters".into(),
        ));
    }

    let (scheme, rest) = if let Some(rest) = strip_ws_scheme(raw_host) {
        let scheme = if raw_host.len() - rest.len() == 6 {
            "wss"
        } else {
            "ws"
        };
        (scheme.to_string(), rest)
    } else if raw_host.contains("://") {
        return Err(ConfigError::Invalid("scheme must be ws or wss".into()));
    } else {
        let s = req.scheme.trim().to_ascii_lowercase();
        let scheme = match s.as_str() {
            "" => "ws".to_string(),
            "ws" | "wss" => s,
            _ => return Err(ConfigError::Invalid("scheme must be ws or wss".into())),
        };
        (scheme, raw_host)
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host_port.is_empty() {
        return Err(ConfigError::Invalid("host must not be empty".into()));
    }

    let (clean_host, display_host, port) = if let Some(after_bracket) = host_port.strip_prefix('[')
    {
        let Some((ipv6_host, suffix)) = after_bracket.split_once(']') else {
            return Err(ConfigError::Invalid(
                "gateway_url has an unclosed IPv6 host bracket".into(),
            ));
        };
        if ipv6_host.is_empty() {
            return Err(ConfigError::Invalid("host must not be empty".into()));
        }
        let port = if suffix.is_empty() {
            req.port
        } else if let Some(raw_port) = suffix.strip_prefix(':') {
            parse_import_port(raw_port)?
        } else {
            return Err(ConfigError::Invalid(
                "gateway_url has an invalid host".into(),
            ));
        };
        (format!("[{ipv6_host}]"), ipv6_host.to_string(), port)
    } else if host_port.parse::<std::net::Ipv6Addr>().is_ok() {
        (format!("[{host_port}]"), host_port.to_string(), req.port)
    } else if let Some((host, raw_port)) = host_port.split_once(':') {
        if host.is_empty() {
            return Err(ConfigError::Invalid("host must not be empty".into()));
        }
        (
            host.to_string(),
            host.to_string(),
            parse_import_port(raw_port)?,
        )
    } else {
        (host_port.to_string(), host_port.to_string(), req.port)
    };

    if port == 0 {
        return Err(ConfigError::Invalid(
            "port must be between 1 and 65535".into(),
        ));
    }
    Ok((format!("{scheme}://{clean_host}:{port}"), display_host))
}

fn parse_import_port(raw: &str) -> Result<u16, ConfigError> {
    let port = raw
        .parse::<u16>()
        .map_err(|_| ConfigError::Invalid("gateway_url has an invalid port".into()))?;
    if port == 0 {
        return Err(ConfigError::Invalid(
            "port must be between 1 and 65535".into(),
        ));
    }
    Ok(port)
}

fn allocate_gateway_slug(seed: &str, existing: &[OpenClawGatewayProfile]) -> String {
    let mut base = String::new();
    let mut last_dash = false;
    for ch in seed.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            base.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if ch == '_' {
            base.push('_');
            last_dash = false;
        } else if !last_dash && !base.is_empty() {
            base.push('-');
            last_dash = true;
        }
    }
    while base.ends_with('-') || base.ends_with('_') {
        base.pop();
    }
    if base.is_empty() || base == LOCAL_GATEWAY_ID {
        base = "remote".to_string();
    }
    if !existing.iter().any(|g| g.id == base) && is_valid_gateway_id(&base) {
        return base;
    }
    for suffix in 2..10_000 {
        let candidate = format!("{base}-{suffix}");
        if !existing.iter().any(|g| g.id == candidate) && is_valid_gateway_id(&candidate) {
            return candidate;
        }
    }
    format!("{base}-host")
}

#[cfg(test)]
mod tests;

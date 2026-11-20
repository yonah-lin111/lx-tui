//! OpenClaw Gateway 设置页 API：配置读写、只读本机探测与短连接测试。

use serde::Deserialize;
use serde_json::{Value, json};

use super::handlers::{Request, Response};
use super::{ServiceState, SettingsEvent};
use crate::config::ConfigError;
use crate::config::openclaw::{
    LocalOpenClawDetection, OpenClawSettings, detect_local_openclaw, detect_local_openclaw_from,
    load_openclaw_from, save_openclaw_to, validate,
};

const NOT_INSTALLED_HINT: &str = "Local ~/.openclaw/openclaw.json was not found. Install OpenClaw and run `openclaw onboard` first.";

#[derive(Deserialize)]
struct TestConnectionRequest {
    #[serde(default)]
    gateway_url: String,
    #[serde(default)]
    auth_token: String,
}

/// `/api/openclaw` 入口。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/openclaw") => get_openclaw(state),
        ("PUT", "/api/openclaw") => {
            let _guard = state.config_write_lock().lock().await;
            put_openclaw(request, state)
        }
        ("POST", "/api/openclaw/detect") => post_detect(state),
        ("POST", "/api/openclaw/test") => post_test(request).await,
        _ => Response::error(404, "not found"),
    }
}

fn detect_local_for_state(state: &ServiceState) -> Option<LocalOpenClawDetection> {
    if let Some(root) = state.user_root() {
        return detect_local_openclaw_from(&root.join(".openclaw").join("openclaw.json"));
    }
    detect_local_openclaw()
}

fn redacted_detection(detected: Option<LocalOpenClawDetection>) -> Value {
    match detected {
        Some(local) => json!({
            "installed": local.installed,
            "config_path": local.config_path.display().to_string(),
            "gateway_url": local.gateway_url,
            "auth_mode": local.auth_mode,
            "has_token": local.auth_token.as_deref().is_some_and(|token| !token.is_empty()),
            "default_agent": local.default_agent,
            "configured_agents": local.configured_agents,
        }),
        None => json!({
            "installed": false,
            "config_path": null,
            "gateway_url": null,
            "auth_mode": null,
            "has_token": false,
            "default_agent": null,
            "configured_agents": [],
        }),
    }
}

fn config_error_response(error: ConfigError) -> Response {
    match error {
        ConfigError::Invalid(_) => Response::error(400, &error.to_string()),
        ConfigError::Io(_) | ConfigError::HomeMissing => Response::error(500, &error.to_string()),
    }
}

fn build_state_payload(
    state: &ServiceState,
    path: &std::path::Path,
    settings: &OpenClawSettings,
    warning: Option<&str>,
    include_ok: bool,
) -> Value {
    let config = serde_json::to_value(settings).unwrap_or_else(|_| json!({}));
    let detected = redacted_detection(detect_local_for_state(state));
    let runtime_status = state
        .openclaw_status()
        .and_then(|summary| serde_json::to_value(summary).ok())
        .unwrap_or(Value::Null);
    let mut payload = json!({
        "config": config,
        "detected": detected,
        "runtime_status": runtime_status,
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

fn put_openclaw(request: &Request, state: &ServiceState) -> Response {
    let settings: OpenClawSettings = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    if let Err(error) = validate(&settings) {
        return config_error_response(error);
    }
    let path = state.openclaw_path();
    if let Err(error) = save_openclaw_to(&path, &settings) {
        return config_error_response(error);
    }
    let _ = state
        .sender()
        .send(SettingsEvent::OpenClawChanged(Box::new(settings.clone())));
    let payload = build_state_payload(state, &path, &settings, None, true);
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
        None => json!({
            "installed": false,
            "hint": NOT_INSTALLED_HINT,
        }),
    };
    Response::json(200, payload.to_string())
}

async fn post_test(request: &Request) -> Response {
    let payload: TestConnectionRequest = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    let result =
        crate::openclaw::probe::test_connection(&payload.gateway_url, &payload.auth_token).await;
    let body = serde_json::to_string(&result)
        .unwrap_or_else(|error| json!({ "ok": false, "error": error.to_string() }).to_string());
    Response::json(200, body)
}

#[cfg(test)]
mod tests;

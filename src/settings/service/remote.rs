//! 远程 SSH 主机设置 API：`GET /api/remote`（严格脱敏）与 `PUT /api/remote`（0600 原子落盘并广播热更新）。

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;
use crate::config::remote::{
    DEFAULT_SSH_PORT, RemoteAuthType, RemoteHostConfig, RemoteOs, RemoteSettings,
    is_valid_remote_id, load_remote_or_default, parse_remote_ip, remote_config_io_lock,
    save_remote_to, validate_remote_settings,
};

use super::handlers::{Request, Response};
use super::{ServiceState, SettingsEvent};

#[derive(Deserialize)]
struct PutRemoteHostRequest {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    os: Option<String>,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    auth_type: Option<String>,
    #[serde(default)]
    password: String,
    #[serde(default)]
    private_key_path: String,
    #[serde(default)]
    passphrase: String,
    #[serde(default)]
    clear_passphrase: bool,
    #[serde(default)]
    reset_host_key: bool,
}

#[derive(Deserialize)]
struct PutRemoteRequest {
    hosts: Vec<PutRemoteHostRequest>,
}

/// 返回给前端的脱敏主机视图：严禁包含明文密码或私钥口令。
#[derive(Debug, Serialize)]
struct RedactedRemoteHostView {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    os: Option<RemoteOs>,
    ip: String,
    port: u16,
    username: String,
    auth_type: RemoteAuthType,
    has_password: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    private_key_path: String,
    has_passphrase: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_key_fingerprint: Option<String>,
}

#[derive(Debug, Serialize)]
struct RemoteStatePayload {
    hosts: Vec<RedactedRemoteHostView>,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

/// 分派 `/api/remote` 请求。
pub(super) async fn route(request: &Request, state: &Arc<ServiceState>) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/remote") => get_remote(state),
        ("PUT", "/api/remote") => {
            let _guard = state.config_write_lock().lock().await;
            put_remote(request, state)
        }
        _ => Response::error(404, "not found"),
    }
}

fn get_remote(state: &ServiceState) -> Response {
    let path = state.remote_path();
    let (settings, warning) = match load_remote_or_default(&path) {
        Ok(settings) => (settings, None),
        Err(error) => (
            RemoteSettings::default(),
            Some(format!("failed to load remote.json: {error}")),
        ),
    };
    build_payload_response(&path, &settings, warning)
}

fn put_remote(request: &Request, state: &ServiceState) -> Response {
    let parsed: PutRemoteRequest = match serde_json::from_str(&request.body) {
        Ok(req) => req,
        Err(error) => return Response::error(400, &format!("invalid json: {error}")),
    };
    let path = state.remote_path();
    let _io_guard = remote_config_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let existing = match load_remote_or_default(&path) {
        Ok(settings) => settings,
        Err(ConfigError::Invalid(_)) => RemoteSettings::default(),
        Err(error) => return config_error_response(&error),
    };

    let next = match merge_put_hosts(&existing, parsed.hosts) {
        Ok(settings) => settings,
        Err(message) => return Response::error(400, &message),
    };
    if let Err(error) = validate_remote_settings(&next) {
        return config_error_response(&error);
    }
    if let Err(error) = save_remote_to(&path, &next) {
        return config_error_response(&error);
    }
    let _ = state
        .sender()
        .send(SettingsEvent::RemoteChanged(Box::new(next.clone())));
    build_payload_response(&path, &next, None)
}

fn merge_put_hosts(
    existing: &RemoteSettings,
    submitted: Vec<PutRemoteHostRequest>,
) -> Result<RemoteSettings, String> {
    let existing_by_id: HashMap<&str, &RemoteHostConfig> = existing
        .hosts
        .iter()
        .map(|host| (host.id.as_str(), host))
        .collect();
    let mut used_ids: HashSet<String> = existing
        .hosts
        .iter()
        .map(|host| host.id.clone())
        .chain(submitted.iter().filter_map(|item| {
            let trimmed = item.id.trim();
            (!trimmed.is_empty() && is_valid_remote_id(trimmed)).then(|| trimmed.to_string())
        }))
        .collect();
    let mut next_seq: usize = 1;
    let mut hosts = Vec::with_capacity(submitted.len());

    for (idx, item) in submitted.into_iter().enumerate() {
        let label = format!("host #{}", idx + 1);
        let raw_id = item.id.trim();
        let is_new = raw_id.is_empty();
        let id = if is_new {
            allocate_host_id(&mut used_ids, &mut next_seq)
        } else {
            raw_id.to_string()
        };
        let name = item.name.trim().to_string();
        let os = match item.os.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(value) => match RemoteOs::parse(value) {
                Some(parsed) => Some(parsed),
                None => return Err(format!("{label}: unsupported os {value:?}")),
            },
        };
        let ip = item.ip.trim().to_string();
        let new_addr = parse_remote_ip(&ip).map_err(|reason| format!("{label}: {reason}"))?;
        let username = item.username.trim().to_string();
        let auth_type = match item
            .auth_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => RemoteAuthType::Password,
            Some(value) => match RemoteAuthType::parse(value) {
                Some(parsed) => parsed,
                None => return Err(format!("{label}: unsupported auth_type {value:?}")),
            },
        };

        let existing_host = if is_new {
            None
        } else {
            existing_by_id.get(id.as_str()).copied()
        };
        let same_addr = existing_host.is_some_and(|prev| prev.parsed_addr().ok() == Some(new_addr));
        let host_key_fingerprint = match existing_host {
            Some(prev) if same_addr && !item.reset_host_key => prev.host_key_fingerprint.clone(),
            _ => None,
        };

        let (password, private_key_path, passphrase) = match auth_type {
            RemoteAuthType::Password => {
                let pw = if !item.password.is_empty() {
                    item.password
                } else if let Some(prev) = existing_host {
                    if !same_addr {
                        // 修改目标 IP/端口时严禁继承旧密码。
                        return Err(format!("{label}: password is required when changing IP"));
                    }
                    if prev.auth_type == RemoteAuthType::Password && !prev.password.is_empty() {
                        prev.password.clone()
                    } else {
                        return Err(format!("{label}: password is required"));
                    }
                } else {
                    return Err(format!("{label}: password is required"));
                };
                // 严格互斥：密码模式清空私钥路径与口令。
                (pw, String::new(), String::new())
            }
            RemoteAuthType::Publickey => {
                let key_path = item.private_key_path.trim().to_string();
                let pass = if !item.passphrase.is_empty() {
                    item.passphrase
                } else if item.clear_passphrase {
                    String::new()
                } else if let Some(prev) = existing_host
                    && same_addr
                    && prev.auth_type == RemoteAuthType::Publickey
                {
                    prev.passphrase.clone()
                } else {
                    // 新增主机、切换认证方式或修改 IP/端口时严禁继承旧口令。
                    String::new()
                };
                // 严格互斥：公钥模式清空密码。
                (String::new(), key_path, pass)
            }
        };

        hosts.push(RemoteHostConfig {
            id,
            name,
            os,
            ip,
            username,
            auth_type,
            password,
            private_key_path,
            passphrase,
            host_key_fingerprint,
        });
    }

    let mut next = RemoteSettings { hosts };
    next.normalize();
    Ok(next)
}

fn allocate_host_id(used: &mut HashSet<String>, next_seq: &mut usize) -> String {
    loop {
        let candidate = format!("remote-{}", *next_seq);
        *next_seq = next_seq.saturating_add(1);
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
}

fn build_payload_response(
    path: &Path,
    settings: &RemoteSettings,
    warning: Option<String>,
) -> Response {
    let hosts = settings
        .hosts
        .iter()
        .map(|host| RedactedRemoteHostView {
            id: host.id.clone(),
            name: host.name.clone(),
            os: host.os,
            ip: host.ip.clone(),
            port: host
                .parsed_addr()
                .map(|addr| addr.port)
                .unwrap_or(DEFAULT_SSH_PORT),
            username: host.username.clone(),
            auth_type: host.auth_type,
            has_password: !host.password.is_empty(),
            private_key_path: host.private_key_path.clone(),
            has_passphrase: !host.passphrase.is_empty(),
            host_key_fingerprint: host.host_key_fingerprint.clone(),
        })
        .collect();
    let payload = RemoteStatePayload {
        hosts,
        path: path.display().to_string(),
        warning,
    };
    match serde_json::to_string(&payload) {
        Ok(json) => Response::json(200, json),
        Err(error) => Response::error(500, &format!("serialize failed: {error}")),
    }
}

fn config_error_response(error: &ConfigError) -> Response {
    match error {
        ConfigError::Invalid(message) => Response::error(400, message),
        ConfigError::Io(_) | ConfigError::HomeMissing => Response::error(500, &error.to_string()),
    }
}

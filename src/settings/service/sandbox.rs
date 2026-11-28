//! Sandbox 设置 API：全局模式、网络、提权开关与额外可写根。

use std::path::PathBuf;

use serde_json::json;

use super::handlers::{Request, Response};
use super::{ServiceState, SettingsEvent};
use crate::config::sandbox::{
    SandboxConfigError, SandboxSettings, load_sandbox, sandbox_config_path, save_sandbox,
};

/// `/api/sandbox` 入口。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/sandbox") => get_sandbox(state),
        ("PUT", "/api/sandbox") => {
            let _guard = state.config_write_lock().lock().await;
            put_sandbox(request, state)
        }
        ("POST", "/api/sandbox/open-rules") => open_rules(state).await,
        _ => Response::error(404, "not found"),
    }
}

fn sandbox_path(state: &ServiceState) -> Result<PathBuf, String> {
    // 与 settings.json / ai.json 同一数据根；用户目录不可用时退回数据根约定。
    if let Some(root) = state.user_root() {
        return Ok(root.join("config").join("sandbox.json"));
    }
    sandbox_config_path().map_err(|error| error.to_string())
}

fn rules_dir_for(state: &ServiceState) -> Result<PathBuf, String> {
    if let Some(root) = state.user_root() {
        return Ok(root.join(crate::chat::exec_policy::RULES_DIR_NAME));
    }
    crate::chat::exec_policy::rules_dir().map_err(|error| error.to_string())
}

fn sandbox_error_response(error: SandboxConfigError) -> Response {
    match error {
        SandboxConfigError::Invalid(_) => Response::error(422, &error.to_string()),
        SandboxConfigError::Io(_) | SandboxConfigError::HomeMissing => {
            Response::error(500, &error.to_string())
        }
    }
}

/// Sandbox 配置与规则目录只读快照（供 `get_sandbox` 与 `/api/home` 共用）。
pub(super) struct SandboxSnapshot {
    pub settings: SandboxSettings,
    pub warning: Option<String>,
    pub rules: crate::chat::exec_policy::RulesStatus,
}

pub(super) fn snapshot(state: &ServiceState) -> Result<SandboxSnapshot, String> {
    let path = sandbox_path(state)?;
    let (settings, warning) = match load_sandbox(&path) {
        Ok(Some(settings)) => (settings, None),
        Ok(None) => (SandboxSettings::default(), None),
        Err(error @ SandboxConfigError::Invalid(_)) => {
            let detail = error.to_string();
            tracing::warn!(
                error = %detail,
                path = %path.display(),
                "invalid sandbox config; falling back to defaults"
            );
            (SandboxSettings::default(), Some(detail))
        }
        Err(error @ (SandboxConfigError::Io(_) | SandboxConfigError::HomeMissing)) => {
            return Err(error.to_string());
        }
    };
    let rules = match rules_dir_for(state) {
        Ok(dir) => crate::chat::exec_policy::rules_status_for_dir(&dir),
        Err(error) => crate::chat::exec_policy::RulesStatus {
            errors: vec![error],
            ..crate::chat::exec_policy::RulesStatus::default()
        },
    };
    Ok(SandboxSnapshot {
        settings,
        warning,
        rules,
    })
}

fn get_sandbox(state: &ServiceState) -> Response {
    let snap = match snapshot(state) {
        Ok(snap) => snap,
        Err(error) => return Response::error(500, &error),
    };
    Response::json(
        200,
        body(
            state,
            &snap.settings,
            snap.warning.as_deref(),
            Some(&snap.rules),
        ),
    )
}

fn put_sandbox(request: &Request, state: &ServiceState) -> Response {
    let path = match sandbox_path(state) {
        Ok(path) => path,
        Err(error) => return Response::error(500, &error),
    };
    let parsed: SandboxSettings = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(422, &format!("malformed json: {error}")),
    };
    let normalized = match parsed.normalized() {
        Ok(normalized) => normalized,
        Err(error) => return sandbox_error_response(error),
    };
    if let Err(error) = normalized.validate() {
        return sandbox_error_response(error);
    }
    if let Err(error) = save_sandbox(&path, &normalized) {
        return sandbox_error_response(error);
    }
    let _ = state
        .sender()
        .send(SettingsEvent::SandboxChanged(Box::new(normalized.clone())));
    Response::json(200, body(state, &normalized, None, None))
}

fn body(
    state: &ServiceState,
    settings: &SandboxSettings,
    warning: Option<&str>,
    rules: Option<&crate::chat::exec_policy::RulesStatus>,
) -> String {
    let support = crate::platform::sandbox::support();
    let config = serde_json::to_value(settings).unwrap_or_else(|_| json!({}));
    let scanned_rules;
    let rules = match rules {
        Some(rules) => rules,
        None => {
            scanned_rules = match rules_dir_for(state) {
                Ok(dir) => crate::chat::exec_policy::rules_status_for_dir(&dir),
                Err(error) => crate::chat::exec_policy::RulesStatus {
                    errors: vec![error],
                    ..crate::chat::exec_policy::RulesStatus::default()
                },
            };
            &scanned_rules
        }
    };
    let mut payload = json!({
        "config": config,
        "effective_default": settings.mode.as_str(),
        "capabilities": {
            "platform": std::env::consts::OS,
            "process_sandbox": support.as_str(),
            "reason": match support {
                crate::platform::sandbox::SandboxSupport::Unavailable => {
                    "install the platform sandbox backend or switch to danger-full-access"
                }
                crate::platform::sandbox::SandboxSupport::FileToolsOnly => {
                    "filesystem gate only; process sandbox is disabled in this mode"
                }
                crate::platform::sandbox::SandboxSupport::RestrictedToken => {
                    "filesystem and process-tree isolation via restricted token; network blocking is best-effort proxy-based (non-kernel); deny-read rules unsupported"
                }
                _ => "",
            },
        },
        "path": path_display(state),
        "rules": {
            "directory": rules.directory,
            "total_files": rules.total_files,
            "loaded_files": rules.loaded_files,
            "errors": rules.errors,
        },
    });
    if let Some(warning) = warning
        && let Some(object) = payload.as_object_mut()
    {
        object.insert("warning".to_string(), json!(warning));
    }
    payload.to_string()
}

/// `POST /api/sandbox/open-rules`：在系统文件管理器中打开规则目录。
async fn open_rules(state: &ServiceState) -> Response {
    let dir = match rules_dir_for(state) {
        Ok(dir) => dir,
        Err(error) => return Response::error(500, &error),
    };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        return Response::error(500, &error.to_string());
    }
    let _ = crate::platform::restrict_dir_permissions(&dir);
    match tokio::task::spawn_blocking(move || crate::platform::open_dir_in_file_manager(&dir)).await
    {
        Ok(Ok(())) => Response::json(200, "{\"ok\":true}"),
        Ok(Err(error)) => Response::error(500, &error.to_string()),
        Err(error) => Response::error(500, &error.to_string()),
    }
}

fn path_display(state: &ServiceState) -> String {
    sandbox_path(state)
        .map(|path| path.display().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;

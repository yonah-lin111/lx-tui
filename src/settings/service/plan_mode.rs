//! Plan 模式工具与 MCP 开放策略设置 API（`GET /api/plan-mode`、`PUT /api/plan-mode`）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

use crate::chat::tools::is_mcp_tool_read_only;
use crate::config::ConfigError;
use crate::config::plan_mode::{
    INSPECT_PROGRAMS_CATALOG, PLAN_CONFIGURABLE_BUILTIN_TOOLS, PLAN_LOCKED_FORBIDDEN_TOOLS,
    PLAN_REQUIRED_BUILTIN_TOOLS, PlanModeConfig, load_plan_mode_or_default,
    plan_mode_config_io_lock, save_plan_mode_to,
};

use super::{Request, Response, ServiceState, SettingsEvent};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigurableToolView {
    name: &'static str,
    default_enabled: bool,
    description: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LockedToolView {
    name: &'static str,
    reason: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlanMcpToolView {
    raw_name: String,
    qualified: String,
    default_allowed: bool,
    read_only_hint: bool,
    destructive_hint: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlanMcpServerView {
    name: String,
    enabled: bool,
    tools: Vec<PlanMcpToolView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlanModeCatalogView {
    required_builtin: Vec<&'static str>,
    configurable_builtin: Vec<ConfigurableToolView>,
    locked_forbidden: Vec<LockedToolView>,
    inspect_programs: Vec<&'static str>,
    mcp_servers: Vec<PlanMcpServerView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlanModePayload<'a> {
    config: &'a PlanModeConfig,
    catalog: PlanModeCatalogView,
    warning: Option<&'a str>,
}

/// `/api/plan-mode` 路由分派（token 与同源写校验已由上层 `handlers::route` 完成）。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/plan-mode") => get_plan_mode(state),
        ("PUT", "/api/plan-mode") => {
            let _guard = state.config_write_lock().lock().await;
            put_plan_mode(request, state)
        }
        _ => Response::error(404, "not found"),
    }
}

fn collect_mcp_servers(state: &ServiceState) -> Vec<PlanMcpServerView> {
    let root = state.user_root().or_else(|| {
        crate::config::plan_mode::plan_mode_config_path()
            .ok()
            .and_then(|p| p.parent().and_then(|c| c.parent()).map(Path::to_path_buf))
    });
    let mut server_enabled: BTreeMap<String, bool> = BTreeMap::new();
    let mut server_tools: BTreeMap<String, BTreeMap<String, PlanMcpToolView>> = BTreeMap::new();

    if let Some(root_dir) = root.as_deref() {
        let user_path = root_dir.join("config").join("mcp.json");
        if let Ok(Some(user_mcp)) = crate::config::mcp::load_mcp(&user_path) {
            for (name, cfg) in user_mcp.mcp.servers {
                server_enabled.insert(name, cfg.enabled);
            }
        }
        for proj in state.projects() {
            if !proj.trusted {
                continue;
            }
            if let Some(scope) = crate::platform::path_text::scope_dir_name(&proj.root) {
                let proj_path = root_dir
                    .join("config")
                    .join("mcp")
                    .join("projects")
                    .join(format!("{scope}.json"));
                if let Ok(Some(proj_mcp)) = crate::config::mcp::load_mcp(&proj_path)
                    && proj_mcp.project_root.as_deref() == Some(proj.root.as_path())
                {
                    for (name, cfg) in proj_mcp.mcp.servers {
                        server_enabled.insert(name, cfg.enabled);
                    }
                }
            }
        }
    }

    // 仅从已信任项目的运行态快照发现 MCP 工具，防止未信任仓库泄露 MCP 列表。
    let manager = crate::mcp::global_manager();
    let mut seen_roots: BTreeSet<std::path::PathBuf> = BTreeSet::new();
    for proj in state.projects() {
        if !proj.trusted || !seen_roots.insert(proj.root.clone()) {
            continue;
        }
        let mut snap = manager.cached_snapshot(&proj.root);
        if snap.tools().is_empty() && snap.servers().is_empty() {
            let repo_root = crate::config::hooks::resolve_repo_root(&proj.root);
            if repo_root != proj.root {
                snap = manager.cached_snapshot(&repo_root);
            }
        }
        for srv in snap.servers() {
            server_enabled.entry(srv.name.clone()).or_insert(true);
        }
        for tool in snap.tools() {
            server_enabled.entry(tool.server.clone()).or_insert(true);
            server_tools
                .entry(tool.server.clone())
                .or_default()
                .entry(tool.raw_name.clone())
                .or_insert_with(|| PlanMcpToolView {
                    raw_name: tool.raw_name.clone(),
                    qualified: tool.qualified.clone(),
                    default_allowed: is_mcp_tool_read_only(tool),
                    read_only_hint: tool.read_only_hint,
                    destructive_hint: tool.destructive_hint,
                });
        }
    }

    server_enabled
        .into_iter()
        .map(|(name, enabled)| {
            let tools = server_tools
                .remove(&name)
                .map(|m| m.into_values().collect())
                .unwrap_or_default();
            PlanMcpServerView {
                name,
                enabled,
                tools,
            }
        })
        .collect()
}

fn build_catalog(state: &ServiceState) -> PlanModeCatalogView {
    PlanModeCatalogView {
        required_builtin: PLAN_REQUIRED_BUILTIN_TOOLS.to_vec(),
        configurable_builtin: PLAN_CONFIGURABLE_BUILTIN_TOOLS
            .iter()
            .map(
                |&(name, default_enabled, description)| ConfigurableToolView {
                    name,
                    default_enabled,
                    description,
                },
            )
            .collect(),
        locked_forbidden: PLAN_LOCKED_FORBIDDEN_TOOLS
            .iter()
            .map(|&(name, reason)| LockedToolView { name, reason })
            .collect(),
        inspect_programs: INSPECT_PROGRAMS_CATALOG
            .iter()
            .map(|&(name, _)| name)
            .collect(),
        mcp_servers: collect_mcp_servers(state),
    }
}

fn payload_json(
    state: &ServiceState,
    cfg: &PlanModeConfig,
    warning: Option<&str>,
) -> Result<String, String> {
    serde_json::to_string(&PlanModePayload {
        config: cfg,
        catalog: build_catalog(state),
        warning,
    })
    .map_err(|error| format!("serialize failed: {error}"))
}

fn get_plan_mode(state: &ServiceState) -> Response {
    let path = state.plan_mode_path();
    let (cfg, warning) = match load_plan_mode_or_default(&path) {
        Ok(cfg) => (cfg, None),
        Err(error) => (PlanModeConfig::default(), Some(error.to_string())),
    };
    match payload_json(state, &cfg, warning.as_deref()) {
        Ok(body) => Response::json(200, body),
        Err(error) => Response::error(500, &error),
    }
}

fn config_error_response(error: &ConfigError) -> Response {
    let status = match error {
        ConfigError::Invalid(_) => 400,
        ConfigError::Io(_) | ConfigError::HomeMissing => 500,
    };
    Response::error(status, &error.to_string())
}

fn put_plan_mode(request: &Request, state: &ServiceState) -> Response {
    let mut next: PlanModeConfig = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    next.normalize();
    if let Err(error) = next.validate() {
        return config_error_response(&error);
    }
    let path = state.plan_mode_path();
    let save_res = {
        let _io_guard = plan_mode_config_io_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        save_plan_mode_to(&path, &next)
    };
    if let Err(error) = save_res {
        return config_error_response(&error);
    }
    let _ = state
        .sender()
        .send(SettingsEvent::PlanModeConfigChanged(Box::new(next.clone())));
    match payload_json(state, &next, None) {
        Ok(body) => Response::json(200, body),
        Err(error) => Response::error(500, &error),
    }
}

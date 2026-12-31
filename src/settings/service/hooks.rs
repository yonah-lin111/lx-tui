//! Runtime Hooks 设置 API：三层发现视图、用户/项目本机保存、启停切换、信任审批与实时校验。
//!
//! 安全边界：
//! - 写项目本机 Hook（`PUT /api/hooks/project`）前必须验证项目处于 trusted 状态（未信任返回 403）；
//! - 仓库 `<repo>/.lx/hooks.json` **严格只读**，服务端不提供任何写仓库文件的接口；
//! - 全部写操作先经过 `validate_hooks_file`，随后原子写盘并通知事件循环热重载。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::handlers::{Request, Response};
use super::{ProjectView, ServiceState, SettingsEvent};
use crate::config::hooks::{
    HookDiscoveryPaths, HooksFile, discover_hooks_from_paths, load_hooks_file, load_hooks_state,
    parse_hooks_file, repo_hooks_path, resolve_repo_root, save_hooks_file, save_hooks_state,
    validate_hooks_file,
};

/// `/api/hooks` 路由入口。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/hooks") => get_hooks(request, state),
        ("PUT", "/api/hooks/user") => {
            let _guard = state.config_write_lock().lock().await;
            put_user_hooks(request, state)
        }
        ("PUT", "/api/hooks/project") => {
            let _guard = state.config_write_lock().lock().await;
            put_project_hooks(request, state)
        }
        ("POST", "/api/hooks/toggle") => {
            let _guard = state.config_write_lock().lock().await;
            post_toggle(request, state)
        }
        ("POST", "/api/hooks/trust") => {
            let _guard = state.config_write_lock().lock().await;
            post_trust(request, state)
        }
        ("POST", "/api/hooks/validate") => post_validate(request),
        ("PUT", path) | ("POST", path) | ("DELETE", path)
            if path.starts_with("/api/hooks/repo") =>
        {
            Response::error(405, "repository hooks are read-only from Web Settings")
        }
        _ => Response::error(404, "not found"),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RepoHooksView {
    path: PathBuf,
    file: Option<HooksFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parse_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectOptionView {
    scope: String,
    root: PathBuf,
    name: String,
    trusted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookToolOptionView {
    name: String,
    category: &'static str,
    aliases: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookMcpToolOptionView {
    name: String,
    server: String,
    tool: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AvailableHookToolsView {
    builtin: Vec<HookToolOptionView>,
    mcp_servers: Vec<String>,
    mcp_tools: Vec<HookMcpToolOptionView>,
}

fn tool_category(name: &str) -> &'static str {
    match name {
        "read" | "search" | "edit" | "write" => "files",
        "exec_command" | "write_stdin" => "shell",
        "change_directory" | "ask" | "curr_time" => "workspace",
        _ if crate::chat::plan::is_todo_tool_name(name) => "workspace",
        "web_search" => "web",
        "hybrid_agent" => "hybrid",
        _ if crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&name) => "subagent",
        _ => "other",
    }
}

fn builtin_hook_tool_options() -> Vec<HookToolOptionView> {
    crate::chat::tools::available_tools()
        .iter()
        .map(|spec| {
            let mut candidates = crate::chat::hooks::matcher::tool_matcher_candidates(spec.name);
            let aliases = if candidates.len() > 1 {
                candidates.split_off(1)
            } else {
                Vec::new()
            };
            HookToolOptionView {
                name: spec.name.to_string(),
                category: tool_category(spec.name),
                aliases,
            }
        })
        .collect()
}

fn user_mcp_path_in(root: &Path) -> PathBuf {
    root.join("config").join("mcp.json")
}

fn project_mcp_path_in(root: &Path, project_root: &Path) -> Option<PathBuf> {
    let scope = crate::platform::path_text::scope_dir_name(project_root)?;
    Some(
        root.join("config")
            .join("mcp")
            .join("projects")
            .join(format!("{scope}.json")),
    )
}

fn available_hook_tools(root: &Path, selected: Option<&ProjectView>) -> AvailableHookToolsView {
    let user_mcp = crate::config::mcp::load_mcp(&user_mcp_path_in(root))
        .ok()
        .flatten();
    let (project_mcp, trusted, project_root) = match selected {
        Some(proj) => {
            let cfg = if proj.trusted {
                project_mcp_path_in(root, &proj.root)
                    .and_then(|path| crate::config::mcp::load_mcp(&path).ok().flatten())
            } else {
                None
            };
            (cfg, proj.trusted, Some(proj.root.as_path()))
        }
        None => (None, false, None),
    };
    let effective = crate::config::mcp::effective_servers(
        user_mcp.as_ref(),
        project_mcp.as_ref(),
        trusted,
        project_root,
    );
    let mut disabled_servers = std::collections::BTreeSet::new();
    let mut mcp_servers_set = std::collections::BTreeSet::new();
    for server in effective {
        if server.config.enabled {
            mcp_servers_set.insert(server.name);
        } else {
            disabled_servers.insert(server.name);
        }
    }

    let mut mcp_tools_map = std::collections::BTreeMap::new();
    // 仅在项目处于 trusted 状态时读取项目级缓存快照，防止未信任仓库的 MCP server/工具泄露。
    if let Some(proj) = selected.filter(|proj| proj.trusted) {
        let manager = crate::mcp::global_manager();
        let mut snapshot = manager.cached_snapshot(&proj.root);
        if snapshot.tools().is_empty() && snapshot.servers().is_empty() {
            let repo_root = resolve_repo_root(&proj.root);
            if repo_root != proj.root {
                snapshot = manager.cached_snapshot(&repo_root);
            }
        }
        for srv in snapshot.servers() {
            if !disabled_servers.contains(&srv.name) {
                mcp_servers_set.insert(srv.name.clone());
            }
        }
        for tool in snapshot.tools() {
            if !disabled_servers.contains(&tool.server) {
                mcp_servers_set.insert(tool.server.clone());
                mcp_tools_map
                    .entry(tool.qualified.clone())
                    .or_insert_with(|| HookMcpToolOptionView {
                        name: tool.qualified.clone(),
                        server: tool.server.clone(),
                        tool: tool.raw_name.clone(),
                    });
            }
        }
    }

    let mut mcp_tools: Vec<HookMcpToolOptionView> = mcp_tools_map.into_values().collect();
    mcp_tools.sort_by(|a, b| a.server.cmp(&b.server).then_with(|| a.name.cmp(&b.name)));

    AvailableHookToolsView {
        builtin: builtin_hook_tool_options(),
        mcp_servers: mcp_servers_set.into_iter().collect(),
        mcp_tools,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToggleBody {
    key: String,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct TrustBody {
    key: String,
    #[serde(default, alias = "trustedHash")]
    trusted_hash: Option<String>,
}

fn data_root(state: &ServiceState) -> Result<PathBuf, Response> {
    state
        .user_root()
        .or_else(|| crate::config::user_data_root().ok())
        .ok_or_else(|| Response::error(500, "home directory unavailable"))
}

fn user_hooks_path_in(root: &Path) -> PathBuf {
    root.join("config").join("hooks.json")
}

fn hooks_state_path_in(root: &Path) -> PathBuf {
    root.join("config").join("hooks_state.json")
}

fn project_local_hooks_path_in(root: &Path, repo_root: &Path) -> Option<PathBuf> {
    let scope = crate::platform::path_text::scope_dir_name(repo_root)?;
    Some(
        root.join("config")
            .join("hooks")
            .join("projects")
            .join(format!("{scope}.json")),
    )
}

fn resolve_selected_project(
    projects: &[ProjectView],
    requested: Option<&str>,
) -> Result<Option<ProjectView>, Response> {
    let query = requested.map(str::trim).filter(|s| !s.is_empty());
    match query {
        Some(target) => {
            let found = projects.iter().find(|project| {
                project.scope == target || project.root.to_string_lossy() == target
            });
            match found {
                Some(project) => Ok(Some(project.clone())),
                None => Err(Response::error(404, "unknown project")),
            }
        }
        None => Ok(projects
            .iter()
            .find(|project| project.trusted)
            .or_else(|| projects.first())
            .cloned()),
    }
}

fn get_hooks(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    let projects = state.projects();
    let selected =
        match resolve_selected_project(&projects, request.query.get("project").map(String::as_str))
        {
            Ok(selected) => selected,
            Err(resp) => return resp,
        };

    let user_path = user_hooks_path_in(&root);
    let state_path = hooks_state_path_in(&root);

    let mut extra_warnings = Vec::new();
    let user_file = match load_hooks_file(&user_path) {
        Ok(Some(file)) => file,
        Ok(None) => HooksFile::default(),
        Err(error) => {
            extra_warnings.push(format!("user hooks.json: {error}"));
            HooksFile::default()
        }
    };

    let (repo_root, project_local_path, repo_path, project_file, repo_view) =
        if let Some(proj) = &selected {
            let resolved_repo = resolve_repo_root(&proj.root);
            let local_path = project_local_hooks_path_in(&root, &resolved_repo);
            let r_path = repo_hooks_path(&resolved_repo);
            let local_file = match local_path.as_deref().map(load_hooks_file) {
                Some(Ok(Some(file))) => file,
                Some(Ok(None)) | None => HooksFile::default(),
                Some(Err(error)) => {
                    extra_warnings.push(format!("project hooks: {error}"));
                    HooksFile::default()
                }
            };
            let repo_view = if r_path.exists() {
                match load_hooks_file(&r_path) {
                    Ok(file) => Some(RepoHooksView {
                        path: r_path.clone(),
                        file,
                        parse_error: None,
                    }),
                    Err(error) => Some(RepoHooksView {
                        path: r_path.clone(),
                        file: None,
                        parse_error: Some(error.to_string()),
                    }),
                }
            } else {
                None
            };
            (
                Some(resolved_repo),
                local_path,
                Some(r_path),
                local_file,
                repo_view,
            )
        } else {
            (None, None, None, HooksFile::default(), None)
        };

    let mut report = discover_hooks_from_paths(&HookDiscoveryPaths {
        user_path: Some(user_path),
        project_local_path,
        repo_path,
        repo_root,
        state_path: Some(state_path),
    });
    for w in extra_warnings {
        if !report.warnings.contains(&w) {
            report.warnings.push(w);
        }
    }

    let project_options: Vec<ProjectOptionView> = projects
        .into_iter()
        .map(|p| ProjectOptionView {
            scope: p.scope,
            root: p.root,
            name: p.name,
            trusted: p.trusted,
        })
        .collect();

    let available_tools = available_hook_tools(&root, selected.as_ref());
    let payload = json!({
        "user": user_file,
        "projectLocal": project_file,
        "repo": repo_view,
        "entries": report.entries,
        "warnings": report.warnings,
        "projects": project_options,
        "selectedProject": selected.map(|p| p.root),
        "availableTools": available_tools,
    });
    Response::json(200, payload.to_string())
}

fn put_user_hooks(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    let file = match parse_and_validate_body(&request.body) {
        Ok(file) => file,
        Err(resp) => return resp,
    };
    let path = user_hooks_path_in(&root);
    if let Err(error) = save_hooks_file(&path, &file) {
        return Response::error(500, &error.to_string());
    }
    let _ = state.sender().send(SettingsEvent::HooksChanged);
    Response::json(200, "{\"ok\":true}")
}

fn put_project_hooks(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    let projects = state.projects();
    let target = request
        .query
        .get("project")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(target) = target else {
        return Response::error(400, "missing 'project' query parameter");
    };
    let Some(project) = projects
        .iter()
        .find(|p| p.scope == target || p.root.to_string_lossy() == target)
    else {
        return Response::error(404, "unknown project");
    };
    if !project.trusted {
        return Response::error(403, "project is not trusted");
    }

    let mut file = match parse_and_validate_body(&request.body) {
        Ok(file) => file,
        Err(resp) => return resp,
    };
    let repo_root = resolve_repo_root(&project.root);
    let Some(path) = project_local_hooks_path_in(&root, &repo_root) else {
        return Response::error(500, "cannot derive project scope");
    };
    file.project_root = Some(repo_root);
    if let Err(error) = save_hooks_file(&path, &file) {
        return Response::error(500, &error.to_string());
    }
    let _ = state.sender().send(SettingsEvent::HooksChanged);
    Response::json(200, "{\"ok\":true}")
}

fn post_toggle(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    let body: ToggleBody = match serde_json::from_str(&request.body) {
        Ok(body) => body,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    if body.key.trim().is_empty() {
        return Response::error(400, "hook key must not be empty");
    }
    let state_path = hooks_state_path_in(&root);
    let mut state_file = match load_hooks_state(&state_path) {
        Ok(file) => file,
        Err(error) => return Response::error(500, &error.to_string()),
    };
    state_file.hooks.entry(body.key).or_default().enabled = Some(body.enabled);
    if let Err(error) = save_hooks_state(&state_path, &state_file) {
        return Response::error(500, &error.to_string());
    }
    let _ = state.sender().send(SettingsEvent::HooksChanged);
    Response::json(200, "{\"ok\":true}")
}

fn post_trust(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(resp) => return resp,
    };
    let body: TrustBody = match serde_json::from_str(&request.body) {
        Ok(body) => body,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    if body.key.trim().is_empty() {
        return Response::error(400, "hook key must not be empty");
    }
    let state_path = hooks_state_path_in(&root);
    let mut state_file = match load_hooks_state(&state_path) {
        Ok(file) => file,
        Err(error) => return Response::error(500, &error.to_string()),
    };
    state_file.hooks.entry(body.key).or_default().trusted_hash = body
        .trusted_hash
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    if let Err(error) = save_hooks_state(&state_path, &state_file) {
        return Response::error(500, &error.to_string());
    }
    let _ = state.sender().send(SettingsEvent::HooksChanged);
    Response::json(200, "{\"ok\":true}")
}

fn post_validate(request: &Request) -> Response {
    match parse_hooks_file(&request.body) {
        Ok(file) => {
            let errors = validate_hooks_file(&file);
            Response::json(
                200,
                json!({
                    "valid": errors.is_empty(),
                    "errors": errors,
                })
                .to_string(),
            )
        }
        Err(error) => Response::json(
            200,
            json!({
                "valid": false,
                "errors": [error.to_string()],
            })
            .to_string(),
        ),
    }
}

fn parse_and_validate_body(raw: &str) -> Result<HooksFile, Response> {
    let file = parse_hooks_file(raw).map_err(|err| Response::error(400, &err.to_string()))?;
    let errors = validate_hooks_file(&file);
    if !errors.is_empty() {
        return Err(Response::error(400, &errors.join("; ")));
    }
    Ok(file)
}

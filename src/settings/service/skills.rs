//! Skills 设置 API：目录列表、lx 自有根增删改与启停。
//!
//! `.agents` 来源只读；写请求只允许落在 `~/.lx-t[-dev]/skills/` 与
//! `.../skills/projects/<scope>/` 下。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::handlers::{Request, Response};
use super::{ProjectView, ServiceState, SettingsEvent};
use crate::config::skills as skills_config;
use crate::skills::{ProjectSkillRoots, SkillEntry, SkillSource, discover};

/// `/api/skills` 系列入口。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/skills") => list_skills(state),
        ("GET", "/api/skills/detail") => skill_detail(request, state),
        ("PUT", "/api/skills/enabled") => set_enabled(request, state),
        (_, path) if path.starts_with("/api/skills/") => {
            edit_route(request, path.trim_start_matches("/api/skills/"), state)
        }
        _ => Response::error(404, "not found"),
    }
}

fn data_root(state: &ServiceState) -> Result<PathBuf, String> {
    state
        .user_root()
        .or_else(|| crate::config::user_data_root().ok())
        .ok_or_else(|| "home directory unavailable".to_string())
}

fn user_skills_root(root: &Path) -> PathBuf {
    root.join("skills")
}

fn project_skills_root(root: &Path, project_root: &Path) -> Option<PathBuf> {
    let scope = crate::platform::path_text::scope_dir_name(project_root)?;
    Some(root.join("skills").join("projects").join(scope))
}

fn skills_config_path(root: &Path) -> PathBuf {
    root.join("config").join("skills.json")
}

fn load_skills_toggles(root: &Path) -> Result<(HashSet<PathBuf>, HashSet<PathBuf>), String> {
    let path = skills_config_path(root);
    match skills_config::load_skills(&path) {
        Ok(Some(file)) => Ok((
            file.disabled_set().into_iter().collect(),
            file.enabled_set().into_iter().collect(),
        )),
        Ok(None) => Ok((HashSet::new(), HashSet::new())),
        Err(error) => Err(error.to_string()),
    }
}

fn user_agents_root(state: &ServiceState, root: &Path) -> PathBuf {
    if state.user_root().is_some() {
        root.join("agents-skills")
    } else {
        skills_config::user_agents_skills_root().unwrap_or_else(|_| root.join("agents-skills"))
    }
}

fn empty_root() -> &'static Path {
    Path::new("/nonexistent/lx-skills")
}

/// Skills 目录扫描快照（供 `list_skills` 与 `/api/home` 共用，复用完全一致的信任与去重口径）。
pub(super) struct SkillCatalogSnapshot {
    pub projects: Vec<ProjectView>,
    pub entries: Vec<SkillEntry>,
    pub errors: Vec<(PathBuf, String)>,
    pub project_scopes: Vec<(PathBuf, String)>,
    pub config_error: Option<String>,
}

pub(super) fn catalog(state: &ServiceState) -> Result<SkillCatalogSnapshot, String> {
    catalog_inner(state, true)
}

/// 只读 Skills 目录扫描（供 `/api/home` 使用，不触发系统 skill 写入）。
pub(super) fn catalog_readonly(state: &ServiceState) -> Result<SkillCatalogSnapshot, String> {
    catalog_inner(state, false)
}

fn catalog_inner(
    state: &ServiceState,
    install_system: bool,
) -> Result<SkillCatalogSnapshot, String> {
    let root = data_root(state)?;
    let mut errors: Vec<(PathBuf, String)> = Vec::new();
    let (disabled, enabled, config_error) = match load_skills_toggles(&root) {
        Ok((disabled, enabled)) => (disabled, enabled, None),
        Err(error) => {
            errors.push((skills_config_path(&root), error.clone()));
            (HashSet::new(), HashSet::new(), Some(error))
        }
    };
    let user_root = user_skills_root(&root);
    if install_system && let Err(error) = crate::skills::install_system_skills(&user_root) {
        tracing::warn!(target: "lx::skills", %error, "system skill install failed");
    }
    let user_agents = user_agents_root(state, &root);
    let mut entries: Vec<SkillEntry> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let user = discover(&user_root, &user_agents, None, &disabled, &enabled);
    for entry in user.entries {
        if seen.insert(entry.path.clone()) {
            entries.push(entry);
        }
    }
    errors.extend(user.errors);
    let mut project_scopes: Vec<(PathBuf, String)> = Vec::new();

    let projects = state.projects();
    for project in &projects {
        if !project.trusted {
            continue;
        }
        let Some(lx) = project_skills_root(&root, &project.root) else {
            continue;
        };
        let agents = skills_config::project_agents_skills_root(&project.root);
        project_scopes.push((lx.clone(), project.scope.clone()));
        project_scopes.push((agents.clone(), project.scope.clone()));
        let roots = ProjectSkillRoots {
            lx: Some(lx),
            agents: Some(agents),
        };
        let discovered = discover(
            empty_root(),
            empty_root(),
            Some(&roots),
            &disabled,
            &enabled,
        );
        for entry in discovered.entries {
            if seen.insert(entry.path.clone()) {
                entries.push(entry);
            }
        }
        errors.extend(discovered.errors);
    }

    Ok(SkillCatalogSnapshot {
        projects,
        entries,
        errors,
        project_scopes,
        config_error,
    })
}

/// GET：全部作用域的条目 + 解析错误 + 项目列表。
fn list_skills(state: &ServiceState) -> Response {
    let snapshot = match catalog(state) {
        Ok(snapshot) => snapshot,
        Err(error) => return Response::error(500, &error),
    };
    let SkillCatalogSnapshot {
        projects,
        entries,
        errors,
        project_scopes,
        config_error: _,
    } = snapshot;

    let value = json!({
        "projects": projects.iter().map(|project| json!({
            "scope": project.scope,
            "name": project.name,
            "root": project.root.display().to_string(),
            "trusted": project.trusted,
        })).collect::<Vec<_>>(),
        "entries": entries.iter().map(|entry| {
            let scope = project_scopes.iter().find_map(|(root, scope)| {
                entry.path.starts_with(root).then_some(scope.as_str())
            }).unwrap_or_else(|| entry.scope.as_str());
            entry_json(entry, scope)
        }).collect::<Vec<_>>(),
        "errors": errors.iter().map(|(path, error)| json!({
            "path": path.display().to_string(),
            "error": error,
        })).collect::<Vec<_>>(),
    });
    Response::json(200, serde_json::to_string(&value).unwrap_or_default())
}

fn entry_json(entry: &SkillEntry, scope: &str) -> serde_json::Value {
    let dir = entry
        .path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or(&entry.name);
    json!({
        "name": entry.name,
        "dir": dir,
        "description": entry.description,
        "path": entry.path.display().to_string(),
        "scope": scope,
        "source": entry.source.as_str(),
        "enabled": entry.enabled,
        "editable": entry.source == SkillSource::Lx,
        "shadowed_by": entry.shadowed_by.as_ref().map(|path| path.display().to_string()),
    })
}

/// GET `/api/skills/detail?path=...`：读取一个已发现 skill 的正文。
fn skill_detail(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(error) => return Response::error(500, &error),
    };
    let Some(path) = request.query.get("path") else {
        return Response::error(422, "missing `path`");
    };
    if !path_is_known_skill(state, &root, path) {
        return Response::error(403, "skill path is not in a managed root");
    }
    let path = PathBuf::from(path);
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let user_root = user_skills_root(&root);
    let system_root = crate::skills::system_skills_root(&user_root);
    let system_root = std::fs::canonicalize(&system_root).unwrap_or(system_root);
    match crate::skills::read_skill_at(&path) {
        Ok((name, description, body)) => {
            let scope = state
                .projects()
                .into_iter()
                .find(|project| {
                    path.starts_with(&project.root)
                        || project_skills_root(&root, &project.root)
                            .is_some_and(|root| path.starts_with(root))
                        || path
                            .starts_with(skills_config::project_agents_skills_root(&project.root))
                })
                .map(|project| project.scope)
                .unwrap_or_else(|| "user".into());
            let editable = !path.starts_with(&system_root)
                && (path.starts_with(&user_root)
                    || state.projects().iter().any(|project| {
                        project.trusted
                            && project_skills_root(&root, &project.root)
                                .is_some_and(|root| path.starts_with(root))
                    }));
            Response::json(
                200,
                json!({
                    "name": name,
                    "description": description,
                    "body": body,
                    "scope": scope,
                    "editable": editable,
                    "path": path.display().to_string(),
                })
                .to_string(),
            )
        }
        Err(error) => Response::error(422, &error),
    }
}

fn edit_route(request: &Request, rest: &str, state: &ServiceState) -> Response {
    let mut segments = rest.split('/');
    let (Some(scope), Some(name)) = (segments.next(), segments.next()) else {
        return Response::error(404, "invalid skill path");
    };
    if segments.next().is_some() {
        return Response::error(404, "invalid skill path");
    }
    match request.method.as_str() {
        "PUT" => put_skill(request, state, scope, name),
        "DELETE" => delete_skill(state, scope, name),
        _ => Response::error(405, "method not allowed"),
    }
}

/// 解析可写根：user → `<data>/skills/`；项目 scope → `<data>/skills/projects/<scope>/`。
fn writable_root(
    state: &ServiceState,
    scope: &str,
) -> Result<(PathBuf, Option<ProjectView>), Response> {
    let root = data_root(state).map_err(|error| Response::error(500, &error))?;
    if scope == "user" {
        return Ok((user_skills_root(&root), None));
    }
    let Some(project) = state.project_for_scope(scope) else {
        return Err(Response::error(404, "unknown project scope"));
    };
    if !project.trusted {
        return Err(Response::error(403, "project is not trusted"));
    }
    let Some(path) = project_skills_root(&root, &project.root) else {
        return Err(Response::error(500, "cannot derive project scope"));
    };
    Ok((path, Some(project)))
}

fn put_skill(request: &Request, state: &ServiceState, scope: &str, name: &str) -> Response {
    let (root, _project) = match writable_root(state, scope) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let value: serde_json::Value = match serde_json::from_str(&request.body) {
        Ok(value) => value,
        Err(error) => return Response::error(422, &format!("invalid json: {error}")),
    };
    let description = value
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let body = value
        .get("body")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    match crate::skills::write_skill(&root, name, description, body) {
        Ok(_) => {
            let _ = state.sender().send(SettingsEvent::SkillsChanged);
            Response::json(200, "{\"ok\":true}")
        }
        Err(error) => Response::error(422, &error),
    }
}

fn delete_skill(state: &ServiceState, scope: &str, name: &str) -> Response {
    let (root, _project) = match writable_root(state, scope) {
        Ok(value) => value,
        Err(response) => return response,
    };
    // 可写根下没有该目录，但同名条目来自 `.system` / `.agents`：明确告知只读。
    if !root.join(name).exists() && read_only_skill_named(state, scope, name) {
        return Response::error(403, "built-in or .agents skill is read-only");
    }
    match crate::skills::delete_skill(&root, name) {
        Ok(()) => {
            let _ = state.sender().send(SettingsEvent::SkillsChanged);
            Response::json(200, "{\"ok\":true}")
        }
        Err(error) => Response::error(422, &error),
    }
}

/// 在对应作用域内查找同名只读来源条目（内置 system 或 `.agents`）。
fn read_only_skill_named(state: &ServiceState, scope: &str, name: &str) -> bool {
    let Ok(root) = data_root(state) else {
        return false;
    };
    let (disabled, enabled) = load_skills_toggles(&root).unwrap_or_default();
    let catalog = if scope == "user" {
        let user_root = user_skills_root(&root);
        if let Err(error) = crate::skills::install_system_skills(&user_root) {
            tracing::warn!(target: "lx::skills", %error, "system skill install failed");
        }
        let user_agents = user_agents_root(state, &root);
        discover(&user_root, &user_agents, None, &disabled, &enabled)
    } else {
        let Some(project) = state.project_for_scope(scope) else {
            return false;
        };
        let Some(lx_root) = project_skills_root(&root, &project.root) else {
            return false;
        };
        let roots = ProjectSkillRoots {
            lx: Some(lx_root),
            agents: Some(skills_config::project_agents_skills_root(&project.root)),
        };
        discover(
            empty_root(),
            empty_root(),
            Some(&roots),
            &disabled,
            &enabled,
        )
    };
    catalog.entries.iter().any(|entry| {
        entry.name == name && matches!(entry.source, SkillSource::System | SkillSource::Agents)
    })
}

/// PUT `/api/skills/enabled`：写 `skills.json` 的 disabled 列表。
fn set_enabled(request: &Request, state: &ServiceState) -> Response {
    let root = match data_root(state) {
        Ok(root) => root,
        Err(error) => return Response::error(500, &error),
    };
    let value: serde_json::Value = match serde_json::from_str(&request.body) {
        Ok(value) => value,
        Err(error) => return Response::error(422, &format!("invalid json: {error}")),
    };
    let Some(path) = value.get("path").and_then(serde_json::Value::as_str) else {
        return Response::error(422, "missing `path`");
    };
    let Some(enabled) = value.get("enabled").and_then(serde_json::Value::as_bool) else {
        return Response::error(422, "missing `enabled`");
    };
    if !path_is_known_skill(state, &root, path) {
        return Response::error(403, "skill path is not in a managed root");
    }
    let path = PathBuf::from(path);
    let config_path = skills_config_path(&root);
    let mut file = match skills_config::load_skills(&config_path) {
        Ok(Some(file)) => file,
        Ok(None) => skills_config::SkillsConfigFile::default(),
        Err(error) => return Response::error(500, &error.to_string()),
    };
    let canonical = std::fs::canonicalize(&path).unwrap_or(path);
    let agents = path_is_agents_skill(state, &root, &canonical);
    if enabled {
        file.skills.disabled.retain(|entry| entry != &canonical);
        if agents && !file.skills.enabled.contains(&canonical) {
            file.skills.enabled.push(canonical);
        }
    } else {
        file.skills.enabled.retain(|entry| entry != &canonical);
        if !file.skills.disabled.contains(&canonical) {
            file.skills.disabled.push(canonical);
        }
    }
    if let Err(error) = skills_config::save_skills(&config_path, &file) {
        return Response::error(500, &error.to_string());
    }
    let _ = state.sender().send(SettingsEvent::SkillsChanged);
    Response::json(200, "{\"ok\":true}")
}

/// 是否为 `.agents` 来源（用户级或项目级）；这类 skill 默认关闭，需显式启用。
fn path_is_agents_skill(state: &ServiceState, root: &Path, canonical: &Path) -> bool {
    let mut roots: Vec<PathBuf> = vec![user_agents_root(state, root)];
    for project in state.projects() {
        if !project.trusted {
            continue;
        }
        roots.push(skills_config::project_agents_skills_root(&project.root));
    }
    roots.iter().any(|candidate| {
        canonical.starts_with(candidate)
            || std::fs::canonicalize(candidate)
                .map(|candidate| canonical.starts_with(candidate))
                .unwrap_or(false)
    })
}

/// 只允许禁用系统实际发现的 `SKILL.md`（不能借 API 写任意路径）。
fn path_is_known_skill(state: &ServiceState, root: &Path, path: &str) -> bool {
    let path = PathBuf::from(path);
    let Some(name) = path.file_name() else {
        return false;
    };
    if !crate::skills::is_skill_file_name(name) {
        return false;
    }
    let canonical = std::fs::canonicalize(&path).unwrap_or(path);
    let user = user_skills_root(root);
    let mut roots: Vec<PathBuf> = vec![user, user_agents_root(state, root)];
    for project in state.projects() {
        if !project.trusted {
            continue;
        }
        if let Some(lx) = project_skills_root(root, &project.root) {
            roots.push(lx);
        }
        roots.push(skills_config::project_agents_skills_root(&project.root));
    }
    roots.iter().any(|root| {
        canonical.starts_with(root)
            || std::fs::canonicalize(root)
                .map(|root| canonical.starts_with(root))
                .unwrap_or(false)
    })
}

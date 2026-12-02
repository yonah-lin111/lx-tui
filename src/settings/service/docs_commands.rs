//! Web 设置页 Docs `/` 自定义纯 Markdown 命令 HTTP 处理器与视图序列化。

use crate::settings::commands::CommandsError;
use crate::settings::docs_commands::{self, DocsCommandRecord};

use super::handlers::{Request, Response, json_object_pairs, json_string};
use super::{ServiceState, SettingsEvent};

/// `GET /api/state`、`GET /api/docs-commands` 与 `PUT /api/docs-commands/<name>` 使用的视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsCommandView {
    pub name: String,
    pub description: String,
    pub body: String,
}

impl DocsCommandView {
    /// 由存储记录转换。
    pub fn of(record: &DocsCommandRecord) -> Self {
        Self {
            name: record.name.clone(),
            description: record.description.clone(),
            body: record.body.clone(),
        }
    }
}

/// Docs 命令视图 → JSON。
pub(super) fn docs_command_view_json(view: &DocsCommandView) -> String {
    format!(
        "{{\"name\":{},\"description\":{},\"body\":{}}}",
        json_string(&view.name),
        json_string(&view.description),
        json_string(&view.body),
    )
}

/// 解析用户数据根：测试注入优先，否则读取默认数据根。
fn resolve_user_root(
    state: &ServiceState,
) -> std::result::Result<std::path::PathBuf, &'static str> {
    match state.user_root() {
        Some(root) => Ok(root),
        None => crate::config::user_data_root().map_err(|_| "home directory unavailable"),
    }
}

/// 从指定数据根实时扫描磁盘上的 Docs 命令，并对解析失败文件记录告警日志。
fn load_docs_commands_from_root(root: &std::path::Path) -> Vec<DocsCommandView> {
    let (records, errors) = docs_commands::list_docs_commands(root);
    for error in errors {
        tracing::warn!(
            target: "lx::settings",
            path = %error.path.display(),
            message = %error.message,
            "skipping invalid docs command file"
        );
    }
    records.iter().map(DocsCommandView::of).collect()
}

/// 实时从磁盘读取 Docs 命令视图（供 `GET /api/state` 与 `GET /api/docs-commands` 共享）。
pub(super) fn load_docs_commands_views(state: &ServiceState) -> Vec<DocsCommandView> {
    match resolve_user_root(state) {
        Ok(root) => load_docs_commands_from_root(&root),
        Err(message) => {
            tracing::warn!(
                target: "lx::settings",
                message,
                "failed to resolve user data root for docs commands"
            );
            Vec::new()
        }
    }
}

/// `GET /api/docs-commands`：直接从磁盘读取 Docs 命令列表。
pub(super) fn docs_commands_json(state: &ServiceState) -> Response {
    let root = match resolve_user_root(state) {
        Ok(root) => root,
        Err(message) => return Response::error(500, message),
    };
    let commands = load_docs_commands_from_root(&root);
    Response::json(
        200,
        format!(
            "[{}]",
            commands
                .iter()
                .map(docs_command_view_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
}

/// Docs 命令路径请求：`/api/docs-commands`、`/api/docs-commands/<name>` 与 `POST /api/docs-commands/<name>/rename`。
pub(super) fn route(request: &Request, path: &str, state: &ServiceState) -> Response {
    if path == "/api/docs-commands" {
        return match request.method.as_str() {
            "GET" => docs_commands_json(state),
            _ => Response::error(405, "method not allowed"),
        };
    }
    let Some(rest) = path.strip_prefix("/api/docs-commands/") else {
        return Response::error(404, "invalid docs command path");
    };
    let segments: Vec<&str> = rest.split('/').collect();
    let (name, rename) = match segments.as_slice() {
        [name] if !name.is_empty() => (*name, false),
        [name, "rename"] if !name.is_empty() && request.method == "POST" => (*name, true),
        [name, "rename"] if !name.is_empty() => {
            return Response::error(405, "method not allowed");
        }
        _ => return Response::error(404, "invalid docs command path"),
    };
    if let Err(error) = docs_commands::validate_docs_command_name(name) {
        return Response::error(400, &error.to_string());
    }
    let root = match resolve_user_root(state) {
        Ok(root) => root,
        Err(message) => return Response::error(500, message),
    };
    let path_on_disk = docs_commands::docs_commands_dir(&root).join(format!("{name}.md"));
    match (request.method.as_str(), rename) {
        ("PUT", false) => {
            let response = put_docs_command(request, &root, name, &path_on_disk);
            if response.status == 200 {
                after_docs_command_change(state, &root);
            }
            response
        }
        ("DELETE", false) => match docs_commands::delete_docs_command(&path_on_disk) {
            Ok(()) => {
                after_docs_command_change(state, &root);
                Response::json(200, "{\"ok\":true}")
            }
            Err(CommandsError::NotFound(missing)) => {
                Response::error(404, &CommandsError::NotFound(missing).to_string())
            }
            Err(error) => Response::error(500, &error.to_string()),
        },
        ("POST", true) => {
            let response = rename_docs_command(request, &path_on_disk);
            if response.status == 200 {
                after_docs_command_change(state, &root);
            }
            response
        }
        _ => Response::error(405, "method not allowed"),
    }
}

fn after_docs_command_change(state: &ServiceState, root: &std::path::Path) {
    let views = load_docs_commands_from_root(root);
    state.replace_docs_commands(views);
    let _ = state.sender().send(SettingsEvent::DocsCommandsChanged);
}

fn put_docs_command(
    request: &Request,
    root: &std::path::Path,
    name: &str,
    path_on_disk: &std::path::Path,
) -> Response {
    let Some(blocks) = json_object_pairs(&request.body) else {
        return Response::error(422, "invalid command json");
    };
    let mut description = String::new();
    let mut body = None;
    for (key, value) in blocks {
        match key.as_str() {
            "description" => description = value.as_string().unwrap_or_default(),
            "body" => body = value.as_string(),
            _ => {}
        }
    }
    if description.contains(['\r', '\n']) {
        return Response::error(422, "description must be single-line");
    }
    let Some(body) = body.filter(|body| !body.trim().is_empty()) else {
        return Response::error(422, "body must not be empty");
    };
    let record = DocsCommandRecord {
        name: name.to_string(),
        description,
        body,
        path: path_on_disk.to_path_buf(),
    };
    if let Err(error) = docs_commands::save_docs_command(root, &record, true) {
        return Response::error(422, &error.to_string());
    }
    Response::json(200, "{\"ok\":true}")
}

fn rename_docs_command(request: &Request, path_on_disk: &std::path::Path) -> Response {
    let Some(blocks) = json_object_pairs(&request.body) else {
        return Response::error(422, "invalid json");
    };
    let Some(new_name) = blocks
        .iter()
        .find(|(key, _)| key == "to")
        .and_then(|(_, value)| value.as_string())
    else {
        return Response::error(422, "missing `to`");
    };
    match docs_commands::rename_docs_command(path_on_disk, &new_name) {
        Ok(_) => Response::json(200, "{\"ok\":true}"),
        Err(error) => Response::error(422, &error.to_string()),
    }
}

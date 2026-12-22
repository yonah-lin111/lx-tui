//! 设置服务路由与处理器：请求解析、token/同源校验、配置与命令 CRUD。

mod json;

pub(super) use json::json_object_pairs;

use super::models;
use super::{MAX_BODY_BYTES, MAX_HEADER_BYTES, ServiceState, SettingsEvent, ai_path, page};
use std::collections::HashMap;
use std::sync::Arc;

use crate::config::Config;
use crate::config::ai::{AiConfigError, AiSettings, WebSearchConfig};
use crate::settings::commands::{
    self, BlockType, CommandKind, CommandRecord, CommandScope, MdScope,
};

/// `GET /api/state` 与 `PUT /api/commands` 使用的命令视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandView {
    pub name: String,
    /// `user` 或 `project`。
    pub scope: String,
    /// `agentMD` 或 `agentBlock`。
    pub kind: String,
    pub description: String,
    /// `agentMD` 的 `global` / `template`；`agentBlock` 恒为 `template`。
    pub md_scope: String,
    /// `agentBlock` 的标题；其余为空。
    pub title: String,
    /// `agentBlock` 的块类型（`template` / `supple`）；其余恒为 `template`。
    pub block_type: String,
    pub body: String,
}

impl CommandView {
    /// 由存储记录转换；`scope` 由调用方给定（合并列表保留来源作用域）。
    pub fn of(record: &CommandRecord, scope: CommandScope) -> Self {
        Self {
            name: record.name.clone(),
            scope: scope.as_str().to_string(),
            kind: record.kind.as_str().to_string(),
            description: record.description.clone(),
            md_scope: record.scope.as_str().to_string(),
            title: record.title.clone().unwrap_or_default(),
            block_type: record.block.as_str().to_string(),
            body: record.body.clone(),
        }
    }
}

/// 已解析的 HTTP 请求。
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// 不含 query 的路径。
    pub path: String,
    pub query: HashMap<String, String>,
    /// header 名小写。
    pub headers: HashMap<String, String>,
    pub body: String,
}

/// 处理结果。
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl Response {
    /// 200 响应。
    pub fn ok(content_type: &'static str, body: impl Into<String>) -> Self {
        Self {
            status: 200,
            content_type,
            body: body.into(),
        }
    }

    /// JSON 响应。
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8",
            body: body.into(),
        }
    }

    /// 错误 JSON 响应。
    pub fn error(status: u16, message: &str) -> Self {
        Self::json(status, format!("{{\"error\":{}}}", json_string(message)))
    }
}

/// 尝试从已读缓冲解析完整请求；数据不完整返回 None，格式非法返回 500。
pub fn parse_request(buffer: &[u8]) -> std::io::Result<Option<Request>> {
    let Some(header_end) = find_header_end(buffer) else {
        if buffer.len() > MAX_HEADER_BYTES {
            return Ok(Some(malformed()));
        }
        return Ok(None);
    };
    if header_end > MAX_HEADER_BYTES {
        return Ok(Some(malformed()));
    }
    let header_text = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = header_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return Ok(Some(malformed()));
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Ok(Some(malformed()));
    };
    let (path, query) = split_target(target);
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_BODY_BYTES {
        let mut request = malformed();
        request.body = String::new();
        return Ok(Some(request_with_status(request, 413)));
    }
    let body_start = header_end + 4;
    if buffer.len() < body_start + content_length {
        return Ok(None);
    }
    let body =
        String::from_utf8_lossy(&buffer[body_start..body_start + content_length]).into_owned();
    Ok(Some(Request {
        method: method.to_string(),
        path,
        query,
        headers,
        body,
    }))
}

/// 无法解析的请求占位：路由层统一回 400。
fn malformed() -> Request {
    Request {
        method: String::new(),
        path: String::new(),
        query: HashMap::new(),
        headers: HashMap::new(),
        body: String::new(),
    }
}

/// 超过请求体上限的占位请求：路由层回 413。
pub fn oversized_request() -> Request {
    request_with_status(malformed(), 413)
}

/// 把错误状态写进占位请求（利用空 method 无法匹配路由的特性，由 status 字段承载）。
fn request_with_status(mut request: Request, status: u16) -> Request {
    request.method = format!("#{status}");
    request
}

/// 拆分 `target` 为路径与 query。
fn split_target(target: &str) -> (String, HashMap<String, String>) {
    let (path, raw_query) = target.split_once('?').unwrap_or((target, ""));
    let mut query = HashMap::new();
    for pair in raw_query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        query.insert(percent_decode(key), percent_decode(value));
    }
    (percent_decode(path), query)
}

/// `%XX` 解码 + `+` 视为空格；非法序列原样保留。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = |byte: u8| (byte as char).to_digit(16);
                if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                    out.push((high * 16 + low) as u8);
                    index += 3;
                    continue;
                }
                out.push(bytes[index]);
                index += 1;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// header 段结束偏移（`\r\n\r\n` 起点）。
fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

/// 路由分派；所有写操作要求 token + 同源。
pub async fn route(request: &Request, state: &Arc<ServiceState>) -> Response {
    if request.method.is_empty() {
        return Response::error(400, "malformed request");
    }
    if let Some(status) = request.method.strip_prefix('#') {
        let status = status.parse().unwrap_or(400);
        return Response::error(status, "request too large");
    }
    // 静态资源（CSS/JS）不含敏感内容，以无 token 裸路径放行；页面与 JSON API 仍逐请求校验。
    if request.method == "GET"
        && let Some((content_type, body)) = page::asset(&request.path)
    {
        return Response::ok(content_type, body.to_string());
    }
    // OAuth 回调由浏览器从授权服务器跳回，一次性 state 本身即防伪凭据。
    if request.method == "GET" && request.path == "/mcp/oauth/callback" {
        return super::mcp::oauth_callback(request, state).await;
    }
    if !token_ok(request, state) {
        return Response::error(403, "invalid token");
    }
    let write = !matches!(request.method.as_str(), "GET" | "HEAD");
    if write && !origin_ok(request, state) {
        return Response::error(403, "cross-origin write rejected");
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") | ("GET", "/settings") | ("GET", "/usage") | ("GET", "/todo") => {
            // 首屏直接按持久化主题与语言渲染，避免首屏闪烁。
            let (theme, lang) = crate::config::load_or_default(state.config_path())
                .map(|config| (config.web_theme, config.web_language))
                .unwrap_or_else(|_| ("default".into(), "en".into()));
            Response::ok(
                "text/html; charset=utf-8",
                page::html_for_page(&theme, &lang),
            )
        }
        ("GET", "/api/state") => state_json(state),
        ("PUT", "/api/config") => {
            // 主题切换与 Settings 保存都走整份配置读改写；串行化避免后写覆盖前写。
            let _guard = state.config_write_lock().lock().await;
            put_config(request, state)
        }
        ("POST", "/api/logs/open") => super::logs::open_logs().await,
        ("PUT", path) | ("DELETE", path) | ("POST", path) if path.starts_with("/api/commands/") => {
            command_request(request, path, state)
        }
        ("GET", "/api/commands") => commands_json(state),
        (_, path) if path == "/api/docs-commands" || path.starts_with("/api/docs-commands/") => {
            super::docs_commands::route(request, path, state)
        }
        (_, path) if path.starts_with("/api/models/") => models::route(request, state).await,
        (_, path) if path.starts_with("/api/mcp") => super::mcp::route(request, state).await,
        (_, path) if path.starts_with("/api/hooks") => super::hooks::route(request, state).await,
        (_, path) if path.starts_with("/api/skills") => super::skills::route(request, state).await,
        (_, path) if path.starts_with("/api/subagents") => {
            super::subagents::route(request, state).await
        }
        (_, path) if path.starts_with("/api/sandbox") => {
            super::sandbox::route(request, state).await
        }
        (_, path) if path.starts_with("/api/openclaw") => {
            super::openclaw::route(request, state).await
        }
        (_, path) if path.starts_with("/api/ai-web") => super::ai_web::route(request, state).await,
        (_, path) if path.starts_with("/api/plan-mode") => {
            super::plan_mode::route(request, state).await
        }
        (_, path) if path == "/api/agents" || path.starts_with("/api/agents/") => {
            super::agents::route(request, state).await
        }
        (_, path) if path.starts_with("/api/remote") => super::remote::route(request, state).await,
        (_, path) if path.starts_with("/api/home") => {
            super::home::route(request, Arc::clone(state)).await
        }
        (_, path) if path.starts_with("/api/usage") => super::usage::route(request, state),
        (_, path) if path.starts_with("/api/todo/types") => {
            super::todo_types::route(request, state).await
        }
        (_, path) if path.starts_with("/api/todo") => super::todo::route(request, state),
        _ => Response::error(404, "not found"),
    }
}

/// query token 校验（常量时间比较，避免计时旁路）。
fn token_ok(request: &Request, state: &ServiceState) -> bool {
    let Some(token) = request.query.get("token") else {
        return false;
    };
    let expected = state.token().as_bytes();
    let provided = token.as_bytes();
    if expected.len() != provided.len() {
        return false;
    }
    expected
        .iter()
        .zip(provided)
        .fold(0_u8, |acc, (left, right)| acc | (left ^ right))
        == 0
}

/// 同源校验：Origin 缺失（curl 场景）放行；存在时必须落在回环主机上。
///
/// 服务只监听回环地址，任意请求本身都来自本机；此检查用于阻止浏览器里
/// 其它网页发起的跨站写入（其 Origin 是外部域名）。
fn origin_ok(request: &Request, _state: &ServiceState) -> bool {
    let Some(origin) = request.headers.get("origin") else {
        return true;
    };
    if origin == "null" {
        return true;
    }
    let host = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin);
    let host = host.split(['/', ':']).next().unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

/// `GET /api/state`：当前配置 + 命令快照。
fn state_json(state: &ServiceState) -> Response {
    let config = match crate::config::load_or_default(state.config_path()) {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(
                target: "lx::settings",
                %error,
                "settings.json is invalid; falling back to defaults"
            );
            Config::default()
        }
    };
    let commands = state.commands();
    let docs_commands = super::docs_commands::load_docs_commands_views(state);
    // 页面需要能展示当前 Key；读取失败时退回默认 Key，不让整个设置页失效。
    let web_search = load_ai_settings(state)
        .map(|settings| settings.web_search)
        .unwrap_or_default();
    Response::json(
        200,
        format!(
            "{{\"config\":{},\"paste_meta\":{},\"logging\":{},\"web_search\":{},\"commands\":[{}],\"docs_commands\":[{}],\"project_available\":false}}",
            config_json(&config),
            paste_meta_json(),
            super::logs::logging_json(),
            web_search_json(&web_search),
            commands
                .iter()
                .map(command_view_json)
                .collect::<Vec<_>>()
                .join(","),
            docs_commands
                .iter()
                .map(super::docs_commands::docs_command_view_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
}

/// 读取磁盘上的 `AiSettings`；文件缺失时回落为空配置的结构（默认 Key 仍在）。
fn load_ai_settings(state: &ServiceState) -> Result<AiSettings, AiConfigError> {
    Ok(crate::config::ai::load_ai(&ai_path(state))?.unwrap_or_else(AiSettings::empty))
}

/// 联网搜索配置 → JSON（键序固定，键名 snake_case 对齐页面字段）。
fn web_search_json(config: &WebSearchConfig) -> String {
    format!(
        "{{\"exa_api_key\":{},\"tavily_api_key\":{}}}",
        json_string(&config.exa_api_key),
        json_string(&config.tavily_api_key),
    )
}

/// `GET /api/commands`：仅命令快照。
fn commands_json(state: &ServiceState) -> Response {
    let commands = state.commands();
    Response::json(
        200,
        format!(
            "[{}]",
            commands
                .iter()
                .map(command_view_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
}

/// `PUT /api/config`：校验并原子保存；成功投递事件。
///
/// body 可同时携带 `web_search`：此时把两个 Key 合并进 `ai.json`（保留现有
/// providers / defaultModel 等全部模型配置）并广播 `ModelsChanged`。
///
/// 顺序不可交换：先解析布局配置、校验 `web_search` 字段并预合并 `ai.json`，
/// 全部通过后才落盘；任何一步失败都不写 `settings.json`、不投递事件。
fn put_config(request: &Request, state: &ServiceState) -> Response {
    let parsed_body: serde_json::Value = match serde_json::from_str(&request.body) {
        Ok(value) => value,
        Err(_) => return Response::error(422, "body must be valid JSON"),
    };
    let Some(config_map) = parsed_body.get("config").and_then(|v| v.as_object()) else {
        return Response::error(422, "body must contain a config object");
    };
    let base = crate::config::load_or_default(state.config_path()).unwrap_or_default();
    let config = match config_from_serde_map(base, config_map) {
        Ok(config) => config,
        Err(message) => return Response::error(422, &message),
    };
    // 字段缺失 = 不改 ai.json；对象 = 合并；其它类型 = 422。
    let ai_update = match parsed_body.get("web_search") {
        Some(serde_json::Value::Object(map)) => {
            // `ai.json` 损坏时按空配置修复（与 `GET /api/state` 的降级一致），
            // 让用户能通过保存 Key 把文件重写为合法内容；IO/HOME 错误仍返回 500。
            let mut ai = match load_ai_settings(state) {
                Ok(ai) => ai,
                Err(AiConfigError::Invalid(message)) => {
                    tracing::warn!(
                        error = %message,
                        "ai.json is invalid; rewriting it from an empty config with new web search settings"
                    );
                    AiSettings::empty()
                }
                Err(error) => return Response::error(500, &error.to_string()),
            };
            let web_search = match merge_web_search_map(map, &ai.web_search) {
                Ok(web_search) => web_search,
                Err(message) => return Response::error(422, &message),
            };
            ai.web_search = web_search;
            Some(ai)
        }
        Some(_) => {
            return Response::error(422, "invalid JSON: expected object for field web_search");
        }
        None => None,
    };
    // 全部校验通过：先写 ai.json（失败则 settings.json 保持原样），再写布局配置。
    if let Some(ai) = ai_update.as_ref()
        && let Err(error) = crate::config::ai::save_ai(&ai_path(state), ai)
    {
        let status = match error {
            AiConfigError::Invalid(_) => 422,
            _ => 500,
        };
        return Response::error(status, &error.to_string());
    }
    if let Err(error) = crate::config::save(state.config_path(), &config) {
        if ai_update.is_some() {
            tracing::warn!(
                error = %error,
                "ai.json saved but settings.json write failed; the layout change was not applied"
            );
        }
        return Response::error(422, &error.to_string());
    }
    let _ = state.sender().send(SettingsEvent::ConfigChanged(config));
    if let Some(ai) = ai_update {
        let _ = state
            .sender()
            .send(SettingsEvent::ModelsChanged(Box::new(ai)));
    }
    Response::json(200, "{\"ok\":true}")
}

/// `web_search` 字段合并：缺失的 Key 沿用当前值，存在的做 trim（空串保留）。
///
/// 只接受字符串或 `null`（视同缺失）；trim 后含控制字符的 Key 直接拒绝。
fn merge_web_search_map(
    map: &serde_json::Map<String, serde_json::Value>,
    current: &WebSearchConfig,
) -> Result<WebSearchConfig, String> {
    let mut config = current.normalized();
    for (key, value) in map {
        let slot = match key.as_str() {
            "exa_api_key" => &mut config.exa_api_key,
            "tavily_api_key" => &mut config.tavily_api_key,
            _ => continue,
        };
        match value {
            serde_json::Value::String(text) => *slot = text.clone(),
            serde_json::Value::Null => continue,
            _ => return Err(format!("{key} must be a string")),
        }
    }
    let config = config.normalized();
    for (key, value) in [
        ("exa_api_key", &config.exa_api_key),
        ("tavily_api_key", &config.tavily_api_key),
    ] {
        if value.chars().any(char::is_control) {
            return Err(format!("{key} must not contain control characters"));
        }
    }
    Ok(config)
}

/// 解析已知配置键；未提供的键沿用 `base`，未知键忽略，非法值报错。
fn config_from_serde_map(
    mut config: Config,
    map: &serde_json::Map<String, serde_json::Value>,
) -> Result<Config, String> {
    for (key, value) in map {
        match key.as_str() {
            "log_level" => match value {
                serde_json::Value::String(level) => {
                    config.log_level = level.trim().to_ascii_lowercase();
                }
                serde_json::Value::Null => {}
                _ => return Err("log_level must be a string".into()),
            },
            "log_payload" => match value {
                serde_json::Value::Bool(flag) => config.log_payload = *flag,
                serde_json::Value::Number(n) if n.as_u64() == Some(0) => config.log_payload = false,
                serde_json::Value::Number(n) if n.as_u64() == Some(1) => config.log_payload = true,
                serde_json::Value::Null => {}
                _ => return Err("log_payload must be a boolean".into()),
            },
            "image_download_dir" => match value {
                serde_json::Value::String(text) => {
                    config.image_download_dir = text.trim().to_string();
                }
                serde_json::Value::Null => {}
                _ => return Err("image_download_dir must be a string".into()),
            },
            "web_theme" => match value {
                serde_json::Value::String(text) => {
                    config.web_theme = text.trim().to_ascii_lowercase();
                }
                serde_json::Value::Null => {}
                _ => return Err("web_theme must be a string".into()),
            },
            "web_language" => match value {
                serde_json::Value::String(text) => {
                    config.web_language = text.trim().to_ascii_lowercase();
                }
                serde_json::Value::Null => {}
                _ => return Err("web_language must be a string".into()),
            },
            "paste_line_threshold" => {
                let threshold = value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| "paste_line_threshold must be an integer 1..=99".to_string())?;
                config.paste_line_threshold = threshold;
            }
            "paste_custom_items" => {
                let array = value
                    .as_array()
                    .ok_or_else(|| "paste_custom_items must be an array".to_string())?;
                for (idx, item) in array.iter().enumerate() {
                    let obj = item
                        .as_object()
                        .ok_or_else(|| format!("paste_custom_items[{idx}] must be an object"))?;
                    if let Some(unknown) =
                        obj.keys().find(|k| !matches!(k.as_str(), "name" | "color"))
                    {
                        return Err(format!(
                            "paste_custom_items[{idx}] unknown field \"{unknown}\""
                        ));
                    }
                    if obj.get("color").is_none_or(serde_json::Value::is_null) {
                        return Err(format!(
                            "paste_custom_items[{idx}] missing required field \"color\""
                        ));
                    }
                }
                let items: Vec<crate::config::paste::CustomPasteItem> =
                    serde_json::from_value(value.clone())
                        .map_err(|error| format!("paste_custom_items invalid: {error}"))?;
                config.paste_custom_items =
                    crate::config::paste::normalize_custom_paste_items(items);
            }
            "sidebar_width" | "sidebar_min_width" | "sidebar_max_width" | "min_width"
            | "min_height" | "min_pane_width" | "min_pane_height" => {
                let number = value
                    .as_u64()
                    .ok_or_else(|| format!("{key} must be an integer"))?;
                let parsed = u16::try_from(number).map_err(|_| format!("{key} is out of range"))?;
                match key.as_str() {
                    "sidebar_width" => config.sidebar_width = parsed,
                    "sidebar_min_width" => config.sidebar_min_width = parsed,
                    "sidebar_max_width" => config.sidebar_max_width = parsed,
                    "min_width" => config.min_width = parsed,
                    "min_height" => config.min_height = parsed,
                    "min_pane_width" => config.min_pane_width = parsed,
                    "min_pane_height" => config.min_pane_height = parsed,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    config.validate().map_err(|error| error.to_string())?;
    Ok(config)
}

/// 命令路径请求：`/api/commands/<scope>/<kind>/<name>`（重命名追加 `/rename`）。
fn command_request(request: &Request, path: &str, state: &ServiceState) -> Response {
    let rest = path.trim_start_matches("/api/commands/");
    let mut segments: Vec<&str> = rest.split('/').collect();
    let rename = match segments.last() {
        Some(last) if *last == "rename" => {
            segments.pop();
            true
        }
        _ => false,
    };
    if segments.len() != 3 {
        return Response::error(404, "invalid command path");
    }
    let (scope, kind, name) = (segments[0], segments[1], segments[2]);
    let Some(scope) = CommandScope::parse(scope) else {
        return Response::error(400, "invalid scope");
    };
    let Some(kind) = CommandKind::parse(kind) else {
        return Response::error(400, "invalid kind");
    };
    if scope == CommandScope::Project {
        return Response::error(
            403,
            "project commands are edited from the workspace scope only",
        );
    }
    if commands::validate_name(name).is_err() {
        return Response::error(400, "invalid command name");
    }
    let root = match state.user_root() {
        Some(root) => root,
        None => {
            let Ok(root) = crate::config::user_data_root() else {
                return Response::error(500, "home directory unavailable");
            };
            root
        }
    };
    let path_on_disk = commands::commands_dir(scope, &root, kind).join(format!("{name}.md"));
    match (request.method.as_str(), rename) {
        ("PUT", false) => {
            let response = put_command(request, scope, &root, kind, &path_on_disk);
            if response.status == 200 {
                after_command_change(state);
            }
            response
        }
        ("DELETE", false) => {
            if commands::delete(&path_on_disk).is_err() {
                return Response::error(404, "command not found");
            }
            after_command_change(state);
            Response::json(200, "{\"ok\":true}")
        }
        ("POST", true) => {
            let response = rename_command(request, &path_on_disk);
            if response.status == 200 {
                after_command_change(state);
            }
            response
        }
        _ => Response::error(405, "method not allowed"),
    }
}

/// 命令文件变更后：立刻按磁盘重建用户级快照（`/api/state` 无需等待 TUI 推送），
/// 并投递事件让 TUI 重载自定义命令。
fn after_command_change(state: &ServiceState) {
    refresh_user_snapshot(state);
    let _ = state.sender().send(SettingsEvent::CommandsChanged);
}

/// 从用户数据根重读 User 作用域命令并替换快照中的 User 部分；Project 部分由 TUI 提供。
fn refresh_user_snapshot(state: &ServiceState) {
    let root = match state.user_root() {
        Some(root) => root,
        None => match crate::config::user_data_root() {
            Ok(root) => root,
            Err(_) => return,
        },
    };
    let (records, _errors) = commands::list(CommandScope::User, &root);
    let user: Vec<CommandView> = records
        .iter()
        .map(|record| CommandView::of(record, CommandScope::User))
        .collect();
    state.replace_user_commands(user);
}

/// 保存（覆盖）命令文件。
fn put_command(
    request: &Request,
    scope: CommandScope,
    root: &std::path::Path,
    kind: CommandKind,
    path_on_disk: &std::path::Path,
) -> Response {
    let Some(blocks) = json_object_pairs(&request.body) else {
        return Response::error(422, "invalid command json");
    };
    let mut description = String::new();
    let mut md_scope = MdScope::Global;
    let mut title = None;
    let mut argument_hint = None;
    let mut body = None;
    let mut block_type = BlockType::Template;
    for (key, value) in blocks {
        match key.as_str() {
            "description" => description = value.as_string().unwrap_or_default(),
            "block_type" => {
                let Some(parsed) = value.as_string().and_then(|value| BlockType::parse(&value))
                else {
                    return Response::error(422, "invalid block_type");
                };
                block_type = parsed;
            }
            "md_scope" => {
                let Some(parsed) = value.as_string().and_then(|value| MdScope::parse(&value))
                else {
                    return Response::error(422, "invalid md_scope");
                };
                md_scope = parsed;
            }
            "title" => title = value.as_string().filter(|value| !value.is_empty()),
            "argument_hint" => {
                argument_hint = value.as_string().filter(|value| !value.is_empty());
            }
            "body" => body = value.as_string(),
            _ => {}
        }
    }
    let Some(body) = body.filter(|body| !body.trim().is_empty()) else {
        return Response::error(422, "body must not be empty");
    };
    if kind == CommandKind::AgentBlock && md_scope == MdScope::Global {
        return Response::error(422, "agentBlock requires template scope");
    }
    let name = path_on_disk
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let record = CommandRecord {
        name,
        scope: if kind == CommandKind::AgentBlock {
            MdScope::Template
        } else {
            md_scope
        },
        description,
        argument_hint,
        title,
        body,
        kind,
        block: block_type,
        path: path_on_disk.to_path_buf(),
    };
    if let Err(error) = commands::save(scope, root, &record, true) {
        return Response::error(422, &error.to_string());
    }
    Response::json(200, "{\"ok\":true}")
}

/// 重命名命令文件。
fn rename_command(request: &Request, path_on_disk: &std::path::Path) -> Response {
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
    match commands::rename(path_on_disk, &new_name) {
        Ok(_) => Response::json(200, "{\"ok\":true}"),
        Err(error) => Response::error(422, &error.to_string()),
    }
}

/// 命令视图 → JSON。
fn command_view_json(view: &CommandView) -> String {
    format!(
        "{{\"name\":{},\"scope\":{},\"kind\":{},\"description\":{},\"md_scope\":{},\"title\":{},\"block_type\":{},\"body\":{}}}",
        json_string(&view.name),
        json_string(&view.scope),
        json_string(&view.kind),
        json_string(&view.description),
        json_string(&view.md_scope),
        json_string(&view.title),
        json_string(&view.block_type),
        json_string(&view.body),
    )
}

/// 配置 → JSON（键序固定）。
fn config_json(config: &Config) -> String {
    let custom_items =
        serde_json::to_string(&config.paste_custom_items).unwrap_or_else(|_| "[]".into());
    format!(
        "{{\"sidebar_width\":{},\"sidebar_min_width\":{},\"sidebar_max_width\":{},\"min_width\":{},\"min_height\":{},\"min_pane_width\":{},\"min_pane_height\":{},\"image_download_dir\":{},\"log_level\":{},\"log_payload\":{},\"web_theme\":{},\"web_language\":{},\"paste_line_threshold\":{},\"paste_custom_items\":{}}}",
        config.sidebar_width,
        config.sidebar_min_width,
        config.sidebar_max_width,
        config.min_width,
        config.min_height,
        config.min_pane_width,
        config.min_pane_height,
        json_string(&config.image_download_dir),
        json_string(&config.log_level),
        config.log_payload,
        json_string(&config.web_theme),
        json_string(&config.web_language),
        config.paste_line_threshold,
        custom_items,
    )
}

/// 粘贴/选区右键菜单元数据（内置只读项、调色板与上下限）。
fn paste_meta_json() -> String {
    use crate::config::paste::{
        BUILTIN_PASTE_ITEMS, MAX_CUSTOM_PASTE_ITEMS, MAX_PASTE_LINE_THRESHOLD,
        MIN_PASTE_LINE_THRESHOLD, PasteItemColor,
    };
    let builtins: Vec<String> = BUILTIN_PASTE_ITEMS
        .iter()
        .map(|item| {
            format!(
                "{{\"name\":{},\"color\":{},\"hex\":{}}}",
                json_string(item.name),
                json_string(item.color.as_str()),
                json_string(item.color.hex()),
            )
        })
        .collect();
    let palette: Vec<String> = PasteItemColor::ALL
        .iter()
        .map(|color| {
            format!(
                "{{\"key\":{},\"label\":{},\"hex\":{}}}",
                json_string(color.as_str()),
                json_string(color.label()),
                json_string(color.hex()),
            )
        })
        .collect();
    format!(
        "{{\"min_threshold\":{MIN_PASTE_LINE_THRESHOLD},\"max_threshold\":{MAX_PASTE_LINE_THRESHOLD},\"max_custom_items\":{MAX_CUSTOM_PASTE_ITEMS},\"builtins\":[{}],\"palette\":[{}]}}",
        builtins.join(","),
        palette.join(","),
    )
}

/// JSON 字符串转义（含控制字符）。
pub fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

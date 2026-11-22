//! Todo 类型前缀 API：内置类型、预设调色板与自定义类型的读写。
//!
//! `GET /api/todo/types` 返回内置类型、自定义类型与完整调色板；
//! `PUT /api/todo/types` 归一化并校验后原子写入 `config/todo.json`。

use serde::Deserialize;
use serde_json::json;

use super::ServiceState;
use super::handlers::{Request, Response};
use crate::config::ConfigError;
use crate::config::todo::{
    BUILTIN_TODO_TYPES, CustomTodoType, TodoTypeColor, TodoTypesConfig, load_todo_config,
    save_todo_config,
};

/// `PUT /api/todo/types` 请求体。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PutTodoTypes {
    #[serde(default)]
    custom_types: Vec<CustomTodoType>,
}

/// `/api/todo/types` 入口（token 与同源校验由 `handlers::route` 完成）。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/todo/types") => get_types(state),
        ("PUT", "/api/todo/types") => {
            let _guard = state.config_write_lock().lock().await;
            put_types(request, state)
        }
        _ => Response::error(404, "not found"),
    }
}

fn get_types(state: &ServiceState) -> Response {
    match load_todo_config(&state.todo_config_path()) {
        Ok(config) => Response::json(200, payload(&config)),
        Err(error) => Response::error(500, &error_message(&error)),
    }
}

fn put_types(request: &Request, state: &ServiceState) -> Response {
    let parsed: PutTodoTypes = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(422, &format!("malformed json: {error}")),
    };
    let config = TodoTypesConfig {
        custom_types: parsed.custom_types,
    };
    let normalized = match config.normalized() {
        Ok(normalized) => normalized,
        Err(error) => return write_error(error),
    };
    if let Err(error) = save_todo_config(&state.todo_config_path(), &normalized) {
        return write_error(error);
    }
    // 进程内 TUI：保存成功后立即推送热更新事件；接收端已退出时忽略。
    let _ = state
        .sender()
        .send(super::SettingsEvent::TodoTypesUpdated(normalized.clone()));
    Response::json(200, payload(&normalized))
}

/// 校验失败回 422（保留原始提示），IO/HOME 失败回 500。
fn write_error(error: ConfigError) -> Response {
    match error {
        ConfigError::Invalid(message) => Response::error(422, &message),
        other => Response::error(500, &other.to_string()),
    }
}

/// 读取路径的 `Invalid` 内层提示本身就是完整英文说明，避免再叠加配置前缀。
fn error_message(error: &ConfigError) -> String {
    match error {
        ConfigError::Invalid(message) => message.clone(),
        other => other.to_string(),
    }
}

fn payload(config: &TodoTypesConfig) -> String {
    let builtins = BUILTIN_TODO_TYPES
        .iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "color": entry.color.as_str(),
                "hex": entry.color.hex(),
            })
        })
        .collect::<Vec<_>>();
    let custom_types = config
        .custom_types
        .iter()
        .map(|custom| {
            json!({
                "name": custom.name,
                "color": custom.color.as_str(),
                "hex": custom.color.hex(),
            })
        })
        .collect::<Vec<_>>();
    let palette = TodoTypeColor::ALL
        .iter()
        .map(|color| {
            json!({
                "key": color.as_str(),
                "label": color.label(),
                "hex": color.hex(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "builtins": builtins,
        "customTypes": custom_types,
        "palette": palette,
    })
    .to_string()
}

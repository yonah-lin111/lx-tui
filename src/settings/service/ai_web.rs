//! AI Web 提示词注入配置 API（`GET /api/ai-web`、`PUT /api/ai-web`）。

use serde::Serialize;

use crate::config::ConfigError;
use crate::config::web::{
    AI_WEB_PROMPT_MAX_CHARS, AiWebPromptsConfig, AiWebSitePromptConfig, ai_web_config_io_lock,
    load_ai_web_prompts_or_default, save_ai_web_prompts_to,
};

use super::{Request, Response, ServiceState, SettingsEvent};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AiWebPayload<'a> {
    deepseek: &'a AiWebSitePromptConfig,
    gemini: &'a AiWebSitePromptConfig,
    grok: &'a AiWebSitePromptConfig,
    max_chars: usize,
    warning: Option<&'a str>,
}

/// `/api/ai-web` 路由分派（token 与同源写校验已由上层 `handlers::route` 完成）。
pub async fn route(request: &Request, state: &ServiceState) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/ai-web") => get_ai_web(state),
        ("PUT", "/api/ai-web") => {
            let _guard = state.config_write_lock().lock().await;
            put_ai_web(request, state)
        }
        _ => Response::error(404, "not found"),
    }
}

fn payload_json(cfg: &AiWebPromptsConfig, warning: Option<&str>) -> Result<String, String> {
    serde_json::to_string(&AiWebPayload {
        deepseek: &cfg.deepseek,
        gemini: &cfg.gemini,
        grok: &cfg.grok,
        max_chars: AI_WEB_PROMPT_MAX_CHARS,
        warning,
    })
    .map_err(|error| format!("serialize failed: {error}"))
}

fn get_ai_web(state: &ServiceState) -> Response {
    let path = state.ai_web_path();
    let (cfg, warning) = match load_ai_web_prompts_or_default(&path) {
        Ok(cfg) => (cfg, None),
        Err(error) => (AiWebPromptsConfig::default(), Some(error.to_string())),
    };
    match payload_json(&cfg, warning.as_deref()) {
        Ok(body) => Response::json(200, body),
        Err(error) => Response::error(500, &error),
    }
}

fn put_ai_web(request: &Request, state: &ServiceState) -> Response {
    let mut next: AiWebPromptsConfig = match serde_json::from_str(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return Response::error(400, &format!("malformed json: {error}")),
    };
    next.normalize();
    if let Err(error) = next.validate() {
        return Response::error(400, &error.to_string());
    }
    let path = state.ai_web_path();
    let save_res = {
        let _io_guard = ai_web_config_io_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        save_ai_web_prompts_to(&path, &next)
    };
    if let Err(error) = save_res {
        let status = match error {
            ConfigError::Invalid(_) => 400,
            ConfigError::Io(_) | ConfigError::HomeMissing => 500,
        };
        return Response::error(status, &error.to_string());
    }
    let _ = state
        .sender()
        .send(SettingsEvent::AiWebPromptsChanged(Box::new(next.clone())));
    match payload_json(&next, None) {
        Ok(body) => Response::json(200, body),
        Err(error) => Response::error(500, &error),
    }
}

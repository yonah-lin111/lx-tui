//! 统一 Web 控制台前端资源：`assets/` 下的 HTML/CSS/JS，经 `include_str!` 编译进二进制。
//!
//! `GET /`、`GET /settings`、`GET /usage`、`GET /todo` 都返回同一份 `web.html`，由前端按
//! `location.pathname` / `location.hash` 选择初始视图；`web.css` / `web.js` 提供
//! 全局外壳、共享核心与路由，`settings*.{css,js}`、`usage*.{css,js}`、`todo*.{css,js}`、
//! `theme.css` 与 `home.js` 仍按职责独立加载。所有资源自包含、无外部依赖，
//! 遵循 `docs/standards/html-assets.md`。

/// 统一 Web 控制台正文；`token` 从 `location.search` 读取，所有请求附带。
pub fn html() -> &'static str {
    include_str!("../../../assets/web.html")
}

/// 页面按已持久化的主题注入 `data-theme`，避免首屏先画默认主题再闪成玻璃主题。
///
/// 只接受 `default` / `glass`；其它值回退 `default`，与配置校验保持一致。
pub fn html_for_theme(theme: &str) -> String {
    let theme = if theme == "glass" { "glass" } else { "default" };
    html().replace("data-theme=\"default\"", &format!("data-theme=\"{theme}\""))
}

/// 静态资源：返回 `(content_type, body)`；未知路径返回 None（交由路由回 404）。
///
/// 资源不含敏感内容，故不要求 token；页面与 JSON API 仍逐请求校验。
pub fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    match path {
        "/web.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../../../assets/web.css"),
        )),
        "/web.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/web.js"),
        )),
        "/home.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../../../assets/home.css"),
        )),
        "/home_charts.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/home_charts.js"),
        )),
        "/home.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/home.js"),
        )),
        "/theme.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../../../assets/theme.css"),
        )),
        "/settings.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../../../assets/settings.css"),
        )),
        "/settings_paste.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_paste.js"),
        )),
        "/settings.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings.js"),
        )),
        "/settings_todo_types.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_todo_types.js"),
        )),
        "/settings_models.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_models.js"),
        )),
        "/settings_models_card.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_models_card.js"),
        )),
        "/settings_connect.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_connect.js"),
        )),
        "/settings_mcp.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_mcp.js"),
        )),
        "/settings_skills.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_skills.js"),
        )),
        "/settings_subagents.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_subagents.js"),
        )),
        "/settings_sandbox.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_sandbox.js"),
        )),
        "/settings_openclaw.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_openclaw.js"),
        )),
        "/usage.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../../../assets/usage.css"),
        )),
        "/usage.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/usage.js"),
        )),
        "/usage_charts.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/usage_charts.js"),
        )),
        "/todo.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../../../assets/todo.css"),
        )),
        "/todo.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/todo.js"),
        )),
        "/todo_charts.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/todo_charts.js"),
        )),
        _ => None,
    }
}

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

/// 页面按已持久化的主题与语言注入 `<html lang data-theme data-lang>`，避免首屏闪烁。
///
/// 仅接受白名单值，其它值分别回退 `default` / `en`。
pub fn html_for_page(theme: &str, lang: &str) -> String {
    let theme = if theme == "glass" { "glass" } else { "default" };
    let (html_lang, data_lang) = if lang == "zh" {
        ("zh-CN", "zh")
    } else {
        ("en", "en")
    };
    html().replace(
        "lang=\"en\" data-theme=\"default\" data-lang=\"en\"",
        &format!("lang=\"{html_lang}\" data-theme=\"{theme}\" data-lang=\"{data_lang}\""),
    )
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
        "/i18n_dict.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/i18n_dict.js"),
        )),
        "/i18n.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/i18n.js"),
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
        "/settings_md_lex.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_md_lex.js"),
        )),
        "/settings_md_editor.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_md_editor.js"),
        )),
        "/settings.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings.js"),
        )),
        "/settings_commands.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_commands.js"),
        )),
        "/settings_docs.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_docs.js"),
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
        "/settings_agents.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_agents.js"),
        )),
        "/settings_sandbox.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_sandbox.js"),
        )),
        "/settings_plan.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_plan.js"),
        )),
        "/settings_hooks_tools.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_hooks_tools.js"),
        )),
        "/settings_hooks.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_hooks.js"),
        )),
        "/settings_openclaw.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_openclaw.js"),
        )),
        "/settings_ai_web.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_ai_web.js"),
        )),
        "/settings_remote.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../../../assets/settings_remote.js"),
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

use super::tests_helpers::{body, get, request, status, write};
use super::*;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// 隔离临时目录。
fn temp_dir(name: &str) -> PathBuf {
    let unique = format!(
        "lx-tui-service-tests-{}-{}-{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

/// 启动测试服务：注入隔离的 settings.json 路径。
pub(super) async fn start(
    name: &str,
) -> (
    SettingsService,
    mpsc::UnboundedReceiver<SettingsEvent>,
    PathBuf,
) {
    let dir = temp_dir(name);
    let config_path = dir.join("settings.json");
    let user_root = dir.join("root");
    std::fs::create_dir_all(&user_root).expect("user root");
    let (sender, receiver) = mpsc::unbounded_channel();
    let service = SettingsService::start_in(sender, config_path, user_root)
        .await
        .expect("service starts");
    (service, receiver, dir)
}

#[tokio::test]
async fn page_requires_token_and_serves_self_contained_assets() {
    let (service, _events, _dir) = start("page").await;
    let port = service.port();
    let token = service.token().to_string();

    let denied = request(port, &get("/")).await;
    assert_eq!(status(&denied), 403);

    let ok = request(port, &get(&format!("/?token={token}"))).await;
    assert_eq!(status(&ok), 200);
    let html = body(&ok);
    assert!(html.contains("General"), "tabs present");
    assert!(html.contains("Commands"), "commands tab present");
    assert!(html.contains("tab-model"), "model tab present");
    assert!(html.contains("view-model"), "model view container");
    assert!(html.contains("tab-provider"), "provider tab present");
    assert!(html.contains("view-provider"), "provider view container");
    assert!(html.contains("default-model-host"), "default model host");
    assert!(html.contains("title-model-host"), "title model host");
    assert!(html.contains("title-language-host"), "title language host");
    assert!(html.contains("recap-enabled"), "recap toggle");
    assert!(html.contains("recap-model-host"), "recap model host");
    assert!(html.contains("<legend>Recap</legend>"), "recap fieldset");
    assert!(
        html.contains("<legend>Default Model</legend>")
            && html.contains("<legend>Title Generation</legend>"),
        "default model and title generation separated into distinct fieldsets"
    );
    assert!(html.contains("provider-list"), "provider list container");
    assert!(html.contains("prov-api-key"), "api key input present");
    assert!(html.contains("MCP"), "mcp tab present");
    assert!(html.contains("view-mcp"), "mcp view container");
    assert!(html.contains("Skills"), "skills tab present");
    assert!(html.contains("view-skills"), "skills view container");
    assert!(
        html.contains("id=\"skill-body\" rows=\"22\""),
        "tall skill body"
    );
    assert!(
        html.contains("type=\"password\""),
        "api key input masked by default"
    );
    assert!(
        html.contains("fetch-candidates"),
        "remote fetch candidates container"
    );
    assert!(html.contains("editor-empty"), "empty placeholder container");
    assert!(html.contains("/settings.css"), "styles linked");
    assert!(html.contains("/settings.js"), "script linked");
    assert!(!html.contains("cmd-preview"), "no preview pane");
    assert!(html.contains("id=\"view-home\""), "home view present");
    assert!(
        html.contains("home-canvas")
            && html.contains("home-lower")
            && html.contains("home-right-stack")
            && html.contains("home-logo")
            && html.contains("home-heatmap-wrap")
            && html.contains("home-tile-brand")
            && html.contains("home-tile-usage")
            && html.contains("home-tile-todo")
            && html.contains("home-tile-settings")
            && !html.contains("home-links")
            && !html.contains("Open settings →")
            && !html.contains("Open usage →")
            && !html.contains("Open todo →"),
        "home mounts the full-bleed cockpit dashboard without jump cards"
    );
    assert!(
        !html.contains("home-topbar")
            && !html.contains("home-usage-trend")
            && !html.contains("home-todo-donut")
            && !html.contains("home-settings-ratios"),
        "home no longer mounts the bloated toolbar and secondary charts"
    );
    assert!(
        html.contains("/home.css") && html.contains("/home_charts.js") && html.contains("/home.js"),
        "home assets linked"
    );
    assert!(
        html.contains("id=\"view-settings\""),
        "settings view present"
    );
    assert!(html.contains("id=\"view-usage\""), "usage view present");
    assert!(html.contains("id=\"view-todo\""), "todo view present");
    assert!(
        html.contains("/web.css") && html.contains("/web.js"),
        "web shell assets linked"
    );
    assert!(
        html.contains("id=\"web-theme-select\"") && html.contains("href=\"/theme.css\""),
        "topbar theme selector and its stylesheet are linked"
    );
    assert!(
        html.contains("class=\"web-tab-pill\""),
        "glass tab indicator is present for the spring slider"
    );
    assert!(
        !html.contains("<span>lx-tui</span>"),
        "topbar brand text removed; only the logo remains"
    );
    assert!(
        html.contains("id=\"page-loading\"") && html.contains("id=\"page-loading-label\""),
        "global view-loading overlay present"
    );
    assert!(
        html.contains("id=\"css-home\"")
            && html.contains("id=\"css-settings\"")
            && html.contains("id=\"css-usage\"")
            && html.contains("id=\"css-todo\""),
        "per-view stylesheets toggleable"
    );
    assert_eq!(
        html.matches("media=\"not all\"").count(),
        4,
        "all view stylesheets start suspended"
    );
    assert_eq!(
        html.matches("<h1").count(),
        1,
        "only the Home header has an h1"
    );
    assert!(
        html.contains("data-view=\"home\"")
            && html.contains("data-view=\"settings\"")
            && html.contains("data-view=\"usage\"")
            && html.contains("data-view=\"todo\"")
            && html.contains("href=\"#/settings\"")
            && html.contains("href=\"#/usage\"")
            && html.contains("href=\"#/todo\""),
        "topbar exposes hash-linked Home / Settings / Usage / Todo tabs"
    );
    let web_js_pos = html.find("/web.js").expect("web.js linked");
    let settings_js_pos = html.find("/settings.js").expect("settings.js linked");
    let usage_charts_pos = html.find("/usage_charts.js").expect("usage charts linked");
    let usage_js_pos = html.find("/usage.js").expect("usage.js linked");
    let todo_charts_pos = html.find("/todo_charts.js").expect("todo charts linked");
    let todo_js_pos = html.find("/todo.js").expect("todo.js linked");
    assert!(
        web_js_pos < settings_js_pos
            && usage_charts_pos < usage_js_pos
            && usage_js_pos < todo_charts_pos
            && todo_charts_pos < todo_js_pos,
        "shared core loads before the view scripts"
    );

    // 静态资源以裸路径提供（浏览器 link/script 不携带 token），且带正确 MIME。
    let css = request(port, &get("/settings.css")).await;
    assert_eq!(status(&css), 200);
    assert!(css.contains("text/css"), "css content type");
    assert!(body(&css).contains(".models-grid"), "models layout styles");
    assert!(
        body(&css).contains("#mcp-editor") && body(&css).contains("#skill-editor"),
        "mcp/skills editors participate in the flex scroll layout"
    );
    assert!(
        body(&css).contains("#skill-body"),
        "skill body height style"
    );

    let js = request(port, &get("/settings.js")).await;
    assert_eq!(status(&js), 200);
    assert!(js.contains("javascript"), "js content type");
    // 动态文本用 textContent 而非 innerHTML 拼接。
    let js_body = body(&js);
    assert!(
        js_body.contains("textContent"),
        "dynamic text via textContent"
    );
    assert!(
        !js_body.contains(".innerHTML"),
        "no innerHTML in settings js"
    );
    assert!(
        !js_body.contains("function createSelect") && !js_body.contains("function showToast"),
        "shared select/toast live in web.js"
    );
    assert!(
        js_body.contains("function initSettingsView"),
        "settings initialises lazily"
    );

    // Models 视图独立资源：加载/保存/复制/删除/远端获取与模态、思考等级入口。
    let models_js = request(port, &get("/settings_models.js")).await;
    assert_eq!(status(&models_js), 200);
    assert!(models_js.contains("javascript"), "models js content type");
    let models_js_body = body(&models_js);
    for entry in [
        "loadModels",
        "saveModels",
        "duplicateProvider",
        "deleteProvider",
        "fetchModels",
        "renderDefaultModel",
        "recapModel",
        "recapEnabled",
        "/api/models/settings",
        "/api/models/fetch",
    ] {
        assert!(models_js_body.contains(entry), "models js entry: {entry}");
    }
    assert!(
        !models_js_body.contains(".innerHTML"),
        "no innerHTML for dynamic data"
    );

    // Quick Connect 视图独立资源：双 Tab、搜索、OAuth/断连与 connect.json 保存。
    let connect_js = request(port, &get("/settings_connect.js")).await;
    assert_eq!(status(&connect_js), 200);
    assert!(connect_js.contains("javascript"), "connect js content type");
    let connect_js_body = body(&connect_js);
    for entry in [
        "switchProviderTab",
        "renderPresetList",
        "renderPresetEditor",
        "savePresetDrafts",
        "resetPresetProvider",
        "disconnectPresetProvider",
        "/api/models/connect",
        "/api/models/connect/disconnect",
        "/api/models/connect/oauth/start",
        "/api/models/connect/oauth/status",
    ] {
        assert!(connect_js_body.contains(entry), "connect js entry: {entry}");
    }
    assert!(
        !connect_js_body.contains(".innerHTML"),
        "no innerHTML in connect js"
    );
    assert!(
        html.contains("/settings_connect.js"),
        "connect script linked"
    );

    let mcp_js = request(port, &get("/settings_mcp.js")).await;
    assert_eq!(status(&mcp_js), 200);
    let mcp_js_body = body(&mcp_js);
    for entry in ["loadMcp", "saveMcpServer", "mcpProbe", "/api/mcp/"] {
        assert!(mcp_js_body.contains(entry), "mcp js entry: {entry}");
    }
    let skills_js = request(port, &get("/settings_skills.js")).await;
    assert_eq!(status(&skills_js), 200);
    let skills_js_body = body(&skills_js);
    for entry in ["loadSkills", "saveSkill", "/api/skills"] {
        assert!(skills_js_body.contains(entry), "skills js entry: {entry}");
    }
    let subagents_js = request(port, &get("/settings_subagents.js")).await;
    assert_eq!(status(&subagents_js), 200);
    let subagents_js_body = body(&subagents_js);
    for entry in [
        "loadSubagents",
        "saveSubagents",
        "/api/subagents",
        "delegationMode",
        "lockModel",
        "allowWebSearch",
        "subagents-delegation-mode",
    ] {
        assert!(
            subagents_js_body.contains(entry),
            "subagents js entry: {entry}"
        );
    }
    assert!(html.contains("subagent-lock-model"), "lock model toggle");
    assert!(
        html.contains("subagent-allow-web-search")
            && html.contains("subagent-allow-mcp")
            && html.contains("subagent-allow-skills"),
        "capability toggles"
    );

    let models_card_js = request(port, &get("/settings_models_card.js")).await;
    assert_eq!(status(&models_card_js), 200);
    assert!(
        models_card_js.contains("javascript"),
        "models card js content type"
    );
    let models_card_js_body = body(&models_card_js);
    assert!(
        models_card_js_body.contains("pricingSection")
            && models_card_js_body.contains("serializePricing"),
        "models card pricing editor wired"
    );
    assert!(
        !models_card_js_body.contains(".innerHTML"),
        "no innerHTML in models card js"
    );

    // 三个页面地址返回同一份统一 shell，且 `[WEB]` 的 URL 仍固定落在 `/`。
    let usage_denied = request(port, &get("/usage")).await;
    assert_eq!(status(&usage_denied), 403);
    let todo_denied = request(port, &get("/todo")).await;
    assert_eq!(status(&todo_denied), 403);
    assert_eq!(
        service.url(),
        format!("http://127.0.0.1:{port}/?token={token}")
    );
    assert_eq!(
        service.settings_url(),
        format!("http://127.0.0.1:{port}/?token={token}#/settings")
    );
    for path in ["/settings", "/usage", "/todo"] {
        let page = request(port, &get(&format!("{path}?token={token}"))).await;
        assert_eq!(status(&page), 200, "{path} serves the unified shell");
        assert_eq!(body(&page), html, "{path} serves the same bytes");
    }
    assert!(html.contains("/usage.css"), "usage styles linked");
    assert!(
        html.contains("/usage_charts.js") && html.contains("/usage.js"),
        "usage scripts linked"
    );
    assert!(
        html.contains("/todo.css") && html.contains("/todo_charts.js") && html.contains("/todo.js"),
        "todo assets linked"
    );
    assert!(
        html.contains("class=\"todo-controls\""),
        "todo filters render as a content toolbar"
    );
    for hook in [
        "todo-filter-status",
        "todo-filter-priority",
        "todo-search",
        "todo-summary-cards",
        "todo-chart-trend",
        "todo-chart-status",
        "todo-status-legend",
        "todo-chart-priority",
        "todo-table-container",
        "todo-pagination",
        "todo-status-spinner",
    ] {
        assert!(
            html.contains(&format!("id=\"{hook}\"")),
            "todo view hook present: {hook}"
        );
    }
    assert!(
        html.contains("class=\"usage-controls\"") && !html.contains("usage-topbar"),
        "usage filters render as a content toolbar instead of a second topbar"
    );
    for hook in [
        "summary-cards",
        "chart-trend",
        "chart-requests",
        "chart-models",
        "chart-providers",
        "chart-composition",
        "table-container",
        "logs-pagination",
        "filter-provider",
        "filter-model",
        "filter-workspace",
        "filter-session",
        "auto-refresh-filter",
        "usage-status-spinner",
    ] {
        assert!(
            html.contains(&format!("id=\"{hook}\"")),
            "usage view hook present: {hook}"
        );
    }

    let web_css = request(port, &get("/web.css")).await;
    assert_eq!(status(&web_css), 200);
    assert!(web_css.contains("text/css"), "web css content type");
    let web_css_body = body(&web_css);
    assert!(
        web_css_body.contains(".web-topbar") && !web_css_body.contains(".home-links"),
        "web shell styles present and obsolete home jump-card rules removed"
    );
    assert!(
        web_css_body.contains("color-scheme: dark"),
        "dark theme declared once in the web shell"
    );
    assert!(
        web_css_body.contains(".hidden { display: none !important; }"),
        "body-level overlays stay hidden when a view stylesheet is suspended"
    );
    assert!(
        web_css_body.contains("*::-webkit-scrollbar")
            && web_css_body.contains("scrollbar-color: var(--border-strong) transparent"),
        "all scroll containers share one scrollbar style"
    );
    assert!(
        web_css_body.contains(".page-loading") && web_css_body.contains(".skeleton"),
        "global loading bar and skeleton primitives present"
    );
    assert!(
        web_css_body.contains(".page-loading-bar")
            && web_css_body.contains(".status-spinner")
            && web_css_body.contains(".data-enter"),
        "loading bar, inline spinner and data fade primitives present"
    );
    assert!(
        web_css_body
            .contains("html:not([data-theme=\"glass\"]) .web-theme-menu .select-option.selected")
            && web_css_body.contains(
                "html:not([data-theme=\"glass\"]) .web-theme-menu .select-option.selected.active"
            ),
        "theme select keeps its Default-only option backgrounds out of Glass"
    );
    assert!(
        web_css_body.contains("prefers-reduced-motion"),
        "loading animations respect reduced motion"
    );

    let theme_css = request(port, &get("/theme.css")).await;
    assert_eq!(status(&theme_css), 200);
    assert!(theme_css.contains("text/css"), "theme css content type");
    let theme_css_body = body(&theme_css);
    assert!(
        theme_css_body.contains("html[data-theme=\"glass\"]")
            && theme_css_body.contains("--glass-blur")
            && theme_css_body.contains(".web-topbar"),
        "glass theme is scoped to the data-theme attribute"
    );
    assert!(
        theme_css_body.contains("backdrop-filter"),
        "glass surfaces use backdrop blur"
    );
    assert!(
        theme_css_body.contains(".web-tab-pill")
            && theme_css_body.contains(".seg-pill")
            && theme_css_body.contains("--spring-ease")
            && theme_css_body.contains("@keyframes glass-view-in")
            && !theme_css_body.contains("glass-leave"),
        "glass tab pill and instant cross-view fade present"
    );
    assert!(
        theme_css_body.contains("html[data-theme=\"glass\"] .range-group")
            && theme_css_body.contains("html[data-theme=\"glass\"] .provider-tabs"),
        "small segmented controls share the glass pill treatment"
    );
    assert!(
        theme_css_body.contains("nav.side .seg-pill")
            && theme_css_body.contains("width: calc(100% - 16px)"),
        "settings side nav uses a vertical pill without horizontal overflow"
    );
    assert!(
        theme_css_body.contains(".select-menu .seg-pill")
            && theme_css_body.contains(".provider-list .seg-pill")
            && theme_css_body.contains(".command-list .seg-pill"),
        "select menus and settings lists reuse the vertical pill"
    );

    let web_js = request(port, &get("/web.js")).await;
    assert_eq!(status(&web_js), 200);
    assert!(web_js.contains("javascript"), "web js content type");
    let web_js_body = body(&web_js);
    for entry in ["function viewFromLocation", "function showView", "bootWeb"] {
        assert!(web_js_body.contains(entry), "web js entry: {entry}");
    }
    for entry in [
        "function showPageLoading",
        "function hidePageLoading",
        "function resetPageLoading",
        "function initWebTheme",
        "function applyWebTheme",
        "function syncSegmentPills",
        "function initSegmentPills",
        "function settleViewTransitions",
    ] {
        assert!(web_js_body.contains(entry), "web js entry: {entry}");
    }
    assert!(
        web_js_body.contains("pointerover") && web_js_body.contains("pointerleave"),
        "segmented pills preview the hovered item"
    );
    assert!(
        web_js_body.contains(
            "setSegmentPreview(group, config, 'hover', segmentItemOf(group, config, event.target));"
        ) && !web_js_body.contains("if (item) { setSegmentPreview(group, config, 'hover'"),
        "hovering non-item areas clears the pill preview"
    );
    assert!(
        web_js_body.contains("nav.side") && web_js_body.contains("vertical: true"),
        "settings side nav is registered as a vertical segmented group"
    );
    assert!(
        web_js_body.contains("SELECT_MENU_CONFIG")
            && web_js_body.contains(".provider-list")
            && web_js_body.contains(".command-list"),
        "select menus and settings lists reuse the vertical segmented group"
    );
    assert!(
        web_js_body.contains("target.offsetTop") && web_js_body.contains("childList: true"),
        "vertical pills measure layout positions and remount after list rerenders"
    );
    assert!(
        web_js_body.contains("glass-enter") && !web_js_body.contains("glass-leave"),
        "view switching fades the new view without keeping the old one mounted"
    );
    assert!(
        web_js_body.contains("web_theme") && web_js_body.contains("/api/config"),
        "theme selection persists through the config API"
    );
    assert!(
        web_js_body.contains("function createSelect") && web_js_body.contains("function showToast"),
        "shared select/toast live in web.js"
    );
    assert!(
        !web_js_body.contains(".innerHTML"),
        "no innerHTML in web js"
    );

    let home_css = request(port, &get("/home.css")).await;
    assert_eq!(status(&home_css), 200);
    assert!(home_css.contains("text/css"), "home css content type");
    let home_css_body = body(&home_css);
    assert!(
        home_css_body.contains(".home-canvas")
            && home_css_body.contains(".home-lower")
            && home_css_body.contains(".home-right-stack")
            && home_css_body.contains("--home-heat-4")
            && home_css_body.contains(".home-heatmap-svg")
            && home_css_body.contains(".chart-tooltip"),
        "home css defines the full-bleed canvas, asymmetric lower mosaic, heatmap palette, and tooltip styles"
    );
    assert!(
        !home_css_body.contains(".home-mid-grid") && !home_css_body.contains(".home-kpi"),
        "home css drops the previous heavyweight dashboard rules"
    );

    let home_charts_js = request(port, &get("/home_charts.js")).await;
    assert_eq!(status(&home_charts_js), 200);
    assert!(
        home_charts_js.contains("javascript"),
        "home charts js content type"
    );
    let home_charts_body = body(&home_charts_js);
    assert!(
        home_charts_body.contains("function homeRenderHeatmap")
            && home_charts_body.contains("cell = 20")
            && !home_charts_body.contains("function homeRenderTodoDonut")
            && !home_charts_body.contains("function homeRenderSettingsVisuals")
            && !home_charts_body.contains(".innerHTML"),
        "home charts js keeps only the full-width heatmap renderer without innerHTML"
    );

    let home_js = request(port, &get("/home.js")).await;
    assert_eq!(status(&home_js), 200);
    assert!(home_js.contains("javascript"), "home js content type");
    let home_js_body = body(&home_js);
    assert!(
        home_js_body.contains("/api/home")
            && home_js_body.contains("todoFocusFromHome")
            && home_js_body.contains("usageFocusDateFromHome")
            && home_js_body.contains("home-todo-list")
            && home_js_body.contains("home-usage-cost")
            && home_js_body.contains("home-settings-health"),
        "home dashboard reads /api/home and supports drill-down to Todo and Usage"
    );
    assert!(
        !home_js_body.contains(".innerHTML"),
        "no innerHTML in home js"
    );

    let usage_css = request(port, &get("/usage.css")).await;
    assert_eq!(status(&usage_css), 200);
    assert!(usage_css.contains("text/css"), "usage css content type");
    let usage_css_body = body(&usage_css);
    assert!(
        usage_css_body.contains(".action-status")
            && !usage_css_body.contains("min-width: calc(16ch + 30px)"),
        "usage status width follows its label"
    );

    let usage_js = request(port, &get("/usage.js")).await;
    assert_eq!(status(&usage_js), 200);
    assert!(usage_js.contains("javascript"), "usage js content type");
    let usage_js_body = body(&usage_js);
    assert!(
        !usage_js_body.contains(".innerHTML"),
        "no innerHTML in usage js"
    );
    assert!(
        !usage_js_body.contains("function createSelect")
            && !usage_js_body.contains("function showToast"),
        "shared select/toast live in web.js"
    );
    assert!(
        usage_js_body.contains("function initUsageView"),
        "usage initialises lazily"
    );
    assert!(
        usage_js_body.contains("function renderUsageSkeleton"),
        "usage paints a stable first-load skeleton"
    );

    let usage_charts_js = request(port, &get("/usage_charts.js")).await;
    assert_eq!(status(&usage_charts_js), 200);
    assert!(
        usage_charts_js.contains("javascript"),
        "usage charts js content type"
    );
    let usage_charts_js_body = body(&usage_charts_js);
    assert!(
        !usage_charts_js_body.contains(".innerHTML"),
        "no innerHTML in usage charts js"
    );

    let todo_css = request(port, &get("/todo.css")).await;
    assert_eq!(status(&todo_css), 200);
    assert!(todo_css.contains("text/css"), "todo css content type");
    let todo_css_body = body(&todo_css);
    assert!(
        todo_css_body.contains(".action-status")
            && !todo_css_body.contains("min-width: calc(16ch + 30px)"),
        "todo status width follows its label"
    );

    let todo_charts_js = request(port, &get("/todo_charts.js")).await;
    assert_eq!(status(&todo_charts_js), 200);
    assert!(
        todo_charts_js.contains("javascript"),
        "todo charts js content type"
    );
    let todo_charts_js_body = body(&todo_charts_js);
    assert!(
        !todo_charts_js_body.contains(".innerHTML"),
        "no innerHTML in todo charts js"
    );

    let todo_js = request(port, &get("/todo.js")).await;
    assert_eq!(status(&todo_js), 200);
    assert!(todo_js.contains("javascript"), "todo js content type");
    let todo_js_body = body(&todo_js);
    assert!(
        !todo_js_body.contains(".innerHTML"),
        "no innerHTML in todo js"
    );
    assert!(
        !todo_js_body.contains("function createSelect")
            && !todo_js_body.contains("function showToast"),
        "shared select/toast live in web.js"
    );
    assert!(
        todo_js_body.contains("function initTodoView"),
        "todo initialises lazily"
    );
    assert!(
        todo_js_body.contains("function renderTodoSkeleton"),
        "todo paints a stable first-load skeleton"
    );
    assert!(
        todo_js_body.contains("function todoFocusFromHome")
            && todo_js_body.contains("todoState.rangePreset = 'all'"),
        "home rows open the todo view filtered to the selected text"
    );
    assert!(
        todo_js_body.contains("/api/todo/overview") && todo_js_body.contains("/api/todo/items"),
        "todo controller targets its own APIs"
    );

    // 全部资源均无外部引用。
    for (name, text) in [
        ("html", html),
        ("css", body(&css)),
        ("js", js_body),
        ("models_js", models_js_body),
        ("models_card_js", models_card_js_body),
        ("connect_js", connect_js_body),
        ("mcp_js", mcp_js_body),
        ("skills_js", skills_js_body),
        ("subagents_js", subagents_js_body),
        ("web_css", web_css_body),
        ("theme_css", theme_css_body),
        ("web_js", web_js_body),
        ("usage_css", usage_css_body),
        ("usage_js", usage_js_body),
        ("usage_charts_js", usage_charts_js_body),
        ("todo_css", todo_css_body),
        ("todo_charts_js", todo_charts_js_body),
        ("todo_js", todo_js_body),
        ("home_js", home_js_body),
    ] {
        assert!(
            !text.contains("https://"),
            "{name} has no external resources"
        );
        assert!(
            !text.contains("http://"),
            "{name} has no external resources"
        );
    }
    service.shutdown();
}

#[tokio::test]
async fn unknown_asset_is_not_found() {
    let (service, _events, _dir) = start("asset-404").await;
    let token = service.token().to_string();
    // 非白名单路径不享受静态放行：无 token 先被拒绝。
    let denied = request(service.port(), &get("/settings.map")).await;
    assert_eq!(status(&denied), 403);
    // 带 token 时落到正常路由，未知路径回 404。
    let response = request(
        service.port(),
        &get(&format!("/settings.map?token={token}")),
    )
    .await;
    assert_eq!(status(&response), 404);
    service.shutdown();
}

#[tokio::test]
async fn page_locks_viewport_and_avoids_extra_scrollbars() {
    let (service, _events, _dir) = start("page-layout").await;
    let web_css = body(&request(service.port(), &get("/web.css")).await).to_string();
    let response = request(service.port(), &get("/settings.css")).await;
    assert_eq!(status(&response), 200);
    let css = body(&response);

    // 根容器锁定视口高度，永不出现根滚动条（统一外壳在 web.css）。
    assert!(
        web_css.contains("html, body { height: 100%; }"),
        "viewport height locked"
    );
    assert!(web_css.contains("overflow: hidden"), "body overflow hidden");
    // 宽屏时命令网格的行高被视口约束，滚动只发生在栏内。
    assert!(
        css.contains("grid-template-rows: minmax(0, 1fr)"),
        "wide grid rows bounded by viewport"
    );
    assert!(
        css.contains("grid-template-rows: max-content max-content"),
        "narrow stacked grid sizes rows to content and scrolls inside"
    );
    // 左栏列表独立滚动但隐藏滚动条；其余滚动容器统一走 web.css 的细滚动条。
    assert!(
        css.contains(".command-list::-webkit-scrollbar { display: none; }"),
        "left list scrollbar hidden"
    );
    assert!(
        web_css.contains("*::-webkit-scrollbar { width: 8px; height: 8px; }")
            && web_css.contains("scrollbar-width: thin"),
        "shared scrollbar style"
    );
    // 左栏条目两行排版：第一行斜杠+名称，第二行 tag 与名称左对齐。
    assert!(
        css.contains(".nav-item { display: grid; grid-template-columns: auto minmax(0, 1fr);"),
        "command items stack name over tag"
    );
    assert!(
        css.contains(".nav-item .tag { grid-column: 2; grid-row: 2;"),
        "tag on second line aligned to name"
    );
    // 所有容器/控件/卡片移除圆角（直角），仅三处状态小圆点保留 border-radius: 50%（侧栏未保存点、顶栏状态点、命令未保存点）。
    assert_eq!(
        css.matches("border-radius").count(),
        3,
        "only three status dots keep border-radius"
    );
    assert_eq!(
        css.matches("border-radius: 50%").count(),
        3,
        "all three remaining border-radius rules are circular status dots"
    );
    service.shutdown();
}

#[tokio::test]
async fn models_page_scrolls_and_uses_shared_select_toast() {
    let (service, _events, _dir) = start("page-models-ui").await;
    let port = service.port();
    let token = service.token().to_string();
    let html = body(&request(port, &get(&format!("/?token={token}"))).await).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let web_css = body(&request(port, &get("/web.css")).await).to_string();
    let js = body(&request(port, &get("/settings.js")).await).to_string();
    let web_js = body(&request(port, &get("/web.js")).await).to_string();
    let models_js = body(&request(port, &get("/settings_models.js")).await).to_string();
    assert!(
        html.contains("/settings.js") && html.contains("/settings_models.js"),
        "scripts linked"
    );

    // 右栏被视口高度约束，模型很多时编辑容器内出现可见滚动条。
    assert!(
        css.contains(".models-grid { display: grid; flex: 1 1 auto; min-height: 0;"),
        "models grid bounded by viewport"
    );
    assert!(
        web_css.contains("*::-webkit-scrollbar-thumb")
            && web_css.contains("*::-webkit-scrollbar-thumb:hover"),
        "shared scrollbar thumb visible"
    );
    // 左侧列表与右侧内容卡之间是可拖拽分隔条；四个列表各自记住宽度。
    for id in [
        "models-resizer",
        "mcp-resizer",
        "skill-resizer",
        "subagent-resizer",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "list resizer present: {id}"
        );
    }
    assert!(css.contains(".models-resizer"), "models resizer styled");
    assert!(
        css.contains("--models-list-width, 220px"),
        "models list width variable wired"
    );
    assert!(
        js.contains("mcp-resizer") && js.contains("subagent-resizer"),
        "all list resizers wired"
    );

    // 页面上不再有原生下拉，全部换成全局 select 组件挂载点。
    for id in [
        "cmd-filter-select",
        "cmd-scope-select",
        "cmd-kind-select",
        "cmd-md-scope-select",
        "cmd-block-type-select",
        "prov-type-host",
        "default-model-host",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "select mount: {id}");
    }
    assert!(!html.contains("<select"), "no native select left");

    // 全局 toast 与自绘 select：行为在 web.js，toast 样式在 web.css，select 视觉留在 settings.css。
    assert!(web_js.contains("function showToast"), "toast component");
    assert!(web_js.contains("function createSelect"), "select component");
    assert!(web_css.contains(".toast-host"), "toast host styles");
    assert!(css.contains(".select-menu"), "select menu styles");
    // 黑灰分层：色板走变量，悬浮层（toast / select 菜单）比卡片更亮并带阴影层级。
    assert!(
        web_css.contains("--bg: #0f0f0f"),
        "page uses dark gray base"
    );
    assert!(
        web_css.contains("--overlay: #272727"),
        "overlay tone defined"
    );
    assert!(
        css.contains(".select-menu { position: fixed; z-index: var(--z-menu);"),
        "select menu is an elevated fixed layer"
    );
    assert!(
        web_css.contains("--z-toast: 1000") && web_css.contains("--z-menu: 60"),
        "toast stacks above menus"
    );
    // 菜单内选项高亮必须比菜单底色更亮，否则 hover/选中在悬浮层上不可见。
    assert!(
        web_css.contains("--option-hover: #575757")
            && web_css.contains("--option-selected: #666666"),
        "option highlight tones above overlay"
    );
    assert!(
        css.contains(
            ".select-option:hover, .select-option.active { background: var(--option-hover); color: #fff; }"
        ),
        "option hover uses elevated tone"
    );
    assert!(
        css.contains("background: var(--option-selected); color: #fff; font-weight: 600;"),
        "selected option marked by tone and weight"
    );
    // 选中项只靠底色 + 字重区分，不再加左侧竖条。
    assert!(
        !css.contains(".select-option.selected::before"),
        "no selected left bar"
    );
    assert!(
        css.contains(".select-option.selected:hover, .select-option.selected.active"),
        "selected keeps tone while hovered"
    );

    // 模态勾选与思考等级编辑入口（Models 视图资源）。
    assert!(
        models_js.contains("INPUT_MODALITIES") && models_js.contains("OUTPUT_MODALITIES"),
        "modality options"
    );
    assert!(
        models_js.contains("Thinking variants"),
        "thinking variants editor"
    );
    assert!(models_js.contains("VARIANT_PRESETS"), "thinking presets");
    assert!(models_js.contains("reasoningEffort"), "OpenAI preset wired");

    // 全局内存草稿 + 视图操作条统一保存 + 未保存状态。
    assert!(models_js.contains("modelsDraft"), "global draft");
    assert!(models_js.contains("modelsBaseline"), "reset baseline");
    assert!(
        models_js.contains("buildPayload"),
        "single save builds full payload"
    );
    assert!(
        js.contains("createActionBar"),
        "shared action bar component"
    );
    assert!(js.contains("Unsaved changes"), "dirty indicator");
    // provider 启停改为编辑卡内复选框，列表行不再有圆点。
    assert!(
        html.contains("id=\"prov-enabled\""),
        "provider enable checkbox"
    );
    assert!(!css.contains(".prov-toggle"), "no toggle dot styles");
    // API key 明文查看：小眼睛按钮 + 切换逻辑。
    assert!(html.contains("id=\"prov-key-reveal\""), "key reveal button");
    assert!(models_js.contains("Show API key"), "reveal labels wired");
    // 已移除 Clear stored key 复选框与 key 状态行；key 由 GET 直接回传编辑。
    assert!(!html.contains("prov-clear-key"), "no clear-key checkbox");
    assert!(!html.contains("prov-key-state"), "no key state line");
    assert!(!html.contains("Clear stored key"), "no clear-key label");
    assert!(
        models_js.contains("provider.apiKey"),
        "key round-trips via API"
    );
    // toast 顶部居中，并让出全局顶栏高度。
    assert!(
        web_css.contains("left: 50%; top: calc(var(--web-topbar-height) + 12px);"),
        "toast anchored below the global topbar"
    );
    service.shutdown();
}

#[tokio::test]
async fn page_header_actions_fill_width_and_resizers() {
    let (service, _events, _dir) = start("page-resize").await;
    let port = service.port();
    let token = service.token().to_string();
    let html = body(&request(port, &get(&format!("/?token={token}"))).await).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let js = body(&request(port, &get("/settings.js")).await).to_string();

    // 保存入口统一到每个视图标题行右侧的全局操作条；页面内不再有独立保存按钮。
    for id in [
        "actions-general",
        "actions-commands",
        "actions-model",
        "actions-provider",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "action bar host: {id}"
        );
    }
    assert!(!html.contains("saveCommand()"), "no per-editor save button");
    assert!(!html.contains("saveConfig()"), "no general save button");
    assert!(!html.contains("saveModels()"), "no models save button");
    assert!(
        css.contains(".action-status") && css.contains(".status-dot"),
        "action bar status styles"
    );
    assert!(
        !css.contains("min-width: calc(15ch + 30px)"),
        "settings status width follows its label"
    );
    // 编辑器头部保留标题与字段。
    let legend = html.find("id=\"editor-legend\"").expect("legend present");
    let first_field = html.find("id=\"cmd-name\"").expect("name field present");
    assert!(legend < first_field, "editor head above fields");

    // 内容撑满：不再有 max-width 上限。
    assert!(
        !css.contains("max-width: 1440px"),
        "main fills available width"
    );

    // 两个拖拽分隔条与钳制常量。
    assert!(
        html.contains("id=\"side-resizer\""),
        "sidebar resizer present"
    );
    assert!(
        html.contains("id=\"cmd-resizer\""),
        "command list resizer present"
    );
    assert!(css.contains("cursor: col-resize"), "resize cursor styled");
    assert!(
        css.contains("--cmd-list-width, 220px"),
        "command list width variable wired"
    );
    assert!(
        js.contains("pointerdown"),
        "drag handled via pointer events"
    );
    assert!(
        js.contains("LIST_MAX_WIDTH = 560"),
        "list width clamp present"
    );
    // 编辑器字段两列排布，窄屏回落单列。
    assert!(
        css.contains("grid-template-columns: repeat(2, minmax(0, 1fr))"),
        "editor fields two per row"
    );
    assert!(
        css.contains(".field-grid { grid-template-columns: 1fr; }"),
        "editor fields collapse to one column when narrow"
    );
    service.shutdown();
}

#[tokio::test]
async fn page_editor_supports_rename_flow() {
    let (service, _events, _dir) = start("page-rename").await;
    let port = service.port();
    let token = service.token().to_string();

    // HTML/JS 层：Name 输入不再被禁用；保存时先调 rename 再 PUT。
    let page = request(port, &get(&format!("/?token={token}"))).await;
    assert_eq!(status(&page), 200);
    let html = body(&page).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let js = body(&request(port, &get("/settings.js")).await).to_string();
    let name_start = html.find("id=\"cmd-name\"").expect("name input present");
    let tag_start = html[..name_start].rfind('<').expect("input tag start");
    let tag_end = name_start + html[name_start..].find('>').expect("input tag end");
    let name_tag = &html[tag_start..=tag_end];
    assert!(
        !name_tag.contains("disabled"),
        "name input never disabled: {name_tag}"
    );
    assert!(!css.contains(".disabled"), "no disabled styling");
    assert!(js.contains("'/rename'"), "rename endpoint wired");
    assert!(
        js.contains("JSON.stringify({to: name})"),
        "rename payload wired"
    );

    // 协议层：复刻前端保存序列（先 rename 后 PUT 新路径），内容跟随新名。
    let origin = Some(format!("http://127.0.0.1:{port}"));
    let payload = "{\"description\":\"d\",\"md_scope\":\"global\",\"body\":\"first\"}";
    let created = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/alpha?token={token}"),
            payload,
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&created), 200, "{created}");
    let renamed = request(
        port,
        &write(
            "POST",
            &format!("/api/commands/user/agentMD/alpha/rename?token={token}"),
            "{\"to\":\"beta\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&renamed), 200, "{renamed}");
    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/beta?token={token}"),
            "{\"description\":\"d\",\"md_scope\":\"global\",\"body\":\"second\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    let state = request(port, &get(&format!("/api/state?token={token}"))).await;
    let state_body = body(&state);
    assert!(state_body.contains("\"name\":\"beta\""), "{state_body}");
    assert!(!state_body.contains("\"name\":\"alpha\""), "{state_body}");
    assert!(state_body.contains("second"), "{state_body}");

    // 改到已存在的名字必须失败，主流程因此不会覆盖另一条命令。
    let created = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/gamma?token={token}"),
            payload,
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&created), 200, "{created}");
    let conflict = request(
        port,
        &write(
            "POST",
            &format!("/api/commands/user/agentMD/beta/rename?token={token}"),
            "{\"to\":\"gamma\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&conflict), 422, "{conflict}");
    let state = request(port, &get(&format!("/api/state?token={token}"))).await;
    assert!(body(&state).contains("\"name\":\"beta\""), "beta kept");
    service.shutdown();
}

#[tokio::test]
async fn command_crud_over_http_and_snapshot() {
    let (service, mut events, _dir) = start("commands").await;
    let port = service.port();
    let token = service.token().to_string();
    let save_url = format!("/api/commands/user/agentMD/review?token={token}");
    let payload = "{\"description\":\"review diff\",\"md_scope\":\"template\",\"body\":\"# Review\\ncheck it\"}";
    let saved = request(
        port,
        &write(
            "PUT",
            &save_url,
            payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::CommandsChanged) => {}
        other => panic!("expected CommandsChanged, got {other:?}"),
    }

    // 保存后无需 TUI 推送：服务端已按磁盘刷新快照。
    let state = request(service.port(), &get(&format!("/api/state?token={token}"))).await;
    assert!(
        body(&state).contains("\"name\":\"review\""),
        "{}",
        body(&state)
    );

    // 非法名与保留名被拒绝。
    let bad = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/..%2Fescape?token={token}"),
            payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert!(status(&bad) == 400 || status(&bad) == 404, "{bad}");
    let reserved = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentMD/add?token={token}"),
            payload,
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&reserved), 400);

    // 重命名与删除。
    let renamed = request(
        port,
        &write(
            "POST",
            &format!("/api/commands/user/agentMD/review/rename?token={token}"),
            "{\"to\":\"review2\"}",
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&renamed), 200, "{renamed}");
    let deleted = request(
        port,
        &write(
            "DELETE",
            &format!("/api/commands/user/agentMD/review2?token={token}"),
            "",
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&deleted), 200, "{deleted}");
    let missing = request(
        port,
        &write(
            "DELETE",
            &format!("/api/commands/user/agentMD/review2?token={token}"),
            "",
            Some(&format!("http://127.0.0.1:{port}")),
        ),
    )
    .await;
    assert_eq!(status(&missing), 404);
    // 删除后无需 TUI 推送：快照同步移除。
    let after = request(service.port(), &get(&format!("/api/state?token={token}"))).await;
    assert!(
        !body(&after).contains("\"name\":\"review\""),
        "{}",
        body(&after)
    );
    service.shutdown();
}

#[tokio::test]
async fn oversized_body_is_rejected_and_service_survives() {
    let (service, _events, _dir) = start("oversize").await;
    let port = service.port();
    let token = service.token().to_string();
    let huge = "x".repeat(MAX_BODY_BYTES + 1);
    let raw = format!(
        "PUT /api/commands/user/agentMD/huge?token={token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{huge}",
        huge.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let _ = stream.write_all(raw.as_bytes()).await;
    let mut out = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_string(&mut out)).await;
    if !out.is_empty() {
        assert_ne!(status(&out), 200);
    }
    // 服务仍可响应正常请求。
    let alive = request(port, &get(&format!("/?token={token}"))).await;
    assert_eq!(status(&alive), 200);
    service.shutdown();
}

#[tokio::test]
async fn shutdown_stops_listening() {
    let (service, _events, _dir) = start("shutdown").await;
    let port = service.port();
    service.shutdown();
    let mut closed = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            closed = true;
            break;
        }
    }
    assert!(closed, "listener stops after shutdown");
}

#[tokio::test]
async fn agent_block_supple_type_round_trips_over_http() {
    let (service, _events, _dir) = start("commands-supple").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = Some(format!("http://127.0.0.1:{port}"));
    let url = format!("/api/commands/user/agentBlock/note?token={token}");
    let payload = "{\"description\":\"n\",\"md_scope\":\"template\",\"block_type\":\"supple\",\"title\":\"T\",\"body\":\"+++ note --start\\nx\\n+++ note --end\"}";
    let saved = request(port, &write("PUT", &url, payload, origin.as_deref())).await;
    assert_eq!(status(&saved), 200, "{saved}");

    let state = request(port, &get(&format!("/api/state?token={token}"))).await;
    let body = body(&state);
    assert!(body.contains("\"block_type\":\"supple\""), "{body}");

    // 非法 block_type 被拒绝。
    let bad = request(
        port,
        &write(
            "PUT",
            &format!("/api/commands/user/agentBlock/bad?token={token}"),
            "{\"body\":\"x\",\"block_type\":\"bogus\"}",
            origin.as_deref(),
        ),
    )
    .await;
    assert_eq!(status(&bad), 422, "{bad}");
    service.shutdown();
}

#[tokio::test]
async fn mcp_api_desensitizes_tokens_and_keeps_existing_secret() {
    let (service, _events, _dir) = start("mcp-api").await;
    let port = service.port();
    let token = service.token().to_string();
    let root = service.user_root_for_tests();
    let project_root = root.join("project");
    std::fs::create_dir_all(&project_root).expect("project");
    service.set_projects(vec![ProjectView {
        scope: crate::platform::path_text::scope_dir_name(&project_root).expect("scope"),
        root: project_root,
        name: "project".into(),
        trusted: true,
    }]);
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(
        config_dir.join("mcp.json"),
        r#"{"mcp":{"servers":{"github":{"enabled":true,"transport":"http","url":"https://mcp.example/mcp","auth":"bearer","bearer_token":"secret-token"}}}}"#,
    )
    .expect("write mcp");

    let response = request(port, &get(&format!("/api/mcp?token={token}"))).await;
    assert_eq!(status(&response), 200, "{response}");
    let body = body(&response);
    assert!(
        !body.contains("secret-token"),
        "token must not be returned: {body}"
    );
    assert!(
        body.contains("\"bearer_token\":true"),
        "secret flag: {body}"
    );
    assert!(body.contains("\"scope\":\"user\""), "scope: {body}");

    // 空串表示保留原 token。
    let put = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/user/github?token={token}"),
            r#"{"enabled":true,"transport":"http","url":"https://mcp.example/mcp","auth":"bearer","bearer_token":""}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put), 200, "{put}");
    let saved = std::fs::read_to_string(config_dir.join("mcp.json")).expect("read mcp");
    assert!(saved.contains("secret-token"), "token kept: {saved}");

    // 切到 auth=none 时必须清掉旧的 bearer 字段，否则校验会报二选一冲突。
    let switch = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/user/github?token={token}"),
            r#"{"enabled":true,"transport":"http","url":"https://mcp.example/mcp","auth":"none"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&switch), 200, "{switch}");
    let saved = std::fs::read_to_string(config_dir.join("mcp.json")).expect("read mcp");
    assert!(!saved.contains("secret-token"), "token cleared: {saved}");
    service.shutdown();
}

#[tokio::test]
async fn mcp_project_scope_requires_trust_and_known_scope() {
    let (service, _events, _dir) = start("mcp-scope").await;
    let port = service.port();
    let token = service.token().to_string();
    let root = service.user_root_for_tests();
    let project_root = root.join("untrusted");
    std::fs::create_dir_all(&project_root).expect("project");
    let scope = crate::platform::path_text::scope_dir_name(&project_root).expect("scope");
    service.set_projects(vec![ProjectView {
        scope: scope.clone(),
        root: project_root,
        name: "project".into(),
        trusted: false,
    }]);
    let put = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/{scope}/x?token={token}"),
            r#"{"enabled":true,"transport":"stdio","command":"true"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put), 403, "{put}");

    let unknown = request(
        port,
        &write(
            "PUT",
            &format!("/api/mcp/nope/x?token={token}"),
            r#"{"enabled":true,"transport":"stdio","command":"true"}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&unknown), 404, "{unknown}");
    service.shutdown();
}

#[tokio::test]
async fn skills_api_lists_creates_disables_and_deletes() {
    let (service, _events, _dir) = start("skills-api").await;
    let port = service.port();
    let token = service.token().to_string();
    let root = service.user_root_for_tests();

    let put = request(
        port,
        &write(
            "PUT",
            &format!("/api/skills/user/demo?token={token}"),
            r##"{"description":"Do demo things","body":"# Demo\n"}"##,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put), 200, "{put}");
    let path = root.join("skills").join("demo").join("SKILL.md");
    assert!(path.is_file(), "skill written");

    let list = request(port, &get(&format!("/api/skills?token={token}"))).await;
    assert_eq!(status(&list), 200, "{list}");
    let listing = body(&list);
    assert!(listing.contains("\"name\":\"demo\""), "{listing}");
    assert!(listing.contains("\"editable\":true"), "{listing}");

    let canonical = std::fs::canonicalize(&path).expect("canonical");
    let disabled = request(
        port,
        &write(
            "PUT",
            &format!("/api/skills/enabled?token={token}"),
            &format!("{{\"path\":\"{}\",\"enabled\":false}}", canonical.display()),
            None,
        ),
    )
    .await;
    assert_eq!(status(&disabled), 200, "{disabled}");
    let config = std::fs::read_to_string(root.join("config").join("skills.json")).expect("config");
    assert!(config.contains("demo"), "{config}");

    let detail = request(
        port,
        &get(&format!(
            "/api/skills/detail?path={}&token={token}",
            canonical.display()
        )),
    )
    .await;
    assert_eq!(status(&detail), 200, "{detail}");
    assert!(body(&detail).contains("# Demo"), "{detail}");

    let delete = request(
        port,
        &write(
            "DELETE",
            &format!("/api/skills/user/demo?token={token}"),
            "{}",
            None,
        ),
    )
    .await;
    assert_eq!(status(&delete), 200, "{delete}");
    assert!(!path.exists(), "skill deleted");
    service.shutdown();
}

#[tokio::test]
async fn subagents_api_crud_and_events() {
    let (service, mut events, _dir) = start("subagents-api").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let url = format!("/api/subagents?token={token}");

    let list = request(port, &get(&url)).await;
    assert_eq!(status(&list), 200, "{list}");
    let listing = body(&list);
    for entry in [
        "\"maxConcurrent\"",
        "\"maxDepth\"",
        "\"defaultMaxTokens\"",
        "\"defaults\"",
        "Turing",
    ] {
        assert!(listing.contains(entry), "listing: {entry}");
    }

    let saved = request(
        port,
        &write("PUT", &url, r#"{"maxConcurrent":2}"#, Some(&origin)),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => assert_eq!(section.max_concurrent, 2),
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let created = request(
        port,
        &write(
            "POST",
            &format!("/api/subagents/roles?token={token}"),
            r#"{"name":"reviewer","baseRole":"explorer","description":"Review code.","systemPrompt":"You review code.","nicknameCandidates":["Ada"]}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&created), 200, "{created}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(section.max_concurrent, 2);
            assert_eq!(section.roles.len(), 1);
            assert_eq!(section.roles[0].name, "reviewer");
            assert_eq!(section.roles[0].nickname_candidates, ["Ada"]);
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let reset = request(
        port,
        &write(
            "DELETE",
            &format!("/api/subagents/builtins/explorer?token={token}"),
            "",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&reset), 200, "{reset}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert!(section.builtins.explorer.is_empty());
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let after = request(port, &get(&url)).await;
    let saved = body(&after);
    assert!(saved.contains("\"maxConcurrent\":2"), "{saved}");
    assert!(saved.contains("\"name\":\"reviewer\""), "{saved}");
    service.shutdown();
}

#[tokio::test]
async fn subagents_monitor_override_capabilities_and_delegation_mode() {
    let (service, mut events, _dir) = start("subagents-monitor-mode").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let url = format!("/api/subagents?token={token}");

    let listing = body(&request(port, &get(&url)).await).to_string();
    assert!(listing.contains("\"delegationMode\":\"auto\""), "{listing}");
    assert!(listing.contains("\"monitor\""), "{listing}");
    assert!(listing.contains("\"baseRole\":\"monitor\""), "{listing}");

    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents/builtins/monitor?token={token}"),
            r#"{"description":"Watch long builds.","lockModel":true,"allowWebSearch":false,"allowMcp":false,"allowSkills":true}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            let monitor = &section.builtins.monitor;
            assert!(monitor.lock_model);
            assert!(!monitor.capabilities.allow_web_search);
            assert!(!monitor.capabilities.allow_mcp);
            assert!(monitor.capabilities.allow_skills);
            assert_eq!(monitor.description.as_deref(), Some("Watch long builds."));
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let settings = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents/settings?token={token}"),
            r#"{"delegationMode":"proactive"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&settings), 200, "{settings}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(
                section.delegation_mode,
                crate::config::subagents::DelegationMode::Proactive
            );
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let full = request(
        port,
        &write(
            "PUT",
            &url,
            r#"{"maxConcurrent":3,"delegationMode":"explicit","builtins":{"explorer":{"lockModel":true,"allowWebSearch":false},"monitor":{"description":"Watch long builds.","lockModel":true,"allowWebSearch":false,"allowMcp":false,"allowSkills":true}}}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&full), 200, "{full}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(
                section.delegation_mode,
                crate::config::subagents::DelegationMode::Explicit
            );
            assert!(section.builtins.explorer.lock_model);
            assert!(!section.builtins.explorer.capabilities.allow_web_search);
            assert!(section.builtins.monitor.lock_model, "monitor override kept");
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let final_listing = body(&request(port, &get(&url)).await).to_string();
    assert!(
        final_listing.contains("\"delegationMode\":\"explicit\""),
        "{final_listing}"
    );
    assert!(
        final_listing.contains("\"lockModel\":true"),
        "{final_listing}"
    );
    assert!(
        final_listing.contains("\"allowWebSearch\":false"),
        "{final_listing}"
    );
    service.shutdown();
}

#[tokio::test]
async fn subagents_put_partial_payload_preserves_custom_roles() {
    let (service, mut events, _dir) = start("subagents-partial-put").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");

    let created = request(
        port,
        &write(
            "POST",
            &format!("/api/subagents/roles?token={token}"),
            r#"{"name":"reviewer","baseRole":"explorer","description":"Review code.","systemPrompt":"You review code."}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&created), 200, "{created}");
    let _ = events.try_recv();

    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents?token={token}"),
            r#"{"maxConcurrent":4}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(section.max_concurrent, 4);
            assert_eq!(section.roles.len(), 1, "partial PUT must keep custom roles");
            assert_eq!(section.roles[0].name, "reviewer");
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let response = request(port, &get(&format!("/api/subagents?token={token}"))).await;
    let listing = body(&response);
    assert!(listing.contains("\"name\":\"reviewer\""), "{listing}");
    service.shutdown();
}

#[tokio::test]
async fn subagents_round_trip_depth_and_token_budget() {
    let (service, mut events, _dir) = start("subagents-general-roundtrip").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");

    // 默认值：并发 4、深度 2、预算不限。
    let list = request(port, &get(&format!("/api/subagents?token={token}"))).await;
    assert_eq!(status(&list), 200, "{list}");
    let listing = body(&list);
    assert!(listing.contains("\"maxConcurrent\":4"), "{listing}");
    assert!(listing.contains("\"maxDepth\":2"), "{listing}");
    assert!(listing.contains("\"defaultMaxTokens\":null"), "{listing}");

    // general 端点：并发上限取到 12、深度 3、预算 100000。
    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents/general?token={token}"),
            r#"{"maxConcurrent":12,"maxDepth":3,"defaultMaxTokens":100000}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(section.max_concurrent, 12);
            assert_eq!(section.max_depth, 3);
            assert_eq!(section.default_max_tokens, Some(100_000));
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    // 全量 PUT 覆盖三个字段。
    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents?token={token}"),
            r#"{"maxConcurrent":6,"maxDepth":1,"defaultMaxTokens":2500}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&saved), 200, "{saved}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(section.max_concurrent, 6);
            assert_eq!(section.max_depth, 1);
            assert_eq!(section.default_max_tokens, Some(2_500));
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    // 显式 null 清除预算，缺省的 maxDepth 保留原值。
    let cleared = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents?token={token}"),
            r#"{"maxConcurrent":6,"defaultMaxTokens":null}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&cleared), 200, "{cleared}");
    match events.try_recv() {
        Ok(SettingsEvent::SubagentsChanged(section)) => {
            assert_eq!(section.max_depth, 1, "omitted maxDepth keeps its value");
            assert_eq!(section.default_max_tokens, None);
        }
        other => panic!("expected SubagentsChanged, got {other:?}"),
    }

    let after = request(port, &get(&format!("/api/subagents?token={token}"))).await;
    let after_body = body(&after);
    assert!(after_body.contains("\"maxConcurrent\":6"), "{after_body}");
    assert!(after_body.contains("\"maxDepth\":1"), "{after_body}");
    assert!(
        after_body.contains("\"defaultMaxTokens\":null"),
        "{after_body}"
    );
    service.shutdown();
}

#[tokio::test]
async fn subagents_reject_out_of_range_depth_and_concurrency() {
    let (service, _events, _dir) = start("subagents-range").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");

    for depth in [0, 4] {
        let rejected = request(
            port,
            &write(
                "PUT",
                &format!("/api/subagents/general?token={token}"),
                &format!(r#"{{"maxConcurrent":4,"maxDepth":{depth}}}"#),
                Some(&origin),
            ),
        )
        .await;
        assert_eq!(status(&rejected), 422, "maxDepth {depth}: {rejected}");
    }

    let bad_all = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents?token={token}"),
            r#"{"maxConcurrent":4,"maxDepth":4}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&bad_all), 422, "{bad_all}");

    let too_many = request(
        port,
        &write(
            "PUT",
            &format!("/api/subagents?token={token}"),
            r#"{"maxConcurrent":13,"maxDepth":2}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&too_many), 422, "{too_many}");

    // 被拒绝的写入不改变已保存配置。
    let list = request(port, &get(&format!("/api/subagents?token={token}"))).await;
    let listing = body(&list);
    assert!(listing.contains("\"maxDepth\":2"), "{listing}");
    assert!(listing.contains("\"maxConcurrent\":4"), "{listing}");
    service.shutdown();
}

#[tokio::test]
async fn oauth_callback_rejects_unknown_state_without_token() {
    let (service, _events, _dir) = start("oauth-callback").await;
    let response = request(
        service.port(),
        &get("/mcp/oauth/callback?code=abc&state=unknown"),
    )
    .await;
    assert_eq!(status(&response), 400, "{response}");
    assert!(
        body(&response).contains("state expired or invalid"),
        "{response}"
    );
    service.shutdown();
}

#[tokio::test]
async fn page_preserves_subtab_drafts_and_dirty_dots_across_views() {
    let (service, _events, _dir) = start("subtab-drafts").await;
    let port = service.port();
    let token = service.token().to_string();

    let html = body(&request(port, &get(&format!("/?token={token}"))).await).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let js = body(&request(port, &get("/settings.js")).await).to_string();
    let models_js = body(&request(port, &get("/settings_models.js")).await).to_string();
    let mcp_js = body(&request(port, &get("/settings_mcp.js")).await).to_string();
    let skills_js = body(&request(port, &get("/settings_skills.js")).await).to_string();

    assert!(
        css.contains(".nav-item.dirty::after") && css.contains("grid-column: 3; grid-row: 1;"),
        "sub-tab dirty dot styled on right column"
    );
    for hook in [
        "loadGeneral()",
        "reloadCommands(true)",
        "loadMcp(true)",
        "loadSkills(true)",
        "cancelProvider()",
    ] {
        assert!(html.contains(hook), "html isolated action hook: {hook}");
    }
    for symbol in [
        "commandBaselines",
        "commandDrafts",
        "newCommandDraft",
        "syncCommandEditorToDraft",
        "isCommandItemDirty",
        "isNewCommandDirty",
        "updateCommandDirtyDots",
    ] {
        assert!(js.contains(symbol), "commands draft symbol: {symbol}");
    }
    for symbol in [
        "isProviderDirty",
        "isModelSettingsDirty",
        "isProviderSettingsDirty",
        "computeModelsDirty",
        "updateProviderDirtyDots",
        "cancelProvider",
    ] {
        assert!(models_js.contains(symbol), "models draft symbol: {symbol}");
    }
    for symbol in [
        "mcpBaselines",
        "mcpDrafts",
        "mcpNewDraft",
        "syncMcpEditorToDraft",
        "isMcpItemDirty",
        "isMcpNewDirty",
        "updateMcpDirtyDots",
    ] {
        assert!(mcp_js.contains(symbol), "mcp draft symbol: {symbol}");
    }
    for symbol in [
        "skillBaselines",
        "skillDrafts",
        "skillNewDraft",
        "syncSkillEditorToDraft",
        "isSkillItemDirty",
        "isSkillNewDirty",
        "updateSkillDirtyDots",
    ] {
        assert!(skills_js.contains(symbol), "skills draft symbol: {symbol}");
    }
    assert!(
        js.contains("already exists")
            && mcp_js.contains("already exists")
            && skills_js.contains("already exists"),
        "duplicate creation guard across views"
    );
    service.shutdown();
}

#[tokio::test]
async fn sandbox_view_assets_support_scroll_capabilities_reason_and_warnings() {
    let (service, _events, _dir) = start("sandbox-assets").await;
    let port = service.port();
    let token = service.token().to_string();

    let html = body(&request(port, &get(&format!("/?token={token}"))).await).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let sandbox_js = body(&request(port, &get("/settings_sandbox.js")).await).to_string();

    assert!(
        css.contains("#view-general, #view-model, #view-sandbox { overflow-y: auto; }"),
        "sandbox view must support vertical scrolling"
    );
    assert!(
        html.contains("<code>rules/*.rules</code>") && !html.contains("`rules/*.rules`"),
        "sandbox help text must use <code> tags instead of literal backticks"
    );
    assert!(
        sandbox_js.contains("sandboxCapabilities.reason")
            && sandbox_js.contains("payload.warning")
            && sandbox_js.contains("textContent")
            && !sandbox_js.contains(".innerHTML"),
        "sandbox script must safely render capabilities.reason and load warnings via textContent"
    );
    assert!(
        !sandbox_js.contains("https://") && !sandbox_js.contains("http://"),
        "sandbox_js has no external resources"
    );
    assert!(
        sandbox_js.contains("'Read Only'")
            && sandbox_js.contains("'Workspace Write'")
            && sandbox_js.contains("'Full Access'"),
        "web sandbox mode labels must match mainstream permission names"
    );
    service.shutdown();
}

use super::super::tests_helpers::{body, get, request, status};
use super::start;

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
    assert!(
        html.contains("id=\"tab-group-right-panel\"")
            && html.contains("id=\"side-group-right-panel-children\"")
            && html.contains("id=\"tab-prompt\"")
            && html.contains("id=\"tab-todo\""),
        "Right Panel groups the Prompt and Todo sub-tabs"
    );
    assert!(
        html.contains("id=\"tab-group-ai-web\"")
            && html.contains("id=\"side-group-ai-web-children\"")
            && html.contains("id=\"tab-deepseek\"")
            && html.contains("id=\"tab-gemini\"")
            && html.contains("id=\"tab-grok\""),
        "AI Web groups the DeepSeek, Gemini, and Grok sub-tabs"
    );
    assert!(
        !html.contains("id=\"tab-commands\"") && !html.contains("id=\"view-commands\""),
        "standalone Commands tab replaced by the Prompt sub-tab"
    );
    assert!(
        html.contains("id=\"view-prompt\"") && html.contains("id=\"actions-prompt\""),
        "prompt view container"
    );
    assert!(
        html.contains("id=\"view-todo\""),
        "settings todo view container"
    );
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
        html.contains("home-hero")
            && html.contains("home-kpis")
            && html.contains("home-heat-card")
            && html.contains("home-bottom")
            && html.contains("home-sys-grid")
            && html.contains("home-logo")
            && html.contains("home-heatmap-wrap")
            && !html.contains("home-links")
            && !html.contains("Open settings →")
            && !html.contains("Open usage →")
            && !html.contains("Open todo →"),
        "home mounts the editorial dashboard without jump cards"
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
    assert!(
        html.contains("id=\"view-todo-page\""),
        "todo dashboard view present"
    );
    assert!(
        html.contains("/web.css")
            && html.contains("/web.js")
            && html.contains("/i18n_dict.js")
            && html.contains("/i18n.js"),
        "web shell and i18n assets linked"
    );
    assert!(
        html.contains("lang=\"en\" data-theme=\"default\" data-lang=\"en\""),
        "page html declares default theme and language hooks"
    );
    assert!(
        html.contains("id=\"web-lang-select\"")
            && html.contains("id=\"web-theme-select\"")
            && html.contains("href=\"/theme.css\""),
        "topbar language/theme selectors and theme stylesheet are linked"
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
    let web_js_pos = html
        .find("<script src=\"/web.js\">")
        .expect("web.js linked");
    let i18n_dict_pos = html
        .find("<script src=\"/i18n_dict.js\">")
        .expect("i18n_dict.js linked");
    let i18n_js_pos = html
        .find("<script src=\"/i18n.js\">")
        .expect("i18n.js linked");
    let settings_md_lex_pos = html
        .find("<script src=\"/settings_md_lex.js\">")
        .expect("settings_md_lex.js linked");
    let settings_md_editor_pos = html
        .find("<script src=\"/settings_md_editor.js\">")
        .expect("settings_md_editor.js linked");
    let settings_js_pos = html
        .find("<script src=\"/settings.js\">")
        .expect("settings.js linked");
    let settings_commands_js_pos = html
        .find("<script src=\"/settings_commands.js\">")
        .expect("settings_commands.js linked");
    let settings_docs_js_pos = html
        .find("<script src=\"/settings_docs.js\">")
        .expect("settings_docs.js linked");
    assert!(
        settings_md_lex_pos < settings_md_editor_pos
            && settings_md_editor_pos < settings_js_pos
            && settings_js_pos < settings_commands_js_pos
            && settings_commands_js_pos < settings_docs_js_pos,
        "settings_md_lex.js and settings_md_editor.js load before settings.js"
    );
    let hooks_tools_js_pos = html
        .find("<script src=\"/settings_hooks_tools.js\">")
        .expect("settings_hooks_tools.js linked");
    let hooks_js_pos = html
        .find("<script src=\"/settings_hooks.js\">")
        .expect("settings_hooks.js linked");
    assert!(
        hooks_tools_js_pos < hooks_js_pos,
        "hooks tools loads before hooks controller"
    );
    let usage_charts_pos = html
        .find("<script src=\"/usage_charts.js\">")
        .expect("usage charts linked");
    let usage_js_pos = html
        .find("<script src=\"/usage.js\">")
        .expect("usage.js linked");
    let todo_charts_pos = html
        .find("<script src=\"/todo_charts.js\">")
        .expect("todo charts linked");
    let todo_js_pos = html
        .find("<script src=\"/todo.js\">")
        .expect("todo.js linked");
    assert!(
        web_js_pos < i18n_dict_pos
            && i18n_dict_pos < i18n_js_pos
            && i18n_js_pos < settings_js_pos
            && usage_charts_pos < usage_js_pos
            && usage_js_pos < todo_charts_pos
            && todo_charts_pos < todo_js_pos,
        "shared core and i18n runtime load before the view scripts"
    );

    // 静态资源以裸路径提供（浏览器 link/script 不携带 token），且带正确 MIME。
    let css = request(port, &get("/settings.css")).await;
    assert_eq!(status(&css), 200);
    assert!(css.contains("text/css"), "css content type");
    assert!(body(&css).contains(".models-grid"), "models layout styles");
    assert!(
        body(&css).contains("#editor, #docs-editor")
            && body(&css).contains("#cmd-body, #docs-cmd-body"),
        "docs editor and markdown body participate in the flex scroll layout"
    );
    assert!(
        body(&css).contains("#mcp-editor") && body(&css).contains("#skill-editor"),
        "mcp/skills editors participate in the flex scroll layout"
    );
    assert!(
        body(&css).contains("#skill-body"),
        "skill body height style"
    );

    let md_lex_js = request(port, &get("/settings_md_lex.js")).await;
    assert_eq!(status(&md_lex_js), 200);
    assert!(
        md_lex_js.contains("text/javascript"),
        "settings_md_lex.js content type"
    );
    let md_lex_js_body = body(&md_lex_js);
    assert!(
        md_lex_js_body.contains("mdScanMarkdown")
            && md_lex_js_body.contains("mdMatchBlockTrigger")
            && !md_lex_js_body.contains(".innerHTML"),
        "settings_md_lex.js serves pure markdown lexer safely"
    );

    let md_editor_js = request(port, &get("/settings_md_editor.js")).await;
    assert_eq!(status(&md_editor_js), 200);
    assert!(
        md_editor_js.contains("text/javascript"),
        "settings_md_editor.js content type"
    );
    let md_editor_js_body = body(&md_editor_js);
    assert!(
        md_editor_js_body.contains("enhanceMarkdownEditor")
            && md_editor_js_body.contains("initMarkdownEditors")
            && md_editor_js_body.contains("syncVisibleMarkdownEditors")
            && md_editor_js_body.contains("refreshMarkdownMenuI18n")
            && !md_editor_js_body.contains(".innerHTML"),
        "settings_md_editor.js serves markdown overlay editor safely"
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

    let commands_js = request(port, &get("/settings_commands.js")).await;
    assert_eq!(status(&commands_js), 200);
    assert!(
        commands_js.contains("javascript"),
        "commands js content type"
    );
    let commands_js_body = body(&commands_js);
    assert!(
        commands_js_body.contains("renderCommands")
            && commands_js_body.contains("saveCommand")
            && !commands_js_body.contains(".innerHTML"),
        "commands js serves prompt commands controller safely"
    );

    let docs_js = request(port, &get("/settings_docs.js")).await;
    assert_eq!(status(&docs_js), 200);
    assert!(docs_js.contains("javascript"), "docs js content type");
    let docs_js_body = body(&docs_js);
    assert!(
        docs_js_body.contains("renderDocsCommands")
            && docs_js_body.contains("saveDocsCommands")
            && docs_js_body.contains("/api/docs-commands")
            && !docs_js_body.contains(".innerHTML"),
        "docs js serves docs commands controller safely"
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
        "compactModel",
        "reportModel",
        "taskDefaultOptionLabel",
        "recapEnabled",
        "updatePlanEnabled",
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
    let hooks_tools_js = request(port, &get("/settings_hooks_tools.js")).await;
    assert_eq!(status(&hooks_tools_js), 200);
    assert!(
        hooks_tools_js.contains("javascript"),
        "hooks tools js content type"
    );
    let hooks_tools_js_body = body(&hooks_tools_js);
    assert!(
        !hooks_tools_js_body.contains(".innerHTML")
            && !hooks_tools_js_body.contains("http://")
            && !hooks_tools_js_body.contains("https://"),
        "hooks tools js avoids innerHTML and external URLs"
    );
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
        web_css_body.contains(".web-topbar-right")
            && web_css_body.contains(".web-lang-select")
            && web_css_body.contains(".web-lang-menu"),
        "topbar language selector styles present"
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
    assert!(
        theme_css_body.contains("--glass-tab-idle:")
            && theme_css_body.contains("--glass-tab-hover:")
            && theme_css_body.contains("--glass-focus-ring:")
            && theme_css_body.contains("html[data-theme=\"glass\"] .web-tab:hover")
            && theme_css_body.contains("html[data-theme=\"glass\"] .web-tab.active:hover")
            && theme_css_body.contains("html[data-theme=\"glass\"] .web-tab:focus-visible"),
        "glass tabs use three-tier text color tokens, transparent hover background, and focus-visible ring"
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
        !web_js_body.contains("pointerover")
            && !web_js_body.contains("pointerleave")
            && !web_js_body.contains("focusin")
            && !web_js_body.contains("focusout")
            && !web_js_body.contains("setSegmentPreview"),
        "segmented pills stay locked to active/selected items and do not follow hover or focus"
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
    assert!(
        web_js_body.contains("initWebLang")
            && web_js_body.contains("function refreshWebShellLabels"),
        "web js initializes language selector and refreshes shell labels"
    );

    let i18n_dict_js = request(port, &get("/i18n_dict.js")).await;
    assert_eq!(status(&i18n_dict_js), 200);
    assert!(
        i18n_dict_js.contains("javascript"),
        "i18n dict js content type"
    );
    let i18n_dict_js_body = body(&i18n_dict_js);
    assert!(
        i18n_dict_js_body.contains("I18N_ZH") && !i18n_dict_js_body.contains(".innerHTML"),
        "i18n dict exposes I18N_ZH without innerHTML"
    );

    let i18n_js = request(port, &get("/i18n.js")).await;
    assert_eq!(status(&i18n_js), 200);

    let ai_web_js = request(port, &get("/settings_ai_web.js")).await;
    assert_eq!(status(&ai_web_js), 200);
    assert!(ai_web_js.contains("javascript"), "ai web js content type");
    let ai_web_js_body = body(&ai_web_js);
    assert!(
        ai_web_js_body.contains("/api/ai-web")
            && ai_web_js_body.contains("saveAiWebPrompts")
            && !ai_web_js_body.contains(".innerHTML"),
        "settings_ai_web.js wires /api/ai-web without innerHTML"
    );

    let plan_js = request(port, &get("/settings_plan.js")).await;
    assert_eq!(status(&plan_js), 200);
    assert!(plan_js.contains("javascript"), "plan js content type");
    let plan_js_body = body(&plan_js);
    assert!(
        plan_js_body.contains("/api/plan-mode")
            && plan_js_body.contains("savePlanMode")
            && !plan_js_body.contains(".innerHTML"),
        "settings_plan.js wires /api/plan-mode without innerHTML"
    );

    let remote_js = request(port, &get("/settings_remote.js")).await;
    assert_eq!(status(&remote_js), 200);
    assert!(remote_js.contains("javascript"), "remote js content type");
    let remote_js_body = body(&remote_js);
    assert!(
        remote_js_body.contains("/api/remote")
            && remote_js_body.contains("saveRemote")
            && !remote_js_body.contains(".innerHTML"),
        "settings_remote.js wires /api/remote without innerHTML"
    );
    assert!(i18n_js.contains("javascript"), "i18n js content type");
    let i18n_js_body = body(&i18n_js);
    for entry in [
        "function t(",
        "function tf(",
        "function translateStaticDom(",
        "function applyWebLanguage(",
        "function initWebLang(",
        "web_language",
    ] {
        assert!(i18n_js_body.contains(entry), "i18n js entry: {entry}");
    }
    assert!(
        !i18n_js_body.contains(".innerHTML"),
        "no innerHTML in i18n js"
    );

    let home_css = request(port, &get("/home.css")).await;
    assert_eq!(status(&home_css), 200);
    assert!(home_css.contains("text/css"), "home css content type");
    let home_css_body = body(&home_css);
    assert!(
        home_css_body.contains(".home-hero")
            && home_css_body.contains(".home-kpis")
            && home_css_body.contains(".home-bottom")
            && home_css_body.contains(".home-sys-grid")
            && home_css_body.contains("--home-heat-4")
            && home_css_body.contains(".home-heatmap-svg")
            && home_css_body.contains(".chart-tooltip")
            && !home_css_body.contains("data-theme=\"glass\""),
        "home css defines the default editorial layout without mixing glass theme rules"
    );
    assert!(
        !home_css_body.contains(".home-mid-grid") && !home_css_body.contains("backdrop-filter"),
        "home css keeps glass blur exclusively in theme.css"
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
            && home_js_body.contains("data-home-range")
            && home_js_body.contains("range: 'today'")
            && home_js_body.contains("todoFocusFromHome")
            && home_js_body.contains("usageFocusDateFromHome")
            && home_js_body.contains("home-todo-list")
            && home_js_body.contains("home-usage-cost")
            && home_js_body.contains("home-usage-spend-label")
            && home_js_body.contains("home-settings-health"),
        "home dashboard reads /api/home with unified today/7d/30d range and supports drill-down to Todo and Usage"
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
        todo_js_body.contains("rangePreset: 'today'")
            && todo_js_body.contains("function todoFocusFromHome")
            && todo_js_body.contains("todoState.rangePreset = 'all'"),
        "todo defaults to today while home rows open the todo view with all range"
    );
    assert!(
        todo_js_body.contains("/api/todo/overview") && todo_js_body.contains("/api/todo/items"),
        "todo controller targets its own APIs"
    );
    assert!(
        usage_js_body.contains("rangePreset: 'today'")
            && todo_js_body.contains("rangePreset: 'today'"),
        "both usage and todo default to today"
    );
    assert_eq!(
        html.matches(r#"class="range-btn active" data-range="today" aria-pressed="true""#)
            .count(),
        2,
        "usage and todo HTML range controls both mark today active by default"
    );
    assert_eq!(
        html.matches(r#"class="range-btn active" data-home-range="today" aria-pressed="true""#)
            .count(),
        1,
        "home HTML unified range control marks today active by default"
    );

    // 全部资源均无外部引用。
    for (name, text) in [
        ("html", html),
        ("css", body(&css)),
        ("md_lex_js", md_lex_js_body),
        ("md_editor_js", md_editor_js_body),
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
        ("i18n_dict_js", i18n_dict_js_body),
        ("i18n_js", i18n_js_body),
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
        "actions-prompt",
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
async fn page_preserves_subtab_drafts_and_dirty_dots_across_views() {
    let (service, _events, _dir) = start("subtab-drafts").await;
    let port = service.port();
    let token = service.token().to_string();

    let html = body(&request(port, &get(&format!("/?token={token}"))).await).to_string();
    let css = body(&request(port, &get("/settings.css")).await).to_string();
    let commands_js = body(&request(port, &get("/settings_commands.js")).await).to_string();
    let docs_js = body(&request(port, &get("/settings_docs.js")).await).to_string();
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
        "reloadDocsCommands(true)",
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
        assert!(
            commands_js.contains(symbol),
            "commands draft symbol: {symbol}"
        );
    }
    for symbol in [
        "docsCmdBaselines",
        "docsCmdDrafts",
        "docsCmdNewDraft",
        "syncDocsCommandEditorToDraft",
        "isDocsCommandItemDirty",
        "isDocsNewCommandDirty",
        "updateDocsCommandDirtyDots",
    ] {
        assert!(docs_js.contains(symbol), "docs draft symbol: {symbol}");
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
        commands_js.contains("already exists")
            && docs_js.contains("already exists")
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
        css.contains("#view-general, #view-model, #view-sandbox, #view-plan { overflow-y: auto; }"),
        "sandbox and plan views must support vertical scrolling"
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

#[tokio::test]
async fn model_select_fuzzy_filter_assets_and_i18n_are_wired() {
    let (service, _events, _dir) = start("model-fuzzy-select").await;
    let port = service.port();

    let web_js = body(&request(port, &get("/web.js")).await).to_string();
    for symbol in [
        "function lxFuzzyScore",
        "function filterSelectOptions",
        "selector: '.select-menu:not(.select-menu-searchable)'",
        "SELECT_OPTIONS_CONFIG",
        "select-menu-searchable",
        "select-search-wrap",
        "select-search",
        "select-options",
        "select-empty",
        "setSearchPlaceholder",
        "setEmptyText",
        "compositionstart",
        "compositionend",
        "searchComposing = false",
        "searchCompositionEndedAt = 0",
        "searchInput.addEventListener('blur'",
        "if (searchComposing || (evt && evt.isComposing))",
        "evt.isComposing",
        "evt.keyCode === 229",
    ] {
        assert!(web_js.contains(symbol), "web.js missing symbol: {symbol}");
    }
    assert!(
        !web_js.contains("selector: '.select-menu',"),
        "SELECT_MENU_CONFIG must exclude .select-menu-searchable so Glass pills never overlay the search box"
    );

    let models_js = body(&request(port, &get("/settings_models.js")).await).to_string();
    assert_eq!(
        models_js.matches("searchable: true").count(),
        2,
        "settings_models.js must enable searchable on defaultModel and TASK_MODEL_SLOTS loop"
    );
    for slot in ["titleModel", "recapModel", "compactModel", "reportModel"] {
        assert!(
            models_js.contains(slot),
            "settings_models.js must register task model slot: {slot}"
        );
    }
    assert!(
        models_js.contains("setSearchPlaceholder") && models_js.contains("setEmptyText"),
        "settings_models.js refreshes searchable select i18n"
    );

    let connect_js = body(&request(port, &get("/settings_connect.js")).await).to_string();
    assert!(
        connect_js.contains("searchTerms:"),
        "settings_connect.js attaches searchTerms for model options"
    );

    let subagents_js = body(&request(port, &get("/settings_subagents.js")).await).to_string();
    assert!(
        subagents_js.contains("searchable: true")
            && subagents_js.contains("searchTerms:")
            && subagents_js.contains("setSearchPlaceholder")
            && subagents_js.contains("setEmptyText"),
        "settings_subagents.js enables searchable model select with searchTerms and i18n refresh"
    );

    let settings_css = body(&request(port, &get("/settings.css")).await).to_string();
    for selector in [
        ".select-menu-searchable",
        ".select-search-wrap",
        ".select-search",
        ".select-options",
        ".select-empty",
    ] {
        assert!(
            settings_css.contains(selector),
            "settings.css missing selector: {selector}"
        );
    }

    let theme_css = body(&request(port, &get("/theme.css")).await).to_string();
    for selector in [
        "html[data-theme=\"glass\"] .select-menu-searchable",
        "html[data-theme=\"glass\"] .select-search-wrap",
        "html[data-theme=\"glass\"] .select-search",
        "html[data-theme=\"glass\"] .select-options",
        "html[data-theme=\"glass\"] .select-options .seg-pill",
    ] {
        assert!(
            theme_css.contains(selector),
            "theme.css missing glass selector: {selector}"
        );
    }

    let i18n_dict_js = body(&request(port, &get("/i18n_dict.js")).await).to_string();
    assert!(
        i18n_dict_js.contains("'Filter models…': '筛选模型…'")
            && i18n_dict_js.contains("'No matching models': '无匹配模型'"),
        "i18n_dict.js contains fuzzy model select translations"
    );

    service.shutdown();
}

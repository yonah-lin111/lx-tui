//! 浏览器资源回归：Node.js 可用时检查脚本语法，并校验 JS 与 `web.html` 的契约。
//!
//! Usage 看板曾因 `usage_charts.js` 内重复声明 `const hasAnyCost` 导致整个脚本
//! `SyntaxError`，页面表现为「无法拉取数据」。统一控制台把全部脚本放进同一
//! 全局作用域，因此除了逐文件检查，还必须按 HTML 顺序拼接后再解析一次；同时
//! 守住 `getElementById` 引用的静态 id 必须存在于 `web.html`。Node.js 缺失时
//! 跳过语法检查（不阻断纯 Rust 环境），DOM 契约检查始终执行。

mod agents;
mod ai_web;
mod glass;
mod hooks;
mod i18n;
mod md_editor;
mod openclaw;
mod remote;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPTS: &[&str] = &[
    "web.js",
    "i18n_dict.js",
    "i18n.js",
    "settings_paste.js",
    "settings_md_lex.js",
    "settings_md_editor.js",
    "settings.js",
    "settings_commands.js",
    "settings_docs.js",
    "settings_todo_types.js",
    "settings_models_card.js",
    "settings_models.js",
    "settings_connect.js",
    "settings_mcp.js",
    "settings_skills.js",
    "settings_subagents.js",
    "settings_agents.js",
    "settings_sandbox.js",
    "settings_plan.js",
    "settings_hooks_tools.js",
    "settings_hooks.js",
    "settings_openclaw.js",
    "settings_ai_web.js",
    "settings_remote.js",
    "usage_charts.js",
    "usage.js",
    "todo_charts.js",
    "todo.js",
    "home_charts.js",
    "home.js",
];

fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn read(name: &str) -> String {
    fs::read_to_string(assets_dir().join(name)).expect("asset readable")
}

fn html_scripts(html: &str) -> Vec<String> {
    let mut scripts = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script src=\"/") {
        rest = &rest[start + "<script src=\"/".len()..];
        let Some(end) = rest.find('"') else { break };
        scripts.push(rest[..end].to_string());
        rest = &rest[end..];
    }
    scripts
}

fn html_ids(html: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    let mut rest = html;
    while let Some(start) = rest.find("id=\"") {
        rest = &rest[start + "id=\"".len()..];
        let Some(end) = rest.find('"') else { break };
        ids.insert(rest[..end].to_string());
        rest = &rest[end..];
    }
    ids
}

/// 收集 `getElementById('literal')` / `getElementById("literal")` 的静态 id；
/// `getElementById('tab-' + key)` 等拼接形式跳过。
fn literal_element_ids(js: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = js;
    while let Some(start) = rest.find("getElementById(") {
        rest = &rest[start + "getElementById(".len()..];
        let Some(quote) = rest.chars().next().filter(|c| *c == '\'' || *c == '"') else {
            continue;
        };
        rest = &rest[quote.len_utf8()..];
        let Some(end) = rest.find(quote) else { break };
        let id = &rest[..end];
        let after = rest[end + quote.len_utf8()..].trim_start();
        if after.starts_with(')') {
            ids.push(id.to_string());
        }
        rest = &rest[end..];
    }
    ids
}

fn node_available() -> bool {
    Command::new("node").arg("--version").output().is_ok()
}

fn node_check(path: &Path, label: &str) {
    let output = Command::new("node")
        .arg("--check")
        .arg(path)
        .output()
        .expect("node --check starts");
    assert!(
        output.status.success(),
        "{label} failed to parse:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn browser_scripts_parse_with_node() {
    let html = read("web.html");
    let linked = html_scripts(&html);
    assert_eq!(
        linked,
        SCRIPTS
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>(),
        "web.html script order matches the shared-global dependency order"
    );

    if !node_available() {
        eprintln!("skipping browser asset parse check: node not found");
        return;
    }

    let assets = assets_dir();
    for name in SCRIPTS {
        node_check(&assets.join(name), name);
    }

    // 全部脚本共享同一全局作用域：拼成一个脚本再解析，跨文件重复 const/let 会在这里失败。
    let combined = SCRIPTS
        .iter()
        .map(|name| read(name))
        .collect::<Vec<_>>()
        .join("\n;\n");
    let temp = std::env::temp_dir().join(format!("lx-web-assets-{}.js", std::process::id()));
    fs::write(&temp, combined).expect("combined browser script written");
    let output = Command::new("node")
        .arg("--check")
        .arg(&temp)
        .output()
        .expect("node --check starts");
    let _ = fs::remove_file(&temp);
    assert!(
        output.status.success(),
        "combined browser scripts failed to parse:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn browser_scripts_reference_existing_ids() {
    let ids = html_ids(&read("web.html"));
    for name in SCRIPTS {
        for id in literal_element_ids(&read(name)) {
            assert!(
                ids.contains(&id),
                "{name} references missing id `{id}` in web.html"
            );
        }
    }
}

/// 截取 `id="{id}"` 所在视图到下一个 `view-*` 视图之间的 HTML。
fn view_markup<'a>(html: &'a str, id: &str) -> &'a str {
    let marker = format!("id=\"{id}\"");
    let start = html
        .find(&marker)
        .unwrap_or_else(|| panic!("missing view `{id}`"));
    let rest = &html[start..];
    let end = rest[1..]
        .find("<section id=\"view-")
        .map(|offset| offset + 1)
        .unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn settings_right_panel_group_and_tab_contract() {
    let html = read("web.html");
    for id in [
        "tab-group-right-panel",
        "side-group-right-panel-children",
        "tab-prompt",
        "tab-docs",
        "tab-todo",
        "view-prompt",
        "view-docs",
        "view-todo",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing Right Panel DOM id `{id}`"
        );
    }
    assert!(
        html.contains("aria-controls=\"side-group-right-panel-children\"")
            && html.contains("aria-expanded=\"false\""),
        "Right Panel toggle exposes collapsible state"
    );
    assert!(
        !html.contains("id=\"tab-commands\"") && !html.contains("id=\"view-commands\""),
        "standalone Commands tab is replaced by the Prompt sub-tab"
    );

    let prompt = view_markup(&html, "view-prompt");
    for id in [
        "actions-prompt",
        "cmd-filter-select",
        "commands-status",
        "command-list",
        "new-command-row",
        "cmd-resizer",
        "cmd-name",
        "cmd-body",
    ] {
        assert!(
            prompt.contains(&format!("id=\"{id}\"")),
            "view-prompt missing command editor DOM id `{id}`"
        );
    }
    assert!(
        prompt.contains("Custom Commands"),
        "Prompt view labels its first section"
    );

    let docs = view_markup(&html, "view-docs");
    for id in [
        "actions-docs",
        "docs-commands-status",
        "docs-command-list",
        "new-docs-command-row",
        "docs-cmd-resizer",
        "docs-cmd-name",
        "docs-cmd-description",
        "docs-cmd-body",
    ] {
        assert!(
            docs.contains(&format!("id=\"{id}\"")),
            "view-docs missing Docs command editor DOM id `{id}`"
        );
    }
    assert!(
        docs.contains("Docs Markdown Templates"),
        "Docs view labels its templates section"
    );

    let todo = view_markup(&html, "view-todo");
    for id in [
        "todo-type-builtins",
        "todo-type-custom",
        "todo-type-name",
        "todo-type-add",
        "todo-type-palette",
        "todo-type-error",
    ] {
        assert!(
            todo.contains(&format!("id=\"{id}\"")),
            "view-todo missing Todo Types DOM id `{id}`"
        );
    }
    assert!(
        todo.contains("triggered by \"/\""),
        "Todo type hint follows the / trigger"
    );

    let settings_js = read("settings.js");
    let commands_js = read("settings_commands.js");
    let docs_js = read("settings_docs.js");
    assert!(
        settings_js.contains("actionBars.prompt")
            && settings_js.contains("actions-prompt")
            && settings_js.contains("'prompt', 'docs', 'todo'")
            && !commands_js.contains(".innerHTML")
            && !commands_js.contains("http://")
            && !commands_js.contains("https://")
            && docs_js.contains("actionBars.docs")
            && docs_js.contains("/api/docs-commands")
            && !docs_js.contains(".innerHTML")
            && !docs_js.contains("http://")
            && !docs_js.contains("https://"),
        "settings.js, settings_commands.js, and settings_docs.js wire Right Panel action bars and sub-tabs safely"
    );
}

#[test]
fn todo_types_section_lives_in_todo_tab() {
    let html = read("web.html");
    assert!(html.contains("<legend>Todo Types</legend>"));
    assert!(html.contains("config/todo.json"));

    let general = view_markup(&html, "view-general");
    assert!(
        !general.contains("Todo Types") && !general.contains("todo-type-builtins"),
        "Todo Types must not remain in the General view"
    );

    let js = read("settings_todo_types.js");
    assert!(
        !js.contains(".innerHTML"),
        "Todo Types must use textContent"
    );
    assert!(
        !js.contains("http://") && !js.contains("https://"),
        "Todo Types script must not reference external URLs"
    );
    assert!(js.contains("/api/todo/types"), "Todo Types API wired");
    assert!(
        js.contains("createElement") || js.contains("domEl("),
        "DOM built programmatically"
    );
    let css = read("settings.css");
    assert!(
        css.contains(".todo-type-swatch-button"),
        "palette styles present"
    );
    assert!(
        css.contains("var(--swatch-color"),
        "dynamic swatch colors go through a CSS variable"
    );

    // P2-3: Todo Types 懒加载、并发去重且加载失败必须展示内联错误。
    assert!(
        js.contains("todoTypesLoadingPromise"),
        "loadTodoTypes must deduplicate concurrent in-flight requests"
    );
    let load_start = js
        .find("async function loadTodoTypes")
        .expect("loadTodoTypes defined");
    let init_start = js
        .find("function initTodoTypes")
        .expect("initTodoTypes defined");
    let load_body = &js[load_start..init_start];
    let catch_start = load_body
        .find("catch (error)")
        .expect("loadTodoTypes catches errors");
    assert!(
        load_body[catch_start..].contains("todoTypeShowError(error.message)"),
        "loadTodoTypes catch block must surface error inline via todoTypeShowError"
    );
    let init_body = &js[init_start..];
    assert!(
        !init_body.contains("loadTodoTypes("),
        "initTodoTypes must bind events only and not eagerly fetch /api/todo/types"
    );

    // P2-2: Glass 主题折叠侧栏分组时跳过 [hidden] 元素并清理隐藏子项焦点。
    let web_js = read("web.js");
    let seg_start = web_js
        .find("function segmentTarget(")
        .expect("segmentTarget defined");
    let seg_end = web_js[seg_start..]
        .find("function syncSegmentPill(")
        .map(|offset| seg_start + offset)
        .expect("syncSegmentPill follows segmentTarget");
    let seg_block = &web_js[..seg_end];
    assert!(
        seg_block.contains("closest('[hidden]')")
            && web_js[seg_start..seg_end].contains("isSegmentVisible("),
        "segmentTarget must filter out [hidden] elements"
    );
    let settings_js = read("settings.js");
    let sync_start = settings_js
        .find("function syncSideGroupState(")
        .expect("syncSideGroupState defined");
    let sync_end = settings_js[sync_start..]
        .find("function setSideGroupExpanded(")
        .map(|offset| sync_start + offset)
        .expect("setSideGroupExpanded follows syncSideGroupState");
    assert!(
        settings_js[sync_start..sync_end].contains("document.activeElement.blur()"),
        "syncSideGroupState must blur focused child before collapsing group"
    );
}

#[test]
fn assets_do_not_call_removed_element_helper() {
    assert!(
        read("web.js").contains("function domEl("),
        "web.js must define the shared domEl() helper"
    );
    for name in SCRIPTS {
        assert!(
            !read(name).contains("element("),
            "{name} still calls the removed `element()` helper; use domEl() instead"
        );
    }
}

#[test]
fn sandbox_dirty_baseline_handles_alphabetical_api_payload() {
    if !node_available() {
        eprintln!("skipping sandbox dirty baseline check: node not found");
        return;
    }

    let script_path = assets_dir().join("settings_sandbox.js");
    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const scriptPath = process.argv[1];
const source = fs.readFileSync(scriptPath, 'utf8');

const elements = {
  'sandbox-mode-host': {},
  'sandbox-escalation-host': {},
  'sandbox-network': { checked: false },
  'sandbox-roots': { value: '' },
  'sandbox-status': { textContent: '' },
  'sandbox-rules': { textContent: '' },
  'actions-sandbox': {}
};

const apiResponses = [
  // 模拟 Rust serde_json::to_value（BTreeMap 字母序）且包含首尾空白路径。
  {
    config: {
      escalation: 'ask',
      mode: 'workspace-write',
      network_access: false,
      writable_roots: ['  /tmp/work  ']
    },
    capabilities: { process_sandbox: 'seatbelt', reason: null },
    rules: { directory: '/tmp/rules', loaded_files: 0, total_files: 0, errors: [] },
    warning: null
  },
  // PUT /api/sandbox 同样返回字母序 payload.config。
  {
    config: {
      escalation: 'ask',
      mode: 'read-only',
      network_access: false,
      writable_roots: []
    },
    capabilities: { process_sandbox: 'seatbelt', reason: null },
    rules: { directory: '/tmp/rules', loaded_files: 0, total_files: 0, errors: [] },
    warning: null
  },
  // 缺失字段及非数组 writable_roots 兜底，不应在加载后误报脏或抛异常。
  {
    config: { writable_roots: 'not-an-array' },
    capabilities: null,
    rules: null,
    warning: null
  },
  // PUT /api/sandbox 归一化（去重、展开）往返后仍应清零脏点。
  {
    config: {
      escalation: 'ask',
      mode: 'workspace-write',
      network_access: false,
      writable_roots: ['/tmp/norm']
    },
    capabilities: { process_sandbox: 'seatbelt', reason: null },
    rules: { directory: '/tmp/rules', loaded_files: 0, total_files: 0, errors: [] },
    warning: null
  },
  // 模拟加载失败（500 / 网络异常）：sandboxBaseline 保持 null，sandboxDirty() 必须为 false。
  { __reject: new Error('500 internal error') }
];

const context = vm.createContext({
  document: {
    getElementById(id) {
      return elements[id] || null;
    }
  },
  createSelect(_host, opts) {
    let current = opts.value;
    return {
      value() { return current; },
      setValue(next) { current = next; }
    };
  },
  actionBars: {},
  createActionBar(_hostId, controller) {
    return controller;
  },
  refreshActionBars() {},
  showToast() {},
  async api() {
    assert.ok(apiResponses.length > 0, 'unexpected api() call');
    const next = apiResponses.shift();
    if (next && next.__reject) { throw next.__reject; }
    return next;
  },
  assert,
  elements
});

vm.runInContext(source, context, { filename: scriptPath });

vm.runInContext(`(async () => {
  await loadSandbox();
  assert.equal(sandboxDirty(), false, 'alphabetical GET payload must not mark Sandbox dirty');

  // 首尾与连续空行不影响规范化后的 writable_roots，不应误标脏点。
  elements['sandbox-roots'].value = '\\n  /tmp/work  \\n\\n';
  assert.equal(sandboxDirty(), false, 'blank/whitespace lines must not mark Sandbox dirty');

  elements['sandbox-network'].checked = true;
  assert.equal(sandboxDirty(), true, 'editing checkbox must mark Sandbox dirty');

  resetSandbox();
  assert.equal(sandboxDirty(), false, 'resetSandbox must clear dirty state');
  assert.equal(elements['sandbox-network'].checked, false, 'resetSandbox must restore checkbox');

  sandboxModeSelect.setValue('read-only');
  elements['sandbox-roots'].value = '';
  assert.equal(sandboxDirty(), true, 'changing mode must mark Sandbox dirty');

  await saveSandbox();
  assert.equal(sandboxDirty(), false, 'alphabetical PUT payload must clear dirty state after save');

  await loadSandbox(true);
  assert.equal(sandboxDirty(), false, 'empty/malformed payload.config fallback must stay clean');
  assert.equal(sandboxModeSelect.value(), 'workspace-write');
  assert.equal(sandboxEscalationSelect.value(), 'ask');
  assert.equal(elements['sandbox-roots'].value, '');

  // 用户写入重复路径并保存，后端归一化去重返回后脏点必须清零。
  elements['sandbox-roots'].value = '/tmp/norm\\n/tmp/norm\\n';
  assert.equal(sandboxDirty(), true);
  await saveSandbox();
  assert.equal(sandboxDirty(), false, 'normalized PUT round-trip must clear dirty state');
  assert.equal(elements['sandbox-roots'].value, '/tmp/norm');

  // 加载失败后重入：清空 baseline，绝不误报脏点。
  sandboxBaseline = null;
  await loadSandbox(true);
  assert.equal(sandboxDirty(), false, 'failed loadSandbox must not mark Sandbox dirty');
})()`, context).catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(harness)
        .arg(&script_path)
        .output()
        .expect("node sandbox dirty regression test starts");
    assert!(
        output.status.success(),
        "sandbox dirty regression test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

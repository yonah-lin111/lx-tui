//! 浏览器资源回归：Node.js 可用时检查脚本语法，并校验 JS 与 `web.html` 的契约。
//!
//! Usage 看板曾因 `usage_charts.js` 内重复声明 `const hasAnyCost` 导致整个脚本
//! `SyntaxError`，页面表现为「无法拉取数据」。统一控制台把全部脚本放进同一
//! 全局作用域，因此除了逐文件检查，还必须按 HTML 顺序拼接后再解析一次；同时
//! 守住 `getElementById` 引用的静态 id 必须存在于 `web.html`。Node.js 缺失时
//! 跳过语法检查（不阻断纯 Rust 环境），DOM 契约检查始终执行。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPTS: &[&str] = &[
    "web.js",
    "i18n_dict.js",
    "i18n.js",
    "settings_paste.js",
    "settings.js",
    "settings_todo_types.js",
    "settings_models_card.js",
    "settings_models.js",
    "settings_connect.js",
    "settings_mcp.js",
    "settings_skills.js",
    "settings_subagents.js",
    "settings_sandbox.js",
    "settings_hooks.js",
    "settings_openclaw.js",
    "settings_ai_web.js",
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
        "tab-todo",
        "view-prompt",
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
    assert!(
        settings_js.contains("actionBars.prompt")
            && settings_js.contains("actions-prompt")
            && settings_js.contains("'prompt', 'todo'"),
        "settings.js wires the Prompt action bar and both sub-tabs"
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

#[test]
fn openclaw_view_dom_ids_and_no_external_urls() {
    let html = read("web.html");
    let js = read("settings_openclaw.js");
    for id in [
        "tab-openclaw",
        "view-openclaw",
        "actions-openclaw",
        "openclaw-guide",
        "openclaw-enabled",
        "openclaw-bg-connect",
        "openclaw-in-app-alerts",
        "openclaw-desktop-notify",
        "openclaw-device-id",
        "openclaw-copy-device-btn",
        "openclaw-hosts-summary",
        "openclaw-add-host-btn",
        "openclaw-hosts-list",
        "openclaw-host-editor",
        "openclaw-editor-title",
        "openclaw-editor-close-btn",
        "openclaw-host-name",
        "openclaw-agent-host",
        "openclaw-host-url",
        "openclaw-host-token",
        "openclaw-host-token-toggle",
        "openclaw-host-enabled",
        "openclaw-host-allow-empty",
        "openclaw-detect-btn",
        "openclaw-test-btn",
        "openclaw-clear-token-btn",
        "openclaw-test-result",
        "openclaw-editor-pairing",
        "openclaw-editor-pairing-req",
        "openclaw-editor-pairing-cmd",
        "openclaw-editor-copy-cmd-btn",
        "openclaw-editor-recheck-btn",
        "openclaw-import-card",
        "openclaw-import-paste",
        "openclaw-import-paste-hint",
        "openclaw-import-host",
        "openclaw-import-port",
        "openclaw-import-scheme-host",
        "openclaw-import-name",
        "openclaw-import-token",
        "openclaw-import-token-toggle",
        "openclaw-import-allow-empty",
        "openclaw-import-auto-save",
        "openclaw-import-btn",
        "openclaw-import-clear-btn",
        "openclaw-import-result",
        "openclaw-import-add-wrap",
        "openclaw-import-add-draft-btn",
        "openclaw-import-pairing",
        "openclaw-import-device-id",
        "openclaw-import-request-id",
        "openclaw-import-approve-cmd",
        "openclaw-import-copy-cmd-btn",
        "openclaw-import-recheck-btn",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing OpenClaw DOM id `{id}`"
        );
    }
    assert!(
        !js.contains(".innerHTML") && !js.contains("http://") && !js.contains("https://"),
        "settings_openclaw.js must avoid innerHTML and external URLs"
    );
    assert!(
        read("settings.js").contains("'openclaw'"),
        "settings.js TAB_KEYS must include openclaw"
    );
}

#[test]
fn openclaw_dirty_baseline_and_actions_round_trip() {
    if !node_available() {
        eprintln!("skipping openclaw dirty baseline check: node not found");
        return;
    }

    let script_path = assets_dir().join("settings_openclaw.js");
    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const scriptPath = process.argv[1];
const source = fs.readFileSync(scriptPath, 'utf8');

function makeNode(tag, extra) {
  const classes = new Set();
  const node = Object.assign({
    tagName: tag || 'DIV',
    children: [],
    dataset: {},
    className: '',
    textContent: '',
    value: '',
    checked: false,
    disabled: false,
    type: 'text',
    placeholder: '',
    classList: {
      add(...names) { names.forEach((n) => classes.add(n)); },
      remove(...names) { names.forEach((n) => classes.delete(n)); },
      toggle(name, force) {
        if (force === undefined) {
          if (classes.has(name)) { classes.delete(name); return false; }
          classes.add(name); return true;
        }
        if (force) { classes.add(name); } else { classes.delete(name); }
        return !!force;
      },
      contains(name) { return classes.has(name); }
    },
    setAttribute() {},
    addEventListener() {},
    focus() {},
    get firstChild() { return node.children[0] || null; },
    appendChild(child) { node.children.push(child); return child; },
    removeChild(child) {
      const idx = node.children.indexOf(child);
      if (idx >= 0) { node.children.splice(idx, 1); }
      return child;
    }
  }, extra || {});
  return node;
}

const ids = [
  'openclaw-guide', 'openclaw-enabled', 'openclaw-bg-connect', 'openclaw-in-app-alerts',
  'openclaw-desktop-notify', 'openclaw-device-id', 'openclaw-copy-device-btn',
  'openclaw-hosts-summary', 'openclaw-add-host-btn', 'openclaw-hosts-list',
  'openclaw-host-editor', 'openclaw-editor-title', 'openclaw-editor-close-btn',
  'openclaw-host-name', 'openclaw-agent-host', 'openclaw-host-url', 'openclaw-host-token',
  'openclaw-host-token-toggle', 'openclaw-host-enabled', 'openclaw-host-allow-empty',
  'openclaw-detect-btn', 'openclaw-test-btn', 'openclaw-clear-token-btn', 'openclaw-test-result',
  'openclaw-editor-pairing', 'openclaw-editor-pairing-req', 'openclaw-editor-pairing-cmd',
  'openclaw-editor-copy-cmd-btn', 'openclaw-editor-recheck-btn',
  'openclaw-import-card', 'openclaw-import-paste', 'openclaw-import-paste-hint',
  'openclaw-import-host', 'openclaw-import-port', 'openclaw-import-scheme-host',
  'openclaw-import-name', 'openclaw-import-token', 'openclaw-import-token-toggle',
  'openclaw-import-allow-empty', 'openclaw-import-auto-save', 'openclaw-import-btn',
  'openclaw-import-clear-btn', 'openclaw-import-result', 'openclaw-import-add-wrap',
  'openclaw-import-add-draft-btn', 'openclaw-import-pairing', 'openclaw-import-device-id',
  'openclaw-import-request-id', 'openclaw-import-approve-cmd', 'openclaw-import-copy-cmd-btn',
  'openclaw-import-recheck-btn', 'actions-openclaw'
];
const elements = {};
for (const id of ids) {
  elements[id] = makeNode('DIV', {
    checked: id === 'openclaw-enabled' || id === 'openclaw-bg-connect' || id === 'openclaw-in-app-alerts' || id === 'openclaw-desktop-notify' || id === 'openclaw-host-enabled' || id === 'openclaw-import-auto-save',
    type: id.endsWith('-token') ? 'password' : 'text',
    value: id === 'openclaw-import-port' ? '18789' : ''
  });
}

const apiResponses = [
  // 1) GET /api/openclaw (多主机 + device_id + runtime_gateways)
  {
    config: {
      enabled: true,
      default_gateway: 'local',
      background_connect: true,
      in_app_alerts: true,
      desktop_notifications: true,
      gateways: [
        {
          id: 'local',
          name: 'Local',
          enabled: true,
          gateway_url: 'ws://127.0.0.1:18789',
          auth_token: '',
          device_token: '',
          default_agent: '',
          allow_empty_token: false,
          has_token: true,
          token_preview: 'my-s...-tok',
          has_device_token: false
        },
        {
          id: 'lab-mac',
          name: 'Lab Mac',
          enabled: true,
          gateway_url: 'ws://192.168.1.50:18789',
          auth_token: '',
          device_token: '',
          default_agent: 'coder',
          allow_empty_token: false,
          has_token: true,
          token_preview: 'rem-...t123',
          has_device_token: false
        }
      ]
    },
    detected: { installed: true, configured_agents: ['main', 'lily'], has_token: true },
    device_id: 'dev-fingerprint-001',
    runtime_status: null,
    runtime_gateways: [
      {
        gateway_id: 'lab-mac',
        connected: false,
        pairing_required: true,
        pairing_request_id: 'req-mac-1',
        approve_command: 'openclaw devices approve req-mac-1'
      }
    ],
    warning: null
  },
  // 2) POST /api/openclaw/detect
  {
    installed: true,
    gateway_url: 'ws://127.0.0.1:18789',
    auth_token: 'tok-local',
    default_agent: 'lily',
    configured_agents: ['main', 'lily']
  },
  // 3) POST /api/openclaw/test
  {
    ok: true,
    status: 'paired',
    server_version: '2026.9.3',
    version: '2026.9.3',
    agents: ['main', 'lily', 'amy'],
    default_agent: 'main',
    models_count: 1,
    latency_ms: 12
  },
  // 4) POST /api/openclaw/import-probe (pairing_required)
  {
    ok: false,
    status: 'pairing_required',
    saved: false,
    gateway_url: 'ws://192.168.1.88:19443',
    device_id: 'dev-fingerprint-001',
    request_id: 'req-imp-1',
    approve_command: 'openclaw devices approve req-imp-1',
    message: 'device not paired'
  },
  // 5) POST /api/openclaw/import-probe (paired + saved)
  {
    ok: true,
    status: 'paired',
    saved: true,
    gateway_id: 'studio-mac',
    gateway_name: 'Studio Mac',
    gateway_url: 'ws://192.168.1.88:19443',
    server_version: '2026.9.3',
    device_id: 'dev-fingerprint-001',
    default_agent: 'main',
    agents: ['main', 'coder'],
    models_count: 2,
    latency_ms: 15,
    state: {
      config: {
        enabled: true,
        default_gateway: 'local',
        background_connect: true,
        in_app_alerts: true,
        desktop_notifications: true,
        gateways: [
          {
            id: 'local',
            name: 'Local',
            enabled: true,
            gateway_url: 'ws://127.0.0.1:18789',
            auth_token: '',
            default_agent: 'lily',
            has_token: true,
            token_preview: 'my-s...-tok'
          },
          {
            id: 'lab-mac',
            name: 'Lab Mac',
            enabled: true,
            gateway_url: 'ws://192.168.1.50:18789',
            auth_token: '',
            default_agent: 'coder',
            has_token: true,
            token_preview: 'rem-...t123'
          },
          {
            id: 'studio-mac',
            name: 'Studio Mac',
            enabled: true,
            gateway_url: 'ws://192.168.1.88:19443',
            auth_token: '',
            default_agent: 'main',
            has_token: true,
            has_device_token: true,
            token_preview: 'tok-...-url'
          }
        ]
      },
      detected: { installed: true, configured_agents: ['main', 'lily'], has_token: true },
      device_id: 'dev-fingerprint-001',
      runtime_status: null,
      runtime_gateways: []
    }
  },
  // 6) PUT /api/openclaw
  {
    ok: true,
    config: {
      enabled: true,
      default_gateway: 'local',
      background_connect: true,
      in_app_alerts: true,
      desktop_notifications: true,
      gateways: [
        {
          id: 'local',
          name: 'Local',
          enabled: true,
          gateway_url: 'ws://127.0.0.1:18789',
          auth_token: '',
          default_agent: 'lily',
          has_token: true,
          token_preview: 'tok-...ocal'
        },
        {
          id: 'lab-mac',
          name: 'Lab Mac',
          enabled: true,
          gateway_url: 'ws://192.168.1.50:18789',
          auth_token: '',
          default_agent: 'coder',
          has_token: true,
          token_preview: 'rem-...t123'
        },
        {
          id: 'studio-mac',
          name: 'Studio Mac',
          enabled: true,
          gateway_url: 'ws://192.168.1.88:19443',
          auth_token: '',
          default_agent: 'main',
          has_token: true,
          has_device_token: true,
          token_preview: 'tok-...-url'
        }
      ]
    },
    detected: { installed: true, configured_agents: ['main', 'lily'], has_token: true },
    device_id: 'dev-fingerprint-001',
    runtime_status: null,
    runtime_gateways: []
  }
];

const context = vm.createContext({
  document: {
    getElementById(id) { return elements[id] || null; },
    createElement(tag) { return makeNode(tag); }
  },
  domEl(tag, className, text) {
    const node = makeNode(tag);
    if (className) { node.className = className; }
    if (text !== undefined && text !== null) { node.textContent = String(text); }
    return node;
  },
  createSelect(_host, opts) {
    let current = opts.value;
    let options = opts.options || [];
    return {
      value() { return current; },
      setValue(next) { current = next; },
      setOptions(next, val) {
        options = next || [];
        if (val !== undefined) { current = val; }
        if (!options.some((opt) => opt.value === current)) { current = ''; }
      }
    };
  },
  actionBars: {},
  createActionBar(_hostId, controller) { return controller; },
  refreshActionBars() {},
  showToast() {},
  async api() {
    assert.ok(apiResponses.length > 0, 'unexpected api() call');
    return apiResponses.shift();
  },
  assert,
  elements
});

vm.runInContext(source, context, { filename: scriptPath });

vm.runInContext(`(async () => {
  await loadOpenClaw();
  assert.equal(openclawDirty(), false, 'GET /api/openclaw payload must stay clean');
  assert.equal(elements['openclaw-device-id'].textContent, 'dev-fingerprint-001');
  assert.equal(elements['openclaw-hosts-summary'].textContent, '2 hosts');
  assert.equal(elements['openclaw-hosts-list'].children.length, 2);

  openclawEditingId = 'local';
  renderOpenClawHostEditor();
  assert.equal(elements['openclaw-host-token'].value, '');
  assert.ok(elements['openclaw-host-token'].placeholder.includes('my-s...-tok'));
  assert.equal(elements['openclaw-clear-token-btn'].disabled, false);

  clearOpenClawToken();
  assert.equal(openclawDirty(), true, 'clearOpenClawToken must mark OpenClaw dirty');
  resetOpenClaw();
  assert.equal(openclawDirty(), false, 'resetOpenClaw must restore saved state');
  assert.ok(elements['openclaw-host-token'].placeholder.includes('my-s...-tok'));

  await detectLocalOpenClaw();
  assert.equal(openclawDirty(), true, 'detectLocalOpenClaw must mark OpenClaw dirty');
  assert.equal(elements['openclaw-host-token'].value, 'tok-local');
  assert.equal(openclawAgentSelect.value(), 'lily');
  assert.equal(openclawDraft.gateways.length, 2, 'detect must preserve remote gateways');

  togglePasswordInputReveal('openclaw-host-token', 'openclaw-host-token-toggle', 'token');
  assert.equal(elements['openclaw-host-token'].type, 'text');
  resetOpenClawTokenReveal();
  assert.equal(elements['openclaw-host-token'].type, 'password');

  await testOpenClawHost('local');
  assert.ok(elements['openclaw-test-result'].textContent.includes('2026.9.3'));

  elements['openclaw-import-paste'].value = 'wss://192.168.1.88:19443?token=tok-url';
  applySmartPasteToImportForm();
  assert.equal(elements['openclaw-import-host'].value, '192.168.1.88');
  assert.equal(elements['openclaw-import-port'].value, '19443');
  assert.equal(elements['openclaw-import-token'].value, 'tok-url');
  assert.equal(openclawImportSchemeSelect.value(), 'wss');

  elements['openclaw-import-paste'].value = JSON.stringify({ gateway: { port: 19123, auth: { token: 'tok-json' } } });
  applySmartPasteToImportForm();
  assert.equal(elements['openclaw-import-port'].value, '19123');
  assert.equal(elements['openclaw-import-token'].value, 'tok-json');

  await runImportOpenClawProbe(true);
  assert.equal(elements['openclaw-import-request-id'].textContent, 'req-imp-1');
  assert.equal(elements['openclaw-import-approve-cmd'].textContent, 'openclaw devices approve req-imp-1');
  assert.equal(elements['openclaw-import-pairing'].classList.contains('hidden'), false);

  await runImportOpenClawProbe(true);
  assert.equal(elements['openclaw-import-pairing'].classList.contains('hidden'), true);
  assert.ok(elements['openclaw-import-result'].textContent.includes('Paired & ready'));
  assert.equal(openclawDraft.gateways.length, 3, 'saved remote host merged into draft');
  assert.equal(openclawDirty(), true, 'local unsaved detect edits still preserved');

  await saveOpenClaw();
  assert.equal(openclawDirty(), false, 'saveOpenClaw must clear dirty state');
  assert.equal(elements['openclaw-host-token'].value, '');
  assert.ok(elements['openclaw-host-token'].placeholder.includes('tok-...ocal'));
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
        .expect("node openclaw dirty regression test starts");
    assert!(
        output.status.success(),
        "openclaw dirty regression test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn glass_tabs_lock_pill_to_active_and_distinguish_text_states() {
    let theme_css = read("theme.css");
    let compact_css: String = theme_css.split_whitespace().collect::<Vec<_>>().join(" ");
    for expected in [
        "--glass-tab-idle: rgba(235, 235, 245, .52);",
        "--glass-tab-hover: rgba(235, 235, 245, .85);",
        "--glass-focus-ring: rgba(255, 255, 255, .42);",
        "html[data-theme=\"glass\"] .web-tab:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .web-tab:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] .web-tab.active, html[data-theme=\"glass\"] .web-tab.active:hover",
        "html[data-theme=\"glass\"] .select-option:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .select-option:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] .select-option.selected { background: transparent; color: var(--glass-tab-idle); font-weight: 600; box-shadow: none; }",
        "html[data-theme=\"glass\"] .select-option.active, html[data-theme=\"glass\"] .select-option.active:hover",
        "html[data-theme=\"glass\"] .range-btn:hover, html[data-theme=\"glass\"] .provider-tab:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .range-btn:focus-visible, html[data-theme=\"glass\"] .provider-tab:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] .range-btn.active:hover",
        "html[data-theme=\"glass\"] .provider-tab.active:hover",
        "html[data-theme=\"glass\"] nav.side button:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] nav.side button:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] nav.side button.active:hover",
        "html[data-theme=\"glass\"] nav.side button.side-group-toggle, html[data-theme=\"glass\"] nav.side button.side-group-toggle.active { font-weight: 600; }",
        "html[data-theme=\"glass\"] .nav-item:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .nav-item:focus-visible, html[data-theme=\"glass\"] .nav-item:has(> button.nav-name:focus-visible)",
        "html[data-theme=\"glass\"] .provider-list .nav-item, html[data-theme=\"glass\"] .command-list .nav-item { background: transparent; color: var(--glass-tab-idle); }",
        "html[data-theme=\"glass\"] .provider-list .nav-item:hover, html[data-theme=\"glass\"] .command-list .nav-item:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .provider-list .nav-item.selected:hover",
        "html[data-theme=\"glass\"] .command-list .nav-item.selected:hover",
        "html[data-theme=\"glass\"] .nav-item .tag, html[data-theme=\"glass\"] .nav-item .nav-status:not(.connected) { color: var(--faint); }",
        "html[data-theme=\"glass\"] .nav-item.selected .tag, html[data-theme=\"glass\"] .nav-item.selected .nav-status:not(.connected) { color: var(--muted); }",
    ] {
        assert!(
            compact_css.contains(expected),
            "theme.css missing glass tab state rule: {expected}"
        );
    }
    assert!(
        !compact_css.contains("nav.side .side-group-toggle { color: var(--text);"),
        "side-group-toggle must follow the same idle/hover/active color hierarchy"
    );
    // Default 视图样式表不得混入 Glass 专用令牌。
    for default_css in [
        "web.css",
        "home.css",
        "settings.css",
        "usage.css",
        "todo.css",
    ] {
        let body = read(default_css);
        assert!(
            !body.contains("--glass-tab-") && !body.contains("--glass-focus-ring"),
            "{default_css} must not leak glass theme tokens"
        );
    }

    let web_js = read("web.js");
    for forbidden in [
        "pointerover",
        "pointerleave",
        "focusin",
        "focusout",
        "segmentPreview",
        "setSegmentPreview",
        "clearSegmentPreview",
    ] {
        assert!(
            !web_js.contains(forbidden),
            "web.js must not retain hover/focus pill tracking symbol `{forbidden}`"
        );
    }
    // 5 个设置列表重绘时必须通过 clearSegmentList 保留 .seg-pill，保证切项平滑滑动。
    for script in [
        "settings.js",
        "settings_models.js",
        "settings_mcp.js",
        "settings_skills.js",
        "settings_subagents.js",
        "settings_hooks.js",
    ] {
        assert!(
            read(script).contains("clearSegmentList("),
            "{script} must preserve .seg-pill via clearSegmentList() during list rerenders"
        );
    }

    if !node_available() {
        eprintln!("skipping glass pill runtime check: node not found");
        return;
    }

    let script_path = assets_dir().join("web.js");
    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const scriptPath = process.argv[1];
const source = fs.readFileSync(scriptPath, 'utf8');

class FakeElement {
  constructor(tag, classes = [], opts = {}) {
    this.tagName = tag.toUpperCase();
    this.dataset = {};
    this.style = {};
    this.children = [];
    this.childNodes = this.children;
    this.parentElement = null;
    this.parentNode = null;
    this.isConnected = true;
    this.hidden = !!opts.hidden;
    this.disabled = false;
    this.textContent = '';
    this.rect = opts.rect || { left: 0, width: 100, top: 0, height: 32, bottom: 32 };
    this.offsetTop = opts.offsetTop || 0;
    this.offsetHeight = opts.offsetHeight || 32;
    this.clientLeft = 0;
    this.scrollLeft = 0;
    this.scrollTop = 0;
    this.scrollHeight = opts.scrollHeight || 0;
    this.clientHeight = opts.clientHeight || 0;
    this.listeners = new Map();
    const set = new Set(classes);
    this._classes = set;
    this.classList = {
      add: (...xs) => xs.forEach((x) => set.add(x)),
      remove: (...xs) => xs.forEach((x) => set.delete(x)),
      toggle: (x, force) => {
        const next = force === undefined ? !set.has(x) : !!force;
        if (next) { set.add(x); } else { set.delete(x); }
        return next;
      },
      contains: (x) => set.has(x)
    };
  }
  set className(val) {
    this._classes.clear();
    for (const part of String(val || '').split(/\s+/).filter(Boolean)) {
      this._classes.add(part);
    }
  }
  get className() { return Array.from(this._classes).join(' '); }
  get firstChild() { return this.children[0] || null; }
  setAttribute() {}
  removeAttribute() {}
  getBoundingClientRect() { return this.rect; }
  replaceChildren() {
    for (const child of this.children) { child.parentElement = null; child.parentNode = null; }
    this.children.length = 0;
  }
  appendChild(child) {
    child.parentElement = this;
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  removeChild(child) {
    const idx = this.children.indexOf(child);
    if (idx >= 0) {
      this.children.splice(idx, 1);
      child.parentElement = null;
      child.parentNode = null;
    }
    return child;
  }
  remove() { if (this.parentNode) { this.parentNode.removeChild(this); } }
  prepend(child) {
    child.parentElement = this;
    child.parentNode = this;
    this.children.unshift(child);
    return child;
  }
  contains(node) {
    let cur = node;
    while (cur) { if (cur === this) { return true; } cur = cur.parentNode; }
    return false;
  }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) { this.listeners.set(type, []); }
    this.listeners.get(type).push(fn);
  }
  dispatch(type, event) {
    for (const fn of (this.listeners.get(type) || [])) { fn(event || { preventDefault() {} }); }
  }
  closest(sel) {
    if (sel === '[hidden]') {
      let cur = this;
      while (cur) {
        if (cur.hidden) { return cur; }
        cur = cur.parentElement;
      }
      return null;
    }
    return null;
  }
  matches(sel) {
    return sel.split(',').map((s) => s.trim()).some((part) => {
      const cleaned = part.replace(/^:scope\s*>\s*/, '');
      const tagMatch = cleaned.match(/^[a-z]+/i);
      if (tagMatch && this.tagName !== tagMatch[0].toUpperCase()) { return false; }
      const classMatches = cleaned.match(/\.[a-z0-9_-]+/gi) || [];
      return classMatches.every((c) => this._classes.has(c.slice(1)));
    });
  }
  querySelectorAll(sel) {
    const out = [];
    const directOnly = sel.includes(':scope >');
    const walk = (node) => {
      for (const child of node.children) {
        if (child.matches(sel)) { out.push(child); }
        if (!directOnly) { walk(child); }
      }
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}

const observers = [];
class FakeMutationObserver {
  constructor(cb) { this.cb = cb; observers.push(this); }
  observe(target) { this.target = target; }
  trigger(records) { this.cb(records); }
}

const timers = new Map();
let nextTimerId = 1;
function flushTimers() {
  for (const [id, fn] of Array.from(timers.entries())) {
    timers.delete(id);
    fn();
  }
}

const context = vm.createContext({
  Element: FakeElement,
  MutationObserver: FakeMutationObserver,
  location: { search: '', hash: '#/', pathname: '/' },
  history: { replaceState() {} },
  URLSearchParams,
  setTimeout: (fn) => { const id = nextTimerId++; timers.set(id, fn); return id; },
  clearTimeout: (id) => { timers.delete(id); },
  window: {
    addEventListener() {},
    matchMedia: () => ({ matches: false }),
    innerHeight: 900,
    innerWidth: 1200
  },
  document: {
    readyState: 'loading',
    documentElement: { dataset: { theme: 'glass' } },
    body: new FakeElement('body'),
    title: '',
    addEventListener() {},
    createElement(tag) { return new FakeElement(tag); },
    getElementById() { return null; },
    querySelector() { return null; },
    querySelectorAll() { return []; }
  },
  observers,
  flushTimers,
  assert
});

vm.runInContext(source, context, { filename: scriptPath });

vm.runInContext(`(() => {
  // 1) 顶栏/分段水平组（.web-tabs / .range-group / .provider-tabs）：无 hover/focus 监听，首次瞬移、切项平滑滑动。
  for (const [sel, cls, tag] of [
    ['.web-tabs', 'web-tab', 'a'],
    ['.range-group', 'range-btn', 'button'],
    ['.provider-tabs', 'provider-tab', 'button']
  ]) {
    const group = new Element('div', [sel.slice(1)], { rect: { left: 0, width: 320 } });
    if (sel === '.web-tabs') { group.appendChild(new Element('span', ['web-tab-pill'])); }
    const first = new Element(tag, [cls, 'active'], { rect: { left: 10, width: 60 } });
    const second = new Element(tag, [cls], { rect: { left: 80, width: 84 } });
    group.appendChild(first);
    group.appendChild(second);

    const cfg = SEGMENT_GROUPS.find((c) => c.selector === sel);
    bindSegmentGroup(group, cfg);
    for (const evt of ['pointerover', 'pointerleave', 'focusin', 'focusout']) {
      assert.equal(group.listeners.has(evt), false, sel + ' must not register ' + evt);
    }
    syncSegmentPill(group, cfg, true);
    const pill = group.querySelector(':scope > .web-tab-pill, :scope > .seg-pill');
    assert.equal(pill.classList.contains('no-transition'), true, sel + ' snaps on first mount');
    assert.equal(pill.style.width, '60px');
    assert.equal(pill.style.transform, 'translate3d(10px, 0, 0)');

    flushTimers();
    assert.equal(pill.classList.contains('no-transition'), false, sel + ' enables transition after 24ms');

    first.classList.remove('active');
    second.classList.add('active');
    observers[observers.length - 1].trigger([{ type: 'attributes', target: second }]);
    assert.equal(pill.classList.contains('no-transition'), false, sel + ' slides smoothly on active change');
    assert.equal(pill.style.width, '84px');
    assert.equal(pill.style.transform, 'translate3d(80px, 0, 0)');
  }

  // 2) 设置页竖向侧栏：支持折叠子组，隐藏子项时自动跳过。
  const side = new Element('nav', ['side'], { rect: { left: 0, width: 200 } });
  const general = new Element('button', ['active'], { rect: { left: 8, width: 184 }, offsetTop: 12, offsetHeight: 34 });
  const subWrap = new Element('div', ['side-group-children'], { hidden: false });
  const promptTab = new Element('button', ['side-sub-tab'], { rect: { left: 8, width: 184 }, offsetTop: 120, offsetHeight: 30 });
  subWrap.appendChild(promptTab);
  side.appendChild(general);
  side.appendChild(subWrap);

  const sideCfg = SEGMENT_GROUPS.find((c) => c.selector === 'nav.side');
  bindSegmentGroup(side, sideCfg);
  syncSegmentPill(side, sideCfg, true);
  flushTimers();
  const sidePill = side.querySelector(':scope > .seg-pill');
  assert.equal(sidePill.style.height, '34px');
  assert.equal(sidePill.style.transform, 'translate3d(0, 12px, 0)');

  general.classList.remove('active');
  promptTab.classList.add('active');
  syncSegmentPill(side, sideCfg, false);
  assert.equal(sidePill.classList.contains('no-transition'), false);
  assert.equal(sidePill.style.height, '30px');
  assert.equal(sidePill.style.transform, 'translate3d(0, 120px, 0)');

  subWrap.hidden = true;
  syncSegmentPill(side, sideCfg, false);
  assert.equal(sidePill.style.height, '34px');
  assert.equal(sidePill.style.transform, 'translate3d(0, 12px, 0)');

  // 3) 列表（.command-list / .provider-list）：clearSegmentList 保留 .seg-pill，重绘切项仍平滑滑动。
  for (const sel of ['.command-list', '.provider-list']) {
    const list = new Element('div', [sel.slice(1)], { rect: { left: 0, width: 220 } });
    const cfg = SEGMENT_GROUPS.find((c) => c.selector === sel);
    bindSegmentGroup(list, cfg);
    const pill = list.querySelector(':scope > .seg-pill');

    const a1 = new Element('button', ['nav-item', 'selected'], { rect: { left: 8, width: 204 }, offsetTop: 4, offsetHeight: 40 });
    const b1 = new Element('button', ['nav-item'], { rect: { left: 8, width: 204 }, offsetTop: 48, offsetHeight: 40 });
    list.appendChild(a1);
    list.appendChild(b1);
    syncSegmentPill(list, cfg, false);
    flushTimers();
    assert.equal(pill.style.opacity, '1');
    assert.equal(pill.style.transform, 'translate3d(0, 4px, 0)');

    // 模拟真实业务重绘：清空旧行并重建，selected 切到第二行。
    clearSegmentList(list);
    assert.equal(list.querySelector(':scope > .seg-pill'), pill, sel + ' keeps existing pill node');
    const a2 = new Element('button', ['nav-item'], { rect: { left: 8, width: 204 }, offsetTop: 4, offsetHeight: 40 });
    const b2 = new Element('button', ['nav-item', 'selected'], { rect: { left: 8, width: 204 }, offsetTop: 48, offsetHeight: 40 });
    list.appendChild(a2);
    list.appendChild(b2);
    observers[observers.length - 1].trigger([{ type: 'childList', addedNodes: [a2, b2], removedNodes: [a1, b1] }]);
    assert.equal(pill.classList.contains('no-transition'), false, sel + ' slides smoothly across list rerender');
    assert.equal(pill.style.transform, 'translate3d(0, 48px, 0)');
  }

  // 4) createSelect / .select-menu：打开先定位再瞬时落位，方向键平滑滑动，关闭重置，缩减选项钳制 active。
  const host = new Element('div', ['select-host']);
  const sel = createSelect(host, {
    value: 'a',
    options: [
      { value: 'a', label: 'Alpha' },
      { value: 'b', label: 'Beta' },
      { value: 'c', label: 'Gamma' }
    ]
  });
  const button = host.querySelector('.select-button');
  button.rect = { left: 20, top: 40, bottom: 72, width: 160, height: 32 };
  const menu = sel.menu;
  menu.rect = { left: 20, top: 76, bottom: 200, width: 160, height: 124 };
  for (const evt of ['pointerover', 'pointerleave', 'focusin', 'focusout']) {
    assert.equal(menu.listeners.has(evt), false, 'select menu must not register ' + evt);
  }
  const origAppend = menu.appendChild.bind(menu);
  menu.appendChild = (child) => {
    const idx = menu.querySelectorAll(':scope > .select-option').length;
    child.offsetTop = 5 + idx * 30;
    child.offsetHeight = 28;
    child.rect = { left: 25, width: 150, top: 80 + idx * 30, height: 28 };
    return origAppend(child);
  };

  button.dispatch('click');
  const menuPill = menu.querySelector(':scope > .seg-pill');
  assert.equal(menu.style.width, '160px', 'reposition runs on open');
  assert.equal(menuPill.classList.contains('no-transition'), true, 'open snaps pill without sliding');
  assert.equal(menuPill.style.transform, 'translate3d(0, 5px, 0)');

  flushTimers();
  assert.equal(menuPill.classList.contains('no-transition'), false);

  button.dispatch('keydown', { key: 'ArrowDown', preventDefault() {} });
  assert.equal(menuPill.classList.contains('no-transition'), false, 'ArrowDown slides smoothly');
  assert.equal(menuPill.style.transform, 'translate3d(0, 35px, 0)');

  // 打开态缩减选项列表时钳制 active，避免胶囊丢失或跳空。
  sel.setOptions([{ value: 'only', label: 'Only' }]);
  assert.equal(menu.querySelectorAll(':scope > .select-option.active').length, 1);
  assert.equal(menuPill.style.transform, 'translate3d(0, 5px, 0)');

  button.dispatch('keydown', { key: 'Escape', preventDefault() {} });
  assert.equal(menuPill.dataset.segmentSized, undefined, 'close resets segmentSized for next open');
})()`, context);
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(harness)
        .arg(&script_path)
        .output()
        .expect("node glass pill regression test starts");
    assert!(
        output.status.success(),
        "glass pill regression test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn hooks_view_dom_ids_and_no_inner_html() {
    let html = read("web.html");
    let js = read("settings_hooks.js");
    for id in [
        "tab-hooks",
        "view-hooks",
        "actions-hooks",
        "hooks-project-host",
        "hook-scope-user",
        "hook-scope-project",
        "hook-scope-repo",
        "hooks-status",
        "hooks-warnings",
        "hooks-list",
        "new-hook-row",
        "hooks-resizer",
        "hook-empty",
        "hook-editor",
        "hook-trust-btn",
        "hook-validate-btn",
        "hook-event-host",
        "hook-type-host",
        "hook-matcher",
        "hook-command",
        "hook-mcp-server",
        "hook-mcp-tool",
        "hook-mcp-input",
        "hook-llm-prompt",
        "hook-max-steps",
        "hook-timeout",
        "hook-on-failure-host",
        "hook-validate-result",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing Hooks DOM id `{id}`"
        );
    }
    assert!(
        !js.contains(".innerHTML") && !js.contains("http://") && !js.contains("https://"),
        "settings_hooks.js must avoid innerHTML and external URLs"
    );
    assert!(
        read("settings.js").contains("'hooks'"),
        "settings.js TAB_KEYS must include hooks"
    );
}

#[test]
fn settings_ai_web_group_and_tabs_contract() {
    let html = read("web.html");
    for id in [
        "tab-group-ai-web",
        "side-group-ai-web-children",
        "tab-deepseek",
        "tab-gemini",
        "tab-grok",
        "view-deepseek",
        "view-gemini",
        "view-grok",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing AI Web DOM id `{id}`"
        );
    }
    assert!(
        html.contains("aria-controls=\"side-group-ai-web-children\"")
            && html.contains(
                "<div id=\"side-group-ai-web-children\" class=\"side-group-children\" hidden>"
            ),
        "AI Web toggle exposes collapsible state with [hidden]"
    );
    for site in ["deepseek", "gemini", "grok"] {
        let view = view_markup(&html, &format!("view-{site}"));
        for suffix in ["enabled", "prompt", "count", "error", "status"] {
            assert!(
                view.contains(&format!("id=\"ai-web-{site}-{suffix}\"")),
                "view-{site} missing ai-web-{site}-{suffix}"
            );
        }
        assert!(
            view.contains(&format!("id=\"actions-{site}\"")),
            "view-{site} missing actions-{site}"
        );
    }

    let js = read("settings_ai_web.js");
    assert!(
        !js.contains(".innerHTML") && !js.contains("http://") && !js.contains("https://"),
        "settings_ai_web.js must avoid innerHTML and external URLs"
    );
    assert!(
        js.contains("/api/ai-web"),
        "settings_ai_web.js wires /api/ai-web"
    );
    assert!(
        js.contains("actionBars[site]"),
        "settings_ai_web.js registers per-site action bars"
    );

    let settings_js = read("settings.js");
    assert!(
        settings_js.contains("'ai-web': {tabs: ['deepseek', 'gemini', 'grok']}")
            && settings_js.contains("syncSideGroupState('ai-web')"),
        "settings.js wires AI Web collapsible group and 3 sub-tabs"
    );
}

#[test]
fn settings_ai_web_dirty_save_reset_and_reload_confirm() {
    if !node_available() {
        eprintln!("skipping ai-web dirty/save/reset/reload check: node not found");
        return;
    }

    let script_path = assets_dir().join("settings_ai_web.js");
    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const scriptPath = process.argv[1];
const source = fs.readFileSync(scriptPath, 'utf8');

function makeNode(id, extra) {
  const classes = new Set();
  const node = Object.assign({
    id,
    checked: true,
    value: '',
    disabled: false,
    hidden: false,
    textContent: '',
    listeners: new Map(),
    classList: {
      toggle(name, force) {
        const next = force === undefined ? !classes.has(name) : !!force;
        if (next) { classes.add(name); } else { classes.delete(name); }
        return next;
      },
      contains(name) { return classes.has(name); }
    },
    addEventListener(type, fn) {
      if (!node.listeners.has(type)) { node.listeners.set(type, []); }
      node.listeners.get(type).push(fn);
    }
  }, extra || {});
  return node;
}

const elements = {};
for (const site of ['deepseek', 'gemini', 'grok']) {
  elements['ai-web-' + site + '-enabled'] = makeNode('ai-web-' + site + '-enabled', { checked: true });
  elements['ai-web-' + site + '-prompt'] = makeNode('ai-web-' + site + '-prompt', { value: '' });
  elements['ai-web-' + site + '-count'] = makeNode('ai-web-' + site + '-count');
  elements['ai-web-' + site + '-error'] = makeNode('ai-web-' + site + '-error', { hidden: true });
  elements['ai-web-' + site + '-status'] = makeNode('ai-web-' + site + '-status');
  elements['actions-' + site] = makeNode('actions-' + site);
}

const apiCalls = [];
const apiHandlers = [];
const confirmCalls = [];
let confirmResult = true;
const toasts = [];

const context = vm.createContext({
  document: {
    getElementById(id) { return elements[id] || null; }
  },
  actionBars: {},
  createActionBar(_hostId, controller) { return controller; },
  refreshActionBars() {},
  showToast(msg, kind) { toasts.push({ msg, kind }); },
  confirm(msg) {
    confirmCalls.push(msg);
    return confirmResult;
  },
  async api(path, opts) {
    apiCalls.push({ path, opts: opts || null });
    assert.ok(apiHandlers.length > 0, 'unexpected api() call to ' + path);
    return apiHandlers.shift()(path, opts);
  },
  assert,
  elements,
  apiCalls,
  apiHandlers,
  confirmCalls,
  toasts,
  setConfirmResult(val) { confirmResult = val; }
});

vm.runInContext(source, context, { filename: scriptPath });

vm.runInContext(`(async () => {
  // 1) Initial load failure disables inputs until reload succeeds.
  apiHandlers.push(async () => { throw new Error('network down'); });
  await loadAiWeb(false);
  for (const site of ['deepseek', 'gemini', 'grok']) {
    assert.equal(elements['ai-web-' + site + '-enabled'].disabled, true, site + ' enabled disabled on initial load error');
    assert.equal(elements['ai-web-' + site + '-prompt'].disabled, true, site + ' prompt disabled on initial load error');
  }
  await saveAiWebPrompts();
  assert.equal(apiCalls.length, 1, 'saveAiWebPrompts is a no-op when nothing is loaded/dirty');

  // 2) Successful reload populates all 3 sites and re-enables inputs.
  apiHandlers.push(async (path) => {
    assert.equal(path, '/api/ai-web');
    return {
      deepseek: { enabled: true, prompt: 'DS init' },
      gemini: { enabled: false, prompt: 'Gem init' },
      grok: { enabled: true, prompt: 'Grok init' },
      maxChars: 32768,
      warning: null
    };
  });
  await loadAiWeb(false);
  for (const site of ['deepseek', 'gemini', 'grok']) {
    assert.equal(elements['ai-web-' + site + '-enabled'].disabled, false, site + ' enabled re-enabled after load');
    assert.equal(elements['ai-web-' + site + '-prompt'].disabled, false, site + ' prompt re-enabled after load');
    assert.equal(aiWebSiteDirty(site), false, site + ' clean after load');
  }
  assert.equal(elements['ai-web-deepseek-enabled'].checked, true);
  assert.equal(elements['ai-web-deepseek-prompt'].value, 'DS init');
  assert.equal(elements['ai-web-gemini-enabled'].checked, false);
  assert.equal(elements['ai-web-gemini-prompt'].value, 'Gem init');
  assert.equal(elements['ai-web-grok-enabled'].checked, true);
  assert.equal(elements['ai-web-grok-prompt'].value, 'Grok init');

  // 3) Editing only deepseek sends ONLY { deepseek: ... } and applies concurrent server state.
  elements['ai-web-deepseek-enabled'].checked = false;
  elements['ai-web-deepseek-prompt'].value = 'DS updated';
  assert.equal(aiWebSiteDirty('deepseek'), true);
  assert.equal(aiWebSiteDirty('gemini'), false);

  apiHandlers.push(async (path, opts) => {
    assert.equal(path, '/api/ai-web');
    assert.equal(opts.method, 'PUT');
    const sent = JSON.parse(opts.body);
    assert.deepEqual(Object.keys(sent), ['deepseek']);
    assert.deepEqual(sent.deepseek, { enabled: false, prompt: 'DS updated' });
    return {
      deepseek: { enabled: false, prompt: 'DS updated' },
      gemini: { enabled: true, prompt: 'Gem concurrent' },
      grok: { enabled: true, prompt: 'Grok init' },
      maxChars: 32768,
      warning: null
    };
  });
  await saveAiWebPrompts();
  assert.equal(aiWebSiteDirty('deepseek'), false);
  assert.equal(elements['ai-web-gemini-enabled'].checked, true);
  assert.equal(elements['ai-web-gemini-prompt'].value, 'Gem concurrent');

  // 4) resetAiWebSite restores baseline.
  elements['ai-web-deepseek-enabled'].checked = true;
  elements['ai-web-deepseek-prompt'].value = 'Temp edit';
  assert.equal(aiWebSiteDirty('deepseek'), true);
  resetAiWebSite('deepseek');
  assert.equal(aiWebSiteDirty('deepseek'), false);
  assert.equal(elements['ai-web-deepseek-enabled'].checked, false);
  assert.equal(elements['ai-web-deepseek-prompt'].value, 'DS updated');

  // 5) loadAiWeb(true) when dirty confirms discard and aborts when confirm returns false.
  elements['ai-web-deepseek-prompt'].value = 'Unsaved draft';
  assert.equal(aiWebSiteDirty('deepseek'), true);
  setConfirmResult(false);
  const callsBeforeCancel = apiCalls.length;
  await loadAiWeb(true);
  assert.equal(confirmCalls.length, 1);
  assert.equal(confirmCalls[0], 'Discard unsaved changes?');
  assert.equal(apiCalls.length, callsBeforeCancel, 'aborted reload must not call api()');
  assert.equal(elements['ai-web-deepseek-prompt'].value, 'Unsaved draft');

  setConfirmResult(true);
  apiHandlers.push(async () => ({
    deepseek: { enabled: false, prompt: 'DS server' },
    gemini: { enabled: true, prompt: 'Gem concurrent' },
    grok: { enabled: true, prompt: 'Grok init' },
    maxChars: 32768,
    warning: null
  }));
  await loadAiWeb(true);
  assert.equal(confirmCalls.length, 2);
  assert.equal(apiCalls.length, callsBeforeCancel + 1);
  assert.equal(aiWebSiteDirty('deepseek'), false);
  assert.equal(elements['ai-web-deepseek-prompt'].value, 'DS server');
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
        .expect("node ai-web dirty/save/reset/reload test starts");
    assert!(
        output.status.success(),
        "ai-web dirty/save/reset/reload test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn tag_attr(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
    Some(decode_entities(
        &tag[start..start + tag[start..].find('"')?],
    ))
}

#[test]
fn web_html_i18n_annotations_have_zh_translations() {
    let (html, dict_js, i18n_js) = (read("web.html"), read("i18n_dict.js"), read("i18n.js"));
    for (name, body) in [("i18n_dict.js", &dict_js), ("i18n.js", &i18n_js)] {
        assert!(
            !body.contains(".innerHTML") && !body.contains("http://") && !body.contains("https://"),
            "{name}"
        );
    }
    assert!(read("theme.css").contains(".web-lang-select .select-button"));
    let (mut required, mut rest) = (Vec::new(), html.as_str());
    while let Some(lt) = rest.find('<') {
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let tag = &rest[lt..lt + gt + 1];
        rest = &rest[lt + gt + 1..];
        if tag.starts_with("</") || tag.starts_with("<!") {
            continue;
        }
        if tag.contains("data-i18n ") || tag.contains("data-i18n>") || tag.contains("data-i18n=\"")
        {
            let name = tag[1..]
                .split(|c: char| c.is_whitespace() || c == '>')
                .next()
                .unwrap_or("");
            let end = rest.find(&format!("</{name}>")).expect("closing tag");
            assert!(
                !rest[..end].contains('<'),
                "data-i18n wraps child tag: {tag}"
            );
            required
                .push(tag_attr(tag, "data-i18n").unwrap_or_else(|| decode_entities(&rest[..end])));
        }
        if tag.contains("data-i18n-legend") {
            let s = rest.find("<legend>").expect("legend") + 8;
            required.push(decode_entities(
                &rest[s..s + rest[s..].find("</legend>").expect("</legend>")],
            ));
        }
        for (ia, ta) in [
            ("data-i18n-placeholder", "placeholder"),
            ("data-i18n-aria", "aria-label"),
            ("data-i18n-title", "title"),
        ] {
            if tag.contains(ia) {
                required.push(tag_attr(tag, ia).or_else(|| tag_attr(tag, ta)).expect(ta));
            }
        }
    }
    assert!(required.len() >= 250, "only {} i18n keys", required.len());
    let shell_keys = "Language|Theme|Theme: Default|Theme: Glass|lx-tui · Settings|lx-tui · Usage|lx-tui · Todo|Loading overview…|Loading settings…|Loading usage…|Loading todos…|Failed to save theme: {msg}|Failed to save language: {msg}|Failed to initialise {view}: {msg}";
    required.extend(shell_keys.split('|').map(str::to_string));
    let zh_keys: HashSet<String> = dict_js
        .lines()
        .filter_map(|line| {
            let t = line.trim();
            let q = t.chars().next().filter(|c| *c == '\'' || *c == '"')?;
            let (k, v) = t[1..].split_once(&format!("{q}:"))?;
            (v.trim().trim_end_matches(',').len() > 2 && !k.contains('\\')).then(|| k.to_string())
        })
        .collect();
    for key in required {
        assert!(
            zh_keys.contains(&key),
            "I18N_ZH missing non-empty translation for `{key}`"
        );
    }
}

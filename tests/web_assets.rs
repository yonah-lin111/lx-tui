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
    "settings.js",
    "settings_models_card.js",
    "settings_models.js",
    "settings_connect.js",
    "settings_mcp.js",
    "settings_skills.js",
    "settings_subagents.js",
    "settings_sandbox.js",
    "settings_openclaw.js",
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
        "openclaw-url",
        "openclaw-token",
        "openclaw-token-toggle",
        "openclaw-detect-btn",
        "openclaw-test-btn",
        "openclaw-clear-token-btn",
        "openclaw-test-result",
        "openclaw-agent-host",
        "openclaw-in-app-alerts",
        "openclaw-desktop-notify",
        "openclaw-bg-connect",
        "openclaw-overview-status",
        "openclaw-overview-version",
        "openclaw-overview-agents",
        "openclaw-overview-model",
        "openclaw-overview-limits",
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

const elements = {
  'openclaw-enabled': { checked: true },
  'openclaw-url': { value: '' },
  'openclaw-token': { value: '', type: 'password', placeholder: '' },
  'openclaw-token-toggle': { classList: { toggle() {}, remove() {} }, setAttribute() {} },
  'openclaw-clear-token-btn': { classList: { toggle() {} }, disabled: true },
  'openclaw-agent-host': {},
  'openclaw-in-app-alerts': { checked: true },
  'openclaw-desktop-notify': { checked: true },
  'openclaw-bg-connect': { checked: true },
  'openclaw-guide': { textContent: '' },
  'openclaw-test-btn': { disabled: false },
  'openclaw-test-result': { className: '', textContent: '' },
  'openclaw-overview-status': { textContent: '' },
  'openclaw-overview-version': { textContent: '' },
  'openclaw-overview-agents': { textContent: '' },
  'openclaw-overview-model': { textContent: '' },
  'openclaw-overview-limits': { textContent: '' },
  'actions-openclaw': {}
};

const apiResponses = [
  {
    config: {
      auth_token: '',
      background_connect: true,
      default_agent: '',
      desktop_notifications: true,
      enabled: true,
      gateway_url: 'ws://127.0.0.1:18789',
      has_token: true,
      in_app_alerts: true,
      token_preview: 'my-s...-tok'
    },
    detected: { installed: true, configured_agents: ['main', 'lily'], has_token: true },
    runtime_status: null,
    warning: null
  },
  {
    installed: true,
    gateway_url: 'ws://127.0.0.1:18789',
    auth_token: 'tok-local',
    default_agent: 'lily',
    configured_agents: ['main', 'lily']
  },
  {
    ok: true,
    version: '2026.9.3',
    agents: ['main', 'lily', 'amy'],
    default_model: 'google/gemini-3.8-flash',
    max_image_bytes: 6291456,
    max_attachment_bytes: 19464192
  },
  {
    ok: true,
    config: {
      auth_token: '',
      background_connect: true,
      default_agent: 'lily',
      desktop_notifications: true,
      enabled: true,
      gateway_url: 'ws://127.0.0.1:18789',
      has_token: true,
      in_app_alerts: true,
      token_preview: 'tok-...ocal'
    },
    detected: { installed: true, configured_agents: ['main', 'lily'], has_token: true },
    runtime_status: null
  }
];

const context = vm.createContext({
  document: {
    getElementById(id) {
      return elements[id] || null;
    }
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
  createActionBar(_hostId, controller) {
    return controller;
  },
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
  assert.equal(elements['openclaw-token'].value, '');
  assert.ok(elements['openclaw-token'].placeholder.includes('my-s...-tok'));
  assert.equal(elements['openclaw-clear-token-btn'].disabled, false);

  clearOpenClawToken();
  assert.equal(openclawDirty(), true, 'clearOpenClawToken must mark OpenClaw dirty');
  resetOpenClaw();
  assert.equal(openclawDirty(), false, 'resetOpenClaw must restore saved token state');
  assert.ok(elements['openclaw-token'].placeholder.includes('my-s...-tok'));

  await detectLocalOpenClaw();
  assert.equal(openclawDirty(), true, 'detectLocalOpenClaw must mark OpenClaw dirty');
  assert.equal(elements['openclaw-token'].value, 'tok-local');
  assert.equal(openclawAgentSelect.value(), 'lily');

  toggleOpenClawTokenVisibility();
  assert.equal(elements['openclaw-token'].type, 'text');
  resetOpenClawTokenReveal();
  assert.equal(elements['openclaw-token'].type, 'password');

  await testOpenClawConnection();
  assert.equal(elements['openclaw-overview-version'].textContent, '2026.9.3');
  assert.equal(elements['openclaw-overview-model'].textContent, 'google/gemini-3.8-flash');

  await saveOpenClaw();
  assert.equal(openclawDirty(), false, 'saveOpenClaw must clear dirty state');
  assert.equal(elements['openclaw-token'].value, '', 'saveOpenClaw must keep input empty after redacted response');
  assert.ok(elements['openclaw-token'].placeholder.includes('tok-...ocal'));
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

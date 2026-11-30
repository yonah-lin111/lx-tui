//! OpenClaw Web 设置视图 DOM 契约与 Node VM 基线/探测回归测试。

use std::process::Command;

use super::{assets_dir, node_available, read};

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

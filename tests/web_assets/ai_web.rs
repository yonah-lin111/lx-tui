//! AI Web 设置页 DOM 契约与 dirty/save/reset/reload 行为测试。

use std::process::Command;

use super::{assets_dir, node_available, read, view_markup};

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

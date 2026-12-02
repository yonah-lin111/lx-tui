//! Web 控制台全量 i18n 字典覆盖与无重复键契约测试。

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets")
}

#[test]
fn i18n_dict_has_no_duplicate_keys_and_covers_all_js_translation_literals() {
    let probe = Command::new("node").arg("--version").output();
    if probe.is_err() {
        return;
    }
    let dir = assets_dir();
    let script = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const dir = process.argv[1];
const dictSrc = fs.readFileSync(path.join(dir, 'i18n_dict.js'), 'utf8');
const seen = new Set();
const dups = [];
for (const line of dictSrc.split('\n')) {
  const m = line.match(/^\s*('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")\s*:/);
  if (!m) continue;
  const key = vm.runInNewContext(m[1]);
  if (seen.has(key)) dups.push(key);
  seen.add(key);
}
if (dups.length > 0) {
  console.error('Duplicate I18N_ZH keys:', dups);
  process.exit(1);
}
const ctx = {};
vm.runInNewContext(dictSrc + '\nthis.__D = I18N_ZH;', ctx);
const dict = ctx.__D;
const extractVars = (s) => Array.from(new Set(String(s).match(/\{[a-zA-Z0-9_]+\}/g) || [])).sort();
const placeholderMismatches = [];
for (const [k, v] of Object.entries(dict)) {
  if (typeof v !== 'string' || v.trim().length === 0) {
    console.error('Empty I18N_ZH value for key:', k);
    process.exit(1);
  }
  const ek = extractVars(k);
  const ev = extractVars(v);
  if (ek.length !== ev.length || ek.some((p, i) => p !== ev[i])) {
    placeholderMismatches.push(k + ' => ' + v);
  }
}
if (placeholderMismatches.length > 0) {
  console.error('Placeholder mismatch in I18N_ZH:\n' + placeholderMismatches.join('\n'));
  process.exit(1);
}
const files = fs.readdirSync(dir)
  .filter((f) => f.endsWith('.js') && f !== 'i18n_dict.js' && f !== 'i18n.js');
const re = /\b(?:t|tf|webTranslate|webTranslateFormat)\(\s*('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")/g;
const missing = [];
for (const f of files) {
  const src = fs.readFileSync(path.join(dir, f), 'utf8');
  let m;
  while ((m = re.exec(src))) {
    const key = vm.runInNewContext(m[1]);
    if (!Object.prototype.hasOwnProperty.call(dict, key)) {
      missing.push(f + ': ' + key);
    }
  }
}
if (missing.length > 0) {
  console.error('Missing I18N_ZH keys:\n' + missing.join('\n'));
  process.exit(1);
}
"#;
    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&dir)
        .output()
        .expect("run node i18n coverage check");
    assert!(
        output.status.success(),
        "i18n check failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn i18n_dict_has_substantial_zh_coverage_and_no_forbidden_patterns() {
    let dict = std::fs::read_to_string(assets_dir().join("i18n_dict.js"))
        .expect("read assets/i18n_dict.js");
    assert!(!dict.contains(".innerHTML"));
    assert!(!dict.contains("http://") && !dict.contains("https://"));
    let keys: HashSet<&str> = dict
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let rest = trimmed.strip_prefix('\'')?;
            let (k, _) = rest.split_once("':")?;
            Some(k)
        })
        .collect();
    assert!(
        keys.len() >= 800,
        "expected >= 800 i18n entries, found {}",
        keys.len()
    );
}

#[test]
fn i18n_runtime_and_editor_draft_regression_checks() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let dir = assets_dir();
    let script = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const dir = process.argv[1];
const read = (name) => fs.readFileSync(path.join(dir, name), 'utf8');

function makeNode(tag, id) {
  const classes = new Set();
  const attrs = {};
  const node = {
    tagName: (tag || 'DIV').toUpperCase(),
    id: id || '',
    children: [],
    childNodes: [],
    dataset: {},
    style: { setProperty() {} },
    textContent: '',
    value: '',
    checked: false,
    disabled: false,
    hidden: false,
    readOnly: false,
    type: 'text',
    placeholder: '',
    title: '',
    listeners: new Map(),
    classList: {
      add(...xs) { xs.forEach((x) => classes.add(x)); },
      remove(...xs) { xs.forEach((x) => classes.delete(x)); },
      toggle(x, force) {
        const next = force === undefined ? !classes.has(x) : !!force;
        if (next) { classes.add(x); } else { classes.delete(x); }
        return next;
      },
      contains(x) { return classes.has(x); }
    },
    set className(val) {
      classes.clear();
      String(val || '').split(/\s+/).filter(Boolean).forEach((c) => classes.add(c));
    },
    get className() { return Array.from(classes).join(' '); },
    get firstChild() { return node.children[0] || null; },
    appendChild(child) { node.children.push(child); node.childNodes = node.children; return child; },
    removeChild(child) {
      const i = node.children.indexOf(child);
      if (i >= 0) { node.children.splice(i, 1); }
      node.childNodes = node.children;
      return child;
    },
    replaceChildren(...items) { node.children = items.slice(); node.childNodes = node.children; },
    setAttribute(k, v) { attrs[k] = String(v); },
    getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
    removeAttribute(k) { delete attrs[k]; },
    addEventListener(type, fn) {
      if (!node.listeners.has(type)) { node.listeners.set(type, []); }
      node.listeners.get(type).push(fn);
    },
    querySelectorAll() { return []; },
    querySelector() { return null; },
    focus() {}
  };
  return node;
}

function makeSelectFactory(aliveMenus) {
  return function createSelect(host, opts) {
    if (host && host._selectInstance && typeof host._selectInstance.destroy === 'function') {
      host._selectInstance.destroy();
    }
    const menu = { opts };
    aliveMenus.add(menu);
    let current = opts.value === undefined ? '' : opts.value;
    let options = opts.options || [];
    let aria = opts.ariaLabel || '';
    const inst = {
      value: () => current,
      setValue: (v) => { current = v; },
      setOptions: (o, v) => {
        options = o || [];
        if (v !== undefined) { current = v; }
        if (!options.some((opt) => opt.value === current)) { current = ''; }
      },
      setDisabled: (d) => { if (host) { host.disabled = !!d; } },
      setAriaLabel: (a) => { aria = a; },
      getOptions: () => options,
      getAriaLabel: () => aria,
      destroy: () => { aliveMenus.delete(menu); }
    };
    if (host) { host._selectInstance = inst; }
    return inst;
  };
}

// 1) loadWebLanguage() must NOT call applyWebLanguage twice when SSR lang matches /api/state.
(async () => {
  let serverLang = 'zh';
  const langEl = makeNode('div', 'web-lang-select');
  const ctx = vm.createContext({
    URLSearchParams,
    token: 'tok',
    document: {
      documentElement: { dataset: { lang: 'zh' }, lang: 'zh-CN' },
      getElementById: (id) => (id === 'web-lang-select' ? langEl : null),
      querySelectorAll: () => []
    },
    createSelect: makeSelectFactory(new Set()),
    refreshWebShellLabels() {},
    syncSegmentPills() {},
    showToast() {},
    fetch: async () => ({ ok: true, json: async () => ({ config: { web_language: serverLang } }) })
  });
  vm.runInContext(read('i18n_dict.js') + '\n' + read('i18n.js'), ctx);
  const applyLog = [];
  const origApply = ctx.applyWebLanguage;
  ctx.applyWebLanguage = (lang) => { applyLog.push(lang); return origApply(lang); };
  ctx.initWebLang();
  await new Promise((r) => setTimeout(r, 10));
  assert.deepEqual(applyLog, ['zh'], 'matching SSR lang must not trigger duplicate applyWebLanguage');
  assert.equal(vm.runInContext('webLangPersisted', ctx), 'zh');

  serverLang = 'en';
  await ctx.loadWebLanguage();
  assert.deepEqual(applyLog, ['zh', 'en'], 'differing /api/state lang must trigger applyWebLanguage');
  assert.equal(ctx.getWebLang(), 'en');
  assert.equal(vm.runInContext('webLangPersisted', ctx), 'en');
})().then(async () => {
  // 2) MCP, Skills, Home, Sandbox, OpenClaw regression checks in shared i18n VM.
  const aliveMenus = new Set();
  const nodes = {};
  const getEl = (id) => {
    if (!nodes[id]) { nodes[id] = makeNode('div', id); }
    return nodes[id];
  };
  let mockApi = async () => ({});
  const ctx = vm.createContext({
    URLSearchParams,
    token: 'tok',
    window: { confirm: () => true, open: () => null },
    document: {
      documentElement: { dataset: { lang: 'en' }, lang: 'en' },
      getElementById: getEl,
      createElement: (tag) => makeNode(tag),
      querySelectorAll: () => [],
      querySelector: () => null
    },
    domEl: (tag, cls, text) => {
      const n = makeNode(tag);
      if (cls) { n.className = cls; }
      if (text !== undefined && text !== null) { n.textContent = String(text); }
      return n;
    },
    createSelect: makeSelectFactory(aliveMenus),
    clearSegmentList: (el) => { if (el) { el.replaceChildren(); } },
    actionBars: {},
    createActionBar: (_id, ctrl) => ctrl,
    refreshActionBars() {},
    showToast() {},
    refreshWebShellLabels() {},
    syncSegmentPills() {},
    fetch: async () => ({ ok: false }),
    api: (p, opts) => mockApi(p, opts),
    apiGet: (p, params) => mockApi(p, params),
    homeRenderHeatmap() {},
    formatNumber: (v) => String(v || 0),
    formatCompact: (v) => String(v || 0),
    formatUsd: (v) => String(v || '--'),
    formatPercent: (v) => String(v || 0) + '%',
    calcCacheHitRate: () => null
  });
  vm.runInContext(
    'let state = null;\n' +
    read('i18n_dict.js') + '\n' + read('i18n.js') + '\n' +
    read('settings_commands.js') + '\n' + read('settings_docs.js') + '\n' +
    read('settings_mcp.js') + '\n' + read('settings_skills.js') + '\n' +
    read('settings_sandbox.js') + '\n' + read('settings_openclaw.js') + '\n' +
    read('settings_ai_web.js') + '\n' +
    read('home.js'),
    ctx
  );

  // 2a) MCP preserves unfinished multiline #mcp-env and #mcp-args verbatim across language switch.
  mockApi = async () => ({
    servers: [{
      scope: 'user',
      name: 'github',
      status: 'ready',
      secret_flags: { bearer_token: true },
      config: { enabled: true, transport: 'stdio', command: 'npx', args: ['-y'], env: { FOO: '1' }, env_vars: [] }
    }],
    projects: [{ scope: 'proj', name: 'Proj', trusted: true }]
  });
  await ctx.loadMcp(true);
  ctx.selectMcpServer(vm.runInContext('mcpState', ctx).servers[0]);
  getEl('mcp-env').value = 'FOO=1\nPARTIAL_KEY';
  getEl('mcp-args').value = '--flag\n';
  getEl('mcp-auth-host')._selectInstance.setValue('bearer');
  getEl('mcp-auth-host').dataset.value = 'bearer';
  const beforeSwitchMenus = aliveMenus.size;

  ctx.applyWebLanguage('zh');
  assert.equal(getEl('mcp-env').value, 'FOO=1\nPARTIAL_KEY');
  assert.equal(getEl('mcp-args').value, '--flag\n');
  assert.equal(getEl('mcp-legend').textContent, '编辑 github');
  assert.equal(getEl('mcp-bearer-token').placeholder, '已设置；留空则保持不变');
  assert.equal(getEl('mcp-auth-host')._selectInstance.value(), 'bearer');
  assert.equal(aliveMenus.size, beforeSwitchMenus, 'MCP language switch must not leak select menus');

  ctx.applyWebLanguage('en');
  assert.equal(getEl('mcp-env').value, 'FOO=1\nPARTIAL_KEY');
  assert.equal(getEl('mcp-args').value, '--flag\n');

  // 2b) Skills preserves raw input values & selection across language switch.
  mockApi = async (p) => (p.startsWith('/api/skills/detail')
    ? { description: 'desc', body: 'body', scope: 'user' }
    : { entries: [{ path: '/tmp/s/SKILL.md', name: 'sk', scope: 'user', source: 'lx', editable: true, enabled: true }], errors: [], projects: [] });
  await ctx.loadSkills(true);
  ctx.selectSkill(vm.runInContext('skillsState', ctx).entries[0]);
  ctx.newSkill();
  getEl('skill-name').value = '  draft-skill  ';
  getEl('skill-body').value = 'line1\n  ';
  ctx.applyWebLanguage('zh');
  assert.equal(getEl('skill-name').value, '  draft-skill  ');
  assert.equal(getEl('skill-body').value, 'line1\n  ');
  assert.equal(getEl('skill-legend').textContent, '新建技能');

  // 2c) Home skeleton, load error, and loading onWebLangChange localize the 3 labels.
  ctx.applyWebLanguage('zh');
  mockApi = async () => { throw new Error('home down'); };
  await ctx.initHomeView();
  assert.equal(getEl('home-usage-tokens-label').textContent, 'Token（7 天）');
  assert.equal(getEl('home-todo-completion-label').textContent, '待办完成率（7 天）');
  assert.equal(getEl('home-heatmap-note').textContent, '点击任意活跃日期前往用量页查看');
  ctx.applyWebLanguage('en');
  assert.equal(getEl('home-usage-tokens-label').textContent, 'Tokens (7d)');
  assert.equal(getEl('home-todo-completion-label').textContent, 'Todo Completion (7d)');
  assert.equal(getEl('home-heatmap-note').textContent, 'Click any active day to inspect in Usage');
  vm.runInContext("homeState.statusKind = 'loading';", ctx);
  ctx.applyWebLanguage('zh');
  assert.equal(getEl('home-usage-tokens-label').textContent, 'Token（7 天）');
  assert.equal(getEl('home-todo-completion-label').textContent, '待办完成率（7 天）');
  assert.equal(getEl('home-heatmap-note').textContent, '点击任意活跃日期前往用量页查看');

  // 2d) Sandbox load failure sets #sandbox-rules to Rules: unavailable in both languages.
  ctx.applyWebLanguage('en');
  mockApi = async () => { throw new Error('boom'); };
  await ctx.loadSandbox(true);
  assert.equal(getEl('sandbox-rules').textContent, 'Rules: unavailable');
  ctx.applyWebLanguage('zh');
  assert.equal(getEl('sandbox-rules').textContent, '规则：不可用');

  // 2e) OpenClaw preserves token reveal on same host/import and re-renders paste hint + probe result on lang change.
  getEl('openclaw-host-token').type = 'password';
  getEl('openclaw-import-token').type = 'password';
  mockApi = async (p) => {
    if (p === '/api/openclaw') {
      return {
        config: { enabled: true, default_gateway: 'local', gateways: [
          { id: 'local', name: 'Local', gateway_url: 'ws://127.0.0.1:18789', has_token: true },
          { id: 'mac', name: 'Mac', gateway_url: 'ws://192.168.1.9:18789', has_token: false }
        ]},
        device_id: 'dev-1'
      };
    }
    return { status: 'pairing_required', device_id: 'dev-1', request_id: '', approve_command: 'openclaw devices list' };
  };
  await ctx.loadOpenClaw(true);
  vm.runInContext("openclawEditingId = 'local'; renderOpenClawHostEditor();", ctx);
  ctx.togglePasswordInputReveal('openclaw-host-token', 'openclaw-host-token-toggle', 'token');
  ctx.togglePasswordInputReveal('openclaw-import-token', 'openclaw-import-token-toggle', 'token');
  assert.equal(getEl('openclaw-host-token').type, 'text');
  assert.equal(getEl('openclaw-import-token').type, 'text');

  getEl('openclaw-import-paste').value = 'wss://192.168.1.9:18789?token=abc';
  ctx.applySmartPasteToImportForm();
  await ctx.runImportOpenClawProbe(true);
  ctx.applyWebLanguage('en');
  assert.equal(getEl('openclaw-import-paste-hint').textContent, 'Parsed scheme, host, port, token.');
  assert.equal(getEl('openclaw-import-result').textContent, 'Reachable, waiting for device pairing approval.');
  assert.equal(getEl('openclaw-import-request-id').textContent, 'pending');
  assert.equal(getEl('openclaw-host-token').type, 'text');
  assert.equal(getEl('openclaw-import-token').type, 'text');
  assert.equal(getEl('openclaw-host-token-toggle').getAttribute('aria-label'), 'Hide token');

  ctx.applyWebLanguage('zh');
  assert.equal(getEl('openclaw-import-paste-hint').textContent, '已解析：协议, 主机, 端口, Token。');
  assert.equal(getEl('openclaw-import-result').textContent, '网关可达，等待设备配对审批。');
  assert.equal(getEl('openclaw-import-request-id').textContent, '待定');
  assert.equal(getEl('openclaw-host-token').type, 'text');
  assert.equal(getEl('openclaw-import-token').type, 'text');
  assert.equal(getEl('openclaw-host-token-toggle').getAttribute('aria-label'), '隐藏 Token');

  vm.runInContext("openclawEditingId = 'mac'; renderOpenClawHostEditor();", ctx);
  assert.equal(getEl('openclaw-host-token').type, 'password', 'switching host must reset token reveal');

  // 2f) AI Web preserves unsaved prompt draft and enabled toggle across language switch.
  ctx.applyWebLanguage('en');
  mockApi = async () => ({
    deepseek: { enabled: true, prompt: 'Saved prompt' },
    gemini: { enabled: false, prompt: '' },
    grok: { enabled: true, prompt: '' },
    maxChars: 32768,
    warning: null
  });
  await ctx.loadAiWeb(true);
  getEl('ai-web-deepseek-prompt').value = 'Unsaved </system_prompt> draft';
  getEl('ai-web-deepseek-enabled').checked = false;
  ctx.renderAiWebMeta();
  assert.equal(getEl('ai-web-deepseek-error').textContent, 'Prompt must not contain </system_prompt>');
  ctx.applyWebLanguage('zh');
  assert.equal(getEl('ai-web-deepseek-prompt').value, 'Unsaved </system_prompt> draft');
  assert.equal(getEl('ai-web-deepseek-enabled').checked, false);
  assert.equal(getEl('ai-web-deepseek-error').textContent, '提示词不能包含 </system_prompt>');
  ctx.applyWebLanguage('en');
  assert.equal(getEl('ai-web-deepseek-prompt').value, 'Unsaved </system_prompt> draft');
  assert.equal(
    ctx.validateAiWebPromptText('bad\u0085nel'),
    'Prompt contains unsupported control characters'
  );
  ctx.applyWebLanguage('zh');
  assert.equal(
    ctx.validateAiWebPromptText('bad\u0085nel'),
    '提示词包含不支持的控制字符'
  );

  // 2g) Docs commands keeps Loading… before state arrives, preserves drafts across lang switch, and closes new draft on Reload(true).
  ctx.applyWebLanguage('en');
  ctx.renderDocsCommands();
  assert.equal(getEl('docs-commands-status').textContent, 'Loading…');
  ctx.applyWebLanguage('zh');
  ctx.refreshDocsCommandI18n();
  assert.equal(getEl('docs-commands-status').textContent, '加载中…');
  ctx.applyWebLanguage('en');
  ctx.applyDocsCommandsData([{ name: 'standup', description: 'Daily', body: '## Today' }], true);
  assert.equal(getEl('docs-commands-status').textContent, '1 command(s)');
  ctx.newDocsCommand();
  getEl('docs-cmd-name').value = 'weekly';
  getEl('docs-cmd-description').value = 'Weekly note';
  getEl('docs-cmd-body').value = '# Weekly\n';
  ctx.applyWebLanguage('zh');
  ctx.refreshDocsCommandI18n();
  assert.equal(getEl('docs-cmd-name').value, 'weekly');
  assert.equal(getEl('docs-cmd-body').value, '# Weekly\n');
  assert.equal(getEl('docs-editor-legend').textContent, '新建命令');
  assert.equal(ctx.docsCommandsDirty(), true);
  ctx.applyDocsCommandsData([{ name: 'standup', description: 'Daily', body: '## Today' }], true);
  assert.equal(getEl('docs-editor').classList.contains('hidden'), true);
  assert.equal(getEl('docs-editor-empty').classList.contains('hidden'), false);
  assert.equal(ctx.docsCommandsDirty(), false);
}).catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&dir)
        .output()
        .expect("node i18n runtime regression test starts");
    assert!(
        output.status.success(),
        "i18n runtime regression test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

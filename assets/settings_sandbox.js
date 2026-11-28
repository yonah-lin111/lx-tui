// ===== Sandbox view =====
if (typeof t !== 'function') { globalThis.t = (s) => (s == null ? '' : String(s)); }
if (typeof tf !== 'function') { globalThis.tf = (s, v) => Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(v[k] == null ? '' : String(v[k])), t(s)); }
if (typeof onWebLangChange !== 'function') { globalThis.onWebLangChange = () => () => {}; }

let sandboxState = null;
let sandboxBaseline = null;
let sandboxCapabilities = null;
let sandboxRules = null;
let sandboxWarning = null;
let sandboxLoadError = '';
let sandboxModeSelect = null;
let sandboxEscalationSelect = null;

function sandboxModeOptions() {
  return [
    {value: 'read-only', label: t('Read Only')},
    {value: 'workspace-write', label: t('Workspace Write')},
    {value: 'danger-full-access', label: t('Full Access')}
  ];
}

function sandboxEscalationOptions() {
  return [
    {value: 'ask', label: t('Ask')},
    {value: 'never', label: t('Never')}
  ];
}

function initSandboxSelects() {
  sandboxModeSelect = createSelect(document.getElementById('sandbox-mode-host'), {
    ariaLabel: t('Default sandbox mode'),
    value: 'workspace-write',
    options: sandboxModeOptions()
  });
  sandboxEscalationSelect = createSelect(document.getElementById('sandbox-escalation-host'), {
    ariaLabel: t('Escalation requests'),
    value: 'ask',
    options: sandboxEscalationOptions()
  });
}

function sandboxValues() {
  return {
    mode: sandboxModeSelect ? sandboxModeSelect.value() : 'workspace-write',
    network_access: document.getElementById('sandbox-network').checked,
    escalation: sandboxEscalationSelect ? sandboxEscalationSelect.value() : 'ask',
    writable_roots: document.getElementById('sandbox-roots').value
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line.length > 0)
  };
}

function sandboxDirty() {
  if (!sandboxBaseline) { return false; }
  return JSON.stringify(sandboxValues()) !== JSON.stringify(sandboxBaseline);
}

function renderSandboxStatus() {
  const status = document.getElementById('sandbox-status');
  if (status) {
    let text = sandboxCapabilities
      ? tf('Process sandbox: {mode}', {mode: sandboxCapabilities.process_sandbox})
      : '';
    if (sandboxCapabilities && sandboxCapabilities.reason) {
      text += (text ? ' — ' : '') + t(sandboxCapabilities.reason);
    }
    if (sandboxWarning) {
      const warn = tf('Warning: {msg}', {msg: sandboxWarning});
      text += (text ? ' · ' : '') + warn;
    }
    status.textContent = text;
  }
  const rules = document.getElementById('sandbox-rules');
  if (rules) {
    if (sandboxRules) {
      const loaded = sandboxRules.loaded_files || 0;
      const total = sandboxRules.total_files || 0;
      rules.textContent = tf('Rules: {dir} ({loaded}/{total} files loaded)', {
        dir: sandboxRules.directory,
        loaded: loaded,
        total: total
      });
      if (sandboxRules.errors && sandboxRules.errors.length > 0) {
        rules.textContent += ' — ' + sandboxRules.errors.join('; ');
      }
    } else {
      rules.textContent = t('Rules: unavailable');
    }
  }
}

function renderSandbox() {
  if (!sandboxState) { return; }
  if (sandboxModeSelect) { sandboxModeSelect.setValue(sandboxState.mode || 'workspace-write'); }
  document.getElementById('sandbox-network').checked = !!sandboxState.network_access;
  if (sandboxEscalationSelect) { sandboxEscalationSelect.setValue(sandboxState.escalation || 'ask'); }
  document.getElementById('sandbox-roots').value = (
    Array.isArray(sandboxState.writable_roots) ? sandboxState.writable_roots : []
  ).join('\n');
  renderSandboxStatus();
}

async function openSandboxRules() {
  try {
    await api('/api/sandbox/open-rules', {method: 'POST'});
    showToast(t('Opened rules folder'), 'ok');
  } catch (error) {
    showToast(error.message, 'error');
  }
}

function resetSandbox() {
  if (!sandboxBaseline) { return; }
  sandboxState = JSON.parse(JSON.stringify(sandboxBaseline));
  renderSandbox();
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

async function loadSandbox(force) {
  if (sandboxState && !force) { return; }
  const host = document.getElementById('sandbox-status');
  const rulesHost = document.getElementById('sandbox-rules');
  sandboxLoadError = '';
  if (host) { host.textContent = t('Loading…'); }
  if (rulesHost && !sandboxState) { rulesHost.textContent = t('Loading…'); }
  try {
    const payload = await api('/api/sandbox');
    sandboxState = payload.config || {};
    sandboxCapabilities = payload.capabilities || null;
    sandboxRules = payload.rules || null;
    sandboxWarning = payload.warning || null;
    sandboxLoadError = '';
    renderSandbox();
    // 必须先渲染控件再经 sandboxValues() 采集基线，确保键序、布尔值与
    // writable_roots 规范化口径与 sandboxDirty() 严格同源。
    sandboxBaseline = sandboxValues();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    if (sandboxWarning) {
      showToast(sandboxWarning, 'error');
    }
  } catch (error) {
    sandboxLoadError = error.message;
    if (host) { host.textContent = error.message; }
    if (rulesHost) { rulesHost.textContent = t('Rules: unavailable'); }
    showToast(error.message, 'error');
  }
}

async function saveSandbox() {
  try {
    const payload = await api('/api/sandbox', {
      method: 'PUT',
      body: JSON.stringify(sandboxValues())
    });
    sandboxState = payload.config || sandboxValues();
    sandboxCapabilities = payload.capabilities || sandboxCapabilities;
    sandboxRules = payload.rules || sandboxRules;
    sandboxWarning = payload.warning || null;
    renderSandbox();
    sandboxBaseline = sandboxValues();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast(t('Sandbox settings saved'), 'ok');
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}

initSandboxSelects();

onWebLangChange(() => {
  if (sandboxModeSelect && typeof sandboxModeSelect.setOptions === 'function') {
    sandboxModeSelect.setOptions(sandboxModeOptions(), sandboxModeSelect.value());
  }
  if (sandboxModeSelect && typeof sandboxModeSelect.setAriaLabel === 'function') {
    sandboxModeSelect.setAriaLabel(t('Default sandbox mode'));
  }
  if (sandboxEscalationSelect && typeof sandboxEscalationSelect.setOptions === 'function') {
    sandboxEscalationSelect.setOptions(sandboxEscalationOptions(), sandboxEscalationSelect.value());
  }
  if (sandboxEscalationSelect && typeof sandboxEscalationSelect.setAriaLabel === 'function') {
    sandboxEscalationSelect.setAriaLabel(t('Escalation requests'));
  }
  if (!sandboxState) {
    const host = document.getElementById('sandbox-status');
    const rules = document.getElementById('sandbox-rules');
    if (sandboxLoadError) {
      if (rules) { rules.textContent = t('Rules: unavailable'); }
    } else {
      if (host) { host.textContent = t('Loading…'); }
      if (rules) { rules.textContent = t('Loading…'); }
    }
    return;
  }
  renderSandboxStatus();
});

actionBars.sandbox = createActionBar('actions-sandbox', {
  isDirty: sandboxDirty,
  save: saveSandbox,
  reset: resetSandbox
});

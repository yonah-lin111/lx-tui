// ===== OpenClaw view: 多主机配置管理与局域网一键导入 =====

if (typeof t !== 'function') { globalThis.t = (s) => (s == null ? '' : String(s)); }
if (typeof tf !== 'function') { globalThis.tf = (s, v) => Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(v[k] == null ? '' : String(v[k])), t(s)); }
if (typeof onWebLangChange !== 'function') { globalThis.onWebLangChange = () => () => {}; }

const OPENCLAW_LOCAL_ID = 'local';
const OPENCLAW_DEFAULT_URL = 'ws://127.0.0.1:18789';
const OPENCLAW_DEFAULT_PORT = 18789;

let openclawState = null, openclawSavedConfig = null, openclawDraft = null, openclawBaseline = null;
let openclawDetected = null, openclawDeviceId = null, openclawRuntime = null, openclawRuntimeGateways = [];
let openclawWarning = null, openclawLoadError = '', openclawEditingId = null, openclawDeleteConfirmId = null;
let openclawRenderedEditingId = null, openclawImportPasteState = null, openclawImportResultState = null;
let openclawAgentSelect = null, openclawImportSchemeSelect = null;
let openclawHostTestResults = new Map(), openclawPendingImport = null;

function ocSetHidden(node, hidden) { if (node && node.classList) { node.classList.toggle('hidden', !!hidden); } }
function ocSetStatus(node, cls, text) { if (!node) { return; } node.className = cls ? ('status ' + cls) : 'status'; node.textContent = text || ''; }
function ocBtn(cls, label, onClick) { const btn = domEl('button', cls, label); btn.type = 'button'; btn.onclick = onClick; return btn; }

function ocNotifyActionBars() { if (typeof refreshActionBars === 'function') { refreshActionBars(); } }
function ocRefreshViews() { renderOpenClawHostsList(); renderOpenClawHostEditor(); updateOpenClawGuide(); ocNotifyActionBars(); }
function ocSetText(id, text) { const el = document.getElementById(id); if (el) { el.textContent = text; } }

function isLoopbackGatewayUrl(raw) {
  const match = String(raw || '').trim().match(/^(?:ws|wss):\/\/([^/?#]+)/i);
  if (!match) { return false; }
  let authority = match[1];
  const atIdx = authority.lastIndexOf('@');
  if (atIdx >= 0) { authority = authority.slice(atIdx + 1); }
  let host = authority;
  if (authority.startsWith('[')) {
    const closeIdx = authority.indexOf(']');
    if (closeIdx < 0) { return false; }
    host = authority.slice(1, closeIdx);
  } else {
    const colonIdx = authority.indexOf(':');
    if (colonIdx >= 0) { host = authority.slice(0, colonIdx); }
  }
  const lower = host.toLowerCase();
  return lower === 'localhost' || lower.endsWith('.localhost') || lower === '::1'
    || lower.startsWith('::ffff:127.') || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(lower);
}

function normalizeOpenClawGatewayDraft(raw, fallbackId) {
  const g = raw || {};
  const id = String(g.id || fallbackId || '').trim();
  return {
    id: id,
    name: String(g.name || (id === OPENCLAW_LOCAL_ID ? 'Local' : id)).trim(),
    enabled: g.enabled !== false,
    gateway_url: String(g.gateway_url || (id === OPENCLAW_LOCAL_ID ? OPENCLAW_DEFAULT_URL : '')).trim(),
    auth_token: String(g.auth_token || ''),
    clear_token: !!g.clear_token,
    default_agent: String(g.default_agent || '').trim(),
    allow_empty_token: !!g.allow_empty_token,
    has_token: !!g.has_token,
    token_preview: g.token_preview || null,
    has_device_token: !!g.has_device_token
  };
}

function normalizeOpenClawConfig(raw) {
  const cfg = raw || {};
  const gateways = (Array.isArray(cfg.gateways) && cfg.gateways.length > 0)
    ? cfg.gateways.map((g, idx) => normalizeOpenClawGatewayDraft(g, idx === 0 ? OPENCLAW_LOCAL_ID : ('host-' + (idx + 1))))
    : [normalizeOpenClawGatewayDraft({
        id: OPENCLAW_LOCAL_ID, name: 'Local', enabled: true,
        gateway_url: cfg.gateway_url || OPENCLAW_DEFAULT_URL, default_agent: cfg.default_agent || '',
        has_token: cfg.has_token, token_preview: cfg.token_preview, has_device_token: cfg.has_device_token,
        allow_empty_token: cfg.allow_empty_token
      }, OPENCLAW_LOCAL_ID)];
  let defaultGateway = String(cfg.default_gateway || OPENCLAW_LOCAL_ID).trim();
  if (!gateways.some((g) => g.id === defaultGateway)) { defaultGateway = gateways[0].id; }
  return {
    enabled: cfg.enabled !== false,
    default_gateway: defaultGateway,
    desktop_notifications: cfg.desktop_notifications !== false,
    in_app_alerts: cfg.in_app_alerts !== false,
    background_connect: !!cfg.background_connect,
    gateways: gateways
  };
}

function openclawComparableState(draftObj) {
  if (!draftObj) { return null; }
  return {
    enabled: !!draftObj.enabled,
    default_gateway: String(draftObj.default_gateway || OPENCLAW_LOCAL_ID).trim(),
    desktop_notifications: !!draftObj.desktop_notifications,
    in_app_alerts: !!draftObj.in_app_alerts,
    background_connect: !!draftObj.background_connect,
    gateways: (Array.isArray(draftObj.gateways) ? draftObj.gateways : []).map((g) => ({
      id: String(g.id || '').trim(),
      name: String(g.name || '').trim(),
      enabled: g.enabled !== false,
      gateway_url: String(g.gateway_url || '').trim(),
      auth_token: String(g.auth_token || ''),
      clear_token: !!g.clear_token,
      default_agent: String(g.default_agent || '').trim(),
      allow_empty_token: !!g.allow_empty_token
    }))
  };
}

function openclawDirty() {
  return !!(openclawBaseline && openclawDraft)
    && JSON.stringify(openclawComparableState(openclawDraft)) !== JSON.stringify(openclawBaseline);
}

function findOpenClawGateway(id) {
  return (openclawDraft && Array.isArray(openclawDraft.gateways))
    ? (openclawDraft.gateways.find((g) => g.id === id) || null)
    : null;
}

function findOpenClawRuntimeGateway(id) {
  if (Array.isArray(openclawRuntimeGateways)) {
    const match = openclawRuntimeGateways.find((rt) => rt && rt.gateway_id === id);
    if (match) { return match; }
  }
  if (id === OPENCLAW_LOCAL_ID && openclawRuntime && (!Array.isArray(openclawRuntimeGateways) || openclawRuntimeGateways.length === 0)) {
    return openclawRuntime;
  }
  return null;
}

function collectedAgentsForGateway(gw) {
  const merged = [];
  const seen = new Set();
  const addAll = (list) => {
    if (!Array.isArray(list)) { return; }
    for (const item of list) {
      const trimmed = typeof item === 'string' ? item.trim() : '';
      if (trimmed && !seen.has(trimmed)) { seen.add(trimmed); merged.push(trimmed); }
    }
  };
  const testRes = gw ? openclawHostTestResults.get(gw.id) : null;
  if (testRes) { addAll(testRes.agents); }
  const rt = gw ? findOpenClawRuntimeGateway(gw.id) : null;
  if (rt) { addAll(rt.agents); }
  if (gw && (gw.id === OPENCLAW_LOCAL_ID || isLoopbackGatewayUrl(gw.gateway_url)) && openclawDetected) {
    addAll(openclawDetected.configured_agents);
  }
  return merged;
}

function openclawSchemeOptions() {
  return [{value: 'ws', label: t('ws:// (LAN / plaintext)')}, {value: 'wss', label: t('wss:// (TLS)')}];
}

function initOpenClawSelects() {
  const agentHost = document.getElementById('openclaw-agent-host');
  if (agentHost) {
    openclawAgentSelect = createSelect(agentHost, {
      ariaLabel: t('Default Agent'),
      value: '',
      options: [{value: '', label: t('Auto (OpenClaw default)')}],
      onChange: (val) => {
        const gw = findOpenClawGateway(openclawEditingId);
        if (!gw) { return; }
        gw.default_agent = String(val || '').trim();
        renderOpenClawHostsList(); updateOpenClawGuide(); ocNotifyActionBars();
      }
    });
  }
  const schemeHost = document.getElementById('openclaw-import-scheme-host');
  if (schemeHost) {
    openclawImportSchemeSelect = createSelect(schemeHost, {
      ariaLabel: t('WebSocket scheme'),
      value: 'ws',
      options: openclawSchemeOptions()
    });
  }
}

function rebuildOpenClawAgentSelect(agents, selectedValue) {
  if (!openclawAgentSelect) { return; }
  const seen = new Set();
  const options = [{value: '', label: t('Auto (OpenClaw default)')}];
  if (Array.isArray(agents)) {
    for (const id of agents) {
      const trimmed = typeof id === 'string' ? id.trim() : '';
      if (trimmed && !seen.has(trimmed)) { seen.add(trimmed); options.push({value: trimmed, label: trimmed}); }
    }
  }
  const current = typeof selectedValue === 'string' ? selectedValue.trim() : '';
  if (current && !seen.has(current)) { options.push({value: current, label: current}); }
  openclawAgentSelect.setOptions(options, current);
}

function syncTokenRevealUi(inputId, buttonId, preserveType, labelNoun) {
  const input = document.getElementById(inputId);
  const button = document.getElementById(buttonId);
  if (input && !preserveType) { input.type = 'password'; }
  const shown = preserveType && input && input.type === 'text';
  if (button) {
    if (button.classList) { button.classList.toggle('revealed', !!shown); }
    if (typeof button.setAttribute === 'function') {
      button.setAttribute('aria-pressed', shown ? 'true' : 'false');
      const aria = (!labelNoun || labelNoun === 'token') ? t(shown ? 'Hide token' : 'Show token') : tf(shown ? 'Hide {item}' : 'Show {item}', {item: labelNoun});
      button.setAttribute('aria-label', aria);
    }
  }
}

function togglePasswordInputReveal(inputId, buttonId, labelNoun) {
  const input = document.getElementById(inputId);
  if (!input || !document.getElementById(buttonId)) { return; }
  input.type = input.type === 'password' ? 'text' : 'password';
  syncTokenRevealUi(inputId, buttonId, true, labelNoun);
  if (typeof input.focus === 'function') { input.focus(); }
}

function resetSingleTokenReveal(inputId, buttonId) { syncTokenRevealUi(inputId, buttonId, false); }
function refreshOpenClawTokenRevealAria() {
  syncTokenRevealUi('openclaw-host-token', 'openclaw-host-token-toggle', true);
  syncTokenRevealUi('openclaw-import-token', 'openclaw-import-token-toggle', true);
}
function resetOpenClawTokenReveal() {
  openclawRenderedEditingId = null;
  resetSingleTokenReveal('openclaw-host-token', 'openclaw-host-token-toggle');
  resetSingleTokenReveal('openclaw-import-token', 'openclaw-import-token-toggle');
}

async function copyOpenClawText(text, successMsg) {
  const value = String(text || '').trim();
  if (!value || value === '—') { showToast(t('Nothing to copy'), 'error'); return; }
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      await navigator.clipboard.writeText(value);
      showToast(successMsg || t('Copied to clipboard'), 'ok');
    } else {
      showToast(t('Clipboard unavailable in this browser'), 'error');
    }
  } catch (error) {
    showToast(tf('Copy failed: {msg}', {msg: error.message}), 'error');
  }
}

function connectedAgentBadge(agents) {
  const n = Array.isArray(agents) ? agents.length : 0;
  return n === 0 ? t('Connected') : (n === 1 ? tf('Connected ({n} agent)', {n}) : tf('Connected ({n} agents)', {n}));
}

function resolveOpenClawHostStatus(gw) {
  if (!openclawDraft || !openclawDraft.enabled || !gw.enabled) {
    return { dot: '', badge: t('Disabled'), badgeClass: '', detail: t('Disabled in configuration'), pairing: null };
  }
  const testRes = openclawHostTestResults.get(gw.id);
  if (testRes && (!testRes.tested_url || testRes.tested_url === gw.gateway_url)) {
    if (testRes.status === 'paired' || testRes.ok) {
      const parts = [];
      if (testRes.server_version || testRes.version) { parts.push('v' + (testRes.server_version || testRes.version)); }
      if (typeof testRes.latency_ms === 'number') { parts.push(testRes.latency_ms + 'ms'); }
      return {
        dot: 'clean', badge: connectedAgentBadge(testRes.agents), badgeClass: 'ok',
        detail: parts.length > 0 ? tf('Verified · {info}', {info: parts.join(' · ')}) : t('Verified'), pairing: null
      };
    }
    if (testRes.status === 'pairing_required') {
      return {
        dot: 'warn', badge: t('Pairing Required'), badgeClass: 'warn',
        detail: testRes.message || t('Approve this device on the remote host'),
        pairing: { device_id: testRes.device_id || openclawDeviceId || '', request_id: testRes.request_id || '', approve_command: testRes.approve_command || 'openclaw devices list' }
      };
    }
    if (testRes.status === 'auth_failed') {
      return { dot: 'error', badge: t('Auth Failed'), badgeClass: 'err', detail: testRes.message || testRes.error || t('Authentication failed'), pairing: null };
    }
    return { dot: 'error', badge: t('Offline'), badgeClass: 'err', detail: testRes.message || testRes.error || t('Gateway unreachable'), pairing: null };
  }
  const rt = findOpenClawRuntimeGateway(gw.id);
  if (rt) {
    if (rt.connected) {
      const parts = [];
      if (rt.version) { parts.push('v' + rt.version); }
      if (rt.default_model) { parts.push(rt.default_model); }
      return { dot: 'clean', badge: connectedAgentBadge(rt.agents), badgeClass: 'ok', detail: parts.join(' · '), pairing: null };
    }
    if (rt.pairing_required) {
      return {
        dot: 'warn', badge: t('Pairing Required'), badgeClass: 'warn',
        detail: rt.detail || t('Approve this device on the remote host'),
        pairing: {
          device_id: rt.device_id || openclawDeviceId || '',
          request_id: rt.pairing_request_id || '',
          approve_command: rt.approve_command || (rt.pairing_request_id ? ('openclaw devices approve ' + rt.pairing_request_id) : 'openclaw devices list')
        }
      };
    }
    if (String(rt.status_label || '').toLowerCase() === 'idle') {
      return { dot: '', badge: t('Idle (on demand)'), badgeClass: '', detail: rt.detail ? t(rt.detail) : '', pairing: null };
    }
    const label = String(rt.status_label || 'Offline');
    const lower = (label + ' ' + (rt.detail || '')).toLowerCase();
    if (lower.includes('auth') || lower.includes('token')) {
      return { dot: 'error', badge: t('Auth Failed'), badgeClass: 'err', detail: rt.detail || t(label), pairing: null };
    }
    if (lower.includes('connect') || lower.includes('reconnect')) {
      return { dot: 'saving', badge: t(label), badgeClass: '', detail: rt.detail || '', pairing: null };
    }
    return { dot: 'error', badge: label === 'Gateway unreachable' ? t('Offline') : t(label), badgeClass: 'err', detail: rt.detail || '', pairing: null };
  }
  return { dot: '', badge: t('Offline'), badgeClass: '', detail: t('Not connected yet — click Test to probe'), pairing: null };
}

function hostTokenSummary(gw) {
  if (gw.clear_token) { return t('Token will be cleared on Save'); }
  if (gw.auth_token && gw.auth_token.trim()) { return t('New token staged (unsaved)'); }
  if (gw.has_token) { return tf('Token saved ({preview})', {preview: gw.token_preview || '••••'}); }
  if (gw.allow_empty_token) { return t('Auth: none (empty token allowed)'); }
  if (gw.id === OPENCLAW_LOCAL_ID && openclawDetected && openclawDetected.installed) {
    return openclawDetected.auth_mode === 'none' ? t('Local auto-detect (auth: none)') : t('Local ~/.openclaw token available');
  }
  return t('No auth token');
}

function appendOpenClawActionButtons(cardActions, gw) {
  if (!openclawDraft || openclawDraft.default_gateway !== gw.id) {
    cardActions.appendChild(ocBtn('ghost', t('Set Default'), () => setDefaultOpenClawGateway(gw.id)));
  }
  cardActions.appendChild(ocBtn('ghost', t('Test'), () => testOpenClawHost(gw.id)));
  const isEditing = openclawEditingId === gw.id;
  cardActions.appendChild(ocBtn('ghost', isEditing ? t('Close') : t('Edit'), () => {
    openclawEditingId = isEditing ? null : gw.id;
    openclawDeleteConfirmId = null;
    renderOpenClawHostsList(); renderOpenClawHostEditor();
  }));
  if (gw.id !== OPENCLAW_LOCAL_ID) {
    if (openclawDeleteConfirmId === gw.id) {
      cardActions.appendChild(ocBtn('danger', t('Confirm Delete'), () => removeOpenClawGateway(gw.id)));
      cardActions.appendChild(ocBtn('ghost', t('Cancel'), () => { openclawDeleteConfirmId = null; renderOpenClawHostsList(); }));
    } else {
      cardActions.appendChild(ocBtn('danger', t('Delete'), () => { openclawDeleteConfirmId = gw.id; renderOpenClawHostsList(); }));
    }
  }
}

function renderOpenClawHostsList() {
  const list = document.getElementById('openclaw-hosts-list');
  const summaryEl = document.getElementById('openclaw-hosts-summary');
  if (!openclawDraft) { return; }
  const gateways = Array.isArray(openclawDraft.gateways) ? openclawDraft.gateways : [];
  if (summaryEl) { summaryEl.textContent = gateways.length === 1 ? tf('{n} host', {n: 1}) : tf('{n} hosts', {n: gateways.length}); }
  if (!list || typeof document.createElement !== 'function') { return; }
  while (list.firstChild) { list.removeChild(list.firstChild); }

  for (const gw of gateways) {
    const info = resolveOpenClawHostStatus(gw);
    const card = domEl('div', 'openclaw-host-card' + (openclawEditingId === gw.id ? ' is-editing' : '') + ((!openclawDraft.enabled || !gw.enabled) ? ' is-inactive' : ''));
    card.dataset.gatewayId = gw.id;

    const head = domEl('div', 'openclaw-host-head');
    const title = domEl('div', 'openclaw-host-title');
    title.appendChild(domEl('span', 'status-dot' + (info.dot ? ' ' + info.dot : '')));
    title.appendChild(domEl('span', 'openclaw-host-name', gw.name || gw.id));
    title.appendChild(domEl('span', 'openclaw-badge', (gw.id === OPENCLAW_LOCAL_ID || isLoopbackGatewayUrl(gw.gateway_url)) ? t('Local') : t('Remote')));
    if (openclawDraft.default_gateway === gw.id) { title.appendChild(domEl('span', 'openclaw-badge default-tag', t('Default'))); }
    title.appendChild(domEl('span', 'openclaw-badge' + (info.badgeClass ? ' ' + info.badgeClass : ''), info.badge));
    const actions = domEl('div', 'openclaw-host-actions');
    appendOpenClawActionButtons(actions, gw);
    head.appendChild(title);
    head.appendChild(actions);
    card.appendChild(head);

    const meta = domEl('div', 'openclaw-host-meta');
    meta.appendChild(domEl('code', null, gw.gateway_url || '—'));
    meta.appendChild(domEl('span', null, gw.default_agent ? tf('Agent: {agent}', {agent: gw.default_agent}) : t('Agent: Auto')));
    meta.appendChild(domEl('span', null, hostTokenSummary(gw)));
    if (gw.has_device_token) { meta.appendChild(domEl('span', null, t('Device paired'))); }
    card.appendChild(meta);

    if (info.detail) {
      const tone = info.badgeClass === 'ok' ? ' ok' : (info.badgeClass === 'warn' ? ' warn' : (info.badgeClass === 'err' ? ' err' : ''));
      card.appendChild(domEl('div', 'openclaw-host-detail' + tone, info.detail));
    }
    if (info.pairing) {
      const banner = domEl('div', 'openclaw-pairing-banner');
      banner.appendChild(domEl('div', 'openclaw-pairing-title', t('Pairing approval required on remote host')));
      const reqMeta = info.pairing.device_id
        ? tf('Request ID: {req} · Device: {dev}', {req: info.pairing.request_id || t('pending'), dev: info.pairing.device_id})
        : tf('Request ID: {req}', {req: info.pairing.request_id || t('pending')});
      banner.appendChild(domEl('div', 'openclaw-pairing-meta', reqMeta));
      const cmdRow = domEl('div', 'openclaw-pairing-cmd-row');
      cmdRow.appendChild(domEl('code', null, info.pairing.approve_command));
      cmdRow.appendChild(ocBtn('ghost', t('Copy Approve Command'), () => copyOpenClawText(info.pairing.approve_command, t('Approve command copied'))));
      cmdRow.appendChild(ocBtn('ghost', t('Re-check'), () => testOpenClawHost(gw.id)));
      banner.appendChild(cmdRow);
      card.appendChild(banner);
    }
    list.appendChild(card);
  }
}

function renderOpenClawEditorTokenUi(gw) {
  const input = document.getElementById('openclaw-host-token');
  const clearBtn = document.getElementById('openclaw-clear-token-btn');
  if (!gw) { return; }
  const willKeepSaved = !!gw.has_token && !gw.clear_token;
  if (input) {
    if (gw.clear_token) { input.placeholder = t('Saved token will be cleared on Save (or enter a new token)'); }
    else if (willKeepSaved) { input.placeholder = tf('Saved token ({preview}) — leave empty to keep', {preview: gw.token_preview || '••••'}); }
    else { input.placeholder = gw.id === OPENCLAW_LOCAL_ID ? t('Leave empty to auto-detect from ~/.openclaw/openclaw.json') : t('Enter remote Gateway Auth Token'); }
  }
  if (clearBtn) { ocSetHidden(clearBtn, !willKeepSaved); clearBtn.disabled = !willKeepSaved; }
}

function renderOpenClawHostEditor() {
  const editor = document.getElementById('openclaw-host-editor');
  const gw = openclawEditingId ? findOpenClawGateway(openclawEditingId) : null;
  if (!gw) { openclawRenderedEditingId = null; ocSetHidden(editor, true); return; }
  ocSetHidden(editor, false);
  if (gw.id !== openclawRenderedEditingId) {
    resetSingleTokenReveal('openclaw-host-token', 'openclaw-host-token-toggle');
    openclawRenderedEditingId = gw.id;
  } else {
    syncTokenRevealUi('openclaw-host-token', 'openclaw-host-token-toggle', true);
  }

  const titleEl = document.getElementById('openclaw-editor-title');
  if (titleEl) { titleEl.textContent = tf('Edit Host · {name}', {name: gw.name || gw.id}); }
  const setVal = (id, val) => { const el = document.getElementById(id); if (el) { el.value = val; } };
  const setChk = (id, val) => { const el = document.getElementById(id); if (el) { el.checked = val; } };
  setVal('openclaw-host-name', gw.name || '');
  setVal('openclaw-host-url', gw.gateway_url || '');
  setVal('openclaw-host-token', gw.auth_token || '');
  setChk('openclaw-host-enabled', gw.enabled !== false);
  setChk('openclaw-host-allow-empty', !!gw.allow_empty_token);

  ocSetHidden(document.getElementById('openclaw-detect-btn'), gw.id !== OPENCLAW_LOCAL_ID);
  renderOpenClawEditorTokenUi(gw);
  rebuildOpenClawAgentSelect(collectedAgentsForGateway(gw), gw.default_agent || '');

  const testResultEl = document.getElementById('openclaw-test-result');
  const testRes = openclawHostTestResults.get(gw.id);
  const validTest = testRes && (!testRes.tested_url || testRes.tested_url === gw.gateway_url) ? testRes : null;
  if (!validTest) { ocSetStatus(testResultEl, '', ''); }
  else if (validTest.status === 'paired' || validTest.ok) {
    ocSetStatus(testResultEl, 'ok', tf('Connected · OpenClaw {ver}', {ver: validTest.server_version || validTest.version || t('unknown')}));
  } else if (validTest.status === 'pairing_required') {
    ocSetStatus(testResultEl, 'warn', validTest.hint || validTest.error || t('Pairing required'));
  } else {
    ocSetStatus(testResultEl, 'error', (validTest.error || validTest.message || t('Connection failed')) + (validTest.hint ? ' — ' + validTest.hint : ''));
  }

  const pairBox = document.getElementById('openclaw-editor-pairing');
  const info = resolveOpenClawHostStatus(gw);
  ocSetHidden(pairBox, !info.pairing);
  if (info.pairing) {
    const reqEl = document.getElementById('openclaw-editor-pairing-req');
    const cmdEl = document.getElementById('openclaw-editor-pairing-cmd');
    if (reqEl) { reqEl.textContent = info.pairing.request_id || t('pending'); }
    if (cmdEl) { cmdEl.textContent = info.pairing.approve_command || 'openclaw devices list'; }
  }
}

function renderOpenClawGlobals() {
  if (!openclawDraft) { return; }
  for (const [id, val] of [['openclaw-enabled', openclawDraft.enabled !== false], ['openclaw-bg-connect', !!openclawDraft.background_connect], ['openclaw-in-app-alerts', openclawDraft.in_app_alerts !== false], ['openclaw-desktop-notify', openclawDraft.desktop_notifications !== false]]) {
    const el = document.getElementById(id); if (el) { el.checked = val; }
  }
  ocSetText('openclaw-device-id', openclawDeviceId || '—');
}

function updateOpenClawGuide() {
  const guide = document.getElementById('openclaw-guide');
  if (!guide || !openclawDraft) { return; }
  if (openclawWarning) { guide.textContent = tf('Warning: {msg} — fell back to defaults. Save to repair openclaw.json.', {msg: openclawWarning}); return; }
  if (!openclawDraft.enabled) { guide.textContent = t('OpenClaw integration is disabled. Enable it below and Save to connect your gateways.'); return; }
  const gateways = Array.isArray(openclawDraft.gateways) ? openclawDraft.gateways : [];
  let connectedCount = 0;
  let pairingCount = 0;
  for (const gw of gateways) {
    if (!gw.enabled) { continue; }
    const info = resolveOpenClawHostStatus(gw);
    if (info.badgeClass === 'ok') { connectedCount += 1; } else if (info.badgeClass === 'warn') { pairingCount += 1; }
  }
  if (pairingCount > 0) {
    guide.textContent = tf('{n} host(s) require device pairing approval. Copy the approve command below, run it on the remote machine, then click Re-check.', {n: pairingCount});
  } else if (connectedCount > 0) {
    guide.textContent = tf('{connected} of {total} OpenClaw host(s) connected. Automation mode is ready.', {connected: connectedCount, total: gateways.length});
  } else if (openclawDetected && openclawDetected.installed) {
    const localGw = findOpenClawGateway(OPENCLAW_LOCAL_ID);
    const hasLocalTok = localGw && (!!localGw.auth_token || (localGw.has_token && !localGw.clear_token));
    guide.textContent = (!hasLocalTok && openclawDetected.auth_mode !== 'none')
      ? t('Local ~/.openclaw/openclaw.json detected. Edit Local and click Auto-detect, or use Quick Import to add a LAN computer.')
      : t('Manage your Local and LAN OpenClaw gateways below, or use Quick Import Remote Host to connect another computer.');
  } else {
    guide.textContent = t('Manage your Local and LAN OpenClaw gateways below, or use Quick Import Remote Host to connect another computer.');
  }
}

function renderOpenClaw(preserveReveal) {
  if (!openclawDraft) { return; }
  if (preserveReveal) { refreshOpenClawTokenRevealAria(); } else { resetOpenClawTokenReveal(); }
  renderOpenClawGlobals(); renderOpenClawHostsList(); renderOpenClawHostEditor(); updateOpenClawGuide();
}

function setDefaultOpenClawGateway(gatewayId) {
  if (!openclawDraft || !findOpenClawGateway(gatewayId)) { return; }
  openclawDraft.default_gateway = gatewayId;
  renderOpenClawHostsList(); updateOpenClawGuide(); ocNotifyActionBars();
}

function allocateDraftGatewaySlug(seed) {
  let base = String(seed || '').trim().toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^[-_]+|[-_]+$/g, '');
  if (!base || base === OPENCLAW_LOCAL_ID) { base = 'remote'; }
  if (!findOpenClawGateway(base)) { return base; }
  let suffix = 2;
  while (findOpenClawGateway(base + '-' + suffix)) { suffix += 1; }
  return base + '-' + suffix;
}

function addManualOpenClawHost() {
  if (!openclawDraft) { return; }
  const id = allocateDraftGatewaySlug('remote');
  openclawDraft.gateways.push(normalizeOpenClawGatewayDraft({ id, name: t('Remote Host'), gateway_url: 'ws://' }, id));
  openclawEditingId = id; openclawDeleteConfirmId = null; ocRefreshViews();
  const nameInput = document.getElementById('openclaw-host-name');
  if (nameInput && typeof nameInput.focus === 'function') { nameInput.focus(); }
}

function removeOpenClawGateway(gatewayId) {
  if (!openclawDraft || gatewayId === OPENCLAW_LOCAL_ID) { return; }
  openclawDraft.gateways = openclawDraft.gateways.filter((g) => g.id !== gatewayId);
  if (openclawDraft.gateways.length === 0) { openclawDraft.gateways.push(normalizeOpenClawGatewayDraft({ id: OPENCLAW_LOCAL_ID }, OPENCLAW_LOCAL_ID)); }
  if (!findOpenClawGateway(openclawDraft.default_gateway)) { openclawDraft.default_gateway = openclawDraft.gateways[0].id; }
  if (openclawEditingId === gatewayId) { openclawEditingId = null; }
  openclawDeleteConfirmId = null; openclawHostTestResults.delete(gatewayId); ocRefreshViews();
}

function clearOpenClawToken() {
  const gw = findOpenClawGateway(openclawEditingId);
  if (!gw) { return; }
  gw.auth_token = ''; gw.clear_token = true;
  const input = document.getElementById('openclaw-host-token'); if (input) { input.value = ''; }
  renderOpenClawEditorTokenUi(gw); renderOpenClawHostsList(); updateOpenClawGuide(); ocNotifyActionBars();
}

function resetOpenClaw() {
  const source = openclawSavedConfig || openclawBaseline;
  if (!source) { return; }
  openclawDraft = normalizeOpenClawConfig(JSON.parse(JSON.stringify(source)));
  openclawDeleteConfirmId = null;
  if (openclawEditingId && !findOpenClawGateway(openclawEditingId)) { openclawEditingId = null; }
  renderOpenClaw(); ocNotifyActionBars();
}

function applyOpenClawServerPayload(payload, preserveDirtyEdits, updatedGatewayId) {
  const wasDirty = preserveDirtyEdits && openclawDirty();
  const prevEditing = openclawEditingId;
  openclawState = payload.config || {};
  openclawSavedConfig = normalizeOpenClawConfig(JSON.parse(JSON.stringify(openclawState)));
  if (payload.detected !== undefined) { openclawDetected = payload.detected; }
  if (payload.device_id !== undefined) { openclawDeviceId = payload.device_id; }
  if (payload.runtime_status !== undefined) { openclawRuntime = payload.runtime_status; }
  if (payload.runtime_gateways !== undefined) {
    openclawRuntimeGateways = Array.isArray(payload.runtime_gateways) ? payload.runtime_gateways : [];
  }
  openclawWarning = payload.warning || null;
  openclawBaseline = openclawComparableState(openclawSavedConfig);

  if (wasDirty && openclawDraft) {
    // 保留用户尚未保存的其它编辑，仅把新落盘或刚更新的远程主机同步进当前草稿。
    const savedMap = new Map(openclawSavedConfig.gateways.map((g) => [g.id, g]));
    for (const [idx, existing] of openclawDraft.gateways.entries()) {
      const incoming = savedMap.get(existing.id);
      if (!incoming) { continue; }
      if (updatedGatewayId && existing.id === updatedGatewayId) {
        openclawDraft.gateways[idx] = JSON.parse(JSON.stringify(incoming));
      } else if (existing.id !== prevEditing && existing.gateway_url === incoming.gateway_url) {
        openclawDraft.gateways[idx].has_device_token = incoming.has_device_token;
      }
    }
    for (const incoming of openclawSavedConfig.gateways) {
      if (!findOpenClawGateway(incoming.id)) { openclawDraft.gateways.push(JSON.parse(JSON.stringify(incoming))); }
    }
  } else {
    openclawDraft = normalizeOpenClawConfig(JSON.parse(JSON.stringify(openclawSavedConfig)));
  }
  if (openclawEditingId && !findOpenClawGateway(openclawEditingId)) { openclawEditingId = null; }
}

async function loadOpenClaw(force) {
  if (openclawState && !force) { return; }
  const guide = document.getElementById('openclaw-guide');
  openclawLoadError = '';
  if (guide) { guide.textContent = t('Loading OpenClaw settings…'); }
  try {
    const payload = await api('/api/openclaw');
    openclawHostTestResults.clear(); openclawDeleteConfirmId = null; openclawLoadError = '';
    applyOpenClawServerPayload(payload, false); renderOpenClaw();
    openclawBaseline = openclawComparableState(openclawDraft); ocNotifyActionBars();
    if (openclawWarning) { showToast(openclawWarning, 'error'); }
  } catch (error) {
    openclawLoadError = error.message;
    if (guide) { guide.textContent = tf('Failed to load OpenClaw settings: {msg}', {msg: error.message}); }
    showToast(error.message, 'error');
  }
}

async function saveOpenClaw() {
  if (!openclawDraft) { return; }
  try {
    const payload = await api('/api/openclaw', { method: 'PUT', body: JSON.stringify(openclawComparableState(openclawDraft)) });
    openclawHostTestResults.clear(); openclawDeleteConfirmId = null;
    applyOpenClawServerPayload(payload, false); renderOpenClaw();
    openclawBaseline = openclawComparableState(openclawDraft); ocNotifyActionBars();
    showToast(t('OpenClaw settings saved'), 'ok');
  } catch (error) {
    showToast(error.message, 'error'); throw error;
  }
}

async function detectLocalOpenClaw() {
  const guide = document.getElementById('openclaw-guide');
  try {
    const res = await api('/api/openclaw/detect', {method: 'POST', body: '{}'});
    if (!res.installed) {
      if (guide) { guide.textContent = res.hint || t('Local ~/.openclaw/openclaw.json was not found. Install OpenClaw and run `openclaw onboard` first.'); }
      showToast(t('Local OpenClaw config not found'), 'error'); return;
    }
    openclawDetected = {
      installed: true, config_path: res.config_path || null, gateway_url: res.gateway_url || OPENCLAW_DEFAULT_URL,
      auth_mode: res.auth_mode || null, has_token: !!res.auth_token, default_agent: res.default_agent || null,
      configured_agents: Array.isArray(res.configured_agents) ? res.configured_agents : []
    };
    if (!openclawDraft) { openclawDraft = normalizeOpenClawConfig({}); }
    let localGw = findOpenClawGateway(OPENCLAW_LOCAL_ID);
    if (!localGw) { localGw = normalizeOpenClawGatewayDraft({ id: OPENCLAW_LOCAL_ID, name: 'Local' }, OPENCLAW_LOCAL_ID); openclawDraft.gateways.unshift(localGw); }
    localGw.gateway_url = res.gateway_url || OPENCLAW_DEFAULT_URL;
    if (res.auth_token) { localGw.auth_token = res.auth_token; localGw.clear_token = false; }
    if (res.auth_mode === 'none') { localGw.allow_empty_token = true; }
    if (res.default_agent) { localGw.default_agent = res.default_agent; }
    openclawEditingId = OPENCLAW_LOCAL_ID; ocRefreshViews(); showToast(t('Detected local OpenClaw settings'), 'ok');
  } catch (error) { showToast(error.message, 'error'); }
}

async function testOpenClawHost(gatewayId) {
  const gw = findOpenClawGateway(gatewayId || openclawEditingId);
  if (!gw) { return; }
  const testResultEl = document.getElementById('openclaw-test-result'), testBtn = document.getElementById('openclaw-test-btn');
  const isEditingTarget = openclawEditingId === gw.id;
  if (isEditingTarget) { ocSetStatus(testResultEl, '', t('Testing connection…')); }
  if (isEditingTarget && testBtn) { testBtn.disabled = true; }
  try {
    const res = await api('/api/openclaw/test', {
      method: 'POST',
      body: JSON.stringify({ gateway_id: gw.id, gateway_url: gw.gateway_url, auth_token: gw.clear_token ? '' : gw.auth_token, allow_empty_token: !!gw.allow_empty_token })
    });
    res.tested_url = gw.gateway_url; openclawHostTestResults.set(gw.id, res);
    renderOpenClawHostsList(); if (isEditingTarget) { renderOpenClawHostEditor(); } updateOpenClawGuide();
    if (res.status === 'paired' || res.ok) { showToast(tf('Connected to {name}', {name: gw.name || gw.id}), 'ok'); }
    else if (res.status === 'pairing_required') { showToast(tf('Device pairing required for {name}', {name: gw.name || gw.id}), 'info'); }
    else { showToast(res.error || res.message || t('Connection failed'), 'error'); }
  } catch (error) {
    openclawHostTestResults.set(gw.id, { ok: false, status: 'unreachable', error: error.message, message: error.message, tested_url: gw.gateway_url });
    renderOpenClawHostsList(); if (isEditingTarget) { renderOpenClawHostEditor(); } updateOpenClawGuide();
    showToast(error.message, 'error');
  } finally {
    if (isEditingTarget && testBtn) { testBtn.disabled = false; }
  }
}

function testOpenClawConnection() { return testOpenClawHost(openclawEditingId); }

function parseOpenClawAuthority(rawAuthority) {
  const auth = String(rawAuthority || '').trim().split(/[/?#]/)[0];
  const atIdx = auth.lastIndexOf('@');
  const hostPort = atIdx >= 0 ? auth.slice(atIdx + 1) : auth;
  if (!hostPort) { return null; }
  if (hostPort.startsWith('[')) {
    const closeIdx = hostPort.indexOf(']');
    if (closeIdx < 0) { return null; }
    const host = hostPort.slice(1, closeIdx);
    const suffix = hostPort.slice(closeIdx + 1);
    if (!host) { return null; }
    if (!suffix) { return { host: host, port: null }; }
    if (!suffix.startsWith(':')) { return null; }
    const portNum = Number(suffix.slice(1));
    return Number.isInteger(portNum) && portNum >= 1 && portNum <= 65535 ? { host: host, port: portNum } : null;
  }
  const firstColon = hostPort.indexOf(':');
  const lastColon = hostPort.lastIndexOf(':');
  if (firstColon >= 0 && firstColon !== lastColon) { return { host: hostPort, port: null }; }
  if (firstColon > 0) {
    const host = hostPort.slice(0, firstColon);
    const portNum = Number(hostPort.slice(firstColon + 1));
    return host && Number.isInteger(portNum) && portNum >= 1 && portNum <= 65535 ? { host: host, port: portNum } : null;
  }
  return { host: hostPort, port: null };
}

function extractQueryToken(rawQuery) {
  for (const pair of String(rawQuery || '').split('#')[0].split('&')) {
    const eqIdx = pair.indexOf('=');
    if (eqIdx > 0 && pair.slice(0, eqIdx) === 'token') {
      try {
        const val = decodeURIComponent(pair.slice(eqIdx + 1).replace(/\+/g, ' ')).trim();
        if (val) { return val; }
      } catch (_err) {
        const raw = pair.slice(eqIdx + 1).trim();
        if (raw) { return raw; }
      }
    }
  }
  return '';
}

function parseOpenClawSmartPaste(rawText) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed) { return null; }
  if (trimmed.startsWith('{')) {
    try {
      const obj = JSON.parse(trimmed);
      if (!obj || typeof obj !== 'object') { return null; }
      const out = {};
      const gwObj = obj.gateway && typeof obj.gateway === 'object' ? obj.gateway : null;
      const authObj = (gwObj && gwObj.auth && typeof gwObj.auth === 'object')
        ? gwObj.auth : (obj.auth && typeof obj.auth === 'object' ? obj.auth : null);
      const parsedPort = Number((gwObj && gwObj.port !== undefined) ? gwObj.port : obj.port);
      if (Number.isInteger(parsedPort) && parsedPort >= 1 && parsedPort <= 65535) { out.port = parsedPort; }
      const tokenStr = (authObj && typeof authObj.token === 'string' ? authObj.token : '')
        || (typeof obj.auth_token === 'string' ? obj.auth_token : '')
        || (typeof obj.token === 'string' ? obj.token : '');
      if (tokenStr.trim()) { out.token = tokenStr.trim(); }
      const modeStr = (authObj && typeof authObj.mode === 'string' ? authObj.mode : '')
        || (typeof obj.auth_mode === 'string' ? obj.auth_mode : '');
      if (modeStr.trim().toLowerCase() === 'none') { out.allowEmpty = true; }
      const urlStr = (typeof obj.gateway_url === 'string' && obj.gateway_url)
        || (gwObj && typeof gwObj.url === 'string' && gwObj.url)
        || (typeof obj.url === 'string' && obj.url) || '';
      if (urlStr) {
        const urlParsed = parseOpenClawSmartPaste(urlStr);
        if (urlParsed) { Object.assign(out, urlParsed); }
      } else if (typeof (gwObj && gwObj.host ? gwObj.host : obj.host) === 'string') {
        const hp = parseOpenClawAuthority(gwObj && gwObj.host ? gwObj.host : obj.host);
        if (hp) { out.host = hp.host; if (hp.port) { out.port = hp.port; } }
      }
      if (typeof obj.name === 'string' && obj.name.trim()) { out.name = obj.name.trim(); }
      return Object.keys(out).length > 0 ? out : null;
    } catch (_err) {
      return null;
    }
  }
  const wsMatch = trimmed.match(/^(ws|wss):\/\/(.+)$/i);
  if (wsMatch) {
    const rest = wsMatch[2];
    const hp = parseOpenClawAuthority(rest);
    if (!hp) { return null; }
    const out = { scheme: wsMatch[1].toLowerCase(), host: hp.host };
    if (hp.port) { out.port = hp.port; }
    const queryIdx = rest.indexOf('?');
    if (queryIdx >= 0) {
      const tok = extractQueryToken(rest.slice(queryIdx + 1));
      if (tok) { out.token = tok; }
    }
    return out;
  }
  if (!/\s/.test(trimmed)) {
    const hp = parseOpenClawAuthority(trimmed);
    if (hp) { return hp.port ? { host: hp.host, port: hp.port } : { host: hp.host }; }
  }
  return null;
}

function renderOpenClawImportPasteHint() {
  const hintEl = document.getElementById('openclaw-import-paste-hint');
  if (!openclawImportPasteState) { ocSetStatus(hintEl, '', ''); return; }
  if (openclawImportPasteState.kind === 'unparsed') {
    ocSetStatus(hintEl, 'error', t('Could not parse snippet — enter Host / IP and Token manually below.'));
    return;
  }
  ocSetStatus(hintEl, 'ok', tf('Parsed {fields}.', {fields: (openclawImportPasteState.fields || []).map((f) => t(f)).join(', ')}));
}

function applySmartPasteToImportForm() {
  const pasteEl = document.getElementById('openclaw-import-paste');
  if (!pasteEl) { return; }
  const raw = pasteEl.value;
  if (!raw || !raw.trim()) { openclawImportPasteState = null; renderOpenClawImportPasteHint(); return; }
  const parsed = parseOpenClawSmartPaste(raw);
  if (!parsed) { openclawImportPasteState = {kind: 'unparsed'}; renderOpenClawImportPasteHint(); return; }
  const fields = [];
  const setVal = (id, val, key) => { const el = document.getElementById(id); if (el) { el.value = String(val); } fields.push(key); };
  if (parsed.scheme && openclawImportSchemeSelect) { openclawImportSchemeSelect.setValue(parsed.scheme); fields.push('scheme'); }
  if (parsed.host) { setVal('openclaw-import-host', parsed.host, 'host'); }
  if (parsed.port) { setVal('openclaw-import-port', parsed.port, 'port'); }
  if (parsed.token) { setVal('openclaw-import-token', parsed.token, 'token'); }
  if (parsed.allowEmpty) { const el = document.getElementById('openclaw-import-allow-empty'); if (el) { el.checked = true; } fields.push('auth mode'); }
  if (parsed.name) { setVal('openclaw-import-name', parsed.name, 'name'); }
  openclawImportPasteState = {kind: 'parsed', fields};
  renderOpenClawImportPasteHint();
}

function clearImportForm() {
  openclawPendingImport = null; openclawImportPasteState = null; openclawImportResultState = null;
  for (const [id, val] of [
    ['openclaw-import-paste', ''], ['openclaw-import-host', ''],
    ['openclaw-import-port', String(OPENCLAW_DEFAULT_PORT)], ['openclaw-import-name', ''], ['openclaw-import-token', '']
  ]) { const el = document.getElementById(id); if (el) { el.value = val; } }
  const allowEl = document.getElementById('openclaw-import-allow-empty'), autoSaveEl = document.getElementById('openclaw-import-auto-save');
  if (allowEl) { allowEl.checked = false; }
  if (autoSaveEl) { autoSaveEl.checked = true; }
  if (openclawImportSchemeSelect) { openclawImportSchemeSelect.setValue('ws'); }
  resetSingleTokenReveal('openclaw-import-token', 'openclaw-import-token-toggle');
  renderOpenClawImportPasteHint(); renderOpenClawImportResult();
  ocSetHidden(document.getElementById('openclaw-import-pairing'), true);
  ocSetHidden(document.getElementById('openclaw-import-add-wrap'), true);
}

function readImportFormPayload(forceAutoSave) {
  const valOf = (id) => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const allowEl = document.getElementById('openclaw-import-allow-empty');
  const autoSaveEl = document.getElementById('openclaw-import-auto-save');
  const rawPort = Number(valOf('openclaw-import-port'));
  return {
    host: valOf('openclaw-import-host'),
    port: Number.isInteger(rawPort) && rawPort >= 1 && rawPort <= 65535 ? rawPort : OPENCLAW_DEFAULT_PORT,
    scheme: openclawImportSchemeSelect ? openclawImportSchemeSelect.value() : 'ws',
    auth_token: valOf('openclaw-import-token'),
    allow_empty_token: allowEl ? !!allowEl.checked : false,
    name: valOf('openclaw-import-name'),
    auto_save: forceAutoSave !== undefined ? !!forceAutoSave : (autoSaveEl ? !!autoSaveEl.checked : true)
  };
}

function addPendingImportToDraft() {
  if (!openclawPendingImport || !openclawDraft) { return; }
  const item = openclawPendingImport;
  const existing = openclawDraft.gateways.find((g) => g.id !== OPENCLAW_LOCAL_ID && g.gateway_url === item.gateway_url);
  if (existing) {
    if (item.gateway_name) { existing.name = item.gateway_name; }
    if (item.auth_token) { existing.auth_token = item.auth_token; existing.clear_token = false; }
    if (item.default_agent) { existing.default_agent = item.default_agent; }
    existing.allow_empty_token = !!item.allow_empty_token;
    existing.enabled = true;
    openclawEditingId = existing.id;
  } else {
    const id = allocateDraftGatewaySlug(item.gateway_name || item.gateway_url);
    openclawDraft.gateways.push(normalizeOpenClawGatewayDraft({
      id: id, name: item.gateway_name || item.gateway_url, enabled: true,
      gateway_url: item.gateway_url, auth_token: item.auth_token || '',
      default_agent: item.default_agent || '', allow_empty_token: !!item.allow_empty_token
    }, id));
    openclawEditingId = id;
  }
  openclawPendingImport = null;
  ocSetHidden(document.getElementById('openclaw-import-add-wrap'), true);
  ocRefreshViews();
  showToast(t('Added host to draft — click Save to apply'), 'info');
}

function renderOpenClawImportResult() {
  const resEl = document.getElementById('openclaw-import-result');
  const st = openclawImportResultState;
  if (!st) { ocSetStatus(resEl, '', ''); return; }
  if (st.kind === 'missing_host') { ocSetStatus(resEl, 'error', t('Enter a remote Host / IP or paste a URL above.')); return; }
  if (st.kind === 'probing') { ocSetStatus(resEl, '', t('Probing remote gateway…')); return; }
  if (st.kind === 'paired') {
    const agents = Array.isArray(st.agents) ? st.agents : [];
    const agentSummary = agents.length === 0 ? t('0 agents')
      : (agents.length === 1 ? tf('1 agent ({list})', {list: agents[0]}) : tf('{n} agents ({list})', {n: agents.length, list: agents.slice(0, 4).join(', ') + (agents.length > 4 ? ', …' : '')}));
    ocSetStatus(resEl, 'ok', tf('Paired & ready · {oc} · {agents}', {oc: st.serverVersion ? ('OpenClaw ' + st.serverVersion) : 'OpenClaw', agents: agentSummary}));
    return;
  }
  if (st.kind === 'pairing_required') {
    ocSetText('openclaw-import-request-id', st.requestId || t('pending'));
    ocSetStatus(resEl, 'warn', t('Reachable, waiting for device pairing approval.'));
    return;
  }
  ocSetStatus(resEl, 'error', st.message || t('Import check failed'));
}

async function runImportOpenClawProbe(forceAutoSave) {
  const reqBody = readImportFormPayload(forceAutoSave);
  const pairingBox = document.getElementById('openclaw-import-pairing');
  const addWrap = document.getElementById('openclaw-import-add-wrap');
  const importBtn = document.getElementById('openclaw-import-btn');
  const recheckBtn = document.getElementById('openclaw-import-recheck-btn');
  if (!reqBody.host) { openclawImportResultState = {kind: 'missing_host'}; renderOpenClawImportResult(); showToast(t('Host / IP is required'), 'error'); return; }
  ocSetHidden(addWrap, true); openclawImportResultState = {kind: 'probing'}; renderOpenClawImportResult();
  if (importBtn) { importBtn.disabled = true; }
  if (recheckBtn) { recheckBtn.disabled = true; }
  try {
    const res = await api('/api/openclaw/import-probe', { method: 'POST', body: JSON.stringify(reqBody) });
    if (res.status === 'paired') {
      ocSetHidden(pairingBox, true);
      openclawImportResultState = {kind: 'paired', serverVersion: res.server_version || '', agents: Array.isArray(res.agents) ? res.agents : []};
      renderOpenClawImportResult();
      if (res.saved && res.state) {
        openclawPendingImport = null;
        if (res.gateway_id) { openclawHostTestResults.set(res.gateway_id, Object.assign({}, res, { ok: true, tested_url: res.gateway_url })); }
        applyOpenClawServerPayload(res.state, true, res.gateway_id || null);
        renderOpenClaw(); ocNotifyActionBars();
        showToast(tf('Imported {name}', {name: res.gateway_name || res.gateway_url}), 'ok');
      } else {
        openclawPendingImport = Object.assign({}, res, { auth_token: reqBody.auth_token, allow_empty_token: reqBody.allow_empty_token });
        ocSetHidden(addWrap, false); showToast(t('Remote gateway paired and verified'), 'ok');
      }
      return;
    }
    if (res.status === 'pairing_required') {
      openclawPendingImport = null;
      ocSetText('openclaw-import-device-id', res.device_id || openclawDeviceId || '—');
      ocSetText('openclaw-import-approve-cmd', res.approve_command || 'openclaw devices list');
      openclawImportResultState = {kind: 'pairing_required', requestId: res.request_id || ''};
      renderOpenClawImportResult(); ocSetHidden(pairingBox, false); showToast(t('Device pairing approval required'), 'info');
      return;
    }
    ocSetHidden(pairingBox, true); openclawPendingImport = null;
    openclawImportResultState = {kind: 'error', message: res.message || ''};
    renderOpenClawImportResult(); showToast(res.message || t('Import check failed'), 'error');
  } catch (error) {
    ocSetHidden(pairingBox, true);
    openclawImportResultState = {kind: 'error', message: error.message || ''};
    renderOpenClawImportResult(); showToast(error.message, 'error');
  } finally {
    if (importBtn) { importBtn.disabled = false; }
    if (recheckBtn) { recheckBtn.disabled = false; }
  }
}

function bindOpenClawEvents() {
  const bind = (id, ev, fn) => { const el = document.getElementById(id); if (el && typeof el.addEventListener === 'function') { el.addEventListener(ev, fn); } };
  const editHost = (fn) => { const gw = findOpenClawGateway(openclawEditingId); if (gw) { fn(gw); } };

  bind('openclaw-enabled', 'change', (e) => { if (openclawDraft) { openclawDraft.enabled = !!e.target.checked; renderOpenClawHostsList(); updateOpenClawGuide(); } });
  bind('openclaw-bg-connect', 'change', (e) => { if (openclawDraft) { openclawDraft.background_connect = !!e.target.checked; } });
  bind('openclaw-in-app-alerts', 'change', (e) => { if (openclawDraft) { openclawDraft.in_app_alerts = !!e.target.checked; } });
  bind('openclaw-desktop-notify', 'change', (e) => { if (openclawDraft) { openclawDraft.desktop_notifications = !!e.target.checked; } });
  bind('openclaw-copy-device-btn', 'click', () => copyOpenClawText(openclawDeviceId || '', t('Device ID copied')));
  bind('openclaw-add-host-btn', 'click', addManualOpenClawHost);
  bind('openclaw-editor-close-btn', 'click', () => { openclawEditingId = null; renderOpenClawHostsList(); renderOpenClawHostEditor(); });

  bind('openclaw-host-name', 'input', (e) => editHost((gw) => {
    gw.name = e.target.value; ocSetText('openclaw-editor-title', tf('Edit Host · {name}', {name: gw.name || gw.id})); renderOpenClawHostsList();
  }));
  bind('openclaw-host-url', 'input', (e) => editHost((gw) => { gw.gateway_url = e.target.value; renderOpenClawHostsList(); updateOpenClawGuide(); }));
  bind('openclaw-host-token', 'input', (e) => editHost((gw) => {
    gw.auth_token = e.target.value;
    if (gw.clear_token && gw.auth_token.trim()) { gw.clear_token = false; renderOpenClawEditorTokenUi(gw); }
    renderOpenClawHostsList(); updateOpenClawGuide();
  }));
  bind('openclaw-host-enabled', 'change', (e) => editHost((gw) => { gw.enabled = !!e.target.checked; renderOpenClawHostsList(); updateOpenClawGuide(); }));
  bind('openclaw-host-allow-empty', 'change', (e) => editHost((gw) => { gw.allow_empty_token = !!e.target.checked; renderOpenClawHostsList(); }));

  bind('openclaw-host-token-toggle', 'click', () => togglePasswordInputReveal('openclaw-host-token', 'openclaw-host-token-toggle', 'token'));
  bind('openclaw-import-token-toggle', 'click', () => togglePasswordInputReveal('openclaw-import-token', 'openclaw-import-token-toggle', 'token'));
  bind('openclaw-detect-btn', 'click', detectLocalOpenClaw);
  bind('openclaw-test-btn', 'click', testOpenClawConnection);
  bind('openclaw-clear-token-btn', 'click', clearOpenClawToken);
  bind('openclaw-editor-copy-cmd-btn', 'click', () => { const el = document.getElementById('openclaw-editor-pairing-cmd'); copyOpenClawText(el ? el.textContent : '', t('Approve command copied')); });
  bind('openclaw-editor-recheck-btn', 'click', () => testOpenClawHost(openclawEditingId));

  bind('openclaw-import-paste', 'input', applySmartPasteToImportForm);
  bind('openclaw-import-btn', 'click', () => runImportOpenClawProbe());
  bind('openclaw-import-clear-btn', 'click', clearImportForm);
  bind('openclaw-import-add-draft-btn', 'click', addPendingImportToDraft);
  bind('openclaw-import-copy-cmd-btn', 'click', () => { const el = document.getElementById('openclaw-import-approve-cmd'); copyOpenClawText(el ? el.textContent : '', t('Approve command copied')); });
  bind('openclaw-import-recheck-btn', 'click', () => { const el = document.getElementById('openclaw-import-auto-save'); runImportOpenClawProbe(el ? !!el.checked : true); });
}

initOpenClawSelects();
bindOpenClawEvents();

onWebLangChange(() => {
  if (openclawImportSchemeSelect) {
    if (typeof openclawImportSchemeSelect.setOptions === 'function') { openclawImportSchemeSelect.setOptions(openclawSchemeOptions(), openclawImportSchemeSelect.value()); }
    if (typeof openclawImportSchemeSelect.setAriaLabel === 'function') { openclawImportSchemeSelect.setAriaLabel(t('WebSocket scheme')); }
  }
  if (openclawAgentSelect && typeof openclawAgentSelect.setAriaLabel === 'function') { openclawAgentSelect.setAriaLabel(t('Default Agent')); }
  renderOpenClawImportPasteHint(); renderOpenClawImportResult();
  if (!openclawDraft) {
    refreshOpenClawTokenRevealAria();
    if (openclawAgentSelect && typeof openclawAgentSelect.setOptions === 'function') { openclawAgentSelect.setOptions([{value: '', label: t('Auto (OpenClaw default)')}], openclawAgentSelect.value()); }
    ocSetText('openclaw-guide', openclawLoadError ? tf('Failed to load OpenClaw settings: {msg}', {msg: openclawLoadError}) : t('Loading OpenClaw settings…'));
    ocSetText('openclaw-hosts-summary', t('0 host(s)'));
    return;
  }
  renderOpenClaw(true);
});

actionBars.openclaw = createActionBar('actions-openclaw', { isDirty: openclawDirty, save: saveOpenClaw, reset: resetOpenClaw });

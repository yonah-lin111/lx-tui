// ===== OpenClaw view =====
let openclawState = null;
let openclawSavedConfig = null;
let openclawBaseline = null;
let openclawDetected = null;
let openclawRuntime = null;
let openclawWarning = null;
let openclawAgentSelect = null;
let openclawSavedHasToken = false;
let openclawSavedTokenPreview = null;
let openclawClearToken = false;

function initOpenClawSelect() {
  openclawAgentSelect = createSelect(document.getElementById('openclaw-agent-host'), {
    ariaLabel: 'Default agent',
    value: '',
    options: [{value: '', label: 'Auto (OpenClaw default)'}]
  });
}

function rebuildOpenClawAgentSelect(agents, selectedValue) {
  if (!openclawAgentSelect) { return; }
  const seen = new Set();
  const options = [{value: '', label: 'Auto (OpenClaw default)'}];
  if (Array.isArray(agents)) {
    for (const id of agents) {
      const trimmed = typeof id === 'string' ? id.trim() : '';
      if (!trimmed || seen.has(trimmed)) { continue; }
      seen.add(trimmed);
      options.push({value: trimmed, label: trimmed});
    }
  }
  const current = typeof selectedValue === 'string' ? selectedValue.trim() : '';
  if (current && !seen.has(current)) {
    options.push({value: current, label: current});
  }
  openclawAgentSelect.setOptions(options, current);
}

function openclawValues() {
  return {
    enabled: document.getElementById('openclaw-enabled').checked,
    gateway_url: document.getElementById('openclaw-url').value.trim(),
    auth_token: document.getElementById('openclaw-token').value.trim(),
    clear_token: openclawClearToken,
    default_agent: openclawAgentSelect ? openclawAgentSelect.value() : '',
    desktop_notifications: document.getElementById('openclaw-desktop-notify').checked,
    in_app_alerts: document.getElementById('openclaw-in-app-alerts').checked,
    background_connect: document.getElementById('openclaw-bg-connect').checked
  };
}

function openclawDirty() {
  if (!openclawBaseline) { return false; }
  return JSON.stringify(openclawValues()) !== JSON.stringify(openclawBaseline);
}

function toggleOpenClawTokenVisibility() {
  const input = document.getElementById('openclaw-token');
  const button = document.getElementById('openclaw-token-toggle');
  if (!input || !button) { return; }
  const show = input.type === 'password';
  input.type = show ? 'text' : 'password';
  if (button.classList) { button.classList.toggle('revealed', show); }
  if (typeof button.setAttribute === 'function') {
    button.setAttribute('aria-pressed', show ? 'true' : 'false');
    button.setAttribute('aria-label', show ? 'Hide token' : 'Show token');
  }
  if (typeof input.focus === 'function') { input.focus(); }
}

function resetOpenClawTokenReveal() {
  const input = document.getElementById('openclaw-token');
  const button = document.getElementById('openclaw-token-toggle');
  if (input) { input.type = 'password'; }
  if (button) {
    if (button.classList) { button.classList.remove('revealed'); }
    if (typeof button.setAttribute === 'function') {
      button.setAttribute('aria-pressed', 'false');
      button.setAttribute('aria-label', 'Show token');
    }
  }
}

function bindOpenClawTokenToggle() {
  const button = document.getElementById('openclaw-token-toggle');
  if (button && typeof button.addEventListener === 'function') {
    button.addEventListener('click', toggleOpenClawTokenVisibility);
  }
  const input = document.getElementById('openclaw-token');
  if (input && typeof input.addEventListener === 'function') {
    input.addEventListener('input', () => {
      if (openclawClearToken && input.value.trim()) {
        openclawClearToken = false;
        renderOpenClawTokenUi();
      }
      updateOpenClawGuide();
    });
  }
}

function renderOpenClawTokenUi() {
  const input = document.getElementById('openclaw-token');
  const clearBtn = document.getElementById('openclaw-clear-token-btn');
  const willKeepSaved = openclawSavedHasToken && !openclawClearToken;
  if (input) {
    if (openclawClearToken) {
      input.placeholder = 'Saved token will be cleared on Save (or enter a new token)';
    } else if (willKeepSaved) {
      const preview = openclawSavedTokenPreview || '••••';
      input.placeholder = 'Saved token (' + preview + ') — leave empty to keep';
    } else {
      input.placeholder = 'Leave empty to auto-detect from ~/.openclaw/openclaw.json';
    }
  }
  if (clearBtn) {
    if (clearBtn.classList) {
      clearBtn.classList.toggle('hidden', !willKeepSaved);
    }
    clearBtn.disabled = !willKeepSaved;
  }
}

function clearOpenClawToken() {
  const input = document.getElementById('openclaw-token');
  if (input) { input.value = ''; }
  openclawClearToken = true;
  renderOpenClawTokenUi();
  updateOpenClawGuide();
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

function formatOpenClawBytes(bytes) {
  if (!bytes || bytes <= 0) { return ''; }
  const mib = bytes / (1024 * 1024);
  if (mib >= 1) {
    return mib.toFixed(mib >= 10 ? 0 : 1).replace(/\.0$/, '') + ' MiB';
  }
  return Math.round(bytes / 1024) + ' KiB';
}

function renderOpenClawOverview(summary) {
  const statusEl = document.getElementById('openclaw-overview-status');
  const versionEl = document.getElementById('openclaw-overview-version');
  const agentsEl = document.getElementById('openclaw-overview-agents');
  const modelEl = document.getElementById('openclaw-overview-model');
  const limitsEl = document.getElementById('openclaw-overview-limits');
  const enabled = document.getElementById('openclaw-enabled').checked;

  const data = summary || null;
  if (statusEl) {
    if (!enabled) {
      statusEl.textContent = 'Disabled';
    } else if (!data) {
      statusEl.textContent = 'Not connected (click Test Connection to probe)';
    } else if (data.ok === true || data.connected === true) {
      statusEl.textContent = data.status_label || 'Connected';
    } else {
      statusEl.textContent = data.status_label || data.error || 'Disconnected';
    }
  }
  if (versionEl) {
    versionEl.textContent = (data && data.version) ? data.version : '—';
  }
  if (agentsEl) {
    if (data && Array.isArray(data.agents) && data.agents.length > 0) {
      agentsEl.textContent = data.agents.join(', ');
    } else if (openclawDetected && Array.isArray(openclawDetected.configured_agents) && openclawDetected.configured_agents.length > 0) {
      agentsEl.textContent = openclawDetected.configured_agents.join(', ') + ' (from ~/.openclaw)';
    } else {
      agentsEl.textContent = '—';
    }
  }
  if (modelEl) {
    modelEl.textContent = (data && data.default_model) ? data.default_model : '—';
  }
  if (limitsEl) {
    const imgLimit = data ? formatOpenClawBytes(data.max_image_bytes) : '';
    const fileLimit = data ? formatOpenClawBytes(data.max_attachment_bytes) : '';
    if (imgLimit || fileLimit) {
      const parts = [];
      if (imgLimit) { parts.push(imgLimit + ' image'); }
      if (fileLimit) { parts.push(fileLimit + ' file'); }
      limitsEl.textContent = parts.join(' / ');
    } else {
      limitsEl.textContent = '—';
    }
  }
}

function updateOpenClawGuide() {
  const guide = document.getElementById('openclaw-guide');
  if (!guide) { return; }
  if (openclawWarning) {
    guide.textContent = 'Warning: ' + openclawWarning + ' — fell back to defaults. Save to repair openclaw.json.';
    return;
  }
  const values = openclawValues();
  if (!values.enabled) {
    guide.textContent = 'OpenClaw integration is disabled. Enable it above and Save to use Automation mode in lx-tui.';
    return;
  }
  if (openclawRuntime) {
    if (openclawRuntime.connected) {
      const ver = openclawRuntime.version ? ' (v' + openclawRuntime.version + ')' : '';
      guide.textContent = 'Connected to OpenClaw Gateway' + ver + '. Automation mode is ready.';
      return;
    }
    const label = openclawRuntime.status_label || 'Disconnected';
    const detail = openclawRuntime.detail ? ' — ' + openclawRuntime.detail : '';
    const lower = (label + ' ' + (openclawRuntime.detail || '')).toLowerCase();
    if (lower.includes('auth') || lower.includes('token')) {
      guide.textContent = label + detail + '. Click Auto-detect from ~/.openclaw to refresh the token, then Test Connection and Save.';
      return;
    }
    if (lower.includes('reach') || lower.includes('refused') || lower.includes('offline')) {
      guide.textContent = label + detail + '. Make sure the local gateway is running (openclaw gateway start), then click Test Connection.';
      return;
    }
    if (lower.includes('config')) {
      guide.textContent = label + detail + '. Click Auto-detect from ~/.openclaw or enter your Gateway Auth Token above.';
      return;
    }
    guide.textContent = label + detail;
    return;
  }
  const hasToken = !!values.auth_token || (openclawSavedHasToken && !openclawClearToken);
  if (!hasToken && (!openclawDetected || !openclawDetected.installed)) {
    guide.textContent = 'OpenClaw is not configured yet. Install OpenClaw and run "openclaw onboard", or enter your Gateway URL and Auth Token and click Test Connection.';
    return;
  }
  if (!hasToken && openclawDetected && openclawDetected.installed) {
    if (openclawDetected.auth_mode === 'none') {
      guide.textContent = 'Local ~/.openclaw/openclaw.json detected (auth mode: none). Click Test Connection or Save.';
      return;
    }
    guide.textContent = 'Local ~/.openclaw/openclaw.json detected. Click "Auto-detect from ~/.openclaw" to fill your Gateway URL and token, then Test Connection and Save.';
    return;
  }
  guide.textContent = 'Click "Test Connection" to verify the Gateway before saving, or Save to apply changes to lx-tui.';
}

function collectedOpenClawAgents() {
  const merged = [];
  const seen = new Set();
  const addAll = (list) => {
    if (!Array.isArray(list)) { return; }
    for (const id of list) {
      if (typeof id === 'string' && id.trim() && !seen.has(id.trim())) {
        seen.add(id.trim());
        merged.push(id.trim());
      }
    }
  };
  if (openclawRuntime) { addAll(openclawRuntime.agents); }
  if (openclawDetected) { addAll(openclawDetected.configured_agents); }
  return merged;
}

function renderOpenClaw() {
  if (!openclawState) { return; }
  resetOpenClawTokenReveal();
  openclawSavedHasToken = !!openclawState.has_token;
  openclawSavedTokenPreview = openclawState.token_preview || null;
  openclawClearToken = false;
  document.getElementById('openclaw-enabled').checked = openclawState.enabled !== false;
  document.getElementById('openclaw-url').value = openclawState.gateway_url || 'ws://127.0.0.1:18789';
  document.getElementById('openclaw-token').value = '';
  renderOpenClawTokenUi();
  rebuildOpenClawAgentSelect(collectedOpenClawAgents(), openclawState.default_agent || '');
  document.getElementById('openclaw-in-app-alerts').checked = openclawState.in_app_alerts !== false;
  document.getElementById('openclaw-desktop-notify').checked = openclawState.desktop_notifications !== false;
  document.getElementById('openclaw-bg-connect').checked = openclawState.background_connect !== false;
  renderOpenClawOverview(openclawRuntime);
  updateOpenClawGuide();
}

function resetOpenClaw() {
  if (!openclawBaseline) { return; }
  openclawState = openclawSavedConfig
    ? JSON.parse(JSON.stringify(openclawSavedConfig))
    : JSON.parse(JSON.stringify(openclawBaseline));
  renderOpenClaw();
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

async function loadOpenClaw(force) {
  if (openclawState && !force) { return; }
  const guide = document.getElementById('openclaw-guide');
  if (guide) { guide.textContent = 'Loading OpenClaw settings…'; }
  try {
    const payload = await api('/api/openclaw');
    openclawState = payload.config || {};
    openclawSavedConfig = JSON.parse(JSON.stringify(openclawState));
    openclawDetected = payload.detected || null;
    openclawRuntime = payload.runtime_status || null;
    openclawWarning = payload.warning || null;
    renderOpenClaw();
    // 先渲染控件再采集基线，确保键序、trim 规则与 openclawDirty() 严格同源。
    openclawBaseline = openclawValues();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    if (openclawWarning) {
      showToast(openclawWarning, 'error');
    }
  } catch (error) {
    if (guide) { guide.textContent = 'Failed to load OpenClaw settings: ' + error.message; }
    showToast(error.message, 'error');
  }
}

async function saveOpenClaw() {
  try {
    const payload = await api('/api/openclaw', {
      method: 'PUT',
      body: JSON.stringify(openclawValues())
    });
    openclawState = payload.config || openclawValues();
    openclawSavedConfig = JSON.parse(JSON.stringify(openclawState));
    if (payload.detected !== undefined) { openclawDetected = payload.detected; }
    if (payload.runtime_status !== undefined) { openclawRuntime = payload.runtime_status; }
    openclawWarning = null;
    renderOpenClaw();
    openclawBaseline = openclawValues();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast('OpenClaw settings saved', 'ok');
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}

async function detectLocalOpenClaw() {
  const guide = document.getElementById('openclaw-guide');
  try {
    const res = await api('/api/openclaw/detect', {method: 'POST', body: '{}'});
    if (!res.installed) {
      const msg = res.hint || 'Local ~/.openclaw/openclaw.json was not found. Install OpenClaw and run `openclaw onboard` first.';
      if (guide) { guide.textContent = msg; }
      showToast('Local OpenClaw config not found', 'error');
      return;
    }
    openclawDetected = {
      installed: true,
      config_path: res.config_path || null,
      gateway_url: res.gateway_url || 'ws://127.0.0.1:18789',
      auth_mode: res.auth_mode || null,
      has_token: !!res.auth_token,
      default_agent: res.default_agent || null,
      configured_agents: Array.isArray(res.configured_agents) ? res.configured_agents : []
    };
    document.getElementById('openclaw-url').value = res.gateway_url || 'ws://127.0.0.1:18789';
    if (res.auth_token) {
      openclawClearToken = false;
      document.getElementById('openclaw-token').value = res.auth_token;
    }
    renderOpenClawTokenUi();
    const selectedAgent = res.default_agent || (openclawAgentSelect ? openclawAgentSelect.value() : '');
    rebuildOpenClawAgentSelect(openclawDetected.configured_agents, selectedAgent);
    renderOpenClawOverview(openclawRuntime);
    if (guide) {
      guide.textContent = 'Detected local OpenClaw config. Click Test Connection, then Save.';
    }
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast('Detected local OpenClaw settings', 'ok');
  } catch (error) {
    showToast(error.message, 'error');
  }
}

async function testOpenClawConnection() {
  const values = openclawValues();
  const statusEl = document.getElementById('openclaw-test-result');
  const guide = document.getElementById('openclaw-guide');
  const button = document.getElementById('openclaw-test-btn');
  if (statusEl) {
    statusEl.className = 'status';
    statusEl.textContent = 'Testing connection…';
  }
  if (button) { button.disabled = true; }
  try {
    const res = await api('/api/openclaw/test', {
      method: 'POST',
      body: JSON.stringify({
        gateway_url: values.gateway_url,
        auth_token: values.auth_token
      })
    });
    renderOpenClawOverview(res);
    if (res.ok) {
      rebuildOpenClawAgentSelect(res.agents || [], values.default_agent);
      if (statusEl) {
        statusEl.className = 'status ok';
        statusEl.textContent = 'Connected · OpenClaw ' + (res.version || 'unknown');
      }
      if (guide) {
        guide.textContent = openclawDirty()
          ? 'Connection succeeded. Click Save to apply your updated settings.'
          : 'Connection succeeded. Automation mode is ready.';
      }
      showToast('OpenClaw connection succeeded', 'ok');
    } else {
      const detail = (res.error || 'Connection failed') + (res.hint ? ' — ' + res.hint : '');
      if (statusEl) {
        statusEl.className = 'status error';
        statusEl.textContent = detail;
      }
      if (guide && res.hint) {
        guide.textContent = res.hint;
      }
      showToast(res.error || 'Connection failed', 'error');
    }
  } catch (error) {
    if (statusEl) {
      statusEl.className = 'status error';
      statusEl.textContent = error.message;
    }
    showToast(error.message, 'error');
  } finally {
    if (button) { button.disabled = false; }
  }
}

initOpenClawSelect();
bindOpenClawTokenToggle();

actionBars.openclaw = createActionBar('actions-openclaw', {
  isDirty: openclawDirty,
  save: saveOpenClaw,
  reset: resetOpenClaw
});

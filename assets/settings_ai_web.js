// ===== AI Web prompt injection views (DeepSeek / Gemini / Grok) =====
if (typeof t !== 'function') { globalThis.t = (s) => (s == null ? '' : String(s)); }
if (typeof tf !== 'function') { globalThis.tf = (s, v) => Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(v[k] == null ? '' : String(v[k])), t(s)); }
if (typeof onWebLangChange !== 'function') { globalThis.onWebLangChange = () => () => {}; }

const AI_WEB_SITES = ['deepseek', 'gemini', 'grok'];
const AI_WEB_SITE_LABELS = {deepseek: 'DeepSeek', gemini: 'Gemini', grok: 'Grok'};
const AI_WEB_DEFAULT_MAX_CHARS = 32768;

let aiWebBaseline = null;
let aiWebLoaded = false;
let aiWebLoadingPromise = null;
let aiWebMaxChars = AI_WEB_DEFAULT_MAX_CHARS;
let aiWebWarning = null;
let aiWebLoadError = '';

function normalizeAiWebPromptText(raw) {
  return String(raw == null ? '' : raw).replace(/\r\n/g, '\n').replace(/\r/g, '\n');
}

function aiWebEnabledEl(site) {
  return document.getElementById('ai-web-' + site + '-enabled');
}

function aiWebPromptEl(site) {
  return document.getElementById('ai-web-' + site + '-prompt');
}

function aiWebCountEl(site) {
  return document.getElementById('ai-web-' + site + '-count');
}

function aiWebErrorEl(site) {
  return document.getElementById('ai-web-' + site + '-error');
}

function aiWebStatusEl(site) {
  return document.getElementById('ai-web-' + site + '-status');
}

function aiWebSiteValues(site) {
  const enabledEl = aiWebEnabledEl(site);
  const promptEl = aiWebPromptEl(site);
  return {
    enabled: enabledEl ? !!enabledEl.checked : true,
    prompt: normalizeAiWebPromptText(promptEl ? promptEl.value : '')
  };
}

function validateAiWebPromptText(promptText) {
  if (promptText.toLowerCase().includes('</system_prompt>')) {
    return t('Prompt must not contain </system_prompt>');
  }
  if (/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(promptText)) {
    return t('Prompt contains unsupported control characters');
  }
  if (Array.from(promptText).length > aiWebMaxChars) {
    return tf('Prompt exceeds {max} characters', {max: aiWebMaxChars});
  }
  return '';
}

function aiWebSiteDirty(site) {
  if (!aiWebBaseline || !aiWebBaseline[site]) { return false; }
  const cur = aiWebSiteValues(site);
  const base = aiWebBaseline[site];
  return cur.enabled !== !!base.enabled || cur.prompt !== base.prompt;
}

function renderAiWebSiteMeta(site) {
  const promptEl = aiWebPromptEl(site);
  const enabledEl = aiWebEnabledEl(site);
  const countEl = aiWebCountEl(site);
  const errorEl = aiWebErrorEl(site);
  const statusEl = aiWebStatusEl(site);
  const raw = normalizeAiWebPromptText(promptEl ? promptEl.value : '');
  const charCount = Array.from(raw).length;

  if (countEl) {
    countEl.textContent = charCount + ' / ' + aiWebMaxChars;
    countEl.classList.toggle('error', charCount > aiWebMaxChars);
  }
  const err = validateAiWebPromptText(raw);
  if (errorEl) {
    errorEl.textContent = err;
    errorEl.hidden = !err;
  }
  if (statusEl) {
    if (aiWebLoadError) {
      statusEl.textContent = tf('Failed to load: {msg}', {msg: aiWebLoadError});
    } else if (!aiWebLoaded) {
      statusEl.textContent = t('Loading…');
    } else {
      const enabled = enabledEl ? !!enabledEl.checked : true;
      const configured = raw.trim().length > 0;
      let text = !configured
        ? t('No prompt configured')
        : (enabled ? t('Injection enabled by default') : t('Injection disabled by default'));
      if (aiWebWarning) {
        text += ' · ' + tf('Warning: {msg}', {msg: aiWebWarning});
      }
      statusEl.textContent = text;
    }
  }
}

function renderAiWebMeta() {
  for (const site of AI_WEB_SITES) {
    renderAiWebSiteMeta(site);
  }
}

function setAiWebInputsDisabled(disabled) {
  const flag = !!disabled;
  for (const site of AI_WEB_SITES) {
    const enabledEl = aiWebEnabledEl(site);
    const promptEl = aiWebPromptEl(site);
    if (enabledEl) { enabledEl.disabled = flag; }
    if (promptEl) { promptEl.disabled = flag; }
  }
}

function applyAiWebPayloadToDom(payload) {
  if (!payload || typeof payload !== 'object') {
    throw new Error('Invalid AI Web config payload');
  }
  aiWebMaxChars = Number(payload && payload.maxChars) || AI_WEB_DEFAULT_MAX_CHARS;
  aiWebWarning = (payload && payload.warning) || null;
  const nextBaseline = {};
  for (const site of AI_WEB_SITES) {
    const item = (payload && payload[site]) || {};
    const enabled = item.enabled !== false;
    const prompt = normalizeAiWebPromptText(item.prompt || '');
    nextBaseline[site] = {enabled: enabled, prompt: prompt};
    const enabledEl = aiWebEnabledEl(site);
    const promptEl = aiWebPromptEl(site);
    if (enabledEl) { enabledEl.checked = enabled; }
    if (promptEl) { promptEl.value = prompt; }
  }
  aiWebBaseline = nextBaseline;
  aiWebLoaded = true;
  aiWebLoadError = '';
  setAiWebInputsDisabled(false);
  renderAiWebMeta();
}

function resetAiWebSite(site) {
  if (!aiWebBaseline || !aiWebBaseline[site]) { return; }
  const base = aiWebBaseline[site];
  const enabledEl = aiWebEnabledEl(site);
  const promptEl = aiWebPromptEl(site);
  if (enabledEl) { enabledEl.checked = !!base.enabled; }
  if (promptEl) { promptEl.value = base.prompt; }
  renderAiWebSiteMeta(site);
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

function loadAiWeb(force) {
  if (aiWebLoaded && !force) { return Promise.resolve(); }
  if (aiWebLoadingPromise) { return aiWebLoadingPromise; }
  if (force && AI_WEB_SITES.some(aiWebSiteDirty) && !confirm(t('Discard unsaved changes?'))) {
    return Promise.resolve();
  }
  aiWebLoadError = '';
  if (!aiWebLoaded) {
    for (const site of AI_WEB_SITES) {
      const statusEl = aiWebStatusEl(site);
      if (statusEl) { statusEl.textContent = t('Loading…'); }
    }
  }
  aiWebLoadingPromise = (async () => {
    try {
      const payload = await api('/api/ai-web');
      applyAiWebPayloadToDom(payload);
      if (typeof refreshActionBars === 'function') { refreshActionBars(); }
      if (aiWebWarning) {
        showToast(aiWebWarning, 'error');
      }
    } catch (error) {
      aiWebLoadError = error.message;
      if (!aiWebLoaded) { setAiWebInputsDisabled(true); }
      renderAiWebMeta();
      showToast(error.message, 'error');
    } finally {
      aiWebLoadingPromise = null;
    }
  })();
  return aiWebLoadingPromise;
}

async function saveAiWebPrompts() {
  const body = {};
  for (const site of AI_WEB_SITES) {
    if (!aiWebSiteDirty(site)) { continue; }
    const values = aiWebSiteValues(site);
    const validationErr = validateAiWebPromptText(values.prompt);
    if (validationErr) {
      renderAiWebSiteMeta(site);
      const err = new Error(AI_WEB_SITE_LABELS[site] + ': ' + validationErr);
      err.tab = site;
      showToast(err.message, 'error');
      throw err;
    }
    body[site] = values;
  }
  if (Object.keys(body).length === 0) { return; }
  try {
    const payload = await api('/api/ai-web', {
      method: 'PUT',
      body: JSON.stringify(body)
    });
    applyAiWebPayloadToDom(payload);
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast(t('AI Web prompts saved'), 'ok');
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}

for (const site of AI_WEB_SITES) {
  const enabledEl = aiWebEnabledEl(site);
  const promptEl = aiWebPromptEl(site);
  if (enabledEl) {
    enabledEl.addEventListener('change', () => {
      renderAiWebSiteMeta(site);
      if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    });
  }
  if (promptEl) {
    promptEl.addEventListener('input', () => {
      renderAiWebSiteMeta(site);
      if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    });
  }
  actionBars[site] = createActionBar('actions-' + site, {
    isDirty: () => aiWebSiteDirty(site),
    save: saveAiWebPrompts,
    reset: () => resetAiWebSite(site)
  });
}

onWebLangChange(() => {
  renderAiWebMeta();
});

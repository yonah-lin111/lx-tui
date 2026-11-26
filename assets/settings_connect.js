// ===== Quick Connect view =====
// 预设供应商的列表、说明横幅、表单字段、OAuth 授权与连接状态保存。
// 数据来自 GET /api/models/settings 的 quickConnect；本文件在 settings_models.js
// 之后加载，与它共享同一条全局作用域（activeProviderTab / modelsDraft）。

let providerSearch = '';
let presetOAuth = null; // { attemptId, url, userCode, instructions, mode, timer }

function presetList() {
  return (modelsDraft && modelsDraft.quickConnect) || [];
}

function presetBaseline(id) {
  if (!modelsBaseline || !Array.isArray(modelsBaseline.quickConnect)) { return null; }
  return modelsBaseline.quickConnect.find((preset) => preset.id === id) || null;
}

function isPresetDirty(preset) {
  const base = presetBaseline(preset.id);
  return !base || JSON.stringify(preset) !== JSON.stringify(base);
}

// 当前编辑对象：Quick Connect 预设或自定义供应商，字段形状一致。
function currentPreset() {
  if (!modelsDraft) { return null; }
  return (modelsDraft.quickConnect || []).find((preset) => preset.id === selectedPresetId) || null;
}

// GET 快照到预设草稿的映射（settings_models.js 的 snapshotToDraft 复用）。
function draftPresetSnapshot(preset) {
  return {
    key: preset.id, id: preset.id, type: preset.type, name: preset.name,
    note: preset.note || '', defaultBaseUrl: preset.defaultBaseUrl || '',
    baseUrl: preset.baseUrl || '', enabled: !!preset.enabled, connected: !!preset.connected,
    connectionType: preset.connectionType || null,
    connectionLabel: preset.connectionLabel || 'Not connected',
    apiKey: preset.apiKey || '', formAnswers: Object.assign({}, preset.formAnswers || {}),
    envVars: preset.envVars || [], methods: preset.methods || [],
    models: draftModels(preset.models), defaultModels: draftModels(preset.defaultModels)
  };
}

function formatConnectionLabel(label) {
  if (!label || label === 'Not connected') { return t('Not connected'); }
  if (label === 'Connected · API key' || label === 'Connected · OAuth') { return t(label); }
  if (label.startsWith('Connected · $')) {
    return tf('Connected · {env}', {env: label.slice('Connected · '.length)});
  }
  return t(label);
}

function formatOAuthInstructions(text) {
  if (!text) { return t('Continue in your browser.'); }
  if (text.startsWith('Enter code: ')) {
    return tf('Enter code: {code}', {code: text.slice('Enter code: '.length)});
  }
  return t(text);
}

// 只刷新 quickConnect 快照（不重放 Custom 草稿）：Disconnect / OAuth / 预设保存
// 完成后调用，避免全量 loadModels() 冲掉用户在 Custom Tab 未保存的修改。
async function refreshQuickConnectState(targetIds) {
  if (!modelsDraft) { return; }
  const targets = new Set(Array.isArray(targetIds) ? targetIds : (targetIds ? [targetIds] : []));
  const data = await api('/api/models/settings');
  const latest = (data.quickConnect || []).map(draftPresetSnapshot);
  const latestById = new Map(latest.map((preset) => [preset.id, preset]));
  const dirty = new Set((modelsDraft.quickConnect || []).filter(isPresetDirty).map((preset) => preset.id));
  modelsDraft.revision = data.revision || '';
  if (modelsBaseline) {
    modelsBaseline.revision = modelsDraft.revision;
    modelsBaseline.quickConnect = JSON.parse(JSON.stringify(latest));
  }
  for (const preset of (modelsDraft.quickConnect || [])) {
    const next = latestById.get(preset.id);
    if (!next) { continue; }
    if (!dirty.has(preset.id) || targets.has(preset.id)) {
      Object.assign(preset, JSON.parse(JSON.stringify(next)));
    }
  }
  // 指向已断开/已禁用预设的默认与标题选择立即清空，下次保存不再 422。
  const presetIds = new Set(latest.map((preset) => preset.id));
  const usable = new Set(latest.filter((preset) => preset.connected && preset.enabled).map((preset) => preset.id));
  for (const key of ['defaultModel', 'titleSummary', 'recapSummary']) {
    const selection = modelsDraft[key];
    if (selection && presetIds.has(selection.provider) && !usable.has(selection.provider)) {
      modelsDraft[key] = null;
    }
  }
  const revEl = document.getElementById('models-revision');
  if (revEl) { revEl.textContent = tf('revision {rev}', {rev: String(data.revision || '').slice(0, 8)}); }
  renderProviders();
  renderEditor();
  renderDefaultModel();
  refreshActionBars();
}

function switchProviderTab(tab) {
  const next = tab === 'custom' ? 'custom' : 'quick';
  if (activeProviderTab === next) { return; }
  activeProviderTab = next;
  // 切 Tab 不取消后台 OAuth：切回 Quick Connect 时继续展示等待卡片。
  hideFetchCandidates();
  const quickTab = document.getElementById('prov-tab-quick');
  const customTab = document.getElementById('prov-tab-custom');
  const quick = activeProviderTab === 'quick';
  quickTab.classList.toggle('active', quick);
  customTab.classList.toggle('active', !quick);
  quickTab.setAttribute('aria-selected', quick ? 'true' : 'false');
  customTab.setAttribute('aria-selected', quick ? 'false' : 'true');
  document.getElementById('new-provider-row').classList.toggle('hidden', quick);
  setEmptyNewProviderVisible(!quick);
  renderProviders();
  renderEditor();
  refreshActionBars();
}

// 空态的 “New provider” 只属于 Custom；Quick Connect 预设不能再新建。
function setEmptyNewProviderVisible(visible) {
  const button = document.querySelector('#provider-empty .primary');
  if (button) { button.classList.toggle('hidden', !visible); }
}

function onProviderSearchInput(value) {
  providerSearch = value || '';
  renderProviders();
}

function presetMatchesSearch(preset) {
  const query = providerSearch.trim().toLowerCase();
  if (!query) { return true; }
  return String(preset.name || '').toLowerCase().includes(query)
    || String(preset.id || '').toLowerCase().includes(query);
}

function renderPresetList() {
  const list = document.getElementById('provider-list');
  const items = presetList().filter(presetMatchesSearch);
  items.sort((left, right) => {
    const connected = (left.connected ? 0 : 1) - (right.connected ? 0 : 1);
    if (connected !== 0) { return connected; }
    return String(left.name || left.id).localeCompare(String(right.name || right.id), undefined, {sensitivity: 'base'});
  });
  if (items.length === 0) {
    list.appendChild(domEl('p', 'nav-empty', t('No matching providers.')));
    return;
  }
  for (const preset of items) {
    const row = domEl('button', 'nav-item' + (preset.id === selectedPresetId ? ' selected' : '') + (isPresetDirty(preset) ? ' dirty' : ''));
    row.type = 'button';
    row.dataset.key = preset.id;
    row.appendChild(domEl('span', 'nav-name', preset.name || preset.id));
    const status = domEl('span', 'nav-status' + (preset.connected ? ' connected' : ''), formatConnectionLabel(preset.connectionLabel));
    row.appendChild(status);
    row.onclick = () => selectPreset(preset.id);
    list.appendChild(row);
  }
}

function selectPreset(id) {
  if (id !== selectedPresetId) { dismissPresetOAuth(false); }
  selectedPresetId = id;
  hideFetchCandidates();
  renderProviders();
  renderEditor();
}

function presetMethods(preset, type) {
  return (preset.methods || []).filter((method) => method.type === type);
}

function presetFieldActive(field, answers) {
  if (!field.whenEq) { return true; }
  return answers[field.whenEq[0]] === field.whenEq[1];
}

function presetMethodsSummary(preset) {
  const labels = [];
  const oauth = presetMethods(preset, 'oauth');
  if (oauth.length) {
    labels.push(tf('Sign-in: {methods}', {methods: oauth.map((method) => t(method.label)).join(', ')}));
  }
  if (presetMethods(preset, 'apiKey').length) { labels.push(t('API key')); }
  if ((preset.envVars || []).length) {
    labels.push(tf('Env: {vars}', {vars: preset.envVars.map((name) => '$' + name).join(', ')}));
  }
  return labels.join(' · ') || t('API key');
}

function presetHasForm(preset) {
  return (preset.methods || []).some((method) => (method.form || []).length > 0);
}

function renderPresetFormFields(preset) {
  const host = document.getElementById('preset-form-fields');
  // select 菜单挂在 body 上，宿主重绘前必须销毁，否则每次改字段都残留一个菜单。
  for (const selectHost of host.querySelectorAll('.select-host')) {
    if (selectHost._selectInstance) { selectHost._selectInstance.destroy(); }
  }
  while (host.firstChild) { host.removeChild(host.firstChild); }
  const answers = preset.formAnswers || (preset.formAnswers = {});
  const seen = new Set();
  for (const method of preset.methods || []) {
    for (const field of method.form || []) {
      if (seen.has(field.key)) { continue; }
      seen.add(field.key);
      if (!presetFieldActive(field, answers)) { continue; }
      host.appendChild(presetField(preset, field, answers));
    }
  }
}

function presetField(preset, field, answers) {
  const wrap = domEl('div');
  const labelText = t(field.label);
  wrap.appendChild(domEl('label', null, labelText + (field.required ? ' *' : '')));
  const options = Array.isArray(field.options) ? field.options : [];
  if (options.length) {
    const selectHost = domEl('div', 'select-host');
    wrap.appendChild(selectHost);
    createSelect(selectHost, {
      ariaLabel: labelText,
      value: answers[field.key] || '',
      options: [{value: '', label: field.placeholder ? t(field.placeholder) : t('(select)')}].concat(options.map((option) => ({
        value: option.value,
        label: t(option.label) + (option.description ? ' — ' + t(option.description) : '')
      }))),
      onChange: (value) => {
        answers[field.key] = value;
        markModelsDirty();
        renderPresetFormFields(preset);
      }
    });
    return wrap;
  }
  const input = document.createElement('input');
  input.type = 'text';
  input.value = answers[field.key] || '';
  input.placeholder = field.placeholder ? t(field.placeholder) : '';
  input.oninput = () => { answers[field.key] = input.value; markModelsDirty(); };
  wrap.appendChild(input);
  return wrap;
}

function renderPresetEditor() {
  setEmptyNewProviderVisible(false);
  const preset = currentPreset();
  document.getElementById('provider-empty').classList.toggle('hidden', !!preset);
  document.getElementById('provider-editor').classList.toggle('hidden', !preset);
  document.getElementById('preset-banner').classList.toggle('hidden', !preset);
  document.getElementById('custom-editor-actions').classList.toggle('hidden', true);
  document.getElementById('preset-editor-actions').classList.toggle('hidden', !preset);
  document.getElementById('preset-oauth-card').classList.toggle('hidden', !preset || !presetMethods(preset, 'oauth').length);
  document.getElementById('preset-fields-card').classList.toggle('hidden', !preset || !presetHasForm(preset));
  if (!preset) { return; }
  document.getElementById('provider-legend').textContent = preset.name || preset.id;
  const status = document.getElementById('preset-status-badge');
  status.textContent = formatConnectionLabel(preset.connectionLabel);
  status.classList.toggle('connected', !!preset.connected);
  document.getElementById('preset-banner-desc').textContent = preset.note ? t(preset.note) : t('Built-in quick connect preset.');
  document.getElementById('preset-banner-methods').textContent = presetMethodsSummary(preset);
  const nameInput = document.getElementById('prov-name');
  nameInput.value = preset.name;
  nameInput.readOnly = true;
  document.getElementById('prov-id').value = preset.id;
  document.getElementById('prov-base-url').value = preset.baseUrl;
  document.getElementById('prov-api-key').value = preset.apiKey;
  document.getElementById('prov-enabled').checked = !!preset.enabled;
  document.getElementById('prov-api-key').type = 'password';
  document.getElementById('prov-key-reveal').classList.remove('revealed');
  document.getElementById('prov-key-reveal').setAttribute('aria-pressed', 'false');
  document.getElementById('prov-key-reveal').setAttribute('aria-label', t('Show API key'));
  const typeButton = document.querySelector('#prov-type-host .select-button');
  if (typeButton) { typeButton.disabled = true; }
  modelSelects.provType.setValue(preset.type);
  renderPresetFormFields(preset);
  renderPresetOAuth(preset);
  renderModelList();
}

// Custom 编辑区重新接管：隐藏预设专属区块并恢复名称输入。
function hidePresetEditor() {
  document.getElementById('preset-banner').classList.add('hidden');
  document.getElementById('preset-editor-actions').classList.add('hidden');
  document.getElementById('custom-editor-actions').classList.remove('hidden');
  document.getElementById('preset-oauth-card').classList.add('hidden');
  document.getElementById('preset-fields-card').classList.add('hidden');
  document.getElementById('prov-name').readOnly = false;
  const typeButton = document.querySelector('#prov-type-host .select-button');
  if (typeButton) { typeButton.disabled = false; }
  setEmptyNewProviderVisible(true);
}

function renderPresetOAuth(preset) {
  const host = document.getElementById('preset-oauth-methods');
  while (host.firstChild) { host.removeChild(host.firstChild); }
  for (const method of presetMethods(preset, 'oauth')) {
    const button = domEl('button', 'primary', tf('Sign in with {name}', {name: method.label ? t(method.label) : 'OAuth'}));
    button.type = 'button';
    button.onclick = () => startPresetOAuth(method.id);
    host.appendChild(button);
  }
  renderPresetOAuthPending();
}

function renderPresetOAuthPending() {
  const box = document.getElementById('preset-oauth-pending');
  const prevInput = box.querySelector('.preset-oauth-inline input');
  const prevCode = prevInput ? prevInput.value : '';
  while (box.firstChild) { box.removeChild(box.firstChild); }
  if (!presetOAuth) {
    box.classList.add('hidden');
    return;
  }
  box.classList.remove('hidden');
  box.appendChild(domEl('div', null, formatOAuthInstructions(presetOAuth.instructions)));
  const row = domEl('div', 'preset-oauth-row');
  const open = domEl('button', 'ghost', t('Open Browser'));
  open.type = 'button';
  open.onclick = () => {
    if (presetOAuth && presetOAuth.url) {
      window.open(presetOAuth.url, '_blank', 'noopener,noreferrer');
    }
  };
  row.appendChild(open);
  if (presetOAuth.userCode) {
    row.appendChild(domEl('span', 'preset-oauth-code', presetOAuth.userCode));
    const copyCode = domEl('button', 'ghost', t('Copy Code'));
    copyCode.type = 'button';
    copyCode.onclick = () => copyPresetOAuth(presetOAuth.userCode);
    row.appendChild(copyCode);
  }
  const copyLink = domEl('button', 'ghost', t('Copy Link'));
  copyLink.type = 'button';
  copyLink.onclick = () => copyPresetOAuth(presetOAuth.url);
  row.appendChild(copyLink);
  const cancel = domEl('button', 'danger', t('Cancel'));
  cancel.type = 'button';
  cancel.onclick = () => cancelPresetOAuth();
  row.appendChild(cancel);
  box.appendChild(row);
  if (presetOAuth.mode === 'code') {
    const inline = domEl('div', 'preset-oauth-inline');
    const input = document.createElement('input');
    input.type = 'text';
    input.placeholder = t('Paste authorization code');
    input.value = prevCode;
    inline.appendChild(input);
    const submit = domEl('button', 'primary', t('Submit Code'));
    submit.type = 'button';
    submit.onclick = () => submitPresetOAuthCode(input.value);
    inline.appendChild(submit);
    box.appendChild(inline);
  }
  box.appendChild(domEl('div', 'preset-oauth-url', presetOAuth.url || ''));
}

function startPresetOAuth(methodId) {
  const preset = currentPreset();
  if (!preset) { return; }
  dismissPresetOAuth(false);
  const body = {
    providerId: preset.id,
    methodId: methodId,
    formAnswers: preset.formAnswers || {}
  };
  api('/api/models/connect/oauth/start', {method: 'POST', body: JSON.stringify(body)}).then((data) => {
    presetOAuth = {
      attemptId: data.attemptId,
      url: data.url || '',
      userCode: data.userCode || '',
      instructions: data.instructions || '',
      mode: data.mode || 'auto',
      failures: 0,
      timer: null
    };
    renderPresetOAuthPending();
    startPresetOAuthPolling();
  }).catch((error) => showToast(error.message, 'error'));
}

function stopPresetOAuthPolling() {
  if (presetOAuth && presetOAuth.timer) {
    clearInterval(presetOAuth.timer);
    presetOAuth.timer = null;
  }
}

function startPresetOAuthPolling() {
  if (!presetOAuth) { return; }
  stopPresetOAuthPolling();
  presetOAuth.timer = setInterval(pollPresetOAuth, 1000);
  pollPresetOAuth();
}

function pollPresetOAuth() {
  if (!presetOAuth) { return; }
  const attemptId = presetOAuth.attemptId;
  api('/api/models/connect/oauth/status?attemptId=' + encodeURIComponent(attemptId)).then((data) => {
    // 期间用户可能取消或切换了供应商：忽略过期响应。
    if (!presetOAuth || presetOAuth.attemptId !== attemptId) { return; }
    if (data.status === 'complete') {
      const preset = currentPreset();
      const targetId = preset ? preset.id : null;
      const name = preset ? (preset.name || preset.id) : t('provider');
      stopPresetOAuthPolling();
      presetOAuth = null;
      renderPresetOAuthPending();
      showToast(tf('Connected {name}', {name}), 'ok');
      refreshQuickConnectState(targetId).catch((error) => showToast(error.message, 'error'));
    } else if (data.status === 'failed') {
      stopPresetOAuthPolling();
      presetOAuth = null;
      renderPresetOAuthPending();
      showToast(data.error || t('OAuth sign-in failed'), 'error');
    }
  }).catch((err) => {
    if (!presetOAuth || presetOAuth.attemptId !== attemptId) { return; }
    presetOAuth.failures = (presetOAuth.failures || 0) + 1;
    // 404 是会话已被服务端清理；连续失败则停止轮询，避免无限请求。
    if ((err && err.status === 404) || presetOAuth.failures >= 3) {
      stopPresetOAuthPolling();
      presetOAuth = null;
      renderPresetOAuthPending();
      showToast((err && err.message) || t('Authorization session expired'), 'error');
    }
  });
}

function dismissPresetOAuth(notify) {
  if (!presetOAuth) { return; }
  stopPresetOAuthPolling();
  const attemptId = presetOAuth.attemptId;
  presetOAuth = null;
  renderPresetOAuthPending();
  api('/api/models/connect/oauth?attemptId=' + encodeURIComponent(attemptId), {method: 'DELETE'}).catch(() => {});
  if (notify) { showToast(t('Sign-in cancelled'), 'info'); }
}

function cancelPresetOAuth() {
  dismissPresetOAuth(true);
}

function submitPresetOAuthCode(value) {
  if (!presetOAuth) { return; }
  const code = String(value || '').trim();
  if (!code) {
    showToast(t('Authorization code is required'), 'error');
    return;
  }
  const body = {attemptId: presetOAuth.attemptId, code: code};
  api('/api/models/connect/oauth/complete', {method: 'POST', body: JSON.stringify(body)})
    .then(() => showToast(t('Code submitted'), 'ok'))
    .catch((error) => showToast(error.message, 'error'));
}

function copyPresetOAuth(text) {
  if (!text) { return; }
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(text)
      .then(() => showToast(t('Copied'), 'ok'))
      .catch(() => showToast(t('Copy failed'), 'error'));
  } else {
    showToast(t('Clipboard unavailable'), 'error');
  }
}

function resetPresetProvider() {
  const preset = currentPreset();
  if (!preset) { return; }
  dismissPresetOAuth(false);
  // 含 ${...} 的模板地址必须由后端按表单答案展开，不能作为覆盖值回写。
  preset.baseUrl = preset.defaultBaseUrl && preset.defaultBaseUrl.indexOf('${') < 0 ? preset.defaultBaseUrl : '';
  preset.formAnswers = {};
  preset.models = JSON.parse(JSON.stringify(preset.defaultModels || []));
  markModelsDirty();
  renderModelsView();
  showToast(t('Reset to preset defaults (save to apply)'), 'info');
}

function disconnectPresetProvider() {
  const preset = currentPreset();
  if (!preset || !preset.connected) { return; }
  dismissPresetOAuth(false);
  api('/api/models/connect/disconnect', {
    method: 'POST',
    body: JSON.stringify({providerId: preset.id})
  }).then(() => {
    showToast(tf('Disconnected {name}', {name: preset.name || preset.id}), 'ok');
    return refreshQuickConnectState(preset.id);
  }).catch((error) => showToast(error.message, 'error'));
}

function cancelPresetProvider() {
  const preset = currentPreset();
  if (!preset) { return; }
  dismissPresetOAuth(false);
  const base = presetBaseline(preset.id);
  if (base) {
    const index = presetList().indexOf(preset);
    if (index >= 0) { modelsDraft.quickConnect[index] = JSON.parse(JSON.stringify(base)); }
  }
  selectedPresetId = null;
  markModelsDirty();
  renderModelsView();
}

function buildPresetModels(preset) {
  const seen = new Set();
  const models = [];
  for (const model of preset.models) {
    const id = (model.id || '').trim();
    if (!id) { continue; }
    if (seen.has(id)) { throw new Error(tf('Duplicate model ID {model} on preset {preset}', {model: id, preset: preset.id})); }
    seen.add(id);
    const variants = buildVariants(model);
    const variant = model.variant || null;
    if (variant && !Object.prototype.hasOwnProperty.call(variants, variant)) {
      throw new Error(tf('Default thinking variant {variant} is missing on model {model}', {variant, model: id}));
    }
    models.push({
      id: id,
      name: (model.name || '').trim() || id,
      transport: model.transport || null,
      limit: limitOf(model, id),
      pricing: serializePricing(model.pricing, id),
      variant: variant,
      variants: variants,
      modalities: modalitiesOf(model)
    });
  }
  return models;
}

// 顶部 Save：只提交有改动的快捷连接项；保存后由 loadModels 重新对齐基线。
async function savePresetDrafts() {
  if (!modelsDraft) { return; }
  const dirty = presetList().filter((preset) => isPresetDirty(preset));
  if (dirty.length === 0) { return; }
  const providers = dirty.map((preset) => {
    const apiKey = (preset.apiKey || '').trim();
    return {
      id: preset.id,
      // 首次填写 Key 的预设必须启用，即便页面上的 Enabled 还没勾选。
      enabled: !preset.connected && apiKey ? true : !!preset.enabled,
      apiKey: preset.apiKey || '',
      formAnswers: preset.formAnswers || {},
      baseUrl: (preset.baseUrl || '').trim(),
      models: buildPresetModels(preset)
    };
  });
  await api('/api/models/connect', {method: 'PUT', body: JSON.stringify({providers: providers})});
  await refreshQuickConnectState(dirty.map((preset) => preset.id));
}

// Model 页下拉：已启用的 Custom 供应商 + 已连接且启用的快捷连接供应商。
function defaultModelOptions() {
  const options = [];
  for (const provider of (modelsDraft && modelsDraft.providers) || []) {
    if (!provider.enabled) { continue; }
    for (const model of provider.models) {
      options.push({
        value: provider.id + '\u0000' + model.id,
        label: (provider.name || provider.id) + ' / ' + (model.name || model.id)
      });
    }
  }
  for (const preset of presetList()) {
    if (!preset.connected || !preset.enabled) { continue; }
    for (const model of preset.models) {
      options.push({
        value: preset.id + '\u0000' + model.id,
        label: (preset.name || preset.id) + ' / ' + (model.name || model.id) + ' ' + t('(Quick Connect)')
      });
    }
  }
  return options;
}

function resolveDraftSelection(selection) {
  if (!selection) { return null; }
  const provider = (modelsDraft.providers || []).find((item) => item.enabled && item.id === selection.provider)
    || presetList().find((item) => item.connected && item.enabled && item.id === selection.provider);
  if (!provider) { return null; }
  const model = provider.models.find((item) => (item.id || '').trim() === selection.model);
  if (!model) { return null; }
  return {
    provider: provider.id,
    model: model.id.trim(),
    variant: resolveSelectionVariant(selection, model)
  };
}

function initProviderFields() {
  // 小眼睛：在 password / text 之间切换，只影响本次显示，不改动草稿值。
  const reveal = document.getElementById('prov-key-reveal');
  const keyInput = document.getElementById('prov-api-key');
  reveal.addEventListener('click', () => {
    const show = keyInput.type === 'password';
    keyInput.type = show ? 'text' : 'password';
    reveal.classList.toggle('revealed', show);
    reveal.setAttribute('aria-pressed', show ? 'true' : 'false');
    reveal.setAttribute('aria-label', t(show ? 'Hide API key' : 'Show API key'));
    keyInput.focus();
  });
  document.getElementById('prov-name').addEventListener('input', (event) => {
    const provider = currentProvider();
    if (provider) { provider.name = event.target.value; markModelsDirty(); }
  });
  document.getElementById('prov-base-url').addEventListener('input', (event) => {
    const provider = currentProvider();
    if (provider) { provider.baseUrl = event.target.value; markModelsDirty(); }
  });
  document.getElementById('prov-api-key').addEventListener('input', (event) => {
    const provider = currentProvider();
    if (provider) { provider.apiKey = event.target.value; markModelsDirty(); }
    // Quick Connect 首次填入 Key 即视为连接：自动勾选 Enabled。
    if (activeProviderTab !== 'quick') { return; }
    const preset = currentPreset();
    if (!preset || preset.connected) { return; }
    if (!String(event.target.value || '').trim()) { return; }
    preset.enabled = true;
    const enabled = document.getElementById('prov-enabled');
    if (enabled) { enabled.checked = true; }
    markModelsDirty();
    renderProviders();
    renderDefaultModel();
  });
  document.getElementById('prov-enabled').addEventListener('change', (event) => {
    const provider = currentProvider();
    if (!provider) { return; }
    provider.enabled = event.target.checked;
    // 关掉默认模型或标题模型所属 provider 时清空对应选择，避免后端校验 422。
    if (!provider.enabled && modelsDraft.defaultModel && modelsDraft.defaultModel.provider === provider.id) {
      modelsDraft.defaultModel = null;
      showToast(t('Default model cleared (its provider was turned off)'), 'info');
    }
    if (!provider.enabled && modelsDraft.titleSummary && modelsDraft.titleSummary.provider === provider.id) {
      modelsDraft.titleSummary = null;
      showToast(t('Title model cleared (its provider was turned off)'), 'info');
    }
    if (!provider.enabled && modelsDraft.recapSummary && modelsDraft.recapSummary.provider === provider.id) {
      modelsDraft.recapSummary = null;
      showToast(t('Recap model cleared (its provider was turned off)'), 'info');
    }
    markModelsDirty();
    renderProviders();
    renderDefaultModel();
  });
}

function initPresetView() {
  const search = document.getElementById('provider-search');
  if (search) {
    search.addEventListener('input', () => onProviderSearchInput(search.value));
  }
  initProviderFields();
  switchProviderTab('quick');
}

initPresetView();

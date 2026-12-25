// ===== Subagents 视图：并发上限、内置角色覆写/重置与自定义角色 CRUD =====

if (typeof t !== 'function') { globalThis.t = (s) => (s == null ? '' : String(s)); }
if (typeof tf !== 'function') { globalThis.tf = (s, v) => Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(v[k] == null ? '' : String(v[k])), t(s)); }
if (typeof onWebLangChange !== 'function') { globalThis.onWebLangChange = () => () => {}; }

let subagentsState = null;
let subagentsSelectedName = null;
let subagentsNew = false;
let subagentsLoadError = '';
let subagentBaseRoleSelect = null;
let subagentModelSelect = null;
let subagentEffortSelect = null;
let subagentDelegationModeSelect = null;

let subagentsBaselineMaxConcurrent = 4;
let subagentsBaselineMaxDepth = 2;
let subagentsBaselineDefaultMaxTokens = null;
let subagentsBaselineDelegationMode = 'auto';
let subagentsGeneralInputsWired = false;
const subagentBaselines = new Map();
const subagentDrafts = new Map();
let subagentNewDraft = null;

const NEW_SUBAGENT_ROLE_DEFAULT = {
  name: '',
  isBuiltin: false,
  baseRole: 'explorer',
  description: '',
  systemPrompt: '',
  modelKey: '',
  variant: '',
  nicknames: '',
  lockModel: false,
  allowWebSearch: true,
  allowMcp: true,
  allowSkills: true
};

function modelKeyOf(modelObj) {
  if (!modelObj || !modelObj.provider || !modelObj.model) { return ''; }
  return modelObj.provider + '::' + modelObj.model;
}

function parseModelKey(key, variant) {
  if (!key || !key.includes('::')) { return null; }
  const parts = key.split('::');
  const provider = (parts[0] || '').trim();
  const model = parts.slice(1).join('::').trim();
  if (!provider || !model) { return null; }
  const out = {provider: provider, model: model};
  const v = (variant || '').trim();
  if (v) { out.variant = v; }
  return out;
}

function parseNicknamesInput(text) {
  return (text || '')
    .split(',')
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

function builtinRecordFromState(name, overrideObj, defaultsObj) {
  const ov = overrideObj || {};
  const def = defaultsObj || {};
  const m = ov.model || null;
  return {
    name: name,
    isBuiltin: true,
    baseRole: name,
    description: (ov.description && ov.description.trim()) ? ov.description.trim() : (def.description || ''),
    systemPrompt: (ov.systemPrompt && ov.systemPrompt.trim()) ? ov.systemPrompt.trim() : (def.systemPrompt || ''),
    modelKey: modelKeyOf(m),
    variant: (m && m.variant) ? m.variant : '',
    nicknames: Array.isArray(ov.nicknameCandidates) ? ov.nicknameCandidates.join(', ') : '',
    lockModel: !!ov.lockModel,
    allowWebSearch: ov.allowWebSearch === undefined ? true : !!ov.allowWebSearch,
    allowMcp: ov.allowMcp === undefined ? true : !!ov.allowMcp,
    allowSkills: ov.allowSkills === undefined ? true : !!ov.allowSkills
  };
}

function customRecordFromState(roleObj) {
  const m = roleObj.model || null;
  return {
    name: roleObj.name || '',
    isBuiltin: false,
    baseRole: roleObj.baseRole || 'explorer',
    description: roleObj.description || '',
    systemPrompt: roleObj.systemPrompt || '',
    modelKey: modelKeyOf(m),
    variant: (m && m.variant) ? m.variant : '',
    nicknames: Array.isArray(roleObj.nicknameCandidates) ? roleObj.nicknameCandidates.join(', ') : '',
    lockModel: !!roleObj.lockModel,
    allowWebSearch: roleObj.allowWebSearch === undefined ? true : !!roleObj.allowWebSearch,
    allowMcp: roleObj.allowMcp === undefined ? true : !!roleObj.allowMcp,
    allowSkills: roleObj.allowSkills === undefined ? true : !!roleObj.allowSkills
  };
}

function normalizeSubagentDraft(rec) {
  return {
    name: (rec.name || '').trim(),
    isBuiltin: !!rec.isBuiltin,
    baseRole: rec.baseRole || 'explorer',
    description: (rec.description || '').trim(),
    systemPrompt: (rec.systemPrompt || '').trim(),
    modelKey: rec.modelKey || '',
    variant: rec.variant || '',
    nicknames: parseNicknamesInput(rec.nicknames).join(', '),
    lockModel: !!rec.lockModel,
    allowWebSearch: rec.allowWebSearch === undefined ? true : !!rec.allowWebSearch,
    allowMcp: rec.allowMcp === undefined ? true : !!rec.allowMcp,
    allowSkills: rec.allowSkills === undefined ? true : !!rec.allowSkills
  };
}

function isSubagentRoleDirty(name) {
  const base = subagentBaselines.get(name);
  const draft = subagentDrafts.get(name);
  if (!base || !draft) { return false; }
  return JSON.stringify(normalizeSubagentDraft(base)) !== JSON.stringify(normalizeSubagentDraft(draft));
}

function isSubagentNewDirty() {
  if (!subagentNewDraft) { return false; }
  return JSON.stringify(normalizeSubagentDraft(subagentNewDraft)) !== JSON.stringify(normalizeSubagentDraft(NEW_SUBAGENT_ROLE_DEFAULT));
}

function currentMaxConcurrentValue() {
  const el = document.getElementById('subagents-max-concurrent');
  return el ? Number(el.value) : subagentsBaselineMaxConcurrent;
}

function currentMaxDepthValue() {
  const el = document.getElementById('subagents-max-depth');
  return el ? Number(el.value) : subagentsBaselineMaxDepth;
}

function currentDefaultMaxTokensValue() {
  const el = document.getElementById('subagents-default-max-tokens');
  if (!el) { return subagentsBaselineDefaultMaxTokens; }
  const raw = (el.value || '').trim();
  return raw === '' ? null : Number(raw);
}

function currentDelegationModeValue() {
  return subagentDelegationModeSelect
    ? (subagentDelegationModeSelect.value() || 'auto')
    : subagentsBaselineDelegationMode;
}

function validateSubagentsGeneral(maxConcurrent, maxDepth, defaultMaxTokens) {
  if (!Number.isInteger(maxConcurrent) || maxConcurrent < 1 || maxConcurrent > 12) {
    return t('Max concurrent subagents must be an integer between 1 and 12');
  }
  if (!Number.isInteger(maxDepth) || maxDepth < 1 || maxDepth > 3) {
    return t('Max delegation depth must be an integer between 1 and 3');
  }
  if (defaultMaxTokens !== null && (!Number.isInteger(defaultMaxTokens) || defaultMaxTokens < 1000)) {
    return t('Default token budget must be empty or an integer of at least 1000');
  }
  return null;
}

function subagentDelegationOptions() {
  return [
    {value: 'auto', label: t('Auto (proactive on high effort)')},
    {value: 'proactive', label: t('Proactive (parallelize eagerly)')},
    {value: 'explicit', label: t('Explicit (only when requested)')}
  ];
}

function subagentBaseRoleOptions() {
  return [
    {value: 'explorer', label: t('explorer (read-only)')},
    {value: 'executor', label: t('executor (read & write)')},
    {value: 'monitor', label: t('monitor (command & process watcher)')},
    {value: 'reviewer', label: t('reviewer (read-only code review + parallel explorers)')}
  ];
}

function ensureSubagentsGeneralInputs() {
  if (subagentsGeneralInputsWired) { return; }
  subagentsGeneralInputsWired = true;
  for (const id of ['subagents-max-concurrent', 'subagents-max-depth', 'subagents-default-max-tokens']) {
    const el = document.getElementById(id);
    if (!el) { continue; }
    el.addEventListener('input', () => { refreshActionBars(); });
    el.addEventListener('change', () => { refreshActionBars(); });
  }
  for (const id of ['subagent-lock-model', 'subagent-allow-web-search', 'subagent-allow-mcp', 'subagent-allow-skills']) {
    const el = document.getElementById(id);
    if (!el) { continue; }
    el.addEventListener('change', () => { refreshActionBars(); });
  }
  if (!subagentDelegationModeSelect) {
    const host = document.getElementById('subagents-delegation-mode');
    if (host) {
      subagentDelegationModeSelect = createSelect(host, {
        ariaLabel: t('Delegation mode'),
        options: subagentDelegationOptions(),
        value: subagentsBaselineDelegationMode,
        onChange: () => { refreshActionBars(); }
      });
    }
  }
}

function subagentsDirty() {
  syncSubagentEditorToDraft();
  if (subagentsState === null) { return false; }
  if (currentMaxConcurrentValue() !== subagentsBaselineMaxConcurrent) { return true; }
  if (currentMaxDepthValue() !== subagentsBaselineMaxDepth) { return true; }
  if (currentDefaultMaxTokensValue() !== subagentsBaselineDefaultMaxTokens) { return true; }
  if (currentDelegationModeValue() !== subagentsBaselineDelegationMode) { return true; }
  for (const name of subagentDrafts.keys()) {
    if (isSubagentRoleDirty(name)) { return true; }
  }
  return isSubagentNewDirty();
}

function ensureSubagentSelects() {
  if (!subagentBaseRoleSelect) {
    subagentBaseRoleSelect = createSelect(document.getElementById('subagent-base-role-host'), {
      ariaLabel: t('Base permission'),
      options: subagentBaseRoleOptions(),
      value: 'explorer',
      onChange: () => { refreshActionBars(); }
    });
  }
  if (!subagentModelSelect) {
    subagentModelSelect = createSelect(document.getElementById('subagent-model-host'), {
      ariaLabel: t('Default model'),
      options: [{value: '', label: t('Inherit parent model')}],
      value: '',
      searchable: true,
      searchPlaceholder: t('Filter models…'),
      emptyText: t('No matching models'),
      onChange: (newKey) => {
        rebuildEffortOptions(newKey, '');
        refreshActionBars();
      }
    });
  }
  if (!subagentEffortSelect) {
    subagentEffortSelect = createSelect(document.getElementById('subagent-effort-host'), {
      ariaLabel: t('Default reasoning effort'),
      options: [{value: '', label: t('Inherit / model default')}],
      value: '',
      onChange: () => { refreshActionBars(); }
    });
  }
}

function rebuildModelOptions(selectedKey, selectedVariant) {
  ensureSubagentSelects();
  const opts = [{value: '', label: t('Inherit parent model')}];
  const models = (subagentsState && Array.isArray(subagentsState.models)) ? subagentsState.models : [];
  for (const m of models) {
    const k = m.provider + '::' + m.model;
    const label = m.label || (m.provider + ' / ' + m.model);
    opts.push({
      value: k,
      label: label,
      searchTerms: [m.label, m.model, m.provider, m.provider + ' / ' + m.model]
    });
  }
  if (selectedKey && !opts.some((o) => o.value === selectedKey)) {
    opts.push({value: selectedKey, label: selectedKey.replace('::', ' / ')});
  }
  subagentModelSelect.setOptions(opts);
  subagentModelSelect.setValue(selectedKey || '');
  rebuildEffortOptions(selectedKey || '', selectedVariant || '');
}

function rebuildEffortOptions(modelKey, selectedVariant) {
  ensureSubagentSelects();
  const opts = [{value: '', label: t('Inherit / model default')}];
  const models = (subagentsState && Array.isArray(subagentsState.models)) ? subagentsState.models : [];
  const matched = models.find((m) => (m.provider + '::' + m.model) === modelKey);
  const variants = (matched && Array.isArray(matched.variants)) ? matched.variants : [];
  for (const v of variants) {
    opts.push({value: v, label: v});
  }
  if (selectedVariant && !opts.some((o) => o.value === selectedVariant)) {
    opts.push({value: selectedVariant, label: selectedVariant});
  }
  subagentEffortSelect.setOptions(opts);
  subagentEffortSelect.setValue(selectedVariant || '');
  subagentEffortSelect.setDisabled(opts.length <= 1);
}

function readSubagentEditorValues() {
  ensureSubagentSelects();
  return {
    name: document.getElementById('subagent-name').value.trim(),
    baseRole: subagentBaseRoleSelect.value() || 'explorer',
    modelKey: subagentModelSelect.value() || '',
    variant: subagentEffortSelect.value() || '',
    nicknames: document.getElementById('subagent-nicknames').value,
    description: document.getElementById('subagent-description').value,
    systemPrompt: document.getElementById('subagent-prompt').value,
    lockModel: document.getElementById('subagent-lock-model').checked,
    allowWebSearch: document.getElementById('subagent-allow-web-search').checked,
    allowMcp: document.getElementById('subagent-allow-mcp').checked,
    allowSkills: document.getElementById('subagent-allow-skills').checked
  };
}

function syncSubagentEditorToDraft() {
  const editor = document.getElementById('subagent-editor');
  if (!editor || editor.classList.contains('hidden')) { return; }
  const values = readSubagentEditorValues();
  if (subagentsNew) {
    subagentNewDraft = Object.assign({}, NEW_SUBAGENT_ROLE_DEFAULT, values, {isBuiltin: false});
    return;
  }
  if (!subagentsSelectedName) { return; }
  const base = subagentBaselines.get(subagentsSelectedName);
  if (!base) { return; }
  const updated = Object.assign({}, base, values, {
    name: base.isBuiltin ? base.name : values.name,
    baseRole: base.isBuiltin ? base.baseRole : values.baseRole,
    isBuiltin: base.isBuiltin
  });
  subagentDrafts.set(subagentsSelectedName, updated);
  if (!isSubagentRoleDirty(subagentsSelectedName)) {
    subagentDrafts.delete(subagentsSelectedName);
  }
}

async function loadSubagents(showReloadToast) {
  const statusEl = document.getElementById('subagents-status');
  subagentsLoadError = '';
  if (statusEl) { statusEl.textContent = t('Loading…'); }
  try {
    const data = await api('/api/subagents');
    subagentsState = data;
    subagentsLoadError = '';
    ensureSubagentsGeneralInputs();
    subagentsBaselineMaxConcurrent = Number(data.maxConcurrent || 4);
    subagentsBaselineMaxDepth = Number(data.maxDepth || 2);
    subagentsBaselineDefaultMaxTokens = (data.defaultMaxTokens === null || data.defaultMaxTokens === undefined)
      ? null
      : Number(data.defaultMaxTokens);
    subagentsBaselineDelegationMode = data.delegationMode || 'auto';
    const maxInput = document.getElementById('subagents-max-concurrent');
    if (maxInput) { maxInput.value = String(subagentsBaselineMaxConcurrent); }
    const depthInput = document.getElementById('subagents-max-depth');
    if (depthInput) { depthInput.value = String(subagentsBaselineMaxDepth); }
    const tokensInput = document.getElementById('subagents-default-max-tokens');
    if (tokensInput) {
      tokensInput.value = subagentsBaselineDefaultMaxTokens === null ? '' : String(subagentsBaselineDefaultMaxTokens);
    }
    if (subagentDelegationModeSelect) {
      subagentDelegationModeSelect.setValue(subagentsBaselineDelegationMode);
    }

    const previousName = subagentsSelectedName;
    subagentBaselines.clear();
    subagentDrafts.clear();
    subagentNewDraft = null;

    const builtins = data.builtins || {};
    const defaults = data.defaults || {};
    subagentBaselines.set('explorer', builtinRecordFromState('explorer', builtins.explorer, defaults.explorer));
    subagentBaselines.set('executor', builtinRecordFromState('executor', builtins.executor, defaults.executor));
    subagentBaselines.set('monitor', builtinRecordFromState('monitor', builtins.monitor, defaults.monitor));
    subagentBaselines.set('reviewer', builtinRecordFromState('reviewer', builtins.reviewer, defaults.reviewer));

    for (const r of (data.roles || [])) {
      const rec = customRecordFromState(r);
      subagentBaselines.set(rec.name, rec);
    }

    const totalCustom = (data.roles || []).length;
    if (statusEl) { statusEl.textContent = tf('3 built-in + {n} custom role(s)', {n: totalCustom}); }

    const keepName = (previousName && subagentBaselines.has(previousName)) ? previousName : 'explorer';
    subagentsNew = false;
    subagentsSelectedName = null;
    selectSubagentRole(keepName, {skipSync: true});
    renderSubagentList();
    if (showReloadToast) { showToast(t('Subagents reloaded'), 'info'); }
  } catch (error) {
    subagentsLoadError = error.message;
    if (statusEl) { statusEl.textContent = tf('Failed: {msg}', {msg: error.message}); }
    showToast(error.message, 'error');
  }
}

function renderSubagentList() {
  const list = document.getElementById('subagent-role-list');
  clearSegmentList(list);
  for (const [name, base] of subagentBaselines.entries()) {
    const row = domEl('button', 'nav-item' + (!subagentsNew && subagentsSelectedName === name ? ' selected' : ''));
    row.type = 'button';
    row.dataset.name = name;
    row.classList.toggle('dirty', isSubagentRoleDirty(name));
    const title = domEl('span', 'nav-name', name);
    const tag = domEl('span', 'tag', (base.isBuiltin ? t('built-in') : t('custom')) + ' · ' + base.baseRole);
    row.appendChild(title);
    row.appendChild(tag);
    row.onclick = () => selectSubagentRole(name);
    list.appendChild(row);
  }
  const newRow = document.getElementById('new-subagent-role-row');
  if (newRow) {
    newRow.classList.toggle('selected', subagentsNew);
    newRow.classList.toggle('dirty', isSubagentNewDirty());
  }
  refreshActionBars();
}

function updateSubagentDirtyDots() {
  syncSubagentEditorToDraft();
  const list = document.getElementById('subagent-role-list');
  if (list) {
    list.querySelectorAll('.nav-item').forEach((row) => {
      const name = row.dataset.name;
      if (name) { row.classList.toggle('dirty', isSubagentRoleDirty(name)); }
    });
  }
  const newRow = document.getElementById('new-subagent-role-row');
  if (newRow) {
    newRow.classList.toggle('selected', subagentsNew);
    newRow.classList.toggle('dirty', isSubagentNewDirty());
  }
}

function selectSubagentRole(name, opts) {
  if (!(opts && opts.skipSync)) {
    syncSubagentEditorToDraft();
  }
  const base = subagentBaselines.get(name);
  if (!base) { return; }
  subagentsNew = false;
  subagentsSelectedName = name;
  const active = subagentDrafts.get(name) || base;
  showSubagentEditor(active);
  renderSubagentList();
}

function newSubagentRole() {
  syncSubagentEditorToDraft();
  subagentsNew = true;
  subagentsSelectedName = null;
  if (!subagentNewDraft) {
    subagentNewDraft = Object.assign({}, NEW_SUBAGENT_ROLE_DEFAULT);
  }
  showSubagentEditor(subagentNewDraft);
  renderSubagentList();
}

function showSubagentEditor(rec) {
  ensureSubagentSelects();
  document.getElementById('subagent-empty').classList.add('hidden');
  document.getElementById('subagent-editor').classList.remove('hidden');
  document.getElementById('subagent-legend').textContent = subagentsNew
    ? t('New custom role')
    : (rec.isBuiltin ? tf('Built-in role: {name}', {name: rec.name}) : tf('Custom role: {name}', {name: rec.name}));

  const nameInput = document.getElementById('subagent-name');
  nameInput.value = rec.name || '';
  nameInput.readOnly = !!rec.isBuiltin;

  subagentBaseRoleSelect.setValue(rec.baseRole || 'explorer');
  subagentBaseRoleSelect.setDisabled(!!rec.isBuiltin);

  rebuildModelOptions(rec.modelKey || '', rec.variant || '');

  document.getElementById('subagent-nicknames').value = rec.nicknames || '';
  document.getElementById('subagent-description').value = rec.description || '';
  document.getElementById('subagent-prompt').value = rec.systemPrompt || '';
  document.getElementById('subagent-lock-model').checked = !!rec.lockModel;
  document.getElementById('subagent-allow-web-search').checked = rec.allowWebSearch !== false;
  document.getElementById('subagent-allow-mcp').checked = rec.allowMcp !== false;
  document.getElementById('subagent-allow-skills').checked = rec.allowSkills !== false;

  document.getElementById('subagent-reset-default').classList.toggle('hidden', !rec.isBuiltin);
  document.getElementById('subagent-delete-role').classList.toggle('hidden', !!rec.isBuiltin || subagentsNew);
}

function hideSubagentEditor() {
  if (subagentsNew) {
    subagentNewDraft = null;
    subagentsNew = false;
  } else if (subagentsSelectedName) {
    subagentDrafts.delete(subagentsSelectedName);
  }
  document.getElementById('subagent-editor').classList.add('hidden');
  document.getElementById('subagent-empty').classList.remove('hidden');
  subagentsSelectedName = null;
  renderSubagentList();
}

async function resetBuiltinRoleToDefault() {
  if (!subagentsSelectedName || (subagentsSelectedName !== 'explorer' && subagentsSelectedName !== 'executor' && subagentsSelectedName !== 'monitor' && subagentsSelectedName !== 'reviewer')) {
    return;
  }
  try {
    await api('/api/subagents/builtins/' + encodeURIComponent(subagentsSelectedName), {method: 'DELETE'});
    showToast(tf('Reset {name} to built-in defaults', {name: subagentsSelectedName}), 'ok');
    hideSubagentEditor();
    await loadSubagents(false);
  } catch (error) {
    showToast(error.message, 'error');
  }
}

async function deleteSubagentRole() {
  if (subagentsNew || !subagentsSelectedName) {
    hideSubagentEditor();
    return;
  }
  const base = subagentBaselines.get(subagentsSelectedName);
  if (!base || base.isBuiltin) { return; }
  try {
    await api('/api/subagents/roles/' + encodeURIComponent(subagentsSelectedName), {method: 'DELETE'});
    showToast(tf('Deleted custom role "{name}"', {name: subagentsSelectedName}), 'ok');
    hideSubagentEditor();
    await loadSubagents(false);
  } catch (error) {
    showToast(error.message, 'error');
  }
}

function resetSubagents() {
  const maxInput = document.getElementById('subagents-max-concurrent');
  if (maxInput) { maxInput.value = String(subagentsBaselineMaxConcurrent); }
  const depthInput = document.getElementById('subagents-max-depth');
  if (depthInput) { depthInput.value = String(subagentsBaselineMaxDepth); }
  const tokensInput = document.getElementById('subagents-default-max-tokens');
  if (tokensInput) {
    tokensInput.value = subagentsBaselineDefaultMaxTokens === null ? '' : String(subagentsBaselineDefaultMaxTokens);
  }
  if (subagentDelegationModeSelect) {
    subagentDelegationModeSelect.setValue(subagentsBaselineDelegationMode);
  }
  const keepName = (!subagentsNew && subagentsSelectedName && subagentBaselines.has(subagentsSelectedName))
    ? subagentsSelectedName
    : 'explorer';
  subagentDrafts.clear();
  subagentNewDraft = null;
  subagentsNew = false;
  selectSubagentRole(keepName, {skipSync: true});
  renderSubagentList();
}

function recordToBuiltinOverride(rec, defaultsObj) {
  const def = defaultsObj || {};
  const desc = (rec.description || '').trim();
  const prompt = (rec.systemPrompt || '').trim();
  return {
    description: (desc && desc !== (def.description || '').trim()) ? desc : null,
    systemPrompt: (prompt && prompt !== (def.systemPrompt || '').trim()) ? prompt : null,
    model: parseModelKey(rec.modelKey, rec.variant),
    lockModel: !!rec.lockModel,
    allowWebSearch: rec.allowWebSearch !== false,
    allowMcp: rec.allowMcp !== false,
    allowSkills: rec.allowSkills !== false,
    nicknameCandidates: parseNicknamesInput(rec.nicknames)
  };
}

function recordToCustomRole(rec) {
  return {
    name: (rec.name || '').trim(),
    baseRole: rec.baseRole || 'explorer',
    description: (rec.description || '').trim(),
    systemPrompt: (rec.systemPrompt || '').trim(),
    model: parseModelKey(rec.modelKey, rec.variant),
    lockModel: !!rec.lockModel,
    allowWebSearch: rec.allowWebSearch !== false,
    allowMcp: rec.allowMcp !== false,
    allowSkills: rec.allowSkills !== false,
    nicknameCandidates: parseNicknamesInput(rec.nicknames)
  };
}

async function saveSubagents() {
  syncSubagentEditorToDraft();
  if (!subagentsDirty()) { return; }

  const maxConcurrent = currentMaxConcurrentValue();
  const maxDepth = currentMaxDepthValue();
  const defaultMaxTokens = currentDefaultMaxTokensValue();
  const validationError = validateSubagentsGeneral(maxConcurrent, maxDepth, defaultMaxTokens);
  if (validationError) {
    showToast(validationError, 'error');
    throw new Error(validationError);
  }

  const defaults = (subagentsState && subagentsState.defaults) || {};
  const explorerRec = subagentDrafts.get('explorer') || subagentBaselines.get('explorer');
  const executorRec = subagentDrafts.get('executor') || subagentBaselines.get('executor');
  const monitorRec = subagentDrafts.get('monitor') || subagentBaselines.get('monitor');
  const reviewerRec = subagentDrafts.get('reviewer') || subagentBaselines.get('reviewer');

  const roles = [];
  for (const [name, base] of subagentBaselines.entries()) {
    if (base.isBuiltin) { continue; }
    const effective = subagentDrafts.get(name) || base;
    roles.push(recordToCustomRole(effective));
  }
  let createdRoleName = null;
  if (isSubagentNewDirty()) {
    const newRole = recordToCustomRole(subagentNewDraft);
    roles.push(newRole);
    createdRoleName = newRole.name;
  }

  const payload = {
    maxConcurrent: maxConcurrent,
    maxDepth: maxDepth,
    defaultMaxTokens: defaultMaxTokens,
    delegationMode: currentDelegationModeValue(),
    builtins: {
      explorer: recordToBuiltinOverride(explorerRec, defaults.explorer),
      executor: recordToBuiltinOverride(executorRec, defaults.executor),
      monitor: recordToBuiltinOverride(monitorRec, defaults.monitor),
      reviewer: recordToBuiltinOverride(reviewerRec, defaults.reviewer)
    },
    roles: roles
  };

  try {
    await api('/api/subagents', {
      method: 'PUT',
      body: JSON.stringify(payload)
    });
    if (createdRoleName) {
      subagentsNew = false;
      subagentNewDraft = null;
      subagentsSelectedName = createdRoleName;
    }
    showToast(t('Subagent settings saved'), 'ok');
    await loadSubagents(false);
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}

onWebLangChange(() => {
  const statusEl = document.getElementById('subagents-status');
  if (!subagentsState) {
    if (statusEl) {
      statusEl.textContent = subagentsLoadError ? tf('Failed: {msg}', {msg: subagentsLoadError}) : t('Loading…');
    }
    return;
  }
  syncSubagentEditorToDraft();
  if (statusEl) {
    statusEl.textContent = subagentsLoadError
      ? tf('Failed: {msg}', {msg: subagentsLoadError})
      : tf('3 built-in + {n} custom role(s)', {n: (subagentsState.roles || []).length});
  }
  if (subagentDelegationModeSelect) {
    subagentDelegationModeSelect.setOptions(subagentDelegationOptions(), subagentDelegationModeSelect.value());
    subagentDelegationModeSelect.setAriaLabel(t('Delegation mode'));
  }
  if (subagentBaseRoleSelect) {
    subagentBaseRoleSelect.setOptions(subagentBaseRoleOptions(), subagentBaseRoleSelect.value());
    subagentBaseRoleSelect.setAriaLabel(t('Base permission'));
  }
  if (subagentModelSelect) {
    subagentModelSelect.setAriaLabel(t('Default model'));
    subagentModelSelect.setSearchPlaceholder(t('Filter models…'));
    subagentModelSelect.setEmptyText(t('No matching models'));
  }
  if (subagentEffortSelect) { subagentEffortSelect.setAriaLabel(t('Default reasoning effort')); }
  renderSubagentList();
  const editor = document.getElementById('subagent-editor');
  if (editor && !editor.classList.contains('hidden')) {
    const rec = subagentsNew
      ? (subagentNewDraft || Object.assign({}, NEW_SUBAGENT_ROLE_DEFAULT))
      : (subagentDrafts.get(subagentsSelectedName) || subagentBaselines.get(subagentsSelectedName));
    if (rec) { showSubagentEditor(rec); }
  } else if (subagentModelSelect) {
    rebuildModelOptions(subagentModelSelect.value(), subagentEffortSelect ? subagentEffortSelect.value() : '');
  }
});

actionBars.subagents = createActionBar('actions-subagents', {
  isDirty: subagentsDirty,
  save: saveSubagents,
  reset: resetSubagents
});

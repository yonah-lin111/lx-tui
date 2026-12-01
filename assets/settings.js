let state = null;
let selected = null;
let draft = false;
function api(path, options) {
  const url = path + (path.includes('?') ? '&' : '?') + 'token=' + encodeURIComponent(token);
  return fetch(url, Object.assign({headers: {'Content-Type': 'application/json'}}, options || {})).then(async (response) => {
    const text = await response.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch (error) { data = null; }
    if (!response.ok) {
      const message = data && data.error ? data.error : ('HTTP ' + response.status);
      const failure = new Error(message);
      failure.status = response.status;
      throw failure;
    }
    return data;
  });
}

// ===== 侧栏分组：Right Panel 下的 Prompt / Todo 子 tab =====
// 子 tab 折叠时把 active 挂回分组头，避免 .seg-pill 停在被隐藏的按钮上。
const SIDE_GROUPS = {
  'ai-web': {tabs: ['deepseek', 'gemini', 'grok']},
  'right-panel': {tabs: ['prompt', 'todo']}
};

function sideGroupElements(name) {
  return {
    toggle: document.getElementById('tab-group-' + name),
    children: document.getElementById('side-group-' + name + '-children')
  };
}

function sideGroupExpanded(name) {
  const {toggle} = sideGroupElements(name);
  return !!toggle && toggle.getAttribute('aria-expanded') === 'true';
}

function syncSideGroupState(name) {
  const {toggle, children} = sideGroupElements(name);
  const group = SIDE_GROUPS[name];
  if (!toggle || !children || !group) { return; }
  const expanded = toggle.getAttribute('aria-expanded') === 'true';
  // 折叠前先移除隐藏容器内的焦点，避免键盘焦点滞留在 [hidden] 子树内。
  if (!expanded && document.activeElement && children.contains(document.activeElement)) {
    document.activeElement.blur();
  }
  children.hidden = !expanded;
  const activeChild = group.tabs.some((key) => {
    const tab = document.getElementById('tab-' + key);
    return !!tab && tab.classList.contains('active');
  });
  toggle.classList.toggle('active', !expanded && activeChild);
  toggle.classList.toggle('dirty', !expanded && group.tabs.some(
    (key) => actionBars[key] && actionBars[key].isDirty()
  ));
  if (typeof syncSegmentPills === 'function') { syncSegmentPills(false); }
}

function setSideGroupExpanded(name, expanded) {
  const {toggle} = sideGroupElements(name);
  if (!toggle) { return; }
  toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
  syncSideGroupState(name);
}

function toggleSideGroup(name) {
  setSideGroupExpanded(name, !sideGroupExpanded(name));
}

function showTab(name) {
  // 旧书签 ?tab=commands 仍可直达 Prompt。
  if (name === 'commands') { name = 'prompt'; }
  if (!TAB_KEYS.includes(name)) { return; }
  resetWebSearchReveals();
  if (typeof resetOpenClawTokenReveal === 'function') { resetOpenClawTokenReveal(); }
  if (typeof resetRemotePasswordReveal === 'function') { resetRemotePasswordReveal(); }
  for (const key of TAB_KEYS) {
    const active = key === name;
    document.getElementById('tab-' + key).classList.toggle('active', active);
    document.getElementById('view-' + key).classList.toggle('hidden', !active);
  }
  for (const [groupName, group] of Object.entries(SIDE_GROUPS)) {
    // 程序化跳转（如保存失败）也必须展开分组，让激活的子 tab 可见。
    if (group.tabs.includes(name)) {
      setSideGroupExpanded(groupName, true);
    } else {
      syncSideGroupState(groupName);
    }
  }
  if (name === 'model' || name === 'provider') {
    if (typeof modelsDraft === 'undefined' || modelsDraft === null) {
      loadModels();
    } else if (name === 'model' && typeof renderDefaultModel === 'function') {
      renderDefaultModel();
    }
  }
  if (name === 'mcp' && (typeof mcpState === 'undefined' || mcpState === null)) { loadMcp(); }
  if (name === 'hooks' && (typeof hooksState === 'undefined' || hooksState === null)) { loadHooks(); }
  if (name === 'skills' && (typeof skillsState === 'undefined' || skillsState === null)) { loadSkills(); }
  if (name === 'sandbox' && (typeof sandboxState === 'undefined' || sandboxState === null)) { loadSandbox(); }
  if (name === 'openclaw' && (typeof openclawState === 'undefined' || openclawState === null)) { loadOpenClaw(); }
  if (name === 'remote' && (typeof remoteState === 'undefined' || remoteState === null) && typeof loadRemote === 'function') { loadRemote(false); }
  if ((name === 'deepseek' || name === 'gemini' || name === 'grok')
      && typeof loadAiWeb === 'function' && !aiWebLoaded) {
    loadAiWeb(false);
  }
  if (name === 'todo' && (typeof todoTypesState === 'undefined' || todoTypesState === null) && typeof loadTodoTypes === 'function') { loadTodoTypes(); }
  if (name === 'subagents') {
    if (typeof subagentsState === 'undefined' || subagentsState === null) {
      loadSubagents();
    } else if (typeof subagentsDirty === 'function' && !subagentsDirty()) {
      // 干净状态下重新进入 subagents：刷新缓存的角色与模型目录。
      loadSubagents(false);
    }
  }
  refreshActionBars();
}

// ===== 页面级组件：视图操作条（状态 + Reset + Save）=====
// 每个视图注册一个控制器（isDirty/save/reset），标题行右侧只有这一套按钮；
// 页面内不再有其它保存入口。状态圆点：绿=已保存，白=未保存，红=保存失败，灰脉冲=保存中。
const actionBars = {};
const TAB_KEYS = ['general', 'sandbox', 'openclaw', 'remote', 'deepseek', 'gemini', 'grok', 'prompt', 'todo', 'model', 'provider', 'mcp', 'skills', 'subagents', 'hooks'];
let settingsSaving = false;
let settingsFailed = false;
function anySettingsDirty() {
  return Object.values(actionBars).some((bar) => bar.isDirty());
}
// 任意视图的 Save 都保存全部脏视图；tab 左侧黄点由同一份 isDirty 派生。
function saveAllDirty() {
  if (settingsSaving) { return Promise.resolve(); }
  const dirty = TAB_KEYS.filter((key) => actionBars[key] && actionBars[key].isDirty());
  if (dirty.length === 0) { return Promise.resolve(); }
  settingsSaving = true;
  settingsFailed = false;
  refreshActionBars();
  let chain = Promise.resolve();
  const seenSaves = new Set();
  for (const key of dirty) {
    const saveFn = actionBars[key].saveFn;
    if (seenSaves.has(saveFn)) { continue; }
    seenSaves.add(saveFn);
    chain = chain.then(() => saveFn().catch((error) => {
      showTab((error && error.tab) || key);
      throw error;
    }));
  }
  return chain
    .then(() => { settingsFailed = false; })
    .catch((error) => { settingsFailed = true; throw error; })
    .finally(() => {
      settingsSaving = false;
      refreshActionBars();
    });
}

function createActionBar(hostId, controller) {
  const host = document.getElementById(hostId);
  const status = domEl('span', 'action-status');
  const dot = domEl('span', 'status-dot clean');
  const text = domEl('span', null, t('Saved'));
  const spinner = domEl('span', 'status-spinner');
  spinner.setAttribute('aria-hidden', 'true');
  status.appendChild(dot);
  status.appendChild(text);
  status.appendChild(spinner);
  const reset = domEl('button', 'ghost', t('Reset'));
  reset.type = 'button';
  const save = domEl('button', 'primary', t('Save'));
  save.type = 'button';
  host.appendChild(status);
  host.appendChild(reset);
  host.appendChild(save);
  const refresh = (knownDirty, knownAnyDirty) => {
    const dirty = knownDirty !== undefined ? knownDirty : controller.isDirty();
    const anyDirty = knownAnyDirty !== undefined ? knownAnyDirty : anySettingsDirty();
    // 保存中只转 spinner、保留 dirty/clean 文案，保存结束再一次性切到 Saved。
    const saving = settingsSaving;
    const state = saving ? ['saving', null]
      : settingsFailed ? ['error', 'Save failed']
        : anyDirty ? ['dirty', 'Unsaved changes'] : ['clean', 'Saved'];
    dot.className = 'status-dot ' + (saving ? (anyDirty ? 'dirty' : 'clean') : state[0]);
    spinner.classList.toggle('on', saving);
    if (state[1] !== null) { text.textContent = t(state[1]); }
    reset.textContent = t('Reset');
    save.textContent = t('Save');
    save.disabled = settingsSaving || !anyDirty;
    reset.disabled = settingsSaving || !dirty;
  };
  save.onclick = () => {
    if (settingsSaving || !anySettingsDirty()) { return; }
    saveAllDirty().catch(() => {});
  };
  reset.onclick = () => {
    if (settingsSaving) { return; }
    controller.reset();
    settingsFailed = false;
    refreshActionBars();
    showToast(t('Reset to last saved state'), 'info');
  };
  refresh();
  return {
    refresh: refresh,
    isDirty: () => controller.isDirty(),
    // 原始函数引用用于 `saveAllDirty` 去重：多个视图共用 saveModels 时只调用一次。
    saveFn: controller.save,
    save: () => controller.save()
  };
}

function refreshActionBars() {
  if (typeof updateCommandDirtyDots === 'function') { updateCommandDirtyDots(); }
  if (typeof updateProviderDirtyDots === 'function') { updateProviderDirtyDots(); }
  if (typeof updateMcpDirtyDots === 'function') { updateMcpDirtyDots(); }
  if (typeof updateSkillDirtyDots === 'function') { updateSkillDirtyDots(); }
  if (typeof updateSubagentDirtyDots === 'function') { updateSubagentDirtyDots(); }
  if (typeof updateHooksDirtyDots === 'function') { updateHooksDirtyDots(); }
  const dirtyMap = {};
  let anyDirty = false;
  for (const [key, bar] of Object.entries(actionBars)) {
    const isDirty = !!bar.isDirty();
    dirtyMap[key] = isDirty;
    if (isDirty) { anyDirty = true; }
  }
  for (const [key, bar] of Object.entries(actionBars)) {
    bar.refresh(dirtyMap[key], anyDirty);
  }
  for (const key of TAB_KEYS) {
    const tab = document.getElementById('tab-' + key);
    if (tab) { tab.classList.toggle('dirty', !!dirtyMap[key]); }
  }
  // 折叠状态下脏点汇总到分组头，展开后交还给实际子 tab。
  for (const [name, group] of Object.entries(SIDE_GROUPS)) {
    const toggle = document.getElementById('tab-group-' + name);
    if (!toggle) { continue; }
    const collapsed = toggle.getAttribute('aria-expanded') !== 'true';
    toggle.classList.toggle('dirty', collapsed && group.tabs.some((key) => !!dirtyMap[key]));
  }
}
document.addEventListener('input', refreshActionBars);
document.addEventListener('change', refreshActionBars);

// ===== General view =====

const CONFIG_KEYS = ['sidebar_width','sidebar_min_width','sidebar_max_width','min_width','min_height','min_pane_width','min_pane_height','paste_line_threshold'];
const CONFIG_FIELD_LABELS = {sidebar_width: 'Sidebar width', sidebar_min_width: 'Sidebar min width', sidebar_max_width: 'Sidebar max width', min_width: 'Min screen width', min_height: 'Min screen height', min_pane_width: 'Min pane width', min_pane_height: 'Min pane height', paste_line_threshold: 'Paste panel line threshold'};
const WEB_SEARCH_KEYS = ['web_search_exa_api_key', 'web_search_tavily_api_key'];
const REVEAL_TARGETS = [['web_search_exa_api_key', 'exa-key-reveal'], ['web_search_tavily_api_key', 'tavily-key-reveal'], ['prov-api-key', 'prov-key-reveal']];
let generalBaseline = null;
let generalLoadError = null;
let commandsLoadError = null;
let currentLogPath = '';
let logLevelSelect = null;
const LOG_LEVELS = ['trace','debug','info','warn','error','off'];

function generalValues() {
  const values = {};
  for (const key of CONFIG_KEYS) { values[key] = document.getElementById(key).value; }
  values.paste_custom_items = getPasteCustomItems();
  const dlEl = document.getElementById('image_download_dir');
  values.image_download_dir = dlEl ? dlEl.value : '';
  values.log_level = logLevelSelect ? logLevelSelect.value() : 'info';
  const payloadEl = document.getElementById('log_payload');
  values.log_payload = payloadEl ? payloadEl.checked : false;
  for (const key of WEB_SEARCH_KEYS) {
    const el = document.getElementById(key);
    values[key] = el ? el.value : '';
  }
  return values;
}

function generalDirty() {
  return generalBaseline !== null && JSON.stringify(generalValues()) !== JSON.stringify(generalBaseline);
}

function resetGeneral() {
  resetWebSearchReveals();
  if (generalBaseline === null) { return; }
  for (const key of CONFIG_KEYS) { document.getElementById(key).value = generalBaseline[key]; }
  setPasteCustomItems(generalBaseline.paste_custom_items || []);
  resetPasteDraft();
  const dlEl = document.getElementById('image_download_dir');
  if (dlEl) { dlEl.value = generalBaseline.image_download_dir || ''; }
  if (logLevelSelect) { logLevelSelect.setValue(generalBaseline.log_level || 'info'); }
  const payloadEl = document.getElementById('log_payload');
  if (payloadEl) { payloadEl.checked = !!generalBaseline.log_payload; }
  for (const key of WEB_SEARCH_KEYS) {
    const el = document.getElementById(key);
    if (el) { el.value = generalBaseline[key] || ''; }
  }
}

async function saveGeneral() {
  const config = {};
  for (const key of CONFIG_KEYS) {
    const raw = (document.getElementById(key).value || '').trim();
    const num = Number(raw);
    if (
      !raw ||
      !Number.isInteger(num) ||
      !Number.isFinite(num) ||
      (key === 'paste_line_threshold' && (num < 1 || num > 99))
    ) {
      const field = t(CONFIG_FIELD_LABELS[key] || key.replace(/_/g, ' '));
      const message = tf('Invalid {field}: expected an integer', {field});
      showToast(message, 'error');
      throw new Error(message);
    }
    config[key] = num;
  }
  config.paste_custom_items = getPasteCustomItems();
  const dlEl = document.getElementById('image_download_dir');
  config.image_download_dir = ((dlEl && dlEl.value) || '').trim();
  config.log_level = logLevelSelect ? logLevelSelect.value() : 'info';
  const payloadEl = document.getElementById('log_payload');
  config.log_payload = payloadEl ? payloadEl.checked : false;
  const web_search = {
    exa_api_key: (document.getElementById('web_search_exa_api_key').value || '').trim(),
    tavily_api_key: (document.getElementById('web_search_tavily_api_key').value || '').trim()
  };
  try {
    await api('/api/config', {method: 'PUT', body: JSON.stringify({config, web_search})});
    showToast(t('Settings saved'), 'ok');
    await loadGeneral();
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}

function applyGeneralData(data) {
  resetWebSearchReveals();
  generalLoadError = null;
  const cfg = (data && data.config) || {};
  for (const key of CONFIG_KEYS) { document.getElementById(key).value = cfg[key]; }
  applyPasteGeneralData(data);
  const dlEl = document.getElementById('image_download_dir');
  if (dlEl) { dlEl.value = cfg.image_download_dir || ''; }
  if (logLevelSelect) { logLevelSelect.setValue(cfg.log_level || 'info'); }
  const payloadEl = document.getElementById('log_payload');
  if (payloadEl) { payloadEl.checked = !!cfg.log_payload; }
  const logging = (data && data.logging) || {};
  currentLogPath = logging.file || logging.dir || '';
  const pathEl = document.getElementById('log_path');
  if (pathEl) { pathEl.textContent = currentLogPath || '-'; }
  const webSearch = (data && data.web_search) || {};
  document.getElementById('web_search_exa_api_key').value = webSearch.exa_api_key || '';
  document.getElementById('web_search_tavily_api_key').value = webSearch.tavily_api_key || '';
  generalBaseline = generalValues();
  document.getElementById('general-status').textContent = t('Settings loaded');
  document.getElementById('general-status').className = 'status ok';
}

async function copyLogPath() {
  if (!currentLogPath) { showToast(t('Log path unavailable'), 'error'); return; }
  try {
    await navigator.clipboard.writeText(currentLogPath);
    showToast(t('Log path copied'), 'ok');
  } catch (error) {
    showToast(tf('Copy failed: {msg}', {msg: error.message}), 'error');
  }
}

async function openLogFolder() {
  try {
    await api('/api/logs/open', {method: 'POST', body: '{}'});
    showToast(t('Log folder opened'), 'ok');
  } catch (error) {
    showToast(error.message, 'error');
  }
}

// 小眼睛：在 password / text 之间切换，只影响本次显示，不改动输入值。
function bindPasswordReveal(inputId, buttonId) {
  const input = document.getElementById(inputId);
  const button = document.getElementById(buttonId);
  if (!input || !button) { return; }
  button.addEventListener('click', () => {
    const show = input.type === 'password';
    input.type = show ? 'text' : 'password';
    button.classList.toggle('revealed', show);
    button.setAttribute('aria-pressed', show ? 'true' : 'false');
    button.setAttribute('aria-label', t(show ? 'Hide API key' : 'Show API key'));
    input.focus();
  });
}
// 收起明文：数据重填、Reset 与切换 Tab 时强制回到 password，避免明文残留。
function resetWebSearchReveals() {
  for (const [inputId, buttonId] of REVEAL_TARGETS) {
    const input = document.getElementById(inputId);
    const button = document.getElementById(buttonId);
    if (input) { input.type = 'password'; }
    if (button) {
      button.classList.remove('revealed');
      button.setAttribute('aria-pressed', 'false');
      button.setAttribute('aria-label', t('Show API key'));
    }
  }
}
function refreshRevealAriaLabels() {
  for (const [inputId, buttonId] of REVEAL_TARGETS) {
    const input = document.getElementById(inputId);
    const button = document.getElementById(buttonId);
    if (button) { button.setAttribute('aria-label', t(input && input.type === 'text' ? 'Hide API key' : 'Show API key')); }
  }
}
bindPasswordReveal('web_search_exa_api_key', 'exa-key-reveal');
bindPasswordReveal('web_search_tavily_api_key', 'tavily-key-reveal');
function loadGeneral() {
  return api('/api/state').then((data) => {
    applyGeneralData(data);
    refreshActionBars();
  }).catch((error) => {
    generalLoadError = error.message;
    document.getElementById('general-status').textContent = tf('Failed to load: {msg}', {msg: error.message});
    document.getElementById('general-status').className = 'status error';
  });
}
function loadState() {
  return api('/api/state').then((data) => {
    state = data;
    commandsLoadError = null;
    applyGeneralData(data);
    syncCommandBaselines(data.commands || [], true);
    renderCommands();
  }).catch((error) => {
    generalLoadError = error.message;
    commandsLoadError = error.message;
    renderCommands();
    const errText = tf('Failed to load: {msg}', {msg: error.message});
    document.getElementById('general-status').textContent = errText;
    document.getElementById('general-status').className = 'status error';
    document.getElementById('commands-status').textContent = errText;
    document.getElementById('commands-status').className = 'status error';
  });
}
// ===== Commands view =====

const KIND_LABELS = {agentMD: 'Markdown', agentBlock: 'Template'};
const NEW_COMMAND_DEFAULT = {
  name: '',
  kind: 'agentMD',
  md_scope: 'global',
  block_type: 'template',
  title: '',
  description: '',
  body: ''
};
const commandSelects = {};
let selectedCommandKey = null;
const commandBaselines = new Map();
const commandDrafts = new Map();
let newCommandDraft = null;

function commandKey(command) {
  return (command.kind || 'agentMD') + '\u0000' + (command.name || '');
}

function normalizeCommandValues(command) {
  const kind = command.kind || 'agentMD';
  return {
    name: (command.name || '').trim(),
    kind: kind,
    md_scope: kind === 'agentBlock' ? 'template' : (command.md_scope || 'global'),
    block_type: command.block_type || 'template',
    title: command.title || '',
    description: command.description || '',
    body: command.body || ''
  };
}

function syncCommandBaselines(commands, discardDrafts) {
  if (discardDrafts) {
    commandDrafts.clear();
    newCommandDraft = null;
  }
  commandBaselines.clear();
  for (const command of commands) {
    commandBaselines.set(commandKey(command), normalizeCommandValues(command));
  }
  for (const [key, draftValues] of Array.from(commandDrafts.entries())) {
    if (!commandBaselines.has(key) || JSON.stringify(draftValues) === JSON.stringify(commandBaselines.get(key))) {
      commandDrafts.delete(key);
    }
  }
  if (!draft && selectedCommandKey) {
    selected = commands.find((command) => commandKey(command) === selectedCommandKey) || null;
    if (!selected) {
      selectedCommandKey = null;
      document.getElementById('editor').classList.add('hidden');
      document.getElementById('editor-empty').classList.remove('hidden');
    } else if (discardDrafts || !commandDrafts.has(selectedCommandKey)) {
      applyEditorValues(commandBaselines.get(selectedCommandKey));
      document.getElementById('editor-legend').textContent = tf('Edit {name}', {name: selected.name});
    }
  } else if (draft && discardDrafts) {
    draft = false;
    selected = null;
    selectedCommandKey = null;
    document.getElementById('editor').classList.add('hidden');
    document.getElementById('editor-empty').classList.remove('hidden');
  }
}

function initLoggingSelect() {
  const host = document.getElementById('log-level-host');
  if (!host) { return; }
  logLevelSelect = createSelect(host, {
    ariaLabel: t('Log level'),
    value: 'info',
    options: LOG_LEVELS.map((level) => ({value: level, label: level})),
  });
}

function commandSelectSpecs() {
  const kindOpts = [{value: 'agentMD', label: t('Markdown insertion')}, {value: 'agentBlock', label: t('Template block')}];
  return {
    filter: {ariaLabel: t('Command type filter'), options: [{value: 'all', label: t('All')}].concat(kindOpts)},
    scope: {ariaLabel: t('Command scope'), options: [{value: 'user', label: t('User')}]},
    kind: {ariaLabel: t('Command type'), options: kindOpts},
    mdScope: {ariaLabel: t('Command visibility'), options: [{value: 'global', label: t('Global (everywhere)')}, {value: 'template', label: t('Inside blocks (&&& / +++)')}]},
    blockType: {ariaLabel: t('Block type'), options: [{value: 'template', label: t('Task block (&&&)')}, {value: 'supple', label: t('Supplement block (+++)')}]}
  };
}

function initCommandSelects() {
  const specs = commandSelectSpecs();
  commandSelects.filter = createSelect(document.getElementById('cmd-filter-select'), Object.assign({value: 'all', onChange: () => renderCommands()}, specs.filter));
  commandSelects.scope = createSelect(document.getElementById('cmd-scope-select'), Object.assign({value: 'user'}, specs.scope));
  commandSelects.kind = createSelect(document.getElementById('cmd-kind-select'), Object.assign({
    value: 'agentMD',
    onChange: (kind) => {
      if (kind === 'agentBlock') { commandSelects.mdScope.setValue('template'); }
      commandSelects.mdScope.setDisabled(kind === 'agentBlock');
    }
  }, specs.kind));
  commandSelects.mdScope = createSelect(document.getElementById('cmd-md-scope-select'), Object.assign({value: 'global'}, specs.mdScope));
  commandSelects.blockType = createSelect(document.getElementById('cmd-block-type-select'), Object.assign({value: 'template'}, specs.blockType));
}

function refreshCommandSelects() {
  for (const [key, spec] of Object.entries(commandSelectSpecs())) {
    const sel = commandSelects[key];
    if (!sel) { continue; }
    sel.setAriaLabel(spec.ariaLabel);
    sel.setOptions(spec.options, sel.value());
  }
}

function renderCommands() {
  if (!state) { return; }
  syncCommandEditorToDraft();
  const list = document.getElementById('command-list');
  clearSegmentList(list);
  const filter = commandSelects.filter.value();
  const all = (state && state.commands) || [];
  const commands = all.filter((command) => filter === 'all' || command.kind === filter);
  document.getElementById('commands-status').textContent = tf('{count} command(s)', {count: all.length});
  document.getElementById('commands-status').className = 'status';
  document.getElementById('editor-empty-text').textContent =
    t(all.length === 0 ? 'No custom commands yet.' : 'Select a command to edit.');
  if (commands.length === 0) {
    list.appendChild(domEl('p', 'nav-empty', t(all.length === 0 ? 'No custom commands yet.' : 'No commands match this filter.')));
  }
  for (const command of commands) {
    const key = commandKey(command);
    const isSelected = !draft && selectedCommandKey === key;
    const isDirty = isCommandItemDirty(key);
    const row = document.createElement('button');
    row.type = 'button';
    row.className = 'nav-item' + (isSelected ? ' selected' : '') + (isDirty ? ' dirty' : '');
    row.dataset.key = key;
    if (isSelected) { row.setAttribute('aria-current', 'true'); }
    const slash = domEl('span', 'nav-slash', '/');
    const name = domEl('span', 'nav-name', command.name);
    const scopeLabel = t(command.scope === 'project' ? 'Project' : 'User');
    const kindLabel = t(KIND_LABELS[command.kind] || command.kind);
    const tag = domEl('span', 'tag', scopeLabel + ' · ' + kindLabel);
    row.appendChild(slash);
    row.appendChild(name);
    row.appendChild(tag);
    row.onclick = () => selectCommand(command);
    list.appendChild(row);
  }
  const newRow = document.getElementById('new-command-row');
  newRow.classList.toggle('selected', draft);
  newRow.classList.toggle('dirty', isNewCommandDirty());
  refreshActionBars();
}

function updateCommandDirtyDots() {
  syncCommandEditorToDraft();
  const list = document.getElementById('command-list');
  if (list) {
    list.querySelectorAll('.nav-item').forEach((row) => {
      const key = row.dataset.key;
      if (key) { row.classList.toggle('dirty', isCommandItemDirty(key)); }
    });
  }
  const newRow = document.getElementById('new-command-row');
  if (newRow) {
    newRow.classList.toggle('selected', draft);
    newRow.classList.toggle('dirty', isNewCommandDirty());
  }
}

function selectCommand(command) {
  syncCommandEditorToDraft();
  draft = false;
  selected = command;
  selectedCommandKey = commandKey(command);
  const values = commandDrafts.get(selectedCommandKey) ||
    commandBaselines.get(selectedCommandKey) ||
    normalizeCommandValues(command);
  showEditor(values, command.name);
  renderCommands();
}

function selectCommandByKey(key) {
  const all = (state && state.commands) || [];
  const match = all.find((command) => commandKey(command) === key);
  if (match) { selectCommand(match); }
}

function newCommand() {
  syncCommandEditorToDraft();
  draft = true;
  selected = null;
  selectedCommandKey = null;
  if (!newCommandDraft) { newCommandDraft = Object.assign({}, NEW_COMMAND_DEFAULT); }
  showEditor(newCommandDraft, '');
  renderCommands();
}

function editorValues() {
  const kind = commandSelects.kind.value();
  return {
    name: document.getElementById('cmd-name').value.trim(),
    kind: kind,
    md_scope: kind === 'agentBlock' ? 'template' : commandSelects.mdScope.value(),
    block_type: commandSelects.blockType.value(),
    title: document.getElementById('cmd-title').value,
    description: document.getElementById('cmd-description').value,
    body: document.getElementById('cmd-body').value
  };
}

function syncCommandEditorToDraft() {
  const editor = document.getElementById('editor');
  if (!editor || editor.classList.contains('hidden')) { return; }
  const current = editorValues();
  if (draft) {
    newCommandDraft = current;
    return;
  }
  if (!selectedCommandKey || !commandBaselines.has(selectedCommandKey)) { return; }
  const base = commandBaselines.get(selectedCommandKey);
  if (JSON.stringify(current) === JSON.stringify(base)) {
    commandDrafts.delete(selectedCommandKey);
  } else {
    commandDrafts.set(selectedCommandKey, current);
  }
}

function isCommandItemDirty(key) {
  if (!commandDrafts.has(key) || !commandBaselines.has(key)) { return false; }
  return JSON.stringify(commandDrafts.get(key)) !== JSON.stringify(commandBaselines.get(key));
}

function isNewCommandDirty() {
  return newCommandDraft !== null &&
    JSON.stringify(newCommandDraft) !== JSON.stringify(NEW_COMMAND_DEFAULT);
}

function commandsDirty() {
  syncCommandEditorToDraft();
  for (const key of commandDrafts.keys()) {
    if (isCommandItemDirty(key)) { return true; }
  }
  return isNewCommandDirty();
}

function applyEditorValues(values) {
  const kind = values.kind || 'agentMD';
  const mdScope = kind === 'agentBlock' ? 'template' : (values.md_scope || 'global');
  document.getElementById('cmd-name').value = values.name;
  document.getElementById('cmd-title').value = values.title;
  document.getElementById('cmd-description').value = values.description;
  document.getElementById('cmd-body').value = values.body;
  commandSelects.kind.setValue(kind);
  commandSelects.mdScope.setValue(mdScope);
  commandSelects.mdScope.setDisabled(kind === 'agentBlock');
  commandSelects.blockType.setValue(values.block_type);
}

function resetCommandEditor() {
  commandDrafts.clear();
  newCommandDraft = null;
  if (draft) {
    newCommandDraft = Object.assign({}, NEW_COMMAND_DEFAULT);
    applyEditorValues(newCommandDraft);
  } else if (selectedCommandKey && commandBaselines.has(selectedCommandKey)) {
    applyEditorValues(commandBaselines.get(selectedCommandKey));
  }
  renderCommands();
}

function showEditor(command, originalName) {
  document.getElementById('editor-empty').classList.add('hidden');
  document.getElementById('editor').classList.remove('hidden');
  const titleName = originalName !== undefined ? originalName : command.name;
  document.getElementById('editor-legend').textContent = titleName ? tf('Edit {name}', {name: titleName}) : t('New command');
  const remove = document.querySelector('#editor .danger');
  if (remove) { remove.disabled = !!draft; }
  const values = normalizeCommandValues(command);
  applyEditorValues(values);
}

function hideEditor() {
  if (draft) {
    newCommandDraft = null;
  } else if (selectedCommandKey) {
    commandDrafts.delete(selectedCommandKey);
  }
  draft = false;
  selected = null;
  selectedCommandKey = null;
  document.getElementById('editor').classList.add('hidden');
  document.getElementById('editor-empty').classList.remove('hidden');
  renderCommands();
}

// 命令列表单独刷新：不重放 General 输入，避免保存命令时冲掉未保存的常规设置。
function reloadCommands(discardDrafts) {
  return api('/api/commands').then((commands) => {
    if (!state) { state = {}; }
    state.commands = commands;
    commandsLoadError = null;
    syncCommandBaselines(commands || [], !!discardDrafts);
    renderCommands();
  }).catch((error) => {
    showToast(error.message, 'error');
  });
}

function commandPayload(values) {
  return {
    description: values.description,
    md_scope: values.kind === 'agentBlock' ? 'template' : values.md_scope,
    block_type: values.block_type,
    title: values.title,
    body: values.body
  };
}

async function saveCommand() {
  syncCommandEditorToDraft();
  const dirtyKeys = Array.from(commandDrafts.keys()).filter(isCommandItemDirty);
  const saveNew = isNewCommandDirty();
  if (dirtyKeys.length === 0 && !saveNew) { return; }

  try {
    for (const key of dirtyKeys) {
      const values = commandDrafts.get(key);
      const base = commandBaselines.get(key);
      const name = values.name.trim();
      if (!name) {
        selectCommandByKey(key);
        throw new Error(t('Command name is required'));
      }
      const nextKey = commandKey({kind: values.kind, name});
      if (nextKey !== key && commandBaselines.has(nextKey)) {
        selectCommandByKey(key);
        throw new Error(tf('Command "{name}" already exists', {name}));
      }
      const payload = commandPayload(values);
      try {
        // 已存在的命令改名：先 rename（失败即中止，不动内容），再 PUT 新路径。
        if (base.kind === values.kind && name !== base.name) {
          await api('/api/commands/user/' + encodeURIComponent(base.kind) + '/' + encodeURIComponent(base.name) + '/rename', {
            method: 'POST',
            body: JSON.stringify({to: name})
          });
        }
        await api('/api/commands/user/' + encodeURIComponent(values.kind) + '/' + encodeURIComponent(name), {
          method: 'PUT',
          body: JSON.stringify(payload)
        });
        if (base.kind !== values.kind) {
          await api('/api/commands/user/' + encodeURIComponent(base.kind) + '/' + encodeURIComponent(base.name), {
            method: 'DELETE'
          }).catch(() => {});
        }
      } catch (err) {
        selectCommandByKey(key);
        throw err;
      }
      commandDrafts.delete(key);
      commandBaselines.delete(key);
      const savedItem = Object.assign({}, values, {name, scope: 'user'});
      commandBaselines.set(nextKey, normalizeCommandValues(savedItem));
      if (selectedCommandKey === key) {
        selectedCommandKey = nextKey;
        selected = savedItem;
        document.getElementById('editor-legend').textContent = tf('Edit {name}', {name});
      }
    }

    if (saveNew) {
      const values = newCommandDraft;
      const name = values.name.trim();
      if (!name) {
        newCommand();
        throw new Error(t('Command name is required'));
      }
      const createdKey = commandKey({kind: values.kind, name});
      if (commandBaselines.has(createdKey)) {
        newCommand();
        throw new Error(tf('Command "{name}" already exists', {name}));
      }
      try {
        await api('/api/commands/user/' + encodeURIComponent(values.kind) + '/' + encodeURIComponent(name), {
          method: 'PUT',
          body: JSON.stringify(commandPayload(values))
        });
      } catch (err) {
        newCommand();
        throw err;
      }
      const created = Object.assign({}, values, {name, scope: 'user'});
      commandBaselines.set(createdKey, normalizeCommandValues(created));
      newCommandDraft = null;
      if (draft) {
        draft = false;
        selected = created;
        selectedCommandKey = createdKey;
        showEditor(created, name);
      }
    }

    showToast(t('Saved'), 'ok');
    await reloadCommands(false);
  } catch (error) {
    await reloadCommands(false);
    showToast(error.message, 'error');
    throw error;
  }
}

function deleteCommand() {
  if (draft) {
    hideEditor();
    return;
  }
  if (!selected || !selected.name) { return; }
  const deletingKey = selectedCommandKey;
  api('/api/commands/user/' + encodeURIComponent(selected.kind) + '/' + encodeURIComponent(selected.name), {method: 'DELETE'}).then(() => {
    if (deletingKey) {
      commandDrafts.delete(deletingKey);
      commandBaselines.delete(deletingKey);
    }
    hideEditor();
    showToast(t('Deleted'), 'ok');
    reloadCommands(false);
  }).catch((error) => {
    showToast(error.message, 'error');
  });
}

let settingsLangRegistered = false;
function refreshSettingsI18n() {
  if (logLevelSelect) { logLevelSelect.setAriaLabel(t('Log level')); }
  const generalStatus = document.getElementById('general-status');
  if (generalStatus) {
    generalStatus.textContent = generalLoadError !== null
      ? tf('Failed to load: {msg}', {msg: generalLoadError})
      : (generalBaseline !== null ? t('Settings loaded') : t('Loading…'));
  }
  refreshRevealAriaLabels();
  refreshCommandSelects();
  renderCommands();
  if (!state) {
    const cmdStatus = document.getElementById('commands-status');
    if (cmdStatus) {
      cmdStatus.textContent = commandsLoadError !== null ? tf('Failed to load: {msg}', {msg: commandsLoadError}) : t('Loading…');
    }
  }
  const editorEl = document.getElementById('editor');
  if (editorEl && !editorEl.classList.contains('hidden')) {
    document.getElementById('editor-legend').textContent =
      draft ? t('New command') : (selected ? tf('Edit {name}', {name: selected.name}) : t('Edit command'));
  }
  if (typeof renderPasteItems === 'function') { renderPasteItems(); }
  if (typeof renderTodoTypes === 'function') { renderTodoTypes(); }
  if (typeof refreshModelI18n === 'function') { refreshModelI18n(); }
  if (typeof renderRemoteView === 'function') { renderRemoteView(); }
  refreshActionBars();
}

function initSettingsView() {
  const SIDE_MIN_WIDTH = 140;
  const SIDE_MAX_WIDTH = 360;
  const LIST_MIN_WIDTH = 140;
  const LIST_MAX_WIDTH = 560;
  let cmdListWidth = 220;

  function clampWidth(value, min, max) {
    return Math.min(max, Math.max(min, value));
  }

  function setupResizer(handle, read, write, min, max) {
    if (!handle) { return; }
    handle.addEventListener('pointerdown', (event) => {
      event.preventDefault();
      const startX = event.clientX;
      const startWidth = read();
      handle.setPointerCapture(event.pointerId);
      handle.classList.add('dragging');
      document.body.classList.add('resizing');
      const onMove = (moveEvent) => write(clampWidth(startWidth + moveEvent.clientX - startX, min, max));
      const stop = () => {
        handle.classList.remove('dragging');
        document.body.classList.remove('resizing');
        handle.removeEventListener('pointermove', onMove);
      };
      handle.addEventListener('pointermove', onMove);
      handle.addEventListener('pointerup', stop, {once: true});
      handle.addEventListener('pointercancel', stop, {once: true});
    });
  }

  setupResizer(
    document.getElementById('side-resizer'),
    () => document.querySelector('nav.side').getBoundingClientRect().width,
    (width) => { document.querySelector('nav.side').style.width = width + 'px'; },
    SIDE_MIN_WIDTH,
    SIDE_MAX_WIDTH
  );
  setupResizer(
    document.getElementById('cmd-resizer'),
    () => cmdListWidth,
    (width) => {
      cmdListWidth = width;
      document.querySelector('.commands-grid').style.setProperty('--cmd-list-width', width + 'px');
    },
    LIST_MIN_WIDTH,
    LIST_MAX_WIDTH
  );
  // Provider / MCP / Skills / Subagents 四个列表各自记住宽度。
  for (const [handleId, gridSelector] of [
    ['models-resizer', '#view-provider .models-grid'],
    ['mcp-resizer', '#view-mcp .models-grid'],
    ['skill-resizer', '#view-skills .models-grid'],
    ['subagent-resizer', '#view-subagents .models-grid'],
    ['hooks-resizer', '#view-hooks .models-grid'],
    ['remote-resizer', '#view-remote .models-grid']
  ]) {
    let listWidth = 220;
    setupResizer(
      document.getElementById(handleId),
      () => listWidth,
      (width) => {
        listWidth = width;
        const grid = document.querySelector(gridSelector);
        if (grid) { grid.style.setProperty('--models-list-width', width + 'px'); }
      },
      LIST_MIN_WIDTH,
      LIST_MAX_WIDTH
    );
  }
  actionBars.general = createActionBar('actions-general', { isDirty: generalDirty, save: saveGeneral, reset: resetGeneral });
  actionBars.prompt = createActionBar('actions-prompt', { isDirty: commandsDirty, save: saveCommand, reset: resetCommandEditor });
  initLoggingSelect();
  initCommandSelects();
  if (typeof initTodoTypes === 'function') { initTodoTypes(); }
  syncSideGroupState('ai-web');
  syncSideGroupState('right-panel');
  if (!settingsLangRegistered && typeof onWebLangChange === 'function') {
    settingsLangRegistered = true;
    onWebLangChange(refreshSettingsI18n);
  }
  refreshSettingsI18n();
  return loadState();
}

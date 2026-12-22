let state = null;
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

// ===== 侧栏分组：Right Panel 下的 Prompt / Docs / Todo 子 tab =====
// 子 tab 折叠时把 active 挂回分组头，避免 .seg-pill 停在被隐藏的按钮上。
const SIDE_GROUPS = {
  'ai-web': {tabs: ['deepseek', 'gemini', 'grok']},
  'right-panel': {tabs: ['prompt', 'docs', 'todo']}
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
  if (name === 'agents' && typeof loadAgents === 'function') {
    loadAgents(false);
  } else if (name !== 'agents' && typeof stopAgentsPolling === 'function') {
    stopAgentsPolling();
  }
  if (name === 'sandbox' && (typeof sandboxState === 'undefined' || sandboxState === null)) { loadSandbox(); }
  if (name === 'plan' && (typeof planModeState === 'undefined' || planModeState === null) && typeof loadPlanMode === 'function') { loadPlanMode(); }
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
  if (typeof syncVisibleMarkdownEditors === 'function') { syncVisibleMarkdownEditors(); }
}

// ===== 页面级组件：视图操作条（状态 + Reset + Save）=====
// 每个视图注册一个控制器（isDirty/save/reset），标题行右侧只有这一套按钮；
// 页面内不再有其它保存入口。状态圆点：绿=已保存，白=未保存，红=保存失败，灰脉冲=保存中。
const actionBars = {};
const TAB_KEYS = ['general', 'sandbox', 'plan', 'openclaw', 'remote', 'deepseek', 'gemini', 'grok', 'prompt', 'docs', 'todo', 'model', 'provider', 'mcp', 'skills', 'agents', 'subagents', 'hooks'];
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
  if (typeof updateDocsCommandDirtyDots === 'function') { updateDocsCommandDirtyDots(); }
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
function initLoggingSelect() {
  const host = document.getElementById('log-level-host');
  if (!host) { return; }
  logLevelSelect = createSelect(host, {
    ariaLabel: t('Log level'),
    value: 'info',
    options: LOG_LEVELS.map((level) => ({value: level, label: level})),
  });
}

function loadState() {
  return api('/api/state').then((data) => {
    state = data;
    if (typeof commandsLoadError !== 'undefined') { commandsLoadError = null; }
    applyGeneralData(data);
    if (typeof syncCommandBaselines === 'function') {
      syncCommandBaselines(data.commands || [], true);
      renderCommands();
    }
    if (typeof applyDocsCommandsData === 'function') {
      applyDocsCommandsData(data.docs_commands || [], true);
    }
    refreshActionBars();
  }).catch((error) => {
    generalLoadError = error.message;
    if (typeof commandsLoadError !== 'undefined') { commandsLoadError = error.message; }
    if (typeof renderCommands === 'function') { renderCommands(); }
    const errText = tf('Failed to load: {msg}', {msg: error.message});
    document.getElementById('general-status').textContent = errText;
    document.getElementById('general-status').className = 'status error';
    document.getElementById('commands-status').textContent = errText;
    document.getElementById('commands-status').className = 'status error';
    if (typeof docsCmdLoadError !== 'undefined') {
      docsCmdLoadError = error.message;
      renderDocsCommands();
    }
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
  if (typeof refreshCommandI18n === 'function') { refreshCommandI18n(); }
  if (typeof renderPasteItems === 'function') { renderPasteItems(); }
  if (typeof refreshDocsCommandI18n === 'function') { refreshDocsCommandI18n(); }
  if (typeof renderTodoTypes === 'function') { renderTodoTypes(); }
  if (typeof refreshModelI18n === 'function') { refreshModelI18n(); }
  if (typeof renderRemoteView === 'function') { renderRemoteView(); }
  if (typeof refreshMarkdownMenuI18n === 'function') { refreshMarkdownMenuI18n(); }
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
      document.querySelector('#view-prompt .commands-grid').style.setProperty('--cmd-list-width', width + 'px');
    },
    LIST_MIN_WIDTH,
    LIST_MAX_WIDTH
  );
  let docsCmdListWidth = 220;
  setupResizer(
    document.getElementById('docs-cmd-resizer'),
    () => docsCmdListWidth,
    (width) => {
      docsCmdListWidth = width;
      document.querySelector('#view-docs .commands-grid').style.setProperty('--cmd-list-width', width + 'px');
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
  if (typeof initDocsCommands === 'function') { initDocsCommands(); }
  initLoggingSelect();
  initCommandSelects();
  if (typeof initTodoTypes === 'function') { initTodoTypes(); }
  syncSideGroupState('ai-web');
  syncSideGroupState('right-panel');
  if (typeof initMarkdownEditors === 'function') { initMarkdownEditors(); }
  if (!settingsLangRegistered && typeof onWebLangChange === 'function') {
    settingsLangRegistered = true;
    onWebLangChange(refreshSettingsI18n);
  }
  refreshSettingsI18n();
  return loadState();
}

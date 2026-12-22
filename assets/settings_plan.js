// ===== Plan Mode view =====
if (typeof t !== 'function') { globalThis.t = (s) => (s == null ? '' : String(s)); }
if (typeof tf !== 'function') { globalThis.tf = (s, v) => Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(v[k] == null ? '' : String(v[k])), t(s)); }
if (typeof onWebLangChange !== 'function') { globalThis.onWebLangChange = () => () => {}; }

let planModeState = null;
let planModeCatalog = null;
let planModeBaseline = null;
let planModeDraft = null;
let planModeWarning = null;
let planModeLoadError = '';
let planModeFilter = '';

function ownPlanRule(map, key) {
  if (!map || !Object.prototype.hasOwnProperty.call(map, key)) { return 'default'; }
  return map[key] || 'default';
}

function clonePlanConfig(cfg) {
  const src = cfg || {};
  return {
    enabledBuiltinTools: Array.from(new Set(src.enabledBuiltinTools || [])).sort(),
    inspectPrograms: Array.from(new Set(src.inspectPrograms || [])).sort(),
    mcpServerRules: Object.assign({}, src.mcpServerRules || {}),
    mcpToolRules: Object.assign({}, src.mcpToolRules || {})
  };
}

function canonicalPlanConfig(cfg) {
  const clean = clonePlanConfig(cfg);
  const cleanMap = (raw) => {
    const out = {};
    for (const key of Object.keys(raw || {}).sort()) {
      const val = raw[key];
      if (val && val !== 'default') { out[key] = val; }
    }
    return out;
  };
  return {
    enabledBuiltinTools: clean.enabledBuiltinTools,
    inspectPrograms: clean.inspectPrograms,
    mcpServerRules: cleanMap(clean.mcpServerRules),
    mcpToolRules: cleanMap(clean.mcpToolRules)
  };
}

function planModeDirty() {
  if (!planModeBaseline || !planModeDraft) { return false; }
  return JSON.stringify(canonicalPlanConfig(planModeDraft)) !== JSON.stringify(canonicalPlanConfig(planModeBaseline));
}

function planModeReset() {
  if (!planModeBaseline) { return; }
  planModeDraft = clonePlanConfig(planModeBaseline);
  renderPlanMode();
}

function planModeResetDefaults() {
  if (!planModeCatalog) { return; }
  const defaultBuiltins = (planModeCatalog.configurableBuiltin || [])
    .filter((item) => item.defaultEnabled)
    .map((item) => item.name);
  planModeDraft = clonePlanConfig({
    enabledBuiltinTools: defaultBuiltins,
    inspectPrograms: (planModeCatalog.inspectPrograms || []).slice(),
    mcpServerRules: {},
    mcpToolRules: {}
  });
  renderPlanMode();
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

function setPlanMcpServerRule(server, rule) {
  if (!planModeDraft) { return; }
  if (!rule || rule === 'default') {
    delete planModeDraft.mcpServerRules[server];
  } else {
    planModeDraft.mcpServerRules[server] = rule;
  }
  renderPlanMcp();
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

function setPlanMcpToolRule(key, rule) {
  if (!planModeDraft) { return; }
  if (!rule || rule === 'default') {
    delete planModeDraft.mcpToolRules[key];
  } else {
    planModeDraft.mcpToolRules[key] = rule;
  }
  renderPlanMcp();
  if (typeof refreshActionBars === 'function') { refreshActionBars(); }
}

function buildPlanRuleToggle(currentRule, onSelect) {
  const wrap = document.createElement('div');
  wrap.className = 'plan-rule-group';
  wrap.setAttribute('role', 'group');
  const modes = [
    ['default', t('Default')],
    ['allow', t('Allow')],
    ['deny', t('Deny')]
  ];
  for (const [val, label] of modes) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'plan-rule-btn' + (currentRule === val ? ' active rule-' + val : '');
    btn.textContent = label;
    btn.setAttribute('aria-pressed', currentRule === val ? 'true' : 'false');
    btn.onclick = () => onSelect(val);
    wrap.appendChild(btn);
  }
  return wrap;
}

function renderPlanBuiltin() {
  const reqHost = document.getElementById('plan-required-builtin');
  const cfgHost = document.getElementById('plan-builtin-list');
  if (!reqHost || !cfgHost || !planModeCatalog || !planModeDraft) { return; }
  while (reqHost.firstChild) { reqHost.removeChild(reqHost.firstChild); }
  while (cfgHost.firstChild) { cfgHost.removeChild(cfgHost.firstChild); }

  for (const name of planModeCatalog.requiredBuiltin || []) {
    const chip = document.createElement('span');
    chip.className = 'plan-chip required';
    chip.textContent = name + ' (' + t('Required') + ')';
    reqHost.appendChild(chip);
  }

  const enabledSet = new Set(planModeDraft.enabledBuiltinTools || []);
  for (const item of planModeCatalog.configurableBuiltin || []) {
    const row = document.createElement('label');
    row.className = 'plan-tool-row';
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.checked = enabledSet.has(item.name);
    box.onchange = () => {
      const next = new Set(planModeDraft.enabledBuiltinTools || []);
      if (box.checked) { next.add(item.name); } else { next.delete(item.name); }
      planModeDraft.enabledBuiltinTools = Array.from(next).sort();
      renderPlanInspect();
      if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    };
    const info = document.createElement('span');
    info.className = 'plan-tool-info';
    const title = document.createElement('code');
    title.textContent = item.name;
    const desc = document.createElement('span');
    desc.className = 'plan-tool-desc';
    desc.textContent = t(item.description);
    info.appendChild(title);
    info.appendChild(desc);
    row.appendChild(box);
    row.appendChild(info);
    cfgHost.appendChild(row);
  }
}

function renderPlanInspect() {
  const host = document.getElementById('plan-inspect-programs');
  const note = document.getElementById('plan-inspect-disabled-note');
  if (!host || !planModeCatalog || !planModeDraft) { return; }
  while (host.firstChild) { host.removeChild(host.firstChild); }
  const inspectEnabled = (planModeDraft.enabledBuiltinTools || []).includes('inspect_command');
  if (note) { note.classList.toggle('hidden', inspectEnabled); }
  const enabledProgs = new Set(planModeDraft.inspectPrograms || []);
  for (const prog of planModeCatalog.inspectPrograms || []) {
    const label = document.createElement('label');
    label.className = 'plan-prog-chip' + (inspectEnabled ? '' : ' disabled');
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.checked = enabledProgs.has(prog);
    box.disabled = !inspectEnabled;
    box.onchange = () => {
      const next = new Set(planModeDraft.inspectPrograms || []);
      if (box.checked) { next.add(prog); } else { next.delete(prog); }
      planModeDraft.inspectPrograms = Array.from(next).sort();
      if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    };
    const code = document.createElement('code');
    code.textContent = prog;
    label.appendChild(box);
    label.appendChild(code);
    host.appendChild(label);
  }
}

function renderPlanMcp() {
  const host = document.getElementById('plan-mcp-list');
  if (!host || !planModeCatalog || !planModeDraft) { return; }
  while (host.firstChild) { host.removeChild(host.firstChild); }

  const filter = (planModeFilter || '').trim().toLowerCase();
  const knownServers = new Map();
  for (const srv of planModeCatalog.mcpServers || []) {
    knownServers.set(srv.name, {
      name: srv.name,
      enabled: srv.enabled,
      tools: (srv.tools || []).slice()
    });
  }
  // 将尚未连接但已有持久化覆写规则的 Server / Tool 一并展示，避免配置不可见。
  for (const srvName of Object.keys(planModeDraft.mcpServerRules || {})) {
    if (!knownServers.has(srvName)) {
      knownServers.set(srvName, { name: srvName, enabled: true, tools: [] });
    }
  }
  for (const toolKey of Object.keys(planModeDraft.mcpToolRules || {})) {
    const slash = toolKey.indexOf('/');
    if (slash <= 0) { continue; }
    const srvName = toolKey.slice(0, slash);
    const rawName = toolKey.slice(slash + 1);
    if (!knownServers.has(srvName)) {
      knownServers.set(srvName, { name: srvName, enabled: true, tools: [] });
    }
    const srvObj = knownServers.get(srvName);
    if (!srvObj.tools.some((item) => item.rawName === rawName)) {
      srvObj.tools.push({
        rawName: rawName,
        qualified: 'mcp__' + srvName + '__' + rawName,
        defaultAllowed: false,
        readOnlyHint: false,
        destructiveHint: false
      });
    }
  }

  const servers = Array.from(knownServers.values()).sort((a, b) => a.name.localeCompare(b.name));
  if (servers.length === 0) {
    const empty = document.createElement('p');
    empty.className = 'field-hint';
    empty.textContent = t('No MCP servers discovered yet. You can add a custom server or server/tool rule below.');
    host.appendChild(empty);
    return;
  }

  let shownCount = 0;
  for (const srv of servers) {
    const srvMatch = !filter || srv.name.toLowerCase().includes(filter);
    const matchingTools = filter && !srvMatch
      ? srv.tools.filter((item) => item.rawName.toLowerCase().includes(filter))
      : srv.tools;
    if (!srvMatch && matchingTools.length === 0) { continue; }
    shownCount += 1;

    const card = document.createElement('div');
    card.className = 'plan-mcp-card';

    const head = document.createElement('div');
    head.className = 'plan-mcp-head';
    const titleWrap = document.createElement('div');
    titleWrap.className = 'plan-mcp-title';
    const srvCode = document.createElement('code');
    srvCode.textContent = srv.name;
    titleWrap.appendChild(srvCode);
    if (!srv.enabled) {
      const badge = document.createElement('span');
      badge.className = 'plan-badge muted';
      badge.textContent = t('Disabled in MCP');
      titleWrap.appendChild(badge);
    }
    head.appendChild(titleWrap);

    const curSrvRule = ownPlanRule(planModeDraft.mcpServerRules, srv.name);
    head.appendChild(buildPlanRuleToggle(curSrvRule, (rule) => setPlanMcpServerRule(srv.name, rule)));
    card.appendChild(head);

    if (matchingTools.length > 0) {
      const toolsWrap = document.createElement('div');
      toolsWrap.className = 'plan-mcp-tools';
      for (const tool of matchingTools) {
        const key = srv.name + '/' + tool.rawName;
        const row = document.createElement('div');
        row.className = 'plan-mcp-tool-row';
        const left = document.createElement('div');
        left.className = 'plan-mcp-tool-name';
        const toolCode = document.createElement('code');
        toolCode.textContent = tool.rawName;
        left.appendChild(toolCode);
        const badge = document.createElement('span');
        badge.className = 'plan-badge ' + (tool.defaultAllowed ? 'ok' : 'muted');
        badge.textContent = tool.defaultAllowed ? t('Default: Allow') : t('Default: Blocked');
        left.appendChild(badge);
        row.appendChild(left);

        const curToolRule = ownPlanRule(planModeDraft.mcpToolRules, key);
        row.appendChild(buildPlanRuleToggle(curToolRule, (rule) => setPlanMcpToolRule(key, rule)));
        toolsWrap.appendChild(row);
      }
      card.appendChild(toolsWrap);
    }
    host.appendChild(card);
  }

  if (shownCount === 0) {
    const empty = document.createElement('p');
    empty.className = 'field-hint';
    empty.textContent = t('No matches');
    host.appendChild(empty);
  }
}

function renderPlanLocked() {
  const host = document.getElementById('plan-locked-list');
  if (!host || !planModeCatalog) { return; }
  while (host.firstChild) { host.removeChild(host.firstChild); }
  for (const item of planModeCatalog.lockedForbidden || []) {
    const row = document.createElement('div');
    row.className = 'plan-locked-row';
    const code = document.createElement('code');
    code.textContent = item.name;
    const reason = document.createElement('span');
    reason.className = 'plan-tool-desc';
    reason.textContent = t(item.reason);
    row.appendChild(code);
    row.appendChild(reason);
    host.appendChild(row);
  }
}

function renderPlanStatus() {
  const status = document.getElementById('plan-status');
  if (!status) { return; }
  if (planModeLoadError) {
    status.textContent = planModeLoadError;
  } else if (planModeWarning) {
    status.textContent = tf('Warning: {msg}', { msg: planModeWarning });
  } else if (planModeState) {
    status.textContent = t('Saved to config/plan_mode.json');
  } else {
    status.textContent = t('Loading…');
  }
}

function renderPlanMode() {
  renderPlanStatus();
  renderPlanBuiltin();
  renderPlanInspect();
  renderPlanMcp();
  renderPlanLocked();
}

function addPlanCustomMcpRule() {
  const input = document.getElementById('plan-mcp-custom-target');
  const ruleSel = document.getElementById('plan-mcp-custom-rule');
  const errEl = document.getElementById('plan-mcp-custom-error');
  if (!input || !ruleSel || !planModeDraft) { return; }
  const raw = input.value.trim();
  const rule = ruleSel.value || 'allow';
  if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
  if (!raw) {
    if (errEl) {
      errEl.textContent = t('Enter an MCP server name or server/tool');
      errEl.hidden = false;
    }
    return;
  }
  const slash = raw.indexOf('/');
  if (slash !== -1) {
    const srvPart = raw.slice(0, slash).trim();
    const toolPart = raw.slice(slash + 1).trim();
    if (!srvPart || !toolPart) {
      if (errEl) {
        errEl.textContent = t('Invalid format: use server or server/tool');
        errEl.hidden = false;
      }
      return;
    }
    setPlanMcpToolRule(srvPart + '/' + toolPart, rule);
  } else {
    setPlanMcpServerRule(raw, rule);
  }
  input.value = '';
}

async function loadPlanMode(force) {
  if (planModeState && !force) { return; }
  planModeLoadError = '';
  const status = document.getElementById('plan-status');
  if (status) { status.textContent = t('Loading…'); }
  try {
    const payload = await api('/api/plan-mode');
    planModeState = payload.config || {};
    planModeCatalog = payload.catalog || {};
    planModeWarning = payload.warning || null;
    planModeLoadError = '';
    planModeBaseline = clonePlanConfig(planModeState);
    planModeDraft = clonePlanConfig(planModeState);
    renderPlanMode();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    if (planModeWarning) { showToast(planModeWarning, 'error'); }
  } catch (error) {
    planModeLoadError = error.message || String(error);
    if (status) { status.textContent = planModeLoadError; }
    showToast(planModeLoadError, 'error');
  }
}

async function savePlanMode() {
  if (!planModeDraft) { return; }
  try {
    const body = canonicalPlanConfig(planModeDraft);
    const payload = await api('/api/plan-mode', {
      method: 'PUT',
      body: JSON.stringify(body)
    });
    planModeState = payload.config || body;
    planModeCatalog = payload.catalog || planModeCatalog;
    planModeWarning = null;
    planModeLoadError = '';
    planModeBaseline = clonePlanConfig(planModeState);
    planModeDraft = clonePlanConfig(planModeState);
    renderPlanMode();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast(t('Plan Mode settings saved'), 'ok');
  } catch (error) {
    error.tab = 'plan';
    showToast(error.message, 'error');
    throw error;
  }
}

(function initPlanModeEvents() {
  const filterEl = document.getElementById('plan-mcp-filter');
  if (filterEl) {
    filterEl.addEventListener('input', () => {
      planModeFilter = filterEl.value || '';
      renderPlanMcp();
    });
  }
  const addBtn = document.getElementById('plan-mcp-custom-add');
  if (addBtn) { addBtn.addEventListener('click', addPlanCustomMcpRule); }
  const resetDefaultsBtn = document.getElementById('plan-reset-defaults');
  if (resetDefaultsBtn) { resetDefaultsBtn.addEventListener('click', planModeResetDefaults); }
})();

onWebLangChange(() => {
  if (planModeState) {
    renderPlanMode();
  } else {
    renderPlanStatus();
  }
});

actionBars.plan = createActionBar('actions-plan', {
  isDirty: planModeDirty,
  save: savePlanMode,
  reset: planModeReset
});

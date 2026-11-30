// ===== Runtime Hooks settings view =====
if (typeof t !== 'function') { globalThis.t = (s) => (s == null ? '' : String(s)); }
if (typeof tf !== 'function') { globalThis.tf = (s, v) => Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(v[k] == null ? '' : String(v[k])), t(s)); }
if (typeof onWebLangChange !== 'function') { globalThis.onWebLangChange = () => () => {}; }

const HOOK_EVENTS = [
  'SessionStart', 'SessionEnd', 'UserPromptSubmit', 'PreToolUse',
  'PermissionRequest', 'PostToolUse', 'PreCompact', 'PostCompact',
  'SubagentStart', 'SubagentStop', 'Stop', 'Interrupt',
  'PreModelRequest', 'PostModelRequest'
];
const HOOK_MATCHER_EVENTS = new Set([
  'PreToolUse', 'PermissionRequest', 'PostToolUse', 'PreCompact', 'PostCompact',
  'SessionStart', 'SessionEnd', 'SubagentStart', 'SubagentStop'
]);
const HOOK_CONTEXT_EVENTS = new Set([
  'SessionStart', 'SubagentStart', 'UserPromptSubmit', 'PreToolUse', 'PostToolUse'
]);
const HOOK_NO_ASYNC_EVENTS = new Set(['SessionEnd', 'Interrupt']);
const HOOK_NO_BLOCK_EVENTS = new Set(['SessionEnd', 'PostCompact', 'Interrupt', 'PostModelRequest']);

let hooksState = null;
let hooksEntriesBaseline = [];
let hooksLoadError = '';
let hooksActiveScope = 'user';
let hooksSelectedProject = '';
let hooksUserBaseline = null;
let hooksUserDraft = null;
let hooksProjectBaseline = null;
let hooksProjectDraft = null;
let hooksSelectedRef = null; // { scope, eventName, groupIndex, handlerIndex }
let hooksIsNew = false;

let hooksProjectSelect = null;
let hooksEventSelect = null;
let hooksTypeSelect = null;
let hooksOnFailureSelect = null;

function cloneHooksFile(raw) {
  const base = raw && typeof raw === 'object' ? raw : {};
  const hooks = base.hooks && typeof base.hooks === 'object' ? base.hooks : {};
  const outHooks = {};
  for (const ev of HOOK_EVENTS) {
    if (Array.isArray(hooks[ev]) && hooks[ev].length > 0) {
      outHooks[ev] = JSON.parse(JSON.stringify(hooks[ev]));
    }
  }
  const copy = { hooks: outHooks };
  if (typeof base.description === 'string' && base.description.trim()) {
    copy.description = base.description;
  }
  if (typeof base.project_root === 'string' && base.project_root.trim()) {
    copy.project_root = base.project_root;
  }
  return copy;
}

function hookEventOptions() {
  return HOOK_EVENTS.map((ev) => ({ value: ev, label: ev }));
}

function hookTypeOptions() {
  return [
    { value: 'command', label: t('command (shell script)') },
    { value: 'mcp_tool', label: t('mcp_tool (MCP tool call)') },
    { value: 'prompt', label: t('prompt (single-turn LLM)') },
    { value: 'agent', label: t('agent (read-only reviewer)') }
  ];
}

function hookOnFailureOptions() {
  return [
    { value: 'continue', label: t('continue (fail-open)') },
    { value: 'block', label: t('block (fail-closed)') }
  ];
}

function initHooksSelects() {
  const projHost = document.getElementById('hooks-project-host');
  if (projHost && !hooksProjectSelect) {
    hooksProjectSelect = createSelect(projHost, {
      ariaLabel: t('Project'),
      value: '',
      options: [{ value: '', label: t('No project') }],
      onChange: (val) => {
        hooksSelectedProject = val || '';
        loadHooks(true);
      }
    });
  }
  const evHost = document.getElementById('hook-event-host');
  if (evHost && !hooksEventSelect) {
    hooksEventSelect = createSelect(evHost, {
      ariaLabel: t('Event'),
      value: 'PreToolUse',
      options: hookEventOptions(),
      onChange: () => {
        const ev = hooksEventSelect ? hooksEventSelect.value() : 'PreToolUse';
        const matcherEl = document.getElementById('hook-matcher');
        if (typeof syncHookToolPickerFromEditor === 'function') {
          syncHookToolPickerFromEditor(ev, matcherEl ? matcherEl.value : '', hooksActiveScope === 'repo');
        }
        updateHookFieldVisibility();
        syncHookEditorToDraft();
      }
    });
  }
  const typeHost = document.getElementById('hook-type-host');
  if (typeHost && !hooksTypeSelect) {
    hooksTypeSelect = createSelect(typeHost, {
      ariaLabel: t('Handler type'),
      value: 'command',
      options: hookTypeOptions(),
      onChange: () => {
        updateHookFieldVisibility();
        syncHookEditorToDraft();
      }
    });
  }
  const failHost = document.getElementById('hook-on-failure-host');
  if (failHost && !hooksOnFailureSelect) {
    hooksOnFailureSelect = createSelect(failHost, {
      ariaLabel: t('On failure'),
      value: 'continue',
      options: hookOnFailureOptions(),
      onChange: () => syncHookEditorToDraft()
    });
  }
  for (const id of ['hook-scope-user', 'hook-scope-project', 'hook-scope-repo']) {
    const btn = document.getElementById(id);
    if (btn) {
      btn.addEventListener('click', () => {
        setHooksScope(btn.getAttribute('data-hook-scope') || 'user');
      });
    }
  }
  const editorEl = document.getElementById('hook-editor');
  if (editorEl) {
    editorEl.addEventListener('input', (e) => {
      if (e && e.target && (e.target.id === 'hook-tools-filter' || e.target.id === 'hook-enabled')) { return; }
      syncHookEditorToDraft();
    });
    editorEl.addEventListener('change', (e) => {
      if (e && e.target && (e.target.id === 'hook-tools-filter' || e.target.id === 'hook-enabled')) { return; }
      syncHookEditorToDraft();
    });
  }
}

function setHooksScope(scope) {
  if (hooksActiveScope === scope) { return; }
  hooksActiveScope = scope;
  hooksSelectedRef = null;
  hooksIsNew = false;
  syncScopeTabButtons();
  hideHookEditor();
  renderHooksList();
  refreshActionBars();
}

function syncScopeTabButtons() {
  const mapping = [
    ['hook-scope-user', 'user'],
    ['hook-scope-project', 'project_local'],
    ['hook-scope-repo', 'repo']
  ];
  for (const [id, scope] of mapping) {
    const btn = document.getElementById(id);
    if (!btn) { continue; }
    const active = hooksActiveScope === scope;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-selected', active ? 'true' : 'false');
  }
  const newBtn = document.getElementById('new-hook-row');
  const emptyNewBtn = document.getElementById('hook-empty-new-btn');
  const isReadOnly = hooksActiveScope === 'repo';
  if (newBtn) { newBtn.classList.toggle('hidden', isReadOnly); }
  if (emptyNewBtn) { emptyNewBtn.classList.toggle('hidden', isReadOnly); }
  if (typeof syncSegmentPills === 'function') { syncSegmentPills(false); }
}

function activeDraftFile() {
  if (hooksActiveScope === 'user') { return hooksUserDraft; }
  if (hooksActiveScope === 'project_local') { return hooksProjectDraft; }
  if (hooksActiveScope === 'repo' && hooksState && hooksState.repo && hooksState.repo.file) {
    return hooksState.repo.file;
  }
  return null;
}

function hooksUserDirty() {
  return hooksUserBaseline !== null && JSON.stringify(hooksUserDraft) !== JSON.stringify(hooksUserBaseline);
}

function hooksProjectDirty() {
  return hooksProjectBaseline !== null && JSON.stringify(hooksProjectDraft) !== JSON.stringify(hooksProjectBaseline);
}

function hooksDirty() {
  return hooksUserDirty() || hooksProjectDirty();
}

function updateHooksDirtyDots() {
  const userBtn = document.getElementById('hook-scope-user');
  const projBtn = document.getElementById('hook-scope-project');
  if (userBtn) { userBtn.classList.toggle('dirty', hooksUserDirty()); }
  if (projBtn) { projBtn.classList.toggle('dirty', hooksProjectDirty()); }
}

function renderHooksWarnings() {
  const box = document.getElementById('hooks-warnings');
  if (!box) { return; }
  const warnings = (hooksState && Array.isArray(hooksState.warnings)) ? hooksState.warnings : [];
  if (hooksState && hooksState.repo && hooksState.repo.parseError) {
    warnings.push(hooksState.repo.parseError);
  }
  box.textContent = '';
  if (warnings.length === 0) {
    box.classList.add('hidden');
    return;
  }
  box.classList.remove('hidden');
  box.textContent = warnings.join(' · ');
}

function renderHooksProjects() {
  if (!hooksProjectSelect || !hooksState) { return; }
  const projects = Array.isArray(hooksState.projects) ? hooksState.projects : [];
  const opts = projects.length > 0
    ? projects.map((p) => ({
        value: p.root,
        label: p.trusted ? p.name : tf('{name} (untrusted)', { name: p.name })
      }))
    : [{ value: '', label: t('No open project') }];
  const selectedVal = hooksState.selectedProject || (projects[0] ? projects[0].root : '');
  hooksSelectedProject = selectedVal;
  hooksProjectSelect.setOptions(opts, selectedVal);
}

function entryForRef(scope, eventName, groupIndex, handlerIndex) {
  if (!hooksState || !Array.isArray(hooksState.entries)) { return null; }
  const wantedSuffix = ':' + snakeEventName(eventName) + ':' + groupIndex + ':' + handlerIndex;
  return hooksState.entries.find((e) => e.source === scope && typeof e.key === 'string' && e.key.endsWith(wantedSuffix)) || null;
}

function normalizeHookMatcher(raw) {
  const s = (raw || '').trim();
  return !s || s === '*' ? undefined : s;
}

function parseHookEntryKey(entry) {
  if (!entry || typeof entry.key !== 'string') { return null; }
  const parts = entry.key.split(':');
  if (parts.length < 4) { return null; }
  const handlerIndex = Number(parts[parts.length - 1]);
  const groupIndex = Number(parts[parts.length - 2]);
  const snakeEvent = parts[parts.length - 3];
  if (!Number.isInteger(groupIndex) || !Number.isInteger(handlerIndex)) { return null; }
  const prefix = parts.slice(0, parts.length - 3).join(':');
  return { prefix, snakeEvent, groupIndex, handlerIndex };
}

// 编辑期发生拆组、跨事件迁移或删除时，同步重映射内存中 entries 的组/处理器下标后缀，
// 防止列表禁用徽标与编辑器 Enabled 开关在保存前错位。
function remapHooksStateEntriesAfterEdit(scope, mapRef) {
  if (!hooksState || !Array.isArray(hooksState.entries)) { return; }
  const nextEntries = [];
  for (const entry of hooksState.entries) {
    if (!entry || entry.source !== scope) {
      nextEntries.push(entry);
      continue;
    }
    const parsed = parseHookEntryKey(entry);
    if (!parsed) {
      nextEntries.push(entry);
      continue;
    }
    const mapped = mapRef(parsed);
    if (!mapped) {
      continue;
    }
    const nextEventName = mapped.eventName || entry.eventName;
    const nextSnake = mapped.eventName ? snakeEventName(mapped.eventName) : parsed.snakeEvent;
    nextEntries.push(Object.assign({}, entry, {
      eventName: nextEventName,
      key: parsed.prefix + ':' + nextSnake + ':' + mapped.groupIndex + ':' + mapped.handlerIndex
    }));
  }
  hooksState.entries = nextEntries;
}

function snakeEventName(pascal) {
  return pascal.replace(/([A-Z])/g, (m, ch, idx) => (idx > 0 ? '_' : '') + ch.toLowerCase());
}

function handlerSummary(handler) {
  if (!handler || typeof handler !== 'object') { return ''; }
  if (handler.type === 'command') { return (handler.command || '').trim(); }
  if (handler.type === 'mcp_tool') { return (handler.server || '') + '/' + (handler.tool || ''); }
  return (handler.prompt || '').trim();
}

function renderHooksList() {
  const list = document.getElementById('hooks-list');
  if (!list) { return; }
  if (typeof clearSegmentList === 'function') {
    clearSegmentList(list);
  } else {
    list.textContent = '';
  }

  const file = activeDraftFile();
  if (!file || !file.hooks) {
    const empty = domEl('p', 'status', hooksActiveScope === 'repo' ? t('No .lx/hooks.json in repository.') : t('No hooks configured in this layer.'));
    list.appendChild(empty);
    return;
  }

  let totalCount = 0;
  for (const eventName of HOOK_EVENTS) {
    const groups = Array.isArray(file.hooks[eventName]) ? file.hooks[eventName] : [];
    if (groups.length === 0) { continue; }
    const heading = domEl('div', 'hooks-event-heading', eventName);
    list.appendChild(heading);
    groups.forEach((group, groupIndex) => {
      const handlers = Array.isArray(group.hooks) ? group.hooks : [];
      handlers.forEach((handler, handlerIndex) => {
        totalCount += 1;
        const resolved = entryForRef(hooksActiveScope, eventName, groupIndex, handlerIndex);
        const btn = domEl('button', 'nav-item');
        btn.type = 'button';
        const isActive = !hooksIsNew && hooksSelectedRef
          && hooksSelectedRef.scope === hooksActiveScope
          && hooksSelectedRef.eventName === eventName
          && hooksSelectedRef.groupIndex === groupIndex
          && hooksSelectedRef.handlerIndex === handlerIndex;
        btn.classList.toggle('selected', !!isActive);

        const title = domEl('span', 'nav-name', handlerSummary(handler) || t('(empty)'));
        btn.appendChild(title);

        let badgeText = handler.type || 'command';
        if (resolved) {
          if (resolved.source === 'repo' && resolved.trustStatus !== 'trusted') {
            badgeText = resolved.trustStatus === 'modified' ? t('modified') : t('untrusted');
          } else if (!resolved.enabled) {
            badgeText = t('disabled');
          }
        }
        const meta = domEl('span', 'tag', group.matcher ? (group.matcher + ' · ' + badgeText) : badgeText);
        btn.appendChild(meta);

        btn.onclick = () => selectHook(hooksActiveScope, eventName, groupIndex, handlerIndex);
        list.appendChild(btn);
      });
    });
  }

  if (totalCount === 0) {
    const empty = domEl('p', 'status', hooksActiveScope === 'repo' ? t('No .lx/hooks.json in repository.') : t('No hooks configured in this layer.'));
    list.appendChild(empty);
  }
  if (typeof syncSegmentPills === 'function') { syncSegmentPills(false); }
}

function updateHookFieldVisibility() {
  const ev = hooksEventSelect ? hooksEventSelect.value() : 'PreToolUse';
  const tp = hooksTypeSelect ? hooksTypeSelect.value() : 'command';

  if (typeof updateHookToolPickerVisibility === 'function') {
    updateHookToolPickerVisibility(ev, hooksActiveScope === 'repo');
  } else {
    const matcherEl = document.getElementById('hook-matcher');
    if (matcherEl) {
      matcherEl.disabled = !HOOK_MATCHER_EVENTS.has(ev) || hooksActiveScope === 'repo';
      if (!HOOK_MATCHER_EVENTS.has(ev)) { matcherEl.value = ''; }
    }
  }

  const cmdBox = document.getElementById('hook-fields-command');
  const mcpBox = document.getElementById('hook-fields-mcp');
  const llmBox = document.getElementById('hook-fields-llm');
  if (cmdBox) { cmdBox.classList.toggle('hidden', tp !== 'command'); }
  if (mcpBox) { mcpBox.classList.toggle('hidden', tp !== 'mcp_tool'); }
  if (llmBox) { llmBox.classList.toggle('hidden', tp !== 'prompt' && tp !== 'agent'); }

  const maxStepsWrap = document.getElementById('hook-max-steps-wrap');
  if (maxStepsWrap) { maxStepsWrap.classList.toggle('hidden', tp !== 'agent'); }

  const ctxWrap = document.getElementById('hook-context-limit-wrap');
  if (ctxWrap) {
    const showCtx = HOOK_CONTEXT_EVENTS.has(ev) && (tp === 'command' || tp === 'mcp_tool');
    ctxWrap.classList.toggle('hidden', !showCtx);
  }

  const asyncCmd = document.getElementById('hook-async-cmd');
  const asyncMcp = document.getElementById('hook-async-mcp');
  const noAsync = HOOK_NO_ASYNC_EVENTS.has(ev);
  if (asyncCmd) {
    asyncCmd.disabled = noAsync || hooksActiveScope === 'repo';
    if (noAsync) { asyncCmd.checked = false; }
  }
  if (asyncMcp) {
    asyncMcp.disabled = noAsync || hooksActiveScope === 'repo';
    if (noAsync) { asyncMcp.checked = false; }
  }

  if (hooksOnFailureSelect && HOOK_NO_BLOCK_EVENTS.has(ev)) {
    hooksOnFailureSelect.setValue('continue');
  }
}

function setEditorReadOnly(readOnly) {
  const ids = [
    'hook-matcher', 'hook-command', 'hook-command-windows', 'hook-async-cmd',
    'hook-mcp-server', 'hook-mcp-tool', 'hook-mcp-input', 'hook-async-mcp',
    'hook-llm-prompt', 'hook-llm-model', 'hook-max-steps', 'hook-timeout',
    'hook-status-message', 'hook-context-limit'
  ];
  for (const id of ids) {
    const el = document.getElementById(id);
    if (el) { el.disabled = readOnly; }
  }
  if (hooksEventSelect && typeof hooksEventSelect.setDisabled === 'function') {
    hooksEventSelect.setDisabled(readOnly);
  }
  if (hooksTypeSelect && typeof hooksTypeSelect.setDisabled === 'function') {
    hooksTypeSelect.setDisabled(readOnly);
  }
  if (hooksOnFailureSelect && typeof hooksOnFailureSelect.setDisabled === 'function') {
    hooksOnFailureSelect.setDisabled(readOnly);
  }
  const delBtn = document.getElementById('hook-delete-btn');
  const valBtn = document.getElementById('hook-validate-btn');
  const note = document.getElementById('hook-readonly-note');
  if (delBtn) { delBtn.classList.toggle('hidden', readOnly || hooksIsNew); }
  if (valBtn) { valBtn.classList.toggle('hidden', readOnly); }
  if (note) { note.classList.toggle('hidden', !readOnly); }
}

function populateHookEditor(eventName, matcher, handler, resolved) {
  document.getElementById('hook-empty').classList.add('hidden');
  document.getElementById('hook-editor').classList.remove('hidden');
  document.getElementById('hook-validate-result').textContent = '';

  const isRepo = hooksActiveScope === 'repo';
  document.getElementById('hook-editor-title').textContent = hooksIsNew
    ? t('New hook')
    : (isRepo ? tf('Inspect Hook · {event}', { event: eventName }) : tf('Edit Hook · {event}', { event: eventName }));

  if (hooksEventSelect) { hooksEventSelect.setValue(eventName); }
  if (hooksTypeSelect) { hooksTypeSelect.setValue(handler.type || 'command'); }
  document.getElementById('hook-matcher').value = matcher || '';

  const enabledEl = document.getElementById('hook-enabled');
  if (enabledEl) {
    enabledEl.checked = resolved ? !!resolved.enabled : true;
    enabledEl.disabled = hooksIsNew || !resolved;
    enabledEl.onchange = () => {
      const current = hooksSelectedRef
        ? entryForRef(
            hooksSelectedRef.scope,
            hooksSelectedRef.eventName,
            hooksSelectedRef.groupIndex,
            hooksSelectedRef.handlerIndex
          )
        : resolved;
      if (current) { toggleHookEnabled(current.key, enabledEl.checked); }
    };
  }

  const trustBadge = document.getElementById('hook-trust-badge');
  const trustBtn = document.getElementById('hook-trust-btn');
  if (trustBadge && trustBtn) {
    if (isRepo && resolved) {
      trustBadge.classList.remove('hidden', 'ok', 'warn', 'err');
      trustBtn.classList.remove('hidden');
      if (resolved.trustStatus === 'trusted') {
        trustBadge.classList.add('ok');
        trustBadge.textContent = t('Trusted');
        trustBtn.textContent = t('Revoke Trust');
      } else if (resolved.trustStatus === 'modified') {
        trustBadge.classList.add('err');
        trustBadge.textContent = t('Modified (Untrusted)');
        trustBtn.textContent = t('Approve Trust');
      } else {
        trustBadge.classList.add('warn');
        trustBadge.textContent = t('Untrusted');
        trustBtn.textContent = t('Approve Trust');
      }
    } else {
      trustBadge.classList.add('hidden');
      trustBtn.classList.add('hidden');
    }
  }

  document.getElementById('hook-command').value = handler.command || '';
  document.getElementById('hook-command-windows').value = handler.commandWindows || '';
  document.getElementById('hook-async-cmd').checked = !!handler.async;

  document.getElementById('hook-mcp-server').value = handler.server || '';
  document.getElementById('hook-mcp-tool').value = handler.tool || '';
  document.getElementById('hook-mcp-input').value = handler.input ? JSON.stringify(handler.input, null, 2) : '{}';
  document.getElementById('hook-async-mcp').checked = !!handler.async;

  document.getElementById('hook-llm-prompt').value = handler.prompt || '';
  document.getElementById('hook-llm-model').value = handler.model || '';
  document.getElementById('hook-max-steps').value = handler.maxSteps != null ? String(handler.maxSteps) : '10';

  document.getElementById('hook-timeout').value = handler.timeout != null ? String(handler.timeout) : '';
  if (hooksOnFailureSelect) { hooksOnFailureSelect.setValue(handler.onFailure || 'continue'); }
  document.getElementById('hook-status-message').value = handler.statusMessage || '';
  document.getElementById('hook-context-limit').value = handler.additionalContextLimit != null ? String(handler.additionalContextLimit) : '';

  setEditorReadOnly(isRepo);
  if (typeof syncHookToolPickerFromEditor === 'function') {
    syncHookToolPickerFromEditor(eventName, matcher || '', isRepo);
  }
  updateHookFieldVisibility();
}

function selectHook(scope, eventName, groupIndex, handlerIndex) {
  hooksIsNew = false;
  hooksSelectedRef = { scope, eventName, groupIndex, handlerIndex };
  const file = activeDraftFile();
  const group = file && file.hooks && file.hooks[eventName] ? file.hooks[eventName][groupIndex] : null;
  const handler = group && Array.isArray(group.hooks) ? group.hooks[handlerIndex] : null;
  if (!handler) {
    hideHookEditor();
    return;
  }
  const resolved = entryForRef(scope, eventName, groupIndex, handlerIndex);
  populateHookEditor(eventName, group.matcher || '', handler, resolved);
  renderHooksList();
}

function newHook() {
  if (hooksActiveScope === 'repo') { return; }
  if (hooksActiveScope === 'project_local' && !hooksSelectedProject) {
    showToast(t('Select a trusted project first'), 'error');
    return;
  }
  const file = activeDraftFile();
  if (!file) { return; }
  const ev = 'PreToolUse';
  if (!Array.isArray(file.hooks[ev])) { file.hooks[ev] = []; }
  const handler = { type: 'command', command: '' };
  file.hooks[ev].push({ hooks: [handler] });
  const groupIndex = file.hooks[ev].length - 1;
  hooksIsNew = false;
  hooksSelectedRef = { scope: hooksActiveScope, eventName: ev, groupIndex, handlerIndex: 0 };
  populateHookEditor(ev, '', handler, null);
  renderHooksList();
  refreshActionBars();
}

function hideHookEditor() {
  hooksSelectedRef = null;
  hooksIsNew = false;
  document.getElementById('hook-editor').classList.add('hidden');
  document.getElementById('hook-empty').classList.remove('hidden');
  renderHooksList();
}

function readHandlerFromEditor() {
  const tp = hooksTypeSelect ? hooksTypeSelect.value() : 'command';
  const timeoutRaw = (document.getElementById('hook-timeout').value || '').trim();
  const timeout = timeoutRaw ? Number(timeoutRaw) : null;
  const onFailure = hooksOnFailureSelect ? hooksOnFailureSelect.value() : 'continue';
  const statusMsg = (document.getElementById('hook-status-message').value || '').trim();
  const ctxRaw = (document.getElementById('hook-context-limit').value || '').trim();
  const ctxLimit = ctxRaw !== '' ? Number(ctxRaw) : null;

  let handler;
  if (tp === 'command') {
    handler = {
      type: 'command',
      command: document.getElementById('hook-command').value || ''
    };
    const win = (document.getElementById('hook-command-windows').value || '').trim();
    if (win) { handler.commandWindows = win; }
    if (document.getElementById('hook-async-cmd').checked) { handler.async = true; }
    if (ctxLimit !== null && Number.isInteger(ctxLimit) && ctxLimit >= 0) {
      handler.additionalContextLimit = ctxLimit;
    }
  } else if (tp === 'mcp_tool') {
    let parsedInput = {};
    const rawJson = (document.getElementById('hook-mcp-input').value || '').trim();
    if (rawJson) {
      try {
        const obj = JSON.parse(rawJson);
        if (obj && typeof obj === 'object' && !Array.isArray(obj)) {
          parsedInput = obj;
        }
      } catch (_err) {
        parsedInput = {};
      }
    }
    handler = {
      type: 'mcp_tool',
      server: (document.getElementById('hook-mcp-server').value || '').trim(),
      tool: (document.getElementById('hook-mcp-tool').value || '').trim(),
      input: parsedInput
    };
    if (document.getElementById('hook-async-mcp').checked) { handler.async = true; }
    if (ctxLimit !== null && Number.isInteger(ctxLimit) && ctxLimit >= 0) {
      handler.additionalContextLimit = ctxLimit;
    }
  } else if (tp === 'prompt') {
    handler = {
      type: 'prompt',
      prompt: document.getElementById('hook-llm-prompt').value || ''
    };
    const model = (document.getElementById('hook-llm-model').value || '').trim();
    if (model) { handler.model = model; }
  } else {
    const stepsRaw = (document.getElementById('hook-max-steps').value || '').trim();
    const maxSteps = stepsRaw ? Number(stepsRaw) : null;
    handler = {
      type: 'agent',
      prompt: document.getElementById('hook-llm-prompt').value || ''
    };
    const model = (document.getElementById('hook-llm-model').value || '').trim();
    if (model) { handler.model = model; }
    if (maxSteps !== null && Number.isInteger(maxSteps) && maxSteps > 0) {
      handler.maxSteps = maxSteps;
    }
  }

  if (timeout !== null && Number.isInteger(timeout) && timeout > 0) {
    handler.timeout = timeout;
  }
  if (onFailure === 'block') { handler.onFailure = 'block'; }
  if (statusMsg) { handler.statusMessage = statusMsg; }
  return handler;
}

function syncHookEditorToDraft() {
  if (!hooksSelectedRef || hooksActiveScope === 'repo') { return; }
  const file = activeDraftFile();
  if (!file || !file.hooks) { return; }

  const nextEvent = hooksEventSelect ? hooksEventSelect.value() : hooksSelectedRef.eventName;
  const rawMatcher = (document.getElementById('hook-matcher').value || '').trim();
  const nextMatcher = HOOK_MATCHER_EVENTS.has(nextEvent) ? normalizeHookMatcher(rawMatcher) : undefined;
  const nextHandler = readHandlerFromEditor();

  const prevEvent = hooksSelectedRef.eventName;
  const prevGroupIdx = hooksSelectedRef.groupIndex;
  const prevHandlerIdx = hooksSelectedRef.handlerIndex;

  if (nextEvent !== prevEvent) {
    const oldGroups = file.hooks[prevEvent];
    let oldGroupRemoved = false;
    if (oldGroups && oldGroups[prevGroupIdx]) {
      oldGroups[prevGroupIdx].hooks.splice(prevHandlerIdx, 1);
      if (oldGroups[prevGroupIdx].hooks.length === 0) {
        oldGroups.splice(prevGroupIdx, 1);
        oldGroupRemoved = true;
      }
      if (oldGroups.length === 0) { delete file.hooks[prevEvent]; }
    }
    if (!Array.isArray(file.hooks[nextEvent])) { file.hooks[nextEvent] = []; }
    const newGroup = nextMatcher ? { matcher: nextMatcher, hooks: [nextHandler] } : { hooks: [nextHandler] };
    file.hooks[nextEvent].push(newGroup);
    const destGroupIdx = file.hooks[nextEvent].length - 1;
    const prevSnake = snakeEventName(prevEvent);
    remapHooksStateEntriesAfterEdit(hooksActiveScope, ({ snakeEvent, groupIndex, handlerIndex }) => {
      if (snakeEvent !== prevSnake) { return { groupIndex, handlerIndex }; }
      if (groupIndex === prevGroupIdx && handlerIndex === prevHandlerIdx) {
        return { eventName: nextEvent, groupIndex: destGroupIdx, handlerIndex: 0 };
      }
      if (oldGroupRemoved) {
        return groupIndex > prevGroupIdx
          ? { groupIndex: groupIndex - 1, handlerIndex }
          : { groupIndex, handlerIndex };
      }
      if (groupIndex === prevGroupIdx && handlerIndex > prevHandlerIdx) {
        return { groupIndex, handlerIndex: handlerIndex - 1 };
      }
      return { groupIndex, handlerIndex };
    });
    hooksSelectedRef = {
      scope: hooksActiveScope,
      eventName: nextEvent,
      groupIndex: destGroupIdx,
      handlerIndex: 0
    };
    document.getElementById('hook-editor-title').textContent = tf('Edit Hook · {event}', { event: nextEvent });
  } else if (file.hooks[prevEvent] && file.hooks[prevEvent][prevGroupIdx]) {
    const group = file.hooks[prevEvent][prevGroupIdx];
    const prevMatcher = normalizeHookMatcher(group.matcher);
    if (nextMatcher !== prevMatcher && Array.isArray(group.hooks) && group.hooks.length > 1) {
      // 多 handler 共享同一个 MatcherGroup 时，修改当前条目 matcher 必须拆出新组，
      // 避免连带修改同组其他 Hook 的目标工具。
      group.hooks.splice(prevHandlerIdx, 1);
      const newGroup = nextMatcher ? { matcher: nextMatcher, hooks: [nextHandler] } : { hooks: [nextHandler] };
      file.hooks[prevEvent].splice(prevGroupIdx + 1, 0, newGroup);
      const eventSnake = snakeEventName(prevEvent);
      remapHooksStateEntriesAfterEdit(hooksActiveScope, ({ snakeEvent, groupIndex, handlerIndex }) => {
        if (snakeEvent !== eventSnake) { return { groupIndex, handlerIndex }; }
        if (groupIndex === prevGroupIdx) {
          if (handlerIndex === prevHandlerIdx) {
            return { groupIndex: prevGroupIdx + 1, handlerIndex: 0 };
          }
          if (handlerIndex > prevHandlerIdx) {
            return { groupIndex: prevGroupIdx, handlerIndex: handlerIndex - 1 };
          }
          return { groupIndex, handlerIndex };
        }
        if (groupIndex > prevGroupIdx) {
          return { groupIndex: groupIndex + 1, handlerIndex };
        }
        return { groupIndex, handlerIndex };
      });
      hooksSelectedRef = {
        scope: hooksActiveScope,
        eventName: prevEvent,
        groupIndex: prevGroupIdx + 1,
        handlerIndex: 0
      };
    } else {
      if (nextMatcher) {
        group.matcher = nextMatcher;
      } else {
        delete group.matcher;
      }
      group.hooks[prevHandlerIdx] = nextHandler;
    }
  }
  renderHooksList();
  refreshActionBars();
}

function deleteSelectedHook() {
  if (!hooksSelectedRef || hooksActiveScope === 'repo') { return; }
  const file = activeDraftFile();
  if (!file || !file.hooks) { return; }
  const { scope, eventName, groupIndex, handlerIndex } = hooksSelectedRef;
  const groups = file.hooks[eventName];
  if (groups && groups[groupIndex]) {
    groups[groupIndex].hooks.splice(handlerIndex, 1);
    const groupRemoved = groups[groupIndex].hooks.length === 0;
    if (groupRemoved) { groups.splice(groupIndex, 1); }
    if (groups.length === 0) { delete file.hooks[eventName]; }
    const eventSnake = snakeEventName(eventName);
    remapHooksStateEntriesAfterEdit(scope, ({ snakeEvent, groupIndex: gIdx, handlerIndex: hIdx }) => {
      if (snakeEvent !== eventSnake) { return { groupIndex: gIdx, handlerIndex: hIdx }; }
      if (gIdx === groupIndex && hIdx === handlerIndex) {
        return null;
      }
      if (groupRemoved) {
        return gIdx > groupIndex
          ? { groupIndex: gIdx - 1, handlerIndex: hIdx }
          : { groupIndex: gIdx, handlerIndex: hIdx };
      }
      if (gIdx === groupIndex && hIdx > handlerIndex) {
        return { groupIndex: gIdx, handlerIndex: hIdx - 1 };
      }
      return { groupIndex: gIdx, handlerIndex: hIdx };
    });
  }
  hideHookEditor();
  refreshActionBars();
}

async function validateHooksDraft() {
  const file = activeDraftFile();
  if (!file) { return true; }
  const resultEl = document.getElementById('hook-validate-result');
  try {
    const res = await api('/api/hooks/validate', {
      method: 'POST',
      body: JSON.stringify(file)
    });
    if (res && res.valid) {
      if (resultEl) {
        resultEl.className = 'status ok';
        resultEl.textContent = t('Hook configuration is valid');
      }
      return true;
    }
    const msgs = (res && Array.isArray(res.errors)) ? res.errors.join('; ') : t('Validation failed');
    if (resultEl) {
      resultEl.className = 'status error';
      resultEl.textContent = msgs;
    }
    return false;
  } catch (error) {
    if (resultEl) {
      resultEl.className = 'status error';
      resultEl.textContent = error.message;
    }
    return false;
  }
}

async function toggleHookEnabled(key, enabled) {
  try {
    await api('/api/hooks/toggle', {
      method: 'POST',
      body: JSON.stringify({ key, enabled })
    });
    showToast(enabled ? t('Hook enabled') : t('Hook disabled'), 'ok');
    await loadHooks(true);
  } catch (error) {
    showToast(error.message, 'error');
  }
}

async function toggleSelectedHookTrust() {
  if (!hooksSelectedRef || hooksActiveScope !== 'repo') { return; }
  const resolved = entryForRef(
    hooksSelectedRef.scope,
    hooksSelectedRef.eventName,
    hooksSelectedRef.groupIndex,
    hooksSelectedRef.handlerIndex
  );
  if (!resolved) { return; }
  const approve = resolved.trustStatus !== 'trusted';
  try {
    await api('/api/hooks/trust', {
      method: 'POST',
      body: JSON.stringify({
        key: resolved.key,
        trusted_hash: approve ? resolved.contentHash : null
      })
    });
    showToast(approve ? t('Repository hook approved') : t('Repository hook trust revoked'), 'ok');
    await loadHooks(true);
  } catch (error) {
    showToast(error.message, 'error');
  }
}

function resetHooks() {
  if (hooksUserBaseline) { hooksUserDraft = cloneHooksFile(hooksUserBaseline); }
  if (hooksProjectBaseline) { hooksProjectDraft = cloneHooksFile(hooksProjectBaseline); }
  if (hooksState && Array.isArray(hooksEntriesBaseline)) {
    hooksState.entries = JSON.parse(JSON.stringify(hooksEntriesBaseline));
  }
  hideHookEditor();
  renderHooksList();
  refreshActionBars();
}

async function saveHooks() {
  syncHookEditorToDraft();
  try {
    if (hooksUserDirty()) {
      await api('/api/hooks/user', {
        method: 'PUT',
        body: JSON.stringify(hooksUserDraft)
      });
      hooksUserBaseline = cloneHooksFile(hooksUserDraft);
    }
    if (hooksProjectDirty()) {
      if (!hooksSelectedProject) {
        throw new Error(t('No project selected for Project Local hooks'));
      }
      await api('/api/hooks/project?project=' + encodeURIComponent(hooksSelectedProject), {
        method: 'PUT',
        body: JSON.stringify(hooksProjectDraft)
      });
      hooksProjectBaseline = cloneHooksFile(hooksProjectDraft);
    }
    showToast(t('Hooks settings saved'), 'ok');
    await loadHooks(true);
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}

async function loadHooks(force, opts) {
  if (hooksState && !force) { return; }
  const preserveDrafts = !!(opts && opts.preserveDrafts);
  if (force && !preserveDrafts && hooksDirty() && !(opts && opts.skipConfirm)) {
    if (!confirm(t('Discard unsaved changes?'))) { return; }
  }
  const statusEl = document.getElementById('hooks-status');
  hooksLoadError = '';
  if (statusEl) { statusEl.textContent = t('Loading…'); }
  try {
    const query = hooksSelectedProject ? ('?project=' + encodeURIComponent(hooksSelectedProject)) : '';
    const payload = await api('/api/hooks' + query);
    hooksState = payload;
    hooksEntriesBaseline = Array.isArray(payload.entries)
      ? JSON.parse(JSON.stringify(payload.entries))
      : [];
    if (!preserveDrafts) {
      hooksUserBaseline = cloneHooksFile(payload.user);
      hooksUserDraft = cloneHooksFile(payload.user);
      hooksProjectBaseline = cloneHooksFile(payload.projectLocal);
      hooksProjectDraft = cloneHooksFile(payload.projectLocal);
    }
    renderHooksProjects();
    renderHooksWarnings();
    syncScopeTabButtons();
    renderHooksList();
    if (hooksSelectedRef) {
      selectHook(
        hooksSelectedRef.scope,
        hooksSelectedRef.eventName,
        hooksSelectedRef.groupIndex,
        hooksSelectedRef.handlerIndex
      );
    }
    if (statusEl) {
      const count = Array.isArray(payload.entries) ? payload.entries.length : 0;
      statusEl.textContent = tf('{n} hook(s)', { n: count });
    }
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
  } catch (error) {
    hooksLoadError = error.message;
    if (statusEl) { statusEl.textContent = error.message; }
    showToast(error.message, 'error');
  }
}

initHooksSelects();

onWebLangChange(() => {
  if (hooksTypeSelect && typeof hooksTypeSelect.setOptions === 'function') {
    hooksTypeSelect.setOptions(hookTypeOptions(), hooksTypeSelect.value());
  }
  if (hooksOnFailureSelect && typeof hooksOnFailureSelect.setOptions === 'function') {
    hooksOnFailureSelect.setOptions(hookOnFailureOptions(), hooksOnFailureSelect.value());
  }
  if (!hooksState) {
    const statusEl = document.getElementById('hooks-status');
    if (statusEl && !hooksLoadError) { statusEl.textContent = t('Loading…'); }
    return;
  }
  renderHooksProjects();
  renderHooksList();
  const editorEl = document.getElementById('hook-editor');
  if (editorEl && !editorEl.classList.contains('hidden') && typeof updateHookToolPickerVisibility === 'function') {
    const ev = hooksEventSelect ? hooksEventSelect.value() : 'PreToolUse';
    updateHookToolPickerVisibility(ev, hooksActiveScope === 'repo');
  }
  const statusEl = document.getElementById('hooks-status');
  if (statusEl && !hooksLoadError) {
    const count = Array.isArray(hooksState.entries) ? hooksState.entries.length : 0;
    statusEl.textContent = tf('{n} hook(s)', { n: count });
  }
});

actionBars.hooks = createActionBar('actions-hooks', {
  isDirty: hooksDirty,
  save: saveHooks,
  reset: resetHooks
});

// ===== Runtime Hooks 工具选择器组件 =====
// 负责 PreToolUse / PostToolUse / PermissionRequest 三态模式切换、内置与 MCP 工具芯片渲染及反向解析。

const HOOK_TOOL_MATCHER_EVENTS = new Set([
  'PreToolUse', 'PostToolUse', 'PermissionRequest'
]);

const HOOK_NON_TOOL_PLACEHOLDERS = {
  SessionStart: 'startup|resume|clear|compact|fork',
  SessionEnd: 'clear|logout|prompt_input_exit|other',
  PreCompact: 'manual|auto',
  PostCompact: 'manual|auto',
  SubagentStart: 'explorer|executor|monitor|reviewer',
  SubagentStop: 'explorer|executor|monitor|reviewer'
};

const HOOK_TOOL_CATEGORY_ORDER = [
  'files', 'shell', 'workspace', 'subagent', 'web', 'hybrid', 'other'
];

const HOOK_TOOL_CATEGORY_LABELS = {
  files: 'Files',
  shell: 'Shell',
  workspace: 'Workspace',
  subagent: 'Subagents',
  web: 'Web',
  hybrid: 'Hybrid',
  other: 'Other'
};

let hookToolsMode = 'all'; // 'all' | 'tools' | 'regex'
let hookToolsSelected = new Set();
let hookToolsFilter = '';
let hookToolsReadOnly = false;
let hookToolsMappedAliases = [];
let hookToolsBound = false;

function isHookToolMatcherEvent(eventName) {
  return HOOK_TOOL_MATCHER_EVENTS.has(eventName);
}

function getAvailableHookTools() {
  const raw = hooksState && hooksState.availableTools && typeof hooksState.availableTools === 'object'
    ? hooksState.availableTools
    : null;
  return {
    builtin: raw && Array.isArray(raw.builtin) ? raw.builtin : [],
    mcpServers: raw && Array.isArray(raw.mcpServers) ? raw.mcpServers : [],
    mcpTools: raw && Array.isArray(raw.mcpTools) ? raw.mcpTools : []
  };
}

function buildHookToolLookups() {
  const catalog = getAvailableHookTools();
  const canonicalSet = new Set();
  const aliasToCanonical = new Map();
  for (const item of catalog.builtin) {
    if (!item || !item.name) { continue; }
    canonicalSet.add(item.name);
    if (Array.isArray(item.aliases)) {
      for (const alias of item.aliases) {
        if (!aliasToCanonical.has(alias)) {
          aliasToCanonical.set(alias, []);
        }
        aliasToCanonical.get(alias).push(item.name);
      }
    }
  }
  const serverWildcards = new Set();
  for (const server of catalog.mcpServers) {
    if (typeof server === 'string' && server.trim()) {
      serverWildcards.add('mcp__' + server.trim() + '__.*');
    }
  }
  for (const tool of catalog.mcpTools) {
    if (tool && tool.name) {
      canonicalSet.add(tool.name);
    }
  }
  return { catalog, canonicalSet, aliasToCanonical, serverWildcards };
}

function parseHookMatcherToPicker(rawMatcher) {
  const trimmed = (rawMatcher || '').trim();
  if (!trimmed || trimmed === '*') {
    return { mode: 'all', selected: new Set(), mappedAliases: [] };
  }
  const { canonicalSet, aliasToCanonical, serverWildcards } = buildHookToolLookups();
  const tokens = trimmed.split('|').map((s) => s.trim()).filter(Boolean);
  if (tokens.length === 0) {
    return { mode: 'all', selected: new Set(), mappedAliases: [] };
  }
  const selected = new Set();
  const mappedAliases = [];
  const exactTokenRe = /^[A-Za-z0-9_-]+$/;

  for (const token of tokens) {
    if (serverWildcards.has(token)) {
      selected.add(token);
      continue;
    }
    if (!exactTokenRe.test(token)) {
      return { mode: 'regex', selected: new Set(), mappedAliases: [] };
    }
    if (canonicalSet.has(token)) {
      selected.add(token);
      continue;
    }
    if (aliasToCanonical.has(token)) {
      for (const canonical of aliasToCanonical.get(token)) {
        selected.add(canonical);
      }
      mappedAliases.push(token);
      continue;
    }
    return { mode: 'regex', selected: new Set(), mappedAliases: [] };
  }
  return { mode: 'tools', selected, mappedAliases };
}

function serializeHookToolSelection(selectedSet) {
  return Array.from(selectedSet)
    .map((item) => item.trim())
    .filter(Boolean)
    .sort()
    .join('|');
}

function initHookToolsPicker() {
  if (hookToolsBound) { return; }
  hookToolsBound = true;
  for (const [id, mode] of [
    ['hook-matcher-mode-all', 'all'],
    ['hook-matcher-mode-tools', 'tools'],
    ['hook-matcher-mode-regex', 'regex']
  ]) {
    const btn = document.getElementById(id);
    if (btn) {
      btn.addEventListener('click', () => setHookToolsMode(mode));
    }
  }
  const filterEl = document.getElementById('hook-tools-filter');
  if (filterEl) {
    filterEl.addEventListener('input', () => {
      if (hookToolsReadOnly) { return; }
      hookToolsFilter = filterEl.value || '';
      renderHookToolChips();
    });
  }
  const clearBtn = document.getElementById('hook-tools-clear');
  if (clearBtn) {
    clearBtn.addEventListener('click', () => {
      if (hookToolsReadOnly) { return; }
      hookToolsSelected.clear();
      hookToolsMappedAliases = [];
      const matcherEl = document.getElementById('hook-matcher');
      if (matcherEl) { matcherEl.value = ''; }
      renderHookToolPickerState();
      if (typeof syncHookEditorToDraft === 'function') { syncHookEditorToDraft(); }
    });
  }
}

function setHookToolsMode(nextMode) {
  if (hookToolsReadOnly || hookToolsMode === nextMode) { return; }
  hookToolsMode = nextMode;
  hookToolsMappedAliases = [];
  const matcherEl = document.getElementById('hook-matcher');
  if (matcherEl) {
    if (nextMode === 'all') {
      matcherEl.value = '*';
    } else if (nextMode === 'tools') {
      matcherEl.value = serializeHookToolSelection(hookToolsSelected);
    }
  }
  renderHookToolPickerState();
  if (typeof syncHookEditorToDraft === 'function') { syncHookEditorToDraft(); }
}

function syncHookToolPickerFromEditor(eventName, rawMatcher, readOnly) {
  initHookToolsPicker();
  hookToolsReadOnly = !!readOnly;
  hookToolsFilter = '';
  const filterEl = document.getElementById('hook-tools-filter');
  if (filterEl) { filterEl.value = ''; }

  if (!isHookToolMatcherEvent(eventName)) {
    hookToolsMode = 'regex';
    hookToolsSelected = new Set();
    hookToolsMappedAliases = [];
    updateHookToolPickerVisibility(eventName, readOnly);
    return;
  }

  const parsed = parseHookMatcherToPicker(rawMatcher);
  hookToolsMode = parsed.mode;
  hookToolsSelected = parsed.selected;
  hookToolsMappedAliases = parsed.mappedAliases;
  updateHookToolPickerVisibility(eventName, readOnly);
}

function updateHookToolPickerVisibility(eventName, readOnly) {
  hookToolsReadOnly = !!readOnly;
  const pickerEl = document.getElementById('hook-tool-picker');
  const matcherEl = document.getElementById('hook-matcher');
  const labelEl = document.getElementById('hook-matcher-label');
  const isToolEvent = isHookToolMatcherEvent(eventName);
  const supportsMatcher = typeof HOOK_MATCHER_EVENTS !== 'undefined' && HOOK_MATCHER_EVENTS.has(eventName);

  if (labelEl) {
    labelEl.textContent = isToolEvent ? t('Target tools') : t('Target tools / Matcher');
  }
  if (pickerEl) {
    pickerEl.classList.toggle('hidden', !isToolEvent);
  }
  const filterEl = document.getElementById('hook-tools-filter');
  if (filterEl) {
    filterEl.disabled = hookToolsReadOnly;
  }
  if (matcherEl) {
    const showInput = !isToolEvent || hookToolsMode === 'regex';
    matcherEl.classList.toggle('hidden', !showInput);
    matcherEl.disabled = !supportsMatcher || hookToolsReadOnly;
    if (!supportsMatcher) {
      matcherEl.value = '';
      matcherEl.placeholder = t('Not used for this event');
    } else if (isToolEvent) {
      matcherEl.placeholder = t('e.g. ^mcp__github__.* or Bash|exec_command');
    } else {
      matcherEl.placeholder = HOOK_NON_TOOL_PLACEHOLDERS[eventName] || t('e.g. Bash|exec_command or *');
    }
  }

  if (isToolEvent) {
    renderHookToolPickerState();
  }
}

function renderHookToolPickerState() {
  const modeButtons = [
    ['hook-matcher-mode-all', 'all'],
    ['hook-matcher-mode-tools', 'tools'],
    ['hook-matcher-mode-regex', 'regex']
  ];
  for (const [id, mode] of modeButtons) {
    const btn = document.getElementById(id);
    if (!btn) { continue; }
    const active = hookToolsMode === mode;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-selected', active ? 'true' : 'false');
    btn.disabled = hookToolsReadOnly;
  }

  const panelEl = document.getElementById('hook-tools-panel');
  if (panelEl) {
    panelEl.classList.toggle('hidden', hookToolsMode !== 'tools');
  }
  const filterEl = document.getElementById('hook-tools-filter');
  if (filterEl) {
    filterEl.disabled = hookToolsReadOnly;
  }
  const matcherEl = document.getElementById('hook-matcher');
  if (matcherEl) {
    const ev = hooksEventSelect ? hooksEventSelect.value() : 'PreToolUse';
    const showInput = !isHookToolMatcherEvent(ev) || hookToolsMode === 'regex';
    matcherEl.classList.toggle('hidden', !showInput);
  }

  if (hookToolsMode === 'tools') {
    renderHookToolChips();
  }
  if (typeof syncSegmentPills === 'function') { syncSegmentPills(false); }
}

function toggleHookToolChip(toolPattern) {
  if (hookToolsReadOnly) { return; }
  if (hookToolsSelected.has(toolPattern)) {
    hookToolsSelected.delete(toolPattern);
  } else {
    hookToolsSelected.add(toolPattern);
  }
  hookToolsMappedAliases = [];
  const matcherEl = document.getElementById('hook-matcher');
  if (matcherEl) {
    matcherEl.value = serializeHookToolSelection(hookToolsSelected);
  }
  renderHookToolPickerState();
  if (typeof syncHookEditorToDraft === 'function') { syncHookEditorToDraft(); }
}

function appendToolChip(container, value, labelText, titleText) {
  const selected = hookToolsSelected.has(value);
  const chip = domEl('button', 'hooks-tool-chip' + (selected ? ' selected' : ''), labelText);
  chip.type = 'button';
  chip.setAttribute('aria-pressed', selected ? 'true' : 'false');
  chip.disabled = hookToolsReadOnly;
  if (titleText) { chip.title = titleText; }
  chip.addEventListener('click', () => toggleHookToolChip(value));
  container.appendChild(chip);
}

function renderHookToolChips() {
  const chipsHost = document.getElementById('hook-tools-chips');
  const countEl = document.getElementById('hook-tools-count');
  const clearBtn = document.getElementById('hook-tools-clear');
  const emptyHint = document.getElementById('hook-tools-empty-hint');
  const aliasHint = document.getElementById('hook-tools-alias-hint');
  if (!chipsHost) { return; }

  chipsHost.textContent = '';
  const catalog = getAvailableHookTools();
  const query = hookToolsFilter.trim().toLowerCase();
  const matchesFilter = (haystack) => !query || haystack.toLowerCase().includes(query);

  let renderedGroups = 0;
  for (const cat of HOOK_TOOL_CATEGORY_ORDER) {
    const items = catalog.builtin.filter((tool) => {
      if (!tool || tool.category !== cat) { return false; }
      const aliasStr = Array.isArray(tool.aliases) ? tool.aliases.join(' ') : '';
      return matchesFilter(tool.name + ' ' + aliasStr + ' ' + cat);
    });
    if (items.length === 0) { continue; }
    renderedGroups += 1;

    const groupEl = domEl('div', 'hooks-tools-group');
    groupEl.appendChild(domEl('span', 'hooks-tools-group-label', t(HOOK_TOOL_CATEGORY_LABELS[cat] || cat)));
    const rowEl = domEl('div', 'hooks-tools-chips-row');
    for (const tool of items) {
      const titleText = Array.isArray(tool.aliases) && tool.aliases.length > 0
        ? tf('Aliases: {aliases}', { aliases: tool.aliases.join(', ') })
        : '';
      appendToolChip(rowEl, tool.name, tool.name, titleText);
    }
    groupEl.appendChild(rowEl);
    chipsHost.appendChild(groupEl);
  }

  // MCP 服务器通配与具体工具分组。
  const mcpItems = [];
  const seenMcp = new Set();
  for (const server of catalog.mcpServers) {
    const wildcard = 'mcp__' + server + '__.*';
    if (!seenMcp.has(wildcard) && matchesFilter(wildcard + ' ' + server + ' mcp')) {
      seenMcp.add(wildcard);
      mcpItems.push({ value: wildcard, label: server + ' (*)', title: wildcard });
    }
  }
  for (const tool of catalog.mcpTools) {
    if (!tool || !tool.name || seenMcp.has(tool.name)) { continue; }
    if (matchesFilter(tool.name + ' ' + (tool.server || '') + ' ' + (tool.tool || '') + ' mcp')) {
      seenMcp.add(tool.name);
      mcpItems.push({ value: tool.name, label: tool.name, title: tool.name });
    }
  }
  if (mcpItems.length > 0) {
    renderedGroups += 1;
    const mcpGroup = domEl('div', 'hooks-tools-group');
    mcpGroup.appendChild(domEl('span', 'hooks-tools-group-label', t('MCP')));
    const rowEl = domEl('div', 'hooks-tools-chips-row');
    for (const item of mcpItems) {
      appendToolChip(rowEl, item.value, item.label, item.title);
    }
    mcpGroup.appendChild(rowEl);
    chipsHost.appendChild(mcpGroup);
  }

  if (renderedGroups === 0) {
    chipsHost.appendChild(domEl('p', 'status', t('No matching tools')));
  }

  if (countEl) {
    countEl.textContent = hookToolsSelected.size > 0
      ? tf('{n} selected', { n: hookToolsSelected.size })
      : '';
  }
  if (clearBtn) {
    clearBtn.disabled = hookToolsReadOnly || hookToolsSelected.size === 0;
  }
  if (emptyHint) {
    emptyHint.classList.toggle('hidden', hookToolsSelected.size > 0);
  }
  if (aliasHint) {
    if (hookToolsMappedAliases.length > 0) {
      aliasHint.textContent = tf('Mapped legacy aliases ({aliases}) to canonical tool names.', {
        aliases: hookToolsMappedAliases.join(', ')
      });
      aliasHint.classList.remove('hidden');
    } else {
      aliasHint.textContent = '';
      aliasHint.classList.add('hidden');
    }
  }
}

// ===== Right Panel -> Prompt: Custom Slash Commands =====

let selected = null;
let draft = false;
let commandsLoadError = null;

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

function refreshCommandI18n() {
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
}

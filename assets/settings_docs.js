// ===== Right Panel -> Docs: Custom "/" Markdown Templates =====
// 全局纯 Markdown 模板，保存至 command/docsMD/<name>.md；不携带 scope / &&& / +++ 字段。
const docsCmdBaselines = new Map();
const docsCmdDrafts = new Map();
const DOCS_CMD_NEW_DEFAULT = { name: '', description: '', body: '' };

let docsCmdNewDraft = null;
let docsCmdSelectedName = null;
let docsCmdDraftMode = false;
let docsCmdLoadError = null;
let docsCmdInitialized = false;

function normalizeDocsCommandValues(command) {
  return {
    name: (command && command.name ? command.name : '').trim(),
    description: (command && command.description) || '',
    body: (command && command.body) || ''
  };
}

function applyDocsCommandsData(commands, discardDrafts) {
  docsCmdLoadError = null;
  if (!state) { state = {}; }
  state.docs_commands = commands || [];
  if (discardDrafts) {
    docsCmdDrafts.clear();
    docsCmdNewDraft = null;
  }
  docsCmdBaselines.clear();
  for (const command of state.docs_commands) {
    docsCmdBaselines.set(command.name, normalizeDocsCommandValues(command));
  }
  for (const [name, draftValues] of Array.from(docsCmdDrafts.entries())) {
    if (!docsCmdBaselines.has(name) || JSON.stringify(draftValues) === JSON.stringify(docsCmdBaselines.get(name))) {
      docsCmdDrafts.delete(name);
    }
  }
  if (!docsCmdDraftMode && docsCmdSelectedName) {
    const stillExists = docsCmdBaselines.has(docsCmdSelectedName);
    if (!stillExists) {
      docsCmdSelectedName = null;
      const ed = document.getElementById('docs-editor');
      const empty = document.getElementById('docs-editor-empty');
      if (ed) { ed.classList.add('hidden'); }
      if (empty) { empty.classList.remove('hidden'); }
    } else if (discardDrafts || !docsCmdDrafts.has(docsCmdSelectedName)) {
      applyDocsCommandEditorValues(docsCmdBaselines.get(docsCmdSelectedName));
      const legend = document.getElementById('docs-editor-legend');
      if (legend) { legend.textContent = tf('Edit {name}', {name: docsCmdSelectedName}); }
    }
  } else if (docsCmdDraftMode && discardDrafts) {
    docsCmdDraftMode = false;
    docsCmdSelectedName = null;
    docsCmdNewDraft = null;
    const ed = document.getElementById('docs-editor');
    const empty = document.getElementById('docs-editor-empty');
    if (ed) { ed.classList.add('hidden'); }
    if (empty) { empty.classList.remove('hidden'); }
  }
  renderDocsCommands();
}

function readDocsCommandEditorValues() {
  return normalizeDocsCommandValues({
    name: document.getElementById('docs-cmd-name').value,
    description: document.getElementById('docs-cmd-description').value,
    body: document.getElementById('docs-cmd-body').value
  });
}

function applyDocsCommandEditorValues(values) {
  document.getElementById('docs-cmd-name').value = values.name || '';
  document.getElementById('docs-cmd-description').value = values.description || '';
  document.getElementById('docs-cmd-body').value = values.body || '';
}

function syncDocsCommandEditorToDraft() {
  const editorEl = document.getElementById('docs-editor');
  if (!editorEl || editorEl.classList.contains('hidden')) { return; }
  const current = readDocsCommandEditorValues();
  if (docsCmdDraftMode) {
    docsCmdNewDraft = current;
    return;
  }
  if (!docsCmdSelectedName || !docsCmdBaselines.has(docsCmdSelectedName)) { return; }
  const base = docsCmdBaselines.get(docsCmdSelectedName);
  if (JSON.stringify(current) === JSON.stringify(base)) {
    docsCmdDrafts.delete(docsCmdSelectedName);
  } else {
    docsCmdDrafts.set(docsCmdSelectedName, current);
  }
}

function isDocsCommandItemDirty(name) {
  if (!docsCmdDrafts.has(name) || !docsCmdBaselines.has(name)) { return false; }
  return JSON.stringify(docsCmdDrafts.get(name)) !== JSON.stringify(docsCmdBaselines.get(name));
}

function isDocsNewCommandDirty() {
  return !!docsCmdNewDraft && (
    docsCmdNewDraft.name !== '' ||
    docsCmdNewDraft.description !== '' ||
    docsCmdNewDraft.body.trim() !== ''
  );
}

function docsCommandsDirty() {
  syncDocsCommandEditorToDraft();
  for (const name of docsCmdDrafts.keys()) {
    if (isDocsCommandItemDirty(name)) { return true; }
  }
  return isDocsNewCommandDirty();
}

function renderDocsCommands() {
  const statusEl = document.getElementById('docs-commands-status');
  if (!state) {
    if (statusEl) {
      statusEl.textContent = docsCmdLoadError !== null
        ? tf('Failed to load: {msg}', {msg: docsCmdLoadError})
        : t('Loading…');
      statusEl.className = docsCmdLoadError !== null ? 'status error' : 'status';
    }
    return;
  }
  const list = document.getElementById('docs-command-list');
  const emptyTextEl = document.getElementById('docs-editor-empty-text');
  if (!list || !statusEl || !emptyTextEl) { return; }
  syncDocsCommandEditorToDraft();
  clearSegmentList(list);
  const all = (state && state.docs_commands) || [];
  if (docsCmdLoadError) {
    statusEl.textContent = tf('Failed to load: {msg}', {msg: docsCmdLoadError});
    statusEl.className = 'status error';
  } else {
    statusEl.textContent = tf('{count} command(s)', {count: all.length});
    statusEl.className = 'status';
  }
  emptyTextEl.textContent = t(all.length === 0 ? 'No custom commands yet.' : 'Select a command to edit.');
  if (all.length === 0) {
    list.appendChild(domEl('p', 'nav-empty', t('No custom commands yet.')));
  }
  for (const command of all) {
    const isSelected = !docsCmdDraftMode && docsCmdSelectedName === command.name;
    const isDirty = isDocsCommandItemDirty(command.name);
    const row = document.createElement('button');
    row.type = 'button';
    row.className = 'nav-item' + (isSelected ? ' selected' : '') + (isDirty ? ' dirty' : '');
    row.dataset.name = command.name;
    if (isSelected) { row.setAttribute('aria-current', 'true'); }
    row.appendChild(domEl('span', 'nav-slash', '/'));
    row.appendChild(domEl('span', 'nav-name', command.name));
    row.appendChild(domEl('span', 'tag', t('Markdown')));
    row.onclick = () => selectDocsCommand(command);
    list.appendChild(row);
  }
  const newRow = document.getElementById('new-docs-command-row');
  if (newRow) {
    newRow.classList.toggle('selected', docsCmdDraftMode);
    newRow.classList.toggle('dirty', isDocsNewCommandDirty());
  }
  if (typeof refreshActionBars === 'function' && actionBars.docs) {
    updateDocsCommandDirtyDots();
  }
}

function updateDocsCommandDirtyDots() {
  syncDocsCommandEditorToDraft();
  const list = document.getElementById('docs-command-list');
  if (list) {
    list.querySelectorAll('.nav-item').forEach((row) => {
      const name = row.dataset.name;
      if (name) { row.classList.toggle('dirty', isDocsCommandItemDirty(name)); }
    });
  }
  const newRow = document.getElementById('new-docs-command-row');
  if (newRow) {
    newRow.classList.toggle('selected', docsCmdDraftMode);
    newRow.classList.toggle('dirty', isDocsNewCommandDirty());
  }
}

function showDocsEditor(command, originalName) {
  document.getElementById('docs-editor-empty').classList.add('hidden');
  document.getElementById('docs-editor').classList.remove('hidden');
  const titleName = originalName !== undefined ? originalName : command.name;
  document.getElementById('docs-editor-legend').textContent =
    titleName ? tf('Edit {name}', {name: titleName}) : t('New command');
  const remove = document.querySelector('#docs-editor .danger');
  if (remove) { remove.disabled = !!docsCmdDraftMode; }
  applyDocsCommandEditorValues(normalizeDocsCommandValues(command));
}

function selectDocsCommand(command) {
  syncDocsCommandEditorToDraft();
  docsCmdDraftMode = false;
  docsCmdSelectedName = command.name;
  const values = docsCmdDrafts.get(command.name) ||
    docsCmdBaselines.get(command.name) ||
    normalizeDocsCommandValues(command);
  showDocsEditor(values, command.name);
  renderDocsCommands();
  refreshActionBars();
}

function selectDocsCommandByName(name) {
  const all = (state && state.docs_commands) || [];
  const match = all.find((command) => command.name === name);
  if (match) { selectDocsCommand(match); }
}

function newDocsCommand() {
  syncDocsCommandEditorToDraft();
  docsCmdDraftMode = true;
  docsCmdSelectedName = null;
  if (!docsCmdNewDraft) { docsCmdNewDraft = Object.assign({}, DOCS_CMD_NEW_DEFAULT); }
  showDocsEditor(docsCmdNewDraft, '');
  renderDocsCommands();
  refreshActionBars();
  document.getElementById('docs-cmd-name').focus();
}

function hideDocsCommandEditor() {
  if (docsCmdDraftMode) {
    docsCmdNewDraft = null;
  } else if (docsCmdSelectedName) {
    docsCmdDrafts.delete(docsCmdSelectedName);
  }
  docsCmdDraftMode = false;
  docsCmdSelectedName = null;
  document.getElementById('docs-editor').classList.add('hidden');
  document.getElementById('docs-editor-empty').classList.remove('hidden');
  renderDocsCommands();
  refreshActionBars();
}

function resetDocsCommandEditor() {
  docsCmdDrafts.clear();
  docsCmdNewDraft = null;
  if (docsCmdDraftMode) {
    docsCmdNewDraft = Object.assign({}, DOCS_CMD_NEW_DEFAULT);
    applyDocsCommandEditorValues(docsCmdNewDraft);
  } else if (docsCmdSelectedName && docsCmdBaselines.has(docsCmdSelectedName)) {
    applyDocsCommandEditorValues(docsCmdBaselines.get(docsCmdSelectedName));
  }
  renderDocsCommands();
}

function hasDocsCommandConflict(name, excludeOrigName) {
  const lower = name.toLowerCase();
  for (const existing of docsCmdBaselines.keys()) {
    if (excludeOrigName && existing === excludeOrigName) { continue; }
    if (existing.toLowerCase() === lower) { return true; }
  }
  return false;
}

function reloadDocsCommands(discardDrafts, throwOnError) {
  return api('/api/docs-commands').then((commands) => {
    applyDocsCommandsData(commands || [], !!discardDrafts);
    refreshActionBars();
  }).catch((error) => {
    docsCmdLoadError = error.message;
    renderDocsCommands();
    if (throwOnError) { throw error; }
    showToast(error.message, 'error');
  });
}

async function saveDocsCommands() {
  syncDocsCommandEditorToDraft();
  const dirtyNames = Array.from(docsCmdDrafts.keys()).filter(isDocsCommandItemDirty);
  const saveNew = isDocsNewCommandDirty();
  if (dirtyNames.length === 0 && !saveNew) { return; }

  try {
    for (const origName of dirtyNames) {
      const values = docsCmdDrafts.get(origName);
      const name = values.name.trim();
      if (!name) {
        selectDocsCommandByName(origName);
        throw new Error(t('Command name is required'));
      }
      if (!values.body.trim()) {
        selectDocsCommandByName(origName);
        throw new Error(t('Markdown body is required'));
      }
      if (name !== origName && hasDocsCommandConflict(name, origName)) {
        selectDocsCommandByName(origName);
        throw new Error(tf('Command "{name}" already exists', {name}));
      }
      try {
        if (name !== origName) {
          await api('/api/docs-commands/' + encodeURIComponent(origName) + '/rename', {
            method: 'POST',
            body: JSON.stringify({to: name})
          });
        }
        await api('/api/docs-commands/' + encodeURIComponent(name), {
          method: 'PUT',
          body: JSON.stringify({description: values.description, body: values.body})
        });
      } catch (err) {
        selectDocsCommandByName(origName);
        throw err;
      }
      const savedValues = normalizeDocsCommandValues({
        name,
        description: values.description,
        body: values.body
      });
      docsCmdDrafts.delete(origName);
      docsCmdBaselines.delete(origName);
      docsCmdBaselines.set(name, savedValues);
      if (docsCmdSelectedName === origName) {
        docsCmdSelectedName = name;
        const legend = document.getElementById('docs-editor-legend');
        if (legend) { legend.textContent = tf('Edit {name}', {name}); }
      }
    }

    if (saveNew) {
      const values = docsCmdNewDraft;
      const name = values.name.trim();
      if (!name) {
        newDocsCommand();
        throw new Error(t('Command name is required'));
      }
      if (!values.body.trim()) {
        newDocsCommand();
        throw new Error(t('Markdown body is required'));
      }
      if (hasDocsCommandConflict(name, null)) {
        newDocsCommand();
        throw new Error(tf('Command "{name}" already exists', {name}));
      }
      try {
        await api('/api/docs-commands/' + encodeURIComponent(name), {
          method: 'PUT',
          body: JSON.stringify({description: values.description, body: values.body})
        });
      } catch (err) {
        newDocsCommand();
        throw err;
      }
      const createdValues = normalizeDocsCommandValues({
        name,
        description: values.description,
        body: values.body
      });
      docsCmdBaselines.set(name, createdValues);
      docsCmdNewDraft = null;
      if (docsCmdDraftMode || !docsCmdSelectedName) {
        docsCmdDraftMode = false;
        docsCmdSelectedName = name;
        showDocsEditor(createdValues, name);
      }
    }

    await reloadDocsCommands(false, true);
    if (!docsCmdDraftMode && docsCmdSelectedName && docsCmdBaselines.has(docsCmdSelectedName)) {
      showDocsEditor(docsCmdBaselines.get(docsCmdSelectedName), docsCmdSelectedName);
    }
    showToast(t('Docs command saved'), 'ok');
  } catch (err) {
    await reloadDocsCommands(false, true).catch(() => {});
    err.tab = 'docs';
    showToast(err.message, 'error');
    throw err;
  }
}

async function deleteDocsCommand() {
  if (docsCmdDraftMode || !docsCmdSelectedName) { return; }
  const target = docsCmdSelectedName;
  try {
    await api('/api/docs-commands/' + encodeURIComponent(target), {method: 'DELETE'});
    docsCmdDrafts.delete(target);
    docsCmdBaselines.delete(target);
    docsCmdSelectedName = null;
    document.getElementById('docs-editor').classList.add('hidden');
    document.getElementById('docs-editor-empty').classList.remove('hidden');
    renderDocsCommands();
    refreshActionBars();
    showToast(t('Docs command deleted'), 'ok');
    await reloadDocsCommands(false);
  } catch (error) {
    showToast(error.message, 'error');
  }
}

function refreshDocsCommandI18n() {
  renderDocsCommands();
  const editorEl = document.getElementById('docs-editor');
  if (editorEl && !editorEl.classList.contains('hidden')) {
    document.getElementById('docs-editor-legend').textContent =
      docsCmdDraftMode ? t('New command')
        : (docsCmdSelectedName ? tf('Edit {name}', {name: docsCmdSelectedName}) : t('Edit command'));
  }
}

function initDocsCommands() {
  if (docsCmdInitialized) { return; }
  docsCmdInitialized = true;
  actionBars.docs = createActionBar('actions-docs', {
    isDirty: docsCommandsDirty,
    save: saveDocsCommands,
    reset: resetDocsCommandEditor
  });
}

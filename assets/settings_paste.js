// ===== General: Paste & Selection Menu =====
const RESERVED_PASTE_NAMES = ['text', 'code', 'log', 'subagent-report', 'btw-report'];
let pasteMeta = { builtins: [], palette: [], max_custom_items: 30 };
let pasteCustomItems = [];
let pasteSelectedColor = 'purple';
let pasteErrorSpec = null;

function pasteShowError(message, key, vars) {
  pasteErrorSpec = message && key ? { key: key, vars: vars || null } : null;
  const host = document.getElementById('paste-item-error');
  if (!host) { return; }
  host.textContent = message || '';
  host.hidden = !message;
}

function pasteColorHex(colorKey) {
  const entry = (pasteMeta.palette || []).find((c) => c.key === colorKey);
  return entry ? entry.hex : '';
}

function pasteSwatch(hex) {
  const swatch = domEl('span', 'todo-type-swatch');
  swatch.style.setProperty('--swatch-color', hex || '');
  return swatch;
}

function renderPastePalette() {
  const host = document.getElementById('paste-item-palette');
  if (!host) { return; }
  const palette = pasteMeta.palette || [];
  if (!pasteSelectedColor && palette.length > 0) {
    pasteSelectedColor = palette[0].key;
  }
  host.replaceChildren();
  for (const color of palette) {
    const colorLabel = t(color.label);
    const button = domEl('button', 'todo-type-swatch-button');
    button.type = 'button';
    button.title = colorLabel;
    button.setAttribute('aria-label', tf('Color {label}', { label: colorLabel }));
    button.setAttribute('aria-pressed', color.key === pasteSelectedColor ? 'true' : 'false');
    button.style.setProperty('--swatch-color', color.hex);
    button.addEventListener('click', () => {
      pasteSelectedColor = color.key;
      renderPastePalette();
    });
    host.appendChild(button);
  }
}

function renderPasteItems() {
  const builtinsHost = document.getElementById('paste-item-builtins');
  const customHost = document.getElementById('paste-item-custom');
  if (!builtinsHost || !customHost) { return; }

  builtinsHost.replaceChildren();
  for (const item of pasteMeta.builtins || []) {
    const chip = domEl('span', 'todo-type-chip');
    chip.appendChild(pasteSwatch(item.hex || pasteColorHex(item.color)));
    chip.appendChild(domEl('span', 'todo-type-name', item.name));
    chip.appendChild(domEl('span', 'todo-type-tag', t('Built-in')));
    builtinsHost.appendChild(chip);
  }

  customHost.replaceChildren();
  if (pasteCustomItems.length === 0) {
    customHost.appendChild(domEl('span', 'todo-type-empty', t('No custom items yet.')));
  }
  for (const item of pasteCustomItems) {
    const chip = domEl('span', 'todo-type-chip');
    chip.appendChild(pasteSwatch(pasteColorHex(item.color)));
    chip.appendChild(domEl('span', 'todo-type-name', item.name));
    const remove = domEl('button', 'todo-type-remove', '×');
    remove.type = 'button';
    remove.title = tf('Remove {name}', { name: item.name });
    remove.setAttribute('aria-label', tf('Remove custom paste item {name}', { name: item.name }));
    remove.addEventListener('click', () => removePasteItem(item.name));
    chip.appendChild(remove);
    customHost.appendChild(chip);
  }
  renderPastePalette();
  const errorHost = document.getElementById('paste-item-error');
  if (errorHost && !errorHost.hidden && pasteErrorSpec) {
    errorHost.textContent = pasteErrorSpec.vars
      ? tf(pasteErrorSpec.key, pasteErrorSpec.vars)
      : t(pasteErrorSpec.key);
  }
}

function addPasteItem() {
  const input = document.getElementById('paste-item-name');
  if (!input) { return; }
  const name = input.value.trim().toLowerCase();
  if (!/^[a-z][a-z0-9_-]{0,23}$/.test(name)) {
    const key = 'Use 1-24 characters: start with a letter, then lowercase letters, digits, "-" or "_".';
    pasteShowError(t(key), key);
    return;
  }
  if (RESERVED_PASTE_NAMES.includes(name)) {
    const key = 'Name "{name}" is reserved by a built-in type.';
    pasteShowError(tf(key, { name }), key, { name });
    return;
  }
  if (pasteCustomItems.some((item) => item.name === name)) {
    const key = 'Item "{name}" already exists.';
    pasteShowError(tf(key, { name }), key, { name });
    return;
  }
  const maxItems = pasteMeta.max_custom_items || 30;
  if (pasteCustomItems.length >= maxItems) {
    const key = 'At most {count} custom items are supported.';
    pasteShowError(tf(key, { count: maxItems }), key, { count: maxItems });
    return;
  }
  pasteShowError('');
  pasteCustomItems = pasteCustomItems.concat([{ name, color: pasteSelectedColor || 'purple' }]);
  input.value = '';
  renderPasteItems();
  refreshActionBars();
  input.focus();
}

function removePasteItem(name) {
  pasteShowError('');
  pasteCustomItems = pasteCustomItems.filter((item) => item.name !== name);
  renderPasteItems();
  refreshActionBars();
}

function getPasteCustomItems() {
  return pasteCustomItems.map((item) => ({ name: item.name, color: item.color }));
}

function setPasteCustomItems(items) {
  pasteCustomItems = Array.isArray(items)
    ? items.map((item) => ({ name: item.name, color: item.color }))
    : [];
  pasteShowError('');
  renderPasteItems();
}

function applyPasteGeneralData(data) {
  const cfg = (data && data.config) || {};
  pasteMeta = (data && data.paste_meta) || pasteMeta;
  pasteCustomItems = Array.isArray(cfg.paste_custom_items)
    ? cfg.paste_custom_items.map((item) => ({ name: item.name, color: item.color }))
    : [];
  if (pasteMeta.palette && pasteMeta.palette.length > 0 && !pasteMeta.palette.some((c) => c.key === pasteSelectedColor)) {
    pasteSelectedColor = pasteMeta.palette[0].key;
  }
  pasteShowError('');
  renderPasteItems();
}

function resetPasteDraft() {
  const input = document.getElementById('paste-item-name');
  if (input) { input.value = ''; }
  pasteShowError('');
}

(function initPasteItemControls() {
  const addBtn = document.getElementById('paste-item-add');
  const nameInput = document.getElementById('paste-item-name');
  if (addBtn) { addBtn.addEventListener('click', addPasteItem); }
  if (nameInput) {
    nameInput.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        addPasteItem();
      }
    });
  }
})();

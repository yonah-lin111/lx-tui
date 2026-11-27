// ===== Todo: Todo Types =====
// 内置类型只读，自定义类型即时保存到 config/todo.json；调色板来自 /api/todo/types。
let todoTypesState = null;
let todoTypesPalette = [];
let todoTypesColor = '';
let todoTypesSaving = false;
let todoTypesInitialized = false;
let todoTypesLoadingPromise = null;
let todoTypeErrorSpec = null;

function todoTypeShowError(message, key, vars) {
  todoTypeErrorSpec = message && key ? { key: key, vars: vars || null } : null;
  const host = document.getElementById('todo-type-error');
  if (!host) { return; }
  host.textContent = message || '';
  host.hidden = !message;
}

function todoTypeSwatch(color) {
  const swatch = domEl('span', 'todo-type-swatch');
  swatch.style.setProperty('--swatch-color', color.hex || '');
  return swatch;
}

function renderTodoTypePalette() {
  const host = document.getElementById('todo-type-palette');
  if (!host) { return; }
  if (!todoTypesColor && todoTypesPalette.length > 0) {
    todoTypesColor = todoTypesPalette[0].key;
  }
  host.replaceChildren();
  for (const color of todoTypesPalette) {
    const colorLabel = t(color.label);
    const button = domEl('button', 'todo-type-swatch-button');
    button.type = 'button';
    button.title = colorLabel;
    button.setAttribute('aria-label', tf('Color {label}', {label: colorLabel}));
    button.setAttribute('aria-pressed', color.key === todoTypesColor ? 'true' : 'false');
    button.style.setProperty('--swatch-color', color.hex);
    button.addEventListener('click', () => {
      todoTypesColor = color.key;
      renderTodoTypePalette();
    });
    host.appendChild(button);
  }
}

function renderTodoTypes() {
  const builtinsHost = document.getElementById('todo-type-builtins');
  const customHost = document.getElementById('todo-type-custom');
  if (!builtinsHost || !customHost || !todoTypesState) { return; }

  builtinsHost.replaceChildren();
  for (const type of todoTypesState.builtins || []) {
    const chip = domEl('span', 'todo-type-chip');
    chip.appendChild(todoTypeSwatch(type));
    chip.appendChild(domEl('span', 'todo-type-name', type.name + ':'));
    chip.appendChild(domEl('span', 'todo-type-tag', t('Built-in')));
    builtinsHost.appendChild(chip);
  }

  customHost.replaceChildren();
  const custom = todoTypesState.customTypes || [];
  if (custom.length === 0) {
    customHost.appendChild(domEl('span', 'todo-type-empty', t('No custom types yet.')));
  }
  for (const type of custom) {
    const chip = domEl('span', 'todo-type-chip');
    chip.appendChild(todoTypeSwatch(type));
    chip.appendChild(domEl('span', 'todo-type-name', type.name + ':'));
    const remove = domEl('button', 'todo-type-remove', '×');
    remove.type = 'button';
    remove.title = tf('Remove {name}', {name: type.name});
    remove.setAttribute('aria-label', tf('Remove custom todo type {name}', {name: type.name}));
    remove.addEventListener('click', () => removeTodoType(type.name));
    chip.appendChild(remove);
    customHost.appendChild(chip);
  }
  renderTodoTypePalette();
  const errorHost = document.getElementById('todo-type-error');
  if (errorHost && !errorHost.hidden && todoTypeErrorSpec) {
    errorHost.textContent = todoTypeErrorSpec.vars
      ? tf(todoTypeErrorSpec.key, todoTypeErrorSpec.vars)
      : t(todoTypeErrorSpec.key);
  }
}

function currentCustomTodoTypes() {
  const custom = (todoTypesState && todoTypesState.customTypes) || [];
  return custom.map((type) => ({name: type.name, color: type.color}));
}

async function persistTodoTypes(customTypes, message) {
  todoTypesSaving = true;
  todoTypeShowError('');
  try {
    const payload = await api('/api/todo/types', {
      method: 'PUT',
      body: JSON.stringify({customTypes: customTypes})
    });
    todoTypesState = payload;
    todoTypesPalette = payload.palette || todoTypesPalette;
    renderTodoTypes();
    if (message) { showToast(message, 'ok'); }
    return true;
  } catch (error) {
    todoTypeShowError(error.message);
    showToast(error.message, 'error');
    return false;
  } finally {
    todoTypesSaving = false;
  }
}

async function addTodoType() {
  if (todoTypesSaving || !todoTypesState) { return; }
  const input = document.getElementById('todo-type-name');
  if (!input) { return; }
  const name = input.value.trim().toLowerCase();
  if (!/^[a-z][a-z0-9_-]{0,23}$/.test(name)) {
    const key = 'Use 1-24 characters: start with a letter, then lowercase letters, digits, "-" or "_".';
    todoTypeShowError(t(key), key);
    return;
  }
  const builtin = ((todoTypesState && todoTypesState.builtins) || []).some((type) => type.name === name);
  const customTypes = currentCustomTodoTypes();
  if (builtin || customTypes.some((type) => type.name === name)) {
    const key = 'Type "{name}" already exists.';
    todoTypeShowError(tf(key, {name}), key, {name});
    return;
  }
  customTypes.push({name: name, color: todoTypesColor || 'emerald'});
  if (await persistTodoTypes(customTypes, tf('Added todo type "{name}"', {name}))) {
    input.value = '';
    input.focus();
  }
}

async function removeTodoType(name) {
  if (todoTypesSaving || !todoTypesState) { return; }
  const customTypes = currentCustomTodoTypes().filter((type) => type.name !== name);
  await persistTodoTypes(customTypes, tf('Removed todo type "{name}"', {name}));
}

async function loadTodoTypes(force) {
  if (todoTypesState && !force) { return; }
  if (todoTypesLoadingPromise && !force) { return todoTypesLoadingPromise; }
  const request = (async () => {
    try {
      const payload = await api('/api/todo/types');
      todoTypesState = payload;
      todoTypesPalette = payload.palette || [];
      if (!todoTypesColor && todoTypesPalette.length > 0) {
        todoTypesColor = todoTypesPalette[0].key;
      }
      todoTypeShowError('');
      renderTodoTypes();
    } catch (error) {
      todoTypeShowError(error.message);
      showToast(error.message, 'error');
    } finally {
      if (todoTypesLoadingPromise === request) {
        todoTypesLoadingPromise = null;
      }
    }
  })();
  todoTypesLoadingPromise = request;
  return request;
}

function initTodoTypes() {
  if (todoTypesInitialized) { return; }
  todoTypesInitialized = true;
  const input = document.getElementById('todo-type-name');
  const add = document.getElementById('todo-type-add');
  if (input) {
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        addTodoType();
      }
    });
  }
  if (add) { add.addEventListener('click', addTodoType); }
}

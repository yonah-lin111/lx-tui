// ===== 远程 SSH 终端主机设置视图（自定义名称、操作系统、IP、用户名、密码/SSH 私钥认证 + TOFU 指纹重置）=====
// 依赖 web.js（api/domEl/showToast/createSelect）、i18n.js（t/tf）与 settings.js（actionBars/createActionBar/refreshActionBars）。

let remoteState = null;
let remoteSavedConfig = [];
let remoteDraft = [];
let remoteBaseline = null;
let remoteEditingIndex = -1;
let remoteLoadingPromise = null;
let remoteLoadError = null;
let remoteWarning = null;
let remoteEventsBound = false;
let remoteOsSelect = null;
let remoteAuthSelect = null;

function normalizeRemoteOs(raw) {
  const val = typeof raw === 'string' ? raw.trim().toLowerCase() : '';
  if (val === 'linux') { return 'linux'; }
  if (val === 'mac' || val === 'macos' || val === 'darwin') { return 'mac'; }
  if (val === 'windows') { return 'windows'; }
  return '';
}

function remoteOsLabel(os) {
  const normalized = normalizeRemoteOs(os);
  if (normalized === 'linux') { return 'Linux'; }
  if (normalized === 'mac') { return 'macOS'; }
  if (normalized === 'windows') { return 'Windows'; }
  return '';
}

function remoteOsOptions() {
  return [
    {value: '', label: t('Not specified')},
    {value: 'linux', label: t('Linux')},
    {value: 'mac', label: t('macOS')},
    {value: 'windows', label: t('Windows')},
  ];
}

function ensureRemoteOsSelect() {
  if (remoteOsSelect || typeof createSelect !== 'function') { return; }
  const host = document.getElementById('remote-host-os-select');
  if (!host) { return; }
  remoteOsSelect = createSelect(host, {
    ariaLabel: t('Operating system'),
    value: '',
    options: remoteOsOptions(),
    onChange: (value) => {
      if (remoteEditingIndex < 0 || remoteEditingIndex >= remoteDraft.length) { return; }
      remoteDraft[remoteEditingIndex].os = normalizeRemoteOs(value);
      renderRemoteHostsList();
      updateRemoteEditorFields();
      refreshActionBars();
    },
  });
}

function refreshRemoteOsSelect(value) {
  ensureRemoteOsSelect();
  if (!remoteOsSelect) { return; }
  const nextVal = value !== undefined ? normalizeRemoteOs(value) : normalizeRemoteOs(remoteOsSelect.value());
  remoteOsSelect.setAriaLabel(t('Operating system'));
  remoteOsSelect.setOptions(remoteOsOptions(), nextVal);
}

function normalizeRemoteAuthType(raw) {
  const val = typeof raw === 'string' ? raw.trim().toLowerCase() : '';
  if (val === 'publickey' || val === 'key') { return 'publickey'; }
  return 'password';
}

function remoteAuthOptions() {
  return [
    {value: 'password', label: t('Password')},
    {value: 'publickey', label: t('SSH Key')},
  ];
}

function ensureRemoteAuthSelect() {
  if (remoteAuthSelect || typeof createSelect !== 'function') { return; }
  const host = document.getElementById('remote-host-auth-select');
  if (!host) { return; }
  remoteAuthSelect = createSelect(host, {
    ariaLabel: t('Authentication method'),
    value: 'password',
    options: remoteAuthOptions(),
    onChange: (value) => {
      if (remoteEditingIndex < 0 || remoteEditingIndex >= remoteDraft.length) { return; }
      const host = remoteDraft[remoteEditingIndex];
      const nextAuth = normalizeRemoteAuthType(value);
      if (host.auth_type !== nextAuth) {
        host.auth_type = nextAuth;
        host.clear_passphrase = false;
      }
      resetRemotePasswordReveal();
      renderRemoteHostsList();
      updateRemoteEditorFields();
      refreshActionBars();
    },
  });
}

function refreshRemoteAuthSelect(value) {
  ensureRemoteAuthSelect();
  if (!remoteAuthSelect) { return; }
  const nextVal = value !== undefined
    ? normalizeRemoteAuthType(value)
    : normalizeRemoteAuthType(remoteAuthSelect.value());
  remoteAuthSelect.setAriaLabel(t('Authentication method'));
  remoteAuthSelect.setOptions(remoteAuthOptions(), nextVal);
}

function cloneRemoteHosts(hosts) {
  return (Array.isArray(hosts) ? hosts : []).map((host) => ({
    id: typeof host.id === 'string' ? host.id : '',
    name: typeof host.name === 'string' ? host.name : '',
    os: normalizeRemoteOs(host.os),
    ip: typeof host.ip === 'string' ? host.ip : '',
    port: typeof host.port === 'number' ? host.port : 22,
    username: typeof host.username === 'string' ? host.username : '',
    auth_type: normalizeRemoteAuthType(host.auth_type),
    password: typeof host.password === 'string' ? host.password : '',
    has_password: Boolean(host.has_password),
    private_key_path: typeof host.private_key_path === 'string' ? host.private_key_path : '',
    passphrase: typeof host.passphrase === 'string' ? host.passphrase : '',
    has_passphrase: Boolean(host.has_passphrase),
    clear_passphrase: Boolean(host.clear_passphrase),
    host_key_fingerprint: typeof host.host_key_fingerprint === 'string' && host.host_key_fingerprint
      ? host.host_key_fingerprint
      : null,
    reset_host_key: Boolean(host.reset_host_key),
    saved_ip: typeof host.saved_ip === 'string' ? host.saved_ip : (typeof host.ip === 'string' ? host.ip : ''),
  }));
}

function remoteComparableState(hosts) {
  return JSON.stringify((Array.isArray(hosts) ? hosts : []).map((host) => {
    const authType = normalizeRemoteAuthType(host.auth_type);
    const isKey = authType === 'publickey';
    return {
      id: host.id || '',
      name: (host.name || '').trim(),
      os: normalizeRemoteOs(host.os),
      ip: (host.ip || '').trim(),
      username: (host.username || '').trim(),
      auth_type: authType,
      password: isKey ? '' : (host.password || ''),
      private_key_path: isKey ? (host.private_key_path || '').trim() : '',
      passphrase: isKey ? (host.passphrase || '') : '',
      clear_passphrase: isKey ? Boolean(host.clear_passphrase) : false,
      reset_host_key: Boolean(host.reset_host_key),
    };
  }));
}

function remoteDirty() {
  if (remoteBaseline === null) { return false; }
  return remoteComparableState(remoteDraft) !== remoteBaseline;
}

function canonicalizeIpv4(raw) {
  const parts = raw.split('.');
  if (parts.length !== 4) { return null; }
  const nums = [];
  for (const part of parts) {
    if (!/^(?:0|[1-9]\d{0,2})$/.test(part)) { return null; }
    const value = Number(part);
    if (value > 255) { return null; }
    nums.push(String(value));
  }
  return nums.join('.');
}

function canonicalizeIpv6(raw) {
  let work = raw.toLowerCase();
  const lastColon = work.lastIndexOf(':');
  if (lastColon !== -1 && work.indexOf('.', lastColon) !== -1) {
    const v4 = canonicalizeIpv4(work.slice(lastColon + 1));
    if (!v4) { return null; }
    const nums = v4.split('.').map(Number);
    const hi = ((nums[0] << 8) | nums[1]).toString(16);
    const lo = ((nums[2] << 8) | nums[3]).toString(16);
    work = work.slice(0, lastColon + 1) + hi + ':' + lo;
  }
  const halves = work.split('::');
  if (halves.length > 2) { return null; }
  const left = halves[0] ? halves[0].split(':') : [];
  const right = halves.length === 2 && halves[1] ? halves[1].split(':') : [];
  let groups;
  if (halves.length === 2) {
    const missing = 8 - (left.length + right.length);
    if (missing < 1) { return null; }
    groups = left.concat(Array(missing).fill('0'), right);
  } else {
    if (left.length !== 8) { return null; }
    groups = left;
  }
  const parsed = [];
  for (const group of groups) {
    if (!/^[0-9a-f]{1,4}$/.test(group)) { return null; }
    parsed.push(parseInt(group, 16).toString(16));
  }
  return parsed.join(':');
}

function parseRemotePort(raw) {
  if (!/^\d+$/.test(raw)) { return null; }
  const port = Number(raw);
  if (!Number.isInteger(port) || port < 1 || port > 65535) { return null; }
  return port;
}

function normalizeRemoteAddrKey(raw) {
  const trimmed = String(raw || '').trim();
  if (!trimmed) { return ''; }
  if (trimmed.startsWith('[')) {
    const closeIdx = trimmed.indexOf(']');
    if (closeIdx === -1) { return trimmed; }
    const v6 = canonicalizeIpv6(trimmed.slice(1, closeIdx));
    if (!v6) { return trimmed; }
    const after = trimmed.slice(closeIdx + 1);
    let port = 22;
    if (after) {
      if (!after.startsWith(':')) { return trimmed; }
      const parsedPort = parseRemotePort(after.slice(1));
      if (parsedPort === null) { return trimmed; }
      port = parsedPort;
    }
    return '[' + v6 + ']:' + port;
  }
  const firstColon = trimmed.indexOf(':');
  if (firstColon !== -1 && trimmed.indexOf(':', firstColon + 1) !== -1) {
    const v6 = canonicalizeIpv6(trimmed);
    return v6 ? ('[' + v6 + ']:22') : trimmed;
  }
  if (firstColon !== -1) {
    const v4 = canonicalizeIpv4(trimmed.slice(0, firstColon));
    const port = parseRemotePort(trimmed.slice(firstColon + 1));
    if (v4 && port !== null) { return v4 + ':' + port; }
    return trimmed;
  }
  const v4 = canonicalizeIpv4(trimmed);
  return v4 ? (v4 + ':22') : trimmed;
}

function isRemoteIpChanged(host) {
  if (!host || !host.id || !host.saved_ip) { return false; }
  return normalizeRemoteAddrKey(host.ip) !== normalizeRemoteAddrKey(host.saved_ip);
}

function remoteDisplayTarget(host) {
  const name = (host.name || '').trim();
  if (name) { return name; }
  const ip = (host.ip || '').trim();
  const user = (host.username || '').trim();
  if (user && ip) { return user + '@' + ip; }
  if (ip) { return ip; }
  if (user) { return user; }
  return t('New Host');
}

function remoteStatusText() {
  if (remoteLoadError !== null) {
    return tf('Failed to load: {msg}', {msg: remoteLoadError});
  }
  if (remoteState === null) {
    return t('Loading…');
  }
  if (remoteWarning) {
    return remoteWarning;
  }
  return t('Remote hosts loaded');
}

function syncRemotePasswordRevealUi(revealed) {
  const input = document.getElementById('remote-host-password');
  const btn = document.getElementById('remote-host-password-toggle');
  if (!input || !btn) { return; }
  input.type = revealed ? 'text' : 'password';
  btn.setAttribute('aria-pressed', revealed ? 'true' : 'false');
  btn.setAttribute('aria-label', revealed ? t('Hide password') : t('Show password'));
  btn.classList.toggle('revealed', revealed);
}

function syncRemotePassphraseRevealUi(revealed) {
  const input = document.getElementById('remote-host-passphrase');
  const btn = document.getElementById('remote-host-passphrase-toggle');
  if (!input || !btn) { return; }
  input.type = revealed ? 'text' : 'password';
  btn.setAttribute('aria-pressed', revealed ? 'true' : 'false');
  btn.setAttribute('aria-label', revealed ? t('Hide passphrase') : t('Show passphrase'));
  btn.classList.toggle('revealed', revealed);
}

function resetRemotePasswordReveal() {
  syncRemotePasswordRevealUi(false);
  syncRemotePassphraseRevealUi(false);
}

function toggleRemotePasswordReveal() {
  const input = document.getElementById('remote-host-password');
  if (!input) { return; }
  syncRemotePasswordRevealUi(input.type !== 'text');
}

function toggleRemotePassphraseReveal() {
  const input = document.getElementById('remote-host-passphrase');
  if (!input) { return; }
  syncRemotePassphraseRevealUi(input.type !== 'text');
}

function updateRemoteEditorFields() {
  const editor = document.getElementById('remote-host-editor');
  const empty = document.getElementById('remote-editor-empty');
  if (!editor) { return; }
  const hasSelection = remoteEditingIndex >= 0 && remoteEditingIndex < remoteDraft.length;
  if (empty) { empty.classList.toggle('hidden', hasSelection); }
  if (!hasSelection) {
    editor.classList.add('hidden');
    resetRemotePasswordReveal();
    return;
  }
  const host = remoteDraft[remoteEditingIndex];
  editor.classList.remove('hidden');

  const titleEl = document.getElementById('remote-editor-title');
  if (titleEl) {
    titleEl.textContent = host.id
      ? tf('Edit Host · {name}', {name: remoteDisplayTarget(host)})
      : t('New Host');
  }
  const nameInput = document.getElementById('remote-host-name');
  const ipInput = document.getElementById('remote-host-ip');
  const userInput = document.getElementById('remote-host-username');
  const pwInput = document.getElementById('remote-host-password');
  const keyPathInput = document.getElementById('remote-host-key-path');
  const passInput = document.getElementById('remote-host-passphrase');
  if (nameInput && nameInput.value !== host.name) { nameInput.value = host.name; }
  ensureRemoteOsSelect();
  if (remoteOsSelect) { remoteOsSelect.setValue(normalizeRemoteOs(host.os)); }
  ensureRemoteAuthSelect();
  const authType = normalizeRemoteAuthType(host.auth_type);
  if (remoteAuthSelect) { remoteAuthSelect.setValue(authType); }
  if (ipInput && ipInput.value !== host.ip) { ipInput.value = host.ip; }
  if (userInput && userInput.value !== host.username) { userInput.value = host.username; }
  if (pwInput && pwInput.value !== host.password) { pwInput.value = host.password; }
  if (keyPathInput && keyPathInput.value !== host.private_key_path) {
    keyPathInput.value = host.private_key_path;
  }
  if (passInput && passInput.value !== host.passphrase) { passInput.value = host.passphrase; }

  const isKeyAuth = authType === 'publickey';
  const pwField = document.getElementById('remote-host-password-field');
  const keyPathField = document.getElementById('remote-host-key-path-field');
  const passField = document.getElementById('remote-host-passphrase-field');
  if (pwField) { pwField.classList.toggle('hidden', isKeyAuth); }
  if (keyPathField) { keyPathField.classList.toggle('hidden', !isKeyAuth); }
  if (passField) { passField.classList.toggle('hidden', !isKeyAuth); }

  const ipChanged = isRemoteIpChanged(host);
  if (pwInput) {
    pwInput.placeholder = (host.has_password && !ipChanged)
      ? t('Leave empty to keep saved password')
      : t('Enter password');
  }
  if (passInput) {
    if (host.clear_passphrase && !ipChanged) {
      passInput.placeholder = t('Saved passphrase will be cleared on Save');
    } else if (host.has_passphrase && !ipChanged) {
      passInput.placeholder = t('Leave empty to keep saved passphrase');
    } else {
      passInput.placeholder = t('Leave empty if key has no passphrase');
    }
  }
  const clearPassBtn = document.getElementById('remote-clear-passphrase-btn');
  if (clearPassBtn) {
    const showClear = isKeyAuth && Boolean(host.has_passphrase && !ipChanged);
    clearPassBtn.classList.toggle('hidden', !showClear);
    clearPassBtn.disabled = Boolean(host.clear_passphrase);
  }

  const keyRow = document.getElementById('remote-host-key-row');
  const fpEl = document.getElementById('remote-host-key-fp');
  const resetBtn = document.getElementById('remote-reset-host-key-btn');
  if (keyRow && fpEl && resetBtn) {
    const showKey = Boolean(host.host_key_fingerprint && !ipChanged);
    keyRow.classList.toggle('hidden', !showKey);
    if (showKey) {
      fpEl.textContent = host.reset_host_key
        ? t('Host key will be cleared on Save')
        : host.host_key_fingerprint;
      resetBtn.disabled = Boolean(host.reset_host_key);
    }
  }
}

function remoteHostIsDirty(host) {
  if (!host.id) { return true; }
  const saved = remoteSavedConfig.find((item) => item.id === host.id);
  if (!saved) { return true; }
  const authType = normalizeRemoteAuthType(host.auth_type);
  const authChanged = authType !== normalizeRemoteAuthType(saved.auth_type);
  const credChanged = authType === 'publickey'
    ? (host.private_key_path || '').trim() !== (saved.private_key_path || '').trim()
      || Boolean(host.passphrase)
      || Boolean(host.clear_passphrase)
    : Boolean(host.password);
  return (host.name || '').trim() !== (saved.name || '').trim()
    || normalizeRemoteOs(host.os) !== normalizeRemoteOs(saved.os)
    || (host.ip || '').trim() !== (saved.ip || '').trim()
    || (host.username || '').trim() !== (saved.username || '').trim()
    || authChanged
    || credChanged
    || Boolean(host.reset_host_key);
}

function renderRemoteHostsList() {
  const listEl = document.getElementById('remote-hosts-list');
  const summaryEl = document.getElementById('remote-hosts-summary');
  if (!listEl || !summaryEl) { return; }

  summaryEl.textContent = remoteDraft.length === 0
    ? t('0 host(s)')
    : tf('{n} host(s)', {n: remoteDraft.length});

  if (typeof clearSegmentList === 'function') {
    clearSegmentList(listEl);
  } else {
    listEl.replaceChildren();
  }
  if (remoteDraft.length === 0) {
    listEl.appendChild(domEl('p', 'nav-empty', t('No remote hosts configured yet.')));
    return;
  }

  remoteDraft.forEach((host, idx) => {
    const isEditing = idx === remoteEditingIndex;
    const isDirty = remoteHostIsDirty(host);
    const item = domEl(
      'button',
      'nav-item' + (isEditing ? ' selected' : '') + (isDirty ? ' dirty' : '')
    );
    item.type = 'button';
    if (isEditing) {
      item.setAttribute('aria-current', 'true');
    }
    item.appendChild(domEl('span', 'nav-slash', '◈'));
    item.appendChild(domEl('span', 'nav-name', remoteDisplayTarget(host)));
    const tags = domEl('span', 'nav-tags');
    const osLabel = remoteOsLabel(host.os);
    if (osLabel) {
      tags.appendChild(domEl('span', 'tag', t(osLabel)));
    }
    const isKeyAuth = normalizeRemoteAuthType(host.auth_type) === 'publickey';
    tags.appendChild(domEl('span', 'tag', isKeyAuth ? t('SSH Key') : t('Password')));
    if (!isRemoteIpChanged(host)) {
      if (host.host_key_fingerprint && !host.reset_host_key) {
        tags.appendChild(domEl('span', 'tag', t('Host key trusted')));
      } else if (host.reset_host_key) {
        tags.appendChild(domEl('span', 'tag', t('Host key reset pending')));
      }
    }
    item.appendChild(tags);
    item.addEventListener('click', () => selectRemoteHost(idx));
    listEl.appendChild(item);
  });
}

function renderRemoteView() {
  const statusEl = document.getElementById('remote-status');
  if (statusEl) {
    statusEl.textContent = remoteStatusText();
    statusEl.classList.toggle('error', remoteLoadError !== null);
    statusEl.classList.toggle('warn', remoteLoadError === null && Boolean(remoteWarning));
  }
  const addDisabled = remoteBaseline === null;
  for (const id of ['remote-add-host-btn', 'remote-empty-add-btn']) {
    const btn = document.getElementById(id);
    if (btn) { btn.disabled = addDisabled; }
  }
  refreshRemoteOsSelect();
  refreshRemoteAuthSelect();
  renderRemoteHostsList();
  updateRemoteEditorFields();
  syncRemotePasswordRevealUi(
    Boolean(document.getElementById('remote-host-password')
      && document.getElementById('remote-host-password').type === 'text')
  );
  syncRemotePassphraseRevealUi(
    Boolean(document.getElementById('remote-host-passphrase')
      && document.getElementById('remote-host-passphrase').type === 'text')
  );
}

function selectRemoteHost(index) {
  if (index < 0 || index >= remoteDraft.length) {
    remoteEditingIndex = -1;
  } else {
    remoteEditingIndex = index;
  }
  resetRemotePasswordReveal();
  renderRemoteView();
}

function addRemoteHost() {
  if (remoteBaseline === null) { return; }
  remoteDraft.push({
    id: '',
    name: '',
    os: '',
    ip: '',
    port: 22,
    username: '',
    auth_type: 'password',
    password: '',
    has_password: false,
    private_key_path: '',
    passphrase: '',
    has_passphrase: false,
    clear_passphrase: false,
    host_key_fingerprint: null,
    reset_host_key: false,
    saved_ip: '',
  });
  remoteEditingIndex = remoteDraft.length - 1;
  resetRemotePasswordReveal();
  renderRemoteView();
  refreshActionBars();
  const nameInput = document.getElementById('remote-host-name');
  if (nameInput && typeof nameInput.focus === 'function') {
    nameInput.focus();
  } else {
    const ipInput = document.getElementById('remote-host-ip');
    if (ipInput && typeof ipInput.focus === 'function') { ipInput.focus(); }
  }
}

function deleteRemoteHost(index) {
  if (index < 0 || index >= remoteDraft.length) { return; }
  remoteDraft.splice(index, 1);
  if (remoteEditingIndex === index) {
    remoteEditingIndex = -1;
  } else if (remoteEditingIndex > index) {
    remoteEditingIndex -= 1;
  }
  resetRemotePasswordReveal();
  renderRemoteView();
  refreshActionBars();
}

function closeRemoteEditor() {
  remoteEditingIndex = -1;
  resetRemotePasswordReveal();
  renderRemoteView();
}

function syncRemoteEditorToDraft() {
  if (remoteEditingIndex < 0 || remoteEditingIndex >= remoteDraft.length) { return; }
  const host = remoteDraft[remoteEditingIndex];
  const nameInput = document.getElementById('remote-host-name');
  const ipInput = document.getElementById('remote-host-ip');
  const userInput = document.getElementById('remote-host-username');
  const pwInput = document.getElementById('remote-host-password');
  const keyPathInput = document.getElementById('remote-host-key-path');
  const passInput = document.getElementById('remote-host-passphrase');
  if (nameInput) { host.name = nameInput.value; }
  if (remoteOsSelect) { host.os = normalizeRemoteOs(remoteOsSelect.value()); }
  if (remoteAuthSelect) { host.auth_type = normalizeRemoteAuthType(remoteAuthSelect.value()); }
  if (ipInput) { host.ip = ipInput.value; }
  if (userInput) { host.username = userInput.value; }
  if (pwInput) { host.password = pwInput.value; }
  if (keyPathInput) { host.private_key_path = keyPathInput.value; }
  if (passInput) {
    host.passphrase = passInput.value;
    if (host.passphrase) { host.clear_passphrase = false; }
  }
  renderRemoteHostsList();
  updateRemoteEditorFields();
  refreshActionBars();
}

function clearRemotePassphrase() {
  if (remoteEditingIndex < 0 || remoteEditingIndex >= remoteDraft.length) { return; }
  const host = remoteDraft[remoteEditingIndex];
  if (!host.has_passphrase) { return; }
  host.passphrase = '';
  host.clear_passphrase = true;
  renderRemoteView();
  refreshActionBars();
}

function resetRemoteHostKey() {
  if (remoteEditingIndex < 0 || remoteEditingIndex >= remoteDraft.length) { return; }
  const host = remoteDraft[remoteEditingIndex];
  if (!host.host_key_fingerprint) { return; }
  host.reset_host_key = true;
  renderRemoteView();
  refreshActionBars();
}

function applyRemoteServerPayload(payload) {
  const prevEditing = (remoteEditingIndex >= 0 && remoteEditingIndex < remoteDraft.length)
    ? remoteDraft[remoteEditingIndex]
    : null;
  remoteState = payload || {hosts: []};
  remoteLoadError = null;
  remoteWarning = payload && payload.warning ? payload.warning : null;
  const saved = cloneRemoteHosts((payload && payload.hosts) || []);
  remoteSavedConfig = cloneRemoteHosts(saved);
  remoteDraft = cloneRemoteHosts(saved);
  remoteBaseline = remoteComparableState(remoteDraft);
  if (prevEditing) {
    if (prevEditing.id) {
      remoteEditingIndex = remoteDraft.findIndex((host) => host.id === prevEditing.id);
    } else {
      const prevAddr = normalizeRemoteAddrKey(prevEditing.ip);
      const prevUser = (prevEditing.username || '').trim();
      remoteEditingIndex = (prevAddr || prevUser)
        ? remoteDraft.findIndex(
            (host) => normalizeRemoteAddrKey(host.ip) === prevAddr
              && (host.username || '').trim() === prevUser
          )
        : -1;
    }
  } else {
    remoteEditingIndex = -1;
  }
  resetRemotePasswordReveal();
  renderRemoteView();
  refreshActionBars();
  if (remoteWarning) {
    showToast(remoteWarning, 'error');
  }
}

function loadRemote(force) {
  ensureRemoteEventsBound();
  if (force && remoteDirty() && typeof confirm === 'function') {
    if (!confirm(t('Discard unsaved changes?'))) {
      return Promise.resolve();
    }
  }
  if (!force && remoteLoadingPromise) {
    return remoteLoadingPromise;
  }
  if (remoteBaseline === null) {
    renderRemoteView();
  }
  const promise = api('/api/remote')
    .then((payload) => {
      applyRemoteServerPayload(payload);
    })
    .catch((error) => {
      remoteLoadError = error && error.message ? error.message : String(error);
      renderRemoteView();
      showToast(remoteLoadError, 'error');
    })
    .finally(() => {
      if (remoteLoadingPromise === promise) {
        remoteLoadingPromise = null;
      }
    });
  remoteLoadingPromise = promise;
  return promise;
}

function saveRemote() {
  const payload = {
    hosts: remoteDraft.map((host) => ({
      id: host.id || '',
      name: (host.name || '').trim(),
      os: normalizeRemoteOs(host.os) || null,
      ip: (host.ip || '').trim(),
      username: (host.username || '').trim(),
      auth_type: normalizeRemoteAuthType(host.auth_type),
      password: host.password || '',
      private_key_path: (host.private_key_path || '').trim(),
      passphrase: host.passphrase || '',
      clear_passphrase: Boolean(host.clear_passphrase),
      reset_host_key: Boolean(host.reset_host_key),
    })),
  };
  return api('/api/remote', {method: 'PUT', body: JSON.stringify(payload)})
    .then((saved) => {
      applyRemoteServerPayload(saved);
      showToast(t('Remote hosts saved'), 'ok');
    })
    .catch((error) => {
      showToast(error && error.message ? error.message : String(error), 'error');
      throw error;
    });
}

function resetRemote() {
  remoteDraft = cloneRemoteHosts(remoteSavedConfig);
  remoteEditingIndex = -1;
  resetRemotePasswordReveal();
  renderRemoteView();
  refreshActionBars();
}

function ensureRemoteEventsBound() {
  if (remoteEventsBound) { return; }
  remoteEventsBound = true;

  const addBtn = document.getElementById('remote-add-host-btn');
  if (addBtn) { addBtn.addEventListener('click', addRemoteHost); }
  const emptyAddBtn = document.getElementById('remote-empty-add-btn');
  if (emptyAddBtn) { emptyAddBtn.addEventListener('click', addRemoteHost); }
  const closeBtn = document.getElementById('remote-editor-close-btn');
  if (closeBtn) { closeBtn.addEventListener('click', closeRemoteEditor); }
  const deleteBtn = document.getElementById('remote-editor-delete-btn');
  if (deleteBtn) {
    deleteBtn.addEventListener('click', () => {
      if (remoteEditingIndex >= 0) { deleteRemoteHost(remoteEditingIndex); }
    });
  }
  const pwToggle = document.getElementById('remote-host-password-toggle');
  if (pwToggle) { pwToggle.addEventListener('click', toggleRemotePasswordReveal); }
  const passToggle = document.getElementById('remote-host-passphrase-toggle');
  if (passToggle) { passToggle.addEventListener('click', toggleRemotePassphraseReveal); }
  const clearPassBtn = document.getElementById('remote-clear-passphrase-btn');
  if (clearPassBtn) { clearPassBtn.addEventListener('click', clearRemotePassphrase); }
  const resetKeyBtn = document.getElementById('remote-reset-host-key-btn');
  if (resetKeyBtn) { resetKeyBtn.addEventListener('click', resetRemoteHostKey); }

  ensureRemoteOsSelect();
  ensureRemoteAuthSelect();
  for (const id of [
    'remote-host-name',
    'remote-host-ip',
    'remote-host-username',
    'remote-host-password',
    'remote-host-key-path',
    'remote-host-passphrase',
  ]) {
    const el = document.getElementById(id);
    if (el) { el.addEventListener('input', syncRemoteEditorToDraft); }
  }
}

ensureRemoteEventsBound();
actionBars.remote = createActionBar('actions-remote', {
  isDirty: remoteDirty,
  save: saveRemote,
  reset: resetRemote,
});

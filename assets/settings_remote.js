// ===== 远程 SSH 终端主机设置视图（仅支持 IP、用户名、密码三项配置 + TOFU 指纹重置）=====
// 依赖 web.js（api/domEl/showToast）、i18n.js（t/tf）与 settings.js（actionBars/createActionBar/refreshActionBars）。

let remoteState = null;
let remoteSavedConfig = [];
let remoteDraft = [];
let remoteBaseline = null;
let remoteEditingIndex = -1;
let remoteLoadingPromise = null;
let remoteLoadError = null;
let remoteWarning = null;
let remoteEventsBound = false;

function cloneRemoteHosts(hosts) {
  return (Array.isArray(hosts) ? hosts : []).map((host) => ({
    id: typeof host.id === 'string' ? host.id : '',
    ip: typeof host.ip === 'string' ? host.ip : '',
    port: typeof host.port === 'number' ? host.port : 22,
    username: typeof host.username === 'string' ? host.username : '',
    password: typeof host.password === 'string' ? host.password : '',
    has_password: Boolean(host.has_password),
    host_key_fingerprint: typeof host.host_key_fingerprint === 'string' && host.host_key_fingerprint
      ? host.host_key_fingerprint
      : null,
    reset_host_key: Boolean(host.reset_host_key),
    saved_ip: typeof host.saved_ip === 'string' ? host.saved_ip : (typeof host.ip === 'string' ? host.ip : ''),
  }));
}

function remoteComparableState(hosts) {
  return JSON.stringify((Array.isArray(hosts) ? hosts : []).map((host) => ({
    id: host.id || '',
    ip: (host.ip || '').trim(),
    username: (host.username || '').trim(),
    password: host.password || '',
    reset_host_key: Boolean(host.reset_host_key),
  })));
}

function remoteDirty() {
  if (remoteBaseline === null) { return false; }
  return remoteComparableState(remoteDraft) !== remoteBaseline;
}

function remoteDisplayTarget(host) {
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
  btn.classList.toggle('is-revealed', revealed);
}

function resetRemotePasswordReveal() {
  syncRemotePasswordRevealUi(false);
}

function toggleRemotePasswordReveal() {
  const input = document.getElementById('remote-host-password');
  if (!input) { return; }
  syncRemotePasswordRevealUi(input.type !== 'text');
}

function updateRemoteEditorFields() {
  const editor = document.getElementById('remote-host-editor');
  if (!editor) { return; }
  if (remoteEditingIndex < 0 || remoteEditingIndex >= remoteDraft.length) {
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
  const ipInput = document.getElementById('remote-host-ip');
  const userInput = document.getElementById('remote-host-username');
  const pwInput = document.getElementById('remote-host-password');
  if (ipInput && ipInput.value !== host.ip) { ipInput.value = host.ip; }
  if (userInput && userInput.value !== host.username) { userInput.value = host.username; }
  if (pwInput && pwInput.value !== host.password) { pwInput.value = host.password; }

  const ipChanged = Boolean(host.id && host.saved_ip && host.ip.trim() !== host.saved_ip.trim());
  if (pwInput) {
    pwInput.placeholder = (host.has_password && !ipChanged)
      ? t('Leave empty to keep saved password')
      : t('Enter password');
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

function renderRemoteHostsList() {
  const listEl = document.getElementById('remote-hosts-list');
  const summaryEl = document.getElementById('remote-hosts-summary');
  if (!listEl || !summaryEl) { return; }

  summaryEl.textContent = remoteDraft.length === 0
    ? t('0 host(s)')
    : tf('{n} host(s)', {n: remoteDraft.length});

  listEl.replaceChildren();
  if (remoteDraft.length === 0) {
    listEl.appendChild(domEl('p', {
      className: 'status',
      text: t('No remote hosts configured yet.'),
    }));
    return;
  }

  remoteDraft.forEach((host, idx) => {
    const isEditing = idx === remoteEditingIndex;
    const card = domEl('div', {
      className: 'remote-host-card' + (isEditing ? ' is-editing' : ''),
    });

    const head = domEl('div', {className: 'remote-host-head'});
    const titleWrap = domEl('div', {className: 'remote-host-title'});
    titleWrap.appendChild(domEl('span', {
      className: 'remote-host-name',
      text: remoteDisplayTarget(host),
    }));
    if (host.host_key_fingerprint && !host.reset_host_key) {
      titleWrap.appendChild(domEl('span', {
        className: 'remote-badge',
        text: t('Host key trusted'),
      }));
    } else if (host.reset_host_key) {
      titleWrap.appendChild(domEl('span', {
        className: 'remote-badge warn',
        text: t('Host key reset pending'),
      }));
    }

    const actions = domEl('div', {className: 'remote-host-actions'});
    const editBtn = domEl('button', {
      type: 'button',
      className: 'ghost',
      text: t('Edit'),
    });
    editBtn.addEventListener('click', () => selectRemoteHost(idx));
    const delBtn = domEl('button', {
      type: 'button',
      className: 'ghost danger',
      text: t('Delete'),
    });
    delBtn.addEventListener('click', () => deleteRemoteHost(idx));
    actions.appendChild(editBtn);
    actions.appendChild(delBtn);

    head.appendChild(titleWrap);
    head.appendChild(actions);

    const meta = domEl('div', {className: 'remote-host-meta'});
    meta.appendChild(domEl('span', {
      text: t('IP') + ': ' + ((host.ip || '').trim() || '—'),
    }));
    meta.appendChild(domEl('span', {
      text: t('Username') + ': ' + ((host.username || '').trim() || '—'),
    }));
    const pwLabel = host.password
      ? t('Password staged (unsaved)')
      : (host.has_password ? t('Password saved') : t('Password required'));
    meta.appendChild(domEl('span', {text: pwLabel}));

    card.appendChild(head);
    card.appendChild(meta);
    listEl.appendChild(card);
  });
}

function renderRemoteView() {
  const statusEl = document.getElementById('remote-status');
  if (statusEl) {
    statusEl.textContent = remoteStatusText();
    statusEl.classList.toggle('error', remoteLoadError !== null);
  }
  renderRemoteHostsList();
  updateRemoteEditorFields();
  syncRemotePasswordRevealUi(
    Boolean(document.getElementById('remote-host-password')
      && document.getElementById('remote-host-password').type === 'text')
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
  remoteDraft.push({
    id: '',
    ip: '',
    port: 22,
    username: '',
    password: '',
    has_password: false,
    host_key_fingerprint: null,
    reset_host_key: false,
    saved_ip: '',
  });
  remoteEditingIndex = remoteDraft.length - 1;
  resetRemotePasswordReveal();
  renderRemoteView();
  refreshActionBars();
  const ipInput = document.getElementById('remote-host-ip');
  if (ipInput && typeof ipInput.focus === 'function') { ipInput.focus(); }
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
  const ipInput = document.getElementById('remote-host-ip');
  const userInput = document.getElementById('remote-host-username');
  const pwInput = document.getElementById('remote-host-password');
  if (ipInput) { host.ip = ipInput.value; }
  if (userInput) { host.username = userInput.value; }
  if (pwInput) { host.password = pwInput.value; }
  renderRemoteHostsList();
  updateRemoteEditorFields();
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
  remoteState = payload || {hosts: []};
  remoteLoadError = null;
  remoteWarning = payload && payload.warning ? payload.warning : null;
  const saved = cloneRemoteHosts((payload && payload.hosts) || []);
  remoteSavedConfig = cloneRemoteHosts(saved);
  remoteDraft = cloneRemoteHosts(saved);
  remoteBaseline = remoteComparableState(remoteDraft);
  if (remoteEditingIndex >= remoteDraft.length) {
    remoteEditingIndex = -1;
  }
  resetRemotePasswordReveal();
  renderRemoteView();
  refreshActionBars();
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
  const promise = api('GET', '/api/remote')
    .then((payload) => {
      applyRemoteServerPayload(payload);
    })
    .catch((error) => {
      remoteLoadError = error && error.message ? error.message : String(error);
      renderRemoteView();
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
      ip: (host.ip || '').trim(),
      username: (host.username || '').trim(),
      password: host.password || '',
      reset_host_key: Boolean(host.reset_host_key),
    })),
  };
  return api('PUT', '/api/remote', payload).then((saved) => {
    applyRemoteServerPayload(saved);
    showToast(t('Remote hosts saved'));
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
  const closeBtn = document.getElementById('remote-editor-close-btn');
  if (closeBtn) { closeBtn.addEventListener('click', closeRemoteEditor); }
  const pwToggle = document.getElementById('remote-host-password-toggle');
  if (pwToggle) { pwToggle.addEventListener('click', toggleRemotePasswordReveal); }
  const resetKeyBtn = document.getElementById('remote-reset-host-key-btn');
  if (resetKeyBtn) { resetKeyBtn.addEventListener('click', resetRemoteHostKey); }

  for (const id of ['remote-host-ip', 'remote-host-username', 'remote-host-password']) {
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

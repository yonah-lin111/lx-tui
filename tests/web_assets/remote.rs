//! Settings -> Remote 视图的前端资源与脏态保存往返契约测试。

use std::process::Command;

use super::{assets_dir, node_available, read, view_markup};

#[test]
fn remote_view_dom_ids_inputs_and_no_external_urls() {
    let html = read("web.html");
    let js = read("settings_remote.js");
    let settings_js = read("settings.js");
    let view = view_markup(&html, "view-remote");

    for id in [
        "tab-remote",
        "view-remote",
        "actions-remote",
        "remote-status",
        "remote-hosts-summary",
        "remote-add-host-btn",
        "remote-empty-add-btn",
        "remote-resizer",
        "remote-hosts-list",
        "remote-editor-empty",
        "remote-host-editor",
        "remote-editor-title",
        "remote-editor-close-btn",
        "remote-editor-delete-btn",
        "remote-host-name",
        "remote-host-os-select",
        "remote-host-ip",
        "remote-host-username",
        "remote-host-auth-select",
        "remote-host-password-field",
        "remote-host-password",
        "remote-host-password-toggle",
        "remote-host-key-path-field",
        "remote-host-key-path",
        "remote-host-passphrase-field",
        "remote-host-passphrase",
        "remote-host-passphrase-toggle",
        "remote-clear-passphrase-btn",
        "remote-host-key-row",
        "remote-host-key-fp",
        "remote-reset-host-key-btn",
        "remote-reload-btn",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing id={id}"
        );
    }

    // 严格核对：编辑表单内保留 Name、IP、Username、Password、Private Key Path、Key Passphrase 六个 <input> 控件。
    assert_eq!(
        view.matches("<input ").count(),
        6,
        "view-remote must have 6 input fields (Name, IP, Username, Password, Private Key Path, Key Passphrase)"
    );
    assert!(
        !js.contains(".innerHTML"),
        "settings_remote.js must not use innerHTML"
    );
    assert!(
        !js.contains("http://") && !js.contains("https://"),
        "settings_remote.js must not contain external URLs"
    );
    assert!(
        settings_js.contains("'remote'"),
        "settings.js must register 'remote' tab"
    );
}

#[test]
fn remote_dirty_save_reset_and_host_key_reset_round_trip() {
    if !node_available() {
        return;
    }
    let script = format!(
        r#"
const fs = require('fs');
const vm = require('vm');
const assert = require('assert');
const dir = {dir:?};

function makeEl(id) {{
  const listeners = {{}};
  const attrs = {{}};
  const classes = new Set();
  return {{
    id,
    value: '',
    type: (id === 'remote-host-password' || id === 'remote-host-passphrase') ? 'password' : 'text',
    placeholder: '',
    textContent: '',
    disabled: false,
    children: [],
    classList: {{
      add: (c) => classes.add(c),
      remove: (c) => classes.delete(c),
      toggle: (c, f) => (f === undefined ? (classes.has(c) ? classes.delete(c) : classes.add(c)) : (f ? classes.add(c) : classes.delete(c))),
      contains: (c) => classes.has(c),
    }},
    setAttribute: (k, v) => {{ attrs[k] = String(v); }},
    getAttribute: (k) => attrs[k] || null,
    addEventListener: (ev, fn) => {{ (listeners[ev] = listeners[ev] || []).push(fn); }},
    dispatch: (ev) => {{ (listeners[ev] || []).forEach((fn) => fn()); }},
    appendChild: function(child) {{ this.children.push(child); return child; }},
    replaceChildren: function(...items) {{ this.children = items; }},
    focus: () => {{}},
  }};
}}

const els = {{}};
for (const id of [
  'actions-remote', 'remote-status', 'remote-hosts-summary', 'remote-add-host-btn',
  'remote-empty-add-btn', 'remote-hosts-list', 'remote-editor-empty', 'remote-host-editor',
  'remote-editor-title', 'remote-editor-close-btn', 'remote-editor-delete-btn',
  'remote-host-name', 'remote-host-os-select', 'remote-host-auth-select',
  'remote-host-ip', 'remote-host-username',
  'remote-host-password-field', 'remote-host-password', 'remote-host-password-toggle',
  'remote-host-key-path-field', 'remote-host-key-path',
  'remote-host-passphrase-field', 'remote-host-passphrase', 'remote-host-passphrase-toggle',
  'remote-clear-passphrase-btn',
  'remote-host-key-row', 'remote-host-key-fp', 'remote-reset-host-key-btn', 'remote-reload-btn'
]) {{
  els[id] = makeEl(id);
}}

let lastPut = null;
const toasts = [];
let confirmResult = false;
let failNextGet = true;
let failNextPut = false;
let getHostsOverride = null;
let getWarningOverride = null;
let clearSegmentCalls = 0;
const ctx = {{
  document: {{
    getElementById: (id) => els[id] || null,
    createElement: (tag) => makeEl(tag),
  }},
  domEl: (tag, className, text) => {{
    const el = makeEl(tag);
    if (className) el.className = className;
    if (text !== undefined && text !== null) el.textContent = String(text);
    return el;
  }},
  clearSegmentList: (container) => {{
    clearSegmentCalls += 1;
    container.children = container.children.filter((c) => c.classList && c.classList.contains('seg-pill'));
  }},
  t: (s) => s,
  tf: (s, vars) => s.replace(/\{{(\w+)\}}/g, (_, k) => String(vars[k])),
  createSelect: (_host, opts) => {{
    let current = opts.value || '';
    return {{
      value: () => current,
      setValue: (v) => {{ current = String(v || ''); }},
      triggerChange: (v) => {{ current = String(v || ''); if (opts.onChange) opts.onChange(current); }},
      setOptions: (_o, v) => {{ if (v !== undefined) current = String(v || ''); }},
      setAriaLabel: () => {{}},
    }};
  }},
  showToast: (message, level) => toasts.push({{ message, level }}),
  confirm: () => confirmResult,
  actionBars: {{}},
  createActionBar: (_host, ctrl) => ctrl,
  refreshActionBars: () => {{}},
  api: (path, options) => {{
    const method = (options && options.method) ? options.method : 'GET';
    if (method === 'GET' && path === '/api/remote') {{
      if (failNextGet) {{
        failNextGet = false;
        return Promise.reject(new Error('network offline'));
      }}
      const hosts = getHostsOverride || [{{
        id: 'remote-1',
        ip: '192.168.1.20',
        port: 22,
        username: 'ubuntu',
        has_password: true,
        host_key_fingerprint: 'SHA256:fp1'
      }}];
      const payload = {{ hosts }};
      if (getWarningOverride) {{
        payload.warning = getWarningOverride;
      }}
      return Promise.resolve(payload);
    }}
    if (method === 'PUT' && path === '/api/remote') {{
      if (failNextPut) {{
        failNextPut = false;
        return Promise.reject(new Error('host #1: password is required'));
      }}
      const body = JSON.parse((options && options.body) || '{{}}');
      lastPut = body;
      return Promise.resolve({{
        hosts: body.hosts.map((h, i) => ({{
          id: h.id || ('remote-' + (i + 1)),
          name: h.name || '',
          os: h.os || undefined,
          ip: h.ip,
          port: 22,
          username: h.username,
          auth_type: h.auth_type || 'password',
          has_password: (h.auth_type || 'password') === 'password',
          private_key_path: h.auth_type === 'publickey' ? (h.private_key_path || '') : '',
          has_passphrase: h.auth_type === 'publickey'
            ? (Boolean(h.passphrase) || (!h.clear_passphrase && h.id === 'remote-key'))
            : false,
          host_key_fingerprint: h.reset_host_key ? undefined : 'SHA256:fp1'
        }}))
      }});
    }}
    return Promise.reject(new Error('unexpected ' + method + ' ' + path));
  }},
  console,
  Promise,
}};

vm.createContext(ctx);
vm.runInContext(fs.readFileSync(dir + '/settings_remote.js', 'utf8'), ctx);

(async () => {{
  // 0. 首次加载未完成/失败时（remoteBaseline === null）：禁用添加按钮，addRemoteHost 为 no-op，并弹出 error toast。
  ctx.renderRemoteView();
  assert.strictEqual(els['remote-add-host-btn'].disabled, true);
  assert.strictEqual(els['remote-empty-add-btn'].disabled, true);
  ctx.addRemoteHost();
  assert.strictEqual(vm.runInContext('remoteDraft.length', ctx), 0, 'addRemoteHost ignored before baseline');

  await ctx.loadRemote(false);
  assert.strictEqual(els['remote-add-host-btn'].disabled, true, 'add button stays disabled after initial load error');
  assert.strictEqual(els['remote-empty-add-btn'].disabled, true);
  assert.strictEqual(els['remote-status'].classList.contains('error'), true);
  assert.ok(toasts.some((item) => item.message === 'network offline' && item.level === 'error'));

  // 1. 首次成功 GET（含 warning）：恢复添加按钮、设置 warn 样式并弹出 warning error toast。
  const pill = makeEl('span');
  pill.classList.add('seg-pill');
  els['remote-hosts-list'].appendChild(pill);
  getWarningOverride = 'remote.json repaired';
  await ctx.loadRemote(false);
  getWarningOverride = null;
  assert.strictEqual(els['remote-add-host-btn'].disabled, false);
  assert.strictEqual(els['remote-empty-add-btn'].disabled, false);
  assert.strictEqual(els['remote-status'].classList.contains('warn'), true);
  assert.ok(toasts.some((item) => item.message === 'remote.json repaired' && item.level === 'error'));
  assert.ok(clearSegmentCalls > 0, 'renderRemoteHostsList must use clearSegmentList');
  assert.strictEqual(els['remote-hosts-list'].children[0], pill, '.seg-pill preserved across rerender');
  assert.strictEqual(ctx.remoteDirty(), false, 'clean right after GET');

  // 2. :22 与 IPv6 地址规范化等价判断，以及 isRemoteIpChanged 联动密码提示与 TOFU 标签。
  assert.strictEqual(ctx.normalizeRemoteAddrKey('1.2.3.4'), ctx.normalizeRemoteAddrKey('1.2.3.4:22'));
  assert.strictEqual(ctx.normalizeRemoteAddrKey('::1'), ctx.normalizeRemoteAddrKey('[::1]'));
  assert.strictEqual(ctx.normalizeRemoteAddrKey('::1'), ctx.normalizeRemoteAddrKey('[::1]:22'));
  assert.notStrictEqual(ctx.normalizeRemoteAddrKey('1.2.3.4:22'), ctx.normalizeRemoteAddrKey('1.2.3.4:2222'));

  ctx.selectRemoteHost(0);
  const selectedItem = els['remote-hosts-list'].children.find((c) => c.className && c.className.includes('nav-item'));
  assert.strictEqual(selectedItem.getAttribute('aria-current'), 'true');
  assert.strictEqual(els['remote-host-password'].placeholder, 'Leave empty to keep saved password');
  assert.strictEqual(els['remote-host-key-row'].classList.contains('hidden'), false);

  const tagsOf = (item) => {{
    const box = item.children.find((c) => c.className === 'nav-tags');
    return box ? box.children : [];
  }};

  // 改为等价的 :22 写法：不算 IP 变更，保留密码占位、指纹行与列表标签。
  els['remote-host-ip'].value = '192.168.1.20:22';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(els['remote-host-password'].placeholder, 'Leave empty to keep saved password');
  assert.strictEqual(els['remote-host-key-row'].classList.contains('hidden'), false);
  const sameAddrItem = els['remote-hosts-list'].children.find((c) => c.className && c.className.includes('nav-item'));
  assert.ok(tagsOf(sameAddrItem).some((c) => c.textContent === 'Host key trusted'));

  // 改为不同端口 :2222：视作 IP 变更，要求新密码并隐藏指纹行与指纹标签（认证方式标签保留）。
  els['remote-host-ip'].value = '192.168.1.20:2222';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(els['remote-host-password'].placeholder, 'Enter password');
  assert.strictEqual(els['remote-host-key-row'].classList.contains('hidden'), true);
  const changedAddrItem = els['remote-hosts-list'].children.find((c) => c.className && c.className.includes('nav-item'));
  assert.strictEqual(tagsOf(changedAddrItem).some((c) => c.textContent === 'Host key trusted'), false);
  assert.ok(tagsOf(changedAddrItem).some((c) => c.className === 'tag' && c.textContent === 'Password'));

  // 恢复原 IP 并标记重置主机指纹。
  els['remote-host-ip'].value = '192.168.1.20';
  ctx.syncRemoteEditorToDraft();
  ctx.resetRemoteHostKey();
  assert.strictEqual(ctx.remoteDirty(), true, 'reset host key marks dirty');

  // 脏态下 Reload 取消时不发请求。
  confirmResult = false;
  await ctx.loadRemote(true);
  assert.strictEqual(ctx.remoteDirty(), true);

  // PUT 失败时弹出 error toast 并继续 reject。
  failNextPut = true;
  let putRejected = false;
  try {{
    await ctx.saveRemote();
  }} catch (err) {{
    putRejected = true;
    assert.strictEqual(err.message, 'host #1: password is required');
  }}
  assert.strictEqual(putRejected, true, 'saveRemote must rethrow on PUT error');
  assert.ok(toasts.some((item) => item.message === 'host #1: password is required' && item.level === 'error'));

  // 保存成功后提交 reset_host_key、弹出 ok toast 并恢复干净态。
  await ctx.saveRemote();
  assert.strictEqual(lastPut.hosts.length, 1);
  assert.strictEqual(lastPut.hosts[0].reset_host_key, true);
  assert.strictEqual(ctx.remoteDirty(), false);
  assert.ok(toasts.some((item) => item.message === 'Remote hosts saved' && item.level === 'ok'));

  // 新增主机并保存（含自定义名称与 OS）：列表优先显示名称，不显示 @ip；applyRemoteServerPayload 按 (ip, username) 保留选中。
  ctx.addRemoteHost();
  els['remote-host-name'].value = 'win-box';
  vm.runInContext("remoteOsSelect.setValue('windows')", ctx);
  els['remote-host-ip'].value = '10.0.0.8:2222';
  els['remote-host-username'].value = 'dev';
  els['remote-host-password'].value = 'pw';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(ctx.remoteDirty(), true);
  const namedItem = els['remote-hosts-list'].children.filter((c) => c.className && c.className.includes('nav-item'))[1];
  assert.ok(namedItem.children.some((c) => c.className === 'nav-name' && c.textContent === 'win-box'));
  assert.ok(!namedItem.children.some((c) => c.className === 'nav-name' && c.textContent.includes('@')));
  assert.ok(tagsOf(namedItem).some((c) => c.className === 'tag' && c.textContent === 'Windows'));
  await ctx.saveRemote();
  assert.strictEqual(lastPut.hosts[1].name, 'win-box');
  assert.strictEqual(lastPut.hosts[1].os, 'windows');
  assert.strictEqual(vm.runInContext('remoteEditingIndex', ctx), 1, 'new host remains selected after save');

  // Reload 时列表顺序变化：按 id 保留选中项；目标被删除时置为 -1。
  getHostsOverride = [
    {{ id: 'remote-2', ip: '10.0.0.8:2222', port: 2222, username: 'dev', has_password: true }},
    {{ id: 'remote-1', ip: '192.168.1.20', port: 22, username: 'ubuntu', has_password: true }}
  ];
  await ctx.loadRemote(true);
  assert.strictEqual(vm.runInContext('remoteEditingIndex', ctx), 0, 'editing index tracks host by id across reorder');

  getHostsOverride = [
    {{ id: 'remote-1', ip: '192.168.1.20', port: 22, username: 'ubuntu', has_password: true }}
  ];
  await ctx.loadRemote(true);
  assert.strictEqual(vm.runInContext('remoteEditingIndex', ctx), -1, 'editing index clears when edited host removed');

  // 新增 SSH Key 主机：验证认证下拉显隐切换、列表 SSH Key 标签、保存与清除口令流程。
  ctx.addRemoteHost();
  vm.runInContext("remoteAuthSelect.setValue('publickey')", ctx);
  els['remote-host-name'].value = 'key-box';
  els['remote-host-ip'].value = '10.0.0.12';
  els['remote-host-username'].value = 'ubuntu';
  els['remote-host-key-path'].value = '~/.ssh/id_ed25519';
  els['remote-host-passphrase'].value = 'secret-pass';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(els['remote-host-password-field'].classList.contains('hidden'), true);
  assert.strictEqual(els['remote-host-key-path-field'].classList.contains('hidden'), false);
  assert.strictEqual(els['remote-host-passphrase-field'].classList.contains('hidden'), false);
  const keyItem = els['remote-hosts-list'].children.filter((c) => c.className && c.className.includes('nav-item'))[1];
  assert.ok(tagsOf(keyItem).some((c) => c.className === 'tag' && c.textContent === 'SSH Key'));
  ctx.toggleRemotePassphraseReveal();
  assert.strictEqual(els['remote-host-passphrase'].type, 'text');
  await ctx.saveRemote();
  assert.strictEqual(els['remote-host-passphrase'].type, 'password', 'save resets passphrase reveal');
  assert.strictEqual(lastPut.hosts[1].auth_type, 'publickey');
  assert.strictEqual(lastPut.hosts[1].private_key_path, '~/.ssh/id_ed25519');
  assert.strictEqual(lastPut.hosts[1].passphrase, 'secret-pass');
  assert.strictEqual(els['remote-clear-passphrase-btn'].classList.contains('hidden'), false);

  // 边界 1：切换 auth_type 输入无关密码再切回 publickey，不误报脏态。
  vm.runInContext("remoteAuthSelect.triggerChange('password')", ctx);
  els['remote-host-password'].value = 'temp-pw';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(ctx.remoteDirty(), true);
  vm.runInContext("remoteAuthSelect.triggerChange('publickey')", ctx);
  assert.strictEqual(ctx.remoteDirty(), false, 'switching back to publickey ignores hidden password draft');

  // 边界 2：标记 clear_passphrase 后改 IP，清除按钮隐藏且 placeholder 不再显示待清除提示；切走 auth_type 复位 clear_passphrase。
  ctx.clearRemotePassphrase();
  assert.strictEqual(ctx.remoteDirty(), true);
  assert.strictEqual(els['remote-clear-passphrase-btn'].disabled, true);
  assert.strictEqual(els['remote-host-passphrase'].placeholder, 'Saved passphrase will be cleared on Save');
  els['remote-host-ip'].value = '10.0.0.99';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(els['remote-clear-passphrase-btn'].classList.contains('hidden'), true);
  assert.strictEqual(els['remote-host-passphrase'].placeholder, 'Leave empty if key has no passphrase');
  els['remote-host-ip'].value = '10.0.0.12';
  ctx.syncRemoteEditorToDraft();
  vm.runInContext("remoteAuthSelect.triggerChange('password')", ctx);
  vm.runInContext("remoteAuthSelect.triggerChange('publickey')", ctx);
  assert.strictEqual(els['remote-clear-passphrase-btn'].disabled, false, 'auth switch resets clear_passphrase');

  ctx.clearRemotePassphrase();
  await ctx.saveRemote();
  assert.strictEqual(lastPut.hosts[1].clear_passphrase, true);

  // 新增主机并 Reset 回滚。
  ctx.addRemoteHost();
  els['remote-host-ip'].value = '10.0.0.9';
  els['remote-host-username'].value = 'ops';
  els['remote-host-password'].value = 'pw';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(ctx.remoteDirty(), true);
  ctx.resetRemote();
  assert.strictEqual(ctx.remoteDirty(), false);
  assert.strictEqual(vm.runInContext('remoteDraft.length', ctx), 2);
}})().catch((err) => {{
  console.error(err);
  process.exit(1);
}});
"#,
        dir = assets_dir().display().to_string()
    );
    let output = Command::new("node")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "node remote round-trip failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

//! Settings -> Remote 视图的前端资源与脏态保存往返契约测试。

use std::process::Command;

use super::{assets_dir, node_available, read, view_markup};

#[test]
fn remote_view_dom_ids_strict_three_inputs_and_no_external_urls() {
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
        "remote-host-ip",
        "remote-host-username",
        "remote-host-password",
        "remote-host-password-toggle",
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

    // 严格核对：编辑表单内仅保留 IP、Username、Password 三个 <input> 控件。
    assert_eq!(
        view.matches("<input ").count(),
        3,
        "view-remote must have strictly 3 input fields (IP, Username, Password)"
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
    type: id === 'remote-host-password' ? 'password' : 'text',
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
  'remote-host-ip', 'remote-host-username', 'remote-host-password', 'remote-host-password-toggle',
  'remote-host-key-row', 'remote-host-key-fp', 'remote-reset-host-key-btn', 'remote-reload-btn'
]) {{
  els[id] = makeEl(id);
}}

let lastPut = null;
const toasts = [];
let confirmResult = false;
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
  t: (s) => s,
  tf: (s, vars) => s.replace(/\{{(\w+)\}}/g, (_, k) => String(vars[k])),
  showToast: (m) => toasts.push(m),
  confirm: () => confirmResult,
  actionBars: {{}},
  createActionBar: (_host, ctrl) => ctrl,
  refreshActionBars: () => {{}},
  api: (path, options) => {{
    const method = (options && options.method) ? options.method : 'GET';
    if (method === 'GET' && path === '/api/remote') {{
      return Promise.resolve({{
        hosts: [{{
          id: 'remote-1',
          ip: '192.168.1.20',
          port: 22,
          username: 'ubuntu',
          has_password: true,
          host_key_fingerprint: 'SHA256:fp1'
        }}]
      }});
    }}
    if (method === 'PUT' && path === '/api/remote') {{
      const body = JSON.parse((options && options.body) || '{{}}');
      lastPut = body;
      return Promise.resolve({{
        hosts: body.hosts.map((h, i) => ({{
          id: h.id || ('remote-' + (i + 1)),
          ip: h.ip,
          port: 22,
          username: h.username,
          has_password: true,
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
  await ctx.loadRemote(false);
  assert.strictEqual(ctx.remoteDirty(), false, 'clean right after GET');

  // 选中已有主机，查看密码占位并标记重置主机指纹。
  ctx.selectRemoteHost(0);
  assert.strictEqual(els['remote-host-password'].placeholder, 'Leave empty to keep saved password');
  assert.strictEqual(els['remote-host-key-row'].classList.contains('hidden'), false);
  ctx.resetRemoteHostKey();
  assert.strictEqual(ctx.remoteDirty(), true, 'reset host key marks dirty');

  // 脏态下 Reload 取消时不发请求。
  confirmResult = false;
  await ctx.loadRemote(true);
  assert.strictEqual(ctx.remoteDirty(), true);

  // 保存后提交 reset_host_key 并恢复干净态。
  await ctx.saveRemote();
  assert.strictEqual(lastPut.hosts.length, 1);
  assert.strictEqual(lastPut.hosts[0].reset_host_key, true);
  assert.strictEqual(ctx.remoteDirty(), false);
  assert.ok(toasts.includes('Remote hosts saved'));

  // 新增主机并 Reset 回滚。
  ctx.addRemoteHost();
  els['remote-host-ip'].value = '10.0.0.8:2222';
  els['remote-host-username'].value = 'dev';
  els['remote-host-password'].value = 'pw';
  ctx.syncRemoteEditorToDraft();
  assert.strictEqual(ctx.remoteDirty(), true);
  ctx.resetRemote();
  assert.strictEqual(ctx.remoteDirty(), false);
  assert.strictEqual(vm.runInContext('remoteDraft.length', ctx), 1);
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

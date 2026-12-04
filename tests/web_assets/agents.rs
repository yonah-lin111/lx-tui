//! Settings -> Agents 视图的前端资源、安全约束与交互行为契约测试。

use std::process::Command;

use super::{assets_dir, node_available, read};

#[test]
fn agents_view_dom_ids_and_security_constraints() {
    let html = read("web.html");
    let js = read("settings_agents.js");
    let settings_js = read("settings.js");
    let dict = read("i18n_dict.js");

    for id in [
        "tab-agents",
        "view-agents",
        "agents-check-status",
        "agents-refresh-btn",
        "agents-check-btn",
        "agents-note",
        "agents-list",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing id={id}"
        );
    }

    assert!(
        !js.contains(".innerHTML"),
        "settings_agents.js must not use innerHTML"
    );
    assert!(
        !js.contains("http://") && !js.contains("https://"),
        "settings_agents.js must not contain external URLs"
    );
    assert!(
        settings_js.contains("'agents'"),
        "settings.js must register 'agents' tab"
    );
    assert!(
        dict.contains("'Check Updates'"),
        "i18n_dict.js must translate Agents UI labels"
    );
    let css = read("settings.css");
    assert!(
        css.contains(
            ".agents-grid { display: flex; flex-direction: column; gap: 12px; width: 100%; }"
        ),
        "Agents cards must stack vertically at 100% width"
    );
    assert!(
        js.contains("agent-acp-box") && js.contains("acpTypeLabel"),
        "Agents card must render ACP type details"
    );
}

#[test]
fn agents_load_auto_checks_updates_and_polls_action_jobs() {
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
    textContent: '',
    className: '',
    style: {{}},
    disabled: false,
    scrollTop: 0,
    scrollHeight: 100,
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
  }};
}}

const els = {{}};
for (const id of [
  'agents-check-status', 'agents-refresh-btn', 'agents-check-btn', 'agents-note', 'agents-list'
]) {{
  els[id] = makeEl(id);
}}

const calls = [];
const toasts = [];
let intervalFn = null;
let cleared = 0;

const sampleCards = (adapterInstalled, latestVer) => ([
  {{
    id: 'codex',
    displayName: 'Codex',
    description: 'OpenAI Codex CLI; Hybrid delegation uses official codex-acp adapter.',
    acpMode: 'adapter',
    acpTypeLabel: 'External ACP Adapter (codex-acp)',
    acpTypeDetail: 'Connects via @agentclientprotocol/codex-acp over stdio ACP; requires Codex CLI and codex-acp.',
    hybridReady: adapterInstalled,
    cli: {{
      targetId: 'codex',
      label: 'Codex CLI',
      installed: true,
      binaryPath: '/opt/homebrew/bin/codex',
      installSource: 'homebrew',
      currentVersion: '0.167.1',
      latestVersion: latestVer,
      updateAvailable: Boolean(latestVer),
      remoteStatus: latestVer ? 'ok' : 'idle',
      remoteError: null,
      installCommand: 'npm install -g @openai/codex@latest',
      updateCommand: 'codex update',
      activeJobId: null,
    }},
    adapter: {{
      targetId: 'codex-acp',
      label: 'Codex ACP Adapter',
      installed: adapterInstalled,
      binaryPath: adapterInstalled ? '/usr/local/bin/codex-acp' : null,
      installSource: adapterInstalled ? 'npm' : null,
      currentVersion: adapterInstalled ? '2.13.0' : null,
      latestVersion: '2.13.0',
      updateAvailable: false,
      remoteStatus: latestVer ? 'ok' : 'idle',
      remoteError: null,
      installCommand: 'npm install -g @agentclientprotocol/codex-acp@latest',
      updateCommand: 'npm install -g @agentclientprotocol/codex-acp@latest',
      activeJobId: null,
    }},
  }}
]);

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
  onWebLangChange: () => {{}},
  showToast: (message, kind) => toasts.push({{ message, kind }}),
  setInterval: (fn) => {{ intervalFn = fn; return 42; }},
  clearInterval: () => {{ cleared += 1; intervalFn = null; }},
  Date,
  encodeURIComponent,
  api: async (path, opts) => {{
    calls.push({{ path, method: (opts && opts.method) || 'GET', body: opts && opts.body }});
    if (path === '/api/agents') {{
      return {{ agents: sampleCards(false, null), jobs: [] }};
    }}
    if (path === '/api/agents/check-updates') {{
      return {{ agents: sampleCards(false, '0.174.0'), checkedAtMs: 1700000000000 }};
    }}
    if (path === '/api/agents/action') {{
      return {{
        job: {{
          id: 'job_1',
          targetId: 'codex-acp',
          action: 'install',
          commandDisplay: 'npm install -g @agentclientprotocol/codex-acp@latest',
          status: 'running',
          exitCode: null,
          error: null,
          logLines: ['$ npm install -g @agentclientprotocol/codex-acp@latest'],
          startedAtMs: 1000,
          finishedAtMs: null,
          elapsedMs: 10,
        }}
      }};
    }}
    if (path === '/api/agents/jobs/job_1') {{
      return {{
        job: {{
          id: 'job_1',
          targetId: 'codex-acp',
          action: 'install',
          commandDisplay: 'npm install -g @agentclientprotocol/codex-acp@latest',
          status: 'succeeded',
          exitCode: 0,
          error: null,
          logLines: ['$ npm install...', 'added 1 package'],
          startedAtMs: 1000,
          finishedAtMs: 2000,
          elapsedMs: 1000,
        }},
        agents: sampleCards(true, '0.174.0'),
      }};
    }}
    throw new Error('unexpected path ' + path);
  }},
}};
vm.createContext(ctx);
vm.runInContext(fs.readFileSync(dir + '/settings_agents.js', 'utf8'), ctx);

(async () => {{
  await ctx.loadAgents(false);
  // 等待自动异步 check-updates 微任务完成。
  await new Promise((r) => setTimeout(r, 10));
  assert(calls.some((c) => c.path === '/api/agents'), 'must fetch /api/agents');
  assert(calls.some((c) => c.path === '/api/agents/check-updates'), 'must auto-check updates');
  assert.strictEqual(els['agents-list'].children.length, 1);

  await ctx.startAgentAction('codex-acp', 'install');
  assert(intervalFn !== null, 'must start 1s polling for running job');
  // 离开 Agents Tab 时必须停止轮询。
  ctx.stopAgentsPolling();
  assert(intervalFn === null, 'stopAgentsPolling must clear timer');
  ctx.ensureAgentJobsPolling();
  assert(intervalFn !== null, 'must resume polling for running job');
  // 并发触发两次轮询，确保终态 Toast 仅弹出一次且使用可读组件名。
  await Promise.all([intervalFn(), intervalFn()]);
  assert(cleared >= 2, 'must stop polling once job finishes');
  assert.strictEqual(
    toasts.filter((item) => item.kind === 'ok' && item.message.includes('Codex ACP Adapter')).length,
    1,
    'terminal toast must fire exactly once'
  );
}})().catch((e) => {{ console.error(e); process.exit(1); }});
"#,
        dir = assets_dir().display()
    );
    let output = Command::new("node")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "node script failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

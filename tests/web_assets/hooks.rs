//! Runtime Hooks Web 资源契约与工具选择器 Node VM 回归测试。

use std::process::Command;

use super::{assets_dir, node_available, read};

#[test]
fn hooks_view_dom_ids_and_no_inner_html() {
    let html = read("web.html");
    let js = read("settings_hooks.js");
    let tools_js = read("settings_hooks_tools.js");
    for id in [
        "tab-hooks",
        "view-hooks",
        "actions-hooks",
        "hooks-project-host",
        "hook-scope-user",
        "hook-scope-project",
        "hook-scope-repo",
        "hooks-status",
        "hooks-warnings",
        "hooks-list",
        "new-hook-row",
        "hooks-resizer",
        "hook-empty",
        "hook-editor",
        "hook-trust-btn",
        "hook-validate-btn",
        "hook-event-host",
        "hook-type-host",
        "hook-matcher-field",
        "hook-matcher-label",
        "hook-tool-picker",
        "hook-matcher-mode-all",
        "hook-matcher-mode-tools",
        "hook-matcher-mode-regex",
        "hook-tools-panel",
        "hook-tools-filter",
        "hook-tools-count",
        "hook-tools-clear",
        "hook-tools-alias-hint",
        "hook-tools-chips",
        "hook-tools-empty-hint",
        "hook-matcher",
        "hook-command",
        "hook-mcp-server",
        "hook-mcp-tool",
        "hook-mcp-input",
        "hook-llm-prompt",
        "hook-max-steps",
        "hook-timeout",
        "hook-on-failure-host",
        "hook-validate-result",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "web.html missing Hooks DOM id `{id}`"
        );
    }
    assert!(
        !js.contains(".innerHTML") && !js.contains("http://") && !js.contains("https://"),
        "settings_hooks.js must avoid innerHTML and external URLs"
    );
    assert!(
        !tools_js.contains(".innerHTML")
            && !tools_js.contains("http://")
            && !tools_js.contains("https://"),
        "settings_hooks_tools.js must avoid innerHTML and external URLs"
    );
    assert!(
        read("settings.js").contains("'hooks'"),
        "settings.js TAB_KEYS must include hooks"
    );
}

#[test]
fn hooks_tool_picker_parsing_and_group_splitting_work_in_node() {
    if !node_available() {
        eprintln!("skipping hooks tool picker check: node not found");
        return;
    }

    let tools_path = assets_dir().join("settings_hooks_tools.js");
    let hooks_path = assets_dir().join("settings_hooks.js");
    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const toolsPath = process.argv[1];
const hooksPath = process.argv[2];
const toolsSource = fs.readFileSync(toolsPath, 'utf8');
const hooksSource = fs.readFileSync(hooksPath, 'utf8');

function makeNode(tag, className, text) {
  const classes = new Set((className || '').split(/\s+/).filter(Boolean));
  const attrs = {};
  const listeners = new Map();
  const node = {
    tagName: (tag || 'DIV').toUpperCase(),
    children: [],
    dataset: {},
    style: {},
    textContent: text == null ? '' : String(text),
    value: '',
    checked: false,
    disabled: false,
    title: '',
    listeners,
    classList: {
      add(...xs) { xs.forEach((x) => classes.add(x)); },
      remove(...xs) { xs.forEach((x) => classes.delete(x)); },
      toggle(x, force) {
        const next = force === undefined ? !classes.has(x) : !!force;
        if (next) { classes.add(x); } else { classes.delete(x); }
        return next;
      },
      contains(x) { return classes.has(x); }
    },
    setAttribute(k, v) { attrs[k] = String(v); },
    getAttribute(k) { return attrs[k] || null; },
    addEventListener(type, fn) {
      if (!listeners.has(type)) { listeners.set(type, []); }
      listeners.get(type).push(fn);
    },
    dispatch(type, event) {
      for (const fn of (listeners.get(type) || [])) { fn(event || {}); }
    },
    appendChild(child) { node.children.push(child); return child; }
  };
  return node;
}

const ids = [
  'hooks-project-host', 'hook-event-host', 'hook-type-host', 'hook-on-failure-host',
  'hook-scope-user', 'hook-scope-project', 'hook-scope-repo', 'new-hook-row',
  'hook-empty-new-btn', 'hooks-warnings', 'hooks-list', 'hook-empty', 'hook-editor',
  'hook-editor-title', 'hook-validate-result', 'hook-enabled', 'hook-trust-badge',
  'hook-trust-btn', 'hook-delete-btn', 'hook-validate-btn', 'hook-readonly-note',
  'hook-fields-command', 'hook-fields-mcp', 'hook-fields-llm', 'hook-max-steps-wrap',
  'hook-context-limit-wrap', 'hook-matcher-field', 'hook-matcher-label', 'hook-tool-picker',
  'hook-matcher-mode-all', 'hook-matcher-mode-tools', 'hook-matcher-mode-regex',
  'hook-tools-panel', 'hook-tools-filter', 'hook-tools-count', 'hook-tools-clear',
  'hook-tools-alias-hint', 'hook-tools-chips', 'hook-tools-empty-hint',
  'hook-matcher', 'hook-command', 'hook-command-windows', 'hook-async-cmd',
  'hook-mcp-server', 'hook-mcp-tool', 'hook-mcp-input', 'hook-async-mcp',
  'hook-llm-prompt', 'hook-llm-model', 'hook-max-steps', 'hook-timeout',
  'hook-status-message', 'hook-context-limit', 'hooks-status', 'actions-hooks'
];
const elements = {};
for (const id of ids) { elements[id] = makeNode('DIV'); }

const context = vm.createContext({
  document: {
    getElementById(id) { return elements[id] || null; },
    createElement(tag) { return makeNode(tag); }
  },
  domEl(tag, className, text) { return makeNode(tag, className, text); },
  createSelect(_host, opts) {
    let current = opts.value;
    return {
      value() { return current; },
      setValue(v) { current = v; },
      setOptions(_opts, v) { if (v !== undefined) { current = v; } },
      setDisabled() {}
    };
  },
  actionBars: {},
  createActionBar(_hostId, controller) { return controller; },
  refreshActionBars() {},
  clearSegmentList(el) { el.children = []; },
  syncSegmentPills() {},
  showToast() {},
  t(s) { return s == null ? '' : String(s); },
  tf(s, v) { return Object.keys(v || {}).reduce((a, k) => a.split('{' + k + '}').join(String(v[k])), s); },
  onWebLangChange() { return () => {}; },
  assert,
  elements
});

vm.runInContext(toolsSource, context, { filename: toolsPath });
vm.runInContext(hooksSource, context, { filename: hooksPath });

vm.runInContext(`(() => {
  hooksState = {
    availableTools: {
      builtin: [
        { name: 'read', category: 'files', aliases: ['Read'] },
        { name: 'edit', category: 'files', aliases: ['Edit', 'apply_patch'] },
        { name: 'write', category: 'files', aliases: ['Write', 'apply_patch'] },
        { name: 'exec_command', category: 'shell', aliases: ['Bash', 'shell'] }
      ],
      mcpServers: ['srv-a'],
      mcpTools: [{ name: 'mcp__srv-a__ping', server: 'srv-a', tool: 'ping' }]
    },
    entries: [
      { key: 'user:pre_tool_use:0:0', eventName: 'PreToolUse', source: 'user', enabled: true, trustStatus: 'trusted' },
      { key: 'user:pre_tool_use:0:1', eventName: 'PreToolUse', source: 'user', enabled: false, trustStatus: 'trusted' },
      { key: 'user:pre_tool_use:0:2', eventName: 'PreToolUse', source: 'user', enabled: true, trustStatus: 'trusted' },
      { key: 'user:pre_tool_use:1:0', eventName: 'PreToolUse', source: 'user', enabled: false, trustStatus: 'trusted' },
      { key: 'user:pre_tool_use:1:1', eventName: 'PreToolUse', source: 'user', enabled: true, trustStatus: 'trusted' },
      { key: 'project:demo-1234:pre_tool_use:0:0', eventName: 'PreToolUse', source: 'project_local', enabled: false, trustStatus: 'trusted' }
    ],
    repo: {
      file: {
        hooks: {
          PreToolUse: [
            { matcher: 'write', hooks: [{ type: 'command', command: 'echo repo-ro' }] }
          ]
        }
      }
    },
    warnings: [],
    projects: []
  };
  hooksEntriesBaseline = JSON.parse(JSON.stringify(hooksState.entries));
  hooksUserBaseline = {
    hooks: {
      PreToolUse: [
        {
          matcher: 'write|edit',
          hooks: [
            { type: 'command', command: 'echo first' },
            { type: 'command', command: 'echo second' },
            { type: 'command', command: 'echo third' }
          ]
        },
        {
          matcher: '*',
          hooks: [
            { type: 'command', command: 'echo g1-first' },
            { type: 'command', command: 'echo g1-second' }
          ]
        }
      ]
    }
  };
  hooksUserDraft = cloneHooksFile(hooksUserBaseline);

  // 1. 解析内置工具多选
  let p = parseHookMatcherToPicker('write|edit');
  assert.equal(p.mode, 'tools');
  assert.deepEqual(Array.from(p.selected).sort(), ['edit', 'write']);

  // 2. 解析别名并提示
  p = parseHookMatcherToPicker('Bash');
  assert.equal(p.mode, 'tools');
  assert.deepEqual(Array.from(p.selected), ['exec_command']);
  assert.deepEqual(p.mappedAliases, ['Bash']);

  // 3. 解析与序列化精确工具 + MCP 服务器通配（write|mcp__srv-a__.*）
  p = parseHookMatcherToPicker('write|mcp__srv-a__.*');
  assert.equal(p.mode, 'tools');
  assert.deepEqual(Array.from(p.selected).sort(), ['mcp__srv-a__.*', 'write']);
  assert.equal(serializeHookToolSelection(p.selected), 'mcp__srv-a__.*|write');

  p = parseHookMatcherToPicker('mcp__srv-a__ping|mcp__srv-a__.*');
  assert.equal(p.mode, 'tools');
  assert.deepEqual(Array.from(p.selected).sort(), ['mcp__srv-a__.*', 'mcp__srv-a__ping']);

  // 4. 复杂正则无损回落 Custom regex
  p = parseHookMatcherToPicker('^mcp__github__.*');
  assert.equal(p.mode, 'regex');

  // 5. '*' 与空值归一化：在多 handler 组切换 All tools (*) 不应触发无谓拆组
  selectHook('user', 'PreToolUse', 1, 0);
  assert.equal(hookToolsMode, 'all');
  assert.equal(elements['hook-enabled'].checked, false);
  setHookToolsMode('tools');
  setHookToolsMode('all');
  assert.equal(hooksUserDraft.hooks.PreToolUse.length, 2, 'switching * <-> empty must not split group');
  assert.equal(hooksUserDraft.hooks.PreToolUse[1].matcher, undefined);
  assert.equal(hooksUserDraft.hooks.PreToolUse[1].hooks.length, 2);

  // 6. 多 handler 共享 MatcherGroup 时拆出新组，且 hooksState.entries 同步重映射不偏移
  selectHook('user', 'PreToolUse', 0, 1);
  assert.equal(hookToolsMode, 'tools');
  assert.equal(elements['hook-enabled'].checked, false);
  toggleHookToolChip('read');
  assert.equal(hooksUserDraft.hooks.PreToolUse.length, 3);
  assert.equal(hooksUserDraft.hooks.PreToolUse[0].matcher, 'write|edit');
  assert.equal(hooksUserDraft.hooks.PreToolUse[0].hooks.length, 2);
  assert.equal(hooksUserDraft.hooks.PreToolUse[0].hooks[0].command, 'echo first');
  assert.equal(hooksUserDraft.hooks.PreToolUse[0].hooks[1].command, 'echo third');
  assert.equal(hooksUserDraft.hooks.PreToolUse[1].matcher, 'edit|read|write');
  assert.equal(hooksUserDraft.hooks.PreToolUse[1].hooks.length, 1);
  assert.equal(hooksUserDraft.hooks.PreToolUse[1].hooks[0].command, 'echo second');
  assert.equal(hooksSelectedRef.groupIndex, 1);
  assert.equal(hooksSelectedRef.handlerIndex, 0);

  assert.equal(entryForRef('user', 'PreToolUse', 0, 0).enabled, true);
  assert.equal(entryForRef('user', 'PreToolUse', 0, 1).enabled, true);
  assert.equal(entryForRef('user', 'PreToolUse', 1, 0).enabled, false);
  assert.equal(entryForRef('user', 'PreToolUse', 2, 0).enabled, false);
  assert.equal(entryForRef('user', 'PreToolUse', 2, 1).enabled, true);
  assert.equal(entryForRef('project_local', 'PreToolUse', 0, 0).enabled, false);

  // 7. 删除 handler 与跨事件迁移同样保持 entries 下标一致
  selectHook('user', 'PreToolUse', 0, 0);
  deleteSelectedHook();
  assert.equal(entryForRef('user', 'PreToolUse', 0, 0).enabled, true);
  assert.equal(entryForRef('user', 'PreToolUse', 1, 0).enabled, false);

  selectHook('user', 'PreToolUse', 2, 0);
  hooksEventSelect.setValue('PostToolUse');
  syncHookEditorToDraft();
  assert.equal(entryForRef('user', 'PreToolUse', 2, 0).enabled, true);
  assert.equal(entryForRef('user', 'PostToolUse', 0, 0).enabled, false);

  // 8. Reset 恢复基线后 entries 下标同样回滚
  resetHooks();
  assert.equal(entryForRef('user', 'PreToolUse', 0, 1).enabled, false);
  assert.equal(entryForRef('user', 'PreToolUse', 1, 0).enabled, false);

  // 9. repo 只读作用域下禁用 #hook-tools-filter
  setHooksScope('repo');
  selectHook('repo', 'PreToolUse', 0, 0);
  assert.equal(elements['hook-tools-filter'].disabled, true);
  setHooksScope('user');
  selectHook('user', 'PreToolUse', 0, 0);
  assert.equal(elements['hook-tools-filter'].disabled, false);
})()`, context);
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(harness)
        .arg(&tools_path)
        .arg(&hooks_path)
        .output()
        .expect("node hooks tool picker test starts");
    assert!(
        output.status.success(),
        "hooks tool picker test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

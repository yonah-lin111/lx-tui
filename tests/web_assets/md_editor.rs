//! Web Settings Markdown 编辑器词法引擎、缩进/列表规则与 DOM 契约测试。

use std::process::Command;

use super::{assets_dir, node_available, read};

#[test]
fn md_editor_assets_contracts_css_glass_and_i18n() {
    let lex_js = read("settings_md_lex.js");
    let editor_js = read("settings_md_editor.js");
    let settings_css = read("settings.css");
    let theme_css = read("theme.css");
    let settings_js = read("settings.js");
    let dict_js = read("i18n_dict.js");

    assert!(
        lex_js.lines().count() <= 400,
        "settings_md_lex.js exceeded 400 lines: {}",
        lex_js.lines().count()
    );
    assert!(
        editor_js.lines().count() <= 500,
        "settings_md_editor.js exceeded 500 lines: {}",
        editor_js.lines().count()
    );

    for (name, body) in [
        ("settings_md_lex.js", &lex_js),
        ("settings_md_editor.js", &editor_js),
    ] {
        assert!(
            !body.contains(".innerHTML"),
            "{name} must not use innerHTML"
        );
        assert!(
            !body.contains("http://") && !body.contains("https://"),
            "{name} must not contain external URLs"
        );
        assert!(
            !body.contains("element("),
            "{name} must not reference removed element() helper"
        );
    }

    // lex 模块禁止触碰 DOM。
    assert!(
        !lex_js.contains("document.") && !lex_js.contains("window."),
        "settings_md_lex.js must remain pure without DOM dependency"
    );

    // 8 个 A 类目标 ID 必须挂接（仅 cmd-body 开 templates: true），B 类 9 个纯配置框不得挂接。
    for id in [
        "cmd-body",
        "docs-cmd-body",
        "skill-body",
        "subagent-prompt",
        "ai-web-deepseek-prompt",
        "ai-web-gemini-prompt",
        "ai-web-grok-prompt",
        "hook-llm-prompt",
    ] {
        assert!(
            editor_js.contains(&format!("id: '{id}'")),
            "MD_EDITOR_TARGETS missing A-class target `{id}`"
        );
    }
    assert!(
        editor_js.contains("id: 'cmd-body', templates: true"),
        "cmd-body must enable templates: true"
    );
    assert_eq!(
        editor_js.matches("templates: true").count(),
        1,
        "only cmd-body should set templates: true"
    );
    for forbidden_id in [
        "sandbox-roots",
        "openclaw-import-paste",
        "mcp-args",
        "mcp-env-vars",
        "mcp-env",
        "mcp-headers",
        "mcp-env-headers",
        "hook-command",
        "hook-mcp-input",
    ] {
        assert!(
            !editor_js.contains(forbidden_id),
            "B-class config textarea `{forbidden_id}` must not be enhanced"
        );
    }

    // settings.js 接线校验。
    assert!(
        settings_js.contains("initMarkdownEditors()")
            && settings_js.contains("syncVisibleMarkdownEditors()")
            && settings_js.contains("refreshMarkdownMenuI18n()"),
        "settings.js must wire init, tab-sync, and i18n refresh for markdown editors"
    );

    // settings.css 令牌与无圆角/无 glass 令牌守卫。
    for token in [
        "--md-marker:",
        "--md-heading:",
        "--md-strong:",
        "--md-em:",
        "--md-strike:",
        "--md-inline-code:",
        "--md-quote:",
        "--md-url:",
        "--md-task-done:",
        "--md-short-ref:",
        "--md-template-cmd:",
        "--md-supple-cmd:",
        "--md-field-reference:",
        "--md-field-notes:",
        ".md-editor",
        ".md-editor-backdrop",
        ".md-editor-input",
        ".md-quick-menu",
        "font-synthesis-weight: none",
        "-webkit-text-fill-color: transparent;",
        "-webkit-text-fill-color: var(--muted);",
    ] {
        assert!(
            settings_css.contains(token),
            "settings.css missing `{token}`"
        );
    }
    assert!(
        !settings_css.contains("--glass-tab-") && !settings_css.contains("--glass-focus-ring"),
        "settings.css must not leak glass theme tokens"
    );
    assert_eq!(
        settings_css.matches("border-radius").count(),
        3,
        "settings.css must keep square corners (only 3 status dots have border-radius)"
    );

    // theme.css Glass 规则必须全带 html[data-theme="glass"] 前缀。
    for line in theme_css.lines() {
        let t = line.trim();
        if (t.contains(".md-editor") || t.contains(".md-quick-menu"))
            && !t.starts_with("/*")
            && !t.starts_with('*')
        {
            assert!(
                t.starts_with("html[data-theme=\"glass\"]"),
                "theme.css markdown rule missing glass prefix: {t}"
            );
        }
    }
    assert!(
        theme_css.contains("html[data-theme=\"glass\"] .md-editor")
            && theme_css.contains("html[data-theme=\"glass\"] .md-quick-menu")
            && theme_css.contains("ui-monospace, SFMono-Regular, Menlo, monospace")
            && theme_css.contains("-webkit-text-fill-color: transparent;"),
        "theme.css must style glass .md-editor / .md-quick-menu, preserve monospace font, and set -webkit-text-fill-color"
    );

    // web.js showView() 切页时必须收起残留的 Markdown 快捷菜单。
    let web_js = read("web.js");
    let show_view_start = web_js.find("function showView(").expect("showView defined");
    let show_view_end = web_js[show_view_start..]
        .find("function initOnce(")
        .map(|off| show_view_start + off)
        .expect("initOnce follows showView");
    assert!(
        web_js[show_view_start..show_view_end]
            .contains("if (typeof mdCloseQuickMenu === 'function') { mdCloseQuickMenu(); }"),
        "web.js showView() must close any open markdown quick menu"
    );

    // i18n 词典覆盖快捷菜单全部键。
    for key in [
        "'Markdown':",
        "'Heading 1':",
        "'Heading 2':",
        "'Heading 3':",
        "'Heading 4':",
        "'Heading 5':",
        "'Heading 6':",
        "'Bullet List':",
        "'Task List':",
        "'Numbered List':",
        "'Quote':",
        "'Code Block':",
        "'Table':",
        "'↑↓ select · ↵ insert · esc close':",
    ] {
        assert!(dict_js.contains(key), "i18n_dict.js missing {key}");
    }
}

#[test]
fn md_lex_and_editor_behavior_in_node_vm() {
    if !node_available() {
        eprintln!("skipping md_editor Node VM tests: node not found");
        return;
    }

    let lex_path = assets_dir().join("settings_md_lex.js");
    let editor_path = assets_dir().join("settings_md_editor.js");
    let dict_path = assets_dir().join("i18n_dict.js");

    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const lexSource = fs.readFileSync(process.argv[1], 'utf8');
const editorSource = fs.readFileSync(process.argv[2], 'utf8');
const dictSource = fs.readFileSync(process.argv[3], 'utf8');

// 1) Pure lex & edit engine tests in clean VM (no DOM).
const lexCtx = vm.createContext({ assert });
vm.runInContext(lexSource, lexCtx, { filename: process.argv[1] });
vm.runInContext(`(() => {
  const summarize = (text, templates = true) => {
    const lines = text.split('\\n');
    return mdScanMarkdown(text, templates).map((toks, idx) =>
      toks.map((t) => [t.kind, lines[idx].slice(t.start, t.end)])
    );
  };
  const kinds = (line, templates = true) => summarize(line, templates)[0];

  // Fence detection
  assert.deepEqual(mdFenceDelimiter('\`\`\`rust'), { marker: '\`', length: 3 });
  assert.deepEqual(mdFenceDelimiter('   ~~~~'), { marker: '~', length: 4 });
  assert.equal(mdFenceDelimiter('    \`\`\`'), null);
  assert.equal(mdOpenFence('\`\`\`\\ncode\\n\`\`\`'), null);
  assert.deepEqual(mdOpenFence('\`\`\`\`\\n\`\`\`\\ncode'), { marker: '\`', length: 4 });
  assert.deepEqual(mdOpenFence('~~~\\n\`\`\`\\ncode'), { marker: '~', length: 3 });

  // Headings, rules, quotes, lists, tasks
  assert.deepEqual(kinds('## title'), [['heading-marker', '## '], ['heading', 'title']]);
  assert.deepEqual(kinds('#'), [['heading-marker', '#']]);
  assert.deepEqual(kinds('#hash'), []);
  assert.deepEqual(kinds('####### x'), []);
  assert.deepEqual(kinds('  # indent'), []);
  assert.deepEqual(kinds('---'), [['marker', '---']]);
  assert.deepEqual(kinds('* * *'), [['marker', '* * *']]);
  assert.deepEqual(kinds('___'), [['marker', '___']]);
  assert.deepEqual(kinds('-*-'), []);
  assert.deepEqual(kinds('> hi'), [['marker', '> '], ['quote', 'hi']]);
  assert.deepEqual(kinds('>>a'), [['marker', '>>'], ['quote', 'a']]);
  assert.deepEqual(kinds('- item'), [['list-bullet', '- ']]);
  assert.deepEqual(kinds('1. item'), [['list-ordered', '1. ']]);
  assert.deepEqual(kinds('  - [ ] todo'), [['task-open', '  - '], ['task-open', '[ ]']]);
  assert.deepEqual(kinds('- [x] done'), [['task-done', '- '], ['task-done', '[x]']]);

  // Inline code, @ref, @[refer-*], @path, bold/em/strike (NO __ or _), links, bare URLs
  assert.deepEqual(kinds('\`a*b*\`'), [['marker', '\`'], ['inline-code', 'a*b*'], ['marker', '\`']]);
  assert.deepEqual(kinds('**b** *i* ~~s~~'), [
    ['marker', '**'], ['strong', 'b'], ['marker', '**'],
    ['marker', '*'], ['em', 'i'], ['marker', '*'],
    ['marker', '~~'], ['strike', 's'], ['marker', '~~'],
  ]);
  assert.deepEqual(kinds('compare __init__ and file_version _x_'), []);
  assert.deepEqual(kinds('[a](b) [c]()'), [
    ['marker', '['], ['link-text', 'a'], ['marker', ']('], ['url', 'b'], ['marker', ')'],
    ['marker', '['], ['link-text', 'c'], ['marker', ']('], ['marker', ')'],
  ]);
  const bareUrl = 'ht' + 'tps://example.com/a?x=1';
  assert.deepEqual(kinds('see ' + bareUrl + ' ok'), [['url', bareUrl]]);
  assert.deepEqual(kinds('@ref/a/b.md. @src/app.rs @[refer-folder](/tmp/d) @[refer-image](/a\\\\(1\\\\).png)'), [
    ['short-ref', '@ref/a/b.md'],
    ['file-mention', '@src/app.rs'],
    ['refer-folder', '@[refer-folder](/tmp/d)'],
    ['refer-image', '@[refer-image](/a\\\\(1\\\\).png)'],
  ]);
  assert.deepEqual(kinds('mail a@b.com @[refer-file]'), []);
  assert.equal(kinds('@[refer-unknown](/a)').some(([k]) => k.startsWith('refer-') || k === 'file-mention'), false);
  for (const [idx, name] of ['Reference', 'Location', 'Description', 'Reproduction', 'Requirements', 'Expectations', 'Goal', 'Notes'].entries()) {
    const key = name.toLowerCase();
    const doc = '&&& addTemplate --start\\n- ' + name + ': v\\n&&& addTemplate --end';
    assert.deepEqual(summarize(doc, true)[1], [
      ['field-marker-' + key, '- '],
      ['field-' + key, name],
      ['field-marker-' + key, ':'],
    ], 'preset field ' + idx + ' (' + name + ')');
  }
  assert.deepEqual(kinds('@src/app/(auth)/login.tsx @file(1,2).txt'), [
    ['file-mention', '@src/app/(auth)/login.tsx'],
    ['file-mention', '@file'],
  ]);

  // Block scan: single &&&, multiple +++, separators, fences, reserved log
  const blockDoc = [
    '&&& addTemplate --start',
    '{title: Task}',
    '',
    '- Reference: @a.md',
    '- Requirements：full-width',
    '',
    '{wt:main}',
    '&&& addTemplate --end in_progress',
    '&&& bugTemplate --start',
    '&&& bugTemplate --end',
    '+++ supplement --start',
    '- Goal: ship',
    '+++ supplement --end',
    '+++ log --start',
    '+++ log --end',
  ].join('\\n');
  const blk = mdScanBlocks(blockDoc.split('\\n'));
  assert.deepEqual(blk[0], { kind: 'template', role: 'start', separator: false });
  assert.deepEqual(blk[2], { kind: 'template', role: 'middle', separator: true });
  assert.deepEqual(blk[5], { kind: 'template', role: 'middle', separator: true });
  assert.deepEqual(blk[7], { kind: 'template', role: 'end', separator: false });
  assert.equal(blk[8], null, 'second &&& ignored');
  assert.equal(blk[9], null);
  assert.deepEqual(blk[10], { kind: 'supple', role: 'start', separator: false });
  assert.deepEqual(blk[12], { kind: 'supple', role: 'end', separator: false });
  assert.equal(blk[13], null, 'reserved +++ log ignored');

  const scannedBlock = summarize(blockDoc, true);
  assert.deepEqual(scannedBlock[0], [['template-marker', '&&&'], ['template-cmd', 'addTemplate'], ['template-marker', '--start']]);
  assert.deepEqual(scannedBlock[1], [['template-title', '{title: Task}']]);
  assert.deepEqual(scannedBlock[3], [
    ['field-marker-reference', '- '], ['field-reference', 'Reference'], ['field-marker-reference', ':'], ['file-mention', '@a.md']
  ]);
  assert.deepEqual(scannedBlock[4], [
    ['field-marker-requirements', '- '], ['field-requirements', 'Requirements'], ['field-marker-requirements', '：']
  ]);
  assert.deepEqual(scannedBlock[6], [['template-marker', '{wt:main}']]);
  assert.deepEqual(scannedBlock[7], [
    ['template-marker', '&&&'], ['template-cmd', 'addTemplate'], ['template-marker', '--end'], ['template-marker', 'in_progress']
  ]);
  assert.deepEqual(scannedBlock[11], [['field-marker-goal', '- '], ['field-goal', 'Goal'], ['field-marker-goal', ':']]);

  // templates=false ignores &&& and preset fields
  assert.deepEqual(kinds('- Reference: a', false), [['list-bullet', '- ']]);
  assert.deepEqual(summarize('&&& addTemplate --start\\n{title: X}\\n&&& addTemplate --end', false)[1], []);

  // mdMatchBlockTrigger
  assert.deepEqual(mdMatchBlockTrigger('  ##', 4), { from: 2, to: 4, kind: 'heading' });
  assert.deepEqual(mdMatchBlockTrigger('-', 1), { from: 0, to: 1, kind: 'unordered' });
  assert.deepEqual(mdMatchBlockTrigger('1.', 2), { from: 0, to: 2, kind: 'ordered' });
  assert.deepEqual(mdMatchBlockTrigger('>', 1), { from: 0, to: 1, kind: 'quote' });
  assert.deepEqual(mdMatchBlockTrigger('\`\`\`', 3), { from: 0, to: 3, kind: 'code' });
  assert.deepEqual(mdMatchBlockTrigger('|', 1), { from: 0, to: 1, kind: 'table' });
  assert.equal(mdMatchBlockTrigger('#', 0), null, 'cursor not at EOL');
  assert.equal(mdMatchBlockTrigger('2.', 2), null);
  assert.equal(mdMatchBlockTrigger('\`\`\`\\n#', 5), null, 'suppressed in fence');
  assert.equal(mdMatchBlockTrigger('- a\\n-', 5), null, 'suppressed continuing list');
  assert.deepEqual(mdMatchBlockTrigger('# a\\n#', 5), { from: 4, to: 5, kind: 'heading' });

  // Helper to apply edit
  const apply = (text, edit) => text.slice(0, edit.from) + edit.insert + text.slice(edit.to);

  // mdComputeTabEdit
  let e = mdComputeTabEdit('- a', 3, 3, false);
  assert.equal(apply('- a', e), '  - a');
  assert.equal(e.nextStart, 5);
  e = mdComputeTabEdit('  - a', 5, 5, true);
  assert.equal(apply('  - a', e), '- a');
  assert.equal(e.nextStart, 3);
  assert.equal(mdComputeTabEdit('- a', 3, 3, true), null);
  e = mdComputeTabEdit('\`\`\`\\nx', 4, 4, false);
  assert.equal(apply('\`\`\`\\nx', e), '\`\`\`\\n  x', 'inside fence inserts at cursor');
  e = mdComputeTabEdit('a\\nb\\nc', 1, 5, false);
  assert.equal(apply('a\\nb\\nc', e), '  a\\n  b\\n  c');
  assert.deepEqual([e.nextStart, e.nextEnd], [3, 11]);
  e = mdComputeTabEdit('  a\\n  b\\nc', 1, 7, true);
  assert.equal(apply('  a\\n  b\\nc', e), 'a\\nb\\nc');
  assert.deepEqual([e.nextStart, e.nextEnd], [0, 3]);

  // mdComputeEnterEdit
  e = mdComputeEnterEdit('- abcd', 4);
  assert.equal(apply('- abcd', e), '- ab\\n- cd');
  assert.equal(e.nextStart, 7);
  e = mdComputeEnterEdit('1. one', 6);
  assert.equal(apply('1. one', e), '1. one\\n2. ');
  e = mdComputeEnterEdit('- [x] done', 10);
  assert.equal(apply('- [x] done', e), '- [x] done\\n- [ ] ');
  e = mdComputeEnterEdit('- ', 2);
  assert.equal(apply('- ', e), '');
  assert.equal(e.nextStart, 0);
  e = mdComputeEnterEdit('- a\\n  - ', 8);
  assert.equal(apply('- a\\n  - ', e), '- a\\n- ');
  assert.equal(mdComputeEnterEdit('\`\`\`\\n- a', 7), null);

  // mdComputeNewlineBelowEdit
  e = mdComputeNewlineBelowEdit('  - abcd', 5);
  assert.equal(apply('  - abcd', e), '  - abcd\\n  ');
  assert.equal(e.nextStart, 11);

  // mdComputeBackspaceListEdit (3-state + extra spaces)
  e = mdComputeBackspaceListEdit('-  ab', 3);
  assert.equal(apply('-  ab', e), '- ab');
  assert.equal(e.nextStart, 2);
  e = mdComputeBackspaceListEdit('- a\\n- ab', 6);
  assert.equal(apply('- a\\n- ab', e), '- a\\n  ab', 'sibling -> spaces');
  assert.equal(e.nextStart, 6);
  e = mdComputeBackspaceListEdit('- a\\n  - ab', 8);
  assert.equal(apply('- a\\n  - ab', e), '- a\\n  ab', 'nested -> keep indent');
  assert.equal(e.nextStart, 6);
  e = mdComputeBackspaceListEdit('  - ', 4);
  assert.equal(apply('  - ', e), '', 'topLevel -> delete indent+marker');
  assert.equal(e.nextStart, 0);
  assert.equal(mdComputeBackspaceListEdit('\`\`\`\\n- ', 6), null);

  // mdComputePasteEdit
  e = mdComputePasteEdit('  - ', 4, 4, 'a\\r\\n\\tb\\r\\nc');
  assert.equal(apply('  - ', e), '  - a\\n      b\\n    c');
  e = mdComputePasteEdit('\`\`\`\\n  ', 6, 6, 'a\\nb');
  assert.equal(apply('\`\`\`\\n  ', e), '\`\`\`\\n  a\\nb', 'fence disables paste indent');
})()`, lexCtx);

// 2) DOM enhanceMarkdownEditor + quick menu interaction test in Node VM.
function makeNode(tag, id) {
  const classes = new Set();
  const attrs = {};
  const listeners = new Map();
  let _val = '';
  const node = {
    tagName: (tag || 'DIV').toUpperCase(),
    id: id || '',
    dataset: {},
    style: {},
    children: [],
    parentNode: null,
    disabled: false,
    readOnly: false,
    selectionStart: 0,
    selectionEnd: 0,
    scrollTop: 0,
    scrollLeft: 0,
    clientWidth: 320,
    clientHeight: 260,
    listeners,
    classList: {
      add(...xs) { xs.forEach((x) => classes.add(x)); },
      remove(...xs) { xs.forEach((x) => classes.delete(x)); },
      toggle(x, force) {
        const next = force === undefined ? !classes.has(x) : !!force;
        if (next) { classes.add(x); } else { classes.delete(x); }
        return next;
      },
      contains(x) { return classes.has(x); },
    },
    set className(val) {
      classes.clear();
      String(val || '').split(/\s+/).filter(Boolean).forEach((c) => classes.add(c));
    },
    get className() { return Array.from(classes).join(' '); },
    setAttribute(k, v) { attrs[k] = String(v); },
    getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
    appendChild(child) {
      if (child.parentNode && child.parentNode !== node) {
        const idx = child.parentNode.children.indexOf(child);
        if (idx >= 0) { child.parentNode.children.splice(idx, 1); }
      }
      child.parentNode = node;
      node.children.push(child);
      return child;
    },
    insertBefore(newNode, refNode) {
      const idx = node.children.indexOf(refNode);
      newNode.parentNode = node;
      if (idx >= 0) { node.children.splice(idx, 0, newNode); }
      else { node.children.push(newNode); }
      return newNode;
    },
    replaceChildren(...items) {
      node.children = [];
      for (const it of items) { node.appendChild(it); }
    },
    contains(target) {
      let cur = target;
      while (cur) { if (cur === node) { return true; } cur = cur.parentNode; }
      return false;
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) { listeners.set(type, []); }
      listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = listeners.get(type);
      if (!arr) { return; }
      const idx = arr.indexOf(fn);
      if (idx >= 0) { arr.splice(idx, 1); }
    },
    dispatchEvent(ev) {
      for (const fn of (listeners.get(ev.type) || []).slice()) { fn(ev); }
    },
    focus() {},
    scrollIntoView() {},
    getBoundingClientRect() { return { left: 10, top: 20, right: 330, bottom: 280, width: 320, height: 260 }; },
    setSelectionRange(s, e) { node.selectionStart = s; node.selectionEnd = e; },
    setRangeText(rep, from, to) {
      const cur = node._rawVal || '';
      node._rawVal = cur.slice(0, from) + rep + cur.slice(to);
      node.selectionStart = from + rep.length;
      node.selectionEnd = node.selectionStart;
    },
    get textContent() {
      if (node._text !== undefined) { return node._text; }
      return node.children.map((c) => c.textContent).join('');
    },
    set textContent(v) { node.children = []; node._text = String(v == null ? '' : v); },
  };
  if (node.tagName !== 'TEXTAREA') {
    Object.defineProperty(node, 'value', {
      configurable: true,
      get() { return _val; },
      set(v) { _val = String(v == null ? '' : v); },
    });
  }
  return node;
}

class FakeTextArea {}
Object.defineProperty(FakeTextArea.prototype, 'value', {
  configurable: true,
  get() { return this._rawVal || ''; },
  set(v) { this._rawVal = String(v == null ? '' : v); },
});

const nodes = {};
const body = makeNode('BODY');
const rootForm = makeNode('DIV');
body.appendChild(rootForm);
const allTextareaIds = [
  'cmd-body', 'docs-cmd-body', 'skill-body', 'subagent-prompt',
  'ai-web-deepseek-prompt', 'ai-web-gemini-prompt', 'ai-web-grok-prompt', 'hook-llm-prompt',
  'sandbox-roots', 'openclaw-import-paste', 'mcp-args', 'mcp-env-vars',
  'mcp-env', 'mcp-headers', 'mcp-env-headers', 'hook-command', 'hook-mcp-input',
];
for (const id of allTextareaIds) {
  const ta = makeNode('TEXTAREA', id);
  Object.setPrototypeOf(ta, FakeTextArea.prototype);
  ta.value = '';
  rootForm.appendChild(ta);
  nodes[id] = ta;
}

let lang = 'en';
const docListeners = new Map();
const winListeners = new Map();
const edCtx = vm.createContext({
  assert,
  HTMLTextAreaElement: FakeTextArea,
  Event: class FakeEvent { constructor(type, opts) { this.type = type; this.bubbles = !!(opts && opts.bubbles); } },
  ResizeObserver: class FakeRO { observe() {} },
  document: {
    body,
    getElementById: (id) => nodes[id] || null,
    createElement: (tag) => makeNode(tag),
    createTextNode: (txt) => ({ textContent: String(txt), parentNode: null }),
    addEventListener(type, fn) {
      if (!docListeners.has(type)) { docListeners.set(type, []); }
      docListeners.get(type).push(fn);
    },
  },
  window: {
    innerWidth: 1024,
    innerHeight: 768,
    getComputedStyle: () => ({
      boxSizing: 'border-box', paddingTop: '8px', paddingRight: '10px', paddingBottom: '8px', paddingLeft: '10px',
      borderTopWidth: '0px', borderRightWidth: '0px', borderBottomWidth: '0px', borderLeftWidth: '0px',
      fontFamily: 'monospace', fontSize: '13px', fontWeight: '400', fontStyle: 'normal',
      lineHeight: '20px', letterSpacing: '0px', tabSize: '2', whiteSpace: 'pre-wrap',
      overflowWrap: 'break-word', wordBreak: 'normal',
    }),
    addEventListener(type, fn) {
      if (!winListeners.has(type)) { winListeners.set(type, []); }
      winListeners.get(type).push(fn);
    },
  },
  winListeners,
  docListeners,
  nodes,
});

vm.runInContext(dictSource + '\n' + lexSource + '\n' + editorSource, edCtx);
const zhDict = vm.runInContext('I18N_ZH', edCtx);
edCtx.t = (k) => (lang === 'zh' && zhDict[k]) ? zhDict[k] : k;

vm.runInContext(`(() => {
  initMarkdownEditors();

  // Only the 8 A-class textareas are wrapped; B-class remain raw.
  for (const id of ['cmd-body', 'docs-cmd-body', 'skill-body', 'subagent-prompt', 'ai-web-deepseek-prompt', 'ai-web-gemini-prompt', 'ai-web-grok-prompt', 'hook-llm-prompt']) {
    assert.equal(nodes[id].dataset.mdEnhanced, '1', id + ' enhanced');
    assert.equal(nodes[id].parentNode.classList.contains('md-editor'), true, id + ' wrapped');
  }
  for (const id of ['sandbox-roots', 'openclaw-import-paste', 'mcp-args', 'mcp-env-vars', 'mcp-env', 'mcp-headers', 'mcp-env-headers', 'hook-command', 'hook-mcp-input']) {
    assert.equal(nodes[id].dataset.mdEnhanced, undefined, id + ' not enhanced');
  }
  assert.equal(nodes['cmd-body'].parentNode.dataset.mdTemplates, 'true');
  assert.equal(nodes['docs-cmd-body'].parentNode.dataset.mdTemplates, 'false');

  // Programmatic .value syncs backdrop highlight automatically.
  const cmdTa = nodes['cmd-body'];
  const content = cmdTa.parentNode.children[0].children[0];
  cmdTa.value = '&&& addTemplate --start\\n{title: T}\\n\\n- Requirements: ok\\n&&& addTemplate --end';
  assert.equal(content.children.length, 5);
  assert.equal(content.children[0].classList.contains('md-block-start'), true);
  assert.equal(content.children[2].classList.contains('md-block-sep'), true);
  assert.equal(content.children[3].children[1].className, 'md-tok-field-requirements');

  // Empty trailing newline gets \u200b sentinel.
  cmdTa.value = 'hi\\n';
  assert.equal(content.children.length, 2);
  assert.equal(content.children[1].textContent, '\\u200b');

  // IME composing does not intercept Enter or open quick menu.
  cmdTa.value = '-';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'compositionstart' });
  cmdTa.dispatchEvent({ type: 'input', isComposing: true });
  assert.equal(mdMenuState.editor, null, 'menu suppressed during IME');
  let prevented = false;
  cmdTa.dispatchEvent({ type: 'keydown', key: 'Enter', isComposing: true, preventDefault() { prevented = true; } });
  assert.equal(prevented, false, 'IME Enter not intercepted');
  cmdTa.dispatchEvent({ type: 'compositionend' });
  assert.equal(mdMenuState.editor.textarea, cmdTa, 'menu opens on compositionend');

  // Keyboard navigation + Enter confirmation + i18n refresh.
  assert.equal(mdMenuState.items.length, 2);
  assert.equal(mdMenuState.active, 0);
  cmdTa.dispatchEvent({ type: 'keydown', key: 'ArrowDown', preventDefault() {} });
  assert.equal(mdMenuState.active, 1);
  let inputEvents = 0;
  cmdTa.addEventListener('input', () => { inputEvents += 1; });
  cmdTa.dispatchEvent({ type: 'keydown', key: 'Enter', preventDefault() {} });
  assert.equal(cmdTa.value, '- [ ] ');
  assert.equal(cmdTa.selectionStart, 6);
  assert.equal(inputEvents, 1, 'dispatches input event for refreshActionBars');
  assert.equal(mdMenuState.editor, null, 'menu closes after confirm');

  // Escape suppresses until next text edit.
  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.items.length, 6);
  cmdTa.dispatchEvent({ type: 'keydown', key: 'Escape', preventDefault() {} });
  assert.equal(mdMenuState.editor, null);
  assert.equal(mdEditors[0].suppressed, true);
  cmdTa.dispatchEvent({ type: 'keyup', key: 'ArrowLeft' });
  assert.equal(mdMenuState.editor, null, 'cursor move does not unsuppress');

  // Tab, Shift+Tab, Enter list continuation, Shift+Enter newline_below, Backspace, and paste via DOM events.
  const docsTa = nodes['docs-cmd-body'];
  docsTa.value = '- item';
  docsTa.setSelectionRange(6, 6);
  docsTa.dispatchEvent({ type: 'keydown', key: 'Tab', preventDefault() {} });
  assert.equal(docsTa.value, '  - item');
  docsTa.dispatchEvent({ type: 'keydown', key: 'Enter', preventDefault() {} });
  assert.equal(docsTa.value, '  - item\\n  - ');
  docsTa.dispatchEvent({ type: 'keydown', key: 'Backspace', preventDefault() {} });
  assert.equal(docsTa.value, '  - item\\n    ');
  docsTa.dispatchEvent({ type: 'keydown', key: 'Enter', shiftKey: true, preventDefault() {} });
  assert.equal(docsTa.value, '  - item\\n    \\n    ');
  docsTa.value = '  - ';
  docsTa.setSelectionRange(4, 4);
  docsTa.dispatchEvent({
    type: 'paste',
    preventDefault() {},
    clipboardData: { types: ['text/plain'], getData: () => 'line1\\n\\tline2' },
  });
  assert.equal(docsTa.value, '  - line1\\n      line2');

  // P1-1: backdrop firing capture scroll does NOT close open quick menu; ancestor scroll DOES close it.
  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.editor.textarea, cmdTa);
  const cmdBackdrop = cmdTa.parentNode.children[0];
  const docsBackdrop = docsTa.parentNode.children[0];
  for (const fn of (winListeners.get('scroll') || [])) { fn({ type: 'scroll', target: cmdBackdrop }); }
  assert.equal(mdMenuState.editor.textarea, cmdTa, 'own backdrop scroll keeps quick menu open');
  for (const fn of (winListeners.get('scroll') || [])) { fn({ type: 'scroll', target: docsBackdrop }); }
  assert.equal(mdMenuState.editor.textarea, cmdTa, 'other editor backdrop scroll keeps quick menu open');

  // P2-4: mdMenuEl itself prevents default mousedown (clicking header/footer/padding will not blur textarea).
  let menuMouseDownPrevented = false;
  mdMenuEl.dispatchEvent({ type: 'mousedown', target: mdMenuTitleEl, preventDefault() { menuMouseDownPrevented = true; } });
  assert.equal(menuMouseDownPrevented, true, 'mdMenuEl prevents mousedown default');

  for (const fn of (winListeners.get('scroll') || [])) { fn({ type: 'scroll', target: document.body }); }
  assert.equal(mdMenuState.editor, null, 'non-exempt scroll closes quick menu');

  // P1-2: Shift+ArrowDown does NOT hijack menu selection; Cmd/Ctrl+A / select / non-empty selection / cursor move closes menu.
  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.active, 0);
  let shiftArrowPrevented = false;
  cmdTa.dispatchEvent({
    type: 'keydown', key: 'ArrowDown', shiftKey: true,
    preventDefault() { shiftArrowPrevented = true; },
  });
  assert.equal(shiftArrowPrevented, false, 'Shift+ArrowDown not hijacked');
  assert.equal(mdMenuState.active, 0, 'Shift+ArrowDown leaves active unchanged');

  let ctrlArrowUpPrevented = false;
  cmdTa.dispatchEvent({
    type: 'keydown', key: 'ArrowUp', ctrlKey: true,
    preventDefault() { ctrlArrowUpPrevented = true; },
  });
  assert.equal(ctrlArrowUpPrevented, false, 'Ctrl+ArrowUp not hijacked');

  cmdTa.dispatchEvent({ type: 'keydown', key: 'ArrowDown', preventDefault() {} });
  assert.equal(mdMenuState.active, 1);
  cmdTa.dispatchEvent({ type: 'keyup', key: 'ArrowDown' });
  assert.equal(mdMenuState.editor.textarea, cmdTa, 'unmodified ArrowDown keyup keeps menu open');

  cmdTa.setSelectionRange(0, 1);
  cmdTa.dispatchEvent({ type: 'keyup', key: 'ArrowDown', shiftKey: true });
  assert.equal(mdMenuState.editor, null, 'Shift+ArrowDown with non-empty selection closes menu');

  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.editor.textarea, cmdTa);
  cmdTa.setSelectionRange(0, 1);
  cmdTa.dispatchEvent({ type: 'select' });
  assert.equal(mdMenuState.editor, null, 'select event on non-empty selection closes menu');

  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.editor.textarea, cmdTa);
  cmdTa.setSelectionRange(0, 1);
  cmdTa.dispatchEvent({ type: 'keyup', key: 'a', metaKey: true });
  assert.equal(mdMenuState.editor, null, 'Cmd+A keyup closes menu');

  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.editor.textarea, cmdTa);
  cmdTa.setSelectionRange(0, 0);
  cmdTa.dispatchEvent({ type: 'keyup', key: 'e', ctrlKey: true });
  assert.equal(mdMenuState.editor, null, 'Ctrl+E moving cursor off trigger closes menu');

  // P2-4 & P2-5: disabled / readOnly suppress quick menu, Tab, Enter, Backspace, paste, and mdConfirmMenuActive.
  for (const mode of ['disabled', 'readOnly']) {
    docsTa[mode] = true;
    docsTa.value = '#';
    docsTa.setSelectionRange(1, 1);
    docsTa.dispatchEvent({ type: 'input' });
    assert.equal(mdMenuState.editor, null, mode + ' suppresses quick menu on input');
    docsTa.dispatchEvent({ type: 'compositionend' });
    assert.equal(mdMenuState.editor, null, mode + ' suppresses quick menu on compositionend');

    let intercepted = false;
    docsTa.value = '- item';
    docsTa.setSelectionRange(6, 6);
    docsTa.dispatchEvent({ type: 'keydown', key: 'Tab', preventDefault() { intercepted = true; } });
    docsTa.dispatchEvent({ type: 'keydown', key: 'Enter', preventDefault() { intercepted = true; } });
    docsTa.dispatchEvent({ type: 'keydown', key: 'Enter', shiftKey: true, preventDefault() { intercepted = true; } });
    docsTa.value = '- ';
    docsTa.setSelectionRange(2, 2);
    docsTa.dispatchEvent({ type: 'keydown', key: 'Backspace', preventDefault() { intercepted = true; } });
    docsTa.dispatchEvent({
      type: 'paste',
      preventDefault() { intercepted = true; },
      clipboardData: { types: ['text/plain'], getData: () => 'pasted' },
    });
    assert.equal(intercepted, false, mode + ' does not intercept Tab/Enter/Backspace/paste');
    assert.equal(docsTa.value, '- ', mode + ' does not mutate value');

    docsTa[mode] = false;
    docsTa.value = '#';
    docsTa.setSelectionRange(1, 1);
    docsTa.dispatchEvent({ type: 'input' });
    assert.equal(mdMenuState.editor.textarea, docsTa);
    docsTa[mode] = true;
    mdConfirmMenuActive();
    assert.equal(mdMenuState.editor, null, mode + ' mdConfirmMenuActive closes menu');
    assert.equal(docsTa.value, '#', mode + ' mdConfirmMenuActive does not insert');
    docsTa[mode] = false;
  }

  // P2-3: applyMdTextEdit fallback re-dispatches input even if execCommand fired a stale input.
  docsTa.value = '- item';
  docsTa.setSelectionRange(6, 6);
  const tabInputValues = [];
  const onTabInput = () => { tabInputValues.push(docsTa.value); };
  docsTa.addEventListener('input', onTabInput);
  document.execCommand = () => {
    docsTa._rawVal = 'stale-exec';
    docsTa.dispatchEvent(new Event('input', { bubbles: true }));
    return false;
  };
  try {
    docsTa.dispatchEvent({ type: 'keydown', key: 'Tab', preventDefault() {} });
  } finally {
    delete document.execCommand;
    docsTa.removeEventListener('input', onTabInput);
  }
  assert.equal(docsTa.value, '  - item');
  assert.deepEqual(tabInputValues, ['stale-exec', '  - item'], 'fallback re-dispatches input after stale execCommand input');

  // Stale input during mdConfirmMenuActive fallback also re-dispatches input while keeping quick menu suppressed.
  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  assert.equal(mdMenuState.editor.textarea, cmdTa);
  assert.equal(mdMenuState.active, 0);
  const confirmInputValues = [];
  const onConfirmInput = () => { confirmInputValues.push(cmdTa.value); };
  cmdTa.addEventListener('input', onConfirmInput);
  document.execCommand = () => {
    cmdTa._rawVal = 'stale-confirm';
    cmdTa.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  };
  try {
    cmdTa.dispatchEvent({ type: 'keydown', key: 'Enter', preventDefault() {} });
  } finally {
    delete document.execCommand;
    cmdTa.removeEventListener('input', onConfirmInput);
  }
  assert.equal(cmdTa.value, '# ');
  assert.equal(cmdTa.selectionStart, 2);
  assert.deepEqual(confirmInputValues, ['stale-confirm', '# '], 'confirm fallback re-dispatches input');
  assert.equal(mdMenuState.editor, null, 'quick menu stays suppressed after confirm fallback');
  assert.equal(mdEditors[0].suppressNextInput, false, 'suppressNextInput cleanly reset');
})()`, edCtx);

lang = 'zh';
vm.runInContext(`(() => {
  const cmdTa = nodes['cmd-body'];
  cmdTa.value = '#';
  cmdTa.setSelectionRange(1, 1);
  cmdTa.dispatchEvent({ type: 'input' });
  refreshMarkdownMenuI18n();
  assert.equal(mdMenuTitleEl.textContent, 'Markdown');
  assert.equal(mdMenuItemsEl.children[0].children[0].textContent, '一级标题');
  assert.equal(mdMenuFooterEl.textContent, '↑↓ 选择 · ↵ 插入 · esc 关闭');
})()`, edCtx);
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(harness)
        .arg(&lex_path)
        .arg(&editor_path)
        .arg(&dict_path)
        .output()
        .expect("node md_editor VM tests start");
    assert!(
        output.status.success(),
        "md_editor Node VM tests failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

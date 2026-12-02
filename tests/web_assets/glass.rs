//! Glass 主题分段指示块（`.seg-pill` / `.web-tab-pill`）状态锁与样式边界回归测试。

use std::process::Command;

use super::{assets_dir, node_available, read};

#[test]
fn glass_tabs_lock_pill_to_active_and_distinguish_text_states() {
    let theme_css = read("theme.css");
    let compact_css: String = theme_css.split_whitespace().collect::<Vec<_>>().join(" ");
    for expected in [
        "--glass-tab-idle: rgba(235, 235, 245, .52);",
        "--glass-tab-hover: rgba(235, 235, 245, .85);",
        "--glass-focus-ring: rgba(255, 255, 255, .42);",
        "html[data-theme=\"glass\"] .web-tab:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .web-tab:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] .web-tab.active, html[data-theme=\"glass\"] .web-tab.active:hover",
        "html[data-theme=\"glass\"] .select-option:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .select-option:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] .select-option.selected { background: transparent; color: var(--glass-tab-idle); font-weight: 600; box-shadow: none; }",
        "html[data-theme=\"glass\"] .select-option.active, html[data-theme=\"glass\"] .select-option.active:hover",
        "html[data-theme=\"glass\"] .range-btn:hover, html[data-theme=\"glass\"] .provider-tab:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .range-btn:focus-visible, html[data-theme=\"glass\"] .provider-tab:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] .range-btn.active:hover",
        "html[data-theme=\"glass\"] .provider-tab.active:hover",
        "html[data-theme=\"glass\"] nav.side button:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] nav.side button:focus-visible { outline: 2px solid var(--glass-focus-ring); outline-offset: -2px; }",
        "html[data-theme=\"glass\"] nav.side button.active:hover",
        "html[data-theme=\"glass\"] nav.side button.side-group-toggle, html[data-theme=\"glass\"] nav.side button.side-group-toggle.active { font-weight: 600; }",
        "html[data-theme=\"glass\"] .nav-item:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .nav-item:focus-visible, html[data-theme=\"glass\"] .nav-item:has(> button.nav-name:focus-visible)",
        "html[data-theme=\"glass\"] .provider-list .nav-item, html[data-theme=\"glass\"] .command-list .nav-item { background: transparent; color: var(--glass-tab-idle); }",
        "html[data-theme=\"glass\"] .provider-list .nav-item:hover, html[data-theme=\"glass\"] .command-list .nav-item:hover { background: transparent; color: var(--glass-tab-hover); }",
        "html[data-theme=\"glass\"] .provider-list .nav-item.selected:hover",
        "html[data-theme=\"glass\"] .command-list .nav-item.selected:hover",
        "html[data-theme=\"glass\"] .nav-item .tag, html[data-theme=\"glass\"] .nav-item .nav-status:not(.connected) { color: var(--faint); }",
        "html[data-theme=\"glass\"] .nav-item.selected .tag, html[data-theme=\"glass\"] .nav-item.selected .nav-status:not(.connected) { color: var(--muted); }",
        "html[data-theme=\"glass\"] .hooks-tools-panel {",
        "html[data-theme=\"glass\"] .hooks-tool-chip {",
    ] {
        assert!(
            compact_css.contains(expected),
            "theme.css missing glass tab state rule: {expected}"
        );
    }
    assert!(
        !compact_css.contains("nav.side .side-group-toggle { color: var(--text);"),
        "side-group-toggle must follow the same idle/hover/active color hierarchy"
    );
    // Default 视图样式表不得混入 Glass 专用令牌。
    for default_css in [
        "web.css",
        "home.css",
        "settings.css",
        "usage.css",
        "todo.css",
    ] {
        let body = read(default_css);
        assert!(
            !body.contains("--glass-tab-") && !body.contains("--glass-focus-ring"),
            "{default_css} must not leak glass theme tokens"
        );
    }

    let web_js = read("web.js");
    for forbidden in [
        "pointerover",
        "pointerleave",
        "focusin",
        "focusout",
        "segmentPreview",
        "setSegmentPreview",
        "clearSegmentPreview",
    ] {
        assert!(
            !web_js.contains(forbidden),
            "web.js must not retain hover/focus pill tracking symbol `{forbidden}`"
        );
    }
    // 设置列表重绘时必须通过 clearSegmentList 保留 .seg-pill，保证切项平滑滑动。
    for script in [
        "settings_commands.js",
        "settings_docs.js",
        "settings_models.js",
        "settings_mcp.js",
        "settings_skills.js",
        "settings_subagents.js",
        "settings_hooks.js",
        "settings_remote.js",
    ] {
        assert!(
            read(script).contains("clearSegmentList("),
            "{script} must preserve .seg-pill via clearSegmentList() during list rerenders"
        );
    }

    if !node_available() {
        eprintln!("skipping glass pill runtime check: node not found");
        return;
    }

    let script_path = assets_dir().join("web.js");
    let harness = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const scriptPath = process.argv[1];
const source = fs.readFileSync(scriptPath, 'utf8');

class FakeElement {
  constructor(tag, classes = [], opts = {}) {
    this.tagName = tag.toUpperCase();
    this.dataset = {};
    this.style = {};
    this.children = [];
    this.childNodes = this.children;
    this.parentElement = null;
    this.parentNode = null;
    this.isConnected = true;
    this.hidden = !!opts.hidden;
    this.disabled = false;
    this.textContent = '';
    this.rect = opts.rect || { left: 0, width: 100, top: 0, height: 32, bottom: 32 };
    this.offsetTop = opts.offsetTop || 0;
    this.offsetHeight = opts.offsetHeight || 32;
    this.clientLeft = 0;
    this.scrollLeft = 0;
    this.scrollTop = 0;
    this.scrollHeight = opts.scrollHeight || 0;
    this.clientHeight = opts.clientHeight || 0;
    this.listeners = new Map();
    const set = new Set(classes);
    this._classes = set;
    this.classList = {
      add: (...xs) => xs.forEach((x) => set.add(x)),
      remove: (...xs) => xs.forEach((x) => set.delete(x)),
      toggle: (x, force) => {
        const next = force === undefined ? !set.has(x) : !!force;
        if (next) { set.add(x); } else { set.delete(x); }
        return next;
      },
      contains: (x) => set.has(x)
    };
  }
  set className(val) {
    this._classes.clear();
    for (const part of String(val || '').split(/\s+/).filter(Boolean)) {
      this._classes.add(part);
    }
  }
  get className() { return Array.from(this._classes).join(' '); }
  get firstChild() { return this.children[0] || null; }
  setAttribute() {}
  removeAttribute() {}
  getBoundingClientRect() { return this.rect; }
  replaceChildren() {
    for (const child of this.children) { child.parentElement = null; child.parentNode = null; }
    this.children.length = 0;
  }
  appendChild(child) {
    child.parentElement = this;
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  removeChild(child) {
    const idx = this.children.indexOf(child);
    if (idx >= 0) {
      this.children.splice(idx, 1);
      child.parentElement = null;
      child.parentNode = null;
    }
    return child;
  }
  remove() { if (this.parentNode) { this.parentNode.removeChild(this); } }
  prepend(child) {
    child.parentElement = this;
    child.parentNode = this;
    this.children.unshift(child);
    return child;
  }
  contains(node) {
    let cur = node;
    while (cur) { if (cur === this) { return true; } cur = cur.parentNode; }
    return false;
  }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) { this.listeners.set(type, []); }
    this.listeners.get(type).push(fn);
  }
  dispatch(type, event) {
    for (const fn of (this.listeners.get(type) || [])) { fn(event || { preventDefault() {} }); }
  }
  closest(sel) {
    if (sel === '[hidden]') {
      let cur = this;
      while (cur) {
        if (cur.hidden) { return cur; }
        cur = cur.parentElement;
      }
      return null;
    }
    return null;
  }
  matches(sel) {
    return sel.split(',').map((s) => s.trim()).some((part) => {
      const cleaned = part.replace(/^:scope\s*>\s*/, '');
      const tagMatch = cleaned.match(/^[a-z]+/i);
      if (tagMatch && this.tagName !== tagMatch[0].toUpperCase()) { return false; }
      const classMatches = cleaned.match(/\.[a-z0-9_-]+/gi) || [];
      return classMatches.every((c) => this._classes.has(c.slice(1)));
    });
  }
  querySelectorAll(sel) {
    const out = [];
    const directOnly = sel.includes(':scope >');
    const walk = (node) => {
      for (const child of node.children) {
        if (child.matches(sel)) { out.push(child); }
        if (!directOnly) { walk(child); }
      }
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}

const observers = [];
class FakeMutationObserver {
  constructor(cb) { this.cb = cb; observers.push(this); }
  observe(target) { this.target = target; }
  trigger(records) { this.cb(records); }
}

const timers = new Map();
let nextTimerId = 1;
function flushTimers() {
  for (const [id, fn] of Array.from(timers.entries())) {
    timers.delete(id);
    fn();
  }
}

const context = vm.createContext({
  Element: FakeElement,
  MutationObserver: FakeMutationObserver,
  location: { search: '', hash: '#/', pathname: '/' },
  history: { replaceState() {} },
  URLSearchParams,
  setTimeout: (fn) => { const id = nextTimerId++; timers.set(id, fn); return id; },
  clearTimeout: (id) => { timers.delete(id); },
  window: {
    addEventListener() {},
    matchMedia: () => ({ matches: false }),
    innerHeight: 900,
    innerWidth: 1200
  },
  document: {
    readyState: 'loading',
    documentElement: { dataset: { theme: 'glass' } },
    body: new FakeElement('body'),
    title: '',
    addEventListener() {},
    createElement(tag) { return new FakeElement(tag); },
    getElementById() { return null; },
    querySelector() { return null; },
    querySelectorAll() { return []; }
  },
  observers,
  flushTimers,
  assert
});

vm.runInContext(source, context, { filename: scriptPath });

vm.runInContext(`(() => {
  // 1) 顶栏/分段水平组（.web-tabs / .range-group / .provider-tabs）：无 hover/focus 监听，首次瞬移、切项平滑滑动。
  for (const [sel, cls, tag] of [
    ['.web-tabs', 'web-tab', 'a'],
    ['.range-group', 'range-btn', 'button'],
    ['.provider-tabs', 'provider-tab', 'button']
  ]) {
    const group = new Element('div', [sel.slice(1)], { rect: { left: 0, width: 320 } });
    if (sel === '.web-tabs') { group.appendChild(new Element('span', ['web-tab-pill'])); }
    const first = new Element(tag, [cls, 'active'], { rect: { left: 10, width: 60 } });
    const second = new Element(tag, [cls], { rect: { left: 80, width: 84 } });
    group.appendChild(first);
    group.appendChild(second);

    const cfg = SEGMENT_GROUPS.find((c) => c.selector === sel);
    bindSegmentGroup(group, cfg);
    for (const evt of ['pointerover', 'pointerleave', 'focusin', 'focusout']) {
      assert.equal(group.listeners.has(evt), false, sel + ' must not register ' + evt);
    }
    syncSegmentPill(group, cfg, true);
    const pill = group.querySelector(':scope > .web-tab-pill, :scope > .seg-pill');
    assert.equal(pill.classList.contains('no-transition'), true, sel + ' snaps on first mount');
    assert.equal(pill.style.width, '60px');
    assert.equal(pill.style.transform, 'translate3d(10px, 0, 0)');

    flushTimers();
    assert.equal(pill.classList.contains('no-transition'), false, sel + ' enables transition after 24ms');

    first.classList.remove('active');
    second.classList.add('active');
    observers[observers.length - 1].trigger([{ type: 'attributes', target: second }]);
    assert.equal(pill.classList.contains('no-transition'), false, sel + ' slides smoothly on active change');
    assert.equal(pill.style.width, '84px');
    assert.equal(pill.style.transform, 'translate3d(80px, 0, 0)');
  }

  // 2) 设置页竖向侧栏：支持折叠子组，隐藏子项时自动跳过。
  const side = new Element('nav', ['side'], { rect: { left: 0, width: 200 } });
  const general = new Element('button', ['active'], { rect: { left: 8, width: 184 }, offsetTop: 12, offsetHeight: 34 });
  const subWrap = new Element('div', ['side-group-children'], { hidden: false });
  const promptTab = new Element('button', ['side-sub-tab'], { rect: { left: 8, width: 184 }, offsetTop: 120, offsetHeight: 30 });
  subWrap.appendChild(promptTab);
  side.appendChild(general);
  side.appendChild(subWrap);

  const sideCfg = SEGMENT_GROUPS.find((c) => c.selector === 'nav.side');
  bindSegmentGroup(side, sideCfg);
  syncSegmentPill(side, sideCfg, true);
  flushTimers();
  const sidePill = side.querySelector(':scope > .seg-pill');
  assert.equal(sidePill.style.height, '34px');
  assert.equal(sidePill.style.transform, 'translate3d(0, 12px, 0)');

  general.classList.remove('active');
  promptTab.classList.add('active');
  syncSegmentPill(side, sideCfg, false);
  assert.equal(sidePill.classList.contains('no-transition'), false);
  assert.equal(sidePill.style.height, '30px');
  assert.equal(sidePill.style.transform, 'translate3d(0, 120px, 0)');

  subWrap.hidden = true;
  syncSegmentPill(side, sideCfg, false);
  assert.equal(sidePill.style.height, '34px');
  assert.equal(sidePill.style.transform, 'translate3d(0, 12px, 0)');

  // 3) 列表（.command-list / .provider-list）：clearSegmentList 保留 .seg-pill，重绘切项仍平滑滑动。
  for (const sel of ['.command-list', '.provider-list']) {
    const list = new Element('div', [sel.slice(1)], { rect: { left: 0, width: 220 } });
    const cfg = SEGMENT_GROUPS.find((c) => c.selector === sel);
    bindSegmentGroup(list, cfg);
    const pill = list.querySelector(':scope > .seg-pill');

    const a1 = new Element('button', ['nav-item', 'selected'], { rect: { left: 8, width: 204 }, offsetTop: 4, offsetHeight: 40 });
    const b1 = new Element('button', ['nav-item'], { rect: { left: 8, width: 204 }, offsetTop: 48, offsetHeight: 40 });
    list.appendChild(a1);
    list.appendChild(b1);
    syncSegmentPill(list, cfg, false);
    flushTimers();
    assert.equal(pill.style.opacity, '1');
    assert.equal(pill.style.transform, 'translate3d(0, 4px, 0)');

    // 模拟真实业务重绘：清空旧行并重建，selected 切到第二行。
    clearSegmentList(list);
    assert.equal(list.querySelector(':scope > .seg-pill'), pill, sel + ' keeps existing pill node');
    const a2 = new Element('button', ['nav-item'], { rect: { left: 8, width: 204 }, offsetTop: 4, offsetHeight: 40 });
    const b2 = new Element('button', ['nav-item', 'selected'], { rect: { left: 8, width: 204 }, offsetTop: 48, offsetHeight: 40 });
    list.appendChild(a2);
    list.appendChild(b2);
    observers[observers.length - 1].trigger([{ type: 'childList', addedNodes: [a2, b2], removedNodes: [a1, b1] }]);
    assert.equal(pill.classList.contains('no-transition'), false, sel + ' slides smoothly across list rerender');
    assert.equal(pill.style.transform, 'translate3d(0, 48px, 0)');
  }

  // 4) createSelect / .select-menu：打开先定位再瞬时落位，方向键平滑滑动，关闭重置，缩减选项钳制 active。
  const host = new Element('div', ['select-host']);
  const sel = createSelect(host, {
    value: 'a',
    options: [
      { value: 'a', label: 'Alpha' },
      { value: 'b', label: 'Beta' },
      { value: 'c', label: 'Gamma' }
    ]
  });
  const button = host.querySelector('.select-button');
  button.rect = { left: 20, top: 40, bottom: 72, width: 160, height: 32 };
  const menu = sel.menu;
  menu.rect = { left: 20, top: 76, bottom: 200, width: 160, height: 124 };
  for (const evt of ['pointerover', 'pointerleave', 'focusin', 'focusout']) {
    assert.equal(menu.listeners.has(evt), false, 'select menu must not register ' + evt);
  }
  const origAppend = menu.appendChild.bind(menu);
  menu.appendChild = (child) => {
    const idx = menu.querySelectorAll(':scope > .select-option').length;
    child.offsetTop = 5 + idx * 30;
    child.offsetHeight = 28;
    child.rect = { left: 25, width: 150, top: 80 + idx * 30, height: 28 };
    return origAppend(child);
  };

  button.dispatch('click');
  const menuPill = menu.querySelector(':scope > .seg-pill');
  assert.equal(menu.style.width, '160px', 'reposition runs on open');
  assert.equal(menuPill.classList.contains('no-transition'), true, 'open snaps pill without sliding');
  assert.equal(menuPill.style.transform, 'translate3d(0, 5px, 0)');

  flushTimers();
  assert.equal(menuPill.classList.contains('no-transition'), false);

  button.dispatch('keydown', { key: 'ArrowDown', preventDefault() {} });
  assert.equal(menuPill.classList.contains('no-transition'), false, 'ArrowDown slides smoothly');
  assert.equal(menuPill.style.transform, 'translate3d(0, 35px, 0)');

  // 打开态缩减选项列表时钳制 active，避免胶囊丢失或跳空。
  sel.setOptions([{ value: 'only', label: 'Only' }]);
  assert.equal(menu.querySelectorAll(':scope > .select-option.active').length, 1);
  assert.equal(menuPill.style.transform, 'translate3d(0, 5px, 0)');

  button.dispatch('keydown', { key: 'Escape', preventDefault() {} });
  assert.equal(menuPill.dataset.segmentSized, undefined, 'close resets segmentSized for next open');
})()`, context);
"#;

    let output = Command::new("node")
        .arg("-e")
        .arg(harness)
        .arg(&script_path)
        .output()
        .expect("node glass pill regression test starts");
    assert!(
        output.status.success(),
        "glass pill regression test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

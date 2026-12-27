// ===== 统一 Web 控制台：共享核心（token / DOM / toast / 自绘 select）与视图路由 =====

const token = new URLSearchParams(location.search).get('token') || '';

function domEl(tag, className, text) {
  const node = document.createElement(tag);
  if (className) { node.className = className; }
  if (text !== undefined && text !== null) { node.textContent = String(text); }
  return node;
}

// 操作结果反馈走统一 toast-host；HTML 已提供宿主时直接复用，避免重复创建。
function toastHost() {
  let host = document.getElementById('toast-host');
  if (!host) {
    host = domEl('div', 'toast-host');
    host.id = 'toast-host';
    host.setAttribute('aria-live', 'polite');
    document.body.appendChild(host);
  }
  return host;
}

function showToast(message, kind) {
  const host = toastHost();
  const item = domEl('div', 'toast' + (kind ? ' ' + kind : ''), message);
  host.appendChild(item);
  setTimeout(() => {
    item.classList.add('leaving');
    setTimeout(() => item.remove(), 200);
  }, 3200);
}

// 菜单挂在 body 上用固定定位，避免被滚动容器裁剪；打开中的实例统一关闭。
const openSelects = new Set();

function createSelect(host, config) {
  if (!host) { return null; }
  const optionsConfig = config || {};
  if (host._selectInstance) {
    openSelects.delete(host._selectInstance);
  }
  if (host._selectMenu && host._selectMenu.parentNode) {
    host._selectMenu.parentNode.removeChild(host._selectMenu);
  }
  host.replaceChildren();
  host.classList.add('select-host');

  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'select-button';
  button.disabled = !!optionsConfig.disabled;
  button.setAttribute('aria-haspopup', 'listbox');
  button.setAttribute('aria-expanded', 'false');
  if (optionsConfig.ariaLabel) {
    button.setAttribute('aria-label', optionsConfig.ariaLabel);
  }
  const label = domEl('span', 'select-label');
  const caret = domEl('span', 'select-caret', '▾');
  button.appendChild(label);
  button.appendChild(caret);
  host.appendChild(button);

  const menu = domEl('div', 'select-menu hidden' + (optionsConfig.menuClass ? ' ' + optionsConfig.menuClass : ''));
  menu.setAttribute('role', 'listbox');
  document.body.appendChild(menu);

  const searchable = !!optionsConfig.searchable;
  let searchInput = null;
  let optionsBox = menu;
  let searchPlaceholder = optionsConfig.searchPlaceholder || webTranslate('Filter…');
  let emptyText = optionsConfig.emptyText || webTranslate('No matches');

  if (searchable) {
    menu.classList.add('select-menu-searchable');
    const searchWrap = domEl('div', 'select-search-wrap');
    searchInput = document.createElement('input');
    searchInput.type = 'text';
    searchInput.className = 'select-search';
    searchInput.autocomplete = 'off';
    searchInput.spellcheck = false;
    searchInput.placeholder = searchPlaceholder;
    searchInput.setAttribute('aria-label', searchPlaceholder);
    searchWrap.appendChild(searchInput);
    menu.appendChild(searchWrap);
    optionsBox = domEl('div', 'select-options');
    menu.appendChild(optionsBox);
    bindSegmentGroup(optionsBox, SELECT_OPTIONS_CONFIG);
  } else {
    bindSegmentGroup(menu, SELECT_MENU_CONFIG);
  }
  const pillContainer = optionsBox;
  const pillConfig = searchable ? SELECT_OPTIONS_CONFIG : SELECT_MENU_CONFIG;

  let options = [];
  let visibleOptions = [];
  let current = optionsConfig.value === undefined ? '' : optionsConfig.value;
  let query = '';
  let active = 0;
  let opened = false;
  let searchComposing = false;
  let searchCompositionEndedAt = 0;

  const recomputeVisible = () => {
    visibleOptions = searchable ? filterSelectOptions(options, query) : options.slice();
  };

  const renderLabel = () => {
    const match = options.find((opt) => opt.value === current);
    label.textContent = match ? match.label : (optionsConfig.placeholder || '');
    label.classList.toggle('placeholder', !match);
  };

  const renderMenu = (immediate) => {
    optionsBox.querySelectorAll(':scope > .select-option, :scope > .select-empty').forEach((row) => row.remove());
    if (searchable && visibleOptions.length === 0) {
      optionsBox.appendChild(domEl('div', 'select-empty', emptyText));
      syncSegmentPill(pillContainer, pillConfig, !!immediate);
      return;
    }
    visibleOptions.forEach((opt, index) => {
      const row = domEl(
        'button',
        'select-option' + (opt.value === current ? ' selected' : '') + (index === active ? ' active' : ''),
        opt.label
      );
      row.type = 'button';
      row.setAttribute('role', 'option');
      row.onclick = () => choose(opt.value, true);
      optionsBox.appendChild(row);
    });
    // 键盘移动时让 active 行保持在菜单可视区内，避免 Enter 选中看不见的项。
    const activeRow = optionsBox.querySelectorAll(':scope > .select-option')[active];
    if (activeRow && optionsBox.scrollHeight > optionsBox.clientHeight) {
      const top = activeRow.offsetTop;
      const bottom = top + activeRow.offsetHeight;
      if (top < optionsBox.scrollTop) { optionsBox.scrollTop = top; }
      else if (bottom > optionsBox.scrollTop + optionsBox.clientHeight) {
        optionsBox.scrollTop = bottom - optionsBox.clientHeight;
      }
    }
    syncSegmentPill(pillContainer, pillConfig, !!immediate);
  };

  const reposition = () => {
    const rect = button.getBoundingClientRect();
    const spaceBelow = window.innerHeight - rect.bottom - 8;
    const spaceAbove = rect.top - 8;
    const openUp = spaceBelow < 140 && spaceAbove > spaceBelow;
    const menuWidth = Math.max(rect.width, 140);
    const clampedLeft = Math.max(8, Math.min(rect.left, window.innerWidth - menuWidth - 8));
    menu.style.left = clampedLeft + 'px';
    menu.style.width = menuWidth + 'px';
    const maxMenuHeight = searchable ? 300 : 240;
    menu.style.maxHeight = Math.min(maxMenuHeight, Math.max(120, openUp ? spaceAbove : spaceBelow)) + 'px';
    if (openUp) {
      menu.style.top = 'auto';
      menu.style.bottom = (window.innerHeight - rect.top + 4) + 'px';
    } else {
      menu.style.bottom = 'auto';
      menu.style.top = (rect.bottom + 4) + 'px';
    }
  };

  const close = () => {
    opened = false;
    menu.classList.add('hidden');
    button.setAttribute('aria-expanded', 'false');
    searchComposing = false;
    searchCompositionEndedAt = 0;
    if (searchable) {
      query = '';
      if (searchInput) { searchInput.value = ''; }
      recomputeVisible();
    }
    // 关闭时重置胶囊落位标记，避免下次打开从旧位置滑入。
    const pill = pillContainer.querySelector(':scope > .seg-pill');
    if (pill) { delete pill.dataset.segmentSized; }
    openSelects.delete(instance);
  };

  const choose = (value, notify) => {
    const changed = value !== current;
    current = value;
    close();
    renderLabel();
    if (notify && changed && typeof optionsConfig.onChange === 'function') {
      optionsConfig.onChange(value);
    }
    // Settings 操作条依赖脏状态刷新；Usage 视图无该函数时跳过。
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
  };

  const open = () => {
    if (opened || button.disabled) { return; }
    openSelects.forEach((other) => other.close());
    opened = true;
    menu.classList.remove('hidden');
    button.setAttribute('aria-expanded', 'true');
    searchComposing = false;
    searchCompositionEndedAt = 0;
    if (searchable) {
      query = '';
      if (searchInput) { searchInput.value = ''; }
    }
    recomputeVisible();
    active = Math.max(0, visibleOptions.findIndex((opt) => opt.value === current));
    // 先按视口确定宽度与 maxHeight，再渲染滚动可视区并一次性瞬时落位胶囊。
    reposition();
    renderMenu(true);
    openSelects.add(instance);
    if (searchable && searchInput) {
      searchInput.focus({preventScroll: true});
    }
  };

  button.addEventListener('click', () => {
    if (opened) { close(); } else { open(); }
  });
  button.addEventListener('keydown', (evt) => {
    if (evt.key === 'ArrowDown' || evt.key === 'ArrowUp') {
      evt.preventDefault();
      if (!opened) { open(); return; }
      const step = evt.key === 'ArrowDown' ? 1 : -1;
      active = visibleOptions.length ? (active + step + visibleOptions.length) % visibleOptions.length : 0;
      renderMenu();
      return;
    }
    if (evt.key === 'Enter' || evt.key === ' ') {
      evt.preventDefault();
      if (!opened) { open(); return; }
      if (visibleOptions[active]) { choose(visibleOptions[active].value, true); }
      return;
    }
    if (evt.key === 'Tab') { close(); return; }
    if (evt.key === 'Escape') { close(); }
  });

  if (searchable && searchInput) {
    // 追踪 IME 组合输入态：拼音输入法输入英文后按 Enter 上屏时，绝不立即触发选中。
    // macOS Safari/WebKit 在 compositionend 之后同帧仍可能补发一次 isComposing=false 的 Enter keydown，
    // 通过短时间戳窗口忽略这一下上屏回车，下一次正常按 Enter 再选中模型。
    searchInput.addEventListener('compositionstart', () => {
      searchComposing = true;
    });
    searchInput.addEventListener('compositionend', () => {
      searchComposing = false;
      searchCompositionEndedAt = Date.now();
      query = searchInput.value || '';
      recomputeVisible();
      active = 0;
      renderMenu(false);
    });
    searchInput.addEventListener('blur', () => {
      searchComposing = false;
      searchCompositionEndedAt = 0;
    });
    searchInput.addEventListener('input', (evt) => {
      if (searchComposing || (evt && evt.isComposing)) { return; }
      query = searchInput.value || '';
      recomputeVisible();
      active = 0;
      renderMenu(false);
    });
    searchInput.addEventListener('keydown', (evt) => {
      if (searchComposing || evt.isComposing || evt.keyCode === 229) {
        return;
      }
      if (evt.key === 'Enter' && searchCompositionEndedAt && (Date.now() - searchCompositionEndedAt) < 80) {
        searchCompositionEndedAt = 0;
        return;
      }
      if (evt.key === 'ArrowDown' || evt.key === 'ArrowUp') {
        evt.preventDefault();
        if (!visibleOptions.length) { return; }
        const step = evt.key === 'ArrowDown' ? 1 : -1;
        active = (active + step + visibleOptions.length) % visibleOptions.length;
        renderMenu(false);
        return;
      }
      if (evt.key === 'Enter') {
        evt.preventDefault();
        if (visibleOptions[active]) {
          choose(visibleOptions[active].value, true);
          button.focus();
        }
        return;
      }
      if (evt.key === 'Escape') {
        evt.preventDefault();
        evt.stopPropagation();
        close();
        button.focus();
        return;
      }
      if (evt.key === 'Tab') {
        close();
      }
    });
  }

  const instance = {
    el: host,
    menu: menu,
    value: () => current,
    close: close,
    // 宿主被整块重绘丢弃时调用：菜单挂在 body 上，必须显式移除。
    destroy: () => {
      close();
      if (menu.parentNode) { menu.parentNode.removeChild(menu); }
      host._selectMenu = null;
    },
    reposition: reposition,
    setOptions: (next, value) => {
      options = next || [];
      if (value !== undefined) { current = value; }
      if (!options.some((opt) => opt.value === current)) { current = ''; }
      recomputeVisible();
      const matched = visibleOptions.findIndex((opt) => opt.value === current);
      active = matched >= 0 ? matched : Math.min(active, Math.max(0, visibleOptions.length - 1));
      renderLabel();
      renderMenu(!opened);
    },
    setValue: (value) => {
      current = value;
      recomputeVisible();
      const matched = visibleOptions.findIndex((opt) => opt.value === current);
      if (matched >= 0) { active = matched; }
      renderLabel();
      if (opened) { renderMenu(false); }
    },
    setDisabled: (disabled) => {
      button.disabled = !!disabled;
      if (disabled && opened) { close(); }
    },
    setAriaLabel: (text) => {
      if (text) { button.setAttribute('aria-label', text); }
      else { button.removeAttribute('aria-label'); }
    },
    setSearchPlaceholder: (text) => {
      searchPlaceholder = text || '';
      if (searchInput) {
        searchInput.placeholder = searchPlaceholder;
        searchInput.setAttribute('aria-label', searchPlaceholder);
      }
    },
    setEmptyText: (text) => {
      emptyText = text || '';
      if (opened && searchable && visibleOptions.length === 0) {
        renderMenu(true);
      }
    }
  };
  host._selectMenu = menu;
  host._selectInstance = instance;
  instance.setOptions(optionsConfig.options || [], current);
  return instance;
}

// 1:1 复刻 lx `/model` 模糊打分：精确(1000) > 前缀(800) > 子串(600) > 有序子序列(400)。
function lxFuzzyScore(rawTarget, rawQuery) {
  const query = String(rawQuery || '').trim().toLowerCase();
  if (!query) { return 100; }
  const name = String(rawTarget || '').toLowerCase();
  if (!name) { return null; }
  if (name === query) { return 1000; }
  if (name.startsWith(query)) { return 800; }
  if (name.includes(query)) { return 600; }
  // 按 Unicode 码点迭代，避免代理对被拆断。
  const targetChars = Array.from(name);
  const queryChars = Array.from(query);
  let pos = 0;
  for (let i = 0; i < queryChars.length; i++) {
    const needle = queryChars[i];
    let found = false;
    while (pos < targetChars.length) {
      if (targetChars[pos++] === needle) {
        found = true;
        break;
      }
    }
    if (!found) { return null; }
  }
  return 400;
}

// 对选项的多个可搜字段取最高分，按分数降序、同分保持原序。
function filterSelectOptions(options, rawQuery) {
  const query = String(rawQuery || '').trim().toLowerCase();
  if (!query) { return options.slice(); }
  const scored = [];
  for (let i = 0; i < options.length; i++) {
    const opt = options[i];
    const terms = Array.isArray(opt.searchTerms) && opt.searchTerms.length
      ? opt.searchTerms
      : [opt.label];
    let best = null;
    for (let j = 0; j < terms.length; j++) {
      const score = lxFuzzyScore(terms[j], query);
      if (score !== null && (best === null || score > best)) {
        best = score;
      }
    }
    if (best !== null) {
      scored.push({score: best, index: i, opt: opt});
    }
  }
  scored.sort((a, b) => (b.score - a.score) || (a.index - b.index));
  return scored.map((entry) => entry.opt);
}

document.addEventListener('click', (evt) => {
  openSelects.forEach((inst) => {
    if (!inst.el.contains(evt.target) && !inst.menu.contains(evt.target)) {
      inst.close();
    }
  });
});
window.addEventListener('resize', () => {
  openSelects.forEach((inst) => inst.reposition());
  syncSegmentPills(true);
});
window.addEventListener('scroll', () => {
  openSelects.forEach((inst) => inst.reposition());
  if (typeof hideChartTooltip === 'function') { hideChartTooltip(); }
}, true);
document.addEventListener('keydown', (evt) => {
  if (evt.key === 'Escape') {
    if (typeof hideChartTooltip === 'function') { hideChartTooltip(); }
    if (typeof todoChartHideTooltip === 'function') { todoChartHideTooltip(); }
  }
});

// 延迟委托给 i18n.js（web.js 先于 i18n.js 加载，运行时由 bootWeb 保证顺序）。
function webTranslate(text) {
  return typeof t === 'function' ? t(text) : (text === null || text === undefined ? '' : String(text));
}

function webTranslateFormat(template, vars) {
  if (typeof tf === 'function') { return tf(template, vars); }
  let out = webTranslate(template);
  if (!vars) { return out; }
  for (const key of Object.keys(vars)) {
    const val = vars[key] === null || vars[key] === undefined ? '' : String(vars[key]);
    out = out.split('{' + key + '}').join(val);
  }
  return out;
}

// ===== 主题切换：顶部 select 修改外观并持久化到 settings.json =====
// 服务端已在首屏按持久化值注入 <html data-theme>，这里只负责后续切换与跨浏览器同步。
const WEB_THEME_OPTIONS = [
  {value: 'default', label: 'Theme: Default'},
  {value: 'glass', label: 'Theme: Glass'}
];

function webThemeOptions() {
  return WEB_THEME_OPTIONS.map((opt) => ({value: opt.value, label: webTranslate(opt.label)}));
}
let webThemeSelect = null;
let webThemeCurrent = document.documentElement.dataset.theme === 'glass' ? 'glass' : 'default';
let webThemeTouched = false;
// 保存串行化：连续切换时 PUT 按点击顺序落盘，失败只回滚到最后一次成功持久化的主题。
let webThemePersisted = webThemeCurrent;
let webThemeSaveSeq = 0;
let webThemeSaveChain = Promise.resolve();

function applyWebTheme(theme) {
  const next = theme === 'glass' ? 'glass' : 'default';
  webThemeCurrent = next;
  document.documentElement.dataset.theme = next;
  if (webThemeSelect) { webThemeSelect.setValue(next); }
  settleViewTransitions();
  initSegmentPills();
  syncSegmentPills(true);
  if (typeof homeState !== 'undefined' && homeState && homeState.data && typeof homeRenderActivity === 'function') {
    homeRenderActivity(homeState.data.heatmap || null);
  }
}

async function loadWebTheme() {
  const search = new URLSearchParams();
  if (token) { search.set('token', token); }
  try {
    // 服务端没有独立的 GET /api/config；`/api/state` 已包含完整的 config。
    const response = await fetch('/api/state?' + search.toString(), {
      headers: {'Accept': 'application/json'}
    });
    if (!response.ok) { return; }
    const data = await response.json();
    const theme = data && data.config ? data.config.web_theme : '';
    // 用户已经手动切过主题时，忽略这次迟到的初始读取，避免把选择回滚。
    if (webThemeTouched) { return; }
    if (theme === 'default' || theme === 'glass') {
      webThemePersisted = theme;
      applyWebTheme(theme);
    }
  } catch (_error) {
    // 首屏主题已由服务端注入；拉取失败时保持当前外观，不打断页面。
  }
}

async function saveWebTheme(theme) {
  const search = new URLSearchParams();
  if (token) { search.set('token', token); }
  const response = await fetch('/api/config?' + search.toString(), {
    method: 'PUT',
    headers: {'Accept': 'application/json', 'Content-Type': 'application/json'},
    body: JSON.stringify({config: {web_theme: theme}})
  });
  if (response.ok) { return; }
  let message = 'HTTP ' + response.status;
  try {
    const data = await response.json();
    if (data && data.error) { message = data.error; }
  } catch (_error) {
    // 保留状态码文案。
  }
  throw new Error(message);
}

function initWebTheme() {
  const host = document.getElementById('web-theme-select');
  if (!host) { return; }
  webThemeSelect = createSelect(host, {
    ariaLabel: webTranslate('Theme'),
    value: webThemeCurrent,
    options: webThemeOptions(),
    menuClass: 'web-theme-menu',
    onChange: (value) => {
      const seq = ++webThemeSaveSeq;
      webThemeTouched = true;
      applyWebTheme(value);
      webThemeSaveChain = webThemeSaveChain
        .then(() => saveWebTheme(value))
        .then(() => { webThemePersisted = value; })
        .catch((error) => {
          // 已有更新的选择在排队时不要回滚，交给最后一次保存决定最终状态。
          if (seq !== webThemeSaveSeq) { return; }
          applyWebTheme(webThemePersisted);
          showToast(webTranslateFormat('Failed to save theme: {msg}', {msg: error.message}), 'error');
        });
    }
  });
  loadWebTheme();
}

// ===== 视图路由 =====

const VIEWS = ['home', 'settings', 'usage', 'todo'];
// 设置页的 Todo 子 tab 使用 `#view-todo`，顶栏 Todo 看板改用独立 id，避免重复 id。
const VIEW_SECTION_IDS = {home: 'view-home', settings: 'view-settings', usage: 'view-usage', todo: 'view-todo-page'};
function viewSection(name) {
  return document.getElementById(VIEW_SECTION_IDS[name] || ('view-' + name));
}
const VIEW_TITLES = {
  home: 'lx-tui',
  settings: 'lx-tui · Settings',
  usage: 'lx-tui · Usage',
  todo: 'lx-tui · Todo'
};
const VIEW_TAB_LABELS = {
  home: 'Home',
  settings: 'Settings',
  usage: 'Usage',
  todo: 'Todo'
};
const VIEW_CSS = { home: 'css-home', settings: 'css-settings', usage: 'css-usage', todo: 'css-todo' };

function refreshWebShellLabels() {
  if (typeof webLangSelect !== 'undefined' && webLangSelect && typeof webLangSelect.setAriaLabel === 'function') {
    webLangSelect.setAriaLabel(webTranslate('Language'));
  }
  if (webThemeSelect) {
    if (typeof webThemeSelect.setAriaLabel === 'function') {
      webThemeSelect.setAriaLabel(webTranslate('Theme'));
    }
    webThemeSelect.setOptions(webThemeOptions(), webThemeCurrent);
  }
  const activeView = VIEWS.find((name) => {
    const section = viewSection(name);
    return section && section.classList.contains('active');
  }) || viewFromLocation();
  document.title = webTranslate(VIEW_TITLES[activeView] || VIEW_TITLES.home);
  const labelNode = document.getElementById('page-loading-label');
  if (labelNode) {
    labelNode.textContent = webTranslate(pageLoadingState.labelKey || 'Loading…');
  }
}

// ===== 分段指示块：顶栏、视图内小 tab、侧栏、列表与下拉菜单共用选中态滑动逻辑 =====
// 顶栏的 pill 已在 HTML 中；其余分组在启动时注入 .seg-pill，只锁定当前选中项，不随 hover/focus 漂移。
const SELECT_MENU_CONFIG = {selector: '.select-menu:not(.select-menu-searchable)', item: '.select-option', active: '.select-option.active', vertical: true};
const SELECT_OPTIONS_CONFIG = {selector: '.select-options', item: '.select-option', active: '.select-option.active', vertical: true, fallback: false};
const SEGMENT_GROUPS = [
  {selector: '.web-tabs', item: '.web-tab', active: '.web-tab.active'},
  {selector: '.range-group', item: '.range-btn', active: '.range-btn.active'},
  {selector: '.provider-tabs', item: '.provider-tab', active: '.provider-tab.active'},
  {selector: 'nav.side', item: 'button', active: 'button.active', vertical: true},
  {selector: '.command-list', item: '.nav-item', active: '.nav-item.selected', vertical: true, fallback: false},
  {selector: '.provider-list', item: '.nav-item', active: '.nav-item.selected', vertical: true, fallback: false},
  SELECT_MENU_CONFIG,
  SELECT_OPTIONS_CONFIG
];
const segmentPillTimers = new WeakMap();
let glassEnterTimer = null;

// 列表整批重绘时清空非指示块子节点，保留 .seg-pill 以维持点击切换时的平滑滑动。
function clearSegmentList(container) {
  if (!container) { return; }
  for (const node of Array.from(container.childNodes)) {
    if (node instanceof Element
      && (node.classList.contains('seg-pill') || node.classList.contains('web-tab-pill'))) {
      continue;
    }
    container.removeChild(node);
  }
}

function ensureSegmentPill(group) {
  let pill = group.querySelector(':scope > .web-tab-pill, :scope > .seg-pill');
  if (!pill) {
    pill = document.createElement('span');
    pill.className = 'seg-pill';
    pill.setAttribute('aria-hidden', 'true');
    group.prepend(pill);
  }
  return pill;
}

function isSegmentVisible(el) {
  return !!el && el.isConnected && !el.closest('[hidden]') && el.getBoundingClientRect().width > 0;
}

// 指示块只跟随当前可见的选中项；无可见选中项时按配置回退到首个可见条目。
function segmentTarget(group, config) {
  for (const active of group.querySelectorAll(config.active)) {
    if (isSegmentVisible(active)) { return active; }
  }
  if (config.fallback === false) { return null; }
  for (const item of group.querySelectorAll(config.item)) {
    if (isSegmentVisible(item)) { return item; }
  }
  return null;
}

function syncSegmentPill(group, config, immediate) {
  const pill = ensureSegmentPill(group);
  const target = segmentTarget(group, config);
  if (!target) {
    pill.style.opacity = '0';
    delete pill.dataset.segmentSized;
    return;
  }
  const groupRect = group.getBoundingClientRect();
  const rect = target.getBoundingClientRect();
  if (!rect.width || !groupRect.width) {
    // 隐藏视图量不到布局：等可见后再直接落位，避免从 0 宽度滑入。
    pill.style.opacity = '0';
    delete pill.dataset.segmentSized;
    return;
  }
  const instant = immediate || !pill.dataset.segmentSized;
  if (instant) {
    pill.classList.add('no-transition');
    const timer = segmentPillTimers.get(pill);
    if (timer) { clearTimeout(timer); }
    segmentPillTimers.set(pill, setTimeout(() => {
      pill.classList.remove('no-transition');
      segmentPillTimers.delete(pill);
    }, 24));
  }
  pill.dataset.segmentSized = '1';
  pill.style.opacity = '1';
  if (config.vertical) {
    // offsetTop/Height 不受父级 scale 动画影响，菜单/列表入场时也能量到真实位置。
    pill.style.height = target.offsetHeight + 'px';
    pill.style.transform = 'translate3d(0, ' + target.offsetTop + 'px, 0)';
  } else {
    const x = rect.left - groupRect.left - group.clientLeft + group.scrollLeft;
    pill.style.width = rect.width + 'px';
    pill.style.transform = 'translate3d(' + x + 'px, 0, 0)';
  }
}

function isSegmentPillNode(node) {
  return node instanceof Element
    && (node.classList.contains('seg-pill') || node.classList.contains('web-tab-pill'));
}

function bindSegmentGroup(group, config) {
  if (group.dataset.segmentBound === '1') { return; }
  group.dataset.segmentBound = '1';
  ensureSegmentPill(group);
  // active 类由各视图脚本切换；childList 负责列表/下拉选项整批重绘后的同步（忽略 pill 自身插入）。
  new MutationObserver((records) => {
    for (const record of records) {
      if (record.type === 'childList') {
        const changed = Array.from(record.addedNodes || []).concat(Array.from(record.removedNodes || []));
        if (changed.length === 0 || changed.some((node) => !isSegmentPillNode(node))) {
          syncSegmentPill(group, config, false);
          return;
        }
        continue;
      }
      if (record.target instanceof Element && record.target.matches(config.item)) {
        syncSegmentPill(group, config, false);
        return;
      }
    }
  }).observe(group, {subtree: true, childList: true, attributes: true, attributeFilter: ['class']});
  // Settings 的 provider tabs 位于懒加载子视图里：从 display:none 变为可见时
  // 分组尺寸才会出现，靠 ResizeObserver 补一次直接落位。
  if (typeof ResizeObserver === 'function') {
    new ResizeObserver(() => syncSegmentPill(group, config, false)).observe(group);
  }
}

function initSegmentPills() {
  for (const config of SEGMENT_GROUPS) {
    for (const group of document.querySelectorAll(config.selector)) {
      bindSegmentGroup(group, config);
    }
  }
}

function syncSegmentPills(immediate) {
  for (const config of SEGMENT_GROUPS) {
    for (const group of document.querySelectorAll(config.selector)) {
      syncSegmentPill(group, config, immediate);
    }
  }
}

// 切换主题/缩放时清掉残留的进场类，避免旧视图被固定在动画终态。
function settleViewTransitions() {
  if (glassEnterTimer) {
    clearTimeout(glassEnterTimer);
    glassEnterTimer = null;
  }
  for (const name of VIEWS) {
    const section = viewSection(name);
    if (!section) { continue; }
    section.onanimationend = null;
    section.classList.remove('glass-enter');
  }
}

// ===== 全局加载遮罩：只盖内容区，顶部导航始终可点 =====
const pageLoadingState = { seq: 0, startedAt: 0, hideTimer: null, labelKey: 'Loading…' };

function resetPageLoading() {
  pageLoadingState.seq += 1;
  pageLoadingState.labelKey = 'Loading…';
  if (pageLoadingState.hideTimer) {
    clearTimeout(pageLoadingState.hideTimer);
    pageLoadingState.hideTimer = null;
  }
  const node = document.getElementById('page-loading');
  if (node) {
    node.classList.add('hidden');
    node.classList.remove('leaving');
  }
}

function showPageLoading(label) {
  const node = document.getElementById('page-loading');
  if (!node) { return 0; }
  if (pageLoadingState.hideTimer) {
    clearTimeout(pageLoadingState.hideTimer);
    pageLoadingState.hideTimer = null;
  }
  pageLoadingState.labelKey = label || 'Loading…';
  const labelNode = document.getElementById('page-loading-label');
  if (labelNode) { labelNode.textContent = webTranslate(pageLoadingState.labelKey); }
  node.classList.remove('hidden', 'leaving');
  pageLoadingState.seq += 1;
  pageLoadingState.startedAt = Date.now();
  return pageLoadingState.seq;
}

// 至少展示 180ms，避免快请求闪一下反而像故障；过期请求不得关闭新遮罩。
function hidePageLoading(seq) {
  const node = document.getElementById('page-loading');
  if (!node || (seq && seq !== pageLoadingState.seq)) { return; }
  const wait = Math.max(0, 180 - (Date.now() - pageLoadingState.startedAt));
  if (pageLoadingState.hideTimer) { clearTimeout(pageLoadingState.hideTimer); }
  pageLoadingState.hideTimer = setTimeout(() => {
    pageLoadingState.hideTimer = null;
    if (seq !== pageLoadingState.seq) { return; }
    node.classList.add('leaving');
    setTimeout(() => {
      if (seq !== pageLoadingState.seq) { return; }
      node.classList.add('hidden');
      node.classList.remove('leaving');
    }, 220);
  }, wait);
}

function settingsTabFromHash() {
  const rawHash = location.hash.replace(/^#\/?/, '');
  const queryIndex = rawHash.indexOf('?');
  if (queryIndex >= 0) {
    const fromHash = new URLSearchParams(rawHash.slice(queryIndex + 1)).get('tab');
    if (fromHash) { return fromHash; }
  }
  return new URLSearchParams(location.search).get('tab') || '';
}

function viewFromLocation() {
  if (location.hash === '#' || location.hash === '#/') { return 'home'; }
  const hash = location.hash.replace(/^#\/?/, '').split('?')[0];
  if (VIEWS.includes(hash)) { return hash; }
  // 旧地址 /settings、/usage、/todo 直达对应视图。
  const path = location.pathname.replace(/\/+$/, '') || '/';
  if (path === '/settings') { return 'settings'; }
  if (path === '/usage') { return 'usage'; }
  if (path === '/todo') { return 'todo'; }
  return 'home';
}

function showView(view) {
  if (!VIEWS.includes(view)) { view = 'home'; }
  // 切页先收起上一页尚未结束的加载遮罩、下拉与图表 tooltip，避免样式表切换后残留。
  resetPageLoading();
  openSelects.forEach((inst) => inst.close());
  if (typeof mdCloseQuickMenu === 'function') { mdCloseQuickMenu(); }
  if (typeof hideChartTooltip === 'function') { hideChartTooltip(); }
  if (typeof todoChartHideTooltip === 'function') { todoChartHideTooltip(); }
  const current = VIEWS.find((name) => {
    const section = viewSection(name);
    return section && section.classList.contains('active');
  });
  const reduceMotion = window.matchMedia
    && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const animateGlass = document.documentElement.dataset.theme === 'glass'
    && current && current !== view && !reduceMotion;
  settleViewTransitions();
  for (const name of VIEWS) {
    const section = viewSection(name);
    if (section) { section.classList.toggle('active', name === view); }
    const tab = document.querySelector('.web-tab[data-view="' + name + '"]');
    if (tab) {
      tab.classList.toggle('active', name === view);
      if (name === view) {
        tab.setAttribute('aria-current', 'page');
      } else {
        tab.removeAttribute('aria-current');
      }
    }
  }
  if (animateGlass) {
    const entering = viewSection(view);
    if (entering) {
      const done = () => {
        entering.classList.remove('glass-enter');
        entering.onanimationend = null;
        glassEnterTimer = null;
      };
      entering.classList.add('glass-enter');
      entering.onanimationend = (event) => {
        if (event.target !== entering) { return; }
        done();
      };
      // 后台标签页可能不派发 animationend；兜底清理，避免 will-change 长期驻留。
      glassEnterTimer = setTimeout(done, 260);
    }
  }
  // 非当前视图的样式表用 media="not all" 挂起，不销毁节点、不重新请求。
  for (const [name, id] of Object.entries(VIEW_CSS)) {
    const link = document.getElementById(id);
    if (link) { link.media = name === view ? '' : 'not all'; }
  }
  // 等目标视图的样式表恢复后再量指示块，避免按无样式布局量出错误宽度。
  syncSegmentPills(false);
  if (view !== 'settings' && typeof window.stopAgentsPolling === 'function') {
    window.stopAgentsPolling();
  }
  if (view !== 'home' && typeof window.stopHomeSyncPoll === 'function') {
    window.stopHomeSyncPoll();
  }
  if (view !== 'usage' && typeof window.stopUsageSyncPoll === 'function') {
    window.stopUsageSyncPoll();
  }
  if (view === 'settings') {
    initOnce('settings', 'Loading settings…', window.initSettingsView);
    const requestedTab = settingsTabFromHash();
    if (requestedTab && typeof window.showTab === 'function') {
      window.showTab(requestedTab);
    } else {
      const agentsView = document.getElementById('view-agents');
      if (agentsView && !agentsView.classList.contains('hidden') && typeof window.loadAgents === 'function') {
        window.loadAgents(false);
      }
    }
  }
  if (view === 'usage') {
    if (window.__webInit && window.__webInit.usage === 'done') {
      if (typeof window.loadUsageDashboard === 'function') { window.loadUsageDashboard(); }
    } else {
      initOnce('usage', 'Loading usage…', window.initUsageView);
    }
  }
  if (view === 'todo') { initOnce('todo', 'Loading todos…', window.initTodoView); }
  if (view === 'home') {
    if (window.__webInit && window.__webInit.home === 'done') {
      if (typeof window.loadHomeDashboard === 'function') { window.loadHomeDashboard(); }
    } else {
      initOnce('home', 'Loading overview…', window.initHomeView);
    }
  }
  document.title = webTranslate(VIEW_TITLES[view] || VIEW_TITLES.home);
}

// 首次进入才初始化；失败后允许下次重试，避免一次异常把视图永久卡死。
// 初始化函数返回 Promise 时，全局遮罩持续到它 settle，保证懒加载视图不闪空容器。
function initOnce(key, label, fn) {
  window.__webInit = window.__webInit || {};
  if (window.__webInit[key] === 'done' || window.__webInit[key] === 'running') { return; }
  if (typeof fn !== 'function') { return; }
  window.__webInit[key] = 'running';
  let result;
  try {
    result = fn();
  } catch (error) {
    window.__webInit[key] = 'failed';
    showToast(
      webTranslateFormat('Failed to initialise {view}: {msg}', {
        view: webTranslate(VIEW_TAB_LABELS[key] || key),
        msg: (error && error.message) || String(error || 'error')
      }),
      'error'
    );
    return;
  }
  if (result && typeof result.then === 'function') {
    const seq = showPageLoading(label);
    result.then(
      () => { window.__webInit[key] = 'done'; },
      () => { window.__webInit[key] = 'failed'; }
    ).finally(() => hidePageLoading(seq));
    return;
  }
  window.__webInit[key] = 'done';
}

function bootWeb() {
  const initial = viewFromLocation();
  initSegmentPills();
  if (typeof initWebLang === 'function') { initWebLang(); }
  initWebTheme();
  const path = location.pathname.replace(/\/+$/, '') || '/';
  // 旧地址统一重写为 /?token=...#/<view>，之后切换只改 hash。
  if (path === '/settings' || path === '/usage' || path === '/todo') {
    const hash = initial === 'home' ? '#/' : '#/' + initial;
    history.replaceState(null, '', '/' + location.search + hash);
  }
  // 先接管路由：初始视图初始化失败时，顶栏切页仍然可用并会触发重试。
  window.addEventListener('hashchange', () => showView(viewFromLocation()));
  showView(initial);
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', bootWeb);
} else {
  bootWeb();
}

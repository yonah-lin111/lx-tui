// ===== Web 控制台多语言运行时（EN / 中文，默认 EN，持久化到 settings.json） =====

const WEB_LANG_OPTIONS = [
  {value: 'en', label: 'EN'},
  {value: 'zh', label: '中文'}
];

let webLangSelect = null;
let webLangCurrent = document.documentElement.dataset.lang === 'zh' ? 'zh' : 'en';
let webLangTouched = false;
// 保存串行化：连续切换时 PUT 按点击顺序落盘，失败只回滚到最后一次成功持久化的语言。
let webLangPersisted = webLangCurrent;
let webLangSaveSeq = 0;
let webLangSaveChain = Promise.resolve();
const webLangListeners = new Set();

function getWebLang() {
  return webLangCurrent;
}

// 精确文案翻译：英文原样返回，中文查 I18N_ZH（缺失时回退英文，绝不输出 undefined）。
function t(en) {
  if (en === null || en === undefined) { return ''; }
  const text = String(en);
  if (webLangCurrent !== 'zh') { return text; }
  if (typeof I18N_ZH === 'object' && I18N_ZH && Object.prototype.hasOwnProperty.call(I18N_ZH, text)) {
    return I18N_ZH[text];
  }
  return text;
}

// 带占位符模板翻译：tf('Failed to save theme: {msg}', {msg: 'HTTP 500'})
function tf(template, vars) {
  let out = t(template);
  if (!vars) { return out; }
  for (const key of Object.keys(vars)) {
    const val = vars[key] === null || vars[key] === undefined ? '' : String(vars[key]);
    out = out.split('{' + key + '}').join(val);
  }
  return out;
}

// 注册视图语言刷新钩子（返回取消注册函数）。
function onWebLangChange(fn) {
  if (typeof fn === 'function') { webLangListeners.add(fn); }
  return () => webLangListeners.delete(fn);
}

// 翻译静态 DOM：首次访问把节点原始英文缓存在 dataset，切回 EN 时无损还原。
// 注意：仅替换纯文本节点或独立 span，不破坏内嵌 <input>/<svg>/<code> 子节点。
function translateStaticDom(root) {
  const scope = root || document;
  scope.querySelectorAll('[data-i18n]').forEach((node) => {
    if (node.dataset.i18nEn === undefined) {
      node.dataset.i18nEn = node.textContent;
    }
    const key = node.getAttribute('data-i18n') || node.dataset.i18nEn;
    node.textContent = webLangCurrent === 'zh' ? t(key) : node.dataset.i18nEn;
  });
  scope.querySelectorAll('[data-i18n-legend]').forEach((fieldset) => {
    const legend = fieldset.querySelector(':scope > legend');
    if (!legend) { return; }
    if (legend.dataset.i18nEn === undefined) {
      legend.dataset.i18nEn = legend.textContent;
    }
    const key = fieldset.getAttribute('data-i18n-legend') || legend.dataset.i18nEn;
    legend.textContent = webLangCurrent === 'zh' ? t(key) : legend.dataset.i18nEn;
  });
  scope.querySelectorAll('[data-i18n-placeholder]').forEach((node) => {
    if (node.dataset.i18nPlaceholderEn === undefined) {
      node.dataset.i18nPlaceholderEn = node.getAttribute('placeholder') || '';
    }
    const key = node.getAttribute('data-i18n-placeholder') || node.dataset.i18nPlaceholderEn;
    node.setAttribute('placeholder', webLangCurrent === 'zh' ? t(key) : node.dataset.i18nPlaceholderEn);
  });
  scope.querySelectorAll('[data-i18n-aria]').forEach((node) => {
    if (node.dataset.i18nAriaEn === undefined) {
      node.dataset.i18nAriaEn = node.getAttribute('aria-label') || '';
    }
    const key = node.getAttribute('data-i18n-aria') || node.dataset.i18nAriaEn;
    node.setAttribute('aria-label', webLangCurrent === 'zh' ? t(key) : node.dataset.i18nAriaEn);
  });
  scope.querySelectorAll('[data-i18n-title]').forEach((node) => {
    if (node.dataset.i18nTitleEn === undefined) {
      node.dataset.i18nTitleEn = node.getAttribute('title') || '';
    }
    const key = node.getAttribute('data-i18n-title') || node.dataset.i18nTitleEn;
    node.setAttribute('title', webLangCurrent === 'zh' ? t(key) : node.dataset.i18nTitleEn);
  });
}

function applyWebLanguage(lang) {
  const next = lang === 'zh' ? 'zh' : 'en';
  webLangCurrent = next;
  document.documentElement.dataset.lang = next;
  document.documentElement.lang = next === 'zh' ? 'zh-CN' : 'en';
  if (webLangSelect) { webLangSelect.setValue(next); }
  translateStaticDom(document);
  if (typeof refreshWebShellLabels === 'function') { refreshWebShellLabels(); }
  webLangListeners.forEach((fn) => {
    try { fn(next); } catch (_err) { /* 单视图刷新失败不阻断其它视图 */ }
  });
  // 中英文标签宽度不同，立即把 Glass 分段胶囊重新对齐到当前选中项。
  if (typeof syncSegmentPills === 'function') { syncSegmentPills(true); }
}

async function loadWebLanguage() {
  const search = new URLSearchParams();
  if (typeof token === 'string' && token) { search.set('token', token); }
  try {
    const response = await fetch('/api/state?' + search.toString(), {
      headers: {'Accept': 'application/json'}
    });
    if (!response.ok) { return; }
    const data = await response.json();
    const lang = data && data.config ? data.config.web_language : '';
    // 用户已经手动切过语言时，忽略迟到的初始读取，避免把选择回滚。
    if (webLangTouched) { return; }
    if (lang === 'en' || lang === 'zh') {
      webLangPersisted = lang;
      if (lang !== webLangCurrent) {
        applyWebLanguage(lang);
      }
    }
  } catch (_error) {
    // 首屏语言已由服务端注入；拉取失败时保持当前语言，不打断页面。
  }
}

async function saveWebLanguage(lang) {
  const search = new URLSearchParams();
  if (typeof token === 'string' && token) { search.set('token', token); }
  const response = await fetch('/api/config?' + search.toString(), {
    method: 'PUT',
    headers: {'Accept': 'application/json', 'Content-Type': 'application/json'},
    body: JSON.stringify({config: {web_language: lang}})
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

function initWebLang() {
  const host = document.getElementById('web-lang-select');
  if (host) {
    webLangSelect = createSelect(host, {
      ariaLabel: t('Language'),
      value: webLangCurrent,
      options: WEB_LANG_OPTIONS,
      menuClass: 'web-lang-menu',
      onChange: (value) => {
        const seq = ++webLangSaveSeq;
        webLangTouched = true;
        applyWebLanguage(value);
        webLangSaveChain = webLangSaveChain
          .then(() => saveWebLanguage(value))
          .then(() => { webLangPersisted = value; })
          .catch((error) => {
            // 已有更新的选择在排队时不要回滚，交给最后一次保存决定最终状态。
            if (seq !== webLangSaveSeq) { return; }
            applyWebLanguage(webLangPersisted);
            showToast(tf('Failed to save language: {msg}', {msg: error.message}), 'error');
          });
      }
    });
  }
  applyWebLanguage(webLangCurrent);
  loadWebLanguage();
}

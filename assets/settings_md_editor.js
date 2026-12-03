// ===== Web Settings Markdown Overlay Editor & Caret-Anchored Quick Menu =====
// Zero innerHTML. Wraps 8 Markdown/Prompt textareas while keeping IDs and .value bindings intact.

const MD_EDITOR_TARGETS = [
  { id: 'cmd-body', templates: true, sizeClass: '' },
  { id: 'docs-cmd-body', templates: false, sizeClass: '' },
  { id: 'skill-body', templates: false, sizeClass: 'md-editor-tall' },
  { id: 'subagent-prompt', templates: false, sizeClass: 'md-editor-subagent' },
  { id: 'ai-web-deepseek-prompt', templates: false, sizeClass: 'md-editor-resizable' },
  { id: 'ai-web-gemini-prompt', templates: false, sizeClass: 'md-editor-resizable' },
  { id: 'ai-web-grok-prompt', templates: false, sizeClass: 'md-editor-resizable' },
  { id: 'hook-llm-prompt', templates: false, sizeClass: 'md-editor-compact' },
];
const MD_MIRROR_PROPS = [
  'boxSizing', 'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft',
  'borderTopWidth', 'borderRightWidth', 'borderBottomWidth', 'borderLeftWidth',
  'fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'lineHeight', 'letterSpacing',
  'tabSize', 'whiteSpace', 'overflowWrap', 'wordBreak',
];
const mdEditors = [];
const mdMenuState = { editor: null, trigger: null, items: [], active: 0 };
let mdMenuEl = null, mdMenuTitleEl = null, mdMenuItemsEl = null, mdMenuFooterEl = null, mdCaretMirror = null, mdGlobalEventsBound = false;

function mdTranslate(key) { return typeof t === 'function' ? t(key) : (key == null ? '' : String(key)); }

function mdEnsureMenuDom() {
  if (mdMenuEl) { return mdMenuEl; }
  const menu = document.createElement('div');
  menu.className = 'md-quick-menu hidden';
  menu.setAttribute('role', 'listbox');
  menu.setAttribute('aria-label', mdTranslate('Markdown'));
  menu.addEventListener('mousedown', (e) => { e.preventDefault(); });
  const title = document.createElement('div'); title.className = 'md-quick-menu-title';
  const items = document.createElement('div'); items.className = 'md-quick-menu-items';
  const footer = document.createElement('div'); footer.className = 'md-quick-menu-footer';
  menu.appendChild(title); menu.appendChild(items); menu.appendChild(footer);
  document.body.appendChild(menu);
  mdMenuEl = menu; mdMenuTitleEl = title; mdMenuItemsEl = items; mdMenuFooterEl = footer;
  return menu;
}

function mdCloseQuickMenu() {
  mdMenuState.editor = null; mdMenuState.trigger = null; mdMenuState.items = []; mdMenuState.active = 0;
  if (mdMenuEl) { mdMenuEl.classList.add('hidden'); }
}

function mdSyncMenuActiveRow() {
  if (!mdMenuItemsEl) { return; }
  const rows = mdMenuItemsEl.children;
  for (let i = 0; i < rows.length; i += 1) {
    const isActive = i === mdMenuState.active;
    rows[i].classList.toggle('active', isActive);
    rows[i].setAttribute('aria-selected', isActive ? 'true' : 'false');
    if (isActive && typeof rows[i].scrollIntoView === 'function') { rows[i].scrollIntoView({ block: 'nearest' }); }
  }
}

function mdRenderMenuContent() {
  mdEnsureMenuDom();
  mdMenuEl.setAttribute('aria-label', mdTranslate('Markdown'));
  mdMenuTitleEl.textContent = mdTranslate('Markdown');
  mdMenuFooterEl.textContent = mdTranslate('↑↓ select · ↵ insert · esc close');
  const buttons = mdMenuState.items.map((item, idx) => {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'md-quick-menu-item' + (idx === mdMenuState.active ? ' active' : '');
    btn.setAttribute('role', 'option');
    btn.setAttribute('aria-selected', idx === mdMenuState.active ? 'true' : 'false');
    const label = document.createElement('span'); label.className = 'md-quick-menu-label'; label.textContent = mdTranslate(item.label);
    const preview = document.createElement('span'); preview.className = 'md-quick-menu-preview'; preview.textContent = item.preview;
    btn.appendChild(label); btn.appendChild(preview);
    btn.addEventListener('mouseenter', () => { if (mdMenuState.active !== idx) { mdMenuState.active = idx; mdSyncMenuActiveRow(); } });
    btn.addEventListener('click', (e) => { e.preventDefault(); mdMenuState.active = idx; mdConfirmMenuActive(); });
    return btn;
  });
  mdMenuItemsEl.replaceChildren(...buttons);
}

function mdMeasureCaretRect(textarea, cursorPos) {
  if (!mdCaretMirror) {
    mdCaretMirror = document.createElement('div');
    mdCaretMirror.setAttribute('aria-hidden', 'true');
    Object.assign(mdCaretMirror.style, { position: 'fixed', visibility: 'hidden', pointerEvents: 'none', top: '-9999px', left: '-9999px', overflow: 'hidden' });
    document.body.appendChild(mdCaretMirror);
  }
  const cs = window.getComputedStyle(textarea);
  for (const prop of MD_MIRROR_PROPS) { mdCaretMirror.style[prop] = cs[prop]; }
  mdCaretMirror.style.width = (textarea.clientWidth || textarea.getBoundingClientRect().width) + 'px';
  mdCaretMirror.textContent = (textarea.value || '').slice(0, cursorPos);
  const probe = document.createElement('span');
  probe.textContent = '\u200b';
  mdCaretMirror.appendChild(probe);

  const taRect = textarea.getBoundingClientRect(), mirrorRect = mdCaretMirror.getBoundingClientRect(), probeRect = probe.getBoundingClientRect();
  const lineH = parseFloat(cs.lineHeight) || (parseFloat(cs.fontSize) || 13) * 1.55;
  const left = Math.max(taRect.left, Math.min(taRect.right - 12, taRect.left + (probeRect.left - mirrorRect.left) - textarea.scrollLeft));
  const top = Math.max(taRect.top, Math.min(taRect.bottom - lineH, taRect.top + (probeRect.top - mirrorRect.top) - textarea.scrollTop));
  return { left, top, bottom: top + lineH };
}

function mdPositionQuickMenu(textarea, cursorPos) {
  if (!mdMenuEl) { return; }
  mdMenuEl.classList.remove('hidden');
  const caret = mdMeasureCaretRect(textarea, cursorPos), menuRect = mdMenuEl.getBoundingClientRect();
  const vw = window.innerWidth || 1024, vh = window.innerHeight || 768;
  const spaceBelow = vh - caret.bottom - 8, spaceAbove = caret.top - 8;
  const openAbove = spaceBelow < menuRect.height + 4 && spaceAbove > spaceBelow;
  const top = openAbove ? Math.max(8, caret.top - menuRect.height - 4) : Math.min(Math.max(8, vh - menuRect.height - 8), caret.bottom + 4);
  const left = Math.max(8, Math.min(caret.left, vw - menuRect.width - 8));
  mdMenuEl.style.left = Math.round(left) + 'px';
  mdMenuEl.style.top = Math.round(top) + 'px';
}

function mdOpenQuickMenu(editor, trigger) {
  const items = MD_BLOCK_COMMANDS[trigger.kind] || [];
  if (items.length === 0) { mdCloseQuickMenu(); return; }
  mdMenuState.editor = editor; mdMenuState.trigger = trigger; mdMenuState.items = items; mdMenuState.active = 0;
  mdRenderMenuContent();
  mdPositionQuickMenu(editor.textarea, trigger.to);
}

function mdConfirmMenuActive() {
  const editor = mdMenuState.editor, trigger = mdMenuState.trigger, item = mdMenuState.items[mdMenuState.active];
  if (!editor || !trigger || !item) { mdCloseQuickMenu(); return; }
  if (editor.textarea.disabled || editor.textarea.readOnly) { mdCloseQuickMenu(); return; }
  editor.suppressed = true;
  editor.suppressNextInput = true;
  mdCloseQuickMenu();
  try {
    applyMdTextEdit(editor, {
      from: trigger.from, to: trigger.to, insert: item.text,
      nextStart: trigger.from + item.cursor, nextEnd: trigger.from + item.cursor,
    });
  } finally {
    editor.suppressNextInput = false;
  }
}

function applyMdTextEdit(editor, edit) {
  const textarea = editor.textarea, before = textarea.value || '';
  const expected = before.slice(0, edit.from) + edit.insert + before.slice(edit.to);
  let sawInput = false;
  const onInputFlag = () => { sawInput = true; };
  editor.deferQuickMenu = true;
  textarea.addEventListener('input', onInputFlag, { once: true });
  if (typeof textarea.focus === 'function') { textarea.focus(); }
  if (typeof textarea.setSelectionRange === 'function') { textarea.setSelectionRange(edit.from, edit.to); }
  let applied = false;
  try {
    if (typeof document.execCommand === 'function') {
      applied = (edit.insert === '' && edit.from < edit.to)
        ? document.execCommand('delete', false) : document.execCommand('insertText', false, edit.insert);
    }
  } catch (_err) { applied = false; }
  const needFallback = !applied || textarea.value !== expected;
  if (needFallback) {
    if (typeof textarea.setRangeText === 'function') {
      if (textarea.value === before) { textarea.setRangeText(edit.insert, edit.from, edit.to, 'end'); }
      else { textarea.setRangeText(expected, 0, (textarea.value || '').length, 'end'); }
    } else {
      textarea.value = expected;
    }
  }
  textarea.removeEventListener('input', onInputFlag);
  if (typeof textarea.setSelectionRange === 'function') { textarea.setSelectionRange(edit.nextStart, edit.nextEnd); }
  editor.deferQuickMenu = false;
  if (!sawInput || needFallback) {
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  } else if (editor.suppressNextInput) {
    editor.suppressNextInput = false;
  } else {
    editor.suppressed = false;
    editor.evaluateQuickMenu();
  }
  editor.render();
  editor.syncLayout();
}

function mdBuildLineNodes(text, templates) {
  const lines = text.split('\n'), blocks = templates ? mdScanBlocks(lines) : null, tokenRows = mdScanMarkdown(text, templates);
  const nodes = new Array(lines.length);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i], row = document.createElement('div');
    row.className = 'md-line';
    const block = blocks ? blocks[i] : null;
    if (block) {
      row.classList.add('md-in-block', block.kind === 'template' ? 'md-block-template' : 'md-block-supple');
      if (block.role === 'start') { row.classList.add('md-block-start'); }
      if (block.separator) { row.classList.add('md-block-sep'); }
    }
    if (line.length === 0) { row.textContent = '\u200b'; nodes[i] = row; continue; }
    const tokens = tokenRows[i] || [];
    let pos = 0;
    for (let tIdx = 0; tIdx < tokens.length; tIdx += 1) {
      const tok = tokens[tIdx];
      if (tok.start < pos || tok.end <= tok.start || tok.end > line.length) { continue; }
      if (tok.start > pos) { row.appendChild(document.createTextNode(line.slice(pos, tok.start))); }
      const span = document.createElement('span');
      span.className = 'md-tok-' + tok.kind;
      span.textContent = line.slice(tok.start, tok.end);
      row.appendChild(span);
      pos = tok.end;
    }
    if (pos < line.length) { row.appendChild(document.createTextNode(line.slice(pos))); }
    nodes[i] = row;
  }
  return nodes;
}

function mdBindGlobalEvents() {
  if (mdGlobalEventsBound) { return; }
  mdGlobalEventsBound = true;
  document.addEventListener('mousedown', (e) => {
    if (!mdMenuState.editor || !mdMenuEl) { return; }
    if (mdMenuEl.contains(e.target) || e.target === mdMenuState.editor.textarea) { return; }
    mdCloseQuickMenu();
  });
  window.addEventListener('resize', () => { mdCloseQuickMenu(); syncVisibleMarkdownEditors(); });
  window.addEventListener('scroll', (e) => {
    if (mdMenuEl && (e.target === mdMenuEl || mdMenuEl.contains(e.target))) { return; }
    if (mdMenuState.editor && (e.target === mdMenuState.editor.textarea || e.target === mdMenuState.editor.backdrop)) { return; }
    if (mdEditors.some((ed) => e.target === ed.backdrop)) { return; }
    mdCloseQuickMenu();
  }, true);
}

function enhanceMarkdownEditor(textarea, opts) {
  if (!textarea || textarea.dataset.mdEnhanced === '1') { return null; }
  const options = opts || {}, templates = !!options.templates, sizeClass = options.sizeClass || '';
  textarea.dataset.mdEnhanced = '1';
  mdBindGlobalEvents();

  const wrapper = document.createElement('div');
  wrapper.className = 'md-editor' + (sizeClass ? ' ' + sizeClass : '');
  wrapper.dataset.mdTemplates = templates ? 'true' : 'false';
  const backdrop = document.createElement('div');
  backdrop.className = 'md-editor-backdrop';
  backdrop.setAttribute('aria-hidden', 'true');
  const content = document.createElement('div');
  content.className = 'md-editor-content';
  backdrop.appendChild(content);
  textarea.classList.add('md-editor-input');
  textarea.setAttribute('spellcheck', 'false');
  if (textarea.parentNode) { textarea.parentNode.insertBefore(wrapper, textarea); }
  wrapper.appendChild(backdrop);
  wrapper.appendChild(textarea);

  const editor = {
    textarea, wrapper, backdrop, content, templates,
    isComposing: false, suppressed: false, suppressNextInput: false, deferQuickMenu: false,
    render() { content.replaceChildren(...mdBuildLineNodes(textarea.value || '', templates)); editor.syncScroll(); },
    syncScroll() { backdrop.scrollTop = textarea.scrollTop; backdrop.scrollLeft = textarea.scrollLeft; },
    syncLayout() {
      if (textarea.clientWidth > 0) { backdrop.style.width = textarea.clientWidth + 'px'; }
      if (textarea.clientHeight > 0) { backdrop.style.height = textarea.clientHeight + 'px'; }
      editor.syncScroll();
    },
    evaluateQuickMenu() {
      if (editor.isComposing || editor.suppressed || textarea.disabled || textarea.readOnly || textarea.selectionStart !== textarea.selectionEnd) {
        if (mdMenuState.editor === editor) { mdCloseQuickMenu(); }
        return;
      }
      const trigger = mdMatchBlockTrigger(textarea.value || '', textarea.selectionStart);
      if (!trigger) { if (mdMenuState.editor === editor) { mdCloseQuickMenu(); } return; }
      mdOpenQuickMenu(editor, trigger);
    },
  };

  const protoDesc = typeof HTMLTextAreaElement !== 'undefined' ? Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value') : null;
  if (protoDesc && protoDesc.get && protoDesc.set) {
    Object.defineProperty(textarea, 'value', {
      configurable: true, enumerable: true,
      get() { return protoDesc.get.call(this); },
      set(next) {
        protoDesc.set.call(this, next == null ? '' : String(next));
        if (mdMenuState.editor === editor) { mdCloseQuickMenu(); }
        editor.render();
        editor.syncLayout();
      },
    });
  }

  const validateOpenMenuCursor = () => {
    if (mdMenuState.editor !== editor) { return; }
    if (textarea.selectionStart !== textarea.selectionEnd) { mdCloseQuickMenu(); return; }
    const trigger = mdMatchBlockTrigger(textarea.value || '', textarea.selectionStart);
    if (!trigger || !mdMenuState.trigger || trigger.kind !== mdMenuState.trigger.kind || trigger.to !== mdMenuState.trigger.to) { mdCloseQuickMenu(); }
  };

  textarea.addEventListener('compositionstart', () => { editor.isComposing = true; if (mdMenuState.editor === editor) { mdCloseQuickMenu(); } });
  textarea.addEventListener('compositionend', () => {
    editor.isComposing = false; editor.suppressed = false;
    editor.render(); editor.syncLayout(); editor.evaluateQuickMenu();
  });
  textarea.addEventListener('scroll', () => { editor.syncScroll(); if (mdMenuState.editor === editor) { mdCloseQuickMenu(); } });
  textarea.addEventListener('blur', () => { if (mdMenuState.editor === editor) { mdCloseQuickMenu(); } });
  textarea.addEventListener('mouseup', validateOpenMenuCursor);
  textarea.addEventListener('select', validateOpenMenuCursor);
  textarea.addEventListener('keyup', (e) => {
    if (mdMenuState.editor !== editor) { return; }
    const unmodified = !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey;
    if (unmodified && (e.key === 'ArrowUp' || e.key === 'ArrowDown' || e.key === 'Escape')) { return; }
    validateOpenMenuCursor();
  });
  textarea.addEventListener('input', (e) => {
    editor.render(); editor.syncLayout();
    if (editor.isComposing || (e && e.isComposing) || editor.deferQuickMenu) { return; }
    if (editor.suppressNextInput) { editor.suppressNextInput = false; return; }
    editor.suppressed = false;
    editor.evaluateQuickMenu();
  });
  textarea.addEventListener('keydown', (e) => {
    if (editor.isComposing || e.isComposing || e.keyCode === 229 || textarea.disabled || textarea.readOnly) { return; }
    if (mdMenuState.editor === editor) {
      const unmodified = !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey;
      if (unmodified && e.key === 'ArrowDown') { e.preventDefault(); mdMenuState.active = (mdMenuState.active + 1) % mdMenuState.items.length; mdSyncMenuActiveRow(); return; }
      if (unmodified && e.key === 'ArrowUp') { e.preventDefault(); mdMenuState.active = (mdMenuState.active - 1 + mdMenuState.items.length) % mdMenuState.items.length; mdSyncMenuActiveRow(); return; }
      if (unmodified && (e.key === 'Enter' || e.key === 'Tab')) { e.preventDefault(); mdConfirmMenuActive(); return; }
      if (e.key === 'Escape') { e.preventDefault(); editor.suppressed = true; mdCloseQuickMenu(); return; }
    }
    if (e.key === 'Tab' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      const edit = mdComputeTabEdit(textarea.value || '', textarea.selectionStart, textarea.selectionEnd, e.shiftKey);
      if (edit) { applyMdTextEdit(editor, edit); }
      return;
    }
    if (e.key === 'Enter' && !e.altKey && textarea.selectionStart === textarea.selectionEnd) {
      if (e.shiftKey || e.ctrlKey || e.metaKey) {
        e.preventDefault();
        const edit = mdComputeNewlineBelowEdit(textarea.value || '', textarea.selectionStart);
        if (edit) { applyMdTextEdit(editor, edit); }
        return;
      }
      const edit = mdComputeEnterEdit(textarea.value || '', textarea.selectionStart);
      if (edit) { e.preventDefault(); applyMdTextEdit(editor, edit); }
      return;
    }
    if (e.key === 'Backspace' && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey && textarea.selectionStart === textarea.selectionEnd) {
      const edit = mdComputeBackspaceListEdit(textarea.value || '', textarea.selectionStart);
      if (edit) { e.preventDefault(); applyMdTextEdit(editor, edit); }
    }
  });
  textarea.addEventListener('paste', (e) => {
    if (editor.isComposing || textarea.disabled || textarea.readOnly || !e.clipboardData) { return; }
    const types = e.clipboardData.types ? Array.from(e.clipboardData.types) : [];
    if (!types.includes('text/plain')) { return; }
    const raw = e.clipboardData.getData('text/plain');
    if (raw === '') { return; }
    e.preventDefault();
    const edit = mdComputePasteEdit(textarea.value || '', textarea.selectionStart, textarea.selectionEnd, raw);
    if (edit) { applyMdTextEdit(editor, edit); }
  });

  if (typeof ResizeObserver === 'function') { new ResizeObserver(() => editor.syncLayout()).observe(textarea); }
  editor.render();
  editor.syncLayout();
  mdEditors.push(editor);
  return editor;
}

function initMarkdownEditors() {
  for (const target of MD_EDITOR_TARGETS) {
    const el = document.getElementById(target.id);
    if (el) { enhanceMarkdownEditor(el, target); }
  }
}

function syncVisibleMarkdownEditors() {
  mdCloseQuickMenu();
  for (const editor of mdEditors) {
    if (editor.textarea.clientWidth > 0) { editor.syncLayout(); }
  }
}

function refreshMarkdownMenuI18n() {
  if (mdMenuState.editor && mdMenuEl && !mdMenuEl.classList.contains('hidden')) {
    mdRenderMenuContent();
    mdPositionQuickMenu(mdMenuState.editor.textarea, mdMenuState.trigger.to);
  }
}

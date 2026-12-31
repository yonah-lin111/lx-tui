// ===== Home Dashboard Controller =====
// 只读聚合首页（Editorial 布局）：拉取 /api/home，驱动 Hero、4 格 KPI 遥测条、
// 52 周热力图、Focus Todos 与 Runtime & Settings 2×2 面板。
// 依赖 web.js（domEl、showToast）、usage.js（apiGet、usageFocusDateFromHome）、
// usage_charts.js（formatCompact、formatNumber、formatUsd、formatPercent、calcCacheHitRate）、
// todo.js（todoFocusFromHome）与 home_charts.js。

const homeState = {
  range: 'today',
  heatmapMetric: 'tokens',
  initialRendered: false,
  requestSeq: 0,
  data: null,
  statusKind: 'loading',
  updatedAt: null,
  lastError: '',
  langBound: false,
  syncPollTimer: null
};

function stopHomeSyncPoll() {
  if (homeState.syncPollTimer) {
    clearTimeout(homeState.syncPollTimer);
    homeState.syncPollTimer = null;
  }
}

const HOME_TODO_LIMIT = 6;

function homeIsActive() {
  const section = document.getElementById('view-home');
  return !!section && section.classList.contains('active');
}

function homeFormatDate(value) {
  const date = homeParseDateKey(value);
  if (!date) { return value || ''; }
  const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
  return date.toLocaleDateString(locale, {weekday: 'short', month: 'short', day: 'numeric'});
}

function homeFormatSandboxMode(mode) {
  if (mode === 'read-only') { return t('Read Only'); }
  if (mode === 'workspace-write') { return t('Workspace Write'); }
  if (mode === 'danger-full-access') { return t('Full Access'); }
  return mode || t('Unknown');
}

function homeSetStatus(stateName, text) {
  const dot = document.getElementById('home-status-dot');
  const label = document.getElementById('home-last-updated');
  const spinner = document.getElementById('home-status-spinner');
  const loading = stateName === 'loading';
  const syncing = stateName === 'syncing';
  const hasData = !!homeState.data;
  if (dot && !(loading && hasData)) {
    dot.className = 'home-status-dot ' + (syncing ? 'loading' : stateName);
  }
  if (spinner) { spinner.classList.toggle('on', loading || syncing); }
  if (loading && hasData) { return; }
  homeState.statusKind = stateName;
  if (label) { label.textContent = loading ? t('Loading…') : text; }
}

function homeRefreshStatusText() {
  const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
  if (homeState.statusKind === 'syncing') {
    homeSetStatus('syncing', t('Syncing external agents…'));
  } else if (homeState.statusKind === 'clean' && homeState.updatedAt) {
    homeSetStatus('clean', tf('Updated {time}', {
      time: homeState.updatedAt.toLocaleTimeString(locale, {hour12: false})
    }));
  } else if (homeState.statusKind === 'error') {
    homeSetStatus('error', t('Load failed'));
    if (homeState.lastError) {
      homeSetError(tf('Failed to load overview: {msg}', {msg: homeState.lastError}));
    }
  } else if (!homeState.data) {
    homeSetStatus('loading');
    homeSetText('home-hero-health-text', t('Loading…'));
  }
}

function homeSetError(message) {
  const el = document.getElementById('home-error');
  if (!el) { return; }
  el.textContent = message || '';
  el.classList.toggle('hidden', !message);
}

function homeRangeLabel(range) {
  if (range === 'today') { return t('Today'); }
  if (range === '30d') { return t('30d'); }
  return t('7d');
}

function homeRefreshStaticLabels() {
  const rangeLabel = homeRangeLabel(homeState.range || 'today');
  homeSetText('home-usage-spend-label', tf('Spend ({range})', {range: rangeLabel}));
  homeSetText('home-usage-tokens-label', tf('Tokens ({range})', {range: rangeLabel}));
  homeSetText('home-todo-completion-label', tf('Todo Completion ({range})', {range: rangeLabel}));
  const note = document.getElementById('home-heatmap-note');
  if (note) {
    note.textContent = t('Click any active day to inspect in Usage');
    note.classList.remove('error');
  }
}

function homeRenderSkeleton() {
  homeSetText('home-hero-health-text', t('Loading…'));
  homeRefreshStaticLabels();
  const heatmapWrap = document.getElementById('home-heatmap-wrap');
  if (heatmapWrap) {
    heatmapWrap.replaceChildren(domEl('div', 'skeleton home-skeleton-heatmap'));
  }
  const list = document.getElementById('home-todo-list');
  if (list) {
    const wrap = domEl('div', 'home-skeleton-todo');
    for (let i = 0; i < 3; i += 1) { wrap.appendChild(domEl('span', 'skeleton')); }
    const item = document.createElement('li');
    item.appendChild(wrap);
    list.replaceChildren(item);
  }
}

function homeFadeInInitial() {
  document.querySelectorAll('#view-home .home-card').forEach((card) => {
    card.classList.remove('data-enter');
    void card.offsetWidth;
    card.classList.add('data-enter');
  });
}

function homeOpenTodo(item) {
  if (typeof todoFocusFromHome === 'function') { todoFocusFromHome(item.text || ''); }
  if (location.hash !== '#/todo') { location.hash = '#/todo'; }
}

function homeOpenUsageDate(dateKey) {
  if (!dateKey) { return; }
  if (typeof usageFocusDateFromHome === 'function') { usageFocusDateFromHome(dateKey); }
  if (location.hash !== '#/usage') { location.hash = '#/usage'; }
}

function homeSetText(id, text) {
  const el = document.getElementById(id);
  if (el) { el.textContent = text; }
}

function homeRenderActivity(heatmap) {
  const meta = document.getElementById('home-heatmap-meta');
  const note = document.getElementById('home-heatmap-note');
  const ok = heatmap && !heatmap.error;

  if (!ok) {
    homeSetText('home-activity-days', '--');
    homeSetText('home-activity-streak', t('Activity unavailable'));
    if (meta) { meta.textContent = ''; }
    if (note) {
      note.textContent = (heatmap && heatmap.error) || t('Activity unavailable.');
      note.classList.add('error');
    }
  } else {
    homeSetText('home-activity-days', formatNumber(heatmap.activeDays || 0));
    homeSetText(
      'home-activity-streak',
      tf('{current}d streak · best {best}d', {
        current: Number(heatmap.currentStreak || 0),
        best: Number(heatmap.longestStreak || 0)
      })
    );
    if (meta) {
      const cost = heatmap.totalCostUsd != null ? ' · ' + formatUsd(heatmap.totalCostUsd, 2) : '';
      const metricText = homeState.heatmapMetric === 'requests'
        ? tf('{count} requests', {count: formatNumber(heatmap.totalRequests || 0)})
        : tf('{count} tokens', {count: formatCompact(heatmap.totalTokens || 0)});
      meta.textContent = tf('{metric}{cost} in 365d', {metric: metricText, cost: cost});
    }
    if (note) {
      note.textContent = t('Click any active day to inspect in Usage');
      note.classList.remove('error');
    }
  }

  homeRenderHeatmap(
    document.getElementById('home-heatmap-wrap'),
    heatmap,
    homeState.heatmapMetric,
    homeOpenUsageDate
  );
}

function homeRenderUsage(usage) {
  const rangeLabel = homeRangeLabel((usage && usage.range) || homeState.range || 'today');
  homeSetText('home-usage-spend-label', tf('Spend ({range})', {range: rangeLabel}));
  homeSetText('home-usage-tokens-label', tf('Tokens ({range})', {range: rangeLabel}));
  if (usage && usage.error) {
    homeSetText('home-usage-cost', '--');
    homeSetText('home-usage-tokens', '--');
    homeSetText('home-usage-requests', usage.error);
    const modelEl = document.getElementById('home-usage-model');
    if (modelEl) {
      modelEl.textContent = '--';
      modelEl.title = '';
    }
    return;
  }
  const summary = (usage && usage.summary) || {};
  const models = (usage && usage.topModels) || [];
  const hitRate = calcCacheHitRate(Number(summary.inputTokens || 0), Number(summary.cacheReadTokens || 0));
  const requests = tf('{count} req', {count: formatNumber(summary.requestCount || 0)})
    + (hitRate != null ? ' · ' + tf('{rate} cache', {rate: formatPercent(hitRate, 0)}) : '');

  homeSetText('home-usage-cost', summary.totalCostUsd != null ? formatUsd(summary.totalCostUsd, 2) : '--');
  homeSetText('home-usage-tokens', formatCompact(summary.totalTokens || 0));
  homeSetText('home-usage-requests', requests);

  const modelEl = document.getElementById('home-usage-model');
  if (modelEl) {
    const modelName = models.length ? (models[0].model || '--') : '--';
    modelEl.textContent = modelName;
    modelEl.title = modelName === '--' ? '' : modelName;
  }
}

function homeRenderTodoItem(item, today, range) {
  const row = domEl('button', 'home-todo-row');
  row.type = 'button';
  row.title = item.text || '';
  const priority = String(item.priority || 'P3');
  row.appendChild(domEl('span', 'home-todo-priority ' + priority.toLowerCase(), priority));
  row.appendChild(domEl('span', 'home-todo-text', item.text || ''));
  const overdue = !!item.date && item.date < today;
  const isToday = !item.date || item.date === today;
  let when;
  if (range === 'today') {
    when = overdue ? t('overdue') : t('today');
  } else {
    when = isToday ? t('today') : String(item.date).slice(5);
  }
  const overdueClass = range === 'today' && overdue ? ' overdue' : '';
  row.appendChild(domEl('span', 'home-todo-when' + overdueClass, when));
  row.addEventListener('click', () => homeOpenTodo(item));
  return row;
}

function homeRenderTodo(todo, fallbackDate) {
  const range = (todo && todo.range) || homeState.range || 'today';
  const rangeText = homeRangeLabel(range);
  homeSetText(
    'home-todo-completion-label',
    tf('Todo Completion ({range})', {range: rangeText})
  );
  const meta = document.getElementById('home-todo-meta');
  const list = document.getElementById('home-todo-list');
  const progress = document.getElementById('home-todo-progress');
  const today = (todo && todo.date) || fallbackDate || '';

  if (todo && todo.error) {
    homeSetText('home-todo-done', '--');
    homeSetText('home-todo-total', ' / --');
    homeSetText('home-todo-pct', '--');
    if (progress) { progress.style.width = '0%'; }
    if (meta) { meta.textContent = ''; }
    if (list) {
      const empty = domEl('li', 'home-todo-empty');
      empty.appendChild(domEl('span', 'home-card-note error', todo.error));
      list.replaceChildren(empty);
    }
    return;
  }

  const summary = (todo && todo.summary) || {};
  const total = Number(summary.total || 0);
  const done = Number(summary.done || 0);
  const rate = total > 0 ? Math.round((done / total) * 100) : 0;
  const overdue = Number(summary.overdue || 0);

  homeSetText('home-todo-done', formatNumber(done));
  homeSetText('home-todo-total', ' / ' + formatNumber(total));
  homeSetText('home-todo-pct', rate + '%');
  if (progress) { progress.style.width = rate + '%'; }
  if (meta) {
    if (range === 'today') {
      meta.textContent = tf('{today} today · {overdue} overdue', {
        today: Number(summary.todayOpen || 0),
        overdue: overdue
      });
    } else {
      const openCount = Number(summary.open || 0) + Number(summary.inProgress || 0);
      meta.textContent = tf('{open} open in {range}', {
        open: openCount,
        range: rangeText
      });
    }
  }

  if (list) {
    list.replaceChildren();
    const items = (todo && Array.isArray(todo.items) ? todo.items : []).slice(0, HOME_TODO_LIMIT);
    if (!items.length) {
      const empty = domEl('li', 'home-todo-empty');
      empty.appendChild(domEl('span', 'home-card-note', t('All clear — no open todos')));
      empty.appendChild(domEl('span', 'home-todo-empty-hint home-mono', t('Add tasks in the TUI Todo panel')));
      list.appendChild(empty);
    } else {
      for (const item of items) {
        const li = document.createElement('li');
        li.appendChild(homeRenderTodoItem(item, today, range));
        list.appendChild(li);
      }
    }
  }
}

function homeHealthTone(settings) {
  const mcp = (settings && settings.mcp) || {};
  const errors = (settings && Array.isArray(settings.errors)) ? settings.errors.length : 0;
  const sandbox = (settings && settings.sandbox) || {};
  if (Number(mcp.failed || 0) > 0 || errors > 0 || sandbox.warning) { return 'error'; }
  if (Number(mcp.needsLogin || 0) > 0 || Number(mcp.starting || 0) > 0) { return 'warn'; }
  return 'ok';
}

function homeRenderSettings(settings) {
  const s = settings || {};
  const mcp = s.mcp || {};
  const providers = s.providers || {};
  const sandbox = s.sandbox || {};
  const skills = s.skills || {};
  const tone = homeHealthTone(s);

  const heroPill = document.getElementById('home-hero-health');
  if (heroPill) {
    heroPill.className = 'home-pill-status' + (tone === 'ok' ? '' : ' ' + tone);
  }
  homeSetText(
    'home-hero-health-text',
    tone === 'ok' ? t('Operational') : (tone === 'warn' ? t('Degraded') : t('Attention'))
  );

  const badge = document.getElementById('home-settings-health');
  if (badge) {
    badge.className = 'home-health-badge' + (tone === 'ok' ? '' : ' ' + tone);
    badge.textContent = tone === 'ok' ? t('Healthy') : (tone === 'warn' ? t('Warning') : t('Attention'));
  }

  const model = s.defaultModel || null;
  const modelEl = document.getElementById('home-settings-model');
  if (modelEl) {
    modelEl.textContent = model ? model.model : t('Not configured');
    modelEl.title = model ? model.model : '';
  }

  homeSetText(
    'home-settings-providers',
    tf('{enabled} / {total} · {models} models', {
      enabled: Number(providers.enabled || 0),
      total: Number(providers.total || 0),
      models: Number(providers.totalModels || 0)
    })
  );

  const dot = document.getElementById('home-settings-mcp-dot');
  const mcpText = document.getElementById('home-settings-mcp-text');
  if (dot) {
    const hasFailed = Number(mcp.failed || 0) > 0;
    const needsLogin = Number(mcp.needsLogin || 0) > 0;
    const hasStarting = Number(mcp.starting || 0) > 0;
    let mcpTone = 'ready';
    if (hasFailed) { mcpTone = 'failed'; }
    else if (needsLogin) { mcpTone = 'needs-login'; }
    else if (hasStarting) { mcpTone = 'starting'; }
    else if (Number(mcp.total || 0) === 0) { mcpTone = ''; }
    dot.className = 'home-kv-dot' + (mcpTone ? ' ' + mcpTone : '');
  }
  if (mcpText) {
    const total = Number(mcp.total || 0);
    if (total === 0) {
      mcpText.textContent = t('Not configured');
    } else {
      const parts = [tf('{count} ready', {count: Number(mcp.ready || 0)})];
      if (Number(mcp.failed || 0) > 0) { parts.push(tf('{count} failed', {count: Number(mcp.failed)})); }
      else if (Number(mcp.needsLogin || 0) > 0) { parts.push(tf('{count} login', {count: Number(mcp.needsLogin)})); }
      else if (Number(mcp.starting || 0) > 0) { parts.push(tf('{count} starting', {count: Number(mcp.starting)})); }
      mcpText.textContent = parts.join(' · ');
    }
  }

  let sandboxText = homeFormatSandboxMode(sandbox.mode);
  if (Number(skills.enabled || 0) > 0) { sandboxText += ' · ' + tf('{count} skills', {count: Number(skills.enabled)}); }
  if (sandbox.warning) { sandboxText += ' · ' + t('config warning'); }
  homeSetText('home-settings-sandbox', sandboxText);
}

function homeRenderDashboard(data) {
  const payload = data || {};
  homeSetText('home-today-date', homeFormatDate(payload.date));
  homeRenderActivity(payload.heatmap || null);
  homeRenderUsage(payload.usage || null);
  homeRenderTodo(payload.todo || null, payload.date || '');
  homeRenderSettings(payload.settings || null);
}

function homeRenderLoadError() {
  homeRefreshStaticLabels();
  const heroPill = document.getElementById('home-hero-health');
  if (heroPill) { heroPill.className = 'home-pill-status error'; }
  homeSetText('home-hero-health-text', t('Unavailable'));
  const badge = document.getElementById('home-settings-health');
  if (badge) {
    badge.className = 'home-health-badge error';
    badge.textContent = t('Unavailable');
  }
  const heatmapWrap = document.getElementById('home-heatmap-wrap');
  if (heatmapWrap) {
    heatmapWrap.replaceChildren(domEl('div', 'home-card-note error', t('Failed to load activity.')));
  }
  const list = document.getElementById('home-todo-list');
  if (list) {
    const empty = domEl('li', 'home-todo-empty');
    empty.appendChild(domEl('span', 'home-card-note error', t('Failed to load todos.')));
    list.replaceChildren(empty);
  }
  homeSetText('home-activity-days', '--');
  homeSetText('home-todo-done', '--');
  homeSetText('home-todo-pct', '--');
  homeSetText('home-usage-cost', '--');
  homeSetText('home-usage-tokens', '--');
}

async function loadHomeDashboard() {
  const reqId = ++homeState.requestSeq;
  homeSetStatus('loading');
  try {
    const data = await apiGet('/api/home', {range: homeState.range});
    if (reqId !== homeState.requestSeq) { return; }
    homeState.data = data || {};
    homeRenderDashboard(homeState.data);
    if (!homeState.initialRendered) {
      homeState.initialRendered = true;
      homeFadeInInitial();
    }
    homeState.lastError = '';
    homeSetError('');
    const now = new Date();
    homeState.updatedAt = now;
    const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
    stopHomeSyncPoll();
    if (homeState.data.syncing) {
      homeSetStatus('syncing', t('Syncing external agents…'));
      homeState.syncPollTimer = setTimeout(() => {
        homeState.syncPollTimer = null;
        if (homeIsActive()) { loadHomeDashboard(); }
      }, 2500);
    } else {
      homeSetStatus('clean', tf('Updated {time}', {time: now.toLocaleTimeString(locale, {hour12: false})}));
    }
  } catch (error) {
    if (reqId !== homeState.requestSeq) { return; }
    if (!homeState.data) { homeRenderLoadError(); }
    homeState.lastError = error.message;
    homeSetStatus('error', t('Load failed'));
    homeSetError(tf('Failed to load overview: {msg}', {msg: error.message}));
    if (homeIsActive()) { showToast(error.message, 'error'); }
  }
}

function homeToggleSegment(selector, activeBtn) {
  for (const other of document.querySelectorAll(selector)) {
    const active = other === activeBtn;
    other.classList.toggle('active', active);
    other.setAttribute('aria-pressed', active ? 'true' : 'false');
  }
}

function initHomeView() {
  const refreshBtn = document.getElementById('home-refresh');
  if (refreshBtn) {
    refreshBtn.addEventListener('click', () => loadHomeDashboard());
  }

  for (const btn of document.querySelectorAll('#view-home [data-home-metric]')) {
    btn.addEventListener('click', () => {
      const next = btn.dataset.homeMetric === 'requests' ? 'requests' : 'tokens';
      if (homeState.heatmapMetric === next) { return; }
      homeState.heatmapMetric = next;
      homeToggleSegment('#view-home [data-home-metric]', btn);
      if (homeState.data) { homeRenderActivity(homeState.data.heatmap || null); }
    });
  }

  for (const btn of document.querySelectorAll('#view-home [data-home-range]')) {
    btn.addEventListener('click', () => {
      const raw = btn.dataset.homeRange;
      const next = (raw === '7d' || raw === '30d') ? raw : 'today';
      if (homeState.range === next) { return; }
      homeState.range = next;
      homeToggleSegment('#view-home [data-home-range]', btn);
      homeRefreshStaticLabels();
      loadHomeDashboard();
    });
  }

  if (!homeState.langBound) {
    homeState.langBound = true;
    onWebLangChange(() => {
      if (homeState.data) {
        homeRenderDashboard(homeState.data);
      } else {
        homeRefreshStaticLabels();
        if (homeState.statusKind === 'error') {
          homeRenderLoadError();
        }
      }
      homeRefreshStatusText();
    });
  }

  homeRenderSkeleton();
  return loadHomeDashboard();
}

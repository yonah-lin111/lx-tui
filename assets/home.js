// ===== Home Dashboard Controller =====
// 只读聚合首页：拉取 /api/home，驱动 5 块 Bento（Brand / Activity / Usage / Todo / Settings）。
// 依赖 web.js（domEl、showToast）、usage.js（apiGet、usageFocusDateFromHome）、
// usage_charts.js（formatCompact、formatNumber、formatUsd、formatPercent、calcCacheHitRate）、
// todo.js（todoFocusFromHome）与 home_charts.js。

const homeState = {
  usageRange: '7d',
  heatmapMetric: 'tokens',
  initialRendered: false,
  requestSeq: 0,
  data: null
};

const HOME_TODO_LIMIT = 8;

function homeIsActive() {
  const section = document.getElementById('view-home');
  return !!section && section.classList.contains('active');
}

function homeFormatDate(value) {
  const date = homeParseDateKey(value);
  if (!date) { return value || ''; }
  return date.toLocaleDateString('en-US', {weekday: 'short', month: 'short', day: 'numeric'});
}

function homeFormatSandboxMode(mode) {
  if (mode === 'read-only') { return 'Read Only'; }
  if (mode === 'workspace-write') { return 'Workspace Write'; }
  if (mode === 'danger-full-access') { return 'Full Access'; }
  return mode || 'Unknown';
}

function homeSetStatus(stateName, text) {
  const dot = document.getElementById('home-status-dot');
  const label = document.getElementById('home-last-updated');
  const spinner = document.getElementById('home-status-spinner');
  const loading = stateName === 'loading';
  const hasData = !!homeState.data;
  if (dot && !(loading && hasData)) { dot.className = 'home-status-dot ' + stateName; }
  if (spinner) { spinner.classList.toggle('on', loading); }
  if (loading && hasData) { return; }
  if (label) { label.textContent = loading ? 'Loading…' : text; }
}

function homeSetError(message) {
  const el = document.getElementById('home-error');
  if (!el) { return; }
  el.textContent = message || '';
  el.classList.toggle('hidden', !message);
}

function homeRenderSkeleton() {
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
  document.querySelectorAll('#view-home .home-tile').forEach((tile) => {
    tile.classList.remove('data-enter');
    void tile.offsetWidth;
    tile.classList.add('data-enter');
  });
}

function homeOpenTodo(item) {
  if (location.hash !== '#/todo') { location.hash = '#/todo'; }
  if (typeof todoFocusFromHome === 'function') { todoFocusFromHome(item.text || ''); }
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
  if (meta) {
    meta.textContent = ok
      ? Number(heatmap.activeDays || 0) + ' active · ' + Number(heatmap.currentStreak || 0) + 'd streak'
      : '';
  }
  if (note) {
    if (!ok) {
      note.textContent = '';
    } else {
      const cost = heatmap.totalCostUsd != null ? ' · ' + formatUsd(heatmap.totalCostUsd, 2) : '';
      const metricText = homeState.heatmapMetric === 'requests'
        ? formatNumber(heatmap.totalRequests || 0) + ' requests'
        : formatCompact(heatmap.totalTokens || 0) + ' tokens';
      note.textContent = metricText + cost + ' in 365d';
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
  if (usage && usage.error) {
    homeSetText('home-usage-cost', '--');
    homeSetText('home-usage-tokens', '--');
    homeSetText('home-usage-requests', usage.error);
    homeSetText('home-usage-model', '--');
    return;
  }
  const summary = (usage && usage.summary) || {};
  const models = (usage && usage.topModels) || [];
  const hitRate = calcCacheHitRate(Number(summary.inputTokens || 0), Number(summary.cacheReadTokens || 0));
  const requests = formatNumber(summary.requestCount || 0)
    + (hitRate != null ? ' · ' + formatPercent(hitRate, 0) + ' cache' : '');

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

function homeRenderTodoItem(item, today) {
  const row = domEl('button', 'home-todo-row');
  row.type = 'button';
  row.title = item.text || '';
  const priority = String(item.priority || 'P3');
  row.appendChild(domEl('span', 'home-todo-priority ' + priority.toLowerCase(), priority));
  row.appendChild(domEl('span', 'home-todo-text', item.text || ''));
  const overdue = !!item.date && item.date < today;
  const when = overdue ? 'overdue' : 'today';
  row.appendChild(domEl('span', 'home-todo-when' + (overdue ? ' overdue' : ''), when));
  row.addEventListener('click', () => homeOpenTodo(item));
  return row;
}

function homeRenderTodo(todo, fallbackDate) {
  const meta = document.getElementById('home-todo-meta');
  const list = document.getElementById('home-todo-list');
  const foot = document.getElementById('home-todo-foot');
  const today = (todo && todo.date) || fallbackDate || '';

  if (todo && todo.error) {
    if (meta) { meta.textContent = ''; }
    if (list) { list.replaceChildren(); }
    if (foot) {
      foot.textContent = todo.error;
      foot.classList.add('error');
    }
    return;
  }

  const summary = (todo && todo.summary) || {};
  const overdue = Number(summary.overdue || 0);
  if (meta) {
    meta.textContent = Number(summary.todayOpen || 0) + ' today · ' + overdue + ' overdue';
  }

  if (list) {
    list.replaceChildren();
    const items = (todo && Array.isArray(todo.items) ? todo.items : []).slice(0, HOME_TODO_LIMIT);
    if (!items.length) {
      const empty = domEl('li', 'home-todo-empty');
      empty.appendChild(domEl('span', 'home-tile-note', 'No open todos.'));
      list.appendChild(empty);
    } else {
      for (const item of items) {
        const li = document.createElement('li');
        li.appendChild(homeRenderTodoItem(item, today));
        list.appendChild(li);
      }
    }
  }

  if (foot) {
    foot.classList.remove('error');
    const total = Number(summary.total || 0);
    const done = Number(summary.done || 0);
    const rate = total > 0 ? Math.round((done / total) * 100) : 0;
    foot.textContent = '7d completion · ' + done + ' / ' + total + ' (' + rate + '%)';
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

  const badge = document.getElementById('home-settings-health');
  if (badge) {
    const tone = homeHealthTone(s);
    badge.className = 'home-health-badge' + (tone === 'ok' ? '' : ' ' + tone);
    badge.textContent = tone === 'ok' ? 'Healthy' : (tone === 'warn' ? 'Warning' : 'Attention');
  }

  const model = s.defaultModel || null;
  const modelEl = document.getElementById('home-settings-model');
  if (modelEl) {
    modelEl.textContent = model ? model.model : 'Not configured';
    modelEl.title = model ? model.model : '';
  }

  homeSetText(
    'home-settings-providers',
    Number(providers.enabled || 0) + ' / ' + Number(providers.total || 0)
      + ' · ' + Number(providers.totalModels || 0) + ' models'
  );

  const dot = document.getElementById('home-settings-mcp-dot');
  const mcpText = document.getElementById('home-settings-mcp-text');
  if (dot) {
    const hasFailed = Number(mcp.failed || 0) > 0;
    const needsLogin = Number(mcp.needsLogin || 0) > 0;
    const hasStarting = Number(mcp.starting || 0) > 0;
    let tone = 'ready';
    if (hasFailed) { tone = 'failed'; }
    else if (needsLogin) { tone = 'needs-login'; }
    else if (hasStarting) { tone = 'starting'; }
    else if (Number(mcp.total || 0) === 0) { tone = ''; }
    dot.className = 'home-kv-dot' + (tone ? ' ' + tone : '');
  }
  if (mcpText) {
    const total = Number(mcp.total || 0);
    if (total === 0) {
      mcpText.textContent = 'Not configured';
    } else {
      const parts = [Number(mcp.ready || 0) + ' ready'];
      if (Number(mcp.failed || 0) > 0) { parts.push(Number(mcp.failed) + ' failed'); }
      else if (Number(mcp.needsLogin || 0) > 0) { parts.push(Number(mcp.needsLogin) + ' login'); }
      mcpText.textContent = parts.join(' · ');
    }
  }

  let sandboxText = homeFormatSandboxMode(sandbox.mode);
  if (Number(skills.enabled || 0) > 0) { sandboxText += ' · ' + Number(skills.enabled) + ' skills'; }
  if (sandbox.warning) { sandboxText += ' · config warning'; }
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

async function loadHomeDashboard() {
  const reqId = ++homeState.requestSeq;
  homeSetStatus('loading');
  try {
    const data = await apiGet('/api/home', {usageRange: homeState.usageRange});
    if (reqId !== homeState.requestSeq) { return; }
    homeState.data = data || {};
    homeRenderDashboard(homeState.data);
    if (!homeState.initialRendered) {
      homeState.initialRendered = true;
      homeFadeInInitial();
    }
    homeSetError('');
    const nowText = new Date().toLocaleTimeString('en-US', {hour12: false});
    homeSetStatus('clean', 'Updated ' + nowText);
  } catch (error) {
    if (reqId !== homeState.requestSeq) { return; }
    homeSetStatus('error', 'Load failed');
    homeSetError('Failed to load overview: ' + error.message);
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

  for (const btn of document.querySelectorAll('#view-home [data-home-usage-range]')) {
    btn.addEventListener('click', () => {
      const next = btn.dataset.homeUsageRange === '30d' ? '30d' : '7d';
      if (homeState.usageRange === next) { return; }
      homeState.usageRange = next;
      homeToggleSegment('#view-home [data-home-usage-range]', btn);
      loadHomeDashboard();
    });
  }

  homeRenderSkeleton();
  return loadHomeDashboard();
}

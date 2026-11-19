// ===== Home Dashboard Controller =====
// 只读聚合首页：拉取 /api/home，驱动 52 周热力图、Usage、Todo 与 Settings 四个核心板块。
// 依赖 web.js（domEl、showToast）、usage.js（apiGet、usageFocusDateFromHome）、
// usage_charts.js（格式化与趋势图）、todo.js（todoFocusFromHome）与 home_charts.js。

const homeState = {
  usageRange: '7d',
  heatmapMetric: 'tokens',
  loading: false,
  loaded: false,
  initialRendered: false,
  requestSeq: 0,
  data: null
};

function homeFormatDate(value) {
  if (!value || value.length !== 10) { return value || ''; }
  const parts = value.split('-').map((part) => Number.parseInt(part, 10));
  const date = new Date(parts[0], parts[1] - 1, parts[2]);
  if (Number.isNaN(date.getTime())) { return value; }
  return date.toLocaleDateString('en-US', {weekday: 'short', month: 'short', day: 'numeric', year: 'numeric'});
}

function homeFormatSandboxMode(mode) {
  if (mode === 'read-only') { return 'Read Only'; }
  if (mode === 'workspace-write') { return 'Workspace Write'; }
  if (mode === 'danger-full-access') { return 'Full Access'; }
  return mode || 'Unknown';
}

function homeIsActive() {
  const section = document.getElementById('view-home');
  return !!section && section.classList.contains('active');
}

function homeSetStatus(stateName, text) {
  const dot = document.getElementById('home-status-dot');
  const label = document.getElementById('home-last-updated');
  const spinner = document.getElementById('home-status-spinner');
  const loading = stateName === 'loading';
  const hasData = !!homeState.data;
  if (dot && !(loading && hasData)) { dot.className = 'status-dot ' + stateName; }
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

function homeMakeKpi(label, value, sub, tone, meterPct) {
  const card = domEl('div', 'home-kpi' + (tone ? ' ' + tone : ''));
  card.appendChild(domEl('span', 'home-kpi-label', label));
  const valEl = domEl('span', 'home-kpi-value', value);
  valEl.title = value;
  card.appendChild(valEl);
  if (typeof meterPct === 'number' && Number.isFinite(meterPct)) {
    const track = domEl('div', 'home-meter-track');
    const fill = domEl('div', 'home-meter-fill');
    fill.style.width = Math.max(0, Math.min(100, meterPct)).toFixed(1) + '%';
    track.appendChild(fill);
    card.appendChild(track);
  }
  if (sub) {
    const subEl = domEl('span', 'home-kpi-sub', sub);
    subEl.title = sub;
    card.appendChild(subEl);
  }
  return card;
}

function homeRenderSkeleton() {
  const heatmapWrap = document.getElementById('home-heatmap-wrap');
  if (heatmapWrap) {
    heatmapWrap.replaceChildren(domEl('div', 'skeleton home-skeleton-heatmap'));
  }
  for (const id of ['home-usage-kpis', 'home-todo-kpis', 'home-settings-kpis']) {
    const host = document.getElementById(id);
    if (!host) { continue; }
    host.replaceChildren();
    for (let i = 0; i < 4; i += 1) {
      const card = domEl('div', 'home-kpi home-skeleton-kpi');
      card.appendChild(domEl('span', 'skeleton skeleton-line title'));
      card.appendChild(domEl('span', 'skeleton skeleton-line value'));
      card.appendChild(domEl('span', 'skeleton skeleton-line sub'));
      host.appendChild(card);
    }
  }
  const trend = document.getElementById('home-usage-trend');
  if (trend) { trend.replaceChildren(domEl('div', 'skeleton home-skeleton-chart')); }
  const models = document.getElementById('home-usage-models');
  if (models) {
    const wrap = domEl('div', 'home-skeleton-bars');
    for (let i = 0; i < 4; i += 1) { wrap.appendChild(domEl('span', 'skeleton')); }
    models.replaceChildren(wrap);
  }
}

function homeFadeInInitial() {
  for (const id of ['home-heatmap-wrap', 'home-usage-kpis', 'home-todo-kpis', 'home-settings-kpis']) {
    const el = document.getElementById(id);
    if (!el) { continue; }
    el.classList.remove('data-enter');
    void el.offsetWidth;
    el.classList.add('data-enter');
  }
}

function homeOpenTodo(item) {
  if (location.hash !== '#/todo') { location.hash = '#/todo'; }
  if (typeof todoFocusFromHome === 'function') { todoFocusFromHome(item.text || ''); }
}

function homeOpenUsageDate(dateKey) {
  if (!dateKey) { return; }
  if (typeof usageFocusDateFromHome === 'function') {
    usageFocusDateFromHome(dateKey);
  }
  if (location.hash !== '#/usage') { location.hash = '#/usage'; }
}

function homeRenderHeatmapSection(heatmap) {
  const metaHost = document.getElementById('home-heatmap-meta');
  const noteEl = document.getElementById('home-heatmap-note');
  if (metaHost) {
    metaHost.replaceChildren();
    if (heatmap && !heatmap.error) {
      const items = [
        [String(heatmap.activeDays || 0), 'active days'],
        [String(heatmap.currentStreak || 0) + 'd', 'streak'],
        [String(heatmap.longestStreak || 0) + 'd', 'best']
      ];
      for (const [val, label] of items) {
        const span = domEl('span');
        span.appendChild(domEl('strong', '', val));
        span.appendChild(document.createTextNode(' ' + label));
        metaHost.appendChild(span);
      }
    }
  }
  if (noteEl) {
    if (heatmap && !heatmap.error) {
      const metricLabel = homeState.heatmapMetric === 'requests'
        ? formatNumber(heatmap.totalRequests || 0) + ' requests'
        : formatCompact(heatmap.totalTokens || 0) + ' tokens';
      const costPart = heatmap.totalCostUsd != null ? ' · ' + formatUsd(heatmap.totalCostUsd, 2) : '';
      noteEl.textContent = '365d total: ' + metricLabel + costPart;
    } else {
      noteEl.textContent = '';
    }
  }
  homeRenderHeatmap(
    document.getElementById('home-heatmap-wrap'),
    heatmap,
    homeState.heatmapMetric,
    homeOpenUsageDate
  );
}

function homeRenderUsageSection(usage) {
  const kpiHost = document.getElementById('home-usage-kpis');
  const trendHost = document.getElementById('home-usage-trend');
  const modelsHost = document.getElementById('home-usage-models');
  const modelsNote = document.getElementById('home-usage-models-note');
  const subtitle = document.getElementById('home-usage-subtitle');
  if (subtitle) {
    subtitle.textContent = 'Last ' + ((usage && usage.days) || (homeState.usageRange === '30d' ? 30 : 7)) + ' days · tokens, spend, and top models';
  }
  if (usage && usage.error) {
    if (kpiHost) { kpiHost.replaceChildren(); }
    if (trendHost) { trendHost.replaceChildren(domEl('div', 'home-section-err', usage.error)); }
    if (modelsHost) { modelsHost.replaceChildren(); }
    return;
  }

  const s = (usage && usage.summary) || {};
  const hitRate = calcCacheHitRate(Number(s.inputTokens || 0), Number(s.cacheReadTokens || 0));
  const successPart = s.successRate != null ? formatPercent(s.successRate, 0) + ' ok' : 'No requests';
  const durationPart = s.avgDurationMs != null ? ' · ' + formatDuration(s.avgDurationMs) : '';

  if (kpiHost) {
    kpiHost.replaceChildren(
      homeMakeKpi(
        'Total Tokens',
        formatCompact(s.totalTokens || 0),
        'In ' + formatCompact(s.inputTokens || 0) + ' · Out ' + formatCompact(s.outputTokens || 0)
      ),
      homeMakeKpi(
        'Total Cost',
        s.totalCostUsd != null ? formatUsd(s.totalCostUsd, 2) : '--',
        formatNumber(s.pricedRequestCount || 0) + '/' + formatNumber(s.requestCount || 0) + ' priced'
      ),
      homeMakeKpi(
        'Requests',
        formatNumber(s.requestCount || 0),
        successPart + durationPart
      ),
      homeMakeKpi(
        'Cache Hit',
        hitRate != null ? formatPercent(hitRate, 1) : '--',
        formatCompact(s.cacheReadTokens || 0) + ' read',
        '',
        hitRate != null ? hitRate : 0
      )
    );
  }

  homeRenderUsageTrend(
    trendHost,
    usage && usage.daily,
    usage && usage.startDate,
    usage && usage.endDate
  );
  homeRenderTopModels(modelsHost, usage && usage.topModels, modelsNote);
}

function homeRenderTodoItem(item, today) {
  const row = domEl('button', 'home-todo-row');
  row.type = 'button';
  row.title = item.text || '';
  const priority = String(item.priority || 'P3');
  row.appendChild(domEl('span', 'home-todo-priority ' + priority.toLowerCase(), priority));
  row.appendChild(domEl('span', 'home-todo-text', item.text || ''));
  const overdue = !!item.date && item.date < today;
  const meta = [];
  if (overdue) {
    const sameYear = item.date.slice(0, 4) === today.slice(0, 4);
    meta.push(sameYear ? item.date.slice(5) : item.date, 'overdue');
  } else if (item.status === 'in_progress') {
    meta.push('today', 'in progress');
  } else {
    meta.push('today');
  }
  row.appendChild(domEl('span', 'home-todo-meta' + (overdue ? ' overdue' : ''), meta.join(' · ')));
  row.addEventListener('click', () => homeOpenTodo(item));
  return row;
}

function homeRenderTodoSection(todo, fallbackDate) {
  const kpiHost = document.getElementById('home-todo-kpis');
  const list = document.getElementById('home-todo-list');
  const note = document.getElementById('home-todo-note');
  const today = (todo && todo.date) || fallbackDate || '';

  if (todo && todo.error) {
    if (kpiHost) { kpiHost.replaceChildren(); }
    if (list) { list.replaceChildren(); }
    if (note) {
      note.textContent = todo.error;
      note.classList.add('error');
      note.classList.remove('hidden');
    }
    return;
  }

  const s = (todo && todo.summary) || {};
  const overdue = Number(s.overdue || 0);
  const total7d = Number(s.total || 0);
  const done7d = Number(s.done || 0);
  const rate = total7d > 0 ? Math.round((done7d / total7d) * 100) : 0;

  if (kpiHost) {
    kpiHost.replaceChildren(
      homeMakeKpi('Today Open', String(Number(s.todayOpen || 0)), 'Due today'),
      homeMakeKpi('In Progress', String(Number(s.inProgress || 0)), 'Active now'),
      homeMakeKpi('Overdue', String(overdue), overdue > 0 ? 'Needs attention' : 'All clear', overdue > 0 ? 'alert' : ''),
      homeMakeKpi('Completion', rate + '%', done7d + '/' + total7d + ' (7d)')
    );
  }

  homeRenderTodoDonut(
    document.getElementById('home-todo-donut'),
    document.getElementById('home-todo-donut-legend'),
    s
  );
  homeRenderTodoPriority(document.getElementById('home-todo-priority'), todo && todo.priority);

  if (list) {
    list.replaceChildren();
    const items = todo && Array.isArray(todo.items) ? todo.items : [];
    for (const item of items) {
      const li = document.createElement('li');
      li.appendChild(homeRenderTodoItem(item, today));
      list.appendChild(li);
    }
    if (note) {
      note.classList.remove('error');
      note.textContent = items.length ? '' : 'No open todos.';
      note.classList.toggle('hidden', items.length > 0);
    }
  }
}

function homeRenderSettingsSection(settings) {
  const kpiHost = document.getElementById('home-settings-kpis');
  const s = settings || {};
  const dm = s.defaultModel || null;
  const prov = s.providers || {};
  const sandbox = s.sandbox || {};
  const skills = s.skills || {};
  const subagents = s.subagents || {};
  const commands = s.commands || {};

  if (kpiHost) {
    const modelVal = dm ? dm.model : 'Not configured';
    const modelSub = dm
      ? (dm.providerName || dm.provider) + (dm.variant ? ' · ' + dm.variant : '')
      : 'Configure in Settings → Model';
    const sandboxWarn = !!sandbox.warning || Number(sandbox.rulesErrors || 0) > 0;
    const sandboxSub = (sandbox.networkAccess ? 'Network On' : 'Network Off')
      + ' · ' + Number(sandbox.rulesLoaded || 0) + '/' + Number(sandbox.rulesTotal || 0) + ' rules';

    kpiHost.replaceChildren(
      homeMakeKpi('Default Model', modelVal, modelSub, dm ? '' : 'warn'),
      homeMakeKpi(
        'Providers',
        Number(prov.enabled || 0) + ' / ' + Number(prov.total || 0),
        Number(prov.totalModels || 0) + ' models · ' + Number(prov.connectedPresets || 0) + ' presets'
      ),
      homeMakeKpi(
        'Sandbox',
        homeFormatSandboxMode(sandbox.mode),
        sandboxSub,
        sandboxWarn ? 'warn' : ''
      ),
      homeMakeKpi(
        'Capabilities',
        Number(skills.enabled || 0) + ' skills · ' + Number(subagents.totalRoles || 0) + ' roles',
        'Delegation: ' + (subagents.delegationMode || 'auto') + ' · ' + Number(commands.total || 0) + ' cmds'
      )
    );
  }

  homeRenderSettingsVisuals(
    document.getElementById('home-settings-mcp'),
    document.getElementById('home-mcp-summary-meta'),
    document.getElementById('home-settings-ratios'),
    s
  );
}

function homeRenderDashboard(data) {
  const payload = data || {};
  const dateEl = document.getElementById('home-today-date');
  if (dateEl) { dateEl.textContent = homeFormatDate(payload.date || ''); }
  homeRenderHeatmapSection(payload.heatmap || null);
  homeRenderUsageSection(payload.usage || null);
  homeRenderTodoSection(payload.todo || null, payload.date || '');
  homeRenderSettingsSection(payload.settings || null);
}

async function loadHomeDashboard() {
  const reqId = ++homeState.requestSeq;
  homeState.loading = true;
  homeSetStatus('loading');
  try {
    const data = await apiGet('/api/home', {usageRange: homeState.usageRange});
    if (reqId !== homeState.requestSeq) { return; }
    homeState.data = data || {};
    homeState.loaded = true;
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
  } finally {
    if (reqId === homeState.requestSeq) {
      homeState.loading = false;
    }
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
      for (const other of document.querySelectorAll('#view-home [data-home-metric]')) {
        const active = other === btn;
        other.classList.toggle('active', active);
        other.setAttribute('aria-pressed', active ? 'true' : 'false');
      }
      if (homeState.data) {
        homeRenderHeatmapSection(homeState.data.heatmap || null);
      }
    });
  }

  for (const btn of document.querySelectorAll('#view-home [data-home-usage-range]')) {
    btn.addEventListener('click', () => {
      const next = btn.dataset.homeUsageRange === '30d' ? '30d' : '7d';
      if (homeState.usageRange === next) { return; }
      homeState.usageRange = next;
      for (const other of document.querySelectorAll('#view-home [data-home-usage-range]')) {
        const active = other === btn;
        other.classList.toggle('active', active);
        other.setAttribute('aria-pressed', active ? 'true' : 'false');
      }
      loadHomeDashboard();
    });
  }

  homeRenderSkeleton();
  return loadHomeDashboard();
}

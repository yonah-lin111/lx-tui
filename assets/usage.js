// ===== Usage Dashboard Controller =====
// 状态管理、筛选器、API 拉取、8 张汇总卡、3 个数据表格与分页控制。

const usageState = {
  rangePreset: 'today',
  customStart: '',
  customEnd: '',
  agent: '',
  provider: '',
  model: '',
  workspaceId: '',
  sessionId: '',
  activeTab: 'logs',
  page: 1,
  pageSize: 50,
  autoRefreshMs: 0,
  autoRefreshTimer: null,
  syncPollTimer: null,
  loading: false,
  requestSeq: 0,
  overview: null,
  logPage: null,
  initialRendered: false,
  statusKind: 'loading',
  updatedAt: null,
  lastError: '',
  bannerError: '',
  langBound: false
};

const selects = {};

// ===== API 与时间范围解析 =====

function apiGet(path, params) {
  const search = new URLSearchParams();
  if (token) { search.set('token', token); }
  if (params && typeof params === 'object') {
    for (const [k, v] of Object.entries(params)) {
      if (v !== undefined && v !== null && v !== '') {
        search.set(k, String(v));
      }
    }
  }
  const url = path + '?' + search.toString();
  return fetch(url, {headers: {'Accept': 'application/json'}}).then(async (response) => {
    const text = await response.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch (_err) { data = null; }
    if (!response.ok) {
      const msg = data && data.error ? data.error : ('HTTP ' + response.status);
      throw new Error(msg);
    }
    return data;
  });
}

function resolveTimeRange(preset, customStart, customEnd) {
  const now = Date.now();
  const startOfToday = new Date(now);
  startOfToday.setHours(0, 0, 0, 0);
  const endOfToday = new Date(now);
  endOfToday.setHours(23, 59, 59, 999);

  if (preset === 'all') {
    return {startTime: undefined, endTime: undefined, granularity: 'day'};
  }
  if (preset === 'today') {
    return {startTime: startOfToday.getTime(), endTime: now, granularity: 'hour'};
  }
  if (preset === '7d' || preset === '30d') {
    const days = preset === '7d' ? 7 : 30;
    const start = new Date(startOfToday);
    start.setDate(start.getDate() - (days - 1));
    return {startTime: start.getTime(), endTime: now, granularity: 'day'};
  }
  if (preset === 'custom') {
    let sKey = customStart || toLocalDateKey(now);
    let eKey = customEnd || sKey;
    if (sKey > eKey) {
      const tmp = sKey;
      sKey = eKey;
      eKey = tmp;
    }
    const sParts = sKey.split('-').map((p) => Number.parseInt(p, 10));
    const eParts = eKey.split('-').map((p) => Number.parseInt(p, 10));
    const startMs = new Date(sParts[0], sParts[1] - 1, sParts[2], 0, 0, 0, 0).getTime();
    const endMs = new Date(eParts[0], eParts[1] - 1, eParts[2], 23, 59, 59, 999).getTime();
    return {
      startTime: Number.isFinite(startMs) ? startMs : startOfToday.getTime(),
      endTime: Number.isFinite(endMs) ? Math.min(endMs, now) : now,
      granularity: sKey === eKey ? 'hour' : 'day'
    };
  }
  return {startTime: undefined, endTime: undefined, granularity: 'day'};
}

function formatAgentLabel(agent) {
  switch (String(agent || 'lx')) {
    case 'lx': return 'lx';
    case 'claude_code': return 'Claude Code';
    case 'codex': return 'Codex';
    case 'opencode': return 'OpenCode';
    case 'antigravity': return 'Antigravity';
    default: return String(agent || '--');
  }
}

function buildFilterParams(range, forceSync) {
  return {
    startTime: range.startTime,
    endTime: range.endTime,
    granularity: range.granularity,
    agent: usageState.agent || undefined,
    provider: usageState.provider || undefined,
    model: usageState.model || undefined,
    workspaceId: usageState.workspaceId || undefined,
    sessionId: usageState.sessionId || undefined,
    sync: forceSync ? '1' : undefined
  };
}

// ===== 数据拉取与级联筛选 =====

function stopUsageSyncPoll() {
  if (usageState.syncPollTimer) {
    clearTimeout(usageState.syncPollTimer);
    usageState.syncPollTimer = null;
  }
}

function setStatusIndicator(stateName, text) {
  const dot = document.getElementById('usage-status-dot');
  const label = document.getElementById('last-updated');
  const spinner = document.getElementById('usage-status-spinner');
  const loading = stateName === 'loading';
  const syncing = stateName === 'syncing';
  const hasData = !!usageState.overview;
  // 已有数据时刷新只转 spinner：不改写“Updated HH:MM:SS”，否则快速请求会闪文案；
  // 后台同步外部 Agent（syncing）允许展示明确同步文案。
  if (dot && !(loading && hasData)) {
    dot.className = 'status-dot ' + (syncing ? 'loading' : stateName);
  }
  if (spinner) { spinner.classList.toggle('on', loading || syncing); }
  if (loading && hasData) { return; }
  usageState.statusKind = stateName;
  if (label) { label.textContent = loading ? t('Loading…') : text; }
}

function usageRefreshStatusText() {
  const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
  if (usageState.statusKind === 'syncing') {
    setStatusIndicator('syncing', t('Syncing external agents…'));
  } else if (usageState.statusKind === 'clean' && usageState.updatedAt) {
    setStatusIndicator('clean', tf('Updated {time}', {
      time: usageState.updatedAt.toLocaleTimeString(locale, {hour12: false})
    }));
  } else if (usageState.statusKind === 'error') {
    setStatusIndicator('error', t('Load failed'));
    if (usageState.bannerError) {
      setErrorBanner(tf('Failed to load usage analytics: {msg}', {msg: usageState.bannerError}));
    }
  } else if (!usageState.overview) {
    setStatusIndicator('loading');
  }
}

function usageRefreshLoadingPlaceholders() {
  const trendSub = document.getElementById('chart-trend-subtitle');
  const modelsSub = document.getElementById('chart-models-subtitle');
  const providersSub = document.getElementById('chart-providers-subtitle');
  const logsBtn = document.getElementById('tab-btn-logs');
  const modelsBtn = document.getElementById('tab-btn-models');
  const providersBtn = document.getElementById('tab-btn-providers');
  const agentsBtn = document.getElementById('tab-btn-agents');
  const pageInfo = document.getElementById('pagination-info');
  if (trendSub) { trendSub.textContent = t('Stacked token volume and USD cost over time'); }
  if (modelsSub) { modelsSub.textContent = t('Top 8 by cost'); }
  if (providersSub) { providersSub.textContent = t('Top 8 by cost (USD)'); }
  if (logsBtn) { logsBtn.textContent = tf('Request Logs ({count})', {count: 0}); }
  if (modelsBtn) { modelsBtn.textContent = tf('Model Stats ({count})', {count: 0}); }
  if (providersBtn) { providersBtn.textContent = tf('Provider Stats ({count})', {count: 0}); }
  if (agentsBtn) { agentsBtn.textContent = tf('Agent Stats ({count})', {count: 0}); }
  if (pageInfo) { pageInfo.textContent = tf('Page {page} of {total} · {count} requests', {page: 1, total: 1, count: 0}); }
}

function setErrorBanner(message) {
  const errEl = document.getElementById('usage-error');
  if (!errEl) { return; }
  if (!message) {
    errEl.textContent = '';
    errEl.classList.add('hidden');
  } else {
    errEl.textContent = message;
    errEl.classList.remove('hidden');
  }
}

// 统一 shell 中视图可能被隐藏：后台刷新与错误 toast 不得泄漏到其他视图。
function isUsageViewActive() {
  const section = document.getElementById('view-usage');
  return !!section && section.classList.contains('active');
}

async function loadUsageDashboard(options) {
  const forceSync = !!(options && options.forceSync);
  const reqId = ++usageState.requestSeq;
  usageState.loading = true;
  setStatusIndicator('loading');
  const range = resolveTimeRange(usageState.rangePreset, usageState.customStart, usageState.customEnd);
  const baseParams = buildFilterParams(range, forceSync);
  const logParams = Object.assign({}, buildFilterParams(range, false), {
    page: usageState.page,
    pageSize: usageState.pageSize
  });

  try {
    const [overview, logPage] = await Promise.all([
      apiGet('/api/usage/overview', baseParams),
      apiGet('/api/usage/logs', logParams)
    ]);
    if (reqId !== usageState.requestSeq) { return; }
    usageState.overview = overview || {};
    usageState.logPage = logPage || {rows: [], total: 0, page: 1, pageSize: usageState.pageSize};
    const totalPages = Math.max(1, Math.ceil(Number(usageState.logPage.total || 0) / usageState.pageSize));
    if (usageState.page > totalPages) {
      usageState.page = totalPages;
      return loadUsageDashboard();
    }
    if (syncFilterOptions(usageState.overview.filters || {})) {
      usageState.page = 1;
      return loadUsageDashboard();
    }
    renderSummaryCards(usageState.overview.summary || null);
    renderCharts(usageState.overview, range);
    renderTableSection();
    if (!usageState.initialRendered) {
      usageState.initialRendered = true;
      usageFadeInInitial();
    }
    usageState.lastError = '';
    usageState.bannerError = '';
    setErrorBanner('');
    const now = new Date();
    usageState.updatedAt = now;
    const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
    stopUsageSyncPoll();
    if (usageState.overview.syncing) {
      setStatusIndicator('syncing', t('Syncing external agents…'));
      usageState.syncPollTimer = setTimeout(() => {
        usageState.syncPollTimer = null;
        if (!isUsageViewActive()) { return; }
        loadUsageDashboard();
      }, 2500);
    } else {
      setStatusIndicator('clean', tf('Updated {time}', {time: now.toLocaleTimeString(locale, {hour12: false})}));
    }
  } catch (error) {
    if (reqId !== usageState.requestSeq) { return; }
    // 首次请求失败时把骨架换成真正的空态，避免一直闪“加载中”而只有 banner 说明失败。
    if (!usageState.overview) {
      renderSummaryCards(null);
      renderCharts({}, range);
      renderTableSection();
    }
    usageState.lastError = error.message;
    usageState.bannerError = error.message;
    setStatusIndicator('error', t('Load failed'));
    setErrorBanner(tf('Failed to load usage analytics: {msg}', {msg: error.message}));
    if (isUsageViewActive()) { showToast(error.message, 'error'); }
  } finally {
    if (reqId === usageState.requestSeq) {
      usageState.loading = false;
    }
  }
}

async function loadUsageLogsPage(nextPage) {
  const targetPage = Math.max(1, nextPage);
  const reqId = ++usageState.requestSeq;
  usageState.loading = true;
  setStatusIndicator('loading');
  const range = resolveTimeRange(usageState.rangePreset, usageState.customStart, usageState.customEnd);
  const logParams = Object.assign({}, buildFilterParams(range), {
    page: targetPage,
    pageSize: usageState.pageSize
  });

  try {
    const logPage = await apiGet('/api/usage/logs', logParams);
    if (reqId !== usageState.requestSeq) { return; }
    usageState.logPage = logPage || {rows: [], total: 0, page: targetPage, pageSize: usageState.pageSize};
    usageState.page = Number(usageState.logPage.page) || targetPage;
    const totalPages = Math.max(1, Math.ceil(Number(usageState.logPage.total || 0) / usageState.pageSize));
    if (usageState.page > totalPages) {
      usageState.page = totalPages;
      return loadUsageLogsPage(totalPages);
    }
    renderTableSection();
    usageState.lastError = '';
    const now = new Date();
    usageState.updatedAt = now;
    const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
    setStatusIndicator('clean', tf('Updated {time}', {time: now.toLocaleTimeString(locale, {hour12: false})}));
  } catch (error) {
    if (reqId !== usageState.requestSeq) { return; }
    usageState.lastError = error.message;
    setStatusIndicator('error', t('Load failed'));
    if (isUsageViewActive()) { showToast(error.message, 'error'); }
  } finally {
    if (reqId === usageState.requestSeq) {
      usageState.loading = false;
    }
  }
}

function syncFilterOptions(filters) {
  const providers = Array.isArray(filters.providers) ? filters.providers : [];
  const models = Array.isArray(filters.models) ? filters.models : [];
  const workspaces = Array.isArray(filters.workspaces)
    ? filters.workspaces
    : (Array.isArray(filters.projects) ? filters.projects : []);
  const sessions = Array.isArray(filters.sessions) ? filters.sessions : [];

  let resetAny = false;
  if (usageState.provider && !providers.includes(usageState.provider)) {
    usageState.provider = '';
    resetAny = true;
  }
  if (usageState.model && !models.includes(usageState.model)) {
    usageState.model = '';
    resetAny = true;
  }
  if (usageState.workspaceId && !workspaces.some((w) => w.id === usageState.workspaceId)) {
    usageState.workspaceId = '';
    resetAny = true;
  }
  if (usageState.sessionId && !sessions.some((s) => s.id === usageState.sessionId)) {
    usageState.sessionId = '';
    resetAny = true;
  }

  selects.provider.setOptions(
    [{value: '', label: t('All providers')}].concat(providers.map((p) => ({value: p, label: p}))),
    usageState.provider
  );
  selects.model.setOptions(
    [{value: '', label: t('All models')}].concat(models.map((m) => ({value: m, label: m}))),
    usageState.model
  );
  selects.workspace.setOptions(
    [{value: '', label: t('All workspaces')}].concat(workspaces.map((w) => ({value: w.id, label: w.name || w.id}))),
    usageState.workspaceId
  );
  selects.session.setOptions(
    [{value: '', label: t('All sessions')}].concat(sessions.map((s) => ({value: s.id, label: s.name || s.id}))),
    usageState.sessionId
  );
  return resetAny;
}

// ===== 8 张汇总卡片渲染 =====

// 首次加载骨架：卡片/图表/表格先占位，避免数据到达前容器高度为 0 再突然撑开。
function usageSkeletonCard() {
  const card = domEl('div', 'summary-card');
  card.appendChild(domEl('div', 'skeleton skeleton-line title'));
  card.appendChild(domEl('div', 'skeleton skeleton-line value'));
  card.appendChild(domEl('div', 'skeleton skeleton-line sub'));
  return card;
}

function usageSkeletonTable() {
  const wrap = domEl('div', 'skeleton-table');
  const columns = ['w-date', 'w-status', 'w-text', 'w-group', 'w-num', 'w-num'];
  const row = (head) => {
    const tr = domEl('div', 'skeleton-table-row' + (head ? ' head' : ''));
    for (const column of columns) {
      tr.appendChild(domEl('div', 'skeleton ' + column));
    }
    return tr;
  };
  wrap.appendChild(row(true));
  for (let index = 0; index < 7; index += 1) {
    wrap.appendChild(row(false));
  }
  return wrap;
}

function renderUsageSkeleton() {
  const summary = document.getElementById('summary-cards');
  if (summary) {
    summary.replaceChildren();
    for (let index = 0; index < 8; index += 1) {
      summary.appendChild(usageSkeletonCard());
    }
  }
  for (const id of ['chart-trend', 'chart-requests', 'chart-models', 'chart-providers', 'chart-composition']) {
    const host = document.getElementById(id);
    if (host) { host.replaceChildren(domEl('div', 'skeleton chart-skeleton')); }
  }
  const table = document.getElementById('table-container');
  if (table) { table.replaceChildren(usageSkeletonTable()); }
  usageRefreshLoadingPlaceholders();
}

// 首次骨架切换为真实数据时统一淡入一次；后续刷新保留旧数据，不再触发。
function usageFadeInInitial() {
  for (const id of [
    'summary-cards',
    'chart-trend',
    'chart-requests',
    'chart-models',
    'chart-providers',
    'chart-composition',
    'table-container'
  ]) {
    const host = document.getElementById(id);
    if (host) { host.classList.add('data-enter'); }
  }
}

function renderSummaryCards(summary) {
  const host = document.getElementById('summary-cards');
  if (!host) { return; }
  host.replaceChildren();

  const s = summary || {};
  const inputTokens = Number(s.inputTokens || 0);
  const outputTokens = Number(s.outputTokens || 0);
  const cacheReadTokens = Number(s.cacheReadTokens || 0);
  const cacheWriteTokens = Number(s.cacheWriteTokens || 0);
  const totalTokens = Number(s.totalTokens !== undefined ? s.totalTokens : (inputTokens + outputTokens));
  const freshInputTokens = getFreshInputTokens(s);
  const requestCount = Number(s.requestCount || 0);
  const successCount = Number(s.successCount || 0);
  const errorCount = Number(s.errorCount || 0);
  const abortedCount = Number(s.abortedCount || 0);
  const pricedCount = Number(s.pricedRequestCount || 0);
  const cacheHitRate = calcCacheHitRate(inputTokens, cacheReadTokens);

  const shareOfInput = (part) => (
    inputTokens > 0
      ? tf('{rate} of input', {rate: formatPercent((part / inputTokens) * 100, 1)})
      : t('-- of input')
  );
  const avgOut = requestCount > 0 ? formatCompact(Math.round(outputTokens / requestCount)) : '--';

  const cards = [
    {
      label: t('Tokens Processed'),
      value: formatCompact(totalTokens),
      sub: tf('in: {input} · out: {output}', {input: formatCompact(inputTokens), output: formatCompact(outputTokens)})
    },
    {
      label: t('Fresh Input'),
      value: formatCompact(freshInputTokens),
      sub: shareOfInput(freshInputTokens)
    },
    {
      label: t('Output Tokens'),
      value: formatCompact(outputTokens),
      sub: tf('avg {avg} / req', {avg: avgOut})
    },
    {
      label: t('Cache Read'),
      value: formatCompact(cacheReadTokens),
      sub: shareOfInput(cacheReadTokens)
    },
    {
      label: t('Cache Write'),
      value: formatCompact(cacheWriteTokens),
      sub: shareOfInput(cacheWriteTokens)
    },
    {
      label: t('Cache Hit Rate'),
      value: cacheHitRate === null ? '--' : formatPercent(cacheHitRate, 1),
      meter: cacheHitRate,
      sub: tf('read {read} · write {write}', {
        read: formatCompact(cacheReadTokens),
        write: formatCompact(cacheWriteTokens)
      })
    },
    {
      label: t('Requests'),
      value: formatNumber(requestCount),
      sub: tf('success {rate} · avg {duration}', {
        rate: requestCount > 0 ? formatPercent(s.successRate !== undefined ? s.successRate : (successCount / requestCount) * 100, 1) : '--',
        duration: formatDuration(s.avgDurationMs)
      }),
      subTitle: tf('ok {ok} · err {err} · abort {abort} · avg {duration}', {
        ok: formatNumber(successCount),
        err: formatNumber(errorCount),
        abort: formatNumber(abortedCount),
        duration: formatDuration(s.avgDurationMs)
      })
    },
    {
      label: t('Total Cost'),
      value: formatUsd(s.totalCostUsd),
      sub: tf('priced {priced} / {total} reqs', {
        priced: formatNumber(pricedCount),
        total: formatNumber(requestCount)
      })
    }
  ];

  for (const item of cards) {
    const card = domEl('div', 'summary-card');
    card.appendChild(domEl('div', 'summary-label', item.label));
    const valEl = domEl('div', 'summary-value', item.value);
    valEl.title = String(item.value);
    card.appendChild(valEl);
    if (item.meter !== undefined) {
      const meter = domEl('div', 'cache-hit-meter');
      const fill = domEl('div', 'cache-hit-fill');
      fill.style.width = Math.max(0, Math.min(100, Number(item.meter || 0))) + '%';
      meter.appendChild(fill);
      card.appendChild(meter);
    }
    const subEl = domEl('div', 'summary-sub', item.sub);
    subEl.title = String(item.subTitle || item.sub);
    card.appendChild(subEl);
    host.appendChild(card);
  }
}

// ===== 5 张图表联动渲染 =====

function renderCharts(overview, range) {
  hideChartTooltip();
  const rawSeries = (overview && (overview.daily || overview.series)) || [];
  const filledSeries = fillUsageSeries(rawSeries, {
    granularity: range.granularity,
    startTime: range.startTime,
    endTime: range.endTime
  });
  const trendSub = document.getElementById('chart-trend-subtitle');
  if (trendSub) {
    trendSub.textContent = range.granularity === 'hour'
      ? t('Hourly stacked token volume and USD cost')
      : t('Daily stacked token volume and USD cost');
  }
  renderTrendChart(document.getElementById('chart-trend'), filledSeries, range.granularity);
  renderRequestsChart(document.getElementById('chart-requests'), filledSeries, range.granularity);
  renderModelDistributionChart(
    document.getElementById('chart-models'),
    (overview && overview.models) || [],
    document.getElementById('chart-models-subtitle')
  );
  renderProviderDistributionChart(
    document.getElementById('chart-providers'),
    (overview && overview.providers) || [],
    document.getElementById('chart-providers-subtitle')
  );
  renderTokenCompositionChart(
    document.getElementById('chart-composition'),
    overview ? overview.summary : null
  );
}

// ===== 底部 3 个 Tab 表格与分页 =====

// 只同步 tab 选中态与分页可见性；Home 跳转在数据返回前也要立即纠正界面。
function syncUsageTableTabState() {
  for (const [tabKey, id] of [
    ['logs', 'tab-btn-logs'],
    ['models', 'tab-btn-models'],
    ['providers', 'tab-btn-providers'],
    ['agents', 'tab-btn-agents']
  ]) {
    const btn = document.getElementById(id);
    if (!btn) { continue; }
    const active = usageState.activeTab === tabKey;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-selected', active ? 'true' : 'false');
  }
  const pagination = document.getElementById('logs-pagination');
  if (pagination) { pagination.classList.toggle('hidden', usageState.activeTab !== 'logs'); }
}

function renderTableSection() {
  const overview = usageState.overview || {};
  const logPage = usageState.logPage || {rows: [], total: 0, page: 1, pageSize: usageState.pageSize};
  const models = Array.isArray(overview.models) ? overview.models : [];
  const providers = Array.isArray(overview.providers) ? overview.providers : [];
  const agents = Array.isArray(overview.agents) ? overview.agents : [];

  const logsBtn = document.getElementById('tab-btn-logs');
  const modelsBtn = document.getElementById('tab-btn-models');
  const providersBtn = document.getElementById('tab-btn-providers');
  const agentsBtn = document.getElementById('tab-btn-agents');
  if (logsBtn) { logsBtn.textContent = tf('Request Logs ({count})', {count: formatNumber(logPage.total || 0)}); }
  if (modelsBtn) { modelsBtn.textContent = tf('Model Stats ({count})', {count: formatNumber(models.length)}); }
  if (providersBtn) { providersBtn.textContent = tf('Provider Stats ({count})', {count: formatNumber(providers.length)}); }
  if (agentsBtn) { agentsBtn.textContent = tf('Agent Stats ({count})', {count: formatNumber(agents.length)}); }

  syncUsageTableTabState();

  const container = document.getElementById('table-container');
  if (!container) { return; }

  if (usageState.activeTab === 'logs') {
    renderLogsTable(container, logPage);
    renderPaginationBar(logPage);
  } else if (usageState.activeTab === 'models') {
    renderModelsTable(container, models);
  } else if (usageState.activeTab === 'agents') {
    renderAgentsTable(container, agents);
  } else {
    renderProvidersTable(container, providers);
  }
}

function buildTable(headers) {
  const table = domEl('table', 'usage-table');
  const thead = domEl('thead');
  const tr = domEl('tr');
  for (const h of headers) {
    const th = domEl('th', h.numeric ? 'num' : '', h.label);
    tr.appendChild(th);
  }
  thead.appendChild(tr);
  table.appendChild(thead);
  const tbody = domEl('tbody');
  table.appendChild(tbody);
  return {table: table, tbody: tbody};
}

function appendEmptyRow(tbody, colSpan, message) {
  const tr = domEl('tr');
  const td = domEl('td', 'table-empty', message || t('No usage records in the selected range.'));
  td.colSpan = colSpan;
  tr.appendChild(td);
  tbody.appendChild(tr);
}

function renderLogsTable(container, logPage) {
  container.replaceChildren();
  const headers = [
    {label: t('Time')},
    {label: t('Agent')},
    {label: t('Purpose')},
    {label: t('Provider')},
    {label: t('Model')},
    {label: t('Input'), numeric: true},
    {label: t('Output'), numeric: true},
    {label: t('Cache Read'), numeric: true},
    {label: t('Cache Write'), numeric: true},
    {label: t('Cost'), numeric: true},
    {label: t('Duration'), numeric: true},
    {label: t('Status'), numeric: true}
  ];
  const {table, tbody} = buildTable(headers);
  const rows = (logPage && Array.isArray(logPage.rows)) ? logPage.rows : [];
  if (rows.length === 0) {
    appendEmptyRow(tbody, headers.length);
    container.appendChild(table);
    return;
  }

  for (const row of rows) {
    const tr = domEl('tr');
    const createdAt = row.createdAtMs !== undefined ? row.createdAtMs : row.createdAt;
    const tokens = row.tokens || {
      input: row.inputTokens || 0,
      output: row.outputTokens || 0,
      cacheRead: row.cacheReadTokens || 0,
      cacheWrite: row.cacheWriteTokens || 0
    };
    const cost = row.rates ? row.rates.totalCostUsd : row.totalCostUsd;
    const purpose = String(row.purpose || 'chat');
    const status = String(row.status || 'success');

    tr.appendChild(domEl('td', 'cell-muted', formatTimestamp(createdAt)));

    const agentKey = String(row.agent || 'lx');
    const agentTd = domEl('td');
    agentTd.appendChild(domEl('span', 'usage-agent-badge agent-' + agentKey, formatAgentLabel(agentKey)));
    tr.appendChild(agentTd);

    const purposeTd = domEl('td');
    purposeTd.appendChild(domEl('span', 'purpose-badge purpose-' + purpose, t(purpose)));
    tr.appendChild(purposeTd);

    const provTd = domEl('td', 'cell-truncate', row.provider || '--');
    provTd.title = String(row.provider || '--');
    tr.appendChild(provTd);
    const modelTd = domEl('td', 'cell-truncate', row.model || '--');
    modelTd.title = String(row.model || '--');
    tr.appendChild(modelTd);
    tr.appendChild(domEl('td', 'num', formatNumber(tokens.input)));
    tr.appendChild(domEl('td', 'num', formatNumber(tokens.output)));
    tr.appendChild(domEl('td', 'num', formatNumber(tokens.cacheRead)));
    tr.appendChild(domEl('td', 'num', formatNumber(tokens.cacheWrite)));
    tr.appendChild(domEl('td', 'num', formatUsd(cost)));
    tr.appendChild(domEl('td', 'num', formatDuration(row.durationMs)));

    const statusTd = domEl('td', 'num');
    const badge = domEl('span', 'status-badge ' + status, t(status));
    if (row.errorMessage) {
      badge.title = String(row.errorMessage);
    }
    statusTd.appendChild(badge);
    tr.appendChild(statusTd);
    tbody.appendChild(tr);
  }
  container.appendChild(table);
}

function renderModelsTable(container, models) {
  container.replaceChildren();
  const headers = [
    {label: t('Model')},
    {label: t('Requests'), numeric: true},
    {label: t('Input'), numeric: true},
    {label: t('Output'), numeric: true},
    {label: t('Cache Read'), numeric: true},
    {label: t('Cache Write'), numeric: true},
    {label: t('Total Tokens'), numeric: true},
    {label: t('Cost'), numeric: true},
    {label: t('Avg Cost'), numeric: true}
  ];
  const {table, tbody} = buildTable(headers);
  if (!models.length) {
    appendEmptyRow(tbody, headers.length);
    container.appendChild(table);
    return;
  }
  for (const m of models) {
    const tr = domEl('tr');
    const modelTd = domEl('td', 'cell-truncate', m.model || '--');
    modelTd.title = String(m.model || '--');
    tr.appendChild(modelTd);
    tr.appendChild(domEl('td', 'num', formatNumber(m.requestCount)));
    tr.appendChild(domEl('td', 'num', formatNumber(m.inputTokens)));
    tr.appendChild(domEl('td', 'num', formatNumber(m.outputTokens)));
    tr.appendChild(domEl('td', 'num', formatNumber(m.cacheReadTokens)));
    tr.appendChild(domEl('td', 'num', formatNumber(m.cacheWriteTokens)));
    tr.appendChild(domEl('td', 'num', formatNumber(m.totalTokens)));
    tr.appendChild(domEl('td', 'num', formatUsd(m.totalCostUsd)));
    tr.appendChild(domEl('td', 'num', formatUsd(m.avgCostPerRequestUsd)));
    tbody.appendChild(tr);
  }
  container.appendChild(table);
}

function renderProvidersTable(container, providers) {
  container.replaceChildren();
  const headers = [
    {label: t('Provider')},
    {label: t('Requests'), numeric: true},
    {label: t('Total Tokens'), numeric: true},
    {label: t('Cost'), numeric: true},
    {label: t('Success Rate'), numeric: true},
    {label: t('Avg Duration'), numeric: true}
  ];
  const {table, tbody} = buildTable(headers);
  if (!providers.length) {
    appendEmptyRow(tbody, headers.length);
    container.appendChild(table);
    return;
  }
  for (const p of providers) {
    const tr = domEl('tr');
    const provTd = domEl('td', 'cell-truncate', p.provider || '--');
    provTd.title = String(p.provider || '--');
    tr.appendChild(provTd);
    tr.appendChild(domEl('td', 'num', formatNumber(p.requestCount)));
    tr.appendChild(domEl('td', 'num', formatNumber(p.totalTokens)));
    tr.appendChild(domEl('td', 'num', formatUsd(p.totalCostUsd)));
    tr.appendChild(domEl('td', 'num', formatPercent(p.successRate, 1)));
    tr.appendChild(domEl('td', 'num', formatDuration(p.avgDurationMs)));
    tbody.appendChild(tr);
  }
  container.appendChild(table);
}

function renderAgentsTable(container, agents) {
  container.replaceChildren();
  const headers = [
    {label: t('Agent')},
    {label: t('Requests'), numeric: true},
    {label: t('Fresh Input'), numeric: true},
    {label: t('Output'), numeric: true},
    {label: t('Cache Read'), numeric: true},
    {label: t('Cache Write'), numeric: true},
    {label: t('Cache Hit Rate'), numeric: true},
    {label: t('Total Tokens'), numeric: true},
    {label: t('Cost'), numeric: true},
    {label: t('Avg Cost'), numeric: true}
  ];
  const {table, tbody} = buildTable(headers);
  if (!agents.length) {
    appendEmptyRow(tbody, headers.length);
    container.appendChild(table);
    return;
  }
  for (const a of agents) {
    const agentKey = String(a.agent || 'lx');
    const isActive = usageState.agent === agentKey;
    const tr = domEl('tr', isActive ? 'agent-row-clickable active' : 'agent-row-clickable');
    const input = Number(a.inputTokens || 0);
    const cr = Number(a.cacheReadTokens || 0);
    const cw = Number(a.cacheWriteTokens || 0);
    const freshIn = Math.max(0, input - cr - cw);
    const hitRate = input > 0 ? (cr / input) * 100 : null;

    const agentTd = domEl('td');
    agentTd.appendChild(domEl('span', 'usage-agent-badge agent-' + agentKey, formatAgentLabel(agentKey)));
    tr.appendChild(agentTd);
    tr.appendChild(domEl('td', 'num', formatNumber(a.requestCount)));
    tr.appendChild(domEl('td', 'num', formatNumber(freshIn)));
    tr.appendChild(domEl('td', 'num', formatNumber(a.outputTokens)));
    tr.appendChild(domEl('td', 'num', formatNumber(cr)));
    tr.appendChild(domEl('td', 'num', formatNumber(cw)));
    tr.appendChild(domEl('td', 'num', formatPercent(hitRate, 1)));
    tr.appendChild(domEl('td', 'num', formatNumber(a.totalTokens)));
    tr.appendChild(domEl('td', 'num', formatUsd(a.totalCostUsd)));
    tr.appendChild(domEl('td', 'num', formatUsd(a.avgCostPerRequestUsd)));
    tr.addEventListener('click', () => {
      // 点击已选中的 Agent 行可再次切回 All，未选中则筛选该 Agent。
      usageState.agent = usageState.agent === agentKey ? '' : agentKey;
      usageState.page = 1;
      syncUsageAgentControls();
      loadUsageDashboard();
    });
    tbody.appendChild(tr);
  }
  container.appendChild(table);
}

function renderPaginationBar(logPage) {
  const total = Number((logPage && logPage.total) || 0);
  const page = Number((logPage && logPage.page) || usageState.page || 1);
  const pageSize = Number((logPage && logPage.pageSize) || usageState.pageSize || 50);
  const totalPages = Math.max(1, Math.ceil(total / pageSize));
  const info = document.getElementById('pagination-info');
  const prev = document.getElementById('page-prev');
  const next = document.getElementById('page-next');
  if (info) {
    info.textContent = tf('Page {page} of {total} · {count} requests', {
      page: page,
      total: totalPages,
      count: formatNumber(total)
    });
  }
  if (prev) { prev.disabled = page <= 1; }
  if (next) { next.disabled = page >= totalPages; }
}

// ===== 自动刷新与事件绑定 =====

function updateAutoRefresh(intervalMs) {
  usageState.autoRefreshMs = Number(intervalMs) || 0;
  if (usageState.autoRefreshTimer) {
    clearInterval(usageState.autoRefreshTimer);
    usageState.autoRefreshTimer = null;
  }
  if (usageState.autoRefreshMs > 0) {
    usageState.autoRefreshTimer = setInterval(() => {
      if (isUsageViewActive()) { loadUsageDashboard(); }
    }, usageState.autoRefreshMs);
  }
}

function syncUsageAgentControls() {
  for (const btn of document.querySelectorAll('#usage-agent-group .range-btn[data-agent]')) {
    const isCurrent = (btn.dataset.agent || '') === usageState.agent;
    btn.classList.toggle('active', isCurrent);
    btn.setAttribute('aria-pressed', isCurrent ? 'true' : 'false');
  }
}

function syncUsageRangeControls() {
  const startInput = document.getElementById('custom-start');
  const endInput = document.getElementById('custom-end');
  if (startInput && usageState.customStart) { startInput.value = usageState.customStart; }
  if (endInput && usageState.customEnd) { endInput.value = usageState.customEnd; }
  for (const btn of document.querySelectorAll('#view-usage .range-btn[data-range]')) {
    const isCurrent = (btn.dataset.range || 'today') === usageState.rangePreset;
    btn.classList.toggle('active', isCurrent);
    btn.setAttribute('aria-pressed', isCurrent ? 'true' : 'false');
  }
  const customWrap = document.getElementById('custom-range-wrap');
  if (customWrap) {
    customWrap.classList.toggle('hidden', usageState.rangePreset !== 'custom');
  }
}

// Home 热力图下钻：定位到目标单日（custom 范围，resolveTimeRange 自动切为小时粒度）。
function usageFocusDateFromHome(dateKey) {
  const day = String(dateKey || '').trim();
  if (!day) { return; }
  usageState.rangePreset = 'custom';
  usageState.customStart = day;
  usageState.customEnd = day;
  usageState.agent = '';
  usageState.provider = '';
  usageState.model = '';
  usageState.workspaceId = '';
  usageState.sessionId = '';
  usageState.activeTab = 'logs';
  usageState.page = 1;
  syncUsageAgentControls();
  syncUsageRangeControls();
  syncUsageTableTabState();
  if (usageState.overview) { renderTableSection(); }
  if (selects.provider) { selects.provider.setValue(''); }
  if (selects.model) { selects.model.setValue(''); }
  if (selects.workspace) { selects.workspace.setValue(''); }
  if (selects.session) { selects.session.setValue(''); }
  if (window.__webInit && (window.__webInit.usage === 'done' || window.__webInit.usage === 'running')) {
    loadUsageDashboard();
  }
}

function usageAutoRefreshOptions() {
  return [
    {value: '0', label: t('Off')},
    {value: '5000', label: t('5s')},
    {value: '10000', label: t('10s')},
    {value: '30000', label: t('30s')}
  ];
}

function initUsageDashboard() {
  const now = Date.now();
  if (!usageState.customStart) {
    usageState.customStart = toLocalDateKey(now - 6 * 86400000);
  }
  if (!usageState.customEnd) {
    usageState.customEnd = toLocalDateKey(now);
  }

  const startInput = document.getElementById('custom-start');
  const endInput = document.getElementById('custom-end');
  if (startInput) {
    startInput.value = usageState.customStart;
    startInput.addEventListener('change', () => {
      usageState.customStart = startInput.value;
      usageState.page = 1;
      loadUsageDashboard();
    });
  }
  if (endInput) {
    endInput.value = usageState.customEnd;
    endInput.addEventListener('change', () => {
      usageState.customEnd = endInput.value;
      usageState.page = 1;
      loadUsageDashboard();
    });
  }

  for (const btn of document.querySelectorAll('#usage-agent-group .range-btn[data-agent]')) {
    btn.addEventListener('click', () => {
      usageState.agent = btn.dataset.agent || '';
      usageState.page = 1;
      syncUsageAgentControls();
      loadUsageDashboard();
    });
  }
  syncUsageAgentControls();

  for (const btn of document.querySelectorAll('#view-usage .range-btn[data-range]')) {
    btn.addEventListener('click', () => {
      const preset = btn.dataset.range || 'today';
      usageState.rangePreset = preset;
      usageState.page = 1;
      syncUsageRangeControls();
      loadUsageDashboard();
    });
  }
  syncUsageRangeControls();

  selects.provider = createSelect(document.getElementById('filter-provider'), {
    ariaLabel: t('Filter by provider'),
    value: '',
    options: [{value: '', label: t('All providers')}],
    onChange: (value) => {
      usageState.provider = value;
      usageState.model = '';
      usageState.page = 1;
      loadUsageDashboard();
    }
  });
  selects.model = createSelect(document.getElementById('filter-model'), {
    ariaLabel: t('Filter by model'),
    value: '',
    options: [{value: '', label: t('All models')}],
    onChange: (value) => {
      usageState.model = value;
      usageState.page = 1;
      loadUsageDashboard();
    }
  });
  selects.workspace = createSelect(document.getElementById('filter-workspace'), {
    ariaLabel: t('Filter by workspace'),
    value: '',
    options: [{value: '', label: t('All workspaces')}],
    onChange: (value) => {
      usageState.workspaceId = value;
      usageState.sessionId = '';
      usageState.page = 1;
      loadUsageDashboard();
    }
  });
  selects.session = createSelect(document.getElementById('filter-session'), {
    ariaLabel: t('Filter by session'),
    value: '',
    options: [{value: '', label: t('All sessions')}],
    onChange: (value) => {
      usageState.sessionId = value;
      usageState.page = 1;
      loadUsageDashboard();
    }
  });
  selects.autoRefresh = createSelect(document.getElementById('auto-refresh-filter'), {
    ariaLabel: t('Auto refresh interval'),
    value: '0',
    options: usageAutoRefreshOptions(),
    onChange: (value) => updateAutoRefresh(Number(value))
  });

  const refreshBtn = document.getElementById('refresh-btn');
  if (refreshBtn) {
    refreshBtn.addEventListener('click', () => loadUsageDashboard({forceSync: true}));
  }

  for (const tabBtn of document.querySelectorAll('.usage-tabs .provider-tab')) {
    tabBtn.addEventListener('click', () => {
      usageState.activeTab = tabBtn.dataset.tab || 'logs';
      renderTableSection();
    });
  }

  const prevBtn = document.getElementById('page-prev');
  const nextBtn = document.getElementById('page-next');
  if (prevBtn) {
    prevBtn.addEventListener('click', () => {
      if (usageState.page > 1) {
        loadUsageLogsPage(usageState.page - 1);
      }
    });
  }
  if (nextBtn) {
    nextBtn.addEventListener('click', () => {
      const total = Number((usageState.logPage && usageState.logPage.total) || 0);
      const totalPages = Math.max(1, Math.ceil(total / usageState.pageSize));
      if (usageState.page < totalPages) {
        loadUsageLogsPage(usageState.page + 1);
      }
    });
  }

  renderUsageSkeleton();
  return loadUsageDashboard();
}

function initUsageView() {
  if (!usageState.langBound) {
    usageState.langBound = true;
    onWebLangChange(() => {
      if (selects.provider) { selects.provider.setAriaLabel(t('Filter by provider')); }
      if (selects.model) { selects.model.setAriaLabel(t('Filter by model')); }
      if (selects.workspace) { selects.workspace.setAriaLabel(t('Filter by workspace')); }
      if (selects.session) { selects.session.setAriaLabel(t('Filter by session')); }
      if (selects.autoRefresh) {
        selects.autoRefresh.setAriaLabel(t('Auto refresh interval'));
        selects.autoRefresh.setOptions(usageAutoRefreshOptions(), selects.autoRefresh.value());
      }
      const range = resolveTimeRange(usageState.rangePreset, usageState.customStart, usageState.customEnd);
      if (usageState.overview) {
        syncFilterOptions(usageState.overview.filters || {});
        renderSummaryCards(usageState.overview.summary || null);
        renderCharts(usageState.overview, range);
        renderTableSection();
      } else {
        if (selects.provider) { selects.provider.setOptions([{value: '', label: t('All providers')}], ''); }
        if (selects.model) { selects.model.setOptions([{value: '', label: t('All models')}], ''); }
        if (selects.workspace) { selects.workspace.setOptions([{value: '', label: t('All workspaces')}], ''); }
        if (selects.session) { selects.session.setOptions([{value: '', label: t('All sessions')}], ''); }
        if (usageState.statusKind === 'error') {
          renderSummaryCards(null);
          renderCharts({}, range);
          renderTableSection();
        } else {
          usageRefreshLoadingPlaceholders();
        }
      }
      usageRefreshStatusText();
    });
  }
  return initUsageDashboard();
}

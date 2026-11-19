// ===== Home Dashboard Native SVG & Bar Chart Renderers =====
// 依赖 web.js（domEl）、usage_charts.js（svgEl、formatCompact、formatNumber、formatUsd、
// formatPercent、fillUsageSeries、renderTrendChart、showChartTooltip、hideChartTooltip、
// renderEmptyChart）与 todo_charts.js（TODO_CHART_COLORS）。
// 所有顶层符号以 HOME_ / home 开头，避免与其它 classic script 冲突。

const HOME_MONTH_LABELS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const HOME_WEEKDAY_LABELS = [
  {row: 0, text: 'Mon'},
  {row: 2, text: 'Wed'},
  {row: 4, text: 'Fri'}
];

function homeParseDateKey(key) {
  if (!key || key.length !== 10) { return null; }
  const parts = key.split('-').map((part) => Number.parseInt(part, 10));
  if (parts.length !== 3 || parts.some((num) => !Number.isFinite(num))) { return null; }
  const date = new Date(parts[0], parts[1] - 1, parts[2]);
  return Number.isNaN(date.getTime()) ? null : date;
}

function homeDateKeyOf(date) {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  return y + '-' + m + '-' + d;
}

function homeAddDays(date, delta) {
  const next = new Date(date.getFullYear(), date.getMonth(), date.getDate() + delta);
  return next;
}

function homeFormatLongDate(key) {
  const date = homeParseDateKey(key);
  if (!date) { return key || ''; }
  return date.toLocaleDateString('en-US', {weekday: 'short', month: 'short', day: 'numeric', year: 'numeric'});
}

function homeComputeHeatThresholds(values) {
  const positives = values.filter((v) => v > 0).sort((a, b) => a - b);
  if (!positives.length) { return [0, 0, 0, 0]; }
  if (positives.length < 4) {
    const maxVal = positives[positives.length - 1];
    return [0, maxVal * 0.25, maxVal * 0.5, maxVal * 0.75];
  }
  const pick = (q) => positives[Math.min(positives.length - 1, Math.floor((positives.length - 1) * q))];
  const t1 = pick(0.25);
  const t2 = Math.max(t1, pick(0.50));
  const t3 = Math.max(t2, pick(0.75));
  return [0, t1, t2, t3];
}

function homeHeatLevel(value, thresholds) {
  if (!value || value <= 0) { return 0; }
  if (value <= thresholds[1]) { return 1; }
  if (value <= thresholds[2]) { return 2; }
  if (value <= thresholds[3]) { return 3; }
  return 4;
}

// 52 周日历热力图（7 行 Mon–Sun × 53 列）
function homeRenderHeatmap(host, heatmap, metric, onSelectDay) {
  if (!host) { return; }
  host.replaceChildren();
  if (!heatmap || heatmap.error) {
    host.appendChild(domEl('div', 'home-section-err', (heatmap && heatmap.error) || 'Heatmap unavailable.'));
    return;
  }

  const endDate = homeParseDateKey(heatmap.endDate) || new Date();
  const startDate = homeParseDateKey(heatmap.startDate) || homeAddDays(endDate, -364);
  const startKey = homeDateKeyOf(startDate);
  const endKey = homeDateKeyOf(endDate);

  const byDate = new Map();
  const rawDays = Array.isArray(heatmap.days) ? heatmap.days : [];
  const metricValues = [];
  for (const day of rawDays) {
    if (!day || !day.date) { continue; }
    byDate.set(day.date, day);
    const val = metric === 'requests' ? Number(day.requestCount || 0) : Number(day.totalTokens || 0);
    if (val > 0) { metricValues.push(val); }
  }
  const thresholds = homeComputeHeatThresholds(metricValues);

  // 对齐到 startDate 所在周的周一（Mon=0 .. Sun=6）。
  const startDow = (startDate.getDay() + 6) % 7;
  const gridStart = homeAddDays(startDate, -startDow);
  const totalDays = Math.round((endDate - gridStart) / 86400000) + 1;
  const cols = Math.max(1, Math.ceil(totalDays / 7));

  const cell = 13;
  const gap = 3;
  const step = cell + gap;
  const leftPad = 32;
  const topPad = 20;
  const width = leftPad + cols * step + 4;
  const height = topPad + 7 * step + 4;

  const svg = svgEl('svg', {
    class: 'home-heatmap-svg',
    viewBox: '0 0 ' + width + ' ' + height,
    role: 'img',
    'aria-label': 'Activity heatmap for the last 365 days'
  });

  // 左侧星期刻度（Mon / Wed / Fri）
  for (const label of HOME_WEEKDAY_LABELS) {
    svg.appendChild(svgEl('text', {
      x: leftPad - 6,
      y: topPad + label.row * step + cell - 2,
      'text-anchor': 'end',
      fill: '#78787f',
      'font-size': 10
    }, label.text));
  }

  // 顶部月份刻度 + 格子渲染
  let lastMonthCol = -4;
  for (let col = 0; col < cols; col += 1) {
    let monthShown = false;
    for (let row = 0; row < 7; row += 1) {
      const date = homeAddDays(gridStart, col * 7 + row);
      const key = homeDateKeyOf(date);
      if (key < startKey || key > endKey) { continue; }

      if (!monthShown && (date.getDate() === 1 || (col === 0 && row === startDow))) {
        if (col - lastMonthCol >= 3) {
          svg.appendChild(svgEl('text', {
            x: leftPad + col * step,
            y: 12,
            fill: '#78787f',
            'font-size': 10
          }, HOME_MONTH_LABELS[date.getMonth()]));
          lastMonthCol = col;
          monthShown = true;
        }
      }

      const day = byDate.get(key) || {
        date: key,
        requestCount: 0,
        inputTokens: 0,
        outputTokens: 0,
        cacheReadTokens: 0,
        cacheWriteTokens: 0,
        totalTokens: 0,
        totalCostUsd: null
      };
      const value = metric === 'requests' ? Number(day.requestCount || 0) : Number(day.totalTokens || 0);
      const level = homeHeatLevel(value, thresholds);
      const active = Number(day.requestCount || 0) > 0 || Number(day.totalTokens || 0) > 0;

      const attrs = {
        x: leftPad + col * step,
        y: topPad + row * step,
        width: cell,
        height: cell,
        rx: 2.5,
        ry: 2.5,
        class: 'home-heat-cell lv-' + level + (active ? ' clickable' : '')
      };
      if (active) {
        attrs.tabindex = '0';
        attrs.role = 'button';
        attrs['aria-label'] = homeFormatLongDate(key) + ': ' + formatCompact(day.totalTokens) + ' tokens, ' + formatNumber(day.requestCount) + ' requests';
      }
      const rect = svgEl('rect', attrs);

      const showTip = (evt) => {
        const rows = [
          {label: 'Tokens', value: formatNumber(day.totalTokens || 0), color: '#39d353'},
          {label: 'Requests', value: formatNumber(day.requestCount || 0), color: '#38bdf8'},
          {label: 'Cost', value: day.totalCostUsd != null ? formatUsd(day.totalCostUsd) : '--', color: '#fb7185'}
        ];
        if (active) {
          rows.push({label: 'Action', value: 'Click to inspect'});
        }
        showChartTooltip(evt, homeFormatLongDate(key), rows);
      };
      rect.addEventListener('mouseenter', showTip);
      rect.addEventListener('mousemove', showTip);
      rect.addEventListener('mouseleave', hideChartTooltip);

      if (active && typeof onSelectDay === 'function') {
        rect.addEventListener('click', () => {
          hideChartTooltip();
          onSelectDay(key);
        });
        rect.addEventListener('keydown', (evt) => {
          if (evt.key === 'Enter' || evt.key === ' ') {
            evt.preventDefault();
            hideChartTooltip();
            onSelectDay(key);
          }
        });
      }
      svg.appendChild(rect);
    }
  }

  host.appendChild(svg);
}

// Usage 趋势图：补齐连续日期桶后直接复用 usage_charts.js 的 renderTrendChart。
function homeRenderUsageTrend(host, daily, startDateKey, endDateKey) {
  if (!host) { return; }
  const startDate = homeParseDateKey(startDateKey);
  const endDate = homeParseDateKey(endDateKey);
  const startTime = startDate
    ? new Date(startDate.getFullYear(), startDate.getMonth(), startDate.getDate(), 0, 0, 0, 0).getTime()
    : undefined;
  const endTime = endDate
    ? new Date(endDate.getFullYear(), endDate.getMonth(), endDate.getDate(), 23, 59, 59, 999).getTime()
    : undefined;
  const raw = Array.isArray(daily) ? daily : [];
  if (!raw.length) {
    renderEmptyChart(host, 'No usage activity in this window.');
    return;
  }
  const filled = fillUsageSeries(raw, {granularity: 'day', startTime: startTime, endTime: endTime});
  renderTrendChart(host, filled, 'day');
}

// Top 5 Models 横向占比条
function homeRenderTopModels(host, models, noteEl) {
  if (!host) { return; }
  host.replaceChildren();
  const list = Array.isArray(models) ? models.slice(0, 5) : [];
  if (!list.length) {
    if (noteEl) { noteEl.textContent = 'No usage'; }
    host.appendChild(domEl('div', 'chart-empty', 'No model usage in this window.'));
    return;
  }

  const byCost = list.some((item) => item.totalCostUsd != null && Number(item.totalCostUsd) > 0);
  if (noteEl) { noteEl.textContent = byCost ? 'Ranked by cost' : 'Ranked by tokens'; }

  const metricOf = (item) => byCost ? Number(item.totalCostUsd || 0) : Number(item.totalTokens || 0);
  const maxVal = Math.max(1e-9, ...list.map(metricOf));

  for (const item of list) {
    const val = metricOf(item);
    const pct = Math.max(3, Math.min(100, (val / maxVal) * 100));
    const row = domEl('div', 'home-bar-row');
    const name = domEl('span', 'home-bar-label', item.model || '(unknown)');
    name.title = item.model || '';
    const track = domEl('div', 'home-bar-track');
    const fill = domEl('div', 'home-bar-fill');
    fill.style.width = pct.toFixed(1) + '%';
    track.appendChild(fill);

    const rightText = byCost && item.totalCostUsd != null
      ? formatUsd(item.totalCostUsd, 2) + ' · ' + formatCompact(item.totalTokens)
      : formatCompact(item.totalTokens) + ' · ' + formatNumber(item.requestCount) + ' req';
    const valEl = domEl('span', 'home-bar-val', rightText);

    row.appendChild(name);
    row.appendChild(track);
    row.appendChild(valEl);
    host.appendChild(row);
  }
}

function homeDonutArcPath(cx, cy, outerR, innerR, startAngle, endAngle) {
  const span = endAngle - startAngle;
  if (span >= Math.PI * 2 - 0.0001) {
    const mid = startAngle + Math.PI;
    return [
      homeDonutArcPath(cx, cy, outerR, innerR, startAngle, mid),
      homeDonutArcPath(cx, cy, outerR, innerR, mid, endAngle - 0.0002)
    ].join(' ');
  }
  const large = span > Math.PI ? 1 : 0;
  const x1 = cx + outerR * Math.cos(startAngle);
  const y1 = cy + outerR * Math.sin(startAngle);
  const x2 = cx + outerR * Math.cos(endAngle);
  const y2 = cy + outerR * Math.sin(endAngle);
  const x3 = cx + innerR * Math.cos(endAngle);
  const y3 = cy + innerR * Math.sin(endAngle);
  const x4 = cx + innerR * Math.cos(startAngle);
  const y4 = cy + innerR * Math.sin(startAngle);
  return 'M ' + x1.toFixed(2) + ' ' + y1.toFixed(2)
    + ' A ' + outerR + ' ' + outerR + ' 0 ' + large + ' 1 ' + x2.toFixed(2) + ' ' + y2.toFixed(2)
    + ' L ' + x3.toFixed(2) + ' ' + y3.toFixed(2)
    + ' A ' + innerR + ' ' + innerR + ' 0 ' + large + ' 0 ' + x4.toFixed(2) + ' ' + y4.toFixed(2)
    + ' Z';
}

// Todo 状态分布环图（圆心展示完成率）
function homeRenderTodoDonut(host, legendHost, summary) {
  if (!host || !legendHost) { return; }
  host.replaceChildren();
  legendHost.replaceChildren();

  const open = Number((summary && summary.open) || 0);
  const inProgress = Number((summary && summary.inProgress) || 0);
  const done = Number((summary && summary.done) || 0);
  const total = open + inProgress + done;
  const rate = total > 0 ? Math.round((done / total) * 100) : 0;

  const slices = [
    {label: 'Done', count: done, color: TODO_CHART_COLORS.done},
    {label: 'In Progress', count: inProgress, color: TODO_CHART_COLORS.inProgress},
    {label: 'Open', count: open, color: TODO_CHART_COLORS.open}
  ];

  const svg = svgEl('svg', {
    class: 'chart-svg',
    viewBox: '0 0 120 120',
    role: 'img',
    'aria-label': 'Todo status distribution'
  });

  if (total <= 0) {
    svg.appendChild(svgEl('circle', {
      cx: 60, cy: 60, r: 44,
      fill: 'none', stroke: '#2a2a2e', 'stroke-width': 14
    }));
  } else {
    let angle = -Math.PI / 2;
    for (const slice of slices) {
      if (slice.count <= 0) { continue; }
      const sweep = (slice.count / total) * Math.PI * 2;
      const path = svgEl('path', {
        d: homeDonutArcPath(60, 60, 52, 36, angle, angle + sweep),
        fill: slice.color
      });
      const pct = ((slice.count / total) * 100).toFixed(1) + '%';
      const tip = (evt) => {
        showChartTooltip(evt, 'Todo Status', [
          {label: slice.label, value: formatNumber(slice.count) + ' (' + pct + ')', color: slice.color}
        ]);
      };
      path.addEventListener('mouseenter', tip);
      path.addEventListener('mousemove', tip);
      path.addEventListener('mouseleave', hideChartTooltip);
      svg.appendChild(path);
      angle += sweep;
    }
  }

  svg.appendChild(svgEl('text', {
    x: 60, y: 58, 'text-anchor': 'middle', fill: '#e8e8e8', 'font-size': 18, 'font-weight': 600
  }, rate + '%'));
  svg.appendChild(svgEl('text', {
    x: 60, y: 74, 'text-anchor': 'middle', fill: '#888890', 'font-size': 10
  }, 'done'));

  host.appendChild(svg);

  for (const slice of slices) {
    const row = domEl('div', 'home-donut-legend-row');
    const left = domEl('span', 'home-donut-legend-left');
    const swatch = domEl('span', 'legend-swatch');
    swatch.style.background = slice.color;
    left.appendChild(swatch);
    left.appendChild(domEl('span', '', slice.label));
    row.appendChild(left);
    row.appendChild(domEl('span', 'home-donut-legend-val', formatNumber(slice.count)));
    legendHost.appendChild(row);
  }
}

// Todo P0–P3 优先级横向分布条
function homeRenderTodoPriority(host, priority) {
  if (!host) { return; }
  host.replaceChildren();
  const data = priority || {};
  const rows = [
    {label: 'P0', count: Number(data.p0 || 0), color: TODO_CHART_COLORS.p0},
    {label: 'P1', count: Number(data.p1 || 0), color: TODO_CHART_COLORS.p1},
    {label: 'P2', count: Number(data.p2 || 0), color: TODO_CHART_COLORS.p2},
    {label: 'P3', count: Number(data.p3 || 0), color: TODO_CHART_COLORS.p3}
  ];
  const total = rows.reduce((sum, item) => sum + item.count, 0);

  for (const item of rows) {
    const pct = total > 0 ? (item.count / total) * 100 : 0;
    const row = domEl('div', 'home-prio-row');
    const tag = domEl('span', 'home-prio-tag', item.label);
    tag.style.color = item.color;
    const track = domEl('div', 'home-prio-track');
    const fill = domEl('div', 'home-prio-fill');
    fill.style.width = (item.count > 0 ? Math.max(4, pct) : 0).toFixed(1) + '%';
    fill.style.background = item.color;
    track.appendChild(fill);
    const val = domEl('span', 'home-prio-val', String(item.count));
    row.appendChild(tag);
    row.appendChild(track);
    row.appendChild(val);
    host.appendChild(row);
  }
}

// Settings: MCP 健康分段条、服务器胶囊与 Active Coverage 启用占比条
function homeRenderSettingsVisuals(mcpHost, mcpMetaEl, ratioHost, settings) {
  if (mcpHost) {
    mcpHost.replaceChildren();
    const mcp = (settings && settings.mcp) || {};
    const total = Number(mcp.total || 0);
    const servers = Array.isArray(mcp.servers) ? mcp.servers : [];

    if (mcpMetaEl) {
      if (total <= 0) {
        mcpMetaEl.textContent = '0 configured';
      } else {
        const parts = [Number(mcp.ready || 0) + ' ready'];
        if (Number(mcp.failed || 0) > 0) { parts.push(mcp.failed + ' failed'); }
        if (Number(mcp.needsLogin || 0) > 0) { parts.push(mcp.needsLogin + ' login'); }
        if (Number(mcp.disabled || 0) > 0) { parts.push(mcp.disabled + ' disabled'); }
        mcpMetaEl.textContent = parts.join(' · ');
      }
    }

    if (total <= 0) {
      mcpHost.appendChild(domEl('div', 'chart-empty', 'No MCP servers configured.'));
    } else {
      const segments = [
        {key: 'ready', label: 'Ready', count: Number(mcp.ready || 0), color: '#4ade80'},
        {key: 'starting', label: 'Starting', count: Number(mcp.starting || 0), color: '#38bdf8'},
        {key: 'needs-login', label: 'Needs Login', count: Number(mcp.needsLogin || 0), color: '#facc15'},
        {key: 'failed', label: 'Failed', count: Number(mcp.failed || 0), color: '#f87171'},
        {key: 'disabled', label: 'Disabled', count: Number(mcp.disabled || 0), color: '#6b7280'},
        {key: 'unknown', label: 'Unknown', count: Number(mcp.unknown || 0), color: '#6b7280'}
      ];
      const bar = domEl('div', 'home-health-bar');
      for (const seg of segments) {
        if (seg.count <= 0) { continue; }
        const el = domEl('div', 'home-health-seg ' + seg.key);
        el.style.flex = String(seg.count) + ' 1 0';
        const tip = (evt) => {
          showChartTooltip(evt, 'MCP Health', [
            {label: seg.label, value: seg.count + ' / ' + total, color: seg.color}
          ]);
        };
        el.addEventListener('mouseenter', tip);
        el.addEventListener('mousemove', tip);
        el.addEventListener('mouseleave', hideChartTooltip);
        bar.appendChild(el);
      }
      mcpHost.appendChild(bar);

      const pills = domEl('div', 'home-mcp-pills');
      for (const srv of servers) {
        const cls = String(srv.status || 'unknown').replace('_', '-');
        const pill = domEl('span', 'home-mcp-pill ' + cls);
        pill.appendChild(domEl('span', 'home-mcp-dot ' + cls));
        pill.appendChild(domEl('span', '', srv.name || '(unnamed)'));
        if (srv.scope && srv.scope !== 'user') {
          pill.appendChild(domEl('span', 'home-mcp-scope', srv.scope));
        }
        pill.title = (srv.name || '') + ' (' + (srv.scope || 'user') + ') · ' + String(srv.status || 'unknown').replace('_', ' ');
        pills.appendChild(pill);
      }
      mcpHost.appendChild(pills);
    }
  }

  if (ratioHost) {
    ratioHost.replaceChildren();
    const prov = (settings && settings.providers) || {};
    const skills = (settings && settings.skills) || {};
    const mcp = (settings && settings.mcp) || {};
    const metrics = [
      {
        name: 'Providers enabled',
        value: Number(prov.enabled || 0),
        total: Number(prov.total || 0),
        cls: 'providers'
      },
      {
        name: 'Skills enabled',
        value: Number(skills.enabled || 0),
        total: Number(skills.total || 0),
        cls: 'skills'
      },
      {
        name: 'MCP servers ready',
        value: Number(mcp.ready || 0),
        total: Number(mcp.enabled || 0),
        cls: 'mcp'
      }
    ];
    for (const metric of metrics) {
      const pct = metric.total > 0 ? Math.min(100, (metric.value / metric.total) * 100) : 0;
      const row = domEl('div', 'home-ratio-row');
      const head = domEl('div', 'home-ratio-head');
      head.appendChild(domEl('span', 'home-ratio-name', metric.name));
      head.appendChild(domEl('span', 'home-ratio-val', metric.value + ' / ' + metric.total));
      const track = domEl('div', 'home-ratio-track');
      const fill = domEl('div', 'home-ratio-fill ' + metric.cls);
      fill.style.width = (metric.value > 0 ? Math.max(4, pct) : 0).toFixed(1) + '%';
      track.appendChild(fill);
      row.appendChild(head);
      row.appendChild(track);
      ratioHost.appendChild(row);
    }
  }
}

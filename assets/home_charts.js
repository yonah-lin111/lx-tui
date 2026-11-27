// ===== Home Dashboard: 52-week activity heatmap =====
// 依赖 web.js（domEl）与 usage_charts.js（CHART_COLORS、svgEl、formatCompact、
// formatNumber、formatUsd、showChartTooltip、hideChartTooltip）。顶层符号统一使用 HOME_ / home 前缀。

const HOME_MONTH_LABELS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const HOME_WEEKDAY_LABELS = [
  {row: 0, text: 'Mon'},
  {row: 2, text: 'Wed'},
  {row: 4, text: 'Fri'}
];

function homeParseDateKey(key) {
  const text = String(key || '');
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
  if (!match) { return null; }
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const date = new Date(year, month - 1, day);
  if (
    date.getFullYear() !== year ||
    date.getMonth() !== month - 1 ||
    date.getDate() !== day
  ) {
    return null;
  }
  return date;
}

function homeDateKeyOf(date) {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  return y + '-' + m + '-' + d;
}

function homeAddDays(date, delta) {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + delta);
}

function homeFormatLongDate(key) {
  const date = homeParseDateKey(key);
  if (!date) { return key || ''; }
  const locale = getWebLang() === 'zh' ? 'zh-CN' : 'en-US';
  return date.toLocaleDateString(locale, {weekday: 'short', month: 'short', day: 'numeric', year: 'numeric'});
}

// 分位数 5 级分档：活跃天不足 4 天时退化为按最大值均分，避免整图同色。
function homeComputeHeatThresholds(values) {
  const positives = values.filter((value) => value > 0).sort((a, b) => a - b);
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

function homeEmptyDay(key) {
  return {
    date: key,
    requestCount: 0,
    inputTokens: 0,
    outputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    totalTokens: 0,
    totalCostUsd: null
  };
}

// 7 行 Mon–Sun × 53 列全宽热力图（cell=20, gap=5）。
function homeRenderHeatmap(host, heatmap, metric, onSelectDay) {
  if (!host) { return; }
  if (typeof hideChartTooltip === 'function') { hideChartTooltip(); }
  host.replaceChildren();
  if (!heatmap || heatmap.error) {
    host.appendChild(domEl('div', 'home-card-note error', (heatmap && heatmap.error) || t('Heatmap unavailable.')));
    return;
  }

  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const endDate = homeParseDateKey(heatmap.endDate) || today;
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

  // 对齐到 startDate 所在周的周一（Mon=0 .. Sun=6）；使用 UTC 差值避免跨夏令时偏差。
  const startDow = (startDate.getDay() + 6) % 7;
  const gridStart = homeAddDays(startDate, -startDow);
  const endUtc = Date.UTC(endDate.getFullYear(), endDate.getMonth(), endDate.getDate());
  const gridStartUtc = Date.UTC(gridStart.getFullYear(), gridStart.getMonth(), gridStart.getDate());
  const totalDays = Math.round((endUtc - gridStartUtc) / 86400000) + 1;
  const cols = Math.max(1, Math.ceil(totalDays / 7));

  const cell = 20;
  const gap = 5;
  const step = cell + gap;
  const leftPad = 36;
  const topPad = 22;
  const width = leftPad + cols * step + 4;
  const height = topPad + 7 * step + 4;
  const cellRadius = document.documentElement.dataset.theme === 'glass' ? 4 : 0;

  const svg = svgEl('svg', {
    class: 'home-heatmap-svg',
    viewBox: '0 0 ' + width + ' ' + height,
    role: 'img',
    'aria-label': t('Activity heatmap for the last 365 days')
  });

  for (const label of HOME_WEEKDAY_LABELS) {
    svg.appendChild(svgEl('text', {
      x: leftPad - 10,
      y: topPad + label.row * step + cell - 5,
      'text-anchor': 'end',
      class: 'home-heat-axis',
      'font-size': 11
    }, t(label.text)));
  }

  let lastMonthCol = -4;
  for (let col = 0; col < cols; col += 1) {
    let monthShown = false;
    for (let row = 0; row < 7; row += 1) {
      const date = homeAddDays(gridStart, col * 7 + row);
      const key = homeDateKeyOf(date);
      if (key < startKey || key > endKey) { continue; }

      if (!monthShown && (date.getDate() === 1 || (col === 0 && row === startDow))) {
        if (col - lastMonthCol >= 2) {
          svg.appendChild(svgEl('text', {
            x: leftPad + col * step,
            y: 13,
            class: 'home-heat-axis',
            'font-size': 11
          }, t(HOME_MONTH_LABELS[date.getMonth()])));
          lastMonthCol = col;
          monthShown = true;
        }
      }

      const day = byDate.get(key) || homeEmptyDay(key);
      const value = metric === 'requests' ? Number(day.requestCount || 0) : Number(day.totalTokens || 0);
      const level = homeHeatLevel(value, thresholds);
      const active = Number(day.requestCount || 0) > 0 || Number(day.totalTokens || 0) > 0;

      const attrs = {
        x: leftPad + col * step,
        y: topPad + row * step,
        width: cell,
        height: cell,
        rx: cellRadius,
        ry: cellRadius,
        class: 'home-heat-cell lv-' + level + (active ? ' clickable' : '')
      };
      if (active) {
        attrs.tabindex = '0';
        attrs.role = 'button';
        attrs['aria-label'] = tf('{date}: {tokens} tokens, {requests} requests', {
          date: homeFormatLongDate(key),
          tokens: formatCompact(day.totalTokens),
          requests: formatNumber(day.requestCount)
        });
      }
      const rect = svgEl('rect', attrs);

      const showTip = (evt) => {
        const rows = [
          {label: t('Tokens'), value: formatNumber(day.totalTokens || 0), color: 'var(--home-heat-4)'},
          {label: t('Requests'), value: formatNumber(day.requestCount || 0), color: CHART_COLORS.requests},
          {label: t('Cost'), value: day.totalCostUsd != null ? formatUsd(day.totalCostUsd) : '--', color: CHART_COLORS.cost}
        ];
        if (active) { rows.push({label: t('Action'), value: t('Click to inspect')}); }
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

// ===== 外部 Agent CLI 与 Hybrid ACP 适配器安装管理视图 =====
// 依赖 web.js（domEl/showToast）、i18n.js（t/tf/onWebLangChange）与 settings.js（api）。

let agentsState = null;
let agentsJobsById = {};
let agentsRemoteAutoChecked = false;
let agentsRemoteChecking = false;
let agentsRemoteError = '';
let agentsPollTimer = null;
let agentsPollingInFlight = false;
let agentsSnapshotSeq = 0;
const agentsPendingTargets = {};
const agentsToastedJobIds = {};
let agentsLangRegistered = false;

function agentsEnsureLangHook() {
  if (agentsLangRegistered || typeof onWebLangChange !== 'function') { return; }
  agentsLangRegistered = true;
  onWebLangChange(() => {
    if (agentsState) {
      renderAgentsCards();
      renderAgentsCheckStatus();
    }
  });
}

function agentsSetCheckStatusText(text, tone) {
  const el = document.getElementById('agents-check-status');
  if (!el) { return; }
  el.replaceChildren();
  if (!text) { return; }
  if (tone === 'checking') {
    const spinner = domEl('span', 'status-spinner');
    spinner.setAttribute('aria-hidden', 'true');
    el.appendChild(spinner);
  }
  const span = domEl('span', tone ? ('agents-status-' + tone) : '', text);
  el.appendChild(span);
}

function agentsFormatCheckedTime(ms) {
  const date = new Date(ms);
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  const ss = String(date.getSeconds()).padStart(2, '0');
  return tf('Checked {time}', {time: hh + ':' + mm + ':' + ss});
}

function renderAgentsCheckStatus() {
  const btn = document.getElementById('agents-check-btn');
  if (btn) { btn.disabled = agentsRemoteChecking; }
  if (agentsRemoteChecking) {
    // 已有检查时间时保留原时间文案只转 spinner，遵循 html-assets.md 约束。
    const text = (agentsState && agentsState.checkedAtMs)
      ? agentsFormatCheckedTime(agentsState.checkedAtMs)
      : t('Checking updates…');
    agentsSetCheckStatusText(text, 'checking');
    return;
  }
  if (agentsRemoteError) {
    agentsSetCheckStatusText(tf('Update check failed: {msg}', {msg: agentsRemoteError}), 'error');
    return;
  }
  if (agentsState && agentsState.checkedAtMs) {
    agentsSetCheckStatusText(agentsFormatCheckedTime(agentsState.checkedAtMs), 'ok');
    return;
  }
  agentsSetCheckStatusText('', '');
}

function agentsRenderSkeleton() {
  const list = document.getElementById('agents-list');
  if (!list) { return; }
  list.replaceChildren();
  for (let i = 0; i < 4; i++) {
    const card = domEl('div', 'agent-card agent-card-skeleton');
    const s1 = domEl('div', 'skeleton');
    s1.style.height = '18px';
    s1.style.width = '40%';
    const s2 = domEl('div', 'skeleton');
    s2.style.height = '14px';
    s2.style.width = '75%';
    const s3 = domEl('div', 'skeleton');
    s3.style.height = '44px';
    s3.style.width = '100%';
    card.appendChild(s1);
    card.appendChild(s2);
    card.appendChild(s3);
    list.appendChild(card);
  }
}

async function loadAgents(forceRemoteCheck) {
  agentsEnsureLangHook();
  if (!agentsState) {
    agentsRenderSkeleton();
  }
  const seq = ++agentsSnapshotSeq;
  try {
    const data = await api('/api/agents');
    if (seq < agentsSnapshotSeq) { return; }
    const prevChecked = agentsState ? agentsState.checkedAtMs : null;
    agentsState = {
      agents: Array.isArray(data && data.agents) ? data.agents : [],
      checkedAtMs: prevChecked
    };
    if (Array.isArray(data && data.jobs)) {
      for (const job of data.jobs) {
        if (job && job.id) {
          agentsJobsById[job.id] = job;
          if (job.status !== 'running') {
            agentsToastedJobIds[job.id] = true;
          }
        }
      }
    }
    renderAgentsCards();
    renderAgentsCheckStatus();
    ensureAgentJobsPolling();
  } catch (err) {
    const msg = (err && err.message) || String(err || 'error');
    showToast(tf('Failed to load agents: {msg}', {msg}), 'error');
    return;
  }

  if (!agentsRemoteAutoChecked || forceRemoteCheck) {
    void triggerAgentsRemoteCheck(Boolean(forceRemoteCheck));
  }
}

async function triggerAgentsRemoteCheck(force) {
  if (agentsRemoteChecking) { return; }
  agentsRemoteChecking = true;
  agentsRemoteError = '';
  const seqAtStart = agentsSnapshotSeq;
  renderAgentsCheckStatus();
  try {
    const data = await api('/api/agents/check-updates', {
      method: 'POST',
      body: JSON.stringify({force: Boolean(force)})
    });
    agentsRemoteAutoChecked = true;
    agentsRemoteChecking = false;
    if (agentsState && Array.isArray(data && data.agents)) {
      agentsState.checkedAtMs = data.checkedAtMs || Date.now();
      if (seqAtStart === agentsSnapshotSeq) {
        agentsState.agents = data.agents;
        renderAgentsCards();
      } else {
        // 期间已有安装任务更新过卡片快照：重新拉取最新本机+远端融合态，避免旧响应倒覆。
        void loadAgents(false);
      }
    }
    renderAgentsCheckStatus();
  } catch (err) {
    agentsRemoteAutoChecked = true;
    agentsRemoteChecking = false;
    agentsRemoteError = (err && err.message) || String(err || 'error');
    renderAgentsCheckStatus();
  }
}

async function startAgentAction(targetId, action) {
  if (agentsPendingTargets[targetId]) { return; }
  agentsPendingTargets[targetId] = true;
  renderAgentsCards();
  try {
    const data = await api('/api/agents/action', {
      method: 'POST',
      body: JSON.stringify({target: targetId, action})
    });
    if (data && data.job && data.job.id) {
      agentsSnapshotSeq += 1;
      agentsJobsById[data.job.id] = data.job;
      agentsMarkTargetJob(targetId, data.job.id);
      renderAgentsCards();
      ensureAgentJobsPolling();
    }
  } catch (err) {
    const msg = (err && err.message) || String(err || 'error');
    showToast(tf('Failed to start agent task: {msg}', {msg}), 'error');
  } finally {
    delete agentsPendingTargets[targetId];
    renderAgentsCards();
  }
}

function agentsTargetDisplayName(targetId) {
  if (agentsState && Array.isArray(agentsState.agents)) {
    for (const card of agentsState.agents) {
      if (card.cli && card.cli.targetId === targetId && card.cli.label) {
        return t(card.cli.label);
      }
      if (card.adapter && card.adapter.targetId === targetId && card.adapter.label) {
        return t(card.adapter.label);
      }
    }
  }
  return targetId;
}

function agentsEmitTerminalToast(job) {
  if (!job || !job.id || job.status === 'running' || agentsToastedJobIds[job.id]) {
    return;
  }
  agentsToastedJobIds[job.id] = true;
  const target = agentsTargetDisplayName(job.targetId);
  if (job.status === 'succeeded') {
    showToast(tf('{target} finished successfully', {target}), 'ok');
  } else if (job.status === 'failed') {
    showToast(tf('{target} failed: {msg}', {
      target,
      msg: job.error || 'error'
    }), 'error');
  } else if (job.status === 'cancelled') {
    showToast(tf('{target} cancelled', {target}), 'warn');
  }
}

function agentsMarkTargetJob(targetId, jobId) {
  if (!agentsState || !Array.isArray(agentsState.agents)) { return; }
  for (const card of agentsState.agents) {
    if (card.cli && card.cli.targetId === targetId) {
      card.cli.activeJobId = jobId;
    }
    if (card.adapter && card.adapter.targetId === targetId) {
      card.adapter.activeJobId = jobId;
    }
  }
}

async function cancelAgentJob(jobId) {
  try {
    const data = await api('/api/agents/jobs/' + encodeURIComponent(jobId) + '/cancel', {
      method: 'POST',
      body: '{}'
    });
    if (data && data.job && data.job.id) {
      agentsJobsById[data.job.id] = data.job;
      renderAgentsCards();
      if (data.job.status !== 'running') {
        agentsEmitTerminalToast(data.job);
        ensureAgentJobsPolling();
        void loadAgents(false);
      }
    }
  } catch (err) {
    const msg = (err && err.message) || String(err || 'error');
    showToast(tf('Failed to cancel task: {msg}', {msg}), 'error');
  }
}

function agentsRunningJobIds() {
  const ids = [];
  for (const id of Object.keys(agentsJobsById)) {
    if (agentsJobsById[id] && agentsJobsById[id].status === 'running') {
      ids.push(id);
    }
  }
  return ids;
}

function stopAgentsPolling() {
  if (agentsPollTimer !== null) {
    clearInterval(agentsPollTimer);
    agentsPollTimer = null;
  }
}

function ensureAgentJobsPolling() {
  if (agentsRunningJobIds().length === 0) {
    stopAgentsPolling();
    return;
  }
  if (agentsPollTimer !== null) { return; }
  agentsPollTimer = setInterval(() => pollActiveAgentJobs(), 1000);
}

async function pollActiveAgentJobs() {
  if (agentsPollingInFlight) { return; }
  const running = agentsRunningJobIds();
  if (running.length === 0) {
    ensureAgentJobsPolling();
    return;
  }
  agentsPollingInFlight = true;
  let anyChanged = false;
  try {
    for (const jobId of running) {
      try {
        const data = await api('/api/agents/jobs/' + encodeURIComponent(jobId));
        if (!data || !data.job) { continue; }
        agentsJobsById[jobId] = data.job;
        anyChanged = true;
        if (Array.isArray(data.agents) && agentsState) {
          agentsSnapshotSeq += 1;
          agentsState.agents = data.agents;
        }
        if (data.job.status !== 'running') {
          agentsEmitTerminalToast(data.job);
        }
      } catch (_err) {
        // 单次轮询失败时保持等待下一秒重试，不中断任务展示。
      }
    }
    if (anyChanged) {
      renderAgentsCards();
    }
  } finally {
    agentsPollingInFlight = false;
    ensureAgentJobsPolling();
  }
}

function agentsLatestJobForCard(card) {
  const targets = [card.cli && card.cli.targetId];
  if (card.adapter && card.adapter.targetId) {
    targets.push(card.adapter.targetId);
  }
  let best = null;
  for (const id of Object.keys(agentsJobsById)) {
    const job = agentsJobsById[id];
    if (!job || !targets.includes(job.targetId)) { continue; }
    if (!best || (job.startedAtMs || 0) > (best.startedAtMs || 0)) {
      best = job;
    }
  }
  return best;
}

function renderAgentsCards() {
  const list = document.getElementById('agents-list');
  if (!list || !agentsState) { return; }
  list.replaceChildren();
  for (const card of agentsState.agents) {
    list.appendChild(buildAgentCardElement(card));
  }
  if (typeof list.querySelectorAll === 'function') {
    for (const logEl of list.querySelectorAll('.agent-job-log')) {
      logEl.scrollTop = logEl.scrollHeight;
    }
  }
}

function buildAgentCardElement(card) {
  const root = domEl('article', 'agent-card');

  const head = domEl('div', 'agent-card-head');
  const titleWrap = domEl('div', 'agent-card-title-wrap');
  const title = domEl('h3', 'agent-card-title', card.displayName);
  const modePill = domEl(
    'span',
    'agent-pill ' + (card.acpMode === 'native' ? 'native' : 'adapter'),
    card.acpMode === 'native' ? t('Native ACP') : t('External ACP Adapter')
  );
  titleWrap.appendChild(title);
  titleWrap.appendChild(modePill);

  let badgeClass = 'agent-badge ';
  let badgeText = '';
  if (card.hybridReady) {
    badgeClass += 'ready';
    badgeText = t('Hybrid Ready');
  } else if (card.cli && card.cli.installed && card.acpMode === 'adapter') {
    badgeClass += 'missing';
    badgeText = t('ACP Adapter Missing');
  } else {
    badgeClass += 'missing';
    badgeText = t('Not Installed');
  }
  const badge = domEl('span', badgeClass, badgeText);
  head.appendChild(titleWrap);
  head.appendChild(badge);
  root.appendChild(head);

  const acpBox = domEl('div', 'agent-acp-box');
  const acpRow = domEl('div', 'agent-acp-row');
  acpRow.appendChild(domEl('span', 'agent-acp-key', t('ACP Type')));
  acpRow.appendChild(
    domEl(
      'code',
      'agent-acp-type',
      t(card.acpTypeLabel || (card.acpMode === 'native' ? 'Built-in ACP' : 'ACP Adapter Required'))
    )
  );
  acpBox.appendChild(acpRow);
  if (card.acpTypeDetail) {
    acpBox.appendChild(domEl('div', 'agent-acp-detail', t(card.acpTypeDetail)));
  }
  root.appendChild(acpBox);

  if (card.cli) {
    root.appendChild(buildComponentRowElement(card.cli));
  }
  if (card.adapter) {
    root.appendChild(buildComponentRowElement(card.adapter));
  }

  const job = agentsLatestJobForCard(card);
  if (job) {
    root.appendChild(buildAgentJobPanel(job));
  }
  return root;
}

function buildComponentRowElement(comp) {
  const row = domEl('div', 'agent-component-row');

  const info = domEl('div', 'agent-component-info');
  const line1 = domEl('div', 'agent-component-head');
  line1.appendChild(domEl('span', 'agent-component-name', t(comp.label)));

  if (comp.installed) {
    line1.appendChild(
      domEl(
        'span',
        'agent-ver current',
        comp.currentVersion ? ('v' + comp.currentVersion) : t('Installed')
      )
    );
  } else {
    line1.appendChild(domEl('span', 'agent-ver missing', t('Not installed')));
  }

  if (comp.remoteStatus === 'ok' && comp.latestVersion) {
    if (comp.updateAvailable) {
      line1.appendChild(
        domEl('span', 'agent-ver update', tf('Update v{ver}', {ver: comp.latestVersion}))
      );
    } else if (comp.installed) {
      line1.appendChild(domEl('span', 'agent-ver latest', t('Up to date')));
    } else {
      line1.appendChild(
        domEl('span', 'agent-ver latest', tf('Latest v{ver}', {ver: comp.latestVersion}))
      );
    }
  } else if (comp.remoteStatus === 'cli_managed') {
    line1.appendChild(domEl('span', 'agent-ver muted', t('Self-managed via CLI')));
  } else if (comp.remoteStatus === 'error' && comp.remoteError) {
    line1.appendChild(domEl('span', 'agent-ver warn', comp.remoteError));
  }
  info.appendChild(line1);

  if (comp.binaryPath) {
    const metaText = comp.installSource
      ? (comp.binaryPath + ' · ' + comp.installSource)
      : comp.binaryPath;
    info.appendChild(domEl('div', 'agent-component-path', metaText));
  }

  const actionKind = comp.installed ? 'update' : 'install';
  const cmdText = comp.installed ? comp.updateCommand : comp.installCommand;
  const cmdLine = domEl('div', 'agent-cmd-wrap');
  cmdLine.appendChild(domEl('code', 'agent-cmd-preview', cmdText));
  info.appendChild(cmdLine);

  const actions = domEl('div', 'agent-component-actions');
  const activeJob = comp.activeJobId ? agentsJobsById[comp.activeJobId] : null;
  const isRunning = !!(activeJob && activeJob.status === 'running');
  const isPending = !!agentsPendingTargets[comp.targetId];
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = (!comp.installed || comp.updateAvailable) ? 'primary' : 'ghost';
  btn.disabled = isRunning || isPending;
  btn.textContent = (isRunning || isPending)
    ? t('Running…')
    : (comp.installed ? t('Update') : t('Install'));
  btn.addEventListener('click', () => {
    void startAgentAction(comp.targetId, actionKind);
  });
  actions.appendChild(btn);

  row.appendChild(info);
  row.appendChild(actions);
  return row;
}

function buildAgentJobPanel(job) {
  const panel = domEl('div', 'agent-job-panel');
  const head = domEl('div', 'agent-job-head');
  const secs = Math.max(0, Math.round((job.elapsedMs || 0) / 1000));
  const statusLabel = job.status === 'running'
    ? tf('Running ({secs}s)', {secs})
    : (job.status === 'succeeded'
      ? tf('Succeeded ({secs}s)', {secs})
      : (job.status === 'cancelled'
        ? tf('Cancelled ({secs}s)', {secs})
        : tf('Failed ({secs}s)', {secs})));
  head.appendChild(domEl('span', 'agent-job-status ' + job.status, statusLabel));
  head.appendChild(domEl('span', 'agent-job-target', job.targetId));

  if (job.status === 'running') {
    const cancelBtn = document.createElement('button');
    cancelBtn.type = 'button';
    cancelBtn.className = 'danger';
    cancelBtn.textContent = t('Cancel');
    cancelBtn.addEventListener('click', () => { void cancelAgentJob(job.id); });
    head.appendChild(cancelBtn);
  }
  panel.appendChild(head);

  const pre = domEl(
    'pre',
    'agent-job-log',
    Array.isArray(job.logLines) ? job.logLines.join('\n') : ''
  );
  panel.appendChild(pre);
  return panel;
}

// ===== Model Card & Pricing / Modalities / Thinking Variants =====
// 从 settings_models.js 拆出的模型卡片渲染、单价（Pricing）、模态与思考等级编辑组件。
// 在 web.html 中先于 settings_models.js 加载，与 settings_models.js / settings_connect.js 共享全局作用域。

const INPUT_MODALITIES = ['text', 'image', 'audio', 'video', 'pdf'];
const OUTPUT_MODALITIES = ['text', 'image', 'audio', 'video'];
const VARIANT_PRESETS = {
  openai: {low: {reasoningEffort: 'low'}, medium: {reasoningEffort: 'medium'}, high: {reasoningEffort: 'high'}},
  openrouter: {low: {reasoning: {effort: 'low'}}, medium: {reasoning: {effort: 'medium'}}, high: {reasoning: {effort: 'high'}}},
  anthropic: {low: {thinkingBudget: 4096}, high: {thinkingBudget: 16000}, max: {thinkingBudget: 32000}},
  reasoning_effort: {low: {reasoning_effort: 'low'}, medium: {reasoning_effort: 'medium'}, high: {reasoning_effort: 'high'}}
};

const expandedModels = new Set();

function normalizePricingField(value) {
  if (value === null || value === undefined || value === '') { return ''; }
  const text = String(value).trim();
  if (!text) { return ''; }
  const num = Number(text);
  return Number.isFinite(num) && num >= 0 ? text : '';
}

function normalizePricingTiers(rawTiers) {
  if (!Array.isArray(rawTiers)) { return []; }
  const out = [];
  for (const item of rawTiers) {
    if (!item || typeof item !== 'object') { continue; }
    const gt = Number(item.contextGt !== undefined ? item.contextGt : item.context_gt);
    if (!Number.isFinite(gt) || gt < 0) { continue; }
    const tier = { contextGt: Math.floor(gt) };
    const map = [
      ['input', item.input],
      ['output', item.output],
      ['cacheRead', item.cacheRead !== undefined ? item.cacheRead : item.cache_read],
      ['cacheWrite', item.cacheWrite !== undefined ? item.cacheWrite : item.cache_write]
    ];
    let hasAny = false;
    for (const [k, v] of map) {
      if (v === null || v === undefined || v === '') { continue; }
      const n = Number(v);
      if (Number.isFinite(n) && n >= 0) {
        tier[k] = n;
        hasAny = true;
      }
    }
    if (hasAny) { out.push(tier); }
  }
  out.sort((a, b) => a.contextGt - b.contextGt);
  return out;
}

function normalizePricing(raw) {
  const src = raw && typeof raw === 'object' ? raw : {};
  const cacheRead = src.cacheRead !== undefined ? src.cacheRead : src.cache_read;
  const cacheWrite = src.cacheWrite !== undefined ? src.cacheWrite : src.cache_write;
  return {
    input: normalizePricingField(src.input),
    output: normalizePricingField(src.output),
    cacheRead: normalizePricingField(cacheRead),
    cacheWrite: normalizePricingField(cacheWrite),
    tiers: normalizePricingTiers(src.tiers)
  };
}

// 序列化模型单价：4 个字段全空且无分档时返回 null（通过三态语义显式清除后端旧单价），
// 任一字段非空时校验为非负有限数并组装 { input?, output?, cacheRead?, cacheWrite?, tiers? }。
function serializePricing(pricing, modelId) {
  const src = pricing && typeof pricing === 'object' ? pricing : {};
  const fields = [
    ['input', 'Input price'],
    ['output', 'Output price'],
    ['cacheRead', 'Cache read price'],
    ['cacheWrite', 'Cache write price']
  ];
  const out = {};
  let hasAny = false;
  for (const [key, label] of fields) {
    const raw = String(src[key] === undefined || src[key] === null ? '' : src[key]).trim();
    if (!raw) { continue; }
    const num = Number(raw);
    if (!Number.isFinite(num) || num < 0) {
      throw new Error(tf('{field} must be a non-negative number for model {model}', {
        field: t(label),
        model: modelId || t('model')
      }));
    }
    out[key] = num;
    hasAny = true;
  }
  const tiers = normalizePricingTiers(src.tiers);
  if (tiers.length > 0) {
    out.tiers = tiers;
    hasAny = true;
  }
  return hasAny ? out : null;
}

function formatTierThreshold(tokens) {
  if (tokens >= 1000000 && tokens % 1000000 === 0) { return (tokens / 1000000) + 'M'; }
  if (tokens >= 1000) { return Math.round(tokens / 1000) + 'k'; }
  return String(tokens);
}

function formatPricingBadge(pricing) {
  if (!pricing || typeof pricing !== 'object') { return ''; }
  const hasIn = pricing.input !== '' && pricing.input !== undefined && pricing.input !== null;
  const hasOut = pricing.output !== '' && pricing.output !== undefined && pricing.output !== null;
  if (!hasIn && !hasOut) { return ''; }
  const inNum = hasIn ? Number(pricing.input) : 0;
  const outNum = hasOut ? Number(pricing.output) : 0;
  if (!Number.isFinite(inNum) || !Number.isFinite(outNum)) { return ''; }
  const tiers = Array.isArray(pricing.tiers) ? pricing.tiers : [];
  if (inNum === 0 && outNum === 0 && tiers.length === 0) {
    return t('Free');
  }
  let text = '$' + inNum + ' / $' + outNum;
  if (tiers.length > 0) {
    text += ' · >' + formatTierThreshold(tiers[0].contextGt);
  }
  return text;
}

function normalizedModalities(value) {
  const input = value && Array.isArray(value.input) ? value.input.filter((item) => INPUT_MODALITIES.includes(item)) : ['text'];
  const output = value && Array.isArray(value.output) ? value.output.filter((item) => OUTPUT_MODALITIES.includes(item)) : ['text'];
  return {input: input, output: output};
}

function draftModels(models) {
  return (models || []).map((model) => ({
    id: model.id,
    name: model.name,
    transport: model.transport || null,
    context: model.limit ? String(model.limit.context) : '',
    output: model.limit ? String(model.limit.output) : '',
    pricing: normalizePricing(model.pricing),
    variant: model.variant || null,
    variantRows: Object.entries(model.variants || {}).map(([key, value]) => ({key: key, text: JSON.stringify(value)})),
    modalities: normalizedModalities(model.modalities)
  }));
}

function normalizeModels(raw) {
  return draftModels(raw);
}

function addModel() {
  const provider = currentProvider();
  if (!provider) { return; }
  const id = 'model-' + suffix();
  provider.models.push({
    id: id,
    name: t('New Model'),
    transport: null,
    context: '',
    output: '',
    pricing: normalizePricing(null),
    variant: null,
    variantRows: [],
    modalities: {input: ['text'], output: ['text']}
  });
  markModelsDirty();
  renderModelList();
  renderDefaultModel();
}

function duplicateModel(provider, model) {
  const copy = JSON.parse(JSON.stringify(model));
  copy.id = (model.id || 'model') + '-copy-' + suffix();
  copy.name = tf('{name} copy', {name: model.name || model.id});
  copy.pricing = normalizePricing(copy.pricing);
  const index = provider.models.indexOf(model);
  provider.models.splice(index + 1, 0, copy);
  markModelsDirty();
  renderModelList();
  renderDefaultModel();
}

function removeModel(provider, model) {
  const index = provider.models.indexOf(model);
  if (index >= 0) { provider.models.splice(index, 1); }
  if (modelsDraft.defaultModel && modelsDraft.defaultModel.provider === provider.id && modelsDraft.defaultModel.model === model.id) {
    modelsDraft.defaultModel = null;
    showToast(t('Default model cleared'), 'info');
  }
  if (modelsDraft.titleSummary && modelsDraft.titleSummary.provider === provider.id && modelsDraft.titleSummary.model === model.id) {
    modelsDraft.titleSummary = null;
    showToast(t('Title model cleared'), 'info');
  }
  if (modelsDraft.recapSummary && modelsDraft.recapSummary.provider === provider.id && modelsDraft.recapSummary.model === model.id) {
    modelsDraft.recapSummary = null;
    showToast(t('Recap model cleared'), 'info');
  }
  markModelsDirty();
  renderModelList();
  renderDefaultModel();
}

function labeledInput(captionText, value, onInput, placeholder) {
  const wrap = domEl('div');
  wrap.appendChild(domEl('label', null, captionText));
  const input = document.createElement('input');
  input.type = 'text';
  input.value = value === null || value === undefined ? '' : value;
  if (placeholder) { input.placeholder = placeholder; }
  input.oninput = () => onInput(input.value);
  wrap.appendChild(input);
  return {wrap: wrap, input: input};
}

// select 菜单挂在 document.body 上，重绘或清空卡片容器前必须先销毁实例。
function destroySelectsAndClear(container) {
  if (!container) { return; }
  for (const selectHost of container.querySelectorAll('.select-host')) {
    if (selectHost._selectInstance) { selectHost._selectInstance.destroy(); }
  }
  container.replaceChildren();
}

function renderModelList() {
  const list = document.getElementById('model-list');
  destroySelectsAndClear(list);
  const provider = currentProvider();
  if (!provider || provider.models.length === 0) {
    list.appendChild(domEl('p', 'nav-empty', t('No models yet.')));
    return;
  }
  for (const model of provider.models) {
    list.appendChild(modelCard(provider, model));
  }
}

function modelCard(provider, model) {
  if (!model.pricing || typeof model.pricing !== 'object') {
    model.pricing = normalizePricing(null);
  }
  let key = provider.key + '\u0000' + model.id;
  const card = domEl('div', 'model-card');
  const head = domEl('div', 'model-head');
  const idField = labeledInput(t('Model ID'), model.id, (value) => {
    const nextKey = provider.key + '\u0000' + value;
    if (expandedModels.has(key)) {
      expandedModels.delete(key);
      expandedModels.add(nextKey);
    }
    key = nextKey;
    model.id = value;
    markModelsDirty();
  });
  idField.input.addEventListener('change', () => { renderDefaultModel(); });
  const nameField = labeledInput(t('Display name'), model.name, (value) => { model.name = value; markModelsDirty(); });
  nameField.input.addEventListener('change', () => { renderProviders(); renderDefaultModel(); });
  const tools = domEl('div', 'model-tools');
  const priceBadgeText = formatPricingBadge(model.pricing);
  if (priceBadgeText) {
    const badge = domEl('span', 'pill muted model-pricing-badge', priceBadgeText);
    tools.appendChild(badge);
  }
  const expanded = expandedModels.has(key);
  const advanced = domEl('button', 'ghost', t(expanded ? 'Hide' : 'Advanced'));
  advanced.type = 'button';
  const more = domEl('div', 'model-more' + (expanded ? '' : ' hidden'));
  advanced.onclick = () => {
    if (expandedModels.has(key)) { expandedModels.delete(key); } else { expandedModels.add(key); }
    const isOpen = expandedModels.has(key);
    advanced.textContent = t(isOpen ? 'Hide' : 'Advanced');
    more.classList.toggle('hidden', !isOpen);
  };
  const dup = domEl('button', 'ghost', t('Duplicate'));
  dup.type = 'button';
  dup.onclick = () => duplicateModel(provider, model);
  const remove = domEl('button', 'danger', t('Remove'));
  remove.type = 'button';
  remove.onclick = () => removeModel(provider, model);
  tools.appendChild(advanced);
  tools.appendChild(dup);
  tools.appendChild(remove);
  head.appendChild(idField.wrap);
  head.appendChild(nameField.wrap);
  head.appendChild(tools);
  card.appendChild(head);

  const grid = domEl('div', 'model-grid-3');
  const contextField = labeledInput(t('Context'), model.context, (value) => { model.context = value; markModelsDirty(); });
  const outputField = labeledInput(t('Output'), model.output, (value) => { model.output = value; markModelsDirty(); });
  const transportWrap = domEl('div');
  transportWrap.appendChild(domEl('label', null, t('Transport')));
  const transportHost = domEl('div', 'select-host');
  transportWrap.appendChild(transportHost);
  grid.appendChild(contextField.wrap);
  grid.appendChild(outputField.wrap);
  grid.appendChild(transportWrap);
  more.appendChild(grid);
  createSelect(transportHost, {
    ariaLabel: t('Model transport'),
    value: model.transport || '',
    options: [
      {value: '', label: t('(inherit)')},
      {value: 'openai', label: 'openai'},
      {value: 'openai-compatible', label: 'openai-compatible'},
      {value: 'openai-responses', label: 'openai-responses'},
      {value: 'anthropic', label: 'anthropic'},
      {value: 'google', label: 'google'}
    ],
    onChange: (value) => { model.transport = value || null; markModelsDirty(); }
  });
  more.appendChild(pricingSection(model));
  more.appendChild(modalitySection(model));
  more.appendChild(thinkingSection(model));
  card.appendChild(more);
  return card;
}

function pricingSection(model) {
  if (!model.pricing || typeof model.pricing !== 'object') {
    model.pricing = normalizePricing(null);
  }
  const section = domEl('div', 'model-sub');
  const titleRow = domEl('div', 'sub-title');
  titleRow.textContent = t('Pricing (USD / 1M tokens)');
  const tiers = Array.isArray(model.pricing.tiers) ? model.pricing.tiers : [];
  for (const tier of tiers) {
    const parts = [];
    if (tier.input !== undefined) { parts.push('$' + tier.input); }
    if (tier.output !== undefined) { parts.push('$' + tier.output); }
    const detail = parts.length > 0 ? ': ' + parts.join(' / ') : '';
    const tierBadge = domEl(
      'span',
      'pill muted model-pricing-tier-badge',
      '>' + formatTierThreshold(tier.contextGt) + ' ' + t('tier') + detail
    );
    tierBadge.style.marginLeft = '8px';
    titleRow.appendChild(tierBadge);
  }
  section.appendChild(titleRow);
  const grid = domEl('div', 'field-grid model-pricing-grid');
  grid.style.gridTemplateColumns = 'repeat(auto-fit, minmax(120px, 1fr))';
  grid.style.gap = '8px';
  const inputField = labeledInput(t('Input ($/1M)'), model.pricing.input, (value) => {
    model.pricing.input = value;
    markModelsDirty();
  }, t('e.g. 3.00'));
  const outputField = labeledInput(t('Output ($/1M)'), model.pricing.output, (value) => {
    model.pricing.output = value;
    markModelsDirty();
  }, t('e.g. 15.00'));
  const cacheReadField = labeledInput(t('Cache read ($/1M)'), model.pricing.cacheRead, (value) => {
    model.pricing.cacheRead = value;
    markModelsDirty();
  }, t('e.g. 0.30'));
  const cacheWriteField = labeledInput(t('Cache write ($/1M)'), model.pricing.cacheWrite, (value) => {
    model.pricing.cacheWrite = value;
    markModelsDirty();
  }, t('e.g. 3.75'));
  grid.appendChild(inputField.wrap);
  grid.appendChild(outputField.wrap);
  grid.appendChild(cacheReadField.wrap);
  grid.appendChild(cacheWriteField.wrap);
  section.appendChild(grid);
  return section;
}

function modalitySection(model) {
  const section = domEl('div', 'model-sub');
  section.appendChild(domEl('div', 'sub-title', t('Modalities')));
  const grid = domEl('div', 'check-grid');
  grid.appendChild(modalityGroup(t('Input'), 'input', INPUT_MODALITIES, model));
  grid.appendChild(modalityGroup(t('Output'), 'output', OUTPUT_MODALITIES, model));
  section.appendChild(grid);
  return section;
}

function modalityGroup(title, key, values, model) {
  const wrap = domEl('div');
  wrap.appendChild(domEl('div', 'check-title', title));
  const row = domEl('div', 'check-row');
  for (const value of values) {
    const item = domEl('label', 'check-item');
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.checked = model.modalities[key].includes(value);
    box.onchange = () => {
      const list = model.modalities[key];
      const index = list.indexOf(value);
      if (box.checked && index < 0) { list.push(value); }
      if (!box.checked && index >= 0) { list.splice(index, 1); }
      markModelsDirty();
    };
    item.appendChild(box);
    item.appendChild(document.createTextNode(' ' + t(value)));
    row.appendChild(item);
  }
  wrap.appendChild(row);
  return wrap;
}

function thinkingSection(model) {
  const section = domEl('div', 'model-sub');
  const head = domEl('div', 'sub-head');
  head.appendChild(domEl('div', 'sub-title', t('Thinking variants')));
  const presetHost = domEl('div', 'select-host preset-host');
  head.appendChild(presetHost);
  section.appendChild(head);
  const body = domEl('div', 'variant-body');
  section.appendChild(body);
  const presetSelect = createSelect(presetHost, {
    ariaLabel: t('Add thinking preset'),
    placeholder: t('Add preset…'),
    value: '',
    options: [
      {value: 'openai', label: t('OpenAI reasoning effort')},
      {value: 'openrouter', label: t('OpenRouter reasoning')},
      {value: 'anthropic', label: t('Anthropic thinking budget')},
      {value: 'reasoning_effort', label: 'reasoning_effort'},
      {value: 'custom', label: t('Custom variant')}
    ],
    onChange: (value) => {
      applyVariantPreset(model, value);
      presetSelect.setValue('');
      markModelsDirty();
      renderVariants(body, model);
    }
  });
  renderVariants(body, model);
  return section;
}

function defaultVariantOptions(model) {
  return [{value: '', label: t('(none)')}].concat(
    (model.variantRows || []).map((row) => ({value: row.key, label: row.key}))
  );
}

function renderVariants(body, model) {
  destroySelectsAndClear(body);
  if (model.variantRows.length === 0) {
    body.appendChild(domEl('div', 'nav-empty', t('No thinking variants configured.')));
    return;
  }
  const defaultRow = domEl('div', 'variant-default');
  defaultRow.appendChild(domEl('div', 'check-title', t('Default variant')));
  const defaultHost = domEl('div', 'select-host');
  defaultRow.appendChild(defaultHost);
  body.appendChild(defaultRow);
  createSelect(defaultHost, {
    ariaLabel: t('Default thinking variant'),
    value: model.variant || '',
    options: defaultVariantOptions(model),
    onChange: (value) => { model.variant = value || null; markModelsDirty(); }
  });
  for (const row of model.variantRows) {
    body.appendChild(variantRow(model, row, body));
  }
}

function variantRow(model, row, body) {
  const wrap = domEl('div', 'variant-row');
  const keyInput = document.createElement('input');
  keyInput.type = 'text';
  keyInput.value = row.key;
  keyInput.setAttribute('aria-label', t('Variant name'));
  keyInput.oninput = () => { row.key = keyInput.value; markModelsDirty(); };
  keyInput.onchange = () => {
    const key = keyInput.value.trim();
    const duplicate = model.variantRows.some((other) => other !== row && other.key === key);
    if (!key || duplicate) {
      showToast(duplicate ? tf('Duplicate variant name {name}', {name: key}) : t('Variant name is required'), 'error');
      keyInput.value = row.key;
      return;
    }
    if (model.variant === row.key) { model.variant = key; }
    row.key = key;
    keyInput.value = key;
    markModelsDirty();
    renderVariants(body, model);
  };
  const jsonInput = document.createElement('input');
  jsonInput.type = 'text';
  jsonInput.className = 'variant-json';
  jsonInput.value = row.text;
  jsonInput.setAttribute('aria-label', t('Variant JSON'));
  jsonInput.oninput = () => { row.text = jsonInput.value; markModelsDirty(); };
  const remove = domEl('button', 'danger', t('Remove'));
  remove.type = 'button';
  remove.onclick = () => {
    const index = model.variantRows.indexOf(row);
    if (index >= 0) { model.variantRows.splice(index, 1); }
    if (model.variant === row.key) {
      model.variant = model.variantRows.length ? model.variantRows[0].key : null;
    }
    markModelsDirty();
    renderVariants(body, model);
  };
  wrap.appendChild(keyInput);
  wrap.appendChild(jsonInput);
  wrap.appendChild(remove);
  return wrap;
}

function applyVariantPreset(model, kind) {
  const named = VARIANT_PRESETS[kind];
  let defaultKey = 'high';
  let preset = named;
  if (!named) {
    let index = model.variantRows.length + 1;
    let key = 'variant-' + index;
    while (model.variantRows.some((row) => row.key === key)) { index += 1; key = 'variant-' + index; }
    preset = {};
    preset[key] = {reasoningEffort: 'high'};
    defaultKey = key;
  }
  for (const [key, config] of Object.entries(preset)) {
    const existing = model.variantRows.find((row) => row.key === key);
    if (existing) { existing.text = JSON.stringify(config); } else { model.variantRows.push({key: key, text: JSON.stringify(config)}); }
  }
  if (!model.variant) { model.variant = defaultKey; }
}

function buildVariants(model) {
  const variants = {};
  for (const row of model.variantRows) {
    const key = (row.key || '').trim();
    if (!key) { throw new Error(tf('Thinking variant name is required for model {model}', {model: model.id || t('model')})); }
    if (Object.prototype.hasOwnProperty.call(variants, key)) {
      throw new Error(tf('Duplicate thinking variant {variant} for model {model}', {variant: key, model: model.id || t('model')}));
    }
    let parsed;
    try {
      parsed = JSON.parse((row.text || '').trim() || '{}');
    } catch (error) {
      throw new Error(tf('Invalid variants JSON for {model} / {variant}: {msg}', {
        model: model.id || t('model'),
        variant: key,
        msg: error.message
      }));
    }
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error(tf('Variant {variant} must be a JSON object', {variant: key}));
    }
    variants[key] = parsed;
  }
  return variants;
}

function limitOf(model, modelId) {
  const context = (model.context || '').trim();
  const output = (model.output || '').trim();
  if (context === '' && output === '') { return null; }
  if (context === '' || output === '') {
    throw new Error(tf('Context and Output must both be set for model {model}', {model: modelId}));
  }
  const contextValue = Number(context);
  const outputValue = Number(output);
  if (!Number.isInteger(contextValue) || contextValue <= 0 || !Number.isInteger(outputValue) || outputValue <= 0) {
    throw new Error(tf('Context/Output must be positive integers for model {model}', {model: modelId}));
  }
  return {context: contextValue, output: outputValue};
}

function modalitiesOf(model) {
  const input = model.modalities.input.filter((value) => INPUT_MODALITIES.includes(value));
  const output = model.modalities.output.filter((value) => OUTPUT_MODALITIES.includes(value));
  if (input.length === 0 && output.length === 0) { return null; }
  return {input: input, output: output};
}

function resolveSelectionVariant(selection, model) {
  if (selection && selection.variant && Array.isArray(model.variantRows)) {
    if (model.variantRows.some((row) => (row.key || '').trim() === selection.variant)) {
      return selection.variant;
    }
  }
  return model.variant || null;
}

function renderFetchCandidates(models) {
  const box = document.getElementById('fetch-candidates');
  while (box.firstChild) { box.removeChild(box.firstChild); }
  box.classList.remove('hidden');
  const provider = currentProvider();
  if (!provider || models.length === 0) {
    box.appendChild(domEl('p', 'nav-empty', t('No models returned.')));
    return;
  }
  for (const candidate of models) {
    const row = domEl('div', 'fetch-row');
    const label = domEl('span', null, candidate.id + (candidate.ownedBy ? ' · ' + candidate.ownedBy : ''));
    const add = domEl('button', 'ghost', t('Add'));
    add.type = 'button';
    add.onclick = () => {
      if (!provider.models.some((model) => model.id === candidate.id)) {
        provider.models.push({
          id: candidate.id,
          name: candidate.id,
          transport: null,
          context: '',
          output: '',
          pricing: normalizePricing(candidate.pricing || null),
          variant: null,
          variantRows: [],
          modalities: {input: ['text'], output: ['text']}
        });
        markModelsDirty();
        renderModelList();
        renderDefaultModel();
      }
      add.dataset.added = '1';
      add.textContent = t('Added');
    };
    row.appendChild(label);
    row.appendChild(add);
    box.appendChild(row);
  }
}

function refreshFetchCandidatesI18n() {
  const box = document.getElementById('fetch-candidates');
  if (!box || box.classList.contains('hidden')) { return; }
  const empty = box.querySelector('.nav-empty');
  if (empty) { empty.textContent = t('No models returned.'); }
  for (const btn of box.querySelectorAll('.fetch-row button')) {
    btn.textContent = t(btn.dataset.added === '1' ? 'Added' : 'Add');
  }
}

function hideFetchCandidates() {
  const box = document.getElementById('fetch-candidates');
  while (box.firstChild) { box.removeChild(box.firstChild); }
  box.classList.add('hidden');
}

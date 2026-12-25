import {
  LOCAL_TZ_ID,
  escapeHTML,
  formatDateTime,
  formatDayKey,
  formatNumber,
  formatTokens,
  getHourInTZ,
  getTimezoneInfo,
} from './shared/tz.js';
import {
  prefersReducedMotion,
  updateSegmentedThumb,
} from './shared/motion.js';
import { getLang, u } from './shared/i18n.js';
import { agentLogoHTML } from './shared/agent-icons.js';

const AGENTS = ['codex', 'agy', 'pi', 'qoder', 'kimi'];

const AGENT_META = {
  codex: {
    id: 'codex',
    label: 'Codex',
    sub: 'OpenAI CLI',
    color: '#2563eb',
    soft: 'rgba(37, 99, 235, 0.09)',
    ring: 'rgba(37, 99, 235, 0.34)',
  },
  agy: {
    id: 'agy',
    label: 'agy',
    sub: 'Antigravity',
    color: '#7c3aed',
    soft: 'rgba(124, 58, 237, 0.09)',
    ring: 'rgba(124, 58, 237, 0.34)',
  },
  pi: {
    id: 'pi',
    label: 'Pi',
    sub: 'Pi Agent',
    color: '#0d9488',
    soft: 'rgba(13, 148, 136, 0.09)',
    ring: 'rgba(13, 148, 136, 0.34)',
  },
  qoder: {
    id: 'qoder',
    label: 'Qoder',
    sub: 'Qoder CLI',
    color: '#16a34a',
    soft: 'rgba(22, 163, 74, 0.09)',
    ring: 'rgba(22, 163, 74, 0.34)',
  },
  kimi: {
    id: 'kimi',
    label: 'Kimi Code',
    sub: 'Kimi CLI',
    color: '#ea580c',
    soft: 'rgba(234, 88, 12, 0.09)',
    ring: 'rgba(234, 88, 12, 0.34)',
  },
};

const RANGE_DAYS = { today: 1, '7d': 7, '30d': 30, all: 0 };

function getSurvivalBuckets() {
  return u().rtSurvivalBuckets;
}

function getRangeInfo(range) {
  return u().rtRanges[range] || u().rtRanges.today;
}

const state = {
  data: null,
  loading: false,
  loaded: false,
  lastLoadedAt: 0,
  renderedTz: '',
  renderedLang: '',
  dirty: false,
  tz: LOCAL_TZ_ID,
  range: 'today',       // today | 7d | 30d | all
  focusAgent: '',          // '' = all, or 'codex' | 'agy' | 'pi' | 'qoder' | 'kimi'
  selectedModelKey: '',    // 'agent::model' for single-model cache survival detail
  chartMode: 'bar',        // bar | line
  cacheViewMode: 'matrix', // matrix (all models overview heatmap) | detail (single model curve)
  survivalScope: 'all',    // all (full history TTL) | period (current selected range)
  agentModelSort: 'total', // total | calls | misses
  infoOpen: false,
  chartBuckets: [],
  chartGeom: null,
  hoveredSlot: -1,
};

const byID = (id) => document.getElementById(id);

// Hydrate static popover agent logos once on module load
function hydratePopoverLogos() {
  document.querySelectorAll('#rtInfoPopover [data-logo]').forEach((slot) => {
    const ag = slot.dataset.logo;
    if (ag) slot.innerHTML = agentLogoHTML(ag, 'rt-pop-logo-inner');
  });
}
hydratePopoverLogos();

async function call(method, force = false) {
  if (window.mygo?.call) return window.mygo.call('RootTokenService.' + method);
  const path = force ? './api/root/refresh' : './api/root/summary';
  const response = await fetch(path, { method: force ? 'POST' : 'GET' });
  if (!response.ok) throw new Error(await response.text());
  return response.json();
}

function emptyUsage() {
  return {
    inputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    thinkingTokens: 0,
    totalTokens: 0,
  };
}

function addUsage(target, source) {
  for (const key of ['inputTokens', 'cacheReadTokens', 'cacheWriteTokens', 'outputTokens', 'thinkingTokens', 'totalTokens']) {
    target[key] = (target[key] || 0) + Number(source?.[key] || 0);
  }
  return target;
}

// Unified prompt input denominator matching backend roottoken.PromptInputTokens
function promptInputTokens(agent, u) {
  if (!u) return 0;
  const inp = Number(u.inputTokens || 0);
  if (agent === 'codex' || agent === 'qoder') return inp;
  return inp + Number(u.cacheReadTokens || 0) + Number(u.cacheWriteTokens || 0);
}

function tzLabel(tz) {
  return getTimezoneInfo(tz).tag;
}

function tzShort(tz) {
  return getTimezoneInfo(tz).short;
}

function weekdayForDayKey(dayKey) {
  if (!dayKey || dayKey.length < 10) return '';
  const dt = new Date(`${dayKey}T00:00:00Z`);
  return Number.isNaN(dt.getTime()) ? '' : u().weekdaysShort[dt.getUTCDay()];
}

function shiftDayKey(dayKey, deltaDays) {
  const dt = new Date(`${dayKey}T00:00:00Z`);
  dt.setUTCDate(dt.getUTCDate() + deltaDays);
  return dt.toISOString().slice(0, 10);
}

function enumerateDays(startDay, endDay) {
  const out = [];
  if (!startDay || !endDay || startDay > endDay) return out;
  let cur = startDay;
  let guard = 0;
  while (cur <= endDay && guard < 1200) {
    out.push(cur);
    cur = shiftDayKey(cur, 1);
    guard += 1;
  }
  return out;
}

function getDateWindow(data) {
  const nowSec = Math.floor(Date.now() / 1000);
  const todayKey = formatDayKey(nowSec, state.tz);
  const currentHour = getHourInTZ(nowSec, state.tz);

  if (state.range !== 'all') {
    const count = RANGE_DAYS[state.range] || 1;
    const days = [];
    for (let i = count - 1; i >= 0; i -= 1) {
      days.push(shiftDayKey(todayKey, -i));
    }
    const prevDays = [];
    for (let i = count * 2 - 1; i >= count; i -= 1) {
      prevDays.push(shiftDayKey(todayKey, -i));
    }
    return { days, prevDays, todayKey, currentHour };
  }

  let minDay = '';
  let maxDay = todayKey;
  for (const pt of data?.timeline || []) {
    const dk = formatDayKey(pt.ts, state.tz);
    if (!dk) continue;
    if (!minDay || dk < minDay) minDay = dk;
    if (dk > maxDay) maxDay = dk;
  }
  const days = minDay ? enumerateDays(minDay, maxDay) : [todayKey];
  return { days, prevDays: [], todayKey, currentHour };
}

function filterPointsByDays(timeline, daySet, agentFilter = '') {
  const out = [];
  for (let i = 0; i < timeline.length; i += 1) {
    const pt = timeline[i];
    if (agentFilter && pt.agent !== agentFilter) continue;
    const day = formatDayKey(pt.ts, state.tz);
    if (daySet.has(day)) out.push(pt);
  }
  return out;
}

function emptySurvival() {
  return {
    hits: [0, 0, 0, 0, 0, 0, 0],
    misses: [0, 0, 0, 0, 0, 0, 0],
    totalHits: 0,
    totalMisses: 0,
    switchMisses: 0,
    compMisses: 0,
  };
}

function aggregateSurvival(survivalHours, daySet = null) {
  const map = new Map();
  for (let i = 0; i < survivalHours.length; i += 1) {
    const row = survivalHours[i];
    if (daySet) {
      const day = formatDayKey(row.ts, state.tz);
      if (!daySet.has(day)) continue;
    }
    const key = `${row.agent}::${row.model || 'unknown'}`;
    let acc = map.get(key);
    if (!acc) {
      acc = emptySurvival();
      map.set(key, acc);
    }
    const hits = row.hits || [];
    const misses = row.misses || [];
    for (let b = 0; b < 7; b += 1) {
      const h = Number(hits[b] || 0);
      const m = Number(misses[b] || 0);
      acc.hits[b] += h;
      acc.misses[b] += m;
      acc.totalHits += h;
      acc.totalMisses += m;
    }
    acc.switchMisses += Number(row.switchMisses || 0);
    acc.compMisses += Number(row.compMisses || 0);
  }
  return map;
}

function summarizeAllAgents(points, metadata, periodSurvivalMap) {
  const perAgent = new Map();
  for (const name of AGENTS) {
    const meta = (metadata || []).find((a) => a.agent === name) || {};
    perAgent.set(name, {
      agent: name,
      calls: 0,
      sessions: meta.sessions || 0,
      files: meta.files || 0,
      promptInput: 0,
      usage: emptyUsage(),
      modelMap: new Map(),
    });
  }
  const totals = { calls: 0, promptInput: 0, usage: emptyUsage() };

  const getModelBucket = (ag, modelName) => {
    const key = modelName || 'unknown';
    let mb = ag.modelMap.get(key);
    if (!mb) {
      const s = periodSurvivalMap.get(`${ag.agent}::${key}`) || emptySurvival();
      mb = {
        agent: ag.agent,
        model: key,
        calls: 0,
        promptInput: 0,
        usage: emptyUsage(),
        cooldownMisses: s.totalMisses,
        switchMisses: s.switchMisses,
        compMisses: s.compMisses,
      };
      ag.modelMap.set(key, mb);
    }
    return mb;
  };

  for (let i = 0; i < points.length; i += 1) {
    const pt = points[i];
    const ag = perAgent.get(pt.agent);
    if (!ag) continue;
    const pIn = promptInputTokens(pt.agent, pt.usage);
    ag.calls += pt.calls;
    ag.promptInput += pIn;
    addUsage(ag.usage, pt.usage);

    const mb = getModelBucket(ag, pt.model);
    mb.calls += pt.calls;
    mb.promptInput += pIn;
    addUsage(mb.usage, pt.usage);

    totals.calls += pt.calls;
    totals.promptInput += pIn;
    addUsage(totals.usage, pt.usage);
  }

  const agents = AGENTS.map((name) => {
    const ag = perAgent.get(name);
    ag.models = [...ag.modelMap.values()].sort((a, b) => b.usage.totalTokens - a.usage.totalTokens);
    ag.modelCount = ag.models.length;
    delete ag.modelMap;
    return ag;
  });

  return { agents, totals };
}

function niceCeiling(maxVal) {
  if (!maxVal || maxVal <= 0) return 10;
  const exp = Math.floor(Math.log10(maxVal));
  const pow = Math.pow(10, exp);
  const norm = maxVal / pow;
  const steps = [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10];
  for (const s of steps) {
    if (norm <= s) return s * pow;
  }
  return 10 * pow;
}

function formatAxisTick(n) {
  const v = Number(n || 0);
  if (v <= 0) return '0';
  const clean = (num, suffix) => `${num.toFixed(num >= 10 || Number.isInteger(num) ? 0 : 1).replace(/\.0$/, '')}${suffix}`;
  if (v >= 1e9) return clean(v / 1e9, 'B');
  if (v >= 1e6) return clean(v / 1e6, 'M');
  if (v >= 1e3) return clean(v / 1e3, 'K');
  return String(Math.round(v));
}

function formatPct(num, den) {
  if (!den || !num) return '0%';
  const pct = (num / den) * 100;
  if (pct < 0.1) return '<0.1%';
  if (pct >= 99.95) return '100%';
  return pct.toFixed(1) + '%';
}

function computeDelta(data, windowInfo, scopeUsageTotal) {
  if (state.range === 'all' || !windowInfo.prevDays.length) return null;
  const prevSet = new Set(windowInfo.prevDays);
  const timeline = data?.timeline || [];
  let prevTotal = 0;
  for (let i = 0; i < timeline.length; i += 1) {
    const pt = timeline[i];
    if (state.focusAgent && pt.agent !== state.focusAgent) continue;
    const day = formatDayKey(pt.ts, state.tz);
    if (!prevSet.has(day)) continue;
    if (state.range === 'today' && getHourInTZ(pt.ts, state.tz) > windowInfo.currentHour) continue;
    prevTotal += Number(pt.usage?.totalTokens || 0);
  }
  if (prevTotal <= 0) return null;
  const diffPct = ((scopeUsageTotal - prevTotal) / prevTotal) * 100;
  const label = state.range === 'today' ? u().rtDeltaYesterday : u().rtDeltaPrevDays(RANGE_DAYS[state.range]);
  return { diffPct, label, prevTotal };
}

function buildSmoothPath(pts, baseY) {
  if (!pts.length) return '';
  let d = `M ${pts[0].x.toFixed(1)} ${pts[0].y.toFixed(1)}`;
  for (let i = 0; i < pts.length - 1; i += 1) {
    const p0 = pts[i];
    const p1 = pts[i + 1];
    const cx = ((p0.x + p1.x) / 2).toFixed(1);
    const cy0 = Math.min(baseY, p0.y).toFixed(1);
    const cy1 = Math.min(baseY, p1.y).toFixed(1);
    d += ` C ${cx} ${cy0}, ${cx} ${cy1}, ${p1.x.toFixed(1)} ${p1.y.toFixed(1)}`;
  }
  return d;
}

// ---------- Render Sections ----------

function renderFocusChip() {
  const chip = byID('rtFocusChip');
  if (!chip) return;
  if (!state.focusAgent) {
    chip.hidden = true;
    return;
  }
  const meta = AGENT_META[state.focusAgent];
  chip.hidden = false;
  chip.style.borderColor = meta.ring;
  chip.style.background = meta.soft;
  chip.style.color = meta.color;
  chip.innerHTML = `${agentLogoHTML(state.focusAgent, 'rt-chip-logo')}<span>${escapeHTML(u().rtFocusChip(meta.label))}</span>`;
}

function renderHero(summary, scopedAgents, scopeTotals, delta) {
  const d = u();
  const focusedMeta = state.focusAgent ? AGENT_META[state.focusAgent] : null;
  byID('rtHeroLabel').textContent = focusedMeta
    ? d.rtHeroAgentLabel(focusedMeta.label)
    : d.rtHeroAllLabel;
  byID('rtHeroPeriod').textContent = `${getRangeInfo(state.range).label} · ${tzShort(state.tz)}`;
  byID('rtHeroVal').textContent = formatTokens(scopeTotals.usage.totalTokens);

  const deltaEl = byID('rtHeroDelta');
  if (delta && Number.isFinite(delta.diffPct)) {
    let deltaText = '';
    if (delta.diffPct >= 900) {
      const mult = scopeTotals.usage.totalTokens / Math.max(1, delta.prevTotal);
      deltaText = `${delta.label} ${mult >= 100 ? Math.round(mult) : mult.toFixed(1)}×`;
    } else {
      const sign = delta.diffPct >= 0 ? '+' : '';
      const rounded = Math.abs(delta.diffPct) >= 100
        ? Math.round(delta.diffPct)
        : delta.diffPct.toFixed(1);
      deltaText = `${delta.label} ${sign}${rounded}%`;
    }
    deltaEl.hidden = false;
    deltaEl.className = `rt-delta tabular ${delta.diffPct >= 0 ? 'is-up' : 'is-down'}`;
    deltaEl.textContent = deltaText;
    deltaEl.title = d.rtDeltaBaseline(formatTokens(delta.prevTotal));
  } else {
    deltaEl.hidden = true;
  }

  const activeModels = scopedAgents.reduce((n, ag) => n + (ag.modelCount || 0), 0);
  const activeAgentCount = summary.agents.filter((ag) => ag.usage.totalTokens > 0).length;
  const subParts = [
    d.callsCount(formatNumber(scopeTotals.calls)),
    d.rtSubModels(activeModels),
  ];
  if (!focusedMeta) {
    subParts.push(d.rtSubAgents(activeAgentCount, AGENTS.length));
  } else {
    subParts.push(d.rtSubSessions(formatNumber(scopedAgents[0]?.sessions || 0)));
  }
  byID('rtHeroSub').textContent = subParts.join(' · ');

  // 4-column structured usage rail (volumes aggregate cleanly; cache hit/cooldown stays per-model)
  const uTok = scopeTotals.usage;
  const pIn = scopeTotals.promptInput || 0;
  const cacheSub = uTok.cacheWriteTokens > 0
    ? d.rtCacheWriteSub(formatTokens(uTok.cacheWriteTokens))
    : d.rtPromptSub(formatTokens(pIn));

  const avgOut = scopeTotals.calls > 0 ? Math.round(uTok.outputTokens / scopeTotals.calls) : 0;
  const thinkPct = uTok.outputTokens > 0 && uTok.thinkingTokens > 0
    ? Math.round((uTok.thinkingTokens / uTok.outputTokens) * 100)
    : 0;

  byID('rtHeroMetrics').innerHTML = `
    <div class="rt-metric-cell">
      <span class="rt-metric-label">${escapeHTML(d.rtMetricInput)}</span>
      <span class="rt-metric-val tabular">${formatTokens(uTok.inputTokens)}</span>
      <span class="rt-metric-sub tabular" title="${formatNumber(uTok.inputTokens)} tokens">${formatNumber(uTok.inputTokens)}</span>
    </div>
    <div class="rt-metric-cell">
      <span class="rt-metric-label">${escapeHTML(d.rtMetricCacheRead)}</span>
      <span class="rt-metric-val tabular">${formatTokens(uTok.cacheReadTokens)}</span>
      <span class="rt-metric-sub tabular">${escapeHTML(cacheSub)}</span>
    </div>
    <div class="rt-metric-cell">
      <span class="rt-metric-label">${escapeHTML(d.rtMetricOutput)}</span>
      <span class="rt-metric-val tabular">${formatTokens(uTok.outputTokens)}</span>
      <span class="rt-metric-sub tabular">${escapeHTML(scopeTotals.calls > 0 ? d.rtAvgPerCall(formatTokens(avgOut)) : d.rtNoCalls)}</span>
    </div>
    <div class="rt-metric-cell">
      <span class="rt-metric-label">${escapeHTML(d.rtMetricThinking)}</span>
      <span class="rt-metric-val tabular">${uTok.thinkingTokens > 0 ? formatTokens(uTok.thinkingTokens) : '-'}</span>
      <span class="rt-metric-sub tabular">${escapeHTML(uTok.thinkingTokens > 0 ? d.rtPctOfOutput(thinkPct) : d.rtNotRecorded)}</span>
    </div>
  `;

  // Segmented Agent Share Rail
  const grandTotal = summary.totals.usage.totalTokens || 0;
  const railParts = [];
  const legendParts = [];
  for (const ag of summary.agents) {
    const meta = AGENT_META[ag.agent];
    const val = ag.usage.totalTokens || 0;
    const isDimmed = Boolean(state.focusAgent && state.focusAgent !== ag.agent);
    if (val > 0 && grandTotal > 0) {
      const pct = (val / grandTotal) * 100;
      railParts.push(
        `<div class="rt-share-seg${isDimmed ? ' is-dimmed' : ''}" data-agent="${ag.agent}" style="flex:${val};background:${meta.color}" title="${escapeHTML(meta.label)} · ${formatTokens(val)} (${pct.toFixed(1)}%)"></div>`
      );
    }
    legendParts.push(
      `<button type="button" class="rt-share-item${isDimmed ? ' is-dimmed' : ''}" data-agent="${ag.agent}">
        ${agentLogoHTML(ag.agent, 'rt-leg-logo')}
        <span>${escapeHTML(meta.label)}</span>
        <strong class="tabular">${formatPct(val, grandTotal)}</strong>
      </button>`
    );
  }
  byID('rtShareRail').innerHTML = railParts.join('');
  byID('rtShareLegend').innerHTML = legendParts.join('');
}

function renderAgentCards(summary) {
  const d = u();
  const grandTotal = summary.totals.usage.totalTokens || 0;
  const html = summary.agents.map((ag) => {
    const meta = AGENT_META[ag.agent];
    const val = ag.usage.totalTokens || 0;
    const isSelected = state.focusAgent === ag.agent;
    const isDimmed = Boolean(state.focusAgent && !isSelected);
    const isIdle = val === 0;
    const cls = [
      'rt-agent-card',
      isSelected ? 'is-selected' : '',
      isDimmed ? 'is-dimmed' : '',
      isIdle ? 'is-idle' : '',
    ].filter(Boolean).join(' ');

    return `<button type="button" class="${cls}" data-agent="${ag.agent}" style="--agent-color:${meta.color};--agent-soft:${meta.soft};--agent-ring:${meta.ring}" aria-pressed="${isSelected}">
      <div class="rt-agent-top">
        <span class="rt-agent-id">
          ${agentLogoHTML(ag.agent, 'rt-card-logo')}
          <span class="rt-agent-name">${escapeHTML(meta.label)}</span>
          ${ag.agent === 'agy' ? `<span class="rt-agent-subname">${escapeHTML(meta.sub)}</span>` : ''}
        </span>
        <span class="rt-agent-share tabular">${isSelected ? escapeHTML(d.rtFocusedPrefix) : ''}${formatPct(val, grandTotal)}</span>
      </div>
      <div class="rt-agent-val-row">
        <span class="rt-agent-val tabular">${formatTokens(val)}</span>
        <span class="rt-agent-calls tabular">${escapeHTML(d.callsCount(formatNumber(ag.calls)))}</span>
      </div>
      <div class="rt-agent-stats tabular">
        <span class="rt-agent-stat"><span>${escapeHTML(d.rtCardOutput)}</span><span class="rt-agent-stat-val">${formatTokens(ag.usage.outputTokens)}</span></span>
        <span class="rt-agent-stat"><span>${escapeHTML(d.rtCardCache)}</span><span class="rt-agent-stat-val">${formatTokens(ag.usage.cacheReadTokens)}</span></span>
        <span class="rt-agent-stat"><span>${escapeHTML(d.rtCardInput)}</span><span class="rt-agent-stat-val">${formatTokens(ag.usage.inputTokens)}</span></span>
        <span class="rt-agent-stat"><span>${escapeHTML(d.rtCardModels)}</span><span class="rt-agent-stat-val">${ag.modelCount > 0 ? `${ag.modelCount}` : '-'}</span></span>
      </div>
    </button>`;
  }).join('');

  byID('rootAgentCards').innerHTML = html;
}

// ---------- Trend Chart (Stacked Bars + Multi-Agent Smooth Curves) ----------

function buildChartBuckets(points, windowInfo) {
  const activeAgents = state.focusAgent ? [state.focusAgent] : AGENTS;

  if (state.range === 'today') {
    const buckets = Array.from({ length: 24 }, (_, hour) => ({
      key: String(hour).padStart(2, '0'),
      label: `${String(hour).padStart(2, '0')}:00`,
      shortLabel: `${String(hour).padStart(2, '0')}`,
      title: `${String(hour).padStart(2, '0')}:00–${String((hour + 1) % 24).padStart(2, '0')}:00`,
      total: 0,
      calls: 0,
      usage: emptyUsage(),
      byAgent: Object.fromEntries(AGENTS.map((a) => [a, 0])),
      isCurrent: hour === windowInfo.currentHour,
    }));
    for (const pt of points) {
      if (state.focusAgent && pt.agent !== state.focusAgent) continue;
      const h = getHourInTZ(pt.ts, state.tz);
      const b = buckets[h];
      if (!b) continue;
      const tok = Number(pt.usage?.totalTokens || 0);
      b.total += tok;
      b.calls += pt.calls;
      addUsage(b.usage, pt.usage);
      b.byAgent[pt.agent] = (b.byAgent[pt.agent] || 0) + tok;
    }
    return { buckets, activeAgents, granularity: 'hour' };
  }

  const days = windowInfo.days;
  if (state.range === 'all' && days.length > 45) {
    const weekMap = new Map();
    const weekStartFor = (dayKey) => {
      const dt = new Date(`${dayKey}T00:00:00Z`);
      const monOffset = (dt.getUTCDay() + 6) % 7;
      dt.setUTCDate(dt.getUTCDate() - monOffset);
      return dt.toISOString().slice(0, 10);
    };
    for (const dayKey of days) {
      const wk = weekStartFor(dayKey);
      if (!weekMap.has(wk)) {
        const wkEnd = shiftDayKey(wk, 6);
        weekMap.set(wk, {
          key: wk,
          label: wk.slice(5),
          shortLabel: wk.slice(5),
          title: u().rtWeeklyTitle(wk.slice(5), wkEnd.slice(5)),
          total: 0,
          calls: 0,
          usage: emptyUsage(),
          byAgent: Object.fromEntries(AGENTS.map((a) => [a, 0])),
          isCurrent: false,
        });
      }
    }
    for (const pt of points) {
      if (state.focusAgent && pt.agent !== state.focusAgent) continue;
      const dayKey = formatDayKey(pt.ts, state.tz);
      const wk = weekStartFor(dayKey);
      const b = weekMap.get(wk);
      if (!b) continue;
      const tok = Number(pt.usage?.totalTokens || 0);
      b.total += tok;
      b.calls += pt.calls;
      addUsage(b.usage, pt.usage);
      b.byAgent[pt.agent] = (b.byAgent[pt.agent] || 0) + tok;
    }
    const buckets = [...weekMap.entries()]
      .sort((a, b) => a[0].localeCompare(b[0]))
      .map(([, b]) => b);
    return { buckets, activeAgents, granularity: 'week' };
  }

  const dayMap = new Map(days.map((day) => {
    const wk = weekdayForDayKey(day);
    return [day, {
      key: day,
      label: day.slice(5),
      shortLabel: day.slice(5),
      title: `${day} ${wk}`,
      total: 0,
      calls: 0,
      usage: emptyUsage(),
      byAgent: Object.fromEntries(AGENTS.map((a) => [a, 0])),
      isCurrent: day === windowInfo.todayKey,
    }];
  }));
  for (const pt of points) {
    if (state.focusAgent && pt.agent !== state.focusAgent) continue;
    const day = formatDayKey(pt.ts, state.tz);
    const b = dayMap.get(day);
    if (!b) continue;
    const tok = Number(pt.usage?.totalTokens || 0);
    b.total += tok;
    b.calls += pt.calls;
    addUsage(b.usage, pt.usage);
    b.byAgent[pt.agent] = (b.byAgent[pt.agent] || 0) + tok;
  }
  return { buckets: [...dayMap.values()], activeAgents, granularity: 'day' };
}

function renderTrend(points, windowInfo) {
  const { buckets, activeAgents, granularity } = buildChartBuckets(points, windowInfo);
  state.chartBuckets = buckets;

  const titleEl = byID('rtTrendTitle');
  const subEl = byID('rtTrendSub');
  const svg = byID('rootUsageChart');
  const stage = byID('rtTrendWrap');

  const dict = u();
  const cfg = getRangeInfo(state.range);
  titleEl.textContent = cfg.trendTitle;

  let peakBucket = null;
  let sumTotal = 0;
  let activeSlots = 0;
  for (const b of buckets) {
    sumTotal += b.total;
    if (b.total > 0) activeSlots += 1;
    if (!peakBucket || b.total > peakBucket.total) peakBucket = b;
  }

  const maxRaw = peakBucket?.total || 0;
  const slotUnit = dict.rtSlotUnits[granularity] || dict.rtSlotUnits.day;
  if (maxRaw > 0) {
    const avg = activeSlots > 0 ? sumTotal / activeSlots : 0;
    subEl.textContent = dict.rtTrendSubPeak(tzLabel(state.tz), peakBucket.label, formatTokens(maxRaw), slotUnit, formatTokens(avg));
  } else {
    subEl.textContent = dict.rtTrendSubEmpty(tzLabel(state.tz));
  }

  const rect = stage.getBoundingClientRect();
  const W = Math.max(360, Math.round(rect.width || 620));
  const H = Math.max(190, Math.round(rect.height || 260));
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);

  const L = 44;
  const R = 14;
  const T = 14;
  const B = 24;
  const plotW = W - L - R;
  const plotH = H - T - B;
  const baseY = T + plotH;
  const n = Math.max(1, buckets.length);
  const slotW = plotW / n;
  const ceilV = niceCeiling(maxRaw);

  const yOf = (v) => T + (1 - Math.min(v, ceilV) / ceilV) * plotH;
  const cxOf = (idx) => (state.chartMode === 'bar'
    ? L + (idx + 0.5) * slotW
    : n === 1 ? L + plotW / 2 : L + (idx / (n - 1)) * plotW);

  state.chartGeom = { W, H, L, R, T, B, plotW, plotH, baseY, n, slotW, ceilV, activeAgents };

  const parts = [];
  const focusColor = state.focusAgent ? AGENT_META[state.focusAgent].color : '#2563eb';
  parts.push(`<defs>
    <linearGradient id="rtAreaGrad" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="${focusColor}" stop-opacity="0.18" />
      <stop offset="100%" stop-color="${focusColor}" stop-opacity="0.01" />
    </linearGradient>
  </defs>`);

  for (const ratio of [0, 0.5, 1]) {
    const val = ceilV * ratio;
    const y = yOf(val);
    const cls = ratio === 0 ? 'rt-grid-base' : 'rt-grid-line';
    parts.push(`<line class="${cls}" x1="${L}" y1="${y.toFixed(1)}" x2="${W - R}" y2="${y.toFixed(1)}" />`);
    parts.push(`<text class="rt-axis-label" x="${L - 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="end">${formatAxisTick(val)}</text>`);
  }

  parts.push(`<rect class="rt-hover-band" id="rtHoverBand" x="0" y="${T}" width="${Math.max(14, slotW).toFixed(1)}" height="${plotH}" rx="4" />`);

  if (state.chartMode === 'bar') {
    const barW = Math.max(5, Math.min(34, slotW * 0.62));
    const stackOrder = state.focusAgent ? [state.focusAgent] : AGENTS;

    for (let i = 0; i < buckets.length; i += 1) {
      const b = buckets[i];
      if (b.total <= 0) continue;
      const x = cxOf(i) - barW / 2;
      const activeSegs = stackOrder
        .map((ag) => ({ ag, val: b.byAgent[ag] || 0 }))
        .filter((s) => s.val > 0);
      let accY = baseY;
      for (let sIdx = 0; sIdx < activeSegs.length; sIdx += 1) {
        const seg = activeSegs[sIdx];
        const segH = Math.max(2, (seg.val / ceilV) * plotH);
        const topY = Math.max(T, accY - segH);
        const drawH = Math.max(1.5, accY - topY - (sIdx > 0 ? 1.2 : 0));
        const isTop = sIdx === activeSegs.length - 1;
        const r = isTop ? Math.min(4, barW / 2, drawH / 2) : 0;
        const color = AGENT_META[seg.ag].color;
        if (r > 0) {
          const x1 = x;
          const x2 = x + barW;
          const y1 = topY;
          const y2 = topY + drawH;
          const d = `M ${x1.toFixed(1)} ${y2.toFixed(1)} L ${x1.toFixed(1)} ${(y1 + r).toFixed(1)} Q ${x1.toFixed(1)} ${y1.toFixed(1)} ${(x1 + r).toFixed(1)} ${y1.toFixed(1)} L ${(x2 - r).toFixed(1)} ${y1.toFixed(1)} Q ${x2.toFixed(1)} ${y1.toFixed(1)} ${x2.toFixed(1)} ${(y1 + r).toFixed(1)} L ${x2.toFixed(1)} ${y2.toFixed(1)} Z`;
          parts.push(`<path class="rt-bar-seg" data-slot="${i}" d="${d}" fill="${color}" />`);
        } else {
          parts.push(`<rect class="rt-bar-seg" data-slot="${i}" x="${x.toFixed(1)}" y="${topY.toFixed(1)}" width="${barW.toFixed(1)}" height="${drawH.toFixed(1)}" fill="${color}" />`);
        }
        accY = topY;
      }
    }
  } else {
    const totalPts = buckets.map((b, i) => ({ x: cxOf(i), y: yOf(b.total), v: b.total }));
    const totalLine = buildSmoothPath(totalPts, baseY);
    if (totalPts.length > 1) {
      const areaD = `${totalLine} L ${totalPts[totalPts.length - 1].x.toFixed(1)} ${baseY.toFixed(1)} L ${totalPts[0].x.toFixed(1)} ${baseY.toFixed(1)} Z`;
      parts.push(`<path d="${areaD}" fill="url(#rtAreaGrad)" />`);
    }

    if (!state.focusAgent) {
      for (const ag of AGENTS) {
        const hasAny = buckets.some((b) => (b.byAgent[ag] || 0) > 0);
        if (!hasAny) continue;
        const agPts = buckets.map((b, i) => ({ x: cxOf(i), y: yOf(b.byAgent[ag] || 0) }));
        const d = buildSmoothPath(agPts, baseY);
        parts.push(`<path class="rt-line-path" d="${d}" stroke="${AGENT_META[ag].color}" stroke-width="1.6" stroke-opacity="0.72" />`);
      }
      parts.push(`<path class="rt-line-path" d="${totalLine}" stroke="#0f172a" stroke-width="2" stroke-opacity="0.88" />`);
    } else {
      parts.push(`<path class="rt-line-path" d="${totalLine}" stroke="${focusColor}" stroke-width="2.2" />`);
    }

    parts.push(`<circle id="rtHoverDot" class="rt-line-dot" cx="-20" cy="-20" r="4.2" fill="${state.focusAgent ? focusColor : '#0f172a'}" opacity="0" />`);
  }

  if (granularity === 'hour' && buckets.length === 24) {
    const hourTicks = [0, 4, 8, 12, 16, 20, 23];
    for (const i of hourTicks) {
      const cx = cxOf(i);
      const anchor = i === 0 ? 'start' : i === 23 ? 'end' : 'middle';
      const tx = i === 0 ? Math.max(L, cx - 4) : i === 23 ? Math.min(W - R, cx + 4) : cx;
      parts.push(`<text class="rt-axis-label" x="${tx.toFixed(1)}" y="${H - 5}" text-anchor="${anchor}">${escapeHTML(buckets[i].label)}</text>`);
    }
  } else {
    const maxLabels = Math.max(4, Math.floor(plotW / 72));
    const stride = Math.max(1, Math.ceil((n - 1) / maxLabels));
    for (let i = 0; i < buckets.length; i += 1) {
      const isEdge = i === 0 || i === buckets.length - 1;
      const nearEnd = i !== buckets.length - 1 && (buckets.length - 1 - i) < stride * 0.7;
      if (isEdge || (i % stride === 0 && !nearEnd)) {
        const cx = cxOf(i);
        const anchor = i === 0 ? 'start' : i === buckets.length - 1 ? 'end' : 'middle';
        const tx = i === 0 ? Math.max(L, cx - 4) : i === buckets.length - 1 ? Math.min(W - R, cx + 4) : cx;
        parts.push(`<text class="rt-axis-label" x="${tx.toFixed(1)}" y="${H - 5}" text-anchor="${anchor}">${escapeHTML(buckets[i].label)}</text>`);
      }
    }
  }

  svg.innerHTML = parts.join('');
  renderChartFooter();
}

function renderChartFooter() {
  const legendEl = byID('rtChartLegend');
  legendEl.innerHTML = AGENTS.map((ag) => {
    const meta = AGENT_META[ag];
    const isDimmed = Boolean(state.focusAgent && state.focusAgent !== ag);
    return `<button type="button" class="rt-leg-btn${isDimmed ? ' is-dimmed' : ''}" data-agent="${ag}">
      ${agentLogoHTML(ag, 'rt-leg-logo')}
      <span>${escapeHTML(meta.label)}</span>
    </button>`;
  }).join('');

  const d = u();
  byID('rtChartHint').textContent = state.chartMode === 'bar'
    ? d.rtChartHintBar
    : state.focusAgent
      ? d.rtChartHintLineFocus
      : d.rtChartHintLineAll;
}

function updateChartHover(clientX) {
  const stage = byID('rtTrendWrap');
  const geom = state.chartGeom;
  const buckets = state.chartBuckets;
  if (!stage || !geom || !buckets.length) return;

  const rect = stage.getBoundingClientRect();
  const relX = clientX - rect.left;
  const scaleX = rect.width / geom.W;
  const svgX = relX / Math.max(0.1, scaleX);

  let idx = 0;
  if (state.chartMode === 'bar') {
    idx = Math.floor((svgX - geom.L) / geom.slotW);
  } else {
    const norm = (svgX - geom.L) / Math.max(1, geom.plotW);
    idx = Math.round(norm * (buckets.length - 1));
  }
  idx = Math.max(0, Math.min(buckets.length - 1, idx));
  state.hoveredSlot = idx;

  const b = buckets[idx];
  const slotCxSvg = state.chartMode === 'bar'
    ? geom.L + (idx + 0.5) * geom.slotW
    : buckets.length === 1 ? geom.L + geom.plotW / 2 : geom.L + (idx / (buckets.length - 1)) * geom.plotW;
  const slotCxPx = slotCxSvg * scaleX;

  const crosshair = byID('rtCrosshair');
  const tooltip = byID('rtTooltip');
  const band = byID('rtHoverBand');
  const dot = byID('rtHoverDot');

  if (state.chartMode === 'bar') {
    crosshair.classList.remove('is-visible');
    if (band) {
      const bandW = Math.max(14, geom.slotW * 0.86);
      band.setAttribute('x', (slotCxSvg - bandW / 2).toFixed(1));
      band.setAttribute('width', bandW.toFixed(1));
      band.classList.add('is-visible');
    }
  } else {
    if (band) band.classList.remove('is-visible');
    crosshair.style.transform = `translate3d(${slotCxPx.toFixed(1)}px, 0, 0)`;
    crosshair.classList.add('is-visible');
    if (dot) {
      const cy = geom.T + (1 - Math.min(b.total, geom.ceilV) / geom.ceilV) * geom.plotH;
      dot.setAttribute('cx', slotCxSvg.toFixed(1));
      dot.setAttribute('cy', cy.toFixed(1));
      dot.setAttribute('opacity', '1');
    }
  }

  const rows = AGENTS
    .filter((ag) => !state.focusAgent || state.focusAgent === ag)
    .map((ag) => ({ ag, val: b.byAgent[ag] || 0 }))
    .filter((item) => item.val > 0)
    .sort((a, b2) => b2.val - a.val);

  const d = u();
  const rowsHTML = rows.length
    ? rows.map(({ ag, val }) => {
        const meta = AGENT_META[ag];
        return `<div class="rt-tt-row">
          <span class="rt-tt-agent">${agentLogoHTML(ag, 'rt-tt-logo')}${escapeHTML(meta.label)}</span>
          <span class="rt-tt-val tabular">${formatTokens(val)} <span class="rt-tt-pct">${formatPct(val, b.total)}</span></span>
        </div>`;
      }).join('')
    : `<div class="rt-tt-row" style="opacity:0.6">${escapeHTML(d.rtTtEmpty)}</div>`;

  const footHTML = b.total > 0
    ? `<div class="rt-tt-foot tabular">${escapeHTML(d.rtTtFoot(formatNumber(b.calls), formatTokens(b.usage.outputTokens), formatTokens(b.usage.cacheReadTokens)))}</div>`
    : '';

  tooltip.innerHTML = `
    <div class="rt-tt-head">
      <span class="rt-tt-title">${escapeHTML(b.title)}</span>
      <span class="rt-tt-total tabular">${formatTokens(b.total)}</span>
    </div>
    <div class="rt-tt-rows">${rowsHTML}</div>
    ${footHTML}
  `;

  const tipW = tooltip.offsetWidth || 200;
  const tx = slotCxPx + 14 + tipW > rect.width
    ? Math.max(6, slotCxPx - tipW - 14)
    : Math.min(rect.width - tipW - 6, slotCxPx + 14);
  tooltip.style.transform = `translate3d(${tx.toFixed(1)}px, 0, 0)`;
  tooltip.classList.add('is-visible');
}

function clearChartHover() {
  state.hoveredSlot = -1;
  byID('rtCrosshair')?.classList.remove('is-visible');
  byID('rtTooltip')?.classList.remove('is-visible');
  byID('rtHoverBand')?.classList.remove('is-visible');
  byID('rtHoverDot')?.setAttribute('opacity', '0');
}

// ---------- Single-Model Cache Survival Curve Panel ----------

function survivalTone(rate) {
  if (rate >= 0.8) return 'good';
  if (rate >= 0.4) return 'warn';
  return 'bad';
}

function inferCooldownSummary(surv) {
  const d = u();
  const buckets = getSurvivalBuckets().map((b, i) => {
    const h = surv?.hits?.[i] || 0;
    const m = surv?.misses?.[i] || 0;
    const tot = h + m;
    return { ...b, hits: h, misses: m, total: tot, rate: tot > 0 ? h / tot : null };
  });
  const totalSamples = buckets.reduce((acc, b) => acc + b.total, 0);
  if (totalSamples < 3) {
    return {
      tone: 'muted',
      headline: d.rtLowSampleHeadline,
      detail: d.rtLowSampleDetail,
      badge: d.rtLowSampleBadge,
      badgeTone: 'muted',
    };
  }

  // Case 1: Even within <1m, cache doesn't stick -> upstream instability or prefix churn, not TTL cooldown
  if (buckets[0].total >= 5 && buckets[0].rate < 0.7) {
    const pct = Math.round(buckets[0].rate * 100);
    return {
      tone: 'bad',
      headline: d.rtShortUnstableHeadline(pct),
      detail: d.rtShortUnstableDetail,
      badge: d.rtShortUnstableBadge,
      badgeTone: 'bad',
    };
  }

  // Case 2: Find the first cliff bucket where survival drops below 60% (with >= 2 samples)
  let cliffIdx = -1;
  for (let i = 1; i < buckets.length; i += 1) {
    if (buckets[i].total >= 2 && buckets[i].rate < 0.6) {
      cliffIdx = i;
      break;
    }
  }

  if (cliffIdx > 0) {
    let lastHealthyIdx = -1;
    let preHits = 0;
    let preTotal = 0;
    for (let i = 0; i < cliffIdx; i += 1) {
      preHits += buckets[i].hits;
      preTotal += buckets[i].total;
      if (buckets[i].total >= 2 && buckets[i].rate >= 0.75) {
        lastHealthyIdx = i;
      }
    }
    const cliff = buckets[cliffIdx];
    const cliffPct = Math.round(cliff.rate * 100);
    if (lastHealthyIdx >= 0) {
      const healthy = buckets[lastHealthyIdx];
      const prePct = preTotal > 0 ? ((preHits / preTotal) * 100).toFixed(1).replace(/\.0$/, '') : '0';
      return {
        tone: lastHealthyIdx >= 2 ? 'good' : 'warn',
        headline: d.rtHealthyHeadline(healthy.upper),
        detail: d.rtHealthyDetail(prePct, healthy.upper, cliffPct, cliff.label),
        badge: `TTL ~${healthy.short}`,
        badgeTone: lastHealthyIdx >= 2 ? 'good' : 'warn',
      };
    }
    return {
      tone: 'warn',
      headline: d.rtDecayHeadline(cliff.label, cliffPct),
      detail: d.rtDecayDetail(cliff.hits, cliff.total, cliff.label),
      badge: d.rtDecayBadge(cliff.short),
      badgeTone: 'warn',
    };
  }

  // Case 3: No cliff observed yet — find longest observed healthy bucket
  let maxHealthyIdx = -1;
  for (let i = buckets.length - 1; i >= 0; i -= 1) {
    if (buckets[i].total >= 2 && buckets[i].rate >= 0.6) {
      maxHealthyIdx = i;
      break;
    }
  }
  if (maxHealthyIdx === 6) {
    const pct = Math.round(buckets[6].rate * 100);
    return {
      tone: 'good',
      headline: d.rtLongLivedHeadline(pct),
      detail: d.rtLongLivedDetail(buckets[6].hits, buckets[6].total),
      badge: 'TTL >1h',
      badgeTone: 'good',
    };
  }
  if (maxHealthyIdx >= 0) {
    const b = buckets[maxHealthyIdx];
    const pct = Math.round(b.rate * 100);
    return {
      tone: 'good',
      headline: d.rtMinSurvHeadline(b.upper),
      detail: d.rtMinSurvDetail(pct, b.label),
      badge: `TTL ≥${b.short}`,
      badgeTone: 'good',
    };
  }

  return {
    tone: 'muted',
    headline: d.rtSparseHeadline,
    detail: d.rtSparseDetail(formatNumber(totalSamples)),
    badge: d.rtSparseBadge,
    badgeTone: 'muted',
  };
}

function resolveCacheModelList(scopedAgents, allSurvivalMap) {
  const list = [];
  for (const ag of scopedAgents) {
    for (const m of ag.models || []) {
      if (m.calls <= 0 || !m.model || m.model === 'unknown') continue;
      const key = `${m.agent}::${m.model}`;
      const allSurv = allSurvivalMap.get(key) || emptySurvival();
      const allSamples = allSurv.totalHits + allSurv.totalMisses;
      list.push({ ...m, key, allSamples });
    }
  }
  list.sort((a, b) => {
    if (a.usage.totalTokens !== b.usage.totalTokens) return b.usage.totalTokens - a.usage.totalTokens;
    return b.allSamples - a.allSamples;
  });
  return list;
}

function syncCacheModeControls() {
  const scopeEl = byID('rtSurvivalScope');
  if (scopeEl) {
    scopeEl.querySelectorAll('[data-sscope]').forEach((item) => {
      const active = item.dataset.sscope === state.survivalScope;
      item.classList.toggle('is-active', active);
      item.setAttribute('aria-selected', String(active));
    });
    updateSegmentedThumb(scopeEl);
  }
}

function heatmapCellClass(rate) {
  if (rate >= 0.9) return 'is-best';
  if (rate >= 0.8) return 'is-good';
  if (rate >= 0.4) return 'is-warn';
  return 'is-bad';
}

function renderCachePanel(scopedAgents, allSurvivalMap, periodSurvivalMap) {
  const d = u();
  const survivalBuckets = getSurvivalBuckets();
  const titleEl = byID('rtCacheTitle');
  const subEl = byID('rtCacheSub');
  const bodyEl = byID('rtCacheBody');

  syncCacheModeControls();

  const candidates = resolveCacheModelList(scopedAgents, allSurvivalMap);

  if (!candidates.length) {
    state.selectedModelKey = '';
    if (titleEl) titleEl.textContent = d.rtCacheTitleDefault;
    subEl.textContent = d.rtCacheEmptySub;
    bodyEl.innerHTML = `
      <div class="rt-cache-empty">
        <div class="rt-cache-empty-title">${escapeHTML(d.rtCacheEmptyTitle)}</div>
        <div class="rt-cache-empty-sub">${escapeHTML(d.rtCacheEmptyHint)}</div>
      </div>
    `;
    return;
  }

  let active = candidates.find((c) => c.key === state.selectedModelKey);
  if (!active) {
    active = candidates[0];
    state.selectedModelKey = active.key;
  }

  const survMap = state.survivalScope === 'period' ? periodSurvivalMap : allSurvivalMap;
  const scopeLabel = state.survivalScope === 'period' ? getRangeInfo(state.range).label : d.rtScopeAll;

  // ---- Mode 1: Matrix Overview Heatmap (all active models side-by-side) ----
  if (state.cacheViewMode === 'matrix') {
    if (titleEl) titleEl.textContent = d.rtCacheTitleMatrix;
    subEl.textContent = d.rtMatrixSub(candidates.length, scopeLabel);

    const headCols = survivalBuckets.map((b) => `<span class="rt-hm-th tabular" title="${escapeHTML(b.label)}">${b.col}</span>`).join('');
    const matrixRows = candidates.slice(0, 30).map((c) => {
      const agMeta = AGENT_META[c.agent] || AGENT_META.codex;
      const s = survMap.get(c.key) || emptySurvival();
      const shortWarn = s.hits[0] + s.misses[0] >= 5 && s.hits[0] / (s.hits[0] + s.misses[0]) < 0.7;
      const modelTitle = `${agMeta.label} · ${c.model}`;

      const cells = survivalBuckets.map((b, idx) => {
        const h = s.hits[idx] || 0;
        const m = s.misses[idx] || 0;
        const tot = h + m;
        if (tot === 0) {
          return `<span class="rt-hm-cell is-empty tabular" title="${escapeHTML(d.rtMatrixNoSamples(modelTitle, b.label))}">-</span>`;
        }
        const rate = h / tot;
        const pct = Math.round(rate * 100);
        const cls = heatmapCellClass(rate);
        return `<span class="rt-hm-cell ${cls} tabular" title="${escapeHTML(d.rtMatrixCellTitle(modelTitle, b.label, (rate * 100).toFixed(1), formatNumber(h), formatNumber(tot)))}">${pct}%</span>`;
      }).join('');

      return `<button type="button" class="rt-hm-row${shortWarn ? ' is-alert' : ''}" data-drill-model="${escapeHTML(c.key)}" title="${escapeHTML(d.rtMatrixRowTitle(modelTitle))}">
        <span class="rt-hm-model">
          ${agentLogoHTML(c.agent, 'rt-hm-logo')}
          <span class="rt-hm-name">${escapeHTML(c.model)}</span>
        </span>
        ${cells}
      </button>`;
    }).join('');

    bodyEl.innerHTML = `
      <div class="rt-hm-wrap">
        <div class="rt-hm-head">
          <span class="rt-hm-th-model">${escapeHTML(d.rtThModel)}</span>
          ${headCols}
        </div>
        <div class="rt-hm-rows">${matrixRows}</div>
      </div>
      <div class="rt-hm-foot">
        <div class="rt-hm-legend">
          <span class="rt-hm-leg"><span class="rt-hm-swatch is-best"></span>${escapeHTML(d.rtLegStable)}</span>
          <span class="rt-hm-leg"><span class="rt-hm-swatch is-warn"></span>${escapeHTML(d.rtLegDecay)}</span>
          <span class="rt-hm-leg"><span class="rt-hm-swatch is-bad"></span>${escapeHTML(d.rtLegCold)}</span>
          <span class="rt-hm-leg"><span class="rt-hm-swatch is-empty"></span>${escapeHTML(d.rtLegNoData)}</span>
        </div>
        <span class="rt-hm-tip">${escapeHTML(d.rtMatrixTip)}</span>
      </div>
    `;
    return;
  }

  // ---- Mode 2: Single-Model Survival Detail ----
  if (titleEl) titleEl.textContent = d.rtCacheTitleDetail;
  const agMeta = AGENT_META[active.agent] || AGENT_META.codex;
  const activeSurv = survMap.get(active.key) || emptySurvival();
  const totalSamples = activeSurv.totalHits + activeSurv.totalMisses;
  const insight = inferCooldownSummary(activeSurv);

  subEl.textContent = d.rtDetailSub(agMeta.label, active.model, scopeLabel, formatNumber(totalSamples));

  const optionsHTML = candidates.map((c) => {
    const agLabel = AGENT_META[c.agent]?.label || c.agent;
    const hr = c.promptInput > 0 ? formatPct(c.usage.cacheReadTokens, c.promptInput) : '-';
    const prefix = state.focusAgent ? '' : `${agLabel} · `;
    return `<option value="${escapeHTML(c.key)}"${c.key === active.key ? ' selected' : ''}>${escapeHTML(prefix + c.model)} ${escapeHTML(d.rtOptionHit(hr))}</option>`;
  }).join('');

  const rowsHTML = survivalBuckets.map((b, idx) => {
    const h = activeSurv.hits[idx] || 0;
    const m = activeSurv.misses[idx] || 0;
    const tot = h + m;
    if (tot === 0) {
      return `<div class="rt-surv-row is-empty">
        <span class="rt-surv-label">${escapeHTML(b.label)}</span>
        <div class="rt-surv-track"><div class="rt-surv-fill" style="width:0%"></div></div>
        <span class="rt-surv-pct tabular">-</span>
        <span class="rt-surv-frac tabular">${escapeHTML(d.rtNoData)}</span>
      </div>`;
    }
    const rate = h / tot;
    const pct = Math.round(rate * 100);
    const tone = survivalTone(rate);
    const fillW = pct > 0 ? Math.max(2, pct) : 0;
    return `<div class="rt-surv-row is-${tone}" title="${escapeHTML(d.rtSurvRowTitle(b.label, formatNumber(h), formatNumber(m), (rate * 100).toFixed(1)))}">
      <span class="rt-surv-label">${escapeHTML(b.label)}</span>
      <div class="rt-surv-track">
        ${pct > 0
          ? `<div class="rt-surv-fill is-${tone}" style="width:${fillW}%"></div>`
          : `<div class="rt-surv-zero-cap" title="${escapeHTML(d.rtZeroSurvival)}"></div>`}
      </div>
      <span class="rt-surv-pct tabular is-${tone}">${pct}%</span>
      <span class="rt-surv-frac tabular">${formatNumber(h)}/${formatNumber(tot)}</span>
    </div>`;
  }).join('');

  const pIn = active.promptInput || 0;
  const hitRateStr = pIn > 0 ? formatPct(active.usage.cacheReadTokens, pIn) : '-';
  const excludedParts = [];
  if (activeSurv.compMisses > 0) excludedParts.push(d.rtCompactionCount(formatNumber(activeSurv.compMisses)));
  if (activeSurv.switchMisses > 0) excludedParts.push(d.rtSwitchCount(formatNumber(activeSurv.switchMisses)));
  const excludedText = excludedParts.length
    ? d.rtExcludedPrefix(excludedParts.join(' · '))
    : d.rtExcludedDefault;

  bodyEl.innerHTML = `
    <div class="rt-detail-bar">
      <button type="button" class="rt-back-btn" data-back-matrix>${escapeHTML(d.rtBackMatrix)}</button>
      <div class="rt-model-picker">
        <span class="rt-picker-logo">${agentLogoHTML(active.agent, 'rt-picker-logo-inner')}</span>
        <select id="rtCacheModelSelect" class="rt-model-select tabular" aria-label="${escapeHTML(d.rtSelectModelAria)}">${optionsHTML}</select>
      </div>
    </div>

    <div class="rt-surv-banner is-${insight.tone}">
      <div class="rt-surv-banner-text">
        <div class="rt-surv-headline"><span class="rt-surv-dot is-${insight.tone}"></span>${escapeHTML(insight.headline)}</div>
        <div class="rt-surv-detail tabular">${escapeHTML(insight.detail)}</div>
      </div>
    </div>

    <div class="rt-surv-rows">${rowsHTML}</div>

    <div class="rt-surv-foot tabular">
      <span>${d.rtPeriodHitRate(hitRateStr, formatTokens(active.usage.cacheReadTokens))}</span>
      <span class="rt-surv-excl">${escapeHTML(excludedText)}</span>
    </div>
  `;
}

// ---------- Focused Agent Per-Model Usage Panel ----------

function renderAgentModelsPanel(scopedAgents, allSurvivalMap) {
  const panel = byID('rtAgentModelPanel');
  if (!panel) return;
  if (!state.focusAgent) {
    panel.hidden = true;
    return;
  }

  const d = u();
  const ag = scopedAgents[0];
  const meta = AGENT_META[state.focusAgent];
  panel.hidden = false;

  const titleEl = byID('rtAgentModelTitle');
  const subEl = byID('rtAgentModelSub');
  const bodyEl = byID('rtAgentModelBody');

  titleEl.innerHTML = `${agentLogoHTML(state.focusAgent, 'rt-panel-logo')}<span>${escapeHTML(d.rtAgentModelsTitle(meta.label))}</span>`;

  const models = [...(ag?.models || [])];
  const metricOf = (m) => {
    if (state.agentModelSort === 'calls') return m.calls || 0;
    if (state.agentModelSort === 'misses') return m.cooldownMisses || 0;
    return m.usage.totalTokens || 0;
  };
  models.sort((a, b) => metricOf(b) - metricOf(a) || b.usage.totalTokens - a.usage.totalTokens);

  const sortLabel = state.agentModelSort === 'calls'
    ? d.rtSortByCalls
    : state.agentModelSort === 'misses'
      ? d.rtSortByMisses
      : d.rtSortByTotal;
  subEl.textContent = d.rtAgentModelsSub(getRangeInfo(state.range).label, models.length, sortLabel);

  if (!models.length) {
    bodyEl.innerHTML = `<div class="rt-am-empty">${escapeHTML(d.rtAgentModelsEmpty(meta.label))}</div>`;
    return;
  }

  const agTotal = Math.max(1, ag?.usage?.totalTokens || 0);
  const topMetric = Math.max(1, metricOf(models[0]));

  const rowsHTML = models.map((m, idx) => {
    const val = metricOf(m);
    const barRatio = val > 0 ? Math.max(0.025, val / topMetric) : 0;
    const hitRate = m.promptInput > 0 ? formatPct(m.usage.cacheReadTokens, m.promptInput) : '-';
    const thinkPct = m.usage.outputTokens > 0 && m.usage.thinkingTokens > 0
      ? d.rtAmThinking(Math.round((m.usage.thinkingTokens / m.usage.outputTokens) * 100))
      : '';
    const cacheWrite = m.usage.cacheWriteTokens > 0
      ? d.rtAmWrite(formatTokens(m.usage.cacheWriteTokens))
      : '';

    const mKey = `${m.agent}::${m.model}`;
    const isPicked = state.selectedModelKey === mKey;
    const histInsight = inferCooldownSummary(allSurvivalMap.get(mKey) || emptySurvival());

    const subTags = [];
    if (m.cooldownMisses > 0) subTags.push(`<span class="rt-am-tag is-cool">${escapeHTML(d.rtAmCoolTag(formatNumber(m.cooldownMisses)))}</span>`);
    if (m.compMisses > 0) subTags.push(`<span class="rt-am-tag is-comp">${escapeHTML(d.rtAmCompTag(formatNumber(m.compMisses)))}</span>`);
    if (m.switchMisses > 0) subTags.push(`<span class="rt-am-tag is-sw">${escapeHTML(d.rtAmSwTag(formatNumber(m.switchMisses)))}</span>`);

    return `<div class="rt-am-row${isPicked ? ' is-picked' : ''}" data-model-key="${escapeHTML(mKey)}" title="${escapeHTML(d.rtAmRowTitle)}">
      <div class="rt-am-col-model">
        <div class="rt-am-name-line">
          <span class="rt-am-rank tabular">${idx + 1}</span>
          <span class="rt-am-name" title="${escapeHTML(m.model)}">${escapeHTML(m.model)}</span>
        </div>
        <div class="rt-am-bar">
          <div class="rt-am-bar-fill" style="background:${meta.color};transform:scaleX(${barRatio.toFixed(4)})"></div>
        </div>
      </div>

      <div class="rt-am-col-num tabular">
        <div class="rt-am-val">${formatTokens(m.usage.totalTokens)}</div>
        <div class="rt-am-sub">${escapeHTML(d.rtAmSub(formatPct(m.usage.totalTokens, agTotal), formatNumber(m.calls)))}</div>
      </div>

      <div class="rt-am-col-io tabular">
        <div class="rt-am-val-sm">${escapeHTML(d.rtAmInOut(formatTokens(m.usage.inputTokens), formatTokens(m.usage.outputTokens)))}</div>
        <div class="rt-am-sub">${escapeHTML(d.rtAmPrompt(formatTokens(m.promptInput), thinkPct))}</div>
      </div>

      <div class="rt-am-col-cache tabular">
        <div class="rt-am-val-sm${m.promptInput > 0 ? ' is-hit' : ''}">${escapeHTML(d.rtAmHit(hitRate))}</div>
        <div class="rt-am-sub">${escapeHTML(d.rtAmRead(formatTokens(m.usage.cacheReadTokens), cacheWrite))}</div>
      </div>

      <div class="rt-am-col-miss tabular">
        <span class="rt-am-ttl is-${histInsight.badgeTone}">${escapeHTML(histInsight.badge)}</span>
        ${subTags.length ? `<span class="rt-am-tags">${subTags.join('')}</span>` : `<span class="rt-am-miss-zero">${escapeHTML(d.rtAmNoMisses)}</span>`}
      </div>
    </div>`;
  }).join('');

  bodyEl.innerHTML = `
    <div class="rt-am-head">
      <span>${escapeHTML(d.rtThModel)}</span>
      <span>${escapeHTML(d.rtAmHeadTokens)}</span>
      <span>${escapeHTML(d.rtAmHeadIO)}</span>
      <span>${escapeHTML(d.rtAmHeadCache)}</span>
      <span>${escapeHTML(d.rtAmHeadSurv)}</span>
    </div>
    <div class="rt-am-rows">${rowsHTML}</div>
  `;
}

// ---------- Main Render Orchestrator ----------

function syncAllThumbs(immediate = false) {
  updateSegmentedThumb(byID('rootRangeSwitch'), immediate);
  updateSegmentedThumb(byID('rtChartMode'), immediate);
  updateSegmentedThumb(byID('rtSurvivalScope'), immediate);
  if (state.focusAgent) {
    updateSegmentedThumb(byID('rtAgentModelSort'), immediate);
  }
}

function render(data) {
  if (!data) return;
  state.data = data;

  const windowInfo = getDateWindow(data);
  const daySet = new Set(windowInfo.days);
  const periodPoints = filterPointsByDays(data.timeline || [], daySet, '');
  const survivalRaw = data.survival || [];
  const allSurvivalMap = aggregateSurvival(survivalRaw, null);
  const periodSurvivalMap = aggregateSurvival(survivalRaw, daySet);
  const summary = summarizeAllAgents(periodPoints, data.agents || [], periodSurvivalMap);

  const scopedAgents = state.focusAgent
    ? summary.agents.filter((a) => a.agent === state.focusAgent)
    : summary.agents;

  const scopeTotals = state.focusAgent
    ? {
        calls: scopedAgents[0]?.calls || 0,
        promptInput: scopedAgents[0]?.promptInput || 0,
        usage: scopedAgents[0]?.usage || emptyUsage(),
      }
    : summary.totals;

  const delta = computeDelta(data, windowInfo, scopeTotals.usage.totalTokens);

  const d = u();
  byID('rootUpdated').textContent = d.rtUpdated(formatDateTime(data.generatedAtUnix, state.tz, true), formatNumber(data.scanDurationMs));
  byID('rtTzTag').textContent = tzLabel(state.tz);
  byID('rootSource').textContent = d.rtPopFootDefault;

  const warnEl = byID('rootWarnings');
  const warnings = data.warnings || [];
  if (warnings.length) {
    warnEl.hidden = false;
    warnEl.textContent = d.rtWarnings(warnings.slice(0, 3).join('; '));
  } else {
    warnEl.hidden = true;
    warnEl.textContent = '';
  }

  renderFocusChip();
  renderHero(summary, scopedAgents, scopeTotals, delta);
  renderAgentCards(summary);
  renderTrend(periodPoints, windowInfo);
  renderCachePanel(scopedAgents, allSurvivalMap, periodSurvivalMap);
  renderAgentModelsPanel(scopedAgents, allSurvivalMap);

  state.renderedTz = state.tz;
  state.renderedLang = getLang();
  state.dirty = false;

  requestAnimationFrame(() => syncAllThumbs(prefersReducedMotion()));
}

async function load(force = false, { silent = false } = {}) {
  if (state.loading) return state.data;
  state.loading = true;
  const loadEl = byID('rootLoading');
  const d = u();
  if (!silent && (!state.loaded || force)) {
    loadEl.hidden = false;
    loadEl.className = 'rt-status-bar is-loading tabular';
    loadEl.textContent = force ? d.rtScanning : d.rtLoading;
  }
  try {
    const data = await call(force ? 'Refresh' : 'GetSummary', force);
    state.loaded = true;
    state.data = data;
    state.lastLoadedAt = Date.now();
    const isActive = byID('view-rootTokens')?.classList.contains('is-active');
    if (isActive) {
      render(data);
    } else {
      state.dirty = true;
    }
    loadEl.hidden = true;
    loadEl.textContent = '';
    return data;
  } catch (error) {
    if (!silent) {
      loadEl.hidden = false;
      loadEl.className = 'rt-status-bar is-error tabular';
      loadEl.textContent = u().rtLoadFailed(String(error?.message || error));
    }
    throw error;
  } finally {
    state.loading = false;
  }
}

function toggleFocusAgent(agent) {
  if (!AGENT_META[agent]) return;
  state.focusAgent = state.focusAgent === agent ? '' : agent;
  clearChartHover();
  if (state.data) render(state.data);
}

// ---------- Event Bindings ----------

byID('rootRangeSwitch')?.addEventListener('click', (event) => {
  const button = event.target.closest('[data-range]');
  if (!button || !(button.dataset.range in RANGE_DAYS)) return;
  state.range = button.dataset.range;
  byID('rootRangeSwitch').querySelectorAll('[data-range]').forEach((item) => {
    const active = item.dataset.range === state.range;
    item.classList.toggle('is-active', active);
    item.setAttribute('aria-selected', String(active));
  });
  updateSegmentedThumb(byID('rootRangeSwitch'));
  clearChartHover();
  if (state.data) render(state.data);
});

byID('rtChartMode')?.addEventListener('click', (event) => {
  const button = event.target.closest('[data-chart]');
  if (!button || button.dataset.chart === state.chartMode) return;
  state.chartMode = button.dataset.chart;
  byID('rtChartMode').querySelectorAll('[data-chart]').forEach((item) => {
    const active = item.dataset.chart === state.chartMode;
    item.classList.toggle('is-active', active);
    item.setAttribute('aria-selected', String(active));
  });
  updateSegmentedThumb(byID('rtChartMode'));
  clearChartHover();
  if (state.data) render(state.data);
});

byID('rtSurvivalScope')?.addEventListener('click', (event) => {
  const btn = event.target.closest('[data-sscope]');
  if (!btn || btn.dataset.sscope === state.survivalScope) return;
  state.survivalScope = btn.dataset.sscope;
  if (state.data) render(state.data);
});

byID('rtCacheBody')?.addEventListener('click', (event) => {
  const drill = event.target.closest('[data-drill-model]');
  if (drill) {
    state.selectedModelKey = drill.dataset.drillModel;
    state.cacheViewMode = 'detail';
    if (state.data) render(state.data);
    return;
  }
  if (event.target.closest('[data-back-matrix]')) {
    state.cacheViewMode = 'matrix';
    if (state.data) render(state.data);
  }
});

byID('rtCacheBody')?.addEventListener('change', (event) => {
  if (event.target.id !== 'rtCacheModelSelect') return;
  const val = event.target.value;
  if (!val || val === state.selectedModelKey) return;
  state.selectedModelKey = val;
  if (state.data) render(state.data);
});

byID('rtAgentModelBody')?.addEventListener('click', (event) => {
  const row = event.target.closest('[data-model-key]');
  if (!row) return;
  const key = row.dataset.modelKey;
  if (!key) return;
  state.selectedModelKey = key;
  state.cacheViewMode = 'detail';
  if (state.data) render(state.data);
});

byID('rtAgentModelSort')?.addEventListener('click', (event) => {
  const button = event.target.closest('[data-msort]');
  if (!button || button.dataset.msort === state.agentModelSort) return;
  state.agentModelSort = button.dataset.msort;
  byID('rtAgentModelSort').querySelectorAll('[data-msort]').forEach((item) => {
    const active = item.dataset.msort === state.agentModelSort;
    item.classList.toggle('is-active', active);
    item.setAttribute('aria-selected', String(active));
  });
  updateSegmentedThumb(byID('rtAgentModelSort'));
  if (state.data) render(state.data);
});

byID('rootAgentCards')?.addEventListener('click', (event) => {
  const card = event.target.closest('[data-agent]');
  if (card) toggleFocusAgent(card.dataset.agent);
});

byID('rtShareRail')?.addEventListener('click', (event) => {
  const seg = event.target.closest('[data-agent]');
  if (seg) toggleFocusAgent(seg.dataset.agent);
});

byID('rtShareLegend')?.addEventListener('click', (event) => {
  const btn = event.target.closest('[data-agent]');
  if (btn) toggleFocusAgent(btn.dataset.agent);
});

byID('rtChartLegend')?.addEventListener('click', (event) => {
  const btn = event.target.closest('[data-agent]');
  if (btn) toggleFocusAgent(btn.dataset.agent);
});

byID('rtFocusChip')?.addEventListener('click', () => {
  state.focusAgent = '';
  if (state.data) render(state.data);
});

// Accounting popover toggle & outside click dismissal
const infoBtn = byID('rtInfoBtn');
const infoPop = byID('rtInfoPopover');
function setInfoOpen(open) {
  state.infoOpen = open;
  infoBtn?.classList.toggle('is-open', open);
  infoBtn?.setAttribute('aria-expanded', String(open));
  infoPop?.classList.toggle('is-open', open);
}

infoBtn?.addEventListener('click', (e) => {
  e.stopPropagation();
  setInfoOpen(!state.infoOpen);
});

document.addEventListener('click', (e) => {
  if (!state.infoOpen) return;
  if (!e.target.closest('.rt-info-wrap')) setInfoOpen(false);
});

window.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && state.infoOpen) setInfoOpen(false);
});

// Trend chart hover interactions
const trendStage = byID('rtTrendWrap');
trendStage?.addEventListener('mousemove', (e) => updateChartHover(e.clientX));
trendStage?.addEventListener('mouseleave', clearChartHover);

// Crisp SVG re-measurement & segmented thumb repositioning on resize
let resizeRaf = 0;
function handleResize() {
  if (resizeRaf) return;
  resizeRaf = requestAnimationFrame(() => {
    resizeRaf = 0;
    syncAllThumbs(true);
    if (state.data && byID('view-rootTokens')?.classList.contains('is-active')) {
      const windowInfo = getDateWindow(state.data);
      const periodPoints = filterPointsByDays(state.data.timeline || [], new Set(windowInfo.days), '');
      renderTrend(periodPoints, windowInfo);
    }
  });
}

if (typeof ResizeObserver === 'function' && trendStage) {
  new ResizeObserver(handleResize).observe(trendStage);
}
window.addEventListener('resize', handleResize);

export const RootTokenView = {
  preload(tz) {
    if (state.loaded || state.loading) return Promise.resolve(state.data);
    state.tz = tz || LOCAL_TZ_ID;
    return load(false, { silent: true }).catch(() => {});
  },
  activate(tz) {
    state.tz = tz || LOCAL_TZ_ID;
    requestAnimationFrame(() => syncAllThumbs(true));
    if (state.loaded) {
      if (state.dirty || state.renderedTz !== state.tz || state.renderedLang !== getLang()) {
        render(state.data);
      }
      if (Date.now() - state.lastLoadedAt < 60_000) {
        return Promise.resolve(state.data);
      }
    }
    return load(false).catch(() => {});
  },
  setTimezone(tz) {
    const next = tz || LOCAL_TZ_ID;
    if (next === state.tz) return;
    state.tz = next;
    if (state.loaded) {
      if (byID('view-rootTokens')?.classList.contains('is-active')) {
        render(state.data);
      } else {
        state.dirty = true;
      }
    }
  },
  setLang() {
    if (state.loaded) {
      if (byID('view-rootTokens')?.classList.contains('is-active')) {
        render(state.data);
      } else {
        state.dirty = true;
      }
    } else {
      const trendTitle = byID('rtTrendTitle');
      if (trendTitle) trendTitle.textContent = getRangeInfo(state.range).trendTitle;
      const heroPeriod = byID('rtHeroPeriod');
      if (heroPeriod) heroPeriod.textContent = `${getRangeInfo(state.range).label} · ${tzShort(state.tz)}`;
      requestAnimationFrame(() => syncAllThumbs(true));
    }
  },
  refresh() {
    return load(true);
  },
  accept(data) {
    state.loaded = true;
    state.lastLoadedAt = Date.now();
    render(data);
  },
};

if (window.mygo?.on) {
  window.mygo.on('root-token:data', (data) => {
    if (data) RootTokenView.accept(data);
  });
}

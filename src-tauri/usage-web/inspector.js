import {
  DEFAULT_ALT_TZ,
  DOMAIN_CATEGORY_META,
  LOCAL_TZ_ID,
  TAG_META,
  computeTimelineStats,
  escapeHTML,
  formatDateTime,
  formatDayKey,
  formatNumber,
  formatPayback,
  formatShortDate,
  formatTokens,
  formatUsd,
  getHourInTZ,
  getTimezoneInfo,
  getTimezonePresets,
  isValidTimeZone,
  modelColor,
  normalizeTimeZone,
  shortModelName,
} from './shared/tz.js';
import {
  api,
  createSmoothSpinner,
  prefersReducedMotion,
  showToast,
  syncReduceMotionAttr,
  tweenNumber,
  updateSegmentedThumb,
} from './shared/motion.js';
import { applyDomI18n, getLang, setLang, u } from './shared/i18n.js';
import { RootTokenView } from './root-tokens.js';

const ROW_HEIGHT = 68;
const OVERSCAN = 8;

const state = {
  tab: 'overview',
  tz: LOCAL_TZ_ID,
  altTz: DEFAULT_ALT_TZ,
  tzPopoverOpen: false,
  loading: false,
  data: null,
  tzStats: null,

  // Overview visualization state
  trendMode: 'all', // all | anomaly | latest
  hoveredDay: '',   // synced across GitHub heatmap & daily trend lines
  hoveredHour: null,

  // Tool audit filters
  riskFilter: 'all', // all | high | browser | net | error
  toolName: '',
  searchQuery: '',
  searchMatchedIDs: null, // Set<string> from full-param Go RAM search
  ctxSession: '',
  ctxHour: null,
  ctxDay: '',
  ctxModel: '',

  filteredTools: [],
  selectedToolID: '',
  detailWrap: true,
  detailCache: new Map(),

  // sing-box filters
  sbCategory: 'all',
  sbQuery: '',
};

const els = {
  refreshHairline: document.getElementById('refreshHairline'),
  topDot: document.getElementById('topDot'),
  topSub: document.getElementById('topSub'),
  navSwitch: document.getElementById('navSwitch'),
  navToolsCount: document.getElementById('navToolsCount'),
  navSbCount: document.getElementById('navSbCount'),
  tzControlWrap: document.getElementById('tzControlWrap'),
  tzSwitch: document.getElementById('tzSwitch'),
  tzLocalBtn: document.getElementById('tzLocalBtn'),
  tzAltBtn: document.getElementById('tzAltBtn'),
  tzConfigBtn: document.getElementById('tzConfigBtn'),
  tzPopover: document.getElementById('tzPopover'),
  tzPopoverCurrent: document.getElementById('tzPopoverCurrent'),
  tzPresetGrid: document.getElementById('tzPresetGrid'),
  tzCustomForm: document.getElementById('tzCustomForm'),
  tzCustomInput: document.getElementById('tzCustomInput'),
  tzCustomErr: document.getElementById('tzCustomErr'),
  refreshBtn: document.getElementById('refreshBtn'),
  refreshIcon: document.getElementById('refreshIcon'),

  // Overview
  ovTzName: document.getElementById('ovTzName'),
  ovDays: document.getElementById('ovDays'),
  ovDaysRange: document.getElementById('ovDaysRange'),
  ovSessions: document.getElementById('ovSessions'),
  ovSessionsSub: document.getElementById('ovSessionsSub'),
  ovTokens: document.getElementById('ovTokens'),
  ovTokensSub: document.getElementById('ovTokensSub'),
  ovPaybackCard: document.getElementById('ovPaybackCard'),
  ovPaybackLabel: document.getElementById('ovPaybackLabel'),
  ovPayback: document.getElementById('ovPayback'),
  ovPaybackSub: document.getElementById('ovPaybackSub'),
  ovSafetyCard: document.getElementById('ovSafetyCard'),
  ovSafetyVal: document.getElementById('ovSafetyVal'),
  ovSafetySub: document.getElementById('ovSafetySub'),
  chartTzLabel: document.getElementById('chartTzLabel'),
  chartAnomalyBadge: document.getElementById('chartAnomalyBadge'),
  trendModePills: document.getElementById('trendModePills'),
  trendAnomalyBtn: document.getElementById('trendAnomalyBtn'),
  trendLatestBtn: document.getElementById('trendLatestBtn'),
  trendWrap: document.getElementById('trendWrap'),
  trendCrosshair: document.getElementById('trendCrosshair'),
  trendTooltip: document.getElementById('trendTooltip'),
  trendSvg: document.getElementById('trendSvg'),
  modelCountBadge: document.getElementById('modelCountBadge'),
  modelList: document.getElementById('modelList'),
  heatmapStreakBadge: document.getElementById('heatmapStreakBadge'),
  heatmapWrap: document.getElementById('heatmapWrap'),
  heatmapTooltip: document.getElementById('heatmapTooltip'),
  heatmapMonths: document.getElementById('heatmapMonths'),
  heatmapGrid: document.getElementById('heatmapGrid'),
  sessionsList: document.getElementById('sessionsList'),

  // Tools workbench
  riskPills: document.getElementById('riskPills'),
  cntAll: document.getElementById('cntAll'),
  cntHigh: document.getElementById('cntHigh'),
  cntBrowser: document.getElementById('cntBrowser'),
  cntNet: document.getElementById('cntNet'),
  cntErr: document.getElementById('cntErr'),
  toolNameSelect: document.getElementById('toolNameSelect'),
  searchInput: document.getElementById('searchInput'),
  searchClear: document.getElementById('searchClear'),
  contextBar: document.getElementById('contextBar'),
  workbench: document.getElementById('workbench'),
  matchSummary: document.getElementById('matchSummary'),
  vlistViewport: document.getElementById('vlistViewport'),
  vlistSpacer: document.getElementById('vlistSpacer'),
  vlistItems: document.getElementById('vlistItems'),

  // Detail Drawer
  dToolName: document.getElementById('dToolName'),
  dTime: document.getElementById('dTime'),
  dCloseBtn: document.getElementById('dCloseBtn'),
  dMeta: document.getElementById('dMeta'),
  dRiskBox: document.getElementById('dRiskBox'),
  dRiskTags: document.getElementById('dRiskTags'),
  dRiskReasons: document.getElementById('dRiskReasons'),
  dChromiumCheck: document.getElementById('dChromiumCheck'),
  dSingBoxCount: document.getElementById('dSingBoxCount'),
  dSingBoxList: document.getElementById('dSingBoxList'),
  dErrBox: document.getElementById('dErrBox'),
  dErrText: document.getElementById('dErrText'),
  dParams: document.getElementById('dParams'),
  wrapBtn: document.getElementById('wrapBtn'),
  copyParamsBtn: document.getElementById('copyParamsBtn'),
  copyBtnText: document.getElementById('copyBtnText'),

  // sing-box
  sbGate: document.getElementById('sbGate'),
  sbLive: document.getElementById('sbLive'),
  sbBanner: document.getElementById('sbBanner'),
  sbBannerDot: document.getElementById('sbBannerDot'),
  sbBannerTitle: document.getElementById('sbBannerTitle'),
  sbBannerSub: document.getElementById('sbBannerSub'),
  sbRatioBar: document.getElementById('sbRatioBar'),
  sbRatioLegend: document.getElementById('sbRatioLegend'),
  sbCatPills: document.getElementById('sbCatPills'),
  sbSearchInput: document.getElementById('sbSearchInput'),
  sbDomainTbody: document.getElementById('sbDomainTbody'),
  sbAlertCount: document.getElementById('sbAlertCount'),
  sbAlertsList: document.getElementById('sbAlertsList'),
};

const spinner = createSmoothSpinner(els.refreshIcon);

// ---------- Navigation & Timezone ----------

function setLanguage(lang, { immediate = false } = {}) {
  const next = setLang(lang);
  applyDomI18n();
  renderTimezoneControls(immediate);
  RootTokenView.setLang(next);
  if (state.data) {
    renderAll(state.data, { preserveScroll: true });
  }
  requestAnimationFrame(() => {
    updateSegmentedThumb(els.navSwitch, immediate);
    updateSegmentedThumb(els.tzSwitch, immediate);
  });
}

function setTab(tab, immediate = false) {
  if (!['overview', 'tools', 'singbox', 'rootTokens'].includes(tab)) tab = 'overview';
  state.tab = tab;
  els.navSwitch.querySelectorAll('.seg-btn').forEach((btn) => {
    const active = btn.dataset.tab === tab;
    btn.classList.toggle('is-active', active);
    btn.setAttribute('aria-selected', String(active));
  });
  updateSegmentedThumb(els.navSwitch, immediate);

  document.querySelectorAll('.view').forEach((v) => {
    v.classList.toggle('is-active', v.dataset.view === tab);
  });

  if (tab === 'tools') {
    requestAnimationFrame(() => renderVirtualList());
  } else if (tab === 'rootTokens') {
    RootTokenView.activate(state.tz);
  }
}

function renderTimezoneControls(immediate = false) {
  if (!els.tzLocalBtn || !els.tzAltBtn) return;
  const dict = u();
  const localInfo = getTimezoneInfo(LOCAL_TZ_ID);
  const altInfo = getTimezoneInfo(state.altTz);
  els.tzLocalBtn.textContent = localInfo.short;
  els.tzLocalBtn.title = localInfo.label;
  els.tzAltBtn.textContent = altInfo.short;
  els.tzAltBtn.title = dict.tzAltHint(altInfo.label);

  const isLocalActive = state.tz === LOCAL_TZ_ID;
  els.tzLocalBtn.classList.toggle('is-active', isLocalActive);
  els.tzLocalBtn.setAttribute('aria-selected', String(isLocalActive));
  els.tzAltBtn.classList.toggle('is-active', !isLocalActive);
  els.tzAltBtn.setAttribute('aria-selected', String(!isLocalActive));
  updateSegmentedThumb(els.tzSwitch, immediate);

  if (els.tzPopoverCurrent) els.tzPopoverCurrent.textContent = altInfo.iana;
  if (els.tzPresetGrid) {
    els.tzPresetGrid.innerHTML = getTimezonePresets()
      .map((p) => {
        const active = p.iana === state.altTz ? ' is-active' : '';
        return `<button type="button" class="tz-preset-btn${active}" data-iana="${escapeHTML(p.iana)}" title="${escapeHTML(p.name)} (${escapeHTML(p.iana)})">${escapeHTML(p.short)}</button>`;
      })
      .join('');
  }
}

function setTzPopoverOpen(open) {
  state.tzPopoverOpen = !!open;
  if (els.tzPopover) els.tzPopover.hidden = !state.tzPopoverOpen;
  if (els.tzConfigBtn) {
    els.tzConfigBtn.classList.toggle('is-open', state.tzPopoverOpen);
    els.tzConfigBtn.setAttribute('aria-expanded', String(state.tzPopoverOpen));
  }
  if (state.tzPopoverOpen) {
    if (els.tzCustomInput) els.tzCustomInput.value = state.altTz;
    if (els.tzCustomErr) {
      els.tzCustomErr.hidden = true;
      els.tzCustomErr.textContent = '';
    }
  }
}

function setTimezone(tz, { altTz, sync = true, immediate = false } = {}) {
  if (altTz !== undefined) {
    const normalizedAlt = normalizeTimeZone(altTz, DEFAULT_ALT_TZ);
    state.altTz = normalizedAlt === LOCAL_TZ_ID ? DEFAULT_ALT_TZ : normalizedAlt;
  }
  const next = normalizeTimeZone(tz, LOCAL_TZ_ID);
  if (next !== LOCAL_TZ_ID && altTz === undefined) {
    state.altTz = next;
  }
  state.tz = next;
  renderTimezoneControls(immediate);
  if (sync) api.setTimezone(next, state.altTz).catch(() => {});
  RootTokenView.setTimezone(next);

  if (state.data) {
    renderTimelineViews();
    applyToolFilters({ preserveScroll: true });
    renderSingBoxView();
    if (state.selectedToolID) refreshSelectedDetailTimes();
  }
}

// ---------- Build Static 24h Chart Grid ----------

// Navigate from Overview (or Widget) into Tools Audit with a clean target context
// so an earlier unrelated filter (e.g. a Nov-25 session) never collides with a Nov-13 day click.
function jumpToToolsWithContext({ session = '', day = '', hour = null, model = '', riskFilter = 'all' } = {}) {
  state.ctxSession = session;
  state.ctxDay = day;
  state.ctxHour = hour;
  state.ctxModel = model;
  state.riskFilter = riskFilter;
  state.toolName = '';
  els.toolNameSelect.value = '';
  state.searchQuery = '';
  state.searchMatchedIDs = null;
  els.searchInput.value = '';
  els.searchClear.classList.remove('is-visible');
  closeDetail();
  setTab('tools');
  applyToolFilters();
}

// ---------- Daily 24h Trend Line Chart (Anomaly Detection) & GitHub Heatmap ----------

const SVG_W = 600;
const SVG_H = 184;
const PAD_L = 30;
const PAD_R = 10;
const PAD_T = 14;
const PAD_B = 10;
const PLOT_W = SVG_W - PAD_L - PAD_R;
const PLOT_H = SVG_H - PAD_T - PAD_B;

function hourToX(h) {
  return PAD_L + (h / 23) * PLOT_W;
}

function valToY(v, maxV) {
  const ratio = maxV > 0 ? v / maxV : 0;
  return PAD_T + PLOT_H * (1 - ratio);
}

// Smooth clamped cubic path (monotone-safe, never overshoots below 0 baseline).
function buildSmoothPath(hours, maxV) {
  const pts = hours.map((v, h) => [hourToX(h), valToY(v, maxV)]);
  if (!pts.length) return '';
  let d = `M ${pts[0][0].toFixed(1)} ${pts[0][1].toFixed(1)}`;
  const baseY = PAD_T + PLOT_H;
  for (let i = 0; i < pts.length - 1; i++) {
    const [x0, y0] = pts[i];
    const [x1, y1] = pts[i + 1];
    const cx = ((x0 + x1) / 2).toFixed(1);
    const cy0 = Math.min(baseY, y0).toFixed(1);
    const cy1 = Math.min(baseY, y1).toFixed(1);
    d += ` C ${cx} ${cy0}, ${cx} ${cy1}, ${x1.toFixed(1)} ${y1.toFixed(1)}`;
  }
  return d;
}

function initTrendInteractions() {
  els.trendModePills.addEventListener('click', (e) => {
    const btn = e.target.closest('[data-mode]');
    if (!btn) return;
    const m = btn.dataset.mode;
    state.trendMode = state.trendMode === m && m !== 'all' ? 'all' : m;
    updateTrendHighlightClasses();
  });

  els.trendWrap.addEventListener('mousemove', (e) => {
    if (!state.tzStats) return;
    const svgRect = els.trendSvg.getBoundingClientRect();
    if (svgRect.width <= 0) return;
    const relX = e.clientX - svgRect.left;
    const plotLeftPx = (PAD_L / SVG_W) * svgRect.width;
    const plotWidthPx = (PLOT_W / SVG_W) * svgRect.width;
    const norm = Math.max(0, Math.min(1, (relX - plotLeftPx) / plotWidthPx));
    const h = Math.round(norm * 23);
    state.hoveredHour = h;

    const lineX = plotLeftPx + (h / 23) * plotWidthPx;
    els.trendCrosshair.style.transform = `translate3d(${lineX.toFixed(1)}px, 0, 0)`;
    els.trendCrosshair.classList.add('is-visible');

    renderTrendTooltip(h, lineX, svgRect.width);
  });

  els.trendWrap.addEventListener('mouseleave', () => {
    state.hoveredHour = null;
    els.trendCrosshair.classList.remove('is-visible');
    els.trendTooltip.classList.remove('is-visible');
  });

  els.trendWrap.addEventListener('click', (e) => {
    const dot = e.target.closest('.trend-anom-dot');
    if (dot) {
      jumpToToolsWithContext({ day: dot.dataset.day, hour: Number(dot.dataset.hour) });
      return;
    }
    if (state.hoveredHour === null || !state.tzStats) return;
    const h = state.hoveredHour;
    const activeDaysAtH = state.tzStats.dailySeries.filter((s) => s.hours[h] > 0);
    if (state.hoveredDay) {
      jumpToToolsWithContext({ day: state.hoveredDay, hour: h });
    } else if (activeDaysAtH.length === 1) {
      jumpToToolsWithContext({ day: activeDaysAtH[0].day, hour: h });
    } else {
      jumpToToolsWithContext({ hour: h });
    }
  });
}

function renderTrendTooltip(hour, lineX, wrapWidth) {
  const st = state.tzStats;
  if (!st) return;
  const dict = u();
  const hStr = `${String(hour).padStart(2, '0')}:00`;
  const isAnomHour = st.anomalies.some((a) => a.hour === hour);

  const active = st.dailySeries
    .filter((s) => s.hours[hour] > 0)
    .sort((a, b) => b.hours[hour] - a.hours[hour]);

  const rowsHTML = active.length
    ? active
        .slice(0, 6)
        .map((s) => {
          const anom = s.anomalies.some((a) => a.hour === hour);
          return `<div class="tt-row${anom ? ' is-anom' : ''}">
            <span>${formatShortDate(s.day)}${anom ? ' ⚠' : ''}</span>
            <span>${dict.callsCount(formatNumber(s.hours[hour]))}</span>
          </div>`;
        })
        .join('') + (active.length > 6 ? `<div class="tt-foot">${dict.moreActiveDays(active.length - 6)}</div>` : '')
    : `<div class="tt-row" style="opacity:0.65">${dict.noModelCallsHour}</div>`;

  els.trendTooltip.innerHTML = `
    <div class="tt-head">
      <span>${hStr} ${escapeHTML(getTimezoneInfo(state.tz).short)}</span>
      ${isAnomHour ? `<span class="tt-tag-anom">${dict.offHoursTag}</span>` : ''}
    </div>
    <div class="tt-list">${rowsHTML}</div>
    ${active.length ? `<div class="tt-foot">${dict.clickInspectHour}</div>` : ''}
  `;

  const tipW = els.trendTooltip.offsetWidth || 168;
  const tx = lineX + 12 + tipW > wrapWidth ? Math.max(4, lineX - tipW - 12) : lineX + 12;
  els.trendTooltip.style.transform = `translate3d(${tx.toFixed(1)}px, 0, 0)`;
  els.trendTooltip.classList.add('is-visible');
}

function updateTrendHighlightClasses() {
  els.trendModePills.querySelectorAll('[data-mode]').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.mode === state.trendMode);
  });

  const latestDay = state.tzStats?.maxDay || '';
  els.trendSvg.querySelectorAll('.trend-path').forEach((path) => {
    const day = path.dataset.day;
    const isAnom = path.dataset.anom === '1';
    const isLatest = day === latestDay;

    let dim = false;
    let hi = false;
    if (state.hoveredDay) {
      hi = day === state.hoveredDay;
      dim = !hi;
    } else if (state.trendMode === 'anomaly') {
      hi = isAnom;
      dim = !isAnom;
    } else if (state.trendMode === 'latest') {
      hi = isLatest;
      dim = !isLatest;
    }
    path.classList.toggle('is-dimmed', dim);
    path.classList.toggle('is-highlighted', hi);
  });

  els.trendSvg.querySelectorAll('.trend-area').forEach((area) => {
    const dimLatest =
      (state.hoveredDay && state.hoveredDay !== latestDay) ||
      (!state.hoveredDay && state.trendMode === 'anomaly');
    area.style.opacity = dimLatest ? '0' : '0.14';
  });

  els.trendSvg.querySelectorAll('.trend-anom-dot').forEach((dot) => {
    const dim =
      (state.hoveredDay && dot.dataset.day !== state.hoveredDay) ||
      (!state.hoveredDay && state.trendMode === 'latest' && dot.dataset.day !== latestDay);
    dot.style.opacity = dim ? '0.15' : '1';
  });
}

function renderDailyTrendChart(stats) {
  const dict = u();
  const maxV = Math.max(10, Math.ceil(stats.maxSingleDayHour / 10) * 10);
  const latestDay = stats.maxDay || '';

  // Top badge summarizes detected off-hours anomalies in plain language
  els.chartAnomalyBadge.className = 'badge tabular';
  if (stats.anomalies.length > 0) {
    els.chartAnomalyBadge.classList.add('badge-medium');
    const preview = stats.anomalies
      .slice(0, 2)
      .map((a) => `${formatShortDate(a.day)} ${String(a.hour).padStart(2, '0')}:00`)
      .join(' · ');
    els.chartAnomalyBadge.textContent = dict.offHoursBadge(stats.anomalies.length, preview, stats.anomalies.length > 2);
    els.chartAnomalyBadge.title = dict.offHoursBadgeTitle;
  } else {
    els.chartAnomalyBadge.classList.add('badge-safe');
    els.chartAnomalyBadge.textContent = dict.routineScheduleBadge(stats.peakWindowText);
    els.chartAnomalyBadge.title = '';
  }

  els.trendAnomalyBtn.textContent = dict.trendAnomaliesCount(stats.anomalies.length);
  els.trendLatestBtn.textContent = latestDay ? dict.trendLatestDayWithDate(formatShortDate(latestDay)) : dict.trendLatestDay;

  const parts = [];

  // 1. Horizontal reference gridlines + Y labels
  [0, Math.round(maxV / 2), maxV].forEach((val) => {
    const y = valToY(val, maxV);
    parts.push(`<line class="trend-grid-line" x1="${PAD_L}" y1="${y.toFixed(1)}" x2="${SVG_W - PAD_R}" y2="${y.toFixed(1)}" />`);
    parts.push(`<text class="trend-y-label" x="${PAD_L - 6}" y="${(y + 3).toFixed(1)}" text-anchor="end">${val}</text>`);
  });

  // 2. Soft blue routine active-hours reference band
  for (const [sH, eH] of stats.routineSpans) {
    const x1 = Math.max(PAD_L, hourToX(sH) - (PLOT_W / 23) * 0.4);
    const x2 = Math.min(SVG_W - PAD_R, hourToX(eH) + (PLOT_W / 23) * 0.4);
    parts.push(`<rect class="trend-routine-band" x="${x1.toFixed(1)}" y="${PAD_T}" width="${(x2 - x1).toFixed(1)}" height="${PLOT_H}" rx="4" />`);
  }

  // 3. Daily curves ordered: normal days -> anomaly days -> latest day on top
  const ordered = [...stats.dailySeries].sort((a, b) => {
    const rank = (s) => (s.day === latestDay ? 3 : s.hasAnomaly ? 2 : 1);
    return rank(a) - rank(b) || a.day.localeCompare(b.day);
  });

  const baseY = (PAD_T + PLOT_H).toFixed(1);
  for (const s of ordered) {
    const d = buildSmoothPath(s.hours, maxV);
    const isLatest = s.day === latestDay;
    const kind = isLatest ? 'kind-latest' : s.hasAnomaly ? 'kind-anomaly' : 'kind-normal';
    if (isLatest) {
      const areaD = `${d} L ${hourToX(23).toFixed(1)} ${baseY} L ${hourToX(0).toFixed(1)} ${baseY} Z`;
      parts.push(`<path class="trend-area" d="${areaD}" fill="#007aff" />`);
    }
    parts.push(`<path class="trend-path ${kind}" data-day="${s.day}" data-anom="${s.hasAnomaly ? '1' : '0'}" d="${d}" />`);
  }

  // 4. Clickable glowing dots for off-hours anomalies
  for (const a of stats.anomalies) {
    const cx = hourToX(a.hour).toFixed(1);
    const cy = valToY(a.count, maxV).toFixed(1);
    parts.push(`<circle class="trend-anom-halo" cx="${cx}" cy="${cy}" r="8" />`);
    parts.push(`<circle class="trend-anom-dot" data-day="${a.day}" data-hour="${a.hour}" cx="${cx}" cy="${cy}" r="4.2"><title>${escapeHTML(dict.anomDotTitle(a.day, String(a.hour).padStart(2, '0'), a.count))}</title></circle>`);
  }

  els.trendSvg.innerHTML = parts.join('');
  updateTrendHighlightClasses();
}

function renderGitHubHeatmap(stats) {
  const dict = u();
  const WEEKDAYS_SHORT = dict.weekdaysShort;
  const MONTHS_SHORT = dict.monthsShort;
  els.heatmapStreakBadge.textContent = dict.streakBadge(stats.longestStreak, stats.activeDays);

  // Anchor end date to latest active day (or today in selected TZ)
  const todayKey = formatDayKey(Math.floor(Date.now() / 1000), state.tz);
  const endKey = stats.maxDay && stats.maxDay > todayKey ? stats.maxDay : todayKey;
  const endDate = new Date(`${endKey}T00:00:00Z`);

  // End on Sunday of the end week (Monday=0 .. Sunday=6)
  const endDowMon = (endDate.getUTCDay() + 6) % 7;
  const gridEnd = new Date(endDate.getTime() + (6 - endDowMon) * 86400000);

  // Show 26 weeks (~6 months) to fill the panel cleanly like GitHub, expanding if history grows
  let weeks = 26;
  if (stats.minDay) {
    const minDate = new Date(`${stats.minDay}T00:00:00Z`);
    const spanWeeks = Math.ceil((gridEnd - minDate) / (7 * 86400000)) + 1;
    if (spanWeeks > weeks) weeks = Math.min(53, spanWeeks);
  }
  const gridStart = new Date(gridEnd.getTime() - (weeks * 7 - 1) * 86400000);

  const maxDayCount = Math.max(1, ...stats.days.map((d) => d.count));
  const levelFor = (c) => {
    if (!c) return 0;
    const r = c / maxDayCount;
    if (r <= 0.25) return 1;
    if (r <= 0.5) return 2;
    if (r <= 0.78) return 3;
    return 4;
  };

  // Build month header labels without crowding adjacent partial weeks
  const monthLabels = [];
  let lastMonth = -1;
  let lastLabelCol = -10;
  for (let w = 0; w < weeks; w++) {
    const colDate = new Date(gridStart.getTime() + w * 7 * 86400000);
    const m = colDate.getUTCMonth();
    if (m !== lastMonth) {
      lastMonth = m;
      if (w - lastLabelCol >= 2) {
        lastLabelCol = w;
        monthLabels.push(`<span class="hm-month-lbl" style="left:${w * 17}px">${MONTHS_SHORT[m]}</span>`);
      }
    }
  }
  els.heatmapMonths.innerHTML = monthLabels.join('');

  // Build 7 x weeks cell grid
  const cells = [];
  const anomByDay = new Map();
  for (const a of stats.anomalies) {
    const arr = anomByDay.get(a.day) || [];
    arr.push(`${String(a.hour).padStart(2, '0')}h`);
    anomByDay.set(a.day, arr);
  }

  for (let i = 0; i < weeks * 7; i++) {
    const cellDate = new Date(gridStart.getTime() + i * 86400000);
    const key = cellDate.toISOString().slice(0, 10);
    const isFuture = key > endKey;
    const cnt = stats.daysMap.get(key) || 0;
    const lv = levelFor(cnt);
    const hasAnom = stats.anomalyDaySet.has(key);
    const wk = WEEKDAYS_SHORT[cellDate.getUTCDay()];
    const cls = [
      'hm-cell',
      `lv-${lv}`,
      isFuture ? 'is-future' : '',
      cnt > 0 ? 'has-data' : '',
      hasAnom ? 'has-anomaly' : '',
    ]
      .filter(Boolean)
      .join(' ');
    const anomInfo = anomByDay.has(key) ? dict.hmOffHoursInfo(anomByDay.get(key).join('/')) : '';
    const dayOut = stats.dayOutTokMap?.get(key) || 0;
    const tokInfo = dayOut > 0 ? dict.hmOutputInfo(formatTokens(dayOut)) : '';
    cells.push(
      `<button class="${cls}" data-day="${key}" data-cnt="${cnt}" data-wk="${wk}" data-anom="${escapeHTML(anomInfo)}" data-tok="${escapeHTML(tokInfo)}" aria-label="${escapeHTML(dict.hmCellAria(key, cnt))}"></button>`
    );
  }
  els.heatmapGrid.innerHTML = cells.join('');

  // Hover -> floating tooltip + cross-highlight that day's curve in Daily Trend Chart!
  els.heatmapGrid.onmouseover = (e) => {
    const cell = e.target.closest('.hm-cell');
    if (!cell || cell.classList.contains('is-future')) return;
    const day = cell.dataset.day;
    const cnt = Number(cell.dataset.cnt || 0);
    const wk = cell.dataset.wk;
    const anomInfo = cell.dataset.anom || '';
    const tokInfo = cell.dataset.tok || '';
    const cur = u();

    els.heatmapTooltip.textContent =
      cnt > 0 ? cur.hmTipActive(day, wk, formatNumber(cnt), tokInfo, anomInfo) : cur.hmTipIdle(day, wk);

    const wRect = els.heatmapWrap.getBoundingClientRect();
    const cRect = cell.getBoundingClientRect();
    const tipW = els.heatmapTooltip.offsetWidth || 160;
    const x = Math.max(0, Math.min(wRect.width - tipW, cRect.left - wRect.left + 7 - tipW / 2));
    const y = Math.max(0, cRect.top - wRect.top - 30);
    els.heatmapTooltip.style.transform = `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0)`;
    els.heatmapTooltip.classList.add('is-visible');

    state.hoveredDay = cnt > 0 ? day : '';
    updateTrendHighlightClasses();
  };

  els.heatmapGrid.onmouseleave = () => {
    els.heatmapTooltip.classList.remove('is-visible');
    if (state.hoveredDay) {
      state.hoveredDay = '';
      updateTrendHighlightClasses();
    }
  };

  els.heatmapGrid.onclick = (e) => {
    const cell = e.target.closest('.hm-cell.has-data');
    if (!cell) return;
    jumpToToolsWithContext({ day: cell.dataset.day });
  };
}

// ---------- Render Overview ----------

function renderTimelineViews() {
  const dict = u();
  const stats = computeTimelineStats(state.data.timeline || [], state.tz);
  state.tzStats = stats;

  const tzInfo = getTimezoneInfo(state.tz);
  els.ovTzName.textContent = tzInfo.short;
  tweenNumber(els.ovDays, stats.activeDays, { suffix: dict.daysSuffix });
  els.ovDaysRange.textContent =
    stats.minDay && stats.maxDay
      ? `${stats.minDay} ~ ${stats.maxDay}`
      : dict.noActivityYet;

  els.chartTzLabel.textContent = tzInfo.label;

  renderDailyTrendChart(stats);
  renderGitHubHeatmap(stats);

  // Sessions list with TZ-formatted last active time
  const sessions = (state.data.sessions || []).filter((s) => s.modelCalls > 0 || s.toolCalls > 0);
  els.sessionsList.innerHTML = sessions
    .map((s) => {
      const riskBadge =
        s.highRisks > 0
          ? `<span class="badge badge-high">${dict.highRiskShort(s.highRisks)}</span>`
          : s.mediumRisks > 0
          ? `<span class="badge badge-medium">${dict.watchRiskShort(s.mediumRisks)}</span>`
          : '';
      return `<button class="sess-row" data-sid="${escapeHTML(s.id)}">
        <div class="sess-left">
          <span class="sess-id mono">${escapeHTML(s.id.slice(0, 8))}</span>
          <span class="sess-proj">${escapeHTML(s.project || '—')}</span>
          ${riskBadge}
        </div>
        <div class="sess-right tabular">
          <span>${dict.sessionRowStats(formatNumber(s.modelCalls), formatTokens(s.outputTokens), formatNumber(s.toolCalls))}</span>
          <span>${formatDateTime(s.lastTs, state.tz, false)}</span>
        </div>
      </button>`;
    })
    .join('');

  els.sessionsList.querySelectorAll('.sess-row').forEach((row) => {
    row.addEventListener('click', () => {
      jumpToToolsWithContext({ session: row.dataset.sid });
    });
  });
}

function renderOverviewStatic() {
  const dict = u();
  const ov = state.data.overview || {};
  const sbEnabled = Boolean(ov.singBoxEnabled);
  const sbNonComp = Number(ov.singBoxNonCompliantCount || 0);

  // Top bar status
  els.topDot.classList.remove('is-safe', 'is-warn', 'is-danger');
  if (sbNonComp > 0 || ov.highRiskCount > 0) {
    els.topDot.classList.add('is-danger');
  } else {
    els.topDot.classList.add('is-safe');
  }
  els.topSub.textContent = sbEnabled
    ? dict.topSubScan(
        state.data.scanDurationMs,
        formatNumber(ov.singBoxTotalConns),
        ov.singBoxLastIface,
      )
    : dict.topSubScanLocal(state.data.scanDurationMs);

  els.navToolsCount.textContent = formatNumber(ov.totalToolCalls);
  els.navSbCount.textContent = sbEnabled ? formatNumber((state.data.singBoxDomains || []).length) : '';

  tweenNumber(els.ovSessions, ov.activeSessions);
  els.ovSessionsSub.textContent = dict.sessionsSub(ov.totalSessions, ov.subagentSessions);

  els.ovTokens.textContent = formatTokens(ov.totalTokens);
  els.ovTokensSub.textContent = dict.tokensSub(
    formatTokens(ov.outputTokens),
    Math.round(ov.thinkingPct || 0),
    (ov.cacheHitPct || 0).toFixed(1),
  );

  // Cost / Payback KPI card (shows payback ratio when monthlyFixedCostUsd is configured, otherwise estimated API value)
  const ratio = Number(ov.paybackRatio || 0);
  if (ratio > 0) {
    if (els.ovPaybackLabel) els.ovPaybackLabel.textContent = dict.ovPaybackLabel;
    els.ovPaybackCard.classList.toggle('is-paid', ratio >= 1);
    els.ovPayback.textContent = formatPayback(ratio);
    const pctText = Math.round(ratio * 100).toLocaleString('en-US');
    const effectivePct = (100 / ratio).toFixed(1);
    const monthsNote = ov.paybackMonths > 1 ? dict.paybackMonths(ov.paybackMonths) : '';
    els.ovPaybackSub.textContent =
      ratio >= 1
        ? dict.paybackPaid(pctText, effectivePct, monthsNote)
        : dict.paybackProgress(pctText, monthsNote);
  } else {
    if (els.ovPaybackLabel) els.ovPaybackLabel.textContent = dict.ovEstimatedCostLabel;
    const costUsd = Number(ov.totalCostUsd || 0);
    els.ovPaybackCard.classList.toggle('is-paid', costUsd > 0);
    els.ovPayback.textContent = costUsd > 0 ? formatUsd(costUsd) : '—';
    els.ovPaybackSub.textContent = dict.ovEstimatedCostSub;
  }

  // Safety KPI card
  els.ovSafetyCard.classList.remove('is-safe', 'is-danger');
  if (sbEnabled) {
    if (sbNonComp > 0 || ov.highRiskCount > 0) {
      els.ovSafetyCard.classList.add('is-danger');
      els.ovSafetyVal.textContent = dict.safetyHighRiskVal(ov.highRiskCount);
      els.ovSafetySub.textContent = dict.safetyHighRiskSub(sbNonComp, ov.browserCallsCount);
    } else {
      els.ovSafetyCard.classList.add('is-safe');
      els.ovSafetyVal.textContent = dict.safetyCompliantVal;
      els.ovSafetySub.textContent = dict.safetyCompliantSub(ov.browserCallsCount);
    }
  } else {
    if (ov.highRiskCount > 0) {
      els.ovSafetyCard.classList.add('is-danger');
      els.ovSafetyVal.textContent = dict.safetyHighRiskVal(ov.highRiskCount);
    } else {
      els.ovSafetyCard.classList.add('is-safe');
      els.ovSafetyVal.textContent = dict.safetyLocalOkVal;
    }
    els.ovSafetySub.textContent = dict.safetyLocalSub(ov.browserCallsCount || 0);
  }

  // Models breakdown (Calls + Deduplicated Tokens + Cache Hit)
  const models = state.data.models || [];
  els.modelCountBadge.textContent = dict.modelCountBadge(formatNumber(ov.totalModelCalls), models.length);
  els.modelList.innerHTML = models
    .map((m) => {
      const color = modelColor(m.model);
      const subText = m.subagentCalls > 0 ? dict.modelSubCalls(formatNumber(m.mainCalls), formatNumber(m.subagentCalls)) : '';
      const thinkShare = m.outputTokens > 0 ? Math.round((m.thinkingTokens / m.outputTokens) * 100) : 0;
      return `<div class="model-row" data-model="${escapeHTML(m.model)}">
        <div class="model-row-top">
          <span class="model-row-name"><span class="model-swatch" style="background:${color}"></span>${escapeHTML(m.displayName)}</span>
          <span class="model-row-nums tabular">${dict.modelRowNums(formatNumber(m.totalCalls), subText, m.sharePct.toFixed(1))}</span>
        </div>
        <div class="model-track"><div class="model-track-fill" style="background:${color};transform:scaleX(${Math.max(0.015, m.sharePct / 100).toFixed(4)})"></div></div>
        <div class="model-row-tokens tabular">
          <span>${dict.modelRowOut(formatTokens(m.outputTokens), thinkShare)}</span>
          <span>${dict.modelRowCache(formatTokens(m.cacheReadTokens), (m.cacheHitPct || 0).toFixed(1), formatTokens(m.cacheCreateTokens))}</span>
        </div>
      </div>`;
    })
    .join('');

  els.modelList.querySelectorAll('.model-row').forEach((row) => {
    row.addEventListener('click', () => {
      jumpToToolsWithContext({ model: row.dataset.model });
    });
  });

  // Populate Tool Name select
  const counts = new Map();
  for (const tc of state.data.toolCalls || []) {
    counts.set(tc.toolName, (counts.get(tc.toolName) || 0) + 1);
  }
  const prevTool = state.toolName;
  const sortedNames = Array.from(counts.entries()).sort((a, b) => b[1] - a[1]);
  els.toolNameSelect.innerHTML =
    `<option value="">${escapeHTML(dict.allToolNamesCount(sortedNames.length))}</option>` +
    sortedNames
      .map(([name, cnt]) => `<option value="${escapeHTML(name)}">${escapeHTML(name)} (${cnt})</option>`)
      .join('');
  els.toolNameSelect.value = prevTool;

  // Quick filter counts
  const all = state.data.toolCalls || [];
  let cHigh = 0, cBrowser = 0, cNet = 0, cErr = 0;
  for (const tc of all) {
    if (tc.riskLevel === 'high') cHigh++;
    if (isBrowserTool(tc)) cBrowser++;
    if (isNetOrProxyTool(tc)) cNet++;
    if (tc.isError) cErr++;
  }
  els.cntAll.textContent = formatNumber(all.length);
  els.cntHigh.textContent = formatNumber(cHigh);
  els.cntBrowser.textContent = formatNumber(cBrowser);
  els.cntNet.textContent = formatNumber(cNet);
  els.cntErr.textContent = formatNumber(cErr);
}

// ---------- Tool Audit Filtering & Virtual Scrolling ----------

function isBrowserTool(tc) {
  return (tc.riskTags || []).some((t) => t === 'browser' || t === 'browser_bypass' || t === 'browser_no_wrapper');
}

function isNetOrProxyTool(tc) {
  return (
    (tc.riskTags || []).some((t) =>
      ['proxy_tamper', 'proxy_env', 'network_cli', 'external_url', 'webfetch', 'websearch', 'ip_probe'].includes(t)
    ) || (tc.domains && tc.domains.length > 0)
  );
}

function renderContextChips() {
  const dict = u();
  const chips = [];
  if (state.ctxSession) {
    chips.push({ key: 'session', label: dict.chipSession(state.ctxSession.slice(0, 8)) });
  }
  if (state.ctxHour !== null) {
    chips.push({ key: 'hour', label: dict.chipHour(String(state.ctxHour).padStart(2, '0'), getTimezoneInfo(state.tz).short) });
  }
  if (state.ctxDay) {
    chips.push({ key: 'day', label: dict.chipDay(state.ctxDay) });
  }
  if (state.ctxModel) {
    chips.push({ key: 'model', label: dict.chipModel(shortModelName(state.ctxModel)) });
  }

  els.contextBar.classList.toggle('has-chips', chips.length > 0);
  if (!chips.length) {
    els.contextBar.innerHTML = '';
    return;
  }
  els.contextBar.innerHTML =
    `<span style="color:var(--text-tertiary)">${escapeHTML(dict.activeFiltersLabel)}</span>` +
    chips
      .map((c) => `<button class="ctx-chip" data-clear="${c.key}">${escapeHTML(c.label)} ×</button>`)
      .join('') +
    `<button class="mini-btn" data-clear="all" style="margin-left:auto">${escapeHTML(dict.clearAll)}</button>`;

  els.contextBar.querySelectorAll('[data-clear]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const k = btn.dataset.clear;
      if (k === 'all' || k === 'session') state.ctxSession = '';
      if (k === 'all' || k === 'hour') state.ctxHour = null;
      if (k === 'all' || k === 'day') state.ctxDay = '';
      if (k === 'all' || k === 'model') state.ctxModel = '';
      applyToolFilters();
    });
  });
}

function applyToolFilters({ preserveScroll = false } = {}) {
  const all = state.data?.toolCalls || [];
  const q = state.searchQuery.trim().toLowerCase();
  const matchedSet = state.searchMatchedIDs;

  // Step 1: Apply contextual + toolName + search filters FIRST so risk pill counts always match reality.
  const basePool = [];
  let cHigh = 0, cBrowser = 0, cNet = 0, cErr = 0;
  for (let i = 0; i < all.length; i++) {
    const tc = all[i];
    if (state.toolName && tc.toolName !== state.toolName) continue;
    if (state.ctxSession && tc.sessionId !== state.ctxSession) continue;
    if (state.ctxModel && tc.model !== state.ctxModel) continue;
    if (state.ctxHour !== null && getHourInTZ(tc.ts, state.tz) !== state.ctxHour) continue;
    if (state.ctxDay && formatDayKey(tc.ts, state.tz) !== state.ctxDay) continue;

    if (q) {
      if (matchedSet) {
        if (!matchedSet.has(tc.id)) continue;
      } else {
        const hay = `${tc.toolName} ${tc.summary} ${tc.sessionId} ${(tc.domains || []).join(' ')}`.toLowerCase();
        if (!hay.includes(q)) continue;
      }
    }
    basePool.push(tc);
    if (tc.riskLevel === 'high') cHigh++;
    if (isBrowserTool(tc)) cBrowser++;
    if (isNetOrProxyTool(tc)) cNet++;
    if (tc.isError) cErr++;
  }

  // Update risk pill numbers dynamically to reflect the exact basePool (zero mismatch!)
  els.cntAll.textContent = formatNumber(basePool.length);
  els.cntHigh.textContent = formatNumber(cHigh);
  els.cntBrowser.textContent = formatNumber(cBrowser);
  els.cntNet.textContent = formatNumber(cNet);
  els.cntErr.textContent = formatNumber(cErr);

  // Step 2: Apply active risk pill filter
  const out = [];
  for (let i = 0; i < basePool.length; i++) {
    const tc = basePool[i];
    if (state.riskFilter === 'high' && tc.riskLevel !== 'high') continue;
    if (state.riskFilter === 'browser' && !isBrowserTool(tc)) continue;
    if (state.riskFilter === 'net' && !isNetOrProxyTool(tc)) continue;
    if (state.riskFilter === 'error' && !tc.isError) continue;
    out.push(tc);
  }

  state.filteredTools = out;
  renderContextChips();

  // Sync pill active visual
  els.riskPills.querySelectorAll('.pill-btn').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.risk === state.riskFilter);
  });

  els.matchSummary.textContent = u().matchSummary(formatNumber(out.length), formatNumber(all.length), Boolean(q));
  els.vlistSpacer.style.height = `${Math.max(out.length * ROW_HEIGHT, 1)}px`;
  if (!preserveScroll) {
    els.vlistViewport.scrollTop = 0;
  }
  renderVirtualList();
}

function renderVirtualList() {
  const dict = u();
  const list = state.filteredTools;
  const vp = els.vlistViewport;
  if (!list.length) {
    els.vlistItems.style.transform = 'translate3d(0, 0, 0)';
    const hasExtra = !!(state.ctxSession || state.ctxDay || state.ctxHour !== null || state.ctxModel || state.toolName || state.searchQuery.trim());
    els.vlistItems.innerHTML = hasExtra
      ? `<div class="empty-state">
          <div>${escapeHTML(dict.emptyFiltered)}</div>
          <button class="pill-btn is-active" id="emptyResetBtn" style="margin-top:12px">${escapeHTML(dict.clearFiltersShowAll)}</button>
        </div>`
      : `<div class="empty-state">${escapeHTML(dict.emptyTools)}</div>`;
    document.getElementById('emptyResetBtn')?.addEventListener('click', () => {
      state.ctxSession = '';
      state.ctxDay = '';
      state.ctxHour = null;
      state.ctxModel = '';
      state.toolName = '';
      els.toolNameSelect.value = '';
      state.searchQuery = '';
      state.searchMatchedIDs = null;
      els.searchInput.value = '';
      els.searchClear.classList.remove('is-visible');
      applyToolFilters();
    });
    return;
  }

  const scrollTop = vp.scrollTop;
  const vpHeight = vp.clientHeight || 600;
  const start = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
  const end = Math.min(list.length, Math.ceil((scrollTop + vpHeight) / ROW_HEIGHT) + OVERSCAN);

  els.vlistItems.style.transform = `translate3d(0, ${start * ROW_HEIGHT}px, 0)`;

  let html = '';
  for (let i = start; i < end; i++) {
    const tc = list[i];
    const selected = tc.id === state.selectedToolID ? ' is-selected' : '';
    const riskCls = tc.riskLevel && tc.riskLevel !== 'none' ? ` risk-${tc.riskLevel}` : '';
    const tagsHTML = (tc.riskTags || [])
      .slice(0, 3)
      .map((t) => {
        const meta = TAG_META[t] || { label: t, tone: 'neutral' };
        return `<span class="badge badge-${meta.tone}">${escapeHTML(meta.label)}</span>`;
      })
      .join('');
    const errBadge = tc.isError ? `<span class="badge badge-high">${escapeHTML(dict.badgeError)}</span>` : '';
    const subBadge = tc.isSubagent ? `<span class="badge badge-neutral">${escapeHTML(dict.badgeSubagent)}</span>` : '';

    html += `<div class="tool-row${riskCls}${selected}" data-id="${escapeHTML(tc.id)}" data-idx="${i}">
      <div class="tool-row-top">
        <div class="tool-row-left">
          <span class="tool-chip" data-tool="${escapeHTML(tc.toolName)}">${escapeHTML(tc.toolName)}</span>
          <div class="tool-row-tags">${tagsHTML}${errBadge}${subBadge}</div>
        </div>
        <span class="tool-row-time tabular">${formatDateTime(tc.ts, state.tz, true)}</span>
      </div>
      <div class="tool-row-summary mono">${escapeHTML(tc.summary || dict.noSummaryHint)}</div>
    </div>`;
  }
  els.vlistItems.innerHTML = html;
}

// ---------- Slide-Over Detail Inspector ----------

async function selectTool(tc, { toggleIfSame = true } = {}) {
  if (!tc) {
    closeDetail();
    return;
  }
  if (toggleIfSame && state.selectedToolID === tc.id) {
    closeDetail();
    return;
  }

  state.selectedToolID = tc.id;
  els.workbench.classList.add('has-detail');
  renderVirtualList();

  const dict = u();
  els.dToolName.textContent = tc.toolName;
  els.dToolName.dataset.tool = tc.toolName;
  refreshSelectedDetailTimes(tc);

  const metaItems = [
    `<span class="meta-pill is-clickable mono" data-filter-sess="${escapeHTML(tc.sessionId)}" title="${escapeHTML(dict.filterSessionTitle)}">${escapeHTML(dict.chipSession(tc.sessionId.slice(0, 8)))}</span>`,
    `<span class="meta-pill">${escapeHTML(tc.project || '—')}</span>`,
    `<span class="meta-pill">${escapeHTML(shortModelName(tc.model))}</span>`,
  ];
  if (tc.isSubagent) metaItems.push(`<span class="meta-pill">${escapeHTML(dict.subagentMeta((tc.agentID || tc.agentId || '').slice(0, 12)))}</span>`);
  if (tc.cwd) metaItems.push(`<span class="meta-pill mono">${escapeHTML(tc.cwd)}</span>`);
  els.dMeta.innerHTML = metaItems.join('');

  els.dMeta.querySelector('[data-filter-sess]')?.addEventListener('click', (e) => {
    state.ctxSession = e.currentTarget.dataset.filterSess;
    applyToolFilters();
  });

  // Risk box — hidden completely when no risk tags
  const hasRisk = (tc.riskTags || []).length > 0;
  els.dRiskBox.hidden = !hasRisk;
  els.dRiskBox.classList.toggle('is-high', tc.riskLevel === 'high');
  if (hasRisk) {
    els.dRiskTags.innerHTML = (tc.riskTags || [])
      .map((t) => {
        const meta = TAG_META[t] || { label: t, tone: 'neutral' };
        return `<span class="badge badge-${meta.tone}">${escapeHTML(meta.label)}</span>`;
      })
      .join('');
    els.dRiskReasons.innerHTML = (tc.riskReasons || [])
      .map((r) => `<li>${escapeHTML(r)}</li>`)
      .join('');
    if (tc.chromiumPath) {
      const tags = tc.riskTags || [];
      const ok = !tags.includes('browser_bypass') && !tags.includes('browser_no_wrapper');
      els.dChromiumCheck.hidden = false;
      els.dChromiumCheck.innerHTML = ok
        ? `<span style="color:var(--green)">${escapeHTML(dict.chromiumVerified)}</span><span class="mono">${escapeHTML(tc.chromiumPath)}</span>`
        : `<span style="color:var(--red)">${escapeHTML(dict.chromiumBypassed)}</span><span class="mono">${escapeHTML(tc.chromiumPath)}</span>`;
    } else {
      els.dChromiumCheck.hidden = true;
    }
  }

  // Error box
  els.dErrBox.hidden = !tc.isError;
  if (tc.isError) {
    els.dErrText.textContent = tc.errorSnippet || dict.toolReturnedError;
  }

  // Auto-correlate sing-box outbound connections in [ts - 10s, ts + 120s]
  renderSingBoxCorrelation(tc.ts);

  // Fetch full untruncated params from backend cache (<0.5ms)
  els.copyParamsBtn.classList.remove('is-copied');
  els.copyBtnText.textContent = dict.copyArgs;
  if (state.detailCache.has(tc.id)) {
    els.dParams.textContent = state.detailCache.get(tc.id);
  } else {
    els.dParams.textContent = dict.loadingFullArgs;
    try {
      const full = await api.getToolDetail(tc.id);
      const text = full?.paramsPretty || tc.summary || '{}';
      state.detailCache.set(tc.id, text);
      if (state.selectedToolID === tc.id) {
        els.dParams.textContent = text;
      }
    } catch (err) {
      if (state.selectedToolID === tc.id) {
        els.dParams.textContent = u().failedLoadFullArgs(err?.message || err);
      }
    }
  }
}

function refreshSelectedDetailTimes(tcOverride) {
  const tc = tcOverride || (state.data?.toolCalls || []).find((x) => x.id === state.selectedToolID);
  if (!tc) return;
  const localStr = formatDateTime(tc.ts, state.tz, true);
  const utcStr = tc.ts ? new Date(tc.ts * 1000).toISOString().replace('T', ' ').slice(0, 19) + ' UTC' : '';
  els.dTime.textContent = `${localStr} (${getTimezoneInfo(state.tz).short})`;
  els.dTime.title = utcStr;
}

function renderSingBoxCorrelation(ts) {
  const dict = u();
  if (!state.data?.overview?.singBoxEnabled) {
    els.dSingBoxCount.textContent = dict.corrSingboxNotConnected;
    els.dSingBoxList.innerHTML = `<div class="sb-corr-notice">${escapeHTML(dict.corrSingboxGate)}</div>`;
    return;
  }
  const wins = state.data?.singBoxWindows || [];
  if (!ts || !wins.length) {
    els.dSingBoxCount.textContent = '0';
    els.dSingBoxList.innerHTML = `<div class="sb-corr-empty">${escapeHTML(dict.noCorrSingbox)}</div>`;
    return;
  }
  const agg = new Map();
  let total = 0;
  for (let i = 0; i < wins.length; i++) {
    const w = wins[i];
    if (w.lastTs >= ts - 10 && w.firstTs <= ts + 120) {
      const k = `${w.outbound}|${w.host}`;
      const cur = agg.get(k) || { host: w.host, outbound: w.outbound, category: w.category, count: 0, isNonCompliant: Boolean(w.isNonCompliant) };
      cur.count += w.count;
      agg.set(k, cur);
      total += w.count;
    }
  }
  const items = Array.from(agg.values()).sort((a, b) => Number(b.isNonCompliant) - Number(a.isNonCompliant) || b.count - a.count);
  els.dSingBoxCount.textContent = dict.corrSingboxCount(items.length, formatNumber(total));
  if (!items.length) {
    els.dSingBoxList.innerHTML = `<div class="sb-corr-empty">${escapeHTML(dict.noCorrWindow)}</div>`;
    return;
  }
  els.dSingBoxList.innerHTML = items
    .slice(0, 12)
    .map((it) => {
      const outBadge = it.isNonCompliant
        ? `<span class="badge badge-high">${escapeHTML(it.outbound)}</span>`
        : `<span class="badge badge-safe">${escapeHTML(dict.safeOutboundBadge)}</span>`;
      return `<div class="sb-corr-item" data-host="${escapeHTML(it.host)}" title="${escapeHTML(dict.clickViewDomain)}">
        <span class="mono">${escapeHTML(it.host)}</span>
        <span style="display:inline-flex;align-items:center;gap:6px">${outBadge}<span class="tabular" style="color:var(--text-secondary)">${it.count}x</span></span>
      </div>`;
    })
    .join('');

  els.dSingBoxList.querySelectorAll('.sb-corr-item').forEach((row) => {
    row.addEventListener('click', () => {
      state.sbQuery = row.dataset.host;
      els.sbSearchInput.value = state.sbQuery;
      setTab('singbox');
      renderSingBoxView();
    });
  });
}

function closeDetail() {
  if (!state.selectedToolID) return;
  state.selectedToolID = '';
  els.workbench.classList.remove('has-detail');
  renderVirtualList();
}

// ---------- Render sing-box Outbound View (Dual-State: Gate vs Live) ----------

function renderSingBoxGate() {
  const dict = u();
  if (!els.sbGate) return;
  els.sbGate.innerHTML = `
    <div class="sb-gate-card">
      <span class="sb-gate-badge">${escapeHTML(dict.sbGateBadge)}</span>
      <h2 class="sb-gate-title">${escapeHTML(dict.sbGateTitle)}</h2>
      <p class="sb-gate-desc">${escapeHTML(dict.sbGateDesc)}</p>
      <div class="sb-gate-contact">
        <span class="sb-gate-contact-label">${escapeHTML(dict.sbGateContactLabel)}</span>
        <span class="sb-gate-contact-id mono selectable">${escapeHTML(dict.sbGateContactId)}</span>
      </div>
      <div class="sb-gate-feats">
        <div class="sb-gate-feat">
          <div class="sb-gate-feat-title">${escapeHTML(dict.sbGateFeat1Title)}</div>
          <div class="sb-gate-feat-desc">${escapeHTML(dict.sbGateFeat1Desc)}</div>
        </div>
        <div class="sb-gate-feat">
          <div class="sb-gate-feat-title">${escapeHTML(dict.sbGateFeat2Title)}</div>
          <div class="sb-gate-feat-desc">${escapeHTML(dict.sbGateFeat2Desc)}</div>
        </div>
        <div class="sb-gate-feat">
          <div class="sb-gate-feat-title">${escapeHTML(dict.sbGateFeat3Title)}</div>
          <div class="sb-gate-feat-desc">${escapeHTML(dict.sbGateFeat3Desc)}</div>
        </div>
      </div>
      <div class="sb-gate-foot">${escapeHTML(dict.sbGateFoot)}</div>
    </div>
  `;
}

function renderSingBoxView() {
  const dict = u();
  const ov = state.data?.overview || {};
  const enabled = Boolean(ov.singBoxEnabled);
  if (els.sbGate) els.sbGate.hidden = enabled;
  if (els.sbLive) els.sbLive.hidden = !enabled;
  if (!enabled) {
    renderSingBoxGate();
    return;
  }

  const domains = state.data?.singBoxDomains || [];
  const alerts = state.data?.singBoxAlerts || [];
  const nonComp = Number(ov.singBoxNonCompliantCount || 0);

  const isDanger = nonComp > 0;
  els.sbBanner.classList.toggle('is-danger', isDanger);
  els.sbBannerDot.classList.toggle('is-safe', !isDanger);
  els.sbBannerDot.classList.toggle('is-danger', isDanger);
  els.sbBannerTitle.textContent = isDanger
    ? dict.sbDangerTitle(nonComp)
    : dict.sbSafeTitle;
  els.sbBannerSub.textContent = dict.sbBannerSub(formatNumber(ov.singBoxTotalConns), domains.length, ov.singBoxLastIface);

  const anth = ov.singBoxAnthropicConns || 0;
  const brow = ov.singBoxBrowserConns || 0;
  const other = Math.max(0, (ov.singBoxTotalConns || 0) - anth - brow);
  els.sbRatioBar.innerHTML = `
    <span style="flex:${Math.max(1, anth)};background:var(--green)"></span>
    <span style="flex:${Math.max(1, brow)};background:var(--amber)"></span>
    <span style="flex:${Math.max(1, other)};background:var(--blue)"></span>
  `;
  els.sbRatioLegend.innerHTML = `
    <span>${escapeHTML(dict.sbRatioAnthropic(formatNumber(anth)))}</span>
    <span>${escapeHTML(dict.sbRatioBrowser(formatNumber(brow)))}</span>
    <span>${escapeHTML(dict.sbRatioOther(formatNumber(other)))}</span>
  `;

  // Filter domains
  const q = state.sbQuery.trim().toLowerCase();
  const filtered = domains.filter((item) => {
    if (state.sbCategory !== 'all' && item.category !== state.sbCategory) return false;
    if (q && !item.host.toLowerCase().includes(q) && !item.outbound.toLowerCase().includes(q)) return false;
    return true;
  });

  els.sbDomainTbody.innerHTML = filtered
    .map((item) => {
      const cat = DOMAIN_CATEGORY_META[item.category] || DOMAIN_CATEGORY_META.other;
      const outBadge = item.isNonCompliant
        ? `<span class="badge badge-high">${escapeHTML(item.outbound)}</span>`
        : `<span class="badge badge-safe">${escapeHTML(dict.safeOutboundBadge)}</span>`;
      return `<tr>
        <td class="mono selectable">${escapeHTML(item.host)}</td>
        <td><span class="badge badge-${cat.tone}">${escapeHTML(cat.label)}</span></td>
        <td>${outBadge}</td>
        <td class="num-col tabular">${formatNumber(item.count)}</td>
        <td class="tabular" style="color:var(--text-tertiary)">${formatDateTime(item.lastTs, state.tz, false)}</td>
      </tr>`;
    })
    .join('') || `<tr><td colspan="5" class="empty-state">${escapeHTML(dict.noMatchingDomains)}</td></tr>`;

  // Alerts list
  els.sbAlertCount.textContent = formatNumber(alerts.length);
  els.sbAlertsList.innerHTML = alerts.length
    ? alerts
        .map((a) => {
          const isCrit = a.level === 'CRITICAL' || a.kind === 'non_compliant_outbound';
          return `<div class="alert-item${isCrit ? ' is-critical' : ''}">
            <div class="alert-top tabular">
              <span class="badge ${isCrit ? 'badge-high' : 'badge-neutral'}">${escapeHTML(a.level)} · ${escapeHTML(a.kind)}</span>
              <span>${formatDateTime(a.ts, state.tz, true)}</span>
            </div>
            <div class="alert-msg mono selectable">${escapeHTML(a.message)}</div>
          </div>`;
        })
        .join('')
    : `<div class="empty-state">${escapeHTML(dict.noAlertsRecorded)}</div>`;
}

// ---------- Data Loading & Refresh ----------

function renderAll(data, { preserveScroll = false } = {}) {
  state.data = data;
  renderOverviewStatic();
  renderTimelineViews();
  applyToolFilters({ preserveScroll });
  renderSingBoxView();
  if (state.selectedToolID) {
    const tc = (data.toolCalls || []).find((x) => x.id === state.selectedToolID);
    if (tc) selectTool(tc, { toggleIfSame: false });
  }
}

function setLoading(loading) {
  state.loading = loading;
  els.refreshHairline.classList.toggle('is-loading', loading);
  if (loading) spinner.start();
  else spinner.stop();
}

async function init() {
  setLoading(true);
  try {
    const prefs = await api.getPrefs();
    setLanguage(prefs.lang || getLang(), { immediate: true });
    setTimezone(prefs.tz || LOCAL_TZ_ID, { altTz: prefs.altTz || DEFAULT_ALT_TZ, sync: false, immediate: true });
    setTab('overview', true);
    const data = await api.getSummary();
    renderAll(data);
    // 总览渲染完后在独立 RootTokenWorker 线程静默预热多 Agent Token，切页秒开
    void RootTokenView.preload?.(state.tz);
  } catch (err) {
    els.topDot.classList.replace('is-safe', 'is-danger');
    els.topSub.textContent = u().loadFailed(String(err?.message || err));
  } finally {
    setLoading(false);
  }
}

async function triggerRefresh(silent = false) {
  if (state.loading) return;
  setLoading(true);
  try {
    if (state.tab === 'rootTokens') {
      const data = await RootTokenView.refresh();
      if (!silent) showToast(u().rootSyncDone(data.scanDurationMs));
      return;
    }
    const data = await api.refresh();
    state.detailCache.clear();
    renderAll(data, { preserveScroll: true });
    if (!silent) showToast(u().auditSyncDone(data.scanDurationMs));
  } catch (err) {
    if (!silent) showToast(u().refreshFailed(String(err?.message || err).slice(0, 36)));
  } finally {
    setLoading(false);
  }
}

window.addEventListener('message', (e) => {
  const msg = e.data;
  if (!msg || typeof msg !== 'object') return;
  if (msg.type === 'lightty:usage-lang' && (msg.lang === 'en' || msg.lang === 'zh')) {
    if (msg.lang !== getLang()) setLanguage(msg.lang);
  }
});

// ---------- Event Listeners ----------

els.navSwitch.addEventListener('click', (e) => {
  const btn = e.target.closest('.seg-btn');
  if (!btn || btn.dataset.tab === state.tab) return;
  setTab(btn.dataset.tab);
});

els.tzSwitch.addEventListener('click', (e) => {
  const btn = e.target.closest('.seg-btn');
  if (!btn) return;
  const target = btn.dataset.slot === 'alt' ? state.altTz : LOCAL_TZ_ID;
  if (target === state.tz) return;
  setTimezone(target, { sync: true });
});

els.tzConfigBtn?.addEventListener('click', (e) => {
  e.stopPropagation();
  setTzPopoverOpen(!state.tzPopoverOpen);
});

els.tzPresetGrid?.addEventListener('click', (e) => {
  const btn = e.target.closest('.tz-preset-btn');
  if (!btn) return;
  const iana = btn.dataset.iana;
  if (!iana) return;
  setTimezone(iana, { altTz: iana, sync: true });
  setTzPopoverOpen(false);
});

els.tzCustomForm?.addEventListener('submit', (e) => {
  e.preventDefault();
  const raw = (els.tzCustomInput?.value || '').trim();
  if (!isValidTimeZone(raw) || raw === LOCAL_TZ_ID) {
    if (els.tzCustomErr) {
      els.tzCustomErr.textContent = u().tzCustomInvalid;
      els.tzCustomErr.hidden = false;
    }
    return;
  }
  const normalized = normalizeTimeZone(raw, DEFAULT_ALT_TZ);
  setTimezone(normalized, { altTz: normalized, sync: true });
  setTzPopoverOpen(false);
});

document.addEventListener('click', (e) => {
  if (state.tzPopoverOpen && els.tzControlWrap && !els.tzControlWrap.contains?.(e.target)) {
    setTzPopoverOpen(false);
  }
});

els.ovSafetyCard?.addEventListener('click', () => {
  const ov = state.data?.overview || {};
  if (!ov.singBoxEnabled && !ov.highRiskCount) {
    setTab('singbox');
  } else if (ov.highRiskCount > 0) {
    jumpToToolsWithContext({ riskFilter: 'high' });
  } else {
    setTab('singbox');
  }
});

els.refreshBtn.addEventListener('click', () => triggerRefresh(false));
document.getElementById('minBtn')?.addEventListener('click', () => window.mygo?.window?.minimize?.());
document.getElementById('maxBtn')?.addEventListener('click', () => window.mygo?.window?.toggleMaximize?.());
document.getElementById('closeBtn')?.addEventListener('click', () => api.quitApp());

// Risk pills: click once to activate, click again to reset back to 'all'
els.riskPills.addEventListener('click', (e) => {
  const btn = e.target.closest('.pill-btn');
  if (!btn) return;
  const r = btn.dataset.risk;
  state.riskFilter = state.riskFilter === r && r !== 'all' ? 'all' : r;
  applyToolFilters();
});

els.toolNameSelect.addEventListener('change', () => {
  state.toolName = els.toolNameSelect.value;
  applyToolFilters();
});

let searchDebounce = 0;
els.searchInput.addEventListener('input', () => {
  const q = els.searchInput.value;
  state.searchQuery = q;
  els.searchClear.classList.toggle('is-visible', q.length > 0);
  clearTimeout(searchDebounce);
  if (!q.trim()) {
    state.searchMatchedIDs = null;
    applyToolFilters();
    return;
  }
  searchDebounce = setTimeout(async () => {
    try {
      const ids = await api.searchToolIDs(q.trim());
      if (state.searchQuery.trim() === q.trim()) {
        state.searchMatchedIDs = new Set(ids || []);
        applyToolFilters();
      }
    } catch {
      state.searchMatchedIDs = null;
      applyToolFilters();
    }
  }, 110);
});

els.searchClear.addEventListener('click', () => {
  els.searchInput.value = '';
  state.searchQuery = '';
  state.searchMatchedIDs = null;
  els.searchClear.classList.remove('is-visible');
  applyToolFilters();
  els.searchInput.focus();
});

// Virtual list scroll & click delegation
let scrollRaf = 0;
els.vlistViewport.addEventListener(
  'scroll',
  () => {
    if (scrollRaf) return;
    scrollRaf = requestAnimationFrame(() => {
      scrollRaf = 0;
      renderVirtualList();
    });
  },
  { passive: true }
);

els.vlistItems.addEventListener('click', (e) => {
  const row = e.target.closest('.tool-row');
  if (!row) return;
  const idx = Number(row.dataset.idx);
  const tc = state.filteredTools[idx];
  if (tc) selectTool(tc, { toggleIfSame: true });
});

els.dCloseBtn.addEventListener('click', closeDetail);

els.wrapBtn.classList.add('is-active');
els.dParams.classList.add('is-wrap');
els.wrapBtn.addEventListener('click', () => {
  state.detailWrap = !state.detailWrap;
  els.wrapBtn.classList.toggle('is-active', state.detailWrap);
  els.dParams.classList.toggle('is-wrap', state.detailWrap);
});

let copyResetTimer = 0;
els.copyParamsBtn.addEventListener('click', async () => {
  const text = els.dParams.textContent || '';
  const markCopied = () => {
    els.copyParamsBtn.classList.add('is-copied');
    els.copyBtnText.textContent = u().copied;
    clearTimeout(copyResetTimer);
    copyResetTimer = setTimeout(() => {
      els.copyParamsBtn.classList.remove('is-copied');
      els.copyBtnText.textContent = u().copyArgs;
    }, 1400);
  };
  try {
    await navigator.clipboard.writeText(text);
    markCopied();
  } catch {
    if (window.parent && window.parent !== window) {
      window.parent.postMessage({ type: 'lightty:usage-copy', text }, '*');
      markCopied();
      return;
    }
    showToast(u().copyFailedToast);
  }
});

// sing-box filters
els.sbCatPills.addEventListener('click', (e) => {
  const btn = e.target.closest('.pill-btn');
  if (!btn) return;
  const cat = btn.dataset.cat;
  state.sbCategory = state.sbCategory === cat && cat !== 'all' ? 'all' : cat;
  els.sbCatPills.querySelectorAll('.pill-btn').forEach((b) => {
    b.classList.toggle('is-active', b.dataset.cat === state.sbCategory);
  });
  renderSingBoxView();
});

els.sbSearchInput.addEventListener('input', () => {
  state.sbQuery = els.sbSearchInput.value;
  renderSingBoxView();
});

// Keyboard ergonomics (Ctrl+F, ArrowUp/Down, Esc)
window.addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
    e.preventDefault();
    if (state.tab !== 'tools') setTab('tools');
    els.searchInput.focus();
    els.searchInput.select();
    return;
  }
  if (e.key === 'Escape') {
    if (state.tzPopoverOpen) {
      e.preventDefault();
      setTzPopoverOpen(false);
      return;
    }
    if (state.selectedToolID) {
      e.preventDefault();
      closeDetail();
    }
    return;
  }
  if (state.tab === 'tools' && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
    if (document.activeElement === els.searchInput) return;
    if (!state.filteredTools.length) return;
    e.preventDefault();
    const curIdx = state.filteredTools.findIndex((x) => x.id === state.selectedToolID);
    const nextIdx =
      e.key === 'ArrowDown'
        ? Math.min(state.filteredTools.length - 1, curIdx + 1)
        : Math.max(0, curIdx <= 0 ? 0 : curIdx - 1);
    const target = state.filteredTools[nextIdx];
    if (target) {
      selectTool(target, { toggleIfSame: false });
      const top = nextIdx * ROW_HEIGHT;
      const vp = els.vlistViewport;
      if (top < vp.scrollTop) vp.scrollTop = top;
      else if (top + ROW_HEIGHT > vp.scrollTop + vp.clientHeight) vp.scrollTop = top + ROW_HEIGHT - vp.clientHeight;
    }
  }
});

// Go sync event
api.onEvent('audit:data', (data) => {
  if (data) {
    state.detailCache.clear();
    renderAll(data, { preserveScroll: true });
  }
});

const syncLayoutOnResize = () => {
  if (window.innerWidth === 0 || window.innerHeight === 0) return;
  updateSegmentedThumb(els.navSwitch, true);
  updateSegmentedThumb(els.tzSwitch, true);
  if (state.tab === 'tools') renderVirtualList();
};
window.addEventListener('resize', syncLayoutOnResize);
if (typeof ResizeObserver === 'function' && document.body) {
  new ResizeObserver(syncLayoutOnResize).observe(document.body);
}

export const AuditInspectorView = {
  accept(data) {
    state.detailCache.clear();
    renderAll(data, { preserveScroll: true });
  },
  setLang(lang) {
    setLanguage(lang, { immediate: true });
  },
  setTab(tab) {
    setTab(tab, true);
  },
  selectTool(tc) {
    return selectTool(tc, { toggleIfSame: false });
  },
};

syncReduceMotionAttr();
initTrendInteractions();

if (!window.__LIGHTTY_NO_AUTO_INIT__) {
  init();

  // Gentle silent incremental refresh every 60s without resetting scroll or filters
  // Embedded inside Lightty: skip polling when the dashboard iframe is hidden.
  const pollTimer = setInterval(() => {
    if (document.hidden || window.innerWidth === 0 || window.innerHeight === 0) return;
    triggerRefresh(true);
  }, 60000);
  pollTimer.unref?.();
}

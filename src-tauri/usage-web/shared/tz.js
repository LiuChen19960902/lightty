// Shared timezone, formatting, and risk label utilities (local + user-configurable IANA timezone, bilingual EN/ZH).
import { u } from './i18n.js';

export const LOCAL_TZ_ID = 'local';
export const DEFAULT_ALT_TZ = 'UTC';

const PRESET_IANAS = [
  'UTC',
  'Asia/Shanghai',
  'Asia/Tokyo',
  'Asia/Singapore',
  'Europe/London',
  'Europe/Berlin',
  'America/New_York',
  'America/Los_Angeles',
  'Australia/Sydney',
];

export function getTimezonePresets() {
  const dict = u();
  return PRESET_IANAS.map((iana) => {
    const p = dict.tzPresets?.[iana] || { short: iana, name: iana };
    return { iana, short: p.short, name: p.name };
  });
}

const LEGACY_ALIAS = {
  bj: 'Asia/Shanghai',
  la: 'America/Los_Angeles',
};

const fmtCache = new Map();

function systemIanaTimeZone() {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  } catch {
    return 'UTC';
  }
}

export function isValidTimeZone(tz) {
  if (typeof tz !== 'string') return false;
  const trimmed = tz.trim();
  if (!trimmed || trimmed.length > 64) return false;
  if (trimmed === LOCAL_TZ_ID) return true;
  const target = LEGACY_ALIAS[trimmed] || trimmed;
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: target });
    return true;
  } catch {
    return false;
  }
}

export function normalizeTimeZone(tz, fallback = LOCAL_TZ_ID) {
  if (typeof tz !== 'string') return fallback;
  const trimmed = tz.trim();
  if (!trimmed) return fallback;
  if (trimmed === LOCAL_TZ_ID) return LOCAL_TZ_ID;
  const mapped = LEGACY_ALIAS[trimmed] || trimmed;
  return isValidTimeZone(mapped) ? mapped : fallback;
}

function formatUtcOffset(iana) {
  try {
    const parts = new Intl.DateTimeFormat('en-US', {
      timeZone: iana,
      timeZoneName: 'shortOffset',
    }).formatToParts(new Date());
    const raw = parts.find((p) => p.type === 'timeZoneName')?.value || 'UTC';
    return raw.replace(/^GMT/, 'UTC') || 'UTC';
  } catch {
    return 'UTC';
  }
}

export function getTimezoneInfo(tzKey) {
  const dict = u();
  const normalized = normalizeTimeZone(tzKey, LOCAL_TZ_ID);
  const isLocal = normalized === LOCAL_TZ_ID;
  const iana = isLocal ? systemIanaTimeZone() : normalized;
  const offset = formatUtcOffset(iana);
  const preset = dict.tzPresets?.[iana];

  let short;
  let label;
  if (isLocal) {
    short = dict.tzLocalShort;
    const city = preset ? preset.short : iana.split('/').pop().replace(/_/g, ' ');
    label = dict.tzLocalLabel(city, offset);
  } else if (preset) {
    short = preset.short;
    label = iana === 'UTC' ? 'UTC (UTC+0)' : `${preset.short} (${offset})`;
  } else {
    short = iana.split('/').pop().replace(/_/g, ' ');
    label = `${short} (${iana} · ${offset})`;
  }

  return {
    id: normalized,
    iana,
    short,
    label,
    offset,
    tag: isLocal ? dict.tzLocalTag(offset) : short === 'UTC' ? 'UTC' : `${short} ${offset}`,
  };
}

function getFormatter(iana, optsKey, opts) {
  const k = `${iana}|${optsKey}`;
  let f = fmtCache.get(k);
  if (!f) {
    f = new Intl.DateTimeFormat('en-CA', { timeZone: iana, ...opts });
    fmtCache.set(k, f);
  }
  return f;
}

export function formatDayKey(unixSec, tzKey) {
  if (!unixSec) return '';
  const { iana } = getTimezoneInfo(tzKey);
  return getFormatter(iana, 'day', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
  }).format(new Date(unixSec * 1000));
}

export function getHourInTZ(unixSec, tzKey) {
  if (!unixSec) return 0;
  const { iana } = getTimezoneInfo(tzKey);
  const h = Number(
    getFormatter(iana, 'hour', {
      hour: '2-digit',
      hourCycle: 'h23',
    }).format(new Date(unixSec * 1000))
  );
  return Number.isFinite(h) ? h % 24 : 0;
}

export function formatDateTime(unixSec, tzKey, includeSeconds = true) {
  if (!unixSec) return '—';
  const { iana } = getTimezoneInfo(tzKey);
  const parts = getFormatter(iana, includeSeconds ? 'dts' : 'dt', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    ...(includeSeconds ? { second: '2-digit' } : {}),
    hourCycle: 'h23',
  }).formatToParts(new Date(unixSec * 1000));
  const map = Object.fromEntries(parts.map((p) => [p.type, p.value]));
  return includeSeconds
    ? `${map.month}-${map.day} ${map.hour}:${map.minute}:${map.second}`
    : `${map.month}-${map.day} ${map.hour}:${map.minute}`;
}

export function formatShortDate(dayKey) {
  if (!dayKey || dayKey.length < 10) return dayKey || '—';
  return dayKey.slice(5);
}

// Compute active days, 24h distribution, per-day hourly curves, routine band,
// off-hours anomalies, and streak stats in <2ms for instant timezone switching.
export function computeTimelineStats(timeline, tzKey) {
  const hours = new Array(24).fill(0);
  const daysMap = new Map();
  const dayOutTokMap = new Map();
  const dayTotTokMap = new Map();
  const dayHoursMap = new Map();
  const hourDayPresence = Array.from({ length: 24 }, () => new Set());
  let minDay = '';
  let maxDay = '';

  for (let i = 0; i < timeline.length; i++) {
    const pt = timeline[i];
    if (!pt || !pt.ts) continue;
    const h = getHourInTZ(pt.ts, tzKey);
    hours[h]++;
    const day = formatDayKey(pt.ts, tzKey);
    daysMap.set(day, (daysMap.get(day) || 0) + 1);
    if (pt.o) dayOutTokMap.set(day, (dayOutTokMap.get(day) || 0) + pt.o);
    if (pt.t) dayTotTokMap.set(day, (dayTotTokMap.get(day) || 0) + pt.t);
    hourDayPresence[h].add(day);

    let arr = dayHoursMap.get(day);
    if (!arr) {
      arr = new Array(24).fill(0);
      dayHoursMap.set(day, arr);
    }
    arr[h]++;

    if (!minDay || day < minDay) minDay = day;
    if (!maxDay || day > maxDay) maxDay = day;
  }

  const maxHourVal = Math.max(1, ...hours);
  let peakHour = 0;
  for (let h = 1; h < 24; h++) {
    if (hours[h] > hours[peakHour]) peakHour = h;
  }

  let winStart = peakHour;
  let winEnd = peakHour;
  if (hours[peakHour] > 0) {
    const threshold = Math.max(1, hours[peakHour] * 0.2);
    while (winStart > 0 && hours[winStart - 1] >= threshold) winStart--;
    while (winEnd < 23 && hours[winEnd + 1] >= threshold) winEnd++;
  }

  const days = Array.from(daysMap.entries())
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([day, count]) => ({ day, count }));

  const activeDayCount = days.length;
  const routineMinDays = activeDayCount >= 4 ? Math.max(2, Math.ceil(activeDayCount * 0.14)) : 1;
  const routineHours = new Array(24).fill(false);
  for (let h = 0; h < 24; h++) {
    if (hourDayPresence[h].size >= routineMinDays) {
      routineHours[h] = true;
    }
  }

  const isNearRoutine = (h) => {
    if (routineHours[h]) return true;
    return routineHours[(h + 23) % 24] || routineHours[(h + 1) % 24];
  };

  let maxSingleDayHour = 1;
  const anomalies = [];
  const anomalyDaySet = new Set();
  const dailySeries = days.map(({ day, count }) => {
    const hArr = dayHoursMap.get(day) || new Array(24).fill(0);
    const dayAnomalies = [];
    for (let h = 0; h < 24; h++) {
      if (hArr[h] > maxSingleDayHour) maxSingleDayHour = hArr[h];
      if (hArr[h] > 0 && activeDayCount >= 3 && !isNearRoutine(h)) {
        dayAnomalies.push({ day, hour: h, count: hArr[h] });
        anomalies.push({ day, hour: h, count: hArr[h] });
        anomalyDaySet.add(day);
      }
    }
    return {
      day,
      total: count,
      hours: hArr,
      anomalies: dayAnomalies,
      hasAnomaly: dayAnomalies.length > 0,
    };
  });

  let longestStreak = 0;
  let curStreak = 0;
  let prevDateMs = null;
  for (const d of days) {
    const ms = Date.parse(`${d.day}T00:00:00Z`);
    if (prevDateMs !== null && Math.round((ms - prevDateMs) / 86400000) === 1) {
      curStreak++;
    } else {
      curStreak = 1;
    }
    if (curStreak > longestStreak) longestStreak = curStreak;
    prevDateMs = ms;
  }

  const routineSpans = [];
  let spanS = -1;
  for (let h = 0; h < 24; h++) {
    if (routineHours[h] && spanS === -1) spanS = h;
    if ((!routineHours[h] || h === 23) && spanS !== -1) {
      const spanE = routineHours[h] ? h : h - 1;
      routineSpans.push([spanS, spanE]);
      spanS = -1;
    }
  }

  return {
    activeDays: activeDayCount,
    minDay,
    maxDay,
    hours,
    maxHourVal,
    peakHour,
    peakWindowText:
      hours[peakHour] > 0
        ? `${String(winStart).padStart(2, '0')}:00–${String(winEnd + 1).padStart(2, '0')}:00`
        : u().noActivity,
    days,
    daysMap,
    dayOutTokMap,
    dayTotTokMap,
    dailySeries,
    maxSingleDayHour,
    routineHours,
    routineSpans,
    anomalies,
    anomalyDaySet,
    longestStreak,
    latestStreak: curStreak,
  };
}

const TAG_TONES = {
  windows_interop: 'high',
  proxy_tamper: 'high',
  browser_bypass: 'high',
  browser_no_wrapper: 'high',
  sensitive_path: 'high',
  browser: 'medium',
  proxy_env: 'medium',
  ip_probe: 'medium',
  network_cli: 'low',
  external_url: 'low',
  webfetch: 'low',
  websearch: 'low',
  subagent: 'low',
};

export const TAG_META = new Proxy(
  {},
  {
    get(_, prop) {
      if (typeof prop !== 'string' || !(prop in TAG_TONES)) return undefined;
      return { label: u().tags[prop] || prop, tone: TAG_TONES[prop] };
    },
  }
);

const DOMAIN_CAT_TONES = {
  anthropic: 'safe',
  browser_cdn: 'medium',
  dev_pkg: 'low',
  ip_probe: 'high',
  other: 'neutral',
};

export const DOMAIN_CATEGORY_META = new Proxy(
  {},
  {
    get(_, prop) {
      if (typeof prop !== 'string' || !(prop in DOMAIN_CAT_TONES)) return undefined;
      return { label: u().domainCategories[prop] || prop, tone: DOMAIN_CAT_TONES[prop] };
    },
  }
);

export function modelColor(modelId) {
  if (!modelId) return '#64748b';
  const m = modelId.toLowerCase();
  if (m.includes('opus')) return '#9333ea';
  if (m.includes('sonnet')) return '#007aff';
  if (m.includes('haiku')) return '#16a34a';
  if (m.includes('fable')) return '#d97706';
  return '#0284c7';
}

export function shortModelName(modelId) {
  if (!modelId) return u().unknown;
  const m = modelId.toLowerCase();
  if (m.includes('opus')) return 'Opus';
  if (m.includes('sonnet')) return 'Sonnet';
  if (m.includes('haiku')) return 'Haiku';
  if (m.includes('fable')) return 'Fable';
  return modelId;
}

export function formatNumber(n) {
  return Number(n || 0).toLocaleString('en-US');
}

export function formatTokens(n) {
  const v = Number(n || 0);
  if (v >= 1e9) return `${(v / 1e9).toFixed(2)}B`;
  if (v >= 1e6) return `${(v / 1e6).toFixed(2)}M`;
  if (v >= 1e3) return `${(v / 1e3).toFixed(1)}K`;
  return String(Math.round(v));
}

export function formatUsd(amount) {
  const v = Number(amount || 0);
  if (!Number.isFinite(v) || v <= 0) return '—';
  return `$${v.toFixed(2)}`;
}

export function formatPayback(ratio) {
  const r = Number(ratio || 0);
  if (!Number.isFinite(r) || r <= 0) return '0.0x';
  if (r >= 10) return `${r.toFixed(1)}x`;
  return `${r.toFixed(1)}x`;
}

export function escapeHTML(str) {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

// Unified Apple-grade motion helpers: interruptible, GPU-only, reduce-motion aware.

export function prefersReducedMotion() {
  if (window.mygo?.preferences?.reduceMotion) return true;
  return window.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches || false;
}

export function syncReduceMotionAttr() {
  const apply = () => {
    document.documentElement.dataset.reduceMotion = prefersReducedMotion() ? 'true' : 'false';
  };
  apply();
  window.matchMedia?.('(prefers-reduced-motion: reduce)')?.addEventListener?.('change', apply);
  window.mygo?.on?.('mygo:preferences', apply);
}

// Smoothly interpolates numeric KPI values without layout jitter (tabular-nums).
// Interruptible: calling again cancels the previous rAF cleanly from the current visible value.
const activeTweens = new WeakMap();

export function tweenNumber(el, target, { duration = 260, suffix = '', format = true } = {}) {
  if (!el) return;
  const prev = activeTweens.get(el);
  if (prev) cancelAnimationFrame(prev.raf);

  const toVal = Number(target) || 0;
  const fromVal = prev ? prev.current : Number(el.dataset.numVal ?? toVal);
  el.dataset.numVal = String(toVal);

  const render = (v) => {
    const rounded = Math.round(v);
    el.textContent = (format ? rounded.toLocaleString('en-US') : String(rounded)) + suffix;
  };

  if (prefersReducedMotion() || fromVal === toVal) {
    render(toVal);
    activeTweens.delete(el);
    return;
  }

  const start = performance.now();
  const state = { raf: 0, current: fromVal };
  activeTweens.set(el, state);

  const step = (now) => {
    const t = Math.min(1, (now - start) / duration);
    // Out-expo decelerating curve matching --ease-snappy
    const eased = t === 1 ? 1 : 1 - Math.pow(2, -10 * t);
    const val = fromVal + (toVal - fromVal) * eased;
    state.current = val;
    render(val);
    if (t < 1) {
      state.raf = requestAnimationFrame(step);
    } else {
      activeTweens.delete(el);
    }
  };
  state.raf = requestAnimationFrame(step);
}

// Positions the sliding pill thumb inside any `.segmented` control using GPU transform.
export function updateSegmentedThumb(container, immediate = false) {
  if (!container) return;
  const thumb = container.querySelector('.segmented-thumb');
  const active = container.querySelector('.seg-btn.is-active');
  if (!thumb || !active) return;

  const cRect = container.getBoundingClientRect();
  const aRect = active.getBoundingClientRect();
  const x = aRect.left - cRect.left;
  const w = aRect.width;

  if (immediate || prefersReducedMotion()) {
    const prevTrans = thumb.style.transition;
    thumb.style.transition = 'none';
    thumb.style.width = `${w}px`;
    thumb.style.transform = `translate3d(${x}px, 0, 0)`;
    thumb.offsetHeight; // commit immediate layout once
    thumb.style.transition = prevTrans;
    return;
  }
  thumb.style.width = `${w}px`;
  thumb.style.transform = `translate3d(${x}px, 0, 0)`;
}

// Continuous smooth icon spinner that lands gracefully on a full 360° turn when stopped.
export function createSmoothSpinner(svgEl) {
  let spinning = false;
  let angle = 0;
  let lastTime = 0;
  let raf = 0;
  let targetAngle = null;

  const tick = (now) => {
    if (!lastTime) lastTime = now;
    const dt = Math.min(48, now - lastTime) / 1000;
    lastTime = now;

    if (spinning) {
      angle += dt * 420; // brisk yet calm rotation
      svgEl.style.transform = `rotate(${angle}deg)`;
      raf = requestAnimationFrame(tick);
      return;
    }

    if (targetAngle !== null) {
      const rem = targetAngle - angle;
      if (rem <= 1.2) {
        angle = targetAngle % 360;
        svgEl.style.transform = `rotate(${angle}deg)`;
        targetAngle = null;
        raf = 0;
        return;
      }
      angle += Math.max(rem * 0.22, dt * 160);
      if (angle > targetAngle) angle = targetAngle;
      svgEl.style.transform = `rotate(${angle}deg)`;
      raf = requestAnimationFrame(tick);
    }
  };

  return {
    start() {
      if (!svgEl || prefersReducedMotion()) return;
      spinning = true;
      targetAngle = null;
      lastTime = 0;
      if (!raf) raf = requestAnimationFrame(tick);
    },
    stop() {
      if (!svgEl) return;
      spinning = false;
      if (prefersReducedMotion()) {
        svgEl.style.transform = 'rotate(0deg)';
        return;
      }
      targetAngle = Math.ceil(angle / 360) * 360;
      if (targetAngle - angle < 45) targetAngle += 360;
      if (!raf) {
        lastTime = 0;
        raf = requestAnimationFrame(tick);
      }
    },
  };
}

// Lightweight toast feedback
let toastTimer = 0;
export function showToast(msg, duration = 1700) {
  const el = document.getElementById('toast');
  if (!el) return;
  el.textContent = msg;
  el.classList.add('is-visible');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove('is-visible'), duration);
}

// Unified API bridge: uses window.mygo IPC inside desktop app, falls back to relative ./api/* inside Lightty.
export const api = {
  isDesktop() {
    return typeof window.mygo?.call === 'function';
  },
  async getSummary() {
    if (this.isDesktop()) return window.mygo.call('AuditService.GetSummary');
    const r = await fetch('./api/summary');
    if (!r.ok) throw new Error(await r.text());
    return r.json();
  },
  async refresh() {
    if (this.isDesktop()) return window.mygo.call('AuditService.Refresh');
    const r = await fetch('./api/refresh', { method: 'POST' });
    if (!r.ok) throw new Error(await r.text());
    return r.json();
  },
  async getToolDetail(id) {
    if (this.isDesktop()) return window.mygo.call('AuditService.GetToolDetail', id);
    const r = await fetch(`./api/tool?id=${encodeURIComponent(id)}`);
    if (!r.ok) throw new Error(await r.text());
    return r.json();
  },
  async searchToolIDs(query) {
    if (this.isDesktop()) return window.mygo.call('AuditService.SearchToolIDs', query);
    const r = await fetch(`./api/search?q=${encodeURIComponent(query)}`);
    if (!r.ok) throw new Error(await r.text());
    return r.json();
  },
  async quitApp() {
    if (this.isDesktop()) return window.mygo.call('AuditService.QuitApp');
    return false;
  },
  async getPrefs() {
    if (this.isDesktop()) return window.mygo.call('AuditService.GetPrefs');
    const params = new URLSearchParams(window.location.search);
    const tz = params.get('tz') || localStorage.getItem('lightty_usage_tz') || 'local';
    const altTz = params.get('altTz') || localStorage.getItem('lightty_usage_alt_tz') || 'UTC';
    const rawLang = params.get('lang') || localStorage.getItem('lightty_usage_lang') || 'en';
    const lang = rawLang === 'zh' ? 'zh' : 'en';
    return { tz, altTz, lang };
  },
  async setTimezone(tz, altTz) {
    localStorage.setItem('lightty_usage_tz', tz);
    if (altTz) localStorage.setItem('lightty_usage_alt_tz', altTz);
    if (window.parent && window.parent !== window) {
      window.parent.postMessage({ type: 'lightty:usage-tz', tz, altTz }, '*');
    }
    if (this.isDesktop()) return window.mygo.call('AuditService.SetTimezone', tz);
    return tz;
  },
  onEvent(name, handler) {
    if (typeof window.mygo?.on === 'function') {
      return window.mygo.on(name, handler);
    }
    return () => {};
  },
};

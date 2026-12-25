// Real-data adapter for the React UI.
// Fetches /api/* endpoints and shapes them into the MOCK_DATA contract the
// React component expects. Imported for side effects by entry.jsx — it
// resolves window.DATA_READY before mounting and exposes window.RELOAD_DATA
// for range switches and SSE refreshes.

import { EMPTY_DATA, buildMockData } from "./mock-data.js";
import { pickEntries, pickStaticEntries } from "./sse-dispatch.js";

const j = async (url) => {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${url} ${r.status}`);
  return r.json();
};

const isoDaysAgo = (n) => {
  const d = new Date();
  d.setDate(d.getDate() - n);
  d.setHours(0, 0, 0, 0);
  return d.toISOString();
};

const RANGE_DAYS = { "1d": 1, "7d": 7, "30d": 30, "90d": 90, "all": null };
const RANGE_PLUS = { "1d": "7d", "7d": "30d", "30d": "90d", "90d": "all", "all": "all" };

// Build the `?since=&until=` query suffix for a range that may be either a
// preset (since-only) or "custom" (since + until from the user-picked dates).
const rangeQuery = (rangeSince, rangeUntil) => {
  const parts = [];
  if (rangeSince) parts.push(`since=${encodeURIComponent(rangeSince)}`);
  if (rangeUntil) parts.push(`until=${encodeURIComponent(rangeUntil)}`);
  return parts.length ? `?${parts.join("&")}` : "";
};
const _plusKey = () => RANGE_PLUS[currentRange] || "all";
const _plusSince = () => {
  const days = RANGE_DAYS[_plusKey()];
  return days == null ? null : isoDaysAgo(days);
};

let currentRange = "30d";
let currentPromptQuery = "";
let currentProvider = "all";
let _customSince = null;
let _customUntil = null;

// Append `provider=` to an existing URL (which may or may not already have
// a query string). "all" / falsy = no-op since the backend treats absence
// as "no filter".
const withProvider = (url) => {
  if (!currentProvider || currentProvider === "all") return url;
  const sep = url.includes("?") ? "&" : "?";
  return `${url}${sep}provider=${encodeURIComponent(currentProvider)}`;
};

// Endpoint registry. Each entry declares:
//   key       — slot in MOCK_DATA the result lands in
//   url(ctx)  — URL builder, given { rangeSince, range }
//   trigger   — "any" | "static" | "sessions" | "projects" | "models" | "days"
//   windowSince(range) — only for ["days"]; returns ISO since-bound or null
//   first      — needed by the first screen; the bootstrap paints once these land
//                (never a route that writes: it can wait on the running scan)
//   fallback() — only for endpoints that may legitimately 404 / error; called on fetch failure
//
// loadAll runs every entry. (Tasks 4–5 add loadDelta + loadStatic.)
// Long-window reports (30d, closed past windows, tips): refetched on a scan
// at most this often. Range changes, reloads and midnight still refetch them.
const SLOW_MS = 10 * 60_000;

const REG = [
  { key: "overviewAll", first: true,   trigger: "any",   url: () => withProvider("/api/overview") },
  { key: "overview30", first: true,    trigger: "days",  windowSince: () => isoDaysAgo(30), url: () => withProvider(`/api/overview?since=${encodeURIComponent(isoDaysAgo(30))}`) },
  { key: "overview7", first: true,     trigger: "days",  windowSince: () => isoDaysAgo(7),  url: () => withProvider(`/api/overview?since=${encodeURIComponent(isoDaysAgo(7))}`) },
  { key: "overviewToday", first: true, trigger: "days",  windowSince: () => isoDaysAgo(0),  url: () => withProvider(`/api/overview?since=${encodeURIComponent(isoDaysAgo(0))}`) },
  { key: "overviewYday", first: true,  trigger: "days",  windowSince: () => isoDaysAgo(1),  url: () => withProvider(`/api/overview?since=${encodeURIComponent(isoDaysAgo(1))}&until=${encodeURIComponent(isoDaysAgo(0))}`) },
  { key: "overviewRange", first: true, trigger: "days",  windowSince: (r) => r, url: ({ rangeSince, rangeUntil }) => withProvider(`/api/overview${rangeQuery(rangeSince, rangeUntil)}`) },
  { key: "overviewPlus", first: true,  trigger: "days",  windowSince: () => _plusSince(), url: ({ plusSince }) => withProvider(`/api/overview${plusSince ? `?since=${encodeURIComponent(plusSince)}` : ""}`) },
  { key: "daily", first: true,         trigger: "days",  windowSince: (r) => r, url: ({ rangeSince, rangeUntil }) => withProvider(`/api/daily${rangeQuery(rangeSince, rangeUntil)}`) },
  { key: "dailyPlus", first: true,     trigger: "days",  windowSince: () => _plusSince(), url: ({ plusSince }) => withProvider(`/api/daily${plusSince ? `?since=${encodeURIComponent(plusSince)}` : ""}`) },
  { key: "projects", first: true,      trigger: "projects", url: ({ rangeSince, rangeUntil }) => withProvider(`/api/projects${rangeQuery(rangeSince, rangeUntil)}`) },
  { key: "tools",         trigger: "any",   url: ({ rangeSince, rangeUntil }) => withProvider(`/api/tools${rangeQuery(rangeSince, rangeUntil)}`) },
  { key: "sessionsRaw",   trigger: "sessions", url: ({ rangeSince, rangeUntil }) => withProvider(`/api/sessions${rangeQuery(rangeSince, rangeUntil)}${rangeQuery(rangeSince, rangeUntil) ? "&" : "?"}limit=50`) },
  { key: "topSessionsRaw", trigger: "sessions", url: () => withProvider(`/api/sessions?order=cost&limit=50`), fallback: () => [] },
  { key: "skills",        trigger: "any",   url: ({ rangeSince, rangeUntil }) => withProvider(`/api/skills${rangeQuery(rangeSince, rangeUntil)}`) },
  { key: "byModel", first: true,       trigger: "models", url: ({ rangeSince, rangeUntil }) => withProvider(`/api/by-model${rangeQuery(rangeSince, rangeUntil)}`) },
  { key: "modelEfficiency", minAgeMs: SLOW_MS, trigger: "models", url: () => "/api/model_efficiency?days=30", fallback: () => [] },
  { key: "toolCosts",     minAgeMs: SLOW_MS, trigger: "any",   url: () => "/api/tool-costs?days=30", fallback: () => ({ tools: [], mcp_servers: [], total_cost_usd: 0, days: 30 }) },
  { key: "cacheStats",    minAgeMs: SLOW_MS, trigger: "days",  url: () => "/api/cache-stats?days=30", fallback: () => ({ days: [], avg_7d: 0, avg_30d: 0 }) },
  { key: "burnRate", first: true,      trigger: "days",  url: () => "/api/burn-rate?window_days=7", fallback: () => null },
  { key: "anomalies",     minAgeMs: SLOW_MS, trigger: "sessions", url: () => "/api/anomalies?days=30&k=3", fallback: () => [] },
  { key: "prompts",       trigger: "sessions", url: ({ rangeSince, rangeUntil, promptQuery }) => {
      const parts = [];
      if (rangeSince) parts.push(`since=${encodeURIComponent(rangeSince)}`);
      if (rangeUntil) parts.push(`until=${encodeURIComponent(rangeUntil)}`);
      if (promptQuery) parts.push(`q=${encodeURIComponent(promptQuery)}`);
      parts.push("limit=50", "sort=tokens");
      return withProvider(`/api/prompts?${parts.join("&")}`);
    } },
  { key: "hourlyRaw", first: true,     trigger: "days",  windowSince: () => isoDaysAgo(1), url: () => withProvider("/api/hourly?hours=24"), fallback: () => [] },
  { key: "activityRaw",   trigger: "any",   url: () => withProvider("/api/activity?days=7"), fallback: () => [] },
  { key: "recentPromptsRaw", trigger: "sessions", url: () => withProvider("/api/prompts?sort=recent&limit=5"), fallback: () => [] },
  { key: "prevWeekOv",    minAgeMs: SLOW_MS, trigger: "days",  windowSince: () => isoDaysAgo(14), url: () => withProvider(`/api/overview?since=${encodeURIComponent(isoDaysAgo(14))}&until=${encodeURIComponent(isoDaysAgo(7))}`), fallback: () => ({}) },
  { key: "prevMonthOv",   minAgeMs: SLOW_MS, trigger: "days",  windowSince: () => isoDaysAgo(60), url: () => withProvider(`/api/overview?since=${encodeURIComponent(isoDaysAgo(60))}&until=${encodeURIComponent(isoDaysAgo(30))}`), fallback: () => ({}) },
  { key: "skillsToday",   trigger: "days",  windowSince: () => isoDaysAgo(0), url: () => withProvider(`/api/skills?since=${encodeURIComponent(isoDaysAgo(0))}`), fallback: () => [] },
  { key: "tips",          minAgeMs: SLOW_MS, trigger: "any",   url: () => "/api/tips", fallback: () => [] },
  { key: "planResp", first: true,      trigger: "static", url: () => "/api/plan",   fallback: () => ({ plan: "max" }) },
  { key: "limitsResp", first: true,    trigger: "static", url: () => "/api/limits", fallback: () => null },
  { key: "budgetResp", first: true,    trigger: "static", url: () => "/api/budget", fallback: () => null },
  { key: "budgetAlerts",  trigger: "any",    url: () => "/api/budget-alerts", fallback: () => null },
  { key: "phaseResp",     trigger: "any",   url: ({ rangeSince, rangeUntil }) => withProvider(`/api/phase-split${rangeQuery(rangeSince, rangeUntil)}`), fallback: () => null },
  { key: "tagsResp",      trigger: "static", url: () => "/api/tags", fallback: () => [] },
  { key: "prefsResp", first: true,     trigger: "static", url: () => "/api/preferences", fallback: () => null },
];

const _cache = {};   // last-known raw value per key, mutated by _fetchKeys
const _fetchedAt = {};   // epoch ms of each key's last successful fetch

// Bumped by every loadAll. Responses belonging to an older load are dropped,
// so a slow answer for the previous range can't overwrite the current one.
let _generation = 0;
let _loading = false;      // bootstrap still fetching the slower reports
let _bootstrap = null;     // its promise while in flight

async function _fetchKeys(keys, ctx) {
  const generation = _generation;
  // Entries can resolve to the same URL (the 30-day overview and the default
  // range): one request serves them all.
  const byUrl = new Map();
  const get = (url) => {
    if (!byUrl.has(url)) byUrl.set(url, j(url));
    return byUrl.get(url);
  };
  const tasks = keys.map(async (k) => {
    const entry = REG.find((e) => e.key === k);
    try {
      const v = await get(entry.url(ctx));
      if (generation !== _generation) return;
      _cache[k] = v;
      _fetchedAt[k] = Date.now();
    } catch (err) {
      if (generation !== _generation) return;
      if (entry.fallback) _cache[k] = entry.fallback();
      else throw err;
    }
  });
  await Promise.all(tasks);
}

function _ctx(range) {
  const isCustom = range === "custom";
  const days = RANGE_DAYS[range];
  const pk = isCustom ? "all" : (RANGE_PLUS[range] || "all");
  const pdays = RANGE_DAYS[pk];
  const rangeSince = isCustom ? (_customSince || null) : (days == null ? null : isoDaysAgo(days));
  return {
    range,
    rangeSince,
    rangeUntil: isCustom ? (_customUntil || null) : null,
    plusKey: pk,
    plusSince: pdays == null ? null : isoDaysAgo(pdays),
    promptQuery: currentPromptQuery || null,
  };
}

function _rebuildMockData(range) {
  window.MOCK_DATA = buildMockData(_cache, { range, plusKey: RANGE_PLUS[range] || "all", loading: _loading });
  // Notify subscribers that MOCK_DATA was mutated. React components read
  // through a Proxy so they need an external nudge to re-render after
  // SSE-driven refreshes (range-driven loads bump their own state).
  try { window.dispatchEvent(new CustomEvent("td:data")); } catch (_) {}
}

async function loadAll(range) {
  if (range !== undefined && (RANGE_DAYS[range] !== undefined || range === "custom")) {
    currentRange = range;
  }
  const generation = ++_generation;
  const r = currentRange;
  await _fetchKeys(REG.map((e) => e.key), _ctx(r));
  if (generation !== _generation) return;
  _loading = false;
  _rebuildMockData(r);
}

// First load of the page: `onFirstScreen` fires once the cheap entries the
// first screen needs have landed, then the long-window reports follow. They
// can take seconds when the database isn't in the OS cache, and waiting for
// all of them kept the window blank.
async function _bootstrapLoad(onFirstScreen) {
  const generation = ++_generation;
  const ctx = _ctx(currentRange);
  const keys = (first) => REG.filter((e) => !!e.first === first).map((e) => e.key);
  await _fetchKeys(keys(true), ctx);
  if (generation !== _generation) return;
  _loading = true;
  _rebuildMockData(ctx.range);
  onFirstScreen();
  try {
    await _fetchKeys(keys(false), ctx);
  } finally {
    if (generation === _generation) {
      _loading = false;
      _rebuildMockData(ctx.range);
    }
  }
}

// Range/provider reload for the app shell. Its mount effect asks for the very
// range the bootstrap is fetching; join that load instead of repeating it.
function reloadRange(range) {
  if (_bootstrap && range === currentRange && currentProvider === "all") return _bootstrap;
  return loadAll(range);
}

async function setCustomRange(since, until) {
  _customSince = since || null;
  _customUntil = until || null;
  if (_customSince || _customUntil) {
    await loadAll("custom");
  }
}

async function setPromptQuery(q) {
  currentPromptQuery = (q || "").trim();
  // Only the prompts endpoint depends on the query; refetch just that slice.
  await _fetchKeys(["prompts"], _ctx(currentRange));
  _rebuildMockData(currentRange);
}

async function loadDelta(hint) {
  const r = currentRange;
  const ctx = _ctx(r);
  const keys = pickEntries(REG, hint || {}, ctx.rangeSince, _fetchedAt);
  if (keys.length === 0) return;          // nothing in our view changed
  await _fetchKeys(keys, ctx);
  _rebuildMockData(r);
}

async function loadStatic() {
  const r = currentRange;
  const ctx = _ctx(r);
  await _fetchKeys(pickStaticEntries(REG), ctx);
  _rebuildMockData(r);
}

// The Live pop-out and the setup help never read MOCK_DATA. Live is even
// pre-created hidden at startup, so loading there doubled every launch query.
const _windowName = new URLSearchParams(window.location.search).get("w") || "";
const _needsData = _windowName !== "live-window" && _windowName !== "setup-help";

window.DATA_READY = !_needsData ? Promise.resolve() : new Promise((resolve) => {
  _bootstrap = _bootstrapLoad(resolve)
    .catch((err) => {
      console.error("data load failed", err);
      window.MOCK_DATA = window.MOCK_DATA || EMPTY_DATA();
    })
    .finally(() => { _bootstrap = null; resolve(); });
});

window.RELOAD_DATA   = loadAll;     // back-compat alias
window.RELOAD_RANGE  = reloadRange;
window.RELOAD_DELTA  = loadDelta;
window.RELOAD_STATIC = loadStatic;
window.SET_CUSTOM_RANGE = setCustomRange;
window.SET_PROMPT_QUERY = setPromptQuery;
// Provider filter — currentProvider is read lazily by withProvider()
// inside the REG entries, so caller doesn't need to refetch here. The
// next loadAll/loadDelta picks up the new value. App.jsx calls this
// just before RELOAD_DATA on every provider change.
window.SET_PROVIDER = (p) => { currentProvider = p || "all"; };

// Auto-refresh on local midnight rollover. All `since=isoDaysAgo(0)` URLs
// are anchored to local midnight, so a session that spans the boundary
// (e.g. opened at 23:55 and still up at 00:01) keeps showing yesterday's
// counters until the user manually reloads — including "prompts today",
// "today · live", and the widget's today tile. Scheduling a loadAll() at
// the next local midnight resets every today-anchored value at once.
//
// Reschedules itself recursively so the timer survives across days. A
// small +500ms slack avoids tripping at 23:59:59.999 and reading the
// previous day on slow clocks.
const _scheduleMidnightRefresh = () => {
  const now = new Date();
  const next = new Date(now);
  next.setHours(24, 0, 0, 500);
  const delay = Math.max(1000, next.getTime() - now.getTime());
  setTimeout(() => {
    loadAll().catch(() => {}).finally(_scheduleMidnightRefresh);
  }, delay);
};
if (_needsData) _scheduleMidnightRefresh();

// /api/stream consumer.
//
// In the 3.x Electron build the main process held the SSE connection
// and forwarded ticks to the renderer. The Tauri shell has no main-
// process bridge — the webview talks directly to the embedded server,
// so we run the SSE loop in the page itself.
//
// Plan §R1 trip wire: webkit2gtk has a documented history of dropping
// idle SSE connections. If the first attempt produces no frames within
// 90s, or three consecutive reconnects fail, we fall back to a 15s
// polling loop. The fallback never reverts to SSE in the same page
// session — a manual reload is the recovery path. That trade-off
// avoids flapping in the wild.
const SSE_RECONNECT_BASE_MS = 1000;
const SSE_RECONNECT_MAX_MS = 5000;
const SSE_FIRST_FRAME_TIMEOUT_MS = 90_000;
const POLL_FALLBACK_MS = 15_000;
const MAX_CONSECUTIVE_FAILURES = 3;

let _streamSource = null;
let _hadStream = false;
let _firstFrameTimer = null;
let _consecutiveFailures = 0;
let _pollingFallbackTimer = null;
let _freshTimer = null;

// Brand-dot freshness signal. Toggles documentElement[data-fresh] for 30s
// after a scan lands. CSS gates the brand pulse on this attribute — flat
// when stale, subtle pulse when fresh. The only motion in the system that
// communicates state, so it earns its keep.
const FRESH_WINDOW_MS = 30_000;
function _markFresh() {
  if (typeof document === "undefined") return;
  document.documentElement.dataset.fresh = "1";
  if (_freshTimer) clearTimeout(_freshTimer);
  _freshTimer = setTimeout(() => {
    delete document.documentElement.dataset.fresh;
    _freshTimer = null;
  }, FRESH_WINDOW_MS);
}

function _onPayload(payload) {
  if (!payload || typeof payload !== "object") return;
  const type = payload.type;
  // Map known events back to the existing loadDelta/loadStatic surface.
  switch (type) {
    case "scan_complete":
      // Fresh transcripts → everything in the dashboard view may have moved.
      _markFresh();
      // Pass the full payload (sessions/projects/days/models hints) so
      // pickEntries can route the refetch to the right registry slots —
      // notably the "days"-triggered overviewToday/overviewYday/daily/
      // hourlyRaw set, which would otherwise never refresh after init.
      loadDelta(payload).catch((e) => console.warn("loadDelta scan", e));
      break;
    case "scan_error":
      // `message: null` means scanning recovered. Kept out of the fetch
      // registry — it's server state pushed to us, not an endpoint.
      _cache.scanError = payload.message || null;
      _rebuildMockData(currentRange);
      break;
    case "preferences":
    case "plan":
    case "sources":
    case "tags":
    case "limits_refreshed":
      loadStatic().catch((e) => console.warn("loadStatic", e));
      break;
    default:
      // Unknown event types are forward-compatible no-ops.
      break;
  }
}

function _connectStream() {
  if (typeof EventSource !== "function") {
    _activatePollingFallback("EventSource unsupported");
    return;
  }
  try {
    _streamSource = new EventSource("/api/stream");
  } catch (err) {
    console.warn("SSE construct failed", err);
    _scheduleReconnectOrFallback();
    return;
  }

  // First-frame watchdog: if the connection opens but never delivers
  // an event in the first 90s, treat it as a wedged connection (the
  // webkit2gtk failure mode plan §R1 calls out).
  if (_firstFrameTimer) clearTimeout(_firstFrameTimer);
  _firstFrameTimer = setTimeout(() => {
    console.warn("SSE: no frames in first 90s, falling back to polling");
    _activatePollingFallback("no-frames");
  }, SSE_FIRST_FRAME_TIMEOUT_MS);

  const cancelWatchdog = () => {
    if (_firstFrameTimer) {
      clearTimeout(_firstFrameTimer);
      _firstFrameTimer = null;
    }
  };

  _streamSource.addEventListener("hello", (ev) => {
    cancelWatchdog();
    _consecutiveFailures = 0;
    // The greeting carries current scan health, so a page opening into an
    // already-broken scanner says so instead of waiting for a transition.
    try {
      const greet = JSON.parse(ev.data || "{}");
      if ((greet.scan_error || null) !== (_cache.scanError || null)) {
        _cache.scanError = greet.scan_error || null;
        _rebuildMockData(currentRange);
      }
    } catch (_) {}
    // Events published while the stream was down are gone — the bus has no
    // replay for a client that wasn't subscribed. Resync on every *re*open
    // so a dropped connection can't leave the page frozen on stale numbers.
    // Skipped on the first hello: the page's own bootstrap already ran
    // loadAll(), and the server scans before it serves anything.
    if (_hadStream) {
      loadAll().catch((e) => console.warn("loadAll reconnect", e));
    }
    _hadStream = true;
  });
  // Real events. Tauri shell's bus emits typed events; the EventSource
  // default `message` channel only receives events without a `type`
  // field, so we listen to specific names.
  [
    "scan_complete",
    "scan_error",
    "preferences",
    "plan",
    "sources",
    "tags",
    "limits_refreshed",
    "lagged",
  ].forEach(
    (name) => {
      _streamSource.addEventListener(name, (ev) => {
        cancelWatchdog();
        _consecutiveFailures = 0;
        let payload = null;
        try { payload = JSON.parse(ev.data || "{}"); } catch (_) {}
        if (name === "lagged") {
          // Server told us the listener fell behind — refetch everything.
          loadAll().catch((e) => console.warn("loadAll lagged", e));
          return;
        }
        _onPayload(Object.assign({ type: name }, payload || {}));
      });
    },
  );
  _streamSource.addEventListener("error", () => {
    cancelWatchdog();
    if (_streamSource) {
      try { _streamSource.close(); } catch (_) {}
      _streamSource = null;
    }
    _consecutiveFailures += 1;
    _scheduleReconnectOrFallback();
  });
}

function _scheduleReconnectOrFallback() {
  if (_pollingFallbackTimer) return; // already in fallback mode
  if (_consecutiveFailures >= MAX_CONSECUTIVE_FAILURES) {
    _activatePollingFallback(`${_consecutiveFailures} consecutive failures`);
    return;
  }
  const delay = Math.min(
    SSE_RECONNECT_BASE_MS * Math.pow(2, _consecutiveFailures - 1),
    SSE_RECONNECT_MAX_MS,
  );
  setTimeout(_connectStream, delay);
}

function _activatePollingFallback(reason) {
  if (_pollingFallbackTimer) return;
  console.warn(`SSE polling fallback active (${reason})`);
  if (_streamSource) {
    try { _streamSource.close(); } catch (_) {}
    _streamSource = null;
  }
  _pollingFallbackTimer = setInterval(() => {
    loadAll().catch((e) => console.warn("polling loadAll", e));
  }, POLL_FALLBACK_MS);
}

// Kick off the stream connection after the initial data load resolves
// — we don't want the first frame to land before the page renders.
if (_needsData) window.DATA_READY.finally(() => _connectStream());

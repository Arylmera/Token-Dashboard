import { test } from "node:test";
import assert from "node:assert/strict";

// What the views read: known API answers in, window.MOCK_DATA out. The clock
// and the zone are pinned because half the shapes depend on "now".
process.env.TZ = "UTC";
const RealDate = Date;
const NOW = RealDate.parse("2026-04-15T12:30:00Z");
globalThis.Date = class extends RealDate {
  constructor(...a) { a.length ? super(...a) : super(NOW); }
  static now() { return NOW; }
};

const usage = (n, extra) => ({
  input_tokens: n, output_tokens: 2 * n, cache_read_tokens: 6 * n,
  cache_create_5m_tokens: n, cache_create_1h_tokens: 2 * n, ...extra,
});
const hours = Array.from({ length: 24 }, (_, i) => ({ cost_usd: i === 20 ? 5 : 1, ...usage(i) }));
const API = {
  "/api/overview": usage(1000, { cost_usd: 100, sessions: 10, turns: 40 }),
  "/api/daily": [
    { day: "2026-04-13", input_tokens: 10, output_tokens: 20, cache_create_tokens: 30, cache_read_tokens: 7 },
    { day: "2026-04-14", input_tokens: 40, output_tokens: 50, cache_create_tokens: 90 },
  ],
  "/api/projects": [
    { project_slug: "a", project_name: "Alpha", billable_tokens: 30, sessions: 2, input_tokens: 1, output_tokens: 2, last_active: "2026-04-14T00:00:00Z" },
    { project_slug: "b", billable_tokens: 10 },
  ],
  "/api/tools": [{ tool_name: "Read", calls: 3, result_tokens: 9 }, { tool_name: "Bash" }],
  "/api/by-model": [
    { model: "claude-haiku-4-5-20251001", cost_usd: 1, ...usage(1) },
    { model: "claude-opus-4-7", cost_usd: 9, ...usage(3) },
    { model: "gpt-x", ...usage(0) },
  ],
  "/api/sessions": [
    { session_id: "0123456789ab", project_name: "Alpha", project_slug: "a", started: "2026-04-15T09:05:00Z", ended: "2026-04-15T10:00:00Z", turns: 4, tokens: 50, cost_usd: 2, model: "claude-sonnet-4-6", first_prompt: "  hi\n there ", tags: ["x"] },
    { session_id: "zz", project_slug: "b", started: "2026-04-14T23:00:00Z" },
    {},
  ],
  "/api/prompts": [
    { user_uuid: "u1", project_slug: "a", session_id: "0123456789ab", timestamp: "2026-04-15T10:30:00Z", model: "claude-fable-5", billable_tokens: 12, estimated_cost_usd: 0.5, prompt_text: "a\n\nb" },
    { user_uuid: "u2", timestamp: "2026-04-05T00:00:00Z" },
  ],
  "/api/skills": [
    { skill: "commit", invocations: 2, sessions: 1, tokens_per_call: 10, est_tokens: 0, est_cost_usd: 0.1, estimated: true },
    { skill: "refactor", invocations: 7 },
  ],
  "/api/tips": [{ key: "k", severity: "warn", title: "T", body: "B", count: 2, savings: 3 }, { key: "bare" }],
  "/api/hourly": hours,
  "/api/activity": [{ dow: 0, hour: 5, turns: 2 }, { dow: 1, hour: 0, turns: 3 }, { dow: 2, hour: 24, turns: 9 }],
  "/api/plan": { plan: "pro" },
  "/api/preferences": { theme: "dim" },
};

let copy = 0;
async function boot(over = {}, search = "") {
  const api = { ...API, ...over };
  const sources = [];
  const calls = [];
  const events = [];
  const document = { documentElement: { dataset: {} } };
  Object.assign(globalThis, {
    document,
    window: { location: { search }, dispatchEvent(e) { events.push(e.type); } },
    CustomEvent: class { constructor(type) { this.type = type; } },
    EventSource: class {
      constructor(url) { this.url = url; this.on = {}; sources.push(this); }
      addEventListener(name, fn) { this.on[name] = fn; }
      emit(name, data) { this.on[name]({ data: JSON.stringify(data ?? {}) }); }
      close() { this.closed = true; }
    },
    fetch: async (url) => {
      calls.push(url);
      const body = api[url.split("?")[0]];
      return { ok: body !== undefined, status: 404, json: async () => structuredClone(body) };
    },
  });
  const timers = [];
  globalThis.setTimeout = (fn, ms) => { const t = { fn, ms }; timers.push(t); return t; };
  globalThis.clearTimeout = (t) => { if (t) t.cleared = true; };
  globalThis.setInterval = (fn, ms) => { const t = { fn, ms, every: true }; timers.push(t); return t; };
  await import(`./api-client.js?shape=${++copy}`);
  await window.DATA_READY;
  await settle();
  return { api, sources, calls, events, timers, document, data: () => window.MOCK_DATA };
}
const settle = async () => { for (let i = 0; i < 30; i++) await new Promise((r) => setImmediate(r)); };
const day = (iso) => new RealDate(iso).toLocaleDateString(undefined, { month: "short", day: "2-digit" });

test("totals, today and week-on-week come from the overview windows", async () => {
  const d = (await boot()).data();
  // 1000 in + 2000 out + 3000 cache writes are billable, 6000 are cache reads.
  assert.deepEqual(
    [d.totals.cost, d.totals.rangeTokens, d.totals.cacheWriteTokens, d.totals.cacheHitRate, d.totals.avgTurnsPerSession],
    [100, 12000, 3000, 0.5, 4],
  );
  assert.deepEqual([d.totals.rangeKey, d.totals.rangeLabel, d.totals.plusKey, d.totals.plusLabel], ["30d", "30 days", "90d", "90 days"]);
  assert.deepEqual(d.today, {
    cost: 100, tokens: 12000, inputTokens: 1000, outputTokens: 2000,
    cacheReadTokens: 6000, cacheWriteTokens: 3000, cacheHitRate: 0.5, sessions: 10,
  });
  assert.deepEqual(d.wow, { current: 100, previous: 100, delta: 0, pct: 0 });
  assert.deepEqual(d.promptsToday, { count: 40, avgCost: 2.5, totalCost: 100 });
  assert.deepEqual(d.plan, { plan: "pro" });
});

test("daily and project costs are the priced ones, most expensive project first", async () => {
  const d = (await boot({
    "/api/daily": [
      { day: "2026-04-13", input_tokens: 10, output_tokens: 20, cache_create_tokens: 30, cache_read_tokens: 7, cost_usd: 90 },
      { day: "2026-04-14", input_tokens: 40, output_tokens: 50, cache_create_tokens: 90 },
    ],
    "/api/projects": [
      // The range costs 100 dollars (see API), whatever all time costs.
      { project_slug: "b", billable_tokens: 30, cost_usd: 20 },
      { project_slug: "a", project_name: "Alpha", billable_tokens: 10, cost_usd: 60, sessions: 2, input_tokens: 1, output_tokens: 2, last_active: "2026-04-14T00:00:00Z" },
    ],
  })).data();
  assert.deepEqual(d.daily, [
    { date: day("2026-04-13"), cost: 90, input: 10, output: 20, cacheRead: 7 },
    { date: day("2026-04-14"), cost: 0, input: 40, output: 50, cacheRead: 0 },
  ]);
  assert.deepEqual(d.projects, [
    { slug: "a", name: "Alpha", cost: 60, share: 0.6, sessions: 2, tokens: 3, lastActive: "2026-04-14T00:00:00Z" },
    { slug: "b", name: "b", cost: 20, share: 0.2, sessions: 0, tokens: 0, lastActive: null },
  ]);
});

test("models are sorted by cost, with short names and token shares", async () => {
  const d = (await boot()).data();
  assert.deepEqual(d.models, [
    { name: "claude-opus-4-7", short: "Opus 4.7", cost: 9, share: 0.75, tokens: 18 },
    { name: "claude-haiku-4-5-20251001", short: "Haiku 4.5", cost: 1, share: 0.25, tokens: 6 },
    { name: "gpt-x", short: "gpt-x", cost: 0, share: 0, tokens: 0 },
  ]);
  assert.deepEqual(d.tools, [{ name: "Read", calls: 3, tokens: 9 }, { name: "Bash", calls: 0, tokens: 0 }]);
});

test("sessions and prompts get display names, times and one-line text", async () => {
  const d = (await boot()).data();
  const [a, b, empty] = d.sessions.map(({ _raw, ...s }) => s);
  assert.deepEqual(a, {
    id: "01234567", fullId: "0123456789ab", project: "Alpha", started: "Today 09:05",
    turns: 4, tokens: 50, cost: 2, model: "Sonnet 4.6", firstPrompt: "hi there", tags: ["x"],
  });
  assert.deepEqual([b.started, b.project, b.model, b.tags], ["Yesterday 23:00", "b", "unknown", []]);
  assert.deepEqual([empty.id, empty.project, empty.started], ["—", "—", "—"]);
  assert.deepEqual(d.prompts[0], {
    id: "u1", project: "a", session: "01234567", time: "2h ago", model: "Fable 5", tokens: 12, cost: 0.5, preview: "a b",
  });
  assert.equal(d.prompts[1].time, "1w ago");
  assert.deepEqual(d.lastPrompt, { cost: 0.5, tokens: 12, model: "Fable 5", timestamp: "2026-04-15T10:30:00Z", project: "a" });
  assert.equal(d.activeSession.durationMs, 55 * 60_000);
  assert.equal(d.activeSession.idleMs, 150 * 60_000);
  assert.equal(d.idleSince, "2026-04-15T10:30:00.000Z");
});

test("skills keep a zero estimate apart from a missing one", async () => {
  const d = (await boot()).data();
  assert.deepEqual(d.skills, [
    { name: "commit", invocations: 2, sessions: 1, tokensPerCall: 10, tokens: 0, cost: 0.1, estimated: true },
    { name: "refactor", invocations: 7, sessions: 0, tokensPerCall: undefined, tokens: null, cost: null, estimated: false },
  ]);
  assert.deepEqual(d.skillOfDay, { name: "refactor", invocations: 7, sessions: 0 });
  assert.deepEqual([d.tips[0].type, d.tips[0].savings, d.tips[1].title, d.tips[1].type], ["warn", 3, "bare", "info"]);
});

test("hourly series, heatmap, burn and peak hour share the 24-hour window", async () => {
  const d = (await boot()).data();
  assert.equal(d.hourly.length, 24);
  assert.equal(d.hourly[20], 5);
  assert.deepEqual(d.hourlyDetail[23], { date: "12:00", cost: 1, input: 23, output: 46, cacheRead: 138 });
  assert.equal(d.hourlyDetail[0].date, "13:00");
  assert.deepEqual(d.peakHour, { hour: 9, cost: 5 });
  assert.equal(d.burn.rate, 1);
  assert.equal(d.burn.multiple, 1 / (100 / 7 / 24));
  // strftime('%w') counts from Sunday; the grid starts on Monday.
  assert.equal(d.heatmap[6].cells[5], 2);
  assert.equal(d.heatmap[0].cells[0], 3);
  assert.equal(d.heatmap.flatMap((r) => r.cells).reduce((x, y) => x + y), 5, "hour 24 is dropped");
});

test("an empty database yields empty shapes, not errors", async () => {
  const none = Object.fromEntries(Object.keys(API).map((k) => [k, []]));
  const d = (await boot({ ...none, "/api/overview": {}, "/api/plan": undefined })).data();
  assert.deepEqual([d.sessions, d.prompts, d.models, d.daily], [[], [], [], []]);
  assert.deepEqual([d.lastPrompt, d.activeSession, d.idleSince, d.skillOfDay, d.peakHour], [null, null, null, null, null]);
  assert.deepEqual(d.hourly, Array(24).fill(0));
  assert.equal(d.totals.cacheHitRate, 0);
  assert.deepEqual(d.plan, { plan: "max" });
});

test("stream events refetch what they touch", async () => {
  const { sources, calls, document, data } = await boot();
  assert.equal(sources.length, 1);
  const s = sources[0];
  const after = async (name, payload) => { calls.length = 0; s.emit(name, payload); await settle(); return calls.map((u) => u.split("?")[0]); };

  assert.deepEqual(await after("hello", { scan_error: "disk" }), [], "the first greeting does not reload");
  assert.equal(data().scanError, "disk");
  await after("scan_error", { message: null });
  assert.equal(data().scanError, null);

  const statics = ["/api/plan", "/api/limits", "/api/budget", "/api/tags", "/api/preferences"];
  for (const name of ["preferences", "plan", "sources", "tags", "limits_refreshed"]) {
    assert.deepEqual(await after(name), statics, name);
  }
  assert.equal(document.documentElement.dataset.fresh, undefined);
  assert.ok((await after("scan_complete", { sessions: ["s"], projects: [], days: [], models: [] })).includes("/api/sessions"));
  assert.equal(document.documentElement.dataset.fresh, "1");
  assert.ok((await after("lagged")).includes("/api/plan"), "a lagging client reloads everything");
  assert.ok((await after("hello")).includes("/api/plan"), "a reopened stream reloads everything");
});

test("a failing stream backs off, then polls", async () => {
  const { sources, calls, timers } = await boot();
  const delays = [];
  for (let i = 0; i < 2; i++) {
    sources.at(-1).emit("error");
    const t = timers.at(-1);
    delays.push(t.ms);
    t.fn();
  }
  assert.deepEqual(delays, [1000, 2000]);
  assert.equal(sources.length, 3);
  sources.at(-1).emit("error");
  const poll = timers.at(-1);
  assert.deepEqual([poll.every, poll.ms], [true, 15_000]);
  assert.ok(sources.every((s) => s.closed));
  calls.length = 0;
  poll.fn();
  await settle();
  assert.ok(calls.includes("/api/plan"));
});

test("a stream that never speaks is replaced by polling", async () => {
  const { sources, timers } = await boot();
  const watchdog = timers.find((t) => t.ms === 90_000);
  watchdog.fn();
  assert.equal(sources[0].closed, true);
  assert.equal(timers.at(-1).ms, 15_000);
});

test("the first greeting stops the watchdog and resets the backoff", async () => {
  const { sources, timers } = await boot();
  sources[0].emit("error");
  timers.at(-1).fn();
  const watchdog = timers.at(-1);
  assert.equal(watchdog.ms, 90_000);
  sources[1].emit("hello");
  await settle();
  assert.equal(watchdog.cleared, true);
  sources[1].emit("error");
  assert.equal(timers.at(-1).ms, 1000);
});

// The widget and the theme sync read MOCK_DATA.prefs whenever td:data fires.
test("changed preferences reach MOCK_DATA with a td:data event", async () => {
  const { api, sources, events, data } = await boot();
  assert.deepEqual(data().prefs, { theme: "dim" });
  api["/api/preferences"] = { theme: "forge" };
  events.length = 0;
  sources[0].emit("preferences");
  await settle();
  assert.deepEqual(data().prefs, { theme: "forge" });
  assert.deepEqual(events, ["td:alive", "td:data"]);
});

test("RELOAD_STATIC recovers the preferences after a failed first load", async () => {
  const { data, api } = await boot({ "/api/preferences": undefined });
  assert.equal(data().prefs, null);
  // Changed since: the first load may have cached the old answer.
  api["/api/preferences"] = { theme: "forge" };
  await window.RELOAD_STATIC();
  assert.deepEqual(data().prefs, { theme: "forge" });
});

test("the widget window loads only its tiles' data, with the same values", async () => {
  const full = (await boot({ "/api/limits": { five_hour: { percent: 4 } } })).data();
  const { calls, data, sources } = await boot({ "/api/limits": { five_hour: { percent: 4 } } }, "?w=widget");
  const paths = () => [...new Set(calls.map((u) => u.split("?")[0]))].sort();
  const wanted = ["/api/hourly", "/api/limits", "/api/overview", "/api/preferences", "/api/prompts", "/api/sessions", "/api/skills"];
  assert.deepEqual(paths(), wanted);
  // What Widget() in widget.jsx reads.
  const tiles = (d) => ({
    ...Object.fromEntries(["today", "burn", "limits", "hourly", "hourlyDetail", "activeSession", "lastPrompt", "promptsToday", "idleSince", "skillOfDay", "wow", "mom", "peakHour", "prefs"].map((k) => [k, d[k]])),
    totals: Object.fromEntries(["allTokens", "cost", "month", "today", "todayTokens", "week", "weekTokens", "yesterday"].map((k) => [k, d.totals[k]])),
  });
  assert.deepEqual(tiles(data()), tiles(full));
  calls.length = 0;
  sources[0].emit("scan_complete", { messages: 1, days: ["2026-04-15"], sessions: ["zz"], projects: ["a"], models: ["m"] });
  await settle();
  assert.ok(calls.length > 0);
  assert.deepEqual(paths().filter((p) => !wanted.includes(p)), []);
});

test("an answer asked before an edit never replaces the one asked after it", async () => {
  const { api, data } = await boot();
  const real = globalThis.fetch;
  const held = [];
  globalThis.fetch = (url) => (url === "/api/tips"
    ? new Promise((resolve) => { const body = structuredClone(api["/api/tips"]); held.push(() => resolve({ ok: true, json: async () => body })); })
    : real(url));
  const range = window.RELOAD_DATA("7d");
  await settle();
  api["/api/tips"] = [];
  const edit = window.RELOAD_KEYS(["tips"]);
  await settle();
  assert.equal(held.length, 2);
  held[1](); // the edit's answer lands first
  await settle();
  held[0]();
  await Promise.all([range, edit]);
  assert.deepEqual(data().tips, []);
  assert.equal(data().totals.rangeKey, "7d");
});

test("an answer counts while the later request for the same data is pending", async () => {
  const { api, data, sources } = await boot();
  const real = globalThis.fetch;
  const scan = { messages: 1, days: ["2026-04-15"], sessions: ["zz"], projects: ["a"], models: ["m"] };
  let late = false; // requests from here on never answer
  const held = [];
  globalThis.fetch = (url) => (late ? new Promise(() => {}) : new Promise((resolve) => { held.push(() => resolve(real(url))); }));
  api["/api/tools"] = [{ tool_name: "Grep", calls: 8 }];
  const range = window.RELOAD_DATA("7d");
  await settle();
  late = true;
  sources[0].emit("scan_complete", scan);
  await settle();
  held.forEach((answer) => answer());
  await range;
  assert.equal(data().totals.rangeKey, "7d");
  assert.deepEqual(data().tools.map((t) => t.name), ["Grep"]);
});

test("a failed refetch keeps the older answer that lands after it", async () => {
  const { api, data } = await boot();
  const real = globalThis.fetch;
  const held = [];
  globalThis.fetch = (url) => (url === "/api/tips" ? new Promise((resolve) => { held.push(resolve); }) : real(url));
  const range = window.RELOAD_DATA("7d");
  await settle();
  const edit = window.RELOAD_KEYS(["tips"]);
  await settle();
  held[1]({ ok: false, status: 500 });
  await edit;
  held[0]({ ok: true, json: async () => api["/api/tips"] });
  await range;
  assert.equal(data().tips.length, 2);
});

test("RELOAD_KEYS refetches only the entries it names", async () => {
  const { api, calls, data } = await boot();
  api["/api/tips"] = [];
  calls.length = 0;
  await window.RELOAD_KEYS(["tips"]);
  assert.deepEqual(calls, ["/api/tips"]);
  assert.deepEqual(data().tips, []);
});

test("a pull from another machine refreshes the page when it stored rows", async () => {
  const { api, sources, calls, data } = await boot();
  const pulled = async (payload) => {
    calls.length = 0;
    sources[0].emit("remote_sync_complete", payload);
    await settle();
  };
  await pulled({ messages_inserted: 0, tool_calls_inserted: 0, errors: 1 });
  assert.deepEqual(calls, [], "a failed pull changes nothing on the page");
  api["/api/tools"] = [{ tool_name: "Grep", calls: 8 }];
  await pulled({ messages_inserted: 0, tool_calls_inserted: 8, errors: 1 });
  assert.deepEqual(data().tools.map((t) => t.name), ["Grep"]);
  assert.ok(calls.some((u) => u.startsWith("/api/overview")));
});

test("a budget alert stays on the page after the server recorded it", async () => {
  const { sources, data } = await boot({
    "/api/budget-alerts": { subscription_mode: false, percent: 81, newly_crossed: [] },
  });
  const send = async (name, payload) => { sources[0].emit(name, payload); await settle(); };
  await send("scan_complete", { messages: 1 });
  await send("budget_alert", { window: "monthly", newly_crossed: [50, 80] });
  await send("preferences");
  assert.deepEqual(data().budgetAlerts, { subscription_mode: false, percent: 81, newly_crossed: [50, 80] });
  await send("scan_complete", { messages: 1 });
  assert.deepEqual(data().budgetAlerts.newly_crossed, []);
});

test("one failed request does not block a range change, and says so", async () => {
  const { api, data } = await boot();
  const daily = api["/api/daily"];
  delete api["/api/daily"];
  api["/api/tools"] = [{ tool_name: "Grep", calls: 8 }];
  await window.RELOAD_RANGE("7d");
  assert.equal(data().totals.rangeLabel, "7 days");
  assert.deepEqual(data().tools.map((t) => t.name), ["Grep"]);
  assert.deepEqual(data().daily, [], "no figures of the old range");
  assert.match(data().loadError, /daily/);
  api["/api/daily"] = daily;
  await window.RELOAD_RANGE("7d");
  assert.equal(data().loadError, null);
  assert.equal(data().daily.length, 2);
});

test("a failed refresh of the same range keeps the figures", async () => {
  const { api, data } = await boot();
  delete api["/api/daily"];
  await window.RELOAD_DATA();
  assert.equal(data().daily.length, 2);
  assert.match(data().loadError, /daily/);
});

test("an idle scan reports a sign of life and loads nothing", async () => {
  const { sources, calls, events } = await boot();
  calls.length = events.length = 0;
  sources[0].emit("scan_idle");
  await settle();
  assert.deepEqual([calls, events], [[], ["td:alive"]]);
});

test("a synced prompt says where its text is", async () => {
  const { data } = await boot({ "/api/prompts": [{ user_uuid: "u", prompt_text: "", prompt_chars: 9 }] });
  assert.equal(data().prompts[0].preview, "(text on the other machine)");
});

test("a dead server gives no sign of life and keeps every figure", async () => {
  const { data, events } = await boot({ "/api/tags": ["x"] });
  assert.deepEqual(data().tags, ["x"]);
  const real = globalThis.fetch;
  globalThis.fetch = async () => { throw new Error("connection refused"); };
  events.length = 0;
  await window.RELOAD_DATA();
  assert.deepEqual(events, ["td:data"], "the page shows the error, the clock goes on");
  assert.deepEqual(data().tags, ["x"]);
  assert.match(data().loadError, /refused/);
  globalThis.fetch = real;
  await window.RELOAD_DATA();
  assert.ok(events.includes("td:alive"));
  assert.equal(data().loadError, null);
});

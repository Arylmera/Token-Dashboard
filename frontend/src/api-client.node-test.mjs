import { test } from "node:test";
import assert from "node:assert/strict";

// api-client boots on import, so each case installs its own browser stubs and
// imports a fresh copy. `hold` decides which requests stay pending.
let copy = 0;
async function boot({ search = "", hold = () => false } = {}) {
  const calls = [];
  const held = [];
  globalThis.window = { location: { search }, dispatchEvent() {} };
  globalThis.CustomEvent = class { constructor(type) { this.type = type; } };
  globalThis.EventSource = undefined;
  globalThis.setInterval = () => 0;
  const timeout = globalThis.setTimeout;
  globalThis.setTimeout = (fn, ms, ...a) => { const t = timeout(fn, ms, ...a); t.unref?.(); return t; };
  globalThis.fetch = (url) => {
    calls.push(url);
    const body = url.startsWith("/api/overview") ? { cost_usd: 1, tag: url } : [];
    const res = { ok: true, json: async () => body };
    if (!hold(url)) return Promise.resolve(res);
    return new Promise((ok) => held.push({ url, release: (b = body) => ok({ ok: true, json: async () => b }) }));
  };
  await import(`./api-client.js?copy=${++copy}`);
  return { calls, held };
}
const tick = () => new Promise((r) => setImmediate(r));
const settle = async () => { for (let i = 0; i < 20; i++) await tick(); };

test("first paint does not wait for the slow reports", async () => {
  const { held } = await boot({ hold: (u) => /tips|tool-costs|prompts|sessions/.test(u) });
  await window.DATA_READY;
  assert.equal(window.MOCK_DATA.totals.cost, 1);
  assert.equal(window.MOCK_DATA.loading, true, "views must know the rest is still coming");
  await settle();
  assert.ok(held.length > 0, "slow reports are requested in the background");
  held.forEach((h) => h.release());
  await settle();
  assert.equal(window.MOCK_DATA.loading, false);
});

test("mounting with the bootstrap range does not load everything twice", async () => {
  const { calls } = await boot({ hold: (u) => u.includes("tips") });
  await window.DATA_READY;
  window.RELOAD_RANGE("30d");
  await settle();
  assert.equal(new Set(calls).size, calls.length, "no URL requested twice");
});

test("a superseded load cannot overwrite the newer range", async () => {
  const { held } = await boot({ hold: (u) => u.includes("/api/tools?") });
  await window.DATA_READY;
  await settle();
  const old = held.splice(0);
  assert.equal(old.length, 1);
  const next = window.RELOAD_DATA("7d");
  await settle();
  held.forEach((h) => h.release([{ tool_name: "new", calls: 1 }]));
  await next;
  old[0].release([{ tool_name: "old", calls: 1 }]);
  await settle();
  assert.deepEqual(window.MOCK_DATA.tools.map((t) => t.name), ["new"]);
  assert.equal(window.MOCK_DATA.totals.rangeKey, "7d");
});

for (const w of ["live-window", "setup-help"]) {
  test(`the ${w} window requests no dashboard data`, async () => {
    const { calls } = await boot({ search: `?w=${w}` });
    await window.DATA_READY;
    await settle();
    assert.deepEqual(calls, []);
  });
}

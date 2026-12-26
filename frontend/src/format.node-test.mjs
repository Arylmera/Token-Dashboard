import { test } from "node:test";
import assert from "node:assert/strict";
import { limitPercent } from "./format.js";

test("limitPercent: the API's 0..1 share, as a percentage", () => {
  assert.equal(limitPercent({ source: "jsonl", cap: 100, anchor: "t", pct_used: 0.42 }), 42);
  assert.equal(limitPercent({ source: "server", cap: null, anchor: "t", pct_used: 0.9 }), 90);
  assert.equal(limitPercent({ source: "server", cap: null, anchor: "t", pct_used: 1.2 }), 100);
  assert.equal(limitPercent({ source: "jsonl", cap: 100, anchor: null, pct_used: 0 }), 0, "idle");
});

test("limitPercent: null when nothing is known", () => {
  assert.equal(limitPercent(null), null);
  assert.equal(limitPercent({ source: "jsonl", cap: null, anchor: "t", pct_used: 0 }), null);
  assert.equal(limitPercent({ source: "server", cap: null, anchor: null, pct_used: 0 }), null);
});

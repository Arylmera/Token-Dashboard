import { test } from "node:test";
import assert from "node:assert/strict";
import { fmtFreshness } from "./freshness.js";

test("fmtFreshness: fresh between two scans, stale after two missed ones", () => {
  const at = (s) => { const f = fmtFreshness(s * 1000); return `${f.label}${f.stale ? "!" : ""}`; };
  assert.deepEqual(
    [0, 30, 121, 299, 300, 3600].map(at),
    ["just now", "30s ago", "2m ago", "4m ago", "stale 5m!", "stale 1h+!"],
  );
});

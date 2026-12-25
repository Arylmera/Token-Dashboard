import test from "node:test";
import assert from "node:assert/strict";
import { bootPrefs, loadPrefs } from "./boot-prefs.js";

test("the shell starts from the preferences the bootstrap loaded", async () => {
  let calls = 0;
  globalThis.fetch = async () => { calls += 1; return { json: async () => ({ theme: "fetched" }) }; };

  globalThis.window = { MOCK_DATA: { prefs: { theme: "forest" } } };
  assert.equal(bootPrefs().theme, "forest");
  assert.equal((await loadPrefs()).theme, "forest");
  assert.equal(calls, 0);

  // No bootstrap (live window), or it failed: ask the server.
  for (const w of [{}, { MOCK_DATA: { prefs: null } }]) {
    globalThis.window = w;
    assert.equal(bootPrefs(), null);
    assert.equal((await loadPrefs()).theme, "fetched");
  }
  assert.equal(calls, 2);
});

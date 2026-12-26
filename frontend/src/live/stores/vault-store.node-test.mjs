import { test } from "node:test";
import assert from "node:assert/strict";

// One server; each `load()` is a new window or a restart of the app.
let saved = "";
let online = true;
globalThis.fetch = async (_url, init) => {
  if (!online) throw new Error("offline");
  if (init.body) {
    await new Promise((r) => setTimeout(r, 10));
    saved = JSON.parse(init.body).vault_path;
  }
  return { json: async () => ({ vault_path: saved || null }) };
};
const calls = [];
globalThis.window = {
  __TAURI_INTERNALS__: {
    invoke: async (cmd) => { calls.push(cmd); return [{ projectDir: "/home/me/.claude/projects/x" }]; },
  },
};
let n = 0;
const load = () => import(`./vault-store.js?${n++}`);
const DEFAULT = "/home/me/.claude/projects";

test("vaultStore: loading the module looks nothing up; views ask when they mount", async () => {
  const w = await load();
  await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(calls, []);
  assert.equal(w.vaultPathStore.get(), "");
  await w.initVaultPath();
  await w.initVaultPath();
  assert.deepEqual(calls, ["list_all_sessions"]);
  assert.equal(w.vaultPathStore.get(), DEFAULT);
});

test("vaultStore: a chosen folder survives a restart", async () => {
  await (await load()).setVaultPath("D:\\notes");
  const w = await load();
  await w.initVaultPath();
  assert.equal(w.vaultPathStore.get(), "D:\\notes");
});

test("vaultStore: a reset goes back to the default, not to nothing", async () => {
  const w = await load();
  await w.initVaultPath();
  await w.setVaultPath("D:\\notes");
  await w.setVaultPath("");
  assert.equal(w.vaultPathStore.get(), DEFAULT);
  assert.equal(saved, "");
});

test("vaultStore: a choice made during the lookup wins", async () => {
  const w = await load();
  const lookup = w.initVaultPath();
  const chosen = w.setVaultPath("E:\\vault");
  await Promise.all([lookup, chosen]);
  assert.equal(w.vaultPathStore.get(), "E:\\vault");
});

test("vaultStore: a server that does not answer changes nothing", async () => {
  const w = await load();
  await w.setVaultPath("E:\\vault");
  online = false;
  await w.initVaultPath();
  online = true;
  assert.equal(w.vaultPathStore.get(), "E:\\vault");
});

test("vaultStore: a lookup during the save does not bring the old folder back", async () => {
  const w = await load();
  await w.setVaultPath("C:\\old");
  const save = w.setVaultPath("D:\\new");
  await Promise.all([w.initVaultPath(), save]);
  assert.equal(w.vaultPathStore.get(), "D:\\new");
});

import { createStore } from "./create-store.js";

// The folder that the Explorer shows. Empty until initVaultPath() resolves it.
export const vaultPathStore = createStore("");

// Bumped by every choice: an older lookup must not overwrite it.
let choice = 0;
let defaultRoot = "";
let saving = Promise.resolve();

/** Choose the vault folder; "" goes back to the default. The choice is a
 *  preference on the server: the app opens on another port each time, and the
 *  browser storage belongs to the port. */
export async function setVaultPath(path) {
  choice++;
  if (path) vaultPathStore.set(path);
  // A failed save is no error: the choice holds for this window.
  saving = fetch("/api/preferences", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ vault_path: path }),
  }).catch(() => {});
  await saving;
  if (!path) await initVaultPath();
}

/**
 * Derive the `~/.claude/projects` root from an absolute project dir such as
 * `C:\Users\me\.claude\projects\<slug>` (Windows) or
 * `/home/me/.claude/projects/<slug>` (unix). Returns "" when the marker is
 * absent so callers can fall back.
 */
export function projectsRootFrom(projectDir) {
  if (!projectDir) return "";
  const norm = projectDir.replace(/\\/g, "/");
  const marker = "/.claude/projects/";
  const i = norm.indexOf(marker);
  if (i === -1) {
    // projectDir may already BE the root, or end with the marker.
    return norm.replace(/\/+$/, "").endsWith("/.claude/projects")
      ? projectDir
      : "";
  }
  // Preserve the original separators of the source string.
  const cut = i + marker.length - 1; // keep up to ".../projects"
  return projectDir.slice(0, cut);
}

async function findDefaultRoot() {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    // Every session's projectDir lives under ~/.claude/projects/<slug>.
    for (const s of (await invoke("list_all_sessions")) ?? []) {
      const root = projectsRootFrom(s && s.projectDir);
      if (root) return root;
    }
  } catch {
    /* not in a Tauri context, or no sessions: the UI shows an empty state */
  }
  return "";
}

/**
 * Set vaultPathStore to the saved folder, else to the Claude transcripts dir.
 * Called by each view that shows the vault when it mounts, not on module load:
 * every window imports this file, and the default lookup lists every session
 * on disk (once per window).
 */
export async function initVaultPath() {
  const asked = choice;
  await saving; // or the answer is the folder of before
  let path = "";
  try {
    path = (await (await fetch("/api/preferences", { cache: "no-store" })).json()).vault_path || "";
  } catch {
    // Unknown is not "none": keep what this window has.
    path = vaultPathStore.get();
  }
  if (!path) path = defaultRoot ||= await findDefaultRoot();
  if (asked === choice) vaultPathStore.set(path);
  return vaultPathStore.get();
}

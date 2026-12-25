// The bootstrap already loaded /api/preferences before mounting. Hooks that
// shape the shell (theme, level, glass) start from it: fetching again leaves
// the default theme and menu on screen until the slow reports are through.
export const bootPrefs = () => (window.MOCK_DATA && window.MOCK_DATA.prefs) || null;

// Windows that skip the bootstrap (live, setup help) still have to ask.
export const loadPrefs = () => {
  const p = bootPrefs();
  return p
    ? Promise.resolve(p)
    : fetch("/api/preferences", { cache: "no-store" }).then((r) => r.json());
};

import { useEffect, useState } from "react";
import { bootPrefs, loadPrefs } from "./boot-prefs.js";
import { clampLevel, MIN_LEVEL } from "./levels.js";

const EVENT = "td:level-changed";

export const broadcastPowerLevel = (next) => {
  try { window.dispatchEvent(new CustomEvent(EVENT, { detail: clampLevel(next) })); } catch (_) {}
};

export const usePowerLevel = () => {
  const [level, setLevel] = useState(() => clampLevel(bootPrefs()?.power_level ?? MIN_LEVEL));
  const [loaded, setLoaded] = useState(() => bootPrefs() !== null);
  useEffect(() => {
    let cancelled = false;
    loadPrefs()
      .then((d) => { if (!cancelled && d && d.power_level != null) setLevel(clampLevel(d.power_level)); })
      .catch(() => {})
      .finally(() => { if (!cancelled) setLoaded(true); });
    const onLocal = (e) => setLevel(clampLevel(e.detail));
    window.addEventListener(EVENT, onLocal);
    return () => { cancelled = true; window.removeEventListener(EVENT, onLocal); };
  }, []);
  return [level, loaded];
};

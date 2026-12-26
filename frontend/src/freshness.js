import { useEffect, useState } from "react";

// The backend scans at least every 120s and reports each scan, idle or not; the
// polling fallback loads every 15s. More than two missed scans mean that the
// refresh pipeline is broken (stream wedged, backend dead, OS sleep).
const STALE_AFTER_MS = 300_000;

/** Label for the time since the last sign of life. */
export const fmtFreshness = (ms) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  const m = Math.floor(s / 60);
  if (ms < STALE_AFTER_MS) {
    return { label: s < 5 ? "just now" : m < 1 ? `${s}s ago` : `${m}m ago`, stale: false };
  }
  return { label: m < 60 ? `stale ${m}m` : "stale 1h+", stale: true };
};

/** Label for the last sign of life of the backend: new data, or an idle scan. */
export const useFreshness = () => {
  const [stamp, setStamp] = useState(() => Date.now());
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const onSign = () => {
      const t = Date.now();
      setStamp(t);
      setNow(t);
    };
    window.addEventListener("td:data", onSign);
    window.addEventListener("td:alive", onSign);
    const id = setInterval(() => setNow(Date.now()), 5000);
    return () => {
      window.removeEventListener("td:data", onSign);
      window.removeEventListener("td:alive", onSign);
      clearInterval(id);
    };
  }, []);
  return fmtFreshness(now - stamp);
};

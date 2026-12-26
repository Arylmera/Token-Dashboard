// Display formatters used by the React UI. Some views (widget.jsx, charts.jsx)
// keep local variants with deliberately different compact rules — don't merge.

export const fmtCost = (n) => {
  const v = n || 0;
  const a = Math.abs(v);
  if (a > 0 && a < 0.01) return `$${v.toFixed(4)}`;
  if (a < 1) return `$${v.toFixed(3)}`;
  return `$${v.toFixed(2)}`;
};

export const fmtCostWhole = (n) => `$${Math.round(n || 0).toLocaleString("de-DE")}`;

export const fmtNum = (n) => (n || 0).toLocaleString("en-US");

export const fmtTokens = (n) => {
  n = n || 0;
  if (n >= 1_000_000) return (n / 1_000_000).toFixed(2) + "M";
  if (n >= 1_000) return (n / 1_000).toFixed(1) + "k";
  return n.toString();
};

export const fmtPct = (n) => ((n || 0) * 100).toFixed(1) + "%";

/** Used share of a `/api/limits` window, 0 to 100; null when the plan has no cap
 *  or the live value was never fetched. */
export const limitPercent = (win) => {
  if (!win || (win.source === "server" ? win.anchor == null : win.cap == null)) return null;
  return Math.max(0, Math.min(100, (win.pct_used || 0) * 100));
};

import React, { useEffect, useState } from "react";
import { fmtCost, fmtTokens } from "../format.js";
import { HBar, KPI, Label, ModelBadge } from "../components/atoms.jsx";
import { SortHeader, useSortable } from "../components/sortable.jsx";
import { displayProject } from "../project-name.js";
import { StripSpark } from "../components/charts.jsx";
import { CountUp } from "../components/count-up.jsx";
import { rowAction } from "../row-action.js";

const MONTHS = ["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"];
const DOW = ["Mon","Tue","Wed","Thu","Fri","Sat","Sun"];
const pad2 = (n) => String(n).padStart(2, "0");
const ymd = (y, m, d) => `${y}-${pad2(m + 1)}-${pad2(d)}`;
const todayUtc = () => {
  const n = new Date();
  return { y: n.getUTCFullYear(), m: n.getUTCMonth(), d: n.getUTCDate() };
};
// Monday-first weekday index (0=Mon..6=Sun) for the 1st of the month.
const firstDowMonday = (y, m) => (new Date(Date.UTC(y, m, 1)).getUTCDay() + 6) % 7;
const daysInMonth = (y, m) => new Date(Date.UTC(y, m + 1, 0)).getUTCDate();

// Fetch the per-day cost series for a given month from /api/daily.
const useMonthSeries = (y, m) => {
  const [byDate, setByDate] = useState({});
  useEffect(() => {
    let cancelled = false;
    const since = new Date(Date.UTC(y, m, 1)).toISOString();
    const until = new Date(Date.UTC(y, m + 1, 1)).toISOString();
    const load = () =>
      fetch(`/api/daily?since=${encodeURIComponent(since)}&until=${encodeURIComponent(until)}`)
        .then((r) => (r.ok ? r.json() : []))
        .then((rows) => {
          if (cancelled) return;
          const map = {};
          for (const row of rows || []) map[row.day] = row;
          setByDate(map);
        })
        .catch(() => { if (!cancelled) setByDate({}); });
    load();
    const bump = () => load();
    window.addEventListener("td:data", bump);
    return () => { cancelled = true; window.removeEventListener("td:data", bump); };
  }, [y, m]);
  return byDate;
};

const MonthGrid = ({ y, m, byDate, selected, onPrev, onNext, onPick }) => {
  const maxCost = Math.max(0.000001, ...Object.values(byDate).map((r) => r.cost_usd || 0));
  const nDays = daysInMonth(y, m);
  const lead = firstDowMonday(y, m);
  const cells = [];
  for (let i = 0; i < lead; i++) cells.push(null);
  for (let d = 1; d <= nDays; d++) cells.push(d);
  const cellBg = (cost) =>
    cost > 0
      ? `color-mix(in oklab, var(--accent) ${Math.round((cost / maxCost) * 100)}%, transparent)`
      : "var(--panel-2)";
  return (
    <section className="a-card a-cal-card">
      <div className="a-card-head">
        <h2>Calendar</h2>
        <span className="a-cal-nav">
          <button className="a-pill-btn" onClick={onPrev} aria-label="Previous month">‹</button>
          <span className="a-cal-month">{MONTHS[m]} {y}</span>
          <button className="a-pill-btn" onClick={onNext} aria-label="Next month">›</button>
        </span>
      </div>
      <div className="a-cal-dow">{DOW.map((d) => <span key={d}>{d}</span>)}</div>
      <div className="a-cal-grid">
        {cells.map((d, i) => {
          if (d == null) return <span key={`x${i}`} className="a-cal-cell is-empty" />;
          const date = ymd(y, m, d);
          const row = byDate[date];
          const cost = row ? (row.cost_usd || 0) : 0;
          return (
            <button
              key={date}
              className={`a-cal-cell ${selected === date ? "is-active" : ""}`}
              style={{ background: cellBg(cost) }}
              title={`${date} — ${fmtCost(cost)}`}
              onClick={() => onPick(date)}
            >
              <span className="a-cal-daynum">{d}</span>
              {cost > 0 && <span className="a-cal-daycost">{fmtCost(cost)}</span>}
            </button>
          );
        })}
      </div>
    </section>
  );
};

const useDayDetail = (date) => {
  const [data, setData] = useState(null);
  useEffect(() => {
    if (!date) { setData(null); return; }
    let cancelled = false;
    const load = () =>
      fetch(`/api/day?date=${encodeURIComponent(date)}`)
        .then((r) => (r.ok ? r.json() : null))
        .then((d) => { if (!cancelled) setData(d); })
        .catch(() => { if (!cancelled) setData(null); });
    load();
    const bump = () => load();
    window.addEventListener("td:data", bump);
    return () => { cancelled = true; window.removeEventListener("td:data", bump); };
  }, [date]);
  return data;
};

const HourlyBars = ({ hourly }) => {
  const max = Math.max(0.000001, ...hourly.map((h) => h.cost || 0));
  return (
    <div className="a-cal-hours">
      {hourly.map((h) => (
        <div key={h.hour} className="a-cal-hour" title={`${pad2(h.hour)}:00 — ${fmtCost(h.cost)} · ${fmtTokens(h.tokens)} tok`}>
          <div
            className="a-cal-hour-bar"
            style={{
              height: `${Math.max(2, Math.round((h.cost / max) * 100))}%`,
              background: h.cost > 0
                ? `color-mix(in oklab, var(--accent) ${Math.round((h.cost / max) * 100)}%, transparent)`
                : "var(--panel-2)",
            }}
          />
        </div>
      ))}
      <div className="a-cal-hours-axis"><span>00</span><span>06</span><span>12</span><span>18</span><span>23</span></div>
    </div>
  );
};

// Pick the better-cased label between two variants that collapse to the same
// project (e.g. "Token-Dashboard" vs "token-dashboard"). Mirrors the Rust
// merge_display intent: prefer a name carrying real casing, then the longer.
const betterLabel = (a, b) => {
  const ua = /[A-Z]/.test(a);
  const ub = /[A-Z]/.test(b);
  if (ua !== ub) return ua ? a : b;
  return b.length > a.length ? b : a;
};

// Collapse "by project" rows that share a display name (worktrees, clones,
// re-slugged projects, casing variants) into a single summed row. Each input
// row is keyed by one project_slug; displayProject() normalizes worktree/git
// markers, and we group case-insensitively to match the backend's canonical
// key. The surviving row keeps the best-cased label.
const groupByName = (rows) => {
  const byKey = new Map();
  for (const r of rows) {
    const name = displayProject(r.key) || r.key || "";
    const ckey = name.toLowerCase();
    const g = byKey.get(ckey);
    if (g) {
      g.key = betterLabel(g.key, name);
      g.tokens += r.tokens || 0;
      g.cost += r.cost || 0;
    } else {
      byKey.set(ckey, { key: name, tokens: r.tokens || 0, cost: r.cost || 0 });
    }
  }
  return Array.from(byKey.values()).sort((a, b) => (b.cost || 0) - (a.cost || 0));
};

const GroupList = ({ title, rows, labelOf, badge }) => {
  const max = Math.max(0.000001, ...rows.map((r) => r.cost || 0));
  return (
    <section className="a-card">
      <div className="a-card-head"><h2>{title}</h2></div>
      <table className="a-table">
        <tbody>
          {rows.length === 0 && <tr><td className="muted">No activity.</td></tr>}
          {rows.map((r) => (
            <tr key={r.key}>
              <td>{badge ? <ModelBadge model={r.key} /> : labelOf(r.key)}</td>
              <td className="num">{fmtTokens(r.tokens)}</td>
              <td className="num tone-good">{fmtCost(r.cost)}</td>
              <td style={{ width: 120 }}><HBar value={r.cost} max={max} /></td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
};

const DaySessions = ({ sessions }) => {
  const { sorted, sortState, requestSort } = useSortable(sessions, null, "desc", {
    prompt: (r) => (r.first_prompt || "").trim(),
    project: (r) => displayProject(r.project),
    started: (r) => r.started,
    turns: (r) => r.turns || 0,
    tokens: (r) => r.tokens || 0,
    cost: (r) => r.cost || 0,
  });
  const hp = { state: sortState, requestSort };
  const go = (id) => { window.location.hash = `/sessions/${encodeURIComponent(id)}`; };
  return (
    <section className="a-card">
      <div className="a-card-head"><h2>Sessions</h2><span className="a-card-meta">{sessions.length}</span></div>
      <table className="a-table a-sticky-head">
        <thead>
          <tr>
            <SortHeader sortKey="prompt" {...hp}>prompt</SortHeader>
            <SortHeader sortKey="project" {...hp}>project</SortHeader>
            <SortHeader sortKey="started" {...hp}>started</SortHeader>
            <SortHeader sortKey="turns" className="num" {...hp}>turns</SortHeader>
            <SortHeader sortKey="tokens" className="num" {...hp}>tokens</SortHeader>
            <SortHeader sortKey="cost" className="num" {...hp}>cost</SortHeader>
          </tr>
        </thead>
        <tbody>
          {sorted.map((s) => {
            const prompt = (s.first_prompt || "").replace(/\s+/g, " ").trim();
            return (
            <tr key={s.id} className="clickable" {...rowAction(() => go(s.id))}>
              <td className="a-cal-prompt-cell">
                <span className="a-cal-prompt-trunc" style={{ color: "var(--bone)" }}>
                  {prompt || <span className="mono muted">{s.id.slice(0, 8)}</span>}
                </span>
                {prompt && <span className="a-cal-prompt-pop">{prompt}</span>}
              </td>
              <td className="muted" title={s.project}>{displayProject(s.project)}</td>
              <td className="muted">{(s.started || "").slice(11, 16)}</td>
              <td className="num">{s.turns}</td>
              <td className="num">{fmtTokens(s.tokens)}</td>
              <td className="num tone-good">{fmtCost(s.cost)}</td>
            </tr>
          );
          })}
        </tbody>
      </table>
    </section>
  );
};

const niceDate = (ymdStr) => {
  // "2026-05-25" → "Sun 25 May" (UTC, matching the rest of the view).
  if (!ymdStr) return "—";
  const [y, m, d] = ymdStr.split("-").map(Number);
  const dt = new Date(Date.UTC(y, m - 1, d));
  const dow = ["Sun","Mon","Tue","Wed","Thu","Fri","Sat"][dt.getUTCDay()];
  return `${dow} ${d} ${MONTHS[m - 1]}`;
};

const DayStrip = ({ date, data, prevCost }) => {
  const k = (data && data.kpis) || {};
  const hourly = (data && data.hourly) || [];
  const costSeries = hourly.map((h) => h.cost || 0);
  const activeHours = costSeries.filter((c) => c > 0).length;
  const avgPerActive = activeHours > 0 ? (k.cost_usd || 0) / activeHours : 0;
  const deltaTxt = prevCost > 0 ? `vs ${fmtCost(prevCost)} prior day` : "no prior-day data";
  return (
    <section className="a-strip">
      <div className="a-strip-left">
        <div className="a-label">{niceDate(date)}</div>
        <div className="a-strip-num"><CountUp to={k.cost_usd || 0} format={fmtCost} /></div>
        <div className="a-strip-sub">
          {fmtTokens((k.input_tokens || 0) + (k.output_tokens || 0) + (k.cache_create_tokens || 0))} tok · {deltaTxt} · {k.sessions || 0} sessions
        </div>
      </div>
      <div className="a-strip-mid">
        <StripSpark data={costSeries} accent="var(--accent)" height={38} />
        <div className="a-strip-axis">
          <span>00:00</span><span>06:00</span><span>12:00</span><span>18:00</span><span>23:00</span>
        </div>
      </div>
      <div className="a-strip-right">
        <div className="a-label">avg / active hour</div>
        <div className="a-strip-num">$<CountUp to={avgPerActive} format={(v) => v.toFixed(2)} /><span className="a-strip-unit">/hr</span></div>
        <div className="a-strip-sub">{activeHours} active hour{activeHours === 1 ? "" : "s"}</div>
      </div>
    </section>
  );
};

const DayDetail = ({ date, data }) => {
  if (!data) return <section className="a-card"><div className="muted">No data for {date}.</div></section>;
  const k = data.kpis || {};
  return (
    <>
      <section className="a-card">
        <div className="a-kpi-row a-kpi-row-tight">
          <KPI label="cost" value={fmtCost(k.cost_usd || 0)} tone="good" />
          <KPI label="tokens" value={fmtTokens((k.input_tokens || 0) + (k.output_tokens || 0) + (k.cache_create_tokens || 0))} />
          <KPI label="turns" value={String(k.turns || 0)} />
          <KPI label="sessions" value={String(k.sessions || 0)} />
        </div>
        <div className="a-card-divider" />
        <Label>hourly shape · UTC</Label>
        <HourlyBars hourly={data.hourly || []} />
      </section>
      <div className="a-cal-split">
        <GroupList title="By project" rows={groupByName(data.by_project || [])} labelOf={displayProject} />
        <GroupList title="By model" rows={data.by_model || []} badge />
      </div>
      <DaySessions sessions={data.sessions || []} />
    </>
  );
};

export const Calendar = () => {
  const t0 = todayUtc();
  const [view, setView] = useState({ y: t0.y, m: t0.m });
  const byDate = useMonthSeries(view.y, view.m);
  const [selected, setSelected] = useState(ymd(t0.y, t0.m, t0.d));
  const dayData = useDayDetail(selected);

  const prevDateOf = (d) => {
    const [y, m, day] = d.split("-").map(Number);
    const p = new Date(Date.UTC(y, m - 1, day - 1));
    return ymd(p.getUTCFullYear(), p.getUTCMonth(), p.getUTCDate());
  };
  const prevRow = byDate[prevDateOf(selected)];
  const prevCost = prevRow ? (prevRow.cost_usd || 0) : 0;

  // When the month series lands, default-select the most recent day with data
  // (only if the current selection isn't in this month's data).
  useEffect(() => {
    const keys = Object.keys(byDate).sort();
    if (keys.length && !byDate[selected]) setSelected(keys[keys.length - 1]);
  }, [byDate]); // selected intentionally omitted: re-running on selected would loop (setSelected → selected change → effect)

  const prev = () => setView((v) => (v.m === 0 ? { y: v.y - 1, m: 11 } : { y: v.y, m: v.m - 1 }));
  const next = () => setView((v) => (v.m === 11 ? { y: v.y + 1, m: 0 } : { y: v.y, m: v.m + 1 }));

  return (
    <div className="a-route">
      <MonthGrid
        y={view.y}
        m={view.m}
        byDate={byDate}
        selected={selected}
        onPrev={prev}
        onNext={next}
        onPick={setSelected}
      />
      <DayStrip key={`strip-${selected}`} date={selected} data={dayData} prevCost={prevCost} />
      <DayDetail key={selected} date={selected} data={dayData} />
    </div>
  );
};

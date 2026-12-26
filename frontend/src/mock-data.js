// Shapes raw /api/* answers into the MOCK_DATA contract the views read.
// Pure: no fetch, no window, no state. api-client.js owns those.

const fmtTime = (iso) => {
  if (!iso) return "—";
  const d = new Date(iso);
  if (isNaN(d)) return iso;
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  const yest = new Date(now); yest.setDate(now.getDate() - 1);
  const isYest = d.toDateString() === yest.toDateString();
  const hh = d.getHours().toString().padStart(2, "0");
  const mm = d.getMinutes().toString().padStart(2, "0");
  if (sameDay) return `Today ${hh}:${mm}`;
  if (isYest) return `Yesterday ${hh}:${mm}`;
  return d.toLocaleDateString(undefined, { month: "short", day: "numeric" }) + ` ${hh}:${mm}`;
};

const relTime = (iso) => {
  if (!iso) return "—";
  const d = new Date(iso);
  if (isNaN(d)) return iso;
  const sec = (Date.now() - d.getTime()) / 1000;
  if (sec < 60) return "just now";
  if (sec < 3600) return `${Math.floor(sec / 60)}m ago`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h ago`;
  if (sec < 86400 * 7) return `${Math.floor(sec / 86400)}d ago`;
  if (sec < 86400 * 30) return `${Math.floor(sec / 86400 / 7)}w ago`;
  if (sec < 86400 * 365) return `${Math.floor(sec / 86400 / 30)}mo ago`;
  return `${Math.floor(sec / 86400 / 365)}y ago`;
};

const shortModel = (m) => {
  if (!m) return "unknown";
  const s = m.toLowerCase();
  const major = (s.match(/\d+(?:[.-]\d+)?/) || [""])[0].replace("-", ".");
  if (s.includes("fable")) return "Fable" + (major ? " " + major : "");
  if (s.includes("mythos")) return "Mythos" + (major ? " " + major : "");
  if (s.includes("opus")) return "Opus" + (major ? " " + major : "");
  if (s.includes("sonnet")) return "Sonnet" + (major ? " " + major : "");
  if (s.includes("haiku")) return "Haiku" + (major ? " " + major : "");
  return m;
};

const shortDate = (yyyymmdd) => {
  if (!yyyymmdd) return "";
  const d = new Date(yyyymmdd);
  if (isNaN(d)) return yyyymmdd;
  return d.toLocaleDateString(undefined, { month: "short", day: "2-digit" });
};

const RANGE_LABELS = { "1d": "1 day", "7d": "7 days", "30d": "30 days", "90d": "90 days", "all": "all-time", "custom": "custom" };

const billable = (o) => (o.input_tokens || 0) + (o.output_tokens || 0)
  + (o.cache_create_5m_tokens || 0) + (o.cache_create_1h_tokens || 0);

const totalTokens = (o) => billable(o) + (o.cache_read_tokens || 0);

const buildTotals = (r, all, m30, w7, today, yday, range, plus, plusKey) => {
  const cacheReadRange = range.cache_read_tokens || 0;
  const billableRange = billable(range);
  const cacheHit = cacheReadRange + billableRange > 0
    ? cacheReadRange / (cacheReadRange + billableRange)
    : 0;
  const plusObj = plus || {};
  return {
    plusKey,
    plusLabel: RANGE_LABELS[plusKey] || plusKey,
    plusCost: plusObj.cost_usd || 0,
    plusTokens: totalTokens(plusObj),
    plusSessions: plusObj.sessions || 0,
    cost: all.cost_usd || 0,
    today: today.cost_usd || 0,
    yesterday: yday.cost_usd || 0,
    week: w7.cost_usd || 0,
    month: m30.cost_usd || 0,
    range: range.cost_usd || 0,
    rangeKey: r,
    rangeLabel: RANGE_LABELS[r] || r,
    rangeSessions: range.sessions || 0,
    todayTokens: totalTokens(today),
    yesterdayTokens: totalTokens(yday),
    weekTokens: totalTokens(w7),
    rangeTokens: totalTokens(range),
    allTokens: totalTokens(all),
    inputTokens: range.input_tokens || 0,
    outputTokens: range.output_tokens || 0,
    cacheReadTokens: range.cache_read_tokens || 0,
    cacheWriteTokens: (range.cache_create_5m_tokens || 0) + (range.cache_create_1h_tokens || 0),
    sessions: m30.sessions || 0,
    turns: all.turns || 0,
    avgTurnsPerSession: all.sessions ? (all.turns / all.sessions) : 0,
    cacheHitRate: cacheHit,
  };
};

const buildDaily = (daily) => daily.map((d) => ({
  date: shortDate(d.day),
  cost: d.cost_usd || 0,
  input: d.input_tokens || 0,
  output: d.output_tokens || 0,
  cacheRead: d.cache_read_tokens || 0,
}));

const buildProjects = (projects, rangeCost) => projects.map((p) => ({
  slug: p.project_slug,
  name: p.project_name || p.project_slug,
  cost: p.cost_usd || 0,
  share: rangeCost > 0 ? (p.cost_usd || 0) / rangeCost : 0,
  sessions: p.sessions || 0,
  tokens: (p.input_tokens || 0) + (p.output_tokens || 0),
  lastActive: p.last_active || null,
})).sort((a, b) => b.cost - a.cost);

const buildModels = (byModel) => {
  const totalBillable = byModel.reduce((a, m) => a + billable(m), 0) || 1;
  return byModel.map((m) => ({
    name: m.model,
    short: shortModel(m.model),
    cost: m.cost_usd || 0,
    share: billable(m) / totalBillable,
    tokens: billable(m),
  })).sort((a, b) => b.cost - a.cost);
};

const buildSessions = (rows) => rows.map((s) => ({
  id: s.session_id ? s.session_id.slice(0, 8) : "—",
  fullId: s.session_id || "",
  project: s.project_name || s.project_slug || "—",
  started: fmtTime(s.started),
  turns: s.turns || 0,
  tokens: s.tokens || 0,
  cost: s.cost_usd || 0,
  model: shortModel(s.model),
  firstPrompt: (s.first_prompt || "").replace(/\s+/g, " ").trim(),
  tags: Array.isArray(s.tags) ? s.tags : [],
  _raw: s,
}));

const buildPrompts = (prompts) => prompts.map((p) => ({
  id: p.user_uuid || Math.random().toString(36).slice(2),
  project: p.project_slug || "—",
  session: p.session_id ? p.session_id.slice(0, 8) : "—",
  time: relTime(p.timestamp),
  model: shortModel(p.model),
  tokens: p.billable_tokens || 0,
  cost: p.estimated_cost_usd || 0,
  // A synced prompt has a length, but its text stays on the other machine.
  preview: (p.prompt_text || (p.prompt_chars ? "(text on the other machine)" : "")).slice(0, 240).replace(/\s+/g, " "),
}));

const buildSkills = (skills) => skills.map((s) => ({
  name: s.skill,
  invocations: s.invocations || 0,
  sessions: s.sessions || 0,
  tokensPerCall: s.tokens_per_call,
  tokens: s.est_tokens != null ? s.est_tokens : null,
  cost: s.est_cost_usd != null ? s.est_cost_usd : null,
  estimated: s.estimated === true,
}));

const buildTips = (tips) => (Array.isArray(tips) ? tips : []).map((t) => ({
  key: t.key || null,
  type: t.severity || t.type || "info",
  title: t.title || t.key || "Tip",
  body: t.body || t.message || "",
  project_slug: t.project_slug || null,
  project_cwd: t.project_cwd || null,
  category: t.category || null,
  target: t.target || null,
  count: t.count || 0,
  sessions: t.sessions || 0,
  api_opus: t.api_opus || 0,
  api_sonnet: t.api_sonnet || 0,
  savings: t.savings || 0,
}));

const buildHourly = (hourlyRaw) => Array.from({ length: 24 }, (_, i) => {
  const b = (Array.isArray(hourlyRaw) && hourlyRaw[i]) || null;
  return b ? (b.cost_usd || 0) : 0;
});

const buildHourlyDetail = (hourlyRaw) => {
  const now = new Date();
  return Array.from({ length: 24 }, (_, i) => {
    const b = (Array.isArray(hourlyRaw) && hourlyRaw[i]) || null;
    const ts = new Date(now.getTime() - (23 - i) * 3600 * 1000);
    const hh = String(ts.getHours()).padStart(2, "0");
    return {
      date: `${hh}:00`,
      cost: b ? (b.cost_usd || 0) : 0,
      input: b ? (b.input_tokens || 0) : 0,
      output: b ? (b.output_tokens || 0) : 0,
      cacheRead: b ? (b.cache_read_tokens || 0) : 0,
    };
  });
};

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

// activityRaw is server-aggregated turn counts: [{ dow, hour, turns }],
// where dow follows strftime('%w') (0=Sun…6=Sat) in the user's local
// timezone. Map onto the Mon-first WEEKDAYS grid.
const buildHeatmap = (activityRaw) => {
  const heatmap = WEEKDAYS.map((day) => ({ day, cells: Array.from({ length: 24 }, () => 0) }));
  (Array.isArray(activityRaw) ? activityRaw : []).forEach((cell) => {
    const dayIdx = ((cell.dow ?? 0) + 6) % 7;
    const hour = cell.hour ?? 0;
    if (hour < 0 || hour > 23) return;
    heatmap[dayIdx].cells[hour] += cell.turns || 0;
  });
  return heatmap;
};

const buildToday = (today) => {
  const input = today.input_tokens || 0;
  const output = today.output_tokens || 0;
  const cacheRead = today.cache_read_tokens || 0;
  const cacheWrite = (today.cache_create_5m_tokens || 0) + (today.cache_create_1h_tokens || 0);
  const billableTok = input + output + cacheWrite;
  const cacheHitRate = (cacheRead + billableTok) > 0
    ? cacheRead / (cacheRead + billableTok)
    : 0;
  return {
    cost: today.cost_usd || 0,
    tokens: input + output + cacheRead + cacheWrite,
    inputTokens: input,
    outputTokens: output,
    cacheReadTokens: cacheRead,
    cacheWriteTokens: cacheWrite,
    cacheHitRate,
    sessions: today.sessions || 0,
  };
};

const buildLastPrompt = (rows) => {
  const r = Array.isArray(rows) && rows[0] ? rows[0] : null;
  if (!r) return null;
  return {
    cost: r.estimated_cost_usd || 0,
    tokens: r.billable_tokens || 0,
    model: shortModel(r.model),
    timestamp: r.timestamp || null,
    project: r.project_slug || null,
  };
};

const buildPromptsToday = (today) => {
  const count = today.turns || 0;
  const cost = today.cost_usd || 0;
  return { count, avgCost: count > 0 ? cost / count : 0, totalCost: cost };
};

const buildActiveSession = (rows) => {
  const r = Array.isArray(rows) && rows[0] ? rows[0] : null;
  if (!r || !r.started) return null;
  const started = new Date(r.started).getTime();
  const ended = r.ended ? new Date(r.ended).getTime() : started;
  return {
    id: r.session_id || null,
    project: r.project_name || r.project_slug || "—",
    cost: r.cost_usd || 0,
    tokens: r.tokens || 0,
    started: r.started,
    ended: r.ended || r.started,
    durationMs: Math.max(0, ended - started),
    idleMs: Math.max(0, Date.now() - ended),
  };
};

const buildIdleSince = (sessions, prompts) => {
  const candidates = [];
  if (sessions[0] && sessions[0].ended) candidates.push(new Date(sessions[0].ended).getTime());
  if (prompts[0] && prompts[0].timestamp) candidates.push(new Date(prompts[0].timestamp).getTime());
  if (candidates.length === 0) return null;
  return new Date(Math.max(...candidates)).toISOString();
};

const buildSkillOfDay = (skills) => {
  if (!Array.isArray(skills) || skills.length === 0) return null;
  const top = skills.slice().sort((a, b) => (b.invocations || 0) - (a.invocations || 0))[0];
  if (!top || !top.invocations) return null;
  return {
    name: top.skill,
    invocations: top.invocations || 0,
    sessions: top.sessions || 0,
  };
};

const buildDeltaPair = (current, previous) => {
  const cur = current.cost_usd || 0;
  const prev = previous.cost_usd || 0;
  const delta = cur - prev;
  const pct = prev > 0 ? delta / prev : (cur > 0 ? 1 : 0);
  return { current: cur, previous: prev, delta, pct };
};

const buildPeakHour = (hourlyRaw) => {
  const arr = Array.isArray(hourlyRaw) ? hourlyRaw : [];
  if (arr.length === 0) return null;
  let bestIdx = -1;
  let bestCost = -1;
  arr.forEach((b, i) => {
    const c = (b && b.cost_usd) || 0;
    if (c > bestCost) { bestCost = c; bestIdx = i; }
  });
  if (bestIdx < 0 || bestCost <= 0) return null;
  // hourlyRaw is oldest→newest over the last 24h; convert idx to clock hour.
  const now = new Date();
  const ts = new Date(now.getTime() - (arr.length - 1 - bestIdx) * 3600 * 1000);
  return { hour: ts.getHours(), cost: bestCost };
};

// The endpoint's figures, with the thresholds of alerts just sent put back.
const buildBudgetAlerts = (status, { monthly, weekly, five_hour }) => {
  if (!status) return null;
  return {
    ...status,
    ...(monthly && { newly_crossed: monthly.newly_crossed }),
    ...(weekly && { newly_crossed_weekly: weekly.newly_crossed }),
    ...(five_hour && { newly_crossed_5h: five_hour.newly_crossed }),
  };
};

const buildBurn = (hourly, weekCost) => {
  const lastHour = hourly[hourly.length - 1] || 0;
  const weeklyAvg = (weekCost / 7 / 24) || 0;
  return {
    rate: lastHour,
    weeklyAvg,
    multiple: weeklyAvg > 0 ? lastHour / weeklyAvg : 0,
  };
};

export const EMPTY_DATA = () => ({
  totals: {}, daily: [], projects: [], models: [], tools: [],
  sessions: [], prompts: [], skills: [], tips: [],
  hourly: Array(24).fill(0),
  heatmap: WEEKDAYS.map((d) => ({ day: d, cells: Array(24).fill(0) })),
  burn: { rate: 0, weeklyAvg: 0, multiple: 0 },
  plan: { plan: "max" },
  limits: null,
  budget: null,
  phase: null,
  tags: [],
  prefs: null,
});

// `c` holds the last raw answer per registry key; a missing one yields the
// empty shape for its slot.
export function buildMockData(c, { range, plusKey, loading }) {
  const totals = buildTotals(range, c.overviewAll || {}, c.overview30 || {}, c.overview7 || {}, c.overviewToday || {}, c.overviewYday || {}, c.overviewRange || {}, c.overviewPlus || {}, plusKey);
  const hourly = buildHourly(c.hourlyRaw || []);
  return {
    totals,
    daily:    buildDaily(c.daily || []),
    dailyPlus: buildDaily(c.dailyPlus || []),
    projects: buildProjects(c.projects || [], totals.range),
    models:   buildModels(c.byModel || []),
    modelEfficiency: Array.isArray(c.modelEfficiency) ? c.modelEfficiency : [],
    tools:    (c.tools || []).map((t) => ({ name: t.tool_name, calls: t.calls || 0, tokens: t.result_tokens || 0 })),
    sessions: buildSessions(c.sessionsRaw || []),
    topSessions: buildSessions(c.topSessionsRaw || []),
    prompts:  buildPrompts(c.prompts || []),
    skills:   buildSkills(c.skills || []),
    tips:     buildTips(c.tips || []),
    hourly,
    hourlyDetail: buildHourlyDetail(c.hourlyRaw || []),
    heatmap:  buildHeatmap(c.activityRaw || []),
    burn:     buildBurn(hourly, totals.week),
    today:    buildToday(c.overviewToday || {}),
    plan:     c.planResp || { plan: "max" },
    limits:   c.limitsResp || null,
    budget:   c.budgetResp || null,
    phase:    c.phaseResp || null,
    tags:     Array.isArray(c.tagsResp) ? c.tagsResp : [],
    prefs:    c.prefsResp || null,
    lastPrompt:    buildLastPrompt(c.recentPromptsRaw || []),
    promptsToday:  buildPromptsToday(c.overviewToday || {}),
    activeSession: buildActiveSession(c.sessionsRaw || []),
    idleSince:     buildIdleSince(c.sessionsRaw || [], c.recentPromptsRaw || []),
    skillOfDay:    buildSkillOfDay(c.skillsToday || []),
    wow:           buildDeltaPair(c.overview7 || {}, c.prevWeekOv || {}),
    mom:           buildDeltaPair(c.overview30 || {}, c.prevMonthOv || {}),
    peakHour:      buildPeakHour(c.hourlyRaw || []),
    cacheStats:    c.cacheStats || { days: [], avg_7d: 0, avg_30d: 0 },
    burnRate:      c.burnRate || null,
    budgetAlerts:  buildBudgetAlerts(c.budgetAlerts, c.crossed || {}),
    toolCosts:     c.toolCosts || { tools: [], mcp_servers: [], total_cost_usd: 0, days: 30 },
    anomalies:     Array.isArray(c.anomalies) ? c.anomalies : [],
    scanError:     c.scanError || null,
    loadError:     c.loadError || null,
    loading,
  };
}

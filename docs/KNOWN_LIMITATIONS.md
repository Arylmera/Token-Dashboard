# Known Limitations

None of these are blockers — the dashboard still gives you useful
information. They're the rough edges you'll notice if you look hard.

## Skills token counts are partial

The Skills route shows every skill Claude Code invoked, how many times,
across how many sessions, and when. The **est. tokens** column is
populated only for skills whose `SKILL.md` lives under
`~/.claude/skills/`, `~/.claude/scheduled-tasks/`, or
`~/.claude/plugins/`. Skills registered elsewhere (project-local
`.claude/skills/`, or invocations that go through the `Task` tool with
a skill-shaped `subagent_type`) show invocation counts but leave the
estimates blank. The catalog scan walks all three roots once per
minute (`crates/token-dashboard-core/src/skills_catalog.rs`).

## Cost for Pro / Max users is API-equivalent, not subscription value

Settings lets you select your pricing plan, but the Overview cost
number is always the API-equivalent (what the same usage would have
cost on pay-per-token rates). If you're on Pro you pay a flat
$20/month regardless of how much of that API-equivalent number you
rack up. There's no "subscription ROI" math — Anthropic doesn't
publish per-plan rate limits as public JSON, and faking it would be
worse than not doing it.

## Cowork sessions are invisible

Cowork mode runs server-side. Those sessions don't write JSONL to
`~/.claude/projects/` and the dashboard can't see them.

## Non-standard model names get tier-fallback pricing

If a transcript references a model ID not in `pricing.json` (e.g. a
future snapshot that isn't in our table yet), cost is estimated from
the tier substring (`opus` / `sonnet` / `haiku`) in the name. The UI
marks these as `estimated: true`. If the model name contains none of
those substrings, cost is reported as null.

## First scan can be slow

The first scan on a heavy user's machine reads tens of MB across
hundreds of JSONLs. Subsequent scans are incremental (size +
byte-offset tracking in the `files` table), so they're fast.

## Tool calls are missing from history read by 5.1.14 or earlier

Those versions kept only the tool calls of the last line of an answer. New
lines are read correctly, but the app never reads old ones again by itself. To
fill the gap, start the new version once, quit it (also in the tray), and run
[`scripts/reread-history.py`](../scripts/reread-history.py):

```bash
python scripts/reread-history.py          # shows what it would do
python scripts/reread-history.py --run    # backup, check, reset the scan marks
```

The next start reads all transcripts again in the background, about half an
hour for 10 GB. Transcripts that Claude Code has deleted cannot be read again:
their figures stay as they are. One that comes back, for example with its
drive, is read then. The script refuses until the
new version has opened the database once. It needs free space for twice the
database, and prints how to go back.

A transcript that another program locks is skipped, and the app tries it again
at each scan. To see if one is left, quit the app when it has finished and run
the script again: it names the transcripts that were not read to the end.

## Running two dashboards against the same DB

Both will fight over the SQLite file and produce inconsistent numbers
plus occasional `database is locked` errors. Only run one at a time.
To view from a second device, run the headless cli with
`HOST=0.0.0.0 PORT=8080 cargo run -p token-dashboard-cli` and point the
second device's browser at it.

## webkit2gtk SSE drops on Linux

webkit2gtk has a documented history of dropping idle long-poll
connections. The frontend's `stream-client.js` includes a 90-second
first-frame watchdog and a 3-failure consecutive-reconnect counter
that switches the page into a 15-second polling loop instead. Once
polling is active it stays active for that page session — flapping
between modes would be worse. A manual reload reverts to SSE.

## Attached-source ATTACH layer not yet wired

The 3.x server unioned attached external SQLite sources into every
read query via SQLite ATTACH + UNION ALL views. The Rust port reads
from `messages` / `tool_calls` directly. When no sources are attached
the output is identical (the python view was a passthrough); when a
user attaches a second DB, totals will only reflect the local DB
until the ATTACH layer ports.

## project_name reuses project_slug

Projects routes show `project_name` equal to the JSONL directory slug
(`C--work-foo`, etc.) rather than a friendly repo name. The cwd-walking
that derived friendlier names in 3.x is a Phase 2 follow-up. The slug
is still informative — it's the directory under
`~/.claude/projects/`.

## Budget threshold notifications are platform-conditional

When you cross a configured budget threshold (50/80/100% by default,
edit the list via `POST /api/budget-alerts/config`), the Tauri shell
fires an OS notification. Behavior varies:

- **Windows**: shown as a standard toast.
- **macOS**: first run prompts for notification permission. If you
  decline, notifications stay silent until you re-enable in
  System Settings → Notifications → Token Dashboard.
- **Linux**: requires a running notification daemon (most desktop
  environments ship one). Notifications no-op silently if absent.

The in-app banner on the Overview page is the fallback — it always
appears regardless of OS notification state. The Tauri shell also
needs to be running for OS notifications; headless CLI runs only
broadcast the SSE event without surfacing a toast.

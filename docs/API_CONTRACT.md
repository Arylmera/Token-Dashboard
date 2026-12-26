# Backend API contract

What a client of the embedded server can rely on, beyond the route list. The
routes, their parameters and their bodies are in
[`openapi.json`](../crates/token-dashboard-cli/openapi.json): the server returns
it at `/api/openapi.json`, the API tab renders it, and a test keeps it equal to
the router in `crates/token-dashboard-cli/src/routes/mod.rs`.

The environment variables are listed in [CLAUDE.md](../CLAUDE.md#customizing).

## Responses

Bodies are JSON, except the CSV and database exports and the event stream. An
error raised by a handler is `{"error": "<message>"}` with a matching status.
A body or query that does not parse gets the framework's plain-text 4xx.

`GET /api/health` returns `{"ok": true, "version": "<app version>"}`. It reads
no data, so use it to poll for readiness.

## Event stream

`GET /api/stream` is a server-sent event stream. Every event is **named**, so
use `addEventListener("<name>", …)`; `onmessage` receives nothing.

| Event | Sent when |
| --- | --- |
| `hello` | on connect; carries the current `scan_error`, or `null` |
| `scan_complete` | a scan stored new rows (lists the sessions, projects, days and models it touched), or a database was imported (no lists) |
| `scan_idle` | a scan found nothing new |
| `scan_error` | scans start to fail or to skip transcripts that cannot be read (the message names them), or work again (`message: null`) |
| `limits_refreshed` | new rate-limit values are stored |
| `preferences` | a preference changed, except the two limit reset times |
| `sources` | a source was added, switched or removed |
| `tags` | the tags of a session changed |
| `budget_alert` | a monthly, weekly or five-hour threshold is crossed |
| `remote_sync_complete` | a scheduled pull from another machine stored rows or failed; a pull started by request answers in its response only |
| `lagged` | this client fell behind and missed events: read everything again |

A comment line every 15 s keeps an idle connection open. A scan runs at least
every 120 s, and each scan that works sends `scan_complete` or `scan_idle`. The
page calls its figures stale after 5 minutes without either.

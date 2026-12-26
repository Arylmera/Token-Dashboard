# CLAUDE.md

Guidance for Claude Code when working in this repository.

## Project overview

**Token Dashboard** — a local desktop dashboard for tracking Claude Code token usage, costs, and session history. Reads the JSONL transcripts Claude Code writes to `~/.claude/projects/` and turns them into per-prompt cost analytics, tool/file heatmaps, subagent attribution, cache analytics, project comparisons, and a rule-based tips engine.

Inspired by [phuryn/claude-usage](https://github.com/phuryn/claude-usage) but diverges in UI (React 18 bundled with esbuild, dark theme, hash router, SSE refresh) and scope (expensive-prompt drill-down, skills view, tips engine, streaming-snapshot dedup). See `docs/inspiration.md` for the original's feature set.

## Status

**5.0 line — Rust + Tauri.** The 3.x Python + Electron stack is no longer in the tree; existing 3.x users keep their installed builds, future development targets v5 only. Workspace builds clean on `cargo build --workspace`; ~180 tests across `core` + `cli` (run `cargo test --workspace` for the live count). Tauri shell verified on Windows; macOS and Linux QA happens via the release-tauri pipeline.

## Architecture

```
crates/
  token-dashboard-core/   scanner, db, queries, pricing, preferences,
                          tips, skills_catalog, anthropic_sync, sources.
                          No process model — just a library.
  token-dashboard-cli/    axum router + tokio bin (`token-dashboard`).
                          Owns the /api/* surface and the SSE bus.
                          Handlers: src/routes/<domain>.rs, wired in
                          routes/mod.rs::app.
  token-dashboard-tauri/  Tauri 2 desktop shell. Links the cli as a
                          library and calls app(state) directly inside
                          the tauri runtime — single process. The
                          analytics surface spawns no subprocess. The
                          src/live/ module (ported from Praetorium) is
                          the one exception: it drives the `claude` CLI
                          (process.rs) and watches ~/.claude/projects/
                          (session_watch.rs), streaming events to the
                          frontend over Tauri IPC channels. main.rs
                          boots the server; windows, widget, tray, glass,
                          alerts and updates have one module each.
  praetorium-core/        Pure parser/vault library (no Tauri, no db,
                          no async runtime) backing the Live feature.

frontend/                 React 18 + esbuild (`entry.jsx` →
                          `frontend/dist/app.js`). The webview talks
                          directly to /api/* through the embedded
                          server. api-client.js fetches, mock-data.js
                          shapes window.MOCK_DATA, stream-client.js holds
                          the SSE connection that drives view refreshes.
docs/                     plan, design, roadmap, inspiration.
```

## Data source

Claude Code writes one JSONL file per session to `~/.claude/projects/<project-slug>/<session-id>.jsonl`. Each line is a message record; usage fields live at `message.usage` and model identifier at `message.model`. The scanner (`crates/token-dashboard-core/src/scanner.rs`) is incremental — it tracks each file's byte offset in the `files` table and only reads new bytes on subsequent scans. A file whose size equals its offset is skipped whatever its mtime (transcripts are append-only; backup and sync tools touch mtimes in bulk). Rows and offset commit together, in batches of `BATCH_ROWS`.

## Conventions

- **Fully local.** No telemetry, no remote calls for user data. Tests run offline. **Exception:** the limits sync (`cli/src/oauth.rs`) makes one Anthropic API call with the local Claude Code login to read rate-limit headers. It runs on `POST /api/limits/sync_oauth`, and, once the user has turned on **Live limits** in Settings, by itself at startup and after a scan that found new messages (at most one per throttle window after a success, failed syncs retry on the next such scan). That switch sets `limits_enabled` and `limits_source` (`oauth` on, `jsonl` off); the automatic sync needs both, and both are off by default. An expired login is refreshed first, which writes the new tokens back to Claude Code's credential store on Windows and Linux.
- **rusqlite parameter binding always.** Any `format!()` in a SQL statement must interpolate only internal, caller-controlled values (column names, placeholder lists). User-reachable values go through `?` via `params!` or `params_from_iter`.
- **Streaming-snapshot dedup.** When adding scanner logic that joins the `messages` table, remember `(session_id, message_id)` is the dedup key, not `uuid`. See `scanner::evict_prior_snapshots` and the migration note in `db::migrate_add_message_id`.
- **Launch queries stay on covering indexes.** `messages` rows are wide and the DB reaches several GB, so a windowed report that fetches them takes tens of seconds when the OS cache is cold (warm timings hide it). Aggregate over `usage_hourly`, or over `idx_messages_usage` / `idx_tools_usage` via `INDEXED BY`; extend the index when a report needs another column. A new index can also divert a query that names none (the prompts report went from 0.3 s to 75 s): re-time every report after adding one. In the frontend registry (`api-client.js`), only cheap endpoints may carry `first: true`: they gate the first paint.
- **Small files with clear responsibilities.** If a file grows past ~600 lines or accretes three distinct concerns, split it.

## Tauri build prereqs

The frontend bundle must exist at `frontend/dist/app.js` before `cargo run -p token-dashboard-tauri` or `cargo tauri build`. Run `cd frontend && npm install && npm run build` once. (Tauri's `beforeBuildCommand` hook is intentionally omitted: Tauri 2 picks `frontend_dir` by walking up from `tauri.conf.json` for a `package.json`; this repo has none at the workspace root, so the hook resolves outside the tree. CI's `release-tauri` workflow pre-builds the frontend explicitly.) The shell walks upward from the binary to find `frontend/index.html`; override with `TOKEN_DASHBOARD_STATIC` when bundling for distribution.

## Frontend cache (avoid re-reading hot files)

**`frontend/styles.css`** — single bundled stylesheet, do not split (esbuild order matters).
- Root scope: `.dir-a-root` (everything is namespaced under it). Glass-mode toggle: `.dir-a-root.is-glass`.
- Component classes: `.a-card`, `.a-kpi`, `.a-kpi-row`, `.a-strip`, `.a-strip-{left,mid,right}`, `.a-topbar`, `.a-table`, `.a-sticky-head`, `.a-glass-slider`, `.a-metric`, `.a-pre`.
- Theme tokens (CSS vars): `--bg`, `--panel`, `--panel-2`, `--iron-border`, `--iron-border-2`, `--bone`, `--gull`, `--gull-2`, `--accent`, `--accent-2`, `--good`, `--pos`, `--warn`, `--bad`, `--grid-dot`.
- Themes (19, registered in `frontend/src/theme.js`, grouped Dark/Light/Special): default `bench` carries **no class**; the other 18 are classes. Dark: `theme-dim`, `theme-forge`, `theme-forest`, `theme-dusk`, `theme-ocean`, `theme-matrix`, `theme-rose`, `theme-bb-dark`, `theme-cyber-dark`. Light: `theme-paper`, `theme-linen`, `theme-mint`, `theme-lilac`, `theme-bb-light`, `theme-cyber-light`. Special (animated ambient canvas + custom fonts): `theme-terminal`, `theme-cockpit`, `theme-grimdark`. Defined as `.dir-a-root.theme-X { --bg:…; --panel:…; … }` blocks. Full design reference: [docs/DESIGN.md](docs/DESIGN.md) §2.

**`frontend/src/routes/overview.jsx`** — Overview tab root, ~160 lines. Holds `Overview` (root), `KpiRow`, `KpiSpark` + helpers `sparkOf`, `cacheHitOf`. Cards live in `frontend/src/routes/overview/`:
- `banners.jsx` — `BudgetAlertBanner`, `BudgetBanner` (`BUDGET_LABEL`).
- `burn-rate.jsx` — `BurnRateCard` (`fmtTokensShort` — deliberately distinct from format.js).
- `limits.jsx` — `LimitsCard`, `LimitWindow` (`toneFor`, `fmtResetIn` — deliberately distinct from widget.jsx variant).
- `phase-split.jsx` — `PhaseSplitCard` (`PHASE_COLORS`).
- `top-strip.jsx` — `TopStrip`.
- `daily-charts.jsx` — `DailyCharts`, `ChartAxis`; exports shared `rangeDaysFromKey` (imported back by overview.jsx).
- `projects-table.jsx` — `ProjectsTable`. `models.jsx` — `ModelLeaderboard`, `ModelsCard` (`MODEL_COLORS`, `colorFor`). `top-tools.jsx` — `TopToolsCard`. `anomaly.jsx` — `AnomalyCard`. `recent-sessions.jsx` — `RecentSessions`.
- Data via `window.MOCK_DATA` (populated by `api-client.js`). Endpoints used: `/api/overview`, `/api/limits`, `/api/budget`, `/api/phase-split`.

## Customizing

Env vars (Tauri shell uses sensible defaults; the headless cli respects `PORT` + `HOST`):

| Variable                     | Default                              |
|------------------------------|--------------------------------------|
| `PORT`                       | `8080` (cli only — tauri picks free) |
| `HOST`                       | `127.0.0.1`                          |
| `TOKEN_DASHBOARD_DB`         | `~/.claude/token-dashboard.db`       |
| `CLAUDE_PROJECTS_DIR`        | `~/.claude/projects`                 |
| `TOKEN_DASHBOARD_PRICING`    | (embedded copy of `pricing.json`)    |
| `TOKEN_DASHBOARD_STATIC`     | (auto-detected, points at `frontend/`) |
| `TOKEN_DASHBOARD_SYNC_TOKEN` | (unset; a token that lets other machines pull `/api/sync/snapshot`) |
| `TOKEN_DASHBOARD_HOST_ID`    | `host` (the name this machine signs its snapshot with) |

## Verifying changes

```bash
cargo test --workspace
cargo fmt --check
cargo clippy --all-targets --workspace -- -D warnings
npm --prefix frontend test
```

Frontend smoke check:

```bash
cd frontend && npm install && npm run build && cd ..
cargo run --release -p token-dashboard-tauri
```

For iterative frontend work, prefer `npm run dev` (esbuild `--watch` + sourcemap) over re-running `npm run build` on every change — it stays resident and rebuilds `dist/app.js` on save.

## Releasing

Branch model: **`develop`** is the working branch (always ahead); **`main`** is the released/stable branch (trails between releases). A release promotes develop→main — nothing else.

To release version `X.Y.Z`:

1. Bump the version in **4 spots** (keep in sync): `crates/token-dashboard-{core,cli,tauri}/Cargo.toml` and `crates/token-dashboard-tauri/tauri.conf.json`. (`Cargo.lock` is gitignored — only the 4 files commit.)
2. Commit on `develop`: `chore(release): bump version to X.Y.Z`, push.
3. Open a **`develop`→`main` PR** titled `Release vX.Y.Z`. Wait for CI green.
4. **Merge with a merge-commit** (not squash/rebase) — the `main-merge-commit-only` ruleset enforces this. `gh pr merge <n> --merge`.

**Updater signing:** release builds sign updater artifacts with the `TAURI_SIGNING_PRIVATE_KEY` repo secret (keypair at `~/.tauri/token-dashboard.key`, pubkey embedded in `tauri.conf.json`); the release job publishes `latest.json`, which installed apps poll via `tauri-plugin-updater`. If the secret is missing the bundler fails loudly. Local `cargo tauri build` needs `TAURI_SIGNING_PRIVATE_KEY_PATH=~/.tauri/token-dashboard.key` (plain `cargo build`/`cargo run` are unaffected).

**The merge IS the release. Never create or push a tag manually.** `.github/workflows/release-tauri.yml` has a `tag` job that fires on push to `main`, reads the version from `token-dashboard-tauri/Cargo.toml`, and auto-creates+pushes `vX.Y.Z` if it doesn't exist — which chains into the Win/macOS/Linux bundle builds, the GitHub Release, and winget/homebrew. Pre-tagging makes that job skip (`tagged=false`) and the main-push run won't build, so the release stalls. After it succeeds, `sync-main-to-develop` merges `main` back into `develop`.

Full walkthrough: [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md#releasing).

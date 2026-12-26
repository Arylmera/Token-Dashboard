# Changelog

All notable changes to Token Dashboard are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versioning follows [Semantic Versioning](https://semver.org/).

Auto-generated GitHub release notes (with full per-PR detail) live at
<https://github.com/Arylmera/Token-Dashboard/releases>. This file captures the
human-curated highlights.

## [Unreleased]

## [5.2.0] - 2026-12-26

### Changed
- Live rate limits are now opt-in: the app no longer calls Anthropic until you
  turn on **Live limits** in Settings, and turning it off stops the calls. If you
  had turned it on in 4.0.7 or later, it stays on. Otherwise limits are estimated from local
  transcripts.

### Fixed

- Tool calls of an answer that Claude Code writes over several transcript
  lines are all counted. Before, each line removed the calls of the line
  before it. This applies to newly read lines; rows already stored do not
  change.
- The tool cost and model efficiency reports show the real errors, result
  sizes and result costs; they read them on the wrong row and always showed
  zero.
- Prices that you edit in Settings are used in every cost: overview, projects,
  sessions, prompts, tags, budgets, alerts, tips and exports. The
  `TOKEN_DASHBOARD_PRICING` file also reaches the budget, burn-rate, anomaly
  and tool-cost reports. The cost of a skill and
  the Sonnet side of the right-size tip follow the newest Sonnet model.
- The right-size tip computes its savings from the price table, not from old
  fixed prices that made them about 3.5 times too high.
- The Overview page shows the priced cost of each day and each project.
  Before, it split the cost of the range by token count, which was wrong by up
  to 63 % per project.
- The share of each project divides by the cost of the same period, not by the
  all-time cost.
- The Token sink names the selected period instead of "all-time".
- The local limit estimate, the hourly chart and the activity map count from
  the exact start of their window. They took in the whole first day.
- Prompts today, turns per session and the activity map count only the prompts
  you typed. They also counted tool results and subagent prompts, about ten
  times too many.
- Wasted prompts finds the answer of nearly every long prompt, with the same
  pairing as the expensive prompts report. It matched about one in ten.
- Budget alerts are no longer lost or sent twice. Opening the page does not
  use up an alert, two scans that end together send it once, and an alert that
  nobody received is tried again after the next scan.
- The budget fields in Settings show the saved amounts again, and emptying a
  field removes its budget.
- Links from the calendar, the cache report and the anomalies open their own
  session. When the session is not in the list, the page says so and no longer
  shows another one.
- The activity map says local time, which is what it shows.
- The Tags page refreshes with the rest of the dashboard.
- The size and date buttons in Live > Explorer > Files sort the files, and
  each file shows its size.
- Notes and transcripts open in the Explorer on macOS and Linux.
- The 5h tile of the widget shows the used share. It always showed 0 %, and
  shows a dash when no limit is known.
- With live limits, the weekly forecast starts at the beginning of the week.
  It gave the reset date for every user.
- A pull from another machine that answers with something unreadable, or that
  cannot be stored, shows its error in Settings.
- A failed database export removes its temporary copy.
- An answer that another machine was still writing during a pull is counted
  once after the next pull. Its first part stayed and was added to the total.
- On Windows, a message from Live reaches Claude unchanged when Claude Code
  was installed with npm. With some characters in it, the run did not start.
- Links that leave the app are opened by Windows itself, not through a command
  line.
- The tray tooltip (and the badge on the macOS dock) shows the tokens and the
  cost of today. It showed the total of all time.
- When one report fails, the change of range goes on: the other figures appear
  and a banner names the failed request. Before, all the old figures stayed
  under the new title.
- Semi-bold figures and headings in the mono font use the real 600 weight, not
  bold.
- Settings says that attached sources are stored but not read yet.
- The folder chosen for Live > Explorer survives a restart, and a reset shows
  the default folder at once.
- Notes in Live > Explorer show without active content: scripts, event
  attributes and addresses that run code are left out. Other raw HTML in a
  note shows as text.
- The freshness badge says stale after five minutes without a scan, not after
  30 seconds without new usage. The cockpit theme uses the same rule.
- With local limits too, the weekly forecast counts down to the reset when the
  limit holds until then. Before, it said "cap reached" on the reset date.
- The budget alert card of the Overview shows again when a daily, weekly or
  monthly cap is spent, nearly spent, or will be at the present rate (API
  plan).
- "Import DB" counts an answer once when two exports of the same machine hold
  different lines of it.
- `scripts/reread-history.py` reads all transcripts again, once, to recover
  the tool calls that earlier versions lost. It makes a checked backup first,
  and a second run names the transcripts that could not be read yet.
- A partial copy of a transcript no longer replaces the final figures of an
  answer.
- A transcript that cannot be read, for example because another program locks
  it, no longer stops the scan. The others are read, the Overview names the
  skipped one, and each scan tries it again.

## [5.1.14] - 2026-12-25

### Added
- Pricing for Claude Opus 5.6 and Sonnet 5.6.

### Changed
- Launch after days without opening the app no longer waits on the disk:
  the reports read compact covering indexes, and the first screen paints
  before the slower ones land. The first launch after updating builds those
  indexes once, on a large history this takes a few extra seconds.
- Catching up on a backlog of transcripts commits in batches instead of once
  per row, and no longer replays files whose date changed but not their size.
- The database's write-ahead log shrinks back after a scan instead of keeping
  its largest size.

## [4.1.6] - 2026-05-25

### Added
- Calendar day-view tab.

## [4.1.5] - 2026-05-24

### Added
- Three new special themes: Terminal, Cockpit, and Grimdark.
- Dismiss button on tip cards.

### Fixed
- Activity heatmap now aggregates server-side over the full selected window.

## [4.1.4] - 2026-05-24

### Fixed
- OAuth limits sync no longer forces a manual `claude` re-login after the
  access token expires. The refresh now persists the rotated
  `accessToken`/`refreshToken`/`expiresAt` back to
  `~/.claude/.credentials.json` (Linux/Windows), so both the dashboard and
  Claude Code keep working off valid tokens. Refresh failures also log
  their underlying reason (e.g. `invalid_grant`) instead of masking every
  error as a generic "token expired" hint.
- The "today · hourly" spark on the Overview strip is scaled independently
  of the "burn · 7d daily" overlay. The two series live on different
  magnitudes, so a shared y-axis flattened today into a baseline sliver;
  each series now uses its own max.

## [4.1.3] - 2026-05-23

### Added
- Model-efficiency leaderboard (`/api/model_efficiency` + Overview card)
  ranking models by cost-per-token.
- Subscription-aware budget threshold alerts with remote-sync auto-pull.
- Multi-machine sync groundwork (`remote_sync`, `sync_snapshot`).

### Fixed
- Homebrew cask is now architecture-aware: the release pipeline hashes both
  the `aarch64` and `x64` DMGs and emits a per-arch `sha256`, so
  `brew install`/`brew upgrade` no longer fails with a checksum mismatch on
  Intel Macs (the cask URL served the x64 DMG while only the arm64 hash was
  published).

## [4.1.2] - 2026-05-21

### Changed
- Workspace lint policy centralised in root `Cargo.toml` (`[workspace.lints]`)
  and inherited by all crates; `rustfmt.toml` + `clippy.toml` checked in.
- `frontend/package-lock.json` is now tracked for reproducible installs.
- `crates/token-dashboard-cli/src/lib.rs` split into focused modules
  (2960 → 19 lines) for readability and quicker rebuilds.

### Fixed
- Long git project names are trimmed across all project columns (Overview,
  Token Sink, Budget) so wide repo paths no longer break table layout.

### Security
- `cargo-deny` + `cargo-audit` wired into the Rust CI workflow.
  `deny.toml` ignores the rust-unic / gtk-rs / proc-macro-error advisories
  pulled in transitively by tauri 2.x (no upstream fix yet).
- Tauri webview now ships a concrete Content Security Policy (replaces
  `"csp": null`).

## [4.1.1] - 2026-05-21
- Patch release on top of 4.1.0; see GitHub release notes for details.

## [4.1.0] - 2026-05-21
- Budget tab grouping + Cap UI polish.
- Auto-tag git projects + standalone remote-setup help window.

## [4.0.12] - 2026-05-17
- Bug-fix release.

## [4.0.11] - 2026-05-14

## [4.0.10] - 2026-05-14

## [4.0.9] - 2026-05-14

## [4.0.8] - 2026-05-14

## [4.0.7] - 2026-05-13

## [4.0.6] - 2026-05-12
- Multi-provider scaffold.
- SSE refresh fix.

## [4.0.5] - 2026-05-11

## [4.0.4] - 2026-05-10

## [4.0.3] - 2026-05-10

## [4.0.2] - 2026-05-10

## [4.0.1] - 2026-05-10

## [4.0.0] - 2026-05-10
- First Rust + Tauri release; replaces the 3.x Python + Electron stack.
- New crates: `token-dashboard-core` (scanner, db, queries, pricing),
  `token-dashboard-cli` (axum HTTP surface + SSE bus),
  `token-dashboard-tauri` (Tauri 2 desktop shell).
- React 18 frontend bundled with esbuild.

## Pre-4.0

The 3.x line (Python + Electron) and earlier are no longer maintained; their
release notes are preserved on GitHub.

[Unreleased]: https://github.com/Arylmera/Token-Dashboard/compare/v4.1.4...HEAD
[4.1.4]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.1.4
[4.1.3]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.1.3
[4.1.2]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.1.2
[4.1.1]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.1.1
[4.1.0]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.1.0
[4.0.12]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.12
[4.0.11]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.11
[4.0.10]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.10
[4.0.9]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.9
[4.0.8]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.8
[4.0.7]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.7
[4.0.6]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.6
[4.0.5]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.5
[4.0.4]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.4
[4.0.3]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.3
[4.0.2]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.2
[4.0.1]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.1
[4.0.0]: https://github.com/Arylmera/Token-Dashboard/releases/tag/v4.0.0

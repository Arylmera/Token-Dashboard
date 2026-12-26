#!/usr/bin/env python3
"""Make Token Dashboard read all Claude Code transcripts again, once.

Versions up to 5.1.14 lost part of the tool calls of an answer. The app reads
only new lines, so the history keeps the gap until the transcripts are read
again. This script makes a backup, checks it, and then clears the scan marks;
the next start of the app reads every transcript that is still on disk.
Nothing else is changed. Figures of transcripts that are gone stay as they are.

Install and start the new version once, quit it, then:

    python scripts/reread-history.py          # shows what it would do
    python scripts/reread-history.py --run    # does it

A second run changes nothing. Needs Python 3.8 or later, no packages.
"""

import argparse
import csv
import os
import shlex
import shutil
import sqlite3
import subprocess
import sys
import time

# "token-dashboard-app" is cut to 15 characters in the process list of Linux.
APP_NAMES = {"token-dashboard-app", "token-dashboard", "token dashboard"}
# Written in the transaction that clears the marks, so a restored backup is
# without it and can be handled again.
DONE_KEY = "history_reread_at"
COUNTED = ("messages", "tool_calls", "usage_hourly", "files", "plan")


class Refused(Exception):
    """The run stops here; the marks are as they were."""


def running_apps():
    """Names of the Token Dashboard programs that run now."""
    windows = os.name == "nt"
    command = ["tasklist", "/FO", "CSV", "/NH"] if windows else ["ps", "-A", "-o", "comm="]
    try:
        out = subprocess.run(
            command, capture_output=True, text=True, errors="replace", timeout=60, check=True
        ).stdout
    except (OSError, subprocess.SubprocessError) as e:
        raise Refused(f"cannot see which programs run: {e}")
    if windows:
        names = [row[0] for row in csv.reader(out.splitlines()) if row]
    else:
        names = [os.path.basename(line.strip()) for line in out.splitlines()]
    if not names:
        raise Refused("cannot see which programs run: the list is empty")
    return sorted({n for n in names if is_app(n)})


def is_app(name):
    name = name.lower()
    return (name[:-4] if name.endswith(".exe") else name) in APP_NAMES


def free_bytes(folder):
    return shutil.disk_usage(folder).free


def size_of(db):
    return sum(os.path.getsize(p) for p in (db, db + "-wal") if os.path.exists(p))


def gb(n):
    return f"{n / 1e9:.2f} GB"


def columns(conn, table):
    return {row[1] for row in conn.execute(f"PRAGMA table_info({table})")}


def check_schema(conn):
    # The app empties its tables when it adds one of these columns, which would
    # lose the figures of the transcripts that are gone. Never prepare that.
    for table, column in (
        ("messages", "message_id"),
        ("tool_calls", "use_id"),
        ("files", "provider"),
        ("plan", "v"),
        ("usage_hourly", "hour"),
    ):
        if column not in columns(conn, table):
            raise Refused(
                f"{table}.{column} is missing: this database is of an old "
                "version. Start the new version once, quit it, and run this again."
            )
    # Written by the first version that keeps all tool calls. With an older one
    # the re-read would lose them again.
    if not conn.execute("SELECT 1 FROM plan WHERE k = 'scanner_version'").fetchone():
        raise Refused(
            "the new version has not opened this database yet. Install it, start "
            "it once, quit it, and run this again."
        )


def done_at(conn):
    row = conn.execute("SELECT v FROM plan WHERE k = ?", (DONE_KEY,)).fetchone()
    return row and row[0]


def marks(conn):
    """Paths with a scan mark: (still on disk, gone)."""
    here, gone = [], []
    for (path,) in conn.execute("SELECT path FROM files WHERE provider = 'claude'"):
        (here if os.path.exists(path) else gone).append(path)
    return here, gone


def counts(conn):
    return {t: conn.execute(f"SELECT COUNT(*) FROM {t}").fetchone()[0] for t in COUNTED}


def check_space(db):
    # One copy for the backup, and as much again for what the re-read adds.
    need, free = 2 * size_of(db), free_bytes(os.path.dirname(db))
    if free < need:
        raise Refused(f"not enough disk space: {gb(need)} needed, {gb(free)} free")


def make_backup(conn, db):
    """A checked copy beside the database; an older backup is never replaced."""
    stamp = time.strftime("%Y%m%d-%H%M%S")
    backup, n = f"{db}.before-reread-{stamp}", 1
    while os.path.exists(backup):
        n += 1
        backup = f"{db}.before-reread-{stamp}-{n}"
    partial = backup + ".partial"
    try:
        copy = sqlite3.connect(partial)
        try:
            conn.backup(copy)
        finally:
            copy.close()
        check_backup(conn, partial)
        os.rename(partial, backup)
    finally:
        for leftover in (partial, partial + "-wal", partial + "-shm", partial + "-journal"):
            if os.path.exists(leftover):
                os.remove(leftover)
    return backup


def check_backup(conn, path):
    copy = sqlite3.connect(path)
    try:
        verdict = copy.execute("PRAGMA quick_check(1)").fetchone()[0]
        if verdict != "ok":
            raise Refused(f"the backup is damaged: {verdict}")
        want, got = counts(conn), counts(copy)
        if want != got:
            raise Refused(f"the backup is incomplete: {got} instead of {want}")
    finally:
        copy.close()


def clear_marks(conn, paths):
    conn.execute("BEGIN IMMEDIATE")
    try:
        conn.executemany("DELETE FROM files WHERE path = ?", ((p,) for p in paths))
        conn.execute(
            "INSERT OR REPLACE INTO plan (k, v) VALUES (?, ?)",
            (DONE_KEY, time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())),
        )
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise


def how_to_go_back(db, backup):
    if os.name == "nt":
        def q(path):
            return "'" + path.replace("'", "''") + "'"
        remove = f"Remove-Item -ErrorAction SilentlyContinue -LiteralPath {q(db + '-wal')}, {q(db + '-shm')}"
        copy = f"Copy-Item -Force -LiteralPath {q(backup)} -Destination {q(db)}"
    else:
        remove = f"rm -f {shlex.quote(db + '-wal')} {shlex.quote(db + '-shm')}"
        copy = f"cp {shlex.quote(backup)} {shlex.quote(db)}"
    return f"To go back: quit the app, then run these two commands:\n  {remove}\n  {copy}"


def open_alone(db):
    """A connection that no other program can share."""
    conn = sqlite3.connect(db, timeout=2, isolation_level=None)
    try:
        conn.execute("PRAGMA locking_mode = EXCLUSIVE")
        conn.execute("BEGIN EXCLUSIVE")
        conn.execute("COMMIT")
    except sqlite3.OperationalError as e:
        conn.close()
        raise Refused(f"another program uses the database ({e}): quit it first")
    return conn


def reread(db, run):
    db = os.path.abspath(db)
    if not os.path.isfile(db):
        raise Refused(f"no database at {db}")
    apps = running_apps()
    if apps:
        raise Refused(f"Token Dashboard is running ({', '.join(apps)}): quit it first, also in the tray")
    conn = open_alone(db)
    try:
        check_schema(conn)
        if done_at(conn):
            print(f"Already done at {done_at(conn)}. Nothing to do.")
            return
        here, gone = marks(conn)
        print(f"Database: {db} ({gb(size_of(db))})")
        print(f"Transcripts to read again: {len(here)}")
        print(f"Transcripts that are gone: {len(gone)} (their figures stay as they are)")
        if gone:
            print("  If they are on a drive that is not connected, connect it first.")
        if not here:
            print("Nothing to do.")
            return
        check_space(db)
        if not run:
            print("Nothing is changed. Add --run to do it, once the new version is installed.")
            return
        print("Making and checking the backup. This can take some minutes.")
        print("Do not start the app before you see 'Done'.", flush=True)
        backup = make_backup(conn, db)
        # Everything that can fail comes before the marks are cleared.
        print(f"Backup: {backup}")
        print(how_to_go_back(db, backup), flush=True)
        clear_marks(conn, here)
    finally:
        conn.close()
    print("Done. Start the app: it reads the transcripts again in the background.")
    print("Delete the backup when you are satisfied with the figures.")


def default_db():
    return os.environ.get("TOKEN_DASHBOARD_DB") or os.path.join(
        os.path.expanduser("~"), ".claude", "token-dashboard.db"
    )


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Make Token Dashboard read all Claude Code transcripts again, once."
    )
    parser.add_argument("--db", default=default_db(), help="default: %(default)s")
    parser.add_argument("--run", action="store_true", help="do it; without this, only show")
    args = parser.parse_args(argv)
    # A symlink has its -wal file beside the real database.
    db = os.path.realpath(args.db)
    try:
        reread(db, args.run)
    except (Refused, sqlite3.Error, OSError) as e:
        print(f"Stopped: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

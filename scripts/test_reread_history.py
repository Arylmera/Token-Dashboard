"""Tests of reread-history.py, on databases made here: python scripts/test_reread_history.py"""

import contextlib
import importlib.util
import io
import os
import sqlite3
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("reread", os.path.join(HERE, "reread-history.py"))
reread = importlib.util.module_from_spec(spec)
spec.loader.exec_module(reread)

SCHEMA = """
PRAGMA journal_mode = WAL;
CREATE TABLE files (path TEXT PRIMARY KEY, mtime REAL, bytes_read INTEGER, scanned_at REAL,
                    provider TEXT NOT NULL DEFAULT 'claude');
CREATE TABLE messages (uuid TEXT PRIMARY KEY, message_id TEXT, output_tokens INTEGER);
CREATE TABLE tool_calls (id INTEGER PRIMARY KEY, message_uuid TEXT, use_id TEXT);
CREATE TABLE usage_hourly (hour TEXT, n INTEGER);
CREATE TABLE plan (k TEXT PRIMARY KEY, v TEXT);
INSERT INTO messages VALUES ('a', 'm', 5), ('b', 'n', 6);
INSERT INTO tool_calls (message_uuid, use_id) VALUES ('a', 't');
INSERT INTO usage_hourly VALUES ('2026-12-01T10', 2);
INSERT INTO plan VALUES ('plan', 'max'), ('scanner_version', '2');
"""


class Reread(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = tmp.name
        self.db = os.path.join(tmp.name, "it's a test.db")
        self.kept = os.path.join(tmp.name, "kept.jsonl")
        self.codex = os.path.join(tmp.name, "codex.jsonl")
        self.gone = os.path.join(tmp.name, "gone.jsonl")
        for path in (self.kept, self.codex):
            open(path, "w").close()
        self.sql(SCHEMA)
        for path, provider in ((self.kept, "claude"), (self.gone, "claude"), (self.codex, "codex")):
            self.sql(f"INSERT INTO files VALUES ('{self.q(path)}', 1, 1, 1, '{provider}')")
        # The real app may run on this machine; the tests never look at it.
        patch = mock.patch.object(reread, "running_apps", return_value=[])
        self.apps = patch.start()
        self.addCleanup(patch.stop)

    @staticmethod
    def q(text):
        return text.replace("'", "''")

    def sql(self, script):
        conn = sqlite3.connect(self.db)
        conn.executescript(script)
        conn.close()

    def dump(self, path=None):
        conn = sqlite3.connect(path or self.db)
        try:
            return {
                t: conn.execute(f"SELECT * FROM {t} ORDER BY 1").fetchall() for t in reread.COUNTED
            }
        finally:
            conn.close()

    def backups(self):
        return sorted(f for f in os.listdir(self.dir) if "before-reread" in f)

    def call(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = reread.main(["--db", self.db, *args])
        return code, out.getvalue()

    def refused(self, reason):
        before = self.dump()
        code, out = self.call("--run")
        self.assertEqual(code, 1, out)
        self.assertIn(reason, out)
        self.assertEqual(self.dump(), before)
        self.assertEqual(self.backups(), [])

    def test_without_run_it_changes_nothing(self):
        before = self.dump()
        code, out = self.call()
        self.assertEqual(code, 0, out)
        self.assertIn("read again: 1\n", out)
        self.assertIn("gone: 1 ", out)
        self.assertEqual(self.dump(), before)
        self.assertEqual(self.backups(), [])

    def test_run_clears_only_the_marks_of_transcripts_on_disk(self):
        before = self.dump()
        code, out = self.call("--run")
        self.assertEqual(code, 0, out)
        after = self.dump()
        self.assertEqual([r[0] for r in after["files"]], sorted([self.codex, self.gone]))
        for table in ("messages", "tool_calls", "usage_hourly"):
            self.assertEqual(after[table], before[table])
        self.assertEqual(len(self.backups()), 1, "one backup, nothing left over")
        backup = os.path.join(self.dir, self.backups()[0])
        self.assertEqual(self.dump(backup), before)
        self.assertIn("To go back", out)
        self.assertIn(self.backups()[0], out)

    def test_a_second_run_does_nothing(self):
        self.call("--run")
        # The app has read the transcript again, so its mark is back.
        self.sql(f"INSERT INTO files VALUES ('{self.q(self.kept)}', 1, 9, 1, 'claude')")
        before, backups = self.dump(), self.backups()
        code, out = self.call("--run")
        self.assertEqual(code, 0, out)
        self.assertIn("Already done", out)
        self.assertEqual((self.dump(), self.backups()), (before, backups))

    def test_a_restored_backup_can_be_handled_again(self):
        before = self.dump()
        self.call("--run")
        first = self.backups()
        os.replace(os.path.join(self.dir, first[0]), self.db)
        self.assertEqual(self.dump(), before)
        code, out = self.call("--run")
        self.assertEqual(code, 0, out)
        self.assertNotIn("Already done", out)

    def test_an_older_backup_is_kept(self):
        with mock.patch.object(reread.time, "strftime", return_value="now"):
            path = self.db + ".before-reread-now"
            with open(path, "w") as f:
                f.write("older")
            self.assertEqual(self.call("--run")[0], 0)
        with open(path) as f:
            self.assertEqual(f.read(), "older")
        self.assertEqual(len(self.backups()), 2)

    def test_it_refuses_while_the_app_runs(self):
        self.apps.return_value = ["token-dashboard-app.exe"]
        self.refused("is running")

    def test_it_refuses_while_another_program_has_the_database_open(self):
        other = sqlite3.connect(self.db)
        other.execute("SELECT COUNT(*) FROM messages").fetchall()
        try:
            code, out = self.call("--run")
        finally:
            other.close()
        self.assertEqual(code, 1, out)
        self.assertIn("another program", out)
        self.assertEqual(self.backups(), [])

    def test_it_refuses_without_disk_space(self):
        with mock.patch.object(reread, "free_bytes", return_value=2 * reread.size_of(self.db) - 1):
            self.refused("not enough disk space")

    def test_it_refuses_a_database_that_the_app_would_empty(self):
        self.sql("ALTER TABLE tool_calls DROP COLUMN use_id")
        self.refused("tool_calls.use_id is missing")

    def test_it_refuses_before_the_new_version_has_run(self):
        self.sql("DELETE FROM plan WHERE k = 'scanner_version'")
        self.refused("has not opened this database")

    def test_the_way_back_is_shown_before_the_marks_go(self):
        with mock.patch.object(reread, "clear_marks", side_effect=OSError("stop")):
            code, out = self.call("--run")
        self.assertEqual(code, 1)
        self.assertIn("To go back", out)
        self.assertNotIn("Done. Start", out)

    def test_a_bad_backup_stops_the_run(self):
        real = reread.counts
        answers = iter([lambda c: real(c), lambda c: {**real(c), "messages": 1}])
        with mock.patch.object(reread, "counts", side_effect=lambda c: next(answers)(c)):
            self.refused("incomplete")

    def test_a_failure_in_the_transaction_changes_nothing(self):
        self.sql("CREATE TRIGGER no BEFORE INSERT ON plan BEGIN SELECT RAISE(ABORT, 'no'); END")
        before = self.dump()
        code, out = self.call("--run")
        self.assertEqual(code, 1, out)
        self.assertEqual(self.dump(), before)

    def test_a_missing_database_is_not_created(self):
        os.remove(self.db)
        code, _ = self.call("--run")
        self.assertEqual(code, 1)
        self.assertFalse(os.path.exists(self.db))


class AppNames(unittest.TestCase):
    def test_the_programs_of_each_system_are_known(self):
        for name in ("token-dashboard-app.exe", "Token-Dashboard.exe", "token-dashboard"):
            self.assertTrue(reread.is_app(name), name)
        for name in ("python.exe", "token-dashboard-helper.exe"):
            self.assertFalse(reread.is_app(name), name)


if __name__ == "__main__":
    unittest.main()

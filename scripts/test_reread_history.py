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
        self.projects = os.path.join(tmp.name, "projects")
        self.other = os.path.join(tmp.name, "other")
        os.mkdir(self.projects)
        os.mkdir(self.other)
        self.kept = os.path.join(self.projects, "kept.jsonl")
        self.codex = os.path.join(self.other, "codex.jsonl")
        self.gone = os.path.join(self.projects, "gone.jsonl")
        for path in (self.kept, self.codex):
            self.write(path, "{}\n")
        self.sql(SCHEMA)
        for path, provider in ((self.kept, "claude"), (self.gone, "claude"), (self.codex, "codex")):
            self.sql(f"INSERT INTO files VALUES ('{self.q(path)}', 1, 3, 1, '{provider}')")
        # The real app may run on this machine; the tests never look at it.
        patch = mock.patch.object(reread, "running_apps", return_value=[])
        self.apps = patch.start()
        self.addCleanup(patch.stop)

    @staticmethod
    def write(path, text):
        with open(path, "w", newline="") as f:
            f.write(text)

    def app_reads(self, path, upto):
        self.sql(f"UPDATE files SET bytes_read = {upto} WHERE path = '{self.q(path)}'")

    @contextlib.contextmanager
    def blocked(self, path):
        """Another program locks the file; elsewhere, this user may not read it."""
        if os.name == "nt":
            import msvcrt

            with open(path, "r+b") as f:
                msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
                try:
                    yield
                finally:
                    f.seek(0)
                    msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            if os.geteuid() == 0:
                self.skipTest("root can read every file")
            os.chmod(path, 0)
            try:
                yield
            finally:
                os.chmod(path, 0o600)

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
            code = reread.main(["--db", self.db, "--projects", self.projects, *args])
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

    def test_run_resets_only_the_marks_of_transcripts(self):
        before = self.dump()
        code, out = self.call("--run")
        self.assertEqual(code, 0, out)
        after = self.dump()
        read = {row[0]: row[2] for row in after["files"]}
        self.assertEqual(read, {self.kept: 0, self.codex: 3, self.gone: 0})
        for table in ("messages", "tool_calls", "usage_hourly"):
            self.assertEqual(after[table], before[table])
        self.assertEqual(len(self.backups()), 1, "one backup, nothing left over")
        backup = os.path.join(self.dir, self.backups()[0])
        self.assertEqual(self.dump(backup), before)
        self.assertIn("To go back", out)
        self.assertIn(self.backups()[0], out)

    def test_a_second_run_does_nothing(self):
        self.call("--run")
        self.app_reads(self.kept, 3)
        before, backups = self.dump(), self.backups()
        code, out = self.call("--run")
        self.assertEqual(code, 0, out)
        self.assertIn("Already done", out)
        self.assertIn("Every transcript in ", out)
        self.assertEqual((self.dump(), self.backups()), (before, backups))

    def test_it_names_the_transcripts_that_cannot_be_read_now(self):
        for args in ((), ("--run",)):
            with self.blocked(self.kept):
                code, out = self.call(*args)
            self.assertEqual(code, 0, out)
            self.assertIn("Cannot be read now: 1\n", out)
            self.assertIn(self.kept, out)
        # Its mark is reset too: the app reads it as soon as it can.
        self.assertIn((self.kept, 1, 0, 1, "claude"), self.dump()["files"])

    def test_a_later_run_names_the_transcripts_that_the_app_skipped(self):
        self.write(self.kept, "{}\n{}\n")
        self.call("--run")
        # Never read, and stopped in the middle.
        for upto in (0, 3):
            self.app_reads(self.kept, upto)
            before = self.dump()
            for args in ((), ("--run",)):
                code, out = self.call(*args)
                self.assertEqual(code, 0, out)
                self.assertIn("Already done", out)
                self.assertIn("Not read to the end: 1\n", out)
                self.assertIn(self.kept, out)
                self.assertIn("(more lines to read)" if upto else "(not read yet)", out)
            self.assertEqual(self.dump(), before, "the app finishes it, nothing to write")
        with self.blocked(self.kept):
            self.assertIn("Not read to the end: 1\n", self.call()[1])
        self.app_reads(self.kept, 6)
        self.assertNotIn("Not read", self.call()[1])

    def test_a_transcript_that_comes_back_is_read_again(self):
        self.call("--run")
        self.app_reads(self.kept, 3)
        self.write(self.gone, "{}\n")
        out = self.call()[1]
        self.assertIn("Not read to the end: 1\n", out)
        self.assertIn(self.gone, out)

    def test_nothing_is_done_when_every_transcript_is_gone(self):
        os.remove(self.kept)
        before = self.dump()
        self.assertIn("Nothing to do", self.call("--run")[1])
        self.assertEqual(self.dump(), before)

    def test_a_transcript_that_the_app_never_read_is_named(self):
        self.call("--run")
        self.app_reads(self.kept, 3)
        new = os.path.join(self.projects, "p", "new.jsonl")
        os.mkdir(os.path.dirname(new))
        self.write(new, "{}\n")
        out = self.call()[1]
        self.assertIn("Not read to the end: 1\n", out)
        self.assertIn(new, out)

    def test_only_the_marks_that_the_app_uses_count(self):
        """One file can have two spellings, and an old folder is not read."""
        old = os.path.join(self.other, "old.jsonl")
        self.write(old, "{}\n")
        twin = os.path.join(self.projects, ".", "kept.jsonl")
        for path in (old, twin):
            self.sql(f"INSERT INTO files VALUES ('{self.q(path)}', 1, 3, 1, 'claude')")
        self.call("--run")
        self.app_reads(self.kept, 3)
        self.assertNotIn("Not read", self.call()[1])

    def test_a_folder_that_cannot_be_listed_is_named(self):
        self.call("--run")
        self.app_reads(self.kept, 3)
        os.rename(self.projects, self.projects + "-away")
        out = self.call()[1]
        self.assertIn("Not read to the end: 1\n", out)
        self.assertIn(self.projects, out)

    def test_an_unfinished_last_line_is_not_a_skipped_transcript(self):
        self.write(self.kept, '{}\n{"half')
        self.call("--run")
        self.app_reads(self.kept, 3)
        self.assertNotIn("Not read", self.call()[1])

    def test_a_transcript_that_this_user_may_not_see_is_not_gone(self):
        with mock.patch.object(reread.os, "stat", side_effect=PermissionError):
            self.assertTrue(reread.on_disk(self.gone))
        self.assertFalse(reread.on_disk(self.gone))

    def test_a_long_list_is_cut_and_counted(self):
        for i in range(reread.LISTED + 5):
            path = os.path.join(self.projects, f"more{i}.jsonl")
            self.write(path, "{}\n")
            self.sql(f"INSERT INTO files VALUES ('{self.q(path)}', 1, 3, 1, 'claude')")
        self.call("--run")
        out = self.call()[1]
        self.assertIn(f"Not read to the end: {reread.LISTED + 6}\n", out)
        self.assertIn("and 6 more", out)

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
        with mock.patch.object(reread, "reset_marks", side_effect=OSError("stop")):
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

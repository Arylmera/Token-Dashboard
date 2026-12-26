//! A transcript that cannot be read is skipped and reported: the others are
//! read, and its scan mark stays, so a later scan reads it.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;
use token_dashboard_core::{init_db, scan_dir, scan_paths};

struct Fx {
    _tmp: TempDir,
    db: PathBuf,
    root: PathBuf,
}

impl Fx {
    /// Sessions a, b and c with `lines` answers each.
    fn new(lines: usize) -> Fx {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("t.db");
        let root = tmp.path().join("projects");
        fs::create_dir_all(root.join("p")).unwrap();
        init_db(&db).unwrap();
        let fx = Fx {
            _tmp: tmp,
            db,
            root,
        };
        for session in ["a", "b", "c"] {
            fs::write(fx.path(session), answers(session, 0..lines)).unwrap();
        }
        fx
    }

    fn path(&self, session: &str) -> PathBuf {
        self.root.join("p").join(format!("{session}.jsonl"))
    }

    fn messages(&self, session: &str) -> i64 {
        self.sql(&format!(
            "SELECT COUNT(*) FROM messages WHERE session_id = '{session}'"
        ))
        .unwrap()
    }

    fn mark(&self, session: &str) -> Option<i64> {
        self.sql(&format!(
            "SELECT bytes_read FROM files WHERE path LIKE '%{session}.jsonl'"
        ))
    }

    fn sql(&self, sql: &str) -> Option<i64> {
        let c = Connection::open(&self.db).unwrap();
        c.query_row(sql, [], |r| r.get(0)).ok()
    }
}

fn answers(session: &str, range: std::ops::Range<usize>) -> String {
    range
        .map(|i| {
            let id = format!("{session}{i}");
            let line = json!({
                "type": "assistant", "uuid": id, "sessionId": session,
                "timestamp": format!("2026-12-01T10:{:02}:{:02}.000Z", i / 60 % 60, i % 60),
                "message": {"id": id, "model": "claude-opus-5-6", "content": [],
                            "usage": {"input_tokens": 1, "output_tokens": 1}}
            });
            format!("{line}\n")
        })
        .collect()
}

/// Nobody can open the file until the guard is dropped. `None`: this user can
/// open every file (root).
#[cfg(windows)]
fn block(path: &Path) -> Option<impl Drop> {
    use std::os::windows::fs::OpenOptionsExt;
    struct Held(#[allow(dead_code)] File);
    impl Drop for Held {
        fn drop(&mut self) {}
    }
    let open = fs::OpenOptions::new().read(true).share_mode(0).open(path);
    Some(Held(open.unwrap()))
}

#[cfg(unix)]
fn block(path: &Path) -> Option<impl Drop> {
    use std::os::unix::fs::PermissionsExt;
    struct Closed(PathBuf);
    impl Drop for Closed {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    let closed = Closed(path.to_path_buf());
    File::open(path).is_err().then_some(closed)
}

#[test]
fn the_other_transcripts_are_read_and_a_later_scan_reads_the_skipped_one() {
    let fx = Fx::new(1);
    let Some(guard) = block(&fx.path("b")) else {
        return;
    };
    let stats = scan_dir(&fx.root, &fx.db).unwrap();
    assert_eq!((stats.messages, stats.files), (2, 2));
    assert_eq!(stats.unread.len(), 1);
    assert_eq!(stats.unread[0].path, fx.path("b"));
    assert!(!stats.unread[0].error.is_empty());
    assert_eq!(fx.mark("b"), None, "never seen: no mark");

    drop(guard);
    let stats = scan_dir(&fx.root, &fx.db).unwrap();
    assert_eq!((stats.messages, stats.files), (1, 1));
    assert!(stats.unread.is_empty());
    assert_eq!(fx.messages("b"), 1);
}

#[test]
fn a_skipped_transcript_keeps_the_mark_it_had() {
    let fx = Fx::new(1);
    scan_dir(&fx.root, &fx.db).unwrap();
    let mark = fx.mark("b");
    fs::write(fx.path("b"), answers("b", 0..2)).unwrap();
    let Some(guard) = block(&fx.path("b")) else {
        return;
    };
    assert_eq!(scan_dir(&fx.root, &fx.db).unwrap().unread.len(), 1);
    assert_eq!(fx.mark("b"), mark);

    drop(guard);
    assert_eq!(scan_dir(&fx.root, &fx.db).unwrap().messages, 1);
    assert_eq!(fx.messages("b"), 2);
}

/// The watcher's scan too, and it takes a folder that could not be listed.
#[test]
fn the_scan_of_given_paths_skips_and_reports_too() {
    let fx = Fx::new(1);
    let Some(guard) = block(&fx.path("a")) else {
        return;
    };
    let paths = [fx.path("a"), fx.path("b"), fx.path("gone")];
    let stats = scan_paths(&fx.root, &fx.db, &paths).unwrap();
    assert_eq!(stats.messages, 1);
    assert_eq!(stats.unread.len(), 1, "a missing file is not an error");
    assert_eq!(stats.unread[0].path, fx.path("a"));

    // The watcher can give the resolved form of a path that is retried.
    let resolved = fx.root.canonicalize().unwrap().join("p").join("a.jsonl");
    let stats = scan_paths(&fx.root, &fx.db, &[resolved, fx.path("a")]).unwrap();
    assert_eq!(stats.unread.len(), 1, "one file, reported once");

    drop(guard);
    let stats = scan_paths(&fx.root, &fx.db, &[fx.root.join("p")]).unwrap();
    assert_eq!((stats.messages, stats.unread.len()), (2, 0));
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::new(1);
    let closed = fx.root.join("closed");
    fs::create_dir(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let is_root = fs::read_dir(&closed).is_ok();
    let stats = scan_dir(&fx.root, &fx.db);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
    let stats = stats.unwrap();
    assert_eq!(stats.messages, 3);
    if !is_root {
        assert_eq!(stats.unread[0].path, closed);
    }
}

/// Its parent can be listed and not entered: both scans must say the same, or
/// the message comes and goes.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_entered_stays_reported() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::new(1);
    let parent = fx.root.join("p");
    fs::create_dir(parent.join("sub")).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o600)).unwrap();
    let is_root = fs::metadata(parent.join("sub")).is_ok();
    let walked = scan_dir(&fx.root, &fx.db);
    let paths: Vec<PathBuf> = walked
        .iter()
        .flat_map(|s| &s.unread)
        .map(|u| u.path.clone())
        .collect();
    let given = scan_paths(&fx.root, &fx.db, &paths);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    if !is_root {
        assert!(!paths.is_empty());
        assert_eq!(given.unwrap().unread.len(), paths.len());
    }
}

/// Another program can lock a part of a file: it opens, and a read fails. The
/// batches before that part are stored with their offset, nothing of the rest.
#[cfg(windows)]
#[test]
fn a_locked_part_stops_only_its_transcript() {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn LockFile(
            file: *mut std::ffi::c_void,
            offset_low: u32,
            offset_high: u32,
            length_low: u32,
            length_high: u32,
        ) -> i32;
    }
    // The first batch ends at line 2000; the lock starts after line 3000.
    for (locked_from, stored) in [(0, 0), (3_000, 2_000)] {
        let fx = Fx::new(4_500);
        let start = answers("b", 0..locked_from).len();
        let holder = File::open(fx.path("b")).unwrap();
        // SAFETY: a valid handle, and the call takes no pointer to memory.
        let ok = unsafe { LockFile(holder.as_raw_handle() as _, start as u32, 0, 1, 0) };
        assert_ne!(ok, 0);

        let stats = scan_dir(&fx.root, &fx.db).unwrap();
        assert_eq!(stats.messages, 9_000 + stored as u64);
        assert_eq!(stats.unread.len(), 1);
        assert_eq!(fx.messages("b"), stored as i64);
        let read = answers("b", 0..stored).len() as i64;
        assert_eq!(fx.mark("b"), (stored > 0).then_some(read));

        drop(holder);
        let stats = scan_dir(&fx.root, &fx.db).unwrap();
        assert_eq!(stats.messages, 4_500 - stored as u64);
        assert_eq!(fx.messages("b"), 4_500);
    }
}

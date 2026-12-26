//! Listing of transcripts: title, location, ids and order. One test, because
//! `list_all_sessions` finds its root through the home variables.

use praetorium_core::sessions::{list_all_sessions, list_sessions};
use std::path::Path;
use std::time::{Duration, SystemTime};

fn write(path: &Path, age_secs: u64, lines: &[&str]) {
    std::fs::write(path, lines.join("\n")).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(age_secs))
        .unwrap();
}

#[test]
fn lists_title_location_and_order() {
    let home = std::env::temp_dir().join(format!("praetorium-list-{}", std::process::id()));
    let slug = home.join(".claude").join("projects").join("C--work-app");
    std::fs::create_dir_all(slug.join("subagents")).unwrap();
    std::env::set_var("USERPROFILE", &home);
    std::env::set_var("HOME", &home);

    let long = "x".repeat(100);
    let prompt =
        |t: &str| format!(r#"{{"type":"user","message":{{"role":"user","content":"{t}"}}}}"#);
    // The title comes before the folder, then the folder before the title.
    write(
        &slug.join("late-cwd.jsonl"),
        30,
        &[
            "not json",
            &prompt(&long),
            r#"{"type":"x","cwd":"C:/late"}"#,
            &prompt("second"),
        ],
    );
    write(
        &slug.join("early-cwd.jsonl"),
        10,
        &[
            r#"{"type":"x","cwd":"C:/early"}"#,
            r#"{"type":"x","cwd":"C:/other"}"#,
            &prompt("hello"),
        ],
    );
    write(&slug.join("bare.jsonl"), 20, &[r#"{"type":"summary"}"#]);
    write(&slug.join("empty.jsonl"), 40, &[]);
    // A damaged line hides what follows it, not what came before.
    let mut damaged = format!("{}\n", prompt("still read")).into_bytes();
    damaged.extend(b"\xff\xfe\n{\"cwd\":\"C:/hidden\"}\n");
    std::fs::write(slug.join("damaged.jsonl"), damaged).unwrap();
    write(&slug.join("notes.txt"), 1, &[&prompt("ignored")]);
    write(
        &slug.join("subagents").join("sub.jsonl"),
        1,
        &[&prompt("ignored")],
    );

    let dir = slug.to_string_lossy().to_string();
    let rows =
        |list: Vec<praetorium_core::sessions::SessionMeta>| -> Vec<(String, String, String)> {
            assert!(list.iter().all(|s| s.project_dir == dir));
            list.into_iter()
                .map(|s| (s.id, s.title, s.location))
                .collect()
        };
    let want = |fallback: &str| -> Vec<(String, String, String)> {
        [
            ("damaged", "still read", fallback),
            ("early-cwd", "hello", "C:/early"),
            ("bare", "bare", fallback),
            ("late-cwd", &long[..80], "C:/late"),
            ("empty", "empty", fallback),
        ]
        .map(|(id, title, loc)| (id.to_string(), title.to_string(), loc.to_string()))
        .into()
    };
    assert_eq!(rows(list_sessions(&slug).unwrap()), want(&dir));
    assert_eq!(rows(list_all_sessions().unwrap()), want("C:\\work\\app"));
    std::fs::remove_dir_all(&home).unwrap();
}

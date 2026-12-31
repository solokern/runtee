//! `inspect` and `clean`.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::Home;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

const OLD_NAME: &str = "runtee-20200101T000000Z-0a1b2c3d";

fn age(path: &Path) {
    let old = SystemTime::now() - Duration::from_secs(30 * 3600);
    let file = fs::File::options().append(true).open(path).unwrap();
    file.set_modified(old).unwrap();
}

#[test]
fn inspect_repeats_the_recorded_run() {
    let home = Home::new();
    let script = "for i in 1 2 3 4 5 6 7 8; do echo \"a.c:$i:1: error: e$i\"; done; exit 7";
    let options = [
        "--label",
        "unit tests",
        "--max-lines",
        "5",
        "--preset",
        "generic",
    ];
    let first = home.script(&options, script);
    let log = home.only_log();
    let log = log.to_str().unwrap();
    let again = home.run(&["inspect", "--max-lines", "5", log]);
    assert_eq!((again.code, &again.out), (0, &first.out));
    let more = home.run(&["inspect", "--json", log]).json();
    assert_eq!(
        (&more["kind"], &more["exit_code"]),
        (&json!("inspect"), &json!(7))
    );
    assert_eq!(more["errors"].as_array().unwrap().len(), 8);
}

#[test]
fn inspect_judges_a_foreign_log_by_its_content() {
    let home = Home::new();
    let log = home.write("ci.log", "=== 2 passed in 0.10s ===\n");
    let json = home
        .run(&["inspect", "--json", log.to_str().unwrap()])
        .json();
    assert_eq!(
        (&json["ok"], &json["exit_code"]),
        (&json!(true), &json!(null))
    );
    let log = home.write("ci.log", "=== 1 failed, 2 passed in 0.10s ===\n");
    let ran = home.run(&["inspect", log.to_str().unwrap()]);
    assert_eq!(ran.code, 0);
    let want = "FAIL ci.log [pytest] (exit code unknown): 2 passed, 1 failed\n";
    assert!(ran.out.starts_with(want), "{}", ran.out);
}

#[test]
fn inspect_reads_names_that_start_with_a_dash() {
    let home = Home::new();
    home.write("work/-h", "a.c:3:9: error: bad\n");
    let ran = home.run(&["inspect", "--", "-h"]);
    assert!(ran.out.contains("a.c:3:9: bad"), "{}", ran.out);
    assert!(home.run(&["inspect", "-h"]).out.starts_with("runtee - "));
    assert!(home.run(&["inspect", "-V"]).out.starts_with("runtee 0."));
}

#[test]
fn inspect_refuses_secrets() {
    let home = Home::new();
    for name in [
        ".ENV",
        ".env.local",
        ".codex/auth.json",
        ".Npmrc",
        "server.PEM",
        ".ssh/x.log",
    ] {
        let path = home.write(name, "TOKEN=hunter2");
        let ran = home.run(&["inspect", path.to_str().unwrap()]);
        assert_eq!((ran.code, ran.out.as_str()), (3, ""), "{name}");
        assert!(ran.err.contains("looks like a secret"), "{}", ran.err);
    }
    // The folder has a harmless name, but leads to a secret one.
    symlink(home.0.join(".ssh"), home.0.join("logs")).unwrap();
    let path = home.0.join("logs/x.log");
    let ran = home.run(&["inspect", path.to_str().unwrap()]);
    assert_eq!((ran.code, ran.out.as_str()), (3, ""));
}

#[test]
fn inspect_opens_nothing_but_regular_files() {
    let home = Home::new();
    let target = home.write("target.log", "x\n");
    let link = home.0.join("link.log");
    symlink(&target, &link).unwrap();
    let pipe = home.0.join("pipe.log");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    // A link that leads nowhere is still a link, not a missing file.
    let dangling = home.0.join("dangling.log");
    symlink(home.0.join("nowhere"), &dangling).unwrap();
    for path in [&link, &pipe, &home.0, &dangling] {
        assert_eq!(
            home.run(&["inspect", path.to_str().unwrap()]).code,
            3,
            "{path:?}"
        );
    }
    assert_eq!(home.run(&["inspect", "missing.log"]).code, 125);
    let ran = home.run(&["inspect", "-"]);
    assert_eq!((ran.code, ran.out.as_str()), (2, ""));
    assert!(ran.err.contains("not stdin"), "{}", ran.err);
}

#[test]
fn a_run_and_a_look_at_its_log_agree_on_framework_errors() {
    let home = Home::new();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtee-core/tests/fixtures/coredata_recovered.log"
    );
    let ran = home.run(&["--", "cat", fixture]);
    let looked = home.run(&["inspect", fixture]);
    let note = "note: passed, but a framework logged an error (+1 more): CoreData: error: add";
    for out in [&ran.out, &looked.out] {
        assert!(out.starts_with("PASS "), "{out}");
        assert_eq!(out.lines().count(), 3, "{out}");
        assert!(out.lines().nth(1).unwrap().starts_with(note), "{out}");
    }
}

#[test]
fn clean_removes_only_old_logs_of_its_own() {
    let home = Home::new();
    for _ in 0..3 {
        home.script(&[], "echo hello");
    }
    let logs = home.logs();
    age(&logs[0]);
    let folder = home.log_dir();
    let notes = folder.join("notes.log");
    fs::write(&notes, "mine").unwrap();
    age(&notes);
    let target = home.write("target", "mine");
    age(&target);
    let link = folder.join(format!("{OLD_NAME}.log"));
    symlink(&target, &link).unwrap();
    let orphan = folder.join("runtee-20200101T000000Z-00000000.meta");
    fs::write(&orphan, "x").unwrap();
    age(&orphan);

    let ran = home.run(&["clean", "--older-than-hours", "48"]);
    assert_eq!(ran.out, "removed 0 logs (0 B), kept 3, in use 0\n");
    let json = home.run(&["clean", "--json"]).json();
    let want = json!({
        "schema_version": 1, "kind": "clean", "ok": true,
        "removed": 1, "freed_bytes": 6, "kept": 2, "in_use": 0
    });
    assert_eq!(json, want);
    assert!(!logs[0].exists() && !logs[0].with_extension("meta").exists());
    assert!(logs[1].exists() && logs[1].with_extension("meta").exists());
    assert!(notes.exists() && link.is_symlink() && target.exists() && !orphan.exists());
}

#[test]
fn clean_leaves_the_logs_of_running_commands() {
    let home = Home::new();
    let mut command = home.command();
    let ready = home.0.join("ready");
    let script = format!("echo > {}; exec sleep 60", ready.display());
    let mut child = command
        .args(["--", "/bin/sh", "-c", &script])
        .spawn()
        .unwrap();
    common::wait_for_lines(&ready, 1);
    let log = home.only_log();
    age(&log);
    let json = home.run(&["clean", "--json"]).json();
    assert_eq!((&json["removed"], &json["in_use"]), (&json!(0), &json!(1)));
    assert!(log.exists());
    Command::new("kill")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    child.wait().unwrap();
    age(&log);
    assert_eq!(home.run(&["clean", "--json"]).json()["removed"], json!(1));
}

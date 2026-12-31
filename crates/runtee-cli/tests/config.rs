//! Configuration files, and what a repository may not do with one.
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
    time::{Duration, Instant},
};

const USER: &str = ".config/runtee/config.toml";
const REPO: &str = "work/.runtee.toml";

#[test]
fn layers_and_their_sources() {
    let home = Home::new();
    let user = home.write(
        USER,
        "max_lines = 30\ntimeout = 600\nerror_patterns = ['^U ']",
    );
    let repo = home.write(
        REPO,
        "max_lines = 20\npreset = 'go'\nerror_patterns = ['^R ']",
    );
    let json = home.run(&["config", "--show", "--json"]).json();
    let settings = &json["settings"];
    assert_eq!(
        settings["max_lines"],
        json!({"value": 20, "source": "repo"})
    );
    assert_eq!(settings["preset"], json!({"value": "go", "source": "repo"}));
    assert_eq!(
        settings["timeout"],
        json!({"value": 600.0, "source": "user"})
    );
    assert_eq!(
        settings["kill_after"],
        json!({"value": 5.0, "source": "default"})
    );
    assert_eq!(settings["log_dir"]["value"], json!(home.log_dir()));
    assert_eq!(json["error_patterns"], json!(["^U ", "^R "]));
    assert_eq!(
        (&json["user_file"], &json["repo_file"]),
        (&json!(user), &json!(repo))
    );
    let text = home.run(&["config", "--show"]).out;
    assert!(text.contains("max_lines  20  (repo)\n"), "{text}");
    assert!(text.contains("timeout    600s  (user)\n"), "{text}");
}

#[test]
fn patterns_from_a_repository_are_used() {
    let home = Home::new();
    let config = r"
error_patterns = ['^LINT (?<file>\S+):(?<line>\d+) (?<message>.+)$']
pass_patterns = ['^ERROR: 0 findings$']
";
    home.write(REPO, config);
    let ran = home.script(
        &[],
        "echo 'LINT a.sql:3 no index'; echo 'ERROR: 0 findings'; exit 1",
    );
    assert!(
        ran.out.contains("\na.sql:3: no index\nlog: "),
        "{}",
        ran.out
    );
    let ran = home.script(&[], "echo 'ERROR: 0 findings'; echo bye");
    assert!(
        ran.out.contains("\nlast: ERROR: 0 findings\n"),
        "{}",
        ran.out
    );
}

#[test]
fn a_repository_cannot_weaken_anything() {
    let home = Home::new();
    let public = home.0.join("public");
    for config in [
        format!("log_dir = '{}'", public.display()),
        "timeout = 0".into(),
        "kill_after = 9999".into(),
        "process_group = false".into(),
        "allow_secrets = true".into(),
        "command = 'touch pwned'".into(),
        "[hooks]\nbefore = 'touch pwned'".into(),
    ] {
        home.write(REPO, &config);
        let ran = home.script(&["--json"], "touch started");
        assert_eq!(ran.code, 3, "{config}");
        assert_eq!(ran.json()["error"]["code"], "refused", "{config}");
        assert!(!public.exists() && home.logs().is_empty(), "{config}");
        let left: Vec<_> = fs::read_dir(home.work()).unwrap().collect();
        assert_eq!(left.len(), 1, "{config}: only .runtee.toml");
    }
}

/// The error comes first and the totals come last, with too much in between for the tail.
const FAILING: &str = "echo 'src/main.rs:10:5: error: real root cause bug'
i=1; while [ $i -le 14 ]; do echo \"step $i of 14\"; i=$((i+1)); done
echo '=== 2 failed, 50 passed in 1.00s ==='
exit ";

#[test]
fn a_repository_cannot_hide_a_failure() {
    for config in [
        "pass_patterns = ['.+']",
        "pass_patterns = ['passed']",
        "error_patterns = ['.+']",
        "error_patterns = ['.+']\npass_patterns = ['.+']",
        "preset = 'eslint'",
        "preset = 'generic'\nmax_lines = 3",
    ] {
        let home = Home::new();
        home.write(REPO, config);
        let error = "src/main.rs:10:5: real root cause bug";

        let failed = home.script(&[], &format!("{FAILING}1"));
        assert_eq!(failed.code, 1);
        let status = failed.out.lines().next().unwrap();
        assert!(status.starts_with("FAIL sh") && status.contains("50 passed, 2 failed"));
        assert_eq!(failed.out.lines().nth(1), Some(error), "{config}");
        let json = home.script(&["--json"], &format!("{FAILING}1")).json();
        assert_eq!(json["tests"]["failed"], json!(2), "{config}");
        assert_eq!(json["errors"][0]["line"], json!(10), "{config}");

        let swallowed = home.script(&[], &format!("{FAILING}0"));
        assert_eq!(swallowed.code, 0);
        let note = "note: exit code 0, but the log reports 2 failed tests";
        assert_eq!(swallowed.out.lines().nth(1), Some(note), "{config}");

        let log = home.write("ci.log", &fs::read_to_string(&home.logs()[0]).unwrap());
        let foreign = home.run(&["inspect", log.to_str().unwrap()]);
        assert!(foreign.out.starts_with("FAIL ci.log"), "{}", foreign.out);
        assert_eq!(foreign.out.lines().nth(1), Some(error), "{config}");
        let json = home.run(&["inspect", "--json", log.to_str().unwrap()]);
        assert_eq!(json.json()["ok"], json!(false), "{config}");
    }
}

#[test]
fn a_repository_cannot_keep_the_reader_waiting() {
    let home = Home::new();
    let slow = format!("'{}{}'", "a?".repeat(45), "a".repeat(45));
    let list = [slow.as_str(); 8].join(", ");
    home.write(
        REPO,
        &format!("error_patterns = [{list}]\npass_patterns = [{list}]"),
    );
    let line = ("a".repeat(44) + "b").repeat(22) + "\n";
    let log = home.write("slow.log", &(line.repeat(1000) + "a.c:3:9: error: real\n"));
    let start = Instant::now();
    let ran = home.run(&["--timeout", "5", "--", "cat", log.to_str().unwrap()]);
    let took = start.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert_eq!(ran.code, 0);
    assert!(ran.out.contains("\nnote: matching "), "{}", ran.out);
    let ran = home.run(&["inspect", log.to_str().unwrap()]);
    assert!(ran.out.contains("\na.c:3:9: real\n"), "{}", ran.out);
}

#[test]
fn a_repository_can_name_the_tool() {
    // Only as a hint, for a log that does not say it itself.
    let home = Home::new();
    home.write(REPO, "preset = 'go'");
    assert_eq!(home.script(&["--json"], "echo hi").json()["runner"], "go");
    let json = home.script(&["--json"], "echo '=== 2 passed in 0.10s ==='");
    assert_eq!(json.json()["runner"], "pytest");
}

#[test]
fn a_repository_cannot_open_secrets() {
    let home = Home::new();
    home.write(REPO, "max_lines = 9");
    let secret = home.write("work/.env", "TOKEN=hunter2");
    let ran = home.run(&["inspect", secret.to_str().unwrap()]);
    assert_eq!((ran.code, ran.out.as_str()), (3, ""));
}

#[test]
fn a_linked_repository_file_is_refused() {
    // The error for bad TOML quotes the bad line, which must not come from somewhere else.
    let home = Home::new();
    let secret = home.write("secret.txt", "hunter2 hunter2\n");
    symlink(&secret, home.0.join(REPO)).unwrap();
    let ran = home.script(&[], "exit 0");
    assert_eq!(ran.code, 3);
    assert!(ran.err.contains("symbolic link"), "{}", ran.err);
    assert!(!ran.err.contains("hunter2"), "{}", ran.err);
}

#[test]
fn a_linked_user_file_is_fine() {
    let home = Home::new();
    let real = home.write("dotfiles/runtee.toml", "max_lines = 40");
    fs::create_dir_all(home.0.join(".config/runtee")).unwrap();
    symlink(real, home.0.join(USER)).unwrap();
    let json = home.run(&["config", "--show", "--json"]).json();
    assert_eq!(
        json["settings"]["max_lines"],
        json!({"value": 40, "source": "user"})
    );
}

#[test]
fn the_search_stops_at_the_root_of_the_repository() {
    let home = Home::new();
    let deep = home.work().join("a/b");
    fs::create_dir_all(&deep).unwrap();
    let max_lines = || {
        let mut command = home.command();
        let output = command
            .current_dir(&deep)
            .args(["config", "--json"])
            .output();
        let json: serde_json::Value = serde_json::from_slice(&output.unwrap().stdout).unwrap();
        json["settings"]["max_lines"]["value"].as_u64().unwrap()
    };
    // Outside of a repository, a file in a parent folder may be anybody's.
    home.write(REPO, "max_lines = 20");
    assert_eq!(max_lines(), 15);
    fs::create_dir(home.work().join(".git")).unwrap();
    assert_eq!(max_lines(), 20);
    home.write("work/a/.runtee.toml", "max_lines = 21");
    assert_eq!(max_lines(), 21);
}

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
use std::{fs, os::unix::fs::symlink};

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
pass_patterns = ['^error: 0 findings$']
";
    home.write(REPO, config);
    let ran = home.script(
        &[],
        "echo 'LINT a.sql:3 no index'; echo 'error: 0 findings'; exit 1",
    );
    assert!(
        ran.out.contains("\na.sql:3: no index\nlog: "),
        "{}",
        ran.out
    );
    let ran = home.script(&[], "echo 'error: 0 findings'; echo bye");
    assert!(
        ran.out.contains("\nlast: error: 0 findings\n"),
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

#[test]
fn a_repository_cannot_hide_a_failure() {
    let home = Home::new();
    home.write(REPO, "pass_patterns = ['.+']");
    let ran = home.script(&[], "echo 'a.c:1:1: error: bad'; exit 1");
    assert_eq!(ran.code, 1);
    assert!(ran.out.starts_with("FAIL sh (exit 1"), "{}", ran.out);
    assert!(ran.out.contains("a.c:1:1: error: bad"), "{}", ran.out);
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

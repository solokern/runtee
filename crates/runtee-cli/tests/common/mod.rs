//! A home folder of its own for every test, and ways to run the binary in it.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "not every test file uses everything"
)]

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

pub struct Home(pub PathBuf);

pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Ran {
    pub fn new(output: Output) -> Self {
        Self {
            code: output.status.code().unwrap(),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
        }
    }

    pub fn json(&self) -> Value {
        assert_eq!(self.out.lines().count(), 1, "{}", self.out);
        serde_json::from_str(&self.out).unwrap()
    }
}

impl Home {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("runtee-test-{}-{id}", std::process::id());
        let folder = std::env::temp_dir().canonicalize().unwrap().join(name);
        fs::create_dir_all(folder.join("work")).unwrap();
        Self(folder)
    }

    /// The current folder of every command.
    pub fn work(&self) -> PathBuf {
        self.0.join("work")
    }

    pub fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_runtee"));
        command
            .env("HOME", &self.0)
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .current_dir(self.work());
        command
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        Ran::new(self.command().args(args).output().unwrap())
    }

    pub fn script(&self, options: &[&str], script: &str) -> Ran {
        let command = ["--", "/bin/sh", "-c", script];
        self.run(&[options, &command].concat())
    }

    pub fn log_dir(&self) -> PathBuf {
        let caches = if cfg!(target_os = "macos") {
            "Library/Caches"
        } else {
            ".cache"
        };
        self.0.join(caches).join("runtee")
    }

    /// All logs, the oldest first.
    pub fn logs(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.log_dir()) else {
            return Vec::new();
        };
        let paths = entries.map(|e| e.unwrap().path());
        let mut logs: Vec<_> = paths
            .filter(|p| p.extension().is_some_and(|e| e == "log"))
            .collect();
        logs.sort_by_key(|p| fs::symlink_metadata(p).unwrap().modified().unwrap());
        logs
    }

    pub fn only_log(&self) -> PathBuf {
        let logs = self.logs();
        assert_eq!(logs.len(), 1);
        logs[0].clone()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A zombie is dead. Nobody may have collected it yet.
pub fn is_alive(pid: &str) -> bool {
    if cfg!(target_os = "linux") {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        return stat
            .rsplit_once(") ")
            .is_some_and(|(_, state)| !state.starts_with('Z'));
    }
    let ps = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
    let state = ps.unwrap().stdout;
    !state.is_empty() && !state.starts_with(b"Z")
}

/// Waits for `count` lines in a file that a script writes.
pub fn wait_for_lines(path: &Path, count: usize) -> Vec<String> {
    let start = Instant::now();
    loop {
        let text = fs::read_to_string(path).unwrap_or_default();
        if text.ends_with('\n') && text.lines().count() >= count {
            return text.lines().map(String::from).collect();
        }
        assert!(start.elapsed() < Duration::from_secs(20), "nothing came");
        thread::sleep(Duration::from_millis(10));
    }
}

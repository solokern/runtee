//! Patterns from configuration files, which may come from a repository with something to hide.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

use runtee_core::{Options, Outcome, Patterns, Rank, Report, Runner, Summary, summarize};
use std::{
    fmt::Write,
    time::{Duration, Instant},
};

fn read(log: &str, error: &[&str], pass: &[&str]) -> Summary {
    let options = Options {
        patterns: Patterns::new(error, pass).unwrap(),
        ..Options::default()
    };
    summarize(log.as_bytes(), &options).unwrap()
}

fn report(summary: &Summary, exit_code: Option<i32>) -> Report {
    let outcome = exit_code.map(|exit_code| Outcome {
        exit_code,
        signal: None,
        timed_out: false,
        duration: Duration::ZERO,
    });
    Report {
        outcome,
        summary: summary.clone(),
    }
}

/// A compiler error first, the totals last, and enough in between to push the error out of the
/// tail.
fn failing_log() -> String {
    let mut log = String::from("src/main.rs:10:5: error: real root cause bug\n");
    for i in 1..=14 {
        writeln!(log, "step {i} of 14").unwrap();
    }
    log.push_str("=== 2 failed, 50 passed in 1.00s ===\n");
    assert_eq!(log.lines().count(), 16);
    log
}

/// None of these may change a verdict, whatever they match.
const HOSTILE: [(&[&str], &[&str]); 6] = [
    (&[], &[".+"]),
    (&[], &["passed"]),
    (&[], &["error", "failed"]),
    (&[".+"], &[]),
    (&[".+"], &[".+"]),
    (&["(?<file>.+)", "(?<message>.)"], &["."]),
];

#[test]
fn patterns_never_change_what_the_parsers_find() {
    let log = failing_log();
    let plain = read(&log, &[], &[]);
    let tests = plain.tests.unwrap();
    assert_eq!((tests.passed, tests.failed), (Some(50), 2));
    for (error, pass) in HOSTILE {
        let summary = read(&log, error, pass);
        assert_eq!(summary.tests, plain.tests, "{error:?} {pass:?}");
        assert_eq!(summary.runner, Runner::Pytest);
        assert_eq!(summary.evidence, Some(Rank::Cause));
        let first = &summary.errors[0];
        assert_eq!(first.message, "real root cause bug");
        assert_eq!(first.location.as_ref().unwrap().line, Some(10));
        for exit_code in [None, Some(0), Some(1)] {
            let (with, without) = (report(&summary, exit_code), report(&plain, exit_code));
            assert_eq!(with.ok(), without.ok(), "{error:?} {pass:?} {exit_code:?}");
        }
        assert!(!report(&summary, None).ok());
        let notes = report(&summary, Some(0)).notes();
        assert!(notes[0].contains("reports 2 failed tests"), "{notes:?}");
    }
}

#[test]
fn patterns_can_neither_hide_nor_invent_a_failure() {
    // Only `loose` rules find anything in the first two logs, and nothing does in the last.
    for log in [
        "ERROR: something broke\nbye\n",
        "make: *** [all] Error 1\n",
        "CoreData: error: no store\n",
        "all good\n",
        "all good\n=== 3 passed in 0.10s ===\n",
    ] {
        let want = report(&read(log, &[], &[]), None).ok();
        for (error, pass) in HOSTILE {
            let got = report(&read(log, error, pass), None).ok();
            assert_eq!(got, want, "{log} {error:?} {pass:?}");
        }
    }
}

#[test]
fn a_greedy_pattern_cannot_crowd_out_real_errors() {
    let mut log = String::new();
    for i in 0..300 {
        writeln!(log, "preamble {i}").unwrap();
    }
    for i in 0..60 {
        writeln!(log, "a.c:{i}:1: error: real {i}").unwrap();
    }
    log.push_str("test cart::adds ... FAILED\n");
    let summary = read(&log, &[".+"], &[]);
    let ranks: Vec<_> = summary.errors.iter().map(|e| e.rank).collect();
    assert_eq!(ranks.len(), 100);
    assert!(ranks[..60].iter().all(|r| *r == Rank::Cause));
    assert_eq!(ranks[60], Rank::Named);
    assert!(ranks[61..].iter().all(|r| *r == Rank::Custom));
}

#[test]
fn an_error_pattern_adds_what_no_parser_knows() {
    let lint = [r"^LINT (?<file>\S+):(?<line>\d+) (?<message>.+)$"];
    let log = "LINT a.sql:3 no index\nERROR: 0 findings\nERROR: other\n";
    let summary = read(log, &lint, &[r"^ERROR: 0 findings$"]);
    let found: Vec<_> = summary.errors.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(found, ["no index", "ERROR: other"]);
    assert_eq!(summary.errors[0].rank, Rank::Custom);
    assert_eq!(summary.pass_line.as_deref(), Some("ERROR: 0 findings"));
    assert_eq!(summary.excused, 1);
}

#[test]
fn an_error_pattern_also_sees_the_output_of_tests() {
    for log in [
        "running 1 test\n---- cart::adds stdout ----\nLINT x\n",
        "=== RUN   TestCart\nLINT x\n--- PASS: TestCart (0.00s)\n",
        "=== FAILURES ===\n___ test_a ___\nLINT x\nE   assert 1 == 2\n",
        "stdout | cart.test.js > adds\nLINT x\n\n",
        "  ● Console\n\n    LINT x\n",
    ] {
        let summary = read(log, &["^LINT "], &[]);
        assert!(
            summary.errors.iter().any(|e| e.message == "LINT x"),
            "{log}"
        );
    }
}

/// Backtracks forever in many engines, and still keeps this one busy with 135 states at once.
fn slow() -> String {
    "a?".repeat(45) + &"a".repeat(45)
}

#[test]
fn slow_patterns_are_given_up() {
    let slow = slow();
    let patterns = [slow.as_str(); 32];
    let line = ("a".repeat(44) + "b").repeat(22);
    for (lines, count) in [(1_000, 16), (1_000, 32), (20_000, 32)] {
        let log = format!("{line}\n").repeat(lines) + &failing_log();
        let start = Instant::now();
        let summary = read(&log, &patterns[..count], &patterns[..count]);
        let took = start.elapsed();
        if lines == 1_000 {
            assert!(took < Duration::from_secs(1), "{count}: {took:?}");
        }
        assert!(summary.patterns_gave_up);
        // Everything that does not depend on patterns is still there.
        assert_eq!(summary.tests.unwrap().failed, 2);
        assert_eq!(summary.errors[0].message, "real root cause bug");
        let notes = report(&summary, Some(1)).notes();
        assert!(notes[0].contains("took too long"), "{notes:?}");
    }
}

#[test]
fn ordinary_patterns_are_not_given_up() {
    let log = "a line of ordinary length, as builds print them\n".repeat(5_000) + "LINT 3\n";
    let summary = read(&log, &["^LINT "], &["^0 findings$"]);
    assert!(!summary.patterns_gave_up);
    assert_eq!(summary.errors.len(), 1);
}

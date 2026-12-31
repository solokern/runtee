//! Rules that need more than one parser, or none. Real logs are in `tests/formats.rs`.

#![forbid(unsafe_code)]

use super::*;

fn scan(log: &str) -> Summary {
    summarize(log.as_bytes(), &Options::default()).unwrap()
}

fn messages(log: &str) -> Vec<String> {
    scan(log).errors.into_iter().map(|e| e.message).collect()
}

#[test]
fn excerpts_are_not_errors() {
    for text in [
        "| ^^^ x",
        "12 | let",
        "> 3 |  test(",
        "`- error: x",
        "3| a",
        "4 │ x",
    ] {
        assert!(is_excerpt(text), "{text}");
    }
    for text in ["error: a | b", "12 passed", "> run", "a.rs:3: x | y"] {
        assert!(!is_excerpt(text), "{text}");
    }
}

#[test]
fn telling_words_in_any_case() {
    assert_eq!(trouble("xx ERROR"), (true, false));
    assert_eq!(trouble("Warning: a"), (false, true));
    assert_eq!(trouble("éWARN: no such file"), (true, true));
    assert_eq!(trouble("test cart::adds ... ok"), (false, false));
}

#[test]
fn timestamps_of_ci_systems_are_ignored() {
    let stamp = "2026-12-31T08:44:52.0620000Z ";
    let log = format!(
        "{stamp}a.ts(1,7): error TS2322: bad\n{stamp}##[error]Process completed with exit code 2.\n"
    );
    let summary = scan(&log);
    assert_eq!(summary.runner, Runner::Tsc);
    assert_eq!(summary.errors[0].message, "TS2322: bad");
    assert_eq!(without_timestamp("fooZ bar"), "fooZ bar");
    assert_eq!(
        without_timestamp("2026-12-31T08:44Z x"),
        "2026-12-31T08:44Z x"
    );
}

#[test]
fn what_a_program_logs_is_not_a_verdict() {
    let log = "2026-12-31 02:46:30.679 app[1:2] CoreData: error: x\n0 errors\nerrors.rs\n";
    assert_eq!(messages(log), [] as [String; 0]);
}

#[test]
fn echoes_only_count_when_there_is_nothing_else() {
    let echo = "make: *** [all] Error 1\n";
    assert_eq!(messages(echo), ["make: *** [all] Error 1"]);
    let log = format!("main.c:2:7: error: no 'y'\n{echo}");
    assert_eq!(messages(&log), ["no 'y'"]);
}

#[test]
fn several_tools_in_one_log() {
    let log = "\
src/a.ts(1,7): error TS2322: bad type
Tests:       1 failed, 2 passed, 3 total
=== 1 failed, 4 passed in 0.10s ===
";
    let summary = scan(log);
    let tests = summary.tests.unwrap();
    assert_eq!((tests.passed, tests.failed), (Some(6), 2));
    assert_eq!(summary.runner, Runner::Jest);
    assert_eq!(summary.errors.len(), 1);
}

#[test]
fn a_preset_limits_the_formats() {
    let log = "test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored\n";
    let only = |runner| {
        let options = Options {
            preset: Preset::Only(runner),
            ..Options::default()
        };
        summarize(log.as_bytes(), &options).unwrap()
    };
    assert!(only(Runner::Cargo).tests.is_some());
    let go = only(Runner::Go);
    assert_eq!((go.tests, go.runner), (None, Runner::Go));
}

#[test]
fn a_run_that_was_cut_off_still_has_totals() {
    for (log, passed, failed) in [
        ("running 3 tests\ntest a ... ok\ntest b ... FAILED\n", 1, 1),
        (
            "test_a.py::test_x PASSED [ 5%]\ntest_a.py::test_y FAILED [ 9%]\n",
            1,
            1,
        ),
        ("Test Case '-[A.B testX]' passed (0.1 seconds).\n", 1, 0),
        (
            "=== RUN   TestA\n--- PASS: TestA (0.00s)\n=== RUN   TestB\n",
            1,
            0,
        ),
    ] {
        let tests = scan(log).tests.unwrap();
        assert_eq!(
            (tests.passed, tests.failed),
            (Some(passed), failed),
            "{log}"
        );
    }
}

#[test]
fn a_crashed_test_binary_names_the_signal() {
    let log = "\
running 2 tests
error: test failed, to rerun pass `--lib`

Caused by:
  process didn't exit successfully: `/work/deps/shop-1` (signal: 6, SIGABRT: process abort signal)
";
    let want = "the test process was ended by signal 6, SIGABRT: process abort signal";
    assert_eq!(messages(log), [want]);
}

#[test]
fn nextest() {
    let log = "\
        FAIL [   0.005s] (2/3) shop cart::adds
thread 'cart::adds' (12) panicked at src/lib.rs:7:9:
assertion failed: ok

     Summary [   0.010s] 3 tests run: 2 passed, 1 failed, 1 skipped
        FAIL [   0.005s] (2/3) shop cart::adds
";
    let summary = scan(log);
    let tests = summary.tests.unwrap();
    assert_eq!((tests.passed, tests.failed, tests.skipped), (Some(2), 1, 1));
    assert_eq!(summary.errors.len(), 1, "{:?}", summary.errors);
    assert_eq!(summary.errors[0].message, "assertion failed: ok");
}

#[test]
fn testify() {
    let log = "\
--- FAIL: TestCart (0.00s)
    cart_test.go:12: 
        \tError Trace:\t/work/cart_test.go:12
        \tError:      \tNot equal: 
        \t            \texpected: 1
        \t            \tactual  : 2
        \tTest:       \tTestCart
FAIL
";
    let summary = scan(log);
    let error = &summary.errors[0];
    assert_eq!(error.message, "Not equal:");
    assert_eq!(error.detail, ["expected: 1", "actual : 2"]);
    assert_eq!(
        error.location.as_ref().unwrap().to_string(),
        "cart_test.go:12"
    );
}

#[test]
fn patterns_come_first() {
    let error = [r"^LINT (?<file>\S+):(?<line>\d+) (?<message>.+)$"];
    let options = Options {
        patterns: Patterns::new(&error, &[r"^error: 0 findings$"]).unwrap(),
        ..Options::default()
    };
    let log = "LINT a.sql:3 no index\nerror: 0 findings\n";
    let summary = summarize(log.as_bytes(), &options).unwrap();
    assert_eq!(summary.errors.len(), 1);
    assert_eq!(summary.errors[0].message, "no index");
    assert_eq!(summary.pass_line.as_deref(), Some("error: 0 findings"));
}

#[test]
fn the_tail_keeps_the_last_lines_that_say_something() {
    let lines: Vec<_> = (0..30).map(|i| format!("line {i}\n\n")).collect();
    let log = lines.concat();
    let summary = scan(&log);
    assert_eq!(summary.lines, 60);
    assert_eq!(summary.tail.len(), TAIL_LINES);
    assert_eq!(summary.tail[TAIL_LINES - 1], "line 29");
}

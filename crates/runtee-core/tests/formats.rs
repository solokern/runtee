//! Summaries of real logs, captured from each tool. Only the paths were changed.
#![allow(clippy::unwrap_used, clippy::panic, reason = "tests")]

use runtee_core::{Options, Report, Runner, Summary, summarize};
use std::{fs, path::Path};

fn read(name: &str) -> Summary {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let log = fs::File::open(folder.join(format!("{name}.log"))).unwrap();
    summarize(log, &Options::default()).unwrap()
}

/// Compares the runner, `passed/failed/skipped/warnings`, and every error as
/// `place | test | message | detail; detail`.
fn check(name: &str, runner: Runner, counts: &str, errors: &[&str]) {
    let summary = read(name);
    let mut totals = String::from("-");
    if let Some(tests) = summary.tests {
        let passed = tests.passed.map_or("?".to_owned(), |n| n.to_string());
        totals = format!("{passed}/{}/{}", tests.failed, tests.skipped);
    }
    let got: Vec<_> = summary
        .errors
        .iter()
        .map(|e| {
            let place = e
                .location
                .as_ref()
                .map_or(String::new(), ToString::to_string);
            let test = e.test.as_deref().unwrap_or_default();
            format!("{place} | {test} | {} | {}", e.message, e.detail.join("; "))
        })
        .collect();
    assert_eq!(got, errors, "{name}");
    assert_eq!(summary.runner, runner, "{name}");
    assert_eq!(format!("{totals}/{}", summary.warnings), counts, "{name}");
    let report = Report {
        outcome: None,
        summary,
    };
    let logged = |e: &&str| e.contains(" | CoreData: error: ");
    let survived = totals.contains("/0/") && errors.iter().all(logged);
    assert_eq!(report.ok(), survived || errors.is_empty(), "{name}");
}

#[test]
fn cargo_build() {
    check(
        "cargo_build_fail",
        Runner::Cargo,
        "-/0",
        &[
            "src/lib.rs:2:22 |  | E0308: mismatched types | expected `i32`, found `&str`",
            "src/lib.rs:3:33 |  | E0425: cannot find function `missing` in this scope | not found in this scope",
            "src/lib.rs:5:46 |  | E0382: borrow of moved value: `v` | value borrowed here after move",
        ],
    );
}

#[test]
fn cargo_test() {
    check("cargo_test_pass", Runner::Cargo, "7/0/1/1", &[]);
    check(
        "cargo_test_fail",
        Runner::Cargo,
        "2/5/1/1",
        &[
            "src/lib.rs:24:8 | tests::should_overflow | test did not panic as expected | ",
            " | tests::returns_err | ParseIntError { kind: InvalidDigit } | ",
            "src/lib.rs:19:18 | tests::plain | assertion failed: add(1, 1) == 3 | ",
            "src/lib.rs:17:54 | tests::balances | assertion `left == right` failed: ledger is off | left: 4; right: 5",
            "src/lib.rs:3 | src/lib.rs - add (line 3) | assertion `left == right` failed | left: 2; right: 3",
        ],
    );
}

#[test]
fn go() {
    check("go_pass", Runner::Go, "1/0/0/0", &[]);
    check(
        "go_fail",
        Runner::Go,
        "?/3/0/0",
        &[
            "cart_test.go:14 | TestTotals/two_items | got 2 want 3 | ",
            "cart_test.go:18 | TestBad | first | second line",
            "cart_test.go:18 | TestBad | another | ",
        ],
    );
    check(
        "go_verbose_fail",
        Runner::Go,
        "2/3/1/0",
        &[
            "cart_test.go:14 | TestTotals/two_items | got 2 want 3 | ",
            "cart_test.go:18 | TestBad | first | second line",
            "cart_test.go:18 | TestBad | another | ",
        ],
    );
    check(
        "go_build_fail",
        Runner::Go,
        "-/0",
        &[
            "a.go:3:23 |  | undefined: missing | ",
            "a.go:4:26 |  | cannot use 3 (untyped int constant) as string value in return statement | ",
        ],
    );
    check(
        "go_panic",
        Runner::Go,
        "?/1/0/0",
        &[
            "/work/gopanic/a_test.go:5 | TestPick | runtime error: index out of range [5] with length 3 | ",
        ],
    );
}

#[test]
fn pytest() {
    check("pytest_pass", Runner::Pytest, "2/0/0/0", &[]);
    let size = "TestCart.test_size[2]";
    let shape = "assert {'size': 2, 'tag': 'a'} == {'size': 1, 'tag': 'a'}";
    let [short, line] = [
        format!(
            "test_cart.py:34 | {size} | AssertionError: {shape} | {{'size': 2}} != {{'size': 1}}"
        ),
        format!("/work/py/test_cart.py:34 | {size} | AssertionError: {shape} | "),
    ];
    for style in ["pytest_fail", "pytest_short"] {
        let want = [
            "test_cart.py:15 | test_db | RuntimeError: cannot connect | ",
            "test_cart.py:24 | test_total | assert 2 == 3 | + where 2 = total([1, 1])",
            "test_cart.py:10 | test_nested | AssertionError: totals differ | assert 3 == 4; + where 3 = total([1, 2])",
            &short,
        ];
        check(style, Runner::Pytest, "2/4/1/1", &want);
    }
    // This style leaves out the name, and for a broken fixture even the place.
    let want = [
        " | test_db | RuntimeError: cannot connect | ",
        "/work/py/test_cart.py:24 | test_total | assert 2 == 3 | ",
        "/work/py/test_cart.py:10 | test_nested | AssertionError: totals differ | ",
        &line,
    ];
    check("pytest_line", Runner::Pytest, "2/4/1/1", &want);
    let want = [
        "/work/py/test_cart.py:15 | test_db | RuntimeError: cannot connect | ",
        "/work/py/test_cart.py:24 | test_total | AssertionError: assert 2 == 3 | ",
        "/work/py/test_cart.py:10 | test_nested | AssertionError: totals differ | ",
        &line,
    ];
    check("pytest_native", Runner::Pytest, "2/4/1/1", &want);
    // Without tracebacks, the summary at the end is all there is.
    let want = [
        "test_cart.py | test_total | assert 2 == 3 | ",
        "test_cart.py | test_nested | AssertionError: totals differ | ",
        "test_cart.py | TestCart.test_size[2] | AssertionError: assert {'size':... | ",
        "test_cart.py | test_db | RuntimeError: cannot connect | ",
    ];
    check("pytest_verbose_notb", Runner::Pytest, "2/4/1/1", &want);
    check(
        "pytest_collect",
        Runner::Pytest,
        "0/1/0/0",
        &[
            "test_import.py:1 | test_import.py | ModuleNotFoundError: No module named 'missing_module' | ",
        ],
    );
}

#[test]
fn jest() {
    check("jest_pass", Runner::Jest, "2/0/0/0", &[]);
    check(
        "jest_fail",
        Runner::Jest,
        "3/3/1/0",
        &[
            "suite.test.js:1:11 |  | Cannot find module './missing' from 'suite.test.js' | ",
            "cart.test.js:6:27 | cart › applies discount | expect(received).toBe(expected) | Expected: 9; Received: 10",
            "cart.test.js:8:61 | cart › matches shape | expect(received).toEqual(expected) | - 3,; + 2,",
            "cart.js:1:38 | cart › throws | TypeError: Cannot read properties of null (reading 'reduce') | ",
        ],
    );
}

#[test]
fn vitest() {
    check("vitest_pass", Runner::Vitest, "1/0/0/0", &[]);
    check(
        "vitest_fail",
        Runner::Vitest,
        "2/3/1/0",
        &[
            "suite.test.js:1:1 |  | Error: Cannot find module './missing.js' imported from /work/vt/suite.test.js | ",
            "cart.test.js:5:80 | cart > applies discount | AssertionError: expected 10 to be 9 | - 9; + 10",
            "cart.test.js:6:61 | cart > matches shape | AssertionError: expected { a: 1, b: [ 1, 2 ] } to deeply equal { a: 1, b: [ 1, 3 ] } | - 3,; + 2,",
            "cart.js:1:45 | cart > throws | TypeError: Cannot read properties of null (reading 'reduce') | ",
        ],
    );
}

#[test]
fn typescript() {
    let want = [
        "t.ts:1:7 |  | TS2322: Type 'string' is not assignable to type 'number'. | ",
        "t.ts:2:7 |  | TS2322: Type 'number' is not assignable to type 'string'. | ",
        "t.ts:4:35 |  | TS2322: Type 'string' is not assignable to type 'number'. | ",
        "t.ts:6:3 |  | TS2345: Argument of type '(n: string) => string' is not assignable to parameter of type '(n: number) => string'. | Types of parameters 'n' and 'n' are incompatible.; Type 'number' is not assignable to type 'string'.",
        "t.ts:7:1 |  | TS2304: Cannot find name 'foo'. | ",
    ];
    check("tsc_fail", Runner::Tsc, "-/0", &want);
    check("tsc_pretty", Runner::Tsc, "-/0", &want);
}

#[test]
fn eslint() {
    check(
        "eslint_fail",
        Runner::Eslint,
        "-/1",
        &[
            "/work/js/lint.js:2:1 |  | 'foo' is not defined (no-undef) | ",
            "/work/js/lint.js:3:5 |  | 'bar' is not defined (no-undef) | ",
            "/work/js/lint.js:3:9 |  | Expected '===' and instead saw '==' (eqeqeq) | ",
            "/work/js/lint.js:3:15 |  | Empty block statement (no-empty) | ",
            "/work/js/lint2.js:2:1 |  | 'qux' is not defined (no-undef) | ",
        ],
    );
}

#[test]
fn swift() {
    check(
        "swift_test_fail",
        Runner::Swift,
        "2/2/1/1",
        &[
            r#"/work/sw/Tests/ShopTests/ShopTests.swift:7 | CartTests.testDiscount | XCTAssertEqual failed: ("10") is not equal to ("9") - discount is off | "#,
            "ShopTests.swift:11:22 | wrong() | Expectation failed: total([1, 1]) == 3 | total([1, 1]) → 2",
        ],
    );
    check(
        "swift_build_fail",
        Runner::Swift,
        "-/0",
        &[
            "/work/swbad/Sources/Shop/Shop.swift:2:18 |  | cannot convert value of type 'String' to specified type 'Int' | ",
            "/work/swbad/Sources/Shop/Shop.swift:3:12 |  | cannot find 'nope' in scope | ",
        ],
    );
    check(
        "xcodebuild_test_fail",
        Runner::Swift,
        "2/2/1/1",
        &[
            r#"/work/sw/Tests/ShopTests/ShopTests.swift:7 | CartTests.testDiscount | XCTAssertEqual failed: ("10") is not equal to ("9") - discount is off | "#,
            "ShopTests.swift:11:22 | wrong() | Expectation failed: total([1, 1]) == 3 | total([1, 1]) → 2",
        ],
    );
    check(
        "xcodebuild_build_fail",
        Runner::Swift,
        "-/0",
        &[
            "/work/swbad/Sources/Shop/Shop.swift:2:18 |  | cannot convert value of type 'String' to specified type 'Int' | ",
            "/work/swbad/Sources/Shop/Shop.swift:3:12 |  | cannot find 'nope' in scope | ",
        ],
    );
    check(
        "xcodebuild_usage",
        Runner::Swift,
        "-/0",
        &[
            r#" |  | The workspace named "Shop" does not contain a scheme named "Shop". The "-list" option can be used to find the names of the schemes in the workspace. | "#,
        ],
    );
}

#[test]
fn core_data() {
    let store = "addPersistentStoreWithType:configuration:URL:options:error: returned error";
    let migration = format!(
        " |  | CoreData: error: {store} NSCocoaErrorDomain (134140) | reason : Can't find or automatically infer mapping model for migration; Error Domain=NSCocoaErrorDomain Code=134190 \"(null)\" UserInfo={{entity=Item, property=name, reason=Source and destination attribute types are incompatible}}"
    );
    let corrupt = format!(
        " |  | CoreData: error: {store} NSCocoaErrorDomain (259) | NSSQLiteErrorDomain : 26"
    );
    // The tests expect these errors and deal with them.
    check(
        "coredata_recovered",
        Runner::Swift,
        "3/0/0/0",
        &[&migration, &corrupt],
    );
    let mut errors = read("coredata_fail").errors.into_iter();
    let error = errors.next().unwrap();
    assert_eq!(error.location.unwrap().line, Some(21));
    let test = "StoreTests.testMigrationWithoutMapping";
    assert_eq!(error.test.as_deref(), Some(test));
    let want = "failed: caught error: \"Error Domain=NSCocoaErrorDomain Code=134140 \"Persistent store migration failed, missing mapping model.\"";
    assert!(error.message.starts_with(want), "{}", error.message);
    let want = "reason=Can't find or automatically infer mapping model for migration, ";
    assert!(error.detail.first().unwrap().starts_with(want));
    assert_eq!(errors.count(), 2);
}

#[test]
fn everything_else() {
    check(
        "clang_make_fail",
        Runner::Generic,
        "-/0",
        &[
            "main.c:2:7 |  | incompatible pointer to integer conversion initializing 'int' with an expression of type 'char[2]' [-Wint-conversion] | ",
            "main.c:3:10 |  | use of undeclared identifier 'y' | ",
        ],
    );
    check(
        "linker_fail",
        Runner::Generic,
        "-/0",
        &[" |  | undefined symbol: gone | "],
    );
    check(
        "python_crash",
        Runner::Generic,
        "-/0",
        &[
            "/work/py/crash.py:4 |  | json.decoder.JSONDecodeError: Expecting property name enclosed in double quotes: line 1 column 2 (char 1) | ",
        ],
    );
    check(
        "node_crash",
        Runner::Generic,
        "-/0",
        &["/work/js/crash.js:1 |  | TypeError: boom is not a function | "],
    );
    check(
        "nsexception",
        Runner::Generic,
        "-/0",
        &[
            " |  | Terminating app due to uncaught exception 'NSRangeException', reason: '*** -[NSConstantArray objectAtIndex:]: index 5 beyond bounds [0 .. 1]' | ",
        ],
    );
    check(
        "npm_missing",
        Runner::Generic,
        "-/0",
        &[r#" |  | npm error Missing script: "nope" | "#],
    );
}

/// Lines of text that a layout stands for, with the status and the log path.
fn lines(report: &Report, max: usize) -> usize {
    let layout = report.layout(max);
    let shown = report.summary.errors.iter().take(layout.detailed);
    let details = shown.filter(|e| !e.detail.is_empty()).count();
    let titles = usize::from(layout.mentions_hidden) + usize::from(layout.tail_title);
    2 + layout.notes + layout.errors + details + titles + layout.tail
}

/// Logs are cut off, interleaved and damaged all the time. That may cost a detail, but never the
/// limits, and never the exit code to a panic.
#[test]
fn damaged_logs_stay_within_the_limits() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut random = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = |below: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        usize::try_from(random >> 33).unwrap() % below.max(1)
    };
    for file in fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        let mut whole = fs::read(&path).unwrap();
        whole.truncate(12_000);
        for _ in 0..40 {
            let mut log = whole.clone();
            for _ in 0..next(20) {
                let at = next(log.len());
                let end = (at + next(200)).min(log.len());
                match next(4) {
                    0 => log.truncate(at),
                    1 => log.insert(at, b"\0\n\x1b\xff\xe2:'("[next(8)]),
                    2 => drop(log.drain(at..end)),
                    _ => log.extend_from_within(at..end),
                }
                if log.is_empty() {
                    break;
                }
            }
            let report = Report {
                outcome: None,
                summary: summarize(&log[..], &Options::default()).unwrap(),
            };
            for max in [3, 4, 7, 15] {
                assert!(lines(&report, max) <= max, "{path:?} {max}");
            }
        }
    }
}

//! Failures as Swift, Xcode and Apple's frameworks print them. Whole logs are in `formats.rs`.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

use runtee_core::{Diagnostic, Options, Rank, Report, Summary, summarize};

fn read(log: &str) -> Summary {
    summarize(log.as_bytes(), &Options::default()).unwrap()
}

fn only(log: &str) -> Diagnostic {
    let mut errors = read(log).errors;
    assert_eq!(errors.len(), 1, "{log}\n{errors:#?}");
    errors.remove(0)
}

fn place(error: &Diagnostic) -> String {
    error.location.as_ref().map(ToString::to_string).unwrap()
}

fn passes(log: &str) -> bool {
    let summary = read(log);
    Report {
        outcome: None,
        summary,
    }
    .ok()
}

#[test]
fn a_message_may_contain_at() {
    let at = "at StoreTests.swift:42:10";
    for (issue, want) in [
        (
            format!("{at}: Caught error: The database at /tmp/db.sqlite is corrupted"),
            "Caught error: The database at /tmp/db.sqlite is corrupted",
        ),
        (
            format!("{at}: Expectation failed: look at a.swift:1:2: gone"),
            "Expectation failed: look at a.swift:1:2: gone",
        ),
        (
            format!("with 1 argument at \u{2192} \"noon at home\" {at}: Expectation failed: x"),
            "Expectation failed: x",
        ),
    ] {
        let error = only(&format!(
            "\u{2718} Test loadStore() recorded an issue {issue}\n"
        ));
        assert_eq!(place(&error), "StoreTests.swift:42:10", "{issue}");
        assert_eq!(error.message, want);
        assert_eq!(error.test.as_deref(), Some("loadStore()"));
    }
    let error = only("\u{2718} Test a() recorded an issue: The store at home is gone\n");
    assert_eq!(
        (error.location, error.message.as_str()),
        (None, "The store at home is gone")
    );
}

#[test]
fn a_colon_between_types_does_not_make_a_test() {
    for message in [
        "Foo : Bar does not conform",
        "Shop.Foo : Bar does not conform",
        "Foo.tested : Bar does not conform",
    ] {
        let log = format!("/work/Sources/App.swift:88:12: error: {message}\n");
        let error = only(&log);
        if message.contains("tested") {
            continue;
        }
        assert_eq!(
            (error.test.as_deref(), error.message.as_str()),
            (None, message)
        );
        assert_eq!(place(&error), "/work/Sources/App.swift:88:12");
    }
    for test in [
        "-[ShopTests.CartTests testAdds]",
        "CartTests.testAdds",
        "ShopTests.CartTests.testAdds()",
    ] {
        let error = only(&format!("/work/T.swift:7: error: {test} : failed - no\n"));
        assert_eq!(error.test.as_deref(), Some("CartTests.testAdds"));
        assert_eq!(error.message, "failed - no");
    }
}

#[test]
fn an_uncaught_exception_is_a_crash() {
    let exception = "*** Terminating app due to uncaught exception 'NSInternalInconsistencyException', reason: 'no context'";
    let want = exception.trim_start_matches("*** ");
    for prefix in ["", "2026-12-31 04:00:00.500 xctest[999:1234] "] {
        let log = format!("{prefix}{exception}\n*** First throw call stack:\n(\n)\n");
        let error = only(&log);
        assert_eq!((error.rank, error.message.as_str()), (Rank::Cause, want));
        assert!(!passes(&log));
        // Tests that passed before the crash do not make up for it.
        assert!(!passes(&format!(
            "Test Case '-[S.T testA]' passed (0.1 seconds).\n{log}"
        )));
    }
    let log = "*** Terminating app due to uncaught exception 'X', reason: 'one\ntwo'\n*** First\n";
    assert_eq!(only(log).detail, ["two'"]);
}

#[test]
fn the_reason_comes_after_the_settings() {
    // One object over several lines, without a prefix on each of them.
    let log = r#"
CoreData: error: -addPersistentStoreWithType:SQLite configuration:(null) options:{
    NSMigratePersistentStoresAutomaticallyOption = 1;
} returned error Error Domain=NSCocoaErrorDomain Code=134140 "migration failed" UserInfo={
    storeType=SQLite,
    URL=file:///work/shop.sqlite,
    NSSQLiteErrorDomain=11,
    reason=Can't find model for source store
}
Test Case '-[S.T testA]' passed (0.1 seconds).
"#;
    let error = only(log);
    assert_eq!(error.rank, Rank::Logged);
    let want = [
        "Error Domain=NSCocoaErrorDomain Code=134140 \"migration failed\" UserInfo={",
        "NSSQLiteErrorDomain=11,",
        "reason=Can't find model for source store",
    ];
    assert_eq!(error.detail, want);
    assert_eq!(read(log).tests.unwrap().passed, Some(1));
}

#[test]
fn what_a_framework_survived_does_not_fail_a_passing_run() {
    let logged = "CoreData: error: Failed to load the store, recreating it\n";
    let passed = "Test Case '-[S.T testA]' passed (0.1 seconds).\n";
    let failed = "Test Case '-[S.T testB]' failed (0.1 seconds).\n";
    assert!(passes(&format!("{logged}{passed}")));
    assert!(!passes(logged), "nothing vouches for this run");
    assert!(!passes(&format!("{logged}{passed}{failed}")));
    assert!(!passes(&format!("{logged}{passed}** TEST FAILED **\n")));
    // A tool that stops the build is not a framework that carries on.
    assert!(!passes(&format!("ld: error: no such library\n{passed}")));

    let summary = read(&format!("{logged}{passed}"));
    let notes = Report {
        outcome: None,
        summary,
    }
    .notes();
    assert!(notes[0].contains("recreating it"), "{notes:?}");
}

#[test]
fn a_dump_ends_where_something_else_begins() {
    // The braces never close.
    let log = "\
CoreData: error: options:{ entities {
    /work/a.c:3:4: error: no 'x'
CoreData: error: second
CoreData: warning: third
/work/T.swift:7: error: -[S.T testA] : failed: \"Error Domain=A Code=1 UserInfo={a=(entities {
Test Case '-[S.T testA]' failed (0.1 seconds).
";
    let summary = read(log);
    let found: Vec<_> = summary.errors.iter().map(|e| e.message.as_str()).collect();
    let quote = "failed: \"Error Domain=A Code=1 UserInfo={a=(entities {";
    let logged = [
        "CoreData: error: options:{ entities {",
        "CoreData: error: second",
    ];
    assert_eq!(found, ["no 'x'", quote, logged[0], logged[1]]);
    assert_eq!(summary.warnings, 1);
    assert_eq!(summary.tests.unwrap().failed, 1);
}

#[test]
fn long_reasons_are_kept() {
    let long = "x".repeat(450);
    let log = format!("/work/T.swift:7: error: -[S.T testA] : {long}\n");
    assert_eq!(only(&log).message, long);
    let user_info = format!("sourceURL=file:///{long}, reason=No model");
    let log = format!("/work/T.swift:7: error: Error Domain=A UserInfo={{{user_info}}}\n");
    let error = only(&log);
    assert!(
        error.message.ends_with("reason=No model}"),
        "{}",
        error.message
    );
}

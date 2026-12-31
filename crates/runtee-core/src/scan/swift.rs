//! `SwiftPM`, xcodebuild, XCTest and Swift Testing.

#![forbid(unsafe_code)]

use super::{
    Claim, Diagnostic, Line, Parser, Rank, Sink, Tests, apple::Dump, tally::before, unmark,
};
use crate::{Location, Runner};

#[derive(Default)]
pub(super) struct Swift {
    /// A Swift Testing issue. The `↳` lines after it say more.
    issue: Option<Diagnostic>,
    /// A failure that quotes an `NSError` over several lines.
    dump: Option<Dump>,
    /// XCTest named its cases, so its totals add nothing.
    named_cases: bool,
    /// The next `Executed` line is for the whole run, not for one of its nested suites.
    whole_run: bool,
}

impl Parser for Swift {
    fn runner(&self) -> Runner {
        Runner::Swift
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(issue) = &mut self.issue {
            if let Some(more) = text.strip_prefix('↳') {
                // `total([1, 1]) == 3 → false` only repeats the message.
                if !more.ends_with("→ false") {
                    issue.add_detail(more);
                }
                return Claim::Open;
            }
            self.close(sink);
        }
        if let Some(dump) = &mut self.dump {
            if dump.takes(line) {
                return Claim::Open;
            }
            self.close(sink);
        }
        if text.is_empty() {
            return Claim::Done;
        }
        if !text.is_ascii() && !text.starts_with(|c: char| c.is_ascii()) {
            return self.swift_testing(unmark(text), sink);
        }
        let case = text
            .strip_prefix("Test Case '")
            .or_else(|| text.strip_prefix("Test case '"));
        if let Some(case) = case {
            return self.case(case, sink);
        }
        if let Some(suite) = text.strip_prefix("Test Suite '") {
            self.whole_run =
                suite.starts_with("All tests' ") || suite.starts_with("Selected tests' ");
            sink.sign();
            return Claim::Done;
        }
        if text.starts_with("Executed ") && text.contains(" test") {
            if self.whole_run && !self.named_cases {
                sink.count(executed(text));
            }
            return Claim::Done;
        }
        if text.starts_with("** ") && text.ends_with(" **") {
            sink.sign();
            if text.contains("FAILED") {
                // Xcode's own verdict. A crash can end a run before any test counts as failed.
                sink.suspect(Rank::Named);
                sink.report(Diagnostic::new(Rank::Echo, text.trim_matches(['*', ' '])));
            }
            return Claim::Done;
        }
        if !line.words.alarming {
            if text == "Command line invocation:" || text.starts_with("Build complete! (") {
                sink.sign();
            }
            return Claim::Pass;
        }
        if let Some(message) = text.strip_prefix("xcodebuild: error: ") {
            sink.sign();
            sink.report(Diagnostic::new(Rank::Cause, message));
            return Claim::Done;
        }
        let Some(error) = compiler(text) else {
            return Claim::Pass;
        };
        sink.sign();
        let dump = Dump::quoted(error);
        if dump.is_open() {
            self.dump = Some(dump);
            return Claim::Open;
        }
        sink.report(dump.into_error());
        Claim::Done
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close(sink);
    }
}

impl Swift {
    /// `-[ShopTests.CartTests testAdds]' passed (0.001 seconds).`
    fn case(&mut self, text: &str, sink: &mut Sink) -> Claim {
        let Some((name, status)) = text.rsplit_once("' ") else {
            return Claim::Pass;
        };
        // Newer versions add the device: `failed on 'My Mac - xctest (1)' (0.1 seconds)`.
        let (name, status) = match name.split_once("' ") {
            Some((name, status)) => (name, status),
            None => (name, status),
        };
        let tests = match status.split([' ', '.']).next() {
            Some("passed") => Tests::PASSED,
            Some("skipped") => Tests::SKIPPED,
            Some("failed") => {
                sink.report(Diagnostic::test(Rank::Named, &xctest_name(name)));
                Tests::FAILED
            }
            _ => return Claim::Done,
        };
        self.named_cases = true;
        sink.count(tests);
        Claim::Done
    }

    /// `Test wrong() failed after 0.001 seconds with 1 issue.`, already without its symbol.
    fn swift_testing(&mut self, text: &str, sink: &mut Sink) -> Claim {
        let Some(rest) = text.strip_prefix("Test ") else {
            return Claim::Pass;
        };
        // `Test run with 2 tests in 0 suites passed` sums up what was already counted.
        if rest.starts_with("run ") {
            sink.sign();
            return Claim::Done;
        }
        if let Some((name, issue)) = rest.split_once(" recorded an issue") {
            let (location, message) = issue_place(issue);
            let name = name
                .strip_prefix("case passing ")
                .map_or(name, |n| n.rsplit_once(" to ").map_or(n, |(_, test)| test));
            let error = Diagnostic::test(Rank::Cause, name.split(" with ").next().unwrap_or(name));
            self.issue = Some(Diagnostic {
                location,
                message: message.to_owned(),
                ..error
            });
            return Claim::Open;
        }
        if rest.starts_with("case passing ") {
            return Claim::Done;
        }
        let tests = if let Some((name, _)) = rest.split_once(" failed after ") {
            let name = name.split(" with ").next().unwrap_or(name);
            sink.report(Diagnostic::test(Rank::Named, name));
            Tests::FAILED
        } else if rest.contains(" passed after ") {
            Tests::PASSED
        } else if rest.contains(" skipped") {
            Tests::SKIPPED
        } else {
            return Claim::Pass;
        };
        sink.count(tests);
        Claim::Done
    }

    fn close(&mut self, sink: &mut Sink) {
        let dump = self.dump.take().map(Dump::into_error);
        for error in self.issue.take().into_iter().chain(dump) {
            sink.report(error);
        }
    }
}

/// `/work/Cart.swift:3:12: error: cannot find 'nope' in scope`, and the forms XCTest gives it.
fn compiler(text: &str) -> Option<Diagnostic> {
    let marks = [".swift:", ": error: ", ": Fatal error: "];
    if !text.contains(marks[0]) {
        return None;
    }
    let (place, message) = text
        .split_once(marks[1])
        .or_else(|| text.split_once(marks[2]))?;
    let location = Location::parse(place).filter(|l| l.has_extension("swift"))?;
    let error = Diagnostic::new(Rank::Cause, without_group(message)).at(Some(location));
    // macOS: `-[ShopTests.CartTests testAdds] : XCTAssertEqual failed`. Linux: `CartTests.testAdds : `.
    let Some((test, message)) = message
        .split_once(" : ")
        .filter(|(test, _)| is_xctest(test))
    else {
        return Some(error);
    };
    Some(Diagnostic {
        test: Some(xctest_name(test)),
        message: message.to_owned(),
        ..error
    })
}

/// ` at ShopTests.swift:11:22: Expectation failed: total([1, 1]) == 3`, with the arguments of the
/// test in front if it has any. Both they and the message may contain another ` at `.
fn issue_place(issue: &str) -> (Option<Location>, &str) {
    let mut colons = issue.match_indices(": ");
    let found = colons.find_map(|(at, _)| {
        let (before, message) = (issue.get(..at)?, issue.get(at + 2..)?);
        let (_, place) = before.rsplit_once(" at ")?;
        Some((Some(Location::parse(place)?), message))
    });
    found.unwrap_or((None, issue.trim_start_matches([':', ' '])))
}

/// `-[ShopTests.CartTests testAdds]` or `CartTests.testAdds`, but not the `Foo` of
/// `Foo : Bar does not conform`.
fn is_xctest(name: &str) -> bool {
    let is_word = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || c == '_')
    };
    let plain = name.trim_end_matches("()").rsplit_once('.');
    (name.starts_with("-[") && name.ends_with(']'))
        || plain.is_some_and(|(class, test)| {
            test.starts_with("test") && is_word(test) && class.split('.').all(is_word)
        })
}

/// Swift 6 ends a message with the group that explains it: `... in scope [#Scope]`.
fn without_group(message: &str) -> &str {
    let cut = message.trim_end().strip_suffix(']');
    let cut = cut.and_then(|m| m.rsplit_once(" [#"));
    cut.map_or(message, |(message, _)| message)
}

/// `-[ShopTests.CartTests testAdds]` and `CartTests.testAdds()` name the same test.
fn xctest_name(raw: &str) -> String {
    let inner = raw.trim().trim_start_matches("-[").trim_end_matches(']');
    let (class, test) = inner
        .split_once(' ')
        .or_else(|| inner.rsplit_once(['.', '/']))
        .unwrap_or(("", inner));
    let class = class.rsplit('.').next().unwrap_or(class);
    let test = test.trim_end_matches("()");
    if class.is_empty() {
        return test.to_owned();
    }
    format!("{class}.{test}")
}

/// `Executed 3 tests, with 1 test skipped and 1 failure (0 unexpected) in 0.3 (0.4) seconds`
fn executed(text: &str) -> Tests {
    let total = before(text, " test").unwrap_or(0);
    let failed = before(text, " failure").unwrap_or(0);
    let skipped = before(text, " tests skipped").or_else(|| before(text, " test skipped"));
    let skipped = skipped.unwrap_or(0);
    Tests {
        passed: Some(total.saturating_sub(failed + skipped)),
        failed,
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_names() {
        for raw in [
            "-[Shop.CartTests testAdds]",
            "CartTests.testAdds()",
            "CartTests/testAdds()",
            "Shop.CartTests.testAdds",
        ] {
            assert_eq!(xctest_name(raw), "CartTests.testAdds", "{raw}");
        }
        assert_eq!(xctest_name("testAdds()"), "testAdds");
    }

    #[test]
    fn totals_of_a_quiet_run() {
        let text = "Executed 9 tests, with 1 test skipped and 2 failures (0 unexpected) in 0.1 (0.2) seconds";
        let tests = executed(text);
        assert_eq!((tests.passed, tests.failed, tests.skipped), (Some(6), 2, 1));
    }
}

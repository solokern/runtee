//! Collects what the parsers find: distinct, ranked and bounded.

#![forbid(unsafe_code)]

use super::tally::Tests;
use crate::{
    Location, Runner,
    text::{clip, clip_message},
};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};

/// Distinct errors to keep. Far more than anyone prints.
const MAX_KEPT: usize = 100;
/// Size of each set of hashes that tells errors, tests and warnings apart beyond that.
const MAX_COUNTED: usize = 5_000;
const MAX_DETAIL: usize = 4;
const MAX_CHARS: usize = 500;

/// How much an error explains. Lower comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rank {
    /// A compiler error or a failed assertion.
    Cause,
    /// A failed test without a reason, or an error without a place.
    Named,
    /// A line that matches an error pattern from a configuration file.
    Custom,
    /// What a framework logged while the program ran, such as `CoreData: error: x`. The program may
    /// have dealt with it.
    Logged,
    /// A line that merely looks like an error.
    Loose,
    /// Says only that something before it failed.
    Echo,
}

/// One distinct error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// How much it explains.
    pub rank: Rank,
    /// Where it happened, if the log says so.
    pub location: Option<Location>,
    /// The failed test, if it was one. The first of them if several failed in the same way.
    pub test: Option<String>,
    /// What went wrong, on one line.
    pub message: String,
    /// More of the explanation, such as the two sides of an assertion.
    pub detail: Vec<String>,
    /// How often the log has it, for this test or for others.
    pub count: u64,
}

impl Diagnostic {
    pub(crate) fn new(rank: Rank, message: &str) -> Self {
        Self {
            rank,
            location: None,
            test: None,
            message: message.to_owned(),
            detail: Vec::new(),
            count: 1,
        }
    }

    pub(super) fn at(self, location: Option<Location>) -> Self {
        Self { location, ..self }
    }

    /// A failed test. The message may follow later.
    pub(super) fn test(rank: Rank, name: &str) -> Self {
        Self {
            test: Some(name.trim().to_owned()),
            ..Self::new(rank, "")
        }
    }

    pub(super) fn add_detail(&mut self, text: &str) {
        if self.detail.len() < MAX_DETAIL && !text.trim().is_empty() {
            self.detail.push(clip_message(text, MAX_CHARS));
        }
    }

    /// Two errors with the same key are the same error. One broken helper can fail hundreds of
    /// tests, and that is still one thing to fix.
    fn key(&self) -> u64 {
        if self.test.is_some() && self.location.is_some() {
            return hash(&(&self.location, &self.message, &self.detail));
        }
        hash(&(&self.location, &self.test, &self.message))
    }

    /// Only says that a test failed, which another entry may explain.
    fn is_bare(&self) -> bool {
        self.message.is_empty()
    }
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Go fails the parent of a failed subtest: a reason for `a/b` is one for `a`, too.
fn explained_by(test: &str) -> impl Iterator<Item = u64> {
    let parents = test.match_indices('/').filter_map(|(at, _)| test.get(..at));
    std::iter::once(test).chain(parents).map(|name| hash(&name))
}

/// Nextest puts the crate in front of the name, but the reason comes without it.
fn known_as(test: &str) -> impl Iterator<Item = u64> {
    let shorter = test
        .match_indices(' ')
        .filter_map(|(at, _)| test.get(at + 1..));
    std::iter::once(test).chain(shorter).map(|name| hash(&name))
}

/// What a [`Sink`] holds at the end.
pub(super) struct Found {
    pub(super) errors: Vec<Diagnostic>,
    /// More distinct errors that were not kept.
    pub(super) dropped: u64,
    /// Counting them stopped at some point.
    pub(super) or_more: bool,
}

struct Kept {
    key: u64,
    runner: Runner,
    error: Diagnostic,
}

#[derive(Default)]
pub(super) struct Sink {
    /// Whose finds these are. Set before a parser is asked.
    pub(super) runner: Runner,
    /// See [`Summary::evidence`](super::Summary::evidence).
    pub(super) evidence: Option<Rank>,
    /// See [`Summary::excused`](super::Summary::excused).
    pub(super) excused: u64,
    errors: Vec<Kept>,
    /// Keys of errors that found no room.
    dropped: HashSet<u64>,
    /// The same for failed tests without a reason, with the hashes that a reason may have.
    dropped_bare: HashMap<u64, Box<[u64]>>,
    /// Hashes of the tests whose reason is known.
    explained: HashSet<u64>,
    tests: Vec<(Runner, Tests)>,
    seen: Vec<Runner>,
    warnings: HashSet<u64>,
    stated_warnings: u64,
}

impl Sink {
    pub(super) fn report(&mut self, mut error: Diagnostic) {
        if error.rank != Rank::Custom {
            self.suspect(error.rank);
        }
        error.message = clip_message(&error.message, MAX_CHARS);
        error.test = error.test.map(|t| clip(&t, MAX_CHARS));
        if let (Some(test), false) = (&error.test, error.is_bare()) {
            let room = MAX_COUNTED.saturating_sub(self.explained.len());
            self.explained.extend(explained_by(test).take(room));
        }
        let key = error.key();
        if let Some(same) = self.errors.iter_mut().find(|k| k.key == key) {
            same.error.count += 1;
            return;
        }
        if self.errors.len() >= MAX_KEPT {
            // Make room by dropping the last of the least telling, if this one tells more.
            let worst = (0..).zip(&self.errors).max_by_key(|(_, k)| k.error.rank);
            let Some(index) = worst
                .filter(|(_, k)| k.error.rank > error.rank)
                .map(|(i, _)| i)
            else {
                self.drop(key, &error);
                return;
            };
            let old = self.errors.remove(index);
            self.drop(old.key, &old.error);
        }
        let runner = self.runner;
        self.errors.push(Kept { key, runner, error });
    }

    /// Notes a sign of failure without quoting it.
    pub(super) fn suspect(&mut self, rank: Rank) {
        self.evidence = Some(self.evidence.map_or(rank, |known| known.min(rank)));
    }

    /// Leaves out an error because a pass pattern says so. That does not make it go away.
    pub(super) fn excuse(&mut self, error: &Diagnostic) {
        self.suspect(error.rank);
        self.excused += 1;
    }

    /// Remembers just enough of an error to count it once.
    fn drop(&mut self, key: u64, error: &Diagnostic) {
        match &error.test {
            Some(test) if error.is_bare() => {
                if self.dropped_bare.len() < MAX_COUNTED {
                    self.dropped_bare.insert(key, known_as(test).collect());
                }
            }
            _ => {
                if self.dropped.len() < MAX_COUNTED {
                    self.dropped.insert(key);
                }
            }
        }
    }

    /// Adds to the totals of the current runner.
    pub(super) fn count(&mut self, tests: Tests) {
        let runner = self.runner;
        match self.tests.iter_mut().find(|(r, _)| *r == runner) {
            Some((_, total)) => *total = total.plus(tests),
            None => self.tests.push((runner, tests)),
        }
    }

    /// The current runner has shown itself, even without a result.
    pub(super) fn sign(&mut self) {
        if !self.seen.contains(&self.runner) {
            self.seen.push(self.runner);
        }
    }

    /// Counts a warning once, however often the log repeats it.
    pub(super) fn warn(&mut self, line: &str) {
        if self.warnings.len() < MAX_COUNTED {
            self.warnings.insert(hash(&line));
        }
    }

    /// Adds a number of warnings that the tool itself reports.
    pub(super) fn state_warnings(&mut self, count: u64) {
        self.stated_warnings += count;
    }

    pub(super) fn warnings(&self) -> u64 {
        self.warnings.len() as u64 + self.stated_warnings
    }

    pub(super) fn tests(&self) -> Option<Tests> {
        let all = self.tests.iter().map(|(_, tests)| *tests);
        all.reduce(Tests::plus)
    }

    pub(super) fn likely_runner(&self, hint: Option<Runner>) -> Runner {
        let failed = self.tests.iter().find(|(_, tests)| tests.failed > 0);
        let tested = failed.or(self.tests.first()).map(|(runner, _)| *runner);
        let known = |k: &&Kept| k.runner != Runner::Generic && k.error.rank == Rank::Cause;
        let blamed = || self.errors.iter().find(known).map(|k| k.runner);
        let seen = || self.seen.first().copied();
        let found = tested.or(hint).or_else(blamed).or_else(seen);
        found.unwrap_or_default()
    }

    /// The most telling errors first.
    pub(super) fn into_errors(self) -> Found {
        // With that many reasons, a name without one may just not have been remembered.
        let lost_track = self.explained.len() >= MAX_COUNTED;
        let explained = |name: u64| lost_track || self.explained.contains(&name);
        let unexplained = self
            .dropped_bare
            .values()
            .filter(|names| !names.iter().copied().any(explained))
            .count();
        let bare_overflow = self.dropped_bare.len() >= MAX_COUNTED && unexplained > 0;
        let or_more = self.dropped.len() >= MAX_COUNTED || bare_overflow;
        let dropped = (self.dropped.len() + unexplained) as u64;
        let mut errors: Vec<_> = self.errors.into_iter().map(|k| k.error).collect();
        errors.retain(|e| {
            let mut names = known_as(e.test.as_deref().unwrap_or_default());
            !(e.is_bare() && names.any(explained))
        });
        let best = errors.iter().map(|e| e.rank).min();
        if best.is_some_and(|best| best < Rank::Echo) {
            errors.retain(|e| e.rank < Rank::Echo);
        }
        for error in &mut errors {
            if error.is_bare() {
                "failed".clone_into(&mut error.message);
            }
        }
        errors.sort_by_key(|e| e.rank);
        Found {
            errors,
            dropped,
            or_more,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_are_counted_once() {
        let mut sink = Sink::default();
        for message in ["a", "b", "a"] {
            sink.report(Diagnostic::new(Rank::Cause, message));
        }
        let found = sink.into_errors();
        let counts = found.errors.iter().map(|e| (e.message.as_str(), e.count));
        let counts: Vec<_> = counts.collect();
        assert_eq!((counts, found.dropped), (vec![("a", 2), ("b", 1)], 0));
    }

    #[test]
    fn a_cause_is_kept_even_when_the_list_is_full() {
        let mut sink = Sink::default();
        for i in 0..150 {
            sink.report(Diagnostic::new(Rank::Loose, &format!("loose {i}")));
        }
        sink.report(Diagnostic::new(Rank::Cause, "the reason"));
        let found = sink.into_errors();
        assert_eq!((found.errors.len(), found.dropped), (MAX_KEPT, 51));
        assert!(!found.or_more);
        assert_eq!(found.errors[0].message, "the reason");
    }

    #[test]
    fn explained_failures_are_not_repeated() {
        let mut sink = Sink::default();
        for name in ["TestCart", "TestOther", "shop tests::bad"] {
            sink.report(Diagnostic::test(Rank::Named, name));
        }
        for name in ["TestCart/two_items", "tests::bad"] {
            let test = Diagnostic::test(Rank::Cause, name);
            sink.report(Diagnostic {
                message: "why".into(),
                ..test
            });
        }
        let errors = sink.into_errors().errors;
        let left: Vec<_> = errors.iter().filter_map(|e| e.test.as_deref()).collect();
        assert_eq!(left, ["TestCart/two_items", "tests::bad", "TestOther"]);
        assert_eq!(errors[2].message, "failed");
    }

    #[test]
    fn one_cause_in_many_tests_is_one_error() {
        // As cargo does it: first all names, then all reasons.
        let mut sink = Sink::default();
        let names: Vec<_> = (0..300).map(|i| format!("tests::case_{i}")).collect();
        for name in names.iter().map(String::as_str).chain(["tests::silent"]) {
            sink.report(Diagnostic::test(Rank::Named, name));
        }
        for (i, name) in names.iter().enumerate() {
            let line = if i == 7 {
                "tests/a.rs:9:1"
            } else {
                "tests/util.rs:3:4"
            };
            sink.report(Diagnostic {
                location: Location::parse(line),
                message: "no such file".into(),
                ..Diagnostic::test(Rank::Cause, name)
            });
        }
        let Found {
            errors, dropped, ..
        } = sink.into_errors();
        let counts: Vec<_> = errors
            .iter()
            .map(|e| (e.test.as_deref(), e.count))
            .collect();
        let want = [(Some("tests::case_0"), 299), (Some("tests::case_7"), 1)];
        assert_eq!(
            (&counts[..], dropped),
            (&want[..], 1),
            "one test has no reason"
        );
    }

    #[test]
    fn different_details_are_different_errors() {
        let mut sink = Sink::default();
        for got in ["2", "3", "2"] {
            sink.report(Diagnostic {
                location: Location::parse("a.test.js:3:9"),
                message: "expect(received).toBe(expected)".into(),
                detail: vec![format!("Received: {got}")],
                ..Diagnostic::test(Rank::Cause, &format!("adds {got}"))
            });
        }
        let counts: Vec<_> = sink.into_errors().errors.iter().map(|e| e.count).collect();
        assert_eq!(counts, [2, 1]);
    }

    #[test]
    fn counting_stops_but_never_lies() {
        // Every test has a reason of its own. The names come first, the reasons in another order.
        let mut sink = Sink::default();
        for i in 0..20_000 {
            sink.report(Diagnostic::test(Rank::Named, &format!("case_{i}")));
        }
        for i in (0..20_000).rev() {
            sink.report(Diagnostic {
                message: format!("reason {i}"),
                ..Diagnostic::test(Rank::Cause, &format!("case_{i}"))
            });
        }
        let found = sink.into_errors();
        assert_eq!((found.errors.len(), found.dropped), (MAX_KEPT, 5000));
        assert!(found.or_more && found.errors.iter().all(|e| e.rank == Rank::Cause));

        // One reason for all of them. Nothing is left to count.
        let mut sink = Sink::default();
        for i in 0..20_000 {
            sink.report(Diagnostic::test(Rank::Named, &format!("case_{i}")));
        }
        for i in (0..20_000).rev() {
            sink.report(Diagnostic {
                location: Location::parse("tests/util.rs:3:4"),
                message: "no such file".into(),
                ..Diagnostic::test(Rank::Cause, &format!("case_{i}"))
            });
        }
        let found = sink.into_errors();
        let counts: Vec<_> = found.errors.iter().map(|e| e.count).collect();
        assert_eq!(
            (counts, found.dropped, found.or_more),
            (vec![20_000], 0, false)
        );
    }
}

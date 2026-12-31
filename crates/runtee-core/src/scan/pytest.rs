//! pytest, in every `--tb` style.

#![forbid(unsafe_code)]

use super::{
    Claim, Diagnostic, Line, Parser, Rank, Sink, Tests, explain,
    python::{self, Traceback},
    tally::counts,
};
use crate::{Location, Runner};
use std::collections::VecDeque;

/// Failures to match with the summary at the end.
const MAX_REMEMBERED: usize = 1000;

#[derive(Default)]
pub(super) struct Pytest {
    section: Section,
    block: Option<Block>,
    /// Tests that already had a block, as the summary will name them again.
    told: Vec<String>,
    /// With `--tb=line`, places come without names and the summary has the names.
    nameless: VecDeque<Diagnostic>,
    /// Results from `-v`, for a run that is cut off before its totals.
    progress: Option<Tests>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    None,
    /// `FAILURES` or `ERRORS`, one block per test.
    Failures,
    /// `short test summary info`.
    Summary,
    /// Warnings, timings and output of tests that passed.
    Noise,
}

struct Block {
    error: Diagnostic,
    traceback: Option<Traceback>,
}

impl Parser for Pytest {
    fn runner(&self) -> Runner {
        Runner::Pytest
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(title) = title(text, '=') {
            let claim = self.title(title, sink);
            if claim != Claim::Pass {
                return claim;
            }
        }
        match self.section {
            Section::Noise => return Claim::Listen,
            Section::Failures => {
                let is_known = self.failure(line, sink);
                return if is_known { Claim::Open } else { Claim::Listen };
            }
            Section::Summary | Section::None => {}
        }
        if self.totals(text, sink) {
            return Claim::Done;
        }
        if self.section == Section::Summary {
            self.summary(text, sink);
            return Claim::Open;
        }
        self.progress(text)
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close(sink);
        self.nameless.drain(..).for_each(|error| sink.report(error));
        if let Some(progress) = self.progress.take() {
            sink.count(progress);
        }
    }
}

impl Pytest {
    fn title(&mut self, title: &str, sink: &mut Sink) -> Claim {
        self.section = match title {
            "FAILURES" | "ERRORS" => Section::Failures,
            "short test summary info" => Section::Summary,
            "warnings summary"
            | "warnings summary (final)"
            | "PASSES"
            | "XFAILURES"
            | "XPASSES" => Section::Noise,
            _ if title.starts_with("slowest ") => Section::Noise,
            "test session starts" => {
                sink.sign();
                return Claim::Done;
            }
            _ if self.totals(title, sink) => return Claim::Done,
            _ => return Claim::Pass,
        };
        self.close(sink);
        sink.sign();
        Claim::Open
    }

    /// `1 failed, 2 passed in 0.04s`, which ends the run.
    fn totals(&mut self, text: &str, sink: &mut Sink) -> bool {
        // `0.04s`, or `62.04s (0:01:02)`. The end of the line is quicker to look at than all of it.
        let is_time = |t: &str| t.ends_with(|c: char| c.is_ascii_digit());
        if !text.ends_with(')') && !text.strip_suffix('s').is_some_and(is_time) {
            return false;
        }
        let Some((totals, time)) = text.rsplit_once(" in ") else {
            return false;
        };
        let seconds = time.split(' ').next().and_then(|s| s.strip_suffix('s'));
        if seconds.is_none_or(|s| s.parse::<f64>().is_err()) {
            return false;
        }
        let tests = match Tests::parse(totals) {
            Some(tests) => tests,
            None if totals.starts_with("no tests ran") => Tests::NONE,
            None => return false,
        };
        self.close(sink);
        self.section = Section::None;
        self.progress = None;
        sink.count(tests);
        let warnings = counts(totals).filter(|(_, word)| word.starts_with("warning"));
        sink.state_warnings(warnings.map(|(n, _)| n).sum());
        true
    }

    /// False for a line that says nothing about the failure.
    fn failure(&mut self, line: &Line<'_>, sink: &mut Sink) -> bool {
        if let Some(name) = title(line.text, '_') {
            self.close(sink);
            let name = ["setup of ", "teardown of ", "collecting "]
                .iter()
                .find_map(|part| Some(name.strip_prefix("ERROR ")?.split_once(part)?.1))
                .unwrap_or(name);
            self.block = Some(Block {
                error: Diagnostic::test(Rank::Cause, name),
                traceback: None,
            });
        } else if let Some(block) = &mut self.block {
            return block.line(line);
        } else if let Some((place, message)) = place(line.text) {
            // --tb=line
            let error = Diagnostic::new(Rank::Cause, message).at(Some(place));
            if self.nameless.len() < MAX_REMEMBERED {
                self.nameless.push_back(error);
            }
        } else {
            return false;
        }
        true
    }

    /// `FAILED test_cart.py::TestCart::test_size[2] - assert 2 == 3`
    fn summary(&mut self, text: &str, sink: &mut Sink) {
        let entry = text
            .strip_prefix("FAILED ")
            .or_else(|| text.strip_prefix("ERROR "));
        let Some(entry) = entry else { return };
        let (id, message) = entry.split_once(" - ").unwrap_or((entry, ""));
        let (file, name) = id.split_once("::").unwrap_or((id, id));
        let name = name.replace("::", ".");
        if let Some(told) = self.told.iter().position(|t| *t == name) {
            self.told.swap_remove(told);
            return;
        }
        let next = self.nameless.front().and_then(|e| e.location.as_ref());
        let error = if next.is_some_and(|l| l.file.ends_with(file)) {
            self.nameless.pop_front()
        } else {
            None
        };
        let error = error.unwrap_or_else(|| {
            let place = Location::new(file, None, None);
            Diagnostic::new(Rank::Cause, message).at(Some(place))
        });
        let test = (name != file).then_some(name);
        sink.report(Diagnostic { test, ..error });
    }

    /// `test_cart.py::test_ok PASSED [ 14%]`
    fn progress(&mut self, text: &str) -> Claim {
        if !text.contains("::") || !text.contains(".py") {
            return Claim::Pass;
        }
        let word = |w: &&str| w.len() > 3 && w.bytes().all(|b| b.is_ascii_uppercase());
        let result = match text.split_whitespace().find(word) {
            Some("PASSED" | "XPASS") => Tests::PASSED,
            Some("FAILED" | "ERROR") => Tests::FAILED,
            Some("SKIPPED" | "XFAIL") => Tests::SKIPPED,
            _ => return Claim::Pass,
        };
        self.progress = Some(self.progress.unwrap_or(Tests::NONE).plus(result));
        Claim::Done
    }

    fn close(&mut self, sink: &mut Sink) {
        let Some(Block { error, .. }) = self.block.take() else {
            return;
        };
        if let Some(name) = error
            .test
            .clone()
            .filter(|_| self.told.len() < MAX_REMEMBERED)
        {
            self.told.push(name);
        }
        sink.report(error);
    }
}

impl Block {
    /// False for a line that says nothing about the failure.
    fn line(&mut self, line: &Line<'_>) -> bool {
        let text = line.text;
        if text == python::TITLE {
            self.start_over();
            self.traceback = Some(Traceback::default());
            return true;
        }
        // --tb=native
        if let Some(traceback) = &mut self.traceback {
            if traceback.is_over(line) {
                explain(&mut self.error, text);
                self.error.location = self.traceback.take().and_then(Traceback::into_place);
            }
            return true;
        }
        if text.starts_with("During handling of the above exception")
            || text.starts_with("The above exception was the direct cause")
        {
            // The last exception is the one that failed the test.
            self.start_over();
        } else if let Some(reason) = line.raw.strip_prefix("E  ") {
            if !is_chatter(reason.trim()) {
                explain(&mut self.error, reason);
            }
        } else if let Some((place, _)) = place(text) {
            // The deepest frame inside the project comes last.
            if self.error.location.is_none() || !place.is_foreign() {
                self.error.location = Some(place);
            }
        } else {
            return false;
        }
        true
    }

    fn start_over(&mut self) {
        self.error.message.clear();
        self.error.detail.clear();
    }
}

/// What pytest says about its own output. `?   ++` points at the difference in the line above, by
/// means of columns that are lost here.
fn is_chatter(text: &str) -> bool {
    if let Some(marks) = text.strip_prefix("? ") {
        return !marks.contains(|c| !" +-^".contains(c));
    }
    let starts = ["Omitting ", "Differing items:", "Full diff:", "Use -v "];
    text.is_empty() || starts.iter().any(|s| text.starts_with(s))
}

/// `===== FAILURES =====` or `_____ test_total _____`. The text between two rules.
fn title(text: &str, rule: char) -> Option<&str> {
    let inner = text.trim_matches(rule);
    let ruled = text.len() >= inner.len() + 2 && text.starts_with(rule) && text.ends_with(rule);
    let title = inner.trim();
    // `_ _ _ _` separates the frames of one traceback.
    let named = title.contains(|c: char| c != rule && c != ' ');
    (ruled && named && inner.starts_with(' ') && inner.ends_with(' ')).then_some(title)
}

/// `test_cart.py:24: AssertionError`, or `test_cart.py:28:` for an outer frame.
fn place(text: &str) -> Option<(Location, &str)> {
    let (place, rest) = match text.split_once(": ") {
        Some(parts) => parts,
        None => (text.strip_suffix(':')?, ""),
    };
    let location = Location::parse(place)?;
    location.has_extension("py").then_some((location, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatter() {
        for text in ["", "?        --", "?   ++ ^", "Full diff:"] {
            assert!(is_chatter(text), "{text}");
        }
        for text in ["? no idea", "- 123 567 9.", "assert 1 == 2"] {
            assert!(!is_chatter(text), "{text}");
        }
    }
}
